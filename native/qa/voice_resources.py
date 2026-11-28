"""Measure synthetic real-time dictation in the upstream Electron and Rust macOS apps."""

import argparse
import email
import email.policy
import hashlib
import http.server
import io
import json
import math
import os
from pathlib import Path
import platform
import signal
import statistics
import struct
import subprocess
import tempfile
import threading
import time
import wave

from models_resources import target
from paste_resources import file_digest, reference_line, sample, send
from resources import ROOT, window
from review_resources import REFERENCE, record_display_state, wait_for
from rpc_turn import fixture_env, seed
from voice import state


def tone():
    rate = 48_000
    out = io.BytesIO()
    with wave.open(out, "wb") as wav:
        wav.setparams((2, 2, rate, 0, "NONE", "not compressed"))
        wav.writeframes(
            b"".join(
                struct.pack("<hh", v, v)
                for v in (
                    round(10000 * math.sin(i * math.tau * 440 / rate))
                    for i in range(rate)
                )
            )
        )
    return out.getvalue()


class Service(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        n = int(self.headers["Content-Length"])
        body = self.rfile.read(n)
        if self.path != "/v1/audio/transcriptions" or n > 4 * 1024 * 1024:
            self.send_error(400)
            return
        msg = email.message_from_bytes(
            b"Content-Type: "
            + self.headers["Content-Type"].encode()
            + b"\r\nMIME-Version: 1.0\r\n\r\n"
            + body,
            policy=email.policy.default,
        )
        for part in msg.iter_parts():
            if part.get_param("name", header="content-disposition") == "file":
                self.server.audio.append(
                    (part.get_content_type(), part.get_payload(decode=True))
                )
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.end_headers()
        self.wfile.write(b'{"text":"local transcript"}')


def verify_audio(mime, data):
    pcm = subprocess.run(
        [
            "ffmpeg",
            "-v",
            "error",
            "-i",
            "pipe:0",
            "-f",
            "s16le",
            "-ac",
            "1",
            "-ar",
            "16000",
            "pipe:1",
        ],
        input=data,
        stdout=subprocess.PIPE,
        check=True,
    ).stdout
    vals = [v for (v,) in struct.iter_unpack("<h", pcm)]
    duration = len(vals) / 16000
    # Both real encoders must carry the fixture tone, not just a playable silent clip.
    part = vals[1600:9600]
    power = lambda freq: (
        abs(
            sum(
                v
                * complex(
                    math.cos(math.tau * freq * i / 16000),
                    math.sin(math.tau * freq * i / 16000),
                )
                for i, v in enumerate(part)
            )
        )
        ** 2
    )
    signal_ratio = power(440) / max(1, power(735))
    assert len(part) == 8000 and signal_ratio > 20, (mime, duration, signal_ratio)
    return {
        "media_type": mime,
        "encoded_bytes": len(data),
        "decoded_seconds": round(duration, 3),
        "tone_to_control_frequency_power_ratio": round(signal_ratio, 1),
    }


def run(kind, binary, worker, wav, hold, seconds, warmup):
    with (
        tempfile.TemporaryDirectory(prefix="pi-voice-resources-") as tmp,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Service) as server,
    ):
        server.audio = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        root = Path(tmp).resolve()
        agent, project, profile = seed(root, server.server_port)
        auth = root / "fixture-auth.json"
        auth.write_text(
            json.dumps(
                {
                    "auth_mode": "chatgpt",
                    "tokens": {
                        "access_token": "fixture-only-never-sent-to-auth-service"
                    },
                }
            )
        )
        cfg_path = profile / "pi-desktop.json"
        cfg = json.loads(cfg_path.read_text())
        cfg["asrConfig"] = {
            "provider": "codex-asr-serve",
            "language": "en",
            "codexAuthFile": str(auth),
            "serverUrl": f"http://127.0.0.1:{server.server_port}",
        }
        cfg_path.write_text(json.dumps(cfg))
        asset = root / "tone.wav"
        asset.write_bytes(wav)
        env = {
            **fixture_env(agent),
            "HOME": str(root),
            "CODEX_HOME": str(root / "empty-codex"),
            "XDG_CONFIG_HOME": str(root / ".config"),
        }
        if kind == "rust":
            env.update(
                PI_DESKTOP_QA_INPUT="1",
                PI_DESKTOP_QA_VOICE_REALTIME_WAV=str(asset),
                PI_DESKTOP_RUNTIME=str(worker),
            )
            cmd = [
                binary,
                "--project",
                project,
                "--data-dir",
                profile,
                "--agent-dir",
                agent,
            ]
        else:
            cmd = [
                ROOT
                / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron",
                ROOT / "out/main/index.js",
                "--user-data-dir=" + str(profile),
                "--lang=en-US",
                "--remote-debugging-port=0",
                "--use-fake-ui-for-media-stream",
                "--use-fake-device-for-media-stream",
                "--use-file-for-fake-audio-capture=" + str(asset),
            ]
        log = root / "app.log"
        driver = None
        with log.open("w") as out:
            proc = subprocess.Popen(
                cmd,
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
                    lambda: window(proc.pid), proc, "Missing benchmark window", log
                )
                if kind == "rust":
                    target(proc, log, "Composer Dictate")
                else:
                    driver = subprocess.Popen(
                        [
                            "node",
                            ROOT / "native/qa/voice_reference.cjs",
                            profile,
                            str(hold),
                            asset,
                        ],
                        env=env,
                        cwd=ROOT,
                        stdin=subprocess.PIPE,
                        stdout=subprocess.PIPE,
                        stderr=out,
                        text=True,
                    )
                    reference_line(driver, "READY", log)
                time.sleep(warmup)

                def record():
                    if kind == "rust":
                        target(proc, log, "Composer Dictate", click=True)
                        state(proc, log, state="recording")
                        time.sleep(hold)
                        target(proc, log, "Composer Dictate", click=True)
                        state(proc, log, state="idle", draft="local transcript")
                    else:
                        send(driver, "RECORD")
                        reference_line(driver, "TRANSCRIBED", log)

                _, row = sample(proc.pid, record, seconds)
                assert len(server.audio) == 1, len(server.audio)
                media = verify_audio(*server.audio[0])
                assert abs(media["decoded_seconds"] - hold) < 1.2, media
                return {"application": kind, "window": bounds, "media": media, **row}
            finally:
                if driver and driver.poll() is None:
                    driver.terminate()
                    driver.wait(timeout=10)
                if proc.poll() is None:
                    os.killpg(proc.pid, signal.SIGTERM)
                    proc.wait(timeout=10)
                server.shutdown()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=9)
    parser.add_argument("--hold", type=float, default=3)
    parser.add_argument("--warmup", type=float, default=3)
    parser.add_argument("--only", choices=["rust", "electron"])
    parser.add_argument("--revision")
    args = parser.parse_args()
    wav = tone()
    result = {
        "reference": REFERENCE,
        "checkout": args.revision
        or subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True
        ).strip(),
        "platform": platform.platform(),
        "machine": platform.machine(),
        "electron_version": json.loads(
            (ROOT / "node_modules/electron/package.json").read_text()
        )["version"],
        "rust_executable_sha256": file_digest(args.binary),
        "rust_worker_sha256": file_digest(args.worker),
        "upstream_main_sha256": file_digest(ROOT / "out/main/index.js"),
        "wav_sha256": hashlib.sha256(wav).hexdigest(),
        "hold_s": args.hold,
        "sample_s": args.seconds,
        "warmup_s": args.warmup,
        "method": "Same looping 48 kHz stereo PCM16 tone fed in real time. Electron substitutes a Web Audio MediaStreamDestination for getUserMedia and runs its original MediaRecorder, IPC and HTTP provider. Rust substitutes timed 10 ms CPAL callbacks, then runs the production downmixer, resampler, WAV encoder and HTTP provider. Both POST to the same loopback implementation and must display its transcript. ffmpeg verifies the received duration and fixture frequency after sampling.",
        "limitations": "This compares the complete window and encoding paths using synthetic inputs. Physical devices, operating-system capture overhead, microphone permission UX, real account providers, remote network and transcription model work were excluded. Resource observations include each app's descendants. External helpers and the local service were outside each process tree.",
        "runs": [],
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    for i in range(args.rounds):
        for app in (
            [args.only]
            if args.only
            else (["electron", "rust"] if i % 2 == 0 else ["rust", "electron"])
        ):
            row = run(
                app,
                args.binary.resolve(),
                args.worker.resolve(),
                wav,
                args.hold,
                args.seconds,
                args.warmup,
            )
            row["round"] = i + 1
            result["runs"].append(row)
            args.output.write_text(json.dumps(result, indent=2) + "\n")
            print(
                app,
                row["median_rss_mib"],
                row["cpu_percent_one_core_including_reaped"],
                row["media"],
                flush=True,
            )
    keys = [
        "cpu_percent_one_core_including_reaped",
        "median_rss_mib",
        "median_footprint_mib",
        "peak_sampled_rss_mib",
        "peak_sampled_footprint_mib",
        "visible_reply_s",
    ]
    result["medians"] = {
        app: {
            k: statistics.median(
                r[k] for r in result["runs"] if r["application"] == app
            )
            for k in keys
        }
        for app in sorted({r["application"] for r in result["runs"]})
    }
    args.output.write_text(json.dumps(result, indent=2) + "\n")
    record_display_state(args.output)


if __name__ == "__main__":
    main()
