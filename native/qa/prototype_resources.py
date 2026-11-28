"""Measure rendering and a single DOM interaction in real Canvas prototype windows on macOS."""

import argparse
import hashlib
import json
import os
import platform
import plistlib
import signal
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

from browser_resources import applications, native_bundle, usage
from paste_resources import file_digest, reference_line, send
from review_resources import REFERENCE, record_display_state
from rpc_turn import fixture_env, seed

from resources import ROOT, window

CODE = """
import React, {useState, useEffect} from 'react'
import {Badge} from './Badge'
import {Sparkles} from 'lucide-react'
export default function App(){
  const [n, setN] = useState<number>(0)
  useEffect(() => {
    const button=document.getElementById('bench-button')!
    if(n===0) { button.click(); return }
    const style=getComputedStyle(button)
    if(n!==1 || button.textContent!=='count 1' || style.paddingLeft!=='24px' ||
        style.backgroundColor!=='rgb(26, 43, 60)' || !button.querySelector('svg path') ||
        button.getBoundingClientRect().width < 20) return
    button.dataset.verified='yes'
    parent.postMessage('pi-qa-preview-reacted','*')
  },[n])
  return <button id="bench-button" className="p-6 bg-[#1a2b3c]" onClick={()=>setN(n+1)}>
      <Sparkles size={20}/><Badge n={n}/>
    </button>
}
"""
BADGE = "export function Badge({n}: {n:number}) {return <span>count {n}</span>}"


def fixture():
    return {
        "id": "qa-prototype",
        "title": "TSX counter",
        "kind": "html",
        "source": "agent",
        "pinned": True,
        "createdAt": 1,
        "updatedAt": 1,
        "sessionFile": None,
        "payload": {"mode": "react", "code": CODE, "files": {"Badge.tsx": BADGE}},
    }


