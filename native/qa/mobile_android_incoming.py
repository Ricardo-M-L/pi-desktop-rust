"""Exercise Android system shares delivered cold, in the inbox and in an open Rust session."""
import argparse
import http.server
import json
from pathlib import Path
import threading
import time

from mobile_android_review import open_shared_session
from mobile_android_window import Phone
from mobile_library import run
from mobile_pairing import state
from review_resources import wait_for
from rpc_turn import ScriptedModel

APP = "dev.pi.remote.rust"
SENDER = "dev.pi.fixture.share/.Sender"


def share_files(phone, package=APP, *, single=False):
    phone.adb("shell","am","start","-W","-n",SENDER,"--es","target",package,"--ez","single","true" if single else "false")


def share_text(phone, subject, text):
    phone.adb("shell","am","start","-W","-a","android.intent.action.SEND","-t","text/plain",
              "--es","android.intent.extra.SUBJECT",subject,"--es","android.intent.extra.TEXT",text,"-p",APP)


def verify(phone, out, zh, desktop, log, click, project, invite, port):
    def t(en, cn):
        return cn if zh else en
    def capture(name):
        (out/(name+("-zh" if zh else "-en")+".png")).write_bytes(phone.screen())

    expected=json.loads((project.parent/"expected.json").read_text())
    dest=Path(expected["desktopConfig"]).parent/"clipboard-images"
    history=Path(expected["aliasSession"])
    route=f"tcp:{port}"
    phone.adb("reverse",route,route)
    out.mkdir(parents=True,exist_ok=True)
    try:
        phone.adb("shell","pm","clear",APP)
        phone.adb("shell","wm","dismiss-keyguard")
        share_text(phone,"Memo","Memo")
        phone.find("Shared text")
        phone.find("Memo",exact_line=True)
        def discard(subject):
            if not zh:
                phone.find("Discard",tap=True)
                return
            # Discard occupies the trailing 44-point button alongside the share subject.
            phone.find(subject,exact_line=True)
            width=int(phone.adb("shell","wm","size").decode().split()[-1].split("x")[0])
            def remove():
                point=phone.locate(subject,exact_line=True)
                if not point:return True
                x,y=str(int(width*.85)),str(point[1]-8)
                phone.adb("shell","input","swipe",x,y,x,y,"120")
                time.sleep(.24)
                return False
            wait_for(remove,desktop,"Share was not discarded",log)
        def receive_inbox():
            discard("Memo")
            share_files(phone)
            phone.find("Release handoff")
            phone.find(t("Shared files","个文件"))
            if zh:
                phone.adb("shell","cmd","uimode","night","yes")
                time.sleep(.4)
            capture("incoming-files")
            assert not list(dest.glob("*Release-notes*"))
            result=phone.adb("shell","am","broadcast","-n","'dev.pi.fixture.share/.Sender$Revoke'")
            assert b"result=201" in result, "Sender did not revoke both grants and delete both originals"
        open_shared_session(phone,desktop,log,click,project,invite,zh,title="Release review",
                            restart=False,before_open=receive_inbox)
        def uploads():
            files=[]
            for name in ("Release-notes.txt","Review-summary.txt"):
                found=list(dest.glob("pi-clipboard-*-"+name))
                if len(found)!=1:return None
                files.append(found[0])
            return files
        first,second=wait_for(uploads,desktop,"Staged files did not arrive after the grant was revoked",log)
        assert first.read_bytes()==b"A"*65536 and second.read_bytes()==b"B"*65536
        phone.find(t("Ready to send","已就绪"))
        capture("incoming-draft")
        phone.tap_primary(t("Send","发送"))
        def messages():
            return [rec["message"]["content"] for line in history.read_text().splitlines()
                    if (rec:=json.loads(line)).get("message",{}).get("role")=="user"]
        def posted():
            return any("Release handoff" in str(m) and str(first) in str(m) and str(second) in str(m) for m in messages())
        wait_for(posted,desktop,"Shared subject, body and both file paths were not saved together",log)
        assert not any(str(m).count("Release handoff")>1 for m in messages())
        phone.find(t("Message","输入消息"),tap=True)
        phone.adb("shell","input","text","Existing")
        phone.adb("shell","input","keyevent","4")
        share_text(phone,"Release","Checklist")
        phone.find(t("Add to draft","加入草稿"),tap=True)
        share_text(phone,"Discarded","Discarded")
        discard("Discarded")
        phone.tap_primary(t("Send","发送"))
        def has_text():
            for msg in messages():
                text=msg if isinstance(msg,str) else "\n".join(v.get("text","") for v in msg)
                if text=="Existing\nRelease\nChecklist": return True
            return False
        wait_for(has_text,desktop,"Incoming text did not preserve the existing draft",log)
        assert "Discarded" not in str(messages())
        if not zh:
            device=state(desktop,log,running=True)["devices"][0]
            toggle="Mobile operator "+device["id"]
            click(toggle)
            phone.find("Read-only access")
            original=list(dest.glob("pi-clipboard-*"))
            share_files(phone,single=True)
            phone.find("Shared files")
            assert phone.locate("Add to draft") is None
            assert set(original)==set(dest.glob("pi-clipboard-*"))
            click(toggle)
            phone.find("Add to draft")
            assert set(original)==set(dest.glob("pi-clipboard-*"))
            phone.find("Add to draft",tap=True)
            wait_for(lambda:len(list(dest.glob("pi-clipboard-*-Release-notes.txt")))==2,
                     desktop,"Single-file share did not reach a writable draft",log)
            assert len(messages())==3
            print("PASS read-only session kept a single-file share local until the user added it after promotion",flush=True)
        print("PASS cold share, warm pairing, two revoked streams, composer selection, existing text, discard and saved turns",flush=True)
    except Exception:
        capture("diagnostic")
        raise
    finally:
        phone.adb("shell","cmd","uimode","night","no")
        phone.adb("reverse","--remove",route)


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for key in ("desktop","worker","apk","output"):
        p.add_argument(key,type=Path)
    p.add_argument("--adb",required=True)
    p.add_argument("--adb-port",type=int,default=5037)
    p.add_argument("--serial",required=True)
    p.add_argument("--zh",action="store_true")
    a=p.parse_args()
    phone=Phone(a.adb,a.serial,a.adb_port)
    phone.adb("install","-r",str(a.apk.resolve()))
    with http.server.ThreadingHTTPServer(("127.0.0.1",0),ScriptedModel) as server:
        server.requests=[]
        threading.Thread(target=server.serve_forever,daemon=True).start()
        try:
            run(a.desktop.resolve(),a.worker.resolve(),provider_port=server.server_port,
                alias_history=("Release review","Review the release checklist.","Ready for the documents."),
                android_window=lambda *args:verify(phone,a.output,a.zh,*args))
        finally: server.shutdown()
