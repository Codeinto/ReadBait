//! Minimal geometric layout used by the engines that expose positioned text
//! (pdfium objects, mupdf stext): line building, two-column detection,
//! font-size based headings, paragraph gaps, image placement by y.
//! Coordinates: top-left origin, y grows downwards.

#[derive(Clone, Debug)]
pub struct Span {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub size: f32,
    pub text: String,
}

#[derive(Clone, Debug)]
pub struct Line {
    pub x0: f32,
    pub y0: f32,
    pub x1: f32,
    pub y1: f32,
    pub size: f32,
    pub text: String,
    pub token: bool,
}

pub struct Page {
    pub width: f32,
    pub lines: Vec<Line>,
}

/// Group spans into lines (spans sharing a baseline band).
pub fn build_lines(mut spans: Vec<Span>) -> Vec<Line> {
    spans.retain(|s| !s.text.trim().is_empty() || !s.text.is_empty());
    spans.sort_by(|a, b| {
        let ca = (a.y0 + a.y1) / 2.0;
        let cb = (b.y0 + b.y1) / 2.0;
        ca.partial_cmp(&cb).unwrap().then(a.x0.partial_cmp(&b.x0).unwrap())
    });
    let mut lines: Vec<Line> = Vec::new();
    let mut cur: Vec<Span> = Vec::new();
    let flush = |cur: &mut Vec<Span>, lines: &mut Vec<Line>| {
        if cur.is_empty() {
            return;
        }
        cur.sort_by(|a, b| a.x0.partial_cmp(&b.x0).unwrap());
        // split a "line" into separate lines when a big horizontal gap separates columns
        let mut groups: Vec<Vec<&Span>> = vec![vec![]];
        for s in cur.iter() {
            if let Some(prev) = groups.last().unwrap().last() {
                let gap = s.x0 - prev.x1;
                if gap > prev.size.max(s.size) * 1.5 {
                    groups.push(vec![]);
                }
            }
            groups.last_mut().unwrap().push(s);
        }
        for g in groups {
            let mut text = String::new();
            let mut last_x1: Option<f32> = None;
            let mut size_w = 0f32;
            let mut nch = 0f32;
            for s in &g {
                if let Some(px) = last_x1 {
                    let gap = s.x0 - px;
                    if gap > s.size * 0.15 && !text.ends_with(' ') && !s.text.starts_with(' ') {
                        text.push(' ');
                    }
                }
                text.push_str(&s.text);
                last_x1 = Some(s.x1);
                let n = s.text.chars().count() as f32;
                size_w += s.size * n;
                nch += n;
            }
            let t = text.trim().to_string();
            if t.is_empty() {
                continue;
            }
            lines.push(Line {
                x0: g.iter().map(|s| s.x0).fold(f32::MAX, f32::min),
                x1: g.iter().map(|s| s.x1).fold(f32::MIN, f32::max),
                y0: g.iter().map(|s| s.y0).fold(f32::MAX, f32::min),
                y1: g.iter().map(|s| s.y1).fold(f32::MIN, f32::max),
                size: if nch > 0.0 { size_w / nch } else { 0.0 },
                text: t,
                token: false,
            });
        }
        cur.clear();
    };
    // band = vertical extent of the first span of the line (does not grow)
    let mut band = (0f32, 0f32);
    for s in spans {
        let c = (s.y0 + s.y1) / 2.0;
        if !cur.is_empty() && !(c >= band.0 && c <= band.1) {
            flush(&mut cur, &mut lines);
        }
        if cur.is_empty() {
            band = (s.y0, s.y1);
        }
        cur.push(s);
    }
    flush(&mut cur, &mut lines);
    lines
}

/// Order lines in reading order with simple two-column detection.
pub fn order(page: &mut Page) {
    let w = page.width;
    let mid = w / 2.0;
    let is_left = |l: &Line| l.x1 <= mid + w * 0.02;
    let is_right = |l: &Line| l.x0 >= mid - w * 0.02;
    let nl = page.lines.iter().filter(|l| !l.token && is_left(l)).count();
    let nr = page.lines.iter().filter(|l| !l.token && is_right(l) && !is_left(l)).count();
    page.lines.sort_by(|a, b| a.y0.partial_cmp(&b.y0).unwrap().then(a.x0.partial_cmp(&b.x0).unwrap()));
    if nl < 5 || nr < 5 {
        return;
    }
    // walk top-down; full-width lines split the page into bands
    let mut out = Vec::with_capacity(page.lines.len());
    let mut left = vec![];
    let mut right = vec![];
    for l in page.lines.drain(..) {
        let full = !is_left(&l) && !is_right(&l);
        if full {
            out.append(&mut left);
            out.append(&mut right);
            out.push(l);
        } else if is_left(&l) {
            left.push(l);
        } else {
            right.push(l);
        }
    }
    out.append(&mut left);
    out.append(&mut right);
    page.lines = out;
}

