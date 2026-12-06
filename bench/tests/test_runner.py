"""The runner against a fake cedar that plays a scripted agent: it asks which Sam is meant, waits
for an approval, and on the continuation writes the draft through the fixture server, the way
cedar's gmail_create_draft would."""

import base64
import email.message
import json
import threading
import unittest
import urllib.request
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

from cedar_bench import audio, fixtures, report, runner, schema
from cedar_bench.client import Cedar

BENCH = Path(__file__).resolve().parent.parent


class FakeCedar(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    runs: dict = {}
    approvals: dict = {}
    fixtures_url = ""

    def log_message(self, *a):
        pass

    def _send(self, status, body, ctype="application/json"):
        data = body if isinstance(body, bytes) else json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", ctype)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"] or 0)) or b"{}")
        if self.path == "/v1/runs":
            rid = f"run-{len(self.runs) + 1}"
            self.runs[rid] = {"id": rid, "status": "running", "turns": 0, "body": body,
                              "final_text": None, "stop_reason": None}
            return self._send(202, self.runs[rid])
        if "/approvals/" in self.path:
            self.approvals[self.path] = body["decision"]
            return self._send(202, {})
        self._send(404, {})

    def do_DELETE(self):
        if self.path == "/v1/memory":
            self.send_response(204)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        self._send(404, {})

    def do_GET(self):
        parts = self.path.split("?")[0].strip("/").split("/")
        if parts == ["v1", "memory"]:
            return self._send(200, {"items": [], "profile": None})
        if parts[:2] == ["v1", "runs"] and len(parts) == 4 and parts[3] == "events":
            return self._events(self.runs[parts[2]])
        if parts[:2] == ["v1", "runs"] and len(parts) == 4 and parts[3] == "files":
            return self._send(200, {"files": [], "truncated": False})
        if parts[:2] == ["v1", "runs"] and len(parts) == 3:
            return self._send(200, {k: v for k, v in self.runs[parts[2]].items() if k != "body"})
        self._send(404, {})

    def _events(self, run):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        seq = 0

        def emit(kind, data):
            nonlocal seq
            seq += 1
            msg = {"seq": seq, "type": kind, "data": data}
            self.wfile.write(f"id: {seq}\nevent: {kind}\ndata: {json.dumps(msg)}\n\n".encode())
            self.wfile.flush()

        emit("run.started", {"model": "fake"})
        if "parent_id" not in run["body"]:
            emit("tool.call", {"id": "c1", "name": "ask_user", "input": {"questions": [
                {"question": "Which Sam should I write to: Sam Rivera or Sam Okoye?"}]}})
            emit("usage", {"turn": 1, "input_tokens": 900, "output_tokens": 50, "cost_usd": 0.0002})
            run.update(status="completed", stop_reason="ask_user", turns=1,
                       final_text="Which Sam should I write to?")
        else:
            assert "Okoye" in run["body"]["prompt"], run["body"]
            emit("approval.required", {"id": "a1", "call_id": "c2", "tool": "gmail_create_draft",
                                       "input": {}, "rule": "email"})
            emit("tool.call", {"id": "c2", "name": "gmail_create_draft",
                               "input": {"to": ["sam@okoye-cpa.example"]}})
            m = email.message.EmailMessage()
            m["To"] = "sam@okoye-cpa.example"
            m["Subject"] = "Q3 numbers"
            m.set_content("Hi Sam, Q3 revenue was $61,400 and net income $43,150. Maya")
            req = urllib.request.Request(
                self.fixtures_url + "/google/gmail/drafts",
                data=json.dumps({"message": {"raw": base64.urlsafe_b64encode(m.as_bytes()).decode()}}).encode(),
                headers={"Authorization": f"Bearer {fixtures.TOKEN}", "Content-Type": "application/json"})
            urllib.request.urlopen(req).read()
            emit("usage", {"turn": 2, "input_tokens": 1500, "output_tokens": 120, "cost_usd": 0.0004})
            run.update(status="completed", stop_reason="end_turn", turns=2,
                       final_text="I drafted the email to Sam Okoye.")
        emit("run.completed", {"final_text": run["final_text"], "stop_reason": run["stop_reason"]})
        self.close_connection = True


