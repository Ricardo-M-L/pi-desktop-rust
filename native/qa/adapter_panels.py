"""Open project-defined adapter tabs from the launcher, refresh their state and restore them."""
import argparse
import json
import tempfile
from pathlib import Path

from capture import history
from models_resources import target
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


def declaration(root, name, component, src):
    directory = root / ".pi/desktop/adapters"
    directory.mkdir(parents=True, exist_ok=True)
    adapter = {
        "id": name, "kind": "desktop", "tier": "native", "displayName": name,
        "sidePanel": {"label": name, "panelId": f"adapter:{name}", "panelComponent": component,
                      "source": src, "defaultEnabled": True},
    }
    (directory / (name + ".adapter.json")).write_text(json.dumps(adapter))


def choose(proc, log, label, first=False):
    target(proc, log, "Toggle right panel" if first else "New panel tab", click=True)
    target(proc, log, "More panels", click=True)
    target(proc, log, "Open panel " + label, click=True)


def run(binary):
    with tempfile.TemporaryDirectory(prefix="pi-adapter-panels-") as name:
        home = Path(name).resolve()
        agent, project, profile = seed(home, 1)
        session = history(project, agent)
        args = (binary, home, project, agent, profile, session)
        declaration(project, "QA-Board", "list", {
            "type": "json", "path": "board.json", "itemsPath": "$.cards",
            "fields": {"title": "$.name", "status": "$.progress"},
        })
        declaration(project, "QA-Tree", "tree", {"type": "json", "path": "tree.json"})
        (project / "tree.json").write_text(json.dumps({"First branch": {"Nested branch": "QA leaf"}}))
        board = project / "board.json"

        def cards(title):
            board.write_text(json.dumps({"cards": [{"name": f"{title} {i}", "progress": "Open"} for i in range(510)]}))

        def saved():
            layout = profile / "native-pane-layout.json"
            if layout.exists():
                state = json.loads(layout.read_text()).get("rightDock", {})
                if state.get("slots") and state["slots"][0]["active"] == "adapter:QA-Tree":
                    return state["slots"][0]["tabs"]
            return None

        cards("Initial")
        with opened(*args) as (proc, log):
            choose(proc, log, "QA-Board", first=True)
            target(proc, log, "Adapter item Initial 0")
            cards("Refreshed")
            target(proc, log, "Refresh adapter adapter:QA-Board", click=True)
            target(proc, log, "Adapter item Refreshed 0")
            choose(proc, log, "QA-Tree")
            target(proc, log, "Adapter tree Nested branch", click=True)
            tabs = wait_for(saved, proc, "Dynamic panel tabs did not persist", log)
            assert tabs == ["adapter:QA-Board", "adapter:QA-Tree"], tabs
        with opened(binary, home, project, agent, profile, None) as (proc, log):
            target(proc, log, "Adapter tree First branch")
            target(proc, log, "Panel tab adapter:QA-Board", click=True)
            target(proc, log, "Adapter item Refreshed 0")
        return {"restored_tabs": tabs, "source_rows": 510, "list_refreshed": True, "tree_expanded": True}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    print(json.dumps(run(parser.parse_args().binary.resolve())))
