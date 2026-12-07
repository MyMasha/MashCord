//! One-pass letterboxed BGRA scaling and BT.601 limited-range 4:2:0 conversion.
//!
//! Screen sources rarely match the stream preset (a 1440p monitor streamed at 1080p), so
//! scaling, color conversion and chroma packing happen together in integer arithmetic,
//! split into row bands across a persistent worker pool, and written into the encoder's
//! input buffer. Coefficients match openh264's converter, so both encoders look the same.
use super::{RawFrame, validate_frame};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

/// Destination chroma layout after the full-size luma plane.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chroma {
	/// NV12: one interleaved UV plane (Media Foundation input).
	#[cfg_attr(target_os = "macos", allow(dead_code))]
	Interleaved,
	/// I420: separate U then V planes (openh264 input).
	Planar,
}

/// Exact fixed-point reciprocals for `div_rounded(sum, count)` with `count in 1..=64`
/// and `sum <= count * 255`: `((sum + count/2) * ceil(2^24 / count)) >> 24 == (sum + count/2) / count`.
const RECIP_SHIFT: u32 = 24;
const RECIP: [u32; 65] = {
	let mut table = [0u32; 65];
	let mut count = 1usize;
	while count <= 64 {
		table[count] = (1u64 << RECIP_SHIFT).div_ceil(count as u64) as u32;
		count += 1;
	}
	table
};

#[inline(always)]
fn div_rounded(sum: u32, count: u32) -> u32 {
	let num = sum + (count >> 1);
	if let Some(&recip) = RECIP.get(count as usize) {
		((u64::from(num) * u64::from(recip)) >> RECIP_SHIFT) as u32
	} else {
		num / count
	}
}

/// Bilinear source tap: byte offsets of the two neighbours and the 8-bit blend weight.
#[derive(Clone, Copy)]
struct Tap {
	near: usize,
	far: usize,
	weight: u32,
}

/// Destination axis mapping into a source axis, with letterbox bounds.
/// Uses bilinear taps when 1:1 or upscaling, and exact box/area pixel spans when downscaling
/// so desktop text and thin UI lines stay crisp without aliasing shimmer.
struct Axis {
	taps: Vec<Tap>,
	spans: Vec<(usize, usize)>,
	downscaling: bool,
	start: usize,
	end: usize,
}

impl Axis {
	fn new(source: usize, scaled: usize, destination: usize, step: usize) -> Self {
		let start = (destination - scaled) / 2;
		let downscaling = scaled < source;
		let taps = (0..scaled)
			.map(|index| {
				let position = ((index as f64 + 0.5) * source as f64 / scaled as f64 - 0.5)
					.clamp(0.0, (source - 1) as f64);
				let near = position as usize;
				Tap {
					near: near * step,
					far: (near + 1).min(source - 1) * step,
					weight: ((position - near as f64) * 256.0) as u32,
				}
			})
			.collect();
		let spans = if downscaling {
			(0..scaled)
				.map(|index| {
					let first = index * source / scaled;
					let last = ((index + 1) * source).div_ceil(scaled).min(source);
					(first * step, last.max(first + 1) * step)
				})
				.collect()
		} else {
			Vec::new()
		};
		Self {
			taps,
			spans,
			downscaling,
			start,
			end: start + scaled,
		}
	}

	fn tap(&self, index: usize) -> Option<Tap> {
		(self.start..self.end)
			.contains(&index)
			.then(|| self.taps[index - self.start])
	}

	fn span(&self, index: usize) -> Option<(usize, usize)> {
		(self.start..self.end)
			.contains(&index)
			.then(|| self.spans[index - self.start])
	}
}

/// Reusable per-band scratch rows so scaled conversion allocates zero heap memory per frame.
#[derive(Default)]
struct RowScratch {
	top: Vec<[u32; 3]>,
	bottom: Vec<[u32; 3]>,
	/// L1-resident vertical pixel-sum accumulator for separable box downscaling.
	vert: Vec<[u32; 3]>,
}

impl RowScratch {
	fn prepare(&mut self, width: usize) {
		if self.top.len() != width {
			self.top.resize(width, [0; 3]);
			self.bottom.resize(width, [0; 3]);
		}
	}

	fn prepare_vert(&mut self, source_width: usize) -> &mut [[u32; 3]] {
		if self.vert.len() != source_width {
			self.vert.resize(source_width, [0; 3]);
		}
		&mut self.vert[..source_width]
	}
}

/// Output buffers owned by one persistent helper thread, reused across frames.
#[derive(Default)]
struct WorkerOutput {
	luma: Vec<u8>,
	chroma_a: Vec<u8>,
	chroma_b: Vec<u8>,
}

struct BandSlice {
	first: usize,
	count: usize,
	luma_offset: usize,
	chroma_offset: usize,
}

struct PoolJob {
	frame: Arc<RawFrame>,
	axes: Option<(Arc<Axis>, Arc<Axis>)>,
	width: usize,
	chroma: Chroma,
	slices: Vec<BandSlice>,
}

struct PoolState {
	generation: u64,
	shutdown: bool,
	job: Option<Arc<PoolJob>>,
	remaining: usize,
}

/// Persistent worker pool that avoids per-frame OS thread creation/teardown on Windows.
struct BandPool {
	shared: Arc<(Mutex<PoolState>, Condvar, Condvar)>,
	outputs: Vec<Arc<Mutex<WorkerOutput>>>,
	threads: Vec<std::thread::JoinHandle<()>>,
}

