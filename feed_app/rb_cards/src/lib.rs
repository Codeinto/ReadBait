//! Per-source cutting, junk labelling, and card scoring for Readbait.
//!
//! Each source folder (`<converted>/<name>/` containing `text.md` and optional
//! `meta.json`) gets its own `source_feed.json` next to `text.md`. Everything
//! stored in `source_feed.json` is strictly per-source:
//! - `junk::finish` and `junk::classify` run over this source's cards alone with
//!   `Rules::default()` (`z_len = 0.0`, `pct = 0.0`), so a source file never
//!   depends on its neighbours.
//! - Paths are never stored as absolute paths: `text.md` and `images/` are
//!   resolved relative to the source folder at load time.
//! - Freshness is checked via `ALGO_VER`, `size`, `bounds`, and `text.md`
//!   `(len, mtime)` with `blake3` fallback when metadata differs.
//! - Every per-source build returns `Result` and is wrapped in `catch_unwind`,
//!   so a malformed file cannot crash the host app.

pub mod cutter;
pub mod junk;
pub mod menu;
pub mod notes;
pub mod score;

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

/// Bump whenever cutting, junk metrics, or scoring changes.
pub const ALGO_VER: u32 = 3;

/// Per-source feed file written inside each source directory.
pub const FILE_NAME: &str = "source_feed.json";

/// Card kind names (index = `SourceCard::k`).
pub const KINDS: [&str; 4] = ["prose", "dialogue", "tech", "code"];

/// Card label names (bit k of `SourceCard::t` = `LABELS[k]`).
pub const LABELS: [&str; 4] = ["junk", "toc", "image_page", "menu"];

/// Default / min / max target card size in characters.
pub const DEFAULT_SIZE: u32 = 700;
pub const MIN_SIZE: u32 = 300;
pub const MAX_SIZE: u32 = 2500;
const FLOOR: u32 = 250;

/// Hard bounds `(lo, hi)` for target size `t`.
pub fn bounds(t: u32) -> (u32, u32) {
    ((t * 4 / 7).max(FLOOR), t * 12 / 7)
}

const CODE_EXT: &[&str] = &[
    "c", "h", "cc", "cpp", "cxx", "hpp", "hh", "rs", "py", "js", "ts", "go", "java", "kt", "swift",
    "rb", "sh", "lua", "zig", "cs",
];

