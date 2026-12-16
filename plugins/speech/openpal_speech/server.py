"""The servers the Rust app drives (PROTOCOL.md).

Two listeners, one process, both loopback-only:

  * the **framework port** (``--port``) — a stdlib ``ThreadingHTTPServer`` with
    the original HTTP API: ``/healthz``, ``/transcribe``, ``/speak``,
    ``/voices``, ``/voices/download``, plus ``/stream-port``.
  * a **second loopback port** (ephemeral, advertised by ``/stream-port``) —
    the dictation WebSocket, ``/ws/stream``.

Why two ports instead of one: ``websockets``' ``process_request`` hook only sees
the upgrade request, not a request body, so the POST endpoints (a megabyte of
WAV to ``/transcribe``, a synthesis request to ``/speak``) cannot live behind
``websockets.serve`` at all. Keeping them on the stdlib server also keeps them
thread-per-request, so a slow Piper synthesis or a first-use model load can
never stall the health poll or an in-flight dictation — an asyncio rewrite would
have made every blocking call a latent freeze. The web-search plugin already
runs its SearXNG sidecar on a second loopback port, so this is the established
shape here.

Models load lazily on first use, so ``/healthz`` is ready as soon as the socket
is bound. Errors return a JSON ``{"error": "..."}`` with a 4xx/5xx status; the
Rust app turns those into a user-safe sentence.
"""

from __future__ import annotations

import asyncio
import json
import sys
import threading
import traceback
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

from websockets.asyncio.server import ServerConnection, serve as ws_serve
from websockets.exceptions import ConnectionClosed

from . import stt, tts, voices
from .config import Config
from .stream import StreamingSession

# Cap a single request body (a minute of 48 kHz 16-bit mono is ~5.5 MB; allow
# generous headroom but reject absurd bodies).
_MAX_BODY = 64 * 1024 * 1024

# One decode at a time per process, deliberately: dictation shares the CPU with
# llama-server, and queueing partials behind each other only makes the text
# later, never better.
_EXECUTOR = ThreadPoolExecutor(max_workers=1, thread_name_prefix="openpal-stt")

# How long a session may go without a single frame before we wrap it up.
_IDLE_TIMEOUT_S = 60
# How long a client may take to send its `start` message.
_HANDSHAKE_TIMEOUT_S = 10

_active_sessions = 0
_active_lock = threading.Lock()


def _log(msg: str) -> None:
    print(f"[service] {msg}", file=sys.stderr, flush=True)


# ---------------------------------------------------------------------------
# HTTP API (framework port)
# ---------------------------------------------------------------------------

def make_handler(cfg: Config, stream_port: int | None = None):
    class Handler(BaseHTTPRequestHandler):
        # Silence the default per-request stderr spam; we log what we care about.
        def log_message(self, *args):  # noqa: ANN001, D401
            return

        def _send(self, code: int, ctype: str, body: bytes) -> None:
            self.send_response(code)
            self.send_header("Content-Type", ctype)
            self.send_header("Content-Length", str(len(body)))
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(body)

        def _json(self, code: int, obj: dict) -> None:
            self._send(code, "application/json", json.dumps(obj).encode("utf-8"))

        def _read_body(self) -> bytes:
            length = int(self.headers.get("Content-Length") or 0)
            if length <= 0:
                return b""
            if length > _MAX_BODY:
                raise ValueError("request body too large")
            return self.rfile.read(length)

        def do_GET(self):  # noqa: N802
            path = self.path.split("?", 1)[0]
            try:
                if path == "/healthz":
                    self._json(200, {"status": "ok", "stream_port": stream_port})
                elif path == "/stream-port":
                    # The app reads this once per dictation to find the
                    # WebSocket listener (a fresh port every service start).
                    if stream_port is None:
                        self._json(503, {"error": "dictation stream is not ready"})
                    else:
                        self._json(200, {"port": stream_port})
                elif path == "/voices":
                    self._json(200, {"voices": voices.list_voices(cfg)})
                else:
                    self._json(404, {"error": "not found"})
            except Exception as exc:  # one JSON error per request; never crash.
                traceback.print_exc()
                _log(f"{path} failed: {exc}")
                self._json(500, {"error": str(exc)})

        def do_POST(self):  # noqa: N802
            path = self.path.split("?", 1)[0]
            try:
                body = self._read_body()
                if path == "/transcribe":
                    text = stt.transcribe(cfg, body)
                    self._json(200, {"text": text})
                elif path == "/speak":
                    req = json.loads(body.decode("utf-8")) if body else {}
                    wav = tts.synthesize(
                        cfg,
                        req.get("text", ""),
                        req.get("voice"),
                        length_scale=req.get("length_scale"),
                        noise_scale=req.get("noise_scale"),
                        noise_w=req.get("noise_w"),
                        sentence_silence=req.get("sentence_silence"),
                    )
                    self._send(200, "audio/wav", wav)
                elif path == "/voices/download":
                    req = json.loads(body.decode("utf-8")) if body else {}
                    voices.download_voice(cfg, req.get("voice", ""))
                    self._json(200, {"voices": voices.list_voices(cfg)})
                else:
                    self._json(404, {"error": "not found"})
            except Exception as exc:  # one JSON error per request; never crash.
                traceback.print_exc()
                _log(f"{path} failed: {exc}")
                self._json(500, {"error": str(exc)})

    return Handler


