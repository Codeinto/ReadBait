//! Port of Natasha's syntax parser (slovnet NewsSyntaxParser with navec news
//! embeddings): word + shape embedding, 3 CNN layers, biaffine head and relation.

use crate::model::{Model, Words, linear};
use crate::razdel::{isupper, islower};
use std::collections::HashMap;

struct Conv {
    w: Vec<f32>, // filters x kernel x in
    b: Vec<f32>,
    filters: usize,
    cin: usize,
    k: usize,
    bn: [Vec<f32>; 4], // weight, bias, mean, std
}

struct Biaffine {
    hw: Vec<f32>,
    hb: Vec<f32>,
    tw: Vec<f32>,
    tb: Vec<f32>,
    root: Vec<f32>,
    kernel: Vec<f32>,
    hidden: usize,
    kout: usize,
}

pub struct Ru {
    words: Words,
    unk: u32,
    shapes: HashMap<String, u32>,
    rels: Vec<String>,
    indexes: Vec<u8>, // words x qdim
    codes: Vec<f32>,  // qdim x centroids x chunk
    qdim: usize,
    centroids: usize,
    chunk: usize,
    shape_emb: Vec<f32>,
    shape_dim: usize,
    cnn: Vec<Conv>,
    head: Biaffine,
    rel: Biaffine,
}

impl Ru {
    pub fn load(path: &std::path::Path) -> Result<Ru, String> {
        Self::from_model(Model::load(path)?)
    }
    pub fn parse_model(b: &[u8]) -> Result<Ru, String> {
        Self::from_model(Model::parse(b)?)
    }
    fn from_model(mut m: Model) -> Result<Ru, String> {
        let words = Words::new(m.raw_text("words")?);
        let unk = words.get("<unk>").ok_or("нет <unk>")?;
        let shapes = m.text("shapes")?.into_iter().enumerate().map(|(i, w)| (w, i as u32)).collect();
        let rels = m.text("rels")?;
        let (ish, indexes) = m.u8("navec.indexes")?;
        let (csh, codes) = m.f32("navec.codes")?;
        let (ssh, shape_emb) = m.f32("shape.emb")?;
        let mut cnn = Vec::new();
        for i in 0.. {
            let Ok((sh, w)) = m.f32(&format!("cnn{i}.w")) else { break };
            let (_, b) = m.f32(&format!("cnn{i}.b"))?;
            let bn = [
                m.f32(&format!("cnn{i}.bn.weight"))?.1,
                m.f32(&format!("cnn{i}.bn.bias"))?.1,
                m.f32(&format!("cnn{i}.bn.mean"))?.1,
                m.f32(&format!("cnn{i}.bn.std"))?.1,
            ];
            // filters x in x kernel → filters x kernel x in (contiguous over the input)
            let (f, ci, k) = (sh[0], sh[1], sh[2]);
            let mut wt = vec![0f32; w.len()];
            for a in 0..f {
                for c in 0..ci {
                    for kk in 0..k {
                        wt[(a * k + kk) * ci + c] = w[(a * ci + c) * k + kk];
                    }
                }
            }
            cnn.push(Conv { w: wt, b, filters: f, cin: ci, k, bn });
        }
        let mut bi = |h: &str| -> Result<Biaffine, String> {
            let (hs, hw) = m.f32(&format!("{h}.head.w"))?;
            let (ks, kernel) = m.f32(&format!("{h}.kernel"))?;
            Ok(Biaffine {
                hw,
                hb: m.f32(&format!("{h}.head.b"))?.1,
                tw: m.f32(&format!("{h}.tail.w"))?.1,
                tb: m.f32(&format!("{h}.tail.b"))?.1,
                root: m.f32(&format!("{h}.root"))?.1,
                kernel,
                hidden: hs[1],
                kout: ks[1],
            })
        };
        let head = bi("head")?;
        let rel = bi("rel")?;
        let _ = ish;
        Ok(Ru { words, unk, shapes, rels, indexes, codes, qdim: csh[0], centroids: csh[1], chunk: csh[2], shape_emb, shape_dim: ssh[1], cnn, head, rel })
    }

