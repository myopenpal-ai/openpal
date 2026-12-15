"""The streaming state machine, driven with synthetic audio and a fake model.

No Whisper, no socket, no clock: every rule here (segmentation, LocalAgreement,
finals on pause, auto-finish, bounded work) is deterministic.
"""

from __future__ import annotations

import numpy as np

from openpal_speech import audio
from openpal_speech.config import StreamSettings
from openpal_speech.stream import StreamingSession
from openpal_speech.stt import Transcript

SR = audio.SAMPLE_RATE
FRAME = audio.FRAME_SAMPLES


class LevelVad:
    """Frame-level threshold detector: deterministic, unlike the adaptive one."""

    frame_samples = FRAME

    def __init__(self, threshold: float = 0.05):
        self.threshold = threshold

    def process(self, frame: np.ndarray) -> float:
        level = float(np.sqrt(np.mean(np.square(frame), dtype=np.float64)))
        return 1.0 if level > self.threshold else 0.0

    def reset(self) -> None:
        pass


class FakeTranscriber:
    """Records what it was asked to decode; hands back scripted text.

    Finals and partials are scripted separately (a partial must not consume the
    next final's line).
    """

    def __init__(self, finals=None, partials=None, *, avg_logprob=-0.3, no_speech_prob=0.01):
        self.calls: list[tuple[str, int, str]] = []
        self._finals = list(finals or [])
        self._partials = list(partials or [])
        self._avg_logprob = avg_logprob
        self._no_speech_prob = no_speech_prob

    def __call__(self, samples: np.ndarray, kind: str, language: str) -> Transcript:
        self.calls.append((kind, int(samples.size), language))
        if kind == "final":
            text = self._finals.pop(0) if self._finals else "final text"
        else:
            text = self._partials.pop(0) if self._partials else "partial text"
        return Transcript(
            text=text,
            language=language,
            avg_logprob=self._avg_logprob,
            no_speech_prob=self._no_speech_prob,
        )


def speech(seconds: float, amplitude: float = 0.3) -> np.ndarray:
    t = np.arange(int(seconds * SR), dtype=np.float32) / SR
    return (amplitude * np.sin(2 * np.pi * 220 * t)).astype(np.float32)


def silence(seconds: float) -> np.ndarray:
    return np.zeros(int(seconds * SR), dtype=np.float32)


def pcm(x: np.ndarray) -> bytes:
    return (x * 32768.0).clip(-32768, 32767).astype("<i2").tobytes()


def settings(**overrides) -> StreamSettings:
    base = dict(
        partial_interval_ms=100,
        partial_window_s=12.0,
        partial_min_s=0.1,
        min_silence_ms=200,
        max_segment_s=4.0,
        preroll_ms=100,
        min_speech_ms=100,
        auto_stop_ms=0,          # most tests drive the end themselves
        max_session_s=60.0,
        vad="off",
        vad_threshold=0.5,
    )
    base.update(overrides)
    return StreamSettings(**base)


def make_session(transcriber=None, *, channel_settings=None, language="en", **kwargs):
    return StreamingSession(
        transcriber or FakeTranscriber(),
        channel_settings or settings(),
        sample_rate=SR,
        channels=1,
        language=language,
        vad=LevelVad(),
        **kwargs,
    )


def drain(session) -> list[dict]:
    events: list[dict] = []
    while (job := session.next_job()) is not None:
        events.extend(session.apply(job, session.run_job(job)))
    return events


def finish(session, reason="stop") -> list[dict]:
    session.request_finish(reason)
    return drain(session)


# --- segmentation ----------------------------------------------------------

def test_speech_then_pause_yields_one_final():
    model = FakeTranscriber(["bonjour le monde"])
    session = make_session(model)

    session.feed(pcm(speech(0.6)))
    assert any(e["type"] == "partial" for e in drain(session))

    events = session.feed(pcm(silence(0.5)))
    events += drain(session)
    finals = [e for e in events if e["type"] == "final"]
    assert len(finals) == 1
    assert finals[0]["text"] == "bonjour le monde"
    assert finals[0]["seg"] == 0


def test_a_blip_is_not_decoded():
    model = FakeTranscriber()
    session = make_session(model)
    session.feed(pcm(speech(0.04)))     # under min_speech (100 ms)
    session.feed(pcm(silence(0.5)))
    assert [e for e in drain(session) if e["type"] == "final"] == []
    assert all(kind != "final" for kind, _, _ in model.calls)


def test_silence_alone_produces_nothing():
    model = FakeTranscriber()
    session = make_session(model)
    session.feed(pcm(silence(2.0)))
    assert [e for e in drain(session) if e["type"] == "final"] == []
    assert model.calls == []


def test_continuous_speech_is_cut_at_max_segment():
    model = FakeTranscriber(["premier", "deuxieme"])
    session = make_session(model, channel_settings=settings(max_segment_s=1.0))
    session.feed(pcm(speech(1.2)))
    events = drain(session)
    assert [e["type"] for e in events if e["type"] == "final"] == ["final"]
    # The cut opens a fresh segment, so the tail of the clip still produces one.
    session.feed(pcm(speech(0.5)))
    events = drain(session) + finish(session)
    assert [e["text"] for e in events if e["type"] == "final"] == ["deuxieme"]