# ---------------------------------------------------------------------------
# Dictation WebSocket (second loopback port)
# ---------------------------------------------------------------------------

async def _send(conn: ServerConnection, event: dict) -> None:
    try:
        await conn.send(json.dumps(event))
    except ConnectionClosed:  # the app went away; the session is done anyway
        pass


async def _drain_jobs(conn: ServerConnection, session: StreamingSession) -> None:
    loop = asyncio.get_running_loop()
    while True:
        job = session.next_job()
        if job is None:
            return
        try:
            result = await loop.run_in_executor(_EXECUTOR, session.run_job, job)
        except Exception as exc:  # a failed decode must not kill the session
            traceback.print_exc()
            _log(f"{job.kind} decode failed: {exc}")
            for event in session.apply(job, None):
                await _send(conn, event)
            continue
        for event in session.apply(job, result):
            await _send(conn, event)


def _make_session(cfg: Config, hello: dict) -> StreamingSession:
    settings = cfg.stream
    auto_stop = hello.get("auto_stop_ms", hello.get("autoStopMs"))
    return StreamingSession(
        stt.make_transcriber(cfg),
        settings,
        sample_rate=int(hello.get("sample_rate") or hello.get("sampleRate") or 16000),
        channels=int(hello.get("channels") or 1),
        fmt=hello.get("format") or "pcm_s16le",
        language=hello.get("language") or settings.language,
        auto_stop_ms=None if auto_stop is None else int(auto_stop),
    )


async def _run_session(conn: ServerConnection, cfg: Config) -> None:
    """One connection, from `start` to `done`; always closed at the end."""
    try:
        await _serve_session(conn, cfg)
    except Exception as exc:  # a bug here must not leak the connection
        traceback.print_exc()
        _log(f"dictation session failed: {exc}")
        await _send(conn, {"type": "error", "message": "Dictation stopped unexpectedly."})
    finally:
        try:
            await conn.close()
        except Exception:
            pass


