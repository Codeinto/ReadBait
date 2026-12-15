//! The dictionary file format (data/dict/ru.bin, en.bin), shared by the app
//! (dict.rs), the builder (rb-dict) and the word-of-the-day graph (mods/topic).
//!
//! RBD2: headwords stay uncompressed (lookups binary-search them and rank
//! candidates by them), the definitions and the word-form table are zstd
//! blocks; a lookup unpacks one or two small blocks, kept in a small per-thread
//! cache. All numbers u32 little-endian:
//!   "RBD2", n, na, K, A, nb, nab,
//!   keys[n]   = (off, len)                    headwords, sorted by bytes,
//!   defs[nb]  = (off, clen)                   block j: entries j*K.. — u32 len × count, then the texts,
//!   forms[nab]= (first_off, first_len, off, clen)  block j: forms j*A.. sorted by bytes —
//!                                             (u16 len, bytes, u32 entry) each; `first` = its first form,
//!   then the strings and the compressed blocks (offsets from the start of the file).
//! RBD1 (the old layout, everything uncompressed) is still read: by the converter and the tests.

use std::cell::RefCell;
use std::sync::Arc;

const K: usize = 64; // definitions per block (~7 KB unpacked)
const A: usize = 256; // word forms per block (~7 KB unpacked)
const LEVEL: i32 = 19;
const CACHE: usize = 24; // unpacked blocks kept per thread

fn u32_at(b: &[u8], i: usize) -> usize {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize
}

thread_local! {
    /// (file address, form table?, block) → unpacked block; the newest last
    static BLOCKS: RefCell<Vec<((usize, bool, usize), Arc<Vec<u8>>)>> = const { RefCell::new(Vec::new()) };
}

#[derive(Clone, Copy)]
#[allow(dead_code)] // `a` is in the header for readers that walk the form blocks
enum Layout {
    V1,
    V2 { k: usize, a: usize, nb: usize, nab: usize },
}

/// A dictionary file in memory (mapped, or read from the APK).
#[derive(Clone, Copy)]
pub struct Rbd<'a> {
    b: &'a [u8],
    n: usize,
    na: usize,
    l: Layout,
}

impl<'a> Rbd<'a> {
    pub fn parse(b: &'a [u8]) -> Option<Self> {
        if b.len() < 12 {
            return None;
        }
        let (n, na) = (u32_at(b, 4), u32_at(b, 8));
        match &b[..4] {
            b"RBD1" => Some(Self { b, n, na, l: Layout::V1 }),
            b"RBD2" if b.len() >= 28 => {
                let k = u32_at(b, 12);
                if k == 0 {
                    return None;
                }
                let l = Layout::V2 { k, a: u32_at(b, 16), nb: u32_at(b, 20), nab: u32_at(b, 24) };
                Some(Self { b, n, na, l })
            }
            _ => None,
        }
    }

    pub fn len(&self) -> usize {
        self.n
    }

