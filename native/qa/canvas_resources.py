"""Compare opening and operating the same 2,000-row Canvas in two real macOS windows."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import signal
import statistics
import subprocess
import tempfile
import time

from paste_resources import file_digest, reference_line, sample, send
from resources import ROOT, window
from review_resources import REFERENCE, record_display_state, wait_for
from rpc_turn import fixture_env, seed


def fixture():
    values = [(1009 + i * 997) % 2000 for i in range(2000)]
    return {
        "id": "qa-table", "title": "Inventory", "kind": "ui-block", "source": "agent",
        "pinned": True, "createdAt": 1, "updatedAt": 1, "sessionFile": None,
        "payload": {"component": "data-table", "props": {
            "title": "Inventory", "pageSize": 10, "columns": [
                {"key": "name", "label": "Item"}, {"key": "qty", "label": "Quantity", "type": "number"}],
            "rows": [{"name": f"PI_ROW_{n:04d}", "qty": n} for n in values]}},
    }


def target(proc, log, key, click=False):
    offset = log.stat().st_size
    def recognized():
        send(proc, "TARGET " + key)
        with log.open("rb") as reader:
            reader.seek(offset)
            return ("PI_TARGET " + key + " ").encode() in reader.read()
    wait_for(recognized, proc, "Missing native target " + key, log, 9)
    if click:
        send(proc, "CLICK " + key)


def drive_native(proc, log):
    target(proc, log, "Open Canvas", click=True)
    target(proc, log, "Canvas first PI_ROW_1009")
    target(proc, log, "Canvas column Quantity", click=True)
    target(proc, log, "Canvas first PI_ROW_0000")
    target(proc, log, "Canvas column Quantity", click=True)
    target(proc, log, "Canvas first PI_ROW_1999")
    target(proc, log, "Canvas next page", click=True)
    target(proc, log, "Canvas first PI_ROW_1989")


def run(app, home, binary, seconds, warmup):
    agent, project, profile = seed(home, 1)
    env = {**fixture_env(agent), "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")}
    surface = fixture()
    rust = app == "rust"
    if rust:
        (profile / "native-canvas-state.json").write_text(json.dumps({
            "surfaces": [surface], "activeSurfaceId": surface["id"], "grid": False}))
        env["PI_DESKTOP_QA_INPUT"] = "1"
        args = [binary, "--project", project, "--agent-dir", agent, "--data-dir", profile]
    else:
        (home / "surface.json").write_text(json.dumps(surface))
        args = [ROOT / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron",
                ROOT / "out/main/index.js", "--user-data-dir=" + str(profile),
                "--lang=en-US", "--remote-debugging-port=0"]
    log = home / "app.log"
    driver = None
    with log.open("w") as output:
        proc = subprocess.Popen(args, cwd=project, env=env, stdin=subprocess.PIPE,
                                stdout=output, stderr=output, text=True, start_new_session=True)
        try:
            bounds = wait_for(lambda: window(proc.pid), proc, "No desktop window", log)
            if rust:
                target(proc, log, "Open Canvas")
                def action():
                    drive_native(proc, log)
            else:
                driver = subprocess.Popen(["node", ROOT / "native/qa/canvas_reference.cjs", profile, home / "surface.json"],
                                          env=env, cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                          stderr=output, text=True)
                reference_line(driver, "READY", log)
                def action():
                    send(driver, "CANVAS")
                    reference_line(driver, "RENDERED", log)
            time.sleep(warmup)
            _, result = sample(proc.pid, action, seconds)
            result["visible_sorted_page_s"] = result.pop("visible_reply_s")
            return {"application": app, "window": bounds, **result,
                    "verified_first_rows": [1009, 0, 1999, 1989], "ui": "normal dock, sort header and pager"}
        finally:
            if driver and driver.poll() is None:
                driver.terminate()
                driver.wait(timeout=6)
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
                    proc.wait()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--source-manifest", type=Path, help="SHA-256 manifest from the isolated native build snapshot")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=12.)
    parser.add_argument("--warmup", type=float, default=5.)
    args = parser.parse_args()
    if platform.system() != "Darwin" or args.pairs < 1 or args.seconds <= 0 or args.warmup < 0:
        parser.error("Requires a macOS host, a positive pair count and a positive sample window")
    binary = args.binary.resolve()
    report = {"reference": REFERENCE, "host": platform.platform(), "native_binary_sha256": file_digest(binary),
              "reference_main_sha256": file_digest(ROOT / "out/main/index.js"),
              "native_source": json.loads(args.source_manifest.read_text()) if args.source_manifest else
                  {"base": subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip(),
                   "worktree_status": subprocess.check_output(["git", "status", "--short"], cwd=ROOT, text=True)},
              "surface_sha256": hashlib.sha256(json.dumps(fixture(), sort_keys=True).encode()).hexdigest(),
              "warmup_s": args.warmup, "sample_interval_s": .25,
              "boundary": "From opening Canvas in a warmed real project window, including first render, two sorts and a page change. Ends at a fixed interval with remaining idle time. Seeded 2,000 rows with checked first visible cell after every transition. Excludes startup, fixture setup, controller and sampler.",
              "metrics": "Summed app-descendant RSS and physical footprint. CPU uses one core as 100%; endpoint sampling also includes reaped children.",
              "runs": []}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    for i in range(args.pairs):
        for app in (("electron", "rust") if i % 2 == 0 else ("rust", "electron")):
            with tempfile.TemporaryDirectory(prefix="pi-canvas-qa-") as tmp:
                result = run(app, Path(tmp).resolve(), binary, args.seconds, args.warmup)
            report["runs"].append(result)
            args.output.write_text(json.dumps(report, indent=2) + "\n")
            print(app, result["visible_sorted_page_s"], result["median_rss_mib"], flush=True)
    metrics = ("visible_sorted_page_s", "median_rss_mib", "median_footprint_mib", "peak_sampled_rss_mib",
               "peak_sampled_footprint_mib", "cpu_percent_one_core_including_reaped")
    report["medians_over_runs"] = {app: {k: statistics.median(r[k] for r in report["runs"] if r["application"] == app)
                                          for k in metrics} for app in ("rust", "electron")}
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    record_display_state(args.output)


if __name__ == "__main__":
    main()
