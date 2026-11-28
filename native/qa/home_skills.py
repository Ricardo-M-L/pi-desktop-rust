"""Open and edit a global skill from the desktop home screen without creating a session."""
import argparse
import json
import tempfile
from pathlib import Path

from models_resources import edit_field, target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import seed
from skill_transfer import skills_state
from theme_studio import opened


def run(binary, worker, check_toggle=False, check_description=False):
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
        key = "host|" + file.as_posix() + "|auto"
        def presentation():
            return json.loads(settings.read_text()).get("skillPresentation", {}).get(key, {})

        def overrides():
            return json.loads((agent / "settings.json").read_text()).get("desktopSkillOverrides", {})

        for editing in (True, False):
            with opened(binary, home, None, agent, profile, None,
                        env_overrides={"PI_DESKTOP_RUNTIME": str(worker)}) as (proc, log):
                target(proc, log, "Settings", click=True)
                target(proc, log, "Settings Skills", click=True)
                if check_toggle:
                    target(proc, log, "Skill enabled desk-fixture", click=True)
                    expected = {"path:" + file.as_posix(): False} if editing else {}
                    assert overrides() != expected
                    target(proc, log, "Save skill presentation", click=True)
                    wait_for(lambda: overrides() == expected, proc, "Skill was not toggled", log)
                if editing:
                    target(proc, log, "Skill details desk-fixture (desk-fixture)", click=True)
                    if check_description:
                        edit_field(proc, log, "Skill description desk-fixture", 'Window "description"')
                        target(proc, log, "Save skill description desk-fixture", click=True)
                        expected = (body + "First draft.\n").replace("description: Fixture skill",
                                    "description: " + json.dumps('Window "description"'))
                        wait_for(lambda: file.read_text() == expected, proc,
                                 "Description edit changed the body or failed to save", log)
                    edit_field(proc, log, "Skill display name desk-fixture", "Field guide")
                    target(proc, log, "Skill icon desk-fixture book-open", click=True)
                    assert not presentation()
                    target(proc, log, "Save skill presentation", click=True)
                    wait_for(lambda: presentation() == {"alias": "Field guide", "icon": "book-open"},
                             proc, "Skill presentation was not saved under the Electron key", log)
                    edit_field(proc, log, "Skill display name desk-fixture", "Unsaved title")
                    for query in ["Field guide", "Unsaved title"]:
                        edit_field(proc, log, "Search skills", query)
                        skills_state(proc, log, query=query, visible=1)
                    target(proc, log, "Search skills", click=True)
                    send(proc, "SELECT_ALL")
                    send(proc, "BACKSPACE")
                    skills_state(proc, log, query="", visible=1)
                    target(proc, log, "Discard skill presentation", click=True)
                    target(proc, log, "Skill details desk-fixture (Field guide)", click=True)
                else:
                    edit_field(proc, log, "Search skills", "Field guide")
                    target(proc, log, "Skill details desk-fixture (Field guide)")
                    target(proc, log, "Insert skill /skill:desk-fixture")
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
                "history_after_restart": True, "presentation_saved_and_reopened": True,
                "discard_preserved_saved_alias": True, "draft_and_saved_alias_both_searchable": True, "alias_search_found_original_command": True,
                "enable_disable_across_restart": check_toggle, "frontmatter_description_only": check_description,
                "session_files_created": 0}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--toggle", action="store_true")
    parser.add_argument("--description", action="store_true")
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve(), args.toggle, args.description)))
