"""Drive the real Worktrees dock in a temporary Git repository with a loopback provider."""

import argparse
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import threading

from capture import history
from models_resources import edit_field, target
from paste_resources import send
from resources import window
from review_resources import wait_for
from rpc_turn import ScriptedModel, fixture_env, seed


def state(proc, log, **expected):
    offset = log.stat().st_size

    def matches():
        send(proc, "WORKTREES_STATUS")
        with log.open("rb") as reader:
            reader.seek(offset)
            for line in reversed(reader.read().decode().splitlines()):
                if line.startswith("PI_WORKTREES "):
                    value = json.loads(line[len("PI_WORKTREES ") :])
                    if all(value.get(k) == v for k, v in expected.items()):
                        return value
        return None

    return wait_for(matches, proc, f"Expected worktree state {expected}", log, 15)


def run(binary, worker):
    class Provider(ScriptedModel):
        def do_POST(self):
            self.server.arrived.set()
            self.server.release.wait(25)
            super().do_POST()

    with (
        tempfile.TemporaryDirectory(prefix="pi-worktrees-window-") as tmp,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server,
    ):
        server.arrived, server.release = threading.Event(), threading.Event()
        server.requests = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, server.server_port)

        def git(*args):
            return subprocess.check_output(
                ["git", "-C", project, *args], text=True
            ).strip()

        git("init", "-q", "-b", "main")
        git("add", "evidence.txt")
        git(
            "-c",
            "user.name=QA",
            "-c",
            "user.email=qa@example.invalid",
            "commit",
            "-qm",
            "fixture",
        )
        dirty = home / "dirty"
        git("worktree", "add", "-q", "-b", "keep-dirty", dirty)
        (dirty / "untracked").write_text("must survive cleanup")
        session = history(project, agent)
        env = dict(
            fixture_env(agent),
            HOME=str(home),
            XDG_CONFIG_HOME=str(home / ".config"),
            PI_DESKTOP_QA_INPUT="1",
            PI_DESKTOP_RUNTIME=str(worker),
            GH_CONFIG_DIR=str(home / "gh"),
        )
        log = home / "worktrees.log"
        with log.open("w") as out:
            proc = subprocess.Popen(
                [
                    binary,
                    "--agent-dir",
                    agent,
                    "--data-dir",
                    profile,
                    "--project",
                    project,
                    "--session",
                    session,
                ],
                env=env,
                cwd=project,
                text=True,
                stdin=subprocess.PIPE,
                stdout=out,
                stderr=out,
                start_new_session=True,
            )
            try:
                wait_for(lambda: window(proc.pid), proc, "Missing worktree window", log)

                def click(key):
                    target(proc, log, key, click=True)

                click("New worktree " + str(project))
                state(
                    proc, log, create=True, project=str(project), open=True, ready=True
                )
                send(proc, "TYPE qa-created")
                state(proc, log, branch="qa-created")
                send(proc, "ENTER")
                created = home / "project.worktrees" / "qa-created"
                state(proc, log, project=str(created), pending=False)
                assert git("rev-parse", "qa-created") == git("rev-parse", "main")
                click("New worktree " + str(project))
                state(proc, log, project=str(project), create=True, ready=True)
                edit_field(proc, log, "Worktree branch name", "qa-task")
                edit_field(
                    proc,
                    log,
                    "Worktree task prompt",
                    "Read evidence.txt from the worktree.",
                )
                state(
                    proc,
                    log,
                    branch="qa-task",
                    promptLength=len("Read evidence.txt from the worktree."),
                )
                click("Worktrees Create")
                task = home / "project.worktrees" / "qa-task"
                wait_for(
                    server.arrived.is_set,
                    proc,
                    "Background worktree did not reach provider",
                    log,
                )
                state(proc, log, busyRoots=[str(task)], project=str(project))
                click("Worktree running qa-task")
                state(proc, log, project=str(task))
                server.release.set()
                wait_for(
                    lambda: len(server.requests) >= 2,
                    proc,
                    "Missing background tool result",
                    log,
                )
                state(proc, log, busyRoots=[])
                click("Composer Worktrees")
                click("Worktree row main")
                state(proc, log, project=str(project), ready=True)
                click("Composer Worktrees")
                state(proc, log, project=str(project), ready=True)
                click("Worktree terminal keep-dirty")
                state(proc, log, terminals=1, project=str(project))
                send(proc, "TYPE pwd > .qa-terminal-cwd")
                send(proc, "ENTER")
                pwd = dirty / ".qa-terminal-cwd"
                wait_for(
                    lambda: pwd.exists() and pwd.read_text().strip() == str(dirty),
                    proc,
                    "Terminal cwd mismatch",
                    log,
                )
                click("Worktree remove qa-created")
                state(proc, log, confirm=True)
                assert created.is_dir()
                click("Worktrees Cancel removal")
                assert created.is_dir()
                click("Worktree remove qa-created")
                click("Worktrees Confirm removal")
                wait_for(
                    lambda: not created.exists(),
                    proc,
                    "Confirmed worktree remained",
                    log,
                )
                click("Worktrees Clean idle")
                click("Worktrees Confirm removal")
                wait_for(
                    lambda: not task.exists(), proc, "Clean-idle worktree remained", log
                )
                assert (dirty / "untracked").read_text() == "must survive cleanup"
                assert project.is_dir()
                records = []
                for f in (agent / "sessions").rglob("*.jsonl"):
                    lines = [
                        json.loads(line)
                        for line in f.read_text().splitlines()
                        if line.strip()
                    ]
                    if lines and lines[0].get("cwd") == str(task):
                        records.extend(lines)
                assert any(
                    v.get("message", {}).get("role") == "assistant" for v in records
                )
            finally:
                server.release.set()
                if proc.poll() is None:
                    os.killpg(proc.pid, signal.SIGTERM)
                    proc.wait(timeout=10)
                server.shutdown()
        return {
            "sidebar_create": True,
            "entered_created_worktree": True,
            "background_focus_preserved": True,
            "jumped_to_running_session": True,
            "terminal_cwd_verified": True,
            "cancelled_then_removed": True,
            "idle_cleanup_preserved_dirty_tree": True,
            "background_model_requests": len(server.requests),
        }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve())))
