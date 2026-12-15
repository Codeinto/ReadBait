//! The UI core: the `App` state and its frame loop. The rest of the core is in
//! the files next to this one: the feed (feed.rs), input (gesture.rs), what is
//! drawn over the text (overlay.rs), the ⚙ panel (settings.rs), the theme (theme.rs),
//! and what a module is and gets (module.rs). The modules are in ../modules/.
#![allow(unused_imports)]
use crate::*;

pub(crate) mod feed;
pub(crate) mod module;
pub(crate) mod gesture;
pub(crate) mod overlay;
pub(crate) mod settings;
pub(crate) mod theme;
#[cfg(test)]
mod ui_check;

pub(crate) use feed::*;
pub(crate) use module::*;


/// The app's state. Its fields are private to the core (this folder): modules
/// reach it only through `Cx` (module.rs).
pub(crate) struct App {
    modules: Vec<Box<dyn Module>>, // modules/: features end to end
    binds: Vec<(Option<usize>, &'static str, Input)>, // the bindings in force: (owner module or the core, action, input)
    bind_over: serde_json::Value, // settings.json's "bindings" (kept when the settings are saved)
    module_ids: Vec<&'static str>, // their ids (the one being called is a Gap in `modules` then)
    claims: Vec<Rect>,             // where modules drew this frame: presses there are not for the text
    events: Vec<Queued>,           // events and messages for the modules, sent at the next flush
    lib: data::Library,
    fam: fonts::Fam,
    mods: Vec<mods::OrderMod>,
    sel: Option<usize>,
    order: Vec<usize>,
    ptr: usize,
    seq: Vec<(usize, Via)>,
    cur: usize,
    used: Vec<bool>,
    bodies: HashMap<usize, (String, usize)>,
    heights: HashMap<(usize, usize), f32>,
    anim: Option<Anim>,
    scroll: (f32, f32, f32), // offset, max offset, viewport height of the current card
    scroll_to: Option<f32>,
    wheel: (f32, f64, f64),  // accumulated, last event time, locked until
    hwheel: (f32, f64, f64), // horizontal (thumb) wheel: the same
    t_start: Instant,
    focused: bool,
    toast: Option<(String, f64)>,
    settings: bool,
    settings_rect: Rect,
    gear_rect: Rect,
    data_dir: PathBuf,
    ann: annotations::Store,  // bookmarks, notes, highlights, places, what was seen
    seen_done: bool,          // the current card has been counted as seen
    earn: earn::Earn,         // reading points (earn.rs)
    dbl_word: bool,              // the computer: a double click waits for its word (selection)
    reset_menu: Option<(usize, usize, String, Pos2)>, // long press on the bar: chapter's first, last card, name, where
    reset_rect: Rect,
    seen_bar: (usize, u64, Vec<bool>), // progress bar: source, marks version, seen per card position
    log: Option<File>,
    base: PathBuf,
    size: u32,                                // applied card size (target chars)
    size_ui: u32,                             // slider value
    recut: Option<size::Job>,                 // re-cut running in the background
    lib_queue: std::collections::VecDeque<crate::library::Op>, // library changes waiting for the slot
    pending_size: Option<u32>,                // a size change waiting for the slot
    lib_ready: Option<(data::Library, PathBuf, Option<String>)>, // a quiet re-cut's cards, waiting for the reader to let go
    seen: Vec<(String, usize, usize)>,        // shown text ranges: source, start, end
    filter: filter::Filter,                   // which labels are hidden
    view: filter::View,                       // cards the filter lets through
    tab: Option<Tab>,                     // a second feed is open (a module's): the main one put aside
    press: Option<Press>,
    ring_done: Option<(Pos2, f64)>,
    text_rect: Rect,
    press_t0: f64,
    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    swipe: Option<Swipe>,
    seeking: bool,              // the progress bar is being dragged
    chrome: chrome::Chrome,     // «Чистый экран»: everything but the text hidden
    drag: Vec2,                 // the text follows the finger by this much
    snap: Option<(Vec2, f64)>,  // a swipe too short: the text goes back from here
    shift: Vec2,                // where the current text was drawn last frame (a finger can catch it mid-move)
    page: Page, // what the ⚙ panel shows
    art: cover::Covers, // the sources' pictures (cover images or title pages), cached (Cx::draw_source_art)
    bar_rect: Rect,      // the progress bar's touch area (last frame)
    bar_held: bool,      // a finger holds / drags the progress bar: nothing else moves
    store: HashMap<(module::ScopeKey, String), serde_json::Value>, // values modules publish for each other (Cx::put / get)
    sel_drag: Option<bool>,   // the phone: a selection handle under the finger (the end one?)
    eat_tap: bool,            // this press was for the selection, not a tap on a word
    copy_rect: Rect,          // the phone: the «Копировать» button over a selection
}

/// Pages of the ⚙ panel.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Page {
    Main,
    /// Unified Library window (wide overlay on desktop, full screen on phone) on
    /// a module's section (the module's place in the list; see `Module::library_section`)
    Library(usize),
    /// Secondary page: card filters and hidden cards
    Filter,
    /// Secondary page: card size (re-cut), haptics, order mods info
    Reading,
    /// a module's own page: (the module's place in the list, its page number)
    Module(usize, u8),
}


