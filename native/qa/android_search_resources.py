"""Compare local session searches on installed companions paired to identical desktop fixtures."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import statistics
import time
import xml.etree.ElementTree as ET

from android_resources import sample
from mobile_android_window import Phone
from mobile_library import run, write_session
from mobile_pairing import state
from review_resources import wait_for


def upstream_search(phone):
    # The Compose search icon exposes its localized content description to Android.
    deadline = time.monotonic() + 18
    while time.monotonic() < deadline:
        phone.adb("shell", "uiautomator", "dump", "/data/local/tmp/pi-search-ui.xml")
        nodes = ET.fromstring(phone.adb("shell", "cat", "/data/local/tmp/pi-search-ui.xml"))
        for node in nodes.iter("node"):
            if node.get("content-desc") == "Search sessions":
                left, top, right, bottom = map(int, re.findall(r"\d+", node.get("bounds")))
                phone.adb("shell", "input", "tap", str((left + right)//2), str((top + bottom)//2))
                return
        time.sleep(.25)
    raise AssertionError("The original companion did not expose the inbox search button")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("desktop", "worker", "upstream", "rust", "output"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--adb", required=True)
    parser.add_argument("--adb-port", type=int, default=5037)
    parser.add_argument("--serial", required=True)
    parser.add_argument("--pairs", type=int, default=3)
    parser.add_argument("--seconds", type=float, default=12)
    parser.add_argument("--warmup", type=float, default=7)
    args = parser.parse_args()
    if args.pairs < 1 or args.seconds <= 0 or args.warmup < 0:
        parser.error("Pairs and duration must be positive, warmup nonnegative")
    phone = Phone(args.adb, args.serial, args.adb_port)
    def shell(*words):
        return phone.adb("shell", *words).decode().strip()
    packages = {"rust":"dev.pi.remote.rust", "upstream":"dev.pi.remote"}
    args.output.parent.mkdir(parents=True, exist_ok=True)
    ticks = int(shell("getconf", "CLK_TCK"))
    report = {"device":shell("getprop","ro.build.fingerprint"), "apk_sha256":{}, "clock_ticks_per_s":ticks,
              "warmup_s":args.warmup, "scenario":"Type needle over five IME input events in the paired inbox. "
              "Search 130 shared sessions, including one matching preview. Samples include all package processes "
              "and exclude the IME, desktop and input driver.", "runs":[]}
    for name, package in packages.items():
        apk = getattr(args, name)
        phone.adb("install","-r",str(apk.resolve()))
        report["apk_sha256"][name] = hashlib.sha256(apk.read_bytes()).hexdigest()
        shell("am","force-stop",package)
    def scene(desktop, log, click, project, invite, port):
        expected = json.loads((project.parent/"expected.json").read_text())
        folder = Path(expected["mainSession"]).parent
        for n in range(128):
            title, preview = (("Release verification","Amber needle checklist") if n == 0 else
                              (f"Saved discussion {n:03d}",f"Review build input {n:03d}"))
            write_session(folder/f"example-{n:03d}.jsonl",project,1,title,preview,"Complete")
        package = packages[name]
        route = "tcp:" + str(port)
        phone.adb("reverse",route,route)
        try:
            assert shell("pm","clear",package) == "Success"
            link=invite.read_text().strip()
            assert re.fullmatch(r"pidesk://pair#[A-Za-z0-9_=-]+",link)
            phone.adb("shell","sh",input=("am start -W -a android.intent.action.VIEW -d '"+link+"' -p "+package+"\n").encode())
            if name == "rust":
                phone.find("Pair desktop",tap=True,exact_line=True)
            wait_for(lambda: any(d["state"]=="online" for d in state(desktop,log,running=True)["devices"]),
                     desktop,"No connected fixture phone",log)
            click("Mobile share "+str(project))
            if name == "rust":
                phone.find("project",exact_line=True)
                phone.open_inbox_search("Disconnect")
            else:
                upstream_search(phone)
            phone.find("Search sessions",tap=True)
            wait_for(lambda:"mInputShown=true" in shell("dumpsys","input_method"),desktop,"Search IME did not open",log)
            time.sleep(args.warmup)
            data=sample(shell,package,args.seconds,ticks,lambda i:shell("input","text",("n","e","e","d","le")[i]))
            phone.find("Release verification")
            assert phone.locate("Saved discussion") is None
            if pair==0:
                (args.output.parent/f"search-{name}.png").write_bytes(phone.screen())
            report["runs"].append({"application":name,**data})
            print(name, data["median_pss_mib"], data["cpu_percent_one_core"],flush=True)
        except Exception:
            (args.output.parent/f"search-{name}-diagnostic.png").write_bytes(phone.screen())
            raise
        finally:
            shell("am","force-stop",package)
            phone.adb("reverse","--remove",route)
    shell("wm","dismiss-keyguard")
    for pair in range(args.pairs):
        for name in (("upstream","rust") if pair%2==0 else ("rust","upstream")):
            run(args.desktop.resolve(),args.worker.resolve(),android_window=scene)
            args.output.write_text(json.dumps(report,indent=2)+"\n")
    report["medians"]={name:{key:statistics.median(r[key] for r in report["runs"] if r["application"]==name)
                             for key in ("median_pss_mib","cpu_percent_one_core")} for name in packages}
    args.output.write_text(json.dumps(report,indent=2)+"\n")


if __name__=="__main__":
    main()
