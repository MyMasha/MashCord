//! Post-DSP speech enhancement: intelligent hangover VAD and speech-gated soft AGC + limiter.

use crate::FRAME_SAMPLES;

/// Default hangover time in 10 ms frames (30 frames = 300 ms) so word tails never clip.
pub const DEFAULT_VAD_HANGOVER_FRAMES: u16 = 30;

/// Gentle soft-expander floor applied only during dual-confirmed deep pauses (~-14 dB) so
/// residual ticks fade smoothly without ever cutting soft consonants or word onsets.
const EXPANDER_FLOOR_GAIN: f32 = 0.20;

/// Per-sample gain ramp during attack (~2 ms = 96 samples at 48 kHz) so transients stay crisp.
const ATTACK_STEP: f32 = 1.0 / 96.0;
/// Per-sample gain ramp during release (~70 ms = 3360 samples at 48 kHz) for smooth decay.
const RELEASE_STEP: f32 = 1.0 / 3360.0;

/// Intelligent Voice Activity Detector fusing neural confidence (`lsnr_db` or `vad_prob`),
/// optional zero-latency lookahead, and SNR margin above the adaptive ambient noise floor.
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
	/// Strictly zero-allocation.
	#[inline]
	pub fn process_frame(
		&mut self,
		frame: &mut [f32; FRAME_SAMPLES],
		neural_confidence: f32,
		enhanced_db: f32,
		noise_floor_db: f32,
	) -> bool {
		self.process_frame_with_lookahead(
			frame,
			neural_confidence,
			0.0,
			enhanced_db,
			noise_floor_db,
		)
	}

	/// Evaluates one 10 ms frame with optional zero-latency lookahead speech confidence.
	///
	/// When running behind a delayed STFT denoiser (e.g. DeepFilterNet3's 30 ms algorithmic delay),
	/// `lookahead_confidence` represents the neural speech likelihood 10–20 ms ahead of `frame`,
	/// allowing the envelope to pre-open smoothly before the first consonant arrives.
	///
	/// Strictly zero-allocation.
	#[inline]
	pub fn process_frame_with_lookahead(
		&mut self,
		frame: &mut [f32; FRAME_SAMPLES],
		neural_confidence: f32,
		lookahead_confidence: f32,
		enhanced_db: f32,
		noise_floor_db: f32,
	) -> bool {
		let conf = if neural_confidence.is_finite() {
			neural_confidence.clamp(0.0, 1.0)
		} else {
			0.0
		};
		let lookahead = if lookahead_confidence.is_finite() {
			lookahead_confidence.clamp(0.0, 1.0)
		} else {
			0.0
		};
		let enhanced_db = if enhanced_db.is_finite() {
			enhanced_db.clamp(-100.0, 0.0)
		} else {
			-100.0
		};
		let noise_floor_db = if noise_floor_db.is_finite() {
			noise_floor_db.clamp(-100.0, 0.0)
		} else {
			-60.0
		};
		let snr_margin = enhanced_db - noise_floor_db;

		// Hysteresis + zero-clipping lookahead pre-opening:
		// - Clear speech (conf >= 0.45) or strong incoming lookahead speech (lookahead >= 0.65)
		//   opens immediately so leading plosives and soft fricatives are never clipped.
		// - Borderline low-confidence speech requires 2 consecutive frames (20 ms) to ignore
		//   isolated residual 4-10 ms switch clicks.
		let detected = if self.speech_active {
			(conf >= 0.16 && enhanced_db > -70.0)
				|| (lookahead >= 0.50 && enhanced_db > -72.0)
				|| (conf >= 0.10 && snr_margin >= 5.0)
		} else if (conf >= 0.45 && enhanced_db > -64.0) || lookahead >= 0.65 {
			self.onset_frames = 2;
			true
		} else if (conf >= 0.26 && enhanced_db > -66.0)
			|| (conf >= 0.20 && snr_margin >= 8.0)
			|| (lookahead >= 0.45 && conf >= 0.18)
		{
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
/// Uses a ±3.5 dB transparent deadband around `-18 dBFS` and slow broadcast time constants so
/// natural speech dynamics never pump between syllables, while keeping the `-1 dBFS` soft-knee
/// safety limiter active on every frame. Strictly zero-allocation.
#[derive(Clone, Debug)]
pub struct SoftDynamics {
	agc_enabled: bool,
	target_rms_db: f32,
	deadband_db: f32,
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
	/// Creates a soft voice leveler (`-18 dBFS` target ±3.5 dB deadband, `-6..=+10 dB` range) + `-1 dBFS` limiter.
	pub fn new(agc_enabled: bool) -> Self {
		Self {
			agc_enabled,
			target_rms_db: -18.0,
			deadband_db: 3.5,
			max_gain_db: 10.0,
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
		if self.agc_enabled && speech_active && frame_rms_db > -45.0 && frame_rms_db.is_finite() {
			let effective_rms_db = frame_rms_db + self.current_gain_db;
			let error_db = self.target_rms_db - effective_rms_db;
			if error_db.abs() > self.deadband_db {
				let adjusted = error_db - self.deadband_db.copysign(error_db);
				let desired =
					(self.current_gain_db + adjusted).clamp(self.min_gain_db, self.max_gain_db);
				// Slow broadcast-style envelope (~0.5 s down, ~1.2 s up) avoids syllable pumping.
				let coeff = if desired < self.current_gain_db {
					0.02
				} else {
					0.008
				};
				self.current_gain_db += coeff * (desired - self.current_gain_db);
			}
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

#[cfg(test)]
mod tests {
	use super::*;
	use crate::rms_db;

	#[test]
	fn soft_dynamics_does_not_wind_up_past_target_deadband_on_steady_speech() {
		let mut dynamics = SoftDynamics::new(true);

		// Phase 1: 3,000 frames (30 s) of steady -22.0 dBFS speech (0.5 dB below the -21.5 dBFS
		// deadband edge). Open-loop integration winds gain up to +10 dB (~-12 dBFS); a stable
		// AGC must settle near the -21.5..-18.0 dBFS deadband.
		let amp_22 = 10.0_f32.powf(-22.0 / 20.0);
		let mut frame = [amp_22; FRAME_SAMPLES];
		for _ in 0..3_000 {
			frame.fill(amp_22);
			let in_db = rms_db(&frame);
			dynamics.process_frame(&mut frame, in_db, true);
		}
		let steady_out_db = rms_db(&frame);
		assert!(
			(-22.0..=-14.5).contains(&steady_out_db),
			"steady -22 dBFS speech should stabilize near the target deadband (-21.5..-14.5 dBFS), got {steady_out_db:.2} dBFS (gain {:.2} dB)",
			dynamics.current_gain_db
		);
		assert!(
			dynamics.current_gain_db <= 4.5,
			"steady -22 dBFS speech must not wind up AGC gain toward +10 dB, got {:.2} dB",
			dynamics.current_gain_db
		);

		// Phase 2: Feed quiet -30.0 dBFS speech so AGC legitimately boosts gain, then switch to
		// -18.0 dBFS speech; AGC must pull back into the deadband instead of staying locked high.
		let amp_30 = 10.0_f32.powf(-30.0 / 20.0);
		for _ in 0..1_500 {
			frame.fill(amp_30);
			let in_db = rms_db(&frame);
			dynamics.process_frame(&mut frame, in_db, true);
		}
		let amp_18 = 10.0_f32.powf(-18.0 / 20.0);
		for _ in 0..500 {
			frame.fill(amp_18);
			let in_db = rms_db(&frame);
			dynamics.process_frame(&mut frame, in_db, true);
		}
		let target_out_db = rms_db(&frame);
		assert!(
			target_out_db <= -14.4,
			"steady -18 dBFS speech must not remain boosted above the target deadband, got {target_out_db:.2} dBFS (gain {:.2} dB)",
			dynamics.current_gain_db
		);
		assert!(
			dynamics.current_gain_db < 4.0,
			"AGC gain must release on -18 dBFS speech instead of staying locked high, got {:.2} dB",
			dynamics.current_gain_db
		);
	}
}
