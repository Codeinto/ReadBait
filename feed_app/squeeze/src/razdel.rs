//! Port of razdel (sentences and tokens for Russian), as Natasha's Segmenter uses it.
//! Offsets are in chars, like Python string indexes.

use crate::sokr;

pub const ENDINGS: &str = ".?!…";
pub const DASHES: &str = "‑–—−-";
const CLOSE_QUOTES: &str = "»”’";
const GENERIC_QUOTES: &str = "\"„'";
const QUOTES: &str = "«“‘»”’\"„'";
const CLOSE_BRACKETS: &str = ")]}";
const BRACKETS: &str = "([})]}";
const BULLET_CHARS: &str = "§абвгдеabcdef";
const BULLET_BOUNDS: &str = ".)";

pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}
pub fn is_digit(c: char) -> bool {
    c.is_numeric()
}
fn is_space(c: char) -> bool {
    c.is_whitespace()
}

/// Python `str.isalpha()`.
pub fn isalpha(s: &[char]) -> bool {
    !s.is_empty() && s.iter().all(|c| c.is_alphabetic())
}
/// Python `str.isdigit()`.
pub fn isdigit(s: &[char]) -> bool {
    !s.is_empty() && s.iter().all(|&c| is_digit(c))
}
fn cased(c: char) -> bool {
    c.is_lowercase() || c.is_uppercase()
}
/// Python `str.islower()`.
pub fn islower(s: &[char]) -> bool {
    s.iter().any(|&c| cased(c)) && !s.iter().any(|c| c.is_uppercase())
}
/// Python `str.isupper()`.
pub fn isupper(s: &[char]) -> bool {
    s.iter().any(|&c| cased(c)) && !s.iter().any(|c| c.is_lowercase())
}
pub fn lower(s: &[char]) -> String {
    s.iter().collect::<String>().to_lowercase()
}
fn in_set(s: &[char], set: &str) -> bool {
    // Python `s in "abc"`: substring test; our s is short
    let t: String = s.iter().collect();
    set.contains(t.as_str())
}

// ---------------------------------------------------------------- tokens

#[derive(Clone, Copy, PartialEq, Debug)]
enum AType {
    Ru,
    Lat,
    Int,
    Punct,
    Other,
}

fn tok_punct(c: char) -> bool {
    "\\/!#$%&*+,.:;<=>?@^_`|~№…".contains(c) || DASHES.contains(c) || QUOTES.contains(c) || BRACKETS.contains(c)
}
fn is_ru(c: char) -> bool {
    matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё')
}
fn is_lat(c: char) -> bool {
    c.is_ascii_alphabetic() || c == 'K' // Kelvin sign: re.I matches it as k
}

struct Atom {
    start: usize,
    stop: usize,
    t: AType,
    normal: String,
}

fn atoms(text: &[char]) -> Vec<Atom> {
    let mut out = Vec::new();
    let mut i = 0;
    let n = text.len();
    while i < n {
        let c = text[i];
        let start = i;
        let t = if is_ru(c) {
            while i < n && is_ru(text[i]) {
                i += 1;
            }
            AType::Ru
        } else if is_lat(c) {
            while i < n && is_lat(text[i]) {
                i += 1;
            }
            AType::Lat
        } else if is_decimal(c) {
            while i < n && is_decimal(text[i]) {
                i += 1;
            }
            AType::Int
        } else if tok_punct(c) {
            i += 1;
            AType::Punct
        } else if !is_space(c) {
            i += 1;
            AType::Other
        } else {
            i += 1;
            continue;
        };
        out.push(Atom { start, stop: i, t, normal: lower(&text[start..i]) });
    }
    out
}

