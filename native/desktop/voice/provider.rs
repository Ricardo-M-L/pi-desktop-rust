use super::{audio, config::Config};
use anyhow::{Context, Result, bail, ensure};
use serde_json::Value;
use std::{
    ffi::OsStr,
    fs::File,
    io::{Cursor, Read, Write},
    path::Path,
    process::Stdio,
    time::{Duration, Instant},
};

const BUILTIN: &str = "https://chatgpt.com/backend-api/transcribe";
const OUTPUT_LIMIT: u64 = 512 * 1024;
fn read_text(reader: impl Read) -> Result<String> {
    let mut text = String::new();
    reader.take(OUTPUT_LIMIT + 1).read_to_string(&mut text)?;
    ensure!(
        text.len() as u64 <= OUTPUT_LIMIT,
        "Transcription response is too large"
    );
    Ok(text)
}
fn run_cli(bin: &str, args: &[&OsStr], timeout: Duration) -> Result<String> {
    let out = tempfile::NamedTempFile::new()?;
    let err = tempfile::NamedTempFile::new()?;
    let mut child = crate::child_process::command(bin)
        .args(args)
        .stdin(Stdio::null())
        .stdout(out.reopen()?)
        .stderr(err.reopen()?)
        .spawn()
        .context("Cannot launch the configured transcription executable")?;
    let deadline = Instant::now() + timeout;
    let result = (|| -> Result<()> {
        loop {
            ensure!(
                out.as_file().metadata()?.len() <= OUTPUT_LIMIT
                    && err.as_file().metadata()?.len() <= OUTPUT_LIMIT,
                "Transcription executable produced too much output"
            );
            if let Some(status) = child.try_wait()? {
                ensure!(
                    status.success(),
                    "Transcription executable exited with {status}"
                );
                return Ok(());
            }
            ensure!(
                Instant::now() < deadline,
                "Transcription executable timed out"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result?;
    read_text(File::open(out.path())?)
}
fn account_id(token: &str) -> Option<String> {
    use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
    let payload = token.split('.').nth(1)?;
    if payload.len() > 65536 {
        return None;
    }
    let json: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload).ok()?).ok()?;
    let id = json["https://api.openai.com/auth"]["chatgpt_account_id"]
        .as_str()
        .or_else(|| json["chatgpt_account_id"].as_str())?;
    (!id.is_empty()
        && id.len() <= 256
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')))
    .then(|| id.to_owned())
}

pub(super) fn post(
    cfg: &Config,
    endpoint: &str,
    token: Option<&str>,
    builtin: bool,
    audio: Vec<u8>,
) -> Result<String> {
    let boundary = format!("pi-{}", uuid::Uuid::new_v4().simple());
    let start = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"audio.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
    );
    let mut end = String::from("\r\n");
    if !builtin {
        end += &format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"response_format\"\r\n\r\njson\r\n"
        );
    }
    if cfg.language != "auto" {
        end += &format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\n{}\r\n",
            cfg.language
        );
    }
    end += &format!("--{boundary}--\r\n");
    let len = start.len() + audio.len() + end.len();
    let agent = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(Duration::from_millis(cfg.timeout_ms))
        .build();
    let mut request = agent
        .post(endpoint)
        .set("Accept", "application/json")
        .set(
            "Content-Type",
            &format!("multipart/form-data; boundary={boundary}"),
        )
        .set("Content-Length", &len.to_string());
    if let (true, Some(token)) = (builtin, token)
        && let Some(account) = account_id(token)
    {
        request = request.set("ChatGPT-Account-Id", &account);
    }
    if let Some(token) = token.filter(|t| !t.is_empty()) {
        request = request.set("Authorization", &format!("Bearer {token}"));
    }
    let result = request.send(
        Cursor::new(start)
            .chain(Cursor::new(audio))
            .chain(Cursor::new(end)),
    );
    let response = match result {
        Ok(r) => r,
        Err(ureq::Error::Status(401 | 403, _)) => bail!("Voice authentication failed"),
        Err(ureq::Error::Status(status, _)) => bail!("Voice service returned HTTP {status}"),
        Err(ureq::Error::Transport(e)) => bail!("Voice connection failed: {}", e.kind()),
    };
    ensure!(
        (200..300).contains(&response.status()),
        "Unexpected voice service redirect"
    );
    let text = read_text(response.into_reader())?;
    match serde_json::from_str::<Value>(&text) {
        Ok(value) => ["text", "transcript", "result"]
            .into_iter()
            .take(if builtin { 3 } else { 1 })
            .find_map(|k| value[k].as_str())
            .map(str::to_owned)
            .context("Transcription response has no text"),
        Err(_) if builtin && !text.trim().is_empty() && !text.trim_start().starts_with('{') => {
            Ok(text.trim().to_owned())
        }
        _ => bail!("Invalid transcription response"),
    }
}
pub(super) fn transcribe(cfg: &Config, profile: &Path, audio: Vec<u8>) -> Result<String> {
    cfg.validate()?;
    ensure!(
        audio.len() <= audio::MAX_BYTES && audio.len() > 44,
        "Invalid recording size"
    );
    match cfg.provider.as_str() {
        "codex-asr-cli" => {
            let mut file = tempfile::Builder::new()
                .prefix("pi-asr-")
                .suffix(".wav")
                .tempfile()?;
            file.write_all(&audio)?;
            file.flush()?;
            drop(audio);
            let path = file.into_temp_path();
            let mut args = vec![
                OsStr::new("transcribe"),
                path.as_os_str(),
                OsStr::new("--json"),
                OsStr::new("--content-type"),
                OsStr::new("audio/wav"),
            ];
            if cfg.language != "auto" {
                args.extend([OsStr::new("--language"), OsStr::new(&cfg.language)]);
            }
            let output = run_cli(cfg.cli(), &args, Duration::from_millis(cfg.timeout_ms))?;
            match serde_json::from_str::<Value>(&output) {
                Ok(v) => v["text"]
                    .as_str()
                    .map(str::to_owned)
                    .context("No text in CLI transcription"),
                Err(_) if !output.trim().is_empty() => Ok(output.trim().to_owned()),
                _ => bail!("Empty CLI transcription"),
            }
        }
        "codex-asr-serve" => post(
            cfg,
            &format!(
                "{}/v1/audio/transcriptions",
                cfg.server_url.trim().trim_end_matches('/')
            ),
            Some(&cfg.api_key),
            false,
            audio,
        ),
        _ => post(cfg, BUILTIN, Some(&cfg.token(profile)?), true, audio),
    }
}
pub(super) fn test(cfg: &Config, profile: &Path) -> Result<String> {
    cfg.validate()?;
    match cfg.provider.as_str() {
        "codex-asr-cli" => run_cli(
            cfg.cli(),
            &[OsStr::new("--version")],
            Duration::from_secs(5),
        ),
        "codex-asr-serve" => {
            let agent = ureq::AgentBuilder::new()
                .redirects(0)
                .timeout(Duration::from_secs(5))
                .build();
            let res = agent
                .get(&format!(
                    "{}/healthz",
                    cfg.server_url.trim().trim_end_matches('/')
                ))
                .call()?;
            ensure!(
                (200..300).contains(&res.status()),
                "Unexpected health check response"
            );
            Ok("Connected".into())
        }
        _ => {
            transcribe(cfg, profile, audio::silence())?;
            Ok("Connected".into())
        }
    }
}
