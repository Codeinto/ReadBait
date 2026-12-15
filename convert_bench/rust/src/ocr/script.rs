//! Super- and subscripts in lines read by OCR. The model reads a line as flat
//! text («10–9» for 10⁻⁹, «β1» for β₁); where each char was read is known (its
//! CTC time step), so the ink under it shows whether it sits raised or sunk
//! against the line's lowercase letters. Such chars go out as in text PDFs:
//! Unicode forms («10⁻⁹», «β₁»), «^(…)» for a raised run with letters.

use image::RgbImage;

use super::engine::TextLine;
use crate::pdf::{Script, end_script, push_script};

/// `l.text` with its raised and sunk chars marked.
pub fn mark(rgb: &RgbImage, l: &TextLine) -> String {
    let chars: Vec<char> = l.text.chars().collect();
    let n = chars.len();
    if n != l.xs.len() || n < 3 || !chars.iter().any(|c| c.is_ascii_digit()) {
        return l.text.clone();
    }
    let (pw, ph) = rgb.dimensions();
    let h = l.y1 - l.y0;
    // a little over the box: a raised char may stick out of it
    let y0 = (l.y0 - h * 0.2).max(0.0) as u32;
    let y1 = ((l.y1 + h * 0.2).min(ph as f32) as u32).max(y0 + 1);
    // the glyphs: connected blobs of ink (x0, x1, top, bottom)
    let mut blobs = blobs(rgb, (l.x0 - h * 0.3).max(0.0) as u32, y0, ((l.x1 + h * 0.3).min(pw as f32) as u32).max(1), y1);
    // pieces of one glyph (a «9» whose thin stroke broke in the scan, the dot of
    // an «i»): one over the other, close, sharing most of their width
    loop {
        let mut merged = false;
        'outer: for a in 0..blobs.len() {
            for b in a + 1..blobs.len() {
                let (p, q) = (blobs[a], blobs[b]);
                let ov = p.1.min(q.1) - p.0.max(q.0);
                let gap = p.2.max(q.2) - p.3.min(q.3);
                if ov >= (p.1 - p.0).min(q.1 - q.0) * 0.6 && gap <= h * 0.15 {
                    blobs[a] = (p.0.min(q.0), p.1.max(q.1), p.2.min(q.2), p.3.max(q.3));
                    blobs.swap_remove(b);
                    merged = true;
                    break 'outer;
                }
            }
        }
        if !merged {
            break;
        }
    }
    // the ink of each char: the glyphs of the line (through its middle, not a
    // descender of the line above) matched to the chars in order, each char to
    // a glyph near where it was read (the read positions drift by a glyph or so)
    blobs.retain(|b| b.2 < l.y1 - h * 0.3 && b.3 > l.y0 + h * 0.3);
    blobs.sort_by(|a, b| (a.0 + a.1).total_cmp(&(b.0 + b.1)));
    let idx: Vec<usize> = (0..n).filter(|&i| !chars[i].is_whitespace()).collect();
    let mut ink: Vec<Option<(f32, f32)>> = vec![None; n];
    let (m, k) = (idx.len(), blobs.len());
    if m > 0 && k > 0 {
        // cost[i][j]: chars ..=i, char i on glyph j; a glyph shared by two chars
        // (touching letters) costs extra
        let far = h * 0.6;
        let d = |i: usize, j: usize| ((blobs[j].0 + blobs[j].1) / 2.0 - l.xs[idx[i]]).abs().min(far);
        let share = h * 0.3;
        let mut cost = vec![vec![f32::INFINITY; k]; m];
        let mut from = vec![vec![usize::MAX; k]; m];
        for j in 0..k {
            cost[0][j] = d(0, j);
        }
        for i in 1..m {
            let (mut best, mut arg) = (f32::INFINITY, usize::MAX);
            for j in 0..k {
                // best over glyphs left of j, kept as j moves right
                if j > 0 && cost[i - 1][j - 1] < best {
                    best = cost[i - 1][j - 1];
                    arg = j - 1;
                }
                let (c, f) = if cost[i - 1][j] + share < best { (cost[i - 1][j] + share, j) } else { (best, arg) };
                cost[i][j] = c + d(i, j);
                from[i][j] = f;
            }
        }
        let mut j = (0..k).min_by(|&a, &b| cost[m - 1][a].total_cmp(&cost[m - 1][b])).unwrap();
        for i in (0..m).rev() {
            if d(i, j) < far {
                ink[idx[i]] = Some((blobs[j].2, blobs[j].3));
            }
            if i > 0 {
                j = from[i][j];
                if j == usize::MAX {
                    break;
                }
            }
        }
    }
    if std::env::var("RB_DEBUG_SCRIPTS").is_ok_and(|v| v == "2") {
        for i in 0..n {
            eprintln!("  {:?} x={:.0} ink={:?}", chars[i], l.xs[i], ink[i]);
        }
        eprintln!("  blobs {:?}", blobs.iter().map(|b| (b.0 as i32, b.1 as i32, b.2 as i32, b.3 as i32)).collect::<Vec<_>>());
    }
    // the line's lowercase letters: its baseline and x-height
    let mut tops = Vec::new();
    let mut bots = Vec::new();
    for i in 0..n {
        if let (true, Some((t, b))) = ("acemnorsuvwxzавгеёжзиклмнопстхчшыьъэюя".contains(chars[i]), ink[i]) {
            tops.push(t);
            bots.push(b);
        }
    }
    if tops.len() < 3 {
        return l.text.clone();
    }
    let median = |v: &mut Vec<f32>| {
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    };
    let (xtop, base) = (median(&mut tops), median(&mut bots));
    let hx = base - xtop;
    if hx < 4.0 {
        return l.text.clone();
    }
    // raised: its foot well above the baseline; sunk: foot below it, top under
    // the x-height; either way no taller than an x-height and a bit
    let kind: Vec<Script> = (0..n)
        .map(|i| match ink[i] {
            Some((t, b)) if chars[i].is_alphanumeric() => {
                // (a raised «l» or «d» is taller than an x-height: its foot tells)
                if b < base - hx * 0.4 && b - t < hx * 1.6 {
                    Script::Sup
                } else if b - t < hx * 1.15 && b > base + hx * 0.15 && b < base + hx * 0.8 && t > xtop + hx * 0.1 {
                    Script::Sub
                } else {
                    Script::None
                }
            }
            _ => Script::None,
        })
        .collect();
    // runs: a sign or a dot between, or in front of, raised digits goes with
    // them («10⁻⁹», «^(−0.5)»); a run needs a digit, and a char it is attached to
    let mut kind = kind;
    for i in 0..n {
        // (a dot or comma only inside a run: «query.²» is a footnote after the full stop)
        let inside = i > 0 && kind[i - 1] != Script::None;
        if kind[i] == Script::None && ("+-−–=/(".contains(chars[i]) || ".,)".contains(chars[i]) && inside) && i + 1 < n && kind[i + 1] != Script::None {
            kind[i] = kind[i + 1];
        }
    }
    let mut i = 0;
    while i < n {
        if kind[i] == Script::None {
            i += 1;
            continue;
        }
        let k = kind[i];
        let mut j = i;
        while j < n && kind[j] == k {
            j += 1;
        }
        // on a letter, digit or bracket (not «[²5]»), not inside a number («20¹4»)
        let attached = i > 0 && (chars[i - 1].is_alphanumeric() || matches!(chars[i - 1], ')' | ']'));
        let in_number = chars[i - 1.min(i)].is_ascii_digit() && chars.get(j).is_some_and(|c| c.is_ascii_digit());
        if !attached || in_number || !chars[i..j].iter().any(|c| c.is_ascii_digit()) || j - i > 12 {
            kind[i..j].iter_mut().for_each(|x| *x = Script::None);
        }
        i = j;
    }
    if kind.iter().all(|k| *k == Script::None) {
        return l.text.clone();
    }
    if std::env::var("RB_DEBUG_SCRIPTS").is_ok_and(|v| v == "3") {
        eprintln!("KINDS {:?}", chars.iter().zip(&kind).map(|(c, k)| format!("{c}{}", match k { Script::Sup => "^", Script::Sub => "_", _ => "" })).collect::<String>());
    }
    let mut out = String::with_capacity(l.text.len() + 8);
    let mut state = Script::None;
    for i in 0..n {
        if kind[i] == Script::None {
            end_script(&mut out, &mut state);
            out.push(chars[i]);
        } else {
            push_script(&mut out, &mut state, kind[i], chars[i]);
        }
    }
    end_script(&mut out, &mut state);
    out
}

