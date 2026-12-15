//! Lean pure-Rust mobile OCR for ReadBait (scanned PDFs and scanned DjVus).
//!
//! Produces the exact same output contract as `rb-convert`:
//!   `<outdir>/text.md` + `<outdir>/images/000001.png` + `<outdir>/meta.json`
//! so `cards_proto`, `feed_data`, and `feed_app` (desktop & Android) treat OCR'd
//! scans identically to native PDFs/EPUBs.
//!
//! Supports `--gentle` (low OS priority, capped CPU threads, inter-page yield, 0% GPU),
//! live `RB_OCR_PROGRESS <done> <total>` stdout lines, and `--resume` per-page checkpointing
//! so the UI can pause, reorder the queue, and resume without losing already-OCR'd pages.

pub mod chop;
pub mod engine;
pub mod reconcile;
pub mod render;
pub mod script;

use anyhow::{Result, anyhow};
use engine::OcrEngine;
use crate::pagekind::Kind;
use crate::{clean, layout, out::Out};
use std::collections::VecDeque;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct OcrConfig {
    /// Rasterization DPI (200 DPI = fast & low RAM for phone + desktop; 300 for tiny print).
    pub dpi: u32,
    /// Optional path to models folder (`det.onnx`, `rec.onnx`, `dict.txt`).
    pub models_dir: Option<PathBuf>,
    /// Minimum CTC confidence (0.0..=1.0) below which unreadable lines are chopped as images.
    pub min_conf: f32,
    /// Whether to chop figures, formulas, and unreadable regions into `images/NNNNNN.png`.
    pub chop: bool,
    /// Optional 0-based `[start, end)` page slice (for quick tests).
    pub page_range: Option<(usize, usize)>,
    /// Gentle background mode: low OS priority (`nice +15`), capped threads (<= 2), inter-page yield.
    pub gentle: bool,
    /// Optional explicit CPU thread cap for `rten` (overrides gentle default).
    pub threads: Option<usize>,
    /// Yield duration between pages in milliseconds (prevents phone thermal/UI stutter).
    pub yield_ms: u64,
    /// Resume from `<outdir>/_ocr_ckpt/pages.jsonl` and write per-page checkpoints.
    pub resume: bool,
    /// Emit `RB_OCR_PROGRESS <done> <total>` lines to stdout after every page.
    pub progress: bool,
    /// OCR every page, even those with real text or a good text layer (PDF).
    pub all_pages: bool,
    /// Read the suspicious lines of a text layer again and keep the better words.
    pub reconcile: bool,
}

impl Default for OcrConfig {
    fn default() -> Self {
        let gentle = std::env::var("RB_OCR_GENTLE")
            .is_ok_and(|v| !v.is_empty() && v != "0" && v != "false");
        Self {
            dpi: 200,
            models_dir: None,
            min_conf: 0.72,
            chop: true,
            page_range: None,
            gentle,
            threads: None,
            yield_ms: if gentle { 25 } else { 0 },
            resume: false,
            progress: false,
            all_pages: false,
            reconcile: true,
        }
    }
}

/// One rasterized page ready for OCR.
pub struct PageImage {
    pub page_index: usize,
    pub rgb: image::RgbImage,
    pub dpi: u32,
}

pub struct OcrSummary {
    pub pages: usize,
    pub ocr_pages: usize,
    pub mean_conf: f32,
    pub stats: chop::ChopStats,
    pub time_s: f64,
}

#[derive(Serialize, Deserialize)]
struct CkptLine {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    size: f32,
    text: String,
    token: bool,
}

#[derive(Serialize, Deserialize)]
struct CkptPage {
    pi: usize,
    width: f32,
    lines: Vec<CkptLine>,
    chopped_images: usize,
    chopped_formulas: usize,
    chopped_unreadable: usize,
    rejected_small_or_symbol: usize,
    #[serde(default)]
    chopped_tables: usize,
    conf_sum: f64,
    conf_n: usize,
    n_images: usize,
    new_crops: Vec<(u64, String)>,
}

