"""Exercise the tab context menu and wake a released macOS WebView in an isolated profile."""

import argparse
import http.server
import json
import tempfile
import threading
from pathlib import Path
from urllib.parse import parse_qs, urlsplit

from download_history import PAYLOAD
from models_resources import target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


class Site(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        route = urlsplit(self.path)
        if route.path == "/seen":
            self.server.observations.append(
                {key: value[0] for key, value in parse_qs(route.query).items()}
            )
            self.send_response(204)
            self.end_headers()
            return
        if route.path in ("/sleep-transfer.bin", "/closed-transfer.bin"):
            name = route.path[1:]
            self.server.transfers[name] = self.server.transfers.get(name, 0) + 1
            self.send_response(200)
            self.send_header("Content-Disposition", f'attachment; filename="{name}"')
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(len(PAYLOAD)))
            self.end_headers()
            self.wfile.write(PAYLOAD[:4096])
            if self.server.release.wait(30):
                self.wfile.write(PAYLOAD[4096:])
            return
        name = route.path[1:]
        if name not in ("first", "second", "private"):
            self.send_error(404)
            return
        source = f"""<!doctype html><title>{name}</title><p>{name}</p><script>
const name={json.dumps(name)}, previous=localStorage.getItem('tabFixture') || 'empty';
const cookie=document.cookie.includes('privateFixture=yes');
if(name==='private'){{
  localStorage.setItem('tabFixture','private');
  document.cookie='privateFixture=yes; SameSite=Lax; Path=/';
}}
fetch('/seen?'+new URLSearchParams({{name,previous,cookie,boot:crypto.randomUUID()}}));
</script>""".encode()
        self.send_response(200)
        self.send_header("Cache-Control", "no-store")
        self.send_header("Content-Type", "text/html; charset=utf-8")
        self.send_header("Content-Length", str(len(source)))
        self.end_headers()
        self.wfile.write(source)


