"""Compare settings navigation and prompt catalog geometry in two real macOS apps."""
import argparse
import json
import os
import re
import signal
import subprocess
import tempfile
from pathlib import Path

from adapter_slash import state
from capture import history
from models_resources import target, edit_field
from paste_resources import send
from resources import ROOT
from review_resources import wait_for
from rpc_turn import fixture_env, seed
from theme_studio import opened


def fixture(home, width):
    agent, project, profile = seed(home, 1)
    path = profile / "pi-desktop.json"
    config = json.loads(path.read_text())
    config["windowBounds"]["width"] = width
    path.write_text(json.dumps(config))
    return agent, project, profile


def position(proc, log, name):
    target(proc, log, name)
    points = re.findall(r"PI_TARGET " + re.escape(name) + r" ([\d.]+) ([\d.]+)", log.read_text())
    return tuple(map(float, points[-1]))


def reference(output, width):
    with tempfile.TemporaryDirectory(prefix="pi-nav-electron-") as temp:
        home = Path(temp).resolve()
        agent, project, profile = fixture(home, width)
        env = {**fixture_env(agent), "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")}
        app = subprocess.Popen(
            [ROOT / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron",
             ROOT / "out/main/index.js", "--user-data-dir=" + str(profile), "--lang=en-US",
             "--remote-debugging-address=127.0.0.1", "--remote-debugging-port=0"],
            cwd=project, env=env, start_new_session=True,
            stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        )
        try:
            args = ["node", ROOT / "native/qa/settings_navigation_reference.cjs", profile]
            if output:
                args.append(output)
            result = subprocess.run(args, cwd=ROOT, env=env, stdout=subprocess.PIPE,
                                    check=True, text=True, timeout=45)
            return json.loads(result.stdout.splitlines()[-1])
        finally:
            if app.poll() is None:
                os.killpg(app.pid, signal.SIGTERM)
                app.wait(timeout=10)


def capture_window(proc, log, path):
    import Quartz

    def window_id():
        for window in Quartz.CGWindowListCopyWindowInfo(Quartz.kCGWindowListOptionOnScreenOnly, 0):
            if window.get(Quartz.kCGWindowOwnerPID) == proc.pid and window.get(Quartz.kCGWindowLayer) == 0:
                return window[Quartz.kCGWindowNumber]
        return None

    window = wait_for(window_id, proc, "Missing native window", log)
    subprocess.run(["screencapture", "-x", "-o", "-l", str(window), str(path)], check=True)


def assert_workspace_input(proc, log, draft):
    send(proc, "FOCUS_PASTE_FIXTURE")
    send(proc, "SELECT_ALL")
    send(proc, "TYPE " + draft)
    state(proc, log, draft=draft)
    target(proc, log, "Submit composer")


def native(binary, worker, output, width):
    with tempfile.TemporaryDirectory(prefix="pi-nav-native-") as temp:
        home = Path(temp).resolve()
        agent, project, profile = fixture(home, width)
        session = history(project, agent)
        with opened(binary, home, project, agent, profile, session,
                    env_overrides={"PI_DESKTOP_RUNTIME": str(worker)}) as (proc, log):
            def click(label):
                target(proc, log, label, click=True)

            click("Settings")
            target(proc, log, "Settings page general")
            rail_start = position(proc, log, "Settings navigation left")
            rail_end = position(proc, log, "Settings navigation right")
            edit_field(proc, log, "Search settings", "PI_NO_SETTINGS_472")
            target(proc, log, "No matching settings")
            edit_field(proc, log, "Search settings", "prompts")
            click("Settings Prompts")
            target(proc, log, "Settings page prompts")
            target(proc, log, "Global system prompt")
            filtered = position(proc, log, "Settings navigation right")
            start = position(proc, log, "Prompt catalog start")
            end = position(proc, log, "Prompt catalog end")
            editor = position(proc, log, "Prompt editor start")
            if output:
                capture_window(proc, log, output)
            click("Back from settings")
            assert_workspace_input(proc, log, "navigation draft")
            click("Settings")
            target(proc, log, "Settings page general")
            target(proc, log, "Settings Appearance")
            send(proc, "ESCAPE")
            assert_workspace_input(proc, log, "returned with escape")
        return {
            "rail_width": rail_end[0] - rail_start[0],
            "filtered_rail_width": filtered[0] - rail_start[0],
            "columns": editor[0] > start[0] + 100,
            "catalog_width": end[0] - start[0],
            "no_matches": True, "prompts": True, "back": True, "cleared_on_reopen": True,
        }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--screenshots", type=Path)
    parser.add_argument("--width", type=int, default=1280)
    args = parser.parse_args()
    folder = args.screenshots.resolve() if args.screenshots else None
    if folder:
        folder.mkdir(parents=True, exist_ok=True)
    electron = reference(folder / "electron.png" if folder else None, args.width)
    rust = native(args.binary.resolve(), args.worker.resolve(),
                  folder / "rust.png" if folder else None, args.width)
    assert abs(electron["rail_width"] - rust["rail_width"]) <= 1, (electron, rust)
    assert abs(electron["rail_width"] - rust["filtered_rail_width"]) <= 1, (electron, rust)
    assert electron["columns"] == rust["columns"] == (args.width >= 1024), (electron, rust)
    assert abs(electron["catalog_width"] - rust["catalog_width"]) <= 2, (electron, rust)
    print(json.dumps({"electron": electron, "rust": rust}))
