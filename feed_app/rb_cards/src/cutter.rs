//! Own single-pass cutter with a hard minimum and a hard maximum.
//!
//! Sizes are counted in chars on trimmed cards. Candidate cut points carry a
//! level (higher = better):
//!   6 before a Markdown heading line, 5 paragraph break (blank line),
//!   4 single newline, 3 sentence end, 1 word (fallback), 0 hard char cut.
//! Forced cuts (layer changes) are handled by the caller: `cut_segment` is
//! called once per segment.

use unicode_segmentation::UnicodeSegmentation;

pub const LEVEL_NAMES: [&str; 7] = ["char", "word", "-", "sentence", "newline", "paragraph", "heading"];
/// names written to cards.json (`cut_level` / `end_level`)
pub const CUT_NAMES: [&str; 7] = ["char", "word", "-", "sentence", "line", "paragraph", "heading"];

pub struct Cutter<'a> {
    text: &'a str,
    /// cum[i] = number of chars before byte i (valid at char boundaries)
    cum: Vec<u32>,
    /// sorted candidate boundaries: (byte offset where the next card starts, level)
    bounds: Vec<(usize, u8)>,
}

pub struct Piece {
    pub start: usize,
    pub end: usize,
    /// level of the cut that ended this piece (None = end of segment)
    pub cut_level: Option<u8>,
    /// the cut that ended this piece came from the tail re-split
    pub rebalanced: bool,
}

fn is_ws(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r')
}

impl<'a> Cutter<'a> {
    pub fn new(text: &'a str, is_code: bool, max: usize) -> Self {
        let bytes = text.as_bytes();
        let mut cum = vec![0u32; text.len() + 1];
        let mut n = 0u32;
        for (i, &b) in bytes.iter().enumerate() {
            cum[i] = n;
            if (b & 0xC0) != 0x80 {
                n += 1;
            }
        }
        cum[text.len()] = n;

        // fenced blocks (markdown only): ranges [start, end) of the whole fence
        let mut fences: Vec<(usize, usize)> = Vec::new();
        let mut lines: Vec<(usize, usize)> = Vec::new(); // (line start, line end excl. \n)
        {
            let mut pos = 0;
            let mut open: Option<usize> = None;
            for line in text.split_inclusive('\n') {
                let body = line.trim_end_matches(['\n', '\r']);
                lines.push((pos, pos + body.len()));
                let t = body.trim_start();
                if !is_code && (t.starts_with("```") || t.starts_with("~~~")) {
                    match open {
                        None => open = Some(pos),
                        Some(s) => {
                            fences.push((s, pos + line.len()));
                            open = None;
                        }
                    }
                }
                pos += line.len();
            }
            if let Some(s) = open {
                fences.push((s, text.len()));
            }
        }
        let fence_at = |b: usize| -> Option<(usize, usize)> {
            let i = fences.partition_point(|f| f.1 <= b);
            fences.get(i).copied().filter(|f| f.0 < b)
        };
        let fence_big = |f: (usize, usize)| (cum[f.1] - cum[f.0]) as usize > max;

        let mut bounds: Vec<(usize, u8)> = Vec::new();
        // line-based levels
        for w in lines.windows(2) {
            let (prev, cur) = (w[0], w[1]);
            let b = cur.0;
            let blank_cur = text[cur.0..cur.1].trim().is_empty();
            if blank_cur {
                continue; // boundary is placed at the next non-blank line
            }
            // was there a blank line just before?
            let mut level = 4u8;
            if text[prev.0..prev.1].trim().is_empty() {
                level = 5;
            }
            let line = &text[cur.0..cur.1];
            if !is_code && line.starts_with('#') {
                let h = line.bytes().take_while(|&c| c == b'#').count();
                if h <= 6 && line[h..].starts_with([' ', '\t']) {
                    level = 6;
                }
            }
            if let Some(f) = fence_at(b) {
                if b != f.0 {
                    if fence_big(f) { level = 4 } else { continue }
                }
            }
            bounds.push((b, level));
        }
        // sentence ends (prose only)
        if !is_code {
            for (b, _) in text.split_sentence_bound_indices() {
                if b == 0 || !is_ws(bytes[b - 1]) {
                    continue; // only cut where whitespace precedes
                }
                if fence_at(b).is_some() {
                    continue;
                }
                bounds.push((b, 3));
            }
        }
        bounds.sort_unstable_by(|a, b| a.0.cmp(&b.0).then(b.1.cmp(&a.1)));
        bounds.dedup_by_key(|x| x.0); // keep highest level per offset
        Cutter { text, cum, bounds }
    }

