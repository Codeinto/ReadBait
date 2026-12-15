//! Typing, for every part of the app: one place that knows whether the keyboard
//! belongs to a text field. While it does, the app's key shortcuts (s, z, m, x,
//! arrows, Escape…) are off, so typing in any layout never opens or closes anything.
//! A module that needs text input uses `field` (or any egui text widget): the
//! shortcuts step aside by themselves.

use eframe::egui;

/// A text field has the keyboard (it took focus in an earlier frame).
pub fn typing(ctx: &egui::Context) -> bool {
    ctx.egui_wants_keyboard_input()
}

/// One-line field. Returns its response and whether Enter was pressed in it.
pub fn field(ui: &mut egui::Ui, text: &mut String, hint: &str, width: f32) -> (egui::Response, bool) {
    let r = ui.add(egui::TextEdit::singleline(text).hint_text(hint).desired_width(width));
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    (r, enter)
}
