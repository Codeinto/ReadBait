//! Own PDF image path (replaces pdfium's per-image decode for the common cases).
//!
//! pdfium still finds the images, their order and their position; this module looks the
//! image XObject up by its raw stream bytes in a lopdf parse of the same file, decodes it
//! itself (Flate + PNG predictors, CCITT G3/G4, raw), keeps palettes and low bit depths as
//! they are, and writes the PNG directly (IHDR [+PLTE] + one zlib IDAT). Strips of one
//! picture are concatenated row-wise without expanding to RGB. Anything outside the
//! supported subset returns `None` and the caller falls back to pdfium.
use anyhow::{Result, anyhow, bail};
use lopdf::{Document, Object};
use std::collections::HashMap;
use std::io::Write;

#[derive(Clone, Debug, PartialEq)]
pub enum Cs {
    Gray,
    Rgb,
    /// palette as RGB triples (gray bases are replicated), padded to 2^bpc entries
    Indexed(Vec<[u8; 3]>),
}

#[derive(Clone, Debug)]
pub enum Codec {
    Raw,
    Flate { predictor: i64, colors: i64, bpc: i64, columns: i64 },
    Ccitt { k: i64, columns: u32, rows: u32, black_is_1: bool, byte_align: bool, eol: bool, eob: bool },
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub w: u32,
    pub h: u32,
    pub bpc: u8,
    pub cs: Cs,
    pub codec: Codec,
    /// stencil mask: pdfium hands it out as 8-bit gray; sample polarity checked in tests
    pub mask: bool,
}

impl Spec {
    fn ncomp(&self) -> usize {
        if self.cs == Cs::Rgb { 3 } else { 1 }
    }
    pub fn stride(&self) -> usize {
        (self.w as usize * self.ncomp() * self.bpc as usize).div_ceil(8)
    }
    /// strips can be stacked into one PNG without conversion
    pub fn compatible(&self, o: &Spec) -> bool {
        self.w == o.w && self.bpc == o.bpc && self.cs == o.cs && self.mask == o.mask
    }
}

pub static STAT_OK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static STAT_UNSUPPORTED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static STAT_NOTFOUND: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub static T_INDEX: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static T_META: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// CPU time (summed over threads) spent on pure pixel work: unpack / palette remap / RGB
pub static T_PIXEL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static N_PIXEL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static T_FALLBACK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static T_RAW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
pub static T_PAR: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

pub fn hash_bytes(b: &[u8]) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    b.hash(&mut h);
    h.finish()
}

/// raw-stream-hash -> decoding spec, for every image XObject the new path supports
pub struct ImgIndex {
    pub specs: HashMap<u64, Option<Spec>>,
    /// raw-byte hashes shared by XObjects with different dictionaries
    pub ambiguous: std::collections::HashSet<u64>,
}

impl ImgIndex {
    pub fn build(path: &std::path::Path) -> Result<Self> {
        let t = std::time::Instant::now();
        let doc = Document::load(path).map_err(|e| anyhow!("lopdf: {e}"))?;
        let mut specs = HashMap::new();
        let mut ambiguous = std::collections::HashSet::new();
        for obj in doc.objects.values() {
            let Object::Stream(s) = obj else { continue };
            if s.dict.get(b"Subtype").and_then(Object::as_name).ok() != Some(b"Image".as_slice()) {
                continue;
            }
            let sp = spec_of(&doc, &s.dict);
            if sp.is_none() && std::env::var("RB_DEBUG").is_ok() {
                let mut d = s.dict.clone();
                d.remove(b"Length");
                eprintln!("unsupported image: {}", format!("{d:?}").chars().take(300).collect::<String>());
            }
            // identical stream bytes can belong to XObjects with different dictionaries
            // (same indices, different palette): such keys are ambiguous -> pdfium decides
            match specs.entry(hash_bytes(&s.content)) {
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(sp);
                }
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    if format!("{:?}", e.get()) != format!("{sp:?}") {
                        ambiguous.insert(*e.key());
                        e.insert(None);
                    }
                }
            }
        }
        T_INDEX.fetch_add(t.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        Ok(ImgIndex { specs, ambiguous })
    }
    pub fn is_ambiguous(&self, raw: &[u8]) -> bool {
        self.ambiguous.contains(&hash_bytes(raw))
    }
    pub fn spec(&self, raw: &[u8]) -> Option<Spec> {
        use std::sync::atomic::Ordering::Relaxed;
        match self.specs.get(&hash_bytes(raw)) {
            None => {
                STAT_NOTFOUND.fetch_add(1, Relaxed);
                None
            }
            Some(None) => {
                STAT_UNSUPPORTED.fetch_add(1, Relaxed);
                None
            }
            Some(Some(s)) => {
                STAT_OK.fetch_add(1, Relaxed);
                Some(s.clone())
            }
        }
    }
}

