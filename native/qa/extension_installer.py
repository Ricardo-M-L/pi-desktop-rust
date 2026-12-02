"""Install local and published extension packages through the native settings window."""

import argparse
import base64
from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import subprocess
import tempfile
import tarfile
import threading

from adapter_slash import state, submit
from capture import history
from paste_resources import send
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import ScriptedModel, seed
from terminal_pointer import Native
from theme_studio import opened


def put(path, value):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(value) + "\n")


def extension(key):
    return (
        'import {writeFileSync} from "node:fs"; import {join} from "node:path"; '
        'export default function(pi){ pi.registerCommand("probe-'
        + key
        + '", {handler:async(args,ctx)=>'
        'writeFileSync(join(ctx.cwd,"probe-' + key + '.log"),args)}); }'
    )


def package(path, key):
    put(
        path / "package.json",
        {
            "name": "@fixture/" + key,
            "version": "1.0.0",
            "type": "module",
            "pi": {"extensions": ["./index.js"]},
        },
    )
    (path / "index.js").write_text(extension(key))


def declaration(project, key, source):
    put(
        project / ".pi/desktop/adapters" / (key + ".adapter.json"),
        {
            "id": key,
            "tier": "native",
            "kind": "plugin",
            "displayName": "Package " + key,
            "description": "Installable workspace tool",
            "match": {"tools": ["look-up-" + key]},
            "install": {"source": source},
            "config": {
                "configFile": "example.json",
                "sections": [{"fields": [{"key": "enabled", "type": "boolean"}]}],
            },
        },
    )


def saved_packages(file):
    return [
        entry if isinstance(entry, str) else entry["source"]
        for entry in json.loads(file.read_text()).get("packages", [])
    ]


@contextmanager
def registry(archive):
    if not archive:
        yield {}, None, []
        return
    data = archive.read_bytes()
    with tarfile.open(archive) as package:
        manifest = json.load(package.extractfile("package/package.json"))
    assert manifest["name"] == "pi-goal-x"
    name, version = manifest["name"], manifest["version"]
    requests = []

    class Handler(BaseHTTPRequestHandler):
        def log_message(self, *args):
            pass

        def do_GET(self):
            requests.append(self.path)
            if self.path == "/" + name:
                served = dict(
                    manifest,
                    dist={
                        "tarball": base + "/-/package.tgz",
                        "integrity": "sha512-"
                        + base64.b64encode(hashlib.sha512(data).digest()).decode(),
                    },
                )
                body = json.dumps(
                    {
                        "name": name,
                        "dist-tags": {"latest": version},
                        "versions": {version: served},
                    }
                ).encode()
                mime = "application/json"
            elif self.path == "/-/package.tgz":
                body, mime = data, "application/octet-stream"
            else:
                self.send_error(404)
                return
            self.send_response(200)
            self.send_header("Content-Type", mime)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

    with ThreadingHTTPServer(("127.0.0.1", 0), Handler) as server:
        base = f"http://127.0.0.1:{server.server_port}"
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            yield (
                {"PI_BUILTIN_NPM": "1", "npm_config_registry": base + "/"},
                version,
                requests,
            )
        finally:
            server.shutdown()


