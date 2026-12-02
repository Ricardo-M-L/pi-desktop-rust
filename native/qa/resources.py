"""Paired macOS comparison of actual application windows and all visible process descendants.
Run with /usr/bin/python3 (PyObjC). Environment, user data, project and session files are isolated per sample.
"""
import argparse
import ctypes
import json
import hashlib
import shutil
import os
import platform
import http.server
import threading
import select
import signal
import socket
import statistics
import subprocess
import sys
import tempfile
import time
from functools import lru_cache
from pathlib import Path
from rpc_turn import seed, fixture_env, ScriptedModel, MARKER

ROOT=Path(__file__).resolve().parents[2]
def cpu_seconds(s):
    days,_,s=s.rpartition("-")
    parts=list(map(float,s.split(":")))
    return (float(days or 0)*86400)+sum(v*60**i for i,v in enumerate(reversed(parts)))

def processes(pid):
    data=subprocess.check_output(["ps","-A","-o","pid=,ppid=,rss=,time="],text=True)
    ppids={}; usage={}
    for line in data.splitlines():
        p,ppid,rss,t=line.split()
        p=int(p)
        ppids.setdefault(int(ppid),[]).append(p)
        usage[p]=(int(rss),cpu_seconds(t))
    if pid not in usage: raise RuntimeError("Application exited during measurement")
    ids={pid};todo=[pid]
    while todo:
        children=set(ppids.get(todo.pop(),[]))-ids
        ids.update(children);todo.extend(children)
    return {p:usage[p] for p in ids}

class Usage(ctypes.Structure):
    _fields_=[("uuid",ctypes.c_uint8*16)]+[(a,ctypes.c_uint64) for a in
        ("user","system","wakeups","idlewakeups","pageins","wired","resident","footprint","start","exit")]

class UsageWithChildren(Usage):
    _fields_ = [(field, ctypes.c_uint64) for field in (
        "child_user", "child_system", "child_idle_wakeups", "child_interrupt_wakeups",
        "child_pageins", "child_elapsed")]


@lru_cache(maxsize=1)
def seconds_per_mach_tick():
    system = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
    ratio = (ctypes.c_uint32 * 2)()
    if system.mach_timebase_info(ctypes.byref(ratio)):
        raise RuntimeError("Cannot determine Mach timebase")
    return ratio[0] / ratio[1] / 1e9


def endpoint_cpu(pids):
    # rusage_info_v1 includes reaped children, e.g. git apply processes shorter than a ps sample.
    lib = ctypes.CDLL("/usr/lib/libproc.dylib")
    ticks = 0
    for pid in pids:
        item = UsageWithChildren()
        if lib.proc_pid_rusage(pid, 1, ctypes.byref(item)):
            raise RuntimeError(f"Cannot read CPU accounting for {pid} at sample boundary")
        ticks += item.user + item.system + item.child_user + item.child_system
    return ticks * seconds_per_mach_tick()


def footprint(ids):
    lib=ctypes.CDLL("/usr/lib/libproc.dylib")
    total=0
    for pid in ids:
        buf=Usage()
        if lib.proc_pid_rusage(pid,0,ctypes.byref(buf))==0: total+=buf.footprint
    return total/(1024**2)

def window(pid):
    import Quartz as q
    for item in q.CGWindowListCopyWindowInfo(q.kCGWindowListOptionOnScreenOnly|q.kCGWindowListExcludeDesktopElements,0):
        if item.get(q.kCGWindowOwnerPID)==pid and item.get(q.kCGWindowLayer)==0:
            bounds=item[q.kCGWindowBounds]
            if bounds["Width"]>=640 and bounds["Height"]>=400: return dict(bounds)
    return None

def completed_turn(agent):
    for f in (agent/"sessions").rglob("*.jsonl"):
        for line in f.read_bytes().splitlines():
            try:m=json.loads(line).get("message",{})
            except (ValueError,UnicodeDecodeError):continue
            if m.get("role")=="assistant" and any(isinstance(b,dict) and "Read "+MARKER in b.get("text","") for b in m.get("content",[])):return True
    return False

