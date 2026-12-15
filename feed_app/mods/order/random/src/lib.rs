//! Random: all feed cards shuffled, no link to sources or text order.

use rb_mod::{Card, Rng, export_order};

fn order(cards: &[Card], seed: u32) -> Vec<usize> {
    let mut out: Vec<usize> = (0..cards.len()).collect();
    let mut rng = Rng(seed);
    // Fisher–Yates shuffle
    for i in (1..out.len()).rev() {
        let j = rng.below(i + 1);
        out.swap(i, j);
    }
    out
}

export_order!("Рандом", order);
