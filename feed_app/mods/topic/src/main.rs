//! Topic graph for "word of the day": closeness of every card to a topic word.
//! Concepts = dictionary headwords (or a close word form of one, or the word itself).
//! Links: dictionary definitions, meaning groups from definitions, and words that meet in one sentence.
//! Activation spreads from the topic word three steps out, each step half as strong.
//! Modes: see main() and books.rs. env RB_THREADS (default min(4, cores)).

mod books;
mod dict;
mod pack;

use dict::Dict;
use pack::{R, W};
use rayon::prelude::*;
use rust_stemmers::{Algorithm, Stemmer};
use rustc_hash::{FxHashMap, FxHashSet};
use std::time::Instant;

/// Cards per region: a sentence pair counts once per region, so a link must repeat in separate places.
const REGION: u32 = 8;
/// Words in more than this share of cards of their language are function words.
const STOP: f64 = 0.06;
/// Strongest neighbours kept per concept, so frequent words don't flood the graph.
const KEEP: usize = 40;
const DECAY: f32 = 0.5;

// ---------------------------------------------------------------- text
/// Card text without markup noise: link targets, bare URLs, {{img:..}} placeholders.
fn clean(t: &str) -> String {
    let mut o = String::with_capacity(t.len());
    let mut i = 0;
    while i < t.len() {
        let r = &t[i..];
        if r.starts_with("](") {
            i += r.find(')').map(|k| k + 1).unwrap_or(r.len());
            o.push(' ');
        } else if r.starts_with("http://") || r.starts_with("https://") || r.starts_with("www.") {
            i += r.find(char::is_whitespace).unwrap_or(r.len());
        } else if r.starts_with("{{") {
            i += r.find("}}").map(|k| k + 2).unwrap_or(r.len());
        } else {
            let c = r.chars().next().unwrap();
            o.push(c);
            i += c.len_utf8();
        }
    }
    o
}

fn sentences(t: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut it = t.char_indices().peekable();
    while let Some((i, c)) = it.next() {
        let next = it.peek().map(|x| x.1);
        let end = match c {
            '.' | '!' | '?' | '…' | ';' => next.is_some_and(char::is_whitespace),
            '\n' => next == Some('\n'),
            _ => false,
        };
        if end {
            out.push(&t[start..i + c.len_utf8()]);
            start = i + c.len_utf8();
        }
    }
    out.push(&t[start..]);
    out.retain(|s| !s.trim().is_empty());
    out
}

/// Calls f with each word of s, lowercased into one reused buffer (ё = е), Russian or English letters only, ≥ 3 letters.
fn each_word(s: &str, buf: &mut String, mut f: impl FnMut(&str)) {
    for w in s.split(|c: char| !c.is_alphabetic()) {
        if w.chars().nth(2).is_none() {
            continue;
        }
        buf.clear();
        let (mut ru, mut en) = (true, true);
        for c in w.chars().flat_map(char::to_lowercase) {
            let c = if c == 'ё' { 'е' } else { c };
            ru &= ('а'..='я').contains(&c);
            en &= c.is_ascii_lowercase();
            buf.push(c);
        }
        if ru || en {
            f(buf);
        }
    }
}

fn pair(a: u32, b: u32) -> u64 {
    let (x, y) = if a < b { (a, b) } else { (b, a) };
    ((x as u64) << 32) | y as u64
}

/// Sorted u64 keys -> (key, run length).
fn runs(v: &[u64]) -> Vec<(u64, u32)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < v.len() {
        let mut j = i + 1;
        while j < v.len() && v[j] == v[i] {
            j += 1;
        }
        out.push((v[i], (j - i) as u32));
        i = j;
    }
    out
}

/// Words of one book: per card, sentences of local word ids.
fn tokenize(text: &str, cards: &[&serde_json::Value]) -> (Vec<String>, Vec<(u64, u32, Vec<Vec<u32>>)>) {
    let mut vocab: FxHashMap<String, u32> = FxHashMap::default();
    let mut words = Vec::new();
    let mut buf = String::new();
    let mut out = Vec::new();
    for c in cards {
        let (s, e) = (c["start"].as_u64().unwrap() as usize, c["end"].as_u64().unwrap() as usize);
        let body = clean(&text[s..e.min(text.len())]);
        let mut sents = Vec::new();
        for se in sentences(&body) {
            let mut ids: Vec<u32> = Vec::new();
            each_word(se, &mut buf, |w| {
                let id = match vocab.get(w) {
                    Some(&i) => i,
                    None => {
                        let i = words.len() as u32;
                        vocab.insert(w.to_string(), i);
                        words.push(w.to_string());
                        i
                    }
                };
                ids.push(id);
            });
            ids.sort_unstable();
            ids.dedup();
            if !ids.is_empty() {
                sents.push(ids);
            }
        }
        out.push((c["id"].as_u64().unwrap(), c["order"].as_u64().unwrap() as u32, sents));
    }
    (words, out)
}

