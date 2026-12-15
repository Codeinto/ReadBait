//! The word popup: a tap on a word shows its meaning next to it.
//!
//! The dictionary first (data/dict/*.bin, built by rb-dict: microseconds); a word it
//! does not have is looked up in the texts (define.rs, in a thread). The popup fades
//! in rising a few pixels from the word, and out when a press lands anywhere else,
//! the wheel turns, Esc / Back is pressed or the card changes.

use crate::tr;
use crate::core_ui::{Bind, Cx, Event, Flow, Input, Module, Trigger};
use crate::{ACC, FG, MUTE, define, dict, fonts};
use eframe::egui::{self, Color32, CornerRadius, Id, Key, Rect, Stroke, pos2, vec2};
use std::path::Path;

const POP_IN: f32 = 0.16; // popup: fade + rise from the word
const POP_OUT: f32 = 0.1;

/// Dictionaries, loaded once in the background at start (data/dict/*.bin, built by rb-dict).
static DICTS: std::sync::OnceLock<(Option<dict::Dict>, Option<dict::Dict>)> = std::sync::OnceLock::new();

fn dicts(base: &Path) -> &'static (Option<dict::Dict>, Option<dict::Dict>) {
    DICTS.get_or_init(|| {
        let d = base.join("data/dict");
        (dict::Dict::load(&d.join("ru.bin"), true), dict::Dict::load(&d.join("en.bin"), false))
    })
}

/// The popup of one tapped word.
struct Pop {
    word: String,
    at: Rect,  // the tapped word on screen
    ix: usize, // card it was opened on
    t0: f64,   // opened at (animation)
    entry: Option<dict::Entry>,     // found in the dictionary
    src: &'static str,              // dictionary name
    lookup: Option<define::Lookup>, // not in the dictionary: searching the texts
    ans: Option<define::Answer>,
}

pub(crate) struct Word {
    open: Option<Pop>,
    out: Option<(Pop, f64)>, // closing: fades out
    rect: Rect,              // the open popup on screen (last frame)
    loading: bool,           // the dictionaries are being loaded
}

impl Default for Word {
    fn default() -> Self {
        Word { open: None, out: None, rect: Rect::NOTHING, loading: false }
    }
}

impl Word {
    fn close(&mut self, now: f64) {
        if let Some(d) = self.open.take() {
            self.out = Some((d, now));
        }
        self.rect = Rect::NOTHING;
    }

    /// The popup next to the tapped word: below it, or above when it does not fit.
    fn draw(&mut self, ctx: &egui::Context, full: Rect, now: f64, fam: &fonts::Fam) {
        if let Some((_, t)) = &self.out
            && (now - t) as f32 >= POP_OUT
        {
            self.out = None;
        }
        let (d, alpha, open) = match (&self.open, &self.out) {
            (Some(d), _) => (d, (((now - d.t0) as f32) / POP_IN).min(1.0), true),
            (None, Some((d, t))) => (d, 1.0 - ((now - t) as f32) / POP_OUT, false),
            _ => return,
        };
        let e = 1.0 - (1.0 - alpha).powi(3); // ease-out
        if alpha < 1.0 {
            ctx.request_repaint();
        }
        let w = 460.0_f32.min(full.width() - 24.0);
        let h = self.rect.height().max(if open { 0.0 } else { 0.0 });
        let below = d.at.bottom() + 10.0;
        let fits_below = h == 0.0 || below + h < full.bottom() - 12.0;
        let y = if fits_below { below } else { (d.at.top() - 10.0 - h).max(full.top() + 8.0) };
        let x = d.at.left().clamp(full.left() + 12.0, full.right() - 12.0 - w);
        let rise = (1.0 - e) * if fits_below { -6.0 } else { 6.0 };
        let pos = pos2(x, y + rise);

        // the word itself gets a soft highlight
        let lp = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("rb_def_word")));
        lp.rect_filled(d.at.expand2(vec2(3.0, 1.0)), 4.0, ACC.gamma_multiply(0.22 * e));

        let (serif, sans, bold) = (fam.serif.clone(), fam.sans.clone(), fam.sans_bold.clone());
        let label = |ui: &mut egui::Ui, t: &str| {
            ui.add_space(6.0);
            ui.label(egui::RichText::new(t).size(12.0).family(sans.clone()).color(MUTE));
            ui.add_space(1.0);
        };
        let body = |ui: &mut egui::Ui, t: &str| {
            ui.add(egui::Label::new(egui::RichText::new(t).size(16.5).family(serif.clone()).color(FG)).wrap());
        };
        let area = egui::Area::new(Id::unique("rb_def"))
            .order(egui::Order::Foreground)
            .fixed_pos(pos)
            .interactable(open)
            .show(ctx, |ui| {
                ui.multiply_opacity(e);
                egui::Frame::new()
                    .fill(Color32::from_rgb(0x1b, 0x23, 0x20))
                    .stroke(Stroke::new(1.0, ACC.gamma_multiply(0.35)))
                    .corner_radius(CornerRadius::same(10))
                    .shadow(egui::epaint::Shadow { offset: [0, 6], blur: 18, spread: 0, color: Color32::from_black_alpha(110) })
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_max_width(w - 32.0);
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.horizontal(|ui| {
                            ui.label(egui::RichText::new(&d.word).size(18.0).family(bold.clone()).color(ACC));
                            if let Some(en) = &d.entry
                                && dict::norm(&en.word) != dict::norm(&d.word)
                            {
                                ui.label(egui::RichText::new(format!("› {}", en.word)).size(14.0).family(sans.clone()).color(MUTE));
                            }
                        });
                        if let Some(en) = &d.entry {
                            let senses: Vec<&str> = en.def.lines().collect();
                            for (k, sn) in senses.iter().enumerate() {
                                let t = if senses.len() > 1 { format!("{}. {sn}", k + 1) } else { (*sn).to_owned() };
                                body(ui, &t);
                            }
                            label(ui, d.src);
                            return;
                        }
                        match &d.ans {
                            None => label(ui, tr("в словаре нет · ищу в текстах…", "not in the dictionary · searching the texts…")),
                            Some(a) => {
                                if let Some(f) = &a.def {
                                    label(ui, if f.before { tr("В словаре нет · у автора", "Not in the dictionary · from the author") } else { tr("В словаре нет · у автора, дальше по тексту", "Not in the dictionary · from the author, further on") });
                                    body(ui, &f.text);
                                }
                                if let Some(f) = &a.first {
                                    label(ui, if f.before { tr("В словаре нет · впервые в тексте", "Not in the dictionary · first in the text") } else { tr("В словаре нет · дальше в тексте", "Not in the dictionary · further in the text") });
                                    body(ui, &f.text);
                                }
                                for o in &a.others {
                                    label(ui, &trf!("Ещё в библиотеке · {}", "Also in the library · {}", o.title));
                                    body(ui, &o.text);
                                }
                                if a.def.is_none() && a.first.is_none() && a.others.is_empty() {
                                    label(ui, tr("Нет ни в словаре, ни в текстах", "Neither in the dictionary nor in the texts"));
                                }
                            }
                        }
                    });
            });
        if open {
            self.rect = area.response.rect;
        }
    }
}

