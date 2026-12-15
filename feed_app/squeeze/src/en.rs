//! Port of spaCy en_core_web_sm (3.8) as far as compression needs it: the
//! tokenizer (affix rules + special cases), tok2vec (hash embeddings + maxout
//! CNN) and the greedy arc-eager dependency parser with deprojectivization.
//! Weights and rules come from en.bin (compress/export_models.py).

use crate::model::Model;
use fancy_regex::Regex;
use std::collections::{BTreeSet, HashMap, HashSet};
use unicode_general_category::{GeneralCategory as G, get_general_category};

struct Layer {
    w: Vec<f32>, // maxout, transposed: in x (out x pieces)
    b: Vec<f32>,
    n_in: usize,
    g: Vec<f32>, // layernorm
    lb: Vec<f32>,
}

#[derive(Clone, Copy, PartialEq)]
enum Move {
    Shift,
    Reduce,
    Left,
    Right,
    Break,
}

pub struct En {
    prefix: Regex,
    suffix: Regex,
    infix: Regex,
    url: Regex,
    specials: HashMap<String, Vec<(String, String)>>, // string → tokens (orth, norm or "")
    matcher: HashMap<String, Vec<Vec<String>>>,       // first orth → special-case token patterns
    norm: HashMap<u64, String>,
    symbols: HashMap<String, u64>,
    embeds: Vec<(Vec<f32>, usize, u32)>, // table, rows, seed
    layers: Vec<Layer>,                  // 0: embedding mix, 1..: residual CNN
    lower_w: Vec<f32>,
    lower_b: Vec<f32>,
    aff_w: Vec<f32>, // transposed: in x (features x hidden x pieces)
    aff_b: Vec<f32>,
    aff_pad: Vec<f32>,
    upper_w: Vec<f32>,
    upper_b: Vec<f32>,
    moves: Vec<(Move, String)>,
}

const WIDTH: usize = 96;
const NF: usize = 8;

/// Python's `re` syntax → Rust: a `[` inside a class and the class set
/// operators `&&`, `--`, `~~` are literal in Python.
fn py_regex(p: &str) -> Result<Regex, String> {
    let mut out = String::with_capacity(p.len());
    let mut in_class = false;
    let mut cs = p.chars().peekable();
    let mut first_in_class = false;
    while let Some(c) = cs.next() {
        match c {
            '\\' => {
                out.push(c);
                if let Some(n) = cs.next() {
                    out.push(n);
                }
                first_in_class = false;
                continue;
            }
            '[' if in_class => out.push_str("\\["),
            '[' => {
                in_class = true;
                first_in_class = true;
                out.push('[');
                if cs.peek() == Some(&'^') {
                    out.push(cs.next().unwrap());
                }
                if cs.peek() == Some(&']') {
                    cs.next();
                    out.push_str("\\]");
                }
                continue;
            }
            ']' if in_class && !first_in_class => {
                in_class = false;
                out.push(']');
            }
            '&' | '-' | '~' if in_class && cs.peek() == Some(&c) => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
        first_in_class = false;
    }
    Regex::new(&out).map_err(|e| format!("{e}"))
}

/// str.isspace() of Python.
pub fn py_space(c: char) -> bool {
    matches!(c, '\t'..='\r' | '\x1c'..='\x1f' | ' ' | '\u{85}' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}'
        | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}')
}

fn py_alpha(c: char) -> bool {
    matches!(
        get_general_category(c),
        G::UppercaseLetter
            | G::LowercaseLetter
            | G::TitlecaseLetter
            | G::ModifierLetter
            | G::OtherLetter
    )
}

fn py_digit(c: char) -> bool {
    get_general_category(c) == G::DecimalNumber
        || matches!(c, '²' | '³' | '¹' | '⁰' | '⁴'..='⁹' | '₀'..='₉' | '①'..='⑨' | '⑴'..='⑼' | '⒈'..='⒐' | '⓪' | '⓵'..='⓽' | '⓿' | '❶'..='❾' | '➀'..='➈' | '➊'..='➒')
}

/// spacy.lang.lex_attrs.word_shape
fn word_shape(s: &str) -> String {
    if s.chars().count() >= 100 {
        return "LONG".into();
    }
    let mut out = String::new();
    let (mut last, mut seq) = (None, 0);
    for c in s.chars() {
        let sc = if py_alpha(c) {
            if c.is_uppercase() { 'X' } else { 'x' }
        } else if py_digit(c) {
            'd'
        } else {
            c
        };
        if Some(sc) == last {
            seq += 1;
        } else {
            seq = 0;
            last = Some(sc);
        }
        if seq < 4 {
            out.push(sc);
        }
    }
    out
}

