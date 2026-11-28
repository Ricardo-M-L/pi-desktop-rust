"""Exercise native dictation with a synthetic WAV and a local transcription server."""

import argparse
import http.server
import io
import json
import math
import os
from pathlib import Path
import signal
import struct
import subprocess
import tempfile
import threading
import wave

from capture import history
from models_resources import edit_field, target
from paste_resources import send
from resources import window
from review_resources import wait_for
from rpc_turn import fixture_env, seed


def tone():
    out = io.BytesIO()
    with wave.open(out, "wb") as wav:
        wav.setparams((1, 2, 16000, 0, "NONE", "not compressed"))
        wav.writeframes(
            b"".join(
                struct.pack("<h", round(9000 * math.sin(i * math.tau * 440 / 16000)))
                for i in range(4000)
            )
        )
    return out.getvalue()


def state(proc, log, **expected):
    offset = log.stat().st_size

    def matches():
        send(proc, "VOICE_STATUS")
        with log.open("rb") as reader:
            reader.seek(offset)
            for line in reversed(reader.read().decode().splitlines()):
                if line.startswith("PI_VOICE "):
                    value = json.loads(line.removeprefix("PI_VOICE "))
                    if all(value.get(k) == v for k, v in expected.items()):
                        return value
        return None

    return wait_for(matches, proc, f"Expected voice state {expected}", log, 15)


def run(binary, worker):
    wav = tone()

    class Service(http.server.BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            assert self.path == "/healthz"
            self.server.checks += 1
            self.send_response(200)
            self.end_headers()

        def do_POST(self):
            assert self.path == "/v1/audio/transcriptions"
            body = self.rfile.read(int(self.headers["Content-Length"]))
            assert self.headers.get("Authorization") == "Bearer local-only-fixture"
            assert (
                wav in body
                and b'name="language"\r\n\r\nzh' in body
                and b"audio/wav" in body
            )
            self.server.posts += 1
            self.server.arrived.set()
            self.server.release.wait(20)
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps({"text": "local transcript"}).encode())

    with (
        tempfile.TemporaryDirectory(prefix="pi-voice-") as tmp,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Service) as server,
    ):
        server.arrived, server.release = threading.Event(), threading.Event()
        server.checks = server.posts = 0
        threading.Thread(target=server.serve_forever, daemon=True).start()
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, server.server_port)
        session = history(project, agent)
        original = session.read_bytes()
        asset = home / "synthetic.wav"
        asset.write_bytes(wav)
        log = home / "gui.log"
        endpoint = f"http://127.0.0.1:{server.server_port}"
        env = dict(
            fixture_env(agent),
            HOME=str(home),
            CODEX_HOME=str(home / "empty-codex"),
            XDG_CONFIG_HOME=str(home / "empty-config"),
            PI_DESKTOP_QA_INPUT="1",
            PI_DESKTOP_QA_VOICE_WAV=str(asset),
            PI_DESKTOP_RUNTIME=str(worker),
        )
        with log.open("w") as out:
            proc = subprocess.Popen(
                [
                    binary,
                    "--project",
                    project,
                    "--agent-dir",
                    agent,
                    "--data-dir",
                    profile,
                    "--session",
                    session,
                ],
                stdin=subprocess.PIPE,
                stdout=out,
                stderr=out,
                text=True,
                env=env,
                cwd=project,
                start_new_session=True,
            )

            def click(key):
                target(proc, log, key, click=True)

            try:
                wait_for(lambda: window(proc.pid), proc, "Missing voice window", log)
                click("Settings")
                click("Settings Voice")
                click("Voice service")
                edit_field(proc, log, "Voice server URL", endpoint)
                edit_field(proc, log, "Voice API key", "local-only-fixture")
                click("Voice language zh")
                click("Voice test")
                state(proc, log, check=False, feedback="Connected")
                click("Voice save")
                config = profile / "pi-desktop.json"
                wait_for(
                    lambda: (
                        json.loads(config.read_text())
                        .get("asrConfig", {})
                        .get("serverUrl")
                        == endpoint
                    ),
                    proc,
                    "Voice settings were not saved",
                    log,
                )
                assert json.loads(config.read_text())["asrConfig"]["language"] == "zh"
                state(proc, log, feedback="Saved")
                send(proc, "ESCAPE")
                send(proc, "FOCUS_PASTE_FIXTURE")
                state(proc, log, draft="")
                click("Composer Dictate")
                state(proc, log, state="recording")
                click("Composer Dictate")
                wait_for(server.arrived.is_set, proc, "No audio arrived", log)
                state(proc, log, state="transcribing", draft="")
                server.release.set()
                state(proc, log, state="idle", draft="local transcript")
                assert server.posts == 1 and server.checks == 1
                assert session.read_bytes() == original
            finally:
                server.release.set()
                if proc.poll() is None:
                    os.killpg(proc.pid, signal.SIGTERM)
                    proc.wait(timeout=10)
                server.shutdown()
        return {
            "voice_settings_saved": True,
            "health_checks": server.checks,
            "transcriptions": server.posts,
            "verified_wav_bytes": len(wav),
            "draft": "local transcript",
            "conversation_unchanged": True,
        }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve())))
