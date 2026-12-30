import tempfile
import unittest
from pathlib import Path

from cedar_pi import config


class ConfigTest(unittest.TestCase):
    def test_the_file_and_the_environment(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "cedar-pi.env"
            path.write_text("# comment\nCEDAR_CHAT_URL=https://cedar.example.ts.net/chat/\nCEDAR_CHAT_TOKEN='a=b'\nCEDAR_SPOKEN_NOTE=\n")
            loaded = config.load(path, {"CEDAR_VOICE": "M2"})
            self.assertEqual((loaded.url, loaded.token, loaded.voice, loaded.spoken_note),
                             ("https://cedar.example.ts.net", "a=b", "M2", ""))
            with self.assertRaises(config.ConfigError):
                config.load(path, {"CEDAR_SCREEN_OFF_SECONDS": "soon"})
            self.assertEqual(config.load(path, {"CEDAR_CAMERA_ROTATION": "270"}).camera_rotation, 270)
            self.assertEqual(config.load(path, {}).wake_word, "")
            self.assertEqual(config.load(path, {"CEDAR_WAKE_WORD": " Hey  Cedar "}).wake_word, "Hey Cedar")
            with self.assertRaises(config.ConfigError):
                config.load(path, {"CEDAR_CAMERA_ROTATION": "45"})
            with self.assertRaises(config.ConfigError):
                config.load(Path(folder) / "none", {})

    def test_a_connection_link(self):
        link = "cedar://connect?server=https%3A%2F%2Fspark.tail1.ts.net&token=abc%2B1"
        self.assertEqual(config.parse_link(link), ("https://spark.tail1.ts.net", "abc+1"))
        self.assertEqual(config.parse_link(" http://192.168.1.5:3000/today/ "), ("http://192.168.1.5:3000", ""))
        for wrong in ["", "192.168.1.5:3000", "cedar://connect"]:
            with self.assertRaises(config.ConfigError):
                config.parse_link(wrong)


if __name__ == "__main__":
    unittest.main()
