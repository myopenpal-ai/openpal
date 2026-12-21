# Streaming voice typing

Status: implemented (plugin `0.8.2`). Supersedes the record-then-transcribe
dictation that shipped with the Voice plugin.

## Why

Dictation used to be all-or-nothing: the composer recorded a WAV until the user
clicked the mic again, POSTed the whole file to `/transcribe`, and only then saw
any text. A ten-second sentence meant ten seconds of looking at nothing, and a
misheard word meant re-recording the whole thing.

There was also a bug behind that design: every request answered `500` because
PyAV 19.0.0 removed `av.open(metadata_errors=…)`, which faster-whisper 1.2.1
still passes (and its fix, SYSTRAN/faster-whisper#1495, is unreleased). The
auto-merged `routine-pip` dependency group is what bumped it. See OpenPal #186.

The fix and the feature are one change: audio now arrives as **numpy arrays**
(never a path or file object, so PyAV is out of the dictation path entirely),
`av` moves only together with a faster-whisper that supports it, setup decodes
one second of audio to prove the install works, and a `-m model` CI test decodes
real audio so the next bad bump fails a gate instead of the user's microphone.

## Shape

The reference is `abonvalle/live-whisper`: VAD-driven segmentation, a live
partial hypothesis, and a final per pause. OpenPal's version keeps that shape
and one deliberate difference — **one model for everything** (AGENTS.md's
mono-model rule). Partials and finals use the same `base` int8 Whisper, and
differ only in beam size (1 vs 5) and window.

```
app (Rust)                          plugin (Python)
  cpal capture ─ i16 mono ──┐
                            │  WebSocket, ~100 ms frames
                            ▼
                     Resampler → RingBuffer → Framer (32 ms)
                                              │
                                        Silero VAD (ONNX)
                                              │
                              ┌───────────────┴───────────────┐
                    open segment                      closed segment
                    partial every 500 ms              final, beam 5
                    LocalAgreement-2                  filtered: blocklist,
                    → preview strip                   repetition, logprob
                                              │
                            JSON events: ready/vad/partial/final/done
```

### Two listeners, one process

The HTTP API stays on the framework port's stdlib `ThreadingHTTPServer`; the
dictation WebSocket runs on a second, ephemeral loopback port that
`GET /stream-port` advertises. `websockets`' `process_request` hook never sees a
request body, so a POST endpoint (a megabyte of WAV to `/transcribe`, a
synthesis request to `/speak`) cannot live behind `websockets.serve` at all —
and keeping the HTTP endpoints thread-per-request means a slow Piper synthesis or
a first-use model load can never stall an in-flight dictation. This mirrors the
web-search plugin's SearXNG sidecar on its own loopback port.

### Only finals reach the draft

The composer inserts each `final` as it arrives. The open segment renders in a
preview strip under the composer: the words two consecutive hypotheses agreed on
(LocalAgreement-2) are solid, the rest are dimmed and italic.

That split is the whole safety story. A partial is a hypothesis that can change,
be extended, or be thrown away (its segment closed while it decoded, a
hallucination filter rejected it). If partials were typed into the message, a
revised hypothesis would have to retract text the user already saw — the classic
streaming-dictation "it un-typed my sentence" bug. Inserting only settled text
means the draft only ever grows.

`done.text` still carries the whole transcript for the Rust command's return
value, but the UI ignores it once finals have arrived: it would duplicate them.

### Silence ends the session

After 10 s without speech the service finishes on its own (`reason:
"silence"`), so a forgotten recording never keeps the microphone open, and the
composer's mic button resets without the user touching it. Two backstops sit
behind it: the app stops capturing after 60 s, and the service gives up on a
connection that sends no frames for 60 s.

The Rust side also sends a `stop` message the moment capture ends (the stop
button, or the cap) and keeps reading until `done`, so the last phrase —
including a segment that never saw a pause — is decoded rather than lost.

### Why 12 seconds is both the segment cap and the partial window

LocalAgreement compares two hypotheses of the *same* audio. A partial window that
slid forward would compare different stretches, so the "agreed prefix" would be
meaningless and the preview would repeat words. Keeping the window open for the
whole segment is what makes the commit rule valid, and capping segments at the
window (`max_segment_s == partial_window_s == 12`) is what keeps that window
cheap. Continuous speech is therefore cut every 12 s at worst, which also
bounds how long the draft can sit unchanged during a monologue.

Measured on Apple Silicon (`base` int8, 4 threads): a 12 s window decodes in
~0.4 s, comfortably inside the 500 ms partial cadence. On a slower machine the
single-flight rule degrades gracefully — partials simply arrive less often.

### Filters

Whisper invents text over silence (its subtitle training data leaks out as
"Thanks for watching", "Sous-titres réalisés par la communauté d'Amara.org") and
can loop on one token. Finals pass a blocklist, a repetition detector and a
confidence floor before they can reach the draft. A wrong final is worse than no
final: text that later retracts itself reads as a bug.

## What this does not do

- **No second, smaller model** for partials. It would be faster and more
  accurate, and it is explicitly gated behind opt-in by AGENTS.md's mono-model
  rule.
- **No punctuation restoration or true streaming Whisper.** The engine still
  decodes windows; they are just short, overlapping-in-time windows chosen by the
  VAD instead of one recording.
- **No server-side audio storage.** The ring buffer keeps
  `max_session_s + 5` seconds in memory and drops the rest.

## Tuning

Every knob is an `OPENPAL_STT_*` environment variable
(`openpal_speech/config.py`'s `StreamSettings`), and `python -m openpal_speech
replay file.wav --print-partials` drives a WAV file through the real state
machine as fast as the CPU allows — that is how the defaults above were chosen.
