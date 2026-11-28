"""Click the installed Linux desktop's painted Review gutter and verify its outgoing message.

Run inside a dedicated 1440×1000 Xvfb and dbus-run-session with xdotool, Pillow, Xlib
and English Tesseract installed. The fixture window is 1280×800 at the display origin.
"""

import argparse
import csv
from http.server import ThreadingHTTPServer
import io
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import threading
import time

from PIL import ImageChops, ImageGrab
from capture import history
from linux_composer import composer_controls
from linux_installed_upgrade import isolated, request_close
from linux_window_smoke import launched_by, wait
from review_resources import git
from rpc_turn import ScriptedModel, seed

FILE = "with space/quoted.txt"
REPLY = "PI_LINUX_PRODUCTION_GUTTER"


def review_words(image):
    # Restrict OCR to the real toolbar and dock within this fixed production fixture.
    region = (760, 0, 1280, 550)
    panel = image.crop(region)
    png = io.BytesIO()
    panel.resize((panel.width * 2, panel.height * 2)).save(png, format="PNG")
    result = subprocess.run(["tesseract", "stdin", "stdout", "--psm", "11", "tsv"],
                            input=png.getvalue(), capture_output=True, check=True,
                            env=dict(os.environ, OMP_THREAD_LIMIT="1"))
    for row in csv.DictReader(io.StringIO(result.stdout.decode()), delimiter="\t"):
        x, y, width, height = (int(row[k]) / 2 for k in ("left", "top", "width", "height"))
        yield row["text"], (round(region[0] + x + width / 2), round(y + height / 2))


def added_line_gutter(image):
    # The only changed line in this fixture is green. Its line number is preceded by
    # six monospace cells in the inline layout. The gutter '+' occupies the first 18 px.
    region = (770, 180, 1270, 670)
    red, green, blue = image.crop(region).split()
    above_red = ImageChops.subtract(green, red).point(lambda v: 255 if v > 40 else 0)
    above_blue = ImageChops.subtract(green, blue).point(lambda v: 255 if v > 14 else 0)
    mask = ImageChops.multiply(above_red, above_blue)
    bounds = mask.getbbox()
    if bounds:
        top = max(0, bounds[3] - 12)
        line = mask.crop((0, top, mask.width, bounds[3])).getbbox()
        if line and line[2] - line[0] >= 25:
            return region[0] + line[0] - 34, region[1] + top + (line[1] + line[3]) // 2


def run(desktop, output, home, provider):
    agent, project, profile = seed(home, provider.server_port)
    path = project / FILE
    path.parent.mkdir()
    path.write_text("head\nbase\ntail\n")
    git(project, "init", "-q")
    git(project, "add", ".")
    git(project, "commit", "-qm", "Original")
    path.write_text("head\nbase\nMARKEDADDITION\ntail\n")
    session = history(project, agent)
    env = dict(isolated(agent, home), DISPLAY=os.environ["DISPLAY"], XAUTHORITY=os.environ["XAUTHORITY"],
               DBUS_SESSION_BUS_ADDRESS=os.environ["DBUS_SESSION_BUS_ADDRESS"], GDK_BACKEND="x11",
               LIBGL_ALWAYS_SOFTWARE="1")
    env.pop("WAYLAND_DISPLAY", None)

    def xdo(*args):
        return subprocess.check_output(["xdotool", *map(str, args)], env=env, text=True).strip()

    def image():
        return ImageGrab.grab(xdisplay=env["DISPLAY"]).convert("RGB")

    def click_word(text):
        def locate():
            return next((point for word, point in review_words(image()) if word == text or
                         (text == "quoted.txt" and word.endswith("/quoted.txt"))), None)
        point = wait(locate, time.monotonic() + 25, lambda: "Missing Review control " + text)
        xdo("mousemove", *point, "click", 1)

    app = subprocess.Popen([desktop, "--project", project, "--agent-dir", agent, "--data-dir", profile,
                            "--session", session], cwd=project, env=env, start_new_session=True)
    try:
        def window():
            result = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^pi Desktop$"],
                                    capture_output=True, text=True, env=env)
            return next((wid for wid in result.stdout.splitlines()
                         if launched_by(int(xdo("getwindowpid", wid)), app.pid)), None)

        wid = wait(window, time.monotonic() + 60, lambda: "No visible production window")
        xdo("windowfocus", "--sync", wid)
        for label in ("Review", "Git", "quoted.txt"):
            click_word(label)
        gutter = wait(lambda: added_line_gutter(image()), time.monotonic() + 20,
                      lambda: "Did not see the change after expanding the file")
        editor, _ = composer_controls(image().crop((0, 0, 1280, 800)))
        xdo("mousemove", *editor, "click", 1)
        xdo("type", "LEFT RIGHT")
        xdo("key", *["Left"] * len("RIGHT"))
        # Wait until the pointer's hover-only '+' is actually painted. Under QEMU,
        # input sent by xdotool can otherwise outrun the editor's keyboard frame.
        gx, gy = gutter
        hover_rect = (gx - 8, gy - 6, gx + 9, gy + 7)
        unhovered = image().crop(hover_rect)
        xdo("mousemove", *gutter)
        wait(lambda: ImageChops.difference(image().crop(hover_rect), unhovered).getbbox(),
             time.monotonic() + 6, lambda: "Review gutter did not paint its hover control")
        xdo("click", 1)
        # The outgoing request below checks the caret exactly. The separate image
        # captures both painted chip representations before the message leaves.
        time.sleep(0.4)
        image().save(output)
        xdo("key", "Return")
        wait(lambda: REPLY in session.read_text(), time.monotonic() + 75,
             lambda: f"No saved reply after {len(provider.requests)} provider requests")
        messages = provider.requests[0]["messages"]
        content = next(m["content"] for m in reversed(messages) if m["role"] == "user")
        if isinstance(content, list):
            assert all(part["type"] == "text" for part in content)
            content = "".join(part["text"] for part in content)
        assert content == f"LEFT @{FILE}:3 RIGHT", content
        request_close(wid)
        assert app.wait(timeout=15) == 0
        return {"production_user_text": content, "provider_requests": len(provider.requests), "saved_reply": REPLY}
    finally:
        if app.poll() is None:
            os.killpg(app.pid, signal.SIGTERM)
            app.wait(timeout=15)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--desktop", type=Path, default=Path("/usr/bin/pi-desktop"))
    parser.add_argument("--screenshot", required=True, type=Path)
    args = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel) as server:
        server.requests, server.fixture_reply = [], REPLY
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory(prefix="pi-linux-review-") as temp:
                print(json.dumps(run(args.desktop, args.screenshot, Path(temp).resolve(), server)))
        finally:
            server.shutdown()
