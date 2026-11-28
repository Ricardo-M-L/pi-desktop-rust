"""Check saved macOS window geometry, normal relaunch and wheel scrolling using a real Rust GUI."""
import argparse
import json
from pathlib import Path
import platform
import tempfile
import time

from models_resources import target
from paste_resources import file_digest, send
from resources import window
from review_multifile_resources import ROWS, display, fixture, native_input, set_window
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


def screens():
    import Quartz as q
    err, active, count = q.CGGetActiveDisplayList(16, None, None)
    assert err == 0 and count
    primary = q.CGMainDisplayID()
    other = next((d for d in active if d != primary), primary)
    return q.CGDisplayBounds(primary), q.CGDisplayBounds(other)


def check_bounds(app, log, expected):
    def ready():
        bounds = window(app.pid)
        return bounds if bounds == expected else None
    return wait_for(ready, app, f"CoreGraphics did not report {expected}", log, 8)


def close_window(app):
    send(app, "WINDOW_CLOSE")
    assert app.wait(timeout=8) == 0


def visible(app, log, name):
    offset = log.stat().st_size
    prefix = f"PI_TARGET_CURRENT {name} ".encode()
    send(app, "TARGET_CURRENT " + name)
    def response():
        with log.open("rb") as src:
            src.seek(offset)
            for line in src.read().splitlines():
                if line.startswith(prefix):
                    return line[len(prefix):]
        return None
    return wait_for(response, app, f"Missing visibility result for {name}", log, 3) == b"true"


def wheel_scroll(app, log):
    actions = native_input(app, log)
    actions("open")
    actions("bulk", visible=True)
    first = f"Review Staged {ROWS[0][1]} line +{ROWS[0][2]}"
    last = f"Review Unstaged {ROWS[-1][1]} line +{ROWS[-1][2]}"
    actions("verify", scope=ROWS[0][0], name=ROWS[0][1], marker=ROWS[0][2], visible=True)
    assert not visible(app, log, last), "A short window must clip the final expanded line"
    anchors = [f"Review {side} {name}" for side, name, _ in ROWS]
    anchors.extend(f"Review {side} {name} line +{marker}" for side, name, marker in ROWS)
    def scroll_to(label, amount):
        for step in range(1, 13):
            anchor = next((a for a in anchors if visible(app, log, a)), None)
            assert anchor, "No visible diff content under pointer"
            send(app, f"WHEEL_AT {anchor}\t{amount}")
            time.sleep(.16)
            if visible(app, log, label):
                return step
        raise AssertionError(f"Wheel scrolling did not reveal {label}")
    down = scroll_to(last, -130)
    assert not visible(app, log, first), "Scrolling to the last diff should clip the first line"
    return {"downward_wheel_events": down, "upward_wheel_events": scroll_to(first, 150),
            "last_marker": last, "first_marker": first}


def check(binary, worker, home):
    agent, project, profile = seed(home, 1)
    fixture(project)
    first, second = screens()
    original = {"X": int(first.origin.x + 85), "Y": int(first.origin.y + 73), "Width": 1200, "Height": 680}
    moved = {**original, "X": int(second.origin.x + 136), "Y": int(second.origin.y + 92)}
    resized = {**moved, "Width": moved["Width"] + 52, "Height": moved["Height"] + 20}
    final = {**resized, "X": resized["X"] + 13, "Y": resized["Y"] + 7}
    set_window(profile, original)
    path = profile / "pi-desktop.json"
    config = json.loads(path.read_text())
    sentinel = {"untouched": 7409}
    config["qaUnrelatedGeometry"] = sentinel
    path.write_text(json.dumps(config))
    env = {"PI_DESKTOP_RUNTIME": str(worker)}
    def on_disk(bounds):
        data = json.loads(path.read_text())
        assert data["qaUnrelatedGeometry"] == sentinel
        return data["windowBounds"] == {k.lower(): v for k, v in bounds.items()}
    def launch():
        return opened(binary, home, project, agent, profile, None, env_overrides=env)
    with launch() as (app, log):
        check_bounds(app, log, original)
        target(app, log, "Review changes")
        send(app, f"WINDOW_MOVE {moved['X']} {moved['Y']}")
        check_bounds(app, log, moved)
        send(app, "WINDOW_RESIZE_BY 52 20")
        check_bounds(app, log, resized)
        wait_for(lambda: on_disk(resized), app, "Normal resize was not saved", log, 5)
        close_window(app)
    with launch() as (app, log):
        check_bounds(app, log, resized)
        wheel = wheel_scroll(app, log)
        started = time.monotonic()
        send(app, f"WINDOW_MOVE {final['X']} {final['Y']}")
        check_bounds(app, log, final)
        close_window(app)
        close_seconds = time.monotonic() - started
        assert on_disk(final), "Closing the real window did not persist the last move"
    with launch() as (app, log):
        check_bounds(app, log, final)
        close_window(app)
    return {"legacy_outer_bounds": original, "moved_outer_bounds": moved, "resized_and_reopened": resized,
            "final_move_reopened": final, "first_display": display(original), "final_display": display(final),
            "move_to_normal_quit_seconds": round(close_seconds, 4), "unrelated_setting_preserved": True,
            "wheel_scroll": wheel}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--source-manifest", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if platform.system() != "Darwin":
        parser.error("Requires macOS CoreGraphics and a GUI built with qa-input")
    binary, worker = args.binary.resolve(), args.worker.resolve()
    manifest = json.loads(args.source_manifest.read_text())
    assert manifest["binary_sha256"] == file_digest(binary)
    with tempfile.TemporaryDirectory(prefix="pi-window-position-") as tmp:
        result = check(binary, worker, Path(tmp).resolve())
    report = {"source": manifest, "worker_sha256": file_digest(worker), "host": platform.platform(),
              "evidence": result, "method": "Normal OS viewport operations move and resize the launched app. CoreGraphics independently measures each outer window. The driver reads the isolated JSON after debouncing and closes each window through its normal shutdown path. Wheel events enter the egui pointer input path. No moving or resizing takes place during the separate performance measurement."}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    print("Passed move, resize, save, two relaunches and wheel scroll", result, flush=True)


if __name__ == "__main__":
    main()