def seed_history(agent, project, turns=1000):
    project_key = "--" + str(project).lstrip("/").replace("/", "-") + "--"
    dest = agent / "sessions" / project_key
    dest.mkdir(parents=True)
    session = "08d80b21-c14e-44cb-8bcc-64d132727c0c"
    stamp = "2026-11-21T12:00:00.000Z"
    path = dest / ("2026-11-21T12-00-00-000Z_" + session + ".jsonl")
    body = "A source file contains a series of lines and the parser processes each one in order. " * 12
    with path.open("w") as f:
        def write(entry):
            f.write(json.dumps(entry, separators=(",", ":")) + "\n")
        write({"type":"session","version":3,"id":session,"cwd":str(project),"timestamp":stamp})
        parent = None
        for i in range(1, turns + 1):
            for j, role in enumerate(("user","assistant")):
                entry = f"{2*i+j:08x}"
                text = f"PI_HISTORY_{i:04d}" if role == "user" else (body if i < turns else "Last reply.")
                msg = {"role":role,"content":[{"type":"text","text":text}],"timestamp":1795262400000+2*i+j}
                if role == "assistant":
                    msg.update(api="openai-completions", model="scripted", provider="mock", stopReason="stop",
                               usage={"input":42,"output":22,"cacheRead":0,"cacheWrite":0,"totalTokens":64,
                                      "cost":{"input":0,"output":0,"cacheRead":0,"cacheWrite":0,"total":0}})
                write({"type":"message","id":entry,"parentId":parent,"timestamp":stamp,"message":msg})
                parent = entry
    return path

def remote_controller(kind, proc, root, profile, project, port, env, log):
    link = root / "invite"
    if kind == "electron":
        subprocess.run(["node", ROOT/"native/qa/electron_input.cjs", profile, "mobile-turn",
                        project, str(port), link], cwd=ROOT, env=env, stderr=log, stdout=log,
                       check=True, timeout=50)
    else:
        from mobile_pairing import open_mobile_settings, state
        from models_resources import target
        from review_resources import wait_for
        app_log = root / "app.log"
        open_mobile_settings(proc, app_log)
        state(proc, app_log, running=True)
        for name in ("Mobile pair", "Mobile copy pairing link", "Back from settings"):
            target(proc, app_log, name, click=True)
        wait_for(link.is_file, proc, "Missing test pairing", app_log)
    return subprocess.Popen(["node", "--input-type=module", "-e",
        "import {runTs} from './scripts/remote/run-ts.mjs'; await runTs('native/qa/mobile_turn_client.ts')"],
        cwd=ROOT, stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=log, env=env)