const REFERENCE_HEADINGS: &[&str] = &[
    "notes",
    "endnotes",
    "footnotes",
    "references",
    "bibliography",
    "works cited",
    "примечания",
    "литература",
    "список литературы",
    "сноски",
    "библиография",
];

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Layer {
    Feed,
    Reference,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SourceFeed {
    pub ver: u32,
    pub size: u32,
    pub bounds: [u32; 2],
    pub name: String,
    pub title: String,
    pub kind: String, // "markdown" | "code"
    pub text_len: u64,
    pub text_mtime: u64,
    #[serde(default)]
    pub text_mtime_ns: u32,
    pub blake3: String,
    pub text_hash: String,
    pub ch: Vec<(usize, String)>,
    pub paths: Vec<String>,
    pub cards: Vec<SourceCard>,
    /// footnotes: their texts as ranges of text.md (out of the cards; see notes.rs)
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<notes::Note>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct SourceCard {
    pub start: usize,
    pub end: usize,
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub k: u8,
    pub p: usize,
    pub i: usize,
    pub n: usize,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub e: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub q: f32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub t: u32,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub jn: f32,
    #[serde(default, skip_serializing_if = "is_zero_f32")]
    pub zr: f32,
    #[serde(default, skip_serializing_if = "is_false")]
    pub img: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub why: Option<String>,
    /// Extra numeric features by name, from any stage; order mods see each one
    /// as a column of the same name (`rb_mod::feats`). Nothing fills it yet.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub x: BTreeMap<String, f32>,
}

fn is_zero_u8(x: &u8) -> bool {
    *x == 0
}

fn is_zero_u32(x: &u32) -> bool {
    *x == 0
}

fn is_zero_f32(x: &f32) -> bool {
    *x == 0.0
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// Whitespace-normalized blake3 hash for duplicate text detection.
pub fn text_hash(bytes: &[u8]) -> String {
    let mut h = blake3::Hasher::new();
    for w in String::from_utf8_lossy(bytes).split_whitespace() {
        h.update(w.as_bytes());
        h.update(b" ");
    }
    h.finalize().to_hex().to_string()
}

/// Exact blake3 hash of raw bytes.
pub fn raw_blake3(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

fn file_meta(p: &Path) -> Result<(u64, u64, u32), String> {
    let m = fs::metadata(p).map_err(|e| format!("{}: {e}", p.display()))?;
    let (secs, nanos) = m
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos()));
    Ok((m.len(), secs, nanos))
}

/// True if `meta.json` in `source_dir` marks it as a legacy un-OCRed scan (`"routed_to": "ocr"`).
pub fn is_routed_ocr(source_dir: &Path) -> bool {
    fs::read_to_string(source_dir.join("meta.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .is_some_and(|v| v.get("routed_to").and_then(|x| x.as_str()) == Some("ocr"))
}

/// Atomically writes `bytes` to `path` via `<path>.tmp` + `rename`.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    fs::write(&tmp, bytes).map_err(|e| format!("{}: {e}", tmp.display()))?;
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

/// Default worker count: capped to avoid OOM/CPU starvation (Android <= 2, desktop <= 4).
pub fn default_threads() -> usize {
    if let Ok(v) = std::env::var("RB_THREADS")
        && let Ok(n) = v.parse::<usize>()
        && n > 0
    {
        return n;
    }
    #[cfg(target_os = "android")]
    {
        2
    }
    #[cfg(not(target_os = "android"))]
    {
        std::thread::available_parallelism().map_or(2, |n| n.get().clamp(1, 4))
    }
}

pub struct Heading {
    pub pos: usize,
    pub level: usize,
    pub text: String,
}

pub fn parse_headings(text: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut in_fence = false;
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            in_fence = !in_fence;
        } else if !in_fence && line.starts_with('#') {
            let level = line.bytes().take_while(|&b| b == b'#').count();
            let rest = &line[level..];
            if level <= 6 && (rest.starts_with(' ') || rest.starts_with('\t')) {
                let txt = rest.trim().trim_end_matches('#').trim();
                if !txt.is_empty() {
                    out.push(Heading { pos, level, text: clean_heading(txt) });
                }
            }
        }
        pos += line.len();
    }
    out
}

fn clean_heading(s: &str) -> String {
    let mut s = s.to_string();
    while let Some(a) = s.find("{{img:") {
        match s[a..].find("}}") {
            Some(b) => s.replace_range(a..a + b + 2, ""),
            None => break,
        }
    }
    let s: String = s.chars().filter(|c| !matches!(c, '*' | '_' | '`' | '[' | ']')).collect();
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let s = s.trim().to_string();
    if s.chars().count() > 90 {
        s.chars().take(88).collect::<String>() + "…"
    } else {
        s
    }
}

fn is_reference_heading(text: &str) -> bool {
    let lower = text.to_lowercase();
    let mut words: Vec<&str> = lower.split_whitespace().collect();
    while let Some(w) = words.first() {
        let numbering = w.chars().any(|c| c.is_ascii_digit()) || (w.ends_with('.') && w.chars().count() <= 5) || *w == "§";
        if numbering && words.len() > 1 {
            words.remove(0);
        } else {
            break;
        }
    }
    let norm = words.join(" ");
    let norm = norm.trim_matches(|c: char| !c.is_alphanumeric() && c != ' ');
    REFERENCE_HEADINGS.iter().any(|k| {
        norm == *k || (norm.starts_with(k) && norm[k.len()..].chars().next().is_some_and(|c| !c.is_alphabetic()))
    })
}

pub fn reference_ranges(heads: &[Heading], len: usize) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for (i, h) in heads.iter().enumerate() {
        if is_reference_heading(&h.text) {
            let end = heads[i + 1..].iter().find(|n| n.level <= h.level).map_or(len, |n| n.pos);
            out.push((h.pos, end));
        }
    }
    out
}

pub fn segments(refs: &[(usize, usize)], len: usize) -> Vec<(usize, usize, Layer)> {
    let mut r: Vec<(usize, usize)> = refs.to_vec();
    r.sort();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for x in r {
        match merged.last_mut() {
            Some(m) if x.0 <= m.1 => m.1 = m.1.max(x.1),
            _ => merged.push(x),
        }
    }
    let mut out = Vec::new();
    let mut p = 0;
    for (s, e) in merged {
        if s > p {
            out.push((p, s, Layer::Feed));
        }
        out.push((s, e, Layer::Reference));
        p = e;
    }
    if p < len {
        out.push((p, len, Layer::Feed));
    }
    out
}

/// Builds a `SourceFeed` for one source directory from `text.md` and `meta.json`.
/// Does not write to disk.
pub fn build_source(source_dir: &Path, size: u32) -> Result<SourceFeed, String> {
    let name = source_dir
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| format!("invalid source dir name: {}", source_dir.display()))?
        .to_string();
    let text_path = source_dir.join("text.md");
    let (text_len, text_mtime, text_mtime_ns) = file_meta(&text_path)?;
    let raw_bytes = fs::read(&text_path).map_err(|e| format!("{}: {e}", text_path.display()))?;
    let text = String::from_utf8(raw_bytes).map_err(|e| format!("{}: invalid UTF-8: {e}", text_path.display()))?;
    let blake3 = raw_blake3(text.as_bytes());
    let th = text_hash(text.as_bytes());

    let meta_input = fs::read_to_string(source_dir.join("meta.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .and_then(|v| v.get("input").and_then(|x| x.as_str()).map(str::to_owned))
        .unwrap_or_default();
    let ext = Path::new(&meta_input)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    let is_code = CODE_EXT.contains(&ext.as_str());
    let kind = if is_code { "code" } else { "markdown" }.to_string();
    let title = score::title_of(&meta_input, &name);

    let (lo, hi) = bounds(size);
    let heads = if is_code { Vec::new() } else { parse_headings(&text) };
    let mut refs = reference_ranges(&heads, text.len());
    let (notes, note_ranges) = if is_code { Default::default() } else { notes::find(&text) };
    refs.extend(note_ranges);

    let ct = cutter::Cutter::new(&text, is_code, hi as usize);
    let mut pieces_all: Vec<(usize, usize, Layer)> = Vec::new();
    for (s, e, layer) in segments(&refs, text.len()) {
        for pc in ct.cut_segment(s, e, (lo as usize).max(1), hi as usize, size as usize) {
            pieces_all.push((pc.start, pc.end, layer));
        }
    }

    // Per-source junk metrics & labels (strictly isolated from sibling sources: z_len=0, pct=0).
    let slices: Vec<&str> = pieces_all.iter().map(|&(s, e, _)| &text[s..e]).collect();
    let mut metrics = junk::local(&slices);
    let src_ids = vec![0usize; metrics.len()];
    junk::finish(&mut metrics, &src_ids);
    let is_code_vec = vec![is_code; metrics.len()];
    let rules = junk::Rules::default();
    let flags = junk::classify(&metrics, &is_code_vec, &rules);

    // Attach heading paths & filter to Feed layer.
    struct FeedPiece {
        start: usize,
        end: usize,
        heading_path: Vec<String>,
        t: u32,
        jn: f32,
        zr: f32,
        img: bool,
        why: Option<String>,
    }

    let mut feed_pieces: Vec<FeedPiece> = Vec::new();
    let mut hi_idx = 0usize;
    let mut stack: Vec<(usize, String)> = Vec::new();

    for (order, (&(start, end, layer), (mut reasons, is_junk))) in pieces_all.iter().zip(flags).enumerate() {
        while hi_idx < heads.len() && heads[hi_idx].pos <= start {
            let h = &heads[hi_idx];
            while stack.last().is_some_and(|(l, _)| *l >= h.level) {
                stack.pop();
            }
            stack.push((h.level, h.text.clone()));
            hi_idx += 1;
        }
        if layer != Layer::Feed {
            continue;
        }
        let slice = slices[order];
        if !is_code {
            match menu::stats(slice).kind() {
                Some(menu::Kind::Menu) => reasons.push("menu"),
                Some(menu::Kind::Toc) if !reasons.contains(&"toc") => reasons.push("toc"),
                _ => {}
            }
        }
        let toc = reasons.contains(&"toc");
        let image_page = reasons.contains(&"image_page");
        let is_menu = reasons.contains(&"menu");
        let mut t = 0u32;
        if is_junk {
            t |= 1 << 0;
        }
        if toc {
            t |= 1 << 1;
        }
        if image_page {
            t |= 1 << 2;
        }
        if is_menu {
            t |= 1 << 3;
        }
        let m = &metrics[order];
        let jn = if is_code { 0.0 } else { (junk::noise(m) * 1e3).round() as f32 / 1e3 };
        let zr = (m.ratio * 1e4).round() as f32 / 1e4;
        let why = (t != 0 && !reasons.is_empty()).then(|| reasons.join(", "));
        let img = slice.contains("{{img:");
        feed_pieces.push(FeedPiece {
            start,
            end,
            heading_path: stack.iter().map(|(_, t)| t.clone()).collect(),
            t,
            jn,
            zr,
            img,
            why,
        });
    }

    let ch = if feed_pieces.is_empty() {
        score::chapters(&title, &[])
    } else {
        let hp_refs: Vec<&Vec<String>> = feed_pieces.iter().map(|c| &c.heading_path).collect();
        score::chapters(&title, &hp_refs)
    };

    // Section positions: runs of equal heading_path.
    let mut sec = vec![(0usize, 0usize); feed_pieces.len()];
    let mut a = 0;
    while a < feed_pieces.len() {
        let mut b = a + 1;
        while b < feed_pieces.len() && feed_pieces[b].heading_path == feed_pieces[a].heading_path {
            b += 1;
        }
        for (k, x) in sec[a..b].iter_mut().enumerate() {
            *x = (k + 1, b - a);
        }
        a = b;
    }

    let mut paths: Vec<String> = vec![String::new()];
    let mut path_ix: HashMap<String, usize> = HashMap::new();
    path_ix.insert(String::new(), 0);

    let mut cards = Vec::with_capacity(feed_pieces.len());
    for (pos, c) in feed_pieces.iter().enumerate() {
        let mut hp: Vec<&str> = Vec::new();
        for hd in &c.heading_path {
            if hp.last() != Some(&hd.as_str()) && !title.starts_with(hd.as_str()) {
                hp.push(hd);
            }
        }
        let hp = hp[hp.len().saturating_sub(2)..].join(" › ");
        let p = *path_ix.entry(hp.clone()).or_insert_with(|| {
            paths.push(hp);
            paths.len() - 1
        });
        cards.push(SourceCard {
            start: c.start,
            end: c.end,
            k: 0,
            p,
            i: sec[pos].0,
            n: sec[pos].1,
            e: 0.0,
            q: 0.0,
            h: None,
            t: c.t,
            jn: c.jn,
            zr: c.zr,
            img: c.img,
            why: c.why.clone(),
            x: BTreeMap::new(),
        });
    }

    Ok(SourceFeed {
        ver: ALGO_VER,
        size,
        bounds: [lo, hi],
        name,
        title,
        kind,
        text_len,
        text_mtime,
        text_mtime_ns,
        blake3,
        text_hash: th,
        ch,
        paths,
        cards,
        notes,
    })
}

/// Panic-safe wrapper around `build_source`.
pub fn build_source_safe(source_dir: &Path, size: u32) -> Result<SourceFeed, String> {
    match catch_unwind(AssertUnwindSafe(|| build_source(source_dir, size))) {
        Ok(res) => res,
        Err(p) => {
            let msg = p
                .downcast_ref::<&str>()
                .copied()
                .or_else(|| p.downcast_ref::<String>().map(String::as_str))
                .unwrap_or("unknown panic");
            Err(format!("panic while cutting {}: {msg}", source_dir.display()))
        }
    }
}

/// Loads `source_feed.json` from `source_dir` without checking freshness.
pub fn load_source(source_dir: &Path) -> Result<SourceFeed, String> {
    let p = source_dir.join(FILE_NAME);
    let bytes = fs::read(&p).map_err(|e| format!("{}: {e}", p.display()))?;
    serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", p.display()))
}

/// Ensures `source_dir/source_feed.json` exists and is fresh for `size`.
/// Fast path: checks `ver`, `size`, `bounds`, and `text.md` `(len, mtime)` without reading `text.md`.
/// If `(len, mtime)` changed, verifies `blake3` before rebuilding.
pub fn ensure_source(source_dir: &Path, size: u32) -> Result<SourceFeed, String> {
    let text_path = source_dir.join("text.md");
    let (text_len, text_mtime, text_mtime_ns) = file_meta(&text_path)?;
    let (lo, hi) = bounds(size);
    let feed_path = source_dir.join(FILE_NAME);

    if let Ok(mut sf) = load_source(source_dir)
        && sf.ver == ALGO_VER
        && sf.size == size
        && sf.bounds == [lo, hi]
    {
        if sf.text_len == text_len && sf.text_mtime == text_mtime && sf.text_mtime_ns == text_mtime_ns {
            return Ok(sf);
        }
        // Metadata changed: verify blake3 before re-cutting.
        if let Ok(raw) = fs::read(&text_path)
            && raw_blake3(&raw) == sf.blake3
        {
            sf.text_len = text_len;
            sf.text_mtime = text_mtime;
            sf.text_mtime_ns = text_mtime_ns;
            if let Ok(bytes) = serde_json::to_vec(&sf) {
                let _ = write_atomic(&feed_path, &bytes);
            }
            return Ok(sf);
        }
    }

    let sf = build_source_safe(source_dir, size)?;
    let bytes = serde_json::to_vec(&sf).map_err(|e| e.to_string())?;
    write_atomic(&feed_path, &bytes)?;
    Ok(sf)
}

/// Lists source subdirectories inside `conv_dir` (containing `text.md` and not
/// marked `routed_to: "ocr"`), sorted deterministically by folder name (ASCII/byte order).
pub fn list_source_dirs(conv_dir: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<(String, PathBuf)> = fs::read_dir(conv_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if p.is_dir() && p.join("text.md").is_file() && !is_routed_ocr(&p) {
                let name = e.file_name().to_string_lossy().into_owned();
                Some((name, p))
            } else {
                None
            }
        })
        .collect();
    dirs.sort_by(|a, b| a.0.cmp(&b.0));
    dirs.into_iter().map(|(_, p)| p).collect()
}

/// Ensures every source in `conv_dir` has a fresh `source_feed.json` for `size`,
/// using a bounded worker pool (`max_threads` or `default_threads()`).
/// Returns sources in deterministic alphabetical folder order, deduplicated by `text_hash`.
/// Broken sources are skipped (their error messages are returned in the second element).
pub fn ensure_dir(conv_dir: &Path, size: u32, max_threads: Option<usize>) -> (Vec<(PathBuf, SourceFeed)>, Vec<String>) {
    let dirs = list_source_dirs(conv_dir);
    if dirs.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let threads = max_threads.unwrap_or_else(default_threads).max(1).min(dirs.len());
    let queue: Mutex<VecDeque<(usize, PathBuf)>> = Mutex::new(dirs.into_iter().enumerate().collect());
    let results: Mutex<Vec<(usize, PathBuf, Result<SourceFeed, String>)>> = Mutex::new(Vec::new());

    if threads <= 1 {
        while let Some((idx, dir)) = queue.lock().unwrap().pop_front() {
            let res = ensure_source(&dir, size);
            results.lock().unwrap().push((idx, dir, res));
        }
    } else {
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(|| loop {
                    let next = queue.lock().unwrap().pop_front();
                    let Some((idx, dir)) = next else { break };
                    let res = ensure_source(&dir, size);
                    results.lock().unwrap().push((idx, dir, res));
                });
            }
        });
    }

    let mut rows = results.into_inner().unwrap();
    rows.sort_by_key(|(idx, _, _)| *idx);

    let mut out = Vec::with_capacity(rows.len());
    let mut errs = Vec::new();
    let mut seen_hashes: HashSet<String> = HashSet::new();
    let empty_hash = text_hash(b"");
    for (_, dir, res) in rows {
        match res {
            Ok(sf) => {
                // Skip genuinely empty / whitespace-only text.md, but keep non-empty
                // sources with 0 feed cards (e.g. reference-only) visible in the library list.
                if sf.text_len == 0 || sf.text_hash == empty_hash {
                    continue;
                }
                if !sf.text_hash.is_empty() && !seen_hashes.insert(sf.text_hash.clone()) {
                    continue; // duplicate text
                }
                out.push((dir, sf));
            }
            Err(e) => errs.push(e),
        }
    }
    (out, errs)
}

