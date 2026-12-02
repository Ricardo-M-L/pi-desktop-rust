"""Run the published rpiv extension against a scripted provider and the real Rust worker."""
import argparse
from contextlib import contextmanager
from http.server import ThreadingHTTPServer
import json
from pathlib import Path
import shutil
import tempfile
import threading

from rpc_turn import Rpc, ScriptedModel, fixture_env, seed


def questions(zh=False):
    def t(en, cn):
        return cn if zh else en
    return [
        {"header":t("Workspace","工作区"),"question":t("Where should the change land?","这次更改应用到哪里？"),"options":[
            {"label":t("Preview","预览环境"),"description":t("Try the change in an isolated workspace.","先在独立工作区验证更改。"),"preview":"workspace = \"preview\""},
            {"label":t("Production","生产环境"),"description":t("Apply to the live workspace.","直接应用到线上工作区。")}]},
        {"header":t("Checks","检查项"),"question":t("Which checks should run?","需要运行哪些检查？"),"multiSelect":True,"options":[
            {"label":t("Unit tests","单元测试"),"description":t("Run the fast test suite.","运行快速测试。")},
            {"label":t("Build","构建"),"description":t("Compile a release build.","编译发布版本。")}]},
        {"header":t("Timing","发布时间"),"question":t("When should it ship?","准备何时发布？"),"options":[
            {"label":t("Today","今天"),"description":t("Ship in the current window.","在当前窗口发布。")},
            {"label":t("Tomorrow","明天"),"description":t("Wait for the next window.","等待下一个发布窗口。")}]},
    ]


def install(agent, package, config_package):
    folder = agent / "local-packages/@juicesharp/rpiv-ask-user-question"
    shutil.copytree(package, folder, ignore=shutil.ignore_patterns("node_modules"))
    shutil.copytree(config_package, folder / "node_modules/@juicesharp/rpiv-config")
    settings = agent / "settings.json"
    config = json.loads(settings.read_text())
    config.setdefault("extensions", []).append(str(folder/"index.ts"))
    settings.write_text(json.dumps(config))


@contextmanager
def model(zh=False):
    server = ThreadingHTTPServer(("127.0.0.1", 0), ScriptedModel)
    server.requests = []
    server.fixture_tool = ("ask_user_question", {"questions": questions(zh)})
    server.fixture_reply = "Release decisions saved."
    threading.Thread(target=server.serve_forever, daemon=True).start()
    try:
        yield server
    finally:
        server.shutdown()
        server.server_close()


def run(binary, package, config_package, *, refresh=False):
    for cancel in [False, True]:
        with tempfile.TemporaryDirectory() as temp, model() as provider:
            agent, project, _ = seed(Path(temp), provider.server_port)
            install(agent, package, config_package)
            env = fixture_env(agent)
            bindings = {"ask_user_question":["rpiv-ask-user-question"]}
            env["PI_DESKTOP_QUESTION_TOOLS"] = json.dumps({} if refresh else bindings)
            rpc = Rpc(binary, agent, project, env=env)
            try:
                if refresh:
                    assert "ask_user_question" in {t["name"] for t in rpc.call("desktop_tools")["all"]}
                    assert rpc.refresh_adapters(questions=bindings)
                rpc.write(type="prompt", message="Prepare a release.")
                event = rpc.until(lambda e: e.get("type") in ("extension_ui_request","tool_execution_end","agent_end"))
                assert event.get("kind") == "ask_user_question", str(event)[:1800]
                assert event["toolCallId"] == "call-fixture" and event["questions"] == questions()
                if refresh:
                    assert not rpc.refresh_adapters(), "An open questionnaire was rebound during its turn"
                answers = [{"questionIndex": i, "question": row["question"], **a} for i, (row,a) in enumerate(zip(questions(),[
                    {"kind":"option","answer":"Preview"},{"kind":"multi","answer":None,"selected":["Unit tests","Build"]},
                    {"kind":"custom","answer":"Friday"}
                ]))]
                reply = {"cancelled": True} if cancel else {"result":{"cancelled":False,"answers":answers}}
                rpc.write(type="extension_ui_response",id=event["id"],**reply)
                end = rpc.until(lambda e: e.get("type") == "tool_execution_end")
                assert not end.get("isError"), end
                details = end["result"]["details"]
                assert details["cancelled"] == cancel, details
                if not cancel:
                    assert [a["kind"] for a in details["answers"]] == ["option","multi","custom"], details
                    assert details["answers"][0]["answer"] == "Preview" and details["answers"][2]["answer"] == "Friday", details
                    assert details["answers"][1]["selected"] == ["Unit tests","Build"], details
                rpc.until(lambda e: e.get("type") == "agent_end")
                if refresh:
                    assert rpc.refresh_adapters()
            finally:
                rpc.close()
    if refresh:
        check_sequential_refresh(binary, package, config_package)
    print("PASS published extension received ordered single, multiple and custom answers plus cancellation")


def check_sequential_refresh(binary, package, config_package):
    with tempfile.TemporaryDirectory() as temp, model() as provider:
        agent, project, _ = seed(Path(temp), provider.server_port)
        install(agent, package, config_package)
        provider.fixture_tools = [provider.fixture_tool, provider.fixture_tool]
        rpc = Rpc(binary, agent, project, env=dict(fixture_env(agent), PI_DESKTOP_QUESTION_TOOLS="{}"))
        try:
            assert rpc.refresh_adapters(questions={"ask_user_question":["rpiv-ask-user-question"]})
            rpc.write(type="prompt", message="Review the two releases.")
            def next_event():
                return rpc.until(lambda e: e.get("kind") == "ask_user_question" or e.get("type") in ("tool_execution_end","agent_end"))
            for call in ("call-fixture","call-fixture-1"):
                dialog = next_event()
                assert dialog.get("kind") == "ask_user_question" and dialog["toolCallId"] == call, dialog
                rpc.write(type="extension_ui_response", id=dialog["id"], cancelled=True)
                end = next_event()
                assert end["type"] == "tool_execution_end" and end["toolCallId"] == call, end
                assert end["result"]["details"]["cancelled"], end
            rpc.until(lambda e: e.get("type") == "agent_end")
        finally:
            rpc.close()
    print("PASS two registered tools requested together presented one questionnaire at a time after refresh")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("binary","package","config_package"):
        parser.add_argument(name,type=Path)
    parser.add_argument("--refresh", action="store_true")
    a = parser.parse_args()
    run(a.binary.resolve(),a.package.resolve(),a.config_package.resolve(), refresh=a.refresh)
