//! The interface's language: Russian or English.
//!
//! Every string a person sees is written at its place in both languages:
//! `tr("Настройки", "Settings")` for a fixed one, `trf!("скрыто {n}", "{n} hidden")`
//! for one with values. A module keeps its strings in its own file this way; there
//! is no table to edit. The card text itself is never translated.
//!
//! The language is one global (`en()`), read at start from settings.json's "lang"
//! ("ru" / "en"); without it, the system's: `LANG` on the computer, the phone's
//! locale on Android. ⚙ → «Язык» switches it live (`set_en`).

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

static EN: AtomicBool = AtomicBool::new(false);

/// Is the interface in English?
pub(crate) fn en() -> bool {
    EN.load(Ordering::Relaxed)
}

/// Switches the interface's language (the phone's own dialogs too).
pub(crate) fn set_en(on: bool) {
    EN.store(on, Ordering::Relaxed);
    #[cfg(target_os = "android")]
    crate::android::set_lang(on);
}

/// The language's code as settings.json keeps it.
pub(crate) fn code() -> &'static str {
    if en() { "en" } else { "ru" }
}

/// `ru` or `en`, by the interface's language.
pub(crate) fn tr(ru: &'static str, en: &'static str) -> &'static str {
    if self::en() { en } else { ru }
}

/// `format!` in the interface's language: `trf!("скрыто {n}", "{n} hidden")`,
/// `trf!("{} из {}", "{} of {}", a, b)`.
macro_rules! trf {
    ($ru:literal, $en:literal $(, $a:expr)* $(,)?) => {
        if $crate::i18n::en() { format!($en $(, $a)*) } else { format!($ru $(, $a)*) }
    };
}

/// Sets the language from `<base>/data/settings.json` ("lang"), else from the system.
/// Called once at start, before anything is drawn.
pub(crate) fn load(base: &Path) {
    let saved = std::fs::read(base.join("data/settings.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok())
        .and_then(|v| v.get("lang").and_then(|l| l.as_str()).map(str::to_owned));
    let lang = saved.or_else(system);
    set_en(lang.is_some_and(|l| is_en(&l)));
}

/// A language code / locale ("en", "en_US.UTF-8", "ru_RU") → English? Russian and
/// the languages around it stay Russian; any other language gets English.
fn is_en(l: &str) -> bool {
    let l = l.trim().to_ascii_lowercase();
    !(l.is_empty() || l == "c" || l == "posix" || ["ru", "uk", "be", "kk"].iter().any(|r| l.starts_with(r)))
}

/// The system's language, if it says.
fn system() -> Option<String> {
    #[cfg(test)]
    return None; // the tests draw in Russian unless they switch
    #[cfg(all(not(test), target_os = "android"))]
    return crate::android::system_lang();
    #[cfg(all(not(test), not(target_os = "android")))]
    return ["LC_ALL", "LC_MESSAGES", "LANG"].iter().filter_map(|k| std::env::var(k).ok()).find(|v| !v.is_empty());
}

#[cfg(test)]
mod tests {
    #[test]
    fn locales() {
        for l in ["en", "en_US.UTF-8", "de_DE", "fr"] {
            assert!(super::is_en(l), "{l}");
        }
        for l in ["ru", "ru_RU.UTF-8", "uk_UA", "kk", "C", "POSIX", ""] {
            assert!(!super::is_en(l), "{l}");
        }
    }

    #[test]
    fn russian_by_default_in_tests() {
        let n = 3;
        assert_eq!(super::tr("Да", "Yes"), "Да");
        assert_eq!(trf!("скрыто {n}", "{n} hidden"), "скрыто 3");
    }
}
