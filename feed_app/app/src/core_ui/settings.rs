//! The ⚙ panel and its pages.
//!
//! Main page keeps only immediate-effect controls and Library quick access:
//! - Library card (the modules' rows: `Slot::Library`, `Slot::LibraryHeader`);
//! - Feed card (segmented card order, the modules' rows under it: `Slot::Order`, Zen toggle);
//! - Secondary drill-down rows for non-immediate / infrequent configuration
//!   (Filter with the modules' rows: `Slot::Filter`; Card size / Haptics / Order mods);
//! - the Library window: the modules' sections (`Module::library_section`).
#![allow(unused_imports)]
use crate::*;
use super::*;

impl App {
    /// The modules' parts of the ⚙ panel at `at`.
    pub(crate) fn slot(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, at: Slot) {
        self.each(ctx, |m, cx| {
            m.settings(cx, ui, at);
            Flow::Pass
        });
    }

    fn current_page_title(&self) -> &'static str {
        match self.page {
            Page::Main => tr("Настройки", "Settings"),
            Page::Library(_) => tr("Библиотека", "Library"),
            Page::Filter => tr("Фильтр", "Filter"),
            Page::Reading => {
                if cfg!(target_os = "android") {
                    tr("Нарезка и отклик", "Cutting and feedback")
                } else {
                    tr("Размер карточки", "Card size")
                }
            }
            Page::Module(mi, pg) => self
                .modules
                .get(mi)
                .map(|m| m.page_title(pg))
                .filter(|t| !t.is_empty())
                .unwrap_or(tr("Настройки", "Settings")),
        }
    }

    pub(crate) fn draw_settings(&mut self, ctx: &egui::Context, now: f64) {
        let screen = ctx.content_rect();
        // ⚙ button, top right (larger on phone for comfortable thumb taps)
        let gear_sz = if phone_ui() { 48.0 } else { 30.0 };
        let gear = Rect::from_min_size(pos2(screen.right() - gear_sz - 10.0, screen.top() + if phone_ui() { 18.0 } else { 22.0 }), vec2(gear_sz, gear_sz));
        self.gear_rect = gear;
        // «Чистый экран»: no ⚙ and no buttons while the chrome is hidden
        let ca = self.chrome.last;
        if ca < 0.02 && !self.settings {
            self.gear_rect = Rect::NOTHING;
            self.settings_rect = Rect::NOTHING;
            return;
        }
        if ca > 0.5 {
            self.draw_top_buttons(ctx, gear);
        }
        let resp = egui::Area::new(Id::unique("gear"))
            .fixed_pos(gear.min)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                ui.multiply_opacity(ca);
                let (r, resp) = ui.allocate_exact_size(gear.size(), Sense::click());
                let col = if resp.hovered() || self.settings { FG } else { MUTE };
                if resp.hovered() {
                    ui.painter().circle_filled(r.center(), 15.0, LINE);
                }
                draw_gear(ui.painter(), r.center(), col);
                resp.on_hover_text(tr("Настройки (s)", "Settings (s)"))
            })
            .inner;
        if resp.clicked() {
            self.settings = !self.settings;
            self.page = Page::Main;
        }
        if !self.settings {
            self.settings_rect = Rect::NOTHING;
            return;
        }

        let mut pick = None;
        let mut resize = false;
        let mut new_filter = None;
        let mut open_page: Option<Page> = None;
        let mut close = false;
        let title_font = FontId::new(fs(17.0), self.fam.sans_bold.clone());
        let page_title = self.current_page_title();
        let is_main = matches!(self.page, Page::Main);
        let lib_tab = match self.page {
            Page::Library(t) => Some(t),
            _ => None,
        };
        // the modules' Library sections, in their places
        let mut sections: Vec<(usize, LibSection)> = self.modules.iter().enumerate().filter_map(|(i, m)| m.library_section().map(|s| (i, s))).collect();
        sections.sort_by_key(|s| s.1.place);
        let page_salt: (u8, usize, u8) = match self.page {
            Page::Main => (0, 0, 0),
            Page::Filter => (1, 0, 0),
            Page::Reading => (2, 0, 0),
            Page::Module(mi, pg) => (3, mi, pg),
            Page::Library(mi) => (4, sections.iter().find(|s| s.0 == mi).map_or(0, |s| s.1.place as usize), 0),
        };
        let sans = self.fam.sans.clone();
        let sans_bold = self.fam.sans_bold.clone();

        let mut body = |ui: &mut egui::Ui| {
            if !phone_ui() {
                ui.spacing_mut().item_spacing.y = 6.0;
            }
            match self.page {
                Page::Library(mi) => {
                    self.one(ctx, mi, |m, cx| m.page(cx, ui, 0));
                }
                Page::Module(mi, pg) => {
                    self.one(ctx, mi, |m, cx| m.page(cx, ui, pg));
                }
                Page::Filter => {
                    ui.label(
                        egui::RichText::new(tr("Скрытые карточки не удаляются — их всегда можно посмотреть отдельно.", "Hidden cards are not deleted — you can always look at them separately."))
                            .size(fs(12.0))
                            .color(MUTE),
                    );
                    ui.add_space(k(6.0));
                    new_filter = filter::settings_ui(ui, &self.lib, &self.filter, &self.view, &sans);
                    ui.add_space(k(8.0));
                    self.slot(ui, ctx, Slot::Filter);
                }
                Page::Reading => {
                    section_label(ui, tr("РАЗМЕР КАРТОЧКИ", "CARD SIZE"), &sans);
                    ui.add_space(k(2.0));
                    // a quiet re-cut (`Cx::library_refresh`) does not block: a size change waits for it
                    let busy = self.recut.as_ref().is_some_and(|j| !j.quiet) || self.pending_size.is_some();
                    section_card(ui, |ui| {
                        ui.add_space(k(4.0));
                        // Quick presets
                        let presets: &[(u32, &str)] = &[(400, tr("Короткие", "Short")), (700, tr("Обычные", "Medium")), (1200, tr("Длинные", "Long"))];
                        ui.horizontal(|ui| {
                            ui.add_space(k(4.0));
                            ui.spacing_mut().item_spacing.x = k(6.0);
                            for &(sz, label) in presets {
                                let active = self.size_ui == sz;
                                if pill_button(ui, if active { &sans_bold } else { &sans }, None, label, active, !busy).clicked() && !active {
                                    self.size_ui = sz;
                                    resize = true;
                                }
                            }
                        });
                        ui.add_space(k(6.0));
                        // Fine-tuning slider
                        ui.horizontal(|ui| {
                            ui.add_space(k(6.0));
                            slider_height(ui);
                            let slider_w = if phone_ui() {
                                (ui.available_width() - k(116.0)).max(k(110.0))
                            } else {
                                (ui.available_width() - 96.0).max(140.0)
                            };
                            ui.spacing_mut().slider_width = slider_w;
                            let r = ui.add_enabled(
                                !busy,
                                egui::Slider::new(&mut self.size_ui, size::MIN..=size::MAX).step_by(50.0).suffix(tr(" зн.", " ch.")),
                            );
                            if (r.drag_stopped() || (r.changed() && !r.dragged())) && self.size_ui != self.size {
                                resize = true;
                            }
                        });
                        ui.add_space(k(4.0));
                        let (lo, hi) = size::bounds(self.size_ui);
                        let recut_size = self.pending_size.or(self.recut.as_ref().filter(|j| j.lib.is_none()).map(|j| j.size));
                        ui.horizontal(|ui| {
                            ui.add_space(k(6.0));
                            if let Some(sz) = recut_size {
                                ui.add(egui::Spinner::new().size(fs(12.0)).color(ACC));
                                ui.label(egui::RichText::new(trf!("Перенарезаю на ~{sz} знаков…", "Re-cutting to ~{sz} chars…")).size(fs(12.0)).color(ACC));
                            } else {
                                ui.label(
                                    egui::RichText::new(trf!("Диапазон карточки: от {lo} до {hi} знаков", "Card range: {lo} to {hi} chars"))
                                        .size(fs(12.0))
                                        .color(MUTE),
                                );
                            }
                        });
                        ui.add_space(k(4.0));
                    });
                    ui.add_space(k(4.0));
                    ui.label(
                        egui::RichText::new(tr("Смена размера перенарезает библиотеку в фоне — закладки и маркеры сохраняются.", "Changing the size re-cuts the library in the background — bookmarks and highlights stay."))
                            .size(fs(11.8))
                            .color(MUTE),
                    );

                    #[cfg(target_os = "android")]
                    {
                        ui.add_space(k(14.0));
                        section_label(ui, tr("ОТКЛИК", "FEEDBACK"), &sans);
                        ui.add_space(k(2.0));
                        section_card(ui, |ui| {
                            let mut on = haptics::enabled();
                            if toggle_row(
                                ui,
                                &sans,
                                tr("Вибрация", "Vibration"),
                                &mut on,
                                Some(tr("Щелчки при перемотке и сжатии текста", "Clicks when scrubbing and compressing text")),
                                None,
                            )
                            .changed()
                            {
                                haptics::set_enabled(on);
                                self.save_settings();
                                if on {
                                    haptics::detent();
                                }
                            }
                        });
                    }

                    #[cfg(not(target_os = "android"))]
                    if !phone_ui() {
                        let inactive: Vec<_> = self.mods.iter().filter(|m| m.order.is_none()).collect();
                        ui.add_space(k(14.0));
                        section_label(ui, tr("МОДЫ ПОРЯДКА", "ORDER MODS"), &sans);
                        ui.add_space(k(2.0));
                        section_card(ui, |ui| {
                            ui.add_space(k(4.0));
                            for m in &inactive {
                                ui.horizontal(|ui| {
                                    ui.add_space(k(6.0));
                                    ui.label(egui::RichText::new(m.label()).size(fs(13.0)).color(MUTE));
                                    if let Some(n) = &m.note {
                                        ui.label(egui::RichText::new(format!("· {n}")).size(fs(12.0)).color(MUTE.gamma_multiply(0.75)));
                                    }
                                });
                            }
                            ui.horizontal(|ui| {
                                ui.add_space(k(6.0));
                                ui.vertical(|ui| {
                                    ui.label(
                                        egui::RichText::new(tr("Новый мод: папка с кодом или готовый .so в mods/order/, затем ./run.sh", "A new mod: a code folder or a built .so in mods/order/, then ./run.sh"))
                                            .size(fs(11.8))
                                            .color(MUTE),
                                    );
                                });
                            });
                            ui.add_space(k(4.0));
                        });
                    }
                }
                Page::Main => {
                    // 1. LIBRARY — primary focus, always at hand
                    ui.horizontal(|ui| {
                        section_label(ui, tr("БИБЛИОТЕКА", "LIBRARY"), &sans);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            self.slot(ui, ctx, Slot::LibraryHeader);
                        });
                    });
                    ui.add_space(k(2.0));
                    section_card(ui, |ui| {
                        self.slot(ui, ctx, Slot::Library);
                    });

                    ui.add_space(k(12.0));

                    // 2. FEED — immediate-effect controls right at hand
                    section_label(ui, tr("ЛЕНТА", "FEED"), &sans);
                    ui.add_space(k(2.0));
                    section_card(ui, |ui| {
                        let active_mods: Vec<(usize, &str)> = self
                            .mods
                            .iter()
                            .enumerate()
                            .filter(|(_, m)| m.order.is_some())
                            .map(|(i, m)| {
                                // the segmented control stays one compact row: an order's short label if it has one
                                let label = m.short_label();
                                (i, label)
                            })
                            .collect();
                        if active_mods.is_empty() {
                            ui.horizontal(|ui| {
                                ui.add_space(k(8.0));
                                ui.label(egui::RichText::new(tr("Нет доступных порядков", "No orders available")).size(fs(13.0)).color(MUTE));
                            });
                        } else {
                            ui.add_space(k(3.0));
                            if let Some(mi) = segmented_control(ui, &sans, &sans_bold, &active_mods, self.sel) {
                                pick = Some(mi);
                            }
                            ui.add_space(k(3.0));
                        }

                        self.slot(ui, ctx, Slot::Order);

                        hairline(ui);

                        let mut zen = self.chrome.on;
                        let tip = if cfg!(target_os = "android") {
                            tr("Только текст. Коснись экрана — панели появятся на пару секунд", "Text only. Touch the screen — the panels show for a couple of seconds")
                        } else {
                            tr("Только текст. Мышь к верхнему краю — панели появятся; Z — вкл/выкл", "Text only. Move the mouse to the top edge — the panels show; Z — on/off")
                        };
                        let r = toggle_row(ui, &sans, tr("Чистый экран", "Clean screen"), &mut zen, None, None).on_hover_text(tip);
                        if r.changed() {
                            self.chrome.set(zen, now);
                            self.save_settings();
                        }
                    });

                    ui.add_space(k(12.0));

                    // 3. SECONDARY PARAMETERS — non-immediate / infrequent settings in subpages
                    section_label(ui, tr("ПАРАМЕТРЫ", "OPTIONS"), &sans);
                    ui.add_space(k(2.0));
                    let total = self.lib.feed.cards.len();
                    let hidden_n = total.saturating_sub(self.view.shown());
                    let (filter_val, filter_acc) = if let Some(note) = self.tab.as_ref().and_then(|t| t.note) {
                        (note.to_owned(), true)
                    } else if hidden_n > 0 {
                        (trf!("скрыто {}", "{} hidden", fmt_num(hidden_n)), false)
                    } else {
                        (tr("всё в ленте", "all in the feed").to_owned(), false)
                    };
                    let recutting_size = self.pending_size.is_some() || self.recut.as_ref().is_some_and(|j| j.lib.is_none());
                    let reading_title = if cfg!(target_os = "android") {
                        tr("Нарезка и отклик", "Cutting and feedback")
                    } else {
                        tr("Размер карточки", "Card size")
                    };
                    let (reading_val, reading_acc) = if recutting_size {
                        (tr("перенарезка…", "re-cutting…").to_owned(), true)
                    } else {
                        (trf!("~{} зн.", "~{} ch.", self.size), false)
                    };
                    section_card(ui, |ui| {
                        if nav_row(ui, &sans, tr("Фильтр", "Filter"), &filter_val, filter_acc, true).clicked() {
                            open_page = Some(Page::Filter);
                        }
                        hairline(ui);
                        if nav_row(ui, &sans, reading_title, &reading_val, reading_acc, true).clicked() {
                            open_page = Some(Page::Reading);
                        }
                        hairline(ui);
                        earn::row(ui, &sans, self.earn.earned_total());
                        hairline(ui);
                        if let Some(en) = lang_row(ui, &sans, &sans_bold) {
                            crate::i18n::set_en(en);
                            self.save_settings();
                        }
                    });
                }
            }
        };

        let mut switch_tab: Option<usize> = None;
        let mut close_all = false;
        let mut add_pressed = false;

        let area = if phone_ui() {
            // the phone: a screen of its own, a column that scrolls
            let r = ctx.content_rect();
            let (cw, cx) = phone_column(r);
            egui::Area::new(Id::unique("settings"))
                .fixed_pos(r.min)
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    phone_widgets(ui); // the whole screen, header included, at the phone's sizes
                    ui.painter().rect_filled(r, 0.0, BG);
                    ui.set_min_size(r.size());
                    let inner = Rect::from_min_max(pos2(cx, r.top() + k(8.0)), pos2(cx + cw, r.bottom()));
                    ui.scope_builder(UiBuilder::new().max_rect(inner), |ui| {
                        ui.horizontal(|ui| {
                            if icon_button(ui, Icon::Back, "", title_font.clone(), FG).clicked() {
                                close = true;
                            }
                            match lib_tab {
                                // the library: one compact row (section ▾, options, +) instead of a title and tabs
                                Some(cur_tab) => lib_header(ui, &sans, &sans_bold, cur_tab, &sections, &mut switch_tab, &mut add_pressed, None),
                                None => {
                                    ui.label(egui::RichText::new(page_title).font(title_font.clone()).color(FG));
                                }
                            }
                        });
                        ui.add_space(k(if lib_tab.is_some() { 2.0 } else { 6.0 }));
                        egui::ScrollArea::vertical()
                            .id_salt(("settings-phone", page_salt))
                            .auto_shrink([false, false])
                            .show(ui, |ui| {
                                ui.set_width(cw);
                                body(ui);
                                ui.add_space(k(24.0));
                            });
                    });
                })
        } else if let Some(cur_tab) = lib_tab {
            // Desktop unified Library window: spacious centered overlay with dimmed backdrop
            let win_w = (screen.width() - 64.0).clamp(520.0, 1080.0);
            let win_h = (screen.height() - 64.0).clamp(400.0, 860.0);
            let win_rect = Rect::from_center_size(screen.center(), vec2(win_w, win_h));
            let p_bg = ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, Id::unique("library-backdrop")));
            p_bg.rect_filled(screen, 0.0, Color32::from_black_alpha(165));
            egui::Area::new(Id::unique("settings"))
                .fixed_pos(win_rect.min)
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, LINE.gamma_multiply(1.4)))
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(egui::Margin::same(18))
                        .shadow(egui::Shadow { offset: [0, 12], blur: 32, spread: 0, color: Color32::from_black_alpha(150) })
                        .show(ui, |ui| {
                            ui.set_width(win_w - 36.0);
                            ui.set_min_height(win_h - 36.0);
                            ui.set_max_height(win_h - 36.0);
                            // Unified top header: ← Библиотека | [Книги | Коллекция | Закладки] | ✕
                            ui.horizontal(|ui| {
                                if icon_button(ui, Icon::Back, "", FontId::new(14.0, sans.clone()), FG)
                                    .on_hover_text(tr("В настройки (Esc)", "To settings (Esc)"))
                                    .clicked()
                                {
                                    close = true;
                                }
                                lib_header(ui, &sans, &sans_bold, cur_tab, &sections, &mut switch_tab, &mut add_pressed, Some(&mut close_all));
                            });
                            ui.add_space(6.0);
                            hairline(ui);
                            ui.add_space(6.0);
                            body(ui);
                        });
                })
        } else {
            let max_h = (screen.height() - 104.0).max(260.0);
            egui::Area::new(Id::unique("settings"))
                .anchor(Align2::RIGHT_TOP, vec2(-16.0, 58.0))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, LINE))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::same(14))
                        .shadow(egui::Shadow { offset: [0, 8], blur: 24, spread: 0, color: Color32::from_black_alpha(110) })
                        .show(ui, |ui| {
                            ui.set_width(336.0);
                            // Unified desktop header: title on Main, «← Title» on subpages
                            ui.horizontal(|ui| {
                                if !is_main {
                                    if icon_button(ui, Icon::Back, "", FontId::new(14.0, sans.clone()), FG)
                                        .on_hover_text(tr("Назад (Esc)", "Back (Esc)"))
                                        .clicked()
                                    {
                                        close = true;
                                    }
                                }
                                ui.label(
                                    egui::RichText::new(page_title)
                                        .font(FontId::new(16.0, sans_bold.clone()))
                                        .color(FG),
                                );
                            });
                            ui.add_space(8.0);
                            if page_salt.0 == 3 {
                                body(ui);
                            } else {
                                egui::ScrollArea::vertical()
                                    .id_salt(("settings-desktop", page_salt))
                                    .max_height(max_h)
                                    .auto_shrink([false, true])
                                    .show(ui, |ui| {
                                        ui.set_width(336.0);
                                        body(ui);
                                    });
                            }
                        });
                })
        };

        if add_pressed
            && let Some(mi) = lib_tab
            && let Some((_, msg)) = self.modules.get(mi).and_then(|m| m.library_section()).and_then(|s| s.add)
        {
            self.emit(msg, serde_json::Value::Null);
        }
        if let Some(t) = switch_tab {
            self.page = Page::Library(t);
        } else if let Some(p) = open_page {
            self.page = p;
        }
        if close_all {
            self.settings = false;
            self.page = Page::Main;
        } else if close {
            if matches!(self.page, Page::Main) {
                self.settings = false;
            } else {
                self.page = Page::Main;
            }
        }
        self.settings_rect = area.response.rect;
        if let Some(k) = pick {
            self.set_order(ctx, k);
        }
        if let Some(f) = new_filter {
            self.set_filter(ctx, f);
        }
        if resize {
            self.save_settings();
            self.resize_to(self.size_ui);
        }
        // a click outside closes the panel (unless a module's full-screen modal is open)
        let click = ctx.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None });
        if let Some(q) = click
            && !self.settings_rect.contains(q)
            && !gear.contains(q)
            && !ctx.data(|d| d.get_temp::<Rect>(Id::unique("rb_lang_menu_rect"))).is_some_and(|m| m.contains(q))
            && !self.modules.iter().any(|m| m.modal())
        {
            self.settings = false;
            self.page = Page::Main;
        }
    }
}

