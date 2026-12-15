#!/usr/bin/env python3
"""The sounds of a collected card's reveal (variant «F2»),
made from scratch — nothing sampled. Run at APK build time (android/build.sh);
the phone plays them with SoundPool (Main.java), the computer stays silent.

  python3 make.py <out dir>   -> star_0..4.wav, scan.wav, final.wav (44.1 kHz, stereo, 16-bit)

When they play (modules/collection.rs): each star as it lights (star_i, i cycling
0..4, a small pan per star), scan as each line starts to draw, final 0.9 s before
the tier's frame flashes (its swell lands on the flash). Nothing for the sky or
the word's flight: that silence is meant. Deterministic (fixed seeds); numpy only
(the filters are second-order Butterworth biquads written out)."""

import sys
import wave
from pathlib import Path

import numpy as np

SR = 44_100
F = [293.7, 349.2, 440.0, 523.3, 587.3]  # D4 F4 A4 C5 D5 (D minor 7, matches final.wav)
D = 146.8
RNG = np.random.default_rng(2)


def tt(d):
    return np.arange(int(d * SR)) / SR


# ---------------------------------------------------------------- filters (RBJ biquads, Butterworth Q)

def biquad(x, b, a):
    b0, b1, b2 = (v / a[0] for v in b)
    a1, a2 = a[1] / a[0], a[2] / a[0]
    y = np.empty_like(x)
    x1 = x2 = y1 = y2 = 0.0
    for i, v in enumerate(x.tolist()):
        o = b0 * v + b1 * x1 + b2 * x2 - a1 * y1 - a2 * y2
        x2, x1, y2, y1 = x1, v, y1, o
        y[i] = o
    return y


def _coef(kind, f, q=2**-0.5):
    w = 2 * np.pi * f / SR
    c, s = np.cos(w), np.sin(w)
    al = s / (2 * q)
    if kind == "lp":
        return [(1 - c) / 2, 1 - c, (1 - c) / 2], [1 + al, -2 * c, 1 - al]
    if kind == "hp":
        return [(1 + c) / 2, -(1 + c), (1 + c) / 2], [1 + al, -2 * c, 1 - al]
    return [al, 0, -al], [1 + al, -2 * c, 1 - al]  # band-pass, 0 dB at the centre


def lp(x, f):
    return biquad(x, *_coef("lp", f))


def hp(x, f):
    return biquad(x, *_coef("hp", f))


def bp(x, lo, hi):
    c = (lo * hi) ** 0.5
    return biquad(x, *_coef("bp", c, c / (hi - lo)))


def conv(x, h):
    n = len(x) + len(h) - 1
    m = 1 << (n - 1).bit_length()
    return np.fft.irfft(np.fft.rfft(x, m) * np.fft.rfft(h, m), m)[:n]


# ---------------------------------------------------------------- the small sounds

def soft_reverb(x, d=1.3, mix=0.38, cutoff=2400):
    rng = np.random.default_rng(42)
    t = tt(d)
    h = rng.standard_normal(len(t)) * np.exp(-t / (d / 5.5))
    h[: int(0.015 * SR)] = 0
    h = lp(h, cutoff)
    wet = conv(x, h)[: len(x) + int(0.6 * SR)]
    wet *= np.max(np.abs(x)) / max(1e-9, np.max(np.abs(wet))) * mix
    out = np.zeros_like(wet)
    out[: len(x)] += x * (1 - mix * 0.5)
    out += wet
    return out


def scan():
    # Silent placeholder so Main.java asset loading stays intact without scanner chatter
    return np.zeros(int(0.05 * SR))


def star(i):
    f = F[i]
    t = tt(0.50)
    fi = f * (1 - 0.03 * np.exp(-t / 0.035))  # gentle upward bloom
    ph = 2 * np.pi * np.cumsum(fi) / SR
    att = np.minimum(1.0, t / 0.018) ** 2
    x = (np.sin(ph) * np.exp(-t / 0.22) + 0.18 * np.sin(2 * ph) * np.exp(-t / 0.10)) * att
    return soft_reverb(x, d=1.3, mix=0.38, cutoff=2400)


