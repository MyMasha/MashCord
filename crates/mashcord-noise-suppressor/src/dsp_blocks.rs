//! Allocation-free, RT-safe, finite/no-NaN DSP primitives for MashCord's validated Final modes:
//! - [`FilterBank`]: true 4th-order Butterworth HPF (`120 / 135 / 160 Hz`) + optional 2nd-order
//!   Butterworth LPF (`10.5 / 9.0 kHz`).
//! - [`TransientDeClicker`]: 2 ms (`96`-sample) micro-window pre-neural click guard (`-22 dB`
//!   strictly outside speech, used in `Studio` mode).
//! - [`LookaheadVoiceGate`]: 15 ms (`720`-sample) lookahead dual-threshold hysteresis voice gate
//!   (`-72 / -78 / -82 dB` pause floor, `240 / 250 / 260 ms` hold, `160 / 170 ms` release).
//! - [`soft_limit_frame`]: `-1.0 dBFS` soft-knee safety limiter (zero AGC pumping).

use crate::{FRAME_SAMPLES, SAMPLE_RATE};

/// Threshold below which biquad delay states flush to zero to prevent subnormal stalls.
const DENORMAL_FLUSH: f32 = 1e-24;

/// 2 ms micro-window length at 48 kHz (`480 / 96 = 5` sub-frames per 10 ms frame).
const MICRO_WIN: usize = 96;

/// Validated 15 ms lookahead delay in samples at 48 kHz (`15 * 48 = 720` samples).
pub(crate) const LOOKAHEAD_SAMPLES: usize = 720;

/// Fixed lookahead ring capacity (`20 ms` @ 48 kHz = `960` samples, >= `LOOKAHEAD_SAMPLES`).
const MAX_LOOKAHEAD_SAMPLES: usize = 960;

/// True 4th-order Butterworth pole Q factors: `1 / (2 cos(3*pi/8))` and `1 / (2 cos(pi/8))`.
const BUTTERWORTH4_Q1: f64 = 0.541_196_1;
const BUTTERWORTH4_Q2: f64 = 1.306_563_0;

/// Converts a dB value into a linear gain multiplier safely.
#[inline]
pub(crate) fn db_to_gain(db: f32) -> f32 {
	if db.is_finite() {
		10.0_f32.powf(db * 0.05)
	} else {
		1.0
	}
}

/// Direct Form II Transposed biquad filter with periodic denormal flushing.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Biquad {
	b0: f32,
	b1: f32,
	b2: f32,
	a1: f32,
	a2: f32,
	z1: f32,
	z2: f32,
}

impl Default for Biquad {
	fn default() -> Self {
		Self {
			b0: 1.0,
			b1: 0.0,
			b2: 0.0,
			a1: 0.0,
			a2: 0.0,
			z1: 0.0,
			z2: 0.0,
		}
	}
}

impl Biquad {
	pub(crate) fn highpass(cutoff_hz: f32, q: f64) -> Self {
		let mut b = Self::default();
		b.set_highpass(cutoff_hz, q);
		b
	}

	pub(crate) fn lowpass(cutoff_hz: f32, q: f64) -> Self {
		let mut b = Self::default();
		b.set_lowpass(cutoff_hz, q);
		b
	}

	pub(crate) fn set_highpass(&mut self, cutoff_hz: f32, q: f64) {
		let sr = f64::from(SAMPLE_RATE);
		let fc = f64::from(if cutoff_hz.is_finite() {
			cutoff_hz
		} else {
			120.0
		})
		.clamp(20.0, sr * 0.45);
		let q = q.clamp(0.25, 10.0);
		let w0 = 2.0 * std::f64::consts::PI * fc / sr;
		let cos_w0 = w0.cos();
		let alpha = w0.sin() / (2.0 * q);
		let a0 = 1.0 + alpha;
		self.b0 = (((1.0 + cos_w0) * 0.5) / a0) as f32;
		self.b1 = (-(1.0 + cos_w0) / a0) as f32;
		self.b2 = (((1.0 + cos_w0) * 0.5) / a0) as f32;
		self.a1 = ((-2.0 * cos_w0) / a0) as f32;
		self.a2 = ((1.0 - alpha) / a0) as f32;
	}

