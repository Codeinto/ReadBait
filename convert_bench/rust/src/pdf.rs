//! PDF engines. Each returns raw markdown with '\x0C' page separators;
//! the caller runs `clean::clean` on it.
use crate::layout::{self, Line, Page, Span};
use crate::out::Out;
use anyhow::{Context, Result, anyhow};
use std::path::Path;

pub static PROF_IMG: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static PROF_SAVE: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub struct PdfResult {
    pub raw: String,
    pub pages: usize,
    pub ocr_pages: usize,
}

const MIN_IMG: u32 = 24; // ignore tiny decorations

// ---------------------------------------------------------------- pdfium
static PDFIUM: std::sync::OnceLock<pdfium_render::prelude::Pdfium> = std::sync::OnceLock::new();

pub fn pdfium_lib() -> Result<&'static pdfium_render::prelude::Pdfium> {
    if let Some(p) = PDFIUM.get() {
        return Ok(p);
    }
    let p = pdfium_bind()?;
    Ok(PDFIUM.get_or_init(|| p))
}

fn find_pdfium_dir() -> Result<std::path::PathBuf> {
    if let Ok(dir) = std::env::var("PDFIUM_DIR") {
        let p = std::path::PathBuf::from(dir);
        if p.exists() {
            return Ok(p);
        }
    }
    let mut cands = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        for anc in exe.ancestors() {
            cands.push(anc.join("convert_bench/third_party/pdfium/lib"));
            cands.push(anc.join("third_party/pdfium/lib"));
            cands.push(anc.to_path_buf());
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        for anc in cwd.ancestors() {
            cands.push(anc.join("convert_bench/third_party/pdfium/lib"));
            cands.push(anc.join("third_party/pdfium/lib"));
        }
    }
    for c in cands {
        if c.join("libpdfium.so").is_file() || c.join("libpdfium.dylib").is_file() {
            return Ok(c);
        }
    }
    anyhow::bail!("could not locate libpdfium.so (set PDFIUM_DIR)")
}

fn pdfium_bind() -> Result<pdfium_render::prelude::Pdfium> {
    use pdfium_render::prelude::*;
    let dir = find_pdfium_dir()?;
    let b = Pdfium::bind_to_library(Pdfium::pdfium_platform_library_name_at_path(&dir))
        .map_err(|e| anyhow!("bind pdfium at {}: {e:?}", dir.display()))?;
    Ok(Pdfium::new(b))
}

/// The scan way (the OCR queue, page by page) or plain text extraction: see
/// `pagekind::needs_scan_route`. Every page is classified.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Script {
    None,
    Sup,
    Sub,
    /// a subscript run written as plain letters
    Plain,
}

const SUP: [(char, char); 22] = [
    ('0', '⁰'), ('1', '¹'), ('2', '²'), ('3', '³'), ('4', '⁴'), ('5', '⁵'), ('6', '⁶'), ('7', '⁷'), ('8', '⁸'), ('9', '⁹'),
    ('+', '⁺'), ('−', '⁻'), ('-', '⁻'), ('–', '⁻'), ('=', '⁼'), ('(', '⁽'), (')', '⁾'), ('n', 'ⁿ'), ('i', 'ⁱ'), ('*', '*'), ('∗', '*'), ('†', '†'),
];
const SUB: [(char, char); 15] = [
    ('0', '₀'), ('1', '₁'), ('2', '₂'), ('3', '₃'), ('4', '₄'), ('5', '₅'), ('6', '₆'), ('7', '₇'), ('8', '₈'), ('9', '₉'),
    ('+', '₊'), ('-', '₋'), ('−', '₋'), ('(', '₍'), (')', '₎'),
];

/// One letter of a super- or subscript: its Unicode form when there is one
/// («10⁻⁹», «β₁»); otherwise the run is written «^(…)» (a superscript «−0.5»)
/// or left as plain letters (a subscript word: «dmodel»).
pub(crate) fn push_script(text: &mut String, state: &mut Script, kind: Script, c: char) {
    let table: &[(char, char)] = if kind == Script::Sup { &SUP } else { &SUB };
    let mapped = table.iter().find(|(a, _)| *a == c).map(|(_, b)| *b);
    if *state == Script::Plain && kind == Script::Sub {
        text.push(c);
        return;
    }
    if *state != kind {
        end_script(text, state);
        *state = kind;
    }
    // inside a «^(» run everything stays plain
    if text.ends_with("^(") || open_caret(text) {
        text.push(c);
        return;
    }
    match mapped {
        Some(m) => text.push(m),
        None if kind == Script::Sup => {
            // the run so far back to plain letters, under «^(»
            let tail: String = text.chars().rev().take_while(|ch| SUP.iter().any(|(_, b)| b == ch) && !matches!(ch, '*' | '†' | '‡')).collect::<Vec<_>>().into_iter().rev().collect();
            text.truncate(text.len() - tail.len());
            text.push_str("^(");
            for ch in tail.chars() {
                text.push(SUP.iter().find(|(_, b)| *b == ch).map(|(a, _)| *a).unwrap_or(ch));
            }
            text.push(c);
        }
        None => {
            // a subscript with letters: the run back to plain («PE(pos,2i+1)», «dmodel»)
            let tail: String = text.chars().rev().take_while(|ch| SUB.iter().any(|(_, b)| b == ch)).collect::<Vec<_>>().into_iter().rev().collect();
            text.truncate(text.len() - tail.len());
            for ch in tail.chars() {
                text.push(SUB.iter().find(|(_, b)| *b == ch).map(|(a, _)| *a).unwrap_or(ch));
            }
            text.push(c);
            *state = Script::Plain;
        }
    }
}

