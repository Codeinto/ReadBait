//! Order mods: every `*.so` in `mods/order/` is loaded at start, asked for its
//! name and its card order. See `rb_mod` for the interface: version 1 mods get
//! the five `Card` fields, version 2 mods also the feature table (`rb_mod::feats`).

use libloading::Library;
use rb_mod::feats::{ABI_VERSION_FEATS, Order2Fn, Table};
use rb_mod::{ABI_VERSION, AbiVersionFn, Card, NameFn, OrderFn};
use std::ffi::CStr;
use std::path::Path;

pub struct OrderMod {
    pub id: String,                // file name without .so
    pub name: String,              // label in the settings (Russian)
    pub name_en: Option<String>,   // the label in English, if known (`label()` picks)
    pub short: Option<String>,     // a shorter label for the order selector (else `name`)
    pub short_en: Option<String>,
    pub order: Option<Vec<usize>>, // None: empty or broken (shown greyed out)
    pub note: Option<String>,      // why it is greyed out
    _lib: Option<Library>,
}

impl OrderMod {
    /// An order made by the app itself (no .so), e.g. «Слово дня» (topic.rs).
    #[cfg_attr(target_os = "android", allow(dead_code))] // «Слово дня» is not in the phone build
    pub fn made(id: &str, name: &str, order: Vec<usize>) -> OrderMod {
        OrderMod { id: id.into(), name: name.into(), name_en: None, short: None, short_en: None, order: Some(order), note: None, _lib: None }
    }

    /// With its English label.
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub fn en(mut self, name: &str) -> OrderMod {
        self.name_en = Some(name.into());
        self
    }

    /// With a shorter label for the order selector (Russian, English).
    #[cfg_attr(target_os = "android", allow(dead_code))]
    pub fn short(mut self, label: &str, en: &str) -> OrderMod {
        self.short = Some(label.into());
        self.short_en = Some(en.into());
        self
    }

    /// The label in the interface's language.
    pub fn label(&self) -> &str {
        match &self.name_en {
            Some(en) if crate::i18n::en() => en,
            _ => &self.name,
        }
    }

    /// The order selector's label in the interface's language: the short one if there is one.
    pub fn short_label(&self) -> &str {
        let short = if crate::i18n::en() { self.short_en.as_ref().or(self.short.as_ref()) } else { self.short.as_ref() };
        short.map_or(self.label(), String::as_str)
    }
}

/// English names of the order mods that come with the app (their .so says the
/// Russian one; a mod may export `rb_order_name_en` itself instead).
fn known_en(name: &str) -> Option<&'static str> {
    Some(match name {
        "По порядку" => "In order",
        "Рандом" => "Random",
        "Алгоритмический" => "Algorithmic",
        _ => return None,
    })
}

pub fn load_all(dir: &Path, cards: &[Card], feats: &mut Table, seed: u32) -> Vec<OrderMod> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "so") && p.is_file())
        .collect();
    files.sort();
    let raw = feats.raw();
    files.iter().map(|p| load(p, cards, raw, seed)).collect()
}

fn load(path: &Path, cards: &[Card], feats: *const rb_mod::feats::Features, seed: u32) -> OrderMod {
    let id = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let broken = |note: String| OrderMod { id: id.clone(), name: id.clone(), name_en: None, short: None, short_en: None, order: None, note: Some(note), _lib: None };
    // SAFETY: a mod is native code the user put into mods/order/ on purpose.
    let lib = match unsafe { Library::new(path) } {
        Ok(l) => l,
        Err(e) => return broken(trf!("не загрузился: {e}", "did not load: {e}")),
    };
    let (Ok(abi), Ok(name_fn)) =
        (unsafe { (lib.get::<AbiVersionFn>(b"rb_abi_version").map(|f| *f), lib.get::<NameFn>(b"rb_order_name").map(|f| *f)) })
    else {
        return broken(crate::tr("нет функций rb_abi_version / rb_order_name", "no rb_abi_version / rb_order_name functions").into());
    };
    let v = unsafe { abi() };
    // version 1: rb_order(cards…); version 2: rb_order2(cards, features…)
    let run: Box<dyn Fn(&mut [u32]) -> usize> = match v {
        ABI_VERSION => match unsafe { lib.get::<OrderFn>(b"rb_order") } {
            Ok(f) => {
                let f = *f;
                Box::new(move |out: &mut [u32]| unsafe { f(cards.as_ptr(), cards.len(), seed, out.as_mut_ptr()) })
            }
            Err(_) => return broken(crate::tr("нет функции rb_order", "no rb_order function").into()),
        },
        ABI_VERSION_FEATS => match unsafe { lib.get::<Order2Fn>(b"rb_order2") } {
            Ok(f) => {
                let f = *f;
                Box::new(move |out: &mut [u32]| unsafe { f(cards.as_ptr(), cards.len(), feats, seed, out.as_mut_ptr()) })
            }
            Err(_) => return broken(crate::tr("нет функции rb_order2", "no rb_order2 function").into()),
        },
        _ => return broken(trf!("версия интерфейса {v}, нужна {ABI_VERSION} или {ABI_VERSION_FEATS}", "interface version {v}, needs {ABI_VERSION} or {ABI_VERSION_FEATS}")),
    };
    let name = unsafe {
        let p = name_fn();
        if p.is_null() { id.clone() } else { CStr::from_ptr(p).to_string_lossy().into_owned() }
    };
    // optional: `const char *rb_order_name_en(void)`, the name in English
    let name_en = unsafe { lib.get::<NameFn>(b"rb_order_name_en").map(|f| *f) }
        .ok()
        .map(|f| unsafe { f() })
        .filter(|p| !p.is_null())
        .map(|p| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
        .or_else(|| known_en(&name).map(str::to_owned));

    let n = cards.len();
    let mut out = vec![u32::MAX; n];
    let got = run(&mut out);
    let (order, note) = if got == 0 && n > 0 {
        (None, Some(crate::tr("пока пустой", "empty so far").to_string()))
    } else if got != n {
        (None, Some(trf!("вернул {got} карточек из {n}", "returned {got} cards of {n}")))
    } else {
        let mut seen = vec![false; n];
        let ok = out.iter().all(|&i| (i as usize) < n && !std::mem::replace(&mut seen[i as usize], true));
        if ok {
            (Some(out.into_iter().map(|i| i as usize).collect()), None)
        } else {
            (None, Some(crate::tr("порядок с повторами или пропусками", "an order with repeats or gaps").to_string()))
        }
    };
    OrderMod { id, name, name_en, short: None, short_en: None, order, note, _lib: Some(lib) }
}
