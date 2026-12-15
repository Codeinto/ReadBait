//! Navigation in cards: site menus and link-only tables of contents.
//!
//! Works on the card's markdown line by line. A *link line* is a line that is
//! (almost) nothing but links: list markers, separators (`|`, `·`, `›`…),
//! emphasis and HTML tags around them do not count, at most 3 letters or
//! digits of other text may remain. Image links (badges, gallery pictures)
//! are not navigation.
//!
//! * `menu`: >= 70 % of the card's lines are *nav lines* (link lines with short
//!   link texts, <= 40 chars / 6 words, pointing to web addresses: `://`, `/…`
//!   or `[text][ref]`) and there are >= 4 such links. Site menus, breadcrumbs,
//!   footers, "See also" lists.
//! * `toc`: >= 70 % of the lines are link lines pointing inside the document
//!   (`#anchor`, `chapter3.html`) and there are >= 4 of them: the linked table
//!   of contents of an e-book. A book's contents is not junk; it only gets the
//!   same mark as a dotted contents page.
//!
//! Tables (`| … |`), headings and code are not looked at.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Menu,
    Toc,
}

/// Per-card counts.
#[derive(Debug, Default, Clone, Copy)]
pub struct Stats {
    pub lines: usize,     // content lines looked at
    pub nav: usize,       // nav lines (short web links)
    pub nav_links: usize, // links in them
    pub toc: usize,       // link lines pointing inside the document
    pub nav_run: usize,   // longest run of consecutive nav lines
}

impl Stats {
    pub fn kind(&self) -> Option<Kind> {
        let n = self.lines.max(1) as f64;
        if self.nav as f64 >= 0.7 * n && self.nav_links >= 4 {
            Some(Kind::Menu)
        } else if self.toc >= 4 && (self.toc + self.nav) as f64 >= 0.7 * n && self.toc > self.nav {
            Some(Kind::Toc)
        } else {
            None
        }
    }
}

struct Link<'a> {
    text: String,
    target: &'a str, // "" for a reference link
    image: bool,
}

const SEPS: &[char] = &['|', '·', '•', '›', '»', '/', '>', '<', ',', ';', ':', '–', '—', '-', '*', '_', '+', '\\', '(', ')'];

pub fn stats(md: &str) -> Stats {
    let mut st = Stats::default();
    let mut run = 0;
    let mut fence = false;
    for raw in md.lines() {
        let l = raw.trim();
        if l.starts_with("```") || l.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence || l.starts_with('#') || l.starts_with('|') || raw.starts_with("    ") {
            continue;
        }
        let body = strip_tags(l);
        if !body.chars().any(char::is_alphanumeric) {
            continue; // empty, separators, html-only lines
        }
        st.lines += 1;
        let body = strip_list_marker(body.trim());
        let (links, rest) = match ref_def(body) {
            Some(k) => (vec![k], String::new()),
            None => links(body),
        };
        let real: Vec<&Link> = links.iter().filter(|k| !k.image).collect();
        let residue = rest.chars().filter(|c| c.is_alphanumeric()).count();
        let mut is_nav = false;
        if !real.is_empty() && residue <= 3 {
            let web = real.iter().all(|k| k.target.is_empty() || k.target.contains("://") || k.target.starts_with('/'));
            let short = real.iter().all(|k| k.text.chars().count() <= 40 && k.text.split_whitespace().count() <= 6);
            if web && short {
                is_nav = true;
                st.nav += 1;
                st.nav_links += real.len();
            } else if !web {
                st.toc += 1;
            }
        }
        run = if is_nav { run + 1 } else { 0 };
        st.nav_run = st.nav_run.max(run);
    }
    st
}

/// `[label]: https://…` — a link reference definition (markdown shows nothing
/// for it; a block of them is a bare list of links).
fn ref_def(s: &str) -> Option<Link<'_>> {
    let close = match_bracket(s, 0, b'[', b']').filter(|_| s.starts_with('['))?;
    let target = s[close + 1..].strip_prefix(':')?.split_whitespace().next()?;
    Some(Link { text: s[1..close].to_string(), target, image: false })
}

