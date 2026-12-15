//! Android start: NativeActivity calls `android_main`.
//!
//! The APK carries its bundled data as `data.tar` (feed_app/data and optional
//! `texts/<source>/` without images). On the first start of each APK version it
//! is unpacked into the app's files folder. Images (`img/`), dictionaries (`dict/`)
//! and compression models (`squeeze/`) are separate uncompressed assets read in
//! place: unpacking them would keep every byte twice on the phone.
//! Native code (order/compress mods, converter, topic binary) lives in the APK's
//! lib folder; links to it are made on every start because that folder moves with
//! each install.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use eframe::App as _;
use winit::platform::android::activity::AndroidApp;

/// Changes with every APK build: bundled assets are unpacked again.
const STAMP: &str = env!("RB_STAMP");

/// The activity, for the few Java calls (file picker, clipboard: Main.java).
static APP: std::sync::OnceLock<AndroidApp> = std::sync::OnceLock::new();

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    let _ = APP.set(app.clone());
    let files = app.internal_data_path().unwrap_or_else(|| PathBuf::from("/data/local/tmp/readbait"));
    let base = files.join("feed_app");
    crate::i18n::load(&base);
    // the window opens at once; the library is unpacked behind a "wait" screen
    // (blocking here would stall the activity's lifecycle and Android would report a hang)
    let job = {
        let (app, base) = (app.clone(), base.clone());
        std::thread::spawn(move || -> Result<crate::data::Library, String> {
            let updated = unpack(&app, &files)?;
            link_native(&files);
            // copies left by a pick that never reached the library (the app was closed
            // with it in line, which lives only in memory)
            let _ = fs::remove_dir_all(files.join("picked"));
            let _ = std::env::set_current_dir(&base);
            // the reader's own additions / removals survive an APK update
            if updated {
                crate::library::after_update(&base)?;
            }
            crate::crash::install(&base.join("data"));
            let _guard = crate::library::lib_lock().lock().unwrap();
            let _flock = crate::ocr_queue::file_lock(&base.join("data/library.lock"));
            let texts = base.join("../texts");
            let saved_size = crate::size::saved_size(&base);
            // the APK brings no library: until the first book is added the feed is empty
            let lib = if texts.is_dir() {
                let l = crate::data::Library::load_dir(&texts, saved_size)?;
                crate::size::record_size(&base, saved_size);
                l
            } else {
                crate::data::Library::empty()
            };
            crate::progress::init(&lib, &texts);
            Ok(lib)
        })
    };
    let opts = eframe::NativeOptions { android_app: Some(app), ..Default::default() };
    let boot = Boot { job: Some(job), app: None, err: None, base, nav_bottom: 0.0 };
    let _ = eframe::run_native("readbait", opts, Box::new(move |_| Ok(Box::new(boot))));
}

/// The app once the library is ready; until then a line of text.
struct Boot {
    job: Option<std::thread::JoinHandle<Result<crate::data::Library, String>>>,
    app: Option<crate::App>,
    err: Option<String>,
    base: PathBuf,
    nav_bottom: f32, // last system navigation bar inset (ignores transient IME from native dialogs)
}

impl eframe::App for Boot {
    /// The system bars (the back / home buttons below, the status bar or a camera
    /// cutout above) take part of the window: everything is laid out inside the rest.
    /// Text input on Android runs in native AlertDialogs, so transient soft-keyboard
    /// insets (> 15% of window height) are ignored to avoid clipping/flickering the UI behind them.
    fn raw_input_hook(&mut self, ctx: &eframe::egui::Context, raw: &mut eframe::egui::RawInput) {
        let Some(app) = APP.get() else { return };
        let Some(w) = app.native_window() else { return };
        let (cr, ww, wh) = (app.content_rect(), w.width() as f32, w.height() as f32);
        if cr.right <= cr.left || cr.bottom <= cr.top {
            return;
        }
        let ppp = ctx.pixels_per_point();
        let bottom_px = (wh - cr.bottom as f32).max(0.0);
        if bottom_px <= wh * 0.15 {
            self.nav_bottom = bottom_px / ppp;
        }
        let m = eframe::egui::epaint::MarginF32 {
            left: cr.left as f32 / ppp,
            top: cr.top as f32 / ppp,
            right: (ww - cr.right as f32).max(0.0) / ppp,
            bottom: self.nav_bottom,
        };
        raw.safe_area_insets = Some(eframe::egui::SafeAreaInsets(m));
    }

