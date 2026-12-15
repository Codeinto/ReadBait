//! Compression mod: Russian by the Natasha syntax parser, English by spaCy
//! en_core_web_sm, both ported to Rust (rb_squeeze). Models: <models dir>/ru.bin,
//! en.bin (compress/export_models.py).
//!
//! C interface (ABI 1), JSON in and out like the old compress/squeeze.py:
//!   rb_abi_version() -> u32
//!   rb_compress_name() -> name for the settings
//!   rb_compress_langs() -> languages it handles, space separated ("ru en")
//!   rb_compress_init(models_dir) -> handle, or null (see rb_compress_error)
//!   rb_compress(handle, {"paras": [...]}) -> {"drops": [[[start, end], ...], ...]} or {"error": "..."};
//!       byte ranges to delete from each paragraph; free the answer with rb_compress_free
use rb_squeeze::{algo, en::En, parse_en, parse_ru, slovnet::Ru};
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::Mutex;

static ERROR: Mutex<String> = Mutex::new(String::new());

struct Models {
    ru: Ru,
    en: En,
}

#[unsafe(no_mangle)]
pub extern "C" fn rb_abi_version() -> u32 {
    1
}

#[unsafe(no_mangle)]
pub extern "C" fn rb_compress_name() -> *const c_char {
    c"Natasha + spaCy (Rust)".as_ptr()
}

#[unsafe(no_mangle)]
pub extern "C" fn rb_compress_langs() -> *const c_char {
    c"ru en".as_ptr()
}

/// # Safety
/// `dir` is a NUL-terminated path.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rb_compress_init(dir: *const c_char) -> *mut c_void {
    let dir = unsafe { CStr::from_ptr(dir) }.to_string_lossy().into_owned();
    let dir = std::path::Path::new(&dir);
    match Ru::load(&dir.join("ru.bin")).and_then(|ru| Ok(Models { ru, en: En::load(&dir.join("en.bin"))? })) {
        Ok(m) => Box::into_raw(Box::new(m)) as *mut c_void,
        Err(e) => {
            *ERROR.lock().unwrap() = e;
            std::ptr::null_mut()
        }
    }
}

/// Same as `rb_compress_init`, with the two model files already in memory
/// (the app maps them straight from the APK on Android). Optional in the ABI.
///
/// # Safety
/// `ru`/`en` point to `ru_len`/`en_len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rb_compress_init_mem(ru: *const u8, ru_len: usize, en: *const u8, en_len: usize) -> *mut c_void {
    let (ru, en) = unsafe { (std::slice::from_raw_parts(ru, ru_len), std::slice::from_raw_parts(en, en_len)) };
    match Ru::parse_model(ru).and_then(|ru| Ok(Models { ru, en: En::parse_model(en)? })) {
        Ok(m) => Box::into_raw(Box::new(m)) as *mut c_void,
        Err(e) => {
            *ERROR.lock().unwrap() = e;
            std::ptr::null_mut()
        }
    }
}

/// Why init failed (valid until the next failure).
#[unsafe(no_mangle)]
pub extern "C" fn rb_compress_error() -> *mut c_char {
    CString::new(ERROR.lock().unwrap().clone()).unwrap_or_default().into_raw()
}

/// # Safety
/// `h` comes from rb_compress_init; `input` is NUL-terminated JSON.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rb_compress(h: *mut c_void, input: *const c_char) -> *mut c_char {
    let m = unsafe { &*(h as *const Models) };
    let input = unsafe { CStr::from_ptr(input) }.to_string_lossy();
    let out = std::panic::catch_unwind(|| run(m, &input)).unwrap_or_else(|_| serde_json::json!({ "error": "сбой в моде" }));
    CString::new(out.to_string()).unwrap_or_default().into_raw()
}

fn run(m: &Models, input: &str) -> serde_json::Value {
    let paras: Vec<String> = match serde_json::from_str::<serde_json::Value>(input).ok().and_then(|v| serde_json::from_value(v["paras"].clone()).ok()) {
        Some(p) => p,
        None => return serde_json::json!({ "error": "нет paras" }),
    };
    let parsed: Vec<_> = paras
        .iter()
        .map(|p| match () {
            _ if p.trim().is_empty() => Vec::new(),
            _ if algo::lang_of(p) == "ru" => parse_ru(&m.ru, p),
            _ => parse_en(&m.en, p),
        })
        .collect();
    serde_json::json!({ "drops": algo::compress(&paras, &parsed) })
}

/// # Safety
/// `s` comes from rb_compress or rb_compress_error.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn rb_compress_free(s: *mut c_char) {
    if !s.is_null() {
        drop(unsafe { CString::from_raw(s) });
    }
}
