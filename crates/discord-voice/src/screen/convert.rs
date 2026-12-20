//! One-pass letterboxed BGRA scaling and BT.601 limited-range 4:2:0 conversion.
//!
//! Screen sources rarely match the stream preset (a 1440p monitor streamed at 1080p), so
//! scaling, color conversion and chroma packing happen together in integer arithmetic,
//! split into disjoint row bands across a persistent worker pool, and written directly into the
//! encoder's output buffer with zero per-frame heap allocations and zero intermediate copies.
//! Coefficients match openh264's converter, so both encoders look the same.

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
/// Vertical accumulators use SoA (`vert_r`, `vert_g`, `vert_b`) for tight L1 layout and clean
/// auto-vectorization during separable box downscaling (e.g., 1440p -> 1080p).
#[derive(Default)]
struct RowScratch {
	top: Vec<[u32; 3]>,
	bottom: Vec<[u32; 3]>,
	vert_r: Vec<u32>,
	vert_g: Vec<u32>,
	vert_b: Vec<u32>,
}

impl RowScratch {
	fn prepare(&mut self, width: usize) {
		if self.top.len() != width {
			self.top.resize(width, [0; 3]);
			self.bottom.resize(width, [0; 3]);
		}
	}

	fn prepare_vert(&mut self, source_width: usize) {
		if self.vert_r.len() != source_width {
			self.vert_r.resize(source_width, 0);
			self.vert_g.resize(source_width, 0);
			self.vert_b.resize(source_width, 0);
		}
	}
}

#[derive(Clone, Copy)]
struct BandSlice {
	first: usize,
	count: usize,
}

/// In-place synchronous job descriptor shared with persistent worker threads strictly for the
/// duration of `BandPool::dispatch_and_join` (guaranteed by a panic-safe `JoinGuard` barrier).
#[derive(Clone, Copy)]
struct RawJob {
	src_ptr: *const u8,
	src_len: usize,
	source_width: usize,
	source_height: usize,
	stride: usize,
	columns_ptr: *const Axis,
	rows_ptr: *const Axis,
	dst_ptr: *mut u8,
	dst_len: usize,
	width: usize,
	height: usize,
	chroma: Chroma,
	slices_ptr: *const BandSlice,
	slices_len: usize,
}

// SAFETY: `RawJob` pointers refer to caller-owned `frame.data`, `Converter::cached_axes`,
// `Converter::cached_slices`, and `output`, all of which stay pinned and live until `JoinGuard`
// observes `state.remaining == 0` before `dispatch_and_join` returns or unwinds. Every worker
// band writes strictly disjoint byte ranges of `output`.
#[allow(unsafe_code)]
unsafe impl Send for RawJob {}

struct PoolState {
	generation: u64,
	shutdown: bool,
	job: Option<RawJob>,
	remaining: usize,
}

/// Ensures `dispatch_and_join` ALWAYS waits for all active workers to finish touching borrowed
/// input/output memory even if Band 0 panics on the calling thread.
struct JoinGuard<'a> {
	shared: &'a (Mutex<PoolState>, Condvar, Condvar),
}

impl Drop for JoinGuard<'_> {
	fn drop(&mut self) {
		let (lock, _, work_done) = self.shared;
		let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
		while state.remaining > 0 {
			state = work_done
				.wait(state)
				.unwrap_or_else(PoisonError::into_inner);
		}
		state.job = None;
	}
}

/// Ensures a worker always decrements `remaining` and signals `work_done` even on unwind.
struct WorkerDoneGuard<'a> {
	shared: &'a (Mutex<PoolState>, Condvar, Condvar),
}

impl Drop for WorkerDoneGuard<'_> {
	fn drop(&mut self) {
		let (lock, _, work_done) = self.shared;
		let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
		state.remaining = state.remaining.saturating_sub(1);
		if state.remaining == 0 {
			work_done.notify_one();
		}
	}
}

