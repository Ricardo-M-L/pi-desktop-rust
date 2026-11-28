"""Benchmark a real composer image paste and send. Run with macOS /usr/bin/python3.
A QA-enabled release and the upstream Electron build are required. The OS clipboard stays private.
"""
import argparse
import base64
import binascii
from concurrent.futures import ThreadPoolExecutor
import hashlib
import http.server
import json
import os
from pathlib import Path
import platform
import random
import select
import signal
import statistics
import struct
import subprocess
import tempfile
import threading
import time
import zlib

from resources import ROOT, footprint, processes, window
from review_resources import REFERENCE, endpoint_cpu, record_display_state, wait_for
from rpc_turn import fixture_env, seed

CAPTION = "Check this pasted image."
REPLY = "PI_PASTE_IMAGE_OK"


def file_digest(path):
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            digest.update(block)
    return digest.hexdigest()


def png_fixture():
    width, height = 384, 256
    prng = random.Random(41)
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", binascii.crc32(kind + data))
    header = struct.pack(">2I5B", width, height, 8, 2, 0, 0, 0)
    # 8-bit RGB random pixels exercise actual byte handling without invoking any system imaging API.
    pixels = b"".join(b"\0" + prng.getrandbits(24 * width).to_bytes(width * 3, "little") for _ in range(height))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(pixels))
            + chunk(b"IEND", b""))