impl BandPool {
	fn new(workers: usize) -> Self {
		let shared = Arc::new((
			Mutex::new(PoolState {
				generation: 0,
				shutdown: false,
				job: None,
				remaining: 0,
			}),
			Condvar::new(),
			Condvar::new(),
		));
		let mut outputs = Vec::with_capacity(workers);
		let mut threads = Vec::with_capacity(workers);
		for index in 0..workers {
			let output = Arc::new(Mutex::new(WorkerOutput::default()));
			outputs.push(output.clone());
			let shared = shared.clone();
			let handle = std::thread::Builder::new()
				.name(format!("screen-conv-{index}"))
				.spawn(move || worker_loop(index, shared, output));
			if let Ok(handle) = handle {
				threads.push(handle);
			} else {
				outputs.pop();
				break;
			}
		}
		Self {
			shared,
			outputs,
			threads,
		}
	}

	fn worker_count(&self) -> usize {
		self.outputs.len()
	}

	fn dispatch_and_join(
		&self,
		job: Arc<PoolJob>,
		local: impl FnOnce(&mut [u8]),
		output: &mut [u8],
		width: usize,
		height: usize,
		chroma: Chroma,
	) {
		let active = job.slices.len().min(self.outputs.len());
		if active == 0 {
			local(output);
			return;
		}
		let (lock, work_ready, work_done) = &*self.shared;
		{
			let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
			state.job = Some(job.clone());
			state.remaining = active;
			state.generation = state.generation.wrapping_add(1);
			work_ready.notify_all();
		}
		local(output);
		{
			let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
			while state.remaining > 0 {
				state = work_done
					.wait(state)
					.unwrap_or_else(PoisonError::into_inner);
			}
			state.job = None;
		}
		let (luma_all, chroma_planes) = output.split_at_mut(width * height);
		match chroma {
			Chroma::Interleaved => {
				for (slot, slice) in self.outputs.iter().zip(job.slices.iter()).take(active) {
					let buf = slot.lock().unwrap_or_else(PoisonError::into_inner);
					let luma_len = slice.count * width;
					let uv_len = slice.count / 2 * width;
					luma_all[slice.luma_offset..slice.luma_offset + luma_len]
						.copy_from_slice(&buf.luma[..luma_len]);
					chroma_planes[slice.chroma_offset..slice.chroma_offset + uv_len]
						.copy_from_slice(&buf.chroma_a[..uv_len]);
				}
			}
			Chroma::Planar => {
				let plane_len = width * height / 4;
				let (u_all, v_all) = chroma_planes.split_at_mut(plane_len);
				for (slot, slice) in self.outputs.iter().zip(job.slices.iter()).take(active) {
					let buf = slot.lock().unwrap_or_else(PoisonError::into_inner);
					let luma_len = slice.count * width;
					let c_len = slice.count / 2 * width / 2;
					luma_all[slice.luma_offset..slice.luma_offset + luma_len]
						.copy_from_slice(&buf.luma[..luma_len]);
					u_all[slice.chroma_offset..slice.chroma_offset + c_len]
						.copy_from_slice(&buf.chroma_a[..c_len]);
					v_all[slice.chroma_offset..slice.chroma_offset + c_len]
						.copy_from_slice(&buf.chroma_b[..c_len]);
				}
			}
		}
	}
}

impl Drop for BandPool {
	fn drop(&mut self) {
		let (lock, work_ready, _) = &*self.shared;
		if let Ok(mut state) = lock.lock() {
			state.shutdown = true;
			state.job = None;
			work_ready.notify_all();
		}
		for handle in self.threads.drain(..) {
			let _ = handle.join();
		}
	}
}

fn worker_loop(
	index: usize,
	shared: Arc<(Mutex<PoolState>, Condvar, Condvar)>,
	output: Arc<Mutex<WorkerOutput>>,
) {
	let (lock, work_ready, work_done) = &*shared;
	let mut seen_generation = 0u64;
	let mut scratch = RowScratch::default();
	loop {
		let job = {
			let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
			while !state.shutdown && state.generation == seen_generation {
				state = work_ready
					.wait(state)
					.unwrap_or_else(PoisonError::into_inner);
			}
			if state.shutdown {
				return;
			}
			seen_generation = state.generation;
			state
				.job
				.as_ref()
				.filter(|job| index < job.slices.len())
				.cloned()
		};
		let Some(job) = job else {
			continue;
		};
		let Some(slice) = job.slices.get(index) else {
			continue;
		};
		let (first, count) = (slice.first, slice.count);
		let luma_len = count * job.width;
		let chroma_bytes = count / 2 * job.width / 2;
		let mut buf = output.lock().unwrap_or_else(PoisonError::into_inner);
		if buf.luma.len() != luma_len {
			buf.luma.resize(luma_len, 0);
		}
		match job.chroma {
			Chroma::Interleaved => {
				let uv_len = chroma_bytes * 2;
				if buf.chroma_a.len() != uv_len {
					buf.chroma_a.resize(uv_len, 0);
				}
			}
			Chroma::Planar => {
				if buf.chroma_a.len() != chroma_bytes {
					buf.chroma_a.resize(chroma_bytes, 0);
				}
				if buf.chroma_b.len() != chroma_bytes {
					buf.chroma_b.resize(chroma_bytes, 0);
				}
			}
		}
		let WorkerOutput {
			luma,
			chroma_a,
			chroma_b,
		} = &mut *buf;
		let band_chroma = match job.chroma {
			Chroma::Interleaved => Out::Interleaved(&mut chroma_a[..chroma_bytes * 2]),
			Chroma::Planar => {
				Out::Planar(&mut chroma_a[..chroma_bytes], &mut chroma_b[..chroma_bytes])
			}
		};
		run_band(
			&job.frame.data,
			job.frame.width as usize,
			job.frame.height as usize,
			job.frame.stride,
			job.axes.as_ref().map(|(c, r)| (&**c, &**r)),
			job.width,
			first,
			&mut luma[..luma_len],
			band_chroma,
			&mut scratch,
		);
		drop(buf);
		// Release our Arc<RawFrame> reference before notifying completion so the
		// caller can unwrap or recycle the frame immediately after dispatch returns.
		drop(job);
		let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
		state.remaining = state.remaining.saturating_sub(1);
		if state.remaining == 0 {
			work_done.notify_one();
		}
	}
}

