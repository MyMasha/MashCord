//! Automated acoustic calibration & latency benchmark for `mashcord-noise-suppressor`.
//!
//! Run with:
//! `cargo run --release -p mashcord-noise-suppressor --example noise_bench`

use std::time::Instant;

use mashcord_noise_suppressor::{
	FRAME_SAMPLES, NoiseSuppressor, SAMPLE_RATE, SuppressorConfig, SuppressorMode,
};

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

fn synth_speech(t: f32) -> f32 {
	let tau = std::f32::consts::TAU;
	// Modulated speech-like syllable envelope (~3.5 Hz) with realistic harmonic formants.
	let syll = (0.5 + 0.5 * (tau * 3.5 * t).sin()).powf(0.7);
	let f0 = 135.0 + 18.0 * (tau * 1.1 * t).sin();
	let s = 0.42 * (tau * f0 * t).sin()
		+ 0.30 * (tau * 2.0 * f0 * t).sin()
		+ 0.25 * (tau * 4.0 * f0 * t).sin()
		+ 0.16 * (tau * 1250.0 * t).sin()
		+ 0.11 * (tau * 2450.0 * t).sin()
		+ 0.06 * (tau * 3800.0 * t).sin();
	(s * syll * 0.24).clamp(-0.9, 0.9)
}

fn synth_mech_keyboard(frame_idx: usize, s: usize, noise_sample: f32) -> f32 {
	// Rapid typing (~6 keystrokes/sec) with broadband tactile click + low-mid housing thock.
	if frame_idx % 16 == 4 && s < 220 {
		let k = s as f32;
		let click = (-k / 24.0).exp() * noise_sample * 0.52;
		let thock = (-k / 64.0).exp() * (k * 0.12).sin() * 0.16;
		click + thock
	} else {
		0.0
	}
}

struct BenchResult {
	mean_us: f64,
	median_us: f64,
	p95_us: f64,
	p99_us: f64,
	noise_atten_db: f64,
	kb_atten_db: f64,
	snr_gain_db: f64,
}

fn evaluate(config: SuppressorConfig) -> BenchResult {
	let mut engine = NoiseSuppressor::new(config).expect("init engine");
	let mut rng = Lcg(0xDEAD_BEEF_1337_4242);

	// 300 frames = 3.0 seconds:
	// - 0..80 (800 ms): fan + white noise + 50 Hz desk rumble (calibrates 500 ms floor)
	// - 80..160 (800 ms): mechanical keyboard typing + fan + rumble (no speech)
	// - 160..300 (1400 ms): speech + fan + mechanical keyboard + rumble
	const TOTAL_FRAMES: usize = 300;
	let mut latencies_us = Vec::with_capacity(TOTAL_FRAMES);

	let mut stationary_in = 0.0_f64;
	let mut stationary_out = 0.0_f64;
	let mut kb_in = 0.0_f64;
	let mut kb_out = 0.0_f64;
	let mut speech_in = 0.0_f64;
	let mut speech_out = 0.0_f64;

	for frame_idx in 0..TOTAL_FRAMES {
		let mut frame = [0.0_f32; FRAME_SAMPLES];
		for (s, slot) in frame.iter_mut().enumerate() {
			let idx = frame_idx * FRAME_SAMPLES + s;
			let t = idx as f32 / SAMPLE_RATE as f32;
			let rumble = 0.07 * (std::f32::consts::TAU * 52.0 * t).sin();
			let fan = rng.next_f32() * 0.04;
			let kb = if frame_idx >= 80 {
				synth_mech_keyboard(frame_idx, s, rng.next_f32())
			} else {
				0.0
			};
			let speech = if frame_idx >= 160 {
				synth_speech(t)
			} else {
				0.0
			};
			*slot = (speech + fan + rumble + kb).clamp(-1.0, 1.0);
		}

		let in_pow: f64 = frame.iter().map(|&x| f64::from(x * x)).sum();
		let t0 = Instant::now();
		let _ = engine.process_frame(&mut frame).expect("process");
		let elapsed_us = t0.elapsed().as_secs_f64() * 1_000_000.0;
		let out_pow: f64 = frame.iter().map(|&x| f64::from(x * x)).sum();

		// Exclude first 10 warmup frames from latency and acoustic metrics.
		if frame_idx >= 10 {
			latencies_us.push(elapsed_us);
		}
		if (15..78).contains(&frame_idx) {
			stationary_in += in_pow;
			stationary_out += out_pow;
		} else if (85..158).contains(&frame_idx) {
			kb_in += in_pow;
			kb_out += out_pow;
		} else if (170..295).contains(&frame_idx) {
			speech_in += in_pow;
			speech_out += out_pow;
		}
	}

	latencies_us.sort_by(|a, b| a.total_cmp(b));
	let n = latencies_us.len();
	let mean_us = latencies_us.iter().sum::<f64>() / n as f64;
	let median_us = latencies_us[n / 2];
	let p95_us = latencies_us[(n * 95) / 100];
	let p99_us = latencies_us[(n * 99) / 100];

	let noise_atten_db = 10.0 * (stationary_in / stationary_out.max(1e-12)).log10();
	let kb_atten_db = 10.0 * (kb_in / kb_out.max(1e-12)).log10();
	let snr_in = 10.0 * (speech_in / kb_in.max(1e-12)).log10();
	let snr_out = 10.0 * (speech_out / kb_out.max(1e-12)).log10();

	BenchResult {
		mean_us,
		median_us,
		p95_us,
		p99_us,
		noise_atten_db,
		kb_atten_db,
		snr_gain_db: snr_out - snr_in,
	}
}

