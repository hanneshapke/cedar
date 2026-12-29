import unittest

from cedar_pi.words import spoken, yes_or_no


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
