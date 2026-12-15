//! Everything the reader leaves on the texts, in one file: `data/annotations.json`
//! (in the spirit of W3C Web Annotation).
//!
//! Each thing is one record: what it is (`kind`), the source it is on (the
//! blake3 hash of the source's text, not its file name, so a renamed or
//! re-added file keeps its marks), a byte range in that text, and ~30
//! characters of text before and after the range for finding the place again
//! when the text changes (a new converter, an edited file). Cards are never
//! stored: a card shows a mark when the mark falls in its range, so marks
//! survive a change of card size and a re-cut.
//!
//! * place: where the reader is in each source (one per source) and, flagged
//!   `current`, the card the app opens on.
//! * seen: the parts of a source that were on screen, kept merged (overlapping
//!   and touching ranges become one record).
//! * bookmark, note (a bookmark with text), highlight (marker on a piece of text).
//!
//! A mark whose place cannot be found any more is kept, flagged `lost`, never
//! deleted. The file is rewritten whole (tmp + rename), at most about once a
//! second while things change and at once when the app goes to the background.

use crate::data::Library;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Place,
    Seen,
    Bookmark,
    Highlight,
    Note,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Ann {
    pub id: u64,
    pub source: String, // blake3 of the source text
    pub kind: Kind,
    pub start: usize, // bytes in the source's text.md
    pub end: usize,
    #[serde(default)]
    pub prefix: String,
    #[serde(default)]
    pub suffix: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>, // note: its text; highlight: the marked text as shown
    pub time: u64, // unix seconds of the last change
    #[serde(default, skip_serializing_if = "is_false")]
    pub current: bool, // place: the card the app opens on
    #[serde(default, skip_serializing_if = "is_false")]
    pub lost: bool, // its text is not in the library any more
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Serialize, Deserialize, Default)]
struct FileV1 {
    version: u32,
    next_id: u64,
    items: Vec<Ann>,
}

const CTX: usize = 30; // characters of context kept on each side
const SAVE_AFTER: f64 = 1.0; // seconds

