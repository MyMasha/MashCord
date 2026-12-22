//! High-signal acoustic, real-time safety, and regression tests for mashcord-noise-suppressor.

use mashcord_noise_suppressor::{
	AdaptiveNoiseFloor, BiquadHighPass, CALIBRATION_FRAMES, DEFAULT_RING_FRAMES, FRAME_SAMPLES,
	IntelligentVad, MonoResampler, NoiseSuppressor, SAMPLE_RATE, SoftDynamics, SuppressorConfig,
	SuppressorMode, capture_ring, rms_db,
};

/// Deterministic LCG white noise generator in `[-1.0, 1.0]`.
struct Lcg(u64);
impl Lcg {
	fn next_f32(&mut self) -> f32 {
		self.0 = self
			.0
			.wrapping_mul(6364136223846793005)
			.wrapping_add(1442695040888963407);
		let bits = ((self.0 >> 40) as i32) - (1 << 23);
		(bits as f32) / (1u32 << 23) as f32
	}
}

/// Generates a synthetic harmonic speech-like vowel signal (F0 = 140 Hz + formants at 560, 1400, 2600 Hz).
fn synth_speech_sample(t: f32) -> f32 {
	let tau = std::f32::consts::TAU;
	let env = 0.65 + 0.35 * (tau * 3.0 * t).sin();
	let s = 0.45 * (tau * 140.0 * t).sin()
		+ 0.30 * (tau * 280.0 * t).sin()
		+ 0.28 * (tau * 560.0 * t).sin()
		+ 0.18 * (tau * 1400.0 * t).sin()
		+ 0.10 * (tau * 2600.0 * t).sin();
	(s * env * 0.22).clamp(-0.9, 0.9)
}

#[test]
fn butterworth_hpf_attenuates_desk_rumble_and_preserves_speech_band() {
	let mut hpf = BiquadHighPass::new(SAMPLE_RATE, 75.0);
	// Feed 0.4 s of 35 Hz desk rumble (below cutoff) -> expect > 12 dB attenuation.
	let mut rumble_in_energy = 0.0_f64;
	let mut rumble_out_energy = 0.0_f64;
	for i in 0..19_200 {
		let t = i as f32 / SAMPLE_RATE as f32;
		let x = 0.3 * (std::f32::consts::TAU * 35.0 * t).sin();
		let y = hpf.process_sample(x);
		if i >= 9_600 {
			rumble_in_energy += f64::from(x * x);
			rumble_out_energy += f64::from(y * y);
		}
	}
	let rumble_atten_db = 10.0 * (rumble_in_energy / rumble_out_energy.max(1e-12)).log10();
	assert!(
		rumble_atten_db > 12.0,
		"35 Hz rumble should attenuate > 12 dB, got {rumble_atten_db:.2} dB"
	);

	// Feed 0.4 s of 500 Hz speech fundamental -> expect < 0.3 dB loss.
	hpf.reset();
	let mut speech_in_energy = 0.0_f64;
	let mut speech_out_energy = 0.0_f64;
	for i in 0..19_200 {
		let t = i as f32 / SAMPLE_RATE as f32;
		let x = 0.3 * (std::f32::consts::TAU * 500.0 * t).sin();
		let y = hpf.process_sample(x);
		if i >= 9_600 {
			speech_in_energy += f64::from(x * x);
			speech_out_energy += f64::from(y * y);
		}
	}
	let speech_loss_db = 10.0 * (speech_in_energy / speech_out_energy.max(1e-12)).log10();
	assert!(
		speech_loss_db.abs() < 0.3,
		"500 Hz speech should pass nearly untouched, got {speech_loss_db:.2} dB"
	);
}

