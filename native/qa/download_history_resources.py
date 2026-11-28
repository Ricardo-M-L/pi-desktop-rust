"""Compare actual download history menus with 12 completed loopback files on macOS."""

import argparse
from concurrent.futures import ThreadPoolExecutor
import http.server
import json
from pathlib import Path
import platform
import select
import statistics
import subprocess
import tempfile
import threading
import time

from browser_resources import native_bundle, run, screen_locked, usage
from paste_resources import file_digest
from resources import ROOT

FILES = 12
BINARY_BODY = b"Pi benchmark fixture.\n" * 4096


class Files(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        self.server.seen.append(self.path)
        self.send_response(200)
        if self.path.endswith(".bin"):
            data = BINARY_BODY
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Disposition", f'attachment; filename="{self.path[1:]}"')
        else:
            data = (
                b"<!doctype html><title>Downloads fixture</title><p>Download history comparison</p>"
            )
            self.send_header("Content-Type", "text/html")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)


class History:
    electron_entry = ROOT / "native/qa/download_history_electron.cjs"

    def __init__(self, passive):
        self.passive = passive

    def setup(self, root, profile, env):
        env["PI_DESKTOP_QA_DOWNLOAD_MENU"] = "1"
        config = profile / "pi-desktop.json"
        config.write_text(
            json.dumps({**json.loads(config.read_text()), "browserDownloader": "electron"})
        )

    def measure(self, kind, root, pid, send, wait, log, driver, base, seconds, warmup):
        def target(label, click=False):
            offset = log.stat().st_size if log.exists() else 0

            def seen():
                send("TARGET " + label)
                with log.open("rb") as f:
                    f.seek(offset)
                    return ("PI_TARGET " + label + " ").encode() in f.read()

            wait(seen, "Target " + label)
            if click:
                send("CLICK " + label)

        def reference(command, expect):
            send(command)
            if (
                not select.select([driver.stdout], [], [], 12)[0]
                or driver.stdout.readline().strip() != expect
            ):
                raise RuntimeError(f"Failed original action {command}")

        native = kind == "rust"
        if native:
            send("CLICK Browser")
            target("Address or search")
        else:
            reference("OPEN", "PANEL_READY")

        def go(url):
            if native:
                send("CLICK Address or search\nSELECT_ALL\nTYPE " + url + "\nENTER")
            else:
                send(url)

        go(base + "fixture")
        folder = root / "Downloads/pi-browser"
        for i in range(FILES):
            name = f"history-{i:02d}.bin"
            go(base + name)
            path = folder / name
            wait(
                lambda: path.is_file() and path.read_bytes() == BINARY_BODY,
                "Actual file " + name,
                12,
            )

        time.sleep(warmup)

        def rendered(offset):
            with log.open("rb") as f:
                f.seek(offset)
                lines = f.read().decode(errors="replace").splitlines()
            return [
                json.loads(line[len("PI_DOWNLOAD_MENU ") :])
                for line in lines
                if line.startswith("PI_DOWNLOAD_MENU ") and line.endswith("}")
            ]

        def observe_click(label, state, name=""):
            offset = log.stat().st_size
            send("CLICK " + label)
            wait(
                lambda: any(e["status"] == state and e["name"] == name for e in rendered(offset)),
                "Visible download menu " + state,
                12,
            )

        measurement_offset = log.stat().st_size

        def drive():
            for _ in range(4):
                if native and self.passive:
                    observe_click("Downloads", "row", "history-11.bin")
                    observe_click("Downloads", "closed")
                elif native:
                    target("Downloads", True)
                    target("Download row history-11.bin")
                    target("Downloads", True)
                else:
                    reference("DOWNLOADS_OPEN", "MENU_OK")
                    reference("DOWNLOADS_PRESENT", "ROW_OK")
                    reference("DOWNLOADS_CLOSE", "MENU_OK")
            if native and self.passive:
                observe_click("Downloads", "row", "history-11.bin")
                observe_click("Clear finished", "empty")
            elif native:
                target("Downloads", True)
                target("Download row history-11.bin")
                target("Clear finished", True)
                target("Empty download history")
            else:
                reference("DOWNLOADS_OPEN", "MENU_OK")
                reference("DOWNLOADS_PRESENT", "ROW_OK")
                reference("DOWNLOADS_CLEAR", "CLEARED")
            return time.monotonic()

        prev, _, _, _ = usage(pid)
        start = time.monotonic()
        samples = []
        cpu = 0
        services = {}
        cpu_groups = {}
        with ThreadPoolExecutor(max_workers=1) as executor:
            task = executor.submit(drive)
            while time.monotonic() - start < seconds:
                time.sleep(0.25)
                now, rss, physical, extra = usage(pid)
                for p, value in now.items():
                    delta = max(0, value - prev.get(p, 0))
                    group = extra.get(p, "main" if p == pid else "descendants")
                    cpu_groups[group] = cpu_groups.get(group, 0) + delta
                    cpu += delta
                prev = now
                services.update(extra)
                samples.append([round(rss, 2), round(physical, 2)])
                if task.done():
                    task.result()
            finished = task.result(timeout=12) - start
        assert finished <= seconds, (kind, finished, seconds)
        assert len(list(folder.glob("history-*.bin"))) == FILES
        if native and not any("WebContent" in s for s in services.values()):
            raise RuntimeError("WKWebView content process was not included in the app footprint")
        transitions = rendered(measurement_offset) if native else None
        if native:
            opened = ("row", "history-11.bin")
            expected = [opened, ("closed", "")] * 4 + [opened, ("empty", "")]
            actual = [(event["status"], event["name"]) for event in transitions]
            if actual != expected:
                raise AssertionError(f"Menu did not render the expected interaction sequence: {actual}")
        elapsed = time.monotonic() - start
        return {
            "app": kind,
            "actionSeconds": round(finished, 3),
            "elapsedSeconds": round(elapsed, 3),
            "cpuSeconds": round(cpu, 3),
            "cpuSecondsByGroup": {k: round(v, 3) for k, v in cpu_groups.items()},
            "cpuPercentOneCore": round(cpu / elapsed * 100, 2),
            "rssMiB": round(statistics.median(r for r, _ in samples), 2),
            "physicalMiB": round(statistics.median(r for _, r in samples), 2),
            "helpers": sorted(services.values()),
            "samplesRssPhysicalMiB": samples,
            "renderedMenuTransitions": transitions,
            "filesRetained": FILES,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--source-revision", default="HEAD")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument(
        "--compare-observers",
        action="store_true",
        help="Rotate three groups: both observers on the identical Rust executable and one unchanged Electron reference.",
    )
    modes.add_argument(
        "--passive",
        action="store_true",
        help="Confirm the same rendered Rust menu transitions using emitted layout observations, without requesting validation redraws.",
    )
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=10)
    parser.add_argument("--warmup", type=float, default=3)
    args = parser.parse_args()
    binary = args.binary.resolve()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Files)
    server.seen = []
    server.laid_out = set()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-history-perf-") as t:
            root = Path(t).resolve()
            native = native_bundle(root, binary)
            bundles = {"rust": native, "electron": ROOT / "node_modules/electron/dist/Electron.app"}
            result = {
                "platform": platform.platform(),
                "binarySha256": file_digest(binary),
                "screenLocked": screen_locked(),
                "historySources": subprocess.check_output(
                    ["git", "rev-parse", args.source_revision], cwd=ROOT, text=True
                ).strip(),
                "upstream": "3bad5f9527e94c8b7035b8144e3c5d25b6aff75a",
                "workload": "After both applications complete the same 12 real local file downloads in separate temporary app homes, open the download history five times, confirm the latest filename each time, close it four times, clear finished entries and confirm an empty list and retained files. File transfers and startup finish before measurement.",
                "sampling": "250 ms interval plus process enumeration. Counts main process, its descendants and WK system services attributed to the application by LaunchServices. CPU percent uses one logical core. Each run reports the median sampled RSS and physical footprint.",
                "warmupSeconds": args.warmup,
                "sampleSeconds": args.seconds,
                "rustObserver": (
                    "both, alternating order"
                    if args.compare_observers
                    else "passive paint notifications"
                    if args.passive
                    else "active target lookups"
                ),
                "runs": [],
            }
            groups = (
                ["rust-active", "electron", "rust-passive"]
                if args.compare_observers
                else ["rust", "electron"]
            )
            for idx in range(args.pairs):
                start = idx % len(groups)
                order = groups[start:] + groups[:start]
                for group in order:
                    kind = "electron" if group == "electron" else "rust"
                    passive = group == "rust-passive" or args.passive
                    work = root / f"{idx}-{group}"
                    work.mkdir()
                    observed = run(
                        kind,
                        work,
                        bundles[kind],
                        server,
                        args.seconds,
                        args.warmup,
                        History(passive),
                    )
                    observed["group"] = group
                    result["runs"].append(observed)
                    print(
                        group,
                        observed["cpuSeconds"],
                        observed["rssMiB"],
                        observed["physicalMiB"],
                        flush=True,
                    )
            result["median"] = {
                k: {
                    m: statistics.median(r[m] for r in result["runs"] if r["group"] == k)
                    for m in ["cpuSeconds", "cpuPercentOneCore", "rssMiB", "physicalMiB"]
                }
                for k in groups
            }
            args.output.write_text(json.dumps(result, indent=2) + "\n")
    finally:
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    main()
