//! Feed data: `feed.json` from cards_proto `feed_data`, plus card text sliced
//! from each source's `text.md` (loaded on first use).

use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::Path;

#[derive(Deserialize)]
pub struct Source {
    pub name: String,
    pub title: String,
    pub text_file: String,
    pub img_dir: String,
    pub kind: String,
    /// chapters (card position in the source where each starts, heading), from feed_data;
    /// an older feed.json has none (progress.rs then uses the compact heading paths)
    #[serde(default)]
    pub ch: Option<Vec<(usize, String)>>,
    /// footnotes: id and text as a range of text_file (rb_cards notes.rs)
    #[serde(default)]
    pub notes: Vec<rb_cards::notes::Note>,
}

#[derive(Deserialize)]
pub struct Card {
    pub id: usize,     // card id in cards.json
    pub s: usize,      // source index
    pub start: usize,  // byte range in the source's text.md
    pub end: usize,
    pub pos: usize,    // position inside its source
    pub k: usize,      // kind: 0 prose, 1 dialogue, 2 technical, 3 code
    pub p: usize,      // heading path index
    pub i: usize,      // position in section, 1-based
    pub n: usize,      // section length
    pub e: f32,        // entry score 0..1
    pub q: f32,        // type weight 0..1
    #[serde(default, deserialize_with = "hook")]
    pub h: Option<String>, // hook line; not even loaded while SHOW_HOOK is off
    #[serde(default)]
    pub nx: Option<usize>, // next card of the same text
    #[serde(default)]
    pub pv: Option<usize>, // previous card of the same text
    #[serde(default)]
    pub t: u32,            // labels: bit k = `Feed::labels[k]` (see filter.rs)
    #[serde(default)]
    pub jn: f32,           // junk score, higher = less readable (filter.rs: strictness)
    #[serde(default)]
    #[allow(dead_code)]
    pub zr: f32,           // compressibility: zstd-1 compressed / original bytes (low = repetitive)
    #[serde(default)]
    #[allow(dead_code)]
    pub why: Option<String>, // short label reasons
    #[serde(default)]
    pub img: Option<bool>, // true if card text contains {{img:...}} (from per-source feed)
    #[serde(default)]
    pub x: std::collections::BTreeMap<String, f32>, // extra features by name (rb_cards SourceCard::x)
}

fn hook<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    if crate::SHOW_HOOK {
        Option::<String>::deserialize(d)
    } else {
        serde::de::IgnoredAny::deserialize(d).map(|_| None)
    }
}

#[derive(Deserialize)]
pub struct Feed {
    pub kinds: Vec<String>,
    #[serde(default)]
    pub labels: Vec<String>, // card label names (junk, toc, image_page…)
    pub sources: Vec<Source>,
    pub paths: Vec<String>,
    pub cards: Vec<Card>,
}

pub struct Library {
    pub feed: Feed,
    texts: Vec<Option<std::sync::Arc<str>>>, // shared with the word lookup (store.rs)
    imgs: Vec<Option<HashMap<String, String>>>,
    img_cards: std::sync::OnceLock<Vec<bool>>, // per card: its text holds an image
}

impl Library {
    /// No sources yet (the phone starts without a library: books come from the file picker).
    #[cfg_attr(not(any(target_os = "android", test)), allow(dead_code))]
    pub fn empty() -> Self {
        let feed = Feed { kinds: Vec::new(), labels: Vec::new(), sources: Vec::new(), paths: Vec::new(), cards: Vec::new() };
        Self { feed, texts: Vec::new(), imgs: Vec::new(), img_cards: Default::default() }
    }

    /// Loads a library from either a converted sources directory (per-source
    /// `source_feed.json` files) or a legacy monolithic `feed.json` file.
    pub fn load_path(path: &Path, size: u32) -> Result<Self, String> {
        if path.is_dir() {
            Self::load_dir(path, size)
        } else {
            Self::load(path)
        }
    }

