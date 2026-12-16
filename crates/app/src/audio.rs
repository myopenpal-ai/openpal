//! Native microphone capture (cpal) and audio playback (rodio) for the Voice
//! plugin.
//!
//! The webview can't do this itself: its locked CSP forbids reaching the
//! plugin's loopback service, and opening the microphone from the webview is
//! unreliable across platforms. So the Voice plugin's audio crosses the IPC
//! boundary as bytes: dictation streams raw mono PCM frames over the plugin's
//! WebSocket and gets transcript events back (`plugins/speech/PROTOCOL.md`),
//! "read aloud" sends a synthesis request and plays the WAV it gets back, and
//! the actual device I/O happens here.
//!
//! Both cpal's `Stream` and rodio's `MixerDeviceSink` (which owns a `cpal::Stream`)
//! are `!Send`, so neither may live in `AppState`. Recording runs to completion on
//! a blocking task's own thread (the stream never escapes it). Playback is owned by
//! one long-lived thread we talk to over a channel, so `AppState` holds only the
//! `Sender` (which is `Send + Sync`).

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::SampleFormat;

const MIC_FAIL: &str = "Couldn't start recording from the microphone. Please try again.";

// ---------------------------------------------------------------------------
// Recording: microphone -> 16-bit PCM
// ---------------------------------------------------------------------------

/// One open, playing microphone. The captured samples are interleaved at the
/// device's own rate, as the device reports them; `record_wav`/`record_pcm`
/// shape them into what their caller wants.
struct Capture {
    stream: cpal::Stream,
    samples: Arc<Mutex<Vec<i16>>>,
    sample_rate: u32,
    channels: u16,
}

impl Capture {
    fn open() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host.default_input_device().ok_or_else(|| {
            "No microphone was found. Check your sound input settings and try again.".to_string()
        })?;
        let supported = device.default_input_config().map_err(|e| {
            tracing::warn!("cpal default input config: {e}");
            "Couldn't open the microphone. Make sure OpenPal is allowed to use it in System \
             Settings → Privacy & Security → Microphone."
                .to_string()
        })?;

        let sample_rate = supported.sample_rate();
        let channels = supported.channels();
        let cfg: cpal::StreamConfig = supported.into();
        let samples: Arc<Mutex<Vec<i16>>> = Arc::new(Mutex::new(Vec::new()));
        let err_fn = |e| tracing::warn!("cpal input stream error: {e}");

        let stream = {
            let samples = samples.clone();
            match supported.sample_format() {
                SampleFormat::F32 => device.build_input_stream(
                    cfg,
                    move |data: &[f32], _: &_| {
                        let mut buf = samples.lock().unwrap();
                        buf.extend(data.iter().map(|&x| (x.clamp(-1.0, 1.0) * 32767.0) as i16));
                    },
                    err_fn,
                    None,
                ),
                SampleFormat::I16 => device.build_input_stream(
                    cfg,
                    move |data: &[i16], _: &_| samples.lock().unwrap().extend_from_slice(data),
                    err_fn,
                    None,
                ),
                SampleFormat::U16 => device.build_input_stream(
                    cfg,
                    move |data: &[u16], _: &_| {
                        let mut buf = samples.lock().unwrap();
                        buf.extend(data.iter().map(|&x| (x as i32 - 32_768) as i16));
                    },
                    err_fn,
                    None,
                ),
                other => return Err(format!("unsupported microphone sample format: {other:?}")),
            }
        }
        .map_err(|e| {
            tracing::warn!("cpal build input stream: {e}");
            MIC_FAIL.to_string()
        })?;

        stream.play().map_err(|e| {
            tracing::warn!("cpal stream play: {e}");
            MIC_FAIL.to_string()
        })?;

        Ok(Self {
            stream,
            samples,
            sample_rate,
            channels,
        })
    }
}

/// How much audio one dictation frame carries. The service segments on its own
/// schedule, so this only bounds the added latency and the per-message overhead;
/// 100 ms is small enough that the level meter and the VAD feel live.
const PCM_FRAME_MS: u32 = 100;

/// Capture from the default input device and stream it to `tx` as mono 16-bit
/// PCM, one ~100 ms frame per message, until `stop` is set (or `max_secs`
/// elapses). **Blocking** — call from `spawn_blocking`.
///
/// The device's own rate and channel count are reported through `format` as
/// soon as the microphone is open, because the dictation handshake (which tells
/// the service how to read those bytes) cannot be sent before that is known,
/// and opening the device is exactly what fails when the user hasn't granted
/// microphone access. Frames never arrive before `format` does.
pub fn record_pcm(
    stop: Arc<AtomicBool>,
    tx: tokio::sync::mpsc::Sender<Vec<u8>>,
    format: tokio::sync::oneshot::Sender<(u32, u16)>,
    max_secs: u64,
) -> Result<(), String> {
    let capture = Capture::open()?;
    let Capture {
        stream,
        samples,
        sample_rate,
        channels,
    } = capture;
    let _ = format.send((sample_rate, channels));

    let frame = (sample_rate / 1000 * PCM_FRAME_MS) as usize;
    let mut mono: Vec<i16> = Vec::with_capacity(frame * 2);
    let mut sent = 0usize;

    let deadline = Instant::now() + Duration::from_secs(max_secs);
    while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        downmix(&samples, channels, &mut mono);
        while mono.len() >= frame {
            let chunk: Vec<i16> = mono.drain(..frame).collect();
            // `try_send`: if the socket is behind, dropping a frame is better
            // than stalling the microphone (and the service resamples and
            // segments anyway, so nothing structural breaks).
            if tx.try_send(pcm_bytes(&chunk)).is_err() {
                tracing::debug!("audio: dictation frame dropped (socket busy)");
            }
            sent += 1;
        }
    }
    drop(stream); // stop capture

    // Whatever is left is a partial frame; still speech.
    downmix(&samples, channels, &mut mono);
    if !mono.is_empty() {
        let tail = std::mem::take(&mut mono);
        let _ = tx.try_send(pcm_bytes(&tail));
        sent += 1;
    }
    tracing::debug!(
        frames = sent,
        sample_rate,
        channels,
        "audio: dictation capture finished"
    );
    Ok(())
}

