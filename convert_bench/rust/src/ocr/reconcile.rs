//! A text layer line against the OCR of the same line: which words to keep.
//!
//! Both are cut into words and aligned (a word on one side may match up to three
//! on the other: a layer that glued «techniquefor» or spaced «d e p t h»). For
//! every pair that differs the side whose words are all real words wins (the
//! dictionaries and the book's own words, `lexicon`). A glued layer word cut
//! into real words comes before the OCR's reading (the layer's letters are
//! usually right, its spaces wrong). When neither side is all words, the OCR
//! wins only when it is sure of the line; when both are, the layer stays.

use crate::lexicon::{Lexicon, norm};

/// A layer line looks wrong: letters spaced out, a small-letter word that is
/// not a word, letters glued to digits («of12»), junk inside a word («Sch~iuble»).
/// Capitalized unknown words (names) and a hyphenated last word do not count:
/// they are rarely errors and reading every such line again would cost time.
pub fn suspicious(line: &str, lx: &Lexicon) -> bool {
    suspicious_why(line, lx).is_some()
}

/// The word that makes the line suspicious (for RB_DEBUG_RECONCILE).
pub fn suspicious_why<'a>(line: &'a str, lx: &Lexicon) -> Option<&'a str> {
    let toks: Vec<&str> = line.split_whitespace().collect();
    let math = line.chars().filter(|c| matches!(c, '=' | '+' | '<' | '>' | '∑' | '(' )).count() >= 2;
    let mut singles = 0;
    for (k, t) in toks.iter().enumerate() {
        let n = norm(t);
        if n.chars().count() == 1 && n.chars().all(char::is_alphabetic) && !lx.is_word(t) {
            singles += 1;
            // two in a row, or a stray small letter in prose (a ligature that fell off: «the irst f»)
            if singles >= 2 || t.chars().all(char::is_lowercase) && !math {
                return Some(t);
            }
            continue;
        }
        singles = 0;
        let core = t.trim_matches(|c: char| !c.is_alphanumeric());
        if core.is_empty() {
            continue;
        }
        if junky(core) {
            return Some(t); // junk inside
        }
        let letters = core.chars().filter(|c| c.is_alphabetic()).count();
        let digits = core.chars().filter(|c| c.is_ascii_digit()).count();
        // (a small letter: «IW44», «P123» are names)
        if letters >= 2 && digits >= 2 && core.chars().next().is_some_and(char::is_alphabetic) && core.chars().any(char::is_lowercase) {
            return Some(t); // «of12»
        }
        if digits >= 2 && letters >= 4 {
            return Some(t); // «1997Association»
        }
        if k + 1 == toks.len() && t.ends_with('-') {
            continue;
        }
        if core.chars().next().is_some_and(char::is_uppercase) || digits > 0 || core.contains('.') {
            continue;
        }
        // the end of a word broken at the line before («tion», «ually»)
        if k == 0 && core.chars().next().is_some_and(char::is_lowercase) {
            continue;
        }
        // «precision/recall», «topic(s)»: the words inside
        if core.split(['/', '(', ')']).filter(|p| p.chars().count() >= 2).any(|p| !lx.is_word(p)) {
            return Some(t);
        }
    }
    None
}

/// A char inside a word that is neither a letter, a digit, word punctuation nor
/// what code, URLs and names use («FORM:DJVM», «BYTE[length]», «http://»):
/// OCR debris («th•s», «w,rd~»).
fn junky(core: &str) -> bool {
    core.chars().any(|c| !(c.is_alphanumeric() || "-'’‘´ʼ.,()/:[]_@#%&=+*<>\"".contains(c)))
}

