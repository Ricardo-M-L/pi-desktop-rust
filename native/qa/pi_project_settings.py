"""Check global and trusted project limits in real Pi Settings windows with a local Rust worker."""
import argparse
import json
import shlex
import tempfile
from pathlib import Path

from capture import history
from models_resources import edit_field, target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


def visible(proc, log, expected):
    offset = log.stat().st_size
    prefix = "PI_SETTINGS_LIMITS "

    def match():
        send(proc, "PI_SETTINGS_LIMITS")
        with log.open("rb") as file:
            file.seek(offset)
            for line in reversed(file.read().decode().splitlines()):
                if line.startswith(prefix):
                    fields = json.loads(line[len(prefix):])
                    if all(fields.get(k) == v for k, v in expected.items()):
                        return fields

    return wait_for(match, proc, f"Settings form did not show {expected}", log)


def run(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-project-limits-") as folder:
        home = Path(folder).resolve()
        agent, project, profile = seed(home, 1)
        config = profile / "pi-desktop.json"
        config.write_text(json.dumps({**json.loads(config.read_text()), "currentProject": None, "recentProjects": []}))
        settings = agent / "settings.json"
        settings.write_text(json.dumps({**json.loads(settings.read_text()),
            "retry": {"maxRetries": 3, "maxAgentDelayMs": 55000, "baseDelayMs": 2000},
            "compaction": {"reserveTokens": 8192}}))
        project_settings = project / ".pi/settings.json"
        project_settings.parent.mkdir()
        project_values = {"retry": {"maxRetries": 12, "maxAgentDelayMs": 59},
                          "compaction": {"enabled": False, "reserveTokens": 4096}}
        project_settings.write_text(json.dumps(project_values))
        # Record only genuine session starts, including any short-lived workers that exit between frames.
        starts = home / "rpc-starts"
        launcher = home / "pi-runtime"
        launcher.write_text("#!/bin/sh\ncase \" $* \" in *' --mode rpc '*) echo rpc >> " +
                            shlex.quote(str(starts)) + ";; esac\nexec " + shlex.quote(str(worker)) + ' "$@"\n')
        launcher.chmod(0o755)
        env = {"PI_DESKTOP_RUNTIME": str(launcher)}
        global_fields = {"retry.maxRetries": 3, "retry.maxAgentDelayMs": 55000, "retry.baseDelayMs": 2000,
                         "compaction.enabled": True, "compaction.reserveTokens": 8192}
        with opened(binary, home, None, agent, profile, None, env_overrides=env) as (proc, log):
            target(proc, log, "Settings", click=True)
            target(proc, log, "Settings Runtime", click=True)
            visible(proc, log, {**global_fields, "live": False})
            assert not starts.exists() and not list((agent / "sessions").rglob("*.jsonl"))
        session = history(project, agent)
        for trusted in (False, True):
            (agent / "trust.json").write_text(json.dumps({str(project): trusted}))
            with opened(binary, home, project, agent, profile, session, env_overrides=env) as (proc, log):
                target(proc, log, "Settings", click=True)
                target(proc, log, "Settings Tools", click=True)
                target(proc, log, "Settings Runtime", click=True)
                expected = {**global_fields, "live": True}
                if trusted:
                    expected.update({"retry.maxRetries": 12, "compaction.enabled": False,
                                     "compaction.reserveTokens": 4096})
                visible(proc, log, expected)
                if trusted:
                    for field, value in [("maxRetries", 7), ("baseDelayMs", 135)]:
                        edit_field(proc, log, "Pi retry." + field, str(value))
                        send(proc, "ENTER")
                    target(proc, log, "Save Pi default tools", click=True)
                    wait_for(lambda: json.loads(settings.read_text())["retry"].get("maxRetries") == 7,
                             proc, "Global settings were not saved", log)
                    visible(proc, log, {**expected, "retry.baseDelayMs": 135})
                    assert json.loads(project_settings.read_text()) == project_values
                    # Editing settings in a CLI should be reflected on the next visit, even for the same session.
                    project_values["retry"]["maxRetries"] = 21
                    project_settings.write_text(json.dumps(project_values))
                    target(proc, log, "Settings Tools", click=True)
                    target(proc, log, "Settings Runtime", click=True)
                    visible(proc, log, {**expected, "retry.maxRetries": 21, "retry.baseDelayMs": 135})
        return {"no_session_started_at_home": True, "untrusted_project_uses_global_values": True,
                "trusted_project_values_shown": True, "provider_wait_ceiling_stays_global": True,
                "global_save_respects_project_override_after_reload": True, "external_edit_visible_on_reentry": True}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve())))
