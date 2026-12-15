//! DjVu: the text layer (pure Rust, djvu-rs: builds for the phone as is).
//!
//! Every DjVu page is a picture, so each page is either a scan with a usable
//! text layer (`l`: its lines have boxes and its words look like words) or one
//! to OCR (`o`). A document with any `o` page, or with layer pages (all of them
//! are scans), goes the scan way: `rb-convert ocr` takes the layer lines, checks
//! the doubtful ones against OCR and cuts pictures and tables out of the page
//! (as for scanned PDFs). `convert` (the `djvu` engine: the layer as it is,
//! paragraphs from its zones, no pictures) stays for an explicit `--engine djvu`.

use anyhow::{Result, anyhow};
use djvu_rs::text::{TextZone, TextZoneKind};
use djvu_rs::DjVuDocument;
use std::path::Path;

use crate::pagekind::Kind;

pub fn open(path: &Path) -> Result<DjVuDocument> {
    let data = std::fs::read(path)?;
    DjVuDocument::parse(&data).map_err(|e| anyhow!("djvu: {e}"))
}

/// Line zones under `z`, in order.
fn line_zones<'a>(z: &'a TextZone, out: &mut Vec<&'a TextZone>) {
    if z.kind == TextZoneKind::Line {
        out.push(z);
    } else {
        for c in &z.children {
            line_zones(c, out);
        }
    }
}

/// A line zone's text: its words with single spaces.
fn line_text(z: &TextZone) -> String {
    let words: Vec<&str> = z.children.iter().map(|w| w.text.trim()).filter(|t| !t.is_empty()).collect();
    if words.is_empty() { z.text.split_whitespace().collect::<Vec<_>>().join(" ") } else { words.join(" ") }
}

/// The lines of page `i`'s text layer, in the pixels of a `w`×`h` render of it
/// (the page's rotation applied).
pub fn layer_lines(doc: &DjVuDocument, i: usize, w: u32, h: u32) -> Vec<crate::layout::Line> {
    let Ok(page) = doc.page(i) else { return Vec::new() };
    let Ok(Some(layer)) = page.text_layer_at_size(w, h) else { return Vec::new() };
    let mut zones = Vec::new();
    for z in &layer.zones {
        line_zones(z, &mut zones);
    }
    zones
        .into_iter()
        .filter_map(|z| {
            let text = line_text(z);
            let r = &z.rect;
            (!text.is_empty() && r.width > 0 && r.height > 0).then(|| crate::layout::Line {
                x0: r.x as f32,
                y0: r.y as f32,
                x1: (r.x + r.width) as f32,
                y1: (r.y + r.height) as f32,
                size: r.height as f32,
                text,
                token: false,
            })
        })
        .collect()
}

/// Every page's kind and layer text: `l` when the layer has line boxes and its
/// words look like words (`pagekind::kind_of` of a scan), else `o`.
pub fn page_kinds_texts(path: &Path) -> Result<(Vec<Kind>, Vec<String>)> {
    let doc = open(path)?;
    Ok((0..doc.page_count())
        .map(|i| {
            let layer = doc.page(i).ok().and_then(|p| p.text_layer().ok().flatten());
            let Some(layer) = layer else { return (Kind::Ocr, String::new()) };
            let mut zones = Vec::new();
            for z in &layer.zones {
                line_zones(z, &mut zones);
            }
            let kind = if zones.is_empty() { Kind::Ocr } else { crate::pagekind::kind_of(&layer.text, true) };
            (kind, layer.text)
        })
        .unzip())
}

/// The scan way (`rb-convert ocr`, hybrid): any page to OCR or layer pages, as
/// `pagekind::needs_scan_route` decides for a PDF.
pub fn is_scanned(path: &Path) -> Result<bool> {
    let (kinds, _) = page_kinds_texts(path)?;
    Ok(kinds.is_empty() || crate::pagekind::needs_scan_route(&kinds))
}

/// Paragraphs of one page, as markdown paragraphs.
fn page_text(doc: &DjVuDocument, i: usize) -> String {
    let Ok(page) = doc.page(i) else { return String::new() };
    let Ok(Some(layer)) = page.text_layer() else { return String::new() };
    let paras: Vec<String> = layer.reflowable_text().into_iter().map(|p| join_lines(&p.lines)).filter(|t| !t.is_empty()).collect();
    paras.join("\n\n")
}

