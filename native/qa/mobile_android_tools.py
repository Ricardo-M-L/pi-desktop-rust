"""Verify session controls and inline charts using the installed Android client."""
import argparse
import json
from pathlib import Path
from mobile_android_commands import open_menu
from mobile_android_review import open_shared_session
from mobile_android_window import Phone
from mobile_library import run
from mobile_pairing import state
from review_resources import wait_for


def verify(phone, output, desktop, log, click, project, invite, port, zh):
    output.mkdir(parents=True, exist_ok=True)
    route = f"tcp:{port}"
    night = phone.adb("shell", "cmd", "uimode", "night").decode().split()[-1]
    fixture = json.loads((project.parent / "expected.json").read_text())
    session = Path(fixture["aliasSession"])
    config = Path(fixture["desktopConfig"])
    prefs = project.parent / "agent" / "settings.json"
    assert prefs.is_file(), prefs
    chart = {"component":"chart","id":"build-time","props":{
        "title":"Build time","type":"line","unit":"s","x":["Mon","Tue","Wed","Thu"],
        "series":[{"name":"Build","data":[18,16,17,12]}]}}
    rows = [json.loads(line) for line in session.read_text().splitlines()]
    rows[-1]["message"]["content"] = "`" * 3 + "pi-ui\n" + json.dumps(chart) + "\n" + "`" * 3
    session.write_text("".join(json.dumps(row)+"\n" for row in rows))

    def t(en, cn):
        return cn if zh else en

    def capture(name):
        (output / f"{name}-{'zh' if zh else 'en'}.png").write_bytes(phone.screen())

    def caps():
        return set(json.loads(config.read_text()).get("sessionCapabilities",{}).get(str(session), []))

    phone.adb("reverse",route,route)
    try:
        open_shared_session(phone, desktop, log, click, project, invite, zh)
        phone.find("Build time")
        capture("inline-chart-light")
        open_menu(phone, zh)
        phone.find(t("Tools and capabilities","工具与会话能力"),tap=True,scroll=True)
        phone.find(t("Canvas","画布"))
        capture("tools-light")
        phone.find(t("Canvas","画布"),tap=True)
        wait_for(lambda: "canvas" in caps(), desktop, "Session Canvas was not saved",log)
        phone.find(t("interactive charts","可交互"),tap=True)
        wait_for(lambda: caps()=={"pi-ui","canvas"}, desktop, "Inline widgets were not saved",log)
        phone.find(t("Idle","空闲时"),tap=True,scroll=True)
        wait_for(lambda:json.loads(prefs.read_text()).get("cacheWarming")=="idle",desktop,"Cache setting was not saved",log)
        phone.adb("shell","cmd","uimode","night","yes")
        phone.find(t("Cache warming","缓存预热"))
        capture("tools-dark")
        device=state(desktop,log,running=True)["devices"][0]
        click("Mobile operator "+device["id"])
        phone.find(t("Read-only access","只读访问"),scroll="up")
        phone.find(t("Canvas","画布"),tap=True)
        assert caps()=={"pi-ui","canvas"}
        capture("tools-viewer")
        print("PASS installed chart, session switches, cache warming and viewer controls", flush=True)
    except Exception:
        capture("diagnostic")
        raise
    finally:
        phone.adb("shell","cmd","uimode","night",night)
        phone.adb("reverse","--remove",route)


if __name__ == "__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for key in ("desktop","worker","apk","output"):
        p.add_argument(key,type=Path)
    p.add_argument("--adb",default="adb")
    p.add_argument("--adb-port",type=int,default=5037)
    p.add_argument("--serial",required=True)
    p.add_argument("--zh",action="store_true")
    a=p.parse_args()
    phone=Phone(a.adb,a.serial,a.adb_port)
    phone.adb("install","-r",str(a.apk.resolve()))
    run(a.desktop.resolve(),a.worker.resolve(),android_window=lambda *args:verify(phone,a.output,*args,a.zh))
