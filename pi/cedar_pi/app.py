"""Hold the button, talk, let go: what was said goes to Cedar as a message, and the answer is read aloud.

The main thread takes what the button does, one press after another. Each question is an `Exchange`
on a thread of its own: write the recording down, send it, follow the answer, say it.
"""

from __future__ import annotations

import io
import logging
import math
import queue
import struct
import threading
import time
import wave
from concurrent.futures import ThreadPoolExecutor
from typing import Callable

from .audio import AudioError
from .camera import CameraError, upright
from .client import TERMINAL, CedarError
from .config import Config
from .words import after_wake, pieces, spoken, yes_or_no

log = logging.getLogger("cedar_pi")

TAP_SECONDS = 0.35       # shorter than this is a tap, not talking
TAP_GAP_SECONDS = 0.4    # how soon the next tap of a double or triple tap follows
CAMERA_START_SECONDS = 10
RETRY_SECONDS = 30
HOME_SECONDS = 60
STOP_SECONDS = 20        # how long a stopped answer gets to end

# What the screen says while a tool runs. A tool not listed is named by its own name.
DOING = {
    "web_search": "Searching the web", "fetch_url": "Reading a page", "weather_forecast": "Looking at the weather",
    "bash": "Working in the sandbox", "run_python": "Running a script", "write_file": "Writing a file",
    "generate_pdf": "Making a PDF", "generate_chart": "Drawing a chart", "generate_image": "Making a picture",
}


def _blip() -> bytes:
    """A short quiet tone: the wake word was heard."""
    samples = [int(5000 * math.sin(2 * math.pi * 880 * n / 16000) * min(1, n / 160, (1440 - n) / 480)) for n in range(1440)]
    out = io.BytesIO()
    with wave.open(out, "wb") as f:
        f.setnchannels(1)
        f.setsampwidth(2)
        f.setframerate(16000)
        f.writeframes(struct.pack(f"<{len(samples)}h", *samples))
    return out.getvalue()


BLIP = _blip()


def doing(tool: str) -> str:
    return DOING.get(tool) or tool.replace("__", " ").replace("_", " ").capitalize()


