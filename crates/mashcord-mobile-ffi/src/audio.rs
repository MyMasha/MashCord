#![forbid(unsafe_code)]

//! Allocation-free PCM16 wrapper around MashCord's Dual-AI v3 [`NoiseSuppressor`].

use mashcord_noise_suppressor::{
	DEFAULT_ATTENUATION_LIMIT_DB, FRAME_SAMPLES, FrameTelemetry, NoiseSuppressor, SuppressorConfig,
	SuppressorMode,
};

/// Mobile-friendly PCM16 (48 kHz mono, 10 ms = 480 samples) real-time noise suppressor.
pub struct MobileAudioPipeline {
	suppressor: NoiseSuppressor,
	scratch_f32: [f32; FRAME_SAMPLES],
}

impl MobileAudioPipeline {
	/// Maps integer mode from Kotlin/JNI (`0 = Off`, `1 = Balanced`, `2 = Maximum`, `3 = Studio`).
	#[must_use]
	pub fn mode_from_i32(raw: i32) -> SuppressorMode {
		match raw {
			0 => SuppressorMode::Off,
			1 => SuppressorMode::Balanced,
			3 => SuppressorMode::Studio,
			_ => SuppressorMode::Maximum,
		}
	}

	/// Creates a new pipeline with the requested mode and attenuation limit (`6..=100` dB).
	pub fn new(mode: SuppressorMode, attenuation_limit_db: f32) -> Result<Self, &'static str> {
		let cfg = SuppressorConfig {
			mode,
			attenuation_limit_db: if attenuation_limit_db.is_finite() {
				attenuation_limit_db.clamp(6.0, 100.0)
			} else {
				DEFAULT_ATTENUATION_LIMIT_DB
			},
			// Android's `VOICE_COMMUNICATION` source handles hardware AEC/AGC; keep MashCord's
			// soft safety limiter active without double-AGC pumping.
			soft_agc: false,
			..SuppressorConfig::default()
		};
		Ok(Self {
			suppressor: NoiseSuppressor::new(cfg)?,
			scratch_f32: [0.0; FRAME_SAMPLES],
		})
	}

	/// Hot-swaps suppression tier or attenuation limit mid-call with a click-free 5 ms crossfade.
	pub fn configure(
		&mut self,
		mode: SuppressorMode,
		attenuation_limit_db: f32,
	) -> Result<(), &'static str> {
		let mut cfg = self.suppressor.config();
		cfg.mode = mode;
		cfg.attenuation_limit_db = if attenuation_limit_db.is_finite() {
			attenuation_limit_db.clamp(6.0, 100.0)
		} else {
			DEFAULT_ATTENUATION_LIMIT_DB
		};
		self.suppressor.configure(cfg)
	}

	/// Discards filter/neural state deterministically.
	pub fn reset(&mut self) -> Result<(), &'static str> {
		self.scratch_f32.fill(0.0);
		self.suppressor.reset()
	}

	/// Processes one exact 10 ms (`480`-sample @ 48 kHz mono `i16`) frame in place.
	pub fn process_pcm16_frame(
		&mut self,
		pcm: &mut [i16; FRAME_SAMPLES],
	) -> Result<FrameTelemetry, &'static str> {
		for (dst, &src) in self.scratch_f32.iter_mut().zip(pcm.iter()) {
			*dst = f32::from(src) / 32768.0;
		}
		let telemetry = self.suppressor.process_frame(&mut self.scratch_f32)?;
		for (dst, &src) in pcm.iter_mut().zip(self.scratch_f32.iter()) {
			let scaled = (src.clamp(-1.0, 1.0) * 32767.0).round();
			*dst = scaled.clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
		}
		Ok(telemetry)
	}

	/// Processes two contiguous 10 ms frames (`960` samples = 20 ms Opus quantum) in place.
	pub fn process_pcm16_20ms(
		&mut self,
		pcm960: &mut [i16; FRAME_SAMPLES * 2],
	) -> Result<FrameTelemetry, &'static str> {
		let (first, second) = pcm960.split_at_mut(FRAME_SAMPLES);
		let first_arr: &mut [i16; FRAME_SAMPLES] = first
			.try_into()
			.map_err(|_| "Expected 480-sample first half")?;
		let second_arr: &mut [i16; FRAME_SAMPLES] = second
			.try_into()
			.map_err(|_| "Expected 480-sample second half")?;
		let _ = self.process_pcm16_frame(first_arr)?;
		self.process_pcm16_frame(second_arr)
	}
}

/// Packs [`FrameTelemetry`] into a fixed 7-element `f32` array for zero-allocation JNI transfer.
#[inline]
pub fn pack_telemetry(t: FrameTelemetry, out: &mut [f32; 7]) {
	out[0] = t.input_db;
	out[1] = t.output_db;
	out[2] = t.reduction_db;
	out[3] = t.noise_floor_db;
	out[4] = t.lsnr_db;
	out[5] = if t.speech_active { 1.0 } else { 0.0 };
	out[6] = if t.calibrated { 1.0 } else { 0.0 };
}
