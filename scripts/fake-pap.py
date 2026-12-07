#!/usr/bin/env python3
"""A stand-in for pap, to try cedar-chat's confidential-model badge and the hold on sending
without a confidential VM (see chat/README.md and docs/confidential-models.md). It is a demo:
nothing it serves was verified, and it never relays to a model.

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

Python 3 and its standard library only.

usage: python3 scripts/fake-pap.py [LISTEN=127.0.0.1:4190]"""
import http.server, json, sys, threading, time

if len(sys.argv) > 1 and sys.argv[1] in ("-h", "--help"):
    sys.exit(__doc__)
HOST, PORT = (sys.argv[1] if len(sys.argv) > 1 else "127.0.0.1:4190").rsplit(":", 1)
if HOST not in ("127.0.0.1", "localhost", "::1"):
    sys.exit("fake-pap listens on loopback only")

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


def receipt(ok):
    n = len(state["receipts"]) + 1
    return {"receipt_id": f"rcpt-demo-{n:04d}", "path": "/v1/chat/completions", "status": 200,
            "at": now(), "verified": ok,
            "detail": "Post-delivery receipt audit: " + ("verified" if ok else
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

    def do_GET(self):
        with lock:
            if self.path == "/receipts":
                return self.send(200, list(reversed(state["receipts"])))
            if self.path == "/attestation":
                return self.send(200, attestation())
            if self.path == "/demo":
                return self.send(200, self.summary())
        self.send(404, {"error": "not found"})

    def do_POST(self):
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
print(f"fake-pap (a demo, nothing is verified) on http://{HOST}:{PORT}", flush=True)
http.server.ThreadingHTTPServer((HOST, int(PORT)), Handler).serve_forever()
