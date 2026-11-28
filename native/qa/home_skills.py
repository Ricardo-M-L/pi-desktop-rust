"""Open and edit a global skill from the desktop home screen without creating a session."""
import argparse
import json
import tempfile
from pathlib import Path

from models_resources import target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


def run(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-home-skill-") as tmp:
        home = Path(tmp).resolve()
        agent, _, profile = seed(home, 1)
        settings = profile / "pi-desktop.json"
        config = json.loads(settings.read_text())
        config.pop("currentProject")
        config["recentProjects"] = []
        settings.write_text(json.dumps(config))

        file = agent / "skills" / "desk-fixture" / "SKILL.md"
        file.parent.mkdir(parents=True)
        body = "---\nname: desk-fixture\ndescription: Fixture skill\n---\n"
        file.write_text(body + "First draft.\n")
        edited = body + "Edited from the home screen.\n"
        for editing in (True, False):
            with opened(binary, home, None, agent, profile, None,
                        env_overrides={"PI_DESKTOP_RUNTIME": str(worker)}) as (proc, log):
                target(proc, log, "Settings", click=True)
                target(proc, log, "Settings Skills", click=True)
                target(proc, log, "Edit resource /skill:desk-fixture", click=True)
                target(proc, log, "Edit resource mode", click=True)
                if editing:
                    target(proc, log, "Resource editor text", click=True)
                    send(proc, "SELECT_ALL")
                    for line in edited.splitlines():
                        send(proc, "TYPE " + line)
                        send(proc, "ENTER")
                    target(proc, log, "Save resource file", click=True)
                    wait_for(lambda: file.read_text() == edited, proc, "Global skill was not saved", log)
                else:
                    target(proc, log, "Resource revision history")
        assert not list((agent / "sessions").rglob("*.jsonl"))
        return {"global_skill_visible_on_home": True, "edit_persisted": True,
                "history_after_restart": True, "session_files_created": 0}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve())))
