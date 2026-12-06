"""The fixture server's speech provider: it writes down the bench's own recordings without a
speech model, so tasks can run on cedar's provider path (`speech: fixtures` in the run config)
quickly and the same way every time, and checks can see what cedar sent.

cedar sends a provider pieces of a recording (16 kHz WAV, at most 30 s each, cut at pauses),
and the agent may cut or convert a recording itself first. So a piece is found by its loudness
over time: every recording under fixtures/audio has, in `index.json`, its loudness every 10 ms
and when each word of its script (fixtures/audio/README.md) is spoken, and a piece's loudness
is slid along each recording's to find where it came from. The answer is the words spoken in
that stretch. The words' times are spread over the voiced parts of the recording in proportion
to their length, which is close enough at the pauses cedar cuts at.

`python -m cedar_bench audio-index` writes index.json again after a recording or a script
changes; it needs ffmpeg, which decodes the files as cedar does. Serving needs nothing more.
"""

from __future__ import annotations

import hashlib
import json
import math
import re
import struct
import subprocess
from pathlib import Path

RATE = 16000
HOP_MS = 10  # the index's step
WINDOW_MS = 100  # the stretch each loudness is measured over
FLOOR_DB = 30  # quieter than this is silence; differences below it don't count
VOICED_DB = 12  # above the recording's quiet level by this much is speech
MAX_SCORE = 2.0  # the worst mean difference in dB a match may have (a true one is under 1)
MIN_SPREAD = 4.0  # how much a piece's loudness must vary to be told apart from noise
SPEECH_MODEL = "bench-whisper"  # the one model the provider lists


class NotAudio(ValueError):
    pass


# -- sound ----------------------------------------------------------------------------------------

