"""Runs tasks against a cedar server: for each model x reasoning level x task x repeat, reset the
fixtures, submit the run, follow its events, play the scripted user, collect what it left behind,
and grade it. Each trial is appended to `results.jsonl` as soon as it is graded, so an interrupted
sweep resumes where it stopped (`--resume`).

The run config (see bench/models.example.yaml):

    cedar: {url: http://127.0.0.1:8080, key_env: CEDAR_BENCH_KEY, admin_key_env: CEDAR_BENCH_ADMIN_KEY}
    # or several servers: cedar looks up the calendar time zone once per process, so personas in
    # different time zones need different cedar processes (all pointed at the same fixtures).
    # A server with a `timezone` takes only personas in it; one without takes the first it gets.
    # cedar:
    #   - {url: http://127.0.0.1:8080, key_env: CEDAR_BENCH_KEY, timezone: America/Los_Angeles}
    #   - {url: http://127.0.0.1:8081, key_env: CEDAR_BENCH_KEY, timezone: Europe/Berlin}
    fixtures_url: http://127.0.0.1:8765
    repeats: 3
    trial_timeout_secs: 900
    models:
      - id: deepseek                      # cedar's id: lowercase, digits, . _ - (<= 64 chars)
        reasoning: [none, high]           # levels to sweep; omit for the model's default
        register:                         # optional: PUT /v1/admin/models/{id} before the sweep
          base_url: http://localhost:8000/v1
          model: deepseek-ai/DeepSeek-V4-Flash
          api_key: sk-...                 # or api_key_env: NAME_OF_AN_ENV_VAR
          reasoning_levels: [none, low, high, max]
          price: {input_usd_per_m: 0.27, output_usd_per_m: 1.10}

    speech: local                         # or fixtures: where recordings are written down

Tasks with `needs` (see cedar_bench.schema.NEEDS) get those features turned on on every server
before the sweep (`prepare_media`); a task whose feature a server can't have is skipped there.
`speech: local` (the default) has cedar write recordings down with its own model, as a user's
cedar would; `speech: fixtures` points it at the fixture server's speech provider, which writes
down the bench's recordings word for word, without a download, and notes what it was sent.
"""

from __future__ import annotations

import base64
import dataclasses
import datetime as dt
import json
import os
import re
import time
import urllib.request
from pathlib import Path
from typing import Any

import yaml

from . import __version__, grading, timeutil
from .client import Cedar, CedarError
from .pdfgen import make_pdf
from .schema import Task
from .user import ScriptedUser

TERMINAL = {"run.completed", "run.failed", "run.cancelled"}
MEDIA_TYPES = {
    ".pdf": "application/pdf", ".png": "image/png", ".jpg": "image/jpeg", ".jpeg": "image/jpeg",
    ".gif": "image/gif", ".webp": "image/webp",
    ".mp3": "audio/mpeg", ".m4a": "audio/mp4", ".wav": "audio/wav", ".ogg": "audio/ogg",
    ".opus": "audio/opus", ".flac": "audio/flac", ".webm": "audio/webm",
}
# How long the first speech-to-text download may take (CEDAR_BENCH_SPEECH_TIMEOUT, seconds).
SPEECH_TIMEOUT = 1800


def _fixtures(url: str, path: str, body: dict | None = None) -> dict:
    req = urllib.request.Request(
        url.rstrip("/") + path, method="POST" if body is not None else "GET",
        data=json.dumps(body).encode() if body is not None else None,
        headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=30) as resp:
        return json.load(resp)


def resolved(task: Task, anchor: dt.date, base: str) -> Task:
    """The task with its date tokens and `{base}` (the fixture server's address) filled in."""
    def fill(value):
        return json.loads(json.dumps(timeutil.resolve(value, anchor)).replace("{base}", base))

    return dataclasses.replace(task, run=fill(task.run), user=fill(task.user),
                               checks=fill(task.checks), sessions=fill(task.sessions))


