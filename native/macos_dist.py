"""Build local macOS disk images and ZIP archives from a verified Pi app bundle."""

import ctypes
import hashlib
import json
import mmap
import os
from pathlib import Path
import platform
import plistlib
import shutil
import subprocess
import tempfile


def install_icon(source, resources):
    """Rasterize the upstream icon at Apple's standard and Retina resolutions."""
    with tempfile.TemporaryDirectory(prefix="pi-icon-") as temp:
        work = Path(temp)
        iconset = work / "Pi.iconset"
        iconset.mkdir()
        for size in (16, 32, 128, 256, 512):
            for scale in (1, 2):
                pixels = str(size * scale)
                suffix = "@2x" if scale == 2 else ""
                image = iconset / f"icon_{size}x{size}{suffix}.png"
                subprocess.run(
                    [
                        "sips",
                        "-s",
                        "format",
                        "png",
                        "-z",
                        pixels,
                        pixels,
                        source,
                        "--out",
                        image,
                    ],
                    check=True,
                    stdout=subprocess.DEVNULL,
                )
        subprocess.run(
            ["iconutil", "-c", "icns", "-o", resources / "Pi.icns", iconset], check=True
        )


def bundle_app(root, target, desktop, worker):
    # An interrupted build must leave the previously signed bundle usable.
    dest = target / "pi Desktop.app"
    with tempfile.TemporaryDirectory(prefix="pi-bundle-", dir=target) as temp:
        staged = Path(temp) / dest.name
        assemble(root, staged, desktop, worker)
        verify_bundle(staged)
        if dest.exists():
            libc = ctypes.CDLL("/usr/lib/libSystem.B.dylib", use_errno=True)
            swap = libc.renamex_np
            swap.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint]
            swap.restype = ctypes.c_int
            if swap(os.fsencode(staged), os.fsencode(dest), 2) != 0:  # RENAME_SWAP
                error = ctypes.get_errno()
                raise OSError(error, os.strerror(error), str(dest))
        else:
            staged.rename(dest)
    return dest


def assemble(root, app, desktop, worker):
    macos = app / "Contents/MacOS"
    resources = app / "Contents/Resources"
    macos.mkdir(parents=True, exist_ok=True)
    resources.mkdir(parents=True, exist_ok=True)
    for path in (desktop, worker):
        shutil.copy2(path, macos / path.name)
    # QA builds expose a stdin driver for synthetic pointer and keyboard events.
    # Check the copied executable in case another local Cargo build used the same target.
    with (macos / desktop.name).open("rb") as f:
        with mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as executable:
            if executable.find(b"PI_DESKTOP_QA_INPUT") != -1:
                raise ValueError(
                    "Cannot package the QA-input executable. Build the production desktop."
                )
    for source, destination in [
        ("LICENSE", "pi-desktop-LICENSE.txt"),
        ("native/desktop/fonts/GeistMono-OFL.txt", "GeistMono-OFL.txt"),
        ("native/vendor/vt100/LICENSE", "vt100-LICENSE.txt"),
        ("native/vendor/egui-winit/LICENSE-MIT", "egui-winit-LICENSE.txt"),
        ("native/desktop/canvas/prototype/vendor/LICENSES.txt", "Canvas-LICENSES.txt"),
        ("native/desktop/preferences/right_panels/icons/LICENSES.txt", "Icon-LICENSES.txt"),
        ("native/runtime/README.md", "pi-rs-README.md"),
        ("native/runtime/vendor/rquickjs-sys/quickjs/LICENSE", "QuickJS-LICENSE.txt"),
    ]:
        shutil.copy2(root / source, resources / destination)
    install_icon(root / "resources/icon.svg", resources)
    metadata = json.loads(
        subprocess.check_output(
            ["cargo", "metadata", "--no-deps", "--locked", "--format-version", "1"],
            cwd=root,
        )
    )
    version = next(
        p["version"] for p in metadata["packages"] if p["name"] == "pi-desktop-native"
    )
    info = {
        "CFBundleIconFile": "Pi.icns",
        "LSApplicationCategoryType": "public.app-category.developer-tools",
        "CFBundleName": "pi Desktop",
        "CFBundleDisplayName": "pi Desktop",
        "CFBundleExecutable": desktop.name,
        "CFBundleIdentifier": "com.pi.desktop.native",
        "CFBundlePackageType": "APPL",
        "CFBundleVersion": version,
        "CFBundleShortVersionString": version,
        "NSHighResolutionCapable": True,
        "NSMicrophoneUsageDescription": "Record dictation for the current Pi conversation.",
    }
    with (app / "Contents/Info.plist").open("wb") as f:
        plistlib.dump(info, f)
    identity = os.environ.get("PI_MAC_SIGN_IDENTITY") or "-"
    profile = os.environ.get("PI_MAC_NOTARY_PROFILE")
    if profile and identity == "-":
        raise ValueError("PI_MAC_NOTARY_PROFILE requires a Developer ID signing identity")
    signing = ["codesign", "--force", "--sign", identity]
    if identity != "-":
        signing.extend(["--options", "runtime", "--timestamp"])
    subprocess.run([*signing, macos / worker.name], check=True)
    subprocess.run([*signing, app], check=True)
    if profile:
        with tempfile.TemporaryDirectory(prefix="pi-notary-") as temporary:
            submission = Path(temporary) / "app.zip"
            subprocess.run(["ditto", "-c", "-k", "--keepParent", app, submission], check=True)
            notarize(submission, app, profile)


