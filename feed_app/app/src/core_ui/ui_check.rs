//! Draws the phone's ⚙ screens (settings, sources, bookmarks) on the computer
//! into PNG files, for looking at the layout without a phone or an emulator:
//! `cargo test --release ui_check -- --ignored`, pictures in `data/ui_check/`.
//!
//! The app runs its real drawing code with the phone layout turned on
//! (`PHONE_UI`) at a phone's size and density; egui's output is rasterised
//! here on the CPU (triangles with the font texture), so no GPU is needed.
//! Each test's data comes from its own scratch folder (`target/ui_check_scratch/<test>`),
//! emptied when the test starts: the reader's own files are not touched, nothing is
//! left over from an earlier run, and tests running in parallel do not share files.
//! All of them take `UI_CHECK_LOCK` (they switch the global `PHONE_UI`), so a
//! parallel run draws the same pictures as a serial one.

use crate::{App, Page, data};
use eframe::egui::{self, Color32, Pos2, Rect, TextureId, epaint::ImageDelta, pos2, vec2};
use std::collections::HashMap;
use std::path::Path;

/// (name, width dp, height dp, density)
const SCREENS: &[(&str, f32, f32, f32)] = &[
    ("360x800@2.0", 360.0, 800.0, 2.0),
    ("411x914@2.625", 411.0, 914.0, 2.625),
    ("393x873@3.0", 393.0, 873.0, 3.0),
    ("800x1280@2.0_tablet", 800.0, 1280.0, 2.0),
];
const ZOOM: f32 = 0.78; // the app's zoom on Android (App::new)

struct Tex {
    size: [usize; 2],
    px: Vec<[f32; 4]>, // premultiplied, 0..1
}

fn apply(texs: &mut HashMap<TextureId, Tex>, id: TextureId, d: &ImageDelta) {
    let egui::ImageData::Color(img) = &d.image;
    let conv = |c: &Color32| [c.r() as f32 / 255.0, c.g() as f32 / 255.0, c.b() as f32 / 255.0, c.a() as f32 / 255.0];
    match d.pos {
        None => {
            texs.insert(id, Tex { size: img.size, px: img.pixels.iter().map(conv).collect() });
        }
        Some([x0, y0]) => {
            let Some(t) = texs.get_mut(&id) else { return };
            for y in 0..img.size[1] {
                for x in 0..img.size[0] {
                    t.px[(y0 + y) * t.size[0] + x0 + x] = conv(&img.pixels[y * img.size[0] + x]);
                }
            }
        }
    }
}

