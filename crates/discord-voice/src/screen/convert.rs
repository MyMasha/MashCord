//! One-pass letterboxed BGRA scaling and BT.601 limited-range 4:2:0 conversion.
//!
//! Screen sources rarely match the stream preset (a 1440p monitor streamed at 1080p), so
//! scaling, color conversion and chroma packing happen together in integer arithmetic,
//! split into row bands across a few threads, and written straight into the encoder's
//! input buffer. Coefficients match openh264's converter, so both encoders look the same.
use super::{RawFrame, validate_frame};

/// Destination chroma layout after the full-size luma plane.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Chroma {
	/// NV12: one interleaved UV plane (Media Foundation input).
	#[cfg_attr(target_os = "macos", allow(dead_code))]
	Interleaved,
	/// I420: separate U then V planes (openh264 input).
	Planar,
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

/// Fit `frame` into `width`x`height` 4:2:0 `output` (exactly `width * height * 3 / 2` bytes).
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
	let identity = source_width == width && source_height == height;
	let (columns, rows) = if identity {
		(None, None)
	} else {
		let scale = (width as f64 / source_width as f64).min(height as f64 / source_height as f64);
		let scaled_width = ((source_width as f64 * scale).round() as usize).clamp(1, width);
		let scaled_height = ((source_height as f64 * scale).round() as usize).clamp(1, height);
		(
			Some(Axis::new(source_width, scaled_width, width, 4)),
			Some(Axis::new(
				source_height,
				scaled_height,
				height,
				frame.stride,
			)),
		)
	};

	let (luma, chroma_planes) = output.split_at_mut(width * height);
	let cores = std::thread::available_parallelism().map_or(1, |count| count.get());
	let target_bands = if cores >= 4 {
		(cores / 2).clamp(2, 6)
	} else {
		cores.clamp(1, 2)
	};
	let bands = target_bands.min(height / 64).max(1);
	// Even row counts keep every chroma row inside one band.
	let band_rows = height.div_ceil(bands).next_multiple_of(2);
	let (mut u, mut v): (&mut [u8], &mut [u8]) = match chroma {
		Chroma::Interleaved => (chroma_planes, &mut []),
		Chroma::Planar => chroma_planes.split_at_mut(width * height / 4),
	};
	std::thread::scope(|scope| {
		let mut luma = luma;
		let mut first = 0;
		while first < height {
			let count = band_rows.min(height - first);
			let (band_luma, rest) = luma.split_at_mut(count * width);
			luma = rest;
			let chroma_bytes = count / 2 * width / 2;
			let band_chroma = match chroma {
				Chroma::Interleaved => {
					let (band, rest) = std::mem::take(&mut u).split_at_mut(chroma_bytes * 2);
					u = rest;
					Out::Interleaved(band)
				}
				Chroma::Planar => {
					let (band_u, rest_u) = std::mem::take(&mut u).split_at_mut(chroma_bytes);
					let (band_v, rest_v) = std::mem::take(&mut v).split_at_mut(chroma_bytes);
					(u, v) = (rest_u, rest_v);
					Out::Planar(band_u, band_v)
				}
			};
			if identity {
				let job = FastBand {
					source: &frame.data,
					stride: frame.stride,
					width,
					first,
					luma: band_luma,
					chroma: band_chroma,
				};
				if first + count >= height {
					job.run();
				} else {
					scope.spawn(move || job.run());
				}
			} else {
				let job = Band {
					source: &frame.data,
					stride: frame.stride,
					columns: columns.as_ref().expect("scaled columns"),
					rows: rows.as_ref().expect("scaled rows"),
					width,
					first,
					luma: band_luma,
					chroma: band_chroma,
				};
				if first + count >= height {
					job.run();
				} else {
					scope.spawn(move || job.run());
				}
			}
			first += count;
		}
	});
	Ok(())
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
	fn run(mut self) {
		let width = self.width;
		let pairs = self.luma.len() / width / 2;
		for pair in 0..pairs {
			let y0 = (self.first + pair * 2) * self.stride;
			let y1 = y0 + self.stride;
			let row0 = &self.source[y0..y0 + width * 4];
			let row1 = &self.source[y1..y1 + width * 4];
			let offset = pair * 2 * width;
			let chroma_row = pair * width / 2;
			for x in 0..width / 2 {
				let p = x * 8;
				let rgb00 = [
					u32::from(row0[p + 2]),
					u32::from(row0[p + 1]),
					u32::from(row0[p]),
				];
				let rgb01 = [
					u32::from(row0[p + 6]),
					u32::from(row0[p + 5]),
					u32::from(row0[p + 4]),
				];
				let rgb10 = [
					u32::from(row1[p + 2]),
					u32::from(row1[p + 1]),
					u32::from(row1[p]),
				];
				let rgb11 = [
					u32::from(row1[p + 6]),
					u32::from(row1[p + 5]),
					u32::from(row1[p + 4]),
				];
				self.luma[offset + 2 * x] = luma(rgb00);
				self.luma[offset + 2 * x + 1] = luma(rgb01);
				self.luma[offset + width + 2 * x] = luma(rgb10);
				self.luma[offset + width + 2 * x + 1] = luma(rgb11);
				let avg = [
					(rgb00[0] + rgb01[0] + rgb10[0] + rgb11[0] + 2) >> 2,
					(rgb00[1] + rgb01[1] + rgb10[1] + rgb11[1] + 2) >> 2,
					(rgb00[2] + rgb01[2] + rgb10[2] + rgb11[2] + 2) >> 2,
				];
				let (u, v) = chroma(avg);
				match &mut self.chroma {
					Out::Interleaved(uv) => {
						uv[2 * (chroma_row + x)] = u;
						uv[2 * (chroma_row + x) + 1] = v;
					}
					Out::Planar(plane_u, plane_v) => {
						plane_u[chroma_row + x] = u;
						plane_v[chroma_row + x] = v;
					}
				}
			}
		}
	}
}

