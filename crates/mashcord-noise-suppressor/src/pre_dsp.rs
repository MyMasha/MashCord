//! Pre-DSP conditioning: 2nd-order Butterworth high-pass filter and band-limited resampling.

use rubato::{
	Async, Fft, FixedAsync, FixedSync, Resampler, SincInterpolationParameters,
	SincInterpolationType, WindowFunction, audioadapter_buffers::direct::InterleavedSlice,
};

use crate::{FRAME_SAMPLES, SAMPLE_RATE};

/// Default high-pass cutoff frequency (Hz) removing desk rumble, HVAC hum and mic plosives.
pub const DEFAULT_HPF_CUTOFF_HZ: f32 = 75.0;

/// Threshold below which filter state values are flushed to zero to prevent subnormal stalls.
const DENORMAL_FLUSH: f32 = 1e-24;

/// 2nd-order Butterworth high-pass biquad filter (Direct Form II Transposed).
///
/// Runs strictly allocation-free in `f32` with denormal flushing.
#[derive(Clone, Debug)]
pub struct BiquadHighPass {
	b0: f32,
	b1: f32,
	b2: f32,
	a1: f32,
	a2: f32,
	z1: f32,
	z2: f32,
}

fn highpass_coefficients(sample_rate: u32, cutoff_hz: f32) -> (f32, f32, f32, f32, f32) {
	let sr = (sample_rate.max(8_000)) as f64;
	let cutoff = if cutoff_hz.is_finite() {
		f64::from(cutoff_hz)
	} else {
		f64::from(DEFAULT_HPF_CUTOFF_HZ)
	};
	let fc = cutoff.clamp(20.0, sr * 0.45);
	let w0 = 2.0 * std::f64::consts::PI * fc / sr;
	let cos_w0 = w0.cos();
	let sin_w0 = w0.sin();
	let alpha = sin_w0 / std::f64::consts::SQRT_2; // Q = 1 / sqrt(2)

	let a0 = 1.0 + alpha;
	let b0 = ((1.0 + cos_w0) * 0.5) / a0;
	let b1 = (-(1.0 + cos_w0)) / a0;
	let b2 = ((1.0 + cos_w0) * 0.5) / a0;
	let a1 = (-2.0 * cos_w0) / a0;
	let a2 = (1.0 - alpha) / a0;
	(b0 as f32, b1 as f32, b2 as f32, a1 as f32, a2 as f32)
}

impl BiquadHighPass {
	/// Constructs a 2nd-order Butterworth (`Q = 1 / sqrt(2)`) high-pass filter.
	pub fn new(sample_rate: u32, cutoff_hz: f32) -> Self {
		let (b0, b1, b2, a1, a2) = highpass_coefficients(sample_rate, cutoff_hz);
		Self {
			b0,
			b1,
			b2,
			a1,
			a2,
			z1: 0.0,
			z2: 0.0,
		}
	}

	/// Updates cutoff coefficients in-place while preserving delay state (`z1`, `z2`) to avoid clicks.
	#[inline]
	pub fn set_cutoff(&mut self, sample_rate: u32, cutoff_hz: f32) {
		let (b0, b1, b2, a1, a2) = highpass_coefficients(sample_rate, cutoff_hz);
		self.b0 = b0;
		self.b1 = b1;
		self.b2 = b2;
		self.a1 = a1;
		self.a2 = a2;
	}

	/// Clears filter delay state without reallocating.
	#[inline]
	pub fn reset(&mut self) {
		self.z1 = 0.0;
		self.z2 = 0.0;
	}

