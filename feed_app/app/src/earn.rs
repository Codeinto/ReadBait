//! Reading points: the bytes of text read, credited once.
//!
//! The currency is the UTF-8 bytes of a card's range in its source's text.md
//! (a Russian letter weighs 2). A card pays when it has been open long enough
//! to be read fast: `chars / 40` seconds (~400 words a minute), counted only
//! while the window has focus (the phone: the app is in front) and ⚙ is shut;
//! a card that really scrolls must also be scrolled to its end. Leaving the
//! card before that drops its timer; the timer lives in memory only.
//!
//! What a card pays is the bytes of its range not credited before: per source
//! (by content hash, like the marks in annotations.rs) a set of credited
//! ranges, merged. A byte never pays twice — not on reading again, not after
//! the slider re-cuts the cards. A squeezed card pays for its original range.
//!
//! Silent by design: nothing on the card; the total is one line in ⚙.
//! Kept in `data/earned.json`: the ranges, `earned_total`, `spent` (0 for now).

use eframe::egui;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Characters a second of brisk reading (~220 words a minute).
const CHARS_PER_SEC: f32 = 22.0;
/// Cap per-frame time delta so screen sleep / background pauses never credit a card at once.
const MAX_DT: f32 = 1.5;
/// A card scrolls "really" past this many points (as in `seen_due`).
const SCROLLS: f32 = 24.0;

/// Counts readable characters in a raw markdown slice: strips `{{img:...}}`,
/// image links `![alt](...)`, link URLs `[text](url)`, HTML tags `<...>`, and
/// markdown syntax characters. Images and markup count as 0.
pub fn plain_len(raw: &str) -> usize {
    let mut s = raw;
    let mut out = String::with_capacity(raw.len());
    while !s.is_empty() {
        if s.starts_with("{{img:") {
            s = match s.find("}}") {
                Some(i) => &s[i + 2..],
                None => "",
            };
            continue;
        }
        if s.starts_with("![") {
            if let Some(close) = s.find("](")
                && let Some(rp) = s[close..].find(')')
            {
                s = &s[close + rp + 1..];
                continue;
            }
        }
        if s.starts_with('[') {
            if let Some(close) = s.find("](")
                && let Some(rp) = s[close..].find(')')
                && close < 200
            {
                out.push_str(&s[1..close]);
                s = &s[close + rp + 1..];
                continue;
            }
        }
        if s.starts_with('<') {
            if let Some(gt) = s.find('>')
                && gt < 120
                && s[1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!')
            {
                s = &s[gt + 1..];
                continue;
            }
        }
        let Some(c) = s.chars().next() else { break };
        if !matches!(c, '#' | '*' | '_' | '`' | '>' | '|' | '\\') {
            out.push(c);
        }
        s = &s[c.len_utf8()..];
    }
    out.split_whitespace().map(|w| w.chars().count()).sum::<usize>()
        + out.split_whitespace().count().saturating_sub(1)
}

#[derive(Serialize, Deserialize, Default)]
struct FileV1 {
    version: u32,
    earned_total: u64,
    spent: u64,
    ranges: HashMap<String, Vec<(usize, usize)>>,
}

/// The open card, as the timer needs it.
pub struct Card<'a> {
    pub hash: &'a str,
    pub start: usize,
    pub end: usize,
    pub chars: usize, // of the original text (a squeezed card: before squeezing)
}

pub struct Earn {
    file: PathBuf,
    data: FileV1,
    // the timer of the open card (memory only)
    key: Option<(String, usize, usize)>,
    acc: f32,
    last: Option<Instant>,
    at_end: bool,
    paid: bool,
}

impl Earn {
    pub fn open(data_dir: &Path) -> Earn {
        let file = data_dir.join("earned.json");
        let mut data: FileV1 = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        data.version = 1;
        for v in data.ranges.values_mut() {
            *v = merged(std::mem::take(v));
        }
        Earn { file, data, key: None, acc: 0.0, last: None, at_end: false, paid: false }
    }

    pub fn earned_total(&self) -> u64 {
        self.data.earned_total
    }

    pub fn balance(&self) -> u64 {
        self.data.earned_total.saturating_sub(self.data.spent)
    }

    /// Bytes credited in the source with `hash` (how much of it has been read).
    pub fn read_in(&self, hash: &str) -> u64 {
        self.data.ranges.get(hash).map_or(0, |v| v.iter().map(|&(a, b)| (b - a) as u64).sum())
    }

