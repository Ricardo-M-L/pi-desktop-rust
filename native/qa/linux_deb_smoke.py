"""Exercise the .deb packager and dpkg upgrades with small, native C executables.

Run on an arm64 or amd64 Debian build host with cc, dpkg-dev, binutils, and
desktop-file-utils. The install test uses its own empty root and dpkg database.
"""
import configparser
from email.parser import Parser
import hashlib
import io
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "native"))
from linux_dist import package

PACKAGE = "pi-desktop"
APP_ID = "com.pi.desktop"
RUNTIME_DEPS = {"git", "xdg-utils", "libegl1", "libgl1", "libxkbcommon0", "libxkbcommon-x11-0", "libc6"}


def output(*args):
    return subprocess.check_output(args, text=True).strip()


def compile_fixture(directory, role, revision):
    executable = directory / f"{role}-{revision}"
    source = f'#include <stdio.h>\nint main(void) {{ return puts("{role} {revision}") < 0; }}\n'
    subprocess.run(["cc", "-x", "c", "-", "-o", executable], input=source, text=True, check=True)
    assert output(executable) == f"{role} {revision}"
    return executable


def check_rejections(work, desktop, worker, host_arch):
    # Alter only the header to exercise the two preflight errors. All packaged
    # positive fixtures are unmodified compiler output and run on the test host.
    other = work / "other-machine"
    image = bytearray(worker.read_bytes())
    image[18:20] = (62 if host_arch == "arm64" else 183).to_bytes(2, "little")
    other.write_bytes(image)
    for ui, runtime, reason in [(desktop, other, "architectures differ"),
                               (other, other, "matching Debian build host")]:
        try:
            package(ROOT, ui, runtime, work / "rejected", version="1.0")
        except ValueError as exc:
            assert reason in str(exc), str(exc)
        else:
            raise AssertionError(f"Expected rejection: {reason}")
    assert not list((work / "rejected").glob("*.deb"))


def inspect_deb(artifact, desktop, worker, version, host_arch):
    members = output("ar", "t", artifact).splitlines()
    assert members == ["debian-binary", "control.tar.xz", "data.tar.xz"], members
    assert subprocess.check_output(["ar", "p", artifact, "debian-binary"]) == b"2.0\n"
    fields = Parser().parsestr(output("dpkg-deb", "--field", artifact))
    assert (fields["Package"], fields["Version"], fields["Architecture"]) == (PACKAGE, version, host_arch)
    dependencies = {part.strip().split()[0] for part in fields["Depends"].split(",")}
    assert RUNTIME_DEPS <= dependencies, dependencies
    assert int(fields["Installed-Size"]) > 0

    digest = hashlib.sha256(artifact.read_bytes()).hexdigest()
    assert artifact.with_suffix(".deb.sha256").read_text() == f"{digest}  {artifact.name}\n"
    subprocess.run(["sha256sum", "--check", artifact.name + ".sha256"], cwd=artifact.parent, check=True)
    expected_paths = {
        "usr/lib/pi-desktop/pi-desktop": (desktop, 0o755),
        "usr/lib/pi-desktop/pi-runtime": (worker, 0o755),
        f"usr/share/icons/hicolor/scalable/apps/{APP_ID}.svg": (ROOT / "resources/icon.svg", 0o644),
        "usr/share/doc/pi-desktop/copyright": (ROOT / "LICENSE", 0o644),
        "usr/share/doc/pi-desktop/vt100-LICENSE": (ROOT / "native/vendor/vt100/LICENSE", 0o644),
    }
    for member in members[1:]:
        data = subprocess.check_output(["ar", "p", artifact, member])
        with tarfile.open(fileobj=io.BytesIO(data), mode="r:xz") as archive:
            files = {f.name.removeprefix("./"): f for f in archive}
            for entry in files.values():
                assert (entry.uid, entry.gid) == (0, 0), entry
                assert not entry.name.startswith("/") and ".." not in Path(entry.name).parts, entry
                if entry.isdir():
                    assert entry.mode == 0o755, entry
            if member.startswith("control"):
                assert files["control"].isfile() and files["control"].mode == 0o644
                continue
            for name, (src, mode) in expected_paths.items():
                entry = files[name]
                assert entry.isfile() and entry.mode == mode, entry
                assert archive.extractfile(entry).read() == src.read_bytes(), name
            link = files["usr/bin/pi-desktop"]
            assert link.issym() and link.linkname == "../lib/pi-desktop/pi-desktop", link
            entry = files[f"usr/share/applications/{APP_ID}.desktop"]
            assert entry.isfile() and entry.mode == 0o644
            parser = configparser.ConfigParser(interpolation=None)
            parser.read_string(archive.extractfile(entry).read().decode())
            launcher = parser["Desktop Entry"]
            assert launcher["Type"] == "Application" and launcher["Exec"] == "pi-desktop"
            assert launcher["Icon"] == APP_ID and launcher["StartupWMClass"] == APP_ID
            assert "Development" in launcher["Categories"].split(";")
    return digest, dependencies


