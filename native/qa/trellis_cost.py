"""Isolate ICU collation's size and memory cost in paired native macOS desktop builds."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import statistics
import subprocess
import tempfile

from trellis import ROOT, run


def matched_binaries(revision, private):
    source=private/"source"
    source.mkdir()
    archive=subprocess.Popen(["git","archive","--format=tar",revision],cwd=ROOT,stdout=subprocess.PIPE)
    subprocess.run(["tar","xf","-"],cwd=source,stdin=archive.stdout,check=True)
    assert archive.wait()==0
    manifest=source/"Cargo.toml"
    manifest.write_text(manifest.read_text().replace('name = "pi-desktop"','name = "pi-trellis-cost"',1))
    module=source/"native/desktop/adapter_panels/trellis.rs"
    exact=module.read_text()
    binaries={}
    for variant in ["icu","ordinal"]:
        if variant=="ordinal":
            # Hold the package, feature graph, program, fixture, UI and compile flags
            # constant. Only the two task sort keys replace ICU with ordinal comparison.
            start=exact.index("fn system_locale()"); end=exact.index("fn text(",start)
            adjusted=exact[:start]+"fn ordinal(a:&str,b:&str)->std::cmp::Ordering{a.cmp(b)}\n"+exact[end:]
            assert adjusted.count("COLLATOR.compare(")==2
            module.write_text(adjusted.replace("COLLATOR.compare(","ordinal(").replace("use icu_collator::{Collator, CollatorBorrowed, CollatorPreferences};",""))
        subprocess.run(["cargo","build","--release","--locked","--features","qa-input","--bin","pi-trellis-cost","-j","2"],
                       cwd=source,env={**os.environ,"CARGO_TARGET_DIR":str(ROOT/"target")},check=True)
        binary=private/f"desktop-{variant}"
        shutil.copy2(ROOT/"target/release/pi-trellis-cost",binary)
        binaries[variant]=binary
    return binaries


def median(report,variant,key):
    field="rssMiB" if key.startswith("rss") else "physicalMiB"
    states=[]
    for case in report["pairs"][variant]:
        pre=statistics.median(sample[field] for sample in case["beforePanel"])
        post=statistics.median(sample[field] for sample in case["openedPanel"])
        states.append(post-pre if key.endswith("GrowthMiB") else post)
    return round(statistics.median(states),3)


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("--revision",default="HEAD")
    p.add_argument("--pairs",type=int,default=3)
    p.add_argument("--output",type=Path,required=True)
    args=p.parse_args()
    revision=subprocess.check_output(["git","rev-parse",args.revision],cwd=ROOT,text=True).strip()
    assert platform.system()=="Darwin" and args.pairs>0
    with tempfile.TemporaryDirectory(prefix="pi-trellis-cost-") as tmp:
        binaries=matched_binaries(revision,Path(tmp))
        report={"revision":revision,"os":platform.platform(),"scope":"Two release-optimized QA desktops from one snapshot with identical flags. ICU collation and ordinal comparison differ only in the task sort implementation. Per-process tree RSS and proc_pid_rusage physical footprint are measured three times before opening Trellis and after the fixture state is visible. Each pair uses the same temporary all-lowercase ASCII task fixture and order.",
                "binaries":{v:{"bytes":b.stat().st_size,"sha256":hashlib.sha256(b.read_bytes()).hexdigest()} for v,b in binaries.items()},
                "pairs":{"icu":[],"ordinal":[]}}
        report["localizedParity"]=[run(binaries["icu"], locale) for locale in ("en_US.UTF-8","sv_SE.UTF-8")]
        for i in range(args.pairs):
            for variant in (["ordinal","icu"] if i%2==0 else ["icu","ordinal"]):
                report["pairs"][variant].append(run(binaries[variant],"en_US.UTF-8",True,True))
        report["medians"]={v:{key:median(report,v,key) for key in ("rssOpenedMiB","physicalOpenedMiB","rssGrowthMiB","physicalGrowthMiB")} for v in binaries}
        report["icuMinusOrdinalBytes"]=report["binaries"]["icu"]["bytes"]-report["binaries"]["ordinal"]["bytes"]
        args.output.write_text(json.dumps(report,indent=2,ensure_ascii=False)+"\n")
