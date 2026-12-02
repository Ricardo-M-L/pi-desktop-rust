"""Exercise extension widgets through real native windows and a local Pi worker."""
import argparse
import json
import subprocess
import tempfile
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path

from adapter_slash import state, submit
from capture import history
from paste_resources import send
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import ScriptedModel, seed
from terminal_pointer import Native
from theme_studio import opened


KEY = "magic-context-todos"
BUTTON = "Composer widget " + KEY
FIXTURE = """
import { appendFileSync } from "node:fs";
import { join } from "node:path";
export default function(pi) {
  const key = "magic-context-todos";
  let oldTui, tick = 0;
  pi.registerCommand("widget-probe", { handler: async (arg, ctx) => {
    const log = (s) => appendFileSync(join(ctx.cwd, "widget-receipt"), s + "\\n");
    if (arg === "factory") {
      ctx.ui.setWidget(key, (tui, theme) => {
        oldTui = tui;
        return {
          render(width) {
            log("render " + width + " " + tick);
            return ["◆ Todos — workspace", theme.fg("accent", tick ? "├─ ◐ #tick Package workspace" : "├─ ◐ #build Build workspace"), "└─ ✓ #docs Review docs", "+1 more"];
          },
          dispose() { log("dispose"); }
        };
      });
    } else if (arg === "tick" || arg === "stale") {
      tick++;
      oldTui.requestRender();
      oldTui.requestRender();
    } else if (arg === "structured") {
      ctx.ui.setWidget(key, {todos:[
        {id:"one", content:"Review generated files", status:"in_progress", priority:"high"},
        {id:"two", content:"Update the release notes", status:"pending", priority:"low"},
        {id:"three", content:"Build the workspace", status:"completed"},
        {id:"four", content:"Remove obsolete fixtures", status:"cancelled"}
      ]});
    } else if (arg === "text") {
      ctx.ui.setWidget(key, ["○ #stray Text-only summary"]);
    } else if (arg === "clear") {
      ctx.ui.setWidget(key, undefined);
    }
    log("handled " + arg);
  }});
  pi.registerTool({
    name:"todowrite", label:"Write tasks", description:"Write the test workspace task list",
    parameters:{type:"object",properties:{},additionalProperties:false},
    async execute() {
      return {content:[{type:"text",text:"Saved workspace tasks"}],
        details:{todos:[{id:"tool",content:"Publish the verified build",status:"in_progress",priority:"high"}]}};
    }
  });
}
"""


def check(binary, worker, out):
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-composer-widgets-") as temp, ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel) as server:
        server.requests = []
        server.fixture_tool = ("todowrite", {})
        server.fixture_reply = "Workspace tasks saved."
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            home = Path(temp).resolve()
            agent, project, profile = seed(home, server.server_port)
            session = history(project, agent)
            prefs = profile / "pi-desktop.json"
            prefs.write_text(json.dumps({**json.loads(prefs.read_text()), "theme":"system"}))
            extensions = agent / "extensions"
            extensions.mkdir()
            (extensions/"widgets.js").write_text(FIXTURE)
            screen, receipt = home/"screen.png", project/"widget-receipt"
            env = {"PI_DESKTOP_RUNTIME":str(worker), "PI_DESKTOP_QA_WINDOW_CAPTURE":str(screen)}
            def open_window():
                return opened(binary, home, project, agent, profile, session, env_overrides=env)
            with open_window() as (proc, log):
                app = Native(proc, log, screen)
                def probe(arg):
                    submit(proc, log, "/widget-probe " + arg)
                    wait_for(lambda: receipt.exists() and "handled "+arg in receipt.read_text().splitlines(),
                             proc, "Widget command did not finish: " + arg, log)
                probe("factory")
                current(proc, log, BUTTON, click=True)
                current(proc, log, "Adapter task build")
                current(proc, log, "Adapter task docs")
                probe("tick")
                current(proc, log, "Adapter task tick")
                current(proc, log, "Adapter task build", visible=False)
                probe("structured")
                current(proc, log, "Adapter task one")
                probe("stale")
                probe("text")
                current(proc, log, "Adapter task stray", visible=False)
                current(proc, log, "Adapter task four")
                send(proc, "FOCUS_PASTE_FIXTURE")
                send(proc, "TYPE Draft release checklist")
                for theme in ("light","dark"):
                    app.theme(theme)
                    current(proc, log, "Adapter task two")
                    app.capture(out/("widgets-" + theme + ".png"))
                current(proc, log, BUTTON, click=True)
                current(proc, log, "Adapter task one", visible=False)
                current(proc, log, BUTTON, click=True)
                current(proc, log, "Adapter task one")
                state(proc, log, draft="Draft release checklist")
                probe("clear")
                current(proc, log, BUTTON, visible=False)
                events = receipt.read_text().splitlines()
                assert [e for e in events if e.startswith("render ")] == ["render 80 0","render 80 1"], events
                assert events.count("dispose") == 1, events
                assert not server.requests, len(server.requests)
                submit(proc, log, "Save my workspace tasks.")
                current(proc, log, BUTTON)
                # Explicit clearing preserves the user's expansion preference for the session.
                current(proc, log, "Adapter task tool")
                wait_for(lambda: "Publish the verified build" in session.read_text(), proc, "No saved tool result", log)
                current(proc, log, "New session", click=True)
                current(proc, log, BUTTON, visible=False)
            with open_window() as (proc, log):
                current(proc, log, BUTTON, click=True)
                current(proc, log, "Adapter task tool")
                cold_worker = subprocess.run(["pgrep", "-P", str(proc.pid)], capture_output=True).stdout.strip()
                assert not cold_worker, "Reading the saved widget launched a worker"
            return {"factoryRenderWidth":80, "renders":2, "disposeCalls":1, "staleRedrawIgnored":True,
                    "structuredOverridesText":True, "explicitClear":True, "draftPreserved":True,
                    "sessionIsolation":True, "sameWindowLightDark":True, "liveTool":"todowrite",
                    "coldToolResultWithoutWorker":True, "localModelRequests":len(server.requests)}
        finally:
            server.shutdown()


