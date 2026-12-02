use super::library::Failure;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::{Value, json};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const LIMIT: usize = 10 * 1024 * 1024;
const BAD: Failure = Failure("bad_request", "Invalid attachment");
const MISSING: Failure = Failure("not_found", "Attachment not found");
const LARGE: Failure = Failure("bad_request", "Attachment exceeds 10 MiB");
const IO: Failure = Failure("internal", "Could not save the attachment");

fn directory(profile: &Path) -> Result<PathBuf, Failure> {
    let dir = profile.join("clipboard-images");
    match fs::create_dir(&dir) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err(IO),
    }
    if !dir
        .symlink_metadata()
        .is_ok_and(|m| m.is_dir() && !m.is_symlink())
    {
        return Err(IO);
    }
    Ok(dir)
}

fn safe_name(name: &str) -> String {
    let mut clean = String::new();
    let mut replacing = false;
    for c in icu_normalizer::ComposingNormalizer::new_nfc()
        .normalize(name)
        .chars()
    {
        let reserved = c.is_whitespace() || c.is_control() || r#"\/:*?"<>|"#.contains(c);
        if !reserved {
            clean.push(c)
        } else if !replacing {
            clean.push('_');
        }
        replacing = reserved;
    }
    let clean = clean.trim_start_matches('.');
    let mut units = 0;
    let mut bytes = 0;
    for c in clean.chars().rev() {
        if units + c.len_utf16() > 80 || bytes + c.len_utf8() > 230 {
            break;
        }
        units += c.len_utf16();
        bytes += c.len_utf8();
    }
    let name = &clean[clean.len() - bytes..];
    if name.is_empty() {
        "file".into()
    } else {
        name.into()
    }
}

