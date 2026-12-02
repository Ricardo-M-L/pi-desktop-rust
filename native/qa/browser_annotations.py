"""Exercise native webpage snapshots, annotations and the actual multimodal composer handoff on macOS."""
import argparse
import base64
import hashlib
import json
import tempfile
import threading
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from PIL import Image, ImageStat
from adapter_slash import state as adapter
from capture import history
from paste_resources import send
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import ScriptedModel, seed
from terminal_pointer import Native
from theme_studio import opened

ROOT = Path(__file__).resolve().parents[2]
PAPER = (226, 238, 221)
WATER = (194, 223, 238)
DRAFT = "Keep this draft."
PAGE = """<!doctype html><meta charset=utf-8><title>Field notes</title>
<style>
*{box-sizing:border-box}body{margin:0;color:#1e3d31;font:16px -apple-system,sans-serif}
section{position:relative;height:100vh;background:#e2eedd;overflow:hidden}
section+section{background:#c2dfee;color:#183746}
header{position:absolute;top:8%;left:8%;right:8%;border-bottom:1px solid #839f89;padding-bottom:12px;font-weight:650}
h1{position:absolute;top:24%;left:8%;font:42px/1.05 Georgia,serif;letter-spacing:-1.5px;margin:0}
p{position:absolute;left:8%;top:47%;margin:0;max-width:82%;line-height:1.5}
nav{position:absolute;left:8%;top:65%;width:84%;height:13%;display:flex;align-items:center;gap:5%}
button{width:46%;height:65%;border:1px solid #496e58;border-radius:5px;background:#f4f7ed;color:#163323;font-weight:600}
</style>
<section><header>Field notes</header><h1>Coastal plants</h1><p>Observations from the north shore.</p>
<nav id="actions"><button id="record">Field record</button><button id="map">View map</button></nav></section>
<section><header>Water survey</header><h1>Tidal pools</h1><p>Measurements at low tide.</p>
<nav><button id="samples">Water samples</button></nav></section>
<script>document.addEventListener('click',()=>fetch('/clicked'));
function size(){fetch('/frame-ready?w='+innerWidth+'&h='+innerHeight)}
addEventListener('load',size);addEventListener('resize',size)</script>"""


class Endpoint(ScriptedModel):
    def do_GET(self):
        url = urlsplit(self.path)
        if url.path == "/frame-ready":
            query = parse_qs(url.query)
            self.server.frame_sizes.append((int(query["w"][0]), int(query["h"][0])))
            self.send_response(204)
            self.end_headers()
            return
        if self.path == "/clicked":
            self.server.page_clicks += 1
        html = PAGE
        if url.path == "/zh-notes":
            for en, zh in (("Field notes", "海岸观察手记"), ("Coastal plants", "潮间带植物"),
                           ("Observations from the north shore.", "北岸样地记录 · 退潮后的植物分布"),
                           ("Field record", "查看记录"), ("View map", "查看地图")):
                html = html.replace(en, zh)
            html = html.replace("</style>", """@media(prefers-color-scheme:dark){
            section{background:#20382f;color:#e2eede}button{background:#29483a;color:#e2eede}
            } </style>""")
        body = html.encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


@contextmanager
def server():
    with ThreadingHTTPServer(("127.0.0.1", 0), Endpoint) as http:
        http.page_clicks, http.requests, http.frame_sizes = 0, [], []
        thread = threading.Thread(target=http.serve_forever, daemon=True)
        thread.start()
        try:
            yield http
        finally:
            http.shutdown()
            thread.join()


def browser(proc, log, check=lambda s: True, label="Browser state"):
    offset = log.stat().st_size
    def read():
        send(proc, "BROWSER_STATUS")
        with log.open("rb") as f:
            f.seek(offset)
            for line in reversed(f.read().split(b"\n")[:-1]):
                if line.startswith(b"PI_BROWSER "):
                    state = json.loads(line.partition(b" ")[2])
                    if state and check(state):
                        return state
        return None
    return wait_for(read, proc, label, log, 10)