class App:
    def __init__(self, config: Config, client, audio, screen, camera=None, wake=None, clock=time.monotonic):
        self.config = config
        self.client = client
        self.audio = audio
        self.screen = screen
        self.camera = camera
        self.wake = wake                 # listens for the wake word, if there is one
        self._woken = False              # the wake word was said: what follows is recorded until a tap sends it
        self.clock = clock
        self.conversation: str | None = None
        self.last_used = 0.0
        self.current: Exchange | None = None
        self.has_camera = False
        self._fresh = False          # a triple tap just started a conversation: another takes it off the record
        self.private = False         # off the record: the conversation is a private one of Cedar's
        self.silent = False          # ... and nothing is read aloud, since the voice is made elsewhere
        self._undeleted: list[str] = []   # private conversations Cedar could not be told to delete yet
        self._tidied = 0.0
        self.photo: bytes | None = None      # taken, and waiting for the question it goes with
        self.viewfinder: Viewfinder | None = None
        # A SimpleQueue, since a signal handler (`quit`) may put to it while the main thread waits on it.
        self._events: queue.SimpleQueue = queue.SimpleQueue()
        self._pressed_at: float | None = None
        self._recording = False
        self._tap = ""               # what a tap means, decided when the button goes down
        self._answers: str | None = None  # the approval that what is being said answers
        self._taps = 0               # taps so far, while another may follow
        self._taps_until = 0.0
        self._home_line = ""

    # The board calls these from its own thread.

    def press(self) -> None:
        self._events.put(("press", self.clock()))

    def release(self) -> None:
        self._events.put(("release", self.clock()))

    def quit(self, *_) -> None:
        self._events.put(("quit", None))

    def woke(self) -> None:
        self._events.put(("wake", None))

    def wake_over(self) -> None:
        self._events.put(("wake_over", None))

    def run(self) -> None:
        self.home()
        if self.camera:
            threading.Thread(target=lambda: self._events.put(("camera", self.camera.available())), daemon=True).start()
        idle_since = self.clock()
        while True:
            if self.wake:
                self.wake.listen(self._woken or self._idle())
            try:
                what, value = self._events.get(timeout=0.05 if self._taps else 1)
            except queue.Empty:
                if self._taps:
                    idle_since = self.clock()
                    if self._pressed_at is None and self.clock() >= self._taps_until:
                        taps, self._taps = self._taps, 0
                        self._tapped(taps)
                    continue
                busy = self._pressed_at is not None or self.viewfinder or self._woken or (self.current and not self.current.done.is_set())
                if busy:
                    idle_since = self.clock()
                    continue
                self._tidy()
                if self.clock() - idle_since > (self.config.screen_off_seconds or HOME_SECONDS):
                    # A photo nobody asked about is not kept. A screen that stays on goes back to the logo.
                    self.photo, self._fresh = None, False
                    (self.screen.sleep if self.config.screen_off_seconds else self.home)()
                continue
            idle_since = self.clock()
            if what == "quit":
                break
            try:
                getattr(self, "_" + what)(value)
            except AudioError as e:
                self._recording = False
                self.screen.show("error", str(e))
        self.audio.drop_recording()
        if self.wake:
            self.wake.stop()
        if self.viewfinder:
            self.viewfinder.cancel()
            self.viewfinder.join(timeout=5)
        if self.current:
            self.current.stop()
            self.current.join(timeout=5)
        self.forget()

    def home(self, line: str = "") -> None:
        self._home_line = line
        if self.private:
            self.screen.show("home", line or "Off the record", "Hold to talk · Triple tap ends it")
        elif self._fresh:
            self.screen.show("home", line or self._invitation(), "Triple tap again: off the record")
        else:
            self.screen.show("home", line or self._invitation(), "Double tap for the camera" if self.has_camera else "")

    def _invitation(self) -> str:
        return f'Hold, or say "{self.config.wake_word.title()}"' if self.wake else "Hold to talk"

    def _idle(self) -> bool:
        """Nothing goes on, on the record: the wake word is listened for."""
        return (self._pressed_at is None and not self._taps and not self.viewfinder and not self.private
                and not (self.current and not self.current.done.is_set()))

    def forget(self) -> None:
        """Leaves the conversation. A private one is deleted: now, or as soon as Cedar is reached."""
        conversation, self.conversation = self.conversation, None
        if conversation and self.private:
            self._undeleted.append(conversation)
            self._delete()

    def _delete(self) -> None:
        for conversation in list(self._undeleted):
            try:
                self.client.delete_conversation(conversation)
            except CedarError as e:
                if e.status != 404:
                    log.warning("a private conversation is not deleted yet: %s", e)
                    continue
            self._undeleted.remove(conversation)

    def _tidy(self) -> None:
        """While nothing goes on: a private conversation is not kept past the time a new one would start."""
        now = self.clock()
        if self.private and self.conversation and now - self.last_used > self.config.new_conversation_minutes * 60:
            self.forget()
        elif self._undeleted and now - self._tidied > RETRY_SECONDS:
            self._delete()
        else:
            return
        self._tidied = now

    def _go_private(self) -> None:
        try:
            if not self.client.config().get("private_chats"):
                raise CedarError("This Cedar has no private conversations yet. Update it.")
            if self.client.voice().get("leaves_computer"):
                raise CedarError("Off the record needs speech to text on Cedar's own computer: what you say goes to a provider now. "
                                 "Change it in the web chat under Settings, Voice.")
            self.silent = bool(self.client.tts().get("leaves_computer"))
        except CedarError as e:
            self.screen.show("error", str(e), "Still on the record")
            return
        self.conversation = self.photo = None
        self.private = self.screen.private = True
        self._fresh = False
        self.home()

    def _leave_private(self) -> None:
        had = bool(self.conversation)
        self.forget()
        self.photo = None
        self.private = self.screen.private = self.silent = False
        self._fresh = True
        if not had:
            self.home("On the record again.")
        elif self._undeleted:
            self.home("Ended. Deleted once Cedar is reached.")
        else:
            self.home("Ended and deleted.")

    def review(self, footer: str = "Hold to ask · Tap to discard") -> None:
        self.screen.show("photo", "", footer, picture=self.photo)

    def _press(self, at: float) -> None:
        self._pressed_at = at
        self._answers = None
        if self.viewfinder:
            self._tap = "cancel"
            return
        if self._woken:
            self._tap = "send"
            return
        if self.wake:
            self.wake.listen(False)      # the microphone is the button's now
        exchange = self.current if self.current and self.current.active() else None
        phase = exchange.phase if exchange else ""
        if phase == "thinking":
            # Cedar takes one message at a time: the button stops the one it is on.
            self._tap = "stop"
            self.screen.wake()
            return
        if phase == "asking":
            self._answers = exchange.approval
            exchange.hush()
            self._tap = "stop"
        elif phase == "speaking":
            exchange.stop()
            self._tap = "hush"
        else:
            self._tap = "nothing"
        self.audio.start_recording()
        self._recording = True
        photo = self.photo if self._tap == "nothing" else None
        self.screen.show("listening", "Say yes or no." if self._answers else "", "Let go to send", picture=photo)

    def _release(self, at: float) -> None:
        if self._pressed_at is None:
            return
        held, self._pressed_at = at - self._pressed_at, None
        if self._tap == "cancel":
            if self.viewfinder:
                self.viewfinder.cancel()
                self.viewfinder = None
                self.home("Cancelled.")
            return
        if self._tap == "send":
            recording = self.wake.take() if self._woken else b""
            self._woken = False
            if recording:
                self._fresh = False
                self.current, self.photo = Exchange(self, recording, self.current, self.photo, woken=True), None
                self.current.start()
            return
        recorded, self._recording = self._recording, False
        if recorded and held >= TAP_SECONDS:
            self._taps = 0
            recording = self.audio.stop_recording()
            if self._answers:
                if self.current.approval == self._answers:
                    self.current.answer(self._answers, recording)
                else:
                    # Answered on the phone meanwhile, or too late.
                    self.current.settled()
            else:
                self._fresh = False
                self.current, self.photo = Exchange(self, recording, self.current, self.photo), None
                self.current.start()
            return
        self.audio.drop_recording()
        if self._tap == "stop":
            if self.current.active():
                self.current.stop()
                self.home("Stopped.")
        elif self._tap == "hush":
            self.home()
        else:
            # What it means is known once no other tap follows.
            self._taps += 1
            self._taps_until = at + TAP_GAP_SECONDS
            self.review() if self.photo else self.home()

    def _tapped(self, taps: int) -> None:
        if taps == 1 and self.photo:
            self.photo = None
            self.home("Photo discarded.")
        elif taps == 2 and self.camera:
            self.photo, self._fresh = None, False
            self.viewfinder = Viewfinder(self)
            self.viewfinder.start()
        elif taps == 3 and self.private:
            self._leave_private()
        elif taps == 3 and self._fresh:
            self._go_private()
        elif taps == 3:
            self.forget()
            self.photo, self._fresh = None, True
            self.home("New conversation.")

    # What the other threads report.

    def _wake(self, _) -> None:
        if self._woken or not self._idle():
            self.wake.drop()
            return
        self._woken, self._fresh = True, False
        self.screen.show("listening", "", "Tap to send", picture=self.photo)
        threading.Thread(target=self._blip, daemon=True).start()

    def _blip(self) -> None:
        try:
            self.audio.play(BLIP, threading.Event())
        except AudioError as e:
            log.info("the sound for the wake word: %s", e)

    def _wake_over(self, _) -> None:
        if self._woken:
            self._woken = False
            self.review() if self.photo else self.home("Not sent.")

    def _camera(self, found: bool) -> None:
        self.has_camera = found
        if self.screen.showing("home"):
            self.home(self._home_line)

    def _photo(self, value: tuple) -> None:
        viewfinder, photo = value
        if viewfinder is self.viewfinder:
            self.viewfinder, self.photo = None, photo
            self.review()

    def _camera_failed(self, value: tuple) -> None:
        viewfinder, why = value
        if viewfinder is self.viewfinder:
            self.viewfinder = None
            self.screen.show("error", why)

    def _restore(self, value: tuple) -> None:
        """A photo that did not go out is the next question's again."""
        exchange, photo, footer = value
        if exchange is self.current and not self.viewfinder and not exchange.stopped.is_set():
            self.photo = photo
            if footer:
                self.review(footer)

    # Called by an exchange, one at a time.

    def send(self, text: str, photo: bytes | None = None) -> str:
        """Sends what was said to the conversation, or to a new one, and returns the turn."""
        if self.conversation and self.clock() - self.last_used > self.config.new_conversation_minutes * 60:
            self.forget()
        if self.conversation:
            try:
                return self.client.send(self.conversation, text, photo)
            except CedarError as e:
                if e.status != 404:
                    raise
                # It was deleted in the app meanwhile.
        conversation = self.client.create_conversation(private=True) if self.private else self.client.create_conversation()
        note = self.config.spoken_note
        turn = self.client.send(conversation, f"{text}\n\n{note}" if note else text, photo)
        self.conversation = conversation
        return turn


