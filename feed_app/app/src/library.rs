//! Library: adding and removing sources from inside the app (⚙ → Библиотека;
//! files come from the system file picker).
//!
//! Adding a file converts it with rb-convert into the folder of converted
//! texts, then the library is cut again: cards_proto and feed_data keep a
//! per-source cache (size.rs), so only the new source is cut and scored.
//! Nothing comes in twice: a file whose bytes were added before is skipped,
//! and so is a text that, whitespace aside, is already in the library
//! (cards_proto also skips an identical text). Removing a source deletes its converted folder
//! (on the computer it is moved to `removed_sources/` next to it).
//!
//! `data/library.json` remembers what was added and removed here, so an APK
//! update (which brings its own library) keeps the reader's changes.

use crate::data::Library;
use crate::{ocr_queue, size};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::channel;
use std::sync::{Arc, Mutex, OnceLock};

/// Serializes mutations to `converted/`, `data/library.json`, and `cards_proto/out/`
/// between foreground library actions and background OCR finalization.
pub(crate) fn lib_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Files rb-convert takes (anything else in the picker is hidden).
pub const EXTS: &[&str] = &[
    "pdf", "djvu", "djv", "epub", "fb2", "zip", "docx", "html", "htm", "xhtml", "txt", "md", "c", "h", "cc", "cpp", "hpp", "rs", "py", "js", "ts",
    "go", "java", "kt", "sh", "lua", "zig", "cs",
];

#[derive(Serialize, Deserialize, Default)]
pub struct Index {
    /// blake3 of an added file's bytes → source name
    #[serde(default)]
    pub inputs: HashMap<String, String>,
    /// sources added here
    #[serde(default)]
    pub added: Vec<String>,
    /// sources removed here (also those that came with the APK)
    #[serde(default)]
    pub removed: Vec<String>,
}

