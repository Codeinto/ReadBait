//! Readbait cards prototype.
//!
//! Reads a converter output directory (one sub-folder per source with
//! `text.md`, `meta.json`, `images/`), cuts every text into screen-sized
//! cards and writes `cards.json`: card records (byte offsets + metadata only,
//! no text). The order of cards in the feed is chosen later by a module from
//! `src/order/` (see the `feed_order` binary).
//!
//! Usage: cards_proto <converted_dir> <out_dir> [--min N] [--max N] [--hard-min N] [--target N] [--cache DIR]
//!
//! `--cache DIR`: the cut of each source (cards + the metrics that depend on the
//! card alone) is kept in DIR under the hash of its text and the cutting
//! parameters, so a run cuts only new or changed sources; the library-wide
//! statistics and labels are recomputed over all cards, so the output is the
//! same as without the cache. A source whose text.md is identical to an
//! earlier one (by blake3) is skipped as a duplicate.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use rb_cards::{Layer, cutter, junk, menu, parse_headings, reference_ranges, segments};

use serde::{Deserialize, Serialize};
use text_splitter::{ChunkConfig, MarkdownSplitter, TextSplitter};

const CODE_EXT: &[&str] = &[
    "c", "h", "cc", "cpp", "cxx", "hpp", "hh", "rs", "py", "js", "ts", "go", "java", "kt", "swift",
    "rb", "sh", "lua", "zig", "cs",
];

#[derive(Serialize)]
struct Card {
    id: usize,
    source: String,
    start: usize,
    end: usize,
    order: usize,
    heading_path: Vec<String>,
    layer: Layer,
    /// what the cut that STARTS this card was made on: source_start, forced
    /// (layer edge), heading, paragraph, line, sentence, word, char, rebalance
    cut_level: String,
    /// the same for the cut that ENDS the card (source_end for the last card)
    end_level: String,
    /// classification labels; computed on text[start..end], nothing stored
    /// compressed. Showing / hiding is the filter's job (feed_data).
    junk: bool,
    toc: bool,
    image_page: bool,
    /// site navigation: menu, breadcrumbs, footer, link list (see menu.rs)
    menu: bool,
    junk_info: JunkInfo,
}

#[derive(Serialize, Default)]
struct JunkInfo {
    /// junk score = run share (main signal of the padding rule)
    score: f64,
    /// share of chars inside runs of >= 4 identical chars
    run_share: f64,
    /// zstd-1 compressed/original, and its length-normalised robust z (+ = repetitive)
    ratio: f64,
    z_len: f64,
    tokens: usize,
    /// continuous junk score (junk::noise), 0 for code; the app hides the top of it
    noise: f64,
    /// padding / repetitive / repetitive_pct (junk), toc, image_page, menu
    reasons: Vec<&'static str>,
}

#[derive(Serialize)]
struct Source {
    name: String,
    text_file: String,
    input: String,
    kind: &'static str,
    bytes: usize,
    blake3: String,
    cards: usize,
    feed_cards: usize,
    reference_cards: usize,
}

/// Where pass 2 finds a source's cut: its file, or (if it could not be written) memory.
enum Cut {
    File(PathBuf),
    Mem(Vec<CutCard>),
}

/// cards.json without its cards (they are streamed after it; see main)
#[derive(Serialize)]
struct CardsHead<'a> {
    converted_dir: String,
    chunk_chars: [usize; 2],
    hard_min: usize,
    labelling: String,
    splitter: &'a str,
    target: usize,
    sources: &'a [Source],
}

/// One card of a source as cut, before the library-wide labelling.
#[derive(Serialize, Deserialize)]
struct CutCard {
    start: usize,
    end: usize,
    layer: Layer,
    heading_path: Vec<String>,
    cut_level: String,
    end_level: String,
    m: junk::Metrics,
    /// navigation mark from menu.rs: "menu" | "toc"
    #[serde(default, skip_serializing_if = "Option::is_none")]
    nav: Option<String>,
}

fn overlap(a: (usize, usize), b: (usize, usize)) -> usize {
    a.1.min(b.1).saturating_sub(a.0.max(b.0))
}

fn chars(text: &str, s: usize, e: usize) -> usize {
    text[s..e].chars().count()
}