	pub(crate) fn set_lowpass(&mut self, cutoff_hz: f32, q: f64) {
		let sr = f64::from(SAMPLE_RATE);
		let fc = f64::from(if cutoff_hz.is_finite() {
			cutoff_hz
		} else {
			10_500.0
		})
		.clamp(100.0, sr * 0.45);
		let q = q.clamp(0.25, 10.0);
		let w0 = 2.0 * std::f64::consts::PI * fc / sr;
		let cos_w0 = w0.cos();
		let alpha = w0.sin() / (2.0 * q);
		let a0 = 1.0 + alpha;
		self.b0 = (((1.0 - cos_w0) * 0.5) / a0) as f32;
		self.b1 = ((1.0 - cos_w0) / a0) as f32;
		self.b2 = (((1.0 - cos_w0) * 0.5) / a0) as f32;
		self.a1 = ((-2.0 * cos_w0) / a0) as f32;
		self.a2 = ((1.0 - alpha) / a0) as f32;
	}

	#[inline]
	pub(crate) fn reset(&mut self) {
		self.z1 = 0.0;
		self.z2 = 0.0;
	}

	#[inline]
	pub(crate) fn process_sample(&mut self, x: f32) -> f32 {
		let y = self.b0 * x + self.z1;
		let mut z1 = self.b1 * x - self.a1 * y + self.z2;
		let mut z2 = self.b2 * x - self.a2 * y;
		if z1.abs() < DENORMAL_FLUSH {
			z1 = 0.0;
		}
		if z2.abs() < DENORMAL_FLUSH {
			z2 = 0.0;
		}
		self.z1 = z1;
		self.z2 = z2;
		y
	}

	#[inline]
	pub(crate) fn process_in_place(&mut self, samples: &mut [f32]) {
		let (b0, b1, b2, a1, a2) = (self.b0, self.b1, self.b2, self.a1, self.a2);
		let (mut z1, mut z2) = (self.z1, self.z2);
		for chunk in samples.chunks_mut(64) {
			for s in chunk {
				let x = *s;
				let y = b0 * x + z1;
				z1 = b1 * x - a1 * y + z2;
				z2 = b2 * x - a2 * y;
				*s = y;
			}
			if z1.abs() < DENORMAL_FLUSH {
				z1 = 0.0;
			}
			if z2.abs() < DENORMAL_FLUSH {
				z2 = 0.0;
			}
		}
		self.z1 = z1;
		self.z2 = z2;
	}
}

/// Cascaded 4th-order Butterworth HPF (`120 / 135 / 160 Hz`) + optional 2nd-order LPF (`10.5 / 9.0 kHz`).
#[derive(Clone, Debug)]
pub(crate) struct FilterBank {
	hpf_hz: f32,
	lpf_hz: f32,
	hpf1: Biquad,
	hpf2: Biquad,
	lpf: Biquad,
}

impl FilterBank {
	pub(crate) fn new(hpf_hz: f32, lpf_hz: f32) -> Self {
		let mut bank = Self {
			hpf_hz: 0.0,
			lpf_hz: 0.0,
			hpf1: Biquad::highpass(135.0, BUTTERWORTH4_Q1),
			hpf2: Biquad::highpass(135.0, BUTTERWORTH4_Q2),
			lpf: Biquad::lowpass(10_500.0, std::f64::consts::FRAC_1_SQRT_2),
		};
		bank.configure(hpf_hz, lpf_hz);
		bank
	}

	/// Updates cutoffs in place while preserving delay states (`z1`, `z2`) to prevent mode-switch clicks.
	pub(crate) fn configure(&mut self, hpf_hz: f32, lpf_hz: f32) {
		if (hpf_hz - self.hpf_hz).abs() > 0.1 {
			self.hpf_hz = hpf_hz;
			if hpf_hz > 0.0 {
				self.hpf1.set_highpass(hpf_hz, BUTTERWORTH4_Q1);
				self.hpf2.set_highpass(hpf_hz, BUTTERWORTH4_Q2);
			}
		}
		if (lpf_hz - self.lpf_hz).abs() > 1.0 {
			self.lpf_hz = lpf_hz;
			if lpf_hz > 0.0 {
				self.lpf
					.set_lowpass(lpf_hz, std::f64::consts::FRAC_1_SQRT_2);
			}
		}
	}

	#[inline]
	pub(crate) fn reset(&mut self) {
		self.hpf1.reset();
		self.hpf2.reset();
		self.lpf.reset();
	}

