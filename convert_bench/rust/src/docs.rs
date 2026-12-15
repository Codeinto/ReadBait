//! Non-PDF engines: EPUB (rbook), FB2 (quick-xml), DOCX (zip + quick-xml),
//! HTML (htmd / html2md / dom_smoothie), TXT (chardetng + encoding_rs).
use crate::out::Out;
use anyhow::{Context, Result, anyhow};
use quick_xml::events::Event;
use regex::Regex;
use std::collections::HashMap;
use std::io::Read;
use std::path::Path;
use std::sync::LazyLock;

#[derive(Clone, Copy, PartialEq)]
pub enum H2M {
    Htmd,
    Html2md,
}

static IMG_TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?is)<(?:img|image)\b[^>]*>"#).unwrap());
static SRC_ATTR: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?is)\b(?:src|xlink:href|href)\s*=\s*(?:"([^"]*)"|'([^']*)')"#).unwrap());
static DROP_TAGS: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?is)<(script|style|noscript|template)\b.*?</(script|style|noscript|template)\s*>").unwrap());

/// Replace every <img>/<image> with a paragraph holding the placeholder token.
pub fn tokenize_imgs(html: &str, out: &mut Out, mut resolve: impl FnMut(&str) -> Option<Vec<u8>>) -> String {
    let html = DROP_TAGS.replace_all(html, "");
    IMG_TAG
        .replace_all(&html, |c: &regex::Captures| {
            let tag = &c[0];
            let src = SRC_ATTR
                .captures(tag)
                .map(|m| m.get(1).or(m.get(2)).map(|x| x.as_str()).unwrap_or("").to_string())
                .unwrap_or_default();
            let src = html_unescape(&src);
            let tok = match resolve(&src) {
                Some(bytes) => out.save_bytes(&bytes, &src).unwrap_or_else(|_| out.missing(&src)),
                None => out.missing(&src),
            };
            format!("<p>{tok}</p>")
        })
        .into_owned()
}

fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&").replace("&quot;", "\"").replace("&#39;", "'").replace("&lt;", "<").replace("&gt;", ">")
}

pub fn html_to_md(html: &str, which: H2M) -> Result<String> {
    Ok(match which {
        H2M::Htmd => {
            let conv = htmd::HtmlToMarkdown::builder()
                .options(htmd::options::Options {
                    heading_style: htmd::options::HeadingStyle::Atx,
                    code_block_style: htmd::options::CodeBlockStyle::Fenced,
                    ..Default::default()
                })
                .skip_tags(vec!["script", "style", "head", "nav", "noscript"])
                .build();
            conv.convert(html)?
        }
        #[cfg(feature = "html2md")]
        H2M::Html2md => html2md::parse_html(html),
        #[cfg(not(feature = "html2md"))]
        H2M::Html2md => htmd::convert(html)?,
    })
}

fn resolve_rel(base_dir: &str, src: &str) -> String {
    let src = src.split(['#', '?']).next().unwrap_or("");
    let src = percent_encoding::percent_decode_str(src).decode_utf8_lossy().into_owned();
    let mut parts: Vec<&str> = if src.starts_with('/') { vec![] } else { base_dir.split('/').filter(|s| !s.is_empty()).collect() };
    for p in src.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            x => parts.push(x),
        }
    }
    parts.join("/")
}

// ---------------------------------------------------------------- EPUB
pub fn epub(path: &Path, out: &mut Out, which: H2M) -> Result<String> {
    let epub = rbook::Epub::open(path).map_err(|e| anyhow!("rbook: {e}"))?;
    let mut md = String::new();
    for data in epub.reader() {
        let data = data.map_err(|e| anyhow!("rbook reader: {e}"))?;
        let href = data.manifest_entry().href().as_str().to_string();
        let dir = href.rsplit_once('/').map(|x| x.0).unwrap_or("").to_string();
        let html = tokenize_imgs(data.content(), out, |src| {
            if src.starts_with("data:") || src.starts_with("http") {
                return None;
            }
            let p = resolve_rel(&dir, src);
            epub.read_resource_bytes(format!("/{p}").as_str())
                .or_else(|_| epub.read_resource_bytes(p.as_str()))
                .ok()
        });
        md.push_str(&html_to_md(&html, which)?);
        md.push_str("\n\n");
    }
    Ok(md)
}

// ---------------------------------------------------------------- HTML
#[derive(Clone, Copy, PartialEq)]
pub enum HtmlMode {
    Full,
    Readability,
}

