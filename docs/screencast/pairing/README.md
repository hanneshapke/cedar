# Link your phone to Cedar (a short film)

Why to connect the Cedar phone app to the Cedar on a computer (Cedar on the go: a private agent in
your pocket), how, and who does which part: a label on every step says **You** (only you can do
it) or **Cedar** (done for you), and a list on the right fills in as the film goes. It opens and
closes on the reason. In English, German, French and Spanish.

| File | What it is |
| --- | --- |
| `cedar-pairing.mp4` | The film: 1920×1080, 30 fps, H.264, 36 seconds, with the English voice, background music and a subtitle track |
| `cedar-pairing.<lang>.mp4` | The film in German (`de`, 41 s), French (`fr`, 39 s) and Spanish (`es`, 39 s): everything on screen, the voice and the subtitle track are in that language |
| `script.md` | The storyboard: each scene with its times, what is on screen, and the narration (English) |
| `narration-elevenlabs.txt` | The narration as one text for a text-to-speech voice |
| `narration/NN-<scene>.txt` | The same, one file a scene, for one clip each |
| `captions.srt` | The captions, timed to the voice clips |
| `timeline.json` | When each scene starts and ends, and how long its voice clip is |
| `narration-elevenlabs.<lang>.txt`, `narration/<lang>/`, `captions.<lang>.srt`, `timeline.<lang>.json` | The same for the other languages |
| `narration.json`, `narration.<lang>.json` | What is said (and, in English, shown) in each scene: edit these, not the files above |
| `strings.js` | What is written in the film, in German, French and Spanish; the English is in `film.html` |
| `film.html` | The film itself, a drawn page. Open it in a browser to watch it; `?t=12.5` shows one moment, `?lang=de` another language |
| `make.sh`, `make.py`, `render.js` | What makes the film |
| `upload.py`, `youtube.json` | Puts the films on YouTube, and the title and description of each |

## On YouTube

`upload.py` uploads the four films that are here, each with its captions, title and description
(`youtube.json`), and lists their addresses at the end. It signs in the way the intro film's
`publish.py` does, with the same OAuth client and saved sign-in (see
[All languages at once](../README.md#all-languages-at-once)).

```sh
docs/screencast/pairing/upload.py --dry-run             # what it would do, and the texts
docs/screencast/pairing/upload.py                       # upload them, as private videos
docs/screencast/pairing/upload.py --privacy unlisted    # let anyone with the address watch; or public
docs/screencast/pairing/upload.py de                    # one language
```

Run it again after a failure or a change to the texts or captions: no film is uploaded twice.
YouTube can't replace a film, so a changed one needs `--new-video`, which leaves the old video
where it is. `upload-state.json` (not in the repository) remembers the videos: keep it. A video
has to be unlisted or public before the apps can show it, and YouTube keeps uploads from a
project it has not audited private whatever `--privacy` says; then set that in YouTube Studio.

The films are up, unlisted, and the clients link to them from where a phone is connected: the
chat's Settings → Phone page (`pairing.video.url` in `chat/static/i18n/settings.js`), the desktop
app's iPhone, iPad & Android section (`html.share.video` in `desktop/ui/strings.js` and
`index.html`), the Android app's Settings (`setup_video_url` in each `strings.xml`) and the iOS
app's (the address itself is the key in `Localizable.xcstrings`). A film uploaded again gets a new
address, which goes in those places:

| Language | Address |
| --- | --- |
| English | https://youtu.be/pg3CeO9GBIM |
| German | https://youtu.be/1AW0Nlfdpv0 |
| French | https://youtu.be/3EPaZRMT5us |
| Spanish | https://youtu.be/TjTve6nPZms |

## What is real and what is drawn

Everything on screen is drawn: there is no recording of the desktop app, of Tailscale or of a
phone. The names of the buttons and sections are the apps' own ("Set up Tailscale for me", "Share
with the phone apps over Tailscale", "Scan QR Code"), and the steps are the ones in
[the desktop app's guide](../../../desktop/README.md#using-it-from-an-iphone-ipad-or-android-phone).
The QR code is a pattern that holds nothing; a real one carries the access token.

The film shows the desktop app on a Mac or a Windows PC, where *Set up Tailscale for me* exists.
On Linux you install Tailscale yourself.

## Making it again

It needs Node with Playwright and a Chromium (see [Recording it again](../README.md#recording-it-again)),
Python 3 with numpy (or `uv`) for the music, ffmpeg, and a network connection for the page's fonts.

```sh
ELEVENLABS_API_KEY=... docs/screencast/pairing/make.sh                  # English, with the voice of ../tools/voices.json
ELEVENLABS_API_KEY=... docs/screencast/pairing/make.sh de               # German; fr and es likewise
ELEVENLABS_API_KEY=... docs/screencast/pairing/make.sh all              # the four of them
ELEVENLABS_API_KEY=... docs/screencast/pairing/make.sh es <voice-id>    # another voice
MUSIC=off docs/screencast/pairing/make.sh                               # voice only
```

`make.sh` writes the narration texts, makes a clip from each into `audio/` or `audio-<lang>/`
(kept out of the repository; a clip is kept until its text or speed changes), gives each scene
the length of its clip, films `film.html` frame by frame, and puts voice, music and captions
under it. The last scene is held a second longer, so the film does not end on the last word.

The German, French and Spanish voices speak more slowly than the English one, so `make.sh` asks
ElevenLabs for a little more speed (1.1, 1.1 and 1.2; `ELEVENLABS_SPEED` sets another), and their
narration is a few words shorter where that costs nothing. They still run a few seconds longer.
The translations follow `docs/i18n-glossary.md`, and the buttons carry the names the apps give
them in each language.

To change what is said, edit `narration.json` (or `narration.<lang>.json`) and run it again; a scene's `say` is what the voice
is given where that differs from the written text ("Magic DNS" for "MagicDNS"). What moves when is
in the script at the end of `film.html`, one block a scene, in shares of the scene's length, so it
keeps up when a clip gets longer or shorter.
