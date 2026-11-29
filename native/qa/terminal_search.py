"""Exercise exact terminal matches through the actual selection-to-composer controls."""

import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile

from capture import history
from models_resources import target
from paste_resources import file_digest, send
from resources import ROOT, window
from review_resources import wait_for
from rpc_turn import fixture_env, seed


LINE = "LEFT_GUARD PiQuErY MIDDLE_GUARD PIQUERY RIGHT_GUARD"
QUERY = "piquery"


def run(binary, worker, reference=False):
    with tempfile.TemporaryDirectory(prefix="pi-terminal-find-") as tmp:
        home = Path(tmp)
        agent, project, profile = seed(home, 1)
        (project / "emit-line").write_text(f"stty size > before-find\nprintf '%s\\n' '{LINE}'\n")
        (project / "emit-wide").write_text(
            "stty size > during-find\n"
            "set -- $(stty size); spaces=$(($2 - 2))\n"
            """printf '%*sW界Q\\n' "$spaces" ''\n"""
            """printf '%*sW\\r\\n界Q\\n' "$spaces" ''\n"""
            "printf '%s\\n' WIDE_READY\n"
        )
        env = dict(
            fixture_env(agent),
            HOME=str(home),
            SHELL="/bin/sh",
            XDG_CONFIG_HOME=str(home / ".config"),
            PI_DESKTOP_QA_INPUT="1",
            PI_DESKTOP_RUNTIME=str(worker),
        )
        if reference:
            settings = agent / "settings.json"
            settings.write_text(
                json.dumps(dict(json.loads(settings.read_text()), shellPath="/bin/sh"))
            )
            run = subprocess.run(
                ["node", ROOT / "native/qa/terminal_search_reference.cjs", home],
                cwd=ROOT,
                env=env,
                text=True,
                capture_output=True,
                timeout=75,
            )
            if run.returncode:
                raise RuntimeError(run.stderr[-2400:])
            report = {
                **json.loads(run.stdout),
                "renderer_sha256": file_digest(ROOT / "out/renderer/index.html"),
                "main_sha256": file_digest(ROOT / "out/main/index.js"),
            }
        else:
            report = native(binary, agent, project, profile, env)
        grid = {}
        for stage in ("before-find", "during-find", "after-find"):
            rows, columns = map(int, (project / stage).read_text().split())
            grid[stage] = {"rows": rows, "columns": columns}
        assert grid["before-find"] == grid["during-find"] == grid["after-find"], grid
        report["shell_grid"] = grid
        report["escape_returned_keyboard_to_shell"] = True
        choices = [f"```\n{word}\n```" for word in ("PiQuErY", "PIQUERY")]
        drafts = report["drafts"]
        assert drafts == [choices[0], choices[1], choices[0]], report
        assert report["wideDrafts"] == ["```\nW界Q\n```"], report
        return {
            **report,
            "fixture_line": LINE,
            "query": QUERY,
            "keys": ["Enter", "Enter", "Shift+Enter"],
            "selection_only_in_fenced_drafts": True,
        }


def native(binary, agent, project, profile, env):
    log = project.parent / "app.log"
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
            wait_for(lambda: window(proc.pid), proc, "No native window", log)

            def observe(check, needle="RIGHT_GUARD"):
                start = log.stat().st_size

                def read():
                    send(proc, "TERMINAL_STATUS " + needle)
                    with log.open("rb") as inp:
                        inp.seek(start)
                        value = None
                        for line in inp:
                            if line.startswith(b"PI_TERMINAL_STATE "):
                                state = json.loads(line[len(b"PI_TERMINAL_STATE ") :])
                                if state["panes"] and check(state):
                                    value = state
                        return value

                return wait_for(
                    read, proc, "Terminal selection or draft not observed", log, 10
                )

            send(proc, "TERMINAL sh ./emit-line")
            observe(lambda s: s["panes"][0]["visibleText"])
            records = []
            drafts = []
            previous_draft = ""
            target(proc, log, "Find in terminal", click=True)
            send(proc, "TYPE " + QUERY)
            for action in ("ENTER", "ENTER", "SHIFT_ENTER"):
                send(proc, action)
                state = observe(
                    lambda s: (
                        s["panes"][0]["selection"] in ("PiQuErY", "PIQUERY")
                        and (
                            not records
                            or s["panes"][0]["selection"] != records[-1]["selection"]
                        )
                    )
                )
                pane = state["panes"][0]
                records.append({"selection": pane["selection"], "match": pane["match"]})
                target(proc, log, "Add terminal selection to chat", click=True)
                text = f"```\n{pane['selection']}\n```"
                expected = previous_draft + "\n" + text if previous_draft else text
                observe(lambda s: s["draft"] == expected)
                drafts.append(text)
                previous_draft = expected
                if len(drafts) < 3:
                    target(proc, log, "Terminal search query", click=True)
            target(proc, log, "Terminal pane 1", click=True)
            send(proc, "TYPE sh ./emit-wide")
            send(proc, "ENTER")
            observe(lambda s: s["panes"][0]["visibleText"], "WIDE_READY")
            target(proc, log, "Terminal search query", click=True)
            send(proc, "SELECT_ALL")
            send(proc, "TYPE W界Q")
            for _ in range(2):
                send(proc, "ENTER")
                observe(
                    lambda s: (
                        s["panes"][0]["selection"] == "W界Q"
                        and s["panes"][0]["match"] == [1, 1]
                    ),
                    "WIDE_READY",
                )
            text = "```\nW界Q\n```"
            target(proc, log, "Add terminal selection to chat", click=True)
            previous_draft += "\n" + text
            observe(lambda s: s["draft"] == previous_draft, "WIDE_READY")
            target(proc, log, "Terminal search query", click=True)
            send(proc, "ESCAPE")
            observe(lambda s: not s["panes"][0]["finding"], "WIDE_READY")
            # The very next command must go straight to the existing shell.
            send(proc, "TYPE stty size > after-find")
            send(proc, "ENTER")
            wait_for(lambda: (project / "after-find").is_file() and (project / "after-find").stat().st_size,
                     proc, "Escape did not return keyboard focus to the shell", log)
            wide = [text]
            return {
                "drafts": drafts,
                "matches": records,
                "wideDrafts": wide,
                "wideMatchCount": 1,
                "desktop_sha256": file_digest(binary),
            }
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
            proc.wait(timeout=10)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reference", action="store_true")
    parser.add_argument(
        "--binary", type=Path, default=ROOT / "target/release/pi-desktop"
    )
    parser.add_argument(
        "--worker", type=Path, default=ROOT / "target/release/pi-runtime"
    )
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    report = (
        json.dumps(
            run(args.binary.resolve(), args.worker.resolve(), args.reference), indent=2
        )
        + "\n"
    )
    if args.output:
        args.output.write_text(report)
    print(report, end="")
