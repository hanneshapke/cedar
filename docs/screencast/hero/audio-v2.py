#!/usr/bin/env python3
# /// script
# requires-python = ">=3.9"
# dependencies = ["numpy"]
# ///
"""The sound of the hero film's second look (hero-v2.html): slow and dark, no drums. A pad holds
one chord a beat of the film, with a low note under it; a quiet struck figure keeps time; and
soft bells mark what happens on screen. Built from the voices of ../tools/music.py, so it is the
project's own and free to use.

    audio-v2.py <out.wav>

The times are those of hero-v2.html; change one and change the other.
"""
import os, sys, wave
import numpy as np
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "tools"))
from music import SR, add, bass_note, bell, pad_note, reverb

D = 30.0
rng = np.random.default_rng(23)
N = int(D * SR)
pads, bells, low, dry = (np.zeros((N, 2)) for _ in range(4))

# One chord a beat: (starts, bass, pad voices). The second, "their cloud", is the only minor
# colour with a flattened sixth in it; the third opens out again.
CHORDS = [
    (0, 38, [57, 62, 66, 69]),            # D
    (4, 34, [58, 62, 65, 69]),            # Bb maj7, a shadow over the key
    (8, 38, [57, 62, 66, 69, 74]),        # D, higher
    (11, 43, [59, 62, 67, 71]),           # G
    (14, 35, [57, 62, 66, 71]),           # Bm
    (17, 43, [59, 62, 66, 71, 74]),       # G maj7
    (20, 40, [59, 64, 67, 71]),           # Em
    (23, 45, [57, 61, 64, 69]),           # A
    (26, 45, [57, 62, 64, 69]),           # A sus
    (28, 38, [57, 62, 66, 69, 74]),       # D, home
]
for i, (at, bass, notes) in enumerate(CHORDS):
    end = CHORDS[i + 1][0] if i + 1 < len(CHORDS) else D
    for n in notes:
        add(pads, pad_note(n, end - at + 2.6, rng) * 0.2, max(0, at - 1.1))
    add(low, bass_note(bass - 12, end - at + 1.2) * 0.5, at)
    add(low, bass_note(bass, end - at + 1.0) * 0.16, at)
    # where the chord lands: one bell, an octave and a fifth
    add(bells, bell(notes[0] + 12, 0.30 if at in (8, 28) else 0.2, 0.5), at)
    add(bells, bell(notes[2] + 12, 0.12, 0.35), at + 0.02)
    # the figure that keeps time: two chord notes, on the half seconds, very quiet
    t = at + 0.5
    while t < end - 0.05 and t < 28:
        k = int(round((t - at) * 2))
        add(bells, bell(notes[k % len(notes)] + 12, 0.05, 0.3 + 0.4 * (k % 2)), t)
        t += 0.5

def tick(level=1.0):                        # a key: a very short, soft click
    n = int(0.02 * SR); x = np.arange(n) / SR
    c = np.convolve(rng.standard_normal(n), np.ones(6) / 6, mode="same") * np.exp(-x * 320) * level
    return np.stack([c, c], axis=1)

# 1  three questions typed
for start in (0.5, 1.7, 2.9):
    for k in range(14):
        add(dry, tick(0.06), start + k * 0.055 + rng.uniform(-0.006, 0.006))
# 2  three lines of the log: a low, dull pair each
for at in (5.5, 6.25, 7.0):
    add(bells, bell(46, 0.22, 0.5), at); add(bells, bell(53, 0.1, 0.5), at)
# 4  the four small computers
for k, at in enumerate((11.5, 12.0, 12.5, 13.0)):
    add(bells, bell([74, 76, 79, 81][k], 0.12, 0.25 + k * 0.17), at)
# 6  the graph fills: twenty quiet notes rising through the scale, then one for the pointer
SCALE = [62, 64, 66, 69, 71, 74, 76, 78, 81, 83]
for k in range(20):
    add(bells, bell(SCALE[k % 10] + 12 * (k // 10), 0.055, rng.uniform(0.15, 0.85)), 17.25 + k * 0.11)
add(bells, bell(86, 0.16, 0.5), 19.75)
add(bells, bell(78, 0.12, 0.6), 20.75); add(bells, bell(71, 0.12, 0.6), 20.9)     # forgotten: a falling pair
add(bells, bell(83, 0.14, 0.6), 21.5)                                             # pinned
for k in range(10):
    add(dry, tick(0.06), 22.1 + k * 0.055)                                        # rewritten
# 7  model, memory, rules
for k, at in enumerate((24.0, 25.0)):
    add(bells, bell(69 + 4 * k, 0.14, 0.5), at)
# 8  it arrives on the phone
add(bells, bell(81, 0.14, 0.7), 27.0); add(bells, bell(86, 0.14, 0.7), 27.14)

mix = reverb(pads, rng, 3.2, 0.5) + reverb(bells, rng, 2.6, 0.38) + low * 0.9 + dry
fade_in, fade_out = int(0.4 * SR), int(1.6 * SR)
mix[:fade_in] *= np.linspace(0, 1, fade_in)[:, None]
mix[-fade_out:] *= (np.linspace(1, 0, fade_out) ** 2)[:, None]
mix = np.tanh(1.3 * mix / np.max(np.abs(mix)))
mix *= 10 ** (-7 / 20) / np.max(np.abs(mix))        # about as loud as the first look
with wave.open(sys.argv[1], "wb") as f:
    f.setnchannels(2); f.setsampwidth(2); f.setframerate(SR)
    f.writeframes((mix * 32767).astype("<i2").tobytes())
