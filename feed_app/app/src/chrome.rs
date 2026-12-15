//! «Чистый экран» (⚙, key Z on the computer): only the card text stays. The rest
//! — progress bar, source line, counter, edge arrows, ⚙ and the buttons next to
//! it — hides, and comes back for a while:
//! * the computer: the mouse in the top tenth of the window;
//! * the phone: a tap (a short touch that does not move), or Back.
//! It fades in and out (0.15 s) and hides again 2.5 s after the last of these.
//! The phone also goes fullscreen (status and navigation bars hidden; a swipe
//! from the edge shows them for a moment), restored when the mode is off.

use eframe::egui::{Context, Id, Key, Modifiers};

const SHOW_FOR: f64 = 2.5;
const FADE: f32 = 0.15;

#[derive(Default)]
pub struct Chrome {
    pub on: bool,       // the mode
    until: f64,         // chrome shown until this time (ctx time)
    applied: Option<bool>, // fullscreen state last sent to the phone
    pub last: f32,      // visibility computed this frame (for the ⚙ drawn later)
}

impl Chrome {
    pub fn new(on: bool) -> Self {
        Chrome { on, until: 0.0, applied: None, last: 1.0 }
    }

    /// Turns the mode on or off (the chrome shows for a moment either way).
    pub fn set(&mut self, on: bool, now: f64) {
        self.on = on;
        self.until = now + SHOW_FOR;
    }

    /// Once a frame, before drawing: how visible the chrome is (0 hidden … 1 shown).
    /// `force`: something that needs the chrome is open (the settings panel).
    pub fn alpha(&mut self, ctx: &Context, now: f64, force: bool) -> f32 {
        self.fullscreen(self.on);
        if !self.on {
            self.last = 1.0;
            return 1.0;
        }
        let reveal = ctx.input(|i| {
            let h = i.content_rect().height();
            let top = i.pointer.hover_pos().is_some_and(|q| q.y < i.content_rect().top() + h * 0.1);
            let tap = i.pointer.primary_clicked(); // pressed and released, no drag
            (top && !cfg!(target_os = "android")) || (tap && cfg!(target_os = "android"))
        });
        // Back (Android) / Esc first brings the chrome back, while it is hidden
        if now >= self.until && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape) || i.consume_key(Modifiers::NONE, Key::BrowserBack)) {
            self.until = now + SHOW_FOR;
        }
        if reveal || force {
            self.until = now + SHOW_FOR;
        }
        let shown = now < self.until;
        if shown {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((self.until - now).max(0.0) + 0.01));
        }
        self.last = ctx.animate_bool_with_time(Id::unique("rb_chrome"), shown, FADE);
        self.last
    }

    fn fullscreen(&mut self, on: bool) {
        if self.applied == Some(on) {
            return;
        }
        self.applied = Some(on);
        #[cfg(target_os = "android")]
        crate::android::immersive(on);
    }
}
