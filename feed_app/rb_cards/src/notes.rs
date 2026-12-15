//! Footnotes at the cutting stage. A Markdown definition `[^id]: text` (FB2,
//! DOCX and EPUB conversions write their notes so) is kept as a range of the
//! source text, in the source's notes list, and taken out of the feed. The
//! reference `[^id]` stays in the card text; the reader shows it as a number.

use serde::{Deserialize, Serialize};

/// One footnote: its id (`n_1` of `[^n_1]`) and its text, `start..end` bytes of text.md.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Note {
    pub id: String,
    pub start: usize,
    pub end: usize,
}

/// A definition line `[^id]: …`: its id and the byte where its text starts.
fn def_head(line: &str) -> Option<(&str, usize)> {
    let rest = line.strip_prefix("[^")?;
    let close = rest.find("]:")?;
    let id = &rest[..close];
    if id.is_empty() || id.chars().any(|c| c.is_whitespace() || c == '[' || c == ']') {
        return None;
    }
    let after = 2 + close + 2;
    let pad = line[after..].len() - line[after..].trim_start().len();
    Some((id, after + pad))
}

/// A line of `---`, `***`, `___` or `* * *` (a thematic break).
fn is_break(line: &str) -> bool {
    let t: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    t.len() >= 3 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '*') || t.chars().all(|c| c == '_'))
}

/// The notes of `text` and the byte ranges their definitions take, to be kept
/// out of the feed (a break line right before a run of definitions goes with them).
pub fn find(text: &str) -> (Vec<Note>, Vec<(usize, usize)>) {
    struct Open {
        id: String,
        def: usize,  // the definition's first byte
        body: usize, // its text's first byte
        end: usize,  // its text's end (last non-blank line)
    }
    let mut notes = Vec::new();
    let mut blocks: Vec<(usize, usize)> = Vec::new();
    let mut finish = |o: Open, upto: usize, notes: &mut Vec<Note>| {
        let end = o.body + text[o.body..o.end].trim_end().len();
        notes.push(Note { id: o.id, start: o.body, end });
        match blocks.last_mut() {
            Some(b) if b.1 == o.def => b.1 = upto,
            _ => blocks.push((o.def, upto)),
        }
    };
    let mut cur: Option<Open> = None;
    let mut in_fence = false;
    let mut blank = false;
    let mut pos = 0;
    for line in text.split_inclusive('\n') {
        let t = line.trim_end_matches(['\n', '\r']);
        let fence = {
            let s = t.trim_start();
            s.starts_with("```") || s.starts_with("~~~")
        };
        if in_fence {
            in_fence = !fence;
        } else if let Some((id, b)) = def_head(t) {
            if let Some(o) = cur.take() {
                finish(o, pos, &mut notes);
            }
            cur = Some(Open { id: id.to_owned(), def: pos, body: pos + b, end: pos + t.len() });
        } else if let Some(o) = &mut cur {
            let indented = t.starts_with("    ") || t.starts_with('\t');
            if t.trim().is_empty() {
            } else if (!blank || indented) && !fence {
                o.end = pos + t.len();
            } else if let Some(o) = cur.take() {
                finish(o, pos, &mut notes);
            }
            in_fence = fence && cur.is_none();
        } else {
            in_fence = fence;
        }
        blank = t.trim().is_empty();
        pos += line.len();
    }
    if let Some(o) = cur.take() {
        finish(o, text.len(), &mut notes);
    }
    // the `---` that the converters put before the notes goes with them
    for b in &mut blocks {
        let before = text[..b.0].trim_end();
        let ls = before.rfind('\n').map_or(0, |i| i + 1);
        if is_break(&before[ls..]) {
            b.0 = ls;
        }
    }
    (notes, blocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fb2_notes_after_a_break() {
        let text = "Гнев, богиня[^n_1], воспой.\n\nДалее текст[^n_2].\n\n---\n\n[^n_1]: Муза.\n\n[^n_2]: Вторая\nстрока.\n\n";
        let (notes, blocks) = find(text);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].id, "n_1");
        assert_eq!(&text[notes[0].start..notes[0].end], "Муза.");
        assert_eq!(&text[notes[1].start..notes[1].end], "Вторая\nстрока.");
        assert_eq!(blocks.len(), 1);
        assert_eq!(&text[..blocks[0].0], "Гнев, богиня[^n_1], воспой.\n\nДалее текст[^n_2].\n\n");
        assert_eq!(blocks[0].1, text.len());
    }

    #[test]
    fn inline_definition_and_fences() {
        let text = "Para[^a].\n\n[^a]: Note a.\n    indented more.\n\nNext para.\n\n```\n[^x]: not a note\n```\n";
        let (notes, blocks) = find(text);
        assert_eq!(notes.len(), 1);
        assert_eq!(&text[notes[0].start..notes[0].end], "Note a.\n    indented more.");
        assert_eq!(&text[blocks[0].0..blocks[0].1], "[^a]: Note a.\n    indented more.\n\n");
    }
}
