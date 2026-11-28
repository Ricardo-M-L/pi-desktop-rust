"""Smoke-test the installed desktop and its sibling worker in a private Xvfb session.

Requires xvfb, xauth, xdotool, xclip, dbus-run-session, Mesa software GL, and Pillow.
Run on Linux after installing the generated .deb, with no arguments.
"""
import argparse
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tempfile
import threading
import time

from PIL import Image
from paste_resources import CAPTION, REPLY, ImageProvider, png_fixture
from rpc_turn import check, fixture_env, seed


def wait(check_result, deadline, detail):
    while time.monotonic() < deadline:
        result = check_result()
        if result:
            return result
        time.sleep(.08)
    raise RuntimeError(detail())


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--desktop", type=Path, default=Path("/usr/bin/pi-desktop"))
    parser.add_argument("--output", type=Path)
    parser.add_argument("--screenshot", type=Path, help="Keep the initial production window captured in the private Xvfb display")
    parser.add_argument("--in-xvfb", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if platform.system() != "Linux":
        parser.error("The production-window smoke requires Linux")
    if not args.in_xvfb:
        # xvfb-run creates a fresh Xauthority cookie and a private display. The host clipboard is never involved.
        return subprocess.run(["xvfb-run", "-a", "-s", "-screen 0 1440x1000x24 -nolisten tcp",
                               "dbus-run-session", "--", sys.executable, __file__, *sys.argv[1:], "--in-xvfb"],
                              check=True).returncode
    desktop = args.desktop
    worker = desktop.resolve().with_name("pi-runtime")
    version = subprocess.check_output([desktop, "--version"], text=True).strip()
    check(worker)
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), ImageProvider)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-linux-window-") as directory:
            home = Path(directory)
            agent, project, profile = seed(home, server.server_port)
            model_file = agent / "models.json"
            models = json.loads(model_file.read_text())
            models["providers"]["mock"]["models"][0]["input"] = ["text", "image"]
            model_file.write_text(json.dumps(models))
            png = png_fixture()
            source = home / "clipboard.png"
            source.write_bytes(png)
            server.requests, server.stage = [], profile / "clipboard-images"
            screenshot, log = home / "desktop.png", home / "app.log"
            env = {**fixture_env(agent), "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config"),
                   "DISPLAY": os.environ["DISPLAY"], "XAUTHORITY": os.environ["XAUTHORITY"],
                   "DBUS_SESSION_BUS_ADDRESS": os.environ["DBUS_SESSION_BUS_ADDRESS"],
                   "GDK_BACKEND": "x11", "LIBGL_ALWAYS_SOFTWARE": "1", "PI_DESKTOP_SCREENSHOT": str(screenshot)}
            # A nested Xvfb test on a Wayland workstation must only see its private X11 selection.
            env.pop("WAYLAND_DISPLAY", None)
            def xdo(*args):
                return subprocess.check_output(["xdotool", *map(str, args)], env=env, text=True).strip()
            with log.open("w") as sink, source.open("rb") as clipboard_source:
                proc = subprocess.Popen([desktop, "--project", project, "--data-dir", profile, "--agent-dir", agent],
                                        env=env, cwd=project, stdout=sink, stderr=sink)
                clipboard = None
                try:
                    def fail():
                        return f"exit={proc.poll()}; provider={server.requests}; {log.read_text(errors='replace')[-1400:]}"
                    def window_id():
                        if proc.poll() is not None:
                            raise RuntimeError(fail())
                        result = subprocess.run(["xdotool", "search", "--onlyvisible", "--pid", str(proc.pid),
                                                 "--name", "^pi Desktop$"], env=env, capture_output=True, text=True)
                        return result.stdout.splitlines()[0] if result.returncode == 0 and result.stdout.strip() else None
                    window = wait(window_id, time.monotonic() + 35, fail)
                    wait(lambda: screenshot.is_file() and screenshot.stat().st_size > 0, time.monotonic() + 20, fail)
                    with Image.open(screenshot) as image:
                        image.load()
                        width, height = image.size
                        assert width >= 640 and height >= 400 and len(set(image.resize((80, 50)).getdata())) > 8
                    xdo("windowfocus", "--sync", window)
                    xdo("mousemove", "--window", window, width // 2, height - 110, "click", "1")
                    clipboard = subprocess.Popen(["xclip", "-selection", "clipboard", "-target", "image/png",
                                                  "-quiet", "-in"], env=env, stdin=clipboard_source, stdout=sink, stderr=sink)
                    def offered():
                        result = subprocess.run(["xclip", "-selection", "clipboard", "-out", "-target", "TARGETS"],
                                                env=env, capture_output=True)
                        return result.stdout if b"image/png" in result.stdout else None
                    targets = wait(offered, time.monotonic() + 5, fail)
                    assert b"UTF8_STRING" not in targets and b"text/plain" not in targets
                    xdo("key", "--clearmodifiers", "ctrl+v")
                    def image_ready():
                        for path in server.stage.glob("*.png"):
                            try:
                                with Image.open(path) as staged:
                                    staged.load()
                                    return path
                            except OSError:
                                pass
                    staged = wait(image_ready, time.monotonic() + 10, fail)
                    with Image.open(source) as original, Image.open(staged) as pasted:
                        assert pasted.size == original.size and pasted.convert("RGBA").tobytes() == original.convert("RGBA").tobytes()
                    server.png = staged.read_bytes()
                    xdo("type", "--clearmodifiers", "--delay", "2", CAPTION)
                    xdo("key", "--clearmodifiers", "Return")
                    def persisted():
                        for file in (agent / "sessions").rglob("*.jsonl"):
                            for line in file.read_bytes().splitlines():
                                if REPLY.encode() not in line:
                                    continue
                                m = json.loads(line).get("message", {})
                                if m.get("role") == "assistant" and any(p.get("text") == REPLY for p in m.get("content", [])):
                                    return True
                    wait(persisted, time.monotonic() + 35, fail)
                    assert [item["images"] for item in server.requests] == [0, 1], server.requests
                    digest = hashlib.sha256(server.png).hexdigest()
                    assert server.requests[1]["received_sha256"] == [digest], server.requests
                    result = {"version": version, "platform": platform.platform(), "desktop": str(desktop.resolve()),
                              "worker": str(worker), "xvfb_window": [width, height], "rpc_file_tool": True,
                              "x11_clipboard_target": "image/png", "source_png_sha256": hashlib.sha256(png).hexdigest(),
                              "staged_png_sha256": digest, "staged_pixels_equal": True, "model_png_equal_to_staged": True,
                              "provider_image_counts": [0, 1], "persisted_assistant_reply": REPLY}
                    if args.screenshot:
                        shutil.copyfile(screenshot, args.screenshot)
                    if args.output:
                        args.output.write_text(json.dumps(result, indent=2) + "\n")
                    print(json.dumps(result, indent=2))
                finally:
                    for child in (clipboard, proc):
                        if child and child.poll() is None:
                            child.terminate()
                            try:
                                child.wait(timeout=5)
                            except subprocess.TimeoutExpired:
                                child.kill()
                                child.wait()
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main()
