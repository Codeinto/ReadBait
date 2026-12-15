//! Shared post-processing for every converter's raw output.
//!
//! Input: raw Markdown-ish text where PDF pages are separated by '\x0C' (form feed).
//! Output: cleaned Markdown (NFC, LF) with running headers/footers and page numbers
//! removed, hyphenated line breaks joined, visual lines reflowed into paragraphs.

use regex::Regex;
use std::collections::HashMap;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

static TOKEN: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\{\{img:\d{6}\}\}$").unwrap());
static PAGE_NUM: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?:page\s+|стр\.?\s*|с\.\s*)?[-–—\s]*(?:\d{1,4}|[ivxlcdm]{1,7})[-–—\s]*(?:(?:of|из|/)\s*\d{1,4})?$")
        .unwrap()
});
static DIGITS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\d+").unwrap());
static HYPHEN_BREAK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(\p{L}+)[-\u{00AD}\u{2010}]\n[ \t]*(\p{Ll}\p{L}*)").unwrap());
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\p{L}+(?:-\p{L}+)*").unwrap());
static MULTI_BLANK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\n{3,}").unwrap());

#[derive(Default, Debug, Clone, Copy)]
pub struct CleanStats {
    pub pages: usize,
    pub header_footer_lines_removed: usize,
    pub page_numbers_removed: usize,
    pub hyphens_joined: usize,
}

fn norm_key(line: &str) -> String {
    DIGITS.replace_all(line.trim(), "#").to_lowercase()
}

fn is_special(line: &str) -> bool {
    let t = line.trim_start();
    t.starts_with('#')
        || t.starts_with('|')
        || t.starts_with("```")
        || t.starts_with("- ")
        || t.starts_with("* ")
        || t.starts_with("> ")
        || TOKEN.is_match(t.trim_end())
        || t.chars().next().is_some_and(|c| c.is_ascii_digit()) && t.contains(". ") && t.find(". ").unwrap() <= 3
}

/// Number of lines at the top/bottom of a page that are header/footer candidates.
const EDGE: usize = 3;

pub fn clean(raw: &str) -> (String, CleanStats) {
    let mut st = CleanStats::default();
    let text: String = raw.replace("\r\n", "\n").replace('\r', "\n").nfc().collect();
    let text = fix_chars(&text);
    let pages: Vec<Vec<String>> = text
        .split('\x0C')
        .map(|p| p.lines().map(|l| l.trim_end().to_string()).collect())
        .collect();
    st.pages = pages.len();

    // 1) repeated header/footer lines across pages
    let mut counts: HashMap<String, usize> = HashMap::new();
    if pages.len() >= 4 {
        for p in &pages {
            let idx: Vec<usize> = p.iter().enumerate().filter(|(_, l)| !l.trim().is_empty()).map(|(i, _)| i).collect();
            let mut seen = std::collections::HashSet::new();
            for &i in idx.iter().take(EDGE).chain(idx.iter().rev().take(EDGE)) {
                let k = norm_key(&p[i]);
                if k.len() >= 2 && k.chars().count() <= 120 && !TOKEN.is_match(p[i].trim()) && seen.insert(k.clone()) {
                    *counts.entry(k).or_default() += 1;
                }
            }
        }
    }
    let thresh = ((pages.len() as f64) * 0.3).ceil().max(3.0) as usize;
    let mut out_pages: Vec<Vec<String>> = Vec::with_capacity(pages.len());
    for p in pages {
        let idx: Vec<usize> = p.iter().enumerate().filter(|(_, l)| !l.trim().is_empty()).map(|(i, _)| i).collect();
        let edge: std::collections::HashSet<usize> =
            idx.iter().take(EDGE).chain(idx.iter().rev().take(EDGE)).copied().collect();
        let mut keep = Vec::with_capacity(p.len());
        for (i, l) in p.into_iter().enumerate() {
            if edge.contains(&i) {
                let t = l.trim().trim_matches(|c| c == '*' || c == '_' || c == '#').trim();
                if PAGE_NUM.is_match(t) && !t.is_empty() {
                    st.page_numbers_removed += 1;
                    continue;
                }
                if counts.get(&norm_key(&l)).copied().unwrap_or(0) >= thresh {
                    st.header_footer_lines_removed += 1;
                    continue;
                }
            }
            keep.push(l);
        }
        out_pages.push(keep);
    }

    // 2) join pages; a paragraph may continue across the page break
    let mut joined = String::with_capacity(text.len());
    for (i, p) in out_pages.iter().enumerate() {
        let body = p.join("\n");
        let body = body.trim_matches('\n');
        if body.is_empty() {
            continue;
        }
        if i > 0 && !joined.is_empty() {
            let prev_last = joined.trim_end().chars().last().unwrap_or('.');
            let next_first = body.trim_start().chars().next().unwrap_or('A');
            // continuation: previous page ends mid-sentence and next starts lowercase
            if (prev_last.is_alphabetic() || prev_last == ',' || prev_last == '-') && next_first.is_lowercase() {
                while joined.ends_with('\n') {
                    joined.pop();
                }
                joined.push('\n');
            } else {
                joined.push_str("\n\n");
            }
        }
        joined.push_str(body);
    }

    // 3) hyphenated line breaks
    let before = joined.len();
    let mut n = 0usize;
    // keep the hyphen when the hyphenated form is more frequent elsewhere in the document
    let mut freq: HashMap<String, usize> = HashMap::new();
    for m in WORD.find_iter(&joined) {
        *freq.entry(m.as_str().to_lowercase()).or_default() += 1;
    }
    let joined = HYPHEN_BREAK
        .replace_all(&joined, |c: &regex::Captures| {
            n += 1;
            let solid = format!("{}{}", &c[1], &c[2]);
            let hyph = format!("{}-{}", &c[1], &c[2]);
            let fs = freq.get(&solid.to_lowercase()).copied().unwrap_or(0);
            let fh = freq.get(&hyph.to_lowercase()).copied().unwrap_or(0);
            if fh > fs { hyph } else { solid }
        })
        .into_owned();
    st.hyphens_joined = n;
    let _ = before;

    // 4) reflow visual lines into paragraphs (outside code fences / tables / lists)
    let reflowed = reflow(&joined);
    let out = MULTI_BLANK.replace_all(&reflowed, "\n\n").trim().to_string() + "\n";
    (out, st)
}