def upgrade(work, versions, dependencies):
    root = work / "isolated-system"
    admin = root / "var/lib/dpkg"
    (admin / "updates").mkdir(parents=True)
    (admin / "status").touch()
    home = root / "home/fixture"
    home.mkdir(parents=True)
    config = home / ".config/pi-desktop/pi-desktop.json"
    config.parent.mkdir(parents=True)
    state = b'{"keep":"qa user setting"}\n'
    config.write_bytes(state)
    path = os.pathsep.join(["/usr/sbin", "/sbin", os.environ.get("PATH", os.defpath)])
    env = dict(os.environ, HOME=str(home), DPKG_ADMINDIR=str(admin), DPKG_ROOT=str(root), PATH=path)
    # The empty installation root has no operating system packages. Isolate the
    # upgrade test from apt; the package's dependency declarations were checked above.
    options = [f"--root={root}", f"--admindir={admin}", f"--log={work / 'dpkg.log'}",
               "--force-not-root", "--ignore-depends=" + ",".join(sorted(dependencies))]
    for version, artifact in versions:
        subprocess.run(["dpkg", *options, "--install", artifact], env=env, check=True)
        status = subprocess.check_output(
            ["dpkg-query", f"--admindir={admin}", "-W", "-f", "${Status} ${Version}", PACKAGE],
            env=env, text=True,
        )
        assert status == f"install ok installed {version}", status
        command = root / "usr/bin/pi-desktop"
        assert command.resolve() == root / "usr/lib/pi-desktop/pi-desktop"
        assert output(command) == f"desktop {version}"
        assert output(root / "usr/lib/pi-desktop/pi-runtime") == f"worker {version}"
        subprocess.run(["desktop-file-validate", root / f"usr/share/applications/{APP_ID}.desktop"], check=True)
        assert config.read_bytes() == state
    assert f"upgrade {PACKAGE}:" in (work / "dpkg.log").read_text()


def main():
    if sys.platform != "linux":
        raise SystemExit("This smoke test runs with native Debian tools on Linux.")
    host_arch = output("dpkg", "--print-architecture")
    if host_arch not in ("amd64", "arm64"):
        raise SystemExit(f"Unsupported build host: {host_arch}")
    os.environ["LC_ALL"] = "C"
    os.environ["SOURCE_DATE_EPOCH"] = "1700000000"
    with tempfile.TemporaryDirectory(prefix="pi-deb-smoke-") as temporary:
        work = Path(temporary)
        versions = []
        for version in ("1.0", "1.1"):
            desktop = compile_fixture(work, "desktop", version)
            worker = compile_fixture(work, "worker", version)
            artifact = package(ROOT, desktop, worker, work / "dist", version=version)
            digest, dependencies = inspect_deb(artifact, desktop, worker, version, host_arch)
            if not versions:
                check_rejections(work, desktop, worker, host_arch)
                os.utime(desktop, (1750000000, 1750000000))
                rerun = package(ROOT, desktop, worker, work / "repeat", version=version)
                assert rerun.read_bytes() == artifact.read_bytes(), "Rebuild changed the package"
            versions.append((version, artifact))
            print(f"Verified {artifact.name} sha256={digest}", flush=True)
        upgrade(work, versions, dependencies)
    print(f"Passed Debian {host_arch} ELF fixture packaging, reproducibility and isolated upgrade.")


if __name__ == "__main__":
    main()