struct Band<'a> {
	source: &'a [u8],
	stride: usize,
	columns: &'a Axis,
	rows: &'a Axis,
	width: usize,
	first: usize,
	luma: &'a mut [u8],
	chroma: Out<'a>,
}

impl Band<'_> {
	fn run(mut self) {
		let width = self.width;
		let mut top = vec![[0u32; 3]; width];
		let mut bottom = vec![[0u32; 3]; width];
		for pair in 0..self.luma.len() / width / 2 {
			let row = self.first + pair * 2;
			self.sample(row, &mut top);
			self.sample(row + 1, &mut bottom);
			let offset = pair * 2 * width;
			for (x, rgb) in top.iter().enumerate() {
				self.luma[offset + x] = luma(*rgb);
			}
			for (x, rgb) in bottom.iter().enumerate() {
				self.luma[offset + width + x] = luma(*rgb);
			}
			let chroma_row = pair * width / 2;
			for x in 0..width / 2 {
				let mut sum = [0u32; 3];
				for rgb in [top[2 * x], top[2 * x + 1], bottom[2 * x], bottom[2 * x + 1]] {
					for (total, channel) in sum.iter_mut().zip(rgb) {
						*total += channel;
					}
				}
				let (u, v) = chroma(sum.map(|total| (total + 2) / 4));
				match &mut self.chroma {
					Out::Interleaved(uv) => {
						uv[2 * (chroma_row + x)] = u;
						uv[2 * (chroma_row + x) + 1] = v;
					}
					Out::Planar(plane_u, plane_v) => {
						plane_u[chroma_row + x] = u;
						plane_v[chroma_row + x] = v;
					}
				}
			}
		}
	}

	/// One destination row as RGB, black outside the letterboxed picture.
	fn sample(&self, row: usize, out: &mut [[u32; 3]]) {
		if self.rows.downscaling || self.columns.downscaling {
			let Some((y_start, y_end)) = (if self.rows.downscaling {
				self.rows.span(row)
			} else {
				self.rows
					.tap(row)
					.map(|tap| (tap.near, tap.near + self.stride))
			}) else {
				out.fill([0; 3]);
				return;
			};
			let row_step = self.stride.max(1);
			for (column, rgb) in out.iter_mut().enumerate() {
				let Some((x_start, x_end)) = (if self.columns.downscaling {
					self.columns.span(column)
				} else {
					self.columns.tap(column).map(|tap| (tap.near, tap.near + 4))
				}) else {
					*rgb = [0; 3];
					continue;
				};
				let (mut r, mut g, mut b, mut count) = (0u32, 0u32, 0u32, 0u32);
				let mut y_off = y_start;
				while y_off < y_end {
					let line = &self.source[y_off..];
					let mut x_off = x_start;
					while x_off < x_end {
						b += u32::from(line[x_off]);
						g += u32::from(line[x_off + 1]);
						r += u32::from(line[x_off + 2]);
						count += 1;
						x_off += 4;
					}
					y_off += row_step;
				}
				let half = count / 2;
				*rgb = [(r + half) / count, (g + half) / count, (b + half) / count];
			}
			return;
		}
		let Some(y) = self.rows.tap(row) else {
			out.fill([0; 3]);
			return;
		};
		let near = &self.source[y.near..];
		if y.weight == 0 {
			for (column, rgb) in out.iter_mut().enumerate() {
				let Some(x) = self.columns.tap(column) else {
					*rgb = [0; 3];
					continue;
				};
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
						(u32::from(near[x.near + 2]) * w0 + u32::from(near[x.far + 2]) * w1 + 128)
							>> 8,
						(u32::from(near[x.near + 1]) * w0 + u32::from(near[x.far + 1]) * w1 + 128)
							>> 8,
						(u32::from(near[x.near]) * w0 + u32::from(near[x.far]) * w1 + 128) >> 8,
					];
				}
			}
			return;
		}
		let far = &self.source[y.far..];
		for (column, rgb) in out.iter_mut().enumerate() {
			let Some(x) = self.columns.tap(column) else {
				*rgb = [0; 3];
				continue;
			};
			for (channel, value) in rgb.iter_mut().enumerate() {
				// BGRA: red is byte 2, green 1, blue 0.
				let byte = 2 - channel;
				let lerp = |line: &[u8]| {
					let a = u32::from(line[x.near + byte]);
					if x.weight == 0 {
						return a << 8;
					}
					a * (256 - x.weight) + u32::from(line[x.far + byte]) * x.weight
				};
				let upper = lerp(near);
				*value = (upper * (256 - y.weight) + lerp(far) * y.weight + 32_768) >> 16;
			}
		}
	}
}

fn luma([r, g, b]: [u32; 3]) -> u8 {
	(((66 * r + 129 * g + 25 * b + 128) >> 8) + 16) as u8
}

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

		{
			let (width, height) = (320, 180);
			let mut frame = solid(333, 250, 333 * 4, [0; 4]);
			for (index, byte) in frame.data.iter_mut().enumerate() {
				*byte = (index * 31 % 251) as u8;
			}
			let mut banded = vec![0; width * height * 3 / 2];
			bgra_to_yuv420(&frame, width, height, Chroma::Interleaved, &mut banded).unwrap();
			let columns = Axis::new(333, 240, width, 4);
			let rows = Axis::new(250, 180, height, frame.stride);
			let mut single = vec![0; width * height * 3 / 2];
			let (luma, uv) = single.split_at_mut(width * height);
			Band {
				source: &frame.data,
				stride: frame.stride,
				columns: &columns,
				rows: &rows,
				width,
				first: 0,
				luma,
				chroma: Out::Interleaved(uv),
			}
			.run();
			assert!(banded == single);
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