/// Carves strictly disjoint `(luma, chroma)` destination slices for row band
/// `[first .. first + count)` out of `dst_ptr` without creating an aliasing slice over the full
/// output buffer.
///
/// # Safety
/// - `dst_ptr` must be valid for writes across `dst_len == width * height * 3 / 2` bytes for `'a`.
/// - `width` and `height` must be non-zero even integers.
/// - `first` and `count` must be even with `first + count <= height`.
/// - No two concurrent callers may pass overlapping `[first .. first + count)` row ranges for the
///   same `dst_ptr`.
#[allow(unsafe_code)]
unsafe fn band_output_from_raw<'a>(
	dst_ptr: *mut u8,
	dst_len: usize,
	width: usize,
	height: usize,
	first: usize,
	count: usize,
	chroma: Chroma,
) -> (&'a mut [u8], Out<'a>) {
	let y_plane_len = width * height;
	debug_assert_eq!(dst_len, y_plane_len * 3 / 2);
	debug_assert!(first.is_multiple_of(2) && count.is_multiple_of(2) && first + count <= height);
	let luma_offset = first * width;
	let luma_len = count * width;
	// SAFETY: Disjoint byte sub-range strictly within `[0 .. y_plane_len) <= dst_len`.
	let luma = unsafe { std::slice::from_raw_parts_mut(dst_ptr.add(luma_offset), luma_len) };
	let out_chroma = match chroma {
		Chroma::Interleaved => {
			let uv_offset = y_plane_len + (first / 2) * width;
			let uv_len = (count / 2) * width;
			// SAFETY: Disjoint byte sub-range strictly within `[y_plane_len .. dst_len)`.
			let uv = unsafe { std::slice::from_raw_parts_mut(dst_ptr.add(uv_offset), uv_len) };
			Out::Interleaved(uv)
		}
		Chroma::Planar => {
			let plane_len = y_plane_len / 4;
			let half_width = width / 2;
			let c_offset = (first / 2) * half_width;
			let c_len = (count / 2) * half_width;
			let u_offset = y_plane_len + c_offset;
			let v_offset = y_plane_len + plane_len + c_offset;
			// SAFETY: Disjoint U and V byte sub-ranges strictly within `[y_plane_len .. dst_len)`.
			let u = unsafe { std::slice::from_raw_parts_mut(dst_ptr.add(u_offset), c_len) };
			let v = unsafe { std::slice::from_raw_parts_mut(dst_ptr.add(v_offset), c_len) };
			Out::Planar(u, v)
		}
	};
	(luma, out_chroma)
}

