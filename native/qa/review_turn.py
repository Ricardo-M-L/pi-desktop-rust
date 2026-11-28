"""Check turn attribution and live Git status in a real macOS Review panel using an offline worker."""

import argparse
import contextlib
import http.server
import json
import os
import platform
import signal
import subprocess
import tempfile
import threading
from pathlib import Path

from canvas_resources import target
from paste_resources import send
from review_resources import git, wait_for
from rpc_turn import fixture_env, seed

from resources import window

FIRST = "PI_REVIEW_DIRECT_TURN"
SECOND = "PI_REVIEW_NESTED_TURN"
CODE = """
await tools.write({path:'nested.txt', content:'nested tool edit\\n'});
await tools.write({path:'stable.txt', content:'unchanged\\n'});
await tools.read({path:'read-only.txt'});
try { await tools.edit({path:'absent.txt', edits:[{oldText:'a',newText:'b'}]}); } catch (e) {}
return 'PI_REVIEW_NESTED_OK';
"""


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        req = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        messages = req["messages"]
        user = max(i for i, m in enumerate(messages) if m["role"] == "user")
        second = SECOND in json.dumps(messages[user])
        later = any(m["role"] == "tool" for m in messages[user + 1 :])
        if not later:
            name, args = (
                ("codemode", {"code": CODE})
                if second
                else ("write", {"path": "earlier.txt", "content": "first tool edit\n"})
            )
            if name not in {t["function"]["name"] for t in req.get("tools", [])}:
                self.send_error(400, "Test tool unavailable: " + name)
                return
            action = {
                "tool_calls": [
                    {
                        "index": 0,
                        "id": "review-second" if second else "review-first",
                        "type": "function",
                        "function": {"name": name, "arguments": json.dumps(args)},
                    }
                ]
            }
            finish = "tool_calls"
        else:
            if second:
                self.server.tool_returned.set()
                if not self.server.finish_turn.wait(25):
                    self.send_error(504, "GUI did not release the turn")
                    return
            action = {"content": "PI_REVIEW_DONE_" + ("TWO" if second else "ONE")}
            finish = "stop"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for delta, stop in [
            ({"role": "assistant"}, None),
            (action, None),
            ({}, finish),
        ]:
            item = {
                "id": "review-turn",
                "object": "chat.completion.chunk",
                "created": 1,
                "model": "scripted",
                "choices": [{"index": 0, "delta": delta, "finish_reason": stop}],
            }
            self.wfile.write(("data: " + json.dumps(item) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")


def status(proc, log, scope, expected):
    offset = log.stat().st_size
    last = None

    def matches():
        nonlocal last
        send(proc, "REVIEW_STATUS")
        with log.open("rb") as f:
            f.seek(offset)
            for line in f.read().decode(errors="replace").splitlines():
                if line.startswith("PI_REVIEW_STATUS "):
                    data = json.loads(line.removeprefix("PI_REVIEW_STATUS "))
                    if data["scope"] == scope:
                        last = sorted(tuple(x) for x in data["rows"])
        return last == sorted(expected)

    try:
        wait_for(matches, proc, f"Review scope {scope} differs", log, 12)
    except RuntimeError as e:
        raise RuntimeError(
            f"Expected {scope}={expected}, last visible rows={last}"
        ) from e


@contextlib.contextmanager
def launch(binary, worker, project, agent, profile, home, session=None):
    env = {
        **fixture_env(agent),
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / ".config"),
        "PI_DESKTOP_RUNTIME": str(worker),
        "PI_DESKTOP_QA_INPUT": "1",
    }
    args = [binary, "--project", project, "--agent-dir", agent, "--data-dir", profile]
    if session:
        args.extend(["--session", session])
    log = home / ("reopen.log" if session else "live.log")
    with log.open("w") as out:
        proc = subprocess.Popen(
            args,
            cwd=project,
            env=env,
            stdin=subprocess.PIPE,
            stdout=out,
            stderr=out,
            text=True,
            start_new_session=True,
        )
        try:
            wait_for(lambda: window(proc.pid), proc, "No project window", log)
            target(proc, log, "Review changes", click=True)
            target(proc, log, "Review scope Turn", click=True)
            yield proc, log
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
                    proc.wait()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--worker", type=Path, required=True)
    args = parser.parse_args()
    if platform.system() != "Darwin":
        parser.error("Requires macOS CoreGraphics")
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider)
    server.tool_returned = threading.Event()
    server.finish_turn = threading.Event()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-review-turn-") as t:
            home = Path(t).resolve()
            agent, project, profile = seed(home, server.server_port)
            config = agent / "settings.json"
            config.write_text(
                json.dumps(
                    {
                        **json.loads(config.read_text()),
                        "defaultTools": ["read", "write", "edit", "codemode"],
                    }
                )
            )
            git(project, "init", "--quiet")
            for name in (
                "earlier.txt",
                "stable.txt",
                "read-only.txt",
                "user-only.txt",
                "pre-staged.txt",
            ):
                (project / name).write_text("unchanged\n")
            git(project, "add", ".")
            git(project, "commit", "--quiet", "-m", "Initial test content")
            (project / "user-only.txt").write_text("unrelated user work\n")
            (project / "pre-staged.txt").write_text("user staged it\n")
            git(project, "add", "pre-staged.txt")
            first = [("unstaged", "earlier.txt")]
            second = [("unstaged", "nested.txt"), ("clean", "stable.txt")]
            all_git = [
                ("staged", "pre-staged.txt"),
                ("unstaged", "user-only.txt"),
                ("unstaged", "earlier.txt"),
                ("unstaged", "nested.txt"),
            ]
            start = (
                args.binary.resolve(),
                args.worker.resolve(),
                project,
                agent,
                profile,
                home,
            )
            with launch(*start) as (proc, log):
                status(proc, log, "turn", [])
                send(proc, FIRST)

                def finished_one():
                    return next(
                        (
                            p
                            for p in agent.rglob("*.jsonl")
                            if "PI_REVIEW_DONE_ONE" in p.read_text(errors="replace")
                        ),
                        None,
                    )

                session = wait_for(
                    finished_one, proc, "First real worker turn missing", log, 18
                )
                status(proc, log, "turn", first)
                send(proc, SECOND)
                wait_for(
                    server.tool_returned.is_set,
                    proc,
                    "Provider did not receive its nested tool result",
                    log,
                    18,
                )
                status(proc, log, "turn", second)
                if (project / "nested.txt").read_text() != "nested tool edit\n":
                    raise RuntimeError("No real nested write")
                target(proc, log, "Review scope Session", click=True)
                status(proc, log, "session", first + second)
                target(proc, log, "Review scope Git", click=True)
                status(proc, log, "git", all_git)
                server.finish_turn.set()
                wait_for(
                    lambda: "PI_REVIEW_DONE_TWO" in session.read_text(),
                    proc,
                    "Second turn not stored",
                    log,
                    12,
                )
            with launch(*start, session=session) as (proc, log):
                status(proc, log, "turn", second)
                target(proc, log, "Review scope Session", click=True)
                status(proc, log, "session", first + second)
            print(
                json.dumps(
                    {
                        "turn": second,
                        "session": first + second,
                        "git": all_git,
                        "reopened": True,
                        "live_while_provider_waited": True,
                        "failed_and_read_only_excluded": True,
                    }
                )
            )
    finally:
        server.finish_turn.set()
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main()
