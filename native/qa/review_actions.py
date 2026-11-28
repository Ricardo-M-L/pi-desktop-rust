#!/usr/bin/env python3
"""Send review notes and real merge conflicts through a macOS window and a loopback Pi worker."""

import argparse
import http.server
import json
import os
from pathlib import Path
import platform
import subprocess
import sys
import tempfile
import threading

from canvas_resources import target
from capture import history
from paste_resources import send
from review_resources import git, wait_for
from review_turn import launch
from rpc_turn import seed


class Provider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        content = next(
            m["content"] for m in reversed(body["messages"]) if m["role"] == "user"
        )
        if isinstance(content, list):
            content = "\n".join(b["text"] for b in content if b.get("type") == "text")
        self.server.received.append(content)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for delta, reason in [
            (
                {
                    "role": "assistant",
                    "content": f"REVIEW_RECEIPT_{len(self.server.received)}",
                },
                None,
            ),
            ({}, "stop"),
        ]:
            frame = {
                "id": "review",
                "object": "chat.completion.chunk",
                "created": 1,
                "model": "scripted",
                "choices": [{"index": 0, "delta": delta, "finish_reason": reason}],
            }
            self.wfile.write(("data: " + json.dumps(frame) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")


def merge_conflict(project, name):
    git(project, "init", "-q", "-b", "main")
    (project / name).write_text("base\n")
    git(project, "add", ".")
    git(project, "commit", "-qm", "base")
    git(project, "switch", "-qc", "topic")
    (project / name).write_text("topic\n")
    git(project, "commit", "-qam", "topic")
    git(project, "switch", "-q", "main")
    (project / name).write_text("main\n")
    git(project, "commit", "-qam", "main")
    try:
        git(project, "merge", "--no-edit", "topic")
    except subprocess.CalledProcessError as err:
        assert err.returncode == 1
    assert git(project, "ls-files", "-u", "-z").count(b"\0") == 3
    (project / "unrelated.txt").write_text("untracked work\n")


def focus(proc, log):
    offset = log.stat().st_size

    def ready():
        send(proc, "FOCUS_PASTE_FIXTURE")
        with log.open("rb") as reader:
            reader.seek(offset)
            return b"PI_PASTE_EDITOR_READY" in reader.read()

    wait_for(ready, proc, "Composer unavailable", log)


def check(binary, worker, server, home):
    agent, project, profile = seed(home, server.server_port)
    name = "merge 目录.txt"
    merge_conflict(project, name)
    session = history(project, agent)
    db = profile / "native-review-comments.json"
    one = {
        "file": "src/ui.rs",
        "line": 8,
        "old": False,
        "hunk": 1,
        "text": "Rename the field",
        "at": 11,
    }
    two = {
        **one,
        "file": "src/work.rs",
        "text": "Handle empty input",
        "line": 2,
        "hunk": 0,
        "at": 12,
    }
    original = [one, two]
    other = {**one, "text": "Other project private note", "at": 13}
    key, outside = str(project), str(home / "other")
    db.write_text(json.dumps({key: original, outside: [other]}))

    # A real launch failure must leave the on-disk notes available for retry.
    with launch(
        binary, home / "missing-worker", project, agent, profile, home, session
    ) as (proc, log):
        target(proc, log, "Review send comments", click=True)
        target(proc, log, "Review send failed")
        assert json.loads(db.read_text())[key] == original
        assert not server.received

    # Delay only the start of the genuine worker so another window's on-disk edits
    # deterministically land after the click but before its RPC preflight response.
    launcher = home / "delayed-worker"
    started, release = home / "worker-started", home / "release-worker"
    launcher.write_text(f"""#!{sys.executable}
import os, sys, time
from pathlib import Path
if '--no-session' not in sys.argv and '--mode' in sys.argv:
    Path({str(started)!r}).touch()
    for attempt in range(500):
        if Path({str(release)!r}).exists(): break
        time.sleep(.04)
    else: sys.exit(3)
os.execv({str(worker)!r}, [{str(worker)!r}, *sys.argv[1:]])
""")
    launcher.chmod(0o755)
    with launch(binary, launcher, project, agent, profile, home, session) as (
        proc,
        log,
    ):
        focus(proc, log)
        draft = "Private unfinished draft"
        send(proc, "TYPE " + draft)
        target(proc, log, "Review send comments", click=True)
        wait_for(started.exists, proc, "Worker launch gate did not open", log)
        edited = {**one, "text": "Revised after send"}
        added = {**one, "at": 19, "text": "New note after send"}
        replacement = db.with_suffix(".tmp")
        replacement.write_text(
            json.dumps({key: [edited, two, added], outside: [other]})
        )
        os.replace(replacement, db)
        release.touch()

        def response(n):
            wait_for(
                lambda: f"REVIEW_RECEIPT_{n}" in session.read_text(),
                proc,
                "Missing real response " + str(n),
                log,
            )

        response(1)
        expected = "Please address these review comments:\n- src/ui.rs:8 hunk 2: Rename the field\n- src/work.rs:2 hunk 1: Handle empty input"
        assert server.received == [expected], server.received
        saved = {key: [edited, added], outside: [other]}
        wait_for(
            lambda: json.loads(db.read_text()) == saved,
            proc,
            "Wrong comments after acknowledgement",
            log,
        )
        target(proc, log, "Review send conflicts", click=True)
        response(2)
        assert (
            server.received[-1] == "Please resolve these git conflicts:\n- " + name
        ), server.received[-1]
        assert json.loads(db.read_text()) == saved
        focus(proc, log)
        send(proc, "ENTER")
        response(3)
        assert server.received[-1] == draft, server.received[-1]
        assert git(project, "ls-files", "-u", "-z").count(b"\0") == 3


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--worker", required=True, type=Path)
    args = parser.parse_args()
    if platform.system() != "Darwin":
        parser.error("Requires macOS CoreGraphics")
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        server.received = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory(prefix="pi-review-actions-") as temp:
                check(
                    args.binary.resolve(),
                    args.worker.resolve(),
                    server,
                    Path(temp).resolve(),
                )
        finally:
            server.shutdown()
    print(
        "PASS: failed launch retains comments, real worker acknowledges two notes, concurrent edits and other projects survive, conflict request contains only the unmerged path, original draft sends separately"
    )


if __name__ == "__main__":
    main()