impl Index {
    pub fn load(base: &Path) -> Index {
        let mut idx: Index = fs::read(base.join("data/library.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        idx.tidy();
        idx
    }

    /// Each name once, and never both added and removed (added wins: its folder is there).
    fn tidy(&mut self) {
        let mut seen = std::collections::HashSet::new();
        self.added.retain(|n| seen.insert(n.clone()));
        let added: std::collections::HashSet<String> = self.added.iter().cloned().collect();
        let mut seen = std::collections::HashSet::new();
        self.removed.retain(|n| !added.contains(n) && seen.insert(n.clone()));
    }
    fn save(&self, base: &Path) {
        crate::store::save_json_pretty(&base.join("data/library.json"), self);
    }
}

pub enum Op {
    Add(Vec<PathBuf>),
    Remove(Vec<String>),
    /// `converted/` was changed elsewhere (a finished OCR): only cut again; the string is the report
    Refresh(String),
}

struct ApplyOutcome {
    changed: bool,
    report: String,
}

/// Runs `op` and cuts the library again in a background thread; the result
/// comes back like a size change (size::Job), `lib` carries progress and the report.
pub fn start(base: &Path, size: u32, op: Op) -> size::Job {
    let quiet = matches!(op, Op::Refresh(_));
    let (tx, rx) = channel();
    let note = Arc::new(Mutex::new(String::from(crate::tr("готовлю…", "preparing…"))));
    let (base, n) = (base.to_path_buf(), note.clone());
    std::thread::spawn(move || {
        let _guard = lib_lock().lock().unwrap();
        let _flock = ocr_queue::file_lock(&base.join("data/library.lock"));
        #[cfg(target_os = "android")]
        let picked = if let Op::Add(f) = &op { f.clone() } else { Vec::new() };
        let res = apply(&base, op, &n);
        // the copies the phone's picker made for this change are converted or staged
        // into ocr_inbox now (only these: another pick may wait in line)
        #[cfg(target_os = "android")]
        crate::android::drop_picked(&picked);
        let res = res.and_then(|outcome| {
            if !outcome.changed {
                *n.lock().unwrap() = outcome.report;
                return Ok(None);
            }
            *n.lock().unwrap() = crate::tr("нарезаю новое…", "cutting the new ones…").into();
            let r = size::rebuild(&base, size)?;
            *n.lock().unwrap() = outcome.report;
            Ok(Some(r))
        });
        let _ = tx.send(res);
    });
    size::Job { size, rx, lib: Some(note), quiet }
}

pub enum OcrRegistered {
    Added,
    Duplicate,
}

fn move_dir(src: &Path, dst: &Path) -> Result<(), String> {
    if fs::rename(src, dst).is_ok() {
        return Ok(());
    }
    copy_dir_all(src, dst)?;
    let _ = fs::remove_dir_all(src);
    Ok(())
}

fn copy_dir_all(src: &Path, dst: &Path) -> Result<(), String> {
    fs::create_dir_all(dst).map_err(|e| e.to_string())?;
    for entry in fs::read_dir(src).map_err(|e| e.to_string())?.flatten() {
        let from = entry.path();
        let to = dst.join(entry.file_name());
        if from.is_dir() {
            copy_dir_all(&from, &to)?;
        } else {
            fs::copy(&from, &to).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

/// Registers a completed OCR working folder into `converted/` and updates
/// `library.json`. It does not cut: the app cuts again through its one re-cut
/// slot (`Op::Refresh`), at the size in use at that moment.
pub fn register_ocr_output(
    base: &Path,
    input_hash: &str,
    title: &str,
    work_dir: &Path,
) -> Result<OcrRegistered, String> {
    let _guard = lib_lock().lock().unwrap();
    let _flock = ocr_queue::file_lock(&base.join("data/library.lock"));
    let conv = size::converted_dir(base)?;
    let mut idx = Index::load(base);

    let text_path = work_dir.join("text.md");
    let body = fs::read(&text_path).map_err(|e| trf!("нет text.md после OCR: {e}", "no text.md after OCR: {e}"))?;
    if String::from_utf8_lossy(&body).trim().is_empty() {
        let _ = fs::remove_dir_all(work_dir);
        return Err(crate::tr("OCR не нашёл текста на страницах", "OCR found no text on the pages").into());
    }

    if let Some(existing) = idx.inputs.get(input_hash)
        && conv.join(existing).join("text.md").is_file()
    {
        let _ = fs::remove_dir_all(work_dir);
        return Ok(OcrRegistered::Duplicate);
    }

    let texts = text_hashes(&conv);
    let th = text_hash(&body);
    if let Some(existing) = texts.get(&th) {
        let _ = fs::remove_dir_all(work_dir);
        idx.inputs.insert(input_hash.to_owned(), existing.clone());
        idx.save(base);
        return Ok(OcrRegistered::Duplicate);
    }

    let name = new_name(&conv, Path::new(title));
    let dst = conv.join(&name);
    move_dir(work_dir, &dst)?;

    idx.inputs.insert(input_hash.to_owned(), name.clone());
    idx.removed.retain(|r| r != &name);
    idx.added.push(name.clone());
    idx.save(base);
    Ok(OcrRegistered::Added)
}

fn set(note: &Mutex<String>, s: String) {
    *note.lock().unwrap() = s;
}

/// rb-convert: next to cards_proto on the computer; on the phone a link to the APK's lib folder.
fn converter(base: &Path) -> PathBuf {
    base.join("../convert_bench/rust/target/release/rb-convert")
}

pub fn hash_file(p: &Path) -> Result<String, String> {
    let mut h = blake3::Hasher::new();
    let mut f = fs::File::open(p).map_err(|e| format!("{}: {e}", p.display()))?;
    std::io::copy(&mut f, &mut h).map_err(|e| e.to_string())?;
    Ok(h.finalize().to_hex().to_string())
}

/// A folder name for a new source: the file name without extension, made unique.
fn new_name(conv: &Path, file: &Path) -> String {
    let stem = file.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut base: String = stem
        .chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' })
        .collect::<String>()
        .trim_matches(['.', '_'])
        .chars()
        .take(60)
        .collect();
    if base.is_empty() {
        base = "source".into();
    }
    let mut name = base.clone();
    let mut k = 2;
    while conv.join(&name).exists() {
        name = format!("{base}-{k}");
        k += 1;
    }
    name
}

/// Hash of a text with whitespace evened out: the same text converted twice
/// (another copy of the file, a trailing newline) counts as one.
fn text_hash(text: &[u8]) -> String {
    rb_cards::text_hash(text)
}

/// text_hash of each source already in the library → its name (reads `source_feed.json`
/// without touching `text.md` when available).
fn text_hashes(conv: &Path) -> HashMap<String, String> {
    rb_cards::text_hashes(conv)
}

fn drop_dir(p: &Path) {
    #[cfg(target_os = "android")]
    let _ = fs::remove_dir_all(p);
    #[cfg(not(target_os = "android"))]
    {
        // on the computer nothing is deleted: the folder goes to removed_sources/
        let Some(parent) = p.parent() else { return };
        let to = parent.with_file_name("removed_sources");
        let _ = fs::create_dir_all(&to);
        let mut dst = to.join(p.file_name().unwrap_or_default());
        let mut k = 2;
        while dst.exists() {
            dst = to.join(format!("{}-{k}", p.file_name().unwrap_or_default().to_string_lossy()));
            k += 1;
        }
        if fs::rename(p, &dst).is_err() {
            let _ = fs::remove_dir_all(p);
        }
    }
}

/// Does the operation itself; returns whether `converted/` changed and the report for the reader.
fn apply(base: &Path, op: Op, note: &Mutex<String>) -> Result<ApplyOutcome, String> {
    let conv = size::converted_dir(base)?;
    let mut idx = Index::load(base);
    match op {
        Op::Refresh(report) => Ok(ApplyOutcome { changed: true, report }),
        Op::Remove(names) => {
            for n in &names {
                let dir = conv.join(n);
                if dir.starts_with(&conv) && dir != conv && dir.is_dir() {
                    drop_dir(&dir);
                }
                idx.inputs.retain(|_, v| v != n);
                if let Some(i) = idx.added.iter().position(|a| a == n) {
                    idx.added.remove(i);
                } else if !idx.removed.contains(n) {
                    idx.removed.push(n.clone());
                }
            }
            idx.save(base);
            let report = match names.len() {
                1 => crate::tr("Источник убран из ленты", "The source left the feed").into(),
                k => trf!("Убрано источников: {k}", "Sources removed: {k}"),
            };
            Ok(ApplyOutcome { changed: !names.is_empty(), report })
        }
        Op::Add(files) => {
            let bin = converter(base);
            let mut texts = text_hashes(&conv);
            let (mut added, mut same, mut queued_ocr, mut failed): (Vec<String>, Vec<String>, Vec<String>, Vec<String>) = Default::default();
            let total = files.len();
            for (k, f) in files.iter().enumerate() {
                let fname = f.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                set(note, trf!("добавляю {} из {total}: {fname}", "adding {} of {total}: {fname}", k + 1));
                let h = hash_file(f)?;
                if let Some(n) = idx.inputs.get(&h)
                    && conv.join(n).join("text.md").is_file()
                {
                    same.push(fname);
                    continue;
                }
                let name = new_name(&conv, f);
                let out = conv.join(&name);
                let mut cmd = Command::new(&bin);
                cmd.args(["--engine", "auto"]).arg(f).arg(&out);
                cmd.env("RB_SCANS_DIR", base.join("data/scans"));
                // the phone: pdfium sits next to the converter in the APK's lib folder
                if !base.join("../convert_bench/third_party/pdfium/lib").is_dir()
                    && let Ok(real) = fs::canonicalize(&bin)
                    && let Some(dir) = real.parent()
                {
                    cmd.env("PDFIUM_DIR", dir);
                }
                let res = size::run(&mut cmd, crate::tr("конвертер", "converter"));
                let text = out.join("text.md");
                let body = fs::read(&text).unwrap_or_default();
                let is_scan = fs::read_to_string(out.join("meta.json")).is_ok_and(|m| m.contains("\"scan"));
                // Scanned PDF/DjVu: hand off silently to the background OCR queue (no blocking, no popup).
                if is_scan && String::from_utf8_lossy(&body).trim().is_empty() && ocr_queue::ocr_bin(base).is_some() {
                    let _ = fs::remove_dir_all(&out);
                    match ocr_queue::stage_scan(base, f, &h) {
                        Ok(()) => queued_ocr.push(fname),
                        Err(_) => failed.push(trf!("{fname} (скан)", "{fname} (scan)")),
                    }
                    continue;
                }
                if (res.is_err() && String::from_utf8_lossy(&body).trim().is_empty())
                    || String::from_utf8_lossy(&body).trim().is_empty()
                {
                    let _ = fs::remove_dir_all(&out); // our own fresh folder
                    failed.push(if is_scan { trf!("{fname} (скан без текста)", "{fname} (a scan without text)") } else { fname });
                    continue;
                }
                let th = text_hash(&body);
                if texts.contains_key(&th) {
                    let _ = fs::remove_dir_all(&out);
                    idx.inputs.insert(h, texts[&th].clone());
                    same.push(fname);
                    continue;
                }
                texts.insert(th, name.clone());
                idx.inputs.insert(h, name.clone());
                idx.removed.retain(|r| r != &name);
                idx.added.push(name.clone());
                added.push(fname);
            }
            idx.save(base);
            let mut parts = Vec::new();
            if !added.is_empty() {
                parts.push(trf!("Добавлено: {}", "Added: {}", added.join(", ")));
            }
            if !same.is_empty() {
                parts.push(trf!("уже в ленте: {}", "already in the feed: {}", same.join(", ")));
            }
            if !failed.is_empty() {
                parts.push(trf!("не удалось: {}", "failed: {}", failed.join(", ")));
            }
            // always say what went to OCR: with several books at once it is not obvious
            if !queued_ocr.is_empty() {
                parts.push(trf!("в очередь OCR ({}): {}", "queued for OCR ({}): {}", queued_ocr.len(), queued_ocr.join(", ")));
            }
            Ok(ApplyOutcome { changed: !added.is_empty(), report: parts.join("; ") })
        }
    }
}

/// After an APK update: the APK brought its own library; put back what the
/// reader removed and cut again so the sources added on the phone return.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn after_update(base: &Path) -> Result<(), String> {
    let idx = Index::load(base);
    if idx.added.is_empty() && idx.removed.is_empty() {
        return Ok(());
    }
    let conv = size::converted_dir(base)?;
    for n in &idx.removed {
        let d = conv.join(n);
        if d != conv && d.is_dir() {
            let _ = fs::remove_dir_all(d);
        }
    }
    size::rebuild(base, size::saved_size(base)).map(|_| ())
}

/// The computer without the system dialog service: zenity or kdialog, if there.
#[cfg(not(target_os = "android"))]
pub fn pick_fallback() -> Vec<PathBuf> {
    let globs: String = EXTS.iter().map(|e| format!("*.{e} ")).collect();
    let tries: [(&str, Vec<String>); 2] = [
        ("zenity", vec!["--file-selection".into(), "--multiple".into(), "--separator=\n".into(), crate::tr("--title=Добавить в ленту", "--title=Add to the feed").into(), trf!("--file-filter=Тексты | {globs}", "--file-filter=Texts | {globs}")]),
        ("kdialog", vec!["--getopenfilename".into(), ".".into(), trf!("Тексты ({})", "Texts ({})", globs.trim()), "--multiple".into(), "--separate-output".into()]),
    ];
    for (bin, args) in tries {
        if let Ok(out) = Command::new(bin).args(&args).output() {
            return String::from_utf8_lossy(&out.stdout).lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect();
        }
    }
    Vec::new()
}

/// One row of the sources list.
pub struct Row {
    pub name: String,
    pub title: String,
    pub cards: usize,
}

pub fn rows(lib: &Library) -> Vec<Row> {
    let f = &lib.feed;
    let mut n = vec![0usize; f.sources.len()];
    for c in &f.cards {
        n[c.s] += 1;
    }
    let mut v: Vec<Row> =
        f.sources.iter().zip(n).map(|(s, cards)| Row { name: s.name.clone(), title: s.title.clone(), cards }).collect();
    v.sort_by_key(|r| r.title.to_lowercase());
    v
}
