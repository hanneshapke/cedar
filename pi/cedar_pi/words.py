"""What is said and what was heard: an answer's Markdown as spoken words, and a spoken yes or no."""

from __future__ import annotations

import re
from urllib.parse import urlsplit

_EMOJI = re.compile(" ?[\U0001F000-\U0001FAFF\u2600-\u27BF\u2B00-\u2BFF\u200D\uFE0F]+")
_TABLE = re.compile(r"^\s*\|.*\|\s*$")


def spoken(markdown: str) -> str:
    """An answer as it is said, as the web chat's Read aloud has it: no code, tables, pictures,
    source numbers or emoji, a link by its text, and every heading and list item a sentence."""
    text = re.sub(r"^\s*(```|~~~).*?(^\s*\1\s*$|\Z)", "", markdown, flags=re.S | re.M)
    text = re.sub(r"!\[[^\]]*\]\([^)]*\)", "", text)
    text = re.sub(r"\[([^\]]+)\]\([^)]*\)", r"\1", text)
    text = re.sub(r"\s?\[\d+\](?:\[\d+\])*", "", text)
    text = re.sub(r"<?(https?://[^\s<>)]+[^\s<>).,;:!?])>?", _host, text)
    text = _EMOJI.sub("", text)
    lines = []
    for line in text.split("\n"):
        if _TABLE.match(line) or re.fullmatch(r"\s*([-*_=]\s*){3,}", line):
            continue
        line = re.sub(r"^\s*(>\s*)*(#{1,6}\s+|[-*+]\s+(\[[ xX]\]\s+)?)?", "", line)
        line = re.sub(r"(\*\*|__|~~|`+)", "", line)
        line = re.sub(r"(?<![\w*])[*_]([^*_\n]+)[*_](?![\w*])", r"\1", line)
        line = re.sub(r"\s+", " ", line).strip()
        if not re.search(r"\w", line):
            continue
        lines.append(line if re.search(r"[.!?…:;,。！？][\"'”’»)\]]*$", line) else line + ".")
    return "\n".join(lines)


def _host(match: re.Match) -> str:
    try:
        return (urlsplit(match[1]).hostname or "").removeprefix("www.")
    except ValueError:
        return ""


def after_wake(text: str, phrase: str) -> str:
    """What was said after the wake word, which is at the start of a recording it began."""
    words = [re.escape(word) for word in phrase.split()]
    found = re.search(r"\b" + r"\W+".join(words) + r"\b\W*", text[:80], re.IGNORECASE) if words else None
    if not found:
        return text
    rest = text[found.end():]
    return rest[:1].upper() + rest[1:]


PIECE_CHARS = 300


def pieces(text: str) -> list[tuple[int, int]]:
    """Where each piece that cedar reads aloud at a time starts and ends in `text`: cut as its
    voice/src/speak.rs does (`split`), so that the screen can follow the voice."""
    spans, at = [], 0
    while True:
        at += len(text[at:]) - len(text[at:].lstrip())
        if at >= len(text):
            return spans
        window = text[at : at + PIECE_CHARS]
        cut = len(window)
        if len(text.rstrip()) - at > PIECE_CHARS:
            ends = [m.end() for m in re.finditer(r"[\n。！？]|[.!?…](?=\s)", text[at : at + PIECE_CHARS + 1])]
            ends = [end for end in ends if end <= PIECE_CHARS] or [m.start() for m in re.finditer(r"\s", window)]
            cut = (ends and ends[-1]) or cut
        spans.append((at, at + cut))
        at += cut


# In the languages Cedar's clients speak. A yes lets a call go ahead, so it counts only when it is
# all that was said; a no only has to come first.
_YES = {
    "yes", "yes please", "yeah", "yep", "ok", "okay", "sure", "allow", "allow it", "yes allow it", "go ahead",
    "yes go ahead", "do it", "yes do it",
    "ja", "ja bitte", "erlauben", "ja erlauben", "mach das", "ja mach das", "mach es", "in ordnung",
    "oui", "oui s'il te plaît", "oui s'il vous plaît", "d'accord", "oui d'accord", "vas-y", "oui vas-y", "allez-y",
    "sí", "si", "sí por favor", "si por favor", "vale", "adelante", "sí adelante", "de acuerdo",
}
_NO = ("no", "nope", "don't", "do not", "deny", "decline", "stop", "cancel", "never",
       "nein", "nicht", "abbrechen", "ablehnen", "non", "ne", "refuse", "refuser", "annuler", "cancela", "cancelar")


def yes_or_no(heard: str) -> bool | None:
    """`None` when it was neither, or not plainly one."""
    said = re.sub(r"[^\w' -]", " ", heard.lower().replace("’", "'"))
    said = re.sub(r"\s+", " ", said).strip()
    if any(said == no or said.startswith(no + " ") for no in _NO):
        return False
    return True if said in _YES else None