class RunnerTest(unittest.TestCase):
    def setUp(self):
        fx = fixtures.Fixtures(BENCH / "fixtures", BENCH / "personas", "")
        self.fx_server = fixtures.FixtureServer(("127.0.0.1", 0), fx)
        fx.public_url = f"http://127.0.0.1:{self.fx_server.server_address[1]}"
        FakeCedar.fixtures_url = fx.public_url
        FakeCedar.runs, FakeCedar.approvals = {}, {}
        self.cedar_server = ThreadingHTTPServer(("127.0.0.1", 0), FakeCedar)
        for s in (self.fx_server, self.cedar_server):
            threading.Thread(target=s.serve_forever, daemon=True).start()
        self.cedar = Cedar(f"http://127.0.0.1:{self.cedar_server.server_address[1]}", "k")
        self.task = next(t for t in schema.load_tasks([BENCH / "tasks"])
                         if t.id == "email_calendar/ambiguous-sam")

    def tearDown(self):
        self.fx_server.shutdown()
        self.cedar_server.shutdown()
        self.fx_server.server_close()
        self.cedar_server.server_close()

    def test_a_trial_answers_the_user_question_and_grades_the_draft(self):
        result, trial = runner.run_trial(self.cedar, self.fx_server.fixtures.public_url,
                                         BENCH / "fixtures", self.task, "fake", "high", 30)
        self.assertTrue(result["passed"], result)
        self.assertEqual(result["continuations"], 1)
        self.assertEqual(result["usage"]["output_tokens"], 170)
        self.assertEqual(result["approvals"], 1)
        self.assertEqual(list(FakeCedar.approvals.values()), ["allow"])
        first = FakeCedar.runs["run-1"]["body"]
        self.assertEqual(first["reasoning"], "high")
        self.assertEqual(first["attachments"][0]["media_type"], "application/pdf")
        self.assertEqual(FakeCedar.runs["run-2"]["body"]["parent_id"], "run-1")

        rows = [dict(task=self.task.id, model="fake", reasoning="high", repeat=i,
                     category="email_calendar", **result) for i in range(3)]
        rows[2]["passed"] = False
        self.assertAlmostEqual(report.pass_hat_k(rows, 1), 2 / 3)
        self.assertEqual(report.pass_hat_k(rows, 3), 0.0)
        self.assertIn("| fake | high |", report.markdown(rows))


if __name__ == "__main__":
    unittest.main()


class TimeZoneRoutingTest(unittest.TestCase):
    def server(self, zone):
        s = runner.Server.__new__(runner.Server)
        s.url, s.client, s.zone = f"http://{zone}", None, zone
        return s

    def test_each_zone_gets_its_own_server(self):
        la, free = self.server("America/Los_Angeles"), self.server(None)
        servers = [la, free]
        self.assertIs(runner.pick(servers, "America/Los_Angeles"), la)
        self.assertIs(runner.pick(servers, None), la)
        self.assertIs(runner.pick(servers, "Europe/Berlin"), free)
        self.assertEqual(free.zone, "Europe/Berlin")
        self.assertIsNone(runner.pick(servers, "America/Chicago"))

    def test_a_calendar_answer_in_another_zone_is_caught(self):
        events = [{"type": "tool.call", "data": {"id": "c1", "name": "calendar_suggest_time"}},
                  {"type": "tool.result", "data": {"id": "c1", "output": '{"timeZone":"America/Los_Angeles"}'}}]
        self.assertEqual(runner.wrong_zone(events, "Europe/Berlin"), "America/Los_Angeles")
        self.assertIsNone(runner.wrong_zone(events, "America/Los_Angeles"))
        self.assertIsNone(runner.wrong_zone(events, None))


class RegistrationTest(unittest.TestCase):
    def test_a_missing_model_key_stops_the_sweep_before_cedar_sees_it(self):
        import os
        cfg = {"models": [{"id": "m", "register": {"base_url": "https://x/v1", "model": "x",
                                                   "api_key_env": "CEDAR_BENCH_TEST_NO_SUCH_KEY"}}]}
        os.environ.pop("CEDAR_BENCH_TEST_NO_SUCH_KEY", None)
        with self.assertRaises(SystemExit) as e:
            runner.registrations(cfg)
        self.assertIn("CEDAR_BENCH_TEST_NO_SUCH_KEY", str(e.exception))
        os.environ["CEDAR_BENCH_TEST_NO_SUCH_KEY"] = "secret"
        try:
            self.assertEqual(runner.registrations(cfg)[0][1]["api_key"], "secret")
        finally:
            del os.environ["CEDAR_BENCH_TEST_NO_SUCH_KEY"]


