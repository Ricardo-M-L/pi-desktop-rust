use super::*;
use anyhow::{Context, ensure};
use base64::{engine::general_purpose::STANDARD, write::EncoderWriter};
use serde_json::Value;
use std::{
    fs::File,
    io::{self, Read, Seek},
    os::fd::FromRawFd,
    sync::{Arc, Mutex},
};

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
    take_json(app, jni_str!("takeAttachmentResult"))
}
pub(crate) fn incoming(app: &AndroidApp) -> Result<Option<Value>> {
    take_json(app, jni_str!("takeIncomingIntent"))
}
fn take_json(app: &AndroidApp, method: &jni::strings::JNIStr) -> Result<Option<Value>> {
    activity(app, |env, a| {
        let o = env
            .call_method(a, method, jni_sig!("()Ljava/lang/String;"), &[])?
            .l()?;
        if o.is_null() {
            return Ok(None);
        }
        let text = env.cast_local::<JString>(o)?.try_to_string(env)?;
        Ok(Some(serde_json::from_str(&text)?))
    })
}
fn open(app: &AndroidApp, uri: &str) -> Result<(String, String, File)> {
    activity(app, |env, a| {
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
    })
}

const LIMIT: u64 = 10 * 1024 * 1024;
fn copy_bounded(file: &mut File, out: &mut impl io::Write) -> Result<()> {
    if let Ok(meta) = file.metadata() {
        ensure!(meta.len() <= LIMIT, "Attachment exceeds 10 MiB");
    }
    let count = io::copy(&mut file.take(LIMIT + 1), out).context("Could not read attachment")?;
    ensure!(count > 0, "Attachment is empty");
    ensure!(count <= LIMIT, "Attachment exceeds 10 MiB");
    Ok(())
}

#[derive(Clone)]
pub(crate) enum Source {
    Picked(String),
    Shared(Arc<SharedFile>),
}
pub(crate) struct SharedFile {
    pub name: String,
    mime: String,
    file: Mutex<File>,
}

impl SharedFile {
    pub fn stage(app: &AndroidApp, uri: &str) -> Result<Self> {
        let (name, mime, mut input) = open(app, uri)?;
        let dir = app
            .internal_data_path()
            .context("Android storage unavailable")?;
        // An unlinked temporary file survives expiry of the sender's URI grant.
        // Closing the draft, removing the item or exiting the process releases it.
        let mut file = tempfile::tempfile_in(dir)?;
        copy_bounded(&mut input, &mut file)?;
        Ok(Self {
            name,
            mime,
            file: Mutex::new(file),
        })
    }
}

impl Source {
    pub fn prepare(&self, app: &AndroidApp) -> Result<(String, String, String)> {
        let mut writer = EncoderWriter::new(Vec::new(), &STANDARD);
        let (name, mime) = match self {
            Self::Picked(uri) => {
                let (name, mime, mut input) = open(app, uri)?;
                copy_bounded(&mut input, &mut writer)?;
                (name, mime)
            }
            Self::Shared(data) => {
                let mut file = data
                    .file
                    .lock()
                    .map_err(|_| anyhow::anyhow!("Shared file unavailable"))?;
                file.rewind()?;
                copy_bounded(&mut file, &mut writer)?;
                (data.name.clone(), data.mime.clone())
            }
        };
        Ok((name, mime, String::from_utf8(writer.finish()?)?))
    }
}
