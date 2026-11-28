"""Exercise the settings worker using isolated configuration, synthetic auth and a loopback endpoint."""
import argparse
import http.server
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading


def check(worker):
    with tempfile.TemporaryDirectory(prefix="pi-model-settings-qa-") as temporary:
        root = Path(temporary)
        profile = root / "agent"
        profile.mkdir()
        # Providers may consult HOME, platform profile paths and environment variables.
        env = {k: os.environ[k] for k in ("PATH", "SystemRoot", "WINDIR", "COMSPEC", "LANG") if k in os.environ}
        for name in ("HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "XDG_CONFIG_HOME", "TMP", "TEMP", "TMPDIR"):
            env[name] = str(root)
        env.update(PI_CODING_AGENT_DIR=str(profile), PI_OFFLINE="1", PI_SKIP_VERSION_CHECK="1", PI_TELEMETRY="off",
                   NO_PROXY="127.0.0.1,localhost", HTTP_PROXY="http://127.0.0.1:1", HTTPS_PROXY="http://127.0.0.1:1",
                   ALL_PROXY="http://127.0.0.1:1", OPENAI_API_KEY="fixture-env-value-3202")
        hidden = ["fixture-key-value-3202", "fixture-header-value-3202", "fixture-private-url",
                  "fixture-stored-value-3202", "fixture-oauth-value-3202", env["OPENAI_API_KEY"]]

        def call(request):
            result = subprocess.run([worker, "--desktop-model-settings"], input=json.dumps(request), env=env, cwd=root,
                                    text=True, capture_output=True, timeout=60)
            assert not any(value in result.stdout + result.stderr for value in hidden), "configuration value escaped"
            assert result.returncode == 0, "model settings process exited unsuccessfully"
            return json.loads(result.stdout)

        provider = {"name": "Local fixture", "api": "openai-completions", "apiKey": hidden[0],
                    "baseUrl": "http://127.0.0.1/" + hidden[2], "headers": {"X-Fixture": hidden[1]},
                    "models": [{"name": "Local chat", "id": "offline-chat", "contextWindow": 8192, "maxTokens": 512}]}
        config = {"providers": {"local-fixture": provider, "local-stored": {**provider, "apiKey": "fixture"}}}
        source = "// local draft\n" + json.dumps(config)
        assert call({"operation": "validate", "content": source}) == {"valid": True, "errors": []}
        assert not list(profile.iterdir()), "validating a draft changed the profile"
        for draft in ('{"providers": ' + hidden[0], json.dumps({"providers": {**config["providers"], "wrong": {"models": hidden[1]}}}),
                      json.dumps({"providers": {"invalid": {"apiKey": hidden[0], "models": [{"id": "no-api-or-url"}]}}})):
            errors = call({"operation": "validate", "content": draft})
            assert not errors["valid"] and all(e["message"] and e["path"] for e in errors["errors"])

        (profile / "models.json").write_text(source, encoding="utf-8")
        (profile / "auth.json").write_text(json.dumps({
            "local-stored": {"type": "api_key", "key": hidden[3]},
            "anthropic": {"type": "oauth", "access": hidden[4], "refresh": hidden[4], "expires": 4102444800000},
        }), encoding="utf-8")
        settings = call({"operation": "list", "scope": "settings"})["models"]
        rows = {m["provider"]: m for m in settings}
        assert rows["local-fixture"]["auth"] == {"configured": True, "supported": True, "source": "models_json_key"}
        assert rows["local-fixture"]["providerName"] == "Local fixture" and rows["local-fixture"]["maxOutput"] == 512
        assert rows["local-stored"]["auth"] == {"configured": True, "supported": True, "source": "stored", "type": "api_key"}
        assert rows["anthropic"]["auth"]["source"] == "stored" and rows["anthropic"]["auth"]["type"] == "oauth"
        assert rows["openai"]["auth"]["source"] == "environment"
        assert any(not m["available"] for m in settings)
        catalog = call({"operation": "list", "scope": "catalog"})["models"]
        available = call({"operation": "list", "scope": "available"})["models"]
        keys = lambda records: {(r["provider"], r["id"]) for r in records}
        assert keys(catalog) == keys(settings) and all(m["available"] and "auth" not in m for m in catalog)
        assert ("local-fixture", "offline-chat") in keys(available) and keys(available) < keys(catalog)
        assert all(m.get("available") is True for m in available)
        allowed = {"id", "name", "provider", "providerName", "api", "contextWindow", "maxOutput", "available", "managedBy", "auth"}
        assert all(set(m) <= allowed for m in settings + catalog + available)

        rpc_input = json.dumps({"id": "qa", "type": "desktop_models", "scope": "settings"}) + "\n"
        result = subprocess.run([worker, "--mode", "rpc", "--provider", "local-fixture", "--model", "offline-chat"],
                                cwd=root, env=env, input=rpc_input, text=True, capture_output=True, timeout=50)
        assert not any(value in result.stdout + result.stderr for value in hidden)
        reply = next(m for line in result.stdout.splitlines() if (m := json.loads(line)).get("id") == "qa")
        assert reply["success"] and reply["data"]["models"] == settings

        seen = []
        class Models(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                seen.append((self.path, self.headers.get("Authorization"), self.headers.get("x-api-key")))
                self.send_response(200)
                self.end_headers()
                self.wfile.write(b'{"data":[{"id":"z"},{"id":"a"},{"id":"z"}]}')

            def log_message(self, *args):
                pass
        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Models)
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            request = {"operation": "discover", "baseUrl": f"http://127.0.0.1:{server.server_port}", "apiKey": "${OPENAI_API_KEY}"}
            assert call(request) == {"ids": ["a", "z"]}
            assert seen == [("/v1/models", "Bearer " + env["OPENAI_API_KEY"], None)]
            assert call({**request, "authHeader": False}) == {"ids": ["a", "z"]}
            assert seen[-1] == ("/v1/models", None, env["OPENAI_API_KEY"])
        finally:
            server.shutdown()
            server.server_close()
        preview = profile / "extensions" / "google-ai-plan"
        preview.mkdir(parents=True)
        (preview / "index.ts").write_text("export default function() {}", encoding="utf-8")
        meta = {"sha": "fixture", "models": [{"id": "plan-only", "name": "Plan preview", "contextWindow": 200, "maxTokens": 90}]}
        (preview / ".upstream-pr.json").write_text(json.dumps(meta), encoding="utf-8")
        def projected(scope):
            return [m for m in call({"operation": "list", "scope": scope})["models"] if m["provider"] == "google-ai-plan"]
        plan = projected("settings")
        assert len(plan) == 1 and plan[0]["maxOutput"] == 90 and plan[0]["auth"] == {"supported": True, "configured": False}
        assert projected("catalog")[0]["available"] and not projected("available")
        auth_file = profile / "auth.json"
        auth = json.loads(auth_file.read_text(encoding="utf-8"))
        auth["google-ai-plan"] = {"type": "oauth", "access": hidden[4], "refresh": hidden[4]}
        auth_file.write_text(json.dumps(auth), encoding="utf-8")
        assert not projected("available"), "An incomplete proof-of-possession credential counted as signed in"
        auth["google-ai-plan"]["dpopKey"] = {"d": hidden[4]}
        auth_file.write_text(json.dumps(auth), encoding="utf-8")
        assert projected("settings")[0]["auth"] == {"supported": True, "configured": True, "source": "stored", "type": "oauth"}
        assert projected("available")[0]["id"] == "plan-only"
        (preview / ".upstream-pr.json").unlink()
        (preview / "index.ts").write_text(
            'const MODEL_DEFS=[{id:"local-source", name:"From source", thinkingLevelMap:HIGH}];', encoding="utf-8")
        assert projected("catalog")[0]["id"] == "local-source"
        (preview / "index.ts").write_text(
            'const MODEL_DEFS=[{id:"partial",name:"Incomplete",thinkingLevelMap:}];', encoding="utf-8")
        assert len(projected("catalog")) == 4
        (preview / "index.ts").write_text("export default function() {}", encoding="utf-8")
        assert len(projected("catalog")) == 4
        return {"settings": len(settings), "catalog": len(catalog), "available": len(available), "rpc_matches": True,
                "validation": True, "synthetic_auth_metadata": True, "discovery": True, "extension_catalog_metadata": True}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", type=Path)
    print(json.dumps(check(parser.parse_args().worker.resolve())))
