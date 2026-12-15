//! «Слово дня»: an optional feed of cards about a typed word.
//!
//! The work is done by the separate program `mods/topic` (rb_topic: dictionary graph,
//! one graph per book, a spread from the word). This file only asks it and turns the
//! answer into one more card order. Without `mods/topic/target/release/rb_topic`
//! nothing here shows up and the app is as before; delete `mods/topic` and
//! `data/topic` to remove the module.
//!
//! Selection: the most unpredictable 5% of cards are left out (u ≥ 0.95), predictable
//! ones only pushed down (score × 0.5..1), cards at least 0.6 of the library's top-3%
//! topic mark are kept, books take turns by their share, copies of one text appear once.
//!
//! As a UI module: its field in ⚙ under the orders, a finished search becomes the
//! order «Слово дня: …»; a new library (re-cut) runs the word again.

use crate::tr;
use crate::core_ui::{Cx, Event, Flow, Module, Slot};
#[cfg(target_os = "android")]
use crate::nav_row;
use crate::{ACC, MUTE, fs, hairline, k};
use eframe::egui;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};

pub const ID: &str = "topic";

/// Keys `(source_name, start_byte)` of the topical cards, best first.
type Found = Result<Vec<(String, usize)>, String>;

#[derive(Default)]
pub(crate) struct Topic {
    cards: PathBuf,                 // converted_dir (per-source) or legacy cards.json
    word: String,                   // text in the field
    active: Option<String>,         // word of the order in the list
    ids: Vec<(String, usize)>,      // its cards: (source_name, start)
    found_n: Option<usize>,         // visible cards found for `active`
    job: Option<(String, PathBuf, Receiver<Found>)>,
    note: String,
    select: bool,                   // select the order when ready (it was the saved one)
    #[cfg(target_os = "android")]
    editing: bool,                  // Android native dialog is open
}

pub(crate) fn bin(base: &Path) -> PathBuf {
    base.join("mods/topic/target/release/rb_topic")
}

fn start(base: &Path, cards: &Path, word: &str) -> (String, PathBuf, Receiver<Found>) {
    let (tx, rx) = channel();
    let (b, c, w) = (base.to_path_buf(), cards.to_path_buf(), word.to_string());
    std::thread::spawn(move || {
        let _ = tx.send(find(&b, &c, &w));
    });
    (word.to_string(), cards.to_path_buf(), rx)
}

pub(crate) fn run(base: &Path, args: &[&Path]) -> Result<(), String> {
    let mut cmd = Command::new(bin(base));
    cmd.args(args);
    #[cfg(target_os = "android")]
    {
        cmd.env("RB_THREADS", "2");
        if let Some(apk) = crate::android::apk_path() {
            cmd.env("RB_APK", apk);
        }
    }
    #[cfg(not(target_os = "android"))]
    cmd.env("RB_THREADS", "4");
    let out = cmd.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(())
    } else {
        Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or(tr("rb_topic упал", "rb_topic crashed")).to_string())
    }
}

fn newer(a: &Path, b: &Path) -> bool {
    let t = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    match (t(a), t(b)) {
        (Some(x), Some(y)) => x > y,
        _ => true,
    }
}

/// One folder per library path (per-source dir or legacy cards.json).
fn lib_dir(base: &Path, cards: &Path) -> PathBuf {
    base.join("data/topic").join(&blake3::hash(cards.to_string_lossy().as_bytes()).to_hex()[..12])
}

/// The library's function words (stop.txt), made when missing; also for the
/// collection's constellations (modules/collection.rs).
pub(crate) fn stop_list(base: &Path, cards: &Path) -> Result<PathBuf, String> {
    let lib = lib_dir(base, cards);
    let stop = lib.join("stop.txt");
    if !stop.is_file() {
        std::fs::create_dir_all(&lib).map_err(|e| e.to_string())?;
        run(base, &[Path::new("stop"), cards, &stop])?;
    }
    Ok(stop)
}