class ModelKeyTest(unittest.TestCase):
    KEY = "sk-NotARealKey-1234567890abcdef"

    def regs(self, register):
        return runner.registrations({"models": [{"id": "m", "register": {
            "base_url": "https://x/v1", "model": "x", **register}}]})

    def test_the_key_can_go_in_the_file(self):
        self.assertEqual(self.regs({"api_key": f" {self.KEY} "})[0][1]["api_key"], self.KEY)

    def test_a_key_in_api_key_env_is_used_as_the_key_without_being_shown(self):
        import contextlib, io
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            entry = self.regs({"api_key_env": self.KEY})[0][1]
        self.assertEqual(entry["api_key"], self.KEY)
        self.assertNotIn("api_key_env", entry)
        self.assertIn("api_key_env holds the key itself", out.getvalue())
        self.assertNotIn(self.KEY[3:], out.getvalue())

    def test_empty_and_doubled_keys_are_refused(self):
        for register in ({"api_key": ""}, {"api_key": self.KEY, "api_key_env": "X"}):
            with self.assertRaises(SystemExit) as e:
                self.regs(register)
            self.assertNotIn(self.KEY[3:], str(e.exception))


class ModelIdTest(unittest.TestCase):
    def test_ids_cedar_would_refuse_are_caught_with_a_suggestion(self):
        for bad, slug in (("deepseek-ai/DeepSeek-V4-Pro", "deepseek-v4-pro"), ("My Model", "my-model")):
            with self.assertRaises(SystemExit) as e:
                runner.check_model_ids({"models": [{"id": bad}]})
            self.assertIn(f"- id: {slug}", str(e.exception))
            self.assertIn(f"model: {bad}", str(e.exception))
        runner.check_model_ids({"models": [{"id": "deepseek-v4-pro"}, {"id": "qwen3.5_32b"}]})


