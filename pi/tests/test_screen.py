import unittest

from cedar_pi.screen import HEIGHT, WIDTH, STATES, Screen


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


if __name__ == "__main__":
    unittest.main()
