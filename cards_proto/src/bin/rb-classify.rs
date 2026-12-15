//! rb-classify: labels every card of `cards.json` with the classification mods
//! in `mods/classify/` and writes `classes.json`. Labelling only: nothing is
//! hidden or dropped here (the filter stage decides that).
//!
//! Mods (see `feed_app/rb_mod/src/classify.rs` and `feed_app/mods/classify/README.md`):
//!   * `<name>.so`  native mod with the C interface (`export_classify!`);
//!   * any other executable file: gets the cards as JSONL on stdin
//!     `{id, src, src_index, order, heading_path, layer, src_kind, cut_level, text}`
//!     and prints JSONL `{id, labels: {k: "str"}, features: {k: num}}`.
//!     The slow path (LLM, Python, anything).
//!
//! Every mod runs as its own process (native ones through
//! `rb-classify --host-so <file>`), all in parallel, so a crash or error in
//! one does not touch the others. Keys are prefixed with the mod's file name
//! (`form.kind`). Results are cached per mod in `out/classify_cache/` by
//! blake3(cards input + mod file): an unchanged mod is not run again.
//!
//! A mod may keep a finer cache of its own (per source, say) in
//! `$RB_CLASSIFY_CACHE/<mod>/` (the env var is the absolute cache folder).
//!
//! Which mods run: `mods/classify/enabled.txt` (`name on|off`). A mod found for
//! the first time is added there: `.so` mods on, external programs off.
//!
//! Usage: rb-classify [--cards out/cards.json] [--mods ../feed_app/mods/classify]
//!                    [--out out/classes.json] [--no-cache]
//!        rb-classify --host-so <mod.so>   (internal: JSONL in → JSONL out)