fn sample(t: &Tex, uv: Pos2) -> [f32; 4] {
    // bilinear
    let (w, h) = (t.size[0] as f32, t.size[1] as f32);
    let (x, y) = (uv.x * w - 0.5, uv.y * h - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |xi: f32, yi: f32| {
        let xi = (xi.max(0.0) as usize).min(t.size[0] - 1);
        let yi = (yi.max(0.0) as usize).min(t.size[1] - 1);
        t.px[yi * t.size[0] + xi]
    };
    let (a, b, c, d) = (at(x0, y0), at(x0 + 1.0, y0), at(x0, y0 + 1.0), at(x0 + 1.0, y0 + 1.0));
    let mut o = [0.0; 4];
    for k in 0..4 {
        o[k] = (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy;
    }
    o
}

/// Rasterises egui's triangles into an RGBA image of `w`×`h` pixels.
fn raster(prims: &[egui::ClippedPrimitive], texs: &HashMap<TextureId, Tex>, ppp: f32, w: usize, h: usize) -> Vec<u8> {
    let mut buf = vec![[0.0f32, 0.0, 0.0, 1.0]; w * h];
    for p in prims {
        let egui::epaint::Primitive::Mesh(m) = &p.primitive else { continue };
        let Some(tex) = texs.get(&m.texture_id) else { continue };
        let clip = Rect::from_min_max(p.clip_rect.min * ppp, p.clip_rect.max * ppp).intersect(Rect::from_min_size(Pos2::ZERO, vec2(w as f32, h as f32)));
        if !clip.is_positive() {
            continue;
        }
        for tri in m.indices.chunks_exact(3) {
            let v = [&m.vertices[tri[0] as usize], &m.vertices[tri[1] as usize], &m.vertices[tri[2] as usize]];
            let q: Vec<Pos2> = v.iter().map(|v| pos2(v.pos.x * ppp, v.pos.y * ppp)).collect();
            let area = (q[1].x - q[0].x) * (q[2].y - q[0].y) - (q[2].x - q[0].x) * (q[1].y - q[0].y);
            if area.abs() < 1e-6 {
                continue;
            }
            let bb = Rect::from_points(&q).intersect(clip);
            if !bb.is_positive() {
                continue;
            }
            let (x0, x1) = (bb.min.x.floor() as usize, (bb.max.x.ceil() as usize).min(w));
            let (y0, y1) = (bb.min.y.floor() as usize, (bb.max.y.ceil() as usize).min(h));
            let solid = v[0].uv == v[1].uv && v[1].uv == v[2].uv;
            let col: Vec<[f32; 4]> = v.iter().map(|v| [v.color.r() as f32 / 255.0, v.color.g() as f32 / 255.0, v.color.b() as f32 / 255.0, v.color.a() as f32 / 255.0]).collect();
            for y in y0..y1 {
                for x in x0..x1 {
                    let c = pos2(x as f32 + 0.5, y as f32 + 0.5);
                    if !clip.contains(c) {
                        continue;
                    }
                    let e = |a: Pos2, b: Pos2| (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
                    let (w0, w1, w2) = (e(q[1], q[2]) / area, e(q[2], q[0]) / area, e(q[0], q[1]) / area);
                    if w0 < -1e-4 || w1 < -1e-4 || w2 < -1e-4 {
                        continue;
                    }
                    let uv = pos2(
                        v[0].uv.x * w0 + v[1].uv.x * w1 + v[2].uv.x * w2,
                        v[0].uv.y * w0 + v[1].uv.y * w1 + v[2].uv.y * w2,
                    );
                    // a solid shape (one uv: the texture's white texel) is sampled exactly,
                    // text bilinearly
                    let t = if solid { [1.0; 4] } else if false { tex.px[((v[0].uv.y * tex.size[1] as f32) as usize).min(tex.size[1] - 1) * tex.size[0] + ((v[0].uv.x * tex.size[0] as f32) as usize).min(tex.size[0] - 1)] } else { sample(tex, uv) };
                    let mut s = [0.0; 4];
                    for k in 0..4 {
                        s[k] = (col[0][k] * w0 + col[1][k] * w1 + col[2][k] * w2) * t[k];
                    }
                    let d = &mut buf[y * w + x];
                    for k in 0..3 {
                        d[k] = s[k] + d[k] * (1.0 - s[3]);
                    }
                }
            }
        }
    }
    buf.iter().flat_map(|p| [(p[0].clamp(0.0, 1.0) * 255.0) as u8, (p[1].clamp(0.0, 1.0) * 255.0) as u8, (p[2].clamp(0.0, 1.0) * 255.0) as u8, 255]).collect()
}

static UI_CHECK_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// `UI_CHECK_LANG=en` draws the pictures in English, into data/ui_check_en/
/// (`dir` with ui_check → ui_check_en); otherwise in Russian, into `dir`.
fn lang(dir: &str) -> std::path::PathBuf {
    let en = std::env::var("UI_CHECK_LANG").is_ok_and(|l| l == "en");
    crate::i18n::set_en(en);
    if en { dir.replacen("ui_check", "ui_check_en", 1).into() } else { dir.into() }
}

/// The book module of `app` (its menu is opened directly for the pictures).
fn book(app: &mut App) -> &mut crate::modules::book::Book {
    let i = app.module_index("book").expect("book");
    app.modules[i].any().downcast_mut().expect("book")
}

/// The test's own empty folder, `target/ui_check_scratch/<name>`.
fn scratch(name: &str) -> std::path::PathBuf {
    let p = Path::new("../target/ui_check_scratch").join(name);
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).expect("scratch folder");
    p
}

/// A fresh feed_app folder for the app in `dir`: empty data/, the order mods linked in.
fn app_base(dir: &Path) {
    std::fs::create_dir_all(dir.join("data")).expect("data");
    std::fs::create_dir_all(dir.join("mods")).expect("mods");
    let _ = std::os::unix::fs::symlink(std::fs::canonicalize("../mods/order").expect("mods"), dir.join("mods/order"));
}

#[test]
#[ignore]
fn ui_check() {
    let _guard = UI_CHECK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let feed = Path::new("../../cards_proto/out/feed.json");
    let out_dir = &lang("../data/ui_check");
    let base = &scratch("ui_check");
    app_base(base);
    let _ = std::fs::create_dir_all(out_dir);
    crate::PHONE_UI.store(true, std::sync::atomic::Ordering::Relaxed);

    // one app (the feed is loaded once, as in a normal start), drawn at each screen size
    let lib = data::Library::load(feed).expect("feed");
    crate::progress::init(&lib, feed); // chapters are global: this test's library, not the last test's
    let ctx = egui::Context::default();
    let mut app = App::new(&ctx, lib, base, feed);
    ctx.set_zoom_factor(ZOOM);
    // something on the bookmarks page: three bookmarks, one with a note
    for ix in [0usize, 40, 400] {
        let c = &app.lib.feed.cards[ix.min(app.lib.feed.cards.len() - 1)];
        let (s, a, b) = (c.s, c.start, c.end);
        if !app.ann.bookmark_at(s, a, b) {
            app.ann.toggle_bookmark(&app.lib, s, a, b);
        }
        if ix == 40 {
            app.ann.set_note(&app.lib, s, a, b, "проверить это место ещё раз, длинная заметка переносится на следующие строки");
        }
    }
    let mut texs: HashMap<TextureId, Tex> = HashMap::new();
    let mut t0 = 0.0;
    for &(name, wdp, hdp, density) in SCREENS {
        let (wpx, hpx) = ((wdp * density) as usize, (hdp * density) as usize);
        let ppp = density * ZOOM;
        let pages: Vec<(&str, Page)> = vec![
            ("settings", Page::Main),
            ("sources", Page::Module(app.module_index("sources").expect("sources"), 0)),
            ("bookmarks", Page::Module(app.module_index("marks").expect("marks"), 0)),
            ("filter", Page::Filter),
            ("reading", Page::Reading),
        ];
        for (pname, page) in pages {
            app.settings = true;
            app.page = page;
            if pname == "sources" {
                let i = app.module_index("sources").expect("sources");
                let m = app.modules[i].any().downcast_mut::<crate::modules::sources::Sources>().expect("sources");
                m.tick(&["fb2_sakhalin", "pdf_attention"]);
            }
            let mut last = None;
            t0 += 10.0;
            for frame in 0..8 {
                let mut input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(wpx as f32 / ppp, hpx as f32 / ppp))),
                    // past the areas' fade-in and the card's slide
                    time: Some(t0 + frame as f64 * 0.2),
                    ..Default::default()
                };
                input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(density);
                let out = ctx.run_ui(input, |ui| {
                    crate::set_dp(ui.ctx());
                    app.draw(ui);
                });
                for (id, ds) in &out.textures_delta.set {
                    for d in ds {
                        apply(&mut texs, *id, d);
                    }
                }
                last = Some(out);
            }
            let out = last.expect("frame");
            let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
            let rgba = raster(&prims, &texs, out.pixels_per_point, wpx, hpx);
            let file = out_dir.join(format!("{pname}_{name}.png"));
            image::save_buffer(&file, &rgba, wpx as u32, hpx as u32, image::ColorType::Rgba8).expect("png");
            eprintln!("{} ({}x{} px, {:.3} points per px)", file.display(), wpx, hpx, out.pixels_per_point);
        }
    }
    // ⚙ scrolled to its end, the language dropdown closed and open: the menu must stay
    // on the screen (phones: the row is near the bottom edge; the computer too)
    let cases: &[(&str, bool, f32, f32, f32, f32)] = &[
        ("393x873@3.0", true, 393.0, 873.0, 3.0, ZOOM),
        ("411x914@2.625", true, 411.0, 914.0, 2.625, ZOOM),
        ("desktop_1280x860", false, 1280.0, 860.0, 1.0, 1.0),
    ];
    for &(sname, phone, wdp, hdp, density, zoom) in cases {
        crate::PHONE_UI.store(phone, std::sync::atomic::Ordering::Relaxed);
        ctx.set_zoom_factor(zoom);
        let (wpx, hpx) = ((wdp * density) as usize, (hdp * density) as usize);
        let ppp = density * zoom;
        let screen = vec2(wpx as f32 / ppp, hpx as f32 / ppp);
        app.settings = true;
        app.page = Page::Main;
        for (pname, open) in [("lang_closed", false), ("lang_open", true)] {
            ctx.data_mut(|d| d.insert_temp(crate::core_ui::settings::lang_menu_id(), open));
            let mut last = None;
            t0 += 10.0;
            for frame in 0..16 {
                let mut input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, screen)),
                    time: Some(t0 + frame as f64 * 0.2),
                    ..Default::default()
                };
                if frame < 4 {
                    // the panel's list scrolled down to its end
                    let at = pos2(screen.x - 120.0, screen.y * 0.5);
                    input.events.push(egui::Event::PointerMoved(at));
                    input.events.push(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: vec2(0.0, -2000.0),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(density);
                let out = ctx.run_ui(input, |ui| {
                    crate::set_dp(ui.ctx());
                    app.draw(ui);
                });
                for (id, ds) in &out.textures_delta.set {
                    for d in ds {
                        apply(&mut texs, *id, d);
                    }
                }
                last = Some(out);
            }
            if open {
                let menu = ctx.memory(|m| m.area_rect(egui::Id::unique("rb_lang_menu_area"))).expect("the language menu is drawn");
                let room = ctx.content_rect();
                assert!(room.contains_rect(menu), "{sname}: the language menu {menu:?} leaves the screen {room:?}");
            }
            let out = last.expect("frame");
            let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
            let rgba = raster(&prims, &texs, out.pixels_per_point, wpx, hpx);
            let file = out_dir.join(format!("settings_{pname}_{sname}.png"));
            image::save_buffer(&file, &rgba, wpx as u32, hpx as u32, image::ColorType::Rgba8).expect("png");
            eprintln!("{}", file.display());
        }
    }
    crate::PHONE_UI.store(true, std::sync::atomic::Ordering::Relaxed);
    ctx.data_mut(|d| d.insert_temp(crate::core_ui::settings::lang_menu_id(), false));
}

