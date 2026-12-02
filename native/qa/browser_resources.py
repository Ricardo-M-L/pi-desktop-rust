"""Paired macOS browser workload. LaunchServices gives each app its own process responsibility."""

import argparse
import ctypes
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import plistlib
import select
import shutil
import signal
import statistics
import subprocess
import tempfile
import threading
import time
import uuid

from resources import ROOT, Usage, seconds_per_mach_tick, window
from rpc_turn import fixture_env, seed

LIB = ctypes.CDLL("/usr/lib/libproc.dylib")
RESPONSIBLE = LIB.responsibility_get_pid_responsible_for_pid
RESPONSIBLE.argtypes = [ctypes.c_int]
RESPONSIBLE.restype = ctypes.c_int


class Pages(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.server.seen.append(self.path)
        name = self.path.strip("/")
        if name.startswith("layout-"):
            self.server.laid_out.add(name[7:])
            self.send_response(204)
            self.end_headers()
            return
        if name not in ("a", "b"):
            self.send_error(404)
            return
        rows = "".join(
            f"<article><b>{name} {n}</b> Project file {n}.rs</article>"
            for n in range(1000)
        )
        html = (
            "<!doctype html><title>Workspace " + name + "</title>"
            "<style>main{display:grid;grid-template-columns:repeat(3,1fr);gap:6px}"
            "article{padding:10px;border:1px solid #aaa;font:14px system-ui}</style><main>"
            + rows
            + "</main><script>addEventListener('load',()=>{"
            "const rows=document.querySelectorAll('article');"
            "const first=rows[0].getBoundingClientRect(),last=rows[999].getBoundingClientRect();"
            "if(rows.length===1000&&first.width>50&&last.bottom>first.bottom&&"
            "getComputedStyle(document.querySelector('main')).display==='grid')"
            "fetch('/layout-" + name + "')})</script>"
        ).encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html;charset=utf-8")
        self.send_header("Content-Length", str(len(html)))
        self.end_headers()
        self.wfile.write(html)


def usage(pid):
    data = subprocess.check_output(
        ["ps", "-A", "-o", "pid=,ppid=,rss=,comm="], text=True
    )
    rows = {}
    for line in data.splitlines():
        p, parent, rss, exe = line.split(None, 3)
        rows[int(p)] = (int(parent), int(rss), Path(exe).name)
    if pid not in rows:
        raise RuntimeError("Application exited")
    ids = {pid}
    services = {}
    for p, (_, _, name) in rows.items():
        if name.startswith("com.apple.WebKit.") and RESPONSIBLE(p) == pid:
            ids.add(p)
            services[p] = name
    while True:
        children = {p for p, (parent, *_) in rows.items() if parent in ids}
        if children <= ids:
            break
        ids.update(children)
    physical = 0
    cpu = {}
    for p in ids:
        sample = Usage()
        if LIB.proc_pid_rusage(p, 0, ctypes.byref(sample)) != 0:
            raise RuntimeError(f"Cannot measure physical footprint of {p}")
        physical += sample.footprint
        cpu[p] = (sample.user + sample.system) * seconds_per_mach_tick()
    return (
        cpu,
        sum(rows[p][1] for p in ids) / 1024,
        physical / 1024**2,
        services,
    )


def applications(bundle):
    with (bundle / "Contents/Info.plist").open("rb") as f:
        executable = plistlib.load(f)["CFBundleExecutable"]
    binary = str((bundle / "Contents/MacOS" / executable).resolve())
    result = subprocess.check_output(["ps", "-A", "-o", "pid=,comm="], text=True)
    return {
        int(row[0])
        for line in result.splitlines()
        if len(row := line.split(None, 1)) == 2 and row[1] == binary
    }


def native_bundle(root, qa_binary, *, clone=False):
    path = root / "Pi Browser Benchmark.app"
    source = ROOT / "target/release/pi Desktop.app"
    if clone:
        subprocess.run(["cp", "-cR", source, path], check=True)
    else:
        shutil.copytree(source, path)
    info = path / "Contents/Info.plist"
    with info.open("rb") as f:
        meta = plistlib.load(f)
    meta["CFBundleIdentifier"] = "local.pi.browser-benchmark." + uuid.uuid4().hex
    with info.open("wb") as f:
        plistlib.dump(meta, f)
    desktop = path / "Contents/MacOS/pi-desktop"
    if clone:
        desktop.unlink()
        subprocess.run(["cp", "-c", qa_binary, desktop], check=True)
    else:
        shutil.copy2(qa_binary, desktop)
    subprocess.run(
        ["codesign", "--force", "--deep", "--sign", "-", str(path)],
        check=True,
        capture_output=True,
    )
    return path


def run(kind, root, bundle, server, seconds, warmup, workload=None):
    server.laid_out.clear()
    server.seen.clear()
    agent, project, profile = seed(root, 1)
    env = {
        **fixture_env(agent),
        "HOME": str(root),
        "XDG_CONFIG_HOME": str(root / ".config"),
    }
    if workload:
        workload.setup(root, profile, env)
    stream = root / "control.fifo"
    os.mkfifo(stream)
    fd = os.open(stream, os.O_RDWR | os.O_NONBLOCK)
    output = root / "app.log"
    errors = root / "errors.log"
    native = kind == "rust"
    args = (
        ["--agent-dir", agent, "--data-dir", profile, "--project", project]
        if native
        else [
            workload.electron_entry if workload else ROOT / "out/main/index.js",
            "--user-data-dir=" + str(profile),
            "--remote-debugging-port=0",
            "--lang=en-US",
        ]
    )
    if native:
        env["PI_DESKTOP_QA_INPUT"] = "1"
    base = "http://127.0.0.1:" + str(server.server_port) + "/"
    launch = [
        "open",
        "-n",
        "-W",
        "-a",
        bundle,
        "--stdin",
        stream,
        "--stdout",
        output,
        "--stderr",
        errors,
    ]
    for k, v in env.items():
        launch.extend(["--env", k + "=" + v])
    before = applications(bundle)
    if native:
        proc = subprocess.Popen(
            [*launch, "--args", *args],
            env=env,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
        pid = None
    else:
        with output.open("wb") as out, errors.open("wb") as err:
            proc = subprocess.Popen(
                [bundle / "Contents/MacOS/Electron", *args],
                cwd=project,
                env=env,
                stdin=subprocess.DEVNULL,
                stdout=out,
                stderr=err,
                start_new_session=True,
            )
        pid = proc.pid
    driver = None

    def send(message):
        if native:
            os.write(fd, (message + "\n").encode())
        else:
            driver.stdin.write(message + "\n")
            driver.stdin.flush()

    def wait_for(fn, label, timeout=30):
        end = time.monotonic() + timeout
        while time.monotonic() < end:
            if proc.poll() is not None:
                break
            result = fn()
            if result:
                return result
            time.sleep(0.06)
        log = errors.read_text(errors="replace")[-800:] if errors.exists() else ""
        raise RuntimeError(f"{kind}: {label}. {log}")

    try:
        if native:
            pid = wait_for(
                lambda: next(iter(applications(bundle) - before), None),
                "LaunchServices did not register the new app",
            )
        bounds = wait_for(lambda: window(pid), "No visible desktop window")
        if native:

            def target():
                send("TARGET Browser")
                return output.exists() and "PI_TARGET Browser " in output.read_text(
                    errors="replace"
                )

            wait_for(target, "No browser button")

        else:
            with errors.open("a") as log:
                driver = subprocess.Popen(
                    ["node", ROOT / "native/qa/browser_reference.cjs", str(profile)],
                    env=env,
                    cwd=ROOT,
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    stderr=log,
                    text=True,
                )
            if (
                not select.select([driver.stdout], [], [], 35)[0]
                or driver.stdout.readline().strip() != "APP_READY"
            ):
                raise RuntimeError(
                    "Reference browser did not open. "
                    + errors.read_text(errors="replace")[-900:]
                )
        if workload:
            return workload.measure(kind, root, pid, send, wait_for, output, driver, base, seconds, warmup)
        time.sleep(warmup)
        prev, _, _, _ = usage(pid)
        samples = []
        services = {}
        cpu = 0.0
        started = time.monotonic()
        if native:
            send("CLICK Browser")

            def address_ready():
                send("TARGET Address or search")
                return "PI_TARGET Address or search " in output.read_text(
                    errors="replace"
                )

            wait_for(address_ready, "No address bar")
        else:
            send("OPEN")
            if (
                not select.select([driver.stdout], [], [], 30)[0]
                or driver.stdout.readline().strip() != "PANEL_READY"
            ):
                raise RuntimeError(
                    "The reference browser panel did not open. "
                    + errors.read_text(errors="replace")[-900:]
                )
        panel_at = time.monotonic()
        settled, _, _, _ = usage(pid)
        panel_cpu = sum(max(0.0, v - prev.get(p, 0.0)) for p, v in settled.items())
        cpu = panel_cpu
        prev = settled
        destination = "a"
        breakdown = {}

        def navigate(page):
            if native:
                send(
                    "CLICK Address or search\nSELECT_ALL\nTYPE "
                    + base
                    + page
                    + "\nENTER"
                )
            else:
                send(base + page)

        navigate(destination)
        finished = None
        while time.monotonic() - started < seconds:
            time.sleep(0.30)
            now, rss, physical, helpers = usage(pid)
            services.update(helpers)
            for p, v in now.items():
                delta = max(0.0, v - prev.get(p, 0.0))
                group = helpers.get(p, "app" if p == pid else "app descendants")
                breakdown[group] = breakdown.get(group, 0.0) + delta
                cpu += delta
            prev = now
            samples.append(
                {
                    "rss_mib": round(rss, 2),
                    "footprint_mib": round(physical, 2),
                    "processes": len(now),
                }
            )
            if destination == "a" and "a" in server.laid_out:
                destination = "b"
                navigate(destination)
            if finished is None and "b" in server.laid_out:
                finished = round(time.monotonic() - started, 3)
        elapsed = time.monotonic() - started
        if not finished:
            if native:
                send("BROWSER_STATUS")
                time.sleep(0.15)
            raise RuntimeError(
                f"{kind}: pages did not complete DOM and CSS layout. Requests {server.seen}, helpers {services}, "
                f"output {output.read_text(errors='replace')[-1300:]}, "
                f"errors {errors.read_text(errors='replace')[-500:]}"
            )
        if native and not any("WebContent" in name for name in services.values()):
            raise RuntimeError(
                f"No WebKit content process attributable to native pid {pid}. Helpers {services}"
            )
        return {
            "application": kind,
            "window": bounds,
            "cpu_percent_one_core": round(cpu / elapsed * 100, 3),
            "median_rss_mib": round(
                statistics.median(v["rss_mib"] for v in samples), 2
            ),
            "median_footprint_mib": round(
                statistics.median(v["footprint_mib"] for v in samples), 2
            ),
            "cpu_seconds": round(cpu, 3),
            "panel_cpu_seconds": round(panel_cpu, 3),
            "panel_open_s": round(panel_at - started, 3),
            "navigation_cpu_seconds_by_group": {
                k: round(v, 3) for k, v in breakdown.items()
            },
            "completion_sample_s": finished,
            "elapsed_s": round(elapsed, 3),
            "webkit_helpers": sorted(services.values()),
            "samples": samples,
        }
    finally:
        os.close(fd)
        if driver:
            driver.stdin.close()
            try:
                driver.wait(timeout=3)
            except subprocess.TimeoutExpired:
                driver.terminate()
                driver.wait(timeout=5)
        if pid is not None and pid in applications(bundle):
            os.kill(pid, signal.SIGTERM)
        try:
            proc.wait(timeout=8)
        except subprocess.TimeoutExpired:
            proc.terminate()
            proc.wait(timeout=5)


def screen_locked():
    import Quartz

    info = Quartz.CGSessionCopyCurrentDictionary() or {}
    return bool(info.get("CGSSessionScreenIsLocked", False))


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--pairs", type=int, default=3)
    p.add_argument("--seconds", type=float, default=15)
    p.add_argument("--warmup", type=float, default=7)
    p.add_argument("--output", type=Path, required=True)
    p.add_argument("--binary", type=Path, default=ROOT / "target/release/pi-desktop-qa")
    p.add_argument(
        "--source-revision",
        default="HEAD",
        help="Checkout used to build the test binary",
    )
    args = p.parse_args()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Pages)
    server.laid_out = set()
    server.seen = []
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-browser-perf-") as tmp:
            root = Path(tmp).resolve()
            native = native_bundle(root, args.binary)
            reference = ROOT / "node_modules/electron/dist/Electron.app"
            report = {
                "host": platform.platform(),
                "checkout": subprocess.check_output(
                    ["git", "rev-parse", args.source_revision], cwd=ROOT, text=True
                ).strip(),
                "upstream": "3bad5f9527e94c8b7035b8144e3c5d25b6aff75a",
                "sha256": hashlib.sha256(
                    (native / "Contents/MacOS/pi-desktop").read_bytes()
                ).hexdigest(),
                "source_sha256": hashlib.sha256(args.binary.read_bytes()).hexdigest(),
                "screen_locked": screen_locked(),
                "workload": "Open the browser panel from a settled workspace, then perform two consecutive same-tab navigations to loopback pages. Each page confirms CSS grid layout of 1000 DOM articles on load. Compositor presentation is not measured.",
                "warmup_s": args.warmup,
                "measurement_s": args.seconds,
                "runs": [],
            }
            for pair in range(args.pairs):
                for kind in (
                    ["electron", "rust"] if pair % 2 == 0 else ["rust", "electron"]
                ):
                    with tempfile.TemporaryDirectory(dir=root) as profile:
                        result = run(
                            kind,
                            Path(profile),
                            native if kind == "rust" else reference,
                            server,
                            args.seconds,
                            args.warmup,
                        )
                    report["runs"].append(result)
                    args.output.parent.mkdir(parents=True, exist_ok=True)
                    args.output.write_text(json.dumps(report, indent=2) + "\n")
                    print(
                        kind,
                        {
                            k: result[k]
                            for k in (
                                "median_rss_mib",
                                "median_footprint_mib",
                                "cpu_percent_one_core",
                                "webkit_helpers",
                            )
                        },
                        flush=True,
                    )
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main()
