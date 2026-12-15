//! «Коллекция»: the cards bought with the bytes read (rules: collection.rs).
//! - collecting: a long press on the card text (the ring fills, ~0.7 s; on the phone
//!   away from words — a long press on a word selects it), key C, or «В коллекцию»
//!   in the book menu; the text selection's menu offers
//!   «В коллекцию · X KB» (on a card already collected: «Цитата», the selection
//!   becomes the item's quote). Nothing new on the feed's screen.
//! - ⚙ → «Коллекция»: the grid; a tap opens the card full screen, with
//!   «Цитата» (back to the card in the feed to select one), «Улучшить» (burn a
//!   donor of the next tier, after a confirmation) and «Вернуть» (half its price
//!   back, the card gone, its text collectable again).
//! - a collected card's concepts come from rb_topic (`rb_topic card`, the book
//!   graph's own tokenizer, dictionary headwords and function words), made in
//!   the background once and kept in the item; the layout is constel.rs.
//! - a Legendary card's sky moves with the tilt: the phone's gravity sensor,
//!   on the computer the mouse over the card.

use crate::cardart::{self, Fonts, Sky};
use crate::collection::{Collection, No, Tier};
use crate::constel::{self, Constel, Graph};
use crate::tr;
use crate::core_ui::{Bind, Cx, Event, Input, MenuAction, Module, Scope, SelAction, Slot, Trigger};
use crate::{ACC, CARD, FG, MUTE, annotations, earn, fs, hairline, k, nav_row, phone_ui, pill_button, sky, store};
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Id, Key, Pos2, Rect, Sense, Stroke, Vec2, pos2, vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};

/// Actions in the selection menu (only «Цитата» on a card already collected).
const QUOTE: u8 = 1;

/// A card just collected, being revealed over the feed.
struct Showing {
    id: u64,
    asked: f64,        // when it was collected
    t0: Option<f64>,   // when the reveal started (its concepts and sky ready, or waited long enough)
    buzzed: bool,      // the tier's pulse given (Epic and up, the phone)
    played: usize,     // sounds played so far (see `sounds`)
}

/// The reveal's sounds in time (the phone plays them, sfx/make.py makes them):
/// (when, sound, pan). Each star as it lights (5 pitches in turn, panned by where
/// it is), a line's scan from the second star on, the final 0.9 s before the frame
/// flashes (its swell lands on the flash). Nothing for the sky or the word's flight.
fn sounds(rv: &cardart::Reveal, con: &Constel) -> Vec<(f32, i32, f32)> {
    let mut v = Vec::new();
    for (n, (i, t)) in rv.stars_in_order().into_iter().enumerate() {
        let pan = con.stars.get(i).map_or(0.0, |s| (s.x - 0.5) * 0.8);
        v.push((t, (n % 5) as i32, pan));
    }
    v.push(((rv.frame_at() - 0.9).max(0.0), 6, 0.0));
    v.sort_by(|a, b| a.0.total_cmp(&b.0));
    v
}

#[cfg_attr(not(target_os = "android"), allow(unused_variables))]
fn play(k: i32, pan: f32) {
    #[cfg(target_os = "android")]
    crate::android::sound(k, pan);
}

/// How long the reveal waits for the card's concepts and sky before it starts anyway (s).
const REVEAL_WAIT: f64 = 3.0;

