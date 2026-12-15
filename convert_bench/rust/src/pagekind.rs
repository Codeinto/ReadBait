//! Page by page: is it text, a scan with a usable text layer, or a scan to OCR.
//!
//! A page is a scan when one picture covers > 60% of it (or pictures do and there
//! is no text: strips of one scan). A scan with < 20 chars of text
//! has no layer; a layer counts only if its words look like words (`quality`).
//! Vector-text pages go to OCR only when their text is broken outright (a broken
//! font encoding), never for a few odd words, so formulas and code stay text.

use anyhow::{Result, anyhow};
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Real text (vector PDF page): extract as is.
    Text,
    /// A scanned page with a good text layer: take the layer, never the page picture.
    ScanLayer,
    /// A scan without a text layer, or with a bad one: OCR it.
    Ocr,
}

impl Kind {
    pub fn code(self) -> char {
        match self {
            Kind::Text => 't',
            Kind::ScanLayer => 'l',
            Kind::Ocr => 'o',
        }
    }
    pub fn from_code(c: char) -> Option<Kind> {
        match c {
            't' => Some(Kind::Text),
            'l' => Some(Kind::ScanLayer),
            'o' => Some(Kind::Ocr),
            _ => None,
        }
    }
}

/// A scan's layer is usable at this share of plausible words and above.
pub const SCAN_LAYER_MIN: f32 = 0.9;
/// Vector text below this share is broken (wrong encoding): OCR it.
const TEXT_MIN: f32 = 0.5;
/// Images cover more than this share of the page: a scan.
pub const SCAN_COVER: f32 = 0.6;

const VOWELS: &str = "aeiouyAEIOUYаеёиоуыэюяАЕЁИОУЫЭЮЯ";

#[derive(Clone, Copy, PartialEq)]
enum Script {
    Latin,
    Cyrillic,
    Other,
}

fn script(c: char) -> Script {
    match c {
        'a'..='z' | 'A'..='Z' | '\u{C0}'..='\u{24F}' => Script::Latin,
        '\u{400}'..='\u{4FF}' => Script::Cyrillic,
        _ => Script::Other,
    }
}

/// Share of plausible words among the words of `text` (1.0 with no words to judge),
/// plus the number of words judged. Numbers, abbreviations with dots, paths and
/// mixes with digits are not judged; garbage symbols inside a word, mixed
/// alphabets, no vowel in a long word, a capital inside a word that starts small, overlong
/// tokens (glued words), stray single letters and U+FFFD / private-use chars are bad.
/// `strict` (vector text: code, formulas): only all-letter words of 2+ letters are judged.
pub fn quality(text: &str, strict: bool) -> (f32, usize) {
    let (mut good, mut bad) = (0usize, 0usize);
    for tok in text.split_whitespace() {
        let w = tok.trim_matches(|c: char| !c.is_alphanumeric());
        if tok.chars().any(|c| c == '\u{FFFD}' || ('\u{E000}'..='\u{F8FF}').contains(&c)) {
            bad += 1;
            continue;
        }
        if w.is_empty() || !w.chars().any(char::is_alphabetic) {
            continue;
        }
        if w.chars().any(|c| c.is_ascii_digit() || matches!(c, '.' | '/' | '_' | '\\' | '@' | ':' | '=' | '+' | '#' | '&' | '%')) {
            continue;
        }
        if w.chars().any(|c| !(c.is_alphabetic() || matches!(c, '-' | '\'' | '’' | '‐'))) {
            if !strict {
                bad += 1;
            }
            continue;
        }
        let letters: Vec<char> = w.chars().filter(|c| c.is_alphabetic()).collect();
        let n = letters.len();
        let s0 = script(letters[0]);
        if letters.iter().any(|&c| script(c) != s0) {
            bad += 1;
            continue;
        }
        if s0 == Script::Other {
            continue; // Greek, CJK, ...: no rules here
        }
        if n == 1 {
            if strict {
                continue;
            }
            // single letters that are words on their own (en / ru); others are OCR crumbs
            if "aAIiоОвВсСкКуУяЯиИаА".contains(letters[0]) {
                good += 1;
            } else {
                bad += 1;
            }
            continue;
        }
        if n > 24 {
            bad += 1;
            continue;
        }
        if n >= 4 && !letters.iter().any(|c| VOWELS.contains(*c)) {
            bad += 1;
            continue;
        }
        // «tHe», «rnoDel»: a capital inside a word that starts small (TextTiling, McDonald are fine)
        if letters[0].is_lowercase() && letters.windows(2).any(|p| p[0].is_lowercase() && p[1].is_uppercase()) {
            bad += 1;
            continue;
        }
        good += 1;
    }
    let n = good + bad;
    (if n == 0 { 1.0 } else { good as f32 / n as f32 }, n)
}

