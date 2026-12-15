//! Readbait feed data: scores every feed card from `cards.json` and writes
//! `feed.json` for the feed app (`feed_app/`).
//!
//! Per card: entry score (how well it works as the first thing you read),
//! type weight, kind (prose / dialogue / tech / code), hook line, section
//! position and the previous / next card of the same text. The text itself is
//! not copied: the app slices it from `text.md` by byte offsets.
//!
//! All feed-layer cards go in, junk included: each carries its labels (`t`, a
//! bitmask over `labels`) and the feed app decides what to hide (its filter
//! stage, `feed_app/app/src/filter.rs`). The reference layer (notes,
//! bibliography) stays out.
//!
//! Usage: feed_data [cards.json] [feed.json] [--cache DIR]   (`--include-junk` is accepted, no-op)
//!
//! `--cache DIR`: the scores and hooks of each source's cards are kept in DIR
//! under the hash of its text and its cards; only new or changed sources are
//! scored again, and the output is the same as without the cache.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::PathBuf;
use std::time::Instant;

use serde::{Deserialize, Serialize};

// ---------------------------------------------------------------- input

#[derive(Deserialize)]
/// cards.json without its cards (they are streamed: stream_cards)
struct CardsHead {
    converted_dir: String,
    sources: Vec<SrcIn>,
}

#[derive(Deserialize)]
struct SrcIn {
    name: String,
    text_file: String,
    input: String,
    kind: String,
    /// blake3 of text.md (cards.json has it): the cache key, so a cached source's text is never read
    #[serde(default)]
    blake3: String,
}

#[derive(Deserialize)]
struct CardIn {
    id: usize,
    source: String,
    start: usize,
    end: usize,
    heading_path: Vec<String>,
    layer: String,
    #[serde(default)]
    junk: bool, // labels from the cutting stage, passed on to the feed app
    #[serde(default)]
    toc: bool,
    #[serde(default)]
    image_page: bool,
    #[serde(default)]
    menu: bool,
    #[serde(default)]
    junk_info: Option<JunkInfoIn>,
}

#[derive(Deserialize)]
struct JunkInfoIn {
    #[serde(default)]
    reasons: Vec<String>,
    #[serde(default)]
    noise: f32,
    #[serde(default)]
    ratio: f32,
}

/// Card labels passed to the feed (bit k of `t` = LABELS[k]). New label: one line.
const LABELS: &[(&str, fn(&CardIn) -> bool)] = &[
    ("junk", |c| c.junk),
    ("toc", |c| c.toc),
    ("image_page", |c| c.image_page),
    ("menu", |c| c.menu),
];

// ---------------------------------------------------------------- model

/// Card kinds; the app shows them as "проза", "диалог", "техн.", "код".
pub const KINDS: [&str; 4] = rb_cards::KINDS;

use rb_cards::score::{chapters, title_of};

// ---------------------------------------------------------------- output

/// The per-card part that costs: scores and hook (cached per source).
#[derive(Serialize, Deserialize)]
struct Scored {
    k: usize,
    e: f32,
    q: f32,
    h: Option<String>,
}

#[derive(Serialize)]
struct OutSrc {
    name: String,
    title: String,
    text_file: String,
    img_dir: String,
    kind: String,
    /// chapters for the app's progress bar: (card position in the source where it
    /// starts, heading); computed here from the full heading paths, so the app
    /// never reads cards.json
    ch: Vec<(usize, String)>,
}