/// MurmurHash64A (spaCy's string hash uses seed 1).
fn murmur64a(key: &[u8], seed: u64) -> u64 {
    const M: u64 = 0xc6a4a7935bd1e995;
    let mut h = seed ^ (key.len() as u64).wrapping_mul(M);
    let chunks = key.chunks_exact(8);
    let tail = chunks.remainder();
    for c in chunks {
        let mut k = u64::from_le_bytes(c.try_into().unwrap());
        k = k.wrapping_mul(M);
        k ^= k >> 47;
        k = k.wrapping_mul(M);
        h ^= k;
        h = h.wrapping_mul(M);
    }
    if !tail.is_empty() {
        for (i, &b) in tail.iter().enumerate() {
            h ^= (b as u64) << (8 * i);
        }
        h = h.wrapping_mul(M);
    }
    h ^= h >> 47;
    h = h.wrapping_mul(M);
    h ^= h >> 47;
    h
}

/// thinc's MurmurHash3_x86_128_uint64 → 4 keys.
fn mm3_u64(val: u64, seed: u32) -> [u32; 4] {
    let mut h1 = val.wrapping_mul(0x87c37b91114253d5);
    h1 = h1.rotate_left(31);
    h1 = h1.wrapping_mul(0x4cf5ad432745937f);
    h1 ^= seed as u64;
    h1 ^= 8;
    let mut h2 = seed as u64;
    h2 ^= 8;
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    let fmix = |mut h: u64| {
        h ^= h >> 33;
        h = h.wrapping_mul(0xff51afd7ed558ccd);
        h ^= h >> 33;
        h = h.wrapping_mul(0xc4ceb9fe1a85ec53);
        h ^ (h >> 33)
    };
    h1 = fmix(h1);
    h2 = fmix(h2);
    h1 = h1.wrapping_add(h2);
    h2 = h2.wrapping_add(h1);
    [h1 as u32, (h1 >> 32) as u32, h2 as u32, (h2 >> 32) as u32]
}

/// Transposes a (rows x k) matrix to (k x rows).
fn transpose(w: &[f32], k: usize) -> Vec<f32> {
    let r = w.len() / k;
    let mut t = vec![0f32; w.len()];
    for j in 0..r {
        for i in 0..k {
            t[i * r + j] = w[j * k + i];
        }
    }
    t
}

/// out (n x r) = x (n x k) · wt (k x r), in tiles of 4 rows x 8 columns kept in registers.
fn gemm(x: &[f32], k: usize, wt: &[f32]) -> Vec<f32> {
    let (n, r) = (x.len() / k, wt.len() / k);
    debug_assert_eq!(r % 16, 0);
    let mut out = vec![0f32; n * r];
    let mut t = 0;
    while t < n {
        let rows = (n - t).min(4);
        let mut xs: [&[f32]; 4] = [&[]; 4];
        for q in 0..4 {
            let tq = t + q.min(rows - 1);
            xs[q] = &x[tq * k..(tq + 1) * k];
        }
        for j in (0..r).step_by(16) {
            let mut acc = [[0f32; 16]; 4];
            let it = wt
                .chunks_exact(r)
                .zip(xs[0])
                .zip(xs[1])
                .zip(xs[2])
                .zip(xs[3]);
            for ((((wrow, &x0), &x1), &x2), &x3) in it {
                let w = &wrow[j..j + 16];
                for l in 0..16 {
                    acc[0][l] += x0 * w[l];
                    acc[1][l] += x1 * w[l];
                    acc[2][l] += x2 * w[l];
                    acc[3][l] += x3 * w[l];
                }
            }
            for q in 0..rows {
                out[(t + q) * r + j..(t + q) * r + j + 16].copy_from_slice(&acc[q]);
            }
        }
        t += 4;
    }
    out
}

/// One token from the tokenizer: byte range in the text, NORM of a special case.
#[derive(Clone, Debug)]
pub struct T {
    pub start: usize,
    pub end: usize,
    pub norm: String,
    pub spacy: bool,
}

