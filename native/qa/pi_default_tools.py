"""Verify the global default-tools draft in a real Pi Settings window and fresh SDK sessions."""
import argparse
import json
import os
import tempfile
from pathlib import Path
from unittest.mock import patch

from models_resources import edit_field, target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import Rpc, seed
from theme_studio import opened


def read(path):
    return json.loads(path.read_text())


def check_worker(worker, agent, project, expected, excluded, *, limits=False):
    rpc = Rpc(worker, agent, project)
    try:
        current = set(rpc.call("desktop_tools")["active"])
        assert expected <= current and current.isdisjoint(excluded), current
        if limits:
            assert rpc.call("get_state")["autoCompactionEnabled"] is False
    finally:
        rpc.close()


def run(binary, worker, *, limits=False):
    with tempfile.TemporaryDirectory(prefix="pi-default-tools-") as temp:
        home = Path(temp).resolve()
        agent, project, profile = seed(home, 1)
        config = profile / "pi-desktop.json"
        config.write_text(json.dumps({**read(config), "currentProject": None, "recentProjects": []}))
        settings = agent / "settings.json"
        data = {**read(settings), "keepSetting": 17, "codemode": {"other": "preserve"}}
        settings.write_text(json.dumps(data))

        def window():
            return opened(binary, home, None, agent, profile, None,
                          env_overrides={"PI_DESKTOP_RUNTIME": str(worker)})

        def on_page(proc, log):
            target(proc, log, "Settings", click=True)
            target(proc, log, "Settings Runtime", click=True)
            target(proc, log, "Pi default tool read")

        with window() as (proc, log):
            on_page(proc, log)
            target(proc, log, "Pi default tool read", click=True)
            target(proc, log, "Discard Pi default tools", click=True)
            assert read(settings) == data
            for tool in ["bash", "grep", "codemode"]:
                target(proc, log, "Pi default tool " + tool, click=True)
            target(proc, log, "Codemode mode only", click=True)
            assert read(settings) == data
            if limits:
                edit_field(proc, log, "Pi retry.maxRetries", "7")
                send(proc, "ENTER")
                edit_field(proc, log, "Pi compaction.reserveTokens", "4096")
                send(proc, "ENTER")
                target(proc, log, "Pi compaction.enabled", click=True)
                assert read(settings) == data
            # A CLI/package edit arrives after the draft was opened.
            settings.write_text(json.dumps({**data, "defaultTools": ["+external_fixture"],
                                            "retry": {"futurePolicy": 3}, "compaction": {"futurePolicy": 5}}))
            target(proc, log, "Save Pi default tools", click=True)
            wanted = ["-bash", "+external_fixture", "+grep", "+codemode"]
            wait_for(lambda: read(settings).get("defaultTools") == wanted, proc,
                     "Global +/- tool deltas were not merged", log)
            assert read(settings)["codemode"] == {"mode": "only", "other": "preserve"}
            if limits:
                assert read(settings)["retry"] == {"maxRetries": 7, "futurePolicy": 3}, read(settings)
                assert read(settings)["compaction"] == {
                    "reserveTokens": 4096, "enabled": False, "futurePolicy": 5,
                }, read(settings)
        with window() as (proc, log):
            on_page(proc, log)
            target(proc, log, "Codemode mode on", click=True)
            target(proc, log, "Save Pi default tools", click=True)
            wait_for(lambda: read(settings)["codemode"]["mode"] == "on", proc,
                     "Saved codemode mode did not survive reopening the app", log)
        with patch.dict(os.environ, {"HOME": str(home), "USERPROFILE": str(home)}):
            check_worker(worker, agent, project, {"read", "grep", "codemode"}, {"bash"}, limits=limits)
            # Pi layers project +/- changes on the global switches.
            (project / ".pi").mkdir(exist_ok=True)
            (project / ".pi/settings.json").write_text(json.dumps({"defaultTools": ["+bash", "-grep"]}))
            # The SDK applies project settings to trusted projects.
            trust = agent / "trust.json"
            trust.write_text(json.dumps({str(project): True}))
            check_worker(worker, agent, project, {"read", "bash", "codemode"}, {"grep"}, limits=limits)
        assert read(settings)["keepSetting"] == 17
        return {"draft_discard_without_writing": True, "concurrent_custom_tool_retained": True,
                "codemode_and_sibling_settings_reopened": True,
                "fresh_worker_applies_defaults": True, "project_deltas_layer_on_global": True, "retry_and_compaction_fields_checked": limits}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--limits", action="store_true")
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve(), limits=args.limits)))
