//! Card text renderer: markdown → egui labels with book-like line height.
//! Raw HTML is shown as text; tables as rows of cells.
//! `render_anim` draws a compression step: removed text fades out, then the
//! remaining glyphs slide to their places in the shorter text.

use eframe::egui::{
    self, Color32, FontFamily, FontId, Label, Pos2, Rect, Sense, Stroke, Ui, Vec2,
    pos2,
    text::{LayoutJob, TextFormat},
    vec2,
};
use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::ops::Range;
use std::sync::Arc;

/// Compression animation: removed text fades (0..FADE s), the rest slides
/// (SLIDE0..SLIDE0+SLIDE s). ANIM is the whole length.
const FADE: f32 = 0.26;
const SLIDE0: f32 = 0.16;
const SLIDE: f32 = 0.5;
pub const ANIM: f32 = SLIDE0 + SLIDE;

pub struct Style {
    pub fs: f32, // body font size
    pub fg: Color32,
    pub mute: Color32,
    pub acc: Color32,
    pub head: Color32,
    pub code_bg: Color32,
    pub line: Color32,
    pub serif: FontFamily,
    pub bold: FontFamily,
    pub mono: FontFamily,
    pub sans: FontFamily, // labels (dialogue speakers)
}

const LH: f32 = 1.6; // line height, × font size

struct R<'a> {
    st: &'a Style,
    job: LayoutJob,
    bold: u32,
    ital: u32,
    link: u32,
    quote: u32,
    heading: bool,
    table: bool,
    cell: usize,
    lists: Vec<Option<u64>>,
    code: Option<String>,
    code_info: String,
    image: Option<String>,
    speakers: std::collections::HashSet<String>, // dialogue speaker names (blocks.rs)
    rows: Vec<Vec<LayoutJob>>,                    // table being collected
    head_rows: usize,
    anim: Option<(&'a [Range<usize>], f32)>, // removed markdown ranges, seconds since start
    src: (Range<usize>, bool),               // markdown range of the current event, text equals it
    marks: Vec<(usize, usize, Range<usize>, bool)>, // job byte start, length, markdown range, exact
    block: usize,                                   // text blocks so far (phone selection)
}

