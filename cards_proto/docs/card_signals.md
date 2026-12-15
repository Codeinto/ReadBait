# Что можно знать о карточке

The card is a byte range `text.md[start..end]` plus labels. The stages are kept separate:
- **cutting + labelling:** `cards_proto` → `out/cards.json`;
- **filtering + scoring:** `feed_data` → `out/feed.json`;
- **ordering:** the app / feed order.

Labelling never hides anything; only the filter decides that.

## 1. Already exists

### Card (`out/cards.json`, from `cards_proto`)
| field | what it is | how it's computed |
|---|---|---|
| `id`, `source`, `start`, `end` | byte range in the source's text.md | cutter |
| `order` | position inside the source | cutter |
| `heading_path` | the chain of headings above the card | Markdown headings before `start` |
| `layer` | `feed` / `reference` | Notes / References / Bibliography / Примечания … sections |
| `junk` | junk label (now: padded table cells) | `junk_info.reasons` contains `padding` |
| `toc` | table-of-contents label (not junk) | ≥2 dot leaders `........ 123` |
| `image_page` | picture page (not junk) | <80 bytes of text besides `{{img}}` |
| `junk_info.run_share` (= `score`) | share of characters in runs of ≥4 identical characters | |
| `junk_info.ratio` | zstd-1 ratio: compressed / original | |
| `junk_info.z_len` | z-score of the ratio within its source and length band (+ = repetitive) | |
| `junk_info.tokens` | words actually visible (without URLs, padding, markup) | |

### Source (`cards.json → sources`, plus `meta.json` from the converter)
- name, input file, `kind` (markdown/code), size, blake3 of text.md, card counts;
- converter route (`routed_to`: epub-htmd, pdfium, fb2, txt…), pages, images, encoding, header/footer/hyphen cleanup, time.

### Feed (`out/feed.json`, from `feed_data`; the feed thread)
- `k`: card type: prose / dialogue / tech / code;
- `e`: entry score (how well the card works as the first thing you read), `q`: type weight;
- `h`: hook line;
- `i`/`n`: position in the section, `pos`: in the text;
- `pv`/`nx`: neighbours in the same text.

### Cutter (computed, not saved yet)
- what the card was cut on: heading / paragraph / line / sentence / word / mid-word.
  This is a direct signal of how clean the card's start is (starts are what matter).

## 2. Cheap heuristics (a pass over the card's text, microseconds)
Form and structure:
- length in characters/words, number of sentences, average sentence length, reading time;
- start: a heading, the start of a section, the start of a paragraph, lowercase (mid-sentence), with a speaker's name;
- shares: letters / digits / symbols / Cyrillic / Latin / Greek / uppercase;
- structure: list (share of `-`/`1.` lines), table (`|` lines), quote/verse (`>`), code (symbols, keywords), formulas;
- references: density of links, `[n]`, `↩`, footnotes; index ("term, 123, 456"); bibliography.

Content (rule-based, no AI):
- dialogue (speaker names, `—` replies, quotation marks), direct speech;
- question / exclamation in the first sentence, length of the first sentence (hook);
- numbers, dates, years, money; proper names (capital letters mid-sentence);
- aphorism: a short card or paragraph ending in a full stop, without links.

Boilerplate and duplicates:
- copyright pages, licences (Project Gutenberg), "Also by…", book tables of contents made of links;
- near-duplicate cards (simhash / minhash over word shingles): the same text in txt and epub, repeated tables.

## 3. Algorithms (heavier; can run once per source)
- TF-IDF / YAKE keywords per card; how "new" a card is relative to its neighbours (topic shift, TextTiling);
- embeddings (local model): card similarity, topic clusters, "more like this", source diversity in the feed;
- language model: interest/quality score, card title, short summary, entry tag (story / idea / fact / how-to), tone;
- user behaviour: "→ дальше", time on card, skips. This is the strongest signal of interest; once the app exists it can retrain the weights.

## 4. How to use it
- **Classification (labels, never hiding):** `junk`, `toc`, `image_page`, `reference`, card type (prose/dialogue/list/table/code), boilerplate, duplicate, start quality.
- **Filtering (a separate stage):** which labels are excluded by default (now `junk` and the reference layer), with flags like `--include-junk` to bring them back.
- **Scoring/ordering:** entry score, interest, balance across sources and topics.

## 5. Classification mods (`rb-classify`)
`cargo run --release --bin rb-classify` (or `feed_app/run.sh`) runs the mods in
`feed_app/mods/classify/` and writes `out/classes.json`: per card `labels` and
`features`, keys `<mod>.<key>`. Built-in: form, stats, position, lang, rarity,
dups (table in `feed_app/mods/classify/README.md`). Any executable there is an
external mod (JSONL in/out, for LLMs and other slow methods); results are
cached per mod in `out/classify_cache/`. Labels only, nothing is hidden.
