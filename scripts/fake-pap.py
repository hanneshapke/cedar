#!/usr/bin/env python3
"""A stand-in for pap, to try cedar-chat's confidential-model badge and the hold on sending
without a confidential VM (see chat/README.md and docs/confidential-models.md). It is a demo:
nothing it serves was verified. By default it never relays to a model; with --upstream it relays
cedar's calls to a model server on this machine, in the clear, and verifies nothing about it.

It serves, on loopback, what cedar-chat reads from pap:

  GET /receipts    -> pap's audit of each answer's receipt (CHAT_CONFIDENTIAL_PROXY)
  GET /attestation -> pap's check of the VM, as scripts/pap-status.py serves it (CHAT_CONFIDENTIAL_STATUS)

and lets you switch what it says:

  POST /demo/verified    the VM verified, and every answer's receipt verified (the start)
  POST /demo/answer      one more answer whose receipt verified
  POST /demo/failed      one more answer whose receipt did NOT verify (pap's receipt-4)
  POST /demo/unverified  pap's check of the VM failed (id-4, a compose that wasn't reviewed)
  POST /demo/expired     the VM's keyset expired
  POST /demo/starting    pap hasn't verified the VM yet
  POST /demo/fresh       the VM verified, and no answer audited yet (without
                         CHAT_CONFIDENTIAL_STATUS, this is the yellow "not checked yet")
  GET  /demo             the current state

Stop the script to see "pap can't be reached".

  python3 scripts/fake-pap.py            # listens on 127.0.0.1:4190
  CHAT_CONFIDENTIAL_PROXY=http://127.0.0.1:4190 CHAT_CONFIDENTIAL_STATUS=http://127.0.0.1:4190 \\
    cargo run -p cedar-chat
  curl -X POST 127.0.0.1:4190/demo/failed

To try it against real answers from a model on this machine (LM Studio, Ollama, llama.cpp, any
OpenAI-compatible server on loopback), give it the model server as --upstream (or
FAKE_PAP_UPSTREAM) and register the model in cedar with fake-pap's /v1 as its base URL, where
the real setup has pap's (http://<pap>:4180/v1):

  python3 scripts/fake-pap.py --upstream http://127.0.0.1:1234     # LM Studio's default port

Then fake-pap also relays /v1/* to the upstream (streamed answers too), and appends one verified
receipt for each answer it delivered (a 2xx POST), as pap audits each answer after delivery.
It refuses to relay (503) while its VM is "unverified", "expired" or "starting", as pap checks
the VM before relaying; /demo/failed still lets you fail a receipt mid-conversation. The upstream
must be on loopback too. Nothing is attested, encrypted or audited: the receipts only count
answers.

Python 3 and its standard library only.

usage: python3 scripts/fake-pap.py [--upstream URL] [LISTEN=127.0.0.1:4190]"""
import http.client, http.server, json, os, sys, threading, time, urllib.parse

LOOPBACK = ("127.0.0.1", "localhost", "::1")
args, UPSTREAM = sys.argv[1:], os.environ.get("FAKE_PAP_UPSTREAM") or None
if args and args[0] in ("-h", "--help"):
    sys.exit(__doc__)
if args and args[0].startswith("--upstream"):
    flag = args.pop(0)
    UPSTREAM = flag.partition("=")[2] if "=" in flag else (args.pop(0) if args else "")
if len(args) > 1 or (args and args[0].startswith("-")):
    sys.exit("usage: python3 scripts/fake-pap.py [--upstream URL] [LISTEN=127.0.0.1:4190]")
HOST, PORT = (args[0] if args else "127.0.0.1:4190").rsplit(":", 1)
if HOST not in LOOPBACK:
    sys.exit("fake-pap listens on loopback only")
if UPSTREAM is not None:
    up = urllib.parse.urlsplit(UPSTREAM)
    if up.scheme != "http" or up.hostname not in LOOPBACK or up.query or up.fragment:
        sys.exit("--upstream must be an http:// URL on loopback, such as http://127.0.0.1:1234")
    # Accept the server's root or its /v1; cedar's /v1/... paths are appended to the root.
    UP_HOST, UP_PORT = up.hostname, up.port or 80
    UP_ROOT = up.path.rstrip("/").removesuffix("/v1")
# Hop-by-hop headers, and the ones fake-pap sets itself.
HOP = {"connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "te", "trailer",
       "transfer-encoding", "upgrade", "host", "content-length", "accept-encoding"}

CHECKS = [
    ("id-1", "TDX quote verifies and binds the keyset"),
    ("id-2", "keyset digest matches the quote's report data"),
    ("id-3", "keyset is not expired"),
    ("id-4", "measured compose hash is an accepted one"),
    ("id-5", "key custody policy"),
    ("id-6", "the TLS key of this connection is in the attested keyset"),
]
lock = threading.Lock()
state = {}


def now():
    return int(time.time())


