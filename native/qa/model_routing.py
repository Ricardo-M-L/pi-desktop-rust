#!/usr/bin/env python3
"""Run stock desktop router files through the selected Rust SDK and a loopback model service."""

import argparse
import http.server
import json
from pathlib import Path
import subprocess
import tempfile
import threading

from rpc_turn import Rpc, fixture_env, seed


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        data = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        if self.path.endswith("/systemone"):
            self.server.classifications.append(data)
            if self.server.classifier_down:
                self.send_error(400, "Fixture classifier unavailable")
                return
            result = {
                "answers": {
                    "route": {
                        "type": "choice",
                        "choice": "build",
                        "probabilities": {"plan": 0.01, "build": 0.99},
                        "confidence": 0.98,
                    }
                }
            }
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.end_headers()
            self.wfile.write(json.dumps(result).encode())
            return
        assert self.path == "/v1/chat/completions", self.path
        model = data["model"]
        self.server.seen.append(model)
        self.server.efforts.append(data.get("reasoning_effort"))
        if self.server.fail_model == model:
            self.send_error(503, "Fixture overloaded")
            return
        messages = data["messages"]
        last = messages[-1]
        write = last["role"] == "user" and "WRITE_FIXTURE" in str(last["content"])
        chunks = [({"role": "assistant"}, None)]
        if write:
            args = {"path": "notes.txt", "content": "written by routed fixture"}
            chunks.append(
                (
                    {
                        "tool_calls": [
                            {
                                "index": 0,
                                "type": "function",
                                "id": "write-one",
                                "function": {
                                    "name": "write",
                                    "arguments": json.dumps(args),
                                },
                            }
                        ]
                    },
                    None,
                )
            )
        else:
            chunks.append(
                ({"content": getattr(self.server, "reply", f"Routed {model}")}, None)
            )
        chunks.append(({}, "tool_calls" if write else "stop"))
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for delta, reason in chunks:
            event = {
                "id": "qa-route",
                "object": "chat.completion.chunk",
                "model": model,
                "created": 1,
                "choices": [{"index": 0, "delta": delta, "finish_reason": reason}],
            }
            self.wfile.write(("data: " + json.dumps(event) + "\n\n").encode())
        self.wfile.write(b"data: [DONE]\n\n")


def physical(model, thinking="inherit"):
    return {"model": model, "thinking": thinking}


def setup(directory, port):
    agent, project, profile = seed(directory, port)
    model_file = agent / "models.json"
    models = json.loads(model_file.read_text())
    model = dict(models["providers"]["mock"]["models"][0])
    models["providers"]["mock"]["models"][0]["reasoning"] = True
    models["providers"]["mock"]["compat"]["supportsReasoningEffort"] = True
    models["providers"]["mock"]["models"].append({**model, "id": "big", "name": "Big"})
    models["providers"]["typesafe"] = {
        "apiKey": "local-fixture",
        "baseUrl": f"http://127.0.0.1:{port}/v1",
    }
    model_file.write_text(json.dumps(models))
    (agent / "settings.json").write_text(
        json.dumps(
            {
                "defaultProvider": "router",
                "defaultModel": "auto",
                "defaultThinkingLevel": "off",
                "retry": {"enabled": True, "maxRetries": 1, "baseDelayMs": 10},
            }
        )
    )
    env = {
        **fixture_env(agent),
        "HOME": str(directory),
        "XDG_CONFIG_HOME": str(directory / "config"),
        "HTTP_PROXY": "http://127.0.0.1:1",
        "HTTPS_PROXY": "http://127.0.0.1:1",
        "ALL_PROXY": "http://127.0.0.1:1",
        "NO_PROXY": "127.0.0.1,localhost",
    }
    return agent, project, profile, env


def request(worker, env, project, operation, **args):
    result = subprocess.run(
        [worker, "--desktop-model-settings"],
        env=env,
        cwd=project,
        input=json.dumps({"operation": operation, **args}),
        capture_output=True,
        text=True,
        check=True,
        timeout=25,
    )
    return json.loads(result.stdout)


def turn(rpc, text, expected):
    rpc.write(type="prompt", id="qa-turn", message=text)
    rpc.until(
        lambda ev: (
            ev.get("type") == "message_end"
            and ev["message"].get("role") == "assistant"
            and expected in str(ev["message"].get("content"))
        ),
        seconds=60,
    )
    rpc.until(lambda ev: ev.get("type") == "agent_end")


