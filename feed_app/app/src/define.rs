//! Tap on a word: what it means, from the texts themselves (no dictionary, no model).
//!
//! 1. Definition by the author: a sentence of the same source where the word is
//!    introduced ("X — это…", "так называемый X", "X is a…", "called X", "X (…)").
//! 2. Otherwise the first mention in the source, if it is not on this card.
//! 3. Up to two sentences with the word from other sources of the library.
//!
//! Word forms are matched by a crude stem (the ending cut off), so «ссыльнокаторжными»
//! finds «ссыльнокаторжный». The search runs in a thread; texts come from store.rs
//! (one copy for the whole app), their lowercase copy lives only during a search.

use std::sync::mpsc::{Receiver, channel};

pub struct Found {
    pub text: String,
    pub before: bool, // earlier in the source than the card being read
}

pub struct Other {
    pub title: String,
    pub text: String,
}

pub struct Answer {
    pub def: Option<Found>,   // the author introduces the word here
    pub first: Option<Found>, // first mention, when there is no definition
    pub others: Vec<Other>,
}

pub struct Lookup {
    rx: Receiver<Answer>,
}

impl Lookup {
    pub fn poll(&self) -> Option<Answer> {
        self.rx.try_recv().ok()
    }
}

/// `sources`: (title, text file) of every source; `src`: the card's source;
/// `card`: byte range of the card in that source's text.
pub fn start(word: &str, sources: Vec<(String, String)>, src: usize, card: (usize, usize)) -> Lookup {
    let (tx, rx) = channel();
    let word = word.to_owned();
    std::thread::spawn(move || {
        let _ = tx.send(find(&word, &sources, src, card));
    });
    Lookup { rx }
}

fn lower_same_len(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let mut l = c.to_lowercase();
        match (l.next(), l.next()) {
            (Some(x), None) if x.len_utf8() == c.len_utf8() => out.push(x),
            _ => out.push(c),
        }
    }
    out
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric()
}

/// Lowercase stem: the word without its ending.
pub fn stem(word: &str) -> String {
    let w: Vec<char> = word.to_lowercase().chars().collect();
    let n = w.len();
    let cyr = w.iter().any(|c| ('а'..='я').contains(c) || *c == 'ё');
    let cut = if cyr {
        match n {
            0..=4 => 0,
            5 => 1,
            6..=7 => 2,
            _ => 3,
        }
    } else {
        let s: String = w.iter().collect();
        let mut cut = 0;
        for (suf, min_rest) in [("ies", 3), ("ing", 4), ("ed", 4), ("es", 4), ("ly", 4), ("s", 4)] {
            if s.ends_with(suf) && n - suf.len() >= min_rest {
                cut = suf.len();
                break;
            }
        }
        cut
    };
    w[..n - cut].iter().collect()
}

/// Every occurrence of the stem at a word start whose ending is at most 6 letters:
/// (start, end) of the whole word form.
fn hits(low: &str, stem: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(k) = low[from..].find(stem) {
        let a = from + k;
        from = a + stem.len();
        if low[..a].chars().next_back().is_some_and(is_word_char) {
            continue;
        }
        let rest = &low[a + stem.len()..];
        let tail: usize = rest.chars().take_while(|c| is_word_char(*c)).map(char::len_utf8).sum();
        if rest[..tail].chars().count() > 6 {
            continue;
        }
        out.push((a, a + stem.len() + tail));
        if out.len() >= 400 {
            break;
        }
    }
    out
}

/// The sentence around byte `a`: from the previous end mark or line break to the next one.
fn sentence(s: &str, a: usize, b: usize) -> (usize, usize) {
    let is_end = |c: char| matches!(c, '.' | '!' | '?' | '\n' | '…');
    let mut st = a;
    for (i, c) in s[..a].char_indices().rev() {
        if is_end(c) && !abbrev(&s[..i]) {
            break;
        }
        st = i;
        if a - i > 500 {
            // too long: start at the next word instead of mid-word
            st = s[i..a].find(char::is_whitespace).map_or(i, |k| i + k + 1);
            break;
        }
    }
    let mut en = b;
    for (i, c) in s[b..].char_indices() {
        en = b + i + c.len_utf8();
        if is_end(c) && !abbrev(&s[..b + i]) {
            break;
        }
        if i > 500 {
            en = s[b..en].rfind(char::is_whitespace).map_or(en, |k| b + k);
            break;
        }
    }
    (st, en)
}

