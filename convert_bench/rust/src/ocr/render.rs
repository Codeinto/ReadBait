//! Lean page rasterizer for scanned PDF (pdfium) and scanned DjVu (pure-Rust djvu-rs).
//! Streams one page at a time so peak memory stays small enough for mobile phones.

use super::PageImage;
use anyhow::{Context, Result, anyhow, bail};
use djvu_rs::{Document as DjVuDoc, Pixmap as DjVuPixmap};
use image::{DynamicImage, RgbImage, RgbaImage};
use std::path::Path;

const MAX_SIDE_PX: u32 = 3600;
const MIN_SIDE_PX: u32 = 300;

fn pdfium_lib() -> Result<&'static pdfium_render::prelude::Pdfium> {
    crate::pdf::pdfium_lib()
}

pub enum DocSource {
    Pdf {
        doc: pdfium_render::prelude::PdfDocument<'static>,
        pages: usize,
    },
    DjVu {
        doc: DjVuDoc,
        pages: usize,
    },
}

impl DocSource {
    pub fn open(path: &Path) -> Result<Self> {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        match ext.as_str() {
            "pdf" => {
                let pdfium = pdfium_lib()?;
                let doc = pdfium
                    .load_pdf_from_file(path, None)
                    .map_err(|e| anyhow!("open pdf {}: {e:?}", path.display()))?;
                let pages = doc.pages().len() as usize;
                Ok(DocSource::Pdf { doc, pages })
            }
            "djvu" | "djv" => {
                let doc = DjVuDoc::open(path)
                    .or_else(|_| DjVuDoc::open_dir(path))
                    .with_context(|| format!("open djvu {}", path.display()))?;
                let pages = doc.page_count();
                Ok(DocSource::DjVu { doc, pages })
            }
            other => bail!("unsupported format '.{other}' (expected pdf or djvu)"),
        }
    }

    pub fn page_count(&self) -> usize {
        match self {
            DocSource::Pdf { pages, .. } | DocSource::DjVu { pages, .. } => *pages,
        }
    }

    pub fn render_page(&self, pi: usize, dpi: u32) -> Result<PageImage> {
        match self {
            DocSource::Pdf { doc, .. } => render_pdf_page(doc, pi, dpi),
            DocSource::DjVu { doc, .. } => render_djvu_page(doc, pi, dpi),
        }
    }
}

fn render_pdf_page(
    doc: &pdfium_render::prelude::PdfDocument<'_>,
    pi: usize,
    dpi: u32,
) -> Result<PageImage> {
    use pdfium_render::prelude::*;
    let page = doc
        .pages()
        .get(pi as i32)
        .map_err(|e| anyhow!("pdf page {pi}: {e:?}"))?;
    let w_pt = page.width().value.max(1.0);
    let h_pt = page.height().value.max(1.0);
    let scale = dpi as f32 / 72.0;

    let mut tw = (w_pt * scale).round() as u32;
    let mut th = (h_pt * scale).round() as u32;
    let mut eff_dpi = dpi;
    let max_d = tw.max(th);
    if max_d > MAX_SIDE_PX {
        let k = MAX_SIDE_PX as f32 / max_d as f32;
        tw = (tw as f32 * k).round().max(1.0) as u32;
        th = (th as f32 * k).round().max(1.0) as u32;
        eff_dpi = (dpi as f32 * k).round().max(72.0) as u32;
    } else if max_d < MIN_SIDE_PX {
        let k = MIN_SIDE_PX as f32 / max_d.max(1) as f32;
        tw = (tw as f32 * k).round().max(1.0) as u32;
        th = (th as f32 * k).round().max(1.0) as u32;
        eff_dpi = (dpi as f32 * k).round().max(72.0) as u32;
    }

    let cfg = PdfRenderConfig::new()
        .set_target_width(tw as i32)
        .set_target_height(th as i32)
        .render_form_data(true)
        .render_annotations(true);
    let bmp = page
        .render_with_config(&cfg)
        .map_err(|e| anyhow!("render pdf page {pi}: {e:?}"))?;
    let dyn_img = bmp
        .as_image()
        .map_err(|e| anyhow!("bitmap to image on pdf page {pi}: {e:?}"))?;
    Ok(PageImage {
        page_index: pi,
        rgb: dyn_img.to_rgb8(),
        dpi: eff_dpi,
    })
}

fn render_djvu_page(doc: &DjVuDoc, pi: usize, dpi: u32) -> Result<PageImage> {
    let page = doc
        .page(pi)
        .map_err(|e| anyhow!("djvu page {pi}: {e}"))?;
    let native_dpi = page.dpi().max(72) as u32;
    let dw = page.display_width().max(1);
    let dh = page.display_height().max(1);

    let (pm, eff_dpi) = if (150..=320).contains(&native_dpi)
        && dw.max(dh) <= MAX_SIDE_PX
        && dw.max(dh) >= MIN_SIDE_PX
    {
        let pm = page.render().map_err(|e| anyhow!("djvu render page {pi}: {e}"))?;
        (pm, native_dpi)
    } else {
        let (mut tw, mut th) = page.size_at_dpi(dpi as f32);
        tw = tw.max(1);
        th = th.max(1);
        let mut eff = dpi;
        let max_d = tw.max(th);
        if max_d > MAX_SIDE_PX {
            let k = MAX_SIDE_PX as f32 / max_d as f32;
            tw = (tw as f32 * k).round().max(1.0) as u32;
            th = (th as f32 * k).round().max(1.0) as u32;
            eff = (dpi as f32 * k).round().max(72.0) as u32;
        }
        let pm = page
            .render_to_size(tw, th)
            .map_err(|e| anyhow!("djvu render_to_size page {pi}: {e}"))?;
        (pm, eff)
    };

    Ok(PageImage {
        page_index: pi,
        rgb: pixmap_to_rgb(pm)?,
        dpi: eff_dpi,
    })
}

fn pixmap_to_rgb(pm: DjVuPixmap) -> Result<RgbImage> {
    let rgba = RgbaImage::from_raw(pm.width, pm.height, pm.data)
        .ok_or_else(|| anyhow!("invalid djvu pixmap {}x{}", pm.width, pm.height))?;
    Ok(DynamicImage::ImageRgba8(rgba).to_rgb8())
}
