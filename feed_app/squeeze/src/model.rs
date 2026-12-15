//! Model files written by compress/export_models.py ("RBM1": named arrays and word lists).

use std::collections::HashMap;

pub enum Item {
    F32(Vec<usize>, Vec<f32>),
    U8(Vec<usize>, Vec<u8>),
    I32(Vec<usize>, Vec<i32>),
    U64(Vec<usize>, Vec<u64>),
    Text(String), // lines joined by \n
}

pub struct Model {
    items: HashMap<String, Item>,
}

fn rd<const N: usize>(b: &[u8], p: &mut usize) -> Result<[u8; N], String> {
    let s = b.get(*p..*p + N).ok_or("файл модели обрезан")?;
    *p += N;
    Ok(s.try_into().unwrap())
}

impl Model {
    /// The file is mapped, not read: only the parsed arrays take RAM.
    pub fn load(path: &std::path::Path) -> Result<Model, String> {
        let f = std::fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        // SAFETY: model files are written once by export_models.py and never changed in place
        let b = unsafe { memmap2::Mmap::map(&f) }.map_err(|e| format!("{}: {e}", path.display()))?;
        Self::parse(&b).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// A model file already in memory (on Android: mapped straight from the APK).
    pub fn parse(b: &[u8]) -> Result<Model, String> {
        if b.get(..4) != Some(b"RBM1") {
            return Err("не файл модели".into());
        }
        let mut p = 4;
        let n = u32::from_le_bytes(rd(&b, &mut p)?);
        let mut items = HashMap::new();
        for _ in 0..n {
            let len = u16::from_le_bytes(rd(&b, &mut p)?) as usize;
            let name = String::from_utf8_lossy(b.get(p..p + len).ok_or("обрезан")?).into_owned();
            p += len;
            let [kind, ndim] = rd::<2>(&b, &mut p)?;
            let mut shape = Vec::new();
            for _ in 0..ndim {
                shape.push(u32::from_le_bytes(rd(&b, &mut p)?) as usize);
            }
            let blen = u64::from_le_bytes(rd(&b, &mut p)?) as usize;
            let data = b.get(p..p + blen).ok_or("обрезан")?;
            p += blen;
            let item = match kind {
                0 => Item::F32(shape, data.chunks_exact(4).map(|c| f32::from_le_bytes(c.try_into().unwrap())).collect()),
                1 => Item::U8(shape, data.to_vec()),
                2 => Item::I32(shape, data.chunks_exact(4).map(|c| i32::from_le_bytes(c.try_into().unwrap())).collect()),
                4 => Item::U64(shape, data.chunks_exact(8).map(|c| u64::from_le_bytes(c.try_into().unwrap())).collect()),
                3 => Item::Text(String::from_utf8_lossy(data).into_owned()),
                _ => return Err(format!("тип {kind}")),
            };
            items.insert(name, item);
        }
        Ok(Model { items })
    }

    pub fn take(&mut self, name: &str) -> Result<Item, String> {
        self.items.remove(name).ok_or_else(|| format!("в модели нет {name}"))
    }
    pub fn f32(&mut self, name: &str) -> Result<(Vec<usize>, Vec<f32>), String> {
        match self.take(name)? {
            Item::F32(s, v) => Ok((s, v)),
            _ => Err(format!("{name}: не f32")),
        }
    }
    pub fn u8(&mut self, name: &str) -> Result<(Vec<usize>, Vec<u8>), String> {
        match self.take(name)? {
            Item::U8(s, v) => Ok((s, v)),
            _ => Err(format!("{name}: не u8")),
        }
    }
    pub fn i32(&mut self, name: &str) -> Result<(Vec<usize>, Vec<i32>), String> {
        match self.take(name)? {
            Item::I32(s, v) => Ok((s, v)),
            _ => Err(format!("{name}: не i32")),
        }
    }
    pub fn u64(&mut self, name: &str) -> Result<(Vec<usize>, Vec<u64>), String> {
        match self.take(name)? {
            Item::U64(s, v) => Ok((s, v)),
            _ => Err(format!("{name}: не u64")),
        }
    }
    pub fn text(&mut self, name: &str) -> Result<Vec<String>, String> {
        self.raw_text(name).map(|t| t.split('\n').map(str::to_owned).collect())
    }
    /// A word list as one string, for `Words`.
    pub fn raw_text(&mut self, name: &str) -> Result<String, String> {
        match self.take(name)? {
            Item::Text(v) => Ok(v),
            _ => Err(format!("{name}: не текст")),
        }
    }
}

/// A big word list → index, without a String and a hash entry per word
/// (Natasha's vocabulary: ~50 → ~6 bytes of overhead per word).
pub struct Words {
    text: String,    // the words joined by \n
    starts: Vec<u32>, // start of word i; one more at the end
    sorted: Vec<u32>, // word ids in byte order of the words
}

impl Words {
    pub fn new(text: String) -> Words {
        let mut starts = vec![0u32];
        starts.extend(text.match_indices('\n').map(|(i, _)| i as u32 + 1));
        starts.push(text.len() as u32 + 1);
        let mut w = Words { text, starts, sorted: Vec::new() };
        let mut sorted: Vec<u32> = (0..w.len() as u32).collect();
        sorted.sort_by(|&a, &b| w.word(a as usize).cmp(w.word(b as usize)));
        w.sorted = sorted;
        w
    }
    pub fn len(&self) -> usize {
        self.starts.len() - 1
    }
    pub fn word(&self, i: usize) -> &str {
        &self.text[self.starts[i] as usize..self.starts[i + 1] as usize - 1]
    }
    pub fn get(&self, w: &str) -> Option<u32> {
        self.sorted.binary_search_by(|&i| self.word(i as usize).cmp(w)).ok().map(|k| self.sorted[k])
    }
}

/// y = x·W + b, W stored (in, out) row-major.
pub fn linear(x: &[f32], w: &[f32], b: &[f32], n_in: usize, n_out: usize, out: &mut Vec<f32>) {
    let rows = x.len() / n_in;
    out.clear();
    out.resize(rows * n_out, 0.0);
    for r in 0..rows {
        let o = &mut out[r * n_out..(r + 1) * n_out];
        o.copy_from_slice(&b[..n_out]);
        for i in 0..n_in {
            let xv = x[r * n_in + i];
            if xv == 0.0 {
                continue;
            }
            let wr = &w[i * n_out..(i + 1) * n_out];
            for (oj, wj) in o.iter_mut().zip(wr) {
                *oj += xv * wj;
            }
        }
    }
}
