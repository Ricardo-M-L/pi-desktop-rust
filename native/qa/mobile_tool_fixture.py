"""Saved calls checked through a real paired connection against Electron's card projector."""
import json


CARD = {
    "template": "kv",
    "icon": "list",
    "fields": {"title": "$.args.label", "result": "$.output.text", "code": "$.details.code"},
}


def cases():
    return [
        {"id": "shell-tail", "toolName": "run_terminal_cmd", "args": {"command": "head\nsecond"},
         "details": {"exitCode": 3}, "isError": True, "output": "START" + "b" * 4190 + "END"},
        {"id": "read-json", "toolName": "read", "args": {"path": "README.md", "offset": 8, "limit": 2},
         "output": json.dumps({"content": [{"text": "📖 "}, {"text": "文" * 2100}]}, ensure_ascii=False)},
        {"id": "edit-pairs", "toolName": "edit", "args": {"path": "a.txt", "edits": [
            {"oldText": "left\n", "newText": "right\nadded\n"}, {"oldText": "last", "newText": ""}]},
         "output": "saved"},
        {"id": "edit-diff", "toolName": "edit", "args": {"path": "z.txt"},
         "details": {"diff": "--- old\n+++ new\n@@\n-a\n+b\n+c"}, "output": "saved"},
        {"id": "write-body", "toolName": "write", "args": {"path": "w.txt", "content": "line\n" * 510},
         "output": "wrote file"},
        {"id": "grep", "toolName": "ffgrep", "args": {"pattern": "文", "path": "."}, "output": "第1行"},
        {"id": "find", "toolName": "fffind", "args": {"pattern": "*.rs"}, "output": ""},
        {"id": "fallback", "toolName": "qa_plain_tool", "args": {}, "output": "plain"},
        {"id": "codemode-nested", "toolName": "codemode",
         "args": {"code": "await tools.edit({path: 'src/a.rs'})"},
         "details": {"calls": [
             {"id": "read", "name": "read", "args": '{"path":"src/a.rs"}'},
             {"id": "patch", "name": "edit", "status": "ok", "args": '{"path":"src/a.rs"'},
             {"id": "fail", "name": "write", "status": "error", "additions": 99}]},
         "nestedCalls": {"calls": [{"id":"patch","name":"edit","arguments":{"path":"src/a.rs",
                        "oldText":"unchanged\nold\n","newText":"unchanged\nnew\nnewer\n"}}]},
         "output": "Script completed\r\nWall time 1.25 seconds\r\nOutput:\r\n" + "文" * 4200},
        {"id": "codemode-inline", "toolName": "codemode",
         "args": {"code": "await tools.write({path: 'a', content: 'one\\ntwo'})"},
         "details": {"calls": [{"name":"write","args":"incomplete"}]}, "output":"ok"},
        {"id": "codemode-empty", "toolName": "codemode", "args": {"code": "// comment\n  const value = 4"},
         "output": " plain output "},
        {"id": "custom", "toolName": "qa_mapped_tool", "args": {"label": "Project card"},
         "details": {"code": 23}, "output": '{"text":"result text"}', "card": CARD},
        {"id": "custom-large", "toolName": "qa_mapped_tool", "args": {"label": "Large card"},
         "details": {"code": 42}, "output": "Z" * 17000, "card": CARD},
    ]


def install(main, session):
    directory = main / ".pi/desktop/adapters"
    directory.mkdir(parents=True, exist_ok=True)
    adapter = {"schemaVersion": 1, "id": "fixture-mobile-kv", "tier": "native",
               "match": {"tools": ["qa_mapped_tool"]}, "toolCard": CARD}
    (directory / "mobile.adapter.json").write_text(json.dumps(adapter))
    rows = [json.loads(line) for line in session.read_text().splitlines()]
    def exchange(parent, spec):
        identifier = spec["id"]
        call = {"type": "toolCall", "id": identifier, "name": spec["toolName"], "arguments": spec["args"]}
        timestamp = "2026-01-01T00:00:00Z"
        return [
            {"type": "message", "id": identifier+"-request", "parentId": parent, "timestamp": timestamp,
             "message": {"role": "assistant", "content": [call]}},
            {"type": "message", "id": identifier+"-result", "parentId": identifier+"-request", "timestamp": timestamp,
             "message": {"role": "toolResult", "toolName": spec["toolName"], "toolCallId": identifier,
                         "isError": spec.get("isError", False), "details": spec.get("details"),
                         "content": [{"type": "text", "text": spec["output"]}],
                         **({"nestedCalls": spec["nestedCalls"]} if "nestedCalls" in spec else {})}},
        ]
    output = []
    for row in rows:
        if row["id"] == "a2":
            output.extend(exchange(row["parentId"], {"id":"hidden-call", "toolName":"read", "args":{}, "output":"OFF-BRANCH"}))
            historic = exchange(row["parentId"], {"id":"archived-call", "toolName":"read", "args":{}, "output":"EARLY"})
            output.extend(historic)
            row["parentId"] = historic[-1]["id"]
        if row["id"] == "a20":
            parent = row["parentId"]
            for item in cases():
                items = exchange(parent, item)
                output.extend(items)
                parent = items[-1]["id"]
            row["parentId"] = parent
        output.append(row)
    session.write_text("".join(json.dumps(row, ensure_ascii=False)+"\n" for row in output))
