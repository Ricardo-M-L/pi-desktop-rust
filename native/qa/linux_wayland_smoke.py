"""Exercise a production window, tool-backed chat and WebKit on a private Wayland compositor."""
import argparse
from contextlib import ExitStack
import http.server
import json
import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile
import threading
import time
from urllib.parse import parse_qs, urlsplit

from PIL import Image, ImageGrab
from linux_webkit_smoke import Page
from linux_window_smoke import wait
from linux_composer import composer_controls
from rpc_turn import MARKER, ScriptedModel, fixture_env, seed


def stop(process):
    if process.poll() is None:
        os.killpg(process.pid, signal.SIGTERM)
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            os.killpg(process.pid, signal.SIGKILL)
            process.wait()


def serve(stack, handler):
    server = stack.enter_context(http.server.ThreadingHTTPServer(("127.0.0.1", 0), handler))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    stack.callback(server.shutdown)
    return server


def sample_idle(pid, seconds):
    """Sample client processes in the application's own process group on the guest kernel."""
    def snapshot():
        processes = {}
        for status in Path("/proc").glob("[0-9]*/stat"):
            try:
                tail = status.read_text().rsplit(") ", 1)[1].split()
                if int(tail[2]) == pid:  # pgrp
                    identity = (int(status.parent.name), int(tail[19]))
                    processes[identity] = (int(tail[11]) + int(tail[12]), int(tail[21]))
            except (FileNotFoundError, ProcessLookupError, PermissionError):
                pass
        return processes
    time.sleep(1)
    before = snapshot()
    start = time.monotonic()
    time.sleep(seconds)
    after = snapshot()
    duration = time.monotonic() - start
    total = sum(after[k][0] - before.get(k, (0, 0))[0] for k in after)
    own = sum(after[k][0] - before.get(k, (0, 0))[0] for k in after if k[0] == pid)
    hz = os.sysconf("SC_CLK_TCK")
    pagesize = os.sysconf("SC_PAGE_SIZE")
    return {"group_rss_bytes_at_start": pagesize * sum(rss for _, rss in before.values()),
            "group_rss_bytes_at_end": pagesize * sum(rss for _, rss in after.values()),
            "seconds": duration, "clock_ticks_per_second": hz, "process_group_ticks": total,
            "launcher_ticks": own, "percent_of_a_guest_core": total * 100 / (hz * duration),
            "processes_at_start": len(before), "processes_at_end": len(after)}


