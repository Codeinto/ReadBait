//! What a UI module is and what the core gives it.
//!
//! Modules are written without changing the core. A module (modules/) is one
//! feature end to end: a file that declares its place and constructor (see
//! modules/mod.rs) and implements [`Module`], whose every method has an empty
//! default. It sees the app only through [`Cx`]. The core (this folder) owns
//! the feed, input, the ⚙ panel and the theme, and knows no module: no module
//! names, ids or fields for one module's use.
//!
//! The core's set below is closed; a module is built from it:
//! - messages between modules: [`Cx::emit`] → [`Module::message`] (ids by
//!   convention "<module id>.<name>"; the core's own: [`LIBRARY_ADD`]);
//! - a shared store with scopes (app / source / card): [`Cx::put`] / [`Cx::get`];
//! - input: the inputs the core recognizes ([`Input`]: keys, a tap on a word,
//!   double tap, long press) with named actions bound to them ([`Bind`],
//!   [`Module::bindings`] → [`Module::action`]), overridable in settings.json;
//!   keys by a module's own state in [`Module::keys`], the raw pointer in
//!   [`Module::pointer`];
//! - places on the screen: buttons left of ⚙ ([`TopButton`]), actions over the
//!   text selection ([`SelAction`]), the layer over the card
//!   ([`Module::overlay`]), the box left of the source line ([`Module::head`]),
//!   parts of ⚙ ([`Slot`]), a page of its own ([`Module::page`]), a Library
//!   section ([`LibSection`]), items in a source's menu ([`MenuAction`]), a
//!   card's text replaced or animated or decorated ([`Module::card_text`],
//!   [`CardAnim`], [`Deco`]), a tab of its own cards ([`TabSpec`]);
//! - the feed and the app: go to a card, open / close a tab, add an order, a
//!   toast, a log line, library changes, the reader's marks ([`Cx`]);
//! - what happens in the app: [`Event`] (the library replaced, a tab opened).
//!
//! Extending this set is a rare change to the core, under a generic name (what
//! the app does, never which module needs it); then every module may use it.

use super::{App, Page};
use crate::{annotations, data, filter, fonts, mods::OrderMod};
use eframe::egui::{self, Pos2, Rect};
use std::ops::Range;
use std::path::{Path, PathBuf};

/// Whether a module took what it was given.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Flow {
    /// not for this module: it goes on to the next one (and to the feed)
    Pass,
    /// taken: the next modules and the feed do not get it
    Eat,
}

/// What the core tells modules (see [`Module::event`]).
#[derive(Clone, Debug)]
pub(crate) enum Event {
    /// the library was replaced (a re-cut, sources added or removed): card
    /// indexes changed. `feed`: the new cards file
    Library { feed: PathBuf },
    /// a second feed (a tab) was opened, by a module or by the core
    Tab,
}

/// An input the core recognizes; actions are bound to inputs ([`Bind`]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Input {
    /// a key (with modifiers), at any time, also with ⚙ open
    Key(egui::Key, egui::Modifiers),
    /// a key (with modifiers) on the feed only: not in ⚙, not while a module
    /// has the keyboard (`Module::modal`)
    FeedKey(egui::Key, egui::Modifiers),
    /// a tap on a word of the card text
    WordTap,
    /// a double tap / double click on the card text (`right`: the right button, the computer)
    DoubleTap { right: bool },
    /// a long press on the card text, away from words on the phone (`right`: the
    /// right button, the computer)
    LongPress { right: bool },
}

/// An action bound to an input: `action` is "<module id>.<name>" (the core's
/// own: see `core_binds`). Modules declare their defaults ([`Module::bindings`]);
/// settings.json's "bindings" {"<action>": ["<input>", …]} replaces an action's
/// inputs (see [`parse_input`]). On the same input the earlier binding wins:
/// the modules' in their order, the core's keys after the modules' keys of the
/// same kind.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bind {
    pub(crate) action: &'static str,
    pub(crate) input: Input,
}

