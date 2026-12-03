"""Measure repeated keyboard navigation in the real macOS apps on the same saved chat."""
import argparse
from contextlib import contextmanager
import json
from pathlib import Path
import statistics
import tempfile
import time

from background_jobs_resources import screen_locked
from context_window import setup
from navigation import electron, nav
from paste_resources import sample, send
from resources import window
from review_resources import wait_for
from theme_studio import opened


@contextmanager
def controls(kind, home, desktop, worker):
    agent, project, profile, session = setup(home, 1000, "en")
    if kind == "electron":
        (home / "session-path").write_text(str(session))
        with electron(home, agent) as reference:
            ref = reference.command
            ref("workspace")
            yield ref("pid"), reference.proc, reference.log, lambda: ref("exercise")
        return
    with opened(desktop, home, project, agent, profile, None,
                env_overrides={"PI_DESKTOP_RUNTIME": str(worker),"PI_DESKTOP_QA_WATCH_KEYBOARD":"1"}) as (proc, log):
        nav(proc, log, overlay=None, session=str(session), workers=0)
        def after(command, expected):
            with log.open("rb") as reader:
                reader.seek(0,2)
                send(proc,command)
                deadline=time.monotonic()+6
                while proc.poll() is None and time.monotonic()<deadline:
                    start=reader.tell()
                    row=reader.readline()
                    if not row.endswith(b"\n"):
                        reader.seek(start)
                        time.sleep(.005)
                    elif row.startswith(b"PI_NAV_FRAME ") and json.loads(row[13:])==expected:
                        return
                raise RuntimeError(f"Missing painted navigation state {expected}")
        def exercise():
            after("KEY Meta+K",["palette","","settings"])
            after("TYPE status",["palette","status","panel-run"])
            after("KEY Enter",["workspace","","run"])
        yield proc.pid, proc, log, exercise


def benchmark(args):
    results = []
    for pair in range(args.pairs):
        order = ("electron", "native") if pair % 2 == 0 else ("native", "electron")
        for kind in order:
            with tempfile.TemporaryDirectory(prefix="pi-navigation-perf-") as tmp:
                with controls(kind, Path(tmp).resolve(), args.desktop, args.worker) as (pid, proc, log, exercise):
                    bounds = wait_for(lambda: window(pid), proc, "Missing desktop window", log)
                    exercise()
                    time.sleep(1.5)
                    def repeat():
                        for _ in range(4):
                            exercise()
                            time.sleep(.12)
                    _, observation = sample(pid, repeat, args.seconds)
                    results.append(dict(pair=pair+1, client=kind, bounds=bounds,
                                        screenLocked=screen_locked(), **observation))
    keys = ("cpu_percent_one_core_including_reaped", "median_footprint_mib",
            "peak_sampled_footprint_mib", "visible_reply_s")
    medians = {kind: {k: round(statistics.median(r[k] for r in results if r["client"] == kind), 3)
                      for k in keys} for kind in ("native", "electron")}
    return dict(pairs=args.pairs, seconds=args.seconds, displayedContextMessages=1007,
                operation="Open the palette, search status, and activate Run four times after one warm-up.",
                observation="Rust reports visible state transitions during normal frames, with pointer-target tracking disabled. Electron waits for the search input, matching option, and active Run panel. Only keyboard input drives the measured windows.",
                counter="Process-tree physical footprint and Mach-corrected endpoint CPU including reaped children.",
                medians=medians, runs=results)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    for name in ("desktop", "worker"):
        parser.add_argument(name, type=lambda value: Path(value).resolve())
    parser.add_argument("--pairs", type=int, default=5)
    parser.add_argument("--seconds", type=int, default=8)
    print(json.dumps(benchmark(parser.parse_args()), indent=2))