#[test]
fn lock_free_ring_and_rubato_resampler_produce_exact_480_sample_frames() {
	let (mut tx, mut rx) = capture_ring(DEFAULT_RING_FRAMES);
	let mut resampler = MonoResampler::new(44_100).expect("44.1 kHz resampler");

	// Generate 1.0 s of continuous 1 kHz tone at 44.1 kHz, fed in irregular callback chunk sizes.
	let total_44k = 44_100usize;
	let input: Vec<f32> = (0..total_44k)
		.map(|i| 0.4 * (std::f32::consts::TAU * 1000.0 * i as f32 / 44_100.0).sin())
		.collect();

	let chunk_sizes = [128usize, 257, 511, 64, 333];
	let mut cursor = 0usize;
	let mut step = 0usize;
	let mut produced_frames = 0usize;
	let mut all_out = Vec::with_capacity(48_000);
	while cursor < input.len() {
		let len = chunk_sizes[step % chunk_sizes.len()].min(input.len() - cursor);
		step += 1;
		resampler
			.push_and_drain(&input[cursor..cursor + len], |frame| {
				assert_eq!(tx.push_samples(frame), FRAME_SAMPLES);
			})
			.expect("resample succeeds");
		cursor += len;
		let mut out = [0.0; FRAME_SAMPLES];
		while rx.pop_frame(&mut out) {
			produced_frames += 1;
			assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
			all_out.extend_from_slice(&out);
		}
	}
	assert_eq!(tx.dropped_samples(), 0);
	// 1.0 s @ 44.1 kHz -> 100 ideal 10 ms frames at 48 kHz minus bounded resampler startup delay.
	assert!(
		(96..=100).contains(&produced_frames),
		"expected 96..=100 resampled 10 ms frames from 1.0 s input without sample loss, got {produced_frames}"
	);
	// Steady-state 1 kHz tone @ 48 kHz (amp 0.4) has max theoretical derivative 0.4 * 2*pi*1000/48000 ≈ 0.0524.
	// Any dropped/duplicated sample across frame boundaries would cause a much larger step jump.
	let steady = &all_out[FRAME_SAMPLES * 5..all_out.len() - FRAME_SAMPLES * 2];
	let max_step = steady
		.windows(2)
		.map(|w| (w[1] - w[0]).abs())
		.fold(0.0_f32, f32::max);
	assert!(
		max_step < 0.065,
		"44.1->48 kHz resampled 1 kHz tone must remain continuous across frame boundaries, max step = {max_step:.4}"
	);

	// Also exercise the windowed-sinc fallback backend (22.05 kHz -> 48 kHz) for continuity.
	let mut sinc = MonoResampler::new(22_050).expect("22.05 kHz sinc resampler");
	let sinc_in: Vec<f32> = (0..11_025)
		.map(|i| 0.4 * (std::f32::consts::TAU * 1000.0 * i as f32 / 22_050.0).sin())
		.collect();
	let mut sinc_out = Vec::with_capacity(24_000);
	for chunk in sinc_in.chunks(191) {
		sinc.push_and_drain(chunk, |frame| sinc_out.extend_from_slice(frame))
			.expect("sinc resample");
	}
	assert!(
		sinc_out.len() / FRAME_SAMPLES >= 45,
		"22.05->48 kHz sinc resampler lost samples: only {} frames",
		sinc_out.len() / FRAME_SAMPLES
	);
	let sinc_steady = &sinc_out[FRAME_SAMPLES * 4..sinc_out.len() - FRAME_SAMPLES * 2];
	let sinc_max_step = sinc_steady
		.windows(2)
		.map(|w| (w[1] - w[0]).abs())
		.fold(0.0_f32, f32::max);
	assert!(
		sinc_max_step < 0.065,
		"22.05->48 kHz sinc resampled tone had discontinuity step {sinc_max_step:.4}"
	);
}

#[test]
fn adaptive_noise_floor_calibrates_in_500ms_even_with_brief_speech_bursts() {
	let mut floor = AdaptiveNoiseFloor::new();
	assert!(!floor.is_calibrated());
	for i in 0..CALIBRATION_FRAMES {
		// Ambient room fan at -48 dBFS with brief loud speech spikes on 20% of frames.
		let db = if i % 5 == 0 { -20.0 } else { -48.0 };
		floor.update(db, i % 5 != 0);
	}
	assert!(floor.is_calibrated());
	assert!(
		(floor.floor_db() - (-48.0)).abs() <= 2.0,
		"25th percentile floor should ignore brief speech bursts, got {:.1} dBFS",
		floor.floor_db()
	);
}

/// Generates a realistic formant-weighted voiced speech sequence with natural pitch intonation
/// (145..205 Hz) and 4.2 Hz syllable modulation (stationary unmodulated tones look like hum to DFN3).
fn gen_voiced_speech_frames(count: usize, scale: f32) -> Vec<[f32; FRAME_SAMPLES]> {
	let mut frames = Vec::with_capacity(count);
	let mut phase = 0.0_f64;
	for f in 0..count {
		let mut frame = [0.0_f32; FRAME_SAMPLES];
		for (i, s) in frame.iter_mut().enumerate() {
			let n = (f * FRAME_SAMPLES + i) as f64;
			let t = n / f64::from(SAMPLE_RATE);
			let f0 = 175.0
				+ 26.0 * (std::f64::consts::TAU * 2.3 * t).sin()
				+ 8.0 * (std::f64::consts::TAU * 5.7 * t).sin();
			let syllable = 0.55 + 0.45 * (std::f64::consts::TAU * 4.2 * t).sin().powi(2);
			phase += std::f64::consts::TAU * f0 / f64::from(SAMPLE_RATE);
			let v = 0.12 * phase.sin()
				+ 0.19 * (2.0 * phase).sin()
				+ 0.23 * (3.0 * phase).sin()
				+ 0.12 * (4.0 * phase).sin()
				+ 0.07 * (5.0 * phase).sin()
				+ 0.08 * (8.0 * phase).sin()
				+ 0.07 * (9.0 * phase).sin()
				+ 0.04 * (11.0 * phase).sin();
			*s = ((v * syllable) as f32 * scale).clamp(-1.0, 1.0);
		}
		frames.push(frame);
	}
	frames
}

fn gen_keyboard_click_frames(count: usize) -> Vec<[f32; FRAME_SAMPLES]> {
	let mut frames = Vec::with_capacity(count);
	for f in 0..count {
		let mut frame = [0.0_f32; FRAME_SAMPLES];
		if f % 15 == 5 {
			for (i, s) in frame.iter_mut().enumerate().take(260) {
				let t = i as f32 / SAMPLE_RATE as f32;
				let env_hf = (-(i as f32) / 55.0).exp();
				let env_lo = (-(i as f32) / 90.0).exp();
				let hf = 0.35 * env_hf * (std::f32::consts::TAU * 3600.0 * t).sin()
					+ 0.25 * env_hf * (std::f32::consts::TAU * 6100.0 * t).sin();
				let thump = 0.14 * env_lo * (std::f32::consts::TAU * 115.0 * t).sin();
				*s = (hf + thump).clamp(-1.0, 1.0);
			}
		}
		frames.push(frame);
	}
	frames
}

