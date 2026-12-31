"""The wake word: the microphone is listened to on the Pi itself, with sherpa-onnx's keyword
spotter, and what follows the word is recorded until a tap sends it.

Nothing leaves the Pi for this. A recording nobody sends is dropped, so a word heard by mistake
sends nothing. `pi/install.sh --wake-word` installs the spotter and its model under `directory`.
"""

from __future__ import annotations

import array
import collections
import io
import logging
import subprocess
import sys
import tempfile
import threading
import time
import wave
from pathlib import Path
from typing import Callable

from .audio import RATE

log = logging.getLogger("cedar_pi")

MODEL = "sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01"   # English
PARTS = {name: f"{name}-epoch-12-avg-2-chunk-16-left-64.int8.onnx" for name in ("encoder", "decoder", "joiner")}
# The model's word pieces for a phrase; any other is cut by sentencepiece with the model's own table.
PIECES = {"hey cedar": "▁HE Y ▁C ED AR"}
CHUNK = RATE // 10 * 2          # a tenth of a second, in bytes
BEFORE = 12                     # chunks kept from before the word was noticed: the word itself, and its start
FRESH_STREAM_SECONDS = 600


class WakeError(Exception):
    pass


def pieces(phrase: str, directory: Path) -> str:
    phrase = " ".join(phrase.lower().split())
    if phrase in PIECES:
        return PIECES[phrase]
    try:
        import sentencepiece
    except ImportError:
        raise WakeError("a wake word of your own needs sentencepiece: run pi/install.sh --wake-word") from None
    cut = sentencepiece.SentencePieceProcessor(model_file=str(directory / "kws" / "bpe.model")).encode(phrase.upper(), out_type=str)
    known = {line.split()[0] for line in (directory / "kws" / "tokens.txt").read_text("utf-8").splitlines() if line.strip()}
    if not cut or any(piece not in known for piece in cut):
        raise WakeError(f"the wake word {phrase!r} can't be spelled for the model; use English words")
    return " ".join(cut)


class Wake:
    def __init__(self, device: str, phrase: str, directory: Path, threshold: float, seconds: float,
                 heard: Callable[[], None], over: Callable[[], None]):
        self.device, self.phrase, self.directory, self.threshold, self.seconds = device, phrase, directory, threshold, seconds
        self._heard, self._over = heard, over
        self._lock = threading.Lock()
        self._recording: bytearray | None = None     # what was said since the word, while a tap is waited for
        self._on = threading.Event()
        self._released = threading.Event()           # the microphone is not in use here
        self._released.set()
        self._stopped = False
        self._spotter = None
        self._keywords = None

    def load(self) -> None:
        """Raises a WakeError that says what is missing."""
        kws = self.directory / "kws"
        if not (kws / PARTS["encoder"]).exists():
            raise WakeError("the wake word's model is not installed: run pi/install.sh --wake-word")
        sys.path.insert(0, str(self.directory / "lib"))
        try:
            import sherpa_onnx
        except ImportError as e:
            raise WakeError(f"sherpa-onnx is not installed ({e}): run pi/install.sh --wake-word") from None
        # Kept open: the spotter reads it by name.
        self._keywords = tempfile.NamedTemporaryFile("w", suffix=".txt", encoding="utf-8")
        self._keywords.write(f"{pieces(self.phrase, self.directory)} #{self.threshold:g} @wake\n")
        self._keywords.flush()
        try:
            self._spotter = sherpa_onnx.KeywordSpotter(
                tokens=str(kws / "tokens.txt"), keywords_file=self._keywords.name, num_threads=1,
                **{name: str(kws / file) for name, file in PARTS.items()})
        except Exception as e:
            raise WakeError(f"the wake word's model could not be loaded: {e}") from None

    def start(self) -> None:
        threading.Thread(target=self._run, daemon=True).start()

    def stop(self) -> None:
        self._stopped = True
        self.listen(False)
        self._on.set()

    def listen(self, on: bool) -> None:
        """Whether to listen. Once it returns for `False`, the microphone is free for someone else."""
        if on:
            self._on.set()
        else:
            self._on.clear()
            self.drop()
            self._released.wait(timeout=3)

    def take(self) -> bytes:
        """What was said since the word, as a WAV file; empty if that was dropped meanwhile."""
        with self._lock:
            sound, self._recording = self._recording, None
        if not sound:
            return b""
        out = io.BytesIO()
        with wave.open(out, "wb") as f:
            f.setnchannels(1)
            f.setsampwidth(2)
            f.setframerate(RATE)
            f.writeframes(bytes(sound))
        return out.getvalue()

    def drop(self) -> None:
        with self._lock:
            self._recording = None

    def _run(self) -> None:
        while True:
            self._on.wait()
            if self._stopped:
                return
            self._released.clear()
            try:
                self._listen()
            except Exception:
                log.exception("the wake word stopped listening")
            finally:
                self._released.set()
            if self._on.is_set() and not self._stopped:
                time.sleep(5)       # the microphone is busy or gone: not in a tight loop

    def _listen(self) -> None:
        command = ["arecord", "-q", "-D", self.device, "-t", "raw", "-f", "S16_LE", "-r", str(RATE), "-c", "1"]
        microphone = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        try:
            spotter, stream, fed = self._spotter, self._spotter.create_stream(), 0
            before: collections.deque[bytes] = collections.deque(maxlen=BEFORE)
            limit = int(self.seconds * RATE) * 2
            while self._on.is_set() and (chunk := microphone.stdout.read(CHUNK)):
                with self._lock:
                    if self._recording is not None:
                        self._recording.extend(chunk)
                        timed_out = len(self._recording) > limit
                        if timed_out:
                            self._recording = None
                    else:
                        timed_out = None
                if timed_out is not None:
                    if timed_out:
                        self._over()
                    continue
                before.append(chunk)
                samples = array.array("h")
                samples.frombytes(chunk[: len(chunk) // 2 * 2])
                stream.accept_waveform(RATE, [sample / 32768 for sample in samples])
                fed += len(samples)
                found = False
                while spotter.is_ready(stream):
                    spotter.decode_stream(stream)
                    found = found or bool(spotter.get_result(stream))
                if found:
                    with self._lock:
                        self._recording = bytearray(b"".join(before))
                    before.clear()
                    spotter.reset_stream(stream)
                    fed = 0
                    self._heard()
                elif fed > FRESH_STREAM_SECONDS * RATE:
                    stream, fed = spotter.create_stream(), 0
        finally:
            microphone.terminate()
            microphone.wait()
            microphone.stdout.close()
