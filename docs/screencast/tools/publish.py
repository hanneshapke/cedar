#!/usr/bin/env python3
"""Make the film in every language and put it on YouTube, with its captions, title and description.

    publish.py [en de fr es] [options]          every language when none is named

      --no-upload          make the films, upload nothing
      --upload-only        upload the films that are here, make nothing
      --privacy WHO        private, unlisted or public. A new video is private unless this says
                           otherwise; without it, a video that is up keeps what it has
      --new-video          upload a film again as a new video (YouTube can't replace a film)
      --retake             record again even if nothing changed
      --stop-cedar         stop the Cedar on this computer and remove its containers, if there is one
      --no-build           don't build cedar and the sandbox image first
      --yes                don't ask before uploading to the channel
      --dry-run            show what would be done, and the titles and descriptions

For each language: the voice clips (voice.sh), a take timed to them (take.sh), the captions
(make_script.py), the voice, music and captions in the film (mux.sh), its text in youtube.md, and
the upload. Run it again after a failure or a change: what is done and still up to date is
skipped, and no film is uploaded twice. What it did is noted in ../publish-state.json.

From the environment:
    ELEVENLABS_API_KEY           for the voice clips
    VOICE_EN VOICE_DE VOICE_FR VOICE_ES   the ElevenLabs voice IDs (English has a default)
    YOUTUBE_CLIENT_SECRETS       the OAuth client's JSON
                                 (default ~/.config/cedar-screencast/client_secret.json)
and what voice.sh and mux.sh read: ELEVENLABS_MODEL, MUSIC, MUSIC_DB, ...
"""
import argparse, glob, hashlib, json, os, shutil, subprocess, sys, tempfile, urllib.error

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
import youtube
from youtube import Problem

CAST = os.path.dirname(HERE)
ROOT = os.environ.get("CEDAR_ROOT") or os.path.dirname(os.path.dirname(CAST))
STATE = os.path.join(CAST, "publish-state.json")
LANGS = ["en", "de", "fr", "es"]
SCENES = [s["id"] for s in json.load(open(os.path.join(HERE, "narration.json"), encoding="utf-8"))]


def path(name, lang, ext):
    return os.path.join(CAST, f"{name}{'' if lang == 'en' else '.' + lang}.{ext}")


def audio(lang):
    return os.path.join(CAST, "audio" if lang == "en" else f"audio-{lang}")


def texts_of(lang):
    return sorted(glob.glob(os.path.join(CAST, "narration", "" if lang == "en" else lang, "[0-9][0-9]-*.txt")))


def digest(*files, extra=""):
    h = hashlib.sha256(extra.encode())
    for f in files:
        h.update(os.path.basename(f).encode() + b"\0")
        with open(f, "rb") as r:
            while block := r.read(1 << 20):
                h.update(block)
    return h.hexdigest()


def tool(name, *args, **env):
    run([os.path.join(HERE, name), *args], env={**os.environ, **env})


def run(command, **kw):
    try:
        subprocess.run(command, check=True, **kw)
    except subprocess.CalledProcessError as e:
        raise Problem(f"{os.path.basename(command[0])} failed (exit {e.returncode}); its message is above")


def timeline(lang):
    """The scene times of the film that is here, or None if it follows another script."""
    f = path("timeline", lang, "json")
    if not os.path.exists(f):
        return None
    t = json.load(open(f))
    return t if [s["id"] for s in t["scenes"]] == SCENES else None


def seconds(film):
    return float(subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", film],
                                capture_output=True, text=True, check=True).stdout)


def estimate(lang):
    at, scenes = 0.0, []
    for f in texts_of(lang):
        end = at + len(open(f, encoding="utf-8").read()) / 13.5 + 1.2
        scenes.append({"id": os.path.basename(f)[3:-4], "start": at, "end": end})
        at = end
    return {"duration": at, "scenes": scenes}


