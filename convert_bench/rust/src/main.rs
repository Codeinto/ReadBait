use anyhow::{Result, anyhow, bail};
use rb_convert::{clean, djvu, docs, out::Out, pdf};
use std::path::{Path, PathBuf};
use std::time::Instant;

const ENGINES: &str = "pdf: pdfium pdfium-text mupdf mupdf-cols pdf-extract lopdf oxide auto | djvu | \
epub: epub-htmd epub-html2md | fb2 | docx | html: html-htmd html-html2md html-readability | txt | ocr | auto";

fn run_ocr(input: &Path, outdir: &Path) -> Result<()> {
    let cfg = rb_convert::ocr::OcrConfig::default();
    let sum = rb_convert::ocr::ocr_document(input, outdir, &cfg)?;
    eprintln!(
        "ocr: {} ({}/{} pages, conf {:.1}%, {:.2}s)",
        input.file_name().unwrap_or_default().to_string_lossy(),
        sum.ocr_pages,
        sum.pages,
        sum.mean_conf,
        sum.time_s
    );
    Ok(())
}

fn ext(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.len() >= 2 && args[1] == "ocr" {
        return rb_convert::ocr::run_cli(&args[2..]);
    }
    if args.len() == 4 && args[1] == "clean" {
        // rb-convert clean <raw.md> <text.md>   (used by python/c++ harness)
        let raw = std::fs::read_to_string(&args[2])?;
        let (s, st) = clean::clean(&raw);
        let dir = Path::new(&args[3]).parent().unwrap_or(Path::new("."));
        let s = rb_convert::renumber_images(&s, dir)?;
        std::fs::write(&args[3], s)?;
        eprintln!("{st:?}");
        return Ok(());
    }
    if args.len() == 6 && args[1] == "pdfium-pages" {
        // internal: worker for pdfium-par
        return pdf::pdfium_child(Path::new(&args[4]), args[2].parse()?, args[3].parse()?, Path::new(&args[5]));
    }
    if args.len() == 3 && args[1] == "detect" {
        // rb-convert detect <pdf>  -> prints "scan" or "text"
        println!("{}", if pdf::pdfium_is_scanned(Path::new(&args[2]))? { "scan" } else { "text" });
        return Ok(());
    }
    if args.len() == 3 && args[1] == "words" {
        // rb-convert words <text.md>  -> share of words that are not words (lowercase ones, as `ocr` judges layers)
        let t = std::fs::read_to_string(&args[2])?;
        let t: String = t.lines().filter(|l| !l.starts_with("{{img:")).collect::<Vec<_>>().join("\n");
        let lx = rb_convert::lexicon::Lexicon::new([t.as_str()]);
        let (mut all, mut bad) = (0usize, 0usize);
        for w in t.split_whitespace() {
            let core = w.trim_matches(|c: char| !c.is_alphanumeric());
            if core.is_empty() || !core.chars().all(|c| c.is_alphabetic() || c == '-' || c == '\'') || !core.chars().next().is_some_and(char::is_lowercase) {
                continue;
            }
            all += 1;
            if !lx.is_word(w) {
                bad += 1;
                if std::env::var("RB_DEBUG_WORDS").is_ok() {
                    eprintln!("{core}");
                }
            }
        }
        println!("{bad} of {all} lowercase words are not words ({:.2}%), dictionaries: {}", bad as f64 * 100.0 / all.max(1) as f64, lx.has_dicts());
        return Ok(());
    }
    if args.len() == 3 && args[1] == "outline" {
        // rb-convert outline <pdf|djvu>  -> the table of contents: page (1-based), level, title
        for m in rb_convert::outline::pdf(Path::new(&args[2])).into_iter().chain(match ext(Path::new(&args[2])).as_str() {
            "djvu" | "djv" => djvu::open(Path::new(&args[2])).map(|d| rb_convert::outline::djvu(&d)).unwrap_or_default(),
            _ => Vec::new(),
        }) {
            println!("{:5} {} {}", m.page + 1, "  ".repeat(m.level - 1), m.title);
        }
        return Ok(());
    }
    if args.len() == 3 && args[1] == "pages" {
        // rb-convert pages <pdf|djvu>  -> per page: kind (t text, l scan + layer, o OCR), word quality, words, image cover
        if matches!(ext(Path::new(&args[2])).as_str(), "djvu" | "djv") {
            let (kinds, texts) = djvu::page_kinds_texts(Path::new(&args[2]))?;
            for (i, (k, t)) in kinds.iter().zip(&texts).enumerate() {
                let (q, n) = rb_convert::pagekind::quality(t, false);
                println!("{:4} {} q={q:.2} words={n:4}", i + 1, k.code());
            }
            return Ok(());
        }
        for (i, (k, q, n, c)) in rb_convert::pagekind::classify_pdf_detail(Path::new(&args[2]))?.into_iter().enumerate() {
            println!("{:4} {} q={q:.2} words={n:4} cover={c:.2}", i + 1, k.code());
        }
        return Ok(());
    }
    if args.len() == 4 && args[1] == "imgcmp" {
        // rb-convert imgcmp <dirA> <dirB>: decode every image of both runs, compare RGBA pixels
        return imgcmp(Path::new(&args[2]), Path::new(&args[3]));
    }
    if args.len() == 2 && args[1] == "serve" {
        return serve();
    }
    if args.len() >= 4 && args[1] == "batch" {
        // rb-convert batch <outroot> <file>...   (one process, N long-lived pdfium workers)
        return batch(Path::new(&args[2]), &args[3..].iter().map(PathBuf::from).collect::<Vec<_>>());
    }
    if args.len() != 5 || args[1] != "--engine" {
        bail!("usage: rb-convert --engine <E> <input> <outdir>\n       rb-convert batch <outroot> <files...>\n       rb-convert clean <raw> <out>\nengines: {ENGINES}");
    }
    convert(&args[2], Path::new(&args[3]), Path::new(&args[4]))
}

