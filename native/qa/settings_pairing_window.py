"""Check the public guide QR from an actual macOS window using an isolated profile."""
import argparse
import ipaddress
import json
from pathlib import Path
import socket
import tempfile
import urllib.request

import Quartz as q
from Foundation import NSURL
from models_resources import setup, target
from paste_resources import send
from review_resources import wait_for
from review_line_reference import current
from theme_studio import opened


def capture(proc, log, file, dest):
    file.unlink(missing_ok=True)
    send(proc, "CAPTURE_WINDOW")
    wait_for(lambda: file.exists() and file.read_bytes().endswith(b"IEND\xaeB\x60\x82"),
             proc, "Window capture did not finish", log)
    dest.write_bytes(file.read_bytes())


def check(binary, worker, home, output, ip, theme, language):
    agent, project, profile = setup(home)
    desktop = profile / "pi-desktop.json"
    desktop.write_text(json.dumps({**json.loads(desktop.read_text()), "theme": theme, "language":language}))
    with socket.socket() as sock:
        sock.bind((ip, 0))
        port = sock.getsockname()[1]
    (profile / "native-mobile.json").write_text(json.dumps({"address": ip, "port":port}))
    shot = home / "window.png"
    with opened(binary, home, project, agent, profile, None, env_overrides={
        "PI_DESKTOP_RUNTIME": str(worker), "PI_DESKTOP_QA_MOBILE_EPHEMERAL": "1",
        "PI_DESKTOP_QA_WINDOW_CAPTURE":str(shot),
    }) as (proc, log):
        click = lambda name: current(proc, log, name, click=True)
        def visit(label, key):
            # Wait for navigation to settle after the sidebar scrolls or changes language.
            for attempt in range(2):
                click(label)
                try:
                    current(proc, log, f"Settings page {key}")
                    return
                except RuntimeError:
                    if attempt: raise
        click("设置" if language == "zh" else "Settings")
        visit("Settings General", "general")
        current(proc, log, "English")
        current(proc, log, "简体中文")
        current(proc, log, "Русский", visible=False)
        if language == "zh":
            for title, expected in [("English", "en"), ("简体中文", "zh")]:
                click(title)
                wait_for(lambda: json.loads(desktop.read_text())["language"] == expected,
                         proc, "Language selection did not persist", log)
        target(proc, log, "Workers maximum")
        capture(proc, log, shot, output/f"{theme}-general.png")
        visit("Settings Models", "models")
        target(proc, log, "Model provider key")
        capture(proc, log, shot, output/f"{theme}-models.png")
        visit("Settings Mobile", "mobile")
        click("Mobile enable")
        click("Mobile guide tab")
        for _ in range(3):
            capture(proc, log, shot, output/f"{theme}-guide.png")
            image = q.CIImage.imageWithContentsOfURL_(NSURL.fileURLWithPath_(str(shot)))
            scanner = q.CIDetector.detectorOfType_context_options_(
                q.CIDetectorTypeQRCode, None, {q.CIDetectorAccuracy:q.CIDetectorAccuracyHigh})
            urls = [str(f.messageString()) for f in scanner.featuresInImage_(image)]
            if urls: break
        assert urls == [f"http://{ip}:{port}/pair/{language}"], "Window must show only the public setup URL"
        # Loop through the machine's actual LAN interface without using a system proxy.
        client = urllib.request.build_opener(urllib.request.ProxyHandler({}))
        with client.open(urls[0], timeout=3) as response:
            page = response.read().decode()
            assert response.status == 200 and response.headers["Cache-Control"] == "no-store"
            assert ('连接手机' if language == 'zh' else 'Connect your phone') in page
            assert "pairToken" not in page and "pidesk://pair#" not in page
        click("Mobile native tab")
        target(proc, log, "Mobile pair")
        click("Mobile enable")  # Stop the explicitly enabled fixture listener.
        print(f"PASS {language}/{theme}: rendered native window, decoded guide QR, HTTP 200")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--lan-ip", required=True, help="Address of this Mac on a trusted test LAN")
    args = parser.parse_args()
    address = ipaddress.ip_address(args.lan_ip)
    assert address.version == 4 and address.is_private and not address.is_loopback
    args.output.mkdir(parents=True, exist_ok=True)
    for theme, language in [('dark', 'zh'), ('light', 'en')]:
        with tempfile.TemporaryDirectory(prefix="pi-qa-settings-") as tmp:
            check(args.binary.resolve(), args.worker.resolve(), Path(tmp).resolve(),
                  args.output.resolve(), args.lan_ip, theme, language)
