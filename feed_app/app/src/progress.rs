//! Top progress bar: progress through the whole source, split into one segment
//! per chapter (Stories-style). Chapters before the current one are full, the
//! current one is filled up to the current card, later ones are dim.
//!
//! Chapters come from feed.json: feed_data finds them from the full heading
//! path of each card (the cards only keep the last two levels). Per source
//! the chapter level is the shallowest heading level that actually splits the
//! source (a book whose every heading starts with its own title goes one level
//! down). A source without headings is one segment. Segment width is
//! proportional to the chapter's share of the source's feed cards.
//!
//! The bar is also a seek bar (like a video player): hovering thickens it and
//! shows the chapter under the cursor, clicking or dragging jumps there.

use crate::data::Library;
use eframe::egui::{Color32, Context, CursorIcon, FontId, Id, Painter, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use std::path::Path;
use std::sync::RwLock;

/// Per source: start position (card `pos`) of each chapter, plus the source's card count.
struct SrcChapters {
    starts: Vec<usize>,
    total: usize,
    names: Vec<String>, // chapter heading (empty: no heading)
    ixs: Vec<usize>,    // feed card index by position in the source
}

/// Public chapter descriptor for the book menu (opened from the top-left cover avatar).
#[derive(Clone, Debug)]
pub struct ChapterInfo {
    pub name: String,
    pub start_pos: usize,
    pub len: usize,
    pub first_card: usize,
}

static CHAPTERS: RwLock<Vec<SrcChapters>> = RwLock::new(Vec::new());

/// Detects website / library boilerplate injected as bogus chapter headings in EPUB/FB2 files.
pub fn is_spam_chapter(name: &str) -> bool {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Overlong paragraphs masquerading as headings
    if trimmed.chars().count() > 140 {
        return true;
    }
    let low = trimmed.to_lowercase();
    if low.contains("http://")
        || low.contains("https://")
        || low.contains("www.")
        || low.contains("t.me/")
        || low.contains("vk.com/")
        || low.contains('@')
    {
        return true;
    }
    // Common piracy / e-library / converter boilerplate phrases
    const PHRASES: &[&str] = &[
        "скачано с",
        "скачать книгу",
        "скачали книгу",
        "книгу можно скачать",
        "бесплатной электронной библиотек",
        "электронная библиотека",
        "электронной библиотеке",
        "все книги автора",
        "эта книга скачана",
        "книга предоставлена",
        "ознакомительный фрагмент",
        "купить полную версию",
        "flibusta",
        "флибуста",
        "royallib",
        "litmir",
        "литмир",
        "loveread",
        "litres",
        "литрес",
        "e-reading",
        "bookscafe",
        "knigogo",
        "coollib",
        "fictionbook",
        "oceanofpdf",
        "z-lib",
        "zlib",
        "anna's archive",
        "project gutenberg",
        "distributed proofreaders",
    ];
    if PHRASES.iter().any(|p| low.contains(p)) {
        return true;
    }
    // Domain name pattern: ascii-word + '.' + TLD not followed by a letter
    const TLDS: &[&str] = &[
        ".ru", ".com", ".net", ".org", ".me", ".su", ".is", ".ec", ".club", ".info", ".io", ".by", ".kz", ".ua", ".pro", ".xyz", ".top", ".cc", ".tv",
    ];
    let bytes = low.as_bytes();
    for tld in TLDS {
        let mut off = 0;
        while let Some(pos) = low[off..].find(tld) {
            let start = off + pos;
            let end = start + tld.len();
            let before_ok = start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'-');
            let after_ok = end == bytes.len() || !low[end..].chars().next().is_some_and(|c| c.is_alphabetic());
            if before_ok && after_ok {
                return true;
            }
            off = end;
        }
    }
    false
}

