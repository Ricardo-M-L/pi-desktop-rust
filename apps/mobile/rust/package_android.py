"""Build and check the ARM64 NativeActivity APK with the Android SDK and NDK."""
import argparse
import os
from pathlib import Path
import subprocess
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parent
TARGET = "aarch64-linux-android"


def package(args):
    manifest = ROOT / "Cargo.toml"
    config = tomllib.loads(manifest.read_text())["package"]
    android = config["metadata"]["android"]
    api = android["min_sdk_version"]
    candidates = list((args.ndk / "toolchains/llvm/prebuilt").glob("*/bin"))
    if len(candidates) != 1:
        raise ValueError("Expected one host toolchain inside the NDK")
    tools = candidates[0]
    build = args.build_tools.resolve()
    target_dir = Path(os.environ.get("CARGO_TARGET_DIR", ROOT.parents[2] / "target")).resolve()
    env = dict(os.environ, CARGO_TARGET_DIR=str(target_dir))
    linker = str(tools / f"{TARGET}{api}-clang")
    env.update(CC_aarch64_linux_android=linker, CXX_aarch64_linux_android=linker + "++",
               AR_aarch64_linux_android=str(tools / "llvm-ar"),
               CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER=linker)
    flag = "CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS"
    env[flag] = (env.get(flag, "") + " -C link-arg=-Wl,-z,max-page-size=16384").strip()

    def run(*cmd, **kwargs):
        return subprocess.run(cmd, check=True, env=env, **kwargs)

    if "PI_APK_STORE_PASSWORD" not in env:
        raise ValueError("Set PI_APK_STORE_PASSWORD for the signing keystore")
    run("cargo", "build", "--locked", "--release", "--lib", "--target", TARGET,
        "--manifest-path", manifest)
    lib = target_dir / TARGET / "release/libpi_mobile_native.so"
    output = args.output.resolve()
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as temp:
        work = Path(temp)
        stripped = work / lib.name
        run(tools / "llvm-strip", "--strip-unneeded", "-o", stripped, lib)
        headers = run(tools / "llvm-readelf", "-lW", stripped, capture_output=True, text=True).stdout
        alignments = [int(row.split()[-1], 16) for row in headers.splitlines()
                      if row.split()[:1] == ["LOAD"]]
        if not alignments or min(alignments) < 16384:
            raise ValueError("ELF load segment alignment is below 16 KiB")
        symbols = run(tools / "llvm-readelf", "--dyn-syms", stripped, capture_output=True, text=True).stdout
        if "ANativeActivity_onCreate" not in symbols:
            raise ValueError("NativeActivity entry point is missing")
        plain, aligned, signed = [work / name for name in ("plain.apk", "aligned.apk", "signed.apk")]
        version = config["version"]
        major, minor, patch = map(int, version.split("."))
        resources = ROOT.parent / "androidApp/src/main/res"
        run(build / "aapt2", "compile", "-o", work, resources / "mipmap-anydpi/ic_launcher.xml",
            resources / "drawable/ic_launcher_foreground.xml", resources / "values/colors.xml",
            ROOT / "android/res/values/theme.xml", ROOT / "android/res/values-night/theme.xml")
        run(build / "aapt2", "link", "-I", args.android_jar, "--manifest", ROOT / "android/AndroidManifest.xml",
            "--min-sdk-version", str(api), "--target-sdk-version", str(android["target_sdk_version"]),
            "--version-name", version, "--version-code", str(major * 1000000 + minor * 1000 + patch),
            "-o", plain, *sorted(work.glob("*.flat")))
        classes = work / "classes"
        classes.mkdir()
        run("javac", "--release", "8", "-classpath", args.android_jar, "-d", classes,
            *sorted((ROOT / "android/java").rglob("*.java")))
        run(build / "d8", "--min-api", str(api), "--lib", args.android_jar, "--output", work,
            *sorted(classes.rglob("*.class")))
        with zipfile.ZipFile(plain, "a") as apk:
            apk.write(work / "classes.dex","classes.dex", compress_type=zipfile.ZIP_DEFLATED)
            apk.write(stripped, "lib/arm64-v8a/" + lib.name, compress_type=zipfile.ZIP_STORED)
        run(build / "zipalign", "-P", "16", "-f", "4", plain, aligned)
        run(build / "apksigner", "sign", "--ks", args.keystore, "--ks-key-alias", args.alias,
            "--ks-pass", "env:PI_APK_STORE_PASSWORD", "--v4-signing-enabled", "false", "--out", signed, aligned)
        run(build / "apksigner", "verify", "--verbose", signed)
        run(build / "zipalign", "-P", "16", "-c", "4", signed)
        run(build / "aapt2", "dump", "badging", signed)
        signed.replace(output)
    print(output)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    for name in ("ndk", "build-tools", "android-jar", "keystore", "output"):
        p.add_argument("--" + name, type=Path, required=True)
    p.add_argument("--alias", required=True)
    package(p.parse_args())