	/// Applies 4th-order Butterworth HPF before neural analysis.
	#[inline]
	pub(crate) fn process_pre_hpf(&mut self, frame: &mut [f32; FRAME_SAMPLES]) {
		if self.hpf_hz > 0.0 {
			self.hpf1.process_in_place(frame);
			self.hpf2.process_in_place(frame);
		}
	}

	/// Applies post-neural 2nd-order Butterworth LPF to suppress residual HF click/saliva ping.
	#[inline]
	pub(crate) fn process_post_lpf(&mut self, frame: &mut [f32; FRAME_SAMPLES]) {
		if self.lpf_hz > 0.0 {
			self.lpf.process_in_place(frame);
		}
	}
}

/// Configuration for the 2 ms sub-frame pre-neural anti-keyboard/de-click guard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DeClickParams {
	pub enabled: bool,
	pub sensitivity: f32,
	pub max_atten_db: f32,
	pub attack_ms: f32,
	pub release_ms: f32,
	pub speech_aware: bool,
	pub in_speech_hf_atten_db: f32,
}

impl DeClickParams {
	pub(crate) const OFF: Self = Self {
		enabled: false,
		sensitivity: 0.0,
		max_atten_db: 0.0,
		attack_ms: 0.8,
		release_ms: 16.0,
		speech_aware: true,
		in_speech_hf_atten_db: 0.0,
	};

	/// Validated `Studio` mode guard: `-22 dB` strictly outside confirmed speech (`in_speech = 0 dB`).
	pub(crate) const STUDIO: Self = Self {
		enabled: true,
		sensitivity: 0.55,
		max_atten_db: 22.0,
		attack_ms: 0.8,
		release_ms: 16.0,
		speech_aware: true,
		in_speech_hf_atten_db: 0.0,
	};
}

/// Sub-frame (2 ms = 96 samples) anti-keyboard & click suppressor comparing HF (`>2.5 kHz`)
/// impulse crest/slew/jump against vocal fundamental (`120–900 Hz`) energy.
#[derive(Clone, Debug)]
pub(crate) struct TransientDeClicker {
	params: DeClickParams,
	hf_split: Biquad,
	vf_hpf: Biquad,
	vf_lpf: Biquad,
	bg_hf_rms: f32,
	prev_sample: f32,
	broadband_gain: f32,
	hf_clamp_gain: f32,
}

impl TransientDeClicker {
	pub(crate) fn new(params: DeClickParams) -> Self {
		Self {
			params,
			hf_split: Biquad::highpass(2500.0, std::f64::consts::FRAC_1_SQRT_2),
			vf_hpf: Biquad::highpass(120.0, std::f64::consts::FRAC_1_SQRT_2),
			vf_lpf: Biquad::lowpass(900.0, std::f64::consts::FRAC_1_SQRT_2),
			bg_hf_rms: 1e-4,
			prev_sample: 0.0,
			broadband_gain: 1.0,
			hf_clamp_gain: 1.0,
		}
	}

	pub(crate) fn configure(&mut self, params: DeClickParams) {
		if self.params.enabled != params.enabled {
			self.reset();
		}
		self.params = params;
	}

	pub(crate) fn reset(&mut self) {
		self.hf_split.reset();
		self.vf_hpf.reset();
		self.vf_lpf.reset();
		self.bg_hf_rms = 1e-4;
		self.prev_sample = 0.0;
		self.broadband_gain = 1.0;
		self.hf_clamp_gain = 1.0;
	}

