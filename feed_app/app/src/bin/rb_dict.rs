//! Builds the popup dictionaries once:
//!   data/dict/ru.bin    from Russian Wiktionary (kaikki.org ruwiktionary raw-wiktextract-data.jsonl),
//!   data/dict/ru_en.tsv lemma → English translations, from the same pass,
//!   data/dict/en.bin    from WordNet 3.0 (index.*, data.*, *.exc).
//! usage: rb-dict ru <wiktextract.jsonl | -> <out_dir>      (the .gz is fed through zcat: `zcat x.gz | rb-dict ru - out`)
//!        rb-dict en <wordnet_dir> <out_dir>

#[allow(dead_code)]
#[path = "../dict.rs"]
mod dict;
#[allow(dead_code)]
#[path = "../store.rs"]
mod store;
#[allow(dead_code)]
#[path = "../rbd.rs"]
mod rbd;

use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() == 4 && a[1] == "convert" {
        return convert(Path::new(&a[2]), Path::new(&a[3]));
    }
    if a.len() == 6 && a[1] == "compare" {
        return compare(Path::new(&a[2]), Path::new(&a[3]), Path::new(&a[4]), a[5] == "ru");
    }
    if a.len() != 4 || !matches!(a[1].as_str(), "ru" | "en") {
        eprintln!("usage: rb-dict ru <wiktextract.jsonl | -> <out_dir>\n       rb-dict en <wordnet_dir> <out_dir>");
        std::process::exit(2);
    }
    let out = Path::new(&a[3]);
    fs::create_dir_all(out).expect("out dir");
    if a[1] == "ru" {
        ru(&a[2], out);
    } else {
        en(Path::new(&a[2]), &out.join("en.bin"));
    }
}

/// `rb-dict convert old.bin new.bin`: any dictionary file into the current format (rbd.rs).
fn convert(src: &Path, dst: &Path) {
    let b = fs::read(src).expect("read");
    let r = rbd::Rbd::parse(&b).expect("not a dictionary");
    let entries: Vec<(String, String)> = (0..r.len()).map(|i| (r.key(i).to_owned(), r.def(i))).collect();
    let forms = r.all_forms();
    dict::write(dst, entries, forms).expect("write");
    eprintln!("{} → {}: {} → {} bytes", src.display(), dst.display(), b.len(), fs::metadata(dst).map_or(0, |m| m.len()));
}

/// `rb-dict compare old.bin new.bin words.txt ru|en`: the same answers from both files
/// for every word (one per line), and the lookup time of the new one.
fn compare(old: &Path, new: &Path, words: &Path, ru: bool) {
    let (a, b) = (dict::Dict::load(old, ru).expect("old"), dict::Dict::load(new, ru).expect("new"));
    let words: Vec<String> = fs::read_to_string(words).expect("words").lines().map(str::to_owned).filter(|w| !w.is_empty()).collect();
    let (mut same, mut found, mut worst) = (0, 0, 0.0f64);
    let t = std::time::Instant::now();
    for w in &words {
        let t1 = std::time::Instant::now();
        let y = b.lookup(w);
        worst = worst.max(t1.elapsed().as_secs_f64());
        let x = a.lookup(w);
        match (&x, &y) {
            (Some(x), Some(y)) if x.word == y.word && x.def == y.def => same += 1,
            (None, None) => same += 1,
            _ => eprintln!("DIFF {w}: {:?} vs {:?}", x.as_ref().map(|e| &e.word), y.as_ref().map(|e| &e.word)),
        }
        found += y.is_some() as usize;
    }
    let total = t.elapsed().as_secs_f64();
    println!("{} words: {same} the same, {found} found; old+new {:.1} ms in all, new worst {:.2} ms", words.len(), total * 1000.0, worst * 1000.0);
    assert_eq!(same, words.len(), "answers differ");
}

// ------------------------------------------------------------ Russian Wiktionary