# ---------------------------------------------------------------- final (0 = file start, the frame flashes at 0.9 s)

def ir(d=4.5):
    t = tt(d)
    h = RNG.standard_normal(len(t)) * np.exp(-t / (d / 6.5))
    h[: int(0.04 * SR)] = 0
    return lp(h, 3800)


def boom(f, d, a):
    t = tt(d)
    x = np.sin(2 * np.pi * f * t * (1 + 0.25 * np.exp(-t / 0.08))) * np.exp(-t / 1.1)
    x += 0.3 * np.sin(2 * np.pi * 2.01 * f * t) * np.exp(-t / 0.6)
    x += lp(RNG.standard_normal(len(t)), 400) * np.exp(-t / 0.05) * 0.6
    return x * a


def bowl(f, d, a):
    t = tt(d)
    x = sum(g * np.sin(2 * np.pi * f * r * t) * np.exp(-t / dec) for r, g, dec in [(1, 1, 2.2), (2, 0.4, 1.2), (3, 0.15, 0.7)])
    return x * np.minimum(1, t / 0.01) * a


def choir(notes, d, att, rel, a):
    t = tt(d)
    out = np.zeros(len(t))
    for f in notes:
        v = np.zeros(len(t))
        for det in (-0.0025, 0, 0.003):
            fi = f * (1 + det) * (1 + 0.004 * np.sin(2 * np.pi * 4.8 * t))
            ph = np.cumsum(fi) / SR
            v += 2 * (ph - np.floor(ph + 0.5))  # saw
        out += bp(v, 400, 600) + 0.5 * bp(v, 750, 950) + 0.12 * bp(v, 2300, 2600)
    env = np.minimum(1, t / att) * np.clip((d - t) / rel, 0, 1)
    return out * env / len(notes) * a


def final():
    h = ir()
    x = np.zeros(int(5.0 * SR))

    def put(y, at):
        o = int(at * SR)
        n = min(len(y), len(x) - o)
        x[o : o + n] += y[:n]

    hit = np.zeros(int(0.9 * SR))
    b = boom(98, 0.3, 1)
    hit[: len(b)] += b
    w = conv(hit, h)[: len(hit)][::-1]
    w = w / np.max(np.abs(w)) * np.linspace(0, 1, len(w)) ** 2 * 0.35
    put(w, 0.0)  # the reversed swell, landing on the flash
    put(boom(D / 2, 2.0, 0.10), 0.9)
    put(lp(bowl(D, 4.0, 0.14), 900), 0.9)
    put(choir([D, 1.5 * D], 3.0, 0.25, 2.0, 0.06), 0.95)
    wet = conv(x, h)[: len(x)]
    wet *= np.max(np.abs(x)) / max(1e-9, np.max(np.abs(wet))) * 0.45
    return x * (1 - 0.45) + wet


# ---------------------------------------------------------------- output

def save(path, x, gain, stereo_delay=True):
    """`gain` scales samples as they are (final is normalised first, the rest follow its scale)."""
    d = int(0.017 * SR) if stereo_delay else 0
    r = np.concatenate([np.zeros(d), x])[: len(x)]
    pcm = (np.clip(np.stack([x, r]).T * gain, -1, 1) * 32767).astype("<i2")
    with wave.open(str(path), "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes(pcm.tobytes())


if __name__ == "__main__":
    out = Path(sys.argv[1] if len(sys.argv) > 1 else ".")
    out.mkdir(parents=True, exist_ok=True)
    fin = final()
    g = (1 / 1.3) / np.max(np.abs(fin))
    save(out / "final.wav", fin, g)
    stars = [star(i) for i in range(5)]
    sg = 0.55 * (1 / 1.3) / max(np.max(np.abs(s)) for s in stars)  # stars peak ~0.55 of the final
    for i, s in enumerate(stars):
        save(out / f"star_{i}.wav", s, sg, stereo_delay=False)  # the pan per star is SoundPool's
    save(out / "scan.wav", scan(), sg, stereo_delay=False)
