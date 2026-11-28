"""Assemble two host-built Linux executables into a Debian package using dpkg-dev."""
import fcntl
import hashlib
import json
import mmap
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

PACKAGE = "pi-desktop"
APP_ID = "com.pi.desktop"
DEBIAN_ARCH = {62: "amd64", 183: "arm64"}
ENTRY = f"""[Desktop Entry]
Type=Application
Name=pi Desktop
Comment=Desktop client for the Pi coding agent
Exec=pi-desktop
Icon={APP_ID}
Terminal=false
Categories=Development;
StartupWMClass={APP_ID}
"""


def elf_arch(path):
    with path.open("rb") as exe:
        header = exe.read(64)
    if (len(header) != 64 or header[:7] != b"\x7fELF\x02\x01\x01"
            or header[7] not in (0, 3) or int.from_bytes(header[16:18], "little") not in (2, 3)):
        raise ValueError(f"Expected a 64-bit little-endian Linux executable: {path}")
    machine = int.from_bytes(header[18:20], "little")
    if machine not in DEBIAN_ARCH:
        raise ValueError(f"Unsupported ELF machine {machine} in {path}")
    return DEBIAN_ARCH[machine]


def sha256(path):
    digest = hashlib.sha256()
    with path.open("rb") as source:
        for chunk in iter(lambda: source.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def install(src, dest, mode):
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dest)
    dest.chmod(mode)


def package(root, desktop, worker, out_dir, version=None):
    if version is None:
        metadata = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=root
        ))
        version = next(p["version"] for p in metadata["packages"] if p["name"] == "pi-desktop-native")
    subprocess.run(["dpkg", "--validate-version", version], check=True)
    arch = elf_arch(desktop)
    if elf_arch(worker) != arch:
        raise ValueError("The desktop and worker ELF architectures differ")
    if arch != subprocess.check_output(["dpkg", "--print-architecture"], text=True).strip():
        raise ValueError(f"Package these {arch} binaries on a matching Debian build host")
    with desktop.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as exe:
        if exe.find(b"PI_DESKTOP_QA_INPUT") != -1:
            raise ValueError("Use a production build of the desktop for distribution")

    out_dir.mkdir(parents=True, exist_ok=True)
    dest = out_dir / f"{PACKAGE}_{version}_{arch}.deb"
    # Stage next to the destination so a failed build cannot replace a working artifact.
    with tempfile.TemporaryDirectory(prefix=".pi-deb-", dir=out_dir) as name:
        temp = Path(name).resolve()
        stage = temp / "package"
        lib = stage / "usr/lib" / PACKAGE
        install(desktop, lib / "pi-desktop", 0o755)
        install(worker, lib / "pi-runtime", 0o755)
        command = stage / "usr/bin/pi-desktop"
        command.parent.mkdir(parents=True)
        command.symlink_to("../lib/pi-desktop/pi-desktop")
        share = stage / "usr/share"
        entry = share / "applications" / (APP_ID + ".desktop")
        entry.parent.mkdir(parents=True)
        entry.write_text(ENTRY)
        install(root / "resources/icon.svg", share / "icons/hicolor/scalable/apps" / (APP_ID + ".svg"), 0o644)
        docs = share / "doc" / PACKAGE
        install(root / "LICENSE", docs / "copyright", 0o644)
        install(root / "native/desktop/fonts/GeistMono-OFL.txt", docs / "GeistMono-OFL.txt", 0o644)
        install(root / "native/desktop/fonts/NOTO-COPYRIGHT", docs / "Noto-Symbols-COPYRIGHT", 0o644)
        install(root / "native/vendor/egui-winit/LICENSE-MIT", docs / "egui-winit-LICENSE", 0o644)
        install(root / "native/vendor/vt100/LICENSE", docs / "vt100-LICENSE", 0o644)
        install(root / "native/runtime/README.md", docs / "pi-rs-README.md", 0o644)
        install(root / "native/runtime/vendor/rquickjs-sys/quickjs/LICENSE", docs / "QuickJS-LICENSE", 0o644)
        control_source = temp / "debian/control"
        control_source.parent.mkdir()
        control_source.write_text(f"Source: {PACKAGE}\nSection: devel\nPriority: optional\n\n"
                                  f"Package: {PACKAGE}\nArchitecture: any\nDescription: Native Pi desktop client\n")
        # Let the build distribution supply accurate sonames and symbol-derived minimum versions.
        shlibs = subprocess.check_output(["dpkg-shlibdeps", "-O", "-e" + str(lib / "pi-desktop"),
                                          "-e" + str(lib / "pi-runtime")], cwd=temp, text=True)
        generated = next(line.removeprefix("shlibs:Depends=") for line in shlibs.splitlines()
                         if line.startswith("shlibs:Depends="))
        dependencies = [value for value in generated.split(", ") if value]
        for runtime in ("git", "xdg-utils", "libegl1", "libgl1", "libxkbcommon0", "libxkbcommon-x11-0"):
            if all(value.split(" ")[0] != runtime for value in dependencies):
                dependencies.append(runtime)
        installed_kib = sum((p.stat().st_size + 1023) // 1024 for p in stage.rglob("*")
                            if p.is_file() and not p.is_symlink())
        control = stage / "DEBIAN/control"
        control.parent.mkdir()
        control.write_text(f"Package: {PACKAGE}\nVersion: {version}\nArchitecture: {arch}\n"
                           "Section: devel\nPriority: optional\nMaintainer: Local package builder <root@localhost>\n"
                           f"Installed-Size: {installed_kib}\nDepends: {', '.join(dependencies)}\n"
                           "Recommends: xdg-desktop-portal, fonts-noto-cjk\n"
                           "Description: Native desktop client for the Pi coding agent\n"
                           " Includes the graphical client and its matching Pi worker.\n")
        epoch = os.environ.get("SOURCE_DATE_EPOCH", "0")
        stamp = int(epoch)
        for p in [*stage.rglob("*"), stage]:
            if p.is_dir():
                p.chmod(0o755)
            elif p in (control, entry):
                p.chmod(0o644)
            os.utime(p, (stamp, stamp), follow_symlinks=False)
        artifact = temp / dest.name
        subprocess.run(["dpkg-deb", "--root-owner-group", "--uniform-compression", "-Zxz",
                        "--build", stage, artifact], env={**os.environ, "SOURCE_DATE_EPOCH": epoch}, check=True)
        subprocess.run(["dpkg-deb", "--info", artifact], stdout=subprocess.DEVNULL, check=True)
        checksum = temp / (dest.name + ".sha256")
        checksum.write_text(f"{sha256(artifact)}  {dest.name}\n")
        directory = os.open(out_dir, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(directory, fcntl.LOCK_EX)
            # An interrupted publish can leave the checksum absent; an old checksum must not survive.
            (out_dir / checksum.name).unlink(missing_ok=True)
            os.replace(artifact, dest)
            os.replace(checksum, out_dir / checksum.name)
        finally:
            os.close(directory)
    return dest
