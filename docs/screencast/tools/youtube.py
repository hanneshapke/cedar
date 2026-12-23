"""The YouTube side of publish.py: the text of each video, signing in, and the upload.

Only the standard library, so nothing has to be installed. The titles and descriptions are in
youtube.json; the chapter times come from the take's timeline.
"""
import base64, hashlib, http.server, json, os, re, secrets, sys, time
import urllib.error, urllib.parse, urllib.request, webbrowser

HERE = os.path.dirname(os.path.abspath(__file__))
API = "https://www.googleapis.com"
AUTH = "https://accounts.google.com/o/oauth2/v2/auth"
TOKEN = "https://oauth2.googleapis.com/token"
SCOPE = "https://www.googleapis.com/auth/youtube.force-ssl"   # the one that also takes captions
CATEGORY = "28"                                               # Science & Technology
CHUNK = 8 * 1024 * 1024                                       # a multiple of 256 KiB
CONFIG = os.path.join(os.environ.get("XDG_CONFIG_HOME") or os.path.expanduser("~/.config"), "cedar-screencast")


class Problem(Exception):
    """Something the person running this has to know; shown without a traceback."""


# -- the texts -----------------------------------------------------------------------------------

def texts():
    return json.load(open(os.path.join(HERE, "youtube.json"), encoding="utf-8"))


def chapters(names, timeline):
    """[(seconds, name)]. The first is at 0:00 (the title card belongs to it), and one that would
    leave the one before it under ten seconds is left out: YouTube then shows no chapters at all."""
    out = []
    for s in timeline["scenes"]:
        if s["id"] not in names:
            continue
        at = int(s["start"]) if out else 0
        if not out or at - out[-1][0] >= 10:
            out.append((at, names[s["id"]]))
    if out and timeline["duration"] - out[-1][0] < 10:
        out.pop()
    return out


def video_text(lang, timeline):
    """The title, description and tags of the film in `lang`."""
    t = texts()[lang]
    lines = [f"{at // 60}:{at % 60:02d} {name}" for at, name in chapters(t["chapters"], timeline)]
    description = "\n\n".join([
        t["intro"], "\n".join([t["tour"]] + [f"• {p}" for p in t["points"]]),
        "\n".join([t["chapters_heading"]] + lines), *t["closing"], " ".join(f"#{x}" for x in t["tags"])])
    for what, text, most in (("title", t["title"], 100), ("description", description, 5000)):
        size = len(text.encode())
        if size > most or re.search("[<>]", text):
            raise Problem(f"youtube.json: the {lang} {what} is {size} bytes (at most {most}) and may not have < or >")
    return {"title": t["title"], "description": description, "tags": t["tags"], "language": t["language"], "name": t["heading"]}


def write_section(path, lang, text):
    """Replace the language's section of youtube.md, so the text there is that of the new film."""
    md = open(path, encoding="utf-8").read()
    section = f"## {text['name']}\n\nTitle:\n\n```\n{text['title']}\n```\n\nDescription:\n\n```\n{text['description']}\n```\n"
    new, n = re.subn(rf"^## {re.escape(text['name'])}\n.*?(?=^## |\Z)", lambda m: section + ("" if m.end() == len(md) else "\n"),
                     md, flags=re.S | re.M)
    if n != 1:
        raise Problem(f"{path} has no section \"## {text['name']}\"")
    open(path, "w", encoding="utf-8").write(new)


# -- HTTP ----------------------------------------------------------------------------------------

def reason(error):
    """What Google says went wrong, out of the body of an HTTPError."""
    body = error.read().decode("utf-8", "replace")
    try:
        e = json.loads(body)["error"]
        if isinstance(e, str):
            return f"{e}: {json.loads(body).get('error_description', '')}"
        kinds = ", ".join(x.get("reason", "") for x in e.get("errors", []))
        return f"{re.sub('<[^>]+>', '', e.get('message', ''))} ({kinds or error.code})"
    except (ValueError, KeyError, TypeError):
        return f"HTTP {error.code} {body[:200]}"


