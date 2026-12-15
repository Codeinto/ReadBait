//! Theme: colours, fonts' sizes, the phone's dp, drawn icons and small drawing helpers.
#![allow(unused_imports)]
use crate::*;

/// The ⚙ screens (settings, sources, bookmarks) on a phone follow Material's
/// sizes in dp, worked out from the screen each frame: text 16, captions 14,
/// titles 20, rows and buttons at least 48 high, 16 at the sides, a column as
/// wide as the screen less the sides (at most 600 on a tablet, centred). The
/// desktop panel keeps its own sizes. `PHONE_UI` is the phone layout; tests can
/// turn it on on the computer (ui_check) to draw the phone screens.
pub(crate) static PHONE_UI: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(cfg!(target_os = "android"));
/// egui points per dp (bits of an f32): 1 / the app's zoom on the phone.
pub(crate) static DP: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3f80_0000);

pub(crate) fn phone_ui() -> bool {
    PHONE_UI.load(std::sync::atomic::Ordering::Relaxed)
}

/// Points per dp, from the context (winit's scale factor is the screen density, so
/// a point is a dp until the app's own zoom). Scaled by 1.2× on phone for easier tapping.
pub(crate) fn set_dp(ctx: &egui::Context) {
    let dp = if phone_ui() { 1.2 / ctx.zoom_factor() } else { 1.0 };
    DP.store(f32::to_bits(dp), std::sync::atomic::Ordering::Relaxed);
}

pub(crate) fn dp() -> f32 {
    f32::from_bits(DP.load(std::sync::atomic::Ordering::Relaxed))
}

/// A distance in the ⚙ screens: desktop points, on a phone the same number of dp.
pub(crate) fn k(x: f32) -> f32 {
    if phone_ui() { x * dp() } else { x }
}

/// A font size in the ⚙ screens: the desktop size, on a phone the Material role it
/// stands for (section labels 13, captions 14, body and buttons 16, titles 20 dp).
pub(crate) fn fs(x: f32) -> f32 {
    if !phone_ui() {
        return x;
    }
    let sp = match x {
        x if x < 12.0 => 13.0,
        x if x < 13.0 => 14.0,
        x if x < 15.0 => 16.0,
        _ => 20.0,
    };
    sp * dp()
}

/// The phone's ⚙ column: its width and left edge inside `screen`.
pub(crate) fn phone_column(screen: Rect) -> (f32, f32) {
    let side = 12.0 * dp();
    let w = (screen.width() - 2.0 * side).min(600.0 * dp());
    (w, screen.left() + (screen.width() - w) / 2.0)
}

/// egui's own widgets (checkboxes, radio buttons, sliders, buttons, spacing) at the phone's sizes.
pub(crate) fn phone_widgets(ui: &mut egui::Ui) {
    if !phone_ui() {
        return;
    }
    let d = dp();
    let st = ui.style_mut();
    use egui::TextStyle::*;
    for (t, sz) in [(Body, 16.0), (Button, 16.0), (Small, 14.0), (Heading, 20.0), (Monospace, 15.0)] {
        if let Some(f) = st.text_styles.get_mut(&t) {
            f.size = sz * d;
        }
    }
    let sp = &mut st.spacing;
    sp.item_spacing = vec2(8.0, 8.0) * d;
    sp.button_padding = vec2(14.0, 10.0) * d;
    sp.interact_size = vec2(48.0, 48.0) * d; // the touch target
    sp.icon_width = 22.0 * d;
    sp.icon_width_inner = 11.0 * d;
    sp.icon_spacing = 12.0 * d;
    sp.slider_rail_height = 4.0 * d;
    sp.indent = 20.0 * d;
}

/// A slider row on the phone: a 40 dp tall track (its handle 32 dp) instead of the 48 dp row.
pub(crate) fn slider_height(ui: &mut egui::Ui) {
    if phone_ui() {
        ui.spacing_mut().interact_size.y = 40.0 * dp();
    }
}

pub(crate) const BG: Color32 = Color32::BLACK;
pub(crate) const CARD: Color32 = Color32::from_rgb(0x0c, 0x0c, 0x0c);
pub(crate) const FG: Color32 = Color32::from_rgb(0xea, 0xea, 0xea);
pub(crate) const MUTE: Color32 = Color32::from_rgb(0x78, 0x78, 0x78);
pub(crate) const ACC: Color32 = Color32::from_rgb(0xf4, 0xf4, 0xf4);
pub(crate) const LINE: Color32 = Color32::from_rgb(0x28, 0x28, 0x28);
pub(crate) const CODE: Color32 = Color32::from_rgb(0x14, 0x14, 0x14);
pub(crate) const HOOK: Color32 = Color32::from_rgb(0xff, 0xff, 0xff);

