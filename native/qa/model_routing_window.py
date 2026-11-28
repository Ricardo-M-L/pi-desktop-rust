#!/usr/bin/env python3
"""Edit original routing JSON in the native macOS settings UI, then reopen and discard edits."""

import argparse
import json
import os
from pathlib import Path
import platform
import signal
import subprocess
import tempfile

from capture import history
from model_routing import local_models, setup
from paste_resources import send
from models_resources import edit_field, target
from resources import window
from review_resources import wait_for


def chat(proc, log, session, message, reply):
    offset = log.stat().st_size

    def ready():
        send(proc, "FOCUS_PASTE_FIXTURE")
        with log.open("rb") as f:
            f.seek(offset)
            return b"PI_PASTE_EDITOR_READY" in f.read()

    wait_for(ready, proc, "Chat composer unavailable", log)
    send(proc, "TYPE " + message)
    send(proc, "ENTER")
    wait_for(
        lambda: reply in session.read_text(),
        proc,
        "Missing chat reply " + reply,
        log,
        60,
    )


def check(binary, worker, server):
    with tempfile.TemporaryDirectory(prefix="pi-model-routing-window-") as temp:
        home = Path(temp)
        agent, project, profile, env = setup(home, server.server_port)
        models_file = agent / "models.json"
        providers = json.loads(models_file.read_text())["providers"]
        providers.pop("typesafe")
        models_file.write_text(json.dumps({"providers": providers}))
        session = history(project, agent)
        session.write_text(session.read_text().splitlines()[0] + "\n")
        path = agent / "pi-desktop-routers.json"
        env.update(PI_DESKTOP_QA_INPUT="1", PI_DESKTOP_RUNTIME=str(worker))
        for reopen in (False, True):
            log = home / ("reopen.log" if reopen else "initial.log")
            with log.open("w") as output:
                proc = subprocess.Popen(
                    [
                        binary,
                        "--project",
                        project,
                        "--session",
                        session,
                        "--agent-dir",
                        agent,
                        "--data-dir",
                        profile,
                    ],
                    cwd=project,
                    env=env,
                    stdin=subprocess.PIPE,
                    stdout=output,
                    stderr=output,
                    text=True,
                    start_new_session=True,
                )
                try:
                    wait_for(
                        lambda: window(proc.pid), proc, "Native window absent", log
                    )
                    click = lambda name: target(proc, log, name, click=True)
                    click("Settings")
                    click("Settings Model routing")
                    if not reopen:
                        click("Router add")
                        edit_field(proc, log, "Router name", "Adaptive local")
                        click("Router fallback model")
                        click("Router fallback model mock/big")
                        click("Router afterEdit enabled")
                        click("Router afterEdit model")
                        click("Router afterEdit model mock/scripted")
                        click("Router save")

                        def stored():
                            if not path.exists():
                                return False
                            doc = json.loads(path.read_text())["routers"]
                            return len(doc) == 1 and doc[0]["name"] == "Adaptive local"

                        wait_for(stored, proc, "Router not saved", log)
                        route = json.loads(path.read_text())["routers"][0]
                        assert (
                            route["classifier"] == ""
                            and route["fallback"]
                            == {"model": "mock/big", "thinking": "inherit"}
                            and route["afterEdit"]["model"] == "mock/scripted"
                        ), route
                    else:
                        initial = path.read_bytes()
                        edit_field(proc, log, "Router id", "-invalid")
                        click("Router save")
                        target(proc, log, "Router error")
                        click("Router discard")
                        assert path.read_bytes() == initial
                        click("Back from settings")
                        chat(proc, log, session, "WRITE_FIXTURE", "Routed scripted")
                        assert (
                            server.seen == ["big", "scripted"]
                            and (project / "notes.txt").is_file()
                        ), server.seen
                        click("Settings")
                        click("Settings Model routing")
                        click("Router retryOn enabled")
                        click("Router retryOn model")
                        click("Router retryOn model mock/big")
                        click("Router save")
                        wait_for(
                            lambda: json.loads(path.read_text())["routers"][0].get(
                                "retryOn"
                            ),
                            proc,
                            "Retry update did not reach disk",
                            log,
                        )
                        click("Back from settings")
                        server.fail_model = "scripted"
                        chat(
                            proc,
                            log,
                            session,
                            "Retry after a live settings edit",
                            "Routed big",
                        )
                        assert (
                            server.seen[2] == "scripted" and server.seen[-1] == "big"
                        ), server.seen
                        click("Settings")
                        click("Settings Model routing")
                        click("Router delete")
                        click("Router save")
                        wait_for(
                            lambda: json.loads(path.read_text())["routers"] == [],
                            proc,
                            "Removal not saved",
                            log,
                        )
                finally:
                    if proc.poll() is None:
                        os.killpg(proc.pid, signal.SIGTERM)
                        try:
                            proc.wait(timeout=5)
                        except subprocess.TimeoutExpired:
                            os.killpg(proc.pid, signal.SIGKILL)
                            proc.wait()
    print(
        "PASS: two native windows, create and persist fallback and after-edit choices, reopen, invalid draft rejected, real chat write and model switch, active worker retry after a GUI save, discard and delete"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--worker", type=Path, required=True)
    args = parser.parse_args()
    if platform.system() != "Darwin":
        parser.error("Window validation uses macOS CoreGraphics")
    server = local_models()
    try:
        check(args.binary.resolve(), args.worker.resolve(), server)
    finally:
        server.shutdown()
        server.server_close()
