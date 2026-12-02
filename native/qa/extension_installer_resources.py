"""Compare the full process trees while searching the same install catalog in both clients."""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import time

from background_jobs_resources import screen_locked
from paste_resources import file_digest, sample, send
from resources import ROOT, window
from review_line_reference import current
from review_multifile_resources import METRICS, display, set_window
from review_resources import REFERENCE, wait_for
from rpc_turn import fixture_env, seed
from terminal_pointer import Electron
from theme_studio import opened

KEYS = ("pi-goal-x", "pi-rewind-hook")


@contextmanager
def controls(kind, home, agent, project, profile, binary, worker, inventory):
    if kind == "electron":
        log = home / "electron.log"
        env = dict(
            fixture_env(agent),
            HOME=str(home),
            XDG_CONFIG_HOME=str(home / ".config"),
            PI_DESKTOP_E2E="1",
            PI_DESKTOP_E2E_PROJECT=str(project),
        )
        with (
            log.open("w") as output,
            subprocess.Popen(
                ["node", ROOT / "native/qa/extension_installer_reference.cjs", home],
                cwd=ROOT,
                env=env,
                text=True,
                stdin=subprocess.PIPE,
                stdout=output,
                stderr=output,
            ) as proc,
        ):
            try:
                cmd = Electron(proc, log).command
                pid = cmd("pid")
                cmd("openInventory" if inventory else "open")
                yield proc, log, pid, lambda key: cmd("switch" if inventory else "query", value=key)
            finally:
                if proc.poll() is None:
                    send(proc, json.dumps({"op": "quit"}))
                    proc.stdin.close()
                    proc.wait(timeout=15)
        return
    with opened(
        binary,
        home,
        project,
        agent,
        profile,
        None,
        env_overrides={"PI_DESKTOP_RUNTIME": str(worker)},
    ) as (proc, log):
        for control in (("Settings", "Settings Extensions") if inventory else ("Settings", "Settings Extensions", "Extension quick install")):
            current(proc, log, control, click=True)

        def query(key):
            current(proc, log, "Extension install search", click=True)
            send(proc, "SELECT_ALL")
            send(proc, "TYPE " + key)
            current(proc, log, "Install extension " + key)
            for other in KEYS:
                if other != key:
                    current(proc, log, "Install extension " + other, visible=False)

        def toggle(value):
            current(proc, log, "Toggle extension sourceGlobal sample", click=True)
            current(proc, log, "Extension state sourceGlobal sample " + value)

        yield proc, log, proc.pid, toggle if inventory else query


def one(kind, binary, worker, geometry, inventory=False):
    with tempfile.TemporaryDirectory(prefix="pi-extension-catalog-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        set_window(profile, geometry)
        if inventory:
            folder = agent / "extensions/sample"
            folder.mkdir(parents=True)
            (folder / "index.js").write_text('export default function(pi){ pi.registerCommand("sample", {handler: async () => {}}) }')
        with controls(kind, home, agent, project, profile, binary, worker, inventory) as (
            proc,
            log,
            pid,
            query,
        ):
            keys = ("on", "off") if inventory else KEYS
            query(keys[1])
            previous = None
            since = time.monotonic()

            def stable():
                nonlocal previous, since
                bounds = window(pid)
                if not bounds or previous != bounds:
                    previous, since = bounds, time.monotonic()
                return bounds if bounds and time.monotonic() - since >= 0.6 else None

            bounds = wait_for(stable, proc, "Missing stable visible catalog", log)
            locked = screen_locked()

            def exercise():
                for key in keys * 3:
                    query(key)
                    if inventory:
                        expected = ("+" if key == "on" else "-") + "extensions/sample/index.js"
                        assert expected in json.loads((agent / "settings.json").read_text())["extensions"]
                    time.sleep(0.12)

            _, metrics = sample(pid, exercise, 8)
            metrics["six_switches_s" if inventory else "six_searches_s"] = metrics.pop("visible_reply_s")
            assert window(pid) == bounds and locked == screen_locked()
            return {
                "app": kind,
                "metrics": metrics,
                "display": display(bounds),
                "observed_outer_bounds": bounds,
                "locked": locked,
                "matched_packages": ["sample"] if inventory else list(KEYS),
            }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("desktop", "worker", "output"):
        parser.add_argument(arg, type=Path)
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--inventory", action="store_true", help="Toggle an installed extension six times and verify its shared settings on disk")
    args = parser.parse_args()
    binary, worker = args.desktop.resolve(), args.worker.resolve()
    geometry = {"X": 48, "Y": 64, "Width": 1000, "Height": 720}
    report = {
        "reference": REFERENCE,
        "scenario": "six saved extension toggles" if args.inventory else "six catalog searches",
        "reference_main_sha256": file_digest(ROOT / "out/main/index.js"),
        "native_desktop_sha256": file_digest(binary),
        "native_worker_sha256": file_digest(worker),
        "requested_outer_geometry": geometry,
        "macos": platform.mac_ver()[0],
        "host": subprocess.check_output(
            ["sysctl", "-n", "machdep.cpu.brand_string"], text=True
        ).strip(),
        "runs": [],
    }
    for pair in range(args.pairs):
        for kind in ("rust", "electron") if pair % 2 else ("electron", "rust"):
            row = one(kind, binary, worker, geometry, args.inventory)
            if report["runs"]:
                first = report["runs"][0]
                assert (
                    row["display"] == first["display"]
                    and row["locked"] == first["locked"]
                )
                assert all(
                    abs(first["observed_outer_bounds"][k] - v) <= 1
                    for k, v in row["observed_outer_bounds"].items()
                )
            report["runs"].append(dict(pair=pair + 1, **row))
            args.output.write_text(json.dumps(report, indent=2) + "\n")
            print(
                pair + 1,
                kind,
                row["metrics"]["median_footprint_mib"],
                row["metrics"]["cpu_percent_one_core_including_reaped"],
                flush=True,
            )
    report["medians"] = {
        kind: {
            k: statistics.median(
                r["metrics"][k] for r in report["runs"] if r["app"] == kind
            )
            for k in METRICS
        }
        for kind in ("electron", "rust")
    }
    args.output.write_text(json.dumps(report, indent=2) + "\n")
