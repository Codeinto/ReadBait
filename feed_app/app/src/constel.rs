//! A card's constellation: its concepts as stars, how they go together as lines.
//!
//! The concepts and their links are not made here: they are the concept graph
//! rb_topic builds for a book (dictionary headwords, function words out, words
//! that meet in a sentence), made for the card's text alone (`rb_topic card`,
//! modules/collection.rs). This file only picks and lays them out — pure and
//! deterministic (same graph, same seed: the same sky):
//! - speakers of a dialogue («SOCRATES:» at a line's start) are not concepts;
//! - nodes by (-sentences, -weighted degree, word); kept: clamp(#in 2+ sentences, 8, 24);
//! - the largest connected part → maximum spanning tree + the strongest max(1, n/6) other links;
//! - layout: Kamada-Kawai (stress on unweighted shortest paths), then
//!   Fruchterman-Reingold (k = 1.6/√n, 300 steps), seeded; into the unit box.

use std::collections::HashMap;

pub struct Star {
    pub word: String,
    pub freq: u32,
    pub x: f32, // 0..1
    pub y: f32, // 0..1
    pub label: bool,
}

pub struct Constel {
    pub stars: Vec<Star>,
    pub links: Vec<(usize, usize)>,
    /// the star that names the card
    pub title: usize,
}

const MIN_KEEP: usize = 8; // the spec said 5: with the book graph linking them, 8 read better on ~700-byte cards
const MAX_KEEP: usize = 24;
const LABELS: usize = 4;

/// A small seeded generator (splitmix64).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9e37_79b9_7f4a_7c15)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    /// 0..1
    pub fn f(&mut self) -> f32 {
        (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }
}

pub fn seed_of(hash: &[u8]) -> u64 {
    u64::from_le_bytes(hash[..8].try_into().unwrap_or([0; 8]))
}

/// Words that name the speakers of a dialogue («SOCRATES:», «Евтифрон.» at a line's start).
fn speakers(text: &str) -> std::collections::HashSet<String> {
    let mut out = std::collections::HashSet::new();
    for line in text.lines() {
        let l = line.trim_start().trim_start_matches(['*', '_', '#', '>', ' ']);
        let Some(end) = l.find([':', '.', '—']) else { continue };
        let head = l[..end].trim_end_matches(['*', '_', ' ']);
        let words: Vec<&str> = head.split_whitespace().collect();
        if words.is_empty() || words.len() > 3 || head.chars().count() > 32 {
            continue;
        }
        let all_caps = head.chars().any(char::is_alphabetic) && head.chars().filter(|c| c.is_alphabetic()).all(char::is_uppercase);
        let colon = l[end..].starts_with(':');
        if all_caps || (colon && words.iter().all(|w| w.chars().next().is_some_and(char::is_uppercase))) {
            for w in words {
                out.insert(w.to_lowercase());
            }
        }
    }
    out
}

/// A text's concept graph, as rb_topic makes it (`rb_topic card`, the way a book's
/// graph is made): concept name, sentences holding it, word forms; pair counts.
#[derive(serde::Serialize, serde::Deserialize, Clone, Default, Debug)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<(usize, usize, u32)>,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug)]
pub struct Node {
    pub w: String,
    pub f: u32,
    #[serde(default)]
    pub forms: Vec<String>,
}

