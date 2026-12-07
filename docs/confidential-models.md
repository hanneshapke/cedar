# A model server in a confidential VM

cedar talks to its model over the OpenAI chat-completions API, so the model server can run inside a
confidential VM (Intel TDX, with an NVIDIA H100 in confidential-computing mode) without any change to
cedar. A small proxy on the cedar host, `pap serve`, checks the VM's attestation and relays cedar's
calls to it over a TLS connection whose key the VM attested. cedar sees an ordinary model server on a
private address; prompts, the system prompt, tool definitions, tool results, attachments and replies
are readable only inside the VM.

This is about where the *model* runs. It is separate from where the agent's *tools* run, which the
sandboxes and OpenShell decide (see [Tools](../README.md#tools)).

It was tried with cedar 0.14 (`563b0da`) and 0.15 (`80a4b09`), both unmodified, pap 0.12.2,
[private-ai-gateway](https://github.com/Dstack-TEE/private-ai-gateway) at `9bbd127` and vLLM 0.34
serving Qwen3.8-27B, on a [dstack](https://github.com/Dstack-TEE/dstack) 0.6.7 VM with one H100.

## How it fits together

```
cedar ──http──▶ pap serve ──TLS, key attested by the VM──▶ [ confidential VM:
   (on the cedar host: loopback                              TLS front ─▶ private-ai-gateway ─▶ vLLM ]
    or a private Docker network)
```

- **In the VM**, one measured compose runs vLLM (no published port), the gateway in front of it, and a
  TLS front whose key is made inside the VM and never leaves it. The gateway publishes that key's SPKI
  in its attested keyset, which the TDX quote binds to the client's nonce. The compose's hash is
  measured into the quote too, so a client can tell exactly what runs there.
- **On the cedar host**, `pap verify` checks the quote, the keyset, the compose hash and that the
  channel is bound to the attested keyset. `pap serve` relays over a channel pinned to the TLS key it
  verified, and audits each response's receipt after delivery. When the VM presents a new keyset,
  as it does after a reboot, pap verifies it again before relaying.
- **cedar** has one model entry, whose `base_url` is pap's listener.

## What you need

- A host with Intel TDX and an NVIDIA H100 that can run in confidential-computing mode, with
  [dstack](https://github.com/Dstack-TEE/dstack) (or another way to boot a measured TDX VM with the GPU
  in CC mode). A cloud's confidential GPU VMs will do.
- [private-ai-gateway](https://github.com/Dstack-TEE/private-ai-gateway), vLLM and a model that
  supports tool calls, in one compose file.
- pap, the [Private AI Proxy CLI](https://github.com/Dstack-TEE/private-ai-gateway/releases), on the
  cedar host, at a version you pin. Install it the way pap's guide
  [verifies a pinned release](https://github.com/Dstack-TEE/private-ai-gateway/blob/main/docs/private-ai-proxy-install.md#verify-and-install-a-pinned-release):
  confirm the signing key's fingerprint (`1857 9A14 41C5 278F B2B1 A943 060C 5C65 1FC4 6140` for
  0.12.2), then the signature on `SHA256SUMS`, then the archive's checksum. We ran 0.12.2's Linux
  archive in a small container, checked those three ways when the image was built.

  pap is what checks the VM, so it is as trusted as the rest of the cedar host: whoever can change
  pap's binary there, or the compose hash it is started with, can switch the checks off. cedar itself
  only knows pap's address.

## Setting it up

1. **The VM.** Put the gateway, vLLM and a TLS front in one compose. Configure the gateway to serve the
   model itself (`direct_serving`), and to publish the certificate of the name clients will use
   (`tls.domain_certificates`).
   - **The name:** the gateway answers attestation only for a name listed there, and gives `404` for
     any other. The name needs no DNS: point it at the VM's address on the cedar host, for example
     with Docker's `--add-host <name>:<address>` for pap's container.
   - **The TLS key:** create it inside the VM once, and keep it on the VM's encrypted disk, so that it
     survives a reboot. A key made afresh at every boot no longer matches the keyset the gateway
     attests, and pap refuses the connection.
   - **Pin everything:** every image by digest, and the model by revision. Check every weight file's
     SHA-256 before vLLM starts, and don't let vLLM fetch anything else (`HF_HUB_OFFLINE=1`). Then the
     compose hash says which model answers.

   Review the compose and note its hash. The one we tested is
   [`confidential-models/docker-compose.yaml`](confidential-models/docker-compose.yaml): Qwen3.8-27B
   on vLLM, with the weights checked by SHA-256, on dstack on GCP. Its header says what to change
   for another host.

2. **Verify**, once by hand or in a script:

   ```sh
   pap verify https://<name>:<port> --accept-compose <reviewed compose hash> --json
   ```

   Go on only if the verdict is verified **and** `id-6` passed (the channel is bound to the attested
   keyset). Use an `https://` URL. Over plain `http://` nothing ties the connection to the VM, and
   pap 0.12.2 refuses it by itself: `verify` fails `id-6` ("no TLS handshake observed"), and `serve`
   won't start, even with `--allow-unverified`. Checking `id-6` in your own script as well costs
   nothing.

3. **Serve**, where only cedar can reach it:

   ```sh
   pap serve https://<name>:<port> --accept-compose <hash> --allow-unverified --listen 127.0.0.1:4180
   ```

   pap's listener speaks plain HTTP, so never expose it beyond the cedar host. When cedar runs in a
   container, put pap's container on the same private Docker network, listen there
   (`--listen 0.0.0.0:4180`, published to the host only on `127.0.0.1`), and add
   `--allow-network-access` and `--client-host <pap's container name>`.

   This setup ran with `--allow-unverified`, because the gateway serves the model itself rather than
   through a TEE upstream it verified. So the protection of the hop from the gateway to vLLM rests on
   both being in the same measured compose. See pap's own documentation for what the flag allows.

4. **Register the model in cedar**, as the only entry:

   ```sh
   curl -X PUT -H "Authorization: Bearer $ADMIN_KEY" -H 'content-type: application/json' \
     -d '{"base_url": "http://127.0.0.1:4180/v1", "model": "<served model name>",
          "label": "<model> (confidential)", "context_window": 131072, "max_tokens": 16384,
          "reasoning_levels": ["low", "medium", "xhigh"], "default_reasoning": "medium",
          "multimodal": true, "is_default": true}' \
     localhost:8080/v1/admin/models/confidential
   ```

   - **Only this entry.** With other models registered, cedar may give a run, or the plan, compaction
     and memory calls it makes along the way, to another one (see
     [Which model a run gets](../README.md#which-model-a-run-gets)). With this entry alone, every model
     call goes through pap, and if pap stops, the calls fail instead of going elsewhere. The first-run
     setup offers hosted providers; don't add one beside it.
   - **`context_window`:** set it to vLLM's `--max-model-len`. At 65,536 or less, cedar offers the model
     its reduced tool set.
   - **`multimodal`:** set it only if the served model reads images. Images pass through pap and the
     gateway unchanged.

5. **Speech and pictures** (cedar 0.15 and later). Leave them `off`, which is the default, or on this
   computer (`local`). With a provider (`remote`), dictated audio, recordings and picture descriptions go
   to that provider, outside the VM (see [Speech and pictures](../README.md#speech-and-pictures)).

## What was checked with cedar

- **Tool calls.** `tools`, `tool_choice` and `reasoning_effort` pass through the gateway and pap.
  `tool_calls` and the model's reasoning come back, and a turn that returns a tool's result gets a
  correct answer.
- **Runs.** These runs completed on cedar 0.14 and 0.15, with cedar in Docker and directly on a macOS host:
  - runs with sandbox tools (`write_file`, `bash`, `run_python`);
  - a weather forecast;
  - a PDF report;
  - a continuation of an earlier run;
  - a run with an image attached.
  - The model was listed through pap when it was registered.
- **Long prompts.** Four requests of about 89,000 prompt tokens each, sent at once, all completed in
  41 seconds. That was Qwen3.8-27B in BF16 on one H100 with `--max-model-len 131072 --max-num-seqs 4`.
- **Receipts.** Every chat response carried a receipt, and pap's audit of each one passed: the
  signature, the hash of what went over the wire, and that the gateway served it directly.
- **A reboot.** After the VM was reset, cedar's calls failed (`502` from pap) until the model was back,
  about 7 minutes later. They never went elsewhere. The VM attested a new keyset with the same TLS key,
  pap verified it again by itself (`identity_renewed`), and calls went through again.
- **Refusals.** pap and a client-side check each refused:
  - a wrong compose hash;
  - a TLS man-in-the-middle that relayed the VM's genuine attestation but presented its own key;
  - a plain-HTTP relay that passed on the VM's genuine attestation.
- **A receipt that fails.** With a test copy of the compose whose TLS front changed each answer after
  the gateway signed it, pap verified that VM (its hash was the one pap was given) and relayed, and its
  audit of every answer's receipt failed (`receipt-4`: the hash of what arrived differs from the
  receipt's). pap kept relaying the next calls. Given the reviewed compose's hash instead, pap refused
  that VM before relaying anything.

## What it does and doesn't protect

It protects the inference hop. What cedar sends the model, and what the model answers, are readable
only inside a VM that runs the reviewed compose, on hardware whose quote verifies, with the GPU in CC
mode. They are not readable by the cloud provider, the network, or the VM's operator outside the TEE,
within the TDX and H100 confidential-computing threat model.

It does not protect:

- **The cedar host.** Conversations, memory, records, attachments, the sandboxes and integration tokens
  live there in the clear, as without a confidential model.
- **What tools send elsewhere.** Web search, fetching pages, the weather, Gmail, Calendar, Drive, Slack,
  the browser and community tools reach their own services from the cedar host.
- **Metadata.** Timing, sizes, the model's name and the cedar host's address are visible on the way.
- **Availability**, or side channels.
- **An answer that fails its receipt check.** pap checks each answer's receipt after it has delivered
  the answer. pap 0.12.2 then reports a failure in its event log (`--json-events`) and on its control
  listener (`GET /receipts`, with `--control`), but keeps relaying later calls. Watch for failures,
  and stop sending to the model until you know why one failed.

How much the attestation proves also depends on what is checked beyond pap. pap checks the TDX quote,
the binding of the keyset to its nonce, the compose and the TLS key. It checks the quote's signatures
against Intel's root certificate, which it carries itself. But pap 0.12.2 fetches the reference data
for that check from Phala's caching service (`pccs.phala.network`), and has no option to use Intel's
own: which firmware is current, and what was revoked. That service can't forge a quote, but it could
serve older, still validly signed data, and so hide that a platform is out of date or revoked. A
verifier that asks Intel's service (`api.trustedservices.intel.com`) directly closes that gap. Platform evidence needs a verifier
of its own, such as a cloud vTPM's measurement of the booted OS image. On dstack, the GPU's attestation
runs when the VM boots and is recorded in the quote's measurements, so it says how the GPU was set up
at boot.