def attachments(task: Task, fixtures_dir: Path) -> list[dict]:
    out = []
    for a in task.run.get("attachments") or []:
        if "text_pdf" in a:
            data, media = make_pdf(a["text_pdf"], title=a["name"]), "application/pdf"
        else:
            path = fixtures_dir / a["path"]
            data = path.read_bytes()
            media = a.get("media_type") or MEDIA_TYPES[path.suffix.lower()]
        out.append({"name": a["name"], "media_type": media, "data": base64.b64encode(data).decode()})
    return out


def run_body(task: Task, model: str, reasoning: str | None, fixtures_dir: Path) -> dict:
    r = task.run
    body: dict[str, Any] = {"prompt": r["prompt"].strip(), "model": model,
                            "plan": str(r.get("plan", "off")),
                            "interactive": bool(r.get("interactive", False))}
    for key in ("tools", "max_turns", "locale", "system"):
        if key in r:
            body[key] = r[key]
    if reasoning:
        body["reasoning"] = reasoning
    files = attachments(task, fixtures_dir)
    if files:
        body["attachments"] = files
    return body


def run_trial(cedar: Cedar, fixtures_url: str, fixtures_dir: Path, task: Task, model: str,
              reasoning: str | None, timeout: float) -> tuple[dict, grading.Trial]:
    state = _fixtures(fixtures_url, "/_admin/reset", {"persona": task.persona, "anchor": task.anchor})
    anchor = dt.date.fromisoformat(state["anchor"])
    task = resolved(task, anchor, state["base"])
    user = ScriptedUser(task.user)
    deadline = time.monotonic() + timeout
    runs: list[dict] = []
    events: list[dict] = []
    error = None
    body = run_body(task, model, reasoning, fixtures_dir)
    started = time.monotonic()
    # Memory outlives runs, so every trial starts from none and holds its earlier conversations
    # itself (see Task.sessions); the key's memory is cleared again once the trial is graded.
    cedar.clear_memory()
    try:
        for i, sess in enumerate(task.sessions):
            # An earlier conversation, attended (so cedar notes what the user said), run to its end.
            sbody: dict[str, Any] = {"prompt": sess["prompt"].strip(), "model": model,
                                     "interactive": bool(sess.get("interactive", True)), "plan": "off"}
            for key in ("tools", "max_turns", "locale", "system"):
                if key in sess:
                    sbody[key] = sess[key]
            if reasoning:
                sbody["reasoning"] = reasoning
            srun = cedar.create_run(sbody)
            try:
                for ev in cedar.events(srun["id"], deadline):
                    ev["run_id"] = srun["id"]
                    ev["session"] = i
                    events.append(ev)
                    data = ev.get("data") or {}
                    if ev["type"] == "approval.required":
                        cedar.answer_approval(srun["id"], data["id"], user.decide(data))
                    elif ev["type"] == "plan" and data.get("awaiting"):
                        cedar.answer_plan(srun["id"], user.plan(data["steps"]))
            except TimeoutError:
                cedar.cancel(srun["id"])
                raise RuntimeError(f"session {i} timed out after {timeout:.0f}s")
            done = cedar.run(srun["id"])
            if done.get("status") != "completed":
                raise RuntimeError(f"session {i} ended {done.get('status')}: {done.get('error')}")
        while True:
            run = cedar.create_run(body)
            questions: list[dict] = []
            try:
                for ev in cedar.events(run["id"], deadline):
                    ev["run_id"] = run["id"]
                    events.append(ev)
                    data = ev.get("data") or {}
                    if ev["type"] == "approval.required":
                        cedar.answer_approval(run["id"], data["id"], user.decide(data))
                    elif ev["type"] == "plan" and data.get("awaiting"):
                        cedar.answer_plan(run["id"], user.plan(data["steps"]))
                    elif ev["type"] == "tool.call" and data.get("name") == "ask_user":
                        questions = (data.get("input") or {}).get("questions") or []
            except TimeoutError:
                cedar.cancel(run["id"])
                error = f"trial timed out after {timeout:.0f}s"
            runs.append(cedar.run(run["id"]))
            if error or runs[-1].get("stop_reason") != "ask_user":
                break
            reply = user.answer(questions)
            if reply is None:
                break
            # A continuation keeps its parent's tools, plan mode and callback unless it names them.
            body = {"prompt": reply, "parent_id": run["id"], "model": model,
                    "interactive": body["interactive"]}
            if reasoning:
                body["reasoning"] = reasoning
    except Exception as e:  # a harness failure: record it, grade what there is
        error = f"harness: {e!r}"

    last = runs[-1]["id"] if runs else None
    listing = cedar.files(last) if last else {"files": []}
    try:
        memory = cedar.memory()
    except Exception as e:  # noqa: BLE001
        memory, error = [], error or f"harness: {e!r}"
    trial = grading.Trial(
        prompt=task.run["prompt"], runs=runs, events=events, files=listing.get("files", []),
        fetch_file=(lambda p: cedar.file(last, p)) if last else (lambda p: b""),
        fixture_state=_fixtures(fixtures_url, "/_admin/state"), error=error, memory=memory,
    )
    try:
        cedar.clear_memory()
    except Exception:  # noqa: BLE001
        pass
    result = grading.grade(task, trial)
    wrong = wrong_zone(events, state.get("timezone"))
    if wrong:
        result.update(passed=False, error=f"harness: cedar's calendar answered in {wrong}, the "
                      f"persona is in {state['timezone']} (one cedar process per time zone)")
    result.update({"anchor": anchor.isoformat(), "run_ids": [r["id"] for r in runs],
                   "duration_secs": round(time.monotonic() - started, 1)})
    return result, trial