/// Removes `<…>` HTML tags.
fn strip_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(a) = rest.find('<') {
        out.push_str(&rest[..a]);
        match rest[a..].find('>') {
            Some(b) if rest[a + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || c == '/' || c == '!') => {
                rest = &rest[a + b + 1..];
            }
            _ => {
                out.push('<');
                rest = &rest[a + 1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn strip_list_marker(s: &str) -> &str {
    for m in ["- ", "* ", "+ "] {
        if let Some(r) = s.strip_prefix(m) {
            return r.trim_start();
        }
    }
    let d = s.bytes().take_while(u8::is_ascii_digit).count();
    if d > 0 && d < 4 && s[d..].starts_with(['.', ')']) && s[d + 1..].starts_with(' ') {
        return s[d + 1..].trim_start();
    }
    s
}

/// Links of a line and the line without them. Handles `[text](url "title")`,
/// `[text][ref]`, `![img](…)` and one level of brackets inside the text
/// (`[![badge]][ref]`).
fn links(s: &str) -> (Vec<Link<'_>>, String) {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut rest = String::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'[' && (i == 0 || b[i - 1] != b'\\') {
            if let Some(close) = match_bracket(s, i, b'[', b']') {
                let image = i > 0 && b[i - 1] == b'!';
                let inner = &s[i + 1..close];
                let after = close + 1;
                let target = if after < b.len() && b[after] == b'(' {
                    match_bracket(s, after, b'(', b')').map(|e| (s[after + 1..e].split_whitespace().next().unwrap_or(""), e + 1))
                } else if after < b.len() && b[after] == b'[' {
                    match_bracket(s, after, b'[', b']').map(|e| ("", e + 1))
                } else {
                    None
                };
                if let Some((target, end)) = target {
                    if image {
                        rest.pop(); // the '!'
                    }
                    let text: String = strip_tags(inner).chars().filter(|c| !matches!(c, '*' | '_' | '\\' | '`')).collect();
                    let image = image || inner.trim_start().starts_with('!') || inner.contains("{{img:");
                    out.push(Link { text: text.split_whitespace().collect::<Vec<_>>().join(" "), target, image });
                    i = end;
                    continue;
                }
            }
        }
        let c = s[i..].chars().next().unwrap();
        if !SEPS.contains(&c) {
            rest.push(c);
        }
        i += c.len_utf8();
    }
    (out, rest)
}

fn match_bracket(s: &str, open: usize, o: u8, c: u8) -> Option<usize> {
    let b = s.as_bytes();
    let mut depth = 0;
    for (k, &x) in b.iter().enumerate().skip(open) {
        if x == b'\\' {
            continue;
        }
        if x == o && (k == open || b[k - 1] != b'\\') {
            depth += 1;
        } else if x == c && b[k - 1] != b'\\' {
            depth -= 1;
            if depth == 0 {
                return Some(k);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(s: &str) -> Option<Kind> {
        stats(s).kind()
    }

    #[test]
    fn menus() {
        let site = "* [Главная](https://site.ru/)\n* [О нас](https://site.ru/about)\n* [Блог](/blog)\n* [Контакты](/contacts)\n";
        assert_eq!(kind(site), Some(Kind::Menu));
        let inline = "[Главная](/) | [Новости](/news) | [Статьи](/articles) | [О нас](/about)";
        assert_eq!(kind(inline), Some(Kind::Menu));
        let crumbs = "[Home](https://x.org/) › [Docs](https://x.org/docs) › [API](https://x.org/docs/api) › [Card](https://x.org/docs/api/card)";
        assert_eq!(kind(crumbs), Some(Kind::Menu));
        let kbd = "**[<kbd> <br> Install <br> </kbd>][Install]**\n**[<kbd> <br> Quick Start <br> </kbd>][Quick Start]**\n**[<kbd> Configure </kbd>][Configure]**\n**[<kbd> Contribute </kbd>][Contribute]**";
        assert_eq!(kind(kbd), Some(Kind::Menu));
        let defs = "[Pull Requests]: https://github.com/x/y/pulls\n[Issues]: https://github.com/x/y/issues\n[Todo]: https://github.com/x/y/projects\n\n[Install]: https://wiki.x.org/install";
        assert_eq!(kind(defs), Some(Kind::Menu));
    }

    #[test]
    fn not_menus() {
        let prose = "Hyprland is a [compositor](https://h.org) that does not sacrifice on its looks, and it has [plugins](https://p.org), [IPC](https://i.org) and [more](https://m.org).";
        assert_eq!(kind(prose), None);
        let badges = "[![Badge Workflow]][Workflow]\n[![Badge License]][License]\n![Badge Language]\n[![Badge Issues]][Issues]";
        assert_eq!(kind(badges), None);
        let table = "| [a](https://a) | [b](https://b) |\n| --- | --- |\n| [c](https://c) | [d](https://d) |\n| [e](https://e) | [f](https://f) |";
        assert_eq!(kind(table), None);
        let math = "Recurrent O(k · n · d2)\nConvolutional O(r · n · d)";
        assert_eq!(kind(math), None);
        let notes = "1.  [↑](#cite_ref-1) A long footnote about the history of the format.\n2.  [↑](#cite_ref-2) Another one with real words in it.";
        assert_eq!(kind(notes), None);
    }

    #[test]
    fn book_contents() {
        let toc = "[1\\. Madmen in the Halls](c01.htm)\n\n[2\\. The Cost of Pressure](c02.htm)\n\n[Part Two: LOST](p02.htm)\n\n[3\\. Overtime](c03.htm)";
        assert_eq!(kind(toc), Some(Kind::Toc));
        let long = "### Contents\n\n[INTRODUCTION AND PLAN OF THE WORK.](part0001.html#chap01)\n\n[BOOK I. OF THE CAUSES OF IMPROVEMENT IN THE PRODUCTIVE POWERS OF LABOUR.](part0002.html#chap02)\n\n[CHAPTER I. OF THE DIVISION OF LABOUR.](part0003.html#chap03)\n\n[CHAPTER II. OF THE PRINCIPLE](part0004.html#chap04)";
        assert_eq!(kind(long), Some(Kind::Toc));
    }

    /// Survey of the real cards (prints counts and examples; skipped without data).
    #[test]
    fn survey() {
        #[derive(serde::Deserialize)]
        struct F {
            sources: Vec<S>,
            cards: Vec<C>,
        }
        #[derive(serde::Deserialize)]
        struct S {
            name: String,
            text_file: String,
            kind: String,
        }
        #[derive(serde::Deserialize)]
        struct C {
            id: usize,
            source: String,
            start: usize,
            end: usize,
            layer: String,
        }
        let Ok(b) = std::fs::read("out/cards.json") else { return };
        let f: F = serde_json::from_slice(&b).unwrap();
        let texts: std::collections::HashMap<&str, (String, bool)> = f
            .sources
            .iter()
            .map(|s| (s.name.as_str(), (std::fs::read_to_string(&s.text_file).unwrap_or_default(), s.kind == "code")))
            .collect();
        let (mut menu, mut toc, mut part) = (vec![], vec![], vec![]);
        for c in f.cards.iter().filter(|c| c.layer == "feed") {
            let (t, code) = &texts[c.source.as_str()];
            if *code {
                continue;
            }
            let st = stats(&t[c.start..c.end]);
            match st.kind() {
                Some(Kind::Menu) => menu.push((c.id, &c.source)),
                Some(Kind::Toc) => toc.push((c.id, &c.source)),
                None if st.nav_run >= 3 => part.push((c.id, &c.source, st.nav_run, st.lines)),
                None => {}
            }
        }
        eprintln!("menu {}: {menu:?}\ntoc {}: {toc:?}\nmenu inside a card {}: {part:?}", menu.len(), toc.len(), part.len());
    }
}
