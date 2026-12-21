"""Real model, real audio: the guard against an incompatible dependency set.

Excluded from the default run (`pytest.ini` sets `-m "not model"`) because it
downloads the `tiny` model — the CI `speech` job runs it as its own step, which
is what would have caught faster-whisper 1.2.1 x PyAV 19 (OpenPal #186) before
it reached anyone's microphone.
"""

from __future__ import annotations

import io
import wave

import numpy as np
import pytest

from openpal_speech import audio, stt
from openpal_speech.config import Config

pytestmark = pytest.mark.model


def _silent_wav(seconds: float = 1.0, rate: int = 16000) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(rate)
        w.writeframes(b"\x00\x00" * int(seconds * rate))
    return buf.getvalue()


@pytest.fixture(scope="module")
def cfg(tmp_path_factory):
    # `tiny` keeps the download small; the point of this test is the decode
    # path, not transcription quality.
    return Config(data_dir=str(tmp_path_factory.mktemp("speech-model")), whisper_model="tiny")


def test_faster_whisper_can_decode_audio_with_pinned_av(tmp_path):
    """Probe the real faster-whisper -> PyAV decode path.

    PyAV 19 removed `av.open(metadata_errors=...)`, which faster-whisper 1.2.1
    still passed, so every real decode raised `TypeError` (OpenPal #186). Call
    `decode_audio` directly instead of hard-coding a PyAV major: as soon as a
    faster-whisper release supports the pinned PyAV, this passes again.
    """
    fw_audio = pytest.importorskip("faster_whisper.audio")
    probe = tmp_path / "probe.wav"
    probe.write_bytes(_silent_wav(seconds=0.1))
    decoded = fw_audio.decode_audio(str(probe))
    assert decoded.size > 0


def test_whole_file_transcription_never_touches_pyav(cfg, monkeypatch):
    # faster-whisper only decodes through PyAV when it is handed a path or a
    # file object; we hand it an array. Prove it by making the container decode
    # explode if anything ever reaches for it.
    from faster_whisper import audio as fw_audio

    def boom(*_args, **_kwargs):
        raise AssertionError("dictation must not decode through PyAV")

    monkeypatch.setattr(fw_audio, "decode_audio", boom)

    text = stt.transcribe(cfg, _silent_wav())
    assert isinstance(text, str)

    result = stt.transcribe_array(cfg, np.zeros(16000, dtype=np.float32), language="en")
    assert isinstance(result.text, str)
    assert result.language.lower().startswith("en")


def test_wav_decoding_is_ours_and_handles_any_capture_rate(cfg, monkeypatch):
    from faster_whisper import audio as fw_audio

    monkeypatch.setattr(
        fw_audio, "decode_audio", lambda *a, **k: (_ for _ in ()).throw(AssertionError("no PyAV"))
    )
    # 48 kHz is what a Mac microphone actually hands us; dictation must land on
    # Whisper's 16 kHz grid without a container decode.
    wav48 = _silent_wav(seconds=1.0, rate=48000)
    decoded = audio.wav_to_float32(wav48)
    assert decoded.size == audio.SAMPLE_RATE
    assert np.allclose(decoded, 0.0)