/// The graph of the book `name` (rb_topic book), for the collection's
/// constellations. Once a run the library's book graphs are brought up to date
/// (rb_topic remakes only the stale ones: under a second for ~20 books).
pub(crate) fn book_graph(base: &Path, cards: &Path, name: &str) -> Option<PathBuf> {
    static FRESH: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
    let books = lib_dir(base, cards).join("books");
    let mut fresh = FRESH.lock().unwrap_or_else(|e| e.into_inner());
    if !fresh.contains(&books) {
        let stop = stop_list(base, cards).ok()?;
        std::fs::create_dir_all(&books).ok()?;
        run(base, &[Path::new("book"), cards, &base.join("data/dict"), &stop, &books]).ok()?;
        fresh.push(books.clone());
    }
    let p = books.join(format!("{}.graph", name.replace('/', "_")));
    p.is_file().then_some(p)
}

/// The cards path rb_topic reads for a feed loaded from `feed_path`.
pub(crate) fn cards_of(feed_path: &Path) -> PathBuf {
    if feed_path.is_dir() { feed_path.to_path_buf() } else { feed_path.with_file_name("cards.json") }
}

/// Graphs are made once: the dictionary's on first use, a library's when its cards change.
fn find(base: &Path, cards: &Path, word: &str) -> Found {
    let dir = base.join("data/topic");
    let dict_dir = base.join("data/dict");
    let dict_graph = dir.join("dict.graph");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    // the dictionary graph follows data/dict (on Android dict/*.bin live in the APK, so only rebuild if missing)
    let need_dict = !dict_graph.is_file()
        || ["ru.bin", "en.bin"].iter().any(|f| {
            let p = dict_dir.join(f);
            p.is_file() && newer(&p, &dict_graph)
        });
    if need_dict {
        run(base, &[Path::new("dict"), &dict_dir, &dict_graph])?;
    }
    let lib = lib_dir(base, cards);
    let (stop, books, stamp) = (lib.join("stop.txt"), lib.join("books"), lib.join("built"));
    let dirty = if cards.is_dir() {
        let mut any_newer = !stamp.is_file() || newer(cards, &stamp) || newer(&bin(base), &stamp);
        if !any_newer {
            for e in std::fs::read_dir(cards).into_iter().flatten().flatten() {
                let sf = e.path().join(rb_cards::FILE_NAME);
                if sf.is_file() && newer(&sf, &stamp) {
                    any_newer = true;
                    break;
                }
            }
        }
        any_newer
    } else {
        newer(cards, &stamp) || newer(&bin(base), &stamp)
    };
    if dirty {
        std::fs::create_dir_all(&books).map_err(|e| e.to_string())?;
        if !stop.is_file() || !cards.is_dir() {
            run(base, &[Path::new("stop"), cards, &stop])?;
        }
        run(base, &[Path::new("book"), cards, &dict_dir, &stop, &books])?;
        std::fs::write(&stamp, "").map_err(|e| e.to_string())?;
    }
    let out = lib.join("last.json");
    run(base, &[Path::new("topic"), &dict_dir, &dict_graph, &books, &out, Path::new(word)])?;
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&std::fs::read(&out).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
    let _ = std::fs::write(dir.join("word.txt"), word);
    Ok(select(&rows))
}

/// The selection rule (see the top of the file).
fn select(rows: &[serde_json::Value]) -> Vec<(String, usize)> {
    let mut v: Vec<f64> = rows.iter().filter_map(|r| r["topic"].as_f64()).collect();
    if v.is_empty() {
        return Vec::new();
    }
    v.sort_by(f64::total_cmp);
    let thr = 0.6 * v[(v.len() as f64 * 0.97) as usize % v.len()];
    let mut by: HashMap<&str, Vec<(f64, String, usize)>> = HashMap::new();
    for r in rows {
        let (Some(t), Some(id), Some(src)) = (r["topic"].as_f64(), r["id"].as_u64(), r["source"].as_str()) else { continue };
        let u = r["u"].as_f64(); // none: too short to tell, neither cut nor pushed down
        if t <= 0.0 || t < thr || u.is_some_and(|u| u >= 0.95) {
            continue;
        }
        let pen = u.map_or(1.0, |u| 0.5 + 0.5 * (u / 0.4).min(1.0));
        by.entry(src).or_default().push((t * pen, src.to_string(), id as usize));
    }
    let mut books: Vec<(f64, f64, Vec<(f64, String, usize)>)> = by
        .into_values()
        .map(|mut x| {
            x.sort_by(|a, b| b.0.total_cmp(&a.0));
            let n = x.len() as f64;
            (0.5 / n, 1.0 / n, x)
        })
        .collect();
    books.sort_by(|a, b| (&a.2[0].1, a.2[0].2).cmp(&(&b.2[0].1, b.2[0].2))); // fixed order between equal turns
    let mut out = Vec::new();
    let mut at = vec![0usize; books.len()];
    loop {
        let Some(k) = (0..books.len()).filter(|&k| at[k] < books[k].2.len()).min_by(|&a, &b| books[a].0.total_cmp(&books[b].0)) else { break };
        let item = &books[k].2[at[k]];
        out.push((item.1.clone(), item.2));
        at[k] += 1;
        books[k].0 += books[k].1;
    }
    out
}

