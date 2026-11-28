"""Exercise adapter slash routing, a real extension, and shared JSON in a macOS window."""

import argparse
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import threading

from capture import history
from models_resources import edit_field, target
from paste_resources import send
from resources import window
from review_resources import wait_for
from rpc_turn import Rpc, fixture_env, seed


def state(proc, log, **expected):
    offset = log.stat().st_size

    def matches():
        send(proc, "ADAPTER_STATUS")
        with log.open("rb") as reader:
            reader.seek(offset)
            for line in reversed(reader.read().decode().splitlines()):
                if line.startswith("PI_ADAPTER "):
                    value = json.loads(line[len("PI_ADAPTER "):])
                    if all(value.get(k) == v for k, v in expected.items()):
                        return value
        return None

    return wait_for(matches, proc, f"Expected adapter state {expected}", log, 12)


def submit(proc, log, text):
    send(proc, "FOCUS_PASTE_FIXTURE")
    send(proc, "SELECT_ALL")
    send(proc, "TYPE " + text)
    target(proc, log, "Submit composer", click=True)


def run(binary, worker):
    class Provider(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_POST(self):
            self.server.calls += 1
            self.send_error(500, "Desktop routes must not call the model")

    with tempfile.TemporaryDirectory(prefix="pi-adapter-ui-") as tmp, \
            http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        server.calls = 0
        threading.Thread(target=server.serve_forever, daemon=True).start()
        home = Path(tmp)
        agent, project, profile = seed(home, server.server_port)
        session = history(project, agent)
        extensions = agent / "extensions"
        extensions.mkdir()
        (extensions / "quality.js").write_text("""
            export default function(pi) {
                pi.registerCommand("quality", {
                    description: "Offline fixture extension",
                    handler: async (args, ctx) => {
                        if (args === "check dialog") {
                            const accepted = await ctx.ui.confirm("Quality fixture", "Accept?");
                            if (!accepted) throw new Error("Missing confirmation");
                        }
                        ctx.ui.notify("QA quality: " + args,"info");
                    }
                });
            }
        """)
        rpc = Rpc(worker, agent, project)
        try:
            rpc.write(type="desktop_invoke_extension", id="interactive", name="quality", args="check dialog")
            dialog = rpc.until(lambda e: e.get("method") == "confirm")
            assert dialog["title"] == "Quality fixture"
            rpc.write(type="extension_ui_response", id=dialog["id"], confirmed=True)
            reply = rpc.until(lambda e: e.get("id") == "interactive")
            assert reply["success"]
        finally:
            rpc.close()
        config = home / ".pi" / "agent" / "pi-quality.json"
        config.parent.mkdir(parents=True)
        initial = {"gate": True, "model": "original/model", "unrelated": {"preserve": 1}}
        config.write_text(json.dumps(initial))
        log = home / "desktop.log"
        env = dict(fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"),
                   PI_DESKTOP_QA_INPUT="1", PI_DESKTOP_RUNTIME=str(worker))
        with log.open("w") as out:
            proc = subprocess.Popen([binary, "--agent-dir", agent, "--project", project,
                                     "--data-dir", profile, "--session", session],
                                    stdin=subprocess.PIPE, stdout=out, stderr=out, text=True,
                                    env=env, cwd=project, start_new_session=True)
            try:
                wait_for(lambda: window(proc.pid), proc, "Expected a macOS window", log)
                submit(proc, log, "/quality")
                state(proc, log, config="pi-quality", draft="")
                target(proc, log, "Adapter field gate", click=True)
                edit_field(proc, log, "Adapter field model", "qa/saved")
                target(proc, log, "Save adapter settings", click=True)
                expected = dict(initial, gate=False, model="qa/saved")
                wait_for(lambda: json.loads(config.read_text()) == expected, proc,
                         "Shared extension config was not saved", log)
                assert json.loads(Path(str(config) + ".bak").read_text()) == initial
                send(proc, "ESCAPE")
                state(proc, log, config=None)
                submit(proc, log, "/quality gate off")
                state(proc, log, notice="QA quality: gate off", draft="")
                submit(proc, log, "/context")
                state(proc, log, context=True, config=None)
                submit(proc, log, "/image-gen generate an icon")
                state(proc, log, draft="/image-gen generate an icon",
                      error="Extension command /image-gen is not registered in this session")
                assert server.calls == 0, server.calls
            finally:
                if proc.poll() is None:
                    os.killpg(proc.pid, signal.SIGTERM)
                    proc.wait(timeout=10)
                server.shutdown()
        return {"config_saved": True, "backup_preserved": True, "extension_args": "gate off",
                "context_panel": True, "interactive_extension": True, "missing_extension_restored_input": True,
                "model_requests": server.calls}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve())))
