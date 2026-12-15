//! Card classification mods (`mods/classify/`), run by `rb-classify`
//! (`cards_proto`). A classification mod only LABELS cards: it gives each card
//! string labels and numeric features. It never hides or drops anything.
//!
//! A native mod is a `cdylib` crate in `mods/classify/<name>/` (built by
//! `run.sh` into `mods/classify/<name>.so`):
//!
//! ```ignore
//! use rb_mod::classify::{ClassCard, Out, export_classify};
//! fn classify(cards: &[ClassCard], out: &mut Out) {
//!     for c in cards {
//!         out.feature(c.index, "chars", c.text.chars().count() as f64);
//!         out.label(c.index, "big", if c.text.len() > 1000 { "yes" } else { "no" });
//!     }
//! }
//! export_classify!("Name shown in reports", classify);
//! ```
//!
//! Keys are short (`kind`, `sent_len`); `rb-classify` prefixes them with the
//! mod's file name (`form.kind`). The C interface, for mods in other languages:
//!
//! ```c
//! typedef struct { const uint8_t *ptr; size_t len; } RbStr;      // UTF-8, not NUL-terminated
//! typedef struct {
//!     uint32_t index;        // card id (index in cards.json)
//!     uint32_t src;          // source index
//!     uint32_t order;        // position inside the source: 0, 1, 2…
//!     uint32_t layer;        // 0 feed, 1 reference (notes, bibliography…)
//!     uint32_t src_kind;     // 0 markdown text, 1 source code
//!     RbStr    text;         // the card's markdown
//!     RbStr    heading_path; // headings above the card, joined with '\n'
//!     RbStr    src_name;     // source name
//!     RbStr    cut_level;    // what the cutter cut on: heading / paragraph / sentence… ("" unknown)
//! } RbClassCard;
//! // str != NULL: a label key = str; str == NULL: a feature key = num.
//! typedef void (*RbEmit)(void *ctx, uint32_t card, const uint8_t *key, size_t key_len,
//!                        const uint8_t *str, size_t str_len, double num);
//! uint32_t    rb_abi_version(void);       // RB_CLASSIFY_ABI_VERSION (1)
//! const char *rb_classify_name(void);     // UTF-8, NUL-terminated, static
//! int32_t     rb_classify(const RbClassCard *cards, size_t n, RbEmit emit, void *ctx); // 0 = ok
//! ```
//!
//! All cards of the corpus come in one call, sorted by (src, order), so a mod
//! can compute corpus statistics (TF-IDF, duplicates) in one pass.

use std::ffi::{c_char, c_void};

/// Version of the classification C interface.
pub const CLASSIFY_ABI_VERSION: u32 = 1;

/// A borrowed UTF-8 string (C layout: `RbStr`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RbStr {
    pub ptr: *const u8,
    pub len: usize,
}

impl RbStr {
    pub fn new(s: &str) -> Self {
        RbStr { ptr: s.as_ptr(), len: s.len() }
    }

    /// # Safety
    /// `ptr` must point to `len` bytes of UTF-8 that outlive `'a`.
    pub unsafe fn as_str<'a>(self) -> &'a str {
        if self.len == 0 {
            return "";
        }
        let b = unsafe { std::slice::from_raw_parts(self.ptr, self.len) };
        std::str::from_utf8(b).unwrap_or("")
    }
}

/// A card as a classification mod sees it over the C interface (`RbClassCard`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct RawCard {
    pub index: u32,
    pub src: u32,
    pub order: u32,
    pub layer: u32,
    pub src_kind: u32,
    pub text: RbStr,
    pub heading_path: RbStr,
    pub src_name: RbStr,
    pub cut_level: RbStr,
}

