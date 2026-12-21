#![forbid(unsafe_code)]
//! Real-time studio-grade AI voice noise suppression for MashCord.
//!
//! Provides a pure-Rust, zero-telemetry, lock-free-compatible DSP pipeline combining:
//! - Pre-DSP 4th-order Butterworth high-pass filtering (`120 / 135 / 160 Hz`) and band-limited
//!   `rubato` resampling.
//! - Lock-free SPSC 10 ms (`480`-sample @ 48 kHz) framing via `rtrb`.
//! - Three validated neural tiers:
//!   - `Balanced`: 120 Hz HPF4 -> RNNoise -> 15 ms lookahead voice gate (`-72 dB` floor).
//!   - `Maximum`: 135 Hz HPF4 -> DeepFilterNet3 (`-8 dB` zero-mask, `PF 0.03`) + RNNoise
//!     Cross-VAD -> 10.5 kHz LPF -> 15 ms lookahead voice gate (`-78 dB` floor).
//!   - `Studio`: 160 Hz HPF4 -> 2 ms pre-neural de-click guard (`-22 dB` non-speech) ->
//!     DeepFilterNet3 + RNNoise Cross-VAD -> 9.0 kHz LPF -> 15 ms lookahead voice gate (`-82 dB`).
//! - Adaptive 500 ms ambient noise floor telemetry, `-1 dBFS` soft-knee safety limiter, and
//!   click-free 5 ms raised-cosine crossfade when hot-swapping modes mid-call.

mod adaptive_floor;
mod dsp_blocks;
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