fn apply_throttling(cfg: &OcrConfig) {
    // Cap rten worker threads before any Model runs so background OCR never saturates all phone cores.
    let cap = cfg.threads.or_else(|| {
        if cfg.gentle {
            let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
            Some((cores / 2).clamp(1, 2))
        } else {
            None
        }
    });
    if let Some(n) = cap {
        if std::env::var_os("RTEN_NUM_THREADS").is_none() {
            // Safe: called once at startup before any worker threads exist.
            unsafe { std::env::set_var("RTEN_NUM_THREADS", n.max(1).to_string()) };
        }
    }
    #[cfg(unix)]
    if cfg.gentle {
        unsafe extern "C" {
            fn setpriority(which: i32, who: u32, prio: i32) -> i32;
        }
        // PRIO_PROCESS = 0; nice +15 keeps UI/compositor strictly ahead of background OCR.
        unsafe {
            let _ = setpriority(0, 0, 15);
        }
    }
}

fn emit_progress(enabled: bool, done: usize, total: usize) {
    if enabled {
        println!("RB_OCR_PROGRESS {done} {total}");
        let _ = std::io::stdout().flush();
    }
}

/// Converts a scanned PDF or DjVu into ReadBait's `<outdir>/{text.md, images/, meta.json}` contract.
/// Streams one page at a time to keep peak RAM low enough for phones.
pub fn ocr_document(input: &Path, outdir: &Path, cfg: &OcrConfig) -> Result<OcrSummary> {
    let t0 = Instant::now();
    apply_throttling(cfg);

    let mut engine: Option<OcrEngine> = None; // loaded at the first page that needs it
    let mut out = Out::new(outdir)?;
    let doc = render::DocSource::open(input)?;
    let total_pages = doc.page_count();
    if total_pages == 0 {
        return Err(anyhow!("document has 0 pages: {}", input.display()));
    }
    // page by page: real text and good scan layers are taken as they are, only
    // the rest is OCR'd (DjVu: every page is a scan, with a usable layer or not)
    let (kinds, texts): (Vec<Kind>, Vec<String>) = match &doc {
        _ if cfg.all_pages => (vec![Kind::Ocr; total_pages], Vec::new()),
        render::DocSource::Pdf { .. } => crate::pagekind::classify_pdf_texts(input)?,
        render::DocSource::DjVu { .. } => crate::djvu::page_kinds_texts(input)?,
    };
    if kinds.len() != total_pages {
        return Err(anyhow!("page count mismatch: {} kinds for {total_pages} pages", kinds.len()));
    }
    // DjVu layer lines come from the text zones, read at the size of each render
    let djvu_doc = match &doc {
        render::DocSource::DjVu { .. } if kinds.contains(&Kind::ScanLayer) => Some(crate::djvu::open(input)?),
        _ => None,
    };
    // words of the book (text and layer pages) + dictionaries: to check layer lines
    // (also for OCR pages: lost ligatures put back)
    let lexicon = (cfg.reconcile && kinds.iter().any(|k| *k != Kind::Text))
        .then(|| crate::lexicon::Lexicon::new(texts.iter().zip(&kinds).filter(|(_, k)| **k != Kind::Ocr).map(|(t, _)| t.as_str())));
    drop(texts);
    let (mut lines_checked, mut lines_fixed) = (0usize, 0usize);
    let mut layer_pages: VecDeque<(usize, layout::Page)> = VecDeque::new();

    let (start_p, end_p) = match cfg.page_range {
        Some((a, b)) => (a.min(total_pages), b.min(total_pages)),
        None => (0, total_pages),
    };
    if start_p >= end_p {
        return Err(anyhow!("empty page range {start_p}..{end_p} for {total_pages} pages"));
    }
    let span_total = end_p - start_p;

    let mut layout_pages: Vec<layout::Page> = Vec::with_capacity(span_total);
    let mut seen_crops: HashMap<u64, PathBuf> = HashMap::new();
    let mut total_stats = chop::ChopStats::default();
    let mut conf_sum = 0.0f64;
    let mut conf_n = 0usize;

    let ckpt_dir = outdir.join("_ocr_ckpt");
    let ckpt_file = ckpt_dir.join("pages.jsonl");
    let mut resume_from = start_p;

    if cfg.resume {
        std::fs::create_dir_all(&ckpt_dir)?;
        if ckpt_file.is_file() {
            if let Ok(f) = std::fs::File::open(&ckpt_file) {
                let mut valid_pages: Vec<CkptPage> = Vec::new();
                let mut valid_lines: Vec<String> = Vec::new();
                let mut dirty = false;
                for line in BufReader::new(f).lines().map_while(Result::ok) {
                    if let Ok(cp) = serde_json::from_str::<CkptPage>(&line) {
                        if cp.pi == start_p + valid_pages.len() {
                            valid_pages.push(cp);
                            valid_lines.push(line);
                        } else {
                            dirty = true;
                            break;
                        }
                    } else {
                        dirty = true;
                        break; // ignore truncated line from a sudden pause/kill
                    }
                }
                if dirty {
                    let tmp = ckpt_dir.join("pages.jsonl.tmp");
                    if let Ok(mut w) = std::fs::File::create(&tmp) {
                        for l in &valid_lines {
                            let _ = writeln!(w, "{l}");
                        }
                        let _ = w.flush();
                        let _ = std::fs::rename(&tmp, &ckpt_file);
                    }
                }
                for cp in valid_pages {
                    let lines = cp
                        .lines
                        .into_iter()
                        .map(|l| layout::Line {
                            x0: l.x0,
                            y0: l.y0,
                            x1: l.x1,
                            y1: l.y1,
                            size: l.size,
                            text: l.text,
                            token: l.token,
                        })
                        .collect();
                    layout_pages.push(layout::Page { width: cp.width, lines });
                    total_stats.chopped_images += cp.chopped_images;
                    total_stats.chopped_formulas += cp.chopped_formulas;
                    total_stats.chopped_unreadable += cp.chopped_unreadable;
                    total_stats.rejected_small_or_symbol += cp.rejected_small_or_symbol;
                    total_stats.chopped_tables += cp.chopped_tables;
                    conf_sum += cp.conf_sum;
                    conf_n += cp.conf_n;
                    out.n_images = out.n_images.max(cp.n_images);
                    for (k, rel) in cp.new_crops {
                        let p = outdir.join("images").join(rel);
                        if p.is_file() {
                            seen_crops.insert(k, p);
                        }
                    }
                }
                resume_from = start_p + layout_pages.len();
            }
        }
    }

    emit_progress(cfg.progress, resume_from - start_p, span_total);

    let mut ckpt_writer = if cfg.resume {
        Some(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(&ckpt_file)?,
        )
    } else {
        None
    };

    // Stream 1 page at a time: only ONE rasterized page buffer lives in RAM at once (phone-friendly!).
    for pi in resume_from..end_p {
        let kind = kinds[pi];
        // text / layer pages: pdfium lines, read a run of such pages at a time
        let layer = if kind == Kind::Ocr || djvu_doc.is_some() {
            None
        } else {
            if layer_pages.front().is_none_or(|p| p.0 != pi) {
                layer_pages.clear();
                let mut b = pi;
                while b < end_p && kinds[b] != Kind::Ocr && b - pi < 32 {
                    b += 1;
                }
                let skip = |i: usize| kinds[i] == Kind::ScanLayer;
                let (pages, _) = crate::pdf::pdfium_pages_opt(input, &mut out, Some((pi, b)), &skip)?;
                layer_pages.extend((pi..b).zip(pages));
            }
            layer_pages.pop_front().map(|p| p.1)
        };
        let mut p_conf_sum = 0.0f64;
        let mut p_conf_n = 0usize;
        let mut stats = chop::ChopStats::default();
        let (page_w, mut lines, cut) = match (kind, layer) {
            (Kind::Text, Some(p)) => {
                // vector text: no render, points scaled to the OCR pixels of this dpi
                let k = cfg.dpi as f32 / 72.0;
                let mut lines: Vec<layout::Line> = p.lines.into_iter().map(|l| scale_line(l, k)).collect();
                chop::normalize_sizes(&mut lines);
                (p.width * k, lines, None)
            }
            (_, layer) => {
                let page_img = doc.render_page(pi, cfg.dpi)?;
                let page_w = page_img.rgb.width() as f32;
                let layer = match &djvu_doc {
                    Some(dd) if kind == Kind::ScanLayer => {
                        let (w, h) = page_img.rgb.dimensions();
                        Some(layout::Page { width: page_w, lines: crate::djvu::layer_lines(dd, pi, w, h) })
                    }
                    _ => layer,
                };
                let mut tokens: Vec<layout::Line> = Vec::new();
                let text_lines = match layer {
                    Some(p) => {
                        // a scan with a good layer: its lines, the picture cut by `chop`
                        let k = page_w / p.width.max(1.0);
                        let (tok, txt): (Vec<_>, Vec<_>) = p.lines.into_iter().map(|l| scale_line(l, k)).partition(|l| l.token);
                        tokens = tok;
                        let mut tl: Vec<engine::TextLine> = txt
                            .into_iter()
                            .map(|l| engine::TextLine { x0: l.x0, y0: l.y0, x1: l.x1, y1: l.y1, text: l.text, conf: 1.0, det_score: 1.0, xs: Vec::new() })
                            .collect();
                        // lines of the layer that look wrong: read them again, keep the better words
                        if let Some(lx) = &lexicon {
                            let bad: Vec<usize> = (0..tl.len()).filter(|&i| reconcile::suspicious(&tl[i].text, lx)).collect();
                            if !bad.is_empty() {
                                if engine.is_none() {
                                    engine = Some(OcrEngine::load(cfg.models_dir.as_deref())?);
                                }
                                let (pw, ph) = (page_img.rgb.width() as f32, page_img.rgb.height() as f32);
                                let boxes: Vec<(f32, f32, f32, f32, f32)> = bad
                                    .iter()
                                    .map(|&i| {
                                        let l = &tl[i];
                                        let h = (l.y1 - l.y0).max(4.0);
                                        ((l.x0 - h * 0.4).max(0.0), (l.y0 - h * 0.2).max(0.0), (l.x1 + h * 0.4).min(pw), (l.y1 + h * 0.2).min(ph), 1.0)
                                    })
                                    .collect();
                                let read = engine.as_ref().unwrap().recognize(&page_img.rgb, &boxes)?;
                                for (&i, r) in bad.iter().zip(read) {
                                    lines_checked += 1;
                                    let merged = reconcile::merge(&tl[i].text, &r.text, r.conf, lx);
                                    if merged == tl[i].text && std::env::var("RB_DEBUG_RECONCILE").is_ok() {
                                        eprintln!("SAME p{pi} why={:?} O: {}", reconcile::suspicious_why(&tl[i].text, lx), r.text);
                                    }
                                    if merged != tl[i].text {
                                        lines_fixed += 1;
                                        if std::env::var("RB_DEBUG_RECONCILE").is_ok() {
                                            eprintln!("p{pi} L: {}\n    O: {} ({:.2})\n    = {merged}", tl[i].text, r.text, r.conf);
                                        }
                                        tl[i].text = merged;
                                    }
                                }
                            }
                        }
                        tl
                    }
                    None => {
                        if engine.is_none() {
                            engine = Some(OcrEngine::load(cfg.models_dir.as_deref())?);
                        }
                        let eng = engine.as_ref().unwrap();
                        let boxes = eng.detect(&page_img.rgb)?;
                        let mut tl = eng.recognize(&page_img.rgb, &boxes)?;
                        // raised and sunk chars (RB_SCRIPTS=0: as read)
                        if std::env::var("RB_SCRIPTS").map_or(true, |v| v != "0") {
                            for l in &mut tl {
                                let t = script::mark(&page_img.rgb, l);
                                if t != l.text {
                                    if std::env::var("RB_DEBUG_SCRIPTS").is_ok() {
                                        eprintln!("SCRIPT p{pi} {:?}\n    -> {t:?}", l.text);
                                    }
                                    l.text = t;
                                }
                            }
                        }
                        for l in &tl {
                            if !l.text.is_empty() {
                                p_conf_sum += l.conf as f64;
                                p_conf_n += 1;
                            }
                        }
                        tl
                    }
                };
                let mut text_lines = text_lines;
                if let Some(lx) = &lexicon {
                    for l in &mut text_lines {
                        l.text = reconcile::ligatures(&l.text, lx);
                    }
                }
                let plan = chop::plan_page(&page_img.rgb, page_img.dpi, &text_lines, cfg);
                total_stats.merge(&plan.stats);
                stats = plan.stats;
                let mut lines = plan.lines;
                lines.extend(tokens);
                (page_w, lines, Some((page_img, plan.crops)))
            }
        };
        conf_sum += p_conf_sum;
        conf_n += p_conf_n;

        let mut new_crops: Vec<(u64, String)> = Vec::new();
        let (page_img, crops) = match cut {
            Some((i, c)) => (Some(i), c),
            None => (None, Vec::new()),
        };
        for crop in crops {
            let page_img = page_img.as_ref().unwrap();
            use std::hash::{Hash, Hasher};
            let dyn_img = chop::extract_crop(&page_img.rgb, &crop);
            let mut hs = std::collections::hash_map::DefaultHasher::new();
            dyn_img.width().hash(&mut hs);
            dyn_img.height().hash(&mut hs);
            dyn_img.as_bytes().hash(&mut hs);
            let key = hs.finish();

            let tok = if let Some(existing) = seen_crops.get(&key) {
                let (tok, dst) = out.reserve("png");
                if std::fs::hard_link(existing, &dst).is_err() {
                    std::fs::copy(existing, &dst)?;
                }
                tok
            } else {
                let (tok, dst) = out.reserve("png");
                Out::write_dyn_at(&dyn_img, &dst)?;
                if let Some(fname) = dst.file_name().and_then(|s| s.to_str()) {
                    new_crops.push((key, fname.to_string()));
                }
                seen_crops.insert(key, dst);
                tok
            };

            lines.push(layout::Line {
                x0: crop.x0 as f32,
                y0: crop.y0 as f32,
                x1: crop.x1 as f32,
                y1: crop.y1 as f32,
                size: 0.0,
                text: tok,
                token: true,
            });
        }

        if let Some(w) = &mut ckpt_writer {
            let rec = CkptPage {
                pi,
                width: page_w,
                lines: lines
                    .iter()
                    .map(|l| CkptLine {
                        x0: l.x0,
                        y0: l.y0,
                        x1: l.x1,
                        y1: l.y1,
                        size: l.size,
                        text: l.text.clone(),
                        token: l.token,
                    })
                    .collect(),
                chopped_images: stats.chopped_images,
                chopped_formulas: stats.chopped_formulas,
                chopped_unreadable: stats.chopped_unreadable,
                rejected_small_or_symbol: stats.rejected_small_or_symbol,
                chopped_tables: stats.chopped_tables,
                conf_sum: p_conf_sum,
                conf_n: p_conf_n,
                n_images: out.n_images,
                new_crops,
            };
            writeln!(w, "{}", serde_json::to_string(&rec)?)?;
            w.flush()?;
        }

        layout_pages.push(layout::Page { width: page_w, lines });

        emit_progress(cfg.progress, pi + 1 - start_p, span_total);

        // Gentle yield between pages so phone UI and thermals stay smooth.
        if cfg.yield_ms > 0 && pi + 1 < end_p {
            std::thread::sleep(Duration::from_millis(cfg.yield_ms));
        }
    }
    drop(ckpt_writer);

    // Ensure format counts are accurate even after a resumed run.
    if cfg.resume && out.n_images > 0 && out.formats.is_empty() {
        out.formats.insert("png".into(), out.n_images);
    }

    let ocr_pages = kinds[start_p..end_p].iter().filter(|k| **k == Kind::Ocr).count();
    // the document's own table of contents, pages counted from the first one done here
    let marks: Vec<crate::outline::Mark> = crate::outline::for_file(input, total_pages)
        .into_iter()
        .filter(|m| m.page >= start_p && m.page < end_p)
        .map(|m| crate::outline::Mark { page: m.page - start_p, ..m })
        .collect();
    let raw = layout::render_marked(&mut layout_pages, true, &marks, true);
    let t_extract = t0.elapsed();
    let (cleaned, clean_stats) = clean::clean(&raw);
    let final_text = crate::renumber_images(&cleaned, outdir)?;

    let mean_conf = if conf_n > 0 {
        (conf_sum / conf_n as f64) as f32 * 100.0
    } else {
        0.0
    };

    let meta = serde_json::json!({
        "converter": "rust/rb-ocr",
        "version": env!("CARGO_PKG_VERSION"),
        "input": input,
        "routed_to": "rb-ocr",
        "ocr_engine": "pp-ocrv5-mobile-rten",
        "ocr_dpi": cfg.dpi,
        "ocr_mean_conf": (mean_conf * 10.0).round() / 10.0,
        "ocr_chop": {
            "enabled": cfg.chop,
            "images": total_stats.chopped_images,
            "tables": total_stats.chopped_tables,
            "formulas": total_stats.chopped_formulas,
            "unreadable": total_stats.chopped_unreadable,
            "rejected_small_or_symbol": total_stats.rejected_small_or_symbol,
        },
        "clean": {
            "header_footer_lines_removed": clean_stats.header_footer_lines_removed,
            "page_numbers_removed": clean_stats.page_numbers_removed,
            "hyphens_joined": clean_stats.hyphens_joined,
        },
        "pages": total_pages,
        "ocr_pages": ocr_pages,
        "layer_lines_checked": lines_checked,
        "layer_lines_fixed": lines_fixed,
        "dictionaries": lexicon.as_ref().is_some_and(|l| l.has_dicts()),
        "page_kinds": crate::pagekind::codes(&kinds[start_p..end_p]),
        "time_extract_s": t_extract.as_secs_f64(),
        "time_s": t0.elapsed().as_secs_f64(),
        "gpu": false,
    });
    out.finish(&final_text, meta)?;
    let _ = std::fs::remove_dir_all(&ckpt_dir);

    Ok(OcrSummary {
        pages: total_pages,
        ocr_pages,
        mean_conf,
        stats: total_stats,
        time_s: t0.elapsed().as_secs_f64(),
    })
}

