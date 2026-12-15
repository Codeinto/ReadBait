//! Compression by a double tap / double click on the text: the card's text loses
//! what it can do without (squeeze.rs does the work). Each pass can be taken back:
//! a right-button double click, or ↶ left of ⚙ (the touch screen has no right
//! button), one pass at a time. (A long press is the collection's: buying the card.)
//!
//! The worker starts with the double tap and gets the card's paragraphs at once;
//! the ring spins until its answer comes, and the removed words fade out (md.rs's
//! animation, backwards for an undo).

use crate::tr;
use crate::core_ui::{Bind, CardAnim, Cx, Event, Flow, Input, Module, TopButton, Trigger};
use crate::{ACC, Icon, hold_ring, md, squeeze};
use eframe::egui::{self, Id, Pos2, pos2};
use std::collections::HashMap;
use std::ops::Range;

/// A press being worked on: its worker, and once the ring closed what it was sent.
struct Pending {
    t0: f64,
    at: Pos2,
    ix: usize,
    md: String,
    job: Result<squeeze::Job, String>,
    plan: Option<squeeze::Plan>,
}

/// A compression step being animated on card `ix`.
struct Anim {
    ix: usize,
    old: String,
    drops: Vec<Range<usize>>,
    t0: f64,
    back: bool, // undo: the same animation played backwards
}

#[derive(Default)]
pub(crate) struct Compress {
    pending: Option<Pending>,
    squeezed: HashMap<usize, String>, // compressed text of a card (after all its passes)
    passes: HashMap<usize, Vec<(String, Vec<Range<usize>>)>>, // per card: text before each pass and what it removed
    anim: Option<Anim>,
}

impl Compress {
    /// One pass back, its words fading in.
    fn unsqueeze(&mut self, cx: &mut Cx, ix: usize, at: Pos2) {
        let Some((old, drops)) = self.passes.get_mut(&ix).and_then(Vec::pop) else {
            return cx.toast(tr("Это исходный текст", "This is the original text"));
        };
        if self.passes.get(&ix).is_some_and(Vec::is_empty) {
            self.passes.remove(&ix);
            self.squeezed.remove(&ix);
        } else {
            self.squeezed.insert(ix, old.clone());
        }
        self.anim = Some(Anim { ix, old, drops, t0: cx.now, back: true });
        crate::haptics::thud();
        cx.ring_done(at);
    }

    /// The ring closed: the paragraphs go to the worker.
    fn send(&mut self, cx: &mut Cx) {
        let Some(p) = &mut self.pending else { return };
        let plan = squeeze::plan(&p.md);
        let sent = if plan.paras.is_empty() {
            Err(tr("тут нечего сжимать", "nothing to compress here").to_owned())
        } else {
            p.job.as_mut().map_err(|e| e.clone()).and_then(|j| j.send(&plan.paras))
        };
        p.plan = Some(plan);
        if let Err(e) = sent {
            self.pending = None;
            cx.toast(trf!("Сжатие: {e}", "Compression: {e}"));
        }
    }
}

/// Its place among the modules (lower is asked first; see modules/mod.rs).
pub(crate) const ORDER: u32 = 70;

pub(crate) fn new() -> Box<dyn crate::core_ui::Module> {
    Box::new(Compress::default())
}

