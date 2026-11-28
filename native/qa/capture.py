"""Capture the actual native window with a CLI-compatible branched session."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile
import time
from rpc_turn import fixture_env,seed

ROOT=Path(__file__).resolve().parents[2]

def history(project,agent):
    safe="--"+str(project).lstrip("/").replace("/","-")+"--"
    directory=agent/"sessions"/safe;directory.mkdir(parents=True,exist_ok=True)
    f=directory/"2026-11-21T12-00-00-000Z_cf1cf8be-e0bc-4b29-b0a3-77311968ade5.jsonl"
    stamp="2026-11-21T12:00:00.000Z"
    rows=[{"type":"session","version":3,"id":"cf1cf8be-e0bc-4b29-b0a3-77311968ade5","cwd":str(project),"timestamp":stamp}]
    for key,parent,role,text in [("1234abcd",None,"user","Which file contains the project evidence?"),
             ("2345abcd","1234abcd","assistant","An earlier branch"),
             ("3456abcd","1234abcd","assistant","The file is evidence.txt. It contains PI_NATIVE_FILE_41.")]:
        row={"type":"message","id":key,"parentId":parent,"timestamp":stamp,
             "message":{"role":role,"content":[{"type":"text","text":text}],"timestamp":1795262400000}}
        if role=="assistant":row["message"].update({"model":"scripted","provider":"mock","api":"openai-completions","stopReason":"stop",
            "usage":{"input":10,"output":4,"totalTokens":14,"cacheRead":0,"cacheWrite":0,"cost":{"input":0,"output":0,"total":0,"cacheRead":0,"cacheWrite":0}}})
        rows.append(row)
    rows.append({"type":"session_info","id":"4567abcd","parentId":"3456abcd","timestamp":stamp,"name":"Project evidence"})
    f.write_text("".join(json.dumps(x)+"\n" for x in rows));return f

def main():
    p=argparse.ArgumentParser();p.add_argument("dest",type=Path);args=p.parse_args()
    dest=args.dest.resolve();dest.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-visual-") as tmp:
        agent,project,profile=seed(Path(tmp).resolve(),1);f=history(project,agent)
        with tempfile.TemporaryDirectory(dir=dest.parent) as screenshots:
            shot=Path(screenshots)/"frame.png"
            proc=subprocess.Popen([ROOT/"target/release/pi-desktop","--project",project,"--session",f,"--agent-dir",agent,"--data-dir",profile],
                env={**fixture_env(agent),"PI_DESKTOP_SCREENSHOT":str(shot)})
            try:
                end=time.monotonic()+20
                while not shot.exists() and time.monotonic()<end and proc.poll() is None:time.sleep(0.1)
                if not shot.is_file():raise RuntimeError(f"Window capture failed (exit {proc.poll()})")
                from struct import unpack
                import zlib
                # Wait for the last complete PNG chunk; writing is asynchronous to this process.
                while not shot.read_bytes().endswith(b"IEND\xaeB\x60\x82") and time.monotonic()<end:time.sleep(.05)
                assert shot.read_bytes().endswith(b"IEND\xaeB\x60\x82")
                shot.replace(dest);print(dest)
            finally:
                if proc.poll() is None:proc.terminate()
                proc.wait(timeout=5)
if __name__=="__main__":main()
