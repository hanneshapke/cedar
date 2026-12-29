"""The microphone and the speaker, through ALSA's `arecord` and `aplay`.

A recording is held in memory and never written to the SD card.
"""

from __future__ import annotations

import io
import os
import subprocess
import tempfile
import threading
import time
import wave

RATE = 16_000            # what the speech model takes
MAX_SECONDS = 115        # cedar writes down two minutes at most
_MAX_BYTES = MAX_SECONDS * RATE * 2


class AudioError(Exception):
    pass


class Audio:
    def __init__(self, device: str):
        self.device = device
        self._recorder: subprocess.Popen | None = None
        self._reader: threading.Thread | None = None
        self._sound = bytearray()

    def start_recording(self) -> None:
        self._sound = sound = bytearray()
        command = ["arecord", "-q", "-D", self.device, "-t", "raw", "-f", "S16_LE", "-r", str(RATE), "-c", "1"]
        try:
            self._recorder = recorder = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        except OSError as e:
            raise AudioError(f"The microphone can't be used: {e}") from None

        def read():
            while len(sound) < _MAX_BYTES and (chunk := recorder.stdout.read1(8192)):
                sound.extend(chunk)
            recorder.terminate()

        self._reader = threading.Thread(target=read, daemon=True)
        self._reader.start()

    def drop_recording(self) -> None:
        """Ends a recording nobody wants: a tap."""
        if self._recorder is not None:
            recorder, self._recorder = self._recorder, None
            recorder.terminate()
            self._reader.join(timeout=2)
            recorder.wait()
            recorder.stdout.close()
            recorder.stderr.close()

    def stop_recording(self) -> bytes:
        """The recording as a WAV file."""
        recorder, reader = self._recorder, self._reader
        if recorder is None:
            return b""
        self._recorder = self._reader = None
        # People let go of the button on the last word.
        time.sleep(0.2)
        recorder.terminate()
        reader.join(timeout=2)
        error = recorder.stderr.read().decode("utf-8", "replace").strip()
        recorder.wait()
        recorder.stdout.close()
        recorder.stderr.close()
        if not self._sound:
            raise AudioError(f"The microphone gave no sound. {error}".strip())
        out = io.BytesIO()
        with wave.open(out, "wb") as f:
            f.setnchannels(1)
            f.setsampwidth(2)
            f.setframerate(RATE)
            f.writeframes(bytes(self._sound[: len(self._sound) // 2 * 2]))
        return out.getvalue()

    def play(self, wav: bytes, stop: threading.Event) -> None:
        """Plays a WAV file to its end, or until `stop` is set."""
        with tempfile.TemporaryFile(dir="/dev/shm" if os.path.isdir("/dev/shm") else None) as f:
            f.write(wav)
            f.seek(0)
            try:
                player = subprocess.Popen(["aplay", "-q", "-D", self.device, "-"], stdin=f, stderr=subprocess.PIPE)
            except OSError as e:
                raise AudioError(f"The speaker can't be used: {e}") from None
            with player.stderr:
                while player.poll() is None:
                    if stop.wait(0.03):
                        player.terminate()
                        player.wait()
                        return
                if player.returncode != 0:
                    raise AudioError("The speaker can't be used: " + player.stderr.read().decode("utf-8", "replace").strip())
