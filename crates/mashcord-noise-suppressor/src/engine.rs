//! Real-time multi-tier AI noise suppression engine with validated Final modes and click-free hot-swap.

use std::sync::{Mutex, OnceLock};

use deep_filter_rt::tract::{DfParams, DfTract, RuntimeParams};
use ndarray::{ArrayView2, ArrayViewMut2};
use nnnoiseless::{DenoiseState, RnnModel};

use crate::{
	FRAME_SAMPLES,
	adaptive_floor::AdaptiveNoiseFloor,
	dsp_blocks::{
		DeClickParams, FilterBank, LOOKAHEAD_SAMPLES, LookaheadGateParams, LookaheadVoiceGate,
		TransientDeClicker, soft_limit_frame,
	},
	post_dsp::DEFAULT_VAD_HANGOVER_FRAMES,
	pre_dsp::DEFAULT_HPF_CUTOFF_HZ,
};

/// Crossfade length in samples (5 ms at 48 kHz) applied when hot-swapping modes mid-call.
const HOTSWAP_FADE_SAMPLES: usize = 240;

/// Delay-line capacity in 10 ms frames (`3` frames = 30 ms for DeepFilterNet3 + current slot).
const DELAY_RING_LEN: usize = 4;

/// 3-frame ring buffer delaying RNNoise VAD by 2 frames (20 ms) so RNNoise's 10 ms delay aligns
/// with DeepFilterNet3's 30 ms output while providing 10 ms lookahead VAD.
const RN_ALIGN_RING_LEN: usize = 3;

/// Validated DeepFilterNet3 zero-mask LSNR threshold (exact `#026` sweet-spot).
const DF_MIN_DB_THRESH: f32 = -8.0;
const DF_MAX_DB_ERB_THRESH: f32 = 35.0;
const DF_MAX_DB_DF_THRESH: f32 = 35.0;

/// Exact IEEE-754 reciprocal of `32768.0` (`2^-15`) for SIMD-friendly RNNoise rescaling.
const INV_PCM16_SCALE: f32 = 1.0 / 32768.0;

/// Input RMS threshold (dBFS) at or below which input is treated as digital silence
/// (e.g. hardware flip-to-mute headset or muted capture path).
const DIGITAL_SILENCE_DB: f32 = -80.0;

/// Consecutive 10 ms frames of digital silence required before entering zero-inference sleep.
const DIGITAL_SILENCE_SLEEP_FRAMES: u16 = 10;

/// Consecutive closed-gate silent 10 ms frames required after the lookahead gate closes so the
/// 15 ms (`720`-sample) lookahead buffer is completely flushed silent before sleeping.
const LOOKAHEAD_FLUSH_FRAMES: u16 = 2;

/// Shared RNNoise model weights parsed once per process.
static RNNOISE_MODEL: OnceLock<RnnModel> = OnceLock::new();

/// Single-slot pool holding an owned, pristine DeepFilterNet3 instance pre-warmed via
/// [`NoiseSuppressor::warm_deep_filter`].
///
/// NOTE: `deep-filter-rt 0.2.0`'s `#[derive(Clone)]` shallow-clones internal `TValue(Arc<Tensor>)`
/// scratch buffers (`erb_buf`/`cplx_buf`) and mutates them via raw pointers in `encode()`, so
/// cloning a shared `DfTract` across concurrent instances causes a data race. Moving ownership
/// out of this pool guarantees `Arc::strong_count == 1` on every live `DfTract` while avoiding
/// per-instance duplicate model copies and eliminating cold-start ONNX stalls on audio threads.
static IDLE_DEEP_FILTER: Mutex<Option<DfTract>> = Mutex::new(None);

/// Default maximum attenuation limit (dB) for DeepFilterNet3 (`100.0` = uncapped).
pub const DEFAULT_ATTENUATION_LIMIT_DB: f32 = 100.0;

/// Default DeepFilterNet3 perceptual post-filter strength (`0.03` validated sweet-spot).
pub const DEFAULT_POST_FILTER_BETA: f32 = 0.03;