#[derive(serde::Deserialize)]
struct WEntry {
    #[serde(default)]
    word: String,
    #[serde(default)]
    lang_code: String,
    #[serde(default)]
    pos: String,
    #[serde(default)]
    senses: Vec<WSense>,
    #[serde(default)]
    forms: Vec<WForm>,
    #[serde(default)]
    translations: Vec<WTrans>,
}

#[derive(serde::Deserialize)]
struct WSense {
    #[serde(default)]
    glosses: Vec<String>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    raw_tags: Vec<String>,
    #[serde(default)]
    form_of: Option<serde_json::Value>,
    #[serde(default)]
    alt_of: Option<serde_json::Value>,
    #[serde(default)]
    translations: Vec<WTrans>,
}

#[derive(serde::Deserialize)]
struct WForm {
    #[serde(default)]
    form: String,
}

#[derive(serde::Deserialize)]
struct WTrans {
    #[serde(default)]
    word: String,
    #[serde(default)]
    lang_code: String,
}

/// English sense tags → the usual Russian dictionary labels.
const LABELS: [(&str, &str); 18] = [
    ("colloquial", "разг."), ("obsolete", "устар."), ("dated", "устар."), ("archaic", "арх."), ("figuratively", "перен."),
    ("rare", "редк."), ("slang", "жарг."), ("jargon", "жарг."), ("historical", "ист."), ("vulgar", "вульг."),
    ("humorous", "шутл."), ("ironic", "ирон."), ("poetic", "поэт."), ("literary", "книжн."), ("bookish", "книжн."),
    ("dialectal", "обл."), ("pejorative", "неодобр."), ("offensive", "бран."),
];

/// Wiki markup leftovers out, spaces collapsed.
fn clean_gloss(g: &str) -> String {
    let mut s = String::with_capacity(g.len());
    let mut rest = g;
    // {{template}} out
    while let Some(i) = rest.find("{{") {
        s.push_str(&rest[..i]);
        rest = rest[i..].find("}}").map_or("", |j| &rest[i + j + 2..]);
    }
    s.push_str(rest);
    // [[a|b]] → b, [[a]] → a
    let mut out = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(i) = rest.find("[[") {
        out.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        match after.find("]]") {
            Some(j) => {
                let inner = &after[..j];
                out.push_str(inner.rsplit('|').next().unwrap_or(inner));
                rest = &after[j + 2..];
            }
            None => rest = after,
        }
    }
    out.push_str(rest);
    let out = out.replace("'''", "").replace("''", "").replace(['◆', '\u{a0}'], " ");
    let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
    out.trim().trim_matches([';', ',', ':', ' ']).trim().to_owned()
}

/// A sense that only points to another form of a word ("форма …", "мн. ч. от …").
fn points_to_form(g: &str) -> bool {
    let l = g.to_lowercase();
    l.starts_with("форма ") || l.starts_with("формы ") || l.starts_with("мн. ч. от") || l.starts_with("ед. ч. от")
        || l.contains(" ч. от ") || (l.starts_with("уменьш.-ласк. форма") && l.split_whitespace().count() <= 4)
        || l.starts_with("действительное причастие") || l.starts_with("страдательное причастие")
        || l.starts_with("деепричастие ") || l.starts_with("причастие ")
        || l.starts_with("действ. прич") || l.starts_with("страд. прич") || l.starts_with("прич. ") || l.starts_with("деепр. ")
}

/// The word a form-pointing sense points to: its form_of/alt_of target, or the last word after " от ".
fn pointed_word(s: &WSense) -> Option<String> {
    let from_field = |v: &Option<serde_json::Value>| {
        v.as_ref()?.as_array()?.first()?.get("word")?.as_str().map(str::to_owned)
    };
    if let Some(w) = from_field(&s.form_of).or_else(|| from_field(&s.alt_of)) {
        return Some(w);
    }
    let g = clean_gloss(&s.glosses.join("; "));
    if !points_to_form(&g) {
        return None;
    }
    let tail = g.rsplit(" от ").next().filter(|_| g.contains(" от "))?;
    let w = tail.split([',', ';', ' ']).next()?.trim_matches(|c: char| !c.is_alphabetic() && c != '\u{301}');
    (!w.is_empty()).then(|| w.to_owned())
}