/// Open 4-corner brackets (`┌ ┐ └ ┘`) — marks a boundary without closing a rectangle.
pub(crate) fn draw_corners(p: &egui::Painter, r: Rect, len: f32, st: Stroke) {
    let l = len.min(r.width() * 0.35).min(r.height() * 0.35);
    // top-left
    p.line_segment([pos2(r.left(), r.top() + l), r.left_top()], st);
    p.line_segment([r.left_top(), pos2(r.left() + l, r.top())], st);
    // top-right
    p.line_segment([pos2(r.right() - l, r.top()), r.right_top()], st);
    p.line_segment([r.right_top(), pos2(r.right(), r.top() + l)], st);
    // bottom-left
    p.line_segment([pos2(r.left(), r.bottom() - l), r.left_bottom()], st);
    p.line_segment([r.left_bottom(), pos2(r.left() + l, r.bottom())], st);
    // bottom-right
    p.line_segment([pos2(r.right() - l, r.bottom()), r.right_bottom()], st);
    p.line_segment([r.right_bottom(), pos2(r.right(), r.bottom() - l)], st);
}

/// Diagonal open corner brackets (`┌` top-left and `┘` bottom-right) for active controls.
pub(crate) fn draw_diag_corners(p: &egui::Painter, r: Rect, len: f32, st: Stroke) {
    let l = len.min(r.width() * 0.35).min(r.height() * 0.45);
    p.line_segment([pos2(r.left(), r.top() + l), r.left_top()], st);
    p.line_segment([r.left_top(), pos2(r.left() + l, r.top())], st);
    p.line_segment([pos2(r.right() - l, r.bottom()), r.right_bottom()], st);
    p.line_segment([r.right_bottom(), pos2(r.right(), r.bottom() - l)], st);
}


/// The hold ring's radius.
pub(crate) const RING_R: f32 = 19.0;

/// The hold ring at `c`, `show` visible (0..1), its bright arc from `a0`, `sweep` radians.
pub(crate) fn hold_ring(p: &egui::Painter, c: Pos2, show: f32, a0: f32, sweep: f32) {
    if show <= 0.0 {
        return;
    }
    p.circle_filled(c, RING_R + 7.0, BG.gamma_multiply(0.75 * show));
    p.circle_stroke(c, RING_R, Stroke::new(3.5, LINE.gamma_multiply(show)));
    arc(p, c, RING_R, a0, sweep, Stroke::new(3.5, ACC.gamma_multiply(show)));
}

/// Arc of a circle from angle `a0`, `sweep` radians clockwise (screen y points down).
pub(crate) fn arc(p: &egui::Painter, c: Pos2, r: f32, a0: f32, sweep: f32, st: Stroke) {
    if sweep <= 0.0 {
        return;
    }
    let n = ((sweep / std::f32::consts::TAU) * 72.0).ceil().max(2.0) as usize;
    let pts = (0..=n).map(|i| {
        let a = a0 + sweep * i as f32 / n as f32;
        c + vec2(a.cos(), a.sin()) * r
    });
    p.add(egui::Shape::line(pts.collect(), st));
}

/// Arrow icon drawn with lines (no font glyph needed).
pub(crate) fn draw_arrow(p: &egui::Painter, c: Pos2, left: bool, color: Color32) {
    let s = if left { -1.0 } else { 1.0 };
    let st = Stroke::new(2.5, color);
    p.line_segment([pos2(c.x - 9.0 * s, c.y), pos2(c.x + 9.0 * s, c.y)], st);
    p.line_segment([pos2(c.x + 9.0 * s, c.y), pos2(c.x + 2.0 * s, c.y - 7.0)], st);
    p.line_segment([pos2(c.x + 9.0 * s, c.y), pos2(c.x + 2.0 * s, c.y + 7.0)], st);
}