	/// Processes one 10 ms frame in five 2 ms (`96`-sample) micro-windows, strictly allocation-free.
	pub(crate) fn process_frame(
		&mut self,
		frame: &mut [f32; FRAME_SAMPLES],
		speech_confirmed: bool,
	) {
		if !self.params.enabled || self.params.max_atten_db <= 0.1 {
			self.broadband_gain = 1.0;
			self.hf_clamp_gain = 1.0;
			return;
		}

		const { assert!(FRAME_SAMPLES.is_multiple_of(MICRO_WIN)) };
		let sens = self.params.sensitivity.clamp(0.0, 1.0);
		let hf_vf_thresh_db = 4.0 - sens * 10.0;
		let jump_thresh = 3.8 - sens * 2.0;
		let crest_thresh = 4.6 - sens * 1.8;
		let slew_thresh = 0.08 - sens * 0.055;
		let min_hf_rms = 0.0018 - sens * 0.0012;

		let min_bb_gain = db_to_gain(-self.params.max_atten_db.clamp(0.0, 48.0));
		let min_hf_gain = db_to_gain(-self.params.in_speech_hf_atten_db.clamp(0.0, 36.0));

		let atk_tau = (self.params.attack_ms.clamp(0.3, 5.0) * 48.0 / 4.5).max(1.0);
		let rel_tau = (self.params.release_ms.clamp(5.0, 50.0) * 48.0 / 3.0).max(1.0);
		let atk_alpha = 1.0 - (-1.0 / atk_tau).exp();
		let rel_alpha = 1.0 - (-1.0 / rel_tau).exp();

		let mut hf_win = [0.0_f32; MICRO_WIN];

		for chunk in frame.as_chunks_mut::<MICRO_WIN>().0 {
			let mut hf_sq = 0.0_f32;
			let mut vf_sq = 0.0_f32;
			let mut tot_sq = 0.0_f32;
			let mut peak = 0.0_f32;
			let mut max_slew = 0.0_f32;
			let mut prev = self.prev_sample;

			for (i, &x) in chunk.iter().enumerate() {
				let hf = self.hf_split.process_sample(x);
				hf_win[i] = hf;
				let vf = self.vf_lpf.process_sample(self.vf_hpf.process_sample(x));
				hf_sq += hf * hf;
				vf_sq += vf * vf;
				tot_sq += x * x;
				let ax = x.abs();
				if ax > peak {
					peak = ax;
				}
				let slew = (x - prev).abs();
				if slew > max_slew {
					max_slew = slew;
				}
				prev = x;
			}
			self.prev_sample = prev;

			let inv_w = 1.0 / MICRO_WIN as f32;
			let hf_rms = (hf_sq * inv_w).sqrt();
			let vf_rms = (vf_sq * inv_w).sqrt();
			let tot_rms = (tot_sq * inv_w).sqrt();

			let crest = peak / (tot_rms + 1e-6);
			let hf_vf_db = 20.0 * ((hf_rms + 1e-7) / (vf_rms + 1e-7)).log10();
			let hf_jump = hf_rms / (self.bg_hf_rms + 2e-5);

			let sharp_impulse =
				hf_jump > jump_thresh || crest > crest_thresh || max_slew > slew_thresh;
			let is_click = hf_rms > min_hf_rms && hf_vf_db > hf_vf_thresh_db && sharp_impulse;

			if !is_click {
				let bg_alpha = if hf_rms < self.bg_hf_rms { 0.12 } else { 0.02 };
				self.bg_hf_rms =
					(self.bg_hf_rms + bg_alpha * (hf_rms - self.bg_hf_rms)).clamp(1e-5, 0.25);
			}

			let (target_bb, target_hf) = if is_click {
				if self.params.speech_aware && speech_confirmed {
					(1.0, min_hf_gain)
				} else {
					(min_bb_gain, 1.0)
				}
			} else {
				(1.0, 1.0)
			};

			let mut bb_g = self.broadband_gain;
			let mut hf_g = self.hf_clamp_gain;
			for (s, &hf_s) in chunk.iter_mut().zip(hf_win.iter()) {
				let a_bb = if target_bb < bb_g {
					atk_alpha
				} else {
					rel_alpha
				};
				bb_g += a_bb * (target_bb - bb_g);

				let a_hf = if target_hf < hf_g {
					atk_alpha
				} else {
					rel_alpha
				};
				hf_g += a_hf * (target_hf - hf_g);

				let mut y = *s;
				if hf_g < 0.999 {
					y -= hf_s * (1.0 - hf_g);
				}
				*s = (y * bb_g).clamp(-1.0, 1.0);
			}
			self.broadband_gain = bb_g;
			self.hf_clamp_gain = hf_g;
		}
	}
}

/// Validated parameters for [`LookaheadVoiceGate`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LookaheadGateParams {
	pub open_db: f32,
	pub close_db: f32,
	pub vad_open: f32,
	pub vad_close: f32,
	pub min_onset_frames: u8,
	pub floor_db: f32,
	pub attack_ms: f32,
	pub hold_frames: u16,
	pub release_ms: f32,
}

