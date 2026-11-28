"""Use a disposable profile, a real WebView, local HTTP and an isolated aria2 executable."""
import argparse
import hashlib
import http.server
import json
from pathlib import Path
import tempfile
import threading
import time
from urllib.parse import urlsplit, parse_qs
from models_resources import target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened
from right_panel_preferences import settings as enter_settings, state as panel_state

BODY = b"Pi browser preferences fixture only.\n" * 4096
RANGED = BODY * 48


class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        p = urlsplit(self.path)
        self.server.routes.append(self.path)
        if p.path.startswith("/download/"):
            key = p.path.rsplit("/", 1)[-1]
            via = "aria2" if "aria2/" in self.headers.get("User-Agent","").lower() else "webview"
            cookie = "fixture_present=yes" in self.headers.get("Cookie","")
            self.server.requests.append((key,via,cookie))
            if key == "session.bin" and not cookie:
                self.send_error(403)
                return
            if key == "fallback.bin" and via == "aria2":
                self.send_error(404)
                return
            content = RANGED if key == "external.bin" else BODY
            first,last=0,len(content)-1
            header=self.headers.get("Range")
            if header and header.startswith("bytes="):
                left,right=header[6:].split("-",1)
                first=int(left);last=min(int(right) if right else last,last)
                self.send_response(206)
                self.send_header("Content-Range",f"bytes {first}-{last}/{len(content)}")
                if via=="aria2":self.server.ranges.append([first,last])
            else:self.send_response(200)
            self.send_header("Accept-Ranges","bytes")
            self.send_header("Content-Disposition",'attachment; filename="' + key + '"')
            self.send_header("Content-Type","application/octet-stream")
            body=memoryview(content)[first:last+1]
        elif p.path == "/observation":
            self.server.observed.append(parse_qs(p.query))
            self.send_response(204); self.end_headers()
            return
        else:
            self.send_response(200)
            self.send_header("Content-Type","text/html; charset=utf-8")
            if p.path == "/login":
                self.send_header("Set-Cookie","fixture_present=yes; Path=/; SameSite=Lax; Max-Age=3600")
            code = "localStorage.setItem('fixture','yes');" if p.path == "/login" else ""
            token=parse_qs(p.query).get("n",["init"])[0]
            body = ('<title>Settings fixture</title><script>' + code +
                    "fetch('/observation?'+ new URLSearchParams({n:" + json.dumps(token) +
                    ",stored:localStorage.getItem('fixture')||'empty',cookie:document.cookie.includes('fixture_present=yes')}));</script>").encode()
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        try:
            if p.path=="/download/external.bin" and "aria2/" in self.headers.get("User-Agent","").lower():
                for off in range(0,len(body),65536):
                    self.wfile.write(body[off:off+65536]);time.sleep(.015)
            else:self.wfile.write(body)
        except (BrokenPipeError, ConnectionResetError):
            pass


