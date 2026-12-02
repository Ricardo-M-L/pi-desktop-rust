"""Drive the installed Android workspace picker through search, preview and citation."""
import argparse
import io
import json
from pathlib import Path
import time

from PIL import Image, ImageOps
from mobile_android_review import open_shared_session
from mobile_android_window import Phone
from mobile_library import run
from mobile_review_fixture import seed_review


def open_picker(phone, zh=False):
    def t(en, cn):
        return cn if zh else en
    deadline = time.monotonic() + 12
    while time.monotonic() < deadline:
        screen = phone.screen()
        for mode in (6, 11):
            matches = [w for w in phone.words(screen=screen, mode=mode) if w["text"].strip() == "@"]
            if matches:
                w = matches[-1]
                phone.adb("shell", "input", "tap", str(int(w["left"]) + int(w["width"])//2), str(int(w["top"]) + int(w["height"])//2))
                break
        else:
            frame = Image.open(io.BytesIO(screen))
            # The final two actions have fixed 44pt and 68pt touch targets.
            anchor = phone.locate(t("Message", "消息")) or phone.primary_position(t("Send", "发送"))
            if anchor:
                phone.adb("shell", "input", "tap", str(round(frame.width * .68)), str(anchor[1]))
            else:
                continue
        if phone.locate(t("Project files", "项目文件")):
            return
    phone.find(t("Project files", "项目文件"))


def verify(phone, output, desktop, log, click, project, invite, port, zh):
    seed_review(project)
    (project / "team notes.md").write_text("# Team notes\n")
    original = (project / "src/settings.rs").read_bytes()
    alias = Path(json.loads((project.parent / "expected.json").read_text())["aliasSession"])
    rows = [json.loads(line) for line in alias.read_text().splitlines()]
    answer = next(row["message"] for row in rows if row.get("id") == "a0")
    answer["content"] = [{"type":"text", "text":"CLI-SAVED-ANSWER\n\nSee [Retry defaults](src/settings.rs#L5-L7)."}]
    alias.write_text("".join(json.dumps(row) + "\n" for row in rows))
    initial_session = alias.read_bytes()
    output.mkdir(parents=True, exist_ok=True)
    def t(en, cn):
        return cn if zh else en
    def capture(name):
        (output / (name + ("-zh" if zh else "-en") + ".png")).write_bytes(phone.screen())
    def footer(label, *, count=False, tap=False):
        if not zh:
            phone.find(label, tap=tap)
            return
        deadline = time.monotonic() + 6
        while time.monotonic() < deadline:
            frame = Image.open(io.BytesIO(phone.screen())).convert("L")
            y = int(frame.height*.82)
            crop = frame.crop((0, y, int(frame.width*(.75 if count else 1)), frame.height))
            if crop.getpixel((1,1)) < 127:
                crop = ImageOps.invert(crop)
            buf = io.BytesIO()
            crop.resize((crop.width*3, crop.height*3)).save(buf, format="PNG")
            for mode in (6,11):
                point = phone.match(phone.words("chi_sim+eng", screen=buf.getvalue(), mode=mode),label,False)
                if point:
                    if tap:
                        phone.adb("shell","input","tap",str(point[0]//3),str(point[1]//3+y))
                    return
        raise AssertionError("Missing file action " + label)
    app = "dev.pi.remote.rust"
    route = f"tcp:{port}"
    mode = phone.adb("shell", "cmd", "uimode", "night").decode().split()[-1]
    phone.adb("reverse", route, route)
    try:
        open_shared_session(phone, desktop, log, click, project, invite, zh)
        phone.find("Retry defaults", tap=True)
        phone.find("Settings")
        footer(t("Cite", "引用"))
        phone.find(t("Back", "返回"), tap=True)
        phone.find("CLI-SAVED-ANSWER")
        open_picker(phone, zh)
        phone.find("team notes.md", tap=True)
        capture("workspace-light")
        phone.find("src", tap=True)
        phone.find("settings.rs", tap=True)
        phone.find(t("Back", "返回"), tap=True)
        phone.find(t("Search project files", "搜索项目文件"), tap=True)
        phone.adb("shell", "input", "text", "docs/retry")
        phone.find("retry-policy.md")
        phone.adb("shell", "input", "keyevent", "4")
        phone.find("retry-policy.md", tap=True)
        footer(t("Selected 3", "已选择 3"), count=True)
        phone.tap_primary(t("Insert", "插入"))
        # Long drafts wrap differently by locale. Recognize distinct file names.
        phone.find("team")
        phone.find("src/settings.rs")
        open_picker(phone, zh)
        phone.find("src", tap=True)
        _, y = phone.find("settings.rs")
        frame = Image.open(io.BytesIO(phone.screen()))
        phone.adb("shell", "input", "tap", str(round(frame.width*.89)), str(y+8))
        phone.find("Settings")
        capture("source-light")
        phone.adb("shell", "cmd", "uimode", "night", "yes")
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            frame = Image.open(io.BytesIO(phone.screen())).convert("L")
            if frame.getpixel((frame.width//2,frame.height*3//4)) < 65:
                break
        else:
            raise AssertionError("Source preview did not switch to dark mode")
        phone.find("retries", hold=True)
        footer(t("Cite", "引用"))
        capture("source-selection-dark")
        footer(t("Cite", "引用"), tap=True)
        phone.find("CLI-SAVED-ANSWER")
        # Verify the specific line citation is visible in the unsent draft.
        deadline = time.monotonic() + 8
        while time.monotonic() < deadline:
            text = "".join(w["text"].lower() for w in phone.words())
            if "settings.rs#l2" in text or "settings.rs#12" in text:
                break
        else:
            raise AssertionError("Missing visible settings.rs line 2 citation: " + text)
        capture("draft-dark")
        assert (project / "src/settings.rs").read_bytes() == original
        assert alias.read_bytes() == initial_session
        print("PASS directory navigation, three mentions, scoped search, file preview and line citation", flush=True)
    except Exception:
        capture("failed")
        raise
    finally:
        phone.adb("shell", "cmd", "uimode", "night", mode)
        phone.adb("shell", "am", "force-stop", app)
        phone.adb("reverse", "--remove", route)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    for key in ("desktop", "worker", "apk", "output"):
        p.add_argument(key, type=Path)
    p.add_argument("--adb", default="adb")
    p.add_argument("--adb-port", type=int, default=5037)
    p.add_argument("--serial", required=True)
    p.add_argument("--zh", action="store_true")
    a = p.parse_args()
    phone = Phone(a.adb, a.serial, a.adb_port)
    phone.adb("install", "-r", str(a.apk.resolve()))
    run(a.desktop.resolve(), a.worker.resolve(),
        android_window=lambda *args: verify(phone, a.output, *args, a.zh))
