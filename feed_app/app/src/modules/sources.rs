//! The «Книги» tab of the Library window (opened from ⚙):
//! - Grid and List view modes with book covers (or typographic title pages);
//! - Sorting (recent, title, progress, size, collected cards);
//! - Opening a book asks for a single-book feed (the message `book.open`);
//! - Collection badge per book jumps to that book's cards on the «Коллекция» tab;
//! - Adding files (system file picker) and single / batch removal.

use crate::tr;
use crate::core_ui::{Cx, Module, Scope, Slot};
use crate::{ACC, CARD, CODE, FG, Icon, LINE, MUTE, draw_icon, fmt_num, fs, hairline, icon_button, k, library, nav_row, one_line, phone_ui, pill_button, section_card, segmented_control};
use eframe::egui::{self, Color32, CornerRadius, FontId, Id, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use std::collections::BTreeSet;
#[cfg(not(target_os = "android"))]
use std::time::Instant;

/// The system file picker runs outside the app: its answer is waited for.
enum Picking {
    #[cfg(not(target_os = "android"))]
    Dialog(std::sync::mpsc::Receiver<Vec<std::path::PathBuf>>),
    #[cfg(target_os = "android")]
    Phone,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum ViewMode {
    #[default]
    Grid,
    List,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum SortBy {
    #[default]
    Recent,
    Title,
    Progress,
    Size,
    Collection,
}

impl SortBy {
    const ALL: &[(SortBy, &str)] = &[
        (SortBy::Recent, "recent"),
        (SortBy::Title, "title"),
        (SortBy::Progress, "progress"),
        (SortBy::Size, "size"),
        (SortBy::Collection, "collection"),
    ];

    fn key(self) -> &'static str {
        Self::ALL.iter().find(|(s, _)| *s == self).map_or("recent", |x| x.1)
    }

    fn label(self) -> &'static str {
        match self {
            SortBy::Recent => tr("Недавние", "Recent"),
            SortBy::Title => tr("Название", "Title"),
            SortBy::Progress => tr("Прогресс", "Progress"),
            SortBy::Size => tr("Размер", "Size"),
            SortBy::Collection => tr("Коллекция", "Collection"),
        }
    }

    fn from_key(k: &str) -> Self {
        Self::ALL.iter().find(|(_, key)| *key == k).map_or(SortBy::Recent, |x| x.0)
    }
}

/// The state of the Books tab.
struct SrcPage {
    confirm: Option<String>,          // trash tapped once on this source (list mode)
    picked: Option<BTreeSet<String>>, // batch-selection for removal
    sure: bool,                       // «Удалить» tapped once: asks «Убрать N?»
    view: ViewMode,
    sort: SortBy,
    asc: bool,
    sort_open: bool,
    sort_btn_rect: Rect,
    sort_menu_rect: Rect,
}

impl Default for SrcPage {
    fn default() -> Self {
        Self {
            confirm: None,
            picked: None,
            sure: false,
            view: ViewMode::Grid,
            sort: SortBy::Recent,
            asc: false,
            sort_open: false,
            sort_btn_rect: Rect::NOTHING,
            sort_menu_rect: Rect::NOTHING,
        }
    }
}

struct BookItem {
    s: usize,
    name: String,
    title: String,
    cards: usize,
    seen: usize,
    pct: usize,
    last_time: u64,
    col_count: usize,
    hash: Option<String>,
}

#[derive(Default)]
pub(crate) struct Sources {
    picking: Option<Picking>, // the system file picker is open
    page: SrcPage,
}

impl Sources {
    /// For ui_check: the page with these sources ticked.
    #[cfg(test)]
    pub(crate) fn tick(&mut self, names: &[&str]) {
        self.page.picked = Some(names.iter().map(|n| n.to_string()).collect());
        self.page.sure = false;
    }

    fn pick_files(&mut self) {
        #[cfg(target_os = "android")]
        {
            crate::android::pick_files();
            self.picking = Some(Picking::Phone);
        }
        #[cfg(not(target_os = "android"))]
        {
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let t0 = Instant::now();
                let files = rfd::FileDialog::new().set_title(tr("Добавить в ленту", "Add to the feed")).add_filter(tr("Тексты", "Texts"), library::EXTS).pick_files();
                // an answer at once: no dialog service (xdg-desktop-portal), try zenity / kdialog
                let files = match files {
                    None if t0.elapsed().as_millis() < 300 => library::pick_fallback(),
                    f => f.unwrap_or_default(),
                };
                let _ = tx.send(files);
            });
            self.picking = Some(Picking::Dialog(rx));
        }
    }

    fn collect_books(&self, cx: &mut Cx) -> Vec<BookItem> {
        let n_src = cx.lib().feed.sources.len();
        let mut counts = vec![0usize; n_src];
        let mut seen_counts = vec![0usize; n_src];

        let seen_ranges: Vec<Vec<(usize, usize)>> = (0..n_src).map(|s| cx.ann().0.seen(s)).collect();
        for c in &cx.lib().feed.cards {
            counts[c.s] += 1;
            if seen_ranges[c.s].iter().any(|&(a, b)| a <= c.start && c.end <= b) {
                seen_counts[c.s] += 1;
            }
        }

        let mut items: Vec<BookItem> = (0..n_src)
            .map(|s| {
                let (name, title) = {
                    let src = &cx.lib().feed.sources[s];
                    (src.name.clone(), src.title.clone())
                };
                let hash = cx.ann().0.hash(s).map(str::to_owned);
                let last_time = cx.ann().0.place_time(s);
                let col_count = hash.as_deref().map_or(0, |h| cx.get(Scope::Source(h), "collection.count").and_then(|v| v.as_u64()).map_or(0, |n| n as usize));
                let cards = counts[s];
                let seen = seen_counts[s];
                let pct = if cards > 0 { (seen * 100 + cards / 2) / cards } else { 0 };
                BookItem { s, name, title, cards, seen, pct, last_time, col_count, hash }
            })
            .collect();

        let sort = self.page.sort;
        let asc = self.page.asc;
        items.sort_by(|a, b| {
            let ord = match sort {
                SortBy::Recent => b.last_time.cmp(&a.last_time).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
                SortBy::Title => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
                SortBy::Progress => b.pct.cmp(&a.pct).then_with(|| b.seen.cmp(&a.seen)).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
                SortBy::Size => b.cards.cmp(&a.cards).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
                SortBy::Collection => b.col_count.cmp(&a.col_count).then_with(|| b.last_time.cmp(&a.last_time)).then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase())),
            };
            if asc { ord.reverse() } else { ord }
        });
        items
    }
}

