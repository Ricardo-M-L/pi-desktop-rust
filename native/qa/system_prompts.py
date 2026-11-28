"""Verify live default, context sources and trusted project overrides with isolated real workers."""
import argparse
import json
import tempfile
from pathlib import Path

from adapter_slash import submit
from capture import history
from models_resources import edit_field, target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import Rpc, seed
from theme_studio import opened


def worker_context(worker, agent, project):
    rpc = Rpc(worker, agent, project)
    try:
        return rpc.call("desktop_context")
    finally:
        rpc.close()


def no_open_session(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-prompt-preview-only-") as tmp:
        home = Path(tmp).resolve()
        agent, _, profile = seed(home, 1)
        config_path = profile / "pi-desktop.json"
        config = json.loads(config_path.read_text())
        config.pop("currentProject")
        config["recentProjects"] = []
        config_path.write_text(json.dumps(config))
        marker = "Fixture prompt from an ephemeral worker."
        (agent / "APPEND_SYSTEM.md").write_text(marker)
        dest = agent / "SYSTEM.md"
        with opened(binary, home, None, agent, profile, None, env_overrides={"PI_DESKTOP_RUNTIME": str(worker)}) as (proc, log):
            target(proc, log, "Settings", click=True)
            target(proc, log, "Settings Prompts", click=True)
            target(proc, log, "Built-in system prompt preview", click=True)
            target(proc, log, "Read-only system prompt text")
            target(proc, log, "Global system prompt", click=True)
            target(proc, log, "Edit resource mode", click=True)
            target(proc, log, "Resource editor text", click=True)
            send(proc, "END")
            send(proc, "TYPE fixture-edit")
            target(proc, log, "Save resource file", click=True)
            wait_for(dest.exists, proc, "Expected the global prompt", log)
            assert marker in dest.read_text() and "fixture-edit" in dest.read_text()
        assert not list((agent / "sessions").rglob("*.jsonl"))


def run(binary, worker):
    no_open_session(binary, worker)
    with tempfile.TemporaryDirectory(prefix="pi-system-prompts-") as temp:
        home = Path(temp).resolve()
        agent, project, profile = seed(home, 1)
        ctxfile = project / "AGENTS.md"
        ctxfile.write_text("Fixture project context marker.\n")
        appended = agent / "APPEND_SYSTEM.md"
        appended.write_text("Fixture system append marker.\n")
        package = agent / "npm/node_modules/@fixture/docs/prompts/guide/notes.md"
        package.parent.mkdir(parents=True)
        package.write_text("Bundled template guidance.")
        settings = agent / "settings.json"
        config = json.loads(settings.read_text())
        config["packages"] = [{"source": str(agent / "npm/node_modules/@fixture/docs"), "name": "@fixture/docs"}]
        settings.write_text(json.dumps(config))
        (agent / "npm/node_modules/@fixture/docs/package.json").write_text(json.dumps({
            "name":"@fixture/docs","version":"1.0.0","pi":{"prompts":[]}
        }))
        session = history(project, agent)
        global_path = agent / "SYSTEM.md"
        ctx = worker_context(worker, agent, project)
        assert ctx["systemSource"] is None and str(appended) in ctx["appendSources"]
        assert str(ctxfile) in ctx["agentFiles"] and "Fixture system append marker." in ctx["systemPrompt"]
        runtime = {"PI_DESKTOP_RUNTIME": str(worker)}

        with opened(binary, home, project, agent, profile, session, env_overrides=runtime) as (proc, log):
            click = lambda key: target(proc, log, key, click=True)
            submit(proc, log, "/prompts")
            click("Built-in system prompt preview")
            target(proc, log, "Read-only system prompt text")
            assert not global_path.exists()
            click("Global system prompt")
            click("Edit resource mode")
            click("Resource editor text")
            send(proc, "END")
            send(proc, "TYPE  [user customization]")
            click("Save resource file")
            wait_for(lambda: global_path.exists() and "[user customization]" in global_path.read_text(),
                     proc, "New system prompt did not reach the agent directory", log)
            assert "Fixture system append marker." in global_path.read_text()
            click("Edit prompt source " + str(package))
            edit_field(proc, log, "Resource editor text", "Updated bundled prompt.")
            click("Save resource file")
            wait_for(lambda: package.read_text() == "Updated bundled prompt.",
                     proc, "Package document edit did not reach disk", log)
            click("Edit prompt source " + str(appended))
            edit_field(proc, log, "Resource editor text", "Edited append marker.")
            click("Save resource file")
            wait_for(lambda: appended.read_text() == "Edited append marker.",
                     proc, "Append prompt save did not reach disk", log)

        project_file = project / ".pi/SYSTEM.md"
        project_file.parent.mkdir(exist_ok=True)
        project_file.write_text("Project override marker.")
        trust = agent / "trust.json"
        trust.write_text(json.dumps({str(project): False}))
        denied = worker_context(worker, agent, project)
        assert denied["projectTrusted"] is False and denied["systemSource"] == str(global_path), denied["systemSource"]
        assert "Project override marker." not in denied["systemPrompt"]
        trust.write_text(json.dumps({str(project): True}))
        allowed = worker_context(worker, agent, project)
        assert allowed["projectTrusted"] is True and allowed["systemSource"] == str(project_file), allowed["systemSource"]
        assert "Project override marker." in allowed["systemPrompt"] and "Edited append marker." in allowed["systemPrompt"]
        with opened(binary, home, project, agent, profile, session, env_overrides=runtime) as (proc, log):
            target(proc, log, "Settings", click=True)
            target(proc, log, "Settings Prompts", click=True)
            target(proc, log, "Project system prompt", click=True)
            edit_field(proc, log, "Resource editor text", "Updated project override.")
            target(proc, log, "Save resource file", click=True)
            wait_for(lambda: project_file.read_text() == "Updated project override.",
                     proc, "Project override edit did not reach disk", log)
        final = worker_context(worker, agent, project)
        assert "Updated project override." in final["systemPrompt"]
        return {"no_session_preview_and_edit": True, "preview_created_no_session_file": True,
                "read_only_default": True, "seeded_from_live_worker": True,
                "global_created_on_save": True, "append_edited": True, "package_prompt_edited": True,
                "project_trust_precedence": True, "reopened_edit_effective": True}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve())))
