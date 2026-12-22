//! Dedicated zero-allocation proof on the real-time audio callback & lock-free DSP paths.
//!
//! Uses a custom `GlobalAlloc` counter to assert:
//! 1. Strictly **0** heap allocations during steady-state execution of:
//!    - `CaptureRingProducer::push_samples` & `CaptureRingConsumer::pop_frame` (CPAL RT callback).
//!    - `MonoResampler::push_and_drain` (both 48 kHz passthrough and 44.1 -> 48 kHz FFT resampler).
//!    - `NoiseSuppressor::process_frame` in `Off` and `Balanced` (4th-order HPF + RNNoise +
//!      `AdaptiveNoiseFloor` + 15 ms `LookaheadVoiceGate` + `-1 dBFS` soft limiter) modes.
//! 2. Strictly **0** MashCord wrapper allocations in `Maximum` and `Studio` modes (4th-order HPF,
//!    2 ms `TransientDeClicker`, parallel RNNoise Cross-VAD, 2nd-order LPF, `AdaptiveNoiseFloor`,
//!    15 ms `LookaheadVoiceGate`, and `-1 dBFS` soft limiter): their steady-state allocation counts
//!    match bare `deep_filter_rt::tract::DfTract::process()` identically.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use deep_filter_rt::tract::{DfParams, DfTract, RuntimeParams};
use mashcord_noise_suppressor::{
	DEFAULT_ATTENUATION_LIMIT_DB, DEFAULT_POST_FILTER_BETA, DEFAULT_RING_FRAMES, FRAME_SAMPLES,
	MonoResampler, NoiseSuppressor, SuppressorConfig, SuppressorMode, capture_ring,
};
use ndarray::{ArrayView2, ArrayViewMut2};

struct CountingAlloc;

static ALLOC_COUNT: AtomicUsize = AtomicUsize::new(0);

#[allow(unsafe_code)]
unsafe impl GlobalAlloc for CountingAlloc {
	unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
		ALLOC_COUNT.fetch_add(1, Ordering::Relaxed);
		unsafe { System.alloc(layout) }
	}

	unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
		unsafe { System.dealloc(ptr, layout) }
	}
}

#[global_allocator]
static GLOBAL: CountingAlloc = CountingAlloc;

fn allocs() -> usize {
	ALLOC_COUNT.load(Ordering::Relaxed)
}