impl En {
    pub fn load(path: &std::path::Path) -> Result<En, String> {
        Self::from_model(Model::load(path)?)
    }
    pub fn parse_model(b: &[u8]) -> Result<En, String> {
        Self::from_model(Model::parse(b)?)
    }
    fn from_model(mut m: Model) -> Result<En, String> {
        let json = |m: &mut Model, k: &str| -> Result<serde_json::Value, String> {
            let t = m.text(k)?;
            serde_json::from_str(t.first().ok_or("пусто")?).map_err(|e| e.to_string())
        };
        let pats = json(&mut m, "tok.patterns")?;
        let pat = |k: &str| {
            py_regex(pats[k].as_str().unwrap_or_default()).map_err(|e| format!("{k}: {e}"))
        };
        let rules: HashMap<String, Vec<(String, String)>> =
            serde_json::from_value(json(&mut m, "tok.rules")?).map_err(|e| e.to_string())?;
        let ml: Vec<(String, Vec<String>)> =
            serde_json::from_value(json(&mut m, "tok.matcher")?).map_err(|e| e.to_string())?;
        let mut matcher: HashMap<String, Vec<Vec<String>>> = HashMap::new();
        for (_, p) in ml {
            if let Some(f) = p.first() {
                matcher.entry(f.clone()).or_default().push(p);
            }
        }
        let (_, keys) = m.u64("norm.keys")?;
        let vals: Vec<String> =
            serde_json::from_value(json(&mut m, "norm.values")?).map_err(|e| e.to_string())?;
        let symbols =
            serde_json::from_value(json(&mut m, "symbols")?).map_err(|e| e.to_string())?;
        let mut embeds = Vec::new();
        for i in 0..6 {
            let (sh, e) = m.f32(&format!("embed{i}.E"))?;
            let seed = m.i32(&format!("embed{i}.seed"))?.1[0] as u32;
            embeds.push((e, sh[0], seed));
        }
        let mut layers = Vec::new();
        for i in 0.. {
            let Ok((sh, w)) = m.f32(&format!("mx{i}.W")) else {
                break;
            };
            layers.push(Layer {
                w: transpose(&w, sh[2]),
                b: m.f32(&format!("mx{i}.b"))?.1,
                n_in: sh[2],
                g: m.f32(&format!("ln{i}.G"))?.1,
                lb: m.f32(&format!("ln{i}.b"))?.1,
            });
        }
        let moves = m
            .text("moves")?
            .into_iter()
            .map(|n| {
                let (k, l) = n.split_once('-').unwrap_or((&n, ""));
                let mv = match k {
                    "S" => Move::Shift,
                    "D" => Move::Reduce,
                    "L" => Move::Left,
                    "R" => Move::Right,
                    _ => Move::Break,
                };
                (mv, l.to_string())
            })
            .collect();
        Ok(En {
            prefix: pat("prefix_search")?,
            suffix: pat("suffix_search")?,
            infix: pat("infix_finditer")?,
            url: pat("url_match")?,
            specials: rules,
            matcher,
            norm: keys.into_iter().zip(vals).collect(),
            symbols,
            embeds,
            layers,
            lower_w: m.f32("lower.W")?.1,
            lower_b: m.f32("lower.b")?.1,
            aff_w: {
                let (sh, w) = m.f32("affine.W")?;
                transpose(&w, sh[3])
            },
            aff_b: m.f32("affine.b")?.1,
            aff_pad: m.f32("affine.pad")?.1,
            upper_w: m.f32("upper.W")?.1,
            upper_b: m.f32("upper.b")?.1,
            moves,
        })
    }

    // ------------------------------------------------------------ tokenizer

    fn push_special(&self, s: &str, at: usize, out: &mut Vec<T>) -> bool {
        let Some(sp) = self.specials.get(s) else {
            return false;
        };
        let mut p = at;
        for (orth, norm) in sp {
            out.push(T {
                start: p,
                end: p + orth.len(),
                norm: norm.clone(),
                spacy: false,
            });
            p += orth.len();
        }
        true
    }

    fn find_prefix(&self, s: &str) -> usize {
        match self.prefix.find(s) {
            Ok(Some(m)) => m.end() - m.start(),
            _ => 0,
        }
    }

    fn find_suffix(&self, s: &str) -> usize {
        match self.suffix.find(s) {
            Ok(Some(m)) => m.end() - m.start(),
            _ => 0,
        }
    }