/// Reusable BGRA-to-YUV420 converter holding cached scaling axes, scratch buffers, and a
/// persistent worker pool so steady-state streaming performs zero thread spawns and zero
/// heap allocations per frame.
#[derive(Default)]
pub(crate) struct Converter {
	cached_key: Option<(usize, usize, usize, usize, usize)>,
	cached_axes: Option<(Arc<Axis>, Arc<Axis>)>,
	scratch: RowScratch,
	pool: Option<BandPool>,
}

impl Converter {
	fn axes(
		&mut self,
		source_width: usize,
		source_height: usize,
		stride: usize,
		width: usize,
		height: usize,
	) -> Option<(Arc<Axis>, Arc<Axis>)> {
		if (source_width == width && source_height == height)
			|| (source_width == width * 2 && source_height == height * 2)
		{
			return None;
		}
		let key = (source_width, source_height, stride, width, height);
		if self.cached_key != Some(key) {
			let scale =
				(width as f64 / source_width as f64).min(height as f64 / source_height as f64);
			let scaled_width = ((source_width as f64 * scale).round() as usize).clamp(1, width);
			let scaled_height = ((source_height as f64 * scale).round() as usize).clamp(1, height);
			self.cached_axes = Some((
				Arc::new(Axis::new(source_width, scaled_width, width, 4)),
				Arc::new(Axis::new(source_height, scaled_height, height, stride)),
			));
			self.cached_key = Some(key);
		}
		self.cached_axes.clone()
	}

	/// Fit `frame` into `width`x`height` 4:2:0 `output` (`width * height * 3 / 2` bytes).
	pub(crate) fn convert(
		&mut self,
		frame: &Arc<RawFrame>,
		width: usize,
		height: usize,
		chroma: Chroma,
		output: &mut [u8],
	) -> Result<(), &'static str> {
		validate_frame(frame)?;
		let expected_len = width
			.checked_mul(height)
			.and_then(|pixels| pixels.checked_mul(3))
			.map(|bytes| bytes / 2);
		if width == 0
			|| height == 0
			|| !width.is_multiple_of(2)
			|| !height.is_multiple_of(2)
			|| expected_len != Some(output.len())
		{
			return Err("Invalid screen encoder picture size");
		}
		let (source_width, source_height) = (frame.width as usize, frame.height as usize);
		let axes = self.axes(source_width, source_height, frame.stride, width, height);
		let bands = target_bands(height);
		if bands <= 1 {
			let (luma, chroma_planes) = output.split_at_mut(width * height);
			let band_chroma = match chroma {
				Chroma::Interleaved => Out::Interleaved(chroma_planes),
				Chroma::Planar => {
					let (u, v) = chroma_planes.split_at_mut(width * height / 4);
					Out::Planar(u, v)
				}
			};
			run_band(
				&frame.data,
				source_width,
				source_height,
				frame.stride,
				axes.as_ref().map(|(c, r)| (&**c, &**r)),
				width,
				0,
				luma,
				band_chroma,
				&mut self.scratch,
			);
			return Ok(());
		}
		let pool = self.pool.get_or_insert_with(|| BandPool::new(bands - 1));
		let total_bands = (pool.worker_count() + 1).min(bands);
		// Even row counts keep every chroma row inside one band.
		let band_rows = height.div_ceil(total_bands).next_multiple_of(2);
		let first_count = band_rows.min(height);
		let mut slices = Vec::with_capacity(total_bands.saturating_sub(1));
		let mut row = first_count;
		while row < height {
			let count = band_rows.min(height - row);
			let chroma_offset = match chroma {
				Chroma::Interleaved => row / 2 * width,
				Chroma::Planar => row / 2 * width / 2,
			};
			slices.push(BandSlice {
				first: row,
				count,
				luma_offset: row * width,
				chroma_offset,
			});
			row += count;
		}
		if slices.is_empty() {
			let (luma, chroma_planes) = output.split_at_mut(width * height);
			let band_chroma = match chroma {
				Chroma::Interleaved => Out::Interleaved(chroma_planes),
				Chroma::Planar => {
					let (u, v) = chroma_planes.split_at_mut(width * height / 4);
					Out::Planar(u, v)
				}
			};
			run_band(
				&frame.data,
				source_width,
				source_height,
				frame.stride,
				axes.as_ref().map(|(c, r)| (&**c, &**r)),
				width,
				0,
				luma,
				band_chroma,
				&mut self.scratch,
			);
			return Ok(());
		}
		let job = Arc::new(PoolJob {
			frame: Arc::clone(frame),
			axes: axes.clone(),
			width,
			chroma,
			slices,
		});
		let scratch = &mut self.scratch;
		let first_chroma_bytes = first_count / 2 * width / 2;
		// Band 0 runs directly into `output` on this thread while helper threads fill Bands 1..N.
		let frame_ref = &frame.data;
		let stride = frame.stride;
		pool.dispatch_and_join(
			job,
			|output| {
				let (luma_all, chroma_planes0) = output.split_at_mut(width * height);
				let luma0 = &mut luma_all[..first_count * width];
				let band_chroma = match chroma {
					Chroma::Interleaved => {
						Out::Interleaved(&mut chroma_planes0[..first_chroma_bytes * 2])
					}
					Chroma::Planar => {
						let (u, v) = chroma_planes0.split_at_mut(width * height / 4);
						Out::Planar(&mut u[..first_chroma_bytes], &mut v[..first_chroma_bytes])
					}
				};
				run_band(
					frame_ref,
					source_width,
					source_height,
					stride,
					axes.as_ref().map(|(c, r)| (&**c, &**r)),
					width,
					0,
					luma0,
					band_chroma,
					scratch,
				);
			},
			output,
			width,
			height,
			chroma,
		);
		Ok(())
	}
}

