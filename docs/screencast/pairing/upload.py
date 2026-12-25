#!/usr/bin/env python3
"""Put the pairing films on YouTube, each with its captions, title and description.

    upload.py [en de fr es] [options]           every language when none is named

      --privacy WHO        private, unlisted or public. A new video is private unless this says
                           otherwise; without it, a video that is up keeps what it has
      --new-video          upload a film that changed as a new video (YouTube can't replace a film)
      --yes                don't ask before uploading to the channel
      --dry-run            show what would be done, and the titles and descriptions

It uploads the films that are here (make.sh makes them) and makes nothing itself. Run it again
after a failure or a change: no film is uploaded twice, and the texts, the captions and who can
see a video are brought up to date. What is up is noted in upload-state.json, which is not in the
repository: keep it. At the end it lists each video's address.

To be shown in the apps a video has to be unlisted or public. The titles and descriptions are in
youtube.json. Signing in works as for the intro film (../README.md, "All languages at once"): an
OAuth client of the type "Desktop app", saved as ~/.config/cedar-screencast/client_secret.json or
named in YOUTUBE_CLIENT_SECRETS. YouTube keeps videos from a project it has not audited private,
whatever --privacy says.
"""
import argparse, hashlib, json, os, re, sys, urllib.error

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.join(os.path.dirname(HERE), "tools"))
import youtube
from youtube import Problem

STATE = os.path.join(HERE, "upload-state.json")
LANGS = ["en", "de", "fr", "es"]


def path(name, lang, ext):
    return os.path.join(HERE, f"{name}{'' if lang == 'en' else '.' + lang}.{ext}")


def digest(file):
    return hashlib.sha256(open(file, "rb").read()).hexdigest()[:16]


def video_text(lang):
    """The title, description and tags of the film in `lang`."""
    t = json.load(open(os.path.join(HERE, "youtube.json"), encoding="utf-8"))[lang]
    description = "\n\n".join([
        t["intro"], "\n".join([t["you_heading"]] + [f"• {p}" for p in t["you"]]),
        "\n".join([t["cedar_heading"]] + [f"• {p}" for p in t["cedar"]]), *t["closing"], " ".join(f"#{x}" for x in t["tags"])])
    for what, text, most in (("title", t["title"], 100), ("description", description, 5000)):
        if len(text.encode()) > most or re.search("[<>]", text):
            raise Problem(f"youtube.json: the {lang} {what} is {len(text.encode())} bytes (at most {most}) and may not have < or >")
    return {"title": t["title"], "description": description, "tags": t["tags"], "language": t["language"], "name": t["heading"]}


def save(state):
    with open(STATE + ".part", "w") as f:
        json.dump(state, f, indent=2, sort_keys=True)
    os.replace(STATE + ".part", STATE)


def upload(yt, state, lang, o):
    mine, film, srt, text = state.setdefault(lang, {}), path("cedar-pairing", lang, "mp4"), path("captions", lang, "srt"), video_text(lang)
    sent, captions, up = digest(film), digest(srt), mine.get("youtube")
    gone = bool(up) and yt.video(up["id"]) is None
    if up and not o.new_video:
        if gone:
            raise Problem(f"{lang}: the video {up['id']} is no longer on this channel; upload it again with --new-video")
        if up["film"] != sent:
            raise Problem(f"{lang}: the film changed since it was uploaded as https://youtu.be/{up['id']}, and YouTube can't replace "
                          "a film. Upload it as a new video with --new-video")
    if not up or (o.new_video and (gone or up["film"] != sent)):
        print(f"[{lang}] uploading \"{text['title']}\"", flush=True)
        video = yt.upload(film, text, lambda part: print(f"\r    {part:4.0%}", end="", flush=True))
        print("\r    100%")
        if up:
            mine.setdefault("earlier", []).append(up["id"])
        up = mine["youtube"] = {"id": video, "film": sent}
        save(state)                        # at once, so a later failure can't lead to a second upload
    if up.get("captions") != captions:
        print(f"[{lang}] captions", flush=True)
        yt.add_captions(up["id"], srt, text, replace="captions" in up)
        up["captions"] = captions
        save(state)
    return up["id"], yt.set_text(up["id"], text, o.privacy)     # only now does anyone else see it


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter, usage=argparse.SUPPRESS, add_help=False)
    p.add_argument("langs", nargs="*", metavar="lang", help=argparse.SUPPRESS)
    p.add_argument("--privacy", choices=["private", "unlisted", "public"], help=argparse.SUPPRESS)
    for flag in ("--new-video", "--yes", "--dry-run", "--help"):
        p.add_argument(flag, action="store_true", help=argparse.SUPPRESS)
    o = p.parse_args()
    if o.help:
        print(__doc__.strip())
        return
    if unknown := [x for x in o.langs if x not in LANGS]:
        p.error(f"unknown language {unknown[0]}: choose from {', '.join(LANGS)}")
    langs = [x for x in LANGS if x in o.langs] or LANGS
    state = json.load(open(STATE)) if os.path.exists(STATE) else {}
    missing = [f for lang in langs for f in (path("cedar-pairing", lang, "mp4"), path("captions", lang, "srt")) if not os.path.exists(f)]
    if missing:
        raise Problem("nothing was uploaded; make.sh makes what is missing:\n  - " + "\n  - ".join(os.path.relpath(f) for f in missing))
    texts = {lang: video_text(lang) for lang in langs}

    if o.dry_run:
        for lang in langs:
            up = state.get(lang, {}).get("youtube")
            step = f"already up: https://youtu.be/{up['id']}" if up else f"upload as {o.privacy or 'private'}"
            print(f"=== {lang}: {step}\n\n{texts[lang]['title']}\n\n{texts[lang]['description']}\n")
        return

    yt = youtube.YouTube()
    yt.sign_in()
    print(f"YouTube channel: {yt.channel()}")
    if not o.yes and input(f"Upload {', '.join(langs)} there, {o.privacy or 'private if new'}? [y/N] ").strip().lower() not in ("y", "yes"):
        raise Problem("stopped; nothing was uploaded")
    done = [(lang, *upload(yt, state, lang, o)) for lang in langs]
    print()
    for lang, video, who in done:
        print(f"{lang}  https://youtu.be/{video}  {who}")
    if any(who == "private" for _, _, who in done):
        print("\nA private video can't be shown in the apps: run this again with --privacy unlisted (or public).")


if __name__ == "__main__":
    try:
        main()
    except Problem as e:
        sys.exit(f"upload.py: {e}")
    except (urllib.error.URLError, OSError) as e:
        sys.exit(f"upload.py: {e}")
    except KeyboardInterrupt:
        sys.exit("\nupload.py: stopped")