/// What made a bound action run ([`Module::action`]).
#[derive(Clone, Debug)]
pub(crate) enum Trigger {
    /// its key
    Key,
    /// a tap on `word` (on screen at `at`) of card `ix`
    Word { word: String, at: Rect, ix: usize },
    /// a double tap at `at` on card `ix`
    DoubleTap { at: Pos2, ix: usize },
    /// a press that may become a long press: answer `Flow::Eat` to take it (the
    /// core then shows the hold ring and sends `Hold` or `HoldCancel` to this action)
    HoldStart { at: Pos2, ix: usize },
    /// the press was held long enough
    Hold { at: Pos2, ix: usize },
    /// the press was let go, moved or the card changed before that
    HoldCancel,
}

/// An input written in settings.json: "key:S", "feed_key:Shift+B" (modifiers
/// Shift, Ctrl, Alt, Cmd joined with +; egui's key names), "word_tap",
/// "double_tap", "double_tap_right", "long_press", "long_press_right".
pub(crate) fn parse_input(s: &str) -> Option<Input> {
    let key = |k: &str| -> Option<(egui::Key, egui::Modifiers)> {
        let mut mods = egui::Modifiers::NONE;
        let mut parts: Vec<&str> = k.split('+').collect();
        let name = parts.pop()?;
        for p in parts {
            match p {
                "Shift" => mods.shift = true,
                "Ctrl" => mods.ctrl = true,
                "Alt" => mods.alt = true,
                "Cmd" => mods.command = true,
                _ => return None,
            }
        }
        Some((egui::Key::from_name(name)?, mods))
    };
    Some(match s {
        "word_tap" => Input::WordTap,
        "double_tap" => Input::DoubleTap { right: false },
        "double_tap_right" => Input::DoubleTap { right: true },
        "long_press" => Input::LongPress { right: false },
        "long_press_right" => Input::LongPress { right: true },
        _ => {
            if let Some(k) = s.strip_prefix("key:") {
                let (k, m) = key(k)?;
                Input::Key(k, m)
            } else if let Some(k) = s.strip_prefix("feed_key:") {
                let (k, m) = key(k)?;
                Input::FeedKey(k, m)
            } else {
                return None;
            }
        }
    })
}

/// The core's own actions and their default inputs: ⚙, «Чистый экран», and
/// moving through the feed.
pub(crate) fn core_binds() -> Vec<Bind> {
    use egui::{Key, Modifiers as M};
    let k = |key| Input::Key(key, M::NONE);
    let f = |key| Input::FeedKey(key, M::NONE);
    let b = |action, input| Bind { action, input };
    vec![
        b("core.settings", k(Key::S)),
        b("core.clean_screen", k(Key::Z)),
        b("feed.page", f(Key::Space)),
        b("feed.next", f(Key::ArrowDown)),
        b("feed.next", f(Key::PageDown)),
        b("feed.next", f(Key::J)),
        b("feed.prev", f(Key::ArrowUp)),
        b("feed.prev", f(Key::PageUp)),
        b("feed.prev", f(Key::K)),
        b("feed.cont", f(Key::ArrowRight)),
        b("feed.cont", f(Key::L)),
        b("feed.cont", f(Key::Enter)),
        b("feed.back", f(Key::ArrowLeft)),
        b("feed.back", f(Key::H)),
    ]
}