/// Gear icon drawn with shapes: ring with eight teeth.
pub(crate) fn draw_gear(p: &egui::Painter, c: Pos2, color: Color32) {
    let z = if phone_ui() { 1.2 } else { 1.0 };
    for k in 0..8 {
        let a = k as f32 * std::f32::consts::TAU / 8.0;
        let d = vec2(a.cos(), a.sin());
        p.line_segment([c + d * (5.5 * z), c + d * (9.0 * z)], Stroke::new(3.2 * z, color));
    }
    p.circle_stroke(c, 5.5 * z, Stroke::new(2.2 * z, color));
}

/// Icons are drawn, not taken from a font: the phone's fonts lack ✕, ↶ and the like.
#[derive(Clone, Copy)]
pub(crate) enum Icon {
    Trash,
    Undo,
    Back,
    Bookmark(bool), // filled when set
    Note,
    Pause,
    Play,
    Up,
    Down,
    Close,
    Right,
    Plus,
    Star,
    Check,
}

pub(crate) fn draw_icon(p: &egui::Painter, c: Pos2, icon: Icon, color: Color32, z: f32) {
    let st = Stroke::new(1.8 * z, color);
    let at = |x: f32, y: f32| c + vec2(x, y) * z;
    match icon {
        Icon::Trash => {
            p.line_segment([at(-7.5, -5.0), at(7.5, -5.0)], st);
            p.line_segment([at(-2.5, -7.5), at(2.5, -7.5)], st);
            p.line_segment([at(-2.5, -7.5), at(-2.5, -5.0)], st);
            p.line_segment([at(2.5, -7.5), at(2.5, -5.0)], st);
            let body = vec![at(-5.5, -5.0), at(-4.5, 8.0), at(4.5, 8.0), at(5.5, -5.0)];
            p.add(egui::Shape::line(body, st));
            p.line_segment([at(-1.6, -1.5), at(-1.4, 5.0)], st);
            p.line_segment([at(1.6, -1.5), at(1.4, 5.0)], st);
        }
        Icon::Undo => {
            // an arc over the top from right to left, arrowhead at the left end pointing down
            let (o, r) = (at(0.5, 2.0), 6.5 * z);
            let pts: Vec<Pos2> = (0..=16)
                .map(|k| {
                    let a = 0.35 - (std::f32::consts::PI + 0.35) * k as f32 / 16.0;
                    o + vec2(a.cos(), a.sin()) * r
                })
                .collect();
            p.add(egui::Shape::line(pts, st));
            let tip = o + vec2(-r, 0.0) + vec2(0.0, 1.5) * z;
            p.line_segment([tip, tip + vec2(-3.8, -3.8) * z], st);
            p.line_segment([tip, tip + vec2(3.6, -3.6) * z], st);
        }
        Icon::Back => {
            p.line_segment([at(-7.0, 0.0), at(7.0, 0.0)], st);
            p.line_segment([at(-7.0, 0.0), at(-2.0, -5.0)], st);
            p.line_segment([at(-7.0, 0.0), at(-2.0, 5.0)], st);
        }
        Icon::Note => {
            // a pencil
            p.line_segment([at(-6.0, 6.0), at(5.0, -5.0)], Stroke::new(3.2 * z, color));
            p.line_segment([at(-7.5, 7.5), at(-5.5, 5.5)], st);
            p.line_segment([at(-8.0, 8.5), at(8.0, 8.5)], Stroke::new(1.2 * z, color));
        }
        Icon::Bookmark(on) => {
            let pts = vec![at(-5.5, -8.0), at(5.5, -8.0), at(5.5, 8.0), at(0.0, 3.5), at(-5.5, 8.0)];
            if on {
                p.add(egui::Shape::convex_polygon(pts[..4].to_vec(), color, Stroke::NONE));
                p.add(egui::Shape::convex_polygon(vec![pts[0], pts[3], pts[4]], color, Stroke::NONE));
            }
            p.add(egui::Shape::closed_line(pts, st));
        }
        Icon::Pause => {
            let w = 2.6 * z;
            let h = 12.0 * z;
            p.rect_filled(Rect::from_center_size(at(-3.2, 0.0), vec2(w, h)), 1.0 * z, color);
            p.rect_filled(Rect::from_center_size(at(3.2, 0.0), vec2(w, h)), 1.0 * z, color);
        }
        Icon::Play => {
            let pts = vec![at(-4.5, -6.5), at(6.5, 0.0), at(-4.5, 6.5)];
            p.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        }
        Icon::Up => {
            p.line_segment([at(-5.5, 2.5), at(0.0, -3.5)], st);
            p.line_segment([at(0.0, -3.5), at(5.5, 2.5)], st);
        }
        Icon::Down => {
            p.line_segment([at(-5.5, -2.5), at(0.0, 3.5)], st);
            p.line_segment([at(0.0, 3.5), at(5.5, -2.5)], st);
        }
        Icon::Close => {
            p.line_segment([at(-5.0, -5.0), at(5.0, 5.0)], st);
            p.line_segment([at(5.0, -5.0), at(-5.0, 5.0)], st);
        }
        Icon::Right => {
            p.line_segment([at(-2.5, -5.0), at(3.0, 0.0)], st);
            p.line_segment([at(3.0, 0.0), at(-2.5, 5.0)], st);
        }
        Icon::Plus => {
            p.line_segment([at(-5.5, 0.0), at(5.5, 0.0)], st);
            p.line_segment([at(0.0, -5.5), at(0.0, 5.5)], st);
        }
        Icon::Star => {
            // 5-pointed star drawn as vector triangles (never depends on font glyphs)
            let (ro, ri) = (6.5 * z, 2.7 * z);
            let mut pts = Vec::with_capacity(10);
            for i in 0..10 {
                let a = -std::f32::consts::FRAC_PI_2 + i as f32 * std::f32::consts::PI / 5.0;
                let r = if i % 2 == 0 { ro } else { ri };
                pts.push(c + vec2(a.cos(), a.sin()) * r);
            }
            for i in 0..5 {
                let tip = pts[i * 2];
                let prev = pts[(i * 2 + 9) % 10];
                let next = pts[(i * 2 + 1) % 10];
                p.add(egui::Shape::convex_polygon(vec![c, prev, tip, next], color, Stroke::NONE));
            }
        }
        Icon::Check => {
            p.line_segment([at(-5.2, 0.5), at(-1.5, 4.5)], st);
            p.line_segment([at(-1.5, 4.5), at(5.5, -4.5)], st);
        }
    }
}