def loudness(samples: list[int] | memoryview, rate: int, hop_ms: int) -> list[int]:
    """The loudness in dB (0..90, full scale 90) of each WINDOW_MS stretch, one every `hop_ms`."""
    window, hop = max(1, rate * WINDOW_MS // 1000), max(1, rate * hop_ms // 1000)
    squares = [0]
    total = 0
    for s in samples:
        total += s * s
        squares.append(total)
    out = []
    for at in range(0, max(1, len(samples) - window + 1), hop):
        end = min(len(samples), at + window)
        mean = (squares[end] - squares[at]) / max(1, end - at)
        out.append(max(0, min(90, round(10 * math.log10(mean + 1) - 0.3))))
    return out


def read_wav(data: bytes) -> tuple[list[int], int]:
    """The samples (one channel; channels are averaged) and rate of a 16-bit PCM WAV file."""
    if data[:4] != b"RIFF" or data[8:12] != b"WAVE":
        raise NotAudio("not a WAV file")
    at, fmt, sound = 12, None, None
    while at + 8 <= len(data):
        kind, size = data[at:at + 4], struct.unpack("<I", data[at + 4:at + 8])[0]
        body = data[at + 8:at + 8 + size]
        if kind == b"fmt " and len(body) >= 16:
            fmt = struct.unpack("<HHIIHH", body[:16])
        elif kind == b"data":
            sound = body
        at += 8 + size + (size & 1)
    if not fmt or sound is None:
        raise NotAudio("a WAV file without its format or its sound")
    kind, channels, rate, _, _, bits = fmt
    if kind not in (1, 0xFFFE) or bits != 16 or not channels:
        raise NotAudio("only 16-bit PCM WAV is understood")
    values = memoryview(sound[:len(sound) // 2 * 2]).cast("h")
    if channels == 1:
        return list(values), rate
    return [sum(values[i:i + channels]) // channels
            for i in range(0, len(values) - channels + 1, channels)], rate


def decode(path: Path) -> list[int]:
    """A recording as cedar hears it: ffmpeg's 16 kHz, one channel, 16-bit."""
    out = subprocess.run(["ffmpeg", "-nostdin", "-v", "error", "-i", str(path), "-vn", "-ac", "1",
                          "-ar", str(RATE), "-f", "s16le", "-"], capture_output=True, check=True).stdout
    return list(memoryview(out[:len(out) // 2 * 2]).cast("h"))


# -- the index --------------------------------------------------------------------------------------

def scripts(readme: Path) -> dict[str, str]:
    """The script of each recording: the text under its `## name` heading in the README."""
    out: dict[str, str] = {}
    for part in re.split(r"(?m)^## ", readme.read_text())[1:]:
        name, _, text = part.partition("\n")
        out[name.strip()] = " ".join(text.split())
    return out


def word_times(levels: list[int], words: list[str]) -> list[float]:
    """When each word starts, in seconds: the words laid end to end over the voiced 10 ms steps,
    each taking time in proportion to its length."""
    quiet = sorted(levels)[len(levels) // 10] if levels else 0
    voiced = [i for i, v in enumerate(levels) if v >= max(FLOOR_DB, quiet + VOICED_DB)] or list(range(len(levels)))
    weights = [len(w) + 1 for w in words]
    total, done, out = sum(weights), 0, []
    for w in weights:
        step = voiced[min(len(voiced) - 1, done * len(voiced) // max(1, total))]
        out.append(round((step * HOP_MS + WINDOW_MS / 2) / 1000, 2))
        done += w
    return out


def build_index(audio_dir: Path) -> dict:
    index = {}
    for name, text in scripts(audio_dir / "README.md").items():
        path = audio_dir / name
        samples = decode(path)
        levels = loudness(samples, RATE, HOP_MS)
        words = text.split()
        index[name] = {"sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
                       "seconds": round(len(samples) / RATE, 2),
                       "words": [[t, w] for t, w in zip(word_times(levels, words), words)],
                       "loudness": levels}
    return index


def write_index(audio_dir: Path) -> Path:
    path = audio_dir / "index.json"
    index = build_index(audio_dir)
    with path.open("w") as f:  # one recording a line: diffs stay readable
        f.write("{\n" + ",\n".join(f"{json.dumps(k)}: {json.dumps(v, ensure_ascii=False, separators=(',', ':'))}"
                                   for k, v in index.items()) + "\n}\n")
    return path


def load_index(audio_dir: Path) -> dict:
    path = audio_dir / "index.json"
    return json.loads(path.read_text()) if path.exists() else {}


# -- finding a piece ---------------------------------------------------------------------------------

def _score(piece: list[int], ref: list[int], at: int, step: int) -> float:
    """How far apart a piece and a stretch of a recording sound: the mean difference in dB once
    a constant change of volume is taken out, counting only where either has sound."""
    diffs = []
    for i, p in enumerate(piece):
        r = ref[at + i * step]
        if p > FLOOR_DB or r > FLOOR_DB:
            diffs.append(max(p, FLOOR_DB) - max(r, FLOOR_DB))
    if len(diffs) < max(5, len(piece) // 10):
        return math.inf  # too little sound to tell
    gain = sum(diffs) / len(diffs)
    return sum(abs(d - gain) for d in diffs) / len(diffs)


def _spread(levels: list[int]) -> float:
    mean = sum(levels) / len(levels)
    return math.sqrt(sum((v - mean) ** 2 for v in levels) / len(levels))


def locate(samples: list[int], rate: int, index: dict) -> tuple[str, float, float, float] | None:
    """Which recording a piece of sound comes from, where it starts and ends in it (seconds), and
    how good the match is; None for sound that is none of them."""
    step = WINDOW_MS // HOP_MS  # the piece is measured every WINDOW_MS, the index every HOP_MS
    piece = loudness(samples, rate, WINDOW_MS)
    if len(piece) < 3 or _spread(piece) < MIN_SPREAD:
        return None  # silence, a hum or a tone: nothing to find
    best: tuple[float, str, int] | None = None
    for name, rec in index.items():
        ref = rec["loudness"]
        last = len(ref) - (len(piece) - 1) * step
        if last <= 0:
            continue
        coarse = sorted((_score(piece, ref, at, step), at) for at in range(0, last, step))[:3]
        for _, around in coarse:
            for at in range(max(0, around - step + 1), min(last, around + step)):
                s = _score(piece, ref, at, step)
                if best is None or s < best[0]:
                    best = (s, name, at)
    if best is None or best[0] > MAX_SCORE:
        return None
    score, name, at = best
    start = at * HOP_MS / 1000
    return name, round(start, 2), round(start + len(samples) / rate, 2), round(score, 2)


def text_between(rec: dict, start: float, end: float) -> str:
    """The words of a recording that start between `start` and `end` seconds."""
    return " ".join(w for t, w in rec["words"] if start <= t < end)


def transcribe(wav: bytes, index: dict) -> tuple[str, dict]:
    """What the provider answers for one WAV file, and what it notes about the request."""
    samples, rate = read_wav(wav)
    seconds = round(len(samples) / max(1, rate), 2)
    found = locate(samples, rate, index)
    if not found:
        return "", {"recording": None, "seconds": seconds}
    name, start, end, score = found
    # A piece reaching the end of its recording takes the last words too.
    if end >= index[name]["seconds"] - 0.2:
        end = math.inf
    length = index[name]["seconds"]
    note = {"recording": name, "start": start, "end": min(end, length), "length": length,
            "seconds": seconds, "score": score}
    return text_between(index[name], start, end), note


def multipart(body: bytes, content_type: str) -> dict[str, bytes]:
    """The fields of a multipart/form-data body, by name."""
    m = re.search(r'boundary="?([^";]+)"?', content_type or "")
    if not m:
        raise NotAudio("a multipart form is needed")
    out = {}
    for part in body.split(b"--" + m.group(1).encode())[1:]:
        if part.startswith(b"--"):
            break
        head, _, value = part.partition(b"\r\n\r\n")
        name = re.search(rb'name="([^"]*)"', head)
        if name:
            out[name.group(1).decode()] = value[:-2] if value.endswith(b"\r\n") else value
    return out
