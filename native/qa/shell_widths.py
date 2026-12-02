"""Exercise the browser, Canvas, inspector and project dividers in real macOS windows."""
import argparse
import json
import subprocess
import tempfile
from pathlib import Path

from PIL import Image, ImageStat
from browser_annotations import ROOT, PAPER, browser, fixture, page, server
from paste_resources import send
from review_line_reference import current
from review_multifile_resources import set_window
from right_panel_preferences import state
from rpc_turn import fixture_env
from review_resources import wait_for
from terminal_height import point
from terminal_pointer import Native
from theme_studio import opened
from worker_settings_window import close_window


class Shell:
    def __init__(self, proc, log):
        self.proc, self.log = proc, log

    def widths(self, predicate=lambda s: True):
        return state(self.proc,self.log,lambda data:predicate(data["widths"]),"Panel divider bounds")["widths"]

    def click(self, label):
        current(self.proc,self.log,label,click=True)

    def pointer(self, action, x, y):
        send(self.proc,f"POINTER {action} {x} {y} left 0")

    def grab(self, label):
        current(self.proc,self.log,label)
        x,y=point(self.proc,self.log,label)
        self.pointer("move",x,y)
        self.pointer("down",x,y)
        self.widths(lambda s:s["dragging"])
        return y

    def right(self, width, before_up=None, label="Resize right panel"):
        start=self.widths()
        y=self.grab(label)
        end_x=start["windowWidth"]-width
        self.pointer("move",end_x,y)
        live=self.widths(lambda w:w["right"] and abs(w["right"][2]-width)<=2)
        if before_up: before_up(live)
        self.pointer("up",end_x,y)
        saved=self.widths(lambda w:not w["dragging"] and abs(w["right"][2]-width)<=2)
        return [start["right"][2],live["right"][2],saved["right"][2]]


def configured(profile):
    return json.loads((profile/"pi-desktop.json").read_text())


def save_config(profile, data):
    (profile/"pi-desktop.json").write_text(json.dumps(data))


def exercise(binary,worker,root,site,out):
    project,agent,profile,session=fixture(root,site.server_port)
    settings=configured(profile)
    settings["panelWidths"]={"right":410,"rightBrowser":540,"sidebar":260,"other":917}
    save_config(profile,settings)
    set_window(profile,{"X":36,"Y":60,"Width":1230,"Height":720})
    screen=root/"capture.png"
    env={"PI_DESKTOP_RUNTIME":str(worker),"PI_DESKTOP_QA_WINDOW_CAPTURE":str(screen)}
    layout=profile/"native-pane-layout.json"
    url=f"http://127.0.0.1:{site.server_port}/notes"
    result={}

    with opened(binary,root,project,agent,profile,session,env_overrides=env) as (proc,log):
        shell=Shell(proc,log)
        shell.click("Browser")
        page(proc,log,url)
        prior=shell.widths(lambda w:w["stage"] and abs(w["right"][2]-540)<=2)
        original_id=browser(proc,log)["id"]
        def before_up(_):
            browser(proc,log,lambda b:b["resizing"] and not b["childVisible"],"Webview held during drag")
            concurrent=configured(profile)
            assert concurrent["panelWidths"]["rightBrowser"]==540
            concurrent["otherWindowSetting"]="kept"
            concurrent["panelWidths"]["other"]=918
            save_config(profile,concurrent)
        result["browserDrag"]=shell.right(644,before_up)
        assert configured(profile)["panelWidths"]["rightBrowser"]==644
        assert configured(profile)["otherWindowSetting"]=="kept" and configured(profile)["panelWidths"]["other"]==918
        browser(proc,log,lambda b:b["id"]==original_id and b["childVisible"] and b["url"]==url,"Original WebKit tab restored")

        shell.click("Workspace files")
        shell.widths(lambda w:not w["stage"] and abs(w["right"][2]-410)<=2)
        result["inspectorDrag"]=shell.right(465)
        shell.click("Open Canvas")
        result["canvasSharedWidth"]=shell.widths(lambda w:w["stage"] and abs(w["right"][2]-644)<=2)["right"][2]
        result["canvasDrag"]=shell.right(606)
        shell.click("Browser")
        shell.widths(lambda w:w["stage"] and abs(w["right"][2]-606)<=2)
        assert browser(proc,log)["id"]==original_id

        wide=shell.widths()
        target=int(wide["windowWidth"]-wide["side"][0]-wide["side"][2]-134)
        shell.right(target)
        send(proc,"WINDOW_RESIZE_BY -76 0")
        narrow=shell.widths(lambda w:w["right"] and w["windowWidth"]<wide["windowWidth"]-50 and w["right"][2]<target-38)
        assert configured(profile)["panelWidths"]["rightBrowser"]==target
        send(proc,"WINDOW_RESIZE_BY 76 0")
        restored=shell.widths(lambda w:w["right"] and abs(w["right"][2]-target)<=2)
        result["windowShrinkAndRestore"]=[target,narrow["right"][2],restored["right"][2]]
        shell.right(606)

        left=prior["activity"][0]+prior["activity"][2]
        y=shell.grab("Resize project sidebar")
        for width,open_ in [(95,True),(50,False),(80,False),(230,True)]:
            shell.pointer("move",left+width,y)
            shell.widths(lambda w:bool(w["side"])==open_ and (not open_ or abs(w["side"][2]-max(200,width))<2))
        shell.pointer("up",left+230,y)
        shell.widths(lambda w:not w["dragging"] and abs(w["side"][2]-230)<=2)
        assert json.loads(layout.read_text())["sidebarWidth"]==230

        y=shell.grab("Resize project sidebar")
        shell.pointer("move",left+48,y)
        shell.widths(lambda w:not w["side"])
        shell.pointer("up",left+48,y)
        shell.widths(lambda w:not w["dragging"] and not w["side"])
        saved=json.loads(layout.read_text())
        assert saved["sidebarCollapsed"] and saved["sidebarWidth"]==230,saved
        result["sidebarCollapseThresholds"]=[95,50,80,230]
        result["collapsedSidebarRememberedWidth"]=saved["sidebarWidth"]
        close_window(proc)

    with opened(binary,root,project,agent,profile,session,env_overrides=env) as (proc,log):
        shell=Shell(proc,log)
        reopened=shell.widths(lambda w:not w["side"] and w["stage"] and w["right"])
        assert abs(reopened["right"][2]-606)<=2,reopened
        shell.click("Toggle sidebar")
        shell.widths(lambda w:w["side"] and abs(w["side"][2]-230)<=2)
        shell.click("Workspace files")
        shell.widths(lambda w:w["right"] and abs(w["right"][2]-465)<=2)
        result["relaunchWidths"]={"stage":606,"inspector":465,"sidebar":230}
        result["siblingSettingsSurvived"]=True
        close_window(proc)
    return result


