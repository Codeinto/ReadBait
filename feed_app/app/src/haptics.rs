//! Haptic feedback on the phone (the computer: nothing happens).
//!
//! * `tick()` — a light click, like a revolver cylinder turning one chamber:
//!   every card the finger crosses while scrubbing the top bar;
//! * `detent()` — a firmer click: crossing into another chapter on the bar;
//! * `thud()` — a heavier pulse: the moment compressed text drops out (and
//!   comes back on undo).
//!
//! Android side: `Main.haptic(kind)` (Main.java) plays the vibration motor's
//! predefined effects (tick / click / heavy click; a short pulse where the phone
//! has none): the window's haptic "tick" constants are silent on many phones.
//! Each call is logged: `adb logcat -s readbait-haptic`.
//! Ticks are rate-limited so a fast scrub purrs like a spinning cylinder
//! instead of buzzing. On/off: ⚙ → «Вибрация», `haptics` in settings.json.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

static ON: AtomicBool = AtomicBool::new(true);
static LAST_TICK_US: AtomicU64 = AtomicU64::new(0);
/// (chapter, card position) under the finger during the current scrub.
static SCRUB: Mutex<Option<(usize, usize)>> = Mutex::new(None);

/// Ticks closer than this are dropped.
const TICK_GAP_US: u64 = 30_000;

const TICK: i32 = 0;
const DETENT: i32 = 1;
const THUD: i32 = 2;
const IMPACT: i32 = 3;

pub fn enabled() -> bool {
    ON.load(Ordering::Relaxed)
}

pub fn set_enabled(on: bool) {
    ON.store(on, Ordering::Relaxed);
}

fn now_us() -> u64 {
    static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

fn play(kind: i32) {
    if !enabled() {
        return;
    }
    #[cfg(target_os = "android")]
    crate::android::haptic(kind);
    #[cfg(not(target_os = "android"))]
    let _ = kind;
}

pub fn tick() {
    let now = now_us();
    let last = LAST_TICK_US.load(Ordering::Relaxed);
    if now.saturating_sub(last) < TICK_GAP_US {
        return;
    }
    LAST_TICK_US.store(now, Ordering::Relaxed);
    play(TICK);
}

pub fn detent() {
    LAST_TICK_US.store(now_us(), Ordering::Relaxed);
    play(DETENT);
}

pub fn thud() {
    play(THUD);
}

/// Strong double-thump pulse (card reveal flash).
pub fn impact() {
    play(IMPACT);
}

/// The finger is over card `pos` of chapter `chapter` while scrubbing the bar:
/// a tick for a new card, a detent for a new chapter.
pub fn scrub(chapter: usize, pos: usize) {
    let Ok(mut s) = SCRUB.lock() else { return };
    match *s {
        Some((c, p)) if c == chapter && p == pos => {}
        Some((c, _)) if c != chapter => detent(),
        Some(_) => tick(),
        None => {} // the first touch only sets the place
    }
    *s = Some((chapter, pos));
}

/// The scrub ended (finger lifted or off the bar).
pub fn scrub_end() {
    if let Ok(mut s) = SCRUB.lock() {
        *s = None;
    }
}
