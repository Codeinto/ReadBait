//! Background OCR queue: persistent sequential queue, safe file staging,
//! gentle low-priority `rb-convert ocr` process runner with live page progress and
//! crash-safe pause/resume/reorder checkpointing.
//!
//! Design invariants:
//! 1. Strictly sequential: at most one `rb-ocr` process runs at a time (`items[0]`).
//! 2. Global pause: pausing stops the active process (preserving its page checkpoint
//!    in `data/ocr_work/<id>/_ocr_ckpt/pages.jsonl`) and does NOT advance to `items[1]`.
//! 3. Reordering: items can be moved up/down at any time. Moving an item to index 0
//!    while paused makes it the next item to start/resume when unpaused; moving an
//!    item to index 0 while running stops the previous top item (keeping its checkpoint)
//!    and immediately starts the new top item.
//! 4. Isolated staging: input files are copied to `data/ocr_inbox/` (surviving
//!    Android's `drop_picked`) and working output lives in `data/ocr_work/<id>/`
//!    until complete, so `converted/` never sees half-finished OCR folders.

use crate::library;
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(any(target_os = "android", test))]
use std::time::SystemTime;

/// Acquires an exclusive advisory lock (`flock`) on `path` for cross-process synchronization
/// between the UI process and Android's `:ocr` foreground service process.
pub(crate) fn file_lock(path: &Path) -> Option<fs::File> {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let f = OpenOptions::new().create(true).read(true).write(true).open(path).ok()?;
    let _ = f.lock();
    Some(f)
}

/// Runs `f` while holding the cross-process OCR queue lock (`data/ocr_queue.lock`).
pub fn with_queue_lock<T>(base: &Path, f: impl FnOnce() -> T) -> T {
    let _lock = file_lock(&base.join("data/ocr_queue.lock"));
    f()
}

#[cfg(any(target_os = "android", test))]
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingCompletion {
    pub title: String,
    pub duplicate: bool,
}

#[cfg(any(target_os = "android", test))]
fn pending_file(base: &Path) -> PathBuf {
    base.join("data/ocr_pending_refresh.json")
}

/// Records a book finished by the background service so the UI process cuts it into the feed
/// (even if the UI was closed when OCR finished). Must be called under `with_queue_lock` or safely alone.
#[cfg(any(target_os = "android", test))]
pub fn push_pending_completion(base: &Path, title: String, duplicate: bool) {
    let p = pending_file(base);
    let mut list: Vec<PendingCompletion> = fs::read(&p)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    list.push(PendingCompletion { title, duplicate });
    crate::store::save_json(&p, &list);
}

/// Drains books completed by the background service since the UI last checked.
#[cfg(any(target_os = "android", test))]
pub fn take_pending_completions(base: &Path) -> Vec<PendingCompletion> {
    let p = pending_file(base);
    if !p.is_file() {
        return Vec::new();
    }
    with_queue_lock(base, || {
        let list: Vec<PendingCompletion> = fs::read(&p)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let _ = fs::remove_file(&p);
        list
    })
}

/// Extensions eligible for OCR (scanned PDFs and DjVus).
pub const OCR_EXTS: &[&str] = &["pdf", "djvu", "djv"];

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct OcrItem {
    pub id: u64,
    pub title: String,
    pub input_path: PathBuf,
    pub input_hash: String,
    pub work_dir: PathBuf,
    #[serde(default)]
    pub done_pages: usize,
    #[serde(default)]
    pub total_pages: usize,
    #[serde(default)]
    pub last_error: Option<String>,
}