    /// Tokenizer._tokenize: one whitespace-delimited span starting at byte `at`.
    fn span(&self, text: &str, a: usize, b: usize, out: &mut Vec<T>) {
        if self.push_special(&text[a..b], a, out) {
            return;
        }
        // _split_affixes
        let (mut s0, mut s1) = (a, b);
        let mut prefixes: Vec<(usize, usize)> = Vec::new();
        let mut suffixes: Vec<(usize, usize)> = Vec::new();
        let mut last = 0usize;
        while s1 > s0 && s1 - s0 != last {
            let s = &text[s0..s1];
            if self.specials.contains_key(s) {
                break;
            }
            last = s1 - s0;
            let pre = self.find_prefix(s);
            if pre != 0 && s0 + pre < s1 && self.specials.contains_key(&text[s0 + pre..s1]) {
                prefixes.push((s0, s0 + pre));
                s0 += pre;
                break;
            }
            let suf = self.find_suffix(&s[pre..]);
            if suf != 0 && s1 - suf > s0 && self.specials.contains_key(&text[s0..s1 - suf]) {
                suffixes.push((s1 - suf, s1));
                s1 -= suf;
                break;
            }
            if pre != 0 && suf != 0 && pre + suf <= s1 - s0 {
                prefixes.push((s0, s0 + pre));
                suffixes.push((s1 - suf, s1));
                s0 += pre;
                s1 -= suf;
            } else if pre != 0 {
                prefixes.push((s0, s0 + pre));
                s0 += pre;
            } else if suf != 0 {
                suffixes.push((s1 - suf, s1));
                s1 -= suf;
            }
        }
        // _attach_tokens
        let plain = |a: usize, b: usize, out: &mut Vec<T>| {
            out.push(T {
                start: a,
                end: b,
                norm: String::new(),
                spacy: false,
            })
        };
        for &(x, y) in &prefixes {
            plain(x, y, out);
        }
        if s1 > s0 {
            let s = &text[s0..s1];
            if self.push_special(s, s0, out) {
            } else if self.url.is_match(s).unwrap_or(false) {
                plain(s0, s1, out);
            } else {
                let ms: Vec<(usize, usize)> = self
                    .infix
                    .find_iter(s)
                    .filter_map(|m| m.ok())
                    .map(|m| (m.start(), m.end()))
                    .collect();
                if ms.is_empty() {
                    plain(s0, s1, out);
                } else {
                    let mut start = 0;
                    for (ms, me) in ms {
                        if ms == 0 {
                            continue;
                        }
                        if ms != start {
                            plain(s0 + start, s0 + ms, out);
                        }
                        if ms != me {
                            plain(s0 + ms, s0 + me, out);
                        }
                        start = me;
                    }
                    if s0 + start < s1 {
                        plain(s0 + start, s1, out);
                    }
                }
            }
        }
        for &(x, y) in suffixes.iter().rev() {
            plain(x, y, out);
        }
    }

    pub fn tokenize(&self, text: &str) -> Vec<T> {
        let mut out = Vec::new();
        let Some(first) = text.chars().next() else {
            return out;
        };
        let mut in_ws = py_space(first);
        let mut start = 0;
        for (i, c) in text.char_indices() {
            if py_space(c) != in_ws {
                if start < i {
                    self.span(text, start, i, &mut out);
                }
                if c == ' ' {
                    if let Some(t) = out.last_mut() {
                        t.spacy = true;
                    }
                    start = i + 1;
                } else {
                    start = i;
                }
                in_ws = !in_ws;
            }
        }
        if start < text.len() {
            self.span(text, start, text.len(), &mut out);
            if let Some(t) = out.last_mut() {
                t.spacy = text.ends_with(' ') && !in_ws;
            }
        }
        self.special_spans(text, out)
    }

