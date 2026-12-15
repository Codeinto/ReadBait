pub mod clean;
pub mod djvu;
pub mod docs;
pub mod layout;
pub mod lexicon;
pub mod ocr;
pub mod outline;
pub mod out;
pub mod pagekind;
pub mod pdf;
pub mod pdfimg;
pub mod tables;

use anyhow::Result;
use regex::Regex;
use std::path::Path;

/// Replace markdown image links `![..](path)` (written by a library into `dir`)
/// with sequential placeholder tokens, moving the files into out/images.
pub fn relink_md_images(md: &str, dir: &Path, out: &mut out::Out) -> Result<String> {
    let re = Regex::new(r"!\[[^\]]*\]\(([^)\s]+)[^)]*\)").unwrap();
    let mut err = None;
    let s = re
        .replace_all(md, |c: &regex::Captures| {
            let src = &c[1];
            let p = if Path::new(src).is_absolute() { Path::new(src).to_path_buf() } else { dir.join(src) };
            let p = if p.exists() { p } else { dir.join(Path::new(src).file_name().unwrap_or_default()) };
            match std::fs::read(&p) {
                Ok(b) => match out.save_bytes(&b, src) {
                    Ok(t) => format!("\n\n{t}\n\n"),
                    Err(e) => {
                        err = Some(e);
                        String::new()
                    }
                },
                Err(_) => format!("\n\n{}\n\n", out.missing(src)),
            }
        })
        .into_owned();
    if let Some(e) = err {
        return Err(e);
    }
    Ok(s)
}

/// Make image ids follow reading order: renumber tokens by first appearance in `text`,
/// rename files in <dir>/images accordingly; images never referenced get tokens appended
/// at the end (so tokens == files always holds).
pub fn renumber_images(text: &str, dir: &Path) -> Result<String> {
    let imgdir = dir.join("images");
    if !imgdir.exists() {
        return Ok(text.to_string());
    }
    let tok = Regex::new(r"\{\{img:(\d{6})\}\}").unwrap();
    let mut files: std::collections::BTreeMap<String, std::path::PathBuf> = Default::default();
    for e in std::fs::read_dir(&imgdir)? {
        let p = e?.path();
        if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
            if stem.len() == 6 && stem.chars().all(|c| c.is_ascii_digit()) {
                files.insert(stem.to_string(), p);
            }
        }
    }
    let mut order: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for c in tok.captures_iter(text) {
        if seen.insert(c[1].to_string()) {
            order.push(c[1].to_string());
        }
    }
    let mut text = text.to_string();
    let unreferenced: Vec<String> = files.keys().filter(|k| !seen.contains(*k)).cloned().collect();
    for k in &unreferenced {
        text.push_str(&format!("\n{}\n", out::token(k)));
        order.push(k.clone());
    }
    let map: std::collections::HashMap<String, String> =
        order.iter().enumerate().map(|(i, old)| (old.clone(), format!("{:06}", i + 1))).collect();
    if map.iter().all(|(a, b)| a == b) {
        return Ok(text);
    }
    // two-phase rename to avoid collisions
    for (old, p) in &files {
        if let Some(new) = map.get(old) {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("png");
            std::fs::rename(p, imgdir.join(format!("tmp_{new}.{ext}")))?;
        }
    }
    for e in std::fs::read_dir(&imgdir)? {
        let p = e?.path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if let Some(rest) = name.strip_prefix("tmp_") {
            std::fs::rename(&p, imgdir.join(rest))?;
        }
    }
    let out = tok.replace_all(&text, |c: &regex::Captures| match map.get(&c[1]) {
        Some(n) => out::token(n),
        None => c[0].to_string(), // token without a file (missing remote image): keep
    });
    Ok(out.into_owned())
}
