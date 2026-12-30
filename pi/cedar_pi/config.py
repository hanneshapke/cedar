"""The bridge's settings: `KEY=value` lines in ~/.config/cedar-pi.env, which the environment overrides."""

from __future__ import annotations

import os
from dataclasses import dataclass
from pathlib import Path
from typing import Mapping
from urllib.parse import parse_qs, urlsplit

# Cedar writes for a screen unless it is told that the answer is heard. The note goes with a
# conversation's first message, and stays in the conversation after that.
SPOKEN_NOTE = (
    "(I'm speaking to you through a small voice device, and your answers are read aloud to me. "
    "Answer in a few plain sentences, without tables, lists, code or links, unless I ask for more.)"
)


class ConfigError(Exception):
    pass


@dataclass
class Config:
    url: str
    token: str = ""
    audio_device: str = "whisplaysound"
    voice: str = ""
    spoken_note: str = SPOKEN_NOTE
    # A question asked this long after the last answer starts a new conversation.
    new_conversation_minutes: float = 30
    # The screen goes dark this long after the last thing that happened; 0 leaves it on.
    screen_off_seconds: float = 60
    # How the camera is mounted: the degrees its picture is turned clockwise to stand upright.
    camera_rotation: int = 0
    # How long the viewfinder shows before the photo is taken.
    camera_countdown_seconds: float = 3
    # Said to start a message without the button, such as "hey cedar"; empty for none.
    wake_word: str = ""
    # How sure the spotter must be, from 0 to 1: lower hears the word more easily, and more often by mistake.
    wake_threshold: float = 0.25
    # How long a message begun by the wake word waits for the tap that sends it.
    wake_seconds: float = 30
    # Where pi/install.sh --wake-word put the spotter and its model.
    wake_dir: Path = Path("~/.local/share/cedar-pi")
    whisplay_dir: Path = Path("~/Whisplay")


def default_path() -> Path:
    return Path(os.environ.get("CEDAR_PI_CONFIG") or "~/.config/cedar-pi.env").expanduser()


def parse_env(text: str) -> dict[str, str]:
    values = {}
    for line in text.splitlines():
        line = line.strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, value = line.split("=", 1)
        value = value.strip()
        if len(value) >= 2 and value[0] == value[-1] and value[0] in "\"'":
            value = value[1:-1]
        values[key.strip()] = value
    return values


def parse_link(link: str) -> tuple[str, str]:
    """The address and token in a connection link (the chat's Settings -> Phone), or the address alone."""
    link = link.strip()
    if link.startswith("cedar://"):
        query = parse_qs(urlsplit(link).query)
        return clean_url(query.get("server", [""])[0]), query.get("token", [""])[0]
    return clean_url(link), ""


def clean_url(url: str) -> str:
    parts = urlsplit(url.strip())
    if parts.scheme not in ("http", "https") or not parts.hostname:
        raise ConfigError(f"{url!r} is not the address of a cedar-chat server (https://...)")
    # The page's own address (/chat/, /today/) is what people copy from the browser.
    return f"{parts.scheme}://{parts.netloc}"


def load(path: Path | None = None, environ: Mapping[str, str] = os.environ) -> Config:
    path = path or default_path()
    values = parse_env(path.read_text("utf-8")) if path.exists() else {}
    values.update({k: v for k, v in environ.items() if k.startswith(("CEDAR_", "WHISPLAY_"))})
    if not values.get("CEDAR_CHAT_URL"):
        raise ConfigError(f"CEDAR_CHAT_URL is not set; run pi/install.sh, or write it to {path}")

    def number(key: str, default: float) -> float:
        try:
            value = float(values.get(key) or default)
        except ValueError:
            value = -1
        if not 0 <= value < float("inf"):
            raise ConfigError(f"{key} must be a number, 0 or more")
        return value

    rotation = values.get("CEDAR_CAMERA_ROTATION") or "0"
    if rotation not in ("0", "90", "180", "270"):
        raise ConfigError("CEDAR_CAMERA_ROTATION must be 0, 90, 180 or 270")
    return Config(
        url=clean_url(values["CEDAR_CHAT_URL"]),
        token=values.get("CEDAR_CHAT_TOKEN", ""),
        audio_device=values.get("CEDAR_AUDIO_DEVICE") or Config.audio_device,
        voice=values.get("CEDAR_VOICE", ""),
        # Set and empty means: send no note.
        spoken_note=values.get("CEDAR_SPOKEN_NOTE", SPOKEN_NOTE),
        new_conversation_minutes=number("CEDAR_NEW_CONVERSATION_MINUTES", Config.new_conversation_minutes),
        screen_off_seconds=number("CEDAR_SCREEN_OFF_SECONDS", Config.screen_off_seconds),
        camera_rotation=int(rotation),
        camera_countdown_seconds=number("CEDAR_CAMERA_COUNTDOWN_SECONDS", Config.camera_countdown_seconds),
        wake_word=" ".join((values.get("CEDAR_WAKE_WORD") or "").split()),
        wake_threshold=min(1.0, number("CEDAR_WAKE_THRESHOLD", Config.wake_threshold)),
        wake_seconds=min(110.0, number("CEDAR_WAKE_SECONDS", Config.wake_seconds)),
        wake_dir=Path(values.get("CEDAR_WAKE_DIR") or Config.wake_dir).expanduser(),
        whisplay_dir=Path(values.get("WHISPLAY_DIR") or Config.whisplay_dir).expanduser(),
    )
