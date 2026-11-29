"""Verify actual Linux login shells and split-pane restart using a private X11 display."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time

from capture import history
from linux_window_smoke import launched_by, wait
from rpc_turn import fixture_env, seed


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def scenario(binary, worker, home, agent, project, profile, session, default, name):
    log = home / (name + "-window.log")
    prefix = name + "-"
    env = dict(fixture_env(agent), HOME=str(home), XDG_CONFIG_HOME=str(home / ".config"),
               SHELL="/bin/sh", PI_DESKTOP_RUNTIME=str(worker), PI_DESKTOP_QA_INPUT="1",
               DISPLAY=os.environ["DISPLAY"], XAUTHORITY=os.environ["XAUTHORITY"],
               DBUS_SESSION_BUS_ADDRESS=os.environ["DBUS_SESSION_BUS_ADDRESS"],
               GDK_BACKEND="x11", WINIT_UNIX_BACKEND="x11", LIBGL_ALWAYS_SOFTWARE="1")
    env.pop("WAYLAND_DISPLAY", None)
    with log.open("w") as sink:
        app = subprocess.Popen([binary, "--project", project, "--agent-dir", agent, "--data-dir",
                                profile, "--session", session], cwd=home, env=env,
                               stdin=subprocess.PIPE, stdout=sink, stderr=sink, text=True,
                               start_new_session=True)

    def until(predicate, label):
        def observe():
            if app.poll() is not None:
                raise RuntimeError(f"App exited while waiting for {label}: {log.read_text()[-1500:]}")
            return predicate()
        return wait(observe, time.monotonic() + 35, lambda: label + "\n" + log.read_text()[-1200:])

    def xdo(*args, check=True):
        return subprocess.run(["xdotool", *map(str, args)], check=check, env=env,
                              capture_output=True, text=True, timeout=10).stdout.strip()

    def observed(command, response_prefix, match, label):
        offset = log.stat().st_size
        outstanding = False

        def read():
            nonlocal offset, outstanding
            # The native driver consumes one request per frame. Keep one in flight
            # so a slow software-rendered X11 frame cannot queue stale queries.
            if not outstanding:
                app.stdin.write(command + "\n")
                app.stdin.flush()
                outstanding = True
            with log.open("rb") as source:
                source.seek(offset)
                for raw in source:
                    line = raw.decode().rstrip()
                    if line.startswith(response_prefix):
                        outstanding = False
                        value = match(line)
                        if value:
                            return value
                offset = source.tell()
        return until(read, label)

    def control(label):
        """Read the current painted widget position; the actual click goes through XTEST."""
        observed("TARGET_CURRENT " + label, "PI_TARGET_CURRENT " + label + " ", lambda line: line == f"PI_TARGET_CURRENT {label} true",
                 "Missing visible control " + label)
        marker = "PI_TARGET " + label + " "
        xy = observed("TARGET " + label, marker, lambda line: line[len(marker):] if line.startswith(marker) else None,
                      "Missing geometry for " + label)
        return [round(float(value)) for value in xy.split()]

    def command(text):
        xdo("type", "--clearmodifiers", "--delay", "10", text)
        xdo("key", "--clearmodifiers", "Return")

    def receipt(stem, expected):
        pid_file = project / (prefix + stem)
        command("echo $$ > " + pid_file.name)
        pid = until(lambda: int(pid_file.read_text()) if pid_file.is_file() and
                    pid_file.read_text().strip().isdigit() else None, "Missing PTY receipt " + stem)
        proc = Path("/proc") / str(pid)
        assert launched_by(pid, app.pid)
        assert (proc / "cwd").resolve() == project and project != home
        assert (proc / "exe").resolve() == expected.resolve()
        argv = (proc / "cmdline").read_bytes().rstrip(b"\0").split(b"\0")
        assert argv == [os.fsencode(expected), b"-l"], argv
        tty = os.readlink(proc / "fd/0")
        assert tty.startswith("/dev/pts/"), tty
        login_file = home / ("sh-logins" if expected == Path("/bin/sh") else "bash-logins")
        assert str(pid) in login_file.read_text().splitlines()
        initial_env = (proc / "environ").read_bytes().split(b"\0")
        entries = dict(entry.split(b"=", 1) for entry in initial_env if b"=" in entry)
        assert entries[b"TERM"] == b"xterm-256color" and entries[b"COLORTERM"] == b"truecolor"
        assert entries[b"TERM_PROGRAM"] == b"pi-desktop"
        assert entries[b"PATH"].split(b":").count(os.fsencode(agent / "bin")) == 1
        return {"pid": pid, "argv": list(map(os.fsdecode, argv)),
                "executable": str((proc / "exe").resolve()), "cwd": str(project), "tty": tty}

    try:
        window = until(lambda: xdo("search", "--onlyvisible", "--name", "^pi Desktop$", check=False),
                       "Missing X11 window").splitlines()[0]
        assert launched_by(int(xdo("getwindowpid", window)), app.pid)
        xdo("windowfocus", "--sync", window)
        xdo("mousemove", "--window", window, *control("Terminal"), "click", 1)
        control("Terminal pane 1")
        initial = receipt("initial", default)
        xdo("mousemove", "--window", window, *control("Split terminal right"), "click", 1)
        split_row = "Terminal split profile sh:/bin/sh"
        xdo("mousemove", "--window", window, *control(split_row), "click", 1)
        control("Terminal pane 2")
        split = receipt("split", Path("/bin/sh"))
        command("exit 29")
        observed("TERMINAL_STATUS PROFILE", "PI_TERMINAL_STATE ", lambda line: line.startswith("PI_TERMINAL_STATE ") and
                 "Process exited (29)" in line, "The selected shell did not exit with code 29")
        logins = home / "sh-logins"
        before_restart = logins.read_text()
        xdo("key", "--clearmodifiers", "Return")
        until(lambda: logins.read_text() != before_restart, "No new login after restart")
        observed("TERMINAL_STATUS PROFILE", "PI_TERMINAL_STATE ", lambda line:
                 json.loads(line.split(" ", 1)[1])["panes"][1]["exit"] is None,
                 "Restart did not replace the exited pane")
        restarted = receipt("restart", Path("/bin/sh"))
        assert len({initial["pid"], split["pid"], restarted["pid"]}) == 3
        xdo("mousemove", "--window", window, *control("Terminal pane 1"), "click", 1)
        assert receipt("sibling", default)["pid"] == initial["pid"]
        assert not (home / "untrusted-started").exists()
        return {"initial": initial, "split": split, "restart": restarted, "sibling_survived": True}
    finally:
        if app.poll() is None:
            os.killpg(app.pid, signal.SIGTERM)
            app.wait(timeout=15)


def run(binary, worker, home):
    agent, project, profile = seed(home, 1)
    (agent / "bin").mkdir()
    session = history(project, agent)
    (home / ".bash_profile").write_text('echo "$$" >> "$HOME/bash-logins"\n')
    (home / ".profile").write_text('echo "$$" >> "$HOME/sh-logins"\n')
    untrusted = home / "ignored-shell"
    untrusted.write_text('#!/bin/sh\ntouch "$HOME/untrusted-started"\n')
    untrusted.chmod(0o700)
    (project / ".pi").mkdir(exist_ok=True)
    (project / ".pi/settings.json").write_text(json.dumps({"shellPath": str(untrusted)}))
    stock = scenario(binary, worker, home, agent, project, profile, session, Path("/bin/bash"), "stock")
    custom = home / "global profile with spaces/bash"
    custom.parent.mkdir()
    custom.symlink_to("/bin/bash")
    settings = agent / "settings.json"
    settings.write_text(json.dumps(dict(json.loads(settings.read_text()), shellPath=str(custom))))
    configured = scenario(binary, worker, home, agent, project, profile, session, custom, "configured")
    return {"gui_sha256": digest(binary), "worker_sha256": digest(worker), "host_SHELL": "/bin/sh",
            "stock": stock, "global_shellPath": configured, "workspace_settings_ignored": True}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--worker", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--private-home", type=Path, help=argparse.SUPPRESS)
    opts = parser.parse_args()
    if opts.private_home is None:
        with tempfile.TemporaryDirectory(prefix="pi-shell-x11-") as tmp:
            auth = Path(tmp) / "Xauthority"
            auth.touch(mode=0o600)
            child_env = {k: v for k, v in os.environ.items() if k not in
                         ("DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "DBUS_SESSION_BUS_ADDRESS")}
            command = ["xvfb-run", "-a", "-f", str(auth), "-s", "-screen 0 1440x1000x24 -nolisten tcp",
                       "dbus-run-session", "--", sys.executable, str(Path(__file__).resolve()),
                       *sys.argv[1:], "--private-home", tmp]
            sys.exit(subprocess.run(command, env=child_env).returncode)
    assert Path(os.environ["XAUTHORITY"]) == opts.private_home / "Xauthority"
    result = run(opts.binary.resolve(), opts.worker.resolve(), opts.private_home.resolve())
    opts.output.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result, indent=2))
