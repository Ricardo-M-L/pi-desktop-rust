"""Run a native Canvas device picker and the read-only frame lifecycle using a fixture ADB."""
import argparse
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time

from PIL import Image
from paste_resources import send
from resources import window
from review_resources import wait_for
from rpc_turn import fixture_env, seed


def run(binary, root, host=False):
    agent, project, profile = seed(root, 1)
    sdk = root / "sdk"
    platform = sdk / "platform-tools"
    platform.mkdir(parents=True)
    script = platform / "adb"
    log = root / "app.log"
    invocations = platform / "calls"
    invocations.touch()
    if not host:
        Image.new("RGB", (31, 47), (24, 164, 79)).save(platform / "frame.png")
        script.write_text("""#!/usr/bin/env python3
from pathlib import Path
import sys, json
base=Path(__file__).parent
args=sys.argv[1:]
with (base/'calls').open('a') as log: print(json.dumps(args), file=log)
if args == ['devices','-l']:
    print('List of devices attached')
    if (base/'connected').exists(): print('LAB42 device model:Lab_Phone\\nBLOCKED unauthorized')
elif args == ['-s','LAB42','exec-out','screencap','-p'] and (base/'connected').exists():
    sys.stdout.buffer.write((base/'frame.png').read_bytes())
else:
    sys.exit(1)
""")
        script.chmod(0o700)

    # A stored agent payload can name any device; opening the panel must remain passive.
    surface = {"id":"stored","title":"Offline view","kind":"device-stream","pinned":True,
        "createdAt":1,"updatedAt":1,"source":"agent","sessionFile":None,
        "payload":{"serial":"LAB42","streamMode":"adb-screencap","autoStream":True}}
    (profile / "native-canvas-state.json").write_text(json.dumps({"surfaces":[surface],"activeSurfaceId":"stored"}))
    env = {**fixture_env(agent), "HOME":str(root), "PI_DESKTOP_QA_INPUT":"1"}
    if not host:
        env["ANDROID_SDK_ROOT"]=str(sdk)
    with log.open("w") as output:
        proc = subprocess.Popen([binary,"--project",project,"--agent-dir",agent,"--data-dir",profile],
            env=env,cwd=project,stdin=subprocess.PIPE,stdout=output,stderr=output,text=True,start_new_session=True)
        try:
            wait_for(lambda: window(proc.pid), proc, "No native window", log)
            def target(label, click=False):
                offset=log.stat().st_size
                def found():
                    send(proc, "TARGET "+label)
                    with log.open("rb") as reader:
                        reader.seek(offset)
                        return ("PI_TARGET "+label+" ").encode() in reader.read()
                wait_for(found,proc,"Missing "+label,log,12)
                if click:
                    send(proc,"CLICK "+label)
            def calls():
                return [json.loads(line) for line in invocations.read_text().splitlines()]
            def marker(text,after=0):
                def seen():
                    send(proc, "TARGET Open Canvas")
                    return text in log.read_text()[after:]
                wait_for(seen,proc,"Missing "+text,log,12)
            target("Open Canvas",True)
            target("Choose Android device")
            assert not calls()
            target("Choose Android device",True)
            if host:
                target("ADB unavailable")
                return
            target("No ADB devices")
            assert calls()==[["devices","-l"]]
            (platform/"connected").touch()
            target("Choose Android device",True)
            target("Select ADB LAB42")
            assert all(args==["devices","-l"] for args in calls())
            target("Select ADB LAB42",True)
            marker("PI_CANVAS_DEVICE_FRAME 31 47")
            target("Pause ADB",True)
            target("Resume ADB")
            count=len(calls())
            time.sleep(1.8)
            assert len(calls())==count, "Paused stream started another capture"
            target("Resume ADB",True)
            wait_for(lambda:len(calls())>count,proc,"Resume did not restart capture",log)
            offset=log.stat().st_size
            target("Open Canvas",True)
            marker("PI_CANVAS_DEVICE_HIDDEN",offset)
            count=len(calls())
            time.sleep(1.8)
            assert len(calls())==count, "Hidden Canvas continued reading the device"
            target("Open Canvas",True)
            marker("PI_CANVAS_DEVICE_FRAME 31 47",offset)
            (platform/"connected").unlink()
            target("Reconnect ADB")
            (platform/"connected").touch()
            offset=log.stat().st_size
            target("Reconnect ADB",True)
            marker("PI_CANVAS_DEVICE_LIST 2",offset)
            target("Select ADB LAB42",True)
            marker("PI_CANVAS_DEVICE_FRAME 31 47",offset)
            target("Disconnect ADB",True)
            target("Choose Android device")
            count=len(calls())
            time.sleep(1.8)
            assert len(calls())==count, "Disconnected stream started another capture"
            assert all(args in (["devices","-l"],["-s","LAB42","exec-out","screencap","-p"]) for args in calls())
            saved=json.loads((profile/"native-canvas-state.json").read_text())
            state=next(s["payload"] for s in saved["surfaces"] if s["id"]=="adb-LAB42")
            assert state["status"]=="disconnected" and "frameDataUrl" not in state
        except Exception:
            print([line for line in log.read_text().splitlines() if "PI_TARGET" not in line][-24:], flush=True)
            print(calls()[-12:] if not host else [], flush=True)
            raise
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid,signal.SIGTERM)
                proc.wait(timeout=6)


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary",type=Path,required=True)
    parser.add_argument("--check-host-missing-adb",action="store_true",
                        help="Also check the real host's missing-tool state; use only on an ADB-free host.")
    args=parser.parse_args()
    for host in ([True,False] if args.check_host_missing_adb else [False]):
        with tempfile.TemporaryDirectory(prefix="pi-native-device-") as tmp:
            run(args.binary.resolve(),Path(tmp).resolve(),host)
    print("PASS: passive restored surface, manual device selection, bounded PNG capture, pause/resume, hidden-panel suspension, disconnect and reconnect.")
