"""The Whisplay's screen and light: what Cedar is doing, and the words."""

from __future__ import annotations

import threading
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

WIDTH, HEIGHT = 240, 280
MARGIN = 16
BACKGROUND, TEXT, QUIET = (12, 20, 16), (235, 240, 236), (140, 155, 146)

# The heading, its color, and the light's (off while nothing happens).
STATES = {
    "ready": ("Hold to talk", (92, 190, 130), (0, 0, 0)),
    "listening": ("Listening", (240, 90, 80), (255, 0, 0)),
    "thinking": ("Thinking", (240, 180, 70), (255, 120, 0)),
    "speaking": ("Cedar", (92, 190, 130), (0, 160, 60)),
    "asking": ("Your OK?", (170, 140, 250), (120, 0, 255)),
    "error": ("Something's wrong", (240, 90, 80), (0, 0, 0)),
}


def font(size: int, folder: Path | None, bold: bool = False):
    name = "DejaVuSans-Bold.ttf" if bold else "DejaVuSans.ttf"
    for place in (folder, Path("/usr/share/fonts/truetype/dejavu")):
        if place and (place / name).exists():
            return ImageFont.truetype(str(place / name), size)
    return ImageFont.load_default(size)


def wrap(text: str, face, width: int) -> list[str]:
    lines = []
    for paragraph in text.split("\n"):
        line = ""
        for word in paragraph.split():
            longer = f"{line} {word}".strip()
            if face.getlength(longer) <= width:
                line = longer
                continue
            if line:
                lines.append(line)
            # A word wider than the screen (a file name) is cut where it ends.
            while face.getlength(word) > width:
                cut = next(n for n in range(len(word) - 1, 0, -1) if n == 1 or face.getlength(word[:n]) <= width)
                lines.append(word[:cut])
                word = word[cut:]
            line = word
        if line:
            lines.append(line)
    return lines


class Screen:
    def __init__(self, board, to_pixels, fonts: Path | None = None):
        self.board = board
        self._to_pixels = to_pixels
        self._title = font(22, fonts, bold=True)
        self._body = font(17, fonts)
        self._small = font(13, fonts)
        self._lock = threading.Lock()
        self._lit = False
        self.wake()

    def wake(self) -> None:
        with self._lock:
            if not self._lit:
                self.board.set_backlight(70)
                self._lit = True

    def sleep(self) -> None:
        with self._lock:
            if self._lit:
                self.board.set_backlight(0)
                self.board.set_rgb(0, 0, 0)
                self._lit = False

    def show(self, state: str, body: str = "", footer: str = "") -> None:
        self.wake()
        pixels = self._to_pixels(self.draw(state, body, footer))
        with self._lock:
            self.board.draw_image(0, 0, WIDTH, HEIGHT, pixels)
            self.board.set_rgb(*STATES[state][2])

    def draw(self, state: str, body: str, footer: str) -> Image.Image:
        title, color, _ = STATES[state]
        image = Image.new("RGB", (WIDTH, HEIGHT), BACKGROUND)
        draw = ImageDraw.Draw(image)
        draw.ellipse((MARGIN, 25, MARGIN + 12, 37), fill=color)
        draw.text((MARGIN + 21, 18), title, font=self._title, fill=color)
        step = 22
        room = (HEIGHT - 58 - (36 if footer else 16)) // step
        lines = wrap(body, self._body, WIDTH - 2 * MARGIN)
        if len(lines) > room:
            lines = lines[:room]
            lines[-1] = lines[-1][:-1].rstrip() + "…"
        for i, line in enumerate(lines):
            draw.text((MARGIN, 58 + i * step), line, font=self._body, fill=TEXT)
        if footer:
            draw.text((MARGIN, HEIGHT - 32), footer, font=self._small, fill=QUIET)
        return image
