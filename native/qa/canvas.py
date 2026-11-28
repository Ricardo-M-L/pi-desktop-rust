"""Verify real Canvas screenshots using a qa-input desktop binary and Pillow for pixel checks."""
import argparse
import base64
import hashlib
import http.server
import io
import json
from pathlib import Path
import struct
import subprocess
import tempfile
import threading
import time
import zlib

from PIL import Image

from capture import history
from rpc_turn import fixture_env, seed

ROOT = Path(__file__).resolve().parents[2]
TOOLS = [
    ("canvas_present", {"id": "evidence", "title": "Evidence", "kind": "markdown",
                        "payload": {"markdown": "# Canvas capture\n\nVisible local evidence."}}),
    ("canvas_read", {"id": "evidence", "includeScreenshot": True}),
    ("canvas_present", {"id": "html-card", "title": "HTML", "kind": "html",
                        "payload": {"html": "<p>Static local document</p>"}}),
    ("canvas_read", {"id": "html-card", "includeScreenshot": True}),
    ("canvas_read", {"id": "evidence", "includeScreenshot": True}),
    ("canvas_present", {"id": "swatch", "title": "Local image", "kind": "image",
                        "payload": {"filePath": "swatch.png"}}),
    ("canvas_read", {"id": "swatch", "includeScreenshot": True}),
    ("canvas_close", {"all": True}),
]


