//! Data kept once for the whole app.
//!
//! * Source texts: one copy of each, shared by the feed (data.rs) and the word
//!   lookup (define.rs).
//! * Read-only data files (dictionaries, compression models) are mapped, not
//!   copied: the system reads their pages on use and can drop them again. On
//!   Android the files shipped in the APK are read straight from it (they are
//!   stored there uncompressed), so they are not unpacked onto the phone at all.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

static TEXTS: OnceLock<Mutex<HashMap<String, Arc<str>>>> = OnceLock::new();

/// The text of a source file, read on first use and then shared.
pub fn text(path: &str) -> Arc<str> {
    let m = TEXTS.get_or_init(Default::default);
    if let Some(t) = m.lock().unwrap().get(path) {
        return t.clone();
    }
    let t: Arc<str> = std::fs::read_to_string(path).unwrap_or_default().into();
    m.lock().unwrap().entry(path.to_owned()).or_insert(t).clone()
}

/// Forgets the texts of sources that are no longer in the library.
pub fn keep_texts<'a>(paths: impl IntoIterator<Item = &'a str>) {
    let keep: std::collections::HashSet<&str> = paths.into_iter().collect();
    if let Some(m) = TEXTS.get() {
        m.lock().unwrap().retain(|p, _| keep.contains(p.as_str()));
    }
}

/// A read-only data file, mapped for the rest of the run. `asset`: its name in
/// the APK (Android looks there first).
pub fn mapped(path: &Path, asset: &str) -> Option<&'static [u8]> {
    #[cfg(target_os = "android")]
    if let Some(b) = crate::android::asset_bytes(asset) {
        return Some(b);
    }
    let _ = asset;
    let f = std::fs::File::open(path).ok()?;
    // SAFETY: data files are written once by the build tools and never changed in place
    let m = unsafe { memmap2::Mmap::map(&f) }.ok()?;
    Some(&**Box::leak(Box::new(m)))
}

/// Atomically writes `bytes` to `path` via a sibling `.tmp` file and `rename`.
pub fn write_atomic(path: &Path, bytes: &[u8]) {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// Serializes `value` as compact JSON and writes it atomically to `path`.
pub fn save_json<T: serde::Serialize>(path: &Path, value: &T) {
    if let Ok(bytes) = serde_json::to_vec(value) {
        write_atomic(path, &bytes);
    }
}

/// Serializes `value` as pretty JSON and writes it atomically to `path`.
pub fn save_json_pretty<T: serde::Serialize>(path: &Path, value: &T) {
    if let Ok(bytes) = serde_json::to_vec_pretty(value) {
        write_atomic(path, &bytes);
    }
}
