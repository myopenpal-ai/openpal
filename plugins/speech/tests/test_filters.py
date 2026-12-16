"""Hallucination, repetition and emptiness guards."""

from __future__ import annotations

import pytest

from openpal_speech import filters


@pytest.mark.parametrize(
    "text",
    [
        "Thanks for watching!",
        "thank you for watching",
        "Sous-titres réalisés par la communauté d'Amara.org",
        "Sous-titres realises par amara.org",
        "N'oubliez pas de vous abonner",
    ],
)
def test_blocklist_catches_the_subtitle_ghosts(text):
    assert filters.is_blocklisted(text)


def test_blocklist_ignores_real_speech():
    assert not filters.is_blocklisted("Merci d'avoir regardé ce document avec moi")
    assert not filters.is_blocklisted("")


def test_repetition_detects_a_looping_decode():
    assert filters.is_repetition("the the the the")
    assert filters.is_repetition("je vais je vais je vais")
    assert filters.is_repetition("no no no")


def test_repetition_allows_natural_repeats():
    assert not filters.is_repetition("no no, that is not what I meant")
    assert not filters.is_repetition("very very good")


def test_accepted_text_is_cleaned():
    assert filters.accept("  hello   there \n", avg_logprob=-0.4, no_speech_prob=0.1) == "hello there"


@pytest.mark.parametrize(
    "text,avg_logprob,no_speech_prob",
    [
        ("", -0.2, 0.1),               # nothing decoded
        ("...", -0.2, 0.1),            # punctuation only
        ("Thanks for watching", -0.2, 0.1),
        ("the the the", -0.2, 0.1),
        ("mumbled", -1.2, 0.1),        # below the confidence floor
        ("mumbled", -1.2, 0.9),        # no speech AND no confidence
    ],
)
def test_rejected_text(text, avg_logprob, no_speech_prob):
    assert filters.accept(text, avg_logprob=avg_logprob, no_speech_prob=no_speech_prob) is None


def test_common_prefix_words():
    assert filters.common_prefix_words("le chat noir", "le chat blanc") == ["le", "chat"]
    assert filters.common_prefix_words("Le Chat", "le chat noir") == ["le", "chat"]
    assert filters.common_prefix_words("tout", "autre") == []
    assert filters.common_prefix_words("", "autre") == []
