//! egui-wgpu keeps a single mip level and minifies with a 2×2 sample.
//! A texture much larger than the pixels it covers skips texels and aliases.

use egui::ColorImage;

const MAX_GPU_MINIFY: f32 = 1.45;
const RUNGS: [u32; 11] = [16, 24, 32, 48, 64, 96, 128, 192, 256, 384, 512];

fn sample_edge(physical: f32) -> u32 {
	RUNGS
		.into_iter()
		.find(|rung| *rung as f32 >= physical)
		.unwrap_or(RUNGS[RUNGS.len() - 1])
}

pub(crate) fn fitted_edge(source: u32, physical: f32) -> Option<u32> {
	if source <= 1 || !physical.is_finite() || physical <= 0.0 {
		return None;
	}
	if (source as f32) <= physical * MAX_GPU_MINIFY {
		return None;
	}
	let edge = sample_edge(physical).min(source);
	(edge < source).then_some(edge)
}

pub(crate) fn covering_edge(physical: f32, edges: &[u32]) -> u32 {
	let Some(&smallest) = edges.iter().min() else {
		return 1;
	};
	if !physical.is_finite() || physical <= 0.0 {
		return edges.iter().copied().max().unwrap_or(smallest);
	}
	let limit = physical * MAX_GPU_MINIFY;
	edges
		.iter()
		.copied()
		.filter(|edge| *edge as f32 <= limit)
		.max()
		.unwrap_or(smallest)
}

pub(crate) fn downscale(image: &ColorImage, edge: u32) -> ColorImage {
	let width = image.resolution()[0] as u32;
	let height = image.resolution()[1] as u32;
	let longest = width.max(height);
	if edge == 0
		|| width == 0
		|| height == 0
		|| longest <= edge
		|| image.pixels().len() != image.resolution()[0] * image.resolution()[1]
	{
		return image.clone();
	}
	let nw = ((u64::from(width) * u64::from(edge) + u64::from(longest) / 2) / u64::from(longest))
		.max(1) as usize;
	let nh = ((u64::from(height) * u64::from(edge) + u64::from(longest) / 2) / u64::from(longest))
		.max(1) as usize;
	downscale_area_average(image, nw, nh)
}

/// Separable exact integer area-average in premultiplied RGBA space.
/// Avoids Lanczos3 CPU spikes on the UI thread and prevents dark fringes on transparent edges.
fn downscale_area_average(image: &ColorImage, nw: usize, nh: usize) -> ColorImage {
	let sw = image.resolution()[0];
	let sh = image.resolution()[1];
	let src = image.pixels();
	let total_w = (sw as u64) * (sh as u64);
	let half = total_w / 2;

	let mut x_spans = Vec::with_capacity(nw);
	for ox in 0..nw {
		let x0 = ox * sw;
		let x1 = (ox + 1) * sw;
		let ix_start = x0 / nw;
		let ix_end = x1.div_ceil(nw);
		let wl = (((ix_start + 1) * nw).min(x1) - x0) as u64;
		let wr = if ix_end > ix_start + 1 {
			(x1 - (ix_end - 1) * nw) as u64
		} else {
			0
		};
		x_spans.push((ix_start, ix_end, wl, wr));
	}
	let nw_w = nw as u64;

	let mut out = vec![0u8; nw * nh * 4];
	let mut row_acc = vec![0u64; nw * 4];

	for oy in 0..nh {
		row_acc.fill(0);
		let y0 = oy * sh;
		let y1 = (oy + 1) * sh;
		let iy_start = y0 / nh;
		let iy_end = y1.div_ceil(nh);

		for iy in iy_start..iy_end {
			let ry0 = (iy * nh).max(y0);
			let ry1 = ((iy + 1) * nh).min(y1);
			let wy = (ry1 - ry0) as u64;
			let row_off = iy * sw;

			for (ox, &(ix_start, ix_end, wl, wr)) in x_spans.iter().enumerate() {
				let first = src[row_off + ix_start];
				let mut hr = u64::from(first.r()) * wl;
				let mut hg = u64::from(first.g()) * wl;
				let mut hb = u64::from(first.b()) * wl;
				let mut ha = u64::from(first.a()) * wl;

				if ix_end > ix_start + 1 {
					if ix_end > ix_start + 2 {
						let (mut mr, mut mg, mut mb, mut ma) = (0u64, 0u64, 0u64, 0u64);
						for pixel in &src[row_off + ix_start + 1..row_off + ix_end - 1] {
							mr += u64::from(pixel.r());
							mg += u64::from(pixel.g());
							mb += u64::from(pixel.b());
							ma += u64::from(pixel.a());
						}
						hr += mr * nw_w;
						hg += mg * nw_w;
						hb += mb * nw_w;
						ha += ma * nw_w;
					}
					let last = src[row_off + ix_end - 1];
					hr += u64::from(last.r()) * wr;
					hg += u64::from(last.g()) * wr;
					hb += u64::from(last.b()) * wr;
					ha += u64::from(last.a()) * wr;
				}

				let acc = &mut row_acc[ox * 4..ox * 4 + 4];
				acc[0] += hr * wy;
				acc[1] += hg * wy;
				acc[2] += hb * wy;
				acc[3] += ha * wy;
			}
		}

		let dst = &mut out[oy * nw * 4..(oy + 1) * nw * 4];
		for (ox, px) in dst.as_chunks_mut::<4>().0.iter_mut().enumerate() {
			let acc = &row_acc[ox * 4..ox * 4 + 4];
			px[0] = ((acc[0] + half) / total_w) as u8;
			px[1] = ((acc[1] + half) / total_w) as u8;
			px[2] = ((acc[2] + half) / total_w) as u8;
			px[3] = ((acc[3] + half) / total_w) as u8;
		}
	}

	ColorImage::from_rgba_premultiplied([nw, nh], &out)
}

