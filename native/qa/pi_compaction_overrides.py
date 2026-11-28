"""Exercise per-model compaction overrides through a real macOS Settings window."""

import argparse
import json
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from models_resources import target
from paste_resources import send
from pi_default_tools import read
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


class ObserveProvider(BaseHTTPRequestHandler):
    def do_POST(self):
        self.server.paths.append(self.path)
        self.send_error(503)

    do_GET = do_POST

    def log_message(self, *args):
        pass


def run(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-compaction-overrides-") as folder:
        home = Path(folder).resolve()
        with ThreadingHTTPServer(("127.0.0.1", 0), ObserveProvider) as provider:
            provider.paths = []
            agent, _, profile = seed(home, provider.server_port)
            threading.Thread(target=provider.serve_forever, daemon=True).start()
            try:
                report = exercise(binary, worker, home, agent, profile)
            finally:
                provider.shutdown()
            assert not provider.paths, provider.paths
            return {**report, "local_provider_requests": provider.paths}


def exercise(binary, worker, home, agent, profile):
    config = profile / "pi-desktop.json"
    config.write_text(
        json.dumps({**read(config), "currentProject": None, "recentProjects": []})
    )
    path = agent / "settings.json"
    entries = {
        "custom/source": {"reserveTokens": 17, "keepRecentTokens": 19},
        "custom/retired": {"reserveTokens": 33},
    }
    original = {
        **read(path),
        "keepOtherSetting": True,
        "compaction": {"enabled": True, "modelOverrides": entries},
    }
    path.write_text(json.dumps(original))

    def window():
        return opened(
            binary,
            home,
            None,
            agent,
            profile,
            None,
            env_overrides={"PI_DESKTOP_RUNTIME": str(worker)},
        )

    def page(proc, log):
        for label in ("Settings", "Settings Runtime"):
            target(proc, log, label, click=True)
        target(proc, log, "Add Pi compaction override")

    def field(proc, log, name, model, value):
        target(proc, log, f"Pi override {name} {model}", click=True)
        send(proc, "SELECT_ALL")
        send(proc, "TYPE " + value if value else "BACKSPACE")
        send(proc, "ENTER")

    with window() as (proc, log):
        page(proc, log)
        # Pick a real SDK suggestion, then rename that row before adding the
        # first available model back through the Add control.
        target(proc, log, "Pi override suggestions custom/source", click=True)
        target(proc, log, "Pi override choose mock/scripted", click=True)
        field(proc, log, "model", "mock/scripted", "custom/renamed")
        field(proc, log, "keepRecentTokens", "custom/renamed", "")
        target(proc, log, "Remove Pi override custom/retired", click=True)
        target(proc, log, "Add Pi compaction override", click=True)
        field(proc, log, "reserveTokens", "mock/scripted", "0")
        field(proc, log, "keepRecentTokens", "mock/scripted", "123")
        assert read(path) == original
        concurrent = read(path)
        concurrent["compaction"]["modelOverrides"]["external/added"] = {
            "keepRecentTokens": 77
        }
        concurrent["compaction"]["modelOverrides"]["custom/source"]["reserveTokens"] = (
            929
        )
        concurrent["compaction"]["reserveTokens"] = 901
        path.write_text(json.dumps(concurrent))
        target(proc, log, "Save Pi default tools", click=True)
        expected_rows = {
            "mock/scripted": {"reserveTokens": 0, "keepRecentTokens": 123},
            "custom/renamed": {"reserveTokens": 929},
            "external/added": {"keepRecentTokens": 77},
        }
        expected = {
            **concurrent,
            "compaction": {**concurrent["compaction"], "modelOverrides": expected_rows},
        }
        wait_for(
            lambda: read(path) == expected,
            proc,
            "Saved overrides differed from the merged draft",
            log,
        )

    with window() as (proc, log):
        page(proc, log)
        for key in expected_rows:
            target(proc, log, f"Pi override model {key}")
        target(proc, log, "Remove Pi override custom/renamed", click=True)
        field(proc, log, "keepRecentTokens", "mock/scripted", "88")
        target(proc, log, "Discard Pi default tools", click=True)
        target(proc, log, "Pi override model custom/renamed")
        assert read(path) == expected
        # An independent saved edit proves the discarded value did not linger in memory.
        field(proc, log, "reserveTokens", "external/added", "1")
        target(proc, log, "Save Pi default tools", click=True)
        final = json.loads(json.dumps(expected))
        final["compaction"]["modelOverrides"]["external/added"]["reserveTokens"] = 1
        wait_for(
            lambda: read(path) == final,
            proc,
            "Discarded edits resurfaced after another save",
            log,
        )
    return {
        "reopened_overrides": expected_rows,
        "discard_then_save_overrides": final["compaction"]["modelOverrides"],
        "unrelated_global_and_compaction_keys_preserved": True,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    result = json.dumps(run(args.binary.resolve(), args.worker.resolve()), indent=2)
    if args.output:
        args.output.write_text(result + "\n")
    print(result)