/// Paragraph numbers in the margin (ISO standards, legal texts: «5», «6», «7»
/// left of the text block): they landed in the middle of sentences («called the
/// 7 modification order») or before them. A bare number (no «.» or «)») standing
/// left of where the page's text lines start goes: alone on its line, or as the
/// first word of a line that starts out in the margin. Numbers inside the text
/// block («1 Introduction», a numbered list) stay.
fn drop_margin_numbers(lines: &mut Vec<Line>) {
    let num = |t: &str| (1..=3).contains(&t.len()) && t.chars().all(|c| c.is_ascii_digit());
    let mut lefts: Vec<f32> = lines.iter().filter(|l| !l.token && l.text.chars().count() > 20 && !l.text.split(' ').next().is_some_and(num)).map(|l| l.x0).collect();
    if lefts.len() < 5 {
        return;
    }
    lefts.sort_by(|a, b| a.total_cmp(b));
    let left = lefts[lefts.len() / 4]; // where most text lines start (a quartile: indents aside)
    // (not a contents line: «1 Описание и работа . . . . 8»)
    let cand = |l: &Line| {
        !l.token && l.x0 <= left - l.size * 0.8 && num(l.text.split(' ').next().unwrap_or("")) && !(l.text.contains(". . .") || l.text.contains("...") || l.text.contains('…'))
    };
    // a column of them: two or more starting at one x (not one wrapped line «550 до 800 мм»)
    let xs: Vec<(f32, f32)> = lines.iter().filter(|l| cand(l)).map(|l| (l.x0, l.size)).collect();
    let column = |x: f32| xs.iter().filter(|(x2, sz)| (x - x2).abs() < sz * 0.5).count() >= 2;
    // a number starting a line of words starts a paragraph: the line above ends a
    // sentence (not «на» before a wrapped «100 событий»)
    let after_sentence: Vec<bool> = lines
        .iter()
        .map(|l| {
            let above = lines.iter().filter(|p| !p.token && p.y1 <= l.y0 + l.size * 0.3 && p.x1 > l.x0 && p.x0 < l.x1).max_by(|a, b| a.y1.total_cmp(&b.y1));
            above.is_none_or(|p| p.text.trim_end().ends_with(['.', ':', ';', '!', '?', ')']) || l.y0 - p.y1 > l.size * 0.8)
        })
        .collect();
    let mut k = 0;
    lines.retain_mut(|l| {
        let starts = after_sentence[k];
        k += 1;
        if !cand(l) || !column(l.x0) {
            return true;
        }
        let first = l.text.split(' ').next().unwrap_or("");
        if l.text.len() > first.len() && !starts {
            return true;
        }
        if l.text.len() == first.len() {
            return l.x1 > left - l.size * 0.5; // the number alone, out in the margin: gone
        }
        l.text = l.text[first.len()..].trim_start().to_string();
        l.x0 = left;
        true
    });
}

/// Script words drawn on their own («d» with «−0.5» over «model»: the exponent
/// written before the line): a small word raised above, or sunk below, the word
/// it starts over joins that word, so it is not lifted into a line of its own.
fn attach_scripts(spans: &mut Vec<Span>) {
    let mut i = 0;
    while i < spans.len() {
        let s = &spans[i];
        let host = (0..spans.len()).filter(|&j| j != i).find(|&j| {
            let t = &spans[j];
            let h = t.y1 - t.y0;
            s.size < t.size * 0.85
                && s.text.chars().count() <= 12
                && s.x0 > t.x0
                && s.x0 < t.x1 + t.size * 0.3
                // on the word's own line: a superscript reaches into its upper half,
                // a subscript starts inside it
                && (s.y1 > t.y0 + h * 0.25 && s.y1 < t.y1 - h * 0.2 || s.y0 > t.y0 + h * 0.25 && s.y0 < t.y1 - h * 0.1 && s.y1 > t.y1 + h * 0.05)
        });
        let Some(j) = host else {
            i += 1;
            continue;
        };
        let sp = spans.remove(i);
        let j = if j > i { j - 1 } else { j };
        let t = &mut spans[j];
        let kind = if sp.y1 < t.y1 - (t.y1 - t.y0) * 0.2 { Script::Sup } else { Script::Sub };
        let mut state = Script::None;
        for c in sp.text.chars().filter(|c| !c.is_whitespace()) {
            push_script(&mut t.text, &mut state, kind, c);
        }
        end_script(&mut t.text, &mut state);
        t.x1 = t.x1.max(sp.x1);
    }
}

/// An unclosed «^(» in the current word.
fn open_caret(text: &str) -> bool {
    text.rfind("^(").is_some_and(|i| !text[i..].contains(')'))
}

pub(crate) fn end_script(text: &mut String, state: &mut Script) {
    if *state == Script::Sup && open_caret(text) {
        text.push(')');
    }
    *state = Script::None;
}

pub fn pdfium_is_scanned(path: &Path) -> Result<bool> {
    Ok(crate::pagekind::needs_scan_route(&crate::pagekind::classify_pdf(path)?))
}

/// Left and top of the visible page (crop box) in the coordinates objects use:
/// with a crop box off the media box, (0, height) is not the top left corner.
pub fn page_origin(page: &pdfium_render::prelude::PdfPage) -> (f32, f32) {
    let b = page.boundaries();
    match b.crop().or_else(|_| b.media()) {
        Ok(bx) => (bx.bounds.left().value, bx.bounds.top().value),
        Err(_) => (0.0, page.height().value),
    }
}

pub fn pdfium(path: &Path, out: &mut Out) -> Result<PdfResult> {
    let (mut pages, _) = pdfium_pages(path, out, None)?;
    let n = pages.len();
    let marks = crate::outline::for_file(path, n);
    Ok(PdfResult { raw: layout::render_marked(&mut pages, true, &marks, false), pages: n, ocr_pages: 0 })
}

