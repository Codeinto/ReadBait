//! Book covers: image cover detection, background thumbnail loading, and
//! typographic title-page fallback for sources without a cover image.

use crate::data::Source;
use crate::fonts::Fam;
use crate::{ACC, FG, LINE, MUTE};
use eframe::egui::{self, Align2, Color32, FontId, Rect, Stroke, TextureHandle, pos2, vec2};
use image::imageops::FilterType;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};

/// Max thumbnail dimension in pixels (keeps GPU memory small for big libraries).
const THUMB_MAX: u32 = 280;
/// Minimum file size in bytes to count as a real cover (skips 200-byte ornaments).
const MIN_IMG_BYTES: u64 = 1500;

/// Metadata extracted from a source's head for the title-page fallback.
#[derive(Clone, Debug)]
pub(crate) struct TitleInfo {
    pub(crate) format: String,
    pub(crate) subtitle: String,
    pub(crate) tint: Color32,
}

enum Entry {
    Loading(TitleInfo),
    Image { tex: TextureHandle, aspect: f32 },
    Title(TitleInfo),
}

struct Job {
    key: String,
    text_file: PathBuf,
    img_dir: PathBuf,
    kind: String,
    title: String,
}

struct Loaded {
    key: String,
    info: TitleInfo,
    rgba: Option<(usize, usize, Vec<u8>)>,
}

/// Shared cover texture cache (owned by `App`, used by the feed avatar, book menu, and library).
pub(crate) struct Covers {
    entries: HashMap<String, Entry>,
    queued: HashSet<String>,
    tx: Option<Sender<Job>>,
    rx: Receiver<Loaded>,
}

impl Covers {
    pub(crate) fn new() -> Self {
        let (job_tx, job_rx) = channel::<Job>();
        let (res_tx, res_rx) = channel::<Loaded>();
        std::thread::spawn(move || {
            while let Ok(job) = job_rx.recv() {
                let res = load_one(&job);
                if res_tx.send(res).is_err() {
                    break;
                }
            }
        });
        Self { entries: HashMap::new(), queued: HashSet::new(), tx: Some(job_tx), rx: res_rx }
    }

    /// Clears cached entries when the library is replaced (keeps worker thread alive).
    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.queued.clear();
    }

    /// Pulls finished background loads into egui textures.
    pub(crate) fn poll(&mut self, ctx: &egui::Context) {
        let mut any = false;
        while let Ok(res) = self.rx.try_recv() {
            any = true;
            self.queued.remove(&res.key);
            match res.rgba {
                Some((w, h, bytes)) => {
                    let img = egui::ColorImage::from_rgba_unmultiplied([w, h], &bytes);
                    let tex = ctx.load_texture(format!("cover-{}", res.key), img, egui::TextureOptions::LINEAR);
                    let aspect = w as f32 / h.max(1) as f32;
                    self.entries.insert(res.key, Entry::Image { tex, aspect });
                }
                None => {
                    self.entries.insert(res.key, Entry::Title(res.info));
                }
            }
        }
        if any {
            ctx.request_repaint();
        } else if !self.queued.is_empty() {
            ctx.request_repaint_after(std::time::Duration::from_millis(60));
        }
    }

    /// Ensures a cover load is queued for `src`.
    fn ensure(&mut self, src: &Source) {
        if self.entries.contains_key(&src.name) {
            return;
        }
        let info = quick_title_info(&src.name, &src.kind);
        self.entries.insert(src.name.clone(), Entry::Loading(info));
        if self.queued.insert(src.name.clone())
            && let Some(tx) = &self.tx
        {
            let _ = tx.send(Job {
                key: src.name.clone(),
                text_file: PathBuf::from(&src.text_file),
                img_dir: PathBuf::from(&src.img_dir),
                kind: src.kind.clone(),
                title: src.title.clone(),
            });
        }
    }

    /// Draws the book's cover (image if found, otherwise a typographic title page) into `rect`.
    pub(crate) fn draw(
        &mut self,
        painter: &egui::Painter,
        rect: Rect,
        src: &Source,
        fam: &Fam,
        rounding: f32,
        mini: bool,
    ) {
        self.ensure(src);
        let entry = self.entries.get(&src.name);
        match entry {
            Some(Entry::Image { tex, aspect, .. }) => {
                draw_image_cover(painter, rect, tex, *aspect, rounding);
            }
            Some(Entry::Title(info)) | Some(Entry::Loading(info)) => {
                draw_title_page(painter, rect, &src.title, info, fam, rounding, mini);
            }
            None => {
                let info = quick_title_info(&src.name, &src.kind);
                draw_title_page(painter, rect, &src.title, &info, fam, rounding, mini);
            }
        }
    }
}