    /// Loads all sources from `conv_dir` (ensuring each source has a fresh
    /// `source_feed.json` for `size`), sorted deterministically by folder name.
    pub fn load_dir(conv_dir: &Path, size: u32) -> Result<Self, String> {
        let (items, errs) = rb_cards::ensure_dir(conv_dir, size, None);
        for e in &errs {
            eprintln!("readbait: skipped source: {e}");
        }
        let mut sources = Vec::with_capacity(items.len());
        let mut paths: Vec<String> = vec![String::new()];
        let mut path_ix: HashMap<String, usize> = HashMap::new();
        path_ix.insert(String::new(), 0);
        let mut cards = Vec::new();
        let mut img_flags = Vec::new();

        for (si, (dir, sf)) in items.into_iter().enumerate() {
            let text_file = dir.join("text.md").to_string_lossy().into_owned();
            let img_dir = dir.join("images").to_string_lossy().into_owned();
            sources.push(Source {
                name: sf.name,
                title: sf.title,
                text_file,
                img_dir,
                kind: sf.kind,
                ch: Some(sf.ch),
                notes: sf.notes,
            });
            let local_to_global: Vec<usize> = sf
                .paths
                .into_iter()
                .map(|hp| {
                    if let Some(&g) = path_ix.get(&hp) {
                        g
                    } else {
                        let g = paths.len();
                        paths.push(hp.clone());
                        path_ix.insert(hp, g);
                        g
                    }
                })
                .collect();
            let base = cards.len();
            let len = sf.cards.len();
            for (pos, c) in sf.cards.into_iter().enumerate() {
                let id = base + pos;
                let p = local_to_global.get(c.p).copied().unwrap_or(0);
                img_flags.push(c.img);
                cards.push(Card {
                    id,
                    s: si,
                    start: c.start,
                    end: c.end,
                    pos,
                    k: c.k as usize,
                    p,
                    i: c.i,
                    n: c.n,
                    e: c.e,
                    q: c.q,
                    h: if crate::SHOW_HOOK { c.h } else { None },
                    nx: (pos + 1 < len).then_some(base + pos + 1),
                    pv: (pos > 0).then(|| base + pos - 1),
                    t: c.t,
                    jn: c.jn,
                    zr: c.zr,
                    why: c.why,
                    img: Some(c.img),
                    x: c.x,
                });
            }
        }

        let n = sources.len();
        crate::store::keep_texts(sources.iter().map(|s| s.text_file.as_str()));
        let feed = Feed {
            kinds: rb_cards::KINDS.iter().map(|s| (*s).to_string()).collect(),
            labels: rb_cards::LABELS.iter().map(|s| (*s).to_string()).collect(),
            sources,
            paths,
            cards,
        };
        let img_cards = std::sync::OnceLock::new();
        let _ = img_cards.set(img_flags);
        Ok(Self { feed, texts: (0..n).map(|_| None).collect(), imgs: (0..n).map(|_| None).collect(), img_cards })
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        if path.is_dir() {
            return Err(trf!("{}: каталог источников требует явного размера (Library::load_dir)", "{}: a sources folder needs an explicit size (Library::load_dir)", path.display()));
        }
        // mapped, not read: the file's pages are the OS's to drop under memory
        // pressure, so a big library's feed.json never sits in the app's own heap
        let file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let map = unsafe { memmap2::Mmap::map(&file) }.map_err(|e| format!("{}: {e}", path.display()))?;
        let feed: Feed = serde_json::from_slice(&map).map_err(|e| format!("{}: {e}", path.display()))?;
        drop(map);
        let n = feed.sources.len();
        crate::store::keep_texts(feed.sources.iter().map(|s| s.text_file.as_str()));
        Ok(Self { feed, texts: (0..n).map(|_| None).collect(), imgs: (0..n).map(|_| None).collect(), img_cards: Default::default() })
    }

    /// Per card: does its text hold an image (`{{img:…}}`)? Precomputed in per-source
    /// `source_feed.json`; falls back to scanning `text.md` only for legacy `feed.json`.
    pub fn image_cards(&self) -> &[bool] {
        self.img_cards.get_or_init(|| {
            if self.feed.cards.iter().all(|c| c.img.is_some()) {
                return self.feed.cards.iter().map(|c| c.img.unwrap_or(false)).collect();
            }
            let at: Vec<Vec<usize>> = self
                .feed
                .sources
                .iter()
                .map(|s| {
                    let t = fs::read(&s.text_file).unwrap_or_default();
                    t.windows(6).enumerate().filter(|(_, w)| *w == b"{{img:").map(|(i, _)| i).collect()
                })
                .collect();
            self.feed
                .cards
                .iter()
                .map(|c| {
                    let v = &at[c.s];
                    let k = v.partition_point(|&o| o < c.start);
                    v.get(k).is_some_and(|&o| o < c.end)
                })
                .collect()
        })
    }

    /// Cards as order mods see them.
    pub fn mod_cards(&self) -> Vec<rb_mod::Card> {
        self.feed
            .cards
            .iter()
            .map(|c| rb_mod::Card { src: c.s as u32, pos: c.pos as u32, kind: c.k as u32, entry: c.e, quality: c.q })
            .collect()
    }