fn target_bands(height: usize) -> usize {
	let cores = std::thread::available_parallelism().map_or(1, |count| count.get());
	// Cap total bands at 4 (calling thread + at most 3 helper threads) so background streaming
	// leaves CPU cores available for the foreground game, DWM, and audio threads.
	let target = if cores >= 4 {
		(cores / 2).clamp(2, 4)
	} else {
		cores.clamp(1, 2)
	};
	target.min(height / 64).max(1)
}

/// Fit `frame` into `width`x`height` 4:2:0 `output` (exactly `width * height * 3 / 2` bytes).
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn bgra_to_yuv420(
	frame: &RawFrame,
	width: usize,
	height: usize,
	chroma: Chroma,
	output: &mut [u8],
) -> Result<(), &'static str> {
	validate_frame(frame)?;
	let expected_len = width
		.checked_mul(height)
		.and_then(|pixels| pixels.checked_mul(3))
		.map(|bytes| bytes / 2);
	if width == 0
		|| height == 0
		|| !width.is_multiple_of(2)
		|| !height.is_multiple_of(2)
		|| expected_len != Some(output.len())
	{
		return Err("Invalid screen encoder picture size");
	}
	let (source_width, source_height) = (frame.width as usize, frame.height as usize);
	let axes = if (source_width == width && source_height == height)
		|| (source_width == width * 2 && source_height == height * 2)
	{
		None
	} else {
		let scale = (width as f64 / source_width as f64).min(height as f64 / source_height as f64);
		let scaled_width = ((source_width as f64 * scale).round() as usize).clamp(1, width);
		let scaled_height = ((source_height as f64 * scale).round() as usize).clamp(1, height);
		Some((
			Axis::new(source_width, scaled_width, width, 4),
			Axis::new(source_height, scaled_height, height, frame.stride),
		))
	};
	let (luma, chroma_planes) = output.split_at_mut(width * height);
	let band_chroma = match chroma {
		Chroma::Interleaved => Out::Interleaved(chroma_planes),
		Chroma::Planar => {
			let (u, v) = chroma_planes.split_at_mut(width * height / 4);
			Out::Planar(u, v)
		}
	};
	let mut scratch = RowScratch::default();
	run_band(
		&frame.data,
		source_width,
		source_height,
		frame.stride,
		axes.as_ref().map(|(c, r)| (c, r)),
		width,
		0,
		luma,
		band_chroma,
		&mut scratch,
	);
	Ok(())
}

#[allow(clippy::too_many_arguments)]
fn run_band(
	source: &[u8],
	source_width: usize,
	_source_height: usize,
	stride: usize,
	axes: Option<(&Axis, &Axis)>,
	width: usize,
	first: usize,
	luma: &mut [u8],
	chroma: Out<'_>,
	scratch: &mut RowScratch,
) {
	match axes {
		None if source_width == width => FastBand {
			source,
			stride,
			width,
			first,
			luma,
			chroma,
		}
		.run(),
		None => HalfBand {
			source,
			stride,
			width,
			first,
			luma,
			chroma,
		}
		.run(),
		Some((columns, rows)) => Band {
			source,
			source_width,
			stride,
			columns,
			rows,
			width,
			first,
			luma,
			chroma,
		}
		.run(scratch),
	}
}

enum Out<'a> {
	Interleaved(&'a mut [u8]),
	Planar(&'a mut [u8], &'a mut [u8]),
}

/// Zero-allocation 1:1 native-size BGRA -> NV12/I420 fast-path.
struct FastBand<'a> {
	source: &'a [u8],
	stride: usize,
	width: usize,
	first: usize,
	luma: &'a mut [u8],
	chroma: Out<'a>,
}