    /// Tokenizer._apply_special_cases: special cases spread over several tokens.
    fn special_spans(&self, text: &str, toks: Vec<T>) -> Vec<T> {
        let mut found: Vec<(usize, usize)> = Vec::new();
        for i in 0..toks.len() {
            let Some(ps) = self.matcher.get(&text[toks[i].start..toks[i].end]) else {
                continue;
            };
            for p in ps {
                if i + p.len() <= toks.len()
                    && p.iter()
                        .zip(&toks[i..])
                        .all(|(o, t)| o == &text[t.start..t.end])
                {
                    found.push((i, i + p.len()));
                }
            }
        }
        if found.is_empty() {
            return toks;
        }
        found.sort_by(|a, b| (a.1 - a.0).cmp(&(b.1 - b.0)).then(b.0.cmp(&a.0)));
        found.dedup();
        let mut seen = BTreeSet::new();
        let mut keep = Vec::new();
        for &(s, e) in found.iter().rev() {
            if !seen.contains(&s) && !seen.contains(&(e - 1)) {
                keep.push((s, e));
            }
            seen.extend(s..e);
        }
        let starts: HashMap<usize, usize> = keep.into_iter().collect();
        let mut out = Vec::with_capacity(toks.len());
        let mut i = 0;
        while i < toks.len() {
            let Some(&e) = starts.get(&i) else {
                out.push(toks[i].clone());
                i += 1;
                continue;
            };
            let mut st = String::new();
            for (k, t) in toks[i..e].iter().enumerate() {
                st.push_str(&text[t.start..t.end]);
                if t.spacy && k + 1 < e - i {
                    st.push(' ');
                }
            }
            if self.push_special(&st, toks[i].start, &mut out) {
                out.last_mut().unwrap().spacy = toks[e - 1].spacy;
            } else {
                out.extend_from_slice(&toks[i..e]);
            }
            i = e;
        }
        out
    }

    // ------------------------------------------------------------ tok2vec

    fn string_id(&self, s: &str) -> u64 {
        if s.is_empty() {
            return 0;
        }
        if let Some(&v) = self.symbols.get(s) {
            return v;
        }
        murmur64a(s.as_bytes(), 1)
    }

    fn features(&self, text: &str, toks: &[T]) -> Vec<[u64; 6]> {
        toks.iter()
            .map(|t| {
                let s = &text[t.start..t.end];
                let norm = if !t.norm.is_empty() {
                    t.norm.clone()
                } else {
                    self.norm
                        .get(&self.string_id(s))
                        .cloned()
                        .unwrap_or_else(|| s.to_lowercase())
                };
                let chars: Vec<char> = s.chars().collect();
                let pre: String = chars[..1].iter().collect();
                let suf: String = chars[chars.len().saturating_sub(3)..].iter().collect();
                [
                    self.string_id(&norm),
                    self.string_id(&pre),
                    self.string_id(&suf),
                    self.string_id(&word_shape(s)),
                    t.spacy as u64,
                    chars.iter().all(|&c| py_space(c)) as u64,
                ]
            })
            .collect()
    }

    /// Maxout (3 pieces) + layernorm of every row of `x` (rows x l.n_in) into `out` (rows x 96).
    fn maxout_ln(l: &Layer, x: &[f32], out: &mut [f32]) {
        let z = gemm(x, l.n_in, &l.w);
        let np = 3 * WIDTH;
        for (zr, y) in z.chunks_exact(np).zip(out.chunks_exact_mut(WIDTH)) {
            for (o, v) in y.iter_mut().enumerate() {
                let mut best = f32::NEG_INFINITY;
                for p in 0..3 {
                    let v = zr[o * 3 + p] + l.b[o * 3 + p];
                    if v > best {
                        best = v;
                    }
                }
                *v = best;
            }
            let n = WIDTH as f32;
            let mu = y.iter().sum::<f32>() / n;
            let var = y.iter().map(|v| (v - mu) * (v - mu)).sum::<f32>() / n + 1e-8;
            let r = 1.0 / var.sqrt();
            for (i, v) in y.iter_mut().enumerate() {
                *v = (*v - mu) * r * l.g[i] + l.lb[i];
            }
        }
    }