impl OcrItem {
    pub fn fraction(&self) -> f32 {
        if self.total_pages == 0 {
            0.0
        } else {
            (self.done_pages as f32 / self.total_pages as f32).clamp(0.0, 1.0)
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct QueueState {
    #[serde(default)]
    pub paused: bool,
    #[serde(default)]
    pub next_id: u64,
    #[serde(default)]
    pub items: Vec<OcrItem>,
}

#[derive(Clone, Debug)]
pub struct StagedScan {
    pub title: String,
    pub input_path: PathBuf,
    pub input_hash: String,
}

static INCOMING: OnceLock<Mutex<Vec<StagedScan>>> = OnceLock::new();

fn incoming() -> &'static Mutex<Vec<StagedScan>> {
    INCOMING.get_or_init(|| Mutex::new(Vec::new()))
}

/// Copies a scanned file into persistent `data/ocr_inbox/` and hands it to the OCR module.
/// Safe to call from `library::apply` before Android's `drop_picked` removes the picker's copies.
pub fn stage_scan(base: &Path, src: &Path, input_hash: &str) -> Result<(), String> {
    let inbox = base.join("data/ocr_inbox");
    fs::create_dir_all(&inbox).map_err(|e| e.to_string())?;
    let fname = src
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "scan.pdf".into());
    let ext = src
        .extension()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "pdf".into());
    let prefix = &input_hash[..input_hash.len().min(16)];
    let dst = inbox.join(format!("{prefix}.{ext}"));
    if !dst.is_file() {
        fs::copy(src, &dst).map_err(|e| trf!("копирование скана {fname}: {e}", "copying the scan {fname}: {e}"))?;
    }
    let scan = StagedScan { title: fname, input_path: dst, input_hash: input_hash.to_owned() };
    #[cfg(target_os = "android")]
    {
        let (st, inserted) = QueueState::mutate(base, |q| q.push_staged(base, scan));
        if inserted && st.desired_active_id().is_some() {
            crate::android::sync_ocr_service(true);
        }
        return Ok(());
    }
    #[cfg(not(target_os = "android"))]
    {
        let mut q = incoming().lock().unwrap();
        if !q.iter().any(|x| x.input_hash == input_hash) {
            q.push(scan);
        }
        Ok(())
    }
}

/// Drains scans staged since the previous frame.
pub fn take_incoming() -> Vec<StagedScan> {
    let mut q = incoming().lock().unwrap();
    if q.is_empty() {
        Vec::new()
    } else {
        std::mem::take(&mut *q)
    }
}

/// Locates the `rb-convert` binary (which serves the `ocr` subcommand).
pub fn ocr_bin(base: &Path) -> Option<PathBuf> {
    let p = base.join("../convert_bench/rust/target/release/rb-convert");
    p.is_file().then_some(p)
}

/// Locates the PP-OCRv5 models folder if present.
pub fn models_dir(base: &Path) -> Option<PathBuf> {
    let candidates = [
        base.join("data/ocr_models"),
        base.join("../ocr/models"),
    ];
    candidates.into_iter().find(|d| d.join("det.onnx").is_file() && d.join("rec.onnx").is_file())
}

impl QueueState {
    fn file(base: &Path) -> PathBuf {
        base.join("data/ocr_queue.json")
    }

    pub fn load(base: &Path) -> Self {
        let mut st: Self = fs::read(Self::file(base))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        // Drop entries whose staged input file was manually deleted.
        st.items.retain(|it| it.input_path.is_file());
        if st.next_id == 0 {
            st.next_id = st.items.iter().map(|it| it.id).max().unwrap_or(0) + 1;
        }
        st
    }

    #[cfg(any(target_os = "android", test))]
    pub fn modified(base: &Path) -> Option<SystemTime> {
        fs::metadata(Self::file(base)).ok()?.modified().ok()
    }

    pub fn load_locked(base: &Path) -> Self {
        with_queue_lock(base, || Self::load(base))
    }

    /// Atomically loads, mutates, and persists `ocr_queue.json` under the cross-process lock.
    #[cfg(any(target_os = "android", test))]
    pub fn mutate<T>(base: &Path, f: impl FnOnce(&mut Self) -> T) -> (Self, T) {
        with_queue_lock(base, || {
            let mut st = Self::load(base);
            let res = f(&mut st);
            st.save(base);
            (st, res)
        })
    }

    pub fn save(&self, base: &Path) {
        crate::store::save_json_pretty(&Self::file(base), self);
    }

    /// Appends a staged scan unless an item with the same input hash is already queued.
    /// Returns true if a new item was inserted.
    pub fn push_staged(&mut self, base: &Path, s: StagedScan) -> bool {
        if self.items.iter().any(|it| it.input_hash == s.input_hash) {
            return false;
        }
        let id = self.next_id.max(1);
        self.next_id = id + 1;
        let work_dir = base.join("data/ocr_work").join(id.to_string());
        self.items.push(OcrItem {
            id,
            title: s.title,
            input_path: s.input_path,
            input_hash: s.input_hash,
            work_dir,
            done_pages: 0,
            total_pages: 0,
            last_error: None,
        });
        true
    }

    /// Moves item `idx` one step up (toward index 0). Returns true if moved.
    pub fn move_up(&mut self, idx: usize) -> bool {
        if idx == 0 || idx >= self.items.len() {
            return false;
        }
        self.items.swap(idx - 1, idx);
        true
    }

