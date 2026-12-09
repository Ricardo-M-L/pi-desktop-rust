"""Drive Ctrl+K and live system appearance changes in one production Linux X11 window."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time

from PIL import ImageChops, ImageGrab, ImageStat
from rpc_turn import fixture_env, seed


def run(desktop, output):
    output.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-linux-appearance-") as tmp:
        home = Path(tmp)
        agent, project, profile = seed(home, 1)
        prefs = profile / "pi-desktop.json"
        prefs.write_text(json.dumps(dict(json.loads(prefs.read_text()), language="zh", theme="system")))
        env = dict(fixture_env(agent), HOME=tmp, XDG_CONFIG_HOME=str(home / "config"),
                   XAUTHORITY=os.environ["XAUTHORITY"], DBUS_SESSION_BUS_ADDRESS=os.environ["DBUS_SESSION_BUS_ADDRESS"],
                   GDK_BACKEND="x11", LIBGL_ALWAYS_SOFTWARE="1", GSETTINGS_BACKEND="keyfile")
        env.pop("WAYLAND_DISPLAY", None)
        env.pop("WAYLAND_SOCKET", None)

        def xdo(*args):
            return subprocess.check_output(["xdotool", *args], env=env, text=True).strip()

        def appearance(value):
            subprocess.run(["gsettings", "set", "org.gnome.desktop.interface", "color-scheme", value],
                           env=env, check=True)

        appearance("prefer-light")
        log = home / "desktop.log"
        with log.open("w") as sink:
            app = subprocess.Popen([desktop, "--project", project, "--agent-dir", agent, "--data-dir", profile],
                                   cwd=project, env=env, stdout=sink, stderr=sink)
            try:
                def wait(read, label):
                    deadline = time.monotonic() + 35
                    while time.monotonic() < deadline and app.poll() is None:
                        value = read()
                        if value is not None:
                            return value
                        time.sleep(.12)
                    raise RuntimeError(f"{label}, exit={app.poll()}\n{log.read_text(errors='replace')[-1200:]}")

                def visible_window():
                    search = subprocess.run(["xdotool", "search", "--onlyvisible", "--pid", str(app.pid)],
                                            env=env, text=True, capture_output=True)
                    for found in search.stdout.splitlines():
                        if "pi desktop" in xdo("getwindowname", found).lower():
                            return found

                window = wait(visible_window, "No desktop window")
                xdo("windowfocus", "--sync", window)
                def geometry():
                    values = dict(r.split("=", 1) for r in xdo("getwindowgeometry", "--shell", window).splitlines())
                    return tuple(int(values[k]) for k in ("X", "Y", "WIDTH", "HEIGHT"))

                x, y, w, h = geometry()
                assert w >= 640 and h >= 400

                def capture(check, label):
                    previous = last = None
                    def read():
                        nonlocal previous, last
                        image = ImageGrab.grab(xdisplay=env["DISPLAY"]).crop((x, y, x+w, y+h)).convert("RGB")
                        last = image
                        if not check(image):
                            previous = None
                            return None
                        stable = previous is not None and difference(image, previous) < 0.7
                        previous = image
                        return image if stable else None
                    try:
                        return wait(read, label)
                    except RuntimeError:
                        if last is not None:
                            last.save(output / "last-window.png")
                        raise

                def lightness(image):
                    return ImageStat.Stat(image.convert("L")).mean[0]

                def difference(left, right):
                    return lightness(ImageChops.difference(left, right))

                light = capture(lambda im: lightness(im) > 175 and ImageStat.Stat(im.convert("L")).stddev[0] > 8,
                                "Initial light workspace")
                xdo("key", "--clearmodifiers", "ctrl+k")
                palette = capture(lambda im: difference(im, light) > 6, "Ctrl+K opens the palette")
                palette.save(output / "commands-zh-light.png")
                appearance("prefer-dark")
                dark = capture(lambda im: lightness(im) + 45 < lightness(palette),
                               "The open palette follows the system to dark")
                dark.save(output / "commands-zh-dark.png")
                xdo("key", "--clearmodifiers", "Escape")
                workspace = capture(lambda im: difference(im, dark) > 3 and lightness(im) < 115,
                                    "Escape returns to the dark workspace")
                appearance("prefer-light")
                restored = capture(lambda im: difference(im, light) < 5 and lightness(im) > 175,
                                   "Same window returns to the initial light workspace")
                original = (w, h)
                xdo("windowsize", "--sync", window, "1000", "660")
                x, y, w, h = geometry()
                assert (w, h) == (1000, 660) and (w, h) != original
                narrow = capture(lambda im: lightness(im) > 175 and ImageStat.Stat(im.convert("L")).stddev[0] > 8,
                                 "Resized light workspace")
                xdo("key", "--clearmodifiers", "ctrl+k")
                narrow_palette = capture(lambda im: difference(im, narrow) > 6, "Resized command palette")
                xdo("type", "--clearmodifiers", "--delay", "8", "zzz-no-such-command")
                capture(lambda im: difference(im, narrow_palette) > 3 and difference(im, narrow) > 6,
                        "New query visibly changes the palette rows")
                xdo("key", "--clearmodifiers", "ctrl+a", "BackSpace")
                capture(lambda im: difference(im, narrow_palette) < 1, "Clearing search restores the rows")
                xdo("windowsize", "--sync", window, *map(str, original))
                x, y, w, h = geometry()
                assert (w, h) == original
                capture(lambda im: difference(im, palette) < 1, "Expanded palette restores its original rendering")
                assert app.poll() is None and xdo("getwindowpid", window) == str(app.pid)
                assert json.loads(prefs.read_text())["theme"] == "system"
                return {"display": "Xvfb X11", "systemSettings": "GSettings keyfile",
                        "locale": "zh", "window": [w, h], "sameWindow": True,
                        "commands": ["Ctrl+K", "system dark", "Escape", "system light"],
                        "resizeAndSearch": {"narrowWindow": [1000, 660], "filteredRowsChanged": True,
                                            "clearedRowsRestored": True, "expandedPaletteRestored": True},
                        "meanLuminance": {k: round(lightness(v), 2) for k, v in (
                            ("lightWorkspace", light), ("lightPalette", palette), ("darkPalette", dark),
                            ("darkWorkspace", workspace), ("restoredWorkspace", restored))}}
            finally:
                app.terminate()
                try:
                    app.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--in-xvfb", action="store_true", help=argparse.SUPPRESS)
    args = parser.parse_args()
    if not args.in_xvfb:
        raise SystemExit(subprocess.run(["xvfb-run", "-a", "-s", "-screen 0 1440x1000x24 -nolisten tcp",
                                        "dbus-run-session", "--", sys.executable, __file__,
                                        *sys.argv[1:], "--in-xvfb"]).returncode)
    result = run(args.desktop.resolve(), args.output.resolve())
    (args.output / "window.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))
