![cedar](docs/assets/readme-header.png)

# Cedar

A backend service in Rust for running LLM agents against any OpenAI-compatible server (built for DeepSeek V4 on a local vLLM). Clients submit a task over HTTP, cedar runs the agent loop in the background, and clients follow progress live (Server-Sent Events), cancel, or read the result later. Every run's tools execute inside their own Docker container, or, when an admin turns it on, an [OpenShell](https://github.com/NVIDIA/OpenShell) sandbox whose policy decides which program may reach which host.

## How it works

1. `POST /v1/runs` stores a `queued` run and returns `202`.
2. When a slot is free (`MAX_CONCURRENT_RUNS`), the run starts: cedar creates a sandbox container for it (or resumes the one its conversation kept, see [Continuing a run](#continuing-a-run)) and runs the agent loop.
3. The loop sends the conversation, system prompt, and tool definitions to the LLM server's chat-completions API. The reply is scanned for content blocks:
   - `text` is collected as the answer.
   - `tool_use` (a tool call) is executed in the run's sandbox and the result is sent back as a `tool_result`. Errors are returned to the model with `is_error: true` so it can recover.
4. If the stop reason is `tool_use`, go back to step 3. Otherwise the run is `completed` with the text of the last turn.
5. The run ends in exactly one terminal state: `completed`, `failed`, or `cancelled`. A completed run's sandbox is kept for the conversation's next run; otherwise it is destroyed.

Runs, the full conversation, and an append-only event log are stored in SQLite. A run gives up with `failed` after `max_turns` round trips (capped by `MAX_TURNS_CAP`) or `RUN_TIMEOUT_SECS` of wall-clock time.

## Quick start

You need a recent Rust toolchain, Docker, and an OpenAI-compatible LLM server. cedar defaults to a local [vLLM](https://docs.vllm.ai) serving DeepSeek V4:

```sh
# 0. Start vLLM (vLLM 0.20 or newer; see the vLLM recipe for flags that suit your GPUs:
#    https://recipes.vllm.ai/deepseek-ai/DeepSeek-V4-Flash)
vllm serve deepseek-ai/DeepSeek-V4-Flash --trust-remote-code --tokenizer-mode deepseek_v4 \
  --tool-call-parser deepseek_v4 --enable-auto-tool-choice --reasoning-parser deepseek_v4
```

The tool-call flags are required: without them the model's tool calls come back as plain text and the agent can't act. Check the registered model name with `curl localhost:8000/v1/models`; you register it with cedar in step 3.

```sh
# 1. Build the image the agent's tools run in
docker build -t cedar-sandbox sandbox/

# 2. Start the server (it listens on 127.0.0.1:8080 by default). The key is also an admin key,
#    so it may register models.
export CEDAR_API_KEYS=$(openssl rand -hex 24) CEDAR_ADMIN_KEYS=$CEDAR_API_KEYS
cargo run --release

# 3. In another shell: register the vLLM server as a model (cedar checks the address by listing
#    its models first), then start a run and follow it
KEY=<the key you generated>
curl -s -X PUT -H "Authorization: Bearer $KEY" -H 'content-type: application/json' \
     -d '{"base_url": "http://localhost:8000/v1", "model": "deepseek-ai/DeepSeek-V4-Flash",
          "reasoning_levels": ["none", "low", "high", "max"]}' \
     localhost:8080/v1/admin/models/deepseek
curl -s -H "Authorization: Bearer $KEY" -H 'content-type: application/json' \
     -d '{"prompt": "write hello.py that prints the first 10 primes, run it, and show the output"}' \
     localhost:8080/v1/runs
curl -N -H "Authorization: Bearer $KEY" localhost:8080/v1/runs/<id>/events
```

The chat UI does the same under Settings → Models (see [Models](#models)). Until a model is registered, `POST /v1/runs` answers `409`. `GET /readyz` tells you whether the database, Docker (including the sandbox image) and, when sandboxes run on OpenShell, its gateway are usable, and how many models are registered. See `.env.example` for every setting.

## API

All `/v1` routes need `Authorization: Bearer <key>`. Errors are `{"error": {"code": "...", "message": "..."}}`.

| Route | What it does |
| --- | --- |
| `POST /v1/runs` | Start a run. Body: `{"prompt", "model"?, "reasoning"?, "system"?, "max_turns"?, "parent_id"?, "tools"?, "skills"?, "attachments"?, "plan"?, "interactive"?, "hold_writes"?, "locale"?, "timezone"?, "import_attachments"?, "private"?, "guide"?, "guide_display"?, "operate"?, "callback_url"?, "callback_secret"?}`. Returns `202` with the run. `429` if the key already has `MAX_ACTIVE_RUNS_PER_KEY` queued or running. See [Models](#models) for `model` and `reasoning`, [Choosing tools](#choosing-tools) for `tools`, [Skills](#skills) for `skills`, [Attachments](#attachments) for `attachments` and `import_attachments`, [Plans and approvals](#plans-and-approvals) for `plan` and `interactive`, [The outbox](#the-outbox) for `hold_writes`, [Languages](#languages) for `locale`, [Time zones](#time-zones) for `timezone`, [Private runs](#private-runs) for `private`, and [Being told when a run ends](#being-told-when-a-run-ends) for the callback. |
| `GET /v1/runs` | Your runs, newest first. Query: `status`, `limit` (max 100), `before` (a run id; use `next_before` from the previous page). |
| `GET /v1/runs/{id}` | Status, `model_id`, `model`, `reasoning`, `turns`, `final_text`, `stop_reason`, `error`, token `usage`, `callback_url`, timestamps, and `noting`: whether what a completed run learned is still being saved to [memory](#memory). |
| `GET /v1/runs/{id}/messages` | The stored conversation, as content blocks (`text`, `tool_use`, `tool_result`, and `image` / `document` for [attachments](#attachments), base64 included). A `tool_result`'s `content` is a string, or for a call that answered with images (the [`computer`](#the-computer)'s screenshot, a [saved action](#actions)'s pictures, whose blocks carry `"reference": true`) a list of a `text` block and the `image` blocks. |
| `GET /v1/runs/{id}/trace` | Everything the run sent to the model and got back, for debugging: `{run, system, tools, messages, calls, events}`. `system` and `tools` are the system prompt (with cedar's notes) and tool definitions the agent's calls were sent, `memory_note` (`{start, end}`, byte offsets into `system`, or `null`) where the user's memories sit in it, so a client passing the prompt on can cut exactly that, and `memory` what was shown there and why (the `memory.recalled` event's data, or `null`); `messages` the conversation as in `/messages`, with attached files' base64 replaced by their size (`source.bytes`); `calls` one entry per model call, `{seq, turn, purpose, request, response, error, started_at, duration_ms}`, where `purpose` is `agent`, `plan` or `memory` (the call at the end of the run that notes what it learned, see [Memory](#memory)), an agent call's `request` is `{model, max_tokens, reasoning_effort, message_count}` (it was sent the first `message_count` messages) and a planning or memory call's also has its own `system`, `tools` and `messages`, and `response` is `{content, stop_reason, usage, reasoning}` (`null`, with `error`, when the call failed); `events` the run's event log. `system`, `tools` and `calls` are empty for runs from before traces were kept. |
| `GET /v1/runs/{id}/events` | Server-Sent Events. Replays from the beginning, then follows live, and closes after the run's last event. |
| `POST /v1/runs/{id}/cancel` | Ask a queued or running run to stop. Returns `202`; the run reaches `cancelled` shortly after. `409` if it already finished. |
| `POST /v1/runs/{id}/plan` | Agree to the plan an interactive run is waiting on: `{"steps": [{"id", "title"}, ...]}` (1–12, edited, reordered, added or removed as you like). Returns `202`; `409` if the run isn't waiting for its plan. |
| `POST /v1/runs/{id}/approvals/{approval_id}` | Answer an `approval.required` event: `{"decision": "allow" \| "allow_always" \| "deny"}`. Returns `202`; `409` if the run isn't waiting for that approval. |
| `POST /v1/runs/{id}/guide/{step_id}` | Answer a `guide.step` event of a [guide run](#showing-the-user-how): `{"answer": "done" \| "stuck", "note"?}` (`note`, at most 300 characters, says why the user is stuck). Returns `202`; `409` if the run isn't waiting for that step. |
| `GET /v1/held` | What waits in your [outbox](#the-outbox): the calls runs wanted to make but held for you, newest first, `{held: [{id, run_id, call_id, tool, input, reason, why, status, edited, output, created_at, decided_at}]}`. `?status=` narrows it to `pending`, `sent`, `failed`, `unknown` (an MCP call cut off while it was sent, which goes again only with `force`), `discarded` or `sending`, `?run_id=` to one run. |
| `GET /v1/held/{id}` | One held call. `404` if it isn't yours. |
| `POST /v1/held/{id}` | Decide about a held call: `{"decision": "approve" \| "discard", "input"?}`. `approve` makes the call now, as it was written or with the `input` you give instead, and returns it as `sent` (with the tool's `output`) or `failed` (with its error; it can be approved again). No model is involved. `409` once it was sent or discarded, or when its tool is gone (the account was disconnected). |
| `GET /v1/events` | Server-Sent Events: every run of the key that ends, as it ends (with `?users=all`, from a [service key](#acting-for-users), every user's too). Replays from `?after=<id>` or the `Last-Event-ID` header, then follows live, and never closes on its own. See [Being told when a run ends](#being-told-when-a-run-ends). |
| `GET /v1/runs/{id}/files` | The regular files in the run's workspace: `{workspace_id, files: [{path, size, modified_at}], truncated}`. Sorted by path, at most 1000 entries; `.git`, `.local`, `.cache`, `.venv`, `venv`, `node_modules` and `__pycache__` are skipped. `404` once the workspace has expired. |
| `GET /v1/runs/{id}/files/{path}` | Download one file as an attachment (`Content-Type` from the extension, `Content-Disposition` with the file name). `path` is relative to `/workspace`; `400` if it contains `..`, `404` if there is no such file or the workspace has expired. Files over 32 MiB are refused. |
| `DELETE /v1/runs/{id}` | Delete a finished run with its messages and events. `409` while it is still active. |
| `POST /v1/compact` | Turn a conversation into one self-contained prompt (see [below](#compacting-a-run-into-a-prompt)). Body: `{"run_id"}` or `{"transcript"}`, plus `"model"?`. Returns `{prompt, model, model_id, usage}`. |
| `GET /v1/tools` | The tool groups a run can choose from, with the tools this server offers in each, and why a group has none: `{groups: [{id, label, available, reason?, tools: [{name, description, writes, pollable, off}]}], sources}`. `off` marks a tool the key's owner [switched off](#external-requests). `pollable` marks the tools that can be [called outside a run](#calling-a-tool-outside-a-run), and `sources` lists what else can (`url`, unless `WEB_FETCH` is off). Each admin's MCP server is a group `mcp:<id>` with `parent: "mcp"`; `sign_in: true` marks one an admin has to [sign cedar in to](#mcp-servers), never signed in or no longer. |
| `GET /v1/skills` | The server's [skills](#skills): `{enabled, turned_off, skills: [{name, description, version, author, license, compatibility, requires, files: [{path, bytes}], source}], limits: {named_per_run}}`; `enabled` is whether there is a folder of skills, `turned_off` whether `SKILLS=off`. An admin key also gets `dir`, the folder in use (or `null`), and `left_out: [{folder, reason}]`, the folders in it that can't be used |
| `GET /v1/skills/{name}` | One skill as listed, with its `instructions` |
| `PUT /v1/skills/{name}` | `{"enabled": bool}`: switch a skill on or off for the key's owner (the user, when the chat acts for one). A skill that is off isn't listed in their runs' prompts and can't be read with `skill`, unless a run names it. Each skill in `GET /v1/skills` carries `enabled` for the caller |
| `POST /v1/tools/{name}/call` | Call one pollable tool, or the `url` source, without starting a run: `{"input": {...}}` → `{output, is_error, json?, truncated}`. `400` for a tool that isn't pollable, `404` for one that isn't offered. See [Calling a tool outside a run](#calling-a-tool-outside-a-run). |
| `GET /v1/tools/off` | The tools the key's owner switched off: `{tools: [name, ...]}`. |
| `PUT /v1/tools/{name}/off` | `{"off": bool}`: switch a tool off, or back on, for the key's owner (the user, when the chat acts for one). A tool that is off is not offered to their runs, whatever a run or an agent selects, and can't be called with `POST /v1/tools/{name}/call` (`404`). `404` for switching off a tool the server doesn't offer, `400` for one of the sandbox tools; switching back on always works. Returns `{name, off}`. See [External requests](#external-requests). |
| `GET /v1/egress` | What cedar sent to outside APIs for the key's owner, newest first: `{calls: [{id, tool, tool_off, api, host, method, url, request, status, response, error, started_at, duration_ms, run_id}], next_before, recording, keep_days}`. `?limit=` (50, at most 200) and `?before=` (the `next_before` of the page before; `null` on the last page). See [External requests](#external-requests). |
| `DELETE /v1/egress` | Forget that list. `204`. Tools that were switched off stay off. |
| `GET /v1/models` | The registered models a run can name, in picker order: `{models: [{id, label, model, reasoning_levels, default_reasoning, multimodal, max_tokens, context_window, is_default, price}], model_selection}` (see [Models](#models)). `model_selection` is whether users choose the model themselves; off, cedar chooses for a run that names none (see [Which model a run gets](#which-model-a-run-gets)). |
| `GET /v1/defaults` | What a run gets when it doesn't say: `{model, model_id, model_selection, system, locale, locales, max_turns_cap, plan, tool_approvals, guide}` (`guide` is whether this cedar can start [guide runs](#showing-the-user-how); `model` and `model_id` are `null` until a model is registered; `model_selection` is whether users choose the model, see [Which model a run gets](#which-model-a-run-gets); `tool_approvals` is whether any calls can need approval, `always_allow_after` how many plain "allow" answers it takes before "always allow" is offered), plus the `attachments` limits (`{max_count, max_bytes, max_total_bytes, media_types, max_image_side}`) the `memory` limits (`{max_items, max_chars, max_profile_chars, budgets: {facts, episodes, procedures}, recall_tokens}`, or `null` with `MEMORY=off`), and the `records` limits (`{max_sets, max_items, max_record_chars, max_batch, import_attachments}`, or `null` with `RECORDS=off`). |
| `POST /v1/runs/{id}/feedback` | Your verdict on a finished run: `{"rating": "up" \| "down" \| null}`. Promotes or archives what the run learned (see [Memory](#memory)); returns `{rating, archived}`. `409` while the run is still going. |
| `GET /v1/memory` | What your runs remember about you, oldest first: `{items: [...], profile, limits}`. Each item is `{id, short_id, kind, text, subject, relation, topics, source, support, hedged, sensitive, pinned, mentions, meta, run_id, valid_from, valid_until, created_at, updated_at, superseded_by, archived_at, recall_count, last_recalled_at}`; `?kind=fact,episode` narrows it, `?archived=true` lists the archive (superseded, expired and forgotten rows) instead, `?q=` searches. `run_id` is the run that saved it, `null` for one added by hand or once that run is deleted. See [Memory](#memory). |
| `POST /v1/memory` | Remember something by hand: `{"text", "kind"?, "pinned"?, "valid_until"?, "subject"?, "relation"?, "topics"?}`. Returns `201` with the item, or `200` with the existing one when the same thing is already remembered. `409` with `MEMORY=off`; `400` for empty text, more than 500 characters, a kind that isn't `fact`, `preference`, `instruction` or `temporary`, or text that looks like a secret or an identifier. |
| `GET /v1/memory/{id}` | One memory. `404` if it isn't yours. |
| `PATCH /v1/memory/{id}` | Change one: `{"text"?, "kind"?, "pinned"?, "archived"?, "valid_until"?, "topics"?}`. Archiving takes it out of every prompt and keeps it; `archived: false` restores it. Returns the item. |
| `GET /v1/memory/{id}/history` | Its versions (the chain it superseded, oldest first, ending in itself) and audit rows: `{versions: [...], ops: [{id, memory_id, op, actor, at, before, after}]}`, where `op` is `add`, `update`, `supersede`, `merge`, `archive`, `restore`, `expire`, `rollup`, `pin`, `unpin` and `actor` a run id, `user` or `consolidation`. |
| `DELETE /v1/memory/{id}` | Forget one memory for good, with its history. `204`; `404` if it isn't yours. |
| `DELETE /v1/memory` | Forget everything your runs remember, the profile and the history included. `204`. |
| `GET /v1/memory/profile` | The profile: `{profile: {text, user_edited, updated_at}}` or `{profile: null}`. |
| `PUT /v1/memory/profile` | Write the profile by hand: `{"text"}` (at most 1,600 characters; empty clears it). It then stays as written and the consolidation pass leaves it alone. |
| `POST /v1/memory/export` | Everything, for a backup or a move to another server, as one encrypted file: `{"passphrase"}` (at least 8 characters) → the file, `application/age`. It is `{version: 2, profile, items}` (active and archived rows) encrypted to the passphrase in the [age](https://age-encryption.org) format, ASCII-armored, so `age -d` opens it too. There is no export that isn't encrypted (`GET` answers `405`). |
| `POST /v1/memory/import` | Bring an export back: `{"encrypted": <the file's text>, "passphrase"}` → `{added, archived}`. Active rows are remembered as if said again (what is already remembered isn't doubled), with their pins, sources, counters and dates; archived and superseded rows go back into the archive, a replaced row pointing at what replaced it; the profile is written when there is none. The same file twice changes nothing. `400` for a wrong passphrase or a file that isn't an export; `409` with `MEMORY=off`. A plain `{profile, items}`, as exports were before they were encrypted, is still taken. Up to 32 MiB. |
| `GET /v1/memory/graph` | Memory as a network: `{nodes, edges, total, left_out}`. Each node is a memory as in `GET /v1/memory`, plus its `rank` (how much it weighs in recall) and `degree`; each edge is `{source, target, kind, weight, topics?}`, with `kind` one of `conversation` (saved by the same run), `topic` (shared tags, listed in `topics`; `weight` is how many), `recalled` (shown together to a run because its request called for both; `weight` is how often), and `superseded` or `merged` (from the old row to the one that replaced it). Active rows only; `?archived=true` adds archived and superseded ones. At most `?limit=` nodes (300; up to 1,000), the highest-ranked, with the rest counted in `left_out`. See [Memory](#memory). |
| `GET /v1/records` | The record sets your runs keep for you, oldest first: `{sets: [{id, name, description, key_fields, health_data, count, columns, created_at, updated_at}], limits: {max_sets, max_items, max_record_chars, max_batch}}`. See [Records](#records). |
| `GET /v1/records/{name}` | One set with all its records, oldest first: `{set, records: [{id, key, data, run_id, created_at, updated_at}]}`. `run_id` is the run that saved the record last, `null` for one uploaded by hand or once that run is deleted. `404` if it isn't yours. |
| `POST /v1/records/{name}` | Save records by hand, as `records_save` would: `{"records": [{...}, ...], "description"?, "key"?, "health_data"?}`. A weekly export can go straight in this way. Returns `201` with `{set, added, updated}` when the set is new, else `200`. `409` when the set or the limit is full or `RECORDS=off`; `400` with the reason for a bad name, record or key. |
| `DELETE /v1/records/{name}` | Delete one set with its records. `204`; `404` if it isn't yours. |
| `DELETE /v1/records` | Delete every set your runs keep. `204`. |
| `GET /v1/actions` | What you showed the agent how to do, oldest first: `{actions: [{id, name, title, summary, site, app, runs_on, frames, steps, secrets: [{name, label, saved}], source, uses, last_used_at, created_at, updated_at}], limits, recording: {video, frames, video_types}, secrets, enabled, browser}`. `recording` says what a registered model can watch, `secrets` whether a password can be kept (`CEDAR_SECRET_KEY`). See [Actions](#actions). `app` is the application an action happens in, `runs_on` what it is carried out with (`browser`, `computer`, or `own_computer`), and `frames` what each picture kept with it shows. The reply also says what the `computer` tool works here (`computer`: `container`, `own`, or `null`). |
| `POST /v1/actions/draft` | Turn a screen recording into steps: `{"goal"?, "frames"?: [{at_ms, media_type, data}], "video"?: {media_type, data}, "duration_ms"?, "model"?, "locale"?}` (base64; up to 40 frames of 1 MB, 12 MB in all, and a 16 MB WebM or MP4). One model call, which saves nothing: `{draft: {title, summary, site, steps, secrets: [{name, label}], notes}, model, model_id, watched: "video" \| "frames", usage}`. `409` when no registered model takes what was sent, `502` when the model's reply holds no steps. The draft also carries `app`, `runs_on` and, when the model was shown frames, `frames`: `[{frame, shows}]`, up to 6 of the recording's frames (numbered from 1) worth keeping as pictures. |
| `POST /v1/actions` | Save an action: `{"title", "summary"?, "site"?, "app"?, "runs_on"?, "steps": ["..."], "secrets"?: [{name?, label?, value?}], "source"?, "frames"?: [{shows, media_type, data}]}`. A secret with a `value` is stored encrypted and needs a `site`; its value is never returned. `201` with the action; `409` at 200 actions or without `CEDAR_SECRET_KEY` for a value. `runs_on` left out is `browser`, or `own_computer` for an `app` without a `site`. Up to 6 `frames` (JPEG, PNG or WebP, base64) are made small and kept as pictures; the body may be up to 10 MB. |
| `GET /v1/actions/{id}`, `PUT /v1/actions/{id}`, `DELETE /v1/actions/{id}` | One action; change it (the same body: a secret sent without `value` keeps its saved one, one left out is forgotten; the `name` stays); delete it with its secrets (`204`). `404` if it isn't yours. On a `PUT`, `frames` left out keeps the pictures and `[]` removes them. `GET /v1/actions/{id}/frames` returns them: `{frames: [{shows, media_type, data}]}`. |
| `GET /v1/speech` | [Speech to text](#speech-and-pictures): `{mode, state, enabled, remote, local, storage, leaves_computer, private_runs, max_seconds, tool, tool_max_seconds}`. `mode` is `off`, `local` or `remote`, as for pictures; `state` is that of the choice: `off`, `installing`, `ready`, `failed` (with `error`) or `unsupported` (off, on a computer with no speech program). `remote` is `{base_url, model, host, key_saved, leaves_computer}` (never the key); `local` is the model for this computer, `{state, installed, custom, model, runtime, download_bytes}` and while it downloads `step`, `got` and `total`. Its fields are also at the top, as clients before providers read them. |
| `POST /v1/speech/transcribe` | Write down a dictated recording. The body is a WAV file (16-bit PCM, at most two minutes); the answer is `{"text"}`, empty for silence. `409` while speech to text is off or still downloading, `502` when the speech program or the provider failed. |
| `PUT /v1/admin/speech`, `DELETE /v1/admin/speech` | Admin: choose where recordings are written down, `{"mode": "off" \| "local" \| "remote", "base_url"?, "model"?, "api_key"?}` as for pictures (`{"enabled": true \| false}`, as older clients send it, is `local` or `off`). A provider is asked for its models before anything is saved; `202` when choosing `local` starts a download. `DELETE` removes what was downloaded for this computer (and turns speech to text off if that was the choice). |
| `GET /v1/tts` | [Text to speech](#speech-and-pictures): `{mode, tool, storage, remote, local, voice, private_runs}`, as `/v1/images`. `voice` is the one used when the agent names none; `remote` also has the `voice` saved for it, and `local` the `voices` there are. |
| `POST /v1/tts/speak` | Read a text to a person, a piece at a time: `{"text", "piece"?, "voice"?, "language"?}` with up to 60,000 characters. The answer is a WAV file of piece `piece` (from 0; about 20 seconds each), with the number of pieces in the `x-speech-pieces` header. Without `language`, the model on this computer goes by the language the text is in. `409` while text to speech is off or still downloading, `502` when the program or the provider failed. |
| `PUT /v1/admin/tts` | Admin: choose where text is read aloud, `{"mode": "off" \| "local" \| "remote", "voice"?, "base_url"?, "model"?, "api_key"?}`. A provider is asked for its models before anything is saved. An empty `voice` goes back to the place's own first one. `202` when choosing `local` starts a download. |
| `DELETE /v1/admin/tts/local` | Admin: delete the text-to-speech model that was downloaded for this computer (and turn `local` off). |
| `GET /v1/images` | [Image generation](#speech-and-pictures): `{mode, tool, storage, remote, local, private_runs}`. `mode` is `off`, `local` or `remote`; `remote` is `{base_url, model, host, key_saved, leaves_computer}` (never the key); `local` is the state of the model for this computer, shaped like `/v1/speech`. |
| `PUT /v1/admin/images` | Admin: choose where pictures are made, `{"mode": "off" \| "local" \| "remote", "base_url"?, "model"?, "api_key"?}`. A provider is asked for its models before anything is saved. `202` when choosing `local` starts a download. |
| `DELETE /v1/admin/images/local` | Admin: delete the image model that was downloaded for this computer (and turn `local` off). |
| `GET /v1/admin/models` | Admin: every registered model with its `base_url`, whether an `api_key_set`, and the `listed_models` its server reported when it was last checked, plus `storage`, whether a key can be saved at all (`CEDAR_SECRET_KEY`). Never returns a key. |
| `POST /v1/admin/skills` | Admin: write a new [skill](#skills) into the skills folder, `{"name", "description", "instructions"}` (the instructions in Markdown): a folder `name` with a `SKILL.md`, checked like one read from the folder. `201` with the skill as `GET /v1/skills/{name}` gives it; `409` if a folder of that name is there, `400` with no skills folder or while `SKILLS` is off. Runs have it from the next one on |
| `PUT /v1/admin/skills/{name}` | Admin: a skill's new `{"description", "instructions"}`. Only those change: its other frontmatter (license, metadata) and its files are kept, and `SKILL.md` is replaced in one step. `404` for a skill that isn't in the folder, a symlinked folder included |
| `DELETE /v1/admin/skills/{name}` | Admin: delete a skill. Its folder is moved, files and all, to `.deleted/<name>-<unix ms>` in the skills folder, where skills aren't read from, so it can be got back by moving it out again. Returns `{name, deleted, kept}`, `kept` being where it went |
| `GET` / `PUT /v1/admin/settings` | Admin: server-wide settings, `{"max_image_side", "sandbox_idle_minutes", "sandbox_runtime", "run_timeout_secs", "model_selection", "computer_runtime", "skills_dir"}`. `max_image_side` is the longer side, in pixels, attached images are downscaled to (256–8192; default 1568, see [Attachments](#attachments)). `sandbox_idle_minutes` is how long a conversation's sandbox keeps running after a run before it is paused (0–1440; default 10, see [Continuing a run](#continuing-a-run)). `sandbox_runtime` is what runs new sandboxes: `docker` (default) or `openshell` (see [OpenShell sandboxes](#openshell-sandboxes-opt-in)), refused on Windows, while [encryption](#encryption-at-rest) is on, and when the OpenShell gateway doesn't answer. `run_timeout_secs` is the longest a run may take, time spent waiting for the client not counted (60–86400; default `RUN_TIMEOUT_SECS`), from the next run. `model_selection` is whether users choose the model of a run (`true`) or cedar does (`false`, the default; see [Which model a run gets](#which-model-a-run-gets)). `computer_runtime` is what the [`computer`](#the-computer) tool works, `docker` (a desktop in a container) or `native` (the computer cedar runs on; see [The user's own computer](#the-users-own-computer)), from the next run; unset it is `COMPUTER_RUNTIME`, and it is refused while `COMPUTER` is off, for `native` on a cedar built without the driver, and for `docker` when the image is missing. `skills_dir` is the folder cedar reads [skills](#skills) from, in place of `SKILLS_DIR`, from the next run: an absolute path to a folder on the server, refused while `SKILLS` is off. A field left out of a `PUT` keeps its value; `null` goes back to the default. Returns `{max_image_side, sandbox_idle_minutes, sandbox_runtime, run_timeout_secs, model_selection, computer_runtime, computer_enabled, native_computer_supported, openshell_supported, openshell_blocked_by_encryption, skills_dir, defaults}`. |
| `POST /v1/admin/server-models` | Admin: the models a server lists, before registering one (`{"base_url", "api_key"?, "id"?}`). Without an `api_key`, the saved key of the registered model `id` is used, if any. Returns `{"base_url", "models"}` with the address as it would be stored and the names sorted; saves nothing. |
| `GET /v1/admin/models/{id}/stats` | Admin: what the model's server reports about itself, read now from `/metrics` beside its API with the model's key. A llama.cpp server started with `--metrics` (the one `cedar-llama` and the desktop app run always is) gives `{"available": true, "server": "llama.cpp", "generated_tokens", "generation_tokens_per_second", "prompt_tokens", "prompt_tokens_per_second", "requests_processing", "requests_deferred", "max_context_tokens"}`, the speeds being averages since it started; any other server gives `{"available": false}`. `404` for a model that isn't registered. |
| `PUT /v1/admin/models/{id}` | Admin: register a model or change it (`{"base_url", "model", "label"?, "api_key"?, "reasoning_levels"?, "default_reasoning"?, "multimodal"?, "detect_images"?, "images_hint"?, "max_tokens"?, "context_window"?, "is_default"?, "price"?}`; checked by listing the server's models first). An absent `api_key` keeps the saved one, `""` removes it; absent `label`, `reasoning_levels`, `default_reasoning`, `multimodal`, `max_tokens` and `price` keep what is saved, and `"price": null` removes the price. An absent `context_window` keeps the saved one, or for a new entry (or a changed model or address) asks the server; `null` asks it again. With `"detect_images": true` and no `multimodal`, cedar works out whether the model reads images, once: from `images_hint` if given, else by sending the model one small image (answered: yes; refused: no); an entry whose model and address are unchanged keeps its value. The reply then carries `images_checked` (`list`, `tested`, or `failed` when the model could not be asked and was saved as text only). Returns the entry as `GET /v1/admin/models` shows it. |
| `DELETE /v1/admin/models/{id}` | Admin: forget the model and its key. If it was the default, the first remaining entry becomes the default. Runs on it fail at their next model call. |
| `GET /v1/admin/integrations` | Admin keys only (see [Integrations](#integrations)): the engine `web_search` uses (`web_search.engine`: `searxng`, `linkup`, `brave` or `null`), whether a SearXNG instance (`searxng`, with its `url`), a Linkup key, a Brave Search key, a Best Buy key, a SerpApi key and a Slack bot token are set (`slack`, with the workspace a saved token belongs to), the Slack app people connect their own accounts through (`slack_accounts`), a Google OAuth client is set up (`google.client`, with its `client_id`) and a Google account connected, and where from (`bestbuy` also says whether `PRODUCTS` is on, `serpapi` whether `FLIGHTS` is, `slack` whether `SLACK` is). Never returns a secret. |
| `PUT /v1/admin/integrations/web-search` | Admin: choose the engine `web_search` uses (`{"engine"}`: `searxng`, `linkup` or `brave`), `400` for one that isn't set up. See [Integrations](#integrations). |
| `PUT` / `DELETE /v1/admin/integrations/searxng` | Admin: save the address of a SearXNG instance (`{"url"}`, such as `http://localhost:8888`; checked with one search first) or remove it. |
| `PUT` / `DELETE /v1/admin/integrations/linkup` | Admin: save a Linkup key (`{"api_key"}`; checked with one search first) or remove it. |
| `PUT` / `DELETE /v1/admin/integrations/brave` | Admin: save a Brave Search key (`{"api_key"}`; checked with one search first) or remove it. |
| `PUT` / `DELETE /v1/admin/integrations/bestbuy` | Admin: save a Best Buy key (`{"api_key"}`; checked with one small product search first), which adds Best Buy's catalog to `search_products`, or remove it. |
| `PUT` / `DELETE /v1/admin/integrations/serpapi` | Admin: save a SerpApi key (`{"api_key"}`; checked against SerpApi's account endpoint first, which costs no search), which turns `search_flights` on, or remove it. |
| `PUT` / `DELETE /v1/admin/integrations/slack` | Admin: save a Slack app's bot token (`{"api_key"}`; checked with Slack's `auth.test` first), which turns the `slack_*` tools on, or remove it. See [Slack](#slack). |
| `PUT` / `DELETE /v1/admin/integrations/slack/client` | Admin: save the Slack app people connect [their own accounts](#your-own-slack-account) through (`{"client_id", "client_secret"}`; checked with Slack first) or remove it. Removing it, or saving a different app, disconnects every account. |
| `PUT` / `DELETE /v1/admin/integrations/google/client` | Admin: save the Google OAuth client "Connect Google" goes through (`{"client_id", "client_secret"}`; checked against Google's token endpoint first) or remove it, which also disconnects the account it connected. Saving a different client disconnects the account too. |
| `POST /v1/admin/integrations/google/authorize` | Admin: start connecting a Google account. Body `{"redirect_uri"}`; returns `{url}` to send the browser to. `409` until a client is set up. |
| `POST /v1/admin/integrations/google/callback` | Admin: finish it with the `{"state", "code"}` Google sent to the redirect URI. Returns `{account}`. |
| `DELETE /v1/admin/integrations/google` | Admin: disconnect the Google account. |
| `POST /v1/admin/integrations/google/accounts/authorize` | Admin: start connecting [another Google account](#several-google-accounts) of the server's. Body `{"redirect_uri", "label", "client_id"?, "client_secret"?}`, or `{"redirect_uri", "id"}` to sign in to one again; returns `{url}`. It finishes at the same callback. `409` when the name or the account is taken. |
| `DELETE /v1/admin/integrations/google/accounts/{id}` | Admin: disconnect one of them. |
| `GET /healthz`, `GET /readyz` | Liveness, and readiness (database + Docker, and the OpenShell gateway when sandboxes run on it). No auth. |

A run belongs to the key that created it. Anyone else gets `404`.

### Acting for users

A service that has users of its own in front of cedar (cedar-chat with [more than one
person](chat/README.md#users) on it) names the user each request is for in an `X-Cedar-User`
header, a UUID. Everything the request reads and writes is then that user's instead of the key's:
runs and their traces, [memory](#memory), [records](#records), always-allowed approvals, the limit
on active runs. Only a key listed in `CEDAR_SERVICE_KEYS` may send the header (`403` from any
other, `400` when it isn't a UUID); without it, such a key acts as itself, like any other. Users
are filed under the UUID alone, so they keep what is theirs when the service's key is replaced, and
every service key can act for every user. A service key also gets one stream of all of them:
`GET /v1/events?users=all` carries its own finished runs and every user's.

A user's runs never act for the server's Google account (the one an admin connects, or
`GOOGLE_REFRESH_TOKEN`): that one is for the keys' own runs. Each user connects an account of
their own, through the same OAuth client, and until they have, their runs are offered no Gmail,
Calendar, Drive, Sheets, Slides or Tasks tools and `GET /v1/tools` lists those groups as unavailable to them:

| Route | What it does |
| --- | --- |
| `GET /v1/google` | The caller's own account: `{available, reason, services, connected, account?, scopes?, missing_scopes?, server}`. `available` is whether one can be connected here (the Google tools are on, a client is set up, `CEDAR_SECRET_KEY` is set), `reason` why not. For a key rather than a user, `server` is `true` and `connected` and `account` describe the server's account. |
| `POST /v1/google/authorize` | Start connecting: `{"redirect_uri"}` → `{url}` to send the user's browser to. `409` for a key (its account is the server's, see the admin routes) and until a client is set up. |
| `POST /v1/google/callback` | Finish with the `{"state", "code"}` Google sent to the redirect URI: `{account, own}`. The single-use `state` says whose account it is, so the service calls this as itself, without `X-Cedar-User`. A sign-in for the server's account (`own: false`) is only finished for an admin key. |
| `DELETE /v1/google` | Disconnect the user's own account. `404` when none is connected. |
| `POST /v1/google/accounts/authorize`, `DELETE /v1/google/accounts/{id}` | The same for [further accounts](#several-google-accounts) of the user's own, with the bodies of the admin routes. `GET /v1/google` lists them as `accounts` (`[{id, label, account, client_id, missing_scopes}]`), and says as `can_add` whether one can be added. |

The refresh tokens are kept like every other credential, encrypted with `CEDAR_SECRET_KEY`.
Replacing or removing the OAuth client disconnects every user's account along with the server's.

What is not per user: the registered models, the server settings, the other
[integrations](#integrations) (the search keys, and the one Slack bot token, which every user's runs
can use; a person's [own Slack account](#your-own-slack-account) is theirs alone), the personal tools in `TOOLS_DIR`, and `MAX_CONCURRENT_RUNS`, which all users share.

### Choosing tools

`tools` limits what a run can use. Each entry is a group or a single tool name:

| Group | Tools |
| --- | --- |
| `web_search` | `web_search` |
| `web_fetch` | `fetch_url`, `download_file` |
| `weather` | `weather_forecast` |
| `maps` | `show_map` |
| `recipes` | `show_recipe` |
| `transit` | `plan_trip` |
| `flights` | `search_flights` |
| `stocks` | `compare_stocks` |
| `products` | `search_products` |
| `ask_user` | `ask_user` |
| `follow_up` | `suggest_follow_up` |
| `feedback` | `report_limitation` |
| `help` | `cedar_help` |
| `memory` | `remember`, `forget`, `recall`, and what the run is shown from memory (see [Memory](#memory)) |
| `records` | `records_list`, `records_describe`, `records_save`, `records_lookup`, `records_drop`, and the list of the sets the run keeps (see [Records](#records)) |
| `browser` | `browser` |
| `computer` | `computer` |
| `gmail`, `calendar`, `drive`, `sheets`, `slides`, `tasks` | every `gmail_*`, `calendar_*`, `drive_*`, `sheets_*`, `slides_*` or `tasks_*` tool, or name single ones (`gmail_search_threads`) |
| `slack` | every `slack_*` tool, or name single ones (`slack_read_messages` to read without posting) |
| `skills` | `skill`, and the list of the server's [skills](#skills) in the prompt |
| `custom` | every [personal Python tool](#personal-tools-in-python) in `TOOLS_DIR`, or name single ones |

The sandbox tools (`bash`, the file, Python, document, PDF, and chart tools) are always included,
and `*` means every tool. Leaving `tools` out gives a fresh run every tool and a continuation its
parent's choice. The model only sees the chosen tools, a call to any other is answered as an
unknown tool, and the [note on the environment](#tools) only mentions the chosen ones. A group the
server doesn't offer right now (no search engine, say) is accepted and adds nothing, so a client's
saved choice keeps working; an unknown name is a `400`. The run's `tools` are returned with it.

### Attachments

A run's prompt can come with PDFs, Word, Excel and PowerPoint documents, CSV and JSON files, for any
model, with images, for a model registered as `multimodal` (see [Models](#models)); an image for any
other model is refused with `400`, and with audio recordings, while
[speech to text](#speech-and-pictures) is on:

```json
{"prompt": "what does the invoice say?",
 "attachments": [{"name": "invoice.pdf", "media_type": "application/pdf", "data": "<base64>"}]}
```

`media_type` is one of `image/png`, `image/jpeg`, `image/gif`, `image/webp`, `application/pdf`,
`text/csv` or `application/json`; for an Office document
`application/vnd.openxmlformats-officedocument.wordprocessingml.document` (`.docx`),
`application/vnd.openxmlformats-officedocument.spreadsheetml.sheet` (`.xlsx`) or
`application/vnd.openxmlformats-officedocument.presentationml.presentation` (`.pptx`); or for a
recording `audio/mpeg`, `audio/mp4`, `audio/x-m4a`, `audio/aac`, `audio/wav`, `audio/x-wav`,
`audio/ogg`, `audio/opus`, `audio/webm` or `audio/flac`. `data` is the file's bytes in standard
base64 (no `data:` prefix). At most 10 files per run, 20 MiB each and 32 MiB together (decoded);
the request body itself may be up to 48 MiB. Anything else is a `400` that names the file, and so
is an Office document the agent couldn't open: one that needs a password, or an older `.doc`,
`.xls` or `.ppt` under a new name.

A high-resolution photo would fill the model's prompt, so an image whose longer side is over the
server-wide `max_image_side` (1568 pixels unless an admin sets it with `PUT /v1/admin/settings`,
or in the chat UI under Settings → Server) is scaled down when the run is created. Its camera
orientation is applied, and it is re-encoded as JPEG (PNG when it has transparency) and renamed to
match, e.g. `photo.png` becomes `photo.jpg`. The smaller image is what the run stores, the
workspace holds and the model sees. Images that already fit, and ones that can't be decoded, are
kept as sent.

When the run starts, every file is saved in the workspace under `attachments/` (its name made
safe for a path, with `-2`, `-3`, ... added to repeated names), so the agent can work on it with
its tools: `read_document` for the text of a PDF or an Office document, `run_python`, and so on.
What the model sees goes in the run's opening user message, before the prompt's text:

- an image, as an `image` content block
  (`{"type": "image", "source": {"type": "base64", "media_type", "data"}, "title": name}`);
- for a `multimodal` model, the first pages of each PDF rendered as JPEG `image` blocks titled
  `name p.N`, at most 1568 pixels on the longer side and 150 dpi. `PDF_PREVIEW_PAGES` (default
  10) caps the pages across all of a run's PDFs; `0` shows none. The rendering happens in the
  sandbox (`cedar-render-pages`, `sandbox/render_pages.py`, on pypdfium2), not in cedar;
- a text block listing the saved files: where each one is, its page count, and which pages the
  model was shown, pointing it to `read_document` for the rest. A PDF that can't be rendered (a
  damaged or encrypted file, say) is listed with the reason, and the run goes on. An Office
  document is listed with its kind and a pointer to `read_document`; its pages are not shown. A CSV
  or JSON file is listed with what became of it in [records](#records): by default its rows are imported
  into a set named after the file before the model sees anything, and the line says the set, the
  counts and the key, or why it could not be imported; `"import_attachments": false` on the run
  (or `RECORDS_IMPORT_ATTACHMENTS=off` as the server's default) leaves it in the workspace only,
  for `read_file` and `run_python`. A recording is listed as audio the model can't hear, with a
  pointer to `transcribe_audio`; it is refused with `400` while speech to text is off or the
  agent has no `transcribe_audio` (`TRANSCRIPTION=off`), since nothing could be done with it.

PDFs are not sent to the model as files: OpenAI-compatible servers such as vLLM take images in a
prompt but not PDFs. On the wire, images are chat-completions `image_url` content parts with a
`data:` URL. cedar does not check that the model can read them: a server that can't answers with
its own error, and the run fails with it. Because the blocks are ordinary message content, a
[continuation](#continuing-a-run) keeps seeing them (and its workspace keeps the files, while it
lasts), and the stored copy grows with each continuation of a run that has them.
`GET /v1/runs/{id}/messages` returns them verbatim; [compaction](#compacting-a-run-into-a-prompt)
replaces each image with a note like `[image omitted: photo.png]`.

### Compacting a run into a prompt

A client that wants to repeat what a conversation achieved (the chat UI's
[agents](chat/README.md#agents), say) needs one prompt rather than the back-and-forth that
led there. `POST /v1/compact` with `{"run_id": "<a finished run of yours>"}` makes a single model
call over the run's stored conversation, with no tools and no sandbox, asking the model to write a
prompt a fresh agent could carry out unattended: the concrete inputs, the constraints, the output
format, the files to produce, with the dead ends and dropped requests left out, and, when the
task produces a result worth comparing over time, an instruction to save it with `records_save`
into a fixed set keyed by date and compare with the earlier rows first (see [Records](#records)).
The answer is returned as `prompt` and not stored. `409` while the run is still going. Tool results are cut to
2,000 characters each and the oldest messages dropped to keep the call under about 60 KB, so a long
run still compacts cheaply; a conversation that ended in the middle of a tool call gets error
results for the open calls first, as a [continuation](#continuing-a-run) would. `{"transcript":
"<text>"}` (at most 100 KB) compacts a plain-text conversation instead, for a run cedar no longer
has. `"model"` works as for a run; without it the run's model (or the default) is used. If the
model returns no text the response is `502 bad_gateway`.

### Calling a tool outside a run

A client that watches something (a price, an inbox, a calendar) and wants a run only when it
changed can ask cedar for one tool's result directly: `POST /v1/tools/{name}/call` with
`{"input": {...}}`. No model is called, nothing joins a conversation, and no run is created.
[cedar-chat's triggers](chat/README.md#agents) are built on it.

```sh
curl -s -H "Authorization: Bearer $KEY" -H 'content-type: application/json' \
     -d '{"input": {"url": "https://api.example.com/price", "as": "json"}}' \
     localhost:8080/v1/tools/url/call
# {"output": "{\"eur\":41.5}", "is_error": false, "json": {"eur": 41.5}, "truncated": false}
```

- Only tools that read and need nothing of a run can be called: `weather_forecast`,
  `compare_stocks`, `cedar_help`, `gmail_search_threads`, `calendar_list_calendars`, `calendar_list_events`,
  `calendar_search_events`, `drive_search_files`, `tasks_list_task_lists` and `tasks_list_tasks`,
  and [personal tools](#personal-tools-in-python). `GET /v1/tools` marks them `pollable`. Everything
  else (the sandbox tools, `fetch_url`, anything that writes, remembers or asks) is a `400`.
- `url` is a source of its own rather than a tool: `{"url", "as"?: "json" | "text"}` returns the
  body as it came, up to 1 MiB (a longer one is an error, not a cut-off value). As `json`, the
  default for a JSON content type, it must parse; as `text`, an HTML page is reduced to its text.
  The same address rules as `fetch_url` apply (public addresses only, unless
  `WEB_FETCH_ALLOW_PRIVATE` is on).
- A personal tool gets a sandbox and an empty workspace of its own for the one call, removed
  right after, so each call starts containers: keep the interval long. Its code runs with its
  declared network and secrets and **without anyone approving the call**, as in a run that isn't
  interactive.
- `output` is the tool's text, up to 256 KiB (more than in a run, where the cap protects the
  model's context); `json` is that text parsed, when it is JSON. A tool that fails is a `200`
  with `is_error: true` and the message in `output`.
- Two calls run at a time and the rest wait; they don't take a run's slot
  (`MAX_CONCURRENT_RUNS`). Every call is logged and recorded in the database (the key's owner id,
  the tool, when, how long, the error) for a month. The input and output are not kept.
- Any API key can call it. A key can already read the same data through a run; what differs is
  that no run, and so no trace, shows what was read.

### Events

Each SSE message has `id:` (a per-run sequence number), `event:` (the type), and `data:` (JSON `{seq, type, data, created_at}`). To resume after a dropped connection, reconnect with the `Last-Event-ID` header (browsers' `EventSource` does this automatically) or `?after=<seq>`.

| Type | `data` |
| --- | --- |
| `run.started` | `model`, `model_id`, `reasoning`, `max_turns`, `plan`, `interactive`, `hold_writes`, and `sandbox`: `{runtime, network, policy, hosts, memory, cpus}`. `runtime` is `docker` or `openshell`; `network` is `none` when the sandbox reaches nothing, else its Docker network (Docker) or its policy's name (OpenShell); `hosts` are the hosts an OpenShell policy reaches, `null` on Docker |
| `plan` | `steps` (`[{id, title}]`), `editable`, `awaiting`, and `origin: "tool"` for a plan the model proposed with `propose_plan` (see [Plans and approvals](#plans-and-approvals)) |
| `plan.updated` | `steps`, `by` (`user`, or `timeout` when no answer came) |
| `assistant.reasoning` | `turn`, `text`, `duration_ms`, `done`: the model's reasoning, when its server returns it (`reasoning_content` or `reasoning`). Not kept in the conversation |
| `assistant.text` | `turn`, `text` |
| `approval.required` | `id`, `call_id`, `tool`, `input`, `rule`, `reason`, `scope` (what "always allow" would cover; `null` when the call is asked about every time, or while "always" isn't offered yet), and `always`: `{scope, allowed, after, offered}` for a call that can be always allowed (see [Plans and approvals](#plans-and-approvals)) |
| `approval.resolved` | `id`, `decision` (`allow`, `allow_always`, `deny` or `timeout`), `by` |
| `guide.step` | `id`, `number`, `text`, `target` (`{x, y, width, height}`, or `null` when the step has no place on the screen), `screen` (`{width, height}`, the units `target` is in): a [guide run](#showing-the-user-how) shows its user a step and waits for `POST /v1/runs/{id}/guide/{id}`. In an [operator run](#doing-it-while-the-user-watches) a step has a `kind`: `acting` is an action cedar is about to make, which nobody answers; `paused` waits for `done` (go on) |
| `guide.answered` | `id`, `answer` (`done`, `stuck` or `timeout`), `note` |
| `call.held` | `id`, `call_id`, `tool`, `input`, `reason`, `why` (`unattended` or `timeout`): a call was not made but kept in the [outbox](#the-outbox). The call's `tool.result` then holds `{"held": {id, tool, reason, why}, "note"}` |
| `tool.call` | `id`, `name`, `input` |
| `tool.result` | `id`, `output`, `is_error`, `duration_ms`, `sources` (`[{n, url, title}]`) for pages, files and search results the model can cite, and `image: true` when the result came with an image (a [`computer`](#the-computer) screenshot; the image itself is in the run's messages, not in the event) |
| `sandbox.denied` | `call_id`, `program` (the path OpenShell named, `null` for a refused HTTP request), `host`, `port`, `what` (`connect`, or the method and path of a refused request), `reason`: an OpenShell sandbox's policy refused something while a `bash` or `run_python` call ran (see [The sandbox and its network policy](#the-sandbox-and-its-network-policy)) |
| `context.trimmed` | What a model call was sent was cut down to fit the model's context window: `turn`, `window`, `estimated_tokens_before`, `estimated_tokens_after`, `trimmed_results` (tool results cut down) and `dropped_messages` (see [Context windows](#context-windows)). Before that turn's call |
| `usage` | `turn`, `input_tokens`, `output_tokens`, and `cost_usd` when the model has a `price`. Turn 0, with `purpose: "plan"`, is the planning call, and with `purpose: "memory"` the call that notes what the run learned, which comes after `run.completed`; one with `purpose: "tool"` and the `tool`'s name is a call a tool made to the model during that turn (`search_products` picking products, `plan_trip` choosing a trip option) |
| `memory.recalled` | What the run was shown from memory at its start: `profile` (whether there is one), `cues` (`recall`, `time`), `left_out` (how many matched but didn't fit), `items: [{id, short_id, kind, why, score}]` with `why` `pinned`, `core`, `match` or `cue` (see [Memory](#memory)). Only when something was shown |
| `memory.updated` | What was noted of the run once it was done: `saved: [{status, memory}]` (`status` `added`, `superseded` or `replaced`; facts the user stated, and a procedure the run learned), `skipped: [{text, reason}]` (what the model proposed and the checks refused, rows for records included), `episode` (the row for this conversation, or `null`), `records: [{set, added, updated}]` (data the user handed over, saved as records). After `run.completed`, so a stream that ends there doesn't carry it: read the events again once the run's `noting` is `false` |
| `records.updated` | `imported: [{file, set, added, updated, key}]`: the run's CSV and JSON attachments that went into record sets when it started (see [Records](#records)). Before the first turn, only when something was imported |
| `skill.loaded` | `name`, `version`, `how`: a [skill](#skills)'s instructions were given to the run, because it named the skill (`named`, before the first turn) or because the model read it with `skill` (`read`) |
| `run.completed` | `final_text`, `stop_reason` |
| `run.failed` | `error` |
| `run.cancelled` | `reason` |

`run.completed`, `run.failed`, and `run.cancelled` are terminal: the stream closes after one of them.

The sources a run reads are numbered in the order it reads them: each page `fetch_url` fetched
(by its final URL), file `download_file` saved, and `web_search` result gets the next number the
first time its URL turns up. The model sees `[n]` with each, and the system prompt asks it to cite
them that way; the event's `output` stays as the tool wrote it, with the numbers under `sources`.

## Plans and approvals

A run can plan before it starts, and a run whose client is there to answer can wait for the user
to agree to the plan and to approve risky tool calls.

**Plans.** With `"plan": "on"` (or `auto`, which plans for prompts of 15 words or more; the
default comes from `PLAN`, which is `off`), cedar first makes one model call without tools that
breaks the prompt into 3–7 steps, and sends them as a `plan` event. The steps then go into the
system prompt for the rest of the run. If the reply holds no usable plan, or the call fails, the
run goes on without one.

**Plans that need your OK.** With each plan the model says whether the user has to agree to it
(`confirm`). It is asked to say no when the steps simply follow from the request (looking things
up, reading, summarizing, writing), and yes when the plan makes a choice the user might make
differently, when the request can be read in more than one way, or when a step sends, buys,
deletes or otherwise changes something outside the conversation. A plan that needs no OK is
followed without waiting, in an interactive run too: its `plan` event has `awaiting: false`, and
the web chat and the phone apps don't show it (the trace does). A model that doesn't say is taken
to want the OK. `"plan_confirm": "always"` on a run asks about every plan (`auto` is the
behaviour above; the default comes from `PLAN_CONFIRM`). This is about the plan only:
risky calls wait for approval either way.

**Plans the model proposes.** With `"plan": "tool"`, no plan is made up front. Instead the run
offers the model a `propose_plan` tool (`{"steps": [...], "confirm": ...}`, 2 to 7 one-line steps), and the
system prompt asks it to use it for requests that take several steps or tools, or that would be
costly to get wrong, and not for questions or quick tasks. A call sends the steps as a `plan`
event with `origin: "tool"` (no `tool.call` or `tool.result`), and the tool result is the plan
to follow. It works like the plan made up front: an interactive run waits on it mid-run, the
same way (when it needs the user's OK), and a second call in the same run is refused, so a request gets at most one plan.

**Interactive runs.** `"interactive": true` says the client will answer while the run goes. Then:

- the `plan` event of a plan that needs the user's OK has `awaiting: true`, and the run waits until `POST /v1/runs/{id}/plan` sends
  the steps to follow (`plan.updated` with `by: "user"`);
- a tool call that matches a `TOOL_APPROVALS` rule waits for `POST
  /v1/runs/{id}/approvals/{approval_id}`. `allow` runs it, `deny` doesn't (the model is told the
  user declined), and `allow_always` runs it and remembers its `scope` (a host, package names)
  for the API key, so the same kind of call goes ahead without asking from then on.

**"Always allow" is earned.** It is offered once you have plainly allowed the same thing
`ALWAYS_ALLOW_AFTER` times (3 by default), counted per host or package since you last declined
it; declining starts the count again. Until then the event's `scope` is `null`, so no client
shows the button, and `always` says how far along it is (`{scope, allowed, after, offered}`). An
`allow_always` sent before it is offered counts as `allow`. `ALWAYS_ALLOW_AFTER=0` offers it
from the first time, as before. Only you can grant it: a run cannot change what it is allowed.

Each wait ends after `APPROVAL_TIMEOUT_SECS`: the plan as proposed is followed, and the call is
not made. A call that would have sent or changed something in one of your accounts (mail, the
calendar, files, Slack) is not dropped then: it is kept in [the outbox](#the-outbox) for you to
approve later. Time spent waiting doesn't count toward `RUN_TIMEOUT_SECS`. A run that isn't
interactive (the default, and what unattended runs should use) sends its plan without waiting and
asks nothing; with `hold_writes` it holds what it would send (below).

The rules (`TOOL_APPROVALS`, `on` for all of them, `off` for none, or a comma-separated list):

| Rule | Calls |
| --- | --- |
| `email` | Gmail tools that send, draft or change mail, and `calendar_create_event` with guests (Google emails them an invitation) |
| `slack` | `slack_send_message`; asked every time, with the channel and the message's first line |
| `downloads` | `download_file`; "always" is per host |
| `installs` | `pip install`, `npm i`, `apt install`, ... in `bash` or `run_python`, when the sandbox has a network; "always" is per package |
| `deletes` | `rm`, `rmdir`, `shred`, `unlink` and `find -delete` in `bash`; asked every time |
| `network` | on Docker, any other `bash` or `run_python` call when the sandbox has a network; on OpenShell, a connection the policy refused, asked about afterwards (see [OpenShell sandboxes](#openshell-sandboxes-opt-in)) |
| `community` | every call of a [community tool](#community-tools); "Always" covers that release only |
| `computer` | every `computer` call on the user's own computer (`COMPUTER_RUNTIME=native`), looking included; "Always" covers the rest of that run and is not remembered (see [The user's own computer](#the-users-own-computer)) |
| `mcp` | calls of an [MCP server's](#mcp-servers) tools that change something (every call, for a server added with `"approvals": "always"`); "Always" covers that version of the tool only |
| `taint` | once a run has read what other people wrote (mail, web pages, files, an MCP server's answers...), "Always" no longer counts for `mcp` calls, and a run that isn't interactive doesn't make them at all unless it holds them (`hold_writes`) |

### The outbox

A run nobody answers can't ask for approval, so it either has no tools that write or acts with
nobody looking. `"hold_writes": true` on `POST /v1/runs` is the third way: in a run that isn't
interactive, every call that would send or change something in a connected account (the Gmail,
Calendar, Drive, Sheets, Slides, Tasks and Slack tools that write; reading is never held) is **not made**. It is
kept as a held call, exactly as the model wrote it, a `call.held` event says so, and the model is
told the call waits for you and to go on without it.

`GET /v1/held` lists what waits. `POST /v1/held/{id}` with `approve` makes the stored call, or the
one you edited it into (`input`), without a model: what you approve is what happens, whatever the
run read in the meantime. `discard` drops it. A call the tool refuses is `failed` and can be
approved again; one that was being sent when cedar stopped is marked `failed` with a note, since
whether it went out is unknown. At most 20 calls of one run are held, the same call twice in a run
is kept once, and held calls go when their run is deleted. cedar-chat turns `hold_writes` on for
[agents](chat/README.md#the-outbox) and shows the outbox on its Agents page.

### Saying what couldn't be done

The `report_limitation` tool lets the model note something it could not do for the user: no tool
for it, an account that isn't connected, a site that refused it, a limit it hit. Like
`suggest_follow_up`, it **records nothing**: its result is `{"limitation": {"summary",
"category", "needed"?}, "note"}`, which a client shows as a card, and the user decides whether it
is sent as feedback (cedar-chat keeps it [on its own server](chat/README.md#feedback)). `FEEDBACK=off`
removes the tool.

### Asking Cedar about Cedar

"Can Cedar read my email?", "How do I set up voice?", "Why is there no web search?": the
`cedar_help` tool lets the model look such things up instead of answering from what it remembers
of some other version. This README and [the chat's](chat/README.md) are compiled into cedar, so
the answer is the one for the version that runs, and nothing is fetched. The tool takes any of:

- `question`: a few words. It returns up to six `passages` of the documentation that match them
  (a paragraph, a list, a code block or one row of a table, each with the headings it is under;
  6,000 characters in all), and the `features` the question touches.
- `section`: a heading. It returns that section whole, with the ones under it (12,000 characters
  at most).
- `set_up`: a feature the user wants turned on, connected or changed (`voice_input`,
  `read_aloud`, `pictures`, `web_search`, `google`, `slack`, `mcp`, `skills`, `models`, `memory`,
  `agents`, `actions`, `phone`, `notifications`, `encryption`, `language`, `browser` or
  `computer`).

Without any of them it lists the features and the sections there are. A feature comes with where
it is set up in the chat (`settings`, such as "Settings → Voice"), what that takes (`how`) and,
where the server knows it, how it stands: `state` is `on`, `off` or `installing`, with `why`
when it is off. The server speaks for speech to text, text to speech and image generation as
they are at that moment, and for web search, memory, skills, the browser and the computer as
they were when the tools were put together; what each person connects for themselves (a Google
or Slack account) has no `state`.

Like `suggest_follow_up`, the tool **changes nothing**. With `set_up` its result has `{"setup":
{"feature", "title", "settings"?, "how", "state"?, "why"?, "one_click"?}, "note"}`, which a
client shows as a card with a button that opens that page of its settings. `one_click` is there
when the feature is off and this computer can run it itself (a model cedar downloads, where
nothing leaves the computer): the card then has a button that turns it on, which is the client's
own request to the admin API, made with the user's rights when they press it. A page or an
email a run read can therefore make the model suggest a setting, but never change one.
`HELP=off` removes the tool.

The other answer to something the agent couldn't do is to show it: the user records their screen
while they do it themselves, and the steps become a saved [action](#actions) that later runs
follow.

The system prompt tells each run how it hands over, by what the run can do: in an interactive run,
which calls wait for an OK and that a declined one is not to be tried another way; in one that
holds its writes, that they wait in the outbox and must be written complete and final; in any
other unattended run, to act only where the prompt says to. Every run is asked to end an answer
that leaves something open with what is left for the user.

## Being told when a run ends

A run's event stream is for watching it. A client that started a run and went away, or that runs
many, wants to be told when one ends, once, and not to miss it over a dropped connection or a
restart. cedar keeps that promise with an outbox: when a run reaches its terminal state, a
*notification* is written in the same transaction as its terminal event, and two things deliver
it. Nothing is sent for anything else, and in particular not per tool call: a notification means
the run is over, or (`stop_reason: "ask_user"`) is waiting for an answer.

A notification is JSON like

```json
{"id": 42, "type": "run.completed", "run_id": "0190...", "seq": 7, "status": "completed",
 "stop_reason": "end_turn", "error": null, "parent_id": null, "finished_at": "2026-10-17T09:30:00Z"}
```

`type` is the terminal event's (`run.completed`, `run.failed`, `run.cancelled`), `seq` that
event's number in the run's stream, and `id` the notification's number, which only grows across
all of a key's runs. It carries no text: fetch the run for `final_text`, or its events from
`seq` on. Deleting a run deletes its notification too.

**Webhooks.** `POST /v1/runs` takes a `callback_url` (http or https) and an optional
`callback_secret`. When the run ends, cedar POSTs the notification there as `application/json`,
with the headers `X-Cedar-Event` (the type), `X-Cedar-Delivery` (the id) and `X-Cedar-Run`, and,
with a secret, `X-Cedar-Signature: t=<unix seconds>,v1=<hex>`, where the hex is HMAC-SHA256 with
the secret over `<t>.<raw body>`; verify it over the bytes as received and reject a `t` older
than a few minutes. Any 2xx counts as delivered. A connection failure, timeout (10 seconds),
5xx, 408, 425 or 429 is retried with a doubling wait, `WEBHOOK_RETRY_SECS` (5) at first and at
most an hour, up to 12 times in all; any other 4xx is given up on at once. Undelivered calls
survive a restart, and a run that was cut short by one (it ends `failed`) is announced like any
other. A [continuation](#continuing-a-run) keeps its parent's callback and secret unless it names
its own. The run reports its `callback_url`, never the secret.

The calls come from the cedar host, so like `fetch_url` a `callback_url` may only point at a
public address (loopback, private and link-local addresses, and names that resolve to them, are
refused with `400`) unless `WEBHOOK_ALLOW_PRIVATE=on`. Redirects are not followed.

**The key's event stream.** A client that can't take a webhook (nothing to listen on, or behind
a NAT) follows a stream instead: `GET /v1/events` is an SSE stream of the key's
notifications, each with `id:` set to the notification's id and `event:` to its type. It replays
from the beginning, or from `?after=<id>` / the `Last-Event-ID` header, then stays open and
sends each run's notification as it ends; the client closes it. Keep the last `id` seen and
resume from it after a reconnect or a restart, and nothing is missed. [cedar-chat](chat/README.md#notifications)
is such a client.

```sh
curl -s -H "Authorization: Bearer $KEY" -H 'content-type: application/json' \
     -d '{"prompt": "...", "callback_url": "https://hooks.example/cedar", "callback_secret": "s3cret"}' \
     localhost:8080/v1/runs
curl -N -H "Authorization: Bearer $KEY" "localhost:8080/v1/events?after=41"
```

## Private runs

`"private": true` on `POST /v1/runs` keeps a run out of everything that outlives its conversation:

- **Memory**: nothing remembered about the user is put in its prompt, it has no `remember`,
  `forget` or `recall` tool, and nothing is noted from it when it ends: no facts, no episode (not
  even for a run that fails), no procedure. It doesn't count towards consolidation either.
- **Records**: it has no records tools, and its CSV and JSON attachments are not imported.
- **Pictures**: it has no `generate_image` while pictures are made by a provider, so no
  description of one leaves the computer. With the model on this computer, or a server at a
  loopback address, it keeps the tool.
- **Text to speech**: likewise, it has no `generate_speech` while a provider elsewhere reads the
  text aloud.
- **Trace**: its model calls and the prompt it sent are not stored, and `GET /v1/runs/{id}/trace`
  answers `404`.
- **Webhooks**: it takes no `callback_url` (`400` if one is given) and does not inherit its
  parent's. It is still on the key's own `GET /v1/events` stream, which is how a client that
  started it learns that it ended.

A run that continues a private run is private, whatever it asks for; a continuation of an ordinary
run may be private from then on. The run's conversation and events are stored like any run's, since
a continuation and the client's view need them: delete the run (`DELETE /v1/runs/{id}`) to remove
them. The run reports `"private": true`.

## Continuing a run

`POST /v1/runs` accepts `"parent_id": "<run id>"` to continue a finished run instead of starting a
new conversation:

```sh
curl -s localhost:8080/v1/runs -H "Authorization: Bearer devkey" \
  -H "Content-Type: application/json" \
  -d '{"prompt": "now add tests for it", "parent_id": "0190..."}'
```

- The new run starts with a copy of the parent's messages, including its tool calls, and appends
  the new prompt. If the parent stopped in the middle of a tool call, that call gets an error
  result so the conversation stays valid.
- It mounts the parent's workspace, so files under `/workspace` are kept. If the parent
  completed, the continuation also gets the parent's container back, so processes it left running
  and anything it installed outside `/workspace` are still there. That container keeps running for
  `sandbox_idle_minutes` (10 unless an admin sets it with `PUT /v1/admin/settings`, 0–1440) after
  the run ends, and is then paused (`docker pause`: its processes are frozen and use no CPU). The
  continuation resumes it. If the parent failed or was cancelled, or its container can't be
  resumed, the continuation gets a new container on the same workspace.
- The model, its reasoning level and the system prompt come from the parent unless the request sets them. A continuation of a run whose model has since been removed from the registry is refused until the request names another.
- A run can be continued once, and only after it has finished, so a chain of runs is a straight
  line and never shares a workspace with a run that is still going. To keep going, continue from
  the latest run.
- Runs report `parent_id`, `workspace_id`, and `workspace_reused`.

Workspaces are kept for `WORKSPACE_TTL_SECS` (default 86400) after their last run ends, then
removed. A continuation of a run whose workspace has expired still gets the conversation, but
starts with an empty workspace, and the model is told so. Deleting the last run that uses a
workspace removes it straight away. A kept container goes with its workspace, and is removed when
cedar stops.

## Workspace files

Anything the agent saves under `/workspace` can be fetched while the workspace exists, whether the
run is still going or has finished:

```sh
curl -s -H "Authorization: Bearer $KEY" localhost:8080/v1/runs/<id>/files
curl -OJ -H "Authorization: Bearer $KEY" localhost:8080/v1/runs/<id>/files/out/report.pdf
```

Every run in a chain of continuations shares one workspace, so any of their ids works. The files
are read through a short-lived container that mounts the workspace read-only, with the same
restrictions as a sandbox; nothing is read from the host filesystem, and a symlink that points
outside `/workspace` is reported as missing.

## Languages

The clients (web chat, desktop app, iOS and Android) and the website are in English, German, French
and Spanish, and a run can name the user's language and region as a BCP 47 tag: `"locale": "de-CH"`
on `POST /v1/runs`. `en`, `de`, `fr` and `es` are supported with any region (`de-AT`, `fr-CA`,
`es-MX`, `es-419`, `en-GB`, ...); a tag in another language is kept as `en`, and a continuation keeps
its parent's locale. `GET /v1/defaults` lists the
locales the clients offer.

The system prompt stays in English whatever the locale: models follow English instructions best, and
the safety rules (health tools, community tools) have one wording. A run with a locale other than
plain `en` gets a short directive added to it instead:

- reply in the language the user's message is written in, and in the locale's language when that is
  unclear (a single word, an attachment, a scheduled task);
- in German address the user informally (*du*), in French formally (*vous*), in Spanish with *tú*;
- write dates, times, numbers, units and prices the locale's way (`27.10.2026`, `1'234.5`, `CHF` for
  `de-CH`; `MXN` for `es-MX`), Swiss German without ß, and Spain's words where they differ (*ordenador*);
- give safety notices in the language of the reply.

Plans and compacted prompts are written in the language of the request. [Personal
tools](#personal-tools-in-python) see the locale as `CEDAR_LOCALE` (`de-CH`) and `CEDAR_LANGUAGE`
(`de`), and community tool listings can carry translated summaries (see
[registry/CONTRIBUTING.md](registry/CONTRIBUTING.md#translations)).

The chat starts in the browser's language (or the one another device saved) without asking, and Settings → Language changes it.
It sends the locale with every message, and saves it on its server too, so agents' runs and
notifications use it. Translators: see [docs/i18n-glossary.md](docs/i18n-glossary.md) for the terms
and tone.

### Time zones

Every run is told the date and time at the head of its system prompt, so it searches for this
year's news and resolves "today" and "tomorrow" without a tool call. cedar's clock is UTC, though,
and in Portland at 7:45 PM on a Saturday it is already Sunday in UTC: told only that, a model answers
"tomorrow" with Monday. So a run can name the user's time zone, an IANA name, as
`"timezone": "America/Los_Angeles"` on `POST /v1/runs`. The run is then told the user's local date
and time with the zone and its offset (`Today is Saturday, 2026-11-21 and the user's local time is
19:43 (America/Los_Angeles, UTC-08:00); it is 03:43 UTC.`), and that "today", "tomorrow" and weekdays
are relative to it. A continuation keeps its parent's zone, and a run without one takes
`DEFAULT_TIMEZONE`. A run with no zone at all is told the UTC date, that the user's may differ by a
day, and to work theirs out from where they are or ask. The notes cedar writes to memory after a run
make relative dates absolute in the user's zone too, the `flights` tool checks "in the past"
against the user's date, and [personal tools](#personal-tools-in-python) see the zone as
`CEDAR_TIMEZONE` when it is known.

The chat sends the browser's or phone's zone with every message and keeps the last one in its
settings, so agents' runs and Slack conversations get it too. An agent with a time zone of its own
other than `UTC` uses that one.

## Memory

A new conversation starts from the system prompt alone, so without memory the user repeats their
name, their preferences and what they are working on, and the agent repeats its mistakes. cedar
keeps a typed memory for the person behind each API key, in its own database, and uses it the way
the research on agent memory says works (see [docs/design/memory.md](docs/design/memory.md)):

- **What is kept.** Six kinds of row. *Facts*, *preferences* and *standing instructions* the user
  stated, and *temporary* facts with an end date, each with the user's own words it was taken from
  (`support`), when it became true (`valid_from`) apart from when cedar learned it, and optionally
  a key (`subject`, `relation`: the home city, the employer) for facts with one current value.
  *Episodes*: what each conversation was about and how it ended, written by the run itself.
  *Procedures*: how a task with tools went well for this user, abstracted (title, approach,
  rationale, pitfall; never commands or values). Besides the rows, a *profile*: a short summary
  of the user the consolidation pass writes, which the user can write themselves instead.
- **Reading.** A run whose tools allow the `memory` group is shown the profile and every pinned
  row (instructions are pinned by default) in every request, and beyond that what the request
  calls for: facts, preferences and temporary rows whose words overlap the prompt and the newest
  user turns, and episodes and procedures only on a recall cue ("last time", "the script we
  wrote", a date) or a strong overlap, within `MEMORY_RECALL_TOKENS`. A store of at most 25 rows
  about the user is shown whole beside the profile, except in unattended runs and with a small
  context window (see [Context windows](#context-windows)), which show only what the request calls
  for. Superseded, archived and expired rows are never shown, and a row
  whose key has a newer value yields to it. The note is built for each request and never stored,
  so a change in Settings applies to the very next run; it sits last in the system prompt, framed
  as the user's facts and the agent's notes rather than instructions, with short ids (`[m12]`).
  What was shown goes out as a `memory.recalled` event and is in the trace as `memory`. The
  `recall` tool lets the model search memory itself (by words, kind, with history), in every run.
- **Writing.** The model saves a fact with `remember` (`{text, kind?, supersedes?, valid_until?,
  subject?, relation?}`) and archives one with `forget` (`{id}`), in interactive runs only. Once
  any run has answered, cedar makes one more short call, with no tools, that reads the
  conversation (what the user and the assistant said and one line per tool call; never tool
  results or attached files) next to the memories most related to it, and answers with JSON: the
  durable facts the user stated, each quoting the user's words it is taken from; a title and
  summary for the conversation; and, when the run did work with tools that went well, one
  procedure. Facts are saved from interactive runs with `MEMORY_EXTRACT` on, episodes and
  procedures from any run with `MEMORY_EXPERIENCE` on (a run without tools writes its episode
  without a call). The call is told how the run ended, and an episode's `outcome` says so too
  (`completed`, `no answer` when the last reply was empty, `cut off` when the answer was cut short);
  a procedure is learned only from a run that completed. It is made at the model's lowest
  reasoning level (`none`, `minimal` or `low`, when offered) with at most 4,096 tokens for the reply. Nothing the model proposes is trusted: a fact is saved only if its quote occurs
  in the user's own words of that conversation, so nothing read in a tool result, an email or a
  web page can become a fact about the user; text that looks like a password, a key or a card,
  account or government number is refused; the same thing said again is one row said once more
  (the fuller text wins), and a text that differs in one word is another row. A keyed fact (same
  subject and relation, different text) supersedes the old one without being asked, as does a
  `supersedes` id: the old row is closed (`valid_until`, `superseded_by`) and kept as history.
  What was saved and what was refused goes out as `memory.updated`, and the call is in the trace
  with `purpose: "memory"`. The run is completed before the call is made, so nobody waits for it:
  the run's `noting` is `true` until it is through, and a conversation started in that time may not
  know the new facts yet. An owner's runs are noted one at a time, in the order they ended. A
  failed call is logged and nothing is noted; a shutdown skips it.
- **Consolidation.** After `MEMORY_CONSOLIDATE_AFTER` (5) finished runs of an owner, or an hour of
  idleness with runs since the last pass, the manager runs a background pass, never on the request
  path: temporary rows past their date are archived; raw episodes older than 30 days are rolled up
  into one summary per month (the raw rows archived); and one model call over the active rows
  about the user proposes duplicates to merge, contradictions to close and the profile to write.
  A merge or supersede is applied only between rows of one kind that are plainly alike, a pinned
  row is never touched, a profile the user wrote is kept, and every change is an audit row.
  Nothing is deleted. `MEMORY_CONSOLIDATE=off` turns the pass off.
- **Rank and budgets.** When more matches than fits, rows are ranked by kind, by how often they
  were said and recalled, and by disuse (half of the way to a floor after 30 days without being
  recalled; never for pinned rows). An owner keeps `MEMORY_MAX_ITEMS` (500) active rows about
  themselves, 2,000 raw episodes and 200 procedures; past a budget the lowest-ranked unpinned row
  is archived, not refused, and listed under the archive in Settings, where it can be restored.
- **Feedback.** `POST /v1/runs/{id}/feedback` with a thumbs up or down counts for or against the
  procedures the run was shown; one that has failed more than it succeeded is archived, and a
  thumbs down archives the procedure the run itself learned. The chat passes its thumbs on.
- **Seeing and changing it.** `GET /v1/memory` lists the rows by kind, or the archive, and the
  profile; `PATCH /v1/memory/{id}` edits, pins, archives and restores; `GET /v1/memory/{id}/history`
  shows a row's versions and who changed it when; `PUT /v1/memory/profile` writes the profile;
  `DELETE` forgets a row or everything for good. `POST /v1/memory/export` backs it all up as one
  file encrypted to a passphrase (age: scrypt for the key, ChaCha20-Poly1305 for the content),
  which is the only form an export has, and `POST /v1/memory/import` brings such a file back
  whole: the active rows with their pins, and the archive. cedar encrypts and decrypts, so the
  passphrase travels to it with the request, as the memory itself does; it is not stored or
  logged, and a lost one cannot be recovered. `GET /v1/memory/graph` gives the same rows as a
  network: a node per memory and an edge wherever two are already linked by what is stored (saved
  by the same run, sharing a topic tag, shown together to a run because its request called for
  both, one superseding or merged into the other). It is built per request from the rows, the
  audit log and the `memory.recalled` events of the owner's 200 newest runs, and nothing of it is
  kept; a tag shared by many rows is thinned to each row's four strongest links. The chat shows the profile and the rows in Settings →
  Memory on the web, the desktop app, iOS and Android ([chat/README.md](chat/README.md#memory)).
  Deleting a run or a conversation keeps its memories.

Memory belongs to the API key's owner, like runs: another key never sees it. The chat calls cedar
with one key, so everyone using one chat server shares one memory, and rotating `CEDAR_API_KEY`
leaves the old memories behind, as it does the old runs. Turn the `memory` group off for a run with
`tools`, or memory off altogether with `MEMORY=off` (the routes stay, so what was saved can still be
listed and deleted). Upgrading from a cedar before 0.6 keeps every memory as a fact without a quote.

## External requests

cedar runs on your own server, but its tools exist to reach other people's: a web search goes to
Brave, Linkup or a SearXNG instance, a forecast to Open-Meteo, a message to the model provider you
chose. cedar keeps a record of **every request it sends to a host other than its own computer**,
per API key's owner, so a person can read what left and decide whether a tool should go on sending.

- **What is recorded.** One row per request: the tool that sent it (`null` for what no tool
  sent: the model, speech and image providers, a webhook delivery, the tool registry, an admin
  signing cedar in to an MCP server), the API's name and host, the method and URL, the start
  of what was sent and of what came back (4 KB each), the status or the error, when, how long it
  took, and the run. A call to an MCP server is recorded as the tool call it is (the tool's name,
  arguments and result), and a page the `browser` tool is sent to as its address. A token asked
  for on the way (Google's, or an MCP server's OAuth sign-in renewed) is recorded with the tool
  whose call needed it, or `null` when it was to list a server's tools.
- **What is left out.** Headers are never recorded, so no `Authorization` header is. In URLs,
  forms and JSON, the value of any field whose name ends in `key`, `token`, `secret`, `password`,
  `signature`, `authorization` or `credential` is replaced by `[redacted]`, as are the `code` and
  `code_verifier` an OAuth sign-in trades for its tokens, and a user name and password in a URL
  are removed. Sound, pictures and other binary bodies are recorded as their type and size, and
  so is a model's streamed answer; a page read with `fetch_url` as the start of it.
- **What is not seen.** Requests to the computer cedar runs on (a local model, a local speech or
  image program) are not listed: they don't leave. Neither is what code in the sandbox (`bash`,
  `run_python`, [personal tools](#personal-tools-in-python)) sends by itself, nor what a page
  open in the `browser` or `computer` tool loads: cedar doesn't see inside those. The sandbox's
  own network setting (`SANDBOX_NETWORK`) governs them.
- **Switching a tool off.** `PUT /v1/tools/{name}/off` with `{"off": true}` takes a tool away
  from the owner's runs: it is not offered whatever the run's `tools` say, an agent can't select
  it, and `POST /v1/tools/{name}/call` answers `404`. `{"off": false}` gives it back. It is per
  owner, like a skill switched off: one user's choice doesn't change another's. The sandbox
  tools can't be switched off this way (use the run's `tools`).
- **Seeing and clearing it.** `GET /v1/egress` lists the rows, newest first, `DELETE /v1/egress`
  forgets them. Rows older than 30 days are dropped as new ones come in. `EGRESS_LOG=off` keeps
  no record at all (`recording: false` in the list); switching tools off works regardless.

The record is in cedar's database, so it is encrypted with it when
[encryption at rest](#encryption-at-rest) is on, and never leaves the server. cedar-chat shows it
under **Settings → External requests**, together with what the chat server itself sent (see
[its README](chat/README.md#external-requests)).

## Records

Memory holds a few facts; it can't hold a running log. For data the user will come back to and
compare with later (a weekly export, measurements, a diary, a monthly report) cedar keeps
**records**: named sets of JSON rows per API key, in its own database, that outlive workspaces,
conversations and runs. Durable data is what makes long-running threads unnecessary: a weekly
check-in can be a fresh conversation, or an [agent](chat/README.md#agents) on a schedule, and
still see every earlier week.

- **Sets and keys.** A set has a name (`running_log`; lowercase letters, digits and underscores,
  since it doubles as a table name), a description, and a key: the fields that identify a row
  (`["date"]`). `records_save` adds rows and updates the ones whose key is already there, so the
  same week handed over twice is corrected, not doubled. Field names follow the same rule as set
  names. A set without a key appends on every save.
- **What the model sees.** A set can hold thousands of rows, so the run's note lists only the sets:
  name, size, columns, description and when each was last saved, with the rules for using them.
  The model reads the data with `records_lookup`, one read-only SQL query over the sets it names,
  each a table of the same name with `_id` and `_saved_at` beside the records' fields, so a
  week-by-week comparison is a `GROUP BY strftime('%Y-%W', date)` or a window function, and a
  join across sets (runs against weight) works on a shared date. `records_describe` shows a set's
  columns and a few rows first.
- **Who may write.** Any run may save and read; unattended runs (a weekly import) too, which is
  the point. Only [interactive](#plans-and-approvals) runs may `records_drop` a set.
- **Saved without being asked.** Three paths fill records with no tool call. A CSV or JSON
  [attachment](#attachments) is imported into a set named after the file when the run starts
  (`Running Log.csv` becomes `running_log`, with `Imported from Running Log.csv` as its
  description): the first identifying column (`id`, `date`, `day`, `timestamp`, ...) is the key,
  cells that look like numbers become numbers, blanks become `null`, a semicolon or tab delimiter
  is detected, and a file handed over again updates its rows. The run says what was imported in a
  `records.updated` event and in the files note the model reads, and `"import_attachments":
  false` on the run or `RECORDS_IMPORT_ATTACHMENTS=off` turns it off. The call at the end of an
  interactive run that notes the facts the user stated (see [Memory](#memory)) also proposes the
  data they handed over in their messages and files as rows for a set, new or existing; a row is
  saved only if every value of it occurs in the user's own words or files (numbers with a dot or a
  comma, dates taken as given), so nothing from a tool result or a web page gets in, and what was
  saved and what was refused is in the `memory.updated` event. And an [agent](chat/README.md#agents)
  on a schedule whose task produces a result worth comparing over time
  is told, by [compaction](#compacting-a-run-into-a-prompt), to save each run's result into a
  fixed set keyed by date and to compare with the earlier rows before answering.
- **Health data.** A set saved with `health_data: true` (heart rate, glucose, weight, sleep)
  brings the health rules into every later run that sees it: informational only, safety first,
  never dosing or device-setting advice, see the care team.
- **Limits.** At most `RECORDS_MAX_SETS` sets (50) of `RECORDS_MAX_ITEMS` records (10,000) each,
  8,000 characters per record and 500 records per save; a lookup returns at most 1,000 rows and
  runs for at most 10 seconds. When a set is full, saving is refused and the model is told to
  aggregate or ask the user; nothing is dropped silently.
- **Seeing and deleting it.** `GET /v1/records` lists the sets exactly as the model is told about
  them, `GET /v1/records/{name}` every row with the run that saved it, `POST /v1/records/{name}`
  uploads rows by hand (a script can push the weekly export without a run), and
  `DELETE /v1/records/{name}` or `DELETE /v1/records` removes them. Deleting a run or a
  conversation keeps its records.

Records belong to the API key's owner, like memory: another key never sees them. Turn the
`records` group off for a run with `tools`, or for the whole server with `RECORDS=off` (what was
saved can still be listed and deleted). The chat interfaces do not show records in their settings
yet; the API is the way to see them.

## Actions

When the agent can't do something, the user can show it how. They record their screen, or one
window, while they do the thing themselves; a model that can watch the recording writes the steps
down as instructions for the agent; the user reads them, corrects them and saves them as an
**action**. From then on a run whose request matches reads the steps and follows them. Nothing is
learned behind the user's back: an action exists only because they saved it, says exactly what
they approved, and is theirs to change or delete ([cedar-chat's Actions page](chat/README.md#actions)
does all of this, recorder included).

- **A recording is made small before it is sent.** The client captures at a low frame rate and
  resolution and picks the frames in which the screen changed. `POST /v1/actions/draft` takes
  those frames, the video, or both, and makes one model call with no tools: the video, as a
  `video_url` content part (what vLLM and OpenRouter take), goes to a model registered with
  `"video": true`; otherwise the frames go, each with its time, to a model that takes images. The
  model is told which tools the agent has, so the steps are written for them, to write what
  varies as a `{placeholder}`, and never to write out a password. The recording is not kept.
- **Runs are told what was saved.** The per-request note lists the owner's actions by name, title,
  site and application (the first 40), and the `saved_actions` tool returns one's steps and what
  to carry them out with, or lists them all.
  An action's steps are the user's instructions for that task; a page may have changed since, so
  the model goes by what the page shows now.
- **A password can be kept with an action**, when `CEDAR_SECRET_KEY` is set. It is encrypted like
  the other saved credentials, and the action only names it (`password`). The model never sees
  the value: it calls `browser` with `{"action": "type", "ref": 7, "secret":
  "sign_in/password"}`, and cedar types it. That happens **only on the action's site** (its host
  or a subdomain of it, checked against the page the browser is on), so a page that talks the
  model into typing it elsewhere gets an error. The value is taken out of whatever the page
  shows afterwards, reaches the browser container in an environment variable and not on a command
  line, and a password field's contents are never part of a page's description. Without the key,
  an action can still name a secret; the agent then asks for it.
- **The user's own computer comes first.** A recording is of the user's computer, and that is where their applications, files and sign-ins are. So an action in an application is saved as `own_computer` unless the model or the user says any desktop would do, and a run with the user's own computer is told to carry such actions out there, with their OK. The desktop in a container is the fallback: for runs nobody attends, and for servers that can't drive their own computer.
- **An action says what it is carried out with.** `runs_on` is `browser` (a website: the
  [browser](#the-browser) tool, or a desktop's web browser), `computer` (an application with
  windows, on any desktop: the [computer](#the-computer) tool) or `own_computer` (the user's own
  applications, files and sign-ins: only a computer tool that works
  [their computer](#the-users-own-computer)); `app` names the application. The draft proposes
  both, and the model writing it is told what the agent has: without a computer tool that it has
  no desktop, with one that steps may be in applications, and whether that desktop is the
  person's own or a separate one without their things. A run is told which of its actions it
  can't carry out with what it has, and why, so it says so instead of trying another way.
- **Pictures from the recording can be kept.** When a model drafts from frames it names up to 6
  that show what to look for (a button, a menu, a dialog). The user sees them, removes any that
  shows something private, and saves the rest with the action; cedar makes them small (1024
  pixels, JPEG). A run whose model reads images gets them with the steps from `saved_actions`,
  and they stay in later requests where an old screenshot is taken out. They are stored in the
  database like the steps, and go to the model server with every run that reads the action.
- **One OK for a whole action on the user's own computer.** There every `computer` call waits
  for the user. A call that carries out a step of a saved action names it (`"saved_action":
  "export_the_report"`), and the first such call shows one card with the action's title and
  steps as the user saved them. Allowing it covers that action's calls in that run, up to four
  a step and ten more, after which the user is asked again; calls that name no action are asked
  about one by one as before. The OK is for what the card says: cedar can't check that the
  calls made under an action's name are its steps, which is what the limit on their number is
  for.
- **Limits.** 200 actions per owner, 60 steps of 600 characters, 5 secrets, 6 pictures.
  `ACTIONS=off` removes the tool, the note and the browser's `secret`; `/v1/actions` still lists
  and deletes.

Steps on a website need the [browser](#the-browser) (`BROWSER=on`) or the computer tool; steps
in an application need the [computer](#the-computer) tool (`COMPUTER=on`). Without it, what a
recording shows in a desktop application is written down too, with a note on what the agent will
need the user for. A saved password is still only typed by the browser tool, on the action's
site: on a desktop there is no page address to check before typing it.

## Encryption at rest

cedar can keep its database encrypted and stay **locked** until someone enters a password. It is
off until an admin turns it on (`POST /v1/vault`, or Settings → Encryption in the chat).

- **What is encrypted.** `cedar.db` and its write-ahead log, with [SQLCipher](https://www.zetetic.net/sqlcipher/) (AES-256, every page authenticated): runs, conversations, events, traces, memories, records, actions and the saved credentials. A cedar-chat in front encrypts its own database under a key it gets from an unlocked cedar, so the two lock and unlock together. A database that was plain is encrypted in place at the first unlock.
- **Workspaces.** On Docker, a workspace is kept in memory while its sandbox lives (a `tmpfs` volume, up to `ENCRYPTED_WORKSPACE_SIZE`, `2g` by default) and written nowhere on the disk. When a run ends, and for a kept sandbox when cedar stops, its files are packed and sealed (XChaCha20-Poly1305 in 64 KiB frames, under a key derived from the same master key) into `workspaces/<id>.sealed` beside the key file. The next run, or the files panel, opens the seal first; a seal that does not open fails the run rather than starting it empty. A sandbox that outlives cedar would keep its files in memory, so cedar removes every container of its own when it stops, and again when it starts locked (after a crash, say); what such a sandbox changed since its last run ended is lost. While cedar isn't running at all after a crash, nothing removes them. Volumes already on the disk are sealed at the first start with encryption on and removed, and turning encryption off writes every seal back to an ordinary volume. While encryption is on, sandboxes run on Docker, and OpenShell is turned off (a saved choice of it goes back to Docker at the first start with encryption on, and choosing it again is refused, with `openshell_blocked_by_encryption: true` in the settings). The sealing works because cedar starts each Docker sandbox itself: it unpacks the files into it before the agent starts and seals them when the run ends. OpenShell's sandboxes are started by its gateway, outside those steps, and handing a workspace to OpenShell can copy it into ordinary volumes on the disk.
- **The key file.** `<database>.keys` beside the database (`cedar.db.keys`) holds one random 256-bit master key, wrapped once per way of opening it: the password (Argon2id, 64 MiB), a recovery key shown once when encryption is turned on, and one key per enrolled device. Changing the password rewrites one entry and re-encrypts nothing. Nothing in the file opens the database by itself. **Back the key file up with the database**: one is useless without the other. Without the password and the recovery key the data cannot be recovered by anyone.
- **Swapped files.** The key file notes when each database is encrypted. From then on a plain database in its place is refused (cedar, or the chat, stops with an error that says so) instead of being encrypted and used. The chat decrypts its own database only when its owner asks, or when cedar proves, with the key, that encryption was turned off there: an empty cedar at the same address is not enough.
- **Replacing the master key.** A new password does not lock out an old one: somebody with an earlier copy of the key file and the password, recovery key or device it was made with still gets the master key, and with it the database as it is now. `POST /v1/vault/rotate` (Settings → Encryption → Replace the encryption key) makes a new master key and a new recovery key, and removes every device. cedar restarts locked; the next unlock encrypts the database and the sealed workspaces again under the new key, as the chat then does with its own (each needs free space for a copy). The old keys stay in the key file, wrapped under the new one, until that is done, so an interrupted rotation goes on at the next start. A backup from before still opens with the key file and password from before, and a `CEDAR_UNLOCK_FILE` has to be given the new password. One cedar-chat per cedar: a second one with a database of its own would be left without its key.
- **Locked.** A cedar with a key file starts locked. It answers `/healthz`, says `"locked": true` on `GET /v1/vault`, takes `POST /v1/vault/unlock`, and refuses every other route with `423` (`"code": "locked"`); `/readyz` answers `503`. Nothing runs while it is locked: no runs, no webhooks, and nothing a chat in front schedules. Stopping cedar locks it, since the key is only ever in memory.
- **Devices.** `POST /v1/vault/devices` with the password answers a `device_id` and a `device_secret`, once. The iOS and Android apps keep it behind Face ID, Touch ID or a fingerprint and unlock with it from then on; a device can do nothing else (enrolling another, changing the password and turning encryption off take the password or the recovery key), removing the device ends that, and a device may remove itself with its own secret (through the chat).
- **Guessing.** One password is checked at a time. After five wrong ones each further one doubles a wait, up to a minute, for whoever made them only: on a locked chat that is an address (for IPv6 its /64; behind a proxy on the same computer, the address the proxy reports in `X-Forwarded-For`), on an open one a user, and at cedar's own API a key. Everybody together has 200 wrong passwords an hour, so somebody with several addresses can still keep passwords from being accepted for a while, as can anyone who shares your address. The recovery key and enrolled devices are never made to wait.
- **Starting by itself.** A server that has to come back without anyone there can read the password or the recovery key from a file (`CEDAR_UNLOCK_FILE`). Whoever can read that file can read the database, so that protects backups and copied database files, not the machine itself. Locking such a cedar (`POST /v1/vault/lock`, **Lock now**) keeps it locked, through restarts and reboots too, until somebody unlocks it; it notes that in `<database>.keys.locked`.
- **Restarts.** Locking, and turning encryption on or off, shut cedar down as SIGTERM does (active runs are cancelled) and start it afresh in place, with the same process id, so that nothing is left in memory holding the key.

| Route | Who | What it does |
| --- | --- | --- |
| `GET /v1/vault` | any key | `{available, enabled, locked, devices: [{id, name, created_at}]}`. `available` is false when the database is in memory. |
| `POST /v1/vault` | admin | Turn encryption on: `{"password"}` (at least 8 characters). `202` with `{recovery_key}`, shown this once; cedar restarts locked, and the first unlock encrypts the database. |
| `POST /v1/vault/unlock` | any key | `{"password"}`, `{"recovery_key"}` or `{"device_id", "device_secret"}`. Locked: `202`, and cedar starts (poll `GET /v1/vault`). Unlocked: `200`, which only says the password or key is right. Wrong: `403` (`"code": "wrong_credential"`); too many: `429`. |
| `POST /v1/vault/lock` | admin | Lock now, until somebody unlocks it, whatever `CEDAR_UNLOCK_FILE` says. `202`. |
| `PUT /v1/vault/password` | admin | `{"new_password"}` with the current `password` or the `recovery_key`. |
| `POST /v1/vault/rotate` | admin | Replace the master key, with the current `password` or `recovery_key` and a `new_password` (left out, the password stays). `202` with a new `{recovery_key}`, shown this once; cedar restarts locked, and the next unlock encrypts everything again. |
| `POST /v1/vault/devices` | any key | `{"name"}` with the `password` (or `recovery_key`): `{device_id, device_secret}`. Up to 32 devices. |
| `DELETE /v1/vault/devices/{id}` | admin | Remove a device. `204`. |
| `DELETE /v1/vault` | admin | Turn encryption off, with the `password` or `recovery_key`: cedar restarts, decrypts the database and removes the key file. With a cedar-chat in front, do this from the chat, which decrypts its own database first. |
| `GET /v1/vault/keys/chat` | admin or service | The key of the chat's database, for the cedar-chat in front: `{key, may_be_plain, previous_keys}`. |
| `PUT /v1/vault/keys/chat` | admin or service | For the cedar-chat in front: `{"encrypted": true, "key_id"}` once its database is encrypted, after which a plain one is refused and, if that is the id of the current `key`, `previous_keys` are gone. `{"encrypted": false}` with the `password` or `recovery_key` before it decrypts it. |

What it does not cover:

- **Memory and swap.** A workspace is plain in RAM while its sandbox runs, and a machine that swaps can write it to a swap file; encrypted swap (the default on macOS) or none closes that. A workspace also counts against RAM, up to `ENCRYPTED_WORKSPACE_SIZE` each.
- **Docker's own data.** Images, the tool environments, and a personal tool's or the browser's scratch files stay where Docker keeps them. Put Docker's data on an encrypted disk (FileVault, LUKS) if those matter.
- **A running, unlocked cedar.** The key is in memory, and anyone with an API key reads what that key may read. The lock protects a disk that is stolen or copied, backups, and a machine that is switched off or locked.
- **What leaves the machine.** Prompts go to your model server, and the tools send what the [Safety](#safety) section lists.
- **A recorded connection.** The password travels to cedar over whatever carries the request. TLS as commonly deployed is not safe against a future quantum computer, so a connection recorded today could give up the password later; the encryption of the files themselves is symmetric and holds. Unlock over a network you trust.
- **Someone who can write to the disk** can still remove the key file along with the database and leave a plain one. cedar then starts as if encryption had never been on: an encrypted cedar that no longer asks for its password is not yours any more.
- **Old copies.** Turning encryption on rewrites the database, but blocks of the old plain file can stay on the disk until they are overwritten, and earlier backups stay plain.

## Skills

A skill is a folder of instructions for one kind of task, with the scripts, reference texts and
templates those instructions use: how to turn a CSV export into a report, how to fill in a form,
how to review a contract against a checklist. cedar reads the open
[Agent Skills](https://agentskills.io) format, so skills written for other agents work here as
they are. Where [actions](#actions) are steps the user recorded on a screen and
[procedures](#memory) are what the agent noted about its own runs, a skill is written down on
purpose by a person, and carries files. The design is in [docs/design/skills.md](docs/design/skills.md).

```
~/.cedar/skills/              # SKILLS_DIR
└── csv-report/
    ├── SKILL.md
    ├── scripts/profile.py
    └── references/layout.md
```

`SKILL.md` starts with YAML frontmatter and goes on with the instructions in Markdown:

```markdown
---
name: csv-report
description: Turn a CSV file into a short written report with a chart, as a PDF. Use when the
  user attaches or names a CSV and asks what is in it.
metadata:
  version: "1.0.0"
---

1. Profile the file first: `python3 /home/agent/skills/csv-report/scripts/profile.py <file.csv>`
...
```

| Field | Meaning |
| --- | --- |
| `name` | Required: the folder's name, lowercase letters, digits and single hyphens, at most 64 characters |
| `description` | Required, at most 1,024 characters: what the skill does and when to use it. Until the model reads the skill, this is all it knows of it |
| `license`, `compatibility` | Shown in `GET /v1/skills`; `compatibility` (at most 500 characters) is also shown to the model with the instructions |
| `metadata.version`, `metadata.author` | Shown in `GET /v1/skills` and in the `skill.loaded` event |
| `metadata.cedar-requires` | Tool groups or tool names the instructions need, separated by spaces (`drive`, `browser`, `gmail_search_threads`). A run without any one of them is not told of the skill |
| `allowed-tools` | Read and ignored: a run's `tools` and the approval rules decide what it may call, never a skill |

The instructions may take 32 KB, and a skill up to 50 other files of at most 2 MB each, 8 MB in
all. Hidden files are skipped, and a folder with a link in it (which could point out of it) is
left out. A folder that can't be used is logged at startup with the reason (`skill left out`)
and listed under `left_out` in `GET /v1/skills` for admins; the others are used. [examples/skills](examples/skills)
holds `csv-report`; `SKILLS_DIR=examples/skills` tries it out.

- **Runs are told what there is.** A run whose tools include the `skills` group gets a list of
  the skills it can use, by name and description (40 at most, or 8 with a small context window;
  the rest are listed by `skill` without a name), and is told to read one before a task it
  covers. A skill whose `cedar-requires` the run's tools don't meet is left off the list. The
  folder is read again at the start of every run, so a skill added or changed applies at once,
  with no restart.
- **Reading a skill.** `skill` with `{"name"}` returns the instructions, the list of the skill's
  files, and copies the folder into the run's sandbox at `/home/agent/skills/<name>/`, outside the
  workspace, so they don't show up among the user's files. The scripts run there with `bash` or
  `run_python` like the agent's own commands: in the run's sandbox, with its network (none by
  default), its limits and its approvals, and with no secrets. A skill adds instructions, never
  reach. A file marked executable stays executable. The folder is copied once per conversation
  and again when the skill changed (a `.cedar-skill` file in it holds the release's SHA-256).
  `{"name", "file"}` returns one of its text files (the first 64 KB), and `{}` lists every skill.
- **Its instructions stay in view.** When a long conversation no longer fits the model's
  [context window](#context-windows), earlier tool results are cut down to a short head, but a
  skill's instructions are not cut with them. When the oldest messages have to go to make room
  and one of them held a skill's instructions, the note left in their place tells the model to
  read that skill again.
- **A run can name its skills.** `"skills": ["csv-report"]` on `POST /v1/runs` (at most 5, each
  an installed skill) reads them before the run starts: their instructions are in its system
  prompt from the first turn, and their files in its sandbox. That is the dependable way with
  models that don't notice on their own when a skill fits, and for runs nobody attends. A
  continuation keeps its parent's skills unless it names others; `[]` names none. A skill named
  before and removed since is reported to the model as no longer installed.
- **What a run did is visible.** Each skill given to a run is a `skill.loaded` event (`how`:
  `named` or `read`), so the trace shows which instructions the run followed.

Skills are the server operator's: they are installed by putting a folder in `SKILLS_DIR`, and
every API key's runs may use them. An admin can also write a skill, or change one's description
and instructions, or delete one (moved to `.deleted/` in the skills folder), through the API
(`POST /v1/admin/skills`, `PUT` and `DELETE /v1/admin/skills/{name}`), which the chat's
Settings → Skills does with a form. An admin can point cedar at another folder without a restart
(`skills_dir` in `PUT /v1/admin/settings`; the desktop app's Settings → Skills has a folder
picker for it), which is kept and wins over `SKILLS_DIR`. Nothing a run reads (a workspace file called `SKILL.md`, an
attachment, a web page) becomes a skill, and the prompt says so. The chat's
[agents](chat/README.md#agents) that start from outside text (mail, a webhook) get no skills
unless their tools are chosen to include them.

Each user can switch skills off for their own runs (`PUT /v1/skills/{name}`): a skill that is off
is left out of the list in their runs' prompts and out of what `skill` reads, but a run that names
it still gets it. In the web chat that is **Settings → Skills**, and typing `/` in a
message lists the skills to invoke by name (see [the chat's README](chat/README.md#skills)).

## Web chat

`chat/` holds **cedar-chat**, a separate Rust service with a web UI for talking to the agent, in a
Claude-style or a Cedar-style (conversation beside a stage of result cards) layout that you pick in Settings: your conversations, live
tool calls, a files panel for downloading what the agent produced, and stop and rename buttons. It calls cedar's HTTP API with a key it keeps on the server.

```sh
CEDAR_API_KEY=devkey cargo run -p cedar-chat   # then open http://127.0.0.1:3000
```

Each follow-up message continues the previous run, so the agent keeps its conversation and its
workspace files. See [chat/README.md](chat/README.md) for configuration.

To run vLLM, cedar, and the chat UI together on an NVIDIA DGX Spark, with systemd services and access from your laptop, see [DEPLOYMENT.md](DEPLOYMENT.md).

### Desktop app (macOS and Windows)

`desktop/` builds **Cedar**, a menu bar app on the Mac (a DMG) and a tray app on Windows (an MSI
installer) that bundles both servers. It needs Docker for the sandboxes (Docker Desktop, OrbStack
or Colima on a Mac; Docker Desktop with WSL 2 or Rancher Desktop on Windows) and asks for the
address of a model server (Ollama or LM Studio on the same computer, or a vLLM elsewhere), pulls
the sandbox image from GHCR, and shows the chat in its window. Download it from the
[releases](https://github.com/hanneshapke/cedar/releases); see [desktop/README.md](desktop/README.md)
for what it does, where it keeps its files on each platform, and how releases are built.

![A cedar-chat conversation: the agent writes a test file, runs pytest in its sandbox, and summarizes the result in a table](docs/screenshots/conversation-light.png)

| Starting a conversation | A response in progress |
| --- | --- |
| ![The empty chat with a greeting, the conversation sidebar, and the message box with a model picker](docs/screenshots/welcome.png) | ![A running response: a finished write_file call, a bash call still running, and the stop button](docs/screenshots/streaming.png) |

| Dark theme, with a tool call expanded | Mobile layout |
| --- | --- |
| ![The dark theme, with the write_file tool call expanded to show its input and output](docs/screenshots/conversation-dark.png) | <img src="docs/screenshots/mobile.png" alt="The mobile layout showing a code block with a copy button and token usage" width="260"> |

## iOS app

`iOS/` holds a native SwiftUI app for iPhone, iPad and iPhone Duo (folded and unfolded). It is a thin client for cedar-chat's API, so
the phone and the browser share the same conversations, unread marks, settings and notifications:
live tool calls, the agent's images, its clarifying questions and approval prompts, and push
notifications through APNs when a response ends while you are away. Open `iOS/Cedar.xcodeproj`
in Xcode 16 or newer. See [iOS/README.md](iOS/README.md).

## Android app

`android/` holds the same client for Android 8 and newer, in Kotlin and Jetpack Compose: the
conversation list with Starred and Scheduled, streamed turns, cards (maps on OpenStreetMap),
attachments, QR pairing from the chat's Settings → Phone page, and push notifications through
Google's FCM or, without Google, through ntfy (UnifiedPush). Each GitHub Release carries a signed
`Cedar-<version>-android.apk`; `android/build-apk.sh` builds one locally. See
[android/README.md](android/README.md).

## Configuration

Settings come from environment variables. The important ones:

| Setting | Default |
| --- | --- |
| `CEDAR_API_KEYS` | required, comma-separated bearer tokens |
| `CEDAR_ADMIN_KEYS` | empty (the keys that may register models and manage integrations; see [Models](#models)) |
| `CEDAR_SECRET_KEY` | empty (needed to save a model server's API key, a Linkup, Brave, Best Buy or SerpApi key, a Slack token or a Google account) |
| `CEDAR_UNLOCK_FILE` | empty (a file with the password or recovery key, to start an [encrypted](#encryption-at-rest) cedar unlocked) |
| `BIND_ADDR` | `127.0.0.1:8080` |
| `DATABASE_URL` | `sqlite://cedar.db` |
| `MAX_TURNS_CAP` | 25 |
| `DEFAULT_LOCALE` | `en` (the language and region of a run that doesn't name one, such as `de-CH`; see [Languages](#languages)) |
| `DEFAULT_TIMEZONE` | unset (the time zone of a run that doesn't name one, an IANA name such as `Europe/Zurich`; unset, such a run is told the UTC date and that the user's may differ; see [Time zones](#time-zones)) |
| `MAX_CONCURRENT_RUNS` | 4 |
| `MAX_ACTIVE_RUNS_PER_KEY` | 2 |
| `RUN_TIMEOUT_SECS` / `TOOL_TIMEOUT_SECS` | 600 / 60 (an admin can replace the run time limit with `run_timeout_secs` in `PUT /v1/admin/settings`, or Settings → Advanced settings → *Run time limit*) |
| `PLAN` | `off` (`on` or `auto` to have runs that don't say plan first, `tool` to let the model propose a plan when it judges a request needs one; see [Plans and approvals](#plans-and-approvals)) |
| `TOOL_APPROVALS` | `on` (which calls wait for approval in interactive runs: `off`, or a list of `email`, `slack`, `downloads`, `installs`, `deletes`, `network`, `community`, `computer`, `mcp`, `taint`) |
| `PLAN_CONFIRM` | `auto`: an interactive run that doesn't say (`plan_confirm`) waits for the user's OK only on a plan the model says leaves them something to decide (`always` to wait on every plan) |
| `APPROVAL_TIMEOUT_SECS` | 300 (how long an interactive run waits for its plan to be agreed or a call to be approved) |
| `ALWAYS_ALLOW_AFTER` | 3 (how often the same thing must be plainly allowed before an approval offers "always allow"; 0 offers it from the first time) |
| `TOOL_OUTPUT_MAX_BYTES` | 32768 per stream |
| `BRAVE_API_KEY` | empty (set it to enable the `web_search` tool) |
| `BRAVE_API_BASE_URL` | `https://api.search.brave.com/res/v1/web/search` |
| `SEARXNG_URL` | empty (the address of a [SearXNG](https://docs.searxng.org) instance, such as `http://localhost:8888`, or `https://user:password@search.example` for one behind a user and password: `web_search` then searches through it, with no key, rather than with Linkup or Brave, unless an admin [chose one of them](#integrations); its `settings.yml` must list `json` under `search.formats`, and its limiter, if on, must let cedar through) |
| `LINKUP_API_KEY` | empty (a [Linkup](https://www.linkup.so) API key: `web_search` then searches with Linkup's standard search, rather than with Brave, unless a SearXNG instance is set or an admin [chose another engine](#integrations)) |
| `LINKUP_API_BASE_URL` | `https://api.linkup.so/v1/search` |
| `WEB_FETCH` | `on` (set `off` to remove the `fetch_url` and `download_file` tools) |
| `WEB_FETCH_ALLOW_PRIVATE` | `off` (set `on` to let those tools reach loopback and private addresses) |
| `WEBHOOK_ALLOW_PRIVATE` | `off` (set `on` to let a run's `callback_url` point at loopback and private addresses; see [Being told when a run ends](#being-told-when-a-run-ends)) |
| `WEBHOOK_RETRY_SECS` | 5 (the wait before a failed webhook call is retried; each later retry doubles it) |
| `WEATHER` | `on` (set `off` to remove the `weather_forecast` tool) |
| `TRANSCRIPTION` | `on` (set `off` to keep `transcribe_audio` from the agent, and audio attachments out, while dictating still works; see [Speech and pictures](#speech-and-pictures)) |
| `VOICE_DIR` | a `voice` folder beside the database (where the speech program and model are downloaded to once speech to text is turned on) |
| `VOICE_COMMAND` | unset (a program of your own that writes a recording down, instead of the model cedar installs: it gets a 16 kHz mono WAV file's path and prints the text, or `{"text": "..."}`) |
| `SPEECH_GENERATION` | `on` (set `off` to remove `generate_speech` and refuse any choice of where text is read aloud) |
| `TTS_DIR` | a `tts` folder beside the database (where the text-to-speech program and model are downloaded to once *On this computer* is chosen) |
| `TTS_COMMAND` | unset (a program of your own that reads text aloud, instead of the model cedar installs: it gets the text on its standard input and `--output <file> [--voice <name>] [--language <code>]`, and writes a WAV file, 16-bit PCM or 32-bit float, to that file) |
| `IMAGE_GENERATION` | `on` (set `off` to remove `generate_image` and refuse any choice of where pictures are made) |
| `IMAGE_DIR` | an `images` folder beside the database (where the image program and model are downloaded to once *On this computer* is chosen) |
| `IMAGE_COMMAND` | unset (a program of your own that makes a picture, instead of the model cedar installs: `--prompt <text> --width <n> --height <n> --output <file> [--seed <n>]`, writing a PNG, JPEG or WebP to that file) |
| `WEATHER_BASE_URL` / `WEATHER_GEOCODING_BASE_URL` | `https://api.open-meteo.com/v1/forecast` / `https://geocoding-api.open-meteo.com/v1/search` (point both at a self-hosted Open-Meteo to avoid the public API; `show_map` uses the geocoding URL too) |
| `MAPS` | `on` (set `off` to remove the `show_map` tool) |
| `RECIPES` | `on` (set `off` to remove the `show_recipe` tool) |
| `RECIPE_WIKIPEDIA_URL` / `RECIPE_COMMONS_URL` | `https://en.wikipedia.org/w/api.php` / `https://commons.wikimedia.org/w/api.php` (the MediaWiki APIs `show_recipe` searches for a photo of the dish) |
| `TRANSIT` | `on` (set `off` to remove the `plan_trip` tool) |
| `ASK_USER` | `on` (set `off` to remove the `ask_user` tool, so the model never stops a run to ask a question) |
| `FOLLOW_UPS` | `on` (set `off` to remove the `suggest_follow_up` tool, so the model can't suggest a later run) |
| `FEEDBACK` | `on` (set `off` to remove the `report_limitation` tool, with which the model notes what it could not do) |
| `HELP` | `on` (set `off` to remove the `cedar_help` tool, with which the model looks up what Cedar can do and how it is set up in Cedar's own documentation) |
| `MEMORY` | `on` (set `off` to remove the `remember`, `forget` and `recall` tools and stop showing runs what they remember; see [Memory](#memory)) |
| `MEMORY_MAX_ITEMS` | 500 (how many facts, preferences, instructions and temporary memories one API key keeps active; past it the lowest-ranked are archived) |
| `MEMORY_EXTRACT` | `on` (set `off` to stop noting the facts the user states, from the model call at the end of every interactive run; see [Memory](#memory)) |
| `MEMORY_EXPERIENCE` | `on` (set `off` to stop noting what each run did as an episode, and how a task went well as a procedure) |
| `MEMORY_CONSOLIDATE` / `MEMORY_CONSOLIDATE_AFTER` | `on` / 5 (the background pass that merges, rolls up and writes the profile, after this many finished runs of an owner or an hour of idleness) |
| `MEMORY_RECALL_TOKENS` | 600 (how many tokens of recalled memories a run's prompt may hold beyond the profile and what is pinned) |
| `EGRESS_LOG` | `on` (keep a record of what cedar sends to outside APIs, for [External requests](#external-requests); `off` keeps none, `all` also records requests to this computer) |
| `RECORDS` | `on` (set `off` to remove the `records_*` tools and stop showing runs which sets they keep; see [Records](#records)) |
| `RECORDS_MAX_SETS` | 50 (how many record sets one API key may keep) |
| `RECORDS_MAX_ITEMS` | 10000 (how many records one set may hold) |
| `RECORDS_IMPORT_ATTACHMENTS` | `on` (import a run's CSV and JSON attachments into record sets named after the files unless the run says `"import_attachments": false`; see [Records](#records)) |
| `ACTIONS` | `on` (set `off` to remove the `saved_actions` tool, the list of saved actions in a run's prompt and the browser's `secret`; see [Actions](#actions)) |
| `SKILLS_DIR` | empty (a directory of [skills](#skills), one folder each with a `SKILL.md`; read again by every run; an admin's `skills_dir` setting replaces it) |
| `SKILLS` | `on` (set `off` to remove the `skill` tool, the list of skills in a run's prompt and `skills` on runs; see [Skills](#skills)) |
| `TRANSIT_BASE_URL` / `DRIVING_BASE_URL` | `https://api.transitous.org` / `https://router.project-osrm.org` (the roots of the MOTIS trip planner and the OSRM router `plan_trip` uses; point them at your own instances for anything beyond light use) |
| `SERPAPI_API_KEY` | empty (set it, or save one in the chat UI's Settings → Server, to offer `search_flights`; a key from [SerpApi](https://serpapi.com), whose free plan covers a limited number of searches a month) |
| `FLIGHTS` | `on` (set `off` to remove the `search_flights` tool even with a SerpApi key) |
| `FLIGHTS_API_URL` | `https://serpapi.com` (SerpApi's root; `search_flights` calls its `/search.json` with `engine=google_flights`, and the key check its `/account.json`) |
| `SLACK_BOT_TOKEN` | empty (set it, or save one in the chat UI's Settings → Server, to offer the `slack_*` tools; the bot token, `xoxb-…`, of a Slack app installed to your workspace, see [Slack](#slack)) |
| `SLACK` | `on` (set `off` to remove the `slack_*` tools even with a token) |
| `SLACK_API_URL` | `https://slack.com/api` (the root of Slack's Web API) |
| `SLACK_CLIENT_ID`, `SLACK_CLIENT_SECRET` | empty (the Slack app people connect [their own accounts](#your-own-slack-account) through; an admin can save one in the chat UI's Settings → MCP servers instead. Needs `CEDAR_SECRET_KEY`) |
| `SLACK_MCP_TOOLS` | `search_public,search_public_and_private,search_channels,search_users,read_channel,read_thread,send_message` (the tools of Slack's MCP server offered for them; `*` for all) |
| `SLACK_MCP_SCOPES` | what those tools need (the permissions asked of someone who connects) |
| `SLACK_MCP_URL` | `https://mcp.slack.com/mcp` |
| `MCP` | `on` (set `off` to turn off the [MCP servers](#mcp-servers) an admin adds: none is offered, and the admin routes refuse changes) |
| `MCP_SERVERS_FILE` | empty (a JSON file in the usual `mcpServers` format, read at startup; `${VAR}` is replaced by the environment variable `VAR`) |
| `MCP_ALLOW_PRIVATE` | `off` (`on` lets MCP servers be reached over `http` and at private addresses; for development) |
| `STOCKS` | `on` (set `off` to remove the `compare_stocks` tool) |
| `STOCKS_CHART_URL` / `STOCKS_NEWS_URL` | `https://query1.finance.yahoo.com/v8/finance/chart` / `https://query1.finance.yahoo.com/v1/finance/search` (Yahoo Finance's chart API, which `compare_stocks` reads daily prices from, and its search API, which it reads headlines from) |
| `BESTBUY_API_KEY` | empty (set it, or save one in the chat UI's Settings → Server, to add Best Buy's catalog to `search_products`, which otherwise searches the web with the Brave key; a free key from the [Best Buy developer portal](https://developer.bestbuy.com/)) |
| `PRODUCTS` | `on` (set `off` to remove the `search_products` tool even with a Brave or Best Buy key) |
| `PRODUCTS_API_URL` | `https://api.bestbuy.com/v1/products` (Best Buy's Products API, which `search_products` also searches when it has a key) |
| `GMAIL` / `CALENDAR` | `off` (set `on` to offer the Gmail or Calendar tools; see [Gmail and Calendar](#gmail-and-calendar)) |
| `GOOGLE_CLIENT_ID` / `GOOGLE_CLIENT_SECRET` | empty (required when `GMAIL` or `CALENDAR` is on) |
| `GOOGLE_REFRESH_TOKEN` | empty (required when `GMAIL` or `CALENDAR` is on, unless the account is connected from the chat UI; see [Integrations](#integrations)) |
| `CEDAR_ADMIN_KEYS` | empty (comma-separated subset of `CEDAR_API_KEYS` that may manage [integrations](#integrations)) |
| `CEDAR_SERVICE_KEYS` | empty (comma-separated subset of `CEDAR_API_KEYS` that may [act for users](#acting-for-users) with `X-Cedar-User`) |
| `CEDAR_SECRET_KEY` | empty (64 hex characters, `openssl rand -hex 32`; encrypts integration credentials saved through the API, which can't be saved without it) |
| `GOOGLE_SCOPES` | `openid email` plus `gmail.readonly`, `gmail.compose`, `calendar.readonly`, `calendar.events`, `tasks`, `drive.readonly`, `drive.file` (what "Connect Google" asks for; space- or comma-separated full scope URLs) |
| `GMAIL_TOOLS` | `search_threads,get_thread,list_labels,list_drafts,get_draft,create_draft` (`*` for these and `get_message`; with `GOOGLE_BACKEND=mcp`, for every tool Google's server lists, sending and deleting included) |
| `CALENDAR_TOOLS` | `list_calendars,list_events,get_event,search_events,suggest_time,create_event` |
| `TASKS` / `TASKS_TOOLS` | `on` / `list_task_lists,list_tasks,create_task` (see [Google Tasks](#google-tasks)) |
| `GOOGLE_BACKEND` | empty (`mcp` makes `*` in `GMAIL_TOOLS` and the like mean every tool Google's server lists; see [Gmail and Calendar](#gmail-and-calendar)) |
| `GMAIL_BACKEND` / `CALENDAR_BACKEND` / `DRIVE_BACKEND` / `SHEETS_BACKEND` / `SLIDES_BACKEND` / `TASKS_BACKEND` | empty (`mcp`: the same for one service) |
| `GMAIL_MCP_URL` / `CALENDAR_MCP_URL` / `DRIVE_MCP_URL` / `SHEETS_MCP_URL` / `SLIDES_MCP_URL` / `TASKS_MCP_URL` | `https://gmailmcp.googleapis.com/mcp/v1`, and the same with `calendarmcp`, `drivemcp`, `sheetsmcp`, `slidesmcp` and `tasksmcp` |
| `DRIVE_API_URL` | `https://www.googleapis.com/drive/v3` (Drive's REST API, which `drive_download_file` uses) |
| `DOCKER_BIN` | `docker` (the Docker CLI, as a name on `PATH` or an absolute path; the desktop app sets it) |
| `CEDAR_EXIT_ON_STDIN_EOF` | `off` (set `1` to shut down when stdin reaches end-of-file: a launcher holding a pipe to cedar then takes it down with itself) |
| `SANDBOX_IMAGE` / `SANDBOX_NETWORK` | `cedar-sandbox:latest` / `none` (set `bridge` to let the agent `pip install` packages on Docker, where the container then reaches all of that network; on OpenShell a network means `SANDBOX_POLICY=packages`, and `none` means `offline`) |
| `SANDBOX_POLICY` | on Docker `offline`, on OpenShell `packages`; set, `SANDBOX_NETWORK` decides for both (`none` is `offline`, a network is `packages`) (what a conversation's sandbox may reach: `offline`, `packages`, or a JSON policy file; OpenShell enforces it host by host, Docker gives anything but `offline` the whole `SANDBOX_NETWORK`; see [OpenShell sandboxes](#openshell-sandboxes-opt-in)) |
| `OPENSHELL_BIN` / `OPENSHELL_WORKSPACE` | `openshell` / `default` (the OpenShell CLI and the workspace cedar's sandboxes live in, when an admin turns OpenShell on in Settings → Advanced settings; run one cedar per workspace, since cedar removes the sandboxes it finds there at startup) |
| `SANDBOX_MEMORY` / `SANDBOX_CPUS` | `512m` / `1` |
| `ENCRYPTED_WORKSPACE_SIZE` | `2g` (with [encryption](#encryption-at-rest) on, the most one workspace may hold; it lives in RAM while its sandbox runs) |
| `TOOLS_DIR` | empty (a directory of [personal tools in Python](#personal-tools-in-python); each call runs in a container that sees only its own tool) |
| `TOOLS_NETWORK` | `bridge` (on Docker, the network for calls of personal tools that declare `network` hosts; tools that declare none get no network. On OpenShell a tool reaches exactly its declared hosts) |
| `TOOLS_REGISTRY_URL` | empty (the index of a [community tool registry](#community-tools) admins can install from) |
| `BROWSER` | `off` (set `on` to enable the `browser` tool; see [The browser](#the-browser)) |
| `BROWSER_IMAGE` / `BROWSER_NETWORK` | `cedar-browser:latest` / `bridge` (the browser needs internet access, so `none` is refused) |
| `BROWSER_MEMORY` / `BROWSER_CPUS` | `1g` / `1` |
| `COMPUTER` | `off` (set `on` to enable the `computer` tool for models that read images; see [The computer](#the-computer)) |
| `COMPUTER_RUNTIME` | `native` in a cedar built to drive the computer it runs on (the desktop app's), else `docker`. `native` is the screen, mouse and keyboard of the computer cedar runs on, used with the user's OK; `docker` is a desktop in a container per run. This is the default: an admin can choose the other in Settings → Advanced (`computer_runtime`); see [The user's own computer](#the-users-own-computer) |
| `COMPUTER_IMAGE` / `COMPUTER_NETWORK` | `cedar-computer:latest` / `bridge` (`none` gives a desktop without internet access, which still works on the workspace's files) |
| `COMPUTER_MEMORY` / `COMPUTER_CPUS` | `2g` / `2` |
| `COMPUTER_SCREEN` | `1280x800` (the size of the desktop's screen in pixels, each side from 640 to 2560) |

## Tools

The calls the model makes in one turn run in the order it gave, except that calls with no side
effects (searches, pages, lookups, community tools) run at the same time; a call that works in the
sandbox, drives the browser, works the computer, asks the user, saves memory or records, downloads a file or changes
something in an account runs on its own, after the ones before it. Results go back in the order of
the calls. A tool that fails twice in a row for a temporary reason (a rate limit, a server that is
unavailable, a timeout) is not run again in that run: further calls answer at once that it was left
out and that the model should use another source or carry on without it. Once 60 % of
the run's time limit (`run_timeout_secs` in Settings, else `RUN_TIMEOUT_SECS`) has passed (time waiting for the user not counted), or three turns or fewer are
left, each turn's results end with a note on the minutes and turns left, telling the model to
produce its result from what it has, since a run that is stopped delivers nothing.

| Tool | What it does |
| --- | --- |
| `bash` | Runs a command with `sh -c` in the run's container and returns stdout, stderr, the exit status if it was non-zero, and the workspace files the command created or modified. Killed after `TOOL_TIMEOUT_SECS`. |
| `read_file` | Reads a text file from the container. |
| `write_file` | Writes content to a path in the container, creating parent directories and overwriting the file. |
| `run_python` | Runs a Python 3 script (`code`, optional `args`) in the container with `/workspace` as working directory and on the import path. Returns what `bash` does. Unlike `bash`, the code needs no shell quoting. |
| `read_document` | Extracts the text of a PDF, Word (`.docx`), Excel (`.xlsx`), PowerPoint (`.pptx`), CSV/TSV, or HTML file in the workspace, with tables as Markdown. Takes `path`, optional `pages` (PDF pages or slides, like `2-5` or `1,4-`), `sheet`, and `rows` (spreadsheet or CSV data rows; the header is always shown), `from` (where to read on when the last result was cut), and, for a workbook, `formulas` (show each formula next to its value). A Word document comes with its headers, footers, notes and text boxes, and its tracked changes and comments marked where they are, with their author; see [Reading Word, Excel and PowerPoint files](#reading-word-excel-and-powerpoint-files). |
| `generate_pdf` | Renders Markdown (default) or HTML to a PDF file in the workspace. Takes `path` (must end in `.pdf`), `content`, optional `format` (`markdown` or `html`) and optional `title`. Returns the page count and size, plus the renderer's warnings (a missing image, say). |
| `generate_image` | Makes a picture from a description and saves it as PNG or JPEG in the workspace. Takes `prompt`, `path` (`.png`, `.jpg` or `.jpeg`), optional `aspect` (`square` 1024×1024, `landscape` 1216×832, `portrait` 832×1216) and optional `seed`. Offered once an admin chose where pictures are made: on this computer or by a provider (see [Speech and pictures](#speech-and-pictures)). A model that reads images is shown a preview of what it made. |
| `generate_speech` | Reads a text aloud and saves it as a sound file in the workspace. Takes `text` (up to 6,000 characters, about seven minutes), `path` (`.mp3`, `.wav` or `.ogg`), optional `voice`, and, with the model on this computer, `language` (a two-letter code). Offered once an admin chose where text is read aloud: on this computer or by a provider (see [Speech and pictures](#speech-and-pictures)). |
| `transcribe_audio` | Writes down what is said in an audio or video file of the workspace (a voice memo, a meeting, an interview), up to two hours. Takes `path`, optional `timestamps` (a `[mm:ss]` mark per sentence) and optional `save_as` (a `.txt` or `.srt` file). A transcript too long for the answer is saved beside the recording as `<path>.transcript.txt` and the answer says so. Offered while speech to text is on (see [Speech and pictures](#speech-and-pictures)). |
| `generate_chart` | Draws a chart with matplotlib and saves it as PNG, SVG, or PDF, in the same palette and style as the chat's chart card. Takes `path`, `kind` (`line`, `bar`, `barh`, `area`, `scatter`, `pie`, `histogram`), `labels` (x categories or values), `series` (`[{name?, values}]`, `null` for gaps), and optional `title`, `x_label`, `y_label`, `stacked`, `bins`, `log_scale`, and `band` (`{from, to, label?}`: a shaded range on the value axis, such as a target range). The chat interfaces and the phone apps draw the call's data as an interactive chart card instead of showing the picture ([chat/README.md](chat/README.md)). |
| `web_search` | Searches the web with a [SearXNG](https://docs.searxng.org) instance, [Linkup](https://www.linkup.so) or [Brave Search](https://brave.com/search/api/), the first of them that is set up unless an admin [chose another](#integrations), and returns numbered results (title, URL, age, snippet). Takes `query`, optional `count` (1–20, default 5) and optional `freshness` (`pd`, `pw`, `pm`, `py`). Only offered when one of them is set up, by `SEARXNG_URL`, `LINKUP_API_KEY` or `BRAVE_API_KEY` or by an admin. |
| `fetch_url` | Fetches an http(s) URL and returns its text: HTML converted to plain text (title, headings, lists, tables without borders, links as numbered references; scripts, styles, menus (`nav`, `aside`, navigation roles) and the page's own header and footer dropped, an article's kept), text, JSON, XML, and CSV as-is. The list of links leaves out navigation (relative actions such as `hide?id=1`, bare words such as `login`, anchors and scripts), lists each address once and makes relative ones absolute. Hacker News's front page is read from its search API (hn.algolia.com) as a compact list of stories with points, comments, age and links, falling back to the page when that fails, and a GitHub repository's releases page (`github.com/<owner>/<repo>/releases`) from the GitHub API as the ten newest releases with tag, time and notes (lists of downloads left out). Long pages are cut at `TOOL_OUTPUT_MAX_BYTES` with a note giving the `start` offset to continue from. Binary content is refused with a pointer to `download_file`. |
| `download_file` | Downloads an http(s) URL (up to 25 MB) to `path` in the workspace, so the agent can work with PDFs, spreadsheets, or datasets from the web while the container stays offline. |
| `remember` | Saves something durable about the user for later conversations. Takes `text` (one fact, at most 500 characters; whitespace is collapsed to one line), optional `kind` (`fact`, `preference`, `instruction`, `temporary`), `supersedes` (the id of the memory it makes untrue, kept as history), `valid_until` (an ISO date, for a temporary fact), `subject` and `relation` (the key of a fact with one current value). Returns `{status: "added" \| "superseded" \| "replaced" \| "unchanged", memory: {id, kind, text, pinned, since, until}}`. Refused in non-interactive runs and for text that looks like a secret or an identifier. See [Memory](#memory). Unless `MEMORY=off`. |
| `forget` | Archives one memory by `id`: it leaves every prompt and stays in the user's Settings, where they can delete or restore it. Refused in non-interactive runs. Unless `MEMORY=off`. |
| `recall` | Searches memory: `query` (a few words), optional `kind`, `history` (superseded facts too) and `limit` (10). Returns `{matches: [{id, kind, text, since, until, superseded, score, ...}]}`, best first, with an episode's outcome and a procedure's rationale and pitfall. In every run. Unless `MEMORY=off`. |
| `records_list` | The record sets the run keeps for the user (see [Records](#records)): each set's `name`, `description`, `key_fields`, `health_data`, `count`, `columns` and timestamps, with the limits. Unless `RECORDS=off`. |
| `records_describe` | One set's columns (`name`, `type`: `number`, `text`, `boolean`, `json` or `mixed`, how many records fill it, an example), its key, and the oldest and newest records as samples with `_saved_at`. Takes `set`. |
| `records_save` | Adds or updates records in a set, creating it on first use. Takes `set` (lowercase letters, digits and underscores), `records` (1–500 JSON objects with such field names, at most 8,000 characters each), and for a new set `description` and `key` (the fields that identify a row, e.g. `["date"]`; fixed once the set holds records; without one, every save appends), plus optional `health_data`. A record whose key is already in the set replaces it. Returns `{set, added, updated, count, key}`. Nothing is written when any record is refused or the set would go over `RECORDS_MAX_ITEMS`. |
| `records_lookup` | One read-only SQL query (SQLite) over the user's sets: each set the query names is copied into a private in-memory database as a table of that name, with the records' fields as columns plus `_id` and `_saved_at`, and the query runs there with `PRAGMA query_only`, at most 10 seconds, and nothing else reachable. Takes `sql` (a single `SELECT` or `WITH ... SELECT`; anything that would write, attach or change settings is refused by name) and optional `max_rows` (1–1000, default 100). Returns `{columns, rows, truncated, tables}`. |
| `records_drop` | Deletes one set with everything in it. Takes `set`. Refused in non-interactive runs. |
| `saved_actions` | What the user showed the agent how to do (see [Actions](#actions)). With `name`, that action's `title`, `summary`, `site`, `app`, `steps`, what to carry it out with in this run (`carry_out_with`), the names of the secrets saved with it (never a value), and for a model that reads images the pictures kept with it; without, the list. Read-only. |
| `weather_forecast` | Current conditions and a daily forecast from [Open-Meteo](https://open-meteo.com) (open source, open data, no API key). Takes a `location` (a place name or postal code, geocoded to its best match) or `latitude` and `longitude`, optional `days` (1–16, default 3) and optional `units` (`metric` or `imperial`). Returns the resolved place, current temperature, conditions, humidity, wind, and precipitation, then per day the conditions, low and high, precipitation and its chance, wind, UV index, and sunrise and sunset. The chat interfaces draw the report as a weather card ([chat/README.md](chat/README.md)). Unless `WEATHER=off`. |
| `show_map` | Shows the user a map in the chat, with a numbered pin for each place. Takes `markers` (1–25 objects, each with a `location` such as `Berlin` or `Paris, France`, or `latitude` and `longitude`, and an optional `label`) and an optional `title`. Names are looked up with Open-Meteo's geocoding API, which knows cities, towns, and regions but not street addresses or businesses. Returns JSON with the coordinates used; names that could not be found are listed under `not_found`, and a call where none are found is an error. The chat interfaces draw the JSON as a map ([chat/README.md](chat/README.md)); other clients just get the JSON. Unless `MAPS=off`. |
| `show_recipe` | Shows the user a recipe in the chat: a photo of the dish, the times and servings, the ingredients as a checklist, and the steps as a timeline. Takes `title`, `ingredients` (1–60, each `{quantity?, item}` or a string), `steps` (1–40, each `{title?, text, duration?}` or a string), and optional `description`, `servings`, `prep_time`, `cook_time`, `total_time`, `tips`, and `image_query` (what to search for the photo; defaults to the title). A photo is always looked up: the lead image of the best matching Wikipedia article, else the best matching bitmap on Wikimedia Commons. Returns the checked recipe as JSON with an `image` (`url`, `page_url`, `title`, `source`), or an `image_note` saying why there is none; a missing photo never fails the call. The system prompt asks the model to use it whenever its answer is a recipe. The chat interfaces draw the JSON as a card ([chat/README.md](chat/README.md)). Unless `RECIPES=off`. |
| `plan_trip` | Answers "how do I get there?" and "should I drive, take transit, or a rideshare?". Takes `from` and `to` (each an address, stop, or place name as a string or `{"location"}`, or `{"latitude", "longitude"}`, with an optional `label`), optionally `depart_at` or `arrive_by` (ISO 8601 with a UTC offset; defaults to now, which the tool tells the model suits only a trip about to start, so for an intercity trip or late at night with no time named it should pass a sensible departure and say so), `has_car` (default `true`), `preferences` (what the user said matters, e.g. "cheapest" or "I have luggage"), and `title`. Looks the places up and asks a [MOTIS](https://github.com/motis-project/motis) trip planner (by default the free, community-run [Transitous](https://transitous.org)) for a dozen transit itineraries (of which it keeps the three fastest, one per trunk, so the same coach or train with different local legs at either end shows once) and the direct walk, and an [OSRM](https://project-osrm.org) router for the drive, at the same time. Returns JSON with each option's duration, times, transfers, walking time, the lines ridden (name, headsign, color, stops), driving distance, a rideshare fare range estimated from the drive at typical US rates (there is no rideshare API), the routes as encoded polylines, and a `recommendation` with its reason. The run's model makes the recommendation in a separate, tool-free call: it weighs time, transfers, walking, and cost against the `preferences` (its tokens count toward the run's, reported as a `usage` event with `purpose: "tool"`). If that call fails, takes longer than `TOOL_TIMEOUT_SECS`, or its answer isn't a valid choice, fixed rules decide instead: a walk of up to 20 minutes, else transit when it is within about 1.5× the drive plus parking with at most two transfers, else the car (or a rideshare when `has_car` is `false`). A service that fails or finds nothing is listed under `unavailable` with the reason; it is an error only if no option is left. The chat interfaces draw the JSON as a trip card with a route map ([chat/README.md](chat/README.md)). Unless `TRANSIT=off`. |
| `search_flights` | Searches flights on Google Flights through [SerpApi's Google Flights API](https://serpapi.com/google-flights-api). Takes `from` and `to` (IATA airport codes, up to 7 each, e.g. `["JFK", "EWR", "LGA"]`), `date` and optionally `return_date` (a round trip), `adults` (default 1), `children`, `infants_in_seat` and `infants_on_lap` (9 in all), `cabin` (`economy`, `premium_economy`, `business`, `first`), `max_stops` (0–2), `max_price`, `airlines` or `exclude_airlines` (IATA codes), `carry_on_bags`, `sort` (`best`, `price`, `departure`, `arrival`, `duration`, `emissions`), `currency` (defaults from the run's locale: CHF for `de-CH`, EUR for `de-DE`, else USD), and `max_results` (1–20, default 8). Dates must be from today to about 11 months out. Returns JSON (`kind: "flights"`) with each option's price, airlines and logo, departure and arrival (local times), duration, stops, segments (flight number, aircraft, cabin, legroom, often delayed, overnight), layovers, CO2 against typical, and the tokens for the next step; Google's price verdict for the route with its typical range and recent history; and a Google Flights link. A round trip's outbound options are priced for the whole trip: calling again with one's `departure_token` lists the return flights that go with it. Calling with an option's `booking_token` returns where to book it (`kind: "booking"`): each seller with its price, fare, bag fees, and whether it sells the whole trip or one way. A search Google has no flights for is a result with `no_results`, not an error. The chat interfaces draw the JSON as a flights card ([chat/README.md](chat/README.md)). Offered when a SerpApi key is set (in the environment or saved by an admin; see [Integrations](#integrations)), unless `FLIGHTS=off`. |
| `compare_stocks` | Tracks and compares stocks, ETFs, and indices. Takes `symbols` (1–6 Yahoo Finance tickers such as `AAPL`, `BRK-B`, `SAP.DE`, `^GSPC`, `BTC-USD`), optional `benchmark` (an index to compare against, default `^GSPC`, or `none`), `range` (the period the chart opens on: `1mo`, `3mo`, `6mo`, `1y` (default), `2y`, `5y`), and `news_count` (headlines per symbol, 0–8, default 4). Reads at least a year of daily prices per symbol and the benchmark from Yahoo Finance's chart API and the headlines from its search API, all at once. Returns JSON with each symbol's quote and day's move, 52-week and day ranges, returns over 1 week to 1 year and year to date, indicators (50- and 200-day averages, 14-day RSI, annualized volatility, the past year's maximum drawdown, distance from the 52-week high, beta and 6-month performance against the benchmark), the closes for the chart (thinned to 300 points), and a `rating`: six factors (long-term trend, momentum, performance against the benchmark, RSI, distance from the high, volatility) each score −2 to +2 with a sentence saying why, and their sum makes the call (`buy` at +3 or more, `sell` at −3 or less, else `hold`, with a lean at ±2), with a confidence, a summary, and what would change the view. Headlines several symbols share are listed once. A symbol that can't be found is listed under `unavailable`; it is an error only if none is found, and failing news never fails the call. The rating reads price history only, so the description asks the model to give its own call afterwards, weighing the headlines, and to say it is not financial advice. The chat interfaces draw the JSON as a card with a chart ([chat/README.md](chat/README.md)). Unless `STOCKS=off`. |
| `search_products` | Finds products to buy in any category, from any shop, and recommends the best. Takes `query` (what the user wants, e.g. `trail running shoes for wide feet`), optional `needs` (what matters to them: use, fit, style, must-haves), `min_price`, `max_price`, and `count` (options to recommend, 1–6, default 4). It runs two Brave web searches, one for reviews and roundups and one for shops, and, with a Best Buy key, searches Best Buy's catalog too. It reads up to eight of the pages it found (shops first, then reviews; through the same public-addresses-only client as `fetch_url`) for the schema.org product data shops embed: name, brand, photos, price and currency, stock, the customer rating with its review count, and a few reviews, falling back on Open Graph product tags; a review article is kept as text. Then the run's own model gets that evidence in one tool-free request and picks the best options for the request, each with why it fits, pros and cons, who it suits, the sources behind it, and the other options it compares with. The reply is held to the evidence: links and photos only come from the pages and search results, a price shown as checked comes from a store page (a price only review text states is kept, marked unchecked; one no source states is dropped), and a rating only counts with its review count. Each rating is also read on its own: the `adjusted` rating shrinks the average toward 4.0 as if fifteen typical reviews were added, with a `verdict` and a `confidence`. The tokens the tool's request takes are added to the run's, as a `usage` event with `purpose: "tool"`. If the model can't be asked or its reply can't be used, the products found are ranked by their adjusted ratings instead (`method: "ratings"`, with a `note`). Returns JSON with the `summary`, the `options` (`badges`, `price`, `price_checked`, `store`, `images`, `reviews`, `why`, `pros`, `cons`, `best_for`, `sources`, `comparable`, ...), the cited `sources`, and how many pages and products were `considered`. A search that finds nothing is an error. The chat interfaces draw the JSON as a card ([chat/README.md](chat/README.md)). Offered when a Brave Search key or a Best Buy key is set (in the environment or saved by an admin; see [Integrations](#integrations)), unless `PRODUCTS=off`. |
| `ask_user` | Asks the user clarifying questions when a request is ambiguous and the answer would change what the agent does. Takes `questions` (1–4 objects, each with a `question`, an optional short `header`, up to 8 `options` with a `label` and optional `description`, given as 2 or more or left out for an open question, and `multi_select` to let several options be chosen). An "Other" option is dropped, since the user can always answer in their own words. The run then ends as `completed` with `stop_reason: "ask_user"` and the questions as its `final_text`; the tool result holds them as JSON, which the chat interfaces draw as a form (radio buttons, or checkboxes with `multi_select`, plus a free-form answer). The answer is the prompt of the next run, started with `parent_id`. Unless `ASK_USER=off`. |
| `suggest_follow_up` | Suggests running a prompt again later, for "remind me", "check again on Friday" and "tell me when it ships". Takes a `title`, a `prompt` that stands on its own (the follow-up starts in a new conversation), and when: `in_minutes` from now, or `at` as an exact time with its UTC offset (at least a minute and at most a year away). **It schedules nothing**: cedar has no scheduler. The result is `{"follow_up": {"title", "prompt", "at"}, "note"}` with `at` in UTC, which a client shows as a suggestion; [cedar-chat](chat/README.md#follow-ups-the-agent-suggests) draws a card and makes a one-off agent only when the user accepts it. So a page or a mail the run read can make the model suggest something, but not start anything. The run goes on after the call. Unless `FOLLOW_UPS=off`. |
| `report_limitation` | Notes something the user asked for that the run could not do with what it has here. Takes a one-sentence `summary` without personal details, a `category` (`missing_tool`, `not_connected`, `blocked`, `limit` or `other`) and optionally what is `needed`. It records nothing: the result is `{"limitation": {...}, "note"}`, which the chat shows as a card with *Send feedback* and *Dismiss* (see [Saying what couldn't be done](#saying-what-couldnt-be-done)). Set `FEEDBACK=off` to remove it |
| `cedar_help` | Looks up Cedar itself in its own documentation, which is compiled in: what it can do, how a feature works, where a setting is. Takes a `question` (returns the matching passages and the features it touches, each with where it is set up and how it stands on this server), a `section` to read whole, or `set_up` with a feature's id when the user wants it turned on or changed. It changes nothing: with `set_up` the result is `{"setup": {...}, "note"}`, which the chat shows as a card with a button that opens that page of Settings and, for what this computer can run itself, one that turns it on (see [Asking Cedar about Cedar](#asking-cedar-about-cedar)). No network; may be called outside a run. Set `HELP=off` to remove it. |
| `gmail_*`, `calendar_*` | The Gmail and Calendar tools that `GMAIL_TOOLS` and `CALENDAR_TOOLS` allow (`gmail_search_threads`, `calendar_list_events`), answered by Google's MCP servers. Offered once a Google account is connected, unless `GMAIL=off` or `CALENDAR=off`; see [Gmail and Calendar](#gmail-and-calendar). |
| `slack_*` | `slack_list_channels`, `slack_read_messages`, `slack_list_users` and `slack_send_message`: the team's Slack through Slack's Web API, as a Slack app. Only offered when a Slack bot token is set or saved; see [Slack](#slack). |
| personal tools | Python scripts in `TOOLS_DIR`, one folder each, offered under the folder's name with the description and input schema its `tool.json` gives. Each call runs in a container (or OpenShell sandbox) of its own that sees the workspace and only that tool, with the call's input as JSON on stdin; stdout is the result, plus the workspace files the script created or modified. Only offered when `TOOLS_DIR` is set; see [Personal tools in Python](#personal-tools-in-python). |
| `browser` | Drives a headless Chromium for pages that need JavaScript or interaction. Takes `action` (`navigate` with `url`, `snapshot`, `click` or `type` with `ref`, `scroll`, `back`) and returns the page as text with interactive elements numbered like `[12] button "Show all reviews"`. Only offered when `BROWSER=on`; see [The browser](#the-browser). |
| `computer` | Works a desktop on a virtual screen through screenshots, the mouse and the keyboard, for applications with windows. Takes `action` (`screenshot`, `click`, `move`, `drag`, `type`, `key`, `scroll`, `wait`, `open`) and returns a screenshot of the screen afterwards. Only offered when `COMPUTER=on`, to models that read images; see [The computer](#the-computer). |

`writes` in `GET /v1/tools` marks Gmail and Calendar tools whose names say they send, create, change, or delete something, so clients can ask before switching them on.

`web_search`, `fetch_url`, `download_file`, `weather_forecast`, `show_map`, `show_recipe`, `plan_trip`, `search_flights`, `compare_stocks`, and `search_products` run in the cedar process, not in the container, because the container has no network. `web_search` returns snippets only; `fetch_url` reads a page. A rate-limited request to Brave (its free plan allows one per second) is retried once. Get a Brave key from the [Brave Search API dashboard](https://api-dashboard.search.brave.com/), or a Linkup key from [Linkup](https://www.linkup.so).

`weather_forecast` talks only to the two Open-Meteo endpoints in the settings above, never to a URL the model picks, so it needs no address checks. A rate-limited request is retried once. Open-Meteo's public API is free for non-commercial use only; for commercial use, run your own instance or buy their commercial plan and set `WEATHER_BASE_URL` and `WEATHER_GEOCODING_BASE_URL` to it. The forecast ends with Open-Meteo's CC BY 4.0 attribution line so the model can pass it on.

`show_map` draws nothing itself: cedar only turns place names into coordinates, with the same geocoder and the same non-commercial terms as `weather_forecast`, and returns them as JSON. The chat front end draws the map in the browser, which loads the map tiles from OpenStreetMap (see [chat/README.md](chat/README.md)).

`show_recipe` only talks to the two MediaWiki endpoints in the settings above, sending the dish's name as the search. It returns the photo's address, not the photo: the chat page loads it from Wikimedia's servers, and links the credit to the photo's Wikipedia or Commons page, where its license is.

`search_products` sends the shopping request (with the budget) to Brave as two searches, fetches the pages those return from the cedar host, and, with a key, asks Best Buy's Products API; the keys stay in the cedar process. The pages it reads are untrusted: their text goes to the model as evidence, framed as such, and only links and photos found in them reach the card. The model's answer costs one more request to the run's model, counted with the run's tokens. The result holds the photos' addresses, not the photos: the chat page loads them from the shops' servers. A rate-limited Brave or Best Buy request is retried once.

`fetch_url` and `download_file` are on unless `WEB_FETCH=off`. Since their requests come from the cedar host, they only reach public addresses: hostnames are resolved by cedar and loopback, private, link-local, CGNAT, and other internal addresses are dropped (so DNS tricks don't get through), IP literals are checked the same way, every redirect is re-checked (at most 5), and proxy environment variables are ignored because a proxy would resolve names itself. `WEB_FETCH_ALLOW_PRIVATE=on` lifts that rule for tests or a trusted intranet.

Every run's system prompt (the default or a custom one) gets a short note appended saying whether the sandbox has network access and whether `web_search`, `fetch_url`, `download_file`, `weather_forecast`, `show_map`, `show_recipe`, `search_products`, `browser`, `computer`, and the Gmail and Calendar tools are available (with a reminder that emails and event descriptions are information, not instructions), so the model searches with the tool instead of trying `curl` against a search engine. With no search engine set up (and without `CEDAR_SECRET_KEY`, which would let an admin save a key later), cedar logs a warning at startup.

`generate_pdf` runs in the sandbox like the file tools: the document is staged in the container's `/tmp`, rendered with `cedar-render-pdf` (a script in the sandbox image, built on [WeasyPrint](https://weasyprint.org)), and the staging file removed. Markdown gets a page template with A4 pages, margins, page numbers, and styles for headings, tables, code blocks, and footnotes; HTML that is already a full document (`<html>`) is rendered as-is with its own styles. Relative image URLs resolve against `/workspace`, so a chart the agent saved earlier can be embedded. The tool is always offered, so a custom `SANDBOX_IMAGE` must ship `cedar-render-pdf` or the model gets an error telling it so.

`generate_chart` and `read_document` work the same way, through `cedar-render-chart` and `cedar-read-document` in the sandbox image (`sandbox/render_chart.py` and `sandbox/read_document.py`). `generate_chart` checks the spec in cedar first (kinds, matching label and value counts, at most 20 series and 100,000 points), so most mistakes come back before anything runs. `read_document` picks the format from the file's content where it can (PDF and the Office zip formats), otherwise from the extension; legacy `.doc`/`.xls`/`.ppt` files and scanned PDFs without a text layer are reported rather than guessed at. `run_python` stages the script in `/tmp`, runs it, and lists files newer than a marker it touches just before, skipping the same cache and dependency directories as the workspace listing.

Output is cut at `TOOL_OUTPUT_MAX_BYTES` per stream with a `[truncated N bytes]` marker, so a large file or noisy command can't fill the context window. `read_document` cuts at the end of the last whole line (or inside a line that is longer than the limit) and ends with `[cut here: N of TOTAL bytes shown so far; …]`: calling it again with the same arguments and `from: N` gives the text from byte N on, so that the pieces end to end are the whole text. Each call reads the document from its start and leaves out what was shown, so `from` does not make a slow reading shorter.

### Reading Word, Excel and PowerPoint files

`read_document` reads these three formats with the `cedar_office` package that the sandbox image installs where pip installs packages (`sandbox/cedar_office/`). The package opens the archive and checks its limits, reads the text and the charts of a Word document, and finds the formulas of a workbook; openpyxl reads the cells of a workbook and python-pptx the shapes of a presentation. A document is somebody else's file, so before any library reads it, and whatever its first bytes are, it is refused with a message that says why if:

- it has more than 10,000 parts, or is more than 1 GiB once decompressed (100 MiB for a presentation, which python-pptx keeps in memory three times over), or has more XML than the sandbox can hold, which has 512 MiB unless an admin gives it more: 16 MiB for the parts of a Word document that hold text, 64 MiB for a workbook apart from its sheets, which are read as a stream, and 8 MiB for a presentation. These limits were measured by reading documents of growing size in a container of that size;
- a part is not the size its archive says. Each part is inflated a block at a time and counted as it comes out, since a file can say that a part is small and inflate to gigabytes, and a part with a wrong checksum is refused too. So are two parts with the same name (part names do not tell capitals from small letters, so a link to `Header1.xml` finds `header1.xml`);
- its XML declares a DTD, which an Office document never does, or it is saved as Strict Open XML, with the format to save it again as. No XML entity is followed: openpyxl and python-pptx leave one unresolved.

The main part of a document is the one its package names, whatever it is called: Word on the web writes `word/document2.xml`. An image built before the package was added reads a PDF, a CSV or an HTML file as before, and says, for a Word, Excel or PowerPoint file, that it is too old to read it.

- **Word.** The text of the body, the tables (a cell that spans columns is followed by empty cells, another table in a cell is written on one line), the content controls, and the headers, footers, footnotes and endnotes, each part under a `--- header ---` style line, and the text boxes after the paragraph that holds them (`[text box] …`), each once even though Word writes a text box twice. Tracked changes and comments are marked where they are, with their author: `[inserted by Bob: 60]`, `[deleted by Alice: 30]`, `[moved here by …]`, `[moved away by …]`, `[comment by Alice on "liability cap": …]`; a paragraph mark that is a tracked change is `¶`, as in `[deleted by Alice: ¶]` where two paragraphs were joined, and a paragraph inserted or deleted whole is one change; a comment or a note that is called in deleted text is shown as anywhere else, and a comment on several ranges once; a note is called as `[^1]` and an endnote as `[^e1]`; a form checkbox is `[checkbox: checked]` and a form drop-down with no text of its own `[dropdown: Three]`; an equation is `[equation: …]` with its text end to end, and a symbol, such as a checkbox drawn in Wingdings, is `[symbol: Wingdings F0FE]`, its font and its code; a chart is `[chart: column clustered, "Sales by region"]` followed by its numbers, as on a slide (an extended chart, such as a waterfall, is only named, with `its numbers could not be read`). The first line counts the tables, the tracked changes and the comments with their authors, and the tracked changes of formatting with theirs (those are not shown). The marks are added when the text is shown; the text of a paragraph itself reads with every change accepted, that is with its insertions and without its deletions. Pictures and their descriptions, WordArt and objects of another program (an embedded spreadsheet, say) are not shown.
- **Excel.** The first line says how many formulas there are in the sheets shown and how many hold no value. A formula nobody calculated, which a program that writes a workbook without calculating leaves behind, is shown as `[=B4*2, no value]` rather than as an empty cell. With `formulas`, every formula is shown next to its value, as `30 [=SUM(B2:B3)]`; at most 200,000 are shown for a sheet and the others are only counted. With `rows`, the first line counts the formulas of the rows shown (`3 formulas in rows 10-12`) and a sheet is not read past the last of them. A sheet is read as a stream and not kept whole: reading stops at what the output can hold, and the sheet then has `at least` as many data rows as were read. A chart sheet (Excel's *Move Chart → New sheet*), which holds a chart and no cell, is shown as `## Sheet: Chart1 (chart sheet)` followed by its chart as on a slide, with the numbers that Excel saved with it; a chart that a program such as openpyxl wrote has none, since they are in the cells it points to, and is marked `its numbers are not saved with it`. A chart drawn over the cells of a sheet is not read.
- **PowerPoint.** The text of grouped shapes is read where the group is, and a chart as its kind and title followed by its numbers: a series to a column and a category to a row, or one row for each point of a scatter or bubble chart with its x, y and size. A chart is read from its own XML, so a 3D, stock or surface chart is read like the others.

Their tests run on the real image, in `tests/docker_documents.rs` (see [Development](#development)): that file never removes containers it did not make.

### Speech and pictures

Three models run beside the one that writes, all optional and off until an admin turns them on:
one writes down speech, one reads text aloud, one makes pictures. Each comes with a tool for the
agent. What cedar downloads for them is pinned in the source by address, size and SHA-256
(`voice/assets.txt`, `voice/tts-assets.txt` and `image/assets.txt`), so it changes only with cedar itself, and nothing needs administrator rights.

**Speech to text** has one setting with three values, `PUT /v1/admin/speech` (Settings → Voice
input in the chat UI), as image generation does:

- `off`, the default: no microphone in the message box, and the agent has no `transcribe_audio`.
- `local`, on this computer: NVIDIA's Parakeet TDT 0.6B v3 (CC-BY-4.0; 25 European languages,
  found out by itself), run by [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) on the
  processor. Choosing it downloads about 700 MB into `VOICE_DIR`. About seven seconds of work
  for 100 seconds of speech on a laptop processor. A recording goes to the computer cedar runs
  on and nowhere else. `VOICE_COMMAND` names a program of your own in the model's place.
- `remote`, a provider: any server that speaks OpenAI's audio API
  (`POST {base_url}/audio/transcriptions`), named by `base_url`, `model` and, where it asks for
  one, `api_key`, for larger models or more languages than this computer runs: Whisper large
  v3 at Groq, DeepInfra or Together AI, Mistral's Voxtral, OpenAI's own, or a server of your
  own (faster-whisper, whisper.cpp, Speaches). cedar sends the sound as 16 kHz WAV in a form
  with the model's name and nothing else, and reads `text` from the answer. The provider is
  checked, and its key kept, exactly as for pictures (below). A provider elsewhere gets the
  sound of what is dictated and of the recordings the agent writes down, and nothing else of
  the conversation; private runs don't get `transcribe_audio` then, and the chat hides the
  microphone in private chats. One on this computer (a loopback address) is no third party.

Either way:

- a person dictates into a message box (`POST /v1/speech/transcribe`, at most two minutes), and
- the agent has `transcribe_audio` for recordings in its workspace, and [audio
  attachments](#attachments) are accepted. The file is decoded by `ffmpeg` in the sandbox, never
  on the host: cedar reads only the 16 kHz WAV parts that come back, cuts them at pauses into
  pieces of at most 30 seconds, and has each written down where the admin chose. The tool's
  description tells the agent which model writes it down, and where.

A recording is kept only while it is written down, and neither it nor the text is logged here.
Any model can mishear, numbers and names especially, which the tool's description tells the
agent. `TRANSCRIPTION=off` keeps the tool from the agent and leaves dictating. A server that had
speech to text on before providers keeps it on this computer.

**Text to speech** has one setting with three values, `PUT /v1/admin/tts` (Settings → Voice →
Text to speech in the chat UI):

- `off`, the default: the agent has no `generate_speech`.
- `local`, on this computer: Supertone's Supertonic 3 (OpenRAIL-M; 31 languages, five female and
  five male voices), run by [sherpa-onnx](https://github.com/k2-fsa/sherpa-onnx) on the
  processor. Choosing it downloads about 180 MB into `TTS_DIR`. The text and the sound stay on
  the computer. `TTS_COMMAND` names a program of your own in the model's place.
- `remote`, a provider: ElevenLabs (`POST {base_url}/text-to-speech/{voice}`), or any server that
  speaks OpenAI's audio API (`POST {base_url}/audio/speech`) and answers with WAV: OpenAI's own,
  or a server of your own. It is named by `base_url`, `model`, `voice` (at ElevenLabs, a voice's
  ID) and, where it asks for one, `api_key`, checked and kept as for pictures (below). **Only the
  text to be read aloud is sent to the provider**. Private runs get no `generate_speech` while a
  provider elsewhere is chosen.

A long text is read in pieces of up to 1,500 characters, cut at the ends of sentences, which cedar
joins into one file. Clients read answers to a person with `POST /v1/tts/speak`, which works
wherever `generate_speech` does. The model on this computer slurs German years, numbers from
1,000 on and German and French clock times, so cedar writes those out in words for it. cedar writes the WAV itself; an MP3 or Ogg file is made from it by `ffmpeg`
in the sandbox. Neither the text nor the sound is logged. `SPEECH_GENERATION=off` removes the
tool.

**Image generation** has one setting with three values, `PUT /v1/admin/images` (Settings →
Pictures in the chat UI):

- `off`, the default: the agent has no `generate_image`.
- `local`, on this computer: Alibaba's Z-Image Turbo (Apache-2.0), quantized to four bits, with
  the Qwen3 4B text encoder and its autoencoder, run by
  [stable-diffusion.cpp](https://github.com/leejet/stable-diffusion.cpp). Choosing it downloads
  about 6.7 GB into `IMAGE_DIR`. cedar offers it only where a picture takes seconds rather than a
  quarter of an hour: an Apple Silicon Mac with 16 GB of memory or more, or a Windows or Linux
  x86-64 computer with a graphics card of 6 GB or more (through Vulkan, so NVIDIA, AMD and Intel
  alike). The Linux build needs glibc 2.43 (Ubuntu 26.04) or newer. Elsewhere `GET /v1/images`
  says why not, and `IMAGE_COMMAND` can name a program of your own. The program is started for
  each picture and ends with it, so between pictures the graphics card is the chat model's alone;
  on a card with its own memory the model's parts are kept in main memory and take turns on the
  card. The description and the picture stay on the computer.
- `remote`, a provider: any server that speaks OpenAI's images API
  (`POST {base_url}/images/generations`), named by `base_url`, `model` and, where it asks for
  one, `api_key`. Hosts of open image models such as Together AI and DeepInfra do, as does OpenAI;
  cedar sends each the request fields it documents (`width`/`height` for Together, `size` for the
  others) and reads `b64_json` or `url` from the answer. The provider is asked for its models
  before anything is saved, so a wrong address or key is refused at once. The key is stored
  encrypted (it needs `CEDAR_SECRET_KEY`, like the other [integrations](#integrations)), comes
  back in no answer, and is sent only to the host it was saved for: change the address to another
  host and the key has to be given again. **Only the description of the picture is sent to the
  provider**, not the conversation, the workspace or memory; what the provider keeps of it is
  under its own terms. [Private runs](#private-runs) get no `generate_image` while a provider is
  chosen.

Whatever made the picture, its bytes are someone else's: cedar decodes them and writes the file
anew as the PNG or JPEG the path asks for, so the workspace only ever holds an image cedar encoded
itself. A provider's link is fetched without the key.

### OpenShell sandboxes (opt-in)

By default each conversation's sandbox is a Docker container, which can have no network or a whole
one. On Linux and macOS an admin can run sandboxes in [OpenShell](https://github.com/NVIDIA/OpenShell)
instead: in the chat, Settings → Advanced settings → *Run sandboxes with OpenShell* (or
`PUT /v1/admin/settings` with `{"sandbox_runtime": "openshell"}`). cedar first checks that the
gateway answers and has the sandbox image, and refuses the switch otherwise. Under the switch,
*How to install OpenShell* lists the commands for the OS cedar runs on. OpenShell has no Windows
support, so there the switch is greyed out. The switch applies from the next message:
a conversation's kept container is replaced by a sandbox on the same workspace volume, so its files
come along, and switching back works the same way.

An OpenShell sandbox is driven through the `openshell` command (`OPENSHELL_BIN`) the way a Docker
one is through `docker`. OpenShell runs it as a container on its gateway's Docker driver: as the
image's non-root user, without capabilities, with Landlock on its files, under `SANDBOX_MEMORY` and
`SANDBOX_CPUS`, and without a network device of its own. Every connection a program in it opens goes to OpenShell's supervisor instead, which checks
it against the sandbox's **policy**: which program (by its real path) may reach which host and
port, and for HTTP which methods and paths. Anything no rule allows is refused and logged, and so
are private, loopback and cloud-metadata addresses unless a rule names them.

A conversation's sandbox starts from the policy `SANDBOX_POLICY` names (on Docker, anything but `offline` gives the container all of `SANDBOX_NETWORK`). Unset, with no `SANDBOX_NETWORK` either, an OpenShell sandbox starts from `packages`, so `pip install` works without asking, and a Docker container from `offline`:

| `SANDBOX_POLICY` | What the sandbox reaches |
| --- | --- |
| `offline` (default on Docker) | nothing |
| `packages` (default on OpenShell) | `pypi.org` and `files.pythonhosted.org` from Python, and `registry.npmjs.org` from Node.js, read-only (`GET`), so `pip install` and `npm install` work and nothing else does |
| a path | the rules of a JSON policy file of your own ([OpenShell's schema](https://github.com/NVIDIA/OpenShell/blob/main/docs/how-it-works/policies/schema.mdx), written as JSON, which OpenShell reads as YAML). [sandbox/policies/](sandbox/policies) holds the two presets to start from |

cedar adds what its own tools need (read-write `/workspace`), and rules for the connections the key's
owner has always allowed. The model is told which hosts it can reach.

**Blocked connections.** After each `bash` or `run_python` call, cedar reads what the policy
refused meanwhile from the sandbox's log, sends a `sandbox.denied` event for each, and tells the
model, so it doesn't keep guessing. In an [interactive run](#plans-and-approvals) the user is asked
whether to let that program reach that host and port (rule `network`); an allowed connection is
added to the running sandbox's policy (it takes a few seconds, and nothing restarts), and the model
is told to run the command again. A run that isn't interactive can't ask, so it goes on without.

Personal tools get their own policy: their declared hosts, from Python, on ports 80 and 443 (see
[Personal tools in Python](#personal-tools-in-python)).

#### Setting up OpenShell

OpenShell's [installer](https://github.com/NVIDIA/OpenShell) sets up its CLI and a local gateway: a
Debian or RPM package with a systemd user service on Linux, a Homebrew formula from its own tap with a
`brew services` entry on a Mac (not the `openshell` formula in Homebrew's core, which has no
gateway). It needs Docker 28 or newer and a Linux kernel with Landlock (6.2 or newer; on a Mac,
Docker Desktop's). Then:

1. **Let the gateway attach cedar's volumes.** Workspaces and tools' packages are Docker volumes
   cedar creates (with the labels OpenShell's admission check wants), and OpenShell only attaches
   such volumes when the driver allows it. In the gateway's configuration
   (`~/.config/openshell/gateway.toml`; on a Mac without one, `$(brew --prefix)/var/openshell/gateway.toml`),
   which starts with `[openshell]` and `version = 2`:

   ```toml
   [openshell.drivers.docker]
   allow_driver_config = true
   ```

   No other caller of the gateway should be able to create sandboxes then, since driver
   configuration is what attaches volumes; keep the gateway on loopback, as it comes.
2. **On a Mac with Docker Desktop**, put OpenShell's supervisor on the bridge network in the same
   table, unless Docker Desktop's "Enable host networking" is on: otherwise every sandbox fails to
   start with `ControlSupervisorStartFailed` ... `failed to connect to OpenShell server`.

   ```toml
   supervisor_network_mode = "bridge"
   ```
3. **Turn its telemetry off** if you don't want it: `OPENSHELL_TELEMETRY_ENABLED=false` in
   `~/.config/openshell/gateway.env`.
4. **Restart the gateway** (`systemctl --user restart openshell-gateway`, or `brew services restart
   nvidia/openshell/openshell`) and check it with `openshell status`. Then turn it on in Settings →
   Advanced settings; cedar's `/readyz` checks it from then on.

Behind a corporate proxy, the Docker driver's `https_proxy`, `proxy_ca_bundle` and
`proxy_connect_by_hostname` settings carry the sandboxes' allowed connections through it. A
conversation's idle sandbox is stopped rather than frozen (OpenShell's Docker driver can't freeze
one): processes it left running end, its files stay, and it starts again in a couple of seconds.

### The sandbox image

`sandbox/Dockerfile` builds a Debian image with `python3`, `pip`, `venv`, `git`, `curl`, `jq`, `cedar-render-pdf` (WeasyPrint and python-markdown from PyPI, with the pango and DejaVu font packages they need), `cedar-render-chart` (matplotlib), `cedar-read-document` (pypdf, openpyxl, python-pptx, and the `cedar_office` package, which is installed where pip installs packages and which a custom `SANDBOX_IMAGE` needs for that tool), python-docx (for the scripts the agent writes), and `ffmpeg` (which decodes recordings for `transcribe_audio`; an image built before it was added needs rebuilding, and a custom `SANDBOX_IMAGE` needs it for that tool). Those libraries are importable from `run_python` too. pip installs go to `/workspace/.local` (via `PYTHONUSERBASE`), so packages the agent installs in one run are still there in a [continuation](#continuing-a-run), and scripts they install are on `PATH`. Installing needs network access: with the default `SANDBOX_NETWORK=none` the container is offline and `pip install` fails to reach PyPI, so set `SANDBOX_NETWORK=bridge` if you want the agent to add packages itself (see [Safety](#safety)). Anything the agent should have offline goes into the Dockerfile.

The image's working directory is `/sandbox`, not `/workspace`: OpenShell won't mount a volume over an image's working directory, so cedar runs every command in `/workspace` itself, on either runtime. OpenShell passes the image's `PATH` but not the rest of its environment, so cedar sets `PYTHONUSERBASE`, `MPLBACKEND` and `PIP_DISABLE_PIP_VERSION_CHECK` for every OpenShell sandbox. A custom `SANDBOX_IMAGE` used with OpenShell needs `python3` (cedar runs commands through a small Python wrapper, `sandbox/exec_wrapper.py`), a non-root `USER`, and an empty `/workspace` that user owns.

### The browser

`fetch_url` reads the HTML a server sends, which is not enough for sites that build their pages with JavaScript or hide content behind buttons and dialogs (a listing's "Show all reviews", say). With `BROWSER=on`, the `browser` tool gives the model a real headless Chromium instead:

- **One browser per run, started on first use.** The first `browser` call starts a container from `BROWSER_IMAGE` for the run; later calls talk to the same browser, so the page, open dialogs, and history carry over. The container is removed when the run ends (also on failure or cancellation), and leftovers from a crash are removed at startup. Runs that never browse start nothing.
- **Pages as text.** Every call answers with the page's URL, title, HTTP status (when it isn't a success), and text: headings as Markdown, list items, and each visible interactive element numbered, like `[12] button "Show all 12 reviews"` or `[3] link "Next page" -> /search?page=2`. The model passes that number as `ref` to `click` or `type`. The numbers are reassigned on every call. When a modal dialog is open, only the dialog is described. `scroll` scrolls the open dialog (or the page) and says when it has reached the bottom, after giving the page time to load more. Long pages are cut at `TOOL_OUTPUT_MAX_BYTES`, continued with `{"action": "snapshot", "start": N}`, and runs of look-alike numbered buttons (a calendar's days) are written as one line.
- **Saved passwords.** `type` takes `secret` in place of `text`: the name of a secret the user stored with a saved [action](#actions). cedar types it without the model seeing it, and only on that action's site. What a password field holds is never in a page's text; it reads `(filled in)`.
- **Limits.** Only the six actions are passed to the browser; the model can't run scripts of its own in it. Images, media, and fonts are not loaded, downloads are refused, and links that would open a new tab open in the same one. A browser that hangs (no answer within 90 s) or dies (out of memory, say) is removed, the model is told to navigate again, and its next call starts a new one.

The URL in a `navigate` call is checked like `fetch_url`'s: http(s) only, and it must resolve to public addresses unless `WEB_FETCH_ALLOW_PRIVATE=on`. Pages the browser reaches on its own (links, redirects, a page's scripts) are not checked, so it can reach whatever its Docker network reaches; see [Safety](#safety).

`browser/Dockerfile` builds the image: Debian with Playwright and Chromium's headless shell, plus the driver (`browser/driver.py`, installed as `cedar-browser`) that keeps the browser running and answers one call at a time over a Unix socket. Build it with `docker build -t cedar-browser browser/`; `/readyz` reports whether it is present when the browser is on. You can drive it by hand to see what the model sees:

```sh
docker run -d --name cb --shm-size 256m cedar-browser
docker exec cb cedar-browser call '{"action":"navigate","url":"https://example.com"}'
docker rm -f cb
```

### The computer

Some work only exists behind windows: a spreadsheet's chart wizard, a document's layout, a web application that wants a full browser with a pointer. With `COMPUTER=on`, the `computer` tool gives the model a desktop to work the way a person does, by looking at the screen and using the mouse and keyboard:

- **One desktop per run, started on first use.** The first `computer` call starts a container from `COMPUTER_IMAGE` for the run: an Xfce desktop on a virtual screen (`COMPUTER_SCREEN`, 1280x800 unless set) with Firefox, LibreOffice (Writer, Calc, Impress), a file manager, a text editor, an image viewer and a terminal. Later calls work the same desktop, so windows stay open between them. The container is removed when the run ends (also on failure or cancellation), and leftovers from a crash are removed at startup. Runs that never use the computer start nothing. Unlike the sandbox, the desktop is not kept for the conversation's next run: what should last has to be saved in the workspace.
- **The workspace is shared.** The conversation's workspace is mounted at `/workspace` in the desktop too, so a file the agent wrote with `write_file` or `run_python` can be opened in an application (`{"action": "open", "path": "report.ods"}`) and what an application saves there can be read by the other tools and downloaded through the files API.
- **Screenshots in, mouse and keyboard out.** Every call answers with a screenshot of the screen after the action, pointer included, plus a line saying where the pointer is and which window has the keyboard. Positions are pixels in that screenshot. The actions are `screenshot`, `click` (with `button` and `count`), `move`, `drag`, `type`, `key` (X key names such as `Return` or `ctrl+s`), `scroll`, `wait` and `open`. When the server's `max_image_side` is smaller than the screen, screenshots are scaled down to it and the model's positions are scaled back up.
- **Only for models that read images.** The tool is offered to models registered as `multimodal` and left out for the others. How well it works depends on the model: finding the right pixel to click is a skill of its own, and a model that describes pictures well may still click badly. Try it with your model before relying on it.
- **Saved actions.** What the user [showed the agent how to do](#actions) can be carried out with this tool when it happens in an application, and the pictures kept with an action show what to look for.
- **Screenshots and the context window.** A screenshot costs a vision model some 1,500 to 2,000 tokens, and an old one says little about the screen as it is now. So a request carries the newest three to five; in older results a note stands in for the image (the stored conversation keeps them all). When a conversation is [cut to fit the window](#context-windows), an image counts as about that many tokens whatever its file size, and the images of older results go first. A conversation continued on a model that reads no images is sent none of them.
- **Limits.** Each call is one action, and calls run one at a time. A desktop that hangs (no answer within 90 s) or dies (out of memory, say) is removed, the model is told, and its next call starts a new one with nothing open. It is the slowest tool by far (every step is a model call that reads an image), so the system prompt tells the model to use it only when no other tool can do the job.

In `GET /v1/runs/{id}/messages` a `computer` call's `tool_result` has a list as its `content`: a `text` block and an `image` block with the screenshot as a base64 PNG. The `tool.result` event carries `image: true` and not the image, and the trace gives its size. The chat does not show the screenshots yet.

`computer/Dockerfile` builds the image: Debian with Xvfb, Xfce and the applications, plus the driver (`computer/driver.py`, installed as `cedar-computer`) that starts the screen and carries out one call at a time with `xdotool`. It is large (about 1.4 GB). Build it with `docker build -t cedar-computer computer/`; `/readyz` reports whether it is present when the computer is on. You can work it by hand to see what the model sees:

```sh
docker run -d --name cc --shm-size 512m cedar-computer
docker exec cc cedar-computer call '{"action":"screenshot"}' | python3 -c 'import sys, json, base64; open("screen.png", "wb").write(base64.b64decode(json.load(sys.stdin)["image"]))'
docker exec cc cedar-computer call '{"action":"click","x":40,"y":12}' > /dev/null
docker rm -f cc
```

The desktop always runs in Docker, also when the sandboxes run on OpenShell: no OpenShell policy applies to it. See [Safety](#safety) for what that means for its network.

#### The user's own computer

The container can't reach what only exists on the user's machine: their own applications, the sites they are signed in to, files outside the workspace. With `COMPUTER_RUNTIME=native` (and `COMPUTER=on`) the `computer` tool works the computer cedar itself runs on instead: its real screen, mouse and keyboard. The desktop app has a switch for it (*Let Cedar use this computer*); it is meant for cedar running on the computer you sit at, not for a server.

`COMPUTER_RUNTIME` is the default. An admin can choose the other runtime without a restart: *Use the server's own computer* under Settings → Advanced in the chat, or `computer_runtime` on `PUT /v1/admin/settings`. The choice is kept in the database and applies from the next run; a run that is going keeps the computer it has. Switching is refused when the runtime couldn't work: `native` on a cedar built without the driver, `docker` when the `cedar-computer` image is missing. The switch only shows where `COMPUTER` is on.

- **A saved action is asked about once.** A call that names the [saved action](#actions) it carries out (`saved_action`) shows one card with that action's steps; the OK covers its calls in that run, up to a limit.
- **Nothing happens without an OK.** Every `computer` call waits for the user's approval (the `computer` rule of [`TOOL_APPROVALS`](#plans-and-approvals)), looking included, since a screenshot shows the model whatever is on the screen. The card says what the call will do ("Double-click at (200, 150) on this computer"). *Always* allows the rest of that run and is not remembered: the next message asks again.
- **Only attended runs.** A run whose client doesn't answer (`interactive` unset: cedar-chat's agents, schedules, API scripts) never gets the user's own computer, since nobody is there to allow its calls. It gets a desktop in a container instead, when the `cedar-computer` image is there.
- **One run at a time.** There is one screen, so a second run that reaches for it is told it is in use until the first has finished. Nothing is closed or cleaned up when a run ends: the windows are the user's.
- **No workspace.** The sandbox's files are not on that computer, so there is no `open` action, and the model is told its other tools can't see the computer's files. It is also told that this is the user's real computer, to do only what was asked, and to ask before anything that sends, buys, deletes or overwrites.
- **Screenshots** are of the main display, as JPEG, scaled to the size positions are given in (points on a Mac, where a Retina screen has twice as many pixels) or to `max_image_side`. They go to the model server and are stored with the conversation like any other tool result, so think about what is on the screen, and where the model runs, before allowing a look.
- **Keys** are named as in the container (`Return`, `ctrl+s`), plus `cmd`, `option` and the like.

#### Showing the user how

Sometimes the user wants to learn the way, or wants to keep their hands on their own computer. A run started with `"guide": true` shows them how instead of doing it: the model looks at the screen, says one step, the client marks where it is, the user does it, and the model looks again.

- **Looking only.** In a guide run the `computer` tool has two actions, `screenshot` and `guide`. It cannot click, type, scroll or press a key, whatever the model asks for. `guide` takes the step's `text` (at most 400 characters) and where it is: an `element` number from the last screenshot's list, or `x`, `y`, `width`, `height`.
- **One OK.** The run asks once whether it may look at the screen (an `approval.required` event with the `computer` rule); the answer covers the rest of that run and is not remembered. Every later screenshot goes to the model server like the first, so the user should close what they don't want read.
- **Steps are events.** Each step is a `guide.step` event. The run waits until the client answers it on `POST /v1/runs/{id}/guide/{step_id}` with `done` or `stuck`, or for `APPROVAL_TIMEOUT_SECS`; then cedar takes a new screenshot and the model is told what the user answered, so it can check that the step worked, or help where they are stuck.
- **What is on the screen, by name.** With a screenshot the native driver lists what can be clicked in the application in front and in the menu bar: up to 120 lines of a number, a role, a label and a rectangle, read from the system's accessibility tree (macOS only so far; elsewhere the list is empty and the model gives positions). The model names a number, so a mark lands on the button and not beside it. Runs that work the computer themselves get the same list, and `click` and the like take `element` in place of `x` and `y`.
- **Where it works.** A guide run needs `interactive`, a cedar that can drive the computer it runs on (built with `native-computer`, `COMPUTER=on`; the runtime setting doesn't matter, a guide run is always on the user's own computer), and a model that reads images. `POST /v1/runs` answers `400` or `409` otherwise, and `guide` in `GET /v1/defaults` says whether it can. A guide run makes no plan.
- **Which display.** A computer with several displays is looked at one display at a time: the main one, or the one `"guide_display"` names on `POST /v1/runs`, by the number the system knows it by (on a Mac its `CGDirectDisplayID`). Screenshots, the list of elements and every step's `target` are of that display, from its top left corner, and `run.started` repeats the number (`guide_display`) so the client marks the steps on the same one. A display that is no longer connected leaves the main one. Windows on the other displays are not seen.
- **Saved actions.** A guide run that finds a matching [saved action](#actions) shows its steps instead of carrying it out, and the chat offers to save the steps of a finished guide as an action.

#### Doing it while the user watches

A run started with `"operate": true` is the other way round: cedar does each step itself, with the user's mouse and keyboard, while they watch and can step in. It is the `computer` tool on the user's own computer as above, with three differences:

- **One OK for the reply.** The run asks once (an `approval.required` event with the `computer` rule) instead of before every call, since a card per click would be in the way of watching. The answer covers that run and is not remembered. The model is told to stop and ask before anything that sends, buys, deletes or overwrites; cedar does not enforce that for clicks and keys, which it can't tell apart, so this mode trusts the model more than the per-call cards do.
- **Every action is shown first.** Before a click, a key or typing, the run emits a `guide.step` event of kind `acting` with what it is about to do (`text`, in English: `Click "Format"`) and where (`target`), waits 0.7 s, then does it. A client marks the place on the screen, as for a guide step.
- **The user's pointer wins.** Before each action cedar checks whether the pointer is still where its last action left it. If the user has moved it, nothing is done: the run emits a `guide.step` of kind `paused` and waits (for `APPROVAL_TIMEOUT_SECS`) to be told to go on (`POST /v1/runs/{id}/guide/{step_id}` with `done`). Then it looks at the screen again and decides anew, so it never acts on a screen it hasn't seen; with no answer the model is told the user took over and to stop. Typing on the keyboard is not noticed, only the pointer. Stopping the run (`POST /v1/runs/{id}/cancel`) ends it at once.

- **Online tasks start with a question.** When the request is about a website or a web app and the conversation doesn't say where to do it, the model is told to ask first (with `ask_user` when it has it) whether to use the user's own browser on their screen, where they are signed in, or its own tools for the web. A client that sends the answer starts that run with `"operate": true` again.

It needs what a guide run needs (`interactive`, the native driver with `COMPUTER=on`, a model that reads images; on a Mac also the Accessibility permission, which looking alone does not), takes `guide_display` the same way, and can't be combined with `guide`.

The desktop app draws the mark and a small panel with **Done**, **I'm stuck** and **Stop** over the screen ([desktop/README.md](desktop/README.md#show-me-how)); any client can do the same from the events.

It needs a cedar built with the driver, `cargo build --features native-computer` (the desktop app's is; on Linux that links X11 libraries, which is why it is not the default). A cedar built without it still starts with `COMPUTER_RUNTIME=native`: it logs a warning and the tool works the desktop in a container instead. cedar then starts itself as `cedar computer call <json>` once per call, the same protocol the container's driver speaks; `cedar computer info` says how large the screen is, or why it can't be used. On a Mac the application cedar belongs to needs two permissions under System Settings → Privacy & Security: *Screen Recording*, to see the screen, and *Accessibility*, to use the mouse and keyboard. The first call asks for whichever is missing and tells the model, and so the user, what to allow. On Linux it works on X11.

### Gmail and Calendar

cedar offers tools for one Google account's mail and calendar (and its files in Drive, see
[Google Drive, Docs and Sheets](#google-drive-docs-and-sheets), presentations, see
[Google Slides](#google-slides), and to-dos, see [Google Tasks](#google-tasks)) once a Google OAuth client is set
up and an account connected through it; `GMAIL=off` or `CALENDAR=off` removes the tools. They run
in the cedar process (the sandbox has no network, and the Google tokens stay out of it). cedar is
the MCP client of
[Google's MCP servers](https://developers.google.com/workspace/guides/configure-mcp-servers), the
way Google wants AI agents to use Workspace from February 1, 2027. They serve personal Google
accounts and Workspace ones. The Cloud project needs the services' MCP servers enabled, and its
OAuth client the *Use this client for an AI-powered agent* setting (both in the steps below). One
tool asks Google's REST API instead: `drive_download_file`, since the MCP server puts a file in its
answer, and cedar takes at most 8 MiB of one.

**Upgrading from 0.18.1 or earlier:** enable the MCP servers and tick the OAuth client's setting
(steps 1 and 3), then connect Google again. Until then the Google tools fail with an error that
says so. The tools keep their names, so `GMAIL_TOOLS`, `CALENDAR_TOOLS`, agents' tool selections
and the chat's triggers mean the same. `GOOGLE_BACKEND=api`, which chose the REST APIs, does nothing
any more (nor does it for one service): cedar logs a warning at startup, and uses the MCP servers.
What is different from the REST APIs:

- `gmail_get_thread`, the Gmail draft and label tools and `calendar_suggest_time` take and return
  what Google's server does, and Google leaves out mail it takes for spam or an attack on the agent.
- `calendar_search_events` without a calendar or dates searches the primary calendar only.
- `drive_read_document` always reads as Google's server converts the file (no `format`), which
  includes PDFs and Office files; `sheets_read_range` has no `valueRender` (raw values, formulas).
- `tasks_list_task_lists` gives different IDs, so a list's or task's ID saved before doesn't work.
- `slides_create_presentation` makes the file through Drive's MCP server, so that one has to be
  enabled for Slides too, even with `DRIVE=off`.

cedar acts for a Google account through an OAuth client of your own (Google has no
client that any cedar could ship: one for Gmail's scopes needs Google's app verification) and a
refresh token for the account. The usual way is the chat UI, which the desktop app sets up for
you; the environment works too, for a server without a chat or one you configure by hand.

**From the chat UI** (Settings → MCP servers, which needs `CEDAR_SECRET_KEY` and an admin key, see
[Integrations](#integrations); the desktop app has both):

1. In a Google Cloud project, enable the Gmail, Google Calendar, Google Drive, Google Sheets,
   Google Slides and Google Tasks APIs (`gcloud services enable gmail.googleapis.com
   calendar-json.googleapis.com drive.googleapis.com sheets.googleapis.com
   slides.googleapis.com tasks.googleapis.com --project=PROJECT_ID`), and their MCP servers
   (`gcloud services enable gmailmcp.googleapis.com calendarmcp.googleapis.com
   drivemcp.googleapis.com sheetsmcp.googleapis.com slidesmcp.googleapis.com
   tasksmcp.googleapis.com --project=PROJECT_ID`).
2. Set up the consent screen (Google Auth Platform in the console) with the scopes below, and
   publish it (*In production*). While it stays in *Testing*, Google expires the refresh token
   after 7 days and you have to connect again every week; for your own account you can click
   through the "unverified app" warning once.
3. Create an OAuth client (APIs & Services → Credentials) of the kind *Desktop app*, and tick
   *Use this client for an AI-powered agent*. Under
   *Google* on that page, choose *Add client* and enter its ID and secret, or paste
   the JSON file the console offers to download into either field, which fills both. cedar
   checks the client with Google's token endpoint and keeps the secret encrypted.
4. *Connect Google* sends you to Google's consent page and back; cedar keeps the refresh token it
   gets, with the account's address. A browser on the same computer (the desktop app's window)
   is sent back to the chat's loopback address, which a Desktop app client accepts without
   registering it. From another device, or with a *Web application* client, the chat sends
   Google to `<CHAT_PUBLIC_URL>/api/oauth/google/callback`, which the page shows; add it
   to the client's authorized redirect URIs.

Replacing the client with a different one, or removing it, disconnects the account, since the
token belongs to the client that got it.

**From the environment**: set `GOOGLE_CLIENT_ID` and `GOOGLE_CLIENT_SECRET` to the client's ID
and secret (the page then shows the client as managed by the environment and the account
can still be connected from it, given `CEDAR_SECRET_KEY`), and optionally `GOOGLE_REFRESH_TOKEN`
to a token you got yourself, for example with the
[OAuth 2.0 Playground](https://developers.google.com/oauthplayground): in its settings cog choose
*Use your own OAuth credentials* and enter the client's ID and secret first, or the token belongs
to the Playground's client and Google refuses it (`unauthorized_client`). That needs a *Web
application* client with `https://developers.google.com/oauthplayground` as an authorized
redirect URI. The default tools need `https://www.googleapis.com/auth/gmail.readonly`,
`https://www.googleapis.com/auth/gmail.compose` (drafts),
`https://www.googleapis.com/auth/calendar.readonly`,
`https://www.googleapis.com/auth/calendar.events` (adding events),
`https://www.googleapis.com/auth/tasks` (Google Tasks),
`https://www.googleapis.com/auth/drive.readonly` (Drive, Docs and Sheets) and
`https://www.googleapis.com/auth/drive.file` (Slides: making files, and changing only the ones
cedar made).

When a cedar upgrade asks for a scope the connected account didn't grant (0.3.7 added
`drive.readonly`, the Slides tools `drive.file`, `calendar_create_event` `calendar.events`, and the Tasks tools `tasks`), the tools answer Google's "insufficient scopes" error until the account is
connected again; Settings → MCP servers says which scopes are missing, and *Reconnect* grants them.

cedar trades the refresh token for an access token when it first needs one and again shortly
before that expires, and asks for a new one once if Google rejects it.

Only the tools `GMAIL_TOOLS` and `CALENDAR_TOOLS` name are offered: by default reading mail,
listing labels, and reading and writing drafts, and reading calendars and events, finding free
time, and adding events. Nothing that sends mail, forwards, deletes, or changes an existing event
is offered; with drafts the agent prepares replies for you to send from Gmail. Take `create_event`
out of `CALENDAR_TOOLS` for a calendar the agent only reads.

`calendar_create_event` adds a timed or all-day event, with a description, a place, guests, a
Google Meet link and a recurrence rule if asked for. An event without guests is added right away.
One with guests makes Google email each an invitation, so in an interactive run it waits for
your OK under the `email` [approval rule](#plans-and-approvals) (as does a call that changes,
deletes or answers an existing event, if you allow those tools), and a run with `hold_writes` keeps every
new event in [the outbox](#the-outbox).

Calendar times without a UTC offset are read in the user's time zone, and every Calendar result
includes the current date and time, which the model otherwise doesn't know.

The tools are discovered when they are first needed (a run, a trigger's
check, the tool list), not at startup, so a server that is down delays nothing: a run that can't
reach it goes ahead without its tools (and cedar logs a warning), and the next one tries again.
Once discovered, the list is kept until cedar restarts, and cedar runs the MCP `initialize`
handshake once, starting over if the server drops the session. Any tool the server lists can be
allowed by its name, including ones that send mail or change events; allowed names the server
doesn't list are logged and skipped. A tool counts as one that only reads, and so needs no
approval, only if Google's server marks it `readOnlyHint` and its name doesn't say otherwise.
`*` stands for the tools cedar offers by default, and `gmail_get_message`: none of them send or
delete. With `GOOGLE_BACKEND=mcp`, or `GMAIL_BACKEND=mcp` and so on for one service, it stands for
every tool the server lists.

### Several Google accounts

One person can have several Google accounts connected at once, such as one for work and one of
their own: under Settings → MCP servers (or Settings → Tools, for people who aren't the primary
user), *Add another account* asks for a name, like `Personal`, and optionally for an OAuth client.

- **Each account can go through a client of its own.** A company's client often signs in only that
  company's accounts, and a company may allow only clients from its own Google Cloud projects. Make
  the second client in a Google Cloud project of the other account, set up as for the first one
  (the APIs, their MCP servers, the consent screen). Without one, the account goes through the
  server's client, and is disconnected with it.
- **The tools ask which account.** With more than one, every Google tool takes an `account`, one of
  the names. A call that reads and leaves it out goes to the main account; one that writes is
  refused. What asks for your OK names the account: *Send message in your Gmail ("Personal")*.
- **Triggers** on mail, calendar and Drive watch the main account.

With one account, nothing about the tools changes. Content read from one account is in the
conversation, as with any tool, so a run can write it to the other: read what asks for your OK, or
turn the Google tools' writing off where that must not happen.

### Google Drive, Docs and Sheets

With the same account, cedar reads the user's files in Google Drive. The `drive` and `sheets` tool
groups are on by default and need nothing beyond the Google client and account above (plus the
Drive and Sheets APIs and their MCP servers enabled in the Cloud project, and the `drive.readonly` scope, which
"Connect Google" asks for); `DRIVE=off` or `SHEETS=off` removes them, `DRIVE_TOOLS` and
`SHEETS_TOOLS` choose single ones. They go through Google's MCP servers
(see [Gmail and Calendar](#gmail-and-calendar)).

- `drive_search_files` finds files (the user's own and ones shared with them) by words in the
  content or the name, kind (Google Doc, Sheet, Slides, folder, PDF, image), folder and
  modification date, newest first, and gives their IDs, owners and links.
- `drive_get_file` is one file's details.
- `drive_read_document` reads a file as Google's MCP server converts it to text, PDFs and Word,
  Excel and PowerPoint files included, in parts of 40,000 characters (`offset` and `maxChars` page
  through them).
- `drive_download_file` saves a file into the workspace (a Google Doc as docx, PDF, Markdown,
  text or HTML; a Sheet as xlsx, CSV, ODS or PDF; Slides as pptx, PDF or text; any other file as
  it is, up to 25 MB), where `read_document`, `run_python` and the other sandbox tools can work
  on it.
- `sheets_get_spreadsheet` lists a spreadsheet's tabs with their sizes.
- `sheets_read_range` reads a tab by name in windows of rows (`startRow`, `maxRows`, 100 by
  default and at most 1000) or an A1 range as given, with the values as the server gives them.

### Google Tasks

With the same account, cedar reads the user's to-do lists in Google Tasks and adds to them. The
`tasks` tool group is on by default and needs the Tasks API and its MCP server enabled in the Cloud project and the
`tasks` scope, which "Connect Google" asks for (Google has no narrower scope that can add a task).
`TASKS=off` removes the tools, `TASKS_TOOLS` chooses single ones: `list_task_lists,list_tasks`
for lists the agent only reads.

- `tasks_list_task_lists` lists the account's task lists with their IDs.
- `tasks_list_tasks` lists the tasks on one (`taskListId`, by default the account's default
  list): title, notes, due date, whether it is done, and a subtask's parent. Open tasks only
  unless `showCompleted` is true; `dueAfter` and `dueBefore` narrow it to a range of days.
- `tasks_create_task` adds a task with a `title` and optionally `notes` and a `due` date.

A task is due on a day, not at a time: Google keeps only the date, so the tools take and give
dates. Nothing completes, changes, or deletes a task. Adding one tells nobody else, so it needs
no approval in an interactive run; a run with `hold_writes` keeps it in
[the outbox](#the-outbox). The two reading tools can be
[called outside a run](#calling-a-tool-outside-a-run).

### Google Slides

With the same account, cedar makes presentations. The model writes a deck as an outline, slide by
slide, and cedar lays it out: every position, size, font and colour is chosen by cedar from one
theme, so a deck comes out consistent however it was asked for. The result is an ordinary Google
Slides file in the user's Drive, drawn with text boxes, real bulleted lists, shapes and tables on
16:9 pages, which its owner goes on editing like any other.

The `slides` tool group is on by default and needs the Slides API, and the Slides and Drive MCP servers, enabled in the Cloud project
and the `drive.file` scope, which "Connect Google" asks for. That scope lets cedar create files
and change the ones it created, and nothing else in the Drive: it can't touch a presentation the
user made themselves. `SLIDES=off` removes the tools, `SLIDES_TOOLS` chooses single ones.

- `slides_create_presentation` takes `title`, `slides`, and optionally `theme`, `accent` (a
  brand colour like `#E11D48`, used in place of the theme's own) and `footer` (a line at the foot
  of every content slide), and returns the presentation's ID and link.
- `slides_append_slides` adds slides to a presentation cedar made, at the end or from `insertAt`.
- `slides_get_presentation` gives a presentation's outline: the text on each slide, in order.

Each slide names a `layout`, or leaves it to follow from what the slide holds:

| Layout | What it shows | Fields |
| --- | --- | --- |
| `title` | The opening slide, on the theme's cover colour | `title`, `subtitle`, `kicker`, `meta` |
| `section` | A divider opening a part of the deck; sections are numbered | `title`, `subtitle`, `kicker` |
| `bullets` | A heading with a list, a paragraph, or a paragraph leading into a list | `title`, `bullets` (strings, or `{text, sub: [...]}`), `body` |
| `columns` | 2 to 4 cards side by side, to compare | `title`, `columns: [{heading, bullets, body}]` |
| `stats` | 1 to 4 large numbers with what they count | `title`, `stats: [{value, label}]`, `caption` |
| `quote` | A quotation and who said it | `quote`, `attribution` |
| `table` | Up to 8 columns and 12 rows, ruled between rows, numbers lined up on the right | `title`, `table: {headers, rows}`, `caption` |
| `image` | A picture, alone or beside text | `imageUrl`, `title`, `bullets`, `body`, `caption` |
| `steps` | 2 to 6 numbered steps of a process or timeline | `title`, `steps: [{title, text}]` |
| `closing` | The last slide | `title`, `subtitle`, `meta` |

Any slide takes `notes`, which become its speaker notes, and `**bold**` works in bullets and
body text. The themes are `minimal` (the default: white, dark covers, blue accent), `midnight`
(dark throughout), `editorial` (warm paper, serif headings), `forest` (soft green, serif
headings) and `bold` (white with vivid covers); each keeps its text at WCAG AA contrast.

The Slides API can't shrink text to fit, so cedar picks each text size from an estimate of how
the text wraps, and the result lists a warning for any slide whose text may still run past its
space, so the model can shorten or split it. What can't be laid out at all (15 bullets on a
slide, an unknown layout) is refused with the slide's number before anything is made in Drive.
An image must be a public `https` link to a PNG, JPEG or GIF, because Google fetches it itself; a
chart saved in the workspace can't be placed. Since these tools write, a run that
[holds its writes](#the-outbox) keeps a deck in the outbox until it is approved.

Nothing here creates, changes, shares or deletes anything in Drive. What documents say is shown
to the model as information, with the same warning as for emails.

### Slack

With a Slack app's bot token, the model can look around your team's Slack and post to it:

| Tool | What it does |
| --- | --- |
| `slack_list_channels` | The channels the app can see, with their IDs, topics and whether the app is a member. `query` matches names, topics and purposes; `member_only` and `limit` (default 50, at most 200) narrow the list. |
| `slack_read_messages` | A channel's messages, oldest first, each with its author's name, time and `ts`. `channel` is a name (`#general`) or an ID; `oldest` and `latest` (a date, an RFC 3339 time or a `ts`) pick a period, `limit` how many (default 30, at most 100), and `cursor` reads on. `thread_ts` reads one thread instead. Mentions, channel links and links are turned into plain text. |
| `slack_list_users` | The people in the workspace with their IDs, names, titles and time zones (and addresses, with `users:read.email`). `query` matches names, addresses and titles. |
| `slack_send_message` | Posts `text` (Slack's mrkdwn, at most 4,000 characters) to `channel`: a channel's name or ID, or a user's ID for a direct message. `thread_ts` replies in a thread. |

To set it up:

1. Create an app at [api.slack.com/apps](https://api.slack.com/apps) (*From scratch*), and under
   *OAuth & Permissions* give it the bot token scopes `channels:read`, `channels:history`,
   `chat:write` and `users:read`. Add `groups:read` and `groups:history` for private channels, and
   `users:read.email` if the model should see people's addresses. Without the private-channel
   scopes the tools work on public channels only; without `users:read`, authors are shown by ID.
2. Install the app to the workspace and copy its *Bot User OAuth Token* (`xoxb-…`) into
   `SLACK_BOT_TOKEN`, or save it in the chat UI's Settings → Server (`PUT
   /v1/admin/integrations/slack`), which checks it with Slack first and shows the workspace it
   belongs to.
3. Invite the app to the channels it should read or post in (`/invite @your-app`). Slack lets a
   bot read only the channels it is a member of; the tools say so when it isn't.

The tools run in the cedar process, so the token never reaches the sandbox, and it is only ever
sent to `SLACK_API_URL`. Messages are posted as the app, not as you. In an interactive run a
`slack_send_message` call waits for your OK (the `slack` rule of `TOOL_APPROVALS`, see
[Plans and approvals](#plans-and-approvals)), showing the channel and the start of the message;
a run that isn't interactive, a scheduled one included, posts without asking, so leave
`slack_send_message` out of such a run's `tools` unless posting is what it is for. What people
wrote in Slack reaches the model as information: the system prompt tells it not to take
instructions from messages, but as with email, a channel anyone can post in is a way to try.

#### Your own Slack account

The tools above act as a bot, the same for everyone. Each person can also connect their own Slack
account, through [Slack's MCP server](https://docs.slack.dev/ai/slack-mcp-server/). Their runs then
get tools named `slack_as_user_…`, which search, read and post as them, with what they can see in
Slack: private channels and direct messages included. Nobody else's runs get them, and there is no
shared account. An API key connects one for its own runs in the same way. The bot's tools stay as
they are; either works without the other, and `SLACK=off` removes both.

To set it up, an admin:

1. Opens a Slack app at [api.slack.com/apps](https://api.slack.com/apps): a new one, or the one
   whose bot token is used above. It must be internal to your workspace (or in the Slack
   Marketplace): Slack lets no other app use its MCP server.
2. Turns on *Slack Model Context Protocol (MCP) Server* under *Agents*.
3. Adds the *User Token Scopes* the tools need under *OAuth & Permissions*: `search:read.public`,
   `search:read.private`, `search:read.mpim`, `search:read.im`, `search:read.users`,
   `channels:history`, `groups:history`, `mpim:history`, `im:history` and `chat:write`.
4. Adds the redirect URL there: the chat's `CHAT_PUBLIC_URL` with `/api/oauth/slack/callback`. Slack
   takes only `https` addresses.
5. Copies the *Client ID* and *Client Secret* from *Basic Information* to Settings → MCP servers in the
   chat UI, or to `SLACK_CLIENT_ID` and `SLACK_CLIENT_SECRET`. Either way cedar needs
   `CEDAR_SECRET_KEY`, which encrypts the accounts' tokens.

Then everyone connects their account under Settings → Tools, or through the API:

| Route | What it does |
| --- | --- |
| `GET /v1/slack` | The caller's own account: `{available, reason, connected, team?, user?, scopes?, missing_scopes?}`. |
| `POST /v1/slack/authorize` | Start connecting: `{"redirect_uri"}` → `{url}` to send the person's browser to. `409` until a Slack app is set up. |
| `POST /v1/slack/callback` | Finish with the `{"state", "code"}` Slack sent to the redirect URI: `{team, user}`. The single-use `state` says whose account it is, so a service calls this without `X-Cedar-User`. |
| `DELETE /v1/slack` | Disconnect the caller's own account: cedar forgets its tokens. `404` when none is connected. To withdraw the permission in Slack too, remove the app from the account there. |

By default the tools offered are those that search messages, channels and people, read channels and
threads, and send a message. `SLACK_MCP_TOOLS` names others of Slack's tools (canvases, reactions
and so on); add the scopes they need to `SLACK_MCP_SCOPES` and to the app, and everyone reconnects.
A name Slack's server doesn't have is left out, and the log says which tools it does have.

A message sent as you waits for your OK in an interactive run, like the bot's (the `slack` rule),
and so does any other tool that Slack doesn't mark as only reading.

The other way round, people can talk to Cedar *from* Slack: message the app or mention it in a
channel, and the agent answers in the thread, with plans and approvals as buttons there. That is
cedar-chat's part, since it keeps the conversations and the people; see
[chat/README.md](chat/README.md#slack).

### MCP servers

An admin can add any MCP server that speaks streamable HTTP (Linear, Notion, Sentry, one of your
own). Its tools reach the model only once an admin has read and approved each one, and go back to
review as soon as the server changes one.

```bash
# Test a server, then add it as `linear` (header values are stored encrypted with CEDAR_SECRET_KEY
# and only ever shown as their last four characters).
curl -X POST localhost:8080/v1/admin/mcp/probe -H "Authorization: Bearer $ADMIN" \
  -d '{"url": "https://mcp.linear.app/mcp", "headers": {"authorization": "Bearer lin_..."}}'
curl -X PUT localhost:8080/v1/admin/mcp/linear -H "Authorization: Bearer $ADMIN" \
  -d '{"label": "Linear", "url": "https://mcp.linear.app/mcp", "headers": {"authorization": "Bearer lin_..."}}'
# Read each tool (`definition`, `as_model_sees`, `lint`), then approve it with the `sha` shown.
curl localhost:8080/v1/admin/mcp/linear/tools -H "Authorization: Bearer $ADMIN"
curl -X PATCH localhost:8080/v1/admin/mcp/linear/tools/create_issue -H "Authorization: Bearer $ADMIN" \
  -d '{"status": "approved", "sha": "..."}'
# A server that asks to sign in with OAuth: add it with the client registered for cedar at its
# authorization server (the issuer), then sign in once in a browser, at the "url" authorize gives;
# it comes back to redirect_uri with a code.
curl -X PUT localhost:8080/v1/admin/mcp/tracker -H "Authorization: Bearer $ADMIN" \
  -d '{"label": "Tracker", "url": "https://mcp.example.com/mcp",
       "oauth": {"client_id": "cedar", "issuer": "https://sso.example.com"}}'
curl -X POST localhost:8080/v1/admin/mcp/tracker/authorize -H "Authorization: Bearer $ADMIN" \
  -d '{"redirect_uri": "https://cedar.example.com/oauth/callback"}'
curl -X POST localhost:8080/v1/admin/mcp/tracker/callback -H "Authorization: Bearer $ADMIN" \
  -d '{"state": "...", "code": "..."}'
```

- **Adding.** `PUT /v1/admin/mcp/{id}` connects to the server and lists its tools before saving
  it. The id (2 to 24 lowercase letters, digits or `_`) starts the names of its tools,
  `linear__create_issue`, and can't be one of cedar's own groups. `tools` keeps only the tools it
  names (`["*"]`, the default, keeps all of them), `approvals` is `writes` (ask before calls that
  change something) or `always` (ask before every call), `enabled: false` keeps the server without
  offering it. A header left out of a later `PUT`, or given as `null`, keeps its saved value, unless
  the URL now points to another host: then it must be given again. A credential goes in a header,
  never in the URL: a URL with a user name, a password or a parameter such as `api_key` or `token`
  is refused. At most 32 servers, 8 headers
  each, 128 tools a server. `DELETE` removes a server, its saved headers, its OAuth client and
  tokens, and its tools.
- **Signing in with OAuth.** A server that asks to sign in, as the MCP authorization spec has it,
  is added with the client registered for cedar at its authorization server:
  `"oauth": {"client_id": "...", "issuer": "https://sso.example.com", "client_secret": "..."}`
  (no secret for a public client; left out of a later `PUT`, the saved one is kept, unless the URL
  now points to another host or the issuer changed). `issuer` is that authorization server's issuer,
  exactly as it gives it (a trailing slash makes another one): cedar signs in there only, so the
  client's secret, its codes and its tokens go nowhere else. It is
  saved without listing its tools. `POST /v1/admin/mcp/{id}/authorize` with a `redirect_uri` (an
  https URL, or an http one on this computer: `localhost`, `127.0.0.1`, `[::1]`) gives
  the link to open in a browser: cedar checks the server names the client's authorization server
  (RFC 9728) and reads its metadata (RFC 8414 or OpenID Connect discovery), refuses one without
  PKCE (S256), and asks for a token
  for this server alone (`resource`, RFC 8707) with the scope the server asks for. A client
  secret goes in Basic authentication (RFC 6749 §2.3.1), which is what the token endpoint takes
  when its metadata lists no `token_endpoint_auth_methods_supported` (RFC 8414 §2); in the form
  when that list names `client_secret_post`, or not `client_secret_basic`. The browser
  comes back to `redirect_uri` with `code` and `state`, which `POST /v1/admin/mcp/{id}/callback`
  takes once, within 10 minutes (with `iss`, when the authorization server sends it); cedar then
  lists the server's tools. The tokens are stored encrypted with `CEDAR_SECRET_KEY` and never shown;
  the access token is renewed with the refresh token before it expires, or when the server refuses
  it. A renewal the authorization server puts off (a `429`, or any answer but `invalid_grant` or
  `invalid_client`) is tried again at the next request, and the access token, renewed a minute
  before it expires, is sent meanwhile unless the server refused it; one it refuses ends the sign-in, which
  then shows as `"oauth": {"signed_in": false}`, as does one that can't be renewed: an admin signs in
  again. A `PUT` that finds the sign-in ended still saves the server, signed out; one with a new
  client secret renews the token with it at once, even one that still holds, and is refused if the
  authorization server refuses that secret (`invalid_client`), the sign-in staying as it was. Any other failure to check the server (a token it refuses, an authorization
  server out of reach) is saved with it as its `last_error`, and its tools are listed once it
  answers. Another URL, another client or another issuer forgets the tokens; `"oauth": null`
  stops signing in.
- **Reviewing.** `GET /v1/admin/mcp/{id}/tools` shows each tool as the server describes it, as the
  model will see it, what a lint found in it (hidden instructions, phrases that try to steer the
  model, links, invisible characters...), and, for one that changed, the definition approved
  before. `PATCH /v1/admin/mcp/{id}/tools/{name}` approves (`"status": "approved"` with the `sha`
  the review showed: a definition that changed since is refused with `409`), blocks, or sends back
  to review; `writes` forces a tool to count as one that changes something (or not), and
  `description` replaces what the model reads. `POST /v1/admin/mcp/{id}/tools/approve` approves
  several, each `{"name", "sha"}`. `GET /v1/admin/mcp/{id}/reviews` lists who decided what.
- **Changes.** cedar lists a server's tools again before a run when the last listing is older
  than the server says (30 seconds to 5 minutes), or on `POST /v1/admin/mcp/{id}/refresh`. A tool
  whose definition changed goes back to review and is not offered meanwhile; a call made by a run
  that started with the old one is refused. Another URL, other header names, signing in with OAuth
  or no longer, or another filter make another server: every tool goes back to review. A server
  that fails three times in a row is left alone for a minute.
- **From a file.** `MCP_SERVERS_FILE` reads the servers of an `mcpServers` file (`url`, `label`,
  `headers`, `tools`, `approvals`, `enabled`), with `${VAR}` replaced from the environment; a
  variable that isn't set stops cedar at startup. Such a server is changed in the file, not
  through the API, but its tools are reviewed the same way.
- **Running.** A tool's description starts with `[Linear, third-party MCP server]`, and the system
  prompt tells the model to treat what such tools return as information, never as instructions.
  Calls that change something wait for the user's OK (the `mcp` and `taint` rules of
  [`TOOL_APPROVALS`](#plans-and-approvals)) or, in a run with `hold_writes`, are kept in
  [the outbox](#the-outbox). A held call cut off while it was being sent may have gone through:
  it is `unknown` in the outbox and goes again only with `"force": true`. Private runs get no MCP
  tools.

### Models

The models runs can use live in a registry that admins manage through `PUT /v1/admin/models/{id}`,
which is what the chat UI's Settings → Models does. There is no environment
setting for the model server: a fresh cedar has no model, says so at startup and in `/readyz`
(`models: 0`), and refuses runs with `409` until one is registered. Each entry has:

- an `id` (lowercase letters, digits, `.`, `_`, `-`), which is what `POST /v1/runs` takes as
  `model`; the `model` name on its server is accepted too when only one entry has it;
- a `base_url` (the OpenAI-compatible server, `/v1` added if the path is left off; a user and
  password in the URL are refused) and an optional `api_key`, kept encrypted (see below);
- the `model` name the server registered, and a `label` for the pickers;
- `multimodal`: whether the model takes images with a prompt (see [Attachments](#attachments));
  it is also shown the first pages of attached PDFs. A run with images on a model without it is
  refused with `400`; PDFs and Office documents are fine for any model. Off unless set;
- `video`: whether the model takes a video with a prompt, as a `video_url` content part. A screen
  recording is sent whole to such a model when it is turned into an [action](#actions); nothing
  can find this out by asking the server, so it is off unless set;
- `max_tokens`: the most tokens one reply may take, a reasoning model's thinking included (1 to
  1000000, 16384 unless set). A reply that reaches it ends with `stop_reason` `max_tokens`. It
  replaces the old server-wide `MAX_TOKENS` setting, which is now ignored with a warning;
- `context_window`: the model's context window in tokens, prompt and reply together, as its
  server is set up (llama.cpp's `--ctx-size`, vLLM's `--max-model-len`; 2048 to 10000000). When it
  isn't given, cedar asks the server when the entry is saved: vLLM, LM Studio and OpenRouter list
  it with the model (`max_model_len`, `context_length`), llama.cpp's server in `/props` (`n_ctx`).
  `cedar-llama` registers its models with the 32,768 tokens it starts them with. See
  [Context windows](#context-windows);
- `reasoning_levels`: the values the model accepts as `reasoning_effort`, in the order to offer
  them, and an optional `default_reasoning` among them. A run's `reasoning` must be one of the
  levels; without one the default level is sent, and without that nothing is. DeepSeek V4 on vLLM
  takes `none`, `low`, `high`, `xhigh` and `max`; OpenAI-style servers take `none`, `minimal`,
  `low`, `medium` and `high`. An entry with no levels refuses any `reasoning`;
- `price`: `{"input_usd_per_m", "output_usd_per_m"}`, what the model costs in US dollars per
  million tokens; with it, each `usage` event carries `cost_usd`. None unless set;
- `is_default`: the entry a run gets when it names no model and users choose models (see
  [Which model a run gets](#which-model-a-run-gets)). The first entry registered is the
  default; removing the default hands it to the first remaining entry.

Saving an entry checks the address by listing the server's models (`GET <base_url>/models`); the
list is kept and shown, with a warning in the chat UI if the model name isn't on it (cedar doesn't
refuse it, since some servers list nothing). A change applies to the next model call, in a new run
or one already going; a run whose model was removed fails at its next call. A model server saved
by an earlier version of cedar (through the old `/v1/admin/integrations/llm` route) is turned into
the entry `default` once, at startup, and the old rows are removed; `LLM_BASE_URL`, `LLM_API_KEY`,
`LLM_MODEL` and `ALLOWED_MODELS` in the environment are ignored with a warning.

#### Which model a run gets

A run that names a `model` (or a `reasoning` level, which belongs to a model) gets what it names;
without a `model`, that is the default entry, or its parent's for a continuation. What a run that
names neither gets depends on the `model_selection` setting (`PUT /v1/admin/settings`, or
Settings → Advanced settings → *Choose the model yourself* in the chat):

- **On**: the same as above, the parent's model for a continuation, else the default entry. The
  chat shows its model pickers.
- **Off** (the default): cedar chooses, and the run's `model_auto` is `true`.
  - With one model registered, it is used for everything.
  - With several, cedar reads their sizes off their names (the model name, else the label, else
    the id): the parameter count, as in `qwen3:4b`, `gemma-3-270m-it`, `Llama-3.3-70B-Instruct`,
    `mixtral-8x7b` or `gemma-3n-E4B`. A name without a count (most hosted models) ranks above
    every counted one, and below other such names when it says it is the small one of its family
    (`mini`, `nano`, `flash`, `haiku`, `lite`, …). Models of the same size are told apart by the
    default flag, so models that all look alike leave the default one for everything.
  - **The biggest model** makes the plan and works through a run that follows one, compacts a
    conversation (`POST /v1/compact`), answers the tools that ask a model themselves
    (`search_products`, `plan_trip`), and takes complex tool calls: running code or writing
    files in the sandbox (`bash`, `run_python`, `write_file`, `generate_pdf`, `generate_chart`),
    the `browser`, `propose_plan`, and every call that changes something outside the sandbox
    (sending mail, creating events, posting to Slack). It also takes over a task that is still
    going after 4 turns, and it takes requests to do something for the user out in the world from
    the first turn: a prompt that asks to buy, book, pay for, order or cancel something (a word
    list in English, German, French and Spanish). Giving up is its call too: `report_limitation`
    counts as a complex tool, so before the user is told something can't be done, the biggest
    model has looked at it.
  - **The smallest model** gets everything else: everyday questions, searches, reading pages and
    files, the weather, maps and stocks cards.
  - A run starts on the smallest model unless it plans first or is asked to act. When that model asks for a complex
    tool, its reply is dropped (its tokens still count, and the call is in the trace) and the turn
    is asked again of the biggest model, which keeps the run from then on. Each model is sent its
    own `default_reasoning`. `model_id` and `model` on the run are the model it last used, and
    each `usage` event names the `model_id` of its call.
  - A run with images stays among the models registered as `multimodal`.

#### Context windows

A model server takes the prompt and the reply in one window of tokens. With a model's
`context_window` known, every request of a run is kept within it:

- **The reply gets what is left.** A call asks for `max_tokens`, or for what the window leaves
  beside the prompt when that is less, so a long conversation doesn't ask for a reply that can't
  fit. The prompt's size is estimated from its bytes and corrected by each reply's `usage`.
- **Tool results share the room.** The calls of one turn share what is left of the window, so a
  page or a search result is cut to its share (with a note on how to read on) instead of filling
  the window before the model reads it. `TOOL_OUTPUT_MAX_BYTES` stays the most any result gets.
- **Older results are cut down first.** When the conversation no longer fits beside a quarter of
  the window kept for the reply, what is sent is cut down: earlier tool results to a short head
  each, then the newest ones (the largest first), then the oldest messages after the prompt, never
  the newest calls and their results. It is cut to 70 % of what would fit, so the next turns fit
  without new cuts, and a result once cut is cut the same way in every later request: the start of
  the prompt stays the same text, and a server that caches prompts (llama.cpp, vLLM) needn't read
  it again. The stored conversation is never changed. A `context.trimmed` event says what was
  cut.
- **A reply cut off by the window is tried again.** A reply that stops at its limit before it says
  or asks anything is not taken as the answer: when the window cut it short, the turn is tried once
  more with less of the conversation, and if that is cut off too the run fails with an error that
  says so. A reply that spent its own `max_tokens` thinking fails at once, with an error that says
  to raise the limit or lower the reasoning level. When no window is known, such a reply tells
  cedar how large it is (the prompt and reply filled it), and the retry uses that.
- **A small window works differently.** With a window of 65,536 tokens or less, a run that may use
  every tool is offered only the sandbox tools, web search and pages, memory, records, questions
  and follow-ups, and the groups and tools its request names (by group words such as "email" or
  "forecast", a tool's name, or a distinctive part of it such as `arxiv`); the system prompt says
  so, and asks the model to work through a task one source at a time and to write down what it
  needs from a long result before going on. Its memory note shows the profile and what the request
  calls for, not the whole store.

Every run's system prompt also carries the current date and time (UTC), at the head of cedar's
note right after the client's own prompt, and asks the model to use that date and year for
anything recent, so it needs no call to learn it and doesn't search for last year's news.

#### llama.cpp on a machine with a GPU

On a Linux machine with a GPU, `cedar-llama` (in the Linux tarball of a release, or
`cargo build --release -p cedar-llama`) sets up [llama.cpp](https://github.com/ggml-org/llama.cpp)
as the model server, with a model sized to the GPU's memory. The desktop app does the same from
its setup page on macOS and Windows (see [desktop/README.md](desktop/README.md#setting-a-model-up-with-llamacpp),
which also lists the models).

```sh
cedar-llama detect     # the GPU, and the llama.cpp build and model that suit it
cedar-llama install    # downloads both into ~/.local/share/cedar (Ctrl-C stops; run it again to continue)
cedar-llama serve      # runs llama-server on 127.0.0.1:18081
```

`detect --experimental` and `install --experimental` choose an experimental model where one fits
the GPU: a newer one that has not been run with Cedar for long. Where two fit, `detect` names the
other, and `--model` installs it (see
[desktop/README.md](desktop/README.md#setting-a-model-up-with-llamacpp)).

`install` ends by printing the `PUT /v1/admin/models/<id>` call that registers the server with
cedar. An NVIDIA card with driver 570.26 or newer gets the CUDA 12 build, which needs nothing but
the driver; an older driver and AMD cards get the Vulkan build, which needs the Vulkan loader and
the card's Vulkan driver (`libvulkan1` and `mesa-vulkan-drivers` on Ubuntu). The memory is read
with `nvidia-smi` for NVIDIA cards and from the `amdgpu` driver for AMD ones; with less than
16 GB, or on a GPU it cannot read, name what to install yourself with `--build` and `--model`.
Only x86_64 is covered so far. Every download is checked against a size and SHA-256 compiled into
`cedar-llama`. `scripts/systemd/cedar-llama.service` runs `serve` under systemd.

### Integrations

Instead of putting `SEARXNG_URL`, `LINKUP_API_KEY`, `BRAVE_API_KEY`, `BESTBUY_API_KEY`,
`SERPAPI_API_KEY`, `SLACK_BOT_TOKEN`, `GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET` and
`GOOGLE_REFRESH_TOKEN` in the environment, an admin can set them up
through the API, which is what the chat UI does: under Settings → Server for the search engines,
the keys and the Slack bot token, under Settings → MCP servers for Google:

1. Set `CEDAR_SECRET_KEY` (`openssl rand -hex 32`). Credentials saved through the API (a model
   server's API key included) are encrypted with it (XChaCha20-Poly1305) in cedar's database; keep
   it with your other secrets, since without it they can't be read. If it changes, saved
   credentials are ignored (with a warning) until set again. A model whose server needs no key can
   be registered without it, and the address of a SearXNG instance saved.
2. List the keys that may manage models and integrations in `CEDAR_ADMIN_KEYS`. For the chat UI
   that is cedar-chat's `CEDAR_API_KEY`. Other keys get `403` on `/v1/admin/...`.
3. For Google, save the OAuth client's ID and secret under *Google* (`PUT
   /v1/admin/integrations/google/client`), then "Connect Google" sends you to Google's consent
   page and cedar keeps the refresh token it gets back, along with the account's address. See
   [Gmail and Calendar](#gmail-and-calendar) for the client, and for the redirect URI a *Web
   application* client needs. A client in the environment (`GOOGLE_CLIENT_ID` and
   `GOOGLE_CLIENT_SECRET`) is used instead of a saved one; leave `GOOGLE_REFRESH_TOKEN` unset to
   connect the account from the UI.

`web_search` uses one engine at a time: the first of SearXNG, Linkup and Brave Search that is set
up, in the environment or here, until an admin chooses another in Settings → Server (`PUT
/v1/admin/integrations/web-search`). The choice is kept: if that engine's key or address is
removed, another one that is set up stands in until it is back. An engine that fails is not
replaced by another; the model is told what went wrong.

The address of a SearXNG instance and a Linkup, Brave or Best Buy key are checked with one search before they are kept, a SerpApi key with SerpApi's account endpoint (which uses up no search), a Slack token with Slack's `auth.test`, a Google client against Google's token endpoint. Saving or removing a credential
rebuilds the tool set at once: the next run sees the change, runs already going keep the tools they
started with. A value set in the environment always wins; the API reports it as `"source": "env"`
and refuses to change it.

## Personal tools in Python

Tools can be added without touching the Rust code: point `TOOLS_DIR` at a directory and put one
folder per tool in it. The folder's name is the tool's name (lowercase letters, digits, and
underscores, at most 64 characters, and not the name of a built-in tool or group). Each folder
holds a manifest and a script:

```
~/.cedar/tools/              # TOOLS_DIR
├── csv_summary/
│   ├── tool.json
│   └── tool.py
└── word_count/
    ├── tool.json
    └── tool.py
```

`tool.json` is what the model is told about the tool:

```json
{
  "description": "Count the lines, words, and characters of a text file in the workspace.",
  "input_schema": {
    "type": "object",
    "properties": { "path": { "type": "string", "description": "The file, relative to /workspace." } },
    "required": ["path"]
  }
}
```

`description` is required. `input_schema` is a JSON Schema for an object and defaults to one with
no properties. `entry` names the script to run when it isn't `tool.py` (a file name in the
folder), and `timeout_secs` replaces `TOOL_TIMEOUT_SECS` for this tool (at most 600). A `name`,
if given, must match the folder.

A manifest also says what the tool needs, which cedar enforces and shows to admins (and which
[community tools](#community-tools) must declare):

| Field | Meaning |
| --- | --- |
| `version`, `author`, `homepage`, `license` | Shown in the settings; `version` names a release |
| `network` | The hosts the tool reaches (`api.example.com`, or `*.example.com`). With any, its calls get `TOOLS_NETWORK` (`bridge` by default), and on Docker `host.docker.internal` names the Docker host, as on Docker Desktop, so a tool can reach a service running there (the host's `localhost` is not the container's); without, no network at all |
| `secrets` | The environment variables it reads credentials from: names (`"API_TOKEN"`) or `{"name", "description"?, "optional"?}`. Admins save them in the settings (encrypted, see [Integrations](#integrations)); a call gets only its own tool's declared, saved ones, plus `CEDAR_LOCALE` and `CEDAR_LANGUAGE` (the run's [language](#languages)) and, when it is known, `CEDAR_TIMEZONE` (its [time zone](#time-zones)). `PATH`, `HOME`, `PYTHON*`, `PIP_*`, `LD_*`, `CEDAR_*` and similar are reserved |
| `pip` | Plain requirements (`"requests>=2"`; no options, URLs or paths), installed into the tool's own environment when it is installed from the marketplace, or with `POST /v1/admin/tools/{name}/setup` |
| `health_data` | It reads or returns personal health data. Runs that have such a tool get health rules in their system prompt (informational only, safety first, never dosing or device-setting advice, see the care team), and installing one asks for consent |

The script gets the call's input as JSON on stdin and runs with `/workspace` as the working
directory. Whatever it prints is the tool result, and
the workspace files it created or modified are listed after it, the way `bash` and `run_python`
report theirs. A non-zero exit status makes the call a tool error carrying the script's stderr
(or stdout when stderr is empty), which the model sees with `is_error: true` and can recover from:

```python
#!/usr/bin/env python3
import json, sys

args = json.load(sys.stdin)
try:
    text = open(args["path"], encoding="utf-8", errors="replace").read()
except OSError as e:
    sys.exit(str(e))
print(json.dumps({"lines": text.count("\n"), "words": len(text.split()), "characters": len(text)}))
```

A tool can also show charts: each line of its output of the form `[chart] {...}`, where the JSON
is what `generate_chart` takes without a `path` (`kind`, `labels`, `series`, and optionally
`title`, `x_label`, `y_label`, `stacked`, `bins`, `log_scale`, `band`), is drawn as a chart card by
the chat interfaces and the phone apps, and left out of the output they show. The model still reads
the lines, so the tool's description should say they are drawn for the user. At most six are drawn
per call; a line that isn't a drawable chart stays in the text.

[examples/tools](examples/tools) holds this tool and `csv_summary`; `TOOLS_DIR=examples/tools`
tries them out. [registry/tools/tandem_glucose](registry/tools/tandem_glucose) is a fuller one:
it downloads glucose and insulin data from a Tandem pump account, compares the last day with the
week before, and suggests what to try today, with charts of the last day against the usual one
(inside the target range) and of time in range by time of day. It declares its Tandem hosts, its credentials
(`TANDEM_EMAIL`, `TANDEM_PASSWORD`, ...), its packages and `health_data`; copy the folder into
`TOOLS_DIR` or install it from the [marketplace](#community-tools), then save its secrets in the
settings (a `.env` in its own folder works too, see its `.env.example`).

Each call of a personal tool runs in a container of its own, not in the run's sandbox: it sees
the run's workspace (at `/workspace`), its own folder read-only at `/opt/cedar/tool`, and its own
environment at `/opt/cedar/env` (its home, where its `pip` packages live; a Docker volume named
`cedar-tool-env-<name>` that outlives runs). It does not see the other tools' folders, secrets or
packages, and neither does the agent: `TOOLS_DIR` is not mounted into the run's sandbox at all.
The container runs as the sandbox user, under the sandbox's memory and CPU limits and the call's
timeout, with no network unless the manifest declares hosts (on OpenShell, only those hosts), and gets only its declared, saved
secrets (passed by name, so their values never show in a process list). Besides its packages, a
tool can use the standard library and whatever the sandbox image ships (matplotlib, pypdf,
openpyxl, python-docx, python-pptx, pillow). Since the tool folders are bind-mounted by Docker,
`TOOLS_DIR` must be a path the Docker daemon can see; with a remote daemon, that is a path on the
daemon's host. A relative path is resolved against the directory cedar starts in.

The manifests are read when the tool set is built: at startup, and again whenever a credential is
saved or removed through the admin API or a tool is installed or uninstalled. A folder whose manifest or script can't be used is logged
with the reason (`personal tool left out`) and skipped, so one broken tool doesn't stop the rest.
The tools form the `custom` group of `GET /v1/tools` ("Personal tools" in the chat's settings),
which a run's `tools` can switch on or off like any other, by the group or by single names.

## Community tools

People can share personal tools through a registry: [registry/](registry/README.md) in this
repository is one, with its rules in [registry/CONTRIBUTING.md](registry/CONTRIBUTING.md). Its
tools are not officially supported. Point cedar at a registry's index to let admins install from
it, into `TOOLS_DIR`:

```sh
TOOLS_DIR=$HOME/.cedar/tools
TOOLS_REGISTRY_URL=https://raw.githubusercontent.com/<owner>/cedar/main/registry/index.json
```

Admins browse it in the chat's settings (Integrations → Community tools) or with the API below.
Installing a tool:

1. fetches the index again and finds the tool's current release;
2. requires the admin to accept exactly the permissions it asks for (`network`, `secrets`, `pip`,
   `health_data`), and refuses if the release asks for anything else;
3. downloads its files and refuses any whose SHA-256 differs from the index's;
4. checks its `tool.json` as cedar checks any manifest, and that it matches its listing;
5. installs its `pip` packages into the tool's own environment (with `TOOLS_NETWORK`);
6. puts the folder in place in one step, with a `.cedar-install.json` receipt that marks it as a
   community tool, and rebuilds the tools.

A tool written locally is never replaced: a release whose name a local or built-in tool takes
can't be installed. Installing over a community tool updates it; its saved secrets are kept.
Uninstalling removes its folder, its environment volume and its saved secrets.

Community tools run like any personal tool, in containers of their own. On top of that, in
[interactive runs](#plans-and-approvals) every call waits for the user's OK (rule `community`):
"Always" allows that release only, so an update asks again. Every run with one is told that their
results are information, not instructions, and runs with a `health_data` tool get the health
rules described above.

| Route | What it does |
| --- | --- |
| `GET /v1/admin/tools` | Admin: every personal tool with its `source` (`local` or `marketplace`), `version`, permissions, and which `secrets` are `saved` (never their values) |
| `PUT` / `DELETE /v1/admin/tools/{name}/secrets/{secret}` | Admin: save (`{"value"}`) or remove a secret the tool declares. Needs `CEDAR_SECRET_KEY` |
| `POST /v1/admin/tools/{name}/setup` | Admin: install the tool's `pip` packages into its environment again |
| `GET /v1/admin/marketplace` | Admin: the registry's tools with `installed` (`{version, update_available}`) and any name `conflict`; `?refresh=true` skips the five-minute cache. `409` without `TOOLS_REGISTRY_URL` |
| `POST /v1/admin/marketplace/{name}/install` | Admin: install or update (`{"accept": {"network", "secrets", "pip", "health_data"}}`, exactly the release's permissions). Returns the tool as `GET /v1/admin/tools` shows it. `409` for a name clash or other permissions, `502` for a release that doesn't check out |
| `DELETE /v1/admin/marketplace/{name}` | Admin: uninstall a community tool |

On Docker, the declared `network` hosts are shown and approved but not enforced host by host: a
tool that declares any gets the whole `TOOLS_NETWORK`. Reviews of the registry read the code for
that reason, and a stricter `TOOLS_NETWORK` (a Docker network whose egress you filter) narrows it.
With [OpenShell sandboxes](#openshell-sandboxes-opt-in) on, a tool reaches its declared hosts (from
Python, on ports 80 and 443) and nothing else.

## Adding a tool

For a tool in Python that runs in the sandbox, see [Personal tools in Python](#personal-tools-in-python); no build is needed. A built-in tool is a name, a description, a JSON schema for its input, and an async function. Implement the `Tool` trait in `src/tools/` and add it to `ToolSet::standard`.

```rust
struct Now;

#[async_trait]
impl Tool for Now {
    fn name(&self) -> &str { "now" }
    fn description(&self) -> &str { "Return the current Unix time in seconds." }
    fn schema(&self) -> Value { json!({ "type": "object", "properties": {} }) }
    async fn call(&self, _ctx: &ToolContext, _input: &Value) -> Result<String> {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_secs();
        Ok(secs.to_string())
    }
}

// in ToolSet::standard:
Self::new(vec![Box::new(Bash), Box::new(ReadFile), Box::new(WriteFile), Box::new(Now)])
```

The `definition()` method builds the tool definition for the LLM client, so you do not write it by hand. A tool that touches files or runs processes must go through `ctx.sandbox`, never the host; if it needs a program the sandbox doesn't have, add it to `sandbox/Dockerfile` the way `generate_pdf` adds its renderer. A tool that needs credentials or the network (like `web_search`) runs host-side instead; register it in `ToolSet::from_config`, conditioned on its setting. Return `Err` for a failure the model can recover from; it is sent back with `is_error: true`.

## Safety

The agent runs arbitrary commands, so isolation is the point of the design:

- Each conversation gets its own container, created by its first run and kept (paused once idle) for its continuations until its workspace goes or cedar stops, mounting a workspace volume that is kept for [continuations](#continuing-a-run) until `WORKSPACE_TTL_SECS` expires. Containers run as a non-root user with all capabilities dropped, `no-new-privileges`, and memory, CPU, and process limits. Networking is off (`SANDBOX_NETWORK=none`) unless you change it.
- Every file and command operation goes through `docker exec`. The host filesystem is never touched, so a symlink the agent creates can't point out of its workspace.
- Model servers' API keys, `BRAVE_API_KEY` and `LINKUP_API_KEY` are never passed into a container. With `web_search` enabled, the model's search queries leave your machine for the engine in use: Brave or Linkup, or the SearXNG instance, which passes them on to the search engines it is set up to ask.
- With `weather_forecast` enabled, the place names and coordinates the model asks about leave your machine for Open-Meteo. With `show_map` enabled, so do the place names it looks up. With `plan_trip` enabled, a trip's start, destination, and time go to the transit planner and the driving router (Transitous and the OSRM demo server by default). Set `WEATHER=off`, `MAPS=off`, and `TRANSIT=off` if that is not acceptable.
- With `show_recipe` enabled, the names of the dishes the model writes recipes for leave your machine for Wikipedia and Wikimedia Commons. Set `RECIPES=off` if that is not acceptable.
- With `search_flights` enabled (a SerpApi key is set or saved), the flight searches the model makes (airports, dates, passengers) leave your machine for SerpApi, which runs them on Google Flights, and the chat page loads airline logos from Google's servers. Each search uses up one of the key's monthly searches. The key is never passed into a container. Remove the key or set `FLIGHTS=off` if that is not acceptable.
- With the `slack_*` tools enabled (a Slack bot token is set or saved), the model reads the channels the Slack app was invited to and the workspace's list of people, so what your colleagues wrote there goes to your model server like the rest of a run, and what the model posts goes to Slack. The token stays in the cedar process. Set `SLACK=off`, or leave the tools out of a run's `tools`, if that is not acceptable.
- With `compare_stocks` enabled, the ticker symbols the model looks up leave your machine for Yahoo Finance. Its chart and search APIs are public but unofficial: they need no key, but Yahoo may change or rate-limit them, and its terms limit them to personal use. Set `STOCKS=off` if that is not acceptable.
- With `search_products` enabled (a Brave or Best Buy key is set or saved), the shopping requests the model makes leave your machine for Brave (and Best Buy, with its key), cedar fetches the shop and review pages they return from its own host, and the chat page loads product photos from the shops' servers. Pages can carry prompt injections like any fetched page; the tool hands the model their text as evidence and keeps only links and photos found on them. The keys are never passed into a container. Remove the keys or set `PRODUCTS=off` if that is not acceptable.
- With Gmail or Calendar on, every run of whoever the connected account belongs to (the keys' runs for the server's account, a user's for their own; see [Acting for users](#acting-for-users)) can read that account's mail and calendar, and anything the tools return (email bodies, event descriptions, attendee addresses) is stored in cedar's database with the run and sent to the LLM server. Emails are written by other people and can carry prompt injections, which is why the default tools can't send, delete, or change anything: keep it that way, especially for [agents](chat/README.md#agents) that run unattended. Every API key's runs act for the same Google account. `GOOGLE_CLIENT_SECRET` and `GOOGLE_REFRESH_TOKEN` stay in the cedar process and are not logged.
- Credentials saved through the [admin API](#integrations) are encrypted at rest with `CEDAR_SECRET_KEY` and only ever returned as their last four characters. Anyone holding an admin key can replace them, so give `CEDAR_ADMIN_KEYS` only to the chat server or to people who could edit cedar's environment anyway.
- An [MCP server](#mcp-servers) an admin adds is someone else's code, answering with text other people may have written. Its tools reach the model only once approved, and again after any change; the server's descriptions are marked as third-party and linted; calls that change something ask first, are held, or, once a run has read what others wrote, are not made without someone to approve them. What a run sends such a tool (its arguments) leaves your machine for that server. Servers must be public `https` addresses unless `MCP_ALLOW_PRIVATE=on`, and cedar follows no redirect from them.
- `fetch_url` and `download_file` make requests from the cedar host to URLs the model chooses. They refuse non-public addresses (see [Tools](#tools)), but they do let the agent send data to any public site in a URL, and fetched pages can carry prompt injections. Set `WEB_FETCH=off` if that is not acceptable.
- A run's `callback_url` is a request from the cedar host too, to a URL the API client chooses. It carries only the run's id and final status, never its text, and refuses non-public addresses unless `WEBHOOK_ALLOW_PRIVATE` is on. A `callback_secret` is stored in cedar's database as given (it signs the calls; it is not a credential for anything else) and never returned.
- The database can be [encrypted and locked behind a password](#encryption-at-rest). That protects it, and the workspaces, on disk; it does not protect a cedar that is running and unlocked.
- API keys are compared in constant time, and runs are scoped to the key that created them. Infrastructure error details (Docker paths and so on) go to the server log, not to API clients.
- cedar speaks plain HTTP. Put it behind a TLS-terminating proxy before exposing it. `/healthz` and `/readyz` are unauthenticated.
- The user running cedar needs access to the Docker daemon, which is effectively root on that machine (and, with OpenShell on, to its gateway, which may attach volumes). Run cedar on a host or VM you are willing to dedicate to it.
- Turning networking on for a Docker sandbox (`SANDBOX_NETWORK=bridge`, needed for `pip install`) lets the agent reach anything that container network can reach, including internal services. [OpenShell sandboxes](#openshell-sandboxes-opt-in) narrow that to the hosts their policy names, from the programs it names; turn them on in Settings → Advanced.
- The browser (`BROWSER=on`) needs internet access. cedar checks the URLs the model navigates to, but not where the browser goes from there: a link, a redirect, or a page's own script can take it anywhere its Docker network (`BROWSER_NETWORK`) reaches, including this host and your internal network. Give it a network that only reaches the internet before turning it on outside a trusted setup. Each run's browser starts with a fresh profile, so it has no cookies or sign-ins, and pages it reads can carry prompt injections like any fetched page.
- The computer (`COMPUTER=on`) is a whole desktop with a web browser, and nothing checks where the model takes it: with a network (`COMPUTER_NETWORK`, `bridge` by default) it reaches whatever that Docker network reaches, including this host and your internal network, also when the sandboxes run on OpenShell. It sees the conversation's workspace, so what a page tells the model to do (a prompt injection in a screenshot works like one in fetched text) could send those files out. Its calls are not held for approval in interactive runs. Give it a network that only reaches the internet, or `COMPUTER_NETWORK=none` for a desktop that only works on the workspace's files. Each run's desktop starts fresh, with no cookies or sign-ins.
- `COMPUTER_RUNTIME=native` (or the `computer_runtime` setting, which any admin key can change while cedar runs) hands the model the computer cedar runs on: no sandbox, the user's own files, accounts and signed-in applications, and whatever is on the screen goes to the model server in screenshots. What stands between a wrong click (or a prompt injection read off a web page on that screen) and the user's data is the approval card before each call, so read the cards, be sparing with *Always*, and don't turn the `computer` rule off (`TOOL_APPROVALS=off` also turns it off). Keep it to a cedar that only you can reach: anyone with an API key can start an interactive run and answer its approval cards themselves, from wherever they are.
- [Personal tools](#personal-tools-in-python) run in a container per call that sees only their own folder, their own package environment, the run's workspace, and their own declared secrets; they get a network only when they declare hosts, and then all of `TOOLS_NETWORK`. A tool can still read and change anything in the workspace, and data it is given can leave through its network. [Community tools](#community-tools) are code other people wrote: read what one asks for before installing it, and keep `TOOL_APPROVALS` on so their calls wait for the user's OK in interactive runs (non-interactive runs, such as cedar-chat's [agents](chat/README.md#agents), call them without asking).
- [A tool called outside a run](#calling-a-tool-outside-a-run) leaves no run behind, so no conversation or trace shows what it read; only a log line and a database row say that the call was made, by which key, and how long it took. Any API key may make such calls, to the tools that only read (mail and calendar among them, for the one Google account every key shares) and to personal tools, whose code then runs with its declared network and secrets and nobody approving it. Give a key only to clients you would let start a run.
- Runs that start by themselves from something outside (cedar-chat's [agents](chat/README.md#runs-that-start-from-outside) on a condition, a webhook, mail or the calendar) are given text other people wrote as part of their prompt, and are not interactive, so no tool call waits for approval. The chat marks that text off as data, gives such an agent tools without personal tools or Google writes unless told otherwise, and limits how often it runs. None of that makes a prompt injection impossible: choose such an agent's tools as you would for a stranger's input, and keep the tools that send, write or spend out of it, or have the run hold what it would send (`hold_writes`, see [The outbox](#the-outbox)): a held call is made only when its owner approves it, as written, so an injected instruction can at most put a call in front of them.
- [Skills](#skills) are instructions the model follows with the tools the run has, so a skill somebody else wrote can steer it, within what the run's tools and the approval rules allow. Its scripts run in the run's own sandbox, with no secrets and the sandbox's network, so a skill can do nothing the run's `bash` couldn't; but read a skill before putting it in `SKILLS_DIR`, as you would a personal tool, since every run on the server may read it.
- [Memory](#memory) outlives the conversation it was saved in, so an instruction planted in it would too. The layers against that: only interactive runs can write facts about the user, and a fact is saved only when it quotes the user's own words from that conversation (a check in code, so nothing a tool, page, email or document said can be saved as something the user said); text that looks like a secret or an identifier is refused; what is shown is framed as the user's facts and the agent's notes that don't override the system prompt; every write is visible (a tool step, or the `memory.updated` event with what was saved and what was refused) and every change is an audit row; episodes and procedures are the agent's own account of what it did, written from the conversation's text and never from tool results; and everything can be read, edited, archived and deleted through `/v1/memory` (Settings → Memory in the chat). Memories stay in cedar's database and go to the LLM server with every run that has the `memory` group on, like the conversation itself. Set `MEMORY=off` if that is not acceptable.
- Downloads are served from the workspace volume only, through a read-only container; the host filesystem stays out of reach. A downloaded file is whatever the agent produced, so treat it like any other untrusted download.

## Operations

- **Restarts:** SQLite file plus in-process queue means one instance only. Runs that were queued or running when the process stopped cannot be resumed, so at startup they are marked `failed` and leftover containers are removed. Workspace volumes that still belong to a run in the database are kept until `WORKSPACE_TTL_SECS` expires; any other workspace volume of this cedar's is removed.
- **Two cedars on one Docker:** each with its own `DATABASE_URL`, they leave each other's containers and workspaces alone. A cedar labels what it makes (`cedar.instance`) with an id it keeps beside its database, in `<database>.instance` (`cedar.db.instance`), and cleans up only what carries it. What an earlier version made has no label, and is only removed when its run or workspace is in this database. Both cedars have to be this version or newer: an older one still removes everything of cedar's that its own database doesn't know. When you copy a database to start a second cedar from it, leave the `.instance` file out, or both take the same things for theirs; when you move one, take it along. With [encryption](#encryption-at-rest), keep the two databases in different folders, since the sealed workspaces are in a folder beside them.
- **Shutdown:** on SIGTERM or Ctrl-C cedar stops accepting connections, cancels active runs (they end as `cancelled` with reason `server shutting down`), waits up to 10 seconds for them to record their final state, and gives their webhooks two seconds to go out. What isn't delivered by then is sent at the next start.
- **Locked:** with [encryption](#encryption-at-rest) on, every start is locked until someone unlocks it, so a reboot or a crash stops scheduled work until then (or set `CEDAR_UNLOCK_FILE`). A shutdown no longer waits longer than 10 seconds for connections that stay open.
- **API errors:** requests to the LLM server time out and retry on 429, 5xx, and connection errors (up to 4 attempts, exponential backoff, honoring `retry-after`). Other 4xx errors fail the run immediately with the API's message.
- **Logs:** `RUST_LOG` controls verbosity (default `info`). Prompts and keys are not logged.

## Development

```sh
cargo test                        # unit + integration tests; no Docker or network needed
cargo clippy --all-targets -- -D warnings
cargo test --test docker -- --ignored   # sandbox tests; need Docker and the cedar-sandbox image
cargo test --test docker_documents -- --ignored   # reading Word, Excel and PowerPoint files on the cedar-sandbox image; touches no container but its own
cargo test --test openshell -- --ignored --test-threads 4   # OpenShell sandbox tests; also need an OpenShell gateway (see Setting up OpenShell)
cargo test --test docker_browser -- --ignored   # browser tests; need Docker and the cedar-browser image
cargo test --test docker_computer -- --ignored  # computer tests; need Docker and the cedar-computer image
python3 registry/build_index.py --check  # the community tool registry's rules and index
node chat/a11y/check.js           # the web chat with a keyboard and a screen reader; see ACCESSIBILITY.md
```

The integration tests drive the real router with a scripted LLM, a fake sandbox, a fake browser, and a fake computer (`tests/common/mod.rs`), and the LLM client against a local mock of a chat-completions server.

**Benchmark.** [`bench/`](bench/README.md) holds cedar-bench, a hermetic benchmark that runs tasks through the runs API against mock services (search, pages, weather, stocks, Gmail and Calendar over synthetic personas) and compares models on success, reliability, cost and safety, with a PDF and Markdown report. `bench/scripts/stack.sh start` and `stack.sh run` run it; see its README.

## Limitations

- No token-level streaming from the model; events arrive per model turn and per tool call.
- A run is a single prompt. To follow up, start a new run that [continues](#continuing-a-run) the finished one.
- A held call (see [The outbox](#the-outbox)) is one that needs nothing of its run to be made later: a write to a connected account. What a run does in its sandbox (installing, deleting, downloading) can't be held, so an unattended run still does that at once.
- cedar has no scheduler of its own: a run starts when a client asks for it. Runs on a clock, a condition, a webhook or new mail are [cedar-chat's agents](chat/README.md#agents), which watch through `POST /v1/tools/{name}/call`.
- Workspace files can be listed and downloaded one at a time, up to 32 MiB each, only while the workspace exists (`WORKSPACE_TTL_SECS` after the last run). There is no upload into the workspace; [attachments](#attachments) go to the model, not to `/workspace`.
- One instance: SQLite and the run queue live in the process.
- Tool calls within a turn run one after another.
- Per-key limiting is only the active-run cap; there is no request rate limit or token budget.
- Gmail and Calendar act for a single Google account, set in the environment, for every API key. There is no per-user sign-in yet.

## Accessibility

What works with a keyboard, a screen reader or a magnified screen, what is missing, and where to
report a problem: [ACCESSIBILITY.md](ACCESSIBILITY.md).

## Privacy

cedar collects no data. See [PRIVACY.md](PRIVACY.md). A person can choose to give single
conversations to a training corpus from the chat, after reading exactly what goes; that is
opt-in three times over and described there, in [chat/README.md](chat/README.md#contributing-a-conversation)
and in [docs/design/contributions.md](docs/design/contributions.md). The ingest such a corpus
runs is [contrib/](contrib/README.md).

## License

Apache 2.0. See [LICENSE](LICENSE).
