//! Crash and hang reports in `data/crash/`:
//! * `panic-<time>.log` — panic message, place, backtrace, what the app was doing;
//! * `hang-<time>.log` — the UI thread gave no sign of life for over 2 s
//!   inside one frame (a watchdog thread checks the frame start); written while it hangs,
//!   with the phase it is stuck in, the current card and memory use;
//! * `died-<time>.log` — the previous run ended without a clean exit (a native
//!   crash such as SIGSEGV, or a kill): its last phase and card, found at start;
//! * `hang-<time>.log` also when the main thread is stuck *outside* the app's
//!   own code for over 2 s (e.g. the GL buffer swap waiting on the compositor,
//!   a blocked pipe): it is then neither inside a frame nor idle in the event
//!   loop; the report lists the kernel wait channel of every thread;
//! * `slow.log` — frames over 250 ms (kept under ~256 KB, one old copy).
//!
//! The UI thread calls `frame_start()` / `frame_end()` around each frame (an idle
//! app runs no frames, that is not a hang) and `phase("…")` around work that may
//! take long; `card("…")` names the card on screen.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct State {
    dir: PathBuf,
    t0: Instant,
    frame_ms: AtomicU64, // start of the running frame, ms since t0 + 1; 0: between frames
    exited: AtomicBool,
    info: Mutex<(String, String)>, // (phase, card)
}

static STATE: OnceLock<State> = OnceLock::new();

const HANG_MS: u64 = 2000;
const SLOW_MS: u64 = 250;

fn now_ms(s: &State) -> u64 {
    s.t0.elapsed().as_millis() as u64
}

fn stamp() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs()) as i64;
    // local time is not needed for a file name: UTC, sortable
    let (d, r) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let (y, m, dd) = civil(d);
    format!("{y:04}{m:02}{dd:02}-{:02}{:02}{:02}Z", r / 3600, r % 3600 / 60, r % 60)
}

fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn rss_mb() -> String {
    fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find(|l| l.starts_with("VmRSS:")).map(|l| l.trim_start_matches("VmRSS:").trim().to_owned()))
        .unwrap_or_else(|| "?".into())
}

fn info(s: &State) -> (String, String) {
    s.info.lock().map(|g| g.clone()).unwrap_or_default()
}

fn marker(s: &State) -> PathBuf {
    s.dir.join("running")
}

fn write_marker(s: &State) {
    if s.exited.load(Ordering::Relaxed) {
        return;
    }
    let (phase, card) = info(s);
    let _ = fs::write(marker(s), format!("started-run pid {}\nphase: {phase}\ncard: {card}\nrss: {}\n", std::process::id(), rss_mb()));
}