def receipt(ok, path="/v1/chat/completions", status=200, detail=None):
    n = len(state["receipts"]) + 1
    return {"receipt_id": f"rcpt-demo-{n:04d}", "path": path, "status": status,
            "at": now(), "verified": ok,
            "detail": detail or "Post-delivery receipt audit: " + ("verified" if ok else
                      "receipt-4 FAILED: the answer's hash differs from the receipt's (fake)")}


def reset():
    state.update(name="verified", vm="verified", not_after=now() + 86400, receipts=[])
    state["receipts"].append(receipt(True))


def attestation():
    vm = state["vm"]
    if vm == "starting":
        return {"available": False, "verified": False, "checks": []}
    checks = [{"id": i, "title": t,
               "status": "skip" if i == "id-5" else "fail" if vm == "unverified" and i == "id-4"
               else "pass"} for i, t in CHECKS]
    # An expired keyset passed pap's checks when pap made them; it's the time since that fails.
    return {"available": True, "event": "ready", "verified": vm != "unverified",
            "seen_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()), "checks": checks,
            "trust_level": "fake (demo)", "tee_type": "tdx",
            "accepted_composes": ["0000000000000000000000000000000000000000000000000000000000000000"],
            "tls_spki": "fake" + "0" * 60,
            "keyset_not_after": now() - 60 if vm == "expired" else state["not_after"]}


def switch(name):
    if name == "verified":
        reset()
    elif name == "answer":
        state["receipts"].append(receipt(True))
    elif name == "failed":
        state["receipts"].append(receipt(False))
    elif name in ("unverified", "expired", "starting"):
        state["vm"] = name
    elif name == "fresh":
        state.update(vm="verified", receipts=[])
    else:
        return False
    state["name"] = name
    return True


class Handler(http.server.BaseHTTPRequestHandler):
    def send(self, code, body):
        b = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def summary(self):
        r = state["receipts"]
        return {"state": state["name"], "vm": state["vm"], "receipts": len(r),
                "failed": sum(1 for x in r if x["verified"] is False)}

    def relay(self):
        """Relays one call to the upstream and streams the answer back as it comes."""
        with lock:
            vm = state["vm"]
        if vm != "verified":
            return self.send(503, {"error": {"message": f"fake-pap: the VM is {vm} (a demo state), "
                                             "so nothing is relayed", "type": "fake_pap_vm_" + vm}})
        n = int(self.headers.get("content-length") or 0)
        body = self.rfile.read(n) if n else None
        headers = {k: v for k, v in self.headers.items() if k.lower() not in HOP}
        conn = http.client.HTTPConnection(UP_HOST, UP_PORT, timeout=600)
        try:
            conn.request(self.command, UP_ROOT + self.path, body=body, headers=headers)
            resp = conn.getresponse()
        except OSError as e:
            conn.close()
            return self.send(502, {"error": {"message": f"fake-pap: the upstream can't be reached: {e}",
                                             "type": "fake_pap_upstream"}})
        try:
            length = resp.getheader("content-length")
            chunked = (resp.getheader("transfer-encoding") or "").lower() == "chunked"
            self.send_response(resp.status)
            for k, v in resp.getheaders():
                if k.lower() not in HOP:
                    self.send_header(k, v)
            if length and not chunked:
                self.send_header("content-length", length)
            # HTTP/1.0: without a length, the end of the answer is the end of the connection.
            self.send_header("connection", "close")
            self.end_headers()
            while chunk := resp.read1(65536):
                self.wfile.write(chunk)
                self.wfile.flush()
        except OSError:
            return  # cedar hung up before the answer ended: nothing delivered, no receipt
        finally:
            conn.close()
        if self.command == "POST" and 200 <= resp.status < 300:
            with lock:
                state["receipts"].append(receipt(True, self.path.split("?")[0], resp.status,
                    "Post-delivery receipt audit: verified (fake: fake-pap relayed this answer "
                    "from a local model and checked nothing)"))
                print(f"fake-pap: relayed {self.path}, receipt {len(state['receipts'])}", flush=True)

    def do_GET(self):
        if UPSTREAM is not None and self.path.startswith("/v1/"):
            return self.relay()
        with lock:
            if self.path == "/receipts":
                return self.send(200, list(reversed(state["receipts"])))
            if self.path == "/attestation":
                return self.send(200, attestation())
            if self.path == "/demo":
                return self.send(200, self.summary())
        self.send(404, {"error": "not found"})

    def do_POST(self):
        if UPSTREAM is not None and self.path.startswith("/v1/"):
            return self.relay()
        name = self.path.removeprefix("/demo/")
        with lock:
            if self.path.startswith("/demo/") and switch(name):
                print(f"fake-pap: {name}", flush=True)
                return self.send(200, self.summary())
        self.send(404, {"error": "unknown state", "states": ["verified", "answer", "failed",
                                                             "unverified", "expired", "starting", "fresh"]})

    def log_message(self, *_):
        pass


reset()
print(f"fake-pap (a demo, nothing is verified) on http://{HOST}:{PORT}"
      + (f", relaying /v1 to {UPSTREAM} in the clear" if UPSTREAM is not None else ""), flush=True)
http.server.ThreadingHTTPServer((HOST, int(PORT)), Handler).serve_forever()
