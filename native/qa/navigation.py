"""Exercise navigation, key recording and Chromium profile migration in the actual app windows."""
import argparse
from contextlib import contextmanager
import http.server
import json
from pathlib import Path
import subprocess
import tempfile
import threading
import time

from PIL import Image, ImageStat
from context_window import setup
from paste_resources import send
from resources import ROOT
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import Rpc, fixture_env
from terminal_pointer import Electron, Native
from theme_studio import opened


@contextmanager
def electron(home, agent):
    log=home/"reference.log"
    env=dict(fixture_env(agent),HOME=str(home),XDG_CONFIG_HOME=str(home/".config"),
             PI_DESKTOP_E2E="1",PI_DESKTOP_E2E_PROJECT=str(home/"project"))
    with log.open("w") as output,subprocess.Popen(["node",ROOT/"native/qa/navigation_reference.cjs",home],
        cwd=ROOT,env=env,stdin=subprocess.PIPE,stdout=output,stderr=output,text=True) as proc:
        try: yield Electron(proc,log)
        finally:
            if proc.poll() is None:
                send(proc,json.dumps({"op":"quit"}));proc.stdin.close();proc.wait(timeout=15)


def nav(proc, log, check=None, **expected):
    offset=log.stat().st_size
    next_request=0.
    def read():
        nonlocal offset,next_request
        with log.open("rb") as f:
            f.seek(offset)
            complete=f.read().rpartition(b"\n")[0]
            if complete:
                offset+=len(complete)+1
            for row in reversed(complete.splitlines()):
                if row.startswith(b"PI_NAVIGATION "):
                    value=json.loads(row[14:])
                    if all(value.get(k)==v for k,v in expected.items()) and (check is None or check(value)):return value
                    break
        now=time.monotonic()
        if now>=next_request:
            # Reading a completed frame must not trigger another redraw in a timed sample.
            send(proc,"NAVIGATION_STATUS")
            next_request=now+.2
        return None
    return wait_for(read,proc,"Missing navigation state "+str(expected),log,10)


def key(proc,chord):
    send(proc,"KEY "+chord)


def legacy_edit(worker):
    with tempfile.TemporaryDirectory(prefix="pi-navigation-records-") as tmp:
        home=Path(tmp).resolve()
        agent,project,_,session=setup(home,0,"en")
        original=session.read_bytes()
        assert not original.endswith(b"\n")
        rpc=Rpc(worker,agent,project,session,env=dict(fixture_env(agent),PI_DESKTOP_RESUME="1"))
        try:
            rpc.call("get_state")
            assert session.read_bytes()==original
            rpc.call("desktop_label",entryId="keep",label="reviewed")
            records=[json.loads(row) for row in session.read_bytes().splitlines()]
            assert session.read_bytes().startswith(original+b"\n")
            assert records[-1]["type"]=="label" and records[-1]["label"]=="reviewed"
            return dict(readOnlyResume=True,finalRecordPreserved=True,appendedLabel=records[-1]["label"])
        finally:
            rpc.close()


def background_navigation(binary, worker):
    from context_preview import document, write
    from notifications import PausedModel
    with http.server.ThreadingHTTPServer(("127.0.0.1",0),PausedModel) as server, tempfile.TemporaryDirectory(prefix="pi-navigation-background-") as tmp:
        server.requests=[]
        server.entered,server.release=threading.Event(),threading.Event()
        threading.Thread(target=server.serve_forever,daemon=True).start()
        try:
            home=Path(tmp).resolve()
            agent,project,profile,original=setup(home,0,"en",server.server_port)
            header=json.loads(original.read_text().splitlines()[0])
            write(original,[header,document(project)[1]])
            config=profile/"pi-desktop.json"
            config.write_text(json.dumps(dict(json.loads(config.read_text()),
                                               alertSoundEnabled=False,alertNotificationEnabled=False)))
            with opened(binary,home,project,agent,profile,original,env_overrides={"PI_DESKTOP_RUNTIME":str(worker)}) as (proc,log):
                send(proc,"FOCUS_PASTE_FIXTURE");send(proc,"TYPE Read evidence.txt and report the result.");send(proc,"ENTER")
                wait_for(server.entered.is_set,proc,"Local provider did not receive the prompt",log)
                current(proc,log,"New session",click=True)
                nav(proc,log,session=None,draft="")
                send(proc,"FOCUS_PASTE_FIXTURE");send(proc,"TYPE Background draft")
                nav(proc,log,draft="Background draft")
                server.release.set()
                key(proc,"Meta+K")
                info=nav(proc,log,overlay="palette",check=lambda v:v["actions"][0].startswith("notice-"))
                key(proc,"1");nav(proc,log,overlay=None,session=str(original))
                key(proc,"Meta+K")
                nav(proc,log,overlay="palette",check=lambda v:v["actions"][0]=="settings")
                key(proc,"Escape");nav(proc,log,overlay=None)
                current(proc,log,"New session",click=True)
                nav(proc,log,session=None)
                key(proc,"Meta+Shift+N")
                nav(proc,log,overlay=None,session=str(original))
                assert len(server.requests)==2
                return dict(openedBackgroundSession=True,readAfterOpen=True,latestShortcut=True,
                            actionTitle=info["labels"][0],modelRequests=len(server.requests))
        finally:
            server.release.set()
            server.shutdown()


