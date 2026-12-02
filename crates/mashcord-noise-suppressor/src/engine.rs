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
	/// Studio / Krisp-grade 48 kHz full-band AI suppression using DeepFilterNet3 (`deep-filter-rt`).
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
	/// Intelligent VAD hangover time in 10 ms frames (`5..=60`, default `25` = 250 ms).
	pub vad_hangover_frames: u16,
	/// Enable soft-expander residual noise attenuation during speech pauses.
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
			vad: IntelligentVad::new(config.vad_hangover_frames, config.vad_soft_gate),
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
	/// - `Maximum` (DeepFilterNet3): `1440` samples (30 ms)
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

		if (next.high_pass_hz - self.config.high_pass_hz).abs() > 0.1 {
			self.hpf = BiquadHighPass::new(SAMPLE_RATE, next.high_pass_hz);
		}
		self.vad
			.configure(next.vad_hangover_frames, next.vad_soft_gate);
		self.dynamics.set_agc_enabled(next.soft_agc);

		self.ensure_backend_for(next)?;

		if let Some(df) = &mut self.deep_filter {
			if (next.attenuation_limit_db - self.config.attenuation_limit_db).abs() > 0.05 {
				df.set_atten_lim(next.attenuation_limit_db);
			}
			if (next.post_filter_beta - self.config.post_filter_beta).abs() > 1e-4 {
				df.set_pf_beta(next.post_filter_beta);
			}
		}

		if mode_changed {
			self.conf_delay.fill(0.0);
			self.lsnr_delay.fill(-15.0);
			self.input_db_delay.fill(-100.0);
			self.delay_write_idx = 0;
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
		self.conf_delay.fill(0.0);
		self.lsnr_delay.fill(-15.0);
		self.input_db_delay.fill(-100.0);
		self.delay_write_idx = 0;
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

		// Stage 1: 2nd-order Butterworth 70 Hz High-Pass Filter (removes desk rumble & 50/60 Hz hum
		// before neural analysis without coloring vocal fundamentals).
		self.hpf.process_in_place(frame);

		// Stage 2: Neural noise suppression inference.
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
				let prob = vad_prob.clamp(0.0, 1.0);
				let approx_lsnr = -15.0 + prob * 40.0;
				(prob, 0.0, approx_lsnr, raw_input_db)
			}
			SuppressorMode::Maximum => {
				let df = self
					.deep_filter
					.as_mut()
					.ok_or("DeepFilterNet3 backend not initialized")?;
				if let Some(in_slice) = self.df_in.as_slice_mut() {
					in_slice.copy_from_slice(frame);
				}
				let lsnr = df
					.process(self.df_in.view(), self.df_out.view_mut())
					.map_err(|_| "DeepFilterNet3 frame processing failed")?;
				if let Some(out_slice) = self.df_out.as_slice() {
					frame.copy_from_slice(out_slice);
				}

				let finite_lsnr = if lsnr.is_finite() {
					lsnr.clamp(-20.0, 40.0)
				} else {
					-15.0
				};
				// Logistic speech confidence centered at -4.0 dB LSNR so quiet syllables in
				// 0 dB noisy speech remain confidently active while pure noise pauses (<-10 dB)
				// stay near 0.0.
				let cur_conf = 1.0 / (1.0 + (-(finite_lsnr + 4.0) * 0.45).exp());

				// Store current input frame (t) in the 4-slot ring; read slot t-3 (aligned with
				// DfTract's 30 ms STFT output) and slots t-2, t-1 for zero-latency onset lookahead.
				let w = self.delay_write_idx;
				self.conf_delay[w] = cur_conf;
				self.lsnr_delay[w] = finite_lsnr;
				self.input_db_delay[w] = raw_input_db;
				let aligned_idx = (w + 1) % DELAY_RING_LEN;
				let lookahead_1 = (w + 2) % DELAY_RING_LEN;
				let lookahead_2 = (w + 3) % DELAY_RING_LEN;
				self.delay_write_idx = aligned_idx;

				let aligned_conf = self.conf_delay[aligned_idx];
				let lookahead = self.conf_delay[lookahead_1].max(self.conf_delay[lookahead_2]);
				(
					aligned_conf,
					lookahead,
					self.lsnr_delay[aligned_idx],
					self.input_db_delay[aligned_idx],
				)
			}
		};

		// Stage 3: Adaptive ambient noise floor estimation (calibrates over initial 500 ms).
		let likely_noise = neural_conf < 0.22;
		let noise_floor_db = self.floor.update(raw_input_db, likely_noise);

		// Stage 4: Delay-aligned intelligent hangover VAD + gentle soft-expander pause cleanup.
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
				self.rnnoise = None;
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
		// DeepFilterNet3's LSNR head outputs [-15, +35] dB:
		// - min_db_thresh = -10.0 (upstream default) cleanly zero-masks deep noise pauses while
		//   preserving soft consonants and word tails.
		// - max_db_erb_thresh = 30.0 & max_db_df_thresh = 30.0 let clean studio speech (>30 dB)
		//   bypass transparently while ensuring all noisy frames (<=30 dB) always get both ERB
		//   and complex Deep Filtering (avoiding the ERB-only band that degrades noisy vowels).
		.with_thresholds(-10.0, 30.0, 30.0);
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