fn gen_breath_frames(count: usize) -> Vec<[f32; FRAME_SAMPLES]> {
	let mut lcg: u32 = 0xDEAD_BEEF;
	let mut frames = Vec::with_capacity(count);
	let mut prev = 0.0_f32;
	for _ in 0..count {
		let mut frame = [0.0_f32; FRAME_SAMPLES];
		for s in frame.iter_mut() {
			lcg = lcg.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
			let white = ((lcg >> 8) as f32 / (1u32 << 24) as f32) * 2.0 - 1.0;
			let hp = white - 0.55 * prev;
			prev = white;
			*s = (hp * 0.065).clamp(-1.0, 1.0);
		}
		frames.push(frame);
	}
	frames
}

fn gen_sentence_with_quiet_tail(
	loud_frames: usize,
	tail_frames: usize,
) -> Vec<[f32; FRAME_SAMPLES]> {
	let mut frames = Vec::with_capacity(loud_frames + tail_frames);
	let mut phase = 0.0_f64;
	for f in 0..(loud_frames + tail_frames) {
		let mut frame = [0.0_f32; FRAME_SAMPLES];
		let scale = if f < loud_frames {
			0.75_f32
		} else {
			let progress = (f - loud_frames) as f32 / tail_frames.max(1) as f32;
			0.10 * (1.0 - 0.60 * progress)
		};
		for (i, s) in frame.iter_mut().enumerate() {
			let n = (f * FRAME_SAMPLES + i) as f64;
			let t = n / f64::from(SAMPLE_RATE);
			let f0 = 175.0
				+ 26.0 * (std::f64::consts::TAU * 2.3 * t).sin()
				+ 8.0 * (std::f64::consts::TAU * 5.7 * t).sin();
			let syllable = 0.55 + 0.45 * (std::f64::consts::TAU * 4.2 * t).sin().powi(2);
			phase += std::f64::consts::TAU * f0 / f64::from(SAMPLE_RATE);
			let v = 0.12 * phase.sin()
				+ 0.19 * (2.0 * phase).sin()
				+ 0.23 * (3.0 * phase).sin()
				+ 0.12 * (4.0 * phase).sin()
				+ 0.07 * (5.0 * phase).sin()
				+ 0.08 * (8.0 * phase).sin()
				+ 0.07 * (9.0 * phase).sin();
			*s = ((v * syllable) as f32 * scale).clamp(-1.0, 1.0);
		}
		frames.push(frame);
	}
	frames
}

fn eval_rms_db(
	engine: &mut NoiseSuppressor,
	frames: &[[f32; FRAME_SAMPLES]],
	skip_warmup: usize,
) -> f32 {
	engine.reset_stream_state().expect("reset state");
	let mut sum_sq = 0.0_f64;
	let mut count = 0usize;
	for (idx, src) in frames.iter().enumerate() {
		let mut f = *src;
		let tel = engine.process_frame(&mut f).expect("process frame");
		assert!(tel.input_db.is_finite() && tel.output_db.is_finite());
		assert!(f.iter().all(|s| s.is_finite() && (-1.0..=1.0).contains(s)));
		if idx >= skip_warmup {
			for &s in &f {
				sum_sq += f64::from(s) * f64::from(s);
			}
			count += FRAME_SAMPLES;
		}
	}
	let ms = (sum_sq / count.max(1) as f64).max(1e-10);
	(10.0 * ms.log10()) as f32
}

