//! Lean figure, formula, and unreadable-region chopper.
//!
//! 1. **Figures / charts / diagrams**: built directly from `(page ink mask) − (DBNet text boxes)`.
//!    Any large non-text ink cluster becomes a clean image crop (never bleeds into headers/authors!).
//! 2. **Display formulas / unreadable lines**: recognized lines with low CTC confidence or strong
//!    formula patterns get grouped and cropped into `{{img:NNNNNN}}`.
//! 3. **Anti-standalone-symbol guard**: strictly rejects tiny dust, thin rules, scan borders,
//!    arXiv side stamps, page numbers, and isolated 1–3 char symbols.

use super::OcrConfig;
use super::engine::TextLine;
use image::{DynamicImage, GrayImage, RgbImage};
use crate::layout::Line;
use std::collections::VecDeque;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChopReason {
    Image,
    Formula,
    Unreadable,
}

#[derive(Clone, Debug)]
pub struct CropBox {
    pub x0: u32,
    pub y0: u32,
    pub x1: u32,
    pub y1: u32,
    pub reason: ChopReason,
}

#[derive(Default, Clone, Debug)]
pub struct ChopStats {
    pub chopped_images: usize,
    pub chopped_formulas: usize,
    pub chopped_unreadable: usize,
    pub rejected_small_or_symbol: usize,
    /// tables among the images
    pub chopped_tables: usize,
}

impl ChopStats {
    pub fn merge(&mut self, other: &ChopStats) {
        self.chopped_images += other.chopped_images;
        self.chopped_formulas += other.chopped_formulas;
        self.chopped_unreadable += other.chopped_unreadable;
        self.rejected_small_or_symbol += other.rejected_small_or_symbol;
        self.chopped_tables += other.chopped_tables;
    }
}

pub struct PagePlan {
    pub lines: Vec<Line>,
    pub crops: Vec<CropBox>,
    pub stats: ChopStats,
}

