//! Background OCR module:
//! - Browser-style progress bar inside `⚙ → Библиотека` (keeps the reading feed completely clean).
//! - Dedicated `⚙ → Очередь OCR` page with strict sequential queue, global Pause/Resume,
//!   Up/Down reordering (preserving per-page checkpoints), Cancel, and Add Scan.
//! - Seamless insertion of completed books into the live feed without losing the reader's
//!   current card, scroll offset, or reading history.

use crate::tr;
use crate::core_ui::{Cx, Module, Slot};
#[cfg(test)]
use crate::ocr_queue::OcrItem;
#[cfg(not(target_os = "android"))]
use crate::ocr_queue::ActiveWorker;
#[cfg(not(target_os = "android"))]
use crate::ocr_queue::WorkerMsg;
use crate::ocr_queue::{self, QueueState};
use crate::{ACC, BG, CARD, FG, Icon, LINE, MUTE, dp, draw_icon, fs, hairline, icon_button, k, library, nav_row, one_line, phone_ui, pill_button};
use eframe::egui::{self, CornerRadius, FontId, Id, Rect, Sense, Stroke, StrokeKind, pos2, vec2};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

enum Picking {
    #[cfg(not(target_os = "android"))]
    Dialog(std::sync::mpsc::Receiver<Vec<PathBuf>>),
    #[cfg(target_os = "android")]
    Phone,
}

struct CompletedNote {
    title: String,
    duplicate: bool,
}

#[derive(Default)]
pub(crate) struct Ocr {
    loaded: bool,
    queue: QueueState,
    #[cfg(not(target_os = "android"))]
    active: Option<ActiveWorker>,
    #[cfg(target_os = "android")]
    last_mtime: Option<std::time::SystemTime>,
    #[cfg(target_os = "android")]
    last_poll: Option<Instant>,
    #[cfg(target_os = "android")]
    service_synced: bool,
    completed: Vec<CompletedNote>,
    picking: Option<Picking>,
}

impl Ocr {
    /// For `ui_check`: populates a realistic paused/active OCR queue without spawning `rb-ocr`.
    #[cfg(test)]
    pub(crate) fn seed_demo(&mut self) {
        self.loaded = true;
        self.queue = QueueState {
            paused: false,
            next_id: 4,
            items: vec![
                OcrItem {
                    id: 1,
                    title: "Чехов — Остров Сахалин (скан).pdf".into(),
                    input_path: PathBuf::from("/tmp/demo1.pdf"),
                    input_hash: "demo1".into(),
                    work_dir: PathBuf::from("/tmp/demo_work_1"),
                    done_pages: 7,
                    total_pages: 18,
                    last_error: None,
                },
                OcrItem {
                    id: 2,
                    title: "ResNet_2015_scan.pdf".into(),
                    input_path: PathBuf::from("/tmp/demo2.pdf"),
                    input_hash: "demo2".into(),
                    work_dir: PathBuf::from("/tmp/demo_work_2"),
                    done_pages: 3,
                    total_pages: 12,
                    last_error: None,
                },
                OcrItem {
                    id: 3,
                    title: "Ландау_Лифшиц_том1.djvu".into(),
                    input_path: PathBuf::from("/tmp/demo3.djvu"),
                    input_hash: "demo3".into(),
                    work_dir: PathBuf::from("/tmp/demo_work_3"),
                    done_pages: 0,
                    total_pages: 0,
                    last_error: None,
                },
            ],
        };
        self.completed = vec![CompletedNote {
            title: "Фейнман_лекции_гл1.pdf".into(),
            duplicate: false,
        }];
    }

    fn ensure_loaded(&mut self, base: &Path) {
        if !self.loaded {
            self.queue = QueueState::load_locked(base);
            self.loaded = true;
            #[cfg(target_os = "android")]
            {
                self.last_mtime = QueueState::modified(base);
                if !self.service_synced && self.queue.desired_active_id().is_some() {
                    self.service_synced = true;
                    crate::android::sync_ocr_service(true);
                }
            }
        }
    }