use std::collections::BTreeMap;
use std::ffi::{CStr, c_void};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use rb_mod::classify::{
    CLASSIFY_ABI_VERSION, ClassifyFn, ClassifyNameFn, EmitFn, RawCard, RbStr,
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Bump when the cache file format or the input JSONL changes.
const CACHE_VERSION: &str = "rb-classify cache 2";
const SETTINGS: &str = "enabled.txt";

// ---------------------------------------------------------------- input

#[derive(Deserialize)]
struct CardsFile {
    sources: Vec<SrcIn>,
    cards: Vec<CardIn>,
}

#[derive(Deserialize)]
struct SrcIn {
    name: String,
    text_file: String,
    kind: String,
}

#[derive(Deserialize)]
struct CardIn {
    id: usize,
    source: String,
    start: usize,
    end: usize,
    order: usize,
    #[serde(default)]
    heading_path: Vec<String>,
    #[serde(default)]
    layer: String,
    #[serde(default)]
    cut_level: Option<String>,
}

/// One line of the mods' input JSONL.
#[derive(Serialize, Deserialize)]
struct CardLine {
    id: u32,
    src: String,
    src_index: u32,
    order: u32,
    heading_path: Vec<String>,
    layer: String,
    src_kind: String,
    cut_level: String,
    text: String,
}

/// cards.json + text.md files → input lines, sorted by (source, order).
fn load_cards(path: &Path) -> Result<Vec<CardLine>, String> {
    let raw = fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let f: CardsFile = serde_json::from_slice(&raw).map_err(|e| format!("{}: {e}", path.display()))?;
    let base = path.parent().unwrap_or(Path::new("."));
    let mut texts: BTreeMap<&str, (u32, &str, String)> = BTreeMap::new();
    for (i, s) in f.sources.iter().enumerate() {
        let tp = base.join(&s.text_file); // absolute paths stay absolute
        let t = fs::read(&tp).map_err(|e| format!("{}: {e}", tp.display()))?;
        texts.insert(&s.name, (i as u32, &s.kind, String::from_utf8_lossy(&t).into_owned()));
    }
    let mut out = Vec::with_capacity(f.cards.len());
    for c in &f.cards {
        let Some((si, kind, text)) = texts.get(c.source.as_str()) else {
            return Err(format!("card {}: unknown source {}", c.id, c.source));
        };
        let slice = text.get(c.start.min(text.len())..c.end.min(text.len()))
            .map(str::to_string)
            .unwrap_or_else(|| String::from_utf8_lossy(&text.as_bytes()[c.start.min(text.len())..c.end.min(text.len())]).into_owned());
        out.push(CardLine {
            id: c.id as u32,
            src: c.source.clone(),
            src_index: *si,
            order: c.order as u32,
            heading_path: c.heading_path.clone(),
            layer: if c.layer.is_empty() { "feed".into() } else { c.layer.clone() },
            src_kind: kind.to_string(),
            cut_level: c.cut_level.clone().unwrap_or_default(),
            text: slice,
        });
    }
    out.sort_by_key(|c| (c.src_index, c.order, c.id));
    Ok(out)
}

// ---------------------------------------------------------------- results

/// Results of one mod: card id → (labels, features), keys already prefixed.
#[derive(Serialize, Deserialize, Default)]
struct ModResult {
    cards: BTreeMap<u32, CardClasses>,
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct CardClasses {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    labels: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    features: BTreeMap<String, f64>,
}

/// Parses a mod's JSONL output. `#` lines are the host's notes; lines that are
/// not JSON are skipped and counted (a mod may print progress); returns the result and the number of bad lines.
fn parse_output(prefix: &str, out: &str, ids: &std::collections::HashSet<u32>) -> (ModResult, usize) {
    let mut res = ModResult::default();
    let mut bad = 0;
    for line in out.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { bad += 1; continue };
        let Some(id) = v.get("id").and_then(Value::as_u64).map(|x| x as u32) else { bad += 1; continue };
        if !ids.contains(&id) {
            bad += 1;
            continue;
        }
        let e = res.cards.entry(id).or_default();
        if let Some(m) = v.get("labels").and_then(Value::as_object) {
            for (k, x) in m {
                let s = match x {
                    Value::String(s) => s.clone(),
                    Value::Null => continue,
                    other => other.to_string(),
                };
                e.labels.insert(format!("{prefix}.{k}"), s);
            }
        }
        if let Some(m) = v.get("features").and_then(Value::as_object) {
            for (k, x) in m {
                let f = match x {
                    Value::Number(n) => n.as_f64(),
                    Value::Bool(b) => Some(*b as u8 as f64),
                    _ => None,
                };
                if let Some(f) = f.filter(|f| f.is_finite()) {
                    let f = if f.abs() < 1e9 { (f * 1e4).round() / 1e4 } else { f }; // 4 decimals are plenty
                    e.features.insert(format!("{prefix}.{k}"), f);
                }
            }
        }
    }
    (res, bad)
}

// ---------------------------------------------------------------- mods

#[derive(Clone, Copy, PartialEq)]
enum ModKind {
    Native,
    External,
}

struct ModFile {
    id: String,
    path: PathBuf,
    kind: ModKind,
}

fn is_executable(p: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(p).map(|m| m.is_file() && m.permissions().mode() & 0o111 != 0).unwrap_or(false)
}

fn find_mods(dir: &Path) -> Vec<ModFile> {
    let mut v: Vec<ModFile> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .filter(|p| !p.file_name().unwrap_or_default().to_string_lossy().starts_with('.'))
        .filter_map(|p| {
            let id = p.file_stem()?.to_string_lossy().into_owned();
            if p.extension().is_some_and(|x| x == "so") {
                Some(ModFile { id, path: p, kind: ModKind::Native })
            } else if is_executable(&p) {
                Some(ModFile { id, path: p, kind: ModKind::External })
            } else {
                None
            }
        })
        .collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

/// Reads `enabled.txt`, adds mods seen for the first time (native on,
/// external off) and returns the ids that are on.
fn settings(dir: &Path, mods: &[ModFile]) -> std::collections::HashSet<String> {
    let path = dir.join(SETTINGS);
    let mut text = fs::read_to_string(&path).unwrap_or_else(|_| {
        "# Classification mods run by rb-classify: `<name> on` or `<name> off`.\n\
         # <name> is the file name in this folder without .so / extension.\n\
         # New mods are added here when first seen: .so mods on, external programs off.\n"
            .to_string()
    });
    let mut state: BTreeMap<String, bool> = BTreeMap::new();
    for l in text.lines() {
        let l = l.split('#').next().unwrap_or("").trim();
        let mut it = l.split_whitespace();
        if let (Some(n), Some(s)) = (it.next(), it.next()) {
            state.insert(n.to_string(), matches!(s, "on" | "1" | "yes" | "true"));
        }
    }
    let mut added = false;
    for m in mods {
        if !state.contains_key(&m.id) {
            let on = m.kind == ModKind::Native;
            if !text.ends_with('\n') {
                text.push('\n');
            }
            text.push_str(&format!("{} {}\n", m.id, if on { "on" } else { "off" }));
            state.insert(m.id.clone(), on);
            added = true;
        }
    }
    if added {
        let _ = fs::write(&path, text);
    }
    state.into_iter().filter(|(_, on)| *on).map(|(n, _)| n).collect()
}

struct RunReport {
    id: String,
    kind: &'static str,
    name: String,
    status: String,
    cached: bool,
    ms: u128,
    cards: usize,
    bad_lines: usize,
}

/// Runs a mod process: input JSONL on stdin, JSONL on stdout, stderr passes through.
fn run_process(mut cmd: Command, input: &[u8]) -> Result<String, String> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|e| format!("не запустился: {e}"))?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    std::thread::scope(|s| {
        s.spawn(move || {
            let _ = stdin.write_all(input); // a mod may stop reading early: ignore EPIPE
        });
        let mut out = String::new();
        let r = stdout.read_to_string(&mut out);
        let st = child.wait().map_err(|e| e.to_string())?;
        r.map_err(|e| format!("вывод не UTF-8: {e}"))?;
        if !st.success() {
            return Err(format!("завершился с ошибкой ({st})"));
        }
        Ok(out)
    })
}