#[test]
#[ignore]
fn ocr_ui_check() {
    let _guard = UI_CHECK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let feed = Path::new("../../cards_proto/out/feed.json");
    let out_dir = &lang("../data/ui_check");
    let base = &scratch("ocr_ui_check");
    app_base(base);
    let _ = std::fs::create_dir_all(out_dir);

    let lib = data::Library::load(feed).expect("feed");
    crate::progress::init(&lib, feed); // chapters are global: this test's library, not the last test's
    let ctx = egui::Context::default();
    let mut app = App::new(&ctx, lib, base, feed);
    let ocr_ix = app.module_index("ocr").expect("ocr");
    app.modules[ocr_ix].any().downcast_mut::<crate::modules::ocr::Ocr>().expect("ocr").seed_demo();

    let mut texs: HashMap<TextureId, Tex> = HashMap::new();
    let mut t0 = 0.0;
    let cases: &[(&str, bool, f32, f32, f32, f32)] = &[
        ("phone_393x873", true, 393.0, 873.0, 3.0, ZOOM),
        ("desktop_1280x860", false, 1280.0, 860.0, 1.0, 1.0),
    ];
    for &(label, phone, wdp, hdp, density, zoom) in cases {
        crate::PHONE_UI.store(phone, std::sync::atomic::Ordering::Relaxed);
        ctx.set_zoom_factor(zoom);
        let (wpx, hpx) = ((wdp * density) as usize, (hdp * density) as usize);
        let ppp = density * zoom;
        let src_ix = app.module_index("sources").expect("sources");
        for (pname, open_settings, page) in [
            ("ocr_settings", true, Page::Main),
            ("ocr_page", true, Page::Module(ocr_ix, 0)),
            ("desktop_sources", true, Page::Module(src_ix, 0)),
            ("desktop_filter", true, Page::Filter),
            ("desktop_reading", true, Page::Reading),
        ] {
            app.settings = open_settings;
            app.page = page;
            let mut last = None;
            t0 += 10.0;
            for frame in 0..6 {
                let mut input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(wpx as f32 / ppp, hpx as f32 / ppp))),
                    time: Some(t0 + frame as f64 * 0.2),
                    ..Default::default()
                };
                input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(density);
                let out = ctx.run_ui(input, |ui| {
                    crate::set_dp(ui.ctx());
                    app.draw(ui);
                });
                for (id, ds) in &out.textures_delta.set {
                    for d in ds {
                        apply(&mut texs, *id, d);
                    }
                }
                last = Some(out);
            }
            let out = last.expect("frame");
            let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
            let rgba = raster(&prims, &texs, out.pixels_per_point, wpx, hpx);
            let file = out_dir.join(format!("{pname}_{label}.png"));
            image::save_buffer(&file, &rgba, wpx as u32, hpx as u32, image::ColorType::Rgba8).expect("png");
            eprintln!("{} ({}x{} px)", file.display(), wpx, hpx);
        }
    }
}