/// Returns chapters of source `s` in reading order (with website/library spam headings filtered out).
pub fn chapters_of(s: usize) -> Vec<ChapterInfo> {
    let chapters = CHAPTERS.read().unwrap();
    let Some(ch) = chapters.get(s).filter(|c| c.total > 0) else {
        return Vec::new();
    };
    let n = ch.starts.len();
    (0..n)
        .filter_map(|k| {
            let start_pos = ch.starts[k];
            let end_pos = ch.starts.get(k + 1).copied().unwrap_or(ch.total);
            let len = end_pos.saturating_sub(start_pos);
            let first_card = *ch.ixs.get(start_pos)?;
            let raw_name = &ch.names[k];
            if is_spam_chapter(raw_name) {
                return None;
            }
            let name = if raw_name.is_empty() {
                if n == 1 { String::new() } else { trf!("Часть {}", "Part {}", k + 1) }
            } else {
                raw_name.clone()
            };
            Some(ChapterInfo { name, start_pos, len, first_card })
        })
        .collect()
}

const MAX_DEPTH: usize = 3;

/// Computes chapter boundaries (at start-up and after a re-cut). feed_data puts
/// them in feed.json (from the full heading paths); an older feed.json without
/// them falls back to its compact heading paths (the last two levels).
pub fn init(lib: &Library, _feed_json: &Path) {
    let t = std::time::Instant::now();
    let feed = &lib.feed;
    // feed card indexes per source, in text order
    let mut by_src: Vec<Vec<(usize, usize)>> = (0..feed.sources.len()).map(|_| Vec::new()).collect();
    for (ci, c) in feed.cards.iter().enumerate() {
        by_src[c.s].push((c.pos, ci));
    }
    let mut out = Vec::with_capacity(by_src.len());
    let mut max_seg = (0, 0usize);
    for (si, mut cards) in by_src.into_iter().enumerate() {
        cards.sort_by_key(|c| c.0);
        let src = &feed.sources[si];
        let (starts, names): (Vec<usize>, Vec<String>) = match &src.ch {
            Some(ch) if !ch.is_empty() => ch.iter().cloned().unzip(),
            _ => from_paths(feed, &src.title, &cards),
        };
        if starts.len() > max_seg.0 {
            max_seg = (starts.len(), si);
        }
        out.push(SrcChapters { starts, total: cards.len(), names, ixs: cards.iter().map(|c| c.1).collect() });
    }
    if let Some(s) = feed.sources.get(max_seg.1) {
        eprintln!(
            "readbait: chapters for {} sources ({:.2}s), most segments: {} in {}",
            out.len(),
            t.elapsed().as_secs_f32(),
            max_seg.0,
            s.name
        );
    }
    *CHAPTERS.write().unwrap() = out;
}

/// Chapters from the compact heading paths in feed.json (an older feed.json).
fn from_paths(feed: &crate::data::Feed, title: &str, cards: &[(usize, usize)]) -> (Vec<usize>, Vec<String>) {
    let paths: Vec<Vec<&str>> = cards
        .iter()
        .map(|&(_, ci)| {
            let raw = feed.paths.get(feed.cards[ci].p).map_or(Vec::new(), |p| p.split(" › ").filter(|s| !s.is_empty()).collect());
            // same cleanup as feed_data: no repeats, nothing that restates the title
            let mut hp: Vec<&str> = Vec::new();
            for h in raw {
                if hp.last() != Some(&h) && !title.starts_with(h) {
                    hp.push(h);
                }
            }
            hp
        })
        .collect();
    let starts_at = |d: usize| -> (Vec<usize>, Vec<String>) {
        let (mut v, mut names) = (Vec::new(), Vec::new());
        let mut prev: Option<&[&str]> = None;
        for ((pos, _), hp) in cards.iter().zip(&paths) {
            let k = &hp[..hp.len().min(d + 1)];
            if prev != Some(k) {
                v.push(*pos);
                names.push(k.last().map_or(String::new(), |s| s.to_string()));
                prev = Some(k);
            }
        }
        (v, names)
    };
    let (mut starts, mut names) = (vec![0], vec![String::new()]);
    for d in 0..MAX_DEPTH {
        let (s, nm) = starts_at(d);
        if s.len() > 1 {
            (starts, names) = (s, nm);
            break;
        }
    }
    if starts.first() != Some(&0) {
        starts.insert(0, 0);
        names.insert(0, String::new());
    }
    (starts, names)
}


