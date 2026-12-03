"""Compare command-palette navigation in two production Linux windows on a private X11 display."""
import argparse
import ctypes
import json
import os
from pathlib import Path
import signal
import statistics
import subprocess
import sys
import tempfile
import time

from PIL import ImageChops, ImageGrab, ImageStat
from rpc_turn import fixture_env, seed


def supervise(command):
    # Adopt double-forked helpers (including Chromium crashpad) and retain waited CPU ticks.
    if ctypes.CDLL(None, use_errno=True).prctl(36, 1, 0, 0, 0) != 0:
        raise OSError(ctypes.get_errno(), "PR_SET_CHILD_SUBREAPER")
    child = subprocess.Popen(command)
    result = 1
    while True:
        try:
            pid, status = os.wait()
        except ChildProcessError:
            return result
        if pid == child.pid:
            result = child.returncode = os.waitstatus_to_exitcode(status)


def process_tree(root):
    rows, children = {}, {}
    for entry in Path("/proc").iterdir():
        if not entry.name.isdecimal():
            continue
        try:
            record = (entry / "stat").read_text()
        except (FileNotFoundError, ProcessLookupError):
            continue
        name, tail = record.rsplit(") ", 1)
        fields = tail.split()
        pid = int(entry.name)
        rows[pid] = (name.split(" (", 1)[1], int(fields[11]) + int(fields[12]),
                     int(fields[13]) + int(fields[14]), int(fields[21]))
        children.setdefault(int(fields[1]), []).append(pid)
    result = []
    pending = children.get(root, []).copy()
    while pending:
        pid = pending.pop()
        result.append(pid)
        pending.extend(children.get(pid, ()))
    return rows, result


def usage(root):
    rows, pids = process_tree(root)
    if root not in rows or not pids:
        raise RuntimeError("Application process tree disappeared")
    pss = []
    for pid in pids:
        try:
            lines = Path(f"/proc/{pid}/smaps_rollup").read_text().splitlines()
            pss.append(int(next(line.split()[1] for line in lines if line.startswith("Pss:"))))
        except (PermissionError, FileNotFoundError, ProcessLookupError, StopIteration):
            pass
    ticks = rows[root][2] + sum(rows[p][1] + rows[p][2] for p in pids)
    return {"ticks": ticks, "rssMiB": sum(rows[p][3] for p in pids) * os.sysconf("SC_PAGE_SIZE") / 2**20,
            "pssMiB": sum(pss) / 1024 if len(pss) == len(pids) else None,
            "processes": sorted(rows[p][0] for p in pids)}