class YouTube:
    def __init__(self):
        self.token, self.until = None, 0
        self.token_file = os.path.join(CONFIG, "youtube-token.json")

    # Signing in: OAuth for an installed app (a browser, a page on this computer, PKCE).

    @staticmethod
    def client():
        path = os.environ.get("YOUTUBE_CLIENT_SECRETS") or os.path.join(CONFIG, "client_secret.json")
        if not os.path.exists(path):
            raise Problem(f"no YouTube credentials at {path}: create an OAuth client of the type \"Desktop app\" (README, "
                          "\"All languages at once\") and save its JSON there, or name it in YOUTUBE_CLIENT_SECRETS")
        c = json.load(open(path)).get("installed")
        if not c:
            raise Problem(f"{path} is not for a \"Desktop app\" OAuth client; create one of that type")
        return c

    def grant(self, **form):
        c = self.client()
        form.update(client_id=c["client_id"], client_secret=c.get("client_secret", ""))
        with urllib.request.urlopen(TOKEN, urllib.parse.urlencode(form).encode(), timeout=60) as r:
            got = json.load(r)
        self.token, self.until = got["access_token"], time.time() + got.get("expires_in", 3600) - 120
        return got

    def sign_in(self):
        """Use the saved sign-in, or have the person sign in with a browser."""
        client_id = self.client()["client_id"]
        if os.path.exists(self.token_file):
            saved = json.load(open(self.token_file))
            if saved.get("client_id") == client_id:
                try:
                    self.refresh = saved["refresh_token"]
                    self.grant(grant_type="refresh_token", refresh_token=self.refresh)
                    return
                except urllib.error.HTTPError as e:
                    if e.code not in (400, 401):
                        raise Problem(f"could not sign in to YouTube: {reason(e)}")
                    print("The saved YouTube sign-in no longer works; sign in again.")
        verifier, state, got = secrets.token_urlsafe(64), secrets.token_urlsafe(24), {}

        class Answer(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                q = dict(urllib.parse.parse_qsl(urllib.parse.urlsplit(self.path).query))
                ours = q.get("state") == state
                if ours:
                    got.update(q)
                self.send_response(200 if ours else 404)
                self.send_header("content-type", "text/plain; charset=utf-8")
                self.end_headers()
                self.wfile.write(b"Done. You can close this page and go back to the terminal." if ours else b"")

            def log_message(self, *_):
                pass

        with http.server.HTTPServer(("127.0.0.1", 0), Answer) as server:
            server.timeout = 5
            back = f"http://127.0.0.1:{server.server_port}"
            challenge = base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()
            url = AUTH + "?" + urllib.parse.urlencode({
                "client_id": client_id, "redirect_uri": back, "response_type": "code", "scope": SCOPE, "state": state,
                "code_challenge": challenge, "code_challenge_method": "S256", "access_type": "offline", "prompt": "consent select_account"})
            print(f"Sign in to the YouTube channel in the browser. If it doesn't open, go to:\n\n{url}\n")
            webbrowser.open(url)
            end = time.time() + 600
            while not got and time.time() < end:
                server.handle_request()
        if "code" not in got:
            raise Problem(f"YouTube sign-in failed: {got.get('error', 'nobody signed in within ten minutes')}")
        try:
            answer = self.grant(grant_type="authorization_code", code=got["code"], code_verifier=verifier, redirect_uri=back)
        except urllib.error.HTTPError as e:
            raise Problem(f"YouTube sign-in failed: {reason(e)}")
        self.refresh = answer["refresh_token"]
        os.makedirs(CONFIG, mode=0o700, exist_ok=True)
        with open(os.open(self.token_file, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600), "w") as f:
            json.dump({"client_id": client_id, "refresh_token": self.refresh}, f)

    def request(self, method, url, body=None, headers=None):
        if time.time() > self.until:
            self.grant(grant_type="refresh_token", refresh_token=self.refresh)
        return urllib.request.Request(url, data=body, method=method, headers={"authorization": f"Bearer {self.token}", **(headers or {})})

    def call(self, method, path, query, data=None):
        body = None if data is None else json.dumps(data).encode()
        url = f"{API}/youtube/v3/{path}?{urllib.parse.urlencode(query)}"
        try:
            with urllib.request.urlopen(self.request(method, url, body, {"content-type": "application/json"}), timeout=60) as r:
                return json.load(r)
        except urllib.error.HTTPError as e:
            raise Problem(f"YouTube refused {method} {path}: {reason(e)}")

    def channel(self):
        items = self.call("GET", "channels", {"part": "snippet", "mine": "true"}).get("items")
        if not items:
            raise Problem("this Google account has no YouTube channel; sign in with the one that has")
        return items[0]["snippet"]["title"]

    # Uploading

    def upload(self, path, text, on_progress):
        """Send a film in pieces, as a private video, and return its ID. After a lost connection
        it goes on from the last piece YouTube has."""
        size = os.path.getsize(path)
        meta = {"snippet": snippet(text), "status": {"privacyStatus": "private", "selfDeclaredMadeForKids": False}}
        try:
            with urllib.request.urlopen(self.request(
                    "POST", f"{API}/upload/youtube/v3/videos?uploadType=resumable&part=snippet,status", json.dumps(meta).encode(),
                    {"content-type": "application/json; charset=utf-8", "x-upload-content-type": "video/mp4",
                     "x-upload-content-length": str(size)}), timeout=60) as r:
                session = r.headers["location"]
        except urllib.error.HTTPError as e:
            raise Problem(f"YouTube refused the upload: {reason(e)}")
        at, failures, ask = 0, 0, False
        with open(path, "rb") as f:
            while True:
                f.seek(at)
                piece = b"" if ask else f.read(CHUNK)
                span = f"bytes */{size}" if ask else f"bytes {at}-{at + len(piece) - 1}/{size}"
                try:
                    with urllib.request.urlopen(self.request("PUT", session, piece, {"content-range": span, "content-type": "video/mp4"}),
                                                timeout=300) as r:
                        return json.load(r)["id"]
                except urllib.error.HTTPError as e:
                    if e.code == 308:      # it has this much; the next piece starts there
                        got = e.headers.get("range")
                        new = int(got.rsplit("-", 1)[1]) + 1 if got else 0
                        if new > at:
                            failures = 0
                        at, ask = new, False
                        on_progress(at / size)
                        continue
                    if e.code < 500:
                        raise Problem(f"the upload stopped: {reason(e)}")
                    why = f"HTTP {e.code}"
                except (OSError, ValueError) as e:
                    why = str(e)
                failures += 1
                if failures > 6:
                    raise Problem(f"the upload stopped after {failures} tries: {why}")
                time.sleep(min(2 ** failures, 60))
                ask = True                 # first ask how much arrived

    def add_captions(self, video, path, text, replace=False):
        edge = "cedar" + secrets.token_hex(16)
        meta = {"snippet": {"videoId": video, "language": text["language"], "name": text["name"], "isDraft": False}}
        body = (f"--{edge}\r\ncontent-type: application/json; charset=utf-8\r\n\r\n{json.dumps(meta)}\r\n"
                f"--{edge}\r\ncontent-type: application/octet-stream\r\n\r\n").encode() + open(path, "rb").read() + f"\r\n--{edge}--\r\n".encode()
        url = f"{API}/upload/youtube/v3/captions?uploadType=multipart&part=snippet"
        there = self.call("GET", "captions", {"part": "snippet", "videoId": video}).get("items", []) if replace else []
        for item in there:
            s = item["snippet"]
            if s["trackKind"].lower() == "standard" and s["language"].lower() == text["language"].lower():
                try:                       # captions from before: these take their place
                    urllib.request.urlopen(self.request("DELETE", f"{API}/youtube/v3/captions?id={urllib.parse.quote(item['id'])}"), timeout=60).close()
                except urllib.error.HTTPError as e:
                    raise Problem(f"YouTube refused to replace the captions: {reason(e)}")
        try:
            urllib.request.urlopen(self.request("POST", url, body, {"content-type": f"multipart/related; boundary={edge}"}), timeout=120).close()
        except urllib.error.HTTPError as e:
            raise Problem(f"YouTube refused the captions: {reason(e)}")

    def video(self, video):
        """The video as YouTube has it, or None if it is gone."""
        items = self.call("GET", "videos", {"part": "snippet,status", "id": video}).get("items")
        return items[0] if items else None

    def set_text(self, video, text, privacy=None):
        """Bring the texts up to date, and who can see it when `privacy` is given. The rest of what
        was set in YouTube Studio is sent back as it is: an update clears what it leaves out."""
        for _ in range(6):                 # one just uploaded can take a moment to be listed
            if now := self.video(video):
                break
            time.sleep(5)
        else:
            raise Problem(f"YouTube doesn't list the video {video} yet; run publish.py again in a few minutes")
        keep = ("license", "embeddable", "publicStatsViewable", "selfDeclaredMadeForKids", "containsSyntheticMedia", "privacyStatus", "publishAt")
        status = {k: now["status"][k] for k in keep if k in now["status"]}
        if privacy:
            status["privacyStatus"] = privacy
            if privacy != "private":
                status.pop("publishAt", None)
        new = {**snippet(text), "categoryId": now["snippet"].get("categoryId", CATEGORY)}
        if all(now["snippet"].get(k) == v for k, v in new.items()) and status["privacyStatus"] == now["status"]["privacyStatus"]:
            return status["privacyStatus"]
        done = self.call("PUT", "videos", {"part": "snippet,status"}, {"id": video, "snippet": new, "status": status})
        return done["status"]["privacyStatus"]


def snippet(text):
    return {"title": text["title"], "description": text["description"], "tags": text["tags"], "categoryId": CATEGORY,
            "defaultLanguage": text["language"], "defaultAudioLanguage": text["language"]}
