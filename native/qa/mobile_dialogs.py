"""Run a two-device dialog exchange against a real desktop and extension worker."""
import argparse
import json
from pathlib import Path
import subprocess
import time
from mobile_dialog_fixture import install
from mobile_library import run, write_session
from paste_resources import send
from models_resources import target
from mobile_pairing import ROOT, state
from review_resources import wait_for
from rpc_turn import fixture_env

def verify(shot, desktop, log, click, project, invite, port):
    home = project.parent
    install(home / "agent")
    key = json.loads((home/"expected.json").read_text())["aliasSession"]
    session = Path(key)
    root = Path(json.loads(session.read_text().splitlines()[0])["cwd"])
    write_session(session,root,1,"Release notes","Prepare the release notes.",
                  "The draft includes the updated workspace settings and the new review flow.")
    first = invite.read_bytes()
    client_log = home / "dialogs.log"
    env = dict(fixture_env(), HOME=str(home), PI_MOBILE_TEST_LINK=str(invite), PI_MOBILE_TEST_SESSION=key)
    command = ["node","--input-type=module","-e",
        "import {runTs} from './scripts/remote/run-ts.mjs'; await runTs('native/qa/mobile_dialog_client.ts')"]
    with client_log.open("w") as out, subprocess.Popen(command,cwd=ROOT,env=env,text=True,
            stdin=subprocess.PIPE,stdout=out,stderr=out) as proc:
        try:
            def ready(name):
                wait_for(lambda: "READY "+name in client_log.read_text().splitlines(),proc,name,client_log)
            def resume(name):
                proc.stdin.write(name+"\n")
                proc.stdin.flush()
            ready("pair-observer")
            click("Mobile share "+str(project))
            click("Mobile pair")
            click("Mobile copy pairing link")
            wait_for(lambda: invite.read_bytes()!=first, desktop, "Second invite missing",log)
            resume("pair-observer")
            ready("viewer")
            observer=next(d for d in state(desktop,log,running=True)["devices"] if d["name"]=="Dialog observer")
            click("Mobile operator "+observer["id"])
            resume("viewer")
            ready("desktop-answer")
            click("Back from settings")
            click("Session row Release notes")
            target(desktop,log,"Extension accept",click=False)
            if shot:
                before = shot.stat().st_mtime_ns if shot.exists() else 0
                time.sleep(.3)  # Finish the modal opening animation before taking the screenshot.
                send(desktop,"CAPTURE_WINDOW")
                wait_for(lambda:shot.exists() and shot.stat().st_mtime_ns>before and shot.read_bytes().endswith(b"IEND\xaeB`\x82"), desktop,"Dialog capture",log)
            click("Extension accept")
            resume("desktop-answer")
            assert proc.wait(timeout=35)==0, client_log.read_text()
            assert "PASS encrypted" in client_log.read_text(), client_log.read_text()
            print(client_log.read_text().strip().splitlines()[-1])
        finally:
            if proc.poll() is None:
                proc.kill()

if __name__ == "__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("desktop",type=Path)
    p.add_argument("worker",type=Path)
    p.add_argument("--capture",type=Path)
    a=p.parse_args()
    shot=a.capture.resolve() if a.capture else None
    run(a.desktop.resolve(),a.worker.resolve(),android_window=lambda *args:verify(shot,*args),capture_window=shot)