/// The same card with Rust strings.
#[derive(Clone, Copy, Debug)]
pub struct ClassCard<'a> {
    pub index: u32,
    pub src: u32,
    pub order: u32,
    /// false: a feed card; true: notes / references / bibliography.
    pub reference: bool,
    /// The whole source is program code.
    pub code_source: bool,
    pub text: &'a str,
    /// Headings above the card, joined with '\n' ("" when none).
    pub heading_path: &'a str,
    pub src_name: &'a str,
    /// heading / paragraph / line / sentence / word / … ("" unknown).
    pub cut_level: &'a str,
}

impl<'a> ClassCard<'a> {
    /// # Safety
    /// The strings of `r` must be valid for `'a`.
    pub unsafe fn from_raw(r: &RawCard) -> Self {
        unsafe {
            ClassCard {
                index: r.index,
                src: r.src,
                order: r.order,
                reference: r.layer == 1,
                code_source: r.src_kind == 1,
                text: r.text.as_str(),
                heading_path: r.heading_path.as_str(),
                src_name: r.src_name.as_str(),
                cut_level: r.cut_level.as_str(),
            }
        }
    }

    pub fn headings(&self) -> impl Iterator<Item = &'a str> {
        self.heading_path.split('\n').filter(|h| !h.is_empty())
    }
}

pub type EmitFn = unsafe extern "C" fn(
    ctx: *mut c_void,
    card: u32,
    key: *const u8,
    key_len: usize,
    s: *const u8,
    s_len: usize,
    num: f64,
);
pub type ClassifyNameFn = unsafe extern "C" fn() -> *const c_char;
pub type ClassifyFn = unsafe extern "C" fn(cards: *const RawCard, n: usize, emit: EmitFn, ctx: *mut c_void) -> i32;

/// Where a mod writes its results.
pub struct Out {
    pub emit: EmitFn,
    pub ctx: *mut c_void,
}

impl Out {
    /// A string label, e.g. `out.label(c.index, "kind", "table")`.
    pub fn label(&mut self, card: u32, key: &str, value: &str) {
        let s = if value.is_empty() { "-" } else { value };
        unsafe { (self.emit)(self.ctx, card, key.as_ptr(), key.len(), s.as_ptr(), s.len(), 0.0) }
    }

    /// A number, e.g. `out.feature(c.index, "sent_len", 14.2)`. NaN / inf are dropped.
    pub fn feature(&mut self, card: u32, key: &str, value: f64) {
        if value.is_finite() {
            unsafe { (self.emit)(self.ctx, card, key.as_ptr(), key.len(), std::ptr::null(), 0, value) }
        }
    }

    /// 0 / 1 feature from a bool.
    pub fn flag(&mut self, card: u32, key: &str, value: bool) {
        self.feature(card, key, if value { 1.0 } else { 0.0 })
    }
}

/// Exports `fn(&[ClassCard], &mut Out)` as a classification mod named `$name`.
/// A panic is reported as an error (return code 1).
#[macro_export]
macro_rules! export_classify {
    ($name:expr, $classify:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn rb_abi_version() -> u32 {
            $crate::classify::CLASSIFY_ABI_VERSION
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn rb_classify_name() -> *const ::std::ffi::c_char {
            concat!($name, "\0").as_ptr().cast()
        }

        /// # Safety
        /// `cards` points to `n` cards whose strings stay valid during the call.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn rb_classify(
            cards: *const $crate::classify::RawCard,
            n: usize,
            emit: $crate::classify::EmitFn,
            ctx: *mut ::std::ffi::c_void,
        ) -> i32 {
            let raw: &[$crate::classify::RawCard] =
                if n == 0 { &[] } else { unsafe { ::std::slice::from_raw_parts(cards, n) } };
            let cards: Vec<$crate::classify::ClassCard> =
                raw.iter().map(|r| unsafe { $crate::classify::ClassCard::from_raw(r) }).collect();
            let mut out = $crate::classify::Out { emit, ctx };
            match ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| $classify(&cards, &mut out))) {
                Ok(()) => 0,
                Err(_) => 1,
            }
        }
    };
}

pub use crate::export_classify;
