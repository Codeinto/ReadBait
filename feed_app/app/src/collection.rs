//! The collection: cards bought with the bytes read (earn.rs), kept for good.
//!
//! - A card costs a fixed amount of reading, whatever its size: PRICE_CHARS
//!   characters (30 book pages of ~1800), counted in the bytes of the card's own
//!   text (so a Russian book, 2 bytes a letter, is not dearer than an English one).
//!   Reading far into a book makes any card of that book cheaper: the discount
//!   grows linearly with the share of the book read (earn.rs), up to 75 % for
//!   a book read through. A card overlapping one already collected, or
//!   a burned range, cannot be collected.
//! - Rarity is pure luck, fixed at purchase: u = the first 8 bytes of
//!   blake3(card text) / 2^64. Common < 0.60, Uncommon < 0.85, Rare < 0.95,
//!   Epic < 0.99, else Legendary (1 in 100).
//! - Upgrade: an item goes one tier up by burning a donor of the target tier;
//!   the donor's range is burned for good (nothing overlapping it can be
//!   collected again). Tiers change no other way.
//! - Each item keeps its text, so a re-cut of the library does not touch it.
//!
//! Kept in `data/collection.json`.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
pub enum Tier {
    Common,
    Uncommon,
    Rare,
    Epic,
    Legendary,
}

impl Tier {
    pub fn of(u: f64) -> Tier {
        match u {
            u if u < 0.60 => Tier::Common,
            u if u < 0.85 => Tier::Uncommon,
            u if u < 0.95 => Tier::Rare,
            u if u < 0.99 => Tier::Epic,
            _ => Tier::Legendary,
        }
    }
    pub fn next(self) -> Option<Tier> {
        match self {
            Tier::Common => Some(Tier::Uncommon),
            Tier::Uncommon => Some(Tier::Rare),
            Tier::Rare => Some(Tier::Epic),
            Tier::Epic => Some(Tier::Legendary),
            Tier::Legendary => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Tier::Common => "COMMON",
            Tier::Uncommon => "UNCOMMON",
            Tier::Rare => "RARE",
            Tier::Epic => "EPIC",
            Tier::Legendary => "LEGENDARY",
        }
    }
}

/// What a card costs: this many characters read (30 pages of ~1800).
pub const PRICE_CHARS: u64 = 30 * 1800;

/// The largest discount, for a book read through.
pub const MAX_DISCOUNT: f64 = 0.75;

/// The price of a card in clean characters (same unit as `earn.rs`),
/// less the discount for `read` (0..1), the share of its book read.
pub fn price(read: f64) -> u64 {
    (PRICE_CHARS as f64 * (1.0 - MAX_DISCOUNT * read.clamp(0.0, 1.0))).round() as u64
}

/// The card's luck: blake3 of its text, first 8 bytes, as 0..1.
pub fn luck(text: &str) -> f64 {
    let h = blake3::hash(text.as_bytes());
    u64::from_le_bytes(h.as_bytes()[..8].try_into().expect("8 bytes")) as f64 / 18_446_744_073_709_551_616.0
}

