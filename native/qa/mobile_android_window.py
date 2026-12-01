"""Drive the installed Rust APK by reading and tapping its rendered Android screen."""
import argparse
import csv
import hashlib
import io
import json
from pathlib import Path
import re
import subprocess
import time

from mobile_library import run
from mobile_pairing import state
from review_resources import wait_for


def file_hash(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


class Phone:
    def __init__(self, adb, serial, server_port):
        self.command = [str(adb), "-P", str(server_port), "-s", serial]
        if not serial.startswith("emulator-") or self.adb("shell", "getprop", "ro.kernel.qemu").strip() != b"1":
            raise ValueError("Select the test Android emulator")

    def adb(self, *args, **kwargs):
        return subprocess.check_output([*self.command, *args], timeout=30, **kwargs)

    def screen(self):
        return self.adb("exec-out", "screencap", "-p")

    def words(self):
        tsv = subprocess.check_output(["tesseract", "stdin", "stdout", "--psm", "6", "tsv"],
                                      input=self.screen(), timeout=10).decode()
        return [row for row in csv.DictReader(io.StringIO(tsv), delimiter="\t") if row["text"].strip()]

    def locate(self, label, *, exact_line=False):
        normalize = lambda text: re.sub(r"[^a-z0-9]", "", text.lower())
        words = self.words()
        wanted = normalize(label)
        def line(word):
            return tuple(word[k] for k in ("block_num", "par_num", "line_num"))
        for i, first in enumerate(words):
            if exact_line and i > 0 and line(words[i - 1]) == line(first):
                continue
            text = ""
            for j, row in enumerate(words[i:], i):
                if line(row) != line(first):
                    break
                text += normalize(row["text"])
                if text == wanted and (not exact_line or j+1 == len(words) or line(words[j+1]) != line(first)):
                    return (int(first["left"]) + int(first["width"]) // 2,
                            int(first["top"]) + int(first["height"]) // 2)
                if not wanted.startswith(text):
                    break
        return None

    def find(self, label, *, tap=False, scroll=False, exact_line=False):
        deadline = time.monotonic() + 18
        while time.monotonic() < deadline:
            point = self.locate(label, exact_line=exact_line)
            if point:
                if tap:
                    self.adb("shell", "input", "swipe", *map(str, point), *map(str, point), "100")
                    time.sleep(.2)
                return
            if scroll:
                # Derive the gesture from the current display resolution.
                size = self.adb("shell", "wm", "size").decode().split()[-1]
                width, height = map(int, size.split("x"))
                self.adb("shell", "input", "swipe", str(width // 2), str(3 * height // 4),
                         str(width // 2), str(height // 2), "400")
            time.sleep(.18)
        raise RuntimeError("Android window did not show " + label + ". Screen words: " +
                           " ".join(w["text"] for w in self.words())[:500])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ["desktop", "worker", "apk", "output"]:
        parser.add_argument(name, type=Path)
    parser.add_argument("--adb", default="adb")
    parser.add_argument("--serial", required=True)
    parser.add_argument("--adb-port", default=5037, type=int)
    args = parser.parse_args()
    phone = Phone(args.adb, args.serial, args.adb_port)
    app = "dev.pi.remote.rust"
    if phone.adb("shell", "getprop", "sys.boot_completed").strip() != b"1":
        raise RuntimeError("The Android emulator has not finished booting")
    phone.adb("install", "-r", str(args.apk.resolve()))
    args.output.mkdir(parents=True, exist_ok=True)
    checks = []

    def check(label):
        checks.append(label)
        print("PASS " + label, flush=True)

    def workflow(desktop, log, click, project, invite, port):
        route = "tcp:" + str(port)
        phone.adb("reverse", route, route)
        try:
            phone.adb("shell", "wm", "dismiss-keyguard")
            # Use the normal intent handler. Keep the temporary pairing token out of logs/argv.
            link = invite.read_text().strip()
            if not re.fullmatch(r"pidesk://pair#[A-Za-z0-9_=-]+", link):
                raise ValueError("Invalid grant link from QA desktop")
            phone.adb("shell", "am", "force-stop", app)
            phone.adb("shell", "sh", input=("am start -W -a android.intent.action.VIEW -d '" +
                                            link + "' -p " + app + "\n").encode())
            phone.find("Pair desktop", exact_line=True)
            time.sleep(.5)
            phone.find("Pair desktop", tap=True, exact_line=True)
            phone.find("Share a project")
            wait_for(lambda: any(d["state"] == "online" for d in state(desktop, log, running=True)["devices"]),
                     desktop, "Android did not authenticate", log)
            check("Android pairing intent, touch confirmation and encrypted desktop authentication")
            click("Mobile share " + str(project))
            phone.find("project", tap=True, exact_line=True)
            phone.find("Allowed history", tap=True)
            phone.find("Earlier turns", tap=True)
            phone.find("Question 0")
            check("Project grant, session selection and historical pagination")
            phone.find("evidence.txt", tap=True, scroll=True)
            phone.find("SAVED-TOOL-RESULT")
            (args.output / "tool-detail.png").write_bytes(phone.screen())
            check("Saved tool detail opened from a timeline tap")
            peers = state(desktop, log, running=True)["devices"]
            assert len(peers) == 1 and peers[0]["state"] == "online"
            device_id = peers[0]["id"]
            phone.adb("shell", "am", "force-stop", app)
            wait_for(lambda: state(desktop, log, running=True)["devices"][0]["state"] == "offline",
                     desktop, "Old connection remained online", log)
            phone.adb("shell", "am", "start", "-W", "-n", app + "/android.app.NativeActivity")
            phone.find("project", tap=True, exact_line=True)
            current = state(desktop, log, running=True)["devices"]
            assert len(current) == 1 and current[0]["state"] == "online" and current[0]["id"] == device_id
            check("Cold launch reuses the Keystore identity and pinned host without a pairing link")
            phone.find("Allowed history", tap=True)
            phone.find("evidence.txt", tap=True, scroll=True)
            phone.find("SAVED-TOOL-RESULT")
            click("Mobile share " + str(project))
            phone.find("Share a project")
            assert phone.locate("SAVED-TOOL-RESULT") is None
            check("Permission withdrawal clears the open tool and session")
        except Exception:
            (args.output / "failure.png").write_bytes(phone.screen())
            print("Desktop device states", [d["state"] for d in state(desktop,log,running=True)["devices"]], flush=True)
            raise
        finally:
            phone.adb("shell", "am", "force-stop", app)
            phone.adb("reverse", "--remove", route)

    run(args.desktop.resolve(), args.worker.resolve(), android_window=workflow)
    report = {"device":phone.adb("shell","getprop","ro.build.fingerprint").decode().strip(),
              "apk_sha256": file_hash(args.apk), "desktop_sha256": file_hash(args.desktop),
              "worker_sha256": file_hash(args.worker), "checks": checks}
    (args.output / "verification.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