fn sense_text(s: &WSense) -> Option<String> {
    if s.form_of.is_some() || s.alt_of.is_some() || s.tags.iter().any(|t| matches!(t.as_str(), "form-of" | "alt-of" | "no-gloss")) {
        return None;
    }
    let g = clean_gloss(&s.glosses.join("; "));
    if g.is_empty() || g == "?" || g.chars().all(|c| !c.is_alphabetic()) || points_to_form(&g) {
        return None;
    }
    let mut pre: Vec<String> = Vec::new();
    for t in &s.tags {
        if let Some((_, l)) = LABELS.iter().find(|(k, _)| k == t)
            && !g.contains(l)
            && !pre.iter().any(|p| p == l)
        {
            pre.push((*l).to_owned());
        }
    }
    for r in &s.raw_tags {
        let r = r.trim().trim_matches([',', ';', ' ']);
        if r.chars().count() >= 3 && r.chars().count() <= 30 && r.starts_with(char::is_alphabetic) && r != "или" && !g.contains(r) {
            pre.push(format!("({r})"));
        }
    }
    Some(if pre.is_empty() { g } else { format!("{} {g}", pre.join(" ")) })
}

/// Only plain word forms become aliases: letters and inner hyphens.
fn plain_form(f: &str) -> bool {
    !f.is_empty() && !f.contains(' ') && f.chars().all(|c| c.is_alphabetic() || c == '-') && !f.starts_with('-') && !f.ends_with('-')
}

/// A sense cut to about `max` chars at a word boundary.
fn cut(t: &str, max: usize) -> String {
    if t.chars().count() <= max {
        return t.to_owned();
    }
    let end = t.char_indices().nth(max).map_or(t.len(), |(i, _)| i);
    let head = &t[..end];
    let head = head.rfind(' ').map_or(head, |k| &head[..k]);
    format!("{}…", head.trim_end_matches([',', ';', ':', ' ', '(', '—', '-']))
}

/// One Wiktionary entry of a headword: its part of speech, whether it is capitalised, its senses.
struct Part {
    pos: String,
    cap: bool,
    senses: Vec<String>,
}

const SENSES: usize = 3;
const SENSE_CHARS: usize = 200;

