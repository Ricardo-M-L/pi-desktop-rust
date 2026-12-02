"""Validate Camera2 lifecycle, theme changes and foreground scanner costs on a disposable AVD."""
import argparse
import hashlib
import json
from pathlib import Path
import time

from android_resources import sample
from mobile_android_window import Phone


def wait(check, message):
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        if check():
            return
        time.sleep(.15)
    raise RuntimeError(message)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("upstream", "rust", "output"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--adb", type=Path, required=True)
    parser.add_argument("--serial", required=True)
    parser.add_argument("--adb-port", type=int, default=5037)
    parser.add_argument("--seconds", type=float, default=12)
    args = parser.parse_args()
    phone = Phone(args.adb, args.serial, args.adb_port)
    args.output.mkdir(parents=True, exist_ok=True)
    packages = {"rust": "dev.pi.remote.rust", "upstream": "dev.pi.remote"}
    activities = {}
    hashes = {}

    def shell(*command):
        return phone.adb("shell", *command).decode().strip()

    def active(package):
        return package in shell("dumpsys", "media.camera").split("== Camera service events")[0]

    def open_app(package):
        assert "Status: ok" in shell("am", "start", "-W", "-n", activities[package])

    def open_scan(package):
        open_app(package)
        phone.find("Scan to connect", tap=True)
        wait(lambda: active(package), "Scanner did not acquire camera")

    rust = packages["rust"]
    for key, package in packages.items():
        apk = getattr(args, key)
        phone.adb("install", "-r", str(apk.resolve()))
        assert shell("pm", "clear", package) == "Success"
        activities[package] = shell("cmd", "package", "resolve-activity", "--brief", "-a",
                                    "android.intent.action.MAIN", "-c", "android.intent.category.LAUNCHER",
                                    package).splitlines()[-1]
        hashes[key] = hashlib.sha256(apk.read_bytes()).hexdigest()
    mode = shell("cmd", "uimode", "night").split()[-1]
    rows = []
    try:
        shell("wm", "dismiss-keyguard")
        shell("cmd", "uimode", "night", "no")
        open_app(rust)
        phone.find("Scan to connect", tap=True)
        phone.find("Deny", tap=True)
        phone.find("Camera access is required")
        assert not active(rust)
        phone.find("Scan to connect", tap=True)
        phone.find("While using the app", tap=True)
        wait(lambda: active(rust), "Permission grant did not start the camera")
        for theme, setting in (("light", "no"), ("dark", "yes")):
            shell("cmd", "uimode", "night", setting)
            phone.find("Point the camera")
            time.sleep(.8)
            assert active(rust)
            (args.output / f"scanner-{theme}.png").write_bytes(phone.screen())
        shell("input", "keyevent", "4")
        wait(lambda: not active(rust), "System Back kept camera open")
        phone.find("Pair desktop")
        open_scan(rust)
        shell("input", "keyevent", "3")
        wait(lambda: not active(rust), "Background activity kept camera open")
        open_scan(rust)
        phone.find("Back", tap=True)
        wait(lambda: not active(rust), "Visible Back kept camera open")
        shell("cmd", "uimode", "night", "no")
        shell("pm", "grant", packages["upstream"], "android.permission.CAMERA")
        ticks = int(shell("getconf", "CLK_TCK"))
        for pair in range(3):
            for key in (("upstream", "rust") if pair % 2 == 0 else ("rust", "upstream")):
                package = packages[key]
                for other in packages.values():
                    shell("am", "force-stop", other)
                open_scan(package)
                time.sleep(3)
                assert active(package)
                row = sample(shell, package, args.seconds, ticks)
                assert active(package)
                rows.append(dict(pair=pair+1, app=key, **row))
                print(key, row["median_pss_mib"], row["cpu_percent_one_core"], flush=True)
    finally:
        for package in packages.values():
            shell("am", "force-stop", package)
        shell("cmd", "uimode", "night", mode)
    report = {
        "workload": "Foreground camera viewing the emulated sensor with no QR. Package process PSS and CPU, excluding camera service and emulator.",
        "sdk": shell("getprop", "ro.build.version.sdk"), "sha256": hashes, "runs": rows,
    }
    (args.output / "resources.json").write_text(json.dumps(report, indent=2)+"\n")


if __name__ == "__main__":
    main()
