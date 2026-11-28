"""Compare a native and Electron refresh of the same 500-item project adapter panel on macOS."""
import argparse
import json
import os
import platform
import signal
import statistics
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

from adapter_panels import choose, declaration
from models_resources import target
from paste_resources import file_digest, reference_line, sample, send
from resources import ROOT
from review_resources import REFERENCE
from rpc_turn import fixture_env, seed
from theme_studio import opened


@contextmanager
def reference(home, agent, project, profile):
    env = {**fixture_env(agent), "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")}
    log = home / "reference.log"
    with log.open("w") as out:
        app = subprocess.Popen(
            [ROOT / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron",
             ROOT / "out/main/index.js", "--user-data-dir=" + str(profile), "--lang=en-US",
             "--remote-debugging-port=0"], cwd=project, env=env,
            stdout=out, stderr=out, start_new_session=True,
        )
        try:
            with subprocess.Popen(["node", ROOT / "native/qa/adapter_panel_reference.cjs", profile],
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=out,
                                  text=True, env=env, cwd=ROOT) as driver:
                try:
                    reference_line(driver, "READY", log)
                    yield app, driver, log
                finally:
                    if driver.poll() is None:
                        driver.terminate()
        finally:
            if app.poll() is None:
                os.killpg(app.pid, signal.SIGTERM)
                app.wait(timeout=10)


def run(kind, binary, seconds, warmup):
    with tempfile.TemporaryDirectory(prefix="pi-adapter-refresh-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        declaration(project, "QA-Board", "list", {"type": "json", "path": "board.json", "itemsPath": "$.cards",
                    "fields": {"title": "$.name", "description": "$.note", "status": "$.progress"}})
        def write(title):
            rows = [{"name": f"{title} marker {i}", "note": f"Fixture item {i}", "progress": "Open"} for i in range(510)]
            (project / "board.json").write_text(json.dumps({"cards": rows}))
        write("Initial")
        if kind == "rust":
            with opened(binary, home, project, agent, profile, None) as (app, log):
                choose(app, log, "QA-Board", first=True)
                target(app, log, "Adapter item Initial marker 0")
                write("Changed")
                time.sleep(warmup)
                def refresh():
                    target(app, log, "Refresh adapter adapter:QA-Board", click=True)
                    target(app, log, "Adapter item Changed marker 0")
                _, metrics = sample(app.pid, refresh, seconds)
        else:
            with reference(home, agent, project, profile) as (app, driver, log):
                write("Changed")
                time.sleep(warmup)
                def refresh():
                    send(driver, "REFRESH")
                    reference_line(driver, "REFRESHED", log)
                _, metrics = sample(app.pid, refresh, seconds)
        metrics["verified_refresh_s"] = metrics.pop("visible_reply_s")
        return {"application": kind, **metrics}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--source-manifest", type=Path)
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=12)
    parser.add_argument("--warmup", type=float, default=5)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if platform.system() != "Darwin" or args.pairs < 1 or args.seconds < 1 or args.warmup < 0:
        parser.error("A macOS desktop and positive sample duration and pair count are required")
    binary = args.binary.resolve()
    report = {"host": platform.platform(), "reference": REFERENCE,
              "binary_sha256": file_digest(binary), "reference_main_sha256": file_digest(ROOT / "out/main/index.js"),
              "seconds": args.seconds, "warmup_s": args.warmup, "runs": [],
              "scope": "Refresh an already open adapter list; both programs read 510 JSON items, project three fields for the first 500, and visibly render the changed first item. Remaining sample time is idle. Drivers run outside the application's process tree."}
    if args.source_manifest:
        source = json.loads(args.source_manifest.read_text())
        if source["binary_sha256"] != report["binary_sha256"]:
            parser.error("The binary differs from the build manifest")
        report["native_source"] = source
    args.output.parent.mkdir(parents=True, exist_ok=True)
    for pair in range(args.pairs):
        for app in (("electron", "rust") if pair % 2 == 0 else ("rust", "electron")):
            row = run(app, binary, args.seconds, args.warmup)
            report["runs"].append(dict(row, pair=pair+1))
            args.output.write_text(json.dumps(report, indent=2) + "\n")
            print(app, row["verified_refresh_s"], row["median_footprint_mib"], flush=True)
    keys = ("verified_refresh_s", "median_rss_mib", "median_footprint_mib", "peak_sampled_rss_mib",
            "peak_sampled_footprint_mib", "cpu_percent_one_core_including_reaped")
    report["medians"] = {app: {k: statistics.median(r[k] for r in report["runs"] if r["application"] == app)
                                for k in keys} for app in ("rust","electron")}
    args.output.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
