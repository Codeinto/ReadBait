//! Graphs stored where they belong: one dictionary graph, one small graph per book.
//! Choosing a topic builds nothing: the spread walks the dictionary graph and the book graphs as they are.
//!
//! rb_topic dict  <dict dir> <out dict.graph>
//! rb_topic stop  <cards.json> <out stop.txt> [from=to]              function words, once per language resources
//! rb_topic book  <cards.json> <dict dir> <stop.txt> <out dir> [from=to]  every book -> <out dir>/<name>.graph
//! rb_topic topic <dict dir> <dict.graph> <books dir> <out.json> <topic[,topic]>
//! rb_topic card  <dict dir> <stop.txt> <text file> <out.json> [book.graph]  one text's concepts (collection constellations)

use super::*;
use std::path::Path;

/// Concept key shared by every file: a dictionary headword (lang in bit 30) or, outside the dictionary, the word itself.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum Key {
    Head(u32),
    Word(String),
}
fn head(l: usize, h: u32) -> u32 {
    h | ((l as u32) << 30)
}

const STOP_DEF: [&str; 22] = ["adj", "adv", "ирон", "разг", "устар", "книжн", "прост", "перен", "что", "чем", "кто", "или", "для", "кого", "кому", "чего", "the", "and", "with", "from", "that", "which"];

fn load_dicts(dir: &str) -> [Dict; 2] {
    [Dict::load(&format!("{dir}/en.bin"), false), Dict::load(&format!("{dir}/ru.bin"), true)]
}
fn stemmer(l: usize) -> Stemmer {
    Stemmer::create(if l == 1 { Algorithm::Russian } else { Algorithm::English })
}

// ================================================================ dictionary graph (whole dictionary, built once)
pub fn dict_graph(dict_dir: &str, out: &str) {
    let t0 = Instant::now();
    let dicts = load_dicts(dict_dir);
    let mut e: Vec<(u32, u32, f32)> = Vec::new();
    for l in 0..2 {
        let d = &dicts[l];
        let per: Vec<(Vec<u32>, Vec<u32>, Vec<u32>)> = (0..d.len() as u32)
            .into_par_iter()
            .map_init(|| (stemmer(l), String::new()), |(st, buf), h| {
                let def = d.def(h as usize);
                let mut links = Vec::new();
                let mut ws = Vec::new();
                each_word(&def, buf, |w| ws.push(w.to_string()));
                for w in &ws {
                    if (!w.is_ascii()) == (l == 1)
                        && let Some(x) = d.lemma(w, st).map(|i| i as u32)
                        && x != h
                    {
                        links.push(x);
                    }
                }
                links.sort_unstable();
                links.dedup();
                let (mut close, mut defw) = (Vec::new(), Vec::new());
                for line in def.lines() {
                    let mut lw: Vec<u32> = Vec::new();
                    each_word(line, buf, |w| {
                        if !STOP_DEF.contains(&w)
                            && let Some(x) = d.lemma(w, st).map(|i| i as u32)
                            && x != h
                        {
                            lw.push(x)
                        }
                    });
                    if (1..=3).contains(&lw.len()) {
                        close.extend_from_slice(&lw);
                    }
                    defw.extend(lw);
                }
                defw.sort_unstable();
                defw.dedup();
                (links, close, defw)
            })
            .collect();
        let mut syn: FxHashMap<u64, f32> = FxHashMap::default();
        let mut inv: FxHashMap<u32, Vec<u32>> = FxHashMap::default();
        for (h, (links, close, defw)) in per.into_iter().enumerate() {
            let h = h as u32;
            for x in links {
                e.push((head(l, h), head(l, x), 0.3));
                e.push((head(l, x), head(l, h), 0.3));
            }
            for x in close {
                let v = syn.entry(pair(h, x)).or_default();
                *v = v.max(0.6);
            }
            for x in defw {
                inv.entry(x).or_default().push(h);
            }
        }
        let mut shared: Vec<u64> = Vec::new();
        for hs in inv.values() {
            if (2..=30).contains(&hs.len()) {
                for i in 0..hs.len() {
                    for k in i + 1..hs.len() {
                        shared.push(pair(hs[i], hs[k]));
                    }
                }
            }
        }
        shared.par_sort_unstable();
        for (p, c) in runs(&shared) {
            if c >= 2 {
                let v = syn.entry(p).or_default();
                *v = v.max(0.5 * (c as f32 / 3.0).min(1.0));
            }
        }
        for (p, s) in syn {
            let (a, b) = (head(l, (p >> 32) as u32), head(l, p as u32));
            e.push((a, b, 0.6 * s));
            e.push((b, a, 0.6 * s));
        }
    }
    // a definition link counted from both heads is one link
    e.par_sort_unstable_by(|x, y| (x.0, x.1).cmp(&(y.0, y.1)).then(y.2.partial_cmp(&x.2).unwrap()));
    let mut rows: Vec<(u32, Vec<(u32, u8)>)> = Vec::new();
    let mut i = 0;
    while i < e.len() {
        let a = e[i].0;
        let mut row = Vec::new();
        while i < e.len() && e[i].0 == a {
            let b = e[i].1;
            let (mut w, mut dl) = (0f32, false);
            while i < e.len() && e[i].0 == a && e[i].1 == b {
                if e[i].2 == 0.3 {
                    if !dl {
                        w += 0.3;
                    }
                    dl = true;
                } else {
                    w += e[i].2;
                }
                i += 1;
            }
            row.push((b, ((w.min(1.0) * 255.0).round() as u8).max(1)));
        }
        rows.push((a, row));
    }
    let mut w = W::new(b"RBD1");
    w.u(rows.len() as u64);
    let mut prev = 0;
    for (k, (a, row)) in rows.iter().enumerate() {
        w.u(if k == 0 { *a } else { a - prev - 1 } as u64);
        prev = *a;
        let ids: Vec<u32> = row.iter().map(|x| x.0).collect();
        w.sorted(&ids);
        for x in row {
            w.byte(x.1);
        }
    }
    let n = w.0.len();
    std::fs::write(out, w.0).unwrap();
    let edges: usize = rows.iter().map(|r| r.1.len()).sum();
    eprintln!("граф словаря: {} понятий, {} связей, {:.2} МБ, {:.2} с", rows.len(), edges / 2, n as f64 / 1e6, t0.elapsed().as_secs_f64());
}