    /// Moves item `idx` one step down. Returns true if moved.
    pub fn move_down(&mut self, idx: usize) -> bool {
        if idx + 1 >= self.items.len() {
            return false;
        }
        self.items.swap(idx, idx + 1);
        true
    }

    /// Removes item `idx` and returns it (caller cleans up its files).
    pub fn remove(&mut self, idx: usize) -> Option<OcrItem> {
        if idx < self.items.len() {
            Some(self.items.remove(idx))
        } else {
            None
        }
    }

    /// ID of the single item eligible to run right now (`items[0]` when not paused).
    pub fn desired_active_id(&self) -> Option<u64> {
        if self.paused {
            None
        } else {
            self.items.first().map(|it| it.id)
        }
    }
}

/// Removes an item's staged input copy and temporary OCR work/checkpoint folder.
pub fn cleanup_item_files(item: &OcrItem) {
    let _ = fs::remove_dir_all(&item.work_dir);
    let _ = fs::remove_file(&item.input_path);
}

/// Events sent from the single background OCR worker thread back to the UI thread.
pub enum WorkerMsg {
    Progress { id: u64, done: usize, total: usize },
    /// the book is in `converted/` (or was already there: `duplicate`); cutting is the app's
    Done { id: u64, title: String, duplicate: bool },
    Failed { id: u64, err: String },
    Stopped,
}

/// Handle to the single active background OCR job.
pub struct ActiveWorker {
    pub id: u64,
    pub rx: Receiver<WorkerMsg>,
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl ActiveWorker {
    /// Signals the worker to stop cleanly (preserving `rb-ocr`'s per-page checkpoint).
    pub fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock()
            && let Some(c) = guard.as_mut()
        {
            let _ = c.kill();
        }
    }
}

impl Drop for ActiveWorker {
    fn drop(&mut self) {
        self.stop();
    }
}

fn build_ocr_cmd(base: &Path, bin: &Path, item: &OcrItem) -> Command {
    let mut cmd = Command::new(bin);
    cmd.args(["ocr", "--gentle", "--resume", "--progress"])
        .arg(&item.input_path)
        .arg(&item.work_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    if let Some(mdir) = models_dir(base) {
        cmd.arg("--models").arg(mdir);
    }
    // Pass PDFIUM_DIR on Android or when pdfium lives beside the converter binary.
    if !base.join("../convert_bench/third_party/pdfium/lib").is_dir()
        && let Ok(real) = fs::canonicalize(base.join("../convert_bench/rust/target/release/rb-convert"))
        && let Some(dir) = real.parent()
    {
        cmd.env("PDFIUM_DIR", dir);
    }
    // the dictionaries for checking a scan's text layer lie uncompressed in the APK
    #[cfg(target_os = "android")]
    if let Some(apk) = crate::android::apk_path() {
        cmd.env("RB_APK", apk);
    }
    cmd
}

/// Drains stderr on a helper thread so the child pipe never blocks; returns the last non-empty line.
fn spawn_stderr_reader(stderr: Option<std::process::ChildStderr>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut last = String::new();
        if let Some(err) = stderr {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                if !line.trim().is_empty() {
                    last = line;
                }
            }
        }
        last
    })
}

fn parse_progress(line: &str) -> Option<(usize, usize)> {
    let rest = line.strip_prefix("RB_OCR_PROGRESS ")?;
    let mut it = rest.split_whitespace();
    Some((it.next()?.parse().ok()?, it.next()?.parse().ok()?))
}

