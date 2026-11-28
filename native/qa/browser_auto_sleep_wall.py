"""Time the real automatic idle threshold using separate app processes and a passive observer."""

import argparse
from contextlib import closing
import http.server
import json
from pathlib import Path
import platform
import select
import tempfile
import threading
import time

from browser_resources import native_bundle, run, screen_locked, usage
from paste_resources import file_digest
from resources import ROOT


class Page(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path.startswith("/ready-"):
            self.server.seen.append(self.path[7:])
            self.send_response(204)
            self.end_headers()
            return
        if self.path not in ("/first", "/second"):
            self.send_error(404)
            return
        name = self.path[1:]
        body = f"<!doctype html><title>{name}</title><p>{name}</p><script>fetch('/ready-{name}')</script>".encode()
        self.send_response(200)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


class Clock:
    electron_entry = ROOT / "out/main/index.js"

    def __init__(self, site):
        self.site = site

    def setup(self, root, profile, env):
        env["PI_DESKTOP_QA_IDLE_EVENTS"] = "1"

    def measure(self, kind, root, pid, send, wait, log, driver, base, seconds, warmup):
        native = kind == "rust"

        def target(label):
            offset = log.stat().st_size

            def exists():
                send("TARGET " + label)
                with log.open("rb") as f:
                    f.seek(offset)
                    return ("PI_TARGET " + label + " ").encode() in f.read()

            wait(exists, label)
            send("CLICK " + label)

        def reference(cmd, reply, timeout=12):
            send(cmd)
            if (
                not select.select([driver.stdout], [], [], timeout)[0]
                or driver.stdout.readline().strip() != reply
            ):
                raise RuntimeError(cmd)

        def nav(name):
            if native:
                target("Address or search")
                send("SELECT_ALL\nTYPE " + base + name + "\nENTER")
            else:
                send(base + name)
            wait(lambda: name in self.site.seen, "Page " + name)

        if native:
            target("Browser")
        else:
            reference("OPEN", "PANEL_READY")
        nav("first")
        start = time.monotonic()
        if native:
            target("New browser tab")
        else:
            reference("TAB_NEW", "TAB_OK")
        switched = time.monotonic()
        nav("second")
        ready = time.monotonic()
        original, _, _, _ = usage(pid)
        if native:
            # Watch the log file with a kernel event, without requesting input or repaints.
            with (
                log.open("r", errors="replace") as output,
                closing(select.kqueue()) as watcher,
            ):
                change = select.kevent(
                    output.fileno(),
                    filter=select.KQ_FILTER_VNODE,
                    flags=select.KQ_EV_ADD | select.KQ_EV_CLEAR,
                    fflags=select.KQ_NOTE_WRITE,
                )
                watcher.control([change], 0, 0)
                event = None
                while event is None:
                    for line in output:
                        if line.startswith("PI_BROWSER_IDLE "):
                            event = json.loads(line.removeprefix("PI_BROWSER_IDLE "))
                            break
                    remaining = start + 1010 - time.monotonic()
                    if event is None and (
                        remaining <= 0 or not watcher.control(None, 1, remaining)
                    ):
                        raise RuntimeError(
                            "Native automatic sleep did not emit the transition"
                        )
            assert event["id"] == 1 and 899.5 <= event["idleSeconds"] <= 905
        else:
            reference("TAB_WAIT_AUTO first", "AUTO_SLEEP", 1085)
            event = None
        ended = time.monotonic()
        after, rss, phys, _ = usage(pid)
        if native:
            target("Browser tab 1")
        else:
            reference("TAB_FOCUS first", "TAB_OK")
        wait(
            lambda: self.site.seen == ["first", "second", "first"],
            "Reload first on focus",
        )
        assert ended - start >= 899.5
        assert ended - switched <= (905 if native else 1025)
        return {
            "beforeFocusToSleepSeconds": round(ended - start, 3),
            "afterFocusToSleepSeconds": round(ended - switched, 3),
            "secondPageReadySeconds": round(ready - start, 3),
            "nativeEvent": event,
            "documentBoots": list(self.site.seen),
            "survivingProcessCpuSeconds": round(
                sum(max(0, v - original.get(p, 0)) for p, v in after.items()), 3
            ),
            "afterSleepRssMiB": round(rss, 2),
            "afterSleepPhysicalMiB": round(phys, 2),
        }


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("kind", choices=["electron", "rust"])
    p.add_argument("output", type=Path)
    p.add_argument("--binary", type=Path)
    p.add_argument("--revision", required=True)
    args = p.parse_args()
    site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Page)
    site.seen = []
    site.laid_out = set()
    threading.Thread(target=site.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-browser-idle-wall-") as tmp:
            root = Path(tmp)
            trial = root / "trial"
            trial.mkdir()
            if args.kind == "rust":
                binary = args.binary.resolve()
                bundle = native_bundle(root, binary, clone=True)
            else:
                binary = ROOT / "out/main/index.js"
                bundle = ROOT / "node_modules/electron/dist/Electron.app"
            proof = run(args.kind, trial, bundle, site, 0, 0, Clock(site))
            report = {
                "kind": args.kind,
                "revision": args.revision,
                "sha256": file_digest(binary),
                "screenLocked": screen_locked(),
                "platform": platform.platform(),
                "observation": "Real monotonic time. No clock offset or synthetic timeout. Timing includes driver input and observation. CPU deltas include only processes still present after sleep; other work may run on this host.",
                **proof,
            }
            args.output.write_text(json.dumps(report, indent=2) + "\n")
            print(json.dumps(report), flush=True)
    finally:
        site.shutdown()
        site.server_close()


if __name__ == "__main__":
    main()
