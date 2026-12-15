//! junkprobe: measures cheap "repetitiveness / randomness" signals per card.
//! Measurement only — writes nothing but a text report to stdout.
//!
//! Usage: junkprobe [cards.json]

use std::collections::HashMap;
use std::fs;
use std::hint::black_box;
use std::io::Write;
use std::time::Instant;

use rb_cards::junk;

use rayon::prelude::*;
use serde::Deserialize;

#[derive(Deserialize)]
struct CardsFile {
    sources: Vec<Src>,
    cards: Vec<Card>,
}
#[derive(Deserialize)]
struct Src {
    name: String,
    text_file: String,
}
#[derive(Deserialize)]
struct Card {
    source: String,
    start: usize,
    end: usize,
    layer: String,
}

fn entropy(s: &str, counts: &mut HashMap<char, u32>) -> f64 {
    counts.clear();
    let mut n = 0u32;
    for c in s.chars() {
        *counts.entry(c).or_insert(0) += 1;
        n += 1;
    }
    let n = n as f64;
    counts.values().map(|&k| { let p = k as f64 / n; -p * p.log2() }).sum()
}

/// share of chars inside runs (>=4) of the same char; leading indentation skipped
fn run_share(s: &str) -> f64 {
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
                if run >= 4 { in_runs += run; }
                run = 1;
                prev = Some(c);
            }
        }
        if run >= 4 { in_runs += run; }
        total += 1; // the newline
    }
    if total == 0 { 0.0 } else { in_runs as f64 / total as f64 }
}