/// «C o m p u t a t i o n a l»: three or more single letters in a row are one
/// word spaced out, when they make a word (not «x y z» of a formula).
fn collapse_spaced(line: &str, lx: &Lexicon) -> String {
    let toks: Vec<&str> = line.split_whitespace().collect();
    let single = |t: &str| t.chars().count() == 1 && t.chars().all(char::is_alphabetic);
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let mut j = i;
        while j < toks.len() && single(toks[j]) {
            j += 1;
        }
        // the run may end on a letter with punctuation: «d e p t h,»
        if j - i >= 3 {
            let mut w: String = toks[i..j].concat();
            let mut j2 = j;
            if j < toks.len() && toks[j].chars().next().is_some_and(char::is_alphabetic) && toks[j].chars().filter(|c| c.is_alphabetic()).count() == 1 {
                w.push_str(toks[j]);
                j2 += 1;
            }
            // a word, or words run together («O n e w o r d s» → «Onewords», cut later)
            if lx.is_word(&w) || segment(&w, lx).is_some() {
                out.push(w);
                i = j2;
                continue;
            }
            out.extend(toks[i..j].iter().map(|t| t.to_string()));
            i = j;
        } else {
            out.push(toks[i].to_string());
            i += 1;
        }
    }
    out.join(" ")
}

/// Words stuck to each other by punctuation («code,written») cut apart.
fn split_punct(t: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in t.char_indices() {
        if matches!(c, ',' | ';') && i > start && i + 1 < t.len() {
            // words of 3+ letters on both sides (not «Wt,bl» in a formula)
            let prev = t[start..i].chars().rev().take_while(|c| c.is_alphabetic()).count() >= 3;
            let next = t[i + 1..].chars().take_while(|c| c.is_alphabetic()).count() >= 3;
            if prev && next {
                out.push(&t[start..=i]);
                start = i + 1;
            }
        }
    }
    out.push(&t[start..]);
    out
}

fn lev(a: &[char], b: &[char]) -> usize {
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1; b.len() + 1];
        for (j, cb) in b.iter().enumerate() {
            cur[j + 1] = (prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1);
        }
        prev = cur;
    }
    prev[b.len()]
}

fn joined(t: &[&str]) -> Vec<char> {
    t.iter().flat_map(|w| norm(w).chars().collect::<Vec<_>>()).collect()
}

/// A glued run of words («isatechniquefor») cut into real words, fewest pieces
/// first (at most 5, none of one letter unless a word on its own like «a»);
/// the punctuation around it stays on the outer pieces.
fn segment(w: &str, lx: &Lexicon) -> Option<Vec<String>> {
    let lead: String = w.chars().take_while(|c| !c.is_alphanumeric()).collect();
    let rest = &w[lead.len()..];
    let core_end = rest.char_indices().filter(|(_, c)| c.is_alphanumeric()).last().map(|(i, c)| i + c.len_utf8())?;
    let (core, tail) = rest.split_at(core_end);
    let ch: Vec<char> = core.chars().collect();
    let n = ch.len();
    // no small letter: an acronym or a name («IW44», «ISO9899»), not words glued
    if n < 4 || n > 40 || !ch.iter().any(|c| c.is_lowercase()) {
        return None;
    }
    // best[i] = fewest pieces covering ch[..i]
    let mut best: Vec<Option<(usize, usize)>> = vec![None; n + 1]; // (pieces, previous cut)
    best[0] = Some((0, 0));
    for i in 0..n {
        let Some((k, _)) = best[i] else { continue };
        if k >= 5 {
            continue;
        }
        for j in i + 1..=n.min(i + 24) {
            let piece: String = ch[i..j].iter().collect();
            if piece.chars().all(|c| c.is_alphanumeric() || c == '\'') && lx.is_word(&piece) && best[j].is_none_or(|(kj, _)| k + 1 < kj) {
                best[j] = Some((k + 1, i));
            }
        }
    }
    let (k, _) = best[n]?;
    if k < 2 {
        return None;
    }
    let mut cuts = vec![n];
    let mut i = n;
    while i > 0 {
        i = best[i]?.1;
        cuts.push(i);
    }
    cuts.reverse();
    let mut out: Vec<String> = cuts.windows(2).map(|p| ch[p[0]..p[1]].iter().collect()).collect();
    out[0] = format!("{lead}{}", out[0]);
    let last = out.len() - 1;
    out[last].push_str(tail);
    Some(out)
}

#[derive(Clone, Copy)]
enum Step {
    Pair(usize, usize), // a words of the layer with b words of the OCR
    Layer,              // a layer word with nothing
    Ocr,                // an OCR word with nothing
}

/// The line put together from the layer and the OCR (`conf`: the OCR's
/// confidence in the line, 0..1).
pub fn merge(layer: &str, ocr: &str, conf: f32, lx: &Lexicon) -> String {
    let m = merge_words(layer, ocr, conf, lx);
    if keeps(layer, &m) { m } else { layer.to_string() }
}

