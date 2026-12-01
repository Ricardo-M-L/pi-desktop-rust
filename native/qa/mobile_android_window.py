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

    def words(self, lang="eng", *, screen=None, mode=6):
        tsv = subprocess.check_output(["tesseract", "stdin", "stdout", "-l", lang, "--psm", str(mode), "tsv"],
                                      input=screen if screen is not None else self.screen(), timeout=10, stderr=subprocess.DEVNULL).decode()
        return [row for row in csv.DictReader(io.StringIO(tsv), delimiter="\t") if row["text"].strip()]

    def locate(self, label, *, exact_line=False):
        lang = "chi_sim+eng" if any(ord(c) > 127 for c in label) else "eng"
        screen = self.screen()
        for mode in (6, 3):
            words = self.words(lang, screen=screen, mode=mode)
            point = self.match(words, label, exact_line)
            if point:
                return point
        return None

    @staticmethod
    def match(words, label, exact_line):
        normalize = lambda text: "".join(c for c in text.casefold() if c.isalnum())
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
                start, end = 3 * height // 4, height // 3
                if scroll == "up":
                    start, end = end, start
                self.adb("shell", "input", "swipe", str(width // 2), str(start),
                         str(width // 2), str(end), "330")
            time.sleep(.18)
        raise RuntimeError("Android window did not show " + label + ". Screen words: " +
                           " ".join(w["text"] for w in self.words())[:500])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ["desktop", "worker", "apk", "output"]:
        parser.add_argument(name, type=Path)
    parser.add_argument("--live", action="store_true", help="Exercise a streamed reply from a controlled local model")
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
        previous_mode = phone.adb("shell", "cmd", "uimode", "night").decode().strip().split()[-1]
        phone.adb("shell", "cmd", "uimode", "night", "no")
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
            (args.output / "pairing.png").write_bytes(phone.screen())
            phone.find("English", tap=True)
            phone.find("简体中文", tap=True)
            phone.find("复制配对链接")
            (args.output / "pairing-zh.png").write_bytes(phone.screen())
            phone.find("简体中文", tap=True)
            phone.find("English", tap=True)
            check("English and Chinese pairing controls render and switch on the device")
            phone.find("Pair desktop", tap=True, exact_line=True)
            phone.find("Share a project")
            wait_for(lambda: any(d["state"] == "online" for d in state(desktop, log, running=True)["devices"]),
                     desktop, "Android did not authenticate", log)
            check("Android pairing intent, touch confirmation and encrypted desktop authentication")
            click("Mobile share " + str(project))
            phone.find("project", tap=True, exact_line=True)
            phone.find("Allowed history")
            (args.output / "sessions.png").write_bytes(phone.screen())
            phone.find("Allowed history", tap=True)
            phone.find("Branches", tap=True)
            phone.find("Current branch")
            phone.find("25 turns")
            phone.find("Question 24")
            (args.output / "branches.png").write_bytes(phone.screen())
            phone.find("Back", tap=True)
            check("Shared session branches show the current tip, turn count and saved title")
            phone.find("Earlier turns", tap=True, scroll="up")
            phone.find("Question 0")
            check("Project grant, session selection and historical pagination")
            phone.find("evidence.txt", tap=True, scroll=True)
            phone.find("SAVED-TOOL-RESULT")
            (args.output / "tool-detail.png").write_bytes(phone.screen())
            phone.adb("shell", "cmd", "uimode", "night", "yes")
            phone.find("SAVED-TOOL-RESULT")
            from AppKit import NSBitmapImageRep, NSColorSpace
            from Foundation import NSData
            def luminance(image):
                rep = NSBitmapImageRep.imageRepWithData_(NSData.dataWithBytes_length_(image, len(image)))
                width, height = int(rep.pixelsWide()), int(rep.pixelsHigh())
                def red(x, y):
                    return rep.colorAtX_y_(x, y).colorUsingColorSpace_(NSColorSpace.deviceRGBColorSpace()).redComponent()
                content = red(width // 2, height // 3)
                # Sample the system clock and its background across the top left.
                clock = [red(x, y) for y in range(2, max(4, height // 40), 2)
                         for x in range(2, width // 7, 2)]
                return content, max(clock) - min(clock)
            deadline = time.monotonic() + 5
            while time.monotonic() < deadline:
                dark = phone.screen()
                background, contrast = luminance(dark)
                if background < .3 and contrast > .45:
                    break
                time.sleep(.15)
            light, light_contrast = luminance((args.output / "tool-detail.png").read_bytes())
            assert light > .75 and light_contrast > .45 and background < .3 and contrast > .45, (light, light_contrast, background, contrast)
            (args.output / "tool-detail-dark.png").write_bytes(dark)
            phone.adb("shell", "cmd", "uimode", "night", "no")
            check("Android light and dark themes preserve the open tool and keep the system clock legible")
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
            if args.live:
                from paste_resources import send
                click("Mobile share " + str(project))
                phone.find("project", tap=True, exact_line=True)
                click("Back from settings")
                click("New session")
                def submit(text):
                    send(desktop, "FOCUS_PASTE_FIXTURE")
                    send(desktop, "TYPE " + text)
                    click("Submit composer")
                submit("Review the build settings")
                phone.find("Review the build settings", tap=True)
                phone.find("The build reads its settings")
                submit("How can I verify the build?")
                assert model.in_second.wait(15)
                phone.find("Generating reply")
                phone.find("The test suite passed")
                assert phone.locate("cargo test") is None
                question = phone.locate("How can I verify")
                answer = phone.locate("The test suite passed")
                status_line = phone.locate("Generating reply")
                assert question and answer and status_line
                assert question[0] > answer[0] and question[1] < answer[1] < status_line[1]
                (args.output / "live-partial.png").write_bytes(phone.screen())
                model.finish_second.set()
                phone.find("cargo test")
                deadline = time.monotonic() + 5
                while phone.locate("Generating reply") and time.monotonic() < deadline:
                    time.sleep(.2)
                assert phone.locate("Generating reply") is None
                (args.output / "live-complete.png").write_bytes(phone.screen())
                phone.adb("shell", "cmd", "uimode", "night", "yes")
                phone.find("Verification")
                phone.find("cargo test")
                dark_answer = phone.screen()
                assert luminance(dark_answer)[0] < .3
                (args.output / "live-complete-dark.png").write_bytes(dark_answer)
                check("Open Android conversation shows partial text, then the finished Markdown answer in light and dark mode")
                phone.find("Copy", tap=True)
                phone.adb("shell", "am", "start", "-W", "-a", "android.settings.SETTINGS")
                phone.find("Search settings", tap=True)
                phone.adb("shell", "input", "keyevent", "KEYCODE_PASTE")
                phone.find("cargo test")
                # Android Settings exposes the actual editable field through UI Automator.
                import xml.etree.ElementTree as ET
                phone.adb("shell", "uiautomator", "dump", "/data/local/tmp/pi-clipboard-qa.xml")
                tree = ET.fromstring(phone.adb("shell", "cat", "/data/local/tmp/pi-clipboard-qa.xml"))
                assert any(n.get("class") == "android.widget.EditText" and n.get("text") == "cargo test --locked"
                           for n in tree.iter("node"))
                check("Tapping Copy on the code block places the exact command on the Android system clipboard")

        except Exception:
            (args.output / "failure.png").write_bytes(phone.screen())
            print("Desktop device states", [d["state"] for d in state(desktop,log,running=True)["devices"]], flush=True)
            raise
        finally:
            phone.adb("shell", "am", "force-stop", app)
            phone.adb("reverse", "--remove", route)
            if previous_mode in ("yes", "no", "auto"):
                phone.adb("shell", "cmd", "uimode", "night", previous_mode)

    if args.live:
        from mobile_library_watch import gated_model
        with gated_model(rich=True) as model:
            run(args.desktop.resolve(), args.worker.resolve(), provider_port=model.server_port, android_window=workflow)
    else:
        run(args.desktop.resolve(), args.worker.resolve(), android_window=workflow)
    report = {"device":phone.adb("shell","getprop","ro.build.fingerprint").decode().strip(),
              "apk_sha256": file_hash(args.apk), "desktop_sha256": file_hash(args.desktop),
              "worker_sha256": file_hash(args.worker), "checks": checks}
    (args.output / "verification.json").write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