/// Python `\d` (Unicode decimal digit).
fn is_decimal(c: char) -> bool {
    c.is_ascii_digit() || (!c.is_ascii() && c.is_numeric() && unicode_decimal(c))
}
fn unicode_decimal(c: char) -> bool {
    // decimal digits come in blocks of ten starting at ...0; other numerics (½, Ⅷ, ²) are not \d
    const ZEROS: &[u32] = &[
        0x660, 0x6F0, 0x7C0, 0x966, 0x9E6, 0xA66, 0xAE6, 0xB66, 0xBE6, 0xC66, 0xCE6, 0xD66, 0xDE6, 0xE50, 0xED0, 0xF20, 0x1040, 0x1090,
        0x17E0, 0x1810, 0x1946, 0x19D0, 0x1A80, 0x1A90, 0x1B50, 0x1BB0, 0x1C40, 0x1C50, 0xA620, 0xA8D0, 0xA900, 0xA9D0, 0xA9F0, 0xAA50,
        0xABF0, 0xFF10,
    ];
    let u = c as u32;
    ZEROS.iter().any(|&z| u >= z && u < z + 10)
}

fn atom_text<'a>(text: &'a [char], a: &Atom) -> &'a [char] {
    &text[a.start..a.stop]
}

fn smile(s: &[char]) -> bool {
    // ^[=:;]-?[)(]{1,3}$
    let mut i = 0;
    if s.first().is_none_or(|c| !"=:;".contains(*c)) {
        return false;
    }
    i += 1;
    if s.get(i) == Some(&'-') {
        i += 1;
    }
    let k = s[i..].iter().take_while(|c| "()".contains(**c)).count();
    (1..=3).contains(&k) && i + k == s.len()
}

/// Token join rules; `l`: atoms before the split (up to 3), `r`: from it (up to 3).
fn token_join(text: &[char], l: &[&Atom], delim: &[char], r: &[&Atom], buffer: &[char]) -> bool {
    if !delim.is_empty() {
        return false;
    }
    let l1 = l[l.len() - 1];
    let r1 = r[0];
    let left = atom_text(text, l1);
    let right = atom_text(text, r1);
    // Rule2112: dash, underscore, float, fraction
    let r2112 = |is_delim: &dyn Fn(&[char]) -> bool, rule: &dyn Fn(&Atom, &Atom) -> Option<bool>| -> Option<bool> {
        let (a, b) = if is_delim(left) {
            (l.len().checked_sub(2).map(|k| l[k]), Some(r1))
        } else if is_delim(right) {
            (Some(l1), r.get(1).copied())
        } else {
            return None;
        };
        let (Some(a), Some(b)) = (a, b) else { return None };
        rule(a, b)
    };
    let not_punct = |a: &Atom, b: &Atom| if a.t == AType::Punct || b.t == AType::Punct { None } else { Some(true) };
    let ints = |a: &Atom, b: &Atom| if a.t == AType::Int && b.t == AType::Int { Some(true) } else { None };
    let rules: [&dyn Fn() -> Option<bool>; 7] = [
        &|| r2112(&|d| in_set(d, DASHES), &not_punct),
        &|| r2112(&|d| d == ['_'], &not_punct),
        &|| r2112(&|d| in_set(d, ".,"), &ints),
        &|| r2112(&|d| in_set(d, "/\\"), &ints),
        &|| {
            // punct
            if l1.t != AType::Punct || r1.t != AType::Punct {
                return None;
            }
            let mut b: Vec<char> = buffer.to_vec();
            b.extend_from_slice(right);
            if smile(&b) {
                return Some(true);
            }
            if in_set(left, ENDINGS) && in_set(right, ENDINGS) {
                return Some(true);
            }
            let lr: String = left.iter().chain(right).collect();
            if lr == "--" || lr == "**" {
                return Some(true);
            }
            None
        },
        &|| {
            // other
            use AType::*;
            let (a, b) = (l1.t, r1.t);
            if a == Other && matches!(b, Other | Ru | Lat) {
                return Some(true);
            }
            if matches!(a, Other | Ru | Lat) && b == Other {
                return Some(true);
            }
            None
        },
        &|| if l1.normal == "yahoo" && right == ['!'] { Some(true) } else { None },
    ];
    for rule in rules {
        if let Some(j) = rule() {
            return j;
        }
    }
    false
}