fn run_mod(
    m: &ModFile,
    input: &[u8],
    input_hash: &blake3::Hash,
    cache_dir: &Path,
    use_cache: bool,
    ids: &std::collections::HashSet<u32>,
) -> (RunReport, Option<ModResult>) {
    let t = Instant::now();
    let kind = if m.kind == ModKind::Native { "native" } else { "external" };
    let mut rep = RunReport { id: m.id.clone(), kind, name: m.id.clone(), status: "ok".into(), cached: false, ms: 0, cards: 0, bad_lines: 0 };
    let code = match fs::read(&m.path) {
        Ok(b) => b,
        Err(e) => {
            rep.status = format!("не читается: {e}");
            return (rep, None);
        }
    };
    let mut h = blake3::Hasher::new();
    h.update(CACHE_VERSION.as_bytes());
    h.update(input_hash.as_bytes());
    h.update(kind.as_bytes());
    h.update(&code);
    let key = h.finalize().to_hex();
    let cache_file = cache_dir.join(format!("{}-{}.json", m.id, &key[..16]));

    if use_cache {
        if let Ok(b) = fs::read(&cache_file) {
            if let Ok(c) = serde_json::from_slice::<CacheFile>(&b) {
                rep.cached = true;
                rep.name = c.name;
                rep.cards = c.result.cards.len();
                rep.ms = t.elapsed().as_millis();
                return (rep, Some(c.result));
            }
        }
    }

    let cmd = match m.kind {
        ModKind::Native => {
            let mut c = Command::new(std::env::current_exe().unwrap_or_else(|_| "rb-classify".into()));
            c.arg("--host-so").arg(&m.path);
            c
        }
        ModKind::External => {
            let mut c = Command::new(&m.path);
            c.current_dir(m.path.parent().unwrap_or(Path::new(".")));
            c
        }
    };
    // a mod may keep its own finer cache (e.g. per source) under $RB_CLASSIFY_CACHE/<mod>/
    let mut cmd = cmd;
    let _ = fs::create_dir_all(cache_dir);
    if let Ok(abs) = fs::canonicalize(cache_dir) {
        cmd.env("RB_CLASSIFY_CACHE", abs);
    }
    let out = match run_process(cmd, input) {
        Ok(o) => o,
        Err(e) => {
            rep.status = e;
            rep.ms = t.elapsed().as_millis();
            return (rep, None);
        }
    };
    // a native host prints its display name on the first line: `#name <name>`
    if let Some(n) = out.lines().next().and_then(|l| l.strip_prefix("#name ")) {
        rep.name = n.to_string();
    }
    let (res, bad) = parse_output(&m.id, &out, ids);
    rep.cards = res.cards.len();
    rep.bad_lines = bad;
    rep.ms = t.elapsed().as_millis();
    let _ = fs::create_dir_all(cache_dir);
    // keep one cache file per mod: drop this mod's older entries
    for e in fs::read_dir(cache_dir).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if let Some(rest) = n.strip_prefix(&format!("{}-", m.id)) {
            if rest.len() == 21 && rest.ends_with(".json") && rest[..16].bytes().all(|b| b.is_ascii_hexdigit()) {
                let _ = fs::remove_file(e.path());
            }
        }
    }
    let cf = CacheFile { name: rep.name.clone(), result: res };
    let tmp = cache_file.with_extension("tmp");
    if fs::write(&tmp, serde_json::to_vec(&cf).unwrap_or_default()).is_ok() {
        let _ = fs::rename(&tmp, &cache_file);
    }
    (rep, Some(cf.result))
}

