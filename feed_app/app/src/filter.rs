//! Filter stage: hides cards by label before the order mods see them.
//!
//! Labels come with every card of `feed.json` (bit k of `t` = `labels[k]`,
//! set by cards_proto at cutting, so a re-cut brings its own labels). The
//! filter keeps the cards with none of the hidden labels; order mods get only
//! those, and the chain (← →) steps over hidden cards. Nothing is deleted:
//! turning a label off brings its cards back.
//!
//! Junk strictness: besides the `junk` label, the top `junk_pct` % of cards by
//! junk score (`jn`, cards_proto `junk::noise`: little plain-word text,
//! repetitive) are hidden with it. 0 % = the label alone.
//!
//! Settings: `"filter": {"junk": true, "toc": false, ..., "junk_pct": 2.0}` in
//! settings.json; a missing field or label takes the default below.

use crate::data::Library;
use eframe::egui;
use crate::mods::{self, OrderMod};
use std::path::Path;

pub struct Label {
    pub key: &'static str,  // label name in feed.json and settings.json
    pub name: (&'static str, &'static str), // checkbox text (Russian, English)
    pub hint: (&'static str, &'static str), // tooltip
    pub hide: bool,         // hidden by default
}

impl Label {
    pub fn name(&self) -> &'static str {
        crate::tr(self.name.0, self.name.1)
    }
    pub fn hint(&self) -> &'static str {
        crate::tr(self.hint.0, self.hint.1)
    }
}

/// Labels the filter knows. New label: one line here (and in cards_proto feed_data).
pub const LABELS: &[Label] = &[
    Label { key: "junk", name: ("Мусор", "Junk"), hint: ("заполнители, повторы, почти пустые куски", "placeholders, repeats, nearly empty pieces"), hide: true },
    Label { key: "toc", name: ("Оглавления", "Tables of contents"), hint: ("строки с отточиями, списки глав (перенесены в меню книги)", "dotted lines, chapter lists (moved to the book's menu)"), hide: true },
    Label { key: "image_page", name: ("Страницы-картинки", "Picture pages"), hint: ("картинка почти без текста", "a picture with almost no text"), hide: false },
    Label { key: "menu", name: ("Меню", "Menus"), hint: ("меню сайта, хлебные крошки, списки ссылок", "site menus, breadcrumbs, link lists"), hide: true },
];

/// Strictness slider range, % of all cards.
pub const PCT_MAX: f32 = 10.0;

#[derive(Clone, PartialEq)]
pub struct Filter {
    pub hide: Vec<bool>, // per LABELS
    pub junk_pct: f32,   // also hide this % of cards with the highest junk score
}

impl Filter {
    pub fn from_settings(v: &serde_json::Value) -> Self {
        let f = v.get("filter");
        Self {
            hide: LABELS.iter().map(|l| f.and_then(|f| f.get(l.key)).and_then(|x| x.as_bool()).unwrap_or(l.hide)).collect(),
            junk_pct: f.and_then(|f| f.get("junk_pct")).and_then(|x| x.as_f64()).map_or(0.0, |x| (x as f32).clamp(0.0, PCT_MAX)),
        }
    }

    pub fn to_json(&self) -> serde_json::Value {
        let mut m: serde_json::Map<_, _> = LABELS.iter().zip(&self.hide).map(|(l, &h)| (l.key.to_string(), h.into())).collect();
        m.insert("junk_pct".into(), self.junk_pct.into());
        m.into()
    }

    fn junk_on(&self) -> bool {
        LABELS.iter().zip(&self.hide).any(|(l, &h)| l.key == "junk" && h)
    }

    /// Bit of each LABELS entry in this feed's `t` (0 if the feed lacks the label).
    fn bits(lib: &Library) -> Vec<u32> {
        LABELS.iter().map(|l| lib.feed.labels.iter().position(|k| k == l.key).map_or(0, |k| 1 << k)).collect()
    }

    pub fn view(&self, lib: &Library) -> View {
        let bits = Self::bits(lib);
        let mask = bits.iter().zip(&self.hide).filter(|(_, h)| **h).fold(0, |m, (b, _)| m | b);
        let cards = &lib.feed.cards;
        // junk score ranking: rank[r] = card, pos[card] = r
        // cards with images stay out of it: a picture with a short caption scores as
        // "almost empty" text, yet it is content (it hid a third of the image cards)
        let img = lib.image_cards();
        let mut rank: Vec<usize> = (0..cards.len()).filter(|&i| cards[i].jn > 0.0 && !img[i]).collect();
        rank.sort_by(|&a, &b| cards[b].jn.total_cmp(&cards[a].jn));
        let mut pos = vec![usize::MAX; cards.len()];
        for (r, &i) in rank.iter().enumerate() {
            pos[i] = r;
        }
        let junk_bit = LABELS.iter().zip(&bits).find(|(l, _)| l.key == "junk").map_or(0, |(_, &b)| b);
        let mut v = View { ix: Vec::new(), hidden: Vec::new(), counts: Vec::new(), rank, pos, junk_bit, other_mask: mask & !junk_bit };
        let k = if self.junk_on() { v.k(self.junk_pct) } else { 0 };
        v.hidden = cards.iter().enumerate().map(|(i, c)| c.t & mask != 0 || v.pos[i] < k).collect();
        v.ix = (0..cards.len()).filter(|&i| !v.hidden[i]).collect();
        v.counts = bits.iter().map(|&b| cards.iter().filter(|c| b != 0 && c.t & b != 0).count()).collect();
        v
    }
}

