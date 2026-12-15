//! A collection card drawn: everything crisp is vector (egui's painter); only the
//! sky behind the constellation is raster (sky.rs), as textures.
//!
//! The card is 750 × 1050 units, scaled to where it is drawn. Hairline frame in
//! the tier's colour (a Legendary: double); header: the title concept (serif, the
//! book's language) and the size; the art; the source; the quote (italic, ≤ 4
//! lines); footer: stars, links, bytes, «No.», the tier with its marks
//! (● ◆ ★ ★★ ✦✦✦, drawn as shapes). The interface is English, the book's text
//! stays in its language. A Legendary card is full-art: the sky fills the card,
//! the lower part darkened under the text.

use crate::collection::{Item, Tier};
use crate::constel::Constel;
use crate::sky::{Kind, rgb};
use eframe::egui::{self, Align2, Color32, FontFamily, FontId, Mesh, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, TextureHandle, Vec2, pos2, vec2};

pub const W: f32 = 750.0;
pub const H: f32 = 1050.0;

pub fn tier_color(t: Tier) -> Color32 {
    let c = match t {
        Tier::Common => 0xa7b0ab,
        Tier::Uncommon => 0x79b89a,
        Tier::Rare => 0x7fa8e0,
        Tier::Epic => 0xb98ae0,
        Tier::Legendary => 0xe8c060,
    };
    hex(c, 255)
}

fn hex(c: u32, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied((c >> 16) as u8, (c >> 8) as u8, c as u8, a)
}

fn white(a: f32) -> Color32 {
    Color32::from_white_alpha((a * 255.0) as u8)
}

/// The largest card that fits in `avail`.
pub fn fit(avail: Vec2) -> Vec2 {
    let w = avail.x.min(avail.y * W / H);
    vec2(w, w * H / W)
}

/// Where the sky goes on a card at `r`.
pub fn art_rect(r: Rect, t: Tier) -> Rect {
    if t == Tier::Legendary {
        return r;
    }
    let u = r.width() / W;
    Rect::from_min_max(r.min + vec2(36.0, 120.0) * u, r.min + vec2(714.0, 640.0) * u)
}

/// Where the constellation goes.
fn star_rect(r: Rect, t: Tier) -> Rect {
    let u = r.width() / W;
    let a = if t == Tier::Legendary { Rect::from_min_max(r.min + vec2(36.0, 110.0) * u, r.min + vec2(714.0, 560.0) * u) } else { art_rect(r, t) };
    a.shrink2(vec2(a.width() * 0.12, a.height() * 0.13))
}

pub struct Fonts {
    pub serif: FontFamily,
    pub sans: FontFamily,
}

/// The sky's layers, uploaded: (kind, texture, margin in px of the texture).
pub struct Sky {
    pub layers: Vec<(Kind, TextureHandle)>,
    pub margin_px: f32,
}