    /// Everything known per card, as named columns for order mods (`rb_mod::feats`).
    /// Numbers: card.* fields, label.<name> (0/1), source.cards, plus every extra
    /// feature (`Card::x`) under its own name. Labels: source.name, source.kind.
    /// Kind / entry / quality are left out: rb_cards no longer scores them (always 0).
    pub fn mod_features(&self) -> rb_mod::feats::Table {
        let cards = &self.feed.cards;
        let mut t = rb_mod::feats::Table::new(cards.len());
        let col = |f: &dyn Fn(&Card) -> f32| cards.iter().map(f).collect::<Vec<f32>>();
        t.num("card.pos", col(&|c| c.pos as f32));
        t.num("card.section_pos", col(&|c| c.i as f32));
        t.num("card.section_len", col(&|c| c.n as f32));
        t.num("card.bytes", col(&|c| (c.end - c.start) as f32));
        t.num("card.junk", col(&|c| c.jn));
        t.num("card.zstd_ratio", col(&|c| c.zr));
        t.num("card.image", col(&|c| c.img.map_or(f32::NAN, |b| b as u8 as f32)));
        for (k, name) in self.feed.labels.iter().enumerate() {
            t.num(&format!("label.{name}"), col(&|c| (c.t >> k & 1) as f32));
        }
        let mut per_src = vec![0f32; self.feed.sources.len()];
        cards.iter().for_each(|c| per_src[c.s] += 1.0);
        t.num("source.cards", col(&|c| per_src[c.s]));
        let mut extra: Vec<&str> = cards.iter().flat_map(|c| c.x.keys().map(String::as_str)).collect();
        extra.sort_unstable();
        extra.dedup();
        for k in extra {
            t.num(k, col(&|c| c.x.get(k).copied().unwrap_or(f32::NAN)));
        }
        t.label("source.name", cards.iter().map(|c| Some(self.feed.sources[c.s].name.as_str())));
        t.label("source.kind", cards.iter().map(|c| Some(self.feed.sources[c.s].kind.as_str())));
        t
    }

    fn text(&mut self, s: usize) -> &str {
        let src = &self.feed.sources[s];
        self.texts[s].get_or_insert_with(|| crate::store::text(&src.text_file))
    }

    fn image(&mut self, s: usize, id: &str) -> Option<String> {
        let dir = &self.feed.sources[s].img_dir;
        let m = self.imgs[s].get_or_insert_with(|| {
            let mut names: Vec<String> =
                fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            if names.is_empty() {
                // a source shipped in the APK: its images stay there, only their list is unpacked
                let list = Path::new(dir).with_file_name("images.lst");
                names = fs::read_to_string(list).unwrap_or_default().lines().map(str::to_owned).collect();
            }
            names.into_iter().filter_map(|n| Some((n.split_once('.')?.0.to_string(), n))).collect()
        });
        m.get(id).map(|f| format!("{dir}/{f}"))
    }

    /// Card text as markdown: code sources fenced, `{{img:N}}` → image.
    /// Returns (markdown, length in chars).
    pub fn body(&mut self, ix: usize) -> (String, usize) {
        let (s, start, end) = { let c = &self.feed.cards[ix]; (c.s, c.start, c.end) };
        let is_code = self.feed.sources[s].kind == "code";
        let Some(slice) = self.text(s).get(start..end).map(str::to_owned) else {
            return (crate::tr("*Текст источника изменился: пересоберите карточки.*", "*The source's text changed: rebuild the cards.*").into(), 0);
        };
        let chars = slice.chars().count();
        if is_code {
            let run = longest_run(&slice, '`');
            let fence = "`".repeat(run.max(2) + 1);
            return (format!("{fence}\n{slice}\n{fence}"), chars);
        }
        // long separator runs are shortened for display (tidy.rs)
        let slice = crate::tidy::separators(&slice);
        let slice = crate::blocks::unwrap_img_links(&slice); // images wrapped in links (Wikipedia)
        let chars = slice.chars().count();
        let mut md = String::with_capacity(slice.len() + 64);
        let mut rest = slice.as_str();
        while let Some(a) = rest.find("{{img:") {
            md.push_str(&rest[..a]);
            let after = &rest[a + 6..];
            let Some(b) = after.find("}}") else {
                md.push_str("{{img:");
                rest = after;
                continue;
            };
            let id = &after[..b];
            match self.image(s, id) {
                // inside a table row the image stays inline, a paragraph break would end the table
                Some(p) if md[md.rfind('\n').map_or(0, |i| i + 1)..].trim_start().starts_with('|') => md.push_str(&format!("![img {id}](<file://{p}>)")),
                Some(p) => md.push_str(&format!("\n\n![img {id}](<file://{p}>)\n\n")),
                None => md.push_str(&trf!("*[изображение {id} не найдено]*", "*[image {id} not found]*")),
            }
            rest = &after[b + 2..];
        }
        md.push_str(rest);
        (md, chars)
    }
}

fn longest_run(s: &str, ch: char) -> usize {
    let (mut best, mut cur) = (0, 0);
    for c in s.chars() {
        cur = if c == ch { cur + 1 } else { 0 };
        best = best.max(cur);
    }
    best
}