/// A finger on the text (Android): where and when it went down, and whether the
/// card was scrolled to its top / bottom then (only then a vertical swipe changes the card).
#[derive(Clone, Copy)]
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub(crate) struct Swipe {
    pub(crate) at: Pos2,
    pub(crate) t0: f64,
    pub(crate) top: bool,
    pub(crate) bottom: bool,
    pub(crate) axis: Option<bool>, // true: sideways; set once the finger has moved
    pub(crate) base: Vec2,         // the text was caught mid-move here
    pub(crate) last: (f64, Pos2),  // the finger's last move
    pub(crate) vel: Vec2,          // the finger's speed (points / s) over the last 80 ms
    pub(crate) k: f32,             // how much of the finger's move the text follows (1, or less past the end)
    pub(crate) hist: [(f64, Pos2); 8], // the last moves (for the speed), a ring
    pub(crate) nh: usize,              // moves written into it
    pub(crate) off0: f32,              // the text's scroll when the finger went down
    pub(crate) edge: bool,             // went down at a side edge of the screen (the system's back gesture)
}

/// Card change timing: (old text out, new text in delay, new text in).

impl App {
    /// `feed`: the cards file the library was loaded from.
    pub(crate) fn new(ctx: &egui::Context, lib: data::Library, base: &Path, feed: &Path) -> Self {
        let fam = fonts::setup(ctx);
        ctx.set_visuals(visuals());
        ctx.all_styles_mut(|s| {
            use egui::TextStyle::*;
            s.text_styles.insert(Body, FontId::new(14.0, FontFamily::Proportional));
            s.text_styles.insert(Button, FontId::new(14.0, FontFamily::Proportional));
            s.text_styles.insert(Small, FontId::new(11.5, FontFamily::Proportional));
            s.text_styles.insert(Heading, FontId::new(16.0, FontFamily::Proportional));
            s.spacing.button_padding = vec2(8.0, 4.0);
            // the app's own selection (md.rs) on both: it is what «Копировать» and «Маркер» work on
            s.interaction.selectable_labels = false;
        });
        #[cfg(target_os = "android")]
        {
            ctx.set_zoom_factor(gesture::touch::PHONE_ZOOM);
            // egui's own click / drag split (and so the start of a scroll inside a card) at
            // the touch slop: a finger that wobbles less than 8 dp taps, it does not scroll
            ctx.options_mut(|o| o.input_options.max_click_dist = gesture::touch::pt(gesture::touch::SLOP_DP));
        }

        let data_dir = base.join("data");
        let _ = fs::create_dir_all(&data_dir);
        let saved_v: serde_json::Value = fs::read(data_dir.join("settings.json"))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let filter = filter::Filter::from_settings(&saved_v);
        let view = filter.view(&lib);

        let t = Instant::now();
        let mods = view.load_mods(&base.join("mods/order"), &lib, SEED);
        eprintln!(
            "readbait: {} cards, {} after the filter, {} mods ({:.2}s)",
            lib.feed.cards.len(),
            view.shown(),
            mods.len(),
            t.elapsed().as_secs_f32()
        );
        for m in &mods {
            eprintln!("  {} «{}»{}", m.id, m.name, m.note.as_ref().map_or(String::new(), |n| format!(": {n}")));
        }

        haptics::set_enabled(saved_v.get("haptics").and_then(|v| v.as_bool()).unwrap_or(true));
        let saved: Option<String> = saved_v.get("order").and_then(|v| v.as_str()).map(str::to_owned);
        let saved_size = saved_v
            .get("size")
            .and_then(|v| v.as_u64())
            .map_or(size::DEFAULT, |v| (v as u32).clamp(size::MIN, size::MAX));
        let active_size = size::current_size(base);
        let usable = |id: &str| mods.iter().position(|m| m.id == id && m.order.is_some());
        let sel = saved
            .as_deref()
            .and_then(usable)
            .or_else(|| usable("sequential"))
            .or_else(|| mods.iter().position(|m| m.order.is_some()));
        let log = OpenOptions::new().create(true).append(true).open(data_dir.join("read_log.jsonl")).ok();

        let n = lib.feed.cards.len();
        let mut app = App {
            modules: modules::all(),
            module_ids: Vec::new(),
            binds: Vec::new(),
            bind_over: serde_json::Value::Null,
            claims: Vec::new(),
            events: Vec::new(),
            fam,
            order: sel.and_then(|i| mods[i].order.clone()).unwrap_or_default(),
            sel,
            mods,
            ptr: 0,
            seq: Vec::new(),
            cur: 0,
            used: vec![false; n],
            bodies: HashMap::new(),
            heights: HashMap::new(),
            anim: None,
            scroll: (0.0, 0.0, 0.0),
            scroll_to: None,
            wheel: (0.0, 0.0, 0.0),
            hwheel: (0.0, 0.0, 0.0),
            t_start: Instant::now(),
            focused: true,
            toast: None,
            settings_rect: Rect::NOTHING,
            gear_rect: Rect::NOTHING,
            ann: annotations::Store::open(&data_dir, &lib),
            earn: earn::Earn::open(&data_dir),
            seen_done: false,
            dbl_word: false,
            reset_menu: None,
            reset_rect: Rect::NOTHING,
            seen_bar: (usize::MAX, 0, Vec::new()),
            data_dir,
            log,
            lib,
            base: base.to_path_buf(),
            size: active_size,
            size_ui: saved_size,
            recut: None,
            lib_queue: Default::default(),
            pending_size: None,
            lib_ready: None,
            seen: Vec::new(),
            filter,
            view,
            tab: None,
            press: None,
            ring_done: None,
            text_rect: Rect::NOTHING,
            press_t0: 0.0,
            swipe: None,
            seeking: false,
            chrome: chrome::Chrome::new(saved_v.get("zen").and_then(|v| v.as_bool()).unwrap_or(false)),
            drag: Vec2::ZERO,
            shift: Vec2::ZERO,
            snap: None,
            sel_drag: None,
            eat_tap: false,
            copy_rect: Rect::NOTHING,
            page: Page::Main,
            art: cover::Covers::new(),
            bar_rect: Rect::NOTHING,
            bar_held: false,
            store: HashMap::new(),
            settings: false,
        };
        app.module_ids = app.modules.iter().map(|m| m.id()).collect();
        // READBAIT_START=<source>:<byte offset> opens that place first (for checking how a card looks)
        let start = std::env::var("READBAIT_START").ok().and_then(|v| {
            let (name, off) = v.rsplit_once(':')?;
            let off: usize = off.parse().ok()?;
            let f = &app.lib.feed;
            let si = f.sources.iter().position(|s| s.name == name)?;
            f.cards.iter().enumerate().filter(|(_, c)| c.s == si && c.start <= off).max_by_key(|(_, c)| c.start).map(|(i, _)| i)
        });
        app.used = app.seen_cards();
        // otherwise the card the reader was on last time
        let start = start.or_else(|| {
            let (s, off) = app.ann.current_place()?;
            app.card_near(s, off)
        });
        if let Some(i) = start {
            app.seq.push((i, Via::Feed));
            app.shown(ctx);
        } else if app.feed_next() {
            app.shown(ctx);
        }
        for m in &mut app.modules {
            if let Some(v) = saved_v.get(m.id()) {
                m.load(v);
            }
        }
        // the bindings: the modules' defaults, then the core's; settings.json's "bindings" over them
        app.bind_over = saved_v.get("bindings").cloned().unwrap_or_default();
        let mut defaults: Vec<(Option<usize>, Bind)> = Vec::new();
        for (i, m) in app.modules.iter().enumerate() {
            defaults.extend(m.bindings().into_iter().map(|b| (Some(i), b)));
        }
        defaults.extend(core_binds().into_iter().map(|b| (None, b)));
        app.binds = resolve_binds(defaults, &app.bind_over);
        app.events.push(Queued::Event(Event::Library { feed: feed.to_path_buf() }));
        // an empty library (the phone's first start) has nothing to cut yet
        if saved_size != active_size && !app.lib.feed.cards.is_empty() {
            app.recut = Some(size::start(base, saved_size));
        }
        app
    }
}


