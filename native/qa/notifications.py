"""Check a real minimized macOS desktop, the independent notification window and session restore."""
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import threading
import time

from rpc_turn import ScriptedModel, seed, fixture_env
from resources import ROOT, completed_turn, window


class PausedModel(ScriptedModel):
    def do_POST(self):
        self.server.entered.set()
        if not self.server.release.wait(20):
            self.send_error(500)
            return
        super().do_POST()


def popup(pid):
    import Quartz as q
    windows = q.CGWindowListCopyWindowInfo(q.kCGWindowListOptionOnScreenOnly | q.kCGWindowListExcludeDesktopElements, 0)
    return any(w.get(q.kCGWindowOwnerPID) == pid and w.get(q.kCGWindowLayer, 0) >= 0
               and 300 <= w[q.kCGWindowBounds]["Width"] <= 440 and 95 <= w[q.kCGWindowBounds]["Height"] <= 460
               for w in windows)


def wait(predicate, description, proc, log):
    end = time.monotonic() + 18
    while time.monotonic() < end and proc.poll() is None:
        if predicate():
            return
        time.sleep(.05)
    raise RuntimeError(description + ": " + log.read_text(errors="replace")[-1600:])


def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1",0),PausedModel)
    server.requests = []
    server.entered, server.release = threading.Event(), threading.Event()
    threading.Thread(target=server.serve_forever,daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-notice-") as directory:
            root = Path(directory).resolve()
            agent,project,profile = seed(root,server.server_port)
            config = profile/"pi-desktop.json"
            config.write_text(json.dumps({**json.loads(config.read_text()),"alertSoundEnabled":False,
                                         "completionNotificationDelivery":"custom","completionNotificationTimeoutSeconds":30}))
            env = {**fixture_env(agent),"HOME":str(root),"PI_DESKTOP_QA_INPUT":"1"}
            log = root/"window.log"
            with log.open("wb") as f:
                proc = subprocess.Popen([ROOT/"target/release/pi-desktop-qa","--project",project,"--data-dir",profile,
                                         "--agent-dir",agent],cwd=project,env=env,stdin=subprocess.PIPE,stdout=f,stderr=f,start_new_session=True)
                try:
                    def command(s):
                        proc.stdin.write((s+"\n").encode())
                        proc.stdin.flush()
                    wait(lambda:window(proc.pid),"Initial window absent",proc,log)
                    command("Read evidence.txt and report its contents.")
                    wait(server.entered.is_set,"Desktop did not send a model request",proc,log)
                    command("MINIMIZE")
                    wait(lambda:not window(proc.pid),"Root window did not minimize",proc,log)
                    server.release.set()
                    wait(lambda:completed_turn(agent),"No completed model/tool turn",proc,log)
                    wait(lambda:popup(proc.pid) and not window(proc.pid),"No separate popup while minimized",proc,log)
                    command("OPEN_NOTICE")
                    wait(lambda:window(proc.pid) and not popup(proc.pid) and b"PI_QA_NOTICE_OPENED_READ" in log.read_bytes(),
                         "Popup button did not restore the session and mark its notification read",proc,log)
                    assert len(server.requests)==2
                    print("PASS: real minimized window, independent completion card, open button, restored conversation and read inbox row")
                finally:
                    server.release.set()
                    if proc.poll() is None:
                        os.killpg(proc.pid,signal.SIGTERM)
                        proc.wait(timeout=6)
    finally:
        server.shutdown()
        server.server_close()

if __name__=="__main__":
    main()