    /// Spends `n` bytes of the balance (the collection); false: not enough.
    pub fn spend(&mut self, n: u64) -> bool {
        if n > self.balance() {
            return false;
        }
        self.data.spent += n;
        self.save();
        true
    }

    /// Gives `n` back to the balance (a collected card returned): less spent; what was
    /// earned stays as it was.
    pub fn refund(&mut self, n: u64) {
        self.data.spent = self.data.spent.saturating_sub(n);
        self.save();
    }

    /// One frame. `card`: the open card (None: nothing to read); `active`:
    /// reading time counts now (focus, ⚙ shut); `off` / `max`: its scroll offset
    /// and largest offset. Returns the bytes credited this frame (0 mostly).
    pub fn frame(&mut self, ctx: &egui::Context, card: Option<Card>, active: bool, off: f32, max: f32) -> u64 {
        let now = Instant::now();
        let Some(c) = card else {
            self.key = None;
            return 0;
        };
        let same = self.key.as_ref().is_some_and(|(h, a, b)| h == c.hash && *a == c.start && *b == c.end);
        if !same {
            // another card: its own timer, from zero
            self.key = Some((c.hash.to_owned(), c.start, c.end));
            (self.acc, self.last, self.at_end, self.paid) = (0.0, None, false, false);
        }
        if !active {
            self.last = None;
            return 0;
        }
        if let Some(t) = self.last {
            self.acc += now.duration_since(t).as_secs_f32().min(MAX_DT);
        }
        self.last = Some(now);
        if self.paid || c.chars == 0 || c.end <= c.start {
            return 0;
        }
        let scrolls = max > SCROLLS;
        if scrolls && off >= max - 4.0 {
            self.at_end = true;
        }
        let need = c.chars as f32 / CHARS_PER_SEC;
        if self.acc < need {
            ctx.request_repaint_after(Duration::from_secs_f32((need - self.acc).min(1.0) + 0.05));
            return 0;
        }
        if scrolls && !self.at_end {
            return 0; // the scroll to the end brings the next frame
        }
        self.paid = true;
        self.credit(c.hash, c.start, c.end, c.chars)
    }

    /// Bytes `start..end` of the source with `hash` were read: credits clean readable
    /// characters proportionally to the newly uncovered byte share (images & markup = 0,
    /// Russian and English earn equally per character).
    fn credit(&mut self, hash: &str, start: usize, end: usize, plain_chars: usize) -> u64 {
        let v = self.data.ranges.entry(hash.to_owned()).or_default();
        let new_bytes = add_range(v, start, end);
        let total_bytes = (end.saturating_sub(start)) as u64;
        if new_bytes == 0 || total_bytes == 0 || plain_chars == 0 {
            return 0;
        }
        let n = (plain_chars as u64 * new_bytes + total_bytes / 2) / total_bytes;
        if n > 0 {
            self.data.earned_total += n;
            self.save();
        }
        n
    }

    fn save(&self) {
        crate::store::save_json(&self.file, &self.data);
    }
}

