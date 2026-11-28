"""Build the Rust UI and its pinned native Pi worker. No npm installation is needed."""
import argparse
import hashlib
import tempfile
import os
import platform
import plistlib
import shutil
import subprocess
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]

def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)

def runtime_source():
    source=ROOT/"native/runtime"
    revision=subprocess.check_output(["git","-C",str(source),"rev-parse","HEAD"],text=True).strip()
    patch=ROOT/"native/patches/desktop-session.patch"
    identity=hashlib.sha256(revision.encode()+patch.read_bytes()).hexdigest()[:20]
    target=ROOT/"target"/("pi-sdk-"+identity)
    if target.is_dir():return target
    target.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-sdk-build-",dir=target.parent) as tmp:
        tree=Path(tmp)/"source"
        run("git","clone","--quiet","--no-checkout","--local",str(source),str(tree))
        run("git","-C",str(tree),"checkout","--quiet","--detach",revision)
        run("git","-C",str(tree),"apply","--whitespace=error",str(patch))
        try:tree.rename(target)
        except OSError:
            if not target.is_dir():raise
    return target

def build(profile="release", bundle=False):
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
    if bundle:
        if platform.system()!="Darwin": raise SystemExit("--app currently builds a macOS application bundle")
        app=target/"pi Desktop.app"/"Contents"
        (app/"MacOS").mkdir(parents=True,exist_ok=True)
        (app/"Resources").mkdir(exist_ok=True)
        shutil.copy2(desktop,app/"MacOS"/desktop.name)
        shutil.copy2(worker,app/"MacOS"/worker.name)
        for source_name, destination in [("LICENSE", "pi-desktop-LICENSE.txt"),
                ("native/runtime/README.md", "pi-rs-README.md"),
                ("native/runtime/vendor/rquickjs-sys/quickjs/LICENSE", "QuickJS-LICENSE.txt")]:
            shutil.copy2(ROOT/source_name,app/"Resources"/destination)
        info={"CFBundleName":"pi Desktop","CFBundleDisplayName":"pi Desktop","CFBundleExecutable":desktop.name,
              "CFBundleIdentifier":"com.pi.desktop.native","CFBundlePackageType":"APPL","CFBundleVersion":"0.8.1",
              "CFBundleShortVersionString":"0.8.1","NSHighResolutionCapable":True}
        with (app/"Info.plist").open("wb") as f:plistlib.dump(info,f)
        # Local builds use an ad-hoc signature; no developer account is required.
        run("codesign","--force","--sign","-",str(app/"MacOS"/worker.name))
        run("codesign","--force","--sign","-",str(app.parent))
        print(app.parent)
    else: print(desktop)

if __name__=="__main__":
    parser=argparse.ArgumentParser()
    parser.add_argument("--debug",action="store_true")
    parser.add_argument("--app",action="store_true")
    args=parser.parse_args()
    build("debug" if args.debug else "release",args.app)
