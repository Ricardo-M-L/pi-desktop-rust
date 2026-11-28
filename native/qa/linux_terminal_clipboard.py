"""Exercise real X11 keyboard and clipboard events against a native terminal and two editors."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

from capture import history
from rpc_turn import fixture_env, seed

MARK = "PI_CLIP_SELECTION"
PROBE = """import os, signal, tty
from pathlib import Path

def interrupt(*_):
    raise KeyboardInterrupt

signal.signal(signal.SIGINT, interrupt)
with open("input.bin", "wb", buffering=0) as captured:
    Path("ready").touch()
    try:
        while True:
            signal.pause()
    except KeyboardInterrupt:
        tty.setraw(0)
        os.write(1, b"PI_CLIP_SELECTION\\r\\n")
        Path("interrupted").touch()
    while True:
        data = os.read(0, 4096)
        if not data:
            break
        captured.write(data)
"""


def run(binary, worker, home):
    agent, project, profile = seed(home, 1)
    (project / "probe.py").write_text(PROBE)
    session = history(project, agent)
    log = home / "app.log"
    env = dict(fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"),
               SHELL="/bin/sh", PI_DESKTOP_QA_INPUT="1", PI_DESKTOP_RUNTIME=str(worker),
               DISPLAY=os.environ["DISPLAY"], XAUTHORITY=os.environ["XAUTHORITY"],
               DBUS_SESSION_BUS_ADDRESS=os.environ["DBUS_SESSION_BUS_ADDRESS"],
               GDK_BACKEND="x11", WINIT_UNIX_BACKEND="x11", LIBGL_ALWAYS_SOFTWARE="1")
    env.pop("WAYLAND_DISPLAY", None)
    with log.open("w") as sink:
        app = subprocess.Popen([binary, "--project", project, "--agent-dir", agent, "--data-dir",
                                profile, "--session", session], cwd=project, env=env,
                               stdin=subprocess.PIPE, stdout=sink, stderr=sink, text=True,
                               start_new_session=True)

    def send(command):
        app.stdin.write(command + "\n")
        app.stdin.flush()

    def wait(check, label):
        deadline = time.monotonic() + 35
        while time.monotonic() < deadline and app.poll() is None:
            value = check()
            if value:
                return value
            time.sleep(.1)
        raise RuntimeError(f"{label}\n{log.read_text()[-1750:]}")

    def xdo(*args, check=True):
        return subprocess.run(["xdotool", *args], env=env, check=check,
                              capture_output=True, text=True, timeout=10).stdout.strip()

    def keys(*chords):
        xdo("key", "--clearmodifiers", "--delay", "45", *chords)

    def set_board(text):
        subprocess.run(["xclip", "-selection", "clipboard", "-i"], input=text.encode(),
                       env=env, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)

    def board():
        return subprocess.run(["xclip", "-selection", "clipboard", "-o"], capture_output=True,
                              env=env, timeout=4).stdout.decode()

    def state(check, label):
        cursor = log.stat().st_size
        def observe():
            nonlocal cursor
            send("TERMINAL_STATUS " + MARK)
            with log.open("rb") as reader:
                reader.seek(cursor)
                for line in reader:
                    if line.startswith(b"PI_TERMINAL_STATE "):
                        value = json.loads(line.split(b" ", 1)[1])
                        if value["panes"] and check(value, value["panes"][0]):
                            return True
                cursor = reader.tell()
        wait(observe, label)

    def captured():
        return (project / "input.bin").read_bytes()

    try:
        wid = wait(lambda: xdo("search", "--onlyvisible", "--name", "^pi Desktop$", check=False),
                   "No visible private X11 window").splitlines()[0]
        xdo("windowfocus", "--sync", wid)
        send("TERMINAL python3 probe.py")
        wait(lambda: (project / "ready").is_file(), "No live foreground PTY")
        set_board("X11-PASTE")
        keys("ctrl+c")
        wait(lambda: (project / "interrupted").is_file(), "Unselected Ctrl+C did not raise SIGINT")
        state(lambda _, pane: pane["visibleText"], "No PTY marker")
        keys("ctrl+c", "ctrl+x", "ctrl+v", "ctrl+shift+v")
        expected = b"\x03\x18\x16X11-PASTE"
        wait(lambda: captured() == expected, "Unexpected shell control or text paste bytes")

        keys("ctrl+shift+f")
        state(lambda _, pane: pane["finding"], "Terminal search did not open")
        set_board(MARK)
        keys("ctrl+v")
        state(lambda _, pane: pane["query"] == MARK, "Search lost ordinary Ctrl+V")
        set_board("overwritten")
        keys("ctrl+a", "ctrl+c")
        wait(lambda: board() == MARK, "Search Ctrl+C did not copy")
        keys("ctrl+x")
        state(lambda _, pane: not pane["query"], "Search Ctrl+X did not cut")
        keys("ctrl+v", "Return")
        state(lambda _, pane: pane["selection"] == MARK, "Search did not select terminal output")
        keys("Escape")
        state(lambda _, pane: not pane["finding"] and pane["selection"] == MARK,
              "Closing search lost selection")
        set_board("first-copy")
        keys("ctrl+shift+c")
        wait(lambda: board() == MARK, "Ctrl+Shift+C did not copy terminal selection")
        state(lambda _, pane: pane["selection"] == MARK, "Ctrl+Shift+C cleared selection")
        set_board("second-copy")
        keys("ctrl+c")
        wait(lambda: board() == MARK, "Ctrl+C did not copy terminal selection")
        state(lambda _, pane: not pane["selection"], "Ctrl+C did not clear terminal selection")
        keys("ctrl+c")
        expected += b"\x03"
        wait(lambda: captured() == expected, "Unselected Ctrl+C did not reach PTY after copy")

        send("FOCUS_PASTE_FIXTURE")
        # The QA click is asynchronous. Seeing the actual editor accept a character proves focus.
        send("TYPE X")
        state(lambda app, _: app["draft"] == "X", "Composer did not receive keyboard focus")
        set_board("COMPOSER")
        keys("ctrl+v")
        state(lambda app, _: app["draft"] == "XCOMPOSER", "Composer lost ordinary Ctrl+V")
        keys("ctrl+a", "ctrl+x")
        state(lambda app, _: app["draft"] == "", "Composer lost ordinary Ctrl+X")
        wait(lambda: board() == "XCOMPOSER", "Composer cut did not reach the clipboard")
        assert captured() == expected, captured().hex()
        return {"gui_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
                "backend": "xdotool XTEST and xclip on a dedicated Xvfb", "foreground_sigint": True,
                "pty_bytes_hex": expected.hex(), "terminal_selection": MARK,
                "shift_copy_preserves_selection": True, "unshifted_copy_clears_selection": True,
                "search_clipboard": MARK, "composer_clipboard": "XCOMPOSER"}
    finally:
        if app.poll() is None:
            os.killpg(app.pid, signal.SIGTERM)
            app.wait(timeout=15)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--worker", required=True, type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--private-home", type=Path, help=argparse.SUPPRESS)
    opts = parser.parse_args()
    if opts.private_home is None:
        with tempfile.TemporaryDirectory(prefix="pi-x11-clipboard-") as tmp:
            home = Path(tmp)
            auth = home / "Xauthority"
            auth.touch(mode=0o600)
            env = os.environ.copy()
            for key in ("WAYLAND_DISPLAY", "DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS"):
                env.pop(key, None)
            # A new X server and its own authentication file isolate all selections.
            command = ["xvfb-run", "-a", "-f", str(auth), "-s", "-screen 0 1440x1000x24 -nolisten tcp",
                       "dbus-run-session", "--", sys.executable, str(Path(__file__).resolve()),
                       *sys.argv[1:], "--private-home", tmp]
            sys.exit(subprocess.run(command, env=env).returncode)
    assert Path(os.environ["XAUTHORITY"]) == opts.private_home / "Xauthority"
    result = json.dumps(run(opts.binary.resolve(), opts.worker.resolve(), opts.private_home), indent=2)
    if opts.output:
        opts.output.write_text(result + "\n")
    print(result)
