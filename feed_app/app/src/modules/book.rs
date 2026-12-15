//! «Книга»: reading one book (source) in order, as a module.
//!
//! - The cover top left of the feed (the core's box left of the source line,
//!   `Module::head`) opens the book's menu: its progress, «Книга» / «В ленту»,
//!   the other modules' items for the book (`Cx::source_menu`) and its table of
//!   contents (or jump marks for a book without headings).
//! - «Книга» opens a tab of the book's cards in order (`TabSpec::once`), at the
//!   reader's place in it; on top a «← Лента» bar (on the phone the text makes
//!   room for it: `TabSpec::inset`). Esc / Back leaves the menu, then the book.
//! - Other modules open a book with the message `book.open` {"source": s}.

use crate::core_ui::{Cx, Event, MenuAction, Module, TabSpec};
use crate::*;
use eframe::egui::{self, Align2, Color32, CornerRadius, FontId, Id, Key, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

/// The bus message that opens a book: payload {"source": source index}.
pub(crate) const OPEN: &str = "book.open";

#[derive(Default)]
pub(crate) struct Book {
    /// the source whose menu is open
    pub(crate) menu: Option<usize>,
    /// the source read in this module's tab (while that tab is open)
    reading: Option<usize>,
}

impl Book {
    /// The book being read, while this module's tab is open.
    fn reading(&self, cx: &Cx) -> Option<usize> {
        if cx.tab_mine() { self.reading } else { None }
    }

    /// Opens source `s`'s cards in order (the filter's shown ones, else all), at
    /// the reader's place in it.
    fn open(&mut self, cx: &mut Cx, s: usize) {
        let Some(src) = cx.lib().feed.sources.get(s) else { return };
        let title = src.title.clone();
        let cards = &cx.lib().feed.cards;
        let hidden = &cx.view().hidden;
        let mut order: Vec<(usize, usize)> = cards.iter().enumerate().filter(|&(i, c)| c.s == s && !hidden[i]).map(|(i, c)| (c.pos, i)).collect();
        if order.is_empty() {
            order = cards.iter().enumerate().filter(|&(_, c)| c.s == s).map(|(i, c)| (c.pos, i)).collect();
        }
        order.sort_by_key(|&(pos, _)| pos);
        let order: Vec<usize> = order.into_iter().map(|(_, i)| i).collect();
        if order.is_empty() {
            return cx.toast(tr("В этой книге нет карточек", "This book has no cards"));
        }
        if cx.tab().is_some() {
            cx.close_tab(); // before the place is looked up: closing shows the main feed's card
        }
        // resume from the saved place in this book (if any)
        let off = cx.ann().0.place_of(s);
        let start = off.and_then(|off| cx.card_near(s, off)).and_then(|target| order.iter().position(|&i| i == target)).unwrap_or(0);
        cx.open_tab(TabSpec { order, start, once: true, inset: 50.0, note: None }, "book");
        self.reading = Some(s);
        self.menu = None;
        cx.page_main();
        cx.toast(title);
    }

    /// Top pill when reading a single book sequentially: shows «← Лента» to return to the main feed.
    fn draw_bar(&mut self, cx: &mut Cx, ca: f32) {
        let ctx = &cx.ctx.clone();
        let Some(book_s) = self.reading(cx) else { return };
        if cx.settings_open() || ca < 0.05 {
            return;
        }
        let Some(src) = cx.lib().feed.sources.get(book_s) else { return };
        let title_short: String = src.title.chars().take(24).collect();
        let (sans, bold) = (cx.fam().sans.clone(), cx.fam().sans_bold.clone());
        let (pc, pn) = cx.tab_pos().unwrap_or((0, 0));
        let pos_str = format!("{} / {}", pc + 1, pn);
        let phone = phone_ui();
        let mut back = false;
        let anchor_y = if phone { 76.0 } else { 22.0 };
        let pad_x = if phone { 16 } else { 10 };
        let pad_y = if phone { 8 } else { 4 };
        let f_sz = if phone { 17.5 } else { 12.5 };
        let area = egui::Area::new(Id::unique("book-tab-bar"))
            .anchor(Align2::CENTER_TOP, vec2(0.0, anchor_y))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.multiply_opacity(ca);
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, ACC.gamma_multiply(0.6)))
                    .corner_radius(CornerRadius::same(5))
                    .inner_margin(egui::Margin::symmetric(pad_x, pad_y))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            let (br, btn) = ui.allocate_exact_size(vec2(16.0, f_sz + 4.0), Sense::click());
                            draw_icon(ui.painter(), br.center(), Icon::Back, ACC, if phone { 0.85 } else { 0.72 });
                            let lbl_btn = ui.add(
                                egui::Button::new(egui::RichText::new(tr("Лента", "Feed")).font(FontId::new(f_sz, bold.clone())).color(ACC))
                                    .fill(Color32::TRANSPARENT)
                                    .stroke(Stroke::NONE),
                            );
                            if btn.union(lbl_btn).on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(tr("Вернуться в общую ленту (Esc)", "Back to the main feed (Esc)")).clicked() {
                                back = true;
                            }
                            if !phone {
                                ui.label(egui::RichText::new("·").size(12.0).color(MUTE));
                                ui.label(egui::RichText::new(&title_short).font(FontId::new(12.5, sans.clone())).color(FG));
                            }
                            ui.label(egui::RichText::new("·").size(f_sz - 0.5).color(MUTE));
                            ui.label(egui::RichText::new(&pos_str).font(FontId::new(f_sz - 0.5, sans.clone())).color(MUTE));
                        });
                    });
            });
        cx.claim(area.response.rect);
        if back {
            cx.close_tab();
        }
    }

    /// Book menu opened by clicking the top-left cover avatar: book info, quick actions,
    /// and the book's table of contents (chapters extracted from the book).
    fn draw_menu(&mut self, cx: &mut Cx) {
        let ctx = &cx.ctx.clone();
        let Some(s) = self.menu else {
            ctx.animate_bool_with_time(Id::unique("book-menu-slide"), false, 0.0);
            return;
        };
        if cx.settings_open() || s >= cx.lib().feed.sources.len() {
            ctx.animate_bool_with_time(Id::unique("book-menu-slide"), false, 0.0);
            self.menu = None;
            return;
        }

        let full = ctx.content_rect();
        let slide = ctx.animate_bool_with_time(Id::unique("book-menu-slide"), true, 0.18);
        let ease = 1.0 - (1.0 - slide).powi(3);
        let (sans, bold) = (cx.fam().sans.clone(), cx.fam().sans_bold.clone());
        let title = cx.lib().feed.sources[s].title.clone();
        let in_this_book = self.reading(cx) == Some(s);
        // the other modules' items, after its own «Книга» / «В ленту»
        let acts: Vec<(usize, MenuAction)> = cx.source_menu(s);

        let seen = cx.seen_positions(s);
        let total_cards = seen.len();
        let seen_count = seen.iter().filter(|&&x| x).count();
        let pct = if total_cards > 0 { (seen_count * 100 + total_cards / 2) / total_cards } else { 0 };
        let cur_pos = cx.cur().map(|ix| &cx.lib().feed.cards[ix]).filter(|c| c.s == s).map(|c| c.pos);
        // the book's cards (for a book without headings: jump marks)
        let src_cards: Vec<usize> = cx.lib().feed.cards.iter().enumerate().filter(|(_, c)| c.s == s).map(|(i, _)| i).collect();

        let chapters = crate::progress::chapters_of(s);
        let has_real_chapters = chapters.len() > 1 || chapters.first().is_some_and(|c| !c.name.is_empty());

        let w = if phone_ui() {
            (full.width() * 0.75).round()
        } else {
            (full.width() * 0.75).clamp(320.0, 460.0)
        };
        let drawer_x = full.left() - w * (1.0 - ease);
        let drawer_rect = Rect::from_min_size(pos2(drawer_x, full.top()), vec2(w, full.height()));

        let mut close_menu = ctx.input(|i| i.key_pressed(Key::Escape));

        // Dimmed scrim covering the screen behind the 75% left drawer; tap on right 25% closes it
        egui::Area::new(Id::unique("book-menu-scrim"))
            .fixed_pos(full.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (bg_r, bg_resp) = ui.allocate_exact_size(full.size(), Sense::click());
                ui.painter().rect_filled(bg_r, 0.0, Color32::from_black_alpha((165.0 * ease) as u8));
                if bg_resp.clicked() {
                    close_menu = true;
                }
            });

        let mut jump_to: Option<usize> = None;
        let mut toggle_book_tab = false;
        let mut picked: Option<(usize, &'static str)> = None;

        let pad_x = if phone_ui() { k(12.0) } else { 14.0 };
        let pad_top = if phone_ui() { k(32.0) } else { 14.0 };
        let pad_bot = if phone_ui() { k(16.0) } else { 12.0 };

        let area = egui::Area::new(Id::unique("book-menu"))
            .fixed_pos(drawer_rect.min)
            .order(egui::Order::Tooltip)
            .show(ctx, |ui| {
                if phone_ui() {
                    phone_widgets(ui);
                }
                let fr = egui::Frame::new()
                    .fill(BG)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::ZERO)
                    .inner_margin(egui::Margin {
                        left: pad_x.round() as i8,
                        right: pad_x.round() as i8,
                        top: pad_top.round() as i8,
                        bottom: pad_bot.round() as i8,
                    })
                    .show(ui, |ui| {
                        let inner_w = (w - pad_x * 2.0).max(120.0);
                        let inner_h = (full.height() - pad_top - pad_bot).max(200.0);
                        ui.set_width(inner_w);
                        ui.set_min_height(inner_h);
                        ui.set_max_height(inner_h);

                        // Compact header: small cover + 2-line title + close ✕ + thin progress rule
                        ui.horizontal_top(|ui| {
                            let cov_sz = vec2(k(34.0), k(48.0));
                            let (cov_r, _) = ui.allocate_exact_size(cov_sz, Sense::hover());
                            cx.draw_source_art(ui.painter(), cov_r, s, 0.0, true);
                            ui.add_space(k(8.0));
                            let close_w = k(30.0);
                            let mid_w = (inner_w - cov_sz.x - close_w - k(16.0)).max(60.0);
                            ui.vertical(|ui| {
                                ui.set_width(mid_w);
                                let mut tjob = egui::text::LayoutJob::single_section(
                                    title.clone(),
                                    egui::TextFormat::simple(FontId::new(fs(13.5), bold.clone()), FG),
                                );
                                tjob.wrap = egui::text::TextWrapping {
                                    max_width: mid_w,
                                    max_rows: 2,
                                    break_anywhere: false,
                                    overflow_character: Some('…'),
                                };
                                ui.add(egui::Label::new(tjob));
                                ui.add_space(k(2.0));
                                ui.label(
                                    egui::RichText::new(format!("{pct}% · {seen_count}/{}", fmt_num(total_cards)))
                                        .font(FontId::new(fs(11.0), sans.clone()))
                                        .color(MUTE),
                                );
                                ui.add_space(k(3.0));
                                let (pb, _) = ui.allocate_exact_size(vec2(mid_w, 2.0), Sense::hover());
                                ui.painter().rect_filled(pb, 0.0, LINE);
                                if total_cards > 0 {
                                    let fill_w = pb.width() * (seen_count as f32 / total_cards as f32).clamp(0.0, 1.0);
                                    if fill_w > 0.5 {
                                        ui.painter().rect_filled(Rect::from_min_size(pb.min, vec2(fill_w, pb.height())), 0.0, ACC);
                                    }
                                }
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                                if icon_button(ui, Icon::Close, "", FontId::new(fs(13.0), sans.clone()), MUTE).clicked() {
                                    close_menu = true;
                                }
                            });
                        });

                        ui.add_space(k(6.0));
                        // Single compact action strip (equal slots separated by │ — never wraps into multiple tall rows)
                        let act_h = if phone_ui() { 34.0 * dp() } else { 26.0 };
                        let (act_r, _) = ui.allocate_exact_size(vec2(inner_w, act_h), Sense::hover());
                        let p = ui.painter();
                        p.line_segment([pos2(act_r.left(), act_r.top()), pos2(act_r.right(), act_r.top())], Stroke::new(1.0, LINE));
                        p.line_segment([pos2(act_r.left(), act_r.bottom()), pos2(act_r.right(), act_r.bottom())], Stroke::new(1.0, LINE));
                        let lbl0 = if in_this_book { tr("В ленту", "To the feed") } else { tr("Книга", "Book") };
                        let mut slots: Vec<(&str, bool, Option<Icon>)> = vec![(lbl0, true, if in_this_book { Some(Icon::Back) } else { None })];
                        slots.extend(acts.iter().map(|(_, a)| (a.label.as_str(), false, a.icon)));
                        let sw = act_r.width() / slots.len() as f32;
                        for (idx, &(lbl, primary, ic)) in slots.iter().enumerate() {
                            let sr = Rect::from_min_size(pos2(act_r.left() + idx as f32 * sw, act_r.top()), vec2(sw, act_r.height()));
                            let resp = ui.interact(sr, Id::unique(("bm-act", idx)), Sense::click());
                            if idx > 0 {
                                p.line_segment([pos2(sr.left(), sr.top() + k(6.0)), pos2(sr.left(), sr.bottom() - k(6.0))], Stroke::new(1.0, LINE));
                            }
                            if resp.hovered() || resp.is_pointer_button_down_on() {
                                p.rect_filled(sr, 0.0, Color32::from_white_alpha(14));
                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let col = if primary { ACC } else { FG.gamma_multiply(0.88) };
                            let fnt = FontId::new(fs(11.5), if primary { bold.clone() } else { sans.clone() });
                            let icon_w = if ic.is_some() { k(13.0) } else { 0.0 };
                            let g = p.layout_job(one_line(lbl, fnt, col, (sr.width() - icon_w - k(8.0)).max(24.0)));
                            let tot_w = icon_w + g.size().x;
                            let mut x = sr.center().x - tot_w * 0.5;
                            if let Some(icon) = ic {
                                draw_icon(p, pos2(x + k(4.0), sr.center().y), icon, col, 0.62 * k(1.0));
                                x += icon_w;
                            }
                            p.galley(pos2(x, sr.center().y - g.size().y * 0.5), g, col);
                            if resp.clicked() {
                                match idx {
                                    0 => toggle_book_tab = true,
                                    i => picked = Some((acts[i - 1].0, acts[i - 1].1.id)),
                                }
                            }
                        }

                        ui.add_space(k(6.0));

                        // Table of contents from the book's chapters
                        let toc_hdr = if has_real_chapters {
                            trf!("ОГЛАВЛЕНИЕ ({})", "CONTENTS ({})", chapters.len())
                        } else {
                            tr("НАВИГАЦИЯ ПО КНИГЕ", "BOOK NAVIGATION").into()
                        };
                        section_label(ui, &toc_hdr, &sans);
                        ui.add_space(k(2.0));

                        let list_h = ui.available_height().max(k(140.0));
                        egui::ScrollArea::vertical()
                            .id_salt(("book-menu-toc", s, phone_ui()))
                            .max_height(list_h)
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = k(2.0);
                                if has_real_chapters {
                                    for (idx, ch) in chapters.iter().enumerate() {
                                        let is_cur = cur_pos.is_some_and(|p| p >= ch.start_pos && p < ch.start_pos + ch.len.max(1));
                                        let ch_seen = seen
                                            .get(ch.start_pos..(ch.start_pos + ch.len).min(seen.len()))
                                            .map_or(0, |sl| sl.iter().filter(|&&b| b).count());
                                        let ch_pct = if ch.len > 0 { (ch_seen * 100) / ch.len } else { 0 };
                                        let row_h = if phone_ui() { 48.0 * dp() } else { 34.0 };
                                        let (rr, resp) = ui.allocate_exact_size(vec2(ui.available_width(), row_h), Sense::click());
                                        if resp.hovered() {
                                            ui.painter().rect_filled(rr, 0.0, Color32::from_white_alpha(12));
                                        }
                                        // Open vertical left rail: bold white wall for current chapter, subtle line for others
                                        let rail_x = rr.left() + k(2.0);
                                        let rail_st = if is_cur { Stroke::new(2.0, ACC) } else { Stroke::new(1.0, LINE) };
                                        ui.painter().line_segment([pos2(rail_x, rr.top() + k(4.0)), pos2(rail_x, rr.bottom() - k(4.0))], rail_st);
                                        if resp.hovered() {
                                            ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        let col = if is_cur { ACC } else { FG.gamma_multiply(0.85) };
                                        let fnt = if is_cur { FontId::new(fs(13.0), bold.clone()) } else { FontId::new(fs(13.0), sans.clone()) };
                                        let done_ch = ch_pct >= 100;
                                        let right_w = if done_ch {
                                            k(22.0)
                                        } else {
                                            let right_txt = if ch_pct > 0 { format!("{ch_pct}%") } else { format!("{}", ch.len) };
                                            let rg = ui.painter().layout_no_wrap(right_txt, FontId::new(fs(11.5), sans.clone()), MUTE);
                                            let w = rg.size().x;
                                            ui.painter().galley(pos2(rr.right() - w - k(8.0), rr.center().y - rg.size().y * 0.5), rg, MUTE);
                                            w
                                        };
                                        if done_ch {
                                            draw_icon(ui.painter(), pos2(rr.right() - k(14.0), rr.center().y), Icon::Check, ACC, 0.72 * k(1.0));
                                        }
                                        let name_max = (rr.width() - right_w - k(26.0)).max(60.0);
                                        let name = if ch.name.is_empty() { trf!("Часть {}", "Part {}", idx + 1) } else { ch.name.clone() };
                                        let ng = ui.painter().layout_job(one_line(&name, fnt, col, name_max));
                                        ui.painter().galley(pos2(rr.left() + k(12.0), rr.center().y - ng.size().y * 0.5), ng, col);
                                        if resp.clicked() {
                                            jump_to = Some(ch.first_card);
                                        }
                                    }
                                } else {
                                    // Book without explicit headings: quick jump marks (0%, 25%, 50%, 75%, end)
                                    let total = src_cards.len();
                                    if total > 0 {
                                        let marks: &[(&str, usize)] = &[
                                            (tr("Начало", "Start"), 0),
                                            ("25%", total / 4),
                                            (tr("Середина (50%)", "Middle (50%)"), total / 2),
                                            ("75%", (total * 3) / 4),
                                            (tr("Конец", "End"), total - 1),
                                        ];
                                        for &(lbl, pos_i) in marks {
                                            let target = src_cards[pos_i.min(total - 1)];
                                            let (rr, resp) = ui.allocate_exact_size(vec2(ui.available_width(), k(32.0)), Sense::click());
                                            if resp.hovered() {
                                                ui.painter().rect_filled(rr, 0.0, Color32::from_white_alpha(12));
                                                ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                            }
                                            let rail_x = rr.left() + k(2.0);
                                            ui.painter().line_segment([pos2(rail_x, rr.top() + k(4.0)), pos2(rail_x, rr.bottom() - k(4.0))], Stroke::new(1.0, LINE));
                                            let g = ui.painter().layout_no_wrap(lbl.into(), FontId::new(fs(13.0), sans.clone()), FG);
                                            ui.painter().galley(pos2(rr.left() + k(12.0), rr.center().y - g.size().y * 0.5), g, FG);
                                            if resp.clicked() {
                                                jump_to = Some(target);
                                            }
                                        }
                                    }
                                }
                            });
                    });
                // Single crisp right vertical wall separating the 75% left drawer from the dimmed feed
                let mr = fr.response.rect;
                ui.painter().line_segment(
                    [pos2(mr.right(), mr.top()), pos2(mr.right(), mr.bottom())],
                    Stroke::new(1.0, MUTE.gamma_multiply(0.65)),
                );
            });

        cx.claim(area.response.rect);

        if close_menu {
            self.menu = None;
        } else if let Some(target) = jump_to {
            self.menu = None;
            cx.goto(target);
        } else if toggle_book_tab {
            self.menu = None;
            if in_this_book {
                cx.close_tab();
            } else {
                self.open(cx, s);
            }
        } else if let Some((mi, id)) = picked {
            self.menu = None;
            cx.source_menu_click(mi, id, s);
        }
    }
}