class ImageProvider(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if not self.path.endswith("/chat/completions"):
            self.send_error(404)
            return
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        messages = request["messages"]
        tool_at = next((i for i, m in enumerate(messages) if m["role"] == "tool"), None)
        before_tool = messages if tool_at is None else messages[:tool_at]
        users = [m["content"] for m in before_tool if m["role"] == "user"]
        def parts(contents):
            return [p for c in contents for p in (c if isinstance(c, list) else [{"type": "text", "text": c}])]
        def images(blocks):
            return [p["image_url"]["url"] for p in blocks if p.get("type") == "image_url"]
        user_parts = parts(users)
        user_text = "\n".join(p["text"] for p in user_parts if p.get("type") == "text")
        staged = [path for path in self.server.stage.glob("*.png") if str(path) in user_text]
        safe_path = len(staged) == 1 and CAPTION in user_text
        inline = images(user_parts)
        decoded = []
        prefix = "data:image/png;base64,"
        transmitted = inline if tool_at is None else images(parts(m["content"] for m in messages[tool_at:]))
        for url in transmitted:
            if url.startswith(prefix):
                decoded.append(base64.b64decode(url[len(prefix):], validate=True))
        matches = safe_path and len(transmitted) == len(decoded) and all(b == self.server.png for b in decoded)
        evidence = {"received_at": time.monotonic(), "phase": "read_result" if tool_at is not None else "prompt",
                    "caption_and_staged_path": safe_path, "images": len(transmitted),
                    "received_sha256": [hashlib.sha256(b).hexdigest() for b in decoded]}
        self.server.requests.append(evidence)
        if tool_at is None and matches:
            delta = {"tool_calls": [{"index": 0, "id": "read-paste", "type": "function",
                     "function": {"name": "read", "arguments": json.dumps({"path": str(staged[0])})}}]}
            reason = "tool_calls"
        else:
            delta = {"content": REPLY if matches and len(decoded) == 1 and tool_at is not None else "PI_PASTE_FIXTURE_MISMATCH"}
            reason = "stop"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for delta, reason in [({"role": "assistant"}, None), (delta, None), ({}, reason)]:
            data = {"id": "paste-qa", "object": "chat.completion.chunk", "model": "scripted", "created": 1,
                    "choices": [{"index": 0, "delta": delta, "finish_reason": reason}]}
            self.wfile.write(("data: " + json.dumps(data) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")


def send(proc, text):
    proc.stdin.write(text + "\n")
    proc.stdin.flush()


def reference_line(driver, expected, log):
    if not select.select([driver.stdout], [], [], 30)[0] or driver.stdout.readline().strip() != expected:
        raise RuntimeError(f"Electron did not reach {expected}: {log.read_text(errors='replace')[-2200:]}")


def drive_native(proc, log, profile, size):
    send(proc, "PASTE_FIXTURE " + CAPTION)
    wait_for(lambda: any(p.stat().st_size == size for p in (profile / "clipboard-images").glob("*.png")),
             proc, "No staged PNG", log, 10)
    send(proc, "ENTER")
    def visible():
        send(proc, "TARGET Pasted image reply")
        return "PI_TARGET Pasted image reply " in log.read_text(errors="replace")
    wait_for(visible, proc, "No reply rendered in the timeline", log, 15)


def sample(pid, action, seconds):
    previous = processes(pid)
    baseline = endpoint_cpu(previous)
    started = time.monotonic()
    samples, cpu = [], 0.
    def drive():
        action()
        return time.monotonic() - started
    with ThreadPoolExecutor(max_workers=1) as executor:
        completion = executor.submit(drive)
        while (elapsed := time.monotonic() - started) < seconds:
            time.sleep(min(.25, seconds - elapsed))
            current = processes(pid)
            cpu += sum(max(0, t - previous.get(p, (0, 0))[1]) for p, (_, t) in current.items())
            previous = current
            samples.append({"t": round(time.monotonic() - started, 3),
                            "rss_mib": round(sum(r for r, _ in current.values()) / 1024, 2),
                            "footprint_mib": round(footprint(current), 2), "processes": len(current)})
            if completion.done():
                completion.result()
        full_cpu = endpoint_cpu(processes(pid)) - baseline
        elapsed = time.monotonic() - started
        visible = completion.result(timeout=25)
        if visible > seconds:
            raise RuntimeError(f"Reply only appeared after the measurement window ({visible:.2f}s)")
    return started, {
        "sample_seconds": round(elapsed, 3), "visible_reply_s": round(visible, 3),
        "cpu_percent_one_core": round(100 * cpu / elapsed, 2),
        "cpu_percent_one_core_including_reaped": round(100 * full_cpu / elapsed, 2),
        "cpu_seconds": round(cpu, 3), "cpu_seconds_including_reaped": round(full_cpu, 3),
        "median_rss_mib": round(statistics.median(s["rss_mib"] for s in samples), 2),
        "peak_sampled_rss_mib": max(s["rss_mib"] for s in samples),
        "median_footprint_mib": round(statistics.median(s["footprint_mib"] for s in samples), 2),
        "peak_sampled_footprint_mib": max(s["footprint_mib"] for s in samples), "samples": samples,
    }


def run(app, server, home, native, seconds, warmup):
    server.requests = []
    agent, project, profile = seed(home, server.server_port)
    path = agent / "models.json"
    models = json.loads(path.read_text())
    models["providers"]["mock"]["models"][0]["input"] = ["text", "image"]
    path.write_text(json.dumps(models))
    server.stage = profile / "clipboard-images"
    fixture = home / "clipboard.html"
    fixture.write_text('<img src="data:image/png;base64,' + base64.b64encode(server.png).decode() + '">')
    env = {**fixture_env(agent), "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")}
    if app == "rust":
        args = [native, "--project", project, "--data-dir", profile, "--agent-dir", agent]
        env.update(PI_DESKTOP_QA_INPUT="1", PI_DESKTOP_QA_PASTE_HTML=str(fixture))
    else:
        args = [ROOT / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron",
                ROOT / "out/main/index.js", "--user-data-dir=" + str(profile), "--lang=en-US", "--remote-debugging-port=0"]
    log, driver = home / "app.log", None
    with log.open("w") as output:
        proc = subprocess.Popen(args, env=env, cwd=project, stdin=subprocess.PIPE, stdout=output,
                                stderr=output, text=True, start_new_session=True)
        try:
            bounds = wait_for(lambda: window(proc.pid), proc, "No desktop window", log, 35)
            if app == "rust":
                def ready():
                    send(proc, "FOCUS_PASTE_FIXTURE")
                    return "PI_PASTE_EDITOR_READY" in log.read_text(errors="replace")
                wait_for(ready, proc, "No native composer", log)
                def action():
                    drive_native(proc, log, profile, len(server.png))
            else:
                driver = subprocess.Popen(["node", ROOT / "native/qa/paste_reference.cjs",
                                           profile, fixture, CAPTION, REPLY], cwd=ROOT, env=env, stdin=subprocess.PIPE,
                                          stdout=subprocess.PIPE, stderr=output, text=True)
                reference_line(driver, "READY", log)
                def action():
                    send(driver, "PASTE")
                    reference_line(driver, "RENDERED", log)
            time.sleep(warmup)
            started, result = sample(proc.pid, action, seconds)
            files = list((profile / "clipboard-images").glob("*.png"))
            assert len(files) == 1 and files[0].read_bytes() == server.png, "Staged PNG changed"
            assert [r["phase"] for r in server.requests] == ["prompt", "read_result"], server.requests
            assert server.requests[0]["images"] == 0, "Initial prompt sent image bytes before the read tool"
            digest = hashlib.sha256(server.png).hexdigest()
            assert server.requests[1]["received_sha256"] == [digest], server.requests
            assert all(r["caption_and_staged_path"] for r in server.requests), server.requests
            sessions = list((agent / "sessions").rglob("*.jsonl"))
            messages = [json.loads(line).get("message", {}) for file in sessions for line in file.read_bytes().splitlines()]
            assert any(m.get("role") == "assistant" and any(p.get("text") == REPLY for p in m.get("content", []))
                       for m in messages), "Assistant reply was not persisted"
            requests = [dict(r) for r in server.requests]
            for r in requests:
                r["received_s"] = round(r.pop("received_at") - started, 3)
            return {"application": app, "window": bounds, **result, "provider": requests,
                    "staged_png_exact": True, "persisted_assistant_reply": True}
        except Exception as error:
            raise RuntimeError(f"{app}: {error}; provider evidence={server.requests}") from error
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


def finalize_report(output, binary):
    report = json.loads(output.read_text())
    report["native_runtime_sha256"] = file_digest(binary.with_name("pi-runtime"))
    report["reference_worker_sha256"] = file_digest(ROOT / "out/main/worker.mjs")
    report["window_observation"] = (
        "First CoreGraphics window bounds during launch, before editor focus and the warmup; "
        "OS animation may affect this snapshot."
    )
    metrics = ("median_rss_mib", "peak_sampled_rss_mib", "median_footprint_mib", "peak_sampled_footprint_mib",
               "cpu_percent_one_core_including_reaped", "visible_reply_s")
    report["medians_over_runs"] = {
        app: {key: statistics.median(r[key] for r in report["runs"] if r["application"] == app)
              for key in metrics}
        for app in ("electron", "rust")
    }
    output.write_text(json.dumps(report, indent=2) + "\n")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/pi-desktop-paste-qa")
    parser.add_argument("--revision", required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=12)
    parser.add_argument("--warmup", type=float, default=5)
    args = parser.parse_args()
    if platform.system() != "Darwin":
        parser.error("The process accounting and window checks require macOS")
    if args.seconds <= 0 or args.pairs < 1 or args.warmup < 0:
        parser.error("Supply a positive sample window and pair count and a nonnegative warmup")
    png = png_fixture()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), ImageProvider)
    server.png = png
    threading.Thread(target=server.serve_forever, daemon=True).start()
    binary = args.binary.resolve()
    report = {"reference": REFERENCE, "checkout": subprocess.check_output(
        ["git", "rev-parse", args.revision + "^{commit}"], cwd=ROOT, text=True).strip(),
        "native_binary_sha256": file_digest(binary),
        "reference_main_sha256": file_digest(ROOT / "out/main/index.js"),
        "host": platform.platform(), "fixture": {"type": "image/png", "width": 384, "height": 256, "bytes": len(png),
        "sha256": hashlib.sha256(png).hexdigest()}, "warmup_s": args.warmup, "sample_interval_s": .25,
        "boundary": "Isolated empty project, focused editor and HTML clipboard fixture ready. From synthetic paste through staging, Enter, local model requesting the same file read, response and visible timeline, including subsequent idle time to a fixed endpoint. Excludes startup, OS clipboard, provider and controller process trees.",
        "cpu": "Summed sampled process tree CPU and endpoint delta including reaped children via proc_pid_rusage v1, expressed relative to one core.",
        "memory": "Summed RSS and physical footprint across sampled app descendants. Shared pages can count multiple times in RSS.",
        "runs": []}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    try:
        for pair in range(args.pairs):
            for app in (["electron", "rust"] if pair % 2 == 0 else ["rust", "electron"]):
                with tempfile.TemporaryDirectory(prefix="pi-paste-qa-") as tmp:
                    result = run(app, server, Path(tmp).resolve(), binary, args.seconds, args.warmup)
                report["runs"].append(result)
                args.output.write_text(json.dumps(report, indent=2) + "\n")
                print(app, {k: result[k] for k in ("visible_reply_s", "cpu_percent_one_core_including_reaped",
                                                    "median_rss_mib", "median_footprint_mib")}, flush=True)
        record_display_state(args.output)
        finalize_report(args.output, binary)
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main()
