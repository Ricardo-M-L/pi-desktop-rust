"""Click session-scoped extension status controls in a native desktop window."""
import argparse
import json
import subprocess
import tempfile
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path

from adapter_panels import declaration
from adapter_slash import state, submit
from capture import history
from paste_resources import send
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import ScriptedModel, seed
from terminal_pointer import Native
from theme_studio import opened


def define(project, name, key, action):
    root = project / ".pi/desktop/adapters"
    root.mkdir(parents=True, exist_ok=True)
    destination = root / (name + ".adapter.json")
    adapter = json.loads(destination.read_text()) if destination.is_file() else {"id":name, "displayName":name, "tier":"native", "match":{"names":[name]}}
    adapter["statusBar"] = {"protocol":"status-pill-v1", "statusKeys":[key], "title":name, "icon":"Activity", "clickAction":action}
    destination.write_text(json.dumps(adapter))


def check(binary, runtime, out, package=None):
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-extension-status-") as tmp, ThreadingHTTPServer(("127.0.0.1",0), ScriptedModel) as server:
        server.requests = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            home = Path(tmp).resolve()
            agent, project, profile = seed(home, server.server_port)
            session = history(project, agent)
            preferences = profile / "pi-desktop.json"
            preferences.write_text(json.dumps({**json.loads(preferences.read_text()), "theme":"system"}))
            if package:
                settings = agent / "settings.json"
                settings.write_text(json.dumps({**json.loads(settings.read_text()), "packages":[str(package)]}))
                subprocess.run(["git","init","-q",project],check=True)
                for key,val in (("user.name","QA"),("user.email","qa@example.test")):
                    subprocess.run(["git","-C",project,"config",key,val],check=True)
                subprocess.run(["git","-C",project,"add","evidence.txt"],check=True)
                subprocess.run(["git","-C",project,"commit","-qm","Fixture"],check=True)
            (project / "board.json").write_text(json.dumps({"items":[{"name":"Review completed"}]}))
            declaration(project,"Build log","list",{"type":"json","path":"board.json","itemsPath":"$.items","fields":{"title":"$.name"}})
            for name,key,action in [
                ("Context","demo-context",{"type":"open-panel","panelId":"context"}),
                ("Build log","demo-log",{"type":"open-panel"}),
                ("Progress","demo-passive",{"type":"none"}),
                ("Review","demo-review",{"type":"slash","command":"/status-ack selected session"}),
            ]:
                define(project,name,key,action)
            extensions = agent / "extensions"
            extensions.mkdir()
            (extensions/"markers.js").write_text("""
import { appendFileSync } from "node:fs";
import { join } from "node:path";
export default function(pi) {
  pi.registerCommand("status-show", {handler: async (_args, ctx) => {
    ctx.ui.setStatus("demo-context", "Context");
    ctx.ui.setStatus("demo-log", "Build log");
    ctx.ui.setStatus("demo-review", "\\x1b[32mReview build\\x1b[0m");
    ctx.ui.setStatus("demo-passive", "4 of 6");
    ctx.ui.setStatus("ignored", "Invisible");
    ctx.ui.setStatus("rewind", "2 snapshots");
  }});
  pi.registerCommand("status-ack", {handler: async (args,ctx) => {
    appendFileSync(join(ctx.cwd,"receipt"),args + "\\n");
    ctx.ui.setStatus("demo-review","\\x1b[0m ");
  }});
}
""".replace('ctx.ui.setStatus("rewind", "2 snapshots");', '' if package else 'ctx.ui.setStatus("rewind", "2 snapshots");'))
            screen = home/"screen.png"
            with opened(binary,home,project,agent,profile,session,env_overrides={
                "PI_DESKTOP_RUNTIME":str(runtime),"PI_DESKTOP_QA_WINDOW_CAPTURE":str(screen),
            }) as (proc,log):
                app = Native(proc,log,screen)
                submit(proc,log,"/status-show")
                for key in ("demo-context","demo-log","demo-review","demo-passive","rewind"):
                    current(proc,log,"Adapter status "+key)
                current(proc,log,"Adapter status ignored",visible=False)
                send(proc,"FOCUS_PASTE_FIXTURE")
                send(proc,"TYPE Keep my draft")
                app.theme("light")
                app.capture(out/"status-light.png")
                app.theme("dark")
                app.capture(out/"status-dark.png")
                current(proc,log,"Adapter status demo-passive",click=True)
                state(proc,log,draft="Keep my draft",config=None)
                current(proc,log,"Adapter status demo-review",click=True)
                receipt=project/"receipt"
                wait_for(lambda: receipt.is_file() and receipt.read_text()=="selected session\n",proc,"Slash status did not run once",log)
                current(proc,log,"Adapter status demo-review",visible=False)
                state(proc,log,draft="Keep my draft")
                current(proc,log,"Adapter status demo-context",click=True)
                state(proc,log,context=True)
                current(proc,log,"Adapter status demo-log",click=True)
                current(proc,log,"Adapter item Review completed")
                current(proc,log,"Adapter status rewind",click=True)
                state(proc,log,config="pi-rewind-hook",draft="Keep my draft")
                send(proc, "ESCAPE")
                state(proc,log,config=None)
                current(proc,log,"New session",click=True)
                current(proc,log,"Adapter status demo-passive",visible=False)
                assert not server.requests, "A status action contacted the model"
            return {"rewindPackage":json.loads((package/"package.json").read_text())["version"] if package else None,
                    "slashCommand":"selected session","draftPreserved":True,"realProviderRequests":0,
                    "clearRemovedControl":True,"builtInPanel":True,"adapterPanel":True,"configPage":"pi-rewind-hook",
                    "passiveControl":True,"sessionIsolation":True,"sameWindowLightDark":True}
        finally:
            server.shutdown()


if __name__ == "__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    for key in ("desktop","runtime","output"): parser.add_argument(key,type=Path)
    parser.add_argument("--package",type=Path)
    args=parser.parse_args()
    result=check(args.desktop.resolve(),args.runtime.resolve(),args.output.resolve(),args.package.resolve() if args.package else None)
    (args.output/"status.json").write_text(json.dumps(result,indent=2)+"\n")
    print(json.dumps(result,indent=2))