def wrong_zone(events: list[dict], zone: str | None) -> str | None:
    """The time zone a calendar tool answered in, if it isn't the persona's."""
    if not zone:
        return None
    names = {e["data"]["id"]: e["data"]["name"] for e in events if e["type"] == "tool.call"}
    for e in events:
        if e["type"] == "tool.result" and names.get(e["data"].get("id"), "").startswith("calendar_"):
            m = re.search(r'"timeZone":\s*"([^"]+)"', str(e["data"].get("output", "")))
            if m and m.group(1) != zone:
                return m.group(1)
    return None


class Server:
    """One cedar process, and the time zone its calendar tools are (or will be) fixed to."""

    def __init__(self, spec: dict):
        self.url = spec["url"]
        self.key_env = spec.get("key_env", "CEDAR_BENCH_KEY")
        self.admin_env = spec.get("admin_key_env", "CEDAR_BENCH_ADMIN_KEY")
        if self.key_env not in os.environ:
            raise SystemExit(f"{self.key_env} is not set: export the cedar API key for {self.url}")
        self.client = Cedar(spec["url"], os.environ[self.key_env], os.environ.get(self.admin_env))
        self.zone: str | None = spec.get("timezone")
        self.features: set[str] = set()  # the task `needs` this server has (see prepare_media)


SPEECH_MODES = ("local", "fixtures")


def check_speech(speech: str) -> None:
    if speech not in SPEECH_MODES:
        raise SystemExit(f"speech must be one of {', '.join(SPEECH_MODES)}, not {speech!r}")


