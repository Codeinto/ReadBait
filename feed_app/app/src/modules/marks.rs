//! Bookmarks, notes and highlights (the marks themselves are kept by the core's
//! store, annotations.rs; this is how the reader makes and finds them).
//! - the bookmark left of ⚙ (key b); its long press (right click, Shift+B) writes
//!   a note, the pencil next to it opens the note;
//! - «Маркер» over the selected text makes a highlight; a tap on a highlight
//!   offers «Снять маркер»;
//! - ⚙ → «Закладки» (key m): the page of bookmarks and highlights, by source.

use crate::tr;
use crate::core_ui::{Bind, Cx, Deco, Flow, Input, Module, SelAction, Slot, TopButton, Trigger};
use crate::{ACC, CARD, FG, Icon, MUTE, annotations, data, fmt_num, fs, hairline, icon_button, k, md, nav_row, phone_ui, preview, segmented_control, store};
use eframe::egui::{self, Align2, CornerRadius, FontId, Id, Key, Modifiers, Rect, Sense, Stroke, StrokeKind, pos2, vec2};

/// A card's note being written (the phone: in Android's own dialog, Main.java).
struct NoteEdit {
    s: usize,
    start: usize,
    end: usize,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    text: String,
    #[cfg_attr(target_os = "android", allow(dead_code))]
    focus: bool, // the computer: the field takes the keyboard on its first frame
}

/// One row of the bookmarks page.
struct MarkRow {
    id: u64,
    group: String,       // source title, or «нет в библиотеке»
    card: Option<usize>, // the card it is on now
    text: String,        // the card's start, or the highlighted text
    note: Option<String>,
}

pub(crate) struct Marks {
    note: Option<NoteEdit>,
    hl_pop: Option<(u64, Rect)>, // a tapped highlight: «Снять маркер» over it
    hl_btn: Rect,                // that button
    hl: bool,                    // the page shows the highlights (else the bookmarks)
}

impl Default for Marks {
    fn default() -> Self {
        Marks { note: None, hl_pop: None, hl_btn: Rect::NOTHING, hl: false }
    }
}

impl Marks {
    /// The current card: (source, start, end).
    fn here(cx: &Cx) -> Option<(usize, usize, usize)> {
        let c = &cx.lib().feed.cards[cx.cur()?];
        Some((c.s, c.start, c.end))
    }

    fn toggle_mark(&mut self, cx: &mut Cx) {
        let Some((s, a, b)) = Self::here(cx) else { return };
        let (ann, lib) = cx.ann();
        let on = ann.toggle_bookmark(lib, s, a, b);
        cx.toast(if on { tr("В закладках", "Bookmarked") } else { tr("Закладка снята", "Bookmark removed") });
    }

    /// Opens the note of the current card (a new one makes the card a bookmark).
    fn open_note(&mut self, cx: &mut Cx) {
        let Some((s, start, end)) = Self::here(cx) else { return };
        let text = cx.ann().0.note_at(s, start, end).unwrap_or("").to_owned();
        #[cfg(target_os = "android")]
        crate::android::edit_note(&text);
        self.note = Some(NoteEdit { s, start, end, text, focus: true });
        cx.ctx.request_repaint();
    }

    fn save_note(&mut self, cx: &mut Cx, n: NoteEdit, text: &str) {
        let (ann, lib) = cx.ann();
        let (s, start, end) = (n.s, n.start, n.end);
        let had = ann.note_at(s, start, end).is_some();
        if text.trim().is_empty() && !had && ann.bookmark_at(s, start, end) {
            return; // nothing written, nothing to change
        }
        if text.trim().is_empty() && !had {
            ann.toggle_bookmark(lib, s, start, end);
            return cx.toast(tr("В закладках", "Bookmarked"));
        }
        ann.set_note(lib, s, start, end, text);
        cx.toast(if text.trim().is_empty() { tr("Заметка убрана, закладка осталась", "Note removed, the bookmark stays") } else { tr("Заметка сохранена", "Note saved") });
    }