impl LookaheadGateParams {
	/// `Balanced` (Fusion `#016 + #017`): `-72 dB` floor, `vad 0.74/0.32`, `onset 20 ms`, `hold 240 ms`, `release 160 ms`.
	pub(crate) const BALANCED: Self = Self {
		open_db: -40.0,
		close_db: -48.0,
		vad_open: 0.74,
		vad_close: 0.32,
		min_onset_frames: 2,
		floor_db: -72.0,
		attack_ms: 2.0,
		hold_frames: 24,
		release_ms: 160.0,
	};

	/// `Maximum` (Fusion `#026 + #075 + #016/#017`): `-78 dB` floor, `vad 0.68/0.30`, `onset 20 ms`, `hold 250 ms`, `release 170 ms`.
	pub(crate) const MAXIMUM: Self = Self {
		open_db: -40.0,
		close_db: -48.0,
		vad_open: 0.68,
		vad_close: 0.30,
		min_onset_frames: 2,
		floor_db: -78.0,
		attack_ms: 2.0,
		hold_frames: 25,
		release_ms: 170.0,
	};

	/// `Studio` (Fusion `#075+ + #026`): `-82 dB` floor, `vad 0.68/0.30`, `onset 30 ms`, `hold 260 ms`, `release 170 ms`.
	pub(crate) const STUDIO: Self = Self {
		open_db: -40.0,
		close_db: -48.0,
		vad_open: 0.68,
		vad_close: 0.30,
		min_onset_frames: 3,
		floor_db: -82.0,
		attack_ms: 2.0,
		hold_frames: 26,
		release_ms: 170.0,
	};
}

/// Fixed-capacity 15 ms (`720`-sample) lookahead dual-threshold hysteresis voice gate.
#[derive(Clone, Debug)]
pub(crate) struct LookaheadVoiceGate {
	params: LookaheadGateParams,
	ring: [f32; MAX_LOOKAHEAD_SAMPLES],
	write_idx: usize,
	gate_open: bool,
	onset_count: u8,
	hold_frames_left: u16,
	envelope_gain: f32,
}

impl LookaheadVoiceGate {
	pub(crate) fn new(params: LookaheadGateParams) -> Self {
		Self {
			params,
			ring: [0.0; MAX_LOOKAHEAD_SAMPLES],
			write_idx: 0,
			gate_open: false,
			onset_count: 0,
			hold_frames_left: 0,
			envelope_gain: db_to_gain(params.floor_db),
		}
	}

	/// Updates gate parameters in place while keeping the lookahead audio ring continuous.
	#[inline]
	pub(crate) fn configure(&mut self, params: LookaheadGateParams) {
		self.params = params;
		self.hold_frames_left = self.hold_frames_left.min(params.hold_frames.clamp(1, 60));
	}

	/// Clears the lookahead delay ring and resets the gate to its closed floor state.
	#[inline]
	pub(crate) fn reset(&mut self) {
		self.ring.fill(0.0);
		self.write_idx = 0;
		self.gate_open = false;
		self.onset_count = 0;
		self.hold_frames_left = 0;
		self.envelope_gain = db_to_gain(self.params.floor_db);
	}

