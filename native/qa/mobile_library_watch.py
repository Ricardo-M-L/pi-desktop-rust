"""Exercise encrypted session-list pushes from a real desktop and a gated loopback worker."""
import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import threading

from mobile_library import run
from mobile_pairing import open_mobile_settings, state
from paste_resources import send
from review_resources import wait_for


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
        call = len(self.server.calls)
        second = call == 2
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        chunks = [({"role":"assistant","content":"Mobile watch fixture answer"}, None), ({}, "stop")]
        if second:
            chunks = [({"role":"assistant","content":"First streamed fragment"}, None),
                      ({"content":" and final fragment"}, None), ({}, "stop")]
        if self.server.rich and call == 1:
            chunks[0] = ({"role":"assistant","content":"The build reads its settings from `config.toml`."}, None)
        if self.server.rich and second:
            chunks[0] = ({"role":"assistant","content":"The test suite passed."}, None)
            chunks[1] = ({"content":"\n\n**Verification**\n\n```sh\ncargo test --locked\n```"}, None)
        if call == 3:
            chunks = [({"role":"assistant","content":"Opening evidence"},None),
                ({"tool_calls":[{"index":0,"id":"mobile-live-read","type":"function","function":{
                    "name":"read","arguments":json.dumps({"path":"stream-evidence.txt"})}}]},None),({}, "tool_calls")]
        elif call == 4:
            assert any(m["role"] == "tool" for m in request["messages"])
            self.server.tool_read.set()
            if not self.server.finish_tool.wait(35): return
            chunks = [({"role":"assistant","content":"PRIVATE-AFTER-WITHDRAWAL"},None),({}, "stop")]
        for i, (delta, finish) in enumerate(chunks):
            data = {"id":"fixture","object":"chat.completion.chunk","model":"scripted","created":1,
                    "choices":[{"index":0,"delta":delta,"finish_reason":finish}]}
            self.wfile.write(("data: "+json.dumps(data)+"\n\n").encode())
            self.wfile.flush()
            if second and i == 0:
                self.server.in_second.set()
                if not self.server.finish_second.wait(35):
                    return
        self.wfile.write(b"data: [DONE]\n\n")


@contextmanager
def gated_model(*, rich=False):
    with ThreadingHTTPServer(("127.0.0.1", 0), Model) as server:
        server.rich = rich
        server.calls = []
        server.in_second = threading.Event()
        server.finish_second = threading.Event()
        server.tool_read = threading.Event()
        server.finish_tool = threading.Event()
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()

        try:
            yield server
        finally:
            server.finish_second.set()
            server.finish_tool.set()
            server.shutdown()
            thread.join()


def main(binary, worker):
    with gated_model() as server:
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
            (main_project / "stream-evidence.txt").write_text("LIVE-BEGIN\n" + "tool output row\n"*375 + "LIVE-END\n")
            prompt("Read the stream evidence")
            assert server.tool_read.wait(15), "Desktop worker did not read the file"
            stage("tool")
            open_mobile_settings(desktop, log)
            toggle(main_project,[child])
            stage("withdrawn")
            server.finish_tool.set()
            sessions = main_project.parent / "agent" / "sessions"
            wait_for(lambda: any("PRIVATE-AFTER-WITHDRAWAL" in f.read_text()
                                 for f in sessions.rglob("*.jsonl") if f.is_file()),
                     desktop, "The final response was never written", log)
            stage("no-late-text")
            devices = state(desktop,log,running=True)["devices"]
            assert len(devices)==1
            click("Mobile revoke "+devices[0]["id"])
            stage("revoked")
            assert len(server.calls)==4
        run(binary,worker,provider_port=server.server_port,watch=exercise)
        print("PASS: encrypted list and timeline subscriptions, live text, interrupted connection replay, "
              "mid-run snapshots, real worker settlement, workspace withdrawal and device revocation")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop",type=Path)
    parser.add_argument("worker",type=Path)
    args = parser.parse_args()
    main(args.desktop.resolve(),args.worker.resolve())