def appearance(binary,worker,home,site,out):
    project,agent,profile,session=fixture(home,site.server_port)
    prefs=configured(profile)
    prefs.update(language="zh",theme="system")
    save_config(profile,prefs)
    story=session.read_text().replace("Project evidence","海岸观察").replace(
        "Which file contains the project evidence?","把右侧网页放宽，看看潮间带植物的分布。").replace(
        "The file is evidence.txt. It contains PI_NATIVE_FILE_41.","可以拖动分隔线，网页会保留当前的阅读位置。")
    session.write_text(story)
    set_window(profile,{"X":36,"Y":60,"Width":1230,"Height":720})
    screen=home/"render.png"
    env={"PI_DESKTOP_RUNTIME":str(worker),"PI_DESKTOP_QA_WINDOW_CAPTURE":str(screen)}
    observations={}
    with opened(binary,home,project,agent,profile,session,env_overrides=env) as (proc,log):
        shell=Shell(proc,log)
        app=Native(proc,log,screen)
        shell.click("浏览器")
        initial=page(proc,log,f"http://127.0.0.1:{site.server_port}/zh-notes","海岸观察手记","地址或搜索")
        for mode,goal in (("light",640),("dark",620)):
            app.theme(mode)
            start=shell.widths()
            base=browser(proc,log)["menuPreviewCaptures"]
            y=shell.grab("调整右面板宽度")
            shown=browser(proc,log,lambda b:b["resizePreview"] and not b["childVisible"],"Web page visible behind divider")
            frame_count=len(site.frame_sizes)
            width=start["right"][2]
            for step in range(1,6):
                requested=round(width+(goal-width)*step/5)
                x=start["windowWidth"]-requested
                shell.pointer("move",x,y)
                shell.widths(lambda w:abs(w["right"][2]-requested)<=2)
            live=browser(proc,log,lambda b:b["resizePreview"])
            assert live["id"]==initial["id"] and live["menuPreviewCaptures"]==shown["menuPreviewCaptures"]
            assert len(site.frame_sizes)==frame_count,(mode,site.frame_sizes)
            dest=out/f"divider-zh-{mode}.png"
            app.capture(dest)
            with Image.open(dest) as shot:
                pic=shot.convert("RGB")
                count={c:n for n,c in pic.getcolors(pic.width*pic.height)}
                expected=PAPER if mode=="light" else (32,56,47)
                assert count.get(expected,0)>18000,(mode,sorted(count.items(),key=lambda pair:-pair[1])[:8])
                brightness=ImageStat.Stat(pic.crop((20,7,pic.width-20,36)).convert("L")).mean[0]
            shell.pointer("up",x,y)
            finished=browser(proc,log,lambda b:b["id"]==initial["id"] and b["childVisible"] and not b["resizing"])
            wait_for(lambda:len(site.frame_sizes)>frame_count,proc,"Live page resized after release",log)
            observations[mode]={"chromeLuma":round(brightness,2),"savedWidth":goal,
                "newPreviewCaptures":live["menuPreviewCaptures"]-base,"liveResizesDuringFiveMoves":0,
                "finalCssViewport":list(site.frame_sizes[-1]),"tab":finished["id"]}
        assert observations["light"]["chromeLuma"]-observations["dark"]["chromeLuma"]>75
    return observations


