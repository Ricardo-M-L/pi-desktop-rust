"""Capture a real fresh pi Desktop window and verify its draft row and selected model with OCR."""
import argparse
import csv
import io
import json
import os
from pathlib import Path
import signal
import struct
import subprocess
import tempfile
import time

from rpc_turn import fixture_env, seed


def inspect_window(png, language="en", compact=False):
    with png.open("rb") as stream:
        header = stream.read(24)
    assert header.startswith(b"\x89PNG\r\n\x1a\n") and header[12:16] == b"IHDR", png
    width, height = struct.unpack(">II", header[16:24])
    words = subprocess.check_output(
        ["tesseract", str(png), "stdout", "-l", "chi_sim+eng" if language == "zh" else "eng", "--psm", "11", "tsv"],
        text=True, stderr=subprocess.DEVNULL,
    )
    lines = {}
    for word in csv.DictReader(io.StringIO(words), delimiter="\t"):
        if not word["text"].strip():
            continue
        key = tuple(word[k] for k in ("block_num", "par_num", "line_num"))
        lines.setdefault(key, []).append(word)
    def located(text, x0, x1, y0, y1):
        for line in lines.values():
            joined = " ".join(w["text"] for w in line).casefold()
            # Vision engines sometimes merge the two words beside the selected-row dot.
            if "".join(text.split()) not in "".join(joined.split()):
                continue
            for w in line:
                x = (int(w["left"]) + int(w["width"]) / 2) / width
                y = (int(w["top"]) + int(w["height"]) / 2) / height
                if x0 <= x <= x1 and y0 <= y <= y1:
                    return True
        return False
    sidebar, chat, tab = ("对话", "新对话", "新标签页") if language == "zh" else ("conversations", "new chat", "new tab")
    checks = {
        "temporary_sidebar_section": located(sidebar, 0, .31, .10, .68),
        "temporary_sidebar_row": located(chat, 0, .31, .15, .72),
        "configured_composer_model": located("scripted", .20, .79, .33, .64),
        "temporary_welcome": located(chat, .40 if compact else .25, .85 if compact else .65, .16, .52),
        "right_launcher_collapsed" if compact else "right_launcher": located(tab, .63, 1, 0, .27) != compact,
    }
    assert all(checks.values()), (checks, [" ".join(w["text"] for w in line) for line in lines.values()])
    return {"window_pixels": [width, height], **checks}


def capture(executable, output, language="en", theme="light", compact=False):
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-home-window-") as name:
        base = Path(name)
        agent, project, profile = seed(base, 1)
        config = profile / "pi-desktop.json"
        settings = {**json.loads(config.read_text()), "language": language, "theme": theme}
        if compact:
            settings["windowBounds"] = {"width": 900, "height": 650}
        config.write_text(json.dumps(settings))
        png = base / "render.png"
        env = {**fixture_env(agent), "HOME": name, "PI_DESKTOP_SCREENSHOT": str(png)}
        with (base / "desktop.log").open("w+") as log:
            process = subprocess.Popen([executable, "--data-dir", profile, "--agent-dir", agent],
                                       cwd=project, env=env, stdout=log, stderr=log, start_new_session=True)
            try:
                limit = time.monotonic() + 25
                while time.monotonic() < limit and process.poll() is None:
                    if png.exists() and png.read_bytes().endswith(b"IEND\xaeB\x60\x82"):
                        break
                    time.sleep(.1)
                log.flush()
                assert png.exists() and process.poll() is None, (base / "desktop.log").read_text()[-1800:]
                checks = inspect_window(png, language, compact)
                children = subprocess.run(["pgrep","-P",str(process.pid)],capture_output=True,text=True)
                assert children.returncode in (0, 1), children.stderr
                child_names = []
                for pid in children.stdout.split():
                    command = subprocess.run(["ps", "-p", pid, "-o", "comm="], capture_output=True, text=True)
                    if command.returncode == 0:
                        child_names.append(Path(command.stdout.strip()).name)
                assert "pi-runtime" not in child_names, child_names
                assert not list(agent.rglob("*.jsonl")) and not (profile / "sandbox-workspaces").exists()
                output.write_bytes(png.read_bytes())
                return {**checks, "language": language, "theme": theme, "desktop_child_executables": child_names, "persisted_sessions": 0, "draft_directory_created": False}
            finally:
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGTERM)
                    process.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--language", choices=("en", "zh"), default="en")
    parser.add_argument("--theme", choices=("light", "dark"), default="light")
    parser.add_argument("--compact", action="store_true", help="Capture the 900 × 650 layout")
    options = parser.parse_args()
    print(json.dumps(capture(options.executable.resolve(), options.output.resolve(), options.language, options.theme, options.compact), indent=2))