/// Share of non-space chars that are neither letters nor digits: a broken font
/// encoding shows up as runs of symbols («!#$K"*$ :;»).
fn symbol_share(text: &str) -> f32 {
    let (mut sym, mut all) = (0usize, 0usize);
    for c in text.chars().filter(|c| !c.is_whitespace()) {
        all += 1;
        if !c.is_alphanumeric() && !matches!(c, '.' | ',' | '-' | '_' | '…' | '·' | '(' | ')') {
            sym += 1;
        }
    }
    if all == 0 { 0.0 } else { sym as f32 / all as f32 }
}

/// The kind of a page from its text and whether it is a scan (one picture covers
/// most of it, or pictures cover it and there is no text).
pub fn kind_of(text: &str, scan: bool) -> Kind {
    let chars = text.chars().filter(|c| !c.is_whitespace()).count();
    if scan {
        let (q, words) = quality(text, false);
        if chars < 20 || words < 5 || q < SCAN_LAYER_MIN {
            Kind::Ocr
        } else {
            Kind::ScanLayer
        }
    } else if chars >= 100 && symbol_share(text) > 0.45 {
        Kind::Ocr
    } else if chars >= 20 && {
        let (q, words) = quality(text, true);
        words >= 20 && q < TEXT_MIN
    } {
        Kind::Ocr
    } else {
        Kind::Text
    }
}

/// The share of the page covered by images (summed boxes, clipped to the page)
/// and whether one picture alone covers most of it (a scanned page: its text, if
/// any, is an OCR layer, invisible or not; a form frame cut in strips is not).
fn look(page: &pdfium_render::prelude::PdfPage) -> (f32, bool) {
    use pdfium_render::prelude::*;
    let (w, h) = (page.width().value, page.height().value);
    let area = (w * h).max(1.0);
    let (mut img, mut big) = (0f32, false);
    let (cl, ct) = crate::pdf::page_origin(page);
    for o in page.objects().iter() {
        if o.as_image_object().is_none() {
            continue;
        }
        let Ok(b) = o.bounds() else { continue };
        let (x0, x1) = ((b.left().value - cl).max(0.0), (b.right().value - cl).min(w));
        let (y0, y1) = ((ct - b.top().value).max(0.0), (ct - b.bottom().value).min(h));
        let a = (x1 - x0).max(0.0) * (y1 - y0).max(0.0);
        img += a;
        big |= a > area * SCAN_COVER;
    }
    (img / area, big)
}

/// Kinds of all pages of a PDF, with each page's word quality (for `rb-convert pages`).
pub fn classify_pdf_detail(path: &Path) -> Result<Vec<(Kind, f32, usize, f32)>> {
    Ok(classify_pdf_full(path)?.into_iter().map(|d| (d.0, d.1, d.2, d.3)).collect())
}

/// `classify_pdf_detail` with each page's text.
fn classify_pdf_full(path: &Path) -> Result<Vec<(Kind, f32, usize, f32, String)>> {
    let pdfium = crate::pdf::pdfium_lib()?;
    let doc = pdfium.load_pdf_from_file(path, None).map_err(|e| anyhow!("{e:?}"))?;
    let mut v = Vec::with_capacity(doc.pages().len() as usize);
    for page in doc.pages().iter() {
        let text = page.text().map(|t| t.all()).unwrap_or_default();
        let (cover, big) = look(&page);
        let chars = text.chars().filter(|c| !c.is_whitespace()).count();
        let scan = big || cover > SCAN_COVER && chars < 20;
        let (q, words) = quality(&text, !scan);
        v.push((kind_of(&text, scan), q, words, cover, text));
    }
    Ok(v)
}