impl App {
    /// Calls every module in turn (`f` with the module and its view of the app)
    /// until one answers `Flow::Eat`; that answer is returned.
    pub(crate) fn each(&mut self, ctx: &egui::Context, mut f: impl FnMut(&mut dyn Module, &mut Cx) -> Flow) -> Flow {
        for i in 0..self.modules.len() {
            if self.one(ctx, i, &mut f) == Some(Flow::Eat) {
                return Flow::Eat;
            }
        }
        Flow::Pass
    }

    /// Calls module `i` alone. Only that module is taken out of the list while it
    /// runs (a [`module::Gap`] stands in its place), so through its `Cx` it can
    /// still reach the others (`Cx::ask`).
    pub(crate) fn one<R>(&mut self, ctx: &egui::Context, i: usize, f: impl FnOnce(&mut dyn Module, &mut Cx) -> R) -> Option<R> {
        let slot = self.modules.get_mut(i)?;
        let mut m = std::mem::replace(slot, Box::new(module::Gap));
        let now = ctx.input(|i| i.time);
        let r = {
            let mut cx = Cx { app: self, me: i, ctx: ctx.clone(), now };
            f(m.as_mut(), &mut cx)
        };
        self.modules[i] = m;
        Some(r)
    }

    /// Sends the queued events and messages to the modules, in the order they
    /// came (what the modules do may queue more).
    pub(crate) fn flush_events(&mut self, ctx: &egui::Context) {
        for _ in 0..4 {
            if self.events.is_empty() {
                return;
            }
            for q in std::mem::take(&mut self.events) {
                match q {
                    Queued::Event(e) => self.each(ctx, |m, cx| {
                        m.event(cx, &e);
                        Flow::Pass
                    }),
                    Queued::Message(id, v) => self.each(ctx, |m, cx| {
                        m.message(cx, &id, &v);
                        Flow::Pass
                    }),
                };
            }
        }
    }

