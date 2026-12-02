"""Verify the desktop form by sending pointer events to its rendered controls."""
from pathlib import Path
import argparse
import io
import os
import signal
import subprocess
import tempfile
import time
from PIL import Image
from adapter_slash import submit
from mobile_android_window import Phone, screenshot_words
from paste_resources import send
from questionnaire import model, install
from mobile_library import write_session
from resources import window
from review_resources import wait_for
from rpc_turn import seed,fixture_env
p=argparse.ArgumentParser(description="Submit the published extension questionnaire in a real macOS window.")
for name in ('desktop','worker','packages','output'): p.add_argument(name,type=Path)
args=p.parse_args()
desk,worker,pkg,out=[getattr(args,k).resolve() for k in ('desktop','worker','packages','output')]
out.mkdir(parents=True,exist_ok=True)
with tempfile.TemporaryDirectory() as tmp, model() as server:
    home=Path(tmp).resolve();agent,project,profile=seed(home,server.server_port)
    install(agent,pkg/'rpiv-ask-user-question',pkg/'rpiv-config')
    session=agent/'sessions'/('--'+str(project).lstrip('/').replace('/','-')+'--')/'session.jsonl'
    write_session(session,project,1,"Release notes","Prepare the release notes.","Choose the checks for this release.")
    shot=home/'capture.png'
    env=dict(fixture_env(agent),HOME=str(home),PI_DESKTOP_QA_INPUT='1',PI_DESKTOP_QA_WINDOW_CAPTURE=str(shot),PI_DESKTOP_RUNTIME=str(worker))
    log=home/'desktop.log'
    with log.open('w') as fd:
        proc=subprocess.Popen([desk,'--agent-dir',agent,'--data-dir',profile,'--project',project,'--session',session],cwd=project,env=env,text=True,stdout=fd,stderr=fd,stdin=subprocess.PIPE,start_new_session=True)
        try:
            bounds=wait_for(lambda:window(proc.pid),proc,'No window',log)
            time.sleep(.6)
            submit(proc,log,'Prepare the release')
            wait_for(lambda:server.requests,proc,'Tool request',log)
            def frame():
                prev=shot.stat().st_mtime_ns if shot.exists() else 0
                send(proc,'CAPTURE_WINDOW')
                wait_for(lambda:shot.exists() and shot.stat().st_mtime_ns>prev and shot.read_bytes().endswith(b'IEND\xaeB`\x82'),proc,'Capture',log)
                return Image.open(shot).convert('RGB')
            def press(label):
                until=time.monotonic()+7
                while time.monotonic()<until:
                    im=frame();w,h=im.size;l,t=int(w*.31),int(h*.19)
                    crop=im.crop((l,t,int(w*.70),int(h*.82)));buf=io.BytesIO();crop.save(buf,format='PNG')
                    point=None
                    for mode in [6,11]:
                        words=screenshot_words(buf.getvalue(),mode=mode)
                        point=Phone.match(words,label,False)
                        if point: break
                    if not point and label == "Submit answers":
                        cancel=Phone.match(words,"Cancel",False)
                        if cancel:
                            y=cancel[1]
                            pixels=[x for x in range(crop.width//2,crop.width) if crop.getpixel((x,y))[2]-crop.getpixel((x,y))[0]>32]
                            if pixels and pixels[-1]-pixels[0]>70: point=((pixels[-1]+pixels[0])//2,y)
                    if point: break
                    time.sleep(.25)
                assert point,(label,[word['text'] for word in words])
                if label=="Next":
                    im.save(out/"desktop-checks.png")
                x,y=l+point[0],t+point[1]
                scale=bounds['Width']/w
                send(proc,f'CLICK_AT {x*scale} {y*scale}')
                time.sleep(.22)
                print('clicked',label,flush=True)
            for label in ['Production','Unit tests','Build','Next','Tomorrow','Submit answers']:
                press(label)
            wait_for(lambda:len(server.requests)==2,proc,'Model result',log)
            result=[m['content'] for m in server.requests[-1]['messages'] if m['role']=='tool']
            assert len(result)==1 and all(term in str(result[0]) for term in ('Production','Unit tests','Build','Tomorrow')),result
            print('PASS desktop choices reached the published extension',flush=True)
        finally:
            if proc.poll() is None:
                os.killpg(proc.pid,signal.SIGTERM);proc.wait()
