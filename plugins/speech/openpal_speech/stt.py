"""Speech-to-text with faster-whisper.

One model, loaded lazily on first use (so the service can report healthy
immediately on start) and cached for the process lifetime. Both the streaming
dictation path and the whole-file ``/transcribe`` endpoint go through it — the
mono-model rule in AGENTS.md: no second, smaller model for partials.

Audio arrives as a numpy array, never as a file: faster-whisper only reaches
for PyAV when the input is a path or a file object, and PyAV is the one native
wheel whose API keeps moving under us (faster-whisper 1.2.1 x PyAV 19, OpenPal
#186). Keeping it out of the path means a future PyAV bump cannot break
dictation again.
"""

from __future__ import annotations

import sys
import threading
from dataclasses import dataclass

import numpy as np

from . import audio as audio_mod
from .config import Config

_model = None
_lock = threading.Lock()


def _log(msg: str) -> None:
    print(f"[stt] {msg}", file=sys.stderr, flush=True)


@dataclass
class Transcript:
    text: str
    language: str
    avg_logprob: float
    no_speech_prob: float


def get_model(cfg: Config):
    """Load (once) and return the WhisperModel."""
    global _model
    if _model is None:
        with _lock:
            if _model is None:
                from faster_whisper import WhisperModel  # heavy import, defer it

                _log(f"loading whisper '{cfg.whisper_model}' (int8, cpu)…")
                _model = WhisperModel(
                    cfg.whisper_model,
                    device="cpu",
                    compute_type="int8",
                    download_root=cfg.whisper_dir,
                    # Dictation shares the CPU with llama-server; four threads is
                    # the point where a partial decode stops getting faster and
                    # starts starving the model that is answering the user.
                    cpu_threads=4,
                )
                _log("whisper ready")
    return _model


def _bounded_tokens(duration_s: float) -> int:
    """Cap the decoder's token budget for a short window.

    Left unbounded, Whisper can spend its whole 448-token budget inventing text
    on a two-second fragment. Speech runs at roughly 2-3 tokens a second plus
    timestamps, so this is generous while still stopping a runaway.
    """
    return int(min(448, max(16, 12 + duration_s * 12)))


def transcribe_array(
    cfg: Config,
    samples: np.ndarray,
    *,
    language: str | None = None,
    beam_size: int = 1,
    without_timestamps: bool = True,
    hotwords: str | None = None,
) -> Transcript:
    """Transcribe mono float32 audio at 16 kHz."""
    audio = np.asarray(samples, dtype=np.float32).reshape(-1)
    lang = (language or "").strip()
    if lang in ("", "auto", "none"):
        lang = None
    if audio.size == 0:
        return Transcript(text="", language=lang or "", avg_logprob=0.0, no_speech_prob=1.0)

    model = get_model(cfg)
    segments, info = model.transcribe(
        audio,
        language=lang,
        task="transcribe",
        beam_size=max(1, int(beam_size)),
        # Our own VAD already handed us a speech-only span.
        vad_filter=False,
        # Without this, a segment can be decoded against its own earlier
        # partial output and loop.
        condition_on_previous_text=False,
        without_timestamps=without_timestamps,
        max_new_tokens=_bounded_tokens(audio.size / audio_mod.SAMPLE_RATE),
        hotwords=(hotwords or None),
    )
    # `segments` is a generator; the decodes happen as it is consumed.
    collected = list(segments)
    text = "".join(seg.text for seg in collected).strip()
    if collected:
        avg_logprob = sum(seg.avg_logprob for seg in collected) / len(collected)
        no_speech_prob = max(seg.no_speech_prob for seg in collected)
    else:
        avg_logprob, no_speech_prob = 0.0, 1.0
    return Transcript(
        text=text,
        language=getattr(info, "language", None) or (lang or ""),
        avg_logprob=float(avg_logprob),
        no_speech_prob=float(no_speech_prob),
    )


def transcribe(cfg: Config, wav_bytes: bytes, language: str | None = None) -> str:
    """Whole-file dictation (``POST /transcribe``) and the CLI.

    Kept in the module so the service tests can stub it, and kept WAV-shaped
    because that is what the app and the developer tools send.
    """
    if not wav_bytes:
        return ""
    samples = audio_mod.wav_to_float32(wav_bytes)
    return transcribe_array(cfg, samples, language=language).text


def make_transcriber(cfg: Config):
    """The callable a ``StreamingSession`` drives.

    Partials want speed (one beam, no timestamps); finals want the best text we
    can afford (wider beam) and may be biased with the session's hotwords.
    """

    def run(samples: np.ndarray, kind: str, language: str | None) -> Transcript:
        settings = cfg.stream
        if kind == "final":
            return transcribe_array(
                cfg,
                samples,
                language=language,
                beam_size=settings.final_beam_size,
                hotwords=settings.hotwords,
            )
        return transcribe_array(
            cfg,
            samples,
            language=language,
            beam_size=settings.partial_beam_size,
            without_timestamps=True,
        )

    return run


def _reset_for_tests() -> None:
    global _model
    _model = None