/// Segment geometry: (widths, gap, card count per chapter).
fn layout(ch: &SrcChapters, w: f32) -> (Vec<f32>, f32, Vec<usize>) {
    let n = ch.starts.len();
    // gaps shrink with many chapters and vanish when segments would be too thin
    let mut gap = if n > 60 { 1.0 } else { 2.5 };
    let min_w = 2.0;
    if n as f32 * (min_w + gap) > w {
        gap = 0.0;
    }
    let avail = (w - gap * (n.saturating_sub(1)) as f32).max(1.0);
    let lens: Vec<usize> = (0..n)
        .map(|k| ch.starts.get(k + 1).copied().unwrap_or(ch.total).saturating_sub(ch.starts[k]))
        .collect();
    let mut widths: Vec<f32> = lens.iter().map(|&l| (l as f32 / ch.total as f32 * avail).max(if gap > 0.0 { min_w } else { 0.0 })).collect();
    // take the extra width the minimum added back from the wider segments
    let extra: f32 = widths.iter().sum::<f32>() - avail;
    if extra > 0.0 {
        let big: f32 = widths.iter().filter(|&&x| x > min_w).sum();
        if big > 0.0 {
            for x in widths.iter_mut().filter(|x| **x > min_w) {
                *x -= extra * *x / big;
            }
        }
    }
    (widths, gap, lens)
}

/// x of the reader's place on the bar: the middle of the current card's slot
/// (`done` is the 1-based, eased card position).
fn place_x(ch: &SrcChapters, widths: &[f32], gap: f32, lens: &[usize], done: f32, left: f32) -> f32 {
    let mut x = left;
    let n = widths.len();
    for k in 0..n {
        let a = ch.starts[k] as f32;
        if done - 1.0 < a + lens[k] as f32 || k == n - 1 {
            let f = ((done - 0.5 - a) / lens[k].max(1) as f32).clamp(0.0, 1.0);
            return x + widths[k] * f;
        }
        x += widths[k] + gap;
    }
    left
}

/// Chapter and card position in the source under horizontal offset `dx` from the bar's left edge.
fn at(ch: &SrcChapters, widths: &[f32], gap: f32, lens: &[usize], dx: f32) -> (usize, usize) {
    let mut x = 0.0;
    let last = widths.len() - 1;
    for k in 0..widths.len() {
        let end = x + widths[k];
        if dx < end + gap / 2.0 || k == last {
            let f = ((dx - x) / widths[k].max(0.001)).clamp(0.0, 0.9999);
            let pos = ch.starts[k] + ((f * lens[k] as f32) as usize).min(lens[k].saturating_sub(1));
            return (k, pos.min(ch.total - 1));
        }
        x = end + gap;
    }
    (last, ch.total - 1)
}

/// Temp data: a long press on the bar asked for the reset menu:
/// (first card, last card of the chapter, its name, where).
pub const MENU: &str = "rb_bar_menu";
/// Temp data: the bar's touch area this frame and whether a finger holds it (a drag
/// begun on the bar stays the bar's until the finger lifts, wherever it goes).
pub const HIT: &str = "rb_bar_hit";

