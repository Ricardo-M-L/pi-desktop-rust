"""Check explicit per-worktree sharing, authorized session snapshots and pages in a real window."""
import argparse
import json
import os
from pathlib import Path
import signal
import socket
import subprocess
import tempfile

import mobile_tool_fixture
from mobile_review_fixture import seed_review
from mobile_pairing import ROOT, open_mobile_settings, state
from models_resources import target
from paste_resources import send
from resources import window
from review_resources import wait_for
from rpc_turn import fixture_env, seed


def write_session(file, project, count, title, user_message, answer):
    file.parent.mkdir(parents=True, exist_ok=True)
    rows = [{"type":"session","version":3,"id":file.stem,"cwd":str(project)},
            {"type":"session_info","id":"title","name":title}]
    parent = "title"
    def message(id, role, content, **fields):
        nonlocal parent
        rows.append({"type":"message","id":id,"parentId":parent,"timestamp":"2026-01-01T00:00:00Z",
                     "message":{"role":role,"content":content,**fields}})
        parent = id
    for i in range(count):
        message("u"+str(i),"user",user_message if count==1 else f"Question {i}")
        if count>1 and i==count-1:
            message("tool-request","assistant",[{"type":"thinking","thinking":"Read the fixture"},
                    {"type":"toolCall","id":"saved-call","name":"read","arguments":{"path":"evidence.txt"}}])
            message("tool-result","toolResult","SAVED-TOOL-RESULT",toolName="read",toolCallId="saved-call")
        message("a"+str(i),"assistant",answer if i==count-1 else f"Answer {i}")
    file.write_text("".join(json.dumps(row)+"\n" for row in rows))


