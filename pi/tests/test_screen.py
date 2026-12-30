import io
import threading
import unittest

from PIL import Image, ImageChops

from cedar_pi.camera import upright
from cedar_pi.screen import PRIVATE, BACKGROUND, HEIGHT, LOGO, STATES, WIDTH, Screen


class Board:
    def __init__(self):
        self.light, self.drawn = [], []

    def set_backlight(self, brightness):
        self.light.append(brightness)

    def set_rgb(self, *color):
        pass

    def fill_screen(self, color):
        pass

    def draw_image(self, x, y, width, height, pixels):
        self.drawn.append((x, y, width, height, len(pixels)))


class ScreenTest(unittest.TestCase):
    def test_any_text_fits_and_the_light_follows(self):
        board = Board()
        screen = Screen(board, lambda image: image.convert("L").tobytes() * 2)
        for state in STATES:
            for body in ["", "word " * 400, "x" * 500, "Grüße, ça va?\n\nzwei"]:
                screen.show(state, body, "footer")
        self.assertEqual(set(board.drawn), {(0, 0, WIDTH, HEIGHT, WIDTH * HEIGHT * 2)})
        screen.sleep()
        screen.sleep()
        screen.show("ready")
        self.assertEqual(board.light, [70, 0, 70])

    def test_nothing_covers_the_logo(self):
        screen = Screen(Board(), lambda image: b"")
        screen.show("home")
        with Image.open(LOGO) as logo:
            alone = Image.new("RGB", logo.size, BACKGROUND)
            alone.paste(logo, (0, 0), logo)
        left = (WIDTH - logo.width) // 2
        shown = screen._page.draw(None).crop((left, 42, left + logo.width, 42 + logo.height))
        self.assertEqual(shown.tobytes(), alone.tobytes())

    def test_a_picture_takes_the_place_of_the_text(self):
        board = Board()
        screen = Screen(board, lambda image: image.tobytes())
        out = io.BytesIO()
        Image.new("RGB", (1440, 1080), (200, 30, 30)).save(out, "JPEG")
        for turn, (width, height) in [(0, (240, 180)), (90, (140, 186))]:
            screen.show("camera", "", "Tap to cancel", picture=out.getvalue(), turn=turn, badge="3")
            r, g, _ = screen._page.draw(None).split()
            red = ImageChops.multiply(r.point(lambda v: 255 * (v > 150)), g.point(lambda v: 255 * (v < 90))).getbbox()
            self.assertEqual((red[2] - red[0], red[3] - red[1]), (width, height), turn)
        self.assertEqual(len(board.drawn), 2)
        self.assertEqual(len(upright(out.getvalue(), 0)), len(out.getvalue()))
        with Image.open(io.BytesIO(upright(out.getvalue(), 90))) as tall:
            self.assertEqual(tall.size, (1080, 1440))

    def test_off_the_record_is_marked_on_every_screen(self):
        screen = Screen(Board(), lambda image: b"")
        for private in (False, True):
            screen.private = private
            for state in ("home", "listening", "ready"):
                screen.show(state, "text", "footer")
                self.assertEqual(screen._page.draw(None).getpixel((120, 2)) == PRIVATE, private, state)

    def test_a_long_text_scrolls_to_its_end(self):
        board = Board()
        screen = Screen(board, lambda image: image.convert("L").tobytes() * 2)
        words = "word " * 200
        screen.show("speaking", words, "footer", at=0)
        page = screen._page
        offsets = [page.offset(n / 100) for n in range(101)]
        self.assertEqual(offsets, sorted(offsets))
        self.assertEqual((offsets[0], offsets[-1]), (0, (len(page._lines) - page._room) * 22))
        drawn = len(board.drawn)
        screen.show("speaking", words, "footer", at=0)          # nothing moved
        stopped = threading.Event()
        stopped.set()
        screen.show("speaking", words, "footer", at=1, unless=stopped)
        self.assertEqual(len(board.drawn), drawn)
        screen.show("speaking", words, "footer", at=1)
        self.assertEqual(len(board.drawn), drawn + 1)
        screen.show("ready", "short", at=1)
        self.assertEqual(screen._page.offset(1), 0)


if __name__ == "__main__":
    unittest.main()
