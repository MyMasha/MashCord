//! Normalize SPS before DAVE so WebRTC's receive-side VUI rewrite preserves authentication.
//! H.264 sections 7.3.2.1 and E.1; WebRTC common_video/h264/sps_vui_rewriter.cc.
use super::{Bits, scan_annex_b};
use std::borrow::Cow;

const INVALID: &str = "Invalid H264 sequence parameter set";
const MAX_FRAME: usize = 2 * 1024 * 1024;
const MAX_SPS: usize = 4096;

pub(crate) fn normalize(frame: &[u8]) -> Result<Cow<'_, [u8]>, &'static str> {
	if frame.len() > MAX_FRAME {
		return Err(INVALID);
	}
	let starts = scan_annex_b(frame, 2048).map_err(|_| INVALID)?;
	let mut output = Vec::new();
	let mut copied = 0;
	for (index, &(_, start)) in starts.iter().enumerate() {
		let end = starts
			.get(index + 1)
			.map_or(frame.len(), |&(start, _)| start);
		let nal = &frame[start..end];
		if nal.is_empty() || nal[0] & 0x80 != 0 || !(1..=23).contains(&(nal[0] & 31)) {
			return Err(INVALID);
		}
		if nal[0] & 31 == 7
			&& let Some(rewritten) = rewrite(&nal[1..])?
		{
			output.extend_from_slice(&frame[copied..start + 1]);
			output.extend_from_slice(&rewritten);
			copied = end;
			if output.len() > MAX_FRAME {
				return Err(INVALID);
			}
		}
	}
	if copied == 0 {
		Ok(Cow::Borrowed(frame))
	} else {
		output.extend_from_slice(&frame[copied..]);
		if output.len() > MAX_FRAME {
			return Err(INVALID);
		}
		Ok(Cow::Owned(output))
	}
}

fn hrd(bits: &mut Bits<'_>) -> Option<()> {
	let count = bits.ue()?;
	if count > 31 {
		return None;
	}
	bits.read(8)?;
	for _ in 0..=count {
		bits.ue()?;
		bits.ue()?;
		bits.read(1)?;
	}
	bits.read(20)?;
	Some(())
}

fn ue(bits: &mut Vec<bool>, value: u32) {
	let code = u64::from(value) + 1;
	let width = 64 - code.leading_zeros();
	bits.extend(std::iter::repeat_n(false, width as usize - 1));
	bits.extend((0..width).rev().map(|shift| code & (1 << shift) != 0));
}