def notarize(submission, ticket_target, profile):
    print(f"Submitting {submission.name} for Apple notarization", flush=True)
    reply = json.loads(subprocess.check_output([
        "xcrun", "notarytool", "submit", submission, "--keychain-profile", profile,
        "--wait", "--output-format", "json",
    ], text=True))
    print(f"Apple notarization {reply['id']}: {reply['status']}", flush=True)
    if reply["status"] != "Accepted":
        raise RuntimeError(f"Notarization failed for {submission.name}: {reply['id']}")
    subprocess.run(["xcrun", "stapler", "staple", ticket_target], check=True)
    subprocess.run(["xcrun", "stapler", "validate", ticket_target], check=True)


def verify_bundle(bundle):
    for executable in ("pi-desktop", "pi-runtime"):
        path = bundle / "Contents/MacOS" / executable
        subprocess.run(["codesign", "--verify", "--strict", path], check=True)
    subprocess.run(["codesign", "--verify", "--strict", "--deep", bundle], check=True)


def package(bundle, destination):
    verify_bundle(bundle)
    with (bundle / "Contents/Info.plist").open("rb") as info:
        version = plistlib.load(info)["CFBundleShortVersionString"]
    architectures = subprocess.check_output(
        ["lipo", "-archs", bundle / "Contents/MacOS/pi-desktop"], text=True
    ).split()
    worker_arches = subprocess.check_output(
        ["lipo", "-archs", bundle / "Contents/MacOS/pi-runtime"], text=True
    ).split()
    if set(architectures) != set(worker_arches):
        raise ValueError("The desktop and worker must support the same architectures")
    arch = "universal" if len(architectures) > 1 else architectures[0]
    stem = f"pi-Desktop-Rust-{version}-{arch}"
    destination.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-dist-", dir=destination) as temp:
        work = Path(temp)
        image_root = work / "volume"
        image_root.mkdir()
        zip_path = work / f"{stem}.zip"
        dmg_path = work / f"{stem}.dmg"
        subprocess.run(
            ["ditto", "-c", "-k", "--sequesterRsrc", "--keepParent", bundle, zip_path],
            check=True,
        )
        subprocess.run(["ditto", bundle, image_root / bundle.name], check=True)
        (image_root / "Applications").symlink_to("/Applications")
        # hdiutil can underestimate APFS-cloned binaries when deriving HFS volume size.
        # Size by logical bytes and leave room for the catalog and allocation blocks.
        logical = sum(path.stat().st_size for path in bundle.rglob("*") if path.is_file())
        volume_mib = (logical * 5 // 4 + (40 << 20)) // (1 << 20) + 1
        subprocess.run(
            [
                "hdiutil",
                "create",
                "-size", f"{volume_mib}m",
                "-volname",
                "pi Desktop",
                "-srcfolder",
                image_root,
                "-format",
                "UDZO",
                dmg_path,
            ],
            check=True,
        )
        subprocess.run(
            ["hdiutil", "verify", dmg_path], check=True, stdout=subprocess.DEVNULL
        )
        identity = os.environ.get("PI_MAC_SIGN_IDENTITY")
        if identity and identity != "-":
            subprocess.run(["codesign", "--force", "--timestamp", "--sign", identity, dmg_path], check=True)
        profile = os.environ.get("PI_MAC_NOTARY_PROFILE")
        if profile:
            notarize(dmg_path, dmg_path, profile)
        extracted = work / "expanded"
        subprocess.run(["ditto", "-x", "-k", zip_path, extracted], check=True)
        verify_bundle(extracted / bundle.name)
        mount = work / "mounted"
        mount.mkdir()
        subprocess.run(
            [
                "hdiutil",
                "attach",
                "-readonly",
                "-nobrowse",
                "-mountpoint",
                mount,
                dmg_path,
            ],
            check=True,
            stdout=subprocess.DEVNULL,
        )
        try:
            verify_bundle(mount / bundle.name)
            if os.readlink(mount / "Applications") != "/Applications":
                raise ValueError("Missing Applications shortcut on the disk image")
            if platform.machine() in architectures:
                subprocess.run(
                    [mount / bundle.name / "Contents/MacOS/pi-desktop", "--version"],
                    check=True,
                )
        finally:
            subprocess.run(
                ["hdiutil", "detach", mount], check=True, stdout=subprocess.DEVNULL
            )
        sums = work / f"{stem}.sha256"
        with sums.open("w", encoding="utf-8") as output:
            for path in (dmg_path, zip_path):
                digest = hashlib.sha256()
                with path.open("rb") as source:
                    for chunk in iter(lambda: source.read(1 << 20), b""):
                        digest.update(chunk)
                output.write(f"{digest.hexdigest()}  {path.name}\n")
        for path in (dmg_path, zip_path, sums):
            target = destination / path.name
            path.replace(target)
            print(target)