/// A round button with a drawn icon and optional text after it.
pub(crate) fn icon_button(ui: &mut egui::Ui, icon: Icon, text: &str, font: FontId, color: Color32) -> egui::Response {
    // as large as the touch target around it (the phone's ⚙ screens: 48 dp, phone_widgets)
    let z = (ui.spacing().interact_size.y / 32.0).max(1.0);
    let g = (!text.is_empty()).then(|| ui.painter().layout_no_wrap(text.to_owned(), font, color));
    let w = 32.0 * z + g.as_ref().map_or(0.0, |g| g.size().x + 8.0 * z);
    let (r, resp) = ui.allocate_exact_size(vec2(w, 32.0 * z), Sense::click());
    let p = ui.painter();
    if resp.hovered() || resp.is_pointer_button_down_on() {
        p.rect_filled(r, 16.0 * z, LINE);
    }
    draw_icon(p, pos2(r.left() + 16.0 * z, r.center().y), icon, color, z);
    if let Some(g) = g {
        let y = r.center().y - g.size().y / 2.0;
        p.galley(pos2(r.left() + 32.0 * z, y), g, color);
    }
    resp
}

pub(crate) fn fmt(font_id: FontId, color: Color32) -> TextFormat {
    TextFormat { font_id, color, ..Default::default() }
}

/// The start of a card's markdown as plain text, `n` characters at most.
pub(crate) fn preview(md: &str, n: usize) -> String {
    let flat: String = md.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !matches!(c, '#' | '*' | '_' | '`' | '>' | '|')).collect();
    let words: Vec<&str> = flat.split(' ').filter(|w| !w.is_empty()).collect();
    let mut out = String::new();
    for w in words {
        if out.chars().count() + w.chars().count() > n {
            out.push('…');
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

pub(crate) fn one_line(text: &str, font: FontId, color: Color32, max_w: f32) -> LayoutJob {
    let mut job = LayoutJob::single_section(text.to_owned(), fmt(font, color));
    job.wrap = TextWrapping { max_width: max_w, max_rows: 1, break_anywhere: true, overflow_character: Some('…') };
    job
}

/// Formats an integer with thin-space thousands separators (`18 611`).
pub(crate) fn fmt_num(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, c) in s.chars().enumerate() {
        let left = s.len() - i;
        if i > 0 && left % 3 == 0 {
            out.push('\u{2009}');
        }
        out.push(c);
    }
    out
}

/// Uppercase muted section header in ⚙.
pub(crate) fn section_label(ui: &mut egui::Ui, text: &str, sans: &FontFamily) {
    ui.label(
        egui::RichText::new(text)
            .font(FontId::new(fs(11.0), sans.clone()))
            .color(MUTE)
            .extra_letter_spacing(1.0),
    );
}

/// Grouped settings section: open top/bottom hairlines instead of a closed rounded box.
pub(crate) fn section_card<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let pad_x = k(2.0).round() as i8;
    let pad_y = k(4.0).round() as i8;
    let resp = egui::Frame::new()
        .fill(Color32::TRANSPARENT)
        .stroke(Stroke::NONE)
        .inner_margin(egui::Margin::symmetric(pad_x, pad_y))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = k(2.0);
            add_contents(ui)
        });
    let r = resp.response.rect;
    let st = Stroke::new(1.0, LINE);
    ui.painter().line_segment([pos2(r.left(), r.top()), pos2(r.right(), r.top())], st);
    ui.painter().line_segment([pos2(r.left(), r.bottom()), pos2(r.right(), r.bottom())], st);
    resp.inner
}

