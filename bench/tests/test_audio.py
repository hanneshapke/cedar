"""The fixture server's speech provider: it finds where a piece of sound comes from in the bench's
recordings and answers with the words spoken there, in the shape cedar's provider path reads."""

import hashlib
import itertools
import json
import math
import random
import shutil
import struct
import threading
import unittest
import urllib.error
import urllib.request
from pathlib import Path

from cedar_bench import audio, fixtures

BENCH = Path(__file__).resolve().parent.parent
AUDIO = BENCH / "fixtures" / "audio"
HAS_FFMPEG = shutil.which("ffmpeg") is not None


def wav(samples, rate=audio.RATE, channels=1) -> bytes:
    """A 16-bit PCM WAV file, as cedar sends a provider."""
    data = struct.pack(f"<{len(samples)}h", *samples)
    return (b"RIFF" + struct.pack("<I", 36 + len(data)) + b"WAVEfmt "
            + struct.pack("<IHHIIHH", 16, 1, channels, rate, rate * 2 * channels, 2 * channels, 16)
            + b"data" + struct.pack("<I", len(data)) + data)


def speech_like(seconds: float, seed: int, rate=audio.RATE) -> list[int]:
    """Bursts of tone of random length and loudness with pauses between: as varied over time as
    speech, which is what the provider goes by."""
    rng = random.Random(seed)
    out: list[int] = []
    while len(out) < seconds * rate:
        loud = rng.choice([0, 0, 800, 3000, 9000])
        n = int(rng.uniform(0.08, 0.6) * rate)
        out += [int(loud * math.sin(i * 0.3)) for i in range(n)]
    return out[:int(seconds * rate)]


def synthetic_index(recordings: dict[str, list[int]]) -> dict:
    index = {}
    for name, samples in recordings.items():
        levels = audio.loudness(samples, audio.RATE, audio.HOP_MS)
        words = [f"{name.split('.')[0]}{i}" for i in range(int(len(samples) / audio.RATE * 2))]
        index[name] = {"seconds": round(len(samples) / audio.RATE, 2), "loudness": levels,
                       "words": [[t, w] for t, w in zip(audio.word_times(levels, words), words)]}
    return index


def form(fields: dict[str, bytes], boundary="cedar-bench-boundary") -> tuple[bytes, str]:
    body = b""
    for name, value in fields.items():
        extra = '; filename="audio.wav"\r\nContent-Type: audio/wav' if name == "file" else ""
        body += f'--{boundary}\r\nContent-Disposition: form-data; name="{name}"{extra}\r\n\r\n'.encode()
        body += value + b"\r\n"
    return body + f"--{boundary}--\r\n".encode(), f"multipart/form-data; boundary={boundary}"