class Publisher:
    def __init__(self, o):
        self.o = o
        self.state = json.load(open(STATE)) if os.path.exists(STATE) else {}

    def of(self, lang):
        return self.state.setdefault(lang, {})

    def save(self):
        with open(STATE + ".part", "w") as f:
            json.dump(self.state, f, indent=2, sort_keys=True)
        os.replace(STATE + ".part", STATE)

    # What there is to do

    def clip_key(self, lang, text):
        return digest(text, extra="|".join([os.environ.get("VOICE_" + lang.upper(), ""), os.environ.get("ELEVENLABS_MODEL", "")]))

    def clips(self, lang):
        """(clips that are missing, clips this script made from another text or voice)"""
        missing, stale, made = [], [], self.of(lang).get("clips", {})
        for text in texts_of(lang):
            name = os.path.basename(text)[:-4]
            clip = os.path.join(audio(lang), name + ".mp3")
            if not os.path.exists(clip):
                if not os.path.exists(clip[:-3] + "wav"):
                    missing.append(name)
            elif name in made and made[name]["text"] != self.clip_key(lang, text) and made[name]["clip"] == digest(clip):
                stale.append(name)
        return missing, stale

    def take_key(self, lang):
        """Changes when the film has to be recorded again: the voice, or what is on screen."""
        shown = [os.path.join(HERE, f) for f in ("record.js", "content.py", "scenes.py", "mock_llm.py")]
        return digest(*sorted(glob.glob(os.path.join(audio(lang), "[0-9][0-9]-*.*"))), *shown)

    def needs_take(self, lang):
        missing, stale = self.clips(lang)
        return bool(self.o.retake or missing or stale or not timeline(lang) or not os.path.exists(path("cedar-intro", lang, "mp4"))
                    or self.of(lang).get("take") != self.take_key(lang))

    # Before anything starts: everything that would stop it half way

    def check(self):
        o, wrong = self.o, []
        if not o.upload_only:
            for c in ("ffmpeg", "ffprobe", "node", "curl"):
                if not shutil.which(c):
                    wrong.append(f"{c} is not installed")
            for lang in o.langs:
                if any(self.clips(lang)):
                    if not os.environ.get("ELEVENLABS_API_KEY"):
                        wrong.append(f"{lang}: ELEVENLABS_API_KEY is not set, and there are voice clips to make")
                    if lang != "en" and not os.environ.get("VOICE_" + lang.upper()):
                        wrong.append(f"{lang}: VOICE_{lang.upper()} is not set (the ElevenLabs voice ID)")
            if "en" not in o.langs and not timeline("en"):
                wrong.append("the English film follows another script; make it first or with the others (publish.py en ...)")
            if any(self.needs_take(x) for x in o.langs):
                if subprocess.run(["docker", "info"], capture_output=True).returncode if shutil.which("docker") else True:
                    wrong.append("Docker is not running")
                elif not o.stop_cedar and (there := self.running()):
                    wrong.append("recording stops Cedar and removes every container with \"cedar\" in its name, and there is: "
                                 + ", ".join(there) + ". Use --stop-cedar if that is fine")
                if subprocess.run(["node", "-e", "require('playwright')"], cwd=HERE, capture_output=True).returncode:
                    wrong.append(f"Playwright is missing: cd {HERE} && npm install && npx playwright install chromium")
                if not o.no_build and not shutil.which("cargo"):
                    wrong.append("cargo (Rust) is not installed")
            if os.environ.get("MUSIC", "on") == "on" and subprocess.run([sys.executable, "-c", "import numpy"], capture_output=True).returncode \
                    and not shutil.which("uv"):
                wrong.append("the music needs numpy or uv (or MUSIC=off)")
        else:
            for lang in o.langs:
                if not timeline(lang) or not all(os.path.exists(f) for f in (path("cedar-intro-narrated", lang, "mp4"), path("captions", lang, "srt"))):
                    wrong.append(f"{lang}: there is no film of the script as it is now; leave out --upload-only")
                elif abs(seconds(path("cedar-intro-narrated", lang, "mp4")) - timeline(lang)["duration"]) > 1:
                    wrong.append(f"{lang}: {os.path.basename(path('cedar-intro-narrated', lang, 'mp4'))} is not as long as its timeline says, "
                                 "so it is of another take; run mux.sh, or leave out --upload-only")
        for lang in o.langs:
            try:
                youtube.video_text(lang, timeline(lang) or estimate(lang))
                if not o.no_upload:
                    youtube.YouTube.client()
            except Problem as e:
                if str(e) not in wrong:
                    wrong.append(str(e))
        return wrong

    @staticmethod
    def running():
        names = subprocess.run(["docker", "ps", "-a", "--filter", "name=cedar", "--format", "container {{.Names}}"], capture_output=True, text=True).stdout.split("\n")
        return [n for n in names if n] + [p for p in ("cedar", "cedar-chat") if not subprocess.run(["pgrep", "-x", p], capture_output=True).returncode]

    @staticmethod
    def clean_up():
        """Stop what a take leaves running (start.sh would do the same before the next one)."""
        subprocess.run(["pkill", "-f", "mock_llm.py"])
        for p in ("cedar", "cedar-chat"):
            subprocess.run(["pkill", "-x", p])
        ids = subprocess.run(["docker", "ps", "-aq", "--filter", "name=cedar"], capture_output=True, text=True).stdout.split()
        if ids:
            subprocess.run(["docker", "rm", "-f", *ids], capture_output=True)

    # The film

    def make(self, lang):
        mine = self.of(lang)
        missing, stale = self.clips(lang)
        for name in stale:
            os.remove(os.path.join(audio(lang), name + ".mp3"))
        if missing or stale:
            say(lang, f"voice: {len(missing) + len(stale)} clips")
            voice = os.environ.get("VOICE_" + lang.upper())
            try:
                tool("voice.sh", *([voice] if voice else []), lang)
            finally:                       # also when some failed: the others are paid for
                clips = mine.setdefault("clips", {})
                for text in texts_of(lang):
                    name = os.path.basename(text)[:-4]
                    clip = os.path.join(audio(lang), name + ".mp3")
                    if name in missing + stale and os.path.exists(clip):
                        clips[name] = {"text": self.clip_key(lang, text), "clip": digest(clip)}
                self.save()
        fresh = self.needs_take(lang)
        if fresh:
            say(lang, "recording (as long as the film, then encoding)")
            take = os.path.join(tempfile.gettempdir(), f"cedar-publish-{lang}")
            key = self.take_key(lang)
            try:
                tool("take.sh", take, lang, audio(lang))
            finally:
                self.clean_up()
            shutil.copyfile(os.path.join(take, "cedar-intro.mp4"), path("cedar-intro", lang, "mp4"))
            shutil.copyfile(os.path.join(take, "rec", "timeline.json"), path("timeline", lang, "json"))
            mine["take"] = key
            mine.pop("mux", None)
            self.save()
            shutil.rmtree(take, ignore_errors=True)
        out = path("cedar-intro-narrated", lang, "mp4")
        music = "|".join(os.environ.get(k, "") for k in ("MUSIC", "MUSIC_DB", "SUBS"))
        mux = digest(path("cedar-intro", lang, "mp4"), path("timeline", lang, "json"), os.path.join(HERE, "mux.sh"), os.path.join(HERE, "music.py"), extra=music)
        if not fresh and mine.get("mux") == mux and os.path.exists(out) and mine.get("film") == digest(out):
            say(lang, "the film is up to date")
        else:
            say(lang, "captions, voice and music")
            tool("make_script.py")
            tool("mux.sh", audio(lang), lang)
            mine.update(mux=mux, film=digest(out))
            self.save()
        youtube.write_section(os.path.join(CAST, "youtube.md"), lang, youtube.video_text(lang, timeline(lang)))

    # The upload

    def upload(self, yt, lang):
        mine, film, srt = self.of(lang), path("cedar-intro-narrated", lang, "mp4"), path("captions", lang, "srt")
        text, sent, captions = youtube.video_text(lang, timeline(lang)), digest(film), digest(srt)
        up = mine.get("youtube")
        if up and not self.o.new_video:
            if yt.video(up["id"]) is None:
                raise Problem(f"{lang}: the video {up['id']} is no longer on this channel; upload it again with --new-video")
            if up["film"] != sent:
                raise Problem(f"{lang}: the film changed since it was uploaded as https://youtu.be/{up['id']}, and YouTube can't replace "
                              "a film. Upload it as a new video with --new-video")
        if not up or (self.o.new_video and up["film"] != sent) or (self.o.new_video and yt.video(up["id"]) is None):
            say(lang, f"uploading \"{text['title']}\"")
            def progress(part):
                print(f"\r    {part:4.0%}", end="", flush=True)
            video = yt.upload(film, text, progress)
            print("\r    100%")
            if up:
                mine.setdefault("earlier", []).append(up["id"])
            up = mine["youtube"] = {"id": video, "film": sent}
            self.save()                    # at once, so a later failure can't lead to a second upload
        if up.get("captions") != captions:
            say(lang, "captions")
            yt.add_captions(up["id"], srt, text, replace="captions" in up)
            up["captions"] = captions
            self.save()
        # Only now does anyone else see it: with its captions.
        return up["id"], yt.set_text(up["id"], text, self.o.privacy)


