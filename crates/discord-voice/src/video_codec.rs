//! Go Live codec selection. Payload numbers are our advertised assignments, not
//! fixed Discord constants. H.265 and AV1 are receive-only on capable Linux systems.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Codec {
	#[default]
	H264,
	H265,
	Av1,
}

impl Codec {
	pub fn from_name(name: &str) -> Option<Self> {
		if name.eq_ignore_ascii_case("H264") {
			Some(Self::H264)
		} else if name.eq_ignore_ascii_case("H265") {
			Some(Self::H265)
		} else if name.eq_ignore_ascii_case("AV1") || name.eq_ignore_ascii_case("AV1X") {
			Some(Self::Av1)
		} else {
			None
		}
	}
	pub fn payload(self) -> u8 {
		match self {
			Self::H264 => 101,
			Self::H265 => 103,
			Self::Av1 => 105,
		}
	}
	pub fn available_h265() -> bool {
		#[cfg(target_os = "linux")]
		return platform::video::live::H264Decoder::new_h265_timed(Box::new(|_, _| {})).is_ok();
		#[cfg(not(target_os = "linux"))]
		false
	}
	pub fn available_av1() -> bool {
		#[cfg(target_os = "linux")]
		return platform::video::live::H264Decoder::new_av1_timed(Box::new(|_, _| {})).is_ok();
		#[cfg(not(target_os = "linux"))]
		false
	}
	pub fn is_keyframe(self, frame: &[u8]) -> bool {
		if self == Self::Av1 {
			return crate::video_av1::inspect(frame).is_some_and(|info| info.keyframe);
		}
		self.nals(frame).any(|nal| match self {
			Self::H264 => nal[0] & 31 == 5,
			// BLA/IDR and CRA pictures are independently decodable recovery points.
			Self::H265 => (16..=21).contains(&((nal[0] >> 1) & 63)),
			Self::Av1 => false,
		})
	}
	pub fn has_parameter_sets(self, frame: &[u8]) -> bool {
		if self == Self::Av1 {
			return crate::video_av1::inspect(frame).is_some_and(|info| info.sequence);
		}
		let mut found = 0u8;
		for nal in self.nals(frame) {
			match (self, nal[0]) {
				(Self::H264, h) if h & 31 == 7 => found |= 1,
				(Self::H264, h) if h & 31 == 8 => found |= 2,
				(Self::H265, h) => match (h >> 1) & 63 {
					32 => found |= 4,
					33 => found |= 1,
					34 => found |= 2,
					_ => {}
				},
				_ => {}
			}
		}
		found == if self == Self::H265 { 7 } else { 3 }
	}
	pub fn bounded_parameters(self, frame: &[u8]) -> bool {
		match self {
			Self::Av1 => crate::video_av1::inspect(frame).is_some(),
			Self::H265 => self
				.nals(frame)
				.filter(|nal| (nal[0] >> 1) & 63 == 33)
				.all(crate::video_hevc::bounded_sps),
			Self::H264 => self
				.nals(frame)
				.filter(|nal| nal[0] & 31 == 7)
				.all(bounded_h264_sps),
		}
	}
	pub(crate) fn nals(self, frame: &[u8]) -> impl Iterator<Item = &[u8]> {
		let mut at = 0;
		std::iter::from_fn(move || {
			while let Some((start, size)) = start_code(frame, at) {
				let nal = start + size;
				at = start_code(frame, nal).map_or(frame.len(), |(end, _)| end);
				if at - nal >= if self == Self::H265 { 2 } else { 1 } {
					return Some(&frame[nal..at]);
				}
			}
			None
		})
	}
}

/// Validates H.264 SPS dimensions and cropping before native/software decoder allocation
/// (ITU-T H.264 7.3.2.1.1).
fn bounded_h264_sps(nal: &[u8]) -> bool {
	parse_h264_sps(nal).is_some()
}

