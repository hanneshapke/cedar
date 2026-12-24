# Link your phone to Cedar (30-second film)

How to connect the Cedar phone app to the Cedar on a computer, and who does which part: a label
on every step says **You** (only you can do it) or **Cedar** (done for you), and a list on the
right fills in as the film goes.

| File | What it is |
| --- | --- |
| `cedar-pairing.mp4` | The film: 1920×1080, 30 fps, H.264, 30 seconds, with the English voice, background music and a subtitle track |
| `script.md` | The storyboard: each scene with its times, what is on screen, and the narration |
| `narration-elevenlabs.txt` | The narration as one text for a text-to-speech voice |
| `narration/NN-<scene>.txt` | The same, one file a scene, for one clip each |
| `captions.srt` | The captions, timed to the voice clips |
| `timeline.json` | When each scene starts and ends, and how long its voice clip is |
| `narration.json` | What is said and shown in each scene: edit this, not the files above |
| `film.html` | The film itself, a drawn page. Open it in a browser to watch it; `?t=12.5` shows one moment |
| `make.sh`, `make.py`, `render.js` | What makes the film |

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
ELEVENLABS_API_KEY=... docs/screencast/pairing/make.sh               # the English voice of ../tools/voices.json
ELEVENLABS_API_KEY=... docs/screencast/pairing/make.sh <voice-id>    # another voice
MUSIC=off docs/screencast/pairing/make.sh                            # voice only
```

`make.sh` writes the narration texts, makes a clip from each into `audio/` (kept out of the
repository; a clip that is there is kept, so delete one to have it made anew), gives each scene
the length of its clip, films `film.html` frame by frame, and puts voice, music and captions
under it. The last scene is held so the film is at least 30 seconds.

To change what is said, edit `narration.json` and run it again; a scene's `say` is what the voice
is given where that differs from the written text ("Magic DNS" for "MagicDNS"). What moves when is
in the script at the end of `film.html`, one block a scene, in shares of the scene's length, so it
keeps up when a clip gets longer or shorter.
