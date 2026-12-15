//! What is drawn over the text: buttons, the note editor, menus, the hold ring.
#![allow(unused_imports)]
use crate::*;
use super::*;
impl App {

    /// Left of ⚙: the modules' buttons for the current card.
    pub(crate) fn draw_top_buttons(&mut self, ctx: &egui::Context, gear: Rect) {
        if self.seq.get(self.cur).is_none() || self.settings {
            return;
        }
        let font = FontId::new(13.0, self.fam.sans.clone());
        // the modules' buttons (the core has none of its own)
        let mut theirs: Vec<(usize, TopButton)> = Vec::new();
        self.each(ctx, |m, cx| {
            let mut v = Vec::new();
            m.top_buttons(cx, &mut v);
            theirs.extend(v.into_iter().map(|b| (cx.me, b)));
            Flow::Pass
        });
        let mut x = gear.left() - 6.0;
        let mut area = gear;
        let btn_h = if phone_ui() { 48.0 } else { 32.0 };
        let mut button = |ctx: &egui::Context, id: &str, icon: Icon, text: String, col: Color32, tip: &str| {
            let w = btn_h + if text.is_empty() { 0.0 } else { 16.0 };
            x -= w;
            let r = Rect::from_min_size(pos2(x, gear.center().y - btn_h * 0.5), vec2(w, btn_h));
            x -= 4.0;
            area = area.union(r);
            egui::Area::new(Id::unique(id))
                .fixed_pos(r.min)
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    if phone_ui() {
                        ui.spacing_mut().interact_size.y = btn_h;
                    }
                    icon_button(ui, icon, &text, font.clone(), col).on_hover_text(tip)
                })
                .inner
        };
        for (mi, b) in theirs {
            let resp = button(ctx, b.id, b.icon, b.text, b.color, b.tip);
            if resp.clicked() || resp.long_touched() || resp.secondary_clicked() {
                self.one(ctx, mi, |m, cx| m.top_clicked(cx, b.id, &resp));
            }
        }
        self.gear_rect = area; // taps and holds there are not for the text
    }

    /// PlayStation-style ring around the cursor while holding, a burst when it closed.
    pub(crate) fn draw_ring(&mut self, ctx: &egui::Context, now: f64) {
        let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("hold-ring")));
        // the phone: no ring over a word (that press selects it)
        // (a module draws the spinning ring while its work after the press goes on)
        if let Some(pr) = self.press.as_ref().filter(|p| p.word == Some(None) && p.taken.is_some()) {
            let age = now - pr.t0;
            let c = ctx.input(|i| i.pointer.hover_pos()).unwrap_or(pr.at);
            let show = ((age - 0.1) / 0.12).clamp(0.0, 1.0) as f32;
            let k = (age / HOLD).min(1.0) as f32;
            hold_ring(&p, c, show, -std::f32::consts::FRAC_PI_2, std::f32::consts::TAU * k);
        }
        if let Some((c, t0)) = self.ring_done {
            let k = ((now - t0) / 0.3) as f32;
            if k >= 1.0 {
                self.ring_done = None;
            } else {
                p.circle_stroke(c, RING_R + 12.0 * k, Stroke::new(3.5 * (1.0 - k), ACC.gamma_multiply(1.0 - k)));
                ctx.request_repaint();
            }
        }
    }


    /// «Копировать» above the selection (below it when there is no room above).
    pub(crate) fn draw_copy_btn(&mut self, ctx: &egui::Context, full: Rect) {
        self.copy_rect = Rect::NOTHING;
        let Some(out) = ctx.data(|d| d.get_temp::<md::SelOut>(Id::unique(md::SEL_OUT))) else { return };
        let font = FontId::new(15.0, self.fam.sans.clone());
        // «Копировать» | «Маркер», over the selection (below it when there is no room above)
        // «Копировать», then the modules' actions («Маркер»)
        let mut acts: Vec<(&str, Color32, Option<(usize, u8)>)> = vec![(tr("Копировать", "Copy"), CARD, None)];
        for (mi, m) in self.modules.iter().enumerate() {
            let mut v = Vec::new();
            m.sel_actions(&mut v);
            acts.extend(v.into_iter().map(|a| (a.label, a.fill, Some((mi, a.k)))));
        }
        let gs: Vec<_> = acts.iter().map(|(t, _, _)| ctx.fonts_mut(|f| f.layout_no_wrap((*t).into(), font.clone(), FG))).collect();
        let sizes: Vec<Vec2> = gs.iter().map(|g| g.size() + vec2(32.0, 18.0)).collect();
        let total = vec2(sizes.iter().map(|s| s.x).sum::<f32>() + 8.0, sizes[0].y);
        let above = out.rect.top() - total.y - 14.0;
        let y = if above > full.top() + 40.0 { above } else { (out.rect.bottom() + 30.0).min(full.bottom() - total.y) };
        let x = (out.rect.center().x - total.x / 2.0).clamp(full.left() + 8.0, full.right() - total.x - 8.0);
        let r = Rect::from_min_size(pos2(x, y), total);
        self.copy_rect = r.expand(6.0);
        let clicked = egui::Area::new(Id::unique("copy-btn"))
            .fixed_pos(r.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let fills: Vec<Color32> = acts.iter().map(|a| a.1).collect();
                ui.horizontal(|ui| {
                    let mut hit = None;
                    for (k, g) in gs.into_iter().enumerate() {
                        let (r, resp) = ui.allocate_exact_size(sizes[k], Sense::click());
                        let fill = fills[k];
                        ui.painter().rect(r, 10.0, fill, Stroke::new(1.0, ACC), StrokeKind::Inside);
                        ui.painter().galley(r.min + vec2(16.0, 9.0), g, FG);
                        if resp.clicked() {
                            hit = Some(k);
                        }
                    }
                    hit
                })
                .inner
            })
            .inner;
        match clicked {
            Some(0) => {
                #[cfg(target_os = "android")]
                android::copy_text(&out.text);
                #[cfg(not(target_os = "android"))]
                ctx.copy_text(out.text.clone());
                self.clear_sel(ctx);
                self.toast(ctx, tr("Скопировано", "Copied").into());
            }
            Some(k) => {
                if let Some((mi, a)) = acts[k].2 {
                    self.clear_sel(ctx);
                    self.one(ctx, mi, |m, cx| m.sel_action(cx, a, &out.text));
                }
            }
            None => {}
        }
    }

    /// The bar's long-press menu: what was seen in this chapter or source counts as unseen again.
    pub(crate) fn draw_reset_menu(&mut self, ctx: &egui::Context) {
        let Some((first, last, name, at)) = self.reset_menu.clone() else {
            self.reset_rect = Rect::NOTHING;
            return;
        };
        // a press outside (the menu as drawn last frame) closes it
        if let Some(q) = ctx.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None })
            && self.reset_rect != Rect::NOTHING
            && !self.reset_rect.contains(q)
        {
            self.reset_menu = None;
            self.reset_rect = Rect::NOTHING;
            return;
        }
        let full = ctx.content_rect();
        let mut act = None;
        let r = egui::Area::new(Id::unique("reset-menu"))
            .fixed_pos(pos2((at.x - 150.0).clamp(full.left() + 8.0, (full.right() - 316.0).max(full.left() + 8.0)), at.y + 24.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::new().fill(CARD).stroke(Stroke::new(1.0, ACC)).corner_radius(CornerRadius::same(10)).inner_margin(egui::Margin::same(12)).show(ui, |ui| {
                    ui.set_max_width(300.0_f32.min(full.width() - 40.0));
                    ui.label(egui::RichText::new(tr("Сбросить просмотренное", "Reset what was seen")).font(FontId::new(14.0, self.fam.sans_bold.clone())).color(FG));
                    ui.label(egui::RichText::new(tr("Сброшенное лента снова считает непрочитанным; закладки и маркеры не трогаются", "The feed counts it as unread again; bookmarks and highlights stay")).size(12.0).color(MUTE));
                    if ui.button(egui::RichText::new(trf!("в главе «{name}»", "in the chapter “{name}”")).size(14.0)).clicked() {
                        act = Some(false);
                    }
                    if ui.button(egui::RichText::new(tr("во всём источнике", "in the whole source")).size(14.0)).clicked() {
                        act = Some(true);
                    }
                    if ui.button(egui::RichText::new(tr("Отмена", "Cancel")).size(14.0)).clicked() {
                        self.reset_menu = None;
                    }
                });
            })
            .response
            .rect;
        self.reset_rect = r;
        let Some(all) = act else { return };
        self.reset_menu = None;
        let f = &self.lib.feed;
        let s = f.cards[first].s;
        let (a, b) = if all { (0, usize::MAX) } else { (f.cards[first].start, f.cards[last].end) };
        self.ann.clear_seen(&self.lib, s, a, b);
        for (i, c) in self.lib.feed.cards.iter().enumerate() {
            if c.s == s && a <= c.start && c.end <= b {
                self.used[i] = false;
            }
        }
        self.toast(ctx, if all { tr("Источник снова непрочитан", "The source is unread again") } else { tr("Глава снова непрочитана", "The chapter is unread again") }.into());
    }
}
