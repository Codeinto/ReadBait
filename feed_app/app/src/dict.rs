//! Dictionaries for the word popup: data/dict/ru.bin (Russian Wiktionary), data/dict/en.bin (WordNet).
//!
//! File = mapped (store.rs, on the phone straight from the APK); the format is in rbd.rs
//! (headwords uncompressed for the binary search, definitions and word forms in zstd blocks).
//! Word forms: ru — alias = every inflected form listed in Wiktionary plus the Snowball stem
//! of every headword; an exact form wins, then the stem candidate sharing the longest prefix; en — alias = WordNet exception forms
//! ("went" → "go"), then the WordNet morphy suffix rules.

use rust_stemmers::{Algorithm, Stemmer};

pub struct Dict {
    r: crate::rbd::Rbd<'static>,
    ru: bool,
}

pub struct Entry {
    pub word: String, // headword as in the dictionary
    pub def: String,  // senses, one per line
}

/// Lowercase, ё → е, stress marks out.
pub fn norm(w: &str) -> String {
    w.chars()
        .filter(|c| *c != '\u{301}' && *c != '\u{300}')
        .flat_map(char::to_lowercase)
        .map(|c| if c == 'ё' { 'е' } else { c })
        .collect()
}

pub fn ru_stem(w: &str) -> String {
    Stemmer::create(Algorithm::Russian).stem(w).into_owned()
}

impl Dict {
    pub fn load(path: &std::path::Path, ru: bool) -> Option<Self> {
        let name = path.file_name()?.to_string_lossy();
        let b = crate::store::mapped(path, &format!("dict/{name}"))?;
        Some(Self { r: crate::rbd::Rbd::parse(b)?, ru })
    }

    fn key(&self, i: usize) -> &str {
        self.r.key(i)
    }
    fn entry(&self, i: usize) -> Entry {
        Entry { word: self.key(i).to_owned(), def: self.r.def(i) }
    }
    fn exact(&self, w: &str) -> Option<usize> {
        self.r.exact(w)
    }
    /// Entries whose alias equals `a`.
    fn aliases(&self, a: &str) -> Vec<usize> {
        self.r.aliases(a)
    }

    /// Headword sharing the longest prefix with `w` (at least 60% of it), length within ±3 chars.
    fn by_prefix(&self, w: &str) -> Option<usize> {
        let chars: Vec<char> = w.chars().collect();
        let n = chars.len();
        let min = (n * 3).div_ceil(5).max(3);
        for k in (min..n).rev() {
            let p: String = chars[..k].iter().collect();
            let (mut lo, mut hi) = (0, self.r.len());
            while lo < hi {
                let m = (lo + hi) / 2;
                if self.key(m).as_bytes() < p.as_bytes() { lo = m + 1 } else { hi = m }
            }
            let best = (lo..self.r.len().min(lo + 200))
                .take_while(|&i| self.key(i).starts_with(&p))
                .filter(|&i| self.key(i).chars().count().abs_diff(n) <= 3)
                .min_by_key(|&i| (self.key(i).chars().count().abs_diff(n), self.key(i).len()));
            if best.is_some() {
                return best;
            }
        }
        None
    }

    pub fn lookup(&self, word: &str) -> Option<Entry> {
        let w = norm(word);
        if w.chars().count() < 2 {
            return None;
        }
        if let Some(i) = self.exact(&w) {
            return Some(self.entry(i));
        }
        if self.ru {
            let common = |k: &str| k.chars().zip(w.chars()).take_while(|(a, b)| a == b).count();
            let n = w.chars().count();
            let cap = word.starts_with(char::is_uppercase);
            // ranking: not longer than the tapped form ("перерыва" → "перерыв", not "перерывав"),
            // then the longest common prefix, then the shorter word
            let rank = |i: &usize| {
                let k = self.key(*i);
                let kn = k.chars().count();
                (kn <= n, common(k), std::cmp::Reverse(kn))
            };
            // a name (a capital mid-sentence) only reaches a headword no longer than itself:
            // "Приамурского" → "приамурский", but not "Кавказ" → "кавказит" or "Одессу" → "одессит"
            let fits = |i: &usize| !cap || self.key(*i).chars().count() <= n;
            // an inflected form listed in the dictionary ("домами" → "дом")
            if let Some(best) = self.aliases(&w).into_iter().filter(fits).max_by_key(rank) {
                return Some(self.entry(best));
            }
            if let Some(best) = self.aliases(&ru_stem(&w)).into_iter().filter(fits).max_by_key(rank) {
                return Some(self.entry(best));
            }
            // and is never guessed by its prefix
            if cap {
                return None;
            }
            // Snowball cuts "остров"/"острова" or "поселенец"/"поселенцы" differently:
            // fall back to the longest headword prefix of a similar length
            return self.by_prefix(&w).map(|i| self.entry(i));
        }
        if let Some(&i) = self.aliases(&w).first() {
            return Some(self.entry(i));
        }
        // WordNet morphy: strip a regular ending, look the base form up
        const RULES: [(&str, &str); 18] = [
            ("ses", "s"), ("xes", "x"), ("zes", "z"), ("ches", "ch"), ("shes", "sh"), ("men", "man"), ("ies", "y"),
            ("es", "e"), ("es", ""), ("ed", "e"), ("ed", ""), ("ing", "e"), ("ing", ""), ("er", ""), ("est", ""),
            ("er", "e"), ("est", "e"), ("s", ""),
        ];
        for (suf, rep) in RULES {
            if let Some(stem) = w.strip_suffix(suf)
                && stem.len() >= 2
                && let Some(i) = self.exact(&format!("{stem}{rep}"))
            {
                return Some(self.entry(i));
            }
        }
        // doubled consonant: "stopped" → "stop"
        for suf in ["ed", "ing", "er", "est"] {
            if let Some(stem) = w.strip_suffix(suf)
                && stem.len() >= 3
                && stem.as_bytes()[stem.len() - 1] == stem.as_bytes()[stem.len() - 2]
                && let Some(i) = self.exact(&stem[..stem.len() - 1])
            {
                return Some(self.entry(i));
            }
        }
        None
    }
}

/// Writes a dictionary file (used by the rb-dict converter): rbd.rs.
#[allow(dead_code)]
pub fn write(path: &std::path::Path, entries: Vec<(String, String)>, alias: Vec<(String, usize)>) -> std::io::Result<()> {
    crate::rbd::write(path, entries, alias)
}