impl FastBand<'_> {
	fn run(self) {
		let width = self.width;
		let half_width = width / 2;
		let row_bytes = width * 4;
		match self.chroma {
			Out::Interleaved(uv) => {
				for (pair, (luma_pair, uv_row)) in self
					.luma
					.chunks_exact_mut(width * 2)
					.zip(uv.chunks_exact_mut(width))
					.enumerate()
				{
					let y0 = (self.first + pair * 2) * self.stride;
					let row0 = &self.source[y0..y0 + row_bytes];
					let row1 = &self.source[y0 + self.stride..y0 + self.stride + row_bytes];
					let (luma0, luma1) = luma_pair.split_at_mut(width);
					for ((((p0, p1), l0), l1), uv_px) in row0
						.as_chunks::<8>()
						.0
						.iter()
						.zip(row1.as_chunks::<8>().0)
						.zip(luma0.as_chunks_mut::<2>().0)
						.zip(luma1.as_chunks_mut::<2>().0)
						.zip(uv_row.as_chunks_mut::<2>().0)
					{
						let (r00, g00, b00) =
							(u32::from(p0[2]), u32::from(p0[1]), u32::from(p0[0]));
						let (r01, g01, b01) =
							(u32::from(p0[6]), u32::from(p0[5]), u32::from(p0[4]));
						let (r10, g10, b10) =
							(u32::from(p1[2]), u32::from(p1[1]), u32::from(p1[0]));
						let (r11, g11, b11) =
							(u32::from(p1[6]), u32::from(p1[5]), u32::from(p1[4]));
						l0[0] = luma([r00, g00, b00]);
						l0[1] = luma([r01, g01, b01]);
						l1[0] = luma([r10, g10, b10]);
						l1[1] = luma([r11, g11, b11]);
						let (u, v) = chroma([
							(r00 + r01 + r10 + r11 + 2) >> 2,
							(g00 + g01 + g10 + g11 + 2) >> 2,
							(b00 + b01 + b10 + b11 + 2) >> 2,
						]);
						uv_px[0] = u;
						uv_px[1] = v;
					}
				}
			}
			Out::Planar(plane_u, plane_v) => {
				for (pair, ((luma_pair, u_row), v_row)) in self
					.luma
					.chunks_exact_mut(width * 2)
					.zip(plane_u.chunks_exact_mut(half_width))
					.zip(plane_v.chunks_exact_mut(half_width))
					.enumerate()
				{
					let y0 = (self.first + pair * 2) * self.stride;
					let row0 = &self.source[y0..y0 + row_bytes];
					let row1 = &self.source[y0 + self.stride..y0 + self.stride + row_bytes];
					let (luma0, luma1) = luma_pair.split_at_mut(width);
					for (((((p0, p1), l0), l1), u_out), v_out) in row0
						.as_chunks::<8>()
						.0
						.iter()
						.zip(row1.as_chunks::<8>().0)
						.zip(luma0.as_chunks_mut::<2>().0)
						.zip(luma1.as_chunks_mut::<2>().0)
						.zip(u_row.iter_mut())
						.zip(v_row.iter_mut())
					{
						let (r00, g00, b00) =
							(u32::from(p0[2]), u32::from(p0[1]), u32::from(p0[0]));
						let (r01, g01, b01) =
							(u32::from(p0[6]), u32::from(p0[5]), u32::from(p0[4]));
						let (r10, g10, b10) =
							(u32::from(p1[2]), u32::from(p1[1]), u32::from(p1[0]));
						let (r11, g11, b11) =
							(u32::from(p1[6]), u32::from(p1[5]), u32::from(p1[4]));
						l0[0] = luma([r00, g00, b00]);
						l0[1] = luma([r01, g01, b01]);
						l1[0] = luma([r10, g10, b10]);
						l1[1] = luma([r11, g11, b11]);
						let (u, v) = chroma([
							(r00 + r01 + r10 + r11 + 2) >> 2,
							(g00 + g01 + g10 + g11 + 2) >> 2,
							(b00 + b01 + b10 + b11 + 2) >> 2,
						]);
						*u_out = u;
						*v_out = v;
					}
				}
			}
		}
	}
}

/// Exact 2x downscale BGRA -> NV12/I420 fast-path (4K->1080p, 1440p->720p): averages 2x2
/// source blocks directly into 1:1 luma/chroma without intermediate row buffers or divisions.
struct HalfBand<'a> {
	source: &'a [u8],
	stride: usize,
	width: usize,
	first: usize,
	luma: &'a mut [u8],
	chroma: Out<'a>,
}

impl HalfBand<'_> {
	#[inline(always)]
	fn avg2x2(p0: &[u8; 8], p1: &[u8; 8]) -> [u32; 3] {
		[
			(u32::from(p0[2]) + u32::from(p0[6]) + u32::from(p1[2]) + u32::from(p1[6]) + 2) >> 2,
			(u32::from(p0[1]) + u32::from(p0[5]) + u32::from(p1[1]) + u32::from(p1[5]) + 2) >> 2,
			(u32::from(p0[0]) + u32::from(p0[4]) + u32::from(p1[0]) + u32::from(p1[4]) + 2) >> 2,
		]
	}

	fn run(self) {
		let width = self.width;
		let half_width = width / 2;
		let src_row_bytes = width * 8;
		match self.chroma {
			Out::Interleaved(uv) => {
				for (pair, (luma_pair, uv_row)) in self
					.luma
					.chunks_exact_mut(width * 2)
					.zip(uv.chunks_exact_mut(width))
					.enumerate()
				{
					let sy = (self.first + pair * 2) * 2 * self.stride;
					let r0 = &self.source[sy..sy + src_row_bytes];
					let r1 = &self.source[sy + self.stride..sy + self.stride + src_row_bytes];
					let r2 =
						&self.source[sy + self.stride * 2..sy + self.stride * 2 + src_row_bytes];
					let r3 =
						&self.source[sy + self.stride * 3..sy + self.stride * 3 + src_row_bytes];
					let (luma0, luma1) = luma_pair.split_at_mut(width);
					for ((((((s0, s1), s2), s3), l0), l1), uv_px) in r0
						.as_chunks::<16>()
						.0
						.iter()
						.zip(r1.as_chunks::<16>().0)
						.zip(r2.as_chunks::<16>().0)
						.zip(r3.as_chunks::<16>().0)
						.zip(luma0.as_chunks_mut::<2>().0)
						.zip(luma1.as_chunks_mut::<2>().0)
						.zip(uv_row.as_chunks_mut::<2>().0)
					{
						let (s0a, s0b) = s0.as_chunks::<8>().0.split_at(1);
						let (s1a, s1b) = s1.as_chunks::<8>().0.split_at(1);
						let (s2a, s2b) = s2.as_chunks::<8>().0.split_at(1);
						let (s3a, s3b) = s3.as_chunks::<8>().0.split_at(1);
						let rgb00 = Self::avg2x2(&s0a[0], &s1a[0]);
						let rgb01 = Self::avg2x2(&s0b[0], &s1b[0]);
						let rgb10 = Self::avg2x2(&s2a[0], &s3a[0]);
						let rgb11 = Self::avg2x2(&s2b[0], &s3b[0]);
						l0[0] = luma(rgb00);
						l0[1] = luma(rgb01);
						l1[0] = luma(rgb10);
						l1[1] = luma(rgb11);
						let (u, v) = chroma([
							(rgb00[0] + rgb01[0] + rgb10[0] + rgb11[0] + 2) >> 2,
							(rgb00[1] + rgb01[1] + rgb10[1] + rgb11[1] + 2) >> 2,
							(rgb00[2] + rgb01[2] + rgb10[2] + rgb11[2] + 2) >> 2,
						]);
						uv_px[0] = u;
						uv_px[1] = v;
					}
				}
			}
			Out::Planar(plane_u, plane_v) => {
				for (pair, ((luma_pair, u_row), v_row)) in self
					.luma
					.chunks_exact_mut(width * 2)
					.zip(plane_u.chunks_exact_mut(half_width))
					.zip(plane_v.chunks_exact_mut(half_width))
					.enumerate()
				{
					let sy = (self.first + pair * 2) * 2 * self.stride;
					let r0 = &self.source[sy..sy + src_row_bytes];
					let r1 = &self.source[sy + self.stride..sy + self.stride + src_row_bytes];
					let r2 =
						&self.source[sy + self.stride * 2..sy + self.stride * 2 + src_row_bytes];
					let r3 =
						&self.source[sy + self.stride * 3..sy + self.stride * 3 + src_row_bytes];
					let (luma0, luma1) = luma_pair.split_at_mut(width);
					for (((((((s0, s1), s2), s3), l0), l1), u_out), v_out) in r0
						.as_chunks::<16>()
						.0
						.iter()
						.zip(r1.as_chunks::<16>().0)
						.zip(r2.as_chunks::<16>().0)
						.zip(r3.as_chunks::<16>().0)
						.zip(luma0.as_chunks_mut::<2>().0)
						.zip(luma1.as_chunks_mut::<2>().0)
						.zip(u_row.iter_mut())
						.zip(v_row.iter_mut())
					{
						let (s0a, s0b) = s0.as_chunks::<8>().0.split_at(1);
						let (s1a, s1b) = s1.as_chunks::<8>().0.split_at(1);
						let (s2a, s2b) = s2.as_chunks::<8>().0.split_at(1);
						let (s3a, s3b) = s3.as_chunks::<8>().0.split_at(1);
						let rgb00 = Self::avg2x2(&s0a[0], &s1a[0]);
						let rgb01 = Self::avg2x2(&s0b[0], &s1b[0]);
						let rgb10 = Self::avg2x2(&s2a[0], &s3a[0]);
						let rgb11 = Self::avg2x2(&s2b[0], &s3b[0]);
						l0[0] = luma(rgb00);
						l0[1] = luma(rgb01);
						l1[0] = luma(rgb10);
						l1[1] = luma(rgb11);
						let (u, v) = chroma([
							(rgb00[0] + rgb01[0] + rgb10[0] + rgb11[0] + 2) >> 2,
							(rgb00[1] + rgb01[1] + rgb10[1] + rgb11[1] + 2) >> 2,
							(rgb00[2] + rgb01[2] + rgb10[2] + rgb11[2] + 2) >> 2,
						]);
						*u_out = u;
						*v_out = v;
					}
				}
			}
		}
	}
}