fn fix_chars(s: &str) -> String {
    let mut o = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{FB00}' => o.push_str("ff"),
            '\u{FB01}' => o.push_str("fi"),
            '\u{FB02}' => o.push_str("fl"),
            '\u{FB03}' => o.push_str("ffi"),
            '\u{FB04}' => o.push_str("ffl"),
            '\u{FB05}' | '\u{FB06}' => o.push_str("st"),
            '\u{00AD}' => o.push('\u{00AD}'), // handled by hyphen regex, removed below
            '\u{0000}'..='\u{0008}' | '\u{000B}' | '\u{000E}'..='\u{001F}' | '\u{FEFF}' => {}
            '\u{00A0}' => o.push(' '),
            _ => o.push(c),
        }
    }
    o
}

fn reflow(s: &str) -> String {
    let lines: Vec<&str> = s.lines().collect();
    // typical line length of plain lines, to detect short paragraph-ending lines
    let mut lens: Vec<usize> = lines
        .iter()
        .filter(|l| !l.trim().is_empty() && !is_special(l))
        .map(|l| l.chars().count())
        .collect();
    lens.sort_unstable();
    let typical = if lens.is_empty() { 80 } else { lens[lens.len() * 3 / 4] };
    let mut out = String::with_capacity(s.len());
    let mut in_code = false;
    let mut cur = String::new();
    let flush = |cur: &mut String, out: &mut String| {
        if !cur.is_empty() {
            out.push_str(cur.trim_end());
            out.push_str("\n\n");
            cur.clear();
        }
    };
    for l in lines {
        let t = l.trim_end();
        if t.trim_start().starts_with("```") {
            flush(&mut cur, &mut out);
            in_code = !in_code;
            out.push_str(t);
            out.push('\n');
            if !in_code {
                out.push('\n');
            }
            continue;
        }
        if in_code {
            out.push_str(t);
            out.push('\n');
            continue;
        }
        if t.trim().is_empty() {
            flush(&mut cur, &mut out);
            continue;
        }
        if is_special(t) {
            flush(&mut cur, &mut out);
            out.push_str(t);
            // keep table rows and list items contiguous
            let tt = t.trim_start();
            if tt.starts_with('|') || tt.starts_with("- ") || tt.starts_with("* ") {
                out.push('\n');
            } else {
                out.push_str("\n\n");
            }
            continue;
        }
        if cur.is_empty() {
            cur.push_str(t.trim());
        } else {
            cur.push(' ');
            cur.push_str(t.trim());
        }
        let last = t.chars().last().unwrap_or(' ');
        let short = t.chars().count() * 10 < typical * 7;
        if short && matches!(last, '.' | '!' | '?' | ':' | '»' | '"' | '”' | ')') {
            flush(&mut cur, &mut out);
        }
    }
    flush(&mut cur, &mut out);
    out.replace('\u{00AD}', "")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn basic() {
        let mut raw = String::new();
        let w = ["alpha", "beta", "gamma", "delta", "eps", "zeta"];
        for i in 1..=6 {
            let x = w[i - 1];
            raw.push_str(&format!("Journal of Things, Vol 3\nSome {x} text that conti-\nnues here and {x} ends.\nMore {x} body.\n{i}\n\x0C"));
        }
        let (o, st) = clean(&raw);
        assert!(!o.contains("Journal"), "{o}");
        assert!(o.contains("continues"));
        assert_eq!(st.page_numbers_removed, 6);
    }
}