#[derive(Serialize)]
struct OutCard {
    id: usize,          // card id in cards.json
    s: usize,           // source index
    start: usize,       // byte range in the source's text.md
    end: usize,
    pos: usize,         // position inside its source, 0..
    k: usize,           // kind, index into KINDS
    p: usize,           // heading path index
    i: usize,           // position in section (1-based)
    n: usize,           // section length
    e: f32,             // entry score 0..1
    q: f32,             // type weight 0..1
    #[serde(skip_serializing_if = "Option::is_none")]
    h: Option<String>,  // hook line
    #[serde(skip_serializing_if = "Option::is_none")]
    nx: Option<usize>,  // next card of the same text (index in `cards`)
    #[serde(skip_serializing_if = "Option::is_none")]
    pv: Option<usize>,  // previous card of the same text
    #[serde(skip_serializing_if = "is_zero")]
    t: u32,             // labels: bit k = `labels[k]`
    #[serde(skip_serializing_if = "Option::is_none")]
    why: Option<String>, // short label reasons ("padding, toc")
    #[serde(skip_serializing_if = "is_zero_f")]
    jn: f32,            // junk score (cards_proto junk::noise), higher = less readable
    #[serde(skip_serializing_if = "is_zero_f")]
    zr: f32,            // compressibility: zstd-1 compressed / original bytes (low = repetitive)
}

fn is_zero_f(x: &f32) -> bool {
    *x == 0.0
}

fn is_zero(x: &u32) -> bool {
    *x == 0
}

