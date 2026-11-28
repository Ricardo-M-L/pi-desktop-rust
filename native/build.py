"""Build the Rust UI and its pinned native Pi worker. No npm installation is needed."""
import argparse
import hashlib
import tempfile
import os
import platform
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)

def runtime_source(triple=None):
    source=ROOT/"native/runtime"
    revision=subprocess.check_output(["git","-C",str(source),"rev-parse","HEAD"],text=True).strip()
    patches=[ROOT/"native/patches"/name for name in ("desktop-session.patch","desktop-canvas.patch","desktop-usage.patch","desktop-models.patch","desktop-model-catalog.patch")]
    windows = "-windows-" in triple if triple else os.name == "nt"
    if windows:
        patches.extend(ROOT/"native/patches"/name for name in (
            "desktop-windows-network.patch", "desktop-windows-fs-process.patch", "desktop-windows-ipc.patch",
            "desktop-windows-paths.patch", "desktop-windows-terminal.patch",
        ))
    if triple == "x86_64-pc-windows-gnullvm":
        patches.append(ROOT/"native/patches/desktop-windows-gnullvm.patch")
    identity=hashlib.sha256(revision.encode()+b"".join(p.read_bytes() for p in patches)).hexdigest()[:20]
    target=ROOT/"target"/("pi-sdk-"+identity)
    if target.is_dir():return target
    target.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-sdk-build-",dir=target.parent) as tmp:
        tree=Path(tmp)/"source"
        run("git","clone","--quiet","--no-checkout","--local",str(source),str(tree))
        run("git","-C",str(tree),"checkout","--quiet","--detach",revision)
        for patch in patches:
            run("git","-C",str(tree),"apply","--whitespace=error",str(patch))
        try:tree.rename(target)
        except OSError:
            if not target.is_dir():raise
    return target

def build(profile="release", bundle=False, distribution=False, linux_dist=False, windows_dist=False, triple=None, *, linux_appimage=False):
    triple = triple or os.environ.get("CARGO_BUILD_TARGET")
    is_windows = os.name == "nt" if triple is None else "-windows-" in triple
    linux_package = linux_dist or linux_appimage
    if windows_dist and (not is_windows or profile != "release" or bundle or distribution or linux_package):
        raise SystemExit("--windows-dist requires a Windows x64 release build.")
    if (bundle or distribution or linux_package) and triple:
        raise SystemExit("Build macOS and Linux packages on their native host.")
    if linux_package and (platform.system() != "Linux" or bundle or distribution):
        raise SystemExit("Linux packaging requires a native Linux host and a separate run from macOS packaging.")
    if linux_appimage and profile != "release":
        raise SystemExit("--linux-appimage requires a release build.")
    runtime_manifest = ROOT/"native/runtime/Cargo.toml"
    if not runtime_manifest.exists():
        run("git","submodule","update","--init","--depth","1","native/runtime")
    flag = ["--release"] if profile=="release" else []
    if triple:
        flag.extend(["--target", triple])
    target_base = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
    worker_base = ROOT / "target/runtime"
    run("cargo","build","--locked","--target-dir",str(target_base),*flag)
    run("cargo","build","--locked","--manifest-path",str(runtime_source(triple)/"Cargo.toml"),"-p","pi-coding-agent","--bin","pi",
        "--target-dir",str(worker_base),*flag,"--config","profile.release.lto=false","--config","profile.release.codegen-units=16")
    ext=".exe" if is_windows else ""
    if triple:
        target_base = target_base / triple
        worker_base = worker_base / triple
    target=target_base/profile
    worker=target/("pi-runtime"+ext)
    source=worker_base/profile/("pi"+ext)
    shutil.copy2(source,worker)
    desktop=target/("pi-desktop"+ext)
    if windows_dist:
        from windows_dist import package
        search = list((target / "build").glob("webview2-com-sys-*/out/x64"))
        compiler = shutil.which("x86_64-w64-mingw32-clang")
        if compiler:
            search.append(Path(compiler).parent.parent / "x86_64-w64-mingw32/bin")
        print(package(ROOT, desktop, worker, target / "dist", extra_search=search))
    elif linux_package:
        if linux_dist:
            from linux_dist import package as debian_package
            print(debian_package(ROOT, desktop, worker, target / "dist"))
        if linux_appimage:
            from linux_appimage import package as appimage_package
            print(appimage_package(ROOT, desktop, worker, target / "dist"))
    elif bundle or distribution:
        if platform.system() != "Darwin":
            raise SystemExit("The macOS package requires a macOS host.")
        from macos_dist import bundle_app, package
        app = bundle_app(ROOT, target, desktop, worker)
        print(app)
        if distribution:
            package(app, target / "dist")
    else:
        print(desktop)

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--debug",action="store_true")
    parser.add_argument("--app",action="store_true")
    parser.add_argument("--mac-dist",action="store_true",help="Build and verify a locally signed macOS DMG and ZIP")
    parser.add_argument("--linux-deb",action="store_true",help="Build a host-native Debian package and SHA-256 checksum")
    parser.add_argument("--linux-appimage",action="store_true",help="Build a host-native Linux AppImage and SHA-256 checksum")
    parser.add_argument("--windows-dist",action="store_true",help="Package x64 Windows installer and portable executables")
    parser.add_argument("--target",help="Rust compilation target triple for cross-building")
    args=parser.parse_args()
    build("debug" if args.debug else "release",args.app,args.mac_dist,args.linux_deb,args.windows_dist,args.target,linux_appimage=args.linux_appimage)