/// The bindings in force: (owner: a module's place, `None` the core; action;
/// input), the defaults with settings.json's "bindings" applied.
pub(crate) fn resolve_binds(defaults: Vec<(Option<usize>, Bind)>, over: &serde_json::Value) -> Vec<(Option<usize>, &'static str, Input)> {
    let mut out: Vec<(Option<usize>, &'static str, Input)> = Vec::new();
    let mut done: Vec<&'static str> = Vec::new();
    for (owner, b) in &defaults {
        if done.contains(&b.action) {
            continue;
        }
        match over.get(b.action).and_then(|v| v.as_array()) {
            Some(list) => {
                done.push(b.action);
                out.extend(list.iter().filter_map(|v| v.as_str()).filter_map(parse_input).map(|i| (*owner, b.action, i)));
            }
            None => out.push((*owner, b.action, b.input)),
        }
    }
    out
}

/// A second feed over the main one ([`Cx::open_tab`]); the main one comes back
/// as it was with `close_tab` (also by itself before a filter change or re-cut).
pub(crate) struct TabSpec {
    /// its cards
    pub(crate) order: Vec<usize>,
    /// the place in `order` it opens on (the cards before it are behind: ↑ goes back)
    pub(crate) start: usize,
    /// `true`: it goes through `order` once, in order, and stops at the end;
    /// `false`: it is fed like the main feed
    pub(crate) once: bool,
    /// the phone: space kept free above the text while it is open (for a bar there)
    pub(crate) inset: f32,
    /// what ⚙'s filter row says while it is open (`None`: the usual)
    pub(crate) note: Option<&'static str>,
}

impl TabSpec {
    /// `order` from its first card, fed like the main feed.
    pub(crate) fn of(order: Vec<usize>) -> Self {
        TabSpec { order, start: 0, once: false, inset: 0.0, note: None }
    }
}

/// What waits in the core's queue for the modules: an [`Event`] or a message
/// on the bus (`Cx::emit` → [`Module::message`]).
pub(crate) enum Queued {
    Event(Event),
    Message(String, serde_json::Value),
}

/// The messages the core itself sends on the bus (modules send their own, by
/// convention "<module id>.<name>"):
/// `library.add`: the reader asked to add files to the library (the empty
/// library's «Выбрать файлы», the library header's +); no payload.
pub(crate) const LIBRARY_ADD: &str = "library.add";

/// Where a value in the shared store belongs (see [`Cx::put`]).
#[derive(Clone, Copy, Debug)]
pub(crate) enum Scope<'a> {
    /// the app as a whole
    Global,
    /// a source, by its hash (annotations' `hash(s)`: it stays across re-cuts)
    Source(&'a str),
    /// a card, by its index (values for cards are dropped when the library is replaced)
    #[allow(dead_code)] // part of the closed set; no module uses it yet
    Card(usize),
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum ScopeKey {
    Global,
    Source(String),
    Card(usize),
}

impl Scope<'_> {
    fn key(self) -> ScopeKey {
        match self {
            Scope::Global => ScopeKey::Global,
            Scope::Source(h) => ScopeKey::Source(h.to_owned()),
            Scope::Card(i) => ScopeKey::Card(i),
        }
    }
}

/// The ⚙ main page and subpages; a module draws its part where it belongs.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Slot {
    /// right side of the «БИБЛИОТЕКА» header (e.g. «+ Добавить»)
    LibraryHeader,
    /// inside the «БИБЛИОТЕКА» card (the modules' rows)
    Library,
    /// inside the «ЛЕНТА» card, under the card order selector
    Order,
    /// inside the «Фильтр» subpage, under the filter controls
    Filter,
}

/// A card redrawn by a module: `old` with `drops` going away (or coming back),
/// `t` seconds into md.rs's animation.
pub(crate) struct CardAnim {
    pub(crate) old: String,
    pub(crate) drops: Vec<Range<usize>>,
    pub(crate) t: f32,
}

/// A module's section of the Library window (its page 0 is shown there).
#[derive(Clone, Copy, Debug)]
pub(crate) struct LibSection {
    /// its name in the section menu
    pub(crate) title: &'static str,
    /// where it goes in that menu (lower first)
    pub(crate) place: u8,
    /// a «+» in the header while it is open: (its hover text, the bus message it sends)
    pub(crate) add: Option<(&'static str, &'static str)>,
}

/// What modules add to a card being drawn.
#[derive(Default)]
pub(crate) struct Deco {
    /// highlights: (id, the text as shown, normalised by annotations::norm)
    pub(crate) hl: Vec<(u64, String)>,
}

