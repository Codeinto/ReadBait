//! Algorithmic: not written yet. Returns no order, so the app shows the mod
//! greyed out as "пока пустой".

use rb_mod::{Card, export_order};

fn order(_cards: &[Card], _seed: u32) -> Vec<usize> {
    Vec::new()
}

export_order!("Алгоритмический", order);