fn estimate_bg_luma(rgb: &RgbImage) -> u8 {
    let (w, h) = rgb.dimensions();
    if w == 0 || h == 0 {
        return 255;
    }
    let mut samples = Vec::with_capacity(256);
    let sx = (w / 16).max(1) as usize;
    let sy = (h / 16).max(1) as usize;
    for y in (0..h as usize).step_by(sy) {
        for x in (0..w as usize).step_by(sx) {
            let p = rgb.get_pixel(x as u32, y as u32).0;
            samples.push(((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) as u8);
        }
    }
    samples.sort_unstable();
    samples[(samples.len() * 4 / 5).min(samples.len() - 1)].max(160)
}

#[inline]
fn is_ink(p: [u8; 3], thresh: u8) -> bool {
    ((p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000) < thresh as u32
}

struct InkMetrics {
    tx0: u32,
    ty0: u32,
    tx1: u32,
    ty1: u32,
    ink_ratio: f32,
    h_clusters: usize,
    v_clusters: usize,
}

fn measure_ink(rgb: &RgbImage, x0: u32, y0: u32, x1: u32, y1: u32, thresh: u8) -> Option<InkMetrics> {
    let (w, h) = rgb.dimensions();
    let (x0, x1) = (x0.min(w), x1.min(w));
    let (y0, y1) = (y0.min(h), y1.min(h));
    if x1 <= x0 + 2 || y1 <= y0 + 2 {
        return None;
    }
    let bw = (x1 - x0) as usize;
    let bh = (y1 - y0) as usize;
    let step = (bw.max(bh) / 360).max(1);
    let mut tx0 = u32::MAX;
    let mut ty0 = u32::MAX;
    let mut tx1 = 0u32;
    let mut ty1 = 0u32;
    let mut dark = 0usize;
    let mut sampled = 0usize;
    let mut col_hit = vec![false; bw.div_ceil(step)];
    let mut row_hit = vec![false; bh.div_ceil(step)];

    for (ri, y) in (y0..y1).step_by(step).enumerate() {
        for (ci, x) in (x0..x1).step_by(step).enumerate() {
            sampled += 1;
            if is_ink(rgb.get_pixel(x, y).0, thresh) {
                dark += 1;
                tx0 = tx0.min(x);
                ty0 = ty0.min(y);
                tx1 = tx1.max((x + step as u32).min(x1));
                ty1 = ty1.max((y + step as u32).min(y1));
                col_hit[ci] = true;
                row_hit[ri] = true;
            }
        }
    }
    if dark == 0 || tx1 <= tx0 || ty1 <= ty0 || sampled == 0 {
        return None;
    }
    let tight_area = ((tx1 - tx0) as f32 * (ty1 - ty0) as f32).max(1.0);
    let total_area = (bw as f32 * bh as f32).max(1.0);
    let ink_ratio = ((dark as f32 / sampled as f32) * (total_area / tight_area)).min(1.0);

    let count_runs = |hits: &[bool]| -> usize {
        let (mut runs, mut in_run, mut gap) = (0usize, false, 0usize);
        for &h in hits {
            if h {
                if !in_run {
                    runs += 1;
                    in_run = true;
                }
                gap = 0;
            } else if in_run {
                gap += 1;
                if gap >= 2 {
                    in_run = false;
                }
            }
        }
        runs
    };

    Some(InkMetrics {
        tx0,
        ty0,
        tx1,
        ty1,
        ink_ratio,
        h_clusters: count_runs(&col_hit),
        v_clusters: count_runs(&row_hit),
    })
}

/// Finds figure/diagram/illustration boxes directly from `page_ink − text_boxes`.
/// Works cleanly on both PDFs and DjVus without needing a second layout neural network.
fn find_figure_regions(
    rgb: &RgbImage,
    dpi: u32,
    ink_thresh: u8,
    text_lines: &[TextLine],
) -> Vec<(f32, f32, f32, f32)> {
    let (pw, ph) = rgb.dimensions();
    if pw < 64 || ph < 64 {
        return Vec::new();
    }
    // Downscale to ~4px grid (at 200 DPI) for ultra-fast morphology (~1-2 ms/page).
    let ds = ((dpi as f32 / 50.0).round() as u32).clamp(2, 8);
    let gw = pw.div_ceil(ds) as usize;
    let gh = ph.div_ceil(ds) as usize;

    let mut mask = vec![false; gw * gh];
    for gy in 0..gh {
        let y0 = (gy as u32 * ds).min(ph - 1);
        let y1 = ((gy as u32 + 1) * ds).min(ph);
        for gx in 0..gw {
            let x0 = (gx as u32 * ds).min(pw - 1);
            let x1 = ((gx as u32 + 1) * ds).min(pw);
            // Any dark pixel in the ds×ds cell marks ink (preserves thin chart lines & arrows!).
            'cell: for y in y0..y1 {
                for x in x0..x1 {
                    if is_ink(rgb.get_pixel(x, y).0, ink_thresh) {
                        mask[gy * gw + gx] = true;
                        break 'cell;
                    }
                }
            }
        }
    }

    // Subtract detected text lines (and rotated margin stamps like arXiv side stamps!) from ink mask.
    for l in text_lines {
        let bw = (l.x1 - l.x0).max(1.0);
        let bh = (l.y1 - l.y0).max(1.0);
        let is_margin_stamp = (l.x0 < pw as f32 * 0.08 || l.x1 > pw as f32 * 0.92) && bh > bw * 2.5;

        if !is_margin_stamp {
            if l.text.chars().filter(|c| !c.is_whitespace()).count() < 2 || l.conf < 0.45 {
                continue;
            }
            // Keep tiny 1-word chart labels (e.g. "relu", "x", "20", "10") if short & small,
            // so diagrams with internal labels stay intact!
            let n_chars = l.text.chars().count();
            let is_tiny_label = n_chars <= 5 && bw < (pw as f32 * 0.08);
            if is_tiny_label {
                continue;
            }
        }
        let pad = if is_margin_stamp { 6.0f32 } else { 2.0f32 };
        let gx0 = ((l.x0 - pad).max(0.0) / ds as f32).floor() as usize;
        let gy0 = ((l.y0 - pad).max(0.0) / ds as f32).floor() as usize;
        let gx1 = (((l.x1 + pad) / ds as f32).ceil() as usize).min(gw);
        let gy1 = (((l.y1 + pad) / ds as f32).ceil() as usize).min(gh);
        for gy in gy0..gy1 {
            for gx in gx0..gx1 {
                mask[gy * gw + gx] = false;
            }
        }
    }

    // Before dilation, drop narrow vertical margin strips (arXiv side stamps, binding shadows)
    // near the outer 6.5% left/right edges so dilation cannot bridge them into adjacent body text.
    {
        let edge_cols = ((gw as f32) * 0.065).ceil() as usize;
        let mut svis = vec![false; gw * gh];
        let mut sq = VecDeque::new();
        for y in 0..gh {
            for x in (0..edge_cols.min(gw)).chain(gw.saturating_sub(edge_cols)..gw) {
                let idx = y * gw + x;
                if svis[idx] || !mask[idx] {
                    continue;
                }
                svis[idx] = true;
                sq.push_back((x, y));
                let mut pts = Vec::new();
                let (mut mx0, mut my0, mut mx1, mut my1) = (x, y, x, y);
                while let Some((cx, cy)) = sq.pop_front() {
                    pts.push((cx, cy));
                    mx0 = mx0.min(cx);
                    my0 = my0.min(cy);
                    mx1 = mx1.max(cx);
                    my1 = my1.max(cy);
                    for (nx, ny) in [
                        (cx.wrapping_sub(1), cy),
                        (cx + 1, cy),
                        (cx, cy.wrapping_sub(1)),
                        (cx, cy + 1),
                    ] {
                        if nx < gw && ny < gh {
                            let ni = ny * gw + nx;
                            if !svis[ni] && mask[ni] {
                                svis[ni] = true;
                                sq.push_back((nx, ny));
                            }
                        }
                    }
                }
                let cw = mx1 - mx0 + 1;
                let ch = my1 - my0 + 1;
                let near_edge = mx0 < edge_cols || mx1 >= gw.saturating_sub(edge_cols);
                if near_edge && cw <= edge_cols + 4 && (ch >= cw * 2 || cw <= 4) {
                    for (px, py) in pts {
                        mask[py * gw + px] = false;
                    }
                }
            }
        }
    }

    // Mild dilation (rx=4, ry=3 cells ≈ 16×12 px) connects curves, axes, and boxes of one figure.
    let (rx, ry) = (4usize, 3usize);
    let mut dil = vec![false; gw * gh];
    for gy in 0..gh {
        for gx in 0..gw {
            if !mask[gy * gw + gx] {
                continue;
            }
            let y0 = gy.saturating_sub(ry);
            let y1 = (gy + ry + 1).min(gh);
            let x0 = gx.saturating_sub(rx);
            let x1 = (gx + rx + 1).min(gw);
            for yy in y0..y1 {
                for xx in x0..x1 {
                    dil[yy * gw + xx] = true;
                }
            }
        }
    }

    // Connected components on dilated non-text ink mask.
    let mut vis = vec![false; gw * gh];
    let mut q = VecDeque::new();
    let mut out = Vec::new();
    let min_cells = 40usize; // filters tiny residual serifs/specks immediately

    for y in 0..gh {
        for x in 0..gw {
            let idx = y * gw + x;
            if vis[idx] || !dil[idx] {
                continue;
            }
            vis[idx] = true;
            q.push_back((x, y));
            let (mut x0, mut y0, mut x1, mut y1) = (x, y, x, y);
            let mut orig_ink_cells = 0usize;

            while let Some((cx, cy)) = q.pop_front() {
                if mask[cy * gw + cx] {
                    orig_ink_cells += 1;
                }
                x0 = x0.min(cx);
                y0 = y0.min(cy);
                x1 = x1.max(cx);
                y1 = y1.max(cy);
                for (nx, ny) in [
                    (cx.wrapping_sub(1), cy),
                    (cx + 1, cy),
                    (cx, cy.wrapping_sub(1)),
                    (cx, cy + 1),
                ] {
                    if nx < gw && ny < gh {
                        let ni = ny * gw + nx;
                        if !vis[ni] && dil[ni] {
                            vis[ni] = true;
                            q.push_back((nx, ny));
                        }
                    }
                }
            }
            if orig_ink_cells < min_cells {
                continue;
            }
            // Shrink dilation margin back so crop stays tight to real figure ink.
            let fx0 = (x0.saturating_add(rx.min(x1 - x0)) as f32 * ds as f32).min(pw as f32);
            let fy0 = (y0.saturating_add(ry.min(y1 - y0)) as f32 * ds as f32).min(ph as f32);
            let fx1 = ((x1.saturating_sub(rx.min(x1 - x0)) + 1) as f32 * ds as f32).min(pw as f32);
            let fy1 = ((y1.saturating_sub(ry.min(y1 - y0)) + 1) as f32 * ds as f32).min(ph as f32);
            if fx1 > fx0 && fy1 > fy0 {
                out.push((fx0, fy0, fx1, fy1));
            }
        }
    }
    out
}

fn is_math_symbol(c: char) -> bool {
    matches!(
        c,
        '=' | '+' | '−' | '×' | '÷' | '±' | '∓' | '∑' | '∏' | '∫' | '√' | '∞'
            | '≤' | '≥' | '≠' | '≈' | '≡' | '∈' | '⊂' | '⊃' | '∀' | '∃' | '∂' | '∇'
            | '→' | '←' | '↔' | '⇒' | '⇔' | '^' | '{' | '}' | '<' | '>'
    ) || ('\u{0370}'..='\u{03FF}').contains(&c)
}

struct LineStats {
    non_space: usize,
    word_count: usize,
    real_word_share: f32,
    alpha_ratio: f32,
    math_signals: usize,
    has_eq_number: bool,
    looks_like_symbol_or_num: bool,
}

fn analyze_line(text: &str, x1: f32, page_w: f32, conf: f32) -> LineStats {
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut non_space = 0usize;
    let mut real_chars = 0usize;
    let mut alpha_chars = 0usize;
    let mut math_syms = 0usize;
    let mut short_tokens = 0usize;

    for w in &words {
        let n = w.chars().count();
        non_space += n;
        let alpha = w.chars().filter(|c| c.is_alphabetic()).count();
        alpha_chars += alpha;
        let core = w.trim_matches(|c: char| !c.is_alphanumeric());
        let clen = core.chars().count();
        if clen >= 3 && core.chars().all(char::is_alphabetic) && conf >= 0.55 {
            real_chars += n;
        }
        if clen <= 2 {
            short_tokens += 1;
        }
        for c in w.chars() {
            if is_math_symbol(c) {
                math_syms += 1;
            }
        }
    }

    let is_email_or_url = text.contains('@') || text.contains("http://") || text.contains("https://") || text.contains("www.");
    let real_word_share = if non_space > 0 { real_chars as f32 / non_space as f32 } else { 0.0 };
    let alpha_ratio = if non_space > 0 { alpha_chars as f32 / non_space as f32 } else { 0.0 };

    let mut math_signals = 0usize;
    if !is_email_or_url {
        if math_syms >= 2 {
            math_signals += 2;
        } else if math_syms == 1 {
            math_signals += 1;
        }
        if text.contains('=') && (text.contains('+') || text.contains('-') || text.contains('(')) {
            math_signals += 1;
        }
        if words.len() >= 3 && short_tokens * 2 >= words.len() && real_word_share < 0.45 {
            math_signals += 1;
        }
    }

    let has_eq_number = words.last().is_some_and(|last| {
        let is_tag = (last.starts_with('(') && last.ends_with(')') || last.starts_with('[') && last.ends_with(']'))
            && last.len() >= 3
            && last.len() <= 8
            && last[1..last.len() - 1].chars().all(|c| c.is_ascii_digit() || c == '.');
        is_tag && x1 >= page_w * 0.42 && words.len() >= 2
    });
    if has_eq_number && !is_email_or_url {
        math_signals += 1;
    }

    let stripped = text.trim();
    let looks_like_symbol_or_num = if non_space <= 2 {
        true
    } else if words.len() == 1 && non_space <= 5 {
        let num_or_roman = stripped
            .trim_matches(|c: char| matches!(c, '-' | '–' | '—' | '.' | '(' | ')' | '[' | ']'))
            .chars()
            .all(|c| c.is_ascii_digit() || matches!(c, 'i' | 'v' | 'x' | 'l' | 'c' | 'I' | 'V' | 'X' | 'L' | 'C'));
        num_or_roman || alpha_chars == 0
    } else {
        false
    };

    LineStats {
        non_space,
        word_count: words.len(),
        real_word_share,
        alpha_ratio,
        math_signals,
        has_eq_number,
        looks_like_symbol_or_num,
    }
}

/// Validates a candidate crop against size, ink density, margin stamps, and standalone-symbol guards.
fn validate_crop(
    rgb: &RgbImage,
    dpi: u32,
    ink_thresh: u8,
    raw_box: (f32, f32, f32, f32),
    reason: ChopReason,
    line_stats: Option<&LineStats>,
) -> Option<CropBox> {
    let (pw, ph) = rgb.dimensions();
    if pw == 0 || ph == 0 {
        return None;
    }
    let scale = (dpi as f32 / 300.0).clamp(0.4, 2.0);
    let x0 = raw_box.0.floor().max(0.0) as u32;
    let y0 = raw_box.1.floor().max(0.0) as u32;
    let x1 = raw_box.2.ceil().min(pw as f32) as u32;
    let y1 = raw_box.3.ceil().min(ph as f32) as u32;

    let ink = measure_ink(rgb, x0, y0, x1, y1, ink_thresh)?;
    let tw = (ink.tx1 - ink.tx0) as f32;
    let th = (ink.ty1 - ink.ty0) as f32;
    let area = tw * th;

    // 1. Reject dust and solid black bars/scan shadows. A dense block that is
    // big and away from the page's edges is a dark photo (or a dark cover):
    // it stays a picture.
    if ink.ink_ratio < 0.012 {
        return None;
    }
    if ink.ink_ratio > 0.88 {
        let at_edge = ink.tx0 <= pw / 50 || ink.ty0 <= ph / 50 || ink.tx1 >= pw - pw / 50 || ink.ty1 >= ph - ph / 50;
        let (tw, th) = ((ink.tx1 - ink.tx0) as f32, (ink.ty1 - ink.ty0) as f32);
        let strip = tw < pw as f32 * 0.25 || th < ph as f32 * 0.25;
        if !matches!(reason, ChopReason::Image) || tw.min(th) < 60.0 * scale || (at_edge && strip) {
            return None;
        }
    }
    // 2. Reject thin horizontal/vertical rules and borders.
    if tw < 16.0 * scale || th < 16.0 * scale {
        return None;
    }
    let aspect = tw.max(th) / tw.min(th).max(1.0);
    if aspect > 22.0 && th < 28.0 * scale {
        return None;
    }
    // Reject narrow vertical edge strips (binding shadows, rotated/skewed arXiv side stamps, barcodes).
    let near_lr_edge = ink.tx0 < (pw as f32 * 0.09) as u32 || ink.tx1 > (pw as f32 * 0.91) as u32;
    if near_lr_edge && tw < pw as f32 * 0.12 && th > tw * 2.0 {
        return None;
    }
    let near_tb_edge = ink.ty0 < (ph as f32 * 0.02) as u32 || ink.ty1 > (ph as f32 * 0.98) as u32;
    if near_tb_edge && th < ph as f32 * 0.03 && tw > th * 8.0 {
        return None;
    }

    match reason {
        ChopReason::Image => {
            if tw < 64.0 * scale || th < 46.0 * scale || area < 5500.0 * scale * scale {
                return None;
            }
            let page_area = (pw as f32) * (ph as f32);
            if area > page_area * 0.90 && ink.ink_ratio < 0.04 {
                return None;
            }
        }
        ChopReason::Formula | ChopReason::Unreadable => {
            if tw < 54.0 * scale || th < 22.0 * scale || area < 2200.0 * scale * scale {
                return None;
            }
            let in_hf = (ink.ty1 as f32) < ph as f32 * 0.08 || (ink.ty0 as f32) > ph as f32 * 0.92;
            if in_hf && tw < pw as f32 * 0.25 && th < 55.0 * scale {
                return None;
            }
            // Anti-standalone-symbol guard.
            if let Some(ls) = line_stats {
                if ls.looks_like_symbol_or_num {
                    let complex = (tw >= 120.0 * scale && th >= 55.0 * scale && ink.h_clusters >= 2)
                        || (tw >= 160.0 * scale && ink.h_clusters >= 3);
                    if !complex {
                        return None;
                    }
                }
                if ls.word_count == 1 && ls.non_space <= 3 && tw < 95.0 * scale && th < 60.0 * scale {
                    return None;
                }
            }
            if tw < 85.0 * scale && th < 60.0 * scale && ink.h_clusters <= 1 && ink.v_clusters <= 1 {
                return None;
            }
        }
    }

    let pad = (8.0 * scale).round() as u32;
    Some(CropBox {
        x0: ink.tx0.saturating_sub(pad),
        y0: ink.ty0.saturating_sub(pad),
        x1: (ink.tx1 + pad).min(pw),
        y1: (ink.ty1 + pad).min(ph),
        reason,
    })
}

fn line_chop_reason(l: &TextLine, ls: &LineStats, cfg: &OcrConfig) -> Option<ChopReason> {
    if l.text.is_empty() {
        return Some(ChopReason::Unreadable);
    }
    // Protect clearly readable prose lines.
    if ls.word_count >= 3 && ls.real_word_share >= 0.50 && l.conf >= cfg.min_conf {
        return None;
    }
    if ls.has_eq_number && ls.math_signals >= 2 && ls.real_word_share < 0.55 {
        return Some(ChopReason::Formula);
    }
    if ls.math_signals >= 2 && ls.real_word_share < 0.35 && l.conf < 0.90 && ls.non_space >= 5 {
        return Some(ChopReason::Formula);
    }
    if l.conf < cfg.min_conf && ls.real_word_share < 0.45 {
        return Some(if ls.math_signals >= 2 {
            ChopReason::Formula
        } else {
            ChopReason::Unreadable
        });
    }
    None
}

fn is_substantive_text(text: &str) -> bool {
    let words: Vec<&str> = text.split_whitespace().collect();
    if words.len() >= 4 {
        return true;
    }
    let low = text.to_lowercase();
    low.starts_with("figure ")
        || low.starts_with("fig.")
        || low.starts_with("table ")
        || low.starts_with("рис.")
        || low.starts_with("табл.")
}

fn is_diagram_edge_label(l: &TextLine, pw: f32) -> bool {
    if is_substantive_text(&l.text) {
        return false;
    }
    let words = l.text.split_whitespace().count();
    words <= 3 && (l.x1 - l.x0) < pw * 0.35
}

fn overlap_frac(a: (f32, f32, f32, f32), b: &CropBox) -> f32 {
    let ix0 = a.0.max(b.x0 as f32);
    let iy0 = a.1.max(b.y0 as f32);
    let ix1 = a.2.min(b.x1 as f32);
    let iy1 = a.3.min(b.y1 as f32);
    if ix1 <= ix0 || iy1 <= iy0 {
        return 0.0;
    }
    let inter = (ix1 - ix0) * (iy1 - iy0);
    let area = ((a.2 - a.0).max(1.0)) * ((a.3 - a.1).max(1.0));
    inter / area
}

fn merge_crops(mut crops: Vec<CropBox>, lines: &[Line], dpi: u32) -> Vec<CropBox> {
    if crops.len() <= 1 {
        return crops;
    }
    let scale = (dpi as f32 / 300.0).clamp(0.4, 2.0);
    let v_gap_std = (26.0 * scale) as u32;
    let v_gap_fig = (55.0 * scale) as u32;
    let h_gap_max = (24.0 * scale) as u32;

    let mut changed = true;
    while changed {
        changed = false;
        'outer: for i in 0..crops.len() {
            for j in (i + 1)..crops.len() {
                let (a, b) = (&crops[i], &crops[j]);
                let h_ov = a.x1.min(b.x1).saturating_sub(a.x0.max(b.x0));
                let v_ov = a.y1.min(b.y1).saturating_sub(a.y0.max(b.y0));
                let h_gap = a.x0.max(b.x0).saturating_sub(a.x1.min(b.x1));
                let v_gap = a.y0.max(b.y0).saturating_sub(a.y1.min(b.y1));
                let min_w = (a.x1 - a.x0).min(b.x1 - b.x0).max(1);
                let min_h = (a.y1 - a.y0).min(b.y1 - b.y0).max(1);

                let has_img = a.reason == ChopReason::Image || b.reason == ChopReason::Image;
                let v_lim = if has_img { v_gap_fig } else { v_gap_std };
                let should_merge = (h_ov > 0 && v_ov > 0)
                    || (v_gap <= v_lim && h_ov * 2 >= min_w)
                    || (h_gap <= h_gap_max && v_ov * 2 >= min_h);
                if !should_merge {
                    continue;
                }

                let (ux0, uy0, ux1, uy1) = (
                    a.x0.min(b.x0) as f32,
                    a.y0.min(b.y0) as f32,
                    a.x1.max(b.x1) as f32,
                    a.y1.max(b.y1) as f32,
                );
                let prose_between = lines.iter().any(|l| {
                    if !is_substantive_text(&l.text) {
                        return false;
                    }
                    let (cx, cy) = ((l.x0 + l.x1) * 0.5, (l.y0 + l.y1) * 0.5);
                    let in_u = cx >= ux0 && cx <= ux1 && cy >= uy0 && cy <= uy1;
                    let in_a = cx >= a.x0 as f32 && cx <= a.x1 as f32 && cy >= a.y0 as f32 && cy <= a.y1 as f32;
                    let in_b = cx >= b.x0 as f32 && cx <= b.x1 as f32 && cy >= b.y0 as f32 && cy <= b.y1 as f32;
                    in_u && !in_a && !in_b
                });
                if prose_between {
                    continue;
                }

                crops[i] = CropBox {
                    x0: a.x0.min(b.x0),
                    y0: a.y0.min(b.y0),
                    x1: a.x1.max(b.x1),
                    y1: a.y1.max(b.y1),
                    reason: if has_img {
                        ChopReason::Image
                    } else if a.reason == ChopReason::Formula || b.reason == ChopReason::Formula {
                        ChopReason::Formula
                    } else {
                        ChopReason::Unreadable
                    },
                };
                crops.remove(j);
                changed = true;
                break 'outer;
            }
        }
    }
    crops
}

