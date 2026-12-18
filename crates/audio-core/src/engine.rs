use std::collections::VecDeque;
use std::fmt;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use crossbeam_queue::ArrayQueue;
use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::{HeapCons, HeapProd, HeapRb};
use symphonia::core::audio::SampleBuffer;
use symphonia::core::codecs::{Decoder, DecoderOptions};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::{FormatOptions, FormatReader, SeekMode, SeekTo};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;
use symphonia::core::probe::Hint;
use symphonia::core::units::Time;

use plugin_host::PluginInstance;

use crate::eq::{EqProcessor, EQ_BANDS, EQ_GAIN_LIMIT_DB};
use crate::resampler::StreamResampler;
use crate::spectrum::{SpectrumAnalyzer, SPECTRUM_BANDS};

/// How many output frames the worker tries to keep decoded ahead of the ring.
const TARGET_PENDING_FRAMES: usize = 2048;
/// Ring buffer capacity in seconds of stereo output.
const RING_SECONDS: f64 = 0.5;

#[derive(Debug, Clone)]
pub struct EngineError(pub String);

impl fmt::Display for EngineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl std::error::Error for EngineError {}

impl From<String> for EngineError {
    fn from(value: String) -> Self {
        Self(value)
    }
}

/// Events emitted by the decoder worker and consumed by the application layer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioEvent {
    /// The current stream reached the end of the session and its ring buffer drained.
    TrackEnded { serial: u64 },
    /// Gapless: the current stream ended and the pre-scheduled next stream was
    /// appended to the SAME ring buffer seamlessly (no audio gap). The next
    /// track's first sample sits at `boundary_frames` on this ring's timeline.
    TrackAdvanced {
        from_serial: u64,
        to_serial: u64,
        boundary_frames: u64,
    },
    /// Loading, seeking or decoding failed for the session with this serial.
    Error { serial: u64, message: String },
}

/// A pre-scheduled next track for gapless playback.
#[derive(Debug, Clone)]
pub struct NextTrack {
    pub path: PathBuf,
    pub serial: u64,
    /// Linear ReplayGain multiplier applied to this stream's samples.
    pub gain: f32,
}

enum Command {
    Play {
        path: PathBuf,
        serial: u64,
        start_ms: u64,
        gain: f32,
    },
    SetNext(Option<NextTrack>),
    /// Live gain change for the currently decoding stream (ReplayGain mode switch).
    SetGain(f32),
    Seek {
        start_ms: u64,
        serial: u64,
    },
    Stop,
    Shutdown,
}

#[derive(Clone, Copy)]
struct EqParams {
    enabled: bool,
    gains: [f32; EQ_BANDS],
    version: u64,
}

impl Default for EqParams {
    fn default() -> Self {
        Self {
            enabled: false,
            gains: [0.0; EQ_BANDS],
            version: 0,
        }
    }
}

struct Shared {
    playing: AtomicBool,
    volume_bits: AtomicU32,
    played_frames: AtomicU64,
    position_base_ms: AtomicU64,
    /// Index (frames on this ring's timeline) where the current track starts;
    /// zero for normal sessions, set to the gapless boundary when advancing.
    track_offset_frames: AtomicU64,
    device_rate: AtomicU32,
    device_channels: AtomicU32,
    shutdown: AtomicBool,
    eq: Mutex<EqParams>,
    spectrum_active: AtomicBool,
    spectrum: Mutex<[f32; SPECTRUM_BANDS]>,
    /// Smoothed stereo RMS levels (0..=1) for LED VU meter skins.
    levels: Mutex<[f32; 2]>,
    /// Active DSP plugin chain, applied in order on final output-rate audio.
    plugins: Mutex<Vec<PluginInstance>>,
    /// Runtime plugin failures drained by the host (app-core) for display.
    plugin_errors: Mutex<Vec<String>>,
}

impl Shared {
    fn new() -> Self {
        Self {
            playing: AtomicBool::new(false),
            volume_bits: AtomicU32::new(0.7f32.to_bits()),
            played_frames: AtomicU64::new(0),
            position_base_ms: AtomicU64::new(0),
            track_offset_frames: AtomicU64::new(0),
            device_rate: AtomicU32::new(48_000),
            device_channels: AtomicU32::new(2),
            shutdown: AtomicBool::new(false),
            eq: Mutex::new(EqParams::default()),
            spectrum_active: AtomicBool::new(false),
            spectrum: Mutex::new([0.0; SPECTRUM_BANDS]),
            levels: Mutex::new([0.0; 2]),
            plugins: Mutex::new(Vec::new()),
            plugin_errors: Mutex::new(Vec::new()),
        }
    }

