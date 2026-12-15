//! Lists the UI modules (src/modules/*.rs) for modules/mod.rs: a file that
//! declares `pub(crate) const ORDER: u32` and `pub(crate) fn new()` (returning a
//! `Box<dyn Module>`) is a module.
//! Adding a module is adding a file; nothing else is edited.

use std::fmt::Write;
use std::path::Path;

fn main() {
    // the same script builds app/ and android/ (the phone's crate of the same source)
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../app/src/modules");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<_> = std::fs::read_dir(&dir).expect("src/modules").flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "rs") && p.file_name().is_some_and(|n| n != "mod.rs")).collect();
    files.sort();
    let (mut mods, mut list) = (String::new(), String::new());
    for p in &files {
        println!("cargo:rerun-if-changed={}", p.display());
        let name = p.file_stem().unwrap().to_str().expect("a module file name in ASCII");
        let src = std::fs::read_to_string(p).expect("module file");
        // a file-level #![cfg(…)] applies to its listing too
        let cfg = src.lines().map(str::trim).find_map(|l| l.strip_prefix("#![cfg(").and_then(|r| r.strip_suffix(")]"))).map(|c| format!("#[cfg({c})]\n")).unwrap_or_default();
        writeln!(mods, "{cfg}#[path = {:?}]\npub(crate) mod {name};", p.display().to_string()).unwrap();
        let is_module = src.contains("pub(crate) const ORDER: u32") && src.contains("pub(crate) fn new()");
        if is_module {
            writeln!(list, "    {cfg}v.push(({name}::ORDER, {name}::new()));").unwrap();
        }
    }
    let out = format!("{mods}\n/// Every module, in its ORDER.\npub(crate) fn all() -> Vec<Box<dyn crate::core_ui::Module>> {{\n    let mut v: Vec<(u32, Box<dyn crate::core_ui::Module>)> = Vec::new();\n{list}    v.sort_by_key(|m| m.0);\n    v.into_iter().map(|m| m.1).collect()\n}}\n");
    std::fs::write(Path::new(&std::env::var("OUT_DIR").unwrap()).join("modules.rs"), out).unwrap();
}
