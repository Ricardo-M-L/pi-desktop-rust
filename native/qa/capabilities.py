"""Check capability changes against both the running worker and the model's actual request."""
import argparse
import http.server
import json
from pathlib import Path
import tempfile
import threading
from rpc_turn import MARKER, Rpc, ScriptedModel, fixture_env, seed


def check(binary):
    server = http.server.ThreadingHTTPServer(("127.0.0.1",0), ScriptedModel)
    server.requests = []
    threading.Thread(target=server.serve_forever,daemon=True).start()
    sections = {"desktop_pi_ui":"Render an inline chart.","desktop_canvas":"Show a canvas."}
    tools = {"canvas_present","canvas_update","canvas_read","canvas_close"}
    def verify(prompt, names, on):
        for name, body in sections.items():
            assert (f"<{name}>" in prompt) == on and (body in prompt) == on, (on,name)
        assert set(names).intersection(tools) == (tools if on else set()), (on,names)
    try:
        with tempfile.TemporaryDirectory(prefix="pi-capabilities-") as tmp:
            agent, project, _ = seed(Path(tmp).resolve(),server.server_port)
            env = {**fixture_env(agent),"HOME":tmp}
            rpc = Rpc(binary,agent,project,env=env)
            try:
                for turn, on in enumerate((False, True, False)):
                    rpc.call("desktop_canvas_enable", enabled=on)
                    rpc.call("desktop_sections", sections=sections if on else {})
                    context = rpc.call("desktop_context")
                    verify(context["systemPrompt"],context["tools"],on)
                    start = len(server.requests)
                    rpc.write(type="prompt",id=str(turn),message="Read evidence.txt")
                    rpc.until(lambda e:e.get("type")=="agent_end")
                    assert len(server.requests)>start
                    for request in server.requests[start:]:
                        prompt = "\n".join(str(m["content"]) for m in request["messages"] if m["role"] in ("system","developer"))
                        verify(prompt,[t["function"]["name"] for t in request["tools"]],on)
                assert any(m.get("role")=="tool" and MARKER in str(m["content"]) for m in server.requests[-1]["messages"])
                path = Path(rpc.call("get_state")["sessionFile"])
            finally:
                rpc.close()
            rpc=Rpc(binary,agent,project,path,env=env)
            try:
                ctx=rpc.call("desktop_context")
                verify(ctx["systemPrompt"],ctx["tools"],False)
                assert MARKER in path.read_text()
            finally:
                rpc.close()
    finally:
        server.shutdown()
        server.server_close()
    print("PASS running worker and model requests agree before enable, after enable and after disable; saved session resumes")


if __name__=="__main__":
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument("worker",type=Path)
    check(p.parse_args().worker.resolve())
