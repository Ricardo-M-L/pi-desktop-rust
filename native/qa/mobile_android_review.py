"""Exercise the installed companion's Git review and capture its light and dark views."""
import argparse
import io
import json
from pathlib import Path
import re
import time

from PIL import Image, ImageOps
from mobile_android_window import Phone
from mobile_library import run
from mobile_pairing import state
from mobile_review_fixture import seed_review
from review_resources import wait_for


def open_shared_session(phone, desktop, log, click, project, invite, zh, title="CLI alias", *, restart=True, before_open=None):
    app = "dev.pi.remote.rust"
    def t(en, cn):
        return cn if zh else en
    phone.adb("shell", "cmd", "uimode", "night", "no")
    phone.adb("shell", "wm", "dismiss-keyguard")
    if restart:
        phone.adb("shell", "am", "force-stop", app)
    link = invite.read_text().strip()
    assert re.fullmatch(r"pidesk://pair#[A-Za-z0-9_=-]+",link)
    phone.adb("shell", "sh", input=("am start -W -a android.intent.action.VIEW -d '" + link + "' -p " + app + "\n").encode())
    phone.find("pi Remote")
    def language_point(label, dropdown):
        screen=Image.open(io.BytesIO(phone.screen())).convert("RGB")
        left=int(screen.width*.70)
        top=int(screen.height*(.125 if dropdown else .025))
        bottom=int(screen.height*(.43 if dropdown else .125))
        band=screen.crop((left,top,screen.width,bottom))
        png=io.BytesIO()
        band.resize((2*band.width,2*band.height)).save(png,format="PNG")
        for mode in (6,11):
            point=phone.match(phone.words("chi_sim+eng",screen=png.getvalue(),mode=mode),label,False)
            if point: return left+point[0]//2,top+point[1]//2
    want=t("English","简体中文")
    if not language_point(want,False):
        current=wait_for(lambda:language_point(t("简体中文","English"),False),desktop,"Language button missing",log)
        phone.adb("shell","input","tap",*map(str,current))
        item=wait_for(lambda:language_point(want,True),desktop,"Language menu missing",log)
        phone.adb("shell","input","tap",*map(str,item))
        wait_for(lambda:language_point(want,False),desktop,"Language did not change",log)
    if zh:
        screen = Image.open(io.BytesIO(phone.screen())).convert("RGB")
        rows = [y for y in range(screen.height) if all(screen.getpixel((x,y))[2] - screen.getpixel((x,y))[0] > 155 for x in (60,110,490,540))]
        assert rows
        phone.adb("shell", "input", "tap", str(screen.width//2), str((min(rows)+max(rows))//2))
    else:
        phone.find("Pair desktop", tap=True, exact_line=True)
    wait_for(lambda: any(d["state"]=="online" for d in state(desktop,log,running=True)["devices"]),desktop,"Phone did not pair",log)
    click("Mobile share "+str(project))
    if before_open:
        before_open()
    phone.find("project",tap=True,exact_line=True)
    phone.find(title,tap=True)


def verify(phone, output, desktop, log, click, project, invite, port, zh):
    seed_review(project)
    session = Path(json.loads((project.parent / "expected.json").read_text())["aliasSession"])
    original = session.read_bytes()
    def t(en, cn):
        return cn if zh else en
    app = "dev.pi.remote.rust"
    route = "tcp:" + str(port)
    mode = phone.adb("shell", "cmd", "uimode", "night").decode().split()[-1]
    output.mkdir(parents=True, exist_ok=True)
    def capture(name):
        (output / (name + ("-zh" if zh else "-en") + ".png")).write_bytes(phone.screen())
    def footer(en, cn, *, tap=False):
        if not zh:
            phone.find(en,tap=tap)
            return
        deadline=time.monotonic()+8
        while time.monotonic()<deadline:
            frame=Image.open(io.BytesIO(phone.screen())).convert("L")
            # Inspect only darker app surfaces, above the contrasting system keyboard.
            for top,bottom in [(int(frame.height*.75),frame.height),(int(frame.height*.30),int(frame.height*.55))]:
                box=(0,top,frame.width,bottom)
                base=ImageOps.autocontrast(frame.crop(box))
                for crop in (ImageOps.invert(base),base):
                    buf=io.BytesIO()
                    crop.resize((2*crop.width,2*crop.height)).save(buf,format="PNG")
                    for mode in (6,11):
                        point=phone.match(phone.words("chi_sim",screen=buf.getvalue(),mode=mode),cn,False)
                        if point:
                            if tap:
                                phone.adb("shell","input","tap",str(point[0]//2),str(point[1]//2+top))
                                time.sleep(.2)
                            return
            time.sleep(.1)
        raise AssertionError("Missing review control "+cn)
    phone.adb("reverse", route, route)
    try:
        open_shared_session(phone, desktop, log, click, project, invite, zh)
        phone.find(t("Review","审查"),tap=True)
        phone.find("settings.rs")
        capture("review-list-light")
        phone.find("settings.rs",tap=True)
        phone.find("Settings")
        capture("review-file-light")
        phone.adb("shell","cmd","uimode","night","yes")
        def dark():
            im=Image.open(io.BytesIO(phone.screen())).convert("L")
            return im.getpixel((im.width//2,im.height*3//4))<65
        wait_for(dark,desktop,"Dark theme did not apply",log)
        capture("review-file-dark")
        # A theme change recreates the Android surface. Ensure the long press
        # reached the restored code row by checking its blue selection band.
        for _ in range(3):
            phone.find("retries",hold=True)
            screen=Image.open(io.BytesIO(phone.screen())).convert("RGB")
            if any(screen.getpixel((37,y))[2]-screen.getpixel((37,y))[0]>45
                   for y in range(screen.height//4,screen.height*2//3)):
                break
        else:
            raise AssertionError("Code row did not enter range selection")
        footer("Comment","写意见",tap=True)
        footer("Review comment","审查意见",tap=True)
        phone.adb("shell","input","text","Check%sretry%slimit")
        phone.find("Check retry limit")
        capture("review-editor-dark")
        phone.tap_primary(t("Save comment","保存意见"))
        footer("Comments","审查意见")
        capture("review-note-dark")
        if zh:
            footer("Insert in message","插入消息",tap=True)
        else:
            phone.tap_primary("Insert in message")
        phone.find("retry limit")
        assert session.read_bytes()==original
        print("PASS Git list, file, dark mode, long press, review comment and insertion into unsent draft",flush=True)
    except Exception:
        capture("failed")
        raise
    finally:
        phone.adb("shell","cmd","uimode","night",mode)
        phone.adb("shell","am","force-stop",app)
        phone.adb("reverse","--remove",route)


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for key in ("desktop","worker","apk","output"):
        p.add_argument(key,type=Path)
    p.add_argument("--adb",default="adb")
    p.add_argument("--adb-port",type=int,default=5037)
    p.add_argument("--serial",required=True)
    p.add_argument("--zh",action="store_true")
    a=p.parse_args()
    phone=Phone(a.adb,a.serial,a.adb_port)
    phone.adb("install","-r",str(a.apk.resolve()))
    run(a.desktop.resolve(),a.worker.resolve(),android_window=lambda *args: verify(phone,a.output,*args,a.zh))
