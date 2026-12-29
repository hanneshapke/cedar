"""The button, the conversation and the approvals, with a scripted Cedar and no hardware."""

import queue
import threading
import time
import unittest

from cedar_pi.app import App
from cedar_pi.client import CedarError
from cedar_pi.config import Config


class FakeCedar:
    def __init__(self):
        self.heard = queue.Queue()      # what each recording says
        self.stream = queue.Queue()     # the turn's events
        self.calls = []
        self.conversations = 0
        self.gone = set()

    def transcribe(self, wav):
        text = self.heard.get(timeout=2)
        if isinstance(text, Exception):
            raise text
        return text

    def create_conversation(self):
        self.conversations += 1
        return f"c{self.conversations}"

    def send(self, conversation, content):
        if conversation in self.gone:
            raise CedarError("conversation not found", 404)
        self.calls.append(("send", conversation, content))
        return "t1"

    def events(self, turn):
        while True:
            event = self.stream.get()
            yield event
            if event[0] in ("run.completed", "run.failed", "run.cancelled"):
                return

    def speak(self, text, piece, voice=""):
        pieces = text.split("\n")
        self.calls.append(("speak", pieces[piece]))
        return pieces[piece].encode(), len(pieces)

    def cancel(self, turn):
        self.calls.append(("cancel", turn))
        self.stream.put(("run.cancelled", {}))

    def decide(self, turn, approval, decision):
        self.calls.append(("decide", approval, decision))
        self.stream.put(("approval.resolved", {"id": approval}))

    def seen(self, conversation):
        self.calls.append(("seen", conversation))


class FakeAudio:
    def __init__(self):
        self.played = []
        self.hold = False       # play until told to stop

    def start_recording(self):
        pass

    def drop_recording(self):
        pass

    def stop_recording(self):
        return b"wav"

    def play(self, wav, stop, progress=None):
        self.played.append(wav.decode())
        if progress:
            progress(0.5)
        if self.hold:
            stop.wait(2)


class FakeScreen:
    def __init__(self):
        self.shown = []
        self.scrolled = []
        self.asleep = False

    def show(self, state, body="", footer="", at=None, unless=None):
        if unless and unless.is_set():
            return
        if at is not None:
            self.scrolled.append((state, at))
        self.shown.append((state, body))

    def wake(self):
        pass

    def sleep(self):
        self.asleep = True