/// Its place among the modules (lower is asked first; see modules/mod.rs).
pub(crate) const ORDER: u32 = 90;

pub(crate) fn new() -> Box<dyn crate::core_ui::Module> {
    Box::new(Book::default())
}

impl Module for Book {
    fn id(&self) -> &'static str {
        "book"
    }

    fn any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn event(&mut self, _cx: &mut Cx, e: &Event) -> crate::core_ui::Flow {
        if matches!(e, Event::Library { .. } | Event::Tab) {
            self.menu = None;
        }
        crate::core_ui::Flow::Pass
    }

    fn message(&mut self, cx: &mut Cx, id: &str, v: &serde_json::Value) {
        if id == OPEN
            && let Some(s) = v["source"].as_u64()
        {
            self.open(cx, s as usize);
        }
    }

    /// Esc / Back: the menu first, then out of the book (not while ⚙ is open).
    fn keys(&mut self, cx: &mut Cx, feed: bool) {
        if feed || cx.settings_open() {
            return;
        }
        if self.menu.is_some() {
            if cx.key(Key::Escape) || cx.key(Key::BrowserBack) {
                self.menu = None;
            }
        } else if self.reading(cx).is_some() && (cx.key(Key::Escape) || cx.key(Key::BrowserBack)) {
            cx.close_tab();
        }
    }

    /// The open menu takes the input.
    fn modal(&self) -> bool {
        self.menu.is_some()
    }

    /// The book's cover, which opens its menu.
    fn head(&mut self, cx: &mut Cx, ui: &mut egui::Ui, painter: &egui::Painter, rect: Rect, hit: Rect, s: usize) {
        cx.claim(hit);
        let resp = ui.interact(hit, Id::unique("book-avatar"), Sense::click()).on_hover_text(tr("Меню книги и оглавление", "Book menu and contents"));
        cx.draw_source_art(painter, rect, s, 4.0, true);
        if resp.hovered() || self.menu == Some(s) {
            painter.rect_stroke(rect, 4.0, Stroke::new(1.5, ACC), StrokeKind::Inside);
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
        if resp.clicked() {
            self.menu = if self.menu == Some(s) { None } else { Some(s) };
        }
    }

    fn overlay(&mut self, cx: &mut Cx) {
        let ca = cx.chrome();
        self.draw_bar(cx, ca);
        self.draw_menu(cx);
    }
}
