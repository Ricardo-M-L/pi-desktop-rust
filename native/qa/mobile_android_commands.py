"""Exercise the installed slash menu, inline search and session-local actions."""
import argparse
import io
import json
from pathlib import Path

from PIL import Image
from mobile_android_review import open_shared_session
from mobile_android_window import Phone
from mobile_commands_fixture import install
from mobile_library import run


def open_menu(phone, zh=False):
    label = "输入消息" if zh else "Message"
    point = phone.locate(label) or phone.locate("发送" if zh else "Send")
    assert point, "No composer to open"
    width = Image.open(io.BytesIO(phone.screen())).width
    phone.adb("shell", "input", "tap", str(round(width * .54)), str(point[1]))
    phone.find("搜索命令" if zh else "Search commands")


def verify(phone, output, desktop, log, click, project, invite, port, zh):
    install(project)
    output.mkdir(parents=True, exist_ok=True)
    route = f"tcp:{port}"
    night = phone.adb("shell", "cmd", "uimode", "night").decode().split()[-1]
    def t(en, cn):
        return cn if zh else en
    def capture(name):
        (output / f"{name}-{'zh' if zh else 'en'}.png").write_bytes(phone.screen())
    phone.adb("reverse", route, route)
    try:
        open_shared_session(phone, desktop, log, click, project, invite, zh)
        open_menu(phone, zh)
        phone.find("brief")
        capture("commands-light")
        phone.find(t("Search commands","搜索命令"), tap=True)
        phone.adb("shell", "input", "text", "skill:PDF")
        phone.adb("shell", "input", "keyevent", "4")
        phone.find("Check a PDF document")
        phone.adb("shell", "cmd", "uimode", "night", "yes")
        phone.find("Check a PDF document")
        capture("skill-search-dark")
        phone.find("Check a PDF document", tap=True)
        phone.find("CLI-SAVED-ANSWER")
        capture("command-inserted")
        assert b"/skill:pdf" not in Path(json.loads((project.parent / "expected.json").read_text())["aliasSession"]).read_bytes()
        # Replace the draft in the normal Android input field; /thi should suggest the local control.
        width = Image.open(io.BytesIO(phone.screen())).width
        point = phone.primary_position(t("Send","发送"))
        assert point
        phone.adb("shell", "input", "tap", str(round(width*.20)), str(point[1]))
        phone.adb("shell", "input", "keyevent", "123", *(["67"] * len("/skill:pdf ")))
        phone.adb("shell", "input", "text", "/thi")
        phone.find("thinking", tap=True)
        phone.find(t("Thinking","思考级别"))
        capture("local-thinking")
        print("PASS installed command search, skill insertion, inline builtin and dark mode", flush=True)
    except Exception:
        capture("diagnostic")
        raise
    finally:
        phone.adb("shell","cmd","uimode","night",night)
        phone.adb("reverse","--remove",route)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    for key in ("desktop","worker","apk","output"):
        p.add_argument(key,type=Path)
    p.add_argument("--adb", default="adb")
    p.add_argument("--adb-port", default=5037, type=int)
    p.add_argument("--serial", required=True)
    p.add_argument("--zh", action="store_true")
    a = p.parse_args()
    phone = Phone(a.adb,a.serial,a.adb_port)
    phone.adb("install","-r",str(a.apk.resolve()))
    run(a.desktop.resolve(),a.worker.resolve(),android_window=lambda *args: verify(phone,a.output,*args,a.zh))
