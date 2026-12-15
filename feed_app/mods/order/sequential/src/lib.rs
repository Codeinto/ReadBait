//! In order: for every next card a source is picked at random (equal chance
//! among sources that still have cards), and that source gives its next card
//! in text order. Every source is read from start to end.

use rb_mod::{Card, Rng, export_order};

fn order(cards: &[Card], seed: u32) -> Vec<usize> {
    let n_src = cards.iter().map(|c| c.src as usize + 1).max().unwrap_or(0);
    let mut per_src: Vec<Vec<usize>> = vec![Vec::new(); n_src];
    for (i, c) in cards.iter().enumerate() {
        per_src[c.src as usize].push(i);
    }
    for v in &mut per_src {
        v.sort_by_key(|&i| cards[i].pos);
    }

    let mut rng = Rng(seed);
    let mut cursor = vec![0usize; n_src];
    let mut live: Vec<usize> = (0..n_src).filter(|&s| !per_src[s].is_empty()).collect();
    let mut out = Vec::with_capacity(cards.len());
    while !live.is_empty() {
        let j = rng.below(live.len());
        let s = live[j];
        out.push(per_src[s][cursor[s]]);
        cursor[s] += 1;
        if cursor[s] == per_src[s].len() {
            live.remove(j);
        }
    }
    out
}

export_order!("По порядку", order);
