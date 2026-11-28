"""Compare a real Review gutter insertion, inline removal and worker send on the same Mac display."""
import argparse
from http.server import ThreadingHTTPServer
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import threading
import time

from paste_resources import file_digest, sample, send
from resources import ROOT, window
from review_actions import focus
from review_line_reference import FILE, LEFT, RIGHT, RECEIPT, Provider, current, last_user, seed_review, user_text
from review_multifile_resources import METRICS, display, native_geometry, reference, set_window
from review_resources import REFERENCE, git, record_display_state, wait_for
from theme_studio import opened

EXPECTED = f"{LEFT} @{FILE}:3 {RIGHT}"
GUTTER = f"Review line reference {FILE}:3 new"
REMOVE = f"Remove inline line reference {FILE}:3"


class SingleReply(Provider):
    reply = RECEIPT


def before_right(app):
    for _ in RIGHT:
        send(app, "LEFT")


def drive_native(app, log):
    send(app, f"TYPE {LEFT} {RIGHT}")
    before_right(app)
    current(app, log, GUTTER, click=True)
    current(app, log, REMOVE, click=True)
    current(app, log, REMOVE, False)
    focus(app, log)
    send(app, "END")
    before_right(app)
    current(app, log, GUTTER, click=True)
    current(app, log, REMOVE)
    send(app, "ENTER")
    current(app, log, "Review line receipt")


def saved_turn(agent):
    matches = []
    for path in (agent / "sessions").rglob("*.jsonl"):
        messages = [record["message"] for line in path.read_bytes().splitlines()
                    if (record := json.loads(line)).get("type") == "message"]
        users = [user_text(m["content"]) for m in messages if m["role"] == "user"]
        replies = [user_text(m["content"]) for m in messages if m["role"] == "assistant"]
        if users or replies:
            matches.append((users, replies))
    assert matches == [([EXPECTED], [RECEIPT])], matches