/// Subtle 1px horizontal divider inside a `section_card`.
pub(crate) fn hairline(ui: &mut egui::Ui) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, k(1.0)), Sense::hover());
    let inset = k(8.0);
    if r.width() > inset * 2.0 {
        let y = r.center().y;
        ui.painter().line_segment([pos2(r.left() + inset, y), pos2(r.right() - inset, y)], Stroke::new(1.0, LINE.gamma_multiply(0.85)));
    }
}

/// Full-width clickable navigation row inside a `section_card`: left title, right value + chevron.
pub(crate) fn nav_row(
    ui: &mut egui::Ui,
    sans: &FontFamily,
    title: &str,
    value: &str,
    accent_val: bool,
    enabled: bool,
) -> egui::Response {
    let h = if phone_ui() { 48.0 * dp() } else { 34.0 };
    let w = ui.available_width();
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(vec2(w, h), sense);
    let p = ui.painter();
    if enabled && (resp.hovered() || resp.is_pointer_button_down_on()) {
        p.rect_filled(r, CornerRadius::same(k(7.0).round() as u8), LINE.gamma_multiply(0.65));
    }
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let pad = k(8.0);
    let chev_w = k(14.0);
    let chev_c = pos2(r.right() - pad - chev_w * 0.35, r.center().y);
    let col_title = if enabled { FG } else { MUTE };
    let col_val = if !enabled {
        MUTE.gamma_multiply(0.6)
    } else if accent_val {
        ACC
    } else {
        MUTE
    };
    draw_icon(p, chev_c, Icon::Right, MUTE.gamma_multiply(if enabled { 0.85 } else { 0.4 }), 0.72 * k(1.0));

    let mut right_edge = chev_c.x - k(9.0);
    if !value.is_empty() {
        let vg = p.layout_no_wrap(value.to_owned(), FontId::new(fs(12.5), sans.clone()), col_val);
        let vx = right_edge - vg.size().x;
        let vy = r.center().y - vg.size().y * 0.5;
        p.galley(pos2(vx, vy), vg.clone(), col_val);
        right_edge = vx - k(8.0);
    }
    let title_max_w = (right_edge - (r.left() + pad)).max(k(60.0));
    let tg = p.layout_job(one_line(title, FontId::new(fs(14.0), sans.clone()), col_title, title_max_w));
    p.galley(pos2(r.left() + pad, r.center().y - tg.size().y * 0.5), tg, col_title);
    resp
}