async def _serve_session(conn: ServerConnection, cfg: Config) -> None:
    global _active_sessions
    try:
        first = await asyncio.wait_for(conn.recv(), timeout=_HANDSHAKE_TIMEOUT_S)
    except (asyncio.TimeoutError, ConnectionClosed):
        return
    try:
        hello = json.loads(first) if isinstance(first, (str, bytes, bytearray)) else {}
        if not isinstance(hello, dict) or hello.get("type") != "start":
            raise ValueError("expected a start message")
    except Exception as exc:
        await _send(conn, {"type": "error", "message": f"bad handshake: {exc}"})
        return

    limit = max(1, int(cfg.stream.max_sessions))
    with _active_lock:
        if _active_sessions >= limit:
            busy = True
        else:
            busy = False
            _active_sessions += 1
    if busy:
        await _send(conn, {"type": "error", "message": "another dictation is already running"})
        return

    session: StreamingSession | None = None
    try:
        session = _make_session(cfg, hello)
        _log(
            f"dictation: {session.language} @ {hello.get('sample_rate')} Hz, "
            f"{hello.get('channels')} ch"
        )
        await _send(
            conn,
            {
                "type": "ready",
                "model": cfg.whisper_model,
                "language": session.language,
                "sample_rate": 16000,
            },
        )

        while True:
            try:
                message = await asyncio.wait_for(conn.recv(), timeout=_IDLE_TIMEOUT_S)
            except asyncio.TimeoutError:
                _log("dictation: no audio for too long, finishing")
                session.request_finish("timeout")
                await _drain_jobs(conn, session)
                break
            except ConnectionClosed:
                break

            if isinstance(message, (bytes, bytearray)):
                for event in session.feed(bytes(message)):
                    await _send(conn, event)
            else:
                try:
                    command = json.loads(message)
                except (TypeError, ValueError):
                    command = {}
                kind = command.get("type") if isinstance(command, dict) else None
                if kind == "stop":
                    session.request_finish("stop")
                elif kind == "flush":
                    session.flush_segment()
                elif kind == "config":
                    session.set_language(command.get("language"))

            await _drain_jobs(conn, session)
            if session.finished():
                break

        done = session.done_event()
        if done is not None:
            await _send(conn, done)
    finally:
        with _active_lock:
            _active_sessions -= 1


class StreamServer:
    """The dictation WebSocket listener, running on its own event loop."""

    def __init__(self, port: int, server, loop: asyncio.AbstractEventLoop, thread: threading.Thread):
        self.port = port
        self._server = server
        self._loop = loop
        self._thread = thread

    def stop(self) -> None:
        async def _close():
            self._server.close()
            await self._server.wait_closed()

        try:
            asyncio.run_coroutine_threadsafe(_close(), self._loop).result(5)
        except Exception:  # already gone, or never started
            pass
        self._loop.call_soon_threadsafe(self._loop.stop)
        self._thread.join(5)


def start_stream_server(cfg: Config, host: str = "127.0.0.1") -> StreamServer:
    """Bind the dictation WebSocket on an ephemeral loopback port."""
    loop = asyncio.new_event_loop()
    ready = threading.Event()
    box: dict = {}

    async def boot():
        # `ws_serve` is a plain function that builds its Server object (which
        # needs a running loop) and returns an awaitable.
        return await ws_serve(
            lambda conn: _run_session(conn, cfg),
            host,
            0,  # ephemeral: /stream-port tells the app where we landed
            ping_interval=20,
            ping_timeout=20,
        )

    def run() -> None:
        asyncio.set_event_loop(loop)
        try:
            server = loop.run_until_complete(boot())
            box["server"] = server
            box["port"] = server.sockets[0].getsockname()[1]
        except Exception as exc:  # pragma: no cover - bind failures are fatal
            box["error"] = exc
        finally:
            ready.set()
        if "server" in box:
            loop.run_forever()
        loop.close()

    thread = threading.Thread(target=run, name="openpal-speech-ws", daemon=True)
    thread.start()
    if not ready.wait(15):
        raise RuntimeError("dictation stream did not start")
    if "error" in box:
        raise box["error"]
    return StreamServer(box["port"], box["server"], loop, thread)


# ---------------------------------------------------------------------------
# Entry point
# ---------------------------------------------------------------------------

def serve(cfg: Config, host: str, port: int) -> None:
    stream = start_stream_server(cfg, host)
    _log(f"listening on http://{host}:{port} (loopback only)")
    _log(f"dictation stream on ws://{host}:{stream.port}/ws/stream")
    _log(f"data dir: {cfg.data_dir}")
    httpd = ThreadingHTTPServer((host, port), make_handler(cfg, stream.port))
    try:
        httpd.serve_forever(poll_interval=0.5)
    finally:
        httpd.server_close()
        stream.stop()