impl Topic {
    /// The feed was (re)loaded from `feed_path`; the word of the last session runs again.
    fn set_cards(&mut self, base: &Path, feed_path: &Path) {
        if !bin(base).is_file() {
            return;
        }
        let cards = cards_of(feed_path);
        let first = self.cards.as_os_str().is_empty();
        let saved = std::fs::read_to_string(base.join("data/topic/word.txt")).unwrap_or_default().trim().to_string();
        let was_selected = first
            && std::fs::read(base.join("data/settings.json"))
                .ok()
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
                .is_some_and(|v| v["order"] == ID);
        self.cards = cards;
        if first {
            self.word = saved.clone();
            self.select = was_selected;
        }
        let w = self.active.clone().unwrap_or(saved);
        if !w.is_empty() {
            self.job = Some(start(base, &self.cards, &w));
            self.note = if cfg!(target_os = "android") { String::new() } else { tr("ищу…", "searching…").into() };
        }
    }

    /// A finished search: `Some(select it)`.
    fn finished(&mut self, cx: &Cx) -> Option<bool> {
        let (w, cards, rx) = self.job.as_ref()?;
        match rx.try_recv() {
            Ok(r) => {
                let (w, cards) = (w.clone(), cards.clone());
                self.job = None;
                if cards != self.cards {
                    return None; // the feed changed meanwhile: set_cards started a new search
                }
                match r {
                    Ok(ids) if ids.is_empty() => self.note = trf!("«{w}»: карточек не нашлось", "“{w}”: no cards found"),
                    Ok(ids) => {
                        self.active = Some(w);
                        self.ids = ids;
                        return Some(std::mem::take(&mut self.select));
                    }
                    Err(e) => self.note = trf!("не вышло: {e}", "failed: {e}"),
                }
                None
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                cx.ctx.request_repaint_after(std::time::Duration::from_millis(150));
                None
            }
            Err(_) => {
                self.job = None;
                None
            }
        }
    }
}

/// Its place among the modules (lower is asked first; see modules/mod.rs).
pub(crate) const ORDER: u32 = 80;

pub(crate) fn new() -> Box<dyn crate::core_ui::Module> {
    Box::new(Topic::default())
}