    fn position_ms(&self) -> u64 {
        let base = self.position_base_ms.load(Ordering::Acquire);
        let frames = self.played_frames.load(Ordering::Acquire);
        let offset = self.track_offset_frames.load(Ordering::Acquire);
        let rate = self.device_rate.load(Ordering::Acquire).max(1) as u64;
        base + frames.saturating_sub(offset).saturating_mul(1000) / rate
    }
}

/// Handle to the audio engine. Cheap to call from the Tauri layer; all methods are
/// non-blocking apart from `Drop`.
pub struct AudioEngine {
    shared: Arc<Shared>,
    cmd_tx: Sender<Command>,
    events_rx: Mutex<Receiver<AudioEvent>>,
    worker: Option<thread::JoinHandle<()>>,
    device_rate: u32,
    device_channels: u16,
}

impl AudioEngine {
    /// Opens the default output device and starts the audio/decoder threads.
    pub fn new() -> Result<Self, EngineError> {
        let shared = Arc::new(Shared::new());
        let sessions: Arc<ArrayQueue<HeapCons<f32>>> = Arc::new(ArrayQueue::new(8));

        let (init_tx, init_rx) = mpsc::channel::<Result<(u32, u16), String>>();
        {
            let shared = shared.clone();
            let sessions = sessions.clone();
            thread::Builder::new()
                .name("momsory-audio".into())
                .spawn(move || audio_thread_main(shared, sessions, init_tx))
                .map_err(|e| EngineError(format!("failed to spawn audio thread: {e}")))?;
        }

        let (device_rate, device_channels) = match init_rx.recv_timeout(Duration::from_secs(5)) {
            Ok(Ok(v)) => v,
            Ok(Err(e)) => return Err(EngineError(e)),
            Err(_) => return Err(EngineError("audio device initialization timed out".into())),
        };
        shared.device_rate.store(device_rate, Ordering::Release);
        shared
            .device_channels
            .store(device_channels as u32, Ordering::Release);

        let (cmd_tx, cmd_rx) = mpsc::channel::<Command>();
        let (events_tx, events_rx) = mpsc::channel::<AudioEvent>();
        let worker_shared = shared.clone();
        let worker_sessions = sessions.clone();
        let worker = thread::Builder::new()
            .name("momsory-decoder".into())
            .spawn(move || {
                worker_main(cmd_rx, worker_shared, worker_sessions, events_tx, device_rate)
            })
            .map_err(|e| EngineError(format!("failed to spawn decoder thread: {e}")))?;

        Ok(Self {
            shared,
            cmd_tx,
            events_rx: Mutex::new(events_rx),
            worker: Some(worker),
            device_rate,
            device_channels,
        })
    }

    pub fn device_rate(&self) -> u32 {
        self.device_rate
    }

    pub fn device_channels(&self) -> u16 {
        self.device_channels
    }

    /// Starts a new playback session for `path` with unity gain.
    pub fn play(&self, path: impl AsRef<Path>, serial: u64) -> Result<(), EngineError> {
        self.play_with_gain(path, serial, 1.0)
    }

    /// Starts a new playback session for `path` with a per-stream linear gain
    /// (e.g. ReplayGain). `serial` identifies the session so stale events from a
    /// replaced track can be ignored.
    pub fn play_with_gain(
        &self,
        path: impl AsRef<Path>,
        serial: u64,
        gain: f32,
    ) -> Result<(), EngineError> {
        self.shared.position_base_ms.store(0, Ordering::Release);
        self.shared.played_frames.store(0, Ordering::Release);
        self.shared.track_offset_frames.store(0, Ordering::Release);
        self.shared.playing.store(true, Ordering::Release);
        let gain = if gain.is_finite() {
            gain.clamp(0.01, 4.0)
        } else {
            1.0
        };
        self.cmd_tx
            .send(Command::Play {
                path: path.as_ref().to_path_buf(),
                serial,
                start_ms: 0,
                gain,
            })
            .map_err(|e| EngineError(e.to_string()))
    }

    /// Pre-schedules (or clears) the next track. When the current stream ends
    /// the worker appends this track to the same ring buffer with no gap.
    pub fn set_next_track(&self, next: Option<NextTrack>) -> Result<(), EngineError> {
        self.cmd_tx
            .send(Command::SetNext(next))
            .map_err(|e| EngineError(e.to_string()))
    }