/// Spawns a single gentle, resumable background `rb-ocr` worker for `item`.
pub fn spawn_worker(base: &Path, item: OcrItem) -> ActiveWorker {
    let (tx, rx) = channel();
    let stop = Arc::new(AtomicBool::new(false));
    let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let id = item.id;
    let base = base.to_path_buf();
    let stop_bg = stop.clone();
    let child_bg = child_slot.clone();

    std::thread::spawn(move || {
        let Some(bin) = ocr_bin(&base) else {
            let _ = tx.send(WorkerMsg::Failed {
                id,
                err: crate::tr("rb-convert не собран (запустите сборку в convert_bench/rust/)", "rb-convert is not built (build it in convert_bench/rust/)").into(),
            });
            return;
        };

        if let Err(e) = fs::create_dir_all(&item.work_dir) {
            let _ = tx.send(WorkerMsg::Failed { id, err: e.to_string() });
            return;
        }

        let mut child = match build_ocr_cmd(&base, &bin, &item).spawn() {
            Ok(c) => c,
            Err(e) => {
                let _ = tx.send(WorkerMsg::Failed { id, err: format!("rb-ocr: {e}") });
                return;
            }
        };

        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        *child_bg.lock().unwrap() = Some(child);

        let stderr_handle = spawn_stderr_reader(stderr);

        if let Some(out) = stdout {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Some((d, t)) = parse_progress(&line) {
                    let _ = tx.send(WorkerMsg::Progress { id, done: d, total: t });
                }
            }
        }

        let status = {
            let mut guard = child_bg.lock().unwrap();
            guard.as_mut().and_then(|c| c.wait().ok())
        };
        *child_bg.lock().unwrap() = None;
        let last_err = stderr_handle.join().unwrap_or_default();

        if stop_bg.load(Ordering::SeqCst) {
            let _ = tx.send(WorkerMsg::Stopped);
            return;
        }

        if !status.is_some_and(|s| s.success()) {
            let msg = if last_err.is_empty() {
                crate::tr("ошибка распознавания OCR", "OCR recognition error").into()
            } else {
                last_err
            };
            let _ = tx.send(WorkerMsg::Failed { id, err: msg });
            return;
        }

        // OCR succeeded: the book goes into converted/; the app cuts it in (Op::Refresh)
        match library::register_ocr_output(&base, &item.input_hash, &item.title, &item.work_dir) {
            Ok(library::OcrRegistered::Added) => {
                let _ = fs::remove_file(&item.input_path);
                let _ = tx.send(WorkerMsg::Done { id, title: item.title, duplicate: false });
            }
            Ok(library::OcrRegistered::Duplicate) => {
                cleanup_item_files(&item);
                let _ = tx.send(WorkerMsg::Done { id, title: item.title, duplicate: true });
            }
            Err(err) => {
                let _ = tx.send(WorkerMsg::Failed { id, err });
            }
        }
    });

    ActiveWorker { id, rx, stop, child: child_slot }
}

// ---------------------------------------------------------------- Android `:ocr` Foreground Service runner

#[cfg(target_os = "android")]
pub mod service {
    use super::*;

    pub enum ServiceState {
        Running {
            title: String,
            done: usize,
            total: usize,
            queue_len: usize,
        },
        Paused {
            title: String,
            done: usize,
            total: usize,
            queue_len: usize,
            error: Option<String>,
        },
        Idle,
    }

    struct ActiveChild {
        id: u64,
        child: Child,
        interrupted: Arc<AtomicBool>,
    }

    static ACTIVE: OnceLock<Mutex<Option<ActiveChild>>> = OnceLock::new();