/// feed.json without its cards (they are streamed after it)
#[derive(Serialize)]
struct OutHead {
    kinds: [&'static str; 4],
    labels: Vec<&'static str>,
    sources: Vec<OutSrc>,
    paths: Vec<String>,
}

// ---------------------------------------------------------------- main

fn main() {
    let t0 = Instant::now();
    // --include-junk: old flag, junk is always included now
    let mut args: Vec<String> = std::env::args().skip(1).filter(|a| a != "--include-junk").collect();
    let cache: Option<PathBuf> = args.iter().position(|a| a == "--cache").map(|i| {
        let d = PathBuf::from(args.get(i + 1).expect("--cache DIR"));
        args.drain(i..i + 2);
        d
    });
    if let Some(c) = &cache {
        fs::create_dir_all(c).expect("cache dir");
    }
    let cards_path = PathBuf::from(args.first().map_or("out/cards.json", |s| s.as_str()));
    let out_path = PathBuf::from(args.get(1).map_or("out/feed.json", |s| s.as_str()));
    // cards.json is mapped and read twice without ever being held whole: once for its
    // head (sources), once streaming its cards source by source (see stream_cards)
    let file = fs::File::open(&cards_path).expect("cards.json");
    let map = unsafe { memmap2::Mmap::map(&file) }.expect("cards.json");
    let head: CardsHead = serde_json::from_slice(&map).expect("parse cards.json");
    let conv = PathBuf::from(&head.converted_dir);
    let src_idx: HashMap<&str, usize> = head.sources.iter().enumerate().map(|(i, s)| (s.name.as_str(), i)).collect();
    let titles: Vec<String> = head.sources.iter().map(|s| title_of(&s.input, &s.name)).collect();

    let mut chs: Vec<Vec<(usize, String)>> = vec![Vec::new(); head.sources.len()];
    let mut paths: Vec<String> = vec![String::new()];
    let mut path_ix: HashMap<String, usize> = HashMap::new();
    let mut marked_n = vec![0usize; LABELS.len()];
    let mut used = HashSet::new();
    let mut reused = 0;
    let mut met = vec![false; head.sources.len()]; // sources whose cards came already
    let mut n_out = 0usize; // feed cards written so far = index of the next one in `cards`

    // the cards go to a temp file as they are made; the head (with the path table,
    // complete only at the end) is written before them in the final file
    let cards_tmp = out_path.with_extension("cards.tmp");
    let mut cw = std::io::BufWriter::new(fs::File::create(&cards_tmp).expect("feed.json"));
    stream_cards(&map, |group: Vec<CardIn>| {
        use std::io::Write;
        let si = src_idx[group[0].source.as_str()];
        // chapters, positions and nx/pv are per source: its cards must come in one run
        assert!(!std::mem::replace(&mut met[si], true), "cards.json: the cards of {} are not together", group[0].source);
        // feed-layer cards only: the reference layer (notes, bibliography) stays out.
        // Junk / toc / image pages go in with their labels; the app filters them.
        let feed: Vec<&CardIn> = group.iter().filter(|c| c.layer == "feed").collect();
        chs[si] = chapters(&titles[si], &feed.iter().map(|c| &c.heading_path).collect::<Vec<_>>());
        if feed.is_empty() {
            return;
        }
        let src = &head.sources[si];
        let is_code = src.kind == "code";
        // scores of the source: from the cache, or computed (word stats only then);
        // the text is read only when the source is scored (not for a cache hit)
        let read = || fs::read_to_string(&src.text_file).expect("text.md");
        let mut text: Option<String> = None;
        let mut h = blake3::Hasher::new();
        h.update(b"score2");
        h.update(&[is_code as u8]);
        if src.blake3.is_empty() {
            h.update(text.insert(read()).as_bytes());
        } else {
            h.update(src.blake3.as_bytes());
        }
        for c in &feed {
            h.update(format!("|{}|{}|{:?}", c.start, c.end, c.heading_path).as_bytes());
        }
        let file = format!("{}.json", h.finalize().to_hex());
        used.insert(file.clone());
        let path = cache.as_ref().map(|d| d.join(&file));
        let hit: Option<Vec<Scored>> = path.as_ref().and_then(|p| fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok());
        let scored = match hit.filter(|v| v.len() == feed.len()) {
            Some(v) => {
                reused += 1;
                v
            }
            None => {
                let _ = text.take();
                let v: Vec<Scored> = feed
                    .iter()
                    .map(|_| Scored { k: 0, e: 0.0, q: 0.0, h: None })
                    .collect();
                if let Some(p) = &path {
                    let tmp = p.with_extension("tmp");
                    if fs::write(&tmp, serde_json::to_vec(&v).unwrap()).is_ok() {
                        let _ = fs::rename(&tmp, p);
                    }
                }
                v
            }
        };
        // section position: runs of equal heading_path
        let mut sec = vec![(0usize, 0usize); feed.len()];
        let mut a = 0;
        while a < feed.len() {
            let mut b = a + 1;
            while b < feed.len() && feed[b].heading_path == feed[a].heading_path { b += 1 }
            for (k, x) in sec[a..b].iter_mut().enumerate() { *x = (k + 1, b - a) }
            a = b;
        }
        let base = n_out;
        let last = feed.len() - 1;
        for (pos, (c, f)) in feed.iter().zip(scored).enumerate() {
            // compact heading path: no repeats, nothing that restates the title, last two levels
            let mut hp: Vec<&str> = Vec::new();
            for h in &c.heading_path {
                if hp.last() != Some(&h.as_str()) && !titles[si].starts_with(h.as_str()) { hp.push(h) }
            }
            let hp = hp[hp.len().saturating_sub(2)..].join(" › ");
            let p = *path_ix.entry(hp.clone()).or_insert_with(|| { paths.push(hp); paths.len() - 1 });
            let t = LABELS.iter().enumerate().filter(|(_, (_, f))| f(c)).fold(0u32, |t, (k, _)| t | 1 << k);
            for (k, n) in marked_n.iter_mut().enumerate() {
                *n += (t >> k & 1) as usize;
            }
            let why = c.junk_info.as_ref().filter(|j| t != 0 && !j.reasons.is_empty()).map(|j| j.reasons.join(", "));
            let card = OutCard {
                id: c.id, s: si, start: c.start, end: c.end, pos, k: f.k, p,
                i: sec[pos].0, n: sec[pos].1, e: f.e, q: f.q, h: f.h,
                nx: (pos < last).then_some(base + pos + 1), pv: (pos > 0).then(|| base + pos - 1), t, why,
                jn: c.junk_info.as_ref().map_or(0.0, |j| j.noise),
                zr: c.junk_info.as_ref().map_or(0.0, |j| j.ratio),
            };
            if base + pos > 0 {
                cw.write_all(b",").unwrap();
            }
            serde_json::to_writer(&mut cw, &card).unwrap();
        }
        n_out += feed.len();
    });
    {
        use std::io::Write;
        cw.flush().unwrap();
    }
    drop(cw);
    drop(map);
    if let Some(d) = &cache {
        for e in fs::read_dir(d).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.ends_with(".json") && !used.contains(&n) {
                let _ = fs::remove_file(e.path());
            }
        }
    }

