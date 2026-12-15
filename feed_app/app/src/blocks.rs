//! Rich blocks for the card renderer (md.rs): dialogue speaker labels, code
//! with light syntax highlighting and horizontal scroll, images fitted to the
//! column and window, tables as grids. Plus a markdown clean-up for images
//! wrapped in links (Wikipedia).

use crate::md::Style;
use eframe::egui::{
    self, Color32, CornerRadius, FontId, Id, Painter, Pos2, Rect, Sense, Stroke, StrokeKind, Ui, pos2,
    text::{LayoutJob, TextFormat},
    vec2,
};
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

// ------------------------------------------------------------ dialogue

/// A standalone paragraph that looks like a speaker name: 1–3 capitalised
/// words with lowercase letters ("Socrates", "Young Socrates"), no punctuation.
fn is_name(p: &str) -> bool {
    let words: Vec<&str> = p.split_whitespace().collect();
    if words.is_empty() || words.len() > 3 || p.chars().count() > 28 {
        return false;
    }
    words.iter().all(|w| {
        let mut cs = w.chars();
        cs.next().is_some_and(char::is_uppercase)
            && w.chars().all(|c| c.is_alphabetic() || c == '\'' || c == '-')
            && w.chars().any(char::is_lowercase)
    })
}

/// Speaker names of a dialogue card: name-like paragraphs, accepted when at least
/// two different ones occur and one of them repeats (Plato: "Socrates" / "Nicias").
pub fn speakers(md: &str) -> HashSet<String> {
    let mut count: HashMap<&str, usize> = HashMap::new();
    for p in md.split("\n\n").map(str::trim) {
        if is_name(p) {
            *count.entry(p).or_default() += 1;
        }
    }
    if count.len() >= 2 && count.values().any(|&n| n >= 2) {
        count.into_keys().map(str::to_owned).collect()
    } else {
        HashSet::new()
    }
}

/// Speaker label above a reply: small, accent coloured, spaced capitals.
pub fn speaker(ui: &mut Ui, name: &str, st: &Style) {
    let size = (st.fs * 0.56).round();
    let mut job = LayoutJob::default();
    job.append(
        &name.to_uppercase(),
        0.0,
        TextFormat { font_id: FontId::new(size, st.sans.clone()), color: st.acc, extra_letter_spacing: 1.2, ..Default::default() },
    );
    ui.add_space(st.fs * 0.35);
    ui.label(job);
    ui.add_space(st.fs * 0.18);
}

// ------------------------------------------------------------ code

const KW: Color32 = Color32::from_rgb(0x8c, 0xc7, 0xb0); // keywords: mint
const TY: Color32 = Color32::from_rgb(0xa3, 0xc2, 0xe0); // types: soft blue
const STR: Color32 = Color32::from_rgb(0xd6, 0xc2, 0x8e); // strings: sand
const NUM: Color32 = Color32::from_rgb(0xdc, 0xa8, 0x90); // numbers: peach
const COM: Color32 = Color32::from_rgb(0x6f, 0x7e, 0x77); // comments
const PRE: Color32 = Color32::from_rgb(0xb8, 0xa6, 0xd6); // preprocessor / attributes / macros

#[derive(Clone, Copy, PartialEq)]
enum Lang {
    C,
    Rust,
    Python,
    Plain,
}

fn guess(info: &str, code: &str) -> Lang {
    match info.trim().to_lowercase().as_str() {
        "c" | "cpp" | "c++" | "h" | "hpp" | "cc" => return Lang::C,
        "rust" | "rs" => return Lang::Rust,
        "python" | "py" => return Lang::Python,
        "" => {}
        _ => return Lang::Plain,
    }
    let has = |s: &str| code.contains(s);
    if has("fn ") && !has("#include") && (has("let ") || has("::") || has("pub ") || has("impl ") || has("!(") || has("()")) {
        Lang::Rust
    } else if has("#include") || has("std::") || has("->") && has(";") || has("void ") || has("int ") && has(";") {
        Lang::C
    } else if has("def ") || has("import ") && !has(";") {
        Lang::Python
    } else if has(";") && has("{") {
        Lang::C
    } else {
        Lang::Plain
    }
}

