#!/usr/bin/env python3
"""Compare a routed two-model chat turn with a real write in fresh macOS desktop windows."""

import argparse
import json
import os
from pathlib import Path
import platform
import signal
import statistics
import subprocess
import tempfile
import time

from model_routing import local_models, physical, setup
from paste_resources import file_digest, reference_line, sample, send
from resources import ROOT, window
from review_resources import REFERENCE, record_display_state, wait_for

PROMPT = "WRITE_FIXTURE"
# Existing native QA marker is registered only when this assistant text intersects the visible timeline.
REPLY = "PI_PASTE_IMAGE_OK"


def run(kind, binary, worker, seconds):
    server = local_models()
    server.reply = REPLY
    try:
        with tempfile.TemporaryDirectory(prefix="pi-routing-resources-") as tmp:
            home = Path(tmp).resolve()
            agent, project, profile, env = setup(home, server.server_port)
            (agent / "pi-desktop-routers.json").write_text(
                json.dumps(
                    {
                        "routers": [
                            {
                                "name": "Auto",
                                "id": "auto",
                                "classifier": "",
                                "branches": [],
                                "fallback": physical("mock/big"),
                                "afterEdit": physical("mock/scripted"),
                            }
                        ]
                    }
                )
            )
            if kind == "rust":
                command = [
                    binary,
                    "--project",
                    project,
                    "--agent-dir",
                    agent,
                    "--data-dir",
                    profile,
                ]
                env.update(PI_DESKTOP_QA_INPUT="1", PI_DESKTOP_RUNTIME=str(worker))
            else:
                command = [
                    ROOT
                    / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron",
                    ROOT / "out/main/index.js",
                    "--user-data-dir=" + str(profile),
                    "--lang=en-US",
                    "--remote-debugging-address=127.0.0.1",
                    "--remote-debugging-port=0",
                ]
            log = home / "app.log"
            with log.open("w") as output:
                proc = subprocess.Popen(
                    command,
                    cwd=project,
                    env=env,
                    stdin=subprocess.PIPE,
                    stdout=output,
                    stderr=output,
                    text=True,
                    start_new_session=True,
                )
                driver = None
                try:
                    bounds = wait_for(
                        lambda: window(proc.pid), proc, "Missing desktop window", log
                    )
                    if kind == "electron":
                        driver = subprocess.Popen(
                            [
                                "node",
                                ROOT / "native/qa/model_routing_reference.cjs",
                                profile,
                                PROMPT,
                                REPLY,
                            ],
                            cwd=ROOT,
                            env=env,
                            stdin=subprocess.PIPE,
                            stdout=subprocess.PIPE,
                            stderr=output,
                            text=True,
                        )
                        reference_line(driver, "READY", log)

                        def turn():
                            send(driver, "SEND")
                            reference_line(driver, "VISIBLE", log)
                    else:

                        def focused():
                            send(proc, "FOCUS_PASTE_FIXTURE")
                            return "PI_PASTE_EDITOR_READY" in log.read_text()

                        wait_for(focused, proc, "Missing native composer", log)

                        def turn():
                            send(proc, "TYPE " + PROMPT)
                            send(proc, "ENTER")

                            def visible():
                                send(proc, "TARGET Pasted image reply")
                                return (
                                    "PI_TARGET Pasted image reply " in log.read_text()
                                )

                            wait_for(visible, proc, "Missing visible native reply", log)

                    time.sleep(2)
                    _, active = sample(proc.pid, turn, seconds)
                    rows = [
                        json.loads(line)
                        for f in (agent / "sessions").rglob("*.jsonl")
                        for line in f.read_text().splitlines()
                    ]
                    assistants = [
                        r["message"]
                        for r in rows
                        if r.get("message", {}).get("role") == "assistant"
                    ]
                    assert [m["model"] for m in assistants] == ["big", "scripted"], (
                        assistants
                    )
                    assert any(
                        block.get("text") == REPLY
                        for block in assistants[-1]["content"]
                    )
                    assert (
                        server.seen == ["big", "scripted"]
                        and (project / "notes.txt").read_text()
                        == "written by routed fixture"
                    ), server.seen
                    states = [
                        r["data"]["state"]["phase"]
                        for r in rows
                        if r.get("customType") == "pi.virtual-model-state"
                    ]
                    assert states == ["plan", "build"], states
                    return {
                        "kind": kind,
                        "window": bounds,
                        "physical_requests": server.seen,
                        "route_phases": states,
                        "actual_file_write": True,
                        "active": active,
                    }
                finally:
                    if driver and driver.poll() is None:
                        driver.terminate()
                        driver.wait(timeout=5)
                    if proc.poll() is None:
                        os.killpg(proc.pid, signal.SIGTERM)
                        try:
                            proc.wait(timeout=8)
                        except subprocess.TimeoutExpired:
                            os.killpg(proc.pid, signal.SIGKILL)
                            proc.wait()
    finally:
        server.shutdown()
        server.server_close()


