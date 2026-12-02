"""Exercise theme overrides, saved preferences and Android system bar colors in a running QA emulator."""
import argparse
import io
import time
from pathlib import Path

from PIL import Image
from mobile_android_window import Phone

def verify(phone, out):
    package = "dev.pi.remote.rust"
    def shell(*args): return phone.adb("shell",*args)
    def restart():
        shell("am","force-stop",package)
        shell("am","start","-W","-n",package+"/.PiActivity")
        phone.find("pi Remote")
    def appearance(dark, label):
        deadline=time.monotonic()+12
        while time.monotonic()<deadline:
            data=phone.screen()
            im=Image.open(io.BytesIO(data)).convert("RGB")
            bar=im.getpixel((im.width//2,5))[0]
            page=im.crop((0, im.height//8, im.width, im.height*19//20)).resize((40,30)).convert("L")
            body=sorted(page.getdata())[600]
            ink=im.crop((0,0,im.width,int(im.height*.036))).convert("L").getextrema()
            colors_match=(max(bar,body)<64 and ink[1]>155) if dark else (min(bar,body)>225 and ink[0]<130)
            if colors_match:
                (out/(label+".png")).write_bytes(data)
                return
            time.sleep(.18)
        raise AssertionError((label,bar,body,ink))
    def choose(en):
        frame=Image.open(io.BytesIO(phone.screen()))
        w,h=frame.size
        # Tap this fixture's masthead control, then the center of its equal-height popup row.
        # Low-contrast CJK OCR can otherwise confuse the two short appearance names.
        tap=lambda x,y: shell("input","tap",str(round(w*x)),str(round(h*y)))
        tap(.65,.094)
        time.sleep(.3)
        index=("Follow system","Light","Dark").index(en)
        tap(.66,.175+index*.081)
        time.sleep(.3)
    out.mkdir(parents=True,exist_ok=True)
    old=shell("cmd","uimode","night").decode().strip().split()[-1]
    try:
        shell("cmd","uimode","night","no")
        restart()
        choose("Dark")
        appearance(True,"manual-dark")
        restart()
        appearance(True,"manual-dark-after-restart")
        shell("cmd","uimode","night","yes")
        choose("Light")
        appearance(False,"manual-light")
        restart()
        appearance(False,"manual-light-after-restart")
        choose("Follow system")
        appearance(True,"follow-dark")
        shell("cmd","uimode","night","no")
        appearance(False,"follow-light")
        print("PASS explicit dark and light survive restart, system changes apply live, status bar and page colors agree")
    finally:
        if old in ("auto","no","yes"): shell("cmd","uimode","night",old)

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("output",type=Path)
    p.add_argument("--adb",required=True)
    p.add_argument("--adb-port",type=int,default=5037)
    p.add_argument("--serial",required=True)
    a=p.parse_args()
    verify(Phone(a.adb,a.serial,a.adb_port),a.output)