/// The phone's first start without a library (the APK brings none): the app must not
/// fall over anywhere a feed is expected, and the feed shows «Добавьте книгу».
/// `cargo test --release empty_library -- --ignored`; pictures `empty_*.png` in data/ui_check/.
#[test]
#[ignore]
fn empty_library() {
    let _guard = UI_CHECK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let out_dir = &lang("../data/ui_check");
    let base = &scratch("empty_library").join("feed_app");
    app_base(base);
    let _ = std::fs::create_dir_all(out_dir);
    crate::PHONE_UI.store(true, std::sync::atomic::Ordering::Relaxed);
    let feed = base.join("../cards_proto/out/feed.json"); // not there
    let ctx = egui::Context::default();
    crate::progress::init(&data::Library::empty(), &feed);
    let mut app = App::new(&ctx, data::Library::empty(), base, &feed);
    ctx.set_zoom_factor(ZOOM);
    let mut texs: HashMap<TextureId, Tex> = HashMap::new();
    let (name, wdp, hdp, density) = SCREENS[0];
    let (wpx, hpx) = ((wdp * density) as usize, (hdp * density) as usize);
    let ppp = density * ZOOM;
    let mut t0 = 0.0;
    let mut pages: Vec<(&str, bool, Page)> = vec![("feed", false, Page::Main), ("settings", true, Page::Main), ("filter", true, Page::Filter), ("reading", true, Page::Reading)];
    for m in ["sources", "marks"] {
        pages.push((m, true, Page::Module(app.module_index(m).expect("module"), 0)));
    }
    for (pname, settings, page) in pages {
        app.settings = settings;
        app.page = page;
        t0 += 10.0;
        let mut last = None;
        for frame in 0..8 {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(wpx as f32 / ppp, hpx as f32 / ppp))),
                time: Some(t0 + frame as f64 * 0.2),
                ..Default::default()
            };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(density);
            // the frame as App::ui runs it (modules polled, events sent, the feed drawn)
            let out = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                crate::set_dp(&ctx);
                app.each(&ctx, |m, cx| {
                    m.poll(cx);
                    crate::core_ui::Flow::Pass
                });
                app.poll_recut(&ctx);
                app.flush_events(&ctx);
                app.input(&ctx);
                app.flush_events(&ctx);
                app.draw(ui);
                app.count_seen(&ctx);
                app.flush_events(&ctx);
                app.ann.tick();
            });
            for (id, ds) in &out.textures_delta.set {
                for d in ds {
                    apply(&mut texs, *id, d);
                }
            }
            last = Some(out);
        }
        let out = last.expect("frame");
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        let rgba = raster(&prims, &texs, out.pixels_per_point, wpx, hpx);
        let file = out_dir.join(format!("empty_{pname}_{name}.png"));
        image::save_buffer(&file, &rgba, wpx as u32, hpx as u32, image::ColorType::Rgba8).expect("png");
        eprintln!("{}", file.display());
    }
    assert!(app.lib.feed.cards.is_empty());
}

