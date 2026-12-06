//! Go Live codec selection, shared bitstream reader, Annex-B scanner, and bounded frame buffer helpers.
//! Payload numbers are our advertised assignments, not fixed Discord constants.
//! H.265 and AV1 are receive-only on capable Linux systems.
pub(crate) mod av1;
pub(crate) mod hevc;
pub(crate) mod sps;

/// Maximum assembled video frame size shared across H.264, H.265, and AV1 receive/depacketization.
pub(crate) const MAX_FRAME_BYTES: usize = 2 * 1024 * 1024 + 64 * 1024;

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
			return av1::inspect(frame).is_some_and(|info| info.keyframe);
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
			return av1::inspect(frame).is_some_and(|info| info.sequence);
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
		if self == Self::Av1 {
			return av1::inspect(frame).is_some();
		}
		self != Self::H265
			|| self
				.nals(frame)
				.filter(|nal| (nal[0] >> 1) & 63 == 33)
				.all(hevc::bounded_sps)
	}
	pub(crate) fn nals(self, frame: &[u8]) -> impl Iterator<Item = &[u8]> {
		let mut at = 0;
		std::iter::from_fn(move || {
			while let Some((start, size)) = annex_b_start_code(frame, at) {
				let nal = start + size;
				at = annex_b_start_code(frame, nal).map_or(frame.len(), |(end, _)| end);
				if at - nal >= if self == Self::H265 { 2 } else { 1 } {
					return Some(&frame[nal..at]);
				}
			}
			None
		})
	}
}

/// MSB-first bit reader over a borrowed byte slice, optionally truncated to a bit-exact length
/// (for unaligned H.264/HEVC RBSP slices stripped of trailing stop-one padding).
pub(crate) struct Bits<'a> {
	data: &'a [u8],
	at: usize,
	len: usize,
}

impl<'a> Bits<'a> {
	/// Wraps every bit in `data`, returning `None` if `data.len() * 8` would overflow `usize`.
	pub(crate) fn new(data: &'a [u8]) -> Option<Self> {
		let len = data.len().checked_mul(8)?;
		Some(Self { data, at: 0, len })
	}

	/// Wraps RBSP bytes truncated immediately before the final `rbsp_stop_one_bit` and trailing zero bits.
	pub(crate) fn from_rbsp(data: &'a [u8]) -> Option<Self> {
		let last = data.iter().rposition(|&byte| byte != 0)?;
		let trailing_zeros = data[last].trailing_zeros() as usize;
		let len = last.checked_mul(8)?.checked_add(7 - trailing_zeros)?;
		Some(Self { data, at: 0, len })
	}

	pub(crate) fn pos(&self) -> usize {
		self.at
	}

	pub(crate) fn is_exhausted(&self) -> bool {
		self.at == self.len
	}

	pub(crate) fn skip(&mut self, count: usize) -> Option<()> {
		if count > self.len - self.at {
			return None;
		}
		self.at += count;
		Some(())
	}

	pub(crate) fn read(&mut self, count: usize) -> Option<u32> {
		if count > 32 || count > self.len - self.at {
			return None;
		}
		let mut value = 0u32;
		for _ in 0..count {
			let bit = (self.data[self.at / 8] >> (7 - self.at % 8)) & 1;
			value = (value << 1) | u32::from(bit);
			self.at += 1;
		}
		Some(value)
	}

	pub(crate) fn flag(&mut self) -> Option<bool> {
		self.read(1).map(|bit| bit != 0)
	}

	/// Unsigned Exp-Golomb code `ue(v)` (H.264 / HEVC).
	pub(crate) fn ue(&mut self) -> Option<u32> {
		let mut zeros = 0;
		while !self.flag()? {
			zeros += 1;
			if zeros > 31 {
				return None;
			}
		}
		((1u32 << zeros) - 1).checked_add(self.read(zeros)?)
	}

	/// Signed Exp-Golomb code `se(v)` (H.264).
	pub(crate) fn se(&mut self) -> Option<i64> {
		let code = i64::from(self.ue()?);
		Some(if code & 1 == 0 {
			-(code / 2)
		} else {
			(code + 1) / 2
		})
	}

	/// Variable-length unsigned integer `uvlc()` (AV1 4.10.3), skipped without returning value.
	pub(crate) fn uvlc(&mut self) -> Option<()> {
		let mut zeros = 0;
		while !self.flag()? {
			zeros += 1;
			if zeros >= 32 {
				return Some(());
			}
		}
		self.skip(zeros)
	}
}

