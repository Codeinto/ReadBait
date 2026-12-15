//! UI modules: each one a feature end to end (see core_ui/module.rs).
//!
//! A module is a file here; nothing else is edited to add one. build.rs finds
//! every file that declares
//!     pub(crate) const ORDER: u32 = …;   // its place: lower is asked first
//!     pub(crate) fn new() -> Box<dyn crate::core_ui::Module>
//! and lists it below in that order: the first to take an input (`Flow::Eat`)
//! keeps it, buttons left of ⚙ go from ⚙ leftwards, parts of ⚙ go top to
//! bottom. A file that starts with `#![cfg(…)]` (e.g. not on the phone) is
//! listed under the same cfg.
//!
//! The modules now: notes 5 (a tap on a footnote's number: the note), word 10
//! (a tap on a word: its meaning), sources 20 (the
//! library in ⚙: add files, the books), marks 30 (bookmarks, notes,
//! highlights), ocr 40 (the background OCR queue), hidden 50 («Скрытое»: what
//! the filter hides, as a tab), collection 60 («Коллекция»: cards bought with
//! the bytes read), compress 70 (a double tap: the text compressed), topic 80
//! («Слово дня»), book 90 (one book read in order, its menu on the cover).

include!(concat!(env!("OUT_DIR"), "/modules.rs"));
