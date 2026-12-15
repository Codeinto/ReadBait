//! Tables from the geometry of text lines: rows of several short cells, or rows
//! of numbers, stacked one under another. A table is cut out as a picture (its
//! text would read as a jumble), on scans and on text pages alike.
//!
//! Units do not matter (points or pixels): everything is measured in line heights.

use crate::layout::Line;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Row {
    /// Several cells far apart, mostly short; or a run of numbers.
    Strong { numbers: bool },
    /// Could be a header or a side cell: joins a table only right next to it.
    Weak,
    Prose,
}

/// Code (a declaration, a brace, a comment) is not a table even when aligned.
fn code_like(cells: &[&Line]) -> bool {
    cells.iter().any(|l| {
        let t = l.text.trim();
        t.ends_with(';') || t.ends_with('{') || t.ends_with('}') || t.contains("//") || t.contains("/*") || t.starts_with('#')
    })
}

/// A run of numbers (cells merged into one line by a small gap).
fn numeric_row(cells: &[&Line]) -> bool {
    let toks: Vec<&str> = cells.iter().flat_map(|l| l.text.split_whitespace()).collect();
    // «354, 430, 432»: page lists of an index, not table cells
    if toks.iter().filter(|t| t.ends_with(',')).count() * 3 >= toks.len() {
        return false;
    }
    let num = toks.iter().filter(|t| t.trim_matches(|c: char| !c.is_alphanumeric()).chars().all(|c| c.is_ascii_digit() || c == '.' || c == ',') && t.chars().any(|c| c.is_ascii_digit())).count();
    toks.len() >= 5 && num * 10 >= toks.len() * 7
}

fn classify(cells: &[&Line], h: f32) -> Row {
    if code_like(cells) {
        return Row::Prose;
    }
    let short = |l: &Line| l.text.chars().count() <= 24;
    let gaps_ok = |k: f32| cells.windows(2).all(|p| p[1].x0 - p[0].x1 > h * k);
    if numeric_row(cells) {
        return Row::Strong { numbers: true };
    }
    if cells.len() >= 3 && gaps_ok(0.8) && cells.iter().filter(|l| short(l)).count() * 3 >= cells.len() * 2 {
        return Row::Strong { numbers: false };
    }
    if cells.len() == 2 && gaps_ok(2.0) && cells.iter().all(|l| short(l)) {
        return Row::Weak;
    }
    if cells.len() == 1 {
        // a header line: a few short tokens, no sentence in it
        let t = cells[0].text.trim();
        let toks: Vec<&str> = t.split_whitespace().collect();
        let mean = toks.iter().map(|w| w.chars().count()).sum::<usize>() as f32 / toks.len().max(1) as f32;
        let sentence = t.ends_with(['.', ':', ';', '?', '!']) || t.matches(", ").count() >= 2;
        if !sentence && (toks.len() >= 3 && toks.len() <= 24 && mean <= 4.2 || toks.len() <= 2 && t.chars().count() <= 12) {
            return Row::Weak;
        }
    }
    Row::Prose
}

