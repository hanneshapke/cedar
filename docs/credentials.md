# Credentials: how they are kept, and what that does and doesn't protect

Cedar keeps the API keys, logins, cards and bank details people want its agent to use, and
what the integrations need (a search key, an OAuth refresh token, an MCP server's token), in
one store. This document says how the store works, what it defends against, and what it
leaves open. The routes are in the [README](../README.md#credentials).

## The rule the design follows

**A value goes in and is used; it does not come back out.** The model is never given a value,
in a prompt, a tool result or an event. The agent names a credential; cedar itself types it
into a page or adds it to a request, and only where the credential says it belongs.

## What is stored

| Table | Holds |
| --- | --- |
| `credentials` | One row each: owner (a user, or the server), kind, name, what may be read about it (`about`: a user name, an address), and its policy. No secret. |
| `credential_fields` | Each secret field (`password`, `totp`, `value`, ...), encrypted with the credential's own key. |
| `credential_keys` | The credential's key, wrapped under the server's key. |
| `credential_keypairs` | The server's sealing and signing key pairs; the private halves wrapped under the server's key. |
| `credential_audit`, `credential_checkpoints` | The log of every save, change, use and refusal, and its signatures. |

"Always allow" answers are in `approval_grants`, with the other approval rules' (rule
`credentials`, one entry per credential and tool).

## Encryption

Three layers, each with one job:

1. **Each credential has a random 256-bit key.** Its fields are encrypted with
   XChaCha20-Poly1305 under that key. The field's name and the credential's id are bound in
   (as associated data), so a ciphertext moved to another row or field does not open.
2. **That key is wrapped under the server's key** (XChaCha20-Poly1305 again). With
   [encryption at rest](../README.md#encryption-at-rest) on, the server's key is derived from
   the master key that only a password, the recovery key or an enrolled device opens, so
   credentials are readable only while Cedar is unlocked. Without it, the server's key is
   `CEDAR_SECRET_KEY` from the environment. Rows say which key wrapped them; after the master
   key is replaced, or encryption is turned on, they are re-wrapped at the next start, and the
   old key is forgotten once nothing is left under it.
3. **The whole database is encrypted** (SQLCipher) when encryption at rest is on.

Everything at rest is symmetric, 256-bit. A quantum computer does not help against that
(Grover's algorithm leaves about 128 bits of work).

### Why logins and bank details need encryption at rest

With only `CEDAR_SECRET_KEY`, the key that opens every credential sits in the server's
environment, on the same machine as the database, often in a file beside it. A copy of the
disk, a backup or a stolen laptop then gives away everything. That is acceptable for a search
API key; it is not for a bank login. So cedar refuses to save a login, card or bank
credential (`409`, `"code": "encryption_required"`), and refuses to use one that is already
there, unless encryption at rest is on, and it refuses to turn encryption off while any are
saved. The chat says so on Settings → Credentials, with a way to Settings → Encryption.

## Post-quantum

Where public-key cryptography is used, it is hybrid: a post-quantum algorithm and a classical
one together, so it holds as long as either does.

- **Sealing values in transit.** A client encrypts a value to the server's sealing key before
  sending it: HPKE (RFC 9180, base mode) with the **X-Wing** KEM (ML-KEM-768 + X25519,
  combined with SHA3-256), HKDF-SHA256 and AES-256-GCM. The key id is bound in as associated
  data. This protects a value where TLS ends before cedar (a reverse proxy, a tunnel) and
  from request logs, and against somebody who records the connection now to decrypt it once
  quantum computers exist. `GET /v1/credentials/sealing-key` gives the key; `sealed` in a
  request carries the result. The web chat seals in the browser with WebCrypto where the
  browser has ML-KEM (Chrome and Edge do), the Android app with Conscrypt (which it brings
  along), and the iOS app with CryptoKit from iOS 26 on. Each says on its page whether it does;
  where one can but sealing fails, nothing is sent. `vault/tests/interop.rs` opens a value
  sealed by each of the three.
- **Signing the log.** Checkpoints are signed with **ML-DSA-65 and Ed25519**, both of which
  must verify.
- **Outbound TLS.** Connections cedar and cedar-chat open (model providers, tool APIs,
  `api_request`) offer **X25519MLKEM768** first, and fall back to X25519 for servers without it.

The algorithms come from [AWS-LC](https://github.com/aws/aws-lc) (through `aws-lc-rs`), whose
ML-KEM and ML-DSA are FIPS 140-3 validated. The pure-Rust `ml-kem` crate says of itself that
it has never been independently audited, so it is not used. X-Wing's combiner and HPKE's key
schedule are a few lines each in `vault/src/pq.rs`; tests check them against Go's standard
library (`crypto/hpke`) and against what the chat page seals in Chromium.

**Inbound TLS is not cedar's.** cedar and cedar-chat listen on plain HTTP and expect Tailscale
(WireGuard) or a reverse proxy in front. A proxy that speaks X25519MLKEM768 (Caddy 2.10+,
nginx with OpenSSL 3.5+) gives clients a post-quantum connection; sealing covers the secret
values either way.

## How the agent uses a credential

| Way | What happens | Who holds the value |
| --- | --- | --- |
| `type` | The `browser` tool is told `"secret": "name/field"`. cedar reads the page's address, checks it against the credential's hosts, and types the value. A field named `totp` types the current one-time code, worked out on the server. | cedar, and the page |
| `request` | The `api_request` tool, or code in a sandbox through the broker, names a credential and an address. cedar adds the key (a header, a URL parameter or HTTP Basic, as the credential says) and sends the request. | cedar, and the API |

Checks, in this order, on every use:

1. **Policy.** The credential allows that way of use, that tool, and is not expired.
2. **Host.** The address is `https` and on one of the credential's hosts or a subdomain of
   one. For a request, the host must also resolve to a public address, and redirects are
   returned, not followed: a key never travels to a second host.
3. **Approval.** `always` asks the owner every time; `first` asks until they answer "always"
   for that credential and tool; `never` doesn't ask. Logins, cards and bank details default to
   `always`, API keys to `first`. **A run nobody is watching (a schedule, a webhook) can only
   use a credential that needs no question.** The broker, which can't ask anybody, serves
   only those, or ones already allowed for good.
4. **Log.** The use, or the refusal with its reason, is written before the value is handed on.

Afterwards, **what comes back is scrubbed**: an API answer or a page that repeats the value
has it replaced before the model sees it, and for the rest of the run every tool's output is
searched for the values that run used.

### The broker, for code in a sandbox

With `CREDENTIAL_BROKER_ADDR` set, cedar listens there for sandboxes only. A run's commands
and personal tools get `CEDAR_BROKER_URL` and `CEDAR_BROKER_TOKEN`; the token is random, good
for that run and its owner, and kept by cedar only as a hash.

```sh
curl -H "Authorization: Bearer $CEDAR_BROKER_TOKEN" "$CEDAR_BROKER_URL/brave/res/v1/web/search?q=rust"
```

`/brave/...` is the credential's name, then the path on the credential's first host
(`X-Cedar-Host` picks another of its hosts). The code gets the answer; it never has the key.
The sandbox has to be able to reach the address: on Docker, a network that reaches the host
(`http://host.docker.internal:8791`); on OpenShell, a policy entry for it.

## The log

Each entry holds the time, the owner, the credential, the event, the run, and the tool and
host. It never holds a value. Each entry's hash covers the one before it, so an entry can't
be changed or removed from the middle unnoticed. Every 32 entries, and whenever the log is
checked, the newest hash is signed (ML-DSA-65 + Ed25519) with a key whose private half is
wrapped under the server's key, so entries can't be dropped from the end or the whole log
rewritten by somebody who has the database but not the key. `GET /v1/credentials/log/verify`
checks both.

## Threat model

| Against | Protected? | How |
| --- | --- | --- |
| A stolen or copied disk, database file or backup | **Yes**, with encryption at rest | Nothing opens without the password, recovery key or an enrolled device. Without encryption at rest, only as far as `CEDAR_SECRET_KEY` is kept apart from the database, which is why logins and bank details are refused then. |
| The model: a prompt injection in a page or mail that tells the agent to reveal a password, or to type it somewhere else | **Yes** | The model never has the value. cedar checks the host itself, from the page's real address, and refuses elsewhere whatever the model asks. |
| A page or API that echoes the secret back | **Mostly** | The value is removed from tool output for the rest of the run. An encoding of it (base64, reversed, split) is not recognized. |
| Code the agent writes in the sandbox | **Yes** for keys behind the broker | The code gets answers, not keys. A personal tool that is handed a secret as an environment variable does hold it. |
| Another user of the same server | **Yes** | Credentials belong to an owner; the server's own set is managed by admins only. |
| A network observer, now or with a quantum computer later | **Yes** for sealed values and cedar's outbound connections | X-Wing sealing; X25519MLKEM768 outbound. Inbound TLS is the proxy's. |
| Somebody who edits the database to hide a use | **Detected** | Hash chain and signed checkpoints. |
| A lost API key of the owner | **Partly** | It can add, change and use credentials, but not read values back: reading needs the password that unlocks Cedar. |
| A site that is itself malicious or compromised, on a host the owner named | **No** | It receives what is typed into it, like any password manager's autofill. Name hosts narrowly. |
| What the agent does once signed in | **No** | A session can do whatever the account can. Approvals (`always`) and the log are the control; use accounts with limited rights where the site offers them. |
| Root on the machine, or code running as the server, while Cedar is unlocked | **No** | The keys are in memory. Core dumps are off and other processes of the user can't read the process (on Linux); values are wiped after use. That raises the cost; it is not a boundary. |
| The browser container | **No** | A typed value is in the page and the browser's memory for the length of the run. The container is removed when the run ends. |

### What is not there yet

- **Device-held credentials**: values that only a phone can decrypt, released per use with Face
  ID or a fingerprint, so that even an unlocked server can't open them on its own.
- **Sealing on iPhones before iOS 26**, whose CryptoKit has no ML-KEM: a value goes there as
  the connection carries it, and the page says so.
- **Importing in the apps.** A password manager's export is read in the browser only.
- **A hardware key** (TPM, Secure Enclave, a cloud KMS) for the server's key.
- **The computer tool** does not type credentials: it sees a screen, not an address, so it
  can't check where it is typing.
