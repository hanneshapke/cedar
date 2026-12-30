"""`python3 -m cedar_pi` runs the bridge; `check` tests it, `link` reads a connection link for install.sh."""

from __future__ import annotations

import argparse
import logging
import signal
import sys
import threading

from . import config as settings
from .audio import Audio, AudioError
from .camera import Camera, CameraError
from .client import CedarError, Client


def run(config: settings.Config) -> int:
    from .app import App
    from .screen import Screen

    runtime = config.whisplay_dir / "runtime"
    if not runtime.is_dir():
        raise settings.ConfigError(f"no Whisplay driver at {config.whisplay_dir}; set WHISPLAY_DIR")
    sys.path.insert(0, str(runtime))
    from pillow_compat import image_to_rgb565_bytes
    from whisplay_client import create_whisplay_hardware

    # The Whisplay daemon's app when that runs, the hardware itself when not.
    board = create_whisplay_hardware(app_id="cedar", display_name="Cedar", icon="C", use_daemon_default_log=True)
    try:
        screen = Screen(board, image_to_rgb565_bytes, config.whisplay_dir / "daemon" / "fonts")
        app = App(config, Client(config.url, config.token), Audio(config.audio_device), screen, Camera())
        if config.wake_word:
            from .wake import Wake, WakeError

            wake = Wake(config.audio_device, config.wake_word, config.wake_dir, config.wake_threshold, config.wake_seconds, app.woke, app.wake_over)
            try:
                wake.load()
            except WakeError as e:
                # The button works without it.
                logging.getLogger("cedar_pi").warning("no wake word: %s", e)
            else:
                app.wake = wake
                wake.start()
        board.on_button_press(app.press)
        board.on_button_release(app.release)
        for name in ("on_exit_request", "on_focus_revoked"):
            if hasattr(board, name):
                getattr(board, name)(app.quit)
        for sig in (signal.SIGTERM, signal.SIGINT):
            signal.signal(sig, app.quit)
        app.run()
        screen.sleep()
    finally:
        board.cleanup()
    return 0


def check(config: settings.Config) -> int:
    """Each thing the bridge needs, one line each."""
    client = Client(config.url, config.token)
    audio = Audio(config.audio_device)
    ok = True

    def step(what: str, test, optional: bool = False) -> None:
        nonlocal ok
        try:
            problem = test()
        except (CedarError, AudioError, CameraError) as e:
            problem = str(e)
        ok = ok and (optional or not problem)
        mark = "ok  " if not problem else "none" if optional else "FAIL"
        print(f"{mark}  {what}{f': {problem}' if problem else ''}", flush=True)

    def ready(status: dict, state: str, where: str) -> str:
        if status.get("mode") == "off":
            return f"off; turn it on in the web chat under {where}"
        return "" if state == "ready" else f"not ready yet ({state})"

    def voice() -> str:
        status = client.voice()
        return ready(status, status.get("state"), "Settings -> Voice")

    def tts() -> str:
        status = client.tts()
        if status.get("tool") is False:
            return "switched off on the server (SPEECH_GENERATION=off)"
        state = "ready" if status.get("mode") == "remote" else (status.get("local") or {}).get("state")
        return ready(status, state, "Settings -> Voice -> Text to speech")

    def say() -> None:
        wav, _ = client.speak("Hello, this is Cedar.", 0, config.voice)
        audio.play(wav, threading.Event())

    def hear() -> str:
        audio.start_recording()
        threading.Event().wait(3)
        text = client.transcribe(audio.stop_recording())
        print(f"      heard: {text or '(nothing)'}")
        return "" if text else "no words were heard; speak during the test, and check the microphone"

    def photo() -> str:
        camera = Camera()
        if not camera.available():
            return "no camera found; the bridge works without one"
        camera.open()
        try:
            camera.frame(None, 10)
        finally:
            camera.close()
        return ""

    def word() -> str:
        from .wake import Wake, WakeError

        try:
            Wake(config.audio_device, config.wake_word, config.wake_dir, config.wake_threshold, config.wake_seconds, print, print).load()
        except WakeError as e:
            return str(e)
        return ""

    step(f"cedar-chat at {config.url}", lambda: "it is locked" if client.config().get("locked") else "")
    if ok:
        step("speech to text", voice)
        step("text to speech", tts)
    if ok:
        step("speaker (you should hear a sentence)", say)
        print("      say something now, for three seconds")
        step("microphone", hear)
    step("camera", photo, optional=True)
    if config.wake_word:
        step(f'wake word "{config.wake_word}"', word, optional=True)
    return 0 if ok else 1


def main() -> int:
    parser = argparse.ArgumentParser(prog="cedar_pi", description=__doc__)
    parser.add_argument("command", nargs="?", choices=["run", "check", "link"], default="run")
    args = parser.parse_args()
    logging.basicConfig(level=logging.INFO, format="%(levelname)s %(message)s")
    try:
        if args.command == "link":
            # On stdin, so that the token is in no process list.
            print("\n".join(settings.parse_link(sys.stdin.readline())))
            return 0
        config = settings.load()
        return check(config) if args.command == "check" else run(config)
    except settings.ConfigError as e:
        print(f"error: {e}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