/// Operational tier of the noise suppressor.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SuppressorMode {
	/// Bit-exact sanitized passthrough (zero added algorithmic latency).
	Off,
	/// Ultra-light RNNoise neural suppression + 120 Hz HPF4 + 15 ms lookahead voice gate (`-72 dB`).
	#[default]
	Balanced,
	/// 48 kHz DeepFilterNet3 (`-8 dB` zero-mask, `PF 0.03`) + RNNoise Cross-VAD + 135 Hz HPF4 +
	/// 10.5 kHz LPF + 15 ms lookahead voice gate (`-78 dB`).
	Maximum,
	/// Close-keyboard Studio AI: 160 Hz HPF4 + 2 ms pre-neural de-click guard (`-22 dB` non-speech) +
	/// DeepFilterNet3 + RNNoise Cross-VAD + 9.0 kHz LPF + 15 ms lookahead voice gate (`-82 dB`).
	Studio,
}

impl SuppressorMode {
	#[inline]
	const fn uses_deep_filter(self) -> bool {
		matches!(self, Self::Maximum | Self::Studio)
	}
}

#[derive(Clone, Copy, Debug)]
struct ModeProfile {
	hpf_hz: f32,
	lpf_hz: f32,
	declick: DeClickParams,
	gate: LookaheadGateParams,
}

impl ModeProfile {
	fn for_config(config: SuppressorConfig) -> Self {
		let mut profile = match config.mode {
			SuppressorMode::Off => Self {
				hpf_hz: 0.0,
				lpf_hz: 0.0,
				declick: DeClickParams::OFF,
				gate: LookaheadGateParams::BALANCED,
			},
			SuppressorMode::Balanced => Self {
				hpf_hz: 120.0,
				lpf_hz: 0.0,
				declick: DeClickParams::OFF,
				gate: LookaheadGateParams::BALANCED,
			},
			SuppressorMode::Maximum => Self {
				hpf_hz: 135.0,
				lpf_hz: 10_500.0,
				declick: DeClickParams::OFF,
				gate: LookaheadGateParams::MAXIMUM,
			},
			SuppressorMode::Studio => Self {
				hpf_hz: 160.0,
				lpf_hz: 9_000.0,
				declick: DeClickParams::STUDIO,
				gate: LookaheadGateParams::STUDIO,
			},
		};
		if config.vad_hangover_frames != DEFAULT_VAD_HANGOVER_FRAMES {
			profile.gate.hold_frames = config.vad_hangover_frames.clamp(5, 60);
		}
		profile
	}
}

/// Tunable runtime configuration for [`NoiseSuppressor`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SuppressorConfig {
	pub mode: SuppressorMode,
	/// Maximum attenuation limit in dB (`6.0..=100.0`). Values `>= 100.0` disable the cap.
	pub attenuation_limit_db: f32,
	/// DeepFilterNet3 post-filter beta (`0.0..=0.05`, default `0.03`).
	pub post_filter_beta: f32,
	/// Retained for configuration backwards compatibility; validated modes enforce 4th-order
	/// Butterworth cutoffs (`120 / 135 / 160 Hz`).
	pub high_pass_hz: f32,
	/// Lookahead gate hold time override in 10 ms frames (`5..=60`; default uses each mode's
	/// validated `240 / 250 / 260 ms` hold).
	pub vad_hangover_frames: u16,
	/// Retained for configuration backwards compatibility (lookahead voice gate is always active in
	/// `Balanced`, `Maximum`, and `Studio`).
	pub vad_soft_gate: bool,
	/// Retained for configuration backwards compatibility (default `false`; Final modes run the
	/// `-1 dBFS` soft-knee safety limiter without runaway AGC).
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
			soft_agc: false,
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
	/// Smoothed noise reduction currently being applied in dB (`0.0..=90.0`).
	pub reduction_db: f32,
	/// Calibrated ambient room noise floor in dBFS (`-90.0..=-20.0`).
	pub noise_floor_db: f32,
	/// Neural local SNR estimate in dB (DeepFilterNet3 native or RNNoise-derived).
	pub lsnr_db: f32,
	/// Whether the lookahead voice gate is currently open (speech or hold tail).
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
	filters: FilterBank,
	declick: TransientDeClicker,
	floor: AdaptiveNoiseFloor,
	gate: LookaheadVoiceGate,
	rnnoise: Option<Box<DenoiseState<'static>>>,
	rnnoise_in: [f32; FRAME_SAMPLES],
	rnnoise_out: [f32; FRAME_SAMPLES],
	deep_filter: Option<Box<DfTract>>,
	df_in: [f32; FRAME_SAMPLES],
	/// Stack-allocated 4-frame delay rings aligning DeepFilterNet3 LSNR and raw pre-DSP level
	/// with its 30 ms STFT output delay.
	lsnr_delay: [f32; DELAY_RING_LEN],
	input_db_delay: [f32; DELAY_RING_LEN],
	delay_write_idx: usize,
	delay_primed_frames: u8,
	/// Stack-allocated 3-frame ring aligning RNNoise Cross-VAD (10 ms) with DeepFilterNet3 (30 ms)
	/// while providing 10 ms lookahead speech probability.
	rn_vad_ring: [f32; RN_ALIGN_RING_LEN],
	rn_ring_idx: usize,
	last_gate_open: bool,
	digital_silence_frames: u16,
	gate_closed_silence_frames: u16,
	digital_silence_sleeping: bool,
	neural_frames_processed: u64,
	crossfade_from: f32,
	crossfade_pending: bool,
	last_sample: f32,
	smoothed_reduction_db: f32,
	last_telemetry: FrameTelemetry,
}