/// Full-width clickable toggle-switch row inside a `section_card`. Returns true if toggled.
pub(crate) fn toggle_row(
    ui: &mut egui::Ui,
    sans: &FontFamily,
    title: &str,
    on: &mut bool,
    subtitle: Option<&str>,
    badge: Option<&str>,
) -> egui::Response {
    let pad = k(8.0);
    let sw_w = if phone_ui() { 42.0 * dp() } else { 36.0 };
    let sw_h = if phone_ui() { 24.0 * dp() } else { 20.0 };
    let w = ui.available_width();
    let text_max_w = (w - pad * 2.0 - sw_w - k(12.0)).max(k(80.0));

    let p_fonts = ui.painter();
    let title_g = p_fonts.layout_job(one_line(title, FontId::new(fs(14.0), sans.clone()), FG, text_max_w));
    let badge_g = badge.map(|b| p_fonts.layout_no_wrap(b.to_owned(), FontId::new(fs(12.0), sans.clone()), MUTE));
    let sub_g = subtitle.map(|s| {
        p_fonts.layout(s.to_owned(), FontId::new(fs(11.8), sans.clone()), MUTE, text_max_w)
    });

    let min_h = if phone_ui() { 48.0 * dp() } else { 34.0 };
    let content_h = title_g.size().y + sub_g.as_ref().map_or(0.0, |g| g.size().y + k(2.0)) + k(14.0);
    let h = min_h.max(content_h);

    let (r, mut resp) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let p = ui.painter();
    if resp.hovered() || resp.is_pointer_button_down_on() {
        p.rect_filled(r, CornerRadius::same(k(7.0).round() as u8), LINE.gamma_multiply(0.65));
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }

    // Text block on the left
    let block_h = title_g.size().y + sub_g.as_ref().map_or(0.0, |g| g.size().y + k(2.0));
    let ty = r.center().y - block_h * 0.5;
    let tx = r.left() + pad;
    p.galley(pos2(tx, ty), title_g.clone(), FG);
    if let Some(bg) = badge_g {
        let bx = tx + title_g.size().x + k(6.0);
        if bx + bg.size().x < r.right() - pad - sw_w - k(8.0) {
            p.galley(pos2(bx, ty + (title_g.size().y - bg.size().y) * 0.5), bg, MUTE);
        }
    }
    if let Some(sg) = sub_g {
        p.galley(pos2(tx, ty + title_g.size().y + k(2.0)), sg, MUTE);
    }

    // Toggle switch pill on the right
    let sw_rect = Rect::from_center_size(pos2(r.right() - pad - sw_w * 0.5, r.center().y), vec2(sw_w, sw_h));
    let sw_r = sw_h * 0.5;
    let track_col = if *on { ACC } else { LINE };
    p.rect_filled(sw_rect, sw_r, track_col);
    if !*on {
        p.rect_stroke(sw_rect, sw_r, Stroke::new(1.0, MUTE.gamma_multiply(0.45)), StrokeKind::Inside);
    }
    let knob_r = sw_h * 0.36;
    let knob_x = if *on { sw_rect.right() - sw_r } else { sw_rect.left() + sw_r };
    let knob_col = if *on { BG } else { FG.gamma_multiply(0.85) };
    p.circle_filled(pos2(knob_x, sw_rect.center().y), knob_r, knob_col);
    resp
}

/// Open-geometry action control: diagonal corner brackets for primary/active actions,
/// clean bottom hairline for secondary actions — no closed rectangular boxes.
pub(crate) fn pill_button(
    ui: &mut egui::Ui,
    sans: &FontFamily,
    icon: Option<Icon>,
    text: &str,
    accent: bool,
    enabled: bool,
) -> egui::Response {
    let font = FontId::new(fs(12.6), sans.clone());
    let fg = if !enabled {
        MUTE.gamma_multiply(0.5)
    } else if accent {
        ACC
    } else {
        FG.gamma_multiply(0.88)
    };
    let g = ui.painter().layout_no_wrap(text.to_owned(), font, fg);
    let pad_x = if phone_ui() { 11.0 * dp() } else { 9.0 };
    let icon_w = if icon.is_some() { k(15.0) } else { 0.0 };
    let h = if phone_ui() { 44.0 * dp() } else { 28.0 };
    let w = pad_x * 2.0 + icon_w + g.size().x;
    let sense = if enabled { Sense::click() } else { Sense::hover() };
    let (r, resp) = ui.allocate_exact_size(vec2(w, h), sense);
    let p = ui.painter();
    let hovered = enabled && (resp.hovered() || resp.is_pointer_button_down_on());
    if hovered {
        p.rect_filled(r, 0.0, Color32::from_white_alpha(14));
    }
    if accent {
        let br = r.shrink2(vec2(0.0, k(4.0)));
        let st = Stroke::new(1.2, ACC.gamma_multiply(if enabled { if hovered { 1.0 } else { 0.85 } } else { 0.3 }));
        draw_diag_corners(p, br, k(6.0), st);
    } else {
        let y = r.bottom() - k(4.0);
        let col = if hovered { FG.gamma_multiply(0.75) } else { LINE.gamma_multiply(1.4) };
        p.line_segment([pos2(r.left() + pad_x * 0.6, y), pos2(r.right() - pad_x * 0.6, y)], Stroke::new(1.0, col));
    }
    if enabled && resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let mut x = r.left() + pad_x;
    if let Some(ic) = icon {
        draw_icon(p, pos2(x + k(4.0), r.center().y), ic, fg, 0.72 * k(1.0));
        x += icon_w;
    }
    p.galley(pos2(x, r.center().y - g.size().y * 0.5), g, fg);
    resp
}

