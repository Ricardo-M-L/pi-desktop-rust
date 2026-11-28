"""Check the Runtime page in real macOS project windows with isolated settings and PATH."""

import argparse
import errno
import json
import os
import tempfile
import time
from contextlib import contextmanager
from pathlib import Path

from capture import history
from models_resources import target
from pi_project_settings import visible
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


@contextmanager
def fixture_home():
    directory = tempfile.TemporaryDirectory(prefix="pi-env-window-")
    try:
        yield Path(directory.name).resolve()
    finally:
        # Finder can finish writing .DS_Store just as a revealed directory is removed.
        for attempt in range(10):
            try:
                directory.cleanup()
                break
            except OSError as error:
                if error.errno != errno.ENOTEMPTY or attempt == 9:
                    raise
                time.sleep(0.15)


def check(binary, worker):
    with fixture_home() as home:
        agent, project, profile = seed(home, 1)
        tools = home / "terminal commands"
        tools.mkdir()
        marker = home / "candidate-ran"
        fake = tools / "pi"
        fake.write_text(f"#!/bin/sh\n/usr/bin/touch '{marker}'\n")
        fake.chmod(0o644)
        env = {"PI_DESKTOP_RUNTIME": str(worker),
               "PATH": os.pathsep.join([str(tools), "/usr/bin", "/bin"])}
        auth = agent / "auth.json"
        session = history(project, agent)
        settings = agent / "settings.json"
        project_dir = project / ".pi"
        project_dir.mkdir(exist_ok=True)
        custom = project / "sessions with spaces"
        custom.mkdir()
        (project_dir / "settings.json").write_text(json.dumps({"sessionDir": str(custom)}))

        def open_page(proc, log):
            # Opening Tools attaches the worker to this existing session.
            for key in ("Settings", "Settings Tools", "Settings Runtime"):
                target(proc, log, key, click=True)
            visible(proc, log, {"live": True})
            target(proc, log, f"Pi environment agent {agent}")

        # A real session's settings manager must ignore the untrusted project file.
        trust = agent / "trust.json"
        trust.write_text(json.dumps({str(project): False}))
        with opened(binary, home, project, agent, profile, session, env_overrides=env) as (proc, log):
            open_page(proc, log)
            target(proc, log, "Pi environment binary pi not found")
            target(proc, log, "Pi environment auth Not configured")
            target(proc, log, "Pi environment sessions (default)")
            no_auth = not auth.exists() or json.loads(auth.read_text()) == {}
            assert no_auth and not marker.exists()

        fake.chmod(0o755)
        trust.write_text(json.dumps({str(project): True}))
        global_dir = home / "unused-global-sessions"
        settings.write_text(json.dumps({**json.loads(settings.read_text()), "sessionDir": str(global_dir)}))
        secret = "synthetic-not-a-real-credential"
        auth.write_text(json.dumps({
            "fixture-oauth": {"type": "oauth", "access": secret, "refresh": "synthetic-refresh",
                              "expires": 4_000_000_000_000},
            "legacy-plan": {"type": "subscription", "subscription": True},
            "unknown-type": {"type": "unknown"},
        }))
        before = auth.read_bytes()
        env["GROQ_API_KEY"] = "synthetic-environment-value"
        with opened(binary, home, project, agent, profile, session, env_overrides=env) as (proc, log):
            open_page(proc, log)
            for kind, value in [("binary", fake), ("provider", "fixture-oauth"),
                                ("provider", "legacy-plan"), ("provider", "groq"), ("sessions", custom)]:
                target(proc, log, f"Pi environment {kind} {value}")
            # Production clipboard output is tested in egui's memory-only platform harness.
            target(proc, log, "Copy terminal Pi path")
            for key, item in [("terminal Pi", fake), ("Pi config", agent), ("Pi sessions", custom)]:
                target(proc, log, "Reveal " + key, click=True)
                wait_for(lambda: "PI_ENVIRONMENT_REVEAL " + str(item) in log.read_text(),
                         proc, "Missing operating-system reveal dispatch", log)
            output = log.read_text()
            assert secret not in output and env["GROQ_API_KEY"] not in output
            assert auth.read_bytes() == before and not marker.exists()
        return {"missing_executable": True, "untrusted_project_uses_default_sessions": True,
                "no_credentials_shown_unconfigured": True, "trusted_project_session_directory": True,
                "recognized_stored_and_environment_providers": ["fixture-oauth", "legacy-plan", "groq"],
                "candidate_was_never_run": True, "credential_file_unchanged": True,
                "os_reveal_dispatched": ["terminal binary", "agent directory", "session directory"],
                "clipboard_boundary": "Copy control was visible in the macOS window. Exact CopyText "
                                      "output was checked in an egui harness independent of the system clipboard."}


if __name__ == "__main__":
    args = argparse.ArgumentParser(description=__doc__)
    args.add_argument("binary", type=Path)
    args.add_argument("worker", type=Path)
    options = args.parse_args()
    print(json.dumps(check(options.binary.resolve(), options.worker.resolve()), indent=2))
