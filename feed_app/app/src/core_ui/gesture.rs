//! Input: keys, taps, long presses, wheels, swipes, the text selection.
#![allow(unused_imports)]
use crate::*;
use super::*;
/// Double taps from the raw presses and releases, whatever widget is under the finger.
/// egui's own double click needs both clicks within ~6 points of movement, which a
/// finger often misses: on the phone it registered only now and then.
#[derive(Default)]
pub(crate) struct Taps {
    down: Option<(Pos2, f64, bool)>, // press: where, when, moved too far since
    last: Option<(Pos2, f64)>,       // the last short tap: where, released when
}

/// Touch on the phone in Android's own units (ViewConfiguration), in dp; egui points
/// are dp × the app's zoom there (PHONE_ZOOM), so dp / zoom points.
pub(crate) mod touch {
    /// the app's zoom on the phone (core_ui/mod.rs): a point is 0.78 dp
    pub(crate) const PHONE_ZOOM: f32 = 0.78;
    /// scaledTouchSlop: a finger moving less than this is a tap / a long press, not a swipe
    pub(crate) const SLOP_DP: f32 = 8.0;
    /// the system's back gesture comes in from the side edges: no sideways swipe starts there
    pub(crate) const EDGE_DP: f32 = 12.0;
    /// a fling turns the card from this speed (dp/s) …
    pub(crate) const FLING_DP: f32 = 1000.0;
    /// … after at least this much travel (ViewPager's MIN_DISTANCE_FOR_FLING)
    pub(crate) const FLING_MIN_DP: f32 = 25.0;
    /// without a fling, the finger must take the card this share of the text's height
    pub(crate) const PAGE: f32 = 0.25;
    /// an axis is taken when the move along it is this many times the move across it
    pub(crate) const AXIS: f32 = 2.0;
    /// sideways is lighter than up / down (a thumb's sideways move arcs): its own share
    /// of the width, fling speed and travel, and axis ratio
    pub(crate) const PAGE_X: f32 = 0.15;
    pub(crate) const FLING_X_DP: f32 = 500.0;
    pub(crate) const FLING_MIN_X_DP: f32 = 16.0;
    pub(crate) const AXIS_X: f32 = 1.5;
    /// the finger's speed is measured over this last stretch of its move (VelocityTracker)
    pub(crate) const VEL_WINDOW: f64 = 0.08;
    /// dp in egui points on the phone
    pub(crate) const fn pt(dp: f32) -> f32 {
        dp / PHONE_ZOOM
    }
}

/// A tap: down at most this long (s) …
const TAP_MAX: f64 = 0.25;
/// … and moving at most this far (points): the phone, the touch slop (8 dp); the mouse, more.
const TAP_MOVE: f32 = if cfg!(target_os = "android") { touch::pt(touch::SLOP_DP) } else { 24.0 };
/// The second tap: pressed at most this long after the first one's release (s) …
const TAP_GAP: f64 = 0.35;
/// … and at most this far from it (points).
const TAP_DIST: f32 = 48.0;

impl Taps {
    pub(crate) fn press(&mut self, at: Pos2, t: f64) {
        self.down = Some((at, t, false));
    }

    pub(crate) fn moved(&mut self, at: Pos2) {
        if let Some((p, _, far)) = &mut self.down
            && p.distance(at) > TAP_MOVE
        {
            *far = true;
        }
    }

    /// A release: the place of the double tap when this ends one.
    pub(crate) fn release(&mut self, at: Pos2, t: f64) -> Option<Pos2> {
        let (p0, t0, far) = self.down.take()?;
        let short = t - t0 <= TAP_MAX && !far && p0.distance(at) <= TAP_MOVE;
        if !short {
            gesture_log(&format!("press {:.0} ms, moved {}: not a tap", (t - t0) * 1000.0, far || p0.distance(at) > TAP_MOVE));
            self.last = None;
            return None;
        }
        if let Some((q, tr)) = self.last.take() {
            let (gap, dist) = (t0 - tr, q.distance(p0));
            if gap <= TAP_GAP && dist <= TAP_DIST {
                gesture_log(&format!("double tap: gap {:.0} ms, {:.0} pt apart", gap * 1000.0, dist));
                return Some(p0);
            }
            gesture_log(&format!("second tap too late/far: gap {:.0} ms, {:.0} pt", gap * 1000.0, dist));
        }
        self.last = Some((at, t));
        None
    }
}

