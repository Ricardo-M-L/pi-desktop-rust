"""Measure the same visible 250-skill catalog searches in alternating macOS desktops."""
import argparse
import json
import os
import platform
import signal
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

from models_resources import target
from paste_resources import file_digest, reference_line, sample, send
from resources import ROOT
from review_resources import REFERENCE, record_display_state
from rpc_turn import fixture_env, seed
from skill_transfer import skill, skills_state
from theme_studio import opened

COUNT = 250
QUERIES = [("study-0249", 1), ("", COUNT), ("category-3", 25), ("", COUNT),
           ("absent-fixture-zz", 0), ("", COUNT)] * 2


def seed_skills(home):
    agent, project, profile = seed(home, 1)
    config = profile / "pi-desktop.json"
    data = json.loads(config.read_text())
    data.pop("currentProject", None)
    data["recentProjects"] = []
    config.write_text(json.dumps(data))
    for i in range(COUNT):
        name = f"study-{i:04}"
        file = agent / "skills" / name / "SKILL.md"
        file.parent.mkdir(parents=True)
        file.write_text(skill(name, f"Reference material category-{i % 10}"))
    return agent, project, profile


def measure(pid, apply, seconds):
    time.sleep(2)

    def search():
        for query, count in QUERIES:
            apply(query, count)

    _, active = sample(pid, search, seconds)
    _, settled = sample(pid, lambda: None, 3)
    return {"active": active, "settled": settled}


def run(kind, binary, worker, seconds):
    with tempfile.TemporaryDirectory(prefix="pi-skills-performance-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed_skills(home)
        if kind == "rust":
            with opened(binary, home, None, agent, profile, None,
                        env_overrides={"PI_DESKTOP_RUNTIME":str(worker)}) as (proc, log):
                target(proc, log, "Settings", click=True)
                target(proc, log, "Settings Skills", click=True)
                skills_state(proc, log, visible=COUNT, total=COUNT)
                target(proc, log, "Search skills", click=True)
                def apply(query, count):
                    send(proc, "SELECT_ALL")
                    if query:
                        send(proc, "TYPE " + query)
                    else:
                        send(proc, "BACKSPACE")
                    skills_state(proc, log, visible=count, query=query)
                return measure(proc.pid, apply, seconds)
        env = {**fixture_env(agent), "HOME":str(home), "XDG_CONFIG_HOME":str(home / ".config")}
        args = [ROOT / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron",
                ROOT / "out/main/index.js", "--user-data-dir=" + str(profile), "--lang=en-US",
                "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0"]
        log = home / "electron.log"
        with log.open("w") as output:
            proc = subprocess.Popen(args, cwd=project, env=env, start_new_session=True,
                                    stdout=output, stderr=output)
            try:
                with subprocess.Popen(["node", ROOT/"native/qa/skill_search_reference.cjs",profile,str(COUNT)],
                                      cwd=ROOT, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                      stderr=output, text=True) as driver:
                    try:
                        reference_line(driver, "READY", log)
                        def apply(query, count):
                            send(driver, json.dumps({"query":query,"count":count}))
                            reference_line(driver, "VISIBLE", log)
                        return measure(proc.pid, apply, seconds)
                    finally:
                        if driver.poll() is None:
                            driver.terminate()
            finally:
                if proc.poll() is None:
                    os.killpg(proc.pid, signal.SIGTERM)
                    proc.wait(timeout=10)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--revision", required=True)
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=8)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.pairs < 1 or args.seconds <= 0:
        parser.error("Pair count and duration must be positive")
    binary, worker = args.binary.resolve(), args.worker.resolve()
    revision = subprocess.check_output(
        ["git", "rev-parse", args.revision], cwd=ROOT, text=True
    ).strip()
    results = []
    data = {
        "reference": REFERENCE, "native": revision, "macos": platform.mac_ver()[0],
        "arch": platform.machine(), "binary_sha256": file_digest(binary),
        "worker_sha256": file_digest(worker),
        "electron_main_sha256": file_digest(ROOT / "out/main/index.js"),
        "electron_version": json.loads((ROOT / "node_modules/electron/package.json").read_text())["version"],
        "skill_count": COUNT, "queries": QUERIES, "warmup_seconds": 2,
        "active_seconds": args.seconds, "settled_seconds": 3,
        "measurement": (
            "The fixed active window starts with the search field focused. Both drivers await "
            "the actual filtered row count after each replacement. Native status requests "
            "repaint the UI and CDP polls the Electron DOM. CPU includes the application "
            "process tree and reaped children. External driver acknowledgement time includes "
            "different polling intervals. Drivers are outside the sampled process trees."
        ),
        "runs": results,
    }
    for index in range(args.pairs):
        order = ("rust", "electron") if index % 2 == 0 else ("electron", "rust")
        for kind in order:
            item = run(kind, binary, worker, args.seconds)
            results.append({"pair": index + 1, "kind": kind, **item})
            args.output.write_text(json.dumps(data, indent=2) + "\n")
            print(kind, index + 1, item["active"]["cpu_seconds_including_reaped"], flush=True)

    medians = {}
    metrics = ("cpu_seconds_including_reaped", "median_rss_mib", "median_footprint_mib", "visible_reply_s")
    for kind in ("rust", "electron"):
        runs = [r for r in results if r["kind"] == kind]
        medians[kind] = {
            phase: {key: statistics.median(r[phase][key] for r in runs) for key in metrics}
            for phase in ("active", "settled")
        }
    data["medians"] = medians
    args.output.write_text(json.dumps(data, indent=2) + "\n")
    record_display_state(args.output)


if __name__ == "__main__":
    main()