/// Blobs of ink (8-connected) in the box: (x0, x1, top, bottom), page coordinates;
/// specks of a few pixels left out.
fn blobs(rgb: &RgbImage, x0: u32, y0: u32, x1: u32, y1: u32) -> Vec<(f32, f32, f32, f32)> {
    let (w, h) = ((x1.saturating_sub(x0)) as usize, (y1.saturating_sub(y0)) as usize);
    if w == 0 || h == 0 {
        return Vec::new();
    }
    let dark: Vec<bool> = (0..w * h)
        .map(|k| {
            let p = rgb.get_pixel(x0 + (k % w) as u32, y0 + (k / w) as u32).0;
            (p[0] as u32 * 299 + p[1] as u32 * 587 + p[2] as u32 * 114) / 1000 < 140
        })
        .collect();
    let mut seen = vec![false; w * h];
    let mut out = Vec::new();
    let mut stack = Vec::new();
    for start in 0..w * h {
        if !dark[start] || seen[start] {
            continue;
        }
        seen[start] = true;
        stack.push(start);
        let (mut bx0, mut bx1, mut by0, mut by1, mut count) = (w, 0, h, 0, 0usize);
        while let Some(k) = stack.pop() {
            let (x, y) = (k % w, k / w);
            count += 1;
            bx0 = bx0.min(x);
            bx1 = bx1.max(x);
            by0 = by0.min(y);
            by1 = by1.max(y);
            for dy in -1i32..=1 {
                for dx in -1i32..=1 {
                    let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                        continue;
                    }
                    let nk = ny as usize * w + nx as usize;
                    if dark[nk] && !seen[nk] {
                        seen[nk] = true;
                        stack.push(nk);
                    }
                }
            }
        }
        if count >= 4 {
            out.push(((x0 as usize + bx0) as f32, (x0 as usize + bx1 + 1) as f32, (y0 as usize + by0) as f32, (y0 as usize + by1 + 1) as f32));
        }
    }
    out
}