class AppTest(unittest.TestCase):
    def setUp(self):
        self.now = 1000.0
        self.cedar, self.audio, self.screen = FakeCedar(), FakeAudio(), FakeScreen()
        self.app = App(Config(url="http://cedar", spoken_note="(spoken)"), self.cedar, self.audio, self.screen, clock=lambda: self.now)
        self.thread = threading.Thread(target=self.app.run, daemon=True)
        self.thread.start()

    def tearDown(self):
        self.app.quit()
        self.thread.join(timeout=5)
        self.assertFalse(self.thread.is_alive())

    def button(self, seconds):
        self.app.press()
        self.now += seconds
        self.app.release()

    def until(self, test, what=""):
        end = time.monotonic() + 3
        while not test():
            self.assertLess(time.monotonic(), end, what or f"{self.cedar.calls} {self.screen.shown}")
            time.sleep(0.005)

    def called(self, *call):
        self.until(lambda: call in self.cedar.calls, f"{call} not in {self.cedar.calls}")

    def ask(self, text, answer="Done."):
        self.cedar.heard.put(text)
        self.button(2)
        sent = len(self.cedar.calls)
        if answer:
            self.cedar.stream.put(("run.completed", {"final_text": answer}))
            self.until(lambda: self.app.current and self.app.current.done.is_set() and len(self.cedar.calls) > sent)

    def test_it_starts_at_home(self):
        self.until(lambda: self.screen.shown == [("home", "Hold to talk")])

    def test_a_question_and_its_answer(self):
        self.ask("What's the time?", "# Time\nIt is **noon**.")
        self.assertEqual(self.cedar.calls[0], ("send", "c1", "What's the time?\n\n(spoken)"))
        self.assertEqual(self.audio.played, ["Time.", "It is noon."])
        self.assertEqual(self.cedar.calls[-1], ("seen", "c1"))
        self.assertEqual(self.screen.shown[-1], ("ready", "Time.\nIt is noon."))

    def test_the_screen_follows_the_voice(self):
        text = "One two three.\nFour five six."      # two pieces here, one for cedar: shared out equally
        self.ask("count", text)
        self.assertEqual(self.screen.scrolled, [("speaking", 0.25), ("speaking", 0.75), ("ready", 1.0)])

    def test_conversations(self):
        self.ask("one")
        self.ask("two")
        self.now += 31 * 60
        self.ask("three")
        self.button(0.1)
        self.button(0.1)
        self.until(lambda: self.screen.shown[-1] == ("home", "New conversation."))
        self.ask("four")
        self.cedar.gone.add("c3")
        self.ask("five")
        sent = [c[1:] for c in self.cedar.calls if c[0] == "send"]
        self.assertEqual(sent, [("c1", "one\n\n(spoken)"), ("c1", "two"), ("c2", "three\n\n(spoken)"),
                                ("c3", "four\n\n(spoken)"), ("c4", "five\n\n(spoken)")])

    def test_silence_is_not_sent(self):
        self.cedar.heard.put("")
        self.button(2)
        self.until(lambda: ("ready", "I didn't hear anything.") in self.screen.shown)
        self.assertEqual(self.cedar.calls, [])

    def test_a_tap_stops_the_answer_and_the_next_question_goes_through(self):
        self.ask("a long one", answer=None)
        self.called("send", "c1", "a long one\n\n(spoken)")
        self.button(0.1)
        self.cedar.heard.put("another")
        self.button(2)
        self.called("cancel", "t1")
        self.called("send", "c1", "another")
        self.cedar.stream.put(("run.completed", {"final_text": "Yes."}))
        self.called("speak", "Yes.")

    def test_talking_over_cedar_ends_what_it_says(self):
        self.audio.hold = True
        self.ask("tell me a story", answer=None)
        self.cedar.stream.put(("run.completed", {"final_text": "Once.\nUpon.\nA time."}))
        self.until(lambda: self.audio.played == ["Once."])
        self.audio.hold = False
        self.ask("shorter", "The end.")
        self.assertEqual(self.audio.played, ["Once.", "The end."])
        self.assertNotIn(("cancel", "t1"), self.cedar.calls)

    def approval(self):
        self.ask("mail Anna", answer=None)
        self.cedar.stream.put(("approval.required", {"id": "a1", "tool": "gmail_send", "reason": "Send mail in your Gmail to anna@example.com."}))
        self.until(lambda: "Yes or no?" in self.audio.played)

    def test_an_approval_needs_a_plain_yes(self):
        self.approval()
        self.assertIn(("asking", "Send mail in your Gmail to anna@example.com."), self.screen.shown)
        self.cedar.heard.put("Hm, let me think")
        self.button(1)
        self.until(lambda: self.audio.played[-1] == "Sorry, was that a yes or a no?")
        self.cedar.heard.put(CedarError("the speech program failed", 502))
        self.button(1)
        self.until(lambda: self.audio.played.count("Sorry, was that a yes or a no?") == 2)
        self.assertFalse([c for c in self.cedar.calls if c[0] == "decide"])
        self.cedar.heard.put("Yes.")
        self.button(1)
        self.called("decide", "a1", "allow")
        self.cedar.stream.put(("run.completed", {"final_text": "Sent."}))
        self.until(lambda: self.audio.played[-1] == "Sent.")

    def test_a_no_declines(self):
        self.approval()
        self.cedar.heard.put("No, don't.")
        self.button(1)
        self.called("decide", "a1", "deny")

    def test_a_yes_to_a_settled_approval_answers_no_other(self):
        self.approval()
        self.app.press()
        self.until(lambda: self.screen.shown[-1] == ("listening", "Say yes or no."))
        self.cedar.stream.put(("approval.resolved", {"id": "a1"}))
        self.cedar.stream.put(("approval.required", {"id": "a2", "reason": "Delete files."}))
        self.until(lambda: self.app.current.approval == "a2")
        self.cedar.heard.put("Yes.")
        self.now += 1
        self.app.release()
        self.until(lambda: self.screen.shown[-1] == ("asking", "Delete files.") and self.app._pressed_at is None)
        self.assertFalse([c for c in self.cedar.calls if c[0] == "decide"])

    def test_without_a_voice_the_answer_is_on_the_screen(self):
        def refuse(*_):
            raise CedarError("text to speech is not turned on", 409)
        self.cedar.speak = refuse
        self.ask("hello", "Hi there.")
        self.assertEqual(self.screen.shown[-1], ("ready", "Hi there."))

    def test_a_failure_is_shown_and_the_next_question_works(self):
        self.ask("hello", answer=None)
        self.cedar.stream.put(("run.failed", {"error": "the model is down"}))
        self.until(lambda: ("error", "the model is down") in self.screen.shown)
        self.ask("hello again", "Hi.")
        self.assertEqual(self.audio.played, ["Hi."])


if __name__ == "__main__":
    unittest.main()