/// razdel.tokenize: (start, stop) in chars.
pub fn tokenize(text: &[char]) -> Vec<(usize, usize)> {
    let a = atoms(text);
    let mut out = Vec::new();
    if a.is_empty() {
        return out;
    }
    let (mut bs, mut be) = (a[0].start, a[0].stop);
    for i in 1..a.len() {
        let l: Vec<&Atom> = a[i.saturating_sub(3)..i].iter().collect();
        let r: Vec<&Atom> = a[i..(i + 3).min(a.len())].iter().collect();
        let delim = &text[a[i - 1].stop..a[i].start];
        if token_join(text, &l, delim, &r, &text[bs..be]) {
            be = a[i].stop;
        } else {
            out.push((bs, be));
            (bs, be) = (a[i].start, a[i].stop);
        }
    }
    out.push((bs, be));
    out
}

// ---------------------------------------------------------------- sentences

#[derive(Clone, Copy, PartialEq)]
enum TClass {
    Letters,
    Digits,
    Sym,
}

fn tclass(c: char) -> Option<TClass> {
    if is_word(c) {
        Some(if is_decimal(c) { TClass::Digits } else { TClass::Letters })
    } else if is_space(c) {
        None
    } else {
        Some(TClass::Sym)
    }
}

/// `^\s*(TOKEN)`
fn first_token(s: &[char]) -> Option<&[char]> {
    let i = s.iter().position(|&c| !is_space(c))?;
    let k = tclass(s[i])?;
    if k == TClass::Sym {
        return Some(&s[i..i + 1]);
    }
    let j = s[i..].iter().position(|&c| tclass(c) != Some(k)).map_or(s.len(), |p| i + p);
    Some(&s[i..j])
}

/// `(TOKEN)\s*$`
fn last_token(s: &[char]) -> Option<&[char]> {
    let end = s.iter().rposition(|&c| !is_space(c))? + 1;
    let k = tclass(s[end - 1])?;
    if k == TClass::Sym {
        return Some(&s[end - 1..end]);
    }
    let st = s[..end].iter().rposition(|&c| tclass(c) != Some(k)).map_or(0, |p| p + 1);
    Some(&s[st..end])
}

/// `([^\W\d]+|\d+)` search
fn first_word(s: &[char]) -> Option<&[char]> {
    let i = s.iter().position(|&c| is_word(c))?;
    let k = tclass(s[i])?;
    let j = s[i..].iter().position(|&c| tclass(c) != Some(k)).map_or(s.len(), |p| i + p);
    Some(&s[i..j])
}

/// All TOKEN matches.
fn tokens_all(s: &[char]) -> Vec<&[char]> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        match tclass(s[i]) {
            None => i += 1,
            Some(TClass::Sym) => {
                out.push(&s[i..i + 1]);
                i += 1;
            }
            Some(k) => {
                let j = s[i..].iter().position(|&c| tclass(c) != Some(k)).map_or(s.len(), |p| i + p);
                out.push(&s[i..j]);
                i = j;
            }
        }
    }
    out
}

/// `(\w)\s*\.\s*(\w)\s*$`
fn pair_sokr(s: &[char]) -> Option<(char, char)> {
    let mut i = s.len();
    while i > 0 && is_space(s[i - 1]) {
        i -= 1;
    }
    if i == 0 || !is_word(s[i - 1]) {
        return None;
    }
    let b = s[i - 1];
    i -= 1;
    while i > 0 && is_space(s[i - 1]) {
        i -= 1;
    }
    if i == 0 || s[i - 1] != '.' {
        return None;
    }
    i -= 1;
    while i > 0 && is_space(s[i - 1]) {
        i -= 1;
    }
    if i == 0 || !is_word(s[i - 1]) {
        return None;
    }
    Some((s[i - 1], b))
}