/// The collection's cards: real pieces of several books, one per tier, drawn as
/// the full-screen view draws them (cardart.rs, sky.rs), the concepts from
/// rb_topic with the book's graph (as the module does):
/// `cargo test --release collection_cards -- --ignored --nocapture`,
/// pictures `collection_*.png` in data/ui_check/. Needs rb_topic built and the
/// library's topic graphs (data/topic/<lib>/books).
#[test]
#[ignore]
fn collection_cards() {
    let _guard = UI_CHECK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use crate::collection::{Item, Tier};
    let out_dir = &lang("../data/ui_check");
    let _ = std::fs::create_dir_all(out_dir);
    let base = Path::new("..");
    // fresh book graphs: target/collection_check (rb_topic book …/cards.json …), else the library's
    let lib = Some(std::path::PathBuf::from("../target/collection_check")).filter(|p| p.join("books").is_dir()).or_else(|| {
        std::fs::read_dir("../data/topic").ok()?.flatten().map(|e| e.path()).find(|p| p.join("stop.txt").is_file() && p.join("books").is_dir())
    }).expect("a library's topic graphs");
    let stop = lib.join("stop.txt");
    let tmp = &scratch("collection_cards");
    let srcs = Path::new("../../convert_bench/out/rust/auto");
    let cases = [("epub_plato", 0.31, Tier::Legendary), ("fb2_sakhalin", 0.52, Tier::Epic), ("epub_meditations", 0.42, Tier::Rare), ("html_wiki_ru", 0.33, Tier::Uncommon), ("epub_smith", 0.6, Tier::Common)];
    let ctx = egui::Context::default();
    let fam = crate::fonts::setup(&ctx);
    let f = crate::cardart::Fonts { serif: fam.serif.clone(), sans: fam.sans.clone() };
    let (wpt, hpt, ppp) = (400.0f32, 560.0f32, 2.0f32);
    let (wpx, hpx) = ((wpt * ppp) as usize, (hpt * ppp) as usize);
    let mut texs: HashMap<TextureId, Tex> = HashMap::new(); // the font texture comes once
    for (n, (name, at, tier)) in cases.into_iter().enumerate() {
        let Ok(all) = std::fs::read_to_string(srcs.join(name).join("text.md")) else {
            eprintln!("no {name}");
            continue;
        };
        // a card-sized piece, from a paragraph start
        let mut a = (all.len() as f64 * at) as usize;
        while !all.is_char_boundary(a) {
            a += 1;
        }
        let a = all[a..].find("\n\n").map_or(a, |i| a + i + 2);
        // ~700 bytes (a usual card), to the end of a sentence
        let mut b = (a + 650).min(all.len());
        while !all.is_char_boundary(b) {
            b += 1;
        }
        let b = all[b..].find(['.', '!', '?']).map_or(all.len(), |i| b + i + 1).min(a + 1000);
        let mut b2 = b;
        while !all.is_char_boundary(b2) {
            b2 -= 1;
        }
        let text = all[a..b2].trim().to_string();
        let graph_with = |book: Option<&Path>| {
            let (inp, out) = (tmp.join("card.txt"), tmp.join("card.json"));
            std::fs::write(&inp, &text).ok()?;
            let dict = base.join("data/dict");
            let mut args: Vec<&Path> = vec![Path::new("card"), &dict, &stop, &inp, &out];
            if let Some(b) = book {
                args.push(b);
            }
            crate::modules::topic::run(base, &args).ok()?;
            serde_json::from_slice::<crate::constel::Graph>(&std::fs::read(&out).ok()?).ok()
        };
        let bg = lib.join("books").join(format!("{name}.graph"));
        let seed = crate::constel::seed_of(blake3::hash(text.as_bytes()).as_bytes());
        let alone = graph_with(None).map(|g| crate::constel::build(&g, &text, seed).stars.len());
        let graph = graph_with(bg.is_file().then_some(bg.as_path())).expect("rb_topic card");
        let con = crate::constel::build(&graph, &text, seed);
        let title = std::fs::read_to_string(srcs.join(name).join("meta.json")).ok().and_then(|m| serde_json::from_str::<serde_json::Value>(&m).ok()).and_then(|v| v["title"].as_str().map(str::to_owned)).unwrap_or(name.to_string());
        let mut item = Item { id: 1, source: name.into(), title, name: name.into(), start: a, end: a + text.len(), tier, quote: (0, 0), text: text.clone(), lang: crate::squeeze::lang(&text).into(), created: 0, graph: Some(graph.clone()) };
        item.quote = crate::collection::default_quote(&text);
        let card = Rect::from_min_size(pos2(0.0, 0.0), vec2(wpt, hpt));
        let art = crate::cardart::art_rect(card, tier);
        let spec = crate::sky::Spec { w: (art.width() * ppp) as u32, h: (art.height() * ppp) as u32, tier, seed, book: crate::constel::seed_of(blake3::hash(name.as_bytes()).as_bytes()), bytes: text.len(), ratio: crate::sky::ratio(&text) };
        let layers = crate::sky::make(&spec);
        let margin_px = (layers[0].img.width() - spec.w) as f32 / 2.0;
        let mut last = None;
        let mut handles = Vec::new();
        for frame in 0..3 {
            let mut input = egui::RawInput { screen_rect: Some(card), time: Some(frame as f64 * 0.1), ..Default::default() };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(ppp);
            let out = ctx.run_ui(input, |ui| {
                if handles.is_empty() {
                    for l in &layers {
                        let img = egui::ColorImage::from_rgba_unmultiplied([l.img.width() as usize, l.img.height() as usize], l.img.as_raw());
                        handles.push((l.kind, ui.ctx().load_texture(l.kind.name(), img, egui::TextureOptions::LINEAR)));
                    }
                }
                let sky = crate::cardart::Sky { layers: handles.clone(), margin_px };
                crate::cardart::draw(ui.painter(), card, &item, &con, Some(&sky), vec2(0.3, -0.2), &f);
            });
            for (id, ds) in &out.textures_delta.set {
                for d in ds {
                    apply(&mut texs, *id, d);
                }
            }
            last = Some(out);
        }
        let out = last.expect("frame");
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        let rgba = raster(&prims, &texs, out.pixels_per_point, wpx, hpx);
        let file = out_dir.join(format!("collection_{n}_{}_{name}.png", tier.name().to_lowercase()));
        image::save_buffer(&file, &rgba, wpx as u32, hpx as u32, image::ColorType::Rgba8).expect("png");
        eprintln!("{} — {} bytes, stars: {} with the book's graph, {} with the card alone; {} links; title {}", file.display(), text.len(), con.stars.len(), alone.unwrap_or(0), con.links.len(), con.stars.get(con.title).map_or("", |s| s.word.as_str()));
    }
}

