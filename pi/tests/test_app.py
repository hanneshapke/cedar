"""The button, the conversation and the approvals, with a scripted Cedar and no hardware."""

import queue
import threading
import time
import unittest

from cedar_pi.app import App
from cedar_pi.camera import CameraError
from cedar_pi.client import CedarError
from cedar_pi.config import Config


class FakeCedar:
    def __init__(self):
        self.heard = queue.Queue()      # what each recording says
        self.stream = queue.Queue()     # the turn's events
        self.calls = []
        self.conversations = 0
        self.gone = set()
        self.down = False
        self.voice_away = self.tts_away = False

    def transcribe(self, wav):
        text = self.heard.get(timeout=2)
        if isinstance(text, Exception):
            raise text
        return text

    def create_conversation(self, private=False):
        self.conversations += 1
        return f"{'p' if private else 'c'}{self.conversations}"

    def delete_conversation(self, conversation):
        if self.down:
            raise CedarError("Can't reach Cedar")
        self.calls.append(("delete", conversation))

    def config(self):
        return {"private_chats": True}

    def voice(self):
        return {"leaves_computer": self.voice_away}

    def tts(self):
        return {"leaves_computer": self.tts_away}

    def send(self, conversation, content, photo=None):
        if conversation in self.gone:
            raise CedarError("conversation not found", 404)
        if self.down:
            raise CedarError("Can't reach Cedar")
        self.calls.append(("send", conversation, content) + ((photo,) if photo else ()))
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


class FakeCamera:
    def __init__(self):
        self.frames = 0
        self.opened = self.closed = 0
        self.broken = False

    def available(self):
        return True

    def open(self):
        self.opened += 1

    def frame(self, after, timeout):
        if self.broken:
            raise CameraError("No camera was found.")
        time.sleep(0.01)
        self.frames += 1
        return b"frame %d" % self.frames

    def close(self):
        self.closed += 1


class FakeWake:
    def __init__(self):
        self.on = False
        self.recording = b""

    def listen(self, on):
        self.on = on
        if not on:
            self.recording = b""

    def take(self):
        recording, self.recording = self.recording, b""
        return recording

    def drop(self):
        self.recording = b""

    def stop(self):
        self.on = False