/// Open baseline tab / segmented selector: bottom rule + subtle vertical dividers + bold underline on active.
pub(crate) fn segmented_control(
    ui: &mut egui::Ui,
    sans: &FontFamily,
    sans_bold: &FontFamily,
    items: &[(usize, &str)],
    selected: Option<usize>,
) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let mut picked = None;
    let pad_x = k(2.0);
    let total_w = ui.available_width();
    let avail = (total_w - pad_x * 2.0).max(k(100.0));
    let h = if phone_ui() { 42.0 * dp() } else { 30.0 };

    // Single-row equal-width open tab bar when <= 3 items and text fits reasonably
    let single_row = items.len() <= 3
        && items.iter().all(|(_, name)| {
            let g = ui.painter().layout_no_wrap((*name).to_owned(), FontId::new(fs(13.0), sans_bold.clone()), FG);
            g.size().x + k(4.0) <= avail / items.len() as f32
        });

    if single_row {
        let (row_r, _) = ui.allocate_exact_size(vec2(total_w, h), Sense::hover());
        let outer = Rect::from_min_size(pos2(row_r.left() + pad_x, row_r.top()), vec2(avail, h));
        let p = ui.painter();
        // Single open bottom baseline
        p.line_segment([pos2(outer.left(), outer.bottom()), pos2(outer.right(), outer.bottom())], Stroke::new(1.0, LINE));
        let seg_w = outer.width() / items.len() as f32;
        for (idx, &(id, name)) in items.iter().enumerate() {
            let sr = Rect::from_min_size(pos2(outer.left() + idx as f32 * seg_w, outer.top()), vec2(seg_w, outer.height()));
            let resp = ui.interact(sr, ui.scope_id().with(("seg", id)), Sense::click());
            let on = selected == Some(id);
            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if idx > 0 {
                // Short vertical tick between tabs
                let ty0 = outer.center().y - outer.height() * 0.24;
                let ty1 = outer.center().y + outer.height() * 0.24;
                p.line_segment([pos2(sr.left(), ty0), pos2(sr.left(), ty1)], Stroke::new(1.0, LINE));
            }
            if on {
                // Crisp 2px white underline on the baseline
                let inset = k(8.0).min(sr.width() * 0.15);
                p.line_segment(
                    [pos2(sr.left() + inset, outer.bottom() - 0.5), pos2(sr.right() - inset, outer.bottom() - 0.5)],
                    Stroke::new(2.0, ACC),
                );
            } else if resp.hovered() || resp.is_pointer_button_down_on() {
                p.rect_filled(sr, 0.0, Color32::from_white_alpha(10));
            }
            let (fam, col) = if on { (sans_bold.clone(), ACC) } else { (sans.clone(), MUTE) };
            let g = p.layout_job(one_line(name, FontId::new(fs(13.0), fam), col, (sr.width() - k(8.0)).max(k(20.0))));
            p.galley(pos2(sr.center().x - g.size().x * 0.5, sr.center().y - g.size().y * 0.5), g, col);
            if resp.clicked() && !on {
                picked = Some(id);
            }
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(k(6.0), k(6.0));
            for &(id, name) in items {
                let on = selected == Some(id);
                let resp = pill_button(ui, if on { sans_bold } else { sans }, None, name, on, true);
                if resp.clicked() && !on {
                    picked = Some(id);
                }
            }
        });
    }
    picked
}

pub(crate) fn visuals() -> egui::Visuals {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = CARD;
    v.extreme_bg_color = CODE;
    v.override_text_color = None;
    v.selection.bg_fill = ACC.gamma_multiply(0.28);
    v.selection.stroke = Stroke::new(1.0, ACC);
    v.hyperlink_color = ACC;
    v.widgets.inactive.bg_fill = LINE;
    v.widgets.inactive.weak_bg_fill = LINE;
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x28, 0x28, 0x28);
    v.widgets.active.bg_fill = ACC;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0, FG);
    v.widgets.inactive.fg_stroke = Stroke::new(1.0, FG);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0, HOOK);
    v.widgets.active.fg_stroke = Stroke::new(1.0, BG);
    v
}