fn parse_h264_sps(nal: &[u8]) -> Option<()> {
	let mut rbsp = Vec::with_capacity(nal.len().min(4096));
	let mut zeros = 0_u8;
	for &byte in nal.get(1..)?.iter().take(4096) {
		if zeros >= 2 && byte == 3 {
			zeros = 0;
			continue;
		}
		rbsp.push(byte);
		zeros = if byte == 0 {
			zeros.saturating_add(1)
		} else {
			0
		};
	}
	let mut bits = H264Bits { data: &rbsp, at: 0 };
	let profile_idc = bits.read(8)?;
	bits.skip(16)?; // constraint_set flags + reserved + level_idc
	if bits.ue()? > 31 {
		return None;
	}
	let mut chroma_format_idc = 1_u32;
	let mut separate_colour_plane = false;
	if matches!(
		profile_idc,
		100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
	) {
		chroma_format_idc = bits.ue()?;
		if chroma_format_idc > 3 {
			return None;
		}
		if chroma_format_idc == 3 {
			separate_colour_plane = bits.read(1)? != 0;
		}
		if bits.ue()? > 6 || bits.ue()? > 6 {
			return None;
		}
		bits.skip(1)?; // qpprime_y_zero_transform_bypass_flag
		if bits.read(1)? != 0 {
			let list_count = if chroma_format_idc != 3 { 8 } else { 12 };
			for idx in 0..list_count {
				if bits.read(1)? != 0 {
					let size = if idx < 6 { 16 } else { 64 };
					let mut last_scale = 8_i32;
					let mut next_scale = 8_i32;
					for _ in 0..size {
						if next_scale != 0 {
							let delta = bits.se()?;
							next_scale = (last_scale.wrapping_add(delta) + 256) & 255;
						}
						if next_scale != 0 {
							last_scale = next_scale;
						}
					}
				}
			}
		}
	}
	if bits.ue()? > 12 {
		return None;
	}
	let poc_type = bits.ue()?;
	match poc_type {
		0 => {
			if bits.ue()? > 12 {
				return None;
			}
		}
		1 => {
			bits.skip(1)?;
			bits.se()?;
			bits.se()?;
			let cycle = bits.ue()?;
			if cycle > 255 {
				return None;
			}
			for _ in 0..cycle {
				bits.se()?;
			}
		}
		2 => {}
		_ => return None,
	}
	if bits.ue()? > 16 {
		return None;
	}
	bits.skip(1)?; // gaps_in_frame_num_value_allowed_flag
	let pic_width_in_mbs_minus1 = bits.ue()?;
	let pic_height_in_map_units_minus1 = bits.ue()?;
	let frame_mbs_only = bits.read(1)?;
	if frame_mbs_only == 0 {
		bits.skip(1)?; // mb_adaptive_frame_field_flag
	}
	bits.skip(1)?; // direct_8x8_inference_flag
	let frame_mult = 2 - frame_mbs_only;
	let coded_width = pic_width_in_mbs_minus1.checked_add(1)?.checked_mul(16)?;
	let coded_height = pic_height_in_map_units_minus1
		.checked_add(1)?
		.checked_mul(16)?
		.checked_mul(frame_mult)?;
	let max_side = platform::video::MAX_LIVE_DIMENSION.div_ceil(64) * 64;
	let max_pixels = u64::from(max_side) * (2160_u64.div_ceil(64) * 64);
	if coded_width == 0
		|| coded_height == 0
		|| coded_width > max_side
		|| coded_height > max_side
		|| u64::from(coded_width) * u64::from(coded_height) > max_pixels
	{
		return None;
	}
	let (mut visible_width, mut visible_height) = (coded_width, coded_height);
	if bits.read(1)? != 0 {
		let horizontal = bits.ue()?.checked_add(bits.ue()?)?;
		let vertical = bits.ue()?.checked_add(bits.ue()?)?;
		let chroma_array_type = if separate_colour_plane {
			0
		} else {
			chroma_format_idc
		};
		let (unit_x, unit_y) = match chroma_array_type {
			0 | 3 => (1, frame_mult),
			1 => (2, 2 * frame_mult),
			2 => (2, frame_mult),
			_ => return None,
		};
		visible_width = coded_width.checked_sub(horizontal.checked_mul(unit_x)?)?;
		visible_height = coded_height.checked_sub(vertical.checked_mul(unit_y)?)?;
	}
	platform::video::check_live_dimensions(visible_width, visible_height).ok()?;
	Some(())
}