/// Sets up the report folder, the panic hook and the watchdog. Call once at start.
pub fn install(data_dir: &std::path::Path) {
    let dir = data_dir.join("crash");
    let _ = fs::create_dir_all(&dir);
    let s = STATE.get_or_init(|| State { dir, t0: Instant::now(), frame_ms: AtomicU64::new(0), exited: AtomicBool::new(false), info: Mutex::new(("start".into(), String::new())) });

    // the previous run did not exit cleanly
    if let Ok(prev) = fs::read_to_string(marker(s)) {
        let _ = fs::write(
            s.dir.join(format!("died-{}.log", stamp())),
            format!("The previous run ended without a clean exit (native crash such as SIGSEGV, or killed).\nIts last state:\n{prev}\nSee also: coredumpctl list readbait\n"),
        );
    }
    write_marker(s);

    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        if let Some(s) = STATE.get() {
            let (phase, card) = info(s);
            let bt = std::backtrace::Backtrace::force_capture();
            let thread = std::thread::current().name().unwrap_or("?").to_owned();
            let _ = fs::write(
                s.dir.join(format!("panic-{}.log", stamp())),
                format!("panic in thread '{thread}': {p}\nphase: {phase}\ncard: {card}\nrss: {}\n\nbacktrace:\n{bt}\n", rss_mb()),
            );
        }
        prev_hook(p);
    }));

    std::thread::Builder::new()
        .name("rb-watchdog".into())
        .spawn(|| {
            let Some(s) = STATE.get() else { return };
            let mut reported = 0u64; // frame whose stall was already reported
            let mut last_marker = Instant::now();
            let mut busy_since: Option<Instant> = None; // main thread neither idle nor in a frame
            let mut busy_reported = false;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                // the main thread's kernel state: idle in the event loop is epoll
                let (wchan, st) = thread_state(std::process::id());
                let idle = wchan.contains("epoll") || wchan.contains("ep_poll");
                let in_frame = s.frame_ms.load(Ordering::Relaxed) > 0;
                if idle || in_frame {
                    busy_since = None;
                    busy_reported = false;
                } else {
                    let since = *busy_since.get_or_insert_with(Instant::now);
                    if !busy_reported && since.elapsed() > Duration::from_millis(HANG_MS) {
                        busy_reported = true;
                        let (phase, card) = info(s);
                        let _ = fs::write(
                            s.dir.join(format!("hang-{}.log", stamp())),
                            format!(
                                "main thread stuck outside the app's frame code for {:.1} s (not idle in the event loop)
main thread: state {st}, wait channel {wchan}
last phase: {phase}
card: {card}
rss: {}

all threads:
{}",
                                since.elapsed().as_secs_f64(),
                                rss_mb(),
                                all_threads()
                            ),
                        );
                    }
                }
                let start = s.frame_ms.load(Ordering::Relaxed);
                let stall = now_ms(s).saturating_sub(start.saturating_sub(1));
                if start > 0 && stall > HANG_MS && reported != start {
                    reported = start;
                    let (phase, card) = info(s);
                    let _ = fs::write(
                        s.dir.join(format!("hang-{}.log", stamp())),
                        format!("UI thread silent for {:.1} s (still hanging when written)\nphase: {phase}\ncard: {card}\nrss: {}\n", stall as f64 / 1000.0, rss_mb()),
                    );
                }
                if last_marker.elapsed() > Duration::from_secs(5) {
                    last_marker = Instant::now();
                    write_marker(s);
                }
            }
        })
        .ok();
}

/// (wait channel, state letter) of thread `tid` of this process.
fn thread_state(tid: u32) -> (String, String) {
    let base = format!("/proc/self/task/{tid}");
    let wchan = fs::read_to_string(format!("{base}/wchan")).unwrap_or_default();
    let st = fs::read_to_string(format!("{base}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(')').map(|(_, r)| r.split_whitespace().next().unwrap_or("?").to_owned()))
        .unwrap_or_default();
    (wchan, st)
}

fn all_threads() -> String {
    let mut out = String::new();
    for e in fs::read_dir("/proc/self/task").into_iter().flatten().flatten() {
        let tid = e.file_name().to_string_lossy().into_owned();
        let comm = fs::read_to_string(e.path().join("comm")).unwrap_or_default();
        let (wchan, st) = thread_state(tid.parse().unwrap_or(0));
        out.push_str(&format!("{tid} {} {st} {wchan}\n", comm.trim()));
    }
    out
}

/// Start of a frame, from the UI thread.
pub fn frame_start() {
    if let Some(s) = STATE.get() {
        s.frame_ms.store(now_ms(s) + 1, Ordering::Relaxed);
    }
}

/// End of a frame: frames over 250 ms go to slow.log.
pub fn frame_end() {
    let Some(s) = STATE.get() else { return };
    let start = s.frame_ms.swap(0, Ordering::Relaxed);
    if start == 0 {
        return;
    }
    let dt = now_ms(s).saturating_sub(start - 1);
    if dt > SLOW_MS {
        let (phase, card) = info(s);
        let path = s.dir.join("slow.log");
        if fs::metadata(&path).is_ok_and(|m| m.len() > 256 * 1024) {
            let _ = fs::rename(&path, s.dir.join("slow.log.1"));
        }
        if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(&path) {
            let _ = writeln!(f, "{} frame {dt} ms, last phase: {phase}, card: {card}, rss: {}", stamp(), rss_mb());
        }
    }
}

/// What the UI thread is doing now (kept short: a label, not a message).
pub fn phase(p: &str) {
    if let Some(s) = STATE.get()
        && let Ok(mut g) = s.info.lock()
        && g.0 != p
    {
        g.0 = p.to_owned();
    }
}

/// The card on screen.
pub fn card(c: String) {
    if let Some(s) = STATE.get()
        && let Ok(mut g) = s.info.lock()
    {
        g.1 = c;
    }
}

/// Clean exit: no "died" report next time.
pub fn clean_exit() {
    if let Some(s) = STATE.get() {
        s.exited.store(true, Ordering::Relaxed);
        let _ = fs::remove_file(marker(s));
    }
}
