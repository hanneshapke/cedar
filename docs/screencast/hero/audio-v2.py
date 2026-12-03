#!/usr/bin/env python3
# /// script
# requires-python = ">=3.9"
# dependencies = ["numpy"]
# ///
"""The sound of the hero film's second look (hero-v2.html): a driving piece in D minor, 15 bars at
100 beats a minute, 36 seconds. It starts with a hat and a heartbeat, the kick comes in under
"their cloud", everything opens at "It stays yours", thins out while the memory graph fills, and
ends on one chord left to ring. Built from the voices of ../tools/music.py, so it is the
project's own and free to use.

    audio-v2.py <out.wav>

The film runs at SLOW times its own clock (1.2), so a second of hero-v2.html's timeline is two
beats here and every beat of the film starts on a half bar. Change one and change the other.
"""
import os, sys, wave
import numpy as np
sys.path.insert(0, os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "tools"))
from music import SR, add, bell, kick, noise_hit, pluck, reverb, stab, synth_bass

SLOW = 1.2
D = 30 * SLOW
SIX = 0.15                                  # a sixteenth; 16 to the bar
rng = np.random.default_rng(31)
N = int((D + 0.5) * SR)
drums, bass, arp, pads, fx = (np.zeros((N, 2)) for _ in range(5))
film = lambda seconds: seconds * SLOW       # a time on the film's own clock, in real seconds

# One chord a beat of the film: (starts, bass, voices).
CHORDS = [(0, 38, [62, 65, 69, 74]),        # Dm      ask
          (4, 34, [62, 65, 70, 74]),        # Bb      their cloud
          (8, 38, [62, 65, 69, 74]),        # Dm      it stays yours
          (11, 41, [60, 65, 69, 72]),       # F       no GPU tower
          (14, 36, [60, 64, 67, 72]),       # C       no GPU?
          (17, 43, [62, 67, 70, 74]),       # Gm      it remembers
          (20, 34, [62, 65, 70, 74]),       # Bb      you decide what
          (23, 41, [60, 65, 69, 72]),       # F       model, memory, rules
          (26, 36, [60, 64, 67, 72])]       # C       today
END = film(28)                              # the last chord
chord_at = lambda t: [c for c in CHORDS if film(c[0]) <= t + 1e-6][-1]

the_kick, hat, clap, crash = kick(), noise_hit(rng, 0.05, 90, True), noise_hit(rng, 0.16, 28, False), noise_hit(rng, 2.6, 1.9, True)
pump = np.ones(N)
def thump(at, level):
    add(drums, level * the_kick, at)
    i = int(at * SR); duck = 1 - 0.6 * level * np.exp(-np.arange(int(0.24 * SR)) / (0.07 * SR))
    pump[i:i + len(duck)] = np.minimum(pump[i:i + len(duck)], duck)
def stereo(tone, pan=0.5): return np.stack([tone * (1 - pan), tone * pan], axis=1)
def riser(at, seconds):                     # noise that swells into `at`
    n = int(seconds * SR); x = np.arange(n) / n
    add(fx, noise_hit(rng, seconds, 0, True) * (x ** 3)[:, None] * 0.16, at - seconds)

