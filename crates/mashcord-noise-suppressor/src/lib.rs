#![forbid(unsafe_code)]
//! Real-time studio-grade AI voice noise suppression for MashCord.
//!
//! Provides a pure-Rust, zero-telemetry, lock-free-compatible DSP pipeline combining:
//! - Pre-DSP 2nd-order Butterworth 75 Hz high-pass filtering and band-limited `rubato` resampling.
//! - Lock-free SPSC 10 ms (`480`-sample @ 48 kHz) framing via `rtrb`.
//! - Multi-tier neural inference: `Balanced` (RNNoise via `nnnoiseless`) and `Maximum`
//!   (full-band 48 kHz DeepFilterNet3 via `deep-filter-rt` / `tract`).
//! - Adaptive 500 ms ambient noise floor estimation, intelligent hangover VAD, and
//!   speech-gated soft AGC + true-peak soft limiter.
//! - Click-free 5 ms crossfade when hot-swapping modes mid-call.

mod adaptive_floor;
mod engine;
mod post_dsp;
mod pre_dsp;
mod ring_chunker;

/// Canonical processing sample rate in Hz (full-band Opus / DeepFilterNet3 / RNNoise).
pub const SAMPLE_RATE: u32 = 48_000;

/// Exact 10 ms frame length at 48 kHz (`480` mono `f32` samples).
pub const FRAME_SAMPLES: usize = 480;

/// Frame duration in milliseconds.
pub const FRAME_MS: u32 = 10;

pub use adaptive_floor::{AdaptiveNoiseFloor, CALIBRATION_FRAMES};
pub use engine::{
	DEFAULT_ATTENUATION_LIMIT_DB, DEFAULT_POST_FILTER_BETA, FrameTelemetry, NoiseSuppressor,
	SuppressorConfig, SuppressorMode, rms_db,
};
pub use post_dsp::{DEFAULT_VAD_HANGOVER_FRAMES, IntelligentVad, SoftDynamics};
pub use pre_dsp::{BiquadHighPass, DEFAULT_HPF_CUTOFF_HZ, MonoResampler};
pub use ring_chunker::{
	CaptureRingConsumer, CaptureRingProducer, DEFAULT_RING_FRAMES, capture_ring,
};
