#!/usr/bin/env bash
# Pins what Cedar installs for voice input: downloads the sherpa-onnx wheels of one release from
# PyPI and the files of the Parakeet model at one commit from Hugging Face, and writes their
# sizes and SHA-256 hashes to voice/assets.txt, which cedar-voice compiles in.
#
#   scripts/update-voice-manifest.sh 2.0.3
#   scripts/update-voice-manifest.sh 2.0.3 <model commit>
#
# Without a commit, the model stays at the one voice/assets.txt has. Needs curl and python3.
# Releases: https://pypi.org/project/sherpa-onnx-bin/#history
# Commits:  https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8/commits/main
set -euo pipefail

version=${1:?usage: update-voice-manifest.sh <sherpa-onnx release, like 2.0.3> [model commit]}
out="$(cd "$(dirname "$0")/.." && pwd)/voice/assets.txt"
repo=csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8
commit=${2:-$(awk '$1 == "model" { print $3 }' "$out")}
[ -n "$commit" ] || { echo "no model commit given, and none in $out" >&2; exit 1; }

# Keep both lists in step with voice/src/release.rs (a test there checks the manifest).
platforms=(
  macosx_11_0_arm64
  macosx_10_15_x86_64
  manylinux2014_x86_64
  manylinux2014_aarch64
  win_amd64
)
files=(encoder.int8.onnx decoder.int8.onnx joiner.int8.onnx tokens.txt)

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# Prints "<bytes> <SHA-256>" of the file at an address.
pin() {
  curl -fsSL --retry 3 -o "$tmp/file" "$1"
  local size hash
  size=$(wc -c < "$tmp/file" | tr -d ' ')
  if command -v sha256sum > /dev/null; then
    hash=$(sha256sum "$tmp/file" | cut -d' ' -f1)
  else
    hash=$(shasum -a 256 "$tmp/file" | cut -d' ' -f1)
  fi
  echo "$size $hash"
}

# The address PyPI serves a wheel from: it has a hash of the file in it, so it is looked up.
wheel_url() {
  curl -fsSL --retry 3 "https://pypi.org/pypi/$1/$version/json" | python3 -c '
import json, sys
name = sys.argv[1]
urls = [f["url"] for f in json.load(sys.stdin)["urls"] if f["filename"] == name]
if len(urls) != 1:
    sys.exit(f"PyPI has no {name}")
print(urls[0])' "$2"
}

{
  echo "# Written by scripts/update-voice-manifest.sh; do not edit by hand."
  echo "# What Cedar installs for voice input. The sherpa-onnx release, then a line per wheel of it:"
  echo "# address, bytes, SHA-256. Then the model's Hugging Face repository and commit, and a line per"
  echo "# file of it: name, bytes, SHA-256."
  echo "runtime $version"
} > "$tmp/assets.txt"

for platform in "${platforms[@]}"; do
  for package in sherpa-onnx-bin sherpa-onnx-core; do
    name="${package//-/_}-$version-py3-none-$platform.whl"
    echo "Downloading $name" >&2
    url=$(wheel_url "$package" "$name")
    echo "$url $(pin "$url")" >> "$tmp/assets.txt"
  done
done

echo "model $repo $commit" >> "$tmp/assets.txt"
for name in "${files[@]}"; do
  echo "Downloading $name" >&2
  echo "$name $(pin "https://huggingface.co/$repo/resolve/$commit/$name")" >> "$tmp/assets.txt"
done

mv "$tmp/assets.txt" "$out"
echo "Wrote $out" >&2