pub struct DictGraph {
    keys: Vec<u32>,
    off: Vec<u32>,
    nb: Vec<u32>,
    wt: Vec<u8>,
}
impl DictGraph {
    pub fn load(p: &str) -> DictGraph {
        let b = std::fs::read(p).unwrap();
        let mut r = R::new(&b, b"RBD1");
        let n = r.u() as usize;
        let (mut keys, mut off, mut nb, mut wt) = (Vec::with_capacity(n), vec![0u32], Vec::new(), Vec::new());
        let mut prev = 0u32;
        for k in 0..n {
            let g = r.u() as u32;
            prev = if k == 0 { g } else { prev + g + 1 };
            keys.push(prev);
            let ids = r.sorted();
            for _ in 0..ids.len() {
                wt.push(r.byte());
            }
            nb.extend(ids);
            off.push(nb.len() as u32);
        }
        DictGraph { keys, off, nb, wt }
    }
    fn row(&self, k: u32) -> impl Iterator<Item = (u32, f32)> + '_ {
        let r = match self.keys.binary_search(&k) {
            Ok(i) => self.off[i] as usize..self.off[i + 1] as usize,
            Err(_) => 0..0,
        };
        r.map(|i| (self.nb[i], self.wt[i] as f32 / 255.0))
    }
}

// ================================================================ function words (a language resource, made once)
pub fn stop_words(cards_path: &str, out: &str, remap: Option<(&str, &str)>) {
    let (srcs, by_src) = sources(cards_path, remap);
    let toks: Vec<(Vec<String>, Vec<(u64, u32, Vec<Vec<u32>>)>)> = srcs.par_iter().filter_map(|(n, p)| Some(tokenize(&std::fs::read_to_string(p).ok()?, &by_src[n].iter().collect::<Vec<_>>()))).collect();
    let mut df: FxHashMap<&str, u32> = FxHashMap::default();
    let mut ncard = [0f64; 2];
    for (words, cs) in &toks {
        let mut seen: FxHashSet<Vec<u32>> = FxHashSet::default();
        for (_, _, sents) in cs {
            let mut set: Vec<u32> = sents.iter().flatten().copied().collect();
            set.sort_unstable();
            set.dedup();
            if !seen.insert(set.clone()) {
                continue;
            }
            ncard[(set.iter().filter(|&&w| !words[w as usize].is_ascii()).count() * 2 > set.len()) as usize] += 1.0;
            for &w in &set {
                *df.entry(&words[w as usize]).or_default() += 1;
            }
        }
    }
    let mut st: Vec<&str> = df.iter().filter(|(w, c)| **c as f64 > STOP * ncard[!w.is_ascii() as usize]).map(|(w, _)| *w).collect();
    st.sort();
    std::fs::write(out, st.join("\n")).unwrap();
    eprintln!("служебных слов: {}", st.len());
}