class Model(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        names = {tool["function"]["name"] for tool in request["tools"]}
        if not {"canvas_present", "canvas_update", "canvas_read", "canvas_close"} <= names:
            self.send_error(400, "Missing Canvas tools")
            return
        step = self.server.step
        self.server.step += 1
        if step:
            messages=request["messages"]
            index=next((i for i in range(len(messages)-1,-1,-1) if messages[i].get("tool_calls")), -1)
            images=[p["image_url"]["url"] for m in messages[index+1:] if isinstance(m.get("content"),list)
                    for p in m["content"] if p.get("type")=="image_url"]
            self.server.received_images[step-1]=[hashlib.sha256(url.encode()).digest() for url in images]
        if step < len(TOOLS):
            tool, args = TOOLS[step]
            delta = {"role": "assistant", "tool_calls": [{"index": 0, "id": f"canvas-{step}", "type": "function",
                     "function": {"name": tool, "arguments": json.dumps(args)}}]}
            reason = "tool_calls"
        else:
            delta = {"role": "assistant", "content": "Canvas capture fixture finished."}
            reason = "stop"
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        for data, finish in [(delta, None), ({}, reason)]:
            message = {"id": "turn", "model": "scripted", "object": "chat.completion.chunk",
                       "created": 1, "choices": [{"index": 0, "delta": data, "finish_reason": finish}]}
            self.wfile.write(b"data: " + json.dumps(message).encode() + b"\n\n")
        self.wfile.write(b"data: [DONE]\n\n")
        self.wfile.flush()


def jpeg_dimensions(data):
    assert data[:2] == b"\xff\xd8"
    i = 2
    while i + 9 < len(data):
        assert data[i] == 0xff
        marker = data[i + 1]
        if marker in (0xc0, 0xc2):
            return int.from_bytes(data[i + 7:i + 9], "big"), int.from_bytes(data[i + 5:i + 7], "big")
        i += 2 + int.from_bytes(data[i + 2:i + 4], "big")
    raise AssertionError("Missing JPEG dimensions")


def main():
    arg = argparse.ArgumentParser()
    arg.add_argument("--desktop", type=Path, default=ROOT / "target/release/pi-desktop-qa")
    arg.add_argument("--runtime", type=Path, default=ROOT / "target/release/pi-runtime")
    arg.add_argument("--swatch-jpeg", type=Path, help="Save the isolated fixture image for pixel inspection")
    args = arg.parse_args()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Model)
    server.step = 0
    server.received_images = {}
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="native-canvas-") as temp:
            root = Path(temp).resolve()
            agent, project, desktop = seed(root, server.server_port)
            models = agent / "models.json"
            configured = json.loads(models.read_text())
            configured["providers"]["mock"]["models"][0]["input"] = ["text", "image"]
            models.write_text(json.dumps(configured))
            def chunk(tag, data):
                return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", zlib.crc32(tag + data))
            swatch = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR",struct.pack(">IIBBBBB",256,160,8,2,0,0,0))
                      + chunk(b"IDAT",zlib.compress((b"\0"+bytes([234,32,167])*256)*160)) + chunk(b"IEND",b""))
            (project / "swatch.png").write_bytes(swatch)
            session = history(project, agent)
            cfg = desktop / "pi-desktop.json"
            settings = json.loads(cfg.read_text())
            settings["sessionCapabilities"] = {session.as_posix(): ["canvas"]}
            cfg.write_text(json.dumps(settings))
            env = {**fixture_env(agent), "HOME": str(root), "PI_DESKTOP_QA_INPUT": "1",
                   "PI_DESKTOP_RUNTIME": str(args.runtime.resolve())}
            with (root / "ui.log").open("w") as log:
                proc = subprocess.Popen([args.desktop.resolve(), "--project", project, "--session", session,
                                         "--agent-dir", agent, "--data-dir", desktop], cwd=project, env=env,
                                        stdin=subprocess.PIPE, stdout=log, stderr=log, text=True)
                try:
                    # Await an actual focusable composer before sending through its ordinary editor.
                    deadline = time.monotonic() + 15
                    while "PI_PASTE_EDITOR_READY" not in (root / "ui.log").read_text():
                        assert proc.poll() is None and time.monotonic() < deadline, "Composer did not appear"
                        proc.stdin.write("FOCUS_PASTE_FIXTURE\n")
                        proc.stdin.flush()
                        time.sleep(.15)
                    proc.stdin.write("TYPE Verify the local canvas.\nENTER\n")
                    proc.stdin.flush()
                    deadline = time.monotonic() + 40
                    while "Canvas capture fixture finished." not in session.read_text():
                        assert proc.poll() is None and time.monotonic() < deadline, f"Turn stalled at {server.step}: {(root/'ui.log').read_text()[-500:]}"
                        time.sleep(.05)
                    rows = [json.loads(line).get("message", {}) for line in session.read_text().splitlines()]
                    calls = {m.get("toolCallId"): m for m in rows if m.get("role") == "toolResult"}
                    def images(step):
                        result = calls[f"canvas-{step}"]
                        assert not result.get("isError"), result["content"][0]
                        blocks = [b for b in result["content"] if b["type"] == "image"]
                        expected=[hashlib.sha256(("data:"+b["mimeType"]+";base64,"+b["data"]).encode()).digest() for b in blocks]
                        assert server.received_images[step] == expected, f"Provider image mismatch at {step}"
                        return blocks
                    shot, = images(1)
                    assert shot["mimeType"] == "image/jpeg"
                    w, h = jpeg_dimensions(base64.b64decode(shot["data"], validate=True))
                    assert 16 <= w <= 1024 and 16 <= h <= 2048
                    assert not images(3), "HTML child window returned underlying desktop pixels"
                    assert not images(4), "Hidden surface returned another tab's pixels"
                    image_shot, = images(6)
                    raw = base64.b64decode(image_shot["data"], validate=True)
                    iw, ih = jpeg_dimensions(raw)
                    assert iw >= 128 and ih >= 80, f"Expected a rendered image, got {iw}×{ih}"
                    swatch = Image.open(io.BytesIO(raw)).convert("RGB")
                    matching = sum(abs(r-234)+abs(g-32)+abs(b-167) < 16 for r,g,b in swatch.getdata())
                    assert matching > 2000, f"Canvas capture contained only {matching} fixture-colored pixels"
                    if args.swatch_jpeg:
                        args.swatch_jpeg.write_bytes(raw)
                    print(f"PASS real Canvas screenshots {w}×{h} and {iw}×{ih} JPEG ({matching} swatch pixels), HTML and hidden surfaces returned text")
                finally:
                    if proc.poll() is None:
                        proc.terminate()
                    proc.wait(timeout=5)
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main()