/// Common pronouns / function words that sometimes slip through stemming as concepts
/// (e.g. «сво» from «своего/своих», «мня» from «меня/мной»).
const NOISE_WORDS: &[&str] = &[
    "сво", "мня", "свой", "своя", "своё", "свое", "свои", "своего", "своей", "своих", "своим", "своими", "своём", "своем", "свою",
    "меня", "мне", "мной", "мною", "тебя", "тебе", "тобой", "себя", "себе", "собой", "собою",
    "него", "нему", "ней", "них", "ним", "ними", "его", "ему", "её", "ее", "им", "ими", "их",
    "этот", "эта", "это", "эти", "этого", "этой", "этих", "этим", "этими", "этом", "эту",
    "тот", "та", "то", "те", "того", "той", "тех", "тем", "теми", "том", "ту",
    "весь", "вся", "всё", "все", "всего", "всей", "всех", "всем", "всеми", "всём", "всю",
    "сам", "сама", "само", "сами", "самого", "самой", "самих", "самым", "самый", "самая", "самое", "самые",
    "наш", "наша", "наше", "наши", "нашего", "нашей", "наших", "ваш", "ваша", "ваше", "ваши", "вашего", "вашей", "ваших",
    "который", "которая", "которое", "которые", "которого", "которой", "которых", "которым", "котором", "которую",
    "такой", "такая", "такое", "такие", "такого", "такой", "таких", "таким", "таком", "такую",
    "какой", "какая", "какое", "какие", "какого", "каких", "один", "одна", "одно", "одни", "одного", "одной", "одних",
    "быть", "был", "была", "было", "были", "будет", "будут", "есть", "нет",
    "мочь", "может", "могут", "мог", "могла", "могли", "стать", "стал", "стала", "стали",
    "очень", "только", "можно", "нужно", "надо", "уже", "ещё", "еще", "даже", "тоже", "также",
    "здесь", "там", "тут", "потом", "тогда", "когда", "теперь", "сейчас", "всегда", "никогда",
    "чтобы", "чтоб", "потому", "поэтому", "через", "после", "перед", "между", "более", "менее",
    "ничего", "ничто", "никто", "кто", "что", "чего", "чему", "чем", "кого", "кому", "кем",
    "this", "that", "these", "those", "with", "from", "into", "about", "there", "their", "them", "they",
    "would", "could", "should", "which", "where", "when", "what", "were", "been", "have", "will", "very", "only", "just", "more", "some", "such",
];

