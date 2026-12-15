//! Footnotes: a tap on a footnote's number in the card text shows the note.
//!
//! The numbers are the references `[^id]` that md.rs draws small; the notes'
//! texts are the source's notes list (rb_cards notes.rs: ranges of text.md).
//! The popup fades in under the number (above it when it does not fit) and
//! closes on a press elsewhere, the wheel, Esc / Back or another card.

use crate::core_ui::{Bind, Cx, Flow, Input, Module, Trigger};
use crate::{ACC, FG, MUTE, fonts, md, tr};
use eframe::egui::{self, Color32, CornerRadius, Id, Key, Rect, Stroke, pos2, vec2};

const POP_IN: f32 = 0.16;

struct Pop {
    label: String, // the number as shown
    text: String,
    at: Rect,
    ix: usize,
    t0: f64,
}

pub(crate) struct Notes {
    open: Option<Pop>,
    rect: Rect,
}

/// `¹²` → `12`.
fn plain(label: &str) -> String {
    label.chars().map(|c| match c {
        '⁰' => '0',
        '¹' => '1',
        '²' => '2',
        '³' => '3',
        '⁴'..='⁹' => char::from(b'4' + (c as u32 - '⁴' as u32) as u8),
        c => c,
    }).collect()
}

/// The text of the note that number `label` stands for in card `ix`.
fn note_text(cx: &mut Cx, ix: usize, label: &str) -> Option<String> {
    let id = {
        let body = &cx.body(ix).0;
        md::note_refs(body).into_iter().find(|r| r.2 == label).map(|r| r.1.to_owned())?
    };
    let f = &cx.lib().feed;
    let src = f.sources.get(f.cards.get(ix)?.s)?;
    let n = src.notes.iter().find(|n| n.id == id)?;
    let text = crate::store::text(&src.text_file);
    let t = text.get(n.start..n.end)?;
    // a plain paragraph: emphasis marks off, lines joined
    Some(t.replace(['*', '_'], "").split_whitespace().collect::<Vec<_>>().join(" "))
}

impl Default for Notes {
    fn default() -> Self {
        Notes { open: None, rect: Rect::NOTHING }
    }
}

impl Notes {
    fn draw(&mut self, ctx: &egui::Context, full: Rect, now: f64, fam: &fonts::Fam) {
        let Some(d) = &self.open else { return };
        let alpha = (((now - d.t0) as f32) / POP_IN).min(1.0);
        let e = 1.0 - (1.0 - alpha).powi(3);
        if alpha < 1.0 {
            ctx.request_repaint();
        }
        let w = 460.0_f32.min(full.width() - 24.0);
        let h = self.rect.height();
        let below = d.at.bottom() + 10.0;
        let fits_below = h == 0.0 || below + h < full.bottom() - 12.0;
        let y = if fits_below { below } else { (d.at.top() - 10.0 - h).max(full.top() + 8.0) };
        let x = (d.at.center().x - 40.0).clamp(full.left() + 12.0, full.right() - 12.0 - w);
        let pos = pos2(x, y + (1.0 - e) * if fits_below { -6.0 } else { 6.0 });

        let lp = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("rb_note_ref")));
        lp.rect_filled(d.at.expand2(vec2(3.0, 1.0)), 4.0, ACC.gamma_multiply(0.22 * e));

        let (serif, sans) = (fam.serif.clone(), fam.sans.clone());
        let area = egui::Area::new(Id::unique("rb_note"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .show(ctx, |ui| {
                ui.multiply_opacity(e);
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x1b, 0x23, 0x20))
                    .stroke(Stroke::new(1.0, ACC.gamma_multiply(0.35)))
                    .corner_radius(CornerRadius::same(10))
                    .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(110) })
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_max_width(w - 32.0);
                        ui.label(egui::RichText::new(trf!("Сноска {}", "Note {}", plain(&d.label))).size(12.0).family(sans).color(MUTE));
                        ui.add_space(4.0);
                        egui::ScrollArea::vertical().max_height(full.height() * 0.45).show(ui, |ui| {
                            ui.add(egui::Label::new(egui::RichText::new(&d.text).size(16.5).family(serif).color(FG)).wrap());
                        });
                    });
            });
        self.rect = area.response.rect;
    }
}

/// Its place among the modules: before the word popup, which would take the tap otherwise.
pub(crate) const ORDER: u32 = 5;

pub(crate) fn new() -> Box<dyn crate::core_ui::Module> {
    Box::new(Notes::default())
}

impl Module for Notes {
    fn id(&self) -> &'static str {
        "notes"
    }

    fn any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn bindings(&self) -> Vec<Bind> {
        vec![Bind { action: "notes.show", input: Input::WordTap }]
    }

    /// A tap on a footnote's number: the note. Any other word goes on.
    fn action(&mut self, cx: &mut Cx, _action: &str, t: &Trigger) -> Flow {
        let Trigger::Word { word, at, ix } = t else { return Flow::Pass };
        if word.is_empty() || !word.chars().all(md::is_sup) {
            return Flow::Pass;
        }
        match note_text(cx, *ix, word) {
            Some(text) => {
                cx.log("note", word);
                self.rect = Rect::NOTHING;
                self.open = Some(Pop { label: word.clone(), text, at: *at, ix: *ix, t0: cx.now });
            }
            None => cx.toast(tr("Текста этой сноски в книге нет", "This note's text is not in the book")),
        }
        Flow::Eat
    }

    fn pointer(&mut self, cx: &mut Cx) -> Flow {
        let (pressed, at) = cx.ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.interact_pos()));
        let wheel = cx.ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::MouseWheel { .. })));
        if self.open.is_some() && ((pressed && at.is_some_and(|q| !self.rect.contains(q))) || wheel) {
            self.open = None;
            self.rect = Rect::NOTHING;
        }
        Flow::Pass
    }

    fn keys(&mut self, cx: &mut Cx, feed: bool) {
        if feed && self.open.is_some() && (cx.key(Key::Escape) || cx.key(Key::BrowserBack)) {
            self.open = None;
            self.rect = Rect::NOTHING;
        }
    }

    fn overlay(&mut self, cx: &mut Cx) {
        if self.open.as_ref().is_some_and(|d| Some(d.ix) != cx.cur()) {
            self.open = None;
            self.rect = Rect::NOTHING;
        }
        let (full, now) = (cx.full(), cx.now);
        self.draw(&cx.ctx, full, now, cx.fam());
        if self.open.is_some() && self.rect != Rect::NOTHING {
            cx.claim(self.rect);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn plain_numbers() {
        assert_eq!(super::plain("¹²⁰⁴⁹"), "12049");
    }
}