/// One button left of ⚙ (they go from ⚙ to the left in module order).
pub(crate) struct TopButton {
    pub(crate) id: &'static str,
    pub(crate) icon: crate::Icon,
    pub(crate) text: String,
    pub(crate) color: egui::Color32,
    pub(crate) tip: &'static str,
}

/// An item a module adds to a source's menu, wherever a module shows one
/// (`Cx::source_menu`); `id` is given back to [`Module::source_menu_clicked`].
pub(crate) struct MenuAction {
    pub(crate) id: &'static str,
    pub(crate) label: String,
    pub(crate) icon: Option<crate::Icon>,
}

/// An action over the text selection, after the core's «Копировать».
pub(crate) struct SelAction {
    pub(crate) label: &'static str,
    pub(crate) fill: egui::Color32,
    /// the module's own number for it (given back to [`Module::sel_action`])
    pub(crate) k: u8,
}

/// What stands in a module's place in the list while that module is being called.
pub(crate) struct Gap;

impl Module for Gap {
    fn id(&self) -> &'static str {
        ""
    }
    fn any(&mut self) -> &mut dyn std::any::Any {
        self
    }
}

pub(crate) trait Module {
    /// Its key in settings.json and its name in crash reports.
    fn id(&self) -> &'static str;

    /// For tests: the module as itself.
    #[cfg_attr(not(test), allow(dead_code))]
    fn any(&mut self) -> &mut dyn std::any::Any;

    /// settings.json: the module's own value, saved under its id (`None`: nothing to save).
    fn load(&mut self, _v: &serde_json::Value) {}
    fn save(&self) -> Option<serde_json::Value> {
        None
    }

    /// Start of each frame: background work.
    fn poll(&mut self, _cx: &mut Cx) {}

    /// Its actions and their default inputs (asked once, at start).
    fn bindings(&self) -> Vec<Bind> {
        Vec::new()
    }

    /// Its action `action` was triggered by its input (see [`Trigger`]);
    /// `Flow::Eat` keeps the input from the next bindings on it.
    fn action(&mut self, _cx: &mut Cx, _action: &str, _t: &Trigger) -> Flow {
        Flow::Eat
    }

    /// Keys it handles by its own state (Esc while its popup is open…); keys
    /// that always do the same are bindings. `feed: false`: always (also in ⚙), before anything else;
    /// `true`: on the feed only. A module takes a key with `cx.key(…)`.
    fn keys(&mut self, _cx: &mut Cx, _feed: bool) {}

    /// The pointer, before the core's tap / long press / swipe; `Eat`: this click
    /// is the module's, it is not a tap on a word.
    fn pointer(&mut self, _cx: &mut Cx) -> Flow {
        Flow::Pass
    }

    /// Something happened (see [`Event`]); only `HoldStart` looks at the answer.
    fn event(&mut self, _cx: &mut Cx, _e: &Event) -> Flow {
        Flow::Pass
    }

    /// A message on the bus (from a module's `Cx::emit` or from the core), sent
    /// to every module between the phases of a frame; `v` is its payload.
    fn message(&mut self, _cx: &mut Cx, _id: &str, _v: &serde_json::Value) {}

    /// Something open that takes the keyboard (a note being written): the feed's keys wait.
    fn modal(&self) -> bool {
        false
    }

    /// The text card `ix` shows instead of its own.
    fn card_text(&self, _ix: usize) -> Option<&str> {
        None
    }

    /// Card `ix` (the current one) drawn as an animation.
    fn card_anim(&self, _ix: usize, _now: f64) -> Option<CardAnim> {
        None
    }

    /// Additions to a card being drawn.
    fn decorate(&self, _ann: &annotations::Store, _card: &data::Card, _d: &mut Deco) {}