    /// The note editor: the computer draws it, the phone waits for Android's dialog.
    fn draw_note(&mut self, cx: &mut Cx) {
        let Some(n) = &mut self.note else { return };
        #[cfg(target_os = "android")]
        {
            let _ = n;
            match crate::android::note_result() {
                None => cx.ctx.request_repaint_after(std::time::Duration::from_millis(150)),
                Some(None) => self.note = None,
                Some(Some(t)) => {
                    let n = self.note.take().expect("note");
                    self.save_note(cx, n, &t);
                }
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            let mut act = None; // Some(true): save, Some(false): cancel
            let full = cx.full();
            let bold = cx.fam().sans_bold.clone();
            egui::Area::new(Id::unique("note"))
                .anchor(Align2::CENTER_CENTER, vec2(0.0, -full.height() * 0.1))
                .order(egui::Order::Foreground)
                .show(&cx.ctx, |ui| {
                    egui::Frame::new()
                        .fill(CARD)
                        .stroke(Stroke::new(1.0, ACC))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(420.0_f32.min(full.width() - 40.0));
                            ui.label(egui::RichText::new(tr("Заметка к карточке", "Note on the card")).font(FontId::new(15.0, bold)).color(FG));
                            let r = ui.add(egui::TextEdit::multiline(&mut n.text).desired_rows(4).desired_width(f32::INFINITY).hint_text(tr("коротко, своими словами", "briefly, in your own words")));
                            if n.focus {
                                r.request_focus();
                                n.focus = false;
                            }
                            ui.horizontal(|ui| {
                                if ui.button(tr("Сохранить (Ctrl+Enter)", "Save (Ctrl+Enter)")).clicked() {
                                    act = Some(true);
                                }
                                if ui.button(tr("Отмена (Esc)", "Cancel (Esc)")).clicked() {
                                    act = Some(false);
                                }
                            });
                            ui.label(egui::RichText::new(tr("Пустая заметка оставляет просто закладку", "An empty note leaves just a bookmark")).size(11.5).color(MUTE));
                        });
                });
            if cx.key_with(Modifiers::COMMAND, Key::Enter) {
                act = Some(true);
            }
            if cx.key(Key::Escape) {
                act = Some(false);
            }
            match act {
                Some(true) => {
                    let n = self.note.take().expect("note");
                    let t = n.text.clone();
                    self.save_note(cx, n, &t);
                }
                Some(false) => self.note = None,
                None => {}
            }
        }
    }

    /// «Снять маркер» over a tapped highlight.
    fn draw_unmark_btn(&mut self, cx: &mut Cx) {
        self.hl_btn = Rect::NOTHING;
        let Some((id, at)) = self.hl_pop else { return };
        let ctx = cx.ctx.clone();
        let font = FontId::new(15.0, cx.fam().sans.clone());
        let g = ctx.fonts_mut(|f| f.layout_no_wrap(tr("Снять маркер", "Remove highlight").into(), font, FG));
        let size = g.size() + vec2(32.0, 18.0);
        let full = cx.full();
        let y = if at.top() - size.y - 10.0 > full.top() + 40.0 { at.top() - size.y - 10.0 } else { at.bottom() + 10.0 };
        let x = (at.center().x - size.x / 2.0).clamp(full.left() + 8.0, full.right() - size.x - 8.0);
        let r = Rect::from_min_size(pos2(x, y), size);
        self.hl_btn = r.expand(6.0);
        cx.claim(self.hl_btn);
        let clicked = egui::Area::new(Id::unique("unmark-btn"))
            .fixed_pos(r.min)
            .order(egui::Order::Foreground)
            .show(&ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(size, Sense::click());
                ui.painter().rect(r, 10.0, CARD, Stroke::new(1.0, ACC), StrokeKind::Inside);
                ui.painter().galley(r.min + vec2(16.0, 9.0), g, FG);
                resp.clicked()
            })
            .inner;
        if clicked {
            cx.ann().0.remove(id);
            self.hl_pop = None;
            cx.toast(tr("Маркер снят", "Highlight removed"));
        }
    }

    /// The selected text becomes a highlight: found in the card's source text.
    fn mark_selection(cx: &mut Cx, shown: &str) -> &'static str {
        let Some((s, start, end)) = Self::here(cx) else { return tr("Нет карточки", "No card") };
        let text = store::text(&cx.lib().feed.sources[s].text_file);
        let Some(raw) = text.get(start..end) else { return tr("Текст источника изменился", "The source's text changed") };
        match annotations::locate(raw, shown) {
            Some((a, b)) => {
                let (ann, lib) = cx.ann();
                ann.add_highlight(lib, s, start + a, start + b, shown);
                tr("Маркер", "Highlighted")
            }
            // a compressed card shows text in another order: not found as is
            None => tr("Не нашёл это место в тексте источника", "Could not find this place in the source's text"),
        }
    }

    /// Rows of the bookmarks page: bookmarks and notes one per card, or the highlights.
    fn rows(cx: &mut Cx, hl: bool) -> Vec<MarkRow> {
        use annotations::Kind;
        let kinds: &[Kind] = if hl { &[Kind::Highlight] } else { &[Kind::Bookmark, Kind::Note] };
        let list: Vec<annotations::Ann> = cx.ann().0.list(kinds).into_iter().cloned().collect();
        let mut seen_cards = std::collections::HashSet::new();
        let mut rows = Vec::new();
        for a in list {
            let src = cx.ann().0.source_of(&a);
            let card = src.and_then(|s| {
                let f = &cx.lib().feed;
                f.cards.iter().position(|c| c.s == s && c.start <= a.start && a.start < c.end.max(c.start + 1))
            });
            if !hl && let Some(ix) = card
                && !seen_cards.insert(ix)
            {
                continue;
            }
            let group = src.map_or_else(|| tr("Нет в библиотеке", "Not in the library").to_string(), |s| cx.lib().feed.sources[s].title.clone());
            let text = match (hl, card) {
                (true, _) => preview(a.text.as_deref().unwrap_or(""), 240),
                (false, Some(ix)) => preview(&cx.body(ix).0, 120),
                (false, None) => format!("«{}…»", a.suffix.trim()),
            };
            let note = if hl {
                None
            } else {
                card.and_then(|ix| {
                    let (ann, lib) = cx.ann();
                    let c = &lib.feed.cards[ix];
                    ann.note_at(c.s, c.start, c.end).map(str::to_owned)
                })
                .or_else(|| (a.kind == Kind::Note).then(|| a.text.clone()).flatten())
            };
            rows.push(MarkRow { id: a.id, group, card, text, note });
        }
        rows
    }
}