/// The interface's language: «Язык · Language» and, on the right, a dropdown with
/// the current one (the library header's look: a pill with ▾); open, it lists both
/// languages, a row each at a finger's size. Returns the one picked (English?).
fn lang_row(ui: &mut egui::Ui, sans: &FontFamily, bold: &FontFamily) -> Option<bool> {
    let h = if phone_ui() { 48.0 * dp() } else { 34.0 };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let font = FontId::new(fs(14.0), sans.clone());
    ui.painter().text(pos2(r.left() + k(8.0), r.center().y), Align2::LEFT_CENTER, "Язык · Language", font, FG);
    let en = crate::i18n::en();
    let langs = [(false, "Русский"), (true, "English")];
    let cur = if en { "English" } else { "Русский" };
    let ctx = ui.ctx().clone();
    let menu_id = lang_menu_id();
    let open = ctx.data(|d| d.get_temp::<bool>(menu_id)).unwrap_or(false);
    let inner = Rect::from_min_max(r.min, pos2(r.right() - k(2.0), r.max.y));
    let btn = ui
        .scope_builder(UiBuilder::new().max_rect(inner).layout(egui::Layout::right_to_left(egui::Align::Center)), |ui| {
            pill_button(ui, sans, Some(if open { Icon::Up } else { Icon::Down }), cur, false, true)
        })
        .inner;
    if btn.clicked() {
        ctx.data_mut(|d| d.insert_temp(menu_id, !open));
    }
    let mut picked = None;
    if open {
        // inside the screen (its safe part): below the button if it fits, else above;
        // right edges aligned, moved left / right as far as needed
        let rh = if phone_ui() { k(44.0) } else { 30.0 };
        let w = k(160.0).max(btn.rect.width());
        let h = rh * langs.len() as f32 + 12.0 + ui.spacing().item_spacing.y * (langs.len() - 1) as f32 + 2.0;
        let screen = ctx.content_rect().shrink(k(4.0));
        let gap = k(4.0);
        let y = if btn.rect.bottom() + gap + h <= screen.bottom() || btn.rect.top() - gap - h < screen.top() {
            (btn.rect.bottom() + gap).min(screen.bottom() - h)
        } else {
            btn.rect.top() - gap - h
        };
        let x = (btn.rect.right() - w).min(screen.right() - w).max(screen.left());
        let m = egui::Area::new(Id::unique("rb_lang_menu_area"))
            .order(egui::Order::Tooltip)
            .constrain(true)
            .fixed_pos(pos2(x, y))
            .show(&ctx, |ui| {
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, LINE.gamma_multiply(1.4)))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_width(w - 12.0);
                        for (is_en, label) in langs {
                            let on = is_en == en;
                            let f = FontId::new(fs(14.5), if on { bold.clone() } else { sans.clone() });
                            let (rect, resp) = ui.allocate_exact_size(vec2(w - 12.0, rh), Sense::click());
                            if resp.hovered() || on {
                                ui.painter().rect_filled(rect, 6.0, LINE.gamma_multiply(if on { 0.9 } else { 0.6 }));
                            }
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            ui.painter().text(rect.left_center() + vec2(k(12.0), 0.0), Align2::LEFT_CENTER, label, f, if on { ACC } else { FG });
                            if resp.clicked() {
                                if !on {
                                    picked = Some(is_en);
                                }
                                ctx.data_mut(|d| d.insert_temp(menu_id, false));
                            }
                        }
                    });
            })
            .response
            .rect;
        // a press anywhere else closes the menu
        let press = ctx.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None });
        if press.is_some_and(|q| !m.contains(q) && !btn.rect.contains(q)) {
            ctx.data_mut(|d| d.insert_temp(menu_id, false));
        }
        // it may hang out of the ⚙ panel (the computer): a press on it is not «outside»
        ctx.data_mut(|d| d.insert_temp(Id::unique("rb_lang_menu_rect"), m));
    } else {
        ctx.data_mut(|d| d.remove::<Rect>(Id::unique("rb_lang_menu_rect")));
    }
    picked
}