def expand(proc, log, before, button="Expand browser over chat"):
    current(proc,log,button,click=True)
    return browser(proc,log,lambda s:s["expanded"] and s["id"]==before["id"] and
                   s["panelRect"][2]>before["panelRect"][2]+140,"Browser fills the chat area")


def split_again(proc, log, before):
    return browser(proc,log,lambda s:not s["expanded"] and s["id"]==before["id"] and
                   abs(s["panelRect"][2]-before["panelRect"][2])<3,"Original split and tab restored")


def page(proc, log, url, title="Field notes", address="Address or search"):
    current(proc, log, address, click=True)
    for event in ("SELECT_ALL", "TYPE " + url, "ENTER"):
        send(proc, event)
    return browser(proc, log, lambda s: s["url"] == url and s["title"] == title and s["loaded"], "Page load")


def editing(proc, log, **expected):
    def matches(s):
        a = s.get("annotation")
        return a and a["surface"] and a["editor"] and all(a["editor"].get(k) == v for k, v in expected.items())
    return browser(proc, log, matches, "Annotation " + repr(expected))["annotation"]


def ended(proc, log):
    return browser(proc, log, lambda s: s["annotation"] is None, "Closing annotations")


def send_pointer(proc, surface, kind, xy, detail="none", shift=False):
    x, y, w, h = surface
    send(proc, f"POINTER {kind} {x+w*xy[0]} {y+h*xy[1]} {detail} {4 if shift else 0}")


def click_point(proc, surface, xy, shift=False):
    for kind in ("move", "down", "up"):
        send_pointer(proc, surface, kind, xy, "left", shift)


def drag(proc, surface, start, end):
    for kind, xy in (("move", start), ("down", start), ("move", end), ("up", end)):
        send_pointer(proc, surface, kind, xy, "left")


def save(proc, log, note, count):
    editing(proc, log, pending=True)
    current(proc, log, "Browser annotation comment", click=True)
    send(proc, "TYPE " + note)
    current(proc, log, "Save browser annotation", click=True)
    return editing(proc, log, items=count, pending=False)


def fixture(home, port):
    agent, project, profile = seed(home, port)
    path = agent / "models.json"
    models = json.loads(path.read_text())
    models["providers"]["mock"]["models"][0]["input"] = ["text", "image"]
    path.write_text(json.dumps(models))
    prefs = profile / "pi-desktop.json"
    prefs.write_text(json.dumps(dict(json.loads(prefs.read_text()), theme="system")))
    return project, agent, profile, history(project, agent)