    /// Reconciles the single active worker with `queue.desired_active_id()`.
    /// Guarantees: at most 1 worker, strictly `items[0]`, frozen when `paused`.
    #[cfg(not(target_os = "android"))]
    fn sync_worker(&mut self, base: &Path) {
        let desired = self.queue.desired_active_id();
        if let Some(w) = &self.active
            && Some(w.id) != desired
        {
            w.stop();
            self.active = None;
        }
        if self.active.is_none()
            && let Some(id) = desired
            && let Some(item) = self.queue.items.first().filter(|it| it.id == id).cloned()
        {
            self.active = Some(ocr_queue::spawn_worker(base, item));
        }
    }

    #[cfg(target_os = "android")]
    fn notify_service(&mut self, base: &Path) {
        self.last_mtime = QueueState::modified(base);
        self.service_synced = true;
        crate::android::sync_ocr_service(self.queue.desired_active_id().is_some());
    }

    /// Mutates `ocr_queue.json` (cross-process locked on Android, in-memory + save on desktop)
    /// and syncs the worker / service when `sync_if(&result)` is true.
    fn mutate_queue<T>(
        &mut self,
        base: &Path,
        f: impl FnOnce(&mut QueueState) -> T,
        sync_if: impl FnOnce(&T) -> bool,
    ) -> T {
        #[cfg(target_os = "android")]
        {
            let (st, res) = QueueState::mutate(base, f);
            self.queue = st;
            if sync_if(&res) {
                self.notify_service(base);
            }
            res
        }
        #[cfg(not(target_os = "android"))]
        {
            let res = f(&mut self.queue);
            if sync_if(&res) {
                self.queue.save(base);
                #[cfg(not(test))]
                self.sync_worker(base);
            }
            res
        }
    }

    fn toggle_pause(&mut self, base: &Path) {
        self.mutate_queue(
            base,
            |q| {
                if q.items.is_empty() {
                    q.paused = false;
                    return false;
                }
                q.paused = !q.paused;
                if !q.paused
                    && let Some(top) = q.items.first_mut()
                {
                    top.last_error = None;
                }
                true
            },
            |&changed| changed,
        );
    }

    fn move_up(&mut self, base: &Path, idx: usize) {
        let Some(id) = self.queue.items.get(idx).map(|it| it.id) else { return };
        self.mutate_queue(
            base,
            |q| q.items.iter().position(|it| it.id == id).is_some_and(|pos| q.move_up(pos)),
            |&moved| moved,
        );
    }

    fn move_down(&mut self, base: &Path, idx: usize) {
        let Some(id) = self.queue.items.get(idx).map(|it| it.id) else { return };
        self.mutate_queue(
            base,
            |q| q.items.iter().position(|it| it.id == id).is_some_and(|pos| q.move_down(pos)),
            |&moved| moved,
        );
    }

    fn cancel_item(&mut self, base: &Path, idx: usize) {
        let Some(id) = self.queue.items.get(idx).map(|it| it.id) else { return };
        #[cfg(not(target_os = "android"))]
        if let Some(w) = &self.active
            && w.id == id
        {
            w.stop();
            self.active = None;
        }
        let removed = self.mutate_queue(
            base,
            |q| {
                let pos = q.items.iter().position(|it| it.id == id)?;
                let removed = q.remove(pos);
                if q.items.is_empty() {
                    q.paused = false;
                }
                removed
            },
            Option::is_some,
        );
        if let Some(removed) = removed {
            ocr_queue::cleanup_item_files(&removed);
        }
    }