#[derive(Default)]
pub(crate) struct Collect {
    showing: Option<Showing>,
    col: Option<Collection>,
    cards: PathBuf, // what rb_topic reads (see topic.rs)
    con: HashMap<u64, Constel>,
    graphs: Vec<(u64, Receiver<Option<Graph>>)>,
    open: Option<u64>,                 // the card shown full screen
    sky: Option<(u64, (u32, u32), Sky)>,
    sky_job: Option<(u64, (u32, u32), Receiver<Vec<sky::Layer>>)>,
    pick: Option<u64>,                 // choosing a donor for this item
    confirm: Option<(u64, u64)>,       // (item, donor): burn?
    giving_back: Option<u64>,          // this item: return it for half its price?
    sel: Option<(&'static str, u8)>,   // the selection menu's action for the current card
    tilt: Vec2,
    tilt0: Option<(f32, f32)>,         // the phone: gravity when the card opened
    tilt_on: bool,
    sort: u8,                          // 0: newest, 1: rarity, 2: book
    synced_counts: Option<usize>,      // last item count published to the store
    published: Vec<String>,            // the source hashes with a published count
    hold: Option<(f64, bool)>,         // a long press that may buy the card: start, ticked
}

/// The current card: (source, start, end, hash).
fn here(cx: &mut Cx) -> Option<(usize, usize, usize, String)> {
    let ix = cx.cur()?;
    let c = &cx.lib().feed.cards[ix];
    let (s, a, b) = (c.s, c.start, c.end);
    let h = cx.ann().0.hash(s)?.to_owned();
    Some((s, a, b, h))
}

fn fonts(cx: &Cx) -> Fonts {
    Fonts { serif: cx.fam().serif.clone(), sans: cx.fam().sans.clone() }
}

/// The price of a card of the book with `hash` (its text file `file`): less, the
/// further the book has been read (collection.rs).
fn price_here(cx: &mut Cx, hash: &str, file: &str) -> u64 {
    let size = store::text(file).len().max(1) as f64;
    let read = cx.earn().read_in(hash) as f64 / size;
    crate::collection::price(read)
}

/// Today's price of `item` (with its book's discount), for a card collected before
/// prices were kept; its book may be gone from the library (then no discount).
fn price_now(cx: &mut Cx, item: &crate::collection::Item) -> u64 {
    let file = {
        let (ann, lib) = cx.ann();
        (0..lib.feed.sources.len()).find(|&s| ann.hash(s) == Some(item.source.as_str())).map(|s| lib.feed.sources[s].text_file.clone())
    };
    match file {
        Some(f) => price_here(cx, &item.source, &f),
        None => crate::collection::price(0.0),
    }
}

/// The start of an item's sky files' names in data/collection/sky/ (see want_sky).
fn sky_key(item: &crate::collection::Item) -> String {
    blake3::hash(item.text.as_bytes()).to_hex()[..16].to_string()
}

/// «Не хватает 1,2 КБ» etc.
fn why(n: &No) -> String {
    match n {
        No::Have(_) => tr("Уже в коллекции", "Already in the collection").into(),
        No::Burned => tr("Этот текст сожжён при улучшении: собрать нельзя", "This text was burned in an upgrade: it cannot be collected").into(),
        No::Poor { need, have } => trf!("Не хватает: нужно {}, есть {}", "Not enough: needs {}, you have {}", earn::fmt_bytes(*need), earn::fmt_bytes(*have)),
    }
}

/// The concept graph of `text` from rb_topic (None: rb_topic is not there or failed).
fn graph_of(base: &Path, data: &Path, cards: &Path, id: u64, text: &str, book: &str) -> Option<Graph> {
    if !super::topic::bin(base).is_file() {
        return None;
    }
    let stop = super::topic::stop_list(base, cards).ok()?;
    let dir = data.join("collection");
    std::fs::create_dir_all(&dir).ok()?;
    let (inp, out) = (dir.join(format!("card-{id}.txt")), dir.join(format!("card-{id}.json")));
    std::fs::write(&inp, text).ok()?;
    // the links between the card's concepts come from the whole book's graph
    let bg = super::topic::book_graph(base, cards, book);
    let dict = base.join("data/dict");
    let mut args: Vec<&Path> = vec![Path::new("card"), &dict, &stop, &inp, &out];
    if let Some(bg) = &bg {
        args.push(bg);
    }
    let r = super::topic::run(base, &args);
    let g = r.ok().and_then(|_| std::fs::read(&out).ok()).and_then(|b| serde_json::from_slice(&b).ok());
    let _ = std::fs::remove_file(&inp);
    let _ = std::fs::remove_file(&out);
    g
}

/// The store key of the per-book collected count (scope: the source).
pub(crate) const COUNT_KEY: &str = "collection.count";
/// The store key of the book the Library window is narrowed to: {"hash", "title"}
/// (global; the sources page sets it, the collection's section shows only that book).
pub(crate) const LIB_SOURCE_KEY: &str = "library.source";

pub(crate) fn lib_source(cx: &Cx) -> Option<(String, String)> {
    let v = cx.get(Scope::Global, LIB_SOURCE_KEY)?;
    Some((v["hash"].as_str()?.to_owned(), v["title"].as_str()?.to_owned()))
}

pub(crate) fn set_lib_source(cx: &mut Cx, f: Option<(String, String)>) {
    let v = f.map_or(serde_json::Value::Null, |(h, t)| serde_json::json!({ "hash": h, "title": t }));
    cx.put(Scope::Global, LIB_SOURCE_KEY, v);
}

impl Collect {
    fn col(&mut self, cx: &Cx) -> &mut Collection {
        self.col.get_or_insert_with(|| Collection::open(cx.data_dir()))
    }

    /// How many cards of source `s` are collected.
    fn count_for(&mut self, cx: &mut Cx, s: usize) -> usize {
        let Some(h) = cx.ann().0.hash(s).map(str::to_owned) else { return 0 };
        self.col(cx).items().iter().filter(|i| i.source == h).count()
    }

