# Voice (speech) plugin

Adds two local, private speech features to OpenPal:

- **Read aloud (TTV)** — a 🔊 button on any message reads it out, using a local
  [Piper](https://github.com/rhasspy/piper) voice.
- **Voice typing (VTT)** — a 🎙 button in the composer dictates what you say into
  the message box, using [faster-whisper](https://github.com/SYSTRAN/faster-whisper).
  It is **live**: words you agree on show up in a preview strip under the
  composer while you speak, each finished phrase drops into the message, and ten
  seconds of silence ends the dictation by itself.

Everything runs on your Mac. Once set up, no internet is needed.

## How it fits together

This is a standard OpenPal plugin (see `../PLUGINS.md`). It advertises the
`tts` and `stt` capabilities and runs one small loopback **service**
(`service.py`) that the Rust app calls: a stdlib `http.server` for the HTTP
endpoints, plus a dictation **WebSocket** on a second loopback port (advertised
by `GET /stream-port`). The wire contract is in [`PROTOCOL.md`](./PROTOCOL.md).

Audio I/O lives in the Rust app (`crates/app/src/audio.rs`): the microphone is
captured with `cpal` and playback uses `rodio`, because the webview's locked CSP
can't reach the loopback service or open the mic. Dictation streams raw mono PCM
over the WebSocket and receives transcript events back; synthesized audio comes
back from `/speak` as WAV and is played natively.

## Setup downloads (first enable)

Into the plugin data dir (`<app-data>/plugin-data/speech/`):

1. The prebuilt **Piper** binary for your platform → `piper/`
2. One Piper **voice** (`en_US-amy-medium`, ~63 MB) → `voices/`
3. The **faster-whisper** model (`base`, ~145 MB) → `whisper/`

It then decodes one second of silence through the real speech path, so a
dependency set that imports but cannot transcribe fails setup (with a traceback
in `setup.log`) instead of every dictation later.

On macOS, step 1 also pulls Piper's shared libraries (`libespeak-ng`,
`libonnxruntime`, `libpiper_phonemize`) into `piper/lib/` — see the note below.

> Why a Piper *binary* and not `pip install piper-tts`? The `piper-phonemize`
> wheel has no macOS arm64 build, so the pip install fails on Apple Silicon.
> Shipping the official prebuilt binary (the same approach OpenPal uses for
> `llama-server`) avoids that and works across platforms.
>
> **macOS quirk:** the official macOS Piper asset ships the `piper` binary but
> *omits* its bundled `.dylib`s (only the onnxruntime `.dSYM` is included), and
> the binary loads them via `@rpath` with no `LC_RPATH` — so it aborts at launch
> with `dyld: Library not loaded: @rpath/libespeak-ng.1.dylib`. We supply the
> missing libraries from the matching [`piper-phonemize`](https://github.com/rhasspy/piper-phonemize)
> release into `piper/lib/`, and launch Piper with that directory on
> `DYLD_LIBRARY_PATH` (`openpal_speech/tts.py`). Linux/Windows archives bundle
> their libraries, so this only applies to macOS.
>
> **Upgrading an install set up before this fix:** the version bump re-runs
> setup (idempotent — it fetches just the missing libs), then **restart the app
> or toggle Voice off/on in Add-ons** so the service reloads with the change.

## Troubleshooting

**Setup says it couldn't prepare Python.** The app brings its own Python: a
pinned `uv` ships inside OpenPal and installs the interpreter it needs, so this
is either the network (the interpreter download) or a damaged private
environment — turning Voice off and on rebuilds it. You do **not** need to
install Python yourself; see
[`../../docs/design/PYTHON_RUNTIME.md`](../../docs/design/PYTHON_RUNTIME.md).
The exact commands that ran, and their output, are in
`<app-data>/plugin-data/speech/setup.log`.

## Development

```bash
# from this directory, with the plugin venv active (or any venv with
# faster-whisper installed), and the data dir populated by a prior setup run:
export OPENPAL_PLUGIN_DATA=/path/to/plugin-data/speech
python -m openpal_speech speak "hello there" /tmp/out.wav
python -m openpal_speech transcribe /tmp/out.wav

# run the service by hand:
python service.py --port 8900 --data-dir "$OPENPAL_PLUGIN_DATA"

# drive a WAV through the real streaming path (segmentation, partials, finals)
# as fast as the CPU allows — the way the OPENPAL_STT_* defaults get tuned:
python -m openpal_speech replay /tmp/out.wav --print-partials --lang fr

# tests (no models/network needed):
python -m pytest
# ... plus the real-model decode test (downloads `tiny`; what CI runs to catch
# a broken PyAV/faster-whisper combination):
OPENPAL_WHISPER_MODEL=tiny python -m pytest -m model
```