	/// Processes a single sample in-place without heap allocation.
	#[inline]
	pub fn process_sample(&mut self, x: f32) -> f32 {
		let x = if x.is_finite() {
			x.clamp(-1.0, 1.0)
		} else {
			0.0
		};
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

	/// Filters an audio buffer in-place without heap allocation.
	#[inline]
	pub fn process_in_place(&mut self, samples: &mut [f32]) {
		let (b0, b1, b2, a1, a2) = (self.b0, self.b1, self.b2, self.a1, self.a2);
		let (mut z1, mut z2) = (self.z1, self.z2);
		for sample in samples {
			let raw = *sample;
			let x = if raw.is_finite() {
				raw.clamp(-1.0, 1.0)
			} else {
				0.0
			};
			let y = b0 * x + z1;
			z1 = b1 * x - a1 * y + z2;
			z2 = b2 * x - a2 * y;
			if z1.abs() < DENORMAL_FLUSH {
				z1 = 0.0;
			}
			if z2.abs() < DENORMAL_FLUSH {
				z2 = 0.0;
			}
			*sample = y;
		}
		self.z1 = z1;
		self.z2 = z2;
	}

	/// Fast in-place biquad pass for frames already sanitized to finite `[-1.0, 1.0]`.
	///
	/// Flushes subnormals once per 64-sample block (poles stay well above `f32::MIN_POSITIVE`
	/// across 64 samples) and keeps all 7 filter scalars in registers.
	#[inline]
	pub(crate) fn process_sanitized_in_place(&mut self, samples: &mut [f32]) {
		let (b0, b1, b2, a1, a2) = (self.b0, self.b1, self.b2, self.a1, self.a2);
		let (mut z1, mut z2) = (self.z1, self.z2);
		for chunk in samples.chunks_mut(64) {
			for sample in chunk {
				let x = *sample;
				let y = b0 * x + z1;
				z1 = b1 * x - a1 * y + z2;
				z2 = b2 * x - a2 * y;
				*sample = y;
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

/// High-precision mono resampler targeting canonical 48 kHz 10 ms (`480`-sample) frames.
///
/// Uses zero-overhead passthrough when the input device already captures at 48 kHz, and
/// pre-allocated `rubato` band-limited FFT or sinc resampling otherwise.
pub struct MonoResampler {
	input_rate: u32,
	inner: ResamplerBackend,
	passthrough_buf: [f32; FRAME_SAMPLES],
	passthrough_len: usize,
	in_buf: Vec<f32>,
	in_len: usize,
	out_scratch: Vec<f32>,
	out_stage: Vec<f32>,
	out_len: usize,
}

enum ResamplerBackend {
	Passthrough,
	Fft(Box<Fft<f32>>),
	Sinc(Box<Async<f32>>),
}

impl MonoResampler {
	/// Creates a mono resampler from `input_rate` Hz to canonical 48,000 Hz.
	pub fn new(input_rate: u32) -> Result<Self, &'static str> {
		if !(8_000..=192_000).contains(&input_rate) {
			return Err("Input sample rate must be between 8 kHz and 192 kHz");
		}
		if input_rate == SAMPLE_RATE {
			return Ok(Self {
				input_rate,
				inner: ResamplerBackend::Passthrough,
				passthrough_buf: [0.0; FRAME_SAMPLES],
				passthrough_len: 0,
				in_buf: Vec::new(),
				in_len: 0,
				out_scratch: Vec::new(),
				out_stage: Vec::new(),
				out_len: 0,
			});
		}

		// Prefer synchronous FFT resampler with fixed 480-sample output frames when exact ratio
		// fits cleanly; fall back to high-quality windowed-sinc asynchronous resampler.
		let inner = match Fft::<f32>::new(
			input_rate as usize,
			SAMPLE_RATE as usize,
			FRAME_SAMPLES,
			1,
			FixedSync::Output,
		) {
			Ok(fft) => ResamplerBackend::Fft(Box::new(fft)),
			Err(_) => {
				let ratio = f64::from(SAMPLE_RATE) / f64::from(input_rate);
				let params = SincInterpolationParameters::new(64, WindowFunction::BlackmanHarris2)
					.oversampling_factor(128)
					.interpolation(SincInterpolationType::Cubic);
				let sinc = Async::<f32>::new_sinc(
					ratio,
					1.05,
					&params,
					FRAME_SAMPLES,
					1,
					FixedAsync::Output,
				)
				.map_err(|_| "Could not initialize audio resampler")?;
				ResamplerBackend::Sinc(Box::new(sinc))
			}
		};

		let max_in = match &inner {
			ResamplerBackend::Passthrough => FRAME_SAMPLES,
			ResamplerBackend::Fft(r) => r.input_frames_max().max(FRAME_SAMPLES),
			ResamplerBackend::Sinc(r) => r.input_frames_max().max(FRAME_SAMPLES),
		};
		let max_out = match &inner {
			ResamplerBackend::Passthrough => FRAME_SAMPLES,
			ResamplerBackend::Fft(r) => r.output_frames_max().max(FRAME_SAMPLES),
			ResamplerBackend::Sinc(r) => r.output_frames_max().max(FRAME_SAMPLES),
		};

		Ok(Self {
			input_rate,
			inner,
			passthrough_buf: [0.0; FRAME_SAMPLES],
			passthrough_len: 0,
			in_buf: vec![0.0; max_in * 2],
			in_len: 0,
			out_scratch: vec![0.0; max_out],
			// Capacity guarantees any `produced <= max_out` fits alongside `< FRAME_SAMPLES` staged tail.
			out_stage: vec![0.0; FRAME_SAMPLES + max_out],
			out_len: 0,
		})
	}

	/// Returns the configured input sample rate in Hz.
	#[inline]
	pub fn input_rate(&self) -> u32 {
		self.input_rate
	}

	/// Resets buffered state without heap allocation.
	pub fn reset(&mut self) {
		self.passthrough_len = 0;
		self.passthrough_buf.fill(0.0);
		self.in_len = 0;
		self.in_buf.fill(0.0);
		self.out_scratch.fill(0.0);
		self.out_stage.fill(0.0);
		self.out_len = 0;
		match &mut self.inner {
			ResamplerBackend::Passthrough => {}
			ResamplerBackend::Fft(r) => r.reset(),
			ResamplerBackend::Sinc(r) => r.reset(),
		}
	}

	/// Feeds mono input samples at `input_rate` and invokes `on_frame` for each exact
	/// 480-sample (10 ms @ 48 kHz) output frame produced. Runs allocation-free.
	pub fn push_and_drain(
		&mut self,
		mut input: &[f32],
		mut on_frame: impl FnMut(&[f32; FRAME_SAMPLES]),
	) -> Result<(), &'static str> {
		if matches!(self.inner, ResamplerBackend::Passthrough) {
			// Direct zero-copy fast path when already 48 kHz; partial remainders stage inline.
			stage_and_drain_frames(
				&mut self.passthrough_buf,
				&mut self.passthrough_len,
				input,
				&mut on_frame,
			);
			return Ok(());
		}

		while !input.is_empty() {
			let space = self.in_buf.len().saturating_sub(self.in_len);
			let take = space.min(input.len());
			if take > 0 {
				self.in_buf[self.in_len..self.in_len + take].copy_from_slice(&input[..take]);
				self.in_len += take;
				input = &input[take..];
			}

			let prev_in_len = self.in_len;
			loop {
				let needed = match &self.inner {
					ResamplerBackend::Passthrough => unreachable!(),
					ResamplerBackend::Fft(r) => r.input_frames_next(),
					ResamplerBackend::Sinc(r) => r.input_frames_next(),
				};
				if self.in_len < needed {
					break;
				}
				let in_adapter = InterleavedSlice::new(&self.in_buf[..needed], 1, needed)
					.map_err(|_| "Invalid resampler input buffer")?;
				let out_cap = self.out_scratch.len();
				let mut out_adapter = InterleavedSlice::new_mut(&mut self.out_scratch, 1, out_cap)
					.map_err(|_| "Invalid resampler output buffer")?;
				let (consumed, produced) = match &mut self.inner {
					ResamplerBackend::Passthrough => unreachable!(),
					ResamplerBackend::Fft(r) => r
						.process_into_buffer(&in_adapter, &mut out_adapter, None)
						.map_err(|_| "FFT resampler failed")?,
					ResamplerBackend::Sinc(r) => r
						.process_into_buffer(&in_adapter, &mut out_adapter, None)
						.map_err(|_| "Sinc resampler failed")?,
				};
				if consumed > 0 {
					let remaining = self.in_len - consumed;
					self.in_buf.copy_within(consumed..self.in_len, 0);
					self.in_len = remaining;
				}
				if produced > 0 {
					stage_and_drain_frames(
						&mut self.out_stage,
						&mut self.out_len,
						&self.out_scratch[..produced],
						&mut on_frame,
					);
				}
				if consumed == 0 {
					break;
				}
			}
			if take == 0 && self.in_len == prev_in_len {
				return Err("Resampler made no progress");
			}
		}
		Ok(())
	}
}

/// Emits exact `FRAME_SAMPLES` frames from `produced`, preserving any non-`FRAME_SAMPLES`
/// counts or remainders in the fixed-capacity `stage` buffer without heap allocation.
#[inline]
fn stage_and_drain_frames(
	stage: &mut [f32],
	stage_len: &mut usize,
	mut produced: &[f32],
	on_frame: &mut impl FnMut(&[f32; FRAME_SAMPLES]),
) {
	while !produced.is_empty() {
		if *stage_len == 0 && produced.len() >= FRAME_SAMPLES {
			let (chunk, rest) = produced.split_at(FRAME_SAMPLES);
			let frame: &[f32; FRAME_SAMPLES] = chunk.try_into().expect("exact 480-sample output");
			on_frame(frame);
			produced = rest;
			continue;
		}
		let space = stage.len() - *stage_len;
		let take = space.min(produced.len());
		let end = *stage_len + take;
		stage[*stage_len..end].copy_from_slice(&produced[..take]);
		*stage_len = end;
		produced = &produced[take..];

		let mut read_pos = 0;
		while *stage_len - read_pos >= FRAME_SAMPLES {
			let frame: &[f32; FRAME_SAMPLES] = stage[read_pos..read_pos + FRAME_SAMPLES]
				.try_into()
				.expect("exact 480-sample staged frame");
			on_frame(frame);
			read_pos += FRAME_SAMPLES;
		}
		if read_pos > 0 {
			let remaining = *stage_len - read_pos;
			if remaining > 0 {
				stage.copy_within(read_pos..*stage_len, 0);
			}
			*stage_len = remaining;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn high_pass_non_finite_cutoff_falls_back_without_nan_poisoning() {
		for cutoff in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
			let mut filter = BiquadHighPass::new(SAMPLE_RATE, cutoff);
			for sample in [0.5, -0.25, 0.75, 0.0] {
				assert!(filter.process_sample(sample).is_finite());
			}
		}
	}

	#[test]
	fn staging_buffer_preserves_arbitrary_non_frame_produced_counts_losslessly() {
		// Exercises counts < 480, == 480, > 480, and > 2*480 without discarding tail samples.
		let chunks = [0usize, 1, 127, 479, 481, 480, 965, 31, 476];
		let total: usize = chunks.iter().sum();
		let expected: Vec<f32> = (0..total).map(|i| i as f32).collect();

		let mut stage = vec![0.0_f32; FRAME_SAMPLES + 1024];
		let mut stage_len = 0usize;
		let mut emitted = Vec::new();
		let mut cursor = 0usize;
		for len in chunks {
			stage_and_drain_frames(
				&mut stage,
				&mut stage_len,
				&expected[cursor..cursor + len],
				&mut |frame| emitted.extend_from_slice(frame),
			);
			cursor += len;
		}

		let expected_complete = (total / FRAME_SAMPLES) * FRAME_SAMPLES;
		assert_eq!(emitted.len(), expected_complete);
		assert_eq!(stage_len, total - expected_complete);
		assert_eq!(&emitted[..], &expected[..expected_complete]);
		assert_eq!(&stage[..stage_len], &expected[expected_complete..]);
	}

	#[test]
	fn passthrough_resampler_avoids_heap_buffers_and_preserves_odd_chunks() {
		let mut resampler = MonoResampler::new(SAMPLE_RATE).expect("48k passthrough");
		assert_eq!(resampler.in_buf.capacity(), 0);
		assert_eq!(resampler.out_scratch.capacity(), 0);
		assert_eq!(resampler.out_stage.capacity(), 0);

		let src: Vec<f32> = (0..FRAME_SAMPLES * 3).map(|i| i as f32 * 1e-4).collect();
		let mut out = Vec::new();
		for chunk in src.chunks(137) {
			resampler
				.push_and_drain(chunk, |frame| out.extend_from_slice(frame))
				.expect("passthrough push");
		}
		assert_eq!(out, src);
		assert_eq!(resampler.in_buf.capacity(), 0);
	}
}