fn smile_prefix(s: &[char]) -> bool {
    let i = s.iter().position(|&c| !is_space(c)).unwrap_or(s.len());
    let s = &s[i..];
    if s.first().is_none_or(|c| !"=:;".contains(*c)) {
        return false;
    }
    let mut j = 1;
    if s.get(j) == Some(&'-') {
        j += 1;
    }
    s.get(j).is_some_and(|c| "()".contains(*c))
}

fn is_lower_alpha(t: &[char]) -> bool {
    isalpha(t) && islower(t)
}

fn delimiters() -> String {
    format!("{ENDINGS};{GENERIC_QUOTES}{CLOSE_QUOTES}{CLOSE_BRACKETS}")
}

struct SentSplit<'a> {
    left: &'a [char],
    delim: &'a [char],
    right: &'a [char],
    buffer: &'a [char],
}

fn sokr_has(list: &[&str], s: &str) -> bool {
    list.binary_search(&s).is_ok()
}
fn pair_has(list: &[(&str, &str)], a: &str, b: &str) -> bool {
    list.iter().any(|(x, y)| *x == a && *y == b)
}

fn is_sokr(t: &[char]) -> bool {
    if isdigit(t) {
        return true;
    }
    if !isalpha(t) {
        return true;
    }
    islower(t)
}

fn is_bullet(t: &[char]) -> bool {
    if isdigit(t) || in_set(t, BULLET_BOUNDS) {
        return true;
    }
    let l: Vec<char> = lower(t).chars().collect();
    if l.len() == 1 && BULLET_CHARS.contains(l[0]) {
        return true;
    }
    !t.is_empty() && t.iter().all(|c| "IVXML".contains(*c))
}

fn sent_join(s: &SentSplit) -> bool {
    let lt = last_token(s.left);
    let rt = first_token(s.right);
    let delim: String = s.delim.iter().collect();
    let dot = delim == ".";
    let rules: [&dyn Fn() -> Option<bool>; 11] = [
        // empty_side
        &|| if lt.is_none() || rt.is_none() { Some(true) } else { None },
        // no_space_prefix
        &|| if !s.right.first().is_some_and(|&c| is_space(c)) { Some(true) } else { None },
        // lower_right
        &|| if is_lower_alpha(rt?) { Some(true) } else { None },
        // delimiter_right
        &|| {
            let r = rt?;
            if in_set(r, GENERIC_QUOTES) {
                return None;
            }
            if in_set(r, &delimiters()) {
                return Some(true);
            }
            if smile_prefix(s.right) {
                return Some(true);
            }
            None
        },
        // sokr_left
        &|| {
            if !dot {
                return None;
            }
            let r = rt?;
            if let Some((a, b)) = pair_sokr(s.left) {
                let (a, b) = (a.to_lowercase().collect::<String>(), b.to_lowercase().collect::<String>());
                if pair_has(sokr::HEAD_PAIR_SOKRS, &a, &b) {
                    return Some(true);
                }
                if pair_has(sokr::PAIR_SOKRS, &a, &b) {
                    return if is_sokr(r) { Some(true) } else { None };
                }
            }
            let l = lower(lt?);
            if sokr_has(sokr::HEAD_SOKRS, &l) {
                return Some(true);
            }
            if sokr_has(sokr::SOKRS, &l) && is_sokr(r) {
                return Some(true);
            }
            None
        },
        // inside_pair_sokr
        &|| {
            if !dot {
                return None;
            }
            if pair_has(sokr::PAIR_SOKRS, &lower(lt?), &lower(rt?)) { Some(true) } else { None }
        },
        // initials_left
        &|| {
            if !dot {
                return None;
            }
            let l = lt?;
            if isupper(l) && l.len() == 1 {
                return Some(true);
            }
            if sokr_has(sokr::INITIALS, &lower(l)) { Some(true) } else { None }
        },
        // list_item
        &|| {
            if !BULLET_BOUNDS.contains(delim.as_str()) {
                return None;
            }
            if s.buffer.len() > 20 {
                return None;
            }
            if tokens_all(s.buffer).iter().all(|t| is_bullet(t)) { Some(true) } else { None }
        },
        // close_quote
        &|| {
            if !QUOTES.contains(delim.as_str()) {
                return None;
            }
            let close_bound = || if lt.is_some_and(|l| in_set(l, ENDINGS)) { None } else { Some(true) };
            if CLOSE_QUOTES.contains(delim.as_str()) {
                return close_bound();
            }
            if GENERIC_QUOTES.contains(delim.as_str()) {
                if !s.left.last().is_some_and(|&c| is_space(c)) {
                    return close_bound();
                }
                return Some(true);
            }
            None
        },
        // close_bracket
        &|| {
            if CLOSE_BRACKETS.contains(delim.as_str()) {
                if lt.is_some_and(|l| in_set(l, ENDINGS)) { None } else { Some(true) }
            } else {
                None
            }
        },
        // dash_right
        &|| {
            if !in_set(rt?, DASHES) {
                return None;
            }
            let w = first_word(s.right)?;
            if is_lower_alpha(w) { Some(true) } else { None }
        },
    ];
    for rule in rules {
        if let Some(j) = rule() {
            return j;
        }
    }
    false
}

