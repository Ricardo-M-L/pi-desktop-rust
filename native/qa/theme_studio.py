"""Exercise the macOS desktop's floating theme studio, compositor, and safe mode."""

import argparse
import json
import os
import signal
import subprocess
import tempfile
from contextlib import contextmanager
from pathlib import Path

from PIL import Image

from capture import history
from models_resources import target
from paste_resources import send
from resources import window
from review_resources import wait_for
from rpc_turn import fixture_env, seed


@contextmanager
def opened(binary, home, project, agent, profile, session, safe=False, capture=None, *, env_overrides=None, launch_cwd=None):
    env = dict(fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"),
               PI_DESKTOP_QA_INPUT="1")
    if env_overrides:
        env.update(env_overrides)
    if capture:
        env["PI_DESKTOP_SCREENSHOT"] = str(capture)
    args = [binary, "--agent-dir", agent, "--data-dir", profile]
    if project is not None:
        args.extend(["--project",project])
    if session is not None:
        args.extend(["--session", session])
    if safe:
        args.append("--disable-custom-theme")
    log = home / "studio.log"
    with log.open("w") as out:
        proc = subprocess.Popen(args, cwd=launch_cwd or project or home, env=env, stdin=subprocess.PIPE, stdout=out,
                                stderr=out, text=True, start_new_session=True)
        try:
            wait_for(lambda: window(proc.pid), proc, "Missing macOS window", log)
            yield proc, log
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                proc.wait(timeout=10)


def state(proc, log, **expected):
    offset = log.stat().st_size

    def matching():
        send(proc, "THEME_STATUS")
        with log.open("rb") as file:
            file.seek(offset)
            lines = file.read().decode().splitlines()
        for line in reversed(lines):
            if line.startswith("PI_THEME "):
                report = json.loads(line[len("PI_THEME "):])
                if all(report.get(k) == v for k, v in expected.items()):
                    return report
        return None

    return wait_for(matching, proc, f"Missing theme state {expected}", log, 10)


def open_studio(proc, log):
    for item in ["Settings", "Settings Appearance", "Open live theme studio"]:
        target(proc, log, item, click=True)
    state(proc, log, studio=True)


def alpha_counts(proc, log, path):
    wait_for(lambda: path.exists() and path.read_bytes().endswith(b"IEND\xaeB`\x82"), proc,
             "Incomplete GL screenshot", log)
    with Image.open(path) as im:
        return im.getchannel("A").histogram()


def run(binary):
    with tempfile.TemporaryDirectory(prefix="pi-live-theme-") as tmp:
        home = Path(tmp)
        agent, project, profile = seed(home, 1)
        session = history(project, agent)
        file = profile / "pi-desktop.json"
        args = (binary, home, project, agent, profile, session)
        with opened(*args) as (proc, log):
            state(proc, log, material="None", clearAlpha=1, chromeAlpha=255, contentAlpha=255)
            open_studio(proc, log)
            target(proc, log, "light material mica", click=True)
            state(proc, log, material="Mica", clearAlpha=0, chromeAlpha=0, contentAlpha=224)
            assert "customTheme" not in json.loads(file.read_text())
            send(proc, "FOCUS_PASTE_FIXTURE")
            send(proc, "TYPE studio remains open")
            state(proc, log, studio=True, draftLength=len("studio remains open"))
            target(proc, log, "Studio Cancel", click=True)
            state(proc, log, studio=False, material="None", clearAlpha=1, chromeAlpha=255)
            assert "customTheme" not in json.loads(file.read_text())
            open_studio(proc, log)
            target(proc, log, "light material acrylic", click=True)
            state(proc, log, material="Acrylic")
            target(proc, log, "Studio mode dark", click=True)
            state(proc, log, mode="dark", material="None")
            assert json.loads(file.read_text())["theme"] == "dark"
            target(proc, log, "dark material tabbed", click=True)
            state(proc, log, material="Tabbed")
            target(proc, log, "Studio Save", click=True)
            state(proc, log, studio=False, material="Tabbed")
            variants = json.loads(file.read_text())["customTheme"]
            assert {k: v["windowMaterial"] for k, v in variants.items()} == {
                "light": "acrylic", "dark": "tabbed"
            }, variants
        active = home / "active.png"
        with opened(*args, capture=active) as (proc, log):
            state(proc, log, mode="dark", material="Tabbed", clearAlpha=0)
            counts = alpha_counts(proc, log, active)
            assert counts[0] > 1000 and counts[224] > 1000 and counts[255] > 100, counts
            open_studio(proc, log)
            target(proc, log, "Studio mode light", click=True)
            state(proc, log, material="Acrylic")
            target(proc, log, "light material none", click=True)
            state(proc, log, material="None")
            target(proc, log, "Studio Revert", click=True)
            state(proc, log, studio=True, material="Acrylic")
        safe = home / "safe.png"
        with opened(*args, safe=True, capture=safe) as (proc, log):
            state(proc, log, mode="light", material="None", safeMode=True, clearAlpha=1,
                  chromeAlpha=255, contentAlpha=255)
            opaque = alpha_counts(proc, log, safe)
            assert not sum(opaque[:255]), opaque
            assert json.loads(file.read_text())["customTheme"] == variants
        return {"light": "Acrylic", "dark": "Tabbed", "unsaved_mica_cancelled": True,
                "composer_edit_during_preview": True, "restart_and_revert": True,
                "clear_shell_pixels": counts[0], "translucent_content_pixels": counts[224],
                "safe_mode_opaque_pixels": opaque[255]}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    print(json.dumps(run(parser.parse_args().binary.resolve())))
