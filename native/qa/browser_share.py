"""Exercise all four manual browser-to-composer actions in a real, isolated macOS window."""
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
from browser_annotations import browser, expand, fixture, split_again
from paste_resources import send
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import ScriptedModel
from terminal_pointer import Native
from theme_studio import opened

TITLE = "North shore survey"
QUOTE = "潮间带样地\nNorth shore transect"
BODY = "Measurements at low tide."
PAPER = (226,238,221)
HTML = """<!doctype html><meta charset="utf-8"><title>North shore survey</title>
<style>*{box-sizing:border-box}html,body{margin:0;min-height:100%;background:#e2eedd;color:#254537;font:16px -apple-system,sans-serif}
header,main,footer{margin:0 8%}header{padding:7% 0 12px;border-bottom:1px solid #93ad98;font-weight:600}
h1{font:42px/1.1 Georgia,serif;margin:9% 0 24px}pre{font:16px/1.6 -apple-system,sans-serif;white-space:pre-wrap}
footer{margin-top:70vh}#hidden{display:none}</style>
<header>Field notes</header><main><h1>North shore survey</h1><p>Measurements at low tide.</p>
<pre id="quote">潮间带样地
North shore transect</pre><span id="hidden">HIDDEN_FIXTURE</span></main><footer>FOOTER_FIXTURE</footer>
<script>
const mode = location.pathname.slice(1)
function reportSize(){fetch('/size?'+new URLSearchParams({w:innerWidth,h:innerHeight}))}
addEventListener('resize',reportSize);addEventListener('load',reportSize)
if (mode === 'long') document.querySelector('main').textContent = '水'.repeat(59999) + '🌊' + 'end'
if (mode === 'notes') {
  console.log('IGNORE_FIXTURE_INFO')
  console.warn('Water warning')
  console.error('Sample error')
  fetch('/failed-fetch',{method:'POST'}).then(() => {
    const xhr = new XMLHttpRequest()
    xhr.open('GET','/missing-xhr')
    xhr.addEventListener('loadend',() => {
      const range = document.createRange()
      range.selectNodeContents(document.querySelector('#quote'))
      const selection = getSelection(); selection.removeAllRanges(); selection.addRange(range)
      fetch('/ready?selection='+encodeURIComponent(String(selection)))
    })
    xhr.send()
  })
}
if (mode === 'nested') {
  const child=document.createElement('iframe');child.src='http://localhost:'+location.port+'/child';document.body.append(child)
}
if (mode === 'child') {console.warn('Frame-only warning');fetch('/frame-done')}
if (mode === 'zh') {
  ;(async () => {
    for (const phase of ['mutate', 'scroll']) {
      if (!(await fetch('/preview-wait/' + phase)).ok) return
      if (phase === 'mutate') {
        document.body.style.backgroundColor = '#cba879'
        const footer = document.querySelector('footer')
        footer.style.cssText = 'margin:100vh 0 0;height:110vh;background:#767bb4'
        document.querySelector('h1').textContent = '潮位已更新'
      } else {
        window.scrollTo(0, document.documentElement.scrollHeight)
      }
      const bodyHeight = document.body.getBoundingClientRect().height
      await fetch('/preview-done/' + phase + '?' + new URLSearchParams({y:scrollY,height:bodyHeight}))
    }
  })()
}
if (mode === 'notices') {
  for(let i=0;i<38;i++) console.warn('Station '+String(i).padStart(2,'0'))
}
</script>"""