#[allow(clippy::type_complexity)]
fn sources<'a>(cards_path: &str, remap: Option<(&str, &str)>) -> (Vec<(String, String)>, FxHashMap<String, Vec<serde_json::Value>>) {
    let p = Path::new(cards_path);
    if p.is_dir() {
        let mut by_src: FxHashMap<String, Vec<serde_json::Value>> = FxHashMap::default();
        let mut srcs = Vec::new();
        for entry in std::fs::read_dir(p).into_iter().flatten().flatten() {
            let dir = entry.path();
            let feed_p = dir.join("source_feed.json");
            let text_p = dir.join("text.md");
            if !dir.is_dir() || !feed_p.is_file() || !text_p.is_file() {
                continue;
            }
            let Ok(bytes) = std::fs::read(&feed_p) else { continue };
            let Ok(j) = serde_json::from_slice::<serde_json::Value>(&bytes) else { continue };
            if j["kind"].as_str() == Some("code") {
                continue;
            }
            let name = j["name"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| entry.file_name().to_string_lossy().into_owned());
            let mut cs = Vec::new();
            if let Some(arr) = j["cards"].as_array() {
                for (pos, c) in arr.iter().enumerate() {
                    // skip junk (bit 0), toc (bit 1), menu (bit 3)
                    let t = c["t"].as_u64().unwrap_or(0);
                    if t & ((1 << 0) | (1 << 1) | (1 << 3)) != 0 {
                        continue;
                    }
                    let (Some(start), Some(end)) = (c["start"].as_u64(), c["end"].as_u64()) else { continue };
                    cs.push(serde_json::json!({
                        "id": start,
                        "order": pos as u64,
                        "start": start,
                        "end": end,
                    }));
                }
            }
            if cs.is_empty() {
                continue;
            }
            let mut tp = text_p.to_string_lossy().into_owned();
            if let Some((f, t)) = remap {
                tp = tp.replace(f, t);
            }
            by_src.insert(name.clone(), cs);
            srcs.push((name, tp));
        }
        srcs.sort();
        return (srcs, by_src);
    }

    let j: serde_json::Value = serde_json::from_slice(&std::fs::read(cards_path).unwrap()).unwrap();
    let mut by_src: FxHashMap<String, Vec<serde_json::Value>> = FxHashMap::default();
    for c in j["cards"].as_array().unwrap() {
        if c["layer"] != "feed" || c["junk"] == true || c["toc"] == true || c["menu"] == true {
            continue;
        }
        let mut cv = c.clone();
        if let Some(start) = c["start"].as_u64() {
            cv["id"] = serde_json::Value::from(start);
        }
        by_src.entry(c["source"].as_str().unwrap().to_string()).or_default().push(cv);
    }
    let mut srcs = Vec::new();
    for s in j["sources"].as_array().unwrap() {
        let name = s["name"].as_str().unwrap();
        if s["kind"] == "code" || !by_src.contains_key(name) {
            continue;
        }
        let mut p = s["text_file"].as_str().unwrap().to_string();
        if let Some((f, t)) = remap {
            p = p.replace(f, t);
        }
        srcs.push((name.to_string(), p));
    }
    srcs.sort();
    (srcs, by_src)
}

// ================================================================ book graph (built when the book is added)
/// A book keeps its own words, the concept of each, and raw counts: in how many regions two words share a sentence.
/// Link strengths are not stored: they are computed at topic time from the counts of all books together.
struct BookGraph {
    name: String,
    nsent: [u32; 2],
    words: Vec<String>,
    wkey: Vec<Key>,
    sf: Vec<u32>,
    off: Vec<u32>,
    nb: Vec<u32>,
    wt: Vec<u32>,
    cards: Vec<(u64, Vec<u32>, u8)>,
}