/// A paragraph's lines in one: a hyphen at a line end before a lowercase letter
/// (any script: djvu-rs joins only ASCII) is a word broken in two.
fn join_lines(lines: &[String]) -> String {
    let mut out = String::new();
    for l in lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty()) {
        if out.is_empty() {
            out.push_str(l);
        } else if out.ends_with('-') && l.chars().next().is_some_and(char::is_lowercase) && out[..out.len() - 1].chars().last().is_some_and(char::is_alphabetic) {
            out.pop();
            out.push_str(l);
        } else {
            out.push(' ');
            out.push_str(l);
        }
    }
    out
}

/// The document's text (pages in order, paragraphs separated by blank lines) and its page count.
pub fn convert(path: &Path) -> Result<(String, usize)> {
    let data = std::fs::read(path)?;
    let doc = DjVuDocument::parse(&data).map_err(|e| anyhow!("djvu: {e}"))?;
    let total = doc.page_count();
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get()).min(6).min(total.max(1));
    let mut pages = vec![String::new(); total];
    // each thread its own copy of the document: page decoding keeps caches inside it
    std::thread::scope(|s| {
        let chunks: Vec<(usize, &mut [String])> = {
            let size = total.div_ceil(threads).max(1);
            pages.chunks_mut(size).enumerate().map(|(k, c)| (k * size, c)).collect()
        };
        for (first, chunk) in chunks {
            let data = &data;
            s.spawn(move || {
                let Ok(doc) = DjVuDocument::parse(data) else { return };
                for (j, slot) in chunk.iter_mut().enumerate() {
                    *slot = page_text(&doc, first + j);
                }
            });
        }
    });
    let text: Vec<String> = pages.into_iter().filter(|p| !p.is_empty()).collect();
    Ok((text.join("\n\n"), total))
}

#[cfg(test)]
mod tests {
    use super::*;
    use djvu_rs::Bitmap;
    use djvu_rs::djvu_encode::PageEncoder;
    use djvu_rs::text::{Rect, TextLayer, TextZone, TextZoneKind};

    /// A page with a text layer of `paras` (each a list of lines), or an image-only page.
    fn page(paras: &[&[&str]], scan: bool) -> Vec<u8> {
        let (w, h) = (1200u32, 1600u32);
        let mut bm = Bitmap::new(w, h);
        // something black on the page (a "scan" is only this)
        for y in 200..260 {
            for x in 100..(if scan { 1100 } else { 400 }) {
                bm.set(x, y, true);
            }
        }
        let mut enc = PageEncoder::from_bitmap(&bm);
        if !scan {
            let mut text = String::new();
            let mut para_zones = Vec::new();
            let mut y = 300;
            for (pi, lines) in paras.iter().enumerate() {
                let mut line_zones = Vec::new();
                let para_start = text.len();
                for (li, l) in lines.iter().enumerate() {
                    line_zones.push(TextZone { kind: TextZoneKind::Line, rect: Rect { x: 100, y, width: 1000, height: 40 }, text: l.to_string(), children: Vec::new() });
                    text.push_str(l);
                    if li + 1 < lines.len() {
                        text.push('\n');
                    }
                    y += 50;
                }
                let para_text = text[para_start..].to_string();
                if pi + 1 < paras.len() {
                    text.push('\u{1f}');
                }
                para_zones.push(TextZone { kind: TextZoneKind::Para, rect: Rect { x: 100, y: y - 50 * lines.len() as u32, width: 1000, height: 50 * lines.len() as u32 }, text: para_text, children: line_zones });
                y += 40;
            }
            let root = TextZone { kind: TextZoneKind::Page, rect: Rect { x: 0, y: 0, width: w, height: h }, text: text.clone(), children: para_zones };
            enc = enc.with_text_layer(TextLayer { text, zones: vec![root] });
        }
        enc.encode().expect("encode")
    }

    /// Makes the test DjVu files in test_group/added/ (with and without a text layer)
    /// and converts them: `cargo test --release djvu -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn djvu_samples() {
        let dir = Path::new("../../test_group/added");
        let p1: &[&[&str]] = &[&["Остров Сахалин. Глава первая: город", "Николаевск-на-Амуре и пароход «Байкал»."], &["Второй абзац страницы: Амур здесь очень ши-", "рок, до моря осталось только 27 вёрст."]];
        let p2: &[&[&str]] = &[&["Second page, a paragraph in English that goes on", "over two lines of the page."], &["And one more paragraph."]];
        let p3: &[&[&str]] = &[&["Третья страница, последний абзац."]];
        let text_pages = [page(p1, false), page(p2, false), page(p3, false), page(p1, false)];
        let refs: Vec<&[u8]> = text_pages.iter().map(|v| v.as_slice()).collect();
        let doc = djvu_rs::djvm::merge(&refs).expect("merge");
        let with_text = dir.join("SYNTHETIC_djvu_text-layer_ru-en.djvu");
        std::fs::write(&with_text, doc).unwrap();
        let scan_pages = [page(&[], true), page(&[], true), page(&[], true)];
        let refs: Vec<&[u8]> = scan_pages.iter().map(|v| v.as_slice()).collect();
        let scan = dir.join("SYNTHETIC_djvu_scanned_image-only.djvu");
        std::fs::write(&scan, djvu_rs::djvm::merge(&refs).expect("merge")).unwrap();