/// A pdfium line (points) in the pixels of a rendered page: `k` px per point.
fn scale_line(mut l: layout::Line, k: f32) -> layout::Line {
    l.x0 *= k;
    l.y0 *= k;
    l.x1 *= k;
    l.y1 *= k;
    // like OCR lines: the size is the box height (normalized per page later)
    l.size = if l.token { 0.0 } else { (l.y1 - l.y0).max(6.0) };
    l
}

const CLI_USAGE: &str = "\
rb-convert ocr — lean pure-Rust mobile OCR for scanned PDF & DjVu (ReadBait)

Usage:
  rb-convert ocr [options] <input.pdf|input.djvu> <outdir>

Options:
  --models <dir>   folder with det.onnx, rec.onnx, dict.txt (default: auto-detected)
  --dpi <N>        rasterization DPI (default: 200)
  --min-conf <F>   confidence 0..1 below which unreadable lines are chopped (default: 0.72)
  --no-chop        text only (skip figure/formula cropping)
  --pages <a..b>   0-based page range, e.g. 0..3
  --gentle         low-priority throttled background mode (nice +15, <=2 threads, yield)
  --threads <N>    cap CPU worker threads for rten
  --yield-ms <N>   milliseconds to yield between pages
  --resume         checkpoint each page in <outdir>/_ocr_ckpt/ and resume if present
  --progress       print `RB_OCR_PROGRESS <done> <total>` lines to stdout
  --all-pages      OCR every page (default for PDF: only scans without a good text layer;
                   text pages and good layers are taken as they are)
  --no-reconcile   take text layers as they are (default: lines with non-words are
                   read again and the better words kept)";

