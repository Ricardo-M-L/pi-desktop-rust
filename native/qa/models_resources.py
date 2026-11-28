"""Verify real Settings > Models edits and compare the same saved edit on macOS."""

import argparse
import hashlib
import json
import os
import platform
import signal
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

from canvas_resources import target as lookup_target
from paste_resources import file_digest, reference_line, sample, send
from review_resources import REFERENCE, record_display_state, wait_for
from rpc_turn import fixture_env, seed

from resources import ROOT, window

NAME = "Renamed QA Alpha"
LIMITS = {"contextWindow": 65536, "maxTokens": 8192}


def fixture():
    def provider(label, model):
        return {
            "name": "QA " + label,
            "api": "openai-completions",
            "apiKey": "offline-fixture-only",
            "baseUrl": "http://127.0.0.1:1/v1",
            "models": [
                {
                    "id": model,
                    "name": model,
                    "reasoning": False,
                    "input": ["text"],
                    "contextWindow": 32768,
                    "maxTokens": 4096,
                }
            ],
        }

    return {
        "providers": {
            "qa-alpha": provider("Alpha", "qa-model"),
            "qa-beta": provider("Beta", "keep-this-model"),
        }
    }


def setup(home):
    agent, project, profile = seed(home, 1)
    (agent / "models.json").write_text(json.dumps(fixture()))
    (agent / "settings.json").write_text(
        json.dumps({"defaultProvider": "qa-alpha", "defaultModel": "qa-model"})
    )
    # The upstream Models view consults a fresh on-disk catalog before any external fetch.
    catalog = {
        "source": "models.dev",
        "updatedAt": int(time.time() * 1000),
        "stale": False,
        "providerCount": 1,
        "modelCount": 1,
        "providers": [],
        "models": [
            {
                "id": "catalog-other",
                "name": "QA Catalog",
                "normalizedId": "catalog-other",
                "providerId": "catalog-fixture",
                "providerName": "Fixture",
                "input": ["text"],
            }
        ],
    }
    (profile / "models-dev-catalog-cache.json").write_text(json.dumps(catalog))
    return agent, project, profile


def checked_edit(path):
    data = json.loads(path.read_text())
    providers = data["providers"]
    original = fixture()["providers"]
    alpha = providers["qa-alpha"]
    if alpha.get("name") != NAME or any(
        alpha["models"][0].get(k) != v for k, v in LIMITS.items()
    ):
        return False
    if providers["qa-beta"] != original["qa-beta"] or set(providers) != set(original):
        raise RuntimeError("An unedited provider changed on save")
    return True


def target(proc, log, label, click=False):
    send(proc, "REVEAL " + label)
    lookup_target(proc, log, label, click=click)


def edit_field(proc, log, label, value):
    target(proc, log, label, click=True)
    send(proc, "SELECT_ALL")
    send(proc, "TYPE " + value)


def edit_native(proc, log):
    target(proc, log, "Settings", click=True)
    target(proc, log, "Settings Models", click=True)
    edit_field(proc, log, "Model provider name", NAME)
    for key, value in LIMITS.items():
        edit_field(proc, log, "Model " + key, str(value))
    target(proc, log, "Models Save", click=True)


