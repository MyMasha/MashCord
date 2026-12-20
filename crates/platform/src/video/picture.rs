//! Decoded pictures in the decoder's own layout. Backends hand over planar YUV whenever the
//! native decoder produces it, so the renderer can convert colour on the GPU; [`Picture::to_rgba`]
//! is the CPU fallback for posters, tests and renderers without a GPU converter. Both paths
//! use [`Color::coefficients`], so they agree on every pixel up to rounding.
use std::sync::{Arc, Mutex};

/// Row byte alignment matching wgpu's `COPY_BYTES_PER_ROW_ALIGNMENT` so strided NV12 surfaces
/// upload directly without stripping and re-padding every row.
pub const GPU_ROW_ALIGNMENT: usize = 256;

/// Default maximum number of buffers retained in a [`BufferPool`].
pub const DEFAULT_POOL_MAX_BUFFERS: usize = 6;
/// Default maximum cumulative byte capacity retained in a [`BufferPool`] (48 MiB).
pub const DEFAULT_POOL_MAX_BYTES: usize = 48 * 1024 * 1024;
/// Default maximum capacity of any single buffer accepted into a [`BufferPool`] (16 MiB).
pub const DEFAULT_POOL_MAX_BUFFER_BYTES: usize = 16 * 1024 * 1024;

/// Rounds `row_bytes` up to [`GPU_ROW_ALIGNMENT`], or returns `None` on overflow.
pub const fn align_gpu_stride(row_bytes: usize) -> Option<usize> {
	row_bytes.checked_next_multiple_of(GPU_ROW_ALIGNMENT)
}

#[derive(Debug)]
struct PoolInner {
	buffers: Vec<Vec<u8>>,
	total_bytes: usize,
	max_buffers: usize,
	max_bytes: usize,
	max_buffer_bytes: usize,
}

/// Thread-safe, strictly bounded pool of reusable frame byte buffers.
///
/// Bounded simultaneously by buffer count, total retained byte capacity, and per-buffer capacity
/// so multi-megabyte video allocations are reused across frames without unbounded memory growth.
#[derive(Clone, Debug)]
pub struct BufferPool {
	inner: Arc<Mutex<PoolInner>>,
}

impl Default for BufferPool {
	fn default() -> Self {
		Self::with_buffer_cap(
			DEFAULT_POOL_MAX_BUFFERS,
			DEFAULT_POOL_MAX_BYTES,
			DEFAULT_POOL_MAX_BUFFER_BYTES,
		)
	}
}

impl BufferPool {
	/// Creates a pool bounded by `max_buffers` items and `max_bytes` total retained capacity.
	pub fn new(max_buffers: usize, max_bytes: usize) -> Self {
		Self::with_buffer_cap(max_buffers, max_bytes, max_bytes)
	}

	/// Creates a pool with an explicit single-buffer capacity ceiling in addition to item and
	/// total byte caps.
	pub fn with_buffer_cap(max_buffers: usize, max_bytes: usize, max_buffer_bytes: usize) -> Self {
		Self {
			inner: Arc::new(Mutex::new(PoolInner {
				buffers: Vec::new(),
				total_bytes: 0,
				max_buffers,
				max_bytes,
				max_buffer_bytes: max_buffer_bytes.min(max_bytes),
			})),
		}
	}

	/// Takes an empty buffer with at least `min_len` bytes of capacity, allocating outside the
	/// pool lock when no suitably sized recycled buffer is available.
	pub fn take(&self, min_len: usize) -> Vec<u8> {
		let reused = {
			let mut inner = self
				.inner
				.lock()
				.unwrap_or_else(|poison| poison.into_inner());
			let best = inner
				.buffers
				.iter()
				.enumerate()
				.filter(|(_, buf)| {
					let cap = buf.capacity();
					cap >= min_len && !(cap > 1024 * 1024 && cap > min_len.saturating_mul(4))
				})
				.min_by_key(|(_, buf)| buf.capacity())
				.map(|(index, _)| index);
			best.map(|index| {
				let mut buf = inner.buffers.swap_remove(index);
				inner.total_bytes = inner.total_bytes.saturating_sub(buf.capacity());
				buf.clear();
				buf
			})
		};
		reused.unwrap_or_else(|| Vec::with_capacity(min_len))
	}

