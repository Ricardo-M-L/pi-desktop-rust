"""Verify the packaged file picker and the subsequent chat turn on three isolated Linux desktops."""
import argparse
import http.server
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time

from PIL import Image, ImageGrab
from linux_composer import composer_controls
from linux_window_smoke import launched_by, wait
from rpc_turn import MARKER, ScriptedModel, fixture_env, seed

PRIVATE_BUS = """<busconfig><type>session</type><listen>unix:tmpdir=/tmp</listen>
<policy context="default"><allow send_destination="*"/><allow receive_sender="*"/>
<allow own="*"/></policy></busconfig>"""


def exercise(desktop, mode):
    home = Path(os.environ["HOME"])
    provider = http.server.ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel)
    provider.requests = []
    threading.Thread(target=provider.serve_forever, daemon=True).start()
    agent, project, profile = seed(home, provider.server_port)
    selected, cancelled = [project / name for name in ("selected-attachment.txt", "cancelled-attachment.txt")]
    for path in (selected, cancelled):
        path.write_text(path.name)
    screenshot, log = home / "desktop.png", home / "app.log"
    env = fixture_env(agent)
    for key in ("DBUS_SESSION_BUS_ADDRESS", "XDG_CURRENT_DESKTOP", "XDG_CONFIG_HOME",
                "XDG_SESSION_TYPE", "XAUTHORITY", "GDK_BACKEND", "GSK_RENDERER", "LIBGL_ALWAYS_SOFTWARE"):
        env[key] = os.environ[key]
    env["PI_DESKTOP_SCREENSHOT"] = str(screenshot)
    if mode == "unavailable":
        # The GUI and worker still have git. Only their PATH lacks the optional zenity executable.
        limited = home / "bin"
        limited.mkdir()
        (limited / "git").symlink_to(shutil.which("git"))
        env["PATH"] = str(limited)
    services = subprocess.check_output(["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus",
                                        "--object-path", "/org/freedesktop/DBus",
                                        "--method", "org.freedesktop.DBus.ListActivatableNames"], text=True)
    assert ("org.freedesktop.portal.Desktop" in services) == (mode == "portal"), services

    def xdo(*args, required=True):
        command = subprocess.run(["xdotool", *map(str, args)], capture_output=True, text=True)
        if required:
            command.check_returncode()
        return command.stdout.strip()

    def windows():
        for window in xdo("search", "--onlyvisible", "--class", ".", required=False).splitlines():
            pid = xdo("getwindowpid", window, required=False)
            if not pid.isdigit():
                continue
            try:
                executable = Path(f"/proc/{pid}/exe").readlink().name
            except FileNotFoundError:
                continue
            yield window, int(pid), executable

    def dialog():
        return next(((wid, exe) for wid, _, exe in windows()
                     if exe in ("xdg-desktop-portal-gtk", "zenity")), None)

    command = [desktop, "--project", project, "--data-dir", profile, "--agent-dir", agent]
    trace = home / "exec.trace"
    if mode == "unavailable":
        command = [shutil.which("strace"), "-f", "-e", "trace=execve", "-o", trace, *command]
    with log.open("w") as sink:
        proc = subprocess.Popen(command,
                                env=env, cwd=project, stdout=sink, stderr=sink, start_new_session=True)
        try:
            def diagnostic():
                return f"mode={mode}, exit={proc.poll()}, windows={list(windows())}, log={log.read_text()[-1800:]}"
            def require(check, seconds=30):
                return wait(check, time.monotonic() + seconds, diagnostic)
            def main_window():
                return next((wid for wid, pid, _ in windows() if launched_by(pid, proc.pid)
                             and xdo("getwindowname", wid, required=False) == "pi Desktop"), None)
            window = require(main_window)
            require(lambda: screenshot.exists() and screenshot.stat().st_size)
            with Image.open(screenshot) as image:
                width, height = image.size
            def controls():
                geometry = dict(line.split("=", 1) for line in xdo("getwindowgeometry", "--shell", window).splitlines())
                left, top = int(geometry["X"]), int(geometry["Y"])
                image = ImageGrab.grab(xdisplay=env["DISPLAY"]).crop((left, top, left + width, top + height))
                try:
                    return composer_controls(image)
                except ValueError:
                    return None
            def locate_controls():
                # A lingering attachment tooltip can cover the bottom outline after a dialog closes.
                xdo("mousemove", "--window", window, width - 12, 12)
                return require(controls)

            def attach():
                xdo("windowfocus", "--sync", window)
                _, button = locate_controls()
                xdo("mousemove", "--window", window, *button, "click", "1")
            attach()
            backend = None
            if mode != "unavailable":
                for path, accept in ((cancelled, False), (selected, True)):
                    if accept:
                        attach()
                    print(f"{mode} looking for chooser to {'select' if accept else 'cancel'} {path.name}", flush=True)
                    wid, backend = require(dialog, 25)
                    assert backend == ("xdg-desktop-portal-gtk" if mode == "portal" else "zenity"), backend
                    # The native widget may still be realizing its initial keyboard focus.
                    time.sleep(1)
                    xdo("windowfocus", "--sync", wid)
                    xdo("key", "--clearmodifiers", "ctrl+l")
                    time.sleep(.4)
                    xdo("type", "--clearmodifiers", "--delay", 4, path)
                    # GTK can consume the first key while resolving the location entry.
                    for _ in range(6):
                        if not dialog():
                            break
                        xdo("key", "--clearmodifiers", "Return" if accept else "Escape")
                        time.sleep(.8)
                    require(lambda: not dialog(), 5)
                    time.sleep(.5)
            else:
                assert not shutil.which("zenity", path=env["PATH"])
                attempted = str(Path(env["PATH"]) / "zenity")
                require(lambda: any(attempted in line and "ENOENT" in line
                                    for line in trace.read_text().splitlines()))
                assert not dialog()
            xdo("windowfocus", "--sync", window)
            editor, _ = locate_controls()
            xdo("mousemove", "--window", window, *editor, "click", "1")
            xdo("type", "--clearmodifiers", "--delay", 3, "File chooser smoke")
            xdo("key", "--clearmodifiers", "Return")
            def persisted():
                for session in (agent / "sessions").rglob("*.jsonl"):
                    for line in session.read_bytes().splitlines():
                        if MARKER.encode() in line:
                            msg = json.loads(line).get("message", {})
                            if msg.get("role") == "assistant" and any(part.get("text") == "Read " + MARKER
                                                                      for part in msg.get("content", [])):
                                return True
            require(persisted, 45)
            assert len(provider.requests) == 2
            prompt = next(m["content"] for m in provider.requests[0]["messages"] if m["role"] == "user")
            assert "File chooser smoke" in str(prompt), prompt
            assert (selected.name in str(prompt)) == (mode != "unavailable"), prompt
            assert cancelled.name not in str(prompt), prompt
            assert any(m["role"] == "tool" and MARKER in str(m["content"])
                       for m in provider.requests[1]["messages"])
            return {"mode": mode, "dialog_executable": backend, "selected_and_cancelled_in_dialog": backend is not None,
                    "missing_zenity_exec_observed": mode == "unavailable",
                    "selected_reference_in_prompt": selected.name in str(prompt), "cancelled_reference_in_prompt": False,
                    "provider_requests": 2, "persisted_tool_backed_reply": "Read " + MARKER}
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                proc.wait(timeout=8)
            provider.shutdown()
            provider.server_close()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("desktop", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--mode", choices=["portal", "zenity", "unavailable"], help=argparse.SUPPRESS)
    args = parser.parse_args()
    if args.mode:
        args.output.write_text(json.dumps(exercise(args.desktop.resolve(), args.mode), indent=2) + "\n")
        return
    results = []
    for mode in ("portal", "zenity", "unavailable"):
        with tempfile.TemporaryDirectory(prefix="pi-file-chooser-") as tmp:
            home = Path(tmp)
            runtime = home / "runtime"
            runtime.mkdir(mode=0o700)
            config = home / ".config"
            settings = config / "xdg-desktop-portal/portals.conf"
            settings.parent.mkdir(parents=True)
            settings.write_text("[preferred]\ndefault=gtk\norg.freedesktop.impl.portal.FileChooser=gtk\n")
            env = {**fixture_env(), "HOME": tmp, "XDG_CONFIG_HOME": str(config), "XDG_RUNTIME_DIR": str(runtime),
                   "XDG_CURRENT_DESKTOP": "GNOME", "XDG_SESSION_TYPE": "x11", "GDK_BACKEND": "x11", "GSK_RENDERER": "cairo",
                   "LIBGL_ALWAYS_SOFTWARE": "1"}
            env.pop("WAYLAND_DISPLAY", None)
            bus = ["dbus-run-session"]
            if mode != "portal":
                policy = home / "session.conf"
                policy.write_text(PRIVATE_BUS)
                bus += ["--config-file=" + str(policy)]
            result = home / "result.json"
            try:
                subprocess.run(["xvfb-run", "-a", "-s", "-screen 0 1440x1000x24 -nolisten tcp", *bus, "--",
                                sys.executable, __file__, str(args.desktop.resolve()), "--mode", mode,
                                "--output", str(result)], check=True, env=env, timeout=130)
            finally:
                # The document portal mounts a private FUSE tree below this test's runtime.
                # Its daemon exits with the private bus and can leave a disconnected mount.
                subprocess.run(["fusermount3", "-u", "-z", str(runtime / "doc")], capture_output=True)
            results.append(json.loads(result.read_text()))
    args.output.write_text(json.dumps(results, indent=2) + "\n")
    print(args.output.read_text())


if __name__ == "__main__":
    main()