def exercise(desktop, result_dir, shell, idle_seconds, fixed_viewport):
    result_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-wayland-") as tmp, ExitStack() as stack:
        home = Path(tmp)
        model, page = serve(stack, ScriptedModel), serve(stack, Page)
        model.requests = []
        page.paths, page.rendered = [], threading.Event()
        agent, project, profile = seed(home, model.server_port)
        if fixed_viewport:
            saved = profile / "native-browser/viewport.json"
            saved.parent.mkdir()
            saved.write_text(json.dumps({"kind":"fixed","width":1280,"height":800}))
        runtime = home / "runtime"
        runtime.mkdir(mode=0o700)
        # Xvfb supplies the virtual monitor and input seat for Weston alone.
        # No X11 display, Xauthority cookie or Xwayland server is available to the clients.
        compositor_log = result_dir / "weston.log"
        compositor = subprocess.Popen(["weston", "--backend=x11", "--renderer=pixman", "--shell=" + shell,
                        "--socket=pi-wayland", "--width=1440", "--height=1000",
                        "--idle-time=0", "--no-config", "--log=" + str(compositor_log)],
                        env={**os.environ, "XDG_RUNTIME_DIR": str(runtime)}, start_new_session=True)
        stack.callback(stop, compositor)

        def ready():
            if compositor.poll() is not None:
                raise RuntimeError(compositor_log.read_text(errors="replace")[-2000:])
            return (runtime / "pi-wayland").is_socket()

        wait(ready, time.monotonic() + 45, lambda: "Weston never opened its private socket")
        capture = result_dir / "desktop.png"
        debug = result_dir / "wayland-client.log"
        env = {**fixture_env(agent), "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config"),
               "DBUS_SESSION_BUS_ADDRESS": os.environ["DBUS_SESSION_BUS_ADDRESS"], "XDG_RUNTIME_DIR": str(runtime),
               "WAYLAND_DISPLAY": "pi-wayland", "WAYLAND_DEBUG": "client", "GDK_BACKEND": "wayland",
               "LIBGL_ALWAYS_SOFTWARE": "1", "PI_DESKTOP_SCREENSHOT": str(capture)}
        if idle_seconds:
            env.pop("WAYLAND_DEBUG", None)
        idle = {}
        env.pop("DISPLAY", None)
        env.pop("XAUTHORITY", None)
        capture.unlink(missing_ok=True)
        trace = stack.enter_context(debug.open("w"))
        app = subprocess.Popen([desktop, "--project", project, "--data-dir", profile, "--agent-dir", agent],
                               cwd=project, env=env, stdout=trace, stderr=trace, start_new_session=True)
        stack.callback(stop, app)

        def fail():
            return f"exit={app.poll()}; model requests={len(model.requests)}; page={page.paths}; " + debug.read_text(errors="replace")[-1200:]

        def screen_ready():
            if app.poll() is not None:
                raise RuntimeError(fail())
            if capture.is_file():
                try:
                    with Image.open(capture) as im:
                        im.load()
                        return im.size
                except OSError:
                    return None

        width, height = wait(screen_ready, time.monotonic() + 75, fail)
        def window_origin():
            monitor = ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            with Image.open(capture) as captured:
                gui = captured.convert("RGB")
            # Anchor on the actual menu glyph rather than assuming a decoration or titlebar height.
            for y in (20, 21, 22, 23, 24, 25):
                pattern = gui.crop((11, y, 39, y + 1)).tobytes()
                if len(set(pattern)) < 3:
                    continue
                grid = monitor.tobytes()
                offset = 0
                while (start := grid.find(pattern, offset)) != -1:
                    offset = start + 1
                    if start % 3:
                        continue
                    x, row = (start // 3) % monitor.width - 11, (start // 3) // monitor.width - y
                    if x < 0 or row < 0 or x + 269 >= monitor.width or row + 206 >= monitor.height:
                        continue
                    sample = [(19,18),(21,21),(20,25),(47,60),(80,48),(96,80),(269,206)]
                    if all(monitor.getpixel((x + px,row + py)) == gui.getpixel((px,py)) for px, py in sample):
                        return x, row
            return None

        left, top = wait(window_origin, time.monotonic() + 20, fail)
        if idle_seconds:
            idle["main"] = sample_idle(app.pid, idle_seconds)
        tree = subprocess.check_output(["xwininfo", "-root", "-tree"], text=True)
        surface = re.search(r'^\s*(0x[0-9a-fA-F]+) .+\("weston[^"]*" "Weston Compositor"\)', tree, re.MULTILINE)
        if not surface:
            raise RuntimeError(f"Weston output window missing from private monitor: {tree}")
        output = surface.group(1)

        def xdo(*args):
            subprocess.run(["xdotool", *map(str, args)], check=True)

        xdo("windowfocus", "--sync", output)
        with Image.open(capture) as image:
            (x, y), _ = composer_controls(image)
        xdo("mousemove", "--window", output, left + x, top + y, "click", 1)
        xdo("type", "--clearmodifiers", "Read the evidence file")
        xdo("key", "--clearmodifiers", "Return")

        def answer():
            return next((p for p in (agent / "sessions").rglob("*.jsonl") if 'Read ' + MARKER in p.read_text()), None)

        wait(answer, time.monotonic() + 60, fail)
        assert len(model.requests) == 2
        tool_replies = [m for m in model.requests[1]["messages"] if m.get("role") == "tool"]
        assert any(MARKER in str(m["content"]) for m in tool_replies)
        xdo("mousemove", "--window", output, left + 24, top + 177, "click", 1)
        url = f"http://127.0.0.1:{page.server_port}/page"
        for _ in range(3):
            xdo("key", "--clearmodifiers", "ctrl+l")
            time.sleep(.3)
            xdo("key", "--clearmodifiers", "ctrl+a")
            xdo("type", "--clearmodifiers", "--delay", "2", url)
            xdo("key", "--clearmodifiers", "Return")
            if page.rendered.wait(12):
                break
        if not page.rendered.is_set():
            ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).save(result_dir / "failed-browser.png")
            raise AssertionError(fail())
        target_rgb = (40, 123, 96)
        def browser_pixels():
            display = ImageGrab.grab(xdisplay=os.environ["DISPLAY"]).convert("RGB")
            color_count = sum(count for count, color in display.resize((120, 80)).getcolors(9600) if color == target_rgb)
            if color_count > 600:
                display.save(result_dir / "browser.png")
                return color_count
        painted = wait(browser_pixels, time.monotonic() + 30, fail)
        def viewport():
            for path in reversed(page.paths):
                if path.startswith("/viewport?"):
                    values = {k:float(v[0]) for k,v in parse_qs(urlsplit(path).query).items()}
                    if not fixed_viewport or (abs(values["w"]-1280) <= 2 and abs(values["h"]-800) <= 2):
                        return values
            return None
        dimensions = wait(viewport, time.monotonic() + 12, fail)
        events = debug.read_text(errors="replace")
        titles = re.findall(r'xdg_toplevel[@#]\d+\.set_title\("([^"]*)"\)', events)
        if idle_seconds:
            idle["browser"] = sample_idle(app.pid, idle_seconds)
        else:
            assert {"pi Desktop", "pi Browser"}.issubset(titles), titles
        return {"main_window_size": [width,height], "main_window_origin": [left,top], "display": "Wayland only", "xdg_toplevel_titles": sorted(set(titles)) if not idle_seconds else None, "idle": idle,
                "provider_requests":len(model.requests), "tool_read":MARKER, "persisted_reply":"Read "+MARKER,
                "browser_requests": page.paths, "css_viewport":dimensions, "browser_background_pixels_in_120x80_sample": painted}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop", type=Path)
    parser.add_argument("result_dir", type=Path)
    parser.add_argument("--fixed-viewport", action="store_true", help="Restore 1280x800 and verify it inside the GTK web page")
    parser.add_argument("--idle-seconds", type=int, default=0, help="Sample idle guest process-group CPU with Wayland tracing disabled")
    parser.add_argument("--shell", choices=("desktop", "kiosk"), default="desktop")
    parser.add_argument("--in-xvfb", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.idle_seconds < 0:
        parser.error("--idle-seconds must be nonnegative")
    if not args.in_xvfb:
        subprocess.run(["xvfb-run", "-a", "-s", "-screen 0 1440x1000x24 -nolisten tcp", "dbus-run-session", "--",
                        sys.executable, __file__, *sys.argv[1:], "--in-xvfb"], check=True)
    else:
        out = args.result_dir.resolve()
        result = exercise(args.desktop.resolve(), out, args.shell, args.idle_seconds, args.fixed_viewport)
        (out / "wayland.json").write_text(json.dumps(result, indent=2) + "\n")
        print(json.dumps(result))
