use rust_stemmers::Stemmer;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

// ---------------------------------------------------------------- dictionary (the format: feed_app/app/src/rbd.rs)
#[path = "../../../app/src/rbd.rs"]
#[allow(dead_code)]
mod rbd;

pub struct Dict {
    r: rbd::Rbd<'static>,
    ru: bool,
}
fn u16_at(b: &[u8], i: usize) -> usize {
    u16::from_le_bytes([b[i], b[i + 1]]) as usize
}
fn u32_at(b: &[u8], i: usize) -> usize {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize
}

/// Reads an uncompressed `assets/dict/<name>` entry directly from the APK (`RB_APK`),
/// avoiding duplicating 100+ MB of dictionaries on Android internal storage.
fn read_from_apk(p: &str) -> std::io::Result<Vec<u8>> {
    let apk = std::env::var("RB_APK").map_err(|_| std::io::Error::new(std::io::ErrorKind::NotFound, "RB_APK not set"))?;
    let name = Path::new(p)
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidInput, "bad dict path"))?;
    let want = format!("assets/dict/{name}");
    let mut f = std::fs::File::open(&apk)?;
    let len = f.metadata()?.len();
    let tail_len = len.min(65_557) as usize;
    f.seek(SeekFrom::End(-(tail_len as i64)))?;
    let mut tail = vec![0u8; tail_len];
    f.read_exact(&mut tail)?;

    // Locate End of Central Directory (PK\x05\x06) scanning backwards.
    let eocd = (0..=tail_len.saturating_sub(22))
        .rev()
        .find(|&i| tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06])
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::InvalidData, "EOCD not found"))?;
    let cd_size = u32_at(&tail, eocd + 12);
    let cd_off = u32_at(&tail, eocd + 16) as u64;

    f.seek(SeekFrom::Start(cd_off))?;
    let mut cd = vec![0u8; cd_size];
    f.read_exact(&mut cd)?;

    let mut pos = 0usize;
    while pos + 46 <= cd.len() {
        if cd[pos..pos + 4] != [0x50, 0x4b, 0x01, 0x02] {
            break;
        }
        let method = u16_at(&cd, pos + 10);
        let size = u32_at(&cd, pos + 24);
        let name_len = u16_at(&cd, pos + 28);
        let extra_len = u16_at(&cd, pos + 30);
        let comment_len = u16_at(&cd, pos + 32);
        let lfh_off = u32_at(&cd, pos + 42) as u64;
        if pos + 46 + name_len <= cd.len() && &cd[pos + 46..pos + 46 + name_len] == want.as_bytes() {
            if method != 0 {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "dict entry is compressed"));
            }
            let mut lfh = [0u8; 30];
            f.seek(SeekFrom::Start(lfh_off))?;
            f.read_exact(&mut lfh)?;
            let data_off = lfh_off + 30 + u16_at(&lfh, 26) as u64 + u16_at(&lfh, 28) as u64;
            f.seek(SeekFrom::Start(data_off))?;
            let mut buf = vec![0u8; size];
            f.read_exact(&mut buf)?;
            return Ok(buf);
        }
        pos += 46 + name_len + extra_len + comment_len;
    }
    Err(std::io::Error::new(std::io::ErrorKind::NotFound, format!("{want} not in APK")))
}

impl Dict {
    pub fn load(p: &str, ru: bool) -> Dict {
        let b = std::fs::read(p).or_else(|_| read_from_apk(p)).expect("dict");
        // loaded once per run: kept for its whole length
        let b: &'static [u8] = Box::leak(b.into_boxed_slice());
        Dict { r: rbd::Rbd::parse(b).expect("not a dictionary file"), ru }
    }
    pub fn len(&self) -> usize {
        self.r.len()
    }
    pub fn key(&self, i: usize) -> &str {
        self.r.key(i)
    }
    /// The definition (unpacked from its block; blocks are cached per thread).
    pub fn def(&self, i: usize) -> String {
        self.r.def(i)
    }
    fn exact(&self, w: &str) -> Option<usize> {
        self.r.exact(w)
    }
    fn aliases(&self, a: &str) -> Vec<usize> {
        self.r.aliases(a)
    }
    /// Headword of a word form, without guessing by prefix (that is level 1's job).
    pub fn lemma(&self, w: &str, st: &Stemmer) -> Option<usize> {
        if let Some(i) = self.exact(w) {
            return Some(i);
        }
        if self.ru {
            let common = |k: &str| k.chars().zip(w.chars()).take_while(|(a, b)| a == b).count();
            return self
                .aliases(&st.stem(w))
                .into_iter()
                .max_by_key(|&i| (common(self.key(i)), std::cmp::Reverse(self.key(i).chars().count())));
        }
        if let Some(&i) = self.aliases(w).first() {
            return Some(i);
        }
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
                return Some(i);
            }
        }
        for suf in ["ed", "ing", "er", "est"] {
            if let Some(stem) = w.strip_suffix(suf)
                && stem.len() >= 3
                && stem.as_bytes()[stem.len() - 1] == stem.as_bytes()[stem.len() - 2]
                && let Some(i) = self.exact(&stem[..stem.len() - 1])
            {
                return Some(i);
            }
        }
        None
    }
}