    fn s(&self, off: usize, len: usize) -> &'a str {
        std::str::from_utf8(&self.b[off..off + len]).unwrap_or("")
    }

    pub fn key(&self, i: usize) -> &'a str {
        match self.l {
            Layout::V1 => {
                let p = 12 + i * 16;
                self.s(u32_at(self.b, p), u32_at(self.b, p + 4))
            }
            Layout::V2 { .. } => {
                let p = 28 + i * 8;
                self.s(u32_at(self.b, p), u32_at(self.b, p + 4))
            }
        }
    }

    /// Block `j` of the definitions (`forms` false) or of the word forms, unpacked (cached).
    fn block(&self, forms: bool, j: usize) -> Arc<Vec<u8>> {
        let Layout::V2 { nb, .. } = self.l else { unreachable!() };
        let id = (self.b.as_ptr() as usize, forms, j);
        if let Some(hit) = BLOCKS.with(|c| {
            let mut c = c.borrow_mut();
            let k = c.iter().position(|(x, _)| *x == id)?;
            let e = c.remove(k);
            let v = e.1.clone();
            c.push(e);
            Some(v)
        }) {
            return hit;
        }
        let (off, clen) = if forms {
            let p = 28 + self.n * 8 + nb * 8 + j * 16;
            (u32_at(self.b, p + 8), u32_at(self.b, p + 12))
        } else {
            let p = 28 + self.n * 8 + j * 8;
            (u32_at(self.b, p), u32_at(self.b, p + 4))
        };
        let v = Arc::new(zstd::bulk::decompress(&self.b[off..off + clen], 1 << 22).unwrap_or_default());
        BLOCKS.with(|c| {
            let mut c = c.borrow_mut();
            if c.len() >= CACHE {
                c.remove(0);
            }
            c.push((id, v.clone()));
        });
        v
    }

    pub fn def(&self, i: usize) -> String {
        match self.l {
            Layout::V1 => {
                let p = 12 + i * 16;
                self.s(u32_at(self.b, p + 8), u32_at(self.b, p + 12)).to_owned()
            }
            Layout::V2 { k, nb, .. } => {
                let j = i / k;
                let cnt = k.min(self.n - j * k);
                let blk = self.block(false, j);
                let _ = nb;
                if blk.len() < cnt * 4 {
                    return String::new();
                }
                let mut at = cnt * 4;
                for x in 0..i % k {
                    at += u32_at(&blk, x * 4);
                }
                let len = u32_at(&blk, (i % k) * 4);
                blk.get(at..at + len).map_or_else(String::new, |s| String::from_utf8_lossy(s).into_owned())
            }
        }
    }

    /// Headword `w` exactly.
    pub fn exact(&self, w: &str) -> Option<usize> {
        let i = self.lower_bound(w);
        (i < self.n && self.key(i) == w).then_some(i)
    }

    /// The first headword not below `p`.
    pub fn lower_bound(&self, p: &str) -> usize {
        let (mut lo, mut hi) = (0, self.n);
        while lo < hi {
            let m = (lo + hi) / 2;
            if self.key(m).as_bytes() < p.as_bytes() { lo = m + 1 } else { hi = m }
        }
        lo
    }

    /// Entries whose word form equals `a`.
    pub fn aliases(&self, a: &str) -> Vec<usize> {
        let mut out = Vec::new();
        match self.l {
            Layout::V1 => {
                let at = |i: usize| {
                    let p = 12 + self.n * 16 + i * 12;
                    (self.s(u32_at(self.b, p), u32_at(self.b, p + 4)), u32_at(self.b, p + 8))
                };
                let (mut lo, mut hi) = (0, self.na);
                while lo < hi {
                    let m = (lo + hi) / 2;
                    if at(m).0.as_bytes() < a.as_bytes() { lo = m + 1 } else { hi = m }
                }
                while lo < self.na && at(lo).0 == a {
                    out.push(at(lo).1);
                    lo += 1;
                }
            }
            Layout::V2 { nb, nab, .. } => {
                let top = |j: usize| {
                    let p = 28 + self.n * 8 + nb * 8 + j * 16;
                    self.s(u32_at(self.b, p), u32_at(self.b, p + 4))
                };
                // the last block starting strictly below `a` (equal forms may end it), else the first
                let (mut lo, mut hi) = (0, nab);
                while lo < hi {
                    let m = (lo + hi) / 2;
                    if top(m).as_bytes() < a.as_bytes() { lo = m + 1 } else { hi = m }
                }
                let mut j = lo.saturating_sub(1);
                'blocks: while j < nab {
                    if j > lo && top(j).as_bytes() > a.as_bytes() {
                        break;
                    }
                    let blk = self.block(true, j);
                    let mut p = 0;
                    while p + 2 <= blk.len() {
                        let l = u16::from_le_bytes([blk[p], blk[p + 1]]) as usize;
                        let f = &blk[p + 2..p + 2 + l];
                        let e = u32_at(&blk, p + 2 + l);
                        p += 6 + l;
                        match f.cmp(a.as_bytes()) {
                            std::cmp::Ordering::Less => {}
                            std::cmp::Ordering::Equal => out.push(e),
                            std::cmp::Ordering::Greater => break 'blocks,
                        }
                    }
                    j += 1;
                }
            }
        }
        out
    }

    /// Every (form, entry) in order — for converting an old file.
    #[allow(dead_code)]
    pub fn all_forms(&self) -> Vec<(String, usize)> {
        match self.l {
            Layout::V1 => (0..self.na)
                .map(|i| {
                    let p = 12 + self.n * 16 + i * 12;
                    (self.s(u32_at(self.b, p), u32_at(self.b, p + 4)).to_owned(), u32_at(self.b, p + 8))
                })
                .collect(),
            Layout::V2 { nab, .. } => {
                let mut out = Vec::with_capacity(self.na);
                for j in 0..nab {
                    let blk = self.block(true, j);
                    let mut p = 0;
                    while p + 2 <= blk.len() {
                        let l = u16::from_le_bytes([blk[p], blk[p + 1]]) as usize;
                        out.push((String::from_utf8_lossy(&blk[p + 2..p + 2 + l]).into_owned(), u32_at(&blk, p + 2 + l)));
                        p += 6 + l;
                    }
                }
                out
            }
        }
    }
}

