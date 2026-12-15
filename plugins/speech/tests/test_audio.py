"""Unit tests for the PCM layer: decoding, resampling, buffering, framing.

No models, no network, no PyAV — that is the point of `openpal_speech.audio`.
"""

from __future__ import annotations

import io
import wave

import numpy as np
import pytest

from openpal_speech import audio

SR = audio.SAMPLE_RATE


# --- decoding --------------------------------------------------------------

def test_decode_pcm_s16_roundtrip():
    samples = np.array([0, 16384, -16384, 32767, -32768], dtype="<i2")
    decoded = audio.decode_pcm(samples.tobytes())
    assert decoded.dtype == np.float32
    assert decoded[0] == 0.0
    assert decoded[1] == pytest.approx(0.5)
    assert decoded[4] == pytest.approx(-1.0)


def test_decode_pcm_f32():
    decoded = audio.decode_pcm(np.array([0.25, -0.25], dtype="<f4").tobytes(), "pcm_f32le")
    assert decoded.tolist() == [0.25, -0.25]


def test_decode_pcm_rejects_unknown_format():
    with pytest.raises(ValueError):
        audio.decode_pcm(b"\x00\x00", "pcm_s8")


def test_to_mono_averages_channels():
    stereo = np.array([1.0, -1.0, 0.5, 0.5], dtype=np.float32)
    assert audio.to_mono(stereo, 2).tolist() == [0.0, 0.5]


def test_to_mono_ignores_a_short_trailing_sample():
    # A dropped sample mid-stream must not shift every later frame.
    stereo = np.array([1.0, 1.0, 0.0, 0.0, 0.7], dtype=np.float32)
    assert audio.to_mono(stereo, 2).tolist() == [1.0, 0.0]


# --- resampling ------------------------------------------------------------

def _tone(seconds: float, freq: float, rate: int, amplitude: float = 0.5) -> np.ndarray:
    t = np.arange(int(seconds * rate), dtype=np.float32) / rate
    return (amplitude * np.sin(2 * np.pi * freq * t)).astype(np.float32)


def test_resampler_passthrough_keeps_samples():
    x = _tone(0.1, 440, SR)
    assert np.array_equal(audio.Resampler(SR, SR).process(x), x)


@pytest.mark.parametrize("src_rate", [48000, 44100, 32000, 8000])
def test_resampler_output_length_matches_ratio(src_rate):
    x = _tone(0.5, 440, src_rate)
    resampler = audio.Resampler(src_rate, SR)
    out = np.concatenate([resampler.process(x), resampler.flush()])
    expected = len(x) * SR / src_rate
    # Without `flush` the last few samples wait on audio that never arrives;
    # `wav_to_float32` trims to the exact duration.
    assert abs(out.size - expected) <= 20


