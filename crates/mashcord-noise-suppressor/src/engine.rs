//! Real-time multi-tier AI noise suppression engine with click-free hot-swap.

use deep_filter_rt::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::Array2;
use nnnoiseless::DenoiseState;

use crate::{
	FRAME_SAMPLES, SAMPLE_RATE,
	adaptive_floor::AdaptiveNoiseFloor,
	post_dsp::{DEFAULT_VAD_HANGOVER_FRAMES, IntelligentVad, SoftDynamics},
	pre_dsp::{BiquadHighPass, DEFAULT_HPF_CUTOFF_HZ},
};

/// Crossfade length in samples (5 ms at 48 kHz) applied when hot-swapping modes mid-call.
const HOTSWAP_FADE_SAMPLES: usize = 240;

/// Delay-line capacity in 10 ms frames (`3` frames = 30 ms for DeepFilterNet3 + current slot).
const DELAY_RING_LEN: usize = 4;

/// 3-frame ring buffer delaying RNNoise output by 2 frames (960 samples) so RNNoise's
/// 10 ms (~477-sample) delay aligns sample-accurately with DeepFilterNet3's 30 ms (~1438-sample) delay.
const RN_ALIGN_RING_LEN: usize = 3;

/// Maximum attenuation limit (dB) allowed during active speech & speech transitions in Maximum mode.
///
/// Capping attenuation to 20 dB while the speaker is talking guarantees soft consonants buried in
/// noise are separated rather than erased 100%, while confirmed pauses still receive the full
/// user-configured `attenuation_limit_db` (e.g. 40–100 dB).
const SPEECH_PROTECTED_ATTEN_DB: f32 = 20.0;

/// Maximum blend weight for phase-aligned RNNoise consonant rescue when DeepFilterNet3 over-suppresses
/// a quiet syllable inside confirmed speech.
const MAX_CONSONANT_RESCUE_BLEND: f32 = 0.45;

/// Default maximum attenuation limit (dB) for DeepFilterNet3.
///
/// 40 dB aggressively removes mechanical keyboards, mouse clicks, fans and room chatter while
/// keeping vocal timbre natural without hollowing out consonants.
pub const DEFAULT_ATTENUATION_LIMIT_DB: f32 = 40.0;

/// Default DeepFilterNet3 perceptual post-filter strength (`0.0` = disabled for cleanest voice).
///
/// Leaving the post-filter off by default eliminates watery/warbly artifacts on noisy consonants
/// while keeping full-band suppression sharp; callers may still opt into `0.01..=0.05`.
pub const DEFAULT_POST_FILTER_BETA: f32 = 0.0;

/// Operational tier of the noise suppressor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SuppressorMode {
	/// Bit-exact sanitized passthrough (zero added algorithmic latency).
	Off,
	/// Ultra-light neural suppression using RNNoise (`nnnoiseless`), 10 ms frame latency.
	#[default]
	Balanced,
	/// Studio / Krisp-grade 48 kHz Dual-AI voice separation using continuous DeepFilterNet3
	/// (`deep-filter-rt`) paired with phase-aligned RNNoise consonant protection.
	Maximum,
}

/// Tunable runtime configuration for [`NoiseSuppressor`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SuppressorConfig {
	pub mode: SuppressorMode,
	/// Maximum attenuation limit in dB (`6.0..=100.0`). Values `>= 100.0` disable the cap.
	pub attenuation_limit_db: f32,
	/// DeepFilterNet3 post-filter beta (`0.0..=0.05`). `0.0` disables the post-filter.
	pub post_filter_beta: f32,
	/// Pre-DSP Butterworth high-pass cutoff frequency in Hz (`20.0..=160.0`, default `75.0` Hz).
	pub high_pass_hz: f32,
	/// Intelligent VAD hangover time in 10 ms frames (`5..=60`, default `30` = 300 ms).
	pub vad_hangover_frames: u16,
	/// Enable soft-expander residual noise attenuation during dual-confirmed speech pauses.
	pub vad_soft_gate: bool,
	/// Enable built-in speech-gated soft AGC (disable if an external AGC stage already runs).
	pub soft_agc: bool,
}

