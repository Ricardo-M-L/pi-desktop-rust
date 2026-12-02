"""Upload a document using Android's system picker, read it with the worker and reopen the saved chip."""
import argparse
import http.server
import io
import json
from pathlib import Path
import threading
import time
import xml.etree.ElementTree as ET
from PIL import Image
from android_search_resources import upstream_control
from mobile_attachment_fixture import create, chart_bounds
from mobile_android_review import open_shared_session
from mobile_android_window import Phone
from mobile_library import run
from review_resources import wait_for
from rpc_turn import MARKER,ScriptedModel

def verify(phone,output,model,desktop,log,click,project,invite,port,zh,camera=False):
    t=lambda en,cn:cn if zh else en
    tmp=project.parent
    path=tmp/"Release-notes.txt"
    path.write_text("Release checklist\n"+MARKER+"\n")
    device_file="/sdcard/Download/Pi-QA-release-notes.txt"
    phone.adb("push",str(path),device_file)
    phone.adb("shell","am","broadcast","-a","android.intent.action.MEDIA_SCANNER_SCAN_FILE","-d","file://"+device_file)
    route=f"tcp:{port}"
    phone.adb("reverse",route,route)
    output.mkdir(parents=True,exist_ok=True)
    capture=lambda name:(output/(name+t("-en","-zh")+".png")).write_bytes(phone.screen())
    expected=json.loads((tmp/"expected.json").read_text())
    attachments=Path(expected["desktopConfig"]).parent/"clipboard-images"
    device_photo="/sdcard/Download/Pi-QA-release-chart.png"
    try:
        open_shared_session(phone,desktop,log,click,project,invite,zh,title=t("Release review","发布审查"))
        if zh:
            phone.adb("shell","cmd","uimode","night","yes")
            def dark():
                pixel=Image.open(io.BytesIO(phone.screen())).convert("RGB").getpixel((8,250))
                return max(pixel)<110
            wait_for(dark,desktop,"Dark surface did not appear",log)
        # Open the composer menu beside the slash and mention controls.
        phone.find(t("Message","输入消息"))
        def plus():
            for mode in (6,11):
                words=phone.words(mode=mode)
                for w in reversed(words):
                    if w["text"].strip() in ("+","＋"):
                        return (int(w["left"])+int(w["width"])//2,int(w["top"])+int(w["height"])//2)
        def choose(caption):
            point=wait_for(plus,desktop,"Missing add attachment button",log)
            phone.adb("shell","input","tap",*map(str,point))
            if zh and caption=="照片":
                # The two-character label disappears in some OCR segmentation modes.
                # Locate its row from the equally sized, adjacent Camera and Files controls.
                photo=phone.locate(caption)
                if photo is None:
                    camera=phone.find("相机",exact_line=True)
                    files=phone.find("添加文件",exact_line=True)
                    photo=(camera[0],2*camera[1]-files[1])
                phone.adb("shell","input","tap",*map(str,photo))
            else:
                phone.find(caption,tap=True)
        def select_document(name):
            try:
                point=upstream_control(phone,lambda n:n.get("text")==name,tap=False)
            except AssertionError:
                upstream_control(phone,lambda n:n.get("content-desc") in ("Show roots","Open navigation drawer"))
                upstream_control(phone,lambda n:n.get("text")=="Downloads")
                point=upstream_control(phone,lambda n:n.get("text")==name,tap=False)
            phone.adb("shell","input","tap",*map(str,point))
            def resumed():
                activities=phone.adb("shell","dumpsys","activity","activities").decode()
                return next((line for line in activities.splitlines() if "mResumedActivity:" in line),"")
            if "dev.pi.remote.rust" in resumed():
                return
            # DocumentsUI on some emulator images requires keyboard activation.
            # Verify the focused row contains our document before pressing Enter.
            for _ in range(24):
                phone.adb("shell","input","keyevent","KEYCODE_DPAD_DOWN")
                phone.adb("shell","uiautomator","dump","/data/local/tmp/pi-attachment-ui.xml")
                tree=ET.fromstring(phone.adb("shell","cat","/data/local/tmp/pi-attachment-ui.xml"))
                if any(n.get("focused")=="true" and any(c.get("text")==name
                       for c in n.iter("node")) for n in tree.iter("node") if n.get("resource-id","").endswith("item_root")):
                    phone.adb("shell","input","keyevent","KEYCODE_ENTER")
                    break
            wait_for(lambda:"dev.pi.remote.rust" in resumed(),desktop,"File chooser did not return",log)
        choose(t("Attach file","添加文件"))
        select_document("Pi-QA-release-notes.txt")
        def received():
            return next(iter(attachments.glob("pi-clipboard-*-Pi-QA-release-notes.txt")),None)
        uploaded=wait_for(received,desktop,"Host did not receive selected attachment",log)
        assert uploaded.read_bytes()==path.read_bytes()
        phone.find("Pi-QA-release-notes.txt")
        capture("composer-file")
        model.fixture_tool=("read",{"path":str(uploaded)})
        phone.tap_primary(t("Send","发送"))
        wait_for(lambda: any(m["role"]=="tool" and MARKER in str(m["content"])
                             for request in list(model.requests) for m in request["messages"]),
                 desktop,"Worker did not read the selected attachment",log)
        saved=Path(expected["aliasSession"]).read_text()
        assert str(uploaded) in saved
        # Activation belongs to the posted chip; allow the streaming row to settle.
        def open_preview():
            if phone.locate("Release checklist",exact_line=True):
                return True
            chip=phone.locate("Pi-QA-release-notes.txt",exact_line=True)
            if chip:
                phone.adb("shell","input","tap",*map(str,chip))
                time.sleep(.35)
            return False
        wait_for(open_preview,desktop,"Attachment preview did not display the file",log)
        capture("readback")
        print("PASS system document picker, exact encrypted upload bytes, attachment-only prompt, worker read, saved chip and readback",flush=True)
        phone.find(t("Back","返回"),tap=True,exact_line=True)
        create(tmp/"Release-chart.png")
        phone.adb("push",str(tmp/"Release-chart.png"),device_photo)
        phone.adb("shell","am","broadcast","-a","android.intent.action.MEDIA_SCANNER_SCAN_FILE","-d","file://"+device_photo)
        choose(t("Photos","照片"))
        select_document("Pi-QA-release-chart.png")
        photo=wait_for(lambda:next(attachments.glob("pi-clipboard-*-Pi-QA-release-chart.jpg"),None),
                       desktop,"Encoded photo not received",log)
        with Image.open(photo) as im:
            assert im.format=="JPEG" and im.size==(900,560)
        bounds=wait_for(lambda:chart_bounds(phone.screen()),desktop,"Photo thumbnail not visible in draft",log)
        capture("composer-photo")
        center=((bounds[0]+bounds[2])//2,(bounds[1]+bounds[3])//2)
        phone.adb("shell","input","tap",*map(str,center))
        def full():
            box=chart_bounds(phone.screen())
            return box if box and box[2]-box[0]>200 else None
        wait_for(full,desktop,"Photo preview did not open",log)
        capture("photo")
        phone.find(t("Back","返回"),tap=True,exact_line=True)
        phone.tap_primary(t("Send","发送"))
        wait_for(lambda:str(photo) in Path(expected["aliasSession"]).read_text(),
                 desktop,"Photo was not saved in the conversation",log)
        print("PASS system photo picker, Android JPEG transcode, draft thumbnail, fitted preview and persisted image turn",flush=True)
        if camera:
            choose(t("Camera","相机"))
            def camera_control(names):
                return upstream_control(phone,lambda n: any(part in names for part in
                    (n.get("resource-id","").split("/")[-1],n.get("content-desc",""),n.get("text",""))))
            camera_control({"shutter_button","Take photo","Shutter"})
            camera_control({"done_button","review_done","Done","Retake photo and save","Save"})
            captured=wait_for(lambda:next((f for f in attachments.glob("pi-clipboard-*.jpg") if f!=photo),None),
                              desktop,"Captured photo not received",log)
            with Image.open(captured) as im:
                assert im.format=="JPEG" and 0<max(im.size)<=2048
            print("PASS external camera captured into an app-private URI and uploaded as JPEG",flush=True)
    except Exception:
        capture("diagnostic")
        raise
    finally:
        phone.adb("shell","cmd","uimode","night","no")
        phone.adb("reverse","--remove",route)
        phone.adb("shell","rm","-f",device_file,device_photo)

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("desktop","worker","apk","output"): p.add_argument(name,type=Path)
    p.add_argument("--adb",required=True)
    p.add_argument("--adb-port",type=int,default=5037)
    p.add_argument("--serial",required=True)
    p.add_argument("--zh",action="store_true")
    p.add_argument("--camera",action="store_true")
    a=p.parse_args()
    phone=Phone(a.adb,a.serial,a.adb_port)
    phone.adb("install","-r",str(a.apk.resolve()))
    with http.server.ThreadingHTTPServer(("127.0.0.1",0),ScriptedModel) as model:
        model.requests=[]
        threading.Thread(target=model.serve_forever,daemon=True).start()
        try:
            run(a.desktop.resolve(),a.worker.resolve(),provider_port=model.server_port,
                android_window=lambda *args:verify(phone,a.output,model,*args,a.zh,a.camera),
                alias_history=(("发布审查","检查发布清单。","可以附上文件。") if a.zh else ("Release review","Review the release checklist.","Attach the file to continue.")))
        finally:model.shutdown()
