"""Compile small real PE files to test packaging without modifying a Windows installation."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "native"))
import windows_dist as dist


def reject(call, reason):
    try:
        call()
    except ValueError as error:
        if reason not in str(error):
            raise
    else:
        raise AssertionError(f"Expected rejection containing {reason}")


def build_fixture(work, cc, cc32):
    bins, libs = work / "bin", work / "lib"
    bins.mkdir()
    libs.mkdir()
    sources = {
        "leaf.c": "__declspec(dllexport) int leaf(void) { return 42; }",
        "bridge.c": "__declspec(dllimport) int leaf(void); __declspec(dllexport) int bridge(void) { return leaf(); }",
        "main.c": """#include <mmdeviceapi.h>
__declspec(dllimport) int bridge(void);
int main(int argc, char **argv) {
    if (argc == 2) return (int)ActivateAudioInterfaceAsync(0, 0, 0, 0, 0);
    return bridge() != 42;
}
""",
        "other.c": "int main(void) { return 0; }",
        "qa.c": 'const char *marker = "PI_DESKTOP_QA_INPUT"; int main(void) { return marker[0]; }',
    }
    for name, text in sources.items():
        (work / name).write_text(text, encoding="ascii")
    def compile(*args, compiler=cc):
        subprocess.run([compiler, *args], cwd=work, check=True)
    for lib, dep in (("leaf", []), ("bridge", ["-Llib", "-lfixture-leaf"])):
        compile("-shared", f"{lib}.c", *dep, f"-Wl,--out-implib,lib/libfixture-{lib}.dll.a",
                "-o", f"lib/fixture-{lib}.dll")
    compile("main.c", "-Llib", "-lfixture-bridge", "-lmmdevapi", "-o", "bin/desktop.exe")
    compile("main.c", "-Llib", "-lfixture-bridge", "-lmmdevapi", "-Wl,--delayload=fixture-bridge.dll",
            "-ldelayimp", "-o", "bin/delayed.exe")
    compile("other.c", "-o", "bin/worker.exe")
    compile("other.c", "-o", "bin/x86.exe", compiler=cc32)
    compile("qa.c", "-o", "bin/qa.exe")
    desktop, worker = bins / "desktop.exe", bins / "worker.exe"
    expected = {"pi-desktop.exe", "pi-runtime.exe", "fixture-leaf.dll", "fixture-bridge.dll"}
    for candidate in (desktop, bins / "delayed.exe"):
        payload, infos = dist.collect_dependencies(candidate, worker, [libs])
        assert set(payload) == expected, payload
        assert "mmdevapi.dll" in infos["pi-desktop.exe"]["imports"]
        assert "fixture-leaf.dll" in infos["fixture-bridge.dll"]["imports"]
    reject(lambda: dist.collect_dependencies(desktop, worker), "fixture-bridge.dll")
    reject(lambda: dist.collect_dependencies(bins / "x86.exe", worker), "x64 PE32+")
    reject(lambda: dist.collect_dependencies(bins / "qa.exe", worker), "qa-input")
    reject(lambda: dist.check_x64(libs / "fixture-bridge.dll"), "executable")
    products = dist.package(ROOT, desktop, worker, work / "dist", [libs])
    assert len(products) == 2
    sums = next((work / "dist").glob("*.sha256")).read_text().splitlines()
    assert sums == [f"{dist.digest(p)}  {p.name}" for p in products]
    _, seven = dist.get_tools()
    setup, portable = products
    for product in products:
        listing = subprocess.check_output([seven, "l", "-ba", "-slt", str(product)], text=True)
        assert "WebView2-LICENSE.txt" in listing and "fixture-leaf.dll" in listing
        assert "vt100-LICENSE.txt" in listing
        assert ("Uninstall.exe" in listing) == (product == setup), listing
    return [p.name for p in products]


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cc", default=shutil.which("x86_64-w64-mingw32-clang"))
    parser.add_argument("--cc32", default=shutil.which("i686-w64-mingw32-clang"))
    args = parser.parse_args()
    if not args.cc or not args.cc32:
        parser.error("Put LLVM-MinGW's bin directory on PATH or pass --cc and --cc32")
    target = ROOT / "target"
    target.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="windows-package-fixture-", dir=target) as tmp:
        products = build_fixture(Path(tmp), args.cc, args.cc32)
    print("Verified x64 and delayed import closure, architecture/QA rejection, payloads, licenses,"
          " installer-only uninstaller and both checksums:", *products)
