use super::*;
use anyhow::{Context, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{fs::File, io::Read, os::fd::FromRawFd};

fn activity<T>(app: &AndroidApp, op: impl FnOnce(&mut Env, &JObject) -> Result<T>) -> Result<T> {
    JavaVM::singleton()?.attach_current_thread(|env: &mut Env| -> Result<_> {
        let raw = app.activity_as_ptr().cast();
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&raw)? };
        let result = op(env, &activity);
        if env.exception_check() {
            env.exception_clear();
        }
        result
    })
}
pub(crate) fn choose(app: &AndroidApp, kind: &str) -> Result<()> {
    activity(app, |env, a| {
        let kind = env.new_string(kind)?;
        env.call_method(
            a,
            jni_str!("chooseAttachment"),
            jni_sig!("(Ljava/lang/String;)V"),
            &[JValue::Object(&kind)],
        )?;
        Ok(())
    })
}
pub(crate) fn result(app: &AndroidApp) -> Result<Option<Value>> {
    activity(app, |env, a| {
        let o = env
            .call_method(
                a,
                jni_str!("takeAttachmentResult"),
                jni_sig!("()Ljava/lang/String;"),
                &[],
            )?
            .l()?;
        if o.is_null() {
            return Ok(None);
        }
        let text = env.cast_local::<JString>(o)?.try_to_string(env)?;
        Ok(Some(serde_json::from_str(&text)?))
    })
}
pub(crate) fn prepare(app: &AndroidApp, uri: &str) -> Result<(String, String, String)> {
    let (name, mime, file) = activity(app, |env, a| {
        let uri = env.new_string(uri)?;
        let value = JValue::Object(&uri);
        let info = env
            .call_method(
                a,
                jni_str!("describeAttachment"),
                jni_sig!("(Ljava/lang/String;)Ljava/lang/String;"),
                &[value],
            )?
            .l()?;
        let info: Value =
            serde_json::from_str(&env.cast_local::<JString>(info)?.try_to_string(env)?)?;
        let mut name = info["name"].as_str().unwrap_or("file").to_owned();
        let mut mime = info["mime"]
            .as_str()
            .unwrap_or("application/octet-stream")
            .to_owned();
        let photo =
            mime.starts_with("image/") && !matches!(mime.as_str(), "image/gif" | "image/svg+xml");
        let photo_fd = if photo {
            match env.call_method(
                a,
                jni_str!("openPhoto"),
                jni_sig!("(Ljava/lang/String;II)I"),
                &[value, JValue::Int(2048), JValue::Int(85)],
            ) {
                Ok(v) => Some(v.i()?),
                Err(_) => {
                    env.exception_clear();
                    None
                }
            }
        } else {
            None
        };
        let fd = if let Some(fd) = photo_fd {
            name = format!(
                "{}.jpg",
                name.rsplit_once('.').map(|p| p.0).unwrap_or(&name)
            );
            mime = "image/jpeg".into();
            fd
        } else {
            env.call_method(
                a,
                jni_str!("openAttachment"),
                jni_sig!("(Ljava/lang/String;)I"),
                &[value],
            )?
            .i()?
        };
        ensure!(fd >= 0, "Android could not open the file");
        // The Java method detached this descriptor. The returned File owns it.
        Ok((name, mime, unsafe { File::from_raw_fd(fd) }))
    })?;
    let mut bytes = Vec::new();
    const LIMIT: u64 = 10 * 1024 * 1024;
    if let Ok(meta) = file.metadata() {
        ensure!(meta.len() <= LIMIT, "Attachment exceeds 10 MiB");
        bytes.reserve(meta.len() as usize);
    }
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .context("Could not read attachment")?;
    ensure!(!bytes.is_empty(), "Attachment is empty");
    ensure!(bytes.len() as u64 <= LIMIT, "Attachment exceeds 10 MiB");
    Ok((name, mime, STANDARD.encode(bytes)))
}
