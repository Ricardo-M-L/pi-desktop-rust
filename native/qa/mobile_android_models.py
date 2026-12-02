"""Exercise model selection on the installed Android app and capture the two picker tabs."""
import argparse
import io
import json
import time
from pathlib import Path

from PIL import Image, ImageOps
from mobile_android_review import open_shared_session
from mobile_android_window import Phone
from mobile_library import run
from mobile_models_fixture import install
from mobile_pairing import state
from review_resources import wait_for


def verify(phone, output, desktop, log, click, project, invite, port, zh):
    agent = project.parent / "agent"
    install(agent)
    output.mkdir(parents=True, exist_ok=True)
    route = f"tcp:{port}"
    night = phone.adb("shell", "cmd", "uimode", "night").decode().split()[-1]
    language = "zh" if zh else "en"
    def capture(name):
        (output / f"{name}-{language}.png").write_bytes(phone.screen())
    def find(en, cn, tap=False):
        if not zh:
            return phone.find(en, tap=tap)
        deadline = time.monotonic()+10
        while time.monotonic() < deadline:
            img = Image.open(io.BytesIO(phone.screen())).convert("L")
            base = ImageOps.invert(img) if img.getpixel((img.width//2,img.height-5))<127 else img
            crop = ImageOps.autocontrast(base).resize((base.width*2,base.height*2))
            buf=io.BytesIO()
            crop.save(buf,format="PNG")
            for mode in (11,6):
                point=phone.match(phone.words("chi_sim+eng",screen=buf.getvalue(),mode=mode),cn,False)
                if point:
                    if tap:
                        phone.adb("shell","input","tap",str(point[0]//2),str(point[1]//2))
                    return
        raise AssertionError("Missing "+cn)
    phone.adb("reverse", route, route)
    try:
        open_shared_session(phone, desktop, log, click, project, invite, zh)
        find("Model","模型",tap=True)
        phone.find("Atlas Reasoning", tap=True)
        def selected():
            img = Image.open(io.BytesIO(phone.screen())).convert("RGB")
            return any(img.getpixel((x,y))[2] - img.getpixel((x,y))[0] > 110
                       for y in range(img.height//3,img.height*2//3,2) for x in range(img.width*3//4,img.width-40,2))
        wait_for(selected, desktop, "Model row never showed the selection", log)
        capture("models-light")
        find("Search models","搜索模型",tap=True)
        phone.adb("shell","input","text","bIRcH")
        phone.adb("shell","input","keyevent","4")
        phone.find("Birch Code")
        assert not phone.locate("Atlas Reasoning")
        find("Thinking","思考级别",tap=True)
        phone.adb("shell","cmd","uimode","night","yes")
        def dark():
            im = Image.open(io.BytesIO(phone.screen())).convert("L")
            return im.getpixel((im.width//2,im.height*3//4)) < 65
        wait_for(dark,desktop,"Dark theme did not apply",log)
        # Locate the slider by its blue handle, then choose the fifth of seven stops.
        im = Image.open(io.BytesIO(phone.screen())).convert("RGB")
        points = [(x,y) for y in range(im.height//4,im.height*3//5) for x in range(35,im.width-35)
                  if im.getpixel((x,y))[2]-im.getpixel((x,y))[0]>70]
        assert points, "Missing reasoning scale"
        y = max(y for _,y in points)-7
        phone.adb("shell","input","tap",str(round(im.width*.64)),str(y))
        find("Complex changes, debugging","复杂改动、排查")
        capture("thinking-dark")
        find("Back","返回",tap=True)
        phone.find("CLI-SAVED-ANSWER")
        device = state(desktop,log,running=True)["devices"][0]
        click("Mobile operator "+device["id"])
        find("Model","模型",tap=True)
        find("Read-only access","当前设备仅可查看")
        phone.find("Birch Code",tap=True)
        defaults = json.loads((agent/"settings.json").read_text())
        assert defaults["defaultModel"]=="scripted" and defaults["defaultThinkingLevel"]=="off"
        key = Path(json.loads((project.parent/"expected.json").read_text())["aliasSession"])
        entries=[json.loads(line) for line in key.read_text().splitlines()]
        assert [e["modelId"] for e in entries if e["type"]=="model_change"][-1]=="atlas/reasoning"
        assert [e["thinkingLevel"] for e in entries if e["type"]=="thinking_level_change"][-1]=="high"
        print("PASS installed model selection, search, thinking, session persistence and read-only role",flush=True)
    finally:
        phone.adb("shell","cmd","uimode","night",night)
        phone.adb("reverse","--remove",route)


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for key in ("desktop","worker","apk","output"):
        p.add_argument(key,type=Path)
    p.add_argument("--adb", default="adb")
    p.add_argument("--adb-port", default=5037, type=int)
    p.add_argument("--serial", required=True)
    p.add_argument("--zh", action="store_true")
    a=p.parse_args()
    phone=Phone(a.adb,a.serial,a.adb_port)
    phone.adb("install","-r",str(a.apk.resolve()))
    run(a.desktop.resolve(),a.worker.resolve(),android_window=lambda *args: verify(phone,a.output,*args,a.zh))
