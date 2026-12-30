"""The Whisplay's screen and light: what Cedar is doing, and the words."""

from __future__ import annotations

import io
import threading
import time
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont, ImageOps

from .camera import turned

WIDTH, HEIGHT = 240, 280
MARGIN = 16
TOP, STEP = 58, 22       # where the text begins, and the height of a line
BACKGROUND, TEXT, QUIET = (12, 20, 16), (235, 240, 236), (140, 155, 146)
PRIVATE = (170, 130, 255)

# The heading, its color, and the light's (off while nothing happens).
STATES = {
    "home": ("", TEXT, (0, 0, 0)),
    "ready": ("Hold to talk", (92, 190, 130), (0, 0, 0)),
    "listening": ("Listening", (240, 90, 80), (255, 0, 0)),
    "thinking": ("Thinking", (240, 180, 70), (255, 120, 0)),
    "speaking": ("Cedar", (92, 190, 130), (0, 160, 60)),
    "asking": ("Your OK?", (170, 140, 250), (120, 0, 255)),
    "camera": ("Camera", (235, 240, 236), (255, 255, 255)),
    "photo": ("Photo", (92, 190, 130), (0, 0, 0)),
    "error": ("Problem", (240, 90, 80), (0, 0, 0)),
}


# docs/assets/cedar-mark-on-dark.svg over the name in cedar-lockup-on-dark.svg, at the size it is shown.
LOGO = Path(__file__).with_name("logo.png")


def font(size: int, folder: Path | None, bold: bool = False):
    name = "DejaVuSans-Bold.ttf" if bold else "DejaVuSans.ttf"
    for place in (folder, Path("/usr/share/fonts/truetype/dejavu")):
        if place and (place / name).exists():
            return ImageFont.truetype(str(place / name), size)
    try:
        return ImageFont.load_default(size)
    except TypeError:  # Pillow before 10.1
        return ImageFont.load_default()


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
        # Held while a frame is made and drawn, so that a frame begun earlier never covers a later one.
        self._lock = threading.RLock()
        self._lit = False
        self._page: Page | None = None
        self.private = False         # off the record: a line along the top of every screen says so
        self._drawn: tuple | None = None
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

    def showing(self, state: str) -> bool:
        with self._lock:
            return self._lit and self._page is not None and self._page.key[0] == state

    def flash(self, unless: threading.Event | None = None) -> None:
        """White for a moment: the photo was taken."""
        with self._lock:
            if unless and unless.is_set():
                return
            self.wake()
            self.board.fill_screen(0xFFFF)
            self._drawn = None
            time.sleep(0.08)

    def show(self, state: str, body: str = "", footer: str = "", at: float | None = None,
             unless: threading.Event | None = None, picture: bytes | None = None, turn: int = 0, badge: str = "") -> None:
        """Shows `body` from its start, or, with `at`, scrolled to where a voice reading it is, from
        0 to 1. A `picture` (a JPEG, turned by `turn` degrees) takes the text's place, and `badge`
        is a word at the top right. Nothing is drawn once `unless` is set."""
        with self._lock:
            if unless and unless.is_set():
                return
            self.wake()
            key = (state, body, footer, picture, turn, badge, self.private)
            if not self._page or self._page.key != key:
                self._page = Page(self, key)
                self.board.set_rgb(*STATES[state][2])
            offset = None if at is None else self._page.offset(at)
            if self._drawn == (self._page.key, offset):
                return
            self.board.draw_image(0, 0, WIDTH, HEIGHT, self._to_pixels(self._page.draw(offset)))
            self._drawn = (self._page.key, offset)


class Page:
    """One text on the screen. The whole text is drawn once, and scrolling only moves it."""

    def __init__(self, screen: Screen, key: tuple):
        self.key = key
        state, body, footer, picture, turn, badge, private = key
        self._face = screen._body
        title, color, _ = STATES[state]
        self._frame = Image.new("RGB", (WIDTH, HEIGHT), BACKGROUND)
        draw = ImageDraw.Draw(self._frame)
        if private:
            draw.rectangle((0, 0, WIDTH, 5), fill=PRIVATE)
        self._lines: list[str] = []
        self._text: Image.Image | None = None
        self._room = (HEIGHT - TOP - (36 if footer else 16)) // STEP
        if state == "home":
            with Image.open(LOGO) as logo:
                self._frame.paste(logo, ((WIDTH - logo.width) // 2, 42), logo)
            line = next(iter(wrap(body, self._face, WIDTH - 2 * MARGIN)), "")
            draw.text((WIDTH / 2, 222), line, font=self._face, fill=QUIET, anchor="ma")
            draw.text((WIDTH / 2, 250), footer, font=screen._small, fill=QUIET, anchor="ma")
            return
        draw.ellipse((MARGIN, 25, MARGIN + 12, 37), fill=color)
        draw.text((MARGIN + 21, 18), title, font=screen._title, fill=color)
        if badge:
            draw.text((WIDTH - MARGIN, 18), badge, font=screen._title, fill=color, anchor="ra")
        if footer:
            draw.text((MARGIN, HEIGHT - 32), footer, font=screen._small, fill=QUIET)
        if picture:
            # As wide as the screen, between the heading and the footer.
            box = (WIDTH, HEIGHT - TOP - 36)
            with Image.open(io.BytesIO(picture)) as image:
                image.draft("RGB", (box[1], box[0]) if turn in (90, 270) else box)
                small = ImageOps.contain(turned(image.convert("RGB"), turn), box)
            self._frame.paste(small, ((WIDTH - small.width) // 2, TOP + (box[1] - small.height) // 2))
            return
        self._lines = wrap(body, self._face, WIDTH - 2 * MARGIN)

    def _draw_lines(self, lines: list[str]) -> Image.Image:
        image = Image.new("RGB", (WIDTH, max(1, len(lines)) * STEP), BACKGROUND)
        draw = ImageDraw.Draw(image)
        for i, line in enumerate(lines):
            draw.text((MARGIN, i * STEP), line, font=self._face, fill=TEXT)
        return image

    def offset(self, at: float) -> int:
        """How many pixels of the text are above the screen's when `at` of it was read: the line
        being read is the third one, except near the start and the end."""
        left = at * sum(len(line) + 1 for line in self._lines)
        line = 0.0
        for text in self._lines:
            if left <= len(text) + 1:
                line += left / (len(text) + 1)
                break
            left -= len(text) + 1
            line += 1
        return int(max(0, min(line - 2.5, len(self._lines) - self._room)) * STEP)

    def draw(self, offset: int | None) -> Image.Image:
        image = self._frame.copy()
        if not self._lines:
            return image
        if offset is None and len(self._lines) > self._room:
            lines = self._lines[: self._room]
            lines[-1] = lines[-1][:-1].rstrip() + "…"
            image.paste(self._draw_lines(lines), (0, TOP))
            return image
        if self._text is None:
            self._text = self._draw_lines(self._lines)
        offset = offset or 0
        image.paste(self._text.crop((0, offset, WIDTH, min(offset + self._room * STEP, self._text.height))), (0, TOP))
        return image