/// `merged` keeps what `layer` says: every number of the layer is still there
/// (footnote marks too) and it has no fewer letters and digits than the layer. A fix replaces a misread; nothing is dropped for looking odd.
fn keeps(layer: &str, merged: &str) -> bool {
    let alnum = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).count();
    if alnum(merged) < alnum(layer) {
        return false;
    }
    // the layer's digits, in order, are all in the merged line («3;;87» → «3287» is fine)
    let mut md = merged.chars().filter(char::is_ascii_digit);
    layer.chars().filter(char::is_ascii_digit).all(|d| md.any(|m| m == d))
}

/// «the it f between», «been itted f»: the f of a lost ligature (fi, ff, fl)
/// set apart after its word goes back to the front of it, when that makes a word.
fn stray_f(line: &str, lx: &Lexicon) -> String {
    let toks: Vec<&str> = line.split_whitespace().collect();
    let mut out: Vec<String> = Vec::new();
    for t in toks {
        if t == "f"
            && let Some(prev) = out.last()
        {
            let core_start = prev.find(|c: char| c.is_alphabetic());
            if let Some(cs) = core_start
                && prev[cs..].chars().next().is_some_and(char::is_lowercase)
            {
                let w = format!("{}f{}", &prev[..cs], &prev[cs..]);
                if lx.is_word(&w) {
                    *out.last_mut().unwrap() = w;
                    continue;
                }
            }
        }
        out.push(t.to_string());
    }
    out.join(" ")
}

/// A lost or misread ligature (fi, fl, ff, ffi, ffl), as OCR gives it in LaTeX
/// books: «benefi cial», «con guration», «xed», «filow». A non-word becomes the
/// one word that putting the ligature back makes; with no word, or with two,
/// it stays as it is.
pub fn ligatures(line: &str, lx: &Lexicon) -> String {
    const LIGS: [&str; 5] = ["fi", "fl", "ff", "ffi", "ffl"];
    // (before, letters, after): «(con», «guration),» -> «(», «con», «»
    fn split(t: &str) -> Option<(&str, &str, &str)> {
        let a = t.find(|c: char| c.is_alphabetic())?;
        let b = t.rfind(|c: char| c.is_alphabetic()).map(|i| i + t[i..].chars().next().unwrap().len_utf8())?;
        let core = &t[a..b];
        (core.chars().all(|c| c.is_alphabetic() || c == '-') && core.chars().next().is_some_and(char::is_lowercase)
            && !t[..a].chars().any(char::is_alphanumeric) && !t[b..].chars().any(char::is_alphanumeric))
        .then_some((&t[..a], core, &t[b..]))
    }
    let one = |cands: Vec<String>| -> Option<String> {
        let mut c: Vec<String> = cands.into_iter().filter(|w| lx.is_word_strict(w)).collect();
        c.sort();
        c.dedup();
        (c.len() == 1).then(|| c.pop().unwrap())
    };
    let toks: Vec<&str> = line.split_whitespace().collect();
    let mut out: Vec<String> = Vec::new();
    let mut i = 0;
    while i < toks.len() {
        let t = toks[i];
        // not the first word (the end of a word hyphenated on the line before)
        // nor a word hyphenated to the next line: half words
        let half = i == 0 || (i + 1 == toks.len() && t.ends_with('-'));
        let Some((pre, core, suf)) = split(t).filter(|_| !half && !lx.is_word(t)) else {
            out.push(t.to_string());
            i += 1;
            continue;
        };
        // the word cut at its ligature: «benefi cial», «specifi c», «con guration»
        if let Some((_, next, suf2)) = toks.get(i + 1).and_then(|n| split(n)).filter(|_| suf.is_empty()) {
            // («fi oating-point»: the ligature read as the other one)
            let c: Vec<String> = match LIGS.iter().rev().find(|l| core.ends_with(*l)) {
                Some(l) => LIGS.iter().map(|m| format!("{}{m}{next}", &core[..core.len() - l.len()])).collect(),
                None => LIGS.iter().map(|l| format!("{core}{l}{next}")).collect(),
            };
            if let Some(w) = one(c) {
                out.push(format!("{pre}{w}{suf2}"));
                i += 2;
                continue;
            }
        }
        // read wrong or left out inside the word: «filow», «xed», «rst»
        let mut c: Vec<String> = Vec::new();
        if core.contains('-') {
            out.push(t.to_string());
            i += 1;
            continue;
        }
        for (from, to) in [("fil", "fl"), ("fi", "fl"), ("fl", "fi")].into_iter().filter(|_| core.chars().count() >= 3) {
            for (k, _) in core.match_indices(from) {
                c.push(format!("{}{to}{}", &core[..k], &core[k + from.len()..]));
            }
        }
        // (left out in front only: inside a word it leaves a gap, joined above;
        // «hung» is not «huffing»)
        if core.chars().count() >= 3 {
            c.extend(LIGS.iter().map(|l| format!("{l}{core}")));
        }
        match one(c) {
            Some(w) => {
                if std::env::var("RB_DEBUG_LIG").is_ok() {
                    eprintln!("LIG {t:?} -> {w:?} is_word(t)={} line={line:?}", lx.is_word(t));
                }
                out.push(format!("{pre}{w}{suf}"))
            }
            None => out.push(t.to_string()),
        }
        i += 1;
    }
    out.join(" ")
}

