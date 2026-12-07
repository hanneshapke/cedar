#!/usr/bin/env python3
"""pap's own check of the VM, over HTTP, for cedar-chat's confidential-model badge and the hold on
sending (CHAT_CONFIDENTIAL_STATUS; see chat/README.md and docs/confidential-models.md).

pap 0.12.2 verifies the VM before it relays anything (at start, and again whenever the VM
presents a new keyset), but says so only in its JSON event log; its control listener serves
receipts only. This stands in until pap serves it there: it follows pap's event log
(`docker logs -f`), keeps the latest verification, and serves it on loopback:

  GET /attestation -> {available, event, seen_at, verified, passed, failed, skipped, checks:[{id,
                       status, title}], trust_level, tee_type, serving, accepted_composes,
                       source: {repo, commit}, tls_spki, keyset_digest, keyset_not_after,
                       problems: [the latest few events that are neither a verification nor a
                       completed request]}

Nothing it serves is an address: pap's URLs are dropped and IPs masked.
pap has to run in Docker with `--json-events`, since its log is read with `docker logs`.
Python 3 and its standard library only.

usage: python3 scripts/pap-status.py PAP_CONTAINER [LISTEN=127.0.0.1:4184]"""
import http.server, json, re, subprocess, sys, threading, time

if len(sys.argv) < 2 or sys.argv[1] in ("-h", "--help"):
    sys.exit(__doc__)
C = sys.argv[1]
HOST, PORT = (sys.argv[2] if len(sys.argv) > 2 else "127.0.0.1:4184").rsplit(":", 1)
if HOST not in ("127.0.0.1", "localhost", "::1"):
    sys.exit("pap-status listens on loopback only")
IP = re.compile(r"\b\d{1,3}(?:\.\d{1,3}){3}\b")
lock = threading.Lock()
latest = {"available": False}
problems = []


def summarize(e, seen_at):
    v = e.get("verification") or {}
    vd = v.get("verdict") or {}
    sp = e.get("source_provenance") or {}
    return {
        "available": True,
        "event": e.get("type") or e.get("event"),
        "seen_at": seen_at,
        "verified": vd.get("verified") is True,
        "passed": vd.get("passed"), "failed": vd.get("failed"), "skipped": vd.get("skipped"),
        "checks": [{"id": c.get("id"), "status": c.get("status"), "title": c.get("title")} for c in v.get("checks", [])],
        "trust_level": e.get("trust_level"),
        "tee_type": e.get("tee_type"),
        "serving": (e.get("service_capabilities") or {}).get("serving"),
        "accepted_composes": (e.get("policy") or {}).get("accepted_composes") or [],
        "source": {"repo": IP.sub("<ip>", str(sp.get("repo_url"))), "commit": sp.get("repo_commit")},
        "tls_spki": e.get("tls_spki"),
        "keyset_digest": e.get("keyset_digest"),
        "keyset_not_after": e.get("keyset_not_after"),
    }


def follow():
    global latest
    while True:
        # From the start of the log, so the verification pap made at start is found again.
        p = subprocess.Popen(["docker", "logs", "-f", "--timestamps", C], stdout=subprocess.PIPE,
                             stderr=subprocess.STDOUT, text=True, bufsize=1)
        for ln in p.stdout:
            ts, _, body = ln.partition(" ")
            try:
                e = json.loads(body)
            except ValueError:
                continue
            t = e.get("type") or e.get("event")
            with lock:
                if t in ("ready", "identity_renewed") and e.get("verification"):
                    latest = summarize(e, ts[:19] + "Z")
                elif t and t != "request_complete":
                    problems.append({"event": t, "seen_at": ts[:19] + "Z",
                                     "detail": IP.sub("<ip>", json.dumps({k: v for k, v in e.items() if not k.endswith("_url")}))[:300]})
                    del problems[:-5]
        p.wait()
        with lock:
            latest = {"available": False, "reason": "pap's log ended (container stopped?)"}
        time.sleep(5)


class H(http.server.BaseHTTPRequestHandler):
    def do_GET(self):
        if self.path != "/attestation":
            self.send_error(404)
            return
        with lock:
            body = json.dumps({**latest, "problems": list(problems)}).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def log_message(self, *a):
        pass


threading.Thread(target=follow, daemon=True).start()
http.server.ThreadingHTTPServer((HOST, int(PORT)), H).serve_forever()