/// The phone: gesture decisions in logcat (`adb logcat -s RustStdoutStderr | grep readbait-gesture`).
fn gesture_log(msg: &str) {
    #[cfg(target_os = "android")]
    eprintln!("readbait-gesture: {msg}");
    #[cfg(not(target_os = "android"))]
    let _ = msg;
}

/// The primary button's / finger's taps, and the right button's (the computer: undo).
static TAPS: std::sync::Mutex<(Taps, Taps)> = std::sync::Mutex::new((Taps { down: None, last: None }, Taps { down: None, last: None }));

/// A tap on the text waiting for md.rs to say whether it is on a word.
static PENDING_TAP: std::sync::Mutex<Option<(Pos2, f64)>> = std::sync::Mutex::new(None);
/// The last press on the text asked md.rs whether it is on a word: the frame it asked in.
static PROBE: std::sync::Mutex<Option<u64>> = std::sync::Mutex::new(None);

/// Whether the last press was on a word: `None` until a frame has drawn the text since.
fn press_on_word(ctx: &egui::Context) -> Option<bool> {
    let asked = (*PROBE.lock().unwrap())?;
    if ctx.cumulative_pass_nr() <= asked {
        return None;
    }
    // answered: md.rs need not test the press any more
    Some(ctx.data_mut(|d| {
        d.remove::<Pos2>(Id::unique(md::PROBE_AT));
        d.get_temp::<bool>(Id::unique(md::PROBE_HIT)).unwrap_or(false)
    }))
}

impl App {

    // ------------------------------------------------------------ bindings

    /// The key bindings of one stage, in order: `feed` (FeedKey, else Key) and
    /// `core` (the core's, else the modules'). An action fires once per frame,
    /// on the first of its keys that was pressed.
    pub(crate) fn run_keys(&mut self, ctx: &egui::Context, feed: bool, core: bool, now: f64) {
        let binds: Vec<(Option<usize>, &'static str, Input)> = self
            .binds
            .iter()
            .filter(|b| b.0.is_none() == core && matches!((feed, b.2), (false, Input::Key(..)) | (true, Input::FeedKey(..))))
            .copied()
            .collect();
        let mut fired: Vec<&str> = Vec::new();
        for (owner, action, input) in binds {
            let (Input::Key(k, m) | Input::FeedKey(k, m)) = input else { continue };
            if fired.contains(&action) || !ctx.input_mut(|i| i.consume_key(m, k)) {
                continue;
            }
            fired.push(action);
            match owner {
                None => self.core_action(ctx, action, now),
                Some(mi) => {
                    self.one(ctx, mi, |m, cx| m.action(cx, action, &Trigger::Key));
                }
            }
        }
    }

    /// The actions bound to `input`, in order, until one takes it (`Flow::Eat`;
    /// the core's own always do); the one that took it.
    pub(crate) fn fire(&mut self, ctx: &egui::Context, input: Input, t: &Trigger) -> Option<(Option<usize>, &'static str)> {
        let now = ctx.input(|i| i.time);
        let binds: Vec<(Option<usize>, &'static str)> = self.binds.iter().filter(|b| b.2 == input).map(|b| (b.0, b.1)).collect();
        for (owner, action) in binds {
            let flow = match owner {
                None if matches!(t, Trigger::HoldStart { .. }) => continue, // the core's actions do not hold
                None => {
                    self.core_action(ctx, action, now);
                    Flow::Eat
                }
                Some(mi) => self.one(ctx, mi, |m, cx| m.action(cx, action, t)).unwrap_or(Flow::Pass),
            };
            if flow == Flow::Eat {
                return Some((owner, action));
            }
        }
        None
    }

    /// The core's own actions (see `core_binds`).
    fn core_action(&mut self, ctx: &egui::Context, action: &str, now: f64) {
        match action {
            "core.settings" => self.settings = !self.settings,
            "core.clean_screen" => {
                let on = !self.chrome.on;
                self.chrome.set(on, now);
                self.save_settings();
            }
            "feed.page" => {
                // a screen further down the card; at its end, the next card
                let (off, max, view) = self.scroll;
                if off >= max - 4.0 {
                    self.go(ctx, Dir::Down, now);
                } else {
                    self.scroll_to = Some((off + view * 0.85).min(max));
                }
            }
            "feed.next" => self.go(ctx, Dir::Down, now),
            "feed.prev" => self.go(ctx, Dir::Up, now),
            "feed.cont" => self.go(ctx, Dir::Cont, now),
            "feed.back" => self.go(ctx, Dir::Back, now),
            _ => {}
        }
    }

    // ------------------------------------------------------------ tap on a word: its meaning

    /// A short click on the card text asks md.rs (while drawing) which word is there
    /// (`ate`: a module took the click).
    pub(crate) fn tap(&mut self, ctx: &egui::Context, now: f64, ate: bool) {
        let (pressed, clicked, at) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_clicked(), i.pointer.interact_pos()));
        if pressed {
            self.press_t0 = now;
            if let Some(q) = at {
                // md.rs answers while drawing whether the press is on a word
                ctx.data_mut(|d| {
                    d.remove::<bool>(Id::unique(md::PROBE_HIT));
                    d.insert_temp(Id::unique(md::PROBE_AT), q);
                });
                *PROBE.lock().unwrap() = Some(ctx.cumulative_pass_nr());
            }
        }
        if clicked
            && !std::mem::take(&mut self.eat_tap)
            && !ate
            && now - self.press_t0 < 0.35
            && let Some(q) = at
            && self.text_rect.contains(q)
            && q.x > self.text_rect.left() + EDGE_ZONE
            && q.x < self.text_rect.right() - EDGE_ZONE
            && !self.gear_rect.contains(q)
            && !self.bar_rect.contains(q) // a gesture begun on the progress bar is the bar's
            && !self.copy_rect.contains(q) // «Копировать» is not a tap on the word under it
            && !self.reset_rect.contains(q)
            && !self.claimed(q)
        {
            *PENDING_TAP.lock().unwrap() = Some((q, now));
        }
        // a tap on a word goes at once; a double tap is a gesture of the empty
        // space between words, so a tap there waits for nothing (it does nothing alone)
        let fire = {
            let mut p = PENDING_TAP.lock().unwrap();
            match *p {
                Some((q, _)) if !self.binds.iter().any(|b| matches!(b.2, Input::DoubleTap { .. })) => {
                    *p = None;
                    Some(q)
                }
                Some((q, t)) => match press_on_word(ctx) {
                    Some(true) => {
                        *p = None;
                        Some(q)
                    }
                    Some(false) => {
                        *p = None;
                        None
                    }
                    // not drawn since the press (press and release in one frame): the next frame
                    None if now - t < 0.5 => {
                        ctx.request_repaint();
                        None
                    }
                    None => {
                        *p = None;
                        None
                    }
                },
                None => None,
            }
        };
        if let Some(q) = fire {
            ctx.data_mut(|d| d.insert_temp(Id::unique(md::TAP_AT), q));
        }
    }