#[test]
fn deep_filter_balanced_and_studio_suppress_stationary_and_keyboard_noise_with_positive_snr_gain() {
	let speech_frames = gen_voiced_speech_frames(80, 0.75);
	for mode in [
		SuppressorMode::Balanced,
		SuppressorMode::Maximum,
		SuppressorMode::Studio,
	] {
		let mut engine = NoiseSuppressor::new(SuppressorConfig {
			mode,
			..SuppressorConfig::default()
		})
		.expect("engine init");

		let mut rng = Lcg(0xCAFE_BABE_1234_5678);
		let mut noise_only_in_power = 0.0_f64;
		let mut noise_only_out_power = 0.0_f64;
		let mut speech_in_power = 0.0_f64;
		let mut speech_out_power = 0.0_f64;

		// 140 frames = 1.4 s:
		// - Frames 0..60 (600 ms): pure white noise + realistic keyboard clicks + 50 Hz rumble
		//   (also calibrates the 500 ms adaptive noise floor).
		// - Frames 60..140 (800 ms): modulated voiced speech + same background noise.
		let click_frames = gen_keyboard_click_frames(140);
		for frame_idx in 0..140 {
			let mut frame = [0.0_f32; FRAME_SAMPLES];
			for (s, slot) in frame.iter_mut().enumerate() {
				let sample_idx = frame_idx * FRAME_SAMPLES + s;
				let t = sample_idx as f32 / SAMPLE_RATE as f32;
				let rumble = 0.08 * (std::f32::consts::TAU * 50.0 * t).sin();
				let white = rng.next_f32() * 0.035;
				let kb = click_frames[frame_idx][s];
				let speech = if frame_idx >= 60 {
					speech_frames[frame_idx - 60][s]
				} else {
					0.0
				};
				*slot = (speech + white + rumble + kb).clamp(-1.0, 1.0);
			}

			let in_pow: f64 = frame.iter().map(|&x| f64::from(x * x)).sum();
			let telemetry = engine.process_frame(&mut frame).expect("process frame");
			let out_pow: f64 = frame.iter().map(|&x| f64::from(x * x)).sum();
			assert!(frame.iter().all(|s| s.is_finite() && s.abs() <= 1.0));

			// Skip initial warmup/delay frames before measuring noise suppression & speech SNR.
			if (10..58).contains(&frame_idx) {
				noise_only_in_power += in_pow;
				noise_only_out_power += out_pow;
			} else if (75..138).contains(&frame_idx) {
				speech_in_power += in_pow;
				speech_out_power += out_pow;
				assert!(telemetry.calibrated);
			}
		}

		let noise_reduction_db =
			10.0 * (noise_only_in_power / noise_only_out_power.max(1e-12)).log10();
		let snr_in_db = 10.0 * (speech_in_power / noise_only_in_power.max(1e-12)).log10();
		let snr_out_db = 10.0 * (speech_out_power / noise_only_out_power.max(1e-12)).log10();
		let snr_gain_db = snr_out_db - snr_in_db;

		let (min_nr, min_snr) = match mode {
			SuppressorMode::Balanced => (15.0, 12.0),
			SuppressorMode::Maximum | SuppressorMode::Studio => (40.0, 35.0),
			SuppressorMode::Off => unreachable!(),
		};
		assert!(
			noise_reduction_db >= min_nr,
			"{mode:?} should reduce background+keyboard noise by >= {min_nr:.1} dB, got {noise_reduction_db:.2} dB"
		);
		assert!(
			snr_gain_db >= min_snr,
			"{mode:?} should deliver >= {min_snr:.1} dB SNR gain, got {snr_gain_db:.2} dB"
		);
	}
}

#[test]
fn final_modes_crush_clicks_and_breath_preserve_voice_and_hold_quiet_sentence_tails() {
	let mut ref_engine = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Off,
		..SuppressorConfig::default()
	})
	.expect("off reference");

	let clicks = gen_keyboard_click_frames(45);
	let breath = gen_breath_frames(45);
	let voice = gen_voiced_speech_frames(100, 0.75);
	let loud_frames = 55usize;
	let tail_frames = 20usize; // 200 ms quiet trailing tail inside 240–260 ms hold
	let tail_check_start = loud_frames + 6; // skip 60 ms (>45 ms DFN3+LA latency)
	let sentence = gen_sentence_with_quiet_tail(loud_frames, tail_frames);

	let raw_click_db = eval_rms_db(&mut ref_engine, &clicks, 4);
	let raw_breath_db = eval_rms_db(&mut ref_engine, &breath, 5);
	let raw_voice_db = eval_rms_db(&mut ref_engine, &voice, 50);
	let raw_tail_db = eval_rms_db(&mut ref_engine, &sentence, tail_check_start);

	for mode in [
		SuppressorMode::Balanced,
		SuppressorMode::Maximum,
		SuppressorMode::Studio,
	] {
		let mut engine = NoiseSuppressor::new(SuppressorConfig {
			mode,
			..SuppressorConfig::default()
		})
		.expect("init mode");

		let voice_db = eval_rms_db(&mut engine, &voice, 50);
		let click_db = eval_rms_db(&mut engine, &clicks, 4);
		let breath_db = eval_rms_db(&mut engine, &breath, 10);

		let mut tail_engine = NoiseSuppressor::new(SuppressorConfig {
			mode,
			..SuppressorConfig::default()
		})
		.expect("init tail mode");
		let mut tail_open_frames = 0usize;
		let mut tail_sum_sq = 0.0_f64;
		let mut tail_samples = 0usize;
		for (idx, src) in sentence.iter().enumerate() {
			let mut f = *src;
			let tel = tail_engine.process_frame(&mut f).expect("process sentence");
			assert!(f.iter().all(|s| s.is_finite() && (-1.0..=1.0).contains(s)));
			if idx >= tail_check_start {
				if tel.speech_active {
					tail_open_frames += 1;
				}
				for &s in &f {
					tail_sum_sq += f64::from(s) * f64::from(s);
				}
				tail_samples += FRAME_SAMPLES;
			}
		}
		let tail_frames_checked = sentence.len() - tail_check_start;
		let tail_db = (10.0
			* (tail_sum_sq / tail_samples.max(1) as f64)
				.max(1e-10)
				.log10()) as f32;

		let click_atten = raw_click_db - click_db;
		let breath_atten = raw_breath_db - breath_db;
		let voice_loss = raw_voice_db - voice_db;

		assert!(
			click_atten >= 40.0,
			"{mode:?} keyboard click attenuation too low: {click_atten:.1} dB (need >= 40 dB)"
		);
		assert!(
			breath_atten >= 45.0,
			"{mode:?} breath noise attenuation too low: {breath_atten:.1} dB (need >= 45 dB)"
		);
		assert!(
			voice_loss <= 2.0,
			"{mode:?} voice loss too high: {voice_loss:.2} dB (need <= 2.0 dB)"
		);
		assert_eq!(
			tail_open_frames, tail_frames_checked,
			"{mode:?} prematurely closed gate during quiet sentence tail ({tail_open_frames}/{tail_frames_checked} open)"
		);
		assert!(
			tail_db > raw_tail_db - 8.0,
			"{mode:?} over-attenuated quiet sentence tail: {tail_db:.1} dB vs raw {raw_tail_db:.1} dB"
		);
	}
}

