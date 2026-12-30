# Cedar on a Raspberry Pi, by voice

Hold a button, talk, let go: a Raspberry Pi with a [PiSugar Whisplay
HAT](https://github.com/PiSugar/Whisplay) sends what you said to your Cedar and reads the answer
to you. It runs on a Pi Zero 2 W; a PiSugar battery makes it portable.

```
button + microphone ──▶ Pi ──/api──▶ cedar-chat ──▶ cedar (speech to text, the agent, text to speech)
      speaker + screen ◀──┘
```

The Pi is a client of cedar-chat, as the phone apps are. It holds no model: Cedar writes down what
you say and makes the voice, on its own computer or at the provider you chose there. Your
conversations are in the web chat and the phone apps like any other.

## Setting it up

**On the computer Cedar runs on**

1. In the web chat, under **Settings → Voice**, turn on voice input *and* text to speech.
2. Make the chat reachable from the Pi. With [Tailscale](../DEPLOYMENT.md#over-https-with-tailscale-the-ios-app),
   as for the phone apps, it also works away from home; install Tailscale on the Pi too.
   `CHAT_BIND_ADDR=0.0.0.0:3000` with a `CHAT_ACCESS_TOKEN` works on a network you trust, but
   the token and your voice then cross it unencrypted.

**On the Pi**

1. Install the Whisplay driver into `~/Whisplay` and run its test
   ([instructions](https://github.com/PiSugar/Whisplay#installation)).
2. Get this folder and run its installer:

   ```sh
   git clone --depth 1 --filter=blob:none --sparse https://github.com/hanneshapke/cedar.git
   cd cedar && git sparse-checkout set pi
   pi/install.sh
   ```

   It asks for the connection link (web chat, **Settings → Phone → Copy connection link**) or the
   chat's address and token, tests the connection, the speaker and the microphone, and starts the
   bridge now and at every boot. Where the Whisplay daemon (its home screen) runs, Cedar becomes
   one of its apps instead of a service, and the one it starts with unless you chose another.
   If you install that daemon later, run `pi/install.sh` again.

## Using it

| | |
| --- | --- |
| Hold, talk, let go | Ask something, from the home screen with the logo or any other. While Cedar speaks, this interrupts it |
| Tap | Stop the answer Cedar is working on or reading |
| Tap twice | Take a photo, with a camera connected |
| Tap three times | Start a new conversation. One also starts after 30 quiet minutes |
| Tap three times again, right after | Take that new conversation off the record |

### A wake word

Instead of holding the button, say "Hey Cedar" and go on talking. A short tone and the red
*Listening* screen say that it heard you; tap the button when you are done, and the message goes
to Cedar. Without a tap within 30 seconds nothing is sent, so a word heard by mistake sends
nothing. Turn it on with:

```sh
pi/install.sh --wake-word
```

That installs [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx)'s keyword spotter and a small
English model (about 60 MB) under `~/.local/share/cedar-pi`, and sets `CEDAR_WAKE_WORD=hey cedar`.
Remove that line and restart to turn it off again.

The word is listened for on the Pi itself, and nothing of it leaves the Pi. It is listened for
while nothing else goes on: not while Cedar works or speaks (tap to stop it, as always), not while
the camera is open, and not off the record. The Pi never rests while it listens, so the battery
does not last as long.

Other English words work as well (`CEDAR_WAKE_WORD=ok computer`); two or three words are told
apart from other talk far better than one. If it hears the word too often or too rarely, change
`CEDAR_WAKE_THRESHOLD`.

### Off the record

A triple tap starts a new conversation, and the home screen then offers "Triple tap again: off
the record" until you ask something. That second triple tap starts one of Cedar's private
conversations: it is in no list or search, Cedar
remembers nothing from it and keeps no records or trace of it, and no notifications are sent. A
violet line along the top of every screen says that you are off the record.

A triple tap ends it: the conversation is deleted, and you are on the record again, in a new
conversation. It is
also deleted after 30 quiet minutes and when the bridge stops; the next question then starts
another private one, until you triple tap. If Cedar can't be reached, it is deleted as soon as it
can be, and by Cedar itself within a day.

What you say never goes to a provider off the record. If Cedar's speech to text is a provider's,
the triple tap is refused and says so; if its text to speech is, answers are shown and not read.
The model that answers is the one Cedar uses anyway.

### Photos

With a Raspberry Pi camera connected (a Camera Module 3, for example; a Pi Zero takes the narrow
22-pin cable), a double tap opens the camera. The screen shows what it sees while a countdown runs
from 3, so there is time to aim; then it takes the photo and shows it.

| With the photo on the screen | |
| --- | --- |
| Hold, talk, let go | Ask about it: the photo goes to the conversation with your question |
| Tap | Discard it |
| Tap twice | Take another in its place |

A tap during the countdown cancels. A photo you don't ask about is dropped when the screen goes
dark. If nothing was heard or Cedar could not be reached, the photo stays for another try.

Cedar's model must accept images: an admin chooses that in the web chat under Settings, where the
models are. The home screen mentions the camera only when one is found.

When Cedar needs your OK (to send mail, for example), it says what for and waits. Hold the button
and say *yes* or *no*, in English, German, French or Spanish. Only a plain yes counts; anything
else that isn't a no is asked again. What it would send is in the web chat and the apps, where you
can answer as well.

The words are on the screen while Cedar reads them, and a text longer than the screen scrolls
along with the voice.

Tables, code and pictures are not read; they are in the web chat and the apps. The bridge's own
words on the screen are in English; Cedar answers in the language you speak.

## Settings

`~/.config/cedar-pi.env`, readable by you alone since it holds the access token:

| Variable | Default | Meaning |
| --- | --- | --- |
| `CEDAR_CHAT_URL` | required | cedar-chat's address |
| `CEDAR_CHAT_TOKEN` | empty | Its access token |
| `CEDAR_VOICE` | the server's | A voice of the server's text to speech, such as `M2` |
| `CEDAR_SPOKEN_NOTE` | asks for short answers without tables or lists | Sent at the end of a conversation's first message, since Cedar writes for a screen otherwise; empty sends none |
| `CEDAR_NEW_CONVERSATION_MINUTES` | `30` | How long after the last answer a question starts a new conversation |
| `CEDAR_SCREEN_OFF_SECONDS` | `60` | When the screen goes dark; `0` leaves it on, and shows the logo after a minute |
| `CEDAR_CAMERA_ROTATION` | `0` | `90`, `180` or `270` turns the picture clockwise, for a camera mounted on its side or upside down |
| `CEDAR_CAMERA_COUNTDOWN_SECONDS` | `3` | How long the camera shows what it sees before it takes the photo |
| `CEDAR_WAKE_WORD` | none | Said to start a message without the button, such as `hey cedar`; needs `pi/install.sh --wake-word` |
| `CEDAR_WAKE_THRESHOLD` | `0.25` | How sure it must be, from 0 to 1: lower hears the word more easily, and more often by mistake |
| `CEDAR_WAKE_SECONDS` | `30` | How long a message begun by the wake word waits for the tap that sends it |
| `CEDAR_AUDIO_DEVICE` | `whisplaysound` | The ALSA device |
| `WHISPLAY_DIR` | `~/Whisplay` | Where the Whisplay driver is |

Afterwards run `sudo systemctl restart cedar-pi` (or `whisplay-daemon`, where that runs).

## When it doesn't work

```sh
cd ~/cedar/pi && python3 -m cedar_pi check   # each part, one line each
journalctl -u cedar-pi -f                    # or: tail -f ~/.whisplay-daemon/daemon-app.log
alsamixer -c whisplaysound                   # the volume of the speaker and the microphone
rpicam-hello --list-cameras                  # the camera; none listed: check its cable, with the Pi off
```

## Privacy

A recording is made only while the button is held, or from the wake word until the tap that sends
it. It is kept in memory, never on the SD card, and goes to your cedar-chat alone. With a wake
word the Pi listens all the time, but only for that word and only on the Pi itself. The camera is
on only from a double tap until its photo is taken; a photo is kept in memory too, and goes to
your cedar-chat only with a question. Neither recordings, photos nor your words are logged on the
Pi. Whoever holds
the device can use your Cedar as you: if you lose it, change the access token.

## Development

Python 3.11 or newer, the standard library and Pillow. The tests need neither a Pi nor Cedar:

```sh
cd pi && python3 -m unittest discover -s tests
```