/// Table boxes (x0, y0, x1, y1) on a page of text lines (image tokens are ignored).
/// A table: rows of the strong kind, a gap of up to 2.5 lines between them; weak
/// rows (headers) join when they touch it and sit under it. Two strong rows make a
/// table, or one run of numbers.
pub fn find(lines: &[Line]) -> Vec<(f32, f32, f32, f32)> {
    let mut items: Vec<&Line> = lines.iter().filter(|l| !l.token && !l.text.trim().is_empty()).collect();
    if items.is_empty() {
        return Vec::new();
    }
    items.sort_by(|a, b| (a.y0 + a.y1).total_cmp(&(b.y0 + b.y1)));
    // rows: lines whose middle falls in the band of the row's first line
    let mut rows: Vec<Vec<&Line>> = Vec::new();
    for l in items {
        let c = (l.y0 + l.y1) / 2.0;
        match rows.last_mut() {
            Some(r) if c >= r[0].y0 && c <= r[0].y1 => r.push(l),
            _ => rows.push(vec![l]),
        }
    }
    struct R {
        b: (f32, f32, f32, f32),
        h: f32,
        kind: Row,
    }
    let rows: Vec<R> = rows
        .into_iter()
        .map(|mut r| {
            r.sort_by(|a, b| a.x0.total_cmp(&b.x0));
            let mut hs: Vec<f32> = r.iter().map(|l| (l.y1 - l.y0).max(1.0)).collect();
            hs.sort_by(f32::total_cmp);
            let h = hs[hs.len() / 2];
            let b = (
                r.iter().map(|l| l.x0).fold(f32::MAX, f32::min),
                r.iter().map(|l| l.y0).fold(f32::MAX, f32::min),
                r.iter().map(|l| l.x1).fold(f32::MIN, f32::max),
                r.iter().map(|l| l.y1).fold(f32::MIN, f32::max),
            );
            R { b, h, kind: classify(&r, h) }
        })
        .collect();
    if std::env::var("RB_DEBUG_TABLES").is_ok() {
        for r in &rows {
            eprintln!("{:?} y={:.0}-{:.0} x={:.0}-{:.0}", r.kind, r.b.1, r.b.3, r.b.0, r.b.2);
        }
    }
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        if !matches!(rows[i].kind, Row::Strong { .. }) {
            i += 1;
            continue;
        }
        // grow down from a strong row
        let (mut a, mut b) = (i, i);
        let mut bx = rows[i].b;
        let mut strong = 1;
        let mut numbers = matches!(rows[i].kind, Row::Strong { numbers: true });
        let under = |r: &R, bx: (f32, f32, f32, f32)| {
            let ov = r.b.2.min(bx.2) - r.b.0.max(bx.0);
            ov > (r.b.2 - r.b.0) * 0.5
        };
        while b + 1 < rows.len() {
            let r = &rows[b + 1];
            let gap = r.b.1 - bx.3;
            let h = r.h.max(rows[b].h);
            let ok = match r.kind {
                Row::Strong { numbers: n } => {
                    numbers |= n;
                    gap <= h * 2.5
                }
                Row::Weak => gap <= h * 1.5 && under(r, bx),
                Row::Prose => false,
            };
            if !ok {
                break;
            }
            if matches!(r.kind, Row::Strong { .. }) {
                strong += 1;
            }
            b += 1;
            bx = (bx.0.min(r.b.0), bx.1, bx.2.max(r.b.2), r.b.3);
        }
        // weak rows right above (a header)
        while a > 0 && rows[a - 1].kind == Row::Weak && bx.1 - rows[a - 1].b.3 <= rows[a - 1].h * 1.5 && under(&rows[a - 1], bx) {
            a -= 1;
            let r = &rows[a];
            bx = (bx.0.min(r.b.0), r.b.1, bx.2.max(r.b.2), bx.3);
        }
        // trailing weak rows only when a strong row follows them: drop the rest
        while b > i && rows[b].kind == Row::Weak {
            b -= 1;
        }
        if strong >= 2 || numbers {
            let y1 = rows[b].b.3;
            let x0 = rows[a..=b].iter().map(|r| r.b.0).fold(f32::MAX, f32::min);
            let x1 = rows[a..=b].iter().map(|r| r.b.2).fold(f32::MIN, f32::max);
            out.push(header_up((x0, bx.1, x1, y1), lines));
        }
        i = b + 1;
    }
    out
}

/// Header lines over a table (stacked column names: «train PPL», «steps (dev)»):
/// lines right above the box, inside its width, that are not a sentence.
fn header_up(mut t: (f32, f32, f32, f32), lines: &[Line]) -> (f32, f32, f32, f32) {
    loop {
        let next = lines.iter().filter(|l| !l.token).find(|l| {
            let h = (l.y1 - l.y0).max(1.0);
            let cx = (l.x0 + l.x1) / 2.0;
            let txt = l.text.trim();
            let sentence = txt.ends_with(['.', ':', ';', '!', '?']) || txt.split_whitespace().count() > 15;
            l.y1 <= t.1 + h * 0.3 && t.1 - l.y1 <= h * 1.2 && l.y0 < t.1 && cx >= t.0 && cx <= t.2 && l.x0 >= t.0 - h && l.x1 <= t.2 + h && !sentence && !txt.is_empty()
        });
        match next {
            Some(l) => t = (t.0.min(l.x0), l.y0, t.2.max(l.x1), t.3),
            None => return t,
        }
    }
}

