use super::*;
use serde_json::Map;
const CAPABILITIES:&str="sessionCapabilities";
use crate::tests::{gui_fixture, gui_reply};
use egui_kittest::Harness;
use std::time::{Duration, Instant};

#[test]
fn canvas_preferences_preserve_other_session_capabilities_and_legacy_path_keys() {
    assert_eq!(
        key(Path::new(r"\\?\c:\Users\demo\s.jsonl")),
        "C:/Users/demo/s.jsonl"
    );
    assert_eq!(
        key(Path::new(r"\\server\share\\s.jsonl")),
        "//server/share/s.jsonl"
    );
    let mut c = Map::new();
    c.insert(CAPABILITIES.into(), json!({"a":["pi-ui"],"b":["canvas"]}));
    crate::capabilities::change(&mut c, "a", "canvas", true);
    assert_eq!(c[CAPABILITIES]["a"], json!(["pi-ui", "canvas"]));
    crate::capabilities::change(&mut c, "a", "canvas", false);
    assert_eq!(c[CAPABILITIES]["a"], json!(["pi-ui"]));
    crate::capabilities::change(&mut c, "b", "canvas", false);
    assert!(c[CAPABILITIES].get("b").is_none());
}

fn request(h: &mut Harness<'_, App>, server: &tiny_http::Server) -> (tiny_http::Request, Value) {
    let end = Instant::now() + Duration::from_secs(15);
    loop {
        h.step();
        if let Some(mut req) = server.try_recv().unwrap() {
            let body = serde_json::from_reader(req.as_reader()).unwrap();
            return (req, body);
        }
        assert!(
            Instant::now() < end,
            "no provider request; errors {:?}",
            h.state().chats.iter().map(|c| &c.error).collect::<Vec<_>>()
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn wait_idle(h: &mut Harness<'_, App>, chat: usize) {
    let end = Instant::now() + Duration::from_secs(8);
    while h.state().chats[chat].busy {
        assert!(Instant::now() < end, "{}", h.state().chats[chat].error);
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn model_tool(req: tiny_http::Request, name: &str, args: Value) {
    let chunk = |delta, reason| json!({"id":"turn","object":"chat.completion.chunk","model":"local","created":1,"choices":[{"index":0,"delta":delta,"finish_reason":reason}]});
    let call = json!({"role":"assistant","tool_calls":[{"index":0,"id":format!("call-{name}"),"type":"function","function":{"name":name,"arguments":args.to_string()}}]});
    let body = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        chunk(call, Value::Null),
        chunk(json!({}), json!("tool_calls"))
    );
    req.respond(
        tiny_http::Response::from_string(body).with_header(
            tiny_http::Header::from_bytes("Content-Type", "text/event-stream").unwrap(),
        ),
    )
    .unwrap();
}
fn declared(body: &Value) -> Vec<&str> {
    body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| {
            t["function"]["name"]
                .as_str()
                .filter(|s| s.starts_with("canvas_"))
        })
        .collect()
}
fn last_tool_result(body: &Value) -> Value {
    let msg = body["messages"]
        .as_array()
        .unwrap()
        .iter()
        .rev()
        .find(|m| m["role"] == "tool")
        .unwrap();
    let text = msg["content"]
        .as_str()
        .or_else(|| msg["content"][0]["text"].as_str())
        .unwrap();
    serde_json::from_str(text).unwrap_or_else(|_| panic!("tool returned {text}"))
}

#[test]
#[ignore = "requires patched Rust worker and isolated loopback model"]
fn canvas_worker_round_trip_uses_only_enabled_session_and_keeps_background_focus() {
    let dir = tempfile::tempdir().unwrap();
    let (paths, project, server) = gui_fixture(&dir.path().canonicalize().unwrap());
    let mut h = Harness::builder()
        .with_size(egui::vec2(1280., 800.))
        .build_eframe(|cc| {
            App::create(
                &cc.egui_ctx,
                paths.clone(),
                Some(project.clone()),
                None,
                None,
            )
            .unwrap()
        });
    let ctx = h.ctx.clone();
    let first = h.state().selected.unwrap();
    h.state_mut().chats[first].draft = "No Canvas here".into();
    h.state_mut().send(&ctx, false).unwrap();
    let (req, body) = request(&mut h, &server);
    assert!(declared(&body).is_empty());
    gui_reply(req, "First chat");
    wait_idle(&mut h, first);
    h.state_mut().new_chat().unwrap();
    let source = h.state().selected.unwrap();
    h.state_mut().set_canvas_enabled(source, true).unwrap();
    h.state_mut().chats[source].draft = "Use the Canvas for a note".into();
    h.state_mut().send(&ctx, false).unwrap();
    let (mut req, body) = request(&mut h, &server);
    let names = declared(&body);
    assert_eq!(names.len(), 4);
    assert!(TOOLS.iter().all(|t| names.contains(t)));
    h.state_mut().select_chat(first);
    for (tool, args) in [
        (
            "canvas_present",
            json!({"id":"notes","title":"Lab note","kind":"markdown","payload":{"markdown":"Initial result"},"focus":true}),
        ),
        (
            "canvas_update",
            json!({"id":"notes","title":"Updated note","payloadPatch":{"markdown":"New result"}}),
        ),
        ("canvas_read", json!({"id":"notes"})),
        ("canvas_close", json!({"id":"notes"})),
    ] {
        model_tool(req, tool, args);
        let (next, body) = request(&mut h, &server);
        let result = last_tool_result(&body);
        assert_ne!(result["ok"], false, "{tool}: {result}");
        if tool == "canvas_read" {
            assert!(result.to_string().contains("Updated note"), "{result}");
        }
        assert_eq!(h.state().selected, Some(first));
        req = next;
    }
    gui_reply(req, "The canvas was updated, inspected, and closed");
    wait_idle(&mut h, source);
    let file = h.state().chats[source].file.as_ref().unwrap();
    assert_eq!(
        crate::storage::read_object(&paths.config()).unwrap()[CAPABILITIES][key(file)],
        json!(["canvas"])
    );
    assert!(!h.state().canvas_enabled(first));
    h.state_mut().select_chat(source);
    h.state_mut().set_canvas_enabled(source, false).unwrap();
    h.state_mut().chats[source].draft = "Nothing more".into();
    h.state_mut().send(&ctx, false).unwrap();
    let (req, body) = request(&mut h, &server);
    assert!(declared(&body).is_empty());
    gui_reply(req, "Done");
    wait_idle(&mut h, source);
}
