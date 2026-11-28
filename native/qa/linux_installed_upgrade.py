"""Create a real session before replacing the installed Debian package, then reopen it in the new GUI."""

import argparse
import hashlib
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import signal
import subprocess
import threading
import time

from PIL import Image
from linux_composer import composer_controls
from linux_window_smoke import launched_by, wait
from rpc_turn import Rpc, ScriptedModel, fixture_env, seed

OLD_PROMPT = "PI_UPGRADE_OLD_QUESTION"
OLD_REPLY = "PI_UPGRADE_PREVIOUS_ASSISTANT"
NEW_PROMPT = "PI_UPGRADE_REOPENED_QUESTION"
NEW_REPLY = "PI_UPGRADE_REOPENED_ASSISTANT"


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def isolated(agent, home):
    return dict(fixture_env(agent), HOME=str(home), USERPROFILE=str(home), XDG_CONFIG_HOME=str(home / ".config"))


def before(root, desktop, server):
    if root.exists():
        raise ValueError("Provide a new fixture directory for the pre-upgrade session")
    root.mkdir()
    worker = desktop.resolve().with_name("pi-runtime")
    agent, project, _ = seed(root, server.server_port)
    server.fixture_reply = OLD_REPLY
    marker = root / "user-owned.txt"
    marker.write_text("Preserve my local project and session.\n")
    rpc = Rpc(worker, agent, project, env=isolated(agent, root))
    try:
        rpc.write(type="prompt", id="old", message=OLD_PROMPT)
        rpc.until(lambda e: e.get("type") == "message_end" and OLD_REPLY in str(e.get("message", {}).get("content", "")))
        session = Path(rpc.call("get_state")["sessionFile"])
    finally:
        rpc.close()
    assert OLD_REPLY in session.read_text() and len(server.requests) == 2
    receipt = {"previous_desktop": digest(desktop), "previous_worker": digest(worker),
               "session": str(session.relative_to(root)), "session_sha256": digest(session),
               "settings_sha256": digest(agent / "settings.json"), "user_file_sha256": digest(marker)}
    (root / "prior.json").write_text(json.dumps(receipt))


def request_close(window):
    # Send ICCCM WM_DELETE_WINDOW exactly as an X11 window manager would.
    from Xlib import X, display, protocol
    connection = display.Display()
    try:
        client = connection.create_resource_object("window", int(window))
        event = protocol.event.ClientMessage(window=client, client_type=connection.intern_atom("WM_PROTOCOLS"),
                                              data=(32, [connection.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0]))
        client.send_event(event)
        connection.flush()
    finally:
        connection.close()


