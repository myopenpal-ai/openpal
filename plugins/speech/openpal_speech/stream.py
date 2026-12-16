"""Streaming dictation state machine.

The session owns the audio buffer, the VAD-driven segmentation, the
LocalAgreement-2 commit rule and the finals. It is deliberately synchronous and
pull-based:

    session.feed(data)                  # -> events to send now (vad/level)
    while (job := session.next_job()):  # single-flight: at most one at a time
        result = session.run_job(job)   # blocking decode, off the socket loop
        session.apply(job, result)      # -> events to send (partial/final)
    session.request_finish("stop")
    # ... drain the same two calls, then session.finished() / done_event()

That shape keeps every rule testable without a socket, a model or a clock, and
it is what lets the WebSocket handler interleave sends with decodes.

Shape borrowed from `abonvalle/live-whisper` (VAD segmentation, LocalAgreement,
finals on pause, bounded decoding), minus the second partial model: OpenPal is
mono-model by design (AGENTS.md), so partials and finals share one Whisper
model and differ only in beam size and window.
"""

from __future__ import annotations

import sys
from dataclasses import dataclass

import numpy as np

from . import audio as audio_mod
from . import filters
from .audio import FRAME_SAMPLES, SAMPLE_RATE, Framer, Resampler, RingBuffer
from .config import StreamSettings
from .vad import Vad, build_vad

Event = dict  # {"type": "...", ...}; serialized straight onto the wire.

# Trailing silence kept after the last speech frame of a closed segment, so the
# final decode does not clip the last phoneme.
_TAIL_PAD_SAMPLES = SAMPLE_RATE * 100 // 1000
# How often the input meter is refreshed (256 ms at 512-sample frames).
_LEVEL_EVERY_FRAMES = 8
# Below this much audio a segment is a cough, not an utterance.
_MIN_SEGMENT_SAMPLES = SAMPLE_RATE // 10


@dataclass
class Job:
    """One decode to run. ``start``/``end`` are absolute sample indices into
    the session's ring buffer."""

    kind: str  # "partial" | "final"
    seg: int
    start: int
    end: int


@dataclass
class _Segment:
    start: int
    speech_samples: int = 0


def _common_prefix(a: list[str], b: list[str]) -> int:
    """How many leading words two hypotheses agree on.

    Compared punctuation-, case- and accent-insensitively: the same word is the
    same word whether Whisper ended it with a comma or a full stop. Comparing
    raw tokens made "meilleur." vs "meilleur," look like a contradiction, which
    revoked the word and then repeated it in the tail.
    """
    count = 0
    for left, right in zip(a, b):
        if filters.normalize(left) != filters.normalize(right):
            break
        count += 1
    return count


