//! Shared types for Readbait mods.
//!
//! A card order mod is a small crate of type `cdylib` (see `mods/order/*`).
//! It writes one function and exports it with `export_order!`:
//!
//! ```ignore
//! use rb_mod::{Card, export_order};
//! fn order(cards: &[Card], seed: u32) -> Vec<usize> { (0..cards.len()).collect() }
//! export_order!("Name in the settings menu", order);
//! ```
//!
//! Built, it becomes `lib<name>.so`; as `mods/order/<name>.so` the app picks it
//! up at start and lists it in the settings. The app talks to it through three
//! C functions, so a mod can be written in any language that makes a .so:
//!
//! ```c
//! uint32_t    rb_abi_version(void);          // must return RB_ABI_VERSION (1)
//! const char *rb_order_name(void);           // UTF-8, NUL-terminated, static
//! size_t      rb_order(const RbCard *cards, size_t n, uint32_t seed, uint32_t *out);
//!             // writes n card indices to out (each card exactly once) and
//!             // returns n; returns 0 for "not written yet"
//! ```
//!
//! A mod that needs more than the five `Card` fields uses `export_order_feats!`
//! instead (interface version 2): it also gets every feature the app knows per
//! card, by name. See `feats`.

use std::ffi::c_char;

/// Card classification mods (`mods/classify/`, run by `rb-classify`).
pub mod classify;

/// Card features for order mods (interface version 2, `export_order_feats!`).
pub mod feats;
pub use feats::{Feats, Labels};

/// Version of the C interface below; the app skips mods with another version.
pub const ABI_VERSION: u32 = 1;

/// A feed card as an order mod sees it (C layout: `RbCard`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Card {
    /// Source index.
    pub src: u32,
    /// Position inside its source: 0, 1, 2… in text order.
    pub pos: u32,
    /// 0 prose, 1 dialogue, 2 technical, 3 code.
    pub kind: u32,
    /// How well the card works as the first thing you read, 0..1.
    pub entry: f32,
    /// Card type weight (lists, tables, digit-heavy cards weigh less), 0..1.
    pub quality: f32,
}

pub type AbiVersionFn = unsafe extern "C" fn() -> u32;
pub type NameFn = unsafe extern "C" fn() -> *const c_char;
pub type OrderFn = unsafe extern "C" fn(cards: *const Card, n: usize, seed: u32, out: *mut u32) -> usize;

/// mulberry32: small deterministic PRNG, the same seed gives the same feed.
pub struct Rng(pub u32);

impl Rng {
    /// Uniform float in [0, 1).
    pub fn next(&mut self) -> f64 {
        self.0 = self.0.wrapping_add(0x6D2B_79F5);
        let mut t = self.0;
        t = (t ^ (t >> 15)).wrapping_mul(t | 1);
        t ^= t.wrapping_add((t ^ (t >> 7)).wrapping_mul(t | 61));
        ((t ^ (t >> 14)) as f64) / 4294967296.0
    }

    /// Uniform integer in [0, n).
    pub fn below(&mut self, n: usize) -> usize {
        ((self.next() * n as f64) as usize).min(n - 1)
    }
}

/// Exports `fn(&[Card], u32) -> Vec<usize>` as a card order mod named `$name`.
/// A panic or a wrong result counts as "no order" (the mod shows greyed out).
#[macro_export]
macro_rules! export_order {
    ($name:expr, $order:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn rb_abi_version() -> u32 {
            $crate::ABI_VERSION
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn rb_order_name() -> *const ::std::ffi::c_char {
            concat!($name, "\0").as_ptr().cast()
        }

        /// # Safety
        /// `cards` points to `n` cards and `out` has room for `n` indices.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn rb_order(cards: *const $crate::Card, n: usize, seed: u32, out: *mut u32) -> usize {
            let cards: &[$crate::Card] = if n == 0 { &[] } else { unsafe { ::std::slice::from_raw_parts(cards, n) } };
            let Ok(v) = ::std::panic::catch_unwind(|| $order(cards, seed)) else { return 0 };
            if v.len() != n {
                return 0;
            }
            let out = unsafe { ::std::slice::from_raw_parts_mut(out, n) };
            for (o, i) in out.iter_mut().zip(v) {
                *o = i as u32;
            }
            n
        }
    };
}