struct Band<'a> {
	source: &'a [u8],
	source_width: usize,
	stride: usize,
	columns: &'a Axis,
	rows: &'a Axis,
	width: usize,
	first: usize,
	luma: &'a mut [u8],
	chroma: Out<'a>,
}

impl Band<'_> {
	fn run(mut self, scratch: &mut RowScratch) {
		let width = self.width;
		let half_width = width / 2;
		scratch.prepare(width);
		scratch.prepare_vert(self.source_width);
		let RowScratch { top, bottom, vert } = scratch;
		let vert = &mut vert[..self.source_width];
		let pairs = self.luma.len() / width / 2;
		match &mut self.chroma {
			Out::Interleaved(uv) => {
				for (pair, (luma_pair, uv_row)) in self
					.luma
					.chunks_exact_mut(width * 2)
					.zip(uv.chunks_exact_mut(width))
					.enumerate()
				{
					let row = self.first + pair * 2;
					sample_row(
						self.source,
						self.source_width,
						self.stride,
						self.columns,
						self.rows,
						row,
						top,
						vert,
					);
					sample_row(
						self.source,
						self.source_width,
						self.stride,
						self.columns,
						self.rows,
						row + 1,
						bottom,
						vert,
					);
					let (luma0, luma1) = luma_pair.split_at_mut(width);
					for (out, &rgb) in luma0.iter_mut().zip(top.iter()) {
						*out = luma(rgb);
					}
					for (out, &rgb) in luma1.iter_mut().zip(bottom.iter()) {
						*out = luma(rgb);
					}
					for ((t, b), uv_px) in top
						.as_chunks::<2>()
						.0
						.iter()
						.zip(bottom.as_chunks::<2>().0)
						.zip(uv_row.as_chunks_mut::<2>().0)
					{
						let (u, v) = chroma([
							(t[0][0] + t[1][0] + b[0][0] + b[1][0] + 2) >> 2,
							(t[0][1] + t[1][1] + b[0][1] + b[1][1] + 2) >> 2,
							(t[0][2] + t[1][2] + b[0][2] + b[1][2] + 2) >> 2,
						]);
						uv_px[0] = u;
						uv_px[1] = v;
					}
				}
			}
			Out::Planar(plane_u, plane_v) => {
				for pair in 0..pairs {
					let row = self.first + pair * 2;
					sample_row(
						self.source,
						self.source_width,
						self.stride,
						self.columns,
						self.rows,
						row,
						top,
						vert,
					);
					sample_row(
						self.source,
						self.source_width,
						self.stride,
						self.columns,
						self.rows,
						row + 1,
						bottom,
						vert,
					);
					let offset = pair * 2 * width;
					let (luma0, luma1) = self.luma[offset..offset + width * 2].split_at_mut(width);
					for (out, &rgb) in luma0.iter_mut().zip(top.iter()) {
						*out = luma(rgb);
					}
					for (out, &rgb) in luma1.iter_mut().zip(bottom.iter()) {
						*out = luma(rgb);
					}
					let chroma_row = pair * half_width;
					let u_row = &mut plane_u[chroma_row..chroma_row + half_width];
					let v_row = &mut plane_v[chroma_row..chroma_row + half_width];
					for (((t, b), u_out), v_out) in top
						.as_chunks::<2>()
						.0
						.iter()
						.zip(bottom.as_chunks::<2>().0)
						.zip(u_row.iter_mut())
						.zip(v_row.iter_mut())
					{
						let (u, v) = chroma([
							(t[0][0] + t[1][0] + b[0][0] + b[1][0] + 2) >> 2,
							(t[0][1] + t[1][1] + b[0][1] + b[1][1] + 2) >> 2,
							(t[0][2] + t[1][2] + b[0][2] + b[1][2] + 2) >> 2,
						]);
						*u_out = u;
						*v_out = v;
					}
				}
			}
		}
	}
}

