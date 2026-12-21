# OpenPal Voice service — wire protocol

The Voice plugin advertises two **service capabilities** — `tts` (text-to-voice)
and `stt` (voice-to-text). Unlike a `chat` plugin (which the framework drives as
a per-turn subprocess), Voice is consumed by the app *directly over its managed
loopback service*. See `plugins/PLUGINS.md` §7.

The framework starts the service as:

    <venv>/bin/python service.py --port <port> --data-dir <data>

and polls `GET /healthz` until it answers (PLUGINS.md §4). The Rust app then
finds the enabled, set-up plugin advertising `tts` / `stt`
(`PluginManager::active_service_plugin`), gets the running port
(`ensure_service`), and calls the endpoints below. The webview never talks to
this service — audio capture/playback happen in Rust (the CSP forbids the
webview reaching loopback HTTP), so audio crosses the IPC boundary as bytes.

There are **two listeners**, both bound to `127.0.0.1` only:

| Listener | Port | Carries |
| --- | --- | --- |
| framework port (`--port`) | fixed by the framework | the HTTP API below, including `GET /stream-port` |
| dictation port | ephemeral, advertised by `GET /stream-port` | `WS /ws/stream` (live dictation) |

The split is deliberate: `websockets`' `process_request` hook sees only the
upgrade request, never a request body, so the POST endpoints (a megabyte of WAV
to `/transcribe`, a synthesis request to `/speak`) cannot live behind
`websockets.serve` at all. Keeping them on a thread-per-request server also means
a slow Piper synthesis or a first-use model load can never stall the health poll
or an in-flight dictation. (The web-search plugin runs its SearXNG sidecar on a
second loopback port for the same kind of reason.)

## Endpoints

### `GET /healthz`
→ `200 {"status":"ok","stream_port":<port|null>}`. Answers as soon as the socket
is bound; the STT/TTS models load lazily on first use, so health does not wait
on them. `stream_port` is informational (for bug reports); the app reads
`/stream-port`, which can fail honestly.

### `GET /stream-port` — where dictation listens
→ `200 {"port": <ephemeral port>}`, or `503 {"error": "dictation stream is not
ready"}` if the WebSocket listener failed to bind. The port changes every time
the service starts, so the app fetches it once per dictation rather than
caching it (one extra loopback request, no staleness).

### `POST /transcribe` — whole-file speech-to-text (VTT)
- **Request body:** raw **WAV** bytes (`Content-Type: audio/wav`). Any sample
  rate, mono or stereo — the plugin decodes and resamples to 16 kHz itself
  (stdlib `wave` + numpy; no PyAV, see *What runs underneath*).
- **Response:** `200 {"text": "transcribed words"}` (may be `""` for silence).

The app's composer no longer uses this endpoint (dictation is the WebSocket
below); it stays for the CLI and other whole-file callers.

### `WS /ws/stream` — live dictation
Raw mono PCM up, JSON events down, one session per connection.

**`start` (client, first message, JSON).** Then the server answers `ready`.

```json
{"type":"start","sample_rate":48000,"channels":1,"format":"pcm_s16le",
 "language":"fr","auto_stop_ms":10000}
```

- `sample_rate` / `channels` describe the PCM that follows; any rate is
  accepted and resampled to 16 kHz. `format` is `pcm_s16le` (default) or
  `pcm_f32le`.
- `language` is an ISO code, or `"auto"` to detect per segment. The app sends
  its own UI language: on the short windows a partial decodes, detection is the
  least reliable part of the pipeline.
- `auto_stop_ms` finishes the session after that much silence (`0` disables
  it). The app sends `10000`.

**Audio (client, binary).** Raw PCM frames, any size (the app sends ~100 ms).
A frame that isn't a whole number of samples, or an unknown `format`, gets an
`error` event and the session continues.

**Commands (client, JSON).**

| Message | Effect |
| --- | --- |
| `{"type":"stop"}` | finish now: decode the open segment, send `done`, close |
| `{"type":"flush"}` | close the open segment now (its `final` follows), keep listening |
| `{"type":"config","language":"en"}` | switch the decode language from the next job |

**Events (server, JSON).**

| Event | Meaning |
| --- | --- |
| `{"type":"ready","model":"base","language":"fr","sample_rate":16000}` | handshake accepted; `sample_rate` is what the plugin decodes at |
| `{"type":"vad","speech":true,"level":0.042}` | input meter + speech verdict, ~4×/s (`level` is RMS in 0…1) |
| `{"type":"partial","text":"le chat noir","stable":2}` | volatile hypothesis for the open segment: the first `stable` words were agreed by two consecutive decodes (LocalAgreement-2), the rest may still change |
| `{"type":"final","seg":0,"text":"Le chat noir."}` | a closed segment, decoded once at full quality; `seg` counts up from 0 |
| `{"type":"done","reason":"stop","text":"Le chat noir. Et demain ?"}` | session over. `reason` is `stop`, `silence` (the auto-finish), `timeout` (no audio for 60 s) or `error`; `text` is the whole transcript |
| `{"type":"error","message":"..."}` | a user-safe sentence; the session may continue (`message` is safe to show) |