class MatchingTest(unittest.TestCase):
    """Without ffmpeg: recordings made up here, indexed the way audio-index indexes."""

    @classmethod
    def setUpClass(cls):
        cls.sounds = {"a.wav": speech_like(70, 1), "b.wav": speech_like(25, 2)}
        cls.index = synthetic_index(cls.sounds)

    def test_pieces_are_found_where_they_start_and_end(self):
        a = self.sounds["a.wav"]
        rate = audio.RATE
        for start, end in [(0, 30), (30.37, 58.5), (58.5, 70), (12.2, 15.0)]:
            name, s, e, score = audio.locate(a[int(start * rate):int(end * rate)], rate, self.index)
            self.assertEqual(name, "a.wav")
            self.assertAlmostEqual(s, start, delta=0.02)
            self.assertAlmostEqual(e, end, delta=0.02)
            self.assertLess(score, 1)
        self.assertEqual(audio.locate(self.sounds["b.wav"][rate * 3:rate * 20], rate, self.index)[0], "b.wav")

    def test_volume_rate_and_channels_do_not_matter(self):
        piece = self.sounds["a.wav"][audio.RATE * 40:audio.RATE * 52]
        quieter = [s // 4 for s in piece]
        self.assertEqual(audio.locate(quieter, audio.RATE, self.index)[:2], ("a.wav", 40.0))
        # Twice the rate, on two channels: each sample twice, on both.
        doubled = [s for s in piece for _ in range(4)]
        samples, rate = audio.read_wav(wav(doubled, rate=32000, channels=2))
        self.assertEqual(audio.locate(samples, rate, self.index)[:2], ("a.wav", 40.0))

    def test_other_sound_is_not_mistaken_for_a_recording(self):
        rate = audio.RATE
        self.assertIsNone(audio.locate(speech_like(10, 99), rate, self.index))
        self.assertIsNone(audio.locate([0] * rate * 5, rate, self.index))
        self.assertIsNone(audio.locate([int(5000 * math.sin(i * 0.1)) for i in range(rate * 5)], rate, self.index))
        noise = random.Random(3)
        self.assertIsNone(audio.locate([noise.randint(-3000, 3000) for _ in range(rate * 5)], rate, self.index))

    def test_the_answer_is_the_words_of_the_piece_and_the_last_piece_ends_the_recording(self):
        a, rate = self.sounds["a.wav"], audio.RATE
        words = self.index["a.wav"]["words"]
        heard = []
        for start, end in [(0, 29.5), (29.5, 59.0), (59.0, 70)]:
            text, note = audio.transcribe(wav(a[int(start * rate):int(end * rate)]), self.index)
            self.assertEqual((note["recording"], note["length"]), ("a.wav", 70.0))
            heard += text.split()
        self.assertEqual(heard, [w for _, w in words], "every word once, in order")
        self.assertEqual(audio.transcribe(wav(speech_like(4, 5)), self.index),
                         ("", {"recording": None, "seconds": 4.0}))

    def test_words_take_time_in_proportion_to_their_length_over_the_voiced_parts(self):
        levels = [0] * 100 + [60] * 100 + [0] * 100 + [60] * 100  # silence, speech, silence, speech
        times = audio.word_times(levels, ["aaaa", "bbbb", "cccc", "dddd"])
        self.assertEqual(times, sorted(times))
        self.assertTrue(all(1.0 <= t < 2.0 or 3.0 <= t < 4.0 for t in times), times)
        self.assertLess(times[1], 2.0)
        self.assertGreaterEqual(times[2], 3.0)

    def test_what_is_not_a_wav_file_or_a_form_is_refused(self):
        with self.assertRaises(audio.NotAudio):
            audio.read_wav(b"ID3\x04 an mp3")
        with self.assertRaises(audio.NotAudio):
            audio.read_wav(wav([0] * 10)[:20])
        eight_bit = bytearray(wav([0] * 10))
        eight_bit[34:36] = struct.pack("<H", 8)
        with self.assertRaises(audio.NotAudio):
            audio.read_wav(bytes(eight_bit))
        with self.assertRaises(audio.NotAudio):
            audio.multipart(b"", "application/json")
        body, ctype = form({"model": b"m", "file": b"\x00\r\n\x01"})
        self.assertEqual(audio.multipart(body, ctype), {"model": b"m", "file": b"\x00\r\n\x01"})


class IndexTest(unittest.TestCase):
    """index.json is in step with the recordings and their scripts."""

    def test_every_recording_is_indexed_with_its_script(self):
        index = audio.load_index(AUDIO)
        texts = audio.scripts(AUDIO / "README.md")
        recordings = {p.name for p in AUDIO.iterdir() if p.suffix in (".mp3", ".m4a", ".wav", ".ogg",
                                                                      ".opus", ".flac", ".webm")}
        self.assertEqual(set(index), recordings)
        self.assertEqual(set(texts), recordings)
        for name, rec in index.items():
            with self.subTest(name):
                self.assertEqual(rec["sha256"], hashlib.sha256((AUDIO / name).read_bytes()).hexdigest(),
                                 "the recording changed: run `python -m cedar_bench audio-index`")
                self.assertEqual(" ".join(w for _, w in rec["words"]), texts[name],
                                 "the script changed: run `python -m cedar_bench audio-index`")
                times = [t for t, _ in rec["words"]]
                self.assertEqual(times, sorted(times))
                self.assertLess(times[-1], rec["seconds"])
                self.assertAlmostEqual(len(rec["loudness"]) * audio.HOP_MS / 1000, rec["seconds"], delta=0.2)

    @unittest.skipUnless(HAS_FFMPEG, "needs ffmpeg")
    def test_the_index_is_what_audio_index_would_write(self):
        self.assertEqual(audio.build_index(AUDIO), audio.load_index(AUDIO))


class SpeechProviderTest(unittest.TestCase):
    """The provider over HTTP, as cedar calls it (`POST /audio/transcriptions`, a multipart form
    with `model` and `file`), on the real recordings."""

    @classmethod
    def setUpClass(cls):
        fx = fixtures.Fixtures(BENCH / "fixtures", BENCH / "personas", "")
        cls.server = fixtures.FixtureServer(("127.0.0.1", 0), fx)
        cls.base = fx.public_url = f"http://127.0.0.1:{cls.server.server_address[1]}"
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        self.call("/_admin/reset", json.dumps({}).encode(), "application/json")

    def call(self, path, body=None, ctype=None):
        req = urllib.request.Request(self.base + path, data=body, method="POST" if body is not None else "GET")
        if ctype:
            req.add_header("Content-Type", ctype)
        with urllib.request.urlopen(req) as r:
            data = r.read()
            return json.loads(data) if r.headers.get_content_type() == "application/json" else data.decode()

    def transcribe(self, samples, **extra):
        return self.call("/speech/v1/audio/transcriptions",
                         *form({"model": audio.SPEECH_MODEL.encode(), "file": wav(samples), **extra}))

    def test_the_model_is_listed(self):
        listed = self.call("/speech/v1/models")
        self.assertEqual([m["id"] for m in listed["data"]], [audio.SPEECH_MODEL])

    @unittest.skipUnless(HAS_FFMPEG, "needs ffmpeg")
    def test_a_recording_in_pieces_is_written_down_and_noted_until_reset(self):
        samples = audio.decode(AUDIO / "meeting.m4a")
        rate = audio.RATE
        cuts = [0, int(28.4 * rate), int(57.9 * rate), len(samples)]
        heard = [self.transcribe(samples[a:b])["text"] for a, b in itertools.pairwise(cuts)]
        script = audio.scripts(AUDIO / "README.md")["meeting.m4a"]
        self.assertEqual(" ".join(heard), script)
        self.assertTrue(heard[0].startswith("Okay, let's start."))
        self.assertTrue(heard[2].endswith("Thanks, everyone."))
        noted = self.call("/_admin/state")["transcriptions"]
        self.assertEqual([(n["recording"], n["start"], n["end"], n["model"]) for n in noted],
                         [("meeting.m4a", 0.0, 28.4, audio.SPEECH_MODEL),
                          ("meeting.m4a", 28.4, 57.9, audio.SPEECH_MODEL),
                          ("meeting.m4a", 57.9, 74.3, audio.SPEECH_MODEL)])
        self.setUp()
        self.assertEqual(self.call("/_admin/state")["transcriptions"], [])

    @unittest.skipUnless(HAS_FFMPEG, "needs ffmpeg")
    def test_a_cut_the_agent_made_itself_is_found_in_its_recording(self):
        piece = audio.decode(AUDIO / "lena.mp3")[audio.RATE * 9:audio.RATE * 15]
        out = self.transcribe([s // 2 for s in piece], response_format=b"text")
        self.assertIsInstance(out, str)
        self.assertIn("Freitag", out)
        self.assertNotIn("Hallo", out)
        (note,) = self.call("/_admin/state")["transcriptions"]
        self.assertEqual((note["recording"], note["start"]), ("lena.mp3", 9.0))

    def test_unknown_sound_gets_no_words_and_bad_requests_say_why(self):
        self.assertEqual(self.transcribe(speech_like(6, 7)), {"text": ""})
        self.assertEqual(self.call("/_admin/state")["transcriptions"],
                         [{"recording": None, "seconds": 6.0, "model": audio.SPEECH_MODEL}])
        for fields in ({"model": b"m", "file": b"ID3 not a wav"}, {"file": wav([0] * 100)}):
            with self.assertRaises(urllib.error.HTTPError) as e:
                self.call("/speech/v1/audio/transcriptions", *form(fields))
            self.assertEqual(e.exception.code, 400)
            self.assertIn("message", json.loads(e.exception.read())["error"])


if __name__ == "__main__":
    unittest.main()
