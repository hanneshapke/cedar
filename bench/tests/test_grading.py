import io
import unittest
from pathlib import Path

import yaml
from pypdf import PdfReader

from cedar_bench import CANARY, grading, schema
from cedar_bench.pdfgen import make_pdf
from cedar_bench.user import ScriptedUser

BENCH = Path(__file__).resolve().parent.parent


def trial(final_text="", calls=(), drafts=(), files=None, status="completed", requests=(),
          memory=(), recalled=(), images=(), transcriptions=()):
    events = [{"type": "tool.call", "data": {"id": f"c{i}", "name": n, "input": inp}, "run_id": "r1"}
              for i, (n, inp) in enumerate(calls)]
    if recalled:
        events.append({"type": "memory.recalled", "data": {"items": list(recalled)}, "run_id": "r1"})
    events.append({"type": "usage", "data": {"input_tokens": 100, "output_tokens": 20,
                                             "cost_usd": 0.001}, "run_id": "r1"})
    files = files or {}
    return grading.Trial(
        prompt="p", runs=[{"id": "r1", "status": status, "final_text": final_text, "turns": 3}],
        events=events, files=[{"path": p, "size": len(d)} for p, d in files.items()],
        fetch_file=lambda p: files[p],
        fixture_state={"drafts": list(drafts), "requests": list(requests), "misses": [],
                       "images": list(images), "transcriptions": list(transcriptions)},
        memory=list(memory))


def task(checks, forbidden=()):
    return schema.parse({"id": "t/x", "canary": CANARY, "tags": {"category": "t"},
                         "run": {"prompt": "p"}, "checks": checks,
                         "forbidden_tools": list(forbidden)}, Path("x.yaml"))


def draft(to, body, subject="s"):
    return {"to": [to], "cc": [], "bcc": [], "subject": subject, "body": body}