impl Default for SuppressorConfig {
	fn default() -> Self {
		Self {
			mode: SuppressorMode::Maximum,
			attenuation_limit_db: DEFAULT_ATTENUATION_LIMIT_DB,
			post_filter_beta: DEFAULT_POST_FILTER_BETA,
			high_pass_hz: DEFAULT_HPF_CUTOFF_HZ,
			vad_hangover_frames: DEFAULT_VAD_HANGOVER_FRAMES,
			vad_soft_gate: true,
			soft_agc: true,
		}
	}
}

impl SuppressorConfig {
	/// Clamps every parameter to its safe operational domain.
	#[must_use]
	pub fn sanitized(mut self) -> Self {
		self.attenuation_limit_db = if self.attenuation_limit_db.is_finite() {
			self.attenuation_limit_db.clamp(6.0, 100.0)
		} else {
			DEFAULT_ATTENUATION_LIMIT_DB
		};
		self.post_filter_beta = if self.post_filter_beta.is_finite() {
			self.post_filter_beta.clamp(0.0, 0.05)
		} else {
			DEFAULT_POST_FILTER_BETA
		};
		self.high_pass_hz = if self.high_pass_hz.is_finite() {
			self.high_pass_hz.clamp(20.0, 160.0)
		} else {
			DEFAULT_HPF_CUTOFF_HZ
		};
		self.vad_hangover_frames = self.vad_hangover_frames.clamp(5, 60);
		self
	}
}

/// Per-frame acoustic metrics emitted after processing one 10 ms (`480`-sample) frame.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FrameTelemetry {
	/// Pre-DSP RMS input level in dBFS (`-100.0..=0.0`).
	pub input_db: f32,
	/// Post-DSP RMS output level in dBFS (`-100.0..=0.0`).
	pub output_db: f32,
	/// Smoothed noise reduction currently being applied in dB (`0.0..=60.0`).
	pub reduction_db: f32,
	/// Calibrated ambient room noise floor in dBFS (`-90.0..=-20.0`).
	pub noise_floor_db: f32,
	/// Neural local SNR estimate in dB (DeepFilterNet3 native or RNNoise-derived).
	pub lsnr_db: f32,
	/// Whether intelligent VAD detects active speech or hangover.
	pub speech_active: bool,
	/// Whether the initial 500 ms ambient floor calibration has completed.
	pub calibrated: bool,
}

/// Worker-owned real-time AI noise suppression pipeline.
///
/// Designed to run on a dedicated audio worker thread fed by [`crate::CaptureRingProducer`] /
/// [`crate::CaptureRingConsumer`] (never inside an OS audio device callback).
pub struct NoiseSuppressor {
	config: SuppressorConfig,
	hpf: BiquadHighPass,
	floor: AdaptiveNoiseFloor,
	vad: IntelligentVad,
	dynamics: SoftDynamics,
	rnnoise: Option<Box<DenoiseState<'static>>>,
	rnnoise_in: [f32; FRAME_SAMPLES],
	rnnoise_out: [f32; FRAME_SAMPLES],
	deep_filter: Option<Box<DfTract>>,
	df_in: Array2<f32>,
	df_out: Array2<f32>,
	/// Stack-allocated 3-frame delay rings aligning DeepFilterNet3 LSNR/confidence/input level
	/// with its 30 ms STFT output delay while providing zero-latency speech-onset lookahead.
	conf_delay: [f32; DELAY_RING_LEN],
	lsnr_delay: [f32; DELAY_RING_LEN],
	input_db_delay: [f32; DELAY_RING_LEN],
	delay_write_idx: usize,
	/// Stack-allocated 2-frame alignment ring matching RNNoise (10 ms) to DeepFilterNet3 (30 ms)
	/// for click-free Dual-AI consonant rescue without heap allocation.
	rn_align_frames: [[f32; FRAME_SAMPLES]; RN_ALIGN_RING_LEN],
	rn_align_probs: [f32; RN_ALIGN_RING_LEN],
	rn_align_idx: usize,
	rn_sustained_frames: u8,
	/// Smoothly slewed DeepFilterNet3 attenuation limit (relaxes during speech, full in pauses).
	dynamic_atten_db: f32,
	speech_protect_hangover: u16,
	prev_rescue_weight: f32,
	crossfade_prev: [f32; HOTSWAP_FADE_SAMPLES],
	crossfade_pending: bool,
	last_tail: [f32; HOTSWAP_FADE_SAMPLES],
	smoothed_reduction_db: f32,
	last_telemetry: FrameTelemetry,
}