/// Kinds and the text of every page (for the book's own word list).
pub fn classify_pdf_texts(path: &Path) -> Result<(Vec<Kind>, Vec<String>)> {
    Ok(classify_pdf_full(path)?.into_iter().map(|d| (d.0, d.4)).unzip())
}

pub fn classify_pdf(path: &Path) -> Result<Vec<Kind>> {
    Ok(classify_pdf_detail(path)?.into_iter().map(|d| d.0).collect())
}

/// The PDF goes the scan way (the OCR queue, page by page) when a page needs OCR or
/// more than a fifth of the pages are scans with a text layer (a scanned book: its
/// page pictures must not land in the text). Otherwise the plain text extraction.
pub fn needs_scan_route(kinds: &[Kind]) -> bool {
    let ocr = kinds.iter().filter(|k| **k == Kind::Ocr).count();
    let layer = kinds.iter().filter(|k| **k == Kind::ScanLayer).count();
    ocr > 0 || layer * 5 > kinds.len()
}

/// `tlo...`: one letter per page, for meta.json.
pub fn codes(kinds: &[Kind]) -> String {
    kinds.iter().map(|k| k.code()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_prose_is_good() {
        let (q, n) = quality("TextTiling is a technique for subdividing texts into multi-paragraph units, e.g. passages.", false);
        assert!(n >= 10 && q > 0.95, "{q} {n}");
        let (q, _) = quality("Книга имеет страницы с текстом и сканы, а также оглавление в конце.", false);
        assert!(q > 0.95, "{q}");
    }

    #[test]
    fn broken_encoding_is_bad() {
        let (q, _) = quality("Ýòî òåêñò â íåïðàâèëüíîé êîäèðîâêå ¸ëêà ïàëêà ðûáà êîøêà", false);
        assert!(q < SCAN_LAYER_MIN, "{q}");
        let (q, _) = quality("\u{FFFD}\u{FFFD} th•s w,rd zxcvbnm qwrtpsdfg Г­Г Г° #### � t t• \\ l", false);
        assert!(q < TEXT_MIN, "{q}");
    }

    #[test]
    fn numbers_and_code_are_not_judged() {
        let (_, n) = quality("1997 3.14 x86 a/b foo_bar e.g. 12:30", false);
        assert_eq!(n, 0);
    }

    #[test]
    fn code_is_text_broken_encoding_is_not() {
        let code = "_Decimal32 acosd32(_Decimal32 x); _Decimal64 asind64(_Decimal64 x); FP_FAST_D32DIVD128 \
                    int main(void) { return x + y; } the function returns the value of x ".repeat(4);
        assert_eq!(kind_of(&code, false), Kind::Text);
        let junk = "! :;  ,  w B B = :     Y: . = : !#$K\"*$ : « ? »    =?  ;     Y:    Y: B . K    w , , , B ;  w D :; 7:; ".repeat(4);
        assert_eq!(kind_of(&junk, false), Kind::Ocr);
    }

    #[test]
    fn kinds() {
        assert_eq!(kind_of("", true), Kind::Ocr);
        assert_eq!(kind_of("", false), Kind::Text);
        let good = "This section concentrates on two application areas of the method described here in detail.";
        assert_eq!(kind_of(good, true), Kind::ScanLayer);
        assert_eq!(kind_of("Ýòî òåêñò â íåïðàâèëüíîé êîäèðîâêå ¸ëêà ïàëêà ðûáà êîøêà", true), Kind::Ocr);
        assert!(!needs_scan_route(&[Kind::Text; 10]));
        let mut k = vec![Kind::Text; 10];
        k[3] = Kind::Ocr;
        assert!(needs_scan_route(&k));
        k[3] = Kind::ScanLayer;
        assert!(!needs_scan_route(&k)); // one scanned insert (a cover) stays with the text
    }
}
