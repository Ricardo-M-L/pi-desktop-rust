"""Matched refresh and expansion of a long saved context in the two actual macOS clients."""
import argparse
from contextlib import contextmanager
import json
from pathlib import Path
import statistics
import subprocess
import tempfile
import time

from background_jobs_resources import screen_locked
from context_window import setup, state
from paste_resources import sample, send
from resources import ROOT, window
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import fixture_env
from terminal_pointer import Electron
from theme_studio import opened


@contextmanager
def controls(kind, home, binary, worker):
    agent,project,profile,session=setup(home,1000,"en")
    if kind=="native":
        with opened(binary,home,project,agent,profile,None,env_overrides={"PI_DESKTOP_RUNTIME":str(worker)}) as (p,log):
            ready=state(p,log,lambda d: d["preview"] and not d["loading"],"Native context")
            assert ready["preview"]["messageCount"]==1007 and not ready["worker"]
            def toggle(show):
                current(p,log,"Context segment 4",click=True)
                current(p,log,"Expanded context segment 4",visible=show)
            yield p.pid,p,log,toggle,lambda:current(p,log,"Refresh context",click=True)
        return
    (home/"session-path").write_text(str(session))
    log=home/"electron.log"
    env=dict(fixture_env(agent),HOME=str(home),XDG_CONFIG_HOME=str(home/".config"),
             PI_DESKTOP_E2E="1",PI_DESKTOP_E2E_PROJECT=str(project))
    with log.open("w") as stream, subprocess.Popen(["node",ROOT/"native/qa/context_window_reference.cjs",home],
            env=env,cwd=ROOT,stdin=subprocess.PIPE,stdout=stream,stderr=stream,text=True) as p:
        try:
            command=Electron(p,log).command
            pid=command("pid")
            assert command("open")==1007
            yield pid,p,log,lambda show:command("toggle",open=show),lambda:command("refresh")
        finally:
            if p.poll() is None:
                send(p,json.dumps({"op":"quit"}));p.stdin.close();p.wait(timeout=12)


def benchmark(args):
    results=[]
    for pair in range(args.pairs):
        order=("electron","native") if pair%2==0 else ("native","electron")
        for kind in order:
            with tempfile.TemporaryDirectory(prefix="pi-context-perf-") as tmp:
                with controls(kind,Path(tmp).resolve(),args.desktop,args.worker) as (pid,proc,log,toggle,refresh):
                    bounds=wait_for(lambda:window(pid),proc,"Visible inspector",log)
                    toggle(True);toggle(False)
                    time.sleep(1.5)
                    def exercise():
                        refresh()
                        for show in [True,False]*3:
                            toggle(show)
                            time.sleep(.12)
                    _,obs=sample(pid,exercise,args.seconds)
                    results.append({"pair":pair+1,"client":kind,"bounds":bounds,"screenLocked":screen_locked(),**obs})
    keys=("cpu_percent_one_core_including_reaped","median_footprint_mib","peak_sampled_footprint_mib","visible_reply_s")
    medians={kind:{k:round(statistics.median(r[k] for r in results if r["client"]==kind),3) for k in keys}
             for kind in ("native","electron")}
    return {"pairs":args.pairs,"seconds":args.seconds,"displayedMessages":1007,
            "actions":"Refresh once and expand and collapse the same tool result three times.",
            "counter":"proc_pid_rusage v1 tree endpoint CPU including reaped child processes, Mach timebase corrected.",
            "medians":medians,"runs":results}


if __name__=="__main__":
    p=argparse.ArgumentParser()
    for name in ("desktop","worker"): p.add_argument(name,type=lambda v:Path(v).resolve())
    p.add_argument("--pairs",type=int,default=5)
    p.add_argument("--seconds",type=int,default=8)
    print(json.dumps(benchmark(p.parse_args()),indent=2))