#[test]
fn hot_swap_between_modes_is_finite_click_free_and_deterministic_after_reset() {
	let mut engine = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Off,
		soft_agc: false,
		..SuppressorConfig::default()
	})
	.expect("off init");

	let original: [f32; FRAME_SAMPLES] =
		std::array::from_fn(|i| synth_speech_sample(i as f32 / SAMPLE_RATE as f32));

	// Off mode must preserve input bit-for-bit when started in Off.
	let mut frame = original;
	let t = engine.process_frame(&mut frame).expect("off pass");
	assert_eq!(frame, original);
	assert_eq!(t.reduction_db, 0.0);

	// Calibrate ambient floor in Balanced mode so we verify calibration survives mode hot-swaps
	// and `reset_stream_state()` (unlike full `reset()`).
	engine
		.configure(SuppressorConfig {
			mode: SuppressorMode::Balanced,
			soft_agc: false,
			..SuppressorConfig::default()
		})
		.expect("switch to balanced for calibration");
	let mut rng = Lcg(0x1122_3344_5566_7788);
	for _ in 0..CALIBRATION_FRAMES + 5 {
		let mut noise: [f32; FRAME_SAMPLES] = std::array::from_fn(|_| rng.next_f32() * 0.007);
		engine.process_frame(&mut noise).expect("calibrate noise");
	}
	let calibrated_floor = engine.telemetry().noise_floor_db;
	assert!(engine.telemetry().calibrated);

	// Hot-swap mid-stream on continuous non-frame-periodic audio (`f = 337 Hz` + speech harmonics),
	// verifying zero boundary step click (unlike reversed/stale tail replay) and calibration retention.
	let sequence = [
		SuppressorMode::Off,
		SuppressorMode::Balanced,
		SuppressorMode::Maximum,
		SuppressorMode::Studio,
		SuppressorMode::Maximum,
		SuppressorMode::Balanced,
		SuppressorMode::Off,
	];
	let mut sample_cursor = 0usize;
	let mut prev_end = engine
		.process_frame(&mut [0.0; FRAME_SAMPLES])
		.map(|_| 0.0_f32)
		.unwrap();
	for mode in sequence {
		engine
			.configure(SuppressorConfig {
				mode,
				attenuation_limit_db: 35.0,
				soft_agc: false,
				..SuppressorConfig::default()
			})
			.expect("live hot-swap");
		for frame_i in 0..8 {
			let mut f: [f32; FRAME_SAMPLES] = std::array::from_fn(|s| {
				let t_sec = (sample_cursor + s) as f32 / SAMPLE_RATE as f32;
				(0.35 * (std::f32::consts::TAU * 337.0 * t_sec).sin() + synth_speech_sample(t_sec))
					.clamp(-0.9, 0.9)
			});
			sample_cursor += FRAME_SAMPLES;
			let stats = engine.process_frame(&mut f).expect("frame after swap");
			assert!(f.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
			assert!(
				stats.calibrated,
				"mode hot-swap to {mode:?} must preserve noise-floor calibration"
			);
			if frame_i == 0 {
				let boundary_jump = (f[0] - prev_end).abs();
				assert!(
					boundary_jump < 0.02,
					"hot-swap to {mode:?} injected boundary click: jump = {boundary_jump:.4} (prev={prev_end:.4}, next={:.4})",
					f[0]
				);
			}
			prev_end = f[FRAME_SAMPLES - 1];
		}
	}
	assert!(
		(engine.telemetry().noise_floor_db - calibrated_floor).abs() < 6.0,
		"mode hot-swap should not wipe or collapse calibrated noise floor ({calibrated_floor:.1} -> {:.1} dBFS)",
		engine.telemetry().noise_floor_db
	);

	// `reset_stream_state()` clears transient filter/neural history while keeping calibration.
	engine
		.configure(SuppressorConfig {
			mode: SuppressorMode::Maximum,
			soft_agc: false,
			..SuppressorConfig::default()
		})
		.expect("switch to maximum");
	let floor_before_stream_reset = engine.telemetry().noise_floor_db;
	engine.reset_stream_state().expect("stream reset");
	assert!(
		engine.telemetry().calibrated,
		"reset_stream_state must preserve calibrated flag"
	);
	assert!(
		(engine.telemetry().noise_floor_db - floor_before_stream_reset).abs() < 1e-4,
		"reset_stream_state must preserve learned noise floor"
	);

	// Full `reset()` must discard calibration and all DeepFilterNet3 history deterministically.
	let reset_speech = gen_voiced_speech_frames(10, 0.75);
	engine.reset().expect("reset 1");
	assert!(!engine.telemetry().calibrated);
	let mut first = Vec::with_capacity(reset_speech.len());
	for &src in &reset_speech {
		let mut f = src;
		engine.process_frame(&mut f).expect("pass 1");
		first.push(f);
	}

	engine.reset().expect("reset 2");
	let mut second = Vec::with_capacity(reset_speech.len());
	for &src in &reset_speech {
		let mut f = src;
		engine.process_frame(&mut f).expect("pass 2");
		second.push(f);
	}
	assert_eq!(first, second, "Reset must discard DeepFilterNet3 history");
}