    fn ui(&mut self, ui: &mut eframe::egui::Ui, frame: &mut eframe::Frame) {
        high_refresh();
        frame_rate(ui.ctx());
        if let Some(app) = &mut self.app {
            return app.ui(ui, frame);
        }
        let ctx = ui.ctx().clone();
        if self.job.as_ref().is_some_and(|j| j.is_finished()) {
            match self.job.take().map(|j| j.join()) {
                Some(Ok(Ok(lib))) => {
                    let texts = self.base.join("../texts");
                    self.app = Some(crate::App::new(&ctx, lib, &self.base, &texts));
                    ctx.request_repaint();
                    return;
                }
                Some(Ok(Err(e))) => self.err = Some(e),
                _ => self.err = Some(crate::tr("распаковка прервалась", "unpacking was interrupted").into()),
            }
        }
        let r = ui.max_rect();
        ui.painter().rect_filled(r, 0.0, crate::BG);
        let msg = match &self.err {
            Some(e) => trf!("Не удалось открыть библиотеку:\n{e}", "Could not open the library:\n{e}"),
            None => crate::tr("Открываю библиотеку…\nПервый запуск дольше: распаковка", "Opening the library…\nThe first start takes longer: unpacking").into(),
        };
        ui.painter().text(r.center(), eframe::egui::Align2::CENTER_CENTER, msg, eframe::egui::FontId::proportional(18.0), crate::MUTE);
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    }
}

/// Asks for the screen's top refresh rate (90/120 Hz): without it many phones
/// give an app 60. ANativeWindow_setFrameRate is Android 11+, looked up at run
/// time (minSdk is 28); once per window, the window changes on resume.
fn high_refresh() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static DONE: AtomicUsize = AtomicUsize::new(0);
    let Some(w) = APP.get().and_then(|a| a.native_window()) else { return };
    let ptr = w.ptr().as_ptr() as usize;
    if DONE.swap(ptr, Ordering::Relaxed) == ptr {
        return;
    }
    unsafe extern "C" {
        fn dlopen(name: *const std::ffi::c_char, flags: i32) -> *mut std::ffi::c_void;
        fn dlsym(h: *mut std::ffi::c_void, name: *const std::ffi::c_char) -> *mut std::ffi::c_void;
    }
    unsafe {
        let h = dlopen(c"libandroid.so".as_ptr(), 2);
        if h.is_null() {
            return;
        }
        // Android 12+: the plain call only switches when the switch is seamless, which on
        // many phones 60 → 120 is not, so the app stayed at 60; ALWAYS (1) switches anyway
        let f = dlsym(h, c"ANativeWindow_setFrameRateWithChangeStrategy".as_ptr());
        if !f.is_null() {
            let f: extern "C" fn(*mut std::ffi::c_void, f32, i8, i8) -> i32 = std::mem::transmute(f);
            f(ptr as *mut _, 120.0, 0, 1);
            return;
        }
        let f = dlsym(h, c"ANativeWindow_setFrameRate".as_ptr());
        if !f.is_null() {
            let f: extern "C" fn(*mut std::ffi::c_void, f32, i8) -> i32 = std::mem::transmute(f);
            f(ptr as *mut _, 120.0, 0);
        }
    }
}

/// Logs the real frame rate while something moves (adb logcat -s RustStdoutStderr):
/// frames closer than 50 ms apart count as one run of animation; a run of 1 s or
/// more is reported. 60 here on a 120 Hz screen means the display mode did not switch.
fn frame_rate(ctx: &eframe::egui::Context) {
    use std::sync::Mutex;
    static RUN: Mutex<(f64, f64, u32)> = Mutex::new((0.0, 0.0, 0)); // start, last frame, frames
    let now = ctx.input(|i| i.time);
    let mut r = RUN.lock().unwrap();
    if now == r.1 {
        return; // the same frame drawn again (a discarded pass)
    }
    if now - r.1 > 0.05 {
        let len = r.1 - r.0;
        if len >= 1.0 {
            eprintln!("readbait: {:.0} кадров/с ({} кадров за {:.1} с)", r.2 as f64 / len, r.2, len);
        }
        *r = (now, now, 0);
    } else {
        r.1 = now;
        r.2 += 1;
    }
}

