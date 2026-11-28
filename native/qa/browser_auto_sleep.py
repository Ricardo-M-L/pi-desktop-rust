"""Exercise native idle deadlines, real media and downloads with a controlled monotonic clock."""

import argparse
import http.server
import io
import json
import platform
import tempfile
import threading
import wave
from pathlib import Path
from browser_auto_sleep_wall import Page
from download_history import PAYLOAD
from models_resources import target
from paste_resources import file_digest, send
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


class Site(Page):
    def do_GET(self):
        if self.path == "/media":
            self.respond(
                "text/html",
                b"""<!doctype html><title>media</title><audio loop id="player" src="/silence.wav"></audio><script>
player.addEventListener('playing',async()=>{await fetch('/playing');await fetch('/release-media');player.pause();await fetch('/paused')},{once:true});
player.play().catch(()=>fetch('/media-failed'));
</script>""",
            )
            return
        if self.path in ("/playing", "/paused", "/media-failed"):
            self.server.media.append(self.path)
            self.respond("text/plain", b"ok")
            return
        if self.path == "/release-media":
            self.server.stop_media.wait(40)
            self.respond("text/plain", b"ok")
            return
        if self.path == "/silence.wav":
            sample = io.BytesIO()
            with wave.open(sample, "wb") as wav:
                wav.setparams((1, 2, 8000, 0, "NONE", "not compressed"))
                wav.writeframes(bytes(16000))
            audio = sample.getvalue()
            header = self.headers.get("Range", "")
            if header.startswith("bytes="):
                start, end = header[6:].split("-", 1)
                first = int(start or 0)
                last = min(int(end) if end else len(audio) - 1, len(audio) - 1)
                self.send_response(206)
                self.send_header("Content-Type", "audio/wav")
                self.send_header("Accept-Ranges", "bytes")
                self.send_header("Content-Range", f"bytes {first}-{last}/{len(audio)}")
                self.send_header("Content-Length", str(last - first + 1))
                self.end_headers()
                self.wfile.write(audio[first : last + 1])
            else:
                self.respond("audio/wav", audio)
            return
        if self.path == "/file.bin":
            self.server.downloads += 1
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Disposition", 'attachment; filename="file.bin"')
            self.send_header("Content-Length", str(len(PAYLOAD)))
            self.end_headers()
            self.wfile.write(PAYLOAD[:4096])
            if self.server.release.wait(45):
                self.wfile.write(PAYLOAD[4096:])
            return
        super().do_GET()

    def respond(self, mime, body):
        self.send_response(200)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Cache-Control", "no-store")
        self.end_headers()
        self.wfile.write(body)


