#!/usr/bin/env python3
"""Write everything about the pairing film that is text, from narration.json: the narration for
a text-to-speech voice (narration/NN-<scene>.txt and narration-elevenlabs.txt), and, once the
voice clips are there, the scene times (timeline.json), the captions (captions.srt) and the
script (script.md).

    make.py texts             the narration texts
    make.py times <audio>     timeline.json, captions.srt and script.md, timed to the clips in <audio>

Each scene lasts as long as its clip plus a quarter of a second; the last one is held so the
film is at least 30 seconds. A scene's "say" is what the voice is given where that differs from
what is written ("Magic DNS" for "MagicDNS").
"""
import json
import pathlib
import subprocess
import sys
import textwrap

HERE = pathlib.Path(__file__).parent
SCENES = json.loads((HERE / "narration.json").read_text())
LEAD, AIR, LENGTH = 0.15, 0.25, 30.0   # the voice starts LEAD into its scene; AIR is added to each clip
WIDTH = 42                              # of a caption line


def name(i, scene):
    return f"{i:02d}-{scene['id']}"


def texts():
    said = [s.get("say", s["text"]) for s in SCENES]
    (HERE / "narration").mkdir(exist_ok=True)
    for i, (scene, text) in enumerate(zip(SCENES, said), 1):
        (HERE / "narration" / f"{name(i, scene)}.txt").write_text(text + "\n")
    (HERE / "narration-elevenlabs.txt").write_text("\n\n".join(said) + "\n")


def seconds(clip):
    out = subprocess.check_output(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", str(clip)])
    return float(out)


def stamp(t, sep=","):
    ms = round(t * 1000)
    return f"{ms // 3600000:02d}:{ms // 60000 % 60:02d}:{ms // 1000 % 60:02d}{sep}{ms % 1000:03d}"


def clock(t):
    return f"{int(t // 60)}:{t % 60:04.1f}"


def sentences(text):
    """The text cut after each sentence, and a sentence too long for two lines cut near its middle."""
    parts, start = [], 0
    for i, ch in enumerate(text):
        if ch in ".:;" and (i + 1 == len(text) or text[i + 1] == " "):
            parts.append(text[start:i + 1].strip()); start = i + 1
    if text[start:].strip():
        parts.append(text[start:].strip())
    out = []
    for p in parts:
        if out and len(out[-1]) + len(p) + 1 <= WIDTH:   # a short one joins the one before it
            out[-1] += " " + p
        elif len(p) > 2 * WIDTH:
            words = p.split(); half = len(words) // 2
            out += [" ".join(words[:half]), " ".join(words[half:])]
        else:
            out.append(p)
    return out


def times(audio):
    audio = pathlib.Path(audio)
    scenes, captions, t = [], [], 0.0
    for i, scene in enumerate(SCENES, 1):
        clip = seconds(audio / f"{name(i, scene)}.mp3")
        end = t + clip + AIR
        if i == len(SCENES):
            end = max(end, LENGTH)
        scenes.append({"id": scene["id"], "start": round(t, 2), "end": round(end, 2), "voice": round(clip, 2)})
        parts = sentences(scene["text"]); total = sum(len(p) for p in parts); at = t + LEAD
        for p in parts:
            dur = clip * len(p) / total
            captions.append((at, at + dur - 0.05, "\n".join(textwrap.wrap(p, WIDTH))))
            at += dur
        t = round(end, 2)
    (HERE / "timeline.json").write_text(json.dumps({"lead": LEAD, "scenes": scenes}, indent=2) + "\n")
    (HERE / "captions.srt").write_text("".join(f"{n}\n{stamp(a)} --> {stamp(b)}\n{text}\n\n" for n, (a, b, text) in enumerate(captions, 1)))

    words = sum(len(s["text"].split()) for s in SCENES)
    md = ["# Link your phone to Cedar (script)", "",
          f"Running time {clock(t)}, {words} words. Times are from `timeline.json`: each scene lasts as long as its voice clip.", "",
          "| # | Scene | Starts | Ends |", "| --- | --- | ---: | ---: |"]
    md += [f"| {i} | {s['title']} | {clock(tl['start'])} | {clock(tl['end'])} |" for i, (s, tl) in enumerate(zip(SCENES, scenes), 1)]
    for i, (s, tl) in enumerate(zip(SCENES, scenes), 1):
        md += ["", f"## {i}. {s['title']} ({clock(tl['start'])} to {clock(tl['end'])})", "",
               f"**On screen.** {s['screen']}", "", f"**Narration.** {s['text']}"]
    (HERE / "script.md").write_text("\n".join(md) + "\n")


if __name__ == "__main__":
    if sys.argv[1:2] == ["texts"]:
        texts()
    elif sys.argv[1:2] == ["times"] and len(sys.argv) == 3:
        times(sys.argv[2])
    else:
        sys.exit(__doc__)
