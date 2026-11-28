"""Run a workspace HTML file through the native preview, source toggle and expanded layout."""
import argparse
import http.server
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import threading
import time

from rpc_turn import fixture_env, seed

ROOT = Path(__file__).resolve().parents[2]


class Probe(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        self.server.requests.append(self.path)
        self.send_response(204)
        self.send_header("Access-Control-Allow-Origin", "*")
        self.end_headers()

    def log_message(self, *args):
        pass


def run(binary, root, server):
    agent, project, profile = seed(root, 1)
    page = project / "animated.html"
    target = json.dumps(f"http://127.0.0.1:{server.server_port}/preview-check")
    sibling = json.dumps((project / "evidence.txt").as_uri())
    # The completion script lies beyond the normal 280 KiB text prefix.
    page.write_text("<!doctype html><!--" + "x" * (300 * 1024) + "-->" + """
        <main id="drawing" style="width:96px;height:60px">Waiting</main>
        <script>
        (async () => {
          const fail = reason => parent.postMessage('pi-qa-preview-' + reason, '*');
          if (window.origin !== 'null') return fail('origin');
          if (window.ipc || window.electronAPI || window.webkit?.messageHandlers?.ipc) return fail('bridge');
          let isolated = false;
          try { void parent.document.title } catch (e) { isolated = e.name === 'SecurityError' }
          if (!isolated) return fail('isolation');
          for (const resource of [PROBE, SIBLING]) {
            let blocked = false;
            try { await fetch(resource) } catch (_) { blocked = true }
            if (!blocked) return fail('connection');
          }
          const link = document.createElement('a');
          link.target = '_top';
          link.href = PROBE;
          link.click();
          const drawing = document.querySelector('#drawing');
          drawing.textContent = 'Animation ready';
          drawing.style.background = 'rgb(17, 151, 73)';
          // WebKit can suspend rAF for an occluded automation window.
          await new Promise(resolve => setTimeout(resolve, 120));
          if (drawing.getBoundingClientRect().width !== 96 ||
              getComputedStyle(drawing).backgroundColor !== 'rgb(17, 151, 73)') return fail('layout');
          parent.postMessage('pi-qa-preview-drawn', '*');
          setTimeout(() => window.dispatchEvent(new KeyboardEvent('keydown', {key:'Escape'})), 2200);
        })()
        </script>
        """.replace("PROBE", target).replace("SIBLING", sibling), encoding="utf-8")

    log_path = root / "application.log"
    with log_path.open("w") as log:
        process = subprocess.Popen(
            [binary, "--project", project, "--data-dir", profile, "--agent-dir", agent],
            cwd=project, env={**fixture_env(agent), "HOME": str(root), "PI_DESKTOP_QA_INPUT": "1"},
            stdin=subprocess.PIPE, stdout=log, stderr=log, text=True, start_new_session=True,
        )

        def send(text):
            process.stdin.write(text + "\n")
            process.stdin.flush()

        def wait(marker, *, after=0, probe=None):
            end = time.monotonic() + 16
            while time.monotonic() < end and process.poll() is None:
                if probe:
                    send(probe)
                data = log_path.read_text(errors="replace")
                if marker in data[after:]:
                    return
                time.sleep(.08)
            raise RuntimeError(f"Missing {marker}. Exit {process.poll()}. {log_path.read_text(errors='replace')[-2800:]}")

        def click(label):
            offset = len(log_path.read_text(errors="replace"))
            wait("PI_TARGET " + label + " ", after=offset, probe="TARGET " + label)
            send("CLICK " + label)

        try:
            click("Workspace files")
            click("File animated.html")
            wait("PI_TARGET Source ", probe="TARGET Source")
            wait("PI_FILE_PREVIEW_DRAWN")
            click("Expand preview")
            wait("PI_FILE_PREVIEW_EXPANDED true")
            wait("PI_FILE_PREVIEW_COLLAPSED")
            click("Source")
            wait("PI_FILE_PREVIEW_CLOSED")
            offset = len(log_path.read_text(errors="replace"))
            click("Source")
            wait("PI_FILE_PREVIEW_DRAWN", after=offset)
            assert not server.requests, server.requests
            assert log_path.read_text().count("PI_FILE_PREVIEW_DOCUMENT") == 2
            print("PASS: native webview rendered a scripted 300 KiB project document in an opaque origin, "
                  "isolated workspace files and host APIs, blocked the local connection and top navigation, "
                  "expanded, collapsed on iframe Escape and restored preview from source")
        finally:
            if process.poll() is None:
                os.killpg(process.pid, signal.SIGTERM)
            process.wait(timeout=8)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", type=Path, default=ROOT / "target/release/pi-desktop-html-qa")
    args = parser.parse_args()
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Probe) as server:
        server.requests = []
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="pi-html-preview-") as root:
                run(args.binary.resolve(), Path(root).resolve(), server)
        finally:
            server.shutdown()
            thread.join(timeout=5)


if __name__ == "__main__":
    main()
