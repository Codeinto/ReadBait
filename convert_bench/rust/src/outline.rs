//! Chapters from the document's own table of contents: PDF bookmarks, DjVu
//! NAVM outline. Each entry (title, page, depth) marks a heading of that level on
//! its page: the line that reads like the title, or, when no line does (a scan
//! read badly, a title only in the outline), a heading put at the top of the
//! page. Headings found by font size go one level under the outline's deepest.
//! An outline is used only when it looks like one: 3+ entries on 2+ pages,
//! titles not mere page numbers.

use std::path::Path;

#[derive(Clone, Debug, PartialEq)]
pub struct Mark {
    /// 0-based page.
    pub page: usize,
    /// 1-based depth in the outline.
    pub level: usize,
    pub title: String,
}

/// The PDF's bookmarks, in order.
pub fn pdf(path: &Path) -> Vec<Mark> {
    use pdfium_render::prelude::*;
    let Ok(pdfium) = crate::pdf::pdfium_lib() else { return Vec::new() };
    let Ok(doc) = pdfium.load_pdf_from_file(path, None) else { return Vec::new() };
    let mut out = Vec::new();
    fn walk(b: Option<PdfBookmark<'_>>, level: usize, out: &mut Vec<Mark>) {
        let mut cur = b;
        let mut guard = 0;
        while let Some(bm) = cur {
            guard += 1;
            if guard > 20_000 || out.len() > 20_000 || level > 8 {
                return;
            }
            let page = bm.destination().and_then(|d| d.page_index().ok()).or_else(|| {
                bm.action().and_then(|a| a.as_local_destination_action().and_then(|l| l.destination().ok()).and_then(|d| d.page_index().ok()))
            });
            if let (Some(t), Some(p)) = (bm.title(), page) {
                out.push(Mark { page: p as usize, level, title: t.split_whitespace().collect::<Vec<_>>().join(" ") });
            }
            walk(bm.first_child(), level + 1, out);
            cur = bm.next_sibling();
        }
    }
    walk(doc.bookmarks().root(), 1, &mut out);
    out
}

/// The DjVu outline: entries pointing at «#N» (1-based page; page ids are not resolved).
pub fn djvu(doc: &djvu_rs::DjVuDocument) -> Vec<Mark> {
    fn walk(bs: &[djvu_rs::djvu_document::DjVuBookmark], level: usize, doc: &djvu_rs::DjVuDocument, out: &mut Vec<Mark>) {
        for b in bs {
            let target = b.url.trim_start_matches('#');
            let page = target.parse::<usize>().ok().and_then(|n| n.checked_sub(1)).filter(|&p| p < doc.page_count());
            if let Some(p) = page {
                out.push(Mark { page: p, level, title: b.title.split_whitespace().collect::<Vec<_>>().join(" ") });
            }
            if level < 8 {
                walk(&b.children, level + 1, doc, out);
            }
        }
    }
    let mut out = Vec::new();
    walk(doc.bookmarks(), 1, doc, &mut out);
    out
}

/// The outline of a PDF or DjVu with `pages` pages, when it is worth using
/// (`RB_OUTLINE=0`: never).
pub fn for_file(path: &Path, pages: usize) -> Vec<Mark> {
    if std::env::var("RB_OUTLINE").is_ok_and(|v| v == "0") {
        return Vec::new();
    }
    let ext = path.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default();
    let marks = match ext.as_str() {
        "pdf" => pdf(path),
        "djvu" | "djv" => crate::djvu::open(path).map(|d| djvu(&d)).unwrap_or_default(),
        _ => Vec::new(),
    };
    if usable(&marks, pages) { marks } else { Vec::new() }
}

/// The outline is worth using: entries with real titles over several pages.
pub fn usable(marks: &[Mark], pages: usize) -> bool {
    let titled = marks.iter().filter(|m| m.page < pages && m.title.chars().any(char::is_alphabetic) && !is_page_label(&m.title)).count();
    let mut ps: Vec<usize> = marks.iter().map(|m| m.page).collect();
    ps.sort_unstable();
    ps.dedup();
    titled >= 3 && titled * 2 >= marks.len() && ps.len() >= 2
}