/// Renders desktop screenshots of the new Library window (Grid, List, Collection),
/// the top-left cover avatar + Book Menu (chapters TOC), and Single-Book reading mode.
/// `cargo test --release library_demo -- --ignored`
#[test]
#[ignore]
fn library_demo() {
    let _guard = UI_CHECK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let conv_dir = Path::new("../../convert_bench/out/rust/auto");
    let out_dir = &lang("../data/ui_check/demo");
    let base = &scratch("library_demo");
    app_base(base);
    let _ = std::fs::create_dir_all(out_dir);

    crate::PHONE_UI.store(false, std::sync::atomic::Ordering::Relaxed);
    let lib = data::Library::load_dir(conv_dir, crate::size::DEFAULT).expect("load_dir");
    crate::progress::init(&lib, conv_dir);

    // Seed a few collected cards into base/data/collection.json so Collection tab & book ★ badges shine
    let mut col = crate::collection::Collection::open(&base.join("data"));
    let ctx = egui::Context::default();
    let mut app = App::new(&ctx, lib, base, conv_dir);
    ctx.set_zoom_factor(1.0);

    // Mark some reading progress on a few books (including epub_slack & epub_meditations)
    // the places get fixed times, one second apart in this order (the clock's
    // seconds would tie or not from run to run, and «recent» sorting with them)
    for (k, (name, cards_seen)) in [("epub_meditations", 45usize), ("epub_slack", 62), ("epub_smith", 28), ("pdf_attention", 18), ("fb2_sakhalin", 35)].into_iter().enumerate() {
        if let Some(si) = app.lib.feed.sources.iter().position(|s| s.name == name) {
            let src_cards: Vec<(usize, usize)> = app.lib.feed.cards.iter().filter(|c| c.s == si).take(cards_seen).map(|c| (c.start, c.end)).collect();
            for &(a, b) in &src_cards {
                app.ann.add_seen(&app.lib, si, a, b);
            }
            if let Some(&(a, b)) = src_cards.last() {
                app.ann.set_place(&app.lib, si, a, b);
                app.ann.set_place_time(si, 1_700_000_000 + k as u64);
            }
            if let Some(h) = app.ann.hash(si).map(str::to_owned) {
                let title = app.lib.feed.sources[si].title.clone();
                let text = crate::store::text(&app.lib.feed.sources[si].text_file);
                for c in app.lib.feed.cards.iter().filter(|c| c.s == si).skip(5).take(2) {
                    if let Some(sl) = text.get(c.start..c.end) {
                        col.add(&h, &title, name, c.start, c.end, sl, crate::squeeze::lang(sl), 1700000000);
                    }
                }
            }
        }
    }
    // Reload collection module cleanly
    drop(col);

    // Put epub_meditations as the current card so the avatar & book menu show a real cover + real chapters!
    if let Some(si) = app.lib.feed.sources.iter().position(|s| s.name == "epub_meditations")
        && let Some(ci) = app.lib.feed.cards.iter().position(|c| c.s == si && !app.view.hidden[c.id] && c.pos >= 4)
    {
        app.seq = vec![(ci, crate::Via::Feed)];
        app.cur = 0;
    }

    let (wpx, hpx) = (1280usize, 800usize);
    let mut texs: HashMap<TextureId, Tex> = HashMap::new();
    let mut t0 = 0.0;

    let mut snap = |app: &mut App, fname: &str, frames: usize, sleep_ms: u64| {
        t0 += 10.0;
        let mut last = None;
        for f in 0..frames {
            if sleep_ms > 0 && f > 0 {
                std::thread::sleep(std::time::Duration::from_millis(sleep_ms));
            }
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(wpx as f32, hpx as f32))),
                time: Some(t0 + f as f64 * 0.2),
                ..Default::default()
            };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(1.0);
            let out = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                crate::set_dp(&ctx);
                app.art.poll(&ctx);
                app.each(&ctx, |m, cx| {
                    m.poll(cx);
                    crate::Flow::Pass
                });
                app.draw(ui);
            });
            for (id, ds) in &out.textures_delta.set {
                for d in ds {
                    apply(&mut texs, *id, d);
                }
            }
            last = Some(out);
        }
        let out = last.expect("frame");
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        let rgba = raster(&prims, &texs, out.pixels_per_point, wpx, hpx);
        let file = out_dir.join(fname);
        image::save_buffer(&file, &rgba, wpx as u32, hpx as u32, image::ColorType::Rgba8).expect("png");
        eprintln!("demo: {}", file.display());
    };

    // a module opens a Library section from inside its own call (the module list
    // is taken out of the app then: ids must still resolve)
    let ctx_c = ctx.clone();
    let mi = app.module_index("marks").expect("marks");
    app.one(&ctx_c, mi, |_, cx| cx.open_library("collection"));
    assert!(app.settings && matches!(app.page, Page::Library(i) if Some(i) == app.module_index("collection")), "open_library from a module");
    let open = app.one(&ctx_c, mi, |_, cx| cx.library_open()).flatten();
    assert_eq!(open, Some("collection"), "library_open from a module");
    app.settings = false;
    app.page = Page::Main;

    // 1. Library window — Books (Grid)
    app.settings = true;
    app.page = Page::Library(app.module_index("sources").expect("sources"));
    snap(&mut app, "01_library_grid.png", 10, 40);

    // 2. Library window — Books (List)
    let src_ix = app.module_index("sources").expect("sources");
    app.modules[src_ix].load(&serde_json::json!({ "view": "list", "sort": "recent", "asc": false }));
    snap(&mut app, "02_library_list.png", 4, 10);

    // 3. Library window — Collection
    app.page = Page::Library(app.module_index("collection").expect("collection"));
    snap(&mut app, "03_library_collection.png", 6, 20);

    // 4. Main feed — Top-left cover avatar + Book Menu (chapters TOC)
    app.settings = false;
    app.page = Page::Main;
    if let Some(si) = app.lib.feed.sources.iter().position(|s| s.name == "epub_meditations") {
        book(&mut app).menu = Some(si);
    }
    snap(&mut app, "04_avatar_book_menu.png", 6, 20);

    // 5. Single-book reading mode (vertical feed for one book)
    book(&mut app).menu = None;
    if let Some(si) = app.lib.feed.sources.iter().position(|s| s.name == "epub_slack") {
        app.emit(crate::modules::book::OPEN, serde_json::json!({ "source": si }));
        app.flush_events(&ctx);
    }
    snap(&mut app, "05_single_book_tab.png", 6, 20);

    // --- Phone layout (393x873 @ 2.0x for crisp fast demo PNGs, with Android ZOOM=0.78) ---
    app.close_tab(&ctx);
    crate::PHONE_UI.store(true, std::sync::atomic::Ordering::Relaxed);
    ctx.set_zoom_factor(ZOOM);
    let (pwdp, phdp, pdens) = (393.0_f32, 873.0_f32, 2.0_f32);
    let (pwpx, phpx) = ((pwdp * pdens) as usize, (phdp * pdens) as usize);
    let pppp = pdens * ZOOM;
    let mut psnap = |app: &mut App, fname: &str, frames: usize| {
        t0 += 10.0;
        let mut last = None;
        for f in 0..frames {
            let mut input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(pwpx as f32 / pppp, phpx as f32 / pppp))),
                time: Some(t0 + f as f64 * 0.2),
                ..Default::default()
            };
            input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(pdens);
            let out = ctx.run_ui(input, |ui| {
                let ctx = ui.ctx().clone();
                crate::set_dp(&ctx);
                app.art.poll(&ctx);
                app.each(&ctx, |m, cx| {
                    m.poll(cx);
                    crate::Flow::Pass
                });
                app.draw(ui);
            });
            for (id, ds) in &out.textures_delta.set {
                for d in ds {
                    apply(&mut texs, *id, d);
                }
            }
            last = Some(out);
        }
        let out = last.expect("frame");
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        let rgba = raster(&prims, &texs, out.pixels_per_point, pwpx, phpx);
        let file = out_dir.join(fname);
        image::save_buffer(&file, &rgba, pwpx as u32, phpx as u32, image::ColorType::Rgba8).expect("png");
        eprintln!("demo phone: {}", file.display());
    };

    app.modules[src_ix].load(&serde_json::json!({ "view": "grid", "sort": "recent", "asc": false }));
    app.settings = true;
    app.page = Page::Library(app.module_index("sources").expect("sources"));
    psnap(&mut app, "p01_library_grid.png", 6);

    app.modules[src_ix].load(&serde_json::json!({ "view": "list", "sort": "recent", "asc": false }));
    psnap(&mut app, "p02_library_list.png", 4);

    app.page = Page::Library(app.module_index("collection").expect("collection"));
    psnap(&mut app, "p03_library_collection.png", 6);

    app.page = Page::Library(app.module_index("marks").expect("marks"));
    psnap(&mut app, "p03b_library_marks.png", 4);
    app.page = Page::Library(app.module_index("ocr").expect("ocr"));
    psnap(&mut app, "p03c_library_ocr.png", 4);
    // the same with «•••» on: every option is still there
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("rb_lib_opts"), true));
    app.page = Page::Library(app.module_index("sources").expect("sources"));
    psnap(&mut app, "p03d_library_grid_opts.png", 4);
    app.page = Page::Library(app.module_index("collection").expect("collection"));
    psnap(&mut app, "p03e_library_collection_opts.png", 4);
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique("rb_lib_opts"), false));

    app.settings = false;
    app.page = Page::Main;
    if let Some(si) = app.lib.feed.sources.iter().position(|s| s.name == "epub_meditations") {
        book(&mut app).menu = Some(si);
    }
    psnap(&mut app, "p04_avatar_book_menu.png", 6);

    book(&mut app).menu = None;
    if let Some(si) = app.lib.feed.sources.iter().position(|s| s.name == "epub_slack") {
        app.emit(crate::modules::book::OPEN, serde_json::json!({ "source": si }));
        app.flush_events(&ctx);
    }
    psnap(&mut app, "p05_single_book_tab.png", 6);
}

