#![allow(dead_code)]
//! Junk metrics for cards. Computed on the slice text[start..end] with
//! {{img:N}} tokens removed; nothing is stored compressed.
//!
//! * `ratio`  – zstd level 1, compressed / original bytes (low = repetitive)
//! * `runs`   – share of chars inside runs of >= 4 identical chars
//!              (leading indentation of each line is skipped)
//! * `z_src`  – robust z of ln(ratio) within the card's source
//! * `z_len`  – robust z of ln(ratio) within the card's 200-char length bin
//!              (per source when the bin has >= MIN_GROUP cards, else global)
//!
//! Both z scores are oriented so that **positive = more repetitive** and
//! negative = more random than the card's peers.

use std::collections::HashMap;

pub const MIN_GROUP: usize = 30;
pub const LEN_BIN: usize = 200;

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub struct Metrics {
    pub chars: usize,
    /// bytes left after removing {{img:N}} tokens
    pub text_bytes: usize,
    /// number of dot-leader runs (6+ dots, single spaces allowed between)
    pub dot_leaders: usize,
    /// dot leaders of 8+ dots followed by a page number (table-of-contents style)
    pub toc_leaders: usize,
    /// word tokens left after removing link targets, runs of >= 4 identical
    /// chars and table/markup characters
    pub tokens: usize,
    pub ratio: f64,
    pub runs: f64,
    /// share of visible chars that are letters of plain words (see `prose`)
    pub prose: f64,
    pub z_src: f64,
    pub z_len: f64,
}

