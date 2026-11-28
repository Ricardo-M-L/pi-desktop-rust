"""Exercise right-panel draft edits, drag order, catalog refresh and the collapsed rail."""
import argparse
import json
from pathlib import Path
import tempfile

from adapter_panels import choose, declaration
from capture import history
from models_resources import target
from paste_resources import send
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


def state(proc, log, condition, description):
    offset = log.stat().st_size

    def sample():
        nonlocal offset
        send(proc, "PANEL_LAYOUT_STATUS")
        with log.open("rb") as stream:
            stream.seek(offset)
            lines = stream.readlines()
            if lines and not lines[-1].endswith(b"\n"):
                lines.pop()
            offset += sum(map(len, lines))
        for line in lines:
            if line.startswith(b"PI_PANEL_LAYOUT "):
                current = json.loads(line.removeprefix(b"PI_PANEL_LAYOUT "))
                if condition(current):
                    return current
        return None

    return wait_for(sample, proc, description, log, 12)


def settings(proc, log):
    target(proc, log, "Settings", click=True)
    target(proc, log, "Settings Right panels", click=True)


def run(binary):
    with tempfile.TemporaryDirectory(prefix="pi-right-panel-preferences-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        session = history(project, agent)
        config = profile / "pi-desktop.json"
        (profile / "native-pane-layout.json").write_text(json.dumps({"rightDock":{"visible":False}}))
        label = "QA-Layout-Board"
        adapter = "adapter:" + label
        added = "adapter:QA-Layout-Second"
        source = {"type": "json", "path": "layout.json", "itemsPath": "$.cards", "fields": {"title": "$.name"}}
        (project / "layout.json").write_text(json.dumps({"cards": [{"name": "QA layout card"}]}))
        declaration(project, label, "list", source)
        args = (binary, home, project, agent, profile)
        with opened(*args, session) as (proc, log):
            settings(proc, log)
            original = state(proc, log, lambda s: bool(s["draft"]) and adapter in s["order"],
                             "Synthetic panel missing from the initial catalog")
            initial = original["order"]
            assert initial.index("run") == initial.index("review") + 1 and original["prefs"][adapter]
            declaration(project, "QA-Layout-Second", "list", source)
            target(proc, log, "Refresh panel catalog", click=True)
            refreshed = state(proc, log, lambda s: bool(s["draft"]) and added in s["draft"]["order"],
                              "Refresh missed a new project adapter")
            initial = refreshed["draft"]["order"]
            expected = list(initial)
            expected.remove("run")
            expected.insert(expected.index("review"), "run")
            for grip in ("run", "review"):
                target(proc, log, "Panel grip " + grip)
            send(proc, "DRAG Panel grip run\tPanel grip review")
            dragged = state(proc, log, lambda s: s["draft"] and s["draft"]["order"] == expected,
                            "Dragging the run grip did not move the draft row")
            assert dragged["order"] == initial
            target(proc, log, "Panel pref " + adapter, click=True)
            state(proc, log, lambda s: s["draft"] and not s["draft"]["prefs"][adapter] and s["prefs"][adapter],
                  "The panel toggle did not remain in the draft")
            target(proc, log, "Panel rail icons", click=True)
            target(proc, log, "Save panel layout", click=True)
            state(proc, log, lambda s: s["railIcons"] and s["order"] == expected and not s["prefs"][adapter],
                  "Saving did not apply the order, preference and rail icon setting")
            written = json.loads(config.read_text())
            assert written["rightPanelOrder"] == expected and written["rightPanelPrefs"][adapter] is False
            assert written["rightPanelRailIcons"] is True

        with opened(*args, None) as (proc, log):
            collapsed = state(proc, log, lambda s: s["railIcons"] and not s["dockShown"] and added in s["rail"],
                              "The collapsed rail did not restore on restart")
            assert collapsed["order"] == expected and not collapsed["prefs"][adapter]
            # Both shells render stage icons before inspector icons, preserving order within each group.
            stages = {"canvas", "browser"}
            visible = [panel for stage in (True, False) for panel in expected
                       if (panel in stages) == stage and collapsed["prefs"][panel]]
            assert collapsed["rail"] == visible, collapsed
            for panel in ["run", added]:
                target(proc, log, "Rail panel " + panel)

            target(proc, log, "Expand right rail", click=True)
            choose(proc, log, label, first=True)
            target(proc, log, "Adapter item QA layout card")
            target(proc, log, "Toggle right panel", click=True)
            rail = state(proc, log, lambda s: not s["dockShown"] and adapter in s["rail"],
                         "The open disabled tab disappeared from the collapsed rail")["rail"]
            target(proc, log, "Rail panel " + adapter, click=True)
            state(proc, log, lambda s: s["dockShown"] and s["rail"] == [], "Clicking the rail did not reopen the dock")
            target(proc, log, "Adapter item QA layout card")
            target(proc, log, "Toggle right panel", click=True)
            target(proc, log, "Expand right rail", click=True)
            state(proc, log, lambda s: s["dockShown"], "Expand did not reopen the last panel")

            settings(proc, log)
            target(proc, log, "Reset panel layout", click=True)
            state(proc, log, lambda s: s["draft"] and s["draft"]["order"] == initial and s["order"] == expected,
                  "Reset did not restore the default order in the draft")
            send(proc, "ESCAPE")
            state(proc, log, lambda s: s["draft"] is None and s["order"] == expected,
                  "Closing settings persisted an unsaved reset")
            settings(proc, log)
            saved = state(proc, log, lambda s: s["draft"] and s["draft"]["order"] == expected,
                          "Reopening settings did not load the saved draft")
            for panel, enabled in saved["draft"]["prefs"].items():
                if enabled and panel != "run":
                    target(proc, log, "Panel pref " + panel, click=True)
                    state(proc, log, lambda s: not s["draft"]["prefs"][panel],
                          "Could not turn off panel " + panel)
            target(proc, log, "Panel pref run", click=True)
            last = state(proc, log, lambda s: s["draft"] and sum(s["draft"]["prefs"].values()) == 1,
                         "The last enabled panel was turned off")
            assert last["draft"]["prefs"]["run"] and last["prefs"] == saved["prefs"]
        return {"saved_order": expected, "restored_rail": collapsed["rail"], "rail_with_open_disabled_tab": rail,
                "catalog_refreshed": True, "unsaved_reset_discarded": True, "last_enabled_panel": "run"}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    print(json.dumps(run(parser.parse_args().binary.resolve())))
