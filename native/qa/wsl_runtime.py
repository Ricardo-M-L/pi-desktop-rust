"""Exercise the Windows runtime selection and WSL argument contract with an isolated launcher on macOS."""
import argparse
import http.server
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import threading

from models_resources import edit_field, target
from paste_resources import send
from resources import window
from review_resources import wait_for
from rpc_turn import MARKER, ScriptedModel, fixture_env, seed


def state(proc, log, **expected):
    start = log.stat().st_size

    def matches():
        send(proc, "RUNTIME_STATUS")
        with log.open("rb") as f:
            f.seek(start)
            for line in reversed(f.read().decode().split("\n")[:-1]):
                if line.startswith("PI_RUNTIME "):
                    result = json.loads(line.removeprefix("PI_RUNTIME "))
                    if all(result.get(k) == v for k, v in expected.items()):
                        return result
        return None

    return wait_for(matches, proc, f"Missing runtime state {expected}", log, 20)


def run(binary, worker):
    class Provider(ScriptedModel):
        def do_POST(self):
            self.server.arrived.set()
            self.server.release.wait(35)
            super().do_POST()

    with (
        tempfile.TemporaryDirectory(prefix="pi-wsl-window-") as tmp,
        http.server.ThreadingHTTPServer(("127.0.0.1", 0), Provider) as model,
    ):
        model.requests = []
        model.arrived, model.release = threading.Event(), threading.Event()
        threading.Thread(target=model.serve_forever, daemon=True).start()
        root = Path(tmp).resolve()
        host_agent, project, profile = seed(root, model.server_port)
        guest_home = root / "guest home"
        guest_agent = guest_home / ".pi/agent"
        shutil.copytree(host_agent, guest_agent)
        # Host has no provider. A successful request must use the guest profile.
        (host_agent / "models.json").write_text('{"providers":{}}')
        calls = root / "calls.jsonl"
        login = guest_home / "qa-login"
        guest_bin = guest_home / "qa bin"
        guest_bin.mkdir()
        login.write_text('#!/bin/sh\nexport PATH="$HOME/qa bin:$PATH"\nexec /bin/sh -c "$2"\n')
        login.chmod(0o700)
        exe = root / "wsl.exe"
        exe.write_text(
            "#!/usr/bin/env python3\n"
            "import json,os,sys\n"
            f"home={str(guest_home)!r}\n"
            f"with open({str(calls)!r},'a') as f: f.write(json.dumps(sys.argv[1:])+'\\n')\n"
            "args=sys.argv[1:]\n"
            "if args==['--list','--format','json']:\n"
            " sys.stdout.buffer.write(json.dumps({'default':'Ubuntu','distributions':[{'name':'Debian','version':2},{'name':'Ubuntu','version':2}]}).encode('utf-16'));sys.exit(0)\n"
            "if args[:3]!=['-d','Debian','--exec']: sys.exit(6)\n"
            "os.environ['HOME']=home\n"
            f"os.environ['SHELL']={str(login)!r}\n"
            "os.execvp(args[3],args[3:])\n"
        )
        exe.chmod(0o700)
        candidate = guest_home / "worker with space"
        checked = root / "worker-env.jsonl"
        candidate.write_text("#!/usr/bin/env python3\nimport json,os,sys\n"
            f"with open({str(checked)!r},'a') as f: f.write(json.dumps([os.getcwd(),os.environ['PI_CODING_AGENT_DIR'],os.environ['PATH'].split(':')[0],sys.argv[1:]])+'\\n')\n"
            f"os.execv({str(worker.resolve())!r},[{str(worker.resolve())!r}]+sys.argv[1:])\n")
        candidate.chmod(0o700)
        env = dict(fixture_env(host_agent), HOME=str(root), XDG_CONFIG_HOME=str(root / ".config"),
                   PI_DESKTOP_QA_INPUT="1", PI_DESKTOP_QA_WSL_EXE=str(exe), PI_DESKTOP_RUNTIME=str(worker))
        config = profile / "pi-desktop.json"
        log = root / "window.log"
        with log.open("w") as out:
            def launch(*extra):
                return subprocess.Popen([binary, "--agent-dir", host_agent, "--data-dir", profile, "--project", project, *extra],
                                        cwd=project, env=env, text=True, stdin=subprocess.PIPE, stdout=out, stderr=out, start_new_session=True)
            proc = launch()
            try:
                wait_for(lambda: window(proc.pid), proc, "Missing window", log)
                click = lambda label: target(proc,log,label,click=True)
                click("Settings")
                click("Settings Runtime")
                click("Runtime WSL")
                state(proc,log,draft="wsl",distro="Ubuntu",busy=False)
                click("Runtime distribution")
                click("Runtime distro Debian")
                edit_field(proc,log,"Runtime Linux worker",str(candidate))
                click("Runtime probe")
                state(proc,log,verified=True,distro="Debian",busy=False)
                click("Runtime apply")
                wait_for(lambda: json.loads(config.read_text()).get("agentRuntime",{}).get("home")==str(guest_home),proc,"Runtime did not persist",log)
                send(proc,"ESCAPE")
                send(proc,"FOCUS_PASTE_FIXTURE")
                send(proc,"TYPE Read evidence.txt and report its contents.")
                send(proc,"ENTER")
                wait_for(model.arrived.is_set,proc,"Guest did not contact loopback model",log)
                click("Settings")
                click("Settings Runtime")
                click("Runtime host")
                click("Runtime apply")
                state(proc,log,notice="Finish active turns before changing the runtime",sessionsBusy=True)
                assert json.loads(config.read_text())["agentRuntime"]["mode"]=="wsl"
                model.release.set()
                state(proc,log,sessionsBusy=False)
                transcripts=list(guest_agent.glob("sessions/*/*.jsonl"))
                assert len(transcripts)==1 and MARKER in transcripts[0].read_text()
                assert len(model.requests)==2 and MARKER in json.dumps(model.requests[-1]["messages"])
                assert not list(host_agent.glob("sessions/*/*.jsonl"))
                before_catalog=len(calls.read_text().splitlines())
                click("Settings Models")
                wait_for(lambda: any(json.loads(s)[-1:] == ["--desktop-model-settings"] for s in
                    calls.read_text().splitlines()[before_catalog:]),proc,"No guest model settings worker",log)
                # Open the persisted guest transcript in a new process using only the saved configuration.
                os.killpg(proc.pid, signal.SIGTERM)
                proc.wait(timeout=8)
                proc = launch("--session",str(transcripts[0]))
                wait_for(lambda: window(proc.pid),proc,"Missing reopened window",log)
                send(proc,"FOCUS_PASTE_FIXTURE")
                send(proc,"TYPE Continue the saved WSL test.")
                send(proc,"ENTER")
                wait_for(lambda: len(model.requests)==3 and "Continue the saved WSL test." in transcripts[0].read_text(),proc,"Guest session did not resume",log)
                assert MARKER in json.dumps(model.requests[-1]["messages"])
                click("Settings")
                click("Settings Runtime")
                state(proc,log,draft="wsl",distro="Debian",sessionsBusy=False)
                click("Runtime host")
                click("Runtime apply")
                wait_for(lambda: json.loads(config.read_text())["agentRuntime"]["mode"]=="host",proc,"Host restore failed",log)
                records=[json.loads(s) for s in calls.read_text().splitlines()]
                assert any("--mode" in r and "rpc" in r and "--session-dir" in r and str(guest_agent) in r for r in records)
                assert any("--session" in args and str(transcripts[0]) in args for args in records)
                inside=[json.loads(s) for s in checked.read_text().splitlines()]
                assert any(cwd == str(project) and agent == str(guest_agent) and path == str(guest_bin) and "rpc" in args
                           for cwd, agent, path, args in inside), inside
                print("PASS: real egui selected Debian over the default, verified an SDK with a spaced path, a real SDK read the file through the loopback model, switching during a turn was rejected, the guest transcript resumed in a second window, and host settings were restored")
                print("Launcher and distro were simulated on macOS. Windows and its WSL kernel were not exercised.")
            except BaseException:
                if log.exists():
                    print(log.read_text()[-4000:])
                raise
            finally:
                model.release.set()
                if proc.poll() is None:
                    os.killpg(proc.pid,signal.SIGTERM)
                    proc.wait(timeout=8)
                model.shutdown()


if __name__ == "__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("desktop",type=Path)
    p.add_argument("worker",type=Path)
    a=p.parse_args()
    run(a.desktop.resolve(),a.worker.resolve())