def prepare_media(servers: list[Server], needs: set[str], fixtures_url: str,
                  speech: str = "local") -> None:
    """Turn on what the tasks need, on every server, and note on each what it has. Image
    generation goes to the fixture server's image provider. Speech to text goes to the fixture
    server's speech provider with `speech="fixtures"`; locally it downloads its model (once:
    servers sharing a VOICE_DIR find it there), so the servers are done one at a time."""
    check_speech(speech)
    if not needs:
        return
    base = fixtures_url
    try:
        base = _fixtures(fixtures_url, "/_admin/health").get("base") or base
    except OSError:
        pass
    from .audio import SPEECH_MODEL
    from .fixtures import IMAGE_MODEL
    for server in servers:
        c = server.client
        if "image_generation" in needs:
            try:
                c.set_images({"mode": "remote", "base_url": base.rstrip("/") + "/images/v1",
                              "model": IMAGE_MODEL, "api_key": ""})
                server.features.add("image_generation")
                print(f"{server.url}: pictures are made by the fixture server", flush=True)
            except CedarError as e:
                _media_refused(server, "image generation", e)
        if needs & {"transcription", "transcription_log"}:
            try:
                if speech == "fixtures":
                    status = c.set_speech({"mode": "remote", "base_url": base.rstrip("/") + "/speech/v1",
                                           "model": SPEECH_MODEL, "api_key": ""})
                else:
                    status = c.set_speech({"enabled": True})
                status = _wait_for_speech(server, status)
                if status.get("state") == "ready" and status.get("tool", True):
                    server.features.add("transcription")
                    if speech == "fixtures":
                        server.features.add("transcription_log")
                    print(f"{server.url}: speech to text is ready"
                          f"{', written down by the fixture server' if speech == 'fixtures' else ''}", flush=True)
                else:
                    print(f"{server.url}: speech to text is {status.get('state')}"
                          f"{' (TRANSCRIPTION=off)' if not status.get('tool', True) else ''}: "
                          f"{status.get('error') or 'its tasks are skipped there'}", flush=True)
            except CedarError as e:
                _media_refused(server, "speech to text", e)


def _media_refused(server: Server, what: str, e: CedarError) -> None:
    if e.status in (401, 403):
        raise SystemExit(f"{server.url} refused to turn on {what} ({e.status}): the runner needs "
                         f"an admin key (${server.admin_env}, or ${server.key_env} in CEDAR_ADMIN_KEYS)")
    try:
        why = json.loads(e.body)["error"]["message"]
    except (ValueError, KeyError, TypeError):
        why = e.body[:300]
    print(f"{server.url}: can't turn on {what} ({e.status}): {why}; its tasks are skipped there",
          flush=True)


def _wait_for_speech(server: Server, status: dict) -> dict:
    deadline = time.monotonic() + float(os.environ.get("CEDAR_BENCH_SPEECH_TIMEOUT", SPEECH_TIMEOUT))
    shown = 0.0
    while status.get("state") == "installing":
        if time.monotonic() > deadline:
            return {**status, "state": "failed", "error": "the speech model's download took too long"}
        if time.monotonic() - shown > 15:
            got, total = status.get("got", 0), status.get("total") or status.get("download_bytes") or 0
            print(f"{server.url}: speech to text downloading, {got / 1e6:.0f} of {total / 1e6:.0f} MB "
                  f"({status.get('step') or 'starting'})", flush=True)
            shown = time.monotonic()
        time.sleep(2)
        status = server.client.speech()
    return status


def pick(servers: list[Server], zone: str | None) -> Server | None:
    if zone is None:
        return servers[0]
    for s in servers:
        if s.zone == zone:
            return s
    for s in servers:
        if s.zone is None:
            s.zone = zone
            return s
    return None


def persona_zones(personas_dir: Path, tasks: list[Task]) -> dict[str, str]:
    return {t.persona: yaml.safe_load((personas_dir / t.persona / "persona.yaml").read_text())["timezone"]
            for t in tasks if t.persona}


def load_config(path: Path) -> dict:
    cfg = yaml.safe_load(path.read_text())
    cfg.setdefault("repeats", 1)
    cfg.setdefault("trial_timeout_secs", 900)
    return cfg


ENV_NAME = re.compile(r"[A-Za-z_][A-Za-z0-9_]*")
# What cedar accepts as a registry id (src/integrations.rs); runs name their model by it.
MODEL_ID = re.compile(r"[a-z0-9._-]{1,64}")


def check_model_ids(cfg: dict) -> None:
    for m in cfg["models"]:
        mid = str(m.get("id", ""))
        if MODEL_ID.fullmatch(mid):
            continue
        slug = re.sub(r"-+", "-", re.sub(r"[^a-z0-9._-]", "-", mid.lower().split("/")[-1])).strip("-")[:64]
        raise SystemExit(
            f"model id {mid!r} won't work with cedar: an id uses lowercase letters, digits, '.', "
            f"'_' and '-' (at most 64 characters). The id is only cedar's short name for the model; "
            f"the provider's model name goes in register.model. For example:\n"
            f"  - id: {slug or 'my-model'}\n    register:\n      model: {mid}")