/// Persistent worker pool that avoids per-frame OS thread creation/teardown and writes each
/// worker's disjoint row band directly into the caller's output buffer (zero intermediate copy).
struct BandPool {
	shared: Arc<(Mutex<PoolState>, Condvar, Condvar)>,
	workers: usize,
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
		let mut threads = Vec::with_capacity(workers);
		for index in 0..workers {
			let shared = shared.clone();
			let handle = std::thread::Builder::new()
				.name(format!("screen-conv-{index}"))
				.spawn(move || worker_loop(index, shared));
			if let Ok(handle) = handle {
				threads.push(handle);
			} else {
				break;
			}
		}
		let workers = threads.len();
		Self {
			shared,
			workers,
			threads,
		}
	}

	fn worker_count(&self) -> usize {
		self.workers
	}

	/// Dispatches Bands 1..N to persistent worker threads while running Band 0 on the calling
	/// thread, writing every band directly into disjoint slices of `output`.
	///
	/// # Safety
	/// `job` must contain valid pointers to immutable inputs (`src_ptr`, optional `columns_ptr` /
	/// `rows_ptr`, `slices_ptr`) and exclusive writable `dst_ptr` of length `width * height * 3 / 2`,
	/// with `slices` partitioning `[first_count .. height)` into non-overlapping even row bands.
	#[allow(unsafe_code)]
	unsafe fn dispatch_and_join(&self, job: RawJob, first_count: usize, scratch: &mut RowScratch) {
		let active = job.slices_len.min(self.workers);
		if active == 0 {
			// SAFETY: Single-band execution covers the entire `[0 .. job.height)` output.
			let (luma, chroma) = unsafe {
				band_output_from_raw(
					job.dst_ptr,
					job.dst_len,
					job.width,
					job.height,
					0,
					job.height,
					job.chroma,
				)
			};
			// SAFETY: `job.src_ptr` and optional axis pointers are live for this call.
			let source = unsafe { std::slice::from_raw_parts(job.src_ptr, job.src_len) };
			let axes = if job.columns_ptr.is_null() {
				None
			} else {
				// SAFETY: Both axis pointers are valid immutable references for this call.
				Some(unsafe { (&*job.columns_ptr, &*job.rows_ptr) })
			};
			run_band(
				source,
				job.source_width,
				job.source_height,
				job.stride,
				axes,
				job.width,
				0,
				luma,
				chroma,
				scratch,
			);
			return;
		}
		let (lock, work_ready, _) = &*self.shared;
		{
			let mut state = lock.lock().unwrap_or_else(PoisonError::into_inner);
			state.job = Some(job);
			state.remaining = active;
			state.generation = state.generation.wrapping_add(1);
			work_ready.notify_all();
		}
		// Panic-safe barrier: guarantees all workers finish before `job` borrows expire.
		let _join = JoinGuard {
			shared: &self.shared,
		};
		// Band 0 runs directly into `[0 .. first_count)` on the calling thread while workers
		// concurrently fill disjoint bands `[first_count .. job.height)`.
		// SAFETY: `[0 .. first_count)` is strictly disjoint from all bands in `slices`.
		let (luma0, chroma0) = unsafe {
			band_output_from_raw(
				job.dst_ptr,
				job.dst_len,
				job.width,
				job.height,
				0,
				first_count,
				job.chroma,
			)
		};
		// SAFETY: `job.src_ptr` and optional axis pointers are live until `_join` drops.
		let source = unsafe { std::slice::from_raw_parts(job.src_ptr, job.src_len) };
		let axes = if job.columns_ptr.is_null() {
			None
		} else {
			// SAFETY: Both axis pointers are valid immutable references until `_join` drops.
			Some(unsafe { (&*job.columns_ptr, &*job.rows_ptr) })
		};
		run_band(
			source,
			job.source_width,
			job.source_height,
			job.stride,
			axes,
			job.width,
			0,
			luma0,
			chroma0,
			scratch,
		);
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

fn worker_loop(index: usize, shared: Arc<(Mutex<PoolState>, Condvar, Condvar)>) {
	let (lock, work_ready, _) = &*shared;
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
			state.job
		};
		let Some(job) = job else {
			continue;
		};
		if index >= job.slices_len {
			continue;
		}
		let _done = WorkerDoneGuard { shared: &shared };
		// SAFETY: `JoinGuard` on the caller thread blocks until `_done` drops, keeping `slices`,
		// `source`, optional `axes`, and disjoint output band `[slice.first .. slice.first + slice.count)`
		// strictly valid and non-overlapping for the duration of this band.
		#[allow(unsafe_code)]
		let (slice, source, axes, luma, band_chroma) = unsafe {
			let slices = std::slice::from_raw_parts(job.slices_ptr, job.slices_len);
			let slice = slices[index];
			let source = std::slice::from_raw_parts(job.src_ptr, job.src_len);
			let axes = if job.columns_ptr.is_null() {
				None
			} else {
				Some((&*job.columns_ptr, &*job.rows_ptr))
			};
			let (luma, band_chroma) = band_output_from_raw(
				job.dst_ptr,
				job.dst_len,
				job.width,
				job.height,
				slice.first,
				slice.count,
				job.chroma,
			);
			(slice, source, axes, luma, band_chroma)
		};
		run_band(
			source,
			job.source_width,
			job.source_height,
			job.stride,
			axes,
			job.width,
			slice.first,
			luma,
			band_chroma,
			&mut scratch,
		);
	}
}

/// Reusable BGRA-to-YUV420 converter holding cached scaling axes, cached band slices, scratch
/// buffers, and a persistent worker pool so steady-state streaming performs zero thread spawns,
/// zero heap allocations, and zero extra output copies per frame.
#[derive(Default)]
pub(crate) struct Converter {
	cached_key: Option<(usize, usize, usize, usize, usize)>,
	cached_axes: Option<(Arc<Axis>, Arc<Axis>)>,
	cached_slice_key: Option<(usize, usize, Chroma, usize)>,
	cached_first_count: usize,
	cached_slices: Vec<BandSlice>,
	scratch: RowScratch,
	pool: Option<BandPool>,
}