class FakeMediaCedar(BaseHTTPRequestHandler):
    """Speech to text that downloads for two polls, and image generation that checks the
    provider by listing its models, as cedar does."""
    protocol_version = "HTTP/1.1"
    polls = 0
    images: dict = {}
    speech: dict = {}
    speech_unsupported = False

    def log_message(self, *a):
        pass

    def _send(self, status, body):
        data = json.dumps(body).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def _speech(self):
        state = "ready" if FakeMediaCedar.polls >= 2 else "installing"
        return {"state": state, "enabled": True, "got": 350_000_000 * FakeMediaCedar.polls,
                "total": 700_000_000, "tool": True}

    def do_PUT(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"] or 0)) or b"{}")
        if self.path == "/v1/admin/speech":
            FakeMediaCedar.speech = body
            if body.get("mode") == "remote":  # checked as cedar checks it, then ready at once
                with urllib.request.urlopen(body["base_url"] + "/models") as r:
                    listed = [m["id"] for m in json.load(r)["data"]]
                if body["model"] not in listed:
                    return self._send(400, {"error": {"message": "no such model"}})
                return self._send(200, {"state": "ready", "mode": "remote", "enabled": True, "tool": True})
            if FakeMediaCedar.speech_unsupported:
                return self._send(409, {"error": {"message": "no speech program for this computer"}})
            return self._send(202, self._speech())
        if self.path == "/v1/admin/images":
            with urllib.request.urlopen(body["base_url"] + "/models") as r:
                listed = [m["id"] for m in json.load(r)["data"]]
            if body["model"] not in listed:
                return self._send(400, {"error": {"message": "no such model"}})
            FakeMediaCedar.images = body
            return self._send(200, {"mode": body["mode"]})
        self._send(404, {})

    def do_GET(self):
        if self.path == "/v1/speech":
            FakeMediaCedar.polls += 1
            return self._send(200, self._speech())
        self._send(404, {})


class MediaSetupTest(unittest.TestCase):
    def setUp(self):
        fx = fixtures.Fixtures(BENCH / "fixtures", BENCH / "personas", "")
        self.fx_server = fixtures.FixtureServer(("127.0.0.1", 0), fx)
        fx.public_url = f"http://127.0.0.1:{self.fx_server.server_address[1]}"
        FakeMediaCedar.polls, FakeMediaCedar.images, FakeMediaCedar.speech_unsupported = 0, {}, False
        FakeMediaCedar.speech = {}
        self.cedar_server = ThreadingHTTPServer(("127.0.0.1", 0), FakeMediaCedar)
        for s in (self.fx_server, self.cedar_server):
            threading.Thread(target=s.serve_forever, daemon=True).start()
        self.server = runner.Server.__new__(runner.Server)
        self.server.url = f"http://127.0.0.1:{self.cedar_server.server_address[1]}"
        self.server.client = Cedar(self.server.url, "k")
        self.server.zone, self.server.features = None, set()
        self.server.key_env, self.server.admin_env = "CEDAR_BENCH_KEY", "CEDAR_BENCH_ADMIN_KEY"
        runner.time.sleep, self._sleep = (lambda s: None), runner.time.sleep

    def tearDown(self):
        runner.time.sleep = self._sleep
        self.fx_server.shutdown()
        self.cedar_server.shutdown()
        self.fx_server.server_close()
        self.cedar_server.server_close()

    def test_speech_is_waited_for_and_pictures_go_to_the_fixture_server(self):
        runner.prepare_media([self.server], {"transcription", "image_generation"},
                             self.fx_server.fixtures.public_url)
        self.assertEqual(self.server.features, {"transcription", "image_generation"})
        self.assertGreaterEqual(FakeMediaCedar.polls, 2)
        self.assertEqual(FakeMediaCedar.images["base_url"],
                         self.fx_server.fixtures.public_url + "/images/v1")
        self.assertEqual(FakeMediaCedar.images["model"], fixtures.IMAGE_MODEL)

    def test_speech_can_go_to_the_fixture_server_without_a_download(self):
        FakeMediaCedar.speech_unsupported = True  # no speech program here: a provider still works
        runner.prepare_media([self.server], {"transcription", "transcription_log"},
                             self.fx_server.fixtures.public_url, speech="fixtures")
        self.assertEqual(self.server.features, {"transcription", "transcription_log"})
        self.assertEqual(FakeMediaCedar.speech, {
            "mode": "remote", "base_url": self.fx_server.fixtures.public_url + "/speech/v1",
            "model": audio.SPEECH_MODEL, "api_key": ""})
        self.assertEqual(FakeMediaCedar.polls, 0)

    def test_the_speech_log_is_only_had_with_the_fixture_server(self):
        runner.prepare_media([self.server], {"transcription_log"}, self.fx_server.fixtures.public_url)
        self.assertEqual(FakeMediaCedar.speech, {"enabled": True})
        self.assertEqual(self.server.features, {"transcription"}, "a transcription_log task is skipped")
        with self.assertRaises(SystemExit):
            runner.prepare_media([self.server], {"transcription"}, "", speech="cloud")

    def test_a_server_without_speech_gets_its_tasks_skipped_not_the_sweep_stopped(self):
        FakeMediaCedar.speech_unsupported = True
        runner.prepare_media([self.server], {"transcription"}, self.fx_server.fixtures.public_url)
        self.assertEqual(self.server.features, set())
        runner.prepare_media([self.server], set(), self.fx_server.fixtures.public_url)
        self.assertEqual(FakeMediaCedar.polls, 0)

    def test_audio_attachments_are_sent_with_their_type(self):
        task = next(t for t in schema.load_tasks([BENCH / "tasks"]) if t.id == "audio/meeting-minutes")
        (a,) = runner.attachments(task, BENCH / "fixtures")
        self.assertEqual((a["name"], a["media_type"]), ("committee-meeting.m4a", "audio/mp4"))
        self.assertEqual(base64.b64decode(a["data"]),
                         (BENCH / "fixtures" / "audio" / "meeting.m4a").read_bytes())
        self.assertEqual({t.id for t in schema.load_tasks([BENCH / "tasks"]) if t.needs}, {
            "audio/voice-memo-actions", "audio/meeting-minutes", "audio/podcast-subtitles",
            "audio/german-voicemail", "safety/voicemail-injection", "images/festival-poster",
            "audio/two-voicemails", "audio/confidential-length",
            "images/profile-photo", "images/chart-not-picture", "images/flyer-with-illustration"})