	/// Returns a buffer to the pool, or drops it outside the lock if it exceeds the single-buffer,
	/// item-count, or total-byte cap.
	pub fn recycle(&self, mut buf: Vec<u8>) {
		let cap = buf.capacity();
		if cap == 0 {
			return;
		}
		buf.clear();
		let rejected = {
			let mut inner = self
				.inner
				.lock()
				.unwrap_or_else(|poison| poison.into_inner());
			let fits = cap <= inner.max_buffer_bytes
				&& inner.buffers.len() < inner.max_buffers
				&& inner
					.total_bytes
					.checked_add(cap)
					.is_some_and(|next| next <= inner.max_bytes);
			if fits {
				inner.total_bytes += cap;
				inner.buffers.push(buf);
				None
			} else {
				Some(buf)
			}
		};
		drop(rejected);
	}

	/// Number of buffers currently retained in the pool.
	pub fn len(&self) -> usize {
		self.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.buffers
			.len()
	}

	/// Whether the pool currently retains no buffers.
	pub fn is_empty(&self) -> bool {
		self.len() == 0
	}

	/// Cumulative byte capacity currently retained in the pool.
	pub fn total_bytes(&self) -> usize {
		self.inner
			.lock()
			.unwrap_or_else(|poison| poison.into_inner())
			.total_bytes
	}

	/// Releases all currently pooled buffers outside the lock.
	pub fn clear(&self) {
		let drained = {
			let mut inner = self
				.inner
				.lock()
				.unwrap_or_else(|poison| poison.into_inner());
			inner.total_bytes = 0;
			std::mem::take(&mut inner.buffers)
		};
		drop(drained);
	}
}

/// Plane layout of [`Picture::data`].
///
/// [`Layout::Rgba`], [`Layout::Nv12`] and [`Layout::I420`] are tightly packed row after row.
/// [`Layout::Nv12Strided`] preserves explicit row strides (for example 256-byte GPU upload
/// alignment) so decoders and renderers avoid stripping and re-padding every row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
	/// One plane of 4-byte RGBA pixels (alpha is always opaque).
	Rgba,
	/// Tightly packed full-size luma, then half-size interleaved Cb/Cr pairs.
	Nv12,
	/// Full-size luma with `y_stride` bytes per row, then half-size interleaved Cb/Cr pairs
	/// with `uv_stride` bytes per row.
	Nv12Strided { y_stride: u32, uv_stride: u32 },
	/// Full-size luma, then half-size Cb, then half-size Cr.
	I420,
}

/// YCbCr-to-RGB matrix the stream was encoded with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Matrix {
	Bt601,
	Bt709,
	/// HEVC/H.264 wide-gamut tag; only the matrix is applied (no HDR tone mapping).
	Bt2020,
	Smpte240m,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color {
	pub matrix: Matrix,
	/// Full (0-255) instead of limited (16-235 luma, 16-240 chroma) sample range.
	pub full_range: bool,
}

impl Color {
	/// The WebRTC default for camera and Go Live H.264: limited-range BT.601.
	pub const WEBRTC: Self = Self {
		matrix: Matrix::Bt601,
		full_range: false,
	};

	/// Untagged streams follow the usual convention: HD frames are BT.709, SD BT.601.
	pub fn untagged(height: u32, full_range: bool) -> Self {
		Self {
			matrix: if height >= 720 {
				Matrix::Bt709
			} else {
				Matrix::Bt601
			},
			full_range,
		}
	}

	/// Rows of `rgb = row.xyz · [y, cb, cr] + row.w` for normalized (0-1) plane samples.
	pub fn coefficients(self) -> [[f32; 4]; 3] {
		let (kr, kb) = match self.matrix {
			Matrix::Bt601 => (0.299, 0.114),
			Matrix::Bt709 => (0.2126, 0.0722),
			Matrix::Bt2020 => (0.2627, 0.0593),
			Matrix::Smpte240m => (0.212, 0.087),
		};
		let kg = 1.0 - kr - kb;
		let (luma_scale, luma_offset, chroma_scale, chroma_offset) = if self.full_range {
			(1.0, 0.0, 1.0, -128.0 / 255.0)
		} else {
			(255.0 / 219.0, -16.0 / 219.0, 255.0 / 224.0, -128.0 / 224.0)
		};
		let cr_r = 2.0 * (1.0 - kr);
		let cb_b = 2.0 * (1.0 - kb);
		let cb_g = 2.0 * kb * (1.0 - kb) / kg;
		let cr_g = 2.0 * kr * (1.0 - kr) / kg;
		[
			[
				luma_scale,
				0.0,
				cr_r * chroma_scale,
				luma_offset + cr_r * chroma_offset,
			],
			[
				luma_scale,
				-cb_g * chroma_scale,
				-cr_g * chroma_scale,
				luma_offset - (cb_g + cr_g) * chroma_offset,
			],
			[
				luma_scale,
				cb_b * chroma_scale,
				0.0,
				luma_offset + cb_b * chroma_offset,
			],
		]
	}
}