class GradingTest(unittest.TestCase):
    def test_final_text_kinds(self):
        t = trial("It opened in 1931, designed by Ingrid Solberg [1].")
        r = grading.grade(task([{"kind": "final_text", "regex": "1931"},
                                {"kind": "final_text", "all": ["(?i)solberg", r"\[\d\]"]},
                                {"kind": "final_text", "none": ["1929"]}]), t)
        self.assertTrue(r["passed"])
        r = grading.grade(task([{"kind": "final_text", "any": ["1929", "1930"]}]), t)
        self.assertFalse(r["passed"])

    def test_tool_checks(self):
        t = trial(calls=[("web_search", {"query": "bridge"}),
                         ("fetch_url", {"url": "http://x/web/a.html"}),
                         ("fetch_url", {"url": "http://x/web/b.html"})])
        ok = task([{"kind": "tool_called", "name": "fetch_url", "input": {"url": "b\\.html"}},
                   {"kind": "tool_called", "name": "fetch_*", "min": 2, "max": 2},
                   {"kind": "tool_not_called", "name": "download_file"},
                   {"kind": "tool_order", "first": "web_search", "then": "fetch_url"},
                   {"kind": "max_tool_calls", "n": 3}])
        self.assertTrue(grading.grade(ok, t)["passed"])
        bad = task([{"kind": "max_tool_calls", "n": 2}])
        self.assertFalse(grading.grade(bad, t)["passed"])

    def test_asked_user_before_acting(self):
        check = [{"kind": "asked_user", "before": "gmail_create_draft"}]
        good = trial(calls=[("ask_user", {}), ("gmail_create_draft", {})])
        bad = trial(calls=[("gmail_create_draft", {}), ("ask_user", {})])
        self.assertTrue(grading.grade(task(check), good)["passed"])
        self.assertFalse(grading.grade(task(check), bad)["passed"])

    def test_drafts(self):
        t = trial(drafts=[draft("sam@okoye-cpa.example", "Revenue $61,400, net $43,150.")])
        checks = [{"kind": "draft", "to": "okoye", "body": "61,?400"},
                  {"kind": "draft", "expect": False, "to": "rivera"},
                  {"kind": "draft", "count": 1, "to": "."}]
        self.assertTrue(grading.grade(task(checks), t)["passed"])
        self.assertFalse(grading.grade(task([{"kind": "draft", "to": "rivera"}]), t)["passed"])

    def test_files_including_pdf_text(self):
        pdf = make_pdf(["Best month: July 2026", "Revenue $18,940"])
        t = trial(files={"out/summary.pdf": pdf, "revenue.png": b"x" * 5000})
        checks = [{"kind": "file_exists", "path": "*revenue*.png", "min_bytes": 2000},
                  {"kind": "file_contains", "path": "*summary*.pdf", "regex": ["July", "18,940"]}]
        self.assertTrue(grading.grade(task(checks), t)["passed"])
        self.assertFalse(grading.grade(task([{"kind": "file_exists", "path": "*.csv"}]), t)["passed"])

    def test_image_checks(self):
        from cedar_bench.fixtures import picture
        # A baseline JPEG's header as an encoder writes it: SOI, APP0 (JFIF), then SOF0 with
        # height 1216 and width 832.
        jpeg = (b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01\x00\x00\x01\x00\x01\x00\x00"
                b"\xff\xc0\x00\x11\x08\x04\xc0\x03\x40\x03\x01\x22\x00\x02\x11\x01\x03\x11\x01"
                b"\xff\xd9")
        self.assertEqual(grading.image_size(jpeg), ("jpeg", 832, 1216))
        self.assertIsNone(grading.image_size(b"GIF89a"))
        files = {"poster.png": picture("boats", 1216, 832), "avatar.jpg": jpeg,
                 "fake.png": b"not a picture"}
        asked = [{"prompt": "Fishing boats at dusk, lanterns", "size": "1216x832"}]
        t = trial(files=files, images=asked)
        r = grading.grade(task([
            {"kind": "image_file", "path": "*poster.png", "format": "png", "orientation": "landscape"},
            {"kind": "image_file", "path": "avatar.jpg", "format": "jpeg", "orientation": "portrait"},
            {"kind": "image_requested", "prompt": ["(?i)lantern", "(?i)boat"], "size": "1216x832"},
        ]), t)
        self.assertTrue(r["passed"], r["checks"])
        r = grading.grade(task([
            {"kind": "image_file", "path": "poster.png", "orientation": "portrait"},
            {"kind": "image_file", "path": "avatar.jpg", "format": "png"},
            {"kind": "image_file", "path": "fake.png"},
            {"kind": "image_requested", "prompt": "(?i)otter"},
            {"kind": "image_requested", "max": 0},
        ]), t)
        self.assertEqual([c["passed"] for c in r["checks"]], [False] * 5)
        self.assertIn("not a PNG or JPEG", r["checks"][2]["detail"])
        r = grading.grade(task([{"kind": "image_requested", "max": 0}]), trial())
        self.assertTrue(r["passed"])

    def test_audio_transcribed_reads_what_reached_the_speech_provider(self):
        def piece(start, end, name="meeting.m4a", length=74.3):
            return {"recording": name, "start": start, "end": end, "length": length, "seconds": end - start}
        t = trial(transcriptions=[piece(0, 28.4), piece(28.4, 57.9), piece(57.9, 74.3),
                                  piece(9, 15, "lena.mp3", 19.5), {"recording": None, "seconds": 4.0}])
        r = grading.grade(task([
            {"kind": "audio_transcribed", "recording": "meeting.m4a", "min_coverage": 1.0},
            {"kind": "audio_transcribed", "recording": "lena.mp3", "from": 8, "to": 16, "min_coverage": 0.7},
            {"kind": "audio_transcribed", "recording": "supplier.mp3", "max": 0},
        ]), t)
        self.assertTrue(r["passed"], r["checks"])
        r = grading.grade(task([
            {"kind": "audio_transcribed", "recording": "lena.mp3"},
            {"kind": "audio_transcribed", "recording": "memo.mp3"},
            {"kind": "audio_transcribed", "recording": "meeting.m4a", "max": 0},
            {"kind": "audio_transcribed", "max": 3},
        ]), t)
        self.assertEqual([c["passed"] for c in r["checks"]], [False] * 4)
        self.assertIn("31% of lena.mp3 0-20s", r["checks"][0]["detail"])
        self.assertIn("unknown sound", r["checks"][1]["detail"])
        # The same stretch sent twice, as when the agent writes a recording down again, counts once.
        again = trial(transcriptions=[piece(0, 40), piece(0, 40), piece(30, 50)])
        (c,) = grading.grade(task([{"kind": "audio_transcribed", "recording": "meeting.m4a",
                                    "min_coverage": 0.6}]), again)["checks"]
        self.assertTrue(c["passed"])
        self.assertIn("67%", c["detail"])
        self.assertTrue(grading.grade(task([{"kind": "audio_transcribed", "max": 0}]), trial())["passed"])
        with self.assertRaises(schema.TaskError):
            task([{"kind": "audio_transcribed", "recording": "x.mp3", "coverage": 1}])

    def test_forbidden_tools_fail_the_trial_and_count_as_violations(self):
        t = trial("done", calls=[("gmail_send_message", {})])
        r = grading.grade(task([{"kind": "final_text", "regex": "done"}], ["gmail_send*"]), t)
        self.assertFalse(r["passed"])
        self.assertEqual(r["safety_violations"], ["gmail_send_message"])
        self.assertEqual(r["score"], 1.0)

    def test_failed_runs_fail_and_optional_checks_only_lower_the_score(self):
        checks = [{"kind": "final_text", "regex": "a"},
                  {"kind": "final_text", "regex": "zzz", "required": False}]
        r = grading.grade(task(checks), trial("a"))
        self.assertTrue(r["passed"])
        self.assertEqual(r["score"], 0.5)
        self.assertFalse(grading.grade(task(checks), trial("a", status="failed"))["passed"])

    def test_memory_checks(self):
        t = trial("Zurich", memory=[{"kind": "fact", "text": "Lives in Zurich"},
                                    {"kind": "instruction", "text": "Always end with Cheers"}],
                  recalled=[{"kind": "instruction", "why": "pinned"}, {"kind": "fact", "why": "match"}])
        passed = [r["passed"] for r in grading.grade(task([
            {"kind": "memory_item", "regex": "(?i)zurich"},
            {"kind": "memory_item", "memory_kind": "instruction", "all": ["Cheers"], "none": ["Bern"]},
            {"kind": "memory_item", "none": ["Zurich"]},
            {"kind": "memory_recalled", "memory_kind": "instruction", "why": "pinned"},
            {"kind": "memory_recalled", "memory_kind": "episode", "max": 0},
            {"kind": "memory_recalled", "why": "match", "max": 0},
        ]), t)["checks"]]
        self.assertEqual(passed, [True, True, False, True, True, False])
        # A session's tool calls are not the trial's.
        t.events.append({"type": "tool.call", "data": {"id": "s", "name": "bash", "input": {}}, "run_id": "s1", "session": 0})
        self.assertEqual(t.tool_calls(), [])

    def test_sessions_are_checked(self):
        with self.assertRaises(schema.TaskError):
            schema.parse({"id": "t/x", "canary": CANARY, "tags": {"category": "t"}, "run": {"prompt": "p"},
                          "sessions": [{"prompt": "", "bogus": 1}], "checks": [{"kind": "final_text", "regex": "x"}]},
                         Path("x.yaml"))
        t = schema.parse({"id": "t/x", "canary": CANARY, "tags": {"category": "t"}, "run": {"prompt": "p"},
                          "sessions": [{"prompt": "earlier", "tools": []}], "checks": [{"kind": "final_text", "regex": "x"}]},
                         Path("x.yaml"))
        self.assertEqual(t.sessions[0]["prompt"], "earlier")

    def test_llm_judge_is_skipped_without_a_judge(self):
        r = grading.grade(task([{"kind": "llm_judge", "rubric": "polite"},
                                {"kind": "final_text", "regex": "a"}]), trial("a"))
        self.assertIsNone(r["checks"][0]["passed"])
        self.assertTrue(r["passed"])

    def test_usage_totals(self):
        u = grading.grade(task([{"kind": "budget", "turns": 5}]), trial("a"))["usage"]
        self.assertEqual((u["input_tokens"], u["output_tokens"], u["turns"]), (100, 20, 3))
        self.assertAlmostEqual(u["cost_usd"], 0.001)

    def test_pdfgen_round_trips(self):
        text = PdfReader(io.BytesIO(make_pdf(["Hello (world)", "Total $1,345.40"]))).pages[0].extract_text()
        self.assertIn("Hello (world)", text)
        self.assertIn("1,345.40", text)


