#!/usr/bin/env python3
# /// script
# requires-python = ">=3.9"
# dependencies = ["numpy"]
# ///
"""The hero film's sound: the upbeat piece of ../tools/music.py (15 bars at 120 beats a minute, 30
seconds) with accents on the film's beats: keys, stamps, a whoosh into a thump where each headline
lands, a rising run as the memory graph fills. All of it is made here, so it is free to use.

    audio.py <out.wav>

The times are those of hero.html; change one and change the other.
"""
import os, subprocess, sys, tempfile, wave
import numpy as np
HERE = os.path.dirname(os.path.abspath(__file__))
BED = os.path.join(tempfile.mkdtemp(), "bed.wav")
subprocess.run([sys.executable, os.path.join(HERE, "..", "tools", "music.py"), BED, "30", "upbeat", "15"], check=True)
SR = 44100
w = wave.open(BED); ch = w.getnchannels(); n = w.getnframes()
bed = np.frombuffer(w.readframes(n), '<i2').astype(np.float64).reshape(-1, ch) / 32768
if ch == 1: bed = np.repeat(bed, 2, axis=1)
N = len(bed); t = np.arange(N) / SR; rng = np.random.default_rng(7)

def lowpass(x, cutoff):                     # one-pole, run twice
    a = 1 - np.exp(-2 * np.pi * cutoff / SR); y = np.empty_like(x)
    for c in range(x.shape[1]):
        acc = 0.0; col = x[:, c]; out = y[:, c]
        for i in range(len(col)):
            acc += a * (col[i] - acc); out[i] = acc
    return y
def ramp(a, b, w=0.12):                     # 1 between a and b seconds, soft edges
    return np.clip((t - a) / w, 0, 1) * np.clip((b - t) / w, 0, 1)

# Beat 2, "Not in their cloud" (4-8 s): the music goes dull and distant, and opens again on 8.
dark = ramp(4.0, 8.0)[:, None]
mix = bed * (1 - dark) + lowpass(lowpass(bed, 500), 500) * dark * 1.25
mix *= 0.8

def add(sound, at, gain=1.0, pan=0.0):
    i = int(at * SR)
    if i < 0: sound = sound[-i:]; i = 0
    sound = sound[:max(0, N - i)]
    mix[i:i + len(sound), 0] += sound * gain * (1 - max(pan, 0))
    mix[i:i + len(sound), 1] += sound * gain * (1 + min(pan, 0))
def tt(sec): return np.arange(int(sec * SR)) / SR
def hit(sec=0.7, f0=95, f1=42):             # a low thump for a word landing
    x = tt(sec); f = f1 + (f0 - f1) * np.exp(-x * 18)
    click = rng.standard_normal(len(x)) * np.exp(-x * 220) * 0.25
    return (np.sin(2 * np.pi * np.cumsum(f) / SR) * np.exp(-x * 6.5) + click)
def whoosh(sec=0.45):                       # a rising breath of noise that ends on the beat
    x = tt(sec); nz = rng.standard_normal(len(x))
    nz = np.diff(np.concatenate([[0], np.cumsum(nz) - np.cumsum(np.concatenate([np.zeros(24), nz[:-24]]))])) / 6
    return nz * (x / sec) ** 2.5 * 0.5
def blip(note, sec=0.22, bright=0.3):       # a short pitched pop, for a mark of the graph
    x = tt(sec); f = 440 * 2 ** ((note - 69) / 12)
    return (np.sin(2 * np.pi * f * x) + bright * np.sin(4 * np.pi * f * x)) * np.exp(-x * 20) * np.minimum(x * 400, 1)
def tick():                                 # a key
    x = tt(0.03); return rng.standard_normal(len(x)) * np.exp(-x * 260)
def stamp():                                # a dull rubber stamp
    x = tt(0.25); return np.sin(2 * np.pi * 70 * x) * np.exp(-x * 26) + rng.standard_normal(len(x)) * np.exp(-x * 90) * 0.5

# The nine beats start here; each word lands with a whoosh into a thump.
BEATS = [0, 4, 8, 11, 14, 17, 23, 26, 28]
for b in BEATS[1:]:
    add(whoosh(), b - 0.45, 0.5); add(hit(), b, 0.55)
add(hit(0.9, 120, 38), 8, 0.5)              # "It stays yours": the biggest landing
# 1  Ask the real questions: three questions typed
for start in (0.5, 1.7, 2.9):
    for k in range(14): add(tick(), start + k * 0.055 + rng.uniform(-.008, .008), 0.10, rng.uniform(-.4, .4))
# 2  Not in their cloud: three stamps
for s in (5.5, 6.25, 7.0): add(stamp(), s, 0.6)
# 4  the small computers arrive one by one
for k, s in enumerate((11.5, 12.0, 12.5, 13.0)): add(blip(74 + [0, 2, 4, 7][k], 0.3), s, 0.22, -0.5 + k / 3)
# 6  It remembers: the graph's marks pop in, rising through D major pentatonic; the lines follow
PENT = [62, 64, 66, 69, 71, 74, 76, 78, 81, 83, 86]
for k in range(20): add(blip(PENT[k % 11] + 12 * (k // 11), 0.2), 17.25 + k * 0.11, 0.16, rng.uniform(-.7, .7))
add(blip(86, 0.5, 0.5), 19.75, 0.22)        # the pointer lights one up
#    You decide what (20-23): one forgotten (a falling pair), one pinned, one rewritten
add(blip(78, 0.18), 20.75, 0.22); add(blip(69, 0.3), 20.87, 0.22)
add(blip(81, 0.35, 0.6), 21.5, 0.22)
for k in range(10): add(tick(), 22.1 + k * 0.055, 0.10)
# 7  Your model. Your memory. Your rules: one thump a phrase
for s in (24, 25): add(hit(0.5), s, 0.45)
# 8  Today: the card arrives on the phone
add(blip(81, 0.4, 0.5), 27.0, 0.2, 0.4); add(blip(86, 0.6, 0.5), 27.12, 0.2, 0.4)

mix = np.tanh(mix * 1.1)                    # a soft ceiling
mix *= 10 ** (-1 / 20) / np.abs(mix).max()
out = wave.open(sys.argv[1], 'w'); out.setnchannels(2); out.setsampwidth(2); out.setframerate(SR)
out.writeframes((mix * 32767).astype('<i2').tobytes()); out.close()