fn build_book(name: &str, text: &str, cards: &[&serde_json::Value], dicts: &[Dict; 2], stop: &FxHashSet<String>) -> BookGraph {
    let (words, cs) = tokenize(text, cards);
    let pred = predictability(text, cards);
    let nv = words.len();
    let lang: Vec<usize> = words.iter().map(|w| !w.is_ascii() as usize).collect();
    let live: Vec<bool> = words.iter().map(|w| !stop.contains(w)).collect();
    let st = [stemmer(0), stemmer(1)];
    let lem: Vec<Option<u32>> = (0..nv).map(|w| dicts[lang[w]].lemma(&words[w], &st[lang[w]]).map(|i| i as u32)).collect();
    // a word outside the dictionary joins the headword of a close form of this book (≥ 70% shared from the start)
    let chars: Vec<Vec<char>> = words.iter().map(|w| w.chars().collect()).collect();
    let mut buckets: FxHashMap<&[char], Vec<u32>> = FxHashMap::default();
    for w in 0..nv {
        buckets.entry(&chars[w][..3.min(chars[w].len())]).or_default().push(w as u32);
    }
    let key_of = |w: usize| -> Key {
        if let Some(l) = lem[w] {
            return Key::Head(head(lang[w], l));
        }
        let a = &chars[w];
        buckets[&a[..3.min(a.len())]]
            .iter()
            .find_map(|&u| {
                let b = &chars[u as usize];
                let mx = a.len().max(b.len());
                if u as usize == w || a.len().abs_diff(b.len()) > 4 {
                    return None;
                }
                let lcp = a.iter().zip(b).take_while(|(p, q)| p == q).count();
                (mx - lcp <= 4 && lcp as f32 / mx as f32 >= 0.7).then_some(()).and(lem[u as usize]).map(|l| Key::Head(head(lang[w], l)))
            })
            .unwrap_or_else(|| Key::Word(words[w].clone()))
    };
    let wkey: Vec<Key> = (0..nv).map(key_of).collect();
    // counts over unique cards
    let mut sf = vec![0u32; nv];
    let mut nsent = [0u32; 2];
    let mut seen: FxHashSet<Vec<u32>> = FxHashSet::default();
    let mut region: FxHashMap<u32, Vec<u64>> = FxHashMap::default();
    let mut out_cards = Vec::new();
    for (id, ord, sents) in &cs {
        let mut set: Vec<u32> = sents.iter().flatten().copied().collect();
        set.sort_unstable();
        set.dedup();
        if seen.insert(set.clone()) {
            let ru = set.iter().filter(|&&w| lang[w as usize] == 1).count() * 2 > set.len();
            let rp = region.entry(ord / REGION).or_default();
            for s in sents {
                nsent[ru as usize] += 1;
                for &w in s {
                    sf[w as usize] += 1;
                }
                let l: Vec<u32> = s.iter().copied().filter(|&w| live[w as usize]).collect();
                for x in 0..l.len() {
                    for y in x + 1..l.len() {
                        rp.push(pair(l[x], l[y]));
                    }
                }
            }
        }
        let c: Vec<u32> = set.into_iter().filter(|&w| live[w as usize]).collect();
        out_cards.push((*id, c, pred.get(id).copied().unwrap_or(255)));
    }
    let mut all: Vec<u64> = Vec::new();
    for mut v in region.into_values() {
        v.sort_unstable();
        v.dedup();
        all.extend(v);
    }
    all.sort_unstable();
    let minc: u32 = std::env::var("RB_MINC").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    let mut rows: Vec<Vec<(u32, u32)>> = vec![Vec::new(); nv];
    let minsf: u32 = std::env::var("RB_MINSF").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
    for (p, c) in runs(&all) {
        let (a, b) = ((p >> 32) as u32, p as u32);
        if c >= minc && sf[a as usize] >= minsf && sf[b as usize] >= minsf {
            rows[a as usize].push((b, c));
            rows[b as usize].push((a, c));
        }
    }
    let (mut off, mut nb, mut wt) = (vec![0u32], Vec::new(), Vec::new());
    for r in rows.iter_mut() {
        r.sort_unstable();
        nb.extend(r.iter().map(|x| x.0));
        wt.extend(r.iter().map(|x| x.1));
        off.push(nb.len() as u32);
    }
    BookGraph { name: name.to_string(), nsent, words, wkey, sf, off, nb, wt, cards: out_cards }
}

// file: name, sentences per language, words (text, concept: 0 + headword | 1 = the word itself, sentence count),
// word links (sorted gaps + counts), cards (id, word ids, u)
fn save_book_graph(b: &BookGraph, path: &str) -> usize {
    let mut w = W::new(b"RBK4");
    w.s(&b.name);
    w.u(b.nsent[0] as u64);
    w.u(b.nsent[1] as u64);
    w.u(b.words.len() as u64);
    for k in 0..b.words.len() {
        w.s(&b.words[k]);
        match &b.wkey[k] {
            Key::Head(h) => {
                w.byte(0);
                w.u(*h as u64);
            }
            Key::Word(_) => w.byte(1),
        }
        w.u(b.sf[k] as u64);
    }
    for k in 0..b.words.len() {
        let r = b.off[k] as usize..b.off[k + 1] as usize;
        w.sorted(&b.nb[r.clone()]);
        for &x in &b.wt[r] {
            w.u(x as u64);
        }
    }
    w.u(b.cards.len() as u64);
    for (id, cs, u) in &b.cards {
        w.u(*id);
        w.sorted(cs);
        w.byte(*u);
    }
    // the counts are repetitive: zlib halves the file, unpacking costs a few ms
    let z = {
        use std::io::Write;
        let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::new(6));
        e.write_all(&w.0).unwrap();
        e.finish().unwrap()
    };
    let n = z.len();
    std::fs::write(path, z).unwrap();
    n
}
fn load_book_graph(path: &str) -> BookGraph {
    let b = {
        use std::io::Read;
        let mut v = Vec::new();
        flate2::read::ZlibDecoder::new(&std::fs::read(path).unwrap()[..]).read_to_end(&mut v).unwrap();
        v
    };
    let mut r = R::new(&b, b"RBK4");
    let name = r.s().to_string();
    let nsent = [r.u() as u32, r.u() as u32];
    let nv = r.u() as usize;
    let (mut words, mut wkey, mut sf) = (Vec::with_capacity(nv), Vec::with_capacity(nv), Vec::with_capacity(nv));
    for _ in 0..nv {
        let s = r.s().to_string();
        wkey.push(if r.byte() == 0 { Key::Head(r.u() as u32) } else { Key::Word(s.clone()) });
        words.push(s);
        sf.push(r.u() as u32);
    }
    let (mut off, mut nb, mut wt) = (vec![0u32], Vec::new(), Vec::new());
    for _ in 0..nv {
        let ids = r.sorted();
        for _ in 0..ids.len() {
            wt.push(r.u() as u32);
        }
        nb.extend(ids);
        off.push(nb.len() as u32);
    }
    let n = r.u() as usize;
    let mut cards = Vec::with_capacity(n);
    for _ in 0..n {
        let id = r.u();
        let cs = r.sorted();
        cards.push((id, cs, r.byte()));
    }
    BookGraph { name, nsent, words, wkey, sf, off, nb, wt, cards }
}