def import_electron(binary,worker,home,site):
    project,agent,profile,session=fixture(home,site.server_port)
    env=dict(fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home/".config"),
             PI_DESKTOP_E2E="1", PI_DESKTOP_E2E_PROJECT=str(project))
    seed=subprocess.run(["node",str(ROOT/"native/qa/shell_width_reference.cjs"),str(home)],
                        cwd=ROOT,env=env,text=True,capture_output=True,timeout=45)
    if seed.returncode: raise RuntimeError(seed.stderr[-1600:])
    legacy=json.loads(seed.stdout)
    assert (profile/"Local Storage/leveldb/CURRENT").is_file()
    assert not configured(profile).get("panelWidths"),configured(profile).get("panelWidths")
    with opened(binary,home,project,agent,profile,session,env_overrides={"PI_DESKTOP_RUNTIME":str(worker)}) as (proc,log):
        shell=Shell(proc,log)
        initial=shell.widths()
        assert initial["side"] is None and initial["preferredSidebar"]==legacy["sidebar"],initial
        if not initial["stage"]: shell.click("Browser")
        shell.widths(lambda w:w["right"] and abs(w["right"][2]-legacy["stage"])<=2)
        shell.click("Workspace files")
        shell.widths(lambda w:w["right"] and abs(w["right"][2]-legacy["inspector"])<=2)
        shell.click("Toggle sidebar")
        shell.widths(lambda w:w["side"] and abs(w["side"][2]-legacy["sidebar"])<=2)
        close_window(proc)
    return legacy


def measure_dividers(native,send_input,wait,status,reference,profile,log,started):
    import time
    targets=(650,540,620)
    if not native:
        widths=json.loads(reference("SHELL_DIVIDERS","RESIZED "))
    else:
        def panel(check):
            return status(b"PI_PANEL_LAYOUT ","PANEL_LAYOUT_STATUS",lambda data:check(data["widths"]))["widths"]
        widths=[]
        for goal in targets:
            start=panel(lambda w:w["stage"] and w["right"])
            left,top,width,height=start["right"]
            y=top+height/2
            def pointer(action,x):
                send_input(f"POINTER {action} {x} {y} left 0")
            pointer("move",left+3)
            pointer("down",left+3)
            panel(lambda w:w["dragging"])
            expected=[round(width+(goal-width)*step/5) for step in range(1,6)]
            offset=log.stat().st_size
            for next_width in expected:
                pointer("move",start["windowWidth"]-next_width)
                send_input("PANEL_LAYOUT_STATUS")
                time.sleep(.05)
            def observed():
                with log.open("rb") as stream:
                    stream.seek(offset)
                    rows=[json.loads(line.removeprefix(b"PI_PANEL_LAYOUT "))["widths"] for line in stream
                          if line.startswith(b"PI_PANEL_LAYOUT ") and line.endswith(b"\n")]
                measured=[round(row["right"][2]) for row in rows if row["dragging"] and row["right"]]
                if len(measured)>=len(expected): return measured[-len(expected):]
                return None
            moves=wait(observed,"Five panel updates at matched input cadence")
            assert all(abs(a-b)<=1 for a,b in zip(moves,expected)),(moves,expected)
            pointer("up",start["windowWidth"]-goal)
            wait(lambda:configured(profile).get("panelWidths",{}).get("rightBrowser")==goal,"Remembered divider width")
            widths.append(moves)
    assert [w[-1] for w in widths]==list(targets) and all(len(w)==5 for w in widths),widths
    return {"actionSeconds":round(time.monotonic()-started,3),"displayedWidths":widths,"savedWidths":list(targets)}


def main():
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("binary","worker","out"):p.add_argument(name,type=Path)
    args=p.parse_args()
    out=args.out.resolve()
    out.mkdir(parents=True,exist_ok=True)
    with server() as http,tempfile.TemporaryDirectory(prefix="pi-shell-widths-") as tmp:
        result=exercise(args.binary.resolve(),args.worker.resolve(),Path(tmp),http,out)
        result["systemAppearance"]=appearance(args.binary.resolve(),args.worker.resolve(),Path(tmp)/"zh",http,out)
        result["importedFromElectron"]=import_electron(args.binary.resolve(),args.worker.resolve(),Path(tmp)/"migration",http)
    (out/"workflow.json").write_text(json.dumps(result,indent=2,ensure_ascii=False)+"\n")
    print("PASS: actual divider drags, page retention, workspace widths and relaunch",flush=True)


if __name__=="__main__":
    main()