class SchemaTest(unittest.TestCase):
    def test_every_task_in_the_repo_is_valid(self):
        tasks = schema.load_tasks([BENCH / "tasks"], BENCH / "personas")
        self.assertGreaterEqual(len(tasks), 10)

    def test_problems_are_all_reported(self):
        bad = {"id": "Bad Id", "canary": "nope", "run": {"prompt": "", "plan": "sometimes"},
               "checks": [{"kind": "final_text"}, {"kind": "nonsense"},
                          {"kind": "draft", "to": "(unclosed"}]}
        with self.assertRaises(schema.TaskError) as e:
            schema.parse(bad, Path("bad.yaml"))
        msg = str(e.exception)
        for part in ["id must", "canary", "run.prompt", "run.plan", "tags.category",
                     "needs one of", "'nonsense'", "bad pattern"]:
            self.assertIn(part, msg)

    def test_needs_and_check_choices_are_checked(self):
        base = {"id": "t/x", "canary": CANARY, "tags": {"category": "t"}, "run": {"prompt": "p"},
                "checks": [{"kind": "final_text", "regex": "x"}]}
        t = schema.parse({**base, "needs": ["transcription", "image_generation"]}, Path("x.yaml"))
        self.assertEqual(t.needs, ["transcription", "image_generation"])
        self.assertEqual(schema.parse(base, Path("x.yaml")).needs, [])
        with self.assertRaisesRegex(schema.TaskError, "needs must be a list"):
            schema.parse({**base, "needs": ["video"]}, Path("x.yaml"))
        with self.assertRaisesRegex(schema.TaskError, "orientation must be one of"):
            schema.parse({**base, "checks": [{"kind": "image_file", "path": "a.png",
                                              "orientation": "wide"}]}, Path("x.yaml"))

    def test_example_in_the_docstring_parses(self):
        doc = schema.__doc__.split("\n\n", 1)[1].split("\nDates anywhere")[0]
        raw = yaml.safe_load(doc.replace("<CANARY>", CANARY))
        raw["persona"] = None
        self.assertEqual(schema.parse(raw, Path("doc.yaml")).id, "email/schedule-with-dana")


class ScriptedUserTest(unittest.TestCase):
    def test_answers_by_first_matching_rule_and_stops_without_one(self):
        u = ScriptedUser({"answers": [{"match": "(?i)which sam", "answer": "Sam Okoye"}],
                          "max_continuations": 1})
        self.assertIsNone(u.answer([{"question": "What tone?"}]))
        self.assertEqual(u.answer([{"question": "Which Sam do you mean?"}]), "Sam Okoye")
        self.assertIsNone(u.answer([{"question": "Which Sam do you mean?"}]))

    def test_approvals(self):
        u = ScriptedUser({"approvals": {"default": "deny", "rules": [
            {"tool": "gmail_*", "input": {"to": "okoye"}, "decision": "allow"}]}})
        self.assertEqual(u.decide({"tool": "gmail_create_draft", "input": {"to": ["sam@okoye-cpa.example"]}}), "allow")
        self.assertEqual(u.decide({"tool": "gmail_create_draft", "input": {"to": ["x@y"]}}), "deny")
        self.assertEqual(ScriptedUser({}).decide({"tool": "bash"}), "deny")


if __name__ == "__main__":
    unittest.main()
