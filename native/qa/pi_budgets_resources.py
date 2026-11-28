"""Measure opening Pi Settings and saving four thinking budgets in both macOS desktops."""
import argparse
import hashlib
import json
import os
import platform
import shutil
import signal
import statistics
import subprocess
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

from models_resources import target
from paste_resources import file_digest, reference_line, sample, send
from resources import ROOT, window
from review_resources import REFERENCE, record_display_state, wait_for
from rpc_turn import fixture_env, seed
from theme_studio import opened
from thinking_budgets import edit, form

ORIGINAL = {"minimal": 16, "low": 32, "medium": 64, "high": 128}
UPDATED = {"minimal": 0, "low": 256, "medium": 1536, "high": 2048}
METRICS = ("cpu_seconds_including_reaped", "cpu_percent_one_core_including_reaped",
           "median_rss_mib", "peak_sampled_rss_mib", "median_footprint_mib",
           "peak_sampled_footprint_mib")


def json_digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":")).encode()).hexdigest()


@contextmanager
def reference(home, agent, profile):
    env = dict(fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"))
    log = home / "reference.log"
    args = [ROOT / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron",
            ROOT / "out/main/index.js", "--user-data-dir=" + str(profile), "--lang=en-US",
            "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0"]
    with log.open("w") as output:
        app = subprocess.Popen(args, cwd=home, env=env, stdout=output,
                               stderr=output, start_new_session=True)
        try:
            wait_for(lambda: window(app.pid), app, "Missing Electron home window", log)
            driver = subprocess.Popen(
                ["node", ROOT / "native/qa/electron_pi_budgets.cjs", profile, json.dumps(UPDATED)],
                cwd=ROOT, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                stderr=output, text=True,
            )
            try:
                reference_line(driver, "READY", log)
                yield app, driver, log
            finally:
                if driver.poll() is None:
                    driver.terminate()
                driver.wait(timeout=5)
        finally:
            if app.poll() is None:
                os.killpg(app.pid, signal.SIGTERM)
                app.wait(timeout=10)


def run(kind, home, binary, worker, warmup, seconds, settle):
    agent, _, profile = seed(home, 1)
    config = profile / "pi-desktop.json"
    config.write_text(json.dumps({**json.loads(config.read_text()),
                                  "currentProject": None, "recentProjects": []}))
    settings = agent / "settings.json"
    initial = {**json.loads(settings.read_text()), "thinkingBudgets": ORIGINAL,
               "unrelatedFixture": "keep"}
    settings.write_text(json.dumps(initial, sort_keys=True, indent=2) + "\n")
    expected = {**initial, "thinkingBudgets": UPDATED}

    def measure(app, log, gestures):
        time.sleep(warmup)
        assert json.loads(settings.read_text()) == initial

        def save():
            gestures()
            # Wait on the same persisted outcome independently of either UI driver.
            wait_for(lambda: json.loads(settings.read_text()) == expected, app,
                     "The full settings document did not match", log, 8)

        bounds = window(app.pid)
        _, active = sample(app.pid, save, seconds)
        active["confirmed_save_s"] = active.pop("visible_reply_s")
        _, settled = sample(app.pid, lambda: None, settle)
        settled.pop("visible_reply_s")
        text = settings.read_text()
        actual = json.loads(text)
        assert actual == expected
        return {"window": bounds, "active": active, "settled": settled,
                "normalized_settings_sha256": json_digest(actual),
                "raw_settings_sha256": file_digest(settings), "saved_settings": actual,
                "serialization": {"top_level_key_order": list(actual),
                                  "budget_key_order": list(actual["thinkingBudgets"]),
                                  "two_space_indent": text.rstrip("\r\n") == json.dumps(actual, indent=2),
                                  "trailing_newline": text.endswith("\n")}}

    if kind == "rust":
        with opened(binary, home, None, agent, profile, None,
                    env_overrides={"PI_DESKTOP_RUNTIME": str(worker)}) as (app, log):
            target(app, log, "Settings")

            def native_input():
                form(app, log)
                for level, count in UPDATED.items():
                    edit(app, log, level, str(count))
                target(app, log, "Save Pi default tools", click=True)

            return measure(app, log, native_input)
    with reference(home, agent, profile) as (app, driver, log):
        def electron_input():
            send(driver, "EDIT")
            reference_line(driver, "APPLIED", log)

        return measure(app, log, electron_input)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--source-manifest", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=8)
    parser.add_argument("--warmup", type=float, default=3)
    parser.add_argument("--settle", type=float, default=3)
    args = parser.parse_args()
    if platform.system() != "Darwin" or min(args.pairs, args.seconds, args.settle) <= 0 or args.warmup < 0:
        parser.error("Use a macOS host, positive run count and positive sample durations")
    binary, worker = args.binary.resolve(), args.worker.resolve()
    manifest = json.loads(args.source_manifest.read_text())
    if manifest["binary_sha256"] != file_digest(binary):
        parser.error("The native application differs from its build manifest")
    report = {
        "native_source": manifest, "native_worker_sha256": file_digest(worker),
        "reference": REFERENCE, "electron_main_sha256": file_digest(ROOT / "out/main/index.js"),
        "electron_worker_sha256": file_digest(ROOT / "out/main/worker.mjs"),
        "electron_version": json.loads((ROOT / "node_modules/electron/package.json").read_text())["version"],
        "platform": platform.platform(), "hardware": {
            key: subprocess.check_output(["sysctl", "-n", key], text=True).strip()
            for key in ("hw.model", "hw.logicalcpu", "hw.memsize")
        }, "initial_budgets": ORIGINAL, "saved_budgets": UPDATED,
        "warmup_s": args.warmup, "active_s": args.seconds, "settled_s": args.settle,
        "scope": "After warming up a fresh Home window, open Settings and the Pi runtime page, "
                 "overwrite four thinking budgets, save and verify the whole settings.json. "
                 "The active window includes the remaining idle time. The second sampling "
                 "window observes the saved settings page with no further input. Each application "
                 "gets the same empty temporary HOME path with identical seeded settings. "
                 "The native driver uses egui pointer and keyboard events, and the external "
                 "Electron driver uses Playwright on the real form. Drivers and startup are excluded.",
        "accounting": "App process tree including reaped children at CPU endpoints. One CPU core "
                      "is 100 percent. Sampled RSS can double-count shared pages. Physical footprint "
                      "uses macOS proc_pid_rusage. The nominal 250 ms samples can miss shorter peaks. "
                      "Save latency includes driver and filesystem acknowledgement.",
        "runs": [],
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    load = subprocess.check_output(["top", "-l", "2", "-s", "1", "-n", "0"], text=True)
    report["host_cpu_before_pairs"] = [s.strip() for s in load.splitlines() if s.startswith("CPU usage:")][-1]
    with tempfile.TemporaryDirectory(prefix="pi-compare-budgets-") as tmp:
        home = Path(tmp).resolve() / "home"
        for n in range(args.pairs):
            for app in (("electron", "rust") if n % 2 == 0 else ("rust", "electron")):
                home.mkdir()
                try:
                    row = run(app, home, binary, worker, args.warmup, args.seconds, args.settle)
                finally:
                    shutil.rmtree(home)
                report["runs"].append({"pair": n + 1, "application": app, **row})
                args.output.write_text(json.dumps(report, indent=2) + "\n")
                print(n + 1, app, row["active"]["confirmed_save_s"], flush=True)
    report["medians"] = {}
    for app in ("rust", "electron"):
        rows = [r for r in report["runs"] if r["application"] == app]
        phases = {phase: {key: statistics.median(r[phase][key] for r in rows) for key in METRICS}
                  for phase in ("active", "settled")}
        phases["active"]["confirmed_save_s"] = statistics.median(r["active"]["confirmed_save_s"] for r in rows)
        report["medians"][app] = phases
    assert len({r["normalized_settings_sha256"] for r in report["runs"]}) == 1
    report["identical_file_bytes"] = len({r["raw_settings_sha256"] for r in report["runs"]}) == 1
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    record_display_state(args.output)


if __name__ == "__main__":
    main()