/// "т. е", "e.g", "Mr", initials: a dot after one or two letters is not a sentence end.
fn abbrev(before: &str) -> bool {
    let w: String = before.chars().rev().take_while(|c| c.is_alphabetic()).collect();
    let n = w.chars().count();
    (1..=2).contains(&n) && before.chars().rev().nth(n).is_none_or(|c| !c.is_alphanumeric())
}

/// Markdown and placeholders out, spaces collapsed.
fn clean(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    // [text](url) → text
    while let Some(i) = rest.find('[') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(j) = after.find("](")
            && let Some(k) = after[j + 2..].find(')')
        {
            out.push_str(&after[..j]);
            rest = &after[j + 2 + k + 1..];
        } else {
            out.push('[');
            rest = after;
        }
    }
    out.push_str(rest);
    let mut s2 = String::with_capacity(out.len());
    let mut rest = out.as_str();
    while let Some(i) = rest.find("{{img:") {
        s2.push_str(&rest[..i]);
        rest = rest[i..].find("}}").map_or("", |j| &rest[i + j + 2..]);
    }
    s2.push_str(rest);
    let s2: String = s2.chars().filter(|c| !matches!(c, '*' | '_' | '#' | '`' | '\\')).collect();
    s2.split_whitespace().collect::<Vec<_>>().join(" ").trim_start_matches(['>', '-', '—', ' ', '|']).to_owned()
}

/// How strongly the sentence introduces the word (0 = it just uses it).
fn def_score(low_sent: &str, wa: usize, wb: usize) -> i32 {
    let before = low_sent[..wa].trim_end();
    let after = low_sent[wb..].trim_start();
    let words_before = before.split_whitespace().count();
    let starts = |p: &[&str]| p.iter().any(|x| after.starts_with(x));
    let ends = |p: &[&str]| p.iter().any(|x| before.ends_with(x));
    let mut sc = 0;
    if starts(&["— это", "- это", "– это", "это —", "is a ", "is an ", "are the ", "refers to", "means ", "denotes", "is defined", "is called"]) {
        sc += 5;
    }
    if starts(&["называется", "означает", "является", "есть ", "понимается", "is the "]) && words_before <= 4 {
        sc += 4;
    }
    if starts(&["—", "–"]) && words_before <= 2 {
        sc += 3;
    }
    if ends(&["называется", "называют", "называемый", "называемая", "называемое", "называемые", "называемых", "называемым", "именуемый", "термин", "понятие", "called", "known as", "termed", "the term", "we call", "define", "defined"]) {
        sc += 4;
    }
    if ends(&["под"]) && after.contains("понима") {
        sc += 4;
    }
    if ends(&["by"]) && after.starts_with("we mean") {
        sc += 4;
    }
    if starts(&[", то есть", ", т. е", ", т.е", ", i.e", ", that is", ", which is", ", который есть"]) {
        sc += 3;
    }
    if after.starts_with('(') && !after[1..].starts_with(|c: char| c.is_ascii_digit()) {
        sc += 2;
    }
    if after.starts_with(", or ") || after.starts_with(", или ") {
        sc += 2;
    }
    sc
}