/// Plans kept text lines and validated figure/formula crops for one page.
pub fn plan_page(rgb: &RgbImage, dpi: u32, text_lines: &[TextLine], cfg: &OcrConfig) -> PagePlan {
    let (pw, ph) = (rgb.width() as f32, rgb.height() as f32);
    let scale = (dpi as f32 / 300.0).clamp(0.4, 2.0);
    let bg = estimate_bg_luma(rgb);
    let ink_thresh = bg.saturating_sub(32).max(120);

    let mut stats = ChopStats::default();
    let mut crops: Vec<CropBox> = Vec::new();
    let mut kept_lines: Vec<Line> = Vec::new();

    // 1. Find figure/diagram regions directly from `ink − text_boxes`.
    let mut fig_crops: Vec<CropBox> = Vec::new();
    if cfg.chop {
        for raw in find_figure_regions(rgb, dpi, ink_thresh, text_lines) {
            match validate_crop(rgb, dpi, ink_thresh, raw, ChopReason::Image, None) {
                Some(c) => fig_crops.push(c),
                None => stats.rejected_small_or_symbol += 1,
            }
        }
        // Merge closely adjacent figure parts (e.g. side-by-side subplots in Figure 1).
        fig_crops = merge_crops(fig_crops, &[], dpi);

        // Expand figures slightly to include directly hugging chart axis labels (e.g. "iter. (1e4)", "training error (%)")
        // while never absorbing captions or prose lines!
        let hug = 34.0 * scale;
        for fig in &mut fig_crops {
            for l in text_lines {
                if !is_diagram_edge_label(l, pw) {
                    continue;
                }
                let h_ov = (l.x1.min(fig.x1 as f32) - l.x0.max(fig.x0 as f32)).max(0.0);
                let v_ov = (l.y1.min(fig.y1 as f32) - l.y0.max(fig.y0 as f32)).max(0.0);
                let below = l.y0 >= fig.y1 as f32 - 6.0 * scale && l.y0 <= fig.y1 as f32 + hug && h_ov > 0.0;
                let left_axis = l.x1 <= fig.x0 as f32 + 8.0 * scale && l.x1 >= fig.x0 as f32 - hug && v_ov > 0.0;
                let inside = overlap_frac((l.x0, l.y0, l.x1, l.y1), fig) >= 0.35;
                if below || left_axis || inside {
                    fig.x0 = fig.x0.min(l.x0.floor().max(0.0) as u32);
                    fig.y0 = fig.y0.min(l.y0.floor().max(0.0) as u32);
                    fig.x1 = fig.x1.max((l.x1.ceil() as u32).min(rgb.width()));
                    fig.y1 = fig.y1.max((l.y1.ceil() as u32).min(rgb.height()));
                }
            }
        }
    }

    // 1b. Tables: rows of short cells / numbers stacked up. Cut out whole (their text
    // would read as a jumble), the lines inside go with them.
    let mut table_boxes: Vec<(f32, f32, f32, f32)> = Vec::new();
    if cfg.chop {
        let as_lines: Vec<Line> = text_lines
            .iter()
            .map(|l| Line { x0: l.x0, y0: l.y0, x1: l.x1, y1: l.y1, size: (l.y1 - l.y0).max(6.0), text: l.text.clone(), token: false })
            .collect();
        let pad = 8.0 * scale;
        for t in crate::tables::find(&as_lines) {
            let t = ((t.0 - pad).max(0.0), (t.1 - pad).max(0.0), (t.2 + pad).min(pw), (t.3 + pad).min(ph));
            // the ruling and the figures that touch it go along
            for f in &mut fig_crops {
                let fb = (f.x0 as f32, f.y0 as f32, f.x1 as f32, f.y1 as f32);
                let v_near = fb.1 <= t.3 + 30.0 * scale && fb.3 >= t.1 - 30.0 * scale;
                let h_ov = fb.2.min(t.2) - fb.0.max(t.0) > 0.0;
                if v_near && h_ov {
                    f.y0 = f.y0.min(t.1 as u32);
                    f.y1 = f.y1.max(t.3 as u32);
                    f.x0 = f.x0.min(t.0 as u32);
                    f.x1 = f.x1.max(t.2 as u32);
                }
            }
            table_boxes.push(t);
            crops.push(CropBox { x0: t.0 as u32, y0: t.1 as u32, x1: t.2 as u32, y1: t.3 as u32, reason: ChopReason::Image });
            stats.chopped_tables += 1;
        }
    }

    // 2. Classify each detected text line: absorbed by figure, chopped as formula/unreadable, or kept as text.
    for l in text_lines {
        let (cx, cy) = ((l.x0 + l.x1) * 0.5, (l.y0 + l.y1) * 0.5);
        if table_boxes.iter().any(|t| cx >= t.0 && cx <= t.2 && cy >= t.1 && cy <= t.3) {
            continue;
        }
        // Drop rotated/skewed margin stamps hugging far left/right edge (e.g. vertical arXiv stamp).
        let bw = (l.x1 - l.x0).max(1.0);
        let bh = (l.y1 - l.y0).max(1.0);
        if (l.x0 < pw * 0.09 || l.x1 > pw * 0.91) && bw < pw * 0.12 && bh > bw * 1.8 {
            continue;
        }
        // Skip tiny labels absorbed inside an accepted figure.
        if !fig_crops.is_empty()
            && !is_substantive_text(&l.text)
            && fig_crops.iter().any(|f| overlap_frac((l.x0, l.y0, l.x1, l.y1), f) >= 0.45)
        {
            continue;
        }

        let ls = analyze_line(&l.text, l.x1, pw, l.conf);
        if cfg.chop {
            if let Some(reason) = line_chop_reason(l, &ls, cfg) {
                if let Some(crop) = validate_crop(rgb, dpi, ink_thresh, (l.x0, l.y0, l.x1, l.y1), reason, Some(&ls)) {
                    crops.push(crop);
                    continue;
                } else {
                    stats.rejected_small_or_symbol += 1;
                    if l.conf < 0.45 && ls.alpha_ratio < 0.5 {
                        continue; // drop tiny low-confidence garbage symbol
                    }
                }
            }
        }

        if !l.text.trim().is_empty() {
            kept_lines.push(Line {
                x0: l.x0,
                y0: l.y0,
                x1: l.x1,
                y1: l.y1,
                size: (l.y1 - l.y0).max(6.0),
                text: l.text.clone(),
                token: false,
            });
        }
    }

    crops.extend(fig_crops);
    let crops = merge_crops(crops, &kept_lines, dpi);

    // Ensure no tiny text fragment sits inside a final merged crop.
    kept_lines.retain(|l| {
        if is_substantive_text(&l.text) {
            return true;
        }
        let (cx, cy) = ((l.x0 + l.x1) * 0.5, (l.y0 + l.y1) * 0.5);
        !crops.iter().any(|c| cx >= c.x0 as f32 && cx <= c.x1 as f32 && cy >= c.y0 as f32 && cy <= c.y1 as f32)
    });

    // Normalize line heights so DBNet's ±15% box jitter doesn't trigger false `#` headings
    // in `layout::render` (which marks lines >= 1.15× body as headings). Only short lines
    // that are genuinely taller (>= 1.32× median) and don't start lowercase keep elevated size.
    normalize_sizes(&mut kept_lines);

    for c in &crops {
        match c.reason {
            ChopReason::Image => stats.chopped_images += 1,
            ChopReason::Formula => stats.chopped_formulas += 1,
            ChopReason::Unreadable => stats.chopped_unreadable += 1,
        }
    }

    let _ = ph;
    PagePlan {
        lines: kept_lines,
        crops,
        stats,
    }
}