fn convert(engine: &str, input: &Path, outdir: &Path) -> Result<()> {
    let input = input.to_path_buf();
    let outdir = outdir.to_path_buf();
    let t0 = Instant::now();
    let mut out = Out::new(&outdir)?;
    let e = ext(&input);
    let mut meta = serde_json::json!({"converter": format!("rust/{engine}"), "version": env!("CARGO_PKG_VERSION"), "input": input});
    let mut engine = engine.to_string();
    if engine == "auto" {
        engine = match e.as_str() {
            "pdf" => if pdf::pdfium_is_scanned(&input)? { "scan".into() } else { "pdfium-par".into() },
            "djvu" | "djv" => if djvu::is_scanned(&input)? { "scan".into() } else { "djvu".into() },
            "epub" => "epub-htmd".into(),
            "fb2" => "fb2".into(),
            "zip" => {
                let low = input.file_name().and_then(|s| s.to_str()).unwrap_or("").to_lowercase();
                if low.ends_with(".fb2.zip") || docs::zip_has_fb2(&input) {
                    "fb2".into()
                } else {
                    "txt".into()
                }
            }
            "docx" => "docx".into(),
            "html" | "htm" | "xhtml" => "html-readability".into(),
            _ => {
                // Content sniffing when an OEM file manager strips/mangles the extension
                let head = std::fs::File::open(&input)
                    .ok()
                    .and_then(|mut f| {
                        use std::io::Read;
                        let mut buf = vec![0u8; 512];
                        let n = f.read(&mut buf).ok()?;
                        buf.truncate(n);
                        Some(buf)
                    })
                    .unwrap_or_default();
                let low = String::from_utf8_lossy(&head).to_lowercase();
                if low.contains("<fictionbook") || (head.starts_with(b"PK\x03\x04") && docs::zip_has_fb2(&input)) {
                    "fb2".into()
                } else {
                    "txt".into()
                }
            }
        };
        meta["routed_to"] = engine.clone().into();
    }
    if engine == "ocr" {
        return run_ocr(&input, &outdir);
    }
    if engine == "scan" {
        // When RB_OCR=1, OCR the scan directly.
        if let Ok(val) = std::env::var("RB_OCR") {
            if !val.is_empty() && val != "0" && val != "false" {
                return run_ocr(&input, &outdir);
            }
        }
        // no OCR at this stage: scanned PDFs and DjVu are copied to a separate folder for later handling
        let dir = std::env::var("RB_SCANS_DIR").map(PathBuf::from).unwrap_or_else(|_| {
            outdir.parent().unwrap_or(Path::new(".")).join("scans")
        });
        std::fs::create_dir_all(&dir)?;
        let dst = dir.join(input.file_name().unwrap());
        std::fs::copy(&input, &dst)?;
        let _ = std::fs::remove_dir_all(outdir.join("images"));
        meta["status"] = "scan: pages to OCR or scanned pages with a layer, copied for later processing".into();
        let kinds = match e.as_str() {
            "pdf" => rb_convert::pagekind::classify_pdf(&input).ok(),
            "djvu" | "djv" => djvu::page_kinds_texts(&input).ok().map(|k| k.0),
            _ => None,
        };
        if let Some(k) = kinds {
            meta["page_kinds"] = rb_convert::pagekind::codes(&k).into();
        }
        meta["scan_copy"] = dst.to_string_lossy().into_owned().into();
        meta["time_s"] = t0.elapsed().as_secs_f64().into();
        std::fs::write(outdir.join("meta.json"), serde_json::to_string_pretty(&meta)?)?;
        eprintln!("scanned {} -> {}", e.to_uppercase(), dst.display());
        return Ok(());
    }
    let (raw, pages, ocr_pages) = match engine.as_str() {
        "pdfium" | "pdfium-par" | "pdfium-text" | "mupdf" | "mupdf-cols" | "pdf-extract" | "lopdf" | "oxide" => {
            let r = match engine.as_str() {
                "pdfium" => pdf::pdfium(&input, &mut out)?,
                "pdfium-par" => pdf::pdfium_par(&input, &mut out)?,
                "pdfium-text" => pdf::pdfium_text(&input, &mut out)?,
                #[cfg(feature = "mupdf")]
                "mupdf" => pdf::mupdf(&input, &mut out, false)?,
                #[cfg(feature = "mupdf")]
                "mupdf-cols" => pdf::mupdf(&input, &mut out, true)?,
                "pdf-extract" => pdf::pdf_extract(&input, &mut out)?,
                "lopdf" => pdf::lopdf(&input, &mut out)?,
                #[cfg(feature = "oxide")]
                "oxide" => pdf::oxide(&input, &mut out)?,
                x => return Err(anyhow!("engine {x} not compiled in")),
            };
            (r.raw, r.pages, r.ocr_pages)
        }
        "epub-htmd" => (docs::epub(&input, &mut out, docs::H2M::Htmd)?, 0, 0),
        "epub-html2md" => (docs::epub(&input, &mut out, docs::H2M::Html2md)?, 0, 0),
        "fb2" => (docs::fb2(&input, &mut out)?, 0, 0),
        "djvu" => {
            let (t, n) = djvu::convert(&input)?;
            (t, n, 0)
        }
        "docx" => (docs::docx(&input, &mut out)?, 0, 0),
        "html-htmd" => (docs::html(&input, &mut out, docs::H2M::Htmd, docs::HtmlMode::Full)?, 0, 0),
        "html-html2md" => (docs::html(&input, &mut out, docs::H2M::Html2md, docs::HtmlMode::Full)?, 0, 0),
        "html-readability" => (docs::html(&input, &mut out, docs::H2M::Htmd, docs::HtmlMode::Readability)?, 0, 0),
        "txt" => (docs::txt(&input, &mut out)?, 0, 0),
        x => bail!("unknown engine {x}; engines: {ENGINES}"),
    };
    finalize(&engine, raw, pages, ocr_pages, out, meta, t0, &outdir)
}

