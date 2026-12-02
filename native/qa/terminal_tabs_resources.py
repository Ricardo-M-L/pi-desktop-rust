"""Measure four genuine PTYs in two split tabs with a shared start signal on macOS."""

import argparse
import json
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import time

import Quartz

from paste_resources import file_digest, sample
from resources import ROOT, processes, window
from review_multifile_resources import METRICS, display, native_geometry, set_window
from review_resources import REFERENCE, record_display_state, wait_for
from rpc_turn import seed
from terminal_tabs import client

CHILD = r"""import hashlib, json, os, sys, time
from pathlib import Path
name = sys.argv[1]
def save(label, value):
    mark = Path(name + '-' + label)
    tmp = mark.with_suffix('.tmp')
    tmp.write_text(json.dumps(value))
    tmp.replace(mark)
assert os.isatty(1)
save('ready', [os.getpid(), os.getppid()])
while not Path('start').exists():
    time.sleep(.02)
size = os.get_terminal_size(1)
digest = hashlib.sha256()
for batch in range(32):
    data = ''.join('\x1b[3%dm%s %04d\x1b[0m\r\n' % (row % 7, name, batch*128 + row)
                   for row in range(128)).encode()
    os.write(1, data)
    digest.update(data)
    time.sleep(.06)
os.write(1, ('TAB_DONE_' + name + '\r\n').encode())
save('done', {'rows': size.lines, 'columns': size.columns, 'sha256': digest.hexdigest()})
"""


def one(kind, binary, worker, geometry, seconds):
    with tempfile.TemporaryDirectory(prefix="pi-split-resources-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        set_window(profile, geometry)
        (project / "emit.py").write_text(CHILD)
        names = ["A", "B", "C", "D"]
        with client(kind, home, agent, project, profile, binary, worker, blank=True) as app:
            for name, op in zip(names, [None, "split", "new", "split"]):
                if op:
                    app.command(op)
                app.command("type", value="python3 emit.py " + name)
                wait_for((project / (name + "-ready")).is_file, app.proc, "PTY missing for " + name, app.log, 10)
            pid = app.command("pid")
            wait_for(lambda: window(pid) == geometry, app.proc, "Outer window mismatch", app.log, 8)
            screen = display(geometry)
            tree = processes(pid)
            for name in names:
                child, shell = json.loads((project / (name + "-ready")).read_text())
                assert child in tree and shell in tree
            time.sleep(2)

            def exercise():
                (project / "start").touch()
                for tab, pair in [(2, names[2:]), (1, names[:2])]:
                    if tab == 1:
                        app.command("tab", n=tab)
                    for i, name in enumerate(pair, 1):
                        app.command("marker", n=i, value="TAB_DONE_" + name)

            def screen_locked():
                return bool((Quartz.CGSessionCopyCurrentDictionary() or {}).get("CGSSessionScreenIsLocked", False))

            locked_before = screen_locked()
            _, active = sample(pid, exercise, seconds)
            locked_after = screen_locked()
            active["all_markers_observed_s"] = active.pop("visible_reply_s")
            assert window(pid) == geometry
            _, settled = sample(pid, lambda: None, 3)
            settled.pop("visible_reply_s")
            assert window(pid) == geometry and display(geometry) == screen
            outputs = [json.loads((project / (name + "-done")).read_text()) for name in names]
            assert all(item["rows"] > 2 and item["columns"] >= 25 for item in outputs)
            app.command("close-tab", n=2)
            app.command("close-tab", n=1)
            app.command("hidden")
            return dict(app=kind, active=active, settled=settled, terminal_outputs=outputs, display=screen,
                        screen_locked_before_activity=locked_before, screen_locked_after_activity=locked_after)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--worker", required=True, type=Path)
    parser.add_argument("--source-manifest", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--pairs", type=int, default=3)
    args = parser.parse_args()
    if platform.system() != "Darwin" or args.pairs < 1:
        parser.error("Requires macOS and at least one pair")
    binary, worker = args.binary.resolve(), args.worker.resolve()
    source = json.loads(args.source_manifest.read_text())
    assert file_digest(binary) == source["binary_sha256"] and file_digest(worker) == source["worker_sha256"]
    geometry = native_geometry(binary, worker)
    report = dict(reference=REFERENCE, reference_main_sha256=file_digest(ROOT / "out/main/index.js"), native_source=source,
                  host=subprocess.check_output(["sysctl", "-n", "machdep.cpu.brand_string"], text=True).strip(),
                  macos=platform.mac_ver()[0], outer_geometry=geometry, pairs=args.pairs, rows_per_pty=4096,
                  method="Four Python children of four bash login shells in two split tabs wait for the same file. All emit 32 identical timed batches, then exit. The driver confirms markers in both visible panes and switches to inspect the other tab. A nine-second window measures the whole app tree including reaped children. The external driver is excluded. Physical footprint is sampled every 250 ms.", runs=[])
    args.output.parent.mkdir(parents=True, exist_ok=True)
    for pair in range(args.pairs):
        for kind in (("electron", "rust") if pair % 2 == 0 else ("rust", "electron")):
            result = one(kind, binary, worker, geometry, 9)
            if report["runs"]:
                first = report["runs"][0]
                assert result["display"] == first["display"]
                assert result["terminal_outputs"] == first["terminal_outputs"], (result["terminal_outputs"], first["terminal_outputs"])
            report["runs"].append(dict(pair=pair + 1, **result))
            args.output.write_text(json.dumps(report, indent=2) + "\n")
            print(pair + 1, kind, result["active"]["median_footprint_mib"], result["active"]["cpu_percent_one_core_including_reaped"], flush=True)
    report["medians"] = {
        kind: {phase: {metric: statistics.median(run[phase][metric] for run in report["runs"] if run["app"] == kind)
                       for metric in METRICS} for phase in ("active", "settled")} for kind in ("rust", "electron")
    }
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    record_display_state(args.output)
