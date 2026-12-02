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
    p=argparse.ArgumentParser()
    p.add_argument("dest",type=Path)
    p.add_argument("--split",action="store_true")
    p.add_argument("--inline-chart",action="store_true",help="Render a Chinese chart from saved assistant Markdown")
    p.add_argument("--right-dock", choices=["launcher", "split"])
    p.add_argument("--preset")
    p.add_argument("--mode",choices=["light","dark"],default="light")
    args=p.parse_args()
    dest=args.dest.resolve();dest.parent.mkdir(parents=True,exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="pi-visual-") as tmp:
        agent,project,profile=seed(Path(tmp).resolve(),1);f=history(project,agent)
        if args.inline_chart:
            records = [json.loads(row) for row in f.read_text().splitlines()]
            chart = {"component":"chart", "id":"build", "props":{
                "title":"每日构建耗时", "type":"line", "x":["周一","周二","周三","周四","周五"],
                "series":[{"name":"开发构建","data":[18,16,17,12,11]},{"name":"发布构建","data":[29,27,24,21,19]}],
                "unit":"秒"}}
            fence = chr(96) * 3
            for row in records:
                if row.get("id") == "1234abcd":
                    row["message"]["content"][0]["text"]="这周示例项目的构建速度有什么变化？"
                elif row.get("id") == "3456abcd":
                    row["message"]["content"][0]["text"]="周五的开发构建比周一快了 7 秒，发布构建快了 10 秒。\n\n" + fence + "pi-ui\n" + json.dumps(chart,ensure_ascii=False) + "\n" + fence
                elif row.get("type") == "session_info":
                    row["name"]="构建性能回顾"
            f.write_text("".join(json.dumps(row,ensure_ascii=False)+"\n" for row in records))
            config=profile/"pi-desktop.json"
            cfg=json.loads(config.read_text())
            cfg.update(language="zh-CN",theme=args.mode,sessionCapabilities={str(f):["pi-ui"]})
            config.write_text(json.dumps(cfg))
        if args.preset:
            presets=json.loads((ROOT/"native/desktop/theme-presets.json").read_text())
            preset=next((v for v in presets if v["id"]==args.preset),None)
            if not preset or args.mode not in preset:
                p.error(f"No {args.mode} variant of {args.preset}")
            config=profile/"pi-desktop.json"
            cfg=json.loads(config.read_text())
            cfg.update(theme=args.mode,customTheme={m:preset[m] for m in ("light","dark") if m in preset})
            config.write_text(json.dumps(cfg))
        session_args=["--session",f]
        if args.split:
            second=f.with_name("2026-11-21T13-00-00-000Z_66666666-e0bc-4b29-b0a3-77311968ade5.jsonl")
            second.write_text(f.read_text().replace("cf1cf8be","66666666").replace("Project evidence","Release notes")
                              .replace("Which file contains the project evidence?","What changed in the release?")
                              .replace("The file is evidence.txt. It contains PI_NATIVE_FILE_41.","The release adds a native session browser and Git review."))
            layout={"root":{"Split":{"axis":"Horizontal","ratio":0.5,"first":{"Pane":{"id":1}},"second":{"Pane":{"id":2}}}},"active":1}
            chats={str(i):{"project":str(project),"file":str(file),"title":title} for i,file,title in [(1,f,"Project evidence"),(2,second,"Release notes")]}
            (profile/"native-pane-layout.json").write_text(json.dumps({"workspace":{"layout":layout,"chats":chats}}))
            session_args=[]
        if args.right_dock:
            saved = profile / "native-pane-layout.json"
            state = json.loads(saved.read_text()) if args.split else {
                "workspace": {
                    "layout": {"root": {"Pane": {"id": 1}}, "active": 1},
                    "chats": {"1": {"project": str(project), "file": str(f), "title": "Project evidence"}},
                }
            }
            panels = ["files", "tree"] if args.right_dock == "split" else [None, None]
            state["rightDock"] = {
                "visible": True,
                "slots": [{"tabs": [p] if p else [], "active": p} for p in panels],
            }
            saved.write_text(json.dumps(state))
            session_args = []
        with tempfile.TemporaryDirectory(dir=dest.parent) as screenshots:
            shot=Path(screenshots)/"frame.png"
            proc=subprocess.Popen([ROOT/"target/release/pi-desktop","--project",project,*session_args,"--agent-dir",agent,"--data-dir",profile],
                env={**fixture_env(agent),"PI_DESKTOP_SCREENSHOT":str(shot)})
            try:
                end=time.monotonic()+20
                while not shot.exists() and time.monotonic()<end and proc.poll() is None:time.sleep(0.1)
                if not shot.is_file():raise RuntimeError(f"Window capture failed (exit {proc.poll()})")
                # Wait for the last complete PNG chunk; writing is asynchronous to this process.
                while not shot.read_bytes().endswith(b"IEND\xaeB\x60\x82") and time.monotonic()<end:time.sleep(.05)
                assert shot.read_bytes().endswith(b"IEND\xaeB\x60\x82")
                shot.replace(dest);print(dest)
            finally:
                if proc.poll() is None:proc.terminate()
                proc.wait(timeout=5)
if __name__=="__main__":main()