/// A line belongs to a table box when its middle is inside it.
pub fn inside(l: &Line, t: &(f32, f32, f32, f32)) -> bool {
    let (cx, cy) = ((l.x0 + l.x1) / 2.0, (l.y0 + l.y1) / 2.0);
    cx >= t.0 && cx <= t.2 && cy >= t.1 && cy <= t.3
}

#[cfg(test)]
mod tests {
    use super::*;

    fn l(x0: f32, y0: f32, x1: f32, text: &str) -> Line {
        Line { x0, y0, x1, y1: y0 + 10.0, size: 10.0, text: text.into(), token: false }
    }

    #[test]
    fn grid_is_a_table_prose_is_not() {
        let page = vec![
            l(0.0, 0.0, 400.0, "A paragraph of ordinary prose that runs across the whole line"),
            l(0.0, 12.0, 400.0, "and goes on to the next one without any gaps worth a column."),
            l(0.0, 40.0, 40.0, "Baseline"),
            l(100.0, 40.0, 150.0, "Tiling (V)"),
            l(250.0, 40.0, 300.0, "Judges"),
            l(0.0, 52.0, 30.0, "50 51"),
            l(100.0, 52.0, 150.0, "23 52 78"),
            l(250.0, 52.0, 300.0, "65 83 71"),
            l(0.0, 80.0, 400.0, "Five out of seven readers indicated a break between paragraphs."),
        ];
        let t = find(&page);
        assert_eq!(t.len(), 1, "{t:?}");
        assert!(inside(&page[3], &t[0]) && !inside(&page[0], &t[0]) && !inside(&page[8], &t[0]));
    }

    #[test]
    fn two_columns_of_prose_are_not_a_table() {
        let mut page = Vec::new();
        for i in 0..10 {
            let y = i as f32 * 12.0;
            page.push(l(0.0, y, 190.0, "left column text that is long enough to be prose"));
            page.push(l(210.0, y, 400.0, "right column text that is also long enough here"));
        }
        assert!(find(&page).is_empty());
    }

    #[test]
    fn aligned_code_is_not_a_table() {
        let page = vec![
            l(0.0, 0.0, 30.0, "int"),
            l(60.0, 0.0, 120.0, "type;"),
            l(0.0, 12.0, 30.0, "int"),
            l(60.0, 12.0, 120.0, "intnode;"),
            l(0.0, 24.0, 30.0, "double"),
            l(60.0, 24.0, 120.0, "doublenode;"),
        ];
        assert!(find(&page).is_empty());
    }

    #[test]
    fn header_line_goes_with_the_table() {
        let page = vec![
            l(0.0, 0.0, 400.0, "Table 3: Variations on the Transformer architecture, all metrics on the dev set."),
            l(0.0, 20.0, 400.0, "N dmodel dff h dk dv train PPL BLEU params"),
            l(0.0, 32.0, 40.0, "base"),
            l(100.0, 32.0, 150.0, "6 512 2048"),
            l(250.0, 32.0, 300.0, "4.92 25.8 65"),
            l(0.0, 44.0, 40.0, "(A)"),
            l(100.0, 44.0, 150.0, "1 512"),
            l(250.0, 44.0, 300.0, "5.29 24.9"),
            l(0.0, 70.0, 400.0, "In Table 3 rows (A), we vary the number of attention heads and the attention key."),
        ];
        let t = find(&page);
        assert_eq!(t.len(), 1, "{t:?}");
        assert!(inside(&page[1], &t[0]) && !inside(&page[0], &t[0]) && !inside(&page[8], &t[0]));
    }

    #[test]
    fn index_is_not_a_table() {
        let mut page = Vec::new();
        for i in 0..8 {
            let y = i as f32 * 12.0;
            page.push(l(0.0, y, 190.0, "end-of-file indicator, 321, 328, 348, 353,"));
            page.push(l(210.0, y, 400.0, "354, 430, 432, 512, 513, 514, 515,"));
        }
        assert!(find(&page).is_empty());
    }

    #[test]
    fn one_row_of_numbers() {
        let page = vec![l(0.0, 0.0, 400.0, "50 51 23 52 78 32 58 64 46 66 75 47 71 59 65 83 71")];
        assert_eq!(find(&page).len(), 1);
    }
}