impl Module for Topic {
    fn id(&self) -> &'static str {
        ID
    }

    fn any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn event(&mut self, cx: &mut Cx, e: &Event) -> Flow {
        if let Event::Library { feed } = e {
            let base = cx.base().to_path_buf();
            self.set_cards(&base, feed);
        }
        Flow::Pass
    }

    /// Each frame: a finished search becomes the order «Слово дня: …»; after a filter
    /// change or a re-cut the order is put back into the list.
    fn poll(&mut self, cx: &mut Cx) {
        #[cfg(target_os = "android")]
        if self.editing {
            match crate::android::topic_result() {
                None => cx.ctx.request_repaint_after(std::time::Duration::from_millis(150)),
                Some(None) => self.editing = false,
                Some(Some(w)) => {
                    self.editing = false;
                    let w = w.trim().to_string();
                    if !w.is_empty() {
                        self.word = w.clone();
                        self.job = Some(start(cx.base(), &self.cards, &w));
                        self.note.clear();
                        self.select = true;
                    }
                }
            }
        }
        let done = self.finished(cx);
        let missing = !cx.orders().iter().any(|m| m.id == ID);
        if done.is_none() && !(missing && self.active.is_some() && self.job.is_none()) {
            return;
        }
        // card (source, start) -> feed cards; hidden ones stay out, the rest of the current order follows
        let lib = cx.lib();
        let ix: HashMap<(&str, usize), usize> = lib
            .feed
            .cards
            .iter()
            .enumerate()
            .map(|(i, c)| ((lib.feed.sources[c.s].name.as_str(), c.start), i))
            .collect();
        let word = self.active.clone().unwrap_or_default();
        let mut seen = std::collections::HashSet::new();
        let mut order: Vec<usize> = Vec::new();
        for (src, start) in &self.ids {
            let Some(&i) = ix.get(&(src.as_str(), *start)) else { continue };
            if cx.view().hidden[i] {
                continue;
            }
            // a text in several copies (txt, epub…) once
            let c = &lib.feed.cards[i];
            let t = crate::store::text(&lib.feed.sources[c.s].text_file);
            let head: String = t.get(c.start..c.end).unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
            if seen.insert(head) {
                order.push(i);
            }
        }
        let n_top = order.len();
        self.found_n = Some(n_top);
        self.note = if cfg!(target_os = "android") {
            String::new()
        } else {
            trf!("«{word}»: {n_top} карточек по теме, дальше обычная лента", "“{word}”: {n_top} cards on the topic, then the usual feed")
        };
        let base_order = cx.orders().iter().find(|m| m.id == "sequential").and_then(|m| m.order.clone()).unwrap_or_else(|| cx.view().ix.clone());
        let top: std::collections::HashSet<usize> = order.iter().copied().collect();
        order.extend(base_order.into_iter().filter(|i| !top.contains(i)));
        // in the order selector «По теме» (the «Слово дня» row below shows the word)
        let m = crate::mods::OrderMod::made(ID, &format!("Слово дня: {word}"), order).en(&format!("Word of the day: {word}")).short("По теме", "On topic");
        cx.put_order(m, done == Some(true));
    }

    /// ⚙: the word field, inside the «ЛЕНТА» card under the order selector.
    fn settings(&mut self, cx: &mut Cx, ui: &mut egui::Ui, at: Slot) {
        if at != Slot::Order || !bin(cx.base()).is_file() {
            return;
        }
        hairline(ui);
        #[cfg(target_os = "android")]
        {
            let busy = self.job.is_some();
            let sans = cx.fam().sans.clone();
            let w = self.word.trim();
            let val = if busy {
                tr("ищу…", "searching…").to_owned()
            } else if w.is_empty() {
                tr("выбрать", "choose").to_owned()
            } else if let Some(n) = self.found_n.filter(|_| self.active.as_deref() == Some(w)) {
                format!("«{w}» · {n}")
            } else {
                format!("«{w}»")
            };
            if nav_row(ui, &sans, tr("Слово дня", "Word of the day"), &val, !w.is_empty() || busy, !busy && !self.editing).clicked() {
                crate::android::edit_topic(&self.word);
                self.editing = true;
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            ui.add_space(k(3.0));
            ui.horizontal(|ui| {
                ui.add_space(k(8.0));
                ui.label(egui::RichText::new(tr("Слово дня", "Word of the day")).size(fs(13.5)));
                let (_, go) = crate::textin::field(ui, &mut self.word, tr("тема…", "topic…"), fs(145.0));
                let busy = self.job.is_some();
                if busy {
                    ui.add(egui::Spinner::new().size(fs(12.0)).color(ACC));
                } else if (go || ui.button(egui::RichText::new(tr("Найти", "Find")).size(fs(12.5))).clicked()) && !self.word.trim().is_empty() {
                    let w = self.word.trim().to_string();
                    self.job = Some(start(cx.base(), &self.cards, &w));
                    self.note = tr("ищу…", "searching…").into();
                    self.select = true;
                }
            });
            ui.add_space(k(3.0));
        }
        if !self.note.is_empty() {
            ui.horizontal(|ui| {
                ui.add_space(k(8.0));
                ui.vertical(|ui| ui.label(egui::RichText::new(&self.note).size(fs(11.8)).color(MUTE)));
            });
            ui.add_space(k(2.0));
        }
    }
}