/// One decoded picture. `data` owns or borrows the planes described by `layout`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture<D = Vec<u8>> {
	pub width: u32,
	pub height: u32,
	pub layout: Layout,
	/// Ignored for [`Layout::Rgba`].
	pub color: Color,
	/// Clockwise quarter turns the display applies: 0, 90, 180 or 270.
	pub rotation: u16,
	pub data: D,
}

impl Layout {
	/// Whether this layout carries NV12 planes (either tightly packed or strided).
	pub const fn is_nv12(self) -> bool {
		matches!(self, Self::Nv12 | Self::Nv12Strided { .. })
	}

	/// Normalizes an NV12 stride pair to [`Self::Nv12`] when tightly packed for `width`,
	/// or [`Self::Nv12Strided`] otherwise.
	pub const fn nv12_with_strides(width: u32, y_stride: u32, uv_stride: u32) -> Self {
		let uv_min = width.div_ceil(2).saturating_mul(2);
		if y_stride == width && uv_stride == uv_min {
			Self::Nv12
		} else {
			Self::Nv12Strided {
				y_stride,
				uv_stride,
			}
		}
	}

	/// Exact byte length of a `width` x `height` picture, or `None` on overflow or invalid stride.
	pub fn len(self, width: u32, height: u32) -> Option<usize> {
		let (w, h) = (width as usize, height as usize);
		match self {
			Self::Rgba => w.checked_mul(h)?.checked_mul(4),
			Self::Nv12 | Self::I420 => {
				let luma = w.checked_mul(h)?;
				let chroma = w.div_ceil(2).checked_mul(h.div_ceil(2))?;
				luma.checked_add(chroma.checked_mul(2)?)
			}
			Self::Nv12Strided {
				y_stride,
				uv_stride,
			} => {
				let uv_min = width.div_ceil(2).checked_mul(2)?;
				if y_stride < width || uv_stride < uv_min {
					return None;
				}
				let luma = (y_stride as usize).checked_mul(h)?;
				let chroma = (uv_stride as usize).checked_mul(h.div_ceil(2))?;
				luma.checked_add(chroma)
			}
		}
	}
}

impl<D> Picture<D> {
	/// The same picture description over other plane storage.
	pub fn with_data<E>(&self, data: E) -> Picture<E> {
		Picture {
			width: self.width,
			height: self.height,
			layout: self.layout,
			color: self.color,
			rotation: self.rotation,
			data,
		}
	}

	/// Row stride in bytes of the primary plane (luma for YUV, packed pixels for RGBA).
	pub fn y_stride(&self) -> usize {
		match self.layout {
			Layout::Nv12Strided { y_stride, .. } => y_stride as usize,
			Layout::Nv12 | Layout::I420 => self.width as usize,
			Layout::Rgba => (self.width as usize).saturating_mul(4),
		}
	}

	/// Row stride in bytes of the chroma plane(s) (`0` for [`Layout::Rgba`]).
	pub fn uv_stride(&self) -> usize {
		match self.layout {
			Layout::Nv12Strided { uv_stride, .. } => uv_stride as usize,
			Layout::Nv12 => (self.width.div_ceil(2) as usize).saturating_mul(2),
			Layout::I420 => self.width.div_ceil(2) as usize,
			Layout::Rgba => 0,
		}
	}

	/// `(y_stride, uv_stride)` in bytes for planar layouts.
	pub fn nv12_strides(&self) -> (usize, usize) {
		(self.y_stride(), self.uv_stride())
	}
}