pub struct Store {
    file: PathBuf,
    items: Vec<Ann>,
    next_id: u64,
    hashes: Vec<String>,              // per source of the current library
    by_hash: HashMap<String, usize>,  // hash → source index
    dirty: Option<Instant>,
    /// bumped on every change (callers cache what they derive from the marks)
    pub version: u64,
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn text_of(lib: &Library, s: usize) -> std::sync::Arc<str> {
    crate::store::text(&lib.feed.sources[s].text_file)
}

/// The char boundary at or below `i`.
fn floor(t: &str, i: usize) -> usize {
    let mut i = i.min(t.len());
    while !t.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn context(t: &str, start: usize, end: usize) -> (String, String) {
    let (start, end) = (floor(t, start), floor(t, end.max(start)));
    let pre: String = {
        let v: Vec<char> = t[..start].chars().rev().take(CTX).collect();
        v.into_iter().rev().collect()
    };
    let suf: String = t[end..].chars().take(CTX).collect();
    (pre, suf)
}

/// Source hashes, cached by file path + size + modification time
/// (`data/cache/source_hashes.json`), so a start does not read every text.
fn source_hashes(data: &Path, lib: &Library) -> Vec<String> {
    let cache_file = data.join("cache/source_hashes.json");
    let mut cache: HashMap<String, (u64, u64, String)> =
        fs::read(&cache_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut changed = false;
    let out = (0..lib.feed.sources.len())
        .map(|s| {
            let path = &lib.feed.sources[s].text_file;
            let meta = fs::metadata(path).ok();
            let len = meta.as_ref().map_or(0, |m| m.len());
            let mtime = meta.and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            if let Some((l, m, h)) = cache.get(path)
                && *l == len
                && *m == mtime
            {
                return h.clone();
            }
            let h = blake3::hash(text_of(lib, s).as_bytes()).to_hex().to_string();
            cache.insert(path.clone(), (len, mtime, h.clone()));
            changed = true;
            h
        })
        .collect();
    if changed {
        let keep: std::collections::HashSet<&str> = lib.feed.sources.iter().map(|s| s.text_file.as_str()).collect();
        cache.retain(|p, _| keep.contains(p.as_str()));
        let _ = fs::create_dir_all(data.join("cache"));
        write_atomic(&cache_file, &serde_json::to_vec(&cache).unwrap_or_default());
    }
    out
}

fn write_atomic(p: &Path, bytes: &[u8]) {
    crate::store::write_atomic(p, bytes);
}

/// Where `a` (with its context) is in `t` now: the place nearest to where it was.
fn relocate(t: &str, a: &Ann) -> Option<(usize, usize)> {
    let len = a.end.saturating_sub(a.start);
    if a.prefix.is_empty() && a.suffix.is_empty() {
        return None;
    }
    let mut best: Option<(usize, usize, usize)> = None; // distance, start, end
    let mut consider = |s: usize, e: usize| {
        let d = s.abs_diff(a.start);
        if best.is_none_or(|b| d < b.0) {
            best = Some((d, s, e));
        }
    };
    if !a.prefix.is_empty() {
        for (p, _) in t.match_indices(a.prefix.as_str()) {
            let s = p + a.prefix.len();
            // the suffix within a reasonable distance; without one, the old length
            let window = &t[s..floor(t, s + len * 2 + 200)];
            match a.suffix.is_empty() {
                true => consider(s, floor(t, s + len)),
                false => {
                    if let Some(q) = window.find(a.suffix.as_str()) {
                        consider(s, s + q);
                    }
                }
            }
        }
    } else {
        for (q, _) in t.match_indices(a.suffix.as_str()) {
            consider(q.saturating_sub(len), q);
        }
    }
    best.map(|b| (floor(t, b.1), floor(t, b.2)))
}

/// Does the context still sit around `start..end` in `t`?
fn anchored(t: &str, a: &Ann) -> bool {
    a.end <= t.len()
        && t.is_char_boundary(a.start)
        && t.is_char_boundary(a.end)
        && t[..a.start].ends_with(a.prefix.as_str())
        && t[a.end..].starts_with(a.suffix.as_str())
}

impl Store {
    pub fn open(data: &Path, lib: &Library) -> Store {
        let file = data.join("annotations.json");
        let f: FileV1 = fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let mut st = Store { file, items: f.items, next_id: f.next_id.max(1), hashes: Vec::new(), by_hash: HashMap::new(), dirty: None, version: 1 };
        st.rebind(data, lib);
        st.migrate_bookmarks(data, lib);
        st.tidy();
        st
    }

    /// After the library changed (start, a re-cut, a source added or removed):
    /// source hashes again, and marks that lost their place looked for again.
    pub fn rebind(&mut self, data: &Path, lib: &Library) {
        self.hashes = source_hashes(data, lib);
        self.by_hash = self.hashes.iter().enumerate().map(|(i, h)| (h.clone(), i)).collect();
        let mut changed = false;
        for k in 0..self.items.len() {
            let a = self.items[k].clone();
            if let Some(&s) = self.by_hash.get(&a.source) {
                let t = text_of(lib, s);
                if anchored(&t, &a) {
                    if a.lost {
                        self.items[k].lost = false;
                        changed = true;
                    }
                    continue;
                }
                if let Some((ns, ne)) = relocate(&t, &a) {
                    let it = &mut self.items[k];
                    (it.start, it.end, it.lost) = (ns, ne, false);
                    changed = true;
                    continue;
                }
            }
            // the source is not there (removed, or its text changed): look in every text,
            // for the kinds worth it (place and seen are rebuilt by reading anyway)
            if matches!(a.kind, Kind::Bookmark | Kind::Note | Kind::Highlight) && (a.prefix.chars().count() >= 12 || a.suffix.chars().count() >= 12) {
                let found = (0..self.hashes.len()).find_map(|s| relocate(&text_of(lib, s), &a).map(|r| (s, r)));
                if let Some((s, (ns, ne))) = found {
                    let it = &mut self.items[k];
                    (it.source, it.start, it.end, it.lost) = (self.hashes[s].clone(), ns, ne, false);
                    changed = true;
                    continue;
                }
            }
            if !a.lost {
                self.items[k].lost = true;
                changed = true;
            }
        }
        if changed {
            self.touch();
        }
    }

    /// data/bookmarks.json (the old format: source name, card start) moves in once;
    /// the old file goes to `_to_delete`.
    fn migrate_bookmarks(&mut self, data: &Path, lib: &Library) {
        let old = data.join("bookmarks.json");
        let Ok(b) = fs::read(&old) else { return };
        let list: Vec<(String, usize)> = serde_json::from_slice(&b).unwrap_or_default();
        for (name, off) in list {
            let Some(s) = lib.feed.sources.iter().position(|x| x.name == name) else { continue };
            let end = lib.feed.cards.iter().find(|c| c.s == s && c.start <= off && off < c.end).map_or(off + 1, |c| c.end);
            if !self.bookmark_at(s, off, end) {
                self.add(lib, s, Kind::Bookmark, off, end, None);
            }
        }
        // the computer: ReadBait/android/_to_delete; the phone: data/_to_delete
        let pc = data.join("../../android/_to_delete");
        let dir = if pc.is_dir() { pc } else { data.join("_to_delete") };
        let _ = fs::create_dir_all(&dir);
        if fs::rename(&old, dir.join("bookmarks.json")).is_err() {
            let _ = fs::rename(&old, data.join("bookmarks.json.migrated"));
        }
        self.flush();
    }

    /// One record per thing: places and seen ranges merged, repeats dropped.
    fn tidy(&mut self) {
        let n = self.items.len();
        // seen: merge per source
        let mut seen: HashMap<String, Vec<Ann>> = HashMap::new();
        let mut rest = Vec::with_capacity(n);
        for a in self.items.drain(..) {
            if a.kind == Kind::Seen && !a.lost {
                seen.entry(a.source.clone()).or_default().push(a);
            } else {
                rest.push(a);
            }
        }
        for (_, mut v) in seen {
            v.sort_by_key(|a| a.start);
            let mut out: Vec<Ann> = Vec::new();
            for a in v {
                match out.last_mut() {
                    Some(l) if a.start <= l.end + 4 => {
                        if a.end > l.end {
                            (l.end, l.suffix) = (a.end, a.suffix);
                        }
                        l.time = l.time.max(a.time);
                    }
                    _ => out.push(a),
                }
            }
            rest.extend(out);
        }
        // place: one per source (the newest), one current (the newest)
        rest.sort_by_key(|a| std::cmp::Reverse(a.time));
        let mut have = std::collections::HashSet::new();
        let mut cur = false;
        rest.retain_mut(|a| {
            if a.kind != Kind::Place {
                return true;
            }
            if !have.insert(a.source.clone()) {
                return false;
            }
            if a.current {
                a.current = !cur;
                cur = true;
            }
            true
        });
        // the same bookmark / highlight twice
        let mut keys = std::collections::HashSet::new();
        rest.retain(|a| a.kind == Kind::Place || a.kind == Kind::Seen || keys.insert((a.kind as u8, a.source.clone(), a.start, a.end)));
        rest.sort_by(|a, b| (a.kind as u8, &a.source, a.start).cmp(&(b.kind as u8, &b.source, b.start)));
        let changed = rest.len() != n;
        self.items = rest;
        if changed {
            self.touch();
        }
    }

    fn touch(&mut self) {
        self.version += 1;
        if self.dirty.is_none() {
            self.dirty = Some(Instant::now());
        }
    }

    /// Saves when changes are a second old; true while something waits to be saved.
    pub fn tick(&mut self) -> bool {
        match self.dirty {
            Some(t) if t.elapsed().as_secs_f64() >= SAVE_AFTER => {
                self.flush();
                false
            }
            Some(_) => true,
            None => false,
        }
    }

    pub fn flush(&mut self) {
        if self.dirty.take().is_none() && self.file.exists() {
            return;
        }
        let f = FileV1 { version: 1, next_id: self.next_id, items: self.items.clone() };
        write_atomic(&self.file, &serde_json::to_vec_pretty(&f).unwrap_or_default());
    }

    /// Source index of a mark (None: not in the library now).
    pub fn source_of(&self, a: &Ann) -> Option<usize> {
        if a.lost { None } else { self.by_hash.get(&a.source).copied() }
    }

    fn on(&self, s: usize) -> impl Iterator<Item = &Ann> {
        let h = self.hashes.get(s).cloned().unwrap_or_default();
        self.items.iter().filter(move |a| !a.lost && a.source == h)
    }

    fn add(&mut self, lib: &Library, s: usize, kind: Kind, start: usize, end: usize, text: Option<String>) -> u64 {
        let t = text_of(lib, s);
        let (start, end) = (floor(&t, start), floor(&t, end.max(start)));
        let (prefix, suffix) = context(&t, start, end);
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(Ann { id, source: self.hashes[s].clone(), kind, start, end, prefix, suffix, text, time: now_secs(), current: false, lost: false });
        self.touch();
        id
    }

    pub fn remove(&mut self, id: u64) {
        self.items.retain(|a| a.id != id);
        self.touch();
    }

    // ------------------------------------------------------------ place

    /// The reader is on card `start..end` of source `s`: its place, and the current one.
    pub fn set_place(&mut self, lib: &Library, s: usize, start: usize, end: usize) {
        let h = self.hashes[s].clone();
        if self.items.iter().any(|a| a.kind == Kind::Place && a.current && a.source == h && a.start == start && a.end == end) {
            return;
        }
        let t = text_of(lib, s);
        let (prefix, suffix) = context(&t, start, end);
        for a in self.items.iter_mut().filter(|a| a.kind == Kind::Place) {
            a.current = false;
        }
        match self.items.iter_mut().find(|a| a.kind == Kind::Place && a.source == h) {
            Some(a) => {
                (a.start, a.end, a.prefix, a.suffix, a.time, a.current, a.lost) = (start, end, prefix, suffix, now_secs(), true, false);
            }
            None => {
                let id = self.add(lib, s, Kind::Place, start, end, None);
                if let Some(a) = self.items.iter_mut().find(|a| a.id == id) {
                    a.current = true;
                }
            }
        }
        self.touch();
    }

    /// Tests: sets the time of source `s`'s reading place (a fixed time keeps the
    /// order by last reading independent of the clock).
    #[cfg(test)]
    pub fn set_place_time(&mut self, s: usize, t: u64) {
        let h = self.hashes[s].clone();
        if let Some(a) = self.items.iter_mut().find(|a| a.kind == Kind::Place && a.source == h) {
            a.time = t;
        }
    }

    /// The card the app opens on: (source, start offset).
    pub fn current_place(&self) -> Option<(usize, usize)> {
        let a = self.items.iter().find(|a| a.kind == Kind::Place && a.current && !a.lost)?;
        Some((self.source_of(a)?, a.start))
    }

    /// Where the reader is in source `s` (start offset).
    pub fn place_of(&self, s: usize) -> Option<usize> {
        self.on(s).find(|a| a.kind == Kind::Place).map(|a| a.start)
    }

    /// Unix timestamp of the last reading place in source `s` (0 if unread).
    pub fn place_time(&self, s: usize) -> u64 {
        self.on(s).find(|a| a.kind == Kind::Place).map_or(0, |a| a.time)
    }

    // ------------------------------------------------------------ seen

    /// Card `start..end` of `s` was on screen: merged into the seen ranges.
    pub fn add_seen(&mut self, lib: &Library, s: usize, start: usize, end: usize) {
        if self.on(s).any(|a| a.kind == Kind::Seen && a.start <= start && end <= a.end) {
            return;
        }
        self.add(lib, s, Kind::Seen, start, end, None);
        self.tidy_seen(lib, s);
    }

    fn tidy_seen(&mut self, lib: &Library, s: usize) {
        let h = self.hashes[s].clone();
        let mut v: Vec<(usize, usize)> = self.items.iter().filter(|a| a.kind == Kind::Seen && a.source == h && !a.lost).map(|a| (a.start, a.end)).collect();
        v.sort();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for (a, b) in v {
            match merged.last_mut() {
                Some(l) if a <= l.1 + 4 => l.1 = l.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        self.items.retain(|a| !(a.kind == Kind::Seen && a.source == h && !a.lost));
        let t = text_of(lib, s);
        for (a, b) in merged {
            let (prefix, suffix) = context(&t, a, b);
            let id = self.next_id;
            self.next_id += 1;
            self.items.push(Ann { id, source: h.clone(), kind: Kind::Seen, start: a, end: b, prefix, suffix, text: None, time: now_secs(), current: false, lost: false });
        }
        self.touch();
    }

    /// «Сбросить просмотренное»: `start..end` of `s` is cut out of the seen ranges
    /// (read again, it counts again). The rest stays as it was.
    pub fn clear_seen(&mut self, lib: &Library, s: usize, start: usize, end: usize) {
        let h = self.hashes[s].clone();
        let mut left: Vec<(usize, usize)> = Vec::new();
        for a in self.items.iter().filter(|a| a.kind == Kind::Seen && a.source == h && !a.lost) {
            if a.end <= start || end <= a.start {
                left.push((a.start, a.end));
                continue;
            }
            if a.start < start {
                left.push((a.start, start));
            }
            if end < a.end {
                left.push((end, a.end));
            }
        }
        self.items.retain(|a| !(a.kind == Kind::Seen && a.source == h && !a.lost));
        let t = text_of(lib, s);
        for (a, b) in left {
            let (prefix, suffix) = context(&t, a, b);
            let id = self.next_id;
            self.next_id += 1;
            self.items.push(Ann { id, source: h.clone(), kind: Kind::Seen, start: a, end: b, prefix, suffix, text: None, time: now_secs(), current: false, lost: false });
        }
        self.touch();
    }

    /// The content hash of source `s` (what marks are keyed by).
    pub fn hash(&self, s: usize) -> Option<&str> {
        self.hashes.get(s).map(String::as_str)
    }

    /// Seen ranges of `s`, sorted.
    pub fn seen(&self, s: usize) -> Vec<(usize, usize)> {
        let mut v: Vec<(usize, usize)> = self.on(s).filter(|a| a.kind == Kind::Seen).map(|a| (a.start, a.end)).collect();
        v.sort();
        v
    }

    // ------------------------------------------------------------ bookmarks and notes

    /// Bookmarks and notes belong to the card that holds their start.
    fn in_card(a: &Ann, start: usize, end: usize) -> bool {
        start <= a.start && a.start < end.max(start + 1)
    }

    pub fn bookmark_at(&self, s: usize, start: usize, end: usize) -> bool {
        self.on(s).any(|a| matches!(a.kind, Kind::Bookmark | Kind::Note) && Self::in_card(a, start, end))
    }

    /// Marks the card or takes its marks off (a note goes with it); the new state.
    pub fn toggle_bookmark(&mut self, lib: &Library, s: usize, start: usize, end: usize) -> bool {
        if self.bookmark_at(s, start, end) {
            let h = self.hashes[s].clone();
            self.items.retain(|a| !(a.source == h && matches!(a.kind, Kind::Bookmark | Kind::Note) && Self::in_card(a, start, end)));
            self.touch();
            false
        } else {
            self.add(lib, s, Kind::Bookmark, start, end, None);
            true
        }
    }

    pub fn note_at(&self, s: usize, start: usize, end: usize) -> Option<&str> {
        self.on(s).find(|a| a.kind == Kind::Note && Self::in_card(a, start, end)).and_then(|a| a.text.as_deref())
    }

    /// The card's note (one per card; it is also its bookmark). Empty text: back to a plain bookmark.
    pub fn set_note(&mut self, lib: &Library, s: usize, start: usize, end: usize, text: &str) {
        let text = text.trim();
        let h = self.hashes[s].clone();
        let had = self.bookmark_at(s, start, end);
        self.items.retain(|a| !(a.source == h && matches!(a.kind, Kind::Bookmark | Kind::Note) && Self::in_card(a, start, end)));
        if text.is_empty() {
            if had {
                self.add(lib, s, Kind::Bookmark, start, end, None);
            }
        } else {
            self.add(lib, s, Kind::Note, start, end, Some(text.to_owned()));
        }
        self.touch();
    }

    // ------------------------------------------------------------ highlights

    pub fn add_highlight(&mut self, lib: &Library, s: usize, start: usize, end: usize, shown: &str) -> u64 {
        self.add(lib, s, Kind::Highlight, start, end, Some(shown.to_owned()))
    }

    /// Highlights overlapping `start..end` of `s`: (id, the marked text as shown).
    pub fn highlights(&self, s: usize, start: usize, end: usize) -> Vec<(u64, String)> {
        self.on(s)
            .filter(|a| a.kind == Kind::Highlight && a.start < end && start < a.end)
            .map(|a| (a.id, a.text.clone().unwrap_or_default()))
            .collect()
    }

    /// Marks of these kinds, for the bookmarks page.
    pub fn list(&self, kinds: &[Kind]) -> Vec<&Ann> {
        let mut v: Vec<&Ann> = self.items.iter().filter(|a| kinds.contains(&a.kind)).collect();
        v.sort_by_key(|a| (self.source_of(a).is_none(), self.source_of(a), a.start));
        v
    }
}

// ---------------------------------------------------------------- shown text ↔ source bytes

/// Characters that markdown adds around the text (and the app does not show).
fn syntax(c: char) -> bool {
    matches!(c, '*' | '_' | '`' | '#' | '>' | '|' | '\\')
}

/// Text as shown, for comparing: markdown marks and extra spaces dropped, with the
/// byte offset in `raw` of each kept character.
fn plain(raw: &str) -> (Vec<char>, Vec<usize>) {
    let (mut cs, mut at) = (Vec::new(), Vec::new());
    let mut space = true;
    let mut it = raw.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        // a link: keep its text, drop "(url)"
        if c == ']' && it.peek().is_some_and(|(_, n)| *n == '(') {
            for (_, d) in it.by_ref() {
                if d == ')' {
                    break;
                }
            }
            continue;
        }
        if c == '[' || c == ']' || syntax(c) {
            continue;
        }
        if c.is_whitespace() {
            if !space {
                cs.push(' ');
                at.push(i);
            }
            space = true;
            continue;
        }
        space = false;
        cs.push(c);
        at.push(i);
    }
    (cs, at)
}

/// Where the shown text `shown` is in `raw` (a card's slice of the source): byte range.
pub fn locate(raw: &str, shown: &str) -> Option<(usize, usize)> {
    let (rc, ra) = plain(raw);
    let (sc, _) = plain(shown);
    let sc: Vec<char> = sc.into_iter().collect::<String>().trim().chars().collect();
    if sc.is_empty() || sc.len() > rc.len() {
        return None;
    }
    let first = (0..=rc.len() - sc.len()).find(|&k| rc[k..k + sc.len()] == sc[..])?;
    let last = first + sc.len() - 1;
    let end = ra[last] + rc[last].len_utf8();
    Some((ra[first], end))
}

/// The same text, compared as shown (for finding a highlight in a laid out block).
pub fn norm(s: &str) -> String {
    plain(s).0.into_iter().collect::<String>().trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locate_through_markdown() {
        let raw = "Intro. The **dominant** sequence [transduction](http://x) models\nare based.";
        let (a, b) = locate(raw, "dominant sequence transduction models are").unwrap();
        assert_eq!(&raw[a..b], "dominant** sequence [transduction](http://x) models\nare");
        assert!(locate(raw, "not there").is_none());
    }

    /// The store on a two-card library: one record per thing, through saves, reloads,
    /// the old bookmarks file and an edit of the source text.
    #[test]
    fn one_record_per_thing() {
        let dir = std::path::PathBuf::from("../target/annotations_test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("data")).unwrap();
        let text_path = dir.join("text.md");
        let text = "First card text, about the island and the town on the river.\n\nSecond card: the ship came in the morning and the fog was thick.";
        fs::write(&text_path, text).unwrap();
        let cut = text.find("Second").unwrap();
        let feed = |tp: &Path, cut: usize, len: usize| {
            serde_json::json!({"kinds": [], "sources": [{"name": "src", "title": "Src", "text_file": tp, "img_dir": "", "kind": "prose"}], "paths": [],
                "cards": [{"id": 0, "s": 0, "start": 0, "end": cut, "pos": 0, "k": 0, "p": 0, "i": 1, "n": 2, "e": 0.5, "q": 1.0},
                          {"id": 1, "s": 0, "start": cut, "end": len, "pos": 1, "k": 0, "p": 0, "i": 2, "n": 2, "e": 0.5, "q": 1.0}]})
        };
        fs::write(dir.join("feed.json"), feed(&text_path, cut, text.len()).to_string()).unwrap();
        let lib = Library::load(&dir.join("feed.json")).unwrap();
        let data = dir.join("data");
        fs::write(data.join("bookmarks.json"), serde_json::to_vec(&vec![("src", cut), ("src", cut)]).unwrap()).unwrap();

        let mut st = Store::open(&data, &lib);
        assert!(!data.join("bookmarks.json").exists(), "old file moved away");
        assert_eq!(st.list(&[Kind::Bookmark]).len(), 1, "the old file's repeat came in once");
        st.add_seen(&lib, 0, 0, cut);
        st.add_seen(&lib, 0, cut, text.len());
        st.add_seen(&lib, 0, 0, cut); // again: nothing new
        assert_eq!(st.seen(0), vec![(0, text.len())], "touching ranges merged");
        st.clear_seen(&lib, 0, 10, 20);
        assert_eq!(st.seen(0), vec![(0, 10), (20, text.len())], "a reset cuts a hole");
        st.add_seen(&lib, 0, 0, text.len());
        assert_eq!(st.seen(0), vec![(0, text.len())], "read again: whole again");
        st.set_place(&lib, 0, 0, cut);
        st.set_place(&lib, 0, cut, text.len());
        assert_eq!(st.list(&[Kind::Place]).len(), 1, "one place per source");
        assert_eq!(st.current_place(), Some((0, cut)));
        st.set_note(&lib, 0, cut, text.len(), "заметка");
        st.set_note(&lib, 0, cut, text.len(), "заметка 2");
        assert_eq!(st.list(&[Kind::Bookmark, Kind::Note]).len(), 1, "a note replaces the card's bookmark");
        st.flush();
        let n = st.list(&[Kind::Bookmark, Kind::Note, Kind::Highlight, Kind::Place, Kind::Seen]).len();

        // reloaded twice: the same records, nothing doubled
        for _ in 0..2 {
            let st2 = Store::open(&data, &lib);
            assert_eq!(st2.list(&[Kind::Bookmark, Kind::Note, Kind::Highlight, Kind::Place, Kind::Seen]).len(), n);
        }

        // the text changes (a new converter): the note finds its card again by its context
        let new_text = format!("A new first line.\n\n{text}");
        fs::write(&text_path, &new_text).unwrap();
        let ncut = new_text.find("Second").unwrap();
        fs::write(dir.join("feed.json"), feed(&text_path, ncut, new_text.len()).to_string()).unwrap();
        crate::store::keep_texts(std::iter::empty()); // forget the cached old text
        let lib2 = Library::load(&dir.join("feed.json")).unwrap();
        let st3 = Store::open(&data, &lib2);
        assert_eq!(st3.note_at(0, ncut, new_text.len()), Some("заметка 2"), "re-anchored by context");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn relocate_after_edit() {
        let t = "aaaa bbbb cccc dddd eeee ffff gggg hhhh iiii jjjj kkkk llll mmmm nnnn";
        let (s, e) = (t.find("gggg").unwrap(), t.find("gggg").unwrap() + 4);
        let (prefix, suffix) = context(t, s, e);
        let a = Ann { id: 1, source: String::new(), kind: Kind::Bookmark, start: s, end: e, prefix, suffix, text: None, time: 0, current: false, lost: false };
        let edited = format!("NEW TEXT AT THE START. {t}");
        assert!(!anchored(&edited, &a));
        let (ns, ne) = relocate(&edited, &a).unwrap();
        assert_eq!(&edited[ns..ne], "gggg");
    }
}