    pub fn tok2vec(&self, text: &str, toks: &[T]) -> Vec<f32> {
        let n = toks.len();
        let feats = self.features(text, toks);
        // hash embeddings of the 6 attributes, side by side
        let mut cat = vec![0f32; n * 6 * WIDTH];
        for (t, f) in feats.iter().enumerate() {
            for (c, (e, nv, seed)) in self.embeds.iter().enumerate() {
                let dst = &mut cat[(t * 6 + c) * WIDTH..][..WIDTH];
                for k in mm3_u64(f[c], *seed) {
                    let row = &e[(k as usize % nv) * WIDTH..][..WIDTH];
                    dst.iter_mut().zip(row).for_each(|(d, r)| *d += r);
                }
            }
        }
        // with_array(pad=4): the CNN runs over [4 zero rows; doc; 4 zero rows],
        // and the pad rows change from layer to layer too
        const PAD: usize = 4;
        let m = n + 2 * PAD;
        let mut x = vec![0f32; m * WIDTH];
        Self::maxout_ln(
            &self.layers[0],
            &cat,
            &mut x[PAD * WIDTH..(PAD + n) * WIDTH],
        );
        let mut win = vec![0f32; m * 3 * WIDTH];
        let mut y = vec![0f32; m * WIDTH];
        for l in &self.layers[1..] {
            win.fill(0.0);
            for t in 0..m {
                let w = &mut win[t * 3 * WIDTH..(t + 1) * 3 * WIDTH];
                if t > 0 {
                    w[..WIDTH].copy_from_slice(&x[(t - 1) * WIDTH..t * WIDTH]);
                }
                w[WIDTH..2 * WIDTH].copy_from_slice(&x[t * WIDTH..(t + 1) * WIDTH]);
                if t + 1 < m {
                    w[2 * WIDTH..].copy_from_slice(&x[(t + 1) * WIDTH..(t + 2) * WIDTH]);
                }
            }
            Self::maxout_ln(l, &win, &mut y);
            x.iter_mut().zip(&y).for_each(|(a, b)| *a += b);
        }
        x.drain(..PAD * WIDTH);
        x.truncate(n * WIDTH);
        x
    }

    // ------------------------------------------------------------ parser

    /// Heads (absolute token index), labels and sentence starts of the whole text.
    pub fn parse_tokens(&self, text: &str, toks: &[T]) -> (Vec<usize>, Vec<String>, Vec<bool>) {
        let n = toks.len();
        let vecs = self.tok2vec(text, toks);
        let hid = self.lower_b.len(); // 64
        let mut low = vec![0f32; n * hid];
        for t in 0..n {
            for o in 0..hid {
                low[t * hid + o] = crate::slovnet::dot(
                    &self.lower_w[o * WIDTH..(o + 1) * WIDTH],
                    &vecs[t * WIDTH..(t + 1) * WIDTH],
                ) + self.lower_b[o];
            }
        }
        let op = self.aff_b.len(); // hidden x pieces
        // cache[t][f] = affine W[f] · low[t]
        let cache = gemm(&low, hid, &self.aff_w); // n x (NF * op)
        let ncls = self.moves.len();
        let nh = op / 2;
        let mut st = State::new(
            n,
            toks.iter()
                .map(|t| text[t.start..t.end].chars().all(py_space))
                .collect(),
        );
        let mut sum = vec![0f32; op];
        let mut h = vec![0f32; nh];
        let mut scores = vec![0f32; ncls];
        while !st.is_final() {
            let ids = st.context();
            sum.copy_from_slice(&self.aff_b);
            for (f, &id) in ids.iter().enumerate() {
                let src = if id < 0 {
                    &self.aff_pad[f * op..(f + 1) * op]
                } else {
                    &cache[(id as usize * NF + f) * op..][..op]
                };
                sum.iter_mut().zip(src).for_each(|(a, b)| *a += b);
            }
            for j in 0..nh {
                h[j] = if sum[2 * j + 1] > sum[2 * j] {
                    sum[2 * j + 1]
                } else {
                    sum[2 * j]
                };
            }
            for (c, s) in scores.iter_mut().enumerate() {
                *s = crate::slovnet::dot(&self.upper_w[c * nh..(c + 1) * nh], &h) + self.upper_b[c];
            }
            let valid = [
                st.can_shift(),
                st.can_reduce(),
                st.can_arc(),
                st.can_arc(),
                st.can_break(),
            ];
            let mut best: Option<usize> = None;
            for c in 0..ncls {
                let ok = valid[self.moves[c].0 as usize];
                if ok && best.is_none_or(|b| scores[c] > scores[b]) {
                    best = Some(c);
                }
            }
            let Some(b) = best else {
                st.stack.clear();
                st.b_i = n;
                break;
            };
            let label = b as u32;
            match self.moves[b].0 {
                Move::Shift => st.push(),
                Move::Reduce => {
                    let s0 = st.s(0);
                    if st.heads[s0 as usize] >= 0 || st.stack.len() == 1 {
                        st.stack.pop();
                    } else {
                        st.unshift();
                    }
                }
                Move::Left => {
                    let (b0, s0) = (st.b(0), st.s(0));
                    st.add_arc(b0, s0, label);
                    if (b0 as usize) < n {
                        st.unshiftable[b0 as usize] = false;
                    }
                    st.stack.pop();
                }
                Move::Right => {
                    let (s0, b0) = (st.s(0), st.b(0));
                    st.add_arc(s0, b0, label);
                    st.push();
                }
                Move::Break => {
                    let b1 = st.b(1);
                    st.sent_starts.insert(b1);
                }
            }
        }
        // set_annotations: arcs → heads, the rest are roots
        let mut head: Vec<usize> = (0..n).collect();
        let mut dep: Vec<String> = vec![String::new(); n];
        for arcs in [&st.left, &st.right] {
            for v in arcs.values() {
                for a in v {
                    if a.head >= 0 && a.child >= 0 {
                        debug_assert!(st.heads[a.child as usize] == a.head, "stale arc");
                        head[a.child as usize] = a.head as usize;
                        dep[a.child as usize] = self.moves[a.label as usize].1.clone();
                    }
                }
            }
        }
        for i in 0..n {
            if head[i] == i {
                dep[i] = "ROOT".into();
            }
        }
        let space = st.space.clone();
        let (mut l_edge, r_edge) = edges(&head);
        // nonproj.deprojectivize
        for i in 0..n {
            let Some((new_label, head_label)) = dep[i]
                .split_once("||")
                .map(|(a, b)| (a.to_string(), b.to_string()))
            else {
                continue;
            };
            let mut queue = vec![head[i]];
            let mut found = None;
            let mut seen = HashSet::new();
            'bfs: while !queue.is_empty() {
                let mut next = Vec::new();
                for q in queue {
                    if !seen.insert(q) {
                        continue;
                    }
                    for c in children(&head, &l_edge, &r_edge, q) {
                        if space[c] || c == i {
                            continue;
                        }
                        if dep[c] == head_label {
                            found = Some(c);
                            break 'bfs;
                        }
                        next.push(c);
                    }
                }
                queue = next;
            }
            if let Some(c) = found {
                head[i] = c;
            }
            dep[i] = new_label;
        }
        (l_edge, _) = edges(&head);
        // attribute_ruler: whitespace tokens get "dep"
        for i in 0..n {
            if space[i] {
                dep[i] = "dep".into();
            }
        }
        // sentence starts: left edges of the roots
        let mut starts = vec![false; n];
        for i in 0..n {
            if head[i] == i {
                starts[l_edge[i]] = true;
            }
        }
        starts[0] = true;
        (head, dep, starts)
    }
}

