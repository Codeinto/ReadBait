//! The feed: the sequence of cards, moving between them, drawing a card.
#![allow(unused_imports)]
use crate::*;
use super::*;

pub(crate) const SEED: u32 = 20261119;

pub(crate) const FS: f32 = 23.0; // body font size
pub(crate) const COL_W: f32 = 37.0 * FS; // text column width
pub(crate) const EDGE: f32 = 130.0; // edge arrows show when the cursor is this close
/// taps and holds this close to the text's side edges belong to the edge arrows (none on the phone)
pub(crate) const EDGE_ZONE: f32 = if cfg!(target_os = "android") { 0.0 } else { EDGE * 0.7 };
pub(crate) const SHOW_HOOK: bool = false; // bold "main thought" line above each card's text
pub(crate) const WHEEL_STEP: f32 = 70.0; // wheel distance past the end of a card that switches it
/// «Чистый экран»: the share of the free height above a short card (0.5 = centred).
pub(crate) const CLEAN_ABOVE: f32 = 0.42;
pub(crate) const HOLD: f64 = 0.7; // long press on the text (the phone: on empty space): the modules' (buying the card)
pub(crate) const SELECT_HOLD: f64 = 0.45; // the phone: long press on a word that selects it

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Dir {
    Down,
    Up,
    Cont,
    Back,
}

impl Dir {
    /// (start offset of the new text, end offset of the old text)
    pub(crate) fn offsets(self) -> (Vec2, Vec2) {
        match self {
            Dir::Down => (vec2(0.0, 32.0), vec2(0.0, -18.0)),
            Dir::Up => (vec2(0.0, -32.0), vec2(0.0, 18.0)),
            Dir::Cont => (vec2(44.0, 0.0), vec2(-24.0, 0.0)),
            Dir::Back => (vec2(-44.0, 0.0), vec2(24.0, 0.0)),
        }
    }

    /// The pager: which way the old text leaves (the new one comes from the other side).
    pub(crate) fn axis(self) -> Vec2 {
        match self {
            Dir::Down => vec2(0.0, -1.0),
            Dir::Up => vec2(0.0, 1.0),
            Dir::Cont => vec2(-1.0, 0.0),
            Dir::Back => vec2(1.0, 0.0),
        }
    }
}

/// The phone changes cards like a pager (Android's ViewPager, iOS paging, Reels):
/// the old and the new text move together as one strip, both fully opaque, and the
/// motion goes on at the speed the finger let go with, then decelerates. The
/// desktop keeps the short fade + slide.
pub(crate) const PAGER: bool = cfg!(target_os = "android");
pub(crate) const PAGE_GAP: f32 = 32.0; // between the two texts of the strip

/// How far one card is from the next in the strip, along `axis`.
pub(crate) fn page_len(mid: Rect, axis: Vec2) -> f32 {
    if axis.x != 0.0 { mid.width() + PAGE_GAP } else { mid.height() + PAGE_GAP }
}

/// Ease-out cubic: starts at 3 × the average speed, so a duration of
/// 3 × distance / release speed carries the finger's speed on without a jolt.
pub(crate) fn ease_out(k: f32) -> f32 {
    1.0 - (1.0 - k).powi(3)
}

