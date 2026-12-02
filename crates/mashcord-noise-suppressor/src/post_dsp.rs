//! Post-DSP speech enhancement: intelligent hangover VAD and speech-gated soft AGC + limiter.

use crate::FRAME_SAMPLES;

/// Default hangover time in 10 ms frames (20 frames = 200 ms) so word tails never clip.
pub const DEFAULT_VAD_HANGOVER_FRAMES: u16 = 20;

/// Soft-expander attenuation applied during confirmed pauses (~-26 dB) so residual fan and
/// keyboard noise fades cleanly without harsh digital zero-cuts.
const EXPANDER_FLOOR_GAIN: f32 = 0.05;

/// Per-sample gain ramp during attack (~4 ms = 192 samples at 48 kHz).
const ATTACK_STEP: f32 = 1.0 / 192.0;
/// Per-sample gain ramp during release (~35 ms = 1680 samples at 48 kHz).
const RELEASE_STEP: f32 = 1.0 / 1680.0;

/// Intelligent Voice Activity Detector fusing neural confidence (`lsnr_db` or `vad_prob`)
/// with SNR margin above the adaptive ambient noise floor, plus 1-frame transient click rejection.
#[derive(Clone, Debug)]
pub struct IntelligentVad {
	hangover_frames: u16,
	remaining_hangover: u16,
	onset_frames: u8,
	speech_active: bool,
	envelope_gain: f32,
	/// Whether soft pause attenuation is enabled.
	soft_gate_enabled: bool,
}

impl Default for IntelligentVad {
	fn default() -> Self {
		Self::new(DEFAULT_VAD_HANGOVER_FRAMES, true)
	}
}

impl IntelligentVad {
	/// Creates an intelligent VAD with `hangover_frames` (each 10 ms) and optional soft gating.
	pub fn new(hangover_frames: u16, soft_gate_enabled: bool) -> Self {
		Self {
			hangover_frames: hangover_frames.clamp(5, 60),
			remaining_hangover: 0,
			onset_frames: 0,
			speech_active: false,
			envelope_gain: if soft_gate_enabled {
				EXPANDER_FLOOR_GAIN
			} else {
				1.0
			},
			soft_gate_enabled,
		}
	}

	/// Resets VAD hangover and envelope state.
	#[inline]
	pub fn reset(&mut self) {
		self.remaining_hangover = 0;
		self.onset_frames = 0;
		self.speech_active = false;
		self.envelope_gain = if self.soft_gate_enabled {
			EXPANDER_FLOOR_GAIN
		} else {
			1.0
		};
	}

	/// Updates hangover duration (in 10 ms frames) and soft-gating toggle.
	#[inline]
	pub fn configure(&mut self, hangover_frames: u16, soft_gate_enabled: bool) {
		self.hangover_frames = hangover_frames.clamp(5, 60);
		self.soft_gate_enabled = soft_gate_enabled;
	}

	/// Returns true when speech or hangover is currently active.
	#[inline]
	pub fn is_speech_active(&self) -> bool {
		self.speech_active
	}

	/// Evaluates one 10 ms frame and applies smooth soft-expander attenuation during pauses.
	///
	/// - `neural_confidence`: normalized `0.0..=1.0` speech likelihood (derived from DeepFilterNet3
	///   `lsnr_db` or RNNoise `vad_prob`).
	/// - `enhanced_db`: RMS level of the denoised frame (dBFS).
	/// - `noise_floor_db`: calibrated ambient noise floor (dBFS).
	///
	/// Strictly zero-allocation.
	#[inline]
	pub fn process_frame(
		&mut self,
		frame: &mut [f32; FRAME_SAMPLES],
		neural_confidence: f32,
		enhanced_db: f32,
		noise_floor_db: f32,
	) -> bool {
		let conf = if neural_confidence.is_finite() {
			neural_confidence.clamp(0.0, 1.0)
		} else {
			0.0
		};
		let snr_margin = enhanced_db - noise_floor_db;

		// Hysteresis + transient click rejection:
		// - Clear speech (conf >= 0.65) opens immediately with 0 ms added delay.
		// - Moderate speech (conf >= 0.36) requires 2 consecutive frames (20 ms) so isolated
		//   4-12 ms mechanical switch clacks or mouse clicks do not trigger 200 ms of hangover.
		let detected = if self.speech_active {
			(conf >= 0.28 && enhanced_db > -68.0) || (conf >= 0.20 && snr_margin >= 6.0)
		} else if conf >= 0.65 && enhanced_db > -60.0 {
			self.onset_frames = 2;
			true
		} else if (conf >= 0.36 && enhanced_db > -62.0) || (conf >= 0.28 && snr_margin >= 10.0) {
			self.onset_frames = self.onset_frames.saturating_add(1);
			self.onset_frames >= 2
		} else {
			self.onset_frames = 0;
			false
		};

		if detected {
			self.remaining_hangover = self.hangover_frames;
			self.speech_active = true;
		} else if self.remaining_hangover > 0 {
			self.remaining_hangover -= 1;
			self.speech_active = true;
		} else {
			self.speech_active = false;
			self.onset_frames = 0;
		}

		if !self.soft_gate_enabled {
			self.envelope_gain = 1.0;
			return self.speech_active;
		}

		let target = if self.speech_active {
			1.0
		} else {
			EXPANDER_FLOOR_GAIN
		};
		for sample in frame.iter_mut() {
			if self.envelope_gain < target {
				self.envelope_gain = (self.envelope_gain + ATTACK_STEP).min(target);
			} else if self.envelope_gain > target {
				self.envelope_gain = (self.envelope_gain - RELEASE_STEP).max(target);
			}
			*sample *= self.envelope_gain;
		}

		self.speech_active
	}
}