/// Writes an RBD2 file. `entries` sorted and unique by key; `alias` entries point into it.
#[allow(dead_code)]
pub fn write(path: &std::path::Path, entries: Vec<(String, String)>, mut alias: Vec<(String, usize)>) -> std::io::Result<()> {
    assert!(entries.windows(2).all(|w| w[0].0.as_bytes() < w[1].0.as_bytes()), "entries not sorted/unique");
    alias.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()).then(a.1.cmp(&b.1)));
    alias.dedup();
    let (n, na) = (entries.len(), alias.len());
    let (nb, nab) = (n.div_ceil(K), na.div_ceil(A));
    let head = 28 + n * 8 + nb * 8 + nab * 16;
    // blocks are packed on 2 threads (level 19 is slow; this PC keeps builds at 2)
    let def_blocks = pack_blocks(&entries, K, |c| {
        let mut raw: Vec<u8> = c.iter().flat_map(|(_, d)| (d.len() as u32).to_le_bytes()).collect();
        c.iter().for_each(|(_, d)| raw.extend_from_slice(d.as_bytes()));
        raw
    });
    let form_blocks = pack_blocks(&alias, A, |c| {
        let mut raw = Vec::new();
        for (f, e) in c {
            raw.extend_from_slice(&(f.len() as u16).to_le_bytes());
            raw.extend_from_slice(f.as_bytes());
            raw.extend_from_slice(&(*e as u32).to_le_bytes());
        }
        raw
    });
    let mut blob: Vec<u8> = Vec::new();
    let put = |bytes: &[u8], blob: &mut Vec<u8>| {
        let off = head + blob.len();
        blob.extend_from_slice(bytes);
        (off as u32, bytes.len() as u32)
    };
    let mut idx: Vec<u8> = Vec::new();
    for (k, _) in &entries {
        let (o, l) = put(k.as_bytes(), &mut blob);
        idx.extend_from_slice(&o.to_le_bytes());
        idx.extend_from_slice(&l.to_le_bytes());
    }
    for b in &def_blocks {
        let (o, l) = put(b, &mut blob);
        idx.extend_from_slice(&o.to_le_bytes());
        idx.extend_from_slice(&l.to_le_bytes());
    }
    for (j, b) in form_blocks.iter().enumerate() {
        let (fo, fl) = put(alias[j * A].0.as_bytes(), &mut blob);
        let (o, l) = put(b, &mut blob);
        for x in [fo, fl, o, l] {
            idx.extend_from_slice(&x.to_le_bytes());
        }
    }
    let mut out = Vec::with_capacity(head + blob.len());
    out.extend_from_slice(b"RBD2");
    for x in [n, na, K, A, nb, nab] {
        out.extend_from_slice(&(x as u32).to_le_bytes());
    }
    out.extend_from_slice(&idx);
    out.extend_from_slice(&blob);
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, out)?;
    std::fs::rename(&tmp, path)
}

#[allow(dead_code)]
fn pack_blocks<T: Sync>(items: &[T], per: usize, encode: impl Fn(&[T]) -> Vec<u8> + Sync) -> Vec<Vec<u8>> {
    let half = items.len().div_ceil(2).div_ceil(per).max(1) * per;
    std::thread::scope(|s| {
        let encode = &encode;
        let parts: Vec<_> = items
            .chunks(half)
            .map(|big| {
                s.spawn(move || {
                    big.chunks(per)
                        .map(|c| zstd::bulk::compress(&encode(c), LEVEL).expect("zstd"))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        parts.into_iter().flat_map(|h| h.join().expect("zstd thread")).collect()
    })
}