const C_KW: &[&str] = &[
    "auto", "break", "case", "catch", "class", "const", "constexpr", "continue", "default", "delete", "do", "else", "enum",
    "explicit", "extern", "false", "for", "friend", "goto", "if", "inline", "namespace", "new", "noexcept", "nullptr",
    "operator", "override", "private", "protected", "public", "register", "return", "sizeof", "static", "static_cast",
    "dynamic_cast", "reinterpret_cast", "struct", "switch", "template", "this", "throw", "true", "try", "typedef",
    "typename", "union", "using", "virtual", "volatile", "while", "co_await", "co_return", "restrict", "_Bool",
];
const C_TY: &[&str] = &[
    "void", "int", "char", "short", "long", "float", "double", "signed", "unsigned", "bool", "size_t", "uint8_t",
    "uint16_t", "uint32_t", "uint64_t", "int8_t", "int16_t", "int32_t", "int64_t", "std", "string", "vector",
];
const RS_KW: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for",
    "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static",
    "struct", "super", "trait", "true", "type", "unsafe", "use", "where", "while",
];
const RS_TY: &[&str] = &[
    "i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize", "f32", "f64", "bool", "char",
    "str", "String", "Vec", "Option", "Result", "Box", "Some", "None", "Ok", "Err",
];
const PY_KW: &[&str] = &[
    "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else", "except",
    "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None", "nonlocal", "not", "or",
    "pass", "raise", "return", "True", "try", "while", "with", "yield", "self",
];
const PY_TY: &[&str] = &["int", "str", "float", "list", "dict", "set", "tuple", "bool", "bytes", "object"];

/// Splits code into (text, colour, italic) runs.
fn highlight(code: &str, lang: Lang, fg: Color32) -> Vec<(&str, Color32, bool)> {
    let mut out: Vec<(&str, Color32, bool)> = Vec::new();
    if lang == Lang::Plain {
        out.push((code, fg, false));
        return out;
    }
    let (kw, ty) = match lang {
        Lang::C => (C_KW, C_TY),
        Lang::Rust => (RS_KW, RS_TY),
        _ => (PY_KW, PY_TY),
    };
    let b = code.as_bytes();
    let n = b.len();
    let mut i = 0;
    let mut line_start = true;
    while i < n {
        let c = b[i];
        let start = i;
        let rest = &code[i..];
        // comments
        if (lang != Lang::Python && rest.starts_with("//")) || (lang == Lang::Python && c == b'#') {
            i = rest.find('\n').map_or(n, |k| i + k);
            out.push((&code[start..i], COM, true));
            continue;
        }
        if lang != Lang::Python && rest.starts_with("/*") {
            i = rest[2..].find("*/").map_or(n, |k| i + 2 + k + 2);
            out.push((&code[start..i], COM, true));
            continue;
        }
        // C preprocessor line, Rust attribute
        if (lang == Lang::C && c == b'#' && line_start) || (lang == Lang::Rust && rest.starts_with("#[")) {
            i = rest.find('\n').map_or(n, |k| i + k);
            out.push((&code[start..i], PRE, false));
            continue;
        }
        // strings (Rust lifetimes 'a are not chars: only close on the same short run)
        if c == b'"' || (c == b'\'' && (lang != Lang::Rust || rest.len() > 2 && (rest.as_bytes()[2] == b'\'' || rest.as_bytes()[1] == b'\\'))) {
            let q = c;
            i += 1;
            while i < n && b[i] != q && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(n);
            while !code.is_char_boundary(i) {
                i += 1;
            }
            out.push((&code[start..i], STR, false));
            line_start = false;
            continue;
        }
        if c.is_ascii_digit() {
            while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'.' || b[i] == b'_') {
                i += 1;
            }
            out.push((&code[start..i], NUM, false));
            line_start = false;
            continue;
        }
        if c.is_ascii_alphabetic() || c == b'_' {
            while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let w = &code[start..i];
            let macro_call = lang == Lang::Rust && b.get(i) == Some(&b'!');
            let col = if macro_call {
                PRE
            } else if kw.contains(&w) {
                KW
            } else if ty.contains(&w) || (lang != Lang::C && w.starts_with(|ch: char| ch.is_ascii_uppercase()) && w.len() > 1) {
                TY
            } else {
                fg
            };
            out.push((w, col, false));
            line_start = false;
            continue;
        }
        // anything else: one char
        i += rest.chars().next().map_or(1, char::len_utf8);
        if c == b'\n' {
            line_start = true;
        } else if !c.is_ascii_whitespace() {
            line_start = false;
        }
        out.push((&code[start..i], fg, false));
    }
    out
}

