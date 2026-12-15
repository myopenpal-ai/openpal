"""PCM handling for dictation: decode, downmix, resample, buffer and frame.

Everything downstream of this module works on ``float32`` mono samples at
``SAMPLE_RATE`` (16 kHz), which is what both Whisper and the VAD expect. No
PyAV and no scipy are involved: the app sends us raw PCM it captured itself, so
a WAV container decode is the stdlib's ``wave`` module plus numpy, and the
resampler is a windowed-sinc lowpass followed by linear interpolation.

Deliberately dependency-free: PyAV is the one native wheel in this plugin's
dependency tree that keeps breaking (faster-whisper 1.2.1 x PyAV 19, OpenPal
#186), so nothing in the dictation path touches it.
"""

from __future__ import annotations

import io
import math
import wave

import numpy as np

# What Whisper (and our Silero VAD) want. The app may capture at any rate; we
# convert here, once, so every module below only ever sees 16 kHz.
SAMPLE_RATE = 16000

# Silero v5/v6 take 512-sample (32 ms) frames at 16 kHz.
FRAME_SAMPLES = 512


# ---------------------------------------------------------------------------
# Decoding
# ---------------------------------------------------------------------------

def decode_pcm(data: bytes, fmt: str = "pcm_s16le") -> np.ndarray:
    """Decode one binary frame into interleaved ``float32`` samples in [-1, 1].

    ``pcm_s16le`` is what the Rust side sends (``cpal`` capture, downmixed to
    i16); ``pcm_f32le`` is accepted so a future capture path needs no protocol
    change. Raises ValueError on an unknown format.
    """
    fmt = (fmt or "pcm_s16le").lower()
    if fmt in ("pcm_s16le", "s16le", "int16"):
        return np.frombuffer(data, dtype="<i2").astype(np.float32) / 32768.0
    if fmt in ("pcm_f32le", "f32le", "float32"):
        return np.frombuffer(data, dtype="<f4").astype(np.float32)
    raise ValueError(f"unsupported audio format: {fmt!r}")


def to_mono(samples: np.ndarray, channels: int) -> np.ndarray:
    """Average an interleaved channel stream down to mono."""
    channels = int(channels or 1)
    if channels <= 1:
        return np.asarray(samples, dtype=np.float32).reshape(-1)
    usable = samples.size - (samples.size % channels)
    if usable != samples.size:
        samples = samples[:usable]
    return samples.reshape(-1, channels).mean(axis=1, dtype=np.float32)


def wav_to_float32(blob: bytes, dst_rate: int = SAMPLE_RATE) -> np.ndarray:
    """Decode a 16-bit PCM WAV into mono ``float32`` at ``dst_rate``.

    This is the ``/transcribe`` path (whole-file dictation, the CLI and the
    setup self-test). ``audio.rs`` always writes 16-bit PCM, so anything else
    is a caller bug worth a clear message rather than a guess.
    """
    with wave.open(io.BytesIO(blob), "rb") as w:
        width = w.getsampwidth()
        if width != 2:
            raise ValueError(f"expected 16-bit PCM, got {width * 8}-bit")
        channels = w.getnchannels()
        rate = w.getframerate()
        raw = w.readframes(w.getnframes())
    mono = to_mono(np.frombuffer(raw, dtype="<i2").astype(np.float32) / 32768.0, channels)
    resampler = Resampler(rate, dst_rate)
    out = np.concatenate([resampler.process(mono), resampler.flush()])
    # `flush` pads the filter, which can overshoot by a sample or two; the
    # decoded file should be exactly the input duration.
    return out[: int(round(mono.size * dst_rate / rate))]


# ---------------------------------------------------------------------------
# Resampling
# ---------------------------------------------------------------------------

