"""Exercise extension cards in the installed app, including a real Android keyboard."""
import argparse
import json
from pathlib import Path
from mobile_android_review import open_shared_session
from mobile_android_window import Phone
from mobile_dialog_fixture import install
from mobile_library import run, write_session

def verify(phone, out, desktop, log, click, project, invite, port, zh):
    t = lambda en, cn: cn if zh else en
    out.mkdir(parents=True, exist_ok=True)
    capture = lambda name: (out / (name + t("-en", "-zh") + ".png")).write_bytes(phone.screen())
    install(project.parent/"agent")
    session = Path(json.loads((project.parent/"expected.json").read_text())["aliasSession"])
    root = Path(json.loads(session.read_text().splitlines()[0])["cwd"])
    title = t("Release notes","发布说明")
    write_session(session,root,1,title,t("Prepare the release notes.","整理这一版的发布说明。"),
                  t("The draft is ready. Choose the workspace to update.","草稿已整理好。请选择要更新的工作区。"))
    night = phone.adb("shell","cmd","uimode","night").decode().split()[-1]
    route = f"tcp:{port}"
    phone.adb("reverse",route,route)
    try:
        open_shared_session(phone,desktop,log,click,project,invite,zh,title)
        phone.find(t("Message","输入消息"),tap=True)
        phone.adb("shell","input","text","/check-plan"+("%szh" if zh else ""))
        phone.tap_primary(t("Send","发送"))
        phone.find(t("Choose a workspace","选择工作区"))
        if b"mInputShown=true" in phone.adb("shell","dumpsys","input_method"):
            phone.adb("shell","input","keyevent","4")
        phone.find(t("Preview","预览环境"),tap=True)
        capture("workspace-choice-light")
        phone.tap_primary(t("Submit","提交"))
        phone.find(t("Apply these changes","应用这些更改"))
        phone.find(t("Answer on desktop","在桌面回答"),tap=True)
        phone.find(t("Show pending question","查看待答问题"),tap=True)
        phone.adb("shell","cmd","uimode","night","yes")
        phone.find(t("Apply these changes","应用这些更改"))
        capture("apply-confirmation-dark")
        phone.tap_primary(t("Confirm","确认"))
        phone.find(t("Revision name","修订名称"),tap=True)
        phone.adb("shell","input","text","desktop-test")
        phone.find("desktop-test")
        capture("revision-keyboard-dark")
        phone.tap_primary(t("Submit","提交"))
        phone.find("Initial draft")
        phone.tap_primary(t("Submit","提交"))
        phone.find("Reviewed")
        words = " ".join(w["text"] for w in phone.words()).casefold()
        assert "desktop-test" in words and "initial" in words, words
        print("PASS installed select, defer, confirm, Android IME, prefilled editor and completion notification",flush=True)
    except Exception:
        capture("diagnostic")
        raise
    finally:
        phone.adb("shell","cmd","uimode","night",night)
        phone.adb("reverse","--remove",route)

if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("desktop","worker","apk","output"):
        p.add_argument(name,type=Path)
    p.add_argument("--adb",default="adb")
    p.add_argument("--adb-port",type=int,default=5037)
    p.add_argument("--serial",required=True)
    p.add_argument("--zh",action="store_true")
    a=p.parse_args()
    phone=Phone(a.adb,a.serial,a.adb_port)
    phone.adb("install","-r",str(a.apk.resolve()))
    run(a.desktop.resolve(),a.worker.resolve(),android_window=lambda *args: verify(phone,a.output,*args,a.zh))