    /// Heads (0 = root, k = word k, 1-based) and relations of one sentence.
    pub fn parse(&self, words: &[String]) -> Vec<(usize, String)> {
        let n = words.len();
        if n == 0 {
            return Vec::new();
        }
        // embedding
        let wdim = self.qdim * self.chunk;
        let dim = wdim + self.shape_dim;
        let mut x = vec![0f32; n * dim];
        for (t, w) in words.iter().enumerate() {
            let id = self.words.get(&w.to_lowercase()).unwrap_or(self.unk) as usize;
            let row = &mut x[t * dim..(t + 1) * dim];
            for q in 0..self.qdim {
                let c = self.indexes[id * self.qdim + q] as usize;
                let src = &self.codes[(q * self.centroids + c) * self.chunk..][..self.chunk];
                row[q * self.chunk..(q + 1) * self.chunk].copy_from_slice(src);
            }
            let sid = *self.shapes.get(&word_shape(w)).unwrap_or(&0) as usize;
            row[wdim..].copy_from_slice(&self.shape_emb[sid * self.shape_dim..(sid + 1) * self.shape_dim]);
        }
        // CNN: conv (padding k/2) → relu → batch norm
        let mut cur = x;
        let mut cin = dim;
        for c in &self.cnn {
            debug_assert_eq!(c.cin, cin);
            let pad = c.k / 2;
            let mut out = vec![0f32; n * c.filters];
            for t in 0..n {
                for f in 0..c.filters {
                    let mut s = c.b[f];
                    let wf = &c.w[f * c.cin * c.k..(f + 1) * c.cin * c.k];
                    for kk in 0..c.k {
                        let src = t as isize + kk as isize - pad as isize;
                        if src < 0 || src >= n as isize {
                            continue;
                        }
                        let xr = &cur[src as usize * cin..(src as usize + 1) * cin];
                        s += dot(&wf[kk * c.cin..(kk + 1) * c.cin], xr);
                    }
                    let s = s.max(0.0);
                    out[t * c.filters + f] = (s - c.bn[2][f]) / c.bn[3][f] * c.bn[0][f] + c.bn[1][f];
                }
            }
            cur = out;
            cin = c.filters;
        }
        // heads: biaffine over [root; words]
        let with_root = |b: &Biaffine| {
            let mut v = b.root.clone();
            v.extend_from_slice(&cur);
            v
        };
        let ff = |b: &Biaffine, inp: &[f32], w: &[f32], bias: &[f32]| {
            let mut o = Vec::new();
            linear(inp, w, bias, cin, b.hidden, &mut o);
            o.iter_mut().for_each(|v| *v = v.max(0.0));
            o
        };
        let h = &self.head;
        let xr = with_root(h);
        let hh = ff(h, &xr, &h.hw, &h.hb);
        let ht = ff(h, &xr, &h.tw, &h.tb);
        let hd = h.hidden;
        let mut heads = vec![0usize; n];
        for i in 0..n {
            let hi = &hh[(i + 1) * hd..(i + 2) * hd];
            // hk = hi · K
            let mut hk = vec![0f32; hd];
            for a in 0..hd {
                for (b, o) in hk.iter_mut().enumerate() {
                    *o += hi[a] * h.kernel[a * hd + b];
                }
            }
            let mut best = (f32::NEG_INFINITY, 0);
            for j in 0..=n {
                let tj = &ht[j * hd..(j + 1) * hd];
                let s: f32 = hk.iter().zip(tj).map(|(a, b)| a * b).sum();
                if s > best.0 {
                    best = (s, j);
                }
            }
            heads[i] = best.1;
        }
        // relations
        let r = &self.rel;
        let xr = with_root(r);
        let gathered: Vec<f32> = heads.iter().flat_map(|&j| xr[j * cin..(j + 1) * cin].iter().copied()).collect();
        let rh = ff(r, &gathered, &r.hw, &r.hb);
        let rt = ff(r, &cur, &r.tw, &r.tb);
        let hd = r.hidden;
        let nrel = r.kout / hd;
        let mut out = Vec::with_capacity(n);
        for i in 0..n {
            let hi = &rh[i * hd..(i + 1) * hd];
            let ti = &rt[i * hd..(i + 1) * hd];
            let mut hk = vec![0f32; r.kout];
            for a in 0..hd {
                for (o, kv) in hk.iter_mut().zip(&r.kernel[a * r.kout..(a + 1) * r.kout]) {
                    *o += hi[a] * kv;
                }
            }
            let mut best = (f32::NEG_INFINITY, 0);
            for k in 0..nrel {
                let s: f32 = hk[k * hd..(k + 1) * hd].iter().zip(ti).map(|(a, b)| a * b).sum();
                if s > best.0 {
                    best = (s, k);
                }
            }
            out.push((heads[i], self.rels[best.1].clone()));
        }
        out
    }
}

const PUNCTS: &str = "!#$%&()[]\\/*+,.:;<=>?@^_{|}~-‐−‒⁃–—―`\"'«»„“ʼʻ”№…";

fn is_ru(c: char) -> bool {
    matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё')
}

/// slovnet.shape.word_shape
pub fn word_shape(word: &str) -> String {
    let w: Vec<char> = word.chars().collect();
    let first = w.first().copied().unwrap_or(' ');
    let run = |f: &dyn Fn(char) -> bool| w.iter().take_while(|c| f(**c)).count();
    let ty = if is_ru(first) {
        "RU"
    } else if first.is_ascii_alphabetic() {
        "EN"
    } else if {
        let s = if first == '+' || first == '-' { 1 } else { 0 };
        w.get(s).is_some_and(|c| c.is_numeric())
    } {
        "NUM"
    } else if run(&|c| PUNCTS.contains(c)) > 0 {
        "PUNCT"
    } else {
        "OTHER"
    };
    match ty {
        "RU" | "EN" => format!("{ty}_{}", outline(&w)),
        "PUNCT" => {
            if w.len() > 1 || !PUNCTS.contains(first) {
                "PUNCT_OTHER".into()
            } else {
                format!("PUNCT_{first}")
            }
        }
        t => t.into(),
    }
}

fn is_title(w: &[char]) -> bool {
    w.len() > 1 && w[0].is_uppercase() && islower(&w[1..])
}

fn outline(w: &[char]) -> &'static str {
    if w.len() == 1 {
        return if isupper(w) { "X" } else { "x" };
    }
    if isupper(w) {
        "XX"
    } else if islower(w) {
        "xx"
    } else if is_title(w) {
        "Xx"
    } else if let Some(p) = w.iter().position(|&c| c == '-')
        && is_title(&w[..p])
        && is_title(&w[p + 1..])
    {
        "Xx-Xx"
    } else {
        "OTHER"
    }
}

/// Dot product in 8 lanes (vectorizes; the sum order differs from numpy only in rounding).
pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    let mut acc = [0f32; 8];
    let (ca, cb) = (a.chunks_exact(8), b.chunks_exact(8));
    let (ra, rb) = (ca.remainder(), cb.remainder());
    for (x, y) in ca.zip(cb) {
        for l in 0..8 {
            acc[l] += x[l] * y[l];
        }
    }
    let mut s: f32 = acc.iter().sum();
    for (x, y) in ra.iter().zip(rb) {
        s += x * y;
    }
    s
}
