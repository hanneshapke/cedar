# The hero film

Thirty seconds of motion graphics for the landing page's hero: 1000×800, made to repeat. It is
not a screen recording. Everything in it is drawn in `hero.html` in the look of the page and of
Cedar's own UI (the memory graph uses the real one's shapes and colours), and the memories, asks
and model names shown are examples.

| File | What it is |
| --- | --- |
| `hero.html` | The film: every element on one timeline. Opened in a browser it plays; `render(seconds)` shows any moment. The words are in `TEXT`, one set a language (`?lang=`) |
| `render.js` | Photographs `hero.html` 30 times a second and has ffmpeg make the silent film. `--sheet 2,6,9.5 out.png` shows only those seconds, side by side |
| `audio.py` | The sound: the upbeat piece of `../tools/music.py`, 15 bars at 120 beats a minute, with accents on the beats |
| `hero.en.mp4` | The English cut with sound |

## Two looks

The same story on the same beats, drawn twice, until one is chosen:

| | First look | Second look |
| --- | --- | --- |
| Files | `hero.html`, `audio.py`, `hero.en.mp4` | `hero-v2.html`, `audio-v2.py`, `hero-v2.en.mp4` |
| Picture | The page's own look: light paper, cobalt and orange, Bricolage Grotesque, cards that bounce in, cuts between scenes | One dark sheet that a camera travels across, Geist and Geist Mono, a single green, drawings in line, lists instead of cards, nothing bounces |
| Length | 30 seconds | 36 seconds: the same timeline played 1.2 times slower (`SLOW` in `hero-v2.html`) |
| Sound | The upbeat piece of `music.py`, 120 beats a minute, with whooshes and thumps | Its own piece in D minor, 100 beats a minute: kick, clap, hats, bass and a plucked figure, thinner while the memory graph fills |

`HERO=hero-v2.html node render.js` renders the second.

## The beats

Each starts on a half bar of the music.

| # | Seconds | Words | Picture |
| --- | --- | --- | --- |
| 1 | 0–4 | Ask the real questions. | Three personal questions are typed and sent |
| 2 | 4–8 | Not in their cloud. | The last one is copied into six providers' racks and stamped: stored on their servers, tied to your account, their rules |
| 3 | 8–11 | It stays yours. Always private. | It drops into a computer at home, with the model running there; the orange square closes around it and the wires to the cloud let go |
| 4 | 11–14 | No GPU tower needed. | A tower is flicked away; a Mac mini, a Jetson Orin Nano, a DGX Spark and a Ryzen AI Max arrive |
| 5 | 14–17 | No GPU? Still yours. | Memory, files and the sealed box stay in the house; only the thinking goes to an open model you pick |
| 6 | 17–23 | It remembers. You decide what. | The memory graph fills; one memory is looked at, one forgotten, one pinned, one rewritten |
| 7 | 23–26 | Your model. Your memory. Your rules. | The model picker, the memory switch, the system prompt |
| 8 | 26–28 | Today. | Today fills, each ask with its When, and one arrives on the phone |
| 9 | 28–30 | Cedar. Answers to you. | The mark; orange covers the picture, which is how the film starts again |

## Making it

```sh
docs/screencast/hero/audio.py /tmp/hero.wav
node docs/screencast/hero/render.js en /tmp/hero.silent.mp4
ffmpeg -i /tmp/hero.silent.mp4 -i /tmp/hero.wav -c:v copy -c:a aac -b:a 192k -shortest docs/screencast/hero/hero.en.mp4
```

It needs Node with Playwright, ffmpeg, numpy, and the page's fonts from Google Fonts.

The landing page still plays the cut of the tour film that `../tools/loop.py` makes
(`docs/landing/shots/hero-<lang>.*`). This film takes its place once the other three languages
are made.