def run(binary, aria2):
    server=http.server.ThreadingHTTPServer(("127.0.0.1",0),Fixture)
    server.requests=[];server.observed=[];server.routes=[];server.ranges=[]
    threading.Thread(target=server.serve_forever,daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-browser-settings-") as tmp:
            home=Path(tmp).resolve()
            agent,project,profile=seed(home,server.server_port)
            config=profile/"pi-desktop.json"
            saved=json.loads(config.read_text())
            saved.update(browserAria2Path=str(aria2),browserDownloadConnections=2)
            config.write_text(json.dumps(saved))
            base=f"http://127.0.0.1:{server.server_port}"
            args=(binary,home,project,agent,profile,None)
            def settings(proc,log):
                enter_settings(proc,log)
                panel_state(proc,log,lambda s:s.get("draft") is not None,"Right panel settings did not open")
            def click(label):
                target(proc,log,label,click=True)
            def browser():
                layout=panel_state(proc,log,lambda s:True,"Read dock visibility")
                if not layout["dockShown"]:
                    click("Browser")
                target(proc,log,"Address or search")
            def close_settings():
                send(proc,"ESCAPE")
                panel_state(proc,log,lambda s:s["draft"] is None,"Settings did not close")
            def go(path):
                # A system WebView can reclaim focus on the first frame after an overlay closes.
                before=len(server.routes)
                for attempt in range(3):
                    click("Address or search");send(proc,"SELECT_ALL");send(proc,"TYPE "+base+path);send(proc,"ENTER")
                    until=time.monotonic()+1.4
                    while time.monotonic()<until:
                        if path in server.routes[before:]: return
                        time.sleep(.06)
                raise AssertionError("No WebView request for "+path+"; last routes "+str(server.routes[-5:]))

            def observe(label,stored,cookie):
                try:
                    wait_for(lambda:any(r=={"n":[label],"stored":[stored],"cookie":[cookie]} for r in server.observed),proc,
                             "WebView storage probe "+label,log,12)
                except RuntimeError as error:
                    raise AssertionError(f"{error}; fixture observations: {server.observed}") from None
            def download(name):
                go("/download/"+name)
                path=home/"Downloads/pi-browser"/name
                contents=RANGED if name=="external.bin" else BODY
                wait_for(lambda:path.is_file() and path.stat().st_size==len(contents) and path.read_bytes()==contents,proc,"Published "+name,log,22)
            def setting_value(key,value):
                return wait_for(lambda:json.loads(config.read_text()).get(key)==value,proc,"Settings persistence: "+key,log,8)
            with opened(*args) as (proc,log):
                settings(proc,log)
                click("Browser choice browserSearchEngine")
                click("Browser choice browserSearchEngine duckduckgo")
                setting_value("browserSearchEngine","duckduckgo")
                click("Browser choice browserDownloader");click("Browser choice browserDownloader electron")
                setting_value("browserDownloader","electron")
                close_settings();browser()
                go("/home?n=initial");observe("initial","empty","false")
                download("built-in.bin")
                settings(proc,log)
                click("Browser choice browserDownloader");click("Browser choice browserDownloader auto")
                setting_value("browserDownloader","auto")
                close_settings()
                download("external.bin");download("fallback.bin")
                go("/login?n=signed");observe("signed","yes","true")
                download("session.bin")
                settings(proc,log);click("Browser clear data");click("Browser cancel clear");close_settings()
                go("/home?n=cancelled");observe("cancelled","yes","true")
            with opened(*args) as (proc,log):
                # Clear the persisted store without rebuilding or opening its previous tab.
                settings(proc,log);click("Browser clear data");click("Browser confirm clear")
                wait_for(lambda:'PI_BROWSER_CLEAR {"submitted":true}' in log.read_text(errors="replace"),proc,"WebView accepted clear request",log,12)
                time.sleep(.4);close_settings();browser()
                go("/home?n=cleared");observe("cleared","empty","false")
                settings(proc,log);click("Browser reset aria2");setting_value("browserAria2Path","")
            assert any(first>0 for first,last in server.ranges),server.ranges
            got=server.requests
            assert ("external.bin","aria2",False) in got, got
            assert not any(v=="aria2" for n,v,_ in got if n in ["built-in.bin","session.bin"]), got
            assert ("session.bin","webview",True) in got,got
            assert ("fallback.bin","aria2",False) in got and sum(n=="fallback.bin" and v=="webview" for n,v,_ in got)>=2,got
            return {"downloadRequests":got,"downloadBytes":len(BODY),"downloadSha256":hashlib.sha256(BODY).hexdigest(),
                    "rangedBytes":len(RANGED),"rangedSha256":hashlib.sha256(RANGED).hexdigest(),"aria2Ranges":server.ranges,"settingsPersistence":True,"stored":server.observed,"aria2Provided":True}
    finally:
        server.shutdown();server.server_close()


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__);parser.add_argument("binary",type=Path);parser.add_argument("aria2",type=Path)
    args=parser.parse_args();print(json.dumps(run(args.binary.resolve(),args.aria2.resolve()),indent=2))
