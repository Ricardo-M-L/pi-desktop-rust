use super::*;
use serde_json::json;
use std::fs;
use tiny_http::{Response, Server};

#[test]
fn voice_http_sends_wav_and_language_and_receive_bounded_text() {
    let server = Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr());
    let wav = audio::silence();
    let expected = wav.clone();
    let backend =
        std::thread::spawn(move || {
            let health = server.recv().unwrap();
            assert_eq!(health.url(), "/healthz");
            health.respond(Response::from_string("OK")).unwrap();
            let mut r = server.recv().unwrap();
            assert_eq!(r.url(), "/v1/audio/transcriptions");
            assert!(r.headers().iter().any(
                |h| h.field.equiv("Authorization") && h.value.as_str() == "Bearer fixture-only"
            ));
            let mut body = Vec::new();
            r.as_reader().read_to_end(&mut body).unwrap();
            assert!(body.windows(expected.len()).any(|b| b == expected));
            let form = String::from_utf8_lossy(&body);
            assert!(form.contains("name=\"language\"\r\n\r\nzh"));
            assert!(form.contains("audio/wav") && form.contains("name=\"response_format\""));
            r.respond(Response::from_string(r#"{"text":"本地转写"}"#))
                .unwrap();
        });
    let cfg = Config::load(Some(
        &json!({"provider":"codex-asr-serve","language":"zh","apiKey":"fixture-only","serverUrl":url}),
    ));
    let profile = tempfile::tempdir().unwrap();
    assert_eq!(provider::test(&cfg, profile.path()).unwrap(), "Connected");
    assert_eq!(
        provider::transcribe(&cfg, profile.path(), wav).unwrap(),
        "本地转写"
    );
    backend.join().unwrap();
}

#[cfg(unix)]
#[test]
fn voice_cli_uses_private_temporary_wav_and_removes_it_after_completion() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("fixture cli");
    let log = temp.path().join("path.txt");
    fs::write(&path, format!("#!/bin/sh\nif [ \"$1\" = --version ]; then echo fixture-1; exit; fi\ntest \"$1\" = transcribe && test -s \"$2\" && test \"$4\" = --content-type && test \"$5\" = audio/wav && test \"$6\" = --language && test \"$7\" = en || exit 2\nprintf '%s' \"$2\" > '{}'\nprintf '{{\"text\":\"fixture transcript\"}}'\n",log.display())).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let cfg = Config::load(Some(
        &json!({"provider":"codex-asr-cli","language":"en","cliBinaryPath":path}),
    ));
    assert_eq!(
        provider::test(&cfg, temp.path()).unwrap().trim(),
        "fixture-1"
    );
    assert_eq!(
        provider::transcribe(&cfg, temp.path(), audio::silence()).unwrap(),
        "fixture transcript"
    );
    assert!(!std::path::Path::new(fs::read_to_string(log).unwrap().as_str()).exists());
}

#[test]
fn voice_explicit_auth_file_and_saved_settings_keep_tokens_out_of_json() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("synthetic-auth.json");
    fs::write(&path,r#"{"auth_mode":"chatgpt","tokens":{"access_token":"not-a-real-token-just-a-local-fixture"}}"#).unwrap();
    let mut cfg = Config::load(Some(
        &json!({"provider":"none","codexAuthFile":path,"futureOption":42}),
    ));
    let token = cfg.file_token().unwrap();
    assert_eq!(cfg.provider, "codex-asr-builtin");
    cfg.codex_access_token = token.clone();
    assert_eq!(cfg.token(tmp.path()).unwrap(), token);
    assert!(!serde_json::to_string(&cfg).unwrap().contains(&token));
    cfg.codex_access_token.clear();
    assert_eq!(cfg.store(tmp.path(), false).unwrap()["futureOption"], 42);
    fs::write(
        path,
        r#"{"auth_mode":"api","OPENAI_API_KEY":"not-a-valid-key"}"#,
    )
    .unwrap();
    assert!(cfg.file_token().is_err());
}

#[test]
fn voice_dictation_replaces_unicode_selection_and_preserves_editor_undo() {
    let ctx = egui::Context::default();
    let id = editor_id(0);
    let mut chat = crate::conversation::Chat::new(PathBuf::from("fixture"), None, String::new());
    chat.draft = "前 old 后".into();
    let mut state = egui::text_edit::TextEditState::default();
    state
        .cursor
        .set_char_range(Some(egui::text::CCursorRange::two(
            egui::text::CCursor::new(2),
            egui::text::CCursor::new(5),
        )));
    egui::TextEdit::store_state(&ctx, id, state);
    chat.insert_dictation(&ctx, id, "听写");
    assert_eq!(chat.draft, "前 听写 后");
    let state = egui::TextEdit::load_state(&ctx, id).unwrap();
    assert_eq!(
        state.cursor.char_range().unwrap().as_sorted_char_range(),
        4..4
    );
    assert!(
        state
            .undoer()
            .has_undo(&(state.cursor.char_range().unwrap(), chat.draft.clone()))
    );
}

#[test]
fn voice_builtin_keeps_account_scope_and_parses_the_transcript_field() {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let encoded = URL_SAFE_NO_PAD
        .encode(br#"{"https://api.openai.com/auth":{"chatgpt_account_id":"fixture-account"}}"#);
    let token = format!("fixture.{encoded}.synthetic");
    let server = Server::http("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}/backend-api/transcribe", server.server_addr());
    let backend = std::thread::spawn(move || {
        let r = server.recv().unwrap();
        assert!(
            r.headers()
                .iter()
                .any(|h| h.field.equiv("ChatGPT-Account-Id")
                    && h.value.as_str() == "fixture-account")
        );
        assert!(
            r.headers()
                .iter()
                .any(|h| h.field.equiv("Authorization") && h.value.as_str().contains(".synthetic"))
        );
        r.respond(Response::from_string(r#"{"transcript":"builtin fixture"}"#))
            .unwrap();
    });
    let cfg = Config::default();
    assert_eq!(
        provider::post(&cfg, &endpoint, Some(&token), true, audio::silence()).unwrap(),
        "builtin fixture"
    );
    backend.join().unwrap();
}