    /// Updates the gain of the currently decoding stream immediately (already
    /// buffered frames keep the old gain for a few milliseconds).
    pub fn set_stream_gain(&self, gain: f32) {
        let gain = if gain.is_finite() {
            gain.clamp(0.01, 4.0)
        } else {
            1.0
        };
        let _ = self.cmd_tx.send(Command::SetGain(gain));
    }

    /// Called by the host shortly after a gapless boundary becomes audible:
    /// from now on, positions are measured relative to `offset_frames`.
    pub fn mark_track_boundary(&self, offset_frames: u64) {
        self.shared
            .track_offset_frames
            .store(offset_frames, Ordering::Release);
        self.shared.position_base_ms.store(0, Ordering::Release);
    }

    /// Cumulative frames consumed from the current ring buffer.
    pub fn played_frames(&self) -> u64 {
        self.shared.played_frames.load(Ordering::Acquire)
    }

    /// Seeks the current session to `start_ms`. Keeps the current play/pause state.
    pub fn seek(&self, start_ms: u64, serial: u64) -> Result<(), EngineError> {
        self.shared.position_base_ms.store(start_ms, Ordering::Release);
        self.shared.played_frames.store(0, Ordering::Release);
        self.shared.track_offset_frames.store(0, Ordering::Release);
        self.cmd_tx
            .send(Command::Seek { start_ms, serial })
            .map_err(|e| EngineError(e.to_string()))
    }

    pub fn pause(&self) {
        self.shared.playing.store(false, Ordering::Release);
    }

    pub fn resume(&self) {
        self.shared.playing.store(true, Ordering::Release);
    }

    pub fn is_playing(&self) -> bool {
        self.shared.playing.load(Ordering::Acquire)
    }

    pub fn stop(&self) {
        self.shared.playing.store(false, Ordering::Release);
        self.shared.position_base_ms.store(0, Ordering::Release);
        self.shared.played_frames.store(0, Ordering::Release);
        self.shared.track_offset_frames.store(0, Ordering::Release);
        let _ = self.cmd_tx.send(Command::Stop);
    }

    pub fn set_volume(&self, volume: f32) {
        let clamped = volume.clamp(0.0, 1.0);
        self.shared
            .volume_bits
            .store(clamped.to_bits(), Ordering::Relaxed);
    }

    pub fn volume(&self) -> f32 {
        f32::from_bits(self.shared.volume_bits.load(Ordering::Relaxed))
    }

    /// Enables or bypasses the 10-band equalizer. Takes effect on the next
    /// block the decoder worker produces.
    pub fn set_eq_enabled(&self, enabled: bool) {
        if let Ok(mut eq) = self.shared.eq.lock() {
            eq.enabled = enabled;
            eq.version = eq.version.wrapping_add(1);
        }
    }

    /// Sets the ten band gains in dB (31 Hz .. 16 kHz), clamped to ±12 dB.
    pub fn set_eq_gains(&self, gains: [f32; EQ_BANDS]) {
        if let Ok(mut eq) = self.shared.eq.lock() {
            for (slot, value) in eq.gains.iter_mut().zip(gains.iter()) {
                *slot = value.clamp(-EQ_GAIN_LIMIT_DB, EQ_GAIN_LIMIT_DB);
            }
            eq.version = eq.version.wrapping_add(1);
        }
    }

    pub fn set_spectrum_active(&self, active: bool) {
        self.shared
            .spectrum_active
            .store(active, Ordering::Release);
        if !active {
            if let Ok(mut spectrum) = self.shared.spectrum.lock() {
                spectrum.fill(0.0);
            }
            if let Ok(mut levels) = self.shared.levels.lock() {
                *levels = [0.0; 2];
            }
        }
    }

    /// Latest 32 spectrum band values (0..=1). Only refreshed while the
    /// decoder worker is pushing audio and spectrum analysis is active.
    pub fn spectrum_snapshot(&self) -> [f32; SPECTRUM_BANDS] {
        self.shared
            .spectrum
            .lock()
            .map(|guard| *guard)
            .unwrap_or([0.0; SPECTRUM_BANDS])
    }

    /// Latest stereo RMS meter levels `[left, right]` (0..=1). Refreshed with
    /// `spectrum_snapshot` while analysis is active.
    pub fn levels_snapshot(&self) -> [f32; 2] {
        self.shared
            .levels
            .lock()
            .map(|guard| *guard)
            .unwrap_or([0.0; 2])
    }

