//! One compression pass (port of compress/squeeze.py): removes the next layer
//! of secondary material by the dependency tree: 1) brackets, parentheticals,
//! appositions, adverbs; 2) relative and adverbial clauses, adjectives;
//! 3) prepositional and other modifiers, extra conjuncts; 4) sentences weaker
//! than the median. A layer that removes too little joins the next one.

use crate::Tok;
use std::collections::{BTreeSet, HashMap, HashSet};

fn rel_cost(rel: &str) -> Option<f64> {
    Some(match rel {
        "discourse" | "intj" | "vocative" => 1.0,
        "parataxis" => 1.6,
        "appos" => 1.8,
        "advmod" => 2.6,
        "npadvmod" => 3.0,
        "acl:relcl" | "relcl" => 3.2,
        "acl" | "advcl" => 3.4,
        "amod" => 3.8,
        "nmod" | "prep" => 4.6,
        "obl" => 5.0,
        "nummod" => 5.5,
        "conj" => 6.0,
        _ => return None,
    })
}

const NEG: &[&str] = &["не", "ни", "нет", "not", "n't", "no", "never", "neither", "nor", "без", "without"];
const KEEP_WORDS: &[&str] = &["и", "а", "но", "или", "либо", "зато", "and", "or", "but", "yet", "so"];
const REL_WORDS: &[&str] = &["котор", "чей", "чья", "чьё", "чьи", "who", "whom", "whose", "which", "where"];
const OPEN: &[(&str, &str)] = &[("(", ")"), ("[", "]"), ("«", "»"), ("\"", "\""), ("„", "“"), ("“", "”")];
const SOFT_PUNCT: &[&str] = &[",", ";", ":", "—", "–", "-"];
const END_PUNCT: &[&str] = &[".", "!", "?", "…", "?!", "!?", "..."];
const TIERS: [&[&str]; 3] = [
    &["discourse", "intj", "vocative", "parataxis", "appos", "advmod", "npadvmod", "("],
    &["acl:relcl", "relcl", "acl", "advcl", "amod"],
    &["nmod", "prep", "obl", "nummod", "conj"],
];
const MIN_PASS: f64 = 0.04;

fn is_open(t: &str) -> bool {
    OPEN.iter().any(|(o, _)| *o == t)
}
fn is_closer_only(t: &str) -> bool {
    OPEN.iter().any(|(_, c)| *c == t) && !is_open(t)
}
fn close_of(t: &str) -> Option<&'static str> {
    OPEN.iter().find(|(o, _)| *o == t).map(|(_, c)| *c)
}

pub fn is_punct(t: &Tok) -> bool {
    !t.text.chars().any(|c| c.is_alphanumeric())
}

/// Language of a paragraph: Russian when Cyrillic letters are at least half as many as Latin ones.
pub fn lang_of(text: &str) -> &'static str {
    let cyr = text.chars().filter(|c| ('Ѐ'..='ӿ').contains(c)).count();
    let lat = text.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if cyr as f64 >= lat as f64 * 0.5 && cyr > 0 { "ru" } else { "en" }
}

struct Cand {
    cost: f64,
    pi: usize,
    si: usize,
    toks: Vec<usize>,
    rel: String,
}

fn subtree(i: usize, kids: &[Vec<usize>]) -> Vec<usize> {
    let mut seen = BTreeSet::from([i]);
    let mut stack = vec![i];
    while let Some(k) = stack.pop() {
        for &c in &kids[k] {
            if seen.insert(c) {
                stack.push(c);
            }
        }
    }
    seen.into_iter().collect()
}

