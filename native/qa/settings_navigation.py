"""Compare real settings navigation, search, and workspace return in the native and reference apps."""
import argparse
import json
import os
import re
import signal
import subprocess
import tempfile
from pathlib import Path

from capture import history
from adapter_slash import state
from models_resources import target,edit_field
from paste_resources import send
from resources import ROOT
from review_resources import wait_for
from rpc_turn import fixture_env,seed
from theme_studio import opened


def reference(output):
    with tempfile.TemporaryDirectory(prefix="pi-nav-electron-") as temp:
        home=Path(temp).resolve()
        agent,project,profile=seed(home,1)
        env={**fixture_env(agent),"HOME":str(home),"XDG_CONFIG_HOME":str(home/".config")}
        app=subprocess.Popen([ROOT/"node_modules/electron/dist/Electron.app/Contents/MacOS/Electron",
            ROOT/"out/main/index.js","--user-data-dir="+str(profile),"--lang=en-US","--remote-debugging-address=127.0.0.1","--remote-debugging-port=0"],
            cwd=project,env=env,start_new_session=True,stdout=subprocess.DEVNULL,stderr=subprocess.DEVNULL)
        try:
            args=["node",ROOT/"native/qa/settings_navigation_reference.cjs",profile]
            if output:args.append(output)
            run=subprocess.run(args,cwd=ROOT,env=env,stdout=subprocess.PIPE,check=True,text=True,timeout=45)
            return json.loads(run.stdout.splitlines()[-1])
        finally:
            if app.poll() is None:os.killpg(app.pid,signal.SIGTERM);app.wait(timeout=10)


def native(binary,worker,output):
    with tempfile.TemporaryDirectory(prefix="pi-nav-native-") as temp:
        home=Path(temp).resolve()
        agent,project,profile=seed(home,1)
        session=history(project,agent)
        with opened(binary,home,project,agent,profile,session,env_overrides={"PI_DESKTOP_RUNTIME":str(worker)}) as (proc,log):
            click=lambda label:target(proc,log,label,click=True)
            click("Settings")
            target(proc,log,"Settings page general")
            positions=[]
            for side in ["left","right"]:
                name="Settings navigation "+side
                target(proc,log,name)
                coords=re.findall(r"PI_TARGET "+name+r" ([\d.]+) ([\d.]+)",log.read_text())
                positions.append(float(coords[-1][0]))
            width=positions[1]-positions[0]
            edit_field(proc,log,"Search settings","PI_NO_SETTINGS_472")
            target(proc,log,"No matching settings")
            edit_field(proc,log,"Search settings","prompts")
            click("Settings Prompts")
            target(proc,log,"Settings page prompts")
            if output:
                import Quartz as q
                def window_id():
                    for item in q.CGWindowListCopyWindowInfo(q.kCGWindowListOptionOnScreenOnly,0):
                        if item.get(q.kCGWindowOwnerPID)==proc.pid and item.get(q.kCGWindowLayer)==0:
                            return item[q.kCGWindowNumber]
                win=wait_for(window_id,proc,"Missing native window",log)
                subprocess.run(["screencapture","-x","-o","-l",str(win),str(output)],check=True)
            click("Back from settings")
            send(proc,"FOCUS_PASTE_FIXTURE")
            send(proc,"TYPE navigation draft")
            state(proc,log,draft="navigation draft")
            target(proc,log,"Submit composer")
            click("Settings")
            target(proc,log,"Settings page general")
            target(proc,log,"Settings Appearance")
            send(proc,"ESCAPE")
            send(proc,"FOCUS_PASTE_FIXTURE")
            send(proc,"SELECT_ALL")
            send(proc,"TYPE returned with escape")
            state(proc,log,draft="returned with escape")
            target(proc,log,"Submit composer")
        return {"rail_width":width,"no_matches":True,"prompts":True,"back":True,"cleared_on_reopen":True}


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary",type=Path)
    p.add_argument("worker",type=Path)
    p.add_argument("--screenshots",type=Path)
    args=p.parse_args()
    out=args.screenshots.resolve() if args.screenshots else None
    if out:out.mkdir(parents=True,exist_ok=True)
    baseline=reference(out/"electron.png" if out else None)
    rust=native(args.binary.resolve(),args.worker.resolve(),out/"rust.png" if out else None)
    assert abs(baseline["rail_width"]-rust["rail_width"])<=1,(baseline,rust)
    print(json.dumps({"electron":baseline,"rust":rust}))