/// Remove {{img:N}} tokens.
pub fn strip_images(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(a) = rest.find("{{img:") {
        out.push_str(&rest[..a]);
        match rest[a..].find("}}") {
            Some(b) => rest = &rest[a + b + 2..],
            None => {
                rest = &rest[a..];
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Count dot leaders: >= 6 dots in a row, a single space allowed between dots.
pub fn dot_leaders(s: &str) -> usize {
    leaders(s, 6)
}

/// Table-of-contents leaders: 8+ dots followed by a page number
/// (1-4 digits, then whitespace or end). Rules out tables like
/// "malt tax ........ £722,023" or "Август ..... +17,0".
pub fn toc_leaders(s: &str) -> usize {
    let b = s.as_bytes();
    let (mut n, mut i) = (0, 0);
    while i < b.len() {
        if b[i] != b'.' {
            i += 1;
            continue;
        }
        let mut dots = 0;
        let mut j = i;
        while j < b.len() && b[j] == b'.' {
            dots += 1;
            j += 1;
            if j + 1 < b.len() && b[j] == b' ' && b[j + 1] == b'.' {
                j += 1;
            }
        }
        if dots >= 8 {
            let mut k = j;
            while k < b.len() && b[k] == b' ' {
                k += 1;
            }
            let d0 = k;
            while k < b.len() && b[k].is_ascii_digit() {
                k += 1;
            }
            let nd = k - d0;
            if (1..=4).contains(&nd) && (k == b.len() || b[k].is_ascii_whitespace()) {
                n += 1;
            }
        }
        i = j.max(i + 1);
    }
    n
}

/// Count dot leaders of at least `min_dots` dots.
pub fn leaders(s: &str, min_dots: usize) -> usize {
    let b = s.as_bytes();
    let (mut n, mut i) = (0, 0);
    while i < b.len() {
        if b[i] == b'.' {
            let mut dots = 0;
            let mut j = i;
            while j < b.len() && b[j] == b'.' {
                dots += 1;
                j += 1;
                if j + 1 < b.len() && b[j] == b' ' && b[j + 1] == b'.' {
                    j += 1;
                }
            }
            if dots >= min_dots {
                n += 1;
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    n
}

/// Word tokens that a reader actually sees: link targets `](...)`, runs of
/// >= 4 identical chars (table padding, separators) and markup are removed.
pub fn visible_tokens(s: &str) -> usize {
    // drop link targets
    let mut t = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(a) = rest.find("](") {
        t.push_str(&rest[..a + 1]);
        match rest[a..].find(')') {
            Some(b) => rest = &rest[a + b + 1..],
            None => {
                rest = "";
            }
        }
    }
    t.push_str(rest);
    // drop runs of >= 4 identical chars
    let chars: Vec<char> = t.chars().collect();
    let mut kept = String::with_capacity(t.len());
    let mut i = 0;
    while i < chars.len() {
        let mut j = i + 1;
        while j < chars.len() && chars[j] == chars[i] {
            j += 1;
        }
        if j - i >= 4 {
            kept.push(' ');
        } else {
            kept.extend(&chars[i..j]);
        }
        i = j;
    }
    kept.split(|c: char| c.is_whitespace() || "|[]*_`#>".contains(c))
        .filter(|w| w.chars().any(|c| c.is_alphanumeric()))
        .count()
}

/// Share of the visible non-space chars that are letters of plain words
/// (2+ letters, no digits or `_`, punctuation around them allowed). Link
/// targets and HTML tags are not visible; markdown / separator chars
/// (`| * _ # > [ ] - .`) do not count either way. Prose ≈ 0.9, number tables,
/// indexes, synopses, grammar summaries ≈ 0–0.4.
pub fn prose(s: &str) -> f64 {
    let mut t = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(a) = rest.find("](") {
        t.push_str(&rest[..a + 1]);
        rest = rest[a..].find(')').map_or("", |b| &rest[a + b + 1..]);
    }
    t.push_str(rest);
    let mut vis = String::with_capacity(t.len());
    let mut in_tag = false;
    for (k, c) in t.char_indices() {
        if c == '<' && t[k + 1..].starts_with(|n: char| n.is_ascii_alphabetic() || n == '/' || n == '!') {
            in_tag = true;
        } else if in_tag && c == '>' {
            in_tag = false;
        } else if !in_tag {
            vis.push(c);
        }
    }
    let total = vis.chars().filter(|c| !c.is_whitespace() && !"|*_#>[]-.".contains(*c)).count();
    if total == 0 {
        return 0.0;
    }
    let letters: usize = vis
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| ".,;:!?«»\"“”„()'’‘—–*_[]…".contains(c)))
        .filter(|w| w.chars().count() >= 2 && w.chars().all(char::is_alphabetic))
        .map(|w| w.chars().count())
        .sum();
    (letters as f64 / total as f64).min(1.0)
}

/// Continuous junk score, higher = less readable: (1 − prose) plus up to 0.5
/// for repetitiveness (zstd ratio below 0.42). Reading text ≈ 0.1–0.3,
/// tables / indexes / image runs ≈ 0.6–1.5. The feed app hides the top of
/// this scale by a percent chosen in the settings.
pub fn noise(m: &Metrics) -> f64 {
    let rep = ((0.42 - m.ratio) / 0.2).clamp(0.0, 1.0);
    (1.0 - m.prose) + 0.5 * rep
}

pub fn run_share(s: &str) -> f64 {
    let (mut total, mut in_runs) = (0usize, 0usize);
    for line in s.split('\n') {
        let body = line.trim_start_matches([' ', '\t']);
        let mut prev: Option<char> = None;
        let mut run = 0usize;
        for c in body.chars() {
            total += 1;
            if Some(c) == prev {
                run += 1;
            } else {
                if run >= 4 {
                    in_runs += run;
                }
                run = 1;
                prev = Some(c);
            }
        }
        if run >= 4 {
            in_runs += run;
        }
        total += 1;
    }
    if total == 0 { 0.0 } else { in_runs as f64 / total as f64 }
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

/// robust z for every member of a group, positive = below the median (repetitive)
fn robust_z(vals: &[f64], idx: &[usize], out: &mut [f64]) {
    let mut v: Vec<f64> = idx.iter().map(|&i| vals[i]).collect();
    let med = median(&mut v);
    let mut dev: Vec<f64> = v.iter().map(|x| (x - med).abs()).collect();
    let mad = median(&mut dev).max(1e-9) * 1.4826;
    for &i in idx {
        out[i] = (med - vals[i]) / mad;
    }
}

/// `slices[i]` is card i's text, `source[i]` its source index.
pub fn compute(slices: &[&str], source: &[usize]) -> Vec<Metrics> {
    let mut m = local(slices);
    finish(&mut m, source);
    m
}

/// The part of the metrics that depends on the card alone (cached per source
/// by `--cache`).
pub fn local(slices: &[&str]) -> Vec<Metrics> {
    let mut zc = zstd::bulk::Compressor::new(1).unwrap();
    let mut buf = vec![0u8; 64 * 1024];
    let m: Vec<Metrics> = slices
        .iter()
        .map(|full| {
            let stripped = strip_images(full);
            let s = stripped.as_str();
            let need = zstd::zstd_safe::compress_bound(s.len());
            if buf.len() < need {
                buf.resize(need, 0);
            }
            let c = zc.compress_to_buffer(s.as_bytes(), &mut buf[..]).unwrap();
            Metrics {
                chars: full.chars().count(),
                text_bytes: s.trim().len(),
                dot_leaders: dot_leaders(s),
                toc_leaders: toc_leaders(s),
                tokens: visible_tokens(s),
                ratio: c as f64 / s.len().max(1) as f64,
                runs: run_share(s),
                prose: prose(s),
                ..Default::default()
            }
        })
        .collect();
    m
}

/// Robust z-scores of the compression ratio: within the source, and within the
/// (source, length bin) group or the whole library's bin for small groups.
pub fn finish(m: &mut [Metrics], source: &[usize]) {
    let n = m.len();
    let lr: Vec<f64> = m.iter().map(|x| x.ratio.max(1e-6).ln()).collect();

    let mut z_src = vec![0.0; n];
    let mut by_src: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        by_src.entry(source[i]).or_default().push(i);
    }
    for idx in by_src.values() {
        robust_z(&lr, idx, &mut z_src);
    }

    let mut z_len = vec![0.0; n];
    let bin = |i: usize| m[i].chars / LEN_BIN;
    let mut by_sb: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
    let mut by_b: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        by_sb.entry((source[i], bin(i))).or_default().push(i);
        by_b.entry(bin(i)).or_default().push(i);
    }
    let mut small: Vec<usize> = Vec::new();
    for idx in by_sb.values() {
        if idx.len() >= MIN_GROUP { robust_z(&lr, idx, &mut z_len) } else { small.extend(idx) }
    }
    // small (source, bin) groups: score against the global bin
    let mut tmp = vec![0.0; n];
    for idx in by_b.values() {
        robust_z(&lr, idx, &mut tmp);
    }
    for i in small {
        z_len[i] = tmp[i];
    }
    for i in 0..n {
        m[i].z_src = z_src[i];
        m[i].z_len = z_len[i];
    }
}

/// Classification rules (see eval/junk_percentile.txt for how they were chosen).
/// Classification only marks cards; whether a marked card is shown is decided
/// later by the filter (src/filter.rs, `card_filter` binary).
#[derive(Clone)]
pub struct Rules {
    /// "padding" (junk): run share >= this AND fewer than `max_tokens` visible tokens (0 = off)
    pub runs: f64,
    pub max_tokens: usize,
    /// "repetitive" (junk): length-normalised z above this (0 = off)
    pub z_len: f64,
    /// "repetitive_pct" (junk): card in the lowest `pct` % of zstd ratio (0 = off)
    pub pct: f64,
    /// "toc" (not junk, a separate mark): at least this many TOC leaders, non-code (0 = off)
    pub toc_leaders: usize,
    /// "image_page" (not junk): less text than this (bytes, without image tokens)
    pub image_page_bytes: usize,
}

impl Default for Rules {
    fn default() -> Self {
        Rules { runs: 0.5, max_tokens: 20, z_len: 0.0, pct: 0.0, toc_leaders: 2, image_page_bytes: 80 }
    }
}

/// Reasons that make a card junk.
pub const JUNK_REASONS: &[&str] = &["padding", "repetitive", "repetitive_pct"];

/// Returns (reasons, is_junk) per card.
pub fn classify(m: &[Metrics], is_code: &[bool], r: &Rules) -> Vec<(Vec<&'static str>, bool)> {
    let ratio_cut = if r.pct > 0.0 {
        let mut v: Vec<f64> = m.iter().filter(|x| x.text_bytes >= r.image_page_bytes).map(|x| x.ratio).collect();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v.get(((v.len() as f64) * r.pct / 100.0) as usize).copied().unwrap_or(0.0)
    } else {
        0.0
    };
    m.iter()
        .zip(is_code)
        .map(|(x, &code)| {
            if x.text_bytes < r.image_page_bytes {
                return (vec!["image_page"], false);
            }
            let mut reasons = Vec::new();
            if r.runs > 0.0 && x.runs >= r.runs && x.tokens < r.max_tokens {
                reasons.push("padding");
            }
            if r.z_len > 0.0 && x.z_len > r.z_len {
                reasons.push("repetitive");
            }
            if r.pct > 0.0 && x.ratio < ratio_cut {
                reasons.push("repetitive_pct");
            }
            if r.toc_leaders > 0 && !code && x.toc_leaders >= r.toc_leaders {
                reasons.push("toc");
            }
            let junk = reasons.iter().any(|q| JUNK_REASONS.contains(q));
            (reasons, junk)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::prose;

    #[test]
    fn prose_share() {
        assert!(prose("He came as he was bidden, and sat down between Critias and me.") > 0.85);
        assert!(prose("Январь .......... -18,9 ........... -11,0") < 0.5);
        assert!(prose("atomic_long, 299, 492 atomic_ptrdiff_t, 299, 492 atomic_schar, 298, 491") < 0.1);
        assert!(prose("1287      0   3   4    0  10   0 1288      0   0   8") == 0.0);
        assert!(prose("[Чехов](https://ru.wikipedia.org/wiki/Чехов_(значения) \"Чехов\") родился в Таганроге") > 0.8);
        assert_eq!(prose("{{img:1}}"), 0.0);
    }
}