/// The reveal of a just collected card, frame by frame (cardart::draw_at): one
/// Legendary piece of Plato, PNG frames into target/collection_check/reveal/
/// (`ffmpeg -framerate 30 -i %04d.png` makes the video).
/// `cargo test --release collection_reveal -- --ignored --nocapture`.
#[test]
#[ignore]
fn collection_reveal() {
    let _guard = UI_CHECK_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    use crate::collection::{Item, Tier};
    let tier = match std::env::var("RB_TIER").as_deref() {
        Ok("epic") => Tier::Epic,
        Ok("rare") => Tier::Rare,
        _ => Tier::Legendary,
    };
    let base = Path::new("..");
    let lib = Path::new("../target/collection_check");
    let out_dir = lib.join("reveal");
    let _ = std::fs::remove_dir_all(&out_dir);
    std::fs::create_dir_all(&out_dir).unwrap();
    let all = std::fs::read_to_string("../../convert_bench/out/rust/auto/epub_plato/text.md").expect("plato");
    let mut a = (all.len() as f64 * 0.31) as usize;
    while !all.is_char_boundary(a) {
        a += 1;
    }
    let a = all[a..].find("\n\n").map_or(a, |i| a + i + 2);
    let mut b = a + 650;
    while !all.is_char_boundary(b) {
        b += 1;
    }
    let b = all[b..].find(['.', '!', '?']).map_or(all.len(), |i| b + i + 1);
    let text = all[a..b].trim().to_string();
    let tmp = scratch("collection_reveal");
    let (inp, out) = (tmp.join("card.txt"), tmp.join("card.json"));
    std::fs::write(&inp, &text).unwrap();
    let (dict, stop, bg) = (base.join("data/dict"), lib.join("stop.txt"), lib.join("books/epub_plato.graph"));
    crate::modules::topic::run(base, &[Path::new("card"), &dict, &stop, &inp, &out, &bg]).expect("rb_topic card");
    let graph: crate::constel::Graph = serde_json::from_slice(&std::fs::read(&out).unwrap()).unwrap();
    let seed = crate::constel::seed_of(blake3::hash(text.as_bytes()).as_bytes());
    let con = crate::constel::build(&graph, &text, seed);
    let mut item = Item { id: 1, source: "plato".into(), title: "Plato · Gorgias".into(), name: "epub_plato".into(), start: a, end: b, tier, quote: (0, 0), text: text.clone(), lang: "en".into(), created: 0, graph: Some(graph) };
    item.quote = crate::collection::default_quote(&text);
    let ctx = egui::Context::default();
    let fam = crate::fonts::setup(&ctx);
    let f = crate::cardart::Fonts { serif: fam.serif.clone(), sans: fam.sans.clone() };
    let (wpt, hpt, ppp) = (400.0f32, 560.0f32, 1.5f32);
    let (wpx, hpx) = ((wpt * ppp) as usize, (hpt * ppp) as usize);
    let card = Rect::from_min_size(pos2(0.0, 0.0), vec2(wpt, hpt));
    let art = crate::cardart::art_rect(card, tier);
    let spec = crate::sky::Spec { w: (art.width() * ppp) as u32, h: (art.height() * ppp) as u32, tier, seed, book: crate::constel::seed_of(blake3::hash(b"epub_plato").as_bytes()), bytes: text.len(), ratio: crate::sky::ratio(&text) };
    let layers = crate::sky::make(&spec);
    let margin_px = (layers[0].img.width() - spec.w) as f32 / 2.0;
    let rv = crate::cardart::Reveal::new(&con);
    let fps = 30.0;
    let n = ((rv.len() + 1.0) * fps) as usize;
    let mut texs: HashMap<TextureId, Tex> = HashMap::new();
    let mut handles = Vec::new();
    for k in 0..n {
        let t = k as f32 / fps;
        let mut input = egui::RawInput { screen_rect: Some(card), time: Some(t as f64), ..Default::default() };
        input.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(ppp);
        let out = ctx.run_ui(input, |ui| {
            if handles.is_empty() {
                for l in &layers {
                    let img = egui::ColorImage::from_rgba_unmultiplied([l.img.width() as usize, l.img.height() as usize], l.img.as_raw());
                    handles.push((l.kind, ui.ctx().load_texture(l.kind.name(), img, egui::TextureOptions::LINEAR)));
                }
            }
            let sky = crate::cardart::Sky { layers: handles.clone(), margin_px };
            crate::cardart::draw_at(ui.painter(), card, &item, &con, Some(&sky), egui::Vec2::ZERO, &f, Some((&rv, t)));
        });
        for (id, ds) in &out.textures_delta.set {
            for d in ds {
                apply(&mut texs, *id, d);
            }
        }
        let prims = ctx.tessellate(out.shapes, out.pixels_per_point);
        let rgba = raster(&prims, &texs, out.pixels_per_point, wpx, hpx);
        image::save_buffer(out_dir.join(format!("{k:04}.png")), &rgba, wpx as u32, hpx as u32, image::ColorType::Rgba8).expect("png");
    }
    let cues: Vec<serde_json::Value> = rv.cues().iter().map(|(k, t)| serde_json::json!([k, t])).collect();
    std::fs::write(out_dir.join("cues.json"), serde_json::json!({"tier": tier.name(), "len": rv.len(), "cues": cues}).to_string()).unwrap();
    eprintln!("{n} frames ({:.1} s) in {}; {} stars, title {}", rv.len() + 1.0, out_dir.display(), con.stars.len(), con.stars.get(con.title).map_or("", |s| s.word.as_str()));
}
