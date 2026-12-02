"""Compare tab, pane and shell lifetime through the two real macOS GUIs."""

import argparse
from contextlib import contextmanager
import json
import os
from pathlib import Path
import subprocess
import tempfile

from capture import history
from paste_resources import file_digest, send
from resources import ROOT
from review_line_reference import current
from review_resources import REFERENCE, wait_for
from rpc_turn import fixture_env, seed
from terminal_height import point
from terminal_pointer import Electron, Native
from theme_studio import opened
from worker_settings_window import close_window


class NativeTabs(Native):
    def command(self, op, n=None, value=None):
        def click(label):
            current(self.proc, self.log, label, click=True)

        if op == "pid":
            return self.proc.pid
        if op == "marker":
            self.index = n - 1
            wait_for(lambda: self.status(value)["visibleText"], self.proc, "Missing terminal marker " + value, self.log, 8)
            self.index = 0
        elif op in ("new", "split"):
            click("New terminal" if op == "new" else "Split terminal right")
            click(f"Terminal {op} profile bash:/bin/bash")
        elif op in ("header", "tab", "close-tab", "close-pane"):
            label = {"header": "Terminal pane header", "tab": "Terminal tab", "close-tab": "Close terminal tab",
                     "close-pane": "Close terminal pane"}[op]
            click(f"{label} {n}")
        elif op == "middle":
            x, y = point(self.proc, self.log, f"Terminal tab {n}")
            for kind in ("move", "down", "up"):
                self.pointer(kind, x, y, "middle", 0)
        elif op == "resize":
            x, y = point(self.proc, self.log, f"Resize terminal split {n}")
            self.pointer("move", x, y, "left", 0)
            self.pointer("down", x, y, "left", 0)
            for step in range(1, 9):
                self.pointer("move", x + value * step / 8, y, "left", 0)
            self.pointer("up", x + value, y, "left", 0)
        elif op == "widths":
            out = []
            for self.index in range(n):
                out.append(self.status("TAB_FIXTURE")["geometry"]["rect"][2])
            self.index = 0
            return out
        elif op == "theme":
            self.theme(value)
        elif op == "capture":
            self.capture(Path(value))
        elif op == "type":
            send(self.proc, "TYPE " + value)
            send(self.proc, "ENTER")
            return True
        elif op == "hidden":
            current(self.proc, self.log, "Terminal pane 1", visible=False)
        else:
            raise ValueError(op)


@contextmanager
def client(kind, home, agent, project, profile, binary, worker, *, blank=False):
    if kind == "rust":
        screen = home / "frame.png"
        env = {"PI_DESKTOP_RUNTIME": str(worker), "SHELL": "/bin/bash", "PI_DESKTOP_QA_WINDOW_CAPTURE": str(screen)}
        session = None if blank else history(project, agent)
        with opened(binary, home, project, agent, profile, session, env_overrides=env) as (proc, log):
            if blank:
                current(proc, log, "New session", click=True)
            send(proc, "TERMINAL true")
            yield NativeTabs(proc, log, screen)
            close_window(proc)
    else:
        env = dict(fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"),
                   SHELL="/bin/bash", PI_DESKTOP_E2E="1", PI_DESKTOP_E2E_PROJECT=str(project))
        log = home / "electron.log"
        with log.open("w") as sink, subprocess.Popen(
            ["node", ROOT / "native/qa/terminal_tabs_reference.cjs", home], cwd=ROOT, env=env,
            stdin=subprocess.PIPE, stdout=sink, stderr=sink, text=True,
        ) as proc:
            try:
                yield Electron(proc, log)
            finally:
                if proc.poll() is None:
                    send(proc, json.dumps({"op": "quit"}))
                    proc.stdin.close()
                    proc.wait(timeout=15)


def run(kind, output, binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-terminal-tabs-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        config = profile / "pi-desktop.json"
        config.write_text(json.dumps({**json.loads(config.read_text()), "theme": "system"}))
        with client(kind, home, agent, project, profile, binary, worker) as app:
            action = app.command
            shells, reaped, captures, refocused = {}, [], {}, []

            def receipt(name, expected=None):
                file = project / ("pid-" + name)
                if not action("type", value="echo $$ > " + file.name):
                    refocused.append(name)
                pid = wait_for(lambda: int(file.read_text()) if file.exists() and file.read_text().strip().isdigit() else None,
                               app.proc, "Missing focused shell receipt " + name, app.log, 5)
                if expected:
                    assert pid == shells[expected], (name, expected, shells, pid)
                else:
                    assert pid not in shells.values(), (name, pid, shells)
                    shells[name] = pid

            def gone(*names):
                def stopped(name):
                    try:
                        os.kill(shells[name], 0)
                    except ProcessLookupError:
                        return True
                    return False
                wait_for(lambda: all(stopped(name) for name in names), app.proc, "Shells still running " + str(names), app.log, 6)
                reaped.extend(names)

            receipt("a")
            action("split")
            receipt("b")
            action("split")
            receipt("c")
            equal = action("widths", n=3)
            action("resize", n=1, value=64)
            resized = action("widths", n=3)
            assert resized[0] > equal[0] + 35 and resized[1] < equal[1] - 35, (equal, resized)
            assert abs(resized[2] - equal[2]) < 3, (equal, resized)
            for mode in ("light", "dark"):
                action("theme", value=mode)
                path = output / f"{kind}-{mode}.png"
                action("capture", value=str(path))
                captures[mode] = file_digest(path)
            assert captures["light"] != captures["dark"]
            action("close-pane", n=2)
            gone("b")
            remaining = action("widths", n=2)
            assert abs(remaining[0] / remaining[1] - resized[0] / resized[2]) < 0.025, (resized, remaining)
            receipt("survived-middle-pane", "c")
            action("header", n=1)
            receipt("focused-header", "a")
            action("new")
            receipt("d")
            action("new")
            receipt("e")
            action("close-tab", n=1)
            gone("a", "c")
            receipt("survived-background-tab", "e")
            action("tab", n=1)
            action("split")
            receipt("f")
            action("new")
            receipt("g")
            action("split")
            receipt("h")
            action("tab", n=1)
            receipt("restored-first-split", "f")
            action("close-tab", n=1)
            gone("d", "f")
            receipt("fell-back-to-last-tab-and-split", "h")
            action("middle", n=1)
            gone("e")
            receipt("survived-middle-click", "h")
            action("close-pane", n=2)
            gone("h")
            receipt("last-pane", "g")
            action("close-tab", n=1)
            gone("g")
            action("hidden")
            assert sorted(reaped) == sorted(shells)
            return {"distinct_shells": len(shells), "reaped": reaped, "all_selected_shell_receipts_matched": True,
                    "receipts_requiring_grid_refocus": refocused,
                    "widths_before_drag": equal, "widths_after_drag": resized, "widths_after_close": remaining,
                    "same_window_captures_sha256": captures}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--worker", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--app", choices=["rust", "electron", "both"], default="both")
    args = parser.parse_args()
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=True)
    report = {"reference": REFERENCE, "binary_sha256": file_digest(args.binary), "worker_sha256": file_digest(args.worker)}
    for kind in (("rust", "electron") if args.app == "both" else (args.app,)):
        report[kind] = run(kind, output, args.binary.resolve(), args.worker.resolve())
    if args.app == "both":
        for key in ("widths_before_drag", "widths_after_drag", "widths_after_close"):
            assert len(report["rust"][key]) == len(report["electron"][key])
            assert all(abs(a - b) < 1.1 for a, b in zip(report["rust"][key], report["electron"][key])), key
    print(json.dumps(report, indent=2))
