// Chromium writes the packaged Electron renderer's Zustand state under the file origin.
// Open a private snapshot: normal LevelDB recovery writes LOG, LOCK and manifest files.
use super::store::{self, Store, Surface};
use crate::storage;
use anyhow::{Context, Result, ensure};
#[cfg(test)]
use rusty_leveldb::{DB, Options};
use serde::Deserialize;
#[cfg(test)]
use std::fs;
use std::{path::Path, sync::mpsc, thread};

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
    let content = storage::chromium::text(raw)?;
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
fn import(old: &Path, native: &Path) -> Result<()> {
    let state = storage::chromium::read_item(old, KEY, decode)?;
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