struct H264Bits<'a> {
	data: &'a [u8],
	at: usize,
}
impl H264Bits<'_> {
	fn skip(&mut self, count: usize) -> Option<()> {
		if count > self.data.len().checked_mul(8)?.checked_sub(self.at)? {
			return None;
		}
		self.at += count;
		Some(())
	}
	fn read(&mut self, count: usize) -> Option<u32> {
		if count > 32 {
			return None;
		}
		let mut result = 0;
		for _ in 0..count {
			result =
				(result << 1) | u32::from((*self.data.get(self.at / 8)? >> (7 - self.at % 8)) & 1);
			self.at += 1;
		}
		Some(result)
	}
	fn ue(&mut self) -> Option<u32> {
		let mut zeros = 0;
		while self.read(1)? == 0 {
			zeros += 1;
			if zeros > 31 {
				return None;
			}
		}
		((1_u32 << zeros) - 1).checked_add(self.read(zeros)?)
	}
	fn se(&mut self) -> Option<i32> {
		let code = self.ue()?;
		let mag = i32::try_from(code.div_ceil(2)).ok()?;
		Some(if code & 1 == 1 { mag } else { -mag })
	}
}

fn start_code(frame: &[u8], mut at: usize) -> Option<(usize, usize)> {
	while at + 3 <= frame.len() {
		if frame[at..].starts_with(&[0, 0, 0, 1]) {
			return Some((at, 4));
		}
		if frame[at..].starts_with(&[0, 0, 1]) {
			return Some((at, 3));
		}
		at += 1;
	}
	None
}

#[cfg(test)]
mod tests {
	use super::*;
	fn h264_sps(width_mbs: u32, height_mbs: u32, crop_bottom: u32) -> Vec<u8> {
		let mut bits = Vec::new();
		let push_bits = |bits: &mut Vec<bool>, val: u32, count: usize| {
			for i in (0..count).rev() {
				bits.push((val >> i) & 1 != 0);
			}
		};
		let push_ue = |bits: &mut Vec<bool>, value: u32| {
			let value = u64::from(value) + 1;
			let count = 64 - value.leading_zeros() as usize;
			bits.extend(std::iter::repeat_n(false, count - 1));
			bits.extend((0..count).rev().map(|i| value & (1 << i) != 0));
		};
		push_bits(&mut bits, 66, 8); // Baseline profile
		push_bits(&mut bits, 0, 8);
		push_bits(&mut bits, 41, 8);
		push_ue(&mut bits, 0); // sps_id
		push_ue(&mut bits, 0); // log2_max_frame_num_minus4
		push_ue(&mut bits, 0); // poc_type
		push_ue(&mut bits, 0); // log2_max_pic_order_cnt_lsb_minus4
		push_ue(&mut bits, 1); // max_num_ref_frames
		bits.push(false); // gaps_in_frame_num_value_allowed_flag
		push_ue(&mut bits, width_mbs - 1);
		push_ue(&mut bits, height_mbs - 1);
		bits.push(true); // frame_mbs_only_flag
		bits.push(true); // direct_8x8_inference_flag
		bits.push(crop_bottom != 0);
		if crop_bottom != 0 {
			push_ue(&mut bits, 0);
			push_ue(&mut bits, 0);
			push_ue(&mut bits, 0);
			push_ue(&mut bits, crop_bottom);
		}
		bits.push(false); // vui_parameters_present_flag
		bits.push(true); // rbsp trailing stop bit
		let mut frame = vec![0, 0, 0, 1, 0x67];
		for chunk in bits.chunks(8) {
			frame.push(
				chunk
					.iter()
					.enumerate()
					.fold(0, |v, (i, b)| v | (u8::from(*b) << (7 - i))),
			);
		}
		frame
	}

	#[test]
	fn truncated_hevc_parameter_sets_cannot_read_into_following_nals() {
		let frame = [0, 0, 0, 1, 66, 1, 0, 0, 0, 1, 38, 1, 7, 7];
		let nals: Vec<_> = Codec::H265.nals(&frame).collect();
		assert_eq!(nals, [&[66, 1][..], &[38, 1, 7, 7]]);
		assert!(!Codec::H265.bounded_parameters(&frame));
		assert!(!Codec::H265.has_parameter_sets(&frame));
		assert!(Codec::H265.is_keyframe(&frame));
		// H.264 pre-decode SPS bounds accept 1080p/4K and reject oversized or truncated SPS.
		assert!(Codec::H264.bounded_parameters(&h264_sps(120, 68, 4))); // 1920x1080
		assert!(Codec::H264.bounded_parameters(&h264_sps(240, 135, 0))); // 3840x2160
		assert!(!Codec::H264.bounded_parameters(&h264_sps(256, 136, 0))); // 4096x2176
		assert!(!Codec::H264.bounded_parameters(&h264_sps(120, 68, 600))); // underflow crop
		assert!(!Codec::H264.bounded_parameters(&[0, 0, 0, 1, 0x67, 66, 0]));
	}
}