/// Ease-in-out cubic, for a card change that starts at rest (a tap on the progress bar).
pub(crate) fn ease_in_out(k: f32) -> f32 {
    if k < 0.5 { 4.0 * k * k * k } else { 1.0 - (-2.0 * k + 2.0).powi(3) / 2.0 }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Via {
    Feed,
    Chain,
}

#[derive(Clone, Copy)]
pub(crate) struct Anim {
    pub(crate) t0: f64,
    pub(crate) dir: Dir,
    pub(crate) from: Vec2, // where the old text was when it left (a swipe drags it with the finger)
    pub(crate) old: Option<(usize, usize, f32)>, // seq position, card, scroll offset
    pub(crate) vel: Vec2,  // the pager: the text's speed when the finger let go (points / s)
    pub(crate) dur: f32,   // the pager: worked out on the first frame (needs the page size); 0 until then
}

/// A press on the card text that may become a long press (gesture.rs `hold`).
pub(crate) struct Press {
    pub(crate) t0: f64,
    pub(crate) at: Pos2,
    pub(crate) ix: usize,
    pub(crate) undo: bool, // the right button
    /// the phone: the word under the finger (a long press there selects it, on empty
    /// space it goes to the modules); `None` until the next frame's drawing answers
    pub(crate) word: Option<Option<md::Sel>>,
    pub(crate) taken: Option<(usize, &'static str)>, // the module and action that took it (`Trigger::HoldStart`): the ring shows
}


/// The phone is quicker: the card already followed the finger.
pub(crate) const T_OUT: f32 = if cfg!(target_os = "android") { 0.10 } else { 0.15 };
pub(crate) const T_DELAY: f32 = if cfg!(target_os = "android") { 0.0 } else { 0.05 };
pub(crate) const T_IN: f32 = if cfg!(target_os = "android") { 0.16 } else { 0.36 };

/// The main feed while a second one (a tab) is open.
pub(crate) struct Tab {
    pub(crate) order: Vec<usize>,
    pub(crate) ptr: usize,
    pub(crate) seq: Vec<(usize, Via)>,
    pub(crate) cur: usize,
    pub(crate) used: Vec<bool>,
    /// goes through `order` once, in order (TabSpec::once)
    pub(crate) once: bool,
    /// the phone: space above the text (TabSpec::inset)
    pub(crate) inset: f32,
    /// ⚙'s filter row while it is open (TabSpec::note)
    pub(crate) note: Option<&'static str>,
    /// the module that opened it
    pub(crate) owner: Option<usize>,
}

impl App {
    /// A second feed over the main one (see [`TabSpec`]); every card of it shows,
    /// also ones seen before. `act`: the reading log's word for leaving the card;
    /// `owner`: the module that opened it.
    pub(crate) fn open_tab(&mut self, ctx: &egui::Context, spec: TabSpec, act: &str, owner: Option<usize>) {
        let TabSpec { order, start, once, inset, note } = spec;
        if order.is_empty() {
            return;
        }
        if self.tab.is_some() {
            self.close_tab(ctx);
        }
        self.finalize(act);
        let start = start.min(order.len() - 1);
        let seq: Vec<(usize, Via)> = order[..=start].iter().map(|&ix| (ix, Via::Feed)).collect();
        let n = self.lib.feed.cards.len();
        self.tab = Some(Tab {
            order: std::mem::replace(&mut self.order, order),
            ptr: std::mem::replace(&mut self.ptr, start + 1),
            seq: std::mem::replace(&mut self.seq, seq),
            cur: std::mem::replace(&mut self.cur, start),
            used: std::mem::replace(&mut self.used, vec![false; n]),
            once,
            inset,
            note,
            owner,
        });
        self.anim = None;
        self.settings = false;
        self.shown(ctx);
        self.events.push(Queued::Event(Event::Tab));
    }

    /// Back to the main feed, where it was (also before a new filter or a re-cut).
    pub(crate) fn close_tab(&mut self, ctx: &egui::Context) {
        let Some(st) = self.tab.take() else { return };
        self.finalize("feed");
        let seen_here = std::mem::replace(&mut self.used, st.used);
        for (u, s) in self.used.iter_mut().zip(seen_here) {
            *u |= s;
        }
        (self.order, self.ptr, self.seq, self.cur) = (st.order, st.ptr, st.seq, st.cur);
        self.anim = None;
        if !self.seq.is_empty() {
            self.shown(ctx);
        }
        self.toast(ctx, tr("Лента", "Feed").into());
    }


    // ------------------------------------------------------------ feed

    /// Appends the next card of the order that has not been shown yet.
    pub(crate) fn feed_next(&mut self) -> bool {
        // a tab that goes through its order once: strictly in order, no looping
        if self.tab.as_ref().is_some_and(|t| t.once) {
            let Some(&ix) = self.order.get(self.ptr) else {
                return false;
            };
            self.ptr += 1;
            self.seq.push((ix, Via::Feed));
            return true;
        }
        // the feed is endless: past the end of the order it starts over, everything counts as unread again
        for lap in 0..2 {
            while let Some(&ix) = self.order.get(self.ptr) {
                self.ptr += 1;
                // in order: the mod picks the source, the source goes on from where the
                // reader is in it (a jump ahead or back moves that place)
                let ix = if self.in_order() { self.next_in_source(ix) } else { Some(ix) };
                if let Some(ix) = ix
                    && !self.used[ix]
                {
                    self.seq.push((ix, Via::Feed));
                    return true;
                }
            }
            if lap == 0 && !self.order.is_empty() {
                self.ptr = 0;
                self.used.iter_mut().for_each(|u| *u = false);
                let line = serde_json::json!({ "t": now_iso(), "act": "loop", "order": self.sel.map(|i| self.mods[i].id.as_str()) });
                if let Some(f) = &mut self.log {
                    let _ = writeln!(f, "{line}");
                }
            }
        }
        false
    }

    pub(crate) fn in_order(&self) -> bool {
        self.sel.is_some_and(|i| self.mods[i].id == "sequential")
    }

    /// The in-order card of the source of `ix`: the one after the reader's place in
    /// that source (the place itself if it was not read yet); `ix` when there is no place.
    pub(crate) fn next_in_source(&self, ix: usize) -> Option<usize> {
        let s = self.lib.feed.cards[ix].s;
        let Some(off) = self.ann.place_of(s) else { return Some(ix) };
        let at = self.card_near(s, off)?;
        if !self.used[at] {
            return Some(at);
        }
        let mut k = at;
        while let Some(n) = self.view.step(&self.lib, k, true) {
            if !self.used[n] {
                return Some(n);
            }
            k = n;
        }
        None // this source is read to its end
    }

    pub(crate) fn set_order(&mut self, ctx: &egui::Context, k: usize) {
        let Some(order) = self.mods[k].order.clone() else { return };
        self.sel = Some(k);
        self.order = order;
        self.ptr = 0;
        self.seq.truncate(self.cur + 1); // the current card stays; shown cards are skipped
        self.save_settings();
        self.toast(ctx, trf!("Порядок: {}", "Order: {}", self.mods[k].label()));
    }

    /// New filter: mods re-run on the cards it lets through; like a new order,
    /// the current card stays and shown cards are skipped.
    pub(crate) fn set_filter(&mut self, ctx: &egui::Context, f: filter::Filter) {
        self.close_tab(ctx);
        let sel_id = self.sel.map(|i| self.mods[i].id.clone());
        self.filter = f;
        crash::phase("filter: reload mods");
        self.view = self.filter.view(&self.lib);
        self.mods = self.view.load_mods(&self.base.join("mods/order"), &self.lib, SEED);
        self.sel = sel_id
            .and_then(|id| self.mods.iter().position(|m| m.id == id && m.order.is_some()))
            .or_else(|| self.mods.iter().position(|m| m.order.is_some()));
        self.order = self.sel.and_then(|i| self.mods[i].order.clone()).unwrap_or_default();
        self.ptr = 0;
        self.seq.truncate(self.cur + 1);
        self.save_settings();
        let hidden = self.lib.feed.cards.len() - self.view.shown();
        self.toast(ctx, trf!("Фильтр: в ленте {} карточек, скрыто {hidden}", "Filter: {} cards in the feed, {hidden} hidden", self.view.shown()));
    }

    pub(crate) fn save_settings(&self) {
        let order = self.sel.map(|i| self.mods[i].id.as_str());
        let mut v = serde_json::json!({ "order": order, "size": self.size_ui, "filter": self.filter.to_json(), "haptics": haptics::enabled(), "zen": self.chrome.on, "lang": crate::i18n::code() });
        for m in &self.modules {
            if let Some(mv) = m.save() {
                v[m.id()] = mv;
            }
        }
        if !self.bind_over.is_null() {
            v["bindings"] = self.bind_over.clone();
        }
        let _ = fs::write(self.data_dir.join("settings.json"), v.to_string());
    }



    /// Per card: is its text all inside what was seen before?
    pub(crate) fn seen_cards(&self) -> Vec<bool> {
        let f = &self.lib.feed;
        let ranges: Vec<Vec<(usize, usize)>> = (0..f.sources.len()).map(|s| self.ann.seen(s)).collect();
        f.cards.iter().map(|c| ranges[c.s].iter().any(|&(a, b)| a <= c.start && c.end <= b)).collect()
    }

    /// The visible card of source `s` that holds offset `off` (or the nearest one).
    pub(crate) fn card_near(&self, s: usize, off: usize) -> Option<usize> {
        let f = &self.lib.feed;
        let i = f.cards.iter().enumerate().filter(|(_, c)| c.s == s && c.start <= off).max_by_key(|(_, c)| c.start).map(|(i, _)| i)
            .or_else(|| f.cards.iter().position(|c| c.s == s))?;
        if !self.view.hidden[i] {
            return Some(i);
        }
        self.view.step(&self.lib, i, true).or_else(|| self.view.step(&self.lib, i, false))
    }

    /// A card on screen for 2 s (or scrolled to its end) counts as seen.
    pub(crate) fn count_seen(&mut self, ctx: &egui::Context) {
        if self.seen_done || self.settings || !self.focused {
            return;
        }
        let Some(&(ix, _)) = self.seq.get(self.cur) else { return };
        let (off, max, _) = self.scroll;
        if !seen_due(self.t_start.elapsed().as_secs_f32(), off, max) {
            ctx.request_repaint_after(std::time::Duration::from_millis(300));
            return;
        }
        self.seen_done = true;
        self.used[ix] = true;
        let c = &self.lib.feed.cards[ix];
        let (s, a, b) = (c.s, c.start, c.end);
        self.ann.add_seen(&self.lib, s, a, b);
        // the bar was drawn before this in the frame: draw again, or it shows the mark
        // only at the next touch (the app sleeps between events)
        ctx.request_repaint();
    }

    /// Reading points for the open card (earn.rs): clean readable characters of its
    /// original range (images and markdown links/tags count as 0; a card a module shows
    /// another text for counts as it was).
    pub(crate) fn count_earned(&mut self, ctx: &egui::Context) {
        let ix = self.seq.get(self.cur).map(|&(ix, _)| ix);
        let card = ix.and_then(|ix| {
            let c = &self.lib.feed.cards[ix];
            let hash = self.ann.hash(c.s)?;
            let raw = store::text(&self.lib.feed.sources[c.s].text_file);
            let chars = raw.get(c.start..c.end).map_or(0, earn::plain_len);
            Some(earn::Card { hash, start: c.start, end: c.end, chars })
        });
        let (off, max, _) = self.scroll;
        let active = self.focused && !self.settings && self.anim.is_none();
        self.earn.frame(ctx, card, active, off, max);
    }

    /// The progress bar's seen cards of source `s`, by position (cached per marks version).
    pub(crate) fn seen_positions(&mut self, s: usize) -> &[bool] {
        if self.seen_bar.0 != s || self.seen_bar.1 != self.ann.version {
            let ranges = self.ann.seen(s);
            let f = &self.lib.feed;
            let n = f.cards.iter().filter(|c| c.s == s).map(|c| c.pos + 1).max().unwrap_or(0);
            let mut v = vec![false; n];
            for c in f.cards.iter().filter(|c| c.s == s) {
                v[c.pos] = ranges.iter().any(|&(a, b)| a <= c.start && c.end <= b);
            }
            self.seen_bar = (s, self.ann.version, v);
        }
        &self.seen_bar.2
    }


    /// Starts what waits for the one re-cut slot: a size change first, then library
    /// changes in the order they were asked for.
    fn start_queued(&mut self) {
        if self.recut.is_some() {
            return;
        }
        if let Some(sz) = self.pending_size.take() {
            self.recut = Some(size::start(&self.base, sz));
        } else if let Some(op) = self.lib_queue.pop_front() {
            self.recut = Some(crate::library::start(&self.base, self.size, op));
        }
    }

    /// What the reader is waiting for, if anything: a re-cut or library change they asked
    /// for, running or in line. `Some(None)`: a size re-cut, running or waiting (no progress line).
    /// A quiet re-cut (`Cx::library_refresh`) alone is not shown.
    pub(crate) fn library_busy(&self) -> Option<Option<String>> {
        if let Some(j) = self.recut.as_ref().filter(|j| !j.quiet) {
            return Some(j.lib.as_ref().map(|n| n.lock().unwrap().clone()));
        }
        if self.pending_size.is_some() {
            return Some(None); // shown as a size re-cut, the same as when it runs
        }
        if self.lib_queue.iter().any(|o| !matches!(o, crate::library::Op::Refresh(_))) {
            return Some(Some(tr("в очереди: жду конца нарезки…", "queued: waiting for the cutting to end…").into()));
        }
        None
    }

    /// A re-cut, or else the next one in line (see `start_queued`).
    pub(crate) fn resize_to(&mut self, sz: u32) {
        if self.recut.is_none() {
            self.recut = Some(size::start(&self.base, sz));
        } else {
            self.pending_size = Some(sz);
        }
    }

    /// Takes a finished re-cut: new cards, same place in the text.
    pub(crate) fn poll_recut(&mut self, ctx: &egui::Context) {
        // the cards of a quiet re-cut come in only while the reader is not touching the feed
        if self.lib_ready.is_some() && !self.is_interacting() {
            let (lib, feed_path, note) = self.lib_ready.take().unwrap();
            self.merge_library_seamless(ctx, lib, feed_path, note);
        } else if self.lib_ready.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        }
        self.start_queued();
        let Some(job) = &self.recut else { return };
        let res = match job.rx.try_recv() {
            Ok(r) => r,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(100));
                return;
            }
            Err(_) => Err(tr("нарезка прервалась", "cutting was interrupted").into()),
        };
        let size = job.size;
        let quiet = job.quiet;
        let lib_note = job.lib.as_ref().map(|n| n.lock().unwrap().clone());
        // the slot is free at once: what waits starts next frame
        self.recut = None;
        ctx.request_repaint();
        if quiet {
            match res {
                // kept until the reader lets go (above); a newer library replaces it
                Ok(Some((lib, feed_path))) => self.lib_ready = Some((lib, feed_path, lib_note.filter(|n| !n.is_empty()))),
                Ok(None) => {}
                Err(e) => self.toast(ctx, trf!("Библиотека: {e}", "Library: {e}")),
            }
            return;
        }
        let (lib, feed_path) = match res {
            Ok(Some(x)) => x,
            Ok(None) => {
                if let Some(note) = lib_note
                    && !note.is_empty()
                {
                    self.toast(ctx, note);
                }
                return;
            }
            Err(e) if lib_note.is_some() => return self.toast(ctx, trf!("Библиотека: {e}", "Library: {e}")),
            Err(e) => {
                self.size_ui = self.size;
                return self.toast(ctx, trf!("Размер не изменён: {e}", "Size not changed: {e}"));
            }
        };
        // a newer library than one still waiting to come in
        self.lib_ready = None;
        self.close_tab(ctx);
        self.finalize("resize");
        // where we are: source and byte offset of the current card
        let here = self.seq.get(self.cur).map(|&(ix, _)| {
            let c = &self.lib.feed.cards[ix];
            (self.lib.feed.sources[c.s].name.clone(), c.start)
        });
        crash::phase("recut: chapters, mods");
        self.order = self.reload_mods(&lib, &feed_path);
        self.lib = lib;
        self.size = size;
        self.bodies.clear();
        self.heights.clear();
        self.anim = None;
        self.press = None;
        self.ptr = 0;
        self.seq.clear();
        self.cur = 0;
        self.ann.rebind(&self.data_dir, &self.lib);
        // cards whose text was already shown count as shown
        let seen = self.seen_cards();
        self.used = self.build_used(&seen, None);
        let feed = &self.lib.feed;
        let start = here.and_then(|(name, off)| {
            let si = feed.sources.iter().position(|s| s.name == name)?;
            feed.cards
                .iter()
                .enumerate()
                .filter(|&(i, c)| c.s == si && c.start <= off && !self.view.hidden[i])
                .max_by_key(|(_, c)| c.start)
                .map(|(i, _)| i)
        });
        match start {
            Some(i) => self.seq.push((i, Via::Feed)),
            None => {
                self.feed_next();
            }
        }
        if !self.seq.is_empty() {
            self.shown(ctx);
        }
        if let Some(note) = lib_note {
            return self.toast(ctx, trf!("{note}. В ленте {} карточек", "{note}. {} cards in the feed", self.lib.feed.cards.len()));
        }
        let (lo, hi) = size::bounds(size);
        self.toast(ctx, trf!("Размер карточек: ~{size} знаков ({lo}–{hi}), {} карточек", "Card size: ~{size} chars ({lo}–{hi}), {} cards", self.lib.feed.cards.len()));
    }

    /// Re-initializes chapters, filter view, order mods, and active selection for `lib`.
    /// Returns the main feed order for the selected mod.
    fn reload_mods(&mut self, lib: &data::Library, feed_path: &Path) -> Vec<usize> {
        progress::init(lib, feed_path);
        self.store.retain(|(s, _), _| !matches!(s, module::ScopeKey::Card(_))); // card indexes changed
        self.events.push(Queued::Event(Event::Library { feed: feed_path.to_path_buf() }));
        let sel_id = self.sel.map(|i| self.mods[i].id.clone());
        self.view = self.filter.view(lib);
        self.mods = self.view.load_mods(&self.base.join("mods/order"), lib, SEED);
        self.sel = sel_id
            .and_then(|id| self.mods.iter().position(|m| m.id == id && m.order.is_some()))
            .or_else(|| self.mods.iter().position(|m| m.order.is_some()));
        self.sel.and_then(|i| self.mods[i].order.clone()).unwrap_or_default()
    }

    /// Marks cards already seen (persisted marks, session `seen`, and optional `extra` keys).
    fn build_used(&self, seen: &[bool], extra: Option<&std::collections::HashSet<(String, usize)>>) -> Vec<bool> {
        let feed = &self.lib.feed;
        feed.cards
            .iter()
            .zip(seen.iter().copied())
            .map(|(c, was)| {
                let name = &feed.sources[c.s].name;
                was || extra.is_some_and(|e| e.contains(&(name.clone(), c.start)))
                    || self.seen.iter().any(|(n, s, e)| n == name && *s <= c.start && c.start < *e)
            })
            .collect()
    }

    /// True while a gesture, card transition, or drag is in progress (defer seamless library swaps until idle).
    pub(crate) fn is_interacting(&self) -> bool {
        self.anim.is_some()
            || self.drag != Vec2::ZERO
            || self.snap.is_some()
            || self.press.is_some()
            || self.swipe.is_some()
            || self.seeking
            || self.sel_drag.is_some()
    }

    /// Seamlessly swaps in an updated library (after a quiet re-cut, `Cx::library_refresh`)
    /// without moving the reader: keeps the exact current card, vertical scroll,
    /// reading history (`seq`), seen flags, open tab, and settings state.
    pub(crate) fn merge_library_seamless(
        &mut self,
        ctx: &egui::Context,
        lib: data::Library,
        feed_path: PathBuf,
        toast: Option<String>,
    ) {
        use std::collections::HashSet;

        let cur_scroll = self.scroll.0;
        let was_seen_done = self.seen_done;
        let old_cur = self.cur;
        let old_cur_ix = self.seq.get(old_cur).map(|&(ix, _)| ix);
        let old_cur_h = old_cur_ix.and_then(|ix| self.heights.get(&(old_cur, ix)).copied());

        let key_of = |old: &data::Library, ix: usize| -> Option<(String, usize)> {
            let c = old.feed.cards.get(ix)?;
            Some((old.feed.sources.get(c.s)?.name.clone(), c.start))
        };

        let old_seq_keys: Vec<(Option<(String, usize)>, Via)> =
            self.seq.iter().map(|&(ix, via)| (key_of(&self.lib, ix), via)).collect();
        let old_used_keys: HashSet<(String, usize)> = self
            .used
            .iter()
            .enumerate()
            .filter_map(|(ix, &u)| if u { key_of(&self.lib, ix) } else { None })
            .collect();

        // If a secondary tab is open, preserve both the active tab and the parked main feed.
        let active_tab_order_keys: Option<Vec<(String, usize)>> = self.tab.as_ref().map(|_| {
            self.order.iter().filter_map(|&ix| key_of(&self.lib, ix)).collect()
        });
        let parked_tab_keys = self.tab.as_ref().map(|t| {
            let seq: Vec<(Option<(String, usize)>, Via)> =
                t.seq.iter().map(|&(ix, via)| (key_of(&self.lib, ix), via)).collect();
            let used: HashSet<(String, usize)> = t
                .used
                .iter()
                .enumerate()
                .filter_map(|(ix, &u)| if u { key_of(&self.lib, ix) } else { None })
                .collect();
            (seq, t.cur, used)
        });

        crash::phase("quiet merge: chapters, mods");
        let main_order = self.reload_mods(&lib, &feed_path);

        // Build fast lookup from (source_name, start) -> new card index.
        let src_map: HashMap<&str, usize> = lib
            .feed
            .sources
            .iter()
            .enumerate()
            .map(|(i, s)| (s.name.as_str(), i))
            .collect();
        let exact_map: HashMap<(usize, usize), usize> = lib
            .feed
            .cards
            .iter()
            .enumerate()
            .map(|(i, c)| ((c.s, c.start), i))
            .collect();
        let find_card = |name: &str, off: usize| -> Option<usize> {
            let &si = src_map.get(name)?;
            if let Some(&ix) = exact_map.get(&(si, off)) {
                return Some(ix);
            }
            lib.feed
                .cards
                .iter()
                .enumerate()
                .filter(|&(i, c)| c.s == si && c.start <= off && !self.view.hidden[i])
                .max_by_key(|(_, c)| c.start)
                .map(|(i, _)| i)
        };

        let remap_seq = |keys: &[(Option<(String, usize)>, Via)], cur_pos: usize| -> (Vec<(usize, Via)>, usize) {
            let mut out = Vec::with_capacity(keys.len());
            let mut new_cur = 0usize;
            for (k, (key, via)) in keys.iter().enumerate() {
                if let Some((name, off)) = key
                    && let Some(nix) = find_card(name, *off)
                {
                    if k == cur_pos {
                        new_cur = out.len();
                    }
                    out.push((nix, *via));
                }
            }
            if !out.is_empty() {
                new_cur = new_cur.min(out.len() - 1);
            }
            (out, new_cur)
        };

        let (new_seq, new_cur) = remap_seq(&old_seq_keys, old_cur);
        let new_tab_order = active_tab_order_keys.map(|ks| {
            ks.iter().filter_map(|(n, o)| find_card(n, *o)).collect::<Vec<usize>>()
        });
        let new_parked = parked_tab_keys.map(|(seq_ks, tcur, used_ks)| {
            let (tseq, tnew_cur) = remap_seq(&seq_ks, tcur);
            (tseq, tnew_cur, used_ks)
        });

        self.lib = lib;
        self.bodies.clear();
        self.heights.clear();
        self.art.clear();
        self.seen_bar = (usize::MAX, 0, Vec::new());
        self.ann.rebind(&self.data_dir, &self.lib);

        let seen = self.seen_cards();
        let used = self.build_used(&seen, Some(&old_used_keys));
        let tab_used = new_parked.as_ref().map(|(_, _, ks)| self.build_used(&seen, Some(ks)));
        if let (Some(tab), Some((tseq, tcur, _)), Some(active_order), Some(tused)) =
            (&mut self.tab, new_parked, new_tab_order, tab_used)
        {
            self.order = active_order;
            self.ptr = self.ptr.min(self.order.len());
            self.used = used;
            tab.order = main_order;
            tab.ptr = 0;
            tab.seq = tseq;
            tab.cur = tcur;
            tab.used = tused;
        } else {
            self.order = main_order;
            self.ptr = 0;
            self.used = used;
        }

        if !new_seq.is_empty() {
            self.seq = new_seq;
            self.cur = new_cur;
            if let (Some(h), Some(&(nix, _))) = (old_cur_h, self.seq.get(self.cur)) {
                self.heights.insert((self.cur, nix), h);
            }
            self.scroll_to = Some(cur_scroll);
            self.seen_done = was_seen_done;
        } else {
            self.seq.clear();
            self.cur = 0;
            self.feed_next();
            if !self.seq.is_empty() {
                self.shown(ctx);
            }
        }

        if let Some(msg) = toast {
            self.toast(ctx, msg);
        }
        ctx.request_repaint();
    }

    pub(crate) fn body(&mut self, ix: usize) -> &(String, usize) {
        if !self.bodies.contains_key(&ix) {
            if self.bodies.len() > 64 {
                self.bodies.clear();
            }
            let b = self.lib.body(ix);
            self.bodies.insert(ix, b);
        }
        &self.bodies[&ix]
    }

    /// The text a card shows: a module's or its own.
    pub(crate) fn shown_body(&mut self, ix: usize) -> String {
        match self.modules.iter().find_map(|m| m.card_text(ix)) {
            Some(t) => t.to_owned(),
            None => self.body(ix).0.clone(),
        }
    }


    // ------------------------------------------------------------ reading log

    /// A one-off action in the reading log (e.g. a word looked up).
    pub(crate) fn log_act(&mut self, act: &str, word: &str) {
        let Some(&(ix, _)) = self.seq.get(self.cur) else { return };
        let c = &self.lib.feed.cards[ix];
        let line = serde_json::json!({ "t": now_iso(), "act": act, "word": word, "card": c.id, "src": self.lib.feed.sources[c.s].name });
        if let Some(f) = &mut self.log {
            let _ = writeln!(f, "{line}");
        }
    }

    /// Writes one log line for the card being left.
    pub(crate) fn finalize(&mut self, act: &str) {
        let Some(&(ix, via)) = self.seq.get(self.cur) else { return };
        let dwell = self.t_start.elapsed().as_secs_f32();
        self.t_start = Instant::now();
        if dwell < 0.15 || !self.focused {
            return;
        }
        let chars = self.body(ix).1;
        let c = &self.lib.feed.cards[ix];
        let exp = (chars as f32 / 20.0).max(3.0); // ~1200 chars/min
        let line = serde_json::json!({
            "t": now_iso(),
            "card": c.id,
            "src": self.lib.feed.sources[c.s].name,
            "via": if via == Via::Chain { "chain" } else { "feed" },
            "order": self.sel.map(|i| self.mods[i].id.as_str()),
            "pos": self.cur + 1,
            "dwell": (dwell as f64 * 100.0).round() / 100.0,
            "chars": chars,
            "skip": dwell < 2.0,
            "read": dwell >= 2.0 && dwell >= 0.6 * exp && dwell <= 6.0 * exp,
            "act": act,
            "start": c.start,
            "end": c.end,
            "size": self.size,
        });
        if let Some(f) = &mut self.log {
            let _ = writeln!(f, "{line}");
        }
    }

    // ------------------------------------------------------------ navigation

    pub(crate) fn busy(&self, now: f64) -> bool {
        // the phone takes the next swipe at once
        !cfg!(target_os = "android") && self.anim.as_ref().is_some_and(|a| now - a.t0 < 0.2)
    }

    pub(crate) fn go(&mut self, ctx: &egui::Context, dir: Dir, now: f64) {
        if self.busy(now) || self.seq.is_empty() {
            return;
        }
        let (ix, _) = self.seq[self.cur];
        let (nx, pv) = (self.view.step(&self.lib, ix, true), self.view.step(&self.lib, ix, false));
        let old = (self.cur, ix, self.scroll.0);
        match dir {
            Dir::Down => {
                if self.cur + 1 == self.seq.len() && !self.feed_next() {
                    return self.toast(ctx, tr("Лента закончилась", "The feed is over").into());
                }
                self.finalize("down");
                self.cur += 1;
            }
            Dir::Up => {
                if self.cur == 0 {
                    return;
                }
                self.finalize("up");
                self.cur -= 1;
            }
            Dir::Cont | Dir::Back => {
                let target = if dir == Dir::Cont { nx } else { pv };
                let Some(t) = target else {
                    let msg = if dir == Dir::Cont { tr("Это конец текста", "This is the end of the text") } else { tr("Это начало текста", "This is the start of the text") };
                    return self.toast(ctx, msg.into());
                };
                self.finalize(if dir == Dir::Cont { "cont" } else { "back" });
                self.seq.insert(self.cur + 1, (t, Via::Chain));
                self.cur += 1;
            }
        }
        self.anim = Some(Anim { t0: now, dir, from: Vec2::ZERO, old: Some(old), vel: Vec2::ZERO, dur: 0.0 });
        self.shown(ctx);
    }

    /// Jump to card `t` of the current source (progress bar seek). Goes into the
    /// back history like a continuation, so ↑ returns to where the reader was.
    /// `live`: the bar is still being dragged; the page follows at once, and the
    /// whole drag is one step in the history.
    pub(crate) fn seek(&mut self, ctx: &egui::Context, t: usize, now: f64, live: bool) {
        if self.seq.is_empty() || (!self.seeking && self.busy(now)) {
            return;
        }
        let (ix, _) = self.seq[self.cur];
        // a card hidden by the filter: the nearest visible one after it, else before it
        let t = if self.view.hidden[t] { self.view.step(&self.lib, t, true).or_else(|| self.view.step(&self.lib, t, false)) } else { Some(t) };
        if self.seeking {
            if let Some(t) = t.filter(|&t| t != ix) {
                self.seq[self.cur].0 = t;
                self.scroll = (0.0, 0.0, 0.0);
                self.scroll_to = None;
            }
            if !live {
                self.seeking = false;
                self.shown(ctx);
            }
            return;
        }
        let Some(t) = t.filter(|&t| t != ix) else { return };
        let dir = if self.lib.feed.cards[t].pos > self.lib.feed.cards[ix].pos { Dir::Cont } else { Dir::Back };
        let old = (self.cur, ix, self.scroll.0);
        self.finalize("seek");
        self.seq.insert(self.cur + 1, (t, Via::Chain));
        self.cur += 1;
        if live {
            self.seeking = true; // no slide while scrubbing
        } else {
            self.anim = Some(Anim { t0: now, dir, from: Vec2::ZERO, old: Some(old), vel: Vec2::ZERO, dur: 0.0 });
        }
        self.shown(ctx);
    }

    pub(crate) fn shown(&mut self, ctx: &egui::Context) {
        self.seen_done = false;
        if let Some(&(ix, _)) = self.seq.get(self.cur) {
            let c = &self.lib.feed.cards[ix];
            let (s, a, b) = (c.s, c.start, c.end);
            self.ann.set_place(&self.lib, s, a, b);
        }
        self.clear_sel(ctx);
        let ix = self.seq[self.cur].0;
        self.used[ix] = true;
        let c = &self.lib.feed.cards[ix];
        self.seen.push((self.lib.feed.sources[c.s].name.clone(), c.start, c.end));
        crash::card(format!("{}:{} (card {ix})", self.lib.feed.sources[c.s].name, c.start));
        self.t_start = Instant::now();
        self.scroll = (0.0, 0.0, 0.0);
        self.scroll_to = None;
        ctx.request_repaint();
    }

    pub(crate) fn toast(&mut self, ctx: &egui::Context, msg: String) {
        self.toast = Some((msg, ctx.input(|i| i.time)));
    }


    // ------------------------------------------------------------ drawing

    pub(crate) fn md_style(&self) -> md::Style {
        md::Style {
            fs: FS,
            fg: FG,
            mute: MUTE,
            acc: ACC,
            head: HOOK,
            code_bg: CODE,
            line: LINE,
            serif: self.fam.serif.clone(),
            bold: self.fam.serif_bold.clone(),
            mono: self.fam.mono.clone(),
            sans: self.fam.sans_bold.clone(),
        }
    }

    /// One card's text (hook + body) in its own scroll area.
    pub(crate) fn draw_text(&mut self, ui: &mut egui::Ui, mid: Rect, shift: Vec2, alpha: f32, key: (usize, usize), scroll: Option<f32>) -> egui::scroll_area::ScrollAreaOutput<()> {
        let ix = key.1;
        // the hook ("main thought" in bold above the text) is off by default; SHOW_HOOK brings it back
        let hook = self.lib.feed.cards[ix].h.clone().filter(|_| SHOW_HOOK);
        let body = self.shown_body(ix);
        let now = ui.ctx().input(|i| i.time);
        // a module animates the current card
        let sq = if key.0 == self.cur { self.modules.iter().find_map(|m| m.card_anim(ix, now)) } else { None }.map(|a| (a.old, a.drops, a.t));
        let st = self.md_style();
        // its highlights, for md.rs to paint under the text
        let hl: Vec<(u64, String)> = {
            let c = &self.lib.feed.cards[ix];
            let mut d = Deco::default();
            for m in &self.modules {
                m.decorate(&self.ann, c, &mut d);
            }
            d.hl
        };
        ui.ctx().data_mut(|d| d.insert_temp(Id::unique(md::HL), std::sync::Arc::new(hl)));
        let col = COL_W.min(mid.width() - 36.0).max(200.0);
        let known_h = self.heights.get(&key).copied();
        // where the free space goes: half above (normal); «Чистый экран»: a bit less above,
        // the text sits slightly over the middle (centred exactly it looked low on the phone)
        let above = if self.chrome.on { CLEAN_ABOVE } else { 0.5 };
        let fam_bold = self.fam.serif_bold.clone();
        let out = ui
            .scope_builder(UiBuilder::new().max_rect(mid.translate(shift)).id_salt(("card", key)), |ui| {
                ui.shrink_clip_rect(mid);
                ui.multiply_opacity(alpha);
                let mut sa = egui::ScrollArea::vertical().id_salt(("scroll", key)).auto_shrink([false, false]);
                // a sideways swipe moves the card strictly sideways: the text under the
                // finger must not scroll up / down with it (that made the card go diagonally)
                let sideways = self.swipe.is_some_and(|s| s.axis == Some(true));
                if self.sel_drag.is_some() || sideways || self.bar_held {
                    // the finger moves a selection handle (or the card sideways), not the text
                    sa = sa.scroll_source(egui::scroll_area::ScrollSource { drag: egui::scroll_area::DragScroll::Never, ..Default::default() });
                }
                if let Some(y) = scroll {
                    sa = sa.vertical_scroll_offset(y);
                }
                sa.show(ui, |ui| {
                    let pad_x = ((ui.available_width() - col) / 2.0).max(0.0);
                    let top = known_h.map_or(16.0, |h| ((mid.height() - h) * above).max(16.0));
                    ui.add_space(top);
                    let y0 = ui.cursor().top();
                    ui.horizontal_top(|ui| {
                        ui.add_space(pad_x);
                        ui.vertical(|ui| {
                            ui.set_width(col);
                            if let Some(h) = &hook {
                                draw_hook(ui, h, &fam_bold);
                            }
                            match &sq {
                                Some((old, drops, t)) => md::render_anim(ui, old, &st, drops, *t),
                                None => md::render(ui, &body, &st),
                            }
                        });
                    });
                    let h = ui.cursor().top() - y0;
                    ui.add_space(18.0);
                    (h, known_h)
                })
            })
            .inner;
        let (h, known) = out.inner;
        if known.is_none_or(|k| (k - h).abs() > 1.0) {
            self.heights.insert(key, h);
            if known.is_none() {
                ui.ctx().request_discard("card height");
            } else {
                ui.ctx().request_repaint();
            }
        }
        egui::scroll_area::ScrollAreaOutput { inner: (), id: out.id, state: out.state, content_size: out.content_size, inner_rect: out.inner_rect }
    }

    /// The empty library (the phone starts without one): a line and a button to the
    /// system file picker; added books are converted and cut on the device.
    fn draw_empty_library(&mut self, _ui: &mut egui::Ui, ctx: &egui::Context, full: Rect) {
        let busy = self.recut.is_some();
        let side = k(24.0);
        let w = (full.width() - 2.0 * side).min(k(520.0));
        egui::Area::new(Id::unique("empty-library"))
            .fixed_pos(pos2(full.center().x - w / 2.0, full.center().y - k(90.0)))
            .order(egui::Order::Middle)
            .show(ctx, |ui| {
                ui.set_width(w);
                ui.vertical_centered(|ui| {
                    ui.label(egui::RichText::new(tr("Добавьте книгу", "Add a book")).font(FontId::new(fs(17.0), self.fam.sans_bold.clone())).color(FG));
                    ui.add_space(k(6.0));
                    let note = if busy { tr("Готовлю книгу: конвертирую и нарезаю на карточки…", "Preparing the book: converting and cutting it into cards…") } else { tr("PDF, DjVu, EPUB, FB2, DOCX, HTML, TXT или сканы — лента соберётся из них", "PDF, DjVu, EPUB, FB2, DOCX, HTML, TXT or scans — the feed is made from them") };
                    ui.label(egui::RichText::new(note).size(fs(12.5)).color(MUTE));
                    ui.add_space(k(14.0));
                    let b = egui::Button::new(egui::RichText::new(tr("Выбрать файлы", "Choose files")).size(fs(14.0)).color(FG)).min_size(vec2(k(180.0), k(44.0)));
                    if ui.add_enabled(!busy, b).clicked() {
                        self.emit(super::module::LIBRARY_ADD, serde_json::Value::Null);
                    }
                });
            });
    }

    pub(crate) fn draw(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let now = ctx.input(|i| i.time);
        let full = ctx.content_rect(); // inside the phone's system bars
        let p = ui.painter().clone();
        p.rect_filled(ctx.viewport_rect(), 0.0, BG);
        self.claims.clear(); // the modules claim again as they draw
        // On phone, ⚙ covers the entire screen opaquely: skip laying out and painting
        // the hidden feed behind it (avoids wasted frame work and card-height discards).
        if phone_ui() && self.settings {
            self.chrome.alpha(&ctx, now, true);
            self.draw_settings(&ctx, now);
            return;
        }
        if self.lib.feed.cards.is_empty() {
            // no library yet (the phone starts without one): the way to add books
            self.draw_empty_library(ui, &ctx, full);
            self.draw_settings(&ctx, now);
            return;
        }
        if self.seq.is_empty() {
            let msg = if self.mods.is_empty() {
                tr("Нет модов порядка в mods/order/. Запустите ./run.sh", "No order mods in mods/order/. Run ./run.sh")
            } else {
                tr("Нет карточек: ни один мод порядка не дал ленту.", "No cards: no order mod gave a feed.")
            };
            p.text(full.center(), Align2::CENTER_CENTER, msg, FontId::new(16.0, self.fam.sans.clone()), MUTE);
            self.draw_settings(&ctx, now);
            return;
        }
        let (ix, via) = self.seq[self.cur];
        let card = &self.lib.feed.cards[ix];
        let src_idx = card.s;
        let (ci, cn) = (card.i, card.n);
        let (nx, pv) = (self.view.step(&self.lib, ix, true), self.view.step(&self.lib, ix, false));
        let src = &self.lib.feed.sources[src_idx];
        let path = self.lib.feed.paths.get(card.p).cloned().unwrap_or_default();
        let title = src.title.clone();

        // «Чистый экран»: the chrome fades out and back (chrome.rs); the text stays
        // a finger (or the mouse button) holding the progress bar keeps it shown: the
        // hide timer starts again when it lets go
        let ca = self.chrome.alpha(&ctx, now, self.settings || self.bar_held || self.seeking);
        let pc = {
            let mut q = p.clone();
            q.multiply_opacity(ca);
            q
        };

        // progress bar
        let bar = Rect::from_min_size(pos2(full.left() + 18.0, full.top() + 14.0), vec2(full.width() - 36.0, 3.0));
        let seen = self.seen_positions(src_idx).to_vec();
        let font = FontId::new(12.5, self.fam.sans.clone());
        let res = if ca > 0.02 {
            ui.scope(|ui| {
                ui.multiply_opacity(ca);
                progress::bar(ui, &ctx, bar, &self.lib, ix, &seen, ACC, LINE, FG, font)
            })
            .inner
        } else {
            None
        };
        // where the bar is and whether it is held (the gestures look at it next frame)
        (self.bar_rect, self.bar_held) = ctx.data_mut(|d| {
            let v = d.get_temp::<(Rect, bool)>(Id::unique(progress::HIT));
            d.remove::<(Rect, bool)>(Id::unique(progress::HIT));
            v
        })
        .unwrap_or((Rect::NOTHING, false));
        if let Some((t, live)) = res {
            self.seek(&ctx, t, now, live);
            ctx.request_discard("seek"); // redraw this frame with the new card
        } else if self.seeking && !ctx.input(|i| i.pointer.any_down()) {
            self.seeking = false; // the drag ended off the bar
            self.shown(&ctx);
        }
        if let Some(m) = ctx.data_mut(|d| d.remove_temp::<(usize, usize, String, Pos2)>(Id::unique(progress::MENU))) {
            self.seeking = false;
            self.reset_menu = Some(m);
        }

        // source line, and left of it a box for the modules (`Module::head`)
        let phone = phone_ui();
        let av_size = if phone { vec2(38.0, 50.0) } else { vec2(28.0, 38.0) };
        let av_rect = Rect::from_min_size(pos2(bar.left(), bar.bottom() + 6.0), av_size);
        let av_hit = if phone { av_rect.expand2(vec2(10.0, 8.0)) } else { av_rect.expand(2.0) };
        let right_reserve = if phone { 122.0 } else { 96.0 };
        let head_w = (full.width() - av_size.x - right_reserve - 36.0).clamp(120.0, 560.0);
        let head = Rect::from_min_size(pos2(av_rect.right() + 12.0, bar.bottom() + 8.0), vec2(head_w, av_size.y));
        if ca > 0.02 {
            self.each(&ctx, |m, cx| {
                m.head(cx, ui, &pc, av_rect, av_hit, src_idx);
                Flow::Pass
            });
        }
        let hover = ctx.input(|i| i.pointer.hover_pos()).is_some_and(|q| head.contains(q) || av_rect.contains(q));
        let a = ctx.animate_bool_with_time(Id::unique("head"), hover, 0.2) * 0.35 + 0.5;
        let title_sz = if phone { 15.5 } else { 12.5 };
        let path_sz = if phone { 14.5 } else { 12.0 };
        let src_g = p.layout_job(one_line(&title, FontId::new(title_sz, self.fam.sans_bold.clone()), FG.gamma_multiply(a), head.width()));
        pc.galley(head.min, src_g.clone(), FG);
        if !path.is_empty() {
            let g = p.layout_job(one_line(&path, FontId::new(path_sz, self.fam.sans.clone()), MUTE.gamma_multiply(a), head.width()));
            pc.galley(pos2(head.left(), head.top() + src_g.size().y + 4.0), g, MUTE);
        }

        // footer
        let foot_h = if phone { 38.0 } else { 32.0 };
        let foot_w = (COL_W * FS / 14.0).min(full.width() - 36.0);
        let foot = Rect::from_center_size(pos2(full.center().x, full.bottom() - foot_h * 0.8), vec2(foot_w, foot_h));
        pc.hline(foot.x_range(), foot.top(), Stroke::new(1.0, LINE));
        let mut job = LayoutJob::default();
        let foot_sz = if phone { 16.5 } else { 14.0 };
        let f_foot = FontId::new(foot_sz, self.fam.sans.clone());
        job.append(&format!("{ci} / {cn} {}", if path.is_empty() { tr("в тексте", "in the text") } else { tr("в разделе", "in the section") }), 0.0, fmt(f_foot, MUTE));
        if via == Via::Chain {
            job.append(tr(" · продолжение", " · continued"), 0.0, fmt(FontId::new(foot_sz - 2.0, self.fam.sans.clone()), ACC));
        }
        let g = p.layout_job(job);
        pc.galley(pos2(foot.center().x - g.size().x / 2.0, foot.top() + 10.0), g, MUTE);

        // card text: the old one fades out, the new one slides in
        let tab_inset = if phone { self.tab.as_ref().map_or(0.0, |t| t.inset) } else { 0.0 };
        // «Чистый экран»: the text is centred on the whole screen, not between the bars;
        // it stays so while the bars show for a moment over it (no jump)
        let mid = if self.chrome.on {
            Rect::from_min_max(pos2(full.left(), full.top() + 16.0 + tab_inset), pos2(full.right(), full.bottom() - 16.0))
        } else {
            Rect::from_min_max(pos2(full.left(), head.bottom() + 6.0 + tab_inset), pos2(full.right(), foot.top() - 4.0))
        };
        let mut new_shift = Vec2::ZERO;
        let mut new_alpha = 1.0;
        if PAGER
            && let Some(an) = &mut self.anim
            && an.dur == 0.0
        {
            // the duration that keeps the release speed: ease-out starts at 3 × distance / duration
            let a = an.dir.axis();
            let left = (a * page_len(mid, a) - an.from).dot(a).max(1.0);
            let v = an.vel.dot(a);
            an.dur = if v > 50.0 { (3.0 * left / v).clamp(0.18, 0.36) } else { 0.32 };
        }
        if let Some(an) = self.anim {
            let t = (now - an.t0) as f32;
            if PAGER {
                // one strip: the old text leaves by a page, the new one is a page behind it
                let a = an.dir.axis();
                let page = a * page_len(mid, a);
                let k = (t / an.dur).clamp(0.0, 1.0);
                let e = if an.from == Vec2::ZERO && an.vel == Vec2::ZERO { ease_in_out(k) } else { ease_out(k) };
                let old_shift = an.from + (page - an.from) * e;
                if let Some((pos, oix, oscroll)) = an.old
                    && k < 1.0
                {
                    self.draw_text(ui, mid, old_shift, 1.0, (pos, oix), Some(oscroll));
                }
                new_shift = old_shift - page;
                if k >= 1.0 {
                    self.anim = None;
                    new_shift = Vec2::ZERO;
                } else {
                    ctx.request_repaint();
                }
            } else {
                let (din, dout) = an.dir.offsets();
                let from = an.from;
                if let Some((pos, oix, oscroll)) = an.old
                    && t < T_OUT
                {
                    let k = t / T_OUT;
                    let k = k * k; // ease-in
                    self.draw_text(ui, mid, from + dout * k, 1.0 - k, (pos, oix), Some(oscroll));
                }
                let k = ((t - T_DELAY) / T_IN).clamp(0.0, 1.0);
                let e = 1.0 - (1.0 - k).powi(4); // ease-out
                new_shift = din * (1.0 - e);
                new_alpha = e;
                if t >= T_DELAY + T_IN {
                    self.anim = None;
                } else {
                    ctx.request_repaint();
                }
            }
        }
        if self.anim.is_none() {
            new_shift = self.drag;
            if let Some((from, t0)) = self.snap {
                let k = (((now - t0) as f32) / if PAGER { 0.22 } else { 0.14 }).min(1.0);
                new_shift = from * (1.0 - k).powi(3);
                if k >= 1.0 {
                    self.snap = None;
                }
                ctx.request_repaint();
            }
            // the pager: the card the text is pulled towards is already there, a page away
            if PAGER
                && new_shift != Vec2::ZERO
                && let Some(key) = self.neighbor(new_shift)
            {
                // the way the current text is pulled is the way it would leave
                let a = if new_shift.x != 0.0 { vec2(new_shift.x.signum(), 0.0) } else { vec2(0.0, new_shift.y.signum()) };
                self.draw_text(ui, mid, new_shift - a * page_len(mid, a), 1.0, key, Some(0.0));
            }
        }
        self.shift = new_shift;
        self.text_rect = mid;
        let scroll_to = self.scroll_to.take();
        ctx.data_mut(|d| {
            d.remove::<md::SelOut>(Id::unique(md::SEL_OUT)); // drawing the text sets it again
            d.remove::<Vec<(u64, Rect)>>(Id::unique(md::HL_OUT));
        });
        let out = self.draw_text(ui, mid, new_shift, new_alpha, (self.cur, ix), scroll_to);
        self.draw_copy_btn(&ctx, full);
        self.draw_reset_menu(&ctx);
        let view = out.inner_rect.height();
        self.scroll = (out.state.clamped_offset().y, (out.content_size.y - view).max(0.0), view);
        // a word md.rs found under the tap: for the modules, at once (the popup opens this frame)
        let tapped = ctx.data_mut(|d| {
            d.remove::<Pos2>(Id::unique(md::TAP_AT));
            let w = d.get_temp::<(String, Rect)>(Id::unique(md::TAP_WORD));
            d.remove::<(String, Rect)>(Id::unique(md::TAP_WORD));
            w
        });
        if let Some((word, at)) = tapped {
            self.fire(&ctx, Input::WordTap, &Trigger::Word { word, at, ix });
        }
        self.each(&ctx, |m, cx| {
            m.overlay(cx);
            Flow::Pass
        });

        // edge arrows
        let hp = ctx.input(|i| i.pointer.hover_pos());
        let now_t = now;
        // edge arrows: mouse only, the phone has swipes
        let edges = [(Dir::Back, pv, true), (Dir::Cont, nx, false)];
        for &(dir, target, left) in if cfg!(target_os = "android") || ca < 0.5 { &edges[..0] } else { &edges[..] } {
            let near = hp.is_some_and(|q| if left { q.x < full.left() + EDGE } else { q.x > full.right() - EDGE });
            let vis = ctx.animate_bool_with_time(Id::unique(("edge", left)), near && target.is_some(), 0.15);
            if vis <= 0.0 || target.is_none() {
                continue;
            }
            let c = pos2(if left { full.left() + 40.0 } else { full.right() - 40.0 }, full.center().y);
            let r = Rect::from_center_size(c, vec2(52.0, 52.0));
            let resp = ui.interact(r, Id::unique(("edge-btn", left)), Sense::click());
            let fill = if resp.hovered() { 82 } else { 46 };
            p.circle_filled(c, 26.0, Color32::from_rgba_unmultiplied(0x79, 0xb8, 0x9a, (fill as f32 * vis) as u8));
            draw_arrow(&p, c, left, ACC.gamma_multiply(vis));
            if resp.clicked() {
                self.go(&ctx, dir, now_t);
            }
            if resp.hovered() {
                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        }

        self.draw_ring(&ctx, now);

        self.draw_settings(&ctx, now);

        // toast (drawn above settings/library so import/error messages are always visible)
        if let Some((msg, t0)) = &self.toast {
            let age = (now - t0) as f32;
            let hold = 2.2;
            let a = if age < hold { (age / 0.2).min(1.0) } else { 1.0 - ((age - hold) / 0.25) };
            if age >= hold && a <= 0.0 {
                self.toast = None;
            } else {
                let tp = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("toast")));
                let max_w = (full.width() - k(48.0)).max(160.0);
                let g = tp.layout(msg.clone(), FontId::new(fs(13.5), self.fam.sans.clone()), FG.gamma_multiply(a), max_w);
                let r = Rect::from_center_size(pos2(full.center().x, full.bottom() - k(90.0)), g.size() + vec2(28.0, 16.0));
                tp.rect_filled(r, 0.0, CARD.gamma_multiply(0.95 * a));
                tp.rect_stroke(r, 0.0, Stroke::new(1.0, MUTE.gamma_multiply(0.7 * a)), StrokeKind::Inside);
                tp.galley(r.min + vec2(14.0, 8.0), g, FG);
                ctx.request_repaint();
            }
        }
    }
}


