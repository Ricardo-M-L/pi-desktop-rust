"""Verify Electron-format history, real in-flight downloads, clearing and relaunch on macOS."""

import argparse
import http.server
import json
from pathlib import Path
import tempfile
import threading

from models_resources import target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened

PAYLOAD = b"Pi download history verification.\n" * 8192


class Server(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        name = self.path.rsplit("/", 1)[-1]
        if name not in {"history-qa.bin", "private-qa.bin"}:
            self.send_error(404)
            return
        self.send_response(200)
        self.send_header("Content-Disposition", f'attachment; filename="{name}"')
        self.send_header("Content-Type", "application/octet-stream")
        self.send_header("Content-Length", str(len(PAYLOAD)))
        self.end_headers()
        self.wfile.write(PAYLOAD[:4096])
        if not self.server.release.wait(30):
            return
        self.wfile.write(PAYLOAD[4096:])


def run(binary):
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Server)
    server.release = threading.Event()
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-download-history-") as tmp:
            home = Path(tmp).resolve()
            agent, project, profile = seed(home, 1)
            config = profile / "pi-desktop.json"
            config.write_text(
                json.dumps({**json.loads(config.read_text()), "browserDownloader": "electron"})
            )
            saved = profile / "browser-downloads.json"
            folder = home / "Downloads" / "pi-browser"
            folder.mkdir(parents=True)
            old = folder / "existing-local-file.bin"
            old.write_bytes(b"existing")
            legacy = {
                "id": "legacy-row",
                "url": "https://example.invalid/a",
                "fileName": old.name,
                "savePath": str(old),
                "received": 8,
                "total": 8,
                "speed": 0,
                "startedAt": 5,
                "state": "completed",
                "via": "chrome",
            }
            saved.write_text(json.dumps([legacy]))
            url = f"http://127.0.0.1:{server.server_port}/"
            args = (binary, home, project, agent, profile, None)

            def click(label):
                target(proc, log, label, click=True)

            def navigate(name):
                click("Address or search")
                send(proc, "SELECT_ALL")
                send(proc, "TYPE " + url + name)
                send(proc, "ENTER")

            with opened(*args) as (proc, log):
                click("Browser")
                click("Downloads")
                target(proc, log, "Download row " + old.name)
                click("Downloads")
                navigate("history-qa.bin")
                click("Downloads")
                target(proc, log, "Download row history-qa.bin")
                click("Clear finished")
                wait_for(
                    lambda: json.loads(saved.read_text()) == [],
                    proc,
                    "Finished rows did not clear while active",
                    log,
                )
                target(proc, log, "Download row history-qa.bin")
                assert old.read_bytes() == b"existing"
                server.release.set()
                done = folder / "history-qa.bin"

                def completed():
                    entries = json.loads(saved.read_text())
                    return (
                        entries[0]
                        if len(entries) == 1 and entries[0]["state"] == "completed"
                        else None
                    )

                row = wait_for(completed, proc, "Transfer did not enter history", log)
                assert done.read_bytes() == PAYLOAD and row["savePath"] == str(done)
                assert (
                    row["received"] == row["total"] == len(PAYLOAD)
                    and row["speed"] == 0
                    and row["via"] == "electron"
                )
            with opened(*args) as (proc, log):
                # Browser dock visibility may be restored directly.
                from right_panel_preferences import state

                if not state(proc, log, lambda s: True, "dock state")["dockShown"]:
                    click("Browser")
                click("Downloads")
                target(proc, log, "Download row history-qa.bin")
                click("Clear finished")
                target(proc, log, "Empty download history")
                assert json.loads(saved.read_text()) == [] and done.read_bytes() == PAYLOAD
                click("Downloads")
                click("New private tab")
                navigate("private-qa.bin")
                wait_for(
                    lambda: (folder / "private-qa.bin").is_file(),
                    proc,
                    "Private download was not published",
                    log,
                )
                click("Downloads")
                target(proc, log, "Download row private-qa.bin")
                assert json.loads(saved.read_text()) == []
            return {
                "legacyFormat": True,
                "activeSurvivedClear": True,
                "completedBytes": len(PAYLOAD),
                "relaunch": True,
                "completedFilesRetained": True,
                "privateDiskHistoryEntries": 0,
            }
    finally:
        server.release.set()
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    print(json.dumps(run(parser.parse_args().binary.resolve()), indent=2))