    /// A message on the bus from the core itself (see module.rs, `Cx::emit`).
    pub(crate) fn emit(&mut self, id: &str, v: serde_json::Value) {
        self.events.push(Queued::Message(id.to_owned(), v));
    }

    /// The place of module `id` in the list.
    pub(crate) fn module_index(&self, id: &str) -> Option<usize> {
        self.module_ids.iter().position(|&m| m == id)
    }

    /// Is `q` on something a module drew (a popup, a button)?
    pub(crate) fn claimed(&self, q: Pos2) -> bool {
        self.claims.iter().any(|r| r.contains(q))
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        crash::frame_start();
        let ctx = ui.ctx().clone();
        set_dp(&ctx);
        crash::phase("recut poll");
        self.art.poll(&ctx);
        self.each(&ctx, |m, cx| {
            m.poll(cx);
            Flow::Pass
        });
        self.poll_recut(&ctx);
        self.flush_events(&ctx);
        crash::phase("input");
        if !typing(&ctx) {
            let now = ctx.input(|i| i.time);
            self.run_keys(&ctx, false, false, now); // the modules' always-on keys
            self.each(&ctx, |m, cx| {
                m.keys(cx, false);
                Flow::Pass
            });
        }
        self.input(&ctx);
        self.flush_events(&ctx);
        crash::phase("draw");
        self.draw(ui);
        self.count_seen(&ctx);
        self.count_earned(&ctx);
        self.flush_events(&ctx);
        if self.ann.tick() {
            ctx.request_repaint_after(std::time::Duration::from_millis(1100));
        }
        crash::phase("idle");
        crash::frame_end();
        if let Some(note) = self.library_busy()
            && !self.settings
        {
            let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("recut")));
            let at = pos2(self.gear_rect.left() - 10.0, self.gear_rect.center().y);
            let msg = note.unwrap_or_else(|| trf!("перенарезаю на ~{} знаков…", "re-cutting to ~{} chars…", self.pending_size.or(self.recut.as_ref().map(|j| j.size)).unwrap_or(self.size)));
            p.text(at, Align2::RIGHT_CENTER, msg, FontId::new(12.5, self.fam.sans.clone()), ACC);
        }
    }
}

impl Drop for App {
    fn drop(&mut self) {
        self.ann.flush();
        self.finalize("leave");
        crash::clean_exit();
    }
}