    let sources = head.sources.iter().zip(&titles).zip(chs).map(|((s, t), ch)| OutSrc {
        name: s.name.clone(), title: t.clone(), text_file: s.text_file.clone(),
        img_dir: conv.join(&s.name).join("images").to_string_lossy().into_owned(), kind: s.kind.clone(),
        ch: if ch.is_empty() { chapters(t, &[]) } else { ch },
    }).collect();
    let out = OutHead { kinds: KINDS, labels: LABELS.iter().map(|l| l.0).collect(), sources, paths };
    // the same bytes serde writes for the whole file: the head object without its
    // closing brace, then the cards array (copied from the temp file)
    {
        use std::io::Write;
        // write + rename: the app maps feed.json, so it is never rewritten in place
        let tmp = out_path.with_extension("json.tmp");
        let mut w = std::io::BufWriter::new(fs::File::create(&tmp).expect("feed.json"));
        let mut head = serde_json::to_vec(&out).unwrap();
        head.pop();
        w.write_all(&head).unwrap();
        w.write_all(b",\"cards\":[").unwrap();
        std::io::copy(&mut fs::File::open(&cards_tmp).expect("feed.json"), &mut w).unwrap();
        w.write_all(b"]}").unwrap();
        w.flush().unwrap();
        drop(w);
        let _ = fs::remove_file(&cards_tmp);
        fs::rename(&tmp, &out_path).expect("feed.json");
    }
    let json_len = fs::metadata(&out_path).map_or(0, |m| m.len());
    let marked: Vec<String> = LABELS.iter().zip(&marked_n).map(|((name, _), n)| format!("{name} {n}")).collect();
    if cache.is_some() {
        println!("feed_data: cache: {reused} sources reused");
    }
    println!("feed_data: {} -> {} ({} cards; labels: {}; {:.1} MB, {:.2} s)",
        cards_path.display(), out_path.display(), n_out, marked.join(", "), json_len as f64 / 1e6, t0.elapsed().as_secs_f64());
}

/// Calls `f` with the cards of each source in turn, in file order (cards_proto writes
/// a source's cards together), parsing the `cards` array one card at a time.
fn stream_cards(json: &[u8], f: impl FnMut(Vec<CardIn>)) {
    use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};
    struct Top<F>(F);
    struct Cards<'a, F>(&'a mut F);
    impl<'de, F: FnMut(Vec<CardIn>)> DeserializeSeed<'de> for Top<F> {
        type Value = ();
        fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
            d.deserialize_map(self)
        }
    }
    impl<'de, F: FnMut(Vec<CardIn>)> Visitor<'de> for Top<F> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("cards.json")
        }
        fn visit_map<A: MapAccess<'de>>(mut self, mut m: A) -> Result<(), A::Error> {
            while let Some(k) = m.next_key::<String>()? {
                if k == "cards" {
                    m.next_value_seed(Cards(&mut self.0))?;
                } else {
                    m.next_value::<IgnoredAny>()?;
                }
            }
            Ok(())
        }
    }
    impl<'de, F: FnMut(Vec<CardIn>)> DeserializeSeed<'de> for Cards<'_, F> {
        type Value = ();
        fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<(), D::Error> {
            d.deserialize_seq(self)
        }
    }
    impl<'de, F: FnMut(Vec<CardIn>)> Visitor<'de> for Cards<'_, F> {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("cards")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut s: A) -> Result<(), A::Error> {
            let mut group: Vec<CardIn> = Vec::new();
            while let Some(c) = s.next_element::<CardIn>()? {
                if group.last().is_some_and(|g| g.source != c.source) {
                    (self.0)(std::mem::take(&mut group));
                }
                group.push(c);
            }
            if !group.is_empty() {
                (self.0)(group);
            }
            Ok(())
        }
    }
    let mut de = serde_json::Deserializer::from_slice(json);
    Top(f).deserialize(&mut de).expect("parse cards.json");
}
