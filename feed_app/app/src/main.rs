//! Readbait feed window.
//!
//! Usage: readbait [feed.json]
//! Paths are relative to the feed_app folder: mods in mods/order/, settings and
//! the reading log in data/, the feed in ../cards_proto/out/feed.json.
//! Android: the same code as a library, started from android.rs.
#![cfg_attr(target_os = "android", allow(dead_code, unused_imports))]

#[macro_use]
mod i18n; // tr() / trf!: every string in both languages (first: the macro is used below)
#[cfg(target_os = "android")]
mod android;
mod haptics;
mod chrome;
mod data;
mod define;
mod dict;
mod filter;
mod fonts;
mod md;
mod mods;
mod progress;
mod blocks;
mod crash;
#[cfg(test)]
mod render_test;
mod library;
mod ocr_queue;
mod size;
mod store;
mod rbd;
mod squeeze;
mod annotations;
mod earn; // reading points: bytes read, credited once
mod collection; // the collection: cards bought with the bytes read
mod constel; // a collected card's constellation
mod sky; // its sky (raster layers)
mod cardart; // a collected card drawn
mod cover; // book cover thumbnails and title-page fallback
mod core_ui;
mod modules;
pub(crate) use core_ui::*;
pub(crate) use core_ui::theme::*;
pub(crate) use i18n::tr;
// «Слово дня» and its text input: the computer only, not in the phone build
#[cfg(not(target_os = "android"))]
mod textin; // text input for any module; shortcuts step aside while typing
mod tidy;

use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontFamily, FontId, Id, Key, Modifiers, Pos2, Rect, Sense, Stroke, StrokeKind,
    UiBuilder, Vec2, pos2, vec2,
    text::{LayoutJob, TextFormat, TextWrapping},
};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Instant, SystemTime, UNIX_EPOCH};


fn base_dir() -> PathBuf {
    if Path::new("mods").is_dir() {
        return PathBuf::from(".");
    }
    // target/release/readbait → feed_app
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent()?.parent()?.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
}


/// Current UTC time as `YYYY-MM-DDTHH:MM:SSZ`.
fn now_iso() -> String {
    let s = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    let (days, rem) = (s.div_euclid(86400), s.rem_euclid(86400));
    // civil-from-days (H. Hinnant)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

fn main() -> eframe::Result {
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Readbait")
            .with_app_id("readbait")
            .with_maximized(true)
            .with_inner_size([1280.0, 860.0])
            .with_min_inner_size([480.0, 360.0]),
        ..Default::default()
    };
    start(base_dir(), opts)
}

/// Loads the feed in a background thread and opens the window immediately
/// (desktop: `main`, Android: `android::android_main`).
fn start(base: PathBuf, opts: eframe::NativeOptions) -> eframe::Result {
    crash::install(&base.join("data"));
    i18n::load(&base);
    let saved_size = size::saved_size(&base);
    let feed_path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| size::converted_dir(&base).unwrap_or_else(|_| base.join("../convert_bench/out/rust/auto")));
    let job = {
        let (base, feed_path) = (base.clone(), feed_path.clone());
        std::thread::spawn(move || -> Result<data::Library, String> {
            let _guard = library::lib_lock().lock().unwrap();
            let _flock = ocr_queue::file_lock(&base.join("data/library.lock"));
            let lib = data::Library::load_path(&feed_path, saved_size)?;
            if feed_path.is_dir() {
                size::record_size(&base, saved_size);
            }
            progress::init(&lib, &feed_path);
            Ok(lib)
        })
    };
    let boot = DesktopBoot { job: Some(job), app: None, err: None, base, feed_path };
    eframe::run_native("readbait", opts, Box::new(move |_| Ok(Box::new(boot))))
}

/// Shows a lightweight wait screen while per-source feeds are loaded/cut on a background thread.
struct DesktopBoot {
    job: Option<std::thread::JoinHandle<Result<data::Library, String>>>,
    app: Option<App>,
    err: Option<String>,
    base: PathBuf,
    feed_path: PathBuf,
}

impl eframe::App for DesktopBoot {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        if let Some(app) = &mut self.app {
            return app.ui(ui, frame);
        }
        let ctx = ui.ctx().clone();
        if self.job.as_ref().is_some_and(|j| j.is_finished()) {
            match self.job.take().map(|j| j.join()) {
                Some(Ok(Ok(lib))) => {
                    self.app = Some(App::new(&ctx, lib, &self.base, &self.feed_path));
                    ctx.request_repaint();
                    return;
                }
                Some(Ok(Err(e))) => self.err = Some(e),
                _ => self.err = Some(tr("загрузка библиотеки прервалась", "loading the library was interrupted").into()),
            }
        }
        let r = ui.max_rect();
        ui.painter().rect_filled(r, 0.0, BG);
        let msg = match &self.err {
            Some(e) => trf!("Не удалось открыть библиотеку:\n{e}", "Could not open the library:\n{e}"),
            None => tr("Открываю библиотеку…", "Opening the library…").into(),
        };
        ui.painter().text(r.center(), Align2::CENTER_CENTER, msg, FontId::proportional(18.0), MUTE);
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
}


/// A text field has the keyboard (textin.rs; the phone build has no textin: never).
fn typing(ctx: &egui::Context) -> bool {
    #[cfg(not(target_os = "android"))]
    return textin::typing(ctx);
    #[cfg(target_os = "android")]
    {
        let _ = ctx;
        false
    }
}