fn parse_range(s: &str) -> Result<(usize, usize)> {
    let Some((a, b)) = s.split_once("..") else {
        anyhow::bail!("invalid --pages '{s}' (expected a..b)");
    };
    let a = if a.is_empty() { 0 } else { a.parse()? };
    let b = if b.is_empty() { usize::MAX } else { b.parse()? };
    Ok((a, b))
}

/// CLI entrypoint for `rb-convert ocr [options] <input> <outdir>`.
pub fn run_cli(args: &[String]) -> Result<()> {
    if args.is_empty() || args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{CLI_USAGE}");
        return Ok(());
    }

    let mut cfg = OcrConfig::default();
    let mut pos: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let next = |i: &mut usize, f: &str| -> Result<String> {
            *i += 1;
            args.get(*i).cloned().ok_or_else(|| anyhow!("missing value for {f}"))
        };
        match a {
            "--models" => cfg.models_dir = Some(PathBuf::from(next(&mut i, "--models")?)),
            "--dpi" => cfg.dpi = next(&mut i, "--dpi")?.parse()?,
            "--min-conf" => cfg.min_conf = next(&mut i, "--min-conf")?.parse()?,
            "--no-chop" => cfg.chop = false,
            "--pages" => cfg.page_range = Some(parse_range(&next(&mut i, "--pages")?)?),
            "--gentle" => {
                cfg.gentle = true;
                if cfg.yield_ms == 0 {
                    cfg.yield_ms = 25;
                }
            }
            "--threads" => cfg.threads = Some(next(&mut i, "--threads")?.parse()?),
            "--yield-ms" => cfg.yield_ms = next(&mut i, "--yield-ms")?.parse()?,
            "--resume" => cfg.resume = true,
            "--progress" => cfg.progress = true,
            "--all-pages" => cfg.all_pages = true,
            "--no-reconcile" => cfg.reconcile = false,
            _ if a.starts_with("--") => anyhow::bail!("unknown option {a}\n\n{CLI_USAGE}"),
            _ => pos.push(args[i].clone()),
        }
        i += 1;
    }

    if pos.len() != 2 {
        anyhow::bail!("{CLI_USAGE}");
    }
    let input = Path::new(&pos[0]);
    let outdir = Path::new(&pos[1]);
    let sum = ocr_document(input, outdir, &cfg)?;
    eprintln!(
        "ocr: {} ({}/{} pages, conf {:.1}%, chopped: {} img ({} tables) / {} formula / {} unreadable, rejected {}, {:.2}s)",
        input.file_name().unwrap_or_default().to_string_lossy(),
        sum.ocr_pages,
        sum.pages,
        sum.mean_conf,
        sum.stats.chopped_images,
        sum.stats.chopped_tables,
        sum.stats.chopped_formulas,
        sum.stats.chopped_unreadable,
        sum.stats.rejected_small_or_symbol,
        sum.time_s
    );
    Ok(())
}