def test_preroll_keeps_a_little_audio_before_the_onset():
    model = FakeTranscriber(["x"])
    session = make_session(model, channel_settings=settings(preroll_ms=200, partial_min_s=10.0))
    session.feed(pcm(silence(0.5)))
    session.feed(pcm(speech(0.5)))
    session.feed(pcm(silence(0.5)))
    drain(session)
    final_calls = [n for kind, n, _ in model.calls if kind == "final"]
    assert final_calls, "expected a final decode"
    # ~0.5 s of speech plus the 0.2 s preroll, not the 0.5 s of leading silence.
    assert 0.6 * SR < final_calls[0] < 0.9 * SR


# --- partials and LocalAgreement ------------------------------------------

def test_partials_commit_the_agreed_prefix_and_never_retract():
    model = FakeTranscriber(partials=["le chat", "le chat noir", "le chien noir"])
    session = make_session(model)

    session.feed(pcm(speech(0.4)))
    first = drain(session)
    assert first and first[-1] == {"type": "partial", "text": "le chat", "stable": 0}

    session.feed(pcm(speech(0.2)))
    second = drain(session)
    # "le chat" was agreed by two hypotheses -> the first two words go solid.
    assert second[-1] == {"type": "partial", "text": "le chat noir", "stable": 2}

    session.feed(pcm(speech(0.2)))
    third = drain(session)
    # A contradicting hypothesis must not shrink the solid prefix.
    assert third[-1]["stable"] == 2
    assert third[-1]["text"].startswith("le chat")


def test_a_partial_that_lands_after_its_segment_closed_is_dropped():
    model = FakeTranscriber()
    session = make_session(model)
    session.feed(pcm(speech(0.4)))
    job = session.next_job()
    assert job is not None and job.kind == "partial"
    # The pause closes the segment while that partial is still decoding.
    session.feed(pcm(silence(0.5)))
    assert session.apply(job, Transcript("stale", "en", -0.3, 0.0)) == []


def test_only_one_decode_runs_at_a_time():
    session = make_session()
    session.feed(pcm(speech(0.5)))
    job = session.next_job()
    assert job is not None and job.kind == "partial"
    assert session.next_job() is None       # single-flight: no queue behind it
    session.apply(job, session.run_job(job))  # the decode finished
    session.feed(pcm(speech(0.2)))
    assert session.next_job() is not None


# --- ending ----------------------------------------------------------------

def test_request_finish_decodes_the_open_segment_then_reports_done():
    model = FakeTranscriber(["derniere phrase"])
    session = make_session(model)
    session.feed(pcm(speech(0.6)))
    events = finish(session)
    finals = [e for e in events if e["type"] == "final"]
    assert [f["text"] for f in finals] == ["derniere phrase"]
    assert session.finished()
    assert session.done_event() == {
        "type": "done",
        "reason": "stop",
        "text": "derniere phrase",
    }


def test_finish_with_nothing_recorded_reports_done_with_no_text():
    session = make_session()
    assert finish(session) == []
    assert session.done_event()["text"] == ""


def test_feed_after_finish_is_ignored():
    session = make_session()
    finish(session)
    assert session.feed(pcm(speech(0.5))) == []


def test_flush_closes_the_segment_but_keeps_the_session_open():
    model = FakeTranscriber(finals=["premier", "deuxieme"])
    session = make_session(model)
    session.feed(pcm(speech(0.6)))
    session.flush_segment()
    events = drain(session)
    assert [e["text"] for e in events if e["type"] == "final"] == ["premier"]
    assert not session.finished()
    assert session.done_reason is None

    session.feed(pcm(speech(0.6)))
    events = finish(session)
    assert [e["text"] for e in events if e["type"] == "final"] == ["deuxieme"]
    assert session.done_event()["text"] == "premier deuxieme"


def test_auto_stop_fires_after_a_long_pause_but_only_once_speech_happened():
    quiet = make_session(channel_settings=settings(auto_stop_ms=500))
    quiet.feed(pcm(silence(2.0)))
    assert quiet.done_reason is None        # nobody spoke: keep waiting

    session = make_session(channel_settings=settings(auto_stop_ms=500))
    session.feed(pcm(speech(0.5)))
    drain(session)
    session.feed(pcm(silence(0.4)))         # closes the segment (final queued)
    drain(session)
    assert session.done_reason is None
    session.feed(pcm(silence(0.6)))         # now past auto_stop_ms
    assert session.done_reason == "silence"


# --- filtering and language ------------------------------------------------

def test_hallucinated_silence_text_is_dropped():
    model = FakeTranscriber(["Thanks for watching!"])
    session = make_session(model)
    session.feed(pcm(speech(0.6)))
    events = finish(session)
    assert [e for e in events if e["type"] == "final"] == []
    assert session.transcript == ""


def test_low_confidence_text_is_dropped():
    model = FakeTranscriber(avg_logprob=-1.4, no_speech_prob=0.9)
    session = make_session(model)
    session.feed(pcm(speech(0.6)))
    assert [e for e in finish(session) if e["type"] == "final"] == []


def test_language_is_sent_to_the_model_and_can_change():
    model = FakeTranscriber()
    session = make_session(model, language="fr")
    session.feed(pcm(speech(0.3)))
    drain(session)
    assert {call[2] for call in model.calls} == {"fr"}
    session.set_language("en")
    session.feed(pcm(speech(0.3)))
    drain(session)
    assert model.calls[-1][2] == "en"


def test_decoder_token_budget_is_bounded():
    # A 0.5 s window must not be allowed Whisper's whole 448-token budget.
    from openpal_speech import stt

    assert stt._bounded_tokens(0.5) == 18
    assert stt._bounded_tokens(30.0) == 372
    assert stt._bounded_tokens(600.0) == 448
