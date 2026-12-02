"""Compare model/session search, Git diff scrolling, or file scrolling on two installed companions and equivalent desktop fixtures."""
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
from mobile_android_files import open_picker
from mobile_android_commands import open_menu
from mobile_library import run, write_session
from mobile_pairing import state
from review_resources import wait_for


def upstream_control(phone, predicate, *, scroll=False, tap=True):
    # Locate the original Compose control through its Android accessibility semantics.
    deadline = time.monotonic() + 18
    while time.monotonic() < deadline:
        phone.adb("shell", "uiautomator", "dump", "/data/local/tmp/pi-search-ui.xml")
        nodes = ET.fromstring(phone.adb("shell", "cat", "/data/local/tmp/pi-search-ui.xml"))
        for node in nodes.iter("node"):
            if predicate(node):
                left, top, right, bottom = map(int, re.findall(r"\d+", node.get("bounds")))
                point = ((left + right)//2, (top + bottom)//2)
                if tap:
                    phone.adb("shell", "input", "tap", *map(str, point))
                return point
        if scroll:
            phone.adb("shell","input","swipe","340","730","340","410","300")
        time.sleep(.25)
    raise AssertionError("Original companion control unavailable: "+str([(n.get("text"),n.get("content-desc")) for n in nodes.iter("node") if n.get("text") or n.get("content-desc")]))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("desktop", "worker", "upstream", "rust", "output"):
        parser.add_argument(name, type=Path)
    parser.add_argument("--adb", required=True)
    parser.add_argument("--adb-port", type=int, default=5037)
    parser.add_argument("--serial", required=True)
    parser.add_argument("--scenario", choices=("search","review","files","models","commands","tools","questions","questionnaire","image-review","attachment","incoming"), default="search")
    parser.add_argument("--image-review-package",type=Path,help="Checkout of pi-image-gen containing image_review")
    parser.add_argument("--questionnaire-packages",type=Path,help="Directory containing unpacked rpiv-ask-user-question and rpiv-config packages")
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
    if args.scenario == "image-review":
        if not args.image_review_package: parser.error("Supply --image-review-package")
        report["scenario"] = "Both installed apps display the same inline 1600x1000 cover. Alternate five taps between two decision labels with the keyboard closed. App PSS and CPU exclude the desktop and input driver."
    if args.scenario == "questionnaire":
        if not args.questionnaire_packages: parser.error("Supply --questionnaire-packages")
        report["scenario"] = "Both installed apps open the same three-question rpiv form. Tap the Build checkbox in the second question five times with the system keyboard closed."
    if args.scenario == "incoming":
        report["scenario"]=("Deliver three Android SEND_MULTIPLE intents from a separate application UID, "
                            "each with two 64 KiB text files. Discard twice and verify the third inbox banner. "
                            "Package PSS and CPU exclude the sender, desktop and driver.")
    if args.scenario == "attachment":
        report["scenario"] = ("Open the same 900x560 PNG from the posted image thumbnail three times and close it twice. "
                              "Warm up the thumbnail and viewer once before sampling. Verify the rendered chart at both sizes.")
    if args.scenario == "questions":
        report["scenario"] = ("Approve five successive real extension dialogs in an open session. "
                              "Verify the sixth card appears after all five answers reach the host. "
                              "Package CPU and PSS exclude the desktop, IME and input driver.")
    if args.scenario == "tools":
        report["scenario"] = "Toggle Visual answers five times in an open paired session. Check that the host saved each change. Android package CPU and PSS exclude the desktop and the input driver."
    if args.scenario == "review":
        report["scenario"] = ("Open the same 720-line untracked diff and swipe vertically five times. "
                              "Package CPU/PSS exclude the desktop, system compositor and input driver.")
    if args.scenario == "files":
        report["scenario"] = "Open a 720-line project text file and swipe vertically five times. Package CPU and PSS exclude the desktop, system compositor and input driver."
    if args.scenario == "commands":
        report["scenario"] = "Filter 128 project prompts plus the shared host catalog with five keyboard inputs. Samples exclude the IME, desktop and input driver."
    if args.scenario == "models":
        report["scenario"] = "Filter a registry of 129 models with five keyboard inputs. Package CPU and PSS exclude the desktop, IME and input driver."
    for name, package in packages.items():
        apk = getattr(args, name)
        phone.adb("install","-r",str(apk.resolve()))
        report["apk_sha256"][name] = hashlib.sha256(apk.read_bytes()).hexdigest()
        shell("am","force-stop",package)
    def scene(desktop, log, click, project, invite, port):
        expected = json.loads((project.parent/"expected.json").read_text())
        folder = Path(expected["mainSession"]).parent
        if args.scenario == "image-review":
            from image_review import install
            install(project.parent/"agent", args.image_review_package)
        if args.scenario == "questionnaire":
            from questionnaire import install
            packages_dir = args.questionnaire_packages
            install(project.parent/"agent", packages_dir/"rpiv-ask-user-question", packages_dir/"rpiv-config")
        if args.scenario == "questions":
            from mobile_dialog_fixture import install_repeated
            install_repeated(project.parent / "agent")
        if args.scenario == "models":
            path=project.parent/"agent/models.json"
            doc=json.loads(path.read_text())
            models=doc["providers"]["mock"]["models"]
            for n in range(128):
                models.append({**models[0],"id":f"bench/{n:03d}","name":"Needle Reasoner" if n==120 else f"Local Coder {n:03d}"})
            path.write_text(json.dumps(doc))
        elif args.scenario == "commands":
            prompts = project / ".pi/prompts"
            prompts.mkdir(parents=True, exist_ok=True)
            for n in range(128):
                prompt_name = "needle" if n == 120 else f"local-{n:03d}"
                (prompts / (prompt_name + ".md")).write_text("---\ndescription: " + ("Verify a release" if n == 120 else f"Inspect change {n:03d}") + "\n---\nRead $1.\n")
        elif args.scenario == "files":
            folder_source = project / "src"
            folder_source.mkdir()
            (folder_source / "checkpoints.txt").write_text("".join(f"Read checkpoint {n:04d}\n" for n in range(720)))
        elif args.scenario == "review":
            (project/"review-notes.txt").write_text("".join(f"Review checkpoint {n:04d}\n" for n in range(720)))
        elif args.scenario == "search":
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
            if args.scenario == "incoming":
                from mobile_android_incoming import share_files
                share_files(phone,package)
                discard=phone.find("Discard")
                shell("input","tap",*map(str,discard))
                wait_for(lambda:phone.locate("Discard") is None,desktop,"Share not discarded",log)
                time.sleep(args.warmup)
                def exercise(index):
                    if index%2:
                        x,y=map(str,discard)
                        shell("input","swipe",x,y,x,y,"100")
                        wait_for(lambda:phone.locate("Discard") is None,desktop,"Discard did not close the share",log)
                    else:
                        share_files(phone,package)
                        phone.find("Shared files" if name=="rust" else "Shared content is ready")
                data=sample(shell,package,args.seconds,ticks,exercise)
                phone.find("Discard")
                assert not list((Path(expected["desktopConfig"]).parent/"clipboard-images").glob("pi-clipboard-*"))
            elif args.scenario == "attachment":
                from mobile_attachment_fixture import chart_bounds
                if name == "rust": phone.open_fixture_project()
                phone.find("CLI alias",tap=True)
                phone.find("Review the release chart")
                def chart():
                    bounds = chart_bounds(phone.screen())
                    return bounds if bounds and bounds[2]-bounds[0]>40 else None
                thumb = wait_for(chart,desktop,"No rendered attachment thumbnail",log)
                point = ((thumb[0]+thumb[2])//2,(thumb[1]+thumb[3])//2)
                def tap(coords):
                    shell("input","tap",*map(str,coords))
                tap(point)
                def full():
                    area=chart()
                    return area if area and area[2]-area[0]>1.5*(thumb[2]-thumb[0]) else None
                wait_for(full,desktop,"Image did not open at full size",log)
                close = (phone.find("Back",exact_line=True) if name=="rust" else
                         upstream_control(phone,lambda n:n.get("content-desc")=="Close",tap=False))
                tap(close)
                phone.find("Review the release chart")
                time.sleep(args.warmup)
                data=sample(shell,package,args.seconds,ticks,lambda i:tap(close if i%2 else point))
                wait_for(full,desktop,"Final image was not visible",log)
            elif args.scenario in ("questionnaire","image-review"):
                if name == "rust": phone.open_fixture_project()
                phone.find("CLI alias",tap=True)
                if name == "rust":
                    phone.type_message("Prepare", visible="Prepare")
                    phone.tap_primary("Send")
                else:
                    upstream_control(phone, lambda n:n.get("class")=="android.widget.EditText")
                    shell("input","text","Prepare%sa%srelease")
                    upstream_control(phone,lambda n:n.get("content-desc")=="Send" or n.get("text")=="Send")
                review = args.scenario == "image-review"
                heading = "Cover review" if review else "Where should the change land"
                try:
                    phone.find(heading)
                except RuntimeError:
                    # The Kotlin client can briefly queue the first prompt after pairing.
                    # Its Retry control flushes that same message upon reconnect.
                    if not (review and name == "upstream" and phone.locate("Retry")): raise
                    phone.find("Retry",tap=True)
                    phone.find(heading)
                if "mInputShown=true" in shell("dumpsys","input_method"):
                    shell("input","keyevent","4")
                if review:
                    points = [phone.find(label) for label in ("Adjust colors","Approve")]
                else:
                    phone.find("Production",tap=True)
                    phone.find("Which checks should run")
                    points = [phone.find("Build")]
                def choose(index):
                    x,y=map(str,points[index % len(points)])
                    shell("input","swipe",x,y,x,y,"100")
                time.sleep(args.warmup)
                data=sample(shell,package,args.seconds,ticks,choose)
                phone.find("Cover review" if review else "Which checks should run")
            elif args.scenario == "questions":
                if name == "rust": phone.open_fixture_project()
                phone.find("CLI alias",tap=True)
                if name == "rust":
                    phone.find("Message",tap=True)
                else:
                    upstream_control(phone, lambda n:n.get("class")=="android.widget.EditText")
                shell("input","text","/approve-five")
                if name == "rust":
                    phone.tap_primary("Send")
                else:
                    upstream_control(phone, lambda n:n.get("content-desc")=="Send" or n.get("text")=="Send")
                phone.find("Review each change")
                if "mInputShown=true" in shell("dumpsys","input_method"):
                    shell("input","keyevent","4")
                if name == "rust":
                    point = phone.primary_position("Confirm")
                    assert point
                else:
                    point = upstream_control(phone, lambda n:n.get("text")=="Confirm", tap=False)
                time.sleep(args.warmup)
                data=sample(shell,package,args.seconds,ticks,lambda i:shell("input","tap",*map(str,point)))
                phone.find("All changes approved")
            elif args.scenario == "tools":
                if name == "rust":
                    phone.open_fixture_project()
                phone.find("CLI alias",tap=True)
                if name == "rust":
                    open_menu(phone)
                    phone.find("Tools and capabilities",tap=True,scroll=True)
                    point = phone.find("Visual answers")
                else:
                    upstream_control(phone,lambda n:n.get("content-desc")=="Commands")
                    upstream_control(phone,lambda n:n.get("text") in ("/tools","Tools and capabilities"),scroll=True)
                    phone.find("Visual answers")
                    point = upstream_control(phone,lambda n:n.get("content-desc")=="Visual answers",tap=False)
                config = Path(expected["desktopConfig"])
                def selected():
                    return "pi-ui" in json.loads(config.read_text()).get("sessionCapabilities",{}).get(expected["aliasSession"], [])
                assert not selected()
                def exercise(index):
                    shell("input","tap",*map(str,point))
                    wait_for(lambda:selected()==(index%2==0),desktop,"Missing capability toggle",log,timeout=3)
                time.sleep(args.warmup)
                data=sample(shell,package,args.seconds,ticks,exercise)
            elif args.scenario in ("commands", "models"):
                commands = args.scenario == "commands"
                if name == "rust": phone.open_fixture_project()
                phone.find("CLI alias",tap=True)
                if name == "rust":
                    if commands:
                        open_menu(phone)
                    else:
                        phone.find("Model",tap=True)
                    phone.find("Search commands" if commands else "Search models",tap=True)
                else:
                    upstream_control(phone,lambda n:n.get("content-desc")=="Commands" if commands else n.get("text")=="Model")
                    upstream_control(phone,lambda n:n.get("class")=="android.widget.EditText")
                wait_for(lambda:"mInputShown=true" in shell("dumpsys","input_method"),desktop,"Model search IME did not open",log)
                time.sleep(args.warmup)
                data=sample(shell,package,args.seconds,ticks,lambda i:shell("input","text",("n","e","e","d","le")[i]))
                shell("input","keyevent","4")
                phone.find("Verify a release" if commands else "Needle Reasoner")
                assert not phone.locate("Inspect change" if commands else "Local Coder")
            elif args.scenario in ("review", "files"):
                if name=="rust":
                    phone.open_fixture_project()
                phone.find("CLI alias",tap=True)
                if args.scenario == "files":
                    if name == "rust":
                        open_picker(phone)
                    else:
                        upstream_control(phone, lambda n:n.get("content-desc")=="Mention files")
                    phone.find("src",tap=True)
                    phone.find("checkpoints.txt")
                    if name == "rust":
                        phone.find("View",tap=True)
                    else:
                        upstream_control(phone, lambda n:n.get("content-desc")=="Preview file")
                elif name=="rust":
                    phone.find("Review",tap=True)
                else:
                    phone.find("CLI alias")
                    upstream_control(phone, lambda n:n.get("content-desc")=="Session")
                    # The Changes section is followed by the file-count row.
                    upstream_control(phone, lambda n:bool(re.search(r"^\d+ · \+\d+ −\d+$",n.get("text",""))) or n.get("text")=="Review working tree",scroll=True)
                if args.scenario == "review":
                    phone.find("review-notes.txt",tap=True,scroll=True)
                phone.find("checkpoint")
                before=phone.screen()
                time.sleep(args.warmup)
                data=sample(shell,package,args.seconds,ticks,
                            lambda _:shell("input","swipe","300","775","300","393","285"))
                phone.find("checkpoint")
                # Read vertical positions from the same code column after scrolling.
                def numbers(frame):
                    return [int(w["text"]) for w in phone.words(screen=frame) if re.fullmatch(r"\d{4}",w["text"])]
                initial,final=numbers(before),numbers(phone.screen())
                assert initial and final and min(final)>min(initial), (initial,final)
            else:
                if name == "rust":
                    phone.find("project",exact_line=True)
                    phone.open_inbox_search("Disconnect")
                else:
                    upstream_control(phone,lambda n:n.get("content-desc")=="Search sessions")
                phone.find("Search sessions",tap=True)
                wait_for(lambda:"mInputShown=true" in shell("dumpsys","input_method"),desktop,"Search IME did not open",log)
                time.sleep(args.warmup)
                data=sample(shell,package,args.seconds,ticks,lambda i:shell("input","text",("n","e","e","d","le")[i]))
                phone.find("Release verification")
                assert phone.locate("Saved discussion") is None
            if pair==0:
                (args.output.parent/f"{args.scenario}-{name}.png").write_bytes(phone.screen())
            report["runs"].append({"application":name,**data})
            print(name, data["median_pss_mib"], data["cpu_percent_one_core"],flush=True)
        except Exception:
            (args.output.parent/f"{args.scenario}-{name}-diagnostic.png").write_bytes(phone.screen())
            raise
        finally:
            shell("am","force-stop",package)
            phone.adb("reverse","--remove",route)
    shell("wm","dismiss-keyguard")
    for pair in range(args.pairs):
        for name in (("upstream","rust") if pair%2==0 else ("rust","upstream")):
            from mobile_attachment_fixture import history
            if args.scenario == "image-review":
                from image_review import model
                with model() as provider:
                    run(args.desktop.resolve(),args.worker.resolve(),provider_port=provider.server_port,android_window=scene,
                        worker_env={"KITTY_WINDOW_ID":"1","TERM":"xterm-kitty"})
            elif args.scenario == "questionnaire":
                from questionnaire import model
                with model() as provider:
                    run(args.desktop.resolve(),args.worker.resolve(),provider_port=provider.server_port,android_window=scene)
            else:
                run(args.desktop.resolve(),args.worker.resolve(),android_window=scene,
                    alias_history=history if args.scenario == "attachment" else None)
            args.output.write_text(json.dumps(report,indent=2)+"\n")
    report["medians"]={name:{key:statistics.median(r[key] for r in report["runs"] if r["application"]==name)
                             for key in ("median_pss_mib","cpu_percent_one_core")} for name in packages}
    args.output.write_text(json.dumps(report,indent=2)+"\n")


if __name__=="__main__":
    main()
