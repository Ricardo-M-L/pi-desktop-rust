"""Exercise an adapter's authenticated model picker, connection check and workspace reload."""
import argparse
import http.server
import json
import tempfile
import threading
from pathlib import Path

from adapter_slash import state, submit
from capture import history
from models_resources import target
from paste_resources import send
from rpc_turn import seed
from theme_studio import opened


class Service(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.headers.get("Authorization") != "Bearer fixture-secret" or self.path != "/models":
            self.send_error(403)
            return
        self.server.calls.append("models")
        self.respond({"data": [{"id": "model-id", "label": "Display name"}, {"id": "another-id"}]})

    def do_POST(self):
        data = self.rfile.read(int(self.headers.get("Content-Length", 0)))
        if self.path != "/check" or self.headers.get("Authorization") != "Bearer fixture-secret" or json.loads(data) != {"probe": True}:
            self.send_error(403)
            return
        self.server.calls.append("check")
        self.respond({"data": [1, 2, 3]})

    def respond(self, message):
        data = json.dumps(message).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


def run(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-adapter-operations-") as tmp, http.server.ThreadingHTTPServer(("127.0.0.1", 0), Service) as server:
        server.calls = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        session = history(project, agent)
        base = f"http://127.0.0.1:{server.server_port}"
        auth = {"Authorization": "Bearer ${token}"}
        properties = {"secret": "fixture-secret", "endpoint": base, "selected": "original", "unrelated": 15}
        config = project / "service.json"
        config.write_text(json.dumps(properties))
        declaration = {"id": "fixture-options", "tier": "native", "match": {"commands": ["/fixture-options"]},
                       "slash": {"/fixture-options": "config-page"},
                       "config": {"configFile": "service.json", "fileKeyMap": {"token": "secret", "url": "endpoint", "model": "selected"},
                                  "sections": [{"fields": [{"key": "token", "type": "secret"}, {"key": "url", "type": "text"},
                                                          {"key": "model", "type": "select", "optionsFrom": {"url": "${url}/models", "itemsPath": "data",
                                                                                                           "headers": auth, "labelFrom": "label"}}]}],
                                  "actions": [{"id": "check", "type": "httpCheck", "method": "POST", "url": "${url}/check", "headers": auth,
                                               "body": {"probe": True}, "report": {"countPath": "data.length", "label": "models"}},
                                              {"id": "reload", "type": "reload"}]}}
        manifest = project / ".pi/desktop/adapters/fixture-options.json"
        manifest.parent.mkdir(parents=True)
        manifest.write_text(json.dumps(declaration))
        try:
            with opened(binary, home, project, agent, profile, session, env_overrides={"PI_DESKTOP_RUNTIME": str(worker)}) as (proc, log):
                # Asking for the model picker starts a real workspace worker without submitting a model turn.
                submit(proc, log, "/model")
                send(proc, "ESCAPE")
                submit(proc, log, "/fixture-options")
                state(proc, log, config="fixture-options")
                click = lambda k: target(proc, log, k, click=True)
                click("Refresh adapter options model")
                click("Adapter field model")
                click("Adapter option model model-id")
                click("Save adapter settings")
                click("Run adapter action check")
                target(proc, log, "Adapter result check POST HTTP 200 models: 3")
                click("Run adapter action reload")
                target(proc, log, "Adapter result reload reloaded")
                state(proc, log, notice="Resources reloaded")
                saved = json.loads(config.read_text())
                assert saved == {**properties, "selected": "model-id"}, saved.keys()
                assert server.calls == ["models", "check"], server.calls
                assert "fixture-secret" not in log.read_text()
            return {"stored_id": saved["selected"], "service_calls": server.calls, "saved_fields_preserved": True, "reloaded": True}
        finally:
            server.shutdown()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve())))