fn main() {
	println!("=== MashCord AI Noise Suppressor — Acoustic Calibration & Latency Benchmark ===");
	println!(
		"Frame: 480 samples (10.0 ms @ 48 kHz mono f32) | Budget: < 2.0 ms/frame (< 20% RT)\n"
	);

	let configs = [
		(
			"Off (Bypass)",
			SuppressorConfig {
				mode: SuppressorMode::Off,
				soft_agc: false,
				..SuppressorConfig::default()
			},
		),
		(
			"Balanced (RNNoise + HPF + VAD)",
			SuppressorConfig {
				mode: SuppressorMode::Balanced,
				soft_agc: false,
				..SuppressorConfig::default()
			},
		),
		(
			"Maximum (DFN3, atten=30dB, pf=0.00)",
			SuppressorConfig {
				mode: SuppressorMode::Maximum,
				attenuation_limit_db: 30.0,
				post_filter_beta: 0.0,
				soft_agc: false,
				..SuppressorConfig::default()
			},
		),
		(
			"Maximum (DFN3, atten=40dB, pf=0.00) [DEFAULT]",
			SuppressorConfig {
				mode: SuppressorMode::Maximum,
				attenuation_limit_db: 40.0,
				post_filter_beta: 0.0,
				soft_agc: false,
				..SuppressorConfig::default()
			},
		),
		(
			"Maximum (DFN3, atten=100dB, pf=0.03)",
			SuppressorConfig {
				mode: SuppressorMode::Maximum,
				attenuation_limit_db: 100.0,
				post_filter_beta: 0.03,
				soft_agc: false,
				..SuppressorConfig::default()
			},
		),
	];

	println!(
		"{:<46} | {:>8} | {:>8} | {:>8} | {:>9} | {:>9} | {:>8}",
		"Profile", "Mean ms", "Med ms", "P99 ms", "Fan Atten", "KB Atten", "SNR Gain"
	);
	println!("{}", "-".repeat(114));

	for (label, cfg) in configs {
		let r = evaluate(cfg);
		println!(
			"{:<46} | {:>7.3}ms | {:>7.3}ms | {:>7.3}ms | {:>+7.1} dB | {:>+7.1} dB | {:>+6.1} dB",
			label,
			r.mean_us / 1000.0,
			r.median_us / 1000.0,
			r.p99_us / 1000.0,
			r.noise_atten_db,
			r.kb_atten_db,
			r.snr_gain_db,
		);
		let _ = r.p95_us;
	}
}
