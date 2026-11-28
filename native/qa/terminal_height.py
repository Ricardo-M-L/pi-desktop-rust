"""Resize a real Electron drawer, import it into Rust, resize once, then relaunch."""

import argparse
import json
import re
import subprocess
import tempfile
import time
from pathlib import Path

from capture import history
from paste_resources import file_digest, send
from review_resources import wait_for
from rpc_turn import fixture_env, seed
from theme_studio import opened
from worker_settings_window import close_window

from resources import ROOT, window


def point(proc, log, label):
    start = log.stat().st_size
    prefix = "PI_TARGET " + label + " "

    def read():
        send(proc, "TARGET " + label)
        with log.open() as data:
            data.seek(start)
            for line in data:
                if line.startswith(prefix):
                    return [float(v) for v in line[len(prefix) :].split()]
        return None

    return wait_for(read, proc, "Missing drawer control " + label, log)


def read_pty_size(app, log, dimensions):
    def read():
        if dimensions.is_file():
            match = re.fullmatch(r"(\d+) (\d+)\s*", dimensions.read_text())
            if match:
                return {"rows": int(match[1]), "columns": int(match[2])}

    result = wait_for(read, app, "PTY dimensions unavailable", log)
    dimensions.unlink()
    return result


def launch(binary, worker, home, profile, project, agent, *, drag=False):
    path = profile / "native-pane-layout.json"
    session = history(project, agent)
    with opened(
        binary,
        home,
        project,
        agent,
        profile,
        session,
        env_overrides={"PI_DESKTOP_RUNTIME": str(worker), "SHELL": "/bin/sh"},
    ) as (app, log):
        send(app, "TERMINAL stty size > drawer-rows")
        dimensions = project / "drawer-rows"
        grid = read_pty_size(app, log, dimensions)
        after_drag = None
        grip = "Resize terminal drawer"
        before = point(app, log, grip)
        latest = None
        since = time.monotonic()

        def settled_bounds():
            nonlocal latest, since
            current = window(app.pid)
            if not current or current != latest:
                latest, since = current, time.monotonic()
                return None
            return dict(current) if time.monotonic() - since >= 0.5 else None

        bounds = wait_for(settled_bounds, app, "Window geometry did not settle", log)
        if drag:
            sibling = json.loads(path.read_text()) if path.exists() else {}
            sibling["independentFixtureField"] = {"kept": True}
            path.write_text(json.dumps(sibling))
            destination = point(app, log, "Terminal pane 1")
            send(app, "DRAG " + grip + "\tTerminal pane 1")

            def persisted():
                if not path.exists():
                    return None
                data = json.loads(path.read_text())
                height = data.get("terminalHeight")
                return height if isinstance(height, int) and height <= 300 else None

            height = wait_for(persisted, app, "Dragged height was not persisted", log)
            after = point(app, log, grip)
            send(app, "CLICK Terminal pane 1")
            send(app, "TYPE stty size > drawer-rows")
            send(app, "ENTER")
            after_drag = read_pty_size(app, log, dimensions)
            assert (
                abs(after[1] - before[1] - (destination[1] - before[1])) <= 4
                or height == 120
            ), (before, destination, after, height)
        else:
            height = None
            after = before
        close_window(app)
    layout = json.loads(path.read_text())
    if height is not None:
        assert layout["terminalHeight"] == height
    return {
        "grip_before": before,
        "grip_after": after,
        "pty_rows": grid["rows"],
        "pty_columns": grid["columns"],
        "grid_after_drag": after_drag,
        "outer": bounds,
        "saved_height": layout["terminalHeight"],
        "saved_sidebar_width": layout["sidebarWidth"],
    }