/// Finds the next Annex-B 4-byte (`00 00 00 01`) or 3-byte (`00 00 01`) start code at or after `at`.
pub(crate) fn annex_b_start_code(frame: &[u8], mut at: usize) -> Option<(usize, usize)> {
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AnnexBError {
	TooMany,
	NotAnnexB,
}

/// Scans an Annex-B frame starting at offset 0 into `(start_code_offset, nal_start_offset)` pairs.
pub(crate) fn scan_annex_b(
	frame: &[u8],
	max_nals: usize,
) -> Result<Vec<(usize, usize)>, AnnexBError> {
	let mut starts = Vec::new();
	let mut at = 0;
	while let Some((start, size)) = annex_b_start_code(frame, at) {
		if starts.len() >= max_nals {
			return Err(AnnexBError::TooMany);
		}
		starts.push((start, start + size));
		at = start + size;
	}
	if starts.first().is_none_or(|&(start, _)| start != 0) {
		return Err(AnnexBError::NotAnnexB);
	}
	Ok(starts)
}

/// Prevents `Vec`'s 2x growth from overshooting `max_bytes` while capping reallocation to a single
/// `reserve_exact` once capacity exceeds `max_bytes / 2`.
pub(crate) fn reserve_bounded(buf: &mut Vec<u8>, additional: usize, max_bytes: usize) {
	let required = buf.len().saturating_add(additional);
	if required <= max_bytes
		&& required > buf.capacity()
		&& buf.capacity().saturating_mul(2) > max_bytes
	{
		buf.reserve_exact(max_bytes - buf.len());
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn truncated_hevc_parameter_sets_cannot_read_into_following_nals() {
		let frame = [0, 0, 0, 1, 66, 1, 0, 0, 0, 1, 38, 1, 7, 7];
		let nals: Vec<_> = Codec::H265.nals(&frame).collect();
		assert_eq!(nals, [&[66, 1][..], &[38, 1, 7, 7]]);
		assert!(!Codec::H265.bounded_parameters(&frame));
		assert!(!Codec::H265.has_parameter_sets(&frame));
		assert!(Codec::H265.is_keyframe(&frame));
	}

	#[test]
	fn bits_reads_exp_golomb_uvlc_and_rbsp_stop_boundaries() {
		// 0b1010_0100: bits 0..5 before trailing stop-one bit at index 5 are 1, 0, 1, 0, 0.
		let mut rbsp = Bits::from_rbsp(&[0b1010_0100]).unwrap();
		assert_eq!(rbsp.read(3), Some(0b101));
		assert_eq!(rbsp.pos(), 3);
		assert_eq!(rbsp.read(2), Some(0));
		assert!(rbsp.is_exhausted());
		assert_eq!(rbsp.read(1), None);
		assert!(Bits::from_rbsp(&[0, 0]).is_none());

		// Exp-Golomb: ue(0)=1, ue(1)=010, ue(2)=011, se(-1)=ue(2)=011, se(2)=ue(3)=00100.
		// Bits: 1 | 010 | 011 | 00100 | 0000 (16 bits = 0b1010_0110, 0b0100_0000).
		let mut golomb = Bits::new(&[0b1010_0110, 0b0100_0000]).unwrap();
		assert_eq!(golomb.ue(), Some(0));
		assert_eq!(golomb.ue(), Some(1));
		assert_eq!(golomb.se(), Some(-1));
		assert_eq!(golomb.se(), Some(2));
		assert_eq!(golomb.skip(4), Some(()));
		assert!(golomb.is_exhausted());
		assert_eq!(golomb.skip(1), None);

		// Reject >32-bit reads and >31 leading zeros in ue(v).
		let mut zeros = Bits::new(&[0; 5]).unwrap();
		assert_eq!(zeros.read(33), None);
		assert_eq!(zeros.ue(), None);

		// AV1 uvlc(): >=32 leading zeros returns Some(()) without reading extra bits.
		let mut uvlc_max = Bits::new(&[0; 4]).unwrap();
		assert_eq!(uvlc_max.uvlc(), Some(()));
		// Truncated uvlc value fails cleanly.
		let mut uvlc_short = Bits::new(&[0b0010_0000]).unwrap();
		assert_eq!(uvlc_short.skip(5), Some(()));
		let mut uvlc_truncated = Bits::from_rbsp(&[0b0010_1000]).unwrap();
		assert_eq!(uvlc_truncated.uvlc(), None);
	}

	#[test]
	fn annex_b_scanner_enforces_leading_start_code_and_nal_limit() {
		let frame = [0, 0, 0, 1, 0x67, 1, 0, 0, 1, 0x68, 2];
		assert_eq!(scan_annex_b(&frame, 2), Ok(vec![(0, 4), (6, 9)]));
		assert_eq!(scan_annex_b(&frame, 1), Err(AnnexBError::TooMany));
		assert_eq!(
			scan_annex_b(&[1, 0, 0, 1, 0x67], 4),
			Err(AnnexBError::NotAnnexB)
		);
		assert_eq!(scan_annex_b(&[], 4), Err(AnnexBError::NotAnnexB));
	}

	#[test]
	fn reserve_bounded_caps_capacity_at_limit() {
		const LIMIT: usize = 4096;
		let mut buf = Vec::with_capacity(2500);
		buf.resize(2500, 1);
		reserve_bounded(&mut buf, 1000, LIMIT);
		buf.extend_from_slice(&[2; 1000]);
		assert_eq!(buf.len(), 3500);
		assert!(buf.capacity() <= LIMIT);
	}
}