fn merge_words(layer: &str, ocr: &str, conf: f32, lx: &Lexicon) -> String {
    let layer = stray_f(&collapse_spaced(layer, lx), lx);
    let a: Vec<&str> = layer.split_whitespace().flat_map(split_punct).collect();
    let b: Vec<&str> = ocr.split_whitespace().flat_map(split_punct).collect();
    if b.is_empty() {
        return layer;
    }
    if a.is_empty() {
        return if conf >= 0.85 { ocr.to_string() } else { layer };
    }
    let (n, m) = (a.len(), b.len());
    // DP: cost[i][j] for a[..i], b[..j]
    let inf = f32::MAX / 4.0;
    let mut cost = vec![vec![inf; m + 1]; n + 1];
    let mut back = vec![vec![Step::Layer; m + 1]; n + 1];
    cost[0][0] = 0.0;
    for i in 0..=n {
        for j in 0..=m {
            let c0 = cost[i][j];
            if c0 >= inf {
                continue;
            }
            if i < n && c0 + 1.0 < cost[i + 1][j] {
                cost[i + 1][j] = c0 + 1.0;
                back[i + 1][j] = Step::Layer;
            }
            if j < m && c0 + 1.0 < cost[i][j + 1] {
                cost[i][j + 1] = c0 + 1.0;
                back[i][j + 1] = Step::Ocr;
            }
            for da in 1..=3usize {
                for db in 1..=3usize {
                    if (da > 1 && db > 1) || i + da > n || j + db > m {
                        continue;
                    }
                    let (x, y) = (joined(&a[i..i + da]), joined(&b[j..j + db]));
                    let d = lev(&x, &y) as f32 / x.len().max(y.len()).max(1) as f32;
                    // words glued or split: the OCR may add letters (a lost ligature: «de ned»
                    // → «defined») but not drop the layer's («b1 being» is not «being»)
                    if d > 0.5 || da + db > 2 && y.len() + 1 < x.len() {
                        continue;
                    }
                    let c = c0 + d + 0.1 * (da + db - 2) as f32;
                    if c < cost[i + da][j + db] {
                        cost[i + da][j + db] = c;
                        back[i + da][j + db] = Step::Pair(da, db);
                    }
                }
            }
        }
    }
    let mut steps = Vec::new();
    let (mut i, mut j) = (n, m);
    while i > 0 || j > 0 {
        let s = back[i][j];
        steps.push(s);
        match s {
            Step::Pair(da, db) => {
                i -= da;
                j -= db;
            }
            Step::Layer => i -= 1,
            Step::Ocr => j -= 1,
        }
    }
    steps.reverse();
    // the two do not line up (a formula, a figure's labels): no word mixing; the
    // whole OCR line only when it is sure and has fewer non-words
    let unmatched = steps.iter().filter(|s| !matches!(s, Step::Pair(..))).count();
    if unmatched * 10 > steps.len() * 3 {
        let bad = |ws: &[&str]| ws.iter().filter(|w| !lx.is_word(w)).count();
        return if conf >= 0.9 && bad(&b) < bad(&a) { ocr.to_string() } else { layer };
    }
    let all_words = |ws: &[String]| ws.iter().all(|w| lx.is_word(w));
    let pick = |la: Vec<String>, ob: Vec<String>, out: &mut Vec<String>| {
        let (va, vb) = (all_words(&la), all_words(&ob));
        // the layer's letters are usually right and its spaces wrong: its own words
        // cut apart come before the OCR's reading
        let seg = if va { None } else { (la.len() == 1).then(|| segment(&la[0], lx)).flatten() };
        let chosen = if va {
            la
        } else if let Some(seg) = seg {
            seg
        } else if vb && !(la.len() == 1 && ob.iter().skip(1).any(|w| w.starts_with('-'))) {
            ob // (not «Z' -Coder» for «Z´-Coder»)
        } else if conf >= 0.85 && la.iter().any(|w| junky(w.trim_matches(|c: char| !c.is_alphanumeric()))) && !ob.iter().any(|w| junky(w.trim_matches(|c: char| !c.is_alphanumeric()))) {
            ob // junk in the layer's word, none in the OCR's
        } else {
            la // neither is a word: the layer's plain letters stay (a broken-off «ually»)
        };
        out.extend(chosen);
    };
    let mut out: Vec<String> = Vec::new();
    let (mut i, mut j) = (0, 0);
    for (k, s) in steps.iter().enumerate() {
        match *s {
            Step::Pair(da, db) => {
                let (pa, pb) = (&a[i..i + da], &b[j..j + db]);
                if joined(pa) == joined(pb) && da == db {
                    out.extend(pa.iter().map(|w| w.to_string())); // same words: the layer's own punctuation
                } else {
                    pick(pa.iter().map(|w| w.to_string()).collect(), pb.iter().map(|w| w.to_string()).collect(), &mut out);
                }
                i += da;
                j += db;
            }
            Step::Layer => {
                out.push(a[i].to_string());
                i += 1;
            }
            Step::Ocr => {
                // a word the layer lost, between two words both agree on
                let framed = k > 0 && k + 1 < steps.len() && matches!(steps[k - 1], Step::Pair(..)) && matches!(steps[k + 1], Step::Pair(..));
                if framed && conf >= 0.9 && lx.is_word(b[j]) && norm(b[j]).chars().count() > 1 {
                    out.push(b[j].to_string());
                }
                j += 1;
            }
        }
    }
    out.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lx() -> Lexicon {
        Lexicon::from_words(&["technique", "for", "is", "a", "depth", "score", "the", "cutoff", "subdividing", "texts", "field", "has", "grown", "up", "academic", "boundary", "marked", "there"])
    }

    #[test]
    fn glued_and_misread_both_fixed() {
        let m = merge("TextTiling isatechniquefor subdividing texts", "TextTiling is atechnigue for subdividing texts", 0.9, &lx());
        assert_eq!(m, "TextTiling is a technique for subdividing texts");
    }

    #[test]
    fn spaced_letters_take_the_ocr() {
        let m = merge("Because of the d e p t h score cutoff,", "Because of the depth score cutoff,", 0.9, &lx());
        assert_eq!(m, "Because of the depth score cutoff,");
    }

    #[test]
    fn misread_layer_word() {
        let m = merge("a whole academic ieldf grown up", "a whole academic field has grown up", 0.93, &lx());
        assert_eq!(m, "a whole academic field has grown up");
    }

    #[test]
    fn layer_letters_over_ocr_reading() {
        let lx = Lexicon::from_words(&["the", "algorithm", "is", "fully", "full", "implemented", "code", "written", "version", "of"]);
        assert_eq!(merge("The algorithm isfully implemented", "The algorithm is full implemented", 0.97, &lx), "The algorithm is fully implemented");
        assert_eq!(merge("version of the code,written", "version of the code, witen", 0.93, &lx), "version of the code, written");
    }

    #[test]
    fn spaced_heading_and_formula_lines() {
        let lx = Lexicon::from_words(&["computational", "linguistics", "volume", "number", "where", "returns", "the"]);
        assert_eq!(merge("C o m p u t a t i o n a l Linguistics", "Computational Linguistics", 1.0, &lx), "Computational Linguistics");
        assert_eq!(merge("V o l u m e 23, N u m b e r 1", "Volume 23, Number 1", 0.98, &lx), "Volume 23, Number 1");
        let m = merge("Y~t Wt,bl Wt,b2", "∑, wt,b, wt,b2", 0.67, &lx);
        assert_eq!(m, "Y~t Wt,bl Wt,b2");
    }

    #[test]
    fn a_good_layer_stays() {
        let m = merge("no boundary is marked there.", "no boundarv is rnarked there.", 0.8, &lx());
        assert_eq!(m, "no boundary is marked there.");
    }

    #[test]
    fn code_names_and_urls_stay() {
        let lx = lx();
        for (l, o) in [
            ("http://sourceforge.net/projects/djvu/. Throughout", "http:/sourceforge.net/projects/djvu/. Throughout"),
            ("composed of a \"FORM:DJVM\" whose", "composed of a\"FORM:DJVM\" whose"),
            ("BYTE[length] The data", "BY TE[length] The data"),
            ("IW44 data used", "1W44 data used"),
        ] {
            assert_eq!(merge(l, o, 0.97, &lx), l);
        }
        assert!(!suspicious("IW44 is the field", &lx));
        assert!(suspicious("the field of12 texts", &lx));
    }

    #[test]
    fn no_word_lost_no_split_name() {
        let lx = lx();
        let m = merge("b1b3b5b7b9, b1 being the boundary", "b1b3bsb7b, b being the boundary", 0.95, &lx);
        assert!(m.contains(" b1 "), "{m}");
        assert_eq!(merge("The Z´-Coder for the", "The Z' -Coder for the", 0.97, &lx), "The Z´-Coder for the");
    }

    #[test]
    fn nothing_dropped() {
        let lx = lx();
        // the OCR missed the numbers: the layer stays
        assert_eq!(merge("the depth score 0.95 for 12 texts", "the depth score for texts", 0.97, &lx), "the depth score 0.95 for 12 texts");
        assert_eq!(merge("x y z = 1", "xyz = 1", 0.97, &lx), "x y z = 1");
        assert_eq!(keeps("of12 texts", "of 12 texts"), true);
        assert_eq!(keeps("is a 5 field", "is a field"), false);
        assert_eq!(keeps("discrete steps.33", "discrete steps.*"), false);
        let lx2 = Lexicon::from_words(&["the", "fit", "between", "fitted", "been"]);
        assert_eq!(merge("the it f between", "the it between", 0.97, &lx2), "the fit between");
        assert_eq!(merge("been itted f", "been fited", 0.97, &lx2), "been fitted");
    }

    #[test]
    fn ligatures_back() {
        let lx = Lexicon::from_words(&["beneficial", "specific", "configuration", "fixed", "first", "flow", "flanked", "floating", "the", "ran", "set"]);
        assert_eq!(ligatures("may be benefi cial.", &lx), "may be beneficial.");
        assert_eq!(ligatures("used specifi c corpora", &lx), "used specific corpora");
        assert_eq!(ligatures("cally, the", &Lexicon::from_words(&["calf"])), "cally, the");
        assert_eq!(ligatures("the con guration", &lx), "the configuration");
        assert_eq!(ligatures("for any xed offset, the rst", &lx), "for any fixed offset, the first");
        assert_eq!(ligatures("leftward filow; filoating", &lx), "leftward flow; floating");
        assert_eq!(ligatures("smali filanked", &lx), "smali flanked");
        assert_eq!(ligatures("single-precision fi oating-point", &Lexicon::from_words(&["floating", "point", "single", "precision"])), "single-precision floating-point");
        assert_eq!(ligatures("a fi", &Lexicon::from_words(&["fl"])), "a fi");
        assert_eq!(ligatures("to over-fi tting.", &Lexicon::from_words(&["over", "fl", "fitting"])), "to over-fitting.");
        assert_eq!(ligatures("they ran a set of d n", &lx), "they ran a set of d n");
        assert_eq!(ligatures("be hung from", &Lexicon::from_words(&["huffing", "be", "from"])), "be hung from");
    }
}