    /// Replaces the active DSP plugin chain. Plugins run in order on final
    /// output-rate stereo audio, before EQ and spectrum analysis. A failed
    /// plugin is bypassed and reported through `take_plugin_errors`.
    pub fn set_plugins(&self, plugins: Vec<PluginInstance>) {
        let mut guard = match self.shared.plugins.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        *guard = plugins;
    }

    /// Updates one parameter of a live plugin in the chain (chain position
    /// follows the enabled-plugin order, parameter index follows manifest order).
    pub fn set_plugin_param(
        &self,
        plugin_index: usize,
        param_index: usize,
        value: f32,
    ) -> Result<(), String> {
        let mut guard = match self.shared.plugins.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        let Some(plugin) = guard.get_mut(plugin_index) else {
            return Err("플러그인 체인 인덱스가 유효하지 않습니다".to_string());
        };
        plugin
            .set_param(param_index, value)
            .map_err(|error| error.0)
    }

    /// Drains runtime plugin failures (trap, non-zero code, bad buffers).
    pub fn take_plugin_errors(&self) -> Vec<String> {
        let mut guard = match self.shared.plugin_errors.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        std::mem::take(&mut *guard)
    }

    pub fn position_ms(&self) -> u64 {
        self.shared.position_ms()
    }

    /// Drains pending engine events (track ended, load/decode errors).
    pub fn take_events(&self) -> Vec<AudioEvent> {
        let mut out = Vec::new();
        if let Ok(rx) = self.events_rx.lock() {
            while let Ok(ev) = rx.try_recv() {
                out.push(ev);
            }
        }
        out
    }
}