fn finalize(engine: &str, raw: String, pages: usize, ocr_pages: usize, out: Out, mut meta: serde_json::Value, t0: Instant, outdir: &Path) -> Result<()> {
    let t_extract = t0.elapsed();
    // code / plain text are kept as-is (only NFC + LF); everything else goes through cleanup
    let text = if engine == "txt" {
        use unicode_normalization::UnicodeNormalization;
        raw.nfc().collect::<String>()
    } else {
        let (s, st) = clean::clean(&raw);
        meta["clean"] = serde_json::json!({"header_footer_lines_removed": st.header_footer_lines_removed,
            "page_numbers_removed": st.page_numbers_removed, "hyphens_joined": st.hyphens_joined});
        s
    };
    let text = rb_convert::renumber_images(&text, outdir)?;
    meta["pages"] = pages.into();
    meta["ocr_pages"] = ocr_pages.into();
    meta["time_extract_s"] = t_extract.as_secs_f64().into();
    meta["time_s"] = t0.elapsed().as_secs_f64().into();
    meta["gpu"] = false.into();
    out.finish(&text, meta)?;
    if std::env::var("RB_PROFILE").is_ok() {
        use std::sync::atomic::Ordering::Relaxed;
        eprintln!("profile: total {:?}, images {} ms (of which PNG save {} ms)", t0.elapsed(), pdf::PROF_IMG.load(Relaxed) / 1000, pdf::PROF_SAVE.load(Relaxed) / 1000);
        use rb_convert::pdfimg::{STAT_NOTFOUND, STAT_OK, STAT_UNSUPPORTED};
        use rb_convert::pdfimg::{T_FALLBACK, T_INDEX, T_META, T_PAR, T_PIXEL, T_RAW};
        eprintln!("  pure pixel work (palette remap / RGB expansion), CPU sum {} ms over {} pixels", T_PIXEL.load(Relaxed) / 1000, rb_convert::pdfimg::N_PIXEL.load(Relaxed));
        eprintln!("  pdfium decode (fallback groups) {} ms", T_FALLBACK.load(Relaxed) / 1000);
        eprintln!("  image metadata/bounds (pdfium) {} ms", T_META.load(Relaxed) / 1000);
        eprintln!("  lopdf index {} ms, raw-bytes fetch {} ms, parallel decode+write {} ms", T_INDEX.load(Relaxed) / 1000, T_RAW.load(Relaxed) / 1000, T_PAR.load(Relaxed) / 1000);
        eprintln!("own image path: {} strips supported, {} unsupported, {} not found by raw bytes", STAT_OK.load(Relaxed), STAT_UNSUPPORTED.load(Relaxed), STAT_NOTFOUND.load(Relaxed));
    }
    Ok(())
}

