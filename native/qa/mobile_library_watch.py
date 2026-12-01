"""Exercise encrypted session-list pushes from a real desktop and a gated loopback worker."""
import argparse
from contextlib import contextmanager
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
import subprocess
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
        if not self.server.rich and call == 3:
            chunks = [({"role":"assistant","content":"Opening evidence"},None),
                ({"tool_calls":[{"index":0,"id":"mobile-live-read","type":"function","function":{
                    "name":"read","arguments":json.dumps({"path":"stream-evidence.txt"})}}]},None),({}, "tool_calls")]
        elif not self.server.rich and call == 4:
            assert any(m["role"] == "tool" for m in request["messages"])
            self.server.tool_read.set()
            if not self.server.finish_tool.wait(35): return
            chunks = [({"role":"assistant","content":"PRIVATE-AFTER-WITHDRAWAL"},None),({}, "stop")]
        if not self.server.rich and call == 5:
            self.server.remote_started.set()
            if not self.server.finish_remote.wait(40):
                return
        hold = "Hold the response" in str(request["messages"][-1].get("content"))
        if hold:
            chunks=[({"role":"assistant","content":"Holding the response"},None),({}, "stop")]
        for i, (delta, finish) in enumerate(chunks):
            data = {"id":"fixture","object":"chat.completion.chunk","model":"scripted","created":1,
                    "choices":[{"index":0,"delta":delta,"finish_reason":finish}]}
            self.wfile.write(("data: "+json.dumps(data)+"\n\n").encode())
            self.wfile.flush()
            if hold and i==0:
                self.server.in_abort.set()
                if not self.server.finish_abort.wait(100 if self.server.rich else 45): return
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
        server.in_abort = threading.Event()
        server.finish_abort = threading.Event()
        server.remote_started = threading.Event()
        server.finish_remote = threading.Event()
        server.tool_read = threading.Event()
        server.finish_tool = threading.Event()
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()

        try:
            yield server
        finally:
            server.finish_second.set()
            server.finish_tool.set()
            server.finish_remote.set()
            server.finish_abort.set()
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
            stage("cold-navigation")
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
            from PIL import Image
            shot=main_project.parent/"rename-window.png"
            send(desktop,"CAPTURE_WINDOW")
            wait_for(lambda: shot.exists() and shot.read_bytes().endswith(b"IEND\xaeB`\x82"),
                     desktop,"Desktop did not draw the updated conversation",log)
            with Image.open(shot) as screen:
                w,h=screen.size
                heading=screen.crop((int(w*.22),int(h*.035),int(w*.89),int(h*.17)))
                png=io.BytesIO()
                heading.save(png,format="PNG")
            heading=subprocess.check_output(["tesseract","stdin","stdout","-l","eng","--psm","11"],
                                            input=png.getvalue(),stderr=subprocess.DEVNULL).decode().lower()
            assert "mobile build review" in " ".join(heading.split()),heading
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
            device_id=devices[0]["id"]
            click("Mobile operator "+device_id)
            state(desktop,log,devices=[dict(devices[0],role="viewer")])
            stage("readonly")
            assert len(server.calls)==4
            click("Mobile operator "+device_id)
            state(desktop,log,devices=[dict(devices[0],role="operator")])
            stage("remote-send")
            assert server.remote_started.wait(15)
            server.finish_remote.set()
            def persisted():
                for file in sessions.rglob("*.jsonl"):
                    if not file.is_file() or file.is_symlink():
                        continue
                    rows=[json.loads(line) for line in file.read_text().splitlines()]
                    if rows[0].get("cwd")!=str(child):
                        continue
                    user=[r["message"]["content"] for r in rows if r.get("message",{}).get("role")=="user"]
                    if not all(sum(text in str(v) for v in user)==1 for text in
                               ["Phone background prompt","Phone steering","Phone follow up"]):
                        continue
                    return rows[-1].get("message",{}).get("role")=="assistant"
            wait_for(persisted,desktop,"Remote prompts did not settle in their background session",log)
            stage("remote-saved")
            stage("remote-abort")
            assert server.in_abort.is_set()
            server.finish_abort.set()
            stage("remote-create")
            click("Mobile revoke "+device_id)
            stage("revoked")
        run(binary,worker,provider_port=server.server_port,watch=exercise)
        print("PASS: encrypted list and timeline subscriptions, live text, interrupted connection replay, "
              "mid-run snapshots, role changes, duplicate sends, background steering and follow-ups, abort with queue restoration, cold-session rewind, two-viewer reset and replay, alternate turns, branch switching, remote session creation and first-turn persistence, saved and metadata-only forks, cold, running and draft renames, desktop title rendering, independent viewer history, workspace withdrawal and revocation")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop",type=Path)
    parser.add_argument("worker",type=Path)
    args = parser.parse_args()
    main(args.desktop.resolve(),args.worker.resolve())