/// Unpacks the APK's library once per APK version; true when it did.
fn unpack(app: &AndroidApp, files: &Path) -> Result<bool, String> {
    let stamp_file = files.join("unpacked.txt");
    if fs::read_to_string(&stamp_file).is_ok_and(|s| s == STAMP) {
        return Ok(false);
    }
    // sources the reader removed do not come back with the update
    let removed: Vec<PathBuf> =
        crate::library::Index::load(&files.join("feed_app")).removed.iter().map(|n| Path::new("texts").join(n)).collect();
    let mut asset = app.asset_manager().open(c"data.tar").ok_or(crate::tr("нет data.tar в APK", "no data.tar in the APK"))?;
    let settings = files.join("feed_app/data/settings.json");
    let keep_settings = settings.exists();
    let mut ar = tar::Archive::new(ReadAsset(&mut asset));
    ar.set_preserve_mtime(false); // cut caches must look newer than the cutter binaries
    // images, dictionaries and compression models are read from the APK itself
    // (store.rs, blocks.rs); copies an older version unpacked are deleted
    for d in ["feed_app/data/dict", "feed_app/data/squeeze", "feed_app/data/cut"] {
        let _ = fs::remove_dir_all(files.join(d));
    }
    for e in ar.entries().map_err(|e| e.to_string())? {
        let mut e = e.map_err(|e| e.to_string())?;
        let rel = e.path().map_err(|e| e.to_string())?.into_owned();
        if rel.file_name().is_some_and(|n| n == "images.lst") {
            if let Some(dir) = rel.parent() {
                let _ = fs::remove_dir_all(files.join(dir).join("images"));
            }
        }
        if keep_settings && rel == Path::new("feed_app/data/settings.json") {
            continue; // the reader's own settings survive an update
        }
        if removed.iter().any(|r| rel.starts_with(r)) {
            continue;
        }
        e.unpack_in(files).map_err(|err| format!("{}: {err}", rel.display()))?;
    }
    // remove legacy monolithic feed.json/cards.json from older APK installs
    let _ = fs::remove_dir_all(files.join("cards_proto"));
    fs::write(&stamp_file, STAMP).map_err(|e| e.to_string())?;
    Ok(true)
}

struct ReadAsset<'a>(&'a mut ndk::asset::Asset);

impl Read for ReadAsset<'_> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.0.read(buf)
    }
}

/// The APK's native library folder: where this library was loaded from.
fn native_dir() -> Option<PathBuf> {
    let maps = fs::read_to_string("/proc/self/maps").ok()?;
    let line = maps.lines().find(|l| l.ends_with("/libreadbait.so"))?;
    let path = &line[line.find('/')?..];
    Path::new(path).parent().map(Path::to_path_buf)
}

/// mods/order/<name>.so → lib/libord_<name>.so, mods/compress/<name>.so →
/// lib/libcmp_<name>.so; the cutter binaries for the
/// card size slider → lib/libcards_proto.so, lib/libfeed_data.so; the converter
/// for adding files → lib/librb_convert.so (pdfium: lib/libpdfium.so).
fn link_native(files: &Path) {
    let Some(lib) = native_dir() else { return };
    let order = files.join("feed_app/mods/order");
    let _ = fs::remove_dir_all(&order);
    let _ = fs::create_dir_all(&order);
    for e in fs::read_dir(&lib).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(id) = name.strip_prefix("libord_").and_then(|n| n.strip_suffix(".so")) {
            let _ = std::os::unix::fs::symlink(e.path(), order.join(format!("{id}.so")));
        }
    }
    let compress = files.join("feed_app/mods/compress");
    let _ = fs::remove_dir_all(&compress);
    let _ = fs::create_dir_all(&compress);
    for e in fs::read_dir(&lib).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if let Some(id) = name.strip_prefix("libcmp_").and_then(|n| n.strip_suffix(".so")) {
            let _ = std::os::unix::fs::symlink(e.path(), compress.join(format!("{id}.so")));
        }
    }
    let conv = files.join("convert_bench/rust/target/release");
    let _ = fs::create_dir_all(&conv);
    let _ = fs::remove_file(conv.join("rb-convert"));
    let _ = std::os::unix::fs::symlink(lib.join("librb_convert.so"), conv.join("rb-convert"));

    // «Слово дня» binary (`rb_topic`)
    let topic_bin = lib.join("librb_topic.so");
    if topic_bin.is_file() {
        let topic_dir = files.join("feed_app/mods/topic/target/release");
        let _ = fs::create_dir_all(&topic_dir);
        let _ = fs::remove_file(topic_dir.join("rb_topic"));
        let _ = std::os::unix::fs::symlink(&topic_bin, topic_dir.join("rb_topic"));
    }
}

