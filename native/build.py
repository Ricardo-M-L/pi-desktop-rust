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

def runtime_source():
    source=ROOT/"native/runtime"
    revision=subprocess.check_output(["git","-C",str(source),"rev-parse","HEAD"],text=True).strip()
    patches=[ROOT/"native/patches"/name for name in ("desktop-session.patch","desktop-canvas.patch")]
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

def build(profile="release", bundle=False, distribution=False, linux_dist=False):
    if linux_dist and (platform.system() != "Linux" or bundle or distribution):
        raise SystemExit("--linux-deb requires a native Linux host and a separate run from macOS packaging.")
    runtime_manifest = ROOT/"native/runtime/Cargo.toml"
    if not runtime_manifest.exists():
        run("git","submodule","update","--init","--depth","1","native/runtime")
    flag = ["--release"] if profile=="release" else []
    run("cargo","build","--locked",*flag)
    run("cargo","build","--locked","--manifest-path",str(runtime_source()/"Cargo.toml"),"-p","pi-coding-agent","--bin","pi",
        "--target-dir",str(ROOT/"target/runtime"),*flag,"--config","profile.release.lto=false","--config","profile.release.codegen-units=16")
    ext=".exe" if os.name=="nt" else ""
    target=ROOT/"target"/profile
    worker=target/("pi-runtime"+ext)
    source=ROOT/"target/runtime"/profile/("pi"+ext)
    shutil.copy2(source,worker)
    desktop=target/("pi-desktop"+ext)
    if linux_dist:
        from linux_dist import package
        print(package(ROOT, desktop, worker, target / "dist"))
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
    args=parser.parse_args()
    build("debug" if args.debug else "release",args.app,args.mac_dist,args.linux_deb)
