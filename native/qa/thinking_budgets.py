"""Check the four Pi thinking-budget controls and the request actually received by a local provider."""
import argparse
import json
import tempfile
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path

from models_resources import edit_field, target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import MARKER, Rpc, ScriptedModel, fixture_env, seed
from theme_studio import opened


def read(path):
    return json.loads(path.read_text())


def request_budget(worker, home, agent, project, server, level):
    rpc = Rpc(worker, agent, project, env={**fixture_env(agent), "HOME": str(home)})
    before = len(server.requests)
    try:
        rpc.call("set_thinking_level", level=level)
        rpc.write(type="prompt", id="budget", message="Read evidence.txt.")
        rpc.until(lambda e: e.get("type") == "message_end" and e["message"]["role"] == "assistant"
                  and MARKER in str(e["message"]["content"]), seconds=15)
        sent = server.requests[before:]
        assert len(sent) == 2
        actual = [req["thinking_token_budget"] for req in sent]
        assert actual[0] == actual[1]
        return actual[0]
    finally:
        rpc.close()


def form(proc, log):
    for name in ["Settings", "Settings Runtime"]:
        target(proc, log, name, click=True)


def edit(proc, log, level, text):
    name = "Pi thinkingBudgets." + level
    if text:
        edit_field(proc, log, name, text)
    else:
        target(proc, log, name, click=True)
        send(proc, "SELECT_ALL")
        send(proc, "BACKSPACE")
    send(proc, "ENTER")


def run(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-thinking-budgets-") as folder, \
         ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel) as server:
        home = Path(folder).resolve()
        server.requests = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        agent, project, profile = seed(home, server.server_port)
        path = agent / "settings.json"
        model_file = agent / "models.json"
        models = read(model_file)
        provider = models["providers"]["mock"]
        provider["compat"].update({"thinkingFormat": "zai", "supportsThinkingTokenBudget": True})
        provider["models"][0].update({"reasoning": True, "maxTokens": 16384})
        model_file.write_text(json.dumps(models))
        initial = {**read(path), "thinkingBudgets": {"low": 125, "medium": 1100}, "extra": "keep"}
        path.write_text(json.dumps(initial))
        config = profile / "pi-desktop.json"
        config.write_text(json.dumps({**read(config), "currentProject": None, "recentProjects": []}))
        env = {"PI_DESKTOP_RUNTIME": str(worker)}
        with opened(binary, home, None, agent, profile, None, env_overrides=env) as (proc, log):
            form(proc, log)
            edit(proc, log, "high", "1567")
            target(proc, log, "Discard Pi default tools", click=True)
            assert read(path) == initial
            edit(proc, log, "minimal", "0")
            edit(proc, log, "low", "")
            edit(proc, log, "medium", "-1")
            edit(proc, log, "high", "2e3")
            assert read(path) == initial
            path.write_text(json.dumps({**initial, "thinkingBudgets": {"low": 125, "medium": 1919}}))
            target(proc, log, "Save Pi default tools", click=True)
            expected = {"minimal": 0, "medium": 1919, "high": 2000}
            wait_for(lambda: read(path).get("thinkingBudgets") == expected, proc, "Missing budget edits", log)
        try:
            budgets = {level: request_budget(worker, home, agent, project, server, level)
                       for level in ["medium", "high"]}
            assert budgets == {"medium": 1919, "high": 2000}, budgets
            with opened(binary, home, None, agent, profile, None, env_overrides=env) as (proc, log):
                form(proc, log)
                for level in ["minimal", "medium", "high"]:
                    edit(proc, log, level, "")
                target(proc, log, "Save Pi default tools", click=True)
                wait_for(lambda: "thinkingBudgets" not in read(path), proc, "Empty budget key persisted", log)
            restored = request_budget(worker, home, agent, project, server, "medium")
            assert restored != budgets["medium"] and restored > 0, restored
            assert read(path)["extra"] == "keep"
            return {"discard_kept_disk": True, "zero_preserved": True, "invalid_count_reverted": True,
                    "concurrent_other_level_retained": True, "four_rendered_levels": True,
                    "actual_model_request_budgets": budgets, "medium_after_clearing_all_overrides": restored}
        finally:
            server.shutdown()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve())))