pub(super) struct Upload {
    file: NamedTempFile,
    name: String,
    size: usize,
}
impl Upload {
    pub fn prepare(profile: &Path, params: &Value) -> Result<Self, Failure> {
        let fields = params.as_object().filter(|o| o.len() == 3).ok_or(BAD)?;
        let name = fields
            .get("name")
            .and_then(Value::as_str)
            .filter(|s| (1..=200).contains(&s.encode_utf16().count()))
            .ok_or(BAD)?;
        fields
            .get("mime")
            .and_then(Value::as_str)
            .filter(|s| s.encode_utf16().count() <= 100)
            .ok_or(BAD)?;
        let encoded = params["data"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or(BAD)?;
        if encoded.len() > LIMIT.div_ceil(3) * 4 {
            return Err(LARGE);
        }
        let dir = directory(profile)?;
        let mut file = NamedTempFile::new_in(dir).map_err(|_| IO)?;
        let mut reader =
            base64::read::DecoderReader::new(encoded.as_bytes(), &STANDARD).take(LIMIT as u64 + 1);
        let size = std::io::copy(&mut reader, file.as_file_mut()).map_err(|e| {
            if e.kind() == std::io::ErrorKind::InvalidData {
                BAD
            } else {
                IO
            }
        })? as usize;
        if size > LIMIT {
            return Err(LARGE);
        }
        if size == 0 {
            return Err(BAD);
        }
        file.flush().map_err(|_| IO)?;
        Ok(Self {
            file,
            name: name.into(),
            size,
        })
    }

    // Publishing is the only write performed while the gateway holds its authorization lock.
    pub fn publish(mut self) -> Result<Value, Failure> {
        let name = safe_name(&self.name);
        let dir = self.file.path().parent().ok_or(IO)?.to_owned();
        loop {
            let prefix = uuid::Uuid::new_v4().simple().to_string();
            let path = dir.join(format!("pi-clipboard-{}-{name}", &prefix[..8]));
            match self.file.persist_noclobber(&path) {
                Ok(_) => return Ok(json!({"path":path,"size":self.size,"name":self.name})),
                Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => self.file = e.file,
                Err(_) => return Err(IO),
            }
        }
    }
}

pub(super) fn get(profile: &Path, params: &Value) -> Result<Value, Failure> {
    let path = params
        .as_object()
        .filter(|o| o.len() == 1)
        .and_then(|o| o.get("path"))
        .and_then(Value::as_str)
        .filter(|p| !p.is_empty() && p.encode_utf16().count() <= 4096)
        .ok_or(BAD)?;
    let dir = directory(profile)
        .and_then(|d| d.canonicalize().map_err(|_| MISSING))
        .map_err(|_| MISSING)?;
    let path = Path::new(path).canonicalize().map_err(|_| MISSING)?;
    if path.parent() != Some(dir.as_path())
        || !path
            .file_name()
            .is_some_and(|s| s.to_string_lossy().starts_with("pi-clipboard-"))
    {
        return Err(MISSING);
    }
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(MISSING);
    }
    let file = super::library::open_regular(&path).map_err(|_| MISSING)?;
    let length = file.metadata().map_err(|_| MISSING)?.len();
    if length > LIMIT as u64 {
        return Err(LARGE);
    }
    let mut bytes = Vec::with_capacity(length as usize);
    file.take(LIMIT as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| MISSING)?;
    if bytes.len() > LIMIT {
        return Err(LARGE);
    }
    let mime = match path
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "bmp" => "image/bmp",
        "md" => "text/markdown",
        "txt" => "text/plain",
        _ => "application/octet-stream",
    };
    Ok(json!({"mime":mime,"data":STANDARD.encode(bytes)}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn payload(name: &str, bytes: &[u8]) -> Value {
        json!({"name":name,"mime":"text/plain","data":STANDARD.encode(bytes)})
    }
    #[test]
    fn uploads_keep_original_name_and_publish_only_complete_files() {
        let profile = tempfile::tempdir().unwrap();
        let original = "..cafe\u{301}  / 发布.md";
        let p = payload(original, b"release");
        let stage = Upload::prepare(profile.path(), &p).ok().unwrap();
        let dir = profile.path().join("clipboard-images");
        assert!(
            !fs::read_dir(&dir)
                .unwrap()
                .flatten()
                .any(|f| f.file_name().to_string_lossy().starts_with("pi-clipboard-"))
        );
        drop(stage);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 0);
        let first = Upload::prepare(profile.path(), &p)
            .ok()
            .unwrap()
            .publish()
            .ok()
            .unwrap();
        let second = Upload::prepare(profile.path(), &p)
            .ok()
            .unwrap()
            .publish()
            .ok()
            .unwrap();
        assert_eq!(first["name"], original);
        assert_eq!(first["size"], 7);
        assert_ne!(first["path"], second["path"]);
        assert!(first["path"].as_str().unwrap().ends_with("-café_发布.md"));
        assert_eq!(
            get(profile.path(), &json!({"path":first["path"]}))
                .ok()
                .unwrap(),
            json!({"mime":"text/markdown","data":STANDARD.encode(b"release")})
        );
    }
    #[test]
    fn limits_apply_to_encoded_and_decoded_bytes_and_failed_uploads_are_cleaned_up() {
        let profile = tempfile::tempdir().unwrap();
        for bad in [
            json!({}),
            json!({"name":"","mime":"","data":"YQ=="}),
            json!({"name":"f","mime":"","data":"!"}),
            json!({"name":"f","mime":"","data":""}),
            json!({"name":"f","mime":"","data":"YQ==","more":true}),
        ] {
            assert!(Upload::prepare(profile.path(), &bad).is_err());
        }
        let value = payload("a.txt", &vec![0; LIMIT + 1]);
        assert!(matches!(
            Upload::prepare(profile.path(), &value),
            Err(Failure("bad_request", _))
        ));
        drop(value);
        let exact = payload("a.txt", &vec![1; LIMIT]);
        assert_eq!(
            Upload::prepare(profile.path(), &exact).ok().unwrap().size,
            LIMIT
        );
        assert_eq!(
            fs::read_dir(profile.path().join("clipboard-images"))
                .unwrap()
                .count(),
            0
        );
    }
    #[test]
    fn readback_accepts_desktop_pastes_and_stays_in_the_attachment_directory() {
        let profile = tempfile::tempdir().unwrap();
        let dir = directory(profile.path()).ok().unwrap();
        let name = "pi-clipboard-0d9f4c2e-1b2a-4c3d-9e8f-001122334455.PNG";
        let file = dir.join(name);
        fs::write(&file, b"png bytes").unwrap();
        assert_eq!(
            get(profile.path(), &json!({"path":file})).ok().unwrap()["mime"],
            "image/png"
        );
        let outside = profile.path().join(name);
        fs::write(&outside, b"out").unwrap();
        let hidden = dir.join("another-file.txt");
        fs::write(&hidden, b"hidden").unwrap();
        for path in [&outside, &hidden, &dir] {
            assert!(matches!(
                get(profile.path(), &json!({"path":path})),
                Err(Failure("not_found", _))
            ));
        }
        #[cfg(unix)]
        {
            let link = dir.join("pi-clipboard-link.md");
            std::os::unix::fs::symlink(&outside, &link).unwrap();
            assert!(matches!(
                get(profile.path(), &json!({"path":link})),
                Err(Failure("not_found", _))
            ));
        }
        let large = fs::File::create(file.as_path()).unwrap();
        large.set_len(LIMIT as u64 + 1).unwrap();
        assert!(matches!(
            get(profile.path(), &json!({"path":file})),
            Err(Failure("bad_request", _))
        ));
    }
}