/// Line sizes: the box height, then the page median for all but short, clearly
/// taller lines (headings). Shared by OCR lines and text-layer lines of one book.
pub fn normalize_sizes(lines: &mut [Line]) {
    let mut hs: Vec<f32> = lines.iter().filter(|l| !l.token).map(|l| l.size).collect();
    if hs.is_empty() {
        return;
    }
    hs.sort_by(f32::total_cmp);
    let med = hs[hs.len() / 2];
    for l in lines.iter_mut().filter(|l| !l.token) {
        let starts_lower = l.text.trim_start().chars().next().is_some_and(char::is_lowercase);
        let long_line = l.text.chars().count() > 80;
        if l.size < med * 1.32 || starts_lower || long_line {
            l.size = med;
        }
    }
}

/// Extracts a crop in compact native color: `ImageLuma8` for B&W/grayscale (2–3× smaller PNG),
/// `ImageRgb8` for color illustrations (matching `pdfimg.rs`).
pub fn extract_crop(rgb: &RgbImage, crop: &CropBox) -> DynamicImage {
    let w = crop.x1.saturating_sub(crop.x0).max(1);
    let h = crop.y1.saturating_sub(crop.y0).max(1);
    let sub = image::imageops::crop_imm(rgb, crop.x0, crop.y0, w, h).to_image();

    let is_gray = sub.pixels().all(|p| {
        let [r, g, b] = p.0;
        r.abs_diff(g) <= 12 && g.abs_diff(b) <= 12 && r.abs_diff(b) <= 12
    });
    if is_gray {
        let mut gray = GrayImage::new(w, h);
        for (dst, src) in gray.as_mut().iter_mut().zip(sub.pixels()) {
            let [r, g, b] = src.0;
            *dst = ((r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000) as u8;
        }
        DynamicImage::ImageLuma8(gray)
    } else {
        DynamicImage::ImageRgb8(sub)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgb;

    fn white(w: u32, h: u32) -> RgbImage {
        RgbImage::from_pixel(w, h, Rgb([255, 255, 255]))
    }
    fn rect(rgb: &mut RgbImage, x0: u32, y0: u32, x1: u32, y1: u32) {
        for y in y0..y1.min(rgb.height()) {
            for x in x0..x1.min(rgb.width()) {
                rgb.put_pixel(x, y, Rgb([20, 20, 20]));
            }
        }
    }

    #[test]
    fn rejects_standalone_symbol_and_rule() {
        let mut rgb = white(1600, 2200);
        rect(&mut rgb, 400, 400, 418, 422); // standalone symbol
        rect(&mut rgb, 150, 700, 1100, 703); // thin rule
        let lines = vec![TextLine {
            x0: 398.0,
            y0: 398.0,
            x1: 420.0,
            y1: 424.0,
            text: "§".into(),
            conf: 0.30,
            det_score: 0.7,
            xs: Vec::new(),
        }];
        let plan = plan_page(&rgb, 200, &lines, &OcrConfig::default());
        assert!(plan.crops.is_empty(), "must not chop standalone symbol or thin rule: {:?}", plan.crops);
    }

    #[test]
    fn chops_formula_and_keeps_prose() {
        let mut rgb = white(1600, 2200);
        for k in 0..7 {
            let x = 350 + k * 40;
            rect(&mut rgb, x, 600, x + 20, 640);
        }
        let lines = vec![
            TextLine { x0: 150.0, y0: 520.0, x1: 900.0, y1: 550.0, text: "Consider the residual mapping defined as".into(), conf: 0.96, det_score: 0.9, xs: Vec::new() },
            TextLine { x0: 345.0, y0: 595.0, x1: 640.0, y1: 645.0, text: "y = F(x, {Wi}) + x (1)".into(), conf: 0.62, det_score: 0.85, xs: Vec::new() },
            TextLine { x0: 150.0, y0: 680.0, x1: 850.0, y1: 710.0, text: "where vectors denote input and output".into(), conf: 0.95, det_score: 0.9, xs: Vec::new() },
        ];
        let plan = plan_page(&rgb, 200, &lines, &OcrConfig::default());
        assert_eq!(plan.crops.len(), 1);
        assert_eq!(plan.crops[0].reason, ChopReason::Formula);
        assert_eq!(plan.lines.len(), 2);
    }
}