impl<D: AsRef<[u8]>> Picture<D> {
	/// Constructs a validated NV12 picture with explicit row strides, normalizing to
	/// [`Layout::Nv12`] when tightly packed. Returns `None` if dimensions, strides, rotation,
	/// or backing byte length are invalid.
	pub fn from_nv12_strided(
		width: u32,
		height: u32,
		y_stride: usize,
		uv_stride: usize,
		color: Color,
		rotation: u16,
		data: D,
	) -> Option<Self> {
		let y_stride = u32::try_from(y_stride).ok()?;
		let uv_stride = u32::try_from(uv_stride).ok()?;
		let picture = Self {
			width,
			height,
			layout: Layout::nv12_with_strides(width, y_stride, uv_stride),
			color,
			rotation,
			data,
		};
		picture.is_valid().then_some(picture)
	}

	/// Dimensions, rotation and plane length agree with each other.
	pub fn is_valid(&self) -> bool {
		self.width > 0
			&& self.height > 0
			&& matches!(self.rotation, 0 | 90 | 180 | 270)
			&& self.layout.len(self.width, self.height) == Some(self.data.as_ref().len())
	}

	/// Splits planar YUV storage into `(luma, chroma)` using the picture's luma row stride.
	/// Returns `None` for [`Layout::Rgba`] or an invalid picture.
	pub fn yuv_planes(&self) -> Option<(&[u8], &[u8])> {
		if !self.is_valid() || self.layout == Layout::Rgba {
			return None;
		}
		let luma_len = self.y_stride().checked_mul(self.height as usize)?;
		let data = self.data.as_ref();
		(luma_len <= data.len()).then(|| data.split_at(luma_len))
	}

	/// Size after rotation, as shown on screen.
	pub fn display_size(&self) -> (u32, u32) {
		if matches!(self.rotation, 90 | 270) {
			(self.height, self.width)
		} else {
			(self.width, self.height)
		}
	}

	/// Chroma plane size for the planar layouts.
	pub fn chroma_size(&self) -> (u32, u32) {
		(self.width.div_ceil(2), self.height.div_ceil(2))
	}

	pub fn borrow(&self) -> Picture<&[u8]> {
		Picture {
			width: self.width,
			height: self.height,
			layout: self.layout,
			color: self.color,
			rotation: self.rotation,
			data: self.data.as_ref(),
		}
	}

	/// Converts and rotates to packed display-orientation RGBA: (width, height, pixels).
	pub fn to_rgba(&self) -> Option<(u32, u32, Vec<u8>)> {
		if !self.is_valid() {
			return None;
		}
		let data = self.data.as_ref();
		if self.layout == Layout::Rgba {
			if self.rotation == 0 {
				return Some((self.width, self.height, data.to_vec()));
			}
			return Some(super::rotate_rgba(
				data,
				self.width,
				self.height,
				u32::from(self.rotation),
			));
		}
		let (width, height) = (self.width as usize, self.height as usize);
		let rows = self.color.coefficients();
		let (chroma_width, chroma_height) = (width.div_ceil(2), height.div_ceil(2));
		let y_stride = self.y_stride();
		let uv_stride = self.uv_stride();
		let (luma, chroma) = data.split_at(y_stride * height);
		let is_nv12 = self.layout.is_nv12();
		let (first, second) = if is_nv12 {
			(chroma, &[][..])
		} else {
			chroma.split_at(uv_stride * chroma_height)
		};
		let fetch = |x: usize, y: usize| {
			if is_nv12 {
				let at = y * uv_stride + x * 2;
				[chroma[at], chroma[at + 1]]
			} else {
				let at = y * uv_stride + x;
				[first[at], second[at]]
			}
			.map(f32::from)
		};
		// The GPU samples chroma bilinearly at each pixel centre with clamped edges;
		// the same taps here keep posters and fallback frames identical up to rounding.
		let columns = chroma_taps(width, chroma_width);
		let lines = chroma_taps(height, chroma_height);
		let mut rgba = vec![0; width * height * 4];
		for (y, row) in rgba.chunks_exact_mut(width * 4).enumerate() {
			let (top, bottom, down) = lines[y];
			let luma_row = &luma[y * y_stride..];
			for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
				let (left, right, across) = columns[x];
				let blend = |a: [f32; 2], b: [f32; 2], t: f32| {
					[a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
				};
				let [cb, cr] = blend(
					blend(fetch(left, top), fetch(right, top), across),
					blend(fetch(left, bottom), fetch(right, bottom), across),
					down,
				);
				let sample = [f32::from(luma_row[x]) / 255.0, cb / 255.0, cr / 255.0];
				let channel = |row: [f32; 4]| {
					let value =
						row[0] * sample[0] + row[1] * sample[1] + row[2] * sample[2] + row[3];
					(value * 255.0).round().clamp(0.0, 255.0) as u8
				};
				*pixel = [channel(rows[0]), channel(rows[1]), channel(rows[2]), 255];
			}
		}
		if self.rotation == 0 {
			Some((self.width, self.height, rgba))
		} else {
			Some(super::rotate_rgba(
				&rgba,
				self.width,
				self.height,
				u32::from(self.rotation),
			))
		}
	}
}