fn candidates(sent: &[Tok], pi: usize, si: usize, out: &mut Vec<Cand>) {
    let n = sent.len();
    let mut kids = vec![Vec::new(); n];
    for (i, t) in sent.iter().enumerate() {
        if t.head >= 0 && (t.head as usize) < n && t.head as usize != i {
            kids[t.head as usize].push(i);
        }
    }
    let depth: Vec<usize> = (0..n)
        .map(|i| {
            let (mut j, mut d) = (i, 0);
            while sent[j].head >= 0 && (sent[j].head as usize) < n && sent[j].head as usize != j && d < n {
                j = sent[j].head as usize;
                d += 1;
            }
            d
        })
        .collect();
    let words: Vec<usize> = (0..n).filter(|&i| !is_punct(&sent[i])).collect();
    if words.len() < 4 {
        return;
    }
    let first = words[0];
    for (i, t) in sent.iter().enumerate() {
        let rel = if rel_cost(&t.rel).is_some() { t.rel.clone() } else { t.rel.split(':').next().unwrap_or("").to_owned() };
        let Some(cost) = rel_cost(&t.rel).or_else(|| rel_cost(&rel)) else { continue };
        let low = t.text.to_lowercase();
        if NEG.contains(&low.as_str()) || KEEP_WORDS.contains(&low.as_str()) {
            continue;
        }
        let mut toks: Vec<usize> = subtree(i, &kids).into_iter().filter(|&k| !(k == n - 1 && END_PUNCT.contains(&sent[k].text.as_str()))).collect();
        if t.rel == "conj" && !toks.is_empty() {
            let mut k = toks[0] as isize - 1;
            while k > t.head && k >= 0 && matches!(sent[k as usize].rel.as_str(), "cc" | "punct" | "preconj") {
                toks.insert(0, k as usize);
                k -= 1;
            }
        }
        if toks.contains(&first) || (toks.contains(&i) && matches!(t.rel.as_str(), "nsubj" | "root" | "ROOT")) {
            continue;
        }
        if !matches!(t.rel.as_str(), "acl:relcl" | "relcl" | "acl")
            && toks.iter().any(|&k| {
                let l = sent[k].text.to_lowercase();
                REL_WORDS.iter().any(|w| l.starts_with(w))
            })
        {
            continue;
        }
        let wl = toks.iter().filter(|&&k| !is_punct(&sent[k])).count();
        if wl == 0 || wl as f64 > 0.6 * words.len() as f64 {
            continue;
        }
        out.push(Cand { cost: cost + 0.12 * wl.min(12) as f64 - 0.35 * depth[i] as f64, pi, si, toks, rel });
    }
    for (i, t) in sent.iter().enumerate() {
        if t.text == "(" || t.text == "[" {
            let close = close_of(&t.text).unwrap();
            for j in i + 1..n {
                if sent[j].text == close {
                    if i > first {
                        out.push(Cand { cost: 0.5, pi, si, toks: (i..=j).collect(), rel: "(".into() });
                    }
                    break;
                }
            }
        }
    }
}

fn run_end<'a>(sent: &'a [Tok], gone: &HashSet<usize>, i: usize, step: isize) -> &'a str {
    let mut k = i as isize + step;
    while k + step >= 0 && ((k + step) as usize) < sent.len() && gone.contains(&((k + step) as usize)) {
        k += step;
    }
    &sent[k as usize].text
}

fn clean_punct(sent: &[Tok], mut gone: HashSet<usize>) -> HashSet<usize> {
    let n = sent.len();
    let soft = |t: &str| SOFT_PUNCT.contains(&t);
    let mut kept: Vec<usize> = (0..n).filter(|i| !gone.contains(i)).collect();
    loop {
        let mut changed = false;
        for pos in 0..kept.len() {
            let i = kept[pos];
            let t = sent[i].text.as_str();
            let prev = if pos > 0 { Some(sent[kept[pos - 1]].text.as_str()) } else { None };
            let nxt = kept.get(pos + 1).map(|&k| sent[k].text.as_str());
            let mut drop = false;
            if soft(t) && nxt.is_some_and(soft) && kept[pos + 1] > i + 1 {
                gone.insert(kept[pos + 1]);
                drop = true;
            } else if soft(t)
                && (prev.is_none_or(|p| soft(p) || is_open(p))
                    || nxt.is_none_or(|x| END_PUNCT.contains(&x) || is_closer_only(x)))
            {
                drop = true;
            } else if soft(t)
                && ((i + 1 < n && gone.contains(&(i + 1)) && soft(run_end(sent, &gone, i, 1)))
                    || (i > 0 && gone.contains(&(i - 1)) && soft(run_end(sent, &gone, i, -1))))
            {
                drop = true;
            } else if let Some(c) = close_of(t)
                && nxt == Some(c)
            {
                gone.insert(kept[pos + 1]);
                drop = true;
            }
            if drop {
                gone.insert(i);
                kept.retain(|k| !gone.contains(k));
                changed = true;
                break;
            }
        }
        if !changed {
            return gone;
        }
    }
}

/// Python `re.findall(r"\w{4,}", text)`, lowercased.
fn long_words(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut n = 0;
    for c in text.chars().chain(std::iter::once(' ')) {
        if c.is_alphanumeric() || c == '_' {
            cur.push(c);
            n += 1;
        } else {
            if n >= 4 {
                out.push(cur.to_lowercase());
            }
            cur.clear();
            n = 0;
        }
    }
    out
}

fn key6(s: &str) -> String {
    s.chars().take(6).collect()
}

fn score_sentences(sents: &[Vec<Tok>], text: &str) -> Vec<f64> {
    let mut freq: HashMap<String, i64> = HashMap::new();
    for w in long_words(text) {
        *freq.entry(key6(&w)).or_default() += 1;
    }
    sents
        .iter()
        .map(|s| {
            let ws: Vec<String> = s
                .iter()
                .filter(|t| t.text.chars().count() >= 4 && t.text.chars().next().is_some_and(|c| c.is_alphanumeric()))
                .map(|t| key6(&t.text.to_lowercase()))
                .collect();
            ws.iter().map(|w| freq.get(w).copied().unwrap_or(0) - 1).sum::<i64>() as f64 / (ws.len() + 2) as f64
        })
        .collect()
}

