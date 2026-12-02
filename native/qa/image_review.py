"""Exercise the unmodified pi-image-gen extension from 1128581, before its review tool was removed."""
import argparse
import base64
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import shutil
import tempfile
import threading

from rpc_turn import Rpc, ScriptedModel, fixture_env, seed

ROOT = Path(__file__).resolve().parents[2]
IMAGE = ROOT / "e2e/fixtures/background.jpg"
ADAPTER = json.loads((ROOT / "src/extension-compat/builtin/pi-image-gen.adapter.json").read_text())["interact"]

def install(agent, package):
    folder = agent / "local-packages/pi-image-gen"
    folder.mkdir(parents=True)
    for name in ("index.ts", "package.json"):
        shutil.copyfile(package / name, folder / name)
    settings = agent / "settings.json"
    config = json.loads(settings.read_text())
    config.setdefault("extensions", []).append(str(folder / "index.ts"))
    settings.write_text(json.dumps(config))

def tool_params(zh=False, local=False):
    image = "cover.jpg" if local else "data:image/jpeg;base64," + base64.b64encode(IMAGE.read_bytes()).decode()
    return ("image_review", {
        "image": image, "title": "封面审阅" if zh else "Cover review",
        "question": "这张封面可以发布吗？" if zh else "Is this cover ready to publish?",
        "context": "冬季刊 · 封面初稿" if zh else "Winter edition · Cover proof",
        "options": ["通过", "调整颜色", "重新制作", "退回"] if zh else ["Approve", "Adjust colors", "Redesign", "Return"],
        "allow_feedback": True,
    })

@contextmanager
def model(zh=False, local=False):
    server = ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel)
    server.requests = []
    server.fixture_tool = tool_params(zh, local)
    server.fixture_reply = "Review recorded."
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield server
    finally:
        server.shutdown()
        server.server_close()

def verify(binary, package, *, refresh=False):
    for cancel, local in [(False,False), (True,True)]:
        with tempfile.TemporaryDirectory() as tmp, model(local=local) as server:
            agent, project, _ = seed(Path(tmp), server.server_port)
            install(agent, package)
            if local: shutil.copyfile(IMAGE, project / "cover.jpg")
            env = dict(fixture_env(agent), TERM="xterm-kitty", KITTY_WINDOW_ID="1",
                       PI_DESKTOP_REVIEW_TOOLS=json.dumps({} if refresh else {"image_review": ADAPTER}))
            rpc = Rpc(binary, agent, project, env=env)
            try:
                if refresh:
                    assert "image_review" in {t["name"] for t in rpc.call("desktop_tools")["all"]}
                    assert rpc.refresh_adapters(reviews={"image_review":ADAPTER})
                rpc.write(type="prompt", message="Review the cover.")
                event = rpc.until(lambda e: e.get("method") == "custom" or e.get("type") in ("tool_execution_end","agent_end"))
                assert event.get("kind") == "image_review", str(event)[:1500]
                params = server.fixture_tool[1]
                assert event["image"] == params["image"] and event["options"] == params["options"]
                assert event["allowFeedback"] and "questions" not in event and "toolCallId" not in event
                if refresh:
                    assert not rpc.refresh_adapters(), "An open review was rebound during its turn"
                reply = {"cancelled": True} if cancel else {"result":{"choice":"revise","label":"Adjust colors","feedback":"Lift the shadows"}}
                rpc.write(type="extension_ui_response",id=event["id"],**reply)
                end = rpc.until(lambda e: e.get("type") == "tool_execution_end")
                assert not end.get("isError"), str(end)[:1000]
                details = end["result"]["details"]
                assert details["choice"] == ("cancel" if cancel else "revise"), str(details)[:400]
                assert details["selectedLabel"] == ("取消" if cancel else "Adjust colors")
                if not cancel: assert details["feedback"] == "Lift the shadows"
                rpc.until(lambda e: e.get("type") == "agent_end")
                if refresh:
                    assert rpc.refresh_adapters()
            finally:
                rpc.close()
    print("PASS review displayed, revise plus feedback and localized cancel reached the upstream extension")

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary",type=Path)
    parser.add_argument("package",type=Path)
    parser.add_argument("--refresh", action="store_true")
    args = parser.parse_args()
    verify(args.binary.resolve(),args.package.resolve(), refresh=args.refresh)
