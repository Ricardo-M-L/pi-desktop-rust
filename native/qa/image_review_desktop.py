"""Use macOS window captures and pointer input to accept the local image in the original extension."""
import argparse
import io
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time

from PIL import Image
from adapter_slash import submit
from image_review import IMAGE, install, model
from mobile_android_window import Phone, screenshot_words
from mobile_library import write_session
from models_resources import target
from paste_resources import send
from resources import window
from review_resources import wait_for
from rpc_turn import fixture_env, seed

def verify(args):
    args.output.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp, model(args.zh,local=True) as server:
        home = Path(tmp).resolve()
        agent, project, profile = seed(home, server.server_port)
        install(agent,args.package)
        shutil.copyfile(IMAGE, project / "cover.jpg")
        session = agent / "sessions" / ("--" + str(project).lstrip("/").replace("/","-") + "--") / "session.jsonl"
        write_session(session, project, 1, "Cover proof", "Winter edition", "Please check the finished artwork.")
        config_file = profile / "pi-desktop.json"
        config = json.loads(config_file.read_text())
        config.update(theme="system" if args.follow else ("dark" if args.dark else "light"), language="zh" if args.zh else "en")
        config_file.write_text(json.dumps(config))
        shot = home / "capture.png"
        env = dict(fixture_env(agent), HOME=str(home), TERM="xterm-kitty", KITTY_WINDOW_ID="1",
                   PI_DESKTOP_QA_INPUT="1",PI_DESKTOP_QA_WINDOW_CAPTURE=str(shot),PI_DESKTOP_RUNTIME=str(args.worker))
        log = home / "desktop.log"
        with log.open("w") as stream:
            proc = subprocess.Popen([args.desktop,"--agent-dir",agent,"--data-dir",profile,"--project",project,"--session",session],
                cwd=project,env=env,text=True,stdout=stream,stderr=stream,stdin=subprocess.PIPE,start_new_session=True)
            try:
                bounds = wait_for(lambda:window(proc.pid),proc,"Window",log)
                def frame():
                    prev = shot.stat().st_mtime_ns if shot.is_file() else 0
                    send(proc,"CAPTURE_WINDOW")
                    wait_for(lambda:shot.is_file() and shot.stat().st_mtime_ns>prev and shot.read_bytes().endswith(b"IEND\xaeB`\x82"),proc,"Capture",log)
                    return Image.open(shot).convert("RGB")
                def press(label):
                    until = time.monotonic() + 12
                    while time.monotonic() < until:
                        im = frame()
                        im.save(args.output/"last-window.png")
                        w,h=im.size
                        left=int(w*.26)
                        crop=im.crop((left,0,int(w*.77),h))
                        buf=io.BytesIO()
                        crop.save(buf,format="PNG")
                        for mode in (6,11):
                            words=screenshot_words(buf.getvalue(),mode=mode,lang="chi_sim+eng" if args.zh else "eng")
                            point=Phone.match(words,label,False)
                            if point: break
                        if point:
                            x,y=left+point[0],point[1]
                            scale=bounds["Width"]/w
                            send(proc,f"CLICK_AT {x*scale} {y*scale}")
                            time.sleep(.22)
                            return
                        time.sleep(.15)
                    raise AssertionError((label,[word["text"] for word in words]))
                time.sleep(.6)
                submit(proc,log,"Review the cover")
                wait_for(lambda:server.requests,proc,"Tool request",log)
                t=lambda en,cn:cn if args.zh else en
                target(proc,log,"Review option 1",click=True)
                press(t("Add feedback","补充反馈"))
                send(proc,"TYPE Lift the shadows")
                time.sleep(.3)
                shot_image=frame()
                name=("dark" if args.dark else "light")+"-"+("zh" if args.zh else "en")
                shot_image.save(args.output/("desktop-"+name+".png"))
                def matches_theme(expected_dark):
                    image = frame()
                    median = sorted(image.resize((50,40)).convert("L").getdata())[1000]
                    return image if (median<80 if expected_dark else median>120) else None
                for system in ("dark","light","dark"):
                    send(proc,"MAC_APPEARANCE "+system)
                    dark = (system == "dark") if args.follow else args.dark
                    actual = wait_for(lambda:matches_theme(dark),proc,"Application appearance "+system,log,8)
                    if args.follow:
                        actual.save(args.output/("desktop-system-"+system+"-"+("zh" if args.zh else "en")+".png"))
                target(proc,log,"Defer image review",click=True)
                target(proc,log,"Resume image review",click=True)
                target(proc,log,"Review submit",click=True)
                wait_for(lambda:len(server.requests)>1,proc,"Submitted image review",log)
                results=[m["content"] for m in server.requests[-1]["messages"] if m["role"]=="tool"]
                assert results and "Lift the shadows" in str(results) and "image_review: revise" in str(results),str(results)[:500]
                print("PASS rendered local cover, retained the draft after reopening, submitted the selected label and feedback",flush=True)
            finally:
                if proc.poll() is None:
                    os.killpg(proc.pid,signal.SIGTERM)
                    proc.wait()

if __name__ == "__main__":
    p=argparse.ArgumentParser(description=__doc__)
    for arg in ("desktop","worker","package","output"): p.add_argument(arg,type=lambda s:Path(s).resolve())
    p.add_argument("--zh",action="store_true")
    p.add_argument("--dark",action="store_true")
    p.add_argument("--follow",action="store_true")
    verify(p.parse_args())
