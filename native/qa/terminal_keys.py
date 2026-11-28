"""Compare terminal key chords against upstream in real windows and real PTY children."""

import argparse
import json
import os
import signal
import subprocess
import tempfile
from pathlib import Path

from capture import history
from paste_resources import file_digest, send
from review_resources import wait_for
from rpc_turn import fixture_env, seed

from resources import ROOT, window

# The final source byte for each chord comes from the child terminal, including NUL.
CASES = [
    ("Up", "ArrowUp", "1b5b41"),
    ("Shift+F1", "Shift+F1", "1b5b313b3250"),
    ("Control+F5", "Control+F5", "1b5b31353b357e"),
    ("Alt+Shift+F12", "Alt+Shift+F12", "1b5b32343b347e"),
    ("Control+Delete", "Control+Delete", "1b5b333b357e"),
    ("Control+PageUp", "Control+PageUp", "1b5b353b357e"),
    ("Control+Alt+PageDown", "Control+Alt+PageDown", "1b5b363b377e"),
    ("Control+Backspace", "Control+Backspace", "08"),
    ("Alt+Backspace", "Alt+Backspace", "1b7f"),
    ("Alt+Enter", "Alt+Enter", "1b0d"),
    ("Alt+Escape", "Alt+Escape", "1b1b"),
    ("Shift+Tab", "Shift+Tab", "1b5b5a"),
    ("Control+[", "Control+BracketLeft", "1b"),
    ("Control+6", "Control+Digit6", "1e"),
    ("Control+8", "Control+Digit8", "7f"),
    ("Alt+B", "Alt+b", "1b62"),
    ("Shift+Alt+F", "Shift+Alt+f", "1b46"),
    ("Alt+4", "Alt+Digit4", "1b34"),
    ("Control+Space", "Control+Space", "00"),
    ("F8", "F8", "1b5b31397e"),  # The child switches DECCKM on and acknowledges it.
    ("Up", "ArrowUp", "1b4f41"),
    ("Home", "Home", "1b4f48"),
    ("Alt+Left", "Alt+ArrowLeft", "1b5b313b3344"),
]
CAPTURE = """import json, os, tty
from pathlib import Path
tty.setraw(0)
rows=os.get_terminal_size(0).lines
total=rows*4
os.write(1, ''.join('KEY_ROW_%04d_END\\r\\n' % i for i in range(total)).encode())
Path('ready.json.tmp').write_text(json.dumps({'rows':rows,'total':total}))
os.replace('ready.json.tmp','ready.json')
seen=b''
application=False
with open('key-bytes','wb',buffering=0) as log:
 while True:
  piece=os.read(0,2048)
  if not piece: break
  log.write(piece); seen+=piece
  if not application and b'\\x1b[19~' in seen:
   application=True; os.write(1,b'\\x1b[?1hAPPLICATION_CURSOR_ON\\r\\n')
  if seen.endswith(b'~DONE~'):
   os.write(1,b'KEY_CAPTURE_DONE\\r\\n'); break
"""


def native(binary, worker, home, agent, project, profile, env):
    log = home / "rust.log"
    with log.open("w") as sink:
        proc = subprocess.Popen(
            [
                binary,
                "--agent-dir",
                agent,
                "--project",
                project,
                "--data-dir",
                profile,
                "--session",
                history(project, agent),
            ],
            cwd=project,
            env=env,
            stdin=subprocess.PIPE,
            stdout=sink,
            stderr=sink,
            text=True,
            start_new_session=True,
        )
        try:
            wait_for(lambda: window(proc.pid), proc, "No native terminal window", log)
            send(proc, "TERMINAL python3 key_capture.py")
            wait_for(
                lambda: (project / "ready.json").exists(),
                proc,
                "PTY fixture did not start",
                log,
            )
            size = json.loads((project / "ready.json").read_text())

            def visible(needle, present=True):
                start = log.stat().st_size

                def observed():
                    send(proc, "TERMINAL_STATUS " + needle)
                    with log.open() as r:
                        r.seek(start)
                        for line in r:
                            if line.startswith("PI_TERMINAL_STATE "):
                                state = json.loads(line.split(" ", 1)[1])
                                if (
                                    state["needle"] == needle
                                    and state["panes"]
                                    and state["panes"][0]["visibleText"] == present
                                ):
                                    return True
                    return False

                wait_for(observed, proc, "Unexpected viewport at " + needle, log)

            def row(n, present=True):
                visible(f"KEY_ROW_{n:04d}_END", present)

            edge = size["total"] - size["rows"] + 1
            row(size["total"] - 1)
            send(proc, "KEY Shift+PageUp")
            row(edge)
            row(edge + 1, False)
            row(edge - size["rows"] + 1)
            row(edge - size["rows"], False)
            send(proc, "KEY Shift+PageDown")
            row(size["total"] - 1)
            for key, _, _ in CASES:
                send(proc, "KEY " + key)
                if key == "F8":
                    visible("APPLICATION_CURSOR_ON")
            send(proc, "TYPE ~DONE~")
            visible("KEY_CAPTURE_DONE")
            return {
                "rows": size["rows"],
                "page_moved_exact_rows": size["rows"] - 1,
                "gui_sha256": file_digest(binary),
            }
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                proc.wait(timeout=10)


def run(kind, binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-terminal-key-") as tmp:
        home = Path(tmp)
        agent, project, profile = seed(home, 1)
        env = dict(
            fixture_env(agent),
            HOME=tmp,
            SHELL="/bin/sh",
            XDG_CONFIG_HOME=str(home / ".config"),
            PI_DESKTOP_QA_INPUT="1",
            PI_DESKTOP_RUNTIME=str(worker),
        )
        (project / "key_capture.py").write_text(CAPTURE)
        (project / "cases.json").write_text(
            json.dumps(
                [{"web": web, "application": key == "F8"} for key, web, _ in CASES]
            )
        )
        if kind == "rust":
            report = native(binary, worker, home, agent, project, profile, env)
        else:
            settings = agent / "settings.json"
            settings.write_text(
                json.dumps(dict(json.loads(settings.read_text()), shellPath="/bin/sh"))
            )
            result = subprocess.run(
                ["node", ROOT / "native/qa/terminal_keys_reference.cjs", home],
                cwd=ROOT,
                env=env,
                check=False,
                capture_output=True,
                text=True,
                timeout=75,
            )
            if result.returncode:
                raise RuntimeError(result.stderr[-2300:])
            report = json.loads(result.stdout)
            report["main_sha256"] = file_digest(ROOT / "out/main/index.js")
        captured = (project / "key-bytes").read_bytes()
        expected = bytes.fromhex("".join(raw for _, _, raw in CASES)) + b"~DONE~"
        assert captured == expected, {
            "client": kind,
            "expected": expected.hex(),
            "received": captured.hex(),
        }
        return dict(
            report,
            chords=len(CASES),
            pty_bytes=captured.hex(),
            includes_literal_nul=True,
            cursor_modes=["normal", "application"],
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path)
    parser.add_argument("--worker", required=True, type=Path)
    parser.add_argument(
        "--client", choices=["rust", "electron", "both"], default="both"
    )
    args = parser.parse_args()
    if args.client != "electron" and args.binary is None:
        parser.error("--binary is required for the Rust window")
    result = {
        name: run(
            name, args.binary.resolve() if args.binary else None, args.worker.resolve()
        )
        for name in (["electron", "rust"] if args.client == "both" else [args.client])
    }
    print(json.dumps(result, indent=2))
