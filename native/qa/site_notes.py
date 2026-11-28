"""Open, hide and remove an Electron-format site note in a disposable native desktop profile."""
import argparse
import os
import tempfile
from pathlib import Path

from models_resources import target
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


def run(binary):
    with tempfile.TemporaryDirectory(prefix="pi-site-notes-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        directory = profile / "browser-site-notes"
        directory.mkdir()
        selected, retained = directory / "docs.example.md", directory / "retained.example.md"
        selected.write_text("- 2026-11-28: 点击“参考”打开 API 文档。\n")
        retained.write_text("- 2026-11-27: Keep this note intact.\n")
        os.utime(retained, (10_000, 10_000))
        with opened(binary, home, project, agent, profile, None) as (proc, log):
            def click(label):
                target(proc, log, label, click=True)
            click("Settings")
            click("Settings Right panels")
            click("View site note docs.example")
            target(proc, log, "Site note visible docs.example")
            click("View site note docs.example")
            click("View site note retained.example")
            target(proc, log, "Site note visible retained.example")
            click("Delete site note docs.example")
            wait_for(lambda: not selected.exists(), proc, "The selected note was not deleted", log)
            assert retained.read_text() == "- 2026-11-27: Keep this note intact.\n"
        with opened(binary, home, project, agent, profile, None) as (proc, log):
            target(proc, log, "Settings", click=True)
            target(proc, log, "Settings Right panels", click=True)
            target(proc, log, "View site note retained.example", click=True)
            target(proc, log, "Site note visible retained.example")
            assert not selected.exists()
        return {"view": True, "delete": True, "other_note_preserved_after_restart": True}


if __name__ == "__main__":
    import json
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary",type=Path)
    print(json.dumps(run(parser.parse_args().binary.resolve())))