/// Worker loop: one JSON job per stdin line, one reply line ("ok" / "err ...").
fn serve() -> Result<()> {
    use std::io::{BufRead, Write};
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let line = line?;
        let j: serde_json::Value = serde_json::from_str(&line)?;
        let r = (|| -> Result<()> {
            match j["t"].as_str().unwrap_or("") {
                "file" => convert(j["engine"].as_str().unwrap(), Path::new(j["in"].as_str().unwrap()), Path::new(j["out"].as_str().unwrap())),
                "pages" => pdf::pdfium_child(
                    Path::new(j["in"].as_str().unwrap()),
                    j["a"].as_u64().unwrap() as usize,
                    j["b"].as_u64().unwrap() as usize,
                    Path::new(j["dir"].as_str().unwrap()),
                ),
                x => bail!("bad job {x}"),
            }
        })();
        match r {
            Ok(()) => writeln!(stdout, "ok")?,
            Err(e) => writeln!(stdout, "err {}", format!("{e:#}").replace('\n', " "))?,
        }
        stdout.flush()?;
    }
    Ok(())
}

/// Whole batch in one run: N long-lived worker processes (pdfium is not thread-safe) fed
/// over pipes by N dispatcher threads; big text PDFs are split into page ranges and merged
/// (layout + cleanup over all pages) by whichever thread finishes the last range.
fn batch(outroot: &Path, files: &[PathBuf]) -> Result<()> {
    use std::collections::VecDeque;
    use std::io::{BufRead, BufReader, Write};
    use std::sync::{Arc, Mutex};
    let t0 = Instant::now();
    let n = rb_convert::pdfimg::threads(); // capped (default min(6, cores))
    let stem = |p: &Path| p.file_stem().unwrap().to_string_lossy().into_owned();
    // plan jobs (pdfium in the parent only for the cheap scan check + page count)
    #[derive(Clone)]
    enum Job {
        File { engine: String, input: PathBuf, out: PathBuf, size: u64 },
        Range { doc: usize, input: PathBuf, a: usize, b: usize, dir: PathBuf, size: u64 },
    }
    struct Doc {
        input: PathBuf,
        out: PathBuf,
        total: usize,
        dirs: Vec<PathBuf>,
        left: usize,
    }
    let mut jobs: Vec<Job> = Vec::new();
    let mut docs: Vec<Doc> = Vec::new();
    for f in files {
        let size = std::fs::metadata(f)?.len();
        let out = outroot.join(stem(f));
        if ext(f) == "pdf" {
            if pdf::pdfium_is_scanned(f)? {
                jobs.push(Job::File { engine: "auto".into(), input: f.clone(), out, size });
                continue;
            }
            let total = {
                let pdfium = pdf::pdfium_lib()?;
                let d = pdfium.load_pdf_from_file(f, None).map_err(|e| anyhow!("{e:?}"))?;
                d.pages().len() as usize
            };
            let k = n.min(total.div_ceil(16)).max(1);
            if k == 1 {
                jobs.push(Job::File { engine: "pdfium".into(), input: f.clone(), out, size });
                continue;
            }
            let di = docs.len();
            let mut dirs = Vec::new();
            for w in 0..k {
                let (a, b) = (w * total / k, (w + 1) * total / k);
                let dir = out.join("_par").join(w.to_string());
                dirs.push(dir.clone());
                jobs.push(Job::Range { doc: di, input: f.clone(), a, b, dir, size: size / k as u64 + size });
            }
            docs.push(Doc { input: f.clone(), out, total, dirs, left: k });
        } else {
            jobs.push(Job::File { engine: "auto".into(), input: f.clone(), out, size });
        }
    }
    // biggest first; ranges of big docs carry their doc size so they start early
    jobs.sort_by_key(|j| std::cmp::Reverse(match j { Job::File { size, .. } | Job::Range { size, .. } => *size }));
    let queue = Arc::new(Mutex::new(VecDeque::from(jobs)));
    let docs = Arc::new(Mutex::new(docs));
    let errors = Arc::new(Mutex::new(Vec::<String>::new()));
    let exe = std::env::current_exe()?;
    let mut handles = Vec::new();
    for _ in 0..n {
        let (queue, docs, errors) = (queue.clone(), docs.clone(), errors.clone());
        let mut child = std::process::Command::new(&exe)
            .arg("serve")
            .env("RB_THREADS", "1")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .spawn()?;
        handles.push(std::thread::spawn(move || -> Result<()> {
            let mut stdin = child.stdin.take().unwrap();
            let mut stdout = BufReader::new(child.stdout.take().unwrap());
            loop {
                let Some(job) = queue.lock().unwrap().pop_front() else { break };
                let msg = match &job {
                    Job::File { engine, input, out, .. } => serde_json::json!({"t": "file", "engine": engine, "in": input, "out": out}),
                    Job::Range { input, a, b, dir, .. } => serde_json::json!({"t": "pages", "in": input, "a": a, "b": b, "dir": dir}),
                };
                writeln!(stdin, "{msg}")?;
                stdin.flush()?;
                let mut reply = String::new();
                stdout.read_line(&mut reply)?;
                if reply.trim() != "ok" {
                    errors.lock().unwrap().push(format!("{}: {}", msg, reply.trim()));
                    continue;
                }
                if let Job::Range { doc, .. } = job {
                    let ready = {
                        let mut d = docs.lock().unwrap();
                        d[doc].left -= 1;
                        if d[doc].left == 0 { Some((d[doc].input.clone(), d[doc].out.clone(), d[doc].total, d[doc].dirs.clone())) } else { None }
                    };
                    if let Some((input, outdir, total, dirs)) = ready {
                        // merge + layout + cleanup in this thread (no pdfium needed)
                        let td = Instant::now();
                        let mut out = Out::new(&outdir)?;
                        let mut pages = pdf::merge_ranges(&mut out, &dirs)?;
                        let _ = std::fs::remove_dir_all(outdir.join("_par"));
                        let raw = rb_convert::layout::render(&mut pages, true);
                        let meta = serde_json::json!({"converter": "rust/batch", "version": env!("CARGO_PKG_VERSION"), "input": input, "routed_to": "pdfium-par"});
                        finalize("pdfium-par", raw, total, 0, out, meta, td, &outdir)?;
                    }
                }
            }
            drop(stdin);
            child.wait()?;
            Ok(())
        }));
    }
    for h in handles {
        h.join().map_err(|_| anyhow!("dispatcher panicked"))??;
    }
    let errs = errors.lock().unwrap();
    eprintln!("batch: {} files, {} workers, {:.3}s, {} errors", files.len(), n, t0.elapsed().as_secs_f64(), errs.len());
    for e in errs.iter() {
        eprintln!("  {e}");
    }
    Ok(())
}