/// Where the language dropdown keeps whether it is open.
pub(crate) fn lang_menu_id() -> Id {
    Id::unique("rb_lang_menu")
}

/// Library options (sort, view, «Можно потратить», bookmarks / highlights…) shown
/// under the header? Off: the list gets the room. Toggled by «•••» in the header;
/// the modules' library pages read it.
pub(crate) fn lib_opts(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(Id::unique("rb_lib_opts"))).unwrap_or(false)
}

/// The library's one header row: the open section as a dropdown of the modules'
/// sections (`sections`: module, section; `cur` is a module), and on the right
/// «•••» (the section's options, folded away by default), the section's «+» (if
/// it has one) and, on the computer, ✕.
#[allow(clippy::too_many_arguments)]
fn lib_header(ui: &mut egui::Ui, sans: &FontFamily, bold: &FontFamily, cur: usize, sections: &[(usize, LibSection)], switch: &mut Option<usize>, add: &mut bool, close: Option<&mut bool>) {
    let tabs: Vec<(usize, &str)> = sections.iter().map(|(i, s)| (*i, s.title)).collect();
    let add_tip = sections.iter().find(|s| s.0 == cur).and_then(|s| s.1.add).map(|a| a.0);
    let ctx = ui.ctx().clone();
    let menu_id = Id::unique("rb_lib_menu");
    let open = ctx.data(|d| d.get_temp::<bool>(menu_id)).unwrap_or(false);
    let name = tabs.iter().find(|t| t.0 == cur).map_or("", |t| t.1);
    let btn = pill_button(ui, bold, Some(if open { Icon::Up } else { Icon::Down }), name, true, true).on_hover_text(tr("Раздел библиотеки", "Library section"));
    if btn.clicked() {
        ctx.data_mut(|d| d.insert_temp(menu_id, !open));
    }
    if open {
        let r = egui::Area::new(Id::unique("rb_lib_menu_area"))
            .order(egui::Order::Tooltip)
            .fixed_pos(btn.rect.left_bottom() + vec2(0.0, k(4.0)))
            .show(&ctx, |ui| {
                egui::Frame::new()
                    .fill(CARD)
                    .stroke(Stroke::new(1.0, LINE.gamma_multiply(1.4)))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(6))
                    .show(ui, |ui| {
                        ui.set_min_width(k(180.0));
                        for &(t, label) in &tabs {
                            let on = t == cur;
                            let f = FontId::new(fs(14.5), if on { bold.clone() } else { sans.clone() });
                            let h = if phone_ui() { k(44.0) } else { 30.0 };
                            let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width().max(k(180.0)), h), Sense::click());
                            if resp.hovered() || on {
                                ui.painter().rect_filled(rect, 6.0, LINE.gamma_multiply(if on { 0.9 } else { 0.6 }));
                            }
                            ui.painter().text(rect.left_center() + vec2(k(12.0), 0.0), Align2::LEFT_CENTER, label, f, if on { ACC } else { FG });
                            if resp.clicked() {
                                if !on {
                                    *switch = Some(t);
                                }
                                ctx.data_mut(|d| d.insert_temp(menu_id, false));
                            }
                        }
                    });
            })
            .response
            .rect;
        // a press anywhere else closes the menu
        let press = ctx.input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None });
        if press.is_some_and(|q| !r.contains(q) && !btn.rect.contains(q)) {
            ctx.data_mut(|d| d.insert_temp(menu_id, false));
        }
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if let Some(c) = close
            && icon_button(ui, Icon::Close, "", FontId::new(14.0, sans.clone()), MUTE).on_hover_text(tr("Закрыть", "Close")).clicked()
        {
            *c = true;
        }
        if let Some(tip) = add_tip
            && pill_button(ui, sans, Some(Icon::Plus), "", true, true).on_hover_text(tip).clicked()
        {
            *add = true;
        }
        let opts = lib_opts(&ctx);
        if pill_button(ui, bold, None, "•••", opts, true).on_hover_text(tr("Сортировка, вид и другие настройки раздела", "Sorting, view and the section's other settings")).clicked() {
            ctx.data_mut(|d| d.insert_temp(Id::unique("rb_lib_opts"), !opts));
        }
    });
}
