"""Check a type-2 AppImage on Linux with a native C desktop and sibling worker."""
import argparse
import os
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "native"))
from linux_appimage import package
from linux_dist import APP_ID, sha256

DESKTOP = r"""
#define _GNU_SOURCE
#include <libgen.h>
#include <limits.h>
#include <stdio.h>
#include <unistd.h>
int main(int argc, char **argv) {
    char exe[PATH_MAX], worker[PATH_MAX];
    ssize_t length = readlink("/proc/self/exe", exe, sizeof exe - 1);
    if (length < 0 || length >= sizeof exe - 1 || argc != 2) return 1;
    exe[length] = 0;
    if (snprintf(worker, sizeof worker, "%s/pi-runtime", dirname(exe)) >= sizeof worker) return 2;
    execl(worker, worker, argv[1], (char *)0);
    return 3;
}
"""
WORKER = r"""
#include <stdio.h>
#include <string.h>
int main(int argc, char **argv) {
    char data[128];
    if (argc != 2) return 1;
    FILE *file = fopen(argv[1], "r");
    if (!file || !fgets(data, sizeof data, file)) return 2;
    fclose(file);
    printf("worker read %s", data);
    return 0;
}
"""


def check(runtime):
    with tempfile.TemporaryDirectory(prefix="pi-appimage-fixture-") as tmp:
        work = Path(tmp)
        desktop, worker = work / "desktop", work / "worker"
        for text, exe in ((DESKTOP, desktop), (WORKER, worker)):
            subprocess.run(["cc", "-Wall", "-Werror", "-x", "c", "-", "-o", exe], input=text, text=True, check=True)
        image = package(ROOT, desktop, worker, work / "dist", runtime=runtime)
        original_hash = sha256(image)
        assert image.stat().st_mode & 0o777 == 0o755
        assert image.with_suffix(".AppImage.sha256").read_text() == f"{original_hash}  {image.name}\n"
        assert int(subprocess.check_output([image, "--appimage-offset"])) == runtime.stat().st_size
        path = "relative file with spaces.txt"
        (work / path).write_text("example\n")
        result = subprocess.check_output([image, "--appimage-extract-and-run", path], cwd=work, text=True)
        assert result.strip() == "worker read example"
        subprocess.run([image, "--appimage-extract"], cwd=work, stdout=subprocess.DEVNULL, check=True)
        app = work / "squashfs-root"
        assert (app / "AppRun").resolve() == app / "usr/bin/pi-desktop"
        assert sha256(app / "usr/bin/pi-desktop") == sha256(desktop)
        assert sha256(app / "usr/bin/pi-runtime") == sha256(worker)
        assert (app / ".DirIcon").read_bytes()[:8] == b"\x89PNG\r\n\x1a\n"
        assert sorted(p.name for p in app.glob("*.desktop")) == [APP_ID + ".desktop"]
        assert (app / (APP_ID + ".svg")).is_file()
        assert (app / "usr/share/doc/pi-desktop/AppImage-runtime-LICENSE").is_file()
        assert (app / "usr/share/doc/pi-desktop/QuickJS-LICENSE").is_file()
        assert (app / "usr/share/doc/pi-desktop/vt100-LICENSE").read_bytes() == (ROOT / "native/vendor/vt100/LICENSE").read_bytes()
        assert subprocess.check_output([app / "AppRun", path], cwd=work, text=True) == result
        assert package(ROOT, desktop, worker, image.parent, runtime=runtime) == image and sha256(image) == original_hash
        qa = work / "qa"
        qa.write_bytes(desktop.read_bytes() + b"PI_DESKTOP_QA_INPUT")
        other = bytearray(worker.read_bytes())
        other[18:20] = (183 if int.from_bytes(other[18:20], "little") == 62 else 62).to_bytes(2, "little")
        mismatched = work / "different-arch"
        mismatched.write_bytes(other)
        for gui, child, bootstrap, expected in (
            (desktop, mismatched, runtime, "architectures differ"),
            (qa, worker, runtime, "production desktop"),
            (desktop, worker, worker, "pinned"),
        ):
            try:
                package(ROOT, gui, child, image.parent, runtime=bootstrap)
            except ValueError as error:
                assert expected in str(error)
            else:
                raise AssertionError(f"Invalid input accepted: {expected}")
            assert sha256(image) == original_hash
        print(f"Passed {os.uname().machine} runtime, contents, cwd, sibling launch, reproducibility and rejection checks.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("runtime", type=Path, help="Pinned AppImage type-2 runtime for the current CPU")
    check(parser.parse_args().runtime.resolve())
