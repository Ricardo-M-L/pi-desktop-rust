"""Compare the native models.dev projection to the upstream TypeScript and exercise the disk cache."""
import argparse
import concurrent.futures
import gzip
import http.server
import json
import os
from pathlib import Path
import subprocess
import tempfile
import threading
import time

ROOT = Path(__file__).resolve().parents[2]


def fixture():
    def provider(name, models, **extra):
        return {"name": name, "models": models, **extra}
    base = {"name": "Language", "reasoning": True, "limit": {"context": 8192.5, "output": 511},
            "cost": {"input": 0.34567891, "output": 2, "cache_read": 0.05, "cache_write": 0.75},
            "modalities": {"input": ["TEXT", "image"], "output": ["TEXT"]},
            "reasoning_options": [{"values": ["LOW", "bogus", "medium", "low"]}],
            "release_date": "2026-04-22"}
    return {
        "relay": provider("Relay", {"vendor/Speed@4[200k]:free": {**base, "name": "No features", "cost": None},
                                    "embedding": {"type": "embedding"}}),
        "openai": provider("OpenAI", {"model": {**base, "id": "Speed@4[200k]"}, "no-output": {"modalities": {"output": ["image"]}}},
                           api="https://example.invalid/api"),
        "other": provider("Mixed", {"unicode": {**base, "id": "Été", "cost": {"output": -4}}, "blank": {"id": "a/ :empty"}}),
        "value": "ignored",
        "12": provider("Numeric provider", {"7": {"name": "seven", "id": "seven"}, "3": {"id": "three"}}),
        "openrouter": provider("OpenRouter", {"vendor/Speed-4": {**base, "limit": {"context": 2500.5}, "canonical_model_id": "openai/Speed-4"}}),
        "7": provider("Empty provider", {}, id="custom-id"),
    }


def check(worker, node):
    raw = fixture()
    seen = []
    mode = ["ok"]
    delay = [0.]
    class Handler(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            seen.append((self.path, self.headers.get("If-None-Match"), self.headers.get("User-Agent")))
            time.sleep(delay[0])
            if mode[0] == "offline":
                self.send_response(503)
                self.end_headers()
                self.wfile.write(b"private diagnostic response")
            elif self.headers.get("If-None-Match") == '"fixture-v1"':
                self.send_response(304)
                self.end_headers()
            else:
                data = gzip.compress(json.dumps(raw, ensure_ascii=False).encode())
                self.send_response(200)
                self.send_header("ETag", '"fixture-v1"')
                self.send_header("Content-Encoding", "gzip")
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
        def log_message(self, *args):
            pass
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-catalog-qa-") as temporary:
            root = Path(temporary)
            cache = root / "models-dev-catalog-cache.json"
            cache.write_text("invalid JSON", encoding="utf8")
            env = {key:os.environ[key] for key in ("PATH","SystemRoot","WINDIR","COMSPEC") if key in os.environ}
            env.update(PI_E2E="1", PI_OFFLINE="1", NO_PROXY="127.0.0.1,localhost", HOME=str(root), USERPROFILE=str(root),
                       HTTP_PROXY="http://127.0.0.1:1", HTTPS_PROXY="http://127.0.0.1:1", ALL_PROXY="http://127.0.0.1:1",
                       PI_CODING_AGENT_DIR=str(root/"agent"), PI_DESKTOP_QA_MODELS_DEV_URL=f"http://127.0.0.1:{server.server_port}/api.json")
            def run(force=False, directory=root):
                response = subprocess.check_output([worker, "--desktop-model-settings"], text=True, env=env, cwd=root,
                                                   input=json.dumps({"operation":"upstream","dataDir":str(directory),"force":force}), timeout=45)
                return json.loads(response)
            cold = run()
            script = """
                import fs from 'node:fs';
                const {compactModelsDevResponse} = await import(process.argv[1]);
                const {raw,meta}=JSON.parse(fs.readFileSync(0,'utf8'));
                process.stdout.write(JSON.stringify(compactModelsDevResponse(raw,meta)));
            """
            oracle = subprocess.check_output([node,"--disable-warning=ExperimentalWarning","--experimental-strip-types","--input-type=module","-e",script,
                                              (ROOT/"packages/shared/models-dev-catalog.ts").as_uri()], text=True,
                                             input=json.dumps({"raw":raw,"meta":{"updatedAt":cold["updatedAt"],"etag":'"fixture-v1"'}}))
            assert json.loads(oracle) == cold, "native compact output diverged from the upstream TypeScript"
            assert json.loads(cache.read_text()) == cold and len(seen) == 1 and seen[0] == ("/api.json", None, "pi-desktop-models-catalog/1.0")
            assert run() == cold and len(seen) == 1
            mode[0] = "offline"
            stale = {**cold, "updatedAt":cold["updatedAt"]-86_400_001}
            cache.write_text(json.dumps(stale), encoding="utf8")
            assert run() == {**stale,"stale":True,"error":"HTTP 503"}
            assert json.loads(cache.read_text()) == stale and seen[-1][1] == '"fixture-v1"'
            missing = run(directory=root/"empty")
            assert missing == {"source":"models.dev","updatedAt":0,"stale":True,"providerCount":0,"modelCount":0,"providers":[],"models":[],"error":"HTTP 503"}
            mode[0] = "ok"
            renewed = run()
            assert renewed["updatedAt"] > cold["updatedAt"] and {**renewed,"updatedAt":cold["updatedAt"]} == cold
            assert json.loads(cache.read_text()) == renewed
            # Two separate one-shot worker processes share one in-flight conditional refresh.
            delay[0] = 0.6
            before = len(seen)
            with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
                both = list(pool.map(lambda _:run(force=True), range(2)))
            assert both[0] == both[1] and len(seen) == before+1
            return {"typescript_compact_equal":True,"providers":cold["providerCount"],"models":cold["modelCount"],
                    "fresh_disk_hit":True,"conditional_304":True,"stale_fallback":True,"coalesced_force_processes":2}
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--node", default="node")
    args = parser.parse_args()
    print(json.dumps(check(args.worker.resolve(), args.node)))
