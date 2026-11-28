"""Edit a prompt, then restore an Electron-format snapshot and undo the restore after restart."""
import argparse
import json
import subprocess
import tempfile
from pathlib import Path

from adapter_slash import submit
from capture import history
from models_resources import edit_field, target
from review_resources import wait_for
from rpc_turn import seed
from theme_studio import opened


def electron_fixture(agent, prompt):
    # This is the on-disk contract from src/main/resource-revisions.ts.
    result = subprocess.run(["node", "-e", """
const fs = require('node:fs'), path = require('node:path'), crypto = require('node:crypto');
const [agent, file] = process.argv.slice(1);
const sha = value => crypto.createHash('sha256').update(value).digest('hex');
const dir = path.join(agent, 'desktop-revisions', sha(file).slice(0,24));
fs.mkdirSync(dir, { recursive:true });
const body = 'Electron 保存的旧版本', hash = sha(body).slice(0,12), at = 1700000000000;
const id = at + '-' + hash;
fs.writeFileSync(path.join(dir,id+'.md'),body);
fs.writeFileSync(path.join(dir,'meta.json'),JSON.stringify([{id,at,hash,label:'保存前'}]));
process.stdout.write(JSON.stringify([dir,id,body]));
""", str(agent), str(prompt)], text=True, capture_output=True, check=True)
    directory, revision, body = json.loads(result.stdout)
    return Path(directory), revision, body


def run(binary, worker):
    with tempfile.TemporaryDirectory(prefix="pi-resource-revisions-") as tmp:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, 1)
        session = history(project, agent)
        prompt = agent / "prompts" / "revise.md"
        prompt.parent.mkdir(exist_ok=True)
        prompt.write_text("Original template.", encoding="utf8")
        directory, revision, old_text = electron_fixture(agent, prompt)
        env = {"PI_DESKTOP_RUNTIME": str(worker)}
        index = directory / "meta.json"
        def open_document(proc, log):
            submit(proc, log, "/prompts")
            target(proc, log, "Edit resource /revise", click=True)
        def restore(proc, log, entry, expected):
            target(proc, log, "Resource revision history", click=True)
            target(proc, log, "Restore resource revision " + entry, click=True)
            wait_for(lambda: prompt.read_text() == expected, proc, "Revision restore did not reach disk", log)

        new_text = "Edited in Rust — 修订"
        with opened(binary, home, project, agent, profile, session, env_overrides=env) as (proc, log):
            open_document(proc, log)
            target(proc, log, "Preview resource mode", click=True)
            target(proc, log, "Edit resource mode", click=True)
            edit_field(proc, log, "Resource editor text", new_text)
            target(proc, log, "Split resource mode", click=True)
            target(proc, log, "Save resource file", click=True)
            wait_for(lambda: prompt.read_text() == new_text, proc, "Prompt edit did not reach disk", log)
            entries = json.loads(index.read_text())
            assert (directory / (entries[0]["id"] + ".md")).read_text() == "Original template."
            restore(proc, log, revision, old_text)
            undo = json.loads(index.read_text())[0]["id"]
            assert (directory / (undo + ".md")).read_text() == new_text
        with opened(binary, home, project, agent, profile, session, env_overrides=env) as (proc, log):
            open_document(proc, log)
            restore(proc, log, undo, new_text)
        return {"saved": True, "electron_revision_restored": True, "restore_undone_after_restart": True}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("worker", type=Path)
    args = parser.parse_args()
    print(json.dumps(run(args.binary.resolve(), args.worker.resolve())))