/// Body font size = char-weighted mode of rounded sizes over the document.
pub fn body_size(pages: &[Page]) -> f32 {
    let mut hist: std::collections::HashMap<i32, usize> = Default::default();
    for p in pages {
        for l in &p.lines {
            if !l.token {
                *hist.entry((l.size * 2.0).round() as i32).or_default() += l.text.chars().count();
            }
        }
    }
    hist.into_iter().max_by_key(|(_, n)| *n).map(|(s, _)| s as f32 / 2.0).unwrap_or(10.0)
}

/// Render pages to raw markdown: '\x0C' between pages.
pub fn render(pages: &mut [Page], reorder: bool) -> String {
    render_marked(pages, reorder, &[], false)
}

/// `render` with the document's outline (`marks`, pages counted from `pages[0]`):
/// each entry is a heading of its outline level, on the line that reads like its
/// title (on its page, else the next or the one before: outlines are often off by
/// one); font-size headings go under the outline's levels. An entry no line reads
/// like is put at the top of its page only with `insert` (scans, where the title
/// may be misread); in a text PDF it is left out (a wrong outline).
pub fn render_marked(pages: &mut [Page], reorder: bool, marks: &[crate::outline::Mark], insert: bool) -> String {
    for p in pages.iter_mut() {
        if reorder {
            order(p);
        }
    }
    let body = body_size(pages);
    // per page: (line index, lines it spans, level, title) of each outline entry
    let mut found: Vec<Vec<(usize, usize, usize, String)>> = vec![Vec::new(); pages.len()];
    let mut on_top: Vec<Vec<(usize, String)>> = vec![Vec::new(); pages.len()];
    for m in marks.iter().filter(|m| m.page < pages.len()) {
        let near = [Some(m.page), Some(m.page + 1).filter(|&p| p < pages.len()), m.page.checked_sub(1)];
        let hit = near.into_iter().flatten().find_map(|pg| {
            let texts: Vec<&str> = pages[pg].lines.iter().map(|l| if l.token { "" } else { l.text.as_str() }).collect();
            (0..texts.len()).find_map(|i| {
                // not a line taken, nor small print (a running footer «Contents — xi»)
                // (scans: OCR line heights say little, a title may be set small)
                if found[pg].iter().any(|f| i >= f.0 && i < f.0 + f.1) || !insert && pages[pg].lines[i].size < body * 0.95 {
                    return None;
                }
                // a line read with slips gives way to the outline's own spelling
                crate::outline::match_lines(&m.title, &texts[i..]).map(|(n, exact)| (pg, i, n, if exact { texts[i..i + n].join(" ") } else { m.title.clone() }))
            })
        });
        match hit {
            Some((pg, i, n, t)) => found[pg].push((i, n, m.level, t)),
            None if insert => on_top[m.page].push((m.level, m.title.clone())),
            None => {}
        }
    }
    let shift = marks.iter().map(|m| m.level).max().unwrap_or(0);
    // heading sizes: distinct sizes clearly above body, used by short lines
    let mut hs: Vec<i32> = pages
        .iter()
        .flat_map(|p| p.lines.iter())
        .filter(|l| !l.token && l.size >= body * 1.15 && l.text.chars().count() < 150)
        .map(|l| (l.size * 2.0).round() as i32)
        .collect();
    hs.sort_unstable_by(|a, b| b.cmp(a));
    hs.dedup();
    let level = |size: f32| -> Option<usize> {
        let k = (size * 2.0).round() as i32;
        hs.iter().position(|&h| h == k).map(|i| (i + 1 + shift).min(6))
    };
    let mut out = String::new();
    for (pi, p) in pages.iter().enumerate() {
        if pi > 0 {
            out.push('\x0C');
        }
        let mut prev: Option<&Line> = None;
        for (lv, t) in &on_top[pi] {
            out.push_str(&format!("\n{} {t}\n\n", "#".repeat((*lv).min(6))));
        }
        let mut skip = 0;
        for (li, l) in p.lines.iter().enumerate() {
            if skip > 0 {
                skip -= 1;
                continue;
            }
            if let Some((_, n, lv, t)) = found[pi].iter().find(|f| f.0 == li) {
                out.push_str(&format!("\n{} {t}\n\n", "#".repeat((*lv).min(6))));
                skip = n - 1;
                prev = None;
                continue;
            }
            if l.token {
                out.push_str("\n");
                out.push_str(&l.text);
                out.push_str("\n\n");
                prev = None;
                continue;
            }
            let heading = if l.size >= body * 1.15 && l.text.chars().count() < 150 { level(l.size) } else { None };
            if let Some(lv) = heading {
                out.push_str("\n");
                out.push_str(&"#".repeat(lv));
                out.push(' ');
                out.push_str(&l.text);
                out.push_str("\n\n");
                prev = None;
                continue;
            }
            if let Some(pl) = prev {
                let gap = l.y0 - pl.y1;
                let jump_col = l.y0 < pl.y0; // moved to next column
                if gap > l.size.max(1.0) * 0.9 {
                    out.push('\n');
                } else if (l.x0 - pl.x0) > l.size * 0.8 && !jump_col && pl.text.ends_with(['.', ':', '!', '?']) {
                    // indented first line of a new paragraph
                    out.push('\n');
                }
            }
            out.push_str(&l.text);
            out.push('\n');
            prev = Some(l);
        }
    }
    out
}
