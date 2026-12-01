"""Compare installed Android companions at their unpaired home screens on a clean QA emulator."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import statistics
import subprocess
import time


def sample(shell, package, seconds, ticks_per_second, exercise=None):
    def pids(package):
        found = {}
        for line in shell("ps", "-A", "-o", "PID,NAME").splitlines()[1:]:
            pid, name = line.split(maxsplit=1)
            if name == package or name.startswith(package + ":"):
                found[name] = int(pid)
        assert package in found, package
        return found

    def cpu_ticks(pid):
        stat = shell("cat", f"/proc/{pid}/stat")
        fields = stat.rsplit(")", 1)[1].split()
        return int(fields[11]) + int(fields[12])

    def pss_kib(pid):
        dump = shell("dumpsys", "meminfo", "--local", str(pid))
        row = re.search(r"^\s*TOTAL(?: PSS)?:\s*([\d,]+)\b", dump, re.MULTILINE)
        if not row:
            raise ValueError("No TOTAL PSS for the app process in dumpsys meminfo")
        return int(row[1].replace(",", ""))

    proc = pids(package)
    ticks = sum(cpu_ticks(pid) for pid in proc.values())
    start = time.monotonic()
    samples = []
    for index in range(5):
        until = start + index * seconds / 4
        time.sleep(max(0., until - time.monotonic()))
        if exercise is not None:
            exercise(index)
        samples.append(sum(pss_kib(pid) for pid in proc.values()) / 1024)
    end_ticks = sum(cpu_ticks(pid) for pid in proc.values())
    elapsed = time.monotonic() - start
    assert pids(package) == proc
    return {
        "elapsed_s": round(elapsed, 3),
        "processes": list(proc),
        "pss_mib": samples,
        "median_pss_mib": round(statistics.median(samples), 3),
        "cpu_ticks": end_ticks - ticks,
        "cpu_percent_one_core": round(100 * (end_ticks - ticks) / ticks_per_second / elapsed, 3),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("upstream", type=Path)
    parser.add_argument("rust", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--adb", type=Path, required=True)
    parser.add_argument("--serial", required=True)
    parser.add_argument("--adb-port", type=int, default=5037)
    parser.add_argument("--seconds", type=float, default=12)
    parser.add_argument("--warmup", type=float, default=7)
    parser.add_argument("--pairs", type=int, default=3)
    args = parser.parse_args()
    if args.seconds <= 0 or args.warmup < 0 or args.pairs < 1:
        parser.error("Pairs and duration must be positive, warmup nonnegative")
    args.output.parent.mkdir(parents=True, exist_ok=True)
    adb = [str(args.adb), "-P", str(args.adb_port), "-s", args.serial]

    def shell(*args):
        return subprocess.check_output([*adb, "shell", *args], text=True, timeout=20).strip()

    # These profiles are disposable. Clear both packages once so neither resumes a prior pairing.
    if shell("getprop", "ro.kernel.qemu") != "1":
        parser.error("The fresh-profile benchmark clears the two app profiles on its test emulator")
    packages = {"upstream": "dev.pi.remote", "rust": "dev.pi.remote.rust"}
    activities = {}
    hashes = {}
    for app, path in [("upstream", args.upstream), ("rust", args.rust)]:
        package = packages[app]
        subprocess.run([*adb, "install", "-r", str(path.resolve())], check=True, timeout=90)
        assert shell("pm", "clear", package) == "Success"
        activities[app] = shell("cmd", "package", "resolve-activity", "--brief", "-a",
                                "android.intent.action.MAIN", "-c", "android.intent.category.LAUNCHER",
                                package).splitlines()[-1]
        assert activities[app].startswith(package + "/"), activities
        hashes[app] = hashlib.sha256(path.read_bytes()).hexdigest()

    ticks_per_second = int(shell("getconf", "CLK_TCK"))
    shell("wm", "dismiss-keyguard")
    report = {"device": shell("getprop", "ro.build.fingerprint"), "apk_sha256": hashes,
              "scenario": "Foreground, unpaired companion on a dedicated emulator, network idle, screen awake",
              "warmup_s": args.warmup, "clock_ticks_per_s": ticks_per_second,
              "memory_source": "Sum of TOTAL PSS from dumpsys meminfo --local for each package process",
              "cpu_source": "Delta of package process utime + stime in /proc/PID/stat, one logical core = 100%",
              "runs": []}
    for pair in range(args.pairs):
        order = ("upstream", "rust") if pair % 2 == 0 else ("rust", "upstream")
        for app in order:
            package = packages[app]
            for peer in packages.values():
                shell("am", "force-stop", peer)
            launch = shell("am", "start", "-W", "-n", activities[app])
            assert "Status: ok" in launch, launch
            time.sleep(args.warmup)
            focus = shell("dumpsys", "window")
            assert any(package + "/" in line for line in focus.splitlines() if "mCurrentFocus=" in line), package
            if pair == 0:
                screen = subprocess.check_output([*adb, "exec-out", "screencap", "-p"], timeout=8)
                args.output.with_name(f"android-unpaired-{app}.png").write_bytes(screen)
            row = {"application": app, **sample(shell, package, args.seconds, ticks_per_second)}
            print(app, row["median_pss_mib"], row["cpu_percent_one_core"], flush=True)
            report["runs"].append(row)
            shell("am", "force-stop", package)
            args.output.write_text(json.dumps(report, indent=2) + "\n")
    report["medians"] = {}
    for app in packages:
        runs = [row for row in report["runs"] if row["application"] == app]
        report["medians"][app] = {
            metric: statistics.median(row[metric] for row in runs)
            for metric in ("median_pss_mib", "cpu_percent_one_core")
        }
    args.output.write_text(json.dumps(report, indent=2) + "\n")


if __name__ == "__main__":
    main()
