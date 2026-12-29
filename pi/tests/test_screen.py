import threading
import unittest

from PIL import Image

from cedar_pi.screen import BACKGROUND, HEIGHT, LOGO, STATES, WIDTH, Screen


class Board:
    def __init__(self):
        self.light, self.drawn = [], []

    def set_backlight(self, brightness):
        self.light.append(brightness)

    def set_rgb(self, *color):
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
