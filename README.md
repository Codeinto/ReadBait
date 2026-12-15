# Readbait

**English** | [Русский](README.ru.md)

Readbait turns a folder of texts (philosophy, non-fiction, articles, research papers, source code) into a social-media-style card feed: you scroll through short posts, except each post is a chunk of a book.

Everything is written in Rust and runs locally on desktop (Linux, `egui` window) and Android (APK). The app makes no network requests and does not track the reader. Non-commercial project.

## Features

- **Conversion**: PDF, DjVu, EPUB, FB2, DOCX, HTML, TXT/MD, and source code into `text.md` + images. For PDF and DjVu, each page is checked individually: text layer, broken text layer, or scan.
- **Scan OCR** (PP-OCRv5 mobile via `rten`, Russian and English). Only pages that need OCR are recognized; runs in the background with a persistent queue and resume support.
- **Cutter**: splits text into 400–1200 character cards (target ~700) along paragraph and sentence boundaries. Target size is adjustable via a slider in ⚙.
- **Classification and filtering**: cards carry labels (junk, table of contents, etc.); the filter in ⚙ hides them non-destructively.
- **Feed order**: controlled by `.so` mods with a C ABI ("Sequential", "Random", and others).
- **UI modules**: tap-a-word dictionary (Wiktionary and WordNet), double-tap text compression, bookmarks, notes and highlights, "Hidden", "Word of the day", and a cover-based library.
- **UI language**: Russian and English (switched live in ⚙).
- **Gamification**: bytes read accrue as currency used on long press to collect cards (with rarity tiers and a concept constellation).

## Repository layout

| Directory | Contents |
|---|---|
| `feed_app/` | Application workspace: `app` (desktop & Android), `rb_cards` (cutter, labels), `rb_mod` (shared mod types), `squeeze` (compression). |
| `feed_app/mods/` | Mods: `order/*` (feed ordering), `compress/natasha` (compression), `topic` (`rb_topic` helper for "Word of the day"). |
| `feed_app/android/` | APK build without Android Studio: `build.sh`, manifest, Java wrapper. |
| `convert_bench/rust/` | `rb-convert` converter (formats, page layout, OCR). |
| `cards_proto/` | CLI utilities for the cutter pipeline: `cards_proto`, `feed_data`, `rb-classify`. |
| `ocr/models/` | OCR models (not in git, see below). |
| `android/env.sh` | Paths to Android SDK, NDK, and JDK. |

## Building and running on desktop (Linux)

Requires Rust 1.85+ (edition 2024). The Python compression fallback requires `python3`.

### 1. Third-party files (not in git)

