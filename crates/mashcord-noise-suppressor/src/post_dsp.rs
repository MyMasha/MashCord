//! Post-DSP speech enhancement: intelligent hangover VAD and speech-gated soft AGC + limiter.

use crate::FRAME_SAMPLES;

/// Default hangover time in 10 ms frames (25 frames = 250 ms) so word tails never clip.
pub const DEFAULT_VAD_HANGOVER_FRAMES: u16 = 25;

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
		self.process_frame_with_lookahead_checked(
			frame,
			neural_confidence,
			lookahead_confidence,
			enhanced_db,
			noise_floor_db,
		)
		.0
	}

	/// Internal variant returning `(speech_active, frame_modified)` so callers can skip
	/// redundant post-VAD RMS passes when the soft gate did not modify `frame`.
	#[inline]
	pub(crate) fn process_frame_with_lookahead_checked(
		&mut self,
		frame: &mut [f32; FRAME_SAMPLES],
		neural_confidence: f32,
		lookahead_confidence: f32,
		enhanced_db: f32,
		noise_floor_db: f32,
	) -> (bool, bool) {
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
			return (self.speech_active, false);
		}

		let target = if self.speech_active {
			1.0
		} else {
			EXPANDER_FLOOR_GAIN
		};
		if self.envelope_gain == target {
			if target == 1.0 {
				return (self.speech_active, false);
			}
			for sample in frame.iter_mut() {
				*sample *= target;
			}
			return (self.speech_active, true);
		}

		let start = self.envelope_gain;
		if start < target {
			for (i, sample) in frame.iter_mut().enumerate() {
				let g = (start + (i as f32 + 1.0) * ATTACK_STEP).min(target);
				*sample *= g;
			}
			self.envelope_gain = (start + FRAME_SAMPLES as f32 * ATTACK_STEP).min(target);
		} else {
			for (i, sample) in frame.iter_mut().enumerate() {
				let g = (start - (i as f32 + 1.0) * RELEASE_STEP).max(target);
				*sample *= g;
			}
			self.envelope_gain = (start - FRAME_SAMPLES as f32 * RELEASE_STEP).max(target);
		}

		(self.speech_active, true)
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

	/// Current AGC gain in dB (`min_gain_db..=max_gain_db`).
	#[inline]
	pub fn current_gain_db(&self) -> f32 {
		self.current_gain_db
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
		let _ = self.process_frame_in_place(frame, frame_rms_db, speech_active);
	}

	/// Internal variant returning `true` when any sample in `frame` was scaled or limited.
	#[inline]
	pub(crate) fn process_frame_in_place(
		&mut self,
		frame: &mut [f32; FRAME_SAMPLES],
		frame_rms_db: f32,
		speech_active: bool,
	) -> bool {
		if self.agc_enabled && speech_active && frame_rms_db > -45.0 && frame_rms_db.is_finite() {
			// Negative feedback: compare predicted post-AGC output RMS against target so gain
			// converges smoothly inside target ± deadband instead of integrating to the rail.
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

		// Soft-knee limiter threshold at -1.0 dBFS (~0.891) smoothly saturating up to 1.0.
		const KNEE: f32 = 0.891_25;
		const HEADROOM: f32 = 1.0 - KNEE;
		const INV_HEADROOM: f32 = 1.0 / HEADROOM;
		const { assert!(FRAME_SAMPLES.is_multiple_of(8)) };

		let target_linear = if self.current_gain_db == 0.0 {
			1.0
		} else {
			10.0_f32.powf(self.current_gain_db * (1.0 / 20.0))
		};
		let start_gain = self.smoothed_gain;
		let delta_gain = target_linear - start_gain;
		self.smoothed_gain = target_linear;

		if start_gain == 1.0 && delta_gain == 0.0 {
			if !frame_needs_limiting(frame, KNEE) {
				return false;
			}
			for sample in frame.iter_mut() {
				let x = *sample;
				if !(-KNEE..=KNEE).contains(&x) {
					*sample = soft_limit_above_knee(x, KNEE, HEADROOM, INV_HEADROOM);
				}
			}
			return true;
		}

		let mut any_above_knee = false;
		if delta_gain == 0.0 {
			for chunk in frame.as_chunks_mut::<8>().0 {
				let mut chunk_exceeds = false;
				for slot in chunk.iter_mut() {
					let x = *slot * start_gain;
					*slot = x;
					chunk_exceeds |= !(-KNEE..=KNEE).contains(&x);
				}
				any_above_knee |= chunk_exceeds;
			}
		} else {
			let ramp_step = delta_gain * (1.0 / FRAME_SAMPLES as f32);
			for (chunk_idx, chunk) in frame.as_chunks_mut::<8>().0.iter_mut().enumerate() {
				let base = (chunk_idx * 8) as f32;
				let mut chunk_exceeds = false;
				for (j, slot) in chunk.iter_mut().enumerate() {
					let gain = start_gain + (base + j as f32 + 1.0) * ramp_step;
					let x = *slot * gain;
					*slot = x;
					chunk_exceeds |= !(-KNEE..=KNEE).contains(&x);
				}
				any_above_knee |= chunk_exceeds;
			}
		}

		if any_above_knee {
			for sample in frame.iter_mut() {
				let x = *sample;
				if !(-KNEE..=KNEE).contains(&x) {
					*sample = soft_limit_above_knee(x, KNEE, HEADROOM, INV_HEADROOM);
				}
			}
		}
		true
	}
}

#[inline]
fn frame_needs_limiting(frame: &[f32; FRAME_SAMPLES], knee: f32) -> bool {
	const { assert!(FRAME_SAMPLES.is_multiple_of(8)) };
	for chunk in frame.as_chunks::<8>().0 {
		let mut exceeds = false;
		for &x in chunk {
			exceeds |= !(-knee..=knee).contains(&x);
		}
		if exceeds {
			return true;
		}
	}
	false
}

#[inline]
fn soft_limit_above_knee(x: f32, knee: f32, headroom: f32, inv_headroom: f32) -> f32 {
	if !x.is_finite() {
		return 0.0;
	}
	let excess = (x.abs() - knee) * inv_headroom;
	let limited = knee + headroom * excess.tanh();
	limited.copysign(x).clamp(-1.0, 1.0)
}