fn safe(name: &str) -> String {
    name.chars().map(|c| if c == '/' { '_' } else { c }).collect()
}

pub fn books(cards_path: &str, dict_dir: &str, stop_path: &str, out_dir: &str, remap: Option<(&str, &str)>) {
    let t0 = Instant::now();
    let (srcs, by_src) = sources(cards_path, remap);
    let dicts = load_dicts(dict_dir);
    let stop: FxHashSet<String> = std::fs::read_to_string(stop_path).unwrap().lines().map(String::from).collect();
    std::fs::create_dir_all(out_dir).unwrap();
    // Remove graphs of sources that are no longer in the library
    let keep: FxHashSet<String> = srcs.iter().map(|(n, _)| format!("{}.graph", safe(n))).collect();
    for e in std::fs::read_dir(out_dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.ends_with(".graph") && !keep.contains(&name) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let mtime = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let stop_mt = mtime(Path::new(stop_path));
    let dir_mode = Path::new(cards_path).is_dir();
    let cards_mt = if dir_mode { None } else { mtime(Path::new(cards_path)) };
    let t_load = t0.elapsed().as_secs_f64();
    let sizes: Vec<(usize, f64)> = srcs
        .par_iter()
        .filter_map(|(n, p)| {
            let out_p = format!("{out_dir}/{}.graph", safe(n));
            let out_mt = mtime(Path::new(&out_p));
            let src_mt = if dir_mode {
                mtime(&Path::new(cards_path).join(n).join("source_feed.json"))
            } else {
                cards_mt
            };
            let fresh = out_mt.is_some()
                && stop_mt.is_none_or(|st| out_mt.unwrap() >= st)
                && src_mt.is_none_or(|sm| out_mt.unwrap() >= sm)
                && is_rbk4(&out_p);
            if fresh {
                let len = std::fs::metadata(&out_p).map_or(0, |m| m.len() as usize);
                return Some((len, 0.0));
            }
            let t = Instant::now();
            let text = std::fs::read_to_string(p).ok()?;
            let cs: Vec<&serde_json::Value> = by_src[n].iter().collect();
            let g = build_book(n, &text, &cs, &dicts, &stop);
            Some((save_book_graph(&g, &out_p), t.elapsed().as_secs_f64()))
        })
        .collect();
    let total: usize = sizes.iter().map(|x| x.0).sum();
    let slow = sizes.iter().map(|x| x.1).fold(0.0, f64::max);
    eprintln!("книг {}: {:.2} МБ, всего {:.2} с (словари и карточки {t_load:.2} с), самая долгая книга {slow:.2} с", sizes.len(), total as f64 / 1e6, t0.elapsed().as_secs_f64());
}

fn is_rbk4(path: &str) -> bool {
    use std::io::Read;
    let Ok(bytes) = std::fs::read(path) else { return false };
    let mut magic = [0u8; 4];
    flate2::read::ZlibDecoder::new(&bytes[..]).read_exact(&mut magic).is_ok() && &magic == b"RBK4"
}

// ================================================================ topic: walk the stored graphs
pub fn topic(dict_dir: &str, dict_graph: &str, books_dir: &str, out_path: &str, topic: &str) {
    let t0 = Instant::now();
    let dicts = load_dicts(dict_dir);
    let dg = DictGraph::load(dict_graph);
    let mut paths: Vec<_> = std::fs::read_dir(books_dir).unwrap().filter_map(|e| Some(e.ok()?.path())).filter(|p| p.extension().is_some_and(|x| x == "graph")).collect();
    paths.sort();
    let bs: Vec<BookGraph> = paths.par_iter().map(|p| load_book_graph(p.to_str().unwrap())).collect();
    let t_load = t0.elapsed().as_secs_f64();
    let t1 = Instant::now();
    // library-wide ids: words by text, concepts by key; where each word lives in each book
    let mut gw: FxHashMap<&str, u32> = FxHashMap::default();
    let (mut wsf, mut wcon, mut wat): (Vec<u32>, Vec<u32>, Vec<Vec<(u32, u32)>>) = (Vec::new(), Vec::new(), Vec::new());
    let mut gid: FxHashMap<&Key, u32> = FxHashMap::default();
    let mut gkey: Vec<&Key> = Vec::new();
    let mut cwords: Vec<Vec<u32>> = Vec::new();
    let maps: Vec<Vec<u32>> = bs
        .iter()
        .enumerate()
        .map(|(bi, b)| {
            (0..b.words.len())
                .map(|li| {
                    let w = *gw.entry(&b.words[li]).or_insert_with(|| {
                        let c = *gid.entry(&b.wkey[li]).or_insert_with(|| {
                            gkey.push(&b.wkey[li]);
                            cwords.push(Vec::new());
                            (gkey.len() - 1) as u32
                        });
                        cwords[c as usize].push(wsf.len() as u32);
                        wsf.push(0);
                        wcon.push(c);
                        wat.push(Vec::new());
                        (wsf.len() - 1) as u32
                    });
                    wsf[w as usize] += b.sf[li];
                    wat[w as usize].push((bi as u32, li as u32));
                    w
                })
                .collect()
        })
        .collect();
    let nc = gkey.len();
    let stop: FxHashSet<String> = std::fs::read_to_string(Path::new(books_dir).join("../stop.txt")).unwrap_or_default().lines().map(String::from).collect();
    let lang_of = |g: u32| match gkey[g as usize] {
        Key::Head(h) => (*h >> 30) as usize,
        Key::Word(w) => !w.is_ascii() as usize,
    };
    let freq: Vec<u32> = cwords.iter().map(|ws| ws.iter().map(|&w| wsf[w as usize]).sum()).collect();
    let ns: Vec<f64> = (0..2).map(|l| bs.iter().map(|b| b.nsent[l] as f64).sum()).collect();
    let name_of = |g: u32| -> String {
        match gkey[g as usize] {
            Key::Head(h) => dicts[(*h >> 30) as usize].key((*h & ((1 << 30) - 1)) as usize).to_string(),
            Key::Word(s) => s.clone(),
        }
    };
    let neighbours = |g: u32| -> Vec<(u32, f32)> {
        let mut m: FxHashMap<u32, f32> = FxHashMap::default();
        if let Key::Head(h) = gkey[g as usize] {
            for (k, w) in dg.row(*h) {
                if let Some(&x) = gid.get(&Key::Head(k)) {
                    *m.entry(x).or_default() += w;
                }
            }
        }
        // text links: counts of all books summed per word pair, normalised PMI over the whole library, summed per concept
        for &w in &cwords[g as usize] {
            let mut cnt: FxHashMap<u32, u32> = FxHashMap::default();
            for &(bi, li) in &wat[w as usize] {
                let b = &bs[bi as usize];
                for k in b.off[li as usize] as usize..b.off[li as usize + 1] as usize {
                    *cnt.entry(maps[bi as usize][b.nb[k] as usize]).or_default() += b.wt[k];
                }
            }
            let n = ns[!bs[wat[w as usize][0].0 as usize].words[wat[w as usize][0].1 as usize].is_ascii() as usize];
            let fx = wsf[w as usize] as f64;
            for (v, c) in cnt {
                let fy = wsf[v as usize] as f64;
                if c < 3 || fx < 5.0 || fy < 5.0 || wcon[v as usize] == g {
                    continue;
                }
                let pxy = c as f64 / n;
                let npmi = (pxy / (fx / n * fy / n)).ln() / -pxy.ln();
                if npmi > 0.1 {
                    *m.entry(wcon[v as usize]).or_default() += npmi as f32;
                }
            }
        }
        let mut row: Vec<(u32, f32)> = m.into_iter().filter(|(x, _)| *x != g && freq[*x as usize] >= 3).collect();
        row.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap().then(x.0.cmp(&y.0)));
        row.truncate(KEEP);
        row.iter_mut().for_each(|e| e.1 = e.1.min(1.0));
        row
    };
    // nodes: 0..nc are concepts of the books; past nc, dictionary words no book contains
    // (стоицизм): the spread may pass through them on its way to words the books have
    let mut extra: FxHashMap<u32, u32> = FxHashMap::default();
    let mut extra_key: Vec<u32> = Vec::new();
    let node_of_head = |h: u32, extra: &mut FxHashMap<u32, u32>, extra_key: &mut Vec<u32>| -> u32 {
        if let Some(&g) = gid.get(&Key::Head(h)) {
            return g;
        }
        *extra.entry(h).or_insert_with(|| {
            extra_key.push(h);
            (nc + extra_key.len() - 1) as u32
        })
    };
    let mut seeds: Vec<(u32, f32)> = Vec::new();
    for t in topic.split(',').map(str::trim).filter(|t| !t.is_empty()) {
        let t = t.to_lowercase();
        let l = !t.is_ascii() as usize;
        let st = stemmer(l);
        let mut found = false;
        if let Some(h) = dicts[l].lemma(&t, &st) {
            seeds.push((node_of_head(head(l, h as u32), &mut extra, &mut extra_key), 1.0));
            found = true;
        }
        if let Some(&w) = gw.get(t.as_str()) {
            seeds.push((wcon[w as usize], 1.0));
            found = true;
        }
        if found {
            continue;
        }
        // neither a dictionary word nor in the books: the closest forms (стоицизм → стоик)
        let a: Vec<char> = t.chars().collect();
        let sim = |b: &str| -> Option<(usize, usize)> {
            let b: Vec<char> = b.chars().collect();
            let lcp = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
            let ok = lcp >= 4 && lcp as f32 >= 0.75 * a.len().min(b.len()) as f32 && lcp as f32 >= 0.5 * a.len() as f32;
            ok.then_some((lcp, a.len().abs_diff(b.len())))
        };
        let mut cand: Vec<((usize, usize), u32)> = Vec::new();
        for (w, &k) in &gw {
            if let Some(s) = sim(w) {
                cand.push((s, wcon[k as usize]));
            }
        }
        for h in 0..dicts[l].len() {
            if let Some(s) = sim(dicts[l].key(h)) {
                cand.push((s, node_of_head(head(l, h as u32), &mut extra, &mut extra_key)));
            }
        }
        cand.sort_by(|x, y| y.0.0.cmp(&x.0.0).then(x.0.1.cmp(&y.0.1)).then(x.1.cmp(&y.1)));
        cand.dedup_by_key(|c| c.1);
        if cand.is_empty() {
            eprintln!("нет слова {t}");
        }
        for (_, n) in cand.into_iter().take(3) {
            seeds.push((n, 0.8));
        }
    }
    let mut act = vec![0f32; nc + extra_key.len()];
    let mut front: Vec<u32> = Vec::new();
    for &(n, a) in &seeds {
        if a > act[n as usize] {
            act[n as usize] = a;
            front.push(n);
        }
    }
    front.sort_unstable();
    front.dedup();
    // a dictionary-only start spends its first step reaching the books
    let all_extra = !front.is_empty() && front.iter().all(|&n| n as usize >= nc);
    // targets of a step: a book concept, or a dictionary word by its key
    enum To {
        G(u32),
        H(u32),
    }
    let step = |n: u32, extra_key: &[u32]| -> Vec<(To, f32)> {
        if (n as usize) < nc {
            return neighbours(n).into_iter().map(|(x, w)| (To::G(x), w)).collect();
        }
        // from a word the books lack: function words dropped, general words weigh less
        // (a definition says «который», «мир», «закон» about almost anything)
        let mut row: Vec<(To, f32)> = dg
            .row(extra_key[n as usize - nc])
            .map(|(k, w)| {
                if stop.contains(dicts[(k >> 30) as usize].key((k & ((1 << 30) - 1)) as usize)) {
                    return (To::H(k), 0.0);
                }
                match gid.get(&Key::Head(k)) {
                    Some(&g) if freq[g as usize] >= 3 => {
                        let n = ns[lang_of(g)].max(2.0);
                        let idf = ((n / freq[g as usize] as f64).ln() / (n / 3.0).ln()).clamp(0.0, 1.0) as f32;
                        (To::G(g), w * idf * idf)
                    }
                    Some(&g) => (To::G(g), 0.0),
                    None => (To::H(k), w),
                }
            })
            .filter(|e| e.1 > 0.0)
            .collect();
        row.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap());
        row.truncate(KEEP);
        row
    };
    if std::env::var("RB_SHOW").is_ok() {
        for &c in &front {
            let r: Vec<String> = step(c, &extra_key)
                .iter()
                .map(|e| match e.0 {
                    To::G(g) => format!("{} {:.2}", name_of(g), e.1),
                    To::H(h) => format!("({}) {:.2}", dicts[(h >> 30) as usize].key((h & ((1 << 30) - 1)) as usize), e.1),
                })
                .collect();
            eprintln!("{}", r.join(", "));
        }
    }
    let mut n_rows = 0;
    let hops: usize = std::env::var("RB_HOPS").ok().and_then(|v| v.parse().ok()).unwrap_or(3) + all_extra as usize;
    for _ in 0..hops {
        let rows: Vec<Vec<(To, f32)>> = front.par_iter().map(|&u| step(u, &extra_key)).collect();
        n_rows += rows.len();
        let mut next: FxHashMap<u32, f32> = FxHashMap::default();
        for (&u, row) in front.iter().zip(rows) {
            let au = act[u as usize];
            for (to, w) in row {
                let v = match to {
                    To::G(g) => g,
                    To::H(h) => node_of_head(h, &mut extra, &mut extra_key),
                };
                if v as usize >= act.len() {
                    act.resize(v as usize + 1, 0.0);
                }
                let a = au * w * DECAY;
                if a > act[v as usize] {
                    let e = next.entry(v).or_default();
                    *e = e.max(a);
                }
            }
        }
        for (&k, &v) in &next {
            act[k as usize] = v;
        }
        front = next.into_keys().collect();
    }
    let out: Vec<serde_json::Value> = bs
        .par_iter()
        .zip(&maps)
        .flat_map(|(b, m)| {
            b.cards
                .par_iter()
                .filter_map(|(id, ws, u)| {
                    let mut cs: Vec<u32> = ws.iter().map(|&w| wcon[m[w as usize] as usize]).collect();
                    cs.sort_unstable();
                    cs.dedup();
                    if cs.len() < 10 {
                        return None;
                    }
                    let sum: f32 = cs.iter().map(|&c| act[c as usize]).sum();
                    let mut top: Vec<(u32, f32)> = cs.iter().map(|&c| (c, act[c as usize])).filter(|e| e.1 > 0.0).collect();
                    top.sort_by(|x, y| y.1.partial_cmp(&x.1).unwrap());
                    let words: Vec<String> = top.iter().take(6).map(|e| name_of(e.0)).collect();
                    Some(serde_json::json!({"id": id, "source": b.name, "topic": sum / cs.len() as f32, "u": if *u == 255 { serde_json::Value::Null } else { (*u as f64 / 254.0).into() }, "words": words}))
                })
                .collect::<Vec<_>>()
        })
        .collect();
    std::fs::write(out_path, serde_json::to_string(&out).unwrap()).unwrap();
    eprintln!("чтение графов {t_load:.2} с ({} книг, {nc} понятий, {} слов), тема и оценка {:.3} с, обойдено строк {n_rows}", bs.len(), wsf.len(), t1.elapsed().as_secs_f64());
}