/// Move everything captured so far into `mono`, averaging channels down to one.
fn downmix(samples: &Arc<Mutex<Vec<i16>>>, channels: u16, mono: &mut Vec<i16>) {
    let mut raw = samples.lock().unwrap();
    if raw.is_empty() {
        return;
    }
    let channels = channels.max(1) as usize;
    // A trailing partial frame (the device hands us whole frames, but the
    // drain can land mid-frame) stays for the next call.
    let whole = raw.len() - raw.len() % channels;
    mono.extend(raw[..whole].chunks_exact(channels).map(|frame| {
        let sum: i32 = frame.iter().map(|&s| s as i32).sum();
        (sum / channels as i32) as i16
    }));
    raw.drain(..whole);
}

fn pcm_bytes(samples: &[i16]) -> Vec<u8> {
    let mut out = Vec::with_capacity(samples.len() * 2);
    for s in samples {
        out.extend_from_slice(&s.to_le_bytes());
    }
    out
}

// ---------------------------------------------------------------------------
// Playback: WAV bytes -> speakers
// ---------------------------------------------------------------------------

enum PlayCmd {
    Play(Vec<u8>, Sender<()>),
    Stop,
}

/// Plays WAV audio on one long-lived thread. Each `play` cancels whatever was
/// playing and returns a receiver that fires when the new clip ends — naturally,
/// when replaced by another `play`, or on `stop` — so the caller can await it.
pub struct AudioPlayer {
    tx: Sender<PlayCmd>,
}

impl AudioPlayer {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        std::thread::Builder::new()
            .name("openpal-audio".into())
            .spawn(move || player_loop(rx))
            .expect("spawn audio playback thread");
        Self { tx }
    }

    /// Play `wav`, replacing anything currently playing. The returned receiver
    /// resolves once this clip is done (finished, replaced, or stopped).
    pub fn play(&self, wav: Vec<u8>) -> Receiver<()> {
        let (done_tx, done_rx) = mpsc::channel();
        if self.tx.send(PlayCmd::Play(wav, done_tx)).is_err() {
            // The audio thread is gone; fire immediately so the caller never hangs.
            let (tx, rx) = mpsc::channel();
            let _ = tx.send(());
            return rx;
        }
        done_rx
    }

    pub fn stop(&self) {
        let _ = self.tx.send(PlayCmd::Stop);
    }
}

impl Default for AudioPlayer {
    fn default() -> Self {
        Self::new()
    }
}

fn player_loop(rx: Receiver<PlayCmd>) {
    // rodio 0.20+ replaced `OutputStream`/`OutputStreamHandle` with a
    // `MixerDeviceSink`: opening the default device is the one fallible step,
    // and the sink must outlive everything playing through it (dropping it
    // stops the audio).
    let device_sink = match rodio::DeviceSinkBuilder::open_default_sink() {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!("no audio output device: {e}");
            // Still drain commands so every caller's receiver fires.
            while let Ok(cmd) = rx.recv() {
                if let PlayCmd::Play(_, done) = cmd {
                    let _ = done.send(());
                }
            }
            return;
        }
    };

    // One fresh `Player` per clip, connected to the sink's mixer — the 0.23
    // successor to `Sink::try_new(&handle)`. (`connect_new` is infallible;
    // device failures surface at `open_default_sink` above.)
    let mut current: Option<(rodio::Player, Sender<()>)> = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(80)) {
            Ok(PlayCmd::Play(wav, done)) => {
                if let Some((player, prev_done)) = current.take() {
                    player.stop();
                    let _ = prev_done.send(());
                }
                match rodio::Decoder::new(Cursor::new(wav)) {
                    Ok(source) => {
                        let player = rodio::Player::connect_new(device_sink.mixer());
                        player.append(source);
                        tracing::debug!("audio: playback started");
                        current = Some((player, done));
                    }
                    Err(e) => {
                        tracing::warn!("decode audio: {e}");
                        let _ = done.send(());
                    }
                }
            }
            Ok(PlayCmd::Stop) => {
                if let Some((player, done)) = current.take() {
                    player.stop();
                    let _ = done.send(());
                }
            }
            Err(RecvTimeoutError::Timeout) => {
                // Has the current clip finished on its own?
                if current.as_ref().is_some_and(|(player, _)| player.empty()) {
                    if let Some((_, done)) = current.take() {
                        let _ = done.send(());
                    }
                }
            }
            Err(RecvTimeoutError::Disconnected) => break,
        }
    }
}