/// Draws a texture into `rect` with aspect-fill (cover) cropping and rounded corners.
fn draw_image_cover(painter: &egui::Painter, rect: Rect, tex: &TextureHandle, img_aspect: f32, rounding: f32) {
    let rect_aspect = rect.width() / rect.height().max(1.0);
    let uv = if img_aspect > rect_aspect {
        // wider image: crop left/right
        let keep = (rect_aspect / img_aspect).clamp(0.1, 1.0);
        let pad = (1.0 - keep) * 0.5;
        Rect::from_min_max(pos2(pad, 0.0), pos2(1.0 - pad, 1.0))
    } else {
        // taller image: keep top slightly biased (book titles live near the top)
        let keep = (img_aspect / rect_aspect).clamp(0.1, 1.0);
        let pad = (1.0 - keep) * 0.35;
        Rect::from_min_max(pos2(0.0, pad), pos2(1.0, (pad + keep).min(1.0)))
    };
    let mut mesh = egui::Mesh::with_texture(tex.id());
    mesh.add_rect_with_uv(rect, uv, Color32::WHITE);
    // Open 4-corner brackets instead of a closed box around cover image
    painter.rect_filled(rect, 0.0, Color32::from_rgb(0x10, 0x10, 0x10));
    painter.add(egui::Shape::mesh(mesh));
    crate::draw_corners(painter, rect, (rect.width() * 0.12).clamp(4.0, 10.0), Stroke::new(1.0, LINE.gamma_multiply(1.5)));
}

/// Typographic title page (титульная страница) for books without a cover image.
fn draw_title_page(
    painter: &egui::Painter,
    rect: Rect,
    title: &str,
    info: &TitleInfo,
    fam: &Fam,
    _rounding: f32,
    mini: bool,
) {
    // Neutral monochrome dark paper background
    painter.rect_filled(rect, 0.0, info.tint);
    // Subtle book spine line on the left edge
    let spine_w = (rect.width() * 0.07).clamp(2.5, 8.0);
    painter.line_segment(
        [pos2(rect.left() + spine_w, rect.top() + 3.0), pos2(rect.left() + spine_w, rect.bottom() - 3.0)],
        Stroke::new(0.8, Color32::from_white_alpha(20)),
    );

    if mini || rect.width() < 76.0 {
        // Mini avatar / compact list thumbnail: crisp monogram + open corner brackets
        let pad = (rect.width() * 0.16).max(3.0);
        let inner = rect.shrink2(vec2(pad, pad));
        let ch = title_monogram(title);
        let fsz = (rect.height() * 0.42).clamp(11.0, 20.0);
        painter.text(
            pos2(inner.center().x + spine_w * 0.25, inner.center().y),
            Align2::CENTER_CENTER,
            ch,
            FontId::new(fsz, fam.serif_bold.clone()),
            FG.gamma_multiply(0.92),
        );
        crate::draw_corners(painter, rect, (rect.width() * 0.22).clamp(4.0, 8.0), Stroke::new(1.0, MUTE.gamma_multiply(0.8)));
        return;
    }

    // Full title page layout with open corner brackets (no closed box)
    let inset = (rect.width() * 0.09).clamp(6.0, 14.0);
    let inner = Rect::from_min_max(
        pos2(rect.left() + spine_w + inset * 0.7, rect.top() + inset),
        pos2(rect.right() - inset, rect.bottom() - inset),
    );
    crate::draw_corners(painter, rect, (rect.width() * 0.10).clamp(6.0, 11.0), Stroke::new(1.0, LINE.gamma_multiply(1.6)));

    let text_w = (inner.width() - 12.0).max(20.0);
    let cx = inner.center().x;

    // Top format label (EPUB / PDF / TXT / CODE...)
    if !info.format.is_empty() {
        let f_sz = (rect.width() * 0.068).clamp(8.5, 11.0);
        painter.text(
            pos2(cx, inner.top() + f_sz + 4.0),
            Align2::CENTER_CENTER,
            &info.format,
            FontId::new(f_sz, fam.sans.clone()),
            ACC.gamma_multiply(0.8),
        );
    }

    // Main title in serif bold, cleanly capped to 3 rows (never sliced mid-line)
    let title_sz = (rect.width() * 0.095).clamp(11.0, 16.5);
    let mut tjob = egui::text::LayoutJob {
        wrap: egui::text::TextWrapping {
            max_width: text_w,
            max_rows: 3,
            break_anywhere: false,
            overflow_character: Some('…'),
        },
        halign: egui::Align::Center,
        ..Default::default()
    };
    tjob.append(
        title,
        0.0,
        egui::TextFormat { font_id: FontId::new(title_sz, fam.serif_bold.clone()), color: FG, ..Default::default() },
    );
    let title_g = painter.layout_job(tjob);
    let ty = inner.top() + inner.height() * 0.22;
    painter.galley(pos2(cx, ty), title_g.clone(), FG);

    // Ornamental divider under title
    let rule_y = (ty + title_g.size().y + 10.0).min(inner.bottom() - inner.height() * 0.28);
    let half = (text_w * 0.24).clamp(10.0, 28.0);
    painter.line_segment(
        [pos2(cx - half, rule_y), pos2(cx + half, rule_y)],
        Stroke::new(1.0, ACC.gamma_multiply(0.55)),
    );

    // Subtitle / first line snippet below the rule, cleanly capped to 3 rows
    if !info.subtitle.is_empty() && inner.bottom() - rule_y > 26.0 {
        let sub_sz = (rect.width() * 0.070).clamp(9.0, 11.5);
        let mut sjob = egui::text::LayoutJob {
            wrap: egui::text::TextWrapping {
                max_width: text_w,
                max_rows: 3,
                break_anywhere: false,
                overflow_character: Some('…'),
            },
            halign: egui::Align::Center,
            ..Default::default()
        };
        sjob.append(
            &info.subtitle,
            0.0,
            egui::TextFormat { font_id: FontId::new(sub_sz, fam.serif.clone()), color: MUTE, ..Default::default() },
        );
        let sub_g = painter.layout_job(sjob);
        let sy = rule_y + 8.0;
        painter.galley(pos2(cx, sy), sub_g, MUTE);
    }
}

