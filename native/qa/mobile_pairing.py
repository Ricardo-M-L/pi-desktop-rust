"""Validate mobile pairing and revocation in a real isolated macOS native window."""
import argparse
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile

from models_resources import edit_field, target
from paste_resources import send
from resources import window
from review_resources import wait_for
from rpc_turn import fixture_env, seed

ROOT = Path(__file__).resolve().parents[2]


def open_mobile_settings(proc, log):
    target(proc, log, "Settings", click=True)
    target(proc, log, "Settings page general")
    edit_field(proc, log, "Search settings", "mobile")
    target(proc, log, "Settings Mobile", click=True)
    target(proc, log, "Settings page mobile")


def state(proc, log, **expected):
    offset = log.stat().st_size
    def check():
        send(proc, "MOBILE_STATUS")
        with log.open("rb") as f:
            f.seek(offset)
            for line in reversed(f.read().decode(errors="replace").split("\n")[:-1]):
                if line.startswith("PI_MOBILE "):
                    status = json.loads(line.removeprefix("PI_MOBILE "))
                    if all(status.get(k) == v for k, v in expected.items()):
                        return status
        return None
    return wait_for(check, proc, f"Mobile state did not reach {expected}", log)


def verify_qr(proc, log, link):
    import Quartz as q
    from Foundation import NSURL

    screenshot = log.with_name("pairing.png")
    screenshot.unlink(missing_ok=True)
    send(proc, "CAPTURE_WINDOW")
    wait_for(lambda: screenshot.exists() and screenshot.read_bytes().endswith(b"IEND\xaeB`\x82"),
             proc, "The pairing window was not rendered", log)
    image = q.CIImage.imageWithContentsOfURL_(NSURL.fileURLWithPath_(str(screenshot)))
    scanner = q.CIDetector.detectorOfType_context_options_(
        q.CIDetectorTypeQRCode, None, {q.CIDetectorAccuracy: q.CIDetectorAccuracyHigh})
    return image is not None and any(f.messageString() == link for f in scanner.featuresInImage_(image))


def run(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-native-mobile-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 0)
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        config = profile / "native-mobile.json"
        config.write_text(json.dumps({"port": port}))
        log, client_log = home / "desktop.log", home / "client.log"
        link, old = home / "current.link", home / "old.link"
        env = dict(fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"),
                   PI_DESKTOP_QA_INPUT="1", PI_DESKTOP_QA_MOBILE_EPHEMERAL="1",
                   PI_DESKTOP_QA_MOBILE_LINK_FILE=str(link), PI_DESKTOP_RUNTIME=str(worker),
                   PI_DESKTOP_QA_WINDOW_CAPTURE=str(home/"pairing.png"))
        with log.open("w") as out, client_log.open("w") as client_out:
            proc = subprocess.Popen([binary, "--agent-dir", agent, "--data-dir", profile,
                                     "--project", project], cwd=project, stdin=subprocess.PIPE,
                                    stdout=out, stderr=out, env=env, text=True, start_new_session=True)
            client = None
            try:
                wait_for(lambda: window(proc.pid), proc, "Desktop window missing", log)
                click = lambda name: target(proc, log, name, click=True)
                open_mobile_settings(proc, log)
                state(proc, log, running=False, error="", devices=[])
                click("Mobile enable")
                state(proc, log, running=True, ephemeral=True)
                click("Mobile pair")
                click("Mobile copy pairing link")
                wait_for(link.is_file, proc, "Pairing link missing", log)
                old.write_bytes(link.read_bytes())
                click("Mobile pair")
                click("Mobile copy pairing link")
                wait_for(lambda: link.stat().st_size and link.read_bytes() != old.read_bytes(),
                         proc, "Pairing code replacement failed", log)
                wait_for(lambda: verify_qr(proc, log, link.read_text()), proc,
                         "QR pixels did not match copied pairing link", log)
                node_env = dict(fixture_env(),HOME=str(home),PI_MOBILE_TEST_LINK=str(link),
                                PI_MOBILE_TEST_PREVIOUS=str(old))
                client = subprocess.Popen(["node", "--input-type=module", "-e",
                    "import {runTs} from './scripts/remote/run-ts.mjs'; await runTs('native/qa/mobile_pairing_client.ts')"],
                    cwd=ROOT, stdin=subprocess.PIPE, stdout=client_out, stderr=client_out,
                    env=node_env, text=True, start_new_session=True)
                def step(action):
                    send(client, action)
                    wait_for(lambda: "PASS " + action in client_log.read_text().splitlines(),
                             client, "Companion failed at " + action, client_log)

                step("prepare")
                state(proc, log, devices=[], offer=False)
                step("confirm")
                def online():
                    devices = state(proc, log, running=True)["devices"]
                    return devices if len(devices) == 1 and devices[0]["state"] == "online" else None
                devices = wait_for(online, proc, "Confirmed device missing", log)
                assert devices[0]["name"] == "Companion fixture"
                record = devices[0]
                step("disconnect")
                state(proc, log, devices=[dict(record, state="offline")])
                step("reconnect")
                state(proc, log, devices=devices)
                click("Mobile revoke " + record["id"])
                step("revoked")
                state(proc, log, devices=[dict(record, state="revoked")])
                click("Mobile forget " + record["id"])
                state(proc, log, devices=[])
                step("forgotten")
                click("Mobile enable")
                state(proc, log, running=False, error="")
                with socket.socket() as sock:
                    sock.settimeout(1)
                    assert sock.connect_ex(("127.0.0.1", port)) != 0
                assert json.loads(config.read_text())["enabled"] is False
                client.stdin.close()
                assert client.wait(timeout=5) == 0
                print("PASS: camera-readable native QR, original v1 handshake and encrypted traffic, "
                      "one-use replacement, offline reconnect, live revoke, forget and listener shutdown")
            finally:
                for child in (client, proc):
                    if child is not None and child.poll() is None:
                        os.killpg(child.pid, signal.SIGTERM)
                        child.wait(timeout=8)


if __name__ == "__main__":
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("desktop", type=Path)
    p.add_argument("worker", type=Path)
    args = p.parse_args()
    run(args.desktop.resolve(), args.worker.resolve())