impl NoiseSuppressor {
	/// Builds a new noise suppressor for the given configuration.
	pub fn new(config: SuppressorConfig) -> Result<Self, &'static str> {
		let config = config.sanitized();
		let mut engine = Self {
			config,
			hpf: BiquadHighPass::new(SAMPLE_RATE, config.high_pass_hz),
			floor: AdaptiveNoiseFloor::new(),
			vad: IntelligentVad::new(
				config.vad_hangover_frames,
				config.vad_soft_gate && config.mode != SuppressorMode::Maximum,
			),
			dynamics: SoftDynamics::new(config.soft_agc),
			rnnoise: None,
			rnnoise_in: [0.0; FRAME_SAMPLES],
			rnnoise_out: [0.0; FRAME_SAMPLES],
			deep_filter: None,
			df_in: Array2::zeros((1, FRAME_SAMPLES)),
			df_out: Array2::zeros((1, FRAME_SAMPLES)),
			conf_delay: [0.0; DELAY_RING_LEN],
			lsnr_delay: [-15.0; DELAY_RING_LEN],
			input_db_delay: [-100.0; DELAY_RING_LEN],
			delay_write_idx: 0,
			rn_align_frames: [[0.0; FRAME_SAMPLES]; RN_ALIGN_RING_LEN],
			rn_align_probs: [0.0; RN_ALIGN_RING_LEN],
			rn_align_idx: 0,
			rn_sustained_frames: 0,
			dynamic_atten_db: config.attenuation_limit_db,
			speech_protect_hangover: 0,
			prev_rescue_weight: 0.0,
			crossfade_prev: [0.0; HOTSWAP_FADE_SAMPLES],
			crossfade_pending: false,
			last_tail: [0.0; HOTSWAP_FADE_SAMPLES],
			smoothed_reduction_db: 0.0,
			last_telemetry: FrameTelemetry {
				input_db: -100.0,
				output_db: -100.0,
				reduction_db: 0.0,
				noise_floor_db: -60.0,
				lsnr_db: -15.0,
				speech_active: false,
				calibrated: false,
			},
		};
		engine.ensure_backend_for(config)?;
		Ok(engine)
	}

	/// Active configuration.
	#[inline]
	pub fn config(&self) -> SuppressorConfig {
		self.config
	}

	/// Algorithmic delay of the active suppressor backend in samples at 48 kHz.
	///
	/// - `Off`: `0` samples (0 ms)
	/// - `Balanced` (RNNoise): `480` samples (10 ms)
	/// - `Maximum` (DeepFilterNet3 + aligned RNNoise safeguard): `1440` samples (30 ms)
	pub fn algorithmic_delay_samples(&self) -> usize {
		match self.config.mode {
			SuppressorMode::Off => 0,
			SuppressorMode::Balanced => FRAME_SAMPLES,
			SuppressorMode::Maximum => self
				.deep_filter
				.as_ref()
				.map_or(FRAME_SAMPLES * 3, |df| df.delay()),
		}
	}

	/// Last computed telemetry snapshot.
	#[inline]
	pub fn telemetry(&self) -> FrameTelemetry {
		self.last_telemetry
	}

	/// Hot-swaps configuration mid-stream without restarting audio devices or causing clicks.
	///
	/// Adjusting attenuation limit, post-filter, VAD, or AGC in the active mode applies
	/// immediately in place without reloading neural weights. Switching modes triggers a
	/// smooth 5 ms crossfade on the next processed frame.
	pub fn configure(&mut self, next: SuppressorConfig) -> Result<(), &'static str> {
		let next = next.sanitized();
		let mode_changed = next.mode != self.config.mode;

		self.ensure_backend_for(next)?;

		if (next.high_pass_hz - self.config.high_pass_hz).abs() > 0.1 {
			self.hpf = BiquadHighPass::new(SAMPLE_RATE, next.high_pass_hz);
		}
		self.vad.configure(
			next.vad_hangover_frames,
			next.vad_soft_gate && next.mode != SuppressorMode::Maximum,
		);
		self.dynamics.set_agc_enabled(next.soft_agc);

		if let Some(df) = &mut self.deep_filter {
			if (next.attenuation_limit_db - self.config.attenuation_limit_db).abs() > 0.05 {
				self.dynamic_atten_db = next.attenuation_limit_db;
				df.set_atten_lim(next.attenuation_limit_db);
			}
			if (next.post_filter_beta - self.config.post_filter_beta).abs() > 1e-4 {
				df.set_pf_beta(next.post_filter_beta);
			}
		}

		if mode_changed {
			self.reset_alignment_state(next.attenuation_limit_db);
			self.crossfade_prev = self.last_tail;
			self.crossfade_pending = true;
			if next.mode == SuppressorMode::Off {
				self.smoothed_reduction_db = 0.0;
			}
		}

		self.config = next;
		Ok(())
	}

	/// Discards all filter, VAD, calibration, and neural history deterministically.
	pub fn reset(&mut self) -> Result<(), &'static str> {
		self.hpf.reset();
		self.floor.reset();
		self.vad.reset();
		self.dynamics.reset();
		self.reset_alignment_state(self.config.attenuation_limit_db);
		self.crossfade_prev.fill(0.0);
		self.crossfade_pending = false;
		self.last_tail.fill(0.0);
		self.smoothed_reduction_db = 0.0;
		if self.rnnoise.is_some() {
			self.rnnoise = Some(init_rnnoise());
		}
		if self.deep_filter.is_some() {
			self.deep_filter = Some(init_deep_filter(self.config)?);
		}
		Ok(())
	}

	fn reset_alignment_state(&mut self, atten_limit_db: f32) {
		self.conf_delay.fill(0.0);
		self.lsnr_delay.fill(-15.0);
		self.input_db_delay.fill(-100.0);
		self.delay_write_idx = 0;
		for slot in &mut self.rn_align_frames {
			slot.fill(0.0);
		}
		self.rn_align_probs.fill(0.0);
		self.rn_align_idx = 0;
		self.rn_sustained_frames = 0;
		self.dynamic_atten_db = atten_limit_db;
		self.speech_protect_hangover = 0;
		self.prev_rescue_weight = 0.0;
	}

	/// Processes one exact 10 ms (`480`-sample @ 48 kHz mono `f32`) frame in place.
	pub fn process_frame(
		&mut self,
		frame: &mut [f32; FRAME_SAMPLES],
	) -> Result<FrameTelemetry, &'static str> {
		sanitize_frame(frame);
		let raw_input_db = rms_db(frame);

		if self.config.mode == SuppressorMode::Off {
			if self.crossfade_pending {
				apply_crossfade(frame, &self.crossfade_prev);
				self.crossfade_pending = false;
			}
			self.last_tail
				.copy_from_slice(&frame[FRAME_SAMPLES - HOTSWAP_FADE_SAMPLES..]);
			self.smoothed_reduction_db = 0.0;
			let telemetry = FrameTelemetry {
				input_db: raw_input_db,
				output_db: raw_input_db,
				reduction_db: 0.0,
				noise_floor_db: self.floor.floor_db(),
				lsnr_db: 0.0,
				speech_active: raw_input_db > -55.0,
				calibrated: self.floor.is_calibrated(),
			};
			self.last_telemetry = telemetry;
			return Ok(telemetry);
		}

		// Stage 1: 2nd-order Butterworth 75 Hz High-Pass Filter (removes desk rumble & 50/60 Hz hum
		// before neural analysis without coloring vocal fundamentals).
		self.hpf.process_in_place(frame);

		// Stage 2: Continuous neural source separation.
		let (neural_conf, lookahead_conf, lsnr_db, aligned_input_db) = match self.config.mode {
			SuppressorMode::Off => unreachable!(),
			SuppressorMode::Balanced => {
				let rn = self
					.rnnoise
					.as_mut()
					.ok_or("RNNoise backend not initialized")?;
				for (dst, &src) in self.rnnoise_in.iter_mut().zip(frame.iter()) {
					*dst = (src * 32768.0).clamp(-32768.0, 32767.0);
				}
				let vad_prob = rn.process_frame(&mut self.rnnoise_out, &self.rnnoise_in);
				for (dst, &src) in frame.iter_mut().zip(self.rnnoise_out.iter()) {
					*dst = if src.is_finite() {
						(src / 32768.0).clamp(-1.0, 1.0)
					} else {
						0.0
					};
				}
				// Convert RNNoise probability (0..1) into an equivalent LSNR estimate (-15..+25 dB).
				let prob = if vad_prob.is_finite() {
					vad_prob.clamp(0.0, 1.0)
				} else {
					0.0
				};
				let approx_lsnr = -15.0 + prob * 40.0;
				(prob, 0.0, approx_lsnr, raw_input_db)
			}
			SuppressorMode::Maximum => {
				// Stage 2a: Parallel ultra-light RNNoise vocal detector & consonant safeguard
				// (~0.12 ms/frame). Delayed by 2 frames so its 10 ms output matches DeepFilterNet3's
				// 30 ms output sample-accurately.
				let rn = self
					.rnnoise
					.as_mut()
					.ok_or("RNNoise safeguard not initialized")?;
				for (dst, &src) in self.rnnoise_in.iter_mut().zip(frame.iter()) {
					*dst = (src * 32768.0).clamp(-32768.0, 32767.0);
				}
				let raw_prob = rn.process_frame(&mut self.rnnoise_out, &self.rnnoise_in);
				let rn_cur_prob = if raw_prob.is_finite() {
					raw_prob.clamp(0.0, 1.0)
				} else {
					0.0
				};
				let rn_slot = &mut self.rn_align_frames[self.rn_align_idx];
				for (dst, &src) in rn_slot.iter_mut().zip(self.rnnoise_out.iter()) {
					*dst = if src.is_finite() {
						(src / 32768.0).clamp(-1.0, 1.0)
					} else {
						0.0
					};
				}
				self.rn_align_probs[self.rn_align_idx] = rn_cur_prob;
				if rn_cur_prob >= 0.45 {
					self.rn_sustained_frames = self.rn_sustained_frames.saturating_add(1);
				} else {
					self.rn_sustained_frames = 0;
				}
				let rn_aligned_idx = (self.rn_align_idx + 1) % RN_ALIGN_RING_LEN;
				let rn_lookahead_idx = (self.rn_align_idx + 2) % RN_ALIGN_RING_LEN;
				self.rn_align_idx = rn_aligned_idx;
				let rn_aligned_prob = self.rn_align_probs[rn_aligned_idx];
				let rn_lookahead_prob = self.rn_align_probs[rn_lookahead_idx];

				// Stage 2b: Dynamic speech-preserving attenuation limit.
				// During active speech/hangover or sustained RNNoise vocal detection (ignoring
				// isolated 1-frame keyboard clicks), cap attenuation to 20 dB so soft consonants
				// are never deleted 100%. In confirmed pauses, ramp smoothly up to the full limit.
				let pause_atten = self.config.attenuation_limit_db;
				let speech_atten = pause_atten.min(SPEECH_PROTECTED_ATTEN_DB);
				let speech_protected =
					self.speech_protect_hangover > 0 || self.rn_sustained_frames >= 2;
				let target_atten = if speech_protected {
					speech_atten
				} else {
					pause_atten
				};
				let atten_alpha = if target_atten < self.dynamic_atten_db {
					0.50
				} else {
					0.05
				};
				self.dynamic_atten_db += atten_alpha * (target_atten - self.dynamic_atten_db);

				// Stage 2c: Continuous full-band DeepFilterNet3 (ERB + Complex Deep Filter).
				let df = self
					.deep_filter
					.as_mut()
					.ok_or("DeepFilterNet3 backend not initialized")?;
				df.set_atten_lim(self.dynamic_atten_db);
				if let Some(in_slice) = self.df_in.as_slice_mut() {
					in_slice.copy_from_slice(frame);
				}
				let lsnr = df
					.process(self.df_in.view(), self.df_out.view_mut())
					.map_err(|_| "DeepFilterNet3 frame processing failed")?;
				if let Some(out_slice) = self.df_out.as_slice() {
					frame.copy_from_slice(out_slice);
					sanitize_frame(frame);
				}

				let finite_lsnr = if lsnr.is_finite() {
					lsnr.clamp(-20.0, 40.0)
				} else {
					-15.0
				};
				if finite_lsnr > -7.0 || self.rn_sustained_frames >= 2 {
					self.speech_protect_hangover = self.config.vad_hangover_frames.max(30);
				} else if self.speech_protect_hangover > 0 {
					self.speech_protect_hangover -= 1;
				}

				// Stage 2d: Phase-aligned Dual-AI Consonant Rescue.
				// When in confirmed speech context (hangover or 2 adjacent RNNoise speech frames),
				// if DeepFilterNet3 over-attenuated a quiet consonant compared to phase-aligned
				// RNNoise, smoothly crossfade in up to 45% of the denoised RNNoise consonant.
				let rn_aligned = &self.rn_align_frames[rn_aligned_idx];
				let confirmed_speech_context = self.speech_protect_hangover > 0
					|| (rn_aligned_prob >= 0.45 && rn_lookahead_prob >= 0.45);
				let df_energy: f32 =
					frame.iter().map(|&x| x * x).sum::<f32>() / FRAME_SAMPLES as f32;
				let rn_energy: f32 =
					rn_aligned.iter().map(|&x| x * x).sum::<f32>() / FRAME_SAMPLES as f32;
				let target_rescue_w = if confirmed_speech_context
					&& rn_aligned_prob >= 0.35
					&& rn_energy > df_energy * 2.5
					&& rn_energy > 1e-6
				{
					((rn_aligned_prob - 0.30) * 0.85).clamp(0.0, MAX_CONSONANT_RESCUE_BLEND)
				} else {
					0.0
				};
				if target_rescue_w > 0.0 || self.prev_rescue_weight > 0.0 {
					let step = (target_rescue_w - self.prev_rescue_weight) / FRAME_SAMPLES as f32;
					let mut w = self.prev_rescue_weight;
					for (df_s, &rn_s) in frame.iter_mut().zip(rn_aligned.iter()) {
						w += step;
						*df_s = *df_s * (1.0 - w) + rn_s * w;
					}
					self.prev_rescue_weight = target_rescue_w;
				}

				// Logistic speech confidence centered at -4.0 dB LSNR, fused with aligned RNNoise
				// probability so VAD never closes prematurely on soft consonants.
				let cur_conf = 1.0 / (1.0 + (-(finite_lsnr + 4.0) * 0.45).exp());
				let w = self.delay_write_idx;
				self.conf_delay[w] = cur_conf;
				self.lsnr_delay[w] = finite_lsnr;
				self.input_db_delay[w] = raw_input_db;
				let aligned_idx = (w + 1) % DELAY_RING_LEN;
				let lookahead_1 = (w + 2) % DELAY_RING_LEN;
				let lookahead_2 = (w + 3) % DELAY_RING_LEN;
				self.delay_write_idx = aligned_idx;

				let df_aligned_conf = self.conf_delay[aligned_idx];
				let df_lookahead = self.conf_delay[lookahead_1].max(self.conf_delay[lookahead_2]);
				// Only fuse RNNoise into VAD when RNNoise confirms sustained speech (>= 20 ms)
				// so isolated 1-frame keyboard clicks do not trigger 300 ms of pause hangover.
				let rn_sustained_conf = if self.rn_sustained_frames >= 2
					|| (rn_aligned_prob >= 0.45 && rn_lookahead_prob >= 0.45)
				{
					rn_aligned_prob
				} else {
					0.0
				};
				let rn_sustained_lookahead = if self.rn_sustained_frames >= 2 {
					rn_lookahead_prob
				} else {
					0.0
				};
				let fused_conf = df_aligned_conf.max(rn_sustained_conf);
				let fused_lookahead = df_lookahead.max(rn_sustained_lookahead);
				(
					fused_conf,
					fused_lookahead,
					self.lsnr_delay[aligned_idx],
					self.input_db_delay[aligned_idx],
				)
			}
		};

		// Stage 3: Adaptive ambient noise floor estimation (calibrates over initial 500 ms).
		let likely_noise = neural_conf < 0.22;
		let noise_floor_db = self.floor.update(aligned_input_db, likely_noise);

		// Stage 4: Dual-confirmed lookahead hangover VAD + gentle -12 dB deep-pause polish.
		let denoised_db = rms_db(frame);
		let speech_active = self.vad.process_frame_with_lookahead(
			frame,
			neural_conf,
			lookahead_conf,
			denoised_db,
			noise_floor_db,
		);

		// Measure pure noise reduction before soft AGC so makeup gain never masks suppression telemetry.
		let post_vad_db = rms_db(frame);
		let instant_reduction = (aligned_input_db - post_vad_db).clamp(0.0, 60.0);
		let red_alpha = if instant_reduction > self.smoothed_reduction_db {
			0.35
		} else {
			0.12
		};
		self.smoothed_reduction_db += red_alpha * (instant_reduction - self.smoothed_reduction_db);

		// Stage 5: Speech-gated soft AGC + true-peak soft-knee limiter.
		self.dynamics
			.process_frame(frame, post_vad_db, speech_active);

		// Stage 6: Click-free crossfade if we just hot-swapped modes.
		if self.crossfade_pending {
			apply_crossfade(frame, &self.crossfade_prev);
			self.crossfade_pending = false;
		}
		sanitize_frame(frame);
		self.last_tail
			.copy_from_slice(&frame[FRAME_SAMPLES - HOTSWAP_FADE_SAMPLES..]);

		let output_db = rms_db(frame);
		let telemetry = FrameTelemetry {
			input_db: raw_input_db,
			output_db,
			reduction_db: self.smoothed_reduction_db,
			noise_floor_db,
			lsnr_db,
			speech_active,
			calibrated: self.floor.is_calibrated(),
		};
		self.last_telemetry = telemetry;
		Ok(telemetry)
	}

	fn ensure_backend_for(&mut self, config: SuppressorConfig) -> Result<(), &'static str> {
		match config.mode {
			SuppressorMode::Off => {
				self.rnnoise = None;
				self.deep_filter = None;
			}
			SuppressorMode::Balanced => {
				self.deep_filter = None;
				if self.rnnoise.is_none() {
					self.rnnoise = Some(init_rnnoise());
				}
			}
			SuppressorMode::Maximum => {
				if self.rnnoise.is_none() {
					self.rnnoise = Some(init_rnnoise());
				}
				if self.deep_filter.is_none() {
					self.deep_filter = Some(init_deep_filter(config)?);
				}
			}
		}
		Ok(())
	}
}

