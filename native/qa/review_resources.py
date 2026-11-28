"""Alternate real Rust and Electron review windows, stage one hunk, and inspect Git's index.

Supply a release binary built with --features qa-input, and run with /usr/bin/python3 on macOS.
"""
import argparse
from concurrent.futures import ThreadPoolExecutor
import ctypes
import hashlib
import json
import os
from pathlib import Path
import platform
import select
import signal
import statistics
import subprocess
import sys
import tempfile
import time

from resources import ROOT, Usage, footprint, processes, window
from rpc_turn import fixture_env, seed

NAME = "00-review-target.txt"
REFERENCE = "3bad5f9527e94c8b7035b8144e3c5d25b6aff75a"

class UsageWithChildren(Usage):
    _fields_ = [(field, ctypes.c_uint64) for field in (
        "child_user", "child_system", "child_idle_wakeups", "child_interrupt_wakeups",
        "child_pageins", "child_elapsed")]


def endpoint_cpu(pids):
    # rusage_info_v1 includes reaped children, e.g. git apply processes shorter than a ps sample.
    lib = ctypes.CDLL("/usr/lib/libproc.dylib")
    system = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
    ratio = (ctypes.c_uint32 * 2)()
    if system.mach_timebase_info(ctypes.byref(ratio)):
        raise RuntimeError("Cannot determine Mach timebase")
    ticks = 0
    for pid in pids:
        item = UsageWithChildren()
        if lib.proc_pid_rusage(pid, 1, ctypes.byref(item)):
            raise RuntimeError(f"Cannot read CPU accounting for {pid} at sample boundary")
        ticks += item.user + item.system + item.child_user + item.child_system
    return ticks * ratio[0] / ratio[1] / 1e9


def git(project, *args, data=None):
    return subprocess.check_output(
        ["git", "-C", project, "-c", "user.name=Pi QA", "-c", "user.email=qa@example.invalid",
         "-c", "core.hooksPath=/dev/null", "-c", "commit.gpgSign=false", *args],
        input=data, env={**os.environ, "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"},
    )


def fixture(project):
    rows = [f"unchanged context {i:04d}\n" for i in range(160)]
    a = ["PI_STAGE_A\n"] + [f"first block {i:04d} adds a project configuration entry\n" for i in range(1024)]
    b = ["PI_KEEP_B\n"] + [f"second block {i:04d} adds a project test case\n" for i in range(1024)]
    contents = lambda lines: "".join(lines).encode()
    base = contents(rows)
    staged = contents(rows[:2] + a + rows[2:])
    worktree = contents(rows[:2] + a + rows[2:123] + b + rows[123:])
    git(project, "init", "--quiet")
    path = project / NAME
    path.write_bytes(base)
    extra = [project / f"companion-{i}.txt" for i in range(3)]
    for item in extra:
        item.write_text("original companion\n")
    git(project, "add", "--all")
    git(project, "commit", "--quiet", "-m", "Baseline review fixture")
    path.write_bytes(worktree)
    for item in extra:
        item.write_text("changed companion\n")
    assert len([l for l in git(project, "diff", "--", NAME).splitlines() if l.startswith(b"@@ ")]) == 2
    return base, staged, worktree


def verify(project, expected):
    base, selected, working = expected
    assert git(project, "show", f"HEAD:{NAME}") == base, "baseline commit changed"
    actual = git(project, "show", f":{NAME}")
    assert actual == selected, "index differs from the exact bytes of hunk 1"
    assert (project / NAME).read_bytes() == working, "working tree was mutated"
    assert git(project, "diff", "--cached", "--name-only").splitlines() == [NAME.encode()]
    remaining = git(project, "diff", "--", NAME)
    assert b"+PI_KEEP_B\n" in remaining and b"+PI_STAGE_A\n" not in remaining
    return {key: git(project, "hash-object", "--stdin", data=value).decode().strip()
            for key, value in [("head_blob", base), ("index_blob", actual), ("worktree_blob", working)]}