impl NoiseSuppressor {
	/// Lazily compiles and caches one pristine owned DeepFilterNet3 engine for the next
	/// `Maximum` or `Studio` initialization.
	///
	/// Callers may invoke this on a background thread so subsequent `Maximum`/`Studio` creation or
	/// mode switches take ownership of the pre-built engine without stalling audio workers.
	pub fn warm_deep_filter() -> Result<(), &'static str> {
		let mut guard = IDLE_DEEP_FILTER
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		if guard.is_none() {
			*guard = Some(build_pristine_deep_filter()?);
		}
		Ok(())
	}

	/// Builds a new noise suppressor for the given configuration.
	pub fn new(config: SuppressorConfig) -> Result<Self, &'static str> {
		let config = config.sanitized();
		let profile = ModeProfile::for_config(config);
		let mut engine = Self {
			config,
			filters: FilterBank::new(profile.hpf_hz, profile.lpf_hz),
			declick: TransientDeClicker::new(profile.declick),
			floor: AdaptiveNoiseFloor::new(),
			gate: LookaheadVoiceGate::new(profile.gate),
			rnnoise: None,
			rnnoise_in: [0.0; FRAME_SAMPLES],
			rnnoise_out: [0.0; FRAME_SAMPLES],
			deep_filter: None,
			df_in: [0.0; FRAME_SAMPLES],
			lsnr_delay: [-15.0; DELAY_RING_LEN],
			input_db_delay: [-100.0; DELAY_RING_LEN],
			delay_write_idx: 0,
			delay_primed_frames: 0,
			rn_vad_ring: [0.0; RN_ALIGN_RING_LEN],
			rn_ring_idx: 0,
			last_gate_open: false,
			digital_silence_frames: 0,
			gate_closed_silence_frames: 0,
			digital_silence_sleeping: false,
			neural_frames_processed: 0,
			crossfade_from: 0.0,
			crossfade_pending: false,
			last_sample: 0.0,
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

	/// Algorithmic delay of the active suppressor pipeline in samples at 48 kHz.
	///
	/// - `Off`: `0` samples (0 ms)
	/// - `Balanced`: `1200` samples (10 ms RNNoise + 15 ms lookahead gate = 25 ms)
	/// - `Maximum` / `Studio`: `2160` samples (30 ms DeepFilterNet3 + 15 ms lookahead gate = 45 ms)
	pub fn algorithmic_delay_samples(&self) -> usize {
		match self.config.mode {
			SuppressorMode::Off => 0,
			SuppressorMode::Balanced => FRAME_SAMPLES + LOOKAHEAD_SAMPLES,
			SuppressorMode::Maximum | SuppressorMode::Studio => {
				self.deep_filter
					.as_ref()
					.map_or(FRAME_SAMPLES * 3, |df| df.delay())
					+ LOOKAHEAD_SAMPLES
			}
		}
	}

	/// Last computed telemetry snapshot.
	#[inline]
	pub fn telemetry(&self) -> FrameTelemetry {
		self.last_telemetry
	}

	/// Whether the engine is currently in zero-inference digital-silence sleep.
	#[inline]
	pub fn is_sleeping(&self) -> bool {
		self.digital_silence_sleeping
	}

	/// Total number of 10 ms frames processed through neural inference (RNNoise / DeepFilterNet3).
	#[inline]
	pub fn neural_frames_processed(&self) -> u64 {
		self.neural_frames_processed
	}

	/// Hot-swaps configuration mid-stream without restarting audio devices or causing clicks.
	///
	/// Adjusting attenuation limit, post-filter, or hold frames applies immediately in place
	/// without reloading neural weights. Switching modes preserves ambient noise-floor calibration
	/// and triggers a smooth 5 ms raised-cosine crossfade on the next processed frame.
	pub fn configure(&mut self, next: SuppressorConfig) -> Result<(), &'static str> {
		let next = next.sanitized();
		let prev_mode = self.config.mode;
		let mode_changed = next.mode != prev_mode;
		let profile = ModeProfile::for_config(next);

		self.filters.configure(profile.hpf_hz, profile.lpf_hz);
		self.declick.configure(profile.declick);
		self.gate.configure(profile.gate);

		self.ensure_backend_for(next)?;

		if let Some(df) = &mut self.deep_filter {
			if (next.attenuation_limit_db - self.config.attenuation_limit_db).abs() > 0.05 {
				df.set_atten_lim(next.attenuation_limit_db);
			}
			if (next.post_filter_beta - self.config.post_filter_beta).abs() > 1e-4 {
				df.set_pf_beta(next.post_filter_beta);
			}
			df.min_db_thresh = DF_MIN_DB_THRESH;
		}

		if mode_changed {
			if prev_mode.uses_deep_filter() != next.mode.uses_deep_filter() {
				self.reset_alignment_state();
			}
			if prev_mode == SuppressorMode::Off && next.mode != SuppressorMode::Off {
				self.filters.reset();
				self.declick.reset();
				self.gate.reset();
				self.last_gate_open = false;
			}
			self.crossfade_from = self.last_sample;
			self.crossfade_pending = true;
			self.digital_silence_frames = 0;
			self.gate_closed_silence_frames = 0;
			self.digital_silence_sleeping = false;
			if next.mode == SuppressorMode::Off {
				self.smoothed_reduction_db = 0.0;
				self.last_gate_open = false;
			}
		}

		self.config = next;
		Ok(())
	}

	/// Clears transient filter, de-clicker, lookahead gate, delay, and neural rolling state while
	/// preserving the learned ambient [`AdaptiveNoiseFloor`] calibration (ideal for mute/unmute or
	/// PTT toggles without re-parsing DeepFilterNet3 ONNX weights).
	pub fn reset_stream_state(&mut self) -> Result<(), &'static str> {
		self.filters.reset();
		self.declick.reset();
		self.gate.reset();
		self.reset_alignment_state();
		self.last_gate_open = false;
		self.digital_silence_frames = 0;
		self.gate_closed_silence_frames = 0;
		self.digital_silence_sleeping = false;
		self.crossfade_from = 0.0;
		self.crossfade_pending = false;
		self.last_sample = 0.0;
		self.smoothed_reduction_db = 0.0;
		if self.rnnoise.is_some() {
			self.rnnoise = Some(init_rnnoise());
		}
		if let Some(df) = &mut self.deep_filter {
			// Flush STFT overlap-add and 5-frame rolling spectrogram buffers in place (~4 ms)
			// without re-parsing ONNX or cloning shared `TValue` scratch buffers.
			df.set_atten_lim(self.config.attenuation_limit_db);
			df.set_pf_beta(self.config.post_filter_beta);
			df.min_db_thresh = DF_MIN_DB_THRESH;
			self.df_in.fill(0.0);
			let mut flush_out = [0.0_f32; FRAME_SAMPLES];
			let in_view = ArrayView2::from_shape((1, FRAME_SAMPLES), &self.df_in)
				.map_err(|_| "DeepFilterNet3 flush input view shape error")?;
			for _ in 0..5 {
				let out_view = ArrayViewMut2::from_shape((1, FRAME_SAMPLES), &mut flush_out[..])
					.map_err(|_| "DeepFilterNet3 flush output view shape error")?;
				let _ = df
					.process(in_view, out_view)
					.map_err(|_| "DeepFilterNet3 flush failed")?;
			}
		}
		self.last_telemetry = FrameTelemetry {
			input_db: -100.0,
			output_db: -100.0,
			reduction_db: 0.0,
			noise_floor_db: self.floor.floor_db(),
			lsnr_db: -15.0,
			speech_active: false,
			calibrated: self.floor.is_calibrated(),
		};
		Ok(())
	}

	/// Discards all filter, gate, calibration, and neural history deterministically.
	pub fn reset(&mut self) -> Result<(), &'static str> {
		self.floor.reset();
		self.filters.reset();
		self.declick.reset();
		self.gate.reset();
		self.reset_alignment_state();
		self.last_gate_open = false;
		self.digital_silence_frames = 0;
		self.gate_closed_silence_frames = 0;
		self.digital_silence_sleeping = false;
		self.crossfade_from = 0.0;
		self.crossfade_pending = false;
		self.last_sample = 0.0;
		self.smoothed_reduction_db = 0.0;
		if self.rnnoise.is_some() {
			self.rnnoise = Some(init_rnnoise());
		}
		if self.deep_filter.is_some() {
			self.deep_filter = Some(acquire_deep_filter(self.config)?);
		}
		self.last_telemetry = FrameTelemetry {
			input_db: -100.0,
			output_db: -100.0,
			reduction_db: 0.0,
			noise_floor_db: self.floor.floor_db(),
			lsnr_db: -15.0,
			speech_active: false,
			calibrated: false,
		};
		Ok(())
	}

	fn reset_alignment_state(&mut self) {
		self.lsnr_delay.fill(-15.0);
		self.input_db_delay.fill(-100.0);
		self.delay_write_idx = 0;
		self.delay_primed_frames = 0;
		self.rn_vad_ring.fill(0.0);
		self.rn_ring_idx = 0;
	}

	/// Processes one exact 10 ms (`480`-sample @ 48 kHz mono `f32`) frame in place.
	pub fn process_frame(
		&mut self,
		frame: &mut [f32; FRAME_SAMPLES],
	) -> Result<FrameTelemetry, &'static str> {
		let raw_input_db = sanitize_and_rms_db(frame);

		if self.config.mode == SuppressorMode::Off {
			self.digital_silence_frames = 0;
			self.gate_closed_silence_frames = 0;
			self.digital_silence_sleeping = false;
			let output_db = if self.crossfade_pending {
				apply_crossfade(frame, self.crossfade_from);
				self.crossfade_pending = false;
				mean_square_to_db(mean_square_8(frame))
			} else {
				raw_input_db
			};
			self.last_sample = frame[FRAME_SAMPLES - 1];
			self.smoothed_reduction_db = 0.0;
			let telemetry = FrameTelemetry {
				input_db: raw_input_db,
				output_db,
				reduction_db: 0.0,
				noise_floor_db: self.floor.floor_db(),
				lsnr_db: 0.0,
				speech_active: raw_input_db > -55.0,
				calibrated: self.floor.is_calibrated(),
			};
			self.last_telemetry = telemetry;
			return Ok(telemetry);
		}

		// Zero-inference digital-silence sleep path: once `>= 10` consecutive 10 ms frames are
		// `<= -80 dBFS` AND the lookahead gate is closed with its 15 ms lookahead buffer flushed
		// silent (and no mode-switch crossfade is pending), skip RNNoise + DeepFilterNet3 DSP.
		if raw_input_db <= DIGITAL_SILENCE_DB {
			self.digital_silence_frames = self.digital_silence_frames.saturating_add(1);
			if self.digital_silence_frames >= DIGITAL_SILENCE_SLEEP_FRAMES
				&& !self.last_gate_open
				&& self.gate_closed_silence_frames >= LOOKAHEAD_FLUSH_FRAMES
				&& !self.crossfade_pending
			{
				if !self.digital_silence_sleeping {
					self.digital_silence_sleeping = true;
					self.filters.reset();
					self.declick.reset();
					self.gate.reset();
				}
				frame.fill(0.0);
				let (aligned_pre_db, floor_aligned) = if self.config.mode.uses_deep_filter() {
					let rn_w = self.rn_ring_idx;
					self.rn_vad_ring[rn_w] = 0.0;
					self.rn_ring_idx = (rn_w + 1) % RN_ALIGN_RING_LEN;

					let w = self.delay_write_idx;
					self.lsnr_delay[w] = -15.0;
					self.input_db_delay[w] = raw_input_db;
					let aligned_idx = (w + 1) % DELAY_RING_LEN;
					self.delay_write_idx = aligned_idx;

					let floor_aligned = if self.delay_primed_frames >= (DELAY_RING_LEN - 1) as u8 {
						true
					} else {
						self.delay_primed_frames += 1;
						false
					};
					(self.input_db_delay[aligned_idx], floor_aligned)
				} else {
					(raw_input_db, true)
				};
				let noise_floor_db = if floor_aligned {
					self.floor.update(aligned_pre_db, true)
				} else {
					self.floor.floor_db()
				};
				self.last_sample = 0.0;
				let instant_reduction = (aligned_pre_db - (-100.0)).clamp(0.0, 90.0);
				let red_alpha = if instant_reduction > self.smoothed_reduction_db {
					0.35
				} else {
					0.12
				};
				self.smoothed_reduction_db +=
					red_alpha * (instant_reduction - self.smoothed_reduction_db);
				let telemetry = FrameTelemetry {
					input_db: raw_input_db,
					output_db: -100.0,
					reduction_db: self.smoothed_reduction_db,
					noise_floor_db,
					lsnr_db: -15.0,
					speech_active: false,
					calibrated: self.floor.is_calibrated(),
				};
				self.last_telemetry = telemetry;
				return Ok(telemetry);
			}
		} else {
			self.digital_silence_frames = 0;
			self.gate_closed_silence_frames = 0;
			self.digital_silence_sleeping = false;
		}

		// Stage 1: 4th-order Butterworth HPF (`120 / 135 / 160 Hz`).
		self.filters.process_pre_hpf(frame);

		// Stage 2: 2 ms pre-neural De-Click guard (`-22 dB` strictly outside voice in `Studio`).
		self.declick.process_frame(frame, self.last_gate_open);

		// Stage 3: Neural denoising + Cross-VAD alignment.
		self.neural_frames_processed = self.neural_frames_processed.saturating_add(1);
		let (vad_prob, lookahead_vad, lsnr_db, aligned_pre_db, floor_aligned) =
			match self.config.mode {
				SuppressorMode::Off => unreachable!(),
				SuppressorMode::Balanced => {
					let rn = self
						.rnnoise
						.as_mut()
						.ok_or("RNNoise backend not initialized")?;
					for (dst, &src) in self.rnnoise_in.iter_mut().zip(frame.iter()) {
						*dst = (src * 32768.0).clamp(-32768.0, 32767.0);
					}
					let raw_prob = rn.process_frame(&mut self.rnnoise_out, &self.rnnoise_in);
					copy_rnnoise_out(frame, &self.rnnoise_out);
					let prob = if raw_prob.is_finite() {
						raw_prob.clamp(0.0, 1.0)
					} else {
						0.0
					};
					let approx_lsnr = -15.0 + prob * 40.0;
					(prob, 0.0, approx_lsnr, raw_input_db, true)
				}
				SuppressorMode::Maximum | SuppressorMode::Studio => {
					// Stage 3a: Parallel RNNoise Cross-VAD on pre-DFN3 frame (10 ms delay) ->
					// aligned by 2 frames to match DFN3's 30 ms output with 10 ms lookahead.
					let rn = self
						.rnnoise
						.as_mut()
						.ok_or("RNNoise Cross-VAD not initialized")?;
					for (dst, &src) in self.rnnoise_in.iter_mut().zip(frame.iter()) {
						*dst = (src * 32768.0).clamp(-32768.0, 32767.0);
					}
					let raw_prob = rn.process_frame(&mut self.rnnoise_out, &self.rnnoise_in);
					let rn_p = if raw_prob.is_finite() {
						raw_prob.clamp(0.0, 1.0)
					} else {
						0.0
					};
					let rn_w = self.rn_ring_idx;
					self.rn_vad_ring[rn_w] = rn_p;
					let rn_aligned_idx = (rn_w + 1) % RN_ALIGN_RING_LEN;
					let rn_la_idx = (rn_w + 2) % RN_ALIGN_RING_LEN;
					self.rn_ring_idx = rn_aligned_idx;
					let rn_aligned = self.rn_vad_ring[rn_aligned_idx];
					let rn_la = self.rn_vad_ring[rn_la_idx];

					// Stage 3b: Direct full-band DeepFilterNet3 (`min_db_thresh = -8.0`,
					// `post_filter_beta = 0.03`, `atten_lim_db = config.attenuation_limit_db`).
					let df = self
						.deep_filter
						.as_mut()
						.ok_or("DeepFilterNet3 backend not initialized")?;
					self.df_in.copy_from_slice(frame);
					let df_in_view = ArrayView2::from_shape((1, FRAME_SAMPLES), &self.df_in)
						.map_err(|_| "DeepFilterNet3 input view shape error")?;
					let df_out_view = ArrayViewMut2::from_shape((1, FRAME_SAMPLES), &mut frame[..])
						.map_err(|_| "DeepFilterNet3 output view shape error")?;
					let lsnr = df
						.process(df_in_view, df_out_view)
						.map_err(|_| "DeepFilterNet3 frame processing failed")?;
					sanitize_frame_in_place(frame);

					let finite_lsnr = if lsnr.is_finite() {
						lsnr.clamp(-20.0, 40.0)
					} else {
						-15.0
					};
					let w = self.delay_write_idx;
					self.lsnr_delay[w] = finite_lsnr;
					self.input_db_delay[w] = raw_input_db;
					let aligned_idx = (w + 1) % DELAY_RING_LEN;
					self.delay_write_idx = aligned_idx;

					let floor_aligned = if self.delay_primed_frames >= (DELAY_RING_LEN - 1) as u8 {
						true
					} else {
						self.delay_primed_frames += 1;
						false
					};

					(
						rn_aligned,
						rn_la,
						self.lsnr_delay[aligned_idx],
						self.input_db_delay[aligned_idx],
						floor_aligned,
					)
				}
			};

		// Stage 4: Optional post-neural 2nd-order Butterworth LPF (`10.5 kHz` Max, `9.0 kHz` Studio).
		self.filters.process_post_lpf(frame);

		// Stage 5a: Adaptive ambient noise floor telemetry aligned with backend delay.
		let noise_floor_db = if floor_aligned {
			let likely_noise = vad_prob < 0.25 && !self.last_gate_open;
			self.floor.update(aligned_pre_db, likely_noise)
		} else {
			self.floor.floor_db()
		};

		// Stage 5b: 15 ms (720-sample) Lookahead Dual-Threshold Hysteresis Voice Gate.
		let post_neural_db = mean_square_to_db(mean_square_8(frame));
		let speech_active = self
			.gate
			.process_frame(frame, post_neural_db, vad_prob, lookahead_vad);
		self.last_gate_open = speech_active;
		if !speech_active && raw_input_db <= DIGITAL_SILENCE_DB {
			self.gate_closed_silence_frames = self.gate_closed_silence_frames.saturating_add(1);
		} else {
			self.gate_closed_silence_frames = 0;
		}

		// Stage 6: Always-on `-1.0 dBFS` soft-knee safety limiter (no AGC boosting pauses).
		soft_limit_frame(frame);

		// Stage 7: Click-free 5 ms raised-cosine crossfade if we just hot-swapped modes.
		if self.crossfade_pending {
			apply_crossfade(frame, self.crossfade_from);
			self.crossfade_pending = false;
		}

		let output_db = sanitize_and_rms_db(frame);
		self.last_sample = frame[FRAME_SAMPLES - 1];

		let instant_reduction = (aligned_pre_db - output_db).clamp(0.0, 90.0);
		let red_alpha = if instant_reduction > self.smoothed_reduction_db {
			0.35
		} else {
			0.12
		};
		self.smoothed_reduction_db += red_alpha * (instant_reduction - self.smoothed_reduction_db);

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
			SuppressorMode::Maximum | SuppressorMode::Studio => {
				if self.rnnoise.is_none() {
					self.rnnoise = Some(init_rnnoise());
				}
				if self.deep_filter.is_none() {
					self.deep_filter = Some(acquire_deep_filter(config)?);
				}
			}
		}
		Ok(())
	}
}

