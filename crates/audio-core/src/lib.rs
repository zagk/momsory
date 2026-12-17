//! momsory audio core.
//!
//! Owns the realtime output stream (cpal), the decoder worker (Symphonia) and
//! the resampler (Rubato). It knows nothing about Tauri or the UI.
//!
//! Threading model:
//! - `momsory-audio` thread owns the cpal output stream and parks until shutdown.
//!   Its callback only pops f32 stereo frames from a lock-free ring buffer,
//!   applies gain and converts to the device sample format. No allocation, no locks.
//! - `momsory-decoder` thread handles commands, decodes packets, resamples, and
//!   pushes stereo frames into the ring buffer. Each new playback session (new track
//!   or seek) gets a fresh ring buffer whose consumer is handed to the callback via
//!   a lock-free queue, so stale audio is dropped atomically with zero races.

mod engine;
mod eq;
pub mod replaygain;
mod resampler;
mod spectrum;

pub use engine::{AudioEngine, AudioEvent, EngineError, NextTrack};
pub use eq::{EQ_BANDS, EQ_FREQS, EQ_GAIN_LIMIT_DB};
pub use spectrum::SPECTRUM_BANDS;