/// A code block: monospace, highlighted, no wrapping; wide lines scroll sideways
/// (shift + wheel or a sideways swipe on the touchpad).
pub fn code(ui: &mut Ui, code: &str, info: &str, st: &Style) {
    let code = code.trim_end_matches('\n');
    let size = (st.fs * 0.7).round().max(12.0);
    let lang = guess(info, code);
    let mut job = LayoutJob::default();
    // neighbouring runs of one colour become one section
    let mut runs: Vec<(usize, usize, Color32, bool)> = Vec::new();
    let base = code.as_ptr() as usize;
    for (t, col, it) in highlight(code, lang, st.fg) {
        let a = t.as_ptr() as usize - base;
        match runs.last_mut() {
            Some(l) if l.1 == a && l.2 == col && l.3 == it => l.1 = a + t.len(),
            _ => runs.push((a, a + t.len(), col, it)),
        }
    }
    for (a, b, col, it) in runs {
        job.append(&code[a..b], 0.0, TextFormat { font_id: FontId::new(size, st.mono.clone()), line_height: Some(size * 1.45), color: col, italics: it, ..Default::default() });
    }
    job.wrap.max_width = f32::INFINITY;
    let galley = ui.painter().layout_job(job);
    let pad = vec2(14.0, 11.0);
    let w = ui.available_width();
    let inner_w = w - 2.0 * pad.x;
    let overflow = galley.size().x > inner_w;
    let h = galley.size().y + 2.0 * pad.y + if overflow { 6.0 } else { 0.0 };
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(8), st.code_bg);
    let view = Rect::from_min_size(rect.min + pad, vec2(inner_w, galley.size().y));
    hscroll(ui, Id::unique(("rb_code", hash(code))), view, galley.size().x, st.code_bg, st.line, |p, origin| {
        p.galley(origin, galley.clone(), st.fg);
    });
}

