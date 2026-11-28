"""Measure sleeping one of two loopback browser documents and restoring it through the tab strip."""

import argparse
import http.server
import json
import platform
import select
import statistics
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
from tempfile import TemporaryDirectory

from browser_resources import native_bundle, run, screen_locked, usage
from paste_resources import file_digest
from resources import ROOT


class Pages(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        if self.path.startswith("/ready-"):
            self.server.seen.append(self.path.removeprefix("/ready-"))
            self.send_response(204)
            self.end_headers()
            return
        if self.path not in ("/first", "/second"):
            self.send_error(404)
            return
        name = self.path[1:]
        html = f"""<!doctype html><title>{name}</title>
<main><h1>{name}</h1></main><script>
const list=document.querySelector('main');
for (let i=0;i<1000;i++) {{
  const article=document.createElement('article'); article.textContent='Document row '+i; list.append(article);
}}
window.fixtureBytes = new Uint8Array(32*1024*1024);
for (let start=0; start<fixtureBytes.length; start+=65536)
  crypto.getRandomValues(fixtureBytes.subarray(start,start+65536));
if(list.lastElementChild.getBoundingClientRect().height>0) fetch('/ready-{name}');
</script>""".encode()
        self.send_response(200)
        self.send_header("Content-Type", "text/html")
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Length", str(len(html)))
        self.end_headers()
        self.wfile.write(html)


class Tabs:
    electron_entry = ROOT / "out/main/index.js"

    def __init__(self, server):
        self.server = server

    def setup(self, root, profile, env):
        pass

    def measure(self, kind, root, pid, send, wait, log, driver, base, seconds, warmup):
        native = kind == "rust"

        def target(label, action="CLICK"):
            offset = log.stat().st_size

            def exists():
                send("TARGET " + label)
                with log.open("rb") as f:
                    f.seek(offset)
                    return ("PI_TARGET " + label + " ").encode() in f.read()

            wait(exists, "Target " + label)
            send(action + " " + label)

        def reference(command, expect="TAB_OK"):
            send(command)
            if (
                not select.select([driver.stdout], [], [], 15)[0]
                or driver.stdout.readline().strip() != expect
            ):
                raise RuntimeError("Electron action " + command)

        def go(page):
            if native:
                target("Address or search")
                send("SELECT_ALL\nTYPE " + base + page + "\nENTER")
            else:
                send(base + page)
            wait(lambda: page in self.server.seen, "Load " + page)

        def sleep_tab():
            if not native:
                reference("TAB_SLEEP first")
                return
            target("Browser tab 1", "CONTEXT")
            target("Sleep browser tab")
            offset = log.stat().st_size

            def released():
                send("BROWSER_STATUS")
                with log.open("rb") as f:
                    f.seek(offset)
                    for line in f.read().decode(errors="replace").splitlines():
                        if line.startswith("PI_BROWSER {"):
                            tab = json.loads(line.removeprefix("PI_BROWSER "))[
                                "tabStates"
                            ][0]
                            if tab["sleeping"] and not tab["webview"]:
                                return True

            wait(released, "Native background view release")

        def wake():
            if native:
                target("Browser tab 1")
            else:
                reference("TAB_FOCUS first")
            wait(
                lambda: self.server.seen.count("first") == 2, "Woken document laid out"
            )

        if native:
            target("Browser")
        else:
            reference("OPEN", "PANEL_READY")
        go("first")
        if native:
            target("New browser tab")
        else:
            reference("TAB_NEW")
        go("second")
        time.sleep(warmup)

        def sample():
            try:
                return usage(pid)
            except RuntimeError as error:
                if "Cannot measure physical footprint of" not in str(error):
                    raise
                # A just-closed page process can exit between ps and proc_pid_rusage.
                return usage(pid)

        def stage(action):
            previous, _, _, _ = sample()
            records, cpu_groups = [], {}
            start = time.monotonic()
            with ThreadPoolExecutor(max_workers=1) as pool:

                def operate():
                    if action:
                        action()
                    return time.monotonic() - start

                job = pool.submit(operate)
                while time.monotonic() - start < seconds:
                    time.sleep(0.25)
                    now, rss, physical, services = sample()
                    for process, consumed in now.items():
                        group = services.get(
                            process, "application" if process == pid else "descendants"
                        )
                        delta = max(0, consumed - previous.get(process, 0))
                        cpu_groups[group] = cpu_groups.get(group, 0) + delta
                    previous = now
                    records.append(
                        {
                            "t": round(time.monotonic() - start, 3),
                            "rssMiB": round(rss, 2),
                            "physicalMiB": round(physical, 2),
                            "processes": len(now),
                            "webContentServices": sum(
                                s.endswith(".WebContent") for s in services.values()
                            ),
                        }
                    )
                elapsed = job.result()
            if elapsed >= seconds - 1:
                raise RuntimeError("Action overran its settled measurement interval")
            settled = [r for r in records if r["t"] >= max(elapsed, seconds / 2)]
            return {
                "cpuSeconds": round(sum(cpu_groups.values()), 3),
                "cpuSecondsByGroup": {k: round(v, 3) for k, v in cpu_groups.items()},
                "actionSeconds": round(elapsed, 3),
                **{
                    k: statistics.median(row[k] for row in settled)
                    for k in ("rssMiB", "physicalMiB", "processes")
                },
                "samples": records,
            }

        result = {
            key: stage(action)
            for key, action in [("twoTabs", None), ("sleep", sleep_tab), ("wake", wake)]
        }
        if self.server.seen != ["first", "second", "first"]:
            raise RuntimeError("Unexpected document loads: " + repr(self.server.seen))
        return result


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", type=Path)
    p.add_argument("output", type=Path)
    p.add_argument("--source-revision", required=True)
    p.add_argument("--pairs", type=int, default=3)
    p.add_argument("--seconds", type=float, default=5)
    p.add_argument(
        "--warmup",
        type=float,
        default=2,
        help="Seconds after both documents finish layout",
    )
    args = p.parse_args()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Pages)
    server.seen = []
    server.laid_out = set()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with TemporaryDirectory(prefix="pi-tab-resources-") as tmp:
            root = Path(tmp).resolve()
            binaries = {
                "rust": native_bundle(root, args.binary.resolve()),
                "electron": ROOT / "node_modules/electron/dist/Electron.app",
            }
            result = {
                "sourceRevision": args.source_revision,
                "platform": platform.platform(),
                "screenLocked": screen_locked(),
                "pageWarmupSeconds": args.warmup,
                "binarySha256": file_digest(args.binary.resolve()),
                "referenceSha256": file_digest(ROOT / "out/main/index.js"),
                "boundary": f"Two local pages each retain 32 MiB of random bytes and 1,000 rendered rows. A {args.seconds}s interval measures each of idle, manual sleep, and explicit wake, including UI action confirmations. RSS and physical values are medians of the settled second half, CPU sums observed process time deltas across each interval. Counts app descendants and macOS WebKit services attributed to the app. Short-lived processes may exit between samples.",
                "runs": [],
            }
            for i in range(args.pairs):
                order = ["rust", "electron"] if i % 2 == 0 else ["electron", "rust"]
                for kind in order:
                    trial = root / f"{i}-{kind}"
                    trial.mkdir()
                    stages = run(
                        kind,
                        trial,
                        binaries[kind],
                        server,
                        args.seconds,
                        args.warmup,
                        Tabs(server),
                    )
                    result["runs"].append(
                        {"kind": kind, "pair": i + 1, "stages": stages}
                    )
                    args.output.write_text(json.dumps(result, indent=2) + "\n")
                    print(
                        kind,
                        i + 1,
                        [
                            (k, stages[k]["cpuSeconds"], stages[k]["physicalMiB"])
                            for k in stages
                        ],
                        flush=True,
                    )
            result["medians"] = {
                kind: {
                    stage: {
                        metric: statistics.median(
                            r["stages"][stage][metric]
                            for r in result["runs"]
                            if r["kind"] == kind
                        )
                        for metric in (
                            "cpuSeconds",
                            "rssMiB",
                            "physicalMiB",
                            "processes",
                        )
                    }
                    for stage in ("twoTabs", "sleep", "wake")
                }
                for kind in binaries
            }
            args.output.write_text(json.dumps(result, indent=2) + "\n")
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main()