fn title_monogram(title: &str) -> String {
    let words: Vec<&str> = title.split_whitespace().filter(|w| w.chars().any(char::is_alphanumeric)).collect();
    match words.as_slice() {
        [] => "·".into(),
        [a] => a.chars().filter(|c| c.is_alphanumeric()).take(2).collect::<String>().to_uppercase(),
        [a, b, ..] => {
            let c1 = a.chars().find(|c| c.is_alphanumeric());
            let c2 = b.chars().find(|c| c.is_alphanumeric());
            let mut s = String::new();
            if let Some(c) = c1 {
                s.push(c);
            }
            if let Some(c) = c2 {
                s.push(c);
            }
            s.to_uppercase()
        }
    }
}

/// Deterministic strict monochrome charcoal tone for a book's title page.
fn book_tint(name: &str) -> Color32 {
    let h = blake3::hash(name.as_bytes());
    let b = h.as_bytes();
    const PALETTE: [Color32; 5] = [
        Color32::from_rgb(0x0d, 0x0d, 0x0d),
        Color32::from_rgb(0x10, 0x10, 0x10),
        Color32::from_rgb(0x13, 0x13, 0x13),
        Color32::from_rgb(0x16, 0x16, 0x16),
        Color32::from_rgb(0x19, 0x19, 0x19),
    ];
    PALETTE[(b[0] as usize) % PALETTE.len()]
}

fn quick_title_info(name: &str, kind: &str) -> TitleInfo {
    let format = if kind == "code" {
        "CODE".into()
    } else if let Some(prefix) = name.split('_').next() {
        match prefix {
            "epub" => "EPUB".into(),
            "pdf" => "PDF".into(),
            "fb2" => "FB2".into(),
            "docx" => "DOCX".into(),
            "html" => "HTML".into(),
            "txt" => "TXT".into(),
            "md" => "MD".into(),
            "scan" => "SCAN".into(),
            _ => String::new(),
        }
    } else {
        String::new()
    };
    TitleInfo { format, subtitle: String::new(), tint: book_tint(name) }
}

/// Worker: reads the head of `text.md` + `meta.json`, checks for a leading cover image,
/// decodes and downscales it if valid, and prepares `TitleInfo`.
fn load_one(job: &Job) -> Loaded {
    let head = read_head(&job.text_file, 2048);
    let mut info = quick_title_info(&job.key, &job.kind);

    // Format from meta.json input extension if available
    if let Some(dir) = job.text_file.parent()
        && let Ok(meta) = fs::read_to_string(dir.join("meta.json"))
        && let Ok(v) = serde_json::from_str::<serde_json::Value>(&meta)
        && let Some(inp) = v.get("input").and_then(|x| x.as_str())
        && let Some(ext) = Path::new(inp).extension().and_then(|s| s.to_str())
    {
        info.format = ext.to_uppercase();
    }

    info.subtitle = extract_subtitle(&head, &job.title);

    let rgba = find_leading_cover_id(&head)
        .and_then(|id| resolve_image_path(&job.img_dir, &id))
        .and_then(|p| decode_cover(&p));

    Loaded { key: job.key.clone(), info, rgba }
}

