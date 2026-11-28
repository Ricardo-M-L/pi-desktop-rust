"""Drive Pi session, network, shell and project settings through real controls and a local provider."""
import argparse
import base64
import io
import json
import tempfile
import threading
from http.server import ThreadingHTTPServer
from pathlib import Path

from PIL import Image

from capture import history
from models_resources import edit_field, target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import MARKER, Rpc, ScriptedModel, fixture_env, seed
from theme_studio import opened


def read(path):
    return json.loads(path.read_text())


def choose(proc, log, field, value):
    target(proc, log, "Pi " + field, click=True)
    target(proc, log, f"Pi {field} {value}", click=True)


def edit(proc, log, field, value):
    if value:
        edit_field(proc, log, "Pi " + field, value)
    else:
        target(proc, log, "Pi " + field, click=True)
        send(proc, "SELECT_ALL")
        send(proc, "BACKSPACE")
    send(proc, "ENTER")


def page(proc, log, live=False):
    target(proc, log, "Settings", click=True)
    if live:
        target(proc, log, "Settings Tools", click=True)
    target(proc, log, "Settings Runtime", click=True)


def image_turn(rpc, server, attachment):
    start = len(server.requests)
    rpc.write(type="prompt", id="image-preferences", message="Print PI_PREFS_TEST_VALUE with the bash tool.",
              images=[{"type": "image", "mimeType": "image/png", "data": attachment}])
    rpc.until(lambda e: e.get("type") == "message_end" and e["message"].get("role") == "assistant"
              and MARKER in str(e["message"].get("content")), seconds=20)
    batch = server.requests[start:]
    assert len(batch) == 2
    return batch