/// Its place among the modules (lower is asked first; see modules/mod.rs).
pub(crate) const ORDER: u32 = 30;

pub(crate) fn new() -> Box<dyn crate::core_ui::Module> {
    Box::new(Marks::default())
}

impl Module for Marks {
    fn id(&self) -> &'static str {
        "marks"
    }

    fn library_section(&self) -> Option<crate::core_ui::LibSection> {
        Some(crate::core_ui::LibSection { title: tr("Закладки", "Bookmarks"), place: 2, add: None })
    }

    fn any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    /// M: the bookmarks page (again: back to the feed); B: a bookmark on the
    /// card; Shift+B: a note on it.
    fn bindings(&self) -> Vec<Bind> {
        vec![
            Bind { action: "marks.page", input: Input::Key(Key::M, Modifiers::NONE) },
            Bind { action: "marks.note", input: Input::FeedKey(Key::B, Modifiers::SHIFT) },
            Bind { action: "marks.toggle", input: Input::FeedKey(Key::B, Modifiers::NONE) },
        ]
    }

    fn action(&mut self, cx: &mut Cx, action: &str, _t: &Trigger) -> Flow {
        match action {
            "marks.page" => {
                if cx.library_open() == Some(self.id()) {
                    cx.close_settings();
                } else {
                    self.hl = false;
                    cx.open_library("marks");
                }
            }
            "marks.note" => self.open_note(cx),
            "marks.toggle" => self.toggle_mark(cx),
            _ => return Flow::Pass,
        }
        Flow::Eat
    }

    fn modal(&self) -> bool {
        self.note.is_some() // the keyboard writes the note
    }

    /// A tap on marked text: «Снять маркер» instead of the dictionary.
    fn pointer(&mut self, cx: &mut Cx) -> Flow {
        let (pressed, at) = cx.ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.interact_pos()));
        if pressed && at.is_some_and(|q| !self.hl_btn.contains(q)) {
            self.hl_pop = None;
        }
        if let Some(q) = cx.click()
            && let Some((id, r)) = cx.ctx.data(|d| d.get_temp::<Vec<(u64, Rect)>>(Id::unique(md::HL_OUT))).and_then(|v| v.into_iter().find(|(_, r)| r.expand(2.0).contains(q)))
        {
            self.hl_pop = Some((id, r));
            return Flow::Eat;
        }
        Flow::Pass
    }

    /// The card's highlights, for md.rs to paint under the text.
    fn decorate(&self, ann: &annotations::Store, c: &data::Card, d: &mut Deco) {
        d.hl.extend(ann.highlights(c.s, c.start, c.end).into_iter().map(|(id, t)| (id, annotations::norm(&t))));
    }

    fn top_buttons(&mut self, cx: &mut Cx, out: &mut Vec<TopButton>) {
        let Some((s, a, b)) = Self::here(cx) else { return };
        let ann = cx.ann().0;
        let marked = ann.bookmark_at(s, a, b);
        let has_note = ann.note_at(s, a, b).is_some();
        let tip = tr("Закладка (b); заметка: правый клик или Shift+B", "Bookmark (b); note: right click or Shift+B");
        out.push(TopButton { id: "bookmark", icon: Icon::Bookmark(marked), text: String::new(), color: if marked { ACC } else { MUTE }, tip });
        if has_note {
            out.push(TopButton { id: "note", icon: Icon::Note, text: String::new(), color: ACC, tip: tr("Заметка", "Note") });
        }
    }

    fn top_clicked(&mut self, cx: &mut Cx, id: &'static str, resp: &egui::Response) {
        match id {
            // a long press (the computer: right click) writes a note
            "bookmark" if resp.long_touched() || resp.secondary_clicked() => self.open_note(cx),
            "bookmark" if resp.clicked() => self.toggle_mark(cx),
            "note" if resp.clicked() => self.open_note(cx),
            _ => {}
        }
    }

    fn sel_actions(&self, out: &mut Vec<SelAction>) {
        out.push(SelAction { label: tr("Маркер", "Highlight"), fill: md::HL_FILL, k: 0 });
    }

    fn sel_action(&mut self, cx: &mut Cx, _k: u8, text: &str) {
        let msg = Self::mark_selection(cx, text);
        cx.toast(msg);
    }

    fn overlay(&mut self, cx: &mut Cx) {
        self.draw_unmark_btn(cx);
        self.draw_note(cx);
    }

    fn settings(&mut self, cx: &mut Cx, ui: &mut egui::Ui, at: Slot) {
        if at != Slot::Library {
            return;
        }
        let sans = cx.fam().sans.clone();
        let n_marks = cx.ann().0.list(&[annotations::Kind::Bookmark, annotations::Kind::Note, annotations::Kind::Highlight]).len();
        hairline(ui);
        if nav_row(ui, &sans, tr("Закладки", "Bookmarks"), &fmt_num(n_marks), n_marks > 0, true)
            .on_hover_text(tr("Закладки и маркеры (m)", "Bookmarks and highlights (m)"))
            .clicked()
        {
            self.hl = false;
            cx.open_library("marks");
        }
    }

    fn page_title(&self, _page: u8) -> &'static str {
        tr("Закладки", "Bookmarks")
    }

    /// The bookmarks page: one row per card (after a change of card size one card can
    /// hold several marks; they are kept: back at the old size they are separate cards again).
    fn page(&mut self, cx: &mut Cx, ui: &mut egui::Ui, _page: u8) {
        let height = if phone_ui() {
            // the rest of the screen, less the bookmarks / highlights switch when it shows
            let opts = if crate::core_ui::settings::lib_opts(ui.ctx()) { k(56.0) } else { 0.0 };
            (cx.full().bottom() - ui.cursor().top() - k(16.0) - opts).max(k(180.0))
        } else {
            (ui.available_height() - 48.0).max(240.0)
        };
        let (sans, bold) = (cx.fam().sans.clone(), cx.fam().sans_bold.clone());
        let font = |x: f32| FontId::new(fs(x), sans.clone());
        // bookmarks / highlights: under «•••» in the library header (bookmarks by default)
        if crate::core_ui::settings::lib_opts(ui.ctx()) {
            if let Some(pick) = segmented_control(ui, &sans, &bold, &[(0, tr("Закладки", "Bookmarks")), (1, tr("Маркеры", "Highlights"))], Some(usize::from(self.hl))) {
                self.hl = pick == 1;
            }
            ui.add_space(k(6.0));
        }
        let marks = Self::rows(cx, self.hl);
        let hl = self.hl;
        let mut goto = None;
        if marks.is_empty() {
            let t = if hl {
                tr("Маркеров нет. Выделите текст (на телефоне — долгое нажатие на слово, на компьютере — Shift + двойной клик) и нажмите «Маркер»", "No highlights. Select text (on the phone — a long press on a word, on the computer — Shift + double click) and press “Highlight”")
            } else {
                tr("Закладок нет. Значок закладки — справа сверху у карточки (на компьютере клавиша b). Долгое нажатие на него (правый клик, Shift+B) — заметка", "No bookmarks. The bookmark icon is at the card's top right (on the computer the b key). A long press on it (right click, Shift+B) — a note")
            };
            ui.label(egui::RichText::new(t).size(fs(12.5)).color(MUTE));
        }
        egui::ScrollArea::vertical().id_salt("marks-list").max_height(height).auto_shrink([false, true]).show(ui, |ui| {
            let mut last: Option<&str> = None;
            for r in &marks {
                if last != Some(r.group.as_str()) {
                    last = Some(r.group.as_str());
                    ui.add_space(k(6.0));
                    ui.add(egui::Label::new(egui::RichText::new(&r.group).font(FontId::new(fs(13.0), bold.clone())).color(ACC)).truncate());
                }
                ui.horizontal(|ui| {
                    let icon = if hl { Icon::Trash } else { Icon::Bookmark(true) };
                    let tip = if hl { tr("Снять маркер", "Remove highlight") } else { tr("Снять закладку", "Remove bookmark") };
                    if icon_button(ui, icon, "", font(13.0), ACC).on_hover_text(tip).clicked() {
                        let (ann, lib) = cx.ann();
                        match (r.card, hl) {
                            // every bookmark and note of the card, like the button on the card
                            (Some(ix), false) => {
                                let c = &lib.feed.cards[ix];
                                let (s, a, b) = (c.s, c.start, c.end);
                                if ann.bookmark_at(s, a, b) {
                                    ann.toggle_bookmark(lib, s, a, b);
                                }
                            }
                            _ => ann.remove(r.id),
                        }
                    }
                    ui.vertical(|ui| {
                        let col = if r.card.is_some() { FG } else { MUTE };
                        let lbl = egui::Label::new(egui::RichText::new(&r.text).size(fs(13.5)).color(col)).wrap().sense(Sense::click());
                        if ui.add(lbl).on_hover_cursor(egui::CursorIcon::PointingHand).clicked()
                            && let Some(ix) = r.card
                        {
                            goto = Some(ix);
                        }
                        if let Some(n) = &r.note {
                            ui.label(egui::RichText::new(trf!("Заметка: {n}", "Note: {n}")).size(fs(12.5)).color(ACC).italics());
                        }
                    });
                });
            }
        });
        // a bookmarked card: open it in the feed
        if let Some(ix) = goto {
            cx.close_settings();
            cx.goto(ix);
        }
    }
}
