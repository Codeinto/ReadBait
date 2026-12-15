//! Long-press compression of a card's text.
//!
//! The work is done by a compression mod (mods/compress/*.so, C interface, see
//! mods/compress/natasha) for the languages it handles, else by the Python
//! worker (compress/squeeze.py: Natasha for Russian, spaCy for English; desktop
//! only). Either runs only during a press on a card. This side sends the card's
//! prose paragraphs and gets back byte ranges to delete, maps them onto the
//! markdown source and removes them. Headings, code, tables and images are
//! never touched.

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
use std::ffi::{CStr, CString, c_char, c_void};
use std::io::{BufRead, BufReader, Write};
use std::ops::Range;
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};

type Drops = Vec<Vec<(usize, usize)>>;

/// A loaded compression mod.
struct Mod {
    langs: Vec<String>,
    handle: usize, // *mut c_void from rb_compress_init
    run: unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char,
    free: unsafe extern "C" fn(*mut c_char),
    _lib: libloading::Library,
}

/// The first mod in mods/compress/ that loads (with its models from data/squeeze/);
/// loaded on the first press and kept.
static MOD: OnceLock<Option<Arc<Mutex<Mod>>>> = OnceLock::new();

fn load_mod(base: &Path) -> Option<Arc<Mutex<Mod>>> {
    MOD.get_or_init(|| {
        let mut files: Vec<_> = std::fs::read_dir(base.join("mods/compress"))
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "so"))
            .collect();
        files.sort();
        let models = CString::new(base.join("data/squeeze").to_string_lossy().as_bytes()).ok()?;
        files.iter().find_map(|p| unsafe {
            let lib = libloading::Library::new(p).ok()?;
            if (*lib.get::<unsafe extern "C" fn() -> u32>(b"rb_abi_version").ok()?)() != 1 {
                return None;
            }
            let langs = CStr::from_ptr((*lib.get::<unsafe extern "C" fn() -> *const c_char>(b"rb_compress_langs").ok()?)());
            let langs = langs.to_string_lossy().split_whitespace().map(str::to_owned).collect();
            let init = *lib.get::<unsafe extern "C" fn(*const c_char) -> *mut c_void>(b"rb_compress_init").ok()?;
            let run = *lib.get::<unsafe extern "C" fn(*mut c_void, *const c_char) -> *mut c_char>(b"rb_compress").ok()?;
            let free = *lib.get::<unsafe extern "C" fn(*mut c_char)>(b"rb_compress_free").ok()?;
            // models shipped in the APK are handed over mapped, not unpacked onto the phone
            let init_mem = lib.get::<unsafe extern "C" fn(*const u8, usize, *const u8, usize) -> *mut c_void>(b"rb_compress_init_mem").ok();
            let in_apk = if cfg!(target_os = "android") && !base.join("data/squeeze/ru.bin").exists() {
                crate::store::mapped(&base.join("data/squeeze/ru.bin"), "squeeze/ru.bin")
                    .zip(crate::store::mapped(&base.join("data/squeeze/en.bin"), "squeeze/en.bin"))
            } else {
                None
            };
            let h = match (init_mem, in_apk) {
                (Some(f), Some((ru, en))) => f(ru.as_ptr(), ru.len(), en.as_ptr(), en.len()),
                _ => init(models.as_ptr()),
            };
            if h.is_null() {
                eprintln!("readbait: мод сжатия {} не загрузил модели", p.display());
                return None;
            }
            Some(Arc::new(Mutex::new(Mod { langs, handle: h as usize, run, free, _lib: lib })))
        })
    })
    .clone()
}

fn mod_compress(m: &Mutex<Mod>, paras: &[String]) -> Result<Drops, String> {
    let m = m.lock().map_err(|_| crate::tr("мод сжатия сломан", "the compression mod is broken"))?;
    let input = CString::new(serde_json::json!({ "paras": paras }).to_string()).map_err(|e| e.to_string())?;
    let out = unsafe {
        let p = (m.run)(m.handle as *mut c_void, input.as_ptr());
        if p.is_null() {
            return Err(crate::tr("мод сжатия не ответил", "the compression mod did not answer").into());
        }
        let s = CStr::from_ptr(p).to_string_lossy().into_owned();
        (m.free)(p);
        s
    };
    parse_answer(&out)
}

fn parse_answer(line: &str) -> Result<Drops, String> {
    match serde_json::from_str::<serde_json::Value>(line) {
        Ok(v) => match (v.get("drops"), v.get("error")) {
            (Some(d), _) => serde_json::from_value(d.clone()).map_err(|e| e.to_string()),
            (_, e) => Err(e.and_then(|e| e.as_str()).unwrap_or("?").to_owned()),
        },
        Err(e) => Err(e.to_string()),
    }
}

