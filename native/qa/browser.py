"""Exercise the real embedded system webview using only visible desktop controls."""
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import threading
import time

from rpc_turn import fixture_env, seed

ROOT = Path(__file__).resolve().parents[2]
PAYLOAD = b"Pi native browser download verification\n"


class Pages(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.server.seen.append(self.path)
        self.send_response(200)
        if self.path == "/report":
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Disposition", 'attachment; filename="report.txt"')
            body = PAYLOAD
        else:
            title = "Reference A" if self.path == "/a" else "Reference B"
            self.send_header("Content-Type", "text/html; charset=utf-8")
            body = (f"<!doctype html><title>{title}</title><main><h1>{title}</h1>"
                    "<p>needle and Needle and NEEDLE</p></main>").encode()
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def exercise(server, root):
    agent, project, profile = seed(root, server.server_port)
    base = f"http://127.0.0.1:{server.server_port}"
    out = root / "application.log"
    with out.open("w") as log:
        proc = subprocess.Popen(
            [ROOT / "target/release/pi-desktop-qa", "--agent-dir", agent, "--data-dir", profile, "--project", project],
            stdin=subprocess.PIPE, stdout=log, stderr=log, text=True, start_new_session=True,
            env={**fixture_env(agent), "HOME": str(root), "XDG_CONFIG_HOME": str(root / ".config"), "PI_DESKTOP_QA_INPUT": "1"},
        )

        def send(*commands):
            proc.stdin.write("\n".join(commands) + "\n")
            proc.stdin.flush()

        def wait(check, what):
            end = time.monotonic() + 18
            last = None
            while proc.poll() is None and time.monotonic() < end:
                send("BROWSER_STATUS")
                time.sleep(.12)
                rows = [x.removeprefix("PI_BROWSER ") for x in out.read_text(errors="replace").splitlines()
                        if x.startswith("PI_BROWSER ")]
                if rows:
                    last = json.loads(rows[-1])
                    if last and check(last):
                        return last
                else:
                    continue
            traces = [l for l in out.read_text(errors="replace").splitlines() if not l.startswith("PI_BROWSER")]
            raise RuntimeError(f"{what}: {last} / {traces[-25:]}")

        def address(href):
            send("CLICK Address or search", "SELECT_ALL", "TYPE " + href, "ENTER")

        try:
            end = time.monotonic() + 12
            while "PI_TARGET Browser " not in out.read_text(errors="replace"):
                assert proc.poll() is None and time.monotonic()<end, "Main toolbar did not appear"
                send("TARGET Browser")
                time.sleep(.15)
            send("CLICK Browser")
            wait(lambda s: s["tabs"] == 1, "initial browser tab")
            send("CLICK New private tab")
            wait(lambda s: s["tabs"] == 2, "private tab")
            address(base + "/a")
            first = wait(lambda s: s["title"] == "Reference A" and s["loaded"], "real page title")
            assert "/a" in server.seen
            send("CLICK Find on page", "CLICK Find text", "TYPE needle")
            wait(lambda s: s["matches"] == [1, 3], "visible page search")
            send("CLICK Next match")
            wait(lambda s: s["matches"] == [2, 3], "next match")
            send("CLICK Previous match")
            wait(lambda s: s["matches"] == [1, 3], "previous match")
            send("CLICK Zoom in")
            wait(lambda s: s["zoom"] == 1.1, "zoom")
            send("CLICK Bookmark page")
            wait(lambda s: s["bookmarks"] == 1, "bookmark")
            saved = json.loads((profile / "browser-bookmarks.json").read_text())
            assert saved[0]["url"] == base + "/a" and saved[0]["title"] == "Reference A", saved
            address(base + "/b")
            wait(lambda s: s["title"] == "Reference B" and s["back"], "second page")
            send("CLICK Browser back")
            wait(lambda s: s["title"] == "Reference A" and s["forward"], "back")
            send("CLICK Browser forward")
            wait(lambda s: s["title"] == "Reference B" and s["back"], "forward")
            send("CLICK New browser tab")
            wait(lambda s: s["tabs"] == 3 and s["url"] == "about:blank", "new tab")
            send("CLICK Browser tab " + str(first["id"]))
            wait(lambda s: s["title"] == "Reference B" and s["zoom"] == 1.1, "preserved live tab")
            address(base + "/report")
            downloaded = wait(lambda s: any(isinstance(d, dict) and "Ok" in d for d in s["downloads"]),
                              "completed webview download")
            file = Path(next(d["Ok"] for d in downloaded["downloads"] if d and "Ok" in d))
            assert file.parent == root / "Downloads/pi-browser" and file.read_bytes() == PAYLOAD
            print("PASS: embedded webview loaded both loopback pages, found three matches, moved between them, "
                  "zoomed, saved a shared-format bookmark, navigated back/forward, retained the live tab "
                  "and downloaded the expected bytes into the isolated profile")
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
            proc.wait(timeout=8)


def main():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Pages)
    server.seen = []
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-native-browser-") as tmp:
            exercise(server, Path(tmp).resolve())
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main()
