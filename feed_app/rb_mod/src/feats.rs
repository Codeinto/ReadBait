//! Card features for order mods (interface version 2).
//!
//! Besides the five fixed `Card` fields, a version-2 mod gets a table with
//! everything the app knows about each card: one column per feature, one row
//! per card, in the same order as `cards`. The app fills the table; a new
//! feature shows up as a new column, so mods see it without an interface change.
//!
//! ```ignore
//! use rb_mod::{Card, Feats, export_order_feats};
//! fn order(cards: &[Card], f: &Feats, seed: u32) -> Vec<usize> {
//!     let junk = f.num("card.junk").unwrap_or(&[]);
//!     let mut v: Vec<usize> = (0..cards.len()).collect();
//!     v.sort_by(|&a, &b| junk.get(a).unwrap_or(&0.0).total_cmp(junk.get(b).unwrap_or(&0.0)));
//!     v
//! }
//! export_order_feats!("Сначала читаемые", order);
//! ```
//!
//! C layout:
//!
//! ```c
//! typedef struct {
//!     const char  *name;     // "card.junk", "source.kind"… UTF-8, NUL-terminated
//!     uint32_t     kind;     // 0 number, 1 label
//!     const float *num;      // kind 0: n values, NaN = the card has no value
//!     const uint32_t *code;  // kind 1: n codes into dict, UINT32_MAX = no value
//!     const char *const *dict; size_t dict_len;  // kind 1: label texts
//! } RbColumn;
//! typedef struct { size_t n_cards; size_t n_cols; const RbColumn *cols; } RbFeatures;
//!
//! uint32_t rb_abi_version(void);  // returns 2
//! size_t   rb_order2(const RbCard *cards, size_t n, const RbFeatures *f,
//!                    uint32_t seed, uint32_t *out);  // same result rule as rb_order
//! ```

use crate::Card;
use std::ffi::{CStr, c_char};

/// Interface version of mods that take the feature table.
pub const ABI_VERSION_FEATS: u32 = 2;

pub const KIND_NUM: u32 = 0;
pub const KIND_LABEL: u32 = 1;
/// "No value" code in a label column.
pub const NO_LABEL: u32 = u32::MAX;

#[repr(C)]
pub struct Column {
    pub name: *const c_char,
    pub kind: u32,
    pub num: *const f32,
    pub code: *const u32,
    pub dict: *const *const c_char,
    pub dict_len: usize,
}

#[repr(C)]
pub struct Features {
    pub n_cards: usize,
    pub n_cols: usize,
    pub cols: *const Column,
}

pub type Order2Fn =
    unsafe extern "C" fn(cards: *const Card, n: usize, feats: *const Features, seed: u32, out: *mut u32) -> usize;

/// Safe view of the feature table, for mods written in Rust.
pub struct Feats<'a> {
    n: usize,
    cols: &'a [Column],
}

/// One label column: a text (or none) per card.
pub struct Labels<'a> {
    code: &'a [u32],
    dict: Vec<&'a str>,
}

impl Labels<'_> {
    /// Label of card `i`; None if the card has none.
    pub fn get(&self, i: usize) -> Option<&str> {
        self.code.get(i).and_then(|&c| self.dict.get(c as usize)).copied()
    }
    /// Raw code of card `i` (index into `values()`, NO_LABEL = none): cheap to compare.
    pub fn code(&self, i: usize) -> u32 {
        self.code.get(i).copied().unwrap_or(NO_LABEL)
    }
    /// All distinct label texts of this column.
    pub fn values(&self) -> &[&str] {
        &self.dict
    }
}

impl<'a> Feats<'a> {
    /// # Safety
    /// `f` is null or points to a valid table that outlives `'a`.
    pub unsafe fn from_raw(f: *const Features) -> Feats<'a> {
        if f.is_null() {
            return Feats { n: 0, cols: &[] };
        }
        let f = unsafe { &*f };
        let cols = if f.n_cols == 0 { &[][..] } else { unsafe { std::slice::from_raw_parts(f.cols, f.n_cols) } };
        Feats { n: f.n_cards, cols }
    }

    fn col(&self, name: &str) -> Option<&'a Column> {
        self.cols.iter().find(|c| !c.name.is_null() && unsafe { CStr::from_ptr(c.name) }.to_bytes() == name.as_bytes())
    }

    /// Names of all columns.
    pub fn names(&self) -> Vec<&'a str> {
        self.cols
            .iter()
            .filter(|c| !c.name.is_null())
            .filter_map(|c| unsafe { CStr::from_ptr(c.name) }.to_str().ok())
            .collect()
    }

    /// Number column `name`: one value per card, NaN where a card has none.
    pub fn num(&self, name: &str) -> Option<&'a [f32]> {
        let c = self.col(name).filter(|c| c.kind == KIND_NUM && !c.num.is_null())?;
        Some(unsafe { std::slice::from_raw_parts(c.num, self.n) })
    }

    /// Label column `name`.
    pub fn label(&self, name: &str) -> Option<Labels<'a>> {
        let c = self.col(name).filter(|c| c.kind == KIND_LABEL && !c.code.is_null())?;
        let code = unsafe { std::slice::from_raw_parts(c.code, self.n) };
        let dict = if c.dict_len == 0 || c.dict.is_null() {
            Vec::new()
        } else {
            unsafe { std::slice::from_raw_parts(c.dict, c.dict_len) }
                .iter()
                .map(|&p| if p.is_null() { "" } else { unsafe { CStr::from_ptr(p) }.to_str().unwrap_or("") })
                .collect()
        };
        Some(Labels { code, dict })
    }
}