/// Bilinear taps (low, high, weight of high) mapping each of `output` pixel centres onto a
/// `source`-texel plane, clamped to its edges like a GPU sampler.
fn chroma_taps(output: usize, source: usize) -> Vec<(usize, usize, f32)> {
	(0..output)
		.map(|index| {
			let position = (index as f32 + 0.5) * source as f32 / output as f32 - 0.5;
			let base = position.floor();
			let clamp = |value: f32| (value.max(0.0) as usize).min(source - 1);
			(clamp(base), clamp(base + 1.0), position - base)
		})
		.collect()
}

/// Copies one plane out of a strided buffer into `out`, `row_bytes` per row.
pub fn pack_plane(
	out: &mut Vec<u8>,
	source: &[u8],
	stride: usize,
	row_bytes: usize,
	rows: usize,
) -> Option<()> {
	if stride < row_bytes || rows == 0 {
		return (rows == 0).then_some(());
	}
	let needed = stride.checked_mul(rows - 1)?.checked_add(row_bytes)?;
	let source = source.get(..needed)?;
	if stride == row_bytes {
		out.extend_from_slice(source);
	} else {
		for row in 0..rows {
			out.extend_from_slice(&source[row * stride..][..row_bytes]);
		}
	}
	Some(())
}

/// Copies one plane out of a `src_stride`-strided buffer into `dst_stride`-byte rows in `out`.
///
/// Uses a single contiguous copy when `src_stride == dst_stride`; otherwise copies each row's
/// active `row_bytes` followed by zero padding up to `dst_stride`.
pub fn pack_plane_strided(
	out: &mut Vec<u8>,
	source: &[u8],
	src_stride: usize,
	dst_stride: usize,
	row_bytes: usize,
	rows: usize,
) -> Option<()> {
	if src_stride < row_bytes || dst_stride < row_bytes || rows == 0 {
		return (rows == 0).then_some(());
	}
	let needed = src_stride.checked_mul(rows - 1)?.checked_add(row_bytes)?;
	if source.len() < needed {
		return None;
	}
	let out_bytes = dst_stride.checked_mul(rows)?;
	out.reserve(out_bytes);
	if src_stride == dst_stride {
		if let Some(full) = source.get(..out_bytes) {
			out.extend_from_slice(full);
		} else {
			out.extend_from_slice(&source[..needed]);
			out.resize(out.len() + (out_bytes - needed), 0);
		}
		return Some(());
	}
	let pad = dst_stride - row_bytes;
	if pad == 0 {
		for row in 0..rows {
			out.extend_from_slice(&source[row * src_stride..][..row_bytes]);
		}
	} else {
		const ZERO_PAD: [u8; 256] = [0; 256];
		for row in 0..rows {
			out.extend_from_slice(&source[row * src_stride..][..row_bytes]);
			let mut remaining = pad;
			while remaining > 0 {
				let chunk = remaining.min(ZERO_PAD.len());
				out.extend_from_slice(&ZERO_PAD[..chunk]);
				remaining -= chunk;
			}
		}
	}
	Some(())
}

#[cfg(test)]
mod tests {
	use super::*;

	fn nv12(y: u8, cb: u8, cr: u8, color: Color) -> Picture {
		Picture {
			width: 2,
			height: 2,
			layout: Layout::Nv12,
			color,
			rotation: 0,
			data: vec![y, y, y, y, cb, cr],
		}
	}