/// One pass over parsed paragraphs (`parsed[p]` = sentences of paragraph `p`).
/// Returns, per paragraph, UTF-8 byte ranges to delete.
pub fn compress(paras: &[String], parsed: &[Vec<Vec<Tok>>]) -> Vec<Vec<(usize, usize)>> {
    let total = paras.iter().map(|p| p.trim().chars().count()).sum::<usize>().max(1) as f64;
    let mut gone: Vec<Vec<HashSet<usize>>> = parsed.iter().map(|s| vec![HashSet::new(); s.len()]).collect();
    let mut cands = Vec::new();
    for (pi, sents) in parsed.iter().enumerate() {
        for (si, s) in sents.iter().enumerate() {
            candidates(s, pi, si, &mut cands);
        }
    }
    cands.sort_by(|a, b| a.cost.partial_cmp(&b.cost).unwrap_or(std::cmp::Ordering::Equal));
    let mut removed = 0usize;
    let mut broke = false;
    for tier in TIERS {
        for c in &cands {
            if !tier.contains(&c.rel.as_str()) {
                continue;
            }
            let s = &parsed[c.pi][c.si];
            let g = &mut gone[c.pi][c.si];
            if c.toks.iter().all(|k| g.contains(k)) {
                continue;
            }
            let words: Vec<usize> = (0..s.len()).filter(|&i| !is_punct(&s[i])).collect();
            let left = words.iter().filter(|i| !g.contains(i) && !c.toks.contains(i)).count();
            if (left as f64) < (2f64).max(0.35 * words.len() as f64) {
                continue;
            }
            removed += c.toks.iter().filter(|k| !g.contains(k)).map(|&k| s[k].stop - s[k].start + 1).sum::<usize>();
            g.extend(c.toks.iter().copied());
        }
        if removed as f64 >= MIN_PASS * total {
            broke = true;
            break;
        }
    }
    if !broke {
        // last layer: sentences weaker than the median go; the first one stays
        let mut flat: Vec<(f64, usize, usize)> = Vec::new();
        for (pi, sents) in parsed.iter().enumerate() {
            let sc = score_sentences(sents, &paras[pi]);
            for si in 0..sents.len() {
                if (pi, si) != (0, 0) {
                    flat.push((sc[si], pi, si));
                }
            }
        }
        if !flat.is_empty() {
            let mut scores: Vec<f64> = flat.iter().map(|x| x.0).collect();
            scores.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let med = scores[scores.len() / 2];
            let mut weak: Vec<(f64, usize, usize)> = flat.iter().copied().filter(|x| x.0 < med).collect();
            if weak.is_empty() {
                weak.push(*flat.iter().min_by(|a, b| a.partial_cmp(b).unwrap()).unwrap());
            }
            for (_, pi, si) in weak {
                gone[pi][si] = (0..parsed[pi][si].len()).collect();
            }
        }
    }

    let mut out = Vec::new();
    for (pi, sents) in parsed.iter().enumerate() {
        let text: Vec<char> = paras[pi].chars().collect();
        let mut spans: Vec<(usize, usize)> = Vec::new();
        for (si, s) in sents.iter().enumerate() {
            let g0 = std::mem::take(&mut gone[pi][si]);
            let g = if g0.len() < s.len() { clean_punct(s, g0) } else { g0 };
            let mut ks: Vec<usize> = g.into_iter().collect();
            ks.sort();
            spans.extend(ks.into_iter().map(|k| (s[k].start, s[k].stop)));
        }
        out.push(to_bytes(&text, &widen(&text, &merge(&text, spans))));
    }
    out
}

fn merge(text: &[char], mut spans: Vec<(usize, usize)>) -> Vec<(usize, usize)> {
    spans.sort();
    let mut out: Vec<(usize, usize)> = Vec::new();
    for (a, b) in spans {
        if let Some(l) = out.last_mut()
            && (l.1 >= a || text[l.1..a].iter().all(|c| c.is_whitespace()))
        {
            l.1 = l.1.max(b);
        } else {
            out.push((a, b));
        }
    }
    out
}

fn widen(text: &[char], spans: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let n = text.len();
    spans
        .iter()
        .map(|&(mut a, mut b)| {
            let before = a == 0 || text[a - 1].is_whitespace();
            let mut e = b;
            while e < n && text[e].is_whitespace() {
                e += 1;
            }
            if before && e > b {
                b = e;
            } else if before {
                while a > 0 && text[a - 1].is_whitespace() {
                    a -= 1;
                }
            }
            (a, b)
        })
        .collect()
}

fn to_bytes(text: &[char], spans: &[(usize, usize)]) -> Vec<(usize, usize)> {
    let mut acc = vec![0usize];
    let mut cb = 0;
    for c in text {
        cb += c.len_utf8();
        acc.push(cb);
    }
    spans.iter().filter(|(a, b)| b > a).map(|&(a, b)| (acc[a], acc[b])).collect()
}