fn imgcmp(a: &Path, b: &Path) -> Result<()> {
    let list = |d: &Path| -> Result<std::collections::BTreeMap<String, PathBuf>> {
        let mut m = std::collections::BTreeMap::new();
        if d.exists() {
            for e in std::fs::read_dir(d)? {
                let p = e?.path();
                m.insert(p.file_stem().unwrap().to_string_lossy().into_owned(), p);
            }
        }
        Ok(m)
    };
    let (la, lb) = (list(a)?, list(b)?);
    if la.keys().ne(lb.keys()) {
        bail!("different image id sets: {} vs {}", la.len(), lb.len());
    }
    let (mut same, mut bytes_same, mut diff) = (0, 0, Vec::new());
    for (k, pa) in &la {
        let pb = &lb[k];
        if std::fs::read(pa)? == std::fs::read(pb)? {
            bytes_same += 1;
            same += 1;
            continue;
        }
        let (ia, ib) = (image::open(pa), image::open(pb));
        match (ia, ib) {
            (Ok(ia), Ok(ib)) if ia.width() == ib.width() && ia.height() == ib.height() => {
                let (ra, rb) = (ia.to_rgba8(), ib.to_rgba8());
                if ra == rb {
                    same += 1;
                } else {
                    let n = ra.pixels().zip(rb.pixels()).filter(|(x, y)| x != y).count();
                    let mx = ra.as_raw().iter().zip(rb.as_raw()).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
                    if std::env::var("RB_DEBUG").is_ok() {
                        let pts: Vec<String> = ra.enumerate_pixels().zip(rb.pixels()).filter(|((_, _, x), y)| x != y).take(6).map(|((x, y, a), b)| format!("({x},{y}) {:?} vs {:?}", a.0, b.0)).collect();
                        eprintln!("{k}: {pts:?}");
                    }
                    diff.push(format!("{k}: {n} px differ, max channel diff {mx}"));
                }
            }
            (Ok(ia), Ok(ib)) => diff.push(format!("{k}: size {}x{} vs {}x{}", ia.width(), ia.height(), ib.width(), ib.height())),
            (ea, eb) => diff.push(format!("{k}: decode error {:?} / {:?}", ea.err(), eb.err())),
        }
    }
    println!("images: {} total, {} pixel-identical ({} byte-identical), {} differ", la.len(), same, bytes_same, diff.len());
    for d in diff.iter().take(15) {
        println!("  {d}");
    }
    Ok(())
}
