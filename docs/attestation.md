# Verified private inference

A model registered with `"attestation": "aci"` is served by a gateway that proves, with Intel TDX
hardware attestation, which software runs it and which keys it holds. cedar checks that proof on
your machine before it sends a prompt, sends prompts only over a TLS connection pinned to the key
the proof names, and checks a signed receipt for every response. If anything does not verify,
the run fails with `error_code: "attestation_failed"` and nothing is sent. There is no fallback to
an unverified connection.

The protocol is [Attested Confidential Inference](https://github.com/Dstack-TEE/private-ai-gateway/blob/main/spec/aci.md)
(`aci/1`). The gateway cedar knows today is the RedPill / Phala private AI gateway, under
`api.redpill.ai`, `tee.redpill.ai` and `inference.phala.com`. Use it with your own RedPill API key:

```sh
curl -X PUT http://127.0.0.1:8080/v1/admin/models/redpill \
  -H "Authorization: Bearer $CEDAR_ADMIN_KEY" -H 'content-type: application/json' \
  -d '{"base_url": "https://api.redpill.ai/v1", "model": "z-ai/glm-5.3", "api_key": "<your RedPill key>", "attestation": "aci"}'
```

## What cedar checks

Before the first prompt, and again before the gateway's keyset expires or when a response names a
new keyset, cedar fetches `GET /v1/aci/attestation?nonce=<32 fresh random bytes>` and requires
all of these (`src/aci/verify.rs`):

| Check | What it establishes |
| --- | --- |
| The TDX quote verifies to Intel's root, with collateral fetched from Intel (`api.trustedservices.intel.com`), and its TCB status is one the policy accepts | Genuine Intel TDX hardware, up to date |
| The quote's report data is `sha256` of the statement over the keyset digest and cedar's nonce; the keyset digest is recomputed from the keyset | The keys are the enclave's, and the report is fresh, not a replay |
| The keyset has not expired and does not claim to stay valid longer than the policy allows | Bounded key lifetime |
| The event log replays to the quote's RTMR3; the measured compose hash and app id are ones the policy lists; the report declares its source | The exact gateway release cedar accepts |
| The receipt key's dstack KMS signature chain leads from the measured app id to a KMS root the policy lists | The receipt key never left the enclave |
| The TLS key the report names for the host is the one the server presents, on every connection | Prompts reach that enclave and nothing else |

Each request carries `"provider": {"aci_verified": true}`, so the gateway refuses to forward to an
upstream it could not verify, and `"zdr": true` when the policy asks for providers that keep
nothing. After each response cedar fetches `GET /v1/aci/receipts/{X-Receipt-Id}` and requires
(`src/aci/receipt.rs`): an Ed25519 signature by a receipt key of the verified keyset; the keyset
digest it verified; request and response hashes equal to the exact bytes it sent and received;
and an `upstream.verified` event with `result: verified` and `required: true` that cites an
attested session.

## What it does not prove

- **The gateway sees your prompts.** TLS ends inside the gateway's enclave, which forwards to the
  model. The attestation covers that enclave's code; it does not hide the prompt from it.
- **The upstream varies.** The gateway verifies the provider that serves the model before it
  forwards, and the receipt cites that session. What a provider's evidence covers differs (a model
  machine, a router, a broker; GPU evidence of different strength). cedar does not yet audit the
  cited session itself.
- **Metadata leaves the enclave.** The gateway's control plane receives the model, a hash of your
  API key, usage and timing.
- **Tools still reach outside your machine.** Web search, Gmail, Slack and other tools send what
  they send; the guarantee covers inference only.
- **The OS image is not checked separately.** cedar checks the measured compose and app id; it
  does not yet compare the boot measurements (MRTD, RTMR0–2) with a reproduced dstack OS image.

## The policy

What cedar accepts is in [`attestation/aci.json`](../attestation/aci.json), reviewed like code and
shipped with each release; nothing about it comes from the gateway or from cedar-plg. Each entry
lists the hostnames, the accepted compose hashes, app ids and KMS roots, the accepted TCB statuses,
the longest keyset lifetime, and where the values came from.

The gateway announces each Stable release three days ahead, with its `measurements.json`, as a
prerelease tagged `gateway-stable-<date>` in
[Dstack-TEE/private-ai-gateway](https://github.com/Dstack-TEE/private-ai-gateway/releases). A
gateway running a compose this release of cedar does not list is refused until cedar is updated:
add the new compose hash beside the current one, keep the old one until the rollout is done, and
record how the value was checked.

To test a policy before a release, point cedar at a file:

```sh
CEDAR_ACI_POLICY_FILE=/path/to/aci.json cedar
```

cedar logs a warning while it uses a custom policy. A file that cannot be read or parsed fails
every attested call; it never falls back to the built-in policy.

## Auditing a release

1. Read the release's `docker-compose.yml` and `app_compose.json` assets; the compose pins the
   gateway source commit by content hash and every image by digest.
2. Check that `sha256(app_compose)` equals the release's compose hash, and that the release's
   `kms.k256_public_key` and app id equal the policy's.
3. Run `CEDAR_LIVE_ACI=1 cargo test --lib aci::client::tests::live_redpill_gateway -- --nocapture`
   to verify the live gateway with cedar's own verifier; it prints what it established.
