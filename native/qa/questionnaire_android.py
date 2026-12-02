"""Answer the published extension in the installed Android app and observe the desktop dismiss."""
import argparse
import json
from pathlib import Path
import time

from mobile_android_review import open_shared_session
from mobile_android_window import Phone
from mobile_library import run
from paste_resources import send
from questionnaire import install, model
from review_resources import wait_for


def verify(phone, args, provider, desktop, log, click, project, invite, port):
    output = args.output
    output.mkdir(parents=True, exist_ok=True)
    t = lambda en,cn: cn if args.zh else en
    title = t("Release notes","发布说明")
    route = f"tcp:{port}"
    phone.adb("reverse",route,route)
    def capture(name):
        (output / (name + ".png")).write_bytes(phone.screen())
    def action(en, cn):
        if not args.zh:
            return phone.tap_primary(en)
        # The only filled accent control in the form is its page action. Text OCR on the
        # dark Chinese button varies by Tesseract version. Validate the next page after each tap.
        from PIL import Image
        import io
        def button():
            im = Image.open(io.BytesIO(phone.screen())).convert("RGB")
            w,h = im.size
            for y in range(h-12,h//3,-3):
                for x in range(3*w//4,w-12,5):
                    points = [(x+dx,y+dy) for dx in (-20,20) for dy in (-7,7)]
                    if all(im.getpixel(point)[2]-im.getpixel(point)[0]>145 for point in points):
                        return x,y
        x,y = map(str,wait_for(button,desktop,"Enabled "+cn,log))
        phone.adb("shell","input","swipe",x,y,x,y,"100")
    try:
        install(project.parent/"agent",args.package,args.config_package)
        open_shared_session(phone,desktop,log,click,project,invite,args.zh,title)
        if args.zh:
            phone.find("输入消息",tap=True)
            phone.adb("shell","input","text","Prepare%sthe%srelease")
        else:
            phone.type_message("Prepare the release")
        phone.tap_primary(t("Send","发送"))
        phone.find(t("Where should the change land","这次更改应用到哪里"))
        if b"mInputShown=true" in phone.adb("shell","dumpsys","input_method"):
            phone.adb("shell","input","keyevent","4")
        capture("phone-workspace-light")
        click("Back from settings")
        click("Session row "+title)
        time.sleep(.6)
        send(desktop,"CAPTURE_WINDOW")
        shot = output / "desktop-workspace.png"
        wait_for(lambda:shot.is_file() and shot.read_bytes().endswith(b"IEND\xaeB`\x82"),desktop,"Questionnaire window",log)
        phone.find(t("Production","生产环境"),tap=True)
        phone.find(t("Which checks should run","需要运行哪些检查"))
        phone.find(t("Build","构建"),tap=True)
        phone.find(t("Unit tests","单元测试"),tap=True)
        phone.adb("shell","cmd","uimode","night","yes")
        phone.find(t("Which checks should run","需要运行哪些检查"))
        capture("phone-checks-dark")
        action("Next","下一题")
        phone.find(t("When should it ship","准备何时发布"))
        phone.find(t("Write my own answer","填写其他答案"),tap=True,scroll=True)
        deadline = time.monotonic()+10
        while b"mInputShown=true" not in phone.adb("shell","dumpsys","input_method"):
            if time.monotonic()>deadline: raise RuntimeError("Android did not focus the free answer")
            phone.find(t("Your answer","你的答案"),tap=True,scroll=True)
            time.sleep(.35)
        time.sleep(.4)
        phone.adb("shell","input","text","Friday")
        phone.find("Friday")
        time.sleep(.6)
        phone.find("Friday")
        capture("phone-custom-keyboard")
        if b"mInputShown=true" in phone.adb("shell","dumpsys","input_method"):
            phone.adb("shell","input","keyevent","4")
        action("Submit answers","提交答案")
        wait_for(lambda:len(provider.requests)>1,desktop,"Extension result",log)
        results=[m["content"] for m in provider.requests[-1]["messages"] if m["role"]=="tool"]
        assert len(results)==1 and all(s in str(results[0]) for s in (t("Production","生产环境"),t("Unit tests","单元测试"),t("Build","构建"),"Friday")),results
        phone.find("Release decisions saved")
        print("PASS installed Android questionnaire, desktop mirror, final extension result",flush=True)
    except Exception:
        capture("diagnostic")
        raise
    finally:
        phone.adb("shell","cmd","uimode","night","no")
        phone.adb("reverse","--remove",route)


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for k in ("desktop","worker","apk","package","config_package","output"):
        p.add_argument(k,type=Path)
    p.add_argument("--adb",default="adb")
    p.add_argument("--zh",action="store_true")
    p.add_argument("--serial",required=True)
    p.add_argument("--adb-port",type=int,default=5037)
    a=p.parse_args()
    a.output=a.output.resolve()
    phone=Phone(a.adb,a.serial,a.adb_port)
    phone.adb("install","-r",str(a.apk.resolve()))
    with model(a.zh) as provider:
        run(a.desktop.resolve(),a.worker.resolve(),provider_port=provider.server_port,
            android_window=lambda *args:verify(phone,a,provider,*args),
            capture_window=a.output/"desktop-workspace.png",
            alias_history=("发布说明" if a.zh else "Release notes","Prepare the release notes.","Choose the workspace, verification checks and release timing."))