fn deref<'a>(doc: &'a Document, o: &'a Object) -> &'a Object {
    doc.dereference(o).map(|x| x.1).unwrap_or(o)
}

fn int(doc: &Document, d: &lopdf::Dictionary, k: &[u8], default: i64) -> i64 {
    d.get(k).ok().map(|o| deref(doc, o)).and_then(|o| o.as_i64().ok()).unwrap_or(default)
}

fn spec_of(doc: &Document, d: &lopdf::Dictionary) -> Option<Spec> {
    // anything with masks, decode arrays or stencil semantics -> pdfium
    for k in [b"SMask".as_slice(), b"Mask", b"Decode", b"SMaskInData"] {
        if d.get(k).is_ok() {
            return None;
        }
    }
    // stencil masks (1-bit, no colour space): decoded like 1-bit gray
    let image_mask = d.get(b"ImageMask").ok().map(|o| deref(doc, o)).and_then(|o| o.as_bool().ok()).unwrap_or(false);
    let w = int(doc, d, b"Width", 0);
    let h = int(doc, d, b"Height", 0);
    if w <= 0 || h <= 0 {
        return None;
    }
    let filters: Vec<Vec<u8>> = match d.get(b"Filter").ok().map(|o| deref(doc, o)) {
        None => vec![],
        Some(Object::Name(n)) => vec![n.clone()],
        Some(Object::Array(a)) => a.iter().filter_map(|o| deref(doc, o).as_name().ok().map(|n| n.to_vec())).collect(),
        _ => return None,
    };
    let parms = d.get(b"DecodeParms").ok().map(|o| deref(doc, o)).and_then(|o| match o {
        Object::Dictionary(x) => Some(x.clone()),
        Object::Array(a) if a.len() == 1 => deref(doc, &a[0]).as_dict().ok().cloned(),
        _ => None,
    });
    let p = |k: &[u8], def: i64| parms.as_ref().map(|x| int(doc, x, k, def)).unwrap_or(def);
    let cs = if image_mask { Cs::Gray } else { colorspace(doc, d.get(b"ColorSpace").ok()?)? };
    let codec = match filters.iter().map(|f| f.as_slice()).collect::<Vec<_>>().as_slice() {
        [] => Codec::Raw,
        [b"FlateDecode"] => {
            let predictor = p(b"Predictor", 1);
            if predictor != 1 && predictor < 10 {
                return None; // TIFF predictor 2: not needed by the test set
            }
            Codec::Flate { predictor, colors: p(b"Colors", 1), bpc: p(b"BitsPerComponent", 8), columns: p(b"Columns", 1) }
        }
        [b"CCITTFaxDecode"] => Codec::Ccitt {
            k: p(b"K", 0),
            columns: p(b"Columns", 1728) as u32,
            rows: p(b"Rows", 0) as u32,
            black_is_1: parms.as_ref().and_then(|x| x.get(b"BlackIs1").ok()).and_then(|o| o.as_bool().ok()).unwrap_or(false),
            byte_align: parms.as_ref().and_then(|x| x.get(b"EncodedByteAlign").ok()).and_then(|o| o.as_bool().ok()).unwrap_or(false),
            eol: parms.as_ref().and_then(|x| x.get(b"EndOfLine").ok()).and_then(|o| o.as_bool().ok()).unwrap_or(false),
            eob: parms.as_ref().and_then(|x| x.get(b"EndOfBlock").ok()).and_then(|o| o.as_bool().ok()).unwrap_or(true),
        },
        _ => return None,
    };
    let bpc = match codec {
        Codec::Ccitt { .. } => 1,
        _ => int(doc, d, b"BitsPerComponent", 8),
    };
    if !matches!(bpc, 1 | 2 | 4 | 8) || (cs == Cs::Rgb && bpc != 8) {
        return None;
    }
    if matches!(codec, Codec::Ccitt { .. }) && cs != Cs::Gray {
        return None;
    }
    if image_mask && bpc != 1 {
        return None;
    }
    let cs = match cs {
        Cs::Indexed(mut pal) => {
            pal.resize(1 << bpc, [0, 0, 0]);
            Cs::Indexed(pal)
        }
        c => c,
    };
    Some(Spec { w: w as u32, h: h as u32, bpc: bpc as u8, cs, codec, mask: image_mask })
}