class Resampler:
    """Stateful sample-rate conversion, numpy only.

    A Kaiser-windowed sinc lowpass (cut just under the lower of the two
    Nyquist frequencies) removes the content that would otherwise fold back,
    then linear interpolation lands on the output grid. Linear interpolation is
    honest here *because* of that lowpass: the signal is band-limited to the
    output Nyquist before it is interpolated, so the error is far below the
    noise floor of anything a microphone captured.

    State (filter history and the output phase) is carried across calls, so
    feeding the stream in arbitrary chunks gives the same samples as one big
    call — that is what makes it usable for live audio.
    """

    def __init__(self, src_rate: int, dst_rate: int = SAMPLE_RATE):
        if src_rate <= 0 or dst_rate <= 0:
            raise ValueError(f"bad sample rates: {src_rate} -> {dst_rate}")
        self.src_rate = int(src_rate)
        self.dst_rate = int(dst_rate)
        self.ratio = self.dst_rate / self.src_rate
        # Both are meaningless in passthrough mode (no filtering, no output
        # grid), but keeping them set means no attribute is ever half-born.
        self._n_in = 0      # input samples received so far (absolute)
        self._next_out = 0  # next output sample index not yet emitted
        if src_rate == dst_rate:
            self._passthrough = True
            return
        self._passthrough = False

        # Decimation factor relative to the source rate decides how sharp the
        # lowpass has to be, and therefore how many taps it needs.
        decim = max(1.0, self.src_rate / self.dst_rate)
        taps = 2 * int(8 * decim) + 1  # odd, so the filter has a centre tap
        # 0.9 keeps the transition band inside the passband edge.
        cutoff = 0.5 * min(1.0, self.dst_rate / self.src_rate) * 0.9
        n = np.arange(taps) - (taps - 1) / 2
        kernel = 2 * cutoff * np.sinc(2 * cutoff * n) * np.kaiser(taps, 8.0)
        kernel /= kernel.sum()
        self._kernel = kernel.astype(np.float32)
        self._half = (taps - 1) // 2
        # Filter history: without it, every chunk boundary would clip the
        # window of the next few outputs and the stream would tick. `taps`
        # samples (not `taps - 1`) make consecutive windows share one sample,
        # so the output grid stays gapless even when the ratio is not 1.
        self._hist = np.zeros(taps, dtype=np.float32)

    def process(self, samples: np.ndarray) -> np.ndarray:
        x = np.asarray(samples, dtype=np.float32).reshape(-1)
        if x.size == 0:
            return x
        if self._passthrough:
            return x

        padded = np.concatenate([self._hist, x])
        # `valid` output i is the filter centred on input sample `start + i`;
        # the kept history makes consecutive calls cover contiguous input
        # ranges, so no output is ever skipped or repeated.
        filtered = np.convolve(padded, self._kernel, mode="valid")
        start = self._n_in - self._hist.size + self._half
        self._n_in += x.size
        self._hist = padded[-self._kernel.size:].copy()

        if filtered.size < 2:
            return np.empty(0, dtype=np.float32)

        # Output sample k sits at input time k / ratio. Only the outputs whose
        # interpolation window is fully inside `filtered` can be produced now;
        # the rest wait for the next chunk (that is what `_next_out` tracks).
        first = max(self._next_out, int(math.ceil(start * self.ratio)))
        last = int(math.floor((start + filtered.size - 1) * self.ratio))
        if last < first:
            return np.empty(0, dtype=np.float32)

        positions = np.arange(first, last + 1, dtype=np.float64) / self.ratio - start
        lower = np.floor(positions).astype(np.int64)
        np.clip(lower, 0, filtered.size - 1, out=lower)
        upper = np.minimum(lower + 1, filtered.size - 1)
        frac = (positions - lower).astype(np.float32)
        self._next_out = last + 1
        return ((1.0 - frac) * filtered[lower] + frac * filtered[upper]).astype(np.float32)

    def flush(self) -> np.ndarray:
        """The tail of outputs still waiting on future samples.

        Streaming never needs it (the last half-millisecond of a dictation is
        not speech); whole-file decoding does, so the result is exactly
        ``len(input) * ratio`` samples.
        """
        if self._passthrough:
            return np.empty(0, dtype=np.float32)
        return self.process(np.zeros(self._hist.size, dtype=np.float32))


# ---------------------------------------------------------------------------
# Buffering and framing
# ---------------------------------------------------------------------------

class RingBuffer:
    """A bounded, append-only sample buffer addressable by absolute index.

    Kept as a list of chunks so appending a frame stays O(frame) — the
    dictation session appends ~10 frames a second for minutes at a time.
    """

    def __init__(self, keep_seconds: float, sample_rate: int = SAMPLE_RATE):
        self._keep = max(1, int(keep_seconds * sample_rate))
        self._chunks: list[np.ndarray] = []
        self._first = 0  # absolute index of self._chunks[0][0]
        self._end = 0

    def __len__(self) -> int:
        return self._end - self._first

    @property
    def end(self) -> int:
        """Absolute index one past the last sample (the stream's length)."""
        return self._end

    def append(self, samples: np.ndarray) -> None:
        x = np.asarray(samples, dtype=np.float32).reshape(-1)
        if x.size == 0:
            return
        self._chunks.append(x)
        self._end += x.size
        self._trim()

    def _trim(self) -> None:
        excess = (self._end - self._first) - self._keep
        if excess <= 0:
            return
        while self._chunks and excess > 0:
            head = self._chunks[0]
            if head.size <= excess:
                self._chunks.pop(0)
                self._first += head.size
                excess -= head.size
            else:
                self._chunks[0] = head[excess:]
                self._first += excess
                excess = 0

    def clear(self) -> None:
        self._chunks.clear()
        self._first = self._end

    def get(self, start: int, end: int) -> np.ndarray:
        """Samples in the absolute range ``[start, end)``, clamped to what is
        still buffered."""
        start = max(int(start), self._first)
        end = min(int(end), self._end)
        if end <= start:
            return np.empty(0, dtype=np.float32)
        out = np.empty(end - start, dtype=np.float32)
        pos = self._first
        written = 0
        for chunk in self._chunks:
            chunk_end = pos + chunk.size
            if chunk_end <= start:
                pos = chunk_end
                continue
            if pos >= end:
                break
            lo = max(0, start - pos)
            hi = min(chunk.size, end - pos)
            take = hi - lo
            out[written:written + take] = chunk[lo:hi]
            written += take
            pos = chunk_end
        return out[:written]


class Framer:
    """Cuts a float stream into fixed-size frames, carrying the remainder."""

    def __init__(self, frame_samples: int = FRAME_SAMPLES):
        self.frame_samples = frame_samples
        self._rest = np.empty(0, dtype=np.float32)

    @property
    def pending(self) -> int:
        """Samples held back from the last `push` (its incomplete last frame).

        A caller that tracks absolute positions needs this: the frames a
        `push` returns start `pending` samples *before* the chunk it was given.
        """
        return self._rest.size

    def push(self, samples: np.ndarray) -> list[np.ndarray]:
        buf = np.concatenate([self._rest, np.asarray(samples, dtype=np.float32).reshape(-1)])
        n = self.frame_samples
        full = buf.size - (buf.size % n)
        frames = [buf[i:i + n] for i in range(0, full, n)]
        self._rest = buf[full:]
        return frames

    def reset(self) -> None:
        self._rest = np.empty(0, dtype=np.float32)


def rms(samples: np.ndarray) -> float:
    """Root-mean-square level in [0, 1] (for the UI's input meter)."""
    x = np.asarray(samples, dtype=np.float32).reshape(-1)
    if x.size == 0:
        return 0.0
    return float(np.sqrt(np.mean(np.square(x))))
