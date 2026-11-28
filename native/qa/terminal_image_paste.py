"""Paste a synthetic clipboard image into a real shell and verify its single literal argument."""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import platform
import tempfile

from models_resources import target
from paste_resources import file_digest, png_fixture, send
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


def visible(proc, log, *needles):
    offset = log.stat().st_size
    probe = 0

    def shown():
        nonlocal probe
        send(proc, "TERMINAL_STATUS " + needles[probe % len(needles)])
        probe += 1
        with log.open("rb") as source:
            source.seek(offset)
            for line in source.read().decode().splitlines():
                if line.startswith("PI_TERMINAL_STATE "):
                    state = json.loads(line.split(" ", 1)[1])
                    if state["needle"] in needles and state["panes"][0]["visibleText"]:
                        return True

    wait_for(shown, proc, f"Shell did not show either filename fragment {needles}", log, 8)


def run(binary, worker, shell):
    with tempfile.TemporaryDirectory(prefix="pi-terminal-image-") as folder:
        home = Path(folder).resolve() / "QA O'Brien & 中文 $literal; [path]"
        home.mkdir()
        agent, project, profile = seed(home, 1)
        settings = agent / "settings.json"
        settings.write_text(json.dumps(dict(json.loads(settings.read_text()), shellPath=str(shell))))
        png = png_fixture()
        digest = hashlib.sha256(png).hexdigest()
        fixture = home / "clipboard.html"
        fixture.write_text('<img src="data:image/png;base64,' + base64.b64encode(png).decode() + '">')
        recorder = project / "image-receipt"
        recorder.write_text("""#!/usr/bin/python3
import hashlib, json, pathlib, sys
args = sys.argv[1:]
data = {'argc': len(args), 'args': args}
if len(args) == 1 and pathlib.Path(args[0]).is_file():
    data['sha256'] = hashlib.sha256(pathlib.Path(args[0]).read_bytes()).hexdigest()
pathlib.Path('receipt.json').write_text(json.dumps(data))
""")
        recorder.chmod(0o700)
        receipt = project / "receipt.json"
        env = {"PI_DESKTOP_QA_PASTE_HTML": str(fixture), "PI_DESKTOP_RUNTIME": str(worker), "SHELL": str(shell), "ZDOTDIR": str(home)}
        with opened(binary, home, project, agent, profile, None, env_overrides=env) as (proc, log):
            send(proc, "TERMINAL echo $$ > shell-pid")
            pid_file = project / "shell-pid"
            wait_for(pid_file.exists, proc, "Shell did not start", log)
            pid = int(pid_file.read_text())
            target(proc, log, "Terminal pane 1", click=True)
            send(proc, "TYPE ./image-receipt ")
            # Rich and text flavors together are a single terminal paste. Only the image is used.
            send(proc, "PASTE_FIXTURE UNWANTED_TEXT_FLAVOR")
            files = lambda: list((profile / "clipboard-images").glob("pi-clipboard-*.png"))
            wait_for(lambda: len(files()) == 1, proc, "Clipboard image was not published", log, 8)
            image = files()[0]
            assert image.read_bytes() == png and (image.stat().st_mode & 0o077) == 0
            # One part of the filename can cross a wrapped terminal row. The next
            # check verifies the entire quoted path and exact image contents in the shell.
            visible(proc, log, image.stem[-12:-6], image.stem[-6:])
            assert not receipt.exists()
            send(proc, "ENTER")
            wait_for(lambda: receipt.is_file() and receipt.stat().st_size, proc, "Image argument was not received by shell", log, 8)
            received = json.loads(receipt.read_text())
            assert received == {"argc": 1, "args": [str(image)], "sha256": digest}, received

            send(proc, "TYPE printf '%s' ")
            send(proc, "PASTE_FIXTURE 'ordinary text'")
            send(proc, "TYPE > plain-receipt")
            send(proc, "ENTER")
            plain = project / "plain-receipt"
            wait_for(lambda: plain.is_file() and plain.read_text() == "ordinary text", proc, "Plain paste changed", log)

            current(proc, log, "Hide terminal drawer", click=True)
            current(proc, log, "Terminal pane 1", False)
            send(proc, "PASTE_FIXTURE hidden-input")
            send(proc, "TERMINAL echo $$ > resumed-pid")
            resumed = project / "resumed-pid"
            wait_for(lambda: resumed.is_file() and resumed.read_text().strip() == str(pid),
                     proc, "Hidden shell received the paste or restarted", log)
            current(proc, log, "Close terminal pane", click=True)
            current(proc, log, "Terminal pane 1", False)
            def reaped():
                try:
                    os.kill(pid, 0)
                    return False
                except ProcessLookupError:
                    return True
            wait_for(reaped, proc, "Pane close did not release shell", log)
            send(proc, "PASTE_FIXTURE closed-input")
            current(proc, log, "Terminal pane 1", False)
            assert len(files()) == 1 and image.read_bytes() == png
        return {"host": platform.platform(), "gui_sha256": file_digest(binary), "worker_sha256": file_digest(worker),
                "shell": str(shell), "clipboard_source": "In-memory QA image and text flavors",
                "image_bytes": len(png), "image_sha256": digest, "shell_argc": received["argc"],
                "shell_argument_matched_staged_path": True, "shell_read_sha256": received["sha256"],
                "private_staged_file": True, "no_submit_before_enter": True, "ordinary_text_paste": "ordinary text",
                "parent_directory": home.name, "hidden_paste_left_shell_unchanged": True, "closed_pty_reaped": True}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--shell", type=Path, default=Path("/bin/sh"))
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve(), args.shell), ensure_ascii=False, indent=2))