def exercise(binary, worker, home, http, out):
    project, agent, profile, session = fixture(home, http.server_port)
    url = f"http://127.0.0.1:{http.server_port}/notes"
    screen = home / "window.png"
    env = {"PI_DESKTOP_RUNTIME": str(worker), "PI_DESKTOP_QA_WINDOW_CAPTURE": str(screen)}
    with opened(binary, home, project, agent, profile, session, env_overrides=env) as (proc, log):
        window = Native(proc, log, screen)
        send(proc, "FOCUS_PASTE_FIXTURE")
        send(proc, "TYPE " + DRAFT)
        adapter(proc, log, draft=DRAFT)
        current(proc, log, "Browser", click=True)
        browser(proc, log)
        split = page(proc, log, url)
        tab = split["id"]
        expand(proc,log,split)
        current(proc, log, "Annotate page", click=True)
        frame = editing(proc, log)
        surface = frame["surface"]
        first, second = (.27, .715), (.71, .715)
        send_pointer(proc, surface, "move", first)
        editing(proc, log, hover="#record")
        send(proc, "UP")
        editing(proc, log, hover="#actions")
        send(proc, "DOWN")
        editing(proc, log, hover="#record")
        click_point(proc, surface, first, shift=True)
        editing(proc, log, selected=1)
        click_point(proc, surface, second)
        save(proc, log, "Compare both actions", 1)
        for i, (tool, start, end) in enumerate((
            ("arrow", (.16,.42), (.53,.34)), ("rectangle", (.48,.28), (.72,.43)),
            ("ellipse", (.54,.40), (.73,.53)),
        ), 1):
            current(proc, log, "Annotation tool " + tool, click=True)
            drag(proc, surface, start, end)
            editing(proc, log, strokes=i)
        send(proc, "UNDO")
        editing(proc, log, strokes=2)
        drag(proc, surface, (.54,.40), (.73,.53))
        editing(proc, log, strokes=3)
        current(proc, log, "Annotation tool select", click=True)
        drag(proc, surface, (.78,.57), (.12,.24))
        save(proc, log, "Compare the heading and spacing", 2)
        for appearance in ("light", "dark"):
            window.theme(appearance)
            window.capture(out / f"annotations-{appearance}.png")
        send_pointer(proc, surface, "move", (.45,.5))
        send_pointer(proc, surface, "wheel", (.45,.5), str(-int(frame["logical"][1]*1.2)))
        fresh = editing(proc, log, frame=frame["editor"]["frame"]+1, scrolling=False, items=2)
        send_pointer(proc, fresh["surface"], "move", first)
        editing(proc, log, hover="#samples")
        click_point(proc, fresh["surface"], first)
        save(proc, log, "Check the water samples", 3)
        current(proc, log, "Add browser annotations to chat", click=True)
        split_again(proc,log,split)
        ended(proc, log)
        stages = profile / "clipboard-images"
        staged = wait_for(lambda: next(stages.glob("*browser-annotations*.png"), None), proc, "Annotation file", log)
        png = staged.read_bytes()
        (out / "annotated-page.png").write_bytes(png)
        with Image.open(staged) as image:
            colors = image.convert("RGB").getcolors(image.width*image.height)
            count = {color: n for n, color in colors}
            for color in (PAPER, WATER):
                assert count.get(color, 0) > 500, (color, sorted(colors, reverse=True)[:8])
            assert any(n > 100 and r > 200 and g < 100 and b < 100 for (r,g,b), n in count.items())
            size = list(image.size)
        assert not http.requests and not http.page_clicks, (len(http.requests), http.page_clicks)
        http.fixture_tool = ("read", {"path": str(staged)})
        current(proc, log, "Submit composer", click=True)
        request = wait_for(lambda: http.requests and http.requests[0], proc, "Multimodal request", log)
        user = next(m["content"] for m in reversed(request["messages"]) if m["role"] == "user")
        caption = user if isinstance(user, str) else next(i["text"] for i in user if i["type"] == "text")
        assert str(staged) in caption
        for token in (DRAFT+"\n\n[Browser annotations] Field notes — "+url, "#record", "#map",
                      "Compare both actions", "2. Area ", "Compare the heading and spacing", "#samples",
                      "Check the water samples"):
            assert token in caption, (caption, token)
        second = wait_for(lambda: len(http.requests) > 1 and http.requests[1], proc, "Image read result", log)
        tool_index = next(i for i,m in enumerate(second["messages"]) if m["role"] == "tool")
        uri = next(block["image_url"]["url"] for m in second["messages"][tool_index:]
                   if isinstance(m["content"], list) for block in m["content"] if block.get("type") == "image_url")
        assert uri.startswith("data:image/png;base64,") and base64.b64decode(uri.split(",",1)[1]) == png
        current(proc, log, "Annotate page", click=True)
        editing(proc, log, items=0)
        current(proc, log, "New browser tab", click=True)
        assert ended(proc, log)["url"] == "about:blank"
        current(proc, log, "Browser tab " + str(tab), click=True)
        send(proc, "ANNOTATE_PAGE")
        editing(proc, log, items=0)
        current(proc, log, "Cancel browser annotations", click=True)
        ended(proc, log)
        return {"expandedAnnotationRestoredSplit":True, "viewportLogical": frame["logical"], "nativeFramePixels": frame["editor"]["size"],
                "compositePixels": size, "providerPngSha256": hashlib.sha256(png).hexdigest(),
                "draft": caption.replace(url,"<loopback>/notes").replace(str(staged), "<staged PNG>"), "requestsBeforeSubmit": 0,
                "clicksOnUnderlyingPage": http.page_clicks, "systemAppearance":["light","dark"],
                "ancestorAndGroup": True, "scrolledSecondFrame":True, "tabSwitchAndCancel":True}


