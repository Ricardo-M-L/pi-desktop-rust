"""Exercise offline Canvas JSX/TSX in a real macOS WebView, including script-disabled HTML."""
import argparse
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import threading

from paste_resources import send
from review_resources import wait_for
from resources import window
from rpc_turn import fixture_env, seed


class Probe(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.requests.append(self.path)
        self.send_response(204)
        self.end_headers()

    def log_message(self, *args):
        pass


SOURCE = """
import { useEffect, useState } from 'react'
import { Badge } from './parts'
import { Sparkles } from 'lucide-react'
import { clsx } from 'clsx'
import { twMerge } from 'tailwind-merge'
const signal = (event: string) => parent.postMessage('pi-qa-preview-' + event, '*')
export default function App() {
  const [n,setN] = useState<number>(0)
  useEffect(() => {
    const btn = document.querySelector('button')!
    if (n === 0) { btn.click(); return }
    ;(async () => {
      if (btn.textContent !== 'count 1') return signal('state')
      if (document.querySelector('svg[data-lucide=Sparkles] path') == null) return signal('icon')
      const style = getComputedStyle(btn)
      if (style.paddingLeft !== '24px' || style.backgroundColor !== 'rgb(26, 43, 60)') return signal('styles')
      if (getComputedStyle(document.querySelector('main')!).gridTemplateColumns.split(' ')[0] !== '120px') return signal('grid')
      if (window.origin !== 'null' || window.ipc || window.electronAPI) return signal('origin')
      try { await fetch(PROBE); return signal('network') } catch (_) {}
      const img = new Image()
      img.onerror = () => signal('interactive')
      img.onload = () => signal('network')
      img.src = PROBE
    })().catch(() => signal('failed'))
  }, [n])
  return <main className="grid grid-cols-[120px_1fr]">
    <button className={twMerge(clsx('p-2', 'p-6', 'bg-[#1a2b3c]'))} onClick={() => setN(k => k+1)}>
      <Sparkles size={20}/><Badge n={n}/>
    </button>
  </main>
}"""


def check(binary, root, server, active):
    agent, project, profile = seed(root, server.server_port)
    if active:
        (project / "App.tsx").write_text(SOURCE.replace("PROBE", json.dumps(f"http://127.0.0.1:{server.server_port}/offline")))
        payload = {"filePath": "App.tsx", "files": {"parts/index.ts": "export {Badge} from './Badge.jsx'",
            "parts/Badge.jsx": "export function Badge({n}){ return <span>count {n}</span> }"}}
    else:
        payload = {"allowScripts": False, "html": """<main style="position:fixed;inset:0;background:#08aa52">STATIC_CANVAS_USER_TEXT</main>
            <script>document.querySelector('main').textContent='CHANGED';parent.postMessage('pi-qa-preview-executed','*')</script>"""}
    surface = {"id": "qa-prototype", "title": "Prototype", "kind": "html", "source": "agent", "pinned": True,
               "createdAt": 1, "updatedAt": 1, "sessionFile": None, "payload": payload}
    (profile / "native-canvas-state.json").write_text(json.dumps({"surfaces": [surface], "activeSurfaceId": surface["id"]}))
    log = root / "app.log"
    with log.open("w") as output:
        proc = subprocess.Popen([binary, "--project", project, "--agent-dir", agent, "--data-dir", profile],
            env={**fixture_env(agent), "HOME": str(root), "PI_DESKTOP_QA_INPUT": "1", **({} if active else {"PI_DESKTOP_QA_PREVIEW_FIND":"STATIC_CANVAS_USER_TEXT"})},
            cwd=project, stdin=subprocess.PIPE, stdout=output, stderr=output, text=True, start_new_session=True)
        try:
            wait_for(lambda: window(proc.pid), proc, "No native window", log)
            def marker(text):
                send(proc, "TARGET Open Canvas")
                return text in log.read_text()
            wait_for(lambda: marker("PI_TARGET Open Canvas "), proc, "Missing Canvas launcher", log)
            send(proc, "CLICK Open Canvas")
            wait_for(lambda: marker("PI_FILE_PREVIEW_DOCUMENT"), proc, "No sandbox document", log)
            if active:
                wait_for(lambda: "PI_FILE_PREVIEW_INTERACTIVE" in log.read_text(), proc, "React DOM assertions failed", log, 12)
            else:
                wait_for(lambda: marker("PI_FILE_PREVIEW_MATCHED_TEXT"), proc, "WKWebView could not find the original static text", log)
                assert "PI_FILE_PREVIEW_EXECUTED" not in log.read_text()
            assert not server.requests, server.requests
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid, signal.SIGTERM)
                proc.wait(timeout=8)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    args = parser.parse_args()
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Probe) as server:
        server.requests = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        for active in [True, False]:
            with tempfile.TemporaryDirectory(prefix="pi-canvas-prototype-") as temporary:
                check(args.binary.resolve(), Path(temporary).resolve(), server, active)
        server.shutdown()
    print("PASS: WKWebView rendered a watched TSX file and nested JSX modules, updated state on a DOM click, "
          "painted Tailwind styles and a Lucide icon, denied network access, and kept disabled HTML static.")
