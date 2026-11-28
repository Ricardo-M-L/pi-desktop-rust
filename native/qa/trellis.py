"""Compare the visible native Trellis panel state to the reference reader using a temporary project."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

from rpc_turn import fixture_env, seed

ROOT = Path(__file__).resolve().parents[2]


def fixture(project, ascii_names=False):
    folder = project / ".trellis"
    def write(name, content):
        p = folder/name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(content, encoding="utf8")
    names=(["able","beta","work","gamma","delta","alpha","other","zulu"] if ascii_names else ["Éclair","Zebra","ångström","Work","ä","alpha","Alpha","日本語"])
    for name in names:
        write(f"tasks/{name}/task.json",json.dumps({"title":name,"status":"planning","priority":"P2"},ensure_ascii=False))
    write("tasks/active/task.json",json.dumps({"children":["first","second"],"assignee":"local","priority":"P3"}))
    write("tasks/active/prd.md","# Active task\n\n## Acceptance criteria\n- prose\n2. numbered\nAC3: Done\n## Notes\n尾部")
    write("tasks/archive/task.json",'{"title":"Archived"}')
    write(".runtime/sessions/fixture.json",'{"current_task":".trellis\\\\tasks\\\\active"}')
    write(".runtime/sessions/other.json",'{"current_task":".trellis/tasks/alpha"}')
    for i in range(8):
        write(f"workspace/dev/day-{i}.md",f"# Journal {i}\n> quote\n| ignored\nEntry {i}\n")
        os.utime(folder/f"workspace/dev/day-{i}.md",(1700000000+i,)*2)


def reference(project, env, limit=5):
    script="""
        const {readWorkspaceTaskPanelState}=await import(process.argv[1]);
        const s=await readWorkspaceTaskPanelState(process.argv[2]);
        s.recentJournals=s.recentJournals.slice(0,Number(process.argv[3]));
        console.log(JSON.stringify(s));
    """
    return json.loads(subprocess.check_output(["node","--experimental-strip-types","--disable-warning=ExperimentalWarning","--input-type=module","-e",script,
        (ROOT/"src/main/workspace-task-panel-reader.ts").as_uri(),str(project),str(limit)],env=env,text=True))


def run(binary, locale, measure=False, ascii_names=False):
    with tempfile.TemporaryDirectory(prefix="pi-trellis-qa-") as directory:
        root=Path(directory).resolve()
        agent,project,profile=seed(root,1)
        fixture(project,ascii_names)
        env=fixture_env(agent)
        env.update(HOME=str(root),XDG_CONFIG_HOME=str(root/".config"),PI_DESKTOP_QA_INPUT="1",TRELLIS_CONTEXT_ID="fixture",LANG=locale,LC_ALL=locale)
        expected=reference(project,env)
        output=root/"window.log"
        with output.open("w") as log:
            proc=subprocess.Popen([binary,"--agent-dir",agent,"--project",project,"--data-dir",profile],env=env,stdout=log,stderr=log,
                                  stdin=subprocess.PIPE,text=True,start_new_session=True)
            def send(s):
                proc.stdin.write(s+"\n");proc.stdin.flush()
            def wait(check, what):
                end=time.monotonic()+12
                while proc.poll() is None and time.monotonic()<end:
                    result=check()
                    if result:return result
                    time.sleep(.08)
                raise RuntimeError(f"Timed out: {what}. "+output.read_text(errors="replace")[-650:])
            def click(key):
                start=output.stat().st_size
                def visible():
                    send("TARGET "+key)
                    with output.open("rb") as f:
                        f.seek(start)
                        return ("PI_TARGET "+key+" ").encode() in f.read()
                wait(visible,key);send("CLICK "+key)
            def state(check):
                start=output.stat().st_size
                def read():
                    send("TRELLIS_STATUS")
                    with output.open("rb") as f:
                        f.seek(start)
                        for line in reversed(f.read().split(b"\n")[:-1]):
                            if line.startswith(b"PI_TRELLIS "):
                                val=json.loads(line.removeprefix(b"PI_TRELLIS "))
                                if check(val):return val
                return wait(read,"Trellis state")
            def mem():
                if not measure:return None
                from resources import footprint, processes
                readings=[]
                for _ in range(3):
                    observed=processes(proc.pid)
                    readings.append({"rssMiB":sum(pair[0] for pair in observed.values())/1024,"physicalMiB":footprint(observed)})
                    time.sleep(.06)
                return readings
            try:
                click("Toggle right panel")
                click("More panels")
                before=mem()
                click("Open panel Trellis")
                got=state(lambda s:s["state"].get("ready") and s["expanded"]=="active")
                if got["state"]!=expected:
                    diff={key:[got["state"].get(key),v] for key,v in expected.items() if got["state"].get(key)!=v}
                    raise AssertionError("Native / TypeScript mismatch: "+json.dumps(diff,ensure_ascii=False)[:1400])
                after=mem()
                click("Trellis task alpha")
                state(lambda s:s["expanded"]=="alpha")
                click("Trellis task alpha")
                state(lambda s:s["expanded"] is None)
                config_file=profile/"pi-desktop.json"
                config=json.loads(config_file.read_text())
                config.setdefault("extensionConfigs",{})[f"{agent}|{project}:trellis"]={"journalLimit":2}
                config_file.write_text(json.dumps(config),encoding="utf8")
                click("Refresh adapter adapter:trellis")
                refreshed=state(lambda s:len(s["state"]["recentJournals"])==2 and s["expanded"]=="active")
                assert refreshed["state"]==reference(project,env,2)
                return {"locale":locale,"fullStateEqualsReference":True,"tasks":len(expected["tasks"]),
                    "taskOrder":[t["name"] for t in expected["tasks"]],"journalLimits":[5,2],"expandCollapseRefresh":True,
                    **({"beforePanel":before,"openedPanel":after} if measure else {})}
            finally:
                if proc.poll() is None:os.killpg(proc.pid,signal.SIGTERM)
                proc.wait(timeout=10)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary",type=Path)
    parser.add_argument("--locale",action="append",default=[])
    parser.add_argument("--measure-memory",action="store_true")
    args=parser.parse_args();binary=args.binary.resolve()
    print(json.dumps({"binarySha256":hashlib.sha256(binary.read_bytes()).hexdigest(),"binaryBytes":binary.stat().st_size,
        "cases":[run(binary,l,args.measure_memory) for l in (args.locale or ["en_US.UTF-8","sv_SE.UTF-8"])]},indent=2,ensure_ascii=False))
