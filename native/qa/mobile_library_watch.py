"""Exercise encrypted session-list pushes from a real desktop and a gated loopback worker."""
import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import threading

from mobile_library import run
from mobile_pairing import open_mobile_settings, state
from paste_resources import send


class Model(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if not self.path.endswith("/chat/completions"):
            self.send_error(404)
            return
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        assert request["model"] == "scripted"
        self.server.calls.append(request)
        if len(self.server.calls) == 2:
            self.server.in_second.set()
            if not self.server.finish_second.wait(25):
                self.send_error(503)
                return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for delta, finish in [({"role":"assistant","content":"Mobile watch fixture answer"}, None), ({}, "stop")]:
            data = {"id":"fixture","object":"chat.completion.chunk","model":"scripted","created":1,
                    "choices":[{"index":0,"delta":delta,"finish_reason":finish}]}
            self.wfile.write(("data: "+json.dumps(data)+"\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")


def main(binary, worker):
    with ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
        server.calls = []
        server.in_second = threading.Event()
        server.finish_second = threading.Event()
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()

        def exercise(desktop, log, click, stage, toggle, main_project, child, alias_session):
            stage("start")
            toggle(main_project,[main_project])
            stage("main")
            toggle(child,[main_project,child])
            stage("child")
            toggle(main_project,[child])
            stage("unshared")
            toggle(main_project,[main_project,child])
            stage("restored")
            click("Back from settings")
            click("New session")

            def prompt(text):
                send(desktop,"FOCUS_PASTE_FIXTURE")
                send(desktop,"TYPE "+text)
                click("Submit composer")

            prompt("Create the mobile subscription fixture")
            stage("created")
            prompt("Wait for the mobile subscription fixture")
            assert server.in_second.wait(15), "Second local model request missing"
            stage("running")
            # Simulate a CLI-side session deletion. The desktop's ordinary end-of-turn
            # index refresh publishes both this deletion and the worker's final status.
            alias_session.unlink()
            server.finish_second.set()
            stage("idle")
            open_mobile_settings(desktop, log)
            devices = state(desktop,log,running=True)["devices"]
            assert len(devices)==1
            click("Mobile revoke "+devices[0]["id"])
            stage("revoked")
            assert len(server.calls)==2
        try:
            run(binary,worker,provider_port=server.server_port,watch=exercise)
            print("PASS: two encrypted viewers, project filter, grants, unwatch, saved session creation, "
                  "actual worker running/idle and CLI deletion, both sockets closed on revocation")
        finally:
            server.finish_second.set()
            server.shutdown()
            thread.join()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop",type=Path)
    parser.add_argument("worker",type=Path)
    args = parser.parse_args()
    main(args.desktop.resolve(),args.worker.resolve())
