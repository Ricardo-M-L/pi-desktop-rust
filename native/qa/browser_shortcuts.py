"""Exercise page and toolbar keyboard focus in the actual macOS browser and desktop."""
import argparse
import json
import tempfile
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
from pathlib import Path
from threading import Thread
from urllib.parse import parse_qs, urlsplit

from PIL import Image, ImageStat
from adapter_slash import state as adapter
from browser_annotations import Endpoint, PAGE, browser, editing, ended, fixture, page
from paste_resources import send
from review_line_reference import current
from review_multifile_resources import set_window
from review_resources import wait_for
from shell_widths import Shell
from terminal_pointer import Native
from theme_studio import opened


class KeyboardSite(Endpoint):
    def do_GET(self):
        url = urlsplit(self.path)
        if url.path == "/address-load":
            self.server.address_loads.append(parse_qs(url.query)["path"][0])
            self.send_response(204)
            self.end_headers()
            return
        if url.path == "/key":
            self.server.keys.append(parse_qs(url.query))
            self.send_response(204)
            self.end_headers()
            return
        if url.path not in ("/notes", "/survey"):
            return super().do_GET()
        self.server.requests.append(url.path)
        chapter = "海岸观察手记" if url.path == "/notes" else "潮池调查"
        html = PAGE.replace("<title>Field notes</title>", f"<title>{chapter}</title>")
        html = html.replace("<header>Field notes</header>", "<header>北岸 · 田野笔记</header>")
        html = html.replace("Coastal plants", chapter).replace("Observations from the north shore.",
            "shore · 北岸样地记录<br>shore · 退潮后的植物分布")
        html = html.replace("</style>", """@media(prefers-color-scheme:dark){
        body{color:#e2eede}section{background:#20382f}section+section{background:#1c3540;color:#c7e4ed}
        button{background:#29483a;color:#e2eede}} </style>""")
        html += """<script>addEventListener('keydown',e=>fetch('/key?'+new URLSearchParams({
        key:e.key,trusted:e.isTrusted,command:e.metaKey})))</script>"""
        if getattr(self.server,"observe_addresses",False):
            html += """<script>addEventListener('load',()=>fetch('/address-load?'+
                new URLSearchParams({path:location.pathname+location.search})))</script>"""
        data = html.encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


@contextmanager
def server():
    with ThreadingHTTPServer(("127.0.0.1", 0), KeyboardSite) as http:
        http.keys, http.requests, http.frame_sizes, http.page_clicks = [], [], [], 0
        http.address_loads = []
        thread = Thread(target=http.serve_forever, daemon=True)
        thread.start()
        try:
            yield http
        finally:
            http.shutdown()
            thread.join()


# macOS virtual key codes. The production listener reads the OS event's logical characters.
CODES = {"a":0, "s":1, "d":2, "f":3, "h":4, "z":6, "b":11, "w":13, "e":14,
         "r":15, "t":17, "0":29, "=":24, "+":24, "-":27, "o":31, "u":32, "l":37,
         "k":40, "Enter":36, "Escape":53, "F5":96, "Left":123, "Right":124, "Down":125, "Up":126}
CHARS = {"Enter":"\r", "Escape":"\x1b", "F5":"\uf708", "Left":"\uf702", "Right":"\uf703",
         "Down":"\uf701", "Up":"\uf700"}


def press(send_input, name, *, page=False, cmd=False, shift=False, alt=False):
    request = dict(code=CODES[name], text=CHARS.get(name, name), page=page,
                   command=cmd, shift=shift, alt=alt)
    send_input("MAC_BROWSER_KEY "+json.dumps(request))