/// One press on one card: the worker starts when the press begins (the mod's
/// models or the Python model load during the hold), gets the text when the
/// ring closes, answers once. Dropping the job (press released early) stops it.
pub struct Job {
    to_worker: Option<Sender<Vec<String>>>,
    rx: Receiver<Result<Drops, String>>,
    pub sent: bool,
}

impl Job {
    pub fn start(base: &Path, lang: &str) -> Result<Job, String> {
        let (tx, rx) = channel();
        let (ptx, prx) = channel::<Vec<String>>();
        let (base, lang) = (base.to_path_buf(), lang.to_owned());
        std::thread::spawn(move || {
            let m = load_mod(&base).filter(|m| m.lock().is_ok_and(|m| m.langs.contains(&lang)));
            let res = match m {
                Some(m) => match prx.recv() {
                    Ok(paras) => mod_compress(&m, &paras),
                    Err(_) => return, // released early
                },
                None if cfg!(target_os = "android") => {
                    let _ = prx.recv();
                    Err(trf!("нет мода сжатия для «{lang}»", "no compression mod for “{lang}”"))
                }
                None => python(&base, &lang, &prx),
            };
            let _ = tx.send(res);
        });
        Ok(Job { to_worker: Some(ptx), rx, sent: false })
    }

    pub fn send(&mut self, paras: &[String]) -> Result<(), String> {
        self.sent = true;
        let t = self.to_worker.take().ok_or(crate::tr("уже отправлено", "already sent"))?;
        t.send(paras.to_vec()).map_err(|_| crate::tr("сжатие не запустилось", "compression did not start").into())
    }

    pub fn poll(&self) -> Option<Result<Drops, String>> {
        self.rx.try_recv().ok()
    }
}

/// The Python worker (desktop): started at once, so its model loads during the hold.
fn python(base: &Path, lang: &str, paras: &Receiver<Vec<String>>) -> Result<Drops, String> {
    let venv = base.join("compress/.venv/bin/python");
    let py = if venv.exists() { venv } else { "python3".into() };
    let mut child: Child = Command::new(&py)
        .arg(base.join("compress/squeeze.py"))
        .arg(lang)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("{}: {e}", py.display()))?;
    let stdin: Option<ChildStdin> = child.stdin.take();
    let res = match paras.recv() {
        Err(_) => Err(String::new()), // released early
        Ok(p) => (|| {
            let mut w = stdin.ok_or(crate::tr("нет ввода", "no input"))?;
            writeln!(w, "{}", serde_json::json!({ "paras": p })).and_then(|_| w.flush()).map_err(|e| e.to_string())?;
            drop(w);
            let out = child.stdout.take().ok_or(crate::tr("нет вывода", "no output"))?;
            let mut line = String::new();
            match BufReader::new(out).read_line(&mut line) {
                Ok(n) if n > 0 => parse_answer(&line),
                _ => Err(crate::tr("нет ответа (natasha/spacy не установлены? запустите ./run.sh)", "no answer (natasha/spacy not installed? run ./run.sh)").into()),
            }
        })(),
    };
    let _ = child.kill();
    let _ = child.wait();
    res
}

/// Model language of a text: Russian when Cyrillic letters are at least half as many as Latin ones.
pub fn lang(text: &str) -> &'static str {
    let (mut cyr, mut lat) = (0usize, 0usize);
    for c in text.chars() {
        if ('\u{400}'..='\u{4ff}').contains(&c) {
            cyr += 1;
        } else if c.is_ascii_alphabetic() {
            lat += 1;
        }
    }
    if cyr > 0 && cyr * 2 >= lat { "ru" } else { "en" }
}

/// One piece of paragraph text: where it sits in the plain text and in the markdown.
struct Seg {
    plain: Range<usize>,
    md: Range<usize>,
    exact: bool, // plain text equals the markdown slice (no escapes, entities, backticks)
}

/// The card's prose, ready to send, and the way back to the markdown.
pub struct Plan {
    pub paras: Vec<String>,
    segs: Vec<Vec<Seg>>,
    inlines: Vec<Range<usize>>, // emphasis, links…: removed whole when all their text goes
}

pub fn opts() -> Options {
    let mut o = Options::empty();
    o.insert(Options::ENABLE_TABLES);
    o.insert(Options::ENABLE_STRIKETHROUGH);
    o
}