impl R<'_> {
    fn fmt(&self, inline_code: bool) -> TextFormat {
        let st = self.st;
        let mut size = if self.heading { st.fs * 1.05 } else if self.table { st.fs * 0.82 } else { st.fs };
        let family = if inline_code {
            size *= 0.86;
            st.mono.clone()
        } else if self.bold > 0 || self.heading {
            st.bold.clone()
        } else {
            st.serif.clone()
        };
        let color = if self.heading {
            st.head
        } else if self.link > 0 {
            st.acc
        } else if self.quote > 0 {
            st.fg.gamma_multiply(0.78)
        } else {
            st.fg
        };
        TextFormat {
            font_id: FontId::new(size, family),
            line_height: Some(if self.heading { st.fs * 1.05 * 1.3 } else { st.fs * LH }),
            color,
            italics: self.ital > 0,
            background: if inline_code { st.code_bg } else { Color32::TRANSPARENT },
            ..Default::default()
        }
    }

    fn push(&mut self, t: &str, inline_code: bool) {
        let f = self.fmt(inline_code);
        if self.anim.is_some() {
            let (r, exact) = self.src.clone();
            self.marks.push((self.job.text.len(), t.len(), r, exact));
        }
        self.job.append(t, 0.0, f);
    }

    /// Bytes of the current job that the compression removes.
    fn gone(&self) -> Option<Vec<bool>> {
        let (drops, _) = self.anim?;
        let mut g = vec![false; self.job.text.len()];
        let inside = |x: usize| drops.iter().any(|d| d.start <= x && x < d.end);
        let mut any = false;
        for (a, n, r, exact) in &self.marks {
            for k in 0..*n {
                let on = if *exact { inside(r.start + k) } else { drops.iter().any(|d| d.start <= r.start && r.end <= d.end) };
                g[a + k] = on;
                any |= on;
            }
        }
        any.then_some(g)
    }

    /// Ends the current text block and leaves `gap` below it.
    fn flush(&mut self, ui: &mut Ui, gap: f32) {
        let gone = self.gone();
        self.marks.clear();
        let job = std::mem::take(&mut self.job);
        if job.text.trim().is_empty() {
            return;
        }
        // footnote references as small numbers (not mid-animation: the marks index the raw text)
        let job = if gone.is_none() { refs_as_numbers(job, self.st.acc) } else { job };
        let t = self.anim.map_or(0.0, |a| a.1);
        let block = self.block;
        self.block += 1;
        let acc = self.st.acc;
        let show = |ui: &mut Ui, job: LayoutJob| match &gone {
            Some(g) => anim_block(ui, job, g, t),
            None => {
                // a tap waiting to be resolved to a word (define.rs): lay the same job out again and hit-test it
                let tap = ui.ctx().data(|d| d.get_temp::<Pos2>(egui::Id::unique(TAP_AT)));
                let w = ui.available_width();
                let (press, sel) = ui.ctx().data(|d| (d.get_temp::<Pos2>(egui::Id::unique(PRESS_AT)), d.get_temp::<Sel>(egui::Id::unique(SEL))));
                let sel = sel.filter(|s| s.block == block);
                let sel_job = (press.is_some() || sel.is_some()).then(|| job.clone());
                let copy = tap.map(|_| job.clone());
                // a press asking whether it is on a word (gesture.rs: a tap on a word goes at once)
                let probe = ui.ctx().data(|d| d.get_temp::<Pos2>(egui::Id::unique(PROBE_AT)));
                let probe_job = probe.map(|_| job.clone());
                let hl = ui.ctx().data(|d| d.get_temp::<std::sync::Arc<Vec<(u64, String)>>>(egui::Id::unique(HL))).filter(|h| !h.is_empty());
                let hl_job = hl.as_ref().map(|_| job.clone());
                let slot = ui.painter().add(egui::Shape::Noop); // highlights go under the text
                let resp = ui.add(Label::new(job).wrap());
                if let (Some(hl), Some(mut j)) = (&hl, hl_job) {
                    j.wrap.max_width = w;
                    let g = ui.painter().layout_job(j);
                    paint_highlights(ui, &g, resp.rect.min, slot, hl);
                }
                if let Some(mut j) = sel_job {
                    j.wrap.max_width = w;
                    let g = ui.painter().layout_job(j);
                    select(ui, &g, resp.rect.min, block, press.filter(|q| resp.rect.expand(2.0).contains(*q)), sel, acc);
                }
                if let (Some(q), Some(mut j)) = (probe, probe_job)
                    && resp.rect.expand(2.0).contains(q)
                {
                    j.wrap.max_width = w;
                    let g = ui.painter().layout_job(j);
                    if word_at(&g, q - resp.rect.min.to_vec2()).is_some() {
                        ui.ctx().data_mut(|d| d.insert_temp(egui::Id::unique(PROBE_HIT), true));
                    }
                }
                if let (Some(q), Some(mut j)) = (tap, copy)
                    && resp.rect.expand(2.0).contains(q)
                {
                    j.wrap.max_width = w;
                    let g = ui.painter().layout_job(j);
                    if let Some((word, r)) = word_at(&g, q - resp.rect.min.to_vec2()) {
                        let r = r.translate(resp.rect.min.to_vec2());
                        ui.ctx().data_mut(|d| {
                            d.remove::<Pos2>(egui::Id::unique(TAP_AT));
                            d.insert_temp(egui::Id::unique(TAP_WORD), (word, r));
                        });
                    }
                }
                resp
            }
        };
        let indent = self.quote as f32 * 15.0 + self.lists.len().saturating_sub(1) as f32 * 26.0;
        let resp = if indent > 0.0 {
            ui.horizontal_top(|ui| {
                ui.add_space(indent);
                show(ui, job)
            })
            .inner
        } else {
            show(ui, job)
        };
        if self.quote > 0 {
            let r = resp.rect;
            let x = r.left() - 12.0;
            ui.painter().line_segment([egui::pos2(x, r.top() + 4.0), egui::pos2(x, r.bottom() - 4.0)], Stroke::new(3.0, self.st.acc.gamma_multiply(0.7)));
        }
        ui.add_space(gap);
    }
}

/// Text selection on the phone (the desktop uses egui's own): `block` counts the
/// text blocks of the card from 0, `a..b` are characters in it.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Sel {
    pub block: usize,
    pub a: usize,
    pub b: usize,
}