    fn pick_scans(&mut self) {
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
                let files = rfd::FileDialog::new()
                    .set_title(tr("Добавить сканы в очередь OCR", "Add scans to the OCR queue"))
                    .add_filter(tr("Сканы (PDF, DjVu)", "Scans (PDF, DjVu)"), ocr_queue::OCR_EXTS)
                    .pick_files();
                let files = match files {
                    None if t0.elapsed().as_millis() < 300 => library::pick_fallback(),
                    f => f.unwrap_or_default(),
                };
                let _ = tx.send(files);
            });
            self.picking = Some(Picking::Dialog(rx));
        }
    }

    fn poll_picker(&mut self, cx: &mut Cx) {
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
            cx.ctx.request_repaint_after(Duration::from_millis(200));
            return;
        };
        self.picking = None;
        let base = cx.base().to_path_buf();
        let mut added = 0usize;
        for f in &files {
            if let Ok(h) = library::hash_file(f)
                && ocr_queue::stage_scan(&base, f, &h).is_ok()
            {
                added += 1;
            }
        }
        // staged copies are in ocr_inbox now; only this pick's files go
        #[cfg(target_os = "android")]
        crate::android::drop_picked(&files);
        if added > 0 {
            cx.ctx.request_repaint();
        }
    }

    #[cfg(not(target_os = "android"))]
    fn drain_worker(&mut self, cx: &mut Cx) {
        let Some(w) = &self.active else { return };
        let mut finished = false;
        let mut changed = false;
        while let Ok(msg) = w.rx.try_recv() {
            match msg {
                WorkerMsg::Progress { id, done, total } => {
                    if let Some(it) = self.queue.items.iter_mut().find(|it| it.id == id) {
                        if it.done_pages != done || it.total_pages != total {
                            it.done_pages = done;
                            it.total_pages = total;
                            changed = true;
                        }
                    }
                }
                WorkerMsg::Done { id, title, duplicate } => {
                    finished = true;
                    changed = true;
                    if let Some(pos) = self.queue.items.iter().position(|it| it.id == id) {
                        self.queue.items.remove(pos);
                    }
                    self.completed.insert(0, CompletedNote { title: title.clone(), duplicate });
                    if self.completed.len() > 8 {
                        self.completed.truncate(8);
                    }
                    if duplicate {
                        cx.toast(trf!("Уже в ленте: {title}", "Already in the feed: {title}"));
                    } else {
                        cx.library_refresh(trf!("Распознано: {title}", "Recognized: {title}"));
                    }
                }
                WorkerMsg::Failed { id, err } => {
                    finished = true;
                    changed = true;
                    if let Some(it) = self.queue.items.iter_mut().find(|it| it.id == id) {
                        it.last_error = Some(err.clone());
                    }
                    // Freeze the queue on error so nothing skips ahead silently.
                    self.queue.paused = true;
                    cx.toast(trf!("OCR на паузе: {err}", "OCR paused: {err}"));
                }
                WorkerMsg::Stopped => {
                    finished = true;
                }
            }
        }
        if finished {
            self.active = None;
        }
        if changed {
            let base = cx.base().to_path_buf();
            self.queue.save(&base);
        }
        if self.active.is_some() {
            cx.ctx.request_repaint_after(Duration::from_millis(150));
        }
    }
}

/// Draws a thin rounded progress bar (determinate, or smooth indeterminate when `total == 0` & active).
fn paint_progress_bar(
    p: &egui::Painter,
    rect: Rect,
    done: usize,
    total: usize,
    active: bool,
    now: f64,
    alpha: f32,
) {
    let r = rect.height() * 0.5;
    p.rect_filled(rect, r, LINE.gamma_multiply(alpha));
    let fill_col = if active { ACC } else { MUTE }.gamma_multiply(alpha);
    if total > 0 {
        let frac = (done as f32 / total as f32).clamp(0.0, 1.0);
        let w = (rect.width() * frac).max(if done > 0 { rect.height() } else { 0.0 });
        if w > 0.0 {
            let fill = Rect::from_min_size(rect.min, vec2(w, rect.height()));
            p.rect_filled(fill, r, fill_col);
        }
    } else if active {
        // Indeterminate smooth sweep while loading model / first page.
        let t = (now * 0.75).fract() as f32;
        let seg = rect.width() * 0.28;
        let x0 = rect.left() + (rect.width() + seg) * t - seg;
        let fill = Rect::from_min_max(
            pos2(x0.max(rect.left()), rect.top()),
            pos2((x0 + seg).min(rect.right()), rect.bottom()),
        );
        if fill.width() > 0.5 {
            p.rect_filled(fill, r, fill_col);
        }
    }
}

/// Its place among the modules (lower is asked first; see modules/mod.rs).
pub(crate) const ORDER: u32 = 40;

pub(crate) fn new() -> Box<dyn crate::core_ui::Module> {
    Box::new(Ocr::default())
}