    /// Buttons left of ⚙ for the current card; `clicked` is called for the one pressed.
    fn top_buttons(&mut self, _cx: &mut Cx, _out: &mut Vec<TopButton>) {}
    fn top_clicked(&mut self, _cx: &mut Cx, _id: &'static str, _resp: &egui::Response) {}

    /// Items for source `s`'s menu (see [`MenuAction`]); `clicked` is called for the one pressed.
    fn source_menu(&mut self, _cx: &mut Cx, _s: usize, _out: &mut Vec<MenuAction>) {}
    fn source_menu_clicked(&mut self, _cx: &mut Cx, _id: &'static str, _s: usize) {}

    /// Actions over the selected text.
    fn sel_actions(&self, _out: &mut Vec<SelAction>) {}
    fn sel_action(&mut self, _cx: &mut Cx, _k: u8, _text: &str) {}

    /// The box left of the source line (top left of the feed) for the card's
    /// source `s`: `rect` to draw in (with `painter`, faded with the chrome),
    /// `hit` the area for touches (claim it to keep taps there off the text).
    /// Called while the chrome shows.
    fn head(&mut self, _cx: &mut Cx, _ui: &mut egui::Ui, _painter: &egui::Painter, _rect: Rect, _hit: Rect, _s: usize) {}

    /// After the card is drawn: whatever the module draws over the text.
    fn overlay(&mut self, _cx: &mut Cx) {}

    /// Its part of the ⚙ main page (or a subpage slot).
    fn settings(&mut self, _cx: &mut Cx, _ui: &mut egui::Ui, _at: Slot) {}

    /// A page of its own in ⚙ (`page`: its own number), opened with [`Cx::open_page`];
    /// page 0 is also its Library section, if it has one.
    fn page(&mut self, _cx: &mut Cx, _ui: &mut egui::Ui, _page: u8) {}

    /// Its section of the Library window, if it has one.
    fn library_section(&self) -> Option<LibSection> {
        None
    }

    /// Title shown in the top bar when this module's page is open.
    fn page_title(&self, _page: u8) -> &'static str {
        ""
    }
}

/// The app as a module sees it: what it may read and ask for.
pub(crate) struct Cx<'a> {
    pub(super) app: &'a mut App,
    /// the module being called (its place in the list)
    pub(super) me: usize,
    pub(crate) ctx: egui::Context,
    pub(crate) now: f64,
}