        assert_eq!(page_kinds_texts(&with_text).unwrap().0, vec![Kind::ScanLayer; 4]);
        assert!(is_scanned(&with_text).unwrap()); // layer pages are scans: the hybrid OCR way
        assert!(is_scanned(&scan).unwrap());
        let (t, n) = convert(&with_text).unwrap();
        eprintln!("{n} pages:\n{t}");
        assert_eq!(n, 4);
        assert!(t.contains("Амур здесь очень широк, до моря"), "hyphen joined");
        assert!(t.contains("Николаевск-на-Амуре и пароход «Байкал».\n\nВторой абзац"), "paragraphs split");
        assert!(t.contains("over two lines of the page.\n\nAnd one more paragraph."));
    }

    /// A scanned DjVu from a PDF, for testing the hybrid OCR on a real book:
    /// each page rendered at 300 dpi to black and white (JB2) with the PDF's text
    /// (or hidden OCR layer) as the DjVu layer, line by line.
    /// `RB_PDF=in.pdf RB_DJVU=out.djvu cargo test --release pdf_to_djvu -- --ignored`
    #[test]
    #[ignore]
    fn pdf_to_djvu() {
        use pdfium_render::prelude::*;
        let (Ok(src), Ok(dst)) = (std::env::var("RB_PDF"), std::env::var("RB_DJVU")) else { return };
        let src = Path::new(&src);
        let tmp = std::env::temp_dir().join("rb_pdf_to_djvu");
        let mut out = crate::out::Out::new(&tmp).unwrap();
        let (pages, _) = crate::pdf::pdfium_pages_opt(src, &mut out, None, &|_| true).unwrap();
        let pdfium = crate::pdf::pdfium_lib().unwrap();
        let pdf = pdfium.load_pdf_from_file(src, None).unwrap();
        let mut encoded = Vec::new();
        for (i, (page, p)) in pdf.pages().iter().zip(&pages).enumerate() {
            let k = 300.0 / 72.0;
            let w = (page.width().value * k) as u32;
            let img = page.render_with_config(&PdfRenderConfig::new().set_target_width(w as i32)).unwrap().as_image().unwrap().to_luma8();
            let (w, h) = img.dimensions();
            let mut bm = Bitmap::new(w, h);
            for (x, y, px) in img.enumerate_pixels() {
                if px.0[0] < 140 {
                    bm.set(x, y, true);
                }
            }
            let k = w as f32 / p.width.max(1.0);
            let mut text = String::new();
            let mut zones = Vec::new();
            for l in p.lines.iter().filter(|l| !l.token && !l.text.trim().is_empty()) {
                let (x0, y0) = ((l.x0 * k).max(0.0) as u32, (l.y0 * k).max(0.0) as u32);
                let (x1, y1) = (((l.x1 * k) as u32).min(w), ((l.y1 * k) as u32).min(h));
                if x1 <= x0 || y1 <= y0 {
                    continue;
                }
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(l.text.trim());
                zones.push(TextZone { kind: TextZoneKind::Line, rect: Rect { x: x0, y: y0, width: x1 - x0, height: y1 - y0 }, text: l.text.trim().to_string(), children: Vec::new() });
            }
            let root = TextZone { kind: TextZoneKind::Page, rect: Rect { x: 0, y: 0, width: w, height: h }, text: text.clone(), children: zones };
            let mut enc = PageEncoder::from_bitmap(&bm).with_dpi(300);
            if !text.is_empty() {
                enc = enc.with_text_layer(TextLayer { text, zones: vec![root] });
            }
            encoded.push(enc.encode().expect("encode"));
            eprintln!("page {i}");
        }
        let refs: Vec<&[u8]> = encoded.iter().map(|v| v.as_slice()).collect();
        std::fs::write(&dst, djvu_rs::djvm::merge(&refs).expect("merge")).unwrap();
    }
}
