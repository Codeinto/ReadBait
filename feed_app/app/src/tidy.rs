//! Display-time tidying of a card's markdown: long runs of separator
//! characters are shortened. Only what is shown changes: `text.md`, the byte
//! offsets in feed.json and the cards stay as they are.
//!
//! * a run of 4+ `- = — – · •` → 3 of them (a line of only `-`/`=` stays a
//!   rule / heading underline, as in markdown any length >= 3 means the same);
//! * 4+ dots (leaders: `Январь .......... -18,9`) → `…`;
//! * 4+ `_` (form blanks `Фамилия ________`) → `\_\_\_`;
//! * table rows (`| … |`): runs of spaces → one space (cells are trimmed
//!   anyway; a card cut in the middle of a table shows the rows as text).
//!
//! Not touched: code sources (the caller skips them), fenced and indented
//! code, lines with inline code, `*` `+` `#` `~` (markdown syntax), spaces
//! outside tables.

pub fn separators(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut fence: Option<&str> = None;
    for (k, line) in md.split('\n').enumerate() {
        if k > 0 {
            out.push('\n');
        }
        let t = line.trim_start();
        if let Some(f) = fence {
            if t.starts_with(f) {
                fence = None;
            }
            out.push_str(line);
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = Some(&t[..3]);
            out.push_str(line);
            continue;
        }
        if line.starts_with("    ") || line.starts_with('\t') || line.contains('`') {
            out.push_str(line);
            continue;
        }
        tidy_line(line, t.starts_with('|'), &mut out);
    }
    out
}

fn tidy_line(line: &str, table: bool, out: &mut String) {
    let cs: Vec<char> = line.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        let mut j = i + 1;
        while j < cs.len() && cs[j] == c {
            j += 1;
        }
        let n = j - i;
        let escaped = i > 0 && cs[i - 1] == '\\';
        match c {
            ' ' if table && n > 1 => out.push(' '),
            '-' | '=' | '—' | '–' | '·' | '•' if n >= 4 && !escaped => (0..3).for_each(|_| out.push(c)),
            '.' if n >= 4 && !escaped => out.push('…'),
            '_' if n >= 4 && !escaped => out.push_str("\\_\\_\\_"),
            _ => cs[i..j].iter().for_each(|&x| out.push(x)),
        }
        i = j;
    }
}

#[cfg(test)]
mod tests {
    use super::separators as s;

    #[test]
    fn runs() {
        assert_eq!(s(" ------------------------------"), " ---");
        assert_eq!(s("Январь .......... -18,9 ........... -11,0"), "Январь … -18,9 … -11,0");
        assert_eq!(s("Контактное лицо __________ тел."), "Контактное лицо \\_\\_\\_ тел.");
        assert_eq!(s("Title\n=========="), "Title\n===");
        assert_eq!(s("<!----------{ Thanks }---------->"), "<!---{ Thanks }--->");
        assert_eq!(s("| ------------ | ---------- |"), "| --- | --- |");
        assert_eq!(s("| Markdown        |    x   |"), "| Markdown | x |");
        assert_eq!(s("Wait... what? -- yes --- no"), "Wait... what? -- yes --- no");
    }

    #[test]
    fn untouched() {
        for t in [
            "```\n------------\n```",
            "    indented ........ code",
            "use `a____b` here",
            "#### Heading",
            "**** stars ++++ plus",
            "£   s   d         £   s   d",
            "x\\.\\.\\.\\.y",
        ] {
            assert_eq!(s(t), t);
        }
    }
}

/// Survey of the real feed: how many cards change and how much (skipped without data).
#[cfg(test)]
#[test]
fn survey() {
    let Ok(mut lib) = crate::data::Library::load(std::path::Path::new("../../cards_proto/out/feed.json")) else { return };
    let (mut changed, mut saved, mut ex) = (0, 0, Vec::new());
    let mut empty = Vec::new();
    let mut texts = std::collections::HashMap::new();
    for ix in 0..lib.feed.cards.len() {
        let c = &lib.feed.cards[ix];
        let (s, start, end, t) = (c.s, c.start, c.end, c.t);
        if lib.feed.sources[s].kind == "code" {
            continue;
        }
        let raw = texts.entry(s).or_insert_with(|| std::fs::read_to_string(&lib.feed.sources[s].text_file).unwrap());
        let raw = raw[start..end].to_string();
        let (md, chars) = lib.body(ix);
        let n0 = raw.chars().count();
        if chars != n0 {
            changed += 1;
            saved += n0 - chars;
            if ex.len() < 12 {
                ex.push((lib.feed.cards[ix].id, lib.feed.sources[s].name.clone(), n0, chars));
            }
        }
        let letters = md
            .split("](")
            .enumerate()
            .map(|(k, p)| if k == 0 { p } else { p.split_once(')').map_or(p, |x| x.1) })
            .collect::<String>()
            .chars()
            .filter(|c| c.is_alphanumeric())
            .count();
        if letters < 40 && t == 0 {
            empty.push((lib.feed.cards[ix].id, lib.feed.sources[s].name.clone(), letters));
        }
    }
    eprintln!("tidy: {changed} cards changed, {saved} chars less; examples (id, source, chars before, after): {ex:?}");
    eprintln!("unlabelled cards with < 40 letters after tidy: {} {empty:?}", empty.len());
}
