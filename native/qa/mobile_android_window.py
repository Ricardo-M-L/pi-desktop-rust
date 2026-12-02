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


def screenshot_words(screen, lang="eng", mode=6):
    tsv = subprocess.check_output(["tesseract", "stdin", "stdout", "-l", lang, "--psm", str(mode), "tsv"],
                                  input=screen, timeout=10, stderr=subprocess.DEVNULL).decode()
    return [row for row in csv.DictReader(io.StringIO(tsv), delimiter="\t") if row["text"].strip()]


class Phone:
    def __init__(self, adb, serial, server_port):
        self.command = [str(adb), "-P", str(server_port), "-s", serial]
        if not serial.startswith("emulator-") or self.adb("shell", "getprop", "ro.kernel.qemu").strip() != b"1":
            raise ValueError("Select the test Android emulator")

    def adb(self, *args, **kwargs):
        return subprocess.check_output([*self.command, *args], timeout=30, **kwargs)

    def screen(self):
        # SurfaceFlinger can briefly return no frame while the IME replaces its surface.
        deadline = time.monotonic() + 4
        while time.monotonic() < deadline:
            png = self.adb("exec-out", "screencap", "-p")
            if png.startswith(b"\x89PNG\r\n\x1a\n") and png[-8:-4] == b"IEND":
                return png
            time.sleep(.12)
        raise RuntimeError("ADB did not return a complete PNG screen capture")

    def words(self, lang="eng", *, screen=None, mode=6):
        return screenshot_words(screen if screen is not None else self.screen(),lang,mode)

    def locate(self, label, *, exact_line=False, below=None):
        lang = "chi_sim+eng" if any(ord(c) > 127 for c in label) else "eng"
        screen = self.screen()
        for mode in (6, 3):
            words = self.words(lang, screen=screen, mode=mode)
            if below:
                header = self.match(words, below, False)
                if not header:
                    continue
                words = [w for w in words if int(w["top"]) > header[1] + 5]
            point = self.match(words, label, exact_line)
            if point:
                return point
        if label in ("Running", "Restore all"):
            # Accent text can split across OCR lines when a trailing action shares its row.
            # Preserve its text shape, using the red channel where the blue type is darkest.
            from PIL import Image, ImageOps
            red = Image.open(io.BytesIO(screen)).convert("RGB").getchannel("R")
            band = ImageOps.autocontrast(red)
            buf = io.BytesIO()
            band.save(buf, format="PNG")
            return self.match(self.words(lang, screen=buf.getvalue(), mode=11), label, exact_line)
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

    def open_inbox_search(self, back_label):
        # The search icon occupies the trailing 44 dp after the 20 dp screen margin.
        self.find(back_label)
        _, y = self.locate(back_label)
        width = int(self.adb("shell", "wm", "size").decode().split()[-1].split("x")[0])
        dpi = int(self.adb("shell", "wm", "density").decode().split()[-1])
        x = width - round(42 * dpi / 160)
        self.adb("shell", "input", "tap", str(x), str(y))

    def open_fixture_project(self):
        # A cold activity can draw before its first touch is delivered. Retry the
        # navigation only while the project picker itself is still on screen.
        deadline = time.monotonic()+18
        while time.monotonic()<deadline:
            if self.locate("Allowed history"): return
            if self.locate("Refresh projects") and self.locate("project",exact_line=True):
                self.find("project",tap=True,exact_line=True)
            time.sleep(.2)
        raise RuntimeError("Could not open the shared fixture project")

    def open_queue(self, count):
        # The queue event can arrive before the acknowledgement that enables its button.
        label = f"Queued {count}"
        deadline = time.monotonic()+12
        while time.monotonic()<deadline:
            if self.locate("Queued messages"):
                return
            if self.locate(label):
                self.find(label, tap=True)
            time.sleep(.2)
        raise RuntimeError(f"Cannot open the phone queue with {count} pending messages")

    def queue_draft(self, expected_count):
        # Queue mutations can still be awaiting their acknowledgement while the
        # restored draft is visible. Retry the touch until the new count appears.
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            if self.locate(f"Queued {expected_count}") and self.locate("Message"):
                return
            if self.locate("Queue"):
                self.find("Queue", tap=True)
            time.sleep(.2)
        raise RuntimeError(f"The draft did not enter the queue ({expected_count} expected)")

    def type_message(self, text, *, visible=None):
        # The composer moves above the IME after the first touch. Enter text only
        # when Android confirms a connected, visible keyboard for this activity.
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            self.find("Message", tap=True)
            time.sleep(.25)
            if b"mInputShown=true" in self.adb("shell", "dumpsys", "input_method"):
                self.adb("shell", "input", "text", text.replace(" ", "%s"))
                self.find(visible or text)
                return
        raise RuntimeError("Android did not focus the message field")

    def tap_primary(self, label):
        deadline = time.monotonic() + 12
        while time.monotonic() < deadline:
            point = self.primary_position(label)
            if point:
                self.adb("shell", "input", "tap", *map(str, point))
                return
            time.sleep(.15)
        raise RuntimeError("Could not identify the enabled button " + label)

    def primary_position(self, label):
        # Full-screen OCR sometimes omits white lettering on a blue control.
        # Recognize the requested label in each accent band before tapping it.
        from PIL import Image, ImageChops, ImageOps
        screen = Image.open(io.BytesIO(self.screen())).convert("RGB")
        red, _, blue = screen.split()
        mask = ImageChops.subtract(blue, red).point(lambda value: 255 if value > 150 else 0)
        band = None
        for y in range(screen.height + 1):
            bounds = mask.crop((0, y, screen.width, y + 1)).getbbox() if y < screen.height else None
            if bounds and 40 < bounds[2] - bounds[0] < screen.width * .96:
                if band is None:
                    band = [bounds[0], y, bounds[2], y + 1]
                else:
                    band[0], band[2], band[3] = min(band[0], bounds[0]), max(band[2], bounds[2]), y + 1
            elif band:
                x0,y0,x1,y1 = band
                band = None
                if y1-y0 < 20:
                    continue
                dark_ink = screen.getpixel((x0 + 7, (y0+y1)//2))[0] > 60
                crop=ImageOps.grayscale(screen.crop((x0+3,y0+3,x1-3,y1-3)))
                crop=crop.point(lambda v: 0 if (v < 95 if dark_ink else v > 175) else 255)
                crop=ImageOps.expand(crop,10,fill=255)
                chinese = any(ord(c)>127 for c in label)
                if chinese:
                    # Exclude rounded corners and preserve narrow Chinese strokes.
                    dx, dy = (x1-x0)//8, (y1-y0)//5
                    crop = screen.crop((x0+dx, y0+dy, x1-dx, y1-dy)).getchannel("R")
                    if not dark_ink:
                        crop = ImageOps.invert(crop)
                    crop = ImageOps.expand(ImageOps.autocontrast(crop), 10, fill=255)
                    crop=crop.resize((crop.width*3,crop.height*3))
                buf=io.BytesIO()
                crop.save(buf,format="PNG")
                words=self.words("chi_sim" if chinese else "eng",screen=buf.getvalue(),mode=7)
                caption=(" " if not chinese else "").join(w["text"] for w in words)
                if caption.casefold() == label.casefold():
                    return (x0+x1)//2, (y0+y1)//2
        return None

    def find(self, label, *, tap=False, hold=False, scroll=False, exact_line=False, below=None):
        deadline = time.monotonic() + 18
        while time.monotonic() < deadline:
            point = self.locate(label, exact_line=exact_line, below=below)
            if point:
                if tap or hold:
                    self.adb("shell", "input", "swipe", *map(str, point), *map(str, point), "800" if hold else "100")
                    time.sleep(.2)
                return point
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
            phone.find("pi Remote")
            if phone.locate("简体中文"):
                phone.find("简体中文", tap=True)
                phone.find("English", tap=True)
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
            phone.open_fixture_project()
            phone.find("Allowed history")
            (args.output / "sessions.png").write_bytes(phone.screen())
            # Search includes other shared worktrees even when opened from a filtered project.
            child = Path(json.loads((project.parent / "expected.json").read_text())["child"])
            click("Mobile share " + str(child))
            phone.open_inbox_search("Back")
            phone.find("Search sessions")
            wait_for(lambda: b"mInputShown=true" in phone.adb("shell","dumpsys","input_method"),
                     desktop, "Search field did not focus", log)
            phone.adb("shell","input","text","child%sprompt")
            phone.find("Worktree history")
            assert phone.locate("Allowed history") is None
            (args.output / "phone-search-results.png").write_bytes(phone.screen())
            phone.find("Worktree history",tap=True)
            phone.find("CHILD-ANSWER")
            phone.find("Back",tap=True)
            phone.find("Worktree history")
            click("Mobile share " + str(child))
            phone.find("No matching sessions")
            phone.find("Cancel",tap=True)
            phone.find("Allowed history")
            check("Search opens a preview match from another shared worktree, keeps the query on return and removes withdrawn results")
            # The alias is a saved CLI file outside the project's default session folder.
            phone.find("CLI alias", hold=True)
            phone.find("Rename session")
            phone.find("Cancel", tap=True)
            phone.find("CLI alias", hold=True)
            phone.find("Rename session")
            wait_for(lambda: b"mInputShown=true" in phone.adb("shell", "dumpsys", "input_method"),
                     desktop, "Rename editor did not open the keyboard", log)
            phone.adb("shell", "input", "text", "Build%sreview")
            phone.find("Build review")
            (args.output / "phone-rename-keyboard.png").write_bytes(phone.screen())
            phone.tap_primary("Save")
            phone.find("Build review", exact_line=False)
            alias=Path(json.loads((project.parent / "expected.json").read_text())["aliasSession"])
            wait_for(lambda: json.loads(alias.read_text().splitlines()[-1]).get("name")=="Build review",
                     desktop,"Edited title did not reach the owning desktop file",log)
            phone.find("Build review",tap=True)
            phone.find("Branches")
            phone.find("Build review")
            phone.find("Back",tap=True)
            phone.find("Allowed history")
            check("Phone cancels and saves a title on a shared CLI session and reopens the renamed conversation")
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
            phone.open_fixture_project()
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
                phone.open_fixture_project()
                click("Back from settings")
                click("New session")
                def submit(text):
                    send(desktop, "FOCUS_PASTE_FIXTURE")
                    send(desktop, "TYPE " + text)
                    click("Submit composer")
                submit("Review the build settings")
                phone.find("Review the build settings", tap=True)
                phone.find("The build reads its settings")
                phone.type_message("How can I verify the build", visible="How can")
                phone.find("How can")
                (args.output / "phone-composer.png").write_bytes(phone.screen())
                phone.tap_primary("Send")

                assert model.in_second.wait(15)
                phone.find("Generating reply")
                phone.find("The test suite passed")
                assert phone.locate("cargo test") is None
                question = phone.locate("How can")
                answer = phone.locate("The test suite passed")
                status_line = phone.locate("Generating reply")
                assert question and answer and status_line
                assert question[0] > answer[0] and question[1] < answer[1] < status_line[1]
                (args.output / "live-partial.png").write_bytes(phone.screen())
                phone.find("Back",tap=True)
                phone.find("Running")
                (args.output / "phone-running-list.png").write_bytes(phone.screen())
                phone.find("Review the build settings",tap=True)
                phone.find("Generating reply")
                check("The available session list shows an active run and reopens its live reply")
                phone.find("The test suite passed", tap=True)
                phone.find("Share")
                assert phone.locate("Generating reply") is None
                model.finish_second.set()
                phone.find("cargo test")
                phone.find("Actions")
                (args.output / "phone-reply-reader.png").write_bytes(phone.screen())
                phone.find("Back", tap=True)
                phone.find("Message")
                phone.find("The build reads its settings")
                check("An open full-screen reply grows from streamed prose into a rendered code block")
                sessions=project.parent / "agent" / "sessions"
                def saved_prompt():
                    for file in sessions.rglob("*.jsonl"):
                        if file.is_file() and not file.is_symlink():
                            rows=[json.loads(line) for line in file.read_text().splitlines()]
                            user=[r["message"]["content"] for r in rows if r.get("message",{}).get("role")=="user"]
                            if sum("How can I verify the build" in str(text) for text in user)==1:
                                return rows[-1].get("message",{}).get("role")=="assistant"
                    return False
                wait_for(saved_prompt,desktop,"Mobile prompt or reply missing from desktop session",log)
                check("A prompt typed and sent on the installed phone app is stored once in the desktop session with its reply")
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
                phone.adb("shell","am","force-stop",app)
                phone.adb("shell","am","start","-W","-n",app+"/android.app.NativeActivity")
                phone.open_fixture_project()
                phone.find("Review the build settings",tap=True)
                phone.adb("shell","cmd","uimode","night","no")
                phone.type_message("Hold the response")
                phone.find("Hold the response")
                phone.tap_primary("Send")
                assert model.in_abort.wait(15)
                phone.find("Holding the response")
                phone.type_message("Save this draft")
                phone.find("Save this draft")
                phone.queue_draft(1)
                phone.find("Message")
                (args.output / "phone-queued.png").write_bytes(phone.screen())
                phone.type_message("Drop this item after checking the desktop build notes and the phone layout", visible="layout")
                (args.output / "phone-composing-queue-long.png").write_bytes(phone.screen())
                phone.queue_draft(2)
                phone.open_queue(2)
                phone.find("Follow-ups")
                (args.output / "phone-queue-menu.png").write_bytes(phone.screen())
                phone.adb("shell", "cmd", "uimode", "night", "yes")
                wait_for(lambda: luminance(phone.screen())[0] < .35, desktop, "Queue did not switch to dark mode", log)
                phone.find("Queued messages")
                (args.output / "phone-queue-dark.png").write_bytes(phone.screen())
                phone.adb("shell", "cmd", "uimode", "night", "no")
                wait_for(lambda: luminance(phone.screen())[0] > .50, desktop, "Queue did not switch back to light mode", log)
                phone.find("Save this draft",tap=True)
                phone.find("Drop this item")
                phone.find("Save this draft")
                phone.open_queue(1)
                phone.find("Remove",tap=True)
                phone.queue_draft(1)
                phone.open_queue(1)
                phone.find("Restore all",tap=True)
                phone.find("Save this draft")
                assert phone.locate("Drop this item") is None
                phone.queue_draft(1)
                phone.find("Message")
                check("Phone edits one queued message, removes another and restores all while the same reply is running")
                phone.find("Stop",tap=True)
                phone.find("Save this draft")
                deadline=time.monotonic()+6
                while phone.locate("Stop") and time.monotonic()<deadline:
                    time.sleep(.15)
                assert phone.locate("Stop") is None
                model.finish_abort.set()
                (args.output / "phone-restored-draft.png").write_bytes(phone.screen())
                check("Phone queues a follow-up during generation and Stop restores its text into the mobile composer")
                phone.find("Back",tap=True)
                phone.find("Allowed history")
                (args.output / "phone-project-sessions.png").write_bytes(phone.screen())
                before = set(sessions.rglob("*.jsonl"))
                phone.tap_primary("New session")
                phone.find("Branches")
                phone.find("Message")
                assert set(sessions.rglob("*.jsonl")) == before
                (args.output / "phone-new-session.png").write_bytes(phone.screen())
                question = "Describe the project"
                phone.type_message(question)
                phone.tap_primary("Send")
                phone.find("Mobile watch fixture answer")
                new_files = set(sessions.rglob("*.jsonl")) - before
                assert len(new_files) == 1
                new_file = new_files.pop()
                entries = [json.loads(line) for line in new_file.read_text().splitlines()]
                assert entries[0]["cwd"] == str(project) and new_file.name.endswith("_"+entries[0]["id"]+".jsonl")
                messages = [entry["message"] for entry in entries if entry.get("message",{}).get("role") not in (None,"system")]
                assert [msg["role"] for msg in messages] == ["user","assistant"] and question in str(messages[0]["content"])
                (args.output / "phone-created-reply.png").write_bytes(phone.screen())
                check("Phone creates an empty conversation, then sends the first prompt into its own persistent desktop session")
                # Exercise both cancel and confirm on the installed phone, then switch back.
                original_file = new_file.read_bytes()
                phone.find(question, tap=True, below="Branches")
                phone.find("Your message")
                phone.find("Share", tap=True)
                wait_for(lambda: any("ChooserActivity" in line and "mCurrentFocus=" in line
                                     for line in phone.adb("shell", "dumpsys", "window").decode().splitlines()),
                         desktop, "Android's system share chooser did not open", log)
                phone.find(question)
                phone.adb("shell", "input", "keyevent", "KEYCODE_BACK")
                phone.find("Actions", tap=True)
                phone.find("Rewind", tap=True)
                check("The Android share sheet previews the selected prompt and returns without sending")
                phone.find("Rewind to this message?")
                (args.output / "phone-confirm-rewind.png").write_bytes(phone.screen())
                phone.adb("shell", "cmd", "uimode", "night", "yes")
                wait_for(lambda: luminance(phone.screen())[0] < .30, desktop, "Rewind dialog did not switch to dark mode", log)
                phone.find("Rewind to this message?")
                (args.output / "phone-confirm-rewind-dark.png").write_bytes(phone.screen())
                phone.adb("shell", "cmd", "uimode", "night", "no")
                wait_for(lambda: luminance(phone.screen())[0] > .50, desktop, "Rewind dialog did not return to light mode", log)
                phone.find("Cancel", tap=True)
                phone.find("Mobile watch fixture answer")
                phone.find(question, hold=True, below="Branches")
                phone.find("Rewind", tap=True)
                phone.tap_primary("Confirm rewind")
                phone.find(question, below="Working directory")
                assert phone.locate("Mobile watch fixture answer") is None
                (args.output / "phone-rewound-draft.png").write_bytes(phone.screen())
                phone.find("Branches",tap=True)
                phone.find("Select branch")
                (args.output / "phone-choose-branch.png").write_bytes(phone.screen())
                phone.find("Select branch",tap=True)
                phone.find("Cancel",tap=True)
                phone.find("Select branch",tap=True)
                phone.find("Open this branch?")
                phone.tap_primary("Switch branch")
                phone.find("Mobile watch fixture answer")
                assert phone.locate("Select branch") is None
                assert new_file.read_bytes()==original_file
                check("Phone cancels and confirms a rewind, recovers the original prompt and switches back to the saved reply")

                before_fork = set(sessions.rglob("*.jsonl"))
                # The branch snapshot can render before the switch acknowledgement enables actions.
                def fork_menu():
                    if phone.locate("Fork session"):
                        return True
                    if phone.locate("Actions"):
                        phone.find("Actions", tap=True)
                    elif phone.locate("Branches"):
                        phone.find(question, hold=True, below="Branches")
                    return False
                wait_for(fork_menu, desktop, "The restored prompt did not open its fork action", log)
                (args.output / "phone-fork-actions.png").write_bytes(phone.screen())
                phone.adb("shell", "cmd", "uimode", "night", "yes")
                wait_for(lambda: luminance(phone.screen())[0] < .35, desktop, "Fork actions did not switch to dark mode", log)
                phone.find("Fork session")
                (args.output / "phone-fork-actions-dark.png").write_bytes(phone.screen())
                phone.find("Fork session", tap=True)
                phone.find(question, below="Working directory")
                assert phone.locate("Mobile watch fixture answer") is None
                assert set(sessions.rglob("*.jsonl")) == before_fork
                (args.output / "phone-fork-draft.png").write_bytes(phone.screen())
                phone.tap_primary("Send")
                phone.find("Mobile watch fixture answer")
                new_files = set(sessions.rglob("*.jsonl")) - before_fork
                assert len(new_files) == 1 and new_file.read_bytes() == original_file
                fork_rows = [json.loads(line) for line in new_files.pop().read_text().splitlines()]
                user = next(entry for entry in entries if entry.get("message",{}).get("role")=="user")
                if user.get("parentId"):
                    assert fork_rows[0]["parentSession"] == str(new_file)
                assert sum(row.get("message",{}).get("role")=="user" for row in fork_rows) == 1
                check("Phone forks a saved prompt, opens its draft and sends in a separate file while the source stays intact")


        except Exception:
            (args.output / "failure.png").write_bytes(phone.screen())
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
