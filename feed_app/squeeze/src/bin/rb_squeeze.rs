//! rb-squeeze parse ru|en < lines of JSON strings: prints the parse (for checking against Python).
use std::io::BufRead;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let dir = std::env::var("RB_SQ_MODELS").unwrap_or_else(|_| "data/squeeze".into());
    match args.get(1).map(String::as_str) {
        Some("parse") if args.get(2).map(String::as_str) == Some("en") => {
            let en = rb_squeeze::en::En::load(&std::path::Path::new(&dir).join("en.bin")).unwrap();
            for line in std::io::stdin().lock().lines() {
                let text: String = serde_json::from_str(&line.unwrap()).unwrap();
                let sents = rb_squeeze::parse_en(&en, &text);
                let v: Vec<Vec<serde_json::Value>> = sents
                    .iter()
                    .map(|s| {
                        s.iter()
                            .map(|t| serde_json::json!([t.start, t.stop, t.text, t.head, t.rel]))
                            .collect()
                    })
                    .collect();
                println!("{}", serde_json::to_string(&v).unwrap());
            }
        }
        Some("parse") => {
            let ru =
                rb_squeeze::slovnet::Ru::load(&std::path::Path::new(&dir).join("ru.bin")).unwrap();
            for line in std::io::stdin().lock().lines() {
                let text: String = serde_json::from_str(&line.unwrap()).unwrap();
                let sents = rb_squeeze::parse_ru(&ru, &text);
                let v: Vec<Vec<serde_json::Value>> = sents
                    .iter()
                    .map(|s| {
                        s.iter()
                            .map(|t| serde_json::json!([t.start, t.stop, t.text, t.head, t.rel]))
                            .collect()
                    })
                    .collect();
                println!("{}", serde_json::to_string(&v).unwrap());
            }
        }
        Some("compress") => {
            // one {"paras": [...]} per line → {"drops": ...} (same as squeeze.py)
            let ru =
                rb_squeeze::slovnet::Ru::load(&std::path::Path::new(&dir).join("ru.bin")).unwrap();
            let en = rb_squeeze::en::En::load(&std::path::Path::new(&dir).join("en.bin")).unwrap();
            for line in std::io::stdin().lock().lines() {
                let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
                let paras: Vec<String> = serde_json::from_value(v["paras"].clone()).unwrap();
                let parsed: Vec<_> = paras
                    .iter()
                    .map(|p| {
                        if p.trim().is_empty() {
                            Vec::new()
                        } else if rb_squeeze::algo::lang_of(p) == "ru" {
                            rb_squeeze::parse_ru(&ru, p)
                        } else {
                            rb_squeeze::parse_en(&en, p)
                        }
                    })
                    .collect();
                let d = rb_squeeze::algo::compress(&paras, &parsed);
                println!("{}", serde_json::json!({ "drops": d }));
            }
        }
        _ => eprintln!(
            "usage: rb-squeeze parse ru|en < texts.jsonl | rb-squeeze compress < cards.jsonl"
        ),
    }
}
