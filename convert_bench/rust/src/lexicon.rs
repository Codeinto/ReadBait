//! Is this a word? For choosing between a text layer and OCR on a scanned page.
//!
//! Two sources: the words of the book itself (a word seen on several pages is
//! real: names, terms) and the app's dictionaries `feed_app/data/dict/{en,ru}.bin`
//! (RBD1/RBD2, headwords only: they are stored uncompressed and sorted, so a
//! binary search needs no decompression). Inflected forms: regular English
//! endings, a Russian headword sharing the stem. On the phone the dictionaries
//! are stored uncompressed in the APK (`assets/dict/*.bin`): the app passes its
//! path in `RB_APK` and they are read from there. Without them only the book's
//! own words are used.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Small words the dictionaries leave out (WordNet has no pronouns or
/// prepositions; Wiktionary forms are not all in the headwords).
const FUNCTION_WORDS: &str = "a about above across after again against all almost along already also although always am among an and another any anybody anyone anything anyway anywhere are around as at be because been before behind being below beneath beside besides between beyond both but by can cannot could did do does doing done down during each either else enough etc even ever every everyone everything few for from further had has have having he her here hers herself him himself his how however i if in into is it its itself just least less let like may me might mine more most much must my myself neither never no nobody none nor not nothing now of off often on once one only onto or other others otherwise our ours ourselves out over own per rather same several shall she should since so some somebody someone something sometimes such than that the their theirs them themselves then there therefore these they this those though through throughout thus till to together too toward towards under unless until unto up upon us very via was we were what whatever when whenever where whereas wherever whether which while who whoever whole whom whose why will with within without would yet you your yours yourself yourselves и в во не что он на я с со как а то все она так его но да ты к у же вы за бы по только ее мне было вот от меня еще нет о из ему теперь когда даже ну вдруг ли если уже или ни быть был него до вас нибудь опять уж вам ведь там потом себя ничего ей может они тут где есть надо ней для мы тебя их чем была сам чтоб без будто чего раз тоже себе под будет ж тогда кто этот того потому этого какой совсем ним здесь этом один почти мой тем чтобы нее сейчас были куда зачем всех никогда можно при наконец два об другой хоть после над больше тот через эти нас про всего них какая много разве три эту моя впрочем хорошо свою этой перед иногда лучше чуть том нельзя такой им более всегда конечно всю между это также этих которые который которая которое которых которой котором которым его ее их также либо однако";

pub struct Lexicon {
    doc: HashMap<String, u32>,
    dicts: Vec<Vec<u8>>,
}

fn u32_at(b: &[u8], i: usize) -> usize {
    u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]) as usize
}

/// Headword `i` of an RBD file (the layouts of feed_app/app/src/rbd.rs).
fn key(b: &[u8], i: usize) -> &[u8] {
    let p = if &b[..4] == b"RBD1" { 12 + i * 16 } else { 28 + i * 8 };
    let (off, len) = (u32_at(b, p), u32_at(b, p + 4));
    b.get(off..off + len).unwrap_or(b"")
}

fn n_keys(b: &[u8]) -> usize {
    u32_at(b, 4)
}

fn lower_bound(b: &[u8], w: &[u8]) -> usize {
    let (mut lo, mut hi) = (0, n_keys(b));
    while lo < hi {
        let m = (lo + hi) / 2;
        if key(b, m) < w { lo = m + 1 } else { hi = m }
    }
    lo
}

/// Lowercase, ё → е, letters and inner hyphens/apostrophes only.
pub fn norm(w: &str) -> String {
    w.trim_matches(|c: char| !c.is_alphanumeric())
        .chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'ё' => 'е',
            '’' | '‘' | '´' | 'ʼ' => '\'',
            c => c,
        })
        .collect()
}

