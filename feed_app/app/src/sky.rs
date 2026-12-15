//! The sky behind a collection card's constellation: raster, made once per card
//! at the size it is shown, kept as PNG layers in `data/collection/sky/`.
//!
//! Quiet by design (the background must not pull the eye):
//! - every tier: far and mid background stars, blurred;
//! - Rare and up: a nebula — gaussian mask × fractal noise, strongly blurred;
//!   its hue from the book (8 hues), its size from the card's bytes, its
//!   raggedness (noise octaves) from how badly the text compresses (zlib);
//! - Epic and up: a Milky Way band × noise, with a dust lane and sparse small stars.
//! Edges fade out, except on a Legendary (full-art) card.
//! Layers are separate so a Legendary card can shift them with the tilt (parallax):
//! far, Milky Way, nebula, mid — back to front, see `Layer::shift`.
//! Blur: image's `fast_blur`; compression: flate2 (as rb_topic's graphs).

use crate::collection::Tier;
use crate::constel::Rng;
use image::{Rgb32FImage, RgbaImage};
use std::path::Path;

/// Card width the numbers below are tuned for (px).
const REF_W: f32 = 750.0;

pub struct Spec {
    pub w: u32, // the art area, px
    pub h: u32,
    pub tier: Tier,
    pub seed: u64,
    pub book: u64,    // hash of the book: the nebula's hue
    pub bytes: usize, // the card's size: the nebula's size
    pub ratio: f32,   // zlib size / text size: the nebula's raggedness
}

impl Spec {
    fn s(&self) -> f32 {
        self.w as f32 / REF_W
    }
    /// Room around the art for the parallax shift (Legendary only).
    pub fn margin(&self) -> u32 {
        if self.tier == Tier::Legendary { (120.0 * self.s()).ceil() as u32 } else { 0 }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Far,
    Milky,
    Nebula,
    Mid,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Far => "far",
            Kind::Milky => "milky",
            Kind::Nebula => "nebula",
            Kind::Mid => "mid",
        }
    }
    /// Parallax shift at full tilt, px at a 750 px wide card.
    pub fn shift(self) -> f32 {
        match self {
            Kind::Far => 112.0,
            Kind::Milky => 88.0,
            Kind::Nebula => 58.0,
            Kind::Mid => 28.0,
        }
    }
}

pub struct Layer {
    pub kind: Kind,
    pub img: RgbaImage, // (w + 2·margin) × (h + 2·margin), unmultiplied
}

/// How well the text compresses (zlib size / size).
pub fn ratio(text: &str) -> f32 {
    use std::io::Write;
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
    let _ = e.write_all(text.as_bytes());
    let n = e.finish().map_or(text.len(), |v| v.len());
    n as f32 / text.len().max(1) as f32
}

/// The layers for `s`, from `dir` when made before (same size), else made and saved there.
pub fn cached(dir: &Path, key: &str, s: &Spec) -> Vec<Layer> {
    let kinds = kinds(s.tier);
    let m = s.margin();
    let (w, h) = (s.w + 2 * m, s.h + 2 * m);
    let path = |k: Kind| dir.join(format!("{key}-{}x{}-{}.png", s.w, s.h, k.name()));
    let loaded: Option<Vec<Layer>> = kinds
        .iter()
        .map(|&k| {
            let img = image::open(path(k)).ok()?.to_rgba8();
            (img.width() == w && img.height() == h).then_some(Layer { kind: k, img })
        })
        .collect();
    if let Some(v) = loaded {
        return v;
    }
    let v = make(s);
    let _ = std::fs::create_dir_all(dir);
    for l in &v {
        let tmp = path(l.kind).with_extension("tmp.png");
        if l.img.save(&tmp).is_ok() {
            let _ = std::fs::rename(&tmp, path(l.kind));
        }
    }
    v
}

fn kinds(t: Tier) -> Vec<Kind> {
    let mut v = vec![Kind::Far];
    if t >= Tier::Epic {
        v.push(Kind::Milky);
    }
    if t >= Tier::Rare {
        v.push(Kind::Nebula);
    }
    v.push(Kind::Mid);
    v
}

const TEMP: [u32; 7] = [0x9bb0ff, 0xaabfff, 0xcad7ff, 0xf2f4ff, 0xfff4ea, 0xffe2b8, 0xffcc8a];
const NEBULA: [u32; 8] = [0xc0587a, 0x4f8fb8, 0x5aa88a, 0xc08a4a, 0x8a6ac0, 0xb8584a, 0x4aa0a8, 0xa0a050];

pub fn rgb(c: u32) -> [f32; 3] {
    [((c >> 16) & 255) as f32 / 255.0, ((c >> 8) & 255) as f32 / 255.0, (c & 255) as f32 / 255.0]
}