/// The quote as plain text: markdown marks out, one line of words.
pub fn plain_quote(md: &str) -> String {
    let s: String = md.chars().filter(|c| !matches!(c, '*' | '_' | '#' | '>' | '`')).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// «0.7 KB», «764 B».
pub fn size_label(bytes: usize) -> String {
    if bytes < 1024 { format!("{bytes} B") } else { format!("{:.1} KB", bytes as f64 / 1024.0) }
}

/// The reveal of a card just collected, `t` seconds in: the sky comes up, the
/// stars light one by one from the outer ones in towards the title's star, which
/// lights last (each line drawn as its second star lights); then the main word
/// appears at that star and rises to the header, its label staying in the sky;
/// the rest of the card and the tier's frame come last.
pub struct Reveal {
    star: Vec<f32>, // when each star lights
    t1: f32,        // all stars lit
}

impl Reveal {
    pub fn new(con: &Constel) -> Reveal {
        let n = con.stars.len();
        let mut order = Vec::with_capacity(n);
        if n > 0 {
            let mut seen = vec![false; n];
            let mut q = std::collections::VecDeque::from([con.title.min(n - 1)]);
            seen[con.title.min(n - 1)] = true;
            while let Some(i) = q.pop_front() {
                order.push(i);
                for &(a, b) in &con.links {
                    let o = if a == i { b } else if b == i { a } else { continue };
                    if !seen[o] {
                        seen[o] = true;
                        q.push_back(o);
                    }
                }
            }
            order.extend((0..n).filter(|&i| !seen[i]));
            order.reverse(); // from the far stars in: the title's star last
        }
        let step = if n > 1 { (1.6 / n as f32).min(0.2) } else { 0.0 };
        let mut star = vec![0.0; n];
        for (k, &i) in order.iter().enumerate() {
            star[i] = 0.5 + k as f32 * step;
        }
        let t1 = star.iter().copied().fold(0.5, f32::max) + 0.4;
        Reveal { star, t1 }
    }
    /// The moments a sound goes with: ("star", t) per star in lighting order, then
    /// "word" (the main word appears), "rise" (it rises), "frame" (the tier shows).
    pub fn cues(&self) -> Vec<(&'static str, f32)> {
        let mut v: Vec<(&'static str, f32)> = self.star.iter().map(|&t| ("star", t)).collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1));
        v.extend([("word", self.t1), ("rise", self.t1 + 0.7), ("frame", self.frame_at())]);
        v
    }

    /// The stars in the order they light: (star, when).
    pub fn stars_in_order(&self) -> Vec<(usize, f32)> {
        let mut v: Vec<(usize, f32)> = self.star.iter().copied().enumerate().collect();
        v.sort_by(|a, b| a.1.total_cmp(&b.1));
        v
    }

    /// When the tier's frame flashes.
    pub fn frame_at(&self) -> f32 {
        self.t1 + 1.6
    }

    /// Seconds until the card stands complete.
    pub fn len(&self) -> f32 {
        self.t1 + 2.6
    }
}

fn ramp(t: f32, a: f32, b: f32) -> f32 {
    let x = ((t - a) / (b - a)).clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

pub fn draw(p: &Painter, r: Rect, item: &Item, con: &Constel, sky: Option<&Sky>, tilt: Vec2, f: &Fonts) {
    draw_at(p, r, item, con, sky, tilt, f, None);
}

/// The card; `reveal`: its reveal at that second (None: complete).
#[allow(clippy::too_many_arguments)]
pub fn draw_at(p: &Painter, r: Rect, item: &Item, con: &Constel, sky: Option<&Sky>, tilt: Vec2, f: &Fonts, reveal: Option<(&Reveal, f32)>) {
    let t = reveal.map_or(f32::INFINITY, |x| x.1);
    let t1 = reveal.map_or(0.0, |x| x.0.t1);
    let sky_a = ramp(t, 0.0, 0.7);
    let title_in = ramp(t, t1, t1 + 0.5);
    let title_up = ramp(t, t1 + 0.7, t1 + 1.5);
    let rest = ramp(t, t1 + 1.2, t1 + 2.0);
    let glow = if reveal.is_some() { (ramp(t, t1 + 1.6, t1 + 2.0) - ramp(t, t1 + 2.0, t1 + 2.6)).max(0.0) } else { 0.0 };
    let u = r.width() / W;
    let tc = tier_color(item.tier);
    let legend = item.tier == Tier::Legendary;
    let rad = 18.0 * u;
    p.rect_filled(r, rad, Color32::BLACK);
    // the sky
    let art = art_rect(r, item.tier);
    if let Some(s) = sky {
        let ppp = p.ctx().pixels_per_point();
        let m = s.margin_px / ppp;
        let mut clip = p.with_clip_rect(art.intersect(p.clip_rect()));
        clip.multiply_opacity(sky_a);
        for (k, tex) in &s.layers {
            let shift = if legend { tilt * k.shift() * u } else { Vec2::ZERO };
            let ir = art.expand(m).translate(shift);
            clip.image(tex.id(), ir, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    }
    if legend {
        // the lower part darkened under the text
        let (y0, y1) = (r.top() + r.height() * 0.48, r.top() + r.height() * 0.62);
        let dark = Color32::from_black_alpha((0.88 * 255.0) as u8);
        let mut mesh = Mesh::default();
        let quad = |m: &mut Mesh, a: Rect, top: Color32, bot: Color32| {
            let i = m.vertices.len() as u32;
            m.colored_vertex(a.left_top(), top);
            m.colored_vertex(a.right_top(), top);
            m.colored_vertex(a.right_bottom(), bot);
            m.colored_vertex(a.left_bottom(), bot);
            m.add_triangle(i, i + 1, i + 2);
            m.add_triangle(i, i + 2, i + 3);
        };
        quad(&mut mesh, Rect::from_x_y_ranges(r.x_range(), y0..=y1), Color32::TRANSPARENT, dark);
        quad(&mut mesh, Rect::from_x_y_ranges(r.x_range(), y1..=r.bottom()), dark, dark);
        p.add(Shape::mesh(mesh));
    }
    let sr = star_rect(r, item.tier);
    let lit = |i: usize| reveal.map_or(1.0, |(rv, t)| ramp(t, rv.star[i], rv.star[i] + 0.3));
    constellation(p, sr, item.tier, con, u, f, &lit, if reveal.is_some() { title_up } else { 1.0 });
    // frame: faint until the end of the reveal, then the tier's colour with a glow
    let fa = 0.25 + 0.75 * rest;
    if glow > 0.0 {
        for k in 1..=4 {
            p.rect_stroke(r.expand(k as f32 * 3.0 * u), rad + k as f32 * 3.0 * u, Stroke::new(3.0 * u, tc.gamma_multiply(glow * 0.18 / k as f32)), StrokeKind::Inside);
        }
    }
    p.rect_stroke(r, rad, Stroke::new(1.0 + glow * 1.5 * u, tc.gamma_multiply(fa)), StrokeKind::Inside);
    if legend {
        p.rect_stroke(r.shrink(9.0 * u), rad - 9.0 * u, Stroke::new(1.0, tc.gamma_multiply(0.7 * fa)), StrokeKind::Inside);
    }
    let main = p;
    let mut faded = p.clone();
    faded.multiply_opacity(rest);
    let p = &faded;
    let x0 = r.left() + 36.0 * u;
    let x1 = r.right() - 36.0 * u;
    let at = |y: f32| r.top() + y * u;
    let sep = |y: f32| {
        if !legend || y > 600.0 {
            p.line_segment([pos2(x0, at(y)), pos2(x1, at(y))], Stroke::new(1.0, tc.gamma_multiply(0.45)));
        }
    };
    // header (main word capitalized)
    let raw_title = con.stars.get(con.title).map_or_else(|| item.title.clone(), |s| s.word.clone());
    let title = {
        let mut chs = raw_title.chars();
        match chs.next() {
            Some(c) => c.to_uppercase().collect::<String>() + chs.as_str(),
            None => String::new(),
        }
    };
    let size = p.layout_no_wrap(size_label(item.bytes()), FontId::new(24.0 * u, f.sans.clone()), tc);
    let tw = x1 - x0 - size.size().x - 20.0 * u;
    // the main word: out of its star, then up into the header
    if title_in > 0.0 {
        let fs = 34.0 + 10.0 * title_up;
        let mut job = egui::text::LayoutJob::single_section(title, egui::TextFormat::simple(FontId::new(fs * u, f.serif.clone()), Color32::from_rgb(0xec, 0xef, 0xec).gamma_multiply(title_in)));
        job.wrap = egui::text::TextWrapping::truncate_at_width(tw.max(10.0));
        let tg = main.layout_job(job);
        let end = pos2(x0, at(66.0) - tg.size().y / 2.0);
        let start = con.stars.get(con.title).map_or(end, |s| pos2(sr.left() + s.x * sr.width() - tg.size().x / 2.0, sr.top() + s.y * sr.height() - tg.size().y - 18.0 * u));
        let k = title_up;
        let at_ = start + (end - start) * k + vec2(0.0, -8.0 * u * (1.0 - title_in));
        main.galley(at_, tg, Color32::WHITE);
    }
    p.galley(pos2(x1 - size.size().x, at(66.0) - size.size().y / 2.0), size, tc);
    sep(108.0);
    sep(652.0);
    // source
    let src = item.title.to_uppercase();
    let mut job = egui::text::LayoutJob::single_section(src, egui::TextFormat { font_id: FontId::new(20.0 * u, f.sans.clone()), color: white(0.55), extra_letter_spacing: 3.5 * u, ..Default::default() });
    job.wrap = egui::text::TextWrapping::truncate_at_width(x1 - x0);
    let sg = p.layout_job(job);
    p.galley(pos2(x0, at(676.0)), sg, Color32::WHITE);
    // the quote
    let q = plain_quote(item.quote_text());
    let mut job = egui::text::LayoutJob::single_section(
        q,
        egui::TextFormat { font_id: FontId::new(30.0 * u, f.serif.clone()), color: Color32::from_rgb(0xd8, 0xdd, 0xd9), italics: true, line_height: Some(42.0 * u), ..Default::default() },
    );
    job.wrap = egui::text::TextWrapping { max_width: x1 - x0, max_rows: 4, break_anywhere: false, overflow_character: Some('…') };
    let qg = p.layout_job(job);
    p.galley(pos2(x0, at(722.0)), qg, Color32::WHITE);
    sep(924.0);
    // footer
    let small = FontId::new(20.0 * u, f.sans.clone());
    let stats = format!("{} stars  {} links  {} bytes", con.stars.len(), con.links.len(), item.bytes());
    p.text(pos2(x0, at(956.0)), Align2::LEFT_CENTER, stats, small.clone(), white(0.5));
    p.text(pos2(x1, at(956.0)), Align2::RIGHT_CENTER, format!("No. {}", crate::collection::number(&item.text)), small.clone(), white(0.5));
    let mut job = egui::text::LayoutJob::single_section(item.tier.name().into(), egui::TextFormat { font_id: small, color: tc, extra_letter_spacing: 4.0 * u, ..Default::default() });
    job.wrap.max_width = f32::INFINITY;
    let ng = p.layout_job(job);
    let marks = marks_width(item.tier, u);
    let total = ng.size().x + 14.0 * u + marks;
    let nx = r.center().x - total / 2.0;
    let ny = at(1000.0);
    p.galley(pos2(nx, ny - ng.size().y / 2.0), ng.clone(), tc);
    tier_marks(p, pos2(nx + ng.size().x + 14.0 * u, ny), item.tier, u, tc);
}

fn marks_width(t: Tier, u: f32) -> f32 {
    let n = match t {
        Tier::Epic => 2.0,
        Tier::Legendary => 3.0,
        _ => 1.0,
    };
    n * 16.0 * u + (n - 1.0) * 6.0 * u
}

/// ● ◆ ★ ★★ ✦✦✦ as shapes, from `at` (left, vertical centre).
fn tier_marks(p: &Painter, at: Pos2, t: Tier, u: f32, c: Color32) {
    let s = 8.0 * u;
    let (n, kind) = match t {
        Tier::Common => (1, 0),
        Tier::Uncommon => (1, 1),
        Tier::Rare => (1, 2),
        Tier::Epic => (2, 2),
        Tier::Legendary => (3, 3),
    };
    for i in 0..n {
        let c0 = at + vec2(s + i as f32 * (16.0 + 6.0) * u, 0.0);
        let pts: Vec<Pos2> = match kind {
            0 => {
                p.circle_filled(c0, s * 0.62, c);
                continue;
            }
            1 => vec![c0 + vec2(0.0, -s), c0 + vec2(s * 0.75, 0.0), c0 + vec2(0.0, s), c0 + vec2(-s * 0.75, 0.0)],
            2 => star_pts(c0, s, s * 0.42, 5),
            _ => star_pts(c0, s, s * 0.28, 4),
        };
        if kind == 1 {
            p.add(Shape::convex_polygon(pts, c, Stroke::NONE));
            continue;
        }
        // a star is not convex: fill its points as triangles from the centre
        let mut mesh = Mesh::default();
        mesh.colored_vertex(c0, c);
        for q in &pts {
            mesh.colored_vertex(*q, c);
        }
        let m = pts.len() as u32;
        for k in 0..m {
            mesh.add_triangle(0, 1 + k, 1 + (k + 1) % m);
        }
        p.add(Shape::mesh(mesh));
    }
}

fn star_pts(c: Pos2, r_out: f32, r_in: f32, n: usize) -> Vec<Pos2> {
    (0..n * 2)
        .map(|i| {
            let a = std::f32::consts::PI * i as f32 / n as f32 - std::f32::consts::FRAC_PI_2;
            let r = if i % 2 == 0 { r_out } else { r_in };
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect()
}

fn word_hash(w: &str) -> u64 {
    let h = blake3::hash(w.as_bytes());
    u64::from_le_bytes(h.as_bytes()[..8].try_into().unwrap_or([0; 8]))
}

/// The star's colour: by its word, from star temperatures (a Legendary: towards gold).
fn star_color(w: &str, legend: bool) -> [f32; 3] {
    const TEMP: [u32; 7] = [0x9bb0ff, 0xaabfff, 0xcad7ff, 0xf2f4ff, 0xfff4ea, 0xffe2b8, 0xffcc8a];
    let mut c = rgb(TEMP[(word_hash(w) % 7) as usize]);
    if legend {
        let g = rgb(0xe8c060);
        for i in 0..3 {
            c[i] = c[i] * 0.55 + g[i] * 0.45;
        }
    }
    c
}

fn col(c: [f32; 3], a: f32) -> Color32 {
    Color32::from_rgba_unmultiplied((c[0] * 255.0) as u8, (c[1] * 255.0) as u8, (c[2] * 255.0) as u8, (a.clamp(0.0, 1.0) * 255.0) as u8)
}

/// A thin spike from `c` along `d` (both ways), fading out.
fn spike(p: &Painter, c: Pos2, d: Vec2, len: f32, w: f32, color: [f32; 3], a: f32) {
    let n = vec2(-d.y, d.x) * (w / 2.0);
    let mut m = Mesh::default();
    for s in [-1.0f32, 1.0] {
        let tip = c + d * len * s;
        let i = m.vertices.len() as u32;
        m.colored_vertex(c + n, col(color, a));
        m.colored_vertex(c - n, col(color, a));
        m.colored_vertex(tip, col(color, 0.0));
        m.add_triangle(i, i + 1, i + 2);
    }
    p.add(Shape::mesh(m));
}

/// `lit(i)`: how far star i has lit (0..1); `title_label`: how far the title star's own label shows (it
/// stays in the constellation once the word has risen to the header).
#[allow(clippy::too_many_arguments)]
fn constellation(p: &Painter, b: Rect, t: Tier, con: &Constel, u: f32, f: &Fonts, lit: &dyn Fn(usize) -> f32, title_label: f32) {
    if con.stars.is_empty() {
        return;
    }
    let legend = t == Tier::Legendary;
    let (fmin, fmax) = con.stars.iter().fold((u32::MAX, 0), |(a, z), s| (a.min(s.freq), z.max(s.freq)));
    let fn_ = |fq: u32| if fmax > fmin { (fq - fmin) as f32 / (fmax - fmin) as f32 } else { 0.5 };
    let pos: Vec<Pos2> = con.stars.iter().map(|s| pos2(b.left() + s.x * b.width(), b.top() + s.y * b.height())).collect();
    let rad: Vec<f32> = con.stars.iter().map(|s| (3.0 + 5.0 * fn_(s.freq)) * u).collect();
    // lines, stopping short of the stars
    let lc = if legend { hex(0xe8c878, (0.38 * 255.0) as u8) } else { white(0.22) };
    for &(a, c) in &con.links {
        let d = pos[c] - pos[a];
        let len = d.length();
        let (ga, gc) = (rad[a] * 1.8, rad[c] * 1.8);
        if len <= ga + gc {
            continue;
        }
        let dir = d / len;
        // drawn from the star lit first towards the other, as the other lights
        let (la, lb) = (lit(a), lit(c));
        let grow = la.min(lb);
        if grow <= 0.0 {
            continue;
        }
        let (s0, s1) = (pos[a] + dir * ga, pos[c] - dir * gc);
        let seg = if la >= lb { [s0, s0 + (s1 - s0) * grow] } else { [s1 + (s0 - s1) * grow, s1] };
        p.line_segment(seg, Stroke::new((1.2 * u).max(0.7), lc));
    }
    for (i, s) in con.stars.iter().enumerate() {
        let l = lit(i);
        if l <= 0.0 {
            continue;
        }
        let mut pp = p.clone();
        pp.multiply_opacity(l);
        let p = &pp;
        let (c, r) = (pos[i], rad[i] * (0.4 + 0.6 * l));
        let sc = star_color(&s.word, legend);
        // halo: concentric translucent circles
        for k in (1..=5).rev() {
            p.circle_filled(c, r * (1.0 + k as f32 * 0.85), col(sc, 0.045 * (6 - k) as f32 / 5.0 + 0.01));
        }
        let spikes = t >= Tier::Epic || (t >= Tier::Uncommon && s.label);
        if spikes {
            let len = r * 7.0;
            spike(p, c, vec2(1.0, 0.0), len, (1.1 * u).max(0.6), sc, 0.55);
            spike(p, c, vec2(0.0, 1.0), len, (1.1 * u).max(0.6), sc, 0.55);
        }
        p.circle_filled(c, r * 0.8, col(sc, 0.85));
        p.circle_filled(c, r * 0.5, Color32::WHITE);
        let la = if i == con.title { title_label } else { 1.0 };
        if (s.label || i == con.title) && la > 0.0 {
            let font = FontId::new(19.0 * u, f.sans.clone());
            let g = p.layout_no_wrap(s.word.clone(), font, white(0.55 * la));
            let off = r * 2.2 + 6.0 * u;
            let x = if c.x + off + g.size().x > b.right() + b.width() * 0.1 { c.x - off - g.size().x } else { c.x + off };
            p.galley(pos2(x, c.y - g.size().y / 2.0), g, white(0.55 * la));
        }
    }
}