impl Module for Compress {
    fn id(&self) -> &'static str {
        "compress"
    }

    fn any(&mut self) -> &mut dyn std::any::Any {
        self
    }

    fn event(&mut self, _cx: &mut Cx, e: &Event) -> Flow {
        if let Event::Library { .. } = e {
            // card indexes change with the re-cut
            *self = Compress::default();
        }
        Flow::Pass
    }

    /// A double tap compresses the card one pass more; the right button: one pass back.
    fn bindings(&self) -> Vec<Bind> {
        vec![
            Bind { action: "compress.squeeze", input: Input::DoubleTap { right: false } },
            Bind { action: "compress.unsqueeze", input: Input::DoubleTap { right: true } },
        ]
    }

    fn action(&mut self, cx: &mut Cx, action: &str, t: &Trigger) -> Flow {
        let (at, ix) = match *t {
            Trigger::DoubleTap { at, ix } | Trigger::Hold { at, ix } => (at, ix),
            Trigger::Key => match cx.cur() {
                Some(ix) => (cx.full().center(), ix),
                None => return Flow::Pass,
            },
            _ => return Flow::Pass,
        };
        if action == "compress.unsqueeze" {
            self.unsqueeze(cx, ix, at);
            return Flow::Eat;
        }
        if self.pending.is_some() {
            return Flow::Eat; // still waiting for the last one: not another
        }
        let md = match self.squeezed.get(&ix) {
            Some(s) => s.clone(),
            None => cx.body(ix).0.clone(),
        };
        crate::crash::phase("squeeze: start");
        let job = squeeze::Job::start(cx.base(), squeeze::lang(&md));
        self.pending = Some(Pending { t0: cx.now, at, ix, md, job, plan: None });
        self.send(cx);
        Flow::Eat
    }

    /// The worker's answer: the card shows the shorter text.
    fn poll(&mut self, cx: &mut Cx) {
        let Some(res) = self.pending.as_ref().filter(|p| p.plan.is_some()).and_then(|p| p.job.as_ref().ok()?.poll()) else { return };
        let p = self.pending.take().expect("pending");
        match res {
            Ok(drops) => {
                let md_drops = p.plan.as_ref().map(|pl| pl.md_drops(&drops)).unwrap_or_default();
                if md_drops.is_empty() {
                    return cx.toast(tr("Сильнее не сжать", "Cannot compress further"));
                }
                let new = squeeze::apply(&p.md, &md_drops);
                self.squeezed.insert(p.ix, new);
                cx.clear_sel();
                self.passes.entry(p.ix).or_default().push((p.md.clone(), md_drops.clone()));
                self.anim = Some(Anim { ix: p.ix, old: p.md, drops: md_drops, t0: cx.now, back: false });
                crate::haptics::thud(); // the removed text starts to go
                cx.ring_done(p.at);
            }
            Err(e) => cx.toast(trf!("Сжатие: {e}", "Compression: {e}")),
        }
    }

    fn card_text(&self, ix: usize) -> Option<&str> {
        self.squeezed.get(&ix).map(String::as_str)
    }

    fn card_anim(&self, ix: usize, now: f64) -> Option<CardAnim> {
        let a = self.anim.as_ref().filter(|a| a.ix == ix && ((now - a.t0) as f32) < md::ANIM)?;
        let t = (now - a.t0) as f32;
        Some(CardAnim { old: a.old.clone(), drops: a.drops.clone(), t: if a.back { md::ANIM - t } else { t } })
    }

    /// ↶ while the card is compressed (not during a press).
    fn top_buttons(&mut self, cx: &mut Cx, out: &mut Vec<TopButton>) {
        let Some(n) = cx.cur().and_then(|ix| self.passes.get(&ix)).map(Vec::len) else { return };
        if cx.pressing() || self.pending.is_some() {
            return;
        }
        let text = if n > 1 { n.to_string() } else { String::new() };
        out.push(TopButton { id: "unsqueeze", icon: Icon::Undo, text, color: ACC, tip: tr("Вернуть сжатое (по шагу)", "Bring back the compressed text (step by step)") });
    }

    fn top_clicked(&mut self, cx: &mut Cx, _id: &'static str, resp: &egui::Response) {
        if resp.clicked()
            && let Some(ix) = cx.cur()
        {
            self.unsqueeze(cx, ix, pos2(resp.rect.left() + 36.0, resp.rect.center().y));
        }
    }

    fn overlay(&mut self, cx: &mut Cx) {
        if let Some(a) = &self.anim {
            if ((cx.now - a.t0) as f32) < md::ANIM {
                cx.ctx.request_repaint();
            } else {
                self.anim = None;
            }
        }
        // the ring spins while the worker works
        if let Some(p) = self.pending.as_ref().filter(|p| p.plan.is_some()) {
            let lp = cx.ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, Id::unique("hold-ring")));
            let show = ((cx.now - p.t0 - 0.1) / 0.12).clamp(0.0, 1.0) as f32;
            hold_ring(&lp, p.at, show, (cx.now * 6.0) as f32, std::f32::consts::TAU * 0.3);
            cx.ctx.request_repaint();
        }
    }
}