def run(kind, home, binary, seconds, warmup, *, scenario="measure", worker=None):
    if scenario == "reopen":
        agent, project, profile = (home / n for n in ("agent", "project", "profile"))
    else:
        agent, project, profile = setup(home)
    path = agent / "models.json"
    env = {
        **fixture_env(agent),
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / ".config"),
    }
    native = kind == "rust"
    if native:
        env["PI_DESKTOP_QA_INPUT"] = "1"
        if worker is not None:
            env["PI_DESKTOP_RUNTIME"] = str(worker.resolve())
        args = [
            binary,
            "--project",
            project,
            "--data-dir",
            profile,
            "--agent-dir",
            agent,
        ]
    else:
        args = [
            ROOT / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron",
            ROOT / "out/main/index.js",
            "--user-data-dir=" + str(profile),
            "--lang=en-US",
            "--remote-debugging-port=0",
        ]
    log = home / "app.log"
    driver = None
    with log.open("w") as out:
        proc = subprocess.Popen(
            args,
            env=env,
            cwd=project,
            stdin=subprocess.PIPE,
            stdout=out,
            stderr=out,
            text=True,
            start_new_session=True,
        )
        try:
            bounds = wait_for(
                lambda: window(proc.pid), proc, "Missing project window", log
            )
            if native:
                target(proc, log, "Settings")
            else:
                driver = subprocess.Popen(
                    ["node", ROOT / "native/qa/models_reference.cjs", profile],
                    env=env,
                    cwd=ROOT,
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    stderr=out,
                    text=True,
                )
                reference_line(driver, "READY", log)

            def edit():
                if native:
                    edit_native(proc, log)
                else:
                    send(driver, "EDIT")
                    reference_line(driver, "APPLIED", log)
                wait_for(
                    lambda: checked_edit(path),
                    proc,
                    "Edited provider and limits did not persist",
                    log,
                    12,
                )

            if scenario == "reopen":
                return reopened_native(proc, log, path)
            if scenario == "extended":
                edit()
                return extended_native(proc, log, path)
            time.sleep(warmup)
            _, result = sample(proc.pid, edit, seconds)
            result["verified_save_s"] = result.pop("visible_reply_s")
            return {"application": kind, "window": bounds, **result}
        finally:
            if driver and driver.poll() is None:
                driver.terminate()
                driver.wait(timeout=4)
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
                    proc.wait()


def extended_native(proc, log, path):
    saved = json.loads(path.read_text())
    edit_field(proc, log, "Model provider name", "Unsaved fixture")
    target(proc, log, "Models Discard", click=True)
    target(proc, log, "Models Add provider", click=True)
    target(proc, log, "Model preset OpenAI", click=True)
    target(proc, log, "Models Save", click=True)

    def added():
        data = json.loads(path.read_text())
        if "openai-custom" not in data["providers"]:
            return False
        preset = data["providers"].pop("openai-custom")
        if (
            data != saved
            or preset.get("baseUrl") != "https://api.openai.com/v1"
            or preset.get("api") != "openai-responses"
        ):
            raise RuntimeError("Discard failed or preset fields did not persist")
        return True

    wait_for(added, proc, "Preset was not saved", log, 12)
    settings = path.with_name("settings.json")
    expected_defaults = json.loads(settings.read_text())
    expected_defaults.update(
        defaultProvider="qa-beta",
        defaultModel="keep-this-model",
        defaultThinkingLevel="high",
    )
    target(proc, log, "Models Defaults", click=True)
    target(proc, log, "Models default model", click=True)
    edit_field(proc, log, "Models default filter", "qa-beta")
    target(proc, log, "Models default choice qa-beta/keep-this-model", click=True)
    target(proc, log, "Models selected default qa-beta/keep-this-model")
    target(proc, log, "Models default thinking", click=True)
    target(proc, log, "Models default level high", click=True)
    target(proc, log, "Models Save", click=True)
    wait_for(
        lambda: json.loads(settings.read_text()) == expected_defaults,
        proc,
        "Changed default model and thinking level did not persist",
        log,
        10,
    )
    with_preset = path.read_bytes()
    target(proc, log, "Models Provider", click=True)
    target(proc, log, "Model provider qa-alpha", click=True)
    target(proc, log, "Model provider baseUrl", click=True)
    send(proc, "SELECT_ALL")
    send(proc, "BACKSPACE")
    target(proc, log, "Models Save", click=True)
    target(proc, log, "Models Error")
    if path.read_bytes() != with_preset:
        raise RuntimeError("Invalid provider overwrote the last valid models.json")
    target(proc, log, "Models Reload", click=True)
    target(proc, log, "Models Confirm", click=True)
    return {
        "rename_limits_saved": True,
        "discard": True,
        "preset": True,
        "invalid_save_kept_original_bytes": True,
        "default_model_and_thinking_saved": True,
    }


