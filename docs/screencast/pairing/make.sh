#!/usr/bin/env bash
# Make the pairing film from start to end: the narration texts, the voice clips (ElevenLabs),
# the scene times from the clips, the drawn film, and the film with voice, music and captions.
#
#   ELEVENLABS_API_KEY=... make.sh [en|de|fr|es|all] [voice-id]
#
# Without a language it makes the English film, cedar-pairing.mp4; with de, fr or es that
# language's, cedar-pairing.<lang>.mp4; with all, the four of them. The voice is the language's in
# ../tools/voices.json unless one is named. A clip in audio/ (audio-<lang>/) whose text has not
# changed is kept, and with all six there no key is needed.
# ELEVENLABS_SPEED is how fast the voice speaks (0.7 to 1.2). The German, French and Spanish
# voices take their time, so they are sped up a little to keep the film short.
# MUSIC=off leaves the music out, MUSIC_DB sets its level (default -12).
set -euo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
TOOLS=$HERE/../tools
LANG_=${1:-en}
if [[ $LANG_ == all ]]; then for l in en de fr es; do "$0" "$l"; done; exit; fi
case $LANG_ in en) DOT=""; DASH=""; CODE=eng; SPEED=1 ;; de) CODE=deu; SPEED=1.1 ;; fr) CODE=fra; SPEED=1.1 ;; es) CODE=spa; SPEED=1.2 ;;
    *) echo "unknown language '$LANG_'; usage: make.sh [en|de|fr|es|all] [voice-id]" >&2; exit 1 ;; esac
[[ $LANG_ == en ]] || { DOT=.$LANG_; DASH=-$LANG_; }
VOICE=${2:-$(python3 -c 'import json, sys; print(json.load(open(sys.argv[1]))[sys.argv[2]])' "$TOOLS/voices.json" "$LANG_")}
SPEED=${ELEVENLABS_SPEED:-$SPEED}
MODEL=${ELEVENLABS_MODEL:-eleven_multilingual_v2}
URL=${ELEVENLABS_URL:-https://api.elevenlabs.io}
AUDIO=$HERE/audio$DASH; mkdir -p "$AUDIO"
TEXTS=$HERE/narration; [[ $LANG_ == en ]] || TEXTS=$TEXTS/$LANG_

python3 "$HERE/make.py" texts "$LANG_"
for f in "$TEXTS"/[0-9][0-9]-*.txt; do
    clip=$AUDIO/$(basename "$f" .txt).mp3
    # the text and speed a clip was made from are kept beside it, so a change gets a new clip
    made="$(cat "$f") [speed $SPEED]"
    [[ -s $clip && $(cat "${clip%.mp3}.txt" 2>/dev/null) == "$made" ]] && continue
    : "${ELEVENLABS_API_KEY:?set ELEVENLABS_API_KEY to your ElevenLabs API key}"
    body=$(python3 -c 'import json, sys; print(json.dumps({"text": open(sys.argv[1]).read().strip(), "model_id": sys.argv[2], "voice_settings": {"speed": float(sys.argv[3])}}))' "$f" "$MODEL" "$SPEED")
    status=$(curl -sS -o "$clip.part" -w '%{http_code}' -X POST "$URL/v1/text-to-speech/$VOICE?output_format=mp3_44100_128" \
        -H "xi-api-key: $ELEVENLABS_API_KEY" -H 'content-type: application/json' -d "$body") || status=000
    [[ $status == 200 && -s $clip.part ]] || { echo "no clip for $(basename "$f") (HTTP $status): $(head -c 300 "$clip.part" 2>/dev/null)" >&2; rm -f "$clip.part"; exit 1; }
    mv "$clip.part" "$clip"; printf '%s\n' "$made" > "${clip%.mp3}.txt"; echo "made $LANG_ $(basename "$clip")"
done

python3 "$HERE/make.py" times "$AUDIO" "$LANG_"
TIMELINE=$HERE/timeline$DOT.json
SILENT=$HERE/cedar-pairing$DOT.silent.mp4
node "$HERE/render.js" "$LANG_" "$TIMELINE" "$SILENT"

# Each clip starts a moment into its scene; the music goes under it and gives way while it speaks.
len=$(ffprobe -v error -show_entries format=duration -of csv=p=0 "$SILENT")
inputs=(); filter=""; mix=""; n=0
while IFS=$'\t' read -r clip ms; do
    n=$((n + 1)); inputs+=(-i "$AUDIO/$clip.mp3"); filter+="[$n:a]adelay=$ms:all=1[a$n];"; mix+="[a$n]"
done < <(python3 -c "
import json
t = json.load(open('$TIMELINE'))
for i, s in enumerate(t['scenes'], 1): print(f\"{i:02d}-{s['id']}\", int((s['start'] + t['lead']) * 1000), sep='\t')")
OUT=$HERE/cedar-pairing$DOT.mp4
subs=(-i "$HERE/captions$DOT.srt"); tags=(-c:s mov_text -metadata:s:a:0 "language=$CODE" -metadata:s:s:0 "language=$CODE" -disposition:s:0 default)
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