#[test]
fn real_time_audio_callback_and_all_dsp_modes_perform_zero_mashcord_heap_allocations() {
	// Pre-allocate all pipeline components outside the real-time path.
	let (mut tx, mut rx) = capture_ring(DEFAULT_RING_FRAMES);
	let mut resampler_48k = MonoResampler::new(48_000).expect("48k");
	let mut resampler_44k = MonoResampler::new(44_100).expect("44.1k");
	let mut off = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Off,
		..SuppressorConfig::default()
	})
	.expect("off");
	let mut balanced = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Balanced,
		..SuppressorConfig::default()
	})
	.expect("balanced");
	let mut maximum = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Maximum,
		..SuppressorConfig::default()
	})
	.expect("maximum");
	let mut studio = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Studio,
		..SuppressorConfig::default()
	})
	.expect("studio");
	let rp = RuntimeParams::default_with_ch(1)
		.with_atten_lim(DEFAULT_ATTENUATION_LIMIT_DB)
		.with_post_filter(DEFAULT_POST_FILTER_BETA)
		.with_thresholds(-8.0, 35.0, 35.0);
	let mut bare_df = DfTract::new(DfParams::default(), &rp).expect("bare dfn3");

	let src_48k: [f32; FRAME_SAMPLES] = std::array::from_fn(|i| (i as f32 * 0.05).sin() * 0.25);
	let src_48k_odd: [f32; 160] = std::array::from_fn(|i| (i as f32 * 0.05).sin() * 0.25);
	let src_44k: [f32; 512] = std::array::from_fn(|i| (i as f32 * 0.05).sin() * 0.25);
	let mut frame = [0.0_f32; FRAME_SAMPLES];
	let mut df_out = [0.0_f32; FRAME_SAMPLES];

	// Warm up each backend so any lazy OS/runtime initialization is excluded.
	for _ in 0..4 {
		frame.copy_from_slice(&src_48k);
		let _ = off.process_frame(&mut frame).expect("warm off");
		frame.copy_from_slice(&src_48k);
		let _ = balanced.process_frame(&mut frame).expect("warm balanced");
		frame.copy_from_slice(&src_48k);
		let _ = maximum.process_frame(&mut frame).expect("warm maximum");
		frame.copy_from_slice(&src_48k);
		let _ = studio.process_frame(&mut frame).expect("warm studio");
		let in_view = ArrayView2::from_shape((1, FRAME_SAMPLES), &src_48k).expect("in view");
		let out_view =
			ArrayViewMut2::from_shape((1, FRAME_SAMPLES), &mut df_out).expect("out view");
		let _ = bare_df.process(in_view, out_view).expect("warm bare df");
	}

	// Part A: strictly 0 heap allocations on RT callback, resampler, Off, and Balanced modes.
	let before_rt = allocs();
	for _ in 0..100 {
		assert_eq!(tx.push_samples(&src_48k), FRAME_SAMPLES);
		assert!(rx.pop_frame(&mut frame));

		resampler_48k
			.push_and_drain(&src_48k, |f| frame.copy_from_slice(f))
			.expect("48k resample");
		resampler_48k
			.push_and_drain(&src_48k_odd, |f| frame.copy_from_slice(f))
			.expect("48k odd resample");
		resampler_44k
			.push_and_drain(&src_44k, |f| frame.copy_from_slice(f))
			.expect("44.1k resample");

		let _ = off.process_frame(&mut frame).expect("off");
		let _ = balanced.process_frame(&mut frame).expect("balanced");
	}
	let rt_delta = allocs() - before_rt;
	assert_eq!(
		rt_delta, 0,
		"Real-time capture ring, resampler, Off, and Balanced DSP must allocate 0 times (got {rt_delta})"
	);

	// Part B: Verify `Maximum` and `Studio` perform strictly 0 heap allocations on settled silence
	// (confirming HPF4, 2 ms DeClick, RNNoise Cross-VAD, LPF, LookaheadGate, AdaptiveNoiseFloor,
	// and SoftLimiter allocate 0 times) AND add strictly 0 MashCord allocations beyond bare
	// `DfTract::process` during active full-decoder voiced speech!
	const FRAMES: usize = 30;
	let silence = [0.0_f32; FRAME_SAMPLES];
	// Drain 4th-order HPF decay tail completely before measuring settled silence.
	for _ in 0..30 {
		let in_view = ArrayView2::from_shape((1, FRAME_SAMPLES), &silence).expect("in view");
		let out_view =
			ArrayViewMut2::from_shape((1, FRAME_SAMPLES), &mut df_out).expect("out view");
		let _ = bare_df.process(in_view, out_view).expect("warm bare sil");
		frame.fill(0.0);
		let _ = maximum.process_frame(&mut frame).expect("warm max sil");
		frame.fill(0.0);
		let _ = studio.process_frame(&mut frame).expect("warm studio sil");
	}

	assert!(maximum.is_sleeping());
	assert!(studio.is_sleeping());

	let max_neural_before = maximum.neural_frames_processed();
	let studio_neural_before = studio.neural_frames_processed();
	let before_sil = allocs();
	for _ in 0..FRAMES {
		frame.fill(0.0);
		let _ = maximum.process_frame(&mut frame).expect("max sil");
		frame.fill(0.0);
		let _ = studio.process_frame(&mut frame).expect("studio sil");
	}
	let sil_delta = allocs() - before_sil;
	assert_eq!(
		sil_delta, 0,
		"Maximum and Studio settled-silence path must allocate 0 times (got {sil_delta})"
	);
	assert_eq!(
		maximum.neural_frames_processed(),
		max_neural_before,
		"Maximum mode must skip neural inference during digital-silence sleep"
	);
	assert_eq!(
		studio.neural_frames_processed(),
		studio_neural_before,
		"Studio mode must skip neural inference during digital-silence sleep"
	);

	// Also prove Balanced mode digital-silence sleep + wake allocates strictly 0 times.
	for _ in 0..45 {
		frame.fill(0.0);
		let _ = balanced.process_frame(&mut frame).expect("bal sil warm");
	}
	assert!(balanced.is_sleeping());
	let bal_neural_before = balanced.neural_frames_processed();
	let before_bal_sleep = allocs();
	for _ in 0..FRAMES {
		frame.fill(0.0);
		let _ = balanced.process_frame(&mut frame).expect("bal sil");
	}
	assert_eq!(balanced.neural_frames_processed(), bal_neural_before);
	frame.copy_from_slice(&src_48k);
	let _ = balanced.process_frame(&mut frame).expect("bal wake");
	assert!(!balanced.is_sleeping());
	assert_eq!(balanced.neural_frames_processed(), bal_neural_before + 1);
	let bal_sleep_wake_delta = allocs() - before_bal_sleep;
	assert_eq!(
		bal_sleep_wake_delta, 0,
		"Balanced sleep + instant wake must allocate 0 times (got {bal_sleep_wake_delta})"
	);

	// Now drive strong voiced speech (> +15 dB LSNR) so bare DfTract, Maximum, and Studio all
	// execute the identical full encoder + ERB decoder + DF decoder ONNX path on every frame.
	let voiced: [f32; FRAME_SAMPLES] = std::array::from_fn(|i| {
		let t = i as f32 / 48_000.0;
		let f0 = 180.0_f32;
		(0.20 * (std::f32::consts::TAU * f0 * t).sin()
			+ 0.25 * (std::f32::consts::TAU * 2.0 * f0 * t).sin()
			+ 0.22 * (std::f32::consts::TAU * 3.0 * f0 * t).sin()
			+ 0.14 * (std::f32::consts::TAU * 5.0 * f0 * t).sin())
		.clamp(-0.9, 0.9)
	});
	for _ in 0..10 {
		let in_view = ArrayView2::from_shape((1, FRAME_SAMPLES), &voiced).expect("in view");
		let out_view =
			ArrayViewMut2::from_shape((1, FRAME_SAMPLES), &mut df_out).expect("out view");
		let _ = bare_df.process(in_view, out_view).expect("warm bare voice");
		frame.copy_from_slice(&voiced);
		let _ = maximum.process_frame(&mut frame).expect("warm max voice");
		frame.copy_from_slice(&voiced);
		let _ = studio.process_frame(&mut frame).expect("warm studio voice");
	}

	let before_bare = allocs();
	for _ in 0..FRAMES {
		let in_view = ArrayView2::from_shape((1, FRAME_SAMPLES), &voiced).expect("in view");
		let out_view =
			ArrayViewMut2::from_shape((1, FRAME_SAMPLES), &mut df_out).expect("out view");
		let _ = bare_df.process(in_view, out_view).expect("bare df");
	}
	let bare_delta = allocs() - before_bare;

	let before_max = allocs();
	for _ in 0..FRAMES {
		frame.copy_from_slice(&voiced);
		let _ = maximum.process_frame(&mut frame).expect("maximum");
	}
	let max_delta = allocs() - before_max;

	let before_studio = allocs();
	for _ in 0..FRAMES {
		frame.copy_from_slice(&voiced);
		let _ = studio.process_frame(&mut frame).expect("studio");
	}
	let studio_delta = allocs() - before_studio;

	assert_eq!(
		max_delta,
		bare_delta,
		"Maximum mode wrapper added {} allocations beyond bare DfTract ({max_delta} vs {bare_delta})",
		max_delta.saturating_sub(bare_delta)
	);
	assert_eq!(
		studio_delta,
		bare_delta,
		"Studio mode wrapper added {} allocations beyond bare DfTract ({studio_delta} vs {bare_delta})",
		studio_delta.saturating_sub(bare_delta)
	);
}
