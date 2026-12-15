"""Hallucination, repetition and emptiness guards.

Whisper invents text over silence — its subtitle training data leaks out as
"Thanks for watching" / "Sous-titres réalisés par la communauté d'Amara.org" —
and it can get stuck repeating one token. Both are cheap to detect and both
must be handled *before* anything reaches the composer: a wrong final is worse
than no final, and text that later retracts itself looks like a bug.
"""

from __future__ import annotations

import re
import unicodedata

# Phrases Whisper emits over silence, matched case- and accent-insensitively.
BLOCKLIST = (
    "sous-titres realises par la communaute d'amara.org",
    "sous-titres realises par amara.org",
    "sous-titrage societe radio-canada",
    "merci d'avoir regarde cette video",
    "n'oubliez pas de vous abonner",
    "abonnez-vous a la chaine",
    "subtitles by the amara.org community",
    "thanks for watching",
    "thank you for watching",
    "please subscribe to my channel",
    "subtitulos realizados por la comunidad de amara.org",
    "gracias por ver el video",
)

_ALNUM = re.compile(r"[^\W_]", re.UNICODE)


def _strip_accents(text: str) -> str:
    decomposed = unicodedata.normalize("NFKD", text)
    return "".join(ch for ch in decomposed if not unicodedata.combining(ch))


def normalize(text: str) -> str:
    """Lowercase, accent-free, single-spaced, punctuation-stripped — only for
    comparison, never for output."""
    folded = _strip_accents(text).lower()
    folded = re.sub(r"[^\w\s']", " ", folded)
    return " ".join(folded.split())


_BLOCKLIST_NORMALIZED = tuple(normalize(phrase) for phrase in BLOCKLIST)


def clean(text: str) -> str:
    """The text we are willing to show: trimmed, single-spaced."""
    return " ".join((text or "").split())


def is_blocklisted(text: str) -> bool:
    normalized = normalize(text)
    if not normalized:
        return False
    return any(phrase and phrase in normalized for phrase in _BLOCKLIST_NORMALIZED)


def is_repetition(text: str, min_repeats: int = 3) -> bool:
    """True for a decode that looped: one word or one short phrase repeated
    ``min_repeats`` times or more."""
    words = normalize(text).split()
    if len(words) < min_repeats:
        return False
    for size in (1, 2, 3):
        if len(words) < size * min_repeats:
            continue
        for start in range(len(words) - size * min_repeats + 1):
            unit = words[start:start + size]
            repeats = 1
            cursor = start + size
            while words[cursor:cursor + size] == unit:
                repeats += 1
                cursor += size
            if repeats >= min_repeats:
                return True
    return False


def has_words(text: str) -> bool:
    return bool(_ALNUM.search(text or ""))


def accept(
    text: str,
    *,
    avg_logprob: float,
    no_speech_prob: float,
    min_avg_logprob: float = -1.0,
    max_no_speech: float = 0.6,
) -> str | None:
    """Return the cleaned text when it is worth showing, else None.

    Thresholds are deliberately loose: ``base`` on real speech sits around
    -0.3..-0.6 while silence is worse than -1.0, and a false negative here just
    means the user repeats themselves.
    """
    cleaned = clean(text)
    if not cleaned or not has_words(cleaned):
        return None
    if is_blocklisted(cleaned) or is_repetition(cleaned):
        return None
    # A decode the model was unsure about is not worth showing whatever else it
    # reports.
    if avg_logprob < min_avg_logprob:
        return None
    # ... and one it thought might not be speech at all, *and* was half-hearted
    # about. Both must hold: a quiet but real syllable can carry
    # no_speech_prob > 0.6 with a perfectly good logprob, while a confidently
    # invented subtitle is the blocklist's job, not this one's.
    if no_speech_prob > max_no_speech and avg_logprob < -0.5:
        return None
    return cleaned



def common_prefix_words(a: str, b: str) -> list[str]:
    """Words both hypotheses agree on, from the start (LocalAgreement-2's
    commit rule)."""
    left = normalize(a).split()
    right = normalize(b).split()
    agreed: list[str] = []
    for one, two in zip(left, right):
        if one != two:
            break
        agreed.append(one)
    return agreed