pub fn html(path: &Path, out: &mut Out, which: H2M, mode: HtmlMode) -> Result<String> {
    let bytes = std::fs::read(path)?;
    let text = decode_html(&bytes);
    let dir = path.parent().unwrap().to_path_buf();
    let (title, body) = match mode {
        HtmlMode::Full => (None, text),
        HtmlMode::Readability => {
            let mut r = dom_smoothie::Readability::new(text.as_str(), None, None).map_err(|e| anyhow!("{e:?}"))?;
            let a = r.parse().map_err(|e| anyhow!("readability: {e:?}"))?;
            (Some(a.title.clone()), a.content.to_string())
        }
    };
    let body = tokenize_imgs(&body, out, |src| {
        if src.starts_with("http") || src.starts_with("//") || src.starts_with("data:") {
            return None;
        }
        let rel = percent_encoding::percent_decode_str(src.split(['#', '?']).next().unwrap_or("")).decode_utf8_lossy().into_owned();
        std::fs::read(dir.join(rel)).ok()
    });
    let mut md = String::new();
    if let Some(t) = title.filter(|t| !t.is_empty()) {
        md.push_str(&format!("# {t}\n\n"));
    }
    md.push_str(&html_to_md(&body, which)?);
    Ok(md)
}

fn decode_html(bytes: &[u8]) -> String {
    // honour <meta charset>, else detect
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]).to_lowercase();
    if let Some(i) = head.find("charset=") {
        let rest = &head[i + 8..];
        let name: String = rest.trim_start_matches(['"', '\'']).chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect();
        if let Some(enc) = encoding_rs::Encoding::for_label(name.as_bytes()) {
            return enc.decode(bytes).0.into_owned();
        }
    }
    decode_text(bytes).0
}

// ---------------------------------------------------------------- TXT / code
pub fn decode_text(bytes: &[u8]) -> (String, &'static str) {
    if let Some((enc, bom)) = encoding_rs::Encoding::for_bom(bytes) {
        return (enc.decode_without_bom_handling(&bytes[bom..]).0.into_owned(), enc.name());
    }
    if std::str::from_utf8(bytes).is_ok() {
        return (String::from_utf8(bytes.to_vec()).unwrap(), "UTF-8");
    }
    let mut det = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    det.feed(bytes, true);
    let enc = det.guess(None, chardetng::Utf8Detection::Allow);
    (enc.decode(bytes).0.into_owned(), enc.name())
}

pub fn txt(path: &Path, out: &mut Out) -> Result<String> {
    let bytes = std::fs::read(path)?;
    let (s, enc) = decode_text(&bytes);
    out.notes.push(format!("detected encoding: {enc}"));
    Ok(s.replace("\r\n", "\n").replace('\r', "\n"))
}

// ---------------------------------------------------------------- FB2

/// True when `path` is a ZIP archive containing at least one `.fb2` file.
pub fn zip_has_fb2(path: &Path) -> bool {
    let Ok(f) = std::fs::File::open(path) else { return false };
    let Ok(mut z) = zip::ZipArchive::new(f) else { return false };
    for i in 0..z.len() {
        if let Ok(entry) = z.by_index(i)
            && let Ok(name) = entry.name()
            && name.to_lowercase().ends_with(".fb2")
        {
            return true;
        }
    }
    false
}

fn read_fb2_bytes(path: &Path) -> Result<Vec<u8>> {
    let raw = std::fs::read(path)?;
    // Unpack `.fb2.zip` or ZIP-compressed `.fb2` transparently
    if raw.starts_with(b"PK\x03\x04") {
        let mut z = zip::ZipArchive::new(std::io::Cursor::new(&raw))?;
        let mut idx = None;
        for i in 0..z.len() {
            if let Ok(e) = z.by_index(i)
                && let Ok(name) = e.name()
            {
                let n = name.to_lowercase();
                if n.ends_with(".fb2") || n.ends_with(".xml") {
                    idx = Some(i);
                    break;
                }
            }
        }
        let i = idx.unwrap_or(0);
        if i < z.len() {
            let mut entry = z.by_index(i)?;
            let mut buf = Vec::new();
            std::io::Read::read_to_end(&mut entry, &mut buf)?;
            return Ok(buf);
        }
    }
    Ok(raw)
}

