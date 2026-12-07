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

#[inline]
fn sanitize_sample(sample: f32) -> f32 {
	if sample.is_finite() {
		sample.clamp(-1.0, 1.0)
	} else {
		0.0
	}
}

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

impl BiquadHighPass {
	/// Constructs a 2nd-order Butterworth (`Q = 1 / sqrt(2)`) high-pass filter.
	pub fn new(sample_rate: u32, cutoff_hz: f32) -> Self {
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

		Self {
			b0: b0 as f32,
			b1: b1 as f32,
			b2: b2 as f32,
			a1: a1 as f32,
			a2: a2 as f32,
			z1: 0.0,
			z2: 0.0,
		}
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
		let x = sanitize_sample(x);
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
		for sample in samples {
			*sample = self.process_sample(*sample);
		}
	}
}

/// High-precision mono resampler targeting canonical 48 kHz 10 ms (`480`-sample) frames.
///
/// Uses zero-overhead passthrough when the input device already captures at 48 kHz, and
/// pre-allocated `rubato` band-limited FFT or sinc resampling otherwise.
pub struct MonoResampler {
	input_rate: u32,
	inner: ResamplerBackend,
	in_buf: Vec<f32>,
	in_len: usize,
	out_scratch: Vec<f32>,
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
				in_buf: vec![0.0; FRAME_SAMPLES],
				in_len: 0,
				out_scratch: Vec::new(),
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
			in_buf: vec![0.0; max_in * 2],
			in_len: 0,
			out_scratch: vec![0.0; max_out],
		})
	}

	/// Returns the configured input sample rate in Hz.
	#[inline]
	pub fn input_rate(&self) -> u32 {
		self.input_rate
	}

	/// Resets buffered state without heap allocation.
	pub fn reset(&mut self) {
		self.in_len = 0;
		self.in_buf.fill(0.0);
		self.out_scratch.fill(0.0);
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
			// Allocation-free sanitized passthrough when already at 48 kHz.
			let mut frame = [0.0_f32; FRAME_SAMPLES];
			while !input.is_empty() {
				if self.in_len == 0 && input.len() >= FRAME_SAMPLES {
					let (chunk, rest) = input.split_at(FRAME_SAMPLES);
					for (dst, &src) in frame.iter_mut().zip(chunk) {
						*dst = sanitize_sample(src);
					}
					on_frame(&frame);
					input = rest;
				} else {
					let take = (FRAME_SAMPLES - self.in_len).min(input.len());
					for (dst, &src) in self.in_buf[self.in_len..self.in_len + take]
						.iter_mut()
						.zip(&input[..take])
					{
						*dst = sanitize_sample(src);
					}
					self.in_len += take;
					input = &input[take..];
					if self.in_len == FRAME_SAMPLES {
						let buffered: &[f32; FRAME_SAMPLES] = self.in_buf[..FRAME_SAMPLES]
							.try_into()
							.map_err(|_| "Invalid passthrough buffer size")?;
						on_frame(buffered);
						self.in_len = 0;
					}
				}
			}
			return Ok(());
		}

		while !input.is_empty() {
			let space = self.in_buf.len().saturating_sub(self.in_len);
			let take = space.min(input.len());
			if take > 0 {
				for (dst, &src) in self.in_buf[self.in_len..self.in_len + take]
					.iter_mut()
					.zip(&input[..take])
				{
					*dst = sanitize_sample(src);
				}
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
				let consumed = consumed.min(self.in_len);
				if consumed > 0 {
					let remaining = self.in_len - consumed;
					self.in_buf.copy_within(consumed..self.in_len, 0);
					self.in_len = remaining;
				}
				if produced >= FRAME_SAMPLES {
					let frame: &[f32; FRAME_SAMPLES] = self.out_scratch[..FRAME_SAMPLES]
						.try_into()
						.map_err(|_| "Invalid resampler output size")?;
					on_frame(frame);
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
	fn passthrough_48k_sanitizes_non_finite_and_out_of_range_samples() {
		let mut resampler = MonoResampler::new(48_000).unwrap();
		let mut dirty = [0.25_f32; FRAME_SAMPLES];
		dirty[0] = f32::NAN;
		dirty[1] = f32::INFINITY;
		dirty[2] = f32::NEG_INFINITY;
		dirty[3] = 10.0;
		dirty[4] = -10.0;
		dirty[250] = f32::NAN;
		dirty[251] = f32::INFINITY;
		dirty[252] = f32::NEG_INFINITY;
		dirty[253] = 10.0;
		dirty[254] = -10.0;

		let mut emitted = Vec::new();
		resampler
			.push_and_drain(&dirty, |frame| emitted.push(*frame))
			.unwrap();
		resampler
			.push_and_drain(&dirty[..200], |frame| emitted.push(*frame))
			.unwrap();
		resampler
			.push_and_drain(&dirty[200..], |frame| emitted.push(*frame))
			.unwrap();

		assert_eq!(emitted.len(), 2);
		for frame in &emitted {
			for &s in frame {
				assert!(
					s.is_finite() && (-1.0..=1.0).contains(&s),
					"passthrough emitted unsanitized sample {s}"
				);
			}
		}
	}
}