- **PDFium** for PDF: unpack a prebuilt binary (e.g., [bblanchon/pdfium-binaries](https://github.com/bblanchon/pdfium-binaries)) into `convert_bench/third_party/pdfium/` so that `convert_bench/third_party/pdfium/lib/libpdfium.so` exists. You can point to another location via `PDFIUM_DIR`.
- **OCR models** in `ocr/models/` (or in the directory set by `RB_OCR_MODELS`):
  - `det.onnx`: [PP-OCRv5_mobile_det_infer.onnx](https://huggingface.co/tamnvcc/PaddleOCRv5/resolve/main/PP-OCRv5_mobile_det_infer.onnx), renamed to `det.onnx`;
  - `rec.onnx` and `dict.txt`: [monkt/paddleocr-onnx, languages/eslav](https://huggingface.co/monkt/paddleocr-onnx/tree/main/languages/eslav).

  Everything works without the models except scan OCR.

### 2. Converter

```sh
cd convert_bench/rust
cargo build --release      # produces target/release/rb-convert
```

The app looks for the binary there; without it, books cannot be added from ⚙.

### 3. App

```sh
cd feed_app
./run.sh
```

`run.sh` builds order mods from `mods/order/*` into `mods/order/<name>.so`, builds `rb_topic`, sets up `compress/.venv` (natasha + spaCy) on the first run and exports compression models into `data/squeeze/`, then runs `cargo run --release -p readbait`. If an optional part fails to build, the feed still runs without it.

`run.sh` does not build the Rust compression mod. Build it manually if needed:

```sh
cd feed_app/mods/compress/natasha
cargo build --release
cp target/release/libnatasha.so ../natasha.so
```

Without it, compression falls back to the Python script `compress/squeeze.py`.

### Dictionary (optional)

The tap-to-define popup reads `feed_app/data/dict/ru.bin` and `en.bin`, built by `rb-dict`:

```sh
cd feed_app
# Russian: Wiktionary dump from kaikki.org (ru-extract.jsonl.gz)
zcat ru-extract.jsonl.gz | cargo run --release --bin rb-dict ru - data/dict
# English: unpacked WordNet 3.0
cargo run --release --bin rb-dict en path/to/WordNet-3.0/dict data/dict
```

### Tests

```sh
cd feed_app && cargo test --release -p readbait
```

Some tests (`core_ui/ui_check.rs`, `render_test.rs`) read a real library from `convert_bench/out/rust/auto` and will fail without it. Tests are heavy: pass `-j 2` on weaker machines.

## Building the APK

```sh
source android/env.sh           # SDK, NDK, JDK under ~/Android (variables can be overridden)
feed_app/android/build.sh       # APK: feed_app/android/target/apk/readbait.apk
```

In addition to the desktop setup, Android needs PDFium for Android: `convert_bench/third_party/pdfium-android/lib/libpdfium.so` (arm64) and `pdfium-android-x64/` for the emulator. Models from `ocr/models/` are bundled into the APK if present.

`build.sh` variables: `ABIS` (`arm64-v8a` by default, `x86_64` for emulator), `KEYSTORE`, `OUT_APK`, `JOBS`, `SHIP_LIBRARY=1` (bundle the desktop library into the APK; by default the phone starts empty and books are added via the system file picker). Without the NDK, the script builds using its stub in `feed_app/android/ndk/` (the apt package list is at the top of `build.sh`).

**Signing key.** If `android/readbait.keystore` is missing, `build.sh` generates it automatically. Back it up: an update signed with a different key cannot be installed over an existing app. The keystore is excluded from git (`*.keystore` in `.gitignore`).

## Adding sources

**From the app.** ⚙ → Library → "+ Add", pick files. Each file runs through `rb-convert --engine auto` into the sources directory, and only the newly added source is cut. Identical files and identical texts are not added twice. Scans go to the background OCR queue with a progress bar shown in ⚙. Removing a source on desktop moves it to `removed_sources/` next to the sources directory instead of deleting it.

**Manually.** A source is a directory containing `text.md`, `meta.json`, and `images/`. The default sources directory is `convert_bench/out/rust/auto/`. You can override it via `converted_dir` in `feed_app/data/settings.json` or as the first argument `readbait <dir>`. Batch convert files:

```sh
convert_bench/rust/target/release/rb-convert batch convert_bench/out/rust/auto books/*.pdf books/*.epub
```

OCR a single scan: `rb-convert ocr [--pages 0..3] [--resume] scan.pdf out_dir` (run `rb-convert ocr` with no arguments for all options).

Card cutting runs on load and is cached per source (`source_feed.json` in its folder).

## Writing mods and modules

Readbait can be extended in two ways: mods are loaded dynamically as `.so` files without recompiling the app, while UI modules are compiled in.

### Feed order mod (`mods/order/`)

A `cdylib` crate with one function:

```rust
use rb_mod::{Card, Rng, export_order};

// cards: cards after filtering; return a permutation of indices 0..cards.len()
fn order(cards: &[Card], seed: u32) -> Vec<usize> {
    let mut v: Vec<usize> = (0..cards.len()).collect();
    v.sort_by_key(|&i| (cards[i].pos, cards[i].src));
    v
}

export_order!("Name in settings", order);
```

`Card` exposes `src`, `pos`, `kind` (0 prose, 1 dialogue, 2 tech, 3 code), `entry`, and `quality`. See `mods/order/random` for an example. Place a crate directory with `Cargo.toml` (`rb_mod = { path = "../../../rb_mod" }`) under `feed_app/mods/order/<name>/`: `run.sh` builds it into `mods/order/<name>.so` and it appears in ⚙ → Feed. You can also drop a prebuilt `.so` there directly. A mod can be written in any language as long as it exports the C symbols `rb_abi_version`, `rb_order_name`, and `rb_order` (documented in `feed_app/rb_mod/src/lib.rs`). A panic or invalid permutation greys out the mod without crashing the app.

### Compression mod (`mods/compress/`)

C ABI with JSON input/output: `rb_compress_init`, `rb_compress`, `rb_compress_free`, and related symbols documented at the top of `feed_app/mods/compress/natasha/src/lib.rs`. The app loads the first `.so` in `mods/compress/` that initializes with the models in `data/squeeze/`.

### Classification mod (`mods/classify/`)

Assigns labels and numeric features to cards without hiding anything on its own. The interface (`export_classify!`) is defined in `feed_app/rb_mod/src/classify.rs` and is run by `rb-classify` from `cards_proto`. No ready-made mods of this kind are in the repository yet.

### UI module (`feed_app/app/src/modules/`)

A module implements one feature end to end: trigger, state, rendering, and its section in ⚙. The core (`core_ui/`) handles the feed, input, ⚙, and theme; a module interacts with the app solely through `Cx`.

1. Create `modules/<name>.rs` implementing the `Module` trait (`core_ui/module.rs`). All trait methods have empty default implementations, so implement only what you need: `event` (word tap, double tap, long press, library switch), `keys`, `pointer`, `poll` (background work), `settings` for a `Slot` in ⚙, `load`/`save` for a key in `settings.json`, `card_text`, or buttons to the left of ⚙.
2. Declare `pub(crate) const ORDER: u32 = …;` and `pub(crate) fn new() -> Box<dyn crate::core_ui::Module>` in the file. `build.rs` automatically discovers these files and wires them into `modules/mod.rs` in ascending `ORDER`: the first module returning `Flow::Eat` claims the input. Put `#![cfg(not(target_os = "android"))]` at the top of the file if a module is desktop-only.
3. If a module needs a new capability, add it to the core in one place: a new `Event` variant, `Cx` method, defaulted `Module` method, or `Slot`. Modules do not reference each other; shared state lives in the core.

Examples from simple to complex: `hidden.rs`, `word.rs`, `marks.rs`, `ocr.rs`.

## Data

Everything the app writes lives in `feed_app/data/` and is ignored by git: settings, reading log, notes, earned bytes (`earned.json`), collection, caches, and crash reports (`data/crash/`). Crash reports stay on the device and are never uploaded.

## License

Readbait's source code is licensed under the MIT License; see [LICENSE](LICENSE).

Rust dependencies are licensed under MIT, Apache-2.0, BSD, Zlib, ISC, Unicode-3.0, BSL-1.0, and MPL-2.0 (`cssparser` and `selectors` via `dom_smoothie`, used unmodified). All of these licenses are compatible with MIT.

The converter also supports `mupdf` (AGPL-3.0) and `html2md` (GPL-3.0) backends for comparison only, disabled by default. Building with `--features mupdf,html2md` places the resulting binary under AGPL/GPL terms, so such a build cannot be distributed under MIT.

Third-party assets are not tracked in git, but `build.sh` bundles them into the APK. Each has its own license that must be complied with when distributing the APK:

| Asset | License | Requirement |
|---|---|---|
| PDFium (`libpdfium.so`) | BSD-3-Clause, Apache-2.0 | retain license texts (included in the `pdfium-binaries` archive) |
| OCR models (PaddleOCR PP-OCRv5) | Apache-2.0 | credit source and license |
| `ru.bin` dictionary (Wiktionary via kaikki.org) | CC BY-SA 4.0 | attribute Wiktionary and kaikki.org; the compiled dictionary is under CC BY-SA 4.0 |
| `en.bin` dictionary (Princeton WordNet 3.0) | WordNet License | retain the Princeton copyright notice |
| Compression models (Natasha/Slovnet, spaCy `en_core_web_sm`) | MIT | retain attribution |

The app does not bundle fonts and uses system fonts instead.