def check_goal(binary, worker, package):
    """Resume the package's legacy goal entry, then display its real get_goal result."""
    with tempfile.TemporaryDirectory(prefix="pi-published-goal-") as temp, ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel) as server:
        server.requests = []
        server.fixture_tool = ("get_goal", {"section":"tasks"})
        server.fixture_reply = "The workspace task list is ready."
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            home = Path(temp).resolve()
            agent, project, profile = seed(home, server.server_port)
            session = history(project, agent)
            settings = agent / "settings.json"
            settings.write_text(json.dumps({**json.loads(settings.read_text()), "packages":[str(package)]}))
            goal = {"id":"workspace-checks","objective":"Verify the packaging checklist","status":"paused",
                    "taskList":{"tasks":[{"id":"archive","title":"Verify release archive","status":"pending"},
                                         {"id":"catalog","title":"Inspect adapter catalog","status":"done"}]}}
            with session.open("a") as stream:
                stream.write(json.dumps({"type":"custom","customType":"pi-goal-state","id":"5678abcd",
                                         "parentId":"4567abcd","timestamp":"2026-11-21T12:01:00.000Z",
                                         "data":{"goal":goal}})+"\n")
            def window():
                return opened(binary, home, project, agent, profile, session, env_overrides={"PI_DESKTOP_RUNTIME":str(worker)})
            button = "Composer widget pi-goal-x-tasks"
            with window() as (proc, log):
                current(proc, log, button, visible=False)
                submit(proc, log, "Read the current goal tasks.")
                def result():
                    entries = [json.loads(line) for line in session.read_text().splitlines()]
                    return next((e["message"] for e in entries if e.get("message",{}).get("role") == "toolResult"
                                 and e["message"].get("toolName") == "get_goal"), None)
                reply = wait_for(result, proc, "Missing published get_goal tool result", log, 18)
                tasks = reply.get("details",{}).get("goal",{}).get("taskList",{}).get("tasks",[])
                assert [t["id"] for t in tasks] == ["archive","catalog"], reply
                current(proc, log, button, click=True)
                current(proc, log, "Adapter task archive")
                current(proc, log, "Adapter task catalog")
            with window() as (proc, log):
                current(proc, log, button, click=True)
                current(proc, log, "Adapter task archive")
                assert not subprocess.run(["pgrep","-P",str(proc.pid)], capture_output=True).stdout.strip()
            return {"package":json.loads((package/"package.json").read_text())["version"], "tool":"get_goal",
                    "taskIds":[t["id"] for t in tasks], "coldReopenWithoutWorker":True}
        finally:
            server.shutdown()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("desktop","worker","output"):
        parser.add_argument(arg, type=Path)
    parser.add_argument("--goal-package", type=Path)
    args = parser.parse_args()
    result = check(args.desktop.resolve(), args.worker.resolve(), args.output.resolve())
    if args.goal_package:
        result["publishedGoal"] = check_goal(args.desktop.resolve(), args.worker.resolve(), args.goal_package.resolve())
    (args.output/"widgets.json").write_text(json.dumps(result, indent=2)+"\n")
    print(json.dumps(result, indent=2))
