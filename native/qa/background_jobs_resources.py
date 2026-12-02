"""Compare one real extension streaming the same output into both clients' log tabs."""
import argparse
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import platform
import statistics
import subprocess
import tempfile
import threading
from http.server import ThreadingHTTPServer

import Quartz
from background_jobs_window import gone, update
from paste_resources import file_digest, sample, send
from resources import ROOT, window
from review_line_reference import current
from review_multifile_resources import METRICS, display, native_geometry, set_window
from review_resources import REFERENCE, wait_for
from rpc_turn import ScriptedModel, fixture_env, seed
from terminal_pointer import Electron, Native
from theme_studio import opened

CHILD = """from pathlib import Path
import os, time
Path('job.pid').write_text(str(os.getpid()))
print('Workspace ready', flush=True)
while not Path('start').exists(): time.sleep(.02)
for batch in range(32):
    print(''.join('target %04d completed\\n' % (batch * 64 + row) for row in range(64)), end='', flush=True)
    time.sleep(.08)
print('All 2048 targets finished', flush=True)
time.sleep(60)
"""


@contextmanager
def client(kind, home, agent, project, profile, binary, worker):
    scratch = home / "tmp"
    scratch.mkdir()
    if kind == "electron":
        env = dict(fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"), TMPDIR=str(scratch),
                   PI_DESKTOP_E2E="1", PI_DESKTOP_E2E_PROJECT=str(project))
        log = home / "electron.log"
        with log.open("w") as out, subprocess.Popen(["node", ROOT / "native/qa/background_jobs_reference.cjs", home],
                cwd=ROOT, env=env, stdin=subprocess.PIPE, stdout=out, stderr=out, text=True) as proc:
            try:
                yield proc, log, Electron(proc, log).command
            finally:
                if proc.poll() is None:
                    send(proc, json.dumps({"op": "quit"}))
                    proc.stdin.close()
                    proc.wait(timeout=15)
        return
    with opened(binary, home, project, agent, profile, None, env_overrides={
        "TMPDIR": str(scratch), "PI_DESKTOP_RUNTIME": str(worker),
    }) as (proc, log):
        app = Native(proc, log, home / "frame.png")
        def command(op, value=None):
            if op == "pid":
                return proc.pid
            if op == "launch":
                current(proc, log, "New session", click=True)
                send(proc, "FOCUS_PASTE_FIXTURE")
                send(proc, "TYPE Run the workspace build.")
                send(proc, "ENTER")
            elif op == "marker":
                wait_for(lambda: app.status(value)["visibleText"], proc, "Missing log marker", log)
            else:
                current(proc, log, "Background commands", click=True)
                current(proc, log, ("Open background terminal " if op == "open" else "Stop background job ") + value, click=True)
        yield proc, log, command


def screen_locked():
    return bool(Quartz.CGSessionCopyCurrentDictionary().get("CGSSessionScreenIsLocked", False))


def one(kind, binary, worker, package, geometry):
    server = ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel)
    server.requests = []
    server.fixture_reply = "Started the build."
    server.fixture_tool = ("background_run", {"command": "python3 -u job.py", "timeout": 100})
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-job-bench-") as directory:
            home = Path(directory).resolve()
            agent, project, profile = seed(home, server.server_port)
            update(agent / "settings.json", packages=[str(package)])
            set_window(profile, geometry)
            (project / "job.py").write_text(CHILD)
            with client(kind, home, agent, project, profile, binary, worker) as (proc, log, cmd):
                pid = cmd("pid")
                cmd("launch")
                path = wait_for(lambda: next((p for p in (home / "tmp/pi-background-terminal").glob("bg_*.log")
                    if b"Workspace ready" in p.read_bytes()), None), proc, "Missing background log", log, 30)
                child = int((project / "job.pid").read_text())
                job = path.stem
                cmd("open", value=job)
                cmd("marker", value="Workspace ready")
                wait_for(lambda: window(pid) == geometry, proc, "Window geometry mismatch", log, 8)
                locked = screen_locked()
                def run():
                    (project / "start").touch()
                    cmd("marker", value="All 2048 targets finished")
                _, metrics = sample(pid, run, 8)
                metrics["final_marker_s"] = metrics.pop("visible_reply_s")
                assert window(pid) == geometry
                data = path.read_bytes()
                assert len(data.splitlines()) == 2050
                cmd("stop", value=job)
                wait_for(lambda: gone(child), proc, "Command survived Stop", log)
                assert len(server.requests) == 2
                return dict(app=kind, metrics=metrics, output_bytes=len(data), output_sha256=hashlib.sha256(data).hexdigest(),
                            display=display(geometry), locked_before=locked, locked_after=screen_locked(), provider_requests=len(server.requests))
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    for key in ("desktop", "worker", "package", "output"):
        cli.add_argument(key, type=Path)
    cli.add_argument("--pairs", type=int, default=3)
    args = cli.parse_args()
    binary, worker, package = (p.resolve() for p in (args.desktop, args.worker, args.package))
    geometry = native_geometry(binary, worker)
    report = dict(reference=REFERENCE, reference_main_sha256=file_digest(ROOT / "out/main/index.js"),
                  native_desktop_sha256=file_digest(binary), native_worker_sha256=file_digest(worker),
                  package_version=json.loads((package / "package.json").read_text())["version"], outer_geometry=geometry,
                  host=subprocess.check_output(["sysctl", "-n", "machdep.cpu.brand_string"], text=True).strip(),
                  macos=platform.mac_ver()[0], method="One live background log, two clients, identical extension, local model, window geometry and output. Eight seconds of full process-tree CPU and sampled physical footprint, starting after the log tab displays the initial marker.", runs=[])
    for pair in range(args.pairs):
        for kind in (("electron", "rust") if pair % 2 == 0 else ("rust", "electron")):
            run = one(kind, binary, worker, package, geometry)
            if report["runs"]:
                for key in ("output_sha256", "output_bytes", "display"):
                    assert run[key] == report["runs"][0][key], key
            report["runs"].append(dict(pair=pair + 1, **run))
            args.output.write_text(json.dumps(report, indent=2) + "\n")
            print(pair + 1, kind, run["metrics"]["median_footprint_mib"], run["metrics"]["cpu_percent_one_core_including_reaped"], flush=True)
    report["medians"] = {kind: {key: statistics.median(r["metrics"][key] for r in report["runs"] if r["app"] == kind) for key in METRICS} for kind in ("rust", "electron")}
    args.output.write_text(json.dumps(report, indent=2) + "\n")
