//! Dedicated zero-allocation proof on the real-time audio callback & lock-free DSP paths.
//!
//! Uses a custom `GlobalAlloc` counter to assert strictly 0 heap allocations during steady-state
//! execution of:
//! 1. `CaptureRingProducer::push_samples` & `CaptureRingConsumer::pop_frame` (CPAL RT callback).
//! 2. `BiquadHighPass`, `AdaptiveNoiseFloor`, `IntelligentVad`, and `SoftDynamics`.
//! 3. `MonoResampler::push_and_drain` (both 48 kHz passthrough and 44.1 -> 48 kHz FFT resampler).
//! 4. `NoiseSuppressor::process_frame` in `Off` and `Balanced` (RNNoise) modes.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

use mashcord_noise_suppressor::{
	DEFAULT_RING_FRAMES, FRAME_SAMPLES, MonoResampler, NoiseSuppressor, SuppressorConfig,
	SuppressorMode, capture_ring,
};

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
fn real_time_audio_callback_and_balanced_dsp_perform_zero_heap_allocations() {
	// Pre-allocate all pipeline components outside the real-time path.
	let (mut tx, mut rx) = capture_ring(DEFAULT_RING_FRAMES);
	let mut resampler_48k = MonoResampler::new(48_000).expect("48k");
	let mut resampler_44k = MonoResampler::new(44_100).expect("44.1k");
	let mut balanced = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Balanced,
		..SuppressorConfig::default()
	})
	.expect("balanced");
	let mut off = NoiseSuppressor::new(SuppressorConfig {
		mode: SuppressorMode::Off,
		..SuppressorConfig::default()
	})
	.expect("off");

	let src_48k: [f32; FRAME_SAMPLES] = std::array::from_fn(|i| (i as f32 * 0.05).sin() * 0.25);
	let src_48k_odd: [f32; 160] = std::array::from_fn(|i| (i as f32 * 0.05).sin() * 0.25);
	let src_44k: [f32; 512] = std::array::from_fn(|i| (i as f32 * 0.05).sin() * 0.25);
	let mut frame = [0.0_f32; FRAME_SAMPLES];

	// Warm up one cycle so any lazy OS/runtime initialization is excluded.
	let _ = balanced.process_frame(&mut frame);

	let before = allocs();
	for _ in 0..100 {
		// 1. Real-time audio callback push + worker pop.
		assert_eq!(tx.push_samples(&src_48k), FRAME_SAMPLES);
		assert!(rx.pop_frame(&mut frame));

		// 2. 48 kHz passthrough (aligned & odd-sized chunks) & 44.1 kHz FFT resampler.
		resampler_48k
			.push_and_drain(&src_48k, |f| frame.copy_from_slice(f))
			.expect("48k resample");
		resampler_48k
			.push_and_drain(&src_48k_odd, |f| frame.copy_from_slice(f))
			.expect("48k odd resample");
		resampler_44k
			.push_and_drain(&src_44k, |f| frame.copy_from_slice(f))
			.expect("44.1k resample");

		// 3. Full Off and Balanced (HPF + RNNoise + AdaptiveFloor + VAD + SoftDynamics) pass.
		let _ = off.process_frame(&mut frame).expect("off");
		let _ = balanced.process_frame(&mut frame).expect("balanced");
	}
	let delta = allocs() - before;
	assert_eq!(
		delta, 0,
		"Real-time capture ring, resampler, and Balanced DSP must allocate 0 times (got {delta})"
	);
}