class Viewfinder(threading.Thread):
    """The camera's picture on the screen while a countdown runs, and the photo at its end."""

    def __init__(self, app: App):
        super().__init__(daemon=True)
        self.app = app
        self.cancelled = threading.Event()

    def cancel(self) -> None:
        self.cancelled.set()

    def run(self) -> None:
        app, camera, footer = self.app, self.app.camera, "Tap to cancel"
        turn = app.config.camera_rotation
        try:
            app.screen.show("camera", "Starting…", footer, unless=self.cancelled)
            camera.open()
            try:
                frame = camera.frame(None, CAMERA_START_SECONDS)
                # From the first picture on, so that there is this long to aim. The camera sets its
                # brightness and colors meanwhile.
                end = time.monotonic() + app.config.camera_countdown_seconds
                while (left := end - time.monotonic()) > 0 and not self.cancelled.is_set():
                    app.screen.show("camera", "", footer, picture=frame, turn=turn, badge=str(math.ceil(left)), unless=self.cancelled)
                    frame = camera.frame(frame, 2)
            finally:
                camera.close()
            if self.cancelled.is_set():
                return
            app.screen.flash(unless=self.cancelled)
            app._events.put(("photo", (self, upright(frame, turn))))
        except (CameraError, OSError) as e:
            log.warning("the camera: %s", e)
            app._events.put(("camera_failed", (self, str(e))))