/// Hard minimum, applied to offsets only. Within one source and one layer a
/// card shorter than `min` chars absorbs the following card(s); if there is no
/// following card in the same layer it is merged into the previous one.
/// The result may exceed the splitter's max. `min == 0` disables the pass.
fn merge_short(text: &str, raw: &[(usize, usize, Layer)], min: usize) -> Vec<(usize, usize, Layer)> {
    if min == 0 {
        return raw.to_vec();
    }
    let mut out: Vec<(usize, usize, Layer)> = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        let (s, mut e, layer) = raw[i];
        i += 1;
        while chars(text, s, e) < min && i < raw.len() && raw[i].2 == layer {
            e = raw[i].1; // extend over the gap + next card
            i += 1;
        }
        if chars(text, s, e) < min {
            if let Some(prev) = out.last_mut().filter(|p| p.2 == layer) {
                prev.1 = e; // last card of its run: fold into previous
                continue;
            }
        }
        out.push((s, e, layer));
    }
    out
}

// ---------- main ----------

#[derive(Default)]
struct CutStats {
    raw_cards: usize,
    cut_levels: [usize; 7],
    forced_cuts: usize,
}

/// Cuts one source into cards with their heading paths, cut levels and the
/// metrics that depend on the card alone.
fn cut_source(
    text: &str,
    is_code: bool,
    splitter: &str,
    (_min, max, hard_min, target): (usize, usize, usize, usize),
    md_split: &MarkdownSplitter<text_splitter::Characters>,
    txt_split: &TextSplitter<text_splitter::Characters>,
    stats: &mut CutStats,
) -> Vec<CutCard> {
    let heads = if is_code { Vec::new() } else { parse_headings(text) };
    let refs = reference_ranges(&heads, text.len());

    let mut end_names: Vec<&'static str> = Vec::new();
    let merged: Vec<(usize, usize, Layer)> = if splitter == "textsplitter" {
        let chunks: Vec<(usize, usize)> = if is_code {
            txt_split.chunk_indices(text).map(|(o, s)| (o, o + s.len())).collect()
        } else {
            md_split.chunk_indices(text).map(|(o, s)| (o, o + s.len())).collect()
        };
        // layer per raw chunk, then the hard-minimum merge pass on offsets
        let raw: Vec<(usize, usize, Layer)> = chunks
            .iter()
            .map(|&(start, end)| {
                let in_ref: usize = refs.iter().map(|&r| overlap(r, (start, end))).sum();
                let layer = if in_ref * 2 > end - start { Layer::Reference } else { Layer::Feed };
                (start, end, layer)
            })
            .collect();
        stats.raw_cards += raw.len();
        let m = merge_short(text, &raw, hard_min);
        end_names = vec!["textsplitter"; m.len()];
        m
    } else {
        // own cutter: layer changes are forced cuts, MIN/MAX enforced while cutting
        let ct = cutter::Cutter::new(text, is_code, max);
        let mut v = Vec::new();
        for (s, e, layer) in segments(&refs, text.len()) {
            let pieces = ct.cut_segment(s, e, hard_min.max(1), max, target);
            stats.forced_cuts += 1;
            for pc in pieces {
                if let Some(l) = pc.cut_level {
                    stats.cut_levels[l as usize] += 1;
                }
                end_names.push(match (pc.cut_level, pc.rebalanced) {
                    (_, true) => "rebalance",
                    (Some(l), false) => cutter::CUT_NAMES[l as usize],
                    (None, _) => "forced",
                });
                v.push((pc.start, pc.end, layer));
            }
        }
        stats.raw_cards += v.len();
        v
    };

    if let Some(last) = end_names.last_mut() {
        *last = "source_end";
    }
    let slices: Vec<&str> = merged.iter().map(|&(s, e, _)| &text[s..e]).collect();
    let metrics = junk::local(&slices);
    let mut out = Vec::with_capacity(merged.len());
    let mut hi = 0; // next heading index
    let mut stack: Vec<(usize, String)> = Vec::new();
    for (order, &(start, end, layer)) in merged.iter().enumerate() {
        while hi < heads.len() && heads[hi].pos <= start {
            let h = &heads[hi];
            while stack.last().is_some_and(|(l, _)| *l >= h.level) {
                stack.pop();
            }
            stack.push((h.level, h.text.clone()));
            hi += 1;
        }
        let nav = match (!is_code).then(|| menu::stats(slices[order]).kind()).flatten() {
            Some(menu::Kind::Menu) => Some("menu".to_string()),
            Some(menu::Kind::Toc) => Some("toc".to_string()),
            None => None,
        };
        out.push(CutCard {
            start,
            end,
            layer,
            heading_path: stack.iter().map(|(_, t)| t.clone()).collect(),
            cut_level: if order == 0 {
                "source_start"
            } else if end_names[order - 1] == "textsplitter" {
                "textsplitter"
            } else {
                end_names[order - 1]
            }
            .to_string(),
            end_level: end_names[order].to_string(),
            m: metrics[order],
            nav,
        });
    }
    out
}

