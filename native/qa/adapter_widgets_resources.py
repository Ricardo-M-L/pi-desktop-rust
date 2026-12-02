"""Measure the full process trees while expanding the same long task list in both clients."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import threading
import time
from http.server import ThreadingHTTPServer

from adapter_slash import submit
from adapter_widgets import BUTTON
from background_jobs_resources import screen_locked
from paste_resources import file_digest, sample, send
from resources import ROOT, window
from review_line_reference import current
from review_multifile_resources import METRICS, display, set_window
from review_resources import REFERENCE, wait_for
from rpc_turn import ScriptedModel, fixture_env, seed
from terminal_pointer import Electron
from theme_studio import opened


EXTENSION = """
import { writeFileSync } from "node:fs";
import { join } from "node:path";
export default function(pi) {
  pi.registerTool({name:"todowrite", label:"Workspace tasks", description:"Load the workspace checklist",
    parameters:{type:"object",properties:{},additionalProperties:false},
    async execute(_id,_params,_signal,_onUpdate,ctx) {
      const todos=Array.from({length:512},(_,i)=>({id:"entry-"+i, content:"Verify package "+i,
        status:i%3===0?"completed":i===1?"in_progress":"pending", priority:i%7===0?"high":"low"}));
      writeFileSync(join(ctx.cwd,"workspace-list.json"), JSON.stringify(todos));
      return {content:[{type:"text",text:"Loaded 512 tasks."}], details:{todos}};
    }
  });
}
"""


@contextmanager
def controls(kind, home, agent, project, profile, binary, worker):
    if kind == "electron":
        log = home/"electron.log"
        env = dict(fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home/".config"),
                   PI_DESKTOP_E2E="1", PI_DESKTOP_E2E_PROJECT=str(project))
        with log.open("w") as out, subprocess.Popen(["node",ROOT/"native/qa/adapter_widgets_reference.cjs",home],cwd=ROOT,
                env=env,stdin=subprocess.PIPE,stdout=out,stderr=out,text=True) as proc:
            try:
                cmd = Electron(proc,log).command
                pid = cmd("pid")
                cmd("launch")
                yield proc, log, pid, lambda expanded: cmd("toggle",value=expanded), lambda: cmd("last")
            finally:
                if proc.poll() is None:
                    send(proc,json.dumps({"op":"quit"}))
                    proc.stdin.close()
                    proc.wait(timeout=12)
        return
    with opened(binary,home,project,agent,profile,None,env_overrides={"PI_DESKTOP_RUNTIME":str(worker)}) as (proc,log):
        submit(proc,log,"Load the workspace checklist.")
        current(proc,log,BUTTON)
        def toggle(expanded):
            current(proc,log,BUTTON,click=True)
            current(proc,log,"Adapter task entry-0",visible=expanded)
        def last():
            send(proc,"WHEEL_AT Adapter task entry-0\t-50000")
            current(proc,log,"Adapter task entry-511")
        yield proc, log, proc.pid, toggle, last


def one(kind, binary, worker, geometry):
    with tempfile.TemporaryDirectory(prefix="pi-widget-bench-") as tmp, ThreadingHTTPServer(("127.0.0.1",0),ScriptedModel) as server:
        server.requests = []
        server.fixture_tool = ("todowrite",{})
        server.fixture_reply = "Workspace checklist ready."
        threading.Thread(target=server.serve_forever,daemon=True).start()
        try:
            home = Path(tmp).resolve()
            agent,project,profile = seed(home,server.server_port)
            set_window(profile,geometry)
            (agent/"extensions").mkdir()
            (agent/"extensions/tasks.js").write_text(EXTENSION)
            with controls(kind,home,agent,project,profile,binary,worker) as (proc,log,pid,toggle,last):
                last_bounds, since = None, time.monotonic()
                def stable():
                    nonlocal last_bounds, since
                    now = window(pid)
                    if not now or now != last_bounds:
                        last_bounds, since = now, time.monotonic()
                        return None
                    # With the display asleep Quartz can retain a scaled window-opening frame.
                    if len(server.requests) == 2 and time.monotonic() - since > .4:
                        return now
                    return None
                bounds = wait_for(stable, proc, "Expected a settled window and completed tool call",log)
                assert all(abs(bounds[k]-geometry[k]) <= geometry["Width"] * .025 for k in bounds), (bounds, geometry)
                data = (project/"workspace-list.json").read_bytes()
                assert len(json.loads(data)) == 512
                locked = screen_locked()
                def exercise():
                    for expanded in (True,False,True,False,True,False):
                        toggle(expanded)
                        time.sleep(.12)
                _, measures = sample(pid,exercise,8)
                measures["six_toggles_s"] = measures.pop("visible_reply_s")
                assert window(pid) == bounds and len(server.requests) == 2, (window(pid), bounds, len(server.requests))
                toggle(True)
                last()
                return {"app":kind,"metrics":measures,"display":display(bounds),"observed_outer_bounds":bounds,"locked_before":locked,
                        "locked_after":screen_locked(),"last_task_visible":True,"rows_sha256":hashlib.sha256(data).hexdigest()}
        finally:
            server.shutdown()


if __name__ == "__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    for arg in ("desktop","worker","output"): cli.add_argument(arg,type=Path)
    cli.add_argument("--pairs",type=int,default=3)
    args=cli.parse_args()
    binary,worker=args.desktop.resolve(),args.worker.resolve()
    geometry={"X":48,"Y":64,"Width":1000,"Height":720}
    report={"reference":REFERENCE,"reference_main_sha256":file_digest(ROOT/"out/main/index.js"),
            "native_desktop_sha256":file_digest(binary),"native_worker_sha256":file_digest(worker),"requested_outer_geometry":geometry,
            "macos":platform.mac_ver()[0],"host":subprocess.check_output(["sysctl","-n","machdep.cpu.brand_string"],text=True).strip(),
            "method":"One local tool returns the same 512 annotated tasks. Each window expands and collapses the composer list three times. Eight seconds of full-process-tree activity per run.","runs":[]}
    for pair in range(args.pairs):
        for app in (("rust","electron") if pair%2 else ("electron","rust")):
            run=one(app,binary,worker,geometry)
            if report["runs"]:
                for key in ("display","rows_sha256","locked_before","locked_after"):
                    assert run[key]==report["runs"][0][key], key
                first = report["runs"][0]["observed_outer_bounds"]
                bounds = run["observed_outer_bounds"]
                assert all(abs(bounds[key]-first[key]) <= 1 for key in first), (bounds, first)
            report["runs"].append(dict(pair=pair+1,**run))
            args.output.write_text(json.dumps(report,indent=2)+"\n")
            print(pair+1,app,run["metrics"]["median_footprint_mib"],run["metrics"]["cpu_percent_one_core_including_reaped"],flush=True)
    report["medians"]={kind:{key:statistics.median(r["metrics"][key] for r in report["runs"] if r["app"]==kind)
                             for key in METRICS} for kind in ("electron","rust")}
    args.output.write_text(json.dumps(report,indent=2)+"\n")