/// Path to the installed APK on the phone (from `/proc/self/maps`), so child
/// processes like `rb_topic` can read uncompressed `assets/dict/*.bin` in place.
pub fn apk_path() -> Option<PathBuf> {
    static APK: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    APK.get_or_init(|| {
        let maps = fs::read_to_string("/proc/self/maps").ok()?;
        let line = maps.lines().find(|l| l.contains(".apk"))?;
        let path = line[line.find('/')?..].trim();
        let p = PathBuf::from(path);
        p.is_file().then_some(p)
    })
    .clone()
}

// ---------------------------------------------------------------- Java side (Main.java)

fn jni<T>(f: impl FnOnce(&mut jni::JNIEnv, &jni::objects::JObject) -> jni::errors::Result<T>) -> Option<T> {
    let app = APP.get()?;
    let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr() as *mut jni::sys::JavaVM) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    let activity = unsafe { jni::objects::JObject::from_raw(app.activity_as_ptr() as jni::sys::jobject) };
    let r = f(&mut env, &activity);
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    r.ok()
}

/// The phone's language ("ru", "en", …): `Locale.getDefault().getLanguage()`.
pub fn system_lang() -> Option<String> {
    jni(|env, _| {
        let loc = env.call_static_method("java/util/Locale", "getDefault", "()Ljava/util/Locale;", &[])?.l()?;
        let lang = jni::objects::JString::from(env.call_method(&loc, "getLanguage", "()Ljava/lang/String;", &[])?.l()?);
        let s: String = env.get_string(&lang)?.into();
        Ok(s)
    })
}

/// Tells Main.java the interface's language, for its own dialogs (i18n.rs).
pub fn set_lang(en: bool) {
    jni(|env, act| env.call_method(act, "setLang", "(Z)V", &[en.into()]).map(|_| ()));
}

/// Opens the system file picker (Main.java); the files come back through `picked`.
pub fn pick_files() {
    // only the last answer goes: each pick has its own folder, and an earlier one's
    // files may still wait in the library's line (they go with drop_picked)
    if let Some(files) = files_dir() {
        let _ = fs::remove_file(files.join("picked/list.txt"));
    }
    jni(|env, act| env.call_method(act, "pickFiles", "()V", &[]).map(|_| ()));
}

/// The files chosen in the picker, copied into the app; `Some(empty)` when the
/// reader cancelled, `None` while the picker is still open or copying.
pub fn picked() -> Option<Vec<PathBuf>> {
    let list = files_dir()?.join("picked/list.txt");
    let s = fs::read_to_string(&list).ok()?;
    let _ = fs::remove_file(&list);
    Some(s.lines().filter(|l| !l.is_empty()).map(PathBuf::from).collect())
}

/// The copies made for the picker, once they are converted.
/// Deletes the picker's copies of these files (once converted or staged for OCR),
/// and the folders they leave empty. Only these: another pick may still wait in line.
pub fn drop_picked(done: &[PathBuf]) {
    let Some(dir) = files_dir().map(|f| f.join("picked")) else { return };
    for f in done {
        if !f.starts_with(&dir) {
            continue;
        }
        let _ = fs::remove_file(f);
        let mut d = f.parent();
        while let Some(p) = d.filter(|p| *p != dir && p.starts_with(&dir)) {
            if fs::remove_dir(p).is_err() {
                break; // not empty
            }
            d = p.parent();
        }
    }
}

