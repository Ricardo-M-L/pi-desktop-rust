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
import re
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
            installed = directory.parent / "Applications" / "pi Desktop.app"
            installed.parent.mkdir()
            subprocess.run(["ditto", directory / installed.name, installed], check=True)
        finally:
            subprocess.run(
                ["hdiutil", "detach", directory], check=True, stdout=subprocess.DEVNULL
            )
        yield installed


def inspect(bundle, home, known, font, license_text, release_version=None):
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
        if known is not None:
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
    if release_version:
        assert info["CFBundleShortVersionString"] == release_version
        assert "Authority=Developer ID Application:" in sign and "runtime" in sign
        subprocess.run(["xcrun", "stapler", "validate", bundle], check=True)
        subprocess.run(["spctl", "--assess", "--type", "execute", bundle], check=True)
    else:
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
        "signature": "Developer ID Application" if release_version else "ad-hoc",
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
        "receipt", nargs="?", type=Path, help="JSON with the frozen commit and artifact hashes"
    )
    parser.add_argument("--release-version", help="Verify published-format, notarized ARM64 archives for this version")
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if bool(args.receipt) == bool(args.release_version):
        parser.error("Specify either a build receipt or --release-version")
    if args.receipt:
        base = json.loads(args.receipt.read_text())
        known, sha = base["artifacts"], base["commit"]
        archives = [name for name in known if name.endswith((".dmg", ".zip"))]
    else:
        if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", args.release_version):
            parser.error("Expected a numeric major.minor.patch version")
        known = None
        sha = subprocess.check_output(["git", "-C", ROOT, "rev-parse", "HEAD"], text=True).strip()
        stem = f"pi-Desktop-Rust-{args.release_version}-arm64"
        archives = [stem + suffix for suffix in (".dmg", ".zip")]
        expected = "".join(f"{file_hash(args.distribution / name)}  {name}\n" for name in archives)
        assert (args.distribution / (stem + ".sha256")).read_text() == expected, "Archive checksum mismatch"
        dmg = args.distribution / archives[0]
        subprocess.run(["xcrun", "stapler", "validate", dmg], check=True)
        subprocess.run(["spctl", "--assess", "--type", "open", "--context", "context:primary-signature", dmg], check=True)

    def frozen(resource):
        return subprocess.check_output(
            ["git", "-C", ROOT, "show", sha + ":native/desktop/fonts/" + resource]
        )

    font, license_text = frozen("GeistMono-Regular.ttf"), frozen("GeistMono-OFL.txt")
    assert b"SIL Open Font License, Version 1.1" in license_text
    results = {}
    for suffix in [".zip", ".dmg"]:
        matches = [name for name in archives if name.endswith(suffix)]
        assert len(matches) == 1
        path = args.distribution.resolve() / matches[0]
        if known is not None:
            assert file_hash(path) == known[path.name]["sha256"]
        with tempfile.TemporaryDirectory(prefix="pi-macos-archive-") as temp:
            home = Path(temp).resolve()
            expanded = home / "archive"
            expanded.mkdir()
            with open_archive(path, expanded) as bundle:
                results[suffix[1:]] = inspect(bundle, home, known, font, license_text, args.release_version)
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
        "archive_sha256": {name: file_hash(args.distribution / name) for name in archives},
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
