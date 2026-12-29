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
| Tap twice | Start a new conversation. One also starts after 30 quiet minutes |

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
| `CEDAR_AUDIO_DEVICE` | `whisplaysound` | The ALSA device |
| `WHISPLAY_DIR` | `~/Whisplay` | Where the Whisplay driver is |

Afterwards run `sudo systemctl restart cedar-pi` (or `whisplay-daemon`, where that runs).

## When it doesn't work

```sh
cd ~/cedar/pi && python3 -m cedar_pi check   # each part, one line each
journalctl -u cedar-pi -f                    # or: tail -f ~/.whisplay-daemon/daemon-app.log
alsamixer -c whisplaysound                   # the volume of the speaker and the microphone
```

## Privacy

A recording is made only while the button is held. It is kept in memory, never on the SD card,
and goes to your cedar-chat alone. Neither it nor your words are logged on the Pi. Whoever holds
the device can use your Cedar as you: if you lose it, change the access token.

## Development

Python 3.11 or newer, the standard library and Pillow. The tests need neither a Pi nor Cedar:

```sh
cd pi && python3 -m unittest discover -s tests
```
