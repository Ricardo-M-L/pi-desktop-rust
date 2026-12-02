"""Exercise the bundled runtime, including a real tool call, without network credentials."""
import argparse
import http.server
import json
import os
from pathlib import Path
import queue
import shutil
import subprocess
import tempfile
import threading
import time

MARKER = "PI_NATIVE_FILE_41"

class ScriptedModel(http.server.BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_POST(self):
        if not self.path.endswith("/chat/completions"):
            self.send_error(404)
            return
        request = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        self.server.requests.append(request)
        gate = getattr(self.server, "queue_gate", None)
        if gate and len(self.server.requests) == 1:
            gate.with_suffix(".started").touch()
            deadline = time.monotonic() + 15
            while not gate.exists() and time.monotonic() < deadline:
                time.sleep(.01)
            if not gate.exists():
                self.send_error(504)
                return
        tool_output = [m for m in request["messages"] if m["role"] == "tool"]
        read = not tool_output
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        chunks = [({"role":"assistant"}, None)]
        if read:
            fixture = getattr(self.server, "fixture_tool", ("read", {"path":"evidence.txt"}))
            calls = getattr(self.server, "fixture_tools", None) or [fixture(request) if callable(fixture) else fixture]
            chunks.append(({"tool_calls":[{"index":i, "id":"call-fixture" if i == 0 else f"call-fixture-{i}",
                "type":"function", "function":{"name":tool,"arguments":json.dumps(args)}}
                for i, (tool, args) in enumerate(calls)]},None))
        else:
            if getattr(self.server,"stream_words",0):
                for index in range(self.server.stream_words):
                    chunks.append(({"content":f"word{index} "},None))
            chunks.append(({"content":getattr(self.server, "fixture_reply", "Read " + MARKER)},None))
        chunks.append(({}, "tool_calls" if read else "stop"))
        for delta, reason in chunks:
            data = {"id":"native-qa","object":"chat.completion.chunk","model":"scripted","created":1,
                    "choices":[{"index":0,"delta":delta,"finish_reason":reason}]}
            self.wfile.write(("data: "+json.dumps(data)+"\n\n").encode())
            if getattr(self.server,"delay",0):
                self.wfile.flush();time.sleep(self.server.delay)
        self.wfile.write(b"data: [DONE]\n\n")

def seed(directory, port):
    agent, project, profile = [directory / n for n in ("agent","project","profile")]
    for d in (agent, project, profile):
        d.mkdir(parents=True,exist_ok=True)
    (project/"evidence.txt").write_text(MARKER+"\n")
    (agent/"models.json").write_text(json.dumps({"providers":{"mock":{
        "baseUrl":f"http://127.0.0.1:{port}/v1","api":"openai-completions","apiKey":"fixture",
        "compat":{"supportsDeveloperRole":False,"supportsReasoningEffort":False},
        "models":[{"id":"scripted","name":"Scripted","reasoning":False,"input":["text"],"contextWindow":100000,"maxTokens":2048}]
    }}}))
    (agent/"settings.json").write_text(json.dumps({"defaultProvider":"mock","defaultModel":"scripted","defaultThinkingLevel":"off"}))
    (profile/"pi-desktop.json").write_text(json.dumps({"language":"en","theme":"light","currentProject":str(project),
        "recentProjects":[str(project)],"autoCheckRegistryUpdates":False,"windowBounds":{"width":1280,"height":800}}))
    return agent, project, profile

def fixture_env(agent=None):
    allowed = ("PATH","USER","LOGNAME","HOME","SHELL","TMPDIR","TEMP","TMP","SystemRoot","WINDIR","COMSPEC",
               "LOCALAPPDATA","APPDATA","USERPROFILE","DISPLAY","WAYLAND_DISPLAY","XDG_RUNTIME_DIR","LANG")
    env = {key: os.environ[key] for key in allowed if key in os.environ}
    env.update(PI_SKIP_VERSION_CHECK="1", PI_OFFLINE="1", PI_TELEMETRY="off",
               NO_PROXY="localhost,127.0.0.1", PI_E2E="1")
    if agent is not None:
        env["PI_CODING_AGENT_DIR"] = str(agent)
    return env

class Rpc:
    def __init__(self,binary,agent,project,session=None,*,selection=("mock","scripted"),env=None):
        args=[str(binary),"--mode","rpc"]
        if selection: args.extend(["--provider",selection[0],"--model",selection[1]])
        if session: args.extend(["--session",str(session)])
        self.proc=subprocess.Popen(args,cwd=project,env=env if env is not None else fixture_env(agent),stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True,bufsize=1)
        self.read=queue.Queue()
        self.stderr=[]
        def stdout():
            try:
                for line in self.proc.stdout: self.read.put(json.loads(line))
            finally: self.read.put(None)
        def stderr():
            for line in self.proc.stderr: self.stderr.append(line[-1000:])
        threading.Thread(target=stdout,daemon=True).start()
        threading.Thread(target=stderr,daemon=True).start()

    def write(self,**cmd):
        self.proc.stdin.write(json.dumps(cmd)+"\n")
        self.proc.stdin.flush()

    def until(self,match,seconds=40):
        end=time.monotonic()+seconds
        while time.monotonic()<end:
            try: r=self.read.get(timeout=max(0.01,end-time.monotonic()))
            except queue.Empty: break
            if r is None: raise RuntimeError("Pi exited: "+"".join(self.stderr[-5:]))
            if r.get("type")=="response" and r.get("success") is False:
                raise RuntimeError(str(r))
            if match(r): return r
        raise TimeoutError("Pi did not reach expected state: "+"".join(self.stderr[-5:]))

    def call(self, command, **args):
        self.write(type=command,id=command,**args)
        return self.until(lambda e:e.get("id")==command).get("data") or {}

    def refresh_adapters(self, *, questions=None, reviews=None):
        catalog = {"widgetKeys":[], "questionnaireTools":questions or {}, "reviewTools":reviews or {}}
        return self.call("desktop_refresh_adapters", catalog=catalog)["applied"]

    def close(self):
        self.proc.stdin.close()
        try:self.proc.wait(timeout=4)
        except subprocess.TimeoutExpired:self.proc.kill();self.proc.wait()

def check(binary):
    server=http.server.ThreadingHTTPServer(("127.0.0.1",0),ScriptedModel);server.requests=[]
    threading.Thread(target=server.serve_forever,daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-native-rpc-") as tmp:
            agent,project,_=seed(Path(tmp).resolve(),server.server_port)
            skill=agent/"skills"/"fixture-skill"
            skill.mkdir(parents=True)
            (skill/"SKILL.md").write_text("---\nname: fixture-skill\ndescription: A local QA skill.\n---\nRead the fixture.")
            prompts=agent/"prompts";prompts.mkdir()
            (prompts/"fixture-prompt.md").write_text("Check local evidence.")
            ext=agent/"extensions";ext.mkdir()
            (ext/"qa-confirm.js").write_text("""export default function(pi) {
              pi.registerCommand("qa-confirm", {description:"Local test dialog", handler:async (_args,ctx)=>{
                const yes=await ctx.ui.confirm("Native QA","Accept this fixture?");
                ctx.ui.notify(yes ? "native-confirm-accepted" : "native-confirm-declined","info");
              }});
            }""")
            rpc=Rpc(binary,agent,project)
            try:
                commands=rpc.call("get_commands")["commands"]
                assert any(c["name"]=="qa-confirm" for c in commands),[c["name"] for c in commands]
                rpc.write(type="prompt",id="extension-test",message="/qa-confirm")
                dialog=rpc.until(lambda e:e.get("type")=="extension_ui_request" and e.get("method")=="confirm")
                assert dialog["title"]=="Native QA"
                rpc.write(type="extension_ui_response",id=dialog["id"],confirmed=True)
                rpc.until(lambda e:e.get("type")=="extension_ui_request" and e.get("method")=="notify" and e.get("message")=="native-confirm-accepted")
                print("PASS: the embedded JavaScript extension registered a real slash command, requested confirmation and received the UI response")
                rpc.write(type="prompt",id="turn",message="Read evidence.txt and report its contents.")
                rpc.until(lambda e:e.get("type")=="message_end" and MARKER in str(e.get("message",{}).get("content","")) and e["message"]["role"]=="assistant")
                rpc.write(type="get_state",id="state")
                file=Path(rpc.until(lambda e:e.get("id")=="state")["data"]["sessionFile"])
                assert file.is_file()
                assert len(server.requests)==2
                assert any(m["role"]=="tool" and MARKER in str(m["content"]) for m in server.requests[-1]["messages"])
            finally:rpc.close()
            rpc=Rpc(binary,agent,project,file)
            try:
                rpc.write(type="get_messages",id="resume")
                msgs=rpc.until(lambda e:e.get("id")=="resume")["data"]["messages"]
                assert msgs[-1]["role"]=="assistant" and MARKER in str(msgs[-1]["content"])
                entries=[json.loads(line) for line in file.read_text().splitlines()]
                user=next(e for e in entries if e.get("message",{}).get("role")=="user")
                answers = [entry["message"] for entry in entries
                           if entry.get("message", {}).get("role") == "assistant"]
                assert [m.get("firstTokenKind") for m in answers] == ["toolCall", "text"], [
                    (m.get("stopReason"), m.get("firstTokenKind")) for m in answers
                ]
                assert all(0 <= m["ttftMs"] <= m["durationMs"] for m in answers)
                context=rpc.call("desktop_context")
                assert context["systemPrompt"] and "read" in context["tools"],context.keys()
                tools=rpc.call("desktop_tools")
                assert any(t["name"]=="read" for t in tools["all"])
                assert rpc.call("desktop_set_tools",names=["read"])["active"]==["read"]
                assert rpc.call("desktop_context")["tools"]==["read"]
                resources=rpc.call("desktop_resources")
                assert any(s["name"]=="fixture-skill" for s in resources["skills"]["skills"]),resources
                assert any(p["name"]=="fixture-prompt" for p in resources["prompts"]["prompts"]),resources
                (prompts/"second.md").write_text("Another local prompt.")
                rpc.call("desktop_reload")
                prompts_after=rpc.call("desktop_resources")["prompts"]["prompts"]
                assert any(p["name"]=="second" for p in prompts_after)
                rpc.call("desktop_defaults",provider="mock",modelId="scripted")
                assert json.loads((agent/"settings.json").read_text())["defaultModel"]=="scripted"
                rpc.call("desktop_label",entryId=user["id"],label="bookmarked")
                assert any(e.get("type")=="label" and e.get("label")=="bookmarked" and e["targetId"]==user["id"]
                           for e in map(json.loads,file.read_text().splitlines()))
                nav=rpc.call("desktop_navigate",entryId=user["id"])
                assert not nav["cancelled"] and not nav["aborted"] and "Read evidence.txt" in nav["editorText"],nav
                active=rpc.call("get_messages")["messages"]
                assert not any(m.get("role")=="assistant" and MARKER in str(m.get("content")) for m in active)
                print(f"PASS: {len(server.requests)} local provider requests, actual file read, {len(msgs)} messages restored, native tools, resource reload, model default, node label and rewind")
            finally:rpc.close()
            legacy=project/"legacy.jsonl"
            entries[0]["version"]=1
            for entry in entries[1:]:
                entry.pop("id",None);entry.pop("parentId",None)
            legacy.write_text("".join(json.dumps(e)+"\n" for e in entries))
            rpc=Rpc(binary,agent,project,legacy)
            try:
                offset=next(i for i,e in enumerate(entries[1:]) if e.get("message",{}).get("role")=="user")
                nav=rpc.call("desktop_navigate",entryId=f"desktop-legacy/{offset}")
                assert "Read evidence.txt" in nav["editorText"]
                assert json.loads(legacy.read_text().splitlines()[0])["version"]==3
                print("PASS: a read-only preview position navigates the corresponding migrated v1 message")
            finally:rpc.close()
    finally:server.shutdown();server.server_close()

def check_mcp(binary):
    node = shutil.which("node")
    if not node:
        raise RuntimeError("Node is required to run the original e2e echo MCP fixture")
    fixture = Path(__file__).resolve().parents[2] / "e2e/fixtures/echo-mcp-server.mjs"
    marker = "native-echo-roundtrip"
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel)
    server.requests = []
    server.fixture_tool = ("mcp__echo__echo", {"text": marker})
    server.fixture_reply = "MCP test finished"
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        with tempfile.TemporaryDirectory(prefix="pi-native-mcp-") as tmp:
            agent, project, _ = seed(Path(tmp).resolve(), server.server_port)
            settings = agent / "settings.json"
            settings.write_text(json.dumps({**json.loads(settings.read_text()), "defaultTools": ["+codemode"]}))
            (agent / "mcp.json").write_text(json.dumps({"mcpServers": {
                "echo": {"command": node, "args": [str(fixture)], "exposure": "direct"},
                "broken": {"command": str(project / "missing-executable")},
            }}))
            result = subprocess.run([binary, "mcp", "list", "--json"], cwd=project, env=fixture_env(agent),
                                    capture_output=True, text=True, timeout=25)
            status = {s["name"]:s for s in json.loads(result.stdout)["servers"]}
            assert status["echo"]["state"] == "connected" and status["echo"]["tools"] == ["echo"], status
            assert status["broken"]["state"] == "failed" and status["broken"].get("error"), status
            rpc = Rpc(binary, agent, project)
            try:
                rpc.write(type="prompt", id="mcp-turn", message="Echo the fixture text using the local tool.")
                rpc.until(lambda e:e.get("type") == "message_end" and e["message"]["role"] == "assistant"
                          and server.fixture_reply in str(e["message"]["content"]))
            finally:
                rpc.close()
            assert len(server.requests) == 2, len(server.requests)
            names = {t["function"]["name"] for t in server.requests[0]["tools"]}
            assert {"bash","codemode","mcp__echo__echo"} <= names, names
            assert any(m["role"] == "tool" and ("echo: " + marker) in str(m["content"])
                       for m in server.requests[1]["messages"]), server.requests[1]["messages"]
            print("PASS: real stdio MCP server discovery, failed transport detection, codemode activation and model tool round trip")
    finally:
        server.shutdown()
        server.server_close()

if __name__=="__main__":
    p=argparse.ArgumentParser();p.add_argument("binary",type=Path)
    binary = p.parse_args().binary.resolve()
    check(binary)
    check_mcp(binary)