class StreamingSession:
    """One dictation session: microphone frames in, transcript events out."""

    def __init__(
        self,
        transcribe,
        settings: StreamSettings,
        *,
        sample_rate: int,
        channels: int = 1,
        fmt: str = "pcm_s16le",
        language: str | None = None,
        auto_stop_ms: int | None = None,
        vad: Vad | None = None,
    ):
        self._transcribe = transcribe
        self.settings = settings
        self._channels = int(channels or 1)
        self._fmt = fmt
        self._language = (language or settings.language or "auto").strip() or "auto"
        self._auto_stop_ms = settings.auto_stop_ms if auto_stop_ms is None else int(auto_stop_ms)
        self._log = lambda msg: print(f"[stream] {msg}", file=sys.stderr, flush=True)

        self._resampler = Resampler(sample_rate, SAMPLE_RATE)
        self._framer = Framer(FRAME_SAMPLES)
        self._vad = vad or build_vad(settings.vad, settings.vad_threshold)
        self._buf = RingBuffer(keep_seconds=settings.max_session_s + 5.0, sample_rate=SAMPLE_RATE)

        self._speech = False
        self._seg: _Segment | None = None
        self._had_speech = False
        self._last_speech_end = 0
        self._partial_at = -(1 << 62)
        self._seg_index = 0
        self._closed_seg_end = 0

        self._committed = ""  # words already shown solid in the open segment
        self._tail = ""       # the volatile remainder of the last hypothesis

        self._frames_since_level = 0
        self._inflight: Job | None = None
        self._pending_final: Job | None = None
        self._finals: list[str] = []
        self._done_reason: str | None = None

    # -- introspection used by the wire handler and the tests ---------------

    @property
    def language(self) -> str:
        return self._language

    @property
    def transcript(self) -> str:
        return " ".join(self._finals)

    @property
    def done_reason(self) -> str | None:
        return self._done_reason

    def set_language(self, language: str | None) -> None:
        value = (language or "").strip()
        if value:
            self._language = value

    def finished(self) -> bool:
        return self._done_reason is not None and self._pending_final is None and self._inflight is None

    def done_event(self) -> Event | None:
        if not self.finished():
            return None
        return {"type": "done", "reason": self._done_reason, "text": self.transcript}

    # -- audio in ----------------------------------------------------------

    def feed(self, data: bytes) -> list[Event]:
        """Push bytes straight off the wire; returns events to send now."""
        if self._done_reason is not None:
            return []
        try:
            pcm = audio_mod.decode_pcm(data, self._fmt)
        except ValueError as exc:
            return [{"type": "error", "message": str(exc)}]
        mono = audio_mod.to_mono(pcm, self._channels)
        resampled = self._resampler.process(mono)
        base = self._buf.end
        self._buf.append(resampled)

        events: list[Event] = []
        # The frames a push returns can start before this chunk: the framer
        # carries the tail of the previous one (`pending`). Getting this
        # position wrong would make the segment boundaries wander by up to a
        # frame (32 ms) in both directions.
        carried = self._framer.pending
        for index, frame in enumerate(self._framer.push(resampled)):
            event = self._on_frame(frame, index * FRAME_SAMPLES + base - carried)
            if event is not None:
                events.append(event)
        self._maybe_auto_stop()
        return events

    def _on_frame(self, frame: np.ndarray, start: int) -> Event | None:
        now = start + FRAME_SAMPLES

        probability = self._vad.process(frame)
        threshold = self.settings.vad_threshold
        if probability >= threshold:
            self._speech = True
        elif probability < max(0.1, threshold - 0.15):
            self._speech = False

        if self._speech:
            self._last_speech_end = now
            self._had_speech = True
            if self._seg is None:
                preroll = self.settings.preroll_ms * SAMPLE_RATE // 1000
                begin = max(0, start - preroll, self._closed_seg_end)
                self._seg = _Segment(start=begin, speech_samples=FRAME_SAMPLES)
                self._committed = ""
                self._tail = ""
            else:
                self._seg.speech_samples += FRAME_SAMPLES

        if self._seg is not None:
            min_silence = self.settings.min_silence_ms * SAMPLE_RATE // 1000
            min_speech = self.settings.min_speech_ms * SAMPLE_RATE // 1000
            max_segment = int(self.settings.max_segment_s * SAMPLE_RATE)
            if now - self._last_speech_end >= min_silence:
                if self._seg.speech_samples >= min_speech:
                    end = min(now, self._last_speech_end + _TAIL_PAD_SAMPLES)
                    self._close_segment(end)
                else:
                    # A blip (a cough, a chair) — forget it, don't decode.
                    self._closed_seg_end = max(self._closed_seg_end, now)
                    self._seg = None
            elif now - self._seg.start >= max_segment and self._seg.speech_samples >= min_speech:
                # Continuous speech: cut, and carry straight on in a new segment.
                self._close_segment(now)
                if self._speech:
                    self._seg = _Segment(start=now, speech_samples=FRAME_SAMPLES)
                    self._committed = ""
                    self._tail = ""

        self._frames_since_level += 1
        if self._frames_since_level >= _LEVEL_EVERY_FRAMES:
            self._frames_since_level = 0
            return {
                "type": "vad",
                "speech": self._speech,
                "level": round(audio_mod.rms(frame), 4),
            }
        return None

    def _close_segment(self, end: int) -> None:
        seg = self._seg
        assert seg is not None
        end = max(seg.start + 1, min(int(end), self._buf.end))
        if end - seg.start < _MIN_SEGMENT_SAMPLES:
            self._seg = None
            return
        self._pending_final = Job(kind="final", seg=self._seg_index, start=seg.start, end=end)
        self._seg_index += 1
        self._closed_seg_end = end
        self._seg = None
        self._committed = ""
        self._tail = ""

    def _maybe_auto_stop(self) -> None:
        if self._auto_stop_ms <= 0 or self._done_reason is not None:
            return
        if not self._had_speech or self._seg is not None or self._pending_final is not None:
            return
        limit = self._auto_stop_ms * SAMPLE_RATE // 1000
        if self._buf.end - self._last_speech_end >= limit:
            self._log("auto-finish: no speech for a while")
            self.request_finish("silence")

    # -- decode jobs -------------------------------------------------------

    def next_job(self) -> Job | None:
        """The next decode to run, or None. Single-flight: one at a time, so a
        slow partial can never queue up behind itself."""
        if self._inflight is not None:
            return None
        if self._pending_final is not None:
            job = self._pending_final
            self._pending_final = None
            self._inflight = job
            return job

        if self._done_reason is not None or self._seg is None:
            return None

        now = self._buf.end
        min_audio = int(self.settings.partial_min_s * SAMPLE_RATE)
        interval = self.settings.partial_interval_ms * SAMPLE_RATE // 1000
        if now - self._seg.start < min_audio or now - self._partial_at < interval:
            return None

        # The partial window must cover the whole open segment. LocalAgreement
        # compares two hypotheses of the *same* audio, so a window that had slid
        # would compare different stretches and the preview would repeat words
        # instead of extending them — hence `max_segment_s` is capped at the
        # window too (config.py), and the guard below keeps the invariant for an
        # env override that lengthens one but not the other.
        window = int(
            max(self.settings.partial_window_s, self.settings.max_segment_s) * SAMPLE_RATE
        )
        job = Job(
            kind="partial",
            seg=self._seg_index,
            start=max(self._seg.start, now - window),
            end=now,
        )
        self._partial_at = now
        self._inflight = job
        return job

    def run_job(self, job: Job):
        """Blocking. Called off the socket loop, one job at a time."""
        samples = self._buf.get(job.start, job.end)
        return self._transcribe(samples, job.kind, self._language)

    def apply(self, job: Job, result) -> list[Event]:
        """Fold a decode result back into the session."""
        self._inflight = None
        settings = self.settings
        if job.kind == "partial":
            # A stale partial (its segment closed while it decoded) is dropped.
            if self._seg is None or job.seg != self._seg_index:
                return []
            text = filters.clean(getattr(result, "text", "") or "")
            if not filters.has_words(text):
                return []
            return [self._partial_event(text)]

        text = filters.accept(
            getattr(result, "text", "") or "",
            avg_logprob=getattr(result, "avg_logprob", 0.0),
            no_speech_prob=getattr(result, "no_speech_prob", 1.0),
            min_avg_logprob=settings.min_avg_logprob,
            max_no_speech=settings.max_no_speech,
        )
        if text is None:
            return []
        self._finals.append(text)
        return [{"type": "final", "seg": job.seg, "text": text}]

    def _partial_event(self, text: str) -> Event:
        """LocalAgreement-2, with the committed prefix growing monotonically.

        Words join the solid prefix only when two consecutive hypotheses over
        the same growing window agree on them, and they never leave it. If a
        later hypothesis contradicts what is already solid, the solid text stays
        and no tail is shown at all: splicing the two would read like a stutter
        ("le chat noir chien noir"), and the pause's final decodes the whole
        segment from scratch anyway, so nothing is lost.
        """
        committed = self._committed.split()
        new = text.split()
        agreed = _common_prefix(committed, new)
        if agreed < len(committed):
            self._tail = ""
        else:
            tail = new[agreed:]
            grown = _common_prefix(self._tail.split(), tail)
            if grown:
                committed = committed + tail[:grown]
                self._committed = " ".join(committed)
                tail = tail[grown:]
            self._tail = " ".join(tail)

        stable = len(self._committed.split())
        shown = " ".join(part for part in (self._committed, self._tail) if part)
        return {"type": "partial", "text": shown, "stable": min(stable, len(shown.split()))}

    # -- end of session ----------------------------------------------------

    def flush_segment(self) -> None:
        """Close the open segment now (``{"type":"flush"}``) but keep the
        session alive: the next speech opens a fresh segment."""
        seg = self._seg
        if seg is None:
            return
        min_speech = self.settings.min_speech_ms * SAMPLE_RATE // 1000
        if seg.speech_samples >= min_speech:
            self._close_segment(min(self._buf.end, self._last_speech_end + _TAIL_PAD_SAMPLES))
        else:
            self._seg = None

    def request_finish(self, reason: str = "stop") -> None:
        """Stop accepting audio and queue the open segment's final decode."""
        if self._done_reason is not None:
            return
        self._done_reason = reason
        seg = self._seg
        if seg is None:
            return
        min_speech = self.settings.min_speech_ms * SAMPLE_RATE // 1000
        end = self._buf.end
        if seg.speech_samples >= min_speech:
            end = min(end, self._last_speech_end + _TAIL_PAD_SAMPLES)
        self._pending_final = Job(
            kind="final", seg=self._seg_index, start=seg.start, end=max(seg.start + 1, end)
        )
        self._seg_index += 1
        self._seg = None
