"""Compare the installed Rust and upstream Electron Linux GUIs on the same local read-and-reply turn."""
import argparse
import http.server
import json
import os
from pathlib import Path
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time

from PIL import ImageGrab
from linux_window_smoke import launched_by, wait
from linux_composer import composer_controls
from rpc_turn import MARKER, ScriptedModel, fixture_env, seed

CAPTION = "Read evidence.txt and tell me the value."
ANSWER = "Read " + MARKER
HZ = os.sysconf("SC_CLK_TCK")
PAGE = os.sysconf("SC_PAGE_SIZE")


def usage(group):
    pids = [int(pid) for pid in (group / "cgroup.procs").read_text().split()]
    live, reaped, rss = 0, 0, 0
    names = []
    for pid in pids:
        try:
            record = Path(f"/proc/{pid}/stat").read_text()
        except (FileNotFoundError, ProcessLookupError):
            continue
        head, tail = record.rsplit(") ", 1)
        fields = tail.split()
        live += int(fields[11]) + int(fields[12])
        reaped += int(fields[13]) + int(fields[14])
        rss += int(fields[21]) * PAGE
        names.append(head.split(" (", 1)[1])
    # Kernel accounting includes processes which have completely exited between endpoints.
    cg = dict(line.split() for line in (group / "cpu.stat").read_text().splitlines())
    return {"live_own_ticks": live, "waited_child_ticks": reaped, "rss_mib": rss / 2**20,
            "kernel_cpu_seconds": int(cg["usage_usec"]) / 1e6, "processes": sorted(names)}


