"""Verify that real skill selection affects the RPC command list and model system prompt."""
import argparse
import json
import os
import tempfile
from pathlib import Path
from unittest.mock import patch

from rpc_turn import Rpc, seed


def run(worker):
    with tempfile.TemporaryDirectory(prefix="pi-skill-overrides-") as tmp:
        home = Path(tmp).resolve()
        agent, project, _ = seed(home, 1)
        name = "catalog-collision"
        marker = "SKU-ACTIVE-SKILL-761"
        for directory in ("first", "second"):
            skill = agent / "skills" / directory / "SKILL.md"
            skill.parent.mkdir(parents=True)
            skill.write_text(f"---\nname: {name}\ndescription: {marker} {directory}\n---\nTest only.\n")
        settings = agent / "settings.json"
        original = json.loads(settings.read_text())
        original["keepOtherSetting"] = {"enabled": True}
        settings.write_text(json.dumps(original))

        def check_runtime(rpc, enabled):
            has_skill = any(c["name"] == "skill:" + name for c in rpc.call("get_commands")["commands"])
            assert has_skill == enabled, (has_skill, enabled)
            assert (marker in rpc.call("desktop_context")["systemPrompt"]) == enabled
            catalog = rpc.call("desktop_resources")["skills"]
            assert catalog["complete"] is True
            assert len(catalog["shadowed"]) == 1
            assert len(catalog["skills"]) == int(enabled)
            assert len(catalog["disabled"]) == int(not enabled)
            return catalog

        def reject(rpc, changes):
            try:
                rpc.call("desktop_set_skills", changes=changes)
            except RuntimeError as error:
                assert "shadowed" in str(error), error
                return
            raise AssertionError("A non-catalog or shadowed skill was accepted")

        with patch.dict(os.environ, {"HOME": str(home), "USERPROFILE": str(home)}):
            rpc = Rpc(worker, agent, project)
            try:
                catalog = check_runtime(rpc, True)
                winner = Path(catalog["skills"][0]["filePath"]).as_posix()
                loser = Path(catalog["shadowed"][0]["filePath"]).as_posix()
                reject(rpc, {winner: False, loser: True})
                reject(rpc, {str(home / "absent"): False})
                assert json.loads(settings.read_text()) == original
                rpc.call("desktop_set_skills", changes={winner: False})
                check_runtime(rpc, False)
                saved = json.loads(settings.read_text())
                assert saved["desktopSkillOverrides"] == {"path:" + winner: False}
                assert saved["keepOtherSetting"] == original["keepOtherSetting"]
            finally:
                rpc.close()
            rpc = Rpc(worker, agent, project)
            try:
                check_runtime(rpc, False)
                rpc.call("desktop_set_skills", changes={winner: True})
                check_runtime(rpc, True)
                assert json.loads(settings.read_text())["desktopSkillOverrides"] == {}
            finally:
                rpc.close()
        return {"command_and_system_prompt_filtered": True, "survives_worker_restart": True,
                "same_name_loser_stays_shadowed": True, "unknown_and_mixed_batch_rejected": True,
                "reenabled_on_same_worker": True, "unrelated_settings_preserved": True}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", type=Path)
    print(json.dumps(run(parser.parse_args().worker.resolve())))