pub fn fb2(path: &Path, out: &mut Out) -> Result<String> {
    let bytes = read_fb2_bytes(path)?;
    // FB2 declares its encoding in the XML prolog (single or double quotes); fall back to chardetng
    let text = {
        let head = String::from_utf8_lossy(&bytes[..bytes.len().min(300)]).to_lowercase();
        let declared = head
            .split("encoding=")
            .nth(1)
            .and_then(|r| {
                let q = r.chars().next()?;
                if q == '"' || q == '\'' {
                    r[1..].split(q).next()
                } else {
                    None
                }
            })
            .and_then(|l| encoding_rs::Encoding::for_label(l.trim().as_bytes()));
        match declared {
            Some(enc) => enc.decode(&bytes).0.into_owned(),
            None => decode_text(&bytes).0,
        }
    };
    // pass 1: binaries
    let mut binaries: HashMap<String, Vec<u8>> = HashMap::new();
    {
        let mut r = quick_xml::Reader::from_str(&text);
        r.config_mut().check_end_names = false;
        let mut cur: Option<String> = None;
        loop {
            match r.read_event() {
                Ok(Event::Start(e)) if e.local_name().as_ref() == "binary" => {
                    cur = e
                        .attributes()
                        .flatten()
                        .find(|a| a.key.local_name().as_ref() == "id")
                        .map(|a| a.value.into_owned());
                }
                Ok(Event::Text(t)) => {
                    if let Some(id) = cur.take() {
                        let b64: String = t.as_ref().chars().filter(|c| !c.is_whitespace()).collect();
                        use base64::Engine;
                        if let Ok(b) = base64::engine::general_purpose::STANDARD.decode(b64) {
                            binaries.insert(id, b);
                        }
                    }
                }
                Ok(Event::Eof) => break,
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    // pass 2: bodies
    let mut r = quick_xml::Reader::from_str(&text);
    r.config_mut().check_end_names = false;
    let mut md = String::new();
    let mut notes = String::new();
    let mut stack: Vec<String> = Vec::new();
    let mut section_depth = 0usize;
    let mut in_notes_body = false;
    let mut note_id: Option<String> = None;
    let mut buf = String::new(); // current block text
    let mut in_title = false;
    let mut in_binary = false;
    let mut in_description = false;
    let emit = |buf: &mut String, target: &mut String, prefix: &str| {
        let t = buf.replace("****", "").split_whitespace().collect::<Vec<_>>().join(" ");
        let t = if t.chars().all(|c| c == '*') { String::new() } else { t };
        if !t.is_empty() {
            target.push_str(prefix);
            target.push_str(&t);
            target.push_str("\n\n");
        }
        buf.clear();
    };
    loop {
        let ev = match r.read_event() {
            Ok(e) => e,
            Err(_) => break,
        };
        match ev {
            Event::Start(e) => {
                let name = e.local_name().as_ref().to_owned();
                match name.as_str() {
                    "description" => in_description = true,
                    "binary" => in_binary = true,
                    "body" => {
                        in_notes_body = e.attributes().flatten().any(|a| a.key.local_name().as_ref() == "name" && a.value.as_ref() == "notes");
                    }
                    "section" => {
                        section_depth += 1;
                        if in_notes_body {
                            note_id = e
                                .attributes()
                                .flatten()
                                .find(|a| a.key.local_name().as_ref() == "id")
                                .map(|a| a.value.into_owned());
                            if let Some(id) = &note_id {
                                notes.push_str(&format!("[^{id}]: "));
                            }
                        }
                    }
                    "title" => in_title = true,
                    "emphasis" => buf.push('*'),
                    "strong" => buf.push_str("**"),
                    "a" => {
                        let href = e.attributes().flatten().find(|a| a.key.local_name().as_ref() == "href").map(|a| a.value.into_owned());
                        let is_note = e.attributes().flatten().any(|a| a.key.local_name().as_ref() == "type" && a.value.as_ref() == "note");
                        if let (true, Some(h)) = (is_note, href) {
                            buf.push_str(&format!("[^{}]", h.trim_start_matches('#')));
                            stack.push("note-a".into());
                            continue;
                        }
                    }
                    _ => {}
                }
                stack.push(name);
            }
            Event::Empty(e) => {
                let name = e.local_name();
                if name.as_ref() == "image" && !in_description {
                    let href = e.attributes().flatten().find(|a| a.key.local_name().as_ref() == "href").map(|a| a.value.into_owned()).unwrap_or_default();
                    let id = href.trim_start_matches('#');
                    let tok = match binaries.get(id) {
                        Some(b) => out.save_bytes(b, id)?,
                        None => out.missing(&href),
                    };
                    md.push_str(&tok);
                    md.push_str("\n\n");
                } else if name.as_ref() == "empty-line" {
                    // paragraph break only
                }
            }
            Event::Text(t) => {
                if in_binary || in_description {
                    continue;
                }
                if stack.last().map(|s| s == "note-a").unwrap_or(false) {
                    continue; // the visible note label ("1") is replaced by [^id]
                }
                let s = quick_xml::escape::unescape(t.as_ref()).map(|c| c.into_owned()).unwrap_or_else(|_| t.as_ref().to_owned());
                buf.push_str(&s);
            }
            Event::GeneralRef(g) => {
                let ch = match g.as_ref() {
                    "amp" => "&".to_string(),
                    "lt" => "<".into(),
                    "gt" => ">".into(),
                    "quot" => "\"".into(),
                    "apos" => "'".into(),
                    "nbsp" => " ".into(),
                    "mdash" => "—".into(),
                    "ndash" => "–".into(),
                    "laquo" => "«".into(),
                    "raquo" => "»".into(),
                    "hellip" => "…".into(),
                    n if n.starts_with("#x") => u32::from_str_radix(&n[2..], 16).ok().and_then(char::from_u32).map(String::from).unwrap_or_default(),
                    n if n.starts_with('#') => n[1..].parse().ok().and_then(char::from_u32).map(String::from).unwrap_or_default(),
                    _ => String::new(),
                };
                if !in_binary && !in_description {
                    buf.push_str(&ch);
                }
            }
            Event::End(e) => {
                let name = e.local_name().as_ref().to_owned();
                let top = stack.pop().unwrap_or_default();
                match name.as_str() {
                    "description" => in_description = false,
                    "binary" => in_binary = false,
                    "emphasis" => buf.push('*'),
                    "strong" => buf.push_str("**"),
                    "title" => {
                        in_title = false;
                        if in_notes_body {
                            buf.clear();
                        } else {
                            let lvl = section_depth.clamp(1, 6);
                            let t = buf.replace('*', "").split_whitespace().collect::<Vec<_>>().join(" ");
                            buf.clear();
                            if !t.is_empty() {
                                md.push_str(&format!("{} {}\n\n", "#".repeat(lvl), t));
                            }
                        }
                    }
                    "p" | "v" | "subtitle" | "text-author" => {
                        if in_title {
                            buf.push(' ');
                        } else if in_notes_body {
                            let t = buf.split_whitespace().collect::<Vec<_>>().join(" ");
                            buf.clear();
                            notes.push_str(&t);
                            notes.push(' ');
                        } else {
                            let in_quote = stack.iter().any(|s| s == "epigraph" || s == "cite");
                            let prefix = if in_quote { "> " } else { "" };
                            if name == "v" {
                                let t = buf.split_whitespace().collect::<Vec<_>>().join(" ");
                                buf.clear();
                                md.push_str(prefix);
                                md.push_str(&t);
                                md.push_str("  \n");
                            } else if name == "subtitle" {
                                emit(&mut buf, &mut md, "**");
                                if md.ends_with("\n\n") {
                                    md.truncate(md.len() - 2);
                                    md.push_str("**\n\n");
                                }
                            } else {
                                emit(&mut buf, &mut md, prefix);
                            }
                        }
                    }
                    "stanza" => md.push('\n'),
                    "section" => {
                        section_depth = section_depth.saturating_sub(1);
                        if in_notes_body && note_id.take().is_some() {
                            notes.push_str("\n\n");
                        }
                    }
                    "body" => in_notes_body = false,
                    _ => {}
                }
                let _ = top;
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if !notes.trim().is_empty() {
        md.push_str("\n\n---\n\n");
        md.push_str(&notes);
    }
    Ok(md)
}

// ---------------------------------------------------------------- DOCX
pub fn docx(path: &Path, out: &mut Out) -> Result<String> {
    let f = std::fs::File::open(path)?;
    let mut z = zip::ZipArchive::new(f)?;
    let mut read = |name: &str| -> Option<Vec<u8>> {
        let mut e = z.by_name(name).ok()?;
        let mut v = Vec::new();
        e.read_to_end(&mut v).ok()?;
        Some(v)
    };
    let doc = String::from_utf8(read("word/document.xml").context("no document.xml")?)?;
    let rels = String::from_utf8(read("word/_rels/document.xml.rels").unwrap_or_default()).unwrap_or_default();
    let styles = String::from_utf8(read("word/styles.xml").unwrap_or_default()).unwrap_or_default();
    let footnotes = String::from_utf8(read("word/footnotes.xml").unwrap_or_default()).unwrap_or_default();
    // rId -> target
    let rel_re = Regex::new(r#"<Relationship\b[^>]*?Id="([^"]+)"[^>]*?Target="([^"]+)""#).unwrap();
    let rel_re2 = Regex::new(r#"<Relationship\b[^>]*?Target="([^"]+)"[^>]*?Id="([^"]+)""#).unwrap();
    let mut relmap: HashMap<String, String> = HashMap::new();
    for c in rel_re.captures_iter(&rels) {
        relmap.insert(c[1].to_string(), c[2].to_string());
    }
    for c in rel_re2.captures_iter(&rels) {
        relmap.entry(c[2].to_string()).or_insert(c[1].to_string());
    }
    // styleId -> heading level (via w:name "heading N" / "Title")
    let st_re = Regex::new(r#"(?s)<w:style\b[^>]*w:styleId="([^"]+)"[^>]*>.*?<w:name w:val="([^"]+)""#).unwrap();
    let mut heading: HashMap<String, usize> = HashMap::new();
    for c in st_re.captures_iter(&styles) {
        let name = c[2].to_lowercase();
        let lvl = if name == "title" {
            Some(1)
        } else if let Some(n) = name.strip_prefix("heading ") {
            n.trim().parse::<usize>().ok().map(|n| (n + 1).min(6))
        } else {
            None
        };
        if let Some(l) = lvl {
            heading.insert(c[1].to_string(), l);
        }
    }
    let mut media: HashMap<String, Vec<u8>> = HashMap::new();
    for t in relmap.values() {
        if t.starts_with("media/") {
            if let Some(b) = read(&format!("word/{t}")) {
                media.insert(t.clone(), b);
            }
        }
    }
    let body = docx_body(&doc, &relmap, &media, &heading, out, false)?;
    let notes = if footnotes.is_empty() { String::new() } else { docx_body(&footnotes, &relmap, &media, &heading, out, true)? };
    Ok(if notes.trim().is_empty() { body } else { format!("{body}\n\n---\n\n{notes}") })
}

fn docx_body(
    xml: &str,
    relmap: &HashMap<String, String>,
    media: &HashMap<String, Vec<u8>>,
    heading: &HashMap<String, usize>,
    out: &mut Out,
    footnotes_part: bool,
) -> Result<String> {
    let mut r = quick_xml::Reader::from_str(xml);
    let mut md = String::new();
    let mut para = String::new();
    let mut p_style: Option<String> = None;
    let mut p_list = false;
    let (mut bold, mut ital) = (false, false);
    let mut in_rpr = false;
    let mut in_t = false;
    let mut table: Vec<Vec<String>> = Vec::new();
    let mut tbl_depth = 0usize;
    let mut cell = String::new();
    let mut in_cell = false;
    let mut code_font = false;
    let mut fn_id: Option<String> = None;
    loop {
        let ev = r.read_event()?;
        match &ev {
            Event::Start(e) | Event::Empty(e) => {
                let n = e.name();
                let attr = |k: &str| e.attributes().flatten().find(|a| a.key.as_ref() == k).map(|a| a.value.into_owned());
                match n.as_ref() {
                    "w:p" => {
                        para.clear();
                        p_style = None;
                        p_list = false;
                        code_font = false;
                    }
                    "w:pStyle" => p_style = attr("w:val"),
                    "w:numPr" => p_list = true,
                    "w:rPr" => in_rpr = matches!(ev, Event::Start(_)),
                    "w:b" if in_rpr => bold = attr("w:val").map(|v| v != "0" && v != "false").unwrap_or(true),
                    "w:i" if in_rpr => ital = attr("w:val").map(|v| v != "0" && v != "false").unwrap_or(true),
                    "w:rFonts" if in_rpr => {
                        if attr("w:ascii").map(|f| f.to_lowercase().contains("courier") || f.to_lowercase().contains("mono")).unwrap_or(false) {
                            code_font = true;
                        }
                    }
                    "w:r" => {
                        bold = false;
                        ital = false;
                    }
                    "w:t" => in_t = matches!(ev, Event::Start(_)),
                    "w:tab" => para.push('\t'),
                    "w:br" => {
                        if attr("w:type").as_deref() == Some("page") {
                            para.push_str("\n\n");
                        } else {
                            para.push('\n');
                        }
                    }
                    "a:blip" => {
                        if let Some(id) = attr("r:embed") {
                            let tok = match relmap.get(&id).and_then(|t| media.get(t)) {
                                Some(b) => out.save_bytes(b, relmap.get(&id).unwrap())?,
                                None => out.missing(&id),
                            };
                            para.push_str(&format!("\n\n{tok}\n\n"));
                        }
                    }
                    "w:footnoteReference" => {
                        if let Some(id) = attr("w:id") {
                            para.push_str(&format!("[^{id}]"));
                        }
                    }
                    "w:footnote" if footnotes_part => {
                        let id = attr("w:id").unwrap_or_default();
                        let ty = attr("w:type");
                        fn_id = if ty.is_none() { Some(id) } else { None };
                    }
                    "w:tbl" => {
                        tbl_depth += 1;
                        if tbl_depth == 1 {
                            table.clear();
                        }
                    }
                    "w:tr" if tbl_depth == 1 => table.push(Vec::new()),
                    "w:tc" if tbl_depth == 1 => {
                        in_cell = true;
                        cell.clear();
                    }
                    _ => {}
                }
            }
            Event::Text(t) if in_t => {
                let s = quick_xml::escape::unescape(t.as_ref()).map(|c| c.into_owned()).unwrap_or_else(|_| t.as_ref().to_owned());
                if s.is_empty() {
                    continue;
                }
                let (pre, post) = match (bold, ital) {
                    (true, true) => ("***", "***"),
                    (true, false) => ("**", "**"),
                    (false, true) => ("*", "*"),
                    _ => ("", ""),
                };
                if pre.is_empty() || s.trim().is_empty() {
                    para.push_str(&s);
                } else {
                    let lead = &s[..s.len() - s.trim_start().len()];
                    let trail = &s[s.trim_end().len()..];
                    para.push_str(&format!("{lead}{pre}{}{post}{trail}", s.trim()));
                }
            }
            Event::GeneralRef(g) if in_t => {
                para.push_str(match g.as_ref() {
                    "amp" => "&",
                    "lt" => "<",
                    "gt" => ">",
                    "quot" => "\"",
                    "apos" => "'",
                    _ => "",
                });
            }
            Event::End(e) => match e.name().as_ref() {
                "w:rPr" => in_rpr = false,
                "w:t" => in_t = false,
                "w:p" => {
                    let text = para.trim().to_string();
                    if in_cell {
                        if !cell.is_empty() {
                            cell.push(' ');
                        }
                        cell.push_str(&text.replace('|', "\\|").replace('\n', " "));
                    } else if !text.is_empty() {
                        let lvl = p_style.as_ref().and_then(|s| heading.get(s).copied().or_else(|| {
                            let l = s.to_lowercase();
                            if l == "title" { Some(1) } else { l.strip_prefix("heading").and_then(|n| n.parse::<usize>().ok()).map(|n| (n + 1).min(6)) }
                        }));
                        let style_l = p_style.clone().unwrap_or_default().to_lowercase();
                        if let Some(l) = lvl {
                            md.push_str(&format!("{} {}\n\n", "#".repeat(l), text.replace("**", "")));
                        } else if code_font {
                            md.push_str(&format!("```\n{}\n```\n\n", para.trim_end()));
                        } else if p_list || style_l.contains("list") {
                            let marker = if style_l.contains("number") { "1." } else { "-" };
                            md.push_str(&format!("{marker} {text}\n"));
                        } else {
                            if md.ends_with(|c| c != '\n') || md.ends_with("\n") && !md.ends_with("\n\n") && !md.is_empty() {
                                md.push('\n');
                            }
                            if footnotes_part {
                                if let Some(id) = fn_id.take() {
                                    md.push_str(&format!("[^{id}]: "));
                                }
                            }
                            md.push_str(&text);
                            md.push_str("\n\n");
                        }
                    }
                }
                "w:tc" if tbl_depth == 1 => {
                    in_cell = false;
                    if let Some(row) = table.last_mut() {
                        row.push(cell.trim().to_string());
                    }
                }
                "w:tbl" => {
                    tbl_depth -= 1;
                    if tbl_depth == 0 && !table.is_empty() {
                        let cols = table.iter().map(|r| r.len()).max().unwrap_or(0);
                        md.push('\n');
                        for (i, row) in table.iter().enumerate() {
                            let mut cells = row.clone();
                            cells.resize(cols, String::new());
                            md.push_str(&format!("| {} |\n", cells.join(" | ")));
                            if i == 0 {
                                md.push_str(&format!("|{}\n", " --- |".repeat(cols)));
                            }
                        }
                        md.push('\n');
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(md)
}