/// What a drawn selection shows the app: its text, where it is, its two handles.
#[derive(Clone, Debug)]
pub struct SelOut {
    pub text: String,
    pub rect: Rect,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub handles: [Pos2; 2],
}

/// Temp data keys for the selection: a press to test for a word (set by the app),
/// the word found there, the selection, a handle being dragged (end handle?, finger)
/// and what was drawn.
pub const PRESS_AT: &str = "rb_press_at";
pub const PRESS_HIT: &str = "rb_press_hit";
pub const SEL: &str = "rb_sel";
pub const SEL_DRAG: &str = "rb_sel_drag";
pub const SEL_OUT: &str = "rb_sel_out";
/// Highlights of the card being drawn: (id, text as shown, normalised: annotations::norm),
/// set by the app; and where they were drawn: (id, rect).
pub const HL: &str = "rb_hl";
pub const HL_OUT: &str = "rb_hl_out";
/// Marker colour: a warm yellow-green, see-through, readable on black.
pub const HL_FILL: Color32 = Color32::from_rgba_premultiplied(0x5a, 0x5c, 0x10, 0x70);

/// Paints the highlights found in block `g` (laid out at `min`) into `slot`, under the text.
fn paint_highlights(ui: &Ui, g: &egui::Galley, min: Pos2, slot: egui::layers::ShapeIdx, hl: &[(u64, String)]) {
    let text = g.text();
    // the block as shown, normalised, with the char index in `text` of each kept char
    let mut flat: Vec<char> = Vec::new();
    let mut at: Vec<usize> = Vec::new();
    let mut space = true;
    for (k, c) in text.chars().enumerate() {
        if c.is_whitespace() {
            if !space {
                flat.push(' ');
                at.push(k);
            }
            space = true;
        } else {
            space = false;
            flat.push(c);
            at.push(k);
        }
    }
    let mut shapes = Vec::new();
    let mut out: Vec<(u64, Rect)> = Vec::new();
    for (id, h) in hl {
        let h: Vec<char> = h.chars().collect();
        if h.is_empty() || flat.is_empty() {
            continue;
        }
        // the whole highlight in this block; or, for one that spans blocks, the part that
        // starts or ends here (an overlap of 12+ characters)
        let span = if h.len() <= flat.len() && let Some(p) = (0..=flat.len() - h.len()).find(|&p| flat[p..p + h.len()] == h[..]) {
            Some((p, p + h.len()))
        } else if h.len() > flat.len() && h.windows(flat.len()).any(|w| w == &flat[..]) {
            Some((0, flat.len()))
        } else {
            let n = flat.len().min(h.len());
            let tail = (12..n).rev().find(|&m| flat[flat.len() - m..] == h[..m]).map(|m| (flat.len() - m, flat.len()));
            tail.or_else(|| (12..n).rev().find(|&m| flat[..m] == h[h.len() - m..]).map(|m| (0, m)))
        };
        let Some((p0, p1)) = span else { continue };
        let (a, b) = (at[p0], at[p1 - 1] + 1);
        let mut start = 0;
        for row in &g.rows {
            let n = row.row.char_count_excluding_newline().0;
            let (x0, x1) = (a.max(start), b.min(start + n));
            if x0 < x1 {
                let r = Rect::from_min_max(
                    pos2(row.pos.x + row.row.x_offset(egui::epaint::text::CharIndex(x0 - start)), row.min_y()),
                    pos2(row.pos.x + row.row.x_offset(egui::epaint::text::CharIndex(x1 - start)), row.max_y()),
                )
                .translate(min.to_vec2());
                shapes.push(egui::Shape::rect_filled(r, 3.0, HL_FILL));
                out.push((*id, r));
            }
            start += row.char_count_including_newline().0;
        }
    }
    ui.painter().set(slot, egui::Shape::Vec(shapes));
    if !out.is_empty() {
        ui.ctx().data_mut(|d| d.get_temp_mut_or_default::<Vec<(u64, Rect)>>(egui::Id::unique(HL_OUT)).extend(out));
    }
}