/// Puts text on the system clipboard (egui's own clipboard does not reach Android's).
pub fn copy_text(text: &str) {
    jni_str("copyText", text);
}

/// Fullscreen for «Чистый экран» (chrome.rs): status and navigation bars hidden
/// (a swipe from the edge shows them for a moment), or back to normal.
pub fn immersive(on: bool) {
    jni(|env, act| env.call_method(act, "setImmersive", "(Z)V", &[on.into()]).map(|_| ()));
}

/// A haptic click (haptics.rs): 0 tick, 1 detent, 2 thud. Main.java hands it to
/// the vibration motor, which returns at once.
pub fn haptic(kind: i32) {
    jni(|env, act| env.call_method(act, "haptic", "(I)V", &[kind.into()]).map(|_| ()));
}

/// Plays a reveal sound (Main.java's SoundPool, assets/sfx/): 0..4 a star, 5 a line's
/// scan, 6 the final; `pan` -1 (left) .. 1 (right). -1 as `k` only loads them.
pub fn sound(k: i32, pan: f32) {
    jni(|env, act| env.call_method(act, "sound", "(IF)V", &[k.into(), pan.into()]).map(|_| ()));
}

/// The gravity sensor on or off (Main.java listens while on): a Legendary card's parallax.
pub fn tilt_on(on: bool) {
    jni(|env, act| env.call_method(act, "tiltOn", "(Z)V", &[on.into()]).map(|_| ()));
}

/// Gravity along the screen (m/s²: x to the right, y up) while `tilt_on(true)`.
pub fn tilt() -> Option<(f32, f32)> {
    jni(|env, act| {
        let x = env.call_method(act, "tiltX", "()F", &[])?.f()?;
        let y = env.call_method(act, "tiltY", "()F", &[])?.f()?;
        Ok((x, y))
    })
}

/// A file shipped in the APK, for the rest of the run. Stored uncompressed
/// there, so the system maps it instead of copying it into RAM.
pub fn asset_bytes(name: &str) -> Option<&'static [u8]> {
    let c = std::ffi::CString::new(name).ok()?;
    let a = APP.get()?.asset_manager().open(&c)?;
    let a: &'static mut ndk::asset::Asset = Box::leak(Box::new(a));
    a.buffer().ok()
}

/// An image of a source shipped in the APK (`assets/img/<source>/<file>`),
/// by the path it would have on the phone (`texts/<source>/images/<file>`).
pub fn with_image_asset<T>(path: &str, f: impl FnOnce(&[u8]) -> Option<T>) -> Option<T> {
    let rel = Path::new(path).strip_prefix(files_dir()?.join("texts")).ok()?;
    let mut it = rel.iter();
    let (src, _images, file) = (it.next()?, it.next()?, it.next()?);
    let c = std::ffi::CString::new(format!("img/{}/{}", src.to_str()?, file.to_str()?)).ok()?;
    let mut a = APP.get()?.asset_manager().open(&c)?;
    f(a.buffer().ok()?)
}

fn jni_str(method: &str, text: &str) {
    jni(|env, act| {
        let s = env.new_string(text)?;
        env.call_method(act, method, "(Ljava/lang/String;)V", &[(&s).into()]).map(|_| ())
    });
}

fn open_dialog(file: &str, method: &str, initial: &str) {
    if let Some(files) = files_dir() {
        let _ = fs::remove_file(files.join(file));
    }
    jni_str(method, initial);
}

fn dialog_result(file: &str) -> Option<Option<String>> {
    let f = files_dir()?.join(file);
    let s = fs::read_to_string(&f).ok()?;
    let _ = fs::remove_file(&f);
    Some(s.strip_prefix("ok\n").map(str::to_owned))
}

/// Opens Android's own dialog for a card's note (Main.java: a text field with the
/// system keyboard, any language). The answer comes back through `note_result`.
pub fn edit_note(initial: &str) {
    open_dialog("note.txt", "editNote", initial);
}

/// The note dialog's answer: `None` while it is open, `Some(None)` cancelled,
/// `Some(Some(text))` saved.
pub fn note_result() -> Option<Option<String>> {
    dialog_result("note.txt")
}

/// Opens Android's single-line dialog for «Слово дня» (system keyboard, any language).
pub fn edit_topic(initial: &str) {
    open_dialog("topic.txt", "editTopic", initial);
}

