"""Compare webpage annotations or the four share actions, including WebKit's native XPC helpers."""
import argparse
import hashlib
import json
import os
import platform
import select
import statistics
import subprocess
import tempfile
import time
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

from PIL import Image
from browser_annotations import PAPER, server
from browser_resources import native_bundle, run, screen_locked, usage
from paste_resources import file_digest
from resources import ROOT, window
from review_multifile_resources import set_window
from review_resources import REFERENCE

GEOMETRY = {"X": 36, "Y": 60, "Width": 1230, "Height": 720}
NOTE = "Check heading spacing"


class BrowserActions:
    electron_entry = ROOT / "out/main/index.js"

    def __init__(self, site, sharing=False, expand=False, dividers=False, shortcuts=False, appkit=None, address=False):
        self.site, self.sharing, self.expand, self.dividers = site, sharing, expand, dividers
        self.shortcuts = shortcuts
        self.address = address
        if shortcuts or address:
            self.electron_entry = ROOT/"native/qa/browser_keys_host.mjs"
            self.appkit = appkit

    def setup(self, root, profile, env):
        self.site.frame_sizes.clear()
        set_window(profile, GEOMETRY)
        viewport = profile / "native-browser/viewport.json"
        viewport.parent.mkdir(exist_ok=True)
        viewport.write_text(json.dumps(dict(kind="fixed",width=480,height=320)))
        env.update(PI_DESKTOP_E2E="1", PI_DESKTOP_E2E_PROJECT=str(root/"project"))
        if self.address:
            from browser_address import visits, bookmarks
            base = f"http://127.0.0.1:{self.site.server_port}"
            self.site.observe_addresses=True
            self.site.address_loads.clear()
            history=json.dumps(visits(base),ensure_ascii=False)
            (profile/"native-browser/history.json").write_text(history)
            source=root/"visits.json"
            source.write_text(history)
            env["PI_ADDRESS_VISITS"]=str(source)
            (profile/"browser-bookmarks.json").write_text(json.dumps(bookmarks(base),ensure_ascii=False))
        if self.shortcuts or self.address:
            fifo = root/"reference-keys.fifo"
            os.mkfifo(fifo,0o600)
            env["PI_REFERENCE_KEY_PIPE"]=str(fifo)
            env["PI_REFERENCE_APPKIT"]=str(self.appkit)

    def measure(self, kind, root, pid, send, wait, log, driver, base, seconds, warmup):
        native = kind == "rust"

        def reference(cmd, prefix):
            send(cmd)
            if not select.select([driver.stdout], [], [], 16)[0]:
                raise RuntimeError("Timed out waiting for " + cmd + ": " + (root/"errors.log").read_text()[-700:])
            line = driver.stdout.readline().strip()
            if not line.startswith(prefix):
                raise RuntimeError((cmd, line, (root/"errors.log").read_text()[-900:]))
            return line[len(prefix):]

        def status(prefix, command, predicate):
            offset = log.stat().st_size
            def ready():
                send(command)
                with log.open("rb") as f:
                    f.seek(offset)
                    for line in reversed(f.read().split(b"\n")[:-1]):
                        if line.startswith(prefix):
                            value = json.loads(line[len(prefix):])
                            if value and predicate(value):
                                return value
                return None
            return wait(ready, command)

        def browser(check):
            return status(b"PI_BROWSER ", "BROWSER_STATUS", check)

        def click(label):
            offset = log.stat().st_size
            def visible():
                send("TARGET_CURRENT " + label)
                with log.open("rb") as f:
                    f.seek(offset)
                    return ("PI_TARGET_CURRENT " + label + " true").encode() in f.read().splitlines()
            wait(visible, label)
            send("CLICK " + label)

        if native:
            click("Browser")
            click("Address or search")
            send("SELECT_ALL\nTYPE " + base + "notes\nENTER")
            title = "海岸观察手记" if self.shortcuts or self.address else "North shore survey" if self.sharing else "Field notes"
            browser(lambda s: s["loaded"] and s["title"] == title)
        else:
            if self.address: reference("ADDRESS_FIXTURE","ADDRESS_SEEDED")
            reference("ANNOTATION_VIEWPORT", "VIEWPORT_READY")
            reference("OPEN", "PANEL_READY")
            send(base+"notes")
            reference("ANNOTATION_READY", "PAGE_READY")
        wait(lambda: (480,320) in self.site.frame_sizes, "Page CSS viewport reached 480 × 320")
        wait(lambda: window(pid), "Visible window")
        time.sleep(warmup)
        bounds = window(pid)

        def share_page():
            from browser_share import BODY, QUOTE
            widths=[]
            if native:
                if self.expand:
                    split=browser(lambda s: not s["expanded"] and s["panelRect"][2]>200)
                    widths.append(split["panelRect"][2])
                    click("Expand browser over chat")
                    wide=browser(lambda s:s["expanded"] and s["id"]==split["id"] and s["panelRect"][2]>widths[0]+140)
                    widths.append(wide["panelRect"][2])
                for label in ("Selected text","Page content","Screenshot","Console & network errors"):
                    click("Send to chat")
                    click(label)
                    if label in ("Page content","Screenshot"):
                        pattern="pi-clipboard-browser-page-*.md" if label=="Page content" else "pi-clipboard-browser-screenshot-*.jpg"
                        path=wait(lambda:next((root/"profile/clipboard-images").glob(pattern),None),"Saved "+label)
                        if label=="Page content": md=path
                        else: jpeg=path
                    else:
                        marker="North shore transect" if label=="Selected text" else "Water warning"
                        state=status(b"PI_ADAPTER ","ADAPTER_STATUS",lambda v:marker in v.get("draft",""))
                        if self.expand and label=="Selected text":
                            restored=browser(lambda s:not s["expanded"] and s["id"]==split["id"] and abs(s["panelRect"][2]-widths[0])<=2)
                            widths.append(restored["panelRect"][2])
                caption=state["draft"]
            else:
                result=json.loads(reference("SHARE_EXPANDED" if self.expand else "SHARE_COMPOSER","SHARED "))
                widths=result.get("stageWidths",[])
                caption="\n".join(result["captions"])
                md,jpeg=Path(result["markdown"]),Path(result["image"])
            for token in (QUOTE.replace("\n","\n> "),"Water warning","Sample error","POST 503","GET 404"):
                assert token in caption,(kind,token,caption)
            body=md.read_text()
            assert BODY in body and "FOOTER_FIXTURE" not in body and "HIDDEN_FIXTURE" not in body,body
            with Image.open(jpeg) as img:
                assert img.format=="JPEG" and img.size==(960,640),(img.format,img.size)
                color=img.convert("RGB").getpixel((3,3))
                assert max(abs(v-w) for v,w in zip(color,PAPER))<4,color
            if self.expand:
                assert len(widths)==3 and widths[1]>widths[0]+140 and abs(widths[2]-widths[0])<=2,widths
            return {**({"stageWidths":widths} if self.expand else {}),
                    "actionSeconds":round(time.monotonic()-started,3),"jpegPixels":[960,640],
                    "jpegSha256":file_digest(jpeg),"markdownSha256":file_digest(md),"actions":4}

        def keyboard():
            from browser_shortcuts import press
            if native:
                def observed(check, label):
                    deadline = time.monotonic()+4
                    while time.monotonic()<deadline:
                        if check(): return
                        time.sleep(.01)
                    raise RuntimeError(label)
                def line_after(offset, expected):
                    with log.open("rb") as stream:
                        stream.seek(offset)
                        return expected.encode() in stream.read().splitlines()
                widths,zooms,matches=[],[],[]
                for key, factor in [("=",1.1),("=",1.25),("-",1.1),("0",1.)]:
                    step=time.monotonic()
                    press(send,key,page=True,cmd=True)
                    observed(lambda:abs(self.site.frame_sizes[-1][0]-480/factor)<=2,"WebKit CSS viewport after zoom")
                    widths.append(self.site.frame_sizes[-1][0])
                    zooms.append(factor)
                    time.sleep(max(0,.12-(time.monotonic()-step)))
                offset=log.stat().st_size
                press(send,"f",page=True,cmd=True)
                observed(lambda:line_after(offset,"PI_BROWSER_FIND_OPEN"),"Open Find")
                for ch in "shore":
                    press(send,ch)
                    time.sleep(.05)
                for key,ordinal in [(None,1),("Enter",2),("Shift+Enter",1)]:
                    if key: press(send,"Enter",shift=key.startswith("Shift"))
                    observed(lambda:line_after(offset,f'PI_BROWSER_FIND ["shore",{ordinal},2]'),"Find ordinal "+str(ordinal))
                    matches.append([ordinal,2])
                    offset=log.stat().st_size
                press(send,"Escape")
                observed(lambda:line_after(offset,"PI_BROWSER_FIND_CLOSED"),"Dismiss Find")
                data=dict(zooms=zooms,cssWidths=widths,matches=matches)
            else:
                data=json.loads(reference("BROWSER_KEYS","BROWSER_KEYS "))
            assert data["zooms"]==[1.1,1.25,1.1,1.] and data["matches"]==[[1,2],[2,2],[1,2]],data
            return {**data,"actionSeconds":round(time.monotonic()-started,3)}

        def address_choice():
            from browser_address import measure_choice
            return measure_choice(native, send, reference, log, self.site, started)

        def annotate():
            if native:
                click("Annotate page")
                def frame(s):
                    a = s.get("annotation")
                    return a and a["surface"] and a["editor"]
                a = browser(frame)["annotation"]
                x, y, w, h = a["surface"]
                assert a["logical"] == [480.,320.] and abs(w-480)<1 and abs(h-320)<1, a
                for kind_, dx, dy in (("move",96,90),("down",96,90),("move",312,154),("up",312,154)):
                    send(f"POINTER {kind_} {x+dx} {y+dy} left 0")
                click("Browser annotation comment")
                send("TYPE " + NOTE + "\nENTER")
                browser(lambda s: frame(s) and s["annotation"]["editor"]["items"] == 1)
                click("Add browser annotations to chat")
                receipt = status(b"PI_ADAPTER ", "ADAPTER_STATUS", lambda s: NOTE in s.get("draft",""))
                caption = receipt["draft"]
                path = wait(lambda: next((root/"profile/clipboard-images").glob("*browser-annotations*.png"),None),
                            "Saved native PNG")
            else:
                receipt = json.loads(reference("ANNOTATION_EXPORT", "ANNOTATION_SAVED "))
                caption, path = receipt["text"], Path(receipt["path"])
            assert NOTE in caption and "216×64" in caption and "(96, 90)" in caption, caption
            with Image.open(path) as image:
                image.load()
                pixels = image.convert("RGB")
                counts = {color:n for n,color in pixels.getcolors(pixels.width * pixels.height)}
                assert counts.get(PAPER,0) > 500, counts.get(PAPER)
                assert any(n>50 and r>210 and g<100 and b<100 for (r,g,b),n in counts.items())
                size = list(image.size)
            return {"actionSeconds":round(time.monotonic()-started,3), "compositePixels":size,
                    "pngSha256":hashlib.sha256(path.read_bytes()).hexdigest()}

        def drag():
            from shell_widths import measure_dividers
            return measure_dividers(native,send,wait,status,reference,root/"profile",log,started)

        before, _, _, initial_helpers = usage(pid)
        samples, cpu, helpers = [], {}, dict(initial_helpers)
        started = time.monotonic()
        with ThreadPoolExecutor(max_workers=1) as pool:
            action = pool.submit(address_choice if self.address else keyboard if self.shortcuts else drag if self.dividers else share_page if self.sharing else annotate)
            while time.monotonic()-started < seconds:
                time.sleep(.28)
                now, rss, physical, services = usage(pid)
                helpers.update(services)
                for p,v in now.items():
                    group = services.get(p, "app" if p == pid else "app children")
                    cpu[group] = cpu.get(group,0.) + max(0., v-before.get(p,0.))
                before = now
                samples.append(dict(at=round(time.monotonic()-started,3), rssMiB=round(rss,2),
                                    physicalMiB=round(physical,2), processes=len(now)))
                if action.done() and action.exception():
                    action.result()
            receipt = action.result()
        elapsed = time.monotonic()-started
        assert receipt["actionSeconds"] < seconds-1, receipt
        if native:
            assert any(name.endswith(".WebContent") for name in helpers.values()), helpers
        elif self.shortcuts or self.address:
            errors = (root/"errors.log").read_text(errors="replace")
            assert "ERR_MODULE_NOT_FOUND" not in errors and "session-preview.exit error" not in errors, errors[-1600:]
        return dict(receipt, window=bounds, seconds=round(elapsed,3), samples=samples,
                    cpuByGroupSeconds={k:round(v,3) for k,v in cpu.items()}, helpers=sorted(set(helpers.values())),
                    cpuPercentOneCore=round(100*sum(cpu.values())/elapsed,3),
                    physicalMiB=statistics.median(s["physicalMiB"] for s in samples),
                    sampledPeakPhysicalMiB=max(s["physicalMiB"] for s in samples))