    fn graph_job(&mut self, cx: &Cx, id: u64, text: String, book: String) {
        let (base, data, cards) = (cx.base().to_path_buf(), cx.data_dir().to_path_buf(), self.cards.clone());
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(graph_of(&base, &data, &cards, id, &text, &book));
        });
        self.graphs.push((id, rx));
    }

    /// Collects the current card.
    fn collect(&mut self, cx: &mut Cx) {
        let Some((s, a, b, h)) = here(cx) else { return };
        let (title, name, file) = {
            let src = &cx.lib().feed.sources[s];
            (src.title.clone(), src.name.clone(), src.text_file.clone())
        };
        let text = store::text(&file);
        let Some(text) = text.get(a..b).map(str::to_owned) else { return cx.toast(tr("Текст источника изменился", "The source's text changed")) };
        let balance = cx.earn().balance();
        let need = price_here(cx, &h, &file);
        let need = match self.col(cx).check(&h, a, b, need, balance) {
            Ok(n) => n,
            Err(n) => return cx.toast(why(&n)),
        };
        if !cx.earn().spend(need) {
            return;
        }
        let lang = crate::squeeze::lang(&text);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let id = self.col(cx).add(&h, &title, &name, a, b, &text, lang, now);
        self.col(cx).set_paid(id, need);
        self.graph_job(cx, id, text, name);
        self.showing = Some(Showing { id, asked: cx.now, t0: None, buzzed: false, played: 0 });
        play(-1, 0.0); // the phone: the sounds load while the card is made
        cx.ctx.request_repaint();
    }

    /// The selection becomes the quote of the collected card it is on.
    fn quote(&mut self, cx: &mut Cx, shown: &str) {
        let Some((_, a, b, h)) = here(cx) else { return };
        let Some(item) = self.col(cx).at(&h, a, b).cloned() else { return };
        match annotations::locate(&item.text, shown) {
            Some((qa, qb)) if self.col(cx).set_quote(item.id, qa, qb) => cx.toast(tr("Цитата сохранена", "Quote saved")),
            _ => cx.toast(tr("Не нашёл это место в тексте карточки", "Could not find this place in the card's text")),
        }
    }

    fn constel(&mut self, id: u64) -> Option<&Constel> {
        if !self.con.contains_key(&id) {
            let item = self.col.as_ref()?.get(id)?;
            let g = item.graph.clone().unwrap_or_default();
            let seed = constel::seed_of(blake3::hash(item.text.as_bytes()).as_bytes());
            self.con.insert(id, constel::build(&g, &item.text, seed));
        }
        self.con.get(&id)
    }

    /// The sky of the open card at `px` (made in the background, once).
    fn want_sky(&mut self, cx: &Cx, id: u64, px: (u32, u32)) {
        if self.sky.as_ref().is_some_and(|s| s.0 == id && s.1 == px) || self.sky_job.as_ref().is_some_and(|j| j.0 == id && j.1 == px) {
            return;
        }
        let Some(item) = self.col.as_ref().and_then(|c| c.get(id)) else { return };
        let th = blake3::hash(item.text.as_bytes());
        let spec = sky::Spec {
            w: px.0,
            h: px.1,
            tier: item.tier,
            seed: constel::seed_of(th.as_bytes()),
            book: constel::seed_of(blake3::hash(item.source.as_bytes()).as_bytes()),
            bytes: item.bytes(),
            ratio: sky::ratio(&item.text),
        };
        let key = format!("{}-{}", sky_key(item), item.tier.name().to_lowercase());
        let dir = cx.data_dir().join("collection/sky");
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(sky::cached(&dir, &key, &spec));
        });
        self.sky_job = Some((id, px, rx));
    }

    fn poll_jobs(&mut self, cx: &mut Cx) {
        let mut done = Vec::new();
        self.graphs.retain(|(id, rx)| match rx.try_recv() {
            Ok(g) => {
                done.push((*id, g));
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(_) => false,
        });
        for (id, g) in done {
            if let Some(g) = g {
                self.col(cx).set_graph(id, g);
            }
            self.con.remove(&id);
            cx.ctx.request_repaint();
        }
        if !self.graphs.is_empty() || self.sky_job.is_some() {
            cx.ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
        if let Some((id, px, rx)) = &self.sky_job
            && let Ok(layers) = rx.try_recv()
        {
            let (id, px) = (*id, *px);
            let margin_px = layers.first().map_or(0.0, |l| (l.img.width() as f32 - px.0 as f32) / 2.0);
            let layers = layers
                .into_iter()
                .map(|l| {
                    let size = [l.img.width() as usize, l.img.height() as usize];
                    let img = egui::ColorImage::from_rgba_unmultiplied(size, l.img.as_raw());
                    (l.kind, cx.ctx.load_texture(format!("sky-{id}-{}", l.kind.name()), img, egui::TextureOptions::LINEAR))
                })
                .collect();
            self.sky = Some((id, px, Sky { layers, margin_px }));
            self.sky_job = None;
            cx.ctx.request_repaint();
        }
    }

    /// The selection menu's action for the current card: only «Цитата» if already collected.
    fn sel_for_current(&mut self, cx: &mut Cx) {
        self.sel = None;
        let Some((_, a, b, h)) = here(cx) else { return };
        if self.col(cx).at(&h, a, b).is_some() {
            self.sel = Some((tr("Цитата", "Quote"), QUOTE));
        }
    }

    fn set_tilt(&mut self, on: bool) {
        if self.tilt_on != on {
            self.tilt_on = on;
            self.tilt0 = None;
            #[cfg(target_os = "android")]
            crate::android::tilt_on(on);
        }
    }

    /// The tilt (-1..1 each way), low-pass filtered: the phone's gravity, or the mouse over `card`.
    #[cfg_attr(target_os = "android", allow(unused_variables))]
    fn update_tilt(&mut self, cx: &Cx, card: Rect) {
        #[allow(unused_mut)]
        let mut target = Vec2::ZERO;
        #[cfg(target_os = "android")]
        if let Some((x, y)) = crate::android::tilt() {
            let z = *self.tilt0.get_or_insert((x, y));
            target = vec2(-(x - z.0) / 1.6, (y - z.1) / 1.6);
        }
        #[cfg(not(target_os = "android"))]
        if let Some(p) = cx.ctx.input(|i| i.pointer.hover_pos()) {
            let d = p - card.center();
            target = vec2(d.x / (card.width() / 2.0), d.y / (card.height() / 2.0));
        }
        let target = vec2(target.x.clamp(-1.0, 1.0), target.y.clamp(-1.0, 1.0));
        self.tilt += (target - self.tilt) * 0.24;
        if (target - self.tilt).length() > 0.002 || cfg!(target_os = "android") {
            cx.ctx.request_repaint_after(std::time::Duration::from_millis(16));
        }
    }

    /// The open card, full screen, with its actions.
    /// Where a card is shown full screen (the card, and its sky's size in px).
    fn place(cx: &Cx, tier: Tier) -> (Rect, (u32, u32)) {
        Self::place_above(cx, tier, if phone_ui() { k(108.0) } else { 64.0 })
    }

    /// As `place`, with `bar` (points) kept free under the card for its actions.
    fn place_above(cx: &Cx, tier: Tier, bar: f32) -> (Rect, (u32, u32)) {
        let full = cx.full();
        let pad = if phone_ui() { k(16.0) } else { 24.0 };
        let size = cardart::fit(vec2((full.width() - pad * 2.0).max(160.0), (full.height() - bar - pad * 1.5).max(200.0))).min(vec2(750.0, 1050.0));
        let card = Rect::from_center_size(pos2(full.center().x, full.top() + (full.height() - bar) * 0.5), size);
        let ppp = cx.ctx.pixels_per_point();
        let art = cardart::art_rect(card, tier);
        (card, ((art.width() * ppp).round() as u32, (art.height() * ppp).round() as u32))
    }

    /// The reveal of the card just collected, over the feed (cardart::draw_at): it
    /// starts once its concepts and sky are made; a tap skips to the end, the next closes.
    fn reveal(&mut self, cx: &mut Cx) {
        let Some(sh) = &self.showing else { return };
        let id = sh.id;
        let Some(item) = self.col.as_ref().and_then(|c| c.get(id)).cloned() else {
            self.showing = None;
            return;
        };
        let (card, px) = Self::place(cx, item.tier);
        self.want_sky(cx, id, px);
        let sky_ready = self.sky.as_ref().is_some_and(|s| s.0 == id && s.1 == px);
        let graph_ready = !self.graphs.iter().any(|g| g.0 == id);
        let now = cx.now;
        let sh = self.showing.as_mut().expect("showing");
        if sh.t0.is_none() && ((sky_ready && graph_ready) || now - sh.asked > REVEAL_WAIT) {
            sh.t0 = Some(now);
            crate::haptics::thud();
        }
        let full = cx.full();
        cx.claim(full);
        let legend = item.tier == Tier::Legendary;
        self.set_tilt(legend);
        if legend {
            self.update_tilt(cx, card);
        }
        self.constel(id);
        let con = self.con.get(&id).expect("constel");
        let rv = cardart::Reveal::new(con);
        let sh = self.showing.as_mut().expect("showing");
        let t = sh.t0.map_or(0.0, |t0| (now - t0) as f32);
        let started = sh.t0.is_some();
        // strong vibration pulse as the card's frame flashes (for every tier)
        if started && !sh.buzzed && rv.cues().iter().any(|&(k, at)| k == "frame" && t >= at) {
            sh.buzzed = true;
            crate::haptics::impact();
        }
        if started {
            let snd = sounds(&rv, con);
            while let Some(&(at, k, pan)) = snd.get(sh.played)
                && at <= t
            {
                if t - at < 0.25 {
                    play(k, pan); // a frame late is fine; far behind (the app was away) is skipped
                    if k < 5 {
                        crate::haptics::detent();
                    }
                }
                sh.played += 1;
            }
        }
        let f = fonts(cx);
        let sky = self.sky.as_ref().filter(|s| s.0 == id && s.1 == px).map(|s| &s.2);
        let tilt = self.tilt;
        let done = t >= rv.len();
        let replaying = self.open.is_some();
        let tapped = egui::Area::new(Id::unique("collection-reveal")).fixed_pos(full.min).order(egui::Order::Tooltip).show(&cx.ctx, |ui| {
            let (bg, resp) = ui.allocate_exact_size(full.size(), Sense::click());
            ui.painter().rect_filled(bg, 0.0, Color32::from_black_alpha(245));
            if started {
                cardart::draw_at(ui.painter(), card, &item, con, sky, tilt, &f, Some((&rv, t)));
            }
            if done {
                let font = FontId::new(fs(13.0), cx.fam().sans.clone());
                let msg = if replaying { tr("Коснитесь, чтобы вернуться", "Tap to go back") } else { tr("В коллекции · коснитесь, чтобы закрыть", "In the collection · tap to close") };
                ui.painter().text(pos2(full.center().x, card.bottom() + 22.0), Align2::CENTER_CENTER, msg, font, MUTE);
            }
            resp.clicked()
        });
        if tapped.inner || cx.key(Key::Escape) || cx.key(Key::Space) {
            match self.showing.as_mut().and_then(|s| s.t0.as_mut()) {
                Some(t0) if !done => {
                    *t0 = now - rv.len() as f64; // to the end at once, its sounds left out
                }
                _ => {
                    self.showing = None;
                    if self.open.is_none() {
                        self.set_tilt(false);
                    }
                }
            }
        }
        cx.ctx.request_repaint();
    }

    fn view(&mut self, cx: &mut Cx) {
        let Some(id) = self.open else {
            self.set_tilt(false);
            return;
        };
        if self.showing.is_some() {
            self.reveal(cx);
            return;
        }
        let Some(item) = self.col.as_ref().and_then(|c| c.get(id)).cloned() else {
            self.open = None;
            return;
        };
        let full = cx.full();
        let donors = self.col.as_ref().map_or(0, |c| c.donors(id).len());
        let next = item.tier.next();
        let now_price = if self.col(cx).paid(id).is_some() { 0 } else { price_now(cx, &item) };
        let refund = self.col.as_ref().and_then(|c| c.refund(id, now_price)).unwrap_or(0);
        let up = match next {
            Some(_) if donors > 0 => trf!("Улучшить ({donors})", "Upgrade ({donors})"),
            Some(_) => tr("Улучшить (0)", "Upgrade (0)").into(),
            None => tr("Макс.", "Max").into(),
        };
        let can_up = next.is_some() && donors > 0;
        let back = trf!("Вернуть · {}", "Return · {}", earn::fmt_bytes(refund));
        // the actions wrap into as many rows as the screen needs (five of them do not fit one
        // row on a phone): the card leaves room for all the rows, none is cut off at the bottom
        let sans = cx.fam().sans.clone();
        let bar_w = (full.width() - k(24.0)).min(560.0);
        let labels: [(&str, bool); 4] = [(tr("Цитата", "Quote"), false), (&up, false), (&back, false), (tr("Повтор", "Replay"), false)];
        let (pad_x, pill_h, gap) = if phone_ui() { (11.0 * crate::dp(), 44.0 * crate::dp(), k(8.0)) } else { (9.0, 28.0, k(8.0)) };
        let mut rows = 1;
        let mut x = 0.0;
        for (t, icon) in labels {
            let w = cx.ctx.fonts_mut(|f| f.layout_no_wrap(t.to_owned(), FontId::new(fs(12.6), sans.clone()), FG)).size().x + pad_x * 2.0 + if icon { k(15.0) } else { 0.0 };
            if x > 0.0 && x + gap + w > bar_w {
                rows += 1;
                x = w;
            } else {
                x += if x > 0.0 { gap + w } else { w };
            }
        }
        let bar_h = rows as f32 * pill_h + (rows - 1) as f32 * gap;
        let (card, px) = Self::place_above(cx, item.tier, bar_h + k(30.0));
        self.want_sky(cx, id, px);
        let legend = item.tier == Tier::Legendary;
        self.set_tilt(legend);
        if legend {
            self.update_tilt(cx, card);
        }
        let f = fonts(cx);
        self.constel(id);
        let con = self.con.get(&id).expect("constel");
        let sky = self.sky.as_ref().filter(|s| s.0 == id && s.1 == px).map(|s| &s.2);
        let tilt = self.tilt;
        let mut act = None;
        let resp = egui::Area::new(Id::unique("collection-view")).fixed_pos(full.min).order(egui::Order::Foreground).show(&cx.ctx, |ui| {
            let (bg, bg_resp) = ui.allocate_exact_size(full.size(), Sense::click());
            ui.painter().rect_filled(bg, 0.0, Color32::from_black_alpha(250));
            cardart::draw(ui.painter(), card, &item, con, sky, tilt, &f);
            // the actions under the card, in the rows measured above
            let top = (card.bottom() + k(14.0)).min(full.bottom() - k(8.0) - bar_h);
            let bar_rect = Rect::from_min_max(pos2(full.center().x - bar_w * 0.5, top), pos2(full.center().x + bar_w * 0.5, top + bar_h));
            ui.scope_builder(egui::UiBuilder::new().max_rect(bar_rect), |ui| {
                // rows top-aligned: a centred cross axis puts the second row below the whole
                // rect, off the screen (the actions after the first row were never seen)
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Min).with_main_wrap(true).with_main_align(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing = vec2(k(8.0), k(8.0));
                    if pill_button(ui, &sans, None, tr("Цитата", "Quote"), false, true).clicked() {
                        act = Some(0);
                    }
                    if pill_button(ui, &sans, None, &up, can_up, can_up).clicked() {
                        act = Some(1);
                    }
                    if pill_button(ui, &sans, None, &back, false, true).clicked() {
                        act = Some(4);
                    }
                    if pill_button(ui, &sans, None, tr("Повтор", "Replay"), false, true).clicked() {
                        act = Some(3);
                    }
                });
            });
            let click_pos = bg_resp.interact_pointer_pos().unwrap_or(Pos2::ZERO);
            // closing: a tap anywhere off the card and its buttons (the buttons take their own
            // taps), or Back / Esc (`keys`); no button of its own
            bg_resp.clicked() && !card.contains(click_pos)
        });
        if resp.inner {
            act = Some(2);
        }
        match act {
            Some(0) => self.go_quote(cx, id),
            Some(1) => self.pick = Some(id),
            Some(4) => self.giving_back = Some(id),
            Some(2) => {
                self.open = None;
                self.set_tilt(false);
            }
            Some(3) => {
                self.showing = Some(Showing { id, asked: cx.now, t0: None, buzzed: false, played: 0 });
                play(-1, 0.0);
                cx.ctx.request_repaint();
            }
            _ => {}
        }
    }

    /// «Цитата»: back to the card in the feed, to select the quote there.
    fn go_quote(&mut self, cx: &mut Cx, id: u64) {
        let Some(item) = self.col.as_ref().and_then(|c| c.get(id)).cloned() else { return };
        let ix = {
            let (ann, lib) = cx.ann();
            let s = (0..lib.feed.sources.len()).find(|&s| ann.hash(s) == Some(item.source.as_str()));
            s.and_then(|s| lib.feed.cards.iter().position(|c| c.s == s && c.start < item.end && item.start < c.end))
        };
        match ix {
            Some(ix) => {
                self.open = None;
                self.set_tilt(false);
                cx.close_settings();
                cx.goto(ix);
                cx.toast(if phone_ui() { tr("Выделите цитату долгим нажатием на слово и нажмите «Цитата»", "Select the quote with a long press on a word and press “Quote”") } else { tr("Выделите цитату (Shift + двойной клик по слову) и нажмите «Цитата»", "Select the quote (Shift + double click on a word) and press “Quote”") });
            }
            None => cx.toast(tr("Этого текста сейчас нет в ленте", "This text is not in the feed now")),
        }
    }

    /// «Вернуть»: the confirmation, then half the price back, the card gone (its sky
    /// files too) and its text collectable again.
    fn return_ui(&mut self, cx: &mut Cx) {
        let Some(id) = self.giving_back else { return };
        let Some(item) = self.col.as_ref().and_then(|c| c.get(id)).cloned() else {
            self.giving_back = None;
            return;
        };
        let now_price = if self.col(cx).paid(id).is_some() { 0 } else { price_now(cx, &item) };
        let amount = self.col.as_ref().and_then(|c| c.refund(id, now_price)).unwrap_or(0);
        let full = cx.full();
        let sans = cx.fam().sans.clone();
        let mut act = None;
        egui::Area::new(Id::unique("collection-return")).anchor(Align2::CENTER_CENTER, Vec2::ZERO).order(egui::Order::Tooltip).show(&cx.ctx, |ui| {
            egui::Frame::new().fill(CARD).stroke(Stroke::new(1.0, ACC)).corner_radius(CornerRadius::same(12)).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                ui.set_width(380.0_f32.min(full.width() - 40.0));
                ui.label(egui::RichText::new(trf!("Вернуть карточку за {}?", "Return the card for {}?", earn::fmt_bytes(amount))).font(FontId::new(fs(15.0), sans.clone())).color(FG));
                ui.label(
                    egui::RichText::new(trf!("Это половина её цены. Карточка «{}» ({}) уйдёт из коллекции, её текст можно будет собрать снова.", "That is half its price. The card “{}” ({}) leaves the collection; its text can be collected again.", item.title, item.tier.name()))
                        .size(fs(12.5))
                        .color(MUTE),
                );
                ui.horizontal(|ui| {
                    if ui.button(tr("Вернуть", "Return")).clicked() {
                        act = Some(true);
                    }
                    if ui.button(tr("Отмена", "Cancel")).clicked() {
                        act = Some(false);
                    }
                });
            });
        });
        if cx.key(Key::Escape) {
            act = Some(false);
        }
        match act {
            Some(true) => {
                self.giving_back = None;
                if let Some(item) = self.col(cx).give_back(id) {
                    cx.earn().refund(amount);
                    // its sky, every size and tier it was drawn at
                    let key = sky_key(&item);
                    let dir = cx.data_dir().join("collection/sky");
                    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                        if e.file_name().to_string_lossy().starts_with(&format!("{key}-")) {
                            let _ = std::fs::remove_file(e.path());
                        }
                    }
                    self.con.remove(&id);
                    if self.sky.as_ref().is_some_and(|s| s.0 == id) {
                        self.sky = None;
                    }
                    self.open = None;
                    self.set_tilt(false);
                    cx.toast(trf!("Возвращено {}", "Returned {}", earn::fmt_bytes(amount)));
                }
            }
            Some(false) => self.giving_back = None,
            None => {}
        }
    }

    /// Choosing a donor, then the confirmation.
    fn upgrade_ui(&mut self, cx: &mut Cx) {
        let full = cx.full();
        let f = fonts(cx);
        let sans = cx.fam().sans.clone();
        if let Some((id, donor)) = self.confirm {
            let (Some(item), Some(d)) = (self.col.as_ref().and_then(|c| c.get(id)).cloned(), self.col.as_ref().and_then(|c| c.get(donor)).cloned()) else {
                self.confirm = None;
                return;
            };
            let mut act = None;
            egui::Area::new(Id::unique("collection-confirm")).anchor(Align2::CENTER_CENTER, Vec2::ZERO).order(egui::Order::Tooltip).show(&cx.ctx, |ui| {
                egui::Frame::new().fill(CARD).stroke(Stroke::new(1.0, ACC)).corner_radius(CornerRadius::same(12)).inner_margin(egui::Margin::same(16)).show(ui, |ui| {
                    ui.set_width(380.0_f32.min(full.width() - 40.0));
                    ui.label(egui::RichText::new(trf!("Сжечь «{}» ({})?", "Burn “{}” ({})?", cardart::plain_quote(d.quote_text()).chars().take(60).collect::<String>(), d.tier.name())).font(FontId::new(fs(15.0), sans.clone())).color(FG));
                    ui.label(
                        egui::RichText::new(trf!("Карточка исчезнет, её текст больше никогда нельзя будет собрать. «{}» станет {}.", "The card disappears; its text can never be collected again. “{}” becomes {}.", item.title, item.tier.next().map_or("", |t| t.name())))
                            .size(fs(12.5))
                            .color(MUTE),
                    );
                    ui.horizontal(|ui| {
                        if ui.button(tr("Сжечь и улучшить", "Burn and upgrade")).clicked() {
                            act = Some(true);
                        }
                        if ui.button(tr("Отмена", "Cancel")).clicked() {
                            act = Some(false);
                        }
                    });
                });
            });
            if cx.key(Key::Escape) {
                act = Some(false);
            }
            match act {
                Some(true) => {
                    let r = self.col(cx).upgrade(id, donor);
                    self.confirm = None;
                    self.pick = None;
                    self.con.remove(&id);
                    self.sky = None;
                    match r {
                        Ok(t) => cx.toast(trf!("Теперь {}", "Now {}", t.name())),
                        Err(e) => cx.toast(e),
                    }
                }
                Some(false) => self.confirm = None,
                None => {}
            }
            return;
        }
        let Some(id) = self.pick else { return };
        let donors: Vec<u64> = self.col.as_ref().map_or(Vec::new(), |c| c.donors(id).iter().map(|i| i.id).collect());
        if donors.is_empty() {
            self.pick = None;
            return;
        }
        let mut chosen = None;
        let mut close = false;
        egui::Area::new(Id::unique("collection-pick")).fixed_pos(full.min).order(egui::Order::Tooltip).show(&cx.ctx, |ui| {
            let (bg, bg_resp) = ui.allocate_exact_size(full.size(), Sense::click());
            ui.painter().rect_filled(bg, 0.0, Color32::from_black_alpha(235));
            ui.painter().text(pos2(full.center().x, full.top() + 28.0), Align2::CENTER_CENTER, tr("Кого сжечь?", "Which one to burn?"), FontId::new(fs(16.0), sans.clone()), FG);
            let tw = if phone_ui() { (full.width() - 48.0) / 2.0 } else { 170.0 };
            let ts = vec2(tw, tw * cardart::H / cardart::W);
            let cols = ((full.width() - 24.0) / (ts.x + 12.0)).floor().max(1.0) as usize;
            for (n, d) in donors.iter().enumerate() {
                let (row, colm) = (n / cols, n % cols);
                let x0 = full.center().x - (cols as f32 * (ts.x + 12.0) - 12.0) / 2.0;
                let r = Rect::from_min_size(pos2(x0 + colm as f32 * (ts.x + 12.0), full.top() + 56.0 + row as f32 * (ts.y + 12.0)), ts);
                if let (Some(item), Some(con)) = (self.col.as_ref().and_then(|c| c.get(*d)).cloned(), self.constel(*d)) {
                    cardart::draw(ui.painter(), r, &item, con, None, Vec2::ZERO, &f);
                }
                if ui.interact(r, Id::unique(("donor", *d)), Sense::click()).clicked() {
                    chosen = Some(*d);
                }
            }
            close = bg_resp.clicked();
        });
        if let Some(d) = chosen {
            self.confirm = Some((id, d));
        } else if close || cx.key(Key::Escape) {
            self.pick = None;
        }
    }
}

