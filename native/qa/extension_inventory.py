"""Exercise installed extension switches in the real Rust desktop and its session worker."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import tarfile
import tempfile
import threading
from http.server import ThreadingHTTPServer

from adapter_slash import state, submit
from capture import history
from extension_installer import extension, put
from paste_resources import send
from review_line_reference import current
from review_resources import wait_for
from rpc_turn import ScriptedModel, seed
from terminal_pointer import Native
from theme_studio import opened


def read(file):
    return json.loads(file.read_text())


def published(agent, archive):
    dest = agent / "npm/node_modules/pi-goal-x"
    with tarfile.open(archive) as tar:
        for member in tar:
            name = Path(member.name)
            if not member.isfile() or name.parts[:1] != ("package",) or ".." in name.parts:
                continue
            file = dest.joinpath(*name.parts[1:])
            file.parent.mkdir(parents=True, exist_ok=True)
            file.write_bytes(tar.extractfile(member).read())
    data = read(dest / "package.json")
    assert data["name"] == "pi-goal-x"
    return data["version"]


def seed_inventory(agent, project, archive=None):
    folder = agent / "extensions/alpha"
    folder.mkdir(parents=True)
    (folder / "index.js").write_text(
        'import { writeFileSync } from "node:fs"; import {join} from "node:path";\n'
        'export default function(pi){ writeFileSync(join(process.cwd(), "did-load"), "yes");'
        ' const name = ["alpha","live"].join("-"); pi.registerCommand(name, {handler: async (s,ctx) => '
        'writeFileSync(join(ctx.cwd,"alpha.log"),s)}); }\n'
    )
    package = project / ".pi/pack"
    put(package / "package.json", {"name": "beta-pack", "description": "Two entry points", "pi": {"extensions": ["./one.js", "./two.js"]}})
    for name in ("one", "two"):
        (package / (name + ".js")).write_text(extension(name))
    put(project / ".pi/settings.json", {
        "packages": [{"source": "./pack", "extensions": ["!unused/**", "-./two.js"], "skills": [], "custom": {"keep": 23}}],
        "someOtherOption": ["keep"],
    })
    clone = agent / "git/github.com/justhil/pi-search"
    put(clone / "package.json", {"name": "pi-search", "pi": {"extensions": ["./index.js"]}})
    (clone / "index.js").write_text(extension("clone"))
    version = published(agent, archive) if archive else None
    put(agent / "settings.json", {**read(agent / "settings.json"), "extensions": ["!unused/**"], "packages": ["npm:pi-goal-x"] if version else []})
    put(agent / "trust.json", {str(project): True})
    return version


def check(binary, worker, out, archive):
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-extension-switches-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        session = history(project, agent)
        version = seed_inventory(agent, project, archive)
        screen = home / "screen.png"
        prefs = profile / "pi-desktop.json"
        put(prefs, {**read(prefs), "theme": "system", "language": "en"})
        env = {"PI_DESKTOP_RUNTIME": str(worker), "PI_DESKTOP_QA_WINDOW_CAPTURE": str(screen), "PI_BUILTIN_NPM": "1"}
        local = project / ".pi/settings.json"

        def opened_app():
            return opened(binary, home, project, agent, profile, session, env_overrides=env)

        def child_pids(proc):
            return subprocess.run(["pgrep", "-P", str(proc.pid)], capture_output=True, text=True).stdout.split()

        with opened_app() as (proc, log):
            click = lambda label: current(proc, log, label, click=True)
            click("Settings")
            click("Settings Extensions")
            current(proc, log, "Extension evidence sourceGlobal alpha staticEstimate")
            current(proc, log, "Extension state sourceProject beta-pack on")
            click("Toggle extension sourceGlobal alpha")
            current(proc, log, "Extension state sourceGlobal alpha off")
            assert read(agent / "settings.json")["extensions"] == ["!unused/**", "-extensions/alpha/index.js"]
            assert not (project / "did-load").exists()
            assert not child_pids(proc)
        with opened_app() as (proc, log):
            click = lambda label: current(proc, log, label, click=True)

            def settings():
                click("Settings")
                click("Settings Extensions")

            def proof(name, scope, value):
                current(proc, log, f"Extension evidence {scope} {name} {value}")

            def invoke(command, receipt, value):
                submit(proc, log, command + " " + value)
                wait_for(lambda: receipt.is_file() and receipt.read_text() == value, proc, "Extension command " + command, log)

            settings()
            current(proc, log, "Extension state sourceGlobal alpha off")
            click("Back from settings")
            invoke("/probe-one", project / "probe-one.log", "initial")
            first = child_pids(proc)
            assert len(first) == 1 and not (project / "did-load").exists()
            send(proc, "FOCUS_PASTE_FIXTURE")
            send(proc, "TYPE Keep this edit")
            settings()
            proof("alpha", "sourceGlobal", "runtimeNotLoaded")
            proof("beta-pack", "sourceProject", "runtimeConfirmed")
            current(proc, log, "Extension command beta-pack probe-one")
            current(proc, log, "Extension command beta-pack probe-two", visible=False)
            click("Toggle extension sourceGlobal alpha")
            proof("alpha", "sourceGlobal", "runtimeConfirmed")
            current(proc, log, "Extension command alpha alpha-live")
            click("Toggle extension sourceProject beta-pack")
            proof("beta-pack", "sourceProject", "runtimeNotLoaded")
            expected = read(local)
            assert expected["packages"][0] == {"source": "./pack", "extensions": ["!unused/**", "-one.js", "-two.js"], "skills": [], "custom": {"keep": 23}}, expected
            assert expected["someOtherOption"] == ["keep"]
            click("Toggle extension sourceProject beta-pack")
            proof("beta-pack", "sourceProject", "runtimeConfirmed")
            current(proc, log, "Extension command beta-pack probe-two")
            click("Back from settings")
            state(proc, log, draft="Keep this edit")
            invoke("/alpha-live", project / "alpha.log", "returned")
            invoke("/probe-two", project / "probe-two.log", "both-active")
            assert child_pids(proc) == first
            settings()
            click("Sync extension clones")
            proof("pi-search", "sourceGlobal", "runtimeConfirmed")
            assert read(agent / "settings.json")["packages"].count("git:github.com/justhil/pi-search") == 1
            current(proc, log, "Sync extension clones", visible=False)
            if version:
                proof("pi-goal-x", "sourceGlobal", "runtimeConfirmed")
                click("Toggle extension sourceGlobal pi-goal-x")
                proof("pi-goal-x", "sourceGlobal", "runtimeNotLoaded")
                click("Toggle extension sourceGlobal pi-goal-x")
                proof("pi-goal-x", "sourceGlobal", "runtimeConfirmed")
            click("Back from settings")
            invoke("/probe-clone", project / "probe-clone.log", "synced")
            if version:
                submit(proc, log, "/goal-pause")
                state(proc, log, notice="No goal is set.")
            assert child_pids(proc) == first
            assert read(local)["packages"][0]["extensions"] == ["!unused/**", "+one.js", "+two.js"]
        put(prefs, {**read(prefs), "language": "zh"})
        with opened_app() as (proc, log):
            current(proc, log, "设置", click=True)
            current(proc, log, "Settings Extensions", click=True)
            current(proc, log, "Extension evidence sourceGlobal alpha staticEstimate")
            current(proc, log, "Toggle extension sourceGlobal alpha", click=True)
            current(proc, log, "Extension state sourceGlobal alpha off")
            current(proc, log, "Settings page extensions")
            app = Native(proc, log, screen)
            for mode in ("light", "dark"):
                app.theme(mode)
                app.capture(out / f"extensions-zh-{mode}.png")
            assert not child_pids(proc)
            # An external edit removed the active row after it was drawn.
            updated = {**read(local), "packages": [], "lateEdit": 42}
            put(local, updated)
            current(proc, log, "Toggle extension sourceProject beta-pack", click=True)
            current(proc, log, "Extension toggle error sourceProject beta-pack")
            assert read(local) == updated
        return {
            "staleViewPreservedAnExternalEdit": True,
            "coldReadDidNotLoadExtensionOrStartSession": True, "persistedAcrossRestart": True,
            "projectMultiEntryInitiallyPartial": True, "allPackageEntriesDisabledAndRestored": True,
            "otherResourceFiltersAndUnknownSettingsPreserved": True, "draftAndProcessPreserved": True,
            "runtimeOnlyCommandConfirmedAndInvoked": True, "gitCloneSyncedAndInvoked": True,
            "publishedPackage": {"name": "pi-goal-x", "version": version, "archiveSha256": hashlib.sha256(archive.read_bytes()).hexdigest()} if version else None,
            "systemAppearance": ["light", "dark"],
        }


def local_sources(worker):
    with tempfile.TemporaryDirectory(prefix="pi-source-filters-") as tmp:
        root = Path(tmp).resolve()
        agent, project = root / "agent", root / "project"
        project.mkdir()
        for folder, names in [("folder", ["index.js"]), ("collection", ["first.ts", "second.js"])]:
            (agent / folder).mkdir(parents=True)
            for name in names:
                (agent / folder / name).write_text("export default function(){}")
        (agent / "single.mjs").write_text("export default function(){}")
        env = {**os.environ, "PI_CODING_AGENT_DIR": str(agent), "PI_OFFLINE": "1"}
        for sign in ("-", "+"):
            put(agent / "settings.json", {"packages": [
                {"source": "./single.mjs", "extensions": [sign + "single.mjs"]},
                {"source": "./folder", "extensions": [sign + "index.js"]},
                {"source": "./collection", "extensions": [sign + "first.ts", sign + "second.js"]},
            ]})
            resources = json.loads(subprocess.check_output([worker, "--desktop-extension-inventory"], cwd=project, env=env))
            assert {Path(r["path"]).name for r in resources} == {"index.js", "first.ts", "second.js", "single.mjs"}, resources
            assert all(r["enabled"] == (sign == "+") for r in resources), resources
        return ["single file", "directory index", "multiple scripts without a package manifest"]


def busy_toggle(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-toggle-active-turn-") as tmp, ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel) as model:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, model.server_port)
        script = agent / "extensions/one.js"
        script.parent.mkdir()
        script.write_text(extension("one"))
        model.requests = []
        model.queue_gate = home / "model-gate"
        threading.Thread(target=model.serve_forever, daemon=True).start()
        try:
            with opened(binary, home, project, agent, profile, history(project, agent), env_overrides={"PI_DESKTOP_RUNTIME": str(worker)}) as (proc, log):
                submit(proc, log, "Read evidence.txt before finishing.")
                wait_for(model.queue_gate.with_suffix(".started").is_file, proc, "Model has not started", log)
                pid = subprocess.check_output(["pgrep", "-P", str(proc.pid)]).split()
                assert len(pid) == 1
                for key in ("Settings", "Settings Extensions", "Toggle extension sourceGlobal one"):
                    current(proc, log, key, click=True)
                current(proc, log, "Extension state sourceGlobal one off")
                assert read(agent / "settings.json")["extensions"] == ["-extensions/one.js"]
                assert len(model.requests) == 1
                model.queue_gate.touch()
                state(proc, log, notice="Resources reloaded")
                current(proc, log, "Extension evidence sourceGlobal one runtimeNotLoaded")
                assert len(model.requests) == 2 and subprocess.check_output(["pgrep", "-P", str(proc.pid)]).split() == pid
                return {"configurationSavedDuringGeneration": True, "existingTurnCompleted": True, "disabledInTheSameWorkerAfterTheTurn": True}
        finally:
            model.queue_gate.touch()


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for arg in ("desktop", "runtime", "output"):
        parser.add_argument(arg, type=Path)
    parser.add_argument("--goal-archive", type=Path)
    args = parser.parse_args()
    result = check(args.desktop.resolve(), args.runtime.resolve(), args.output.resolve(), args.goal_archive)
    result["localPackageFilters"] = local_sources(args.runtime.resolve())
    result["toggleDuringGeneration"] = busy_toggle(args.desktop.resolve(), args.runtime.resolve())
    (args.output / "inventory.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result, indent=2))