	#[test]
	fn limited_and_full_range_reach_black_and_white() {
		let limited = Color::WEBRTC;
		let full = Color {
			matrix: Matrix::Bt709,
			full_range: true,
		};
		let pixel = |picture: Picture| picture.to_rgba().unwrap().2[..4].to_vec();
		assert_eq!(pixel(nv12(16, 128, 128, limited)), [0, 0, 0, 255]);
		assert_eq!(pixel(nv12(235, 128, 128, limited)), [255, 255, 255, 255]);
		assert_eq!(pixel(nv12(0, 128, 128, full)), [0, 0, 0, 255]);
		assert_eq!(pixel(nv12(255, 128, 128, full)), [255, 255, 255, 255]);
		// Limited-range BT.601 red (81, 90, 240) and BT.709 red (63, 102, 240).
		let red = pixel(nv12(81, 90, 240, limited));
		assert!(red[0] >= 253 && red[1] <= 2 && red[2] <= 2, "{red:?}");
		let red = pixel(nv12(
			63,
			102,
			240,
			Color {
				matrix: Matrix::Bt709,
				full_range: false,
			},
		));
		assert!(red[0] >= 253 && red[1] <= 2 && red[2] <= 2, "{red:?}");
	}

	#[test]
	fn planar_layouts_agree_and_rotate() {
		// 3x1 with odd width: two chroma columns, one chroma row.
		let nv12 = Picture {
			width: 3,
			height: 1,
			layout: Layout::Nv12,
			color: Color::WEBRTC,
			rotation: 90,
			data: vec![16, 126, 235, 128, 128, 90, 240],
		};
		let i420 = Picture {
			layout: Layout::I420,
			data: vec![16, 126, 235, 128, 90, 128, 240],
			..nv12.clone()
		};
		assert!(nv12.is_valid() && i420.is_valid());
		assert_eq!(nv12.display_size(), (1, 3));
		let (width, height, rgba) = nv12.to_rgba().unwrap();
		assert_eq!((width, height), (1, 3));
		assert_eq!(i420.to_rgba().unwrap().2, rgba);
		assert_eq!(&rgba[..4], &[0, 0, 0, 255]);
		// Rotation never changes plane validation; bad lengths and turns do.
		assert!(
			!Picture {
				rotation: 45,
				..nv12.clone()
			}
			.is_valid()
		);
		assert!(
			!Picture {
				data: vec![0; 6],
				..nv12
			}
			.is_valid()
		);
		assert_eq!(Layout::Rgba.len(u32::MAX, u32::MAX), None);
	}

	#[test]
	fn chroma_is_interpolated_like_the_gpu_sampler() {
		// 4x1 luma at mid-grey over two chroma columns: Cb 64, then 192. Pixel centres map
		// to chroma positions -0.25, 0.25, 0.75 and 1.25, so the edges clamp and the middle
		// pixels blend 3:1 and 1:3.
		let picture = Picture {
			width: 4,
			height: 1,
			layout: Layout::I420,
			color: Color {
				matrix: Matrix::Bt709,
				full_range: true,
			},
			rotation: 0,
			data: vec![128, 128, 128, 128, 64, 192, 128, 128],
		};
		assert_eq!(
			chroma_taps(4, 2),
			vec![(0, 0, 0.75), (0, 1, 0.25), (0, 1, 0.75), (1, 1, 0.25)]
		);
		let (_, _, rgba) = picture.to_rgba().unwrap();
		let blue: Vec<u8> = rgba
			.as_chunks::<4>()
			.0
			.iter()
			.map(|pixel| pixel[2])
			.collect();
		assert!(
			blue[0] < blue[1] && blue[1] < blue[2] && blue[2] < blue[3],
			"{blue:?}"
		);
		let rows = picture.color.coefficients();
		let expected = |cb: f32| {
			((rows[2][0] * 128.0 / 255.0 + rows[2][1] * cb / 255.0 + rows[2][3]) * 255.0)
				.round()
				.clamp(0.0, 255.0) as u8
		};
		assert_eq!(
			blue,
			[
				expected(64.0),
				expected(96.0),
				expected(160.0),
				expected(192.0)
			]
		);
	}

	#[test]
	fn strided_planes_pack_tightly() {
		let mut out = Vec::new();
		pack_plane(&mut out, &[1, 2, 0, 3, 4], 3, 2, 2).unwrap();
		assert_eq!(out, [1, 2, 3, 4]);
		assert!(pack_plane(&mut out, &[1, 2, 0, 3], 3, 2, 2).is_none());
		assert!(pack_plane(&mut out, &[1, 2], 1, 2, 1).is_none());
	}

