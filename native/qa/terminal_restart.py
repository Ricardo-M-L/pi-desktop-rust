"""Keep an exited PTY on screen, then restart that pane through a real egui window."""

import argparse
import json
import os
import platform
import signal
import subprocess
import tempfile
from pathlib import Path

from capture import history
from models_resources import target
from paste_resources import file_digest, send
from review_resources import wait_for
from rpc_turn import fixture_env, seed

from resources import ROOT, window


def run(binary, worker, reference=False):
    with tempfile.TemporaryDirectory(prefix="pi-terminal-restart-") as tmp:
        home = Path(tmp)
        agent, project, profile = seed(home, 1)
        shell = home / "fixture-shell"
        shell.write_text(
            '#!/bin/sh\nprintf "%s\\n" "$$" >> "$HOME/shell-starts"\nexec /bin/sh -i\n'
        )
        shell.chmod(0o700)
        env = dict(
            fixture_env(agent),
            HOME=str(home),
            SHELL=str(shell),
            XDG_CONFIG_HOME=str(home / ".config"),
            PI_DESKTOP_QA_INPUT="1",
            PI_DESKTOP_RUNTIME=str(worker),
        )
        settings = agent / "settings.json"
        settings.write_text(
            json.dumps(dict(json.loads(settings.read_text()), shellPath=str(shell)))
        )
        if reference:
            result = subprocess.run(
                ["node", ROOT / "native/qa/terminal_restart_reference.cjs", home],
                cwd=ROOT,
                env=env,
                text=True,
                capture_output=True,
                check=False,
                timeout=75,
            )
            if result.returncode:
                raise RuntimeError(result.stderr[-1600:])
            return dict(
                json.loads(result.stdout),
                platform=platform.platform(),
                bundleSha256=file_digest(ROOT / "out/main/index.js"),
            )
        log = home / "app.log"
        starts = home / "shell-starts"
        with log.open("w") as out:
            proc = subprocess.Popen(
                [
                    binary,
                    "--agent-dir",
                    agent,
                    "--data-dir",
                    profile,
                    "--project",
                    project,
                    "--session",
                    history(project, agent),
                ],
                cwd=project,
                env=env,
                stdin=subprocess.PIPE,
                stdout=out,
                stderr=out,
                text=True,
                start_new_session=True,
            )
            try:
                wait_for(lambda: window(proc.pid), proc, "No desktop window", log)

                def inspect(text, expected, focus):
                    offset = log.stat().st_size

                    def matches():
                        send(proc, "TERMINAL_STATUS " + text)
                        with log.open("rb") as reader:
                            reader.seek(offset)
                            lines = reader.read().decode().splitlines()
                        for line in reversed(lines):
                            if not line.startswith("PI_TERMINAL_STATE "):
                                continue
                            state = json.loads(line.removeprefix("PI_TERMINAL_STATE "))
                            if (
                                state["needle"] == text
                                and state["focused"] == focus
                                and [
                                    (p["exit"], p["visibleText"])
                                    for p in state["panes"]
                                ]
                                == expected
                            ):
                                return state
                        return None

                    return wait_for(
                        matches, proc, f"Terminal {text} {expected}", log, 12
                    )

                def enter(command):
                    send(proc, "TYPE " + command)
                    send(proc, "ENTER")

                send(
                    proc,
                    """TERMINAL printf 'KEEP_%s\\n' SIBLING; echo $$ > first-pid""",
                )
                inspect("KEEP_SIBLING", [(None, True)], 0)
                target(proc, log, "Split terminal right", click=True)
                target(proc, log, f"Terminal split profile other:{shell}", click=True)
                inspect("KEEP_SIBLING", [(None, True), (None, False)], 1)
                enter("""printf 'KEEP_%s\\n' FINAL; exit 37""")
                message = "Process exited (37) · Press Enter to restart"
                stopped = inspect("KEEP_FINAL", [(None, False), (message, True)], 1)
                send(proc, "TYPE touch unexpected")
                inspect("unexpected", [(None, False), (message, False)], 1)
                target(proc, log, "Terminal pane 1", click=True)
                enter("echo $$ > still-running-pid")
                wait_for(
                    lambda: (project / "still-running-pid").exists(),
                    proc,
                    "Sibling shell",
                    log,
                )
                assert (project / "first-pid").read_text() == (
                    project / "still-running-pid"
                ).read_text()
                target(proc, log, "Terminal pane 2", click=True)
                send(proc, "ENTER")
                inspect("KEEP_FINAL", [(None, False), (None, False)], 1)
                enter("""printf 'NEW_%s\\n' SHELL; echo $$ > restarted-pid""")
                restarted = inspect("NEW_SHELL", [(None, False), (None, True)], 1)
                pids = starts.read_text().splitlines()
                assert len(pids) == len(set(pids)) == 3
                assert (project / "restarted-pid").read_text().strip() == pids[2]
                assert not (project / "unexpected").exists()
                return {
                    "platform": platform.platform(),
                    "binarySha256": file_digest(binary),
                    "exitedSplit": stopped,
                    "restartedSplit": restarted,
                    "shellStarts": len(pids),
                    "siblingPidUnchanged": True,
                    "workspaceVerified": True,
                    "exitedInputDiscarded": True,
                }
            finally:
                if proc.poll() is None:
                    os.killpg(proc.pid, signal.SIGTERM)
                proc.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "binary", type=Path, nargs="?", default=ROOT / "target/release/pi-desktop-qa"
    )
    parser.add_argument(
        "worker", type=Path, nargs="?", default=ROOT / "target/release/pi-runtime"
    )
    parser.add_argument("--output", type=Path)
    parser.add_argument("--reference", action="store_true")
    args = parser.parse_args()
    proof = (
        json.dumps(
            run(args.binary.resolve(), args.worker.resolve(), args.reference), indent=2
        )
        + "\n"
    )
    if args.output:
        args.output.write_text(proof)
    print(proof)
