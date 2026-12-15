"""End-to-end dictation over a real WebSocket, with the model stubbed.

Covers the wire contract in PROTOCOL.md (handshake, events, stop) and the two
failure paths the app depends on (a second session, a bad handshake).
"""

from __future__ import annotations

import json
from contextlib import contextmanager

import numpy as np
import pytest
from websockets.sync.client import connect

from openpal_speech import audio
from openpal_speech import server as server_mod
from openpal_speech.config import Config, StreamSettings
from openpal_speech.stt import Transcript

SR = audio.SAMPLE_RATE


def _pcm(x: np.ndarray) -> bytes:
    return (x * 32768.0).clip(-32768, 32767).astype("<i2").tobytes()


def _speech(seconds: float) -> bytes:
    t = np.arange(int(seconds * SR), dtype=np.float32) / SR
    return _pcm((0.3 * np.sin(2 * np.pi * 220 * t)).astype(np.float32))


@pytest.fixture()
def stream(monkeypatch, tmp_path):
    calls: list[tuple[str, int, str]] = []

    def fake_transcriber(_cfg):
        def run(samples, kind, language):
            calls.append((kind, int(samples.size), language))
            return Transcript(
                "hello there" if kind == "final" else "hello",
                language,
                -0.3,
                0.01,
            )

        return run

    monkeypatch.setattr(server_mod.stt, "make_transcriber", fake_transcriber)
    cfg = Config(data_dir=str(tmp_path))
    # VAD "off" keeps the test free of the ONNX model; the clip is short enough
    # that the whole of it is one segment either way.
    cfg.stream = StreamSettings(
        min_silence_ms=100,
        min_speech_ms=50,
        partial_interval_ms=80,
        partial_min_s=0.1,
        auto_stop_ms=0,
        vad="off",
    )
    server = server_mod.start_stream_server(cfg)
    try:
        yield f"ws://127.0.0.1:{server.port}/ws/stream", calls
    finally:
        server.stop()


@contextmanager
def _start(url, **overrides):
    hello = {
        "type": "start",
        "sample_rate": SR,
        "channels": 1,
        "format": "pcm_s16le",
        "language": "en",
        "auto_stop_ms": 0,
    }
    hello.update(overrides)
    with connect(url, open_timeout=5) as ws:
        ws.send(json.dumps(hello))
        ready = json.loads(ws.recv(timeout=5))
        assert ready["type"] == "ready"
        yield ws


def _collect_until_done(ws, limit: int = 40) -> list[dict]:
    events: list[dict] = []
    for _ in range(limit):
        event = json.loads(ws.recv(timeout=5))
        events.append(event)
        if event["type"] == "done":
            return events
    raise AssertionError(f"no done event; got {events}")


def test_stream_roundtrip_reports_ready_partials_final_and_done(stream):
    url, calls = stream
    with _start(url) as ws:
        ws.send(_speech(0.6))
        ws.send(json.dumps({"type": "stop"}))
        events = _collect_until_done(ws)

    kinds = [event["type"] for event in events]
    assert "final" in kinds
    assert kinds[-1] == "done"
    final = next(event for event in events if event["type"] == "final")
    assert final["text"] == "hello there"
    done = events[-1]
    assert done["reason"] == "stop"
    assert done["text"] == "hello there"
    # The model was told the session's language, and got real audio.
    assert calls and calls[-1][0] == "final" and calls[-1][2] == "en"
    assert calls[-1][1] > 0


def test_stream_emits_partial_text_while_speaking(stream):
    url, _ = stream
    with _start(url) as ws:
        ws.send(_speech(0.6))
        seen = []
        for _ in range(20):
            event = json.loads(ws.recv(timeout=5))
            seen.append(event["type"])
            if "partial" in seen:
                break
        assert "partial" in seen
        ws.send(json.dumps({"type": "stop"}))
        _collect_until_done(ws)


def test_stream_rejects_a_bad_handshake(stream):
    url, _ = stream
    with connect(url, open_timeout=5) as ws:
        ws.send(json.dumps({"type": "hello"}))
        event = json.loads(ws.recv(timeout=5))
    assert event["type"] == "error"


def test_stream_refuses_a_second_concurrent_session(stream):
    url, _ = stream
    with _start(url) as first:
        with connect(url, open_timeout=5) as second:
            second.send(json.dumps({"type": "start", "sample_rate": SR}))
            event = json.loads(second.recv(timeout=5))
            assert event["type"] == "error"
            assert "already" in event["message"]
        # The first session is untouched by the refusal.
        first.send(json.dumps({"type": "stop"}))
        assert _collect_until_done(first)[-1]["type"] == "done"


def test_stream_config_message_changes_the_language(stream):
    url, calls = stream
    with _start(url, language="fr") as ws:
        ws.send(json.dumps({"type": "config", "language": "en"}))
        ws.send(_speech(0.4))
        ws.send(json.dumps({"type": "stop"}))
        _collect_until_done(ws)
    assert calls and calls[-1][2] == "en"