	#[test]
	fn buffer_pool_enforces_item_and_byte_bounds() {
		let pool = BufferPool::with_buffer_cap(2, 1024, 600);
		// Single-buffer cap drops oversized allocations.
		pool.recycle(Vec::with_capacity(700));
		assert!(pool.is_empty());
		assert_eq!(pool.total_bytes(), 0);

		// First buffer fits and is reused by address on matching take.
		let first = Vec::with_capacity(400);
		let first_ptr = first.as_ptr();
		pool.recycle(first);
		assert_eq!((pool.len(), pool.total_bytes()), (1, 400));
		let reused = pool.take(400);
		assert_eq!(reused.as_ptr(), first_ptr);
		assert!(pool.is_empty());

		// Item cap (2) drops a third buffer even when total bytes would still fit.
		pool.recycle(Vec::with_capacity(200));
		pool.recycle(Vec::with_capacity(200));
		pool.recycle(Vec::with_capacity(200));
		assert_eq!((pool.len(), pool.total_bytes()), (2, 400));
		pool.clear();

		// Total byte cap (1024) drops a second buffer that would exceed cumulative bytes.
		pool.recycle(Vec::with_capacity(600));
		pool.recycle(Vec::with_capacity(500));
		assert_eq!((pool.len(), pool.total_bytes()), (1, 600));
		// A smaller second buffer within the remaining 424 bytes still fits.
		pool.recycle(Vec::with_capacity(400));
		assert_eq!((pool.len(), pool.total_bytes()), (2, 1000));
	}

	#[test]
	fn strided_nv12_converts_identically_to_packed_and_exposes_strides() {
		// 6x2 NV12 padded to 256-byte rows (matching wgpu COPY_BYTES_PER_ROW_ALIGNMENT),
		// with distinctive non-zero sentinel bytes in the trailing padding to verify it is ignored.
		let (width, height) = (6_u32, 2_u32);
		let y_rows: [[u8; 6]; 2] = [[16, 60, 110, 160, 200, 235], [40, 81, 128, 175, 210, 235]];
		let uv_row: [u8; 6] = [128, 128, 90, 240, 200, 80];

		let mut packed_data = Vec::new();
		for row in &y_rows {
			packed_data.extend_from_slice(row);
		}
		packed_data.extend_from_slice(&uv_row);
		let packed = Picture {
			width,
			height,
			layout: Layout::Nv12,
			color: Color::WEBRTC,
			rotation: 0,
			data: packed_data,
		};

		let mut strided_data = vec![0xAA; GPU_ROW_ALIGNMENT * (height as usize + 1)];
		strided_data[..6].copy_from_slice(&y_rows[0]);
		strided_data[GPU_ROW_ALIGNMENT..GPU_ROW_ALIGNMENT + 6].copy_from_slice(&y_rows[1]);
		strided_data[GPU_ROW_ALIGNMENT * 2..GPU_ROW_ALIGNMENT * 2 + 6].copy_from_slice(&uv_row);
		let strided = Picture::from_nv12_strided(
			width,
			height,
			GPU_ROW_ALIGNMENT,
			GPU_ROW_ALIGNMENT,
			Color::WEBRTC,
			0,
			strided_data,
		)
		.expect("valid 256-byte strided NV12");

		assert!(strided.is_valid());
		assert!(strided.layout.is_nv12());
		assert_eq!(strided.y_stride(), GPU_ROW_ALIGNMENT);
		assert_eq!(strided.uv_stride(), GPU_ROW_ALIGNMENT);
		assert_eq!(
			strided.nv12_strides(),
			(GPU_ROW_ALIGNMENT, GPU_ROW_ALIGNMENT)
		);
		assert_eq!(packed.nv12_strides(), (6, 6));
		assert_eq!(strided.to_rgba(), packed.to_rgba());

		// Also verify rotation preserves exact parity with packed NV12.
		let strided_rot = Picture {
			rotation: 90,
			..strided.clone()
		};
		let packed_rot = Picture {
			rotation: 90,
			..packed
		};
		assert_eq!(strided_rot.to_rgba(), packed_rot.to_rgba());

		// Strides narrower than the active row width are rejected.
		assert!(
			Picture::from_nv12_strided(
				width,
				height,
				4,
				GPU_ROW_ALIGNMENT,
				Color::WEBRTC,
				0,
				vec![0; 512]
			)
			.is_none()
		);
	}
}