def exercise(kind, args, seq, reports):
    group = args.cgroup / f"{seq}-{kind}"
    group.mkdir()
    with tempfile.TemporaryDirectory(prefix="pi-linux-paired-") as tmp:
        home = Path(tmp)
        provider = http.server.ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel)
        provider.requests = []
        threading.Thread(target=provider.serve_forever, daemon=True).start()
        agent, project, profile = seed(home, provider.server_port)
        if args.fresh_workspace:
            settings = profile / "pi-desktop.json"
            config = json.loads(settings.read_text())
            config.pop("currentProject", None)
            settings.write_text(json.dumps(config))
        provider.fixture_tool = ("read", {"path": str(project / "evidence.txt")})
        env = {**fixture_env(agent), "HOME": tmp, "XDG_CONFIG_HOME": str(home / ".config"),
               "DISPLAY": os.environ["DISPLAY"], "XAUTHORITY": os.environ["XAUTHORITY"],
               "DBUS_SESSION_BUS_ADDRESS": os.environ["DBUS_SESSION_BUS_ADDRESS"],
               "XDG_RUNTIME_DIR": str(home / "runtime"), "GDK_BACKEND": "x11", "LIBGL_ALWAYS_SOFTWARE": "1"}
        Path(env["XDG_RUNTIME_DIR"]).mkdir(mode=0o700)
        env.pop("WAYLAND_DISPLAY", None)
        executable = args.electron if kind == "electron" else args.native
        cmd = ([str(executable), f"--user-data-dir={profile}", "--lang=en-US"]
               if kind == "electron" else [str(executable), "--data-dir", str(profile), "--agent-dir", str(agent),
                                           "--project", str(project)])
        if kind == "native" and args.fresh_workspace:
            cmd = cmd[:-2]  # Open without the native --project override.
        logpath = reports / f"{seq}-{kind}.log"
        with logpath.open("w") as log:
            # Only the application joins the cgroup; X11, the provider and the measurement driver stay outside.
            proc = subprocess.Popen(["/bin/sh", "-c", 'echo $$ > "$1/cgroup.procs" || exit 1; shift; exec "$@"',
                                     "pi-linux-sample", str(group), *cmd],
                                    cwd=project, env=env, stdout=log, stderr=log, start_new_session=True)
            try:
                def failure():
                    return f"{kind} exit={proc.poll()}, provider={len(provider.requests)}, log={logpath.read_text()[-1300:]}"
                def until(fn, timeout=65):
                    return wait(fn, time.monotonic() + timeout, failure)
                def xdo(*parts):
                    return subprocess.run(["xdotool", *map(str, parts)], capture_output=True, text=True)
                def window():
                    if proc.poll() is not None:
                        raise RuntimeError(failure())
                    for wid in xdo("search", "--onlyvisible", "--class", ".").stdout.splitlines():
                        p = xdo("getwindowpid", wid).stdout.strip()
                        geom = xdo("getwindowgeometry", "--shell", wid).stdout
                        if p.isdigit() and launched_by(int(p), proc.pid) and "WIDTH=" in geom:
                            shape = dict(l.split("=",1) for l in geom.splitlines() if "=" in l)
                            if int(shape["WIDTH"]) >= 640 and int(shape["HEIGHT"]) >= 400:
                                return wid
                wid = until(window)
                xdo("windowsize", "--sync", wid, 1280, 800).check_returncode()
                xdo("windowmove", "--sync", wid, 0, 0).check_returncode()
                xdo("windowfocus", "--sync", wid).check_returncode()
                def visible_workspace():
                    image = ImageGrab.grab(xdisplay=env["DISPLAY"]).crop((0, 0, 1280, 800))
                    composer = (335, 326, 680, 390)
                    if kind == "native":
                        try:
                            (x, y), (button_x, _) = composer_controls(image)
                        except ValueError:
                            return None
                        if args.fresh_workspace and not 260 < y < 455:
                            return None
                        composer = (button_x - 8, y - 9, x, y + 13)
                    # A mapped Chromium window can precede its first rendered frame. Both the seeded
                    # sidebar and the focused chat's composer must contain foreground text.
                    regions = [(55, 150, 190, 215), composer]
                    if args.fresh_workspace:
                        regions += [(375, 225, 685, 310), (905, 190, 1230, 420)]
                    for region in regions:
                        if sum(image.crop(region).convert("L").histogram()[:180]) < 60:
                            return None
                    return image
                until(visible_workspace)
                time.sleep(args.warmup)
                initial = until(visible_workspace)
                initial.save(reports / f"{seq}-{kind}-before.png")
                geometry = dict(l.split("=", 1) for l in xdo("getwindowgeometry", "--shell", wid).stdout.splitlines())
                assert [int(geometry[k]) for k in ("WIDTH","HEIGHT")] == [1280,800], geometry
                title = xdo("getwindowname", wid).stdout.strip()
                editor = (640, args.electron_composer_y) if kind == "electron" else composer_controls(initial)[0]
                start = usage(group)
                started = time.monotonic()
                xdo("mousemove", "--window", wid, *editor, "click", "1").check_returncode()
                xdo("type", "--clearmodifiers", "--delay", 3, CAPTION).check_returncode()
                xdo("key", "--clearmodifiers", "Return").check_returncode()

                def persisted():
                    for path in (agent / "sessions").rglob("*.jsonl"):
                        for line in path.read_bytes().splitlines():
                            if ANSWER.encode() not in line:
                                continue
                            m = json.loads(line).get("message", {})
                            if m.get("role") == "assistant" and any(p.get("text") == ANSWER for p in m.get("content", [])):
                                return True
                until(persisted, 90)
                turn_end = usage(group)
                turn_seconds = time.monotonic() - started
                assert len(provider.requests) == 2, failure()
                assert any(m["role"]=="user" and CAPTION in str(m["content"]) for m in provider.requests[0]["messages"])
                assert any(m["role"]=="tool" and MARKER in str(m["content"]) for m in provider.requests[1]["messages"]), [
                    m["content"] for m in provider.requests[1]["messages"] if m["role"] == "tool"]
                time.sleep(args.settle)
                before = usage(group)
                idle_start = time.monotonic()
                time.sleep(args.idle)
                after = usage(group)
                idle_seconds = time.monotonic() - idle_start
                rendered = ImageGrab.grab(xdisplay=env["DISPLAY"]).crop((0,0,1280,800))
                assert rendered.tobytes() != initial.tobytes()
                rendered.save(reports / f"{seq}-{kind}-after.png")
                ticks = lambda sample: sample["live_own_ticks"] + sample["waited_child_ticks"]
                return {"kind":kind,"sequence":seq,"window_title":title,"window_px":[1280,800],
                        "fresh_workspace":args.fresh_workspace,"verified_prompt":CAPTION,"tool_read":MARKER,"persisted_reply":ANSWER,"provider_requests":2,
                        "before_turn":start,"after_turn":turn_end,"after_settling":before,"after_idle":after,
                        "turn_wall_seconds":turn_seconds,
                        "turn_proc_cpu_seconds":(ticks(turn_end)-ticks(start))/HZ,
                        "turn_cgroup_cpu_seconds":turn_end["kernel_cpu_seconds"]-start["kernel_cpu_seconds"],
                        "idle_wall_seconds":idle_seconds,"idle_proc_cpu_seconds":(ticks(after)-ticks(before))/HZ,
                        "idle_cgroup_cpu_seconds":after["kernel_cpu_seconds"]-before["kernel_cpu_seconds"]}
            finally:
                try:
                    (group / "cgroup.kill").write_text("1")
                except OSError:
                    if proc.poll() is None:
                        os.killpg(proc.pid, signal.SIGKILL)
                proc.wait(timeout=10)
                provider.shutdown()
                provider.server_close()
                wait(lambda:not (group / "cgroup.procs").read_text().strip(),time.monotonic()+10,
                     lambda:"The sample still has processes in its cgroup")
                group.rmdir()