/// One destination row as RGB, black outside the letterboxed picture.
#[allow(clippy::too_many_arguments)]
fn sample_row(
	source: &[u8],
	source_width: usize,
	stride: usize,
	columns: &Axis,
	rows: &Axis,
	row: usize,
	out: &mut [[u32; 3]],
	vert: &mut [[u32; 3]],
) {
	if rows.downscaling || columns.downscaling {
		let Some((y_start, y_end)) = (if rows.downscaling {
			rows.span(row)
		} else {
			rows.tap(row).map(|tap| (tap.near, tap.near + stride))
		}) else {
			out.fill([0; 3]);
			return;
		};
		let (left, rest) = out.split_at_mut(columns.start);
		let (active, right) = rest.split_at_mut(columns.end - columns.start);
		left.fill([0; 3]);
		right.fill([0; 3]);
		let row_step = stride.max(1);
		let src_row_bytes = source_width * 4;
		// Separable pass: accumulate source rows linearly into L1-resident `vert` so each source
		// pixel is read once sequentially instead of strided 2D jumps per output pixel.
		let mut y_count = 0u32;
		let mut y_off = y_start;
		if y_off < y_end {
			let line = &source[y_off..y_off + src_row_bytes];
			for (acc, px) in vert.iter_mut().zip(line.as_chunks::<4>().0) {
				*acc = [u32::from(px[2]), u32::from(px[1]), u32::from(px[0])];
			}
			y_count = 1;
			y_off += row_step;
			while y_off < y_end {
				let line = &source[y_off..y_off + src_row_bytes];
				for (acc, px) in vert.iter_mut().zip(line.as_chunks::<4>().0) {
					acc[0] += u32::from(px[2]);
					acc[1] += u32::from(px[1]);
					acc[2] += u32::from(px[0]);
				}
				y_count += 1;
				y_off += row_step;
			}
		}
		if columns.downscaling {
			for (rgb, &(x_start, x_end)) in active.iter_mut().zip(&columns.spans) {
				let x0 = x_start / 4;
				let x1 = x_end / 4;
				let slice = &vert[x0..x1];
				let (mut r, mut g, mut b) = (0u32, 0u32, 0u32);
				for px in slice {
					r += px[0];
					g += px[1];
					b += px[2];
				}
				let count = y_count * slice.len() as u32;
				*rgb = [
					div_rounded(r, count),
					div_rounded(g, count),
					div_rounded(b, count),
				];
			}
		} else {
			for (rgb, tap) in active.iter_mut().zip(&columns.taps) {
				let px = vert[tap.near / 4];
				*rgb = [
					div_rounded(px[0], y_count),
					div_rounded(px[1], y_count),
					div_rounded(px[2], y_count),
				];
			}
		}
		return;
	}
	let Some(y) = rows.tap(row) else {
		out.fill([0; 3]);
		return;
	};
	let (left, rest) = out.split_at_mut(columns.start);
	let (active, right) = rest.split_at_mut(columns.end - columns.start);
	left.fill([0; 3]);
	right.fill([0; 3]);
	let near = &source[y.near..];
	if y.weight == 0 {
		for (rgb, x) in active.iter_mut().zip(&columns.taps) {
			if x.weight == 0 {
				*rgb = [
					u32::from(near[x.near + 2]),
					u32::from(near[x.near + 1]),
					u32::from(near[x.near]),
				];
			} else {
				let w1 = x.weight;
				let w0 = 256 - w1;
				*rgb = [
					(u32::from(near[x.near + 2]) * w0 + u32::from(near[x.far + 2]) * w1 + 128) >> 8,
					(u32::from(near[x.near + 1]) * w0 + u32::from(near[x.far + 1]) * w1 + 128) >> 8,
					(u32::from(near[x.near]) * w0 + u32::from(near[x.far]) * w1 + 128) >> 8,
				];
			}
		}
		return;
	}
	let far = &source[y.far..];
	let wy1 = y.weight;
	let wy0 = 256 - wy1;
	for (rgb, x) in active.iter_mut().zip(&columns.taps) {
		if x.weight == 0 {
			let n = x.near;
			*rgb = [
				((u32::from(near[n + 2]) << 8) * wy0 + (u32::from(far[n + 2]) << 8) * wy1 + 32_768)
					>> 16,
				((u32::from(near[n + 1]) << 8) * wy0 + (u32::from(far[n + 1]) << 8) * wy1 + 32_768)
					>> 16,
				((u32::from(near[n]) << 8) * wy0 + (u32::from(far[n]) << 8) * wy1 + 32_768) >> 16,
			];
		} else {
			let wx1 = x.weight;
			let wx0 = 256 - wx1;
			let (n, f) = (x.near, x.far);
			let r0 = u32::from(near[n + 2]) * wx0 + u32::from(near[f + 2]) * wx1;
			let r1 = u32::from(far[n + 2]) * wx0 + u32::from(far[f + 2]) * wx1;
			let g0 = u32::from(near[n + 1]) * wx0 + u32::from(near[f + 1]) * wx1;
			let g1 = u32::from(far[n + 1]) * wx0 + u32::from(far[f + 1]) * wx1;
			let b0 = u32::from(near[n]) * wx0 + u32::from(near[f]) * wx1;
			let b1 = u32::from(far[n]) * wx0 + u32::from(far[f]) * wx1;
			*rgb = [
				(r0 * wy0 + r1 * wy1 + 32_768) >> 16,
				(g0 * wy0 + g1 * wy1 + 32_768) >> 16,
				(b0 * wy0 + b1 * wy1 + 32_768) >> 16,
			];
		}
	}
}