fn rewrite(escaped: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
	if escaped.is_empty() || escaped.len() > MAX_SPS {
		return Err(INVALID);
	}
	let mut bytes = Vec::with_capacity(escaped.len());
	let mut zeros = 0;
	for (index, &byte) in escaped.iter().enumerate() {
		if zeros == 2 && byte == 3 {
			if escaped.get(index + 1).is_none_or(|&next| next > 3) {
				return Err(INVALID);
			}
			zeros = 0;
			continue;
		}
		bytes.push(byte);
		zeros = if byte == 0 { zeros + 1 } else { 0 };
	}
	// Exclude rbsp_stop_one_bit and padding from the parser's readable input.
	let mut bits = Bits::from_rbsp(&bytes).ok_or(INVALID)?;
	let profile = bits.read(8).ok_or(INVALID)?;
	bits.read(16).ok_or(INVALID)?;
	if bits.ue().ok_or(INVALID)? > 31 {
		return Err(INVALID);
	}
	if matches!(
		profile,
		100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
	) {
		let chroma = bits.ue().ok_or(INVALID)?;
		if chroma > 3 {
			return Err(INVALID);
		}
		if chroma == 3 {
			bits.read(1).ok_or(INVALID)?;
		}
		if bits.ue().ok_or(INVALID)? > 6 || bits.ue().ok_or(INVALID)? > 6 {
			return Err(INVALID);
		}
		bits.read(1).ok_or(INVALID)?;
		if bits.flag().ok_or(INVALID)? {
			for index in 0..if chroma == 3 { 12 } else { 8 } {
				if bits.flag().ok_or(INVALID)? {
					let mut last = 8i64;
					let mut next = 8i64;
					for _ in 0..if index < 6 { 16 } else { 64 } {
						if next != 0 {
							next = (last + bits.se().ok_or(INVALID)?).rem_euclid(256);
						}
						if next != 0 {
							last = next;
						}
					}
				}
			}
		}
	} else if !matches!(profile, 66 | 77 | 88) {
		return Err(INVALID);
	}
	if bits.ue().ok_or(INVALID)? > 12 {
		return Err(INVALID);
	}
	match bits.ue().ok_or(INVALID)? {
		0 => {
			if bits.ue().ok_or(INVALID)? > 12 {
				return Err(INVALID);
			}
		}
		1 => {
			bits.read(1).ok_or(INVALID)?;
			bits.se().ok_or(INVALID)?;
			bits.se().ok_or(INVALID)?;
			let cycle = bits.ue().ok_or(INVALID)?;
			if cycle > 255 {
				return Err(INVALID);
			}
			for _ in 0..cycle {
				bits.se().ok_or(INVALID)?;
			}
		}
		2 => {}
		_ => return Err(INVALID),
	}
	let refs = bits.ue().ok_or(INVALID)?;
	if refs > 16 {
		return Err(INVALID);
	}
	bits.read(1).ok_or(INVALID)?;
	bits.ue().ok_or(INVALID)?;
	bits.ue().ok_or(INVALID)?;
	if !bits.flag().ok_or(INVALID)? {
		bits.read(1).ok_or(INVALID)?;
	}
	bits.read(1).ok_or(INVALID)?;
	if bits.flag().ok_or(INVALID)? {
		for _ in 0..4 {
			bits.ue().ok_or(INVALID)?;
		}
	}
	let mut start = bits.pos();
	let mut replacement = vec![true];
	if bits.flag().ok_or(INVALID)? {
		if bits.flag().ok_or(INVALID)? && bits.read(8).ok_or(INVALID)? == 255 {
			bits.read(32).ok_or(INVALID)?;
		}
		if bits.flag().ok_or(INVALID)? {
			bits.read(1).ok_or(INVALID)?;
		}
		if bits.flag().ok_or(INVALID)? {
			bits.read(4).ok_or(INVALID)?;
			if bits.flag().ok_or(INVALID)? {
				bits.read(24).ok_or(INVALID)?;
			}
		}
		if bits.flag().ok_or(INVALID)? {
			bits.ue().ok_or(INVALID)?;
			bits.ue().ok_or(INVALID)?;
		}
		if bits.flag().ok_or(INVALID)? {
			bits.read(32).ok_or(INVALID)?;
			bits.read(32).ok_or(INVALID)?;
			bits.read(1).ok_or(INVALID)?;
		}
		let nal_hrd = bits.flag().ok_or(INVALID)?;
		if nal_hrd {
			hrd(&mut bits).ok_or(INVALID)?;
		}
		let vcl_hrd = bits.flag().ok_or(INVALID)?;
		if vcl_hrd {
			hrd(&mut bits).ok_or(INVALID)?;
		}
		if nal_hrd || vcl_hrd {
			bits.read(1).ok_or(INVALID)?;
		}
		bits.read(1).ok_or(INVALID)?;
		start = bits.pos();
		if bits.flag().ok_or(INVALID)? {
			bits.read(1).ok_or(INVALID)?;
			for _ in 0..4 {
				bits.ue().ok_or(INVALID)?;
			}
			let values_start = bits.pos();
			let reorder = bits.ue().ok_or(INVALID)?;
			let buffering = bits.ue().ok_or(INVALID)?;
			if !bits.is_exhausted() {
				return Err(INVALID);
			}
			if reorder == 0 && buffering <= refs {
				return Ok(None);
			}
			start = values_start;
			replacement.clear();
			ue(&mut replacement, 0);
			ue(&mut replacement, refs);
		} else {
			restrictions(&mut replacement, refs);
		}
	} else {
		replacement.extend([false; 8]);
		replacement.push(true);
		restrictions(&mut replacement, refs);
	}
	if !bits.is_exhausted() {
		return Err(INVALID);
	}
	let mut out_bits = Vec::with_capacity(start + replacement.len() + 1);
	for bit_index in 0..start {
		out_bits.push((bytes[bit_index / 8] >> (7 - bit_index % 8)) & 1 != 0);
	}
	out_bits.extend(replacement);
	out_bits.push(true);
	let mut result = Vec::with_capacity(out_bits.len().div_ceil(8) + 8);
	zeros = 0;
	for chunk in out_bits.chunks(8) {
		let byte = chunk
			.iter()
			.enumerate()
			.fold(0, |value, (i, &bit)| value | (u8::from(bit) << (7 - i)));
		if zeros == 2 && byte <= 3 {
			result.push(3);
			zeros = 0;
		}
		result.push(byte);
		zeros = if byte == 0 { zeros + 1 } else { 0 };
	}
	Ok(Some(result))
}

fn restrictions(bits: &mut Vec<bool>, refs: u32) {
	bits.push(true); // motion_vectors_over_pic_boundaries_flag
	for value in [2, 1, 16, 16, 0, refs] {
		ue(bits, value);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn normalizes_baseline_sps_vui_idempotently_and_rejects_malformed_frames() {
		let expected = [
			0, 0, 0, 1, 0x67, 0x42, 0, 0x1f, 0xda, 0x05, 0x07, 0xe8, 0x06, 0xd0, 0x44, 0x23, 0x50,
		];
		for tail in [
			&[0xe4][..],
			&[0xe8, 0x02],
			&[0xe8, 0x06, 0xd0, 0x44, 0x22, 0x42, 0xc0],
		] {
			let frame = [
				&[0, 0, 0, 1, 0x67, 0x42, 0, 0x1f, 0xda, 0x05, 0x07][..],
				tail,
			]
			.concat();
			assert_eq!(normalize(&frame).unwrap().as_ref(), expected);
		}
		assert!(matches!(normalize(&expected).unwrap(), Cow::Borrowed(b) if b == expected));
		for invalid in [
			&[][..],
			&[1, 0, 0, 1, 0x67, 0x42, 0, 0x1f],
			&[0, 0, 0, 1, 0x67, 0, 0, 0],
		] {
			assert!(normalize(invalid).is_err());
		}
	}
}