def verify(binary, worker, out):
    out.mkdir(exist_ok=True,parents=True)
    with tempfile.TemporaryDirectory(prefix="pi-navigation-") as tmp:
        home=Path(tmp).resolve()
        agent,project,profile,file=setup(home,0,"en")
        (home/"session-path").write_text(str(file))
        with electron(home,agent) as reference:
            cmd=reference.command
            cmd("workspace");cmd("palette")
            source=[v["label"] for v in cmd("rows")]
            assert source[:2]==["Open settings","Focus composer"] and source[-1]=="Keyboard shortcuts",source
            cmd("query",text="git");git_labels=[v["label"] for v in cmd("rows")]
            cmd("press",key="Escape");cmd("palette",key="Control+k")
            cmd("press",key="3");cmd("panel",panel="files")
            cmd("palette");cmd("press",key="1")
            original={"Open command palette":"Meta+j","Show this shortcuts list":"Alt+Shift+h",
                      "Focus latest completion notification":"Control+Shift+b"}
            for label,chord in original.items():cmd("record",binding=label,key=chord)
            saved=cmd("saved")
            cmd("palette",key="Control+j");cmd("press",key="Escape")
            cmd("press",key="Alt+Shift+h");cmd("help")
        assert not (profile/"native-shortcuts.json").exists()
        saved_bytes=file.read_bytes()
        screen=home/"window.png"
        env={"PI_DESKTOP_RUNTIME":str(worker),"PI_DESKTOP_QA_WINDOW_CAPTURE":str(screen)}
        args=(binary,home,project,agent,profile,None)
        with opened(*args,env_overrides=env) as (proc,log):
            native=Native(proc,log,screen)
            initial=nav(proc,log,overlay=None)
            assert initial["workers"]==0
            assert json.loads((profile/"native-shortcuts.json").read_text())==saved
            key(proc,"Meta+K");nav(proc,log,overlay=None)
            key(proc,"Control+J")
            opened_palette=nav(proc,log,overlay="palette",focused=True,query="")
            assert opened_palette["labels"][:len(source)]==source,(opened_palette["labels"],source)
            send(proc,"TYPE git")
            assert nav(proc,log,query="git",selected=0)["labels"]==git_labels
            key(proc,"ArrowDown");nav(proc,log,selected=1)
            key(proc,"ArrowDown");nav(proc,log,selected=1)
            key(proc,"ArrowUp");nav(proc,log,selected=0)
            key(proc,"Escape");nav(proc,log,overlay=None)
            key(proc,"Meta+J");nav(proc,log,query="",selected=0)
            key(proc,"3");nav(proc,log,overlay=None,files=True)
            key(proc,"Meta+J");nav(proc,log,overlay="palette")
            send(proc,"TYPE vacant-action-140")
            assert not nav(proc,log,query="vacant-action-140")["actions"]
            key(proc,"Enter");nav(proc,log,overlay="palette")
            key(proc,"Escape");nav(proc,log,overlay=None)
            key(proc,"Alt+Shift+H");nav(proc,log,overlay="help");key(proc,"Escape")
            nav(proc,log,overlay=None)
            key(proc,"Meta+J");nav(proc,log,overlay="palette")
            key(proc,"2");nav(proc,log,overlay=None,composerFocus=True)
            send(proc,"TYPE Keep this draft.")
            nav(proc,log,draft="Keep this draft.")
            key(proc,"Meta+J");nav(proc,log,overlay="palette")
            send(proc,"TYPE metrics");nav(proc,log,query="metrics",actions=["panel-run"])
            key(proc,"Enter");nav(proc,log,overlay=None,run=True,draft="Keep this draft.",workers=0)
            key(proc,"Meta+J");nav(proc,log,overlay="palette");key(proc,"1")
            nav(proc,log,settings=True,general=True)
            current(proc,log,"Record shortcut commandPalette",click=True)
            nav(proc,log,listening="commandPalette");key(proc,"Escape")
            nav(proc,log,settings=True,listening=None)
            assert json.loads((profile/"native-shortcuts.json").read_text())==saved
            current(proc,log,"Record shortcut commandPalette",click=True)
            nav(proc,log,listening="commandPalette");key(proc,"Meta+Alt+P")
            nav(proc,log,settings=True,listening=None)
            key(proc,"Escape");nav(proc,log,settings=False)
            key(proc,"Meta+Alt+P");nav(proc,log,overlay="palette")
            current(proc,log,"Palette session-tree",click=True)
            tree=nav(proc,log,overlay="tree",check=lambda s:s["treeRows"]>4)
            assert tree["treeRows"]>4 and tree["workers"]==0
            send(proc,"TYPE nonexistent-filter-409");nav(proc,log,overlay="tree",treeRows=0)
            key(proc,"Escape");nav(proc,log,overlay="tree",query="")
            key(proc,"Escape");nav(proc,log,overlay=None,draft="Keep this draft.",workers=0)
        settings=profile/"pi-desktop.json"
        settings.write_text(json.dumps(dict(json.loads(settings.read_text()),language="zh",theme="system")))
        with opened(*args,env_overrides=env) as (proc,log):
            native=Native(proc,log,screen)
            key(proc,"Meta+Alt+P");p=nav(proc,log,overlay="palette",focused=True)
            luma={}
            for mode in ("light","dark"):
                native.theme(mode)
                time.sleep(.3)
                shot=out/("commands-zh-"+mode+".png");native.capture(shot)
                with Image.open(shot) as im:
                    assert im.width>=1100 and im.height>=650
                    luma[mode]=round(ImageStat.Stat(im.convert("L").crop((20,7,im.width-20,36))).mean[0],2)
            assert luma["light"]-luma["dark"]>45
            current(proc,log,"Palette shortcuts",click=True);nav(proc,log,overlay="help")
            time.sleep(.3)
            native.capture(out/"shortcuts-zh-dark.png");key(proc,"Escape")
            nav(proc,log,overlay=None)
            send(proc,"FOCUS_PASTE_FIXTURE");send(proc,"SELECT_ALL");send(proc,"TYPE Protected draft")
            nav(proc,log,draft="Protected draft")
            key(proc,"Escape");time.sleep(.12);key(proc,"Escape")
            nav(proc,log,overlay=None,draft="Protected draft")
            send(proc,"FOCUS_PASTE_FIXTURE");send(proc,"SELECT_ALL");send(proc,"BACKSPACE")
            nav(proc,log,draft="")
            key(proc,"Escape");time.sleep(.12);key(proc,"Escape");nav(proc,log,overlay="tree")
            key(proc,"Escape");nav(proc,log,overlay=None)
            agent_settings=agent/"settings.json"
            agent_settings.write_text(json.dumps(dict(json.loads(agent_settings.read_text()),doubleEscapeAction="fork")))
            key(proc,"Escape");time.sleep(.12);key(proc,"Escape")
            fork=nav(proc,log,overlay="fork",workers=0,check=lambda s:s["treeRows"]>0)
            key(proc,"Enter")
            child=nav(proc,log,overlay=None,workers=1,draft="A sibling branch, absent from the selected context.",
                      check=lambda s:bool(s["session"]) and s["session"]!=str(file))
            assert Path(child["session"]).is_file(),("Fork has no saved file",child["session"])
            records=[json.loads(v) for v in Path(child["session"]).read_text().splitlines()]
            assert Path(records[0]["parentSession"]).resolve()==file
            child_ids={r["id"] for r in records[1:]}
            assert "branch" in child_ids and "offpath" not in child_ids
            actual=file.read_bytes()
            assert actual==saved_bytes,("Fork modified source",len(saved_bytes),len(actual),
                                        actual[len(saved_bytes):] if actual.startswith(saved_bytes) else
                                        [r for r in actual.splitlines() if r not in saved_bytes.splitlines()][:3])
        with opened(binary,home,project,agent,profile,file,env_overrides=env) as (proc,log):
            nav(proc,log,session=str(file),workers=0)
            key(proc,"Meta+Alt+P");nav(proc,log,overlay="palette")
            current(proc,log,"Palette session-tree",click=True)
            nav(proc,log,overlay="tree",check=lambda s:s["treeRows"]>0)
            send(proc,"TYPE Please check");nav(proc,log,query="Please check")
            current(proc,log,"Navigation entry keep",click=True)
            time.sleep(.07);send(proc,"CLICK Navigation entry keep")
            nav(proc,log,overlay=None,session=str(file),workers=1,
                check=lambda s:s["draft"].startswith("Please check the workspace."))
        return dict(referenceActions=source,referenceGitResults=git_labels,imported=saved,
                    persisted=json.loads((profile/"native-shortcuts.json").read_text()),systemTitlebarLuma=luma,
                    chineseActions=p["labels"],treeRows=tree["treeRows"],forkCandidates=fork["treeRows"],
                    draftPreserved=True,workerCountAfterPassiveNavigation=0,
                    forkCreated=True,forkOriginalBytesPreserved=True,forkPrefill=child["draft"],
                    originalReopened=True,rewindRestoredEditor=True)


if __name__=="__main__":
    ap=argparse.ArgumentParser()
    for name in ("binary","worker","out"):ap.add_argument(name,type=lambda v:Path(v).resolve())
    args=ap.parse_args()
    report=verify(args.binary,args.worker,args.out)
    report["legacyEditing"]=legacy_edit(args.worker)
    report["backgroundCompletion"]=background_navigation(args.binary,args.worker)
    print(json.dumps(report,ensure_ascii=False,indent=2))
