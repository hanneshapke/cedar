import json
import threading
import unittest
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from cedar_pi.client import CedarError, Client


class Server(BaseHTTPRequestHandler):
    seen: list = []

    def log_message(self, *args):
        pass

    def answer(self, status, body=b"", **headers):
        self.send_response(status)
        for name, value in headers.items():
            self.send_header(name.replace("_", "-"), value)
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        self.seen.append((self.path, self.headers.get("Authorization")))
        event = lambda seq, kind: f"id: {seq}\nevent: {kind}\ndata: {json.dumps({'seq': seq, 'type': kind, 'data': {'n': seq}})}\n\n".encode()
        if self.path.endswith("events?after=0"):
            self.answer(200, b": keep-alive\n\n" + event(1, "run.started") + event(2, "tool.call"))
        elif self.path.endswith("events?after=2"):
            self.answer(200, event(3, "run.completed"))
        elif self.path == "/api/voice":
            self.answer(302, Location="http://127.0.0.1:1/steal")
        else:
            self.answer(401)

    def do_POST(self):
        self.rfile.read(int(self.headers["Content-Length"]))
        if self.path == "/api/tts/speak":
            self.answer(200, b"RIFF", x_speech_pieces="3")
        else:
            self.answer(409, json.dumps({"error": {"code": "conflict", "message": "speech to text is not turned on"}}).encode())


class ClientTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), Server)
        threading.Thread(target=cls.server.serve_forever, daemon=True).start()
        cls.client = Client(f"http://127.0.0.1:{cls.server.server_port}/", "secret")

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.server.server_close()

    def test_events_go_on_after_a_dropped_connection(self):
        self.assertEqual(list(self.client.events("t1")),
                         [("run.started", {"n": 1}), ("tool.call", {"n": 2}), ("run.completed", {"n": 3})])
        self.assertIn(("/api/turns/t1/events?after=2", "Bearer secret"), Server.seen)

    def test_errors_are_for_the_person(self):
        with self.assertRaisesRegex(CedarError, "speech to text is not turned on") as e:
            self.client.transcribe(b"RIFF")
        self.assertEqual(e.exception.status, 409)
        with self.assertRaisesRegex(CedarError, "access token"):
            self.client.tts()

    def test_the_token_follows_no_redirect(self):
        with self.assertRaisesRegex(CedarError, "redirect to http://127.0.0.1:1/steal"):
            self.client.voice()

    def test_speech_comes_in_pieces(self):
        self.assertEqual(self.client.speak("Hello", 0), (b"RIFF", 3))


if __name__ == "__main__":
    unittest.main()
