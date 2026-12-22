//! Remembers which shared files (Java runtime, assets, libraries) were already
//! verified against their SHA1, keyed by size and modification time.
//!
//! Without it every launch re-hashes thousands of files, hundreds of MB in all.
//! A file is hashed again only when its size or mtime changed, or when it has not
//! been verified yet. Deleting `verified_files.json` forces a full check.

use std::{
    path::{Path, PathBuf},
    sync::OnceLock,
    time::UNIX_EPOCH,
};

use parking_lot::Mutex;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
struct Entry {
    size: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
    sha1: [u8; 20],
}

struct Cache {
    file: PathBuf,
    entries: FxHashMap<PathBuf, Entry>,
    dirty: bool,
}

static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

pub fn init(file: PathBuf) {
    let entries = std::fs::read(&file)
        .ok()
        .and_then(|data| serde_json::from_slice::<FxHashMap<PathBuf, Entry>>(&data).ok())
        .unwrap_or_default();
    _ = CACHE.set(Mutex::new(Cache { file, entries, dirty: false }));
}

fn stamp(path: &Path) -> Option<(u64, u64, u32)> {
    let meta = std::fs::metadata(path).ok()?;
    if !meta.is_file() {
        return None;
    }
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((meta.len(), mtime.as_secs(), mtime.subsec_nanos()))
}

/// Drop-in replacement for `crate::fs::check_sha1_hash` for files that rarely change.
pub(crate) fn check_sha1_hash(path: &Path, expected_hash: [u8; 20]) -> std::io::Result<bool> {
    let Some((size, mtime_secs, mtime_nanos)) = stamp(path) else {
        return Ok(false);
    };
    let wanted = Entry { size, mtime_secs, mtime_nanos, sha1: expected_hash };

    if let Some(cache) = CACHE.get()
        && cache.lock().entries.get(path) == Some(&wanted)
    {
        return Ok(true);
    }

    let valid = crate::fs::check_sha1_hash(path, expected_hash)?;
    if valid && let Some(cache) = CACHE.get() {
        let mut cache = cache.lock();
        cache.entries.insert(path.to_path_buf(), wanted);
        cache.dirty = true;
    }
    Ok(valid)
}

/// Writes the cache if anything changed. Cheap to call often.
pub fn save() {
    let Some(cache) = CACHE.get() else {
        return;
    };
    let (file, data) = {
        let mut cache = cache.lock();
        if !cache.dirty {
            return;
        }
        cache.dirty = false;
        let Ok(data) = serde_json::to_vec(&cache.entries) else {
            return;
        };
        (cache.file.clone(), data)
    };
    if let Err(err) = crate::fs::write_safe(&file, &data) {
        log::warn!("Unable to save verified file cache: {err}");
    }
}

fn stamp_from(meta: &std::fs::Metadata) -> Option<(u64, u64, u32)> {
    let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    Some((meta.len(), mtime.as_secs(), mtime.subsec_nanos()))
}

/// The SHA1 remembered for this path, if the file is unchanged since it was hashed.
pub(crate) fn known_sha1(path: &Path, meta: &std::fs::Metadata) -> Option<[u8; 20]> {
    let (size, mtime_secs, mtime_nanos) = stamp_from(meta)?;
    let cache = CACHE.get()?.lock();
    let entry = cache.entries.get(path)?;
    (entry.size == size && entry.mtime_secs == mtime_secs && entry.mtime_nanos == mtime_nanos).then_some(entry.sha1)
}

/// The SHA1 of a file, only read from disk if it changed since it was last hashed.
pub(crate) fn sha1(path: &Path) -> std::io::Result<[u8; 20]> {
    let meta = std::fs::metadata(path)?;
    if let Some(sha1) = known_sha1(path, &meta) {
        return Ok(sha1);
    }
    let sha1 = crate::fs::get_sha1_hash(path)?;
    remember_sha1(path, &meta, sha1);
    Ok(sha1)
}

pub(crate) fn remember_sha1(path: &Path, meta: &std::fs::Metadata, sha1: [u8; 20]) {
    let Some((size, mtime_secs, mtime_nanos)) = stamp_from(meta) else {
        return;
    };
    let Some(cache) = CACHE.get() else {
        return;
    };
    let mut cache = cache.lock();
    cache.entries.insert(path.to_path_buf(), Entry { size, mtime_secs, mtime_nanos, sha1 });
    cache.dirty = true;
}