def run(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-session-preferences-") as temp, \
         ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel) as server:
        server.requests = []
        server.fixture_tool = ("bash", {"command": 'printf "%s" "$PI_PREFS_TEST_VALUE"'})
        threading.Thread(target=server.serve_forever, daemon=True).start()
        home = Path(temp).resolve()
        agent, project, profile = seed(home, server.server_port)
        model_path = agent / "models.json"
        models = read(model_path)
        models["providers"]["mock"]["models"][0]["input"] = ["text", "image"]
        model_path.write_text(json.dumps(models))
        image_bytes = io.BytesIO()
        Image.new("RGB", (3, 2), (70, 110, 190)).save(image_bytes, "PNG")
        attachment = base64.b64encode(image_bytes.getvalue()).decode()
        settings = agent / "settings.json"
        config = profile / "pi-desktop.json"
        config.write_text(json.dumps({**read(config), "currentProject": None, "recentProjects": []}))
        env = {"PI_DESKTOP_RUNTIME": str(worker)}
        choices = {"steeringMode": "all", "followUpMode": "all", "transport": "sse",
                   "cacheWarming": "off", "defaultProjectTrust": "never"}
        timeouts = {"httpConnectTimeoutMs": 48500, "httpIdleTimeoutMs": 14500, "websocketConnectTimeoutMs": 6500}
        prefix = "export PI_PREFS_TEST_VALUE=confirmed_desktop_setting"
        expected = {**choices, **timeouts, "shellPath": "/bin/sh", "shellCommandPrefix": prefix,
                    "npmCommand": ["npm", "--offline"], "hideThinkingBlock": True, "showCacheMissNotices": True,
                    "images": {"future": 17, "autoResize": False, "blockImages": True}, "enableSkillCommands": False}
        def saved():
            current = read(settings)
            return all(current.get(k) == v for k, v in expected.items())
        try:
            with opened(binary, home, None, agent, profile, None, env_overrides=env) as (proc, log):
                page(proc, log)
                initial = read(settings)
                choose(proc, log, "transport", "websocket-cached")
                target(proc, log, "Discard Pi default tools", click=True)
                assert read(settings) == initial
                for key, value in choices.items():
                    choose(proc, log, key, value)
                for key, value in timeouts.items():
                    edit(proc, log, key, str(value))
                for key in ["hideThinkingBlock", "showCacheMissNotices", "images.autoResize", "images.blockImages", "enableSkillCommands"]:
                    target(proc, log, "Pi " + key, click=True)
                for key, value in [("shellPath", "/bin/sh"), ("shellCommandPrefix", prefix), ("npmCommand", "npm  --offline")]:
                    edit(proc, log, key, value)
                assert read(settings) == initial
                settings.write_text(json.dumps({**initial, "images": {"future": 17}}))
                target(proc, log, "Save Pi default tools", click=True)
                wait_for(saved, proc, "Settings controls did not save all sixteen values", log)
            project_path = project / ".pi/settings.json"
            project_path.parent.mkdir(exist_ok=True)
            project_data = {"images": {"autoResize": True}, "followUpMode": "one-at-a-time"}
            project_path.write_text(json.dumps(project_data))
            (agent / "trust.json").write_text(json.dumps({str(project): True}))
            rpc = Rpc(worker, agent, project, env={**fixture_env(agent), "HOME": str(home)})
            try:
                state = rpc.call("get_state")
                assert (state["steeringMode"], state["followUpMode"]) == ("all", "one-at-a-time"), state
                snapshot = rpc.call("desktop_pi_settings")
                assert snapshot["schema"] == "desktop-session-preferences-v2"
                assert snapshot["images"] == {"autoResize": True, "blockImages": True}, snapshot
                assert snapshot["npmCommand"] == ["npm", "--offline"] and snapshot["shellCommandPrefix"] == prefix
                assert snapshot["transport"] == "sse" and snapshot["httpIdleTimeoutMs"] == 14500
                assert snapshot["websocketConnectTimeoutMs"] == 6500
                blocked = image_turn(rpc, server, attachment)
                message = next(m for m in blocked[0]["messages"] if m["role"] == "user")
                assert "Image reading is disabled." in str(message) and attachment not in str(message), message
                assert any(m.get("role") == "tool" and "confirmed_desktop_setting" in str(m.get("content"))
                           for m in server.requests[-1]["messages"]), server.requests[-1]["messages"][-1]
            finally:
                rpc.close()
            session = history(project, agent)
            with opened(binary, home, project, agent, profile, session, env_overrides=env) as (proc, log):
                page(proc, log, live=True)
                target(proc, log, "Pi images.autoResize", click=True)
                for key in ["npmCommand", "shellCommandPrefix"]:
                    edit(proc, log, key, "")
                target(proc, log, "Save Pi default tools", click=True)
                wait_for(lambda: "npmCommand" not in read(settings) and "shellCommandPrefix" not in read(settings),
                         proc, "Clearing command controls failed", log)
                assert read(settings)["images"] == expected["images"]
                assert read(project_path) == project_data
                target(proc, log, "Pi images.blockImages", click=True)
                target(proc, log, "Save Pi default tools", click=True)
                wait_for(lambda: read(settings)["images"]["blockImages"] is False, proc, "Image block stayed active", log)
            rpc = Rpc(worker, agent, project, env={**fixture_env(agent), "HOME": str(home)})
            try:
                allowed = image_turn(rpc, server, attachment)
                message = next(m for m in allowed[0]["messages"] if m["role"] == "user")
                assert any(item.get("type") == "image_url" and item["image_url"]["url"] == "data:image/png;base64," + attachment
                           for item in message["content"]), message
            finally:
                rpc.close()
            return {"home_form_saved_choices_numbers_flags_and_shell": True, "discard_kept_disk": True,
                    "concurrent_nested_setting_retained": True, "project_follow_up_mode_used_by_fresh_session": True,
                    "actual_bash_tool_received_saved_shell_prefix": True, "trusted_project_values_rendered": True,
                    "clearing_resets_global_commands": True, "image_block_replaces_attachment_on_wire": True,
                    "unblocking_restores_exact_png_on_wire": True}
        finally:
            server.shutdown()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve())))