pub fn plan(md: &str) -> Plan {
    let mut p = Plan { paras: Vec::new(), segs: Vec::new(), inlines: Vec::new() };
    let mut skip = 0u32; // inside a heading, code block, table, image
    let mut open = false;
    let (mut text, mut segs) = (String::new(), Vec::new());
    let close = |p: &mut Plan, text: &mut String, segs: &mut Vec<Seg>| {
        if !text.trim().is_empty() {
            p.paras.push(std::mem::take(text));
            p.segs.push(std::mem::take(segs));
        }
        text.clear();
        segs.clear();
    };
    for (ev, r) in Parser::new_ext(md, opts()).into_offset_iter() {
        let mut add = |text: &mut String, t: &str, exact: bool| {
            let a = text.len();
            text.push_str(t);
            segs.push(Seg { plain: a..text.len(), md: r.clone(), exact });
        };
        match ev {
            Event::Start(Tag::Heading { .. } | Tag::CodeBlock(_) | Tag::Table(_) | Tag::Image { .. } | Tag::HtmlBlock) => {
                skip += 1
            }
            Event::End(TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::Table | TagEnd::Image | TagEnd::HtmlBlock) => {
                skip = skip.saturating_sub(1)
            }
            Event::Start(Tag::Paragraph | Tag::Item) => {
                close(&mut p, &mut text, &mut segs);
                open = true;
            }
            Event::End(TagEnd::Paragraph | TagEnd::Item) => {
                close(&mut p, &mut text, &mut segs);
                open = false;
            }
            Event::Start(Tag::List(_) | Tag::BlockQuote(_)) => close(&mut p, &mut text, &mut segs),
            Event::Start(Tag::Emphasis | Tag::Strong | Tag::Link { .. } | Tag::Strikethrough) if skip == 0 => {
                p.inlines.push(r.clone())
            }
            _ if skip > 0 || !open => {}
            Event::Text(t) => add(&mut text, &t, md.get(r.clone()) == Some(&*t)),
            Event::Code(t) => add(&mut text, &t, false),
            Event::SoftBreak => add(&mut text, " ", false),
            Event::HardBreak => add(&mut text, "\n", false),
            _ => {}
        }
    }
    close(&mut p, &mut text, &mut segs);
    p
}

impl Plan {
    /// Markdown byte ranges to delete, sorted and merged, from the worker's
    /// per-paragraph plain-text ranges.
    pub fn md_drops(&self, drops: &[Vec<(usize, usize)>]) -> Vec<Range<usize>> {
        let mut out: Vec<Range<usize>> = Vec::new();
        for (segs, ds) in self.segs.iter().zip(drops) {
            for &(a, b) in ds {
                for s in segs {
                    let (x, y) = (a.max(s.plain.start), b.min(s.plain.end));
                    if x >= y {
                        continue;
                    }
                    if x == s.plain.start && y == s.plain.end {
                        out.push(s.md.clone());
                    } else if s.exact {
                        out.push(s.md.start + (x - s.plain.start)..s.md.start + (y - s.plain.start));
                    }
                }
            }
        }
        let mut out = merge(out);
        // an emphasis or link whose text is all gone goes with its markers
        let mut extra = Vec::new();
        for r in &self.inlines {
            let has_text = self.segs.iter().flatten().any(|s| s.md.start >= r.start && s.md.end <= r.end);
            if !has_text {
                continue;
            }
            let all_gone = self
                .segs
                .iter()
                .flatten()
                .filter(|s| s.md.start >= r.start && s.md.end <= r.end)
                .all(|s| covered(&out, &s.md));
            if all_gone {
                extra.push(r.clone());
            }
        }
        out.extend(extra);
        out = merge(out);
        out
    }
}

fn covered(rs: &[Range<usize>], x: &Range<usize>) -> bool {
    rs.iter().any(|r| r.start <= x.start && x.end <= r.end)
}

fn merge(mut rs: Vec<Range<usize>>) -> Vec<Range<usize>> {
    rs.sort_by_key(|r| r.start);
    let mut out: Vec<Range<usize>> = Vec::new();
    for r in rs {
        match out.last_mut() {
            Some(l) if r.start <= l.end => l.end = l.end.max(r.end),
            _ => out.push(r),
        }
    }
    out
}

pub fn apply(md: &str, drops: &[Range<usize>]) -> String {
    let mut s = String::with_capacity(md.len());
    let mut last = 0;
    for r in drops {
        if r.start >= last && md.is_char_boundary(r.start) && md.is_char_boundary(r.end) {
            s.push_str(&md[last..r.start]);
            last = r.end;
        }
    }
    s.push_str(&md[last..]);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore] // needs compress/.venv with natasha
    fn passes() {
        let mut md = "# Глава\n\nСократ, который, как известно, ничего не писал, всё же оставил *глубокий* след в истории\nфилософии. Его ученик Платон (427–347 до н. э.) записал диалоги, в которых учитель беседует с афинянами о добродетели.\n\n- Однако многие исследователи сомневаются, что эти диалоги точно передают взгляды самого Сократа.\n".to_string();
        for _ in 0..4 {
            let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
            let mut j = Job::start(&base, lang(&md)).unwrap();
            let p = plan(&md);
            j.send(&p.paras).unwrap();
            let d = loop {
                if let Some(r) = j.poll() { break r.unwrap(); }
                std::thread::sleep(std::time::Duration::from_millis(20));
            };
            let drops = p.md_drops(&d);
            md = apply(&md, &drops);
            println!("---\n{md}");
        }
    }
}
