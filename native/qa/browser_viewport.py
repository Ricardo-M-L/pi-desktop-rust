"""Verify CSS viewport size in a real system webview through the desktop controls."""
import argparse
import contextlib
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import threading
import time
from urllib.parse import parse_qs, urlparse

from rpc_turn import seed, fixture_env


class Site(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        url = urlparse(self.path)
        if url.path == "/size":
            values = parse_qs(url.query)
            self.server.latest[values["page"][0]] = {k: float(values[k][0]) for k in ("width", "height", "dpr")}
            self.send_response(204)
            self.end_headers()
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.end_headers()
        self.wfile.write(b"""<!doctype html><title>Viewport fixture</title><body>Responsive page<script>
let sent;
function measure() {
  const dims = [innerWidth,innerHeight,devicePixelRatio].join(',');
  if (dims === sent) return;
  sent = dims;
  fetch('/size?' + new URLSearchParams({page:location.pathname,width:innerWidth,height:innerHeight,dpr:devicePixelRatio})).catch(()=>{sent=null});
}
addEventListener('resize',measure); setInterval(measure,200); measure();
</script>""")

    def log_message(self, *args):
        pass


@contextlib.contextmanager
def application(binary, root, agent, project, profile):
    env = fixture_env(agent)
    env.update(HOME=str(root), XDG_CONFIG_HOME=str(root / ".config"), PI_DESKTOP_QA_INPUT="1")
    out = root / "window.log"
    with out.open("w") as log:
        proc = subprocess.Popen([binary, "--agent-dir", agent, "--data-dir", profile, "--project", project],
                                stdin=subprocess.PIPE, stdout=log, stderr=log, text=True, env=env, start_new_session=True)
        def send(*commands):
            proc.stdin.write("\n".join(commands) + "\n")
            proc.stdin.flush()
        def ready(check, what):
            end = time.monotonic() + 15
            while proc.poll() is None and time.monotonic() < end:
                result = check()
                if result: return result
                time.sleep(.09)
            raise AssertionError(f"{what} timed out. " + out.read_text(errors="replace")[-500:])
        def click(label):
            def target():
                send("TARGET " + label)
                return f"PI_TARGET {label} " in out.read_text(errors="replace")
            ready(target, label)
            send("CLICK " + label)
        try:
            def initial():
                send("TARGET Browser","BROWSER_STATUS")
                lines=out.read_text(errors="replace").splitlines()
                status=[line.removeprefix("PI_BROWSER ") for line in lines if line.startswith("PI_BROWSER ")]
                return (status[-1],) if status and any(line.startswith("PI_TARGET Browser ") for line in lines) else None
            state, = ready(initial,"Initial dock state")
            if json.loads(state) is None:
                click("Browser")
            yield click, send, ready
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
            proc.wait(timeout=10)


def run(binary):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    server.latest = {}
    threading.Thread(target=server.serve_forever, daemon=True).start()
    records = {}
    try:
        with tempfile.TemporaryDirectory(prefix="pi-viewport-qa-") as t:
            root = Path(t)
            agent, project, profile = seed(root, server.server_port)
            base = f"http://127.0.0.1:{server.server_port}"
            for run_id in range(2):
                page = f"/page{run_id}"
                with application(binary, root, agent, project, profile) as (click, send, wait):
                    click("Address or search")
                    send("SELECT_ALL", "TYPE " + base + page, "ENTER")
                    def size(label, match):
                        def sample():
                            send("BROWSER_STATUS")
                            state = server.latest.get(page)
                            return dict(state) if state and match(state) else None
                        try:
                            records[label] = wait(sample, label)
                        except AssertionError as error:
                            raise AssertionError(f"{error}; DOM {server.latest}; passed {records}") from None
                    def exact(w, h):
                        # The native window rounds its page rectangle down to integer logical pixels.
                        return lambda v: abs(v["width"]-w) <= 4 and abs(v["height"]-h) <= 4
                    if run_id == 0:
                        size("fit", lambda v: 10 < v["width"] < 1250 and v["height"] > 100)
                        click("Browser viewport")
                        click("Fixed viewport")
                        size("fixed", exact(1280,800))
                        click("Browser viewport")
                        size("resized",lambda v: exact(1280,800)(v) and v["dpr"] > records["fixed"]["dpr"] + .005)
                        click("Browser viewport")
                        size("controlsRestored",lambda v: exact(1280,800)(v) and abs(v["dpr"]-records["fixed"]["dpr"]) < .005)
                        click("Width")
                        send("SELECT_ALL","TYPE 600","ENTER")
                        size("widthEdited", exact(600,800))
                        click("Height")
                        send("SELECT_ALL","TYPE 450","ENTER")
                        size("custom", exact(600,450))
                        click("Zoom in")
                        size("zoomed", exact(600/1.1,450/1.1))
                        click("New browser tab")
                        click("Address or search")
                        page="/second-tab"
                        send("SELECT_ALL","TYPE "+base+page,"ENTER")
                        size("secondTab",exact(600,450))
                        click("Browser tab 1")
                        page=f"/page{run_id}"
                        click("Reset page zoom")
                        size("firstTabReset",exact(600,450))
                        saved = json.loads((profile/"native-browser/viewport.json").read_text())
                        assert saved == {"kind":"fixed","width":600,"height":450}
                    else:
                        size("reopened", exact(600,450))
                        click("Browser viewport")
                        click("Fit panel")
                        size("restored", lambda v: v["width"] == records["fit"]["width"] and abs(v["height"]-450)>10)
                        assert json.loads((profile/"native-browser/viewport.json").read_text()) == {"kind":"fit"}
        return records
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    print(json.dumps(run(parser.parse_args().binary.resolve()), indent=2))