def run(binary):
    site = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Site)
    site.release = threading.Event()
    site.observations = []
    site.transfers = {}
    threading.Thread(target=site.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-tab-sleep-") as tmp:
            home = Path(tmp).resolve()
            agent, project, profile = seed(home, site.server_port)
            config = profile / "pi-desktop.json"
            config.write_text(
                json.dumps(
                    {**json.loads(config.read_text()), "browserDownloader": "electron"}
                )
            )
            base = f"http://127.0.0.1:{site.server_port}/"
            with opened(binary, home, project, agent, profile, None) as (proc, log):

                def click(label):
                    target(proc, log, label, click=True)

                def navigate(path):
                    click("Address or search")
                    send(proc, "SELECT_ALL")
                    send(proc, "TYPE " + base + path)
                    send(proc, "ENTER")

                def state(check, label):
                    offset = log.stat().st_size

                    def read():
                        send(proc, "BROWSER_STATUS")
                        with log.open("rb") as stream:
                            stream.seek(offset)
                            lines = stream.read().decode(errors="replace").splitlines()
                        for line in reversed(lines):
                            if line.startswith("PI_BROWSER "):
                                report = json.loads(line.removeprefix("PI_BROWSER "))
                                if report and check(report):
                                    return report

                    return wait_for(read, proc, label, log, 12)

                def visits(name):
                    return [
                        entry for entry in site.observations if entry["name"] == name
                    ]

                def loaded(name, count):
                    wait_for(
                        lambda: len(visits(name)) == count,
                        proc,
                        "Missing page boot: " + name,
                        log,
                        12,
                    )
                    return state(
                        lambda s: s["title"] == name
                        and s["url"] == base + name
                        and s["loaded"],
                        "Active " + name,
                    )["id"]

                def tab_state(tab, **expected):
                    def found(s):
                        return any(
                            t["id"] == tab
                            and all(t[k] == v for k, v in expected.items())
                            for t in s["tabStates"]
                        )

                    return state(found, f"Tab {tab} expected {expected}")

                def select(tab):
                    click(f"Browser tab {tab}")

                def context_action(tab, action):
                    target(proc, log, f"Browser tab {tab}")
                    send(proc, f"CONTEXT Browser tab {tab}")
                    click(action)

                click("Browser")
                navigate("first")
                first = loaded("first", 1)
                click("New browser tab")
                navigate("second")
                second = loaded("second", 1)
                context_action(first, "Sleep browser tab")
                asleep = tab_state(
                    first,
                    sleeping=True,
                    webview=False,
                    title="first",
                    url=base + "first",
                )
                assert asleep["id"] == second
                select(first)
                assert loaded("first", 2) == first
                assert len({v["boot"] for v in visits("first")}) == 2
                click("New private tab")
                navigate("private")
                private = loaded("private", 1)
                select(second)
                context_action(private, "Sleep browser tab")
                tab_state(private, sleeping=True, private=True, webview=False)
                select(private)
                assert loaded("private", 2) == private
                assert [(r["previous"], r["cookie"]) for r in visits("private")] == [
                    ("empty", "false"),
                    ("private", "true"),
                ]
                assert visits("private")[0]["boot"] != visits("private")[1]["boot"]
                select(first)
                navigate("sleep-transfer.bin")
                state(
                    lambda s: None in s["downloads"],
                    "Waiting for a real in-flight download",
                )
                select(second)
                context_action(first, "Sleep browser tab")
                tab_state(first, waiting=True, sleeping=False, webview=True)
                site.release.set()
                tab_state(
                    first,
                    waiting=False,
                    sleeping=True,
                    webview=False,
                    url=base + "first",
                )
                saved = home / "Downloads/pi-browser/sleep-transfer.bin"
                assert saved.read_bytes() == PAYLOAD
                select(first)
                assert loaded("first", 3) == first
                assert all(
                    r["previous"] == "empty" and r["cookie"] == "false"
                    for r in visits("first")
                )
                assert site.transfers == {"sleep-transfer.bin": 1}
                context_action(private, "Duplicate browser tab")
                private_copy = loaded("private", 3)
                assert (
                    private_copy != private
                    and visits("private")[-1]["cookie"] == "true"
                )
                tab_state(private_copy, private=True)

                context_action(second, "Duplicate browser tab")
                second_copy = loaded("second", 2)
                assert second_copy not in (first, second, private, private_copy)
                context_action(second, "Close browser tabs to the right")
                state(
                    lambda s: s["id"] == second
                    and s["tabs"] == 2
                    and s["closedTabs"] == 1,
                    "Close right skips both private copies in the recent list",
                )
                click("Browser tab actions")
                click("Reopen closed browser tab")
                restored = loaded("second", 3)
                assert restored not in (second, second_copy)
                context_action(first, "Close other browser tabs")
                state(
                    lambda s: s["id"] == first
                    and s["tabs"] == 1
                    and s["closedTabs"] == 2,
                    "Close all other tabs",
                )
                send(proc, "REOPEN_TAB")
                assert loaded("second", 4) != restored
                state(
                    lambda s: s["tabs"] == 2 and s["closedTabs"] == 1,
                    "Shortcut reopened exactly one tab",
                )
                site.release.clear()
                navigate("closed-transfer.bin")
                state(
                    lambda s: None in s["downloads"], "Transfer before closing its tab"
                )
                click("Close browser tab")
                state(
                    lambda s: s["id"] == first
                    and s["tabs"] == 1
                    and s["closedTransfers"] == 1,
                    "Retain the background transfer after its tab closes",
                )
                site.release.set()
                state(
                    lambda s: s["closedTransfers"] == 0 and None not in s["downloads"],
                    "Release the closed view after completion",
                )
                closed_file = home / "Downloads/pi-browser/closed-transfer.bin"
                assert closed_file.read_bytes() == PAYLOAD
                click("Browser tab actions")
                click("Reopen closed browser tab")
                loaded("second", 5)
                assert site.transfers == {
                    "sleep-transfer.bin": 1,
                    "closed-transfer.bin": 1,
                }
                return {
                    "normalDocumentBoots": 3,
                    "privateDocumentBoots": 3,
                    "privateDuplicateSharesStore": True,
                    "bulkCloseAndLifoRestore": True,
                    "privateUrlsInClosedHistory": 0,
                    "normalAndPrivateViewsReleased": True,
                    "privateStoreRetained": True,
                    "defaultStoreIsolated": True,
                    "deferredDownloadBytes": len(PAYLOAD),
                    "downloadRequests": site.transfers["sleep-transfer.bin"],
                    "closedTabDownloadBytes": len(PAYLOAD),
                }
    finally:
        site.release.set()
        site.shutdown()
        site.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    print(json.dumps(run(parser.parse_args().binary.resolve()), indent=2))