/// Names (checkbox texts) of the labels in a card's `t`; unknown labels by key.
pub fn names(lib: &Library, t: u32) -> Vec<&str> {
    lib.feed
        .labels
        .iter()
        .enumerate()
        .filter(|(k, _)| t >> k & 1 == 1)
        .map(|(_, key)| LABELS.iter().find(|l| l.key == key).map_or(key.as_str(), |l| l.name()))
        .collect()
}

/// What the filter lets through, for one library.
pub struct View {
    pub ix: Vec<usize>,      // visible cards (library indices, feed order)
    pub hidden: Vec<bool>,   // per library card
    pub counts: Vec<usize>,  // cards carrying each LABELS entry
    rank: Vec<usize>,        // cards by junk score, highest first
    pos: Vec<usize>,         // place of each card in `rank` (MAX: no score)
    junk_bit: u32,
    other_mask: u32,         // hidden labels other than junk
}

impl View {
    /// Order mods run on the visible cards only; their orders come back as library indices.
    pub fn load_mods(&self, dir: &Path, lib: &Library, seed: u32) -> Vec<OrderMod> {
        let all = lib.mod_cards();
        let cards: Vec<rb_mod::Card> = self.ix.iter().map(|&i| all[i]).collect();
        let mut feats = lib.mod_features().select(&self.ix);
        let mut ms = mods::load_all(dir, &cards, &mut feats, seed);
        for m in &mut ms {
            if let Some(o) = &mut m.order {
                o.iter_mut().for_each(|i| *i = self.ix[*i]);
            }
        }
        ms
    }

    /// Next (`fwd`) or previous visible card of the same text.
    pub fn step(&self, lib: &Library, ix: usize, fwd: bool) -> Option<usize> {
        let mut i = ix;
        loop {
            let c = &lib.feed.cards[i];
            i = if fwd { c.nx } else { c.pv }?;
            if !self.hidden[i] {
                return Some(i);
            }
        }
    }

    pub fn shown(&self) -> usize {
        self.ix.len()
    }

    /// Number of top-score cards that `pct` % of the feed means.
    fn k(&self, pct: f32) -> usize {
        ((pct as f64 / 100.0 * self.pos.len() as f64).round() as usize).min(self.rank.len())
    }

    /// Cards hidden as junk at strictness `pct`: the label plus the score top.
    pub fn junk_count(&self, lib: &Library, pct: f32) -> usize {
        let k = self.k(pct);
        lib.feed.cards.iter().enumerate().filter(|(i, c)| c.t & self.junk_bit != 0 || self.pos[*i] < k).count()
    }

    /// All hidden cards if junk strictness were `pct` (labels as applied).
    fn hidden_at(&self, lib: &Library, junk_on: bool, pct: f32) -> usize {
        let k = if junk_on { self.k(pct) } else { 0 };
        let m = self.other_mask | if junk_on { self.junk_bit } else { 0 };
        lib.feed.cards.iter().enumerate().filter(|(i, c)| c.t & m != 0 || self.pos[*i] < k).count()
    }

    /// Junk score of the card at the strictness edge (the last one hidden).
    pub fn edge_score(&self, lib: &Library, pct: f32) -> Option<f32> {
        let k = self.k(pct);
        (k > 0).then(|| lib.feed.cards[self.rank[k - 1]].jn)
    }
}