    fn chars(&self, s: usize, e: usize) -> usize {
        (self.cum[e] - self.cum[s]) as usize
    }
    fn trim_end(&self, s: usize, mut e: usize) -> usize {
        let b = self.text.as_bytes();
        while e > s && is_ws(b[e - 1]) {
            e -= 1;
        }
        e
    }
    fn skip_ws(&self, mut p: usize, e: usize) -> usize {
        let b = self.text.as_bytes();
        while p < e && is_ws(b[p]) {
            p += 1;
        }
        p
    }
    /// byte offset of the char `n` chars after `p` (clamped to `e`)
    fn advance(&self, p: usize, n: usize, e: usize) -> usize {
        match self.text[p..e].char_indices().nth(n) {
            Some((i, _)) => p + i,
            None => e,
        }
    }
    /// best word/char cut so that the piece p..cut is <= `limit` chars and,
    /// if possible, >= `floor` chars. Returns (cut, level).
    fn word_cut(&self, p: usize, e: usize, floor: usize, limit: usize) -> (usize, u8) {
        let hi = self.advance(p, limit, e);
        let lo = self.advance(p, floor.min(limit), e);
        let b = self.text.as_bytes();
        let mut i = hi;
        while i > lo {
            if is_ws(b[i - 1]) && i < e && !is_ws(b[i]) && !self.inside_img(i) {
                return (i, 1);
            }
            i -= 1;
        }
        (hi, 0)
    }
    fn inside_img(&self, i: usize) -> bool {
        let mut a = i.saturating_sub(32);
        while !self.text.is_char_boundary(a) {
            a -= 1;
        }
        let before = &self.text[a..i];
        match before.rfind("{{img:") {
            Some(a) => !before[a..].contains("}}"),
            None => false,
        }
    }

    /// Cut one segment [s, e) into pieces with MIN..=MAX chars.
    pub fn cut_segment(&self, s: usize, e: usize, min: usize, max: usize, target: usize) -> Vec<Piece> {
        let mut out: Vec<Piece> = Vec::new();
        let e = self.trim_end(s, e);
        let mut p = self.skip_ws(s, e);
        while p < e {
            if self.chars(p, e) <= max {
                out.push(Piece { start: p, end: e, cut_level: None, rebalanced: false });
                break;
            }
            // candidate boundaries after p
            let mut i = self.bounds.partition_point(|x| x.0 <= p);
            let mut best: Option<(usize, u8, usize)> = None;
            while i < self.bounds.len() && self.bounds[i].0 < e {
                let (b, lv) = self.bounds[i];
                let te = self.trim_end(p, b);
                let n = self.chars(p, te);
                if n > max {
                    break;
                }
                if n >= min {
                    let better = match best {
                        None => true,
                        Some((_, bl, _)) if lv != bl => lv > bl,
                        // tie: nearest the target if one is set, else the latest
                        Some((_, _, bn)) => target == 0 || n.abs_diff(target) <= bn.abs_diff(target),
                    };
                    if better {
                        best = Some((b, lv, n));
                    }
                }
                i += 1;
            }
            let (cut, lv) = best.map(|(b, l, _)| (b, l)).unwrap_or_else(|| self.word_cut(p, e, min, max));
            let end = self.trim_end(p, cut);
            out.push(Piece { start: p, end, cut_level: Some(lv), rebalanced: false });
            p = self.skip_ws(cut, e);
        }
        // tail rebalance
        let k = out.len();
        if k >= 2 && self.chars(out[k - 1].start, out[k - 1].end) < min {
            let (a, z) = (out[k - 2].start, out[k - 1].end);
            out.truncate(k - 2);
            let total = self.chars(a, z);
            if total < 2 * min {
                out.push(Piece { start: a, end: z, cut_level: None, rebalanced: false });
            } else {
                let mid = self.cum[a] as usize + total / 2;
                let lo = self.bounds.partition_point(|x| x.0 <= a);
                let mut best: Option<(usize, u8, usize)> = None; // (b, level, distance to middle)
                for &(b, lv) in self.bounds[lo..].iter().take_while(|x| x.0 < z) {
                    let left = self.chars(a, self.trim_end(a, b));
                    let right = self.chars(self.skip_ws(b, z), z);
                    if left < min || right < min {
                        continue;
                    }
                    let d = (self.cum[b] as usize).abs_diff(mid);
                    if best.is_none_or(|(_, bl, bd)| lv > bl || (lv == bl && d < bd)) {
                        best = Some((b, lv, d));
                    }
                }
                let (cut, lv) = match best {
                    Some((b, lv, _)) => (b, lv),
                    None => self.word_cut(a, z, min, total - min),
                };
                out.push(Piece { start: a, end: self.trim_end(a, cut), cut_level: Some(lv), rebalanced: true });
                out.push(Piece { start: self.skip_ws(cut, z), end: z, cut_level: None, rebalanced: false });
            }
        }
        out
    }
}