def reopened_native(proc, log, path):
    before = json.loads(path.read_text())
    target(proc, log, "Settings", click=True)
    target(proc, log, "Settings Models", click=True)
    target(proc, log, "Models Provider", click=True)
    target(proc, log, "Model provider qa-alpha", click=True)
    target(proc, log, "Model provider name", click=True)
    send(proc, "END")
    send(proc, "TYPE  reopened")
    target(proc, log, "Models Save", click=True)
    before["providers"]["qa-alpha"]["name"] = NAME + " reopened"
    wait_for(
        lambda: json.loads(path.read_text()) == before,
        proc,
        "Reopened editor did not use previously stored provider, limits, and preset",
        log,
        10,
    )
    target(proc, log, "Models Defaults", click=True)
    target(proc, log, "Models selected default qa-beta/keep-this-model")
    target(proc, log, "Models selected thinking high")
    return {
        "new_app_process_loaded_and_edited_saved_values": True,
        "new_app_process_displayed_saved_defaults": True,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument(
        "--worker", type=Path, help="Bundled native worker with model settings support"
    )
    parser.add_argument("--source-manifest", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=12.0)
    parser.add_argument("--warmup", type=float, default=5.0)
    args = parser.parse_args()
    if (
        platform.system() != "Darwin"
        or args.seconds < 1
        or args.warmup < 0
        or args.pairs < 1
    ):
        parser.error(
            "Requires a macOS host and positive pair count and sample duration"
        )
    binary = args.binary.resolve()
    manifest = json.loads(args.source_manifest.read_text())
    if file_digest(binary) != manifest["binary_sha256"]:
        parser.error("Native binary does not match the source manifest")
    worker = args.worker.resolve() if args.worker else binary.with_name("pi-runtime")
    report = {
        "reference": REFERENCE,
        "host": platform.platform(),
        "hardware": {
            key: subprocess.check_output(["sysctl", "-n", key], text=True).strip()
            for key in ("hw.model", "hw.logicalcpu", "hw.memsize")
        },
        "native_source": manifest,
        "native_worker_sha256": file_digest(worker),
        "worker_validation": "Real native desktop-models worker loaded the isolated file and validated saves.",
        "reference_main_sha256": file_digest(ROOT / "out/main/index.js"),
        "fixture_sha256": hashlib.sha256(
            json.dumps(fixture(), sort_keys=True).encode()
        ).hexdigest(),
        "verified_changes": {
            "provider": "qa-alpha",
            "display_name": NAME,
            "model": "qa-model",
            **LIMITS,
            "unchanged_provider": "qa-beta",
        },
        "electron_version": json.loads(
            (ROOT / "node_modules/electron/package.json").read_text()
        )["version"],
        "warmup_s": args.warmup,
        "target_seconds": args.seconds,
        "requested_sample_interval_s": 0.25,
        "scope": "Warmed real project window, open Settings > Models, edit provider display name and model context/output limits, save, verify models.json and the untouched second provider. Includes remaining idle time. Third-party catalogs are pre-seeded offline. Advanced functional checks run separately.",
        "accounting": "Summed app descendants; RSS may duplicate shared pages. Physical footprint uses macOS proc_pid_rusage; endpoint CPU includes reaped children. One core is 100%. Sampling can miss transient memory peaks.",
        "runs": [],
    }
    with tempfile.TemporaryDirectory(prefix="pi-models-gui-") as root:
        home = Path(root)
        report["functional"] = run(
            "rust", home, binary, 0, 0, scenario="extended", worker=worker
        )
        report["functional"].update(
            run("rust", home, binary, 0, 0, scenario="reopen", worker=worker)
        )
    args.output.parent.mkdir(parents=True, exist_ok=True)
    host = subprocess.check_output(["top", "-l", "2", "-s", "2", "-n", "0"], text=True)
    report["host_cpu_before_pairs"] = [
        line.strip() for line in host.splitlines() if line.startswith("CPU usage:")
    ][-1]
    for i in range(args.pairs):
        for app in ("electron", "rust") if i % 2 == 0 else ("rust", "electron"):
            with tempfile.TemporaryDirectory(prefix="pi-models-bench-") as root:
                row = run(
                    app, Path(root), binary, args.seconds, args.warmup, worker=worker
                )
            row["round"] = i + 1
            report["runs"].append(row)
            args.output.write_text(json.dumps(report, indent=2) + "\n")
            print(app, row["verified_save_s"], row["median_rss_mib"], flush=True)
    keys = (
        "verified_save_s",
        "cpu_percent_one_core_including_reaped",
        "median_rss_mib",
        "median_footprint_mib",
        "peak_sampled_rss_mib",
        "peak_sampled_footprint_mib",
    )
    report["medians"] = {
        app: {
            k: statistics.median(
                r[k] for r in report["runs"] if r["application"] == app
            )
            for k in keys
        }
        for app in ("rust", "electron")
    }
    args.output.write_text(json.dumps(report, indent=2) + "\n")
    record_display_state(args.output)


if __name__ == "__main__":
    main()