def run(binary, worker, *, provider_port=0, watch=None, rust_client=None, android_window=None, capture_window=None, alias_history=None, worker_env=None):
    with tempfile.TemporaryDirectory(prefix="pi-mobile-library-") as temp:
        home=Path(temp).resolve()
        agent,main,profile=seed(home,provider_port)
        child,private,hidden=home/"linked tree", home/"Private", home/"hidden tree"
        private.mkdir()
        def git(*args):
            return subprocess.run(["git","-C",main,"-c","user.name=Fixture","-c","user.email=qa@invalid",
                                  *args],check=True,capture_output=True,env=dict(fixture_env(),HOME=str(home),GIT_CONFIG_NOSYSTEM="1"))
        git("init","-b","main")
        git("add","evidence.txt")
        git("commit","-m","Create isolated fixture")
        git("worktree","add","-b","mobile-child",child)
        git("worktree","add","-b","mobile-hidden",hidden)
        settings=profile/"pi-desktop.json"
        saved=json.loads(settings.read_text())
        saved["recentProjects"]=[str(main),str(private)]
        saved["hiddenWorktrees"]=[str(hidden)]
        settings.write_text(json.dumps(saved))
        def session(root):
            return agent/"sessions"/("--"+str(root).lstrip("/").replace("/","-")+"--")/"session.jsonl"
        main_file,child_file,private_file=map(session,(main,child,private))
        alias=home/"CLI project alias"
        alias.symlink_to(main,target_is_directory=True)
        alias_session=session(alias)
        if callable(alias_history):
            alias_history = alias_history(profile)
        write_session(alias_session,alias,1,*(alias_history or ("CLI alias","CLI alias prompt","CLI-SAVED-ANSWER")))
        (profile/"native-session-index-v2.json").write_text(json.dumps({"aliases":{str(main):[str(alias)]},"cache":{}}))
        write_session(main_file,main,25,"Allowed history","Question","SAVED-FINAL-ANSWER")
        if not watch:
            if not android_window and not rust_client:
                from mobile_commands_fixture import install as seed_commands
                seed_commands(main)
                seed_review(main)
            mobile_tool_fixture.install(main, main_file)
        write_session(child_file,child,1,"Worktree history","Child prompt","CHILD-ANSWER")
        write_session(private_file,private,1,"Private history","Private prompt","PRIVATE")
        write_session(session(hidden),hidden,1,"Hidden history","Hidden prompt","HIDDEN")
        moved=main_file.with_name("other-workspace.jsonl")
        moved.write_bytes(private_file.read_bytes())
        link=main_file.with_name("link.jsonl")
        link.symlink_to(private_file)
        unindexed=main/"local.jsonl"
        unindexed.write_bytes(main_file.read_bytes())
        if watch:
            saved["sessionDisplayNames"]={str(main_file):"Previous display name",str(private_file):"Private display name"}
            settings.write_text(json.dumps(saved))
        fixture=home/"expected.json"
        fixture.write_text(json.dumps(dict(cases=mobile_tool_fixture.cases() if not watch else [], **{k:str(v) for k,v in dict(main=main,child=child,private=private,desktopConfig=profile/"pi-desktop.json",
            mainSession=main_file,childSession=child_file,privateSession=private_file,
            moved=moved,link=link,unindexed=unindexed,hidden=hidden,hiddenSession=session(hidden),aliasSession=alias_session).items()})))
        with socket.socket() as sock:
            sock.bind(("127.0.0.1",0))
            port=sock.getsockname()[1]
        config=profile/"native-mobile.json"
        config.write_text(json.dumps({"port":port,"projects":[{"root":str(hidden),"physical":str(hidden.resolve())}]}))
        invite=home/"invite"
        log,client_log=home/"desktop.log",home/"client.log"
        env=dict(fixture_env(agent), HOME=str(home),XDG_CONFIG_HOME=str(home/".config"),PI_DESKTOP_QA_INPUT="1",
                 PI_DESKTOP_QA_MOBILE_EPHEMERAL="1", PI_DESKTOP_QA_MOBILE_LINK_FILE=str(invite),PI_DESKTOP_RUNTIME=str(worker))
        env.update(worker_env or {})
        if watch or capture_window:
            env["PI_DESKTOP_QA_WINDOW_CAPTURE"]=str(capture_window or home/"rename-window.png")
        with log.open("w") as out,client_log.open("w") as cout:
            desktop=subprocess.Popen([binary,"--agent-dir",agent,"--data-dir",profile,"--project",main],cwd=main,env=env,
                stdin=subprocess.PIPE,stdout=out,stderr=out,text=True,start_new_session=True)
            client=None
            try:
                wait_for(lambda:window(desktop.pid),desktop,"No desktop window",log)
                click=lambda label:target(desktop,log,label,click=True)
                open_mobile_settings(desktop, log)
                click("Mobile enable")
                state(desktop,log,running=True,ephemeral=True)
                click("Mobile pair")
                state(desktop,log,running=True,offer=True)
                click("Mobile copy pairing link")
                wait_for(invite.is_file,desktop,"Missing invite",log)
                if android_window:
                    android_window(desktop, log, click, main, invite, port)
                    return
                nenv=dict(fixture_env(),HOME=str(home),PI_MOBILE_TEST_LINK=str(invite),PI_MOBILE_LIBRARY_FIXTURE=str(fixture))
                script = "mobile_library_watch_client" if watch else "mobile_library_client"
                command = ["node","--input-type=module","-e",
                    "import {runTs} from './scripts/remote/run-ts.mjs'; await runTs('native/qa/"+script+".ts')"]
                if rust_client:
                    command = [rust_client, "--ignored", "--exact", "paired_desktop", "--nocapture"]
                client=subprocess.Popen(command, cwd=ROOT,env=nenv,stdin=subprocess.PIPE,stdout=cout,stderr=cout,text=True,start_new_session=True)
                def stage(label):
                    send(client,label)
                    wait_for(lambda:"PASS "+label in client_log.read_text().splitlines(),client,"Failed "+label,client_log)
                def toggle(path, expected):
                    click("Mobile share "+str(path))
                    wait_for(lambda:{Path(g["root"]) for g in json.loads(config.read_text())["projects"]}==set([hidden,*expected]),
                             desktop,"Workspace permission was not saved",log)
                if watch:
                    watch(desktop, log, click, stage, toggle, main, child, alias_session)
                else:
                    stage("none")
                    toggle(main,[main])
                    stage("main")
                    if not rust_client:
                        device=state(desktop,log,running=True)["devices"][0]
                        click("Mobile operator "+device["id"])
                        state(desktop,log,devices=[dict(device,role="viewer")])
                        stage("viewer-review")
                    # The local app can replace a JSONL in place, preserving its inode.
                    write_session(alias_session,private,3,"Private replacement","replacement","private saved answer")
                    stage("refresh")
                    toggle(child,[main,child])
                    stage("two")
                    toggle(main,[child])
                    stage("child")
                client.stdin.close()
                assert client.wait(timeout=5)==0
                if not watch:
                    print("PASS: explicit sharing, real Git worktree identities, 25 saved turns, "
                      "tool activity, paging, foreign and unindexed file exclusion, immediate unsharing")
            finally:
                for proc in (client,desktop):
                    if proc and proc.poll() is None:
                        os.killpg(proc.pid,signal.SIGTERM)
                        proc.wait(timeout=8)


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("desktop",type=Path)
    p.add_argument("worker",type=Path)
    p.add_argument("--rust-client", type=Path, help="Compiled Rust companion desktop integration test")
    a=p.parse_args()
    run(a.desktop.resolve(),a.worker.resolve(),rust_client=a.rust_client.resolve() if a.rust_client else None)
