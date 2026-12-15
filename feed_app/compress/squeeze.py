"""Text compression for the Readbait feed: one long press on a card = one pass.

The app starts this process when a press on a card begins (argv: ru | en), so
the model loads while the user holds; it reads one line {"paras": [...]},
prints {"drops": [[[start, end], ...], ...]} (UTF-8 byte ranges to delete from
each paragraph) and exits. Nothing runs in the background between presses.

A pass removes the next layer of secondary material still in the text, by the
dependency tree: 1) brackets, parentheticals, appositions, adverbs;
2) relative and adverbial clauses, adjectives; 3) prepositional and other
modifiers, extra conjuncts; 4) sentences weaker than the median. A layer that
removes too little joins the next one. The first sentence, negations and the
subject/verb/object skeleton stay. Russian: Natasha. English: spaCy en_core_web_sm.
"""

import json
import re
import sys

# dependency relation -> removal cost (lower goes first); UD (Natasha) and ClearNLP (spaCy)
REL = {
    "discourse": 1.0, "intj": 1.0, "vocative": 1.0,
    "parataxis": 1.6, "appos": 1.8,
    "advmod": 2.6, "npadvmod": 3.0,
    "acl:relcl": 3.2, "relcl": 3.2, "acl": 3.4, "advcl": 3.4,
    "amod": 3.8,
    "nmod": 4.6, "prep": 4.6, "obl": 5.0, "nummod": 5.5,
    "conj": 6.0,
}
NEG = {"не", "ни", "нет", "not", "n't", "no", "never", "neither", "nor", "без", "without"}
KEEP_WORDS = {"и", "а", "но", "или", "либо", "зато", "and", "or", "but", "yet", "so"}
REL_WORDS = ("котор", "чей", "чья", "чьё", "чьи", "who", "whom", "whose", "which", "where")
OPEN = {"(": ")", "[": "]", "«": "»", "\"": "\"", "„": "“", "“": "”"}
SOFT_PUNCT = {",", ";", ":", "—", "–", "-"}
END_PUNCT = {".", "!", "?", "…", "?!", "!?", "..."}

_ru = None
_en = None


def ru():
    global _ru
    if _ru is None:
        from natasha import Doc, NewsEmbedding, NewsSyntaxParser, Segmenter

        seg, syn = Segmenter(), NewsSyntaxParser(NewsEmbedding())

        def parse(text):
            d = Doc(text)
            d.segment(seg)
            d.parse_syntax(syn)
            out = []
            for s in d.sents:
                toks = s.tokens
                idx = {t.id: i for i, t in enumerate(toks)}
                out.append([(t.start, t.stop, t.text, idx.get(t.head_id, -1), t.rel or "") for t in toks])
            return out

        _ru = parse
    return _ru


def en():
    global _en
    if _en is None:
        import spacy

        nlp = spacy.load("en_core_web_sm", disable=["ner", "lemmatizer"])

        def parse(text):
            out = []
            for s in nlp(text).sents:
                base = s.start
                out.append([
                    (t.idx, t.idx + len(t.text), t.text, -1 if t.head.i == t.i else t.head.i - base, t.dep_)
                    for t in s
                ])
            return out

        _en = parse
    return _en


def lang_of(text):
    cyr = sum(1 for c in text if "Ѐ" <= c <= "ӿ")
    lat = sum(1 for c in text if c.isascii() and c.isalpha())
    return "ru" if cyr >= lat * 0.5 and cyr > 0 else "en"


def is_punct(tok):
    return not any(c.isalnum() for c in tok[2])


def subtree(sent, i, kids):
    seen, stack = {i}, [i]
    while stack:  # parsers can return cycles: visit each token once
        for k in kids[stack.pop()]:
            if k not in seen:
                seen.add(k)
                stack.append(k)
    return list(seen)