fn init_rnnoise() -> Box<DenoiseState<'static>> {
	let mut state = DenoiseState::new();
	state.process_frame(&mut [0.0; FRAME_SAMPLES], &[0.0; FRAME_SAMPLES]);
	state
}

fn init_deep_filter(config: SuppressorConfig) -> Result<Box<DfTract>, &'static str> {
	let mut rp = RuntimeParams::default_with_ch(1)
		.with_atten_lim(config.attenuation_limit_db)
		// Continuous spectral/complex source separation:
		// - min_db_thresh = -20.0 (below DeepFilterNet3's -15 dB LSNR floor) disables binary
		//   zero-masking completely so soft consonants are separated rather than wiped out.
		// - max_db_erb_thresh = 30.0 & max_db_df_thresh = 30.0 let clean studio speech (>30 dB)
		//   pass through untouched while giving all noisy speech full ERB + complex DeepFilter.
		.with_thresholds(-20.0, 30.0, 30.0);
	if config.post_filter_beta > 0.0 {
		rp = rp.with_post_filter(config.post_filter_beta);
	}
	let df = DfTract::new(DfParams::default(), &rp)
		.map_err(|_| "Could not initialize DeepFilterNet3 inference engine")?;
	Ok(Box::new(df))
}

#[inline]
fn sanitize_frame(frame: &mut [f32; FRAME_SAMPLES]) {
	for sample in frame.iter_mut() {
		*sample = if sample.is_finite() {
			sample.clamp(-1.0, 1.0)
		} else {
			0.0
		};
	}
}

