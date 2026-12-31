#!/usr/bin/env bash
# Sets the voice bridge up on a Raspberry Pi with a Whisplay HAT whose driver is installed
# (pi/README.md). Run it as your own user, from anywhere; it asks for sudo where it needs it, and
# running it again is safe: it keeps the settings that are there.
#
#   pi/install.sh           ask for the connection link, test everything, start at boot
#   pi/install.sh --link    ask for the connection link again
#   pi/install.sh --wake-word   also install what listens for "Hey Cedar", and turn it on
set -euo pipefail

DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
CONFIG="$HOME/.config/cedar-pi.env"
WHISPLAY_DIR=${WHISPLAY_DIR:-$HOME/Whisplay}

die() { echo "error: $*" >&2; exit 1; }

(( EUID != 0 )) || die "run this as your own user, not with sudo"
[[ $DIR != *[[:space:]]* ]] || die "$DIR has a space in it; move the checkout"
[[ -d $WHISPLAY_DIR/runtime ]] ||
    die "no Whisplay driver at $WHISPLAY_DIR; install it first (pi/README.md), or set WHISPLAY_DIR"

echo "==> Installing packages"
sudo apt-get install -y python3-pil python3-spidev python3-libgpiod alsa-utils
# For photos, if a camera is connected. Raspberry Pi OS usually has it already.
command -v rpicam-vid > /dev/null || command -v libcamera-vid > /dev/null || sudo apt-get install -y rpicam-apps-lite ||
    echo "The camera program could not be installed; everything but photos works without it."

if [[ ! -f $CONFIG || ${1:-} == --link ]]; then
    echo
    echo "Paste the connection link from the web chat: Settings -> Phone -> Copy connection link."
    echo "Without one, type the chat's address (https://... or http://<ip>:3000)."
    read -r -p "Link or address: " link
    # On stdin, so that the token is in no process list.
    parsed=$(cd "$DIR" && python3 -m cedar_pi link <<<"$link") || exit 1
    { read -r url; read -r token || true; } <<<"$parsed"
    if [[ -z $token ]]; then
        read -r -s -p "Access token (empty if the chat has none): " token
        echo
    fi
    mkdir -p "$(dirname "$CONFIG")"
    others=$(grep -vE '^(CEDAR_CHAT_URL|CEDAR_CHAT_TOKEN|WHISPLAY_DIR)=' "$CONFIG" 2>/dev/null || true)
    ( umask 077
      printf '%s\n' "CEDAR_CHAT_URL=$url" "CEDAR_CHAT_TOKEN=$token" "WHISPLAY_DIR=$WHISPLAY_DIR" ${others:+"$others"} >"$CONFIG.new" )
    mv "$CONFIG.new" "$CONFIG"
    echo "Saved to $CONFIG"
fi

if [[ ${1:-} == --wake-word ]]; then
    echo "==> Installing the wake word (about 60 MB)"
    share=${CEDAR_WAKE_DIR:-$HOME/.local/share/cedar-pi}
    model=sherpa-onnx-kws-zipformer-gigaspeech-3.3M-2024-01-01
    mkdir -p "$share/kws" "$share/lib"
    python3 -m pip --version > /dev/null 2>&1 || sudo apt-get install -y python3-pip
    # Into a folder of the bridge's own, not among the system's packages.
    python3 -m pip install --quiet --upgrade --only-binary=:all: --target "$share/lib" sherpa-onnx==2.0.4 sentencepiece ||
        die "the wake word's program could not be installed"
    archive=$(mktemp)
    curl -fL --retry 3 -o "$archive" "https://github.com/k2-fsa/sherpa-onnx/releases/download/kws-models/$model.tar.bz2" ||
        die "the wake word's model could not be downloaded"
    echo "f170013b4716e41b62b9bfd809687c207cef798ef9bc6534d524e17af9b6561a  $archive" | sha256sum --check --quiet ||
        die "the wake word's model is not the file that was expected"
    tar -xjf "$archive" -C "$share/kws" --strip-components=1 --wildcards "$model/*.int8.onnx" "$model/tokens.txt" "$model/bpe.model"
    rm -f "$archive"
    grep -q '^CEDAR_WAKE_WORD=' "$CONFIG" || echo "CEDAR_WAKE_WORD=hey cedar" >> "$CONFIG"
fi

# As the Whisplay's own test sets them; `alsamixer -c whisplaysound` changes them later.
for control in speaker mic; do
    amixer -q -c whisplaysound cset "name=$control" 80 >/dev/null 2>&1 || echo "(could not set the volume of the $control)"
done

echo "==> Testing"
(cd "$DIR" && python3 -m cedar_pi check) ||
    die "fix what failed above, then run this again (--link to enter the connection anew)"

if systemctl is-active --quiet whisplay-daemon.service; then
    echo "==> Adding Cedar to the Whisplay daemon's home screen, started at boot"
    # Two programs can't own the screen: the daemon starts the bridge, not systemd.
    sudo systemctl disable --now cedar-pi.service 2>/dev/null || true
    python3 - "$DIR" <<'PY'
import json, pathlib, sys
home = pathlib.Path.home() / ".whisplay-daemon"
(home / "app").mkdir(parents=True, exist_ok=True)
(home / "app" / "cedar.json").write_text(json.dumps({
    "app_id": "cedar", "display_name": "Cedar", "icon": "C", "launch_command": "python3 -m cedar_pi",
    "cwd": sys.argv[1], "exit_gesture": "quad_click", "priority": 30, "use_daemon_default_log": True,
}, indent=2) + "\n")
settings = home / "settings.json"
values = json.loads(settings.read_text()) if settings.exists() else {}
if not values.get("autostart_app_id"):
    values["autostart_app_id"] = "cedar"
    settings.write_text(json.dumps(values, indent=2) + "\n")
PY
    sudo systemctl restart whisplay-daemon.service
else
    echo "==> Installing the service, started at boot"
    sed -e "s|@USER@|$USER|" -e "s|@DIR@|$DIR|" "$DIR/cedar-pi.service" |
        sudo tee /etc/systemd/system/cedar-pi.service >/dev/null
    sudo systemctl daemon-reload
    sudo systemctl enable cedar-pi.service
    sudo systemctl restart cedar-pi.service
fi
echo "Done. Hold the Whisplay's button and talk."
