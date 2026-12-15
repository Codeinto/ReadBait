//! Renders the cards of one source (env RB_SRC, feed RB_FEED) the way the app
//! does, one frame per card, and prints the slowest ones. For finding hangs on a
//! single source; not part of the normal test run (`--ignored`).

use crate::{data, fonts, md};
use eframe::egui::{self, Color32};
use std::collections::HashMap;
use std::time::Instant;

#[test]
#[ignore]
fn render_one_source() {
    let feed = std::env::var("RB_FEED").unwrap_or_else(|_| "../../cards_proto/out/feed.json".into());
    let src = std::env::var("RB_SRC").unwrap_or_else(|_| "html_wiki_ru".into());
    let Ok(mut lib) = data::Library::load(std::path::Path::new(&feed)) else { panic!("no feed {feed}") };
    let Some(si) = lib.feed.sources.iter().position(|s| s.name == src) else { panic!("no source {src}") };
    let ctx = egui::Context::default();
    let fam = fonts::setup(&ctx);
    let st = md::Style {
        fs: 23.0,
        fg: Color32::WHITE,
        mute: Color32::GRAY,
        acc: Color32::GREEN,
        head: Color32::WHITE,
        code_bg: Color32::BLACK,
        line: Color32::DARK_GRAY,
        serif: fam.serif.clone(),
        bold: fam.serif_bold.clone(),
        mono: fam.mono.clone(),
        sans: fam.sans_bold.clone(),
    };
    let ixs: Vec<usize> = (0..lib.feed.cards.len()).filter(|&i| lib.feed.cards[i].s == si).collect();
    let only: Option<usize> = std::env::var("RB_CARD").ok().and_then(|v| v.parse().ok());
    let mut times = Vec::new();
    for ix in ixs {
        if only.is_some_and(|o| o != ix) {
            continue;
        }
        let (body, _) = lib.body(ix);
        eprintln!("card {ix} start {} ({} bytes)…", lib.feed.cards[ix].start, body.len());
        let t = Instant::now();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 860.0))),
            ..Default::default()
        };
        // two frames, the second with the pointer over the text (hover paths: sideways-scrolling blocks)
        for k in 0..2 {
            let mut input = input.clone();
            if k == 1 {
                input.events.push(egui::Event::PointerMoved(egui::pos2(300.0, 60.0)));
            }
            let _ = ctx.run_ui(input, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.set_width(851.0);
                    md::render(ui, &body, &st);
                });
            });
        }
        times.push((t.elapsed().as_secs_f64() * 1000.0, ix));
    }
    times.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (ms, ix) in times.iter().take(5) {
        eprintln!("slowest: card {ix} {ms:.1} ms");
    }
}

/// How many cards with images the current filter (data/settings.json) hides, and why.
#[test]
#[ignore]
fn image_cards_hidden() {
    let feed = std::env::var("RB_FEED").unwrap_or_else(|_| "../../cards_proto/out/feed.json".into());
    let Ok(mut lib) = data::Library::load(std::path::Path::new(&feed)) else { panic!("no feed {feed}") };
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read("../data/settings.json").unwrap()).unwrap();
    let f = crate::filter::Filter::from_settings(&v);
    let view = f.view(&lib);
    let (mut total, mut hidden) = (0, 0);
    let mut why: HashMap<String, usize> = HashMap::new();
    for ix in 0..lib.feed.cards.len() {
        if !lib.body(ix).0.contains("![img") {
            continue;
        }
        total += 1;
        if view.hidden[ix] {
            hidden += 1;
            let names = crate::filter::names(&lib, lib.feed.cards[ix].t).join("+");
            *why.entry(if names.is_empty() { "junk_pct".into() } else { names }).or_default() += 1;
        }
    }
    eprintln!("image cards {total}, hidden {hidden}: {why:?}");
}

/// Renders one image card (RB_START=source:offset) for a few frames, letting the
/// decoding thread work, and lists the image textures egui ended up with.
#[test]
#[ignore]
fn image_card_textures() {
    let feed = std::env::var("RB_FEED").unwrap_or_else(|_| "../../cards_proto/out/feed.json".into());
    let start = std::env::var("RB_START").unwrap_or_else(|_| "pdf_texttiling:3".into());
    let (name, off) = start.rsplit_once(':').unwrap();
    let off: usize = off.parse().unwrap();
    let Ok(mut lib) = data::Library::load(std::path::Path::new(&feed)) else { panic!("no feed {feed}") };
    let si = lib.feed.sources.iter().position(|s| s.name == name).unwrap();
    let ix = (0..lib.feed.cards.len()).filter(|&i| lib.feed.cards[i].s == si && lib.feed.cards[i].start <= off).max_by_key(|&i| lib.feed.cards[i].start).unwrap();
    let (body, _) = lib.body(ix);
    eprintln!("card {ix}: images in markdown: {}", body.matches("![img").count());
    for l in body.lines().filter(|l| l.contains("![img")) {
        eprintln!("  {l}");
    }
    let ctx = egui::Context::default();
    let fam = fonts::setup(&ctx);
    let st = md::Style {
        fs: 23.0, fg: Color32::WHITE, mute: Color32::GRAY, acc: Color32::GREEN, head: Color32::WHITE,
        code_bg: Color32::BLACK, line: Color32::DARK_GRAY,
        serif: fam.serif.clone(), bold: fam.serif_bold.clone(), mono: fam.mono.clone(), sans: fam.sans_bold.clone(),
    };
    for _ in 0..20 {
        let input = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 860.0))), ..Default::default() };
        let _ = ctx.run_ui(input, |ui| {
            ui.set_width(851.0);
            md::render(ui, &body, &st);
        });
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let names: Vec<String> = ctx.tex_manager().read().allocated().map(|(_, m)| format!("{} {:?}", m.name, m.size)).filter(|n| n.starts_with("img:")).collect();
    eprintln!("image textures: {names:#?}");
}