/// The «Слово дня» dialog's answer: `None` while open, `Some(None)` cancelled, `Some(Some(word))` submitted.
pub fn topic_result() -> Option<Option<String>> {
    dialog_result("topic.txt")
}

/// Notifies `OcrService` (in the `:ocr` process) that `ocr_queue.json` changed.
/// When `should_run` is true, starts/keeps the foreground service running with the notification.
pub fn sync_ocr_service(should_run: bool) {
    jni(|env, act| env.call_method(act, "syncOcrService", "(Z)V", &[should_run.into()]).map(|_| ()));
}

fn files_dir() -> Option<PathBuf> {
    APP.get()?.internal_data_path()
}

// ---------------------------------------------------------------- OcrService (`:ocr` process) JNI

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_readbait_feed_OcrService_nativeRunLoop(
    mut env: jni::JNIEnv,
    this: jni::objects::JObject,
    files_dir: jni::objects::JString,
) {
    let Ok(files_str): Result<String, _> = env.get_string(&files_dir).map(Into::into) else {
        return;
    };
    let Ok(vm) = env.get_java_vm() else { return };
    let Ok(service_ref) = env.new_global_ref(&this) else { return };

    let files = PathBuf::from(&files_str);
    link_native(&files);
    let base = files.join("feed_app");

    crate::ocr_queue::service::run_loop(
        &base,
        |state| {
            let Ok(mut env) = vm.get_env() else { return };
            let _ = env.with_local_frame(16, |env| {
                let (code, title, done, total, qlen, err) = match state {
                    crate::ocr_queue::service::ServiceState::Running { title, done, total, queue_len } => {
                        (1i32, title, done as i32, total as i32, queue_len as i32, String::new())
                    }
                    crate::ocr_queue::service::ServiceState::Paused { title, done, total, queue_len, error } => {
                        (2i32, title, done as i32, total as i32, queue_len as i32, error.unwrap_or_default())
                    }
                    crate::ocr_queue::service::ServiceState::Idle => (0i32, String::new(), 0, 0, 0, String::new()),
                };
                let j_title = env.new_string(&title)?;
                let j_err = env.new_string(&err)?;
                let _ = env.call_method(
                    service_ref.as_obj(),
                    "onOcrState",
                    "(ILjava/lang/String;IIILjava/lang/String;)V",
                    &[
                        code.into(),
                        (&j_title).into(),
                        done.into(),
                        total.into(),
                        qlen.into(),
                        (&j_err).into(),
                    ],
                );
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_clear();
                }
                Ok::<(), jni::errors::Error>(())
            });
        },
        |title, duplicate| {
            let Ok(mut env) = vm.get_env() else { return };
            let _ = env.with_local_frame(8, |env| {
                let j_title = env.new_string(title)?;
                let _ = env.call_method(
                    service_ref.as_obj(),
                    "onOcrCompleted",
                    "(Ljava/lang/String;Z)V",
                    &[(&j_title).into(), duplicate.into()],
                );
                if env.exception_check().unwrap_or(false) {
                    let _ = env.exception_clear();
                }
                Ok::<(), jni::errors::Error>(())
            });
        },
    );
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_readbait_feed_OcrService_nativeSync(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    files_dir: jni::objects::JString,
) {
    let Ok(files_str): Result<String, _> = env.get_string(&files_dir).map(Into::into) else {
        return;
    };
    let base = PathBuf::from(&files_str).join("feed_app");
    crate::ocr_queue::service::sync(&base);
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_readbait_feed_OcrService_nativeTogglePause(
    mut env: jni::JNIEnv,
    _class: jni::objects::JClass,
    files_dir: jni::objects::JString,
) -> jni::sys::jboolean {
    let Ok(files_str): Result<String, _> = env.get_string(&files_dir).map(Into::into) else {
        return 0;
    };
    let base = PathBuf::from(&files_str).join("feed_app");
    u8::from(crate::ocr_queue::service::toggle_pause(&base))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_org_readbait_feed_OcrService_nativeShutdown(
    _env: jni::JNIEnv,
    _class: jni::objects::JClass,
) {
    crate::ocr_queue::service::shutdown();
}