/// The phone selection in one text block laid out as `g` at `min`: answers a press
/// with the word under it, moves a dragged handle, paints the selection.
fn select(ui: &Ui, g: &egui::Galley, min: Pos2, block: usize, press: Option<Pos2>, sel: Option<Sel>, acc: Color32) {
    let id = |k: &str| egui::Id::unique(k);
    if let Some(q) = press
        && let Some((a, b)) = word_span(g, q - min.to_vec2())
    {
        ui.ctx().data_mut(|d| d.insert_temp(id(PRESS_HIT), Sel { block, a, b }));
    }
    let Some(mut s) = sel else { return };
    let chars: Vec<char> = g.text().chars().collect();
    if let Some((end, q)) = ui.ctx().data(|d| d.get_temp::<(bool, Pos2)>(id(SEL_DRAG))) {
        // a finger a little below the handle: aim at the text row above it
        let c = g.cursor_from_pos((q - min.to_vec2() - vec2(0.0, 18.0)).to_vec2()).index.0.min(chars.len());
        if end {
            s.b = c.max(s.a + 1);
        } else {
            s.a = c.min(s.b.saturating_sub(1));
        }
        ui.ctx().data_mut(|d| d.insert_temp(id(SEL), s));
    }
    let (a, b) = (s.a.min(chars.len()), s.b.min(chars.len()));
    let p = ui.painter();
    let mut rect = Rect::NOTHING;
    let mut start = 0;
    for row in &g.rows {
        let n = row.row.char_count_excluding_newline().0;
        let (x0, x1) = (a.max(start), b.min(start + n));
        if x0 < x1 {
            let r = Rect::from_min_max(
                pos2(row.pos.x + row.row.x_offset(egui::epaint::text::CharIndex(x0 - start)), row.min_y()),
                pos2(row.pos.x + row.row.x_offset(egui::epaint::text::CharIndex(x1 - start)), row.max_y()),
            )
            .translate(min.to_vec2());
            p.rect_filled(r, 2.0, acc.gamma_multiply(0.3));
            rect = rect.union(r);
        }
        start += row.char_count_including_newline().0;
    }
    if rect == Rect::NOTHING {
        return;
    }
    // the start of a selection at a line break belongs to the next line (egui's default
    // puts it at the end of the line above, so the start handle jumped there)
    let ra = g.pos_from_cursor(egui::text::CCursor { prefer_next_row: true, ..egui::text::CCursor::new(a) }).translate(min.to_vec2());
    let rb = g.pos_from_cursor(egui::text::CCursor::new(b)).translate(min.to_vec2());
    let handles = [ra.left_bottom() + vec2(0.0, 9.0), rb.left_bottom() + vec2(0.0, 9.0)];
    for (h, top) in handles.iter().zip([ra.left_top(), rb.left_top()]) {
        p.line_segment([top, *h], Stroke::new(2.0, acc));
        p.circle_filled(*h, 8.0, acc);
    }
    let text: String = chars[a..b].iter().collect();
    ui.ctx().data_mut(|d| d.insert_temp(id(SEL_OUT), SelOut { text, rect, handles }));
}

/// Temp data keys: where the reader tapped (set before drawing) and the word found there.
/// A superscript digit: a footnote's number in the card text (see [`note_refs`]).
pub fn is_sup(c: char) -> bool {
    matches!(c, '⁰' | '¹' | '²' | '³' | '⁴'..='⁹')
}

/// Footnote references `[^id]` in `text` (not definitions `[^id]:`): their byte
/// range, id and the number shown for them (the id's last digits, in superscript;
/// `*` for an id without digits).
pub fn note_refs(text: &str) -> Vec<(Range<usize>, &str, String)> {
    const SUP: [char; 10] = ['⁰', '¹', '²', '³', '⁴', '⁵', '⁶', '⁷', '⁸', '⁹'];
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(k) = text[from..].find("[^") {
        let a = from + k;
        from = a + 2;
        let Some(len) = text[a + 2..].find(']') else { break };
        let id = &text[a + 2..a + 2 + len];
        let end = a + 2 + len + 1;
        if id.is_empty() || id.chars().any(|c| c.is_whitespace() || c == '[') || text[end..].starts_with(':') {
            continue;
        }
        let digits: String = id.chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
        let label = if digits.is_empty() { "*".to_owned() } else { digits.chars().map(|d| SUP[d as usize - '0' as usize]).collect() };
        out.push((a..end, id, label));
        from = end;
    }
    out
}