class Site(ScriptedModel):
    def response(self,status,body=b"",mime="text/plain"):
        self.send_response(status)
        self.send_header("Content-Type",mime)
        self.send_header("Content-Length",str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        path = urlsplit(self.path).path
        if path == "/size":
            query = parse_qs(urlsplit(self.path).query)
            self.server.frame_sizes.append((int(query["w"][0]),int(query["h"][0])))
            self.response(204)
        elif path.startswith("/preview-wait/") or path.startswith("/preview-done/"):
            group, phase = path.strip("/").split("/")
            print(f"Preview fixture {group} {phase}",flush=True)
            if phase not in self.server.preview_go:
                self.response(404)
            elif group == "preview-wait":
                self.response(204 if self.server.preview_go[phase].wait(75) else 408)
            else:
                self.server.preview_scroll[phase]=int(float(parse_qs(urlsplit(self.path).query)["y"][0]))
                self.server.preview_done[phase].set()
                self.response(204)
        elif path == "/frame-done":
            self.server.frame_done=True
            self.response(204)
        elif path == "/missing-xhr":
            self.response(404)
        elif path == "/ready":
            self.server.ready = True
            self.response(204)
        elif path == "/favicon.ico":
            self.response(204)
        else:
            self.server.documents.append(path)
            html=HTML
            if path == "/zh":
                for en,zh in ((TITLE,"北岸潮间带"),("Field notes","海岸观察手记"),(BODY,"退潮后的样地观测记录。")):
                    html=html.replace(en,zh)
                html=html.replace("</style>","@media(prefers-color-scheme:dark){html,body{background:#20382f;color:#e2eede}} </style>")
            self.response(200,html.encode(),"text/html; charset=utf-8")

    def do_POST(self):
        if self.path == "/failed-fetch":
            self.response(503)
        else:
            super().do_POST()


@contextmanager
def serve():
    with ThreadingHTTPServer(("127.0.0.1",0),Site) as server:
        server.requests=[]
        server.ready=False
        server.frame_done=False
        server.preview_scroll={}
        server.frame_sizes=[]
        server.documents=[]
        server.preview_go={phase: threading.Event() for phase in ("mutate","scroll")}
        server.preview_done={phase: threading.Event() for phase in server.preview_go}
        server.seen,server.laid_out=[],set()
        task=threading.Thread(target=server.serve_forever,daemon=True)
        task.start()
        try: yield server
        finally:
            for signal in server.preview_go.values(): signal.set()
            server.shutdown()
            task.join()


def navigate(proc,log,url,address="Address or search",title=TITLE):
    current(proc,log,address,click=True)
    for cmd in ("SELECT_ALL","TYPE "+url,"ENTER"):
        send(proc,cmd)
    return browser(proc,log,lambda s:s["loaded"] and s["title"]==title and s["url"]==url,"Web page")


def draft(proc,log,check):
    offset=log.stat().st_size
    def value():
        send(proc,"ADAPTER_STATUS")
        with log.open("rb") as f:
            f.seek(offset)
            for row in reversed(f.read().splitlines()):
                if row.startswith(b"PI_ADAPTER "):
                    data=json.loads(row[len(b"PI_ADAPTER "):])
                    if check(data): return data
        return None
    return wait_for(value,proc,"Browser attachment in composer",log,12)


def share(proc,log,label,menu="Send to chat"):
    current(proc,log,menu,click=True)
    current(proc,log,label,click=True)


def hashed(data):
    return hashlib.sha256(data).hexdigest()


def run(binary,worker,home,server,out):
    project,agent,profile,session=fixture(home,server.server_port)
    base=f"http://127.0.0.1:{server.server_port}"
    url=base+"/notes"
    png=home/"window.png"
    env={"PI_DESKTOP_RUNTIME":str(worker),"PI_DESKTOP_QA_WINDOW_CAPTURE":str(png)}
    with opened(binary,home,project,agent,profile,session,env_overrides=env) as (proc,log):
        send(proc,"FOCUS_PASTE_FIXTURE")
        send(proc,"TYPE Keep this draft.")
        adapter(proc,log,draft="Keep this draft.")
        current(proc,log,"Browser",click=True)
        split=navigate(proc,log,url)
        wait_for(lambda:server.ready,proc,"Document selection and failed network requests",log)
        full=expand(proc,log,split)
        current(proc,log,"Submit composer",visible=False)
        share(proc,log,"Selected text")
        quote=draft(proc,log,lambda v:v.get("draft","").endswith("> 潮间带样地\n> North shore transect"))["draft"]
        split_again(proc,log,split)
        current(proc,log,"Submit composer")
        assert quote.startswith("Keep this draft.\n\nPage: "+TITLE+" ("+url+")"),quote
        share(proc,log,"Page content")
        directory=profile/"clipboard-images"
        md=wait_for(lambda:next(directory.glob("pi-clipboard-browser-page-*.md"),None),proc,"Readable Markdown",log)
        body=md.read_text()
        assert body.startswith("# "+TITLE+"\n\nSource: "+url+"\n\n") and BODY in body
        assert "HIDDEN_FIXTURE" not in body and "FOOTER_FIXTURE" not in body and "Field notes" not in body
        expand(proc,log,split)
        share(proc,log,"Screenshot")
        split_again(proc,log,split)
        jpg=wait_for(lambda:next(directory.glob("pi-clipboard-browser-screenshot-*.jpg"),None),proc,"Page JPEG",log)
        image_bytes=jpg.read_bytes()
        with Image.open(jpg) as img:
            assert img.format=="JPEG"
            size=list(img.size)
            assert min(size)>220
            assert any(abs(w-size[0]/scale)<3 and abs(h-size[1]/scale)<3 and
                       w>split["panelRect"][2]+140 for w,h in server.frame_sizes for scale in (1,2)),(size,server.frame_sizes,split)
            r,g,b=img.convert("RGB").getpixel((3,3))
            assert max(abs(v-e) for v,e in zip((r,g,b),PAPER))<4,(r,g,b)
        assert server.documents.count("/notes")==1,server.documents
        share(proc,log,"Console & network errors")
        caption=draft(proc,log,lambda v:"[Browser logs]" in v.get("draft",""))["draft"]
        for token in ("warning: Water warning","error: Sample error","network: POST 503 "+base+"/failed-fetch",
                      "network: GET 404 "+base+"/missing-xhr"):
            assert token in caption,(token,caption)
        assert "IGNORE_FIXTURE_INFO" not in caption and len(server.requests)==0
        server.fixture_tools=[("read",{"path":str(md)}),("read",{"path":str(jpg)})]
        current(proc,log,"Submit composer",click=True)
        second=wait_for(lambda:len(server.requests)>1 and server.requests[1],proc,"Worker read both attachments",log)
        first=server.requests[0]["messages"]
        user=next(m["content"] for m in reversed(first) if m["role"]=="user")
        text=user if isinstance(user,str) else "".join(v["text"] for v in user if v.get("type")=="text")
        assert caption in text and str(md) in text and str(jpg) in text
        messages=second["messages"];i=next(i for i,m in enumerate(messages) if m["role"]=="tool")
        blocks=[part for m in messages[i:] for part in
                (m["content"] if isinstance(m["content"],list) else [{"type":"text","text":m["content"]}])]
        assert any(BODY in b.get("text","") for b in blocks)
        uri=next(b["image_url"]["url"] for b in blocks if b.get("type")=="image_url")
        assert uri.startswith("data:image/jpeg;base64,") and base64.b64decode(uri.split(",",1)[1])==image_bytes
        empty_split=navigate(proc,log,base+"/empty")
        expand(proc,log,empty_split)
        share(proc,log,"Selected text")
        adapter(proc,log,notice="Nothing is selected on the page",draft="")
        browser(proc,log,lambda s:s["expanded"],"Empty selection keeps the full browser")
        current(proc,log,"Return to split view",click=True)
        split_again(proc,log,empty_split)
        share(proc,log,"Console & network errors")
        empty=f"[Browser logs] {base}/empty: no errors or warnings"
        adapter(proc,log,draft=empty)
        navigate(proc,log,base+"/notices")
        share(proc,log,"Console & network errors")
        recent=draft(proc,log,lambda d:"Station 37" in d.get("draft",""))["draft"]
        last=recent.split("[Browser logs]")[-1].splitlines()[1:]
        assert len(last)==30 and "Station 08" in last[0] and "Station 37" in last[-1],last
        navigate(proc,log,base+"/long")
        share(proc,log,"Page content")
        long=wait_for(lambda:next((p for p in directory.glob("*.md") if p!=md),None),proc,"Capped page text",log)
        long_text=long.read_text()
        assert long_text==f"# {TITLE}\n\nSource: {base}/long (truncated)\n\n"+"水"*59999
        navigate(proc,log,base+"/nested")
        wait_for(lambda:server.frame_done,proc,"Cross-origin frame document",log)
        share(proc,log,"Console & network errors")
        draft(proc,log,lambda v:"Frame-only warning" in v.get("draft",""))
        nested=browser(proc,log)
        expand(proc,log,nested)
        current(proc,log,"Browser",click=True)
        current(proc,log,"Submit composer")
        current(proc,log,"Expand browser over chat",visible=False)
        current(proc,log,"Browser",click=True)
        back=split_again(proc,log,nested)
        assert back["url"]==base+"/nested" and server.documents.count("/nested")==1
        (out/"viewport.jpg").write_bytes(image_bytes)
        return {"draft":caption.replace(base,"<loopback>"),"jpegPixelSize":size,
                "jpegSha256InWorker":hashed(image_bytes),"markdownSha256":hashed(md.read_bytes()),
                "markdownMainOnly":True,"noRequestBeforeExplicitSend":True,"emptySelectionPreservedDraft":True,
                "topDocumentNavigationClearedLogs":True,"recentProblems":len(last),
                "splitAndExpandedWidths":[split["panelRect"][2],full["panelRect"][2]],
                "mainDocumentLoadsAcrossResizes":server.documents.count("/notes"),"collapseAndReopenKeptTab":True,
                "shareRestoredOriginalSplit":True,"emptySelectionKeptFullView":True,"fullViewportScreenshot":True,
                "longPageUtf16UnitsSaved":59999,"crossOriginFrameWarning":True,"multilineSelection":QUOTE}


def chinese_menu(binary,worker,home,server,out):
    project,agent,profile,session=fixture(home,server.server_port)
    prefs=profile/"pi-desktop.json"
    prefs.write_text(json.dumps(dict(json.loads(prefs.read_text()),language="zh")))
    session.write_text(session.read_text().replace("Project evidence","海岸观察").replace(
        "Which file contains the project evidence?","把网页里的样地记录加入这次讨论。").replace(
        "The file is evidence.txt. It contains PI_NATIVE_FILE_41.","可以在右侧浏览器选择页面正文，或仅引用选中的段落。"))
    screen=home/"window.png"
    env={"PI_DESKTOP_RUNTIME":str(worker),"PI_DESKTOP_QA_WINDOW_CAPTURE":str(screen)}
    luma={}
    with opened(binary,home,project,agent,profile,session,env_overrides=env) as (proc,log):
        app=Native(proc,log,screen)
        current(proc,log,"浏览器",click=True)
        navigate(proc,log,f"http://127.0.0.1:{server.server_port}/zh","地址或搜索","北岸潮间带")
        def open_menu():
            current(proc,log,"发送到对话",click=True)
            current(proc,log,"页面内容")
            return browser(proc,log,lambda v:v.get("menuPreview"),"Page behind the share menu")

        def close_menu():
            send(proc,"ESCAPE")
            current(proc,log,"页面内容",visible=False)

        split=browser(proc,log)
        for mode in ("light","dark"):
            app.theme(mode)
            state=open_menu()
            dest=out/f"share-zh-{mode}.png"
            app.capture(dest)
            with Image.open(dest) as picture:
                img=picture.convert("RGB")
                count={color:n for n,color in img.getcolors(img.width*img.height)}
                expected=PAPER if mode=="light" else (32,56,47)
                assert count.get(expected,0)>12000,(mode,sorted(count.items(),key=lambda kv:-kv[1])[:8])
                luma[mode]=round(ImageStat.Stat(img.crop((20,7,img.width-20,36)).convert("L")).mean[0],2)
            close_menu()
            since=len(server.frame_sizes)
            expand(proc,log,split,"展开浏览器到聊天区")
            wait_for(lambda:any(w>split["panelRect"][2]+140 for w,h in server.frame_sizes[since:]),proc,"Wide CSS viewport",log)
            current(proc,log,"返回分栏视图")
            # Capture the actual child page behind its toolbar.
            open_menu()
            app.capture(out/f"stage-zh-{mode}.png")
            close_menu()
            current(proc,log,"返回分栏视图",click=True)
            split_again(proc,log,split)
            state=open_menu()
            close_menu()
        stable=open_menu()
        assert stable["menuPreviewCaptures"]==state["menuPreviewCaptures"],(stable,state)
        close_menu()
        captures={"unchanged":stable["menuPreviewCaptures"]}
        for phase, color in (("mutate",(203,168,121)),("scroll",(118,123,180))):
            server.preview_go[phase].set()
            wait_for(server.preview_done[phase].is_set,proc,"Page " + phase,log)
            browser(proc,log,lambda v:v["pageVisualRevision"]>stable["pageVisualRevision"],"Cache invalidation")
            state=open_menu()
            assert state["menuPreviewCaptures"]==stable["menuPreviewCaptures"]+1,(stable,state)
            shot=home/f"{phase}.png"
            app.capture(shot)
            with Image.open(shot) as picture:
                img=picture.convert("RGB")
                count={c:n for n,c in img.getcolors(img.width*img.height)}
                assert count.get(color,0)>12000,(phase,sorted(count.items(),key=lambda kv:-kv[1])[:8])
            captures[phase]=state["menuPreviewCaptures"]
            stable=state
            close_menu()
        assert server.preview_scroll["scroll"]>server.preview_scroll["mutate"],server.preview_scroll
        assert luma["light"]-luma["dark"]>75,luma
    return luma,captures


def main():
    p=argparse.ArgumentParser(description=__doc__)
    for name in ("binary","worker","out"):p.add_argument(name,type=Path)
    args=p.parse_args()
    out=args.out.resolve();out.mkdir(parents=True,exist_ok=True)
    with serve() as server,tempfile.TemporaryDirectory(prefix="pi-browser-share-") as tmp:
        result=run(args.binary.resolve(),args.worker.resolve(),Path(tmp),server,out)
        result["chineseMenuChromeLuma"],result["previewCaptures"]=chinese_menu(args.binary.resolve(),args.worker.resolve(),Path(tmp)/"zh",server,out)
    (out/"handoff.json").write_text(json.dumps(result,ensure_ascii=False,indent=2)+"\n")
    print("PASS: all four browser actions and real SDK attachment reads",flush=True)


if __name__=="__main__":main()