/// Its place among the modules (lower is asked first; see modules/mod.rs).
pub(crate) const ORDER: u32 = 60;

pub(crate) fn new() -> Box<dyn crate::core_ui::Module> {
    Box::new(Collect::default())
}

impl Module for Collect {
    fn id(&self) -> &'static str {
        "collection"
    }

    fn library_section(&self) -> Option<crate::core_ui::LibSection> {
        Some(crate::core_ui::LibSection { title: tr("Коллекция", "Collection"), place: 1, add: None })
    }

    fn any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn poll(&mut self, cx: &mut Cx) {
        // a light tick once the press is clearly a long one (not on every tap)
        if let Some((t0, ticked)) = &mut self.hold
            && !*ticked
            && cx.now - *t0 > 0.2
        {
            *ticked = true;
            crate::haptics::tick();
        }
        if cx.library_open() != Some(self.id()) && cx.page_open().is_none() && (self.open.is_some() || self.tilt_on) {
            if self.open.is_some() {
                self.showing = None;
            }
            self.open = None;
            self.pick = None;
            self.confirm = None;
            self.giving_back = None;
            self.set_tilt(false);
        }
        // per-book collected counts, published for the Library «Книги» tab (sources):
        // "collection.count" in each source's scope
        let n = self.col(cx).items().len();
        if self.synced_counts != Some(n) {
            let mut counts: HashMap<String, usize> = HashMap::new();
            for it in self.col(cx).items() {
                *counts.entry(it.source.clone()).or_insert(0) += 1;
            }
            for h in std::mem::take(&mut self.published) {
                cx.put(Scope::Source(&h), COUNT_KEY, serde_json::Value::Null);
            }
            for (h, k) in &counts {
                cx.put(Scope::Source(h), COUNT_KEY, (*k).into());
            }
            self.published = counts.into_keys().collect();
            self.synced_counts = Some(n);
        }
        self.poll_jobs(cx);
        self.sel_for_current(cx);
    }

    fn event(&mut self, cx: &mut Cx, e: &Event) -> crate::core_ui::Flow {
        if let Event::Library { feed } = e {
            self.cards = super::topic::cards_of(feed);
            // If the Collection tab was filtered to a book that was just deleted, clear the
            // filter so all cards (including cards from the deleted book!) remain visible.
            if let Some((fh, _)) = lib_source(cx) {
                let still_exists = (0..cx.lib().feed.sources.len()).any(|s| cx.ann().0.hash(s) == Some(fh.as_str()));
                if !still_exists {
                    set_lib_source(cx, None);
                }
            }
            // items collected before their concepts were made (rb_topic missing then)
            let todo: Vec<(u64, String, String)> = self.col(cx).items().iter().filter(|i| i.graph.is_none()).map(|i| (i.id, i.text.clone(), i.name.clone())).collect();
            for (id, t, name) in todo {
                if !self.graphs.iter().any(|g| g.0 == id) {
                    self.graph_job(cx, id, t, name);
                }
            }
        }
        crate::core_ui::Flow::Pass
    }

    /// C and a long press on the text collect the current card (the long press:
    /// the core shows the ring, `Hold` when it closes).
    fn bindings(&self) -> Vec<Bind> {
        vec![
            Bind { action: "collection.collect", input: Input::FeedKey(Key::C, egui::Modifiers::NONE) },
            Bind { action: "collection.collect", input: Input::LongPress { right: false } },
        ]
    }

    fn action(&mut self, cx: &mut Cx, _action: &str, t: &Trigger) -> crate::core_ui::Flow {
        match t {
            Trigger::HoldStart { .. } => self.hold = Some((cx.now, false)),
            Trigger::HoldCancel => self.hold = None,
            Trigger::Hold { .. } => {
                self.hold = None;
                crate::haptics::detent();
                self.collect(cx);
            }
            _ => self.collect(cx),
        }
        crate::core_ui::Flow::Eat
    }

    /// Back on the phone, Esc on the computer: the topmost thing of the collection goes
    /// (a dialog, the donor list, a replay, then the full-screen card) — before ⚙ takes
    /// them, which would close the whole Library instead.
    fn keys(&mut self, cx: &mut Cx, feed: bool) {
        if feed || !(self.giving_back.is_some() || self.confirm.is_some() || self.pick.is_some() || self.open.is_some()) {
            return;
        }
        if !(cx.key(Key::Escape) || cx.key(Key::BrowserBack)) {
            return;
        }
        if self.giving_back.is_some() {
            self.giving_back = None;
        } else if self.confirm.is_some() {
            self.confirm = None;
        } else if self.pick.is_some() {
            self.pick = None;
        } else if self.showing.is_some() && self.open.is_some() {
            self.showing = None; // a replay: back to the card
        } else {
            self.open = None;
            self.showing = None;
            self.set_tilt(false);
        }
        cx.ctx.request_repaint();
    }

    fn modal(&self) -> bool {
        self.open.is_some() || self.pick.is_some() || self.confirm.is_some() || self.giving_back.is_some() || self.showing.is_some()
    }

    fn overlay(&mut self, cx: &mut Cx) {
        if self.open.is_none() {
            self.reveal(cx);
        }
    }

    /// In a book's menu: «Собрать» (the current card) and its collected cards
    /// («Колл. N», or the books when it has none).
    fn source_menu(&mut self, cx: &mut Cx, s: usize, out: &mut Vec<MenuAction>) {
        let n = self.count_for(cx, s);
        out.push(MenuAction { id: "collect", label: tr("Собрать", "Collect").into(), icon: Some(crate::Icon::Star) });
        out.push(MenuAction { id: "open", label: if n > 0 { trf!("Колл. {n}", "Coll. {n}") } else { tr("Книги", "Books").into() }, icon: None });
    }

    fn source_menu_clicked(&mut self, cx: &mut Cx, id: &'static str, s: usize) {
        if id == "collect" {
            self.collect(cx);
        } else if self.count_for(cx, s) > 0 {
            let hash = cx.ann().0.hash(s).map(str::to_owned);
            let title = cx.lib().feed.sources[s].title.clone();
            set_lib_source(cx, hash.map(|h| (h, title)));
            cx.open_library("collection");
        } else {
            cx.open_library("sources");
        }
    }

    fn sel_actions(&self, out: &mut Vec<SelAction>) {
        if let Some((label, k)) = self.sel {
            out.push(SelAction { label, fill: CARD, k });
        }
    }

    fn sel_action(&mut self, cx: &mut Cx, k: u8, text: &str) {
        if k == QUOTE {
            self.quote(cx, text);
        }
    }

    fn settings(&mut self, cx: &mut Cx, ui: &mut egui::Ui, at: Slot) {
        if at != Slot::Library {
            return;
        }
        let sans = cx.fam().sans.clone();
        let n = self.col(cx).items().len();
        hairline(ui);
        if nav_row(ui, &sans, tr("Коллекция", "Collection"), &n.to_string(), n > 0, true).on_hover_text(tr("Карточки за прочитанные байты (C — собрать текущую)", "Cards for the bytes you read (C — collect the current one)")).clicked() {
            set_lib_source(cx, None);
            cx.open_library("collection");
        }
    }

    fn page_title(&self, _page: u8) -> &'static str {
        tr("Коллекция", "Collection")
    }

    fn page(&mut self, cx: &mut Cx, ui: &mut egui::Ui, _page: u8) {
        let sans = cx.fam().sans.clone();
        let bold = cx.fam().sans_bold.clone();
        let balance = cx.earn().balance();
        let filter_book = lib_source(cx);
        let mut clear_filter = false;

        // balance and sort: folded away unless «•••» in the library header is on;
        // a book filter stays visible (it can be cleared)
        let opts = crate::core_ui::settings::lib_opts(ui.ctx());
        if opts || filter_book.is_some() {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(k(6.0), k(4.0));
            if opts {
                ui.label(egui::RichText::new(trf!("Можно потратить: {}", "To spend: {}", earn::fmt_bytes(balance))).font(FontId::new(fs(13.0), sans.clone())).color(MUTE));
                ui.add_space(k(8.0));
                for &(k_id, lbl) in &[(0u8, tr("Новые", "New")), (1, tr("Редкость", "Rarity")), (2, tr("Книга", "Book"))] {
                    let active = self.sort == k_id;
                    if pill_button(ui, if active { &bold } else { &sans }, None, lbl, active, true).clicked() {
                        self.sort = k_id;
                    }
                }
            }
            if let Some((_, ref title)) = filter_book {
                ui.add_space(k(6.0));
                let short: String = title.chars().take(28).collect();
                if pill_button(ui, &bold, Some(crate::Icon::Close), &short, true, true)
                    .on_hover_text(tr("Показать карточки из всех книг", "Show the cards from all books"))
                    .clicked()
                {
                    clear_filter = true;
                }
            }
        });
        ui.add_space(k(8.0));
        }
        if clear_filter {
            set_lib_source(cx, None);
        }

        let filter_hash = if clear_filter { None } else { filter_book.as_ref().map(|(h, _)| h.as_str()) };
        let mut items: Vec<(u64, u8, String)> = self
            .col(cx)
            .items()
            .iter()
            .filter(|i| filter_hash.is_none_or(|h| i.source == h))
            .map(|i| (i.id, i.tier as u8, i.title.to_lowercase()))
            .collect();
        match self.sort {
            1 => items.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0))),
            2 => items.sort_by(|a, b| a.2.cmp(&b.2).then_with(|| b.0.cmp(&a.0))),
            _ => items.reverse(),
        }
        let ids: Vec<u64> = items.into_iter().map(|(id, _, _)| id).collect();

        if ids.is_empty() {
            let t = if filter_hash.is_some() {
                tr("Из этой книги карточек в коллекции пока нет.", "No cards from this book in the collection yet.")
            } else {
                tr("Пока пусто.", "Empty so far.")
            };
            ui.label(egui::RichText::new(t).size(fs(12.5)).color(MUTE));
        }
        let f = fonts(cx);
        let height = if phone_ui() {
            (cx.full().bottom() - ui.cursor().top() - k(16.0)).max(k(180.0)) // the rest of the screen
        } else {
            (ui.available_height() - 12.0).max(240.0)
        };
        let mut open = None;
        egui::ScrollArea::vertical().id_salt("collection-grid").max_height(height).auto_shrink([false, false]).show(ui, |ui| {
            let w = ui.available_width();
            let gap = k(12.0);
            let cols = if phone_ui() {
                if w > k(480.0) { 3 } else { 2 }
            } else {
                ((w + gap) / 168.0).floor().clamp(2.0, 6.0) as usize
            };
            let tw = ((w - gap * (cols - 1) as f32) / cols as f32).max(100.0);
            let ts = vec2(tw, tw * cardart::H / cardart::W);
            for row in ids.chunks(cols) {
                let (r, _) = ui.allocate_exact_size(vec2(w, ts.y), Sense::hover());
                for (i, id) in row.iter().enumerate() {
                    let cr = Rect::from_min_size(r.min + vec2(i as f32 * (tw + gap), 0.0), ts);
                    if !ui.is_rect_visible(cr) {
                        continue;
                    }
                    if let (Some(item), Some(con)) = (self.col.as_ref().and_then(|c| c.get(*id)).cloned(), self.constel(*id)) {
                        cardart::draw(ui.painter(), cr, &item, con, None, Vec2::ZERO, &f);
                    }
                    if ui.interact(cr, Id::unique(("collection-item", *id)), Sense::click()).on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        open = Some(*id);
                    }
                }
                ui.add_space(gap);
            }
        });
        if open.is_some() {
            self.open = open;
            self.tilt = Vec2::ZERO;
        }
        self.view(cx);
        self.upgrade_ui(cx);
        self.return_ui(cx);
    }
}
