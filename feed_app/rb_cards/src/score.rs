//! Per-source title cleanup and chapter extraction from heading paths.

use std::path::Path;

pub fn title_of(input: &str, fallback: &str) -> String {
    let stem = Path::new(input).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut t = stem.split(" -- ").next().unwrap_or("").to_string();
    if let Some(i) = t.find('{') {
        t.truncate(i);
    }
    let t = t.replace(['_', '-'], " ").split_whitespace().collect::<Vec<_>>().join(" ");
    let t = if t.is_empty() { fallback.to_string() } else { t };
    if t.chars().count() > 60 {
        t.chars().take(58).collect::<String>() + "…"
    } else {
        t
    }
}

pub fn chapters(title: &str, paths: &[&Vec<String>]) -> Vec<(usize, String)> {
    const MAX_DEPTH: usize = 3;
    let clean: Vec<Vec<&str>> = paths
        .iter()
        .map(|raw| {
            let mut hp: Vec<&str> = Vec::new();
            for h in raw.iter() {
                if hp.last() != Some(&h.as_str()) && !title.starts_with(h.as_str()) {
                    hp.push(h);
                }
            }
            hp
        })
        .collect();
    let starts_at = |d: usize| -> Vec<(usize, String)> {
        let mut v = Vec::new();
        let mut prev: Option<&[&str]> = None;
        for (pos, hp) in clean.iter().enumerate() {
            let k = &hp[..hp.len().min(d + 1)];
            if prev != Some(k) {
                v.push((pos, k.last().map_or(String::new(), |s| s.to_string())));
                prev = Some(k);
            }
        }
        v
    };
    let mut out = vec![(0, String::new())];
    for d in 0..MAX_DEPTH {
        let v = starts_at(d);
        if v.len() > 1 {
            out = v;
            break;
        }
    }
    if out.first().map(|c| c.0) != Some(0) {
        out.insert(0, (0, String::new()));
    }
    out
}