class Exchange(threading.Thread):
    """One question and its answer."""

    def __init__(self, app: App, recording: bytes, before: Exchange | None, photo: bytes | None = None, woken: bool = False):
        super().__init__(daemon=True)
        self.app = app
        self.recording = recording
        self.before = before
        self.photo = photo               # goes with the message
        self.woken = woken               # the recording starts with the wake word
        self.phase = "thinking"          # or "asking" (for an OK) or "speaking"
        self.approval: str | None = None
        self.reason = ""                 # what the approval is about
        self.done = threading.Event()
        self.stopped = threading.Event()
        self._quiet = threading.Event()  # ends what is being said
        self._inbox: queue.Queue = queue.Queue()

    # Called by the main thread.

    def active(self) -> bool:
        return not self.done.is_set() and not self.stopped.is_set()

    def stop(self) -> None:
        """Ends the exchange: Cedar stops working on it, and nothing more is said or shown."""
        self.stopped.set()
        self._quiet.set()
        self._inbox.put(("stop", None))

    def hush(self) -> None:
        self._quiet.set()

    def answer(self, approval: str, recording: bytes) -> None:
        self._show("thinking")
        self._inbox.put(("answer", (approval, recording)))

    def settled(self) -> None:
        """The approval they answered no longer waits; another one may."""
        if self.approval:
            self._show("asking", self.reason, "Hold and say yes or no")
        else:
            self._show("thinking" if self.active() else "ready", "That is settled already.")

    # The thread itself.

    def run(self) -> None:
        self._show("thinking", "", "Tap to stop")
        if self.before:
            # Cedar refuses a message while it is still on the last one, also a stopped one.
            self.before.join()
            self.before = None
        try:
            self._run()
        except (CedarError, AudioError) as e:
            log.warning("%s", e)
            # A photo that did not go out is asked about again.
            keep = bool(self.photo)
            if keep:
                self.app._events.put(("restore", (self, self.photo, "")))
            self._show("error", str(e), "Photo kept · Hold to retry" if keep else "Hold to try again")
        except Exception:
            log.exception("the exchange failed")
            self._show("error", "The bridge failed. See its log.", "Hold to try again")
        finally:
            self.app.last_used = self.app.clock()
            self.done.set()

    def _show(self, state: str, body: str = "", footer: str = "") -> None:
        self.app.screen.show(state, body, footer, unless=self.stopped)

    def _run(self) -> None:
        client = self.app.client
        if self.stopped.is_set():
            return
        text = client.transcribe(self.recording)
        self.recording = b""
        if self.woken:
            text = after_wake(text, self.app.config.wake_word)
        if self.stopped.is_set():
            return
        if not text and self.photo:
            self.app._events.put(("restore", (self, self.photo, "Nothing heard · Hold to ask")))
            return
        if not text:
            self._show("ready", "I didn't hear anything.", "Hold the button while you speak")
            return
        shown = f"{text}\n\n+ your photo" if self.photo else text
        self._show("thinking", shown, "Tap to stop")
        try:
            turn = self.app.send(text, self.photo)
        except CedarError as e:
            if e.status and 400 <= e.status < 500:
                self.photo = None        # refused as it is: asking again would not help
            if e.status == 400 and "accepts images" in str(e):
                raise CedarError("Cedar's model can't see photos. Choose one that accepts images in the web chat's Settings.", 400) from None
            raise
        self.photo = None
        threading.Thread(target=self._follow, args=(turn,), daemon=True).start()
        end, data = self._wait(turn, shown)
        if self.stopped.is_set():
            return
        if end == "run.failed":
            raise CedarError(data.get("error") or "Cedar could not finish the answer")
        if end == "run.cancelled":
            self._show("ready", "Stopped.")
            return
        self._answer(data.get("final_text") or "")
        self._mark_seen()

    def _follow(self, turn: str) -> None:
        try:
            for event in self.app.client.events(turn):
                self._inbox.put(("event", event))
        except Exception as e:
            self._inbox.put(("lost", e))

    def _wait(self, turn: str, text: str) -> tuple[str, dict]:
        """Follows the turn to its end, asking for an OK where Cedar needs one."""
        client = self.app.client
        give_up = None
        while True:
            try:
                kind, value = self._inbox.get(timeout=None if give_up is None else max(0, give_up - time.monotonic()))
            except queue.Empty:
                return "run.cancelled", {}
            if kind == "stop":
                give_up = time.monotonic() + STOP_SECONDS
                try:
                    client.cancel(turn)
                except CedarError as e:
                    # 409: it was over already, and its last event is on its way.
                    log.info("stopping: %s", e)
            elif kind == "lost":
                raise value if isinstance(value, CedarError) else CedarError(f"Lost the connection to Cedar: {value}")
            elif kind == "event":
                name, data = value
                if name in TERMINAL:
                    return name, data
                if self.stopped.is_set():
                    continue
                if name == "tool.call" and not self.approval:
                    self._show("thinking", f"{text}\n\n{doing(data.get('name', ''))}…", "Tap to stop")
                elif name == "approval.required":
                    self._ask(data)
                elif name == "approval.resolved" and data.get("id") == self.approval:
                    # Answered here, on the phone or by nobody in time.
                    self.approval, self.phase = None, "thinking"
                    self._show("thinking", text, "Tap to stop")
            elif kind == "answer" and not self.stopped.is_set():
                self._decide(turn, *value)

    def _ask(self, data: dict) -> None:
        self.reason = data.get("reason") or doing(data.get("tool", "")) + "."
        self.approval, self.phase = data["id"], "asking"
        footer, before = "Hold and say yes or no", "I need your OK. "
        self._show("asking", self.reason, footer)
        # Follows the voice, so that all of what they agree to was on the screen.
        self._say(f"{before}{self.reason}\nYes or no?", lambda at: self.app.screen.show(
            "asking", self.reason, footer, at=max(0.0, min(1.0, (at - len(before)) / len(self.reason))), unless=self._quiet))

    def _decide(self, turn: str, approval: str, recording: bytes) -> None:
        if approval != self.approval:
            return  # settled elsewhere while they spoke; this was no answer to the next one
        try:
            decision = yes_or_no(self.app.client.transcribe(recording))
        except CedarError as e:
            log.warning("writing the yes or no down: %s", e)
            decision = None
        if self.stopped.is_set():
            return
        if decision is None:
            self._show("asking", self.reason, "Hold and say yes or no")
            self._say("Sorry, was that a yes or a no?")
            return
        try:
            self.app.client.decide(turn, approval, "allow" if decision else "deny")
        except CedarError as e:
            if e.status != 409:
                raise
            # 409: it no longer waits, and says so with an event.

    def _answer(self, markdown: str) -> None:
        words = spoken(markdown) or "The answer is in the Cedar app."
        self.phase = "speaking"
        self._show("speaking", words, "Tap to stop")
        said = self._say(words, lambda at: self.app.screen.show(
            "speaking", words, "Tap to stop", at=at / len(words), unless=self._quiet))
        if said:
            # Where the voice ended.
            footer = "Triple tap: end and delete" if self.app.private else "Triple tap: new conversation"
            self.app.screen.show("ready", words, footer, at=1.0, unless=self.stopped)
        elif self.app.private and self.app.silent:
            self._show("ready", words, "Not read aloud off the record")
        else:
            self._show("ready", words, "Couldn't read it aloud")

    def _say(self, text: str, follow: Callable[[float], None] | None = None) -> bool:
        """Reads `text` aloud until its end, `hush` or `stop`. The next piece is made while one plays.
        `follow` is told which character the voice is at.
        Without a voice the words are still on the screen, so that is no reason to give up."""
        self._quiet.clear()
        if self.app.private and self.app.silent:
            return False
        client, audio, voice = self.app.client, self.app.audio, self.app.config.voice
        spans = pieces(text)
        ahead = ThreadPoolExecutor(1)
        try:
            piece, coming = 0, ahead.submit(client.speak, text, 0, voice)
            while coming and not self._silent():
                wav, count = coming.result()
                # A server that cuts differently: as if its pieces were equally long.
                start, end = spans[piece] if count == len(spans) else (len(text) * piece / count, len(text) * (piece + 1) / count)
                progress = follow and (lambda part, start=start, end=end: follow(start + part * (end - start)))
                piece += 1
                coming = ahead.submit(client.speak, text, piece, voice) if piece < count and not self._silent() else None
                if not self._silent():
                    audio.play(wav, self._quiet, progress)
            return True
        except (CedarError, AudioError) as e:
            log.warning("reading aloud: %s", e)
            return False
        finally:
            ahead.shutdown(wait=False, cancel_futures=True)

    def _silent(self) -> bool:
        return self._quiet.is_set() or self.stopped.is_set()

    def _mark_seen(self) -> None:
        try:
            self.app.client.seen(self.app.conversation)
        except CedarError as e:
            log.info("marking the answer as seen: %s", e)