/// Token.lefts + Token.rights by the (possibly stale) edges.
fn children(head: &[usize], l_edge: &[usize], r_edge: &[usize], q: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for p in l_edge[q]..q {
        if head[p] == q && p != q {
            out.push(p);
        }
    }
    let mut r = Vec::new();
    let mut p = r_edge[q];
    while p > q {
        if head[p] == q {
            r.push(p);
        }
        p -= 1;
    }
    r.reverse();
    out.extend(r);
    out
}

/// doc.set_children_from_heads: left/right edges, repeated for non-projective trees.
fn edges(head: &[usize]) -> (Vec<usize>, Vec<usize>) {
    let n = head.len();
    let mut l: Vec<usize> = (0..n).collect();
    let mut r: Vec<usize> = (0..n).collect();
    for _ in 0..12 {
        for i in 0..n {
            let h = head[i];
            if l[i] < l[h] {
                l[h] = l[i];
            }
            if r[i] > r[h] {
                r[h] = r[i];
            }
        }
        for i in (0..n).rev() {
            let h = head[i];
            if r[i] > r[h] {
                r[h] = r[i];
            }
            if l[i] < l[h] {
                l[h] = l[i];
            }
        }
        // heads within sentences?
        let starts: HashSet<usize> = (0..n).filter(|&i| head[i] == i).map(|i| l[i]).collect();
        let mut ok = true;
        let (mut cs, mut _ce) = (0usize, 0usize);
        for i in 0..n {
            if (i > 0 && starts.contains(&i)) || i + 1 == n {
                let ce = i;
                for j in cs..ce {
                    if head[j] < cs || head[j] >= ce + 1 {
                        ok = false;
                    }
                }
                if !ok {
                    break;
                }
                cs = i;
            }
        }
        if ok {
            break;
        }
    }
    (l, r)
}

#[derive(Clone, Copy)]
struct Arc {
    head: i32,
    child: i32,
    label: u32,
}