fn ru(src: &str, out: &Path) {
    let t0 = std::time::Instant::now();
    let input: Box<dyn BufRead> = if src == "-" {
        Box::new(BufReader::with_capacity(1 << 20, std::io::stdin()))
    } else {
        Box::new(BufReader::with_capacity(1 << 20, fs::File::open(src).expect("wiktextract jsonl")))
    };
    let mut parts: BTreeMap<String, Vec<Part>> = BTreeMap::new();
    let mut forms: Vec<(String, String)> = Vec::new(); // (form, lemma key)
    // a headword whose senses only point to another word (participle → verb, form → lemma)
    let mut points: HashMap<String, String> = HashMap::new();
    let mut tr: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let (mut lines, mut ru_entries, mut bad) = (0usize, 0usize, 0usize);
    for line in input.lines() {
        let Ok(line) = line else { break };
        lines += 1;
        if !line.contains("\"lang_code\": \"ru\"") && !line.contains("\"lang_code\":\"ru\"") {
            continue;
        }
        let e: WEntry = match serde_json::from_str(&line) {
            Ok(e) => e,
            Err(_) => {
                bad += 1;
                continue;
            }
        };
        if e.lang_code != "ru" || e.word.trim().is_empty() {
            continue;
        }
        ru_entries += 1;
        let key = dict::norm(e.word.trim());
        // headwords: a Cyrillic word, no phrases, no prefixes/suffixes, nothing huge
        if key.starts_with('-') || key.ends_with('-') || key.contains(' ') || key.chars().count() > 30
            || !key.chars().any(|c| ('а'..='я').contains(&c))
        {
            continue;
        }
        let senses: Vec<String> = e.senses.iter().filter_map(sense_text).map(|t| cut(&t, SENSE_CHARS)).collect();
        if !senses.is_empty() {
            parts.entry(key.clone()).or_default().push(Part { pos: e.pos.clone(), cap: e.word.starts_with(char::is_uppercase), senses });
        }
        for s in &e.senses {
            if let Some(t) = pointed_word(s) {
                let t = dict::norm(&t);
                if t != key {
                    points.entry(key.clone()).or_insert(t);
                }
            }
        }
        for f in &e.forms {
            let n = dict::norm(f.form.trim());
            if n != key && plain_form(&n) {
                forms.push((n, key.clone()));
            }
        }
        let en = e.translations.iter().chain(e.senses.iter().flat_map(|s| s.translations.iter()));
        for t in en.filter(|t| t.lang_code == "en") {
            let w = t.word.trim();
            if !w.is_empty() {
                let l = tr.entry(key.clone()).or_default();
                if !l.iter().any(|x| x == w) {
                    l.push(w.to_owned());
                }
            }
        }
    }
    // proper nouns only (surnames, first names, cities, rivers: pos "name", or a capitalised noun
    // such as "Москва") are not shipped; a word that also has a common sense stays ("роза")
    let proper = |p: &Part| p.pos == "name" || (p.cap && p.pos == "noun");
    let n_parts = parts.len();
    parts.retain(|_, ps| !ps.iter().all(proper));
    let n_proper = n_parts - parts.len();
    let entries: Vec<(String, String)> = parts
        .into_iter()
        .map(|(k, mut ps)| {
            // a lowercase headword before a capitalised homonym ("близкий" before the island "Близкий");
            // a substantivised adjective (noun + adjective of the same spelling: "дорогой") reads
            // as the adjective first; otherwise Wiktionary's order
            let substantivised = ps.iter().any(|p| p.pos == "noun") && ps.iter().any(|p| p.pos == "adj");
            ps.sort_by_key(|p| (p.cap, substantivised && p.pos == "noun"));
            let mut v: Vec<String> = Vec::new();
            for t in ps.into_iter().flat_map(|p| p.senses) {
                if v.len() < SENSES && !v.contains(&t) {
                    v.push(t);
                }
            }
            (k, v.join("\n"))
        })
        .collect();
    let pos_of: HashMap<&str, usize> = entries.iter().enumerate().map(|(i, (k, _))| (k.as_str(), i)).collect();
    let stems: Vec<(String, usize)> = entries.iter().enumerate().map(|(i, (k, _))| (dict::ru_stem(k), i)).collect();
    // candidate form aliases: listed forms, and participles/forms that point to another headword
    let target = |lemma: &str| {
        pos_of.get(lemma).copied().or_else(|| points.get(lemma).and_then(|t| pos_of.get(t.as_str()).copied()))
    };
    let mut cand: Vec<(String, usize)> = forms.iter().filter_map(|(f, l)| Some((f.clone(), target(l)?))).collect();
    for (w, t) in &points {
        if !pos_of.contains_key(w.as_str())
            && let Some(&i) = pos_of.get(t.as_str())
        {
            cand.push((w.clone(), i));
        }
    }
    drop(forms);
    cand.sort();
    cand.dedup();
    // keep a form only when the lookup without it would not reach the same headword:
    // build the dictionary with stems only, ask it, write the final one with what it misses
    let tmp = out.join("ru.bin.stems");
    dict::write(&tmp, entries.clone(), stems.clone()).expect("write stems");
    let keep: Vec<(String, usize)> = {
        let d = dict::Dict::load(&tmp, true).expect("load stems");
        let missed: std::collections::HashSet<&str> = cand
            .iter()
            .filter(|(f, i)| {
                // a form that is a headword itself is found by the exact match and must stay so
                !pos_of.contains_key(f.as_str()) && d.lookup(f).is_none_or(|e| e.word != entries[*i].0)
            })
            .map(|(f, _)| f.as_str())
            .collect();
        // an ambiguous form ("берегу": берег / беречь) keeps all its headwords, or the exact
        // alias match would hide the one the stem used to find
        cand.iter().filter(|(f, _)| missed.contains(f.as_str())).cloned().collect()
    };
    let _ = fs::remove_file(&tmp);
    let (n_cand, n_keep) = (cand.len(), keep.len());
    drop(pos_of);
    let n = entries.len();
    let mut alias = stems;
    alias.extend(keep);
    let dst = out.join("ru.bin");
    dict::write(&dst, entries, alias).expect("write ru");
    let mut f = std::io::BufWriter::new(fs::File::create(out.join("ru_en.tsv")).expect("ru_en.tsv"));
    for (k, v) in &tr {
        writeln!(f, "{k}\t{}", v.join("; ")).expect("write ru_en");
    }
    f.flush().expect("write ru_en");
    eprintln!(
        "ru: {lines} lines, {ru_entries} Russian entries ({bad} unreadable), {n_proper} proper-noun-only words dropped → {n} words, {n} stems + {n_keep} of {n_cand} form aliases kept, {} ru_en pairs, {:.1}s → {}",
        tr.len(),
        t0.elapsed().as_secs_f32(),
        dst.display()
    );
}

