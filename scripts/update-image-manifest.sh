#!/usr/bin/env bash
# Pins what Cedar installs to make pictures: downloads the archives of one stable-diffusion.cpp
# release from GitHub, looks up the model's files at their commits on Hugging Face, and writes
# their sizes and SHA-256 hashes to image/assets.txt, which cedar-image compiles in.
#
#   scripts/update-image-manifest.sh master-1202-825c96f
#
# The model stays the one image/assets.txt names (a repository, a commit and a path per file);
# to change it, edit those three there and run this again: sizes and hashes are looked up, not
# trusted. Needs curl and python3.
# Releases: https://github.com/leejet/stable-diffusion.cpp/releases
set -euo pipefail

tag=${1:?usage: update-image-manifest.sh <stable-diffusion.cpp release, like master-1202-825c96f>}
out="$(cd "$(dirname "$0")/.." && pwd)/image/assets.txt"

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

# The archives Cedar installs, one per kind of computer: keep in step with Platform::is_archive
# in image/src/release.rs (a test there checks the manifest). Their names carry the version of
# the system they were built on, so they are looked up in the release.
archives=$(curl -fsSL --retry 3 "https://api.github.com/repos/leejet/stable-diffusion.cpp/releases/tags/$tag" | python3 -c '
import json, re, sys
names = [a["name"] for a in json.load(sys.stdin)["assets"]]
wanted = [r"-bin-Darwin-.*-arm64\.zip$", r"-bin-Linux-.*-x86_64-vulkan\.zip$", r"-bin-win-vulkan-x64\.zip$"]
for pattern in wanted:
    found = [n for n in names if re.search(pattern, n)]
    if len(found) != 1:
        sys.exit(f"the release has {len(found)} archives matching {pattern}")
    print(found[0])')

# Prints "<bytes> <SHA-256>" of a file of a Hugging Face repository at a commit, as the
# repository records them: the model is 6.7 GB, and need not be downloaded to be pinned.
hf_pin() {
  local repo=$1 commit=$2 path=$3 dir
  dir=$(dirname "$path")
  [ "$dir" = . ] && dir=""
  curl -fsSL --retry 3 "https://huggingface.co/api/models/$repo/tree/$commit/$dir" | python3 -c '
import json, sys
path = sys.argv[1]
files = [f for f in json.load(sys.stdin) if f["path"] == path]
if len(files) != 1 or "lfs" not in files[0]:
    sys.exit(f"{path} is not a large file of the repository at that commit")
print(files[0]["lfs"]["size"], files[0]["lfs"]["oid"])' "$path"
}

{
  echo "# Written by scripts/update-image-manifest.sh; do not edit by hand."
  echo "# What Cedar installs to make pictures. The stable-diffusion.cpp release, then a line per"
  echo "# archive of it: address, bytes, SHA-256. Then a line per file of the model: what the program"
  echo "# is told it is, its Hugging Face repository and commit, its path there, bytes, SHA-256."
  echo "runtime $tag"
} > "$tmp/assets.txt"

for name in $archives; do
  echo "Downloading $name" >&2
  url="https://github.com/leejet/stable-diffusion.cpp/releases/download/$tag/$name"
  echo "$url $(pin "$url")" >> "$tmp/assets.txt"
done

while read -r part repo commit path _; do
  echo "Looking up $path of $repo" >&2
  echo "$part $repo $commit $path $(hf_pin "$repo" "$commit" "$path")" >> "$tmp/assets.txt"
done < <(awk '$1 == "diffusion" || $1 == "vae" || $1 == "llm"' "$out")

[ "$(grep -cE '^(diffusion|vae|llm) ' "$tmp/assets.txt")" = 3 ] || { echo "$out does not name the model's three files" >&2; exit 1; }
mv "$tmp/assets.txt" "$out"
echo "Wrote $out" >&2
