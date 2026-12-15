"""Voice activity detection for dictation.

Silero runs through ``onnxruntime`` on 512-sample (32 ms) frames at 16 kHz, and
the model file is the one **already shipped inside the faster-whisper wheel**
(``faster_whisper/assets/silero_vad_v6.onnx``), so dictation gains a real VAD
without a second download and without a new dependency — ``onnxruntime`` is
already a faster-whisper requirement.

A tiny adaptive-energy detector stays available as the fallback (and for
tests, where loading an ONNX session would be pointless).
"""

from __future__ import annotations

import os
import sys
from typing import Protocol

import numpy as np

from .audio import FRAME_SAMPLES


def _log(msg: str) -> None:
    print(f"[vad] {msg}", file=sys.stderr, flush=True)


class Vad(Protocol):
    frame_samples: int

    def process(self, frame: np.ndarray) -> float:
        """Speech probability (0..1) for one frame."""
        ...

    def reset(self) -> None: ...


class AlwaysSpeechVad:
    """Used when VAD is off: the segmenter then cuts on max length only."""

    frame_samples = FRAME_SAMPLES

    def process(self, frame: np.ndarray) -> float:
        return 1.0 if frame.size else 0.0

    def reset(self) -> None:
        pass


class EnergyVad:
    """RMS detector with an adaptive noise floor.

    Not as good as Silero on quiet speech (and it cannot tell a fan from a
    voice), but it costs nothing, has no native dependency, and keeps
    dictation working if the ONNX asset ever goes missing.
    """

    frame_samples = FRAME_SAMPLES

    def __init__(self, factor: float = 3.0, floor: float = 0.004):
        self.factor = factor
        self._floor = floor
        self._initialised = False

    def process(self, frame: np.ndarray) -> float:
        level = float(np.sqrt(np.mean(np.square(frame), dtype=np.float64))) if frame.size else 0.0
        if not self._initialised:
            self._floor = max(level, 1e-4)
            self._initialised = True
        speech = level > max(self._floor * self.factor, 0.008)
        if not speech:
            # Track the room while nobody is talking; never chase speech.
            self._floor = 0.98 * self._floor + 0.02 * level
            self._floor = max(self._floor, 1e-4)
        return 1.0 if speech else 0.0

    def reset(self) -> None:
        self._initialised = False


def bundled_model_path() -> str | None:
    """The Silero ONNX file that ships inside the faster-whisper wheel."""
    try:
        from faster_whisper.utils import get_assets_path

        path = os.path.join(get_assets_path(), "silero_vad_v6.onnx")
        return path if os.path.isfile(path) else None
    except Exception:  # pragma: no cover - faster-whisper always present in prod
        return None


class SileroVad:
    """Streaming Silero v5/v6 wrapper (1024-sample receptive field held as
    state, exactly what the model's ``h``/``c``/context inputs expect).

    ``faster_whisper.vad.SileroVADModel`` resets that state on every call,
    which is right for its batch use and wrong for a live stream, so we drive
    the session ourselves.
    """

    frame_samples = FRAME_SAMPLES
    _CONTEXT = 64  # samples of the previous frame the model wants alongside

    def __init__(self, model_path: str | None = None, threshold: float = 0.5):
        import onnxruntime  # heavy import, deferred

        path = model_path or bundled_model_path()
        if not path:
            raise FileNotFoundError("silero_vad_v6.onnx is not available")
        opts = onnxruntime.SessionOptions()
        # One thread each: dictation competes with llama-server for the CPU and
        # the VAD is a rounding error next to a Whisper decode.
        opts.inter_op_num_threads = 1
        opts.intra_op_num_threads = 1
        opts.enable_cpu_mem_arena = False
        opts.log_severity_level = 4
        self._session = onnxruntime.InferenceSession(
            path, providers=["CPUExecutionProvider"], sess_options=opts
        )
        self.threshold = threshold
        self.reset()

    def reset(self) -> None:
        self._h = np.zeros((1, 1, 128), dtype=np.float32)
        self._c = np.zeros((1, 1, 128), dtype=np.float32)
        self._context = np.zeros(self._CONTEXT, dtype=np.float32)

    def process(self, frame: np.ndarray) -> float:
        x = np.asarray(frame, dtype=np.float32).reshape(-1)
        if x.size != self.frame_samples:
            raise ValueError(f"silero wants {self.frame_samples} samples, got {x.size}")
        batch = np.concatenate([self._context, x]).reshape(1, -1)
        probs, self._h, self._c = self._session.run(
            None, {"input": batch, "h": self._h, "c": self._c}
        )
        self._context = x[-self._CONTEXT:].copy()
        return float(np.asarray(probs).reshape(-1)[0])


def build_vad(name: str = "silero", threshold: float = 0.5) -> Vad:
    """Build the configured detector, degrading to energy when Silero cannot
    load (a missing asset must never take dictation down with it)."""
    name = (name or "silero").lower()
    if name == "off":
        return AlwaysSpeechVad()
    if name == "energy":
        return EnergyVad()
    try:
        return SileroVad(threshold=threshold)
    except Exception as exc:  # pragma: no cover - depends on the install
        _log(f"silero unavailable ({exc}); falling back to the energy detector")
        return EnergyVad()