/// Its place among the modules (lower is asked first; see modules/mod.rs).
pub(crate) const ORDER: u32 = 10;

pub(crate) fn new() -> Box<dyn crate::core_ui::Module> {
    Box::new(Word::default())
}

impl Module for Word {
    fn id(&self) -> &'static str {
        "word"
    }

    fn any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn event(&mut self, cx: &mut Cx, e: &Event) -> Flow {
        match e {
            Event::Library { .. } if !self.loading => {
                self.loading = true;
                let b = cx.base().to_path_buf();
                std::thread::spawn(move || {
                    dicts(&b);
                });
            }
            _ => {}
        }
        Flow::Pass
    }

    fn bindings(&self) -> Vec<Bind> {
        vec![Bind { action: "word.define", input: Input::WordTap }]
    }

    /// A tap on a word: its meaning.
    fn action(&mut self, cx: &mut Cx, _action: &str, t: &Trigger) -> Flow {
        let Trigger::Word { word, at, ix } = t else { return Flow::Pass };
        let ru = word.chars().any(|c| matches!(c, 'а'..='я' | 'А'..='Я' | 'ё' | 'Ё'));
        let (dru, den) = dicts(cx.base());
        let entry = if ru { dru.as_ref() } else { den.as_ref() }.and_then(|d| d.lookup(word));
        let lookup = entry.is_none().then(|| {
            let f = &cx.lib().feed;
            let sources = f.sources.iter().map(|s| (s.title.clone(), s.text_file.clone())).collect();
            let c = &f.cards[*ix];
            define::start(word, sources, c.s, (c.start, c.end))
        });
        cx.log("define", word);
        self.out = None;
        let src = if ru { tr("Викисловарь", "Wiktionary") } else { "WordNet" };
        self.open = Some(Pop { word: word.clone(), at: *at, ix: *ix, t0: cx.now, entry, src, lookup, ans: None });
        Flow::Eat
    }

    /// Any press outside the popup closes it, and the wheel.
    fn pointer(&mut self, cx: &mut Cx) -> Flow {
        let (pressed, at) = cx.ctx.input(|i| (i.pointer.primary_pressed(), i.pointer.interact_pos()));
        let wheel = cx.ctx.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::MouseWheel { .. })));
        if (pressed && at.is_some_and(|q| !self.rect.contains(q))) || wheel {
            self.close(cx.now);
        }
        Flow::Pass
    }

    fn keys(&mut self, cx: &mut Cx, feed: bool) {
        if feed && self.open.is_some() && (cx.key(Key::Escape) || cx.key(Key::BrowserBack)) {
            self.close(cx.now);
        }
    }

    fn overlay(&mut self, cx: &mut Cx) {
        // another card: the popup was for the last one
        if self.open.as_ref().is_some_and(|d| Some(d.ix) != cx.cur()) {
            self.close(cx.now);
        }
        if let Some(d) = &mut self.open
            && let Some(l) = &d.lookup
        {
            match l.poll() {
                Some(a) => {
                    d.ans = Some(a);
                    d.lookup = None;
                }
                None => cx.ctx.request_repaint_after(std::time::Duration::from_millis(30)),
            }
        }
        let (full, now) = (cx.full(), cx.now);
        self.draw(&cx.ctx, full, now, cx.fam());
        if self.rect != Rect::NOTHING {
            cx.claim(self.rect);
        }
    }
}