impl Cx<'_> {
    // ---------------------------------------------------------------- reading

    pub(crate) fn lib(&self) -> &data::Library {
        &self.app.lib
    }

    /// The current card.
    pub(crate) fn cur(&self) -> Option<usize> {
        self.app.seq.get(self.app.cur).map(|s| s.0)
    }

    pub(crate) fn fam(&self) -> &fonts::Fam {
        &self.app.fam
    }

    /// feed_app's folder.
    pub(crate) fn base(&self) -> &Path {
        &self.app.base
    }

    /// The screen, inside the phone's system bars.
    pub(crate) fn full(&self) -> Rect {
        self.ctx.content_rect()
    }

    /// The cards the filter lets through.
    pub(crate) fn view(&self) -> &filter::View {
        &self.app.view
    }

    /// The card orders (mods/order/ and the ones modules made).
    pub(crate) fn orders(&self) -> &[OrderMod] {
        &self.app.mods
    }

    /// A card's own text and its length in chars (not changed by modules).
    pub(crate) fn body(&mut self, ix: usize) -> &(String, usize) {
        self.app.body(ix)
    }

    /// How much the chrome (bars, buttons) shows this frame: 1, or less while
    /// «Чистый экран» fades it out.
    pub(crate) fn chrome(&self) -> f32 {
        self.app.chrome.last
    }

    pub(crate) fn settings_open(&self) -> bool {
        self.app.settings
    }

    /// A long press is going on.
    pub(crate) fn pressing(&self) -> bool {
        self.app.press.is_some()
    }

    /// A short click this frame that is not the text selection's (its position).
    pub(crate) fn click(&self) -> Option<Pos2> {
        let (clicked, at) = self.ctx.input(|i| (i.pointer.primary_clicked(), i.pointer.interact_pos()));
        at.filter(|_| clicked && !self.app.eat_tap)
    }

    /// A re-cut or library change the reader asked for, running or in line: `Some`,
    /// with its progress line (see App::library_busy).
    pub(crate) fn library_busy(&self) -> Option<Option<String>> {
        self.app.library_busy()
    }


    // ---------------------------------------------------------------- the shared store

    /// Reading points: the bytes read and spent (earn.rs).
    pub(crate) fn earn(&mut self) -> &mut crate::earn::Earn {
        &mut self.app.earn
    }

    /// The app's data folder (data/).
    pub(crate) fn data_dir(&self) -> &Path {
        &self.app.data_dir
    }

    /// Bookmarks, notes, highlights, places, what was seen (annotations.rs).
    pub(crate) fn ann(&mut self) -> (&mut annotations::Store, &data::Library) {
        (&mut self.app.ann, &self.app.lib)
    }

    // ---------------------------------------------------------------- asking

    /// Takes a key (no modifiers) pressed this frame.
    pub(crate) fn key(&self, k: egui::Key) -> bool {
        self.ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k))
    }

    pub(crate) fn key_with(&self, m: egui::Modifiers, k: egui::Key) -> bool {
        self.ctx.input_mut(|i| i.consume_key(m, k))
    }

    /// The short message in the middle of the screen.
    pub(crate) fn toast(&mut self, msg: impl Into<String>) {
        let m = msg.into();
        self.app.toast(&self.ctx, m);
    }

    /// A line in the reading log for the current card.
    pub(crate) fn log(&mut self, act: &str, word: &str) {
        self.app.log_act(act, word);
    }

    /// Presses here this frame and the next are not for the text (a popup, a button).
    pub(crate) fn claim(&mut self, r: Rect) {
        self.app.claims.push(r);
    }

    /// Opens a page of this module in ⚙ (`page`: its own number; see [`Module::page`]).
    #[allow(dead_code)] // part of the closed set; no module uses it yet
    pub(crate) fn open_page(&mut self, page: u8) {
        self.app.settings = true;
        self.app.page = Page::Module(self.me, page);
    }

    /// The ⚙ page of this module that is open.
    pub(crate) fn page_open(&self) -> Option<u8> {
        match self.app.page {
            Page::Module(m, p) if self.app.settings && m == self.me => Some(p),
            _ => None,
        }
    }

    /// Back to ⚙'s main page.
    pub(crate) fn page_main(&mut self) {
        self.app.page = Page::Main;
    }

    /// Back to the feed (⚙ closed).
    pub(crate) fn close_settings(&mut self) {
        self.app.settings = false;
        self.app.page = Page::Main;
    }

    /// Jumps to card `ix` (like a seek: ↑ returns).
    pub(crate) fn goto(&mut self, ix: usize) {
        let ctx = self.ctx.clone();
        self.app.seek(&ctx, ix, self.now, false);
    }

    /// The text selection is cleared.
    pub(crate) fn clear_sel(&mut self) {
        let ctx = self.ctx.clone();
        self.app.clear_sel(&ctx);
    }

    /// The burst of the hold ring at `at` (a long press did its work).
    pub(crate) fn ring_done(&mut self, at: Pos2) {
        self.app.ring_done = Some((at, self.now));
    }

    /// Puts an order into the list (replacing one with its id); `select`: it is
    /// used at once (it is used anyway when the replaced one was in use).
    pub(crate) fn put_order(&mut self, m: OrderMod, select: bool) {
        let k = match self.app.mods.iter().position(|o| o.id == m.id) {
            Some(k) => {
                self.app.mods[k] = m;
                k
            }
            None => {
                self.app.mods.push(m);
                self.app.mods.len() - 1
            }
        };
        if select || self.app.sel == Some(k) {
            let ctx = self.ctx.clone();
            self.app.set_order(&ctx, k);
        }
    }

    /// Runs a library change (sources added or removed) in the background; while
    /// another re-cut runs it waits in line (nothing asked for is dropped).
    pub(crate) fn library_run(&mut self, op: crate::library::Op) {
        if self.app.recut.is_none() {
            self.app.recut = Some(crate::library::start(&self.app.base, self.app.size, op));
        } else {
            self.app.lib_queue.push_back(op);
        }
    }

    /// `converted/` changed behind the app's back (a module's background conversion): cut again
    /// quietly, after whatever re-cut runs now, at the size in use then; the new
    /// cards come in without moving the reader. `note` is the toast after.
    pub(crate) fn library_refresh(&mut self, note: String) {
        // several refreshes in line make one re-cut
        let q = &mut self.app.lib_queue;
        if let Some(crate::library::Op::Refresh(n)) = q.iter_mut().find(|o| matches!(o, crate::library::Op::Refresh(_))) {
            n.push_str("; ");
            n.push_str(&note);
        } else {
            q.push_back(crate::library::Op::Refresh(note));
        }
    }

    /// Opens a second feed (see [`TabSpec`]) owned by this module. `act`: the
    /// reading log's word for leaving the card.
    pub(crate) fn open_tab(&mut self, spec: TabSpec, act: &str) {
        let ctx = self.ctx.clone();
        let me = self.me;
        self.app.open_tab(&ctx, spec, act, Some(me));
    }

    pub(crate) fn close_tab(&mut self) {
        let ctx = self.ctx.clone();
        self.app.close_tab(&ctx);
    }

    /// A second feed is open: its order and where the reader is in it.
    pub(crate) fn tab(&self) -> Option<&[usize]> {
        self.app.tab.as_ref().map(|_| self.app.order.as_slice())
    }

    /// The open second feed is this module's.
    pub(crate) fn tab_mine(&self) -> bool {
        self.app.tab.as_ref().is_some_and(|t| t.owner == Some(self.me))
    }

    /// A second feed is open: the place of the card shown in it and its length.
    pub(crate) fn tab_pos(&self) -> Option<(usize, usize)> {
        self.app.tab.as_ref().map(|_| (self.app.cur, self.app.order.len()))
    }

    /// Opens the Library window on the section of module `id` (this module's:
    /// `self.id()`); nothing if there is no such module.
    pub(crate) fn open_library(&mut self, id: &str) {
        if let Some(mi) = self.app.module_index(id) {
            self.app.settings = true;
            self.app.page = Page::Library(mi);
        }
    }

    /// The id of the module whose Library section is open, if any.
    pub(crate) fn library_open(&self) -> Option<&'static str> {
        match self.app.page {
            Page::Library(mi) if self.app.settings => self.app.module_ids.get(mi).copied(),
            _ => None,
        }
    }

    /// Draws source `s`'s picture (its cover image, else a title page; cached)
    /// into `rect`; `mini`: a small one.
    pub(crate) fn draw_source_art(&mut self, painter: &egui::Painter, rect: Rect, s: usize, rounding: f32, mini: bool) {
        let Some(src) = self.app.lib.feed.sources.get(s) else { return };
        self.app.art.draw(painter, rect, src, &self.app.fam, rounding, mini);
    }

    /// Which cards of source `s` were seen, by position in the source.
    pub(crate) fn seen_positions(&mut self, s: usize) -> Vec<bool> {
        self.app.seen_positions(s).to_vec()
    }

    /// The card at byte offset `off` of source `s` (the filter's nearest shown one).
    pub(crate) fn card_near(&self, s: usize, off: usize) -> Option<usize> {
        self.app.card_near(s, off)
    }

    /// The other modules' items for source `s`'s menu (see [`MenuAction`]),
    /// each with its module's place in the list, for [`Cx::source_menu_click`].
    pub(crate) fn source_menu(&mut self, s: usize) -> Vec<(usize, MenuAction)> {
        let ctx = self.ctx.clone();
        let mut out = Vec::new();
        for i in 0..self.app.modules.len() {
            let mut v = Vec::new();
            self.app.one(&ctx, i, |m, cx| m.source_menu(cx, s, &mut v));
            out.extend(v.into_iter().map(|a| (i, a)));
        }
        out
    }

    /// Item `id` of module `mi` in source `s`'s menu was pressed.
    pub(crate) fn source_menu_click(&mut self, mi: usize, id: &'static str, s: usize) {
        let ctx = self.ctx.clone();
        self.app.one(&ctx, mi, |m, cx| m.source_menu_clicked(cx, id, s));
    }

    /// Puts a value into the shared store (`Null` removes it): one module
    /// publishes, others read it with [`Cx::get`]. Keys are strings the modules
    /// agree on, by convention "<module id>.<name>"; the core does not read them.
    pub(crate) fn put(&mut self, scope: Scope, key: &str, v: serde_json::Value) {
        let k = (scope.key(), key.to_owned());
        if v.is_null() {
            self.app.store.remove(&k);
        } else {
            self.app.store.insert(k, v);
        }
    }

    pub(crate) fn get(&self, scope: Scope, key: &str) -> Option<&serde_json::Value> {
        self.app.store.get(&(scope.key(), key.to_owned()))
    }

    /// Sends a message on the bus to every module (itself included), delivered
    /// between the phases of this frame ([`Module::message`]).
    pub(crate) fn emit(&mut self, id: &str, v: serde_json::Value) {
        self.app.emit(id, v);
    }

    /// Persists settings.json (including module states).
    pub(crate) fn save_settings(&self) {
        self.app.save_settings();
    }
}