/// «Page 12», «Стр. 3», «12»: a bookmark per page, not a table of contents.
fn is_page_label(t: &str) -> bool {
    let l = t.to_lowercase();
    let rest = l.trim_start_matches(|c: char| c.is_alphabetic() || c == '.' || c == ' ');
    !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()) && l.len() - rest.len() <= 6
}

/// Letters and digits only, lowercase: titles and lines compared without
/// punctuation, spacing or case.
pub fn key(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).map(|c| if c == 'ё' { 'е' } else { c }).collect()
}

/// How much of `title` line `i` and the next ones (a title over two or three
/// lines) cover: the lines read the title from its start. Returns the number of
/// lines when they do, and whether they read it exactly.
pub fn match_lines(title: &str, lines: &[&str]) -> Option<(usize, bool)> {
    // section numbers in front are left out on both sides («1. Introduction» / «Introduction»)
    let strip = |k: String| -> Vec<char> { k.trim_start_matches(|c: char| c.is_ascii_digit()).chars().collect() };
    let t = strip(key(title));
    if t.len() < 2 {
        return None;
    }
    // a scan's title line is read with a slip or two («2 I GOODNESS O F FIT»)
    let tol = t.len() / 6;
    let mut acc = String::new();
    for (n, l) in lines.iter().take(3).enumerate() {
        acc.push_str(&key(l));
        let a = strip(acc.clone());
        if a.is_empty() {
            // a section number on a line of its own («3.1» over «access (verb)»)
            if n == 0 && !acc.is_empty() {
                continue;
            }
            return None;
        }
        // the line(s) are the title, read right or with a slip or two
        // (numbers exactly: «Chapter 1» is not «Chapter 12»)
        let digits = |v: &[char]| v.iter().filter(|c| c.is_ascii_digit()).collect::<String>();
        if a == t {
            return Some((n + 1, true));
        }
        if a.len() + 3 >= t.len() && a.len() <= t.len() + 3 && lev(&a, &t) <= tol && digits(&a) == digits(&t) {
            return Some((n + 1, false));
        }
        // the title goes on in the next line
        if a.len() >= t.len() || lev(&a, &t[..a.len()]) > tol {
            return None;
        }
    }
    None
}

fn lev(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_read_like_titles() {
        assert_eq!(match_lines("1. Introduction", &["1 Introduction", "Text"]).map(|m| m.0), Some(1));
        assert_eq!(match_lines("Introduction", &["1. Introduction"]).map(|m| m.0), Some(1));
        assert_eq!(match_lines("Why Multi-paragraph Units?", &["2. Why Multi-paragraph", "Units?"]).map(|m| m.0), Some(2));
        assert_eq!(match_lines("2. Why Multi-paragraph Units?", &["2. Why Multi-paragraph", "Units?"]).map(|m| m.0), Some(2));
        assert_eq!(match_lines("Introduction", &["In this article we"]), None);
        assert_eq!(match_lines("3.1 access (verb)", &["3.1", "access (verb)"]).map(|m| m.0), Some(2));
        assert_eq!(match_lines("2. Goodness of Fit", &["2 I GOODNESS O F FIT"]).map(|m| m.0), Some(1));
        assert_eq!(match_lines("3. The Source of Good Fit", &["3 THE SOURCE C OF GOOD FIT"]).map(|m| m.0), Some(1));
        assert_eq!(match_lines("1. Introduction: The Need for Rationality", &["I I INTRODUCTION:", "THE NEED FOR RATIONALITY"]).map(|m| m.0), Some(2));
        assert_eq!(match_lines("Index", &["Indexes"]), None);
        assert_eq!(match_lines("Contents", &["Context"]), None);
        assert_eq!(match_lines("Chapter 1", &["Chapter 12"]), None);
        assert!(is_page_label("Page 12") && is_page_label("12") && !is_page_label("Chapter 12: Results"));
    }
}