	/// Evaluates dual energy+VAD hysteresis on the un-delayed post-neural frame, shifts audio
	/// through the 15 ms (`720`-sample) lookahead ring, and applies exponential attack/release.
	#[inline]
	pub(crate) fn process_frame(
		&mut self,
		frame: &mut [f32; FRAME_SAMPLES],
		post_neural_rms_db: f32,
		vad_prob: f32,
		lookahead_vad: f32,
	) -> bool {
		// 1. Shift audio through fixed 15 ms (720-sample) lookahead ring.
		let mut w = self.write_idx;
		for sample in frame.iter_mut() {
			let read_idx = if w >= LOOKAHEAD_SAMPLES {
				w - LOOKAHEAD_SAMPLES
			} else {
				w + MAX_LOOKAHEAD_SAMPLES - LOOKAHEAD_SAMPLES
			};
			let delayed = self.ring[read_idx];
			self.ring[w] = *sample;
			w += 1;
			if w == MAX_LOOKAHEAD_SAMPLES {
				w = 0;
			}
			*sample = delayed;
		}
		self.write_idx = w;

		// 2. Evaluate dual-threshold hysteresis (`AndEnergyVad`) on un-delayed metrics.
		let energy_ok = if self.gate_open {
			post_neural_rms_db >= self.params.close_db
		} else {
			post_neural_rms_db >= self.params.open_db
		};

		let eff_vad = vad_prob
			.clamp(0.0, 1.0)
			.max(lookahead_vad.clamp(0.0, 1.0) * 0.90);
		let vad_ok = if self.gate_open {
			eff_vad >= self.params.vad_close
		} else {
			eff_vad >= self.params.vad_open
		};

		let raw_trigger = energy_ok && vad_ok;
		let min_onset = self.params.min_onset_frames.clamp(1, 4);
		let hold_frames = self.params.hold_frames.clamp(1, 60);

		if self.gate_open {
			if raw_trigger {
				self.hold_frames_left = hold_frames;
			} else if self.hold_frames_left > 0 {
				self.hold_frames_left -= 1;
			} else {
				self.gate_open = false;
				self.onset_count = 0;
			}
		} else if raw_trigger {
			self.onset_count = self.onset_count.saturating_add(1);
			if self.onset_count >= min_onset {
				self.gate_open = true;
				self.hold_frames_left = hold_frames;
			}
		} else {
			self.onset_count = 0;
		}

		// 3. Per-sample exponential attack/release envelope (click-free).
		let floor_gain = db_to_gain(self.params.floor_db.clamp(-96.0, -6.0));
		let target_gain = if self.gate_open { 1.0 } else { floor_gain };
		let mut g = self.envelope_gain;
		if (g - target_gain).abs() < 1e-6 && target_gain >= 0.9999 {
			self.envelope_gain = 1.0;
			return self.gate_open;
		}

		let atk_samples = (self.params.attack_ms.clamp(0.5, 25.0) * 48.0).max(1.0);
		let rel_samples = (self.params.release_ms.clamp(10.0, 350.0) * 48.0).max(1.0);
		let atk_alpha = 1.0 - (-1.0 / atk_samples).exp();
		let rel_alpha = 1.0 - (-1.0 / rel_samples).exp();

		for sample in frame.iter_mut() {
			let alpha = if target_gain > g {
				atk_alpha
			} else {
				rel_alpha
			};
			g += alpha * (target_gain - g);
			*sample = (*sample * g).clamp(-1.0, 1.0);
		}
		if (g - target_gain).abs() < 1e-6 {
			g = target_gain;
		}
		self.envelope_gain = g;
		self.gate_open
	}
}

