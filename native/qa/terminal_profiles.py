"""Verify shell discovery, login arguments and per-pane restart in real macOS terminal windows."""

import argparse
import json
from pathlib import Path
import subprocess
import tempfile

from capture import history
from paste_resources import file_digest, send
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened
from worker_settings_window import close_window


def run(binary, worker, configured):
    with tempfile.TemporaryDirectory(prefix="pi-shell-profile-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        (agent / "bin").mkdir(exist_ok=True)
        # Use two installed system shells. Shell startup is visible independently of widget metadata.
        (home / ".bash_profile").write_text('echo "$$" >> "$HOME/bash-logins"\n')
        (home / ".zprofile").write_text('echo "$$" >> "$HOME/zsh-logins"\n')
        candidate = home / "other-shell"
        candidate.write_text('#!/bin/sh\necho unexpected > "$HOME/untrusted-started"\n')
        candidate.chmod(0o700)
        local = project / ".pi"
        local.mkdir(exist_ok=True)
        (local / "settings.json").write_text(json.dumps({"shellPath": str(candidate)}))
        if configured:
            settings = agent / "settings.json"
            settings.write_text(json.dumps(dict(json.loads(settings.read_text()), shellPath="/bin/zsh")))
        env = {"PI_DESKTOP_RUNTIME": str(worker), "SHELL": "/bin/bash" if configured else "/bin/zsh",
               "ZDOTDIR": str(home)}
        with opened(binary, home, project, agent, profile, history(project, agent),
                    env_overrides=env, launch_cwd=home) as (app, log):
            def row(stem, shell, initial=False):
                file = project / stem
                # The child PID, login profile hook and OS-reported executable verify the actual PTY.
                command = ("""printf '%s\\n' "$$" "$TERM" "$COLORTERM" "$TERM_PROGRAM" "$PWD" "$PATH" """
                           + "> " + stem)
                if initial:
                    send(app, "TERMINAL " + command)
                else:
                    send(app, "TYPE " + command)
                    send(app, "ENTER")
                wait_for(lambda: file.exists() and len(file.read_text().splitlines()) == 6,
                         app, f"No PTY output for {stem}", log, 15)
                pid, term, color, program, cwd, path = file.read_text().splitlines()
                argv = subprocess.check_output(["ps", "-p", pid, "-o", "command="], text=True).strip()
                assert argv.split() == ["/bin/" + shell, "-l"], argv
                assert (term, color, program, Path(cwd), path.split(":").count(str(agent / "bin"))) == (
                    "xterm-256color", "truecolor", "pi-desktop", project, 1), (term, color, program, cwd, path)
                assert pid in (home / (shell + "-logins")).read_text().splitlines()
                return int(pid), argv

            default = "zsh" if configured else "bash"
            other = "bash" if configured else "zsh"
            first_pid, first_args = row("initial", default, True)
            current(app, log, "Split terminal right", click=True)
            split_item = f"Terminal split profile {other}:/bin/{other}"
            current(app, log, split_item)
            assert not (home / f"{other}-logins").exists(), "Profile discovery launched a shell"
            current(app, log, split_item, click=True)
            split_pid, split_args = row("split", other)
            current(app, log, "New terminal", click=True)
            current(app, log, f"Terminal new profile {default}:/bin/{default}", click=True)
            tab_pid, _ = row("newtab", default)
            current(app, log, "Terminal tab 1", click=True)
            before_restart, _ = row("reselected", other)
            assert before_restart == split_pid
            send(app, "TYPE exit 29")
            send(app, "ENTER")
            start = log.stat().st_size

            def exited():
                send(app, "TERMINAL_STATUS PROFILE")
                with log.open("rb") as source:
                    source.seek(start)
                    return any(b"Process exited (29)" in line for line in source)
            wait_for(exited, app, "Second pane did not exit", log)
            send(app, "ENTER")
            restarted, restart_args = row("restart", other)
            assert len({first_pid, split_pid, tab_pid, restarted}) == 4
            current(app, log, "Terminal pane 1", click=True)
            surviving, _ = row("surviving", default)
            assert surviving == first_pid
            # Splitting the left pane again inserts in the middle and leaves the original right pane alive.
            current(app, log, "Split terminal right", click=True)
            current(app, log, split_item, click=True)
            middle, _ = row("inserted", other)
            current(app, log, "Terminal pane 3", click=True)
            right, _ = row("right", other)
            assert middle != right == restarted
            current(app, log, "Split terminal right", click=True)
            current(app, log, split_item, click=True)
            current(app, log, "Split terminal right", visible=False)
            assert not (home / "untrusted-started").exists()
            close_window(app)
            return {"default": first_args, "split": split_args, "restart": restart_args,
                    "new_tab": default, "original_sibling_survived": True,
                    "return_to_tab_restored_selected_split": True, "agent_bin_occurrences": 1,
                    "four_pane_limit": True, "inserted_to_right_of_selected_pane": True,
                    "discovery_did_not_launch_candidate": True,
                    "workspace_shell_setting_ignored": True}


def home_terminal(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-shell-home-") as tmp:
        home = Path(tmp).resolve()
        agent, other, profile = seed(home, 1)
        config = profile / "pi-desktop.json"
        settings = json.loads(config.read_text())
        settings.pop("currentProject", None)
        settings["recentProjects"] = []
        config.write_text(json.dumps(settings))
        env = {"PI_DESKTOP_RUNTIME": str(worker), "SHELL": "/bin/zsh", "ZDOTDIR": str(home)}
        with opened(binary, home, None, agent, profile, None, env_overrides=env, launch_cwd=other) as (app, log):
            receipt = home / "cwd-receipt"
            send(app, 'TERMINAL pwd > "$HOME/cwd-receipt"')
            wait_for(lambda: receipt.is_file() and receipt.read_text().strip(), app,
                     "No PTY in the workspace-free Home window", log, 15)
            assert Path(receipt.read_text().strip()) == home
            close_window(app)
            return True


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--worker", type=Path, required=True)
    args = parser.parse_args()
    binary, worker = args.binary.resolve(), args.worker.resolve()
    result = {"gui_sha256": file_digest(binary), "stock": run(binary, worker, False),
              "global_shell_path": run(binary, worker, True),
              "workspace_free_shell_started_in_home": home_terminal(binary, worker)}
    print(json.dumps(result, indent=2))