/// Its place among the modules (lower is asked first; see modules/mod.rs).
pub(crate) const ORDER: u32 = 20;

pub(crate) fn new() -> Box<dyn crate::core_ui::Module> {
    Box::new(Sources::default())
}

impl Module for Sources {
    fn id(&self) -> &'static str {
        "sources"
    }

    fn library_section(&self) -> Option<crate::core_ui::LibSection> {
        Some(crate::core_ui::LibSection { title: tr("Книги", "Books"), place: 0, add: Some((tr("Добавить книги, статьи или сканы", "Add books, articles or scans"), crate::core_ui::LIBRARY_ADD)) })
    }

    fn load(&mut self, v: &serde_json::Value) {
        if let Some(m) = v.get("view").and_then(|x| x.as_str()) {
            self.page.view = if m == "list" { ViewMode::List } else { ViewMode::Grid };
        }
        if let Some(s) = v.get("sort").and_then(|x| x.as_str()) {
            self.page.sort = SortBy::from_key(s);
        }
        if let Some(a) = v.get("asc").and_then(|x| x.as_bool()) {
            self.page.asc = a;
        }
    }

    fn save(&self) -> Option<serde_json::Value> {
        Some(serde_json::json!({
            "view": match self.page.view { ViewMode::Grid => "grid", ViewMode::List => "list" },
            "sort": self.page.sort.key(),
            "asc": self.page.asc,
        }))
    }

    /// The core's «Выбрать файлы» / + (`library.add`): the system file picker.
    fn message(&mut self, _cx: &mut Cx, id: &str, _v: &serde_json::Value) {
        if id == crate::core_ui::LIBRARY_ADD && self.picking.is_none() {
            self.pick_files();
        }
    }

    fn any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    /// The system file picker's answer: the chosen files go into the library.
    fn poll(&mut self, cx: &mut Cx) {
        let Some(p) = &self.picking else { return };
        let files = match p {
            #[cfg(not(target_os = "android"))]
            Picking::Dialog(rx) => match rx.try_recv() {
                Ok(f) => Some(f),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
                Err(_) => Some(Vec::new()),
            },
            #[cfg(target_os = "android")]
            Picking::Phone => crate::android::picked(),
        };
        let Some(files) = files else {
            cx.ctx.request_repaint_after(std::time::Duration::from_millis(200));
            return;
        };
        self.picking = None;
        if !files.is_empty() {
            cx.library_run(library::Op::Add(files));
        }
    }

    fn settings(&mut self, cx: &mut Cx, ui: &mut egui::Ui, at: Slot) {
        let sans = cx.fam().sans.clone();
        let job = cx.library_busy();
        let busy = job.is_some() || self.picking.is_some();
        match at {
            Slot::LibraryHeader => {
                if pill_button(ui, &sans, Some(Icon::Plus), tr("Добавить", "Add"), true, !busy)
                    .on_hover_text(tr("Добавить книги, статьи или сканы", "Add books, articles or scans"))
                    .clicked()
                {
                    self.pick_files();
                }
            }
            Slot::Library => {
                let f = &cx.lib().feed;
                let summary = format!("{} · {}", f.sources.len(), fmt_num(f.cards.len()));
                if nav_row(ui, &sans, tr("Книги", "Books"), &summary, false, !busy).clicked() {
                    self.page.picked = None;
                    self.page.confirm = None;
                    self.page.sure = false;
                    cx.open_library("sources");
                }
                if let Some(Some(note)) = job {
                    ui.horizontal(|ui| {
                        ui.add_space(k(8.0));
                        ui.add(egui::Spinner::new().size(fs(12.0)).color(ACC));
                        ui.label(egui::RichText::new(note).size(fs(12.0)).color(ACC));
                    });
                    ui.add_space(k(2.0));
                }
            }
            _ => {}
        }
    }

    fn page_title(&self, _page: u8) -> &'static str {
        tr("Библиотека", "Library")
    }

    /// Unified Library window → «Книги» tab: covers, grid/list view, sorting, open single book, add/remove.
    fn page(&mut self, cx: &mut Cx, ui: &mut egui::Ui, _page: u8) {
        let sans = cx.fam().sans.clone();
        let bold = cx.fam().sans_bold.clone();
        let font = |x: f32| FontId::new(fs(x), sans.clone());
        let job = cx.library_busy();
        let busy = job.is_some() || self.picking.is_some();
        let books = self.collect_books(cx);
        let total_cards = cx.lib().feed.cards.len();

        let mut add = false;
        let mut run: Option<library::Op> = None;
        let mut open_book: Option<usize> = None;
        let mut open_col_for: Option<(String, String)> = None;
        let mut prefs_changed = false;

        // Top toolbar: «+ Добавить» + unified [Сетка | Список] segmented control,
        // and the sort row: folded away unless «•••» in the library header is on
        // (the header's «+» adds books then)
        let opts = crate::core_ui::settings::lib_opts(ui.ctx());
        let sp = &mut self.page;
        match sp.picked.as_ref().map(|p| p.len()) {
            None if !opts => {}
            None => {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = k(8.0);
                    if pill_button(ui, &sans, Some(Icon::Plus), tr("Добавить", "Add"), true, !busy).clicked() {
                        add = true;
                    }
                    if !books.is_empty() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let seg_w = if phone_ui() { k(164.0) } else { 156.0 };
                            ui.scope(|ui| {
                                ui.set_width(seg_w);
                                if let Some(pick) = segmented_control(ui, &sans, &bold, &[(0, tr("Сетка", "Grid")), (1, tr("Список", "List"))], Some(sp.view as usize)) {
                                    sp.view = if pick == 0 { ViewMode::Grid } else { ViewMode::List };
                                    prefs_changed = true;
                                }
                            });
                        });
                    }
                });
            }
            Some(n) => {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(k(8.0), k(6.0));
                    ui.label(egui::RichText::new(trf!("Выбрано: {n}", "Selected: {n}")).font(font(13.5)).color(FG));
                    let del = if sp.sure { trf!("Убрать {n}?", "Remove {n}?") } else { tr("Удалить", "Delete").into() };
                    if pill_button(ui, &sans, None, &del, sp.sure, n > 0 && !busy).clicked() {
                        if sp.sure {
                            let names: Vec<String> = sp.picked.iter().flatten().cloned().collect();
                            run = Some(library::Op::Remove(names));
                        } else {
                            sp.sure = true;
                        }
                    }
                    if pill_button(ui, &sans, None, tr("Отмена", "Cancel"), false, true).clicked() {
                        sp.picked = None;
                        sp.sure = false;
                    }
                });
            }
        }

        // Second compact row: Sort dropdown + book/card count
        if !books.is_empty() && opts {
            ui.add_space(k(4.0));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = k(6.0);
                let sort_lbl = if phone_ui() {
                    sp.sort.label().to_string()
                } else {
                    trf!("Сортировка: {}", "Sort: {}", sp.sort.label())
                };
                let sort_icon = if sp.asc { Icon::Up } else { Icon::Down };
                let btn = pill_button(ui, &sans, Some(sort_icon), &sort_lbl, sp.sort_open, true);
                sp.sort_btn_rect = btn.rect;
                if btn.clicked() {
                    sp.sort_open = !sp.sort_open;
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(trf!("{} кн. · {} карт.", "{} books · {} cards", books.len(), fmt_num(total_cards)))
                            .size(fs(12.0))
                            .color(MUTE),
                    );
                });
            });
        }

        // Sort dropdown popup menu
        if sp.sort_open {
            if let Some(q) = ui.ctx().input(|i| if i.pointer.any_pressed() { i.pointer.interact_pos() } else { None })
                && sp.sort_menu_rect != Rect::NOTHING
                && !sp.sort_menu_rect.contains(q)
                && !sp.sort_btn_rect.contains(q)
            {
                sp.sort_open = false;
            }
        }
        if sp.sort_open {
            let menu_w = if phone_ui() { k(224.0) } else { 188.0 };
            let pos = pos2(sp.sort_btn_rect.left(), sp.sort_btn_rect.bottom() + k(4.0));
            let area = egui::Area::new(Id::unique("library-sort-dropdown"))
                .fixed_pos(pos)
                .order(egui::Order::Tooltip)
                .show(ui.ctx(), |ui| {
                    egui::Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, LINE.gamma_multiply(1.5)))
                        .corner_radius(CornerRadius::same(k(5.0).round() as u8))
                        .inner_margin(egui::Margin::same(k(4.0).round() as i8))
                        .shadow(egui::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(140) })
                        .show(ui, |ui| {
                            ui.set_width(menu_w);
                            ui.spacing_mut().item_spacing.y = k(2.0);
                            for &(kind, _) in SortBy::ALL {
                                let label = kind.label();
                                let active = sp.sort == kind;
                                let rh = if phone_ui() { k(46.0) } else { 30.0 };
                                let (rr, resp) = ui.allocate_exact_size(vec2(menu_w, rh), Sense::click());
                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                let bg = if active {
                                    ACC.gamma_multiply(0.16)
                                } else if resp.hovered() {
                                    CODE
                                } else {
                                    Color32::TRANSPARENT
                                };
                                if bg != Color32::TRANSPARENT {
                                    ui.painter().rect_filled(rr, k(3.5), bg);
                                }
                                let col = if active { ACC } else { FG };
                                let fnt = if active { FontId::new(fs(13.0), bold.clone()) } else { FontId::new(fs(13.0), sans.clone()) };
                                let lg = ui.painter().layout_no_wrap(label.to_string(), fnt, col);
                                ui.painter().galley(pos2(rr.left() + k(10.0), rr.center().y - lg.size().y * 0.5), lg, col);
                                if active {
                                    let ic = if sp.asc { Icon::Up } else { Icon::Down };
                                    draw_icon(ui.painter(), pos2(rr.right() - k(16.0), rr.center().y), ic, ACC, 0.72 * k(1.0));
                                }
                                if resp.clicked() {
                                    if active {
                                        sp.asc = !sp.asc;
                                    } else {
                                        sp.sort = kind;
                                        sp.asc = false;
                                    }
                                    sp.sort_open = false;
                                    prefs_changed = true;
                                }
                            }
                        });
                });
            sp.sort_menu_rect = area.response.rect;
        } else {
            sp.sort_menu_rect = Rect::NOTHING;
        }

        if let Some(Some(note)) = job {
            ui.add_space(k(4.0));
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(fs(12.0)).color(ACC));
                ui.label(egui::RichText::new(note).size(fs(12.0)).color(ACC));
            });
        }
        ui.add_space(k(8.0));

        if books.is_empty() {
            ui.label(egui::RichText::new(tr("Библиотека пуста. Нажмите «+» вверху, чтобы загрузить книги.", "The library is empty. Press “+” at the top to load books.")).size(fs(13.0)).color(MUTE));
        } else {
            let height = if phone_ui() {
                (cx.full().bottom() - ui.cursor().top() - k(16.0)).max(k(200.0)) // the rest of the screen
            } else {
                (ui.available_height() - 62.0).max(200.0)
            };
            let view = sp.view;
            let selecting = sp.picked.is_some();

            egui::ScrollArea::vertical()
                .id_salt(("library-books", view as u8))
                .max_height(height)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    match view {
                        ViewMode::Grid => {
                            let w = ui.available_width();
                            let gap = k(12.0);
                            let cols = if phone_ui() {
                                if w > k(480.0) { 3 } else { 2 }
                            } else {
                                ((w + gap) / 168.0).floor().clamp(2.0, 6.0) as usize
                            };
                            let tw = ((w - gap * (cols - 1) as f32) / cols as f32).max(90.0);
                            let cov_h = (tw * 1.42).round();
                            let caption_h = k(52.0);
                            let cell_h = cov_h + caption_h;

                            for row in books.chunks(cols) {
                                let (row_r, _) = ui.allocate_exact_size(vec2(w, cell_h), Sense::hover());
                                for (ci, b) in row.iter().enumerate() {
                                    let x = row_r.left() + ci as f32 * (tw + gap);
                                    let cell = Rect::from_min_size(pos2(x, row_r.top()), vec2(tw, cell_h));
                                    if !ui.is_rect_visible(cell) {
                                        continue;
                                    }
                                    let cov_r = Rect::from_min_size(cell.min, vec2(tw, cov_h));

                                    // Optional collection badge on top-right of cover (vector Star icon + count)
                                    let badge_r = if !selecting && b.col_count > 0 {
                                        let btxt = format!("{}", b.col_count);
                                        let bg = ui.painter().layout_no_wrap(btxt, FontId::new(fs(11.5), bold.clone()), ACC);
                                        let star_w = k(13.0);
                                        let bpad = if phone_ui() { vec2(k(12.0), k(8.0)) } else { vec2(10.0, 6.0) };
                                        let bsz = vec2(bg.size().x + star_w + bpad.x, bg.size().y + bpad.y);
                                        Some((Rect::from_min_size(pos2(cov_r.right() - bsz.x - 6.0, cov_r.top() + 6.0), bsz), bg, star_w, bpad * 0.5))
                                    } else {
                                        None
                                    };

                                    let cell_resp = ui.interact(cell, Id::unique(("book-grid", b.s)), Sense::click());
                                    if cell_resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }

                                    // Draw cover or typographic title page (sharp open geometry)
                                    cx.draw_source_art(ui.painter(), cov_r, b.s, 0.0, false);

                                    // Open 4-corner brackets for selection / hover (no closed box)
                                    let ticked = sp.picked.as_ref().is_some_and(|p| p.contains(&b.name));
                                    if ticked {
                                        ui.painter().rect_filled(cov_r, 0.0, Color32::from_white_alpha(20));
                                        crate::draw_corners(ui.painter(), cov_r, k(12.0), Stroke::new(2.0, ACC));
                                    } else if cell_resp.hovered() {
                                        crate::draw_corners(ui.painter(), cov_r, k(10.0), Stroke::new(1.2, ACC.gamma_multiply(0.85)));
                                    }

                                    // Thin hairline progress bar along the bottom edge of the cover
                                    if b.seen > 0 && b.cards > 0 {
                                        let pb = Rect::from_min_max(pos2(cov_r.left() + 6.0, cov_r.bottom() - 5.0), pos2(cov_r.right() - 6.0, cov_r.bottom() - 3.0));
                                        ui.painter().rect_filled(pb, 0.0, Color32::from_black_alpha(180));
                                        let fw = pb.width() * (b.seen as f32 / b.cards as f32).clamp(0.0, 1.0);
                                        ui.painter().rect_filled(Rect::from_min_size(pb.min, vec2(fw.max(2.0), pb.height())), 0.0, ACC);
                                    }

                                    // Selection badge (top-left) in batch mode
                                    if selecting {
                                        let cb = Rect::from_min_size(cov_r.min + vec2(7.0, 7.0), vec2(k(20.0), k(20.0)));
                                        ui.painter().rect_filled(cb, 0.0, if ticked { ACC } else { Color32::from_black_alpha(190) });
                                        crate::draw_corners(ui.painter(), cb, k(5.0), Stroke::new(1.2, if ticked { ACC } else { FG }));
                                        if ticked {
                                            draw_icon(ui.painter(), cb.center(), Icon::Check, Color32::BLACK, 0.72 * k(1.0));
                                        }
                                    }

                                    // Collection badge (top-right): dark strip with open bottom hairline
                                    let mut badge_hit = false;
                                    if let Some((br, bg, star_w, boff)) = badge_r {
                                        let bresp = ui.interact(br, Id::unique(("book-col-badge", b.s)), Sense::click())
                                            .on_hover_text(tr("Открыть карточки этой книги в коллекции", "Open this book's cards in the collection"));
                                        ui.painter().rect_filled(br, 0.0, Color32::from_black_alpha(210));
                                        let st = Stroke::new(1.0, if bresp.hovered() { ACC } else { MUTE });
                                        ui.painter().line_segment([pos2(br.left(), br.bottom()), pos2(br.right(), br.bottom())], st);
                                        draw_icon(ui.painter(), pos2(br.left() + boff.x + star_w * 0.35, br.center().y), Icon::Star, ACC, 0.62 * k(1.0));
                                        ui.painter().galley(pos2(br.left() + boff.x + star_w, br.center().y - bg.size().y * 0.5), bg, ACC);
                                        if bresp.hovered() {
                                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                        }
                                        if bresp.clicked() {
                                            badge_hit = true;
                                            if let Some(h) = &b.hash {
                                                open_col_for = Some((h.clone(), b.title.clone()));
                                            }
                                        }
                                    }

                                    // Title + metadata below cover
                                    let ty = cov_r.bottom() + k(6.0);
                                    let tg = ui.painter().layout_job(one_line(&b.title, FontId::new(fs(13.0), bold.clone()), FG, tw));
                                    ui.painter().galley(pos2(cell.left(), ty), tg.clone(), FG);
                                    let meta = if b.seen > 0 {
                                        trf!("{}% · {} карт.", "{}% · {} cards", b.pct, fmt_num(b.cards))
                                    } else {
                                        trf!("{} карт.", "{} cards", fmt_num(b.cards))
                                    };
                                    let mg = ui.painter().layout_job(one_line(&meta, FontId::new(fs(11.3), sans.clone()), MUTE, tw));
                                    ui.painter().galley(pos2(cell.left(), ty + tg.size().y + k(2.0)), mg, MUTE);

                                    // Interactions: long press (or right click on desktop) starts multi-select with checkboxes
                                    if !badge_hit {
                                        if sp.picked.is_none() && (cell_resp.long_touched() || cell_resp.secondary_clicked()) {
                                            sp.picked = Some([b.name.clone()].into());
                                            sp.sure = false;
                                            sp.sort_open = false;
                                        } else if let Some(picked) = &mut sp.picked {
                                            if cell_resp.clicked() {
                                                if !picked.remove(&b.name) {
                                                    picked.insert(b.name.clone());
                                                }
                                                sp.sure = false;
                                            }
                                        } else if cell_resp.clicked() {
                                            open_book = Some(b.s);
                                        }
                                    }
                                }
                                ui.add_space(k(10.0));
                            }
                        }
                        ViewMode::List => {
                            section_card(ui, |ui| {
                                for (idx, b) in books.iter().enumerate() {
                                    if idx > 0 {
                                        hairline(ui);
                                    }
                                    let row_h = if phone_ui() { k(64.0) } else { 56.0 };
                                    let row = ui.horizontal(|ui| {
                                        ui.set_min_height(row_h);
                                        ui.add_space(k(4.0));
                                        if let Some(picked) = &mut sp.picked {
                                            let mut on = picked.contains(&b.name);
                                            if ui.checkbox(&mut on, "").changed() {
                                                if on { picked.insert(b.name.clone()); } else { picked.remove(&b.name); }
                                                sp.sure = false;
                                            }
                                        } else {
                                            let sure = sp.confirm.as_deref() == Some(b.name.as_str());
                                            let x = icon_button(
                                                ui,
                                                Icon::Trash,
                                                if sure { tr("убрать?", "remove?") } else { "" },
                                                font(12.0),
                                                if sure { ACC } else { MUTE },
                                            )
                                            .on_hover_text(tr("Нажмите дважды, чтобы убрать книгу из библиотеки", "Press twice to remove the book from the library"));
                                            if x.clicked() {
                                                if sure {
                                                    run = Some(library::Op::Remove(vec![b.name.clone()]));
                                                } else {
                                                    sp.confirm = Some(b.name.clone());
                                                }
                                            }
                                        }

                                        // Mini cover thumbnail
                                        let (cov_r, cov_resp) = ui.allocate_exact_size(vec2(k(34.0), k(48.0)), Sense::click());
                                        cx.draw_source_art(ui.painter(), cov_r, b.s, 4.0, true);
                                        ui.add_space(k(6.0));

                                        // Title + progress + stats (clickable to open book), reserving room for ★ badge
                                        let badge_reserve = if !selecting && b.col_count > 0 { k(64.0) } else { k(8.0) };
                                        let text_w = (ui.available_width() - badge_reserve).max(k(90.0));
                                        let text_resp = ui.vertical(|ui| {
                                            ui.set_width(text_w);
                                            ui.spacing_mut().item_spacing.y = k(2.5);
                                            let name = ui.add(
                                                egui::Label::new(egui::RichText::new(&b.title).font(FontId::new(fs(13.8), bold.clone())).color(FG))
                                                    .truncate()
                                                    .sense(Sense::click()),
                                            );
                                            let sub = if b.seen > 0 {
                                                trf!("Прочитано {}% · {} из {} карт.", "Read {}% · {} of {} cards", b.pct, fmt_num(b.seen), fmt_num(b.cards))
                                            } else {
                                                trf!("{} карт.", "{} cards", fmt_num(b.cards))
                                            };
                                            ui.add(egui::Label::new(egui::RichText::new(sub).size(fs(11.5)).color(MUTE)).truncate());
                                            if b.seen > 0 && b.cards > 0 {
                                                let pb_w = (text_w - k(6.0)).clamp(60.0, 220.0);
                                                let (pb, _) = ui.allocate_exact_size(vec2(pb_w, 3.0), Sense::hover());
                                                ui.painter().rect_filled(pb, 2.0, LINE);
                                                let fw = pb.width() * (b.seen as f32 / b.cards as f32).clamp(0.0, 1.0);
                                                ui.painter().rect_filled(Rect::from_min_size(pb.min, vec2(fw.max(2.0), pb.height())), 2.0, ACC);
                                            }
                                            name
                                        }).inner;

                                        // Right-aligned collection badge
                                        if !selecting && b.col_count > 0 {
                                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                                ui.add_space(k(6.0));
                                                let lbl = format!("{}", b.col_count);
                                                if pill_button(ui, &bold, Some(Icon::Star), &lbl, false, true)
                                                    .on_hover_text(tr("Открыть карточки этой книги в коллекции", "Open this book's cards in the collection"))
                                                    .clicked()
                                                    && let Some(h) = &b.hash
                                                {
                                                    open_col_for = Some((h.clone(), b.title.clone()));
                                                }
                                            });
                                        }

                                        cov_resp.union(text_resp)
                                    }).inner;

                                    if row.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if sp.picked.is_none() && (row.long_touched() || row.secondary_clicked()) {
                                        sp.picked = Some([b.name.clone()].into());
                                        sp.sure = false;
                                        sp.sort_open = false;
                                    } else if let Some(picked) = &mut sp.picked {
                                        if row.clicked() {
                                            if !picked.remove(&b.name) {
                                                picked.insert(b.name.clone());
                                            }
                                            sp.sure = false;
                                        }
                                    } else if row.clicked() {
                                        open_book = Some(b.s);
                                    }
                                }
                            });
                        }
                    }
                });
        }

        if prefs_changed {
            cx.save_settings();
        }
        if add {
            self.pick_files();
        }
        if let Some(op) = run {
            cx.page_main();
            cx.library_run(op);
        } else if let Some(s) = open_book {
            cx.emit("book.open", serde_json::json!({ "source": s })); // the book module reads it
        } else if let Some((h, t)) = open_col_for {
            cx.put(Scope::Global, "library.source", serde_json::json!({ "hash": h, "title": t }));
            cx.open_library("collection");
        }
    }
}