def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--native",type=Path,default=Path("/usr/bin/pi-desktop"))
    p.add_argument("--electron",type=Path,required=True)
    p.add_argument("--cgroup",type=Path,required=True)
    p.add_argument("--out",type=Path,required=True)
    p.add_argument("--warmup",type=float,default=5)
    p.add_argument("--idle",type=float,default=8)
    p.add_argument("--settle",type=float,default=3)
    p.add_argument("--fresh-workspace", action="store_true",
                   help="Exercise both clients' centered temporary New chat and right New tab launchpad")
    p.add_argument("--electron-composer-y",type=int,default=345)
    p.add_argument("--pilot",action="store_true")
    p.add_argument("--in-xvfb",action="store_true",help=argparse.SUPPRESS)
    args=p.parse_args()
    if not args.in_xvfb:
        subprocess.run(["xvfb-run","-a","-s","-screen 0 1440x1000x24 -nolisten tcp","dbus-run-session","--",
                        sys.executable,__file__,*sys.argv[1:],"--in-xvfb"],check=True)
        return
    args.out.mkdir(parents=True,exist_ok=True)
    order=["electron","native"] if args.pilot else ["native","electron","electron","native","native","electron"]
    runs=[]
    for seq,kind in enumerate(order,1):
        r=exercise(kind,args,seq,args.out)
        print(kind,seq,r["turn_proc_cpu_seconds"],r["after_idle"]["rss_mib"],flush=True)
        runs.append(r)
        (args.out/"runs.json").write_text(json.dumps(runs,indent=2)+"\n")
    metrics={}
    for kind in ("electron","native"):
        samples=[r for r in runs if r["kind"]==kind]
        metrics[kind]={
            **{key:statistics.median(r[key] for r in samples) for key in
               ("turn_proc_cpu_seconds","turn_cgroup_cpu_seconds","turn_wall_seconds","idle_proc_cpu_seconds","idle_cgroup_cpu_seconds")},
            "steady_rss_mib":statistics.median(r["after_idle"]["rss_mib"] for r in samples)}
    (args.out/"medians.json").write_text(json.dumps(metrics,indent=2)+"\n")


if __name__=="__main__":
    main()