#[cfg(test)]
mod bind_tests {
    use super::*;
    use egui::{Key, Modifiers};

    #[test]
    fn inputs_parse() {
        assert_eq!(parse_input("key:S"), Some(Input::Key(Key::S, Modifiers::NONE)));
        assert_eq!(parse_input("feed_key:Shift+B"), Some(Input::FeedKey(Key::B, Modifiers::SHIFT)));
        assert_eq!(parse_input("feed_key:ArrowDown"), Some(Input::FeedKey(Key::ArrowDown, Modifiers::NONE)));
        assert_eq!(parse_input("double_tap_right"), Some(Input::DoubleTap { right: true }));
        assert_eq!(parse_input("long_press"), Some(Input::LongPress { right: false }));
        assert_eq!(parse_input("word_tap"), Some(Input::WordTap));
        assert_eq!(parse_input("key:Hyper+S"), None);
        assert_eq!(parse_input("swipe"), None);
    }

    #[test]
    fn settings_replace_an_actions_inputs() {
        let k = |key| Input::FeedKey(key, Modifiers::NONE);
        let defaults = vec![
            (Some(0), Bind { action: "a.x", input: k(Key::C) }),
            (Some(0), Bind { action: "a.x", input: Input::LongPress { right: false } }),
            (None, Bind { action: "feed.next", input: k(Key::J) }),
        ];
        // no settings: the defaults
        let b = resolve_binds(defaults.clone(), &serde_json::Value::Null);
        assert_eq!(b.len(), 3);
        // an action's inputs replaced (all of them), the others kept
        let over = serde_json::json!({ "a.x": ["double_tap", "feed_key:Q"] });
        let b = resolve_binds(defaults.clone(), &over);
        let ax: Vec<Input> = b.iter().filter(|b| b.1 == "a.x").map(|b| b.2).collect();
        assert_eq!(ax, vec![Input::DoubleTap { right: false }, k(Key::Q)]);
        assert!(b.iter().any(|b| b.1 == "feed.next" && b.2 == k(Key::J) && b.0.is_none()));
        // an empty list unbinds it
        let b = resolve_binds(defaults, &serde_json::json!({ "a.x": [] }));
        assert!(!b.iter().any(|b| b.1 == "a.x"));
    }
}
