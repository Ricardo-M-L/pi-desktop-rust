"""Exercise the context inspector in an actual macOS window with a saved session."""
import argparse
import http.server
import json
import tempfile
import threading
from pathlib import Path

from PIL import Image, ImageStat
from capture import history
from context_preview import document, write
from paste_resources import send
from review_line_reference import current
from review_multifile_resources import set_window
from review_resources import wait_for
from rpc_turn import MARKER, ScriptedModel, seed
from terminal_pointer import Native
from theme_studio import opened


def setup(home, count, locale, port=1):
    agent,project,profile=seed(home,port)
    session=history(project,agent)
    rows=document(project,count)
    rows[0]["id"]=json.loads(session.read_text().splitlines()[0])["id"]
    write(session,rows)
    prefs=profile/"pi-desktop.json"
    prefs.write_text(json.dumps(dict(json.loads(prefs.read_text()),theme="system",language=locale)))
    set_window(profile,dict(X=36,Y=60,Width=1230,Height=720))
    layout={"workspace":{"layout":{"root":{"Pane":{"id":1}},"active":1},
                         "chats":{"1":{"project":str(project),"file":str(session),"title":"Build review · 构建复核"}}},
            "rightDock":{"visible":True,"slots":[{"tabs":["context","run"],"active":"context"},{"tabs":[],"active":None}]}}
    (profile/"native-pane-layout.json").write_text(json.dumps(layout))
    return agent,project,profile,session


def state(proc, log, check, label):
    offset=log.stat().st_size
    def read():
        send(proc,"CONTEXT_STATUS")
        with log.open("rb") as f:
            f.seek(offset)
            for row in reversed(f.read().rsplit(b"\n",1)[0].splitlines()):
                if row.startswith(b"PI_CONTEXT "):
                    data=json.loads(row[11:])
                    if data["error"]: raise RuntimeError(data["error"])
                    if check(data): return data
        return None
    return wait_for(read,proc,label,log,12)


def live_window(binary, worker):
    with http.server.ThreadingHTTPServer(("127.0.0.1",0),ScriptedModel) as server, tempfile.TemporaryDirectory(prefix="pi-context-live-") as tmp:
        server.requests=[]
        threading.Thread(target=server.serve_forever,daemon=True).start()
        try:
            home=Path(tmp).resolve()
            agent,project,profile,session=setup(home,0,"en",server.server_port)
            header=json.loads(session.read_text().splitlines()[0])
            write(session,[header,document(project)[1]])
            with opened(binary,home,project,agent,profile,None,env_overrides={"PI_DESKTOP_RUNTIME":str(worker)}) as (proc,log):
                state(proc,log,lambda s:s["preview"] and s["preview"]["messageCount"]==1,"Single saved message")
                send(proc,"FOCUS_PASTE_FIXTURE");send(proc,"TYPE Read evidence.txt and report the result.");send(proc,"ENTER")
                def complete(data):
                    preview=data["preview"]
                    return data["worker"] and preview and preview["contextUsage"] and any(
                        s["role"]=="assistant" and MARKER in s["preview"] for s in preview["segments"])
                active=state(proc,log,complete,"Completed live context")["preview"]
                assert any(s["label"]=="read" and s["role"]=="toolResult" for s in active["segments"])
                assert active["contextUsage"]["contextWindow"]==100000 and len(server.requests)==2
                current(proc,log,"Panel tab run",click=True)
                run=state(proc,log,lambda s:s["panel"]=="run" and complete(s),"Completed run")
                assert run["preview"]["segments"]==active["segments"]
                return dict(modelRequests=len(server.requests),liveMessages=active["messageCount"],
                            contextWindow=active["contextUsage"]["contextWindow"],toolResultVisible=True)
        finally:
            server.shutdown()


def run(binary, worker, out):
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-context-window-") as tmp:
        home=Path(tmp).resolve()
        agent,project,profile,session=setup(home,1000,"zh")
        saved=session.read_bytes()
        screen=home/"window.png"
        env={"PI_DESKTOP_RUNTIME":str(worker),"PI_DESKTOP_QA_WINDOW_CAPTURE":str(screen)}
        with opened(binary,home,project,agent,profile,None,env_overrides=env) as (proc,log):
            window=Native(proc,log,screen)
            first=state(proc,log,lambda s: s["preview"] and not s["loading"],"Read selected session")
            assert first["panel"]=="context" and not first["worker"]
            p=first["preview"]
            assert p["messageCount"]==1007 and len(first["drawn"])<35
            assert p["segments"][2]["preview"].startswith("Please check")
            assert p["segments"][3]["preview"].startswith("已更新答复")
            current(proc,log,"Context segment 4",click=True)
            state(proc,log,lambda s: 4 in s["expanded"],"Open tool result")
            lum={}
            for theme in ("light","dark"):
                window.theme(theme)
                dst=out/("context-zh-"+theme+".png")
                window.capture(dst)
                with Image.open(dst) as shot:
                    assert shot.width>=1100 and shot.height>=650
                    lum[theme]=round(ImageStat.Stat(shot.convert("L").crop((20,7,shot.width-20,36))).mean[0],2)
            assert lum["light"]-lum["dark"]>75,lum
            current(proc,log,"Context segment 4",click=True)
            state(proc,log,lambda s: not s["expanded"],"Close tool result")
            send(proc,"WHEEL_AT Context segment 4\t-1800")
            scrolled=state(proc,log,lambda s:s["drawn"] and min(s["drawn"])>0,"Scroll virtual rows")
            assert len(scrolled["drawn"])<35
            current(proc,log,"Refresh context",click=True)
            state(proc,log,lambda s:not s["loading"] and s["preview"]["messageCount"]==1007,"Refresh saved context")
            current(proc,log,"Panel tab run",click=True)
            run_panel=state(proc,log,lambda s:s["panel"]=="run" and not s["loading"],"Shared Run context")
            assert run_panel["preview"]==p and not run_panel["worker"]
            window.capture(out/"run-zh-dark.png")
            assert session.read_bytes()==saved
            return dict(messages=p["messageCount"],initialDrawn=first["drawn"],afterWheel=scrolled["drawn"],
                        titlebarLuma=lum,selectedTool=p["segments"][4]["label"],readOnlyFile=True,
                        sessionWorkerStarted=False,runAndContextAgree=True)


if __name__=="__main__":
    ap=argparse.ArgumentParser()
    for name in ("desktop","worker","out"): ap.add_argument(name,type=Path)
    options=ap.parse_args()
    binary,worker=options.desktop.resolve(),options.worker.resolve()
    result=run(binary,worker,options.out.resolve())
    result["live"]=live_window(binary,worker)
    print(json.dumps(result,indent=2))