impl Drop for AudioEngine {
    fn drop(&mut self) {
        let _ = self.cmd_tx.send(Command::Shutdown);
        self.shared.shutdown.store(true, Ordering::Release);
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Realtime audio thread
// ---------------------------------------------------------------------------

fn audio_thread_main(
    shared: Arc<Shared>,
    sessions: Arc<ArrayQueue<HeapCons<f32>>>,
    init_tx: Sender<Result<(u32, u16), String>>,
) {
    match build_output_stream(shared.clone(), sessions) {
        Ok((stream, rate, channels)) => {
            if let Err(e) = stream.play() {
                let _ = init_tx.send(Err(format!("failed to start output stream: {e}")));
                return;
            }
            let _ = init_tx.send(Ok((rate, channels)));
            while !shared.shutdown.load(Ordering::Acquire) {
                thread::park_timeout(Duration::from_millis(100));
            }
            drop(stream);
        }
        Err(e) => {
            let _ = init_tx.send(Err(e));
        }
    }
}

fn build_output_stream(
    shared: Arc<Shared>,
    sessions: Arc<ArrayQueue<HeapCons<f32>>>,
) -> Result<(cpal::Stream, u32, u16), String> {
    let host = cpal::default_host();
    let device = host
        .default_output_device()
        .ok_or_else(|| "no output audio device found".to_string())?;
    let supported = device
        .default_output_config()
        .map_err(|e| format!("failed to query default output config: {e}"))?;
    let sample_format = supported.sample_format();
    let config: StreamConfig = supported.config();
    let rate = config.sample_rate.0;
    let channels = config.channels;

    let err_fn = |e: cpal::StreamError| eprintln!("[audio] stream error: {e}");

    let stream = match sample_format {
        SampleFormat::F32 => build_typed::<f32>(&device, &config, shared, sessions, err_fn),
        SampleFormat::I16 => build_typed::<i16>(&device, &config, shared, sessions, err_fn),
        SampleFormat::U16 => build_typed::<u16>(&device, &config, shared, sessions, err_fn),
        SampleFormat::I32 => build_typed::<i32>(&device, &config, shared, sessions, err_fn),
        other => Err(format!("unsupported output sample format: {other:?}")),
    }?;

    Ok((stream, rate, channels))
}

fn build_typed<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    shared: Arc<Shared>,
    sessions: Arc<ArrayQueue<HeapCons<f32>>>,
    err_fn: impl FnMut(cpal::StreamError) + Send + 'static,
) -> Result<cpal::Stream, String>
where
    T: SizedSample + FromSample<f32> + 'static,
{
    let channels = config.channels as usize;
    // Reusable scratch for interleaved stereo frames popped from the ring.
    let mut scratch = vec![0f32; 2 * 4096];
    let mut current: Option<HeapCons<f32>> = None;

    let callback = move |data: &mut [T], _info: &cpal::OutputCallbackInfo| {
        // Adopt the newest session ring; old buffered audio is dropped with the old consumer.
        while let Some(new_consumer) = sessions.pop() {
            current = Some(new_consumer);
            shared.played_frames.store(0, Ordering::Release);
            shared.track_offset_frames.store(0, Ordering::Release);
        }

        let playing = shared.playing.load(Ordering::Acquire);
        let volume = f32::from_bits(shared.volume_bits.load(Ordering::Relaxed));
        // Perceptual-ish curve; keeps slider behavior comfortable at low volumes.
        let gain = volume * volume;

        if !playing || channels == 0 {
            for sample in data.iter_mut() {
                *sample = T::from_sample(0.0f32);
            }
            return;
        }

        let total_frames = data.len() / channels;
        let mut frame_idx = 0usize;

        if let Some(consumer) = current.as_mut() {
            while frame_idx < total_frames {
                let want_frames = (total_frames - frame_idx).min(scratch.len() / 2);
                let want_samples = want_frames * 2;
                let got_samples = consumer.pop_slice(&mut scratch[..want_samples]);
                let got_frames = got_samples / 2;
                if got_frames == 0 {
                    break;
                }
                for f in 0..got_frames {
                    let left = scratch[f * 2] * gain;
                    let right = scratch[f * 2 + 1] * gain;
                    let base = (frame_idx + f) * channels;
                    if channels == 1 {
                        data[base] = T::from_sample((left + right) * 0.5);
                    } else {
                        data[base] = T::from_sample(left);
                        data[base + 1] = T::from_sample(right);
                        for slot in data.iter_mut().skip(base + 2).take(channels - 2) {
                            *slot = T::from_sample(0.0f32);
                        }
                    }
                }
                frame_idx += got_frames;
                shared
                    .played_frames
                    .fetch_add(got_frames as u64, Ordering::Relaxed);
                if got_samples < want_samples {
                    break;
                }
            }
        }

        // Underrun / padding: write silence for whatever was not filled.
        for sample in data.iter_mut().skip(frame_idx * channels) {
            *sample = T::from_sample(0.0f32);
        }
    };

    device
        .build_output_stream(config, callback, err_fn, None)
        .map_err(|e| format!("failed to build output stream: {e}"))
}

// ---------------------------------------------------------------------------
// Decoder worker thread
// ---------------------------------------------------------------------------

struct Session {
    path: PathBuf,
    serial: u64,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    resampler: Option<StreamResampler>,
    /// Interleaved stereo at output rate, waiting to be pushed into the ring.
    pending: VecDeque<f32>,
    decode_scratch: Vec<f32>,
    eof: bool,
    producer: HeapProd<f32>,
    eq: EqProcessor,
    analyzer: SpectrumAnalyzer,
    eq_version: u64,
    out_rate: u32,
    /// Linear gain applied to this stream's decoded samples (ReplayGain).
    gain: f32,
    /// Pre-scheduled next stream for gapless playback.
    next: Option<NextTrack>,
    /// Frames already pushed into the ring during this ring's lifetime.
    pushed_frames: u64,
}

impl Session {
    fn fill_pending(
        &mut self,
        target_frames: usize,
        events: &Sender<AudioEvent>,
    ) -> Result<(), String> {
        let mut consecutive_errors = 0usize;
        while self.pending.len() < target_frames * 2 {
            if self.eof {
                // Gapless: append the pre-scheduled next stream to the SAME ring
                // buffer right after the current stream's tail.
                let Some(next) = self.next.take() else {
                    break;
                };
                let from_serial = self.serial;
                let boundary_frames = self.pushed_frames + (self.pending.len() as u64) / 2;
                self.activate_next(next)?;
                consecutive_errors = 0;
                let _ = events.send(AudioEvent::TrackAdvanced {
                    from_serial,
                    to_serial: self.serial,
                    boundary_frames,
                });
                continue;
            }

            let packet = match self.format.next_packet() {
                Ok(packet) => packet,
                Err(SymphoniaError::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    self.finish()?;
                    continue;
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(e) => return Err(format!("read error: {e}")),
            };

            if packet.track_id() != self.track_id {
                continue;
            }

            let decoded = match self.decoder.decode(&packet) {
                Ok(decoded) => {
                    consecutive_errors = 0;
                    decoded
                }
                Err(SymphoniaError::DecodeError(_)) => {
                    consecutive_errors += 1;
                    if consecutive_errors > 32 {
                        return Err("too many consecutive decode errors".into());
                    }
                    continue;
                }
                Err(SymphoniaError::ResetRequired) => {
                    self.decoder.reset();
                    continue;
                }
                Err(SymphoniaError::IoError(e))
                    if e.kind() == std::io::ErrorKind::UnexpectedEof =>
                {
                    self.finish()?;
                    continue;
                }
                Err(e) => return Err(format!("decode error: {e}")),
            };

            if decoded.frames() == 0 {
                continue;
            }

            let spec = *decoded.spec();
            let capacity = decoded.capacity() as u64;
            let mut sample_buf = SampleBuffer::<f32>::new(capacity, spec);
            sample_buf.copy_interleaved_ref(decoded);
            let samples = sample_buf.samples();
            let source_channels = spec.channels.count().max(1);

            self.decode_scratch.clear();
            match source_channels {
                1 => {
                    self.decode_scratch.reserve(samples.len() * 2);
                    for &s in samples {
                        self.decode_scratch.push(s);
                        self.decode_scratch.push(s);
                    }
                }
                2 => self.decode_scratch.extend_from_slice(samples),
                _ => {
                    let frames = samples.len() / source_channels;
                    self.decode_scratch.reserve(frames * 2);
                    for f in 0..frames {
                        let base = f * source_channels;
                        self.decode_scratch.push(samples[base]);
                        self.decode_scratch.push(samples[base + 1]);
                    }
                }
            }

            // ReplayGain is linear, so it can be applied before resampling.
            if (self.gain - 1.0).abs() > f32::EPSILON {
                for sample in &mut self.decode_scratch {
                    *sample *= self.gain;
                }
            }

            if let Some(resampler) = self.resampler.as_mut() {
                resampler
                    .process(&self.decode_scratch, &mut self.pending)
                    .map_err(|e| e.to_string())?;
            } else {
                self.pending.extend(self.decode_scratch.iter().copied());
            }
        }
        Ok(())
    }

    fn activate_next(&mut self, next: NextTrack) -> Result<(), String> {
        let opened = open_decoder(&next.path, 0, self.out_rate)?;
        self.path = next.path;
        self.serial = next.serial;
        self.gain = if next.gain.is_finite() {
            next.gain.clamp(0.01, 4.0)
        } else {
            1.0
        };
        self.format = opened.format;
        self.decoder = opened.decoder;
        self.track_id = opened.track_id;
        self.resampler = if opened.input_rate != self.out_rate {
            Some(StreamResampler::new(opened.input_rate, self.out_rate).map_err(|e| e.to_string())?)
        } else {
            None
        };
        self.eof = false;
        Ok(())
    }

    fn finish(&mut self) -> Result<(), String> {
        if self.eof {
            return Ok(());
        }
        if let Some(resampler) = self.resampler.as_mut() {
            resampler
                .flush(&mut self.pending)
                .map_err(|e| e.to_string())?;
        }
        self.eof = true;
        Ok(())
    }

    /// Pushes as many pending frames as the ring has room for. Returns pushed samples.
    /// EQ and spectrum analysis run here, on final output-rate stereo frames.
    fn push_pending(&mut self, shared: &Shared) -> usize {
        self.sync_eq(shared);
        let compute_spectrum = shared.spectrum_active.load(Ordering::Relaxed);
        let mut total = 0usize;
        let mut buf = [0f32; 1024];
        loop {
            let free = self.producer.vacant_len();
            if free < 2 || self.pending.len() < 2 {
                break;
            }
            let frames = (self.pending.len() / 2)
                .min(free / 2)
                .min(buf.len() / 2);
            if frames == 0 {
                break;
            }
            let samples = frames * 2;
            for slot in buf.iter_mut().take(samples) {
                *slot = self.pending.pop_front().unwrap_or(0.0);
            }

            // Sandboxed WASM DSP chain (bypass + report on trap/failure).
            {
                let mut chain = match shared.plugins.lock() {
                    Ok(guard) => guard,
                    Err(poisoned) => poisoned.into_inner(),
                };
                if !chain.is_empty() {
                    let mut index = 0;
                    while index < chain.len() {
                        if let Err(error) = chain[index].process(&mut buf[..samples], 2, self.out_rate)
                        {
                            let message = format!("플러그인 오류로 우회했습니다: {}", error.0);
                            if let Ok(mut errors) = shared.plugin_errors.lock() {
                                errors.push(message);
                            }
                            chain.remove(index);
                        } else {
                            index += 1;
                        }
                    }
                    // Keep plugin output audio-safe before it reaches the device.
                    for slot in buf.iter_mut().take(samples) {
                        *slot = if slot.is_finite() {
                            slot.clamp(-1.0, 1.0)
                        } else {
                            0.0
                        };
                    }
                }
            }

            self.eq.process(&mut buf[..samples]);
            let analyzed = self.analyzer.push(&buf[..samples], compute_spectrum);
            if compute_spectrum {
                let levels = self.analyzer.levels();
                if let Ok(mut guard) = shared.levels.lock() {
                    *guard = levels;
                }
            }
            if let Some(bands) = analyzed {
                if let Ok(mut guard) = shared.spectrum.lock() {
                    *guard = bands;
                }
            }

            let pushed = self.producer.push_slice(&buf[..samples]);
            self.pushed_frames += (pushed / 2) as u64;
            if pushed < samples {
                // Ring was smaller than reported; put the remainder back in order.
                for value in buf[pushed..samples].iter().rev() {
                    self.pending.push_front(*value);
                }
                total += pushed;
                break;
            }
            total += pushed;
        }
        total
    }

    fn sync_eq(&mut self, shared: &Shared) {
        let Ok(params) = shared.eq.lock() else {
            return;
        };
        if params.version != self.eq_version {
            self.eq.update(params.enabled, &params.gains);
            self.eq_version = params.version;
        }
    }
}

struct OpenedDecoder {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn Decoder>,
    track_id: u32,
    input_rate: u32,
}

fn open_decoder(path: &Path, start_ms: u64, out_rate: u32) -> Result<OpenedDecoder, String> {
    let file = File::open(path).map_err(|e| format!("failed to open {}: {e}", path.display()))?;
    let mss = MediaSourceStream::new(Box::new(file), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let format_opts = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let mut format = symphonia::default::get_probe()
        .format(&hint, mss, &format_opts, &MetadataOptions::default())
        .map_err(|e| format!("failed to probe {}: {e}", path.display()))?
        .format;

    let track = format
        .default_track()
        .ok_or_else(|| "no audio track found".to_string())?;
    let track_id = track.id;
    let codec_params = track.codec_params.clone();
    let input_rate = codec_params.sample_rate.unwrap_or(out_rate).max(1);

    let mut decoder = symphonia::default::get_codecs()
        .make(&codec_params, &DecoderOptions::default())
        .map_err(|e| format!("unsupported codec: {e}"))?;

    if start_ms > 0 {
        let seconds = start_ms / 1000;
        let frac = (start_ms % 1000) as f64 / 1000.0;
        let seek_to = SeekTo::Time {
            time: Time::new(seconds, frac),
            track_id: Some(track_id),
        };
        format
            .seek(SeekMode::Accurate, seek_to)
            .map_err(|e| format!("seek failed: {e}"))?;
        decoder.reset();
    }

    Ok(OpenedDecoder {
        format,
        decoder,
        track_id,
        input_rate,
    })
}

#[allow(clippy::too_many_arguments)]
fn open_session(
    path: &Path,
    start_ms: u64,
    serial: u64,
    out_rate: u32,
    sessions: &ArrayQueue<HeapCons<f32>>,
    shared: &Shared,
    gain: f32,
    next: Option<NextTrack>,
) -> Result<Session, String> {
    let opened = open_decoder(path, start_ms, out_rate)?;
    let resampler = if opened.input_rate != out_rate {
        Some(StreamResampler::new(opened.input_rate, out_rate).map_err(|e| e.to_string())?)
    } else {
        None
    };

    let ring_frames = ((out_rate as f64 * RING_SECONDS) as usize).max(4096);
    let ring = HeapRb::<f32>::new(ring_frames * 2);
    let (producer, consumer) = ring.split();

    // Hand the fresh consumer to the realtime callback. Old consumer (and its
    // buffered audio) is dropped there, so seek/track changes never replay stale audio.
    shared.played_frames.store(0, Ordering::Release);
    shared.track_offset_frames.store(0, Ordering::Release);
    if let Ok(mut spectrum) = shared.spectrum.lock() {
        spectrum.fill(0.0);
    }
    if let Ok(mut levels) = shared.levels.lock() {
        *levels = [0.0; 2];
    }
    sessions.force_push(consumer);

    Ok(Session {
        path: path.to_path_buf(),
        serial,
        format: opened.format,
        decoder: opened.decoder,
        track_id: opened.track_id,
        resampler,
        pending: VecDeque::new(),
        decode_scratch: Vec::new(),
        eof: false,
        producer,
        eq: EqProcessor::new(out_rate),
        analyzer: SpectrumAnalyzer::new(out_rate),
        eq_version: u64::MAX,
        out_rate,
        gain: if gain.is_finite() {
            gain.clamp(0.01, 4.0)
        } else {
            1.0
        },
        next,
        pushed_frames: 0,
    })
}

fn worker_main(
    rx: Receiver<Command>,
    shared: Arc<Shared>,
    sessions: Arc<ArrayQueue<HeapCons<f32>>>,
    events: Sender<AudioEvent>,
    out_rate: u32,
) {
    let mut session: Option<Session> = None;
    let mut next_spec: Option<NextTrack> = None;
    let mut pending_cmd: Option<Command> = None;

    loop {
        // Wait for a command when idle, otherwise poll for one before pumping audio.
        if pending_cmd.is_none() {
            pending_cmd = if session.is_none() {
                match rx.recv() {
                    Ok(cmd) => Some(cmd),
                    Err(_) => break,
                }
            } else {
                match rx.try_recv() {
                    Ok(cmd) => Some(cmd),
                    Err(TryRecvError::Empty) => None,
                    Err(TryRecvError::Disconnected) => break,
                }
            };
        }

        if let Some(cmd) = pending_cmd.take() {
            match cmd {
                Command::Shutdown => break,
                Command::Stop => {
                    session = None;
                    next_spec = None;
                    shared.playing.store(false, Ordering::Release);
                }
                Command::Play {
                    path,
                    serial,
                    start_ms,
                    gain,
                } => {
                    session = None;
                    next_spec = None;
                    match open_session(
                        &path, start_ms, serial, out_rate, &sessions, &shared, gain, None,
                    ) {
                        Ok(new_session) => session = Some(new_session),
                        Err(message) => {
                            shared.playing.store(false, Ordering::Release);
                            let _ = events.send(AudioEvent::Error { serial, message });
                        }
                    }
                }
                Command::SetNext(next) => {
                    next_spec = next.clone();
                    if let Some(s) = session.as_mut() {
                        s.next = next;
                    }
                }
                Command::SetGain(gain) => {
                    if let Some(s) = session.as_mut() {
                        s.gain = if gain.is_finite() {
                            gain.clamp(0.01, 4.0)
                        } else {
                            1.0
                        };
                    }
                }
                Command::Seek { start_ms, serial } => {
                    if let Some(current) = session.as_ref() {
                        let path = current.path.clone();
                        let gain = current.gain;
                        match open_session(
                            &path,
                            start_ms,
                            serial,
                            out_rate,
                            &sessions,
                            &shared,
                            gain,
                            next_spec.clone(),
                        ) {
                            Ok(new_session) => session = Some(new_session),
                            Err(message) => {
                                let _ = events.send(AudioEvent::Error { serial, message });
                            }
                        }
                    }
                }
            }
        }

        let mut did_work = false;
        let mut ended_serial: Option<u64> = None;

        if let Some(s) = session.as_mut() {
            if s.pending.len() < TARGET_PENDING_FRAMES * 2 && !(s.eof && s.next.is_none()) {
                match s.fill_pending(TARGET_PENDING_FRAMES, &events) {
                    Ok(()) => did_work = true,
                    Err(message) => {
                        s.eof = true;
                        let _ = events.send(AudioEvent::Error {
                            serial: s.serial,
                            message,
                        });
                    }
                }
                // The pre-scheduled next stream was consumed by a gapless transition.
                if s.next.is_none() {
                    next_spec = None;
                }
            }

            if s.push_pending(&shared) > 0 {
                did_work = true;
            }

            // End of session: final stream done, no queued next, pending drained,
            // and the ring is fully consumed.
            if s.eof && s.next.is_none() && s.pending.is_empty() && s.producer.is_empty() {
                ended_serial = Some(s.serial);
            }
        }

        if let Some(serial) = ended_serial {
            session = None;
            shared.playing.store(false, Ordering::Release);
            let _ = events.send(AudioEvent::TrackEnded { serial });
            continue;
        }

        if did_work {
            continue;
        }

        // Either idle or the ring is full / waiting for the callback to drain it.
        if session.is_some() {
            match rx.recv_timeout(Duration::from_millis(2)) {
                Ok(cmd) => pending_cmd = Some(cmd),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
    }
}
