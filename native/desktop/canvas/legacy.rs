// Chromium writes the packaged Electron renderer's Zustand state under the file origin.
// Open a private snapshot: normal LevelDB recovery writes LOG, LOCK and manifest files.
use super::store::{self, Store, Surface};
use crate::storage;
use anyhow::{Context, Result, bail, ensure};
use rusty_leveldb::{DB, Options};
use serde::Deserialize;
use std::{fs, path::Path, sync::mpsc, thread};

const KEY: &[u8] = b"_file://\0\x01pi-desktop:canvas-state-v1";

pub(super) fn start(desktop: &Path) -> Option<mpsc::Receiver<Result<()>>> {
    let old = desktop.join("Local Storage").join("leveldb");
    let native = store::file(desktop);
    if native.exists() || !old.join("CURRENT").is_file() {
        return None;
    }
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("pi-canvas-import".into())
        .spawn(move || {
            let result =
                import(&old, &native).context("Could not import the Electron canvas profile");
            let _ = tx.send(result);
        });
    Some(rx)
}

#[derive(Deserialize)]
struct Saved {
    state: BrowserState,
    version: u32,
}
#[derive(Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct BrowserState {
    surfaces: Vec<Surface>,
    active_surface_id: Option<String>,
    layout_mode: String,
}
impl Default for BrowserState {
    fn default() -> Self {
        Self {
            surfaces: Vec::new(),
            active_surface_id: None,
            layout_mode: "single".into(),
        }
    }
}
fn decode(raw: &[u8]) -> Result<Store> {
    let (&tag, data) = raw
        .split_first()
        .context("Empty Chromium localStorage value")?;
    let content = match tag {
        // Blink uses Latin-1 for its one-byte strings, and little-endian UTF-16 otherwise.
        1 => data.iter().map(|&c| char::from(c)).collect(),
        0 => {
            ensure!(data.len() % 2 == 0, "Invalid UTF-16 storage value");
            String::from_utf16(
                &data
                    .chunks_exact(2)
                    .map(|p| u16::from_le_bytes([p[0], p[1]]))
                    .collect::<Vec<_>>(),
            )?
        }
        _ => bail!("Unknown Chromium localStorage encoding"),
    };
    let saved: Saved = serde_json::from_str(&content)?;
    ensure!(
        saved.version == 1,
        "Unknown canvas profile version {}",
        saved.version
    );
    let b = saved.state;
    let skip = b.surfaces.len().saturating_sub(24);
    Ok(Store {
        surfaces: b
            .surfaces
            .iter()
            .skip(skip)
            .map(Surface::persisted)
            .collect(),
        active_surface_id: b.active_surface_id,
        grid: b.layout_mode == "grid",
    })
}
fn snapshot(old: &Path, out: &Path) -> Result<()> {
    // Keep only the manifest, numbered journal and table files. Chromium may compact
    // while it is open; a changed manifest or journal invalidates this snapshot.
    let current = fs::read_to_string(old.join("CURRENT"))?;
    let manifest = current.trim();
    ensure!(
        manifest.strip_prefix("MANIFEST-").is_some_and(digits),
        "Invalid Chromium manifest path"
    );
    let mut live = Vec::new();
    for entry in fs::read_dir(old)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let is_table = name
            .rsplit_once('.')
            .is_some_and(|(n, ext)| digits(n) && matches!(ext, "sst" | "ldb"));
        let is_journal = name.strip_suffix(".log").is_some_and(digits);
        if !(name == manifest || is_table || is_journal) {
            continue;
        }
        ensure!(
            entry.file_type()?.is_file(),
            "Unexpected Chromium database file"
        );
        let path = entry.path();
        let meta = fs::metadata(&path)?;
        let len = fs::copy(&path, out.join(name))?;
        ensure!(len == meta.len(), "Chromium storage changed during import");
        if !is_table {
            live.push((path, len, meta.modified()?));
        }
    }
    for (p, len, time) in live {
        let meta = fs::metadata(p)?;
        ensure!(
            meta.len() == len && meta.modified()? == time,
            "Chromium storage changed during import"
        );
    }
    ensure!(
        fs::read_to_string(old.join("CURRENT"))? == current,
        "Chromium changed the active manifest"
    );
    fs::write(out.join("CURRENT"), current)?;
    Ok(())
}
fn digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit())
}
fn import(old: &Path, native: &Path) -> Result<()> {
    let read = || -> Result<Option<Store>> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("pi-canvas-import-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = builder.tempdir()?;
        snapshot(old, dir.path())?;
        let mut db = DB::open(
            dir.path(),
            Options {
                create_if_missing: false,
                paranoid_checks: true,
                max_open_files: 16,
                block_cache_capacity_bytes: 512 * 1024,
                ..Default::default()
            },
        )?;
        let seq = db.get_snapshot();
        db.get_at(&seq, KEY)?.map(|raw| decode(&raw)).transpose()
    };
    let state = match read() {
        Ok(value) => value,
        Err(_) => read()?,
    };
    // A concurrent native window may have already migrated or started a fresh canvas.
    storage::edit_json(native, |disk: &mut Store| {
        if !native.try_exists()? {
            *disk = state.unwrap_or_default();
        }
        Ok(())
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn reads_live_chromium_store_without_writing_to_it_and_keeps_native_edits() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("Local Storage/leveldb");
        fs::create_dir_all(&old).unwrap();
        let mut browser = DB::open(&old, Options::default()).unwrap();
        let state = json!({"version":1,"state":{"surfaces":[{"id":"guide","title":"图像","kind":"markdown","payload":{"markdown":"Café 日本語"},"source":"ai","createdAt":1,"updatedAt":2}],"activeSurfaceId":"guide","layoutMode":"grid"}});
        let mut raw = vec![0];
        for unit in state.to_string().encode_utf16() {
            raw.extend(unit.to_le_bytes());
        }
        browser.put(KEY, &raw).unwrap();
        browser.flush().unwrap();
        let before: Vec<_> = fs::read_dir(&old)
            .unwrap()
            .map(|p| p.unwrap().path())
            .map(|p| {
                let data = fs::read(&p).unwrap();
                (p, data)
            })
            .collect();
        let path = store::file(dir.path());
        import(&old, &path).unwrap();
        let mut migrated: Store = storage::read_json(&path).unwrap();
        assert!(migrated.grid);
        assert_eq!(migrated.get("guide").unwrap().title, "图像");
        assert_eq!(
            migrated.get("guide").unwrap().payload["markdown"],
            "Café 日本語"
        );
        migrated.close(&path, &json!({"all":true}), None).unwrap();
        import(&old, &path).unwrap();
        assert!(
            storage::read_json::<Store>(&path)
                .unwrap()
                .surfaces
                .is_empty()
        );
        assert!(before.iter().all(|(p, data)| fs::read(p).unwrap() == *data));
    }
    #[test]
    fn imports_a_real_electron_local_storage_journal() {
        let dir = tempfile::tempdir().unwrap();
        let old = dir.path().join("Local Storage/leveldb");
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("CURRENT"), b"MANIFEST-000001\n").unwrap();
        fs::write(
            old.join("000003.log"),
            include_bytes!("../../qa/fixtures/canvas-chromium/journal.bin"),
        )
        .unwrap();
        fs::write(
            old.join("MANIFEST-000001"),
            include_bytes!("../../qa/fixtures/canvas-chromium/manifest.bin"),
        )
        .unwrap();
        let path = store::file(dir.path());
        import(&old, &path).unwrap();
        let m: Store = storage::read_json(&path).unwrap();
        assert_eq!(m.active_surface_id.as_deref(), Some("migrate"));
        assert_eq!(m.get("migrate").unwrap().title, "画布保存");
        assert_eq!(m.get("migrate").unwrap().payload["markdown"], "# 读取");
        assert!(m.grid);
    }
    #[test]
    fn chromium_single_byte_string_is_latin1() {
        let text =
            r#"{"version":1,"state":{"surfaces":[],"layoutMode":"grid","activeSurfaceId":"é"}}"#;
        let raw = std::iter::once(1)
            .chain(text.chars().map(|v| v as u8))
            .collect::<Vec<_>>();
        assert_eq!(
            decode(&raw).unwrap().active_surface_id.as_deref(),
            Some("é")
        );
        assert!(decode(&[0, 1]).is_err());
    }
}