/// Speech-gated gentle Automatic Gain Control and true-peak soft-knee limiter.
///
/// Only updates gain while VAD confirms active speech so ambient noise, keyboard clicks, and
/// breathing pauses are never amplified. Strictly zero-allocation.
#[derive(Clone, Debug)]
pub struct SoftDynamics {
	agc_enabled: bool,
	target_rms_db: f32,
	max_gain_db: f32,
	min_gain_db: f32,
	current_gain_db: f32,
	smoothed_gain: f32,
}

impl Default for SoftDynamics {
	fn default() -> Self {
		Self::new(true)
	}
}

impl SoftDynamics {
	/// Creates a soft voice leveler (`-18 dBFS` target, `-6..=+12 dB` range) + `-1 dBFS` limiter.
	pub fn new(agc_enabled: bool) -> Self {
		Self {
			agc_enabled,
			target_rms_db: -18.0,
			max_gain_db: 12.0,
			min_gain_db: -6.0,
			current_gain_db: 0.0,
			smoothed_gain: 1.0,
		}
	}

	/// Enables or disables gentle AGC while always keeping the soft peak limiter active.
	#[inline]
	pub fn set_agc_enabled(&mut self, enabled: bool) {
		self.agc_enabled = enabled;
		if !enabled {
			self.current_gain_db = 0.0;
		}
	}

	/// Resets gain tracking state.
	#[inline]
	pub fn reset(&mut self) {
		self.current_gain_db = 0.0;
		self.smoothed_gain = 1.0;
	}

	/// Applies speech-gated AGC (when enabled) followed by a soft-knee `-1 dBFS` limiter.
	#[inline]
	pub fn process_frame(
		&mut self,
		frame: &mut [f32; FRAME_SAMPLES],
		frame_rms_db: f32,
		speech_active: bool,
	) {
		if self.agc_enabled && speech_active && frame_rms_db > -52.0 && frame_rms_db.is_finite() {
			let desired =
				(self.target_rms_db - frame_rms_db).clamp(self.min_gain_db, self.max_gain_db);
			// Fast reduction on loud bursts, smooth slow boost on quiet voices.
			let coeff = if desired < self.current_gain_db {
				0.12
			} else {
				0.025
			};
			self.current_gain_db += coeff * (desired - self.current_gain_db);
		} else if !self.agc_enabled {
			self.current_gain_db = 0.0;
		}

		let target_linear = 10.0_f32.powf(self.current_gain_db / 20.0);
		let ramp_step = (target_linear - self.smoothed_gain) / FRAME_SAMPLES as f32;

		// Soft-knee limiter threshold at -1.0 dBFS (~0.891) smoothly saturating up to 1.0.
		const KNEE: f32 = 0.891_25;
		const HEADROOM: f32 = 1.0 - KNEE;

		for sample in frame.iter_mut() {
			self.smoothed_gain += ramp_step;
			let x = if sample.is_finite() {
				*sample * self.smoothed_gain
			} else {
				0.0
			};
			let abs_x = x.abs();
			*sample = if abs_x <= KNEE {
				x
			} else {
				let excess = (abs_x - KNEE) / HEADROOM;
				let limited = KNEE + HEADROOM * excess.tanh();
				limited.copysign(x).clamp(-1.0, 1.0)
			};
		}
	}
}