/// `job` with each footnote reference replaced by its number, in the accent colour.
fn refs_as_numbers(job: LayoutJob, acc: Color32) -> LayoutJob {
    let refs = note_refs(&job.text);
    if refs.is_empty() {
        return job;
    }
    let mut out = LayoutJob { wrap: job.wrap.clone(), halign: job.halign, justify: job.justify, ..Default::default() };
    let text = &job.text;
    let mut i = 0;
    for sec in &job.sections {
        let (a, b) = (sec.byte_range.start.0, sec.byte_range.end.0);
        let mut p = a;
        while p < b {
            while i < refs.len() && refs[i].0.end <= p {
                i += 1;
            }
            match refs.get(i) {
                Some((r, _, label)) if r.start < b => {
                    if r.start > p {
                        out.append(&text[p..r.start], 0.0, sec.format.clone());
                    }
                    if r.start >= p {
                        let mut f = sec.format.clone();
                        f.color = acc;
                        f.font_id.size *= 1.3; // superscript glyphs are small: a bigger number to see and hit
                        out.append(label, 0.0, f);
                    }
                    p = r.end.min(b);
                }
                _ => {
                    out.append(&text[p..b], 0.0, sec.format.clone());
                    p = b;
                }
            }
        }
    }
    out
}

pub const TAP_AT: &str = "rb_tap_at";
/// A press asking (set by the app) whether it is on a word, and the answer: set
/// while drawing when it is (no answer after a drawn frame: not on a word).
pub const PROBE_AT: &str = "rb_probe_at";
pub const PROBE_HIT: &str = "rb_probe_hit";
pub const TAP_WORD: &str = "rb_tap_word";

/// The characters of the word under `q` (galley coordinates), if `q` is on a text row.
fn word_span(g: &egui::Galley, q: Pos2) -> Option<(usize, usize)> {
    if !g.rows.iter().any(|r| r.rect().expand2(vec2(1.0, 2.0)).contains(q)) {
        return None;
    }
    let ix = g.cursor_from_pos(q.to_vec2()).index.0;
    let chars: Vec<char> = g.text().chars().collect();
    // a footnote's number near the finger: that number alone. The glyph is
    // small, so it is hit within a finger's width around it on its line
    // (a miss would be tapped again, and two taps are a double tap)
    let mut best: Option<(f32, usize, usize)> = None;
    let mut k = 0;
    while k < chars.len() {
        if !is_sup(chars[k]) {
            k += 1;
            continue;
        }
        let a = k;
        while k < chars.len() && is_sup(chars[k]) {
            k += 1;
        }
        let ra = g.pos_from_cursor(egui::text::CCursor { prefer_next_row: true, ..egui::text::CCursor::new(a) });
        let rb = g.pos_from_cursor(egui::text::CCursor::new(k));
        let h = ra.height();
        let r = Rect::from_min_max(ra.min, pos2(rb.max.x.max(ra.min.x), ra.max.y)).expand2(vec2(h * 0.7, h * 0.15));
        if r.contains(q) {
            let d = (q.x - r.center().x).abs();
            if best.is_none_or(|bst| d < bst.0) {
                best = Some((d, a, k));
            }
        }
    }
    if let Some((_, a, b)) = best {
        return Some((a, b));
    }
    let ok = |c: char| (c.is_alphanumeric() && !is_sup(c)) || c == '\u{301}';
    let mut a = ix.min(chars.len());
    // the cursor lands between characters: take the word on either side
    if a == chars.len() || !ok(chars[a]) {
        if a > 0 && ok(chars[a - 1]) {
            a -= 1;
        } else {
            return None;
        }
    }
    let mut b = a;
    while a > 0 && (ok(chars[a - 1]) || (chars[a - 1] == '-' && a > 1 && ok(chars[a - 2]))) {
        a -= 1;
    }
    while b < chars.len() && (ok(chars[b]) || (chars[b] == '-' && b + 1 < chars.len() && ok(chars[b + 1]))) {
        b += 1;
    }
    Some((a, b))
}