/// Value noise on a lattice hashed from `seed`, smooth; 0..1.
fn noise(seed: u64, x: f32, y: f32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let (fx, fy) = (x - xi, y - yi);
    let h = |i: f32, j: f32| {
        let mut z = seed ^ ((i as i64 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)) ^ ((j as i64 as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f));
        z = (z ^ (z >> 31)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z ^= z >> 29;
        (z >> 40) as f32 / (1u64 << 24) as f32
    };
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (a, b, c, d) = (h(xi, yi), h(xi + 1.0, yi), h(xi, yi + 1.0), h(xi + 1.0, yi + 1.0));
    let (u, v) = (s(fx), s(fy));
    a + (b - a) * u + (c - a) * v + (a - b - c + d) * u * v
}

fn fbm(seed: u64, x: f32, y: f32, oct: u32) -> f32 {
    let (mut sum, mut amp, mut f, mut norm) = (0.0, 1.0, 1.0, 0.0);
    for o in 0..oct {
        sum += amp * noise(seed.wrapping_add(o as u64 * 7919), x * f, y * f);
        norm += amp;
        amp *= 0.5;
        f *= 2.0;
    }
    sum / norm
}

fn add(img: &mut Rgb32FImage, x: f32, y: f32, c: [f32; 3], k: f32) {
    let (xi, yi) = (x as i64, y as i64);
    if xi < 0 || yi < 0 || xi >= img.width() as i64 || yi >= img.height() as i64 {
        return;
    }
    let p = img.get_pixel_mut(xi as u32, yi as u32);
    for i in 0..3 {
        p.0[i] += c[i] * k;
    }
}

fn stars(img: &mut Rgb32FImage, rng: &mut Rng, n: usize, bright: (f32, f32), size: f32) {
    let (w, h) = (img.width() as f32, img.height() as f32);
    for _ in 0..n {
        let (x, y) = (rng.f() * w, rng.f() * h);
        let b = bright.0 + (bright.1 - bright.0) * rng.f().powi(3);
        let c = rgb(TEMP[(rng.next() % TEMP.len() as u64) as usize]);
        // a soft dot `size` px across
        let r = (size / 2.0).max(0.5);
        let ri = r.ceil() as i32;
        for dy in -ri..=ri {
            for dx in -ri..=ri {
                let d2 = (dx * dx + dy * dy) as f32;
                let k = (-d2 / (r * r)).exp();
                add(img, x + dx as f32, y + dy as f32, c, b * k);
            }
        }
    }
}

fn blur(img: Rgb32FImage, sigma: f32) -> Rgb32FImage {
    if sigma < 0.3 { img } else { image::imageops::fast_blur(&img, sigma) }
}

/// Light on black → unmultiplied RGBA (alpha = the brightest channel), edges faded.
fn to_rgba(img: &Rgb32FImage, fade: Option<(u32, u32)>) -> RgbaImage {
    let (w, h) = img.dimensions();
    RgbaImage::from_fn(w, h, |x, y| {
        let p = img.get_pixel(x, y).0;
        let mut a = p[0].max(p[1]).max(p[2]).min(1.0);
        if let Some(m) = fade {
            // the art area is the image without the margin `m.0`; fade over `m.1` px inside it
            let (fx, fy) = ((x as f32 - m.0 as f32).min((w - m.0) as f32 - x as f32), (y as f32 - m.0 as f32).min((h - m.0) as f32 - y as f32));
            let t = (fx.min(fy) / m.1 as f32).clamp(0.0, 1.0);
            a *= t * t * (3.0 - 2.0 * t);
        }
        if a <= 0.0 {
            return image::Rgba([0, 0, 0, 0]);
        }
        let mx = p[0].max(p[1]).max(p[2]).max(1e-6);
        let c = |v: f32| ((v / mx).clamp(0.0, 1.0) * 255.0) as u8;
        image::Rgba([c(p[0]), c(p[1]), c(p[2]), (a * 255.0) as u8])
    })
}

pub fn make(s: &Spec) -> Vec<Layer> {
    let m = s.margin();
    let (w, h) = (s.w + 2 * m, s.h + 2 * m);
    let sc = s.s();
    let area = (w * h) as f32 / (REF_W * REF_W * 1.4);
    let fade = (s.tier != Tier::Legendary).then_some((m, (0.18 * s.w.min(s.h) as f32) as u32));
    let mut out = Vec::new();
    for k in kinds(s.tier) {
        let mut rng = Rng::new(s.seed ^ (k as u64 + 1).wrapping_mul(0x2545_f491_4f6c_dd1d));
        let mut img = Rgb32FImage::new(w, h);
        let img = match k {
            Kind::Far => {
                stars(&mut img, &mut rng, (120.0 * area) as usize, (0.15, 0.5), 1.2 * sc);
                blur(img, 0.9 * sc)
            }
            Kind::Mid => {
                stars(&mut img, &mut rng, (30.0 * area) as usize, (0.35, 0.85), 1.8 * sc);
                blur(img, 0.6 * sc)
            }
            Kind::Milky => milky(img, s, &mut rng, area, sc),
            Kind::Nebula => nebula(img, s, &mut rng, sc),
        };
        out.push(Layer { kind: k, img: to_rgba(&img, fade) });
    }
    out
}

fn milky(mut img: Rgb32FImage, _s: &Spec, rng: &mut Rng, area: f32, sc: f32) -> Rgb32FImage {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let ang = (25.0 + 40.0 * rng.f()).to_radians() * if rng.f() < 0.5 { 1.0 } else { -1.0 };
    let (nx, ny) = (-ang.sin(), ang.cos()); // the band's normal
    let (cx, cy) = (w * (0.35 + 0.3 * rng.f()), h * (0.35 + 0.3 * rng.f()));
    let diag = (w * w + h * h).sqrt();
    let width = 0.16;
    let seed = rng.next();
    let warm = [1.0, 0.95, 0.88];
    let profile = |x: f32, y: f32| {
        let d = ((x - cx) * nx + (y - cy) * ny) / diag;
        (d, (-(d / width).powi(2)).exp())
    };
    for y in 0..img.height() {
        for x in 0..img.width() {
            let (fx, fy) = (x as f32, y as f32);
            let (d, p) = profile(fx, fy);
            if p < 0.01 {
                continue;
            }
            let n = fbm(seed, fx / w * 4.0, fy / w * 4.0, 5);
            let lane = 1.0 - 0.75 * (-((d - 0.015) / (width * 0.22)).powi(2)).exp() * fbm(seed ^ 1, fx / w * 7.0, fy / w * 7.0, 3);
            let g = 0.18 * p * (0.35 + 0.9 * n) * lane;
            let px = img.get_pixel_mut(x, y);
            for i in 0..3 {
                px.0[i] += warm[i] * g;
            }
        }
    }
    let mut img = blur(img, 3.0 * sc);
    // sparse small stars, more where the band is
    let n = (1400.0 * area) as usize;
    let mut placed = 0;
    let mut tries = 0;
    while placed < n && tries < n * 20 {
        tries += 1;
        let (x, y) = (rng.f() * w, rng.f() * h);
        if rng.f() > profile(x, y).1 {
            continue;
        }
        let c = rgb(TEMP[(rng.next() % TEMP.len() as u64) as usize]);
        add(&mut img, x, y, c, 0.12 + 0.3 * rng.f().powi(2));
        placed += 1;
    }
    img
}

fn nebula(mut img: Rgb32FImage, s: &Spec, rng: &mut Rng, sc: f32) -> Rgb32FImage {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let hue = rgb(NEBULA[(s.book % NEBULA.len() as u64) as usize]);
    let hue2 = rgb(NEBULA[((s.book / 8 + 3) % NEBULA.len() as u64) as usize]);
    let (cx, cy) = (w * (0.3 + 0.4 * rng.f()), h * (0.3 + 0.4 * rng.f()));
    let size = (s.bytes as f32 / 3000.0).clamp(0.0, 1.0);
    let sigma = w.min(h) * (0.16 + 0.22 * size);
    let oct = (3.0 + ((s.ratio - 0.3) / 0.4).clamp(0.0, 1.0) * 4.0).round() as u32;
    let seed = rng.next();
    for y in 0..img.height() {
        for x in 0..img.width() {
            let (fx, fy) = (x as f32, y as f32);
            let d2 = ((fx - cx).powi(2) + (fy - cy).powi(2)) / (2.0 * sigma * sigma);
            let mask = (-d2).exp();
            if mask < 0.005 {
                continue;
            }
            let n = fbm(seed, fx / w * 3.0, fy / w * 3.0, oct);
            let v = 0.38 * mask * (n * 1.6 - 0.35).max(0.0).powf(1.5);
            let mix = fbm(seed ^ 2, fx / w * 2.0, fy / w * 2.0, 2);
            let px = img.get_pixel_mut(x, y);
            for i in 0..3 {
                px.0[i] += v * (hue[i] * (1.0 - mix * 0.5) + hue2[i] * mix * 0.5);
            }
        }
    }
    blur(img, 9.0 * sc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_sky_is_deterministic() {
        let s = Spec { w: 75, h: 60, tier: Tier::Legendary, seed: 5, book: 3, bytes: 900, ratio: 0.5 };
        let a = make(&s);
        let b = make(&s);
        assert_eq!(a.len(), 4);
        let m = s.margin();
        for (x, y) in a.iter().zip(&b) {
            assert_eq!(x.img.dimensions(), (75 + 2 * m, 60 + 2 * m));
            assert_eq!(x.img.as_raw(), y.img.as_raw());
        }
        let c = Spec { tier: Tier::Common, ..s };
        assert_eq!(make(&c).iter().map(|l| l.kind).collect::<Vec<_>>(), vec![Kind::Far, Kind::Mid]);
        assert!(ratio(&"abc ".repeat(200)) < ratio("Piety is what the gods love, and what they hate is impiety."));
    }
}