def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument("binary", type=Path)
    p.add_argument("out", type=Path)
    p.add_argument("--pairs",type=int,default=3)
    p.add_argument("--seconds",type=float,default=8)
    p.add_argument("--electron-first",action="store_true")
    p.add_argument("--share",action="store_true",help="Send selection, page text, screenshot and logs to the active draft")
    p.add_argument("--expand",action="store_true",help="Expand the browser before sharing and verify restoration of the split view")
    p.add_argument("--dividers",action="store_true",help="Resize a live browser using three five-step drags")
    p.add_argument("--shortcuts",action="store_true",help="Send real browser key events for zoom and Find")
    p.add_argument("--address",action="store_true",help="Type into the address list and navigate with 400 history entries")
    args = p.parse_args()
    if sum((args.dividers,args.shortcuts,args.address,args.share or args.expand))>1: p.error("Choose one interaction workload")
    if args.expand: args.share=True
    binary = args.binary.resolve()
    args.out.parent.mkdir(parents=True,exist_ok=True)
    from browser_share import serve as share_site
    from browser_shortcuts import server as keyboard_site
    site_fixture=keyboard_site if args.shortcuts or args.address else share_site if args.share else server
    with tempfile.TemporaryDirectory(prefix="pi-browser-comparison-") as tmp, site_fixture() as site:
        root = Path(tmp).resolve()
        appkit = None
        if args.shortcuts or args.address:
            node = Path(subprocess.check_output(["node","-p","process.execPath"],text=True).strip())
            include = node.resolve().parents[1]/"include/node"
            appkit = root/"browser_keys_appkit.node"
            subprocess.run(["xcrun","clang","-bundle","-fobjc-arc","-undefined","dynamic_lookup",
                            "-framework","AppKit","-I",include,ROOT/"native/qa/browser_keys_appkit.m",
                            "-o",appkit],check=True)
        bundles = {"rust": native_bundle(root,binary,clone=True), "electron":ROOT/"node_modules/electron/dist/Electron.app"}
        site.seen, site.laid_out = [], set()
        result = {"reference":REFERENCE, "referenceMainSha256":file_digest(BrowserActions.electron_entry),
                  "desktopQaSha256":file_digest(binary), "macOS":platform.mac_ver()[0],
                  "host":subprocess.check_output(["sysctl","-n","machdep.cpu.brand_string"],text=True).strip(),
                  "screenLocked":screen_locked(),"viewport":[480,320],"requestedWindow":GEOMETRY,"runs":[],
                  "scenario":"Warm browser, first capture, same 216 × 64 area and note, save and insert into composer, validate PNG. CPU over full interval; median and sampled peak physical footprint include child processes and attributable WebKit services. Provider and input driver excluded."}
        if args.share:
            result["scenario"]="Warm 480 × 320 viewport. Four real toolbar actions insert a selected quote, visible text as Markdown, a viewport JPEG and warnings/errors. Both clients must produce the content and real files. CPU over the whole interval and process-tree physical footprint include attributable WebKit services. Input driver and fixture server excluded."
        if args.expand:
            result["scenario"]+=" The browser is expanded before inserting the quote. Widths record split, expanded and automatically restored panel bounds."
        if args.dividers:
            result["scenario"]="Three drags of the browser divider in the same sized window and fixed 480 × 320 CSS viewport. Moves use the same 50 ms pacing in both clients. Both render and verify all fifteen intermediate widths and persist each final width. Full interval process-group CPU and physical footprint include attributable system webview processes."
        if args.shortcuts or args.address:
            result["referencePreviewSha256"] = file_digest(ROOT/"out/main/preview.mjs")
            result["cpuCounter"] = "Per-process user time plus system time from proc_pid_rusage v0, converted from Mach ticks."
            result["scenario"]="Both applications receive AppKit key-down and key-up events in their own window. Four zoom changes at 120 ms spacing in the same 480 × 320 viewport, Find, five letters 50 ms apart, next, previous and Escape. Each CSS viewport and match ordinal is verified. CPU over the whole interval and process-tree physical footprint include attributable system WebKit services."
        if args.address:
            result["scenario"]="400 local visit records and two bookmarks, same loaded 480 × 320 page. AppKit Command+L from the page, type five letters 50 ms apart, verify eight choices, wrap the selection with three arrow keys and use Enter to load the bookmarked document. Both clients must deliver its real load receipt. Process-tree physical footprint and CPU include attributable WebKit services."
        for pair in range(args.pairs):
            kinds = ["electron","rust"] if (pair%2 == 1) != args.electron_first else ["rust","electron"]
            for kind in kinds:
                trial = root/f"{pair}-{kind}"
                trial.mkdir()
                data = run(kind,trial,bundles[kind],site,args.seconds,.8,BrowserActions(site,args.share,args.expand,args.dividers,args.shortcuts,appkit,args.address))
                result["runs"].append(dict(data,kind=kind,pair=pair+1))
                args.out.write_text(json.dumps(result,indent=2)+"\n")
                print(kind,pair+1,data["physicalMiB"],data["cpuPercentOneCore"],flush=True)
        for key in ("X","Y","Width","Height"):
            sizes = [r["window"][key] for r in result["runs"]]
            assert max(sizes)-min(sizes)<=1, (key,sizes)
        result["medians"] = {k:{metric:statistics.median(r[metric] for r in result["runs"] if r["kind"]==k)
                               for metric in ("physicalMiB","sampledPeakPhysicalMiB","cpuPercentOneCore","actionSeconds")}
                              for k in bundles}
        args.out.write_text(json.dumps(result,indent=2)+"\n")


if __name__ == "__main__":
    main()