fn find(word: &str, sources: &[(String, String)], src: usize, card: (usize, usize)) -> Answer {
    let mut ans = Answer { def: None, first: None, others: Vec::new() };
    let st = stem(word);
    if st.chars().count() < 3 {
        return ans;
    }
    let pick = |path: &str, card: Option<(usize, usize)>| -> (Option<Found>, Option<Found>) {
        let t = crate::store::text(path);
        let s: &str = &t;
        let low = &lower_same_len(s);
        let hs = hits(low, &st);
        let mut best: Option<(i32, usize, usize, usize)> = None; // score, sentence a, b, hit
        let mut seen = std::collections::HashSet::new();
        for &(a, b) in &hs {
            let (sa, sb) = sentence(s, a, b);
            if !seen.insert(sa) {
                continue;
            }
            let mut sc = def_score(&low[sa..sb], a - sa, b - sa);
            if sc < 3 {
                continue;
            }
            let inside = card.is_some_and(|(c0, c1)| sa >= c0 && sa < c1);
            if inside {
                continue; // the reader sees it already
            }
            if card.is_some_and(|(c0, _)| sa < c0) {
                sc += 1;
            }
            if best.is_none_or(|x| sc > x.0) {
                best = Some((sc, sa, sb, a));
            }
        }
        let mk = |sa: usize, sb: usize, hit: usize| {
            // a long sentence is cut to a window around the word
            let (mut a, mut b, mut pre, mut post) = (sa, sb, "", "");
            if sb - sa > 360 {
                if hit - sa > 160 {
                    let k = s.floor_char_boundary(hit - 150);
                    a = s[k..hit].find(char::is_whitespace).map_or(k, |j| k + j + 1);
                    pre = "…";
                }
                if sb - hit > 220 {
                    let k = s.floor_char_boundary(hit + 200);
                    b = s[hit..k].rfind(char::is_whitespace).map_or(k, |j| hit + j);
                    post = "…";
                }
            }
            Found { text: format!("{pre}{}{post}", clean(&s[a..b])), before: card.is_none_or(|(c0, _)| sa < c0) }
        };
        // a real sentence, not a title or a list line
        let prose = |sa: usize, sb: usize| {
            let t = &s[sa..sb];
            t.split_whitespace().count() >= 7 && !t.trim_start().starts_with('#') && t.chars().any(char::is_lowercase)
        };
        let def = best.map(|(_, sa, sb, h)| mk(sa, sb, h));
        let first = if def.is_some() {
            None
        } else {
            hs.iter().take(40).find_map(|&(a, b)| {
                let (sa, sb) = sentence(s, a, b);
                let inside = card.is_some_and(|(c0, c1)| sa >= c0 && sa < c1);
                if inside {
                    return Some(None); // first real mention is on this card: nothing to add
                }
                prose(sa, sb).then(|| Some(mk(sa, sb, a)))
            }).flatten()
        };
        (def, first)
    };
    let (def, first) = pick(&sources[src].1, Some(card));
    ans.def = def;
    ans.first = first;
    for (k, (title, path)) in sources.iter().enumerate() {
        if k == src || ans.others.len() >= 2 {
            continue;
        }
        let (d, f) = pick(path, None);
        let lw = word.to_lowercase();
        if let Some(x) = d.or(f)
            && lower_same_len(&x.text).split(|c: char| !c.is_alphanumeric()).any(|t| t == lw)
        {
            ans.others.push(Other { title: title.clone(), text: x.text });
        }
    }
    ans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stems() {
        assert_eq!(stem("ссыльнокаторжными"), "ссыльнокаторжн");
        assert_eq!(stem("tokenization"), "tokenization");
        assert_eq!(stem("valleys"), "valley");
    }

    #[test]
    fn scores() {
        let s = "глубина впадины — это разность высот";
        let a = s.find("впадины").unwrap();
        assert!(def_score(s, a, a + "впадины".len()) >= 5);
        let s = "the depth score is a measure of change";
        let a = s.find("score").unwrap();
        assert!(def_score(s, a, a + 5) >= 5);
        let s = "так называемый сплав новых людей";
        let a = s.find("сплав").unwrap();
        assert!(def_score(s, a, a + "сплав".len()) >= 4);
    }

    #[test]
    fn cleans() {
        assert_eq!(clean("[Чехов](https://x/y \"t\") родился"), "Чехов родился");
    }
}