def local_models():
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
    server.seen, server.classifications, server.efforts = [], [], []
    server.classifier_down, server.fail_model = False, None
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def verify(worker):
    server = local_models()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-model-routing-") as tmp:
            agent, project, _, env = setup(Path(tmp), server.server_port)
            call = lambda op, **args: request(worker, env, project, op, **args)
            path = agent / "pi-desktop-routers.json"
            assert call("readrouters") == {"routers": [], "problems": []}
            config = {
                "id": "auto",
                "name": "Auto",
                "fallback": physical("mock/big"),
                "afterEdit": physical("mock/scripted", "high"),
            }
            normalized = call("saverouters", routers=[config])["routers"][0]
            assert (
                normalized == call("readrouters")["routers"][0]
                and normalized["enabled"] is True
            )
            saved = path.read_bytes()
            path.write_text(
                json.dumps(
                    {"routers": [config, {"id": "bad", "classifier": "mock/unknown"}]}
                )
            )
            partial = call("readrouters")
            assert (
                partial["routers"] == [normalized]
                and "fallback" in partial["problems"][0]
            )
            path.write_bytes(saved)
            bad = call("saverouters", routers=[config, config, {"id": "!"}])
            assert (
                "duplicate id" in bad["error"]
                and "lowercase" in bad["error"]
                and path.read_bytes() == saved
            )
            catalog = call("routerchoices")
            assert {(r["provider"], r["id"]) for r in catalog["models"]} >= {
                ("mock", "scripted"),
                ("mock", "big"),
            }
            assert any(
                r["provider"] == "typesafe"
                and r["id"] == "jev-latest"
                and r["available"]
                for r in catalog["classifiers"]
            ), catalog["classifiers"]
            rpc = Rpc(worker, agent, project, selection=None, env=env)
            try:
                state = rpc.call("get_state")
                assert (
                    state["model"]["provider"] == "router"
                    and state["model"]["id"] == "auto"
                ), state.get("model")
                turn(rpc, "WRITE_FIXTURE", "Routed scripted")
                assert (
                    project / "notes.txt"
                ).read_text() == "written by routed fixture"
                assert server.seen == ["big", "scripted"], server.seen
                assert server.efforts == [None, "high"], server.efforts
                file = Path(rpc.call("get_state")["sessionFile"])

                def route_states():
                    entries = map(json.loads, file.read_text().splitlines())
                    return [
                        e["data"]["state"]
                        for e in entries
                        if e.get("customType") == "pi.virtual-model-state"
                    ]

                assert [s["phase"] for s in route_states()] == ["plan", "build"], (
                    route_states()
                )
                turn(rpc, "Hello following saved state", "Routed scripted")

                config.update(
                    classifyEachMessage=True,
                    classifier="typesafe/jev-latest",
                    branches=[
                        {"label": "plan", "criteria": "plan", **physical("mock/big")},
                        {
                            "label": "build",
                            "criteria": "implement",
                            **physical("mock/scripted"),
                        },
                    ],
                )
                assert not call("saverouters", routers=[config]).get("error")
                assert rpc.call("desktop_reload_routers")["count"] == 1
                visible = "q" * 15_996 + "😀😀"
                turn(rpc, visible + "hidden tail", "Routed scripted")
                assert len(server.classifications) == 1
                assert server.classifications[-1]["state"] == {"prompt": visible}
                assert route_states()[-1]["branch"] == "build", route_states()
                server.classifier_down = True
                turn(rpc, "classifier unavailable", "Routed big")
                assert server.seen[-1] == "big" and len(server.classifications) == 2
                config.update(classifier="", retryOn=physical("mock/scripted"))
                assert not call("saverouters", routers=[config]).get("error")
                rpc.call("desktop_reload_routers")
                server.fail_model = "big"
                before = len(server.seen)
                turn(rpc, "retry locally", "Routed scripted")
                assert server.seen[before] == "big" and server.seen[-1] == "scripted", (
                    server.seen[before:]
                )
                config["enabled"] = False
                call("saverouters", routers=[config])
                assert rpc.call("desktop_reload_routers")["count"] == 0
                assert all(
                    m["provider"] != "router"
                    for m in rpc.call("get_available_models")["models"]
                )
            finally:
                rpc.close()
    finally:
        server.shutdown()
        server.server_close()
    print(
        "PASS: original JSON, live worker default router, physical write and continuation, persisted route state, live config reload, local classifier choice and failure, retry model and removal"
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--worker", type=Path, required=True)
    verify(parser.parse_args().worker.resolve())
