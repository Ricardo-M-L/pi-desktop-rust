"""Exercise Review line chips in a real composer, then reopen the local worker's saved reply."""

import argparse
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import tempfile
import threading

from capture import history
from models_resources import target
from paste_resources import file_digest, send
from review_actions import focus
from review_resources import git, wait_for
from rpc_turn import seed
from theme_studio import opened


FILE = "review files/合并 notes.txt"
LEFT, RIGHT = "左侧", "RIGHT"
RECEIPT = "PI_REVIEW_LINE_RECEIPT"


class Provider(BaseHTTPRequestHandler):
    reply = None

    def log_message(self, *args):
        pass

    def do_POST(self):
        if self.path != "/v1/chat/completions":
            return self.send_error(404)
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.requests.append(request)
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        reply = self.reply or ("PI_INLINE_LINE_RECEIPT" if len(self.server.requests) == 1 else RECEIPT)
        for delta, reason in [({"role": "assistant", "content": reply}, None), ({}, "stop")]:
            frame = {"id": "review-line", "object": "chat.completion.chunk", "created": 1,
                     "model": "scripted", "choices": [{"index": 0, "delta": delta, "finish_reason": reason}]}
            self.wfile.write(("data: " + json.dumps(frame) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")


def current(app, log, label, visible=True, click=False):
    """Only recognize a real control in the most recently drawn frame."""
    offset = log.stat().st_size
    if visible:
        send(app, "REVEAL " + label)
    expected = f"PI_TARGET_CURRENT {label} {str(visible).lower()}".encode()

    def observed():
        send(app, "TARGET_CURRENT " + label)
        with log.open("rb") as stream:
            stream.seek(offset)
            return expected in stream.read().splitlines()

    wait_for(observed, app, f"Expected {label} visible={visible}", log, 10)
    if click:
        send(app, "CLICK " + label)


def user_text(content):
    if isinstance(content, str):
        return content
    assert len(content) == 1 and content[0]["type"] == "text", content
    return content[0]["text"]


def last_user(messages):
    return user_text(next(row["content"] for row in reversed(messages) if row["role"] == "user"))


def seed_review(home, port):
    agent, project, profile = seed(home, port)
    path = project / FILE
    path.parent.mkdir()
    git(project, "init", "-q")
    path.write_text("unchanged\nremoved-only-line\ncommon anchor\nkeep end\n")
    git(project, "add", ".")
    git(project, "commit", "-qm", "Original reviewed lines")
    path.write_text("unchanged\ncommon anchor\nadded-only-line\nkeep end\n")
    return agent, project, profile


def fixture(home, port):
    agent, project, profile = seed_review(home, port)
    session = history(project, agent)
    other = session.with_name(session.name.replace("cf1cf8be", "90909090"))
    other.write_text(session.read_text().replace("cf1cf8be", "90909090").replace("Project evidence", "Other draft"))
    return agent, project, profile, session, other


def check(binary, worker, home, server, screenshot=None):
    agent, project, profile, session, other = fixture(home, server.server_port)
    other_bytes = other.read_bytes()
    args = (binary, home, project, agent, profile, session)
    options = {"PI_DESKTOP_RUNTIME": str(worker)}
    row = f"Review Unstaged {FILE}"
    new = f"Review line reference {FILE}:3 new"
    old = f"Review line reference {FILE}:2 old"
    remove_new = f"Remove line reference {FILE}:3"
    remove_old = f"Remove line reference {FILE}:2"
    remove_inline_new = f"Remove inline line reference {FILE}:3"
    expected = [f"{LEFT} @{FILE}:3 {RIGHT}", f"{LEFT} @{FILE}:2 {RIGHT}"]
    mode_file = profile / "native-review-comments.json"

    with opened(*args, env_overrides=options) as (app, log):
        target(app, log, "Review changes", click=True)
        target(app, log, "Review scope Git", click=True)
        current(app, log, row, click=True)
        current(app, log, new)
        focus(app, log)
        send(app, "TYPE " + LEFT + " " + RIGHT)
        for _ in RIGHT:
            send(app, "LEFT")
        current(app, log, new, click=True)
        current(app, log, remove_new)
        if screenshot:
            from settings_navigation import capture_window
            capture_window(app, log, screenshot)
        current(app, log, remove_inline_new, click=True)
        current(app, log, remove_new, False)
        current(app, log, remove_inline_new, False)
        focus(app, log)
        send(app, "END")
        for _ in RIGHT:
            send(app, "LEFT")
        current(app, log, new, click=True)
        current(app, log, remove_new)
        focus(app, log)
        send(app, "ENTER")
        wait_for(lambda: "PI_INLINE_LINE_RECEIPT" in session.read_text(),
                 app, "Inline selection did not reach the real worker", log, 30)
        assert len(server.requests) == 1 and last_user(server.requests[0]["messages"]) == expected[0]
        current(app, log, remove_new, False)
        target(app, log, "Review diff mode", click=True)
        wait_for(lambda: mode_file.exists() and json.loads(mode_file.read_text()).get("_reviewDiffMode") == "split",
                 app, "Split diff mode was not saved", log)

        focus(app, log)
        send(app, "TYPE " + LEFT + " " + RIGHT)
        for _ in RIGHT:
            send(app, "LEFT")
        current(app, log, old, click=True)
        current(app, log, remove_old)
        current(app, log, "Session row Other draft", click=True)
        current(app, log, remove_old, False)
        current(app, log, "Session row Project evidence", click=True)
        current(app, log, remove_old)
        focus(app, log)
        send(app, "ENTER")
        wait_for(lambda: RECEIPT in session.read_text(), app, "Worker did not save the receipt", log, 30)
        assert [last_user(req["messages"]) for req in server.requests] == expected
        current(app, log, "Review line receipt")
        current(app, log, remove_old, False)

    with opened(*args, env_overrides=options) as (app, log):
        current(app, log, "Review line receipt")
        messages = [record["message"] for line in session.read_text().splitlines()
                    if (record := json.loads(line)).get("type") == "message"]
        assert [user_text(msg["content"]) for msg in messages if msg["role"] == "user"][-2:] == expected
        assert user_text(messages[-1]["content"]) == RECEIPT
        assert other.read_bytes() == other_bytes
        assert len(server.requests) == 2

    return {"inline_added": 3, "split_removed": 2, "removed_first_chip": True, "inline_remove_button": True,
            "draft_after_session_switch": True, "provider_user_text": expected,
            "local_model_requests": 2, "reopened_reply": RECEIPT,
            "binary_sha256": file_digest(binary), "worker_sha256": file_digest(worker)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--screenshot", type=Path, help="Save the isolated window with its inline chip visible")
    args = parser.parse_args()
    with ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        server.requests = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory(prefix="pi-review-line-") as tmp:
                print(json.dumps(check(args.binary.resolve(), args.worker.resolve(), Path(tmp).resolve(), server, args.screenshot),
                                 ensure_ascii=False, indent=2))
        finally:
            server.shutdown()


if __name__ == "__main__":
    main()
