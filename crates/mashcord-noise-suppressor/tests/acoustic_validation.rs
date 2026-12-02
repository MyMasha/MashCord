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

/// Generates a realistic simulated mechanical keyboard switch impulse (broadband click + thock).
fn keyboard_impulse(frame_idx: usize, sample_in_frame: usize, noise_sample: f32) -> f32 {
	// Strike every 220 ms (22 frames), decaying exponentially over ~4 ms (192 samples).
	if frame_idx % 22 == 5 && sample_in_frame < 192 {
		let k = sample_in_frame as f32;
		let click = (-k / 28.0).exp() * noise_sample * 0.55;
		let thock = (-k / 64.0).exp() * (k * 0.14).sin() * 0.18;
		click + thock
	} else {
		0.0
	}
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

	// Generate 0.25 s of 1 kHz tone at 44.1 kHz, feed in odd-sized hardware callback chunks (128).
	let total_44k = 11_025;
	let input: Vec<f32> = (0..total_44k)
		.map(|i| 0.4 * (std::f32::consts::TAU * 1000.0 * i as f32 / 44_100.0).sin())
		.collect();

	let mut produced_frames = 0usize;
	for chunk in input.chunks(128) {
		resampler
			.push_and_drain(chunk, |frame| {
				assert_eq!(tx.push_samples(frame), FRAME_SAMPLES);
			})
			.expect("resample succeeds");
		let mut out = [0.0; FRAME_SAMPLES];
		while rx.pop_frame(&mut out) {
			produced_frames += 1;
			assert!(out.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
		}
	}
	assert_eq!(tx.dropped_samples(), 0);
	assert!(
		produced_frames >= 20,
		"expected >= 20 resampled 10 ms frames from 250 ms input, got {produced_frames}"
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

#[test]
fn deep_filter_and_balanced_suppress_stationary_and_keyboard_noise_with_positive_snr_gain() {
	for mode in [SuppressorMode::Balanced, SuppressorMode::Maximum] {
		let mut engine = NoiseSuppressor::new(SuppressorConfig {
			mode,
			soft_agc: false, // Measure pure denoising SNR gain without makeup gain skew.
			..SuppressorConfig::default()
		})
		.expect("engine init");

		let mut rng = Lcg(0xCAFE_BABE_1234_5678);
		let mut noise_only_in_power = 0.0_f64;
		let mut noise_only_out_power = 0.0_f64;
		let mut speech_in_power = 0.0_f64;
		let mut speech_out_power = 0.0_f64;

		// 120 frames = 1.2 s:
		// - Frames 0..60 (600 ms): pure white noise + mechanical keyboard switches + 50 Hz rumble
		//   (also calibrates the 500 ms adaptive noise floor).
		// - Frames 60..120 (600 ms): synthetic speech + same background noise.
		for frame_idx in 0..120 {
			let mut frame = [0.0_f32; FRAME_SAMPLES];
			for (s, slot) in frame.iter_mut().enumerate() {
				let sample_idx = frame_idx * FRAME_SAMPLES + s;
				let t = sample_idx as f32 / SAMPLE_RATE as f32;
				let rumble = 0.08 * (std::f32::consts::TAU * 50.0 * t).sin();
				let white = rng.next_f32() * 0.045;
				let kb = keyboard_impulse(frame_idx, s, rng.next_f32());
				let speech = if frame_idx >= 60 {
					synth_speech_sample(t)
				} else {
					0.0
				};
				*slot = (speech + white + rumble + kb).clamp(-1.0, 1.0);
			}

			let in_pow: f64 = frame.iter().map(|&x| f64::from(x * x)).sum();
			let telemetry = engine.process_frame(&mut frame).expect("process frame");
			let out_pow: f64 = frame.iter().map(|&x| f64::from(x * x)).sum();
			assert!(frame.iter().all(|s| s.is_finite() && s.abs() <= 1.0));

			// Skip the first 10 frames of warmup/delay before measuring noise suppression.
			if (10..58).contains(&frame_idx) {
				noise_only_in_power += in_pow;
				noise_only_out_power += out_pow;
			} else if (70..118).contains(&frame_idx) {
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

		assert!(
			noise_reduction_db >= 14.0,
			"{mode:?} should reduce background+keyboard noise by >= 14 dB, got {noise_reduction_db:.2} dB"
		);
		assert!(
			snr_gain_db >= 10.0,
			"{mode:?} should deliver >= 10 dB SNR gain, got {snr_gain_db:.2} dB"
		);
	}
}

#[test]
fn hot_swap_between_modes_is_finite_click_free_and_deterministic_after_reset() {
	let mut engine = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Off,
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

	// Hot-swap Off -> Balanced -> Maximum -> Balanced -> Off mid-stream without panic or spikes.
	let sequence = [
		SuppressorMode::Balanced,
		SuppressorMode::Maximum,
		SuppressorMode::Balanced,
		SuppressorMode::Off,
	];
	for mode in sequence {
		engine
			.configure(SuppressorConfig {
				mode,
				attenuation_limit_db: 35.0,
				..SuppressorConfig::default()
			})
			.expect("live hot-swap");
		for _ in 0..8 {
			let mut f = original;
			engine.process_frame(&mut f).expect("frame after swap");
			assert!(f.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
		}
	}

	// Reset must discard all history deterministically even in Maximum (DeepFilterNet3) mode.
	engine
		.configure(SuppressorConfig {
			mode: SuppressorMode::Maximum,
			..SuppressorConfig::default()
		})
		.expect("switch to maximum");
	engine.reset().expect("reset 1");
	let mut first = original;
	engine.process_frame(&mut first).expect("pass 1");

	engine.reset().expect("reset 2");
	let mut second = original;
	engine.process_frame(&mut second).expect("pass 2");
	assert_eq!(first, second, "Reset must discard DeepFilterNet3 history");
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
