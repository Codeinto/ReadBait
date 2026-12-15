//! Card size and per-source cutting: cuts only sources whose `source_feed.json`
//! is missing or out of date for the target size, in-process via `rb_cards` on a
//! background thread serialized by `lib_lock()` + `data/library.lock`.

use crate::data::Library;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};

pub const DEFAULT: u32 = rb_cards::DEFAULT_SIZE;
pub const MIN: u32 = rb_cards::MIN_SIZE;
pub const MAX: u32 = rb_cards::MAX_SIZE;

/// Hard bounds `(lo, hi)` of a card for target size `t`.
pub fn bounds(t: u32) -> (u32, u32) {
    rb_cards::bounds(t)
}

/// Records the active card size in `data/size.txt`.
pub fn record_size(base: &Path, size: u32) {
    crate::store::write_atomic(&base.join("data/size.txt"), size.to_string().as_bytes());
}

/// Target size of the active cut (`data/size.txt`, falling back to legacy `bounds.txt` or `DEFAULT`).
pub fn current_size(base: &Path) -> u32 {
    let read = |p: PathBuf| {
        std::fs::read_to_string(p)
            .ok()
            .and_then(|s| s.split_whitespace().next()?.parse::<u32>().ok())
            .map(|v| v.clamp(MIN, MAX))
    };
    read(base.join("data/size.txt"))
        .or_else(|| read(base.join("../cards_proto/out/bounds.txt")))
        .unwrap_or(DEFAULT)
}

/// Saved target size from `data/settings.json` (DEFAULT if unset).
pub fn saved_size(base: &Path) -> u32 {
    std::fs::read(base.join("data/settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("size")?.as_u64())
        .map_or(DEFAULT, |v| (v as u32).clamp(MIN, MAX))
}

pub struct Job {
    pub size: u32,
    pub rx: Receiver<Result<Option<(Library, PathBuf)>, String>>,
    /// a library change (library.rs), not a size change: its progress and report
    pub lib: Option<Arc<Mutex<String>>>,
    /// a re-cut nobody asked for (a finished OCR): no progress text, and the new
    /// cards come in only while the reader is not touching the feed
    pub quiet: bool,
}

pub fn start(base: &Path, size: u32) -> Job {
    let (tx, rx) = channel();
    let base = base.to_path_buf();
    std::thread::spawn(move || {
        let _guard = crate::library::lib_lock().lock().unwrap();
        let _flock = crate::ocr_queue::file_lock(&base.join("data/library.lock"));
        let _ = tx.send(rebuild(&base, size).map(Some));
    });
    Job { size, rx, lib: None, quiet: false }
}

/// Runs an external tool (`rb-convert`); the last non-empty line of its stderr is the error.
pub fn run(cmd: &mut Command, what: &str) -> Result<(), String> {
    let out = cmd.output().map_err(|e| trf!("{what}: {e} (соберите: ./run.sh)", "{what}: {e} (build it: ./run.sh)"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(format!("{what}: {}", err.lines().rfind(|l| !l.trim().is_empty()).unwrap_or(crate::tr("ошибка", "error"))))
    }
}

/// Folder of converted sources (each subfolder holds `text.md` and `source_feed.json`).
/// - Android: `<base>/../texts` (created if missing).
/// - Desktop: `RB_TEXTS` env var → `settings.json["converted_dir"]` → `<base>/../convert_bench/out/rust/auto`
///   → legacy `cards.json` head fallback.
pub fn converted_dir(base: &Path) -> Result<PathBuf, String> {
    #[cfg(target_os = "android")]
    {
        let d = base.join("../texts");
        std::fs::create_dir_all(&d).map_err(|e| e.to_string())?;
        return Ok(d);
    }
    #[cfg(not(target_os = "android"))]
    {
        if let Ok(v) = std::env::var("RB_TEXTS")
            && !v.trim().is_empty()
        {
            return Ok(PathBuf::from(v));
        }
        if let Some(d) = std::fs::read(base.join("data/settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
            .and_then(|v| v.get("converted_dir")?.as_str().map(PathBuf::from))
            && d.is_dir()
        {
            return Ok(d);
        }
        let default = base.join("../convert_bench/out/rust/auto");
        if default.is_dir() {
            return Ok(default);
        }
        if let Ok(d) = converted_dir_from_legacy_cards(base)
            && d.is_dir()
        {
            return Ok(d);
        }
        std::fs::create_dir_all(&default).map_err(|e| e.to_string())?;
        Ok(default)
    }
}

#[cfg(not(target_os = "android"))]
fn converted_dir_from_legacy_cards(base: &Path) -> Result<PathBuf, String> {
    use std::io::Read;
    let cards = base.join("../cards_proto/out/cards.json");
    let err = || trf!("нет {}", "no {}", cards.display());
    let mut head = Vec::with_capacity(8192);
    std::fs::File::open(&cards).map_err(|_| err())?.take(8192).read_to_end(&mut head).map_err(|_| err())?;
    const KEY: &[u8] = b"\"converted_dir\":";
    let at = head.windows(KEY.len()).position(|w| w == KEY).ok_or_else(err)?;
    let dir = serde_json::Deserializer::from_slice(&head[at + KEY.len()..])
        .into_iter::<String>()
        .next()
        .and_then(Result::ok)
        .ok_or_else(err)?;
    Ok(PathBuf::from(dir))
}

/// Ensures every source in `converted_dir` has a fresh `source_feed.json` for `size`
/// (re-cutting only missing or stale sources) and loads the `Library`.
pub fn rebuild(base: &Path, size: u32) -> Result<(Library, PathBuf), String> {
    let conv = converted_dir(base)?;
    let lib = Library::load_dir(&conv, size)?;
    record_size(base, size);
    prune_legacy(base);
    Ok((lib, conv))
}

/// Removes legacy monolithic cut caches (`data/cut/`, `data/cache/cut/`, `data/cache/feed/`).
fn prune_legacy(base: &Path) {
    let _ = std::fs::remove_dir_all(base.join("data/cut"));
    let _ = std::fs::remove_dir_all(base.join("data/cache/cut"));
    let _ = std::fs::remove_dir_all(base.join("data/cache/feed"));
}

#[cfg(test)]
mod tests {
    #[test]
    fn converted_dir_from_the_head() {
        let d = std::env::temp_dir().join(format!("rb_conv_dir_{}", std::process::id()));
        let out = d.join("cards_proto/out");
        std::fs::create_dir_all(&out).unwrap();
        std::fs::create_dir_all(d.join("feed_app")).unwrap();
        std::fs::write(out.join("cards.json"), r#"{"converted_dir":"/x/книги/\"q\"/auto","chunk_chars":[1,2],"cards":[]}"#).unwrap();
        assert_eq!(super::converted_dir_from_legacy_cards(&d.join("feed_app")).unwrap(), std::path::PathBuf::from("/x/книги/\"q\"/auto"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
