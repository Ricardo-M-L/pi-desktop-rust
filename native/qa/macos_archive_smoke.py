"""Start each archived .app and exercise its signed worker from a temporary profile."""

import argparse
from contextlib import contextmanager
import hashlib
import json
import mmap
import os
from pathlib import Path
import plistlib
import signal
import subprocess
import sys
import tempfile
import time

from resources import ROOT, window
from rpc_turn import fixture_env, seed


def digest(data):
    return hashlib.sha256(data).hexdigest()


def file_hash(path):
    value = hashlib.sha256()
    with path.open("rb") as source:
        for block in iter(lambda: source.read(1024 * 1024), b""):
            value.update(block)
    return value.hexdigest()


@contextmanager
def open_archive(path, directory):
    if path.suffix == ".zip":
        subprocess.run(["ditto", "-x", "-k", path, directory], check=True)
        yield directory / "pi Desktop.app"
    else:
        subprocess.run(
            [
                "hdiutil",
                "attach",
                "-readonly",
                "-nobrowse",
                "-mountpoint",
                directory,
                path,
            ],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        try:
            assert os.readlink(directory / "Applications") == "/Applications"
            yield directory / "pi Desktop.app"
        finally:
            subprocess.run(
                ["hdiutil", "detach", directory], check=True, stdout=subprocess.DEVNULL
            )


def inspect(bundle, home, known, font, license_text):
    with (bundle / "Contents/Info.plist").open("rb") as source:
        info = plistlib.load(source)
    console = bundle / "Contents/MacOS"
    gui, worker = console / "pi-desktop", console / "pi-runtime"
    assert (
        info["CFBundleExecutable"] == gui.name
        and info["CFBundleIdentifier"] == "com.pi.desktop.native"
    )
    for exe in [gui, worker]:
        subprocess.run(["codesign", "--verify", "--strict", exe], check=True)
        assert file_hash(exe) == known[exe.name]["sha256"]
        assert subprocess.check_output(["lipo", "-archs", exe], text=True).split() == [
            "arm64"
        ]
    subprocess.run(["codesign", "--verify", "--deep", "--strict", bundle], check=True)
    sign = subprocess.run(
        ["codesign", "-dv", "--verbose=4", bundle],
        capture_output=True,
        text=True,
        check=True,
    ).stderr
    assert "Signature=adhoc" in sign
    cdhash = next(
        line.split("=", 1)[1]
        for line in sign.splitlines()
        if line.startswith("CDHash=")
    )
    with (
        gui.open("rb") as source,
        mmap.mmap(source.fileno(), 0, access=mmap.ACCESS_READ) as executable,
    ):
        assert executable.find(font) >= 0, (
            "Frozen Geist Mono font missing from production binary"
        )
        assert executable.find(b"PI_DESKTOP_QA_INPUT") < 0, "QA-input binary packaged"
    assert (
        bundle / "Contents/Resources/GeistMono-OFL.txt"
    ).read_bytes() == license_text
    agent, project, profile = seed(home, 1)
    env = dict(
        fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home / ".config")
    )
    version = subprocess.check_output([gui, "--version"], text=True, env=env).strip()
    assert info["CFBundleShortVersionString"] in version
    with (home / "window.log").open("w") as log:
        app = subprocess.Popen(
            [gui, "--agent-dir", agent, "--data-dir", profile, "--project", project],
            cwd=project,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=log,
            stderr=log,
            start_new_session=True,
        )
        try:
            deadline = time.monotonic() + 20
            bounds = None
            while app.poll() is None and time.monotonic() < deadline:
                bounds = window(app.pid)
                if bounds:
                    break
                time.sleep(0.08)
            assert bounds and app.poll() is None, (
                "Packaged application did not show a window"
            )
        finally:
            if app.poll() is None:
                os.killpg(app.pid, signal.SIGTERM)
                try:
                    app.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    os.killpg(app.pid, signal.SIGKILL)
                    app.wait(timeout=5)
    rpc = subprocess.run(
        [sys.executable, ROOT / "native/qa/rpc_turn.py", worker],
        capture_output=True,
        text=True,
        check=True,
        timeout=120,
    )
    passes = [line for line in rpc.stdout.splitlines() if line.startswith("PASS:")]
    for check in (
        "embedded JavaScript extension",
        "2 local provider requests",
        "read-only preview position",
        "real stdio MCP server",
    ):
        assert any(check in passed for passed in passes), rpc.stdout
    return {
        "production_window": dict(bounds),
        "app_version": version,
        "arch": "arm64",
        "bundle_cdhash": cdhash,
        "signature": "ad-hoc",
        "gui_sha256": file_hash(gui),
        "worker_sha256": file_hash(worker),
        "worker_rpc": passes,
        "bundle_sha256_by_file": {
            str(p.relative_to(bundle)): file_hash(p)
            for p in sorted(bundle.rglob("*"))
            if p.is_file()
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("distribution", type=Path, help="Verified artifacts directory")
    parser.add_argument(
        "receipt", type=Path, help="JSON with the frozen commit and artifact hashes"
    )
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    base = json.loads(args.receipt.read_text())
    known = base["artifacts"]
    sha = base["commit"]

    def frozen(resource):
        return subprocess.check_output(
            ["git", "-C", ROOT, "show", sha + ":native/desktop/fonts/" + resource]
        )

    font, license_text = frozen("GeistMono-Regular.ttf"), frozen("GeistMono-OFL.txt")
    assert b"SIL Open Font License, Version 1.1" in license_text
    results = {}
    for suffix in [".zip", ".dmg"]:
        matches = [name for name in known if name.endswith(suffix)]
        assert len(matches) == 1
        path = args.distribution.resolve() / matches[0]
        assert file_hash(path) == known[path.name]["sha256"]
        with tempfile.TemporaryDirectory(prefix="pi-macos-archive-") as temp:
            home = Path(temp).resolve()
            expanded = home / "archive"
            expanded.mkdir()
            with open_archive(path, expanded) as bundle:
                results[suffix[1:]] = inspect(bundle, home, known, font, license_text)
        print(
            "PASS",
            suffix,
            "production window, bundled worker, font and license",
            flush=True,
        )
    assert (
        results["zip"]["bundle_sha256_by_file"]
        == results["dmg"]["bundle_sha256_by_file"]
    )
    files = results["zip"]["bundle_sha256_by_file"]
    for data in results.values():
        data.pop("bundle_sha256_by_file")
    result = {
        "source": sha,
        "archive_checks": results,
        "identical_bundle_files": files,
        "font": {
            "name": "Geist Mono Regular",
            "embedded_ttf_bytes": len(font),
            "embedded_ttf_sha256": digest(font),
            "license": "SIL Open Font License 1.1",
            "bundled_license_sha256": digest(license_text),
        },
    }
    args.output.write_text(json.dumps(result, indent=2) + "\n")


if __name__ == "__main__":
    main()