def candidates(sent, si):
    """Removable token sets of one sentence: (cost, sentence index, token indexes)."""
    n = len(sent)
    kids = [[] for _ in range(n)]
    for i, t in enumerate(sent):
        if 0 <= t[3] < n and t[3] != i:
            kids[t[3]].append(i)
    depth = [0] * n
    for i in range(n):
        j, d = i, 0
        while 0 <= sent[j][3] < n and sent[j][3] != j and d < n:
            j, d = sent[j][3], d + 1
        depth[i] = d
    words = [i for i in range(n) if not is_punct(sent[i])]
    if len(words) < 4:
        return []
    first = words[0]
    out = []
    for i, t in enumerate(sent):
        rel = t[4].split(":")[0] if t[4] not in REL else t[4]
        cost = REL.get(t[4], REL.get(rel))
        if cost is None or t[2].lower() in NEG or t[2].lower() in KEEP_WORDS:
            continue
        toks = [k for k in sorted(subtree(sent, i, kids)) if not (k == n - 1 and sent[k][2] in END_PUNCT)]
        if t[4] == "conj":  # spaCy hangs "and" / "," on the first conjunct: take them along
            k = toks[0] - 1
            while k > t[3] and sent[k][4] in ("cc", "punct", "preconj"):
                toks.insert(0, k)
                k -= 1
        if first in toks or any(sent[k][4] in ("nsubj", "root", "ROOT") for k in toks if k == i):
            continue  # never cut the start of a sentence (it would lose its capital letter)
        if t[4] not in ("acl:relcl", "relcl", "acl") and any(
            sent[k][2].lower().startswith(REL_WORDS) for k in toks
        ):
            continue  # "в которых" holds its clause together
        wl = [k for k in toks if not is_punct(sent[k])]
        if not wl or len(wl) > 0.6 * len(words):
            continue
        out.append((cost + 0.12 * min(len(wl), 12) - 0.35 * depth[i], si, toks, t[4] if t[4] in REL else rel))
    # bracketed spans: cheapest of all
    for i, t in enumerate(sent):
        if t[2] in ("(", "["):
            close = OPEN[t[2]]
            for j in range(i + 1, n):
                if sent[j][2] == close:
                    if i > first:
                        out.append((0.5, si, list(range(i, j + 1)), "("))
                    break
    return out


def clean_punct(sent, gone):
    """Drops punctuation left dangling after token removal."""
    n = len(sent)
    kept = [i for i in range(n) if i not in gone]
    changed = True
    while changed:
        changed = False
        for pos, i in enumerate(kept):
            t = sent[i][2]
            prev = sent[kept[pos - 1]][2] if pos > 0 else None
            nxt = sent[kept[pos + 1]][2] if pos + 1 < len(kept) else None
            drop = False
            if t in SOFT_PUNCT and nxt in SOFT_PUNCT and kept[pos + 1] > i + 1:
                gone.add(kept[pos + 1])  # "X, [who ...] , wrote": both commas go
                drop = True
            elif t in SOFT_PUNCT and (
                prev is None or prev in SOFT_PUNCT or prev in OPEN or nxt is None or nxt in END_PUNCT
                or (nxt in OPEN.values() and nxt not in OPEN)
            ):
                drop = True
            elif t in SOFT_PUNCT and (
                (i + 1 < n and i + 1 in gone and run_end(sent, gone, i, 1) in SOFT_PUNCT)
                or (i > 0 and i - 1 in gone and run_end(sent, gone, i, -1) in SOFT_PUNCT)
            ):
                drop = True  # "X, [who ...,] wrote": the pair of commas goes with the clause
            elif t in OPEN and nxt == OPEN[t]:
                gone.add(kept[pos + 1])
                drop = True
            if drop:
                gone.add(i)
                kept = [k for k in kept if k not in gone]
                changed = True
                break
    return gone


def run_end(sent, gone, i, step):
    """Text of the far token of the removed run next to token i."""
    k = i + step
    while 0 <= k + step < len(sent) and k + step in gone:
        k += step
    return sent[k][2]


def score_sentences(sents, text):
    words = [w.lower() for w in re.findall(r"\w{4,}", text)]
    freq = {}
    for w in words:
        k = w[:6]
        freq[k] = freq.get(k, 0) + 1
    out = []
    for s in sents:
        ws = [t[2].lower()[:6] for t in s if len(t[2]) >= 4 and t[2][0].isalnum()]
        out.append(sum(freq.get(w, 0) - 1 for w in ws) / (len(ws) + 2))
    return out