impl Converter {
	fn prepare_axes(
		&mut self,
		source_width: usize,
		source_height: usize,
		stride: usize,
		width: usize,
		height: usize,
	) -> bool {
		if (source_width == width && source_height == height)
			|| (source_width == width * 2 && source_height == height * 2)
		{
			return false;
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
		true
	}

	fn prepare_slices(&mut self, width: usize, height: usize, chroma: Chroma, total_bands: usize) {
		let key = (width, height, chroma, total_bands);
		if self.cached_slice_key == Some(key) {
			return;
		}
		// Even row counts keep every chroma row inside one band.
		let band_rows = height.div_ceil(total_bands).next_multiple_of(2);
		let first_count = band_rows.min(height);
		self.cached_slices.clear();
		let mut row = first_count;
		while row < height {
			let count = band_rows.min(height - row);
			self.cached_slices.push(BandSlice { first: row, count });
			row += count;
		}
		self.cached_first_count = first_count;
		self.cached_slice_key = Some(key);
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
		if width == 0
			|| height == 0
			|| !width.is_multiple_of(2)
			|| !height.is_multiple_of(2)
			|| output.len() != width * height * 3 / 2
		{
			return Err("Invalid screen encoder picture size");
		}
		let (source_width, source_height) = (frame.width as usize, frame.height as usize);
		let use_axes = self.prepare_axes(source_width, source_height, frame.stride, width, height);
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
			let axes_ref = if use_axes {
				self.cached_axes.as_ref().map(|(c, r)| (&**c, &**r))
			} else {
				None
			};
			run_band(
				&frame.data,
				source_width,
				source_height,
				frame.stride,
				axes_ref,
				width,
				0,
				luma,
				band_chroma,
				&mut self.scratch,
			);
			return Ok(());
		}
		let worker_count = self
			.pool
			.get_or_insert_with(|| BandPool::new(bands - 1))
			.worker_count();
		let total_bands = (worker_count + 1).min(bands);
		self.prepare_slices(width, height, chroma, total_bands);
		if self.cached_slices.is_empty() {
			let (luma, chroma_planes) = output.split_at_mut(width * height);
			let band_chroma = match chroma {
				Chroma::Interleaved => Out::Interleaved(chroma_planes),
				Chroma::Planar => {
					let (u, v) = chroma_planes.split_at_mut(width * height / 4);
					Out::Planar(u, v)
				}
			};
			let axes_ref = if use_axes {
				self.cached_axes.as_ref().map(|(c, r)| (&**c, &**r))
			} else {
				None
			};
			run_band(
				&frame.data,
				source_width,
				source_height,
				frame.stride,
				axes_ref,
				width,
				0,
				luma,
				band_chroma,
				&mut self.scratch,
			);
			return Ok(());
		}
		let (columns_ptr, rows_ptr) = if use_axes {
			let (c, r) = self.cached_axes.as_ref().expect("prepared scaling axes");
			(&**c as *const Axis, &**r as *const Axis)
		} else {
			(std::ptr::null(), std::ptr::null())
		};
		let job = RawJob {
			src_ptr: frame.data.as_ptr(),
			src_len: frame.data.len(),
			source_width,
			source_height,
			stride: frame.stride,
			columns_ptr,
			rows_ptr,
			dst_ptr: output.as_mut_ptr(),
			dst_len: output.len(),
			width,
			height,
			chroma,
			slices_ptr: self.cached_slices.as_ptr(),
			slices_len: self.cached_slices.len(),
		};
		let pool = self.pool.as_ref().expect("initialized converter pool");
		// SAFETY: `frame.data`, `self.cached_axes`, `self.cached_slices`, and `output` remain
		// live and unaliased for the entire synchronous `dispatch_and_join` call; `cached_slices`
		// strictly partitions `[cached_first_count .. height)` into non-overlapping even row bands.
		#[allow(unsafe_code)]
		unsafe {
			pool.dispatch_and_join(job, self.cached_first_count, &mut self.scratch);
		}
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
	if width == 0
		|| height == 0
		|| !width.is_multiple_of(2)
		|| !height.is_multiple_of(2)
		|| output.len() != width * height * 3 / 2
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

/// Processes one 2x2 BGRA block into 4 luma samples and 1 (u, v) chroma pair.
#[inline(always)]
fn fast_block_2x2(p0: &[u8; 8], p1: &[u8; 8]) -> ([u8; 2], [u8; 2], (u8, u8)) {
	let (r00, g00, b00) = (u32::from(p0[2]), u32::from(p0[1]), u32::from(p0[0]));
	let (r01, g01, b01) = (u32::from(p0[6]), u32::from(p0[5]), u32::from(p0[4]));
	let (r10, g10, b10) = (u32::from(p1[2]), u32::from(p1[1]), u32::from(p1[0]));
	let (r11, g11, b11) = (u32::from(p1[6]), u32::from(p1[5]), u32::from(p1[4]));
	let l0 = [luma([r00, g00, b00]), luma([r01, g01, b01])];
	let l1 = [luma([r10, g10, b10]), luma([r11, g11, b11])];
	let uv = chroma([
		(r00 + r01 + r10 + r11 + 2) >> 2,
		(g00 + g01 + g10 + g11 + 2) >> 2,
		(b00 + b01 + b10 + b11 + 2) >> 2,
	]);
	(l0, l1, uv)
}

/// Zero-allocation 1:1 native-size BGRA -> NV12/I420 fast-path, unrolled 4x2 pixels per iteration.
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
					let (r0_4, r0_rem) = row0.as_chunks::<16>();
					let (r1_4, r1_rem) = row1.as_chunks::<16>();
					let (l0_4, l0_rem) = luma0.as_chunks_mut::<4>();
					let (l1_4, l1_rem) = luma1.as_chunks_mut::<4>();
					let (uv_4, uv_rem) = uv_row.as_chunks_mut::<4>();
					for ((((p0, p1), l0), l1), uv_px) in
						r0_4.iter().zip(r1_4).zip(l0_4).zip(l1_4).zip(uv_4)
					{
						let (p0a, p0b) = p0.as_chunks::<8>().0.split_at(1);
						let (p1a, p1b) = p1.as_chunks::<8>().0.split_at(1);
						let (y0a, y1a, (ua, va)) = fast_block_2x2(&p0a[0], &p1a[0]);
						let (y0b, y1b, (ub, vb)) = fast_block_2x2(&p0b[0], &p1b[0]);
						*l0 = [y0a[0], y0a[1], y0b[0], y0b[1]];
						*l1 = [y1a[0], y1a[1], y1b[0], y1b[1]];
						*uv_px = [ua, va, ub, vb];
					}
					for ((((p0, p1), l0), l1), uv_px) in r0_rem
						.as_chunks::<8>()
						.0
						.iter()
						.zip(r1_rem.as_chunks::<8>().0)
						.zip(l0_rem.as_chunks_mut::<2>().0)
						.zip(l1_rem.as_chunks_mut::<2>().0)
						.zip(uv_rem.as_chunks_mut::<2>().0)
					{
						let (y0, y1, (u, v)) = fast_block_2x2(p0, p1);
						*l0 = y0;
						*l1 = y1;
						*uv_px = [u, v];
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
					let (r0_4, r0_rem) = row0.as_chunks::<16>();
					let (r1_4, r1_rem) = row1.as_chunks::<16>();
					let (l0_4, l0_rem) = luma0.as_chunks_mut::<4>();
					let (l1_4, l1_rem) = luma1.as_chunks_mut::<4>();
					let (u_2, u_rem) = u_row.as_chunks_mut::<2>();
					let (v_2, v_rem) = v_row.as_chunks_mut::<2>();
					for (((((p0, p1), l0), l1), u_out), v_out) in
						r0_4.iter().zip(r1_4).zip(l0_4).zip(l1_4).zip(u_2).zip(v_2)
					{
						let (p0a, p0b) = p0.as_chunks::<8>().0.split_at(1);
						let (p1a, p1b) = p1.as_chunks::<8>().0.split_at(1);
						let (y0a, y1a, (ua, va)) = fast_block_2x2(&p0a[0], &p1a[0]);
						let (y0b, y1b, (ub, vb)) = fast_block_2x2(&p0b[0], &p1b[0]);
						*l0 = [y0a[0], y0a[1], y0b[0], y0b[1]];
						*l1 = [y1a[0], y1a[1], y1b[0], y1b[1]];
						*u_out = [ua, ub];
						*v_out = [va, vb];
					}
					for (((((p0, p1), l0), l1), u_out), v_out) in r0_rem
						.as_chunks::<8>()
						.0
						.iter()
						.zip(r1_rem.as_chunks::<8>().0)
						.zip(l0_rem.as_chunks_mut::<2>().0)
						.zip(l1_rem.as_chunks_mut::<2>().0)
						.zip(u_rem.iter_mut())
						.zip(v_rem.iter_mut())
					{
						let (y0, y1, (u, v)) = fast_block_2x2(p0, p1);
						*l0 = y0;
						*l1 = y1;
						*u_out = u;
						*v_out = v;
					}
				}
			}
		}
	}
}