Rules the app relies on:

- **Only `final` is inserted into the draft.** A `partial` is a preview: it can
  be revised, extended, or dropped (a hallucination filter, a decode that
  landed after its segment closed). `done.text` is the concatenation of the
  finals, for a caller that wants it in one piece.
- **`partial.text` is the whole open segment**, and it never retracts a word it
  marked `stable`. If a later hypothesis contradicts them, the solid words stay
  and no tail is shown until the pause's `final` decodes the segment from
  scratch.
- **One session at a time.** A second concurrent `start` gets
  `error: another dictation is already running`. OpenPal has one composer and
  one CPU; partials queued behind each other would only arrive later.
- **Ordering:** events arrive in order on one socket, and `done` is always the
  last one.

### `POST /speak` — text-to-speech (TTV)
- **Request body:** JSON `{"text": "...", "voice": "<optional voice id>"}`.
  Optional Piper synthesis controls may also be sent — any combination of
  `length_scale` (phoneme length; >1 slower, <1 faster), `noise_scale` (audio
  variability), `noise_w` (cadence variability), and `sentence_silence`
  (seconds of pause between sentences). Each is clamped to a safe range; an
  omitted control keeps Piper's built-in default. The Rust app derives these
  from the user's read-aloud Settings (speed → `length_scale`, expressiveness →
  the two noise controls, pause → `sentence_silence`).
- **Response:** `200` with `Content-Type: audio/wav` — a complete WAV the app
  plays via rodio. Empty text yields a short silent WAV.

### `GET /voices` — list selectable voices
- **Response:** `200 {"voices": [ {"id","name","language","gender","quality","sizeMb","previewUrl","installed"}, … ]}`.
  The list is a curated catalog (`openpal_speech.voices.CATALOG`) plus any voice
  already on disk that isn't in it. `installed` is true when both the `.onnx`
  model and its `.onnx.json` are present. `previewUrl` is a short MP3 sample the
  app plays to preview the voice (empty when the id doesn't parse). Keys are
  camelCase because the payload is proxied verbatim through Rust to the webview.

### `POST /voices/download` — install a voice
- **Request body:** JSON `{"voice": "<catalog voice id>"}`. Downloads the voice
  model into `<data>/voices/` (a no-op if already installed). Only catalog ids
  are accepted — the id is interpolated into a download URL and a file path.
- **Response:** `200` with the refreshed `{"voices": […]}` list (same shape as
  `GET /voices`). A bad/unknown id or a failed download returns an error (below).

Voice selection itself is the app's concern: the user's chosen voice id lives in
Settings and is sent to `POST /speak` as `voice`; this plugin only lists and
installs the models.

## Errors
Any HTTP failure returns a non-2xx with `{"error": "...message..."}`; on the
WebSocket the same detail arrives as `{"type":"error","message":"..."}`. The
Rust app logs the detail (including the JSON body — a bare `500` in
`service.log` was what made OpenPal #186 hard to diagnose) and shows the user a
safe sentence (e.g. *"Couldn't turn your speech into text. Please try again."*).
The service never crashes on a bad request — it returns the error and keeps
serving.

## What runs underneath
- **STT:** `faster-whisper` (CTranslate2), model `base` by default, int8 on CPU,
  cached in `<data>/whisper/`. Audio is always handed to it as a **numpy
  array**: faster-whisper only reaches for PyAV when it is given a path or a
  file object, and PyAV is the dependency that keeps moving under us (PyAV 19
  removed `av.open(metadata_errors=…)`, which faster-whisper 1.2.1 still passes —
  every dictation 500'd, OpenPal #186). `requirements.txt` pins PyAV to a
  version faster-whisper supports, and the `-m model` CI test probes the real
  decode path.
- **Segmentation:** Silero VAD (`faster_whisper/assets/silero_vad_v6.onnx`, which
  ships inside the wheel — no extra download) on 32 ms frames, a 200 ms preroll,
  a `final` on every ~500 ms pause and at the latest every 12 s of continuous
  speech, and partials every ~500 ms over the open segment. `OPENPAL_STT_*`
  environment variables override every knob (`config.StreamSettings`) — see
  `python -m openpal_speech replay file.wav --print-partials`.
- **TTS:** the prebuilt **Piper** binary (`<data>/piper/piper`), voice
  `en_US-amy-medium` (`<data>/voices/`). Piper reads the utterance on stdin and
  writes a WAV; we return its bytes.

Both the model size (`OPENPAL_WHISPER_MODEL`) and voice (`OPENPAL_SPEECH_VOICE`)
can be overridden by environment variable for development.