/// spaCy's StateC (arc-eager, non-monotonic).
struct State {
    n: usize,
    heads: Vec<i32>,
    stack: Vec<i32>,
    rebuffer: Vec<i32>,
    b_i: usize,
    left: HashMap<i32, Vec<Arc>>,
    right: HashMap<i32, Vec<Arc>>,
    unshiftable: Vec<bool>,
    sent_starts: HashSet<i32>,
    space: Vec<bool>,
}

impl State {
    fn new(n: usize, space: Vec<bool>) -> State {
        State {
            n,
            heads: vec![-1; n],
            stack: Vec::new(),
            rebuffer: Vec::new(),
            b_i: 0,
            left: HashMap::new(),
            right: HashMap::new(),
            unshiftable: vec![false; n],
            sent_starts: HashSet::new(),
            space,
        }
    }
    fn s(&self, i: usize) -> i32 {
        if i >= self.stack.len() {
            -1
        } else {
            self.stack[self.stack.len() - 1 - i]
        }
    }
    fn b(&self, i: usize) -> i32 {
        if i < self.rebuffer.len() {
            self.rebuffer[self.rebuffer.len() - 1 - i]
        } else {
            let b = self.b_i + (i - self.rebuffer.len());
            if b >= self.n { -1 } else { b as i32 }
        }
    }
    fn buffer_length(&self) -> usize {
        self.n - self.b_i + self.rebuffer.len()
    }
    fn is_final(&self) -> bool {
        self.stack.is_empty() && self.buffer_length() == 0
    }
    fn nth_child(map: &HashMap<i32, Vec<Arc>>, head: i32, idx: usize) -> i32 {
        let Some(v) = map.get(&head) else { return -1 };
        let mut k = 0;
        for a in v.iter().rev() {
            if a.child != -1 {
                k += 1;
                if k == idx {
                    return a.child;
                }
            }
        }
        -1
    }
    fn context(&self) -> [i32; NF] {
        let (b0, s0) = (self.b(0), self.s(0));
        [
            b0,
            self.b(1),
            s0,
            self.s(1),
            self.s(2),
            Self::nth_child(&self.left, b0, 1),
            Self::nth_child(&self.left, s0, 1),
            Self::nth_child(&self.right, s0, 1),
        ]
    }
    fn is_sent_start(&self, w: i32) -> bool {
        w >= 0 && (w as usize) < self.n && self.sent_starts.contains(&w)
    }
    fn unshiftable(&self, w: i32) -> bool {
        w >= 0 && (w as usize) < self.n && self.unshiftable[w as usize]
    }
    fn can_shift(&self) -> bool {
        self.stack.is_empty()
            || (self.buffer_length() >= 2
                && !self.is_sent_start(self.b(0))
                && !self.unshiftable(self.b(0)))
    }
    fn can_reduce(&self) -> bool {
        // cannot_sent_start is never set before parsing
        !self.stack.is_empty()
    }
    fn can_arc(&self) -> bool {
        !self.stack.is_empty() && self.buffer_length() > 0 && !self.is_sent_start(self.b(0))
    }
    fn can_break(&self) -> bool {
        self.buffer_length() >= 2 && self.b(1) == self.b(0) + 1 && !self.is_sent_start(self.b(1))
    }
    fn push(&mut self) {
        let b0 = if let Some(b) = self.rebuffer.pop() {
            b
        } else {
            self.b_i += 1;
            self.b_i as i32 - 1
        };
        self.stack.push(b0);
    }
    fn unshift(&mut self) {
        let s0 = self.stack.pop().unwrap();
        self.unshiftable[s0 as usize] = true;
        self.rebuffer.push(s0);
    }
    fn add_arc(&mut self, head: i32, child: i32, label: u32) {
        let old = self.heads[child as usize];
        if old >= 0 {
            // map_del_arc: only the last arc is really removed (the other branch edits a copy)
            let map = if old > child {
                &mut self.left
            } else {
                &mut self.right
            };
            if let Some(v) = map.get_mut(&old)
                && let Some(a) = v.last()
                && a.head == old
                && a.child == child
            {
                v.pop();
            }
        }
        let a = Arc { head, child, label };
        if head > child {
            self.left.entry(head).or_default().push(a)
        } else {
            self.right.entry(head).or_default().push(a)
        }
        self.heads[child as usize] = head;
    }
}
