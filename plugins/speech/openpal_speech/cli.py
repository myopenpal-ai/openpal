"""A tiny CLI for manually exercising the plugin during development:

    python -m openpal_speech speak "hello there" out.wav --data-dir <data>
    python -m openpal_speech transcribe in.wav --data-dir <data>
    python -m openpal_speech replay in.wav --print-partials

Not used by the app (which talks to service.py over HTTP) — purely a dev aid.
``replay`` drives a WAV file through the *real* streaming state machine
(segmentation, partials, finals) as fast as the CPU allows, which is how the
`OPENPAL_STT_*` defaults get tuned without holding a microphone.
"""

from __future__ import annotations

import argparse
import sys
import time

from . import audio as audio_mod
from . import stt, tts
from .config import config_from_env
from .stream import StreamingSession


def _replay(cfg, path: str, *, language: str | None, print_partials: bool) -> int:
    with open(path, "rb") as fh:
        wav = fh.read()
    samples = audio_mod.wav_to_float32(wav)
    # Feed the session in 100 ms frames, exactly what the app streams.
    frame = int(audio_mod.SAMPLE_RATE * 0.1)
    session = StreamingSession(
        stt.make_transcriber(cfg),
        cfg.stream,
        sample_rate=audio_mod.SAMPLE_RATE,
        channels=1,
        language=language,
    )
    pcm = (samples * 32768.0).clip(-32768, 32767).astype("<i2").tobytes()
    started = time.time()
    for offset in range(0, len(pcm), frame * 2):
        for event in session.feed(pcm[offset:offset + frame * 2]):
            if event["type"] == "vad" and event.get("speech"):
                print(f"[vad] speech (level {event['level']})", file=sys.stderr)
        _drain(session, print_partials)
    session.request_finish("stop")
    _drain(session, print_partials)
    elapsed = time.time() - started
    print(session.transcript)
    print(
        f"[replay] {len(samples) / audio_mod.SAMPLE_RATE:.1f}s audio in {elapsed:.1f}s "
        f"(rtf {elapsed / max(1e-9, len(samples) / audio_mod.SAMPLE_RATE):.2f}), "
        f"{len(session.transcript.split())} words",
        file=sys.stderr,
    )
    return 0


def _drain(session: StreamingSession, print_partials: bool) -> None:
    while True:
        job = session.next_job()
        if job is None:
            return
        for event in session.apply(job, session.run_job(job)):
            if event["type"] == "partial" and print_partials:
                print(
                    f"[partial seg {job.seg}] {event['text']}  (stable {event['stable']})",
                    file=sys.stderr,
                )
            elif event["type"] == "final":
                print(f"[final seg {event['seg']}] {event['text']}", file=sys.stderr)


def main(argv=None) -> int:
    if argv is None:
        argv = sys.argv[1:]
    parser = argparse.ArgumentParser(prog="openpal_speech")
    parser.add_argument("--data-dir", dest="data_dir", default=None)
    sub = parser.add_subparsers(dest="cmd", required=True)

    p_speak = sub.add_parser("speak", help="synthesize text to a WAV file")
    p_speak.add_argument("text")
    p_speak.add_argument("out", help="output .wav path")
    p_speak.add_argument("--voice", default=None)
    # Optional Piper synthesis controls; omitted ones keep Piper's defaults.
    p_speak.add_argument("--length-scale", type=float, default=None)
    p_speak.add_argument("--noise-scale", type=float, default=None)
    p_speak.add_argument("--noise-w", type=float, default=None)
    p_speak.add_argument("--sentence-silence", type=float, default=None)

    p_tr = sub.add_parser("transcribe", help="transcribe a WAV file to text")
    p_tr.add_argument("wav", help="input .wav path")
    p_tr.add_argument("--lang", default=None)

    p_replay = sub.add_parser(
        "replay", help="run a WAV through the streaming session (segments + partials)"
    )
    p_replay.add_argument("wav", help="input .wav path")
    p_replay.add_argument("--lang", default=None)
    p_replay.add_argument("--print-partials", action="store_true")

    args = parser.parse_args(argv)
    cfg = config_from_env(args.data_dir)

    if args.cmd == "speak":
        data = tts.synthesize(
            cfg,
            args.text,
            args.voice,
            length_scale=args.length_scale,
            noise_scale=args.noise_scale,
            noise_w=args.noise_w,
            sentence_silence=args.sentence_silence,
        )
        with open(args.out, "wb") as fh:
            fh.write(data)
        print(f"wrote {len(data)} bytes to {args.out}")
        return 0
    if args.cmd == "transcribe":
        with open(args.wav, "rb") as fh:
            wav = fh.read()
        print(stt.transcribe(cfg, wav, language=args.lang))
        return 0
    if args.cmd == "replay":
        return _replay(cfg, args.wav, language=args.lang, print_partials=args.print_partials)
    return 1


if __name__ == "__main__":
    sys.exit(main())