    /// A double tap / double click on the card text: `Event::DoubleTap` for the
    /// modules (`undo`: the right button). The computer: with Shift it selects the
    /// word instead (`double_click_select`).
    pub(crate) fn double_tap(&mut self, ctx: &egui::Context) {
        use egui::PointerButton::{Primary, Secondary};
        if !self.binds.iter().any(|b| matches!(b.2, Input::DoubleTap { .. })) {
            return; // nothing is bound to a double tap: two taps are two taps
        }
        // our own detector over this frame's raw pointer events (see Taps)
        let (hit, shift) = ctx.input(|i| {
            let mut taps = TAPS.lock().unwrap();
            let mut hit = None;
            for e in &i.events {
                match e {
                    egui::Event::PointerButton { pos, button, pressed, .. } if matches!(button, Primary | Secondary) => {
                        let r = *button == Secondary;
                        let t = if r { &mut taps.1 } else { &mut taps.0 };
                        if *pressed {
                            t.press(*pos, i.time);
                        } else if let Some(at) = t.release(*pos, i.time) {
                            hit = Some((at, r));
                        }
                    }
                    egui::Event::PointerMoved(pos) => {
                        taps.0.moved(*pos);
                        taps.1.moved(*pos);
                    }
                    _ => {}
                }
            }
            (hit, i.modifiers.shift)
        });
        let Some((q, r)) = hit else { return };
        if !r && press_on_word(ctx) == Some(true) {
            return; // on a word the taps are taps on the word: a double tap is for the space between
        }
        if !r && shift && !cfg!(target_os = "android") {
            return; // the computer: Shift + double click selects the word
        }
        let cur = self.seq.get(self.cur).map(|s| s.0);
        if let (Some(q), Some(ix)) = (Some(q), cur)
            && self.sel_drag.is_none()
            && !self.copy_rect.contains(q)
            && self.text_rect.contains(q)
            && q.x > self.text_rect.left() + EDGE_ZONE
            && q.x < self.text_rect.right() - EDGE_ZONE
            && !self.gear_rect.contains(q)
            && !self.bar_rect.contains(q) // a gesture begun on the progress bar is the bar's
            && !self.claimed(q)
        {
            *PENDING_TAP.lock().unwrap() = None;
            self.eat_tap = true;
            gesture_log("double tap → its bindings");
            self.fire(ctx, Input::DoubleTap { right: r }, &Trigger::DoubleTap { at: q, ix });
        }
    }