def run(binary, worker, home, baseline=False):
    agent, project, profile = seed(home, 1)
    config = profile / "pi-desktop.json"
    info = json.loads(config.read_text())
    info["windowBounds"] = {"x": 90, "y": 90, "width": 1280, "height": 900}
    config.write_text(json.dumps(info))
    if baseline:
        ref = {"defaultHeight": 280, "savedHeight": 280}
    else:
        env = dict(
            fixture_env(agent),
            HOME=str(home),
            XDG_CONFIG_HOME=str(home / ".config"),
            SHELL="/bin/sh",
        )
        def reference(*arguments):
            # Electron persists the last window on exit. Give every original
            # and native launch in this fixture identical window bounds.
            settings = json.loads(config.read_text())
            settings["windowBounds"] = {"x": 90, "y": 90, "width": 1280, "height": 900}
            config.write_text(json.dumps(settings))
            original = subprocess.run(
                ["node", ROOT / "native/qa/terminal_height_reference.cjs", home, *arguments],
                cwd=ROOT, env=env, capture_output=True, text=True, timeout=60,
            )
            if original.returncode:
                raise RuntimeError(original.stderr[-2000:])
            return json.loads(original.stdout)

        ref = reference()
        ref["reopenedCustom"] = reference("--reopen")
    old = profile / "Local Storage/leveldb"

    def files():
        return (
            {p.name: file_digest(p) for p in old.iterdir() if p.is_file()}
            if old.is_dir()
            else {}
        )

    # Electron may save a last window position when it closes. Use the same test
    # frame for both native profiles so physical divider positions are comparable.
    info = json.loads(config.read_text())
    info["windowBounds"] = {"x": 90, "y": 90, "width": 1280, "height": 900}
    config.write_text(json.dumps(info))
    snapshot = files()
    assert baseline or snapshot
    first = launch(binary, worker, home, profile, project, agent)
    assert first["saved_height"] == ref["savedHeight"], (first, ref)
    assert first["saved_sidebar_width"] == (260 if baseline else ref["sidebarWidth"])
    assert files() == snapshot
    if baseline:
        return first
    second = launch(binary, worker, home, profile, project, agent, drag=True)
    third = launch(binary, worker, home, profile, project, agent)
    assert third["outer"] == second["outer"] == first["outer"], (first, second, third)
    assert second["saved_height"] == third["saved_height"] < first["saved_height"]
    assert abs(third["grip_before"][1] - second["grip_after"][1]) <= 1
    assert (
        third["pty_rows"] < first["pty_rows"]
        and third["pty_columns"] == first["pty_columns"]
    )
    assert json.loads((profile / "native-pane-layout.json").read_text())[
        "independentFixtureField"
    ] == {"kept": True}
    assert files() == snapshot
    # All source-profile integrity checks precede these intentional Electron writes.
    ref["sameDrag"] = reference("--resize-to", str(third["saved_height"]))
    ref["reopenedAfterDrag"] = reference("--reopen")
    def initial_grid(run):
        return {"rows": run["pty_rows"], "columns": run["pty_columns"]}

    assert initial_grid(first) == ref["reopenedCustom"]["grid"], (first, ref)
    assert initial_grid(second) == ref["sameDrag"]["initial"], (second, ref)
    assert second["grid_after_drag"] == ref["sameDrag"]["grid"], (second, ref)
    assert initial_grid(third) == ref["reopenedAfterDrag"]["grid"], (third, ref)
    return {
        "upstream": ref,
        "imported": first,
        "resized": second,
        "reopened": third,
        "original_leveldb_files_unchanged": len(snapshot),
        "sibling_field_preserved": True,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--worker", type=Path, required=True)
    args = parser.parse_args()
    binary = args.binary.resolve()
    worker = args.worker.resolve()
    with tempfile.TemporaryDirectory(prefix="pi-default-height-") as tmp:
        default = run(binary, worker, Path(tmp), True)
    with tempfile.TemporaryDirectory(prefix="pi-imported-height-") as tmp:
        measured = run(binary, worker, Path(tmp))
    assert (
        abs(
            default["grip_before"][1]
            - measured["imported"]["grip_before"][1]
            - (measured["upstream"]["savedHeight"] - 280)
        )
        <= 1
    )
    assert {"rows": default["pty_rows"], "columns": default["pty_columns"]} == measured["upstream"]["defaultGrid"]
    print(
        json.dumps(
            {
                "binary_sha256": file_digest(binary),
                "native_default": default,
                **measured,
            },
            indent=2,
        )
    )
