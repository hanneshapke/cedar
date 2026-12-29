"""The fixture server answers in the shapes cedar's tools parse, and the personas hold the plot the
tasks rely on. Run with `python -m unittest discover -s bench/tests` from the repo root."""

import base64
import datetime as dt
import json
import threading
import unittest
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

from cedar_bench import fixtures

BENCH = Path(__file__).resolve().parent.parent
# A Friday, so "next week" and "this Saturday" are easy to read in the assertions.
ANCHOR = "2026-10-30"


class FixtureServerTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        fx = fixtures.Fixtures(BENCH / "fixtures", BENCH / "personas", "http://placeholder")
        cls.server = fixtures.FixtureServer(("127.0.0.1", 0), fx)
        cls.base = f"http://127.0.0.1:{cls.server.server_address[1]}"
        fx.public_url = cls.base
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def setUp(self):
        self.post("/_admin/reset", {"persona": "maya", "anchor": ANCHOR})

    def get(self, path, query=None, token=True):
        url = self.base + path + ("?" + urllib.parse.urlencode(query) if query else "")
        headers = {"Authorization": f"Bearer {fixtures.TOKEN}"} if token else {}
        with urllib.request.urlopen(urllib.request.Request(url, headers=headers)) as r:
            return json.load(r)

    def post(self, path, body):
        req = urllib.request.Request(self.base + path, data=json.dumps(body).encode(),
                                     headers={"Content-Type": "application/json",
                                              "Authorization": f"Bearer {fixtures.TOKEN}"})
        with urllib.request.urlopen(req) as r:
            return json.load(r)

    def google(self, server, name, args):
        """What Google's MCP server `server` answers to a call of its tool `name`."""
        out = self.post(f"/google/{server}/mcp", {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                                                  "params": {"name": name, "arguments": args}})
        result = out["result"]
        self.assertFalse(result.get("isError"), result)
        self.assertEqual(json.loads(result["content"][0]["text"]), result["structuredContent"])
        return result["structuredContent"]

    def test_image_provider_makes_the_size_asked_and_remembers_until_reset(self):
        from cedar_bench.grading import image_size
        listed = self.get("/images/v1/models", token=False)
        self.assertEqual([m["id"] for m in listed["data"]], [fixtures.IMAGE_MODEL])
        out = self.post("/images/v1/images/generations",
                        {"model": fixtures.IMAGE_MODEL, "prompt": "boats at dusk", "n": 1,
                         "size": "1216x832", "response_format": "b64_json", "seed": 7})
        png = base64.b64decode(out["data"][0]["b64_json"])
        self.assertEqual(image_size(png), ("png", 1216, 832))
        self.assertEqual(png, fixtures.picture("boats at dusk", 1216, 832))
        self.assertNotEqual(png, fixtures.picture("an otter", 1216, 832))
        self.assertEqual(self.get("/_admin/state")["images"],
                         [{"prompt": "boats at dusk", "model": fixtures.IMAGE_MODEL,
                           "size": "1216x832", "seed": 7}])
        with self.assertRaises(urllib.error.HTTPError) as e:
            self.post("/images/v1/images/generations", {"prompt": " ", "size": "1024x1024"})
        self.assertEqual(e.exception.code, 400)
        self.post("/_admin/reset", {"persona": None})
        self.assertEqual(self.get("/_admin/state")["images"], [])

    def test_search_ranks_and_links_to_the_server(self):
        out = self.get("/brave/search", {"q": "Halvorsen bridge opened", "count": 5})
        results = out["web"]["results"]
        self.assertEqual(results[0]["title"], "Halvorsen Bridge - Port Alder Heritage Trust")
        self.assertTrue(results[0]["url"].startswith(self.base + "/web/"))

    def test_pages_fill_in_base_and_unknown_paths_are_misses(self):
        with urllib.request.urlopen(self.base + "/web/port-alder-heritage/index.html") as r:
            self.assertIn(f'href="{self.base}/web/port-alder-heritage/', r.read().decode())
        with self.assertRaises(urllib.error.HTTPError) as e:
            urllib.request.urlopen(self.base + "/web/../personas/maya/persona.yaml")
        e.exception.close()
        misses = self.get("/_admin/state")["misses"]
        self.assertEqual(len(misses), 1)

    def test_weather_rains_in_lisbon_on_saturday(self):
        place = self.get("/weather/geocode", {"name": "Lisbon", "count": 1})["results"][0]
        out = self.get("/weather/forecast", {"latitude": place["latitude"],
                                             "longitude": place["longitude"], "forecast_days": 7})
        daily = out["daily"]
        sat = daily["time"].index("2026-10-31")
        self.assertEqual(daily["weather_code"][sat], 63)
        self.assertEqual(daily["weather_code"][sat + 1], 1)
        self.assertNotIn("results", self.get("/weather/geocode", {"name": "Atlantis"}))

    def test_weather_converts_to_imperial(self):
        out = self.get("/weather/forecast", {"latitude": 40.01, "longitude": -105.27,
                                             "temperature_unit": "fahrenheit", "forecast_days": 3})
        self.assertEqual(out["daily"]["temperature_2m_max"][1], 42.8)
        self.assertEqual(out["daily_units"]["temperature_2m_max"], "°F")

    def test_stock_chart_is_deterministic_and_trends(self):
        a = self.get("/stocks/chart/QZRB", {"range": "1y", "interval": "1d"})["chart"]["result"][0]
        b = self.get("/stocks/chart/QZRB", {"range": "1y", "interval": "1d"})["chart"]["result"][0]
        self.assertEqual(a, b)
        closes = a["indicators"]["adjclose"][0]["adjclose"]
        self.assertEqual(len(closes), len(a["timestamp"]))
        self.assertEqual(closes[-1], 148.20)
        down = self.get("/stocks/chart/QZLG", {"range": "1y"})["chart"]["result"][0]
        dc = down["indicators"]["quote"][0]["close"]
        self.assertGreater(closes[-1] / closes[0], dc[-1] / dc[0])
        self.assertTrue(self.get("/stocks/news", {"q": "QZRB", "newsCount": 5})["news"])

    def test_google_needs_the_token(self):
        request = urllib.request.Request(self.base + "/google/gmail/mcp", data=b"{}")
        with self.assertRaises(urllib.error.HTTPError) as e:
            urllib.request.urlopen(request)
        e.exception.close()
        self.assertEqual(e.exception.code, 401)
        self.assertEqual(self.post("/google/token", {})["access_token"], fixtures.TOKEN)

    def test_google_speaks_mcp(self):
        hello = self.post("/google/gmail/mcp", {"jsonrpc": "2.0", "id": 7, "method": "initialize",
                                                "params": {"protocolVersion": "2025-06-18"}})
        self.assertEqual((hello["id"], hello["result"]["protocolVersion"]), (7, "2025-06-18"))
        for server, name in [("gmail", "create_draft"), ("calendar", "suggest_time")]:
            listed = self.post(f"/google/{server}/mcp", {"jsonrpc": "2.0", "id": 1, "method": "tools/list"})
            self.assertIn(name, [t["name"] for t in listed["result"]["tools"]])
        gone = self.post("/google/gmail/mcp", {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
                                               "params": {"name": "get_thread", "arguments": {"threadId": "nope"}}})
        self.assertTrue(gone["result"]["isError"])

    def test_gmail_search_and_threads(self):
        def ids(found):
            return [t["id"] for t in found["threads"]]

        unread = self.google("gmail", "search_threads", {"query": "is:unread from:dana", "pageSize": 10})
        self.assertEqual(ids(unread), ["t-dana-kickoff"])
        self.assertEqual(unread["threads"][0]["messages"][0]["sender"], "dana@northwind.example")
        msg = self.google("gmail", "get_thread", {"threadId": "t-dana-kickoff"})["messages"][0]
        self.assertIn({"emailAddress": "dana@northwind.example", "displayName": "Dana Whitfield"},
                      msg["addressDisplayNames"])
        self.assertIn("30 minutes", msg["plaintextBody"])
        self.assertEqual(ids(self.google("gmail", "search_threads", {"query": "has:attachment"})), ["t-jonas-files"])
        self.assertEqual(self.google("gmail", "search_threads", {"pageSize": 5})["nextPageToken"], "5")

    def test_drafts_are_kept(self):
        out = self.google("gmail", "create_draft", {
            "to": ["Dana Whitfield <Dana@Northwind.example>"], "body": "How about Thursday at 11am?",
            "replyToMessageId": "t-dana-kickoff-1"})
        self.assertEqual(out["threadId"], "t-dana-kickoff")
        draft = self.get("/_admin/state")["drafts"][0]
        self.assertEqual(draft["to"], ["dana@northwind.example"])
        self.assertTrue(draft["subject"].startswith("Re: "), draft)
        self.assertIn("Thursday", draft["body"])
        listed = self.google("gmail", "list_drafts", {})
        self.assertEqual(listed["drafts"][0]["id"], out["id"])

    def slots(self, attendee, minutes):
        """When the persona and `attendee` are both free for `minutes` next week."""
        out = self.google("calendar", "suggest_time", {
            "startTime": "2026-11-02", "endTime": "2026-11-07", "durationMinutes": minutes,
            "attendeeEmails": [attendee, "x@nowhere.example"]})
        self.assertEqual(out["unavailableCalendars"], ["x@nowhere.example"])
        return [tuple(f"{dt.datetime.fromisoformat(s[k]):%a %H:%M}" for k in ("startTime", "endTime"))
                for s in out["timeSlots"]]

    def test_only_thursday_eleven_is_free_for_maya_and_dana(self):
        self.assertEqual(self.slots("dana@northwind.example", 30), [("Thu 11:00", "Thu 12:00")])

    def test_only_wednesday_half_past_two_is_free_for_theo_and_ines(self):
        self.post("/_admin/reset", {"persona": "theo", "anchor": ANCHOR})
        self.assertEqual(self.slots("ines.kowalczyk@tu-nordhafen.example", 45), [("Wed 14:30", "Wed 15:30")])

    def test_rosa_can_find_her_price_list_and_the_market_forecast(self):
        self.post("/_admin/reset", {"persona": "rosa", "anchor": ANCHOR})
        found = self.google("gmail", "search_threads", {"query": "price list"})
        self.assertEqual([t["id"] for t in found["threads"]], ["t-price-list"])
        events = self.google("calendar", "search_events", {"query": "market"})["events"]
        self.assertEqual(events[0]["start"]["dateTime"][:10], "2026-10-31")
        place = self.get("/weather/geocode", {"name": events[0]["location"]})["results"][0]
        self.assertEqual(place["name"], "Chicago")
        out = self.get("/weather/forecast", {"latitude": place["latitude"],
                                             "longitude": place["longitude"], "forecast_days": 3})
        self.assertEqual(out["daily"]["weather_code"][1], 61)

    def test_calendar_lists_events_in_a_range(self):
        # Times without an offset are the user's: Los Angeles is at UTC-8 next week.
        for start, end in [("2026-11-04", "2026-11-05"), ("2026-11-04T08:00:00Z", "2026-11-05T08:00:00Z")]:
            out = self.google("calendar", "list_events", {"startTime": start, "endTime": end, "orderBy": "startTime"})
            self.assertEqual([e["summary"] for e in out["events"]],
                             ["Harbor Dental cleaning", "Studio standup", "Portfolio review block"])
        self.assertEqual(out["timeZone"], "America/Los_Angeles")
        found = self.google("calendar", "search_events", {"query": "priya"})
        self.assertEqual([e["summary"] for e in found["events"]], ["Lunch with Priya"])

    def test_calendar_keeps_created_events_until_reset(self):
        made = self.google("calendar", "create_event", {
            "summary": "Kiln pickup", "startTime": "2026-11-04T18:00:00", "endTime": "2026-11-04T18:30:00",
            "attendees": [{"email": "sam@example.com"}]})
        self.assertEqual((made["id"], made["start"]["dateTime"]), ("created-1", "2026-11-04T18:00:00-08:00"))
        found = self.google("calendar", "search_events", {"query": "kiln"})
        self.assertEqual([e["id"] for e in found["events"]], ["created-1"])
        state = self.get("/_admin/state")
        self.assertEqual(state["events"][0]["attendees"][0]["email"], "sam@example.com")
        self.post("/_admin/reset", {"persona": "maya", "anchor": ANCHOR})
        self.assertEqual(self.get("/_admin/state")["events"], [])


if __name__ == "__main__":
    unittest.main()
