"""The part of cedar-chat's HTTP API the bridge uses, standard library only."""

from __future__ import annotations

import base64
import http.client
import json
import time
import urllib.error
import urllib.request
from typing import Any, Iterator

TERMINAL = ("run.completed", "run.failed", "run.cancelled")
# How long the server may be unreachable before an answer is given up.
RECONNECT_SECONDS = 120


class CedarError(Exception):
    """Something went wrong between here and Cedar; the text is for the person."""

    def __init__(self, message: str, status: int | None = None):
        super().__init__(message)
        self.status = status


class _NoRedirect(urllib.request.HTTPRedirectHandler):
    # urllib would send the access token along to wherever a redirect points.
    def redirect_request(self, *args, **kwargs):
        return None


class Client:
    def __init__(self, url: str, token: str = ""):
        self.url = url.rstrip("/")
        self.token = token
        self._opener = urllib.request.build_opener(_NoRedirect)

    def _open(self, method: str, path: str, body: Any = None, content_type: str = "application/json",
              timeout: float = 30) -> http.client.HTTPResponse:
        data = body if body is None or isinstance(body, bytes) else json.dumps(body).encode()
        request = urllib.request.Request(self.url + path, data=data, method=method)
        if data is not None:
            request.add_header("Content-Type", content_type)
        if self.token:
            request.add_header("Authorization", f"Bearer {self.token}")
        try:
            return self._opener.open(request, timeout=timeout)
        except urllib.error.HTTPError as e:
            raise CedarError(_message(e), e.code) from None
        except (OSError, http.client.HTTPException) as e:
            raise CedarError(f"Can't reach Cedar: {getattr(e, 'reason', None) or e}") from None

    def _bytes(self, *args, **kwargs) -> tuple[bytes, Any]:
        with self._open(*args, **kwargs) as response:
            try:
                return response.read(), response.headers
            except (OSError, http.client.HTTPException) as e:
                raise CedarError(f"Lost the connection to Cedar: {e}") from None

    def _json(self, *args, **kwargs) -> Any:
        data, _ = self._bytes(*args, **kwargs)
        try:
            return json.loads(data) if data else None
        except ValueError:
            raise CedarError("That address answers, but not as a cedar-chat server") from None

    # What the server can do

    def config(self) -> dict:
        return self._json("GET", "/api/config")

    def voice(self) -> dict:
        return self._json("GET", "/api/voice")

    def tts(self) -> dict:
        return self._json("GET", "/api/tts")

    # Speech

    def transcribe(self, wav: bytes) -> str:
        answer = self._json("POST", "/api/voice/transcribe", wav, content_type="audio/wav", timeout=180)
        return (answer.get("text") or "").strip()

    def speak(self, text: str, piece: int, voice: str = "") -> tuple[bytes, int]:
        """One piece of `text` as a WAV file, and how many pieces there are."""
        body = {"text": text, "piece": piece, **({"voice": voice} if voice else {})}
        data, headers = self._bytes("POST", "/api/tts/speak", body, timeout=180)
        return data, int(headers.get("x-speech-pieces") or 1)

    # Conversations

    def create_conversation(self, private: bool = False) -> str:
        """A private one is in no list, is not remembered, and is deleted when it is left."""
        return self._json("POST", "/api/conversations", {"private": True} if private else {})["id"]

    def delete_conversation(self, conversation: str) -> None:
        self._json("DELETE", f"/api/conversations/{conversation}")

    def send(self, conversation: str, content: str, photo: bytes | None = None) -> str:
        """Sends a message, with a JPEG photo if there is one; the answer is the id of the turn that answers it."""
        # Without a plan up front, which costs a model call before anything is said. Risky calls
        # still ask.
        body: dict = {"content": content, "plan": "off"}
        if photo:
            name = time.strftime("photo-%Y%m%d-%H%M%S.jpg")
            body["attachments"] = [{"name": name, "media_type": "image/jpeg", "data": base64.b64encode(photo).decode()}]
        return self._json("POST", f"/api/conversations/{conversation}/messages", body, timeout=120)["id"]

    def seen(self, conversation: str) -> None:
        self._json("POST", f"/api/conversations/{conversation}/seen", {})

    def cancel(self, turn: str) -> None:
        self._json("POST", f"/api/turns/{turn}/cancel", {})

    def decide(self, turn: str, approval: str, decision: str) -> None:
        self._json("POST", f"/api/turns/{turn}/approvals/{approval}", {"decision": decision})

    def events(self, turn: str) -> Iterator[tuple[str, dict]]:
        """The turn's events until it is over, across dropped connections (Wi-Fi drops)."""
        after = 0
        lost_at = None
        while True:
            try:
                # A quiet stream is opened again after the timeout, from where it was.
                with self._open("GET", f"/api/turns/{turn}/events?after={after}", timeout=60) as stream:
                    lost_at = None
                    for data in _sse(stream):
                        event = json.loads(data)
                        after = max(after, event.get("seq") or 0)
                        yield event["type"], event.get("data") or {}
                        if event["type"] in TERMINAL:
                            return
            except CedarError as e:
                if e.status is not None and e.status < 500:
                    raise
                lost_at = lost_at or time.monotonic()
                if time.monotonic() - lost_at > RECONNECT_SECONDS:
                    raise
            except (OSError, http.client.HTTPException):
                pass
            time.sleep(1)


def _sse(stream) -> Iterator[str]:
    data: list[str] = []
    for raw in stream:
        line = raw.decode("utf-8", "replace").rstrip("\r\n")
        if not line:
            if data:
                yield "\n".join(data)
            data = []
        elif line.startswith("data:"):
            data.append(line[5:].removeprefix(" "))


def _message(error: urllib.error.HTTPError) -> str:
    if error.code == 401:
        return "Cedar doesn't accept the access token"
    if error.code == 423:
        return "Cedar is locked. Unlock it in the app or the web chat first"
    if 300 <= error.code < 400:
        return f"The server sent a redirect to {error.headers.get('Location')}; use that address instead"
    try:
        return json.loads(error.read())["error"]["message"]
    except Exception:
        return f"Cedar answered with an error ({error.code})"