def sample(kind,root,secs,warmup,scenario,*,native_binary=None,worker=None,stylesheet=None,questionnaire_packages=None, image_review_package=None):
    mobile=scenario in ("mobile-turn","mobile-create-turn","mobile-queue","mobile-branch","mobile-fork","mobile-rename","mobile-review","mobile-files","mobile-models","mobile-tools","mobile-commands","mobile-questions","mobile-questionnaire","mobile-image-review","mobile-attachment")
    turn=mobile or scenario=="turn"
    terminal=scenario=="terminal"
    history=scenario=="history"
    active=turn or terminal or history
    server=None
    if turn:
        server=http.server.ThreadingHTTPServer(("127.0.0.1",0),ScriptedModel)
        server.requests=[];server.stream_words=64;server.delay=.02
        threading.Thread(target=server.serve_forever,daemon=True).start()
    agent,project,profile=seed(root,server.server_port if server else 1)
    if stylesheet is not None:
        snippets = profile / "snippets"
        snippets.mkdir()
        (snippets / "comparison.css").write_bytes(stylesheet)
        (snippets / "_state.json").write_text(json.dumps({"comparison": {"name": "Resource comparison", "enabled": True}}))
    if history:
        seed_history(agent, project)
    if terminal:
        shutil.copyfile(ROOT/"native/qa/terminal_workload.py",project/"native-qa-terminal.py")
    env={**fixture_env(agent),"HOME":str(root),"XDG_CONFIG_HOME":str(root/".config")}
    if mobile:
        with socket.socket() as sock:
            sock.bind(("127.0.0.1", 0))
            port = sock.getsockname()[1]
        env["PI_MOBILE_TEST_LINK"] = str(root/"invite")
        if scenario == "mobile-create-turn":
            env["PI_MOBILE_TEST_CREATE_PROJECT"] = str(project)
        else:
            env["PI_MOBILE_TEST_SESSION"] = str(seed_history(agent,project,turns=1))
        if scenario in ("mobile-review", "mobile-files"):
            from mobile_review_fixture import seed_review
            seed_review(project)
            if scenario == "mobile-files":
                (project/"preview.bin").write_bytes(b"sample\x00")
                env["PI_MOBILE_TEST_FILES"] = "1"
            else:
                env["PI_MOBILE_TEST_REVIEW"] = "1"
        if scenario == "mobile-commands":
            from mobile_commands_fixture import install
            install(project)
            (agent / "trust.json").write_text(json.dumps({str(project): True}))
            env["PI_MOBILE_TEST_COMMANDS"] = "1"
        if scenario == "mobile-attachment":
            env["PI_MOBILE_TEST_ATTACHMENT"] = "1"
            def attachment_read(request):
                files = list((profile/"clipboard-images").glob("pi-clipboard-*-release_notes.txt"))
                assert len(files)==1 and str(files[0]) in str(request["messages"]), files
                assert files[0].read_text().startswith(MARKER)
                return "read", {"path":str(files[0])}
            server.fixture_tool = attachment_read
        if scenario == "mobile-image-review":
            from image_review import install, tool_params
            install(agent, image_review_package)
            server.fixture_tool = tool_params()
            env.update(PI_MOBILE_TEST_IMAGE_REVIEW="1", KITTY_WINDOW_ID="1", TERM="xterm-kitty")
        if scenario == "mobile-questionnaire":
            from questionnaire import install, questions
            install(agent, questionnaire_packages/"rpiv-ask-user-question", questionnaire_packages/"rpiv-config")
            server.fixture_tool = ("ask_user_question", {"questions":questions()})
            env["PI_MOBILE_TEST_FORM"] = "1"
        if scenario == "mobile-questions":
            from mobile_dialog_fixture import install_read_question
            install_read_question(agent)
            env["PI_MOBILE_TEST_QUESTION"] = "1"
        if scenario == "mobile-tools":
            env["PI_MOBILE_TEST_TOOLS"] = "1"
        if scenario == "mobile-models":
            from mobile_models_fixture import install
            install(agent)
            env["PI_MOBILE_TEST_MODELS"] = "1"
            if kind == "rust":
                env["PI_MOBILE_CHECK_LIVE_STATE"] = "1"
        if scenario == "mobile-rename":
            env["PI_MOBILE_TEST_RENAME"] = "1"
        if scenario == "mobile-fork":
            env["PI_MOBILE_TEST_FORK"] = "1"
        if scenario == "mobile-branch":
            env["PI_MOBILE_TEST_BRANCH"] = "1"
        if scenario == "mobile-queue":
            server.queue_gate = root / "queue-edited"
            env["PI_MOBILE_TEST_QUEUE_GATE"] = str(server.queue_gate)
        if kind == "rust":
            (profile/"native-mobile.json").write_text(json.dumps({
                "enabled":True,"port":port,"projects":[{"root":str(project),"physical":str(project)}]}))
            env.update(PI_DESKTOP_QA_MOBILE_EPHEMERAL="1",PI_DESKTOP_QA_MOBILE_LINK_FILE=str(root/"invite"))
    controller=None
    if kind=="electron":
        binary=ROOT/"node_modules/electron/dist/Electron.app/Contents/MacOS/Electron"
        args=[str(binary),str(ROOT/"out/main/index.js"),"--user-data-dir="+str(profile),"--lang=en-US"]
        if active:args.append("--remote-debugging-port=0")
        if mobile and sys.platform == "darwin":
            # Both paired fixtures have disposable profiles. Keep Electron's setup
            # out of the user's login keychain, just as the Rust fixture does.
            args.append("--use-mock-keychain")
    else:
        binary=native_binary or ROOT/"target/release"/("pi-desktop-qa" if active else "pi-desktop")
        if worker is not None:
            env["PI_DESKTOP_RUNTIME"] = str(worker)
        if active:env["PI_DESKTOP_QA_INPUT"]="1"
        args=[str(binary),"--data-dir",str(profile),"--agent-dir",str(agent),"--project",str(project)]
    start=time.monotonic()
    with (root/"app.log").open("wb") as log:
        proc=subprocess.Popen(args,cwd=project,env=env,stdout=log,stderr=log,stdin=subprocess.PIPE if active else subprocess.DEVNULL,start_new_session=True,text=mobile and kind=="rust")
        try:
            bounds=None
            while time.monotonic()-start<35:
                if proc.poll() is not None:raise RuntimeError((root/"app.log").read_text(errors="replace")[-1800:])
                bounds=window(proc.pid)
                if bounds:break
                time.sleep(0.06)
            if not bounds:raise RuntimeError("No visible application window")
            first=time.monotonic()-start
            if mobile:
                controller=remote_controller(kind,proc,root,profile,project,port,env,log)
            elif active and kind=="electron":
                driver = ["node", ROOT/"native/qa/electron_input.cjs", str(profile), scenario]
                if stylesheet is not None:
                    driver.append(str(profile / "snippets/comparison.css"))
                controller=subprocess.Popen(driver,cwd=ROOT,env=env,
                                            stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=log)
            if controller is not None:
                ready=select.select([controller.stdout],[],[],45)[0]
                if not ready or controller.stdout.readline().strip()!=b"READY":
                    raise RuntimeError("Reference input driver failed: "+(root/"app.log").read_text(errors="replace")[-2000:])
            deadline=time.monotonic()+warmup
            while time.monotonic()<deadline:
                if proc.poll() is not None:raise RuntimeError("Application exited before warm-up")
                time.sleep(0.1)
            prev=processes(proc.pid)
            cpu_baseline = endpoint_cpu(prev)
            cpu=0; samples=[];sample_start=time.monotonic();completion=None
            if active:
                control=controller or proc
                if terminal:
                    text=("/usr/bin/python3 native-qa-terminal.py" if kind=="electron" else "TERMINAL /usr/bin/python3 native-qa-terminal.py")
                elif scenario == "mobile-commands":
                    text="/brief evidence.txt"
                elif history:
                    text="HISTORY"
                else:
                    text="Read evidence.txt and report its contents."
                control.stdin.write((text+"\n").encode());control.stdin.flush()
            while time.monotonic()-sample_start<secs:
                time.sleep(min(0.45,max(0,secs-(time.monotonic()-sample_start))))
                now=processes(proc.pid)
                cpu+=sum(max(0,t-prev.get(p,(0,0))[1]) for p,(_,t) in now.items())
                prev=now
                if terminal and completion is None and (project/"native-qa-terminal.done").is_file():
                    if (kind=="electron" and controller.poll()==0) or (kind=="rust" and b"PI_QA_TERMINAL_VISIBLE" in (root/"app.log").read_bytes()):
                        completion=round(time.monotonic()-sample_start,3)
                if history and completion is None:
                    if (kind=="electron" and controller.poll()==0) or (kind=="rust" and b"PI_QA_HISTORY_VISIBLE" in (root/"app.log").read_bytes()):
                        completion=round(time.monotonic()-sample_start,3)
                if turn and completion is None and len(server.requests)>=2 and completed_turn(agent):
                    completion=round(time.monotonic()-sample_start,3)
                samples.append({"t":round(time.monotonic()-sample_start,3),"rss_mib":sum(x[0] for x in now.values())/1024,
                                "footprint_mib":footprint(now),"processes":len(now)})
            inclusive_cpu = endpoint_cpu(processes(proc.pid)) - cpu_baseline
            elapsed=time.monotonic()-sample_start
            if terminal and (completion is None or (project/"native-qa-terminal.done").read_text().strip()!="2048"):
                raise RuntimeError(f"{kind}: terminal completion not rendered: "+(root/"app.log").read_text(errors="replace")[-1500:])
            if history and completion is None:
                raise RuntimeError(f"{kind}: navigation from turn 1000 through turn 993 and back did not render within the sample: "+(root/"app.log").read_text(errors="replace")[-2000:])
            if turn:
                if completion is None:
                    raise RuntimeError(f"{kind}: no persisted assistant reply, {len(server.requests)} model requests; "+(root/"app.log").read_text(errors="replace")[-1500:])
                if scenario == "mobile-commands":
                    user_messages = [m for m in server.requests[0]["messages"] if m["role"] == "user"]
                    assert "Summarize evidence.txt with one example." in json.dumps(user_messages[-1]), (kind, user_messages[-1])
                if scenario == "mobile-tools":
                    for r in server.requests:
                        system = "\n".join(str(m["content"]) for m in r["messages"] if m["role"] in ("system","developer"))
                        names = {t["function"]["name"] for t in r["tools"]}
                        assert all(section in system for section in ("<desktop_pi_ui>","<desktop_canvas>")), (kind, system[-500:])
                        assert {"canvas_present","canvas_update","canvas_read","canvas_close"} <= names, (kind, names)
                if scenario == "mobile-models":
                    assert all(r.get("model") == "atlas/reasoning" for r in server.requests)
                    defaults = json.loads((agent/"settings.json").read_text())
                    assert (defaults["defaultModel"],defaults["defaultThinkingLevel"]) == ("scripted","off")
                if len(server.requests)!=2 or not any(m.get("role")=="tool" and MARKER in str(m["content"]) for m in server.requests[-1]["messages"]):
                    raise RuntimeError("Missing genuine tool result in second model request")
            if controller is not None:
                if mobile:
                    if not select.select([controller.stdout], [], [], 0)[0]:
                        raise RuntimeError(f"{kind}: companion did not receive settlement within the sample")
                    if controller.stdout.readline().strip() != b"RENDERED":
                        raise RuntimeError(f"{kind}: missing companion result: "+(root/"app.log").read_text(errors="replace")[-2400:])
                    controller.stdin.write(b"DISCONNECT\n")
                    controller.stdin.close()
                status = controller.wait(timeout=5)
                if status != 0 or (not mobile and controller.stdout.readline().strip() != b"RENDERED"):
                    raise RuntimeError(f"{kind}: result missing from the input driver: " +
                                       (root/"app.log").read_text(errors="replace")[-1800:])
            return {"application":kind,"scenario":scenario,"completion_sample_s":completion,"model_requests":len(server.requests) if server else 0,"window":bounds,
                    "window_visible_s":round(first,3),"sample_s":round(elapsed,3),"cpu_seconds":round(cpu,3),
                    "cpu_percent_one_core":round(cpu/elapsed*100,3),"median_rss_mib":round(statistics.median(s["rss_mib"] for s in samples),2),
                    "median_footprint_mib":round(statistics.median(s["footprint_mib"] for s in samples),2),
                    "cpu_percent_one_core_including_reaped":round(100 * inclusive_cpu / elapsed, 3),
                    "peak_sampled_footprint_mib":round(max(s["footprint_mib"] for s in samples),2),
                    "peak_sampled_rss_mib":round(max(s["rss_mib"] for s in samples),2),"samples":samples}
        finally:
            if controller is not None and controller.poll() is None:controller.terminate();controller.wait(timeout=5)
            if server is not None:server.shutdown();server.server_close()
            if proc.poll() is None:
                os.killpg(proc.pid,signal.SIGTERM)
                try:proc.wait(timeout=4)
                except subprocess.TimeoutExpired:os.killpg(proc.pid,signal.SIGKILL);proc.wait()

