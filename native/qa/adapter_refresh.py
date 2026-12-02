"""Reload project adapter declarations in an existing native session, including during a turn."""
import argparse
from pathlib import Path
import json
import subprocess
import tempfile
import threading
from http.server import ThreadingHTTPServer

from adapter_slash import state, submit
from capture import history
from paste_resources import send
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import ScriptedModel, seed
from theme_studio import opened

KEY = "workspace-checklist"
BUTTON = "Composer widget " + KEY
STABLE = "Composer widget magic-context-todos"
EXTENSION = """
import { appendFileSync } from "node:fs";
import { join } from "node:path";
export default function(pi) {
  let calls = 0, tui, tick = 0;
  pi.registerCommand("catalog-probe", {handler: async (op, ctx) => {
    const log = text => appendFileSync(join(ctx.cwd,"catalog.log"), text+"\\n");
    switch(op) {
      case "stable":
        ctx.ui.setWidget("magic-context-todos", ["◐ #stable Review existing adapter"]);
        break;
      case "clear":
        ctx.ui.setWidget("magic-context-todos", undefined);
        break;
      case "factory":
        ctx.ui.setWidget("workspace-checklist", undefined);
        ctx.ui.setWidget("workspace-checklist", (screen,theme) => {
          tui = screen;
          return {
            render() { log("render "+tick); return [theme.fg("accent","○ #phase"+tick+" Verify refreshed declaration")]; },
            dispose() { log("disposed"); }
          };
        });
        break;
      case "tick":
        tick++;
        tui?.requestRender();
        break;
    }
    log("command "+op+" "+(++calls));
  }});
}
"""


def adapter(root, key):
    dest = root/".pi/desktop/adapters"/(key+".json")
    dest.parent.mkdir(parents=True, exist_ok=True)
    decl = {"id":key, "displayName":"Workspace checklist","tier":"native","match":{"names":[key]},
            "widget":{"protocol":"todo-list-v1","placement":"aboveComposer","keys":[key],"tools":[],
                      "fields":{"items":"board.rows","id":"id","text":"caption","status":"status"},
                      "textLines":{"status":{"○":"pending"},"id":"^#(\\S+)\\s+"}}}
    dest.write_text(json.dumps(decl))
    return dest


def refresh_window(proc, log):
    current(proc, log, "Settings", click=True)
    current(proc, log, "Settings Adapters", click=True)
    current(proc, log, "Reload adapters", click=True)
    current(proc, log, "Back from settings", click=True)
    current(proc, log, "Settings page adapters", visible=False)


def check(binary, runtime):
    with tempfile.TemporaryDirectory(prefix="pi-adapter-live-") as temp, ThreadingHTTPServer(("127.0.0.1",0),ScriptedModel) as server:
        home = Path(temp).resolve()
        gate = home/"release-model"
        server.queue_gate = gate
        server.requests = []
        threading.Thread(target=server.serve_forever,daemon=True).start()
        try:
            agent,project,profile=seed(home,server.server_port)
            session=history(project,agent)
            with session.open("a") as out:
                out.write(json.dumps({"type":"custom","id":"5678abcd","parentId":"4567abcd","timestamp":"2026-11-21T12:01:00Z",
                    "customType":KEY,"data":{"board":{"rows":[{"id":"disk","caption":"Recover stored task","status":"done"}]}}})+"\n")
            extensions=agent/"extensions"
            extensions.mkdir()
            (extensions/"catalog.js").write_text(EXTENSION)
            with opened(binary,home,project,agent,profile,session,env_overrides={"PI_DESKTOP_RUNTIME":str(runtime)}) as (proc,log):
                receipt=project/"catalog.log"
                def recorded(s):
                    return receipt.exists() and s in receipt.read_text().splitlines()
                def command(op, number):
                    submit(proc,log,"/catalog-probe "+op)
                    wait_for(lambda: recorded("command "+op+" "+str(number)),proc,"Command state was lost: "+op,log)
                def worker_pid():
                    children=subprocess.check_output(["pgrep","-P",str(proc.pid)],text=True).split()
                    assert len(children)==1, children
                    return int(children[0])
                command("stable",1)
                pid=worker_pid()
                current(proc,log,STABLE,click=True)
                current(proc,log,"Adapter task stable")
                send(proc,"FOCUS_PASTE_FIXTURE")
                send(proc,"TYPE Keep this draft")
                refresh_window(proc,log)
                current(proc,log,"Adapter task stable")
                state(proc,log,draft="Keep this draft")
                command("clear",2)
                current(proc,log,STABLE,visible=False)
                path=adapter(project,KEY)
                refresh_window(proc,log)
                current(proc,log,BUTTON,click=True)
                current(proc,log,"Adapter task disk")
                command("factory",3)
                wait_for(lambda: recorded("render 0"),proc,"New adapter did not instantiate its factory",log)
                current(proc,log,"Adapter task phase0")
                command("tick",4)
                wait_for(lambda: recorded("render 1"),proc,"New factory did not handle invalidation",log)
                current(proc,log,"Adapter task phase1")
                assert worker_pid()==pid
                assert not server.requests
                submit(proc,log,"Read evidence.txt.")
                wait_for(lambda: gate.with_suffix(".started").exists(),proc,"Model gate was not reached",log)
                path.unlink()
                refresh_window(proc,log)
                current(proc,log,BUTTON)
                assert not recorded("disposed"), "Refresh affected an in-flight turn"
                gate.touch()
                wait_for(lambda: recorded("disposed"),proc,"Removed factory was not disposed after the turn",log,15)
                current(proc,log,BUTTON,visible=False)
                assert worker_pid()==pid
                command("tick",5)
                assert not recorded("render 2"), "Removed factory still redraws"
                assert receipt.read_text().splitlines().count("disposed")==1
                assert len(server.requests)==2, len(server.requests)
                return {"workerReused":True,"extensionStatePreserved":True,"draftAndExpansionPreserved":True,
                        "newDeclarationReplaysStoredTask":True,"newFactoryRendered":True,"busyRefreshDeferred":True,
                        "disposeCalls":1,"staleRedrawIgnored":True,"localProviderRequests":len(server.requests)}
        finally:
            gate.touch()
            server.shutdown()


if __name__=="__main__":
    cli=argparse.ArgumentParser(description=__doc__)
    for key in ("desktop","worker","output"): cli.add_argument(key,type=Path)
    args=cli.parse_args()
    result=check(args.desktop.resolve(),args.worker.resolve())
    args.output.write_text(json.dumps(result,indent=2)+"\n")
    print(json.dumps(result,indent=2))