/// Fast-path check: reads existing `text_hash`es from `source_feed.json` files in `conv_dir`
/// without reading `text.md` (falls back to reading `text.md` only if `source_feed.json` is missing).
pub fn text_hashes(conv_dir: &Path) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for dir in list_source_dirs(conv_dir) {
        let Some(name) = dir.file_name().map(|s| s.to_string_lossy().into_owned()) else { continue };
        if let Ok(sf) = load_source(&dir)
            && !sf.text_hash.is_empty()
        {
            map.insert(sf.text_hash, name);
            continue;
        }
        if let Ok(raw) = fs::read(dir.join("text.md")) {
            map.insert(text_hash(&raw), name);
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rb_cards_{tag}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn per_source_build_freshness_dedup_and_error_isolation() {
        let root = temp_dir("lifecycle");
        let a = root.join("b_book");
        let b = root.join("a_book");
        let dup = root.join("c_dup");
        let bad = root.join("d_bad_utf8");
        let ocr = root.join("e_routed_ocr");
        for d in [&a, &b, &dup, &bad, &ocr] {
            fs::create_dir_all(d).unwrap();
        }
        let body_a = "# Chapter One\n\nThis is a real paragraph with enough words to form a card. {{img:001}}\n\nAnother paragraph follows here with more prose so that it crosses the minimum length easily.";
        let body_b = "# Intro\n\nSecond distinct book text with completely different wording and structure.\n\nMore sentences to make sure it produces a clean feed card.";
        fs::write(a.join("text.md"), body_a).unwrap();
        fs::write(b.join("text.md"), body_b).unwrap();
        fs::write(dup.join("text.md"), format!("  {body_a}  \n")).unwrap();
        fs::write(bad.join("text.md"), &[0xff, 0xfe, 0x00, 0x80]).unwrap();
        fs::write(ocr.join("text.md"), "scanned stub text").unwrap();
        fs::write(ocr.join("meta.json"), r#"{"routed_to":"ocr"}"#).unwrap();

        let (items, errs) = ensure_dir(&root, 700, Some(2));
        // d_bad_utf8 skipped with error; c_dup deduplicated against b_book; sorted a_book then b_book
        assert_eq!(errs.len(), 1, "expected 1 error for invalid utf8, got: {errs:?}");
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].1.name, "a_book");
        assert_eq!(items[1].1.name, "b_book");
        assert!(items[1].1.cards.iter().any(|c| c.img), "img flag should be precomputed");
        assert!(a.join(FILE_NAME).is_file());
        assert!(b.join(FILE_NAME).is_file());

        // Fast-path reload without re-cutting
        let sf_cached = ensure_source(&a, 700).unwrap();
        assert_eq!(sf_cached.size, 700);
        assert_eq!(sf_cached.blake3, items[1].1.blake3);

        // Changing size re-cuts only the requested source
        let sf_small = ensure_source(&a, 400).unwrap();
        assert_eq!(sf_small.size, 400);
        assert_eq!(load_source(&b).unwrap().size, 700);

        // text_hashes reads from source_feed.json
        let th = text_hashes(&root);
        assert!(th.contains_key(&items[0].1.text_hash));
        assert!(th.contains_key(&items[1].1.text_hash));

        let _ = fs::remove_dir_all(&root);
    }
}