def after(root, desktop, server):
    prior = json.loads((root / "prior.json").read_text())
    session = root / prior["session"]
    agent, project, profile = [root / child for child in ("agent", "project", "profile")]
    assert digest(session) == prior["session_sha256"]
    assert digest(agent / "settings.json") == prior["settings_sha256"]
    assert digest(root / "user-owned.txt") == prior["user_file_sha256"]
    worker = desktop.resolve().with_name("pi-runtime")
    current = (digest(desktop), digest(worker))
    assert current[0] != prior["previous_desktop"] and current[1] != prior["previous_worker"]
    models = agent / "models.json"
    settings = json.loads(models.read_text())
    settings["providers"]["mock"]["baseUrl"] = f"http://127.0.0.1:{server.server_port}/v1"
    models.write_text(json.dumps(settings))
    server.fixture_reply = NEW_REPLY
    shot, log = root / "reopened.png", root / "reopened.log"
    env = dict(isolated(agent, root), DISPLAY=os.environ["DISPLAY"], XAUTHORITY=os.environ["XAUTHORITY"],
               DBUS_SESSION_BUS_ADDRESS=os.environ["DBUS_SESSION_BUS_ADDRESS"],
               GDK_BACKEND="x11", LIBGL_ALWAYS_SOFTWARE="1", PI_DESKTOP_SCREENSHOT=str(shot))
    env.pop("WAYLAND_DISPLAY", None)
    with log.open("w") as out:
        def launch():
            return subprocess.Popen([desktop, "--project", project, "--agent-dir", agent, "--data-dir", profile,
                                     "--session", session], cwd=project, env=env, stdout=out, stderr=out,
                                    start_new_session=True)

        app = launch()
        try:
            def xdo(*args):
                return subprocess.check_output(["xdotool", *map(str, args)], env=env, text=True).strip()

            def visible():
                matches = subprocess.run(["xdotool", "search", "--onlyvisible", "--name", "^pi Desktop$"],
                                         env=env, text=True, capture_output=True)
                return next((wid for wid in matches.stdout.splitlines()
                             if launched_by(int(xdo("getwindowpid", wid)), app.pid)), None)

            def fail():
                return f"GUI status {app.poll()}, requests {len(server.requests)}, log {log.read_text()[-1500:]}"

            wid = wait(visible, time.monotonic() + 60, fail)
            wait(lambda: shot.exists() and shot.stat().st_size > 8192, time.monotonic() + 30, fail)
            with Image.open(shot) as image:
                image.load()
                editor, _ = composer_controls(image)
                dimensions = image.size
            xdo("windowfocus", "--sync", wid)
            xdo("mousemove", "--window", wid, *editor, "click", "1")
            xdo("type", "--clearmodifiers", NEW_PROMPT)
            xdo("key", "Return")
            wait(lambda: NEW_REPLY in session.read_text(), time.monotonic() + 75, fail)
            messages = server.requests[-1]["messages"]
            conversation = [(m["role"], json.dumps(m.get("content", ""), ensure_ascii=False)) for m in messages]
            indices = [next(i for i, (r, text) in enumerate(conversation) if r == role and exact in text)
                       for role, exact in [("user", OLD_PROMPT), ("assistant", OLD_REPLY), ("user", NEW_PROMPT)]]
            assert sorted(indices) == indices and len(set(indices)) == 3
            assert list((agent / "sessions").rglob("*.jsonl")) == [session]
            expected_bounds = {"x": 83, "y": 72, "width": 1080, "height": 720}
            xdo("windowsize", "--sync", wid, expected_bounds["width"], expected_bounds["height"])
            xdo("windowmove", "--sync", wid, expected_bounds["x"], expected_bounds["y"])

            def geometry():
                fields = dict(line.split("=", 1) for line in xdo("getwindowgeometry", "--shell", wid).splitlines())
                return {key: int(fields[key.upper()]) for key in expected_bounds}

            config = profile / "pi-desktop.json"
            wait(lambda: geometry() == expected_bounds and json.loads(config.read_text()).get("windowBounds") == expected_bounds,
                 time.monotonic() + 15, lambda: f"Actual geometry {geometry()}, saved {config.read_text()}")
            request_close(wid)
            assert app.wait(timeout=20) == 0
            app = launch()
            wid = wait(visible, time.monotonic() + 60, fail)
            wait(lambda: geometry() == expected_bounds, time.monotonic() + 15, lambda: f"Restored {geometry()}")
            request_close(wid)
            assert app.wait(timeout=20) == 0
            return {**prior, "close_and_reopen_bounds": expected_bounds, "desktop": current[0], "worker": current[1], "window_size": dimensions,
                    "saved_session_preserved": True, "prior_turn_in_new_provider_request": True,
                    "new_reply_in_same_session": NEW_REPLY, "new_provider_requests": len(server.requests)}
        finally:
            if app.poll() is None:
                os.killpg(app.pid, signal.SIGTERM)
                app.wait(timeout=15)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("phase", choices=("before", "after"))
    parser.add_argument("root", type=Path)
    parser.add_argument("--desktop", type=Path, default=Path("/usr/bin/pi-desktop"))
    args = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel) as fixture:
        fixture.requests = []
        threading.Thread(target=fixture.serve_forever, daemon=True).start()
        try:
            if args.phase == "before":
                before(args.root.resolve(), args.desktop, fixture)
            else:
                print(json.dumps(after(args.root.resolve(), args.desktop, fixture), indent=2))
        finally:
            fixture.shutdown()
