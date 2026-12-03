"""Compare both SDKs at named branches, after compaction and edits, and during live RPC."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

from rpc_turn import Rpc, fixture_env, seed

HERE = Path(__file__).resolve().parent
STAMP = "2026-11-20T12:00:00.000Z"
TIME = 1795176000000


def document(project, count=0):
    rows = [dict(type="session", id="context-preview-fixture", version=3, timestamp=STAMP, cwd=str(project))]
    def add(kind, key, **data):
        parent = rows[-1].get("id") if len(rows) > 1 else None
        rows.append(dict(type=kind, id=key, timestamp=STAMP, **({"parentId":parent} | data)))
    def msg(key, role, content, **data):
        add("message",key,message=dict(role=role,content=content,timestamp=TIME,**data))
    msg("old","user","Removed by compaction")
    msg("keep","user","Please check the workspace. 请检查工作区。")
    add("compaction","cp",summary="已确认构建参数。 Keep the current build settings.",firstKeptEntryId="keep",tokensBefore=721,
        systemMessage=dict(role="system",content="",sections={"policy":"Workspace instructions","style":"Use concise Chinese."},timestamp=TIME))
    usage = dict(input=18,output=8,totalTokens=26,cacheRead=2,cacheWrite=0,
                 cost=dict(input=0,output=0,cacheRead=0,cacheWrite=0,total=0))
    msg("answer","assistant",[dict(type="text",text="原始答复。"),dict(type="thinking",thinking="unused fixture block")],
        api="openai-completions",provider="mock",model="scripted",stopReason="stop",usage=usage)
    msg("tool","toolResult",[dict(type="text",text="\x1b[32m通过\x1b[0m 🚀 "),
        dict(type="text",text="源文件已通过检查。 "*48),dict(type="image",mimeType="image/png",data="AA==")],
        toolCallId="check",toolName="read",isError=False)
    add("custom_message","omit",customType="note",content="Removed by edit",display=True)
    add("context_edit","edit1",targetId="answer",replacement={"content":"已更新答复。 Updated response."})
    add("context_edit","edit2",targetId="omit",replacement=None)
    add("branch_summary","branch",fromId="keep",summary="测试分支保留了新的答复。")
    msg("offpath","user","A sibling branch, absent from the selected context.")
    add("custom_message","tip",parentId="branch",customType="note",content="选择的分支 · 篇末",display=True)
    for i in range(count):
        msg(f"row{i:04d}","user",f"记录 {i+1:04d} · Build observation {i+1}.")
    add("session_info","info",name="构建复核 · Build review")
    return rows


def write(path, rows):
    path.write_text("\n".join(json.dumps(v,ensure_ascii=False) for v in rows))


def reference(directory, file, options):
    inputs = directory/"options.json"
    inputs.write_text(json.dumps(options))
    return json.loads(subprocess.check_output(["node",HERE/"context_reference.cjs",file,inputs],cwd=HERE))


def check(binary):
    with tempfile.TemporaryDirectory(prefix="pi-context-") as tmp:
        home=Path(tmp).resolve()
        agent,project,_=seed(home,1)
        rows=document(project)
        file=home/"session.jsonl"
        def disk(file, leaves):
            output=[]
            for opt in leaves:
                cmd=[binary,"--desktop-context-preview",file]
                if "leaf" in opt: cmd.append(json.dumps(opt["leaf"]))
                output.append(json.loads(subprocess.check_output(cmd,cwd=project,env=fixture_env(agent))))
            return output
        def compare(file, opts):
            before=file.read_bytes()
            values=disk(file,opts)
            assert file.read_bytes()==before, "A passive preview modified the session"
            copy=home/"reference.jsonl"
            copy.write_bytes(before)
            refs=reference(home,copy,[dict(opt,sessionFile=str(file)) for opt in opts])
            for opt,value,ref in zip(opts,values,refs):
                run=value.pop("desktopRun")
                if opt.get("leaf","tip")=="tip" and file.name=="session.jsonl":
                    assert run["contextWindow"]==100000 and run["model"]=="scripted" and run["usage"]["output"]==8
                assert value==ref, (opt,{k:(value.get(k),ref.get(k)) for k in set(value)|set(ref) if value.get(k)!=ref.get(k)})
            return values
        write(file,rows)
        leaves=[{},{"leaf":"old"},{"leaf":"cp"},{"leaf":"tool"},{"leaf":"edit1"},{"leaf":"edit2"},
                {"leaf":"offpath"},{"leaf":"tip"},{"leaf":None}]
        values=compare(file,leaves)
        current=values[0]
        text=json.dumps(current,ensure_ascii=False)
        assert not any(hidden in text for hidden in ("Removed by", "A sibling branch","unused fixture block","原始答复","AA=="))
        assert current["segments"][0]["preview"]=="Workspace instructions\n\nUse concise Chinese."
        assert values[-1]["messageCount"]==0
        unknown=subprocess.run([binary,"--desktop-context-preview",file,'"missing"'],cwd=project,capture_output=True)
        wrong=subprocess.run([binary,"--desktop-context-preview",file],cwd=home,capture_output=True)
        assert unknown.returncode and wrong.returncode
        saved_hash=hashlib.sha256(file.read_bytes()).hexdigest()
        legacy=home/"legacy.jsonl"
        write(legacy,[dict(type="session",id="old-session",timestamp=STAMP,cwd=str(project))]+[
            dict(type="message",timestamp=STAMP,message=dict(role="user",content=f"历史记录 {i}.",timestamp=TIME)) for i in range(5)])
        old=compare(legacy,[{},{"leaf":"desktop-legacy/1"},{"leaf":None}])
        assert [v["messageCount"] for v in old]==[5,2,0]
        worker=Rpc(binary,agent,project,file)
        try:
            preview=worker.call("desktop_context_preview")
            messages=worker.call("get_messages")["messages"]
            ref=reference(home,file,[dict(sessionId=preview["sessionId"],sessionFile=str(file),messages=messages,
                                         contextUsage=preview.get("contextUsage"))])[0]
            if ref.get("contextUsage") is None: ref.pop("contextUsage",None)
            saved_run=preview.pop("desktopRun")
            assert saved_run["usage"]["output"]==8
            assert preview==ref, "Live preview disagrees with the Electron projection of the worker's messages"
        finally: worker.close()
        return dict(savedLeaves=len(leaves),legacyLeaves=len(old),activeMessages=current["messageCount"],
                    rawUtf16Chars=current["estimatedChars"],liveMessages=len(messages),
                    originalFileUnchanged=True,invalidLeafRejected=True,workspaceBoundaryChecked=True,
                    fixtureSha256=saved_hash)


if __name__=="__main__":
    ap=argparse.ArgumentParser()
    ap.add_argument("runtime",type=Path)
    opts=ap.parse_args()
    print(json.dumps(check(opts.runtime.resolve()),indent=2))
