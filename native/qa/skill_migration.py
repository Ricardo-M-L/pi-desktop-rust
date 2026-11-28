"""Open a real desktop on an old Electron profile and verify the migrated worker catalog."""
import argparse
import json
import os
import tempfile
from pathlib import Path
from unittest.mock import patch

from models_resources import target
from rpc_turn import seed
from skill_transfer import catalog, skill, skills_state
from theme_studio import opened


def update(file, **fields):
    data = json.loads(file.read_text())
    data.update(fields)
    file.write_text(json.dumps(data))


def run(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-skill-migration-") as temp:
        home = Path(temp).resolve()
        agent, project, profile = seed(home, 1)
        source = agent / "skills/old-study/SKILL.md"
        source.parent.mkdir(parents=True)
        source.write_text(skill("old-study", "Migrated fixture"))
        config = profile / "pi-desktop.json"
        settings = agent / "settings.json"
        legacy = {"path:" + str(source): False, "name:unknown-project": False, "name:allowed": True}
        update(config, currentProject=None, recentProjects=[], skillOverrides=legacy, keepDesktop=17)
        update(settings, desktopSkillOverrides={"name:other": True}, keepAgent="value")
        dotfile = home / "dotfiles/pi-settings.json"
        dotfile.parent.mkdir()
        settings.rename(dotfile)
        dotfile.chmod(0o640)
        settings.symlink_to("../dotfiles/pi-settings.json")

        def window():
            return opened(binary, home, None, agent, profile, None,
                          env_overrides={"PI_DESKTOP_RUNTIME": str(worker)})

        # Hold the SDK lock through the first open. The UI must retain the old settings
        # and allow retry once the competing writer releases them.
        lock = agent / "settings.json.lock"
        lock.mkdir()
        with window() as (proc, log):
            target(proc, log, "Settings", click=True)
            target(proc, log, "Settings Skills", click=True)
            target(proc, log, "Retry skill migration")
            assert json.loads(config.read_text())["skillOverrides"] == legacy
            assert json.loads(settings.read_text())["desktopSkillOverrides"] == {"name:other": True}
            lock.rmdir()
            target(proc, log, "Retry skill migration", click=True)
            skills_state(proc, log, total=1, enabled=0)
            target(proc, log, "Skill filter Disabled", click=True)
            skills_state(proc, log, filter="Disabled", visible=1)
        assert json.loads(config.read_text())["skillOverrides"] == {}
        assert json.loads(config.read_text())["keepDesktop"] == 17
        assert settings.is_symlink() and settings.resolve() == dotfile
        assert dotfile.stat().st_mode & 0o777 == 0o640
        data = json.loads(dotfile.read_text())
        assert data["keepAgent"] == "value"
        assert data["desktopSkillOverrides"] == {
            "path:" + str(source): False, "name:unknown-project": False, "name:other": True,
        }
        with patch.dict(os.environ, {"HOME": str(home), "USERPROFILE": str(home)}):
            result = catalog(worker, agent, project)
            assert [row["name"] for row in result["disabled"]] == ["old-study"]
            assert not result["skills"]
        # A later CLI edit must survive reopening the desktop.
        data["desktopSkillOverrides"].pop("path:" + str(source))
        settings.write_text(json.dumps(data))
        with window() as (proc, log):
            target(proc, log, "Settings", click=True)
            target(proc, log, "Settings Skills", click=True)
            skills_state(proc, log, total=1, enabled=1)
        assert not list((agent / "sessions").rglob("*.jsonl"))
        return {"locked_settings_retained": True, "retry_after_release": True,
                "unrelated_and_absent_skill_keys_preserved": True,
                "worker_disabled_migrated_skill": True, "later_cli_enable_survives_reopen": True,
                "no_session_created_by_migration": True, "relative_dotfile_symlink_and_mode_preserved": True}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve())))