TIERS = [
    {"discourse", "intj", "vocative", "parataxis", "appos", "advmod", "npadvmod", "("},
    {"acl:relcl", "relcl", "acl", "advcl", "amod"},
    {"nmod", "prep", "obl", "nummod", "conj"},
]
MIN_PASS = 0.04  # a layer that removes less than this joins the next one in the same pass


def compress(paras):
    """One pass: removes the next layer of secondary material still in the text."""
    parsed = [((ru() if lang_of(p) == "ru" else en())(p) if p.strip() else []) for p in paras]
    total = sum(len(p.strip()) for p in paras) or 1
    gone = [[set() for _ in sents] for sents in parsed]

    def size(pi, si, toks):
        s = parsed[pi][si]
        return sum(s[k][1] - s[k][0] + 1 for k in toks if k not in gone[pi][si])

    cands = []
    for pi, sents in enumerate(parsed):
        for si, s in enumerate(sents):
            for cost, _, toks, rel in candidates(s, si):
                cands.append((cost, pi, si, toks, rel))
    cands.sort(key=lambda c: c[0])
    removed = 0
    for tier in TIERS:
        for cost, pi, si, toks, rel in cands:
            if rel not in tier:
                continue
            g = gone[pi][si]
            if all(k in g for k in toks):
                continue
            s = parsed[pi][si]
            words = [i for i in range(len(s)) if not is_punct(s[i])]
            left = [i for i in words if i not in g and i not in toks]
            if len(left) < max(2, 0.35 * len(words)):
                continue
            removed += size(pi, si, toks)
            g.update(toks)
        if removed >= MIN_PASS * total:
            break
    else:
        # last layer: sentences weaker than the median go; the first one stays
        flat = []
        for pi, sents in enumerate(parsed):
            sc = score_sentences(sents, paras[pi])
            flat += [(sc[si], pi, si) for si in range(len(sents)) if (pi, si) != (0, 0)]
        if flat:
            med = sorted(x[0] for x in flat)[len(flat) // 2]
            weak = [x for x in flat if x[0] < med] or [min(flat)]
            for _, pi, si in weak:
                gone[pi][si] = set(range(len(parsed[pi][si])))

    out = []
    for pi, sents in enumerate(parsed):
        text = paras[pi]
        spans = []
        for si, s in enumerate(sents):
            g = clean_punct(s, gone[pi][si]) if len(gone[pi][si]) < len(s) else gone[pi][si]
            for k in sorted(g):
                spans.append([s[k][0], s[k][1]])
        out.append(to_bytes(text, widen(text, merge(text, spans))))
    return out


def merge(text, spans):
    spans.sort()
    out = []
    for a, b in spans:
        if out and text[out[-1][1]:a].strip() == "":
            out[-1][1] = max(out[-1][1], b)
        else:
            out.append([a, b])
    return out


def widen(text, spans):
    """Each removed span takes one side's whitespace so no double spaces remain."""
    n = len(text)
    out = []
    for a, b in spans:
        before = a == 0 or text[a - 1].isspace()
        e = b
        while e < n and text[e].isspace():
            e += 1
        if before and e > b:
            b = e  # "a [x ]b"
        elif before:
            while a > 0 and text[a - 1].isspace():
                a -= 1  # "a[ x], b" / "a[ x]."
        out.append([a, b])
    return out


def to_bytes(text, spans):
    if not spans:
        return []
    # char offset -> byte offset
    acc, cb = [0], 0
    for ch in text:
        cb += len(ch.encode("utf-8"))
        acc.append(cb)
    return [[acc[a], acc[b]] for a, b in spans if b > a]


def main():
    # started when the press begins: the model loads while the user holds
    lang = sys.argv[1] if len(sys.argv) > 1 else "ru"
    try:
        (ru if lang == "ru" else en)()
    except Exception as e:
        print(json.dumps({"error": f"{lang}: {e}"}), flush=True)
        return
    line = sys.stdin.readline()
    if not line.strip():
        return  # press released early
    try:
        res = {"drops": compress(json.loads(line)["paras"])}
    except Exception as e:
        res = {"error": str(e)}
    print(json.dumps(res), flush=True)


if __name__ == "__main__":
    main()