// ------------------------------------------------------------ WordNet

/// WordNet: senses in index order (most frequent first), up to 4 per word over all parts of speech.
fn en(wn: &Path, dst: &Path) {
    let mut words: BTreeMap<String, Vec<(usize, Vec<String>)>> = BTreeMap::new();
    for (pos, tag) in [("noun", "n."), ("verb", "v."), ("adj", "adj."), ("adv", "adv.")] {
        let data = fs::read_to_string(wn.join(format!("data.{pos}"))).expect("data");
        let mut gloss: std::collections::HashMap<&str, String> = Default::default();
        for l in data.lines().filter(|l| !l.starts_with("  ")) {
            if let Some((h, g)) = l.split_once(" | ") {
                let off = h.split(' ').next().unwrap_or("");
                // the definition is the part before the quoted examples
                let def = g.split("; \"").next().unwrap_or(g).trim().trim_end_matches(';').to_owned();
                gloss.insert(off, def);
            }
        }
        let index = fs::read_to_string(wn.join(format!("index.{pos}"))).expect("index");
        for l in index.lines().filter(|l| !l.starts_with("  ")) {
            let f: Vec<&str> = l.split(' ').filter(|x| !x.is_empty()).collect();
            if f.len() < 4 {
                continue;
            }
            let lemma = f[0].replace('_', " ");
            let synsets = f[2].parse::<usize>().unwrap_or(0);
            let tagged = f.get(f.len() - synsets - 1).and_then(|x| x.parse::<usize>().ok()).unwrap_or(0);
            let gs: Vec<String> = f[f.len() - synsets..].iter().filter_map(|off| gloss.get(off)).take(3).map(|g| format!("{tag} {g}")).collect();
            words.entry(lemma).or_default().push((tagged, gs));
        }
    }
    // the part of speech used most often in texts first ("went" is a verb before a noun)
    let entries: Vec<(String, String)> = words
        .into_iter()
        .map(|(k, mut v)| {
            v.sort_by_key(|(t, _)| std::cmp::Reverse(*t));
            (k, v.into_iter().flat_map(|(_, g)| g).take(4).collect::<Vec<_>>().join("\n"))
        })
        .filter(|(_, d)| !d.is_empty())
        .collect();
    let pos_of: std::collections::HashMap<&str, usize> = entries.iter().enumerate().map(|(i, (k, _))| (k.as_str(), i)).collect();
    let mut alias = Vec::new();
    for x in ["noun", "verb", "adj", "adv"] {
        for l in fs::read_to_string(wn.join(format!("{x}.exc"))).unwrap_or_default().lines() {
            let mut it = l.split(' ');
            if let (Some(form), Some(base)) = (it.next(), it.next())
                && let Some(&i) = pos_of.get(base.replace('_', " ").as_str())
            {
                alias.push((form.replace('_', " "), i));
            }
        }
    }
    let n = entries.len();
    dict::write(dst, entries, alias).expect("write en");
    eprintln!("en: {n} words → {}", dst.display());
}