fn init_rnnoise() -> Box<DenoiseState<'static>> {
	let model = RNNOISE_MODEL.get_or_init(RnnModel::default);
	let mut state = DenoiseState::with_model(model);
	state.process_frame(&mut [0.0; FRAME_SAMPLES], &[0.0; FRAME_SAMPLES]);
	state
}

fn build_pristine_deep_filter() -> Result<DfTract, &'static str> {
	let rp = RuntimeParams::default_with_ch(1)
		.with_atten_lim(DEFAULT_ATTENUATION_LIMIT_DB)
		.with_post_filter(DEFAULT_POST_FILTER_BETA)
		.with_thresholds(DF_MIN_DB_THRESH, DF_MAX_DB_ERB_THRESH, DF_MAX_DB_DF_THRESH);
	let mut df = DfTract::new(DfParams::default(), &rp)
		.map_err(|_| "Could not initialize DeepFilterNet3 inference engine")?;
	df.min_db_thresh = DF_MIN_DB_THRESH;
	Ok(df)
}

fn acquire_deep_filter(config: SuppressorConfig) -> Result<Box<DfTract>, &'static str> {
	let mut df = {
		let mut guard = IDLE_DEEP_FILTER
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		guard.take()
	}
	.map_or_else(build_pristine_deep_filter, Ok)?;
	df.set_atten_lim(config.attenuation_limit_db);
	df.set_pf_beta(config.post_filter_beta);
	df.min_db_thresh = DF_MIN_DB_THRESH;
	Ok(Box::new(df))
}