/// «No. 14207»: a stable number from the text (1..=18611).
pub fn number(text: &str) -> u64 {
    let h = blake3::hash(text.as_bytes());
    u64::from_le_bytes(h.as_bytes()[8..16].try_into().expect("8 bytes")) % 18611 + 1
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Item {
    pub id: u64,
    pub source: String, // content hash of the source (annotations.rs)
    pub title: String,  // the source's title when collected
    #[serde(default)]
    pub name: String, // the source's name (its book graph: rb_topic)
    pub start: usize,   // byte range in the source's text.md
    pub end: usize,
    pub tier: Tier,
    /// the quote: byte range inside `text`
    pub quote: (usize, usize),
    pub text: String,
    pub lang: String,
    pub created: u64,
    /// the concept graph of the text (rb_topic card); empty until made
    #[serde(default)]
    pub graph: Option<crate::constel::Graph>,
}

impl Item {
    pub fn bytes(&self) -> usize {
        self.end - self.start
    }
    pub fn quote_text(&self) -> &str {
        self.text.get(self.quote.0..self.quote.1).unwrap_or("")
    }
}

#[derive(Serialize, Deserialize, Default)]
struct FileV1 {
    version: u32,
    next_id: u64,
    items: Vec<Item>,
    burned: HashMap<String, Vec<(usize, usize)>>,
    /// what was paid for each item, by id (items collected before prices were kept have none)
    #[serde(default)]
    paid: HashMap<u64, u64>,
}

/// Why a card cannot be collected.
#[derive(Debug, PartialEq, Eq)]
pub enum No {
    Have(u64), // overlaps this item
    Burned,
    Poor { need: u64, have: u64 },
}

pub struct Collection {
    file: PathBuf,
    data: FileV1,
}

fn overlaps(a: (usize, usize), b: (usize, usize)) -> bool {
    a.0 < b.1 && b.0 < a.1
}

/// The default quote: from the card's start, ~160 chars, cut at a word.
pub fn default_quote(text: &str) -> (usize, usize) {
    let start = text.len() - text.trim_start().len();
    let t = &text[start..];
    let mut end = t.char_indices().nth(160).map_or(t.len(), |(i, _)| i);
    if end < t.len() {
        if let Some(sp) = t[..end].rfind(char::is_whitespace).filter(|&sp| sp > end / 2) {
            end = sp;
        }
    }
    (start, start + t[..end].trim_end().len())
}

impl Collection {
    pub fn open(data_dir: &Path) -> Collection {
        let file = data_dir.join("collection.json");
        let mut data: FileV1 = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        data.version = 1;
        data.next_id = data.next_id.max(1);
        Collection { file, data }
    }

    #[cfg(test)]
    fn mem() -> Collection {
        Collection { file: PathBuf::new(), data: FileV1 { next_id: 1, ..Default::default() } }
    }

    fn save(&self) {
        if !self.file.as_os_str().is_empty() {
            crate::store::save_json(&self.file, &self.data);
        }
    }

    pub fn items(&self) -> &[Item] {
        &self.data.items
    }

    pub fn get(&self, id: u64) -> Option<&Item> {
        self.data.items.iter().find(|i| i.id == id)
    }

    /// The item overlapping `start..end` of the source with `hash`.
    pub fn at(&self, hash: &str, start: usize, end: usize) -> Option<&Item> {
        self.data.items.iter().find(|i| i.source == hash && overlaps((i.start, i.end), (start, end)))
    }

    /// Can `start..end` of `hash` be collected for `need` bytes with `balance`?
    pub fn check(&self, hash: &str, start: usize, end: usize, need: u64, balance: u64) -> Result<u64, No> {
        if let Some(i) = self.at(hash, start, end) {
            return Err(No::Have(i.id));
        }
        if self.data.burned.get(hash).is_some_and(|v| v.iter().any(|&r| overlaps(r, (start, end)))) {
            return Err(No::Burned);
        }
        if need > balance {
            return Err(No::Poor { need, have: balance });
        }
        Ok(need)
    }

    /// Collects the card (the caller has spent the bytes `check` named). Its id.
    #[allow(clippy::too_many_arguments)]
    pub fn add(&mut self, hash: &str, title: &str, name: &str, start: usize, end: usize, text: &str, lang: &str, now: u64) -> u64 {
        let id = self.data.next_id;
        self.data.next_id += 1;
        let tier = Tier::of(luck(text));
        let quote = default_quote(text);
        self.data.items.push(Item { id, source: hash.into(), title: title.into(), name: name.into(), start, end, tier, quote, text: text.into(), lang: lang.into(), created: now, graph: None });
        self.save();
        id
    }

    pub fn set_graph(&mut self, id: u64, g: crate::constel::Graph) {
        if let Some(i) = self.data.items.iter_mut().find(|i| i.id == id) {
            i.graph = Some(g);
            self.save();
        }
    }

    /// The quote of `id` becomes `a..b` of its text (char boundaries, non-empty).
    pub fn set_quote(&mut self, id: u64, a: usize, b: usize) -> bool {
        let Some(i) = self.data.items.iter_mut().find(|i| i.id == id) else { return false };
        if a >= b || b > i.text.len() || !i.text.is_char_boundary(a) || !i.text.is_char_boundary(b) {
            return false;
        }
        i.quote = (a, b);
        self.save();
        true
    }

    /// Keeps what was paid for `id` (its return gives half of it back).
    pub fn set_paid(&mut self, id: u64, paid: u64) {
        self.data.paid.insert(id, paid);
        self.save();
    }

    /// What was paid for `id` (None: collected before prices were kept).
    pub fn paid(&self, id: u64) -> Option<u64> {
        self.data.paid.get(&id).copied()
    }

    /// What returning `id` gives back: half of what was paid for it, or, for a card
    /// collected before prices were kept, half of `price_now` (its price today).
    pub fn refund(&self, id: u64, price_now: u64) -> Option<u64> {
        self.get(id)?;
        Some(self.paid(id).unwrap_or(price_now) / 2)
    }

    /// Returns `id`: it leaves the collection and its text can be collected again
    /// (a return burns nothing). The item, for the caller to refund and clean up.
    pub fn give_back(&mut self, id: u64) -> Option<Item> {
        let at = self.data.items.iter().position(|i| i.id == id)?;
        let item = self.data.items.remove(at);
        self.data.paid.remove(&id);
        self.save();
        Some(item)
    }

    /// Items that can feed `id`'s upgrade: of its next tier, not itself.
    pub fn donors(&self, id: u64) -> Vec<&Item> {
        let Some(t) = self.get(id).and_then(|i| i.tier.next()) else { return Vec::new() };
        self.data.items.iter().filter(|i| i.id != id && i.tier == t).collect()
    }

    /// `id` goes one tier up; `donor` (of that tier) burns: removed, its range never collectable.
    pub fn upgrade(&mut self, id: u64, donor: u64) -> Result<Tier, &'static str> {
        if id == donor {
            return Err(crate::tr("нельзя сжечь саму карточку", "a card cannot burn itself"));
        }
        let target = self.get(id).ok_or(crate::tr("нет такой карточки", "no such card"))?.tier.next().ok_or(crate::tr("выше легендарной не бывает", "nothing is above legendary"))?;
        let d = self.get(donor).ok_or(crate::tr("нет донора", "no donor"))?;
        if d.tier != target {
            return Err(crate::tr("донор должен быть той редкости, до которой поднимаешь", "the donor must be of the rarity you raise to"));
        }
        let (src, range) = (d.source.clone(), (d.start, d.end));
        self.data.items.retain(|i| i.id != donor);
        self.data.paid.remove(&donor);
        let v = self.data.burned.entry(src).or_default();
        v.push(range);
        v.sort_unstable();
        let mut merged: Vec<(usize, usize)> = Vec::new();
        for &(a, b) in v.iter() {
            match merged.last_mut() {
                Some(l) if a <= l.1 => l.1 = l.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        *v = merged;
        if let Some(i) = self.data.items.iter_mut().find(|i| i.id == id) {
            i.tier = target;
        }
        self.save();
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rarity_thresholds() {
        assert_eq!(Tier::of(0.0), Tier::Common);
        assert_eq!(Tier::of(0.5999), Tier::Common);
        assert_eq!(Tier::of(0.60), Tier::Uncommon);
        assert_eq!(Tier::of(0.8499), Tier::Uncommon);
        assert_eq!(Tier::of(0.85), Tier::Rare);
        assert_eq!(Tier::of(0.95), Tier::Epic);
        assert_eq!(Tier::of(0.9899), Tier::Epic);
        assert_eq!(Tier::of(0.99), Tier::Legendary);
        assert_eq!(luck("abc"), luck("abc"));
        assert!((0.0..1.0).contains(&luck("abc")));
        assert!((1..=18611).contains(&number("abc")));
        // roughly the shares over many texts
        let n = 20_000;
        let mut c = HashMap::new();
        for i in 0..n {
            *c.entry(Tier::of(luck(&format!("card {i}")))).or_insert(0) += 1;
        }
        let share = |t| *c.get(&t).unwrap_or(&0) as f64 / n as f64;
        assert!((share(Tier::Common) - 0.60).abs() < 0.02);
        assert!((share(Tier::Uncommon) - 0.25).abs() < 0.02);
        assert!((share(Tier::Rare) - 0.10).abs() < 0.015);
        assert!((share(Tier::Epic) - 0.04).abs() < 0.008);
        assert!((share(Tier::Legendary) - 0.01).abs() < 0.004, "1 in 100");
    }

    #[test]
    fn collecting_and_burning() {
        let mut c = Collection::mem();
        assert_eq!(c.check("h", 0, 100, price(0.0), 53_999), Err(No::Poor { need: 54_000, have: 53_999 }), "30 pages, whatever the size");
        let rich = 1_000_000;
        assert_eq!(c.check("h", 0, 100, price(0.0), rich), Ok(54_000));
        assert_eq!(price(0.5), 33_750, "half the book read: 37.5 % off");
        assert_eq!(price(1.0), 13_500, "read through: 75 % off, no more");
        assert_eq!(price(3.0), 13_500);
        let a = c.add("h", "T", "n", 0, 100, &"a".repeat(100), "en", 0);
        assert_eq!(c.check("h", 50, 150, price(0.0), rich), Err(No::Have(a)), "overlaps a collected card");
        assert_eq!(c.check("h", 100, 200, price(0.0), rich), Ok(54_000), "touching is not overlapping");
        assert_eq!(c.check("other", 0, 100, price(0.0), rich), Ok(54_000));
        // a donor of the next tier burns
        let tier = c.get(a).unwrap().tier;
        let d = c.add("h", "T", "n", 300, 400, &"d".repeat(100), "en", 0);
        c.data.items.iter_mut().find(|i| i.id == d).unwrap().tier = tier.next().unwrap();
        assert_eq!(c.donors(a).len(), 1);
        assert_eq!(c.upgrade(a, d), Ok(tier.next().unwrap()));
        assert!(c.get(d).is_none());
        assert_eq!(c.check("h", 350, 360, price(0.0), rich), Err(No::Burned));
        assert_eq!(c.check("h", 250, 301, price(0.0), rich), Err(No::Burned), "any overlap with a burned range");
        assert_eq!(c.check("h", 400, 450, price(0.0), rich), Ok(54_000));
    }

    #[test]
    fn returning_a_card() {
        let mut c = Collection::mem();
        let rich = 1_000_000;
        let a = c.add("h", "T", "n", 0, 100, &"a".repeat(100), "en", 0);
        // a card from before prices were kept: half of its price today (book discount in it)
        assert_eq!(c.refund(a, price(0.5)), Some(16_875));
        c.set_paid(a, 40_000);
        assert_eq!(c.refund(a, 54_000), Some(20_000), "half of what was paid, not of today's price");
        assert_eq!(c.refund(999, 54_000), None);
        // returned: gone, and its text can be collected again (nothing burned)
        assert_eq!(c.check("h", 0, 100, price(0.0), rich), Err(No::Have(a)));
        let back = c.give_back(a).expect("returned");
        assert_eq!((back.start, back.end), (0, 100));
        assert!(c.get(a).is_none() && c.give_back(a).is_none());
        assert_eq!(c.check("h", 0, 100, price(0.0), rich), Ok(54_000));
        let again = c.add("h", "T", "n", 0, 100, &"a".repeat(100), "en", 0);
        assert_ne!(again, a, "a new card, a new id");
        // a donor's burn stays after a return
        let t = c.get(again).unwrap().tier;
        let d = c.add("h", "T", "n", 200, 300, &"d".repeat(100), "en", 0);
        c.data.items.iter_mut().find(|i| i.id == d).unwrap().tier = t.next().unwrap_or(t);
        if t.next().is_some() {
            c.upgrade(again, d).unwrap();
            c.give_back(again).unwrap();
            assert_eq!(c.check("h", 250, 260, price(0.0), rich), Err(No::Burned));
            assert_eq!(c.check("h", 0, 100, price(0.0), rich), Ok(54_000));
        }
    }

    #[test]
    fn upgrade_rules() {
        let mut c = Collection::mem();
        let a = c.add("h", "T", "n", 0, 10, "aaaaaaaaaa", "en", 0);
        let b = c.add("h", "T", "n", 10, 20, "bbbbbbbbbb", "en", 0);
        c.data.items.iter_mut().for_each(|i| i.tier = Tier::Common);
        assert!(c.upgrade(a, b).is_err(), "same tier is not enough");
        assert!(c.upgrade(a, a).is_err());
        assert!(c.donors(a).is_empty());
        c.data.items.iter_mut().find(|i| i.id == b).unwrap().tier = Tier::Rare;
        assert!(c.upgrade(a, b).is_err(), "two tiers up is not the target");
        c.data.items.iter_mut().find(|i| i.id == b).unwrap().tier = Tier::Uncommon;
        assert_eq!(c.upgrade(a, b), Ok(Tier::Uncommon));
        assert_eq!(c.items().len(), 1, "the donor is gone");
        c.data.items[0].tier = Tier::Legendary;
        let e = c.add("h", "T", "n", 40, 50, "eeeeeeeeee", "en", 0);
        c.data.items.iter_mut().find(|i| i.id == e).unwrap().tier = Tier::Legendary;
        assert!(c.upgrade(a, e).is_err(), "nothing above legendary");
    }

    #[test]
    fn quotes() {
        let t = "  Piety is what the gods love. ".to_string() + &"word ".repeat(60);
        let (a, b) = default_quote(&t);
        assert_eq!(a, 2);
        assert!(b - a <= 160 * 4);
        assert!(t[a..b].starts_with("Piety") && !t[a..b].ends_with(' '));
        let mut c = Collection::mem();
        let id = c.add("h", "T", "n", 0, t.len(), &t, "en", 0);
        assert!(c.set_quote(id, 2, 7));
        assert_eq!(c.get(id).unwrap().quote_text(), "Piety");
        assert!(!c.set_quote(id, 7, 2));
        assert!(!c.set_quote(id, 0, 10_000));
    }
}