def run(app_name, home, server, binary, worker, geometry, seconds, settle, warmup):
    server.requests = []
    agent, project, profile = seed_review(home, server.server_port)
    set_window(profile, geometry)
    before_index = git(project, "ls-files", "--stage", "-z")
    before_file = file_digest(project / FILE)

    def measure(app, log, action):
        screen = display(geometry)

        def exact_geometry():
            actual = window(app.pid)
            return actual == geometry and display(actual) == screen

        wait_for(exact_geometry, app, f"{app_name} window did not reach {geometry}", log, 8)
        time.sleep(warmup)
        assert exact_geometry() and not server.requests
        _, active = sample(app.pid, action, seconds)
        assert exact_geometry()
        assert [last_user(request["messages"]) for request in server.requests] == [EXPECTED]
        _, idle = sample(app.pid, lambda: None, settle)
        idle.pop("visible_reply_s")
        assert exact_geometry()
        saved_turn(agent)
        assert before_index == git(project, "ls-files", "--stage", "-z")
        assert before_file == file_digest(project / FILE)
        return {"app": app_name, "display": screen, "outer_window": geometry,
                "visible_reply": RECEIPT, "provider_text": EXPECTED, "saved_turn_exact": True,
                "provider_request_count": len(server.requests), "unchanged_worktree_file_sha256": before_file,
                "active": active, "settled": idle}

    if app_name == "electron":
        with reference(home, agent, profile, project, "electron_review_line_reference.cjs") as (app, log, act):
            return measure(app, log, lambda: act("run"))
    env = {"PI_DESKTOP_RUNTIME": str(worker), "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
    with opened(binary, home, project, agent, profile, None, env_overrides=env) as (app, log):
        current(app, log, "Review changes", click=True)
        current(app, log, "Review scope Git", click=True)
        current(app, log, f"Review Unstaged {FILE}", click=True)
        current(app, log, GUTTER)
        focus(app, log)
        return measure(app, log, lambda: drive_native(app, log))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--source-receipt", type=Path, required=True)
    parser.add_argument("--app", choices=["rust", "electron", "both"], default="both")
    parser.add_argument("--bounds", type=int, nargs=4, metavar=("X", "Y", "WIDTH", "HEIGHT"))
    parser.add_argument("--seconds", type=float, default=9)
    parser.add_argument("--settle", type=float, default=3)
    parser.add_argument("--warmup", type=float, default=3)
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if platform.system() != "Darwin" or min(args.seconds, args.settle, args.pairs) <= 0 or args.warmup < 0:
        parser.error("Requires macOS, positive sample windows and at least one run")
    binary, worker = args.binary.resolve(), args.worker.resolve()
    receipt = json.loads(args.source_receipt.read_text())
    revision = subprocess.check_output(["git", "rev-parse", args.revision + "^{commit}"], cwd=ROOT, text=True).strip()
    tree = subprocess.check_output(["git", "rev-parse", revision + ":native/desktop"], cwd=ROOT, text=True).strip()
    assert (revision, tree) == (receipt["desktop_revision"], receipt["desktop_tree"])
    assert file_digest(binary) == receipt["binary_sha256"]
    assert file_digest(worker) == receipt["worker_sha256"]
    geometry = dict(zip(("X","Y","Width","Height"), args.bounds)) if args.bounds else native_geometry(binary, worker)
    report = {"reference": REFERENCE, "native_source": revision, "native_desktop_tree": tree,
              "native_binary_sha256": receipt["binary_sha256"], "native_worker_sha256": receipt["worker_sha256"],
              "reference_main_sha256": file_digest(ROOT / "out/main/index.js"),
              "reference_worker_sha256": file_digest(ROOT / "out/main/worker.mjs"),
              "reference_renderer_sha256": {path.name: file_digest(path) for path in sorted((ROOT / "out/renderer/assets").glob("index-*.js"))},
              "host": platform.platform(), "target_outer_geometry": geometry, "warmup_s": args.warmup,
              "active_s": args.seconds, "settle_s": args.settle, "sample_interval_s": .25,
              "boundary": "Fresh isolated profiles, same Git patch, empty chat, Review new-line gutter visible before timing. Type text, move five places left, click +, click the inline ×, refocus, return to the same caret, click +, Enter and observe the local worker reply. Both endpoints include remaining idle time until the fixed deadline. The subsequent settled window is sampled separately. Startup, initial Git and panel load, controller, provider and filesystem verification are outside the boundary.",
              "method": "CPU includes surviving descendants and already reaped children. RSS can count shared pages multiple times. Physical footprint and RSS are sampled every 250 ms. Driver waits differ between CDP and native egui. Both windows must match the same exact outer frame and physical screen before, during and after collection.",
              "runs": []}
    args.output.parent.mkdir(parents=True, exist_ok=True)

    def save():
        args.output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n")

    with ThreadingHTTPServer(("127.0.0.1", 0), SingleReply) as server:
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            for pair in range(args.pairs):
                apps = (("electron", "rust") if pair % 2 == 0 else ("rust", "electron")) if args.app == "both" else [args.app]
                for app in apps:
                    with tempfile.TemporaryDirectory(prefix="pi-review-line-resources-") as directory:
                        result = run(app, Path(directory).resolve(), server, binary, worker, geometry,
                                     args.seconds, args.settle, args.warmup)
                    report["runs"].append(result)
                    save()
                    print(app, result["active"]["visible_reply_s"], result["active"]["cpu_seconds_including_reaped"], flush=True)
        finally:
            server.shutdown()
    assert len({json.dumps(row["display"],sort_keys=True) for row in report["runs"]}) == 1
    medians = {}
    for app in sorted({row["app"] for row in report["runs"]}):
        rows = [row for row in report["runs"] if row["app"] == app]
        medians[app] = {}
        for phase in ["active", "settled"]:
            metrics = METRICS + (("visible_reply_s",) if phase == "active" else ())
            medians[app][phase] = {key: statistics.median(row[phase][key] for row in rows) for key in metrics}
    report["medians"] = medians
    save()
    record_display_state(args.output)


if __name__ == "__main__":
    main()
