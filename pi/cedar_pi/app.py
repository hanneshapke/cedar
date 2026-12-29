"""Hold the button, talk, let go: what was said goes to Cedar as a message, and the answer is read aloud.

The main thread takes what the button does, one press after another. Each question is an `Exchange`
on a thread of its own: write the recording down, send it, follow the answer, say it.
"""

from __future__ import annotations

import logging
import queue
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from typing import Callable

from .audio import AudioError
from .client import TERMINAL, CedarError
from .config import Config
from .words import pieces, spoken, yes_or_no

log = logging.getLogger("cedar_pi")

TAP_SECONDS = 0.35       # shorter than this is a tap, not talking
DOUBLE_TAP_SECONDS = 0.7
HOME_SECONDS = 60
STOP_SECONDS = 20        # how long a stopped answer gets to end

# What the screen says while a tool runs. A tool not listed is named by its own name.
DOING = {
    "web_search": "Searching the web", "fetch_url": "Reading a page", "weather_forecast": "Looking at the weather",
    "bash": "Working in the sandbox", "run_python": "Running a script", "write_file": "Writing a file",
    "generate_pdf": "Making a PDF", "generate_chart": "Drawing a chart", "generate_image": "Making a picture",
}


def doing(tool: str) -> str:
    return DOING.get(tool) or tool.replace("__", " ").replace("_", " ").capitalize()


class App:
    def __init__(self, config: Config, client, audio, screen, clock=time.monotonic):
        self.config = config
        self.client = client
        self.audio = audio
        self.screen = screen
        self.clock = clock
        self.conversation: str | None = None
        self.last_used = 0.0
        self.current: Exchange | None = None
        # A SimpleQueue, since a signal handler (`quit`) may put to it while the main thread waits on it.
        self._buttons: queue.SimpleQueue = queue.SimpleQueue()
        self._pressed_at: float | None = None
        self._recording = False
        self._tap = ""               # what a tap means, decided when the button goes down
        self._answers: str | None = None  # the approval that what is being said answers
        self._last_tap = float("-inf")

    # The board calls these from its own thread.

    def press(self) -> None:
        self._buttons.put(("press", self.clock()))

    def release(self) -> None:
        self._buttons.put(("release", self.clock()))

    def quit(self, *_) -> None:
        self._buttons.put(("quit", 0.0))

    def run(self) -> None:
        self.home()
        idle_since = self.clock()
        while True:
            try:
                what, at = self._buttons.get(timeout=1)
            except queue.Empty:
                busy = self._pressed_at is not None or (self.current and not self.current.done.is_set())
                if busy:
                    idle_since = self.clock()
                elif self.clock() - idle_since > (self.config.screen_off_seconds or HOME_SECONDS):
                    # A screen that stays on goes back to the logo instead.
                    (self.screen.sleep if self.config.screen_off_seconds else self.home)()
                continue
            idle_since = self.clock()
            if what == "quit":
                break
            try:
                (self._press if what == "press" else self._release)(at)
            except AudioError as e:
                self._recording = False
                self.screen.show("error", str(e))
        self.audio.drop_recording()
        if self.current:
            self.current.stop()
            self.current.join(timeout=5)

    def home(self, line: str = "Hold to talk") -> None:
        self.screen.show("home", line)

    def _press(self, at: float) -> None:
        self._pressed_at = at
        self._answers = None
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
        self.screen.show("listening", "Say yes or no." if self._answers else "", "Let go to send")

    def _release(self, at: float) -> None:
        if self._pressed_at is None:
            return
        held, self._pressed_at = at - self._pressed_at, None
        recorded, self._recording = self._recording, False
        if recorded and held >= TAP_SECONDS:
            recording = self.audio.stop_recording()
            if self._answers:
                if self.current.approval == self._answers:
                    self.current.answer(self._answers, recording)
                else:
                    # Answered on the phone meanwhile, or too late.
                    self.current.settled()
            else:
                self.current = Exchange(self, recording, self.current)
                self.current.start()
            return
        self.audio.drop_recording()
        if self._tap == "stop":
            if self.current.active():
                self.current.stop()
                self.home("Stopped.")
        elif self._tap == "nothing" and at - self._last_tap < DOUBLE_TAP_SECONDS:
            self.conversation = None
            self._last_tap = float("-inf")
            self.home("New conversation.")
        else:
            self._last_tap = at if self._tap == "nothing" else float("-inf")
            self.home()

    # Called by an exchange, one at a time.

    def send(self, text: str) -> str:
        """Sends what was said to the conversation, or to a new one, and returns the turn."""
        if self.conversation and self.clock() - self.last_used > self.config.new_conversation_minutes * 60:
            self.conversation = None
        if self.conversation:
            try:
                return self.client.send(self.conversation, text)
            except CedarError as e:
                if e.status != 404:
                    raise
                # It was deleted in the app meanwhile.
        conversation = self.client.create_conversation()
        note = self.config.spoken_note
        turn = self.client.send(conversation, f"{text}\n\n{note}" if note else text)
        self.conversation = conversation
        return turn


class Exchange(threading.Thread):
    """One question and its answer."""

    def __init__(self, app: App, recording: bytes, before: Exchange | None):
        super().__init__(daemon=True)
        self.app = app
        self.recording = recording
        self.before = before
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
            self._show("error", str(e), "Hold to try again")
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
        if self.stopped.is_set():
            return
        if not text:
            self._show("ready", "I didn't hear anything.", "Hold the button while you speak")
            return
        self._show("thinking", text, "Tap to stop")
        turn = self.app.send(text)
        threading.Thread(target=self._follow, args=(turn,), daemon=True).start()
        end, data = self._wait(turn, text)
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
            self.app.screen.show("ready", words, "Double tap: new conversation", at=1.0, unless=self.stopped)
        else:
            self._show("ready", words, "Couldn't read it aloud")

    def _say(self, text: str, follow: Callable[[float], None] | None = None) -> bool:
        """Reads `text` aloud until its end, `hush` or `stop`. The next piece is made while one plays.
        `follow` is told which character the voice is at.
        Without a voice the words are still on the screen, so that is no reason to give up."""
        self._quiet.clear()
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