/// The folder with en.bin / ru.bin: `RB_DICT_DIR`, else `feed_app/data/dict` above
/// the binary or the current folder.
fn dict_dir() -> Option<PathBuf> {
    if let Ok(d) = std::env::var("RB_DICT_DIR") {
        return Some(PathBuf::from(d));
    }
    let mut starts = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        starts.push(exe);
    }
    if let Ok(cwd) = std::env::current_dir() {
        starts.push(cwd);
    }
    starts.iter().flat_map(|s| s.ancestors()).map(|a| a.join("feed_app/data/dict")).find(|d| d.join("en.bin").is_file() || d.join("ru.bin").is_file())
}

impl Lexicon {
    /// The book's words (`texts`: its text and text-layer pages) and the dictionaries.
    pub fn new<'a>(texts: impl IntoIterator<Item = &'a str>) -> Self {
        let mut doc: HashMap<String, u32> = HashMap::new();
        for t in texts {
            for w in t.split_whitespace() {
                let w = norm(w);
                if w.chars().count() >= 2 && w.chars().all(|c| c.is_alphabetic() || c == '-' || c == '\'') {
                    *doc.entry(w).or_default() += 1;
                }
            }
        }
        let mut dicts = dict_dir().map(|d| Self::load(&d)).unwrap_or_default();
        if dicts.is_empty()
            && let Ok(apk) = std::env::var("RB_APK")
        {
            dicts = Self::load_apk(Path::new(&apk));
        }
        Lexicon { doc, dicts }
    }

    /// Only these words (tests, or no book text at hand).
    pub fn from_words(words: &[&str]) -> Self {
        Lexicon { doc: words.iter().map(|w| (norm(w), 99)).collect(), dicts: Vec::new() }
    }

    fn load(dir: &Path) -> Vec<Vec<u8>> {
        ["en.bin", "ru.bin"]
            .iter()
            .filter_map(|f| std::fs::read(dir.join(f)).ok())
            .filter(|b| b.len() >= 28 && (&b[..4] == b"RBD1" || &b[..4] == b"RBD2"))
            .collect()
    }

    /// `assets/dict/{en,ru}.bin` of the APK: stored entries, read in place.
    fn load_apk(apk: &Path) -> Vec<Vec<u8>> {
        use std::io::{Read, Seek, SeekFrom};
        let Ok(f) = std::fs::File::open(apk) else { return Vec::new() };
        let Ok(mut zip) = zip::ZipArchive::new(f) else { return Vec::new() };
        let mut out = Vec::new();
        for name in ["assets/dict/en.bin", "assets/dict/ru.bin"] {
            let Ok(e) = zip.by_name(name) else { continue };
            if e.compression() != zip::CompressionMethod::Stored {
                continue;
            }
            let (Some(start), size) = (e.data_start(), e.size()) else { continue };
            drop(e);
            let Ok(mut f) = std::fs::File::open(apk) else { continue };
            let mut b = vec![0u8; size as usize];
            if f.seek(SeekFrom::Start(start)).is_ok() && f.read_exact(&mut b).is_ok() && b.len() >= 28 && (&b[..4] == b"RBD1" || &b[..4] == b"RBD2") {
                out.push(b);
            }
        }
        out
    }

    pub fn has_dicts(&self) -> bool {
        !self.dicts.is_empty()
    }

    fn in_dict(&self, w: &str) -> bool {
        let wb = w.as_bytes();
        self.dicts.iter().any(|b| {
            let i = lower_bound(b, wb);
            i < n_keys(b) && key(b, i) == wb
        })
    }

    /// `w` (any case, with punctuation around) is a word: numbers count as words,
    /// so do the book's repeated words and dictionary words or their forms.
    pub fn is_word(&self, w: &str) -> bool {
        let n = norm(w);
        if n.is_empty() {
            return true; // punctuation only: nothing to judge
        }
        if n.chars().any(|c| c.is_ascii_digit()) {
            return n.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | ',' | '-' | '%'));
        }
        if !n.chars().all(|c| c.is_alphabetic() || c == '-' || c == '\'') {
            return false;
        }
        let len = n.chars().count();
        if len == 1 {
            return "aiovsykуяиоавск".contains(n.as_str());
        }
        if self.doc.get(&n).is_some_and(|&k| k >= 3) || self.in_dict(&n) || FUNCTION_WORDS.split_whitespace().any(|f| f == n) {
            return true;
        }
        if n.contains('-') && n.split('-').all(|p| p.is_empty() || self.is_word(p)) {
            return true;
        }
        self.form_in_dict(&n, true)
    }

    /// `is_word` for a word made up (a guess at a misread one): a doubled
    /// consonant before an ending is not taken off («calffly» is not «calf»).
    pub fn is_word_strict(&self, w: &str) -> bool {
        let n = norm(w);
        if n.is_empty() || n.chars().any(|c| !c.is_alphabetic() && c != '-' && c != '\'') {
            return false;
        }
        if n.contains('-') {
            return n.split('-').all(|p| !p.is_empty() && self.is_word_strict(p));
        }
        n.chars().count() >= 2
            && (self.doc.get(&n).is_some_and(|&k| k >= 3) || self.in_dict(&n) || FUNCTION_WORDS.split_whitespace().any(|f| f == n) || self.form_in_dict(&n, false))
    }

    /// An inflected form of a headword. English: the regular endings taken off
    /// (with the «e» or the doubled consonant they ate). Russian: a headword with
    /// the same stem, the word less its last 1–3 letters, and an ending of at most 4.
    fn form_in_dict(&self, n: &str, doubled: bool) -> bool {
        let chars: Vec<char> = n.chars().collect();
        let len = chars.len();
        if chars.iter().any(|c| ('\u{400}'..='\u{4FF}').contains(c)) {
            return (1..=3).any(|k| {
                len >= k + 4 && {
                    let stem: String = chars[..len - k].iter().collect();
                    let sb = stem.as_bytes();
                    self.dicts.iter().any(|b| {
                        let i = lower_bound(b, sb);
                        i < n_keys(b) && key(b, i).starts_with(sb) && key(b, i).len() <= sb.len() + 8
                    })
                }
            });
        }
        for suf in ["'s", "s", "es", "ed", "ing", "er", "est", "ly", "ies", "ied"] {
            let Some(base) = n.strip_suffix(suf) else { continue };
            if base.chars().count() < 2 {
                continue;
            }
            let mut cands = vec![base.to_string(), format!("{base}e")];
            if suf.starts_with('i') {
                cands.push(format!("{base}y"));
            }
            let bc: Vec<char> = base.chars().collect();
            if doubled && bc.len() >= 3 && bc[bc.len() - 1] == bc[bc.len() - 2] {
                cands.push(bc[..bc.len() - 1].iter().collect());
            }
            if cands.iter().any(|c| self.in_dict(c) || self.doc.get(c).is_some_and(|&k| k >= 3)) {
                return true;
            }
        }
        false
    }

    /// Share of real words among the words of `line` (1.0 for no words).
    pub fn score(&self, line: &str) -> (usize, usize) {
        let mut good = 0;
        let mut all = 0;
        for w in line.split_whitespace() {
            if norm(w).is_empty() {
                continue;
            }
            all += 1;
            if self.is_word(w) {
                good += 1;
            }
        }
        (good, all)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn book_words_and_numbers() {
        let lx = Lexicon { doc: [("texttiling".to_string(), 5)].into_iter().collect(), dicts: Vec::new() };
        assert!(lx.is_word("TextTiling,"));
        assert!(lx.is_word("1997"));
        assert!(lx.is_word("(12)"));
        assert!(!lx.is_word("I5"));
        assert!(!lx.is_word("ieldf"));
        assert!(lx.is_word("a"));
        assert!(!lx.is_word("q"));
    }

    #[test]
    fn dictionaries_when_present() {
        let lx = Lexicon::new([""]);
        if !lx.has_dicts() {
            return; // no feed_app/data/dict here
        }
        for w in ["technique", "shows", "varying", "boundaries", "показывает", "устройства"] {
            assert!(lx.is_word(w), "{w}");
        }
        for w in ["techniquefor", "ieldf", "rethat", "technigue"] {
            assert!(!lx.is_word(w), "{w}");
        }
    }
}