def test_resampler_keeps_a_passband_tone():
    x = _tone(1.0, 1000, 48000)
    resampler = audio.Resampler(48000, SR)
    out = np.concatenate([resampler.process(x), resampler.flush()])
    # Ignore the filter's start-up transient.
    steady = out[SR // 10:]
    freqs = np.fft.rfftfreq(steady.size, 1 / SR)
    peak = float(freqs[int(np.argmax(np.abs(np.fft.rfft(steady))))])
    assert peak == pytest.approx(1000, abs=2)
    # The tone survives at roughly its original amplitude.
    assert audio.rms(steady) == pytest.approx(0.5 / np.sqrt(2), rel=0.1)


def test_resampler_rejects_content_above_the_new_nyquist():
    # 12 kHz does not exist at 16 kHz; before the lowpass it would fold to 4 kHz.
    x = _tone(1.0, 12000, 48000)
    resampler = audio.Resampler(48000, SR)
    out = np.concatenate([resampler.process(x), resampler.flush()])
    assert audio.rms(out[SR // 5:]) < 0.01
    # ... and a tone that must survive is ~3 orders of magnitude louder.
    resampler = audio.Resampler(48000, SR)
    kept = np.concatenate([resampler.process(_tone(1.0, 1000, 48000)), resampler.flush()])
    assert audio.rms(kept[SR // 5:]) > 0.3


@pytest.mark.parametrize("src_rate", [48000, 44100, 32000])
def test_resampler_is_chunk_invariant(src_rate):
    # Live audio arrives in arbitrary frame sizes; the output must not depend
    # on where those boundaries land (a seam every chunk would be audible
    # as a click, and would make the VAD's frames useless).
    x = _tone(0.5, 300, src_rate)
    whole_resampler = audio.Resampler(src_rate, SR)
    whole = np.concatenate([whole_resampler.process(x), whole_resampler.flush()])
    chunked = audio.Resampler(src_rate, SR)
    pieces = [chunked.process(x[i:i + 777]) for i in range(0, len(x), 777)]
    joined = np.concatenate(pieces + [chunked.flush()])
    assert joined.size == whole.size
    assert np.allclose(joined, whole, atol=1e-6)


def test_resampler_handles_empty_input():
    assert audio.Resampler(48000, SR).process(np.empty(0, dtype=np.float32)).size == 0


def test_resampler_rejects_bad_rates():
    with pytest.raises(ValueError):
        audio.Resampler(0, SR)


# --- WAV decoding ----------------------------------------------------------

def _wav(samples: np.ndarray, rate: int, channels: int = 1, width: int = 2) -> bytes:
    buf = io.BytesIO()
    with wave.open(buf, "wb") as w:
        w.setnchannels(channels)
        w.setsampwidth(width)
        w.setframerate(rate)
        w.writeframes(samples.tobytes())
    return buf.getvalue()


def test_wav_to_float32_downmixes_and_resamples():
    left_right = np.zeros((4800, 2), dtype="<i2")
    left_right[:, 0] = 16384
    left_right[:, 1] = 16384
    decoded = audio.wav_to_float32(_wav(left_right.reshape(-1), 48000, channels=2))
    assert decoded.dtype == np.float32
    assert decoded.size == pytest.approx(1600, abs=2)
    assert np.mean(decoded[100:]) == pytest.approx(0.5, abs=0.01)


def test_wav_to_float32_rejects_non_16_bit():
    with pytest.raises(ValueError, match="16-bit"):
        audio.wav_to_float32(_wav(np.zeros(10, dtype=np.uint8), 16000, width=1))


# --- buffering and framing -------------------------------------------------

def test_ring_buffer_keeps_the_tail_and_answers_by_absolute_index():
    buf = audio.RingBuffer(keep_seconds=0.1)  # 1600 samples
    buf.append(np.arange(1000, dtype=np.float32))
    buf.append(np.arange(1000, 2000, dtype=np.float32))
    assert buf.end == 2000
    assert len(buf) == 1600                      # trimmed to the cap
    assert buf.get(1900, 2000).tolist() == [1900.0 + i for i in range(100)]
    # A range that fell out of the buffer is clamped, not an error.
    assert buf.get(0, 10).size == 0


def test_ring_buffer_get_spans_chunks():
    buf = audio.RingBuffer(keep_seconds=10)
    buf.append(np.ones(5, dtype=np.float32))
    buf.append(np.full(5, 2.0, dtype=np.float32))
    assert buf.get(3, 7).tolist() == [1.0, 1.0, 2.0, 2.0]


def test_framer_carries_the_remainder():
    framer = audio.Framer(4)
    frames = framer.push(np.arange(10, dtype=np.float32))
    assert [f.tolist() for f in frames] == [[0, 1, 2, 3], [4, 5, 6, 7]]
    assert framer.push(np.arange(10, 12, dtype=np.float32))[0].tolist() == [8, 9, 10, 11]


def test_rms():
    assert audio.rms(np.zeros(10, dtype=np.float32)) == 0.0
    assert audio.rms(np.ones(10, dtype=np.float32)) == pytest.approx(1.0)
    assert audio.rms(np.empty(0, dtype=np.float32)) == 0.0
