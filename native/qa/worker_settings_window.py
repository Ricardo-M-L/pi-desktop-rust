"""Verify the shared Runtime/General worker controls in two launches of an isolated macOS app."""
import argparse
import json
import os
from pathlib import Path
import platform
import tempfile
import time

from capture import history
from paste_resources import file_digest, send
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened

MAXIMUM = "maxSessionWorkers"
IDLE = "sessionWorkerIdleTimeoutMinutes"
SAVE = "Workers Save"


def read(path):
    return json.loads(path.read_text())


def write(path, obj):
    temporary = path.with_suffix(".qa-tmp")
    temporary.write_text(json.dumps(obj))
    os.replace(temporary, path)


def idle(proc, log, value):
    current(proc, log, "Workers idle minutes", click=True)
    for command in ("SELECT_ALL", f"TYPE {value}", "ENTER"):
        send(proc, command)


def page(proc, log, name):
    current(proc, log, f"Settings {name}", click=True)
    current(proc, log, "Workers presets")


def preset(proc, log, value):
    # A restored window can still be animating its layout. Wait until the menu
    # anchor stays in the same position before sending a real pointer click.
    current(proc, log, "Workers presets")
    previous, since = None, 0
    offset = log.stat().st_size
    def stable():
        nonlocal previous, since, offset
        send(proc, "TARGET Workers presets")
        with log.open("rb") as stream:
            stream.seek(offset)
            lines = stream.readlines()
            offset = stream.tell()
        for line in lines:
            if line.startswith(b"PI_TARGET Workers presets "):
                point = line.split()[-2:]
                if point != previous:
                    previous, since = point, time.monotonic()
                elif time.monotonic() - since >= .15:
                    return True
        return False
    wait_for(stable, proc, "Worker presets menu did not settle", log)
    current(proc, log, "Workers presets", click=True)
    current(proc, log, f"Workers preset {value}", click=True)


def probe_reopened_controls(proc, log):
    # These positive and negative dirty-state transitions establish both restored values through
    # the actual controls. Merely finding a button or rereading the file cannot prove either one.
    current(proc, log, SAVE, False)
    preset(proc, log, 8)
    current(proc, log, SAVE)
    preset(proc, log, 12)
    current(proc, log, SAVE, False)
    idle(proc, log, 1)
    current(proc, log, SAVE)
    idle(proc, log, 0)
    current(proc, log, SAVE, False)


def close_window(proc):
    send(proc, "WINDOW_CLOSE")
    assert proc.wait(timeout=8) == 0


def run(binary, worker, home):
    agent, project, profile = seed(home, 1)
    session = history(project, agent)
    config = profile / "pi-desktop.json"
    unknown = {"existing": [False, {"nested": 7}]}
    write(config, {**read(config), MAXIMUM: "6", IDLE: "15", "workerQaUnrelated": unknown})
    agent_hash = file_digest(agent / "settings.json")
    args = (binary, home, project, agent, profile, session)
    env = {"PI_DESKTOP_RUNTIME": str(worker)}
    with opened(*args, env_overrides=env) as (proc, log):
        current(proc, log, "Settings", click=True)
        page(proc, log, "Runtime")
        preset(proc, log, 12)
        current(proc, log, SAVE)
        idle(proc, log, 0)
        current(proc, log, SAVE)
        before = read(config)
        assert (before[MAXIMUM], before[IDLE]) == ("6", "15") and before["workerQaUnrelated"] == unknown
        concurrent = {"existing": unknown["existing"], "addedDuringEdit": "preserved"}
        write(config, {**before, "workerQaUnrelated": concurrent})
        page(proc, log, "General")
        current(proc, log, SAVE, click=True)
        wait_for(lambda: (read(config)[MAXIMUM], read(config)[IDLE]) == (12, 0),
                 proc, "Runtime draft did not save from General", log, 8)
        saved = read(config)
        assert saved["workerQaUnrelated"] == concurrent
        assert all(saved[k] == v for k,v in before.items() if k not in (MAXIMUM, IDLE, "workerQaUnrelated"))
        current(proc, log, SAVE, False)
        close_window(proc)
    with opened(*args, env_overrides=env) as (proc, log):
        current(proc, log, "Settings", click=True)
        current(proc, log, "Settings page general")
        probe_reopened_controls(proc, log)
        page(proc, log, "Runtime")
        probe_reopened_controls(proc, log)
        close_window(proc)
    final = read(config)
    assert (final[MAXIMUM], final[IDLE], final["workerQaUnrelated"]) == (12, 0, concurrent)
    assert file_digest(agent / "settings.json") == agent_hash
    return {"first_open": "Runtime", "initial_desktop_values": {MAXIMUM: "6", IDLE: "15"},
            "saved_from": "General", "saved_desktop_values": {MAXIMUM: 12, IDLE: 0},
            "restart_probes": {page: {"presets": [8, 12], "idle_minutes": [1, 0],
                "dirty_after_each": [True, False, True, False]} for page in ["General", "Runtime"]},
            "concurrent_unrelated_setting_retained": True, "agent_settings_unchanged": True,
            "clean_window_closes": 2, "binary_sha256": file_digest(binary),
            "worker_sha256": file_digest(worker), "host": platform.platform()}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    with tempfile.TemporaryDirectory(prefix="pi-worker-settings-qa-") as tmp:
        print(json.dumps(run(args.binary.resolve(), args.worker.resolve(), Path(tmp).resolve()), indent=2))
