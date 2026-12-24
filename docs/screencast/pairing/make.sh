#!/usr/bin/env bash
# Make the pairing film from start to end: the narration texts, the voice clips (ElevenLabs),
# the scene times from the clips, the drawn film, and the film with voice, music and captions.
#
#   ELEVENLABS_API_KEY=... make.sh [voice-id]
#
# The voice is the English one of ../tools/voices.json unless one is named. Clips that are in
# audio/ are kept, and with all six there no key is needed; delete a clip to have it made anew.
# MUSIC=off leaves the music out, MUSIC_DB sets its level (default -12).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
TOOLS=$HERE/../tools
VOICE=${1:-$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))["en"])' "$TOOLS/voices.json")}
MODEL=${ELEVENLABS_MODEL:-eleven_multilingual_v2}
URL=${ELEVENLABS_URL:-https://api.elevenlabs.io}
AUDIO=$HERE/audio; mkdir -p "$AUDIO"

python3 "$HERE/make.py" texts
for f in "$HERE"/narration/[0-9][0-9]-*.txt; do
    clip=$AUDIO/$(basename "$f" .txt).mp3
    [[ -s $clip ]] && continue
    : "${ELEVENLABS_API_KEY:?set ELEVENLABS_API_KEY to your ElevenLabs API key}"
    body=$(python3 -c 'import json, sys; print(json.dumps({"text": open(sys.argv[1]).read().strip(), "model_id": sys.argv[2]}))' "$f" "$MODEL")
    status=$(curl -sS -o "$clip.part" -w '%{http_code}' -X POST "$URL/v1/text-to-speech/$VOICE?output_format=mp3_44100_128" \
        -H "xi-api-key: $ELEVENLABS_API_KEY" -H 'content-type: application/json' -d "$body") || status=000
    [[ $status == 200 && -s $clip.part ]] || { echo "no clip for $(basename "$f") (HTTP $status): $(head -c 300 "$clip.part" 2>/dev/null)" >&2; rm -f "$clip.part"; exit 1; }
    mv "$clip.part" "$clip"; echo "made $(basename "$clip")"
done

python3 "$HERE/make.py" times "$AUDIO"
SILENT=$HERE/cedar-pairing.silent.mp4
node "$HERE/render.js" "$HERE/timeline.json" "$SILENT"

# Each clip starts a moment into its scene; the music goes under it and gives way while it speaks.
len=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$SILENT")
inputs=(); filter=""; mix=""; n=0
while IFS=$'\t' read -r clip ms; do
    n=$((n + 1)); inputs+=(-i "$AUDIO/$clip.mp3"); filter+="[$n:a]adelay=$ms:all=1[a$n];"; mix+="[a$n]"
done < <(python3 -c "
import json
t = json.load(open('$HERE/timeline.json'))
for i, s in enumerate(t['scenes'], 1): print(f\"{i:02d}-{s['id']}\", int((s['start'] + t['lead']) * 1000), sep='\t')")
OUT=$HERE/cedar-pairing.mp4
subs=(-i "$HERE/captions.srt"); tags=(-c:s mov_text -metadata:s:a:0 language=eng -metadata:s:s:0 language=eng -disposition:s:0 default)
if [[ ${MUSIC:-on} == off ]]; then
    ffmpeg -loglevel error -y -i "$SILENT" "${inputs[@]}" "${subs[@]}" \
        -filter_complex "${filter}${mix}amix=inputs=$n:normalize=0,aformat=channel_layouts=stereo,apad=whole_dur=$len[a]" \
        -map 0:v -map "[a]" -map "$((n + 1)):s" "${tags[@]}" -c:v copy -c:a aac -b:a 192k -t "$len" -movflags +faststart "$OUT"
else
    tmp=$(mktemp -d); music=$tmp/music.wav
    if python3 -c 'import numpy' 2>/dev/null; then python3 "$TOOLS/music.py" "$music" "$len"
    else uv run --quiet --script "$TOOLS/music.py" "$music" "$len"; fi
    ffmpeg -loglevel error -y -i "$SILENT" "${inputs[@]}" -i "$music" "${subs[@]}" \
        -filter_complex "${filter}${mix}amix=inputs=$n:normalize=0,aformat=channel_layouts=stereo,apad=whole_dur=$len,asplit[voice][key];\
[$((n + 1)):a]atrim=0:$len,highpass=f=40,volume=${MUSIC_DB:--12}dB[bed];\
[bed][key]sidechaincompress=threshold=0.015:ratio=3:attack=250:release=1500[ducked];\
[voice][ducked]amix=inputs=2:normalize=0,alimiter=limit=0.95[a]" \
        -map 0:v -map "[a]" -map "$((n + 2)):s" "${tags[@]}" -c:v copy -c:a aac -b:a 192k -t "$len" -movflags +faststart "$OUT"
    rm -rf "$tmp"
fi
echo "wrote $OUT"