#[inline]
fn mean_square_to_db(mean_square: f32) -> f32 {
	(10.0 * mean_square.max(1e-10).log10()).clamp(-100.0, 0.0)
}

#[inline]
fn mean_square_8(samples: &[f32; FRAME_SAMPLES]) -> f32 {
	const { assert!(FRAME_SAMPLES.is_multiple_of(8)) };
	let mut acc = [0.0_f32; 8];
	for chunk in samples.as_chunks::<8>().0 {
		for (a, &s) in acc.iter_mut().zip(chunk.iter()) {
			*a += s * s;
		}
	}
	let energy = (acc[0] + acc[4]) + (acc[1] + acc[5]) + (acc[2] + acc[6]) + (acc[3] + acc[7]);
	energy * (1.0 / FRAME_SAMPLES as f32)
}

#[inline]
fn sanitize_frame_in_place(frame: &mut [f32; FRAME_SAMPLES]) {
	for slot in frame.iter_mut() {
		let raw = *slot;
		*slot = if raw.is_finite() {
			raw.clamp(-1.0, 1.0)
		} else {
			0.0
		};
	}
}

#[inline]
fn sanitize_and_mean_square_8(frame: &mut [f32; FRAME_SAMPLES]) -> f32 {
	const { assert!(FRAME_SAMPLES.is_multiple_of(8)) };
	let mut acc = [0.0_f32; 8];
	for chunk in frame.as_chunks_mut::<8>().0 {
		for (a, slot) in acc.iter_mut().zip(chunk.iter_mut()) {
			let raw = *slot;
			let clean = if raw.is_finite() {
				raw.clamp(-1.0, 1.0)
			} else {
				0.0
			};
			*slot = clean;
			*a += clean * clean;
		}
	}
	let energy = (acc[0] + acc[4]) + (acc[1] + acc[5]) + (acc[2] + acc[6]) + (acc[3] + acc[7]);
	energy * (1.0 / FRAME_SAMPLES as f32)
}

