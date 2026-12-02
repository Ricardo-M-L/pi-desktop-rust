"""Exercise background controls and read-only log tabs in a real native window."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
from http.server import ThreadingHTTPServer

from capture import history
from paste_resources import send
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import ScriptedModel, seed
from terminal_pointer import Native
from theme_studio import opened


def update(path, **fields):
    path.write_text(json.dumps({**json.loads(path.read_text()), **fields}))


def gone(pid):
    try:
        os.kill(pid, 0)
        return False
    except ProcessLookupError:
        return True


def exercise(binary, worker, package, output):
    output.mkdir(parents=True, exist_ok=True)
    server = ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel)
    server.requests = []
    server.fixture_reply = "Started the background command."
    server.fixture_tool = ("background_run", {"command": "python3 -u job.py", "timeout": 150})
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-job-window-") as temp:
            home = Path(temp).resolve()
            scratch = home / "tmp"
            scratch.mkdir()
            agent, project, profile = seed(home, server.server_port)
            update(agent / "settings.json", packages=[str(package)])
            update(profile / "pi-desktop.json", theme="system")
            session = history(project, agent)
            (project / "job.py").write_text("""import os, time
from pathlib import Path
Path("job.pid").write_text(str(os.getpid()))
print("Watching workspace files …", flush=True)
for _ in range(2200):
    if Path("release").exists(): break
    time.sleep(.05)
print("Rebuilt 4 targets successfully", flush=True)
time.sleep(75)
""")
            screen = home / "window.png"
            env = {"PI_DESKTOP_RUNTIME": str(worker), "TMPDIR": str(scratch), "PI_DESKTOP_QA_WINDOW_CAPTURE": str(screen)}
            args = (binary, home, project, agent, profile, session)
            def active_log():
                return next((p for p in scratch.glob("pi-background-terminal/bg_*.log") if b"Watching" in p.read_bytes()), None)

            with opened(*args, env_overrides=env) as (proc, log):
                app = Native(proc, log, screen)
                send(proc, "FOCUS_PASTE_FIXTURE")
                send(proc, "TYPE Start the workspace watcher.")
                send(proc, "ENTER")
                path = wait_for(active_log, proc, "Extension did not create its log", log, 35)
                job = path.stem
                pid = int((project / "job.pid").read_text())
                wait_for(lambda: "Started the background command." in session.read_text(), proc, "Turn was not saved", log, 25)
                app.theme("light")
                current(proc, log, "Background commands", click=True)
                current(proc, log, "Background job " + job, click=True)
                current(proc, log, "Stop background job " + job)
                app.capture(output / "light.png")
                app.theme("dark")
                current(proc, log, "Stop background job " + job)
                app.capture(output / "dark.png")
                current(proc, log, "Open background terminal " + job, click=True)
                wait_for(lambda: app.status("Watching workspace files")["visibleText"], proc, "Initial log missing", log)
                (project / "release").touch()
                wait_for(lambda: app.status("Rebuilt 4 targets successfully")["visibleText"], proc, "Appended log missing", log)
                current(proc, log, "Background commands", click=True)
                current(proc, log, "Open background terminal " + job, click=True)
                current(proc, log, "Terminal tab 2", visible=False)
                current(proc, log, "Close terminal tab 1", click=True)
                current(proc, log, "Terminal tab 1", visible=False)
                assert not gone(pid), "Closing the read-only log interrupted the command"
                current(proc, log, "Background commands", click=True)
                current(proc, log, "Open background terminal " + job, click=True)
                wait_for(lambda: app.status("Rebuilt 4 targets successfully")["visibleText"], proc, "Reopened log missing", log)
                current(proc, log, "Background commands", click=True)
                current(proc, log, "Stop background job " + job, click=True)
                wait_for(lambda: gone(pid), proc, "Stop left the fixture process alive", log)
                current(proc, log, "Stop background job " + job, visible=False)
                current(proc, log, "Open background terminal " + job, click=True)
                wait_for(lambda: app.status("[Stopped]")["visibleText"], proc, "Terminal did not display the final status", log)
                app.capture(output / "terminal.png")
                assert len(server.requests) == 2
            with opened(*args, env_overrides=env) as (proc, log):
                current(proc, log, "Background commands", click=True)
                current(proc, log, "Background job " + job)
                current(proc, log, "Stop background job " + job, visible=False)
                children = subprocess.run(["pgrep", "-P", str(proc.pid)], capture_output=True, text=True)
                assert children.returncode == 1 and not children.stdout.strip(), "Opening historical jobs woke a worker"
                assert len(server.requests) == 2
            return {"installedExtension": json.loads((package / "package.json").read_text())["version"],
                    "liveExtensionLog": True, "sameWindowSystemLightDark": True, "logAppendFollowed": True,
                    "tabReused": True, "closingTabKeptChild": True, "stopKilledChild": True,
                    "terminalSettled": True, "restoredHistoryWithoutWorker": True, "providerRequests": len(server.requests)}
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ("desktop", "worker", "package", "output"):
        cli.add_argument(key, type=Path)
    args = cli.parse_args()
    report = exercise(*(p.resolve() for p in (args.desktop, args.worker, args.package, args.output)))
    (args.output / "window.json").write_text(json.dumps(report, indent=2) + "\n")
    print(json.dumps(report, indent=2))