fn main() {
    let t0 = Instant::now();
    let args: Vec<String> = std::env::args().collect();
    let mut pos = Vec::new();
    let (mut min, mut max) = (400usize, 1200usize);
    let mut hard_min = 400usize;
    let mut splitter = String::from("own");
    let mut target = 700usize; // ties go to the cut nearest this size; 0 = latest
    let mut rules = junk::Rules::default();
    let mut cache: Option<PathBuf> = None;
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--min" => { min = args[i + 1].parse().expect("min"); i += 1; }
            "--target" => { target = args[i + 1].parse().expect("target"); i += 1; }
            "--splitter" => { splitter = args[i + 1].clone(); i += 1; }
            "--hard-min" => { hard_min = args[i + 1].parse().expect("hard-min"); i += 1; }
            "--junk-runs" => { rules.runs = args[i + 1].parse().expect("junk-runs"); i += 1; }
            "--junk-max-tokens" => { rules.max_tokens = args[i + 1].parse().expect("junk-max-tokens"); i += 1; }
            "--junk-z-len" => { rules.z_len = args[i + 1].parse().expect("junk-z-len"); i += 1; }
            "--junk-pct" => { rules.pct = args[i + 1].parse().expect("junk-pct"); i += 1; }
            "--toc-leaders" => { rules.toc_leaders = args[i + 1].parse().expect("toc-leaders"); i += 1; }
            "--max" => { max = args[i + 1].parse().expect("max"); i += 1; }
            "--cache" => { cache = Some(PathBuf::from(&args[i + 1])); i += 1; }
            a => pos.push(a.to_string()),
        }
        i += 1;
    }
    if pos.len() != 2 {
        eprintln!("usage: cards_proto <converted_dir> <out_dir> [--min N] [--max N] [--hard-min N] [--splitter own|textsplitter] [--target N] [--junk-runs F] [--junk-max-tokens N] [--junk-z-len F] [--junk-pct P] [--toc-leaders N] [--cache DIR]");
        std::process::exit(2);
    }
    let conv = fs::canonicalize(&pos[0]).expect("converted dir");
    let out_dir = PathBuf::from(&pos[1]);
    fs::create_dir_all(&out_dir).unwrap();
    let out_dir = fs::canonicalize(&out_dir).unwrap();

    let mut dirs: Vec<PathBuf> = fs::read_dir(&conv)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.join("text.md").is_file())
        .collect();
    dirs.sort();

    let cfg = || ChunkConfig::new(min..max);
    let md_split = MarkdownSplitter::new(cfg());
    let txt_split = TextSplitter::new(cfg());

    let mut sources: Vec<Source> = Vec::new();
    // chars of the cards over max (report only): counted while the text is at hand,
    // so the texts are not all kept in memory at once
    let mut over: Vec<usize> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut stats = CutStats::default();

    // Without --cache the cuts still go to files for this run (pass 2 reads them back),
    // so no more than one source's cards are in memory at a time.
    // A cut that cannot be written (no space, no rights) stays in memory instead: the
    // cache only saves time, it never fails the run.
    let run_cache = out_dir.join(".cut_run");
    let cache_dir = cache.clone().unwrap_or_else(|| run_cache.clone());
    let _ = fs::create_dir_all(&cache_dir);
    let params = format!("cut1|{splitter}|{min}|{max}|{hard_min}|{target}");
    let mut seen: HashMap<String, String> = HashMap::new(); // text hash -> source name
    let mut reused = 0usize;
    // pass 1: cut (or take from the cache) source by source; only what the library-wide
    // labelling needs stays in memory (metrics, navigation mark, source of each card)
    let mut cut_files: Vec<Cut> = Vec::new();
    let mut metrics: Vec<junk::Metrics> = Vec::new();
    let mut navs: Vec<Option<bool>> = Vec::new(); // Some(true) menu, Some(false) toc
    let mut card_src: Vec<usize> = Vec::new();
    let mut card_feed: Vec<bool> = Vec::new();

    for dir in &dirs {
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let meta: serde_json::Value = fs::read_to_string(dir.join("meta.json"))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        if meta["routed_to"] == "ocr" {
            skipped.push(format!("{name} (scan/OCR)"));
            continue;
        }
        let text = fs::read_to_string(dir.join("text.md")).expect("utf-8 text.md");
        if text.trim().is_empty() {
            skipped.push(format!("{name} (empty)"));
            continue;
        }
        let hash = blake3::hash(text.as_bytes()).to_hex().to_string();
        if let Some(first) = seen.get(&hash) {
            skipped.push(format!("{name} (same text as {first})"));
            continue;
        }
        seen.insert(hash.clone(), name.clone());
        let input = meta["input"].as_str().unwrap_or("").to_string();
        let ext = Path::new(&input)
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let is_code = CODE_EXT.contains(&ext.as_str());

        let key = blake3::hash(format!("{params}|{is_code}|{hash}").as_bytes()).to_hex().to_string();
        let cache_file = cache_dir.join(format!("{key}.json"));
        let mut saved = true; // false: the cut could not be written and stays in memory
        let cached: Option<Vec<CutCard>> = fs::read(&cache_file).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let cut = match cached {
            Some(v) => {
                reused += 1;
                v
            }
            None => {
                let v = cut_source(&text, is_code, &splitter, (min, max, hard_min, target), &md_split, &txt_split, &mut stats);
                // write + rename: a half-written file is never read as a cut
                let tmp = cache_file.with_extension("tmp");
                if fs::write(&tmp, serde_json::to_vec(&v).unwrap()).and_then(|_| fs::rename(&tmp, &cache_file)).is_err() {
                    let _ = fs::remove_file(&tmp);
                    saved = false;
                }
                v
            }
        };
        over.extend(cut.iter().map(|c| text[c.start..c.end].chars().count()).filter(|&n| n > max));
        let feed_n = cut.iter().filter(|c| c.layer == Layer::Feed).count();
        let si = sources.len();
        for c in &cut {
            metrics.push(c.m);
            navs.push(match c.nav.as_deref() {
                Some("menu") => Some(true),
                Some("toc") => Some(false),
                _ => None,
            });
            card_src.push(si);
            card_feed.push(c.layer == Layer::Feed);
        }
        sources.push(Source {
            name: name.clone(),
            text_file: dir.join("text.md").to_string_lossy().into_owned(),
            input,
            kind: if is_code { "code" } else { "markdown" },
            bytes: text.len(),
            blake3: hash,
            cards: cut.len(),
            feed_cards: feed_n,
            reference_cards: cut.len() - feed_n,
        });
        cut_files.push(if saved { Cut::File(cache_file) } else { Cut::Mem(cut) });
    }
    // the cache keeps only the cuts of this run's sources (others are cut again if they come back)
    if cache.is_some() {
        let used: std::collections::HashSet<&PathBuf> = cut_files.iter().filter_map(|c| match c { Cut::File(f) => Some(f), Cut::Mem(_) => None }).collect();
        for e in fs::read_dir(&cache_dir).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            if n.ends_with(".json") && !used.contains(&e.path()) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
    let t_cut = t0.elapsed();

    let feed_n = card_feed.iter().filter(|&&f| f).count();
    let n_cards = metrics.len();

    // ---- junk flagging (metrics on text[start..end]) ----
    let t_junk = Instant::now();
    junk::finish(&mut metrics, &card_src);
    let is_code: Vec<bool> = card_src.iter().map(|&si| sources[si].kind == "code").collect();
    let flags = junk::classify(&metrics, &is_code, &rules);
    let t_junk = t_junk.elapsed();

    // ---- cards.json, pass 2: streamed source by source, cards read back from their cut files ----
    let mut reason_n: HashMap<&str, usize> = HashMap::new();
    let mut junk_n = 0usize;
    {
        use std::io::Write;
        let head = CardsHead {
            converted_dir: conv.to_string_lossy().into_owned(),
            chunk_chars: [min, max],
            hard_min,
            labelling: format!(
                "junk = padding: runs>={} & tokens<{}; repetitive: z_len>{} (0=off); repetitive_pct: {}% (0=off). marks: toc >={} leaders or linked contents; image_page; menu",
                rules.runs, rules.max_tokens, rules.z_len, rules.pct, rules.toc_leaders
            ),
            splitter: &splitter,
            target,
            sources: &sources,
        };
        // the same bytes serde writes for the whole file: the head object without its
        // closing brace, then the cards array
        let mut head = serde_json::to_vec(&head).unwrap();
        head.pop();
        let tmp = out_dir.join("cards.json.tmp");
        let mut w = std::io::BufWriter::new(fs::File::create(&tmp).expect("cards.json"));
        w.write_all(&head).unwrap();
        w.write_all(b",\"cards\":[").unwrap();
        let mut flags = flags.into_iter();
        let mut id = 0usize;
        for (si, f) in cut_files.into_iter().enumerate() {
            let cut: Vec<CutCard> = match f {
                Cut::File(f) => serde_json::from_slice(&fs::read(&f).expect("cut file")).expect("cut file"),
                Cut::Mem(v) => v,
            };
            for (order, c) in cut.into_iter().enumerate() {
                let (mut reasons, is_junk) = flags.next().unwrap();
                let m = &metrics[id];
                let code = is_code[id];
                // navigation: site menus, linked book contents (not junk, own marks)
                match navs[id] {
                    Some(true) => reasons.push("menu"),
                    Some(false) if !reasons.contains(&"toc") => reasons.push("toc"),
                    _ => {}
                }
                for r in &reasons {
                    *reason_n.entry(r).or_default() += 1;
                }
                junk_n += is_junk as usize;
                let card = Card {
                    id,
                    source: sources[si].name.clone(),
                    start: c.start,
                    end: c.end,
                    order,
                    heading_path: c.heading_path,
                    layer: c.layer,
                    cut_level: c.cut_level,
                    end_level: c.end_level,
                    junk: is_junk,
                    toc: reasons.contains(&"toc"),
                    image_page: reasons.contains(&"image_page"),
                    menu: reasons.contains(&"menu"),
                    junk_info: JunkInfo {
                        score: (m.runs * 1e4).round() / 1e4,
                        run_share: (m.runs * 1e4).round() / 1e4,
                        ratio: (m.ratio * 1e4).round() / 1e4,
                        z_len: (m.z_len * 100.0).round() / 100.0,
                        tokens: m.tokens,
                        noise: if code { 0.0 } else { (junk::noise(m) * 1e3).round() / 1e3 },
                        reasons,
                    },
                };
                if id > 0 {
                    w.write_all(b",").unwrap();
                }
                serde_json::to_writer(&mut w, &card).unwrap();
                id += 1;
            }
        }
        assert_eq!(id, n_cards, "cut files changed during the run");
        w.write_all(b"]}").unwrap();
        w.flush().unwrap();
        drop(w);
        fs::rename(&tmp, out_dir.join("cards.json")).expect("cards.json");
    }
    let _ = fs::remove_dir_all(&run_cache);

    let total = t0.elapsed();

    // ---- summary ----
    let ref_total = n_cards - feed_n;
    println!("converted dir : {}", conv.display());
    println!("out           : {}", out_dir.display());
    println!("sources       : {}  (skipped: {})", sources.len(), if skipped.is_empty() { "none".into() } else { skipped.join(", ") });
    if cache.is_some() {
        println!("cache         : {reused} sources reused, {} cut", sources.len() - reused);
    }
    println!("cards total   : {}   feed: {}   reference: {}", n_cards, feed_n, ref_total);
    println!("chunk size    : {min}..{max} chars, hard-min {hard_min}");
    if splitter == "textsplitter" {
        println!("splitter      : text-splitter + post-merge; cards before merge {}, after {}", stats.raw_cards, n_cards);
    } else {
        println!("splitter      : own, tie-break {}", if target == 0 { "latest".to_string() } else { format!("nearest {target}") });
        println!("forced cuts   : {} (layer edges)", stats.forced_cuts);
        let lv: Vec<String> = (0..7).rev().filter(|&l| cutter::LEVEL_NAMES[l] != "-")
            .map(|l| format!("{} {}", cutter::LEVEL_NAMES[l], stats.cut_levels[l])).collect();
        println!("cuts by level : {}", lv.join(", "));
    }
    if !over.is_empty() {
        println!("cards over max ({max}): {}  (largest {} chars)", over.len(), over.iter().max().unwrap());
    }
    let mut rn: Vec<_> = reason_n.iter().collect();
    rn.sort();
    println!("classify      : {}; junk {junk_n}; pass {:.0} ms",
        rn.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", "), t_junk.as_secs_f64() * 1e3);
    println!("time          : cut {:.2} s, total {:.2} s", t_cut.as_secs_f64(), total.as_secs_f64());
    println!();
    println!("{:<22} {:>9} {:>7} {:>6} {:>6}  kind", "source", "bytes", "cards", "feed", "ref");
    for s in &sources {
        println!("{:<22} {:>9} {:>7} {:>6} {:>6}  {}", s.name, s.bytes, s.cards, s.feed_cards, s.reference_cards, s.kind);
    }
}