pub(crate) fn draw_hook(ui: &mut egui::Ui, text: &str, bold: &FontFamily) {
    let size = FS * 1.22;
    let mut job = LayoutJob::default();
    job.append(text, 0.0, TextFormat { font_id: FontId::new(size, bold.clone()), line_height: Some(size * 1.35), color: HOOK, ..Default::default() });
    ui.add_space(4.0);
    let r = ui
        .horizontal_top(|ui| {
            ui.add_space(15.0);
            ui.add(egui::Label::new(job).wrap())
        })
        .inner
        .rect;
    ui.painter().rect_filled(Rect::from_min_max(pos2(r.left() - 15.0, r.top()), pos2(r.left() - 12.0, r.bottom())), 0.0, ACC);
    ui.add_space(16.0);
}

/// Has a card been looked at long enough to count as seen? `dwell` seconds on
/// screen; `off` / `max` its scroll offset and largest offset. 2 s on screen, or
/// scrolled to the end of a card that really scrolls (not a few pixels of
/// overflow, which reads as "at the end" from the first frame) after at least
/// 0.6 s: a quick flip past a card never counts.
pub(crate) fn seen_due(dwell: f32, off: f32, max: f32) -> bool {
    dwell >= 2.0 || (dwell >= 0.6 && max > 24.0 && off >= max - 4.0)
}

#[cfg(test)]
mod seen_tests {
    use super::seen_due;

    #[test]
    pub(crate) fn crediting() {
        assert!(!seen_due(0.3, 0.0, 0.0), "quick flip, short card");
        assert!(!seen_due(0.2, 0.0, 3.0), "a few px of overflow is not 'scrolled to the end'");
        assert!(!seen_due(1.5, 0.0, 3.0));
        assert!(seen_due(2.0, 0.0, 0.0), "2 s on screen");
        assert!(!seen_due(0.4, 500.0, 500.0), "scrolled through in a flash");
        assert!(seen_due(0.8, 498.0, 500.0), "scrolled to the end");
        assert!(!seen_due(1.9, 100.0, 500.0), "long card, not at the end yet");
    }
}