/// Always-on `-1.0 dBFS` soft-knee safety limiter with an 8-lane fast scan when under knee.
#[inline]
pub(crate) fn soft_limit_frame(frame: &mut [f32; FRAME_SAMPLES]) {
	const KNEE: f32 = 0.891_25;
	const HEADROOM: f32 = 1.0 - KNEE;
	const INV_HEADROOM: f32 = 1.0 / HEADROOM;
	const { assert!(FRAME_SAMPLES.is_multiple_of(8)) };

	let mut needs_limit = false;
	for chunk in frame.as_chunks::<8>().0 {
		let mut exceeds = false;
		for &x in chunk {
			exceeds |= !(-KNEE..=KNEE).contains(&x);
		}
		if exceeds {
			needs_limit = true;
			break;
		}
	}
	if !needs_limit {
		return;
	}

	for sample in frame.iter_mut() {
		let x = *sample;
		if !x.is_finite() {
			*sample = 0.0;
		} else if !(-KNEE..=KNEE).contains(&x) {
			let excess = (x.abs() - KNEE) * INV_HEADROOM;
			let limited = KNEE + HEADROOM * excess.tanh();
			*sample = limited.copysign(x).clamp(-1.0, 1.0);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn fourth_order_hpf_and_lpf_shape_band_edges_cleanly() {
		let mut bank = FilterBank::new(160.0, 9_000.0);
		// 50 Hz desk rumble must drop > 25 dB under 4th-order 160 Hz HPF.
		let (mut in_e, mut out_e) = (0.0_f64, 0.0_f64);
		for f in 0..40 {
			let mut frame: [f32; FRAME_SAMPLES] = std::array::from_fn(|i| {
				let t = (f * FRAME_SAMPLES + i) as f32 / SAMPLE_RATE as f32;
				0.3 * (std::f32::consts::TAU * 50.0 * t).sin()
			});
			let raw_e: f64 = frame.iter().map(|&s| f64::from(s * s)).sum();
			bank.process_pre_hpf(&mut frame);
			let filt_e: f64 = frame.iter().map(|&s| f64::from(s * s)).sum();
			if f >= 15 {
				in_e += raw_e;
				out_e += filt_e;
			}
		}
		let rumble_atten = 10.0 * (in_e / out_e.max(1e-12)).log10();
		assert!(
			rumble_atten > 25.0,
			"expected > 25 dB 50 Hz attenuation, got {rumble_atten:.1} dB"
		);

		// 1 kHz speech midrange passes with < 0.2 dB loss through both HPF + LPF.
		bank.reset();
		let (mut mid_in, mut mid_out) = (0.0_f64, 0.0_f64);
		for f in 0..40 {
			let mut frame: [f32; FRAME_SAMPLES] = std::array::from_fn(|i| {
				let t = (f * FRAME_SAMPLES + i) as f32 / SAMPLE_RATE as f32;
				0.3 * (std::f32::consts::TAU * 1000.0 * t).sin()
			});
			let raw_e: f64 = frame.iter().map(|&s| f64::from(s * s)).sum();
			bank.process_pre_hpf(&mut frame);
			bank.process_post_lpf(&mut frame);
			let filt_e: f64 = frame.iter().map(|&s| f64::from(s * s)).sum();
			if f >= 15 {
				mid_in += raw_e;
				mid_out += filt_e;
			}
		}
		let mid_loss = 10.0 * (mid_in / mid_out.max(1e-12)).log10();
		assert!(
			mid_loss.abs() < 0.2,
			"expected < 0.2 dB 1 kHz loss, got {mid_loss:.2} dB"
		);
	}

	#[test]
	fn studio_declicker_attenuates_click_outside_speech_but_preserves_in_speech() {
		let mut dc = TransientDeClicker::new(DeClickParams::STUDIO);
		let mut quiet = [0.0_f32; FRAME_SAMPLES];
		for _ in 0..5 {
			dc.process_frame(&mut quiet, false);
		}
		let click: [f32; FRAME_SAMPLES] = std::array::from_fn(|i| {
			if i < 192 {
				let env = (-(i as f32) / 55.0).exp();
				let t = i as f32 / SAMPLE_RATE as f32;
				0.45 * env * (std::f32::consts::TAU * 4500.0 * t).sin()
			} else {
				0.0
			}
		});
		let in_e: f64 = click.iter().map(|&s| f64::from(s * s)).sum();

		let mut non_speech = click;
		dc.process_frame(&mut non_speech, false);
		let non_speech_e: f64 = non_speech.iter().map(|&s| f64::from(s * s)).sum();
		let atten_db = 10.0 * (in_e / non_speech_e.max(1e-12)).log10();
		assert!(
			atten_db > 7.5,
			"expected > 7.5 dB click attenuation outside speech, got {atten_db:.1} dB"
		);

		dc.reset();
		for _ in 0..5 {
			dc.process_frame(&mut quiet, false);
		}
		let mut in_speech = click;
		dc.process_frame(&mut in_speech, true);
		let in_speech_e: f64 = in_speech.iter().map(|&s| f64::from(s * s)).sum();
		let speech_loss = 10.0 * (in_e / in_speech_e.max(1e-12)).log10();
		assert!(
			speech_loss.abs() < 0.1,
			"Studio de-clicker must leave confirmed speech untouched, got {speech_loss:.2} dB"
		);
	}

	#[test]
	fn lookahead_gate_rejects_single_frame_click_and_holds_tail() {
		let mut gate = LookaheadVoiceGate::new(LookaheadGateParams::MAXIMUM);
		let mut click = [0.25_f32; FRAME_SAMPLES];
		assert!(!gate.process_frame(&mut click, -15.0, 0.9, 0.0));

		let mut max_leaked = 0.0_f32;
		for _ in 0..3 {
			let mut sil = [0.0_f32; FRAME_SAMPLES];
			assert!(!gate.process_frame(&mut sil, -90.0, 0.0, 0.0));
			for &s in &sil {
				max_leaked = max_leaked.max(s.abs());
			}
		}
		assert!(
			max_leaked < 0.002,
			"1-frame click leaked through 15 ms lookahead gate: peak={max_leaked}"
		);
	}
}