#[derive(Serialize, Deserialize)]
struct CacheFile {
    name: String,
    result: ModResult,
}

// ---------------------------------------------------------------- native host

unsafe extern "C" fn emit_cb(ctx: *mut c_void, card: u32, key: *const u8, key_len: usize, s: *const u8, s_len: usize, num: f64) {
    let out = unsafe { &mut *(ctx as *mut BTreeMap<u32, (Map<String, Value>, Map<String, Value>)>) };
    let k = unsafe { RbStr { ptr: key, len: key_len }.as_str() }.to_string();
    let e = out.entry(card).or_default();
    if s.is_null() {
        if let Some(n) = serde_json::Number::from_f64(num) {
            e.1.insert(k, Value::Number(n));
        }
    } else {
        e.0.insert(k, Value::String(unsafe { RbStr { ptr: s, len: s_len }.as_str() }.to_string()));
    }
}

/// `--host-so <mod.so>`: loads one native mod, reads input JSONL from stdin,
/// prints `#name …` and the mod's JSONL to stdout.
fn host_so(path: &Path) -> Result<(), String> {
    let mut cards: Vec<CardLine> = Vec::new();
    for l in BufReader::new(std::io::stdin().lock()).lines() {
        let l = l.map_err(|e| e.to_string())?;
        if !l.trim().is_empty() {
            cards.push(serde_json::from_str(&l).map_err(|e| e.to_string())?);
        }
    }
    let heads: Vec<String> = cards.iter().map(|c| c.heading_path.join("\n")).collect();
    let raw: Vec<RawCard> = cards
        .iter()
        .zip(&heads)
        .map(|(c, h)| RawCard {
            index: c.id,
            src: c.src_index,
            order: c.order,
            layer: (c.layer == "reference") as u32,
            src_kind: (c.src_kind == "code") as u32,
            text: RbStr::new(&c.text),
            heading_path: RbStr::new(h),
            src_name: RbStr::new(&c.src),
            cut_level: RbStr::new(&c.cut_level),
        })
        .collect();
    // SAFETY: a mod is native code the user put into mods/classify/ on purpose;
    // this process exists only to run it.
    let lib = unsafe { libloading::Library::new(path) }.map_err(|e| format!("не загрузился: {e}"))?;
    let (abi, name, classify) = unsafe {
        (
            lib.get::<unsafe extern "C" fn() -> u32>(b"rb_abi_version").map(|f| *f),
            lib.get::<ClassifyNameFn>(b"rb_classify_name").map(|f| *f),
            lib.get::<ClassifyFn>(b"rb_classify").map(|f| *f),
        )
    };
    let (Ok(abi), Ok(classify)) = (abi, classify) else {
        return Err("нет функций rb_abi_version / rb_classify".into());
    };
    let v = unsafe { abi() };
    if v != CLASSIFY_ABI_VERSION {
        return Err(format!("версия интерфейса {v}, нужна {CLASSIFY_ABI_VERSION}"));
    }
    let name = name
        .ok()
        .map(|f| unsafe { f() })
        .filter(|p| !p.is_null())
        .map(|p| unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
    let mut res: BTreeMap<u32, (Map<String, Value>, Map<String, Value>)> = BTreeMap::new();
    let rc = unsafe { classify(raw.as_ptr(), raw.len(), emit_cb as EmitFn, &mut res as *mut _ as *mut c_void) };
    if rc != 0 {
        return Err(format!("rb_classify вернул {rc}"));
    }
    let stdout = std::io::stdout();
    let mut w = std::io::BufWriter::new(stdout.lock());
    writeln!(w, "#name {name}").map_err(|e| e.to_string())?;
    for (id, (labels, features)) in res {
        let line = serde_json::json!({ "id": id, "labels": labels, "features": features });
        writeln!(w, "{line}").map_err(|e| e.to_string())?;
    }
    w.flush().map_err(|e| e.to_string())
}

// ---------------------------------------------------------------- main

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let arg = |k: &str| args.iter().position(|a| a == k).and_then(|i| args.get(i + 1)).cloned();
    if let Some(p) = arg("--host-so") {
        if let Err(e) = host_so(Path::new(&p)) {
            eprintln!("rb-classify: {}: {e}", p);
            std::process::exit(1);
        }
        return;
    }
    let t0 = Instant::now();
    let cards_path = PathBuf::from(arg("--cards").unwrap_or_else(|| "out/cards.json".into()));
    let mods_dir = PathBuf::from(arg("--mods").unwrap_or_else(|| "../feed_app/mods/classify".into()));
    let out_path = PathBuf::from(arg("--out").unwrap_or_else(|| "out/classes.json".into()));
    let use_cache = !args.iter().any(|a| a == "--no-cache");
    let cache_dir = out_path.parent().unwrap_or(Path::new(".")).join("classify_cache");

    let cards = match load_cards(&cards_path) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("rb-classify: {e}");
            std::process::exit(1);
        }
    };
    let mut input = Vec::with_capacity(cards.iter().map(|c| c.text.len() + 200).sum());
    for c in &cards {
        serde_json::to_writer(&mut input, c).unwrap();
        input.push(b'\n');
    }
    let input_hash = blake3::hash(&input);
    let ids: std::collections::HashSet<u32> = cards.iter().map(|c| c.id).collect();
    let t_load = t0.elapsed();

    let mods = find_mods(&mods_dir);
    let on = settings(&mods_dir, &mods);
    let active: Vec<&ModFile> = mods.iter().filter(|m| on.contains(&m.id)).collect();

    let results: Vec<(RunReport, Option<ModResult>)> = std::thread::scope(|s| {
        let hs: Vec<_> = active
            .iter()
            .map(|m| {
                let (input, ih, cd, ids) = (&input, &input_hash, &cache_dir, &ids);
                s.spawn(move || run_mod(m, input, ih, cd, use_cache, ids))
            })
            .collect();
        hs.into_iter().map(|h| h.join().expect("mod thread")).collect()
    });

    // merge: card order of cards.json (by id)
    let mut merged: BTreeMap<u32, CardClasses> = cards.iter().map(|c| (c.id, CardClasses::default())).collect();
    for (_, r) in &results {
        let Some(r) = r else { continue };
        for (id, c) in &r.cards {
            if let Some(m) = merged.get_mut(id) {
                m.labels.extend(c.labels.iter().map(|(k, v)| (k.clone(), v.clone())));
                m.features.extend(c.features.iter().map(|(k, v)| (k.clone(), *v)));
            }
        }
    }
    let mods_json: Vec<Value> = results
        .iter()
        .map(|(r, _)| {
            serde_json::json!({ "id": r.id, "name": r.name, "kind": r.kind, "status": r.status,
                "cached": r.cached, "ms": r.ms as u64, "cards": r.cards, "bad_lines": r.bad_lines })
        })
        .collect();
    let off: Vec<&str> = mods.iter().filter(|m| !on.contains(&m.id)).map(|m| m.id.as_str()).collect();
    let cards_json: Vec<Value> = merged
        .into_iter()
        .map(|(id, c)| serde_json::json!({ "id": id, "labels": c.labels, "features": c.features }))
        .collect();
    let doc = serde_json::json!({
        "about": "rb-classify: labels and numeric features per card; keys are <mod>.<key>. Labelling only, nothing hidden.",
        "cards_file": cards_path.to_string_lossy(),
        "input_blake3": input_hash.to_hex().as_str(),
        "mods": mods_json,
        "mods_off": off,
        "cards": cards_json,
    });
    let tmp = out_path.with_extension("json.tmp");
    if let Err(e) = fs::write(&tmp, serde_json::to_vec(&doc).unwrap()).and_then(|_| fs::rename(&tmp, &out_path)) {
        eprintln!("rb-classify: {}: {e}", out_path.display());
        std::process::exit(1);
    }

    eprintln!("rb-classify: {} cards, load {:.0} ms", cards.len(), t_load.as_secs_f64() * 1000.0);
    for (r, _) in &results {
        let c = if r.cached { " (кэш)" } else { "" };
        let bad = if r.bad_lines > 0 { format!(", {} строк не разобрано", r.bad_lines) } else { String::new() };
        eprintln!("  {:<12} {:>6} ms{c}  {} карточек  {}{bad}", r.id, r.ms, r.cards, r.status);
    }
    if !off.is_empty() {
        eprintln!("  выключены: {}", off.join(", "));
    }
    eprintln!("rb-classify: → {} ({:.2} s)", out_path.display(), t0.elapsed().as_secs_f64());
}
