#!/bin/sh
# Readbait feed: builds what changed and opens the feed window.
#   1. every order mod folder in mods/order/ -> mods/order/<name>.so
#   2. «Слово дня» (mods/topic)
#   3. the compression venv and models (first run only)
#   4. the app, then starts it
# A ready-made mod can also be dropped in as a .so file: it is picked up as is.
set -e
cd "$(dirname "$0")"

for d in mods/order/*/; do
    [ -f "$d/Cargo.toml" ] || continue
    name=$(basename "$d")
    cargo build --release --quiet --manifest-path "$d/Cargo.toml" --target-dir target/mods
    # only when changed, and via rename: a running app keeps its loaded copy (cp over it crashed it)
    if ! cmp -s "target/mods/release/lib$name.so" "${d%/}.so"; then
        cp "target/mods/release/lib$name.so" "${d%/}.so.tmp" && mv -f "${d%/}.so.tmp" "${d%/}.so"
    fi
done

# «Слово дня» (optional module, app/src/topic.rs): delete mods/topic and data/topic to remove it
if [ -f mods/topic/Cargo.toml ]; then
    nice -n 19 cargo build --release --quiet -j 4 --manifest-path mods/topic/Cargo.toml || echo "слово дня не собралось, лента работает без него" >&2
fi

# text compression on long press: Natasha + spaCy in compress/.venv, set up once;
# the app starts it only while a card is held
if [ ! -f compress/.venv/.ok ]; then
    echo "сжатие: ставлю natasha и spacy в compress/.venv (один раз)…" >&2
    (python3 -m venv compress/.venv && compress/.venv/bin/pip install -q natasha spacy \
        && compress/.venv/bin/python -m spacy download en_core_web_sm && touch compress/.venv/.ok) \
        || echo "сжатие не установилось, лента работает без него" >&2
fi

# models of the compression mod (mods/compress/natasha), exported once from the venv
if { [ ! -f data/squeeze/ru.bin ] || [ ! -f data/squeeze/en.bin ]; } && [ -f compress/.venv/.ok ]; then
    compress/.venv/bin/python compress/export_models.py data/squeeze || echo "модели сжатия не выгрузились" >&2
fi

cargo run --release --quiet -p readbait -- "$@"