def exercise(binary, worker, root, site, out):
    project, agent, profile, session = fixture(root, site.server_port)
    config = profile/"pi-desktop.json"
    config.write_text(json.dumps(dict(json.loads(config.read_text()),language="zh",theme="system")))
    session.write_text(session.read_text().replace("Project evidence","海岸观察")
        .replace("Which file contains the project evidence?","帮我在右边的观察笔记里找 shore。")
        .replace("The file is evidence.txt. It contains PI_NATIVE_FILE_41.","按 ⌘F 查找，回车可以跳到下一个匹配。"))
    set_window(profile, {"X":36,"Y":60,"Width":1230,"Height":720})
    screen = root/"window.png"
    env = {"PI_DESKTOP_RUNTIME":str(worker),"PI_DESKTOP_QA_WINDOW_CAPTURE":str(screen)}
    base = f"http://127.0.0.1:{site.server_port}"
    a, b = base+"/notes", base+"/survey"
    result = {}
    with opened(binary,root,project,agent,profile,session,env_overrides=env) as (proc, log):
        def key(name, **kwargs): press(lambda s:send(proc,s), name, **kwargs)
        def see(check, label): return browser(proc,log,check,label)
        def at(url): return see(lambda s:s["url"]==url and s["loaded"] and s["childVisible"],url)
        app = Native(proc,log,screen)
        shell = Shell(proc,log)
        current(proc,log,"浏览器",click=True)
        page(proc,log,a,"海岸观察手记","地址或搜索")
        tab = at(a)["id"]
        key("u",page=True)
        wait_for(lambda:any(k["key"]==["u"] and k["trusted"]==["true"] for k in site.keys),
                 proc,"Ordinary key reached the actual document",log,5)
        zooms = []
        for name, shift, expected in [("+",True,1.1),("=",False,1.25),("-",False,1.1),("0",False,1.)]:
            key(name,cmd=True,shift=shift,page=True)
            s = see(lambda s:s["zoom"]==expected, "Page zoom "+str(expected))
            zooms.append(s["zoom"])
        result["pageZoom"] = zooms
        result["desktopZoom"] = s["hostZoom"]
        appearance = {}
        for mode in ("light","dark"):
            app.theme(mode)
            key("f",cmd=True,page=True)
            see(lambda s:s["findOpen"] and s["findFocused"], "Native page hands focus to Find")
            for ch in "shore": key(ch)
            first = see(lambda s:s["findText"]=="shore" and s["matches"]==[1,2], "Typed query and two matches")
            key("Enter")
            next_match = see(lambda s:s["findFocused"] and s["matches"]==[2,2], "Find next with Enter")
            key("Enter",shift=True)
            prev = see(lambda s:s["findFocused"] and s["matches"]==[1,2], "Find previous with Shift+Enter")
            shot = out/f"find-zh-{mode}.png"
            # The egui framebuffer and the child webview are separate system layers. Hold the
            # real divider to display the application's native WebKit snapshot in that frame.
            x = shell.widths()["right"][0]+3
            y = shell.grab("调整右面板宽度")
            see(lambda s:s["resizePreview"] and not s["childVisible"],"Visible WebKit snapshot")
            app.capture(shot)
            with Image.open(shot) as image:
                colors = {color:n for n,color in image.convert("RGB").getcolors(image.width*image.height)}
                assert colors.get((226,238,221) if mode=="light" else (32,56,47),0)>18000
                luma = ImageStat.Stat(image.convert("L").crop((20,8,image.width-20,36))).mean[0]
            shell.pointer("up",x,y)
            at(a)
            appearance[mode] = dict(chromeLuma=round(luma,2), matches=[x["matches"] for x in (first,next_match,prev)])
            key("f",cmd=True,page=True)
            see(lambda s:s["findFocused"],"Restore keyboard focus after pointer capture")
            key("Escape")
            see(lambda s:not s["findOpen"] and s["matches"] is None, "Dismiss Find")
        assert appearance["light"]["chromeLuma"]-appearance["dark"]["chromeLuma"]>70
        result["systemAppearance"] = appearance
        key("l",cmd=True,page=True)
        see(lambda s:s["addressFocused"], "Focus address from page")
        # The previous full URL must be selected, then replaced by typing.
        send(proc,"TYPE "+b)
        see(lambda s:s["address"]==b,"Replace selected address")
        key("Enter")
        assert at(b)["id"]==tab
        key("Left",alt=True,page=True)
        assert at(a)["id"]==tab
        key("Right",alt=True,page=True)
        assert at(b)["id"]==tab
        counts=[]
        for name, cmd in [("r",True),("F5",False)]:
            before = site.requests.count("/survey")
            key(name,cmd=cmd,page=True)
            wait_for(lambda:site.requests.count("/survey")>before,proc,"Reload with "+name,log,6)
            assert at(b)["id"]==tab
            counts.append(site.requests.count("/survey")-before)
        result["navigation"] = dict(history=["/notes","/survey","/notes","/survey"],reloadRequests=counts)
        key("a",cmd=True,shift=True,page=True)
        editing(proc,log)
        current(proc,log,"批注网页",click=True)
        ended(proc,log)
        key("t",cmd=True,page=True)
        blank = see(lambda s:s["tabs"]==2 and s["url"]=="about:blank" and s["addressFocused"],"Open tab from web content")
        send(proc,"TYPE "+a)
        see(lambda s:s["address"]==a,"New tab address typed")
        key("Enter")
        second = at(a)["id"]
        assert second==blank["id"] and second!=tab
        key("w",cmd=True,page=True)
        see(lambda s:s["tabs"]==1 and s["id"]==tab and s["closedTabs"]>0,"Close browser tab only")
        key("t",cmd=True,shift=True,page=True)
        restored = see(lambda s:s["tabs"]==2 and s["url"]==a and s["loaded"],"Reopen closed URL")
        result["tabs"] = dict(original=tab,new=second,reopened=restored["id"],reopenedPath="/notes")
        # In the toolbar Cmd+K selects the address. In the composer it opens the palette.
        key("l",cmd=True,page=True)
        see(lambda s:s["addressFocused"] and s["addressSelection"]==[0,len(a)],"Address owns the native focus")
        key("Right")
        see(lambda s:s["addressSelection"]==[len(a),len(a)],"Collapse the address selection")
        key("k",cmd=True)
        see(lambda s:s["addressSelection"]==[0,len(a)],"Select the address using the toolbar shortcut")
        send(proc,"TYPE "+b)
        see(lambda s:s["address"]==b and s["addressFocused"],"Toolbar has focus and selects the full URL")
        key("Enter")
        at(b)
        send(proc,"FOCUS_PASTE_FIXTURE")
        send(proc,"TYPE 保留这段草稿")
        adapter(proc,log,draft="保留这段草稿")
        key("t",cmd=True)
        key("f",cmd=True)
        key("z")
        adapter(proc,log,draft="保留这段草稿z")
        see(lambda s:s["tabs"]==2 and not s["findOpen"], "Browser leaves composer shortcuts alone")
        key("b",cmd=True,shift=True,page=True)
        current(proc,log,"地址或搜索",visible=False)
        current(proc,log,"浏览器",click=True)
        assert at(b)["id"]==restored["id"]
        adapter(proc,log,draft="保留这段草稿z")
        result["stageRestoredSameTab"] = True
        result["documentKeys"] = site.keys
        assert all(k["command"]==["false"] for k in site.keys),site.keys
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("binary","worker","output"):
        parser.add_argument(name,type=Path)
    args = parser.parse_args()
    out = args.output.resolve()
    out.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-browser-keys-") as tmp, server() as site:
        data = exercise(args.binary.resolve(),args.worker.resolve(),Path(tmp),site,out)
    (out/"workflow.json").write_text(json.dumps(data,indent=2,ensure_ascii=False)+"\n")
    print("PASS: real WKWebView and AppKit keyboard routing, Find, tabs, navigation and composer focus")


if __name__ == "__main__":
    main()
