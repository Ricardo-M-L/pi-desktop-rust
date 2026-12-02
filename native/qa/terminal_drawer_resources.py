"""Measure the integrated terminals on one physical display with a verified real PTY."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import json
import os
from pathlib import Path
import platform
import shutil
import signal
import statistics
import subprocess
import tempfile
import time

from models_resources import target
from paste_resources import file_digest, reference_line, sample, send
from resources import ROOT, processes, window
from review_multifile_resources import display, METRICS, native_geometry, set_window
from review_resources import REFERENCE, record_display_state, wait_for
from rpc_turn import fixture_env, seed
from settings_navigation import position
from theme_studio import opened

WORKLOAD = ROOT / "native/qa/terminal_workload.py"
COMMAND = "/usr/bin/python3 terminal_display.py"
DRIVER = ROOT / "native/qa/terminal_drawer_reference.cjs"
WRAPPER = """import json, os
from pathlib import Path
from terminal_workload import main
assert all(os.isatty(fd) for fd in (0, 1, 2))
columns, rows = os.get_terminal_size(1)
receipt = {"columns":columns,"rows":rows,"isatty":True,"pid":os.getpid(),"parent_pid":os.getppid()}
Path("pty-grid.tmp").write_text(json.dumps(receipt))
os.replace("pty-grid.tmp", "pty-grid.json")
main(rows_per_batch=int(Path("batch-size").read_text()))
cols, rows = os.get_terminal_size(1)
Path("pty-grid-final.json").write_text(json.dumps({"columns":cols,"rows":rows}))
"""


@contextmanager
def native(binary, worker, home, agent, profile, project, marker):
    with opened(
        binary,
        home,
        project,
        agent,
        profile,
        None,
        env_overrides={"PI_DESKTOP_RUNTIME": str(worker), "SHELL": "/bin/bash"},
    ) as (proc, log):
        target(proc, log, "New session", click=True)
        def visible_pane():
            start = log.stat().st_size

            def visible():
                send(proc, "TERMINAL_STATUS " + marker)
                with log.open("rb") as file:
                    file.seek(start)
                    for line in file:
                        if line.startswith(b"PI_TERMINAL_STATE "):
                            state = json.loads(line.split(b" ", 1)[1])
                            for pane in state["panes"]:
                                if state["needle"] == marker and pane["visibleText"]:
                                    return pane
                return False

            return wait_for(
                visible, proc, "Final marker left the native terminal view", log, 4
            )

        def run():
            send(proc, "TERMINAL " + COMMAND)
            wait_for((project / "native-qa-terminal.done").is_file, proc,
                     "Native terminal child did not finish", log, 15)
            visible_pane()

        def verify():
            pane = visible_pane()
            return {
                "pane": pane["geometry"],
                "retained_history_rows": pane.get("historyRows"),
                "resize_handle_window_points": position(
                    proc, log, "Resize terminal drawer"
                ),
            }

        yield proc, log, run, verify


@contextmanager
def electron(home, agent, profile, project, marker):
    binary = ROOT / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron"
    env = dict(
        fixture_env(agent),
        HOME=str(home),
        XDG_CONFIG_HOME=str(home / ".config"),
        SHELL="/bin/bash",
    )
    log = home / "electron.log"
    with log.open("w") as sink:
        proc = subprocess.Popen(
            [
                binary,
                ROOT / "out/main/index.js",
                "--user-data-dir=" + str(profile),
                "--lang=en-US",
                "--remote-debugging-address=127.0.0.1",
                "--remote-debugging-port=0",
            ],
            cwd=project,
            env=env,
            stdout=sink,
            stderr=sink,
            start_new_session=True,
        )
        try:
            wait_for(lambda: window(proc.pid), proc, "Upstream window missing", log)
            with subprocess.Popen(
                ["node", DRIVER, profile, marker],
                cwd=ROOT,
                env=env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=sink,
                text=True,
            ) as driver:
                try:
                    reference_line(driver, "READY", log)

                    def run():
                        send(driver, COMMAND)
                        reference_line(driver, "RENDERED", log)

                    def verify():
                        send(driver, "VERIFY")
                        reference_line(driver, "VERIFIED", log)
                        return json.loads(
                            (profile / "measured-drawer.json").read_text()
                        )

                    yield proc, log, run, verify
                    send(driver, "FINISH")
                    reference_line(driver, "CLOSED", log)
                finally:
                    if driver.poll() is None:
                        driver.terminate()
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
                    proc.wait(timeout=5)


def one(kind, home, binary, worker, geometry, args):
    agent, project, profile = seed(home, 1)
    set_window(profile, geometry)
    batch_size = 384 if args.full_history else 64
    total = batch_size * 32
    marker = f"PI_TERMINAL_FRAME_{total}"
    (project / "batch-size").write_text(str(batch_size))
    shutil.copyfile(WORKLOAD, project / WORKLOAD.name)
    (project / "terminal_display.py").write_text(WRAPPER)
    app = (
        native(binary, worker, home, agent, profile, project, marker)
        if kind == "rust"
        else electron(home, agent, profile, project, marker)
    )
    with app as (proc, log, run, verify):
        wait_for(
            lambda: window(proc.pid) == geometry,
            proc,
            "Saved outer bounds were not restored",
            log,
            8,
        )
        screen = display(geometry)
        import Quartz

        for x in (geometry["X"] + 1, geometry["X"] + geometry["Width"] - 1):
            for y in (geometry["Y"] + 1, geometry["Y"] + geometry["Height"] - 1):
                err, monitors, count = Quartz.CGGetDisplaysWithPoint(
                    Quartz.CGPointMake(x, y), 8, None, None
                )
                if err or not count or screen["display_id"] not in monitors:
                    raise RuntimeError("The window straddles physical displays")

        def check_geometry():
            bounds = window(proc.pid)
            if bounds != geometry or display(bounds) != screen:
                raise RuntimeError(f"{kind} window moved during measurement: {bounds}")

        time.sleep(args.warmup)
        check_geometry()
        receipt = project / "pty-grid.json"

        ancestry = {}

        def exercise():
            with ThreadPoolExecutor(max_workers=1) as executor:
                result = executor.submit(run)
                wait_for(receipt.is_file, proc, "PTY child did not start", log, 12)
                child = json.loads(receipt.read_text())
                tree = processes(proc.pid)
                assert child["pid"] in tree and child["parent_pid"] in tree, (
                    "PTY outside measured application process tree"
                )
                parent = subprocess.check_output(
                    ["ps", "-p", str(child["parent_pid"]), "-o", "comm="], text=True
                ).strip()
                if Path(parent).name != "bash":
                    raise RuntimeError(f"Unexpected PTY shell: {parent}")
                ancestry.update(
                    {
                        "pty_pid_seen": True,
                        "pty_parent_seen": True,
                        "pty_parent_executable": Path(parent).name,
                    }
                )
                result.result(timeout=20)

        _, active = sample(proc.pid, exercise, args.seconds)
        active["rendered_marker_s"] = active.pop("visible_reply_s")
        check_geometry()
        assert int((project / "native-qa-terminal.done").read_text()) == total
        grid = json.loads((project / "pty-grid.json").read_text())
        assert grid["isatty"] and grid["rows"] >= 2 and grid["columns"] >= 40
        final_grid = json.loads((project / "pty-grid-final.json").read_text())
        assert final_grid == {"columns": grid["columns"], "rows": grid["rows"]}, (
            grid,
            final_grid,
        )
        _, settled = sample(proc.pid, lambda: None, args.settle)
        settled.pop("visible_reply_s")
        check_geometry()
        drawer = verify()
        if kind == "rust":
            if args.full_history:
                assert drawer["retained_history_rows"] == 10000, drawer
            assert all(
                drawer["pane"][key] == grid[key] for key in ("rows", "columns")
            ), (drawer, grid)
        return {
            "app": kind,
            "window": geometry,
            "display": screen,
            "pty": {**grid, **ancestry, "unchanged_after_output": True},
            "drawer": drawer,
            "ansi_rows": total,
            "visible_marker": marker,
            "active": active,
            "settled": settled,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", choices=["rust", "electron", "both"], default="both")
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--worker", type=Path)
    parser.add_argument("--source-manifest", type=Path)
    parser.add_argument(
        "--geometry", nargs=4, type=int, metavar=("X", "Y", "WIDTH", "HEIGHT")
    )
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--full-history", action="store_true", help="Write 12,288 ANSI rows per terminal and fill the 10,000-row scrollback")
    parser.add_argument("--warmup", type=float, default=3)
    parser.add_argument("--seconds", type=float, default=9)
    parser.add_argument("--settle", type=float, default=3)
    parser.add_argument("--output", required=True, type=Path)
    args = parser.parse_args()
    if (
        platform.system() != "Darwin"
        or min(args.pairs, args.seconds, args.settle) <= 0
        or args.warmup < 0
    ):
        parser.error("Requires macOS, positive samples and a positive run count")
    native_source = None
    binary = args.binary and args.binary.resolve()
    worker = args.worker and args.worker.resolve()
    if args.app != "electron":
        if not binary or not worker or not args.source_manifest:
            parser.error("Provide the frozen native binary, worker and source manifest")
        native_source = json.loads(args.source_manifest.read_text())
        if file_digest(binary) != native_source["binary_sha256"]:
            parser.error("Native executable differs from source manifest")
    if args.geometry:
        geometry = dict(zip(("X", "Y", "Width", "Height"), args.geometry))
    elif binary and worker:
        geometry = native_geometry(binary, worker)
    else:
        parser.error("Specify --geometry for an Electron-only run")
    report = {
        "host": platform.platform(),
        "macos_version": platform.mac_ver()[0],
        "cpu_model": subprocess.check_output(
            ["sysctl", "-n", "machdep.cpu.brand_string"], text=True
        ).strip(),
        "memory_bytes": int(
            subprocess.check_output(["sysctl", "-n", "hw.memsize"], text=True)
        ),
        "reference_package_version": json.loads((ROOT / "package.json").read_text())[
            "version"
        ],
        "electron_version": json.loads(
            (ROOT / "node_modules/electron/package.json").read_text()
        )["version"],
        "reference": REFERENCE,
        "native_source": native_source,
        "native_worker_sha256": file_digest(worker) if worker else None,
        "reference_main_sha256": file_digest(ROOT / "out/main/index.js"),
        "reference_renderer_sha256": {
            p.name: file_digest(p)
            for p in sorted((ROOT / "out/renderer/assets").glob("index-*.js"))
        },
        "reference_worker_sha256": file_digest(ROOT / "out/main/worker.mjs"),
        "workload_sha256": file_digest(WORKLOAD),
        "fixture_shell": "/bin/bash",
        "target_outer_geometry": geometry,
        "warmup_s": args.warmup,
        "active_s": args.seconds,
        "settled_s": args.settle,
        "sample_interval_s": 0.25,
        "workload": f"Open the default terminal drawer and execute the same Python child, writing 32 batches of {384 if args.full_history else 64} ANSI-colored rows at 60 ms intervals. Both check the rendered final marker and the child's terminal and completion files.",
        "method": "CoreGraphics verifies the saved outer bounds and display before and after activity and after settling. All four window corners must be on the same display. The Python PTY child and its parent must be present in the app process tree. libproc includes reaped children in CPU. Summed RSS can count shared pages more than once. The driver and sampler are outside the app tree.",
        "timing": "Marker time includes opening the drawer, typing the command, the child's timed output and evidence that the final row is rendered. The two GUI drivers use different input and visibility APIs.",
        "runs": [],
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    for pair in range(args.pairs):
        order = (
            (["electron", "rust"] if pair % 2 == 0 else ["rust", "electron"])
            if args.app == "both"
            else [args.app]
        )
        for kind in order:
            with tempfile.TemporaryDirectory(prefix="pi-terminal-drawer-") as tmp:
                row = one(kind, Path(tmp).resolve(), binary, worker, geometry, args)
            row["pair"] = pair + 1
            if (
                args.app == "both"
                and report["runs"]
                and row["pty"]["rows"] != report["runs"][0]["pty"]["rows"]
            ):
                raise RuntimeError(
                    f"Terminal grid heights differ: {row['pty']['rows']} versus {report['runs'][0]['pty']['rows']}"
                )
            report["runs"].append(row)
            args.output.write_text(json.dumps(report, indent=2) + "\n")
            print(
                kind,
                row["pty"],
                row["active"]["cpu_seconds_including_reaped"],
                row["active"]["median_footprint_mib"],
                flush=True,
            )
    assert (
        len({json.dumps(row["display"], sort_keys=True) for row in report["runs"]}) == 1
    )
    report["medians"] = {
        kind: {
            phase: {
                metric: statistics.median(
                    row[phase][metric] for row in report["runs"] if row["app"] == kind
                )
                for metric in METRICS
            }
            for phase in ("active", "settled")
        }
        for kind in sorted({row["app"] for row in report["runs"]})
    }
    for kind, stats in report["medians"].items():
        stats["active"]["rendered_marker_s"] = statistics.median(
            row["active"]["rendered_marker_s"]
            for row in report["runs"]
            if row["app"] == kind
        )
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    record_display_state(args.output)


if __name__ == "__main__":
    main()