def registrations(cfg: dict) -> list[tuple[str, dict]]:
    """The `PUT /v1/admin/models/{id}` bodies. A model's API key is `api_key` (models.yaml is
    git-ignored, and the `register` block never goes into results) or, to keep it out of the file,
    `api_key_env`: the name of an environment variable holding it. A key that is missing or empty
    is an error, since cedar takes an empty key as "remove the saved key". Error messages never
    show a key."""
    out = []
    for m in cfg["models"]:
        entry = dict(m.get("register") or {})
        if not entry:
            continue
        where = f"model {m['id']} ({entry.get('base_url')})"
        key_env = entry.pop("api_key_env", None)
        if key_env is not None and "api_key" in entry:
            raise SystemExit(f"{where}: set api_key or api_key_env, not both")
        if key_env is not None:
            key_env = str(key_env)
            if not ENV_NAME.fullmatch(key_env):
                # Not a variable name, so it is the key itself: use it as such.
                print(f"{where}: api_key_env holds the key itself, not a variable name; using it "
                      "as the key (`api_key:` is the field for that)", flush=True)
                entry["api_key"] = key_env.strip()
                out.append((m["id"], entry))
                continue
            key = os.environ.get(key_env, "").strip()
            if not key:
                raise SystemExit(f"{where}: ${key_env} is empty or not exported. Run "
                                 f"`export {key_env}=...` in the shell that starts the runner, or "
                                 "put the key in `api_key:` in models.yaml.")
            entry["api_key"] = key
        elif "api_key" in entry:
            entry["api_key"] = str(entry["api_key"] or "").strip()
            if not entry["api_key"]:
                raise SystemExit(f"{where}: api_key is empty")
        out.append((m["id"], entry))
    return out


def register_models(cedar: Cedar, entries: list[tuple[str, dict]]) -> None:
    for model_id, entry in entries:
        try:
            cedar.register_model(model_id, entry)
        except CedarError as e:
            if e.status in (401, 403):
                raise
            # cedar checks a model server by listing its models first; this is that server's answer.
            try:
                why = json.loads(e.body)["error"]["message"]
            except (ValueError, KeyError, TypeError):
                why = e.body[:300]
            hint = (" Check the model's API key for that server."
                    if re.search(r"\b40[13]\b", why) else "")
            raise SystemExit(f"model {model_id}: cedar refused to register it ({e.status}): "
                             f"{why}.{hint}") from None
        print(f"registered {model_id} ({entry.get('model')}) on {cedar.base}", flush=True)


def _commit() -> str | None:
    """The checkout's git commit, so a report says which tasks and harness produced it."""
    import subprocess
    try:
        from .paths import bench_dir
        return subprocess.run(["git", "rev-parse", "HEAD"], cwd=bench_dir(),
                              capture_output=True, text=True, timeout=5).stdout.strip() or None
    except (OSError, subprocess.SubprocessError):
        return None


def _key(r: dict) -> tuple:
    return (r["task"], r["task_version"], r["model"], r["reasoning"], r["repeat"])