/// Exports `fn(&[Card], &Feats, u32) -> Vec<usize>` as an order mod named `$name`
/// that reads card features. A panic or a wrong result counts as "no order".
#[macro_export]
macro_rules! export_order_feats {
    ($name:expr, $order:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn rb_abi_version() -> u32 {
            $crate::feats::ABI_VERSION_FEATS
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn rb_order_name() -> *const ::std::ffi::c_char {
            concat!($name, "\0").as_ptr().cast()
        }

        /// # Safety
        /// `cards` points to `n` cards, `feats` to a table of `n` rows, `out` has room for `n`.
        #[unsafe(no_mangle)]
        pub unsafe extern "C" fn rb_order2(
            cards: *const $crate::Card,
            n: usize,
            feats: *const $crate::feats::Features,
            seed: u32,
            out: *mut u32,
        ) -> usize {
            let cards: &[$crate::Card] = if n == 0 { &[] } else { unsafe { ::std::slice::from_raw_parts(cards, n) } };
            let f = unsafe { $crate::feats::Feats::from_raw(feats) };
            let Ok(v) = ::std::panic::catch_unwind(::std::panic::AssertUnwindSafe(|| $order(cards, &f, seed))) else {
                return 0;
            };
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

/// Builds a feature table (app side): owns every buffer the C view points into.
#[derive(Default)]
pub struct Table {
    n: usize,
    names: Vec<std::ffi::CString>,
    nums: Vec<Vec<f32>>,
    codes: Vec<Vec<u32>>,
    dict_s: Vec<Vec<std::ffi::CString>>,
    dict_p: Vec<Vec<*const c_char>>,
    kinds: Vec<(u32, usize)>, // (kind, index into nums or codes)
    cols: Vec<Column>,
    head: Option<Features>,
}

impl Table {
    pub fn new(n_cards: usize) -> Self {
        Table { n: n_cards, ..Default::default() }
    }

    fn name(&mut self, name: &str) {
        self.names.push(std::ffi::CString::new(name.replace('\0', "")).unwrap_or_default());
    }

    /// Adds a number column (NaN = no value). Length must be the card count.
    pub fn num(&mut self, name: &str, v: Vec<f32>) {
        assert_eq!(v.len(), self.n, "column {name}");
        self.name(name);
        self.kinds.push((KIND_NUM, self.nums.len()));
        self.nums.push(v);
    }

    /// Adds a label column from one text (or none) per card.
    pub fn label<'s>(&mut self, name: &str, v: impl IntoIterator<Item = Option<&'s str>>) {
        let mut dict: Vec<&str> = Vec::new();
        let mut index = std::collections::HashMap::new();
        let code: Vec<u32> = v
            .into_iter()
            .map(|s| match s {
                None => NO_LABEL,
                Some(s) => *index.entry(s).or_insert_with(|| {
                    dict.push(s);
                    (dict.len() - 1) as u32
                }),
            })
            .collect();
        assert_eq!(code.len(), self.n, "column {name}");
        self.name(name);
        let ds: Vec<std::ffi::CString> =
            dict.iter().map(|s| std::ffi::CString::new(s.replace('\0', "")).unwrap_or_default()).collect();
        self.dict_p.push(ds.iter().map(|c| c.as_ptr()).collect());
        self.dict_s.push(ds);
        self.kinds.push((KIND_LABEL, self.codes.len()));
        self.codes.push(code);
    }

    /// The C view; valid while the table lives and is not changed.
    pub fn raw(&mut self) -> *const Features {
        self.cols = self
            .kinds
            .iter()
            .zip(&self.names)
            .map(|(&(kind, k), name)| match kind {
                KIND_NUM => Column {
                    name: name.as_ptr(),
                    kind,
                    num: self.nums[k].as_ptr(),
                    code: std::ptr::null(),
                    dict: std::ptr::null(),
                    dict_len: 0,
                },
                _ => Column {
                    name: name.as_ptr(),
                    kind,
                    num: std::ptr::null(),
                    code: self.codes[k].as_ptr(),
                    dict: self.dict_p[k].as_ptr(),
                    dict_len: self.dict_p[k].len(),
                },
            })
            .collect();
        self.head = Some(Features { n_cards: self.n, n_cols: self.cols.len(), cols: self.cols.as_ptr() });
        self.head.as_ref().unwrap()
    }

    /// Same rows, keeping only cards `ix` (in that order).
    pub fn select(&self, ix: &[usize]) -> Table {
        let mut t = Table::new(ix.len());
        for (&(kind, k), name) in self.kinds.iter().zip(&self.names) {
            let name = name.to_str().unwrap_or("");
            if kind == KIND_NUM {
                t.num(name, ix.iter().map(|&i| self.nums[k][i]).collect());
            } else {
                let d = &self.dict_s[k];
                t.label(name, ix.iter().map(|&i| d.get(self.codes[k][i] as usize).and_then(|c| c.to_str().ok())));
            }
        }
        t
    }
}