/// Extract positioned lines + images for pages [a, b) (all pages if None).
/// Returns the pages and the total page count of the document.
pub fn pdfium_pages(path: &Path, out: &mut Out, range: Option<(usize, usize)>) -> Result<(Vec<Page>, usize)> {
    pdfium_pages_opt(path, out, range, &|_| false)
}

/// `pdfium_pages`; on the pages where `scan(page index)` says so (a scan with a
/// text layer) the page-size picture (the scan itself) is left out, and a gap
/// between letters splits words sooner: OCR layers often have no spaces in them.
pub fn pdfium_pages_opt(path: &Path, out: &mut Out, range: Option<(usize, usize)>, scan: &dyn Fn(usize) -> bool) -> Result<(Vec<Page>, usize)> {
    use pdfium_render::prelude::*;
    let pdfium = pdfium_lib()?;
    let doc = pdfium.load_pdf_from_file(path, None).map_err(|e| anyhow!("{e:?}"))?;
    let total = doc.pages().len() as usize;
    let (a, b) = range.unwrap_or((0, total));
    let mut pages = Vec::new();
    let mut seen: std::collections::HashMap<u64, std::path::PathBuf> = Default::default();
    // own image path (default) vs pdfium decode for every image (RB_IMG=pdfium: baseline)
    let own_images = std::env::var("RB_IMG").map(|v| v != "pdfium").unwrap_or(true);
    let mut index: Option<Option<crate::pdfimg::ImgIndex>> = None;
    let mut jobs: Vec<ImgJob> = Vec::new();
    let mut links: Vec<(std::path::PathBuf, std::path::PathBuf)> = Vec::new();
    for pi in a..b.min(total) {
        let page = doc.pages().get(pi as i32).map_err(|e| anyhow!("{e:?}"))?;
        let h = page.height().value;
        let w = page.width().value;
        let tp = page.text().map_err(|e| anyhow!("{e:?}"))?;
        let is_scan = scan(pi);
        let (cl, ct) = page_origin(&page);
        // words from characters (pdfium's FPDFText layer: unicode + per-char boxes + font size)
        let mut spans: Vec<Span> = Vec::new();
        let mut cur: Option<Span> = None;
        // the current word's own letters (top, bottom, size): a smaller letter raised
        // above them is a superscript («10⁻⁹», a footnote mark), one lowered a subscript
        let mut base = (0f32, 0f32, 0f32, 0f32); // + the right edge of its last own letter
        let mut script = Script::None;
        for ch in tp.chars().iter() {
            let mut c = ch.unicode_char().unwrap_or(' ');
            let generated = ch.is_generated().unwrap_or(false);
            if ch.is_hyphen().unwrap_or(false) || c == '\u{2}' {
                c = '-';
            }
            // skip rotated text (arXiv side stamp, rotated axis labels)
            if ch.angle_degrees().map(|a| a.abs() > 1.0 && (a - 360.0).abs() > 1.0).unwrap_or(false) {
                continue;
            }
            if c.is_whitespace() || generated && (c == ' ' || c == '\r' || c == '\n') {
                if let Some(mut sp) = cur.take() {
                    end_script(&mut sp.text, &mut script);
                    spans.push(sp);
                }
                continue;
            }
            let Ok(r) = ch.loose_bounds() else { continue };
            let (x0, x1, y0, y1) = (r.left().value - cl, r.right().value - cl, ct - r.top().value, ct - r.bottom().value);
            let size = ch.scaled_font_size().value;
            // a script letter of the word: smaller, touching it, raised or lowered
            let kind = match cur.as_ref() {
                Some(sp) if !is_scan && size < base.2 * 0.85 && x0 >= base.3 - base.2 * 0.3 && x0 - sp.x1 < base.2 * 0.6 && y1 > base.0 - base.2 * 0.3 && y0 < base.1 + base.2 * 0.3 => {
                    if y1 < base.1 - base.2 * 0.2 {
                        Script::Sup
                    } else if y0 > base.0 + base.2 * 0.25 && y1 > base.1 + base.2 * 0.05 {
                        Script::Sub
                    } else {
                        Script::None
                    }
                }
                _ => Script::None,
            };
            if kind != Script::None {
                let sp = cur.as_mut().unwrap();
                push_script(&mut sp.text, &mut script, kind, c);
                sp.x1 = sp.x1.max(x1);
                continue;
            }
            match cur.as_mut() {
                Some(sp) if (y0 + y1) / 2.0 > sp.y0 - 1.0 && (y0 + y1) / 2.0 < sp.y1 + 1.0 && x0 >= sp.x1 - size * 0.5 && x0 - sp.x1 < size * 1.0 => {
                    // the letters of a layer word touch: a gap between them is a space
                    if is_scan && x0 - sp.x1 > size * 0.1 && !sp.text.ends_with(' ') {
                        sp.text.push(' ');
                    }
                    end_script(&mut sp.text, &mut script);
                    sp.text.push(c);
                    sp.x1 = sp.x1.max(x1);
                    sp.y0 = sp.y0.min(y0);
                    sp.y1 = sp.y1.max(y1);
                    sp.size = sp.size.max(size); // a word opening with a footnote mark is not small
                    base = (base.0.min(y0), base.1.max(y1), base.2.max(size), x1);
                }
                _ => {
                    if let Some(mut sp) = cur.take() {
                        end_script(&mut sp.text, &mut script);
                        spans.push(sp);
                    }
                    // a layer has each word in its own object, a bit off the baseline: the
                    // gap to the word before is a space (`build_lines` wants a wider one)
                    let lead = is_scan && spans.last().is_some_and(|p| x0 - p.x1 > size * 0.1 && x0 - p.x1 < size && (y0 + y1) / 2.0 > p.y0 && (y0 + y1) / 2.0 < p.y1);
                    let text = if lead { format!(" {c}") } else { c.to_string() };
                    cur = Some(Span { x0, x1, y0, y1, size, text });
                    base = (y0, y1, size, x1);
                    script = Script::None;
                }
            }
        }
        if let Some(mut sp) = cur.take() {
            end_script(&mut sp.text, &mut script);
            spans.push(sp);
        }
        // images: group vertical strips of one picture by geometry first (no decoding);
        // single JPEG/JPEG2000 images are written as their original bytes, everything
        // else is decoded (and strips merged) and written as fast-compressed PNG
        let tm = std::time::Instant::now();
        let mut meta_imgs: Vec<(f32, f32, f32, f32, usize, u32, u32, Option<&'static str>)> = Vec::new();
        for (oi, o) in page.objects().iter().enumerate() {
            if let Some(im) = o.as_image_object() {
                let Ok(b) = o.bounds() else { continue };
                let names: Vec<String> = im.filters().iter().map(|f| f.name().to_string()).collect();
                let raw_ext = match names.as_slice() {
                    [f] if f == "DCTDecode" => Some("jpg"),
                    [f] if f == "JPXDecode" => Some("jp2"),
                    _ => None,
                };
                let (iw, ih) = (im.width().unwrap_or(0) as u32, im.height().unwrap_or(0) as u32);
                meta_imgs.push((b.left().value - cl, ct - b.top().value, b.right().value - cl, ct - b.bottom().value, oi, iw, ih, raw_ext));
            }
        }
        if is_scan {
            let big = w * h * crate::pagekind::SCAN_COVER;
            meta_imgs.retain(|m| (m.2 - m.0).abs() * (m.3 - m.1).abs() <= big);
        }
        crate::pdfimg::T_META.fetch_add(tm.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        let decode = |oi: usize| -> Option<image::DynamicImage> {
            let o = page.objects().get(oi).ok()?;
            let im = o.as_image_object()?;
            im.get_raw_image().or_else(|_| im.get_processed_image(&doc)).ok()
        };
        let mut imgs: Vec<Line> = Vec::new();
        let ti = std::time::Instant::now();
        for g in group_strips(meta_imgs) {
            let (x0, y0, x1, y1) = (g[0].0, g[0].1, g[0].2, g.last().unwrap().3);
            if g.len() == 1 && g[0].7.is_some() {
                let (_, _, _, _, oi, iw, ih, ext) = g[0];
                if iw < MIN_IMG || ih < MIN_IMG {
                    continue;
                }
                let o = page.objects().get(oi).map_err(|e| anyhow!("{e:?}"))?;
                let bytes = o.as_image_object().unwrap().get_raw_image_data().map_err(|e| anyhow!("{e:?}"))?;
                if !bytes.is_empty() {
                    let tok = out.save_raw(&bytes, ext.unwrap())?;
                    imgs.push(Line { x0, x1, y0, y1, size: 0.0, text: tok, token: true });
                    continue;
                }
            }
            // raw (still encoded) stream bytes of every strip: dedupe key + own decoder input
            let tr = std::time::Instant::now();
            let raws: Vec<Option<Vec<u8>>> = g
                .iter()
                .map(|m| page.objects().get(m.4).ok().and_then(|o| o.as_image_object().and_then(|im| im.get_raw_image_data().ok())))
                .collect();
            crate::pdfimg::T_RAW.fetch_add(tr.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
            // the same image drawn again (logos, repeated drawings): link the file written
            // the first time instead of decoding + encoding it again
            if own_images && index.is_none() {
                index = Some(crate::pdfimg::ImgIndex::build(path).ok());
            }
            // same bytes can carry different palettes: never dedupe those
            let ambiguous = matches!((&index, &raws[0]), (Some(Some(ix)), Some(b)) if ix.is_ambiguous(b));
            let key = if g.len() == 1 && !ambiguous {
                raws[0].as_ref().map(|b| {
                    use std::hash::{Hash, Hasher};
                    let mut hs = std::collections::hash_map::DefaultHasher::new();
                    (g[0].5, g[0].6, b).hash(&mut hs);
                    hs.finish()
                })
            } else {
                None
            };
            if let Some(src) = key.and_then(|k| seen.get(&k)) {
                let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("png").to_string();
                let (tok, dst) = out.reserve(&ext);
                links.push((src.clone(), dst));
                imgs.push(Line { x0, x1, y0, y1, size: 0.0, text: tok, token: true });
                continue;
            }
            // own decoder (lopdf lookup by raw bytes); written later in parallel
            if own_images {
                if index.is_none() {
                    index = Some(crate::pdfimg::ImgIndex::build(path).ok());
                }
                if let Some(Some(ix)) = &index {
                    let specs: Option<Vec<crate::pdfimg::Spec>> = raws.iter().map(|r| r.as_ref().and_then(|b| ix.spec(b))).collect();
                    if let Some(specs) = specs.filter(|v| v.iter().all(|s| s.w == v[0].w)) {
                        let hsum: u32 = specs.iter().map(|s| s.h).sum();
                        if specs[0].w < MIN_IMG || hsum < MIN_IMG {
                            continue;
                        }
                        let (tok, p) = out.reserve("png");
                        if std::env::var("RB_DEBUG").is_ok() {
                            let d: Vec<String> = specs.iter().map(|s| format!("{}x{} bpc{} {} {} mask{}", s.w, s.h, s.bpc, match &s.cs { crate::pdfimg::Cs::Gray => "gray".to_string(), crate::pdfimg::Cs::Rgb => "rgb".into(), crate::pdfimg::Cs::Indexed(p) => format!("idx{}", p.iter().filter(|c| **c != [0, 0, 0]).count()) }, match &s.codec { crate::pdfimg::Codec::Raw => "raw".to_string(), crate::pdfimg::Codec::Flate { predictor, .. } => format!("flate/p{predictor}"), crate::pdfimg::Codec::Ccitt { k, .. } => format!("ccitt k{k}") }, s.mask)).collect();
                            eprintln!("job {}: {:?}", p.file_name().unwrap().to_string_lossy(), d);
                        }
                        jobs.push(ImgJob {
                            path: p.clone(),
                            strips: raws.into_iter().map(Option::unwrap).zip(specs).collect(),
                            page: pi,
                            objs: g.iter().map(|m| (m.0, m.1, m.2, m.3, m.4)).collect(),
                        });
                        imgs.push(Line { x0, x1, y0, y1, size: 0.0, text: tok, token: true });
                        if let Some(k) = key {
                            seen.insert(k, p);
                        }
                        continue;
                    }
                }
            }
            // baseline / fallback: pdfium decodes, strips merged as RGBA
            let tf = std::time::Instant::now();
            let parts: Vec<(f32, f32, f32, f32, image::DynamicImage)> =
                g.iter().filter_map(|m| decode(m.4).map(|img| (m.0, m.1, m.2, m.3, img))).collect();
            crate::pdfimg::T_FALLBACK.fetch_add(tf.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
            if std::env::var("RB_DEBUG").is_ok() {
                eprintln!("fallback group p{pi}: {} strips, {:?}", g.len(), parts.iter().map(|p| (p.4.width(), p.4.height())).collect::<Vec<_>>());
            }
            let before = out.n_images;
            for (x0, y0, x1, y1, img) in merge_strips(parts) {
                if img.width() < MIN_IMG || img.height() < MIN_IMG {
                    continue;
                }
                let ts = std::time::Instant::now();
                let tok = out.save_dyn(&img)?;
                PROF_SAVE.fetch_add(ts.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
                imgs.push(Line { x0, x1, y0, y1, size: 0.0, text: tok, token: true });
            }
            if let (Some(k), true) = (key, out.n_images == before + 1) {
                seen.insert(k, out.dir.join("images").join(format!("{:06}.png", out.n_images)));
            }
        }
        PROF_IMG.fetch_add(ti.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        // (not in a scan's layer: its letter sizes are the OCR's guesses, «x; =» is no «x;⁼»)
        if !is_scan {
            attach_scripts(&mut spans);
        }
        let mut lines = layout::build_lines(spans);
        if !is_scan {
            drop_margin_numbers(&mut lines);
            cut_tables(&page, &mut lines, out)?;
        }
        lines.extend(imgs);
        pages.push(Page { width: w, lines });
    }
    // decode + write the own-path images in parallel; failures fall back to pdfium
    let tj = std::time::Instant::now();
    if !jobs.is_empty() {
        use rayon::prelude::*;
        let pool = rayon::ThreadPoolBuilder::new().num_threads(crate::pdfimg::threads()).build()?;
        let fails: Vec<usize> = pool.install(|| {
            jobs.par_iter()
                .enumerate()
                .filter_map(|(i, j)| {
                    let r = crate::pdfimg::encode_group(&j.strips).and_then(|b| Ok(std::fs::write(&j.path, b)?));
                    r.err().map(|_| i)
                })
                .collect()
        });
        for i in fails {
            let j = &jobs[i];
            let page = doc.pages().get(j.page as i32).map_err(|e| anyhow!("{e:?}"))?;
            let parts: Vec<(f32, f32, f32, f32, image::DynamicImage)> = j
                .objs
                .iter()
                .filter_map(|&(x0, y0, x1, y1, oi)| {
                    let o = page.objects().get(oi).ok()?;
                    let im = o.as_image_object()?;
                    im.get_raw_image().or_else(|_| im.get_processed_image(&doc)).ok().map(|img| (x0, y0, x1, y1, img))
                })
                .collect();
            if let Some((_, _, _, _, img)) = merge_strips(parts).into_iter().next() {
                Out::write_dyn_at(&img, &j.path)?;
            }
            out.notes.push(format!("{}: own image decoder failed, pdfium fallback", j.path.file_name().unwrap().to_string_lossy()));
        }
    }
    for (src, dst) in links {
        if std::fs::hard_link(&src, &dst).is_err() {
            std::fs::copy(&src, &dst)?;
        }
    }
    PROF_IMG.fetch_add(tj.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
    crate::pdfimg::T_PAR.fetch_add(tj.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
    Ok((pages, total))
}

/// Tables on a text page (`tables::find`) are cut out of a render of the page:
/// their lines go, a picture comes in their place. `RB_TABLES=0` keeps them as text.
fn cut_tables(page: &pdfium_render::prelude::PdfPage, lines: &mut Vec<Line>, out: &mut Out) -> Result<()> {
    use pdfium_render::prelude::*;
    if std::env::var("RB_TABLES").is_ok_and(|v| v == "0") {
        return Ok(());
    }
    let tabs = crate::tables::find(lines);
    if tabs.is_empty() {
        return Ok(());
    }
    let (w, h) = (page.width().value, page.height().value);
    let k = 200.0 / 72.0; // 200 dpi
    let cfg = PdfRenderConfig::new().set_target_width((w * k).round() as i32).set_target_height((h * k).round() as i32).render_form_data(true);
    let img = page.render_with_config(&cfg).map_err(|e| anyhow!("{e:?}"))?.as_image().map_err(|e| anyhow!("{e:?}"))?;
    let (iw, ih) = (img.width() as f32, img.height() as f32);
    for t in tabs {
        let pad = 4.0;
        let (x0, y0, x1, y1) = ((t.0 - pad).max(0.0), (t.1 - pad).max(0.0), (t.2 + pad).min(w), (t.3 + pad).min(h));
        let (px0, py0) = ((x0 * k).min(iw - 1.0) as u32, (y0 * k).min(ih - 1.0) as u32);
        let (px1, py1) = ((x1 * k).min(iw) as u32, (y1 * k).min(ih) as u32);
        if px1 <= px0 + 8 || py1 <= py0 + 8 {
            continue;
        }
        let crop = img.crop_imm(px0, py0, px1 - px0, py1 - py0);
        let crop = if crop.to_rgb8().pixels().all(|p| p.0[0] == p.0[1] && p.0[1] == p.0[2]) { image::DynamicImage::ImageLuma8(crop.to_luma8()) } else { image::DynamicImage::ImageRgb8(crop.to_rgb8()) };
        let tok = out.save_dyn(&crop)?;
        lines.retain(|l| l.token || !crate::tables::inside(l, &(x0, y0, x1, y1)));
        lines.push(Line { x0, y0, x1, y1, size: 0.0, text: tok, token: true });
    }
    Ok(())
}

struct ImgJob {
    path: std::path::PathBuf,
    strips: Vec<(Vec<u8>, crate::pdfimg::Spec)>,
    page: usize,
    objs: Vec<(f32, f32, f32, f32, usize)>,
}

/// Child side of `pdfium_par`: extract a page range into <dir>/pages.json + <dir>/images/.
pub fn pdfium_child(path: &Path, a: usize, b: usize, dir: &Path) -> Result<()> {
    let mut out = Out::new(dir)?;
    let (pages, _) = pdfium_pages(path, &mut out, Some((a, b)))?;
    let v: Vec<(f32, Vec<(f32, f32, f32, f32, f32, &str, bool)>)> = pages
        .iter()
        .map(|p| (p.width, p.lines.iter().map(|l| (l.x0, l.y0, l.x1, l.y1, l.size, l.text.as_str(), l.token)).collect()))
        .collect();
    std::fs::write(dir.join("pages.json"), serde_json::to_string(&(out.n_images, v))?)?;
    Ok(())
}

/// Same output as `pdfium`, but page ranges are extracted by worker processes in parallel
/// (pdfium is not thread-safe); layout/headings/cleanup still run once over all pages.
pub fn pdfium_par(path: &Path, out: &mut Out) -> Result<PdfResult> {
    let total = {
        let pdfium = pdfium_lib()?;
        let doc = pdfium.load_pdf_from_file(path, None).map_err(|e| anyhow!("{e:?}"))?;
        doc.pages().len() as usize
    };
    let cores = crate::pdfimg::threads(); // capped (default min(6, cores))
    let workers = cores.min(total.div_ceil(16)).max(1);
    if workers == 1 {
        return pdfium(path, out);
    }
    let exe = std::env::current_exe()?;
    let tmp = out.dir.join("_par");
    let mut kids = Vec::new();
    for w in 0..workers {
        let (a, b) = (w * total / workers, (w + 1) * total / workers);
        let d = tmp.join(format!("{w}"));
        let c = std::process::Command::new(&exe)
            .env("RB_THREADS", "1") // parallelism comes from the worker processes
            .args(["pdfium-pages", &a.to_string(), &b.to_string()])
            .arg(path)
            .arg(&d)
            .spawn()?;
        kids.push((c, d));
    }
    let mut dirs = Vec::new();
    for (mut c, d) in kids {
        if !c.wait()?.success() {
            anyhow::bail!("pdfium worker failed");
        }
        dirs.push(d);
    }
    let mut pages = merge_ranges(out, &dirs)?;
    let _ = std::fs::remove_dir_all(&tmp);
    let marks = crate::outline::for_file(path, pages.len());
    Ok(PdfResult { raw: layout::render_marked(&mut pages, true, &marks, false), pages: total, ocr_pages: 0 })
}

/// Merge page-range results (dirs in page order) written by `pdfium_child`: pages in order,
/// image ids offset so they stay sequential; files moved into out/images.
pub fn merge_ranges(out: &mut Out, dirs: &[std::path::PathBuf]) -> Result<Vec<Page>> {
    let mut pages = Vec::new();
    let mut offset = out.n_images;
    for d in dirs {
        let (n, v): (usize, Vec<(f32, Vec<(f32, f32, f32, f32, f32, String, bool)>)>) =
            serde_json::from_str(&std::fs::read_to_string(d.join("pages.json"))?)?;
        for (width, ls) in v {
            let lines = ls
                .into_iter()
                .map(|(x0, y0, x1, y1, size, text, token)| {
                    let text = if token {
                        let k: usize = text[6..12].parse().unwrap();
                        crate::out::token(&format!("{:06}", k + offset))
                    } else {
                        text
                    };
                    Line { x0, y0, x1, y1, size, text, token }
                })
                .collect();
            pages.push(Page { width, lines });
        }
        for e in std::fs::read_dir(d.join("images"))? {
            let p = e?.path();
            let k: usize = p.file_stem().unwrap().to_string_lossy().parse()?;
            let ext = p.extension().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
            *out.formats.entry(ext.clone()).or_default() += 1;
            std::fs::rename(&p, out.dir.join("images").join(format!("{:06}.{ext}", k + offset)))?;
        }
        offset += n;
    }
    out.n_images = offset;
    Ok(pages)
}

/// pdfium's own text extraction (FPDFText_GetText, content order) + images at page end
pub fn pdfium_text(path: &Path, out: &mut Out) -> Result<PdfResult> {
    use pdfium_render::prelude::*;
    let pdfium = pdfium_lib()?;
    let doc = pdfium.load_pdf_from_file(path, None).map_err(|e| anyhow!("{e:?}"))?;
    let mut raw = String::new();
    let mut n = 0;
    for (i, page) in doc.pages().iter().enumerate() {
        if i > 0 {
            raw.push('\x0C');
        }
        n += 1;
        raw.push_str(&page.text().map_err(|e| anyhow!("{e:?}"))?.all().replace("\r\n", "\n"));
        for o in page.objects().iter() {
            if let Some(im) = o.as_image_object() {
                if let Ok(img) = im.get_raw_image().or_else(|_| im.get_processed_image(&doc)) {
                    if img.width() >= MIN_IMG && img.height() >= MIN_IMG {
                        raw.push_str(&format!("\n\n{}\n\n", out.save_dyn(&img)?));
                    }
                }
            }
        }
    }
    Ok(PdfResult { raw, pages: n, ocr_pages: 0 })
}

// ---------------------------------------------------------------- mupdf
#[cfg(feature = "mupdf")]
pub fn mupdf(path: &Path, out: &mut Out, reorder: bool) -> Result<PdfResult> {
    use mupdf::{Document, TextPageFlags, text_page::TextBlockType};
    let doc = Document::open(path.to_str().unwrap())?;
    let mut pages = Vec::new();
    for page in doc.pages()? {
        let page = page?;
        let b = page.bounds()?;
        let tp = page.to_text_page(TextPageFlags::PRESERVE_IMAGES | TextPageFlags::DEHYPHENATE)?;
        let mut lines = Vec::new();
        for blk in tp.blocks() {
            match blk.r#type() {
                TextBlockType::Text => {
                    for l in blk.lines() {
                        let mut s = String::new();
                        let mut size = 0f32;
                        let mut n = 0f32;
                        for c in l.chars() {
                            if let Some(ch) = c.char() {
                                s.push(ch);
                                size += c.size();
                                n += 1.0;
                            }
                        }
                        let t = s.trim();
                        if t.is_empty() {
                            continue;
                        }
                        let r = l.bounds();
                        lines.push(Line {
                            x0: r.x0 - b.x0,
                            x1: r.x1 - b.x0,
                            y0: r.y0 - b.y0,
                            y1: r.y1 - b.y0,
                            size: size / n.max(1.0),
                            text: t.to_string(),
                            token: false,
                        });
                    }
                }
                TextBlockType::Image => {
                    let Some(im) = blk.image() else { continue };
                    if im.width() < MIN_IMG || im.height() < MIN_IMG {
                        continue;
                    }
                    let r = blk.bounds();
                    let tok = match im.to_pixmap() {
                        Ok(pm) => {
                            out.n_images += 1;
                            let id = format!("{:06}", out.n_images);
                            let p = out.dir.join("images").join(format!("{id}.png"));
                            match pm.save_as(p.to_str().unwrap(), mupdf::ImageFormat::PNG) {
                                Ok(_) => crate::out::token(&id),
                                Err(e) => {
                                    out.notes.push(format!("{id}: save failed {e}"));
                                    crate::out::token(&id)
                                }
                            }
                        }
                        Err(e) => {
                            out.notes.push(format!("image decode failed {e}"));
                            continue;
                        }
                    };
                    lines.push(Line { x0: r.x0, x1: r.x1, y0: r.y0, y1: r.y1, size: 0.0, text: tok, token: true });
                }
                _ => {}
            }
        }
        pages.push(Page { width: b.x1 - b.x0, lines });
    }
    let n = pages.len();
    Ok(PdfResult { raw: layout::render(&mut pages, reorder), pages: n, ocr_pages: 0 })
}

// ---------------------------------------------------------------- pdf-extract (pure Rust)
pub fn pdf_extract(path: &Path, _out: &mut Out) -> Result<PdfResult> {
    let pages = pdf_extract::extract_text_by_pages(path).map_err(|e| anyhow!("{e}"))?;
    Ok(PdfResult { pages: pages.len(), raw: pages.join("\x0C"), ocr_pages: 0 })
}

// ---------------------------------------------------------------- lopdf (pure Rust)
pub fn lopdf(path: &Path, out: &mut Out) -> Result<PdfResult> {
    let doc = lopdf::Document::load(path).context("lopdf load")?;
    let pages = doc.get_pages();
    let mut raw = String::new();
    for (i, (num, id)) in pages.iter().enumerate() {
        if i > 0 {
            raw.push('\x0C');
        }
        raw.push_str(&doc.extract_text(&[*num]).unwrap_or_default());
        if let Ok(imgs) = doc.get_page_images(*id) {
            for im in imgs {
                if im.width < MIN_IMG as i64 || im.height < MIN_IMG as i64 {
                    continue;
                }
                let f = im.filters.clone().unwrap_or_default();
                if f.iter().any(|x| x == "DCTDecode") {
                    raw.push_str(&format!("\n\n{}\n\n", out.save_bytes(im.content, "x.jpg")?));
                } else {
                    out.notes.push(format!("page {num}: skipped non-JPEG image ({f:?})"));
                }
            }
        }
    }
    Ok(PdfResult { pages: pages.len(), raw, ocr_pages: 0 })
}

// ---------------------------------------------------------------- pdf_oxide (pure Rust, own markdown)
#[cfg(feature = "oxide")]
pub fn oxide(path: &Path, out: &mut Out) -> Result<PdfResult> {
    use pdf_oxide::PdfDocument;
    use pdf_oxide::converters::{ConversionOptions, ReadingOrderMode};
    let doc = PdfDocument::open(path).map_err(|e| anyhow!("{e}"))?;
    let tmp = out.dir.join("_oxide_imgs");
    std::fs::create_dir_all(&tmp)?;
    let opts = ConversionOptions {
        detect_headings: true,
        include_images: true,
        embed_images: false,
        image_output_dir: Some(tmp.to_string_lossy().into_owned()),
        reading_order_mode: ReadingOrderMode::ColumnAware,
        strip_running_headers_footers: true,
        ..Default::default()
    };
    let n = doc.page_count().map_err(|e| anyhow!("{e}"))?;
    let mut raw = String::new();
    for i in 0..n {
        if i > 0 {
            raw.push('\x0C');
        }
        let md = doc.to_markdown(i, &opts).unwrap_or_else(|e| format!("\n<!-- page {i} failed: {e} -->\n"));
        raw.push_str(&md);
    }
    let raw = crate::relink_md_images(&raw, &tmp, out)?;
    let _ = std::fs::remove_dir_all(&tmp);
    Ok(PdfResult { raw, pages: n, ocr_pages: 0 })
}

/// Merge images that are vertically adjacent bands of one picture (same left/right edge,
/// touching top/bottom). Returns (x0, y0, x1, y1, image) in top-left coordinates.
pub fn merge_strips(
    mut v: Vec<(f32, f32, f32, f32, image::DynamicImage)>,
) -> Vec<(f32, f32, f32, f32, image::DynamicImage)> {
    v.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap().then(a.1.partial_cmp(&b.1).unwrap()));
    let mut out: Vec<(f32, f32, f32, f32, Vec<image::DynamicImage>)> = Vec::new();
    for (x0, y0, x1, y1, img) in v {
        if let Some(last) = out.last_mut() {
            if (last.0 - x0).abs() < 1.5 && (last.2 - x1).abs() < 1.5 && (y0 - last.3).abs() < 1.5 {
                last.3 = y1;
                last.4.push(img);
                continue;
            }
        }
        out.push((x0, y0, x1, y1, vec![img]));
    }
    out.into_iter()
        .map(|(x0, y0, x1, y1, parts)| {
            if parts.len() == 1 {
                return (x0, y0, x1, y1, parts.into_iter().next().unwrap());
            }
            let w = parts.iter().map(|p| p.width()).max().unwrap_or(1);
            let parts: Vec<image::RgbaImage> = parts
                .into_iter()
                .map(|p| {
                    let p = if p.width() != w {
                        p.resize_exact(w, (p.height() as u64 * w as u64 / p.width().max(1) as u64).max(1) as u32, image::imageops::FilterType::Triangle)
                    } else {
                        p
                    };
                    p.to_rgba8()
                })
                .collect();
            let hsum: u32 = parts.iter().map(|p| p.height()).sum();
            let mut canvas = image::RgbaImage::new(w, hsum);
            let mut y = 0;
            for p in &parts {
                image::imageops::replace(&mut canvas, p, 0, y as i64);
                y += p.height();
            }
            (x0, y0, x1, y1, image::DynamicImage::ImageRgba8(canvas))
        })
        .collect()
}

/// Same grouping rule as `merge_strips` (sort by x0,y0; same left/right edge; touching),
/// on metadata only, so encoded images can be passed through without decoding.
pub fn group_strips<T: Copy>(mut v: Vec<(f32, f32, f32, f32, usize, u32, u32, T)>) -> Vec<Vec<(f32, f32, f32, f32, usize, u32, u32, T)>> {
    v.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap().then(a.1.partial_cmp(&b.1).unwrap()));
    let mut out: Vec<Vec<(f32, f32, f32, f32, usize, u32, u32, T)>> = Vec::new();
    for m in v {
        if let Some(g) = out.last_mut() {
            let last = *g.last().unwrap();
            let first = g[0];
            if (first.0 - m.0).abs() < 1.5 && (first.2 - m.2).abs() < 1.5 && (m.1 - last.3).abs() < 1.5 {
                g.push(m);
                continue;
            }
        }
        out.push(vec![m]);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(base: &str, kind: Script, script: &str) -> String {
        let mut t = base.to_string();
        let mut st = Script::None;
        for c in script.chars() {
            push_script(&mut t, &mut st, kind, c);
        }
        end_script(&mut t, &mut st);
        t
    }

    #[test]
    fn scripts() {
        assert_eq!(run("10", Script::Sup, "−9"), "10⁻⁹");
        assert_eq!(run("мм", Script::Sup, "2"), "мм²");
        assert_eq!(run("step_num", Script::Sup, "−0.5"), "step_num^(−0.5)");
        assert_eq!(run("β", Script::Sub, "1"), "β₁");
        assert_eq!(run("PE", Script::Sub, "(pos,2i)"), "PE(pos,2i)");
        assert_eq!(run("d", Script::Sub, "model"), "dmodel");
    }

    fn line(x0: f32, y0: f32, text: &str) -> Line {
        Line { x0, y0, x1: x0 + text.len() as f32 * 5.0, y1: y0 + 10.0, size: 10.0, text: text.into(), token: false }
    }

    #[test]
    fn margin_numbers() {
        let mut l = vec![
            line(40.0, 100.0, "5"),
            line(70.0, 100.0, "The library defines atomic operations and mutexes."),
            line(70.0, 112.0, "These operations play a special role in making it"),
            line(70.0, 124.0, "visible to another thread in the program at once."),
            line(40.0, 136.0, "6 NOTE 2 For example, a call that acquires a mutex"),
            line(70.0, 148.0, "will perform an acquire operation on the locations."),
            line(70.0, 160.0, "регистрация параметров срабатывания защит в журнале на"),
            line(40.0, 172.0, "100 событий and the rest of a wrapped line of words"),
        ];
        drop_margin_numbers(&mut l);
        let t: Vec<&str> = l.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(t[0], "The library defines atomic operations and mutexes.");
        assert_eq!(t[3], "NOTE 2 For example, a call that acquires a mutex");
        assert!(t[6].starts_with("100 событий"), "{t:?}"); // a wrapped line, not a paragraph number
    }
}