/// The word under `q` (galley coordinates) and its rectangle, if `q` is on a text row.
fn word_at(g: &egui::Galley, q: Pos2) -> Option<(String, Rect)> {
    let (a, b) = word_span(g, q)?;
    let chars: Vec<char> = g.text().chars().collect();
    let mut w: String = chars[a..b].iter().filter(|c| **c != '\u{301}').collect();
    // a capital at the start of a sentence is not a name: lowercase it, so the dictionary
    // treats only mid-sentence capitals as names
    if sentence_start(&chars, a) {
        let mut cs = w.chars();
        if let Some(c) = cs.next() {
            w = c.to_lowercase().chain(cs).collect();
        }
    }
    let ra = g.pos_from_cursor(egui::text::CCursor { prefer_next_row: true, ..egui::text::CCursor::new(a) });
    let rb = g.pos_from_cursor(egui::text::CCursor::new(b));
    // a word broken across lines: its first part
    let rect = if (ra.top() - rb.top()).abs() < 1.0 { Rect::from_min_max(ra.min, pos2(rb.max.x, ra.max.y)) } else { ra };
    (w.chars().count() >= 2 || w.chars().all(is_sup)).then_some((w, rect))
}

/// Whether the word at char index `a` starts a sentence: only spaces, opening quotes,
/// brackets or dashes between it and the text start, a line break or . ! ? …
fn sentence_start(chars: &[char], a: usize) -> bool {
    for &c in chars[..a].iter().rev() {
        if (c.is_whitespace() && c != '\n') || matches!(c, '«' | '"' | '„' | '“' | '\'' | '(' | '[' | '—' | '–' | '-') {
            continue;
        }
        return matches!(c, '.' | '!' | '?' | '…' | '\n');
    }
    true
}

pub fn render(ui: &mut Ui, md: &str, st: &Style) {
    render_inner(ui, md, st, None);
}

/// `md` before the compression step, `drops` its removed byte ranges, `t` seconds since the step.
pub fn render_anim(ui: &mut Ui, md: &str, st: &Style, drops: &[Range<usize>], t: f32) {
    render_inner(ui, md, st, Some((drops, t)));
}

