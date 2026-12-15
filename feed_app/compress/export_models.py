"""Exports the compression models for the Rust side (app/src/sq/) to
data/squeeze/{ru,en}.bin. Run once with compress/.venv (natasha, spacy,
en_core_web_sm): compress/.venv/bin/python compress/export_models.py data/squeeze

File format (little endian): b"RBM1", u32 count, then entries:
  u16 name length, name (utf-8), u8 kind (0 f32, 1 u8, 2 i32, 3 text, 4 u64), u8 ndim,
  u32 dims..., u64 byte length, bytes.
"""
import os
import struct
import sys

import numpy as np


class Out:
    def __init__(self):
        self.items = []

    def arr(self, name, a):
        a = np.ascontiguousarray(a)
        kind = {np.dtype('float32'): 0, np.dtype('uint8'): 1, np.dtype('int32'): 2, np.dtype('uint64'): 4}[a.dtype]
        self.items.append((name, kind, a.shape, a.tobytes()))

    def text(self, name, lines):
        b = '\n'.join(lines).encode('utf-8')
        self.items.append((name, 3, (len(lines),), b))

    def save(self, path):
        with open(path, 'wb') as f:
            f.write(b'RBM1' + struct.pack('<I', len(self.items)))
            for name, kind, shape, b in self.items:
                n = name.encode()
                f.write(struct.pack('<H', len(n)) + n + struct.pack('<BB', kind, len(shape)))
                f.write(struct.pack('<%dI' % len(shape), *shape) + struct.pack('<Q', len(b)) + b)
        print(path, os.path.getsize(path) // 1024, 'KB')


def ru(path):
    from natasha import NewsEmbedding, NewsSyntaxParser
    p = NewsSyntaxParser(NewsEmbedding())
    m, enc = p.infer.model, p.infer.encoder
    o = Out()
    o.text('words', enc.words_vocab.items)
    o.text('shapes', enc.shapes_vocab.items)
    o.text('rels', p.infer.decoder.rels_vocab.items)
    o.arr('navec.indexes', m.emb.word.indexes.array)
    o.arr('navec.codes', m.emb.word.codes.array.astype(np.float32))
    o.arr('shape.emb', m.emb.shape.weight.array.astype(np.float32))
    for i, l in enumerate(m.encoder.layers):
        o.arr(f'cnn{i}.w', l.conv.weight.array.astype(np.float32))
        o.arr(f'cnn{i}.b', l.conv.bias.array.astype(np.float32))
        for k in ('weight', 'bias', 'mean', 'std'):
            o.arr(f'cnn{i}.bn.{k}', getattr(l.norm, k).array.astype(np.float32))
    for h in ('head', 'rel'):
        x = getattr(m, h)
        o.arr(f'{h}.head.w', x.head.proj.weight.array.astype(np.float32))
        o.arr(f'{h}.head.b', x.head.proj.bias.array.astype(np.float32))
        o.arr(f'{h}.tail.w', x.tail.proj.weight.array.astype(np.float32))
        o.arr(f'{h}.tail.b', x.tail.proj.bias.array.astype(np.float32))
        o.arr(f'{h}.root', x.root.array.astype(np.float32))
        o.arr(f'{h}.kernel', x.kernel.array.astype(np.float32))
    o.save(path)


def en(path):
    """spaCy en_core_web_sm: tokenizer rules, NORM lookups, tok2vec and parser weights."""
    import json
    import spacy
    from spacy.symbols import IDS
    from spacy.tokenizer import Tokenizer
    from spacy.attrs import NORM
    from spacy.strings import get_string_id
    nlp = spacy.load('en_core_web_sm', disable=['ner', 'lemmatizer'])
    tk = nlp.tokenizer
    o = Out()
    pats = {k: getattr(tk, k).__self__.pattern if getattr(tk, k) else '' for k in ('prefix_search', 'suffix_search', 'infix_finditer', 'url_match')}
    o.text('tok.patterns', [json.dumps(pats)])
    rules = {k: [[s[65], s.get(67, '')] for s in v] for k, v in tk.rules.items()}
    o.text('tok.rules', [json.dumps(rules)])
    # special cases the tokenizer also searches for across tokens (PhraseMatcher on ORTH)
    plain = Tokenizer(nlp.vocab, rules={}, prefix_search=tk.prefix_search, suffix_search=tk.suffix_search,
                      infix_finditer=tk.infix_finditer, token_match=tk.token_match, url_match=tk.url_match)
    matcher = [[k, [t.text for t in plain(k)]] for k in sorted(tk.rules)
               if not tk.faster_heuristics or tk.find_prefix(k) or tk.find_infix(k) or tk.find_suffix(k) or ' ' in k]
    o.text('tok.matcher', [json.dumps(matcher)])
    # NORM: lookup tables in order, then lower()
    f, tables = nlp.vocab.lex_attr_getters[NORM], []
    while hasattr(f, 'args'):
        tables += list(f.args[1])
        f = f.args[0]
    assert f('AbC') == 'abc'
    norm = {}
    for t in tables:
        for k, v in t.items():
            norm.setdefault(k if isinstance(k, int) else get_string_id(k), v)
    o.arr('norm.keys', np.array(list(norm), dtype=np.uint64))
    o.text('norm.values', [json.dumps(list(norm.values()))])
    o.text('symbols', [json.dumps(IDS)])
    t2v = nlp.get_pipe('tok2vec').model
    embeds = [l for l in t2v.walk() if l.name == 'hashembed']
    for i, e in enumerate(embeds):
        o.arr(f'embed{i}.E', e.get_param('E'))
        o.arr(f'embed{i}.seed', np.array([e.attrs['seed']], dtype=np.int32))
    mx = [l for l in t2v.walk() if l.name == 'maxout']
    ln = [l for l in t2v.walk() if l.name == 'layernorm']
    for i, (m, l) in enumerate(zip(mx, ln)):
        o.arr(f'mx{i}.W', m.get_param('W'))
        o.arr(f'mx{i}.b', m.get_param('b'))
        o.arr(f'ln{i}.G', l.get_param('G'))
        o.arr(f'ln{i}.b', l.get_param('b'))
    p = nlp.get_pipe('parser')
    pm = p.model
    lin = sorted([l for l in pm.walk() if l.name == 'linear'], key=lambda l: l.get_param('W').shape[0])
    aff = [l for l in pm.walk() if l.name == 'precomputable_affine'][0]
    o.arr('lower.W', lin[0].get_param('W'))
    o.arr('lower.b', lin[0].get_param('b'))
    for k in ('W', 'b', 'pad'):
        o.arr(f'affine.{k}', aff.get_param(k))
    o.arr('upper.W', lin[1].get_param('W'))
    o.arr('upper.b', lin[1].get_param('b'))
    o.text('moves', [p.moves.get_class_name(i) for i in range(p.moves.n_moves)])
    o.save(path)


if __name__ == '__main__':
    out = sys.argv[1] if len(sys.argv) > 1 else 'data/squeeze'
    os.makedirs(out, exist_ok=True)
    ru(os.path.join(out, 'ru.bin'))
    en(os.path.join(out, 'en.bin'))