#[test]
fn soft_dynamics_agc_converges_to_target_without_runaway() {
	// Steady quiet speech at -26 dBFS (requires +4.5 dB to reach -21.5 dBFS deadband edge,
	// well below max_gain_db = +10 dB). Buggy positive-feedback AGC previously railed to +10 dB.
	let quiet_amp = 10.0_f32.powf(-26.0 / 20.0) * std::f32::consts::SQRT_2;
	let quiet_frame: [f32; FRAME_SAMPLES] = std::array::from_fn(|i| {
		quiet_amp * (std::f32::consts::TAU * 400.0 * i as f32 / SAMPLE_RATE as f32).sin()
	});
	let quiet_in_db = rms_db(&quiet_frame);
	let mut agc = SoftDynamics::new(true);
	let mut last_out_db = quiet_in_db;
	for _ in 0..1_500 {
		let mut frame = quiet_frame;
		agc.process_frame(&mut frame, quiet_in_db, true);
		last_out_db = rms_db(&frame);
	}
	let settled_gain = agc.current_gain_db();
	assert!(
		(3.5..=5.5).contains(&settled_gain),
		"quiet speech AGC should converge near +4.5 dB without railing to +10 dB, got {settled_gain:+.2} dB"
	);
	assert!(
		(-22.0..=-14.0).contains(&last_out_db),
		"quiet speech AGC output should settle near target -18 ± 3.5 dBFS, got {last_out_db:.2} dBFS"
	);
	// Running another 1,500 frames must stay in equilibrium (zero positive-feedback drift).
	for _ in 0..1_500 {
		let mut frame = quiet_frame;
		agc.process_frame(&mut frame, quiet_in_db, true);
	}
	assert!(
		(agc.current_gain_db() - settled_gain).abs() < 0.1,
		"settled AGC gain must not drift (was {settled_gain:+.2} dB, now {:+.2} dB)",
		agc.current_gain_db()
	);

	// Steady loud speech at -11 dBFS (requires -3.5 dB to reach -14.5 dBFS deadband edge,
	// well above min_gain_db = -6 dB).
	let loud_amp = 10.0_f32.powf(-11.0 / 20.0) * std::f32::consts::SQRT_2;
	let loud_frame: [f32; FRAME_SAMPLES] = std::array::from_fn(|i| {
		loud_amp * (std::f32::consts::TAU * 400.0 * i as f32 / SAMPLE_RATE as f32).sin()
	});
	let loud_in_db = rms_db(&loud_frame);
	agc.reset();
	for _ in 0..1_000 {
		let mut frame = loud_frame;
		agc.process_frame(&mut frame, loud_in_db, true);
		last_out_db = rms_db(&frame);
	}
	let loud_gain = agc.current_gain_db();
	assert!(
		(-4.2..=-2.8).contains(&loud_gain),
		"loud speech AGC should converge near -3.5 dB without railing to -6 dB, got {loud_gain:+.2} dB"
	);
	assert!(
		(-15.5..=-13.8).contains(&last_out_db),
		"loud speech AGC output should settle near -14.5 dBFS, got {last_out_db:.2} dBFS"
	);
}

#[test]
fn maximum_mode_aligns_noise_floor_on_speech_onsets_and_honors_short_hangover() {
	let mut engine = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Maximum,
		vad_hangover_frames: 6,
		soft_agc: false,
		..SuppressorConfig::default()
	})
	.expect("maximum init");

	let mut rng = Lcg(0x9988_7766_5544_3322);
	// Calibrate on steady -52 dBFS room noise (60 frames > 3-frame prime + 50-frame window).
	for _ in 0..60 {
		let mut frame: [f32; FRAME_SAMPLES] = std::array::from_fn(|_| rng.next_f32() * 0.0045);
		engine.process_frame(&mut frame).expect("calibrate noise");
	}
	assert!(engine.telemetry().calibrated);
	let floor_before = engine.telemetry().noise_floor_db;

	// Feed repeated speech bursts (~+10 dB above ambient floor, within the +12 dB noise-tracking
	// window). With 30 ms delay alignment, speech onsets align with neural_conf and must not pull
	// the calibrated noise floor up significantly.
	let mut sample_cursor = 0usize;
	for burst in 0..10 {
		let speaking = burst % 2 == 0;
		for _ in 0..12 {
			let mut frame: [f32; FRAME_SAMPLES] = std::array::from_fn(|s| {
				let t = (sample_cursor + s) as f32 / SAMPLE_RATE as f32;
				let noise = rng.next_f32() * 0.0045;
				let speech = if speaking {
					synth_speech_sample(t) * 0.06
				} else {
					0.0
				};
				(speech + noise).clamp(-1.0, 1.0)
			});
			sample_cursor += FRAME_SAMPLES;
			engine.process_frame(&mut frame).expect("burst frame");
		}
	}
	let floor_after = engine.telemetry().noise_floor_db;
	assert!(
		(floor_after - floor_before).abs() < 2.5,
		"aligned noise floor should not drift up during repeated speech onsets (before={floor_before:.2}, after={floor_after:.2})"
	);

	// Verify configured `vad_hangover_frames = 6` (60 ms) releases well before 25 frames (250 ms).
	let speech_burst = gen_voiced_speech_frames(20, 0.75);
	for &src in &speech_burst {
		let mut frame = src;
		engine.process_frame(&mut frame).expect("speech frame");
	}
	assert!(engine.telemetry().speech_active);

	let mut frames_until_inactive = None;
	for silence_idx in 1..=25 {
		let mut frame = [0.0_f32; FRAME_SAMPLES];
		let stats = engine.process_frame(&mut frame).expect("silence frame");
		if !stats.speech_active {
			frames_until_inactive = Some(silence_idx);
			break;
		}
	}
	assert!(
		frames_until_inactive.is_some_and(|f| f <= 16),
		"short vad_hangover_frames=6 should release within <= 16 frames (accounting for 30 ms DFN3 delay), got {frames_until_inactive:?}"
	);
}