fn render_inner(ui: &mut Ui, md: &str, st: &Style, anim: Option<(&[Range<usize>], f32)>) {
    ui.spacing_mut().item_spacing.y = 0.0;
    let mut r = R {
        st,
        job: LayoutJob::default(),
        bold: 0,
        ital: 0,
        link: 0,
        quote: 0,
        heading: false,
        table: false,
        cell: 0,
        lists: Vec::new(),
        code: None,
        code_info: String::new(),
        image: None,
        speakers: crate::blocks::speakers(md),
        rows: Vec::new(),
        head_rows: 0,
        anim,
        src: (0..0, false),
        marks: Vec::new(),
        block: 0,
    };
    let para = st.fs * 0.8;
    let mut opts = Options::empty();
    opts.insert(Options::ENABLE_TABLES);
    opts.insert(Options::ENABLE_STRIKETHROUGH);
    let mut first = true;
    for (ev, range) in Parser::new_ext(md, opts).into_offset_iter() {
        let exact = matches!(&ev, Event::Text(t) if md.get(range.clone()) == Some(&**t));
        r.src = (range, exact);
        match ev {
            Event::Start(tag) => match tag {
                Tag::Heading { .. } => {
                    r.flush(ui, para);
                    if !first {
                        ui.add_space(st.fs * 0.1);
                    }
                    r.heading = true;
                }
                Tag::BlockQuote(_) => {
                    r.flush(ui, para);
                    r.quote += 1;
                }
                Tag::CodeBlock(kind) => {
                    r.flush(ui, para);
                    r.code = Some(String::new());
                    r.code_info = match kind {
                        pulldown_cmark::CodeBlockKind::Fenced(info) => info.to_string(),
                        pulldown_cmark::CodeBlockKind::Indented => String::new(),
                    };
                }
                Tag::List(start) => {
                    r.flush(ui, para * 0.3);
                    r.lists.push(start);
                }
                Tag::Item => {
                    r.flush(ui, st.fs * 0.25);
                    let mark = match r.lists.last_mut() {
                        Some(Some(n)) => {
                            *n += 1;
                            format!("{}. ", *n - 1)
                        }
                        _ => "•  ".into(),
                    };
                    let mut f = r.fmt(false);
                    f.color = st.mute;
                    r.job.append(&mark, 0.0, f);
                }
                Tag::Emphasis => r.ital += 1,
                Tag::Strong => r.bold += 1,
                Tag::Link { .. } => r.link += 1,
                Tag::Image { .. } if r.table => r.push(crate::tr("[рисунок]", "[figure]"), false),
                Tag::Image { dest_url, .. } => {
                    r.flush(ui, 0.0);
                    r.image = Some(dest_url.to_string());
                }
                Tag::Table(_) => {
                    r.flush(ui, para);
                    r.table = true;
                    r.rows.clear();
                    r.head_rows = 0;
                }
                Tag::TableHead => {
                    r.rows.push(Vec::new());
                    r.bold += 1;
                }
                Tag::TableRow => r.rows.push(Vec::new()),
                Tag::TableCell => r.cell += 1,
                _ => {}
            },
            Event::End(tag) => match tag {
                TagEnd::Paragraph if r.lists.is_empty() && r.quote == 0 && r.speakers.contains(r.job.text.trim()) => {
                    let name = std::mem::take(&mut r.job).text;
                    r.marks.clear();
                    crate::blocks::speaker(ui, name.trim(), st);
                }
                TagEnd::Paragraph => r.flush(ui, if r.lists.is_empty() { para } else { st.fs * 0.25 }),
                TagEnd::Heading(_) => {
                    r.flush(ui, st.fs * 0.4);
                    r.heading = false;
                }
                TagEnd::BlockQuote(_) => {
                    r.flush(ui, para);
                    r.quote = r.quote.saturating_sub(1);
                }
                TagEnd::CodeBlock => {
                    let code = r.code.take().unwrap_or_default();
                    crate::blocks::code(ui, &code, &r.code_info, st);
                    ui.add_space(para);
                }
                TagEnd::List(_) => {
                    r.flush(ui, 0.0);
                    r.lists.pop();
                    if r.lists.is_empty() {
                        ui.add_space(para * 0.7);
                    }
                }
                TagEnd::Item => r.flush(ui, st.fs * 0.25),
                TagEnd::Emphasis => r.ital = r.ital.saturating_sub(1),
                TagEnd::Strong => r.bold = r.bold.saturating_sub(1),
                TagEnd::Link => r.link = r.link.saturating_sub(1),
                TagEnd::Image => {
                    if let Some(uri) = r.image.take() {
                        r.job = LayoutJob::default(); // alt text is not shown
                        crate::blocks::image(ui, &uri);
                    }
                }
                TagEnd::TableCell => {
                    let job = std::mem::take(&mut r.job);
                    r.marks.clear();
                    if let Some(row) = r.rows.last_mut() {
                        row.push(job);
                    }
                }
                TagEnd::TableHead => {
                    r.bold = r.bold.saturating_sub(1);
                    r.head_rows = r.rows.len();
                }
                TagEnd::Table => {
                    r.job = LayoutJob::default();
                    r.marks.clear();
                    r.table = false;
                    crate::blocks::table(ui, std::mem::take(&mut r.rows), r.head_rows, st);
                    ui.add_space(para);
                }
                _ => {}
            },
            Event::Text(t) => match &mut r.code {
                Some(c) => c.push_str(&t),
                None if r.image.is_some() => {}
                None if r.table && md[..r.src.0.start].ends_with("![") => {} // alt text of an image in a cell
                None => r.push(&t, false),
            },
            Event::Code(t) => r.push(&t, true),
            Event::Html(t) | Event::InlineHtml(t) => match &mut r.code {
                Some(c) => c.push_str(&t),
                None => r.push(&t, false),
            },
            Event::SoftBreak => r.push(" ", false),
            Event::HardBreak => r.push("\n", false),
            Event::Rule => {
                r.flush(ui, para);
                ui.separator();
                ui.add_space(para);
            }
            Event::FootnoteReference(t) => r.push(&format!("[{t}]"), false),
            Event::TaskListMarker(done) => r.push(if done { "☑ " } else { "☐ " }, false),
            _ => {}
        }
        first = false;
    }
    r.flush(ui, 0.0);
}

