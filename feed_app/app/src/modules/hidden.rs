//! «Скрытое»: a second tab with the cards the filter hides, by junk score,
//! so nothing is lost. The main feed is put aside while the tab is open and
//! comes back where it was (the core's tab: `cx.open_tab`). Key `x` (or the
//! button in ⚙ / on the tab's bar) switches, Esc returns to the feed.

use crate::tr;
use crate::core_ui::{Bind, Cx, Flow, Input, Module, Slot, TabSpec, Trigger};
use crate::{ACC, CARD, FG, LINE, MUTE, filter, fmt_num, nav_row, section_card};
use eframe::egui::{self, Align2, CornerRadius, FontId, Id, Key, Stroke, vec2};

#[derive(Default)]
pub(crate) struct Hidden {
    open: bool, // the core's tab is ours
}

impl Hidden {
    fn is_open(&self, cx: &Cx) -> bool {
        self.open && cx.tab().is_some()
    }

    fn toggle(&mut self, cx: &mut Cx) {
        if self.is_open(cx) {
            self.open = false;
            return cx.close_tab();
        }
        // most junk-like first, so the strictness edge is at the end of the list
        let cards = &cx.lib().feed.cards;
        let hidden = &cx.view().hidden;
        let mut list: Vec<usize> = (0..cards.len()).filter(|&i| hidden[i]).collect();
        list.sort_by(|&a, &b| cards[b].jn.total_cmp(&cards[a].jn));
        if list.is_empty() {
            return cx.toast(tr("Фильтр ничего не скрывает", "The filter hides nothing"));
        }
        let n = list.len();
        cx.open_tab(TabSpec { note: Some(tr("открыто скрытое", "hidden cards open")), ..TabSpec::of(list) }, "hidden");
        self.open = true;
        cx.toast(trf!("Скрытое: {n} карточек", "Hidden: {n} cards"));
    }
}

/// Its place among the modules (lower is asked first; see modules/mod.rs).
pub(crate) const ORDER: u32 = 50;

pub(crate) fn new() -> Box<dyn crate::core_ui::Module> {
    Box::new(Hidden::default())
}

impl Module for Hidden {
    fn id(&self) -> &'static str {
        "hidden"
    }

    fn any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    /// `x` switches tabs.
    fn bindings(&self) -> Vec<Bind> {
        vec![Bind { action: "hidden.toggle", input: Input::Key(Key::X, egui::Modifiers::NONE) }]
    }

    fn action(&mut self, cx: &mut Cx, _action: &str, _t: &Trigger) -> Flow {
        self.toggle(cx);
        Flow::Eat
    }

    /// Esc leaves the hidden tab (not while ⚙ is open).
    fn keys(&mut self, cx: &mut Cx, feed: bool) {
        if feed {
            return;
        }
        if self.is_open(cx) && !cx.settings_open() && cx.key(Key::Escape) {
            self.open = false;
            cx.close_tab();
        }
    }

    /// ⚙ → Фильтр: the way into «Скрытое» and back.
    fn settings(&mut self, cx: &mut Cx, ui: &mut egui::Ui, at: Slot) {
        if at != Slot::Filter {
            return;
        }
        let hidden_n = cx.lib().feed.cards.len() - cx.view().shown();
        let open = self.is_open(cx);
        let sans = cx.fam().sans.clone();
        let (title, val, acc) = if open {
            (tr("Вернуться к ленте", "Back to the feed"), "x".to_owned(), true)
        } else {
            (tr("Смотреть скрытое", "See hidden cards"), format!("{} (x)", fmt_num(hidden_n)), hidden_n > 0)
        };
        let mut hit = false;
        section_card(ui, |ui| {
            if nav_row(ui, &sans, title, &val, acc, hidden_n > 0 || open).clicked() {
                hit = true;
            }
        });
        if hit {
            self.toggle(cx);
            cx.close_settings();
        }
    }

    /// Bar on top of the hidden tab: position, why the card is hidden, way back.
    fn overlay(&mut self, cx: &mut Cx) {
        if !self.is_open(cx) {
            return;
        }
        let (Some(ix), Some(order)) = (cx.cur(), cx.tab()) else { return };
        let card = &cx.lib().feed.cards[ix];
        let pos = order.iter().position(|&i| i == ix).map_or(String::new(), |k| trf!("{} из {}", "{} of {}", k + 1, order.len()));
        let mut why = filter::names(cx.lib(), card.t).join(", ");
        if let Some(w) = &card.why {
            why = format!("{why} ({w})");
        }
        if why.is_empty() {
            why = tr("строгость", "strictness").into(); // hidden by the score alone
        }
        why = trf!("{why} · оценка {:.2}", "{why} · score {:.2}", card.jn);
        let (sans, bold) = (cx.fam().sans.clone(), cx.fam().sans_bold.clone());
        let mut back = false;
        let r = egui::Area::new(Id::unique("hidden-bar"))
            .anchor(Align2::CENTER_TOP, vec2(0.0, 22.0))
            .order(egui::Order::Foreground)
            .show(&cx.ctx, |ui| {
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, ACC.gamma_multiply(0.6)))
                    .corner_radius(CornerRadius::same(99))
                    .inner_margin(egui::Margin::symmetric(14, 5))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let f = |s: f32| FontId::new(s, sans.clone());
                            ui.label(egui::RichText::new(tr("СКРЫТОЕ", "HIDDEN")).font(FontId::new(11.5, bold.clone())).color(ACC).extra_letter_spacing(1.0));
                            ui.label(egui::RichText::new(pos).font(f(12.5)).color(MUTE));
                            ui.label(egui::RichText::new(why).font(f(12.5)).color(FG));
                            ui.add_space(4.0);
                            let b = egui::Button::new(egui::RichText::new(tr("‹ к ленте", "‹ to the feed")).font(f(12.5)).color(FG))
                                .fill(LINE)
                                .corner_radius(CornerRadius::same(99));
                            back = ui.add(b).on_hover_text(tr("x или Esc", "x or Esc")).clicked();
                        });
                    });
            })
            .response
            .rect;
        cx.claim(r);
        if back {
            self.open = false;
            cx.close_tab();
        }
    }
}