    // ------------------------------------------------------------ long press

    /// A long press on the card text. On a word (the phone) it selects the word;
    /// elsewhere it goes to the actions bound to `Input::LongPress` (`Trigger::HoldStart`):
    /// the one that takes it gets `Hold` when the ring closes, or `HoldCancel`.
    pub(crate) fn hold(&mut self, ctx: &egui::Context, now: f64) {
        use egui::PointerButton::{Primary, Secondary};
        let (pressed, pos) = ctx.input(|i| {
            let b = if i.pointer.button_pressed(Primary) { Some(false) } else if i.pointer.button_pressed(Secondary) { Some(true) } else { None };
            (b, i.pointer.interact_pos())
        });
        let cur = self.seq.get(self.cur).map(|s| s.0);
        if let Some(undo) = pressed
            && self.press.is_none()
            && self.sel_drag.is_none()
            && let (Some(q), Some(ix)) = (pos, cur)
            && !self.copy_rect.contains(q)
            && self.text_rect.contains(q)
            && q.x > self.text_rect.left() + EDGE_ZONE
            && q.x < self.text_rect.right() - EDGE_ZONE
            && !self.gear_rect.contains(q)
            && !self.bar_rect.contains(q) // a gesture begun on the progress bar is the bar's
            && !self.claimed(q)
        {
            crash::phase("hold: start");
            // the phone: is there a word under the finger? (answered while drawing)
            let word = if cfg!(target_os = "android") {
                ctx.data_mut(|d| {
                    d.remove::<md::Sel>(Id::unique(md::PRESS_HIT));
                    d.insert_temp(Id::unique(md::PRESS_AT), q)
                });
                None
            } else {
                Some(None)
            };
            let taken = self.fire(ctx, Input::LongPress { right: undo }, &Trigger::HoldStart { at: q, ix }).and_then(|(o, a)| Some((o?, a)));
            self.press = Some(Press { t0: now, at: q, ix, undo, word, taken });
        }
        let Some(p) = &mut self.press else { return };
        ctx.request_repaint();
        let down = ctx.input(|i| i.pointer.button_down(if p.undo { Secondary } else { Primary }));
        // released, dragged past the touch slop (a swipe, a selection) or the card changed cancels
        let slop = if cfg!(target_os = "android") { touch::pt(touch::SLOP_DP) } else { 10.0 };
        let moved = pos.is_some_and(|q| q.distance(p.at) > slop);
        if !down || moved || cur != Some(p.ix) || self.bar_held {
            return self.cancel_press(ctx);
        }
        if p.word.is_none() && now > p.t0 {
            // the frame of the press has been drawn: its answer is there (or there is no word)
            p.word = Some(ctx.data_mut(|d| {
                d.remove::<Pos2>(Id::unique(md::PRESS_AT));
                d.remove_temp::<md::Sel>(Id::unique(md::PRESS_HIT))
            }));
        }
        let Some(word) = p.word else { return };
        if let Some(w) = word {
            // on a word: the long press selects it (the phone; the text is for copying)
            if now - p.t0 >= SELECT_HOLD {
                self.cancel_press(ctx);
                ctx.data_mut(|d| d.insert_temp(Id::unique(md::SEL), w));
                self.eat_tap = true;
            }
            return;
        }
        if now - p.t0 < HOLD {
            return;
        }
        let p = self.press.take().expect("press");
        if let Some((mi, action)) = p.taken {
            let t = Trigger::Hold { at: p.at, ix: p.ix };
            self.one(ctx, mi, |m, cx| m.action(cx, action, &t));
        }
    }

    /// The press ends before its time: the module that took it is told.
    fn cancel_press(&mut self, ctx: &egui::Context) {
        if let Some((mi, action)) = self.press.take().and_then(|p| p.taken) {
            self.one(ctx, mi, |m, cx| m.action(cx, action, &Trigger::HoldCancel));
        }
    }

