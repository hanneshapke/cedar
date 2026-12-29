"""The camera, through `rpicam-vid`: one stream of JPEG frames feeds the viewfinder, and the photo
is the frame that was on the screen when the countdown ended.

A photo is held in memory and never written to the SD card.
"""

from __future__ import annotations

import io
import shutil
import subprocess
import tempfile
import threading

from PIL import Image

WIDTH, HEIGHT = 1440, 1080   # 4:3 fills more of the screen; cedar scales a longer side over 1568 down anyway
FRAMES_A_SECOND = 10
_TURNS = {90: Image.Transpose.ROTATE_270, 180: Image.Transpose.ROTATE_180, 270: Image.Transpose.ROTATE_90}


class CameraError(Exception):
    pass


def upright(jpeg: bytes, rotation: int) -> bytes:
    """The frame turned clockwise by `rotation` degrees, for a camera that is mounted that way."""
    if rotation not in _TURNS:
        return jpeg
    out = io.BytesIO()
    with Image.open(io.BytesIO(jpeg)) as image:
        image.transpose(_TURNS[rotation]).save(out, "JPEG", quality=90)
    return out.getvalue()


def turned(image: Image.Image, rotation: int) -> Image.Image:
    return image.transpose(_TURNS[rotation]) if rotation in _TURNS else image


def _program() -> str:
    # `libcamera-vid` is its name before Raspberry Pi OS Bookworm.
    for name in ("rpicam-vid", "libcamera-vid"):
        if shutil.which(name):
            return name
    raise CameraError("No camera program is installed: sudo apt install rpicam-apps-lite")


class Camera:
    def __init__(self):
        self._lock = threading.Lock()            # one program has the camera at a time
        self._changed = threading.Condition()
        self._process: subprocess.Popen | None = None
        self._errors = None
        self._frame: bytes | None = None
        self._ended = True

    def available(self) -> bool:
        with self._lock:
            try:
                listed = subprocess.run([_program(), "--list-cameras"], capture_output=True, text=True, timeout=20)
            except (CameraError, OSError, subprocess.TimeoutExpired):
                return False
            return listed.returncode == 0 and "0 :" in listed.stdout

    def open(self) -> None:
        command = [_program(), "--nopreview", "--timeout", "0", "--codec", "mjpeg", "--quality", "90", "--flush",
                   "--width", str(WIDTH), "--height", str(HEIGHT), "--framerate", str(FRAMES_A_SECOND), "--output", "-"]
        self._lock.acquire()
        try:
            self._errors = tempfile.TemporaryFile()
            self._process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=self._errors)
        except OSError as e:
            self._lock.release()
            raise CameraError(f"The camera can't be used: {e}") from None
        self._frame, self._ended = None, False
        threading.Thread(target=self._read, args=(self._process,), daemon=True).start()

    def _read(self, process: subprocess.Popen) -> None:
        # A frame runs from FF D8 to FF D9, which is nowhere inside one.
        data = b""
        while chunk := process.stdout.read1(65536):
            data += chunk
            while (end := data.find(b"\xff\xd9")) >= 0:
                frame, data = data[: end + 2], data[end + 2 :]
                start = frame.find(b"\xff\xd8")
                if start >= 0:
                    with self._changed:
                        self._frame = frame[start:]
                        self._changed.notify_all()
        with self._changed:
            self._ended = True
            self._changed.notify_all()

    def frame(self, after: bytes | None, timeout: float) -> bytes:
        """The newest frame, once there is one that isn't `after`."""
        with self._changed:
            if not self._changed.wait_for(lambda: self._ended or (self._frame is not None and self._frame is not after), timeout):
                raise CameraError("The camera sends no picture.")
            if self._frame is None or self._frame is after:
                raise CameraError(self._why())
            return self._frame

    def _why(self) -> str:
        said = ""
        if self._errors:
            self._errors.seek(0)
            lines = [line.strip() for line in self._errors.read().decode("utf-8", "replace").splitlines() if line.strip()]
            said = lines[-1] if lines else ""
        if "no cameras available" in said.lower():
            return "No camera was found. Check its cable, with the Pi switched off."
        return f"The camera stopped. {said}".strip()

    def close(self) -> None:
        process, self._process = self._process, None
        if process is None:
            return
        process.terminate()
        try:
            process.wait(timeout=3)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait()
        process.stdout.close()
        self._errors.close()
        self._lock.release()
