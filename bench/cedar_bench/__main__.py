"""cedar-bench's command line. `python -m cedar_bench <command> --help` for each.

    serve      start the fixture server
    env        print the cedar settings that point its tools at the fixture server
    validate   check every task file
    persona    create a persona, or show one expanded
    run        run tasks against cedar and grade them
    report     write report.pdf and report.md for a results.jsonl
    bundle     write the dataset release (tasks, personas, fixtures, manifest)
    audio-index  write fixtures/audio/index.json, after a recording or its script changed
"""

from __future__ import annotations

import argparse
import datetime as dt
import fnmatch
import hashlib
import json
import re
import shutil
import sys
from pathlib import Path

import yaml

from . import CANARY, __version__, audio, fixtures, personas, report, runner, schema, timeutil
from .paths import bench_dir, repo_dir


def _tasks(args) -> list[schema.Task]:
    dirs = [Path(d) for d in args.tasks] if args.tasks else [bench_dir() / "tasks"]
    tasks = schema.load_tasks(dirs, bench_dir() / "personas")
    if getattr(args, "filter", None):
        tasks = [t for t in tasks if any(fnmatch.fnmatchcase(t.id, f) for f in args.filter)]
    if getattr(args, "split", None):
        tasks = [t for t in tasks if t.split == args.split]
    return tasks


def cmd_serve(args):
    record = dict(r.split("=", 1) for r in args.record)
    fixtures.serve(bench_dir() / "fixtures", bench_dir() / "personas", args.host, args.port,
                   args.public_url, record)


def cmd_env(args):
    for k, v in fixtures.cedar_env(args.fixtures_url).items():
        print(f"{k}={v}" if args.dotenv else f"export {k}={v}")


def cmd_validate(args):
    try:
        tasks = _tasks(args)
    except schema.TaskError as e:
        print(e, file=sys.stderr)
        sys.exit(1)
    anchor = dt.date.today()
    for p in sorted({t.persona for t in tasks if t.persona}):
        personas.load(personas.find(bench_dir() / "personas", p), anchor)
    if not tasks:
        print("no tasks found", file=sys.stderr)
        sys.exit(1)
    by_cat: dict[str, int] = {}
    for t in tasks:
        by_cat[t.category] = by_cat.get(t.category, 0) + 1
    print(f"{len(tasks)} tasks OK: " + ", ".join(f"{c} {n}" for c, n in sorted(by_cat.items())))


def cmd_persona(args):
    if args.action == "new":
        path = personas.write_new(bench_dir() / "personas", args.id, args.name, args.seed, args.timezone)
        print(f"wrote {path}")
        return
    p = personas.load(personas.find(bench_dir() / "personas", args.id), timeutil.parse_anchor(args.anchor))
    print(json.dumps(personas.summary(p), indent=2))
    for m in p.messages[-args.limit:]:
        print(f"  mail  {m.date:%a %Y-%m-%d %H:%M}  {m.sender:45.45}  {m.subject}  {m.labels}")
    for e in p.events[:args.limit]:
        print(f"  event {e.start}  {e.summary}")


def cmd_run(args):
    config = Path(args.config) if args.config else bench_dir() / "models.yaml"
    if not config.exists():
        sys.exit(f"no run config at {config}: copy models.example.yaml there and edit it")
    cfg = runner.load_config(config)
    if args.repeats:
        cfg["repeats"] = args.repeats
    if args.fixtures_url:
        cfg["fixtures_url"] = args.fixtures_url
    if args.speech:
        cfg["speech"] = args.speech
    tasks = _tasks(args)
    if not tasks:
        sys.exit("no tasks match")
    out = Path(args.out) if args.out else bench_dir() / "results" / dt.datetime.now().strftime("%Y%m%d-%H%M%S")
    path = runner.sweep(cfg, tasks, out, bench_dir() / "fixtures", bench_dir() / "personas", args.resume,
                        not args.no_register, args.keep_trace, not args.no_media_setup)
    _write_reports(path, out)


def _write_reports(results: Path, out: Path) -> None:
    trials = report.load(results)
    if not trials:
        print(f"no trials in {results}: nothing to report")
        return
    a = report.analyze(trials, report.load_meta(results))
    print()
    for line in report.headline_lines(a):
        print(line)
    written = report.write_reports(results, out)
    print(f"\nreport: {written['pdf']}\n        {written['markdown']}")


def cmd_report(args):
    results = Path(args.results)
    _write_reports(results, Path(args.out) if args.out else results.parent)


def _sha(path: Path) -> str:
    return hashlib.sha256(path.read_bytes()).hexdigest()


def cmd_audio_index(args):
    if not shutil.which("ffmpeg"):
        sys.exit("audio-index needs ffmpeg, to decode the recordings as cedar does")
    path = audio.write_index(bench_dir() / "fixtures" / "audio")
    print(f"wrote {path}")