fn hash(s: &str) -> u64 {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

/// True while the pointer was over a sideways-scrolling block in the last frame.
pub fn hscroll_hovered(ctx: &egui::Context, now: f64) -> bool {
    ctx.data(|d| d.get_temp::<f64>(Id::unique("rb_hs_hover"))).is_some_and(|t| now - t < 0.1)
}

/// Draws content of width `content_w` into `view`, scrolled sideways when it
/// does not fit: shift + wheel / horizontal touchpad over the view, a thin bar
/// below and a fade on the cut edge show there is more.
fn hscroll(ui: &mut Ui, id: Id, view: Rect, content_w: f32, bg: Color32, bar: Color32, draw: impl FnOnce(&Painter, Pos2)) {
    let max = (content_w - view.width()).max(0.0);
    let mut off = ui.data(|d| d.get_temp::<f32>(id)).unwrap_or(0.0).min(max);
    if max > 0.0 {
        let hovered = ui.rect_contains_pointer(view.expand(6.0));
        if hovered {
            // the thumb wheel scrolls this block and does not turn pages (main.rs)
            // read the time first: ui.input inside data_mut would lock the context twice and deadlock
            let t = ui.input(|i| i.time);
            ui.ctx().data_mut(|d| d.insert_temp(Id::unique("rb_hs_hover"), t));
            let dx = ui.input(|i| i.smooth_scroll_delta.x);
            if dx != 0.0 {
                off = (off - dx).clamp(0.0, max);
                ui.ctx().request_repaint();
            }
        }
        ui.data_mut(|d| d.insert_temp(id, off));
    }
    let p = ui.painter_at(view.expand2(vec2(0.0, 2.0)));
    draw(&p, view.min - vec2(off, 0.0));
    if max > 0.0 {
        // fades on the cut edges
        let fade = |x0: f32, dir: f32| {
            for k in 0..12 {
                let a = (1.0 - k as f32 / 12.0) * 0.9;
                let x = x0 + dir * k as f32 * 2.0;
                let r = Rect::from_min_max(pos2(x.min(x + dir * 2.0), view.top()), pos2(x.max(x + dir * 2.0), view.bottom()));
                p.rect_filled(r, 0.0, bg.gamma_multiply(a));
            }
        };
        if off < max {
            fade(view.right(), -1.0);
        }
        if off > 0.0 {
            fade(view.left(), 1.0);
        }
        let track = Rect::from_min_size(pos2(view.left(), view.bottom() + 6.0), vec2(view.width(), 3.0));
        let tw = (view.width() * view.width() / content_w).max(24.0);
        let tx = track.left() + (track.width() - tw) * off / max;
        ui.painter().rect_filled(track, 2.0, bar);
        ui.painter().rect_filled(Rect::from_min_size(pos2(tx, track.top()), vec2(tw, 3.0)), 2.0, bar.gamma_multiply(2.4));
    }
}

// ------------------------------------------------------------ images

/// An image fitted to the column width and at most 60% of the window height.
/// Only the source's own image files are shown: a relative or web link (a
/// markdown example inside the text) would only draw an error mark.
pub fn image(ui: &mut Ui, uri: &str) {
    let Some(path) = uri.strip_prefix("file://") else { return };
    let w = ui.available_width();
    let max_h = ui.ctx().content_rect().height() * 0.6;
    let Some(img) = images::get(ui.ctx(), path, [w, max_h]) else { return };
    // the original size in points, fitted into the box (as egui::Image did)
    let size = img.size * (w / img.size.x).min(max_h / img.size.y).min(1.0);
    ui.add_space(10.0);
    ui.vertical_centered(|ui| match &img.tex {
        Some(t) => {
            ui.add(egui::Image::new((t.id(), size)).corner_radius(CornerRadius::same(8)));
        }
        None => {
            ui.allocate_space(size); // decoding: the card keeps its height
        }
    });
    ui.add_space(10.0);
}

/// Card images, decoded in a thread straight to the size they are shown at and
/// kept only as a texture: the file bytes and full-size pixels are dropped at
/// once (a 1950×3000 scan is 23 MB of pixels, ~2 MB at column size; egui's own
/// loaders kept the bytes, the full pixels and the texture). Only the last few
/// stay; older ones are loaded again if shown again.
mod images {
    use eframe::egui::{self, ColorImage, Context, TextureHandle, TextureOptions, Vec2};
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    const KEEP: usize = 12;

    pub struct Shown {
        pub size: Vec2, // original size in pixels (shown as points, like egui::Image)
        pub tex: Option<TextureHandle>, // None while decoding
    }

    struct Entry {
        path: String,
        size: Vec2,
        fit: [f32; 2], // box it was decoded for, in pixels
        tex: Arc<Mutex<Option<Result<TextureHandle, ()>>>>,
    }

    static CACHE: Mutex<VecDeque<Entry>> = Mutex::new(VecDeque::new());

    pub fn get(ctx: &Context, path: &str, box_pts: [f32; 2]) -> Option<Shown> {
        let ppp = ctx.pixels_per_point();
        let want = [box_pts[0] * ppp, box_pts[1] * ppp];
        let mut c = CACHE.lock().ok()?;
        if let Some(k) = c.iter().position(|e| e.path == path) {
            let e = c.remove(k)?;
            c.push_front(e);
        } else {
            let size = dimensions(path)?;
            c.push_front(Entry { path: path.to_owned(), size, fit: [0.0; 2], tex: Default::default() });
            c.truncate(KEEP);
        }
        let e = c.front_mut()?;
        // decode again when the box grew (a wider window) and the file has more pixels
        let fitted = |i: usize| e.fit[i] >= want[i] * 0.8 || e.fit[i] >= e.size[i];
        let st = e.tex.lock().ok()?.as_ref().map(|r| r.as_ref().ok().cloned());
        if st.is_none() && e.fit != [0.0; 2] {
            return Some(Shown { size: e.size, tex: None }); // decoding
        }
        if !(fitted(0) && fitted(1)) || e.fit == [0.0; 2] {
            e.fit = [want[0] * 1.25, want[1] * 1.25];
            queue(Job { slot: e.tex.clone(), path: e.path.clone(), fit: e.fit, ctx: ctx.clone() });
        }
        match st {
            Some(Some(t)) => Some(Shown { size: e.size, tex: Some(t) }),
            Some(None) => None, // failed: nothing is drawn
            None => Some(Shown { size: e.size, tex: None }),
        }
    }

    struct Job {
        slot: Arc<Mutex<Option<Result<TextureHandle, ()>>>>,
        path: String,
        fit: [f32; 2],
        ctx: Context,
    }

    /// One decoding thread, newest request first: a full-size scan takes tens of MB
    /// while it is decoded, and a thread per image (a card can have eight) put them
    /// all in memory at once.
    fn queue(job: Job) {
        static Q: (Mutex<Vec<Job>>, std::sync::Condvar) = (Mutex::new(Vec::new()), std::sync::Condvar::new());
        static WORKER: std::sync::Once = std::sync::Once::new();
        WORKER.call_once(|| {
            std::thread::spawn(|| loop {
                let job = {
                    let mut q = Q.0.lock().unwrap();
                    loop {
                        match q.pop() {
                            Some(j) => break j,
                            None => q = Q.1.wait(q).unwrap(),
                        }
                    }
                };
                if Arc::strong_count(&job.slot) == 1 {
                    continue; // the image left the cache before its turn
                }
                let t = decode(&job.path, job.fit).map(|img| job.ctx.load_texture(format!("img:{}", job.path), img, TextureOptions::LINEAR)).ok_or(());
                if let Ok(mut s) = job.slot.lock() {
                    // a texture decoded for a smaller box stays shown until this one is ready
                    *s = Some(t);
                }
                job.ctx.request_repaint();
            });
        });
        Q.0.lock().unwrap().push(job);
        Q.1.notify_one();
    }

    fn dimensions(path: &str) -> Option<Vec2> {
        let (w, h) = match image::ImageReader::open(path).ok().and_then(|r| r.into_dimensions().ok()) {
            Some(d) => d,
            None => from_apk(path, |b| image::ImageReader::new(std::io::Cursor::new(b)).with_guessed_format().ok()?.into_dimensions().ok())?,
        };
        Some(egui::vec2(w as f32, h as f32))
    }

    fn decode(path: &str, fit: [f32; 2]) -> Option<ColorImage> {
        let img = match std::fs::read(path) {
            Ok(b) => image::load_from_memory(&b).ok()?,
            Err(_) => from_apk(path, |b| image::load_from_memory(b).ok())?,
        };
        let (bw, bh) = (fit[0].max(1.0) as u32, fit[1].max(1.0) as u32);
        let img = if img.width() > bw || img.height() > bh { img.resize(bw, bh, image::imageops::FilterType::Triangle) } else { img };
        let rgba = img.into_rgba8();
        Some(ColorImage::from_rgba_unmultiplied([rgba.width() as usize, rgba.height() as usize], rgba.as_raw()))
    }

    /// Images of the sources shipped in the APK are read from it, not from the phone's files.
    fn from_apk<T>(path: &str, f: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
        #[cfg(target_os = "android")]
        return crate::android::with_image_asset(path, f);
        #[cfg(not(target_os = "android"))]
        {
            let _ = (path, f);
            None
        }
    }
}

/// Wikipedia wraps images in links: `[&#10;&#10;{{img:000002}}&#10;&#10;](url "title")`.
/// Such a link is replaced by the bare `{{img:N}}`, empty `[](url)` links are dropped
/// and stray `&#10;` entities become spaces.
pub fn unwrap_img_links(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut rest = md;
    while let Some(a) = rest.find('[') {
        out.push_str(&rest[..a]);
        let after = &rest[a + 1..];
        // link text up to the first "](" with nothing but whitespace, &#10; and one image inside
        if let Some(b) = after.find("](") {
            let inner = &after[..b];
            let bare = inner.replace("&#10;", " ");
            let bare = bare.trim();
            let img_only = bare.is_empty() || (bare.starts_with("{{img:") && bare.ends_with("}}") && bare.matches("{{").count() == 1);
            if img_only && !inner.contains('\n') {
                if let Some(end) = link_end(&after[b + 2..]) {
                    if !bare.is_empty() {
                        out.push_str(bare);
                    }
                    rest = &after[b + 2 + end..];
                    continue;
                }
            }
        }
        out.push('[');
        rest = after;
    }
    out.push_str(rest);
    out.replace("&#10;", " ")
}

/// Length of a link destination + optional title up to and including the closing `)`.
fn link_end(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    let (mut i, mut depth, mut quote) = (0, 0i32, false);
    while i < b.len() {
        match b[i] {
            b'\\' => i += 1,
            b'\n' => return None,
            b'"' => quote = !quote,
            b'(' if !quote => depth += 1,
            b')' if !quote => {
                if depth == 0 {
                    return Some(i + 1);
                }
                depth -= 1;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

// ------------------------------------------------------------ tables

/// A table as a grid: bold header row, thin lines, cells wrapped to a sensible
/// width; a table wider than the column scrolls sideways.
pub fn table(ui: &mut Ui, rows: Vec<Vec<LayoutJob>>, head_rows: usize, st: &Style) {
    // rows of empty cells (Wikipedia separators) carry nothing
    let rows: Vec<(bool, Vec<LayoutJob>)> = rows
        .into_iter()
        .enumerate()
        .map(|(k, r)| (k < head_rows, r))
        .filter(|(_, r)| r.iter().any(|c| !c.text.trim().is_empty()))
        .collect();
    if rows.is_empty() {
        return;
    }
    let ncols = rows.iter().map(|r| r.1.len()).max().unwrap_or(1).max(1);
    let avail = ui.available_width();
    let pad = vec2(10.0, 6.0);
    let cap = if ncols == 1 { avail - 2.0 * pad.x } else { (avail / ncols as f32 * 1.5).clamp(140.0, 420.0) - 2.0 * pad.x };
    let galleys: Vec<(bool, Vec<Arc<egui::Galley>>)> = rows
        .into_iter()
        .map(|(h, r)| {
            let gs = r
                .into_iter()
                .map(|mut j| {
                    j.wrap.max_width = cap;
                    ui.painter().layout_job(j)
                })
                .collect();
            (h, gs)
        })
        .collect();
    let mut col_w = vec![0.0f32; ncols];
    let mut row_h = Vec::with_capacity(galleys.len());
    for (_, r) in &galleys {
        let mut h: f32 = 0.0;
        for (c, g) in r.iter().enumerate() {
            col_w[c] = col_w[c].max(g.size().x.ceil() + 2.0 * pad.x);
            h = h.max(g.size().y);
        }
        row_h.push(h + 2.0 * pad.y);
    }
    let total_w: f32 = col_w.iter().sum();
    let total_h: f32 = row_h.iter().sum();
    let view_w = total_w.min(avail);
    let overflow = total_w > avail;
    ui.add_space(4.0);
    let (rect, _) = ui.allocate_exact_size(vec2(avail, total_h + if overflow { 10.0 } else { 0.0 }), Sense::hover());
    let view = Rect::from_min_size(rect.min, vec2(view_w, total_h));
    let line = st.line;
    let head_bg = st.line.gamma_multiply(0.55);
    hscroll(ui, Id::unique(("rb_table", rect.min.x as i32, rect.min.y as i32, total_w as i32)), view, total_w, Color32::BLACK, st.line, |p, o| {
        let full = Rect::from_min_size(o, vec2(total_w, total_h));
        let mut y = o.y;
        for (k, (head, r)) in galleys.iter().enumerate() {
            let rr = Rect::from_min_size(pos2(o.x, y), vec2(total_w, row_h[k]));
            if *head {
                p.rect_filled(rr, 0.0, head_bg);
            }
            let mut x = o.x;
            for (c, g) in r.iter().enumerate() {
                p.galley(pos2(x + pad.x, y + pad.y), g.clone(), st.fg);
                x += col_w[c];
            }
            y += row_h[k];
            if k + 1 < galleys.len() {
                p.hline(full.x_range(), y, Stroke::new(1.0, line));
            }
        }
        let mut x = o.x;
        for w in &col_w[..ncols - 1] {
            x += w;
            p.vline(x, full.y_range(), Stroke::new(1.0, line));
        }
        p.rect_stroke(full, CornerRadius::same(6), Stroke::new(1.0, line), StrokeKind::Inside);
    });
}