def check(binary, runtime, out, archive=None):
    out.mkdir(parents=True, exist_ok=True)
    with (
        tempfile.TemporaryDirectory(prefix="pi-quick-install-") as tmp,
        registry(archive) as (npm_env, version, requests),
    ):
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        session = history(project, agent)
        put(agent / "trust.json", {str(project): True})
        (agent / "extensions").mkdir()
        (agent / "extensions" / "bootstrap.js").write_text(extension("bootstrap"))
        prefs = profile / "pi-desktop.json"
        put(prefs, dict(json.loads(prefs.read_text()), theme="system"))
        global_src = "./packages/global tools"
        local_src = "./packages/project tools"
        package(project / global_src, "global-tools")
        declaration(project, "global-tools", global_src)
        declaration(project, "project-tools", local_src)
        screen = home / "window.png"
        env = {
            "PI_DESKTOP_RUNTIME": str(runtime),
            "PI_DESKTOP_QA_WINDOW_CAPTURE": str(screen),
            **npm_env,
        }

        def window():
            return opened(
                binary, home, project, agent, profile, session, env_overrides=env
            )

        with window() as (proc, log):
            click = lambda label: current(proc, log, label, click=True)

            def search(term):
                click("Extension install search")
                send(proc, "SELECT_ALL")
                send(proc, "TYPE " + term)

            def open_settings():
                click("Settings")
                click("Settings Extensions")
                current(proc, log, "Extension quick install")

            def invoke(key, value):
                submit(proc, log, "/probe-" + key + " " + value)
                receipt = project / ("probe-" + key + ".log")
                wait_for(
                    lambda: receipt.exists() and receipt.read_text() == value,
                    proc,
                    "Missing command " + key,
                    log,
                )

            def worker_pid():
                children = subprocess.check_output(
                    ["pgrep", "-P", str(proc.pid)], text=True
                ).split()
                assert len(children) == 1, children
                return int(children[0])

            invoke("bootstrap", "started")
            worker = worker_pid()
            send(proc, "FOCUS_PASTE_FIXTURE")
            send(proc, "TYPE Keep this draft")
            open_settings()
            click("Extension quick install")
            search("look-up-global-tools")
            current(proc, log, "Install extension global-tools")
            current(proc, log, "Install extension project-tools", visible=False)
            click("Install extension global-tools")
            current(proc, log, "Extension installed global-tools")
            click("Extension filter filterUninstalled")
            current(proc, log, "Extension installed global-tools", visible=False)
            click("Extension filter filterInstalled")
            current(proc, log, "Extension installed global-tools")
            click("Configure installed extension global-tools")
            state(proc, log, config="global-tools")
            click("Back from settings")
            state(proc, log, draft="Keep this draft")
            invoke("global-tools", "live-global")
            assert worker_pid() == worker
            open_settings()
            # Configuration can persist until the user leaves its navigation section.
            click("Settings Appearance")
            click("Settings Extensions")
            current(proc, log, "Extension install search")
            click("Extension filter filterAll")
            click("Extension scope project")
            search("look-up-project-tools")
            click("Install extension project-tools")
            current(proc, log, "Extension install error project-tools")
            package(project / local_src, "project-tools")
            click("Install extension project-tools")
            current(proc, log, "Extension installed project-tools")
            click("Back from settings")
            invoke("project-tools", "live-local")
            assert worker_pid() == worker
            user_cfg = agent / "settings.json"
            local_cfg = project / ".pi/settings.json"
            user_roots = {(agent / s).resolve() for s in saved_packages(user_cfg)}
            local_roots = {
                (local_cfg.parent / s).resolve() for s in saved_packages(local_cfg)
            }
            assert (project / global_src).resolve() in user_roots and (
                project / local_src
            ).resolve() not in user_roots
            assert (project / local_src).resolve() in local_roots and (
                project / global_src
            ).resolve() not in local_roots
            assert json.loads(user_cfg.read_text())["defaultModel"] == "scripted"
            assert json.loads((agent / "trust.json").read_text()) == {
                str(project): True
            }
            if archive:
                open_settings()
                click("Extension scope global")
                search("pi-goal-x")
                click("Install extension pi-goal-x")
                current(proc, log, "Extension installed pi-goal-x")
                assert "npm:pi-goal-x" in saved_packages(user_cfg)
                installed = agent / "npm/node_modules/pi-goal-x/package.json"
                assert json.loads(installed.read_text())["version"] == version
                assert "/pi-goal-x" in requests and "/-/package.tgz" in requests, (
                    requests
                )
                click("Back from settings")
                submit(proc, log, "/goal-pause")
                state(proc, log, notice="No goal is set.")
                assert worker_pid() == worker
        with window() as (proc, log):
            click = lambda label: current(proc, log, label, click=True)
            click("Settings")
            click("Settings Extensions")
            click("Extension quick install")
            click("Extension filter filterInstalled")
            current(proc, log, "Extension installed global-tools")
            current(proc, log, "Extension installed project-tools")
            app = Native(proc, log, screen)
            for mode in ("dark", "light"):
                app.theme(mode)
                app.capture(out / ("installer-" + mode + ".png"))
            assert (
                subprocess.run(
                    ["pgrep", "-P", str(proc.pid)], capture_output=True
                ).returncode
                == 1
            )
        return {
            "globalAndProjectSettings": True,
            "unrelatedSettingsRetained": True,
            "searchByTool": True,
            "installedFilterAndConfiguration": True,
            "retryAfterMissingSource": True,
            "workerReused": True,
            "commandsLoadedWithoutRestart": [
                "probe-global-tools",
                "probe-project-tools",
            ],
            "draftPreserved": True,
            "coldInstalledInventoryWithoutWorker": True,
            "sameWindowSystemThemes": True,
            "publishedGoal": version,
            "npmRegistryRequests": requests,
        }


