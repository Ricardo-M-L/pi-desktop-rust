//! Read one packaged Electron renderer value from a private Chromium LevelDB snapshot.
use anyhow::{Context, Result, bail, ensure};
use rusty_leveldb::{DB, Options};
use std::{fs, path::Path};

pub(crate) fn text(raw: &[u8]) -> Result<String> {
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
    Ok(content)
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

pub(crate) fn read_item<T>(
    old: &Path,
    key: &[u8],
    decode: impl Fn(&[u8]) -> Result<T>,
) -> Result<Option<T>> {
    let [item] = read_items(old, [key])?;
    item.as_deref().map(decode).transpose()
}

pub(crate) fn read_items<const N: usize>(old: &Path, keys: [&[u8]; N]) -> Result<[Option<Vec<u8>>; N]> {
    let read = || -> Result<[Option<Vec<u8>>; N]> {
        let mut builder = tempfile::Builder::new();
        builder.prefix("pi-local-storage-");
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
        let mut values = std::array::from_fn(|_| None);
        for (value, key) in values.iter_mut().zip(keys) {
            *value = db.get_at(&seq, key)?.map(|raw| raw.to_vec());
        }
        Ok(values)
    };
    match read() {
        Ok(value) => Ok(value),
        Err(_) => read(),
    }
}