UP = [0, 2, 1, 3, 2, 4, 3, 5, 4, 2, 3, 1, 2, 4, 3, 5]
for s in range(int(round(END / SIX))):
    t, pos = s * SIX, s % 16
    start, root, voices = chord_at(t)
    intro, cloud, quiet = t < film(4), film(4) <= t < film(8), film(17) <= t < film(20)
    full = not (intro or cloud or quiet)
    # drums
    if intro:
        if pos in (0, 3, 8, 11): thump(t, 0.6)                                  # a heartbeat
    elif quiet:
        if pos in (0, 10): thump(t, 0.8)
    elif pos % 4 == 0: thump(t, 0.95)
    if full and pos in (4, 12): add(drums, 0.42 * clap, t)
    if cloud and pos == 12: add(drums, 0.25 * clap, t)
    if pos % 4 == 2: add(drums, 0.2 * hat, t)
    elif pos % 2 == 1 and not intro and not cloud: add(drums, (0.1 if full else 0.06) * hat, t)
    if t >= film(26) and pos % 2 == 0 and s >= round(film(27) / SIX): add(drums, 0.22 * clap * (0.4 + 0.6 * (t - film(27)) / film(1)), t)   # a roll into the end
    # bass
    if not intro:
        if pos % 4 == 2: add(bass, 0.9 * synth_bass(root, 2 * SIX), t)
        elif pos in (7, 15) and full: add(bass, 0.5 * synth_bass(root + 12, SIX), t)
        elif pos == 0 and cloud: add(bass, 0.7 * synth_bass(root - 12, 6 * SIX), t)
    # the figure on top
    notes = voices + [voices[0] + 12, voices[1] + 12]
    if (intro and pos % 2 == 0) or full or quiet:
        level = (0.8 if intro else 0.6 if quiet else 0.9 if pos % 4 == 0 else 0.55)
        note = notes[UP[pos]] + (24 if quiet and pos % 2 else 12)
        pan = 0.35 + 0.3 * (pos % 2)
        add(arp, stereo(pluck(note) * level, pan), t)
        if not intro: add(arp, stereo(pluck(note) * 0.18, 1 - pan), t + 3 * SIX)
    # the chord, where it changes and on every bar while the groove is whole
    if abs(t - film(start)) < 1e-6 or ((full or intro) and pos == 0):
        add(pads, stab(voices if not cloud else [v - 12 for v in voices], 16 * SIX) * (1.0 if abs(t - film(start)) < 1e-6 else 0.6), t)

for at in (film(8), film(20)):              # the two places it opens
    riser(at, 1.2); add(drums, 0.3 * crash, at)
riser(END, 1.8)
# the end: one chord, a crash, left to ring
add(pads, 1.3 * stab([50, 57, 62, 65, 69, 74], film(2) + 0.4), END); add(bass, synth_bass(38, film(2)), END)
thump(END, 0.95); add(drums, 0.32 * crash, END); add(arp, stereo(pluck(86, 1.5) * 0.8), END)

# What happens on screen, all of it on the grid.
def tick():
    n = int(0.02 * SR); x = np.arange(n) / SR
    return stereo(np.convolve(rng.standard_normal(n), np.ones(5) / 5, mode="same") * np.exp(-x * 300))
for start in (0.5, 1.7, 2.9):               # 1  three questions typed
    for k in range(14): add(fx, tick() * 0.16, film(start + k * 0.055))
for at in (5.5, 6.25, 7.0):                 # 2  three lines of the log
    add(fx, bell(38, 0.5, 0.5), film(at)); add(drums, 0.3 * clap, film(at))
for k, at in enumerate((11.5, 12.0, 12.5, 13.0)):   # 4  the four small computers
    add(fx, bell([77, 81, 84, 89][k], 0.22, 0.25 + k * 0.17), film(at))
add(fx, bell(86, 0.3, 0.5), film(19.75))    # 6  the pointer lights one memory
add(fx, bell(82, 0.22, 0.6), film(20.75)); add(fx, bell(74, 0.22, 0.6), film(20.875))      # forgotten
add(fx, bell(89, 0.24, 0.6), film(21.5))                                                   # pinned
for k in range(10): add(fx, tick() * 0.16, film(22.1 + k * 0.055))                         # rewritten
add(fx, bell(84, 0.24, 0.7), film(27.0)); add(fx, bell(89, 0.24, 0.7), film(27.125))       # 8  on the phone

mix = 0.72 * drums + (0.32 * bass + 0.38 * arp + 0.16 * pads) * pump[:, None] + reverb(fx, rng, 1.8, 0.3) * 0.9
mix = mix[: int(D * SR)]
fade = int(1.0 * SR); mix[-fade:] *= (np.linspace(1, 0, fade) ** 2)[:, None]
mix = np.tanh(1.6 * mix / np.max(np.abs(mix)))
mix *= 0.89 / np.max(np.abs(mix))
with wave.open(sys.argv[1], "wb") as f:
    f.setnchannels(2); f.setsampwidth(2); f.setframerate(SR)
    f.writeframes((mix * 32767).astype("<i2").tobytes())
