//! Output contract: <out>/text.md, <out>/images/000001.png ..., <out>/meta.json
use anyhow::Result;
use std::path::{Path, PathBuf};

pub struct Out {
    pub dir: PathBuf,
    pub n_images: usize,
    pub missing_images: Vec<String>,
    pub notes: Vec<String>,
    pub formats: std::collections::BTreeMap<String, usize>,
}

impl Out {
    pub fn new(dir: &Path) -> Result<Self> {
        std::fs::create_dir_all(dir.join("images"))?;
        Ok(Out { dir: dir.to_path_buf(), n_images: 0, missing_images: vec![], notes: vec![], formats: Default::default() })
    }
    fn next(&mut self) -> (String, PathBuf) {
        self.n_images += 1;
        let id = format!("{:06}", self.n_images);
        let p = self.dir.join("images").join(format!("{id}.png"));
        (id, p)
    }
    /// Save already-decoded RGBA/RGB/Luma image; returns the placeholder token line.
    pub fn save_dyn(&mut self, img: &image::DynamicImage) -> Result<String> {
        use image::ImageEncoder;
        let (id, p) = self.next();
        // fast deflate: pixels are identical, files ~10-30% larger, encoding several times faster
        let f = std::io::BufWriter::new(std::fs::File::create(&p)?);
        let enc = image::codecs::png::PngEncoder::new_with_quality(
            f,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        );
        let img = match img {
            image::DynamicImage::ImageLuma8(_) | image::DynamicImage::ImageLumaA8(_) | image::DynamicImage::ImageRgb8(_) | image::DynamicImage::ImageRgba8(_) => std::borrow::Cow::Borrowed(img),
            other => std::borrow::Cow::Owned(image::DynamicImage::ImageRgba8(other.to_rgba8())),
        };
        enc.write_image(img.as_bytes(), img.width(), img.height(), img.color().into())?;
        *self.formats.entry("png".into()).or_default() += 1;
        Ok(token(&id))
    }
    /// Reserve the next id (file written later, e.g. by a parallel encoder); returns (token, path).
    pub fn reserve(&mut self, ext: &str) -> (String, PathBuf) {
        let (id, p) = self.next();
        *self.formats.entry(ext.into()).or_default() += 1;
        (token(&id), p.with_extension(ext))
    }
    /// Write a decoded image to a reserved path (same encoder as `save_dyn`).
    pub fn write_dyn_at(img: &image::DynamicImage, p: &Path) -> Result<()> {
        use image::ImageEncoder;
        let f = std::io::BufWriter::new(std::fs::File::create(p)?);
        let enc = image::codecs::png::PngEncoder::new_with_quality(
            f,
            image::codecs::png::CompressionType::Fast,
            image::codecs::png::FilterType::Adaptive,
        );
        let img = match img {
            image::DynamicImage::ImageLuma8(_) | image::DynamicImage::ImageLumaA8(_) | image::DynamicImage::ImageRgb8(_) | image::DynamicImage::ImageRgba8(_) => std::borrow::Cow::Borrowed(img),
            other => std::borrow::Cow::Owned(image::DynamicImage::ImageRgba8(other.to_rgba8())),
        };
        enc.write_image(img.as_bytes(), img.width(), img.height(), img.color().into())?;
        Ok(())
    }
    /// Reuse an already written image file for a new id (same picture drawn again).
    pub fn copy_file(&mut self, src: &Path) -> Result<String> {
        let ext = src.extension().and_then(|e| e.to_str()).unwrap_or("png").to_string();
        let (id, p) = self.next();
        let p = p.with_extension(&ext);
        if std::fs::hard_link(src, &p).is_err() {
            std::fs::copy(src, &p)?;
        }
        *self.formats.entry(ext).or_default() += 1;
        Ok(token(&id))
    }
    /// Save already-encoded image bytes untouched (JPEG / JPEG2000 streams from a PDF).
    pub fn save_raw(&mut self, bytes: &[u8], ext: &str) -> Result<String> {
        let (id, p) = self.next();
        std::fs::write(p.with_extension(ext), bytes)?;
        *self.formats.entry(ext.into()).or_default() += 1;
        Ok(token(&id))
    }
    /// Save encoded bytes (png/jpeg/gif/webp/...) re-encoding to PNG; svg kept as-is next to it.
    pub fn save_bytes(&mut self, bytes: &[u8], hint: &str) -> Result<String> {
        match image::load_from_memory(bytes) {
            Ok(img) => self.save_dyn(&img),
            Err(e) => {
                // keep the raw bytes so nothing is lost (e.g. SVG); token still sequential
                let (id, p) = self.next();
                let ext = hint.rsplit('.').next().unwrap_or("bin").to_lowercase();
                std::fs::write(p.with_extension(&ext), bytes)?;
                self.notes.push(format!("{id}: kept raw .{ext} ({e})"));
                Ok(token(&id))
            }
        }
    }
    /// Placeholder for an image we could not obtain (remote URL etc.).
    pub fn missing(&mut self, src: &str) -> String {
        let (id, _) = self.next();
        self.missing_images.push(format!("{id}\t{src}"));
        token(&id)
    }
    pub fn finish(&self, text: &str, meta: serde_json::Value) -> Result<()> {
        std::fs::write(self.dir.join("text.md"), text)?;
        let mut m = meta;
        m["images"] = self.n_images.into();
        m["missing_images"] = serde_json::json!(self.missing_images);
        m["notes"] = serde_json::json!(self.notes);
        m["image_formats"] = serde_json::json!(self.formats);
        std::fs::write(self.dir.join("meta.json"), serde_json::to_string_pretty(&m)?)?;
        Ok(())
    }
}

pub fn token(id: &str) -> String {
    format!("{{{{img:{id}}}}}")
}
