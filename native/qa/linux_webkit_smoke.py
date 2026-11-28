"""Open a loopback page in the production desktop browser and verify its JavaScript runs."""
import argparse
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import threading
import time

from linux_window_smoke import launched_by, wait
from rpc_turn import fixture_env, seed

PAGE = b"""<!doctype html><title>Pi WebKit fixture</title>
<style>html,body { margin:0; height:100%; background:#287b60 }</style><main>Local AppImage WebKit</main>
<script>
function reportViewport() { fetch("/viewport?" + new URLSearchParams({w:innerWidth,h:innerHeight,dpr:devicePixelRatio})); }
addEventListener("DOMContentLoaded", () => { reportViewport(); fetch("/desktop-rendered"); });
addEventListener("resize", reportViewport);
</script>"""


class Page(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.server.paths.append(self.path)
        content = PAGE if self.path == "/page" else b"ok"
        self.send_response(200)
        self.send_header("Content-Type", "text/html" if self.path == "/page" else "text/plain")
        self.send_header("Content-Length", str(len(content)))
        self.end_headers()
        self.wfile.write(content)
        if self.path == "/desktop-rendered":
            self.server.rendered.set()


def check(desktop):
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page) as server, tempfile.TemporaryDirectory() as temp:
        server.paths, server.rendered = [], threading.Event()
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            home = Path(temp)
            agent, project, profile = seed(home, server.server_port)
            capture = home / "initial.png"
            env = {**fixture_env(agent), "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config"),
                   "XAUTHORITY": os.environ["XAUTHORITY"], "DBUS_SESSION_BUS_ADDRESS": os.environ["DBUS_SESSION_BUS_ADDRESS"],
                   "GDK_BACKEND": "x11", "LIBGL_ALWAYS_SOFTWARE": "1", "PI_DESKTOP_SCREENSHOT": str(capture)}
            env.pop("WAYLAND_DISPLAY", None)
            proc = subprocess.Popen([desktop, "--project", project, "--agent-dir", agent, "--data-dir", profile],
                                    env=env, cwd=project, start_new_session=True)

            def xdo(*args):
                return subprocess.check_output(["xdotool", *map(str, args)], env=env, text=True).strip()

            def initial_window():
                if proc.poll() is not None:
                    raise RuntimeError(f"Desktop exited before rendering with status {proc.returncode}")
                if not capture.exists() or capture.stat().st_size < 4096:
                    return None
                result = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^pi Desktop$"],
                                        env=env, text=True, capture_output=True)
                return next((wid for wid in result.stdout.splitlines()
                             if launched_by(int(xdo("getwindowpid", wid)), proc.pid)), None)

            try:
                window = wait(initial_window, time.monotonic() + 65, lambda: "No visible production window")
                xdo("windowfocus", "--sync", window)
                # The fresh 1280x800 fixture opens the browser through the left toolbar.
                xdo("mousemove", "--window", window, 24, 177, "click", 1)
                url = f"http://127.0.0.1:{server.server_port}/page"
                for _ in range(3):
                    xdo("windowfocus", "--sync", window)
                    xdo("key", "--clearmodifiers", "ctrl+l")
                    time.sleep(.3)
                    xdo("key", "--clearmodifiers", "ctrl+a")
                    xdo("type", "--clearmodifiers", "--delay", "2", url)
                    xdo("key", "--clearmodifiers", "Return")
                    if server.rendered.wait(10):
                        break
                assert "/page" in server.paths and server.rendered.is_set(), server.paths
                return {"requests": server.paths, "dom_content_loaded": True}
            finally:
                if proc.poll() is None:
                    os.killpg(proc.pid, signal.SIGTERM)
                    try:
                        proc.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        os.killpg(proc.pid, signal.SIGKILL)
                        proc.wait()
        finally:
            server.shutdown()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--in-xvfb", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if not args.in_xvfb:
        subprocess.run(["xvfb-run", "-a", "-s", "-screen 0 1440x1000x24 -nolisten tcp", "dbus-run-session", "--",
                        sys.executable, __file__, *sys.argv[1:], "--in-xvfb"], check=True)
    else:
        result = json.dumps(check(args.desktop.resolve()), indent=2) + "\n"
        if args.output:
            args.output.write_text(result)
        print(result, end="")