    pub(crate) fn input(&mut self, ctx: &egui::Context) {
        let now = ctx.input(|i| i.time);
        let key = |k: Key| ctx.input_mut(|i| i.consume_key(Modifiers::NONE, k));

        // window focus: time away from the window is not reading time
        let focused = ctx.input(|i| i.viewport().focused).unwrap_or(true);
        if focused != self.focused {
            if !focused {
                self.finalize("hide");
                self.ann.flush(); // the app goes to the background (Android: onPause)
            }
            self.focused = focused;
            self.t_start = Instant::now();
        }

        // a text field has the keyboard: letters are text, not shortcuts (textin.rs)
        if typing(ctx) {
            return;
        }
        self.run_keys(ctx, false, true, now); // the core's always-on keys (⚙, «Чистый экран»)
        if self.settings {
            if key(Key::Escape) || key(Key::BrowserBack) {
                if matches!(self.page, Page::Main) {
                    self.settings = false;
                } else {
                    self.page = Page::Main;
                }
            }
            return;
        }
        if self.modules.iter().any(|m| m.modal()) {
            return; // the keyboard writes in a module (a note)
        }
        self.run_keys(ctx, true, false, now); // the modules' feed keys
        self.each(ctx, |m, cx| {
            m.keys(cx, true);
            Flow::Pass
        });
        self.select_input(ctx);
        #[cfg(not(target_os = "android"))]
        self.double_click_select(ctx);
        let ate = self.each(ctx, |m, cx| m.pointer(cx)) == Flow::Eat;
        self.double_tap(ctx);
        self.tap(ctx, now, ate);
        self.hold(ctx, now);
        #[cfg(target_os = "android")]
        self.swipe(ctx, now);
        let (off, max, view) = self.scroll;
        let at_bottom = off >= max - 4.0;
        let at_top = off <= 2.0;
        self.run_keys(ctx, true, true, now); // the core's feed keys (moving through the feed)

        // wheel: past the end of a card it switches to the next / previous one
        let dy: f32 = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::MouseWheel { unit, delta, .. } => Some(match unit {
                        egui::MouseWheelUnit::Point => delta.y,
                        egui::MouseWheelUnit::Line => delta.y * 40.0,
                        egui::MouseWheelUnit::Page => delta.y * view.max(400.0),
                    }),
                    _ => None,
                })
                .sum()
        });
        if self.settings_rect.contains(ctx.input(|i| i.pointer.hover_pos()).unwrap_or(Pos2::ZERO)) {
            return;
        }
        self.thumb_wheel(ctx, view, now);
        if now - self.wheel.1 > 0.18 {
            self.wheel.0 = 0.0;
        }
        if dy != 0.0 {
            self.wheel.1 = now;
            // dy < 0: wheel down (content moves up)
            if now < self.wheel.2 || (dy < 0.0 && !at_bottom) || (dy > 0.0 && !at_top) {
                self.wheel.0 = 0.0;
                return;
            }
            self.wheel.0 -= dy;
            if self.wheel.0 > WHEEL_STEP {
                self.wheel = (0.0, now, now + 0.5);
                self.go(ctx, Dir::Down, now);
            } else if self.wheel.0 < -WHEEL_STEP {
                self.wheel = (0.0, now, now + 0.5);
                self.go(ctx, Dir::Up, now);
            }
        }
    }

    /// Horizontal (thumb) wheel turns pages inside the text like ← →: one card per
    /// turn. While the wheel keeps sending events after a turn it stays locked, so a
    /// fast spin moves one card. Over a code block or table that scrolls sideways the
    /// wheel scrolls that block instead. Shift + vertical wheel is not counted here.
    pub(crate) fn thumb_wheel(&mut self, ctx: &egui::Context, view: f32, now: f64) {
        let dx: f32 = ctx.input(|i| {
            i.events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::MouseWheel { unit, delta, modifiers, .. } if !modifiers.shift => Some(match unit {
                        egui::MouseWheelUnit::Point => delta.x,
                        egui::MouseWheelUnit::Line => delta.x * 40.0,
                        egui::MouseWheelUnit::Page => delta.x * view.max(400.0),
                    }),
                    _ => None,
                })
                .sum()
        });
        if dx == 0.0 {
            return;
        }
        let gap = now - self.hwheel.1;
        self.hwheel.1 = now;
        if blocks::hscroll_hovered(ctx, now) {
            self.hwheel.0 = 0.0;
            return;
        }
        if now < self.hwheel.2 {
            self.hwheel.2 = self.hwheel.2.max(now + 0.12); // still spinning: stay locked
            return;
        }
        if gap > 0.12 {
            self.hwheel.0 = 0.0; // a new turn
        }
        // dx < 0: wheel turned right (content moves left) → forward
        self.hwheel.0 -= dx;
        if self.hwheel.0.abs() >= 40.0 {
            let dir = if self.hwheel.0 > 0.0 { Dir::Cont } else { Dir::Back };
            self.hwheel = (0.0, now, now + 0.25);
            self.go(ctx, dir, now);
        }
    }

    /// The computer: Shift + double click on a word selects it (the phone: a long
    /// press; a plain double click goes to the modules as `Event::DoubleTap`);
    /// the handles then move the ends like on the phone.
    #[cfg(not(target_os = "android"))]
    pub(crate) fn double_click_select(&mut self, ctx: &egui::Context) {
        let id = |k: &str| Id::unique(k);
        if self.dbl_word {
            // the frame after the double click has been drawn: the word under it is known
            self.dbl_word = false;
            if let Some(w) = ctx.data_mut(|d| {
                d.remove::<Pos2>(id(md::PRESS_AT));
                d.remove_temp::<md::Sel>(id(md::PRESS_HIT))
            }) {
                ctx.data_mut(|d| d.insert_temp(id(md::SEL), w));
                self.eat_tap = true;
            }
            return;
        }
        let dbl = ctx.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary) && i.modifiers.shift);
        if let (true, Some(q)) = (dbl, ctx.input(|i| i.pointer.interact_pos()))
            && self.text_rect.contains(q)
            && !self.gear_rect.contains(q)
            && !self.bar_rect.contains(q) // a gesture begun on the progress bar is the bar's
            && !self.claimed(q)
        {
            ctx.data_mut(|d| {
                d.remove::<md::Sel>(id(md::PRESS_HIT));
                d.insert_temp(id(md::PRESS_AT), q)
            });
            self.dbl_word = true;
            self.eat_tap = true;
            ctx.request_repaint();
        }
    }

    /// The text selection: a press on a handle drags it, a press anywhere
    /// else (but the «Копировать» / «Маркер» buttons) ends the selection.
    pub(crate) fn select_input(&mut self, ctx: &egui::Context) {
        let id = |k: &str| Id::unique(k);
        let (pressed, down, pos) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.interact_pos()));
        let sel = ctx.data(|d| d.get_temp::<md::Sel>(id(md::SEL)));
        if pressed && let (Some(q), Some(_)) = (pos, sel) {
            let out = ctx.data(|d| d.get_temp::<md::SelOut>(id(md::SEL_OUT)));
            let near = out.and_then(|o| (0..2).find(|&k| o.handles[k].distance(q) < 34.0));
            if let Some(k) = near {
                self.sel_drag = Some(k == 1);
                self.eat_tap = true;
            } else if !self.copy_rect.contains(q) {
                self.clear_sel(ctx);
                self.eat_tap = true;
            }
        }
        match (self.sel_drag, pos) {
            (Some(end), Some(q)) if down => {
                ctx.data_mut(|d| d.insert_temp(id(md::SEL_DRAG), (end, q)));
                ctx.request_repaint();
            }
            (Some(_), _) => {
                self.sel_drag = None;
                ctx.data_mut(|d| d.remove::<(bool, Pos2)>(id(md::SEL_DRAG)));
            }
            _ => {}
        }
        if !down && !pressed && ctx.input(|i| !i.pointer.primary_released()) {
            self.eat_tap = false;
        }
    }

    pub(crate) fn clear_sel(&mut self, ctx: &egui::Context) {
        self.sel_drag = None;
        self.copy_rect = Rect::NOTHING;
        ctx.data_mut(|d| {
            d.remove::<md::Sel>(Id::unique(md::SEL));
            d.remove::<md::SelOut>(Id::unique(md::SEL_OUT));
            d.remove::<(bool, Pos2)>(Id::unique(md::SEL_DRAG));
        });
    }


    /// Touch swipes (Android). Up / down change the card when the text is scrolled to
    /// its end / start (a short card: always); left / right go on / back in the text,
    /// like the edge arrows. The progress bar and open panels keep their own touches.
    #[cfg(target_os = "android")]
    pub(crate) fn swipe(&mut self, ctx: &egui::Context, now: f64) {
        let (pressed, released, pos) = ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_released(), i.pointer.interact_pos()));
        if pressed
            && let Some(q) = pos
            && self.sel_drag.is_none()
            && !self.copy_rect.contains(q)
            && self.text_rect.contains(q)
            && !self.gear_rect.contains(q)
            && !self.bar_rect.contains(q) // a gesture begun on the progress bar is the bar's
            && !self.claimed(q)
        {
            let (off, max, _) = self.scroll;
            let screen = ctx.content_rect();
            let edge = touch::pt(touch::EDGE_DP);
            // a card still moving is caught where it is, like a pager under the finger
            let base = if PAGER && (self.anim.is_some() || self.snap.is_some()) { self.shift } else { Vec2::ZERO };
            if PAGER {
                self.anim = None;
            }
            self.swipe = Some(Swipe {
                at: q,
                t0: now,
                top: off <= 2.0,
                bottom: off >= max - 4.0,
                axis: None,
                base,
                last: (now, q),
                vel: Vec2::ZERO,
                k: 1.0,
                hist: [(now, q); 8],
                nh: 1,
                off0: off,
                edge: q.x < screen.left() + edge || q.x > screen.right() - edge,
            });
            self.snap = None;
        }
        if self.bar_held {
            // the finger holds the progress bar (it may have slid onto the text): no swipe
            self.swipe = None;
            self.drag = Vec2::ZERO;
            return;
        }
        let Some(s) = &mut self.swipe else { return };
        let d = pos.map_or(Vec2::ZERO, |q| q - s.at);
        if let Some(q) = pos {
            if now > s.last.0 && q != s.last.1 {
                // the last moves, for the speed over the last 80 ms (one jerky frame is not a fling)
                s.hist[s.nh % 8] = (now, q);
                s.nh += 1;
                s.last = (now, q);
            }
            let newest = s.hist[(s.nh - 1) % 8];
            let oldest = (0..s.nh.min(8)).map(|j| s.hist[(s.nh - 1 - j) % 8]).take_while(|h| newest.0 - h.0 <= touch::VEL_WINDOW).last().unwrap_or(newest);
            let dt = (newest.0 - oldest.0) as f32;
            s.vel = if dt >= 0.008 { (newest.1 - oldest.1) / dt } else { Vec2::ZERO };
        }
        let (ax, ay) = (d.x.abs(), d.y.abs());
        // the axis: past the touch slop, one move at least twice the other; a diagonal
        // waits (a long one takes the larger); kept for the whole swipe
        let slop = touch::pt(touch::SLOP_DP);
        if s.axis.is_none() && ax.max(ay) > slop {
            if ax > touch::AXIS_X * ay {
                s.axis = Some(true);
            } else if ay > touch::AXIS * ax {
                s.axis = Some(false);
            } else if ax.max(ay) > 3.0 * slop {
                s.axis = Some(ax > ay);
            }
            if s.axis == Some(true) {
                if s.edge {
                    // from the screen's side edge: the system's back gesture, not a page turn
                    self.swipe = None;
                    self.drag = Vec2::ZERO;
                    return;
                }
                // the text may have scrolled a little before the axis was clear: back
                self.scroll_to = Some(s.off0);
            }
        }
        let Some(s) = &mut self.swipe else { return };
        let (axis, top, bottom, base) = (s.axis, s.top, s.bottom, s.base);
        // the next card down is fetched as soon as it can be pulled into view
        if axis == Some(false) && d.y < 0.0 && bottom && self.cur + 1 == self.seq.len() {
            self.feed_next();
        }
        // the text follows the finger: sideways always (with resistance when there is
        // nothing that way), up / down only past the end of the scrolled text
        let ix = self.seq.get(self.cur).map(|c| c.0);
        let has = |fwd: bool| ix.is_some_and(|ix| self.view.step(&self.lib, ix, fwd).is_some());
        let k = match axis {
            Some(true) if has(d.x < 0.0) => 1.0,
            Some(true) => 0.25,
            Some(false) if d.y < 0.0 && bottom => if self.cur + 1 < self.seq.len() { 1.0 } else { 0.3 },
            Some(false) if d.y > 0.0 && top => if self.cur > 0 { 1.0 } else { 0.3 },
            _ => 0.0,
        };
        self.drag = base
            + match axis {
                Some(true) => vec2(d.x * k, 0.0),
                Some(false) => vec2(0.0, d.y * k),
                None => Vec2::ZERO,
            };
        let Some(s) = &mut self.swipe else { return };
        s.k = k;
        if self.drag != Vec2::ZERO {
            ctx.request_repaint();
        }
        if !released {
            return;
        }
        let s = self.swipe.take().expect("swipe");
        let drag = std::mem::take(&mut self.drag);
        // the finger rested before it let go: no fling
        let vel = if now - s.last.0 > 0.06 { Vec2::ZERO } else { s.vel };
        // a quarter of the text's width / height (and not flung back), or a fling that way
        // from 25 dp (ViewPager); below that the card springs back
        // (sideways lighter: 15% of the width, or a fling of 500 dp/s from 16 dp)
        let commit = |dist: f32, need: f32, v: f32, fling: f32, fling_min: f32| (dist > need && v > -fling) || (dist > fling_min && v > fling);
        let (fx, fmx) = (touch::pt(touch::FLING_X_DP), touch::pt(touch::FLING_MIN_X_DP));
        let (fy, fmy) = (touch::pt(touch::FLING_DP), touch::pt(touch::FLING_MIN_DP));
        let (need_x, need_y) = (self.text_rect.width() * touch::PAGE_X, self.text_rect.height() * touch::PAGE);
        let dir = match s.axis {
            Some(true) if d.x < 0.0 && commit(ax, need_x, -vel.x, fx, fmx) => Some(Dir::Cont),
            Some(true) if d.x > 0.0 && commit(ax, need_x, vel.x, fx, fmx) => Some(Dir::Back),
            Some(false) if d.y < 0.0 && s.bottom && commit(ay, need_y, -vel.y, fy, fmy) => Some(Dir::Down),
            Some(false) if d.y > 0.0 && s.top && commit(ay, need_y, vel.y, fy, fmy) => Some(Dir::Up),
            _ => None,
        };
        if let Some(dir) = dir {
            self.go(ctx, dir, now);
        }
        // the text's own speed: the finger's, times how much of it the text followed
        let tvel = match s.axis {
            Some(true) => vec2(vel.x * s.k, 0.0),
            Some(false) => vec2(0.0, vel.y * s.k),
            None => Vec2::ZERO,
        };
        match &mut self.anim {
            Some(a) if a.t0 == now => {
                a.from = drag;
                a.vel = tvel;
            }
            _ if drag != Vec2::ZERO => self.snap = Some((drag, now)),
            _ => {}
        }
    }

    /// The pager: the card next to the current one on the side the text is pulled
    /// away from, with the key it will have once it is current.
    pub(crate) fn neighbor(&self, shift: Vec2) -> Option<(usize, usize)> {
        let ix = self.seq.get(self.cur)?.0;
        if shift.x != 0.0 {
            self.view.step(&self.lib, ix, shift.x < 0.0).map(|t| (self.cur + 1, t))
        } else if shift.y < 0.0 {
            self.seq.get(self.cur + 1).map(|&(t, _)| (self.cur + 1, t))
        } else if shift.y > 0.0 && self.cur > 0 {
            Some((self.cur - 1, self.seq[self.cur - 1].0))
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tap_tests {
    use super::Taps;
    use eframe::egui::pos2;

    fn tap(t: &mut Taps, x: f32, t0: f64, dur: f64) -> Option<eframe::egui::Pos2> {
        t.press(pos2(x, 100.0), t0);
        t.release(pos2(x, 100.0), t0 + dur)
    }

    #[test]
    fn double_tap() {
        let mut t = Taps::default();
        assert!(tap(&mut t, 100.0, 0.0, 0.08).is_none());
        assert!(tap(&mut t, 110.0, 0.25, 0.08).is_some(), "two quick taps, 10 pt apart");
        // a third tap starts over
        assert!(tap(&mut t, 110.0, 0.5, 0.08).is_none());
    }

    #[test]
    fn finger_jitter_is_still_a_tap() {
        let mut t = Taps::default();
        t.press(pos2(100.0, 100.0), 0.0);
        t.moved(pos2(108.0, 104.0)); // ~9 pt: egui's click would be lost here
        assert!(t.release(pos2(108.0, 104.0), 0.07).is_none());
        t.press(pos2(118.0, 98.0), 0.2);
        t.moved(pos2(112.0, 103.0));
        assert!(t.release(pos2(112.0, 103.0), 0.28).is_some());
    }

    #[test]
    fn not_double_taps() {
        let mut t = Taps::default();
        assert!(tap(&mut t, 100.0, 0.0, 0.08).is_none());
        assert!(tap(&mut t, 100.0, 0.6, 0.08).is_none(), "too slow");
        let mut t = Taps::default();
        assert!(tap(&mut t, 100.0, 0.0, 0.08).is_none());
        assert!(tap(&mut t, 200.0, 0.2, 0.08).is_none(), "too far apart");
        let mut t = Taps::default();
        assert!(tap(&mut t, 100.0, 0.0, 0.5).is_none(), "a long press is not a tap");
        assert!(tap(&mut t, 100.0, 0.6, 0.08).is_none());
        let mut t = Taps::default();
        t.press(pos2(100.0, 100.0), 0.0);
        t.moved(pos2(160.0, 100.0)); // a swipe
        assert!(t.release(pos2(160.0, 100.0), 0.1).is_none());
        assert!(tap(&mut t, 160.0, 0.2, 0.08).is_none());
    }
}
