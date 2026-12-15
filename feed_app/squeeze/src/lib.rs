//! Long-press compression without Python: dependency parsing for Russian (port
//! of Natasha: razdel + slovnet) and English (port of spaCy en_core_web_sm),
//! then the layered passes of the old compress/squeeze.py (algo.rs).

pub mod algo;
pub mod en;
pub mod model;
pub mod razdel;
pub mod slovnet;
mod sokr;

/// One token of a parsed sentence; offsets in chars of the paragraph.
#[derive(Clone, Debug)]
pub struct Tok {
    pub start: usize,
    pub stop: usize,
    pub text: String,
    pub head: isize, // index in the sentence, -1 = root
    pub rel: String,
}

/// Natasha pipeline: Doc.segment + parse_syntax.
pub fn parse_ru(m: &slovnet::Ru, text: &str) -> Vec<Vec<Tok>> {
    let chars: Vec<char> = text.chars().collect();
    razdel::segment(&chars)
        .into_iter()
        .map(|toks| {
            let words: Vec<String> = toks.iter().map(|&(a, b)| chars[a..b].iter().collect()).collect();
            let parsed = m.parse(&words);
            toks.iter()
                .zip(words)
                .zip(parsed)
                .map(|((&(a, b), w), (h, rel))| Tok { start: a, stop: b, text: w, head: h as isize - 1, rel })
                .collect()
        })
        .collect()
}

/// spaCy pipeline: nlp(text).sents with (idx, idx+len, text, head in sentence, dep).
pub fn parse_en(m: &en::En, text: &str) -> Vec<Vec<Tok>> {
    let toks = m.tokenize(text);
    if toks.is_empty() {
        return Vec::new();
    }
    let (head, dep, starts) = m.parse_tokens(text, &toks);
    // byte → char offsets
    let mut ch = vec![0usize; text.len() + 1];
    let mut k = 0;
    for (i, c) in text.char_indices() {
        ch[i] = k;
        k += 1;
        for j in 1..c.len_utf8() {
            ch[i + j] = k;
        }
    }
    ch[text.len()] = k;
    let mut out: Vec<Vec<Tok>> = Vec::new();
    let mut base = 0;
    for (i, t) in toks.iter().enumerate() {
        if starts[i] {
            out.push(Vec::new());
            base = i;
        }
        out.last_mut().unwrap().push(Tok {
            start: ch[t.start],
            stop: ch[t.end],
            text: text[t.start..t.end].to_string(),
            head: if head[i] == i {
                -1
            } else {
                head[i] as isize - base as isize
            },
            rel: dep[i].clone(),
        });
    }
    out
}