/// Exact 2x downscale BGRA -> NV12/I420 fast-path (4K->1080p, 1440p->720p): averages 2x2
/// source blocks directly into 1:1 luma/chroma without intermediate row buffers or divisions,
/// unrolled 4x2 output pixels per iteration.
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

	#[inline(always)]
	fn block_2x2(
		s0: &[u8; 16],
		s1: &[u8; 16],
		s2: &[u8; 16],
		s3: &[u8; 16],
	) -> ([u8; 2], [u8; 2], (u8, u8)) {
		let (s0a, s0b) = s0.as_chunks::<8>().0.split_at(1);
		let (s1a, s1b) = s1.as_chunks::<8>().0.split_at(1);
		let (s2a, s2b) = s2.as_chunks::<8>().0.split_at(1);
		let (s3a, s3b) = s3.as_chunks::<8>().0.split_at(1);
		let rgb00 = Self::avg2x2(&s0a[0], &s1a[0]);
		let rgb01 = Self::avg2x2(&s0b[0], &s1b[0]);
		let rgb10 = Self::avg2x2(&s2a[0], &s3a[0]);
		let rgb11 = Self::avg2x2(&s2b[0], &s3b[0]);
		let l0 = [luma(rgb00), luma(rgb01)];
		let l1 = [luma(rgb10), luma(rgb11)];
		let uv = chroma([
			(rgb00[0] + rgb01[0] + rgb10[0] + rgb11[0] + 2) >> 2,
			(rgb00[1] + rgb01[1] + rgb10[1] + rgb11[1] + 2) >> 2,
			(rgb00[2] + rgb01[2] + rgb10[2] + rgb11[2] + 2) >> 2,
		]);
		(l0, l1, uv)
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
					let (r0_4, r0_rem) = r0.as_chunks::<32>();
					let (r1_4, r1_rem) = r1.as_chunks::<32>();
					let (r2_4, r2_rem) = r2.as_chunks::<32>();
					let (r3_4, r3_rem) = r3.as_chunks::<32>();
					let (l0_4, l0_rem) = luma0.as_chunks_mut::<4>();
					let (l1_4, l1_rem) = luma1.as_chunks_mut::<4>();
					let (uv_4, uv_rem) = uv_row.as_chunks_mut::<4>();
					for ((((((s0, s1), s2), s3), l0), l1), uv_px) in r0_4
						.iter()
						.zip(r1_4)
						.zip(r2_4)
						.zip(r3_4)
						.zip(l0_4)
						.zip(l1_4)
						.zip(uv_4)
					{
						let (s0a, s0b) = s0.as_chunks::<16>().0.split_at(1);
						let (s1a, s1b) = s1.as_chunks::<16>().0.split_at(1);
						let (s2a, s2b) = s2.as_chunks::<16>().0.split_at(1);
						let (s3a, s3b) = s3.as_chunks::<16>().0.split_at(1);
						let (y0a, y1a, (ua, va)) =
							Self::block_2x2(&s0a[0], &s1a[0], &s2a[0], &s3a[0]);
						let (y0b, y1b, (ub, vb)) =
							Self::block_2x2(&s0b[0], &s1b[0], &s2b[0], &s3b[0]);
						*l0 = [y0a[0], y0a[1], y0b[0], y0b[1]];
						*l1 = [y1a[0], y1a[1], y1b[0], y1b[1]];
						*uv_px = [ua, va, ub, vb];
					}
					for ((((((s0, s1), s2), s3), l0), l1), uv_px) in r0_rem
						.as_chunks::<16>()
						.0
						.iter()
						.zip(r1_rem.as_chunks::<16>().0)
						.zip(r2_rem.as_chunks::<16>().0)
						.zip(r3_rem.as_chunks::<16>().0)
						.zip(l0_rem.as_chunks_mut::<2>().0)
						.zip(l1_rem.as_chunks_mut::<2>().0)
						.zip(uv_rem.as_chunks_mut::<2>().0)
					{
						let (y0, y1, (u, v)) = Self::block_2x2(s0, s1, s2, s3);
						*l0 = y0;
						*l1 = y1;
						*uv_px = [u, v];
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
					let (r0_4, r0_rem) = r0.as_chunks::<32>();
					let (r1_4, r1_rem) = r1.as_chunks::<32>();
					let (r2_4, r2_rem) = r2.as_chunks::<32>();
					let (r3_4, r3_rem) = r3.as_chunks::<32>();
					let (l0_4, l0_rem) = luma0.as_chunks_mut::<4>();
					let (l1_4, l1_rem) = luma1.as_chunks_mut::<4>();
					let (u_2, u_rem) = u_row.as_chunks_mut::<2>();
					let (v_2, v_rem) = v_row.as_chunks_mut::<2>();
					for (((((((s0, s1), s2), s3), l0), l1), u_out), v_out) in r0_4
						.iter()
						.zip(r1_4)
						.zip(r2_4)
						.zip(r3_4)
						.zip(l0_4)
						.zip(l1_4)
						.zip(u_2)
						.zip(v_2)
					{
						let (s0a, s0b) = s0.as_chunks::<16>().0.split_at(1);
						let (s1a, s1b) = s1.as_chunks::<16>().0.split_at(1);
						let (s2a, s2b) = s2.as_chunks::<16>().0.split_at(1);
						let (s3a, s3b) = s3.as_chunks::<16>().0.split_at(1);
						let (y0a, y1a, (ua, va)) =
							Self::block_2x2(&s0a[0], &s1a[0], &s2a[0], &s3a[0]);
						let (y0b, y1b, (ub, vb)) =
							Self::block_2x2(&s0b[0], &s1b[0], &s2b[0], &s3b[0]);
						*l0 = [y0a[0], y0a[1], y0b[0], y0b[1]];
						*l1 = [y1a[0], y1a[1], y1b[0], y1b[1]];
						*u_out = [ua, ub];
						*v_out = [va, vb];
					}
					for (((((((s0, s1), s2), s3), l0), l1), u_out), v_out) in r0_rem
						.as_chunks::<16>()
						.0
						.iter()
						.zip(r1_rem.as_chunks::<16>().0)
						.zip(r2_rem.as_chunks::<16>().0)
						.zip(r3_rem.as_chunks::<16>().0)
						.zip(l0_rem.as_chunks_mut::<2>().0)
						.zip(l1_rem.as_chunks_mut::<2>().0)
						.zip(u_rem.iter_mut())
						.zip(v_rem.iter_mut())
					{
						let (y0, y1, (u, v)) = Self::block_2x2(s0, s1, s2, s3);
						*l0 = y0;
						*l1 = y1;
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
		let RowScratch {
			top,
			bottom,
			vert_r,
			vert_g,
			vert_b,
		} = scratch;
		let vr = &mut vert_r[..self.source_width];
		let vg = &mut vert_g[..self.source_width];
		let vb = &mut vert_b[..self.source_width];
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
						vr,
						vg,
						vb,
					);
					sample_row(
						self.source,
						self.source_width,
						self.stride,
						self.columns,
						self.rows,
						row + 1,
						bottom,
						vr,
						vg,
						vb,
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
						vr,
						vg,
						vb,
					);
					sample_row(
						self.source,
						self.source_width,
						self.stride,
						self.columns,
						self.rows,
						row + 1,
						bottom,
						vr,
						vg,
						vb,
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
	vert_r: &mut [u32],
	vert_g: &mut [u32],
	vert_b: &mut [u32],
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
		// Separable pass: accumulate source rows linearly into L1-resident SoA channels so each
		// source pixel is read sequentially and horizontal sums auto-vectorize cleanly.
		let mut y_count = 0u32;
		let mut y_off = y_start;
		if y_off < y_end {
			let line = &source[y_off..y_off + src_row_bytes];
			for (((ar, ag), ab), px) in vert_r
				.iter_mut()
				.zip(vert_g.iter_mut())
				.zip(vert_b.iter_mut())
				.zip(line.as_chunks::<4>().0)
			{
				*ar = u32::from(px[2]);
				*ag = u32::from(px[1]);
				*ab = u32::from(px[0]);
			}
			y_count = 1;
			y_off += row_step;
			while y_off < y_end {
				let line = &source[y_off..y_off + src_row_bytes];
				for (((ar, ag), ab), px) in vert_r
					.iter_mut()
					.zip(vert_g.iter_mut())
					.zip(vert_b.iter_mut())
					.zip(line.as_chunks::<4>().0)
				{
					*ar += u32::from(px[2]);
					*ag += u32::from(px[1]);
					*ab += u32::from(px[0]);
				}
				y_count += 1;
				y_off += row_step;
			}
		}
		if columns.downscaling {
			for (rgb, &(x_start, x_end)) in active.iter_mut().zip(&columns.spans) {
				let x0 = x_start / 4;
				let x1 = x_end / 4;
				let r: u32 = vert_r[x0..x1].iter().sum();
				let g: u32 = vert_g[x0..x1].iter().sum();
				let b: u32 = vert_b[x0..x1].iter().sum();
				let count = y_count * (x1 - x0) as u32;
				*rgb = [
					div_rounded(r, count),
					div_rounded(g, count),
					div_rounded(b, count),
				];
			}
		} else {
			for (rgb, tap) in active.iter_mut().zip(&columns.taps) {
				let idx = tap.near / 4;
				*rgb = [
					div_rounded(vert_r[idx], y_count),
					div_rounded(vert_g[idx], y_count),
					div_rounded(vert_b[idx], y_count),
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
	// Exact mathematical domain for r, g, b in 0..=255 is [16, 240], so no clamping is needed.
	let (r, g, b) = (r as i32, g as i32, b as i32);
	let u = ((-38 * r - 74 * g + 112 * b + 128) >> 8) + 128;
	let v = ((112 * r - 94 * g - 18 * b + 128) >> 8) + 128;
	(u as u8, v as u8)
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

	#[test]
	fn pooled_zero_copy_converter_exact_parity_across_unrolled_and_tail_widths() {
		// Verify unclamped chroma domain stays strictly within [16, 240] at all 8 RGB corners.
		for r in [0u32, 255] {
			for g in [0u32, 255] {
				for b in [0u32, 255] {
					let (u, v) = chroma([r, g, b]);
					assert!((16..=240).contains(&u));
					assert!((16..=240).contains(&v));
				}
			}
		}

		let mut converter = Converter::default();
		// Exercise 1:1 (4-aligned and 2-mod-4 tail), 2x HalfBand (4-aligned and 2-mod-4 tail),
		// general box downscale (SoA vert), and bilinear upscale across both chroma layouts.
		let cases = [
			(320u32, 260u32, 320usize, 260usize, 320 * 4 + 16),
			(322, 260, 322, 260, 322 * 4),
			(640, 520, 320, 260, 640 * 4),
			(644, 520, 322, 260, 644 * 4 + 8),
			(400, 300, 320, 260, 400 * 4 + 4),
			(160, 120, 320, 260, 160 * 4),
		];
		for (src_w, src_h, dst_w, dst_h, stride) in cases {
			let mut frame = solid(src_w, src_h, stride, [0; 4]);
			for (i, byte) in frame.data.iter_mut().enumerate() {
				*byte = ((i * 53 + 17) % 256) as u8;
			}
			let frame = Arc::new(frame);
			for layout in [Chroma::Interleaved, Chroma::Planar] {
				let mut pooled = vec![0xaa; dst_w * dst_h * 3 / 2];
				let mut single = vec![0x55; dst_w * dst_h * 3 / 2];
				converter
					.convert(&frame, dst_w, dst_h, layout, &mut pooled)
					.unwrap();
				assert_eq!(Arc::strong_count(&frame), 1);
				bgra_to_yuv420(&frame, dst_w, dst_h, layout, &mut single).unwrap();
				assert_eq!(
					pooled, single,
					"mismatch for {src_w}x{src_h} -> {dst_w}x{dst_h}"
				);
			}
		}
	}
}