/// DeviceGray / DeviceRGB / ICCBased RGB / Indexed over those bases.
fn colorspace(doc: &Document, o: &Object) -> Option<Cs> {
    let o = deref(doc, o);
    match o {
        Object::Name(n) => match n.as_slice() {
            b"DeviceGray" | b"G" => Some(Cs::Gray),
            b"DeviceRGB" | b"RGB" => Some(Cs::Rgb),
            _ => None,
        },
        Object::Array(a) if !a.is_empty() => {
            let name = deref(doc, &a[0]).as_name().ok()?;
            match name {
                // pdfium colour-manages ICC-based spaces. RGB profiles here map 1:1 (verified
                // pixel-identical); gray profiles do not (palette 57 -> 31), so those stay on pdfium.
                b"ICCBased" => {
                    let s = deref(doc, a.get(1)?).as_stream().ok()?;
                    match int(doc, &s.dict, b"N", 0) {
                        3 => Some(Cs::Rgb),
                        _ => None,
                    }
                }
                b"Indexed" | b"I" => {
                    let base = colorspace(doc, a.get(1)?)?;
                    let hival = deref(doc, a.get(2)?).as_i64().ok()?;
                    let lookup: Vec<u8> = match deref(doc, a.get(3)?) {
                        Object::String(s, _) => s.clone(),
                        // lookup streams are tiny; decode with our own inflate (lopdf's
                        // decompressed_content() refused some of them and the raw bytes were used)
                        Object::Stream(st) => match st.dict.get(b"Filter").ok().map(|o| deref(doc, o)) {
                            None => st.content.clone(),
                            Some(Object::Name(n)) if n == b"FlateDecode" => inflate(&st.content).ok()?,
                            _ => return None,
                        },
                        _ => return None,
                    };
                    let n = (hival + 1).clamp(0, 256) as usize;
                    let pal: Vec<[u8; 3]> = match base {
                        Cs::Rgb => (0..n).map(|i| [lookup.get(3 * i).copied().unwrap_or(0), lookup.get(3 * i + 1).copied().unwrap_or(0), lookup.get(3 * i + 2).copied().unwrap_or(0)]).collect(),
                        Cs::Gray => (0..n).map(|i| {
                            let g = lookup.get(i).copied().unwrap_or(0);
                            [g, g, g]
                        }).collect(),
                        Cs::Indexed(_) => return None,
                    };
                    Some(Cs::Indexed(pal))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

// ------------------------------------------------------------------ decoding to unfiltered rows

fn inflate(data: &[u8]) -> Result<Vec<u8>> {
    let mut d = flate2::read::ZlibDecoder::new(data);
    let mut out = Vec::with_capacity(data.len() * 4);
    std::io::Read::read_to_end(&mut d, &mut out).map_err(|e| anyhow!("inflate: {e}"))?;
    Ok(out)
}

fn png_unpredict(data: &[u8], row_len: usize, bpp: usize, rows: usize) -> Result<Vec<u8>> {
    let mut out = vec![0u8; row_len * rows];
    let mut prev = vec![0u8; row_len];
    for r in 0..rows {
        let src = data.get(r * (row_len + 1)..(r + 1) * (row_len + 1)).ok_or_else(|| anyhow!("short predictor data"))?;
        let (ft, line) = (src[0], &src[1..]);
        let dst = &mut out[r * row_len..(r + 1) * row_len];
        for i in 0..row_len {
            let a = if i >= bpp { dst[i - bpp] as i32 } else { 0 };
            let b = prev[i] as i32;
            let c = if i >= bpp { prev[i - bpp] as i32 } else { 0 };
            let x = line[i] as i32;
            dst[i] = match ft {
                0 => x,
                1 => x + a,
                2 => x + b,
                3 => x + (a + b) / 2,
                4 => {
                    let p = a + b - c;
                    let (pa, pb, pc) = ((p - a).abs(), (p - b).abs(), (p - c).abs());
                    x + if pa <= pb && pa <= pc { a } else if pb <= pc { b } else { c }
                }
                _ => bail!("bad PNG predictor {ft}"),
            } as u8;
        }
        prev.copy_from_slice(dst);
    }
    Ok(out)
}

struct BitRows {
    w: u32,
    stride: usize,
    black_bit: u8,
    out: Vec<u8>,
}

impl hayro_ccitt::Decoder for BitRows {
    fn push_row(&mut self, changes: &[u32]) {
        // row starts white; fill with the white bit, then paint black runs
        let white = if self.black_bit == 1 { 0x00 } else { 0xFF };
        let start = self.out.len();
        self.out.resize(start + self.stride, white);
        let row = &mut self.out[start..];
        let mut i = 0;
        while i < changes.len() {
            let a = changes[i].min(self.w);
            let b = changes.get(i + 1).copied().unwrap_or(self.w).min(self.w);
            for x in a..b {
                let (byte, bit) = ((x / 8) as usize, 7 - (x % 8));
                if self.black_bit == 1 { row[byte] |= 1 << bit } else { row[byte] &= !(1 << bit) }
            }
            i += 2;
        }
        // keep padding bits of the last byte as the white value (pdfium ignores them)
    }
}

/// Decode one image stream to tightly packed, unfiltered rows (stride = spec.stride()).
pub fn decode_rows(raw: &[u8], s: &Spec) -> Result<Vec<u8>> {
    let stride = s.stride();
    let need = stride * s.h as usize;
    let mut rows = match &s.codec {
        Codec::Raw => raw.to_vec(),
        Codec::Flate { predictor, colors, bpc, columns } => {
            let data = inflate(raw)?;
            if *predictor >= 10 {
                if *columns as u32 != s.w || *bpc as u8 != s.bpc || *colors as usize != s.ncomp() {
                    bail!("predictor params differ from image");
                }
                let bpp = ((*colors * *bpc) as usize).div_ceil(8).max(1);
                let rows = data.len() / (stride + 1);
                png_unpredict(&data, stride, bpp, rows.min(s.h as usize))?
            } else {
                data
            }
        }
        Codec::Ccitt { k, columns, rows, black_is_1, byte_align, eol, eob } => {
            if *columns != s.w {
                bail!("CCITT columns != width");
            }
            let encoding = if *k < 0 {
                hayro_ccitt::EncodingMode::Group4
            } else if *k == 0 {
                hayro_ccitt::EncodingMode::Group3_1D
            } else {
                hayro_ccitt::EncodingMode::Group3_2D
            };
            let settings = hayro_ccitt::DecodeSettings {
                columns: *columns,
                rows: if *rows > 0 { *rows } else { s.h },
                end_of_block: *eob,
                end_of_line: *eol,
                rows_are_byte_aligned: *byte_align,
                encoding,
                strict: false,
            };
            let mut ctx = hayro_ccitt::DecoderContext::new(settings);
            // decoded sample for a black pixel: 0 unless BlackIs1
            let mut sink = BitRows { w: s.w, stride, black_bit: if *black_is_1 { 1 } else { 0 }, out: Vec::with_capacity(need) };
            let _ = hayro_ccitt::decode(raw, &mut sink, &mut ctx);
            sink.out
        }
    };
    if rows.len() < need {
        bail!("short image data: {} < {need}", rows.len());
    }
    rows.truncate(need);
    // pdfium hands stencil masks out inverted (painted samples = white); match it exactly
    if s.mask {
        rows.iter_mut().for_each(|b| *b = !*b);
    }
    Ok(rows)
}

// ------------------------------------------------------------------ PNG writing

fn crc32(data: &[&[u8]]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let t = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (n, e) in t.iter_mut().enumerate() {
            let mut c = n as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB88320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    });
    let mut c = 0xFFFF_FFFFu32;
    for d in data {
        for &b in *d {
            c = t[((c ^ b as u32) & 0xFF) as usize] ^ (c >> 8);
        }
    }
    c ^ 0xFFFF_FFFF
}

fn chunk(out: &mut Vec<u8>, ty: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(ty);
    out.extend_from_slice(data);
    out.extend_from_slice(&crc32(&[ty, data]).to_be_bytes());
}

/// PNG with the image's own representation: gray 1/2/4/8, RGB 8 or palette 1/2/4/8.
pub fn png_bytes(s: &Spec, h: u32, rows: &[u8]) -> Result<Vec<u8>> {
    let stride = s.stride();
    let (ctype, plte): (u8, Option<Vec<u8>>) = match &s.cs {
        Cs::Gray => (0, None),
        Cs::Rgb => (2, None),
        Cs::Indexed(p) => (3, Some(p.iter().flatten().copied().collect())),
    };
    // filter type 0 on every row; deflate fast (level 1) via zlib-rs
    let mut z = flate2::write::ZlibEncoder::new(Vec::with_capacity(rows.len() / 4), flate2::Compression::fast());
    for r in rows.chunks(stride).take(h as usize) {
        z.write_all(&[0])?;
        z.write_all(r)?;
    }
    let idat = z.finish()?;
    let mut out = Vec::with_capacity(idat.len() + 1024);
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&s.w.to_be_bytes());
    ihdr.extend_from_slice(&h.to_be_bytes());
    ihdr.extend_from_slice(&[s.bpc, ctype, 0, 0, 0]);
    chunk(&mut out, b"IHDR", &ihdr);
    if let Some(p) = plte {
        chunk(&mut out, b"PLTE", &p);
    }
    chunk(&mut out, b"IDAT", &idat);
    chunk(&mut out, b"IEND", &[]);
    Ok(out)
}

/// unpack 1/2/4/8-bit samples of one row to one byte per sample
fn unpack(row: &[u8], n: usize, bpc: u8) -> Vec<u8> {
    if bpc == 8 {
        return row[..n].to_vec();
    }
    let per = 8 / bpc as usize;
    let mask = (1u16 << bpc) as u8 - 1;
    (0..n).map(|i| (row[i / per] >> (8 - bpc as usize * (i % per + 1))) & mask).collect()
}

fn to_rgb8(rows: &[u8], s: &Spec) -> Vec<u8> {
    let stride = s.stride();
    let w = s.w as usize;
    let mut out = Vec::with_capacity(w * 3 * s.h as usize);
    for r in rows.chunks(stride) {
        match &s.cs {
            Cs::Rgb => out.extend_from_slice(&r[..w * 3]),
            Cs::Gray => {
                let max = (1u16 << s.bpc) - 1;
                for v in unpack(r, w, s.bpc) {
                    let g = (v as u16 * 255 / max) as u8;
                    out.extend_from_slice(&[g, g, g]);
                }
            }
            Cs::Indexed(p) => {
                for v in unpack(r, w, s.bpc) {
                    out.extend_from_slice(&p[v as usize]);
                }
            }
        }
    }
    out
}

/// One output picture: one or more vertically stacked strips of equal width.
/// Same representation -> rows concatenated as they are; different palettes -> one merged
/// palette (if it fits 256 colours) with remapped indices; anything else -> RGB8.
pub fn encode_group(strips: &[(Vec<u8>, Spec)]) -> Result<Vec<u8>> {
    let s0 = &strips[0].1;
    if strips.iter().any(|(_, s)| s.w != s0.w) {
        bail!("strips of different width");
    }
    let decoded: Vec<Vec<u8>> = strips.iter().map(|(raw, s)| decode_rows(raw, s)).collect::<Result<_>>()?;
    let h: u32 = strips.iter().map(|(_, s)| s.h).sum();
    if strips.iter().all(|(_, s)| s.compatible(s0)) {
        return png_bytes(s0, h, &decoded.concat());
    }
    let w = s0.w as usize;
    let tp = std::time::Instant::now();
    let add = |t: std::time::Instant| {
        T_PIXEL.fetch_add(t.elapsed().as_micros() as u64, std::sync::atomic::Ordering::Relaxed);
        N_PIXEL.fetch_add(w as u64 * h as u64, std::sync::atomic::Ordering::Relaxed);
    };
    if strips.iter().all(|(_, s)| matches!(s.cs, Cs::Indexed(_))) {
        let mut pal: Vec<[u8; 3]> = Vec::new();
        let mut pos: HashMap<[u8; 3], u8> = HashMap::new();
        let mut rows = Vec::with_capacity(w * h as usize);
        let mut fits = true;
        'outer: for ((_, s), d) in strips.iter().zip(&decoded) {
            let Cs::Indexed(p) = &s.cs else { unreachable!() };
            let mut map = [0u8; 256];
            for (i, c) in p.iter().enumerate() {
                map[i] = match pos.get(c) {
                    Some(&k) => k,
                    None => {
                        if pal.len() == 256 {
                            fits = false;
                            break 'outer;
                        }
                        pos.insert(*c, pal.len() as u8);
                        pal.push(*c);
                        (pal.len() - 1) as u8
                    }
                };
            }
            for r in d.chunks(s.stride()) {
                rows.extend(unpack(r, w, s.bpc).into_iter().map(|v| map[v as usize]));
            }
        }
        if fits {
            add(tp);
            pal.resize(256, [0, 0, 0]);
            let spec = Spec { w: s0.w, h, bpc: 8, cs: Cs::Indexed(pal), codec: Codec::Raw, mask: false };
            return png_bytes(&spec, h, &rows);
        }
    }
    let rgb: Vec<u8> = strips.iter().zip(&decoded).flat_map(|((_, s), d)| to_rgb8(d, s)).collect();
    add(tp);
    let spec = Spec { w: s0.w, h, bpc: 8, cs: Cs::Rgb, codec: Codec::Raw, mask: false };
    png_bytes(&spec, h, &rgb)
}

/// threads for image work: RB_THREADS, else min(6, cores) (machine-safety cap)
pub fn threads() -> usize {
    std::env::var("RB_THREADS").ok().and_then(|v| v.parse().ok()).unwrap_or_else(|| {
        std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1).min(6)
    }).max(1)
}