/// One text block mid-compression. The block's height shrinks with the slide.
fn anim_block(ui: &mut Ui, mut job: LayoutJob, gone: &[bool], t: f32) -> egui::Response {
    let w = ui.available_width();
    job.wrap.max_width = w;
    let mut after = LayoutJob { wrap: job.wrap.clone(), halign: job.halign, justify: job.justify, ..Default::default() };
    for sec in &job.sections {
        let r = sec.byte_range.start.0..sec.byte_range.end.0;
        let kept: String = job.text[r.clone()].char_indices().filter(|(i, _)| !gone[r.start + i]).map(|(_, c)| c).collect();
        if !kept.is_empty() {
            after.append(&kept, 0.0, sec.format.clone());
        }
    }
    let empty = after.text.trim().is_empty();
    let ga = ui.painter().layout_job(job.clone());
    let gb = ui.painter().layout_job(after);
    let fade = (t / FADE).clamp(0.0, 1.0);
    let k = ((t - SLIDE0) / SLIDE).clamp(0.0, 1.0);
    let slide = if k < 0.5 { 4.0 * k * k * k } else { 1.0 - (-2.0 * k + 2.0).powi(3) / 2.0 }; // ease-in-out
    let hb = if empty { 0.0 } else { gb.size().y };
    let h = ga.size().y + (hb - ga.size().y) * slide;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), Sense::hover());

    // char of the old text -> char of the new one
    let mut map = Vec::with_capacity(job.text.len());
    let mut n = 0;
    for (i, _) in job.text.char_indices() {
        map.push(if gone[i] { None } else { n += 1; Some(n - 1) });
    }
    let pos_b = glyph_pos(&gb);
    let mut g = (*ga).clone();
    let mut ci = 0;
    let mut bounds = Rect::NOTHING;
    for row in g.rows.iter_mut() {
        let rpos = row.pos;
        let nl = row.ends_with_newline;
        let r = Arc::make_mut(&mut row.row);
        let nv = r.visuals.mesh.vertices.len();
        for gl in &r.glyphs {
            let c = ci;
            ci += 1;
            if gl.uv_rect.is_nothing() {
                continue;
            }
            let (delta, alpha) = match map.get(c).copied().flatten() {
                Some(bc) => match pos_b.get(bc).copied().flatten() {
                    Some(pb) => ((pb - (rpos + gl.pos.to_vec2())) * slide, 1.0),
                    None => (Vec2::ZERO, 1.0),
                },
                None => (vec2(0.0, -5.0 * fade), 1.0 - fade),
            };
            let v0 = gl.first_vertex as usize;
            for v in &mut r.visuals.mesh.vertices[v0.min(nv)..(v0 + 4).min(nv)] {
                v.pos += delta;
                if alpha < 1.0 {
                    v.color = v.color.gamma_multiply(alpha);
                }
            }
        }
        if nl {
            ci += 1;
        }
        r.visuals.mesh_bounds = r.visuals.mesh.calc_bounds();
        bounds = bounds.union(r.visuals.mesh_bounds.translate(rpos.to_vec2()));
    }
    g.mesh_bounds = bounds;
    ui.painter().galley(rect.min, Arc::new(g), Color32::PLACEHOLDER);
    resp
}

/// Position of every char's glyph (None for line breaks).
fn glyph_pos(g: &egui::Galley) -> Vec<Option<Pos2>> {
    let mut out = Vec::new();
    for row in &g.rows {
        out.extend(row.glyphs.iter().map(|gl| Some(row.pos + gl.pos.to_vec2())));
        if row.ends_with_newline {
            out.push(None);
        }
    }
    out
}

#[cfg(test)]
mod note_tests {
    use super::*;

    #[test]
    fn references_become_numbers() {
        let t = "Гнев, богиня[^n_1], воспой[^n_12]. [^x]: def. [^note] [^ a]";
        let r = note_refs(t);
        let got: Vec<(&str, &str)> = r.iter().map(|x| (x.1, x.2.as_str())).collect();
        assert_eq!(got, vec![("n_1", "¹"), ("n_12", "¹²"), ("note", "*")]);
        // a reference split over two sections (as the parser hands text over) is one number
        let mut job = LayoutJob::default();
        job.append("Гнев, богиня[^n", 0.0, TextFormat::default());
        job.append("_1], воспой", 0.0, TextFormat::default());
        let out = refs_as_numbers(job, Color32::RED);
        assert_eq!(out.text, "Гнев, богиня¹, воспой");
        assert_eq!(out.sections.iter().filter(|s| s.format.color == Color32::RED).count(), 1);
    }
}