/// The «Фильтр» subpage of ⚙: a toggle row per label with its card count and
/// short hint, plus the junk strictness slider when «Мусор» is enabled.
/// Returns the filter to apply (a toggle click or slider release).
pub fn settings_ui(ui: &mut egui::Ui, lib: &Library, cur: &Filter, view: &View, sans: &egui::FontFamily) -> Option<Filter> {
    let mut f = cur.clone();
    let slider_id = egui::Id::unique("filter-junk-pct");
    // strictness: the slider shows its own value while dragged, the applied one otherwise
    let mut pct = ui.data(|d| d.get_temp::<f32>(slider_id)).unwrap_or(cur.junk_pct);
    let mut junk_on = false;

    crate::section_card(ui, |ui| {
        for (k, l) in LABELS.iter().enumerate() {
            if k > 0 {
                crate::hairline(ui);
            }
            let n = if l.key == "junk" && f.hide[k] { view.junk_count(lib, pct) } else { view.counts[k] };
            let badge = crate::fmt_num(n);
            crate::toggle_row(ui, sans, l.name(), &mut f.hide[k], Some(l.hint()), Some(&badge));
            if l.key != "junk" {
                continue;
            }
            junk_on = f.hide[k];
            if !junk_on {
                continue;
            }
            ui.add_space(crate::k(2.0));
            ui.horizontal(|ui| {
                ui.add_space(crate::k(10.0));
                ui.label(egui::RichText::new(crate::tr("Строгость", "Strictness")).size(crate::fs(12.0)).color(crate::MUTE));
            });
            ui.horizontal(|ui| {
                ui.add_space(crate::k(10.0));
                crate::slider_height(ui);
                ui.spacing_mut().slider_width = if crate::phone_ui() {
                    (ui.available_width() - crate::k(110.0)).max(crate::k(100.0))
                } else {
                    (ui.available_width() - 90.0).max(140.0)
                };
                let r = ui
                    .add(egui::Slider::new(&mut pct, 0.0..=PCT_MAX).step_by(0.25).suffix(" %"))
                    .on_hover_text(crate::tr("Скрывать ещё и эту долю карточек с самой высокой оценкой мусорности: таблицы чисел, указатели, перечни функций, страницы из картинок. 0 % — только явный мусор.", "Also hide this share of the cards with the highest junk score: number tables, indexes, function lists, picture pages. 0 % — only obvious junk."));
                if r.dragged() {
                    ui.data_mut(|d| d.insert_temp(slider_id, pct));
                } else {
                    ui.data_mut(|d| d.remove::<f32>(slider_id));
                }
                if r.drag_stopped() || (r.changed() && !r.dragged()) {
                    f.junk_pct = pct;
                }
            });
            if let Some(e) = view.edge_score(lib, pct) {
                ui.horizontal(|ui| {
                    ui.add_space(crate::k(10.0));
                    let t = trf!("по оценке мусорности ≥ {e:.2}, плюс явный мусор", "junk score ≥ {e:.2}, plus obvious junk");
                    ui.vertical(|ui| ui.label(egui::RichText::new(t).font(egui::FontId::new(crate::fs(11.8), sans.clone())).color(crate::MUTE)));
                });
            }
            ui.add_space(crate::k(4.0));
        }
    });

    ui.add_space(crate::k(6.0));
    let total = lib.feed.cards.len();
    // live while the slider moves; after a toggle click the view is rebuilt next frame
    let hidden = if f.hide == cur.hide { view.hidden_at(lib, junk_on, pct) } else { total - view.shown() };
    ui.label(
        egui::RichText::new(trf!(
            "В ленте {} из {} · скрыто {}",
            "{} of {} in the feed · {} hidden",
            crate::fmt_num(total - hidden),
            crate::fmt_num(total),
            crate::fmt_num(hidden),
        ))
        .font(egui::FontId::new(crate::fs(12.0), sans.clone()))
        .color(crate::MUTE),
    );
    (f != *cur).then_some(f)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Counts on the real default feed (skipped when it is not built).
    #[test]
    fn default_feed() {
        let Ok(lib) = Library::load(Path::new("../../cards_proto/out/feed.json")) else { return };
        let def = Filter::from_settings(&serde_json::json!({ "order": "sequential" })); // old settings.json
        let off = Filter { hide: vec![false; LABELS.len()], junk_pct: 0.0 };
        let all = Filter { hide: vec![true; LABELS.len()], junk_pct: 0.0 };
        let (d, o, a) = (def.view(&lib), off.view(&lib), all.view(&lib));
        eprintln!("cards {}, default {}, none {}, all {}, counts {:?}", lib.feed.cards.len(), d.shown(), o.shown(), a.shown(), d.counts);
        assert_eq!(o.shown(), lib.feed.cards.len());
        // default: junk and menu hidden (they do not overlap in this feed)
        let m: u32 = Filter::bits(&lib).iter().zip(LABELS).filter(|(_, l)| l.hide).map(|(b, _)| b).sum();
        let jm = lib.feed.cards.iter().filter(|c| c.t & m != 0).count();
        assert_eq!(d.shown() + jm, o.shown());
        // chain never lands on a hidden card
        for &i in &a.ix {
            for fwd in [true, false] {
                assert!(a.step(&lib, i, fwd).is_none_or(|j| !a.hidden[j]));
            }
        }
        assert!(Filter::from_settings(&serde_json::json!({ "filter": def.to_json() })) == def);
        // strictness: the view and the live counts agree; more % hides more
        let mut prev = d.shown();
        for pct in [1.0, 3.0, 5.0, 10.0] {
            let f = Filter { junk_pct: pct, ..def.clone() };
            let v = f.view(&lib);
            assert_eq!(lib.feed.cards.len() - v.shown(), d.hidden_at(&lib, true, pct));
            assert!(v.shown() < prev);
            prev = v.shown();
            eprintln!("strictness {pct}%: feed {}, junk {}, edge score {:?}", v.shown(), d.junk_count(&lib, pct), d.edge_score(&lib, pct));
        }
    }
}