#[inline(always)]
fn luma([r, g, b]: [u32; 3]) -> u8 {
	(((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8
}

#[inline(always)]
fn chroma([r, g, b]: [u32; 3]) -> (u8, u8) {
	let (r, g, b) = (r as i32, g as i32, b as i32);
	let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
	let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
	(u.clamp(0, 255) as u8, v.clamp(0, 255) as u8)
}

#[cfg(test)]
mod tests {
	use super::*;

	fn solid(width: u32, height: u32, stride: usize, bgra: [u8; 4]) -> RawFrame {
		let mut data = vec![0xee; stride * height as usize];
		for row in data.chunks_exact_mut(stride) {
			for pixel in row[..width as usize * 4].as_chunks_mut::<4>().0 {
				pixel.copy_from_slice(&bgra);
			}
		}
		RawFrame {
			width,
			height,
			stride,
			data,
		}
	}

	#[test]
	fn scales_letterboxes_and_matches_bt601_limited_range() {
		// Exactness of fixed-point reciprocal table across the full pixel-sum domain.
		for count in 1u32..=64 {
			for sum in 0..=count * 255 {
				assert_eq!(div_rounded(sum, count), (sum + count / 2) / count);
			}
		}

		// Padded 4:3 red source into 16:9: red picture with black pillars, both layouts.
		let frame = solid(64, 48, 64 * 4 + 12, [0, 0, 255, 255]);
		for chroma in [Chroma::Interleaved, Chroma::Planar] {
			let (width, height) = (128, 72);
			let mut out = vec![0; width * height * 3 / 2];
			bgra_to_yuv420(&frame, width, height, chroma, &mut out).unwrap();
			let (y, uv) = out.split_at(width * height);
			assert_eq!(y[36 * width + 64], 82);
			assert_eq!(y[36 * width], 16);
			let (u, v) = match chroma {
				Chroma::Interleaved => (uv[18 * width + 64], uv[18 * width + 65]),
				Chroma::Planar => (uv[18 * 64 + 32], uv[width * height / 4 + 18 * 64 + 32]),
			};
			assert_eq!((u, v), (90, 240));
			let black = match chroma {
				Chroma::Interleaved => (uv[18 * width], uv[18 * width + 1]),
				Chroma::Planar => (uv[18 * 64], uv[width * height / 4 + 18 * 64]),
			};
			assert_eq!(black, (128, 128));
		}
		// Identity size keeps a sharp one-pixel edge.
		let mut frame = solid(4, 2, 16, [0, 0, 0, 255]);
		frame.data[4..8].copy_from_slice(&[255, 255, 255, 255]);
		let mut out = vec![0; 12];
		bgra_to_yuv420(&frame, 4, 2, Chroma::Planar, &mut out).unwrap();
		assert_eq!(&out[..4], &[16, 235, 16, 16]);
		assert!(bgra_to_yuv420(&frame, 3, 2, Chroma::Planar, &mut out).is_err());
		assert!(bgra_to_yuv420(&frame, 4, 2, Chroma::Planar, &mut out[..11]).is_err());

		// Persistent pooled Converter matches single-band output across both layouts and scales,
		// and releases its Arc<RawFrame> references before returning so frames can be recycled.
		let mut converter = Converter::default();
		for (src_w, src_h, dst_w, dst_h) in [(333, 250, 320, 180), (320, 180, 320, 180)] {
			let mut frame = solid(src_w, src_h, src_w as usize * 4, [0; 4]);
			for (index, byte) in frame.data.iter_mut().enumerate() {
				*byte = (index * 31 % 251) as u8;
			}
			let frame = Arc::new(frame);
			for chroma in [Chroma::Interleaved, Chroma::Planar] {
				let mut pooled = vec![0; dst_w * dst_h * 3 / 2];
				converter
					.convert(&frame, dst_w, dst_h, chroma, &mut pooled)
					.unwrap();
				assert_eq!(Arc::strong_count(&frame), 1);
				let mut single = vec![0; dst_w * dst_h * 3 / 2];
				bgra_to_yuv420(&frame, dst_w, dst_h, chroma, &mut single).unwrap();
				assert!(pooled == single);
			}
		}

		// 2x downscale of an alternating black/white checkerboard averages to mid-grey instead
		// of aliasing to solid black or solid white.
		{
			let mut checker = solid(8, 8, 32, [0, 0, 0, 255]);
			for y in 0..8 {
				for x in 0..8 {
					if (x + y) % 2 == 1 {
						let o = y * 32 + x * 4;
						checker.data[o..o + 4].copy_from_slice(&[255, 255, 255, 255]);
					}
				}
			}
			let mut out = vec![0; 4 * 4 * 3 / 2];
			bgra_to_yuv420(&checker, 4, 4, Chroma::Interleaved, &mut out).unwrap();
			assert!(
				out[..16].iter().all(|&y| (120..=132).contains(&y)),
				"expected area-averaged mid-grey luma, got {:?}",
				&out[..16]
			);
		}
	}
}
