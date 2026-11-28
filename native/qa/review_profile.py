#!/usr/bin/env python3
"""Create Review data in real Electron localStorage, then send and reopen it from the native macOS UI."""

import argparse
import hashlib
import http.server
import json
from pathlib import Path
import subprocess
import tempfile
import threading

from canvas_resources import target
from capture import history
from resources import ROOT
from review_actions import Provider
from review_resources import git, wait_for
from review_turn import launch
from rpc_turn import fixture_env, seed


def electron_profile(home, project, profile):
    page = home / "review.html"
    page.write_text('<meta charset="utf-8"><script src="review-store.js"></script>')
    store = ROOT / "src/renderer/src/features/review/review-inline-comments.ts"
    subprocess.run(
        [
            ROOT / "node_modules/.bin/esbuild",
            store,
            "--bundle",
            "--format=iife",
            "--global-name=ReviewStore",
            "--outfile=" + str(home / "review-store.js"),
        ],
        check=True,
    )
    main = home / "fixture.cjs"
    # The published renderer stores its Review data under its file:// origin.
    main.write_text("""
const { app, BrowserWindow, session } = require('electron');
const [profile, page, root] = process.argv.slice(2);
app.setPath('userData', profile);
app.commandLine.appendSwitch('disable-background-networking');
app.whenReady().then(async () => {
  session.defaultSession.webRequest.onBeforeRequest({urls: ['http://*/*','https://*/*']}, (request, cb) => cb({cancel:true}));
  const win = new BrowserWindow({show:false, webPreferences:{sandbox:true, contextIsolation:true}});
  await win.loadFile(page);
  const workspace = JSON.stringify(root);
  const note = await win.webContents.executeJavaScript(
    'ReviewStore.upsertReviewComment('+workspace+', { filePath: "合并.ts", hunkIndex: 2, lineIndex: 6, text: "Check café" });' +
    'localStorage.setItem("reviewDiffMode", "split");' +
    'ReviewStore.listAllReviewComments('+workspace+')[0].text');
  if (note !== 'Check café') throw Error('Original renderer failed to save note');
  session.defaultSession.flushStorageData();
  app.quit();
}).catch(error => { console.error(error); app.exit(1); });
""")
    electron = ROOT / "node_modules/electron/dist/Electron.app/Contents/MacOS/Electron"
    env = {**fixture_env(), "HOME": str(home), "XDG_CONFIG_HOME": str(home / ".config")}
    subprocess.run(
        [electron, main, profile, page, project],
        cwd=home,
        env=env,
        check=True,
        timeout=22,
        stdout=subprocess.DEVNULL,
    )


def digest(folder):
    return {
        p.name: hashlib.sha256(p.read_bytes()).hexdigest()
        for p in folder.iterdir()
        if p.is_file()
    }


def check(binary, worker, home, server):
    agent, project, profile = seed(home, server.server_port)
    session = history(project, agent)
    git(project, "init", "-q")
    electron_profile(home, project, profile)
    leveldb = profile / "Local Storage/leveldb"
    before = digest(leveldb)
    db = profile / "native-review-comments.json"
    assert not db.exists()
    with launch(binary, worker, project, agent, profile, home, session) as (proc, log):
        target(proc, log, "Review send comments")
        state = json.loads(db.read_text())
        assert state["_reviewDiffMode"] == "split", state
        note = state[str(project)][0]
        assert (note["text"], note["line"], note["hunk"]) == ("Check café", 7, 2)
        target(proc, log, "Review diff mode", click=True)
        wait_for(
            lambda: json.loads(db.read_text())["_reviewDiffMode"] == "inline",
            proc,
            "Native toggle did not switch the imported split view",
            log,
        )
        target(proc, log, "Review send comments", click=True)
        wait_for(
            lambda: "REVIEW_RECEIPT_1" in session.read_text(),
            proc,
            "Missing real worker response",
            log,
        )
        assert server.received == [
            "Please address these review comments:\n- 合并.ts:7 hunk 3: Check café"
        ]
        wait_for(
            lambda: str(project) not in json.loads(db.read_text()),
            proc,
            "Confirmed imported comment was not cleared",
            log,
        )
    with launch(binary, worker, project, agent, profile, home, session) as (proc, log):
        target(proc, log, "Review diff mode", click=True)
        wait_for(
            lambda: json.loads(db.read_text())["_reviewDiffMode"] == "split",
            proc,
            "Native inline view was not restored",
            log,
        )
        assert str(project) not in json.loads(db.read_text()), (
            "Deleted original comment reappeared"
        )
    assert before == digest(leveldb), (
        "Electron's LevelDB files changed during native access"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", required=True, type=Path)
    parser.add_argument("--worker", required=True, type=Path)
    args = parser.parse_args()
    with http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as server:
        server.received = []
        threading.Thread(target=server.serve_forever, daemon=True).start()
        try:
            with tempfile.TemporaryDirectory(prefix="pi-review-profile-") as t:
                check(
                    args.binary.resolve(),
                    args.worker.resolve(),
                    Path(t).resolve(),
                    server,
                )
        finally:
            server.shutdown()
    print(
        "PASS: actual Electron Review module and localStorage, Unicode note and split mode imported, real conversation acknowledgement, native mode restored across restart, original LevelDB untouched"
    )


if __name__ == "__main__":
    main()