#[test]
fn non_finite_and_extreme_samples_never_propagate_or_clip_above_unity() {
	let mut engine = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Balanced,
		..SuppressorConfig::default()
	})
	.expect("balanced init");
	let mut bad = [0.0; FRAME_SAMPLES];
	bad[0] = f32::NAN;
	bad[1] = f32::INFINITY;
	bad[2] = f32::NEG_INFINITY;
	bad[3] = 999.0;
	bad[4] = -999.0;

	let telemetry = engine.process_frame(&mut bad).expect("sanitize bad frame");
	assert!(bad.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
	assert!(telemetry.input_db.is_finite() && telemetry.output_db.is_finite());

	// Verify VAD + SoftDynamics limiter clamp extreme transient bursts cleanly.
	let mut vad = IntelligentVad::default();
	let mut dyn_stage = SoftDynamics::new(true);
	let mut loud = [2.5_f32; FRAME_SAMPLES];
	let loud_db = rms_db(&loud);
	let speech = vad.process_frame(&mut loud, 0.95, loud_db, -60.0);
	assert!(speech);
	let post_vad_db = rms_db(&loud);
	dyn_stage.process_frame(&mut loud, post_vad_db, speech);
	assert!(loud.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
}

#[test]
fn deep_filter_preserves_clean_speech_and_reports_exact_algorithmic_delay() {
	let off_eng = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Off,
		..SuppressorConfig::default()
	})
	.expect("off init");
	assert_eq!(off_eng.algorithmic_delay_samples(), 0);

	let bal_eng = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Balanced,
		..SuppressorConfig::default()
	})
	.expect("balanced init");
	assert_eq!(bal_eng.algorithmic_delay_samples(), FRAME_SAMPLES + 720);

	let studio_eng = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Studio,
		..SuppressorConfig::default()
	})
	.expect("studio init");
	assert_eq!(
		studio_eng.algorithmic_delay_samples(),
		FRAME_SAMPLES * 3 + 720
	);

	let mut engine = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Maximum,
		..SuppressorConfig::default()
	})
	.expect("deepfilter init");
	let lag = engine.algorithmic_delay_samples();
	assert_eq!(lag, FRAME_SAMPLES * 3 + 720);

	// 40 frames (400 ms) of silence followed by 100 frames (1.0 s) of realistic voiced speech.
	let voiced = gen_voiced_speech_frames(100, 0.75);
	let total_frames = 140usize;
	let mut input = vec![0.0_f32; total_frames * FRAME_SAMPLES];
	for (i, frame) in voiced.iter().enumerate() {
		let offset = (40 + i) * FRAME_SAMPLES;
		input[offset..offset + FRAME_SAMPLES].copy_from_slice(frame);
	}

	let mut output = Vec::with_capacity(input.len());
	for &chunk in input.as_chunks::<FRAME_SAMPLES>().0 {
		let mut frame = chunk;
		engine.process_frame(&mut frame).expect("process frame");
		output.extend_from_slice(&frame);
	}

	// Measure steady speech window (frames 65..135) aligned by total algorithmic delay (DFN3 + 15 ms lookahead).
	let start = 65 * FRAME_SAMPLES;
	let end = 135 * FRAME_SAMPLES;
	let mut in_pow = 0.0_f64;
	let mut out_pow = 0.0_f64;
	for i in start..end {
		let c = f64::from(input[i]);
		let y = f64::from(output[i + lag]);
		in_pow += c * c;
		out_pow += y * y;
	}
	let voice_delta_db = 10.0 * (out_pow / in_pow.max(1e-12)).log10();
	assert!(
		(-2.0..=1.5).contains(&voice_delta_db),
		"clean speech energy should stay within [-2.0, +1.5] dB (no voice drop/chopping), got {voice_delta_db:+.2} dB"
	);

	// Verify lookahead VAD pre-opens cleanly before a consonant frame arrives (zero onset clipping).
	let mut vad = IntelligentVad::default();
	let mut pre_frame = [0.001_f32; FRAME_SAMPLES];
	assert!(vad.process_frame_with_lookahead(&mut pre_frame, 0.05, 0.85, -60.0, -70.0));
	let mut onset_frame = [0.5_f32; FRAME_SAMPLES];
	assert!(vad.process_frame_with_lookahead(&mut onset_frame, 0.90, 0.90, -6.0, -70.0));
	assert!(
		(onset_frame[0] - 0.5).abs() < 1e-4,
		"lookahead should pre-open gate to unity before onset sample 0 arrives, got {}",
		onset_frame[0]
	);

	// Reset must restore pristine DeepFilterNet3 state cleanly without dropping speech.
	engine.reset().expect("template-backed reset");
	let mut post_reset_rms = 0.0_f64;
	for (frame_idx, &src) in voiced.iter().take(25).enumerate() {
		let mut frame = src;
		engine
			.process_frame(&mut frame)
			.expect("post-reset speech frame");
		assert!(frame.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
		if frame_idx >= 12 {
			post_reset_rms += frame
				.iter()
				.map(|&s| f64::from(s) * f64::from(s))
				.sum::<f64>();
		}
	}
	assert!(
		post_reset_rms > 1.0,
		"post-reset DeepFilterNet3 output should retain speech energy, got {post_reset_rms}"
	);
}

