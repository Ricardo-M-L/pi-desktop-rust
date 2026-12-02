"""Compare native and Electron annotating the same 480 × 320 webpage, counting WebKit XPC helpers."""
import argparse
import hashlib
import json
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


class Annotations:
    electron_entry = ROOT / "out/main/index.js"

    def __init__(self, site):
        self.site = site

    def setup(self, root, profile, env):
        self.site.frame_sizes.clear()
        set_window(profile, GEOMETRY)
        viewport = profile / "native-browser/viewport.json"
        viewport.parent.mkdir(exist_ok=True)
        viewport.write_text(json.dumps(dict(kind="fixed",width=480,height=320)))
        env.update(PI_DESKTOP_E2E="1", PI_DESKTOP_E2E_PROJECT=str(root/"project"))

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
                    for line in reversed(f.read().splitlines()):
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
            browser(lambda s: s["loaded"] and s["title"] == "Field notes")
        else:
            reference("ANNOTATION_VIEWPORT", "VIEWPORT_READY")
            reference("OPEN", "PANEL_READY")
            send(base+"notes")
            reference("ANNOTATION_READY", "PAGE_READY")
        wait(lambda: (480,320) in self.site.frame_sizes, "Page CSS viewport reached 480 × 320")
        wait(lambda: window(pid), "Visible window")
        time.sleep(warmup)
        bounds = window(pid)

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

        before, _, _, initial_helpers = usage(pid)
        samples, cpu, helpers = [], {}, dict(initial_helpers)
        started = time.monotonic()
        with ThreadPoolExecutor(max_workers=1) as pool:
            action = pool.submit(annotate)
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
    args = p.parse_args()
    binary = args.binary.resolve()
    args.out.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-annotation-comparison-") as tmp, server() as site:
        root = Path(tmp).resolve()
        bundles = {"rust": native_bundle(root,binary,clone=True), "electron":ROOT/"node_modules/electron/dist/Electron.app"}
        site.seen, site.laid_out = [], set()
        result = {"reference":REFERENCE, "referenceMainSha256":file_digest(Annotations.electron_entry),
                  "desktopQaSha256":file_digest(binary), "macOS":platform.mac_ver()[0],
                  "host":subprocess.check_output(["sysctl","-n","machdep.cpu.brand_string"],text=True).strip(),
                  "screenLocked":screen_locked(),"viewport":[480,320],"requestedWindow":GEOMETRY,"runs":[],
                  "scenario":"Warm browser, first capture, same 216 × 64 area and note, save and insert into composer, validate PNG. CPU over full interval; median and sampled peak physical footprint include child processes and attributable WebKit services. Provider and input driver excluded."}
        for pair in range(args.pairs):
            kinds = ["electron","rust"] if (pair%2 == 1) != args.electron_first else ["rust","electron"]
            for kind in kinds:
                trial = root/f"{pair}-{kind}"
                trial.mkdir()
                data = run(kind,trial,bundles[kind],site,args.seconds,.8,Annotations(site))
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