fn pct(v: &mut Vec<f64>, p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f64 * p).round() as usize]
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dump = args.iter().position(|a| a == "--dump").map(|i| args[i + 1].clone());
    let path = args.iter().skip(1).find(|a| a.ends_with(".json")).cloned().unwrap_or_else(|| "out/cards.json".into());
    let cf: CardsFile = serde_json::from_slice(&fs::read(&path).expect("cards.json")).unwrap();
    let texts: HashMap<String, String> = cf
        .sources
        .iter()
        .map(|s| (s.name.clone(), fs::read_to_string(&s.text_file).expect("text.md")))
        .collect();
    let slices: Vec<&str> = cf.cards.iter().map(|c| &texts[&c.source][c.start..c.end]).collect();
    let n = slices.len();
    if let Some(dump) = dump {
        // per-card junk metrics as TSV (same code as the flagging pass)
        let src_ix: HashMap<&str, usize> = cf.sources.iter().enumerate().map(|(i, s)| (s.name.as_str(), i)).collect();
        let source: Vec<usize> = cf.cards.iter().map(|c| src_ix[c.source.as_str()]).collect();
        let t = Instant::now();
        let m = junk::compute(&slices, &source);
        eprintln!("junk::compute: {:.1} ms for {n} cards", t.elapsed().as_secs_f64() * 1e3);
        let mut o = String::from("id\tsource\tlayer\tchars\ttext_bytes\tratio\truns\tdot_leaders\tz_src\tz_len\n");
        for (i, c) in cf.cards.iter().enumerate() {
            let x = m[i];
            o.push_str(&format!("{i}\t{}\t{}\t{}\t{}\t{:.5}\t{:.5}\t{}\t{:.3}\t{:.3}\n", c.source, c.layer, x.chars, x.text_bytes, x.ratio, x.runs, x.dot_leaders, x.z_src, x.z_len));
        }
        fs::write(&dump, o).unwrap();
        return;
    }
    let bytes: usize = slices.iter().map(|s| s.len()).sum();
    let mut out = String::new();
    macro_rules! p { ($($t:tt)*) => { out.push_str(&format!($($t)*)); out.push('\n'); } }
    p!("junkprobe on {path}: {n} cards (feed + reference), {:.1} MB of card text", bytes as f64 / 1e6);
    p!("single thread, release build, file reading excluded; reusable compressor contexts\n");

    let mut buf = vec![0u8; 64 * 1024];
    let timed = |name: &str, out: &mut String, f: &mut dyn FnMut(&str) -> f64| -> Vec<f64> {
        let t = Instant::now();
        let v: Vec<f64> = slices.iter().map(|s| f(s)).collect();
        let el = t.elapsed();
        out.push_str(&format!(
            "{name:<28} total {:>8.1} ms   {:>6.2} µs/card   {:>6.0} MB/s\n",
            el.as_secs_f64() * 1e3,
            el.as_secs_f64() * 1e6 / n as f64,
            bytes as f64 / 1e6 / el.as_secs_f64()
        ));
        v
    };

    let mut z1 = zstd::bulk::Compressor::new(1).unwrap();
    let r_z1 = timed("zstd level 1", &mut out, &mut |s| {
        z1.compress_to_buffer(s.as_bytes(), &mut buf[..]).unwrap() as f64 / s.len() as f64
    });
    let mut z3 = zstd::bulk::Compressor::new(3).unwrap();
    let r_z3 = timed("zstd level 3", &mut out, &mut |s| {
        z3.compress_to_buffer(s.as_bytes(), &mut buf[..]).unwrap() as f64 / s.len() as f64
    });
    let mut fl = flate2::Compress::new(flate2::Compression::fast(), false);
    let r_fl = timed("deflate fast (flate2 raw)", &mut out, &mut |s| {
        fl.reset();
        fl.compress(s.as_bytes(), &mut buf, flate2::FlushCompress::Finish).unwrap();
        fl.total_out() as f64 / s.len() as f64
    });
    let r_lz = timed("lz4 (lz4_flex block)", &mut out, &mut |s| {
        lz4_flex::block::compress_into(s.as_bytes(), &mut buf).unwrap() as f64 / s.len() as f64
    });
    let mut counts = HashMap::new();
    let r_ent = timed("char entropy (bits/char)", &mut out, &mut |s| entropy(s, &mut counts));
    let r_run = timed("runs >=4 share", &mut out, &mut |s| run_share(s));

    // rayon zstd-1
    let t = Instant::now();
    let par: Vec<f64> = slices
        .par_iter()
        .map_init(
            || (zstd::bulk::Compressor::new(1).unwrap(), vec![0u8; 64 * 1024]),
            |(c, b), s| c.compress_to_buffer(s.as_bytes(), &mut b[..]).unwrap() as f64 / s.len() as f64,
        )
        .collect();
    let el = t.elapsed();
    black_box(&par);
    p!("{:<28} total {:>8.1} ms   {:>6.2} µs/card (wall, {} threads)", "zstd level 1, rayon", el.as_secs_f64() * 1e3, el.as_secs_f64() * 1e6 / n as f64, rayon::current_num_threads());
    assert_eq!(par, r_z1);

    // correlation between measures (Pearson) vs zstd-1
    let corr = |a: &[f64], b: &[f64]| {
        let (ma, mb) = (a.iter().sum::<f64>() / a.len() as f64, b.iter().sum::<f64>() / b.len() as f64);
        let (mut sab, mut saa, mut sbb) = (0.0, 0.0, 0.0);
        for (x, y) in a.iter().zip(b) { sab += (x - ma) * (y - mb); saa += (x - ma).powi(2); sbb += (y - mb).powi(2); }
        sab / (saa * sbb).sqrt()
    };
    p!("\ncorrelation with zstd-1 ratio: zstd-3 {:.3}, deflate {:.3}, lz4 {:.3}, entropy {:.3}, runs {:.3}",
        corr(&r_z1, &r_z3), corr(&r_z1, &r_fl), corr(&r_z1, &r_lz), corr(&r_z1, &r_ent), corr(&r_z1, &r_run));
    let mut all = r_z1.clone();
    p!("zstd-1 ratio overall: p5 {:.3}  median {:.3}  p95 {:.3}", pct(&mut all, 0.05), pct(&mut all, 0.5), pct(&mut all, 0.95));

    // per source
    p!("\nper source (feed + reference)        zstd-1 ratio              entropy bits/char         runs>=4 p95");
    p!("{:<20} {:>6}   {:>6} {:>6} {:>6}    {:>6} {:>6} {:>6}    {:>6}", "source", "cards", "p5", "med", "p95", "p5", "med", "p95", "");
    let mut names: Vec<&str> = cf.sources.iter().map(|s| s.name.as_str()).collect();
    names.sort();
    for name in names {
        let idx: Vec<usize> = (0..n).filter(|&i| cf.cards[i].source == name).collect();
        if idx.is_empty() { continue; }
        let mut a: Vec<f64> = idx.iter().map(|&i| r_z1[i]).collect();
        let mut e: Vec<f64> = idx.iter().map(|&i| r_ent[i]).collect();
        let mut r: Vec<f64> = idx.iter().map(|&i| r_run[i]).collect();
        p!("{:<20} {:>6}   {:>6.3} {:>6.3} {:>6.3}    {:>6.2} {:>6.2} {:>6.2}    {:>6.3}", name, idx.len(),
            pct(&mut a, 0.05), pct(&mut a, 0.5), pct(&mut a, 0.95),
            pct(&mut e, 0.05), pct(&mut e, 0.5), pct(&mut e, 0.95), pct(&mut r, 0.95));
    }

    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| r_z1[a].partial_cmp(&r_z1[b]).unwrap());
    let show = |out: &mut String, title: &str, ids: &[usize]| {
        out.push_str(&format!("\n==== {title} ====\n"));
        for (k, &i) in ids.iter().enumerate() {
            let c = &cf.cards[i];
            let ex: String = slices[i].chars().take(200).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
            out.push_str(&format!("\n[{}] {} {} · zstd1 {:.3} · entropy {:.2} · runs {:.3} · {} chars\n{}\n",
                k + 1, c.source, c.layer, r_z1[i], r_ent[i], r_run[i], slices[i].chars().count(), ex));
        }
    };
    show(&mut out, "8 lowest zstd-1 ratio (most repetitive)", &order[..8]);
    show(&mut out, "8 highest zstd-1 ratio (most random)", &order[n - 8..]);

    std::io::stdout().write_all(out.as_bytes()).unwrap();
}