def versions(revision):
    def package_version(path):
        return json.loads((ROOT / path).read_text())["version"]

    return {
        "desktop_version": package_version("package.json"),
        "electron_version": package_version("node_modules/electron/package.json"),
        "reference_sdk_version": package_version(
            "node_modules/@earendil-works/pi-coding-agent/package.json"
        ),
        "native_sdk_revision": subprocess.check_output(
            ["git", "rev-parse", revision + ":native/runtime"], cwd=ROOT, text=True
        ).strip(),
        "processor": subprocess.check_output(
            ["sysctl", "-n", "machdep.cpu.brand_string"], text=True
        ).strip(),
    }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--binary", type=Path, required=True)
    p.add_argument("--worker", type=Path, required=True)
    p.add_argument("--revision", required=True)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--seconds", type=float, default=8)
    p.add_argument("--pairs", type=int, default=3)
    p.add_argument("--first", choices=["rust", "electron"], default="electron")
    args = p.parse_args()
    if platform.system() != "Darwin":
        p.error("This verifier requires macOS CoreGraphics and libproc.")
    binary, worker = args.binary.resolve(), args.worker.resolve()
    data = {
        "reference": REFERENCE,
        "revision": args.revision,
        **versions(args.revision),
        "native_gui_sha256": file_digest(binary),
        "native_worker_sha256": file_digest(worker),
        "reference_main_sha256": file_digest(ROOT / "out/main/index.js"),
        "host": platform.platform(),
        "warmup_s": 2,
        "sample_interval_s": 0.25,
        "active_seconds": args.seconds,
        "fixture": "Original-format auto router, no classifier or cloud credentials. Two physical completions surround a single real write; both windows display the same final assistant text.",
        "cpu": "Endpoint libproc accumulated own and reaped-child CPU, plus sampled live descendants. The local model fixture and input drivers run outside the target process tree.",
        "memory": "Sum across sampled processes. RSS can double-count shared pages. Physical footprint uses proc_pid_rusage.",
        "runs": [],
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    for pair in range(args.pairs):
        order = [args.first, "electron" if args.first == "rust" else "rust"]
        for kind in order if pair % 2 == 0 else reversed(order):
            result = run(kind, binary, worker, args.seconds)
            data["runs"].append({"pair": pair + 1, **result})
            args.output.write_text(json.dumps(data, indent=2) + "\n")
            print(
                kind,
                pair + 1,
                result["active"]["cpu_seconds_including_reaped"],
                flush=True,
            )
    fields = [
        "cpu_percent_one_core_including_reaped",
        "cpu_seconds_including_reaped",
        "median_rss_mib",
        "peak_sampled_rss_mib",
        "median_footprint_mib",
        "peak_sampled_footprint_mib",
        "visible_reply_s",
    ]
    data["medians"] = {
        kind: {
            f: statistics.median(
                row["active"][f] for row in data["runs"] if row["kind"] == kind
            )
            for f in fields
        }
        for kind in ["rust", "electron"]
    }
    args.output.write_text(json.dumps(data, indent=2) + "\n")
    record_display_state(args.output)


if __name__ == "__main__":
    main()