def wait_for(check, proc, label, log, timeout=25):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline and proc.poll() is None:
        result = check()
        if result:
            return result
        time.sleep(.04)
    raise RuntimeError(f"{label}; exited={proc.poll()}; {log.read_text(errors='replace')[-1800:]}")


def drive_native(proc, log):
    def send(command):
        proc.stdin.write(command + "\n")
        proc.stdin.flush()

    def target(label, click=False):
        offset = log.stat().st_size
        def recognized():
            send("TARGET " + label)
            with log.open("rb") as output:
                output.seek(offset)
                return ("PI_TARGET " + label + " ").encode() in output.read()
        wait_for(recognized, proc, f"Missing visible control {label}", log, 10)
        if click:
            send("CLICK " + label)

    target("Review changes", True)
    target("Review scope Git", True)
    target("Review Unstaged " + NAME, True)
    target("Review Unstaged PI_STAGE_A")
    target("Stage hunk 1", True)
    target("Review Staged " + NAME, True)
    target("Review Staged PI_STAGE_A")


def run(app, home, native_binary, seconds, warmup):
    agent, project, profile = seed(home, 1)
    expected = fixture(project)
    env = {**fixture_env(agent), "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config"),
           "GIT_CONFIG_GLOBAL": os.devnull, "GIT_CONFIG_NOSYSTEM": "1"}
    rust = app == "rust"
    if rust:
        binary = native_binary
        args = [binary, "--project", project, "--data-dir", profile, "--agent-dir", agent]
        env["PI_DESKTOP_QA_INPUT"] = "1"
    else:
        binary = ROOT / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron"
        args = [binary, ROOT / "out/main/index.js", "--user-data-dir=" + str(profile),
                "--lang=en-US", "--remote-debugging-port=0"]
    log = home / "app.log"
    driver = None
    with log.open("w") as out:
        proc = subprocess.Popen(args, env=env, cwd=project, stdin=subprocess.PIPE, stdout=out,
                                stderr=out, text=True, start_new_session=True)
        try:
            bounds = wait_for(lambda: window(proc.pid), proc, "No desktop window", log)
            if rust:
                def ready():
                    proc.stdin.write("TARGET Review changes\n")
                    proc.stdin.flush()
                    return "PI_TARGET Review changes " in log.read_text(errors="replace")
                wait_for(ready, proc, "Review shortcut not ready", log)
            else:
                driver = subprocess.Popen(["node", ROOT / "native/qa/review_reference.cjs", profile],
                                          cwd=ROOT, env=env, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                                          stderr=out, text=True)
                if not select.select([driver.stdout], [], [], 35)[0] or driver.stdout.readline().strip() != "READY":
                    raise RuntimeError("Electron driver not ready: " + log.read_text(errors="replace")[-1600:])
            time.sleep(warmup)
            prev = processes(proc.pid)
            baseline_cpu = endpoint_cpu(prev)
            cpu, completion = 0., None
            samples = []
            start = time.monotonic()
            with ThreadPoolExecutor(max_workers=1) as pool:
                if rust:
                    action = pool.submit(drive_native, proc, log)
                else:
                    def reference():
                        driver.stdin.write("REVIEW\n")
                        driver.stdin.flush()
                        if not select.select([driver.stdout], [], [], 35)[0] or driver.stdout.readline().strip() != "RENDERED":
                            raise RuntimeError("Reference UI did not display staged content: " + log.read_text(errors="replace")[-1600:])
                    action = pool.submit(reference)
                while (elapsed := time.monotonic() - start) < seconds:
                    time.sleep(min(.25, seconds - elapsed))
                    current = processes(proc.pid)
                    cpu += sum(max(0, t - prev.get(p, (0, 0))[1]) for p, (_, t) in current.items())
                    prev = current
                    elapsed = time.monotonic() - start
                    samples.append({"t": round(elapsed, 3), "rss_mib": round(sum(r for r, _ in current.values()) / 1024, 2),
                                    "footprint_mib": round(footprint(current), 2), "processes": len(current)})
                    if action.done() and completion is None:
                        action.result()
                        completion = round(elapsed, 3)
                if completion is None:
                    action.result(timeout=35)
                    raise RuntimeError(f"{app} failed to display the staged hunk within {seconds} s")
                cpu_with_children = endpoint_cpu(processes(proc.pid)) - baseline_cpu
            blobs = verify(project, expected)
            return {"application": app, "window": bounds, "sample_seconds": round(elapsed, 3),
                    "visible_staged_hunk_sample_s": completion, "cpu_seconds": round(cpu, 3),
                    "cpu_percent_one_core": round(cpu / elapsed * 100, 2),
                    "cpu_seconds_including_reaped": round(cpu_with_children, 3),
                    "cpu_percent_one_core_including_reaped": round(cpu_with_children / elapsed * 100, 2),
                    "median_rss_mib": round(statistics.median(s["rss_mib"] for s in samples), 2),
                    "peak_sampled_rss_mib": max(s["rss_mib"] for s in samples),
                    "median_footprint_mib": round(statistics.median(s["footprint_mib"] for s in samples), 2),
                    "peak_sampled_footprint_mib": max(s["footprint_mib"] for s in samples),
                    **blobs, "samples": samples}
        finally:
            if driver and driver.poll() is None:
                driver.terminate()
                driver.wait(timeout=5)
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                try:
                    proc.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    os.killpg(proc.pid, signal.SIGKILL)
                    proc.wait()


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/pi-desktop-review-qa")
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--revision", help="Checked-out source revision used to build the supplied binary")
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=12.)
    parser.add_argument("--warmup", type=float, default=5.)
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("The benchmark needs macOS CoreGraphics and libproc")
    binary = args.binary.resolve()
    report = {"reference": REFERENCE, "checkout": git(ROOT, "rev-parse", args.revision or "HEAD").decode().strip(),
              "native_binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
              "reference_main_sha256": hashlib.sha256((ROOT / "out/main/index.js").read_bytes()).hexdigest(),
              "host": platform.platform(), "fixture": {"changed_files": 4, "target_hunks": 2,
              "target_additions": 2050, "staged_additions": 1025}, "warmup_s": args.warmup,
              "sample_interval_s": .25, "cpu_source": "Live sampled process tree cumulative CPU; short-lived Git processes may exit between samples.",
              "cpu_including_reaped_source": "Endpoint delta of summed proc_pid_rusage v1 own and reaped-child CPU across each live process tree, converted from Mach ticks.",
              "rss_source": "Summed live process RSS; shared pages can be counted more than once.",
              "footprint_source": "Summed proc_pid_rusage physical footprint for sampled descendants.",
              "runs": []}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    for pair in range(args.pairs):
        for app in (["electron", "rust"] if pair % 2 == 0 else ["rust", "electron"]):
            with tempfile.TemporaryDirectory(prefix="pi-review-qa-") as tmp:
                result = run(app, Path(tmp).resolve(), binary, args.seconds, args.warmup)
            report["runs"].append(result)
            args.output.write_text(json.dumps(report, indent=2) + "\n")
            print(app, {k: result[k] for k in ("visible_staged_hunk_sample_s", "cpu_percent_one_core", "median_footprint_mib")}, flush=True)
    record_display_state(args.output)


def record_display_state(output):
    import Quartz
    session = Quartz.CGSessionCopyCurrentDictionary() or {}
    report = json.loads(output.read_text())
    report["screen_locked_at_report_completion"] = bool(session.get("CGSSessionScreenIsLocked", False))
    report["display_evidence"] = "CoreGraphics window, on-screen layout bounds and normal UI hit testing; no screen pixels captured."
    output.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