    fn active_slot() -> &'static Mutex<Option<ActiveChild>> {
        ACTIVE.get_or_init(|| Mutex::new(None))
    }

    /// Checks `ocr_queue.json` and kills the active `rb-convert` if `desired_active_id()`
    /// changed (paused, cancelled, or another book was moved to the top).
    pub fn sync(base: &Path) {
        let desired = QueueState::load_locked(base).desired_active_id();
        if let Ok(mut guard) = active_slot().lock()
            && let Some(a) = guard.as_mut()
            && Some(a.id) != desired
        {
            a.interrupted.store(true, Ordering::SeqCst);
            let _ = a.child.kill();
        }
    }

    /// Toggles global pause from the Android notification button.
    /// Returns `true` if the queue is now active and the service loop should run.
    pub fn toggle_pause(base: &Path) -> bool {
        let (st, _) = QueueState::mutate(base, |q| {
            if q.items.is_empty() {
                q.paused = false;
                return;
            }
            q.paused = !q.paused;
            if !q.paused
                && let Some(top) = q.items.first_mut()
            {
                top.last_error = None;
            }
        });
        sync(base);
        st.desired_active_id().is_some()
    }

    /// Kills any running `rb-convert` child when the service is being destroyed.
    pub fn shutdown() {
        if let Ok(mut guard) = active_slot().lock()
            && let Some(a) = guard.as_mut()
        {
            a.interrupted.store(true, Ordering::SeqCst);
            let _ = a.child.kill();
        }
    }

    /// Runs the sequential OCR queue until it becomes empty or paused.
    /// Safe to run in the `:ocr` process with no UI/Activity alive.
    pub fn run_loop(
        base: &Path,
        on_state: impl Fn(ServiceState),
        on_completed: impl Fn(&str, bool),
    ) {
        loop {
            let st = QueueState::load_locked(base);
            if st.items.is_empty() {
                on_state(ServiceState::Idle);
                return;
            }
            if st.paused {
                let top = &st.items[0];
                on_state(ServiceState::Paused {
                    title: top.title.clone(),
                    done: top.done_pages,
                    total: top.total_pages,
                    queue_len: st.items.len(),
                    error: top.last_error.clone(),
                });
                return;
            }

            let item = st.items[0].clone();
            let id = item.id;
            on_state(ServiceState::Running {
                title: item.title.clone(),
                done: item.done_pages,
                total: item.total_pages,
                queue_len: st.items.len(),
            });

            let Some(bin) = ocr_bin(base) else {
                record_error(base, id, crate::tr("rb-convert не найден", "rb-convert not found").into());
                continue;
            };
            if let Err(e) = fs::create_dir_all(&item.work_dir) {
                record_error(base, id, e.to_string());
                continue;
            }

            let mut child = match build_ocr_cmd(base, &bin, &item).spawn() {
                Ok(c) => c,
                Err(e) => {
                    record_error(base, id, format!("rb-ocr: {e}"));
                    continue;
                }
            };

            let stdout = child.stdout.take();
            let stderr = child.stderr.take();
            let interrupted = Arc::new(AtomicBool::new(false));
            *active_slot().lock().unwrap() = Some(ActiveChild {
                id,
                child,
                interrupted: interrupted.clone(),
            });

            // Re-check in case a sync/pause arrived between load_locked and spawn.
            if QueueState::load_locked(base).desired_active_id() != Some(id) {
                if let Ok(mut guard) = active_slot().lock()
                    && let Some(a) = guard.as_mut()
                {
                    a.interrupted.store(true, Ordering::SeqCst);
                    let _ = a.child.kill();
                }
            }

            let stderr_handle = spawn_stderr_reader(stderr);

            if let Some(out) = stdout {
                for line in BufReader::new(out).lines().map_while(Result::ok) {
                    if let Some((d, t)) = parse_progress(&line) {
                        let (q, updated) = QueueState::mutate(base, |q| {
                            if let Some(x) = q.items.iter_mut().find(|x| x.id == id) {
                                if x.done_pages != d || x.total_pages != t {
                                    x.done_pages = d;
                                    x.total_pages = t;
                                    return true;
                                }
                            }
                            false
                        });
                        if updated {
                            on_state(ServiceState::Running {
                                title: item.title.clone(),
                                done: d,
                                total: t,
                                queue_len: q.items.len(),
                            });
                        }
                    }
                }
            }

            let status = loop {
                let res = {
                    let mut guard = active_slot().lock().unwrap();
                    guard.as_mut().map(|a| a.child.try_wait())
                };
                match res {
                    Some(Ok(Some(st))) => break Some(st),
                    Some(Ok(None)) => std::thread::sleep(std::time::Duration::from_millis(20)),
                    _ => break None,
                }
            };
            *active_slot().lock().unwrap() = None;
            let last_err = stderr_handle.join().unwrap_or_default();

            if interrupted.load(Ordering::SeqCst) {
                // If the item was cancelled from the UI while running, clean up any files
                // rb-convert may have written right before exit.
                let q = QueueState::load_locked(base);
                if !q.items.iter().any(|x| x.id == id) {
                    cleanup_item_files(&item);
                }
                continue;
            }

            if !status.is_some_and(|s| s.success()) {
                let msg = if last_err.is_empty() {
                    crate::tr("ошибка распознавания OCR", "OCR recognition error").into()
                } else {
                    last_err
                };
                record_error(base, id, msg);
                continue;
            }

            match library::register_ocr_output(base, &item.input_hash, &item.title, &item.work_dir) {
                Ok(library::OcrRegistered::Added) => {
                    let _ = fs::remove_file(&item.input_path);
                    with_queue_lock(base, || {
                        let mut q = QueueState::load(base);
                        if let Some(pos) = q.items.iter().position(|x| x.id == id) {
                            q.items.remove(pos);
                        }
                        q.save(base);
                        push_pending_completion(base, item.title.clone(), false);
                    });
                    on_completed(&item.title, false);
                }
                Ok(library::OcrRegistered::Duplicate) => {
                    cleanup_item_files(&item);
                    with_queue_lock(base, || {
                        let mut q = QueueState::load(base);
                        if let Some(pos) = q.items.iter().position(|x| x.id == id) {
                            q.items.remove(pos);
                        }
                        q.save(base);
                        push_pending_completion(base, item.title.clone(), true);
                    });
                    on_completed(&item.title, true);
                }
                Err(err) => {
                    record_error(base, id, err);
                }
            }
        }
    }

    fn record_error(base: &Path, id: u64, msg: String) {
        let _ = QueueState::mutate(base, |q| {
            if let Some(x) = q.items.iter_mut().find(|x| x.id == id) {
                x.last_error = Some(msg);
                q.paused = true;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_scan(hash: &str, title: &str) -> StagedScan {
        StagedScan {
            title: title.into(),
            input_path: PathBuf::from(format!("/tmp/{hash}.pdf")),
            input_hash: hash.into(),
        }
    }

    #[test]
    fn sequential_global_pause_and_reorder_to_top() {
        let base = Path::new("/tmp/rb_ocr_queue_unit");
        let mut q = QueueState::default();
        assert!(q.push_staged(base, mk_scan("aaa", "BookA.pdf")));
        assert!(q.push_staged(base, mk_scan("bbb", "BookB.pdf")));
        assert!(q.push_staged(base, mk_scan("ccc", "BookC.pdf")));
        // Duplicate input hash is ignored.
        assert!(!q.push_staged(base, mk_scan("bbb", "BookB_dup.pdf")));
        assert_eq!(q.items.len(), 3);

        let id_a = q.items[0].id;
        let id_b = q.items[1].id;
        let id_c = q.items[2].id;

        // Running: strictly item 0 only.
        assert_eq!(q.desired_active_id(), Some(id_a));

        // Simulate partial progress on BookA before pause.
        q.items[0].done_pages = 5;
        q.items[0].total_pages = 20;

        // Global pause: nothing runs (does NOT switch to BookB).
        q.paused = true;
        assert_eq!(q.desired_active_id(), None);

        // While paused, move BookC to the top (index 2 -> 1 -> 0).
        assert!(q.move_up(2));
        assert!(q.move_up(1));
        assert!(!q.move_up(0));
        assert_eq!(q.items[0].id, id_c);
        assert_eq!(q.items[1].id, id_a);
        assert_eq!(q.items[2].id, id_b);
        // BookA keeps its checkpoint progress!
        assert_eq!(q.items[1].done_pages, 5);
        assert_eq!(q.items[1].total_pages, 20);
        // Still paused -> still nothing runs.
        assert_eq!(q.desired_active_id(), None);

        // Resume -> starts the new top item (BookC)!
        q.paused = false;
        assert_eq!(q.desired_active_id(), Some(id_c));

        // Finish BookC -> BookA becomes top item with its 5/20 checkpoint intact.
        q.remove(0);
        assert_eq!(q.desired_active_id(), Some(id_a));
        assert_eq!(q.items[0].done_pages, 5);

        // Move down checks bounds cleanly.
        assert!(q.move_down(0));
        assert!(!q.move_down(1));
        assert_eq!(q.desired_active_id(), Some(id_b));
    }

    #[test]
    fn locked_mutate_and_pending_completions_roundtrip() {
        let base = std::env::temp_dir().join(format!("rb_ocr_lock_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let dummy = base.join("data/ocr_inbox/a.pdf");
        fs::create_dir_all(dummy.parent().unwrap()).unwrap();
        fs::write(&dummy, b"%PDF-1.4").unwrap();

        let (q, inserted) = QueueState::mutate(&base, |q| {
            q.push_staged(
                &base,
                StagedScan {
                    title: "ScanA.pdf".into(),
                    input_path: dummy.clone(),
                    input_hash: "hash_a".into(),
                },
            )
        });
        assert!(inserted);
        assert_eq!(q.items.len(), 1);
        assert!(QueueState::modified(&base).is_some());

        push_pending_completion(&base, "ScanA.pdf".into(), false);
        push_pending_completion(&base, "ScanB.pdf".into(), true);
        let done = take_pending_completions(&base);
        assert_eq!(done.len(), 2);
        assert_eq!(done[0].title, "ScanA.pdf");
        assert!(!done[0].duplicate);
        assert!(done[1].duplicate);
        assert!(take_pending_completions(&base).is_empty());

        let _ = fs::remove_dir_all(&base);
    }
}