def say(lang, what):
    print(f"[{lang}] {what}", flush=True)


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter, usage=argparse.SUPPRESS, add_help=False)
    p.add_argument("langs", nargs="*", metavar="lang", help=argparse.SUPPRESS)
    only = p.add_mutually_exclusive_group()
    only.add_argument("--no-upload", action="store_true", help=argparse.SUPPRESS)
    only.add_argument("--upload-only", action="store_true", help=argparse.SUPPRESS)
    p.add_argument("--privacy", choices=["private", "unlisted", "public"], help=argparse.SUPPRESS)
    for flag in ("--new-video", "--retake", "--stop-cedar", "--no-build", "--yes", "--dry-run", "--help"):
        p.add_argument(flag, action="store_true", help=argparse.SUPPRESS)
    o = p.parse_args()
    if o.help:
        print(__doc__.strip())
        return
    if unknown := [x for x in o.langs if x not in LANGS]:
        p.error(f"unknown language {unknown[0]}: choose from {', '.join(LANGS)}")
    o.langs = [x for x in LANGS if x in o.langs] or LANGS      # English first: the captions need its take
    job = Publisher(o)
    wrong = job.check()

    if o.dry_run:
        for lang in o.langs:
            t = youtube.video_text(lang, timeline(lang) or estimate(lang))
            missing, stale = job.clips(lang)
            up = job.of(lang).get("youtube")
            steps = [] if o.upload_only else [f"{len(missing) + len(stale)} voice clips to make", "record" if job.needs_take(lang) else "keep the recording"]
            if not o.no_upload:
                steps.append(f"already up: https://youtu.be/{up['id']}" if up else f"upload as {o.privacy or 'private'}")
            print(f"=== {lang}: {', '.join(steps)}\n\n{t['title']}\n\n{t['description']}\n")
            if not timeline(lang):
                print("(the chapter times are estimates until the film is recorded)\n")
        for w in wrong:
            print("missing:", w)
        return
    if not wrong and not o.upload_only:    # the narration texts, from narration*.json; that may call for other clips
        tool("make_script.py", *([] if timeline("en") else ["--draft"]))
        wrong = job.check()
    if wrong:
        raise Problem("nothing was started:\n  - " + "\n  - ".join(wrong))

    yt = None
    if not o.no_upload:                    # sign in first, so it doesn't fail after half an hour of recording
        yt = youtube.YouTube()
        yt.sign_in()
        channel = yt.channel()
        print(f"YouTube channel: {channel}")
        if not o.yes and input(f"Upload {', '.join(o.langs)} there, {o.privacy or 'private if new'}? [y/N] ").strip().lower() not in ("y", "yes"):
            raise Problem("stopped; nothing was made or uploaded")

    if not o.upload_only:
        if any(job.needs_take(x) for x in o.langs) and not o.no_build:
            run(["cargo", "build", "--release", "-p", "cedar", "-p", "cedar-chat"], cwd=ROOT)
            run(["docker", "build", "-t", "cedar-sandbox", "sandbox/"], cwd=ROOT)
        for lang in o.langs:
            job.make(lang)
    done = [(lang, *job.upload(yt, lang)) for lang in o.langs] if yt else []
    print()
    for lang in o.langs:
        length = int(timeline(lang)["duration"])
        link = next((f"  https://youtu.be/{v}  {who}" for x, v, who in done if x == lang), "")
        print(f"{lang}  {length // 60}:{length % 60:02d}  {os.path.relpath(path('cedar-intro-narrated', lang, 'mp4'))}{link}")
    print("\nThe website still has the lengths and links from before: index.tour.length, .play and .url in docs/landing/i18n/index.js.")


if __name__ == "__main__":
    try:
        main()
    except Problem as e:
        sys.exit(f"publish.py: {e}")
    except urllib.error.URLError as e:
        sys.exit(f"publish.py: no connection to YouTube ({e.reason}); run it again to go on")
    except KeyboardInterrupt:
        sys.exit("\npublish.py: stopped; run it again to go on from here")