def paired_medians(runs):
    metrics = ("window_visible_s", "median_rss_mib", "median_footprint_mib", "peak_sampled_footprint_mib",
               "cpu_percent_one_core_including_reaped")
    return {
        app: {metric: statistics.median(row[metric] for row in runs if row["application"] == app)
              for metric in metrics}
        for app in ("rust", "electron")
    }


def main():
    p=argparse.ArgumentParser();p.add_argument("--pairs",type=int,default=3);p.add_argument("--seconds",type=float,default=12)
    p.add_argument("--warmup",type=float,default=7);p.add_argument("--output",type=Path,required=True)
    p.add_argument("--scenario",choices=["idle","turn","terminal","history","mobile-turn","mobile-create-turn","mobile-queue","mobile-branch","mobile-fork","mobile-rename","mobile-review","mobile-files","mobile-models","mobile-tools","mobile-commands","mobile-questions","mobile-questionnaire","mobile-image-review","mobile-attachment"],default="idle")
    p.add_argument("--image-review-package",type=Path,help="Checkout containing the original image_review tool")
    p.add_argument("--questionnaire-packages",type=Path,help="Directory containing unpacked rpiv-ask-user-question and rpiv-config packages")
    p.add_argument("--binary", type=Path, help="Fixed native executable for this comparison")
    p.add_argument("--worker", type=Path, help="Companion worker to use with the native executable")
    p.add_argument("--source-manifest", type=Path, help="Build manifest containing the native executable SHA-256")
    p.add_argument("--stylesheet", type=Path, help="Enable the same CSS snippet in both isolated profiles")
    args=p.parse_args()
    if args.seconds <= 0 or args.pairs < 1 or args.warmup < 0:
        p.error("Sample duration and pair count must be positive; warmup must be nonnegative")
    if sys.platform!="darwin":p.error("This sampler uses macOS CoreGraphics and libproc")
    report={"upstream":"3bad5f9527e94c8b7035b8144e3c5d25b6aff75a","runtime":subprocess.check_output(["git","-C",str(ROOT/"native/runtime"),"rev-parse","HEAD"],text=True).strip(),
            "host":platform.platform(),"warmup_s":args.warmup,"cpu_source":"delta of ps cumulative process CPU seconds, live sampled descendants",
            "rss_source":"sum of resident set sizes, shared pages may be counted more than once","runs":[]}
    report["checkout"]=subprocess.check_output(["git","-C",str(ROOT),"rev-parse","HEAD"],text=True).strip()
    runner = args.binary.resolve() if args.binary else ROOT/"target/release"/("pi-desktop" if args.scenario=="idle" else "pi-desktop-qa")
    worker = args.worker.resolve() if args.worker else None
    css = args.stylesheet.read_bytes() if args.stylesheet else None
    if worker:
        report["native_worker_sha256"] = hashlib.sha256(worker.read_bytes()).hexdigest()
    if css is not None:
        report["stylesheet_sha256"] = hashlib.sha256(css).hexdigest()
    report["scenario"] = args.scenario
    if args.scenario == "mobile-turn":
        report["workload"] = ("An independent, paired v1 client opens the same saved conversation on each host, "
                              "sends one message over loopback, receives settlement, verifies the tool-backed reply and stays connected through the sample. "
                              "Pairing and the companion process are outside the desktop CPU and footprint samples.")
    elif args.scenario == "mobile-create-turn":
        report["workload"] = ("A paired client subscribes before sampling starts. Inside the sample it creates a session in an empty "
                              "shared project, opens it, sends the first message, receives settlement and verifies the tool-backed reply. "
                              "Desktop and worker process trees are sampled. Pairing and the independent client are excluded.")
    elif args.scenario == "mobile-commands":
        report["workload"] = ("A paired client lists session commands and sends /brief evidence.txt. The provider receives "
                              "the expanded project prompt and argument, reads the file and the client verifies the saved reply.")
    elif args.scenario == "mobile-attachment":
        report["workload"] = ("A paired phone uploads a 64 KiB text attachment and checks every byte on readback. "
                              "It sends the returned path and verifies the real read tool result and final reply.")
    elif args.scenario == "mobile-image-review":
        if not args.image_review_package: p.error("Supply --image-review-package")
        report["workload"] = "A paired client opens the same saved conversation, requests a 1600x1000 inline cover, verifies the image bytes, and submits a revision with feedback to the unchanged image_review extension."
    elif args.scenario == "mobile-questionnaire":
        if not args.questionnaire_packages: p.error("Supply --questionnaire-packages")
        report["workload"] = "A paired client answers the installed rpiv extension with single, multiple and custom values. The host must return the custom text to the provider."
    elif args.scenario == "mobile-questions":
        report["workload"] = ("A paired phone approves a registered extension's confirmation before the read tool runs. "
                              "The host must relay the answer and the tool-backed final reply.")
    elif args.scenario == "mobile-tools":
        report["workload"] = ("A paired client enables inline components and Canvas, sets cache warming off, "
                              "and reads a project file. Both model requests must receive both prompt sections and all four Canvas tools.")
    elif args.scenario == "mobile-models":
        report["workload"] = ("An encrypted client lists available models, switches a saved session to a different model "
                              "and thinking level, then runs a file-tool turn. The provider checks the model on both requests.")
    elif args.scenario == "mobile-files":
        report["workload"] = ("An encrypted client lists the project and src, previews the same UTF-8 source file and binary fixture, "
                              "then sends one message and verifies its tool-backed reply. Includes the host and its worker.")
    elif args.scenario == "mobile-review":
        report["workload"] = ("A paired client reads a Git file list, a diff with staged and unstaged edits, and an untracked file. "
                              "It sends a file-tool turn and requests a per-turn review after settlement.")
    elif args.scenario == "mobile-rename":
        report["workload"] = ("A paired client renames a saved session, runs a real file-tool turn in it, "
                              "renames the live session, verifies both titles and reopens the saved reply.")
    elif args.scenario == "mobile-fork":
        report["workload"] = ("A paired client completes a file-tool turn, forks at that prompt, verifies the "
                              "inherited conversation and editor text, and reopens the unchanged source.")
    elif args.scenario == "mobile-branch":
        report["workload"] = ("A paired client completes a file-tool turn, inspects branches, rewinds to the saved prompt, "
                              "verifies the shortened history, returns to the previous branch and checks the saved reply.")
    elif args.scenario == "mobile-queue":
        report["workload"] = ("A paired client starts a tool-backed turn, queues steering and two follow-ups while the first model "
                              "request waits, edits the middle message, restores the remaining queue and completes the original turn. "
                              "The sample includes the desktop and its workers.")
    report["inclusive_cpu_source"] = "Endpoint proc_pid_rusage (Mach CPU time, including reaped children); one logical core is 100%."
    report["electron_main_sha256"] = hashlib.sha256((ROOT / "out/main/index.js").read_bytes()).hexdigest()
    report["native_binary_sha256"]=hashlib.sha256(runner.read_bytes()).hexdigest()
    if args.source_manifest:
        manifest = json.loads(args.source_manifest.read_text())
        if report["native_binary_sha256"] != manifest["binary_sha256"]:
            p.error("The native executable differs from the source manifest")
        report["native_source"] = manifest
    args.output.parent.mkdir(parents=True,exist_ok=True)
    for pair in range(args.pairs):
        order=["electron","rust"] if pair%2==0 else ["rust","electron"]
        for app in order:
            with tempfile.TemporaryDirectory(prefix="pi-mem-") as tmp:
                run=sample(app,Path(tmp).resolve(),args.seconds,args.warmup,args.scenario,
                           native_binary=runner, worker=worker, stylesheet=css, questionnaire_packages=args.questionnaire_packages, image_review_package=args.image_review_package)
            report["runs"].append(run)
            args.output.write_text(json.dumps(report,indent=2))
            print(app,{k:run[k] for k in ("window_visible_s","median_rss_mib","median_footprint_mib","cpu_percent_one_core")},flush=True)

    report["medians"] = paired_medians(report["runs"])
    args.output.write_text(json.dumps(report, indent=2) + "\n")


if __name__=="__main__":main()