def sweep(cfg: dict, tasks: list[Task], out_dir: Path, fixtures_dir: Path, personas_dir: Path,
          resume: bool, register: bool, keep_trace: bool, media: bool = True) -> Path:
    speech = cfg.get("speech", "local")
    check_speech(speech)
    check_model_ids(cfg)
    specs = cfg["cedar"] if isinstance(cfg["cedar"], list) else [cfg["cedar"]]
    servers = [Server(s) for s in specs]
    for server in servers:
        try:
            server.client.ready()
        except ConnectionError as e:  # it answered, but isn't ready
            raise SystemExit(f"cedar at {server.url} is up but {e} (a failed sandbox check usually "
                             "means Docker isn't running or the cedar-sandbox image is missing)") from None
        except OSError as e:
            raise SystemExit(f"can't reach cedar at {server.url} ({getattr(e, 'reason', e)}): is it "
                             "running? Start one per `cedar` entry in the config.") from None
    if register:
        entries = registrations(cfg)
        for server in servers:
            try:
                register_models(server.client, entries)
            except CedarError as e:
                if e.status not in (401, 403):
                    raise
                used = server.admin_env if os.environ.get(server.admin_env) else server.key_env
                raise SystemExit(
                    f"{server.url} refused to register models ({e.status}): the key in ${used} "
                    f"{'is not one of its CEDAR_API_KEYS' if e.status == 401 else 'is not in its CEDAR_ADMIN_KEYS'}. "
                    "Start that cedar with the key in both CEDAR_API_KEYS and CEDAR_ADMIN_KEYS, set "
                    f"${server.admin_env} to one of its admin keys, or pass --no-register if the "
                    "models are already registered.") from None
    needs = {n for t in tasks for n in t.needs}
    if media:
        prepare_media(servers, needs, cfg["fixtures_url"], speech)
    else:  # the caller set them up: trust that every server has them
        for server in servers:
            server.features |= needs if speech == "fixtures" else needs - {"transcription_log"}
    zones = persona_zones(personas_dir, tasks)
    # Tasks of one time zone together, so a server without a fixed zone isn't claimed by a stray one.
    tasks = sorted(tasks, key=lambda t: (zones.get(t.persona, ""), t.id))
    out_dir.mkdir(parents=True, exist_ok=True)
    results_path = out_dir / "results.jsonl"
    done = set()
    if resume and results_path.exists():
        done = {_key(json.loads(line)) for line in results_path.read_text().splitlines() if line}
    (out_dir / "meta.json").write_text(json.dumps({
        "bench_version": __version__, "commit": _commit(), "started_at": dt.datetime.now(dt.timezone.utc).isoformat(),
        "cedar_urls": {s.url: s.zone for s in servers}, "tasks": len(tasks), "repeats": cfg["repeats"],
        "speech": speech,
        "models": [{k: v for k, v in m.items() if k != "register"} | {
            "model": (m.get("register") or {}).get("model"),
            "price": (m.get("register") or {}).get("price")} for m in cfg["models"]],
    }, indent=2))

    with results_path.open("a") as out:
        for m in cfg["models"]:
            for reasoning in m.get("reasoning") or [None]:
                for task in tasks:
                    for repeat in range(cfg["repeats"]):
                        meta = {"task": task.id, "task_version": task.version, "model": m["id"],
                                "reasoning": reasoning, "repeat": repeat,
                                "category": task.category, "tags": task.tags, "split": task.split}
                        if _key(meta) in done:
                            continue
                        server = pick(servers, zones.get(task.persona))
                        if server is None:
                            print(f"skip {task.id}: no cedar server for {zones[task.persona]} "
                                  "(add one to the config's cedar list)", flush=True)
                            continue
                        missing = set(task.needs) - server.features
                        if missing:
                            print(f"skip {task.id}: {server.url} has no {', '.join(sorted(missing))}",
                                  flush=True)
                            continue
                        result, trial = run_trial(server.client, cfg["fixtures_url"], fixtures_dir,
                                                  task, m["id"], reasoning, cfg["trial_timeout_secs"])
                        result = meta | result | {"cedar_url": server.url}
                        if keep_trace:
                            result["events"] = trial.events
                        out.write(json.dumps(result, ensure_ascii=False) + "\n")
                        out.flush()
                        mark = "PASS" if result["passed"] else "fail"
                        cost = result["usage"]["cost_usd"]
                        print(f"{mark} {task.id} [{m['id']}/{reasoning or '-'} #{repeat}] "
                              f"score={result['score']:.2f} turns={result['usage']['turns']} "
                              f"cost={'-' if cost is None else f'${cost:.4f}'} "
                              f"{result['error'] or ''}", flush=True)
    return results_path