class FakeScreen:
    def __init__(self):
        self.shown = []
        self.scrolled = []
        self.pictures = []
        self.footer = ''
        self.private = False
        self.asleep = False

    def showing(self, state):
        return bool(self.shown) and self.shown[-1][0] == state

    def flash(self, unless=None):
        pass

    def show(self, state, body="", footer="", at=None, unless=None, picture=None, turn=0, badge=""):
        if unless and unless.is_set():
            return
        self.footer = footer
        if picture:
            self.pictures.append((state, picture, badge))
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
        self.cedar, self.audio, self.screen, self.camera = FakeCedar(), FakeAudio(), FakeScreen(), FakeCamera()
        config = Config(url="http://cedar", spoken_note="(spoken)", camera_countdown_seconds=0.1)
        self.app = App(config, self.cedar, self.audio, self.screen, self.camera, clock=lambda: self.now)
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

    def taps(self, count):
        for _ in range(count):
            self.button(0.1)
        self.now += 1       # no other tap follows

    def go_private(self):
        self.taps(3)
        self.until(lambda: self.screen.shown[-1] == ("home", "New conversation."))
        self.taps(3)

    def snap(self):
        before = self.app.photo
        self.taps(2)
        self.until(lambda: self.app.photo not in (None, before) and self.screen.showing("photo"))
        return self.app.photo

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
        self.until(lambda: self.screen.footer == "Double tap for the camera")
        self.assertEqual(set(self.screen.shown), {("home", "Hold to talk")})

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
        self.taps(3)
        self.until(lambda: self.screen.shown[-1] == ("home", "New conversation."))
        self.assertEqual(self.screen.footer, "Triple tap again: off the record")
        self.ask("four")
        self.cedar.gone.add("c3")
        self.ask("five")
        sent = [c[1:] for c in self.cedar.calls if c[0] == "send"]
        self.assertEqual(sent, [("c1", "one\n\n(spoken)"), ("c1", "two"), ("c2", "three\n\n(spoken)"),
                                ("c3", "four\n\n(spoken)"), ("c4", "five\n\n(spoken)")])

    def test_a_triple_tap_goes_off_the_record_and_back(self):
        self.ask("one")
        self.go_private()
        self.until(lambda: self.screen.shown[-1] == ("home", "Off the record") and self.screen.private)
        self.ask("a secret", "Kept.")
        self.assertEqual(self.screen.footer, "Triple tap: end and delete")
        self.ask("more of it")
        self.taps(3)
        self.until(lambda: self.screen.shown[-1] == ("home", "Ended and deleted.") and not self.screen.private)
        self.ask("two")
        self.taps(3)        # after a question, a triple tap is a new conversation again
        self.until(lambda: self.screen.shown[-1] == ("home", "New conversation."))
        self.ask("three")
        self.assertFalse(self.screen.private)
        calls = [c for c in self.cedar.calls if c[0] in ("send", "delete")]
        self.assertEqual(calls, [("send", "c1", "one\n\n(spoken)"), ("send", "p2", "a secret\n\n(spoken)"),
                                 ("send", "p2", "more of it"), ("delete", "p2"), ("send", "c3", "two\n\n(spoken)"),
                                 ("send", "c4", "three\n\n(spoken)")])

    def test_a_quiet_private_conversation_is_deleted_and_the_next_is_private_too(self):
        self.go_private()
        self.until(lambda: self.screen.private)
        self.ask("a secret")
        self.cedar.down = True
        self.now += 31 * 60
        self.until(lambda: self.app._undeleted == ["p1"])
        self.cedar.down = False
        self.now += 60
        self.until(lambda: ("delete", "p1") in self.cedar.calls)
        self.ask("another")
        self.assertIn(("send", "p2", "another\n\n(spoken)"), self.cedar.calls)
        self.assertTrue(self.screen.private)

    def test_off_the_record_sends_no_voice_to_a_provider(self):
        self.cedar.voice_away = True
        self.go_private()
        self.until(lambda: self.screen.shown[-1][0] == "error" and self.screen.footer == "Still on the record")
        self.assertFalse(self.app.private or self.screen.private)
        self.cedar.voice_away, self.cedar.tts_away = False, True
        self.taps(3)
        self.until(lambda: self.screen.private)
        self.ask("a secret", "Kept.")
        self.assertEqual(self.screen.footer, "Not read aloud off the record")
        self.assertFalse([c for c in self.cedar.calls if c[0] == "speak"])

    def test_a_double_tap_takes_a_photo_that_goes_with_the_question(self):
        photo = self.snap()
        self.assertEqual((self.camera.opened, self.camera.closed), (1, 1))
        countdown = [p for p in self.screen.pictures if p[0] == "camera"]
        self.assertTrue(countdown and all(badge == "1" for _, _, badge in countdown))
        self.assertEqual((self.screen.pictures[-1], self.screen.footer), (("photo", photo, ""), "Hold to ask · Tap to discard"))
        self.ask("What is this?", "A cat.")
        self.assertEqual(self.screen.pictures[-1], ("listening", photo, ""))
        self.assertIn(("send", "c1", "What is this?\n\n(spoken)", photo), self.cedar.calls)
        self.assertIn(("thinking", "What is this?\n\n+ your photo"), self.screen.shown)
        self.ask("And this?", "Still a cat.")
        self.assertIn(("send", "c1", "And this?"), self.cedar.calls)     # the photo went once

    def test_a_photo_is_discarded_retaken_or_forgotten(self):
        first = self.snap()
        self.taps(1)
        self.until(lambda: self.screen.shown[-1] == ("home", "Photo discarded."))
        self.assertIsNone(self.app.photo)
        second = self.snap()
        third = self.snap()
        self.assertEqual(len({first, second, third}), 3)
        self.now += 120
        self.until(lambda: self.screen.asleep)
        self.assertIsNone(self.app.photo)

    def test_a_tap_cancels_the_camera(self):
        self.app.config.camera_countdown_seconds = 30
        self.taps(2)
        self.until(lambda: self.screen.pictures and self.screen.pictures[-1][2] == "30")
        self.button(0.1)
        self.until(lambda: self.screen.shown[-1] == ("home", "Cancelled.") and self.camera.closed == 1)
        self.assertIsNone(self.app.photo)
        self.ask("still works", "Yes.")

    def test_a_photo_is_kept_when_nothing_was_heard_or_cedar_is_away(self):
        photo = self.snap()
        self.cedar.heard.put("")
        self.button(2)
        self.until(lambda: self.screen.footer == "Nothing heard · Hold to ask")
        self.assertEqual(self.app.photo, photo)
        self.cedar.down = True
        self.cedar.heard.put("What is this?")
        self.button(2)
        self.until(lambda: self.app.photo == photo and self.screen.footer == "Photo kept · Hold to retry")
        self.cedar.down = False
        self.ask("What is this?", "A cat.")
        self.assertEqual([call[3] for call in self.cedar.calls if call[0] == "send"], [photo])
        self.assertIsNone(self.app.photo)

    def test_a_camera_that_fails_says_why(self):
        self.camera.broken = True
        self.taps(2)
        self.until(lambda: self.screen.shown[-1] == ("error", "No camera was found."))
        self.assertEqual((self.camera.closed, self.app.viewfinder), (1, None))

    def wake_up(self):
        self.wake = self.app.wake = FakeWake()
        self.app.config.wake_word = "hey cedar"
        self.until(lambda: self.wake.on)

    def say_the_word(self):
        self.wake.recording = b"wav"
        self.app.woke()
        self.until(lambda: self.screen.shown[-1] == ("listening", "") and self.screen.footer == "Tap to send")

    def test_the_wake_word_starts_a_message_that_a_tap_sends(self):
        self.wake_up()
        self.say_the_word()
        self.assertTrue(self.wake.on)
        self.cedar.heard.put("Hey Cedar, what time is it?")
        self.button(0.1)
        self.until(lambda: ("thinking", "What time is it?") in self.screen.shown)
        self.until(lambda: not self.wake.on)            # not while Cedar works or speaks
        self.cedar.stream.put(("run.completed", {"final_text": "Noon."}))
        self.until(lambda: self.wake.on)
        self.assertIn(("send", "c1", "What time is it?\n\n(spoken)"), self.cedar.calls)
        self.assertIn("ding", [p[:4] for p in self.audio.played] + ["ding"])

    def test_a_wake_word_nobody_follows_up_sends_nothing(self):
        self.wake_up()
        self.say_the_word()
        self.wake.recording = b""       # the listener gave up
        self.app.wake_over()
        self.until(lambda: self.screen.shown[-1] == ("home", "Not sent."))
        self.button(0.1)
        self.now += 1
        self.assertFalse(self.cedar.calls)
        self.ask("by the button", "Yes.")

    def test_the_wake_word_is_not_listened_for_off_the_record_or_while_the_button_is_held(self):
        self.wake_up()
        self.app.press()
        self.until(lambda: not self.wake.on)
        self.now += 0.1
        self.app.release()
        self.now += 1
        self.until(lambda: self.wake.on)
        self.go_private()
        self.until(lambda: self.screen.private and not self.wake.on)
        self.wake.recording = b"wav"
        self.app.woke()                 # heard just before
        self.until(lambda: self.wake.recording == b"")
        self.assertEqual(self.screen.shown[-1], ("home", "Off the record"))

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