def trial(args, kind, output):
    output.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory(prefix="pi-palette-linux-") as tmp:
        home = Path(tmp)
        agent, project, profile = seed(home, 1)
        prefs = profile / "pi-desktop.json"
        config = json.loads(prefs.read_text())
        config.pop("currentProject", None)
        prefs.write_text(json.dumps(config))
        runtime = home / "runtime"
        runtime.mkdir(mode=0o700)
        env = dict(fixture_env(agent), HOME=tmp, XDG_CONFIG_HOME=str(home / ".config"),
                   XDG_RUNTIME_DIR=str(runtime), XAUTHORITY=os.environ["XAUTHORITY"],
                   DBUS_SESSION_BUS_ADDRESS=os.environ["DBUS_SESSION_BUS_ADDRESS"],
                   GDK_BACKEND="x11", LIBGL_ALWAYS_SOFTWARE="1")
        env.pop("WAYLAND_DISPLAY", None)
        cmd = ([args.native, "--agent-dir", agent, "--data-dir", profile]
               if kind == "native" else [args.electron, *(["--no-sandbox"] if os.geteuid() == 0 else []),
                                         "--disable-dev-shm-usage", f"--user-data-dir={profile}", args.upstream])
        log = output / "app.log"
        with log.open("w") as sink:
            app = subprocess.Popen([sys.executable, Path(__file__).resolve(), "--supervise", *cmd],
                                   env=env, cwd=project, stdout=sink, stderr=sink, start_new_session=True)
            try:
                def xdo(*parts, check=True):
                    return subprocess.run(["xdotool", *map(str, parts)], text=True, env=env,
                                          capture_output=True, check=check).stdout.strip()

                def until(read, label):
                    deadline = time.monotonic() + 30
                    while time.monotonic() < deadline and app.poll() is None:
                        value = read()
                        if value is not None:
                            return value
                        time.sleep(.10)
                    raise RuntimeError(f"{kind}: {label}; {log.read_text(errors='replace')[-1200:]}")

                def window():
                    _, pids = process_tree(app.pid)
                    for wid in xdo("search", "--onlyvisible", "--name", "pi [Dd]esktop", check=False).splitlines():
                        owner = xdo("getwindowpid", wid, check=False)
                        if owner.isdigit() and int(owner) in pids:
                            return wid

                wid = until(window, "no application window")
                xdo("windowsize", "--sync", wid, 1280, 800)
                xdo("windowmove", "--sync", wid, 0, 0)
                xdo("windowfocus", "--sync", wid)
                xdo("mousemove", 1240, 740)

                def capture():
                    return ImageGrab.grab(xdisplay=env["DISPLAY"]).crop((0, 0, 1280, 800)).convert("L")

                def distance(a, b):
                    return ImageStat.Stat(ImageChops.difference(a, b)).mean[0]

                def workspace():
                    image = capture()
                    stats = ImageStat.Stat(image)
                    return image if stats.mean[0] > 140 and stats.stddev[0] > 12 else None

                until(workspace, "light workspace did not render")
                time.sleep(1.5)
                closed = capture()
                closed.save(output / "workspace.png")
                xdo("key", "--clearmodifiers", "ctrl+k")

                def palette():
                    image = capture()
                    return image if distance(closed, image) > 10 else None

                until(palette, "Ctrl+K did not visibly open the palette")
                time.sleep(.5)
                opened = capture()
                opened.save(output / "palette.png")
                separation = distance(opened, closed)
                xdo("key", "--clearmodifiers", "Escape")

                def matches(image, expected, other):
                    return distance(image, expected) < separation * .35 and distance(image, other) > separation * .6

                until(lambda: True if matches(capture(), closed, opened) else None, "Escape did not close the palette")
                time.sleep(.75)
                samples = []
                start = usage(app.pid)
                began = time.monotonic()
                for step in range(8):
                    opening = step % 2 == 0
                    xdo("key", "--clearmodifiers", "ctrl+k" if opening else "Escape")
                    due = began + (step + 1) * args.interval
                    time.sleep(max(0, due - time.monotonic()))
                    frame = capture()
                    if not matches(frame, opened if opening else closed, closed if opening else opened):
                        frame.save(output / f"failed-step-{step}.png")
                        raise RuntimeError(f"{kind} lost the expected visible palette state at step {step + 1}")
                    samples.append(usage(app.pid))
                elapsed = time.monotonic() - began
                ticks = samples[-1]["ticks"] - start["ticks"]
                if ticks < 0:
                    raise RuntimeError("Process CPU accounting decreased")
                return {"client": kind, "seconds": elapsed, "cpuPercentOneCore": 100 * ticks / os.sysconf("SC_CLK_TCK") / elapsed,
                        "rssMiB": statistics.median(s["rssMiB"] for s in samples),
                        "pssMiB": statistics.median(s["pssMiB"] for s in samples) if all(s["pssMiB"] is not None for s in samples) else None,
                        "visibleTransitions": len(samples), "luminanceDifference": separation,
                        "start": start, "samples": samples}
            finally:
                _, pids = process_tree(app.pid)
                for pid in pids:
                    try:
                        os.kill(pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                try:
                    app.wait(timeout=8)
                except subprocess.TimeoutExpired:
                    app.kill()
                    app.wait()


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("--native", type=Path, default=Path("/usr/bin/pi-desktop"))
    p.add_argument("--electron", type=Path, required=True)
    p.add_argument("--upstream", type=Path, required=True, help="Built upstream Electron application")
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--pairs", type=int, default=5)
    p.add_argument("--interval", type=float, default=1.0)
    p.add_argument("--in-xvfb", action="store_true", help=argparse.SUPPRESS)
    args = p.parse_args()
    if args.pairs < 1 or args.interval <= 0:
        p.error("pairs and interval must be positive")
    if not args.in_xvfb:
        return subprocess.run(["xvfb-run", "-a", "-s", "-screen 0 1440x1000x24 -nolisten tcp", "dbus-run-session",
                               "--", sys.executable, __file__, *sys.argv[1:], "--in-xvfb"]).returncode
    runs = []
    for pair in range(args.pairs):
        order = ("native", "electron") if pair % 2 == 0 else ("electron", "native")
        for kind in order:
            run = trial(args, kind, args.out / f"{pair + 1}-{kind}")
            runs.append(dict(pair=pair + 1, **run))
            (args.out / "runs.json").write_text(json.dumps(runs, indent=2) + "\n")
            print(pair + 1, kind, run["rssMiB"], run["pssMiB"], run["cpuPercentOneCore"], flush=True)
    medians = {}
    for kind in ("native", "electron"):
        values = [r for r in runs if r["client"] == kind]
        medians[kind] = {key: statistics.median(r[key] for r in values) if all(r[key] is not None for r in values) else None
                         for key in ("rssMiB", "pssMiB", "cpuPercentOneCore")}
    report = {"pairs": args.pairs, "secondsBetweenKeys": args.interval, "window": [1280, 800],
              "workload": "Fresh light New chat, one recent project, warm up, then four Ctrl+K / Escape cycles. Both rendered states verified after every key.",
              "accounting": "Linux /proc, app plus all descendants and adopted helpers. CPU includes waited children; RSS sums shared pages per process. PSS counts shared pages proportionally when every process is readable. Xvfb and driver excluded.",
              "medians": medians}
    (args.out / "summary.json").write_text(json.dumps(report, indent=2) + "\n")
    return 0


if __name__ == "__main__":
    if sys.argv[1:2] == ["--supervise"]:
        raise SystemExit(supervise(sys.argv[2:]))
    raise SystemExit(main())