/// Sorted, merged: overlapping or touching ranges become one.
fn merged(mut v: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    v.retain(|r| r.0 < r.1);
    v.sort();
    let mut out: Vec<(usize, usize)> = Vec::with_capacity(v.len());
    for (a, b) in v {
        match out.last_mut() {
            Some(l) if a <= l.1 => l.1 = l.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

/// Adds `a..b` to the merged ranges `v`; returns how many of its bytes were not there.
fn add_range(v: &mut Vec<(usize, usize)>, a: usize, b: usize) -> u64 {
    if b <= a {
        return 0;
    }
    let covered: usize = v.iter().map(|&(x, y)| y.min(b).saturating_sub(x.max(a))).sum();
    v.push((a, b));
    *v = merged(std::mem::take(v));
    ((b - a) - covered) as u64
}

/// 1023 Б, 1,3 КБ, 2,4 МБ (base 1024); in English 1023 B, 1.3 KB, 2.4 MB.
pub fn fmt_bytes(n: u64) -> String {
    let en = crate::i18n::en();
    let one = |x: f64, u: &str| if en { format!("{x:.1} {u}") } else { format!("{x:.1} {u}").replace('.', ",") };
    match n {
        0..1024 => format!("{n} {}", crate::tr("Б", "B")),
        1024..1_048_576 => one(n as f64 / 1024.0, crate::tr("КБ", "KB")),
        1_048_576..1_073_741_824 => one(n as f64 / 1_048_576.0, crate::tr("МБ", "MB")),
        _ => one(n as f64 / 1_073_741_824.0, crate::tr("ГБ", "GB")),
    }
}

/// The ⚙ line: «Прочитано  1,3 МБ».
pub fn row(ui: &mut egui::Ui, sans: &egui::FontFamily, earned: u64) {
    use crate::core_ui::theme::{ACC, FG, dp, fs, k, phone_ui};
    let h = if phone_ui() { 48.0 * dp() } else { 34.0 };
    let (r, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), h), egui::Sense::hover());
    let p = ui.painter();
    let font = egui::FontId::new(fs(14.0), sans.clone());
    p.text(egui::pos2(r.left() + k(8.0), r.center().y), egui::Align2::LEFT_CENTER, crate::tr("Прочитано", "Read"), font.clone(), FG);
    p.text(egui::pos2(r.right() - k(8.0), r.center().y), egui::Align2::RIGHT_CENTER, fmt_bytes(earned), font, ACC);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merging() {
        assert_eq!(merged(vec![(10, 20), (0, 5), (5, 8), (15, 30), (40, 40)]), vec![(0, 8), (10, 30)]);
        assert_eq!(merged(vec![(0, 10), (2, 3)]), vec![(0, 10)]);
        assert_eq!(merged(vec![(0, 10), (11, 12)]), vec![(0, 10), (11, 12)], "a gap stays a gap");
    }

    #[test]
    fn a_byte_pays_once() {
        let mut v = Vec::new();
        assert_eq!(add_range(&mut v, 100, 200), 100);
        assert_eq!(add_range(&mut v, 100, 200), 0, "read again");
        assert_eq!(add_range(&mut v, 120, 180), 0, "inside");
        assert_eq!(add_range(&mut v, 150, 260), 60, "overlaps the end");
        assert_eq!(add_range(&mut v, 50, 120), 50, "overlaps the start");
        assert_eq!(v, vec![(50, 260)]);
        assert_eq!(add_range(&mut v, 300, 400), 100);
        assert_eq!(add_range(&mut v, 0, 500), 500 - 210 - 100, "spans everything: only the gaps pay");
        assert_eq!(v, vec![(0, 500)]);
        assert_eq!(add_range(&mut v, 10, 10), 0);
    }

    #[test]
    fn recut_cards_do_not_pay_twice() {
        // size 700: three cards read; then the slider re-cuts at 400
        let mut v = Vec::new();
        let mut total = 0;
        for (a, b) in [(0, 1400), (1400, 2800), (2800, 4200)] {
            total += add_range(&mut v, a, b);
        }
        for (a, b) in [(0, 800), (800, 1600), (1600, 2400), (2400, 3200), (3200, 4000), (4000, 4800)] {
            total += add_range(&mut v, a, b);
        }
        assert_eq!(total, 4800);
    }

    #[test]
    fn bytes_shown() {
        assert_eq!(fmt_bytes(0), "0 Б");
        assert_eq!(fmt_bytes(1023), "1023 Б");
        assert_eq!(fmt_bytes(1331), "1,3 КБ");
        assert_eq!(fmt_bytes(1_048_576 * 5 / 2), "2,5 МБ");
    }

    #[test]
    fn inactive_gap_is_not_counted() {
        let dir = std::env::temp_dir().join(format!("rb_earn_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut earn = Earn::open(&dir);
        let ctx = egui::Context::default();
        let card = || Some(Card { hash: "h", start: 0, end: 400, chars: 400 }); // needs 10s
        assert_eq!(earn.frame(&ctx, card(), true, 0.0, 0.0), 0);
        assert_eq!(earn.frame(&ctx, card(), false, 0.0, 0.0), 0);
        assert!(earn.last.is_none());
        // Simulate a long unfocused pause: returning to active must not add the gap.
        std::thread::sleep(Duration::from_millis(30));
        assert_eq!(earn.frame(&ctx, card(), true, 0.0, 0.0), 0);
        assert!(earn.acc < 0.01, "inactive gap leaked into acc: {}", earn.acc);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn images_and_markup_do_not_earn() {
        assert_eq!(plain_len("{{img:000001}}"), 0);
        assert_eq!(plain_len("{{img:000001}}\n\n![cover](file:///x.png)"), 0);
        assert_eq!(plain_len("Привет [мир](https://example.com/very/long/url) {{img:000002}}"), "Привет мир".chars().count());
    }
}
