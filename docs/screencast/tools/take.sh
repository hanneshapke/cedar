#!/usr/bin/env bash
# One take: fresh stack, record, encode.
#
#   take.sh <take-dir> [lang] [audio-dir]
#
# lang is en (default), de, fr or es. With audio-dir (the clips voice.sh made for that language)
# each scene is as long as its clip. Writes <take-dir>/cedar-intro.mp4 and <take-dir>/rec/timeline.json.
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd); TAKE=${1:?take dir}; LANG_=${2:-en}; AUDIO=${3:-}
# One take at a time: every take uses the same ports (8000, 8080, 3000), and start.sh stops the
# model and cedar of any take already running, so a second one would break the first.
LOCK=${TMPDIR:-/tmp}/cedar-take.lock
if ! mkdir "$LOCK" 2>/dev/null; then
    echo "another take is running (pid $(cat "$LOCK/pid" 2>/dev/null || echo '?')); wait for it, or remove $LOCK if it isn't" >&2
    exit 1
fi
echo $$ > "$LOCK/pid"
trap 'rm -rf "$LOCK"' EXIT
# Playwright drives the browser: from tools/node_modules (npm install here) or a global install
( cd "$HERE" && node -e "require('playwright')" 2>/dev/null ) || {
    echo "Playwright is missing: cd $HERE && npm install && npx playwright install chromium" >&2; exit 1; }
CEDAR_DEMO_LANG=$LANG_ "$HERE/start.sh" "$TAKE/state" >/dev/null
node "$HERE/record.js" "$TAKE/rec" "$LANG_" $AUDIO
python3 "$HERE/encode.py" "$TAKE/rec" "$TAKE/cedar-intro.mp4"
ffprobe -v error -show_entries format=duration,size -of default=nw=1 "$TAKE/cedar-intro.mp4"