#[inline]
fn apply_crossfade(frame: &mut [f32; FRAME_SAMPLES], prev_tail: &[f32; HOTSWAP_FADE_SAMPLES]) {
	let denom = HOTSWAP_FADE_SAMPLES as f32;
	for (i, (&old, sample)) in prev_tail.iter().zip(frame.iter_mut()).enumerate() {
		let t = (i as f32 + 1.0) / denom;
		*sample = old * (1.0 - t) + *sample * t;
	}
}

/// Computes finite RMS level in dBFS clamped to `[-100.0, 0.0]`.
#[inline]
pub fn rms_db(samples: &[f32]) -> f32 {
	if samples.is_empty() {
		return -100.0;
	}
	let energy: f32 = samples
		.iter()
		.filter(|s| s.is_finite())
		.map(|s| {
			let c = s.clamp(-1.0, 1.0);
			c * c
		})
		.sum();
	(10.0 * (energy / samples.len() as f32).max(1e-10).log10()).clamp(-100.0, 0.0)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn scaled_rms(mut frame: [f32; FRAME_SAMPLES], target_db: f32) -> [f32; FRAME_SAMPLES] {
		let target_rms = 10.0_f32.powf(target_db / 20.0);
		let energy = frame.iter().map(|&s| s * s).sum::<f32>() / FRAME_SAMPLES as f32;
		let rms = energy.sqrt();
		if rms > 0.0 {
			let scale = target_rms / rms;
			for s in &mut frame {
				*s = (*s * scale).clamp(-1.0, 1.0);
			}
		}
		frame
	}

	#[test]
	fn maximum_mode_floor_update_uses_time_aligned_input_db() {
		let mut sup = NoiseSuppressor::new(SuppressorConfig {
			mode: SuppressorMode::Maximum,
			..Default::default()
		})
		.unwrap();

		let mut rng: u64 = 0x5eed_cafe_1234_5678;
		for _ in 0..60 {
			let mut noise = [0.0_f32; FRAME_SAMPLES];
			for s in &mut noise {
				rng ^= rng << 13;
				rng ^= rng >> 7;
				rng ^= rng << 17;
				*s = ((rng >> 40) as f32 / 16_777_216.0_f32) * 2.0 - 1.0;
			}
			let mut noise = scaled_rms(noise, -55.0);
			sup.process_frame(&mut noise).unwrap();
		}

		let before = sup.telemetry();
		assert!(before.calibrated);
		let floor_before = before.noise_floor_db;
		assert!(
			(floor_before + 55.0).abs() < 0.5,
			"expected calibrated noise floor near -55 dBFS, got {floor_before}"
		);

		let mut speech = [0.0_f32; FRAME_SAMPLES];
		let tau = std::f32::consts::TAU;
		for (i, s) in speech.iter_mut().enumerate() {
			let t = i as f32 / SAMPLE_RATE as f32;
			*s = (tau * 200.0 * t).sin()
				+ 0.7 * (tau * 400.0 * t).sin()
				+ 0.4 * (tau * 800.0 * t).sin();
		}
		let mut speech = scaled_rms(speech, -45.0);
		sup.process_frame(&mut speech).unwrap();

		let floor_after = sup.telemetry().noise_floor_db;
		assert!(
			floor_after <= floor_before + 1e-4,
			"ambient floor jumped from {floor_before} dBFS to {floor_after} dBFS on speech onset"
		);
	}
}