def run(kind, mode, surface, home, bundle, warmup, seconds, expect_csp_failure=False):
    import select
    import threading

    from review_resources import endpoint_cpu

    agent, project, profile = seed(home, 1)
    env = {
        **fixture_env(agent),
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / ".config"),
    }
    native = kind == "rust"
    output, errors = home / "application.log", home / "errors.log"
    surface_path = home / "surface.json"
    surface_path.write_text(json.dumps(surface))
    if native:
        (profile / "native-canvas-state.json").write_text(
            json.dumps(
                {"surfaces": [surface], "activeSurfaceId": surface["id"], "grid": False}
            )
        )
    proc = driver = pid = fifo = None
    try:
        if native:
            env["PI_DESKTOP_QA_INPUT"] = "1"
            fifo_path = home / "input.fifo"
            os.mkfifo(fifo_path)
            fifo = os.open(fifo_path, os.O_RDWR | os.O_NONBLOCK)
            args = [
                "open",
                "-n",
                "-W",
                "-a",
                bundle,
                "--stdin",
                fifo_path,
                "--stdout",
                output,
                "--stderr",
                errors,
            ]
            for key, value in env.items():
                args.extend(["--env", key + "=" + value])
            before = applications(bundle)
            proc = subprocess.Popen(
                [
                    *args,
                    "--args",
                    "--project",
                    project,
                    "--agent-dir",
                    agent,
                    "--data-dir",
                    profile,
                ],
                env=env,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
            )
        else:
            with output.open("w") as out, errors.open("w") as err:
                proc = subprocess.Popen(
                    [
                        bundle / "Contents/MacOS/Electron",
                        ROOT / "out/main/index.js",
                        "--user-data-dir=" + str(profile),
                        "--remote-debugging-port=0",
                        "--lang=en-US",
                    ],
                    cwd=project,
                    env=env,
                    stdout=out,
                    stderr=err,
                    start_new_session=True,
                )
            pid = proc.pid

        def wait(fn, description, timeout=25):
            deadline = time.monotonic() + timeout
            while time.monotonic() < deadline and proc.poll() is None:
                result = fn()
                if result:
                    return result
                time.sleep(0.05)
            details = (
                errors.read_text(errors="replace")[-1000:] if errors.exists() else ""
            )
            raise RuntimeError(f"{kind}: {description}. {details}")

        if native:
            pid = wait(
                lambda: next(iter(applications(bundle) - before), None),
                "LaunchServices process missing",
            )
        bounds = wait(lambda: window(pid), "No visible project window")
        if native:

            def target_ready():
                os.write(fifo, b"TARGET Open Canvas\n")
                return output.exists() and "PI_TARGET Open Canvas " in output.read_text(
                    errors="replace"
                )

            wait(target_ready, "Canvas launcher missing")
        else:
            with errors.open("a") as err:
                driver = subprocess.Popen(
                    [
                        "node",
                        ROOT / "native/qa/canvas_reference.cjs",
                        profile,
                        surface_path,
                    ],
                    cwd=ROOT,
                    env=env,
                    stdin=subprocess.PIPE,
                    stdout=subprocess.PIPE,
                    stderr=err,
                    text=True,
                )
            reference_line(driver, "READY", errors)
        observed_errors = []

        def action():
            if native:
                os.write(fifo, b"CLICK Open Canvas\n")
                wait(
                    lambda: (
                        "PI_FILE_PREVIEW_REACTED" in output.read_text(errors="replace")
                    ),
                    "React did not update the DOM",
                    12,
                )
            else:
                send(driver, "CANVAS")
                if (
                    not select.select([driver.stdout], [], [], 18)[0]
                    or driver.stdout.readline().strip() != "RENDERED"
                ):
                    details = errors.read_text(errors="replace")
                    if (
                        expect_csp_failure
                        and "沙箱报错" in details
                        and "'unsafe-eval' is not an allowed source" in details
                    ):
                        for line in details.splitlines():
                            if (
                                "Evaluating a string as JavaScript violates" in line
                                and "unsafe-eval" in line
                            ):
                                observed_errors.append(line.strip()[:350])
                                break
                        return "csp_failure"
                    raise RuntimeError(
                        "Reference React DOM did not finish. " + details[-1600:]
                    )
            return "rendered"

        if expect_csp_failure:
            outcome = action()
            reason = (
                "Electron reported that evaluating the compiled string violates script-src 'unsafe-inline'."
                if outcome == "csp_failure"
                else "Direct TSX rendered."
            )
            return {
                "application": kind,
                "mode": mode,
                "outcome": outcome,
                "evidence": reason,
                "observed_runtime_errors": observed_errors,
                "source_checks": [
                    "packages/shared/canvas-types.ts (mode, code, html, filePath and virtual files)",
                    "src/renderer/src/features/canvas/surfaces/sandbox-html-surface.tsx (source selection, compile and mount)",
                ],
                "window": bounds,
            }
        time.sleep(warmup)
        prev, _, _, _ = usage(pid)
        cpu_start = endpoint_cpu(prev)
        cpu = 0.0
        helpers = {}
        samples = []
        completion = []
        failure = []
        started = time.monotonic()

        def drive():
            try:
                action()
                completion.append(time.monotonic() - started)
            except (OSError, RuntimeError, subprocess.SubprocessError) as e:
                failure.append(str(e))

        thread = threading.Thread(target=drive, daemon=True)
        thread.start()
        while time.monotonic() - started < seconds:
            current, rss, physical, services = usage(pid)
            helpers.update(services)
            cpu += sum(max(0.0, t - prev.get(p, 0.0)) for p, t in current.items())
            prev = current
            samples.append(
                {
                    "t": round(time.monotonic() - started, 3),
                    "rss_mib": round(rss, 2),
                    "footprint_mib": round(physical, 2),
                    "processes": len(current),
                }
            )
            time.sleep(0.25)
        end, rss, physical, services = usage(pid)
        elapsed = time.monotonic() - started
        cpu += sum(max(0.0, t - prev.get(p, 0.0)) for p, t in end.items())
        cpu_with_children = endpoint_cpu(end) - cpu_start
        helpers.update(services)
        thread.join(timeout=12)
        if failure or not completion or completion[0] > elapsed:
            raise RuntimeError(f"Unverified measurement: {failure or completion}")
        if native and not any("WebContent" in name for name in helpers.values()):
            raise RuntimeError("WebContent responsibility accounting failed")
        return {
            "application": kind,
            "mode": mode,
            "dom": "count 1 with 24px padding, RGB(26,43,60) and an SVG path",
            "window": bounds,
            "verified_dom_s": round(completion[0], 3),
            "seconds": round(elapsed, 3),
            "cpu_seconds_observed": round(cpu, 3),
            "cpu_seconds_including_reaped": round(cpu_with_children, 3),
            "cpu_percent_one_core_including_reaped": round(
                cpu_with_children / elapsed * 100, 3
            ),
            "median_rss_mib": round(
                statistics.median(s["rss_mib"] for s in samples), 2
            ),
            "median_footprint_mib": round(
                statistics.median(s["footprint_mib"] for s in samples), 2
            ),
            "peak_sampled_rss_mib": max(s["rss_mib"] for s in samples),
            "peak_sampled_footprint_mib": max(s["footprint_mib"] for s in samples),
            "webkit_helpers": [
                {"pid": p, "service": name} for p, name in sorted(helpers.items())
            ],
            "samples": samples,
        }
    finally:
        if fifo is not None:
            os.close(fifo)
        if driver and driver.poll() is None:
            driver.terminate()
            driver.wait(timeout=5)
        if proc:
            if native and pid and pid in applications(bundle):
                os.kill(pid, signal.SIGTERM)
            if not native and proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
            try:
                proc.wait(timeout=7)
            except subprocess.TimeoutExpired:
                if pid and (not native or pid in applications(bundle)):
                    os.kill(pid, signal.SIGKILL)
                proc.wait(timeout=5)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--source-manifest", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=12.0)
    parser.add_argument("--warmup", type=float, default=5.0)
    args = parser.parse_args()
    if (
        platform.system() != "Darwin"
        or args.pairs < 1
        or args.seconds < 1
        or args.warmup < 0
    ):
        parser.error("Requires macOS and a positive sample window")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    manifest = json.loads(args.source_manifest.read_text())
    if file_digest(args.binary) != manifest["binary_sha256"]:
        parser.error("Native executable does not match the supplied source manifest")
    original = fixture()

    def digest(value):
        return hashlib.sha256(json.dumps(value, sort_keys=True).encode()).hexdigest()

    with tempfile.TemporaryDirectory(prefix="pi-prototype-bench-") as t:
        root = Path(t).resolve()
        common = json.loads(
            subprocess.check_output(
                ["node", ROOT / "native/qa/prototype_bundle.cjs", root],
                input=json.dumps(original),
                text=True,
                cwd=ROOT,
            )
        )
        native = native_bundle(root, args.binary.resolve())
        electron = ROOT / "node_modules/electron/dist/Electron.app"
        webkit_plist = Path(
            "/System/Library/Frameworks/WebKit.framework/Resources/Info.plist"
        )
        webkit = plistlib.loads(webkit_plist.read_bytes())
        host_cpu = subprocess.check_output(
            ["top", "-l", "2", "-s", "2", "-n", "0"], text=True
        )
        report = {
            "host": platform.platform(),
            "hardware": {
                key: subprocess.check_output(["sysctl", "-n", key], text=True).strip()
                for key in ("hw.model", "hw.logicalcpu", "hw.memsize")
            },
            "host_cpu_before_probe": [
                line for line in host_cpu.splitlines() if line.startswith("CPU usage:")
            ][-1],
            "reference": REFERENCE,
            "native_source": manifest,
            "native_binary_sha256": file_digest(args.binary),
            "native_packaged_runtime_sha256": file_digest(
                native / "Contents/MacOS/pi-runtime"
            ),
            "reference_main_sha256": file_digest(ROOT / "out/main/index.js"),
            "reference_renderer_entry_sha256": file_digest(
                ROOT / "out/renderer/index.html"
            ),
            "electron_version": json.loads(
                (ROOT / "node_modules/electron/package.json").read_text()
            )["version"],
            "webkit_bundle_version": webkit["CFBundleVersion"],
            "react_version": json.loads(
                (ROOT / "node_modules/react/package.json").read_text()
            )["version"],
            "tsx_fixture_sha256": digest(original),
            "common_html_fixture_sha256": digest(common),
            "warmup_s": args.warmup,
            "target_sample_s": args.seconds,
            "requested_sample_interval_s": 0.25,
            "scope": "From opening Canvas in a warmed, initially closed project panel through one programmatic DOM button click, verified React state, layout, and idle remainder. Bundling the common HTML precedes measurement. Native direct TSX compilation is included.",
            "accounting": "App descendants and every macOS WebKit XPC service attributed to the app by responsibility_get_pid_responsible_for_pid. CPU endpoint sums kernel process and reaped-child clocks. RSS may count shared pages more than once. Samples can miss short memory peaks or short-lived XPC helpers. Controller and sampler are separate.",
            "runs": [],
        }

        def one(kind, mode, surface, probe=False):
            with tempfile.TemporaryDirectory(dir=root) as home:
                result = run(
                    kind,
                    mode,
                    surface,
                    Path(home),
                    native if kind == "rust" else electron,
                    args.warmup,
                    args.seconds,
                    probe,
                )
                result["source"] = (
                    report["native_source"]["commit"] if kind == "rust" else REFERENCE
                )
                result["binary_sha256"] = (
                    report["native_binary_sha256"]
                    if kind == "rust"
                    else file_digest(electron / "Contents/MacOS/Electron")
                )
                return result

        probe = one("electron", "direct-tsx", original, True)
        report["electron_direct_tsx_probe"] = probe
        report["direct_tsx_comparison"] = (
            "Unavailable: the reference rejected its React mount; failed rendering is excluded from performance medians."
            if probe["outcome"] == "csp_failure"
            else "Verified"
        )
        samples = [
            ("electron", "common-react-html", common),
            ("rust", "common-react-html", common),
        ]
        for pair in range(args.pairs):
            tasks = samples if pair % 2 == 0 else list(reversed(samples))
            direct = [("rust", "direct-tsx", original)]
            if probe["outcome"] == "rendered":
                direct.insert(0, ("electron", "direct-tsx", original))
            for kind, mode, surface in (
                tasks + direct if pair % 2 == 0 else direct + tasks
            ):
                result = one(kind, mode, surface)
                result["round"] = pair + 1
                report["runs"].append(result)
                args.output.write_text(json.dumps(report, indent=2) + "\n")
                print(
                    kind,
                    mode,
                    result["verified_dom_s"],
                    result["median_rss_mib"],
                    flush=True,
                )
        keys = [
            "verified_dom_s",
            "cpu_percent_one_core_including_reaped",
            "median_rss_mib",
            "median_footprint_mib",
            "peak_sampled_rss_mib",
            "peak_sampled_footprint_mib",
        ]
        report["medians"] = {}
        for key in sorted({(r["application"], r["mode"]) for r in report["runs"]}):
            rows = [r for r in report["runs"] if (r["application"], r["mode"]) == key]
            report["medians"]["/".join(key)] = {
                m: round(statistics.median(r[m] for r in rows), 3) for m in keys
            }
        args.output.write_text(json.dumps(report, indent=2) + "\n")
        record_display_state(args.output)


if __name__ == "__main__":
    main()