// ================================================================ predictability of a card within its book
// (1) bits per byte when the card is compressed with the previous ~32 KB of the book as dictionary;
// (2) mean surprise of its word pairs under the book's own bigram model, the card itself left out.
// Both become percentiles inside the book; u = their mean, stored as one byte (0..254, 255 = too short).
fn predictability(text: &str, cards: &[&serde_json::Value]) -> FxHashMap<u64, u8> {
    use flate2::{Compress, Compression, FlushCompress};
    let mut cs: Vec<&serde_json::Value> = cards.to_vec();
    cs.sort_by_key(|c| c["order"].as_u64());
    let tb = text.as_bytes();
    let body: Vec<&[u8]> = cs.iter().map(|c| {
        let (s, e) = (c["start"].as_u64().unwrap() as usize, (c["end"].as_u64().unwrap() as usize).min(tb.len()));
        &tb[s..e]
    }).collect();
    let toks: Vec<Vec<String>> = body.iter().map(|b| {
        String::from_utf8_lossy(b).split(|c: char| !(c.is_alphanumeric() || c == '_')).filter(|w| !w.is_empty()).map(|w| w.to_lowercase()).collect()
    }).collect();
    let mut uni: FxHashMap<&str, f64> = FxHashMap::default();
    let mut bi: FxHashMap<(&str, &str), f64> = FxHashMap::default();
    for k in &toks {
        for w in k {
            *uni.entry(w).or_default() += 1.0;
        }
        for p in k.windows(2) {
            *bi.entry((&p[0], &p[1])).or_default() += 1.0;
        }
    }
    let n: f64 = uni.values().sum();
    let v = uni.len() as f64;
    let scores: Vec<Option<(f64, f64)>> = (0..cs.len()).into_par_iter().map(|i| {
        let k = &toks[i];
        if k.len() < 20 {
            return None;
        }
        // previous 40 cards, last 32 KB
        let mut prev: Vec<u8> = Vec::new();
        for j in i.saturating_sub(40)..i {
            prev.extend_from_slice(body[j]);
        }
        let prev = &prev[prev.len().saturating_sub(32768)..];
        let t = body[i];
        let mut z = Compress::new_with_window_bits(Compression::new(9), false, 15);
        if !prev.is_empty() {
            z.set_dictionary(prev).unwrap();
        }
        let mut out = Vec::with_capacity(t.len() + 64);
        z.compress_vec(t, &mut out, FlushCompress::Finish).unwrap();
        let loc = out.len() as f64 * 8.0 / t.len() as f64;
        let mut cu: FxHashMap<&str, f64> = FxHashMap::default();
        let mut cb: FxHashMap<(&str, &str), f64> = FxHashMap::default();
        for w in k {
            *cu.entry(w).or_default() += 1.0;
        }
        for p in k.windows(2) {
            *cb.entry((&p[0], &p[1])).or_default() += 1.0;
        }
        let mut sb = 0.0;
        for p in k.windows(2) {
            let (a, b) = (p[0].as_str(), p[1].as_str());
            let pu = (uni[b] - cu[b] + 0.5) / (n - k.len() as f64 + 0.5 * v);
            let pb = ((bi[&(a, b)] - cb[&(a, b)]) + 2.0 * pu) / ((uni[a] - cu[a]) + 2.0);
            sb -= pb.log2();
        }
        Some((loc, sb / (k.len() - 1) as f64))
    }).collect();
    let pct = |f: &dyn Fn(&(f64, f64)) -> f64| -> Vec<f64> {
        let mut ix: Vec<usize> = (0..cs.len()).filter(|&i| scores[i].is_some()).collect();
        ix.sort_by(|&a, &b| f(scores[a].as_ref().unwrap()).partial_cmp(&f(scores[b].as_ref().unwrap())).unwrap());
        let mut r = vec![0.0; cs.len()];
        for (j, &i) in ix.iter().enumerate() {
            r[i] = (j as f64 + 0.5) / ix.len() as f64;
        }
        r
    };
    let (pl, pb) = (pct(&|x| x.0), pct(&|x| x.1));
    let mut out = FxHashMap::default();
    for i in 0..cs.len() {
        let u = if scores[i].is_some() { ((pl[i] + pb[i]) / 2.0 * 254.0).round() as u8 } else { 255 };
        out.insert(cs[i]["id"].as_u64().unwrap(), u);
    }
    out
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let threads = std::env::var("RB_THREADS").ok().and_then(|s| s.parse().ok()).unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()).min(4));
    rayon::ThreadPoolBuilder::new().num_threads(threads).build_global().unwrap();
    let remap = |i: usize| a.get(i).map(|s| s.split_once('=').unwrap());
    match a.get(1).map(String::as_str) {
        Some("dict") => books::dict_graph(&a[2], &a[3]),
        Some("stop") => books::stop_words(&a[2], &a[3], remap(4)),
        Some("book") => books::books(&a[2], &a[3], &a[4], &a[5], remap(6)),
        Some("topic") => books::topic(&a[2], &a[3], &a[4], &a[5], &a[6]),
        Some("card") => books::card(&a[2], &a[3], &a[4], &a[5], a.get(6).map(String::as_str)),
        _ => eprintln!("rb_topic dict <dict dir> <out>\nrb_topic stop <cards.json> <out>\nrb_topic book <cards.json> <dict dir> <stop.txt> <out dir>\nrb_topic topic <dict dir> <dict.graph> <books dir> <out.json> <word[,word]>\nrb_topic card <dict dir> <stop.txt> <text file> <out.json> [book.graph]"),
    }
}