fn text_word_set(text: &str) -> std::collections::HashSet<String> {
    text.split(|c: char| !c.is_alphabetic())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Resolves a graph node to a clean full word for display (never a truncated Snowball
/// stem like «сво» or «мня»). Returns `None` if the node is noise / a bare half-word.
fn display_word(n: &Node, text_words: &std::collections::HashSet<String>) -> Option<String> {
    let w_low = n.w.to_lowercase();
    let clean_forms: Vec<String> = n
        .forms
        .iter()
        .map(|f| f.to_lowercase())
        .filter(|f| f.chars().count() >= 3 && !NOISE_WORDS.contains(&f.as_str()))
        .collect();

    // If all observed forms are noise pronouns (e.g. «своего» / «своих» stemmed to «сво»), drop the node
    if !n.forms.is_empty() && clean_forms.is_empty() {
        return None;
    }

    // Detect truncated Snowball stems: `w` does not appear verbatim in the text, AND
    // either a form in `n.forms` strictly extends `w` (e.g. «государств» -> «государство»)
    // or `w` is a short stem / noise fragment (e.g. «сво», «мня»).
    let w_len = w_low.chars().count();
    let has_text = !text_words.is_empty();
    let in_text = text_words.contains(&w_low);
    let looks_truncated = (has_text && !in_text && (w_len <= 3 || NOISE_WORDS.contains(&w_low.as_str())))
        || (!in_text && clean_forms.iter().any(|f| f.len() > w_low.len() && f.starts_with(&w_low)));

    let chosen = if looks_truncated {
        let mut cands: Vec<&String> = clean_forms.iter().filter(|f| !has_text || text_words.contains(*f)).collect();
        if cands.is_empty() {
            cands = clean_forms.iter().collect();
        }
        cands
            .into_iter()
            .min_by_key(|f| {
                let len = f.chars().count();
                (usize::from(len < 4), len, f.as_str())
            })
            .cloned()?
    } else {
        n.w.clone()
    };

    let c_low = chosen.to_lowercase();
    if NOISE_WORDS.contains(&c_low.as_str()) || (has_text && c_low.chars().count() < 3) {
        return None;
    }
    Some(chosen)
}

/// The constellation of a card: its concept graph `g` (speakers of a dialogue in
/// `text` left out, truncated stems restored to full words), laid out with `seed`.
pub fn build(g: &Graph, text: &str, seed: u64) -> Constel {
    let names = speakers(text);
    let tw = text_word_set(text);
    let resolved: Vec<Option<String>> = g
        .nodes
        .iter()
        .map(|n| {
            if n.forms.iter().any(|f| names.contains(f)) || names.contains(&n.w.to_lowercase()) {
                return None;
            }
            display_word(n, &tw)
        })
        .collect();
    let freq: Vec<u32> = g.nodes.iter().zip(&resolved).map(|(n, r)| if r.is_some() { n.f } else { 0 }).collect();
    let shown: Vec<String> = resolved.into_iter().map(|r| r.unwrap_or_default()).collect();
    let mut edges: HashMap<(usize, usize), f32> = HashMap::new();
    for &(a, b, n) in &g.edges {
        if a != b && a < freq.len() && b < freq.len() && freq[a] > 0 && freq[b] > 0 {
            *edges.entry((a.min(b), a.max(b))).or_insert(0.0) += n as f32;
        }
    }
    let n_all = freq.iter().filter(|&&f| f > 0).count();
    let mut wdeg = vec![0.0f32; freq.len()];
    for (&(a, b), &w) in &edges {
        wdeg[a] += w;
        wdeg[b] += w;
    }
    let mut order: Vec<usize> = (0..freq.len()).filter(|&i| freq[i] > 0).collect();
    order.sort_by(|&a, &b| freq[b].cmp(&freq[a]).then(wdeg[b].total_cmp(&wdeg[a])).then(shown[a].cmp(&shown[b])));
    let n_rec = freq.iter().filter(|&&f| f >= 2).count();
    let keep = n_rec.clamp(MIN_KEEP, MAX_KEEP).min(n_all);
    let kept: Vec<usize> = order[..keep].to_vec();
    let pos_of: HashMap<usize, usize> = kept.iter().enumerate().map(|(p, &c)| (c, p)).collect();
    // edges between kept concepts, by their place in `kept`
    let mut ke: Vec<(usize, usize, f32)> = edges
        .iter()
        .filter_map(|(&(a, b), &w)| Some((*pos_of.get(&a)?, *pos_of.get(&b)?, w)))
        .map(|(a, b, w)| (a.min(b), a.max(b), w))
        .collect();
    ke.sort_by(|x, y| y.2.total_cmp(&x.2).then((x.0, x.1).cmp(&(y.0, y.1))));
    // the largest connected part
    let comp = largest_component(keep, &ke);
    if comp.is_empty() {
        return Constel { stars: Vec::new(), links: Vec::new(), title: 0 };
    }
    let cpos: HashMap<usize, usize> = comp.iter().enumerate().map(|(p, &k)| (k, p)).collect();
    let ce: Vec<(usize, usize, f32)> = ke.iter().filter_map(|&(a, b, w)| Some((*cpos.get(&a)?, *cpos.get(&b)?, w))).collect();
    let n = comp.len();
    // maximum spanning tree (Kruskal, strongest first) + the strongest other links
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(p: &mut [usize], mut x: usize) -> usize {
        while p[x] != x {
            p[x] = p[p[x]];
            x = p[x];
        }
        x
    }
    let mut links = Vec::new();
    let mut rest = Vec::new();
    for &(a, b, _) in &ce {
        let (ra, rb) = (find(&mut parent, a), find(&mut parent, b));
        if ra != rb {
            parent[ra] = rb;
            links.push((a, b));
        } else {
            rest.push((a, b));
        }
    }
    links.extend(rest.into_iter().take((n / 6).max(1)));
    let mut rng = Rng::new(seed);
    let xy = layout(n, &links, &mut rng);
    let concept = |p: usize| kept[comp[p]];
    let mut deg = vec![0u32; n];
    for &(a, b) in &links {
        deg[a] += 1;
        deg[b] += 1;
    }
    let title = (0..n).max_by(|&a, &b| (freq[concept(a)], deg[a]).cmp(&(freq[concept(b)], deg[b])).then(b.cmp(&a))).unwrap_or(0);
    let mut by_freq: Vec<usize> = (0..n).collect();
    by_freq.sort_by(|&a, &b| freq[concept(b)].cmp(&freq[concept(a)]).then(a.cmp(&b)));
    let labelled: Vec<usize> = by_freq.into_iter().take(LABELS).collect();
    let stars = (0..n)
        .map(|p| Star { word: shown[concept(p)].clone(), freq: freq[concept(p)], x: xy[p].0, y: xy[p].1, label: labelled.contains(&p) })
        .collect();
    Constel { stars, links, title }
}

/// Positions (in `kept`) of the largest connected part, in their order.
fn largest_component(n: usize, e: &[(usize, usize, f32)]) -> Vec<usize> {
    let mut adj = vec![Vec::new(); n];
    for &(a, b, _) in e {
        adj[a].push(b);
        adj[b].push(a);
    }
    let mut seen = vec![false; n];
    let mut best: Vec<usize> = Vec::new();
    for s in 0..n {
        if seen[s] {
            continue;
        }
        let mut comp = vec![s];
        seen[s] = true;
        let mut i = 0;
        while i < comp.len() {
            for &m in &adj[comp[i]] {
                if !seen[m] {
                    seen[m] = true;
                    comp.push(m);
                }
            }
            i += 1;
        }
        if comp.len() > best.len() {
            best = comp;
        }
    }
    best.sort_unstable();
    best
}

/// Kamada-Kawai (stress majorization on shortest paths), then spring steps; unit box.
fn layout(n: usize, links: &[(usize, usize)], rng: &mut Rng) -> Vec<(f32, f32)> {
    if n == 1 {
        return vec![(0.5, 0.5)];
    }
    let mut adj = vec![Vec::new(); n];
    for &(a, b) in links {
        adj[a].push(b);
        adj[b].push(a);
    }
    // all-pairs hops
    let mut d = vec![vec![0f32; n]; n];
    for s in 0..n {
        let mut dist = vec![usize::MAX; n];
        dist[s] = 0;
        let mut q = std::collections::VecDeque::from([s]);
        while let Some(u) = q.pop_front() {
            for &v in &adj[u] {
                if dist[v] == usize::MAX {
                    dist[v] = dist[u] + 1;
                    q.push_back(v);
                }
            }
        }
        for t in 0..n {
            d[s][t] = if dist[t] == usize::MAX { n as f32 } else { dist[t] as f32 };
        }
    }
    let mut p: Vec<(f32, f32)> = (0..n).map(|_| (rng.f() * 2.0 - 1.0, rng.f() * 2.0 - 1.0)).collect();
    // stress majorization
    for _ in 0..200 {
        for i in 0..n {
            let (mut sx, mut sy, mut sw) = (0.0, 0.0, 0.0);
            for j in 0..n {
                if i == j {
                    continue;
                }
                let w = 1.0 / (d[i][j] * d[i][j]);
                let (dx, dy) = (p[i].0 - p[j].0, p[i].1 - p[j].1);
                let len = (dx * dx + dy * dy).sqrt().max(1e-6);
                sx += w * (p[j].0 + d[i][j] * dx / len);
                sy += w * (p[j].1 + d[i][j] * dy / len);
                sw += w;
            }
            p[i] = (sx / sw, sy / sw);
        }
    }
    normalize(&mut p);
    // Fruchterman-Reingold from there (as networkx's spring_layout)
    let k = 1.6 / (n as f32).sqrt();
    let iters = 300;
    let mut t = 0.1f32;
    let dt = t / (iters as f32 + 1.0);
    let mut linked = vec![vec![false; n]; n];
    for &(a, b) in links {
        linked[a][b] = true;
        linked[b][a] = true;
    }
    for _ in 0..iters {
        let mut disp = vec![(0f32, 0f32); n];
        for i in 0..n {
            for j in 0..n {
                if i == j {
                    continue;
                }
                let (dx, dy) = (p[i].0 - p[j].0, p[i].1 - p[j].1);
                let dist = (dx * dx + dy * dy).sqrt().max(0.01);
                let a = if linked[i][j] { 1.0 } else { 0.0 };
                let f = k * k / (dist * dist) - a * dist / k;
                disp[i].0 += dx * f;
                disp[i].1 += dy * f;
            }
        }
        for i in 0..n {
            let len = (disp[i].0 * disp[i].0 + disp[i].1 * disp[i].1).sqrt().max(0.01);
            p[i].0 += disp[i].0 * t / len;
            p[i].1 += disp[i].1 * t / len;
        }
        t -= dt;
    }
    normalize(&mut p);
    p
}

/// Centred in the unit box, the longer side filling it (the aspect kept).
fn normalize(p: &mut [(f32, f32)]) {
    let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in p.iter() {
        (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
    }
    let s = (x1 - x0).max(y1 - y0).max(1e-6);
    let (ox, oy) = ((1.0 - (x1 - x0) / s) / 2.0, (1.0 - (y1 - y0) / s) / 2.0);
    for q in p.iter_mut() {
        *q = ((q.0 - x0) / s + ox, (q.1 - y0) / s + oy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A graph like rb_topic's: a chain of concepts plus a cluster, and a speaker.
    fn graph() -> Graph {
        let names = ["piety", "god", "city", "young", "man", "suit", "king", "law", "love", "hate", "word", "socrates"];
        let f = [6, 5, 4, 3, 3, 2, 2, 2, 1, 1, 1, 7];
        let nodes = names.iter().zip(f).map(|(w, f)| Node { w: w.to_string(), f, forms: vec![w.to_string()] }).collect();
        let edges = vec![(0, 1, 4), (0, 2, 2), (1, 2, 3), (2, 3, 2), (3, 4, 3), (4, 5, 1), (5, 6, 2), (6, 7, 1), (0, 8, 1), (1, 9, 1), (9, 10, 1), (0, 11, 5), (1, 11, 5)];
        Graph { nodes, edges }
    }

    const TEXT: &str = "SOCRATES: Piety is what the gods love.\nEUTHYPHRO: Yes.";

    #[test]
    fn deterministic_and_bounded() {
        let g = graph();
        let a = build(&g, TEXT, 7);
        let b = build(&g, TEXT, 7);
        assert_eq!(a.links, b.links);
        assert_eq!(a.stars.len(), b.stars.len());
        for (x, y) in a.stars.iter().zip(&b.stars) {
            assert_eq!((x.word.as_str(), x.x, x.y), (y.word.as_str(), y.x, y.y));
        }
        assert!((MIN_KEEP..=MAX_KEEP).contains(&a.stars.len()), "{}", a.stars.len());
        assert!(a.stars.iter().all(|s| (0.0..=1.0).contains(&s.x) && (0.0..=1.0).contains(&s.y)));
        assert!(a.stars.iter().filter(|s| s.label).count() <= LABELS);
        assert!(a.stars.iter().all(|s| s.word != "socrates"), "a speaker is not a concept");
        assert_eq!(a.stars[a.title].word, "piety");
        assert!(a.links.len() + 1 >= a.stars.len(), "connected: a tree at least");
        let c = build(&g, TEXT, 8);
        assert!(a.stars.iter().zip(&c.stars).any(|(x, y)| (x.x, x.y) != (y.x, y.y)), "another seed, another sky");
    }

    /// Concepts of a short card meet in separate sentences: alone they fall apart;
    /// the book graph's links (added by rb_topic card) join them into one sky.
    #[test]
    fn book_links_join_the_card() {
        let nodes: Vec<Node> = (0..10).map(|i| Node { w: format!("c{i}"), f: 2, forms: vec![] }).collect();
        let card: Vec<(usize, usize, u32)> = vec![(0, 1, 1), (1, 2, 1), (3, 4, 1), (4, 5, 1), (6, 7, 1), (8, 9, 1)];
        let alone = build(&Graph { nodes: nodes.clone(), edges: card.clone() }, "", 1);
        let mut with = card;
        with.extend([(2, 3, 40), (5, 6, 25), (7, 8, 12), (0, 9, 3)]);
        let joined = build(&Graph { nodes, edges: with }, "", 1);
        assert_eq!(alone.stars.len(), 3);
        assert_eq!(joined.stars.len(), 10);
        assert!(joined.links.len() >= 9);
    }

    #[test]
    fn many_and_none() {
        let n = 60;
        let nodes = (0..n).map(|i| Node { w: format!("w{i:02}"), f: 2 + (i % 3) as u32, forms: vec![] }).collect();
        let edges = (0..n - 1).map(|i| (i, i + 1, 1)).collect();
        let c = build(&Graph { nodes, edges }, "", 3);
        assert_eq!(c.stars.len(), MAX_KEEP.min(c.stars.len()));
        assert!(c.stars.len() <= MAX_KEEP && !c.stars.is_empty());
        assert!(build(&Graph::default(), "", 1).stars.is_empty());
        let one = Graph { nodes: vec![Node { w: "x".into(), f: 1, forms: vec![] }], edges: vec![] };
        assert_eq!(build(&one, "", 1).stars.len(), 1);
    }

    #[test]
    fn no_halfword_stems() {
        let text = "Своего государства мнение важно для человека, и меня волнует истина.";
        let g = Graph {
            nodes: vec![
                Node { w: "сво".into(), f: 3, forms: vec!["своего".into()] },
                Node { w: "мня".into(), f: 3, forms: vec!["меня".into()] },
                Node { w: "государств".into(), f: 3, forms: vec!["государства".into()] },
                Node { w: "мнен".into(), f: 2, forms: vec!["мнение".into()] },
                Node { w: "истина".into(), f: 2, forms: vec!["истина".into()] },
            ],
            edges: vec![(0, 2, 2), (1, 2, 2), (2, 3, 2), (3, 4, 2)],
        };
        let c = build(&g, text, 7);
        let words: Vec<&str> = c.stars.iter().map(|s| s.word.as_str()).collect();
        assert!(!words.contains(&"сво"), "half-word stem must be filtered: {words:?}");
        assert!(!words.contains(&"мня"), "half-word stem must be filtered: {words:?}");
        assert!(words.contains(&"государства"), "truncated stem restored to real word: {words:?}");
        assert!(words.contains(&"мнение"), "truncated stem restored to real word: {words:?}");
        assert!(words.contains(&"истина"), "full word kept: {words:?}");
    }
}