/// razdel.sentenize: (start, stop) in chars, stripped.
pub fn sentenize(text: &[char]) -> Vec<(usize, usize)> {
    let delims = delimiters();
    // parts between delimiter matches
    let mut matches: Vec<(usize, usize)> = Vec::new();
    let mut i = 0;
    while i < text.len() {
        let c = text[i];
        if "=:;".contains(c) {
            let mut j = i + 1;
            if text.get(j) == Some(&'-') {
                j += 1;
            }
            let k = text[j.min(text.len())..].iter().take(3).take_while(|c| "()".contains(**c)).count();
            if k > 0 {
                matches.push((i, j + k));
                i = j + k;
                continue;
            }
        }
        if delims.contains(c) {
            matches.push((i, i + 1));
        }
        i += 1;
    }
    // segment: chunks as (start, stop) of the joined text
    let mut chunks: Vec<(usize, usize)> = Vec::new();
    let mut buf_start = 0;
    let mut prev = 0;
    for &(ms, me) in &matches {
        // part before: text[prev..ms]; at this point buffer = text[buf_start..ms]
        let left = &text[ms.saturating_sub(10)..ms];
        let right = &text[me..(me + 10).min(text.len())];
        let split = SentSplit { left, delim: &text[ms..me], right, buffer: &text[buf_start..ms] };
        if !sent_join(&split) {
            chunks.push((buf_start, me));
            buf_start = me;
        }
        prev = me;
    }
    let _ = prev;
    chunks.push((buf_start, text.len()));
    // strip and locate (find_substrings: the chunk is found from the previous end)
    let mut out = Vec::new();
    let mut offset = 0;
    for (a, b) in chunks {
        let s = &text[a..b];
        let st = s.iter().position(|&c| !is_space(c)).unwrap_or(s.len());
        let en = s.iter().rposition(|&c| !is_space(c)).map_or(st, |p| p + 1);
        let (a2, b2) = (a + st, a + en.max(st));
        let start = if a2 >= offset { a2 } else { offset };
        let stop = start + (b2 - a2);
        out.push((start, stop));
        offset = stop;
    }
    out
}

/// Natasha `Doc.segment`: sentences with their tokens (tokens of the whole text,
/// enveloped by sentence spans).
pub fn segment(text: &[char]) -> Vec<Vec<(usize, usize)>> {
    if text.is_empty() {
        return Vec::new();
    }
    let toks = tokenize(text);
    let sents = sentenize(text);
    let mut out = Vec::new();
    let mut index = 0;
    for (ss, se) in sents {
        let mut chunk = Vec::new();
        while index < toks.len() {
            let t = toks[index];
            index += 1;
            if t.0 < ss {
                continue;
            } else if t.1 <= se {
                chunk.push(t);
            } else {
                index -= 1;
                break;
            }
        }
        out.push(chunk);
    }
    out
}