#[test]
fn digital_silence_sleep_skips_neural_inference_and_wakes_cleanly_on_speech_onset() {
	let voiced = gen_voiced_speech_frames(80, 0.75);
	for mode in [
		SuppressorMode::Balanced,
		SuppressorMode::Maximum,
		SuppressorMode::Studio,
	] {
		let mut engine = NoiseSuppressor::new(SuppressorConfig {
			mode,
			..SuppressorConfig::default()
		})
		.expect("engine init");

		// 1. Feed 15 frames of digital silence (both exact zeros and -86 dBFS sub-threshold).
		for idx in 0..15 {
			let mut frame = if idx % 2 == 0 {
				[0.0_f32; FRAME_SAMPLES]
			} else {
				[5e-5_f32; FRAME_SAMPLES]
			};
			let tel = engine.process_frame(&mut frame).expect("prime silence");
			assert!(tel.input_db <= -80.0);
			assert!(!tel.speech_active);
		}
		assert!(
			engine.is_sleeping(),
			"{mode:?} must enter digital-silence sleep after >= 10 silent frames"
		);

		// 2. Over 100 more silent frames, 0 neural frames execute and output is exact clean silence.
		let neural_at_sleep = engine.neural_frames_processed();
		for _ in 0..100 {
			let mut frame = [0.0_f32; FRAME_SAMPLES];
			let tel = engine.process_frame(&mut frame).expect("sleeping frame");
			assert!(engine.is_sleeping());
			assert_eq!(frame, [0.0; FRAME_SAMPLES]);
			assert_eq!(tel.output_db, -100.0);
			assert!(!tel.speech_active);
			assert!(tel.input_db <= -80.0);
		}
		assert_eq!(
			engine.neural_frames_processed(),
			neural_at_sleep,
			"{mode:?} ran neural inference while in digital-silence sleep"
		);

		// 3. First speech frame wakes instantaneously with zero click and preserves onset energy.
		let mut prev_sample = 0.0_f32;
		let mut speech_opened = false;
		let mut steady_pow = 0.0_f64;
		let mut in_steady_pow = 0.0_f64;
		for (idx, &src) in voiced.iter().enumerate() {
			let mut frame = src;
			let tel = engine.process_frame(&mut frame).expect("wake speech");
			if idx == 0 {
				assert!(
					!engine.is_sleeping(),
					"{mode:?} must wake on the very first non-silent frame"
				);
				assert_eq!(
					engine.neural_frames_processed(),
					neural_at_sleep + 1,
					"{mode:?} must execute neural inference immediately on wake frame"
				);
				assert!(
					frame[0].abs() < 0.01,
					"{mode:?} wake injected click at sample 0: {}",
					frame[0]
				);
			}
			assert!(
				frame
					.iter()
					.all(|s| s.is_finite() && (-1.0..=1.0).contains(s))
			);
			if idx < 4 {
				let boundary_step = (frame[0] - prev_sample).abs();
				assert!(
					boundary_step < 0.05,
					"{mode:?} wake onset boundary click at frame {idx}: step={boundary_step:.4}"
				);
			}
			prev_sample = frame[FRAME_SAMPLES - 1];
			speech_opened |= tel.speech_active;
			if idx >= 20 {
				steady_pow += frame.iter().map(|&s| f64::from(s * s)).sum::<f64>();
				in_steady_pow += src.iter().map(|&s| f64::from(s * s)).sum::<f64>();
			}
		}
		assert!(
			speech_opened,
			"{mode:?} failed to open voice gate after waking from sleep"
		);
		let loss_db = 10.0 * (in_steady_pow / steady_pow.max(1e-12)).log10();
		assert!(
			loss_db <= 2.5,
			"{mode:?} over-attenuated speech after waking from digital-silence sleep: {loss_db:.2} dB"
		);

		// 4. Returning to digital silence holds the speech tail, closes the gate, flushes lookahead,
		// and re-enters zero-inference sleep cleanly.
		for _ in 0..45 {
			let mut sil = [0.0_f32; FRAME_SAMPLES];
			let _ = engine.process_frame(&mut sil).expect("post-speech silence");
		}
		assert!(
			engine.is_sleeping(),
			"{mode:?} must re-enter digital-silence sleep once gate closes and lookahead flushes"
		);
		let neural_resleep = engine.neural_frames_processed();
		for _ in 0..20 {
			let mut sil = [0.0_f32; FRAME_SAMPLES];
			let tel = engine.process_frame(&mut sil).expect("resleep frame");
			assert_eq!(sil, [0.0; FRAME_SAMPLES]);
			assert_eq!(tel.output_db, -100.0);
		}
		assert_eq!(engine.neural_frames_processed(), neural_resleep);
	}
}