def busy_install(binary, worker):
    with (
        tempfile.TemporaryDirectory(prefix="pi-install-during-turn-") as tmp,
        ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel) as model,
    ):
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, model.server_port)
        package(project / "busy-package", "busy-package")
        declaration(project, "busy-package", "./busy-package")
        model.requests = []
        model.queue_gate = home / "allow-model"
        threading.Thread(target=model.serve_forever, daemon=True).start()
        try:
            with opened(
                binary,
                home,
                project,
                agent,
                profile,
                history(project, agent),
                env_overrides={"PI_DESKTOP_RUNTIME": str(worker)},
            ) as (proc, log):
                submit(proc, log, "Read evidence.txt before finishing.")
                wait_for(
                    model.queue_gate.with_suffix(".started").is_file,
                    proc,
                    "Model did not start",
                    log,
                )
                pid = subprocess.check_output(["pgrep", "-P", str(proc.pid)]).split()
                assert len(pid) == 1
                for target in (
                    "Settings",
                    "Settings Extensions",
                    "Extension quick install",
                    "Extension install search",
                ):
                    current(proc, log, target, click=True)
                send(proc, "TYPE look-up-busy-package")
                current(proc, log, "Install extension busy-package", click=True)
                current(proc, log, "Extension installed busy-package")
                assert len(model.requests) == 1
                assert any(
                    (agent / s).resolve() == (project / "busy-package")
                    for s in saved_packages(agent / "settings.json")
                )
                current(proc, log, "Back from settings", click=True)
                model.queue_gate.touch()
                state(proc, log, notice="Resources reloaded")
                submit(proc, log, "/probe-busy-package after-turn")
                receipt = project / "probe-busy-package.log"
                wait_for(
                    lambda: receipt.is_file() and receipt.read_text() == "after-turn",
                    proc,
                    "Installed command was not loaded",
                    log,
                )
                assert (
                    len(model.requests) == 2
                    and subprocess.check_output(["pgrep", "-P", str(proc.pid)]).split()
                    == pid
                )
                return {
                    "persistedDuringTurn": True,
                    "originalTurnCompleted": True,
                    "commandLoadedAfterTurn": True,
                    "sameWorker": True,
                }
        finally:
            model.queue_gate.touch()
            model.shutdown()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("desktop", "runtime", "output"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--goal-archive", type=Path)
    args = parser.parse_args()
    result = check(
        args.desktop.resolve(),
        args.runtime.resolve(),
        args.output.resolve(),
        args.goal_archive,
    )
    result["installDuringTurn"] = busy_install(
        args.desktop.resolve(), args.runtime.resolve()
    )
    (args.output / "installer.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result, indent=2))