def run(binary):
    site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    site.seen = []
    site.media = []
    site.downloads = 0
    site.release = threading.Event()
    site.stop_media = threading.Event()
    threading.Thread(target=site.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-tab-idle-clock-") as tmp:
            root = Path(tmp).resolve()
            agent, project, profile = seed(root, site.server_port)
            cfg = profile / "pi-desktop.json"
            cfg.write_text(
                json.dumps(
                    {**json.loads(cfg.read_text()), "browserDownloader": "electron"}
                )
            )
            base = f"http://127.0.0.1:{site.server_port}"
            with opened(
                binary,
                root,
                project,
                agent,
                profile,
                None,
                env_overrides={"PI_DESKTOP_QA_IDLE_EVENTS": "1"},
            ) as (proc, log):

                def click(label):
                    target(proc, log, label, click=True)

                def go(path):
                    click("Address or search")
                    send(proc, "SELECT_ALL")
                    send(proc, "TYPE " + base + path)
                    send(proc, "ENTER")

                def state(check, detail):
                    start = log.stat().st_size

                    def read():
                        send(proc, "BROWSER_STATUS")
                        with log.open("rb") as f:
                            f.seek(start)
                            for line in reversed(
                                f.read().decode(errors="replace").splitlines()
                            ):
                                if line.startswith("PI_BROWSER {"):
                                    s = json.loads(line.removeprefix("PI_BROWSER "))
                                    if check(s):
                                        return s

                    return wait_for(read, proc, detail, log, 10)

                def tab(id, **fields):
                    return state(
                        lambda s: any(
                            t["id"] == id and all(t[k] == v for k, v in fields.items())
                            for t in s["tabStates"]
                        ),
                        f"Tab {id} {fields}",
                    )

                def events(name):
                    return [
                        json.loads(line[len(name) + 1 :])
                        for line in log.read_text(errors="replace").splitlines()
                        if line.startswith(name + " ")
                    ]

                def clock(seconds):
                    send(proc, "BROWSER_CLOCK " + str(seconds))

                def context(id, label):
                    target(proc, log, f"Browser tab {id}")
                    send(proc, f"CONTEXT Browser tab {id}")
                    click(label)

                def active(name):
                    return state(
                        lambda s: s["loaded"]
                        and s["title"] == name
                        and s["url"] == base + "/" + name,
                        "Active " + name,
                    )["id"]

                def select(id):
                    click(f"Browser tab {id}")

                click("Browser")
                clock(0)
                go("/first")
                first = active("first")
                click("New browser tab")
                go("/second")
                second = active("second")
                clock(899)
                tab(first, sleeping=False)
                select(first)
                active("first")
                select(second)
                active("second")
                clock(900)
                tab(first, sleeping=False)
                clock(1798)
                tab(first, sleeping=False)
                context(first, "Pin or unpin browser tab")
                tab(first, pinned=True)
                clock(1810)
                tab(first, sleeping=False, pinned=True)
                assert not events("PI_BROWSER_IDLE")
                context(first, "Pin or unpin browser tab")
                tab(first, sleeping=True, webview=False)
                assert events("PI_BROWSER_IDLE") == [{"id": first, "idleSeconds": 911}]
                select(first)
                active("first")
                context(second, "Close this browser tab")
                clock(4000)
                state(lambda s: s["tabs"] == 1 and s["id"] == first, "Removed deadline")
                click("New browser tab")
                blank = state(lambda s: s["url"] == "about:blank", "Blank tab")["id"]
                select(first)
                active("first")
                clock(5000)
                tab(blank, sleeping=False)
                context(blank, "Close this browser tab")
                click("New browser tab")
                go("/media")
                media = active("media")
                wait_for(
                    lambda: "/playing" in site.media,
                    proc,
                    "Real silent audio did not start",
                    log,
                    12,
                )
                select(first)
                active("first")
                clock(5900)
                wait_for(
                    lambda: any(
                        e == {"id": media, "quiet": False}
                        for e in events("PI_BROWSER_IDLE_MEDIA")
                    ),
                    proc,
                    "Native WebKit did not report playing audio",
                    log,
                    12,
                )
                tab(media, sleeping=False, webview=True)
                site.stop_media.set()
                wait_for(
                    lambda: "/paused" in site.media,
                    proc,
                    "Media did not pause",
                    log,
                    10,
                )
                clock(6019)
                tab(media, sleeping=False)
                clock(6020)
                tab(media, sleeping=True, webview=False)
                context(media, "Close this browser tab")
                click("New browser tab")
                go("/second")
                transfer = active("second")
                go("/file.bin")
                state(lambda s: None in s["downloads"], "Started file")
                select(first)
                active("first")
                clock(6920)
                tab(transfer, autoWaiting=True, sleeping=False)
                select(transfer)
                tab(transfer, autoWaiting=False, sleeping=False)
                clock(6925)
                select(first)
                active("first")
                clock(7824)
                tab(transfer, autoWaiting=False, sleeping=False)
                clock(7825)
                tab(transfer, autoWaiting=True, sleeping=False)
                offset = log.stat().st_size
                site.release.set()

                # Wait passively: the file-completion callback must drive the transition.
                def completed_without_input():
                    with log.open("rb") as f:
                        f.seek(offset)
                        return b"PI_BROWSER_IDLE {" in f.read()

                wait_for(
                    completed_without_input,
                    proc,
                    "Download did not wake its deadline",
                    log,
                    10,
                )
                tab(transfer, sleeping=True, autoWaiting=False, url=base + "/second")
                assert (root / "Downloads/pi-browser/file.bin").read_bytes() == PAYLOAD
                select(transfer)
                active("second")
                wait_for(
                    lambda: site.seen.count("second") >= 3,
                    proc,
                    "Restored document did not boot",
                    log,
                    10,
                )
                assert site.downloads == 1 and site.seen.count("second") == 3, (
                    site.downloads,
                    site.seen,
                )
                return {
                    "events": events("PI_BROWSER_IDLE"),
                    "playbackQueries": events("PI_BROWSER_IDLE_MEDIA"),
                    "elapsedBeforeUnpin": 911,
                    "blankProtected": True,
                    "revisitCancelledOldDeadline": True,
                    "closedTabCancelled": True,
                    "mediaStoppedBeforeRecheck": True,
                    "completedDownloadBytes": len(PAYLOAD),
                    "fileRequests": site.downloads,
                }
    finally:
        site.stop_media.set()
        site.release.set()
        site.shutdown()
        site.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("--output", type=Path)
    parser.add_argument("--revision")
    args = parser.parse_args()
    binary = args.binary.resolve()
    observations = run(binary)
    if args.output:
        if not args.revision:
            parser.error("--output requires --revision")
        args.output.write_text(
            json.dumps(
                {
                    "sourceRevision": args.revision,
                    "binarySha256": file_digest(binary),
                    "platform": platform.platform(),
                    "clock": "QA-only controlled time in a real window. The OS media query, transfer, callbacks and document reload are real.",
                    **observations,
                },
                indent=2,
            )
            + "\n"
        )
    print(json.dumps(observations, indent=2))