// ================================================================ one text's concepts (the collection's constellations)
/// The concept graph of one text, made the way a book's is (build_book over the
/// text as its only card): concepts are dictionary headwords (or a close form of
/// one, or the word itself), function words (stop.txt) out. Per concept: its name,
/// in how many sentences it is, the word forms seen; per pair of concepts: in
/// how many sentences they meet, plus (with `book`, that book's .graph) how often
/// the book's own graph counts them together, so the card's concepts link the way
/// they go together in the whole book. JSON to `out`: {"nodes":[{"w","f","forms"}],"edges":[[a,b,n]]}.
pub fn card(dict_dir: &str, stop_path: &str, text_path: &str, out: &str, book: Option<&str>) {
    let text = std::fs::read_to_string(text_path).unwrap();
    let dicts = load_dicts(dict_dir);
    let stop: FxHashSet<String> = std::fs::read_to_string(stop_path).unwrap_or_default().lines().map(str::to_string).collect();
    let one = serde_json::json!({"id": 0, "order": 0, "start": 0, "end": text.len()});
    let b = build_book("card", &text, &[&one], &dicts, &stop);
    let (words, cs) = tokenize(&text, &[&one]);
    debug_assert_eq!(words, b.words);
    let mut ids: FxHashMap<&Key, usize> = FxHashMap::default();
    let mut nodes: Vec<(String, u32, Vec<String>)> = Vec::new();
    let concept: Vec<Option<usize>> = (0..b.words.len())
        .map(|w| {
            if stop.contains(&b.words[w]) {
                return None;
            }
            let k = &b.wkey[w];
            let i = *ids.entry(k).or_insert_with(|| {
                let name = match k {
                    Key::Head(h) => dicts[(h >> 30) as usize].key((h & !(1 << 30)) as usize).to_string(),
                    Key::Word(s) => s.clone(),
                };
                nodes.push((name, 0, Vec::new()));
                nodes.len() - 1
            });
            nodes[i].2.push(b.words[w].clone());
            Some(i)
        })
        .collect();
    let mut edges: FxHashMap<(usize, usize), u32> = FxHashMap::default();
    for (_, _, sents) in &cs {
        for s in sents {
            let mut c: Vec<usize> = s.iter().filter_map(|&w| concept[w as usize]).collect();
            c.sort_unstable();
            c.dedup();
            for &x in &c {
                nodes[x].1 += 1;
            }
            for i in 0..c.len() {
                for j in i + 1..c.len() {
                    *edges.entry((c[i], c[j])).or_default() += 1;
                }
            }
        }
    }
    // links from the whole book: the book graph's pair counts between the card's words
    if let Some(bg) = book.filter(|p| is_rbk4(p)).map(load_book_graph) {
        let at: FxHashMap<&str, usize> = bg.words.iter().enumerate().map(|(i, w)| (w.as_str(), i)).collect();
        let mine: Vec<(usize, usize)> = (0..b.words.len()).filter_map(|w| Some((concept[w]?, *at.get(b.words[w].as_str())?))).collect();
        let of: FxHashMap<usize, usize> = mine.iter().map(|&(c, bw)| (bw, c)).collect();
        for &(ca, bw) in &mine {
            let r = bg.off[bw] as usize..bg.off[bw + 1] as usize;
            for (&nb, &n) in bg.nb[r.clone()].iter().zip(&bg.wt[r]) {
                if let Some(&cb) = of.get(&(nb as usize))
                    && ca < cb
                {
                    *edges.entry((ca, cb)).or_default() += n;
                }
            }
        }
    }
    let mut e: Vec<(usize, usize, u32)> = edges.into_iter().map(|((a, b), n)| (a, b, n)).collect();
    e.sort_unstable();
    let j = serde_json::json!({
        "nodes": nodes.iter().map(|(w, f, forms)| serde_json::json!({"w": w, "f": f, "forms": forms})).collect::<Vec<_>>(),
        "edges": e.iter().map(|&(a, b, n)| serde_json::json!([a, b, n])).collect::<Vec<_>>(),
    });
    std::fs::write(out, j.to_string()).unwrap();
}