def cmd_bundle(args):
    """The release: tasks as JSONL plus the personas and fixtures they need, and a manifest that
    pins the cedar version they were checked against (tool changes can shift scores)."""
    tasks = _tasks(args)
    if not args.include_heldout:
        tasks = [t for t in tasks if t.split == "public"]
    out = Path(args.out) if args.out else bench_dir() / "dist" / f"cedar-bench-{__version__}"
    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    with (out / "tasks.jsonl").open("w") as f:
        for t in tasks:
            f.write(json.dumps(t.raw, ensure_ascii=False) + "\n")
    used = sorted({t.persona for t in tasks if t.persona})
    for p in used:
        shutil.copytree(bench_dir() / "personas" / p, out / "personas" / p)
    shutil.copytree(bench_dir() / "fixtures", out / "fixtures")
    cargo = (repo_dir() / "Cargo.toml").read_text() if (repo_dir() / "Cargo.toml").exists() else ""
    m = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.M)
    manifest = {
        "name": "cedar-bench", "bench_version": __version__, "canary": CANARY,
        "cedar_version": m.group(1) if m else None,
        "created_at": dt.datetime.now(dt.timezone.utc).isoformat(),
        "tasks": len(tasks), "personas": used,
        "categories": sorted({t.category for t in tasks}),
        "files": {str(p.relative_to(out)): _sha(p) for p in sorted(out.rglob("*")) if p.is_file()},
    }
    (out / "manifest.json").write_text(json.dumps(manifest, indent=2))
    print(f"bundled {len(tasks)} tasks, {len(used)} personas into {out}")


def main(argv=None):
    ap = argparse.ArgumentParser(prog="cedar_bench", description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--version", action="version", version=__version__)
    sub = ap.add_subparsers(dest="cmd", required=True)

    def with_tasks(p):
        p.add_argument("--tasks", nargs="*", help="task directories (default bench/tasks)")
        p.add_argument("--filter", nargs="*", help="task id globs, e.g. 'email_calendar/*'")
        p.add_argument("--split", choices=sorted(schema.SPLITS))

    p = sub.add_parser("serve", help="start the fixture server")
    p.add_argument("--host", default="127.0.0.1")
    p.add_argument("--port", type=int, default=8765)
    p.add_argument("--public-url", help="the address cedar reaches this server at, if not host:port")
    p.add_argument("--record", nargs="*", default=[], metavar="SERVICE=URL",
                   help="forward unrecorded /replay/SERVICE requests to URL and save the answers")
    p.set_defaults(fn=cmd_serve)

    p = sub.add_parser("env", help="print cedar's settings for the fixture server")
    p.add_argument("--fixtures-url", default="http://127.0.0.1:8765")
    p.add_argument("--dotenv", action="store_true", help="KEY=value lines, for a .env file")
    p.set_defaults(fn=cmd_env)

    p = sub.add_parser("validate", help="check every task file")
    with_tasks(p)
    p.set_defaults(fn=cmd_validate)

    p = sub.add_parser("persona", help="create or show a persona")
    p.add_argument("action", choices=["new", "show"])
    p.add_argument("--id", required=True)
    p.add_argument("--name", default="Alex Doe")
    p.add_argument("--seed", type=int, default=1)
    p.add_argument("--timezone", default="America/Los_Angeles")
    p.add_argument("--anchor")
    p.add_argument("--limit", type=int, default=15)
    p.set_defaults(fn=cmd_persona)

    p = sub.add_parser("run", help="run tasks against cedar and grade them")
    p.add_argument("--config", help="the run config (default bench/models.yaml)")
    p.add_argument("--out", help="results directory (default bench/results/<timestamp>)")
    p.add_argument("--repeats", type=int)
    p.add_argument("--fixtures-url")
    p.add_argument("--resume", action="store_true", help="skip trials already in --out")
    p.add_argument("--no-register", action="store_true", help="don't PUT the models first")
    p.add_argument("--keep-trace", action="store_true", help="store every event with each trial")
    p.add_argument("--no-media-setup", action="store_true",
                   help="don't turn on the speech and image features tasks need (they already are)")
    p.add_argument("--speech", choices=runner.SPEECH_MODES,
                   help="where recordings are written down: cedar's own model, or the fixture "
                        "server's speech provider (default: the config's `speech`, else local)")
    with_tasks(p)
    p.set_defaults(fn=cmd_run)

    p = sub.add_parser("report", help="write report.pdf and report.md for a results.jsonl")
    p.add_argument("results")
    p.add_argument("--out", help="folder for the reports (default: next to results.jsonl)")
    p.set_defaults(fn=cmd_report)

    p = sub.add_parser("bundle", help="write the dataset release")
    p.add_argument("--out", help=f"default bench/dist/cedar-bench-{__version__}")
    p.add_argument("--include-heldout", action="store_true")
    with_tasks(p)
    p.set_defaults(fn=cmd_bundle)

    p = sub.add_parser("audio-index", help="index the recordings for the fixture speech provider")
    p.set_defaults(fn=cmd_audio_index)

    args = ap.parse_args(argv)
    args.fn(args)


if __name__ == "__main__":
    main()
