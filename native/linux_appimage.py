"""Build a type-2 AppImage for the native desktop and its sibling Pi worker."""
import fcntl
import mmap
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import tomllib
import urllib.request

from linux_dist import APP_ID, ENTRY, elf_arch, install, sha256

# Immutable GitHub release asset IDs and the corresponding upstream SHA-256 digests.
# https://github.com/AppImage/type2-runtime/releases/tag/continuous
RUNTIMES = {
    "amd64": ("x64", 657374641, "617aa77314d57c8b8e4fae9c3f0b35af7b30d5529cb69e98f64f92510ed98a46"),
    "arm64": ("arm64", 657373827, "9a72a744d221576c9347ec074243acc5c3c7568896b12714e0e82e9f0bf47900"),
}


def package(root, desktop, worker, out_dir, *, runtime=None):
    """Use mksquashfs and librsvg on a Linux build host; runtime can be supplied offline."""
    arch = elf_arch(desktop)
    if elf_arch(worker) != arch:
        raise ValueError("The desktop and worker ELF architectures differ")
    with desktop.open("rb") as stream, mmap.mmap(stream.fileno(), 0, access=mmap.ACCESS_READ) as exe:
        if exe.find(b"PI_DESKTOP_QA_INPUT") != -1:
            raise ValueError("Use a production desktop for distribution")
    with (root / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["package"]["version"]
    if not version or any(c not in "0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ-+." for c in version):
        raise ValueError("Invalid package version")
    arch_label, asset, expected = RUNTIMES[arch]
    out_dir.mkdir(parents=True, exist_ok=True)
    dest = out_dir / f"pi-Desktop-{version}-{arch_label}.AppImage"
    with tempfile.TemporaryDirectory(prefix=".pi-appimage-", dir=out_dir) as name:
        work = Path(name).resolve()
        selected = runtime or os.environ.get("PI_APPIMAGE_RUNTIME")
        if selected is None:
            selected = work / "runtime"
            request = urllib.request.Request(
                f"https://api.github.com/repos/AppImage/type2-runtime/releases/assets/{asset}",
                headers={"Accept": "application/octet-stream"},
            )
            with urllib.request.urlopen(request, timeout=30) as response, selected.open("wb") as target:
                shutil.copyfileobj(response, target)
        selected = Path(selected)
        if sha256(selected) != expected or elf_arch(selected) != arch:
            raise ValueError(f"Expected the pinned {arch} AppImage type-2 runtime")

        appdir = work / "AppDir"
        share = appdir / "usr/share"
        install(desktop, appdir / "usr/bin/pi-desktop", 0o755)
        install(worker, appdir / "usr/bin/pi-runtime", 0o755)
        (appdir / "AppRun").symlink_to("usr/bin/pi-desktop")
        desktop_entry = share / "applications" / (APP_ID + ".desktop")
        desktop_entry.parent.mkdir(parents=True)
        desktop_entry.write_text(ENTRY)
        desktop_entry.chmod(0o644)
        subprocess.run(["desktop-file-validate", desktop_entry], check=True)
        (appdir / desktop_entry.name).symlink_to(desktop_entry.relative_to(appdir))
        icon = share / "icons/hicolor/scalable/apps" / (APP_ID + ".svg")
        install(root / "resources/icon.svg", icon, 0o644)
        (appdir / icon.name).symlink_to(icon.relative_to(appdir))
        thumbnail = share / "icons/hicolor/256x256/apps" / (APP_ID + ".png")
        thumbnail.parent.mkdir(parents=True)
        subprocess.run(["rsvg-convert", "--width=256", "--height=256", "-o", thumbnail, icon], check=True)
        thumbnail.chmod(0o644)
        (appdir / ".DirIcon").symlink_to(thumbnail.relative_to(appdir))
        docs = share / "doc/pi-desktop"
        for src, target in (
            ("LICENSE", "copyright"),
            ("native/linux/AppImage-runtime-LICENSE", "AppImage-runtime-LICENSE"),
            ("native/desktop/fonts/NOTO-COPYRIGHT", "Noto-Symbols-COPYRIGHT"),
            ("native/vendor/egui-winit/LICENSE-MIT", "egui-winit-LICENSE"),
            ("native/vendor/vt100/LICENSE", "vt100-LICENSE"),
            ("native/runtime/README.md", "pi-rs-README.md"),
            ("native/runtime/vendor/rquickjs-sys/quickjs/LICENSE", "QuickJS-LICENSE"),
        ):
            install(root / src, docs / target, 0o644)
        for directory in [appdir, *(p for p in appdir.rglob("*") if p.is_dir())]:
            directory.chmod(0o755)
        image = work / "appdir.squashfs"
        epoch = str(int(os.environ.get("SOURCE_DATE_EPOCH", "0")))
        environment = os.environ.copy()
        # mksquashfs rejects combined SOURCE_DATE_EPOCH and explicit timestamp flags.
        environment.pop("SOURCE_DATE_EPOCH", None)
        subprocess.run(["mksquashfs", appdir, image, "-noappend", "-all-root", "-no-xattrs",
                        "-no-progress", "-comp", "zstd", "-mkfs-time", epoch, "-all-time", epoch],
                       env=environment, check=True)
        artifact = work / dest.name
        with artifact.open("wb") as result:
            for part in (selected, image):
                with part.open("rb") as stream:
                    shutil.copyfileobj(stream, result, length=1024 * 1024)
        artifact.chmod(0o755)
        # Verify where the runtime expects its image and the exact shipped executable bytes.
        offset = selected.stat().st_size
        subprocess.run(["unsquashfs", "-s", "-offset", str(offset), artifact], check=True,
                       stdout=subprocess.DEVNULL)
        for member, binary in (("pi-desktop", desktop), ("pi-runtime", worker)):
            with (work / "member").open("wb") as member_file:
                subprocess.run(["unsquashfs", "-cat", "-offset", str(offset), artifact,
                                f"usr/bin/{member}"], stdout=member_file, check=True)
            if sha256(work / "member") != sha256(binary):
                raise ValueError(f"AppImage content differs for {member}")
        checksum = work / (dest.name + ".sha256")
        checksum.write_text(f"{sha256(artifact)}  {dest.name}\n")
        directory = os.open(out_dir, os.O_RDONLY | os.O_DIRECTORY)
        try:
            fcntl.flock(directory, fcntl.LOCK_EX)
            (out_dir / checksum.name).unlink(missing_ok=True)
            os.replace(artifact, dest)
            os.replace(checksum, out_dir / checksum.name)
        finally:
            os.close(directory)
    return dest
