"""Verify an inline image and the review response in the installed Android build."""
import argparse
import io
from pathlib import Path
import time
from PIL import Image

from image_review import install, model
from mobile_android_review import open_shared_session
from mobile_android_window import Phone
from mobile_library import run
from review_resources import wait_for

def verify(phone, args, provider, desktop, log, click, project, invite, port):
    out = args.output
    out.mkdir(parents=True,exist_ok=True)
    t = lambda en,zh: zh if args.zh else en
    title = t("Cover proof","封面校样")
    route = f"tcp:{port}"
    phone.adb("reverse",route,route)
    try:
        install(project.parent / "agent",args.package)
        open_shared_session(phone,desktop,log,click,project,invite,args.zh,title)
        if args.zh:
            phone.find("输入消息",tap=True)
            phone.adb("shell","input","text","Review%sthe%scover")
        else:
            phone.type_message("Proof")
        phone.tap_primary(t("Send","发送"))
        phone.find(t("Cover review","封面审阅"))
        if b"mInputShown=true" in phone.adb("shell","dumpsys","input_method"):
            phone.adb("shell","input","keyevent","4")
        name="zh" if args.zh else "en"
        def capture(suffix):
            data = phone.screen()
            (out / ("android-"+name+"-"+suffix+".png")).write_bytes(data)
            return Image.open(io.BytesIO(data)).convert("RGB")
        if args.zh:
            # Locate the first option row from the lower violet edge of the actual artwork.
            def first_row():
                im=Image.open(io.BytesIO(phone.screen())).convert("RGB")
                w,h=im.size
                ys=[y for y in range(h//4, h*4//5) if sum(
                    b-r>8 and b-g>12 for r,g,b in (im.getpixel((x,y)) for x in range(w//3,2*w//3,5))
                )> w//65]
                return (w*7//10, max(ys)+int(h*.046)) if ys else None
            x,y=map(str,wait_for(first_row,desktop,"Cover artwork",log))
            phone.adb("shell","input","swipe",x,y,x,y,"100")
        else:
            phone.find("Adjust colors",tap=True)
        im=capture("selection")
        # The checked-in cover has a green/yellow upper half and a violet lower half.
        # Both colors must occupy substantial areas of the actual window.
        pixels=list(im.resize((150,240)).getdata())
        assert sum(g>b+25 and r>b+20 for r,g,b in pixels)>100
        assert sum(b>r+8 and b>g+12 for r,g,b in pixels)>100
        for system in ("yes","no"):
            phone.adb("shell","cmd","uimode","night",system)
            def follows():
                data=phone.screen()
                gray=Image.open(io.BytesIO(data)).convert("L")
                median=sorted(gray.resize((50,40)).getdata())[1000]
                top=gray.crop((0,0,gray.width,int(gray.height*.036)))
                ink=top.getextrema()
                bar=top.getpixel((gray.width//2,5))
                ready=(median<80 and bar<80 and ink[1]>155) if system=="yes" else (median>145 and bar>220 and ink[0]<130)
                return data if ready else None
            themed=wait_for(follows,desktop,"Android system theme "+system,log,10)
            (out/("android-system-"+("dark" if system=="yes" else "light")+"-"+name+".png")).write_bytes(themed)
        phone.find(t("Answer later","稍后回答"),tap=True)
        phone.find(t("Show pending question","查看待答问题"),tap=True)
        phone.find(t("Add feedback","补充反馈"),tap=True,scroll=True)
        wait_for(lambda:b"mInputShown=true" in phone.adb("shell","dumpsys","input_method"),
                 desktop,"Review feedback IME",log,8)
        time.sleep(.45)
        phone.adb("shell","input","text","Lift%sthe%sshadows")
        time.sleep(.6)
        capture("keyboard")
        if b"mInputShown=true" in phone.adb("shell","dumpsys","input_method"):
            phone.adb("shell","input","keyevent","4")
        phone.tap_primary(t("Submit","提交"))
        wait_for(lambda:len(provider.requests)>1,desktop,"Review result",log)
        results=[m["content"] for m in provider.requests[-1]["messages"] if m["role"]=="tool"]
        assert results and "Lift the shadows" in str(results) and "image_review: revise" in str(results),str(results)[:400]
        print("PASS installed Android displayed the cover and submitted the selected choice and typed feedback",flush=True)
    except Exception:
        (out/"android-failure.png").write_bytes(phone.screen())
        raise
    finally:
        phone.adb("reverse","--remove",route)

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for k in ("desktop","worker","apk","package","output"): p.add_argument(k,type=lambda s:Path(s).resolve())
    p.add_argument("--adb",default="adb")
    p.add_argument("--serial",required=True)
    p.add_argument("--adb-port",type=int,default=5037)
    p.add_argument("--zh",action="store_true")
    args=p.parse_args()
    phone=Phone(args.adb,args.serial,args.adb_port)
    phone.adb("install","-r",str(args.apk))
    with model(args.zh) as provider:
        run(args.desktop,args.worker,provider_port=provider.server_port,
            worker_env={"KITTY_WINDOW_ID":"1","TERM":"xterm-kitty"},
            android_window=lambda *call:verify(phone,args,provider,*call),
            alias_history=("封面校样" if args.zh else "Cover proof","Winter edition","Please check the finished artwork."))