/// Reads up to `max_bytes` from `path` as valid UTF-8.
fn read_head(path: &Path, max_bytes: usize) -> String {
    let Ok(mut f) = fs::File::open(path) else { return String::new() };
    let mut buf = vec![0u8; max_bytes];
    let n = f.read(&mut buf).unwrap_or(0);
    buf.truncate(n);
    while !buf.is_empty() && std::str::from_utf8(&buf).is_err() {
        buf.pop();
    }
    String::from_utf8(buf).unwrap_or_default()
}

/// Looks for `{{img:ID}}` near the very start of `text.md` (before substantial prose).
fn find_leading_cover_id(head: &str) -> Option<String> {
    let mut prose_chars = 0usize;
    let rest = head;
    if let Some(a) = rest.find("{{img:") {
        let before = &rest[..a];
        prose_chars += before.chars().filter(|c| c.is_alphanumeric()).count();
        if prose_chars > 180 {
            return None;
        }
        let after = &rest[a + 6..];
        if let Some(b) = after.find("}}") {
            let id = after[..b].trim();
            if !id.is_empty() && id.len() <= 32 {
                return Some(id.to_string());
            }
        }
    }
    None
}

fn resolve_image_path(img_dir: &Path, id: &str) -> Option<PathBuf> {
    let prefix = format!("{id}.");
    let rd = fs::read_dir(img_dir).ok()?;
    for entry in rd.flatten() {
        let fname = entry.file_name();
        let s = fname.to_string_lossy();
        if s.starts_with(&prefix) {
            return Some(entry.path());
        }
    }
    None
}

fn decode_cover(path: &Path) -> Option<(usize, usize, Vec<u8>)> {
    let meta = fs::metadata(path).ok()?;
    if meta.len() < MIN_IMG_BYTES {
        return None;
    }
    let img = image::open(path).ok()?;
    let (w, h) = (img.width(), img.height());
    if w < 64 || h < 64 {
        return None;
    }
    let aspect = w as f32 / h as f32;
    if !(0.35..=2.2).contains(&aspect) {
        return None;
    }
    let resized = if w > THUMB_MAX || h > THUMB_MAX {
        img.resize(THUMB_MAX, THUMB_MAX, FilterType::Triangle)
    } else {
        img
    };
    let rgba = resized.to_rgba8();
    let (rw, rh) = (rgba.width() as usize, rgba.height() as usize);
    Some((rw, rh, rgba.into_raw()))
}

/// Extracts a clean subtitle / first meaningful line from the start of `text.md`
/// (skipping image tags, HTML tags, boilerplate, and lines identical to `title`).
fn extract_subtitle(head: &str, title: &str) -> String {
    let title_low = title.to_lowercase();
    for raw in head.lines() {
        let l = raw.trim();
        if l.is_empty()
            || l.starts_with("{{img:")
            || l.starts_with('<')
            || l.starts_with("![")
            || l.starts_with("---")
            || l.starts_with("***")
            || l.starts_with("___")
        {
            continue;
        }
        let clean: String = l
            .trim_start_matches('#')
            .trim()
            .chars()
            .filter(|c| !c.is_control() && *c != '\u{feff}' && !matches!(c, '*' | '_' | '`' | '[' | ']' | '>'))
            .collect();
        let clean = clean.split_whitespace().collect::<Vec<_>>().join(" ");
        if clean.chars().count() < 4 {
            continue;
        }
        let low = clean.to_lowercase();
        if low == title_low || title_low.contains(&low) || low.contains("project gutenberg") || low.contains("imprint") {
            continue;
        }
        return clean.chars().take(72).collect();
    }
    String::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn leading_cover_detection() {
        assert_eq!(find_leading_cover_id("{{img:000001}}\n\n## Imprint"), Some("000001".into()));
        assert_eq!(find_leading_cover_id("# Title\n\n{{img:000001}}"), Some("000001".into()));
        let long_prose = "word ".repeat(60) + "{{img:000001}}";
        assert_eq!(find_leading_cover_id(&long_prose), None);
    }

    #[test]
    fn monogram() {
        assert_eq!(title_monogram("Meditations"), "ME");
        assert_eq!(title_monogram("Wealth of Nations"), "WO");
        assert_eq!(title_monogram("Остров Сахалин"), "ОС");
    }
}