impl Module for Ocr {
    fn id(&self) -> &'static str {
        "ocr"
    }

    fn library_section(&self) -> Option<crate::core_ui::LibSection> {
        Some(crate::core_ui::LibSection { title: "OCR", place: 3, add: None })
    }

    fn any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn poll(&mut self, cx: &mut Cx) {
        let base = cx.base().to_path_buf();
        self.ensure_loaded(&base);
        self.poll_picker(cx);

        // Drain scans silently handed off from `library::apply` or our own picker.
        let incoming = ocr_queue::take_incoming();
        if !incoming.is_empty() {
            self.mutate_queue(
                &base,
                |q| incoming.into_iter().fold(false, |any, scan| q.push_staged(&base, scan) || any),
                |&inserted| inserted,
            );
        }

        #[cfg(target_os = "android")]
        {
            let due = self.last_poll.is_none_or(|t| t.elapsed() >= Duration::from_millis(200));
            if due {
                self.last_poll = Some(Instant::now());
                let mtime = QueueState::modified(&base);
                if mtime != self.last_mtime {
                    self.last_mtime = mtime;
                    self.queue = QueueState::load_locked(&base);
                    cx.ctx.request_repaint();
                }
                for done in ocr_queue::take_pending_completions(&base) {
                    self.completed.insert(
                        0,
                        CompletedNote {
                            title: done.title.clone(),
                            duplicate: done.duplicate,
                        },
                    );
                    if self.completed.len() > 8 {
                        self.completed.truncate(8);
                    }
                    if done.duplicate {
                        cx.toast(trf!("Уже в ленте: {}", "Already in the feed: {}", done.title));
                    } else {
                        cx.library_refresh(trf!("Распознано: {}", "Recognized: {}", done.title));
                    }
                }
            }
            if self.queue.desired_active_id().is_some() {
                cx.ctx.request_repaint_after(Duration::from_millis(250));
            }
        }

        #[cfg(not(target_os = "android"))]
        {
            self.drain_worker(cx);
            // Start/reconcile the single sequential worker (skipped under unit tests with demo seed).
            #[cfg(not(test))]
            self.sync_worker(&base);
        }
    }

    /// Entry point inside `⚙ → БИБЛИОТЕКА` (progress bar when active/paused, compact row when idle).
    fn settings(&mut self, cx: &mut Cx, ui: &mut egui::Ui, at: Slot) {
        if at != Slot::Library {
            return;
        }
        let base = cx.base().to_path_buf();
        let sans = cx.fam().sans.clone();
        self.ensure_loaded(&base);

        let Some(top) = self.queue.items.first().cloned() else {
            hairline(ui);
            let (val, acc) = if !self.completed.is_empty() {
                (trf!("готово {}", "{} done", self.completed.len()), true)
            } else {
                (tr("сканы PDF / DjVu", "PDF / DjVu scans").to_owned(), false)
            };
            if nav_row(ui, &sans, tr("Очередь OCR", "OCR queue"), &val, acc, true).clicked() {
                cx.open_library("ocr");
            }
            return;
        };

        let total_items = self.queue.items.len();
        let paused = self.queue.paused;
        let d = if phone_ui() { dp() } else { 1.0 };
        let sans_bold = cx.fam().sans_bold.clone();

        hairline(ui);
        ui.add_space(k(4.0));
        let pad_x = k(4.0);
        let bar_w = (ui.available_width() - pad_x * 2.0).max(k(200.0));
        let bar_h = 54.0 * d;
        let (outer_r, _) = ui.allocate_exact_size(vec2(ui.available_width(), bar_h), Sense::hover());
        let r = Rect::from_min_size(pos2(outer_r.left() + pad_x, outer_r.top()), vec2(bar_w, bar_h));
        let p = ui.painter();

        let border_col = if paused { LINE } else { ACC.gamma_multiply(0.65) };
        p.rect(
            r,
            CornerRadius::same((9.0 * d) as u8),
            if phone_ui() { BG } else { CARD },
            Stroke::new(1.0, border_col),
            StrokeKind::Inside,
        );

        let btn_sz = 36.0 * d;
        let btn_rect = Rect::from_center_size(
            pos2(r.right() - 8.0 * d - btn_sz * 0.5, r.center().y - 1.5 * d),
            vec2(btn_sz, btn_sz),
        );
        let body_rect = Rect::from_min_max(r.min, pos2(btn_rect.left() - 2.0 * d, r.max.y));
        let body_resp = ui.interact(body_rect, Id::unique("ocr-settings-open"), Sense::click());
        let btn_resp = ui.interact(btn_rect, Id::unique("ocr-settings-pause"), Sense::click());

        if btn_resp.hovered() || btn_resp.is_pointer_button_down_on() {
            p.circle_filled(btn_rect.center(), btn_sz * 0.48, LINE);
        }
        draw_icon(
            p,
            btn_rect.center(),
            if paused { Icon::Play } else { Icon::Pause },
            if paused { ACC } else { FG },
            0.9 * d,
        );
        if body_resp.hovered() || btn_resp.hovered() {
            cx.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        let dot_c = pos2(r.left() + 14.0 * d, r.top() + 16.0 * d);
        let dot_a = if paused {
            0.55
        } else {
            0.65 + 0.35 * (cx.now * 3.0).sin() as f32
        };
        p.circle_filled(dot_c, 3.8 * d, (if paused { MUTE } else { ACC }).gamma_multiply(dot_a));

        let text_left = r.left() + 24.0 * d;
        let text_right = btn_rect.left() - 8.0 * d;
        let extra_badge = (total_items > 1).then(|| format!("+{}", total_items - 1));
        let badge_g = extra_badge.as_ref().map(|b| {
            p.layout_no_wrap(b.clone(), FontId::new(11.0 * d, sans_bold.clone()), ACC)
        });
        let badge_w = badge_g.as_ref().map_or(0.0, |g| g.size().x + 12.0 * d);
        let title_max_w = (text_right - text_left - badge_w).max(40.0 * d);
        let title_g = p.layout_job(one_line(
            &top.title,
            FontId::new(12.5 * d, sans_bold.clone()),
            FG,
            title_max_w,
        ));
        p.galley(pos2(text_left, r.top() + 8.0 * d), title_g.clone(), FG);

        if let Some(bg) = badge_g {
            let bx = (text_left + title_g.size().x + 6.0 * d).min(text_right - bg.size().x - 8.0 * d);
            let br = Rect::from_min_size(pos2(bx, r.top() + 8.0 * d), bg.size() + vec2(8.0 * d, 2.0 * d));
            p.rect_filled(br, 6.0 * d, LINE);
            p.galley(br.min + vec2(4.0 * d, 1.0 * d), bg, ACC);
        }

        let sub = if paused {
            if top.total_pages > 0 {
                let pct = (top.fraction() * 100.0).round() as u32;
                trf!("Пауза · {} / {} стр. ({pct}%) · открыть очередь", "Paused · {} / {} pp. ({pct}%) · open the queue", top.done_pages, top.total_pages)
            } else {
                tr("Пауза · открыть очередь OCR", "Paused · open the OCR queue").into()
            }
        } else if top.total_pages > 0 {
            let pct = (top.fraction() * 100.0).round() as u32;
            trf!("OCR · {} / {} стр. ({pct}%) · открыть очередь", "OCR · {} / {} pp. ({pct}%) · open the queue", top.done_pages, top.total_pages)
        } else {
            tr("OCR · подготовка…", "OCR · preparing…").into()
        };
        let sub_g = p.layout_job(one_line(
            &sub,
            FontId::new(11.0 * d, sans.clone()),
            MUTE,
            (text_right - text_left).max(40.0 * d),
        ));
        p.galley(pos2(text_left, r.top() + 25.0 * d), sub_g, MUTE);

        let prog_h = 3.5 * d;
        let prog_rect = Rect::from_min_max(
            pos2(r.left() + 10.0 * d, r.bottom() - 5.5 * d - prog_h),
            pos2(r.right() - 10.0 * d, r.bottom() - 5.5 * d),
        );
        paint_progress_bar(p, prog_rect, top.done_pages, top.total_pages, !paused, cx.now, 1.0);
        ui.add_space(k(3.0));

        if !paused && top.total_pages == 0 {
            cx.ctx.request_repaint_after(Duration::from_millis(40));
        }
        if btn_resp.clicked() {
            self.toggle_pause(&base);
        } else if body_resp.clicked() {
            cx.open_library("ocr");
        }
    }

    fn page_title(&self, _page: u8) -> &'static str {
        tr("Очередь OCR", "OCR queue")
    }

    /// Dedicated `⚙ → Очередь OCR` window: pause/resume all, reorder up/down, cancel, add scan.
    fn page(&mut self, cx: &mut Cx, ui: &mut egui::Ui, _page: u8) {
        let base = cx.base().to_path_buf();
        self.ensure_loaded(&base);

        let sans = cx.fam().sans.clone();
        let sans_bold = cx.fam().sans_bold.clone();
        let font = |x: f32| FontId::new(fs(x), sans.clone());

        // the explanation: under «•••» in the library header
        if crate::core_ui::settings::lib_opts(ui.ctx()) {
            ui.label(
                egui::RichText::new(
                    tr("Фоновое распознавание сканов PDF и DjVu (только ЦП). Книги идут по одной и добавляются в ленту автоматически.", "Background recognition of PDF and DjVu scans (CPU only). Books go one at a time and join the feed automatically."),
                )
                .size(fs(12.0))
                .color(MUTE),
            );
            ui.add_space(k(6.0));
        }

        // Action row: Global Pause/Resume + Add Scan
        let mut do_toggle_pause = false;
        let mut do_pick = false;
        let has_items = !self.queue.items.is_empty();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = k(8.0);
            let (icon, text, acc) = if self.queue.paused {
                (Icon::Play, tr("Продолжить", "Resume"), true)
            } else {
                (Icon::Pause, tr("Пауза", "Pause"), false)
            };
            if pill_button(ui, &sans, Some(icon), text, acc, has_items).clicked() {
                do_toggle_pause = true;
            }
            let picking = self.picking.is_some();
            if pill_button(ui, &sans, Some(Icon::Plus), tr("Добавить скан", "Add a scan"), true, !picking).clicked() {
                do_pick = true;
            }
        });

        ui.add_space(k(6.0));

        if !has_items {
            ui.label(
                egui::RichText::new(tr("Очередь пуста. Добавьте скан здесь или через «Добавить файлы…» — распознавание пойдёт в фоне без всплывающих окон.", "The queue is empty. Add a scan here or with “Add files…” — recognition runs in the background without pop-ups."))
                    .size(fs(13.0))
                    .color(MUTE),
            );
        } else {
            let summary = if self.queue.paused {
                trf!("На паузе · в очереди {}. Поднимите нужную книгу вверх — она начнётся первой при продолжении.", "Paused · {} in the queue. Move the book you want to the top — it starts first on resume.", self.queue.items.len())
            } else {
                trf!("Активна верхняя книга · всего в очереди {}", "The top book is active · {} in the queue", self.queue.items.len())
            };
            ui.label(egui::RichText::new(summary).size(fs(12.0)).color(if self.queue.paused { MUTE } else { ACC }));
        }

        ui.add_space(k(4.0));

        let mut act_up: Option<usize> = None;
        let mut act_down: Option<usize> = None;
        let mut act_cancel: Option<usize> = None;

        let list_h = (cx.full().bottom() - ui.cursor().top() - k(16.0)).max(k(180.0)); // the rest of the screen
        let len = self.queue.items.len();

        egui::ScrollArea::vertical().id_salt("ocr-queue-list").max_height(list_h).auto_shrink([false, true]).show(ui, |ui| {
            for (idx, it) in self.queue.items.iter().enumerate() {
                let is_top = idx == 0;
                let is_running = is_top && !self.queue.paused;
                let card_fill = if is_top { CARD } else { BG };
                let card_stroke = if is_running {
                    Stroke::new(1.0, ACC.gamma_multiply(0.65))
                } else {
                    Stroke::new(1.0, LINE)
                };

                egui::Frame::new()
                    .fill(card_fill)
                    .stroke(card_stroke)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(k(10.0) as i8))
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width()).max(k(200.0)));

                        // Header: index + state tag + filename
                        let tag = if is_running {
                            trf!("{} · Распознаётся", "{} · Recognizing", idx + 1)
                        } else if is_top && self.queue.paused {
                            trf!("{} · Пауза", "{} · Paused", idx + 1)
                        } else if it.done_pages > 0 {
                            trf!("{} · В очереди (сохранено {}/{})", "{} · Queued (saved {}/{})", idx + 1, it.done_pages, it.total_pages)
                        } else {
                            trf!("{} · В очереди", "{} · Queued", idx + 1)
                        };
                        ui.label(
                            egui::RichText::new(tag)
                                .font(FontId::new(fs(11.5), sans_bold.clone()))
                                .color(if is_running { ACC } else { MUTE }),
                        );
                        ui.add(egui::Label::new(egui::RichText::new(&it.title).size(fs(14.0)).color(FG)).truncate());

                        // Progress line + bar
                        let prog_text = if it.total_pages > 0 {
                            let pct = (it.fraction() * 100.0).round() as u32;
                            trf!("{} / {} стр. ({pct}%)", "{} / {} pp. ({pct}%)", it.done_pages, it.total_pages)
                        } else if is_running {
                            tr("Запуск модели и подготовка страниц…", "Starting the model and preparing pages…").into()
                        } else {
                            tr("Ожидает очереди", "Waiting in the queue").into()
                        };
                        ui.label(egui::RichText::new(prog_text).size(fs(12.0)).color(MUTE));
                        let (bar_r, _) = ui.allocate_exact_size(vec2(ui.available_width(), k(5.0)), Sense::hover());
                        paint_progress_bar(ui.painter(), bar_r, it.done_pages, it.total_pages, is_running, cx.now, 1.0);

                        if let Some(err) = &it.last_error {
                            ui.add_space(k(2.0));
                            ui.label(egui::RichText::new(trf!("Ошибка: {err}", "Error: {err}")).size(fs(11.5)).color(egui::Color32::from_rgb(0xe0, 0x8b, 0x79)));
                        }

                        ui.add_space(k(4.0));
                        // Controls: Up, Down, Cancel
                        ui.horizontal(|ui| {
                            ui.add_enabled_ui(idx > 0, |ui| {
                                if icon_button(ui, Icon::Up, "", font(13.0), if idx > 0 { FG } else { MUTE })
                                    .on_hover_text(tr("Поднять выше в очереди", "Move up in the queue"))
                                    .clicked()
                                {
                                    act_up = Some(idx);
                                }
                            });
                            ui.add_enabled_ui(idx + 1 < len, |ui| {
                                if icon_button(ui, Icon::Down, "", font(13.0), if idx + 1 < len { FG } else { MUTE })
                                    .on_hover_text(tr("Опустить ниже в очереди", "Move down in the queue"))
                                    .clicked()
                                {
                                    act_down = Some(idx);
                                }
                            });
                            if icon_button(ui, Icon::Close, tr("Убрать", "Remove"), font(12.5), MUTE)
                                .on_hover_text(tr("Отменить и убрать из очереди", "Cancel and remove from the queue"))
                                .clicked()
                            {
                                act_cancel = Some(idx);
                            }
                        });
                    });
                ui.add_space(k(6.0));
            }

            if !self.completed.is_empty() {
                ui.add_space(k(6.0));
                ui.label(
                    egui::RichText::new(tr("ДОБАВЛЕНО В ЛЕНТУ", "ADDED TO THE FEED"))
                        .font(FontId::new(fs(11.0), sans.clone()))
                        .color(MUTE)
                        .extra_letter_spacing(1.0),
                );
                ui.add_space(k(2.0));
                for c in &self.completed {
                    let line = if c.duplicate {
                        trf!("{} — уже была в ленте", "{} — already was in the feed", c.title)
                    } else {
                        trf!("{} — в ленте", "{} — in the feed", c.title)
                    };
                    ui.add(egui::Label::new(egui::RichText::new(line).size(fs(12.0)).color(ACC)).truncate());
                }
            }
        });

        if do_toggle_pause {
            self.toggle_pause(&base);
        }
        if do_pick {
            self.pick_scans();
        }
        if let Some(i) = act_up {
            self.move_up(&base, i);
        } else if let Some(i) = act_down {
            self.move_down(&base, i);
        } else if let Some(i) = act_cancel {
            self.cancel_item(&base, i);
        }
    }
}