#[inline]
fn sanitize_and_rms_db(frame: &mut [f32; FRAME_SAMPLES]) -> f32 {
	mean_square_to_db(sanitize_and_mean_square_8(frame))
}

#[inline]
fn copy_rnnoise_out(frame: &mut [f32; FRAME_SAMPLES], rnnoise_out: &[f32; FRAME_SAMPLES]) {
	for (dst, &src) in frame.iter_mut().zip(rnnoise_out.iter()) {
		*dst = if src.is_finite() {
			(src * INV_PCM16_SCALE).clamp(-1.0, 1.0)
		} else {
			0.0
		};
	}
}

#[inline]
fn apply_crossfade(frame: &mut [f32; FRAME_SAMPLES], prev_sample: f32) {
	// Raised-cosine (half-Hann) S-curve decaying smoothly from the previous frame's final sample
	// into the incoming mode's output over 5 ms (240 samples) with zero step click and zero echo.
	let scale = std::f32::consts::PI / HOTSWAP_FADE_SAMPLES as f32;
	for (i, sample) in frame[..HOTSWAP_FADE_SAMPLES].iter_mut().enumerate() {
		let fade_in = 0.5 * (1.0 - ((i as f32 + 1.0) * scale).cos());
		*sample = prev_sample * (1.0 - fade_in) + *sample * fade_in;
	}
}

/// Computes finite RMS level in dBFS clamped to `[-100.0, 0.0]`.
#[inline]
pub fn rms_db(samples: &[f32]) -> f32 {
	if samples.is_empty() {
		return -100.0;
	}
	let mut acc = [0.0_f32; 8];
	let (chunks, rem) = samples.as_chunks::<8>();
	for chunk in chunks {
		for (a, &s) in acc.iter_mut().zip(chunk.iter()) {
			let clean = if s.is_finite() {
				s.clamp(-1.0, 1.0)
			} else {
				0.0
			};
			*a += clean * clean;
		}
	}
	let mut energy = (acc[0] + acc[4]) + (acc[1] + acc[5]) + (acc[2] + acc[6]) + (acc[3] + acc[7]);
	for &s in rem {
		if s.is_finite() {
			let c = s.clamp(-1.0, 1.0);
			energy += c * c;
		}
	}
	mean_square_to_db(energy / samples.len() as f32)
}