pub(crate) fn downscale_filter(
	image: &ColorImage,
	edge: u32,
	filter: image::imageops::FilterType,
) -> ColorImage {
	let width = image.resolution()[0] as u32;
	let height = image.resolution()[1] as u32;
	let longest = width.max(height);
	if edge == 0
		|| width == 0
		|| height == 0
		|| longest <= edge
		|| image.pixels().len() != image.resolution()[0] * image.resolution()[1]
	{
		return image.clone();
	}
	let nw = ((u64::from(width) * u64::from(edge) + u64::from(longest) / 2) / u64::from(longest))
		.max(1) as u32;
	let nh = ((u64::from(height) * u64::from(edge) + u64::from(longest) / 2) / u64::from(longest))
		.max(1) as u32;
	let Some(buffer) = image::RgbaImage::from_raw(width, height, image.as_raw().to_vec()) else {
		return image.clone();
	};
	let scaled = image::DynamicImage::ImageRgba8(buffer)
		.resize_exact(nw, nh, filter)
		.into_rgba8();
	ColorImage::from_rgba_premultiplied(
		[scaled.width() as usize, scaled.height() as usize],
		scaled.as_raw(),
	)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn downscale_handles_edge_zero_and_smaller_sources() {
		let src = ColorImage::filled([16, 12], egui::Color32::from_rgb(100, 150, 200));
		let zero = downscale(&src, 0);
		assert_eq!(zero.resolution(), [16, 12]);
		assert_eq!(zero.pixels(), src.pixels());

		let same = downscale(&src, 16);
		assert_eq!(same.resolution(), [16, 12]);
		assert_eq!(same.pixels(), src.pixels());

		let larger = downscale(&src, 64);
		assert_eq!(larger.resolution(), [16, 12]);
		assert_eq!(larger.pixels(), src.pixels());
	}

	#[test]
	fn downscale_preserves_aspect_ratio_and_uniform_color() {
		let color = egui::Color32::from_rgba_premultiplied(40, 80, 120, 200);
		let rect = ColorImage::filled([256, 128], color);
		let scaled = downscale(&rect, 64);
		assert_eq!(scaled.resolution(), [64, 32]);
		assert!(scaled.pixels().iter().all(|&p| p == color));

		let strip_h = ColorImage::filled([512, 1], color);
		let scaled_h = downscale(&strip_h, 64);
		assert_eq!(scaled_h.resolution(), [64, 1]);
		assert!(scaled_h.pixels().iter().all(|&p| p == color));

		let strip_v = ColorImage::filled([1, 512], color);
		let scaled_v = downscale(&strip_v, 64);
		assert_eq!(scaled_v.resolution(), [1, 64]);
		assert!(scaled_v.pixels().iter().all(|&p| p == color));

		// Non-integer ratio (50x50 -> 13x13) preserves uniform premultiplied color exactly.
		let odd = ColorImage::filled([50, 50], color);
		let scaled_odd = downscale(&odd, 13);
		assert_eq!(scaled_odd.resolution(), [13, 13]);
		assert!(scaled_odd.pixels().iter().all(|&p| p == color));
	}

	#[test]
	fn downscale_premultiplied_transparency_avoids_dark_fringes() {
		let mut raw = vec![0u8; 8 * 8 * 4];
		for y in 0..8 {
			for x in 0..4 {
				let i = (y * 8 + x) * 4;
				raw[i..i + 4].copy_from_slice(&[255, 255, 255, 255]);
			}
		}
		let src = ColorImage::from_rgba_premultiplied([8, 8], &raw);
		let out = downscale(&src, 1);
		assert_eq!(out.resolution(), [1, 1]);
		let px = out.pixels()[0];
		assert_eq!(px.r(), px.a());
		assert_eq!(px.g(), px.a());
		assert_eq!(px.b(), px.a());
		assert!((px.a() as i16 - 128).abs() <= 1);

		let clear = ColorImage::from_rgba_premultiplied([32, 32], &[0u8; 32 * 32 * 4]);
		let clear_out = downscale(&clear, 8);
		assert_eq!(clear_out.resolution(), [8, 8]);
		assert!(
			clear_out
				.pixels()
				.iter()
				.all(|&p| p == egui::Color32::TRANSPARENT)
		);
	}
}
