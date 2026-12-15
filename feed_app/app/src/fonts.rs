//! Fonts: a serif for reading and a sans for the chrome, taken from the
//! system font folders (first found wins); egui's built-in fonts otherwise.

use eframe::egui::{FontData, FontDefinitions, FontFamily};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Font families the app draws with.
pub struct Fam {
    pub serif: FontFamily,
    pub serif_bold: FontFamily,
    pub sans: FontFamily,
    pub sans_bold: FontFamily,
    pub mono: FontFamily,
}

// (regular, bold) file names, in order of preference.
const SERIF: &[(&str, &str)] = &[
    ("Literata-Regular.ttf", "Literata-Bold.ttf"),
    ("PTSerif-Regular.ttf", "PTSerif-Bold.ttf"),
    ("PTF55F.ttf", "PTF75F.ttf"),
    ("NotoSerif-Regular.ttf", "NotoSerif-Bold.ttf"),
    ("DejaVuSerif.ttf", "DejaVuSerif-Bold.ttf"),
    ("LiberationSerif-Regular.ttf", "LiberationSerif-Bold.ttf"),
    ("FreeSerif.ttf", "FreeSerifBold.ttf"),
    ("FreeSerif.otf", "FreeSerifBold.otf"),
];
const SANS: &[(&str, &str)] = &[
    ("Inter-Regular.ttf", "Inter-SemiBold.ttf"),
    ("NotoSans-Regular.ttf", "NotoSans-SemiBold.ttf"),
    ("NotoSans-Regular.ttf", "NotoSans-Bold.ttf"),
    ("Roboto-Regular.ttf", "Roboto-Medium.ttf"), // Android
    ("Cantarell-Regular.otf", "Cantarell-Bold.otf"),
    ("DejaVuSans.ttf", "DejaVuSans-Bold.ttf"),
    ("LiberationSans-Regular.ttf", "LiberationSans-Bold.ttf"),
];
const MONO: &[(&str, &str)] = &[
    ("JetBrainsMono-Regular.ttf", ""),
    ("DejaVuSansMono.ttf", ""),
    ("LiberationMono-Regular.ttf", ""),
    ("DroidSansMono.ttf", ""), // Android
];

// fallback for symbols (arrows, ⚙…) missing in the chosen fonts
const SYMBOLS: &[(&str, &str)] = &[
    ("DejaVuSans.ttf", ""),
    ("NotoSansSymbols2-Regular.ttf", ""),
    ("NotoSansSymbols-Regular.ttf", ""),
    ("FreeSerif.ttf", ""),
];

fn font_files() -> Vec<PathBuf> {
    let mut roots = vec![PathBuf::from("/usr/share/fonts"), PathBuf::from("/usr/local/share/fonts"), PathBuf::from("/system/fonts")];
    if let Some(h) = std::env::var_os("HOME") {
        let h = PathBuf::from(h);
        roots.push(h.join(".local/share/fonts"));
        roots.push(h.join(".fonts"));
    }
    let mut out = Vec::new();
    let mut stack = roots;
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

fn find<'a>(files: &'a [PathBuf], name: &str) -> Option<&'a Path> {
    if name.is_empty() {
        return None;
    }
    files
        .iter()
        .find(|p| p.file_name().is_some_and(|f| f.to_string_lossy().eq_ignore_ascii_case(name)))
        .map(PathBuf::as_path)
}

fn pick<'a>(files: &'a [PathBuf], list: &[(&str, &str)]) -> Option<(&'a Path, Option<&'a Path>)> {
    list.iter().find_map(|(r, b)| find(files, r).map(|r| (r, find(files, b))))
}

pub fn setup(ctx: &eframe::egui::Context) -> Fam {
    let files = font_files();
    let mut defs = FontDefinitions::default();
    let mut base = defs.families[&FontFamily::Proportional].clone();
    let add = |defs: &mut FontDefinitions, key: &str, path: Option<&Path>| -> bool {
        match path.and_then(|p| std::fs::read(p).ok()) {
            Some(bytes) => {
                defs.font_data.insert(key.into(), Arc::new(FontData::from_owned(bytes)));
                true
            }
            None => false,
        }
    };
    if add(&mut defs, "symbols", pick(&files, SYMBOLS).map(|s| s.0)) {
        base.push("symbols".into());
        for f in [FontFamily::Proportional, FontFamily::Monospace] {
            defs.families.get_mut(&f).unwrap().push("symbols".into());
        }
    }
    let family = |defs: &mut FontDefinitions, name: &str, first: &[&str]| {
        let mut v: Vec<String> = first.iter().map(|s| s.to_string()).collect();
        v.extend(base.iter().cloned());
        defs.families.insert(FontFamily::Name(name.into()), v);
        FontFamily::Name(name.into())
    };

    let serif = pick(&files, SERIF);
    let has_serif = add(&mut defs, "serif", serif.map(|s| s.0));
    let has_serif_bold = add(&mut defs, "serif-bold", serif.and_then(|s| s.1));
    let sans = pick(&files, SANS);
    let has_sans = add(&mut defs, "sans", sans.map(|s| s.0));
    let has_sans_bold = add(&mut defs, "sans-bold", sans.and_then(|s| s.1));
    let mono = pick(&files, MONO);
    if add(&mut defs, "mono", mono.map(|s| s.0)) {
        defs.families.get_mut(&FontFamily::Monospace).unwrap().insert(0, "mono".into());
    }

    let s = if has_serif { vec!["serif"] } else { vec![] };
    let sb = match (has_serif_bold, has_serif) { (true, _) => vec!["serif-bold"], (_, true) => vec!["serif"], _ => vec![] };
    let n = if has_sans { vec!["sans"] } else { vec![] };
    let nb = match (has_sans_bold, has_sans) { (true, _) => vec!["sans-bold"], (_, true) => vec!["sans"], _ => vec![] };
    let fam = Fam {
        serif: family(&mut defs, "f-serif", &s),
        serif_bold: family(&mut defs, "f-serif-bold", &sb),
        sans: family(&mut defs, "f-sans", &n),
        sans_bold: family(&mut defs, "f-sans-bold", &nb),
        mono: FontFamily::Monospace,
    };
    // widgets (settings panel) use the sans
    if has_sans {
        defs.families.get_mut(&FontFamily::Proportional).unwrap().insert(0, "sans".into());
    }
    ctx.set_fonts(defs);
    fam
}
