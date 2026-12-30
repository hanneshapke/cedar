import unittest

from cedar_pi.words import after_wake, pieces, spoken, yes_or_no


class Spoken(unittest.TestCase):
    def test_markdown_becomes_sentences(self):
        for markdown, words in [
            ("# Weather\n\nIt is **sunny** and *warm* [1][2].", "Weather.\nIt is sunny and warm."),
            ("- milk\n- [x] eggs\n1. bread", "milk.\neggs.\n1. bread."),
            ("See [the page](https://example.com/a?b=c).", "See the page."),
            ("Go to https://www.example.com/long/path.", "Go to example.com."),
            ("Run this:\n```sh\nrm -rf x\n```\nDone 🎉", "Run this:\nDone."),
            ("In May 🍅, or 🌞 June.", "In May, or June."),
            ("| a | b |\n| - | - |\n| 1 | 2 |\nThat's all!", "That's all!"),
            ("![chart](chart.png)", ""),
            ("---\n> quoted `code`", "quoted code."),
            ("my_file_name is 5 * 3 and 21 °C", "my_file_name is 5 * 3 and 21 °C."),
            ("```\nnever closed", ""),
        ]:
            with self.subTest(markdown):
                self.assertEqual(spoken(markdown), words)


class Pieces(unittest.TestCase):
    def test_cut_as_cedar_cuts(self):
        def cut(text):
            return [text[a:b].strip() for a, b in pieces(text)]
        self.assertEqual(cut(" Short. Text. "), ["Short. Text."])
        self.assertEqual(cut(""), [])
        story = " ".join(f"This is sentence number {n}, worth 3.5 points." for n in range(20))
        self.assertEqual(" ".join(cut(story)), story)
        self.assertTrue(all(len(p) <= 300 and p.endswith("points.") for p in cut(story)))
        self.assertEqual(cut("word " * 100), [("word " * 60).strip(), ("word " * 40).strip()])
        self.assertEqual(cut("x" * 700), ["x" * 300, "x" * 300, "x" * 100])
        self.assertEqual(cut("a" * 299 + ". " + "b" * 50 + "."), ["a" * 299 + ".", "b" * 50 + "."])


class AfterWake(unittest.TestCase):
    def test_the_wake_word_is_not_part_of_the_message(self):
        for text, rest in [("Hey Cedar, what is the weather?", "What is the weather?"), ("Hey, Cedar. remind me", "Remind me"),
                           ("hey cedar", ""), ("So anyway. Hey Cedar what time is it", "What time is it"),
                           ("What is a cedar tree?", "What is a cedar tree?"), ("Hey Seder, hi", "Hey Seder, hi")]:
            self.assertEqual(after_wake(text, "hey cedar"), rest)


class YesOrNo(unittest.TestCase):
    def test_only_a_plain_yes_is_one(self):
        for heard in ["Yes.", "Yes, please!", "OK", "Go ahead.", "Ja.", "Oui, d’accord.", "Sí."]:
            self.assertIs(yes_or_no(heard), True, heard)
        for heard in ["No.", "No, don't send it.", "Don’t.", "Nein, danke.", "Non.", "Stop!", "No, yes"]:
            self.assertIs(yes_or_no(heard), False, heard)
        for heard in ["", "Yes but send it to Anna instead", "What does it say?", "Yesterday", "Not sure", "Yes or no"]:
            self.assertIsNone(yes_or_no(heard), heard)


if __name__ == "__main__":
    unittest.main()
