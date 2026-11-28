"""Exercise real skill catalog filters and copies using separate, disposable writable scopes."""
import argparse
import json
import os
import tempfile
from pathlib import Path
from unittest.mock import patch

from capture import history
from models_resources import edit_field, target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import Rpc, seed
from theme_studio import opened


def skill(name, text):
    return f"---\nname: {name}\ndescription: {text}\n---\n{text}\n"


def setup(home):
    agent, project, profile = seed(home, 1)
    source = agent / "skills/book-kit/SKILL.md"
    source.parent.mkdir(parents=True)
    source.write_text(skill("book-kit", "Global skill fixture"))
    companion = source.parent / "examples/guide.txt"
    companion.parent.mkdir()
    companion.write_text("Included with the bundle.\n")
    project_file = project / ".pi/skills/work-note.md"
    project_file.parent.mkdir(parents=True)
    project_file.write_text(skill("work-note", "Project standalone skill"))
    package = home / "fixture-package"
    package.mkdir()
    (package / "package.json").write_text(json.dumps({"name": "local-fixture-skills", "version": "1.0.0",
                                                       "pi": {"skills": ["assets"]}}))
    assets = package / "assets"
    assets.mkdir()
    (assets / "read-only.md").write_text(skill("read-only", "Provided by a package"))
    settings = agent / "settings.json"
    settings.write_text(json.dumps({**json.loads(settings.read_text()), "packages": [str(package)]}))
    return agent, project, profile, source, project_file


def catalog(worker, agent, project):
    rpc = Rpc(worker, agent, project)
    try:
        return rpc.call("desktop_resources")["skills"]
    finally:
        rpc.close()


def skills_state(proc, log, **expected):
    start = log.stat().st_size
    def observed():
        send(proc, "SKILLS_STATUS")
        with log.open("rb") as output:
            output.seek(start)
            for line in output:
                if line.startswith(b"PI_SKILLS_STATUS "):
                    row = json.loads(line[len(b"PI_SKILLS_STATUS "):])
                    if all(row.get(k) == v for k, v in expected.items()):
                        return row
        return False
    return wait_for(observed, proc, "Missing skill view " + repr(expected), log, 10)


def run(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-skill-copy-") as temp:
        home = Path(temp).resolve()
        agent, project, profile, source, project_file = setup(home)
        session = history(project, agent)
        trust = agent / "trust.json"
        dest_dir = project / ".pi/skills/book-kit"
        global_copy = agent / "skills" / project_file.name
        def scenario(trusted):
            trust.write_text(json.dumps({str(project): trusted}))
            return opened(binary, home, project, agent, profile, session,
                          env_overrides={"PI_DESKTOP_RUNTIME":str(worker)})
        with scenario(False) as (proc, log):
            target(proc, log, "Settings", click=True)
            target(proc, log, "Settings Skills", click=True)
            target(proc, log, "Skill details book-kit (book-kit)", click=True)
            target(proc, log, "Copy skill book-kit to project", click=True)
            target(proc, log, "Settings feedback Trust this project before copying a skill into it")
            assert not dest_dir.exists()
        with scenario(True) as (proc, log):
            click = lambda label: target(proc, log, label, click=True)
            click("Settings")
            click("Settings Skills")
            def filtered(query, category, expected):
                click("Skill filter " + category)
                edit_field(proc, log, "Search skills", query)
                skills_state(proc, log, query=query, filter=category,
                             visible=0 if expected == "No matching Skills" else 1)
                target(proc, log, expected)
            filtered("work-note", "Global", "No matching Skills")
            filtered("work-note", "This project", "Skill details work-note (work-note)")
            filtered("read-only", "Read-only", "Skill details read-only (read-only)")
            filtered("book-kit", "Read-only", "No matching Skills")
            filtered("book-kit", "Enabled", "Skill details book-kit (book-kit)")
            click("Skill enabled book-kit")
            filtered("book-kit", "Disabled", "Skill details book-kit (book-kit)")
            click("Discard skill presentation")
            skills_state(proc, log, query="book-kit", filter="Disabled", visible=0)
            target(proc, log, "No matching Skills")
            filtered("book-kit", "All", "Skill details book-kit (book-kit)")
            click("Skill details book-kit (book-kit)")
            click("Copy skill book-kit to project")
            wait_for(lambda:(dest_dir / "examples/guide.txt").is_file(), proc, "Bundle copy missing", log)
            assert (dest_dir / "SKILL.md").read_bytes() == source.read_bytes()
            assert (dest_dir / "examples/guide.txt").read_bytes() == (source.parent / "examples/guide.txt").read_bytes()
            # Search by source path to select the original after a same-name copy appears.
            filtered(str(source), "Global", "Skill details book-kit (book-kit)")
            click("Copy skill book-kit to project")
            target(proc, log, "Settings feedback Skill already exists at " + str(dest_dir))
            filtered("work-note", "This project", "Skill details work-note (work-note)")
            click("Skill details work-note (work-note)")
            click("Copy skill work-note to user")
            wait_for(global_copy.is_file, proc, "Standalone global copy missing", log)
            assert global_copy.read_bytes() == project_file.read_bytes()
            assert not (agent / "skills/work-note").exists()
            filtered("read-only", "All", "Skill details read-only (read-only)")
            click("Skill enabled read-only")
            click("Save skill presentation")
            read_only = home / "fixture-package/assets/read-only.md"
            wait_for(lambda: json.loads((agent / "settings.json").read_text())
                     .get("desktopSkillOverrides", {}).get("path:" + str(read_only)) is False,
                     proc, "Disabled package skill did not persist", log)
            click("Search skills")
            send(proc, "SELECT_ALL")
            send(proc, "BACKSPACE")
            skills_state(proc, log, query="", total=5, enabled=4, last=str(read_only))

        with patch.dict(os.environ, {"HOME":str(home),"USERPROFILE":str(home)}):
            data = catalog(worker, agent, project)
            entries = [entry for group in ("skills","disabled","shadowed") for entry in data[group]]
            assert {str(source), str(dest_dir / "SKILL.md"), str(project_file), str(global_copy)} <= {
                row["filePath"] for row in entries}
            assert {row["name"] for row in data["shadowed"]} >= {"book-kit","work-note"}
        return {"six_scope_and_state_filters": True, "draft_and_discard_change_filter_immediately": True,
                "untrusted_project_rejected": True, "complete_bundle_copied": True,
                "existing_destination_preserved": True, "standalone_file_copied": True,
                "enabled_shadowed_skills_sort_before_disabled_skills": True,
                "restarted_worker_discovers_both_copies_and_name_collisions": True}


if __name__ == "__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args=parser.parse_args()
    print(json.dumps(run(args.binary.resolve(),args.worker.resolve())))
