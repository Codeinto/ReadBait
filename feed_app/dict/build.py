#!/usr/bin/env python3
"""Builds the tap-a-word dictionaries: dict/ru.tsv and dict/en.tsv.

Sources (downloaded once into dict/src/, can be deleted after the build):
  ru: Russian Wiktionary via kaikki.org (ru-extract.jsonl.gz, ~300 MB) — definitions in
      Russian plus every inflected form from the declension/conjugation tables;
  en: Princeton WordNet 3.0 — glosses, and the irregular forms (went -> go).

Output: one line per key, sorted bytewise (LC_ALL=C), so the app binary-searches the
file on disk and keeps nothing in memory:
  key \t pos#rank \t gloss ‖ gloss ‖ gloss a headword (several lines for homonyms); higher rank
                                          first (en: WordNet sense frequency; ru: lowercase
                                          entries before names, then Wiktionary's order)
  key \t =lemma|lemma                       an inflected form pointing to its lemmas
Keys are lowercase, without stress marks, ё -> е.

Streams everything; the only big step is `sort` with a capped buffer.
"""
import gzip, json, os, re, subprocess, sys, tarfile, urllib.request

HERE = os.path.dirname(os.path.abspath(__file__))
SRC = os.path.join(HERE, "src")
RU_URL = "https://kaikki.org/dictionary/downloads/ru/ru-extract.jsonl.gz"
WN_URL = "https://wordnetcode.princeton.edu/3.0/WordNet-3.0.tar.gz"
MAX_SENSES = 4
MAX_GLOSS = 320


def key(w):
    w = w.replace("́", "").replace("̀", "").lower().replace("ё", "е")
    return w.strip()


def clean(s):
    s = re.sub(r"\s+", " ", s.replace("\t", " ")).strip()
    return s if len(s) <= MAX_GLOSS else s[: MAX_GLOSS - 1].rstrip() + "…"


def fetch(url, path):
    if not os.path.exists(path):
        print(f"скачиваю {url}", file=sys.stderr)
        tmp = path + ".part"
        urllib.request.urlretrieve(url, tmp)
        os.replace(tmp, path)


def finish(raw, out):
    """Sort the raw lines, merge duplicate form lines, write `out`."""
    env = dict(os.environ, LC_ALL="C")
    srt = raw + ".sorted"
    subprocess.run(["sort", "-u", "-S", "256M", "-o", srt, raw], check=True, env=env)
    os.remove(raw)
    n = 0
    with open(srt, encoding="utf-8") as f, open(out + ".tmp", "w", encoding="utf-8") as o:
        pend_k, pend = None, []

        def flush():
            nonlocal n
            if pend_k is not None and pend:
                o.write(f"{pend_k}\t={'|'.join(dict.fromkeys(pend))}\n")
                n += 1

        for line in f:
            k, v = line.rstrip("\n").split("\t", 1)
            if v.startswith("="):
                if k != pend_k:
                    flush()
                    pend_k, pend = k, []
                pend.extend(v[1:].split("|"))
            else:
                if k != pend_k:
                    flush()
                    pend_k, pend = None, []
                o.write(line)
                n += 1
        flush()
    os.remove(srt)
    os.replace(out + ".tmp", out)
    print(f"{os.path.basename(out)}: {n} строк, {os.path.getsize(out) >> 20} МБ", file=sys.stderr)


def build_ru():
    gz = os.path.join(SRC, "ru-extract.jsonl.gz")
    fetch(RU_URL, gz)
    raw = os.path.join(HERE, "ru.raw")
    heads = 0
    seen = {}
    with gzip.open(gz, "rt", encoding="utf-8") as f, open(raw, "w", encoding="utf-8") as o:
        for line in f:
            if '"lang_code": "ru"' not in line:
                continue
            d = json.loads(line)
            if d.get("lang_code") != "ru":
                continue
            word = d.get("word", "")
            k = key(word)
            if not k or " " in k:
                continue
            glosses = []
            for s in d.get("senses", []):
                fo = s.get("form_of") or s.get("alt_of")
                if fo:
                    for t in fo:
                        lk = key(t.get("word", ""))
                        if lk and lk != k and " " not in lk:
                            o.write(f"{k}\t={lk}\n")
                    continue
                g = " ".join(s.get("glosses", [])[-1:])
                g = clean(g)
                if g and g not in glosses:
                    glosses.append(g)
            if glosses:
                nth = seen.get(k, 0)
                seen[k] = nth + 1
                rank = (1000 if word[:1].islower() else 0) - nth
                o.write(f"{k}\t{d.get('pos', '')}#{rank}\t{' ‖ '.join(glosses[:MAX_SENSES])}\n")
                heads += 1
                for fm in d.get("forms", []):
                    fk = key(fm.get("form", ""))
                    if fk and fk != k and " " not in fk and len(fk) < 40 and not fk.startswith("-"):
                        o.write(f"{fk}\t={k}\n")
    print(f"ru: {heads} статей", file=sys.stderr)
    finish(raw, os.path.join(HERE, "ru.tsv"))


def build_en():
    tgz = os.path.join(SRC, "WordNet-3.0.tar.gz")
    fetch(WN_URL, tgz)
    wn = {}
    with tarfile.open(tgz) as t:
        for m in t.getmembers():
            b = os.path.basename(m.name)
            if m.isfile() and (b.startswith("data.") or b.startswith("index.") or b.endswith(".exc")):
                wn[b] = t.extractfile(m).read().decode("utf-8", "replace")
    raw = os.path.join(HERE, "en.raw")
    names = {"noun": "noun", "verb": "verb", "adj": "adj", "adv": "adv"}
    with open(raw, "w", encoding="utf-8") as o:
        for pos in names:
            gloss = {}
            for line in wn[f"data.{pos}"].splitlines():
                if line.startswith(" ") or "|" not in line:
                    continue
                off = line.split(" ", 1)[0]
                g = line.split("|", 1)[1].strip()
                g = re.split(r';\s*"', g)[0].strip().rstrip(";")
                gloss[off] = g
            for line in wn[f"index.{pos}"].splitlines():
                if line.startswith(" "):
                    continue
                p = line.split()
                lemma = p[0]
                if "_" in lemma:
                    continue
                cnt = int(p[2])
                offs = p[-cnt:] if cnt else []
                gs = []
                for off in offs:
                    g = clean(gloss.get(off, ""))
                    if g and g not in gs:
                        gs.append(g)
                if gs:
                    freq = int(p[-cnt - 1]) if cnt else 0
                    o.write(f"{key(lemma)}\t{names[pos]}#{freq}\t{' ‖ '.join(gs[:MAX_SENSES])}\n")
            for line in wn.get(f"{pos}.exc", "").splitlines():
                p = line.split()
                if len(p) >= 2 and "_" not in p[0]:
                    o.write(f"{key(p[0])}\t={'|'.join(key(x) for x in p[1:])}\n")
    finish(raw, os.path.join(HERE, "en.tsv"))


if __name__ == "__main__":
    os.makedirs(SRC, exist_ok=True)
    which = sys.argv[1:] or ["en", "ru"]
    if "en" in which:
        build_en()
    if "ru" in which:
        build_ru()
