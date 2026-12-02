"""Build the Android share sender used only on the QA emulator."""
import argparse
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import zipfile

def build(output, tools, android_jar):
    src = Path(__file__).resolve().parent
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as temp:
        work = Path(temp)
        def run(*args):
            subprocess.run(args, check=True, cwd=work, env=env)
        env = dict(os.environ, PI_FIXTURE_PASS=secrets.token_hex(24))
        classes = work / "classes"
        classes.mkdir()
        run("javac", "--release", "8", "-classpath", android_jar, "-d", classes, src / "Sender.java")
        run(tools / "d8", "--min-api", "28", "--lib", android_jar, "--output", work, *classes.rglob("*.class"))
        run(tools / "aapt2", "link", "--manifest", src / "AndroidManifest.xml", "-I", android_jar,
            "--min-sdk-version", "28", "--target-sdk-version", "30", "-o", "sender.apk")
        with zipfile.ZipFile(work / "sender.apk", "a") as apk:
            apk.write(work / "classes.dex", "classes.dex")
        run("keytool", "-genkeypair", "-storetype", "PKCS12", "-keystore", "fixture.p12", "-alias", "qa",
            "-keyalg", "RSA", "-storepass:env", "PI_FIXTURE_PASS", "-dname", "CN=Local Android share QA")
        run(tools / "zipalign", "-f", "4", "sender.apk", "aligned.apk")
        run(tools / "apksigner", "sign", "--ks", "fixture.p12", "--ks-pass", "env:PI_FIXTURE_PASS",
            "--out", output, "aligned.apk")

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for field in ("output", "build_tools", "android_jar"):
        parser.add_argument(field, type=Path)
    a = parser.parse_args()
    build(a.output.resolve(), a.build_tools.resolve(), a.android_jar.resolve())