def localized_preview(binary, worker, home, http, out):
    project, agent, profile, session = fixture(home, http.server_port)
    prefs = profile / "pi-desktop.json"
    prefs.write_text(json.dumps(dict(json.loads(prefs.read_text()), language="zh")))
    history_text = session.read_text()
    for old, new in (("Project evidence", "海岸观察"), ("Which file contains the project evidence?", "帮我看看这页的标题和按钮。"),
                     ("The file is evidence.txt. It contains PI_NATIVE_FILE_41.", "选中右侧的网页元素，就能把批注和截图一起加到草稿里。")):
        history_text = history_text.replace(old,new)
    session.write_text(history_text)
    url = f"http://127.0.0.1:{http.server_port}/zh-notes"
    screen = home / "window.png"
    env = {"PI_DESKTOP_RUNTIME":str(worker), "PI_DESKTOP_QA_WINDOW_CAPTURE":str(screen)}
    brightness = {}
    with opened(binary, home, project, agent, profile, session, env_overrides=env) as (proc, log):
        app = Native(proc,log,screen)
        current(proc, log, "浏览器", click=True)
        page(proc, log, url, "海岸观察手记", "地址或搜索")
        for mode in ("light","dark"):
            app.theme(mode)
            current(proc, log, "批注网页", click=True)
            a = editing(proc, log)
            surface = a["surface"]
            click_point(proc, surface, (.27,.715))
            editing(proc, log, pending=True)
            send(proc,"TYPE 按钮文案改为“查看样地记录”。")
            current(proc, log,"Browser annotation comment")
            dest = out / f"annotations-zh-{mode}.png"
            app.capture(dest)
            with Image.open(dest) as img:
                brightness[mode] = round(ImageStat.Stat(img.crop((30,8,img.width-30,36)).convert("L")).mean[0],2)
            send(proc,"ESCAPE")
            editing(proc, log, pending=False)
            current(proc,log,"Cancel browser annotations",click=True)
            ended(proc,log)
        assert brightness["light"]-brightness["dark"] > 75, brightness
        current(proc, log, "批注网页", click=True)
        surface = editing(proc, log)["surface"]
        current(proc,log,"Annotation tool arrow",click=True)
        drag(proc,surface,(.18,.32),(.64,.45))
        editing(proc,log,items=0,strokes=1)
        current(proc,log,"Add browser annotations to chat",click=True)
        ended(proc,log)
        staged = wait_for(lambda: next((profile/"clipboard-images").glob("*browser-annotations*.png"),None),
                          proc,"Chinese drawing-only PNG",log)
        assert staged.stat().st_size > 100
        caption = adapter(proc,log)["draft"]
        assert "[浏览器批注]" in caption and "选中区域" in caption, caption
    return {"chromeLuma":brightness,"localizedDrawingOnly":True}


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", type=Path)
    p.add_argument("worker", type=Path)
    p.add_argument("out", type=Path)
    args = p.parse_args()
    out = args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-browser-annotation-") as tmp, server() as http:
        receipt = exercise(args.binary.resolve(), args.worker.resolve(), Path(tmp), http, out)
        receipt["chineseAppearance"] = localized_preview(args.binary.resolve(), args.worker.resolve(), Path(tmp)/"zh", http, out)
    (out/"workflow.json").write_text(json.dumps(receipt, ensure_ascii=False, indent=2)+"\n")
    print("PASS: native page frames, annotations and editable multimodal submission", flush=True)


if __name__ == "__main__":
    main()