/// Draws the segmented bar for card `ix` into `bar` (its height is the resting thickness)
/// and handles seeking. Returns the feed card index to jump to on a click and while
/// dragging, and whether the drag goes on.
#[allow(clippy::too_many_arguments)]
pub fn bar(ui: &Ui, ctx: &Context, bar: Rect, lib: &Library, ix: usize, seen: &[bool], filled: Color32, dim: Color32, fg: Color32, font: FontId) -> Option<(usize, bool)> {
    let p: &Painter = ui.painter();
    let card = &lib.feed.cards[ix];
    let chapters = CHAPTERS.read().unwrap();
    let Some(ch) = chapters.get(card.s).filter(|c| c.total > 0) else {
        p.rect_filled(bar, 2.0, dim);
        return None;
    };
    let n = ch.starts.len();
    let (widths, gap, lens) = layout(ch, bar.width());

    // seek: a taller invisible hit area around the thin bar (the phone: about the
    // 48 dp a finger needs, Material's minimum touch target)
    let hit = bar.expand2(vec2(0.0, if cfg!(target_os = "android") { 20.0 } else { 7.0 }));
    let resp = ui.interact(hit, Id::unique("rb_seek"), Sense::click_and_drag());
    ctx.data_mut(|d| d.insert_temp(Id::unique(HIT), (hit, resp.dragged() || resp.is_pointer_button_down_on())));
    let active = resp.hovered() || resp.dragged();
    let grow = ctx.animate_bool_with_time(Id::unique("rb_seek_grow"), active, 0.12);
    let thick = bar.height() + 3.0 * grow;
    let band = Rect::from_center_size(bar.center(), vec2(bar.width(), thick));
    let pointer = resp.interact_pointer_pos().or(resp.hover_pos()).filter(|_| active);
    let under = pointer.map(|q| at(ch, &widths, gap, &lens, q.x - bar.left()));

    // fill level in cards (1-based position); eases within a source, snaps across sources.
    // While the finger scrubs, the fill ends exactly under it: an eased fill trails the finger.
    let scrub = resp.dragged() || resp.is_pointer_button_down_on();
    let target = (card.pos + 1) as f32;
    let done = ctx.animate_value_with_time(Id::unique(("rb_progress", card.s)), target, if scrub { 0.0 } else { 0.25 });
    let fill_to = pointer.filter(|_| scrub).map(|q| q.x.clamp(band.left(), band.right()));
    // the phone clicks like a revolver cylinder: a tick per card, a firmer one per chapter
    match under.filter(|_| scrub) {
        Some((k, pos)) => crate::haptics::scrub(k, pos),
        None => crate::haptics::scrub_end(),
    }

    let r = (thick * 0.6).min(3.0);
    // one point for "where the reader is": the idle fill ends there and the tick sits
    // on it; while scrubbing it is the finger (the knob)
    let cut = fill_to.unwrap_or_else(|| place_x(ch, &widths, gap, &lens, done, band.left()));
    let mut x = band.left();
    for k in 0..n {
        let seg = Rect::from_min_max(pos2(x, band.top()), pos2(x + widths[k], band.bottom()));
        let hot = under.is_some_and(|u| u.0 == k);
        p.rect_filled(seg, r, if hot { dim.gamma_multiply(1.8) } else { dim });
        let len = lens[k].max(1) as f32;
        // up to where the reader is everything is filled (chapters before it full, the
        // current one up to the card); skipped cards there are only a shade dimmer
        if fill_to.is_none() && cut > seg.left() {
            p.rect_filled(Rect::from_min_max(seg.min, pos2(cut.min(seg.right()), seg.bottom())), r, filled.gamma_multiply(0.8));
        }
        // what was seen, in runs: full accent behind the reader, dim ahead of them
        let mut p0 = None;
        for q in ch.starts[k]..=ch.starts[k] + lens[k] {
            let on = q < ch.starts[k] + lens[k] && seen.get(q).copied().unwrap_or(false);
            match (on, p0) {
                (true, None) => p0 = Some(q),
                (false, Some(a)) => {
                    let x0 = seg.left() + seg.width() * (a - ch.starts[k]) as f32 / len;
                    let x1 = seg.left() + seg.width() * (q - ch.starts[k]) as f32 / len;
                    let x1 = x1.max(x0 + 1.0);
                    // split at the reader's point: full behind it, dim ahead (never past it in full)
                    if x0 < cut {
                        p.rect_filled(Rect::from_min_max(pos2(x0, seg.top()), pos2(x1.min(cut), seg.bottom())), r, filled);
                    }
                    if x1 > cut {
                        p.rect_filled(Rect::from_min_max(pos2(x0.max(cut), seg.top()), pos2(x1, seg.bottom())), r, filled.gamma_multiply(0.45));
                    }
                    p0 = None;
                }
                _ => {}
            }
        }
        // while scrubbing: the bar fills up to the finger
        if let Some(fx) = fill_to {
            let f = ((fx - seg.left()) / widths[k].max(0.001)).clamp(0.0, 1.0);
            if f > 0.0 {
                p.rect_filled(Rect::from_min_max(seg.min, pos2(seg.left() + seg.width() * f, seg.bottom())), r, filled);
            }
        }
        x += widths[k] + gap;
    }
    // where the reader is: a bright tick (eases along within a source)
    if fill_to.is_none() {
        p.rect_filled(Rect::from_center_size(pos2(cut, band.center().y), vec2(3.0, thick + 4.0)), 1.0, fg);
    }

    // a long press (the computer: right click) on the bar: the reset menu for this chapter
    if (resp.long_touched() || resp.secondary_clicked())
        && let Some(q) = resp.interact_pointer_pos().or(resp.hover_pos())
    {
        let (k, _) = at(ch, &widths, gap, &lens, q.x - bar.left());
        let first = ch.ixs[ch.starts[k]];
        let last = ch.ixs[(ch.starts[k] + lens[k]).saturating_sub(1).max(ch.starts[k])];
        let name = if ch.names[k].is_empty() { trf!("Часть {}", "Part {}", k + 1) } else { ch.names[k].clone() };
        ctx.data_mut(|d| d.insert_temp(Id::unique(MENU), (first, last, name, q)));
    }
    let (Some(q), Some((k, pos))) = (pointer, under) else { return None };
    ctx.set_cursor_icon(CursorIcon::PointingHand);
    // cursor marker and a label: chapter name · position
    let mx = q.x.clamp(band.left(), band.right());
    let knob = if cfg!(target_os = "android") { 8.0 } else { 5.0 };
    p.circle_filled(pos2(mx, band.center().y), knob * grow.max(0.3), fg);
    let name = if ch.names[k].is_empty() { trf!("Часть {}", "Part {}", k + 1) } else { ch.names[k].clone() };
    let label = format!("{name} · {}%", (100 * (pos + 1) + ch.total / 2) / ch.total);
    let g = p.layout(label, font, fg, 420.0);
    let size = g.size() + vec2(20.0, 10.0);
    let lx = (mx - size.x / 2.0).clamp(bar.left(), (bar.right() - size.x).max(bar.left()));
    let lr = Rect::from_min_size(pos2(lx, band.bottom() + 8.0), size);
    p.rect(lr, 8.0, Color32::from_rgba_unmultiplied(0x18, 0x1f, 0x1c, 245), Stroke::new(1.0, dim.gamma_multiply(1.6)), StrokeKind::Inside);
    p.galley(lr.min + vec2(10.0, 5.0), g, fg);

    (resp.clicked() || resp.dragged() || resp.drag_stopped()).then(|| (ch.ixs[pos], resp.dragged() && !resp.drag_stopped()))
}

#[cfg(test)]
mod tests {
    use super::is_spam_chapter;

    #[test]
    fn filters_website_and_library_spam_chapters() {
        assert!(is_spam_chapter("Спасибо, что скачали книгу в бесплатной электронной библиотеке royallib.ru"));
        assert!(is_spam_chapter("http://flibusta.is/b/12345"));
        assert!(is_spam_chapter("www.litmir.me"));
        assert!(is_spam_chapter("Скачано с сайта lib.ru"));
        assert!(is_spam_chapter("Электронная библиотека LoveRead.ec"));
        assert!(is_spam_chapter("OceanofPDF.com"));
        assert!(!is_spam_chapter("Глава 1. Абсурдные стены"));
        assert!(!is_spam_chapter("Часть II. О природе вещей и т. д."));
        assert!(!is_spam_chapter("Chapter 4: The Meaning of Freedom"));
    }
}
