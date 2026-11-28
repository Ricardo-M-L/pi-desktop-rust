"""Exercise native Appearance editing and verify the saved styles in a newly opened window."""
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
from models_resources import edit_field, target
from resources import window
from review_resources import wait_for
from rpc_turn import fixture_env, seed


@contextmanager
def opened(binary, agent, project, profile, session, home, screenshot=None):
    log = home / "window.log"
    env = {
        **fixture_env(agent),
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / ".config"),
        "PI_DESKTOP_QA_INPUT": "1",
    }
    if screenshot:
        env["PI_DESKTOP_SCREENSHOT"] = str(screenshot)
    args = [binary, "--agent-dir", agent, "--project", project, "--data-dir", profile, "--session", session]
    with log.open("w") as out:
        proc = subprocess.Popen(
            args, cwd=project, env=env, text=True, stdin=subprocess.PIPE,
            stdout=out, stderr=out, start_new_session=True,
        )
        try:
            wait_for(lambda: window(proc.pid), proc, "Missing desktop window", log)
            yield proc, log
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                proc.wait(timeout=10)


def appearance(proc, log):
    for label in ["Settings", "Settings Appearance", "CSS snippets"]:
        target(proc, log, label, click=True)


def run(binary):
    with tempfile.TemporaryDirectory(prefix="pi-snippet-window-") as tmp:
        home = Path(tmp)
        agent, project, profile = seed(home, 1)
        session = history(project, agent)
        directory = profile / "snippets"
        state = directory / "_state.json"
        css = (":root { --surface-sidebar: #f01a9e; } "
               ".timeline-user-bubble { background-color: #08cd6f; border-radius: 17px; }")

        def created():
            if state.exists():
                for key, value in json.loads(state.read_text()).items():
                    if value.get("name") == "Acceptance":
                        return key
            return None

        with opened(binary, agent, project, profile, session, home) as (proc, log):
            appearance(proc, log)
            target(proc, log, "New snippet", click=True)
            edit_field(proc, log, "Snippet name", "Acceptance")
            target(proc, log, "Insert snippet template", click=True)
            target(proc, log, "Save snippet", click=True)
            key = wait_for(created, proc, "Template was not written", log)
            path = directory / (key + ".css")
            assert "@settings" in path.read_text()
            target(proc, log, "Refractive User Bubbles", click=True)
            wait_for(lambda: json.loads(state.read_text())[key]["values"].get("fx-glass-bubbles") is True,
                     proc, "Template toggle was not written", log)
            target(proc, log, "Edit snippet " + key, click=True)
            edit_field(proc, log, "Snippet CSS " + key, css)
            wait_for(lambda: path.read_text() == css, proc, "Edited CSS was not written", log)

        shot = home / "cold.png"
        with opened(binary, agent, project, profile, session, home, shot) as (proc, log):
            wait_for(lambda: shot.is_file() and shot.read_bytes().endswith(b"IEND\xaeB\x60\x82"),
                     proc, "Missing complete cold screenshot", log)
            with Image.open(shot) as frame:
                counts = {color: count for count, color in frame.convert("RGB").getcolors(frame.width * frame.height)}
                sidebar = counts.get((240, 26, 158), 0)
                bubble = counts.get((8, 205, 111), 0)
            assert sidebar > 1000 and bubble > 100, (sidebar, bubble)
            appearance(proc, log)
            target(proc, log, "Toggle snippet " + key, click=True)
            wait_for(lambda: json.loads(state.read_text())[key]["enabled"] is False,
                     proc, "Disable did not persist", log)
            target(proc, log, "Delete snippet " + key, click=True)
            target(proc, log, "Confirm snippet deletion", click=True)
            wait_for(lambda: not path.exists() and key not in json.loads(state.read_text()),
                     proc, "Deletion did not persist", log)

        return {
            "template_toggle_persisted": True,
            "edited_css_restored": True,
            "sidebar_pixels": sidebar,
            "user_bubble_pixels": bubble,
            "disabled_and_removed": True,
        }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    print(json.dumps(run(parser.parse_args().binary.resolve())))
