//! Small Annex-B H.264 packetizer for a single Go Live video stream.
use std::{collections::VecDeque, time::Duration};
use tokio::time::Instant;

const MTU: usize = 1200;
const RTP_HEADER: usize = 12;
// XChaCha20-Poly1305 tag plus the rtpsize nonce trailer.
const TRANSPORT_OVERHEAD: usize = 20;
// Reserve the original sequence number added by RFC 4588 retransmission.
const MAX_PAYLOAD: usize = MTU - RTP_HEADER - TRANSPORT_OVERHEAD - 2;
pub(crate) const MAX_FRAGMENTS: usize = 2048;
const MAX_DAVE_FRAME: usize = 2 * 1024 * 1024 + 64 * 1024;

pub(crate) struct Packet {
	pub header: [u8; RTP_HEADER],
	pub payload: Vec<u8>,
}

/// libwebrtc's default: the pacer drains at 2.5x the encoder target, so an average frame
/// leaves in well under its frame interval while keyframes still avoid a line-rate burst.
const PACING_FACTOR: f64 = 2.5;
/// Longest sleep the pacer accounts for. A coarse OS timer (Windows' 15.6 ms default tick)
/// or a delayed task sends proportionally more on its next wake instead of losing frames.
const MAX_CATCH_UP: Duration = Duration::from_millis(100);
/// Budget a fresh access unit may send before the first pacing sleep.
const INITIAL_BURST: f64 = (4 * MTU) as f64;

/// One bounded access unit, paced by elapsed time against the encoder target.
pub(crate) struct Pacer {
	packets: std::vec::IntoIter<Packet>,
	credit: f64,
	repair_credit: f64,
	updated: Instant,
	progress: Instant,
	pub deadline: Instant,
}
impl Pacer {
	pub fn new() -> Self {
		Self {
			packets: Vec::new().into_iter(),
			credit: INITIAL_BURST,
			repair_credit: 0.0,
			updated: Instant::now(),
			progress: Instant::now(),
			deadline: Instant::now(),
		}
	}
	pub fn is_empty(&self) -> bool {
		self.packets.len() == 0
	}
	pub fn clear(&mut self) {
		self.packets = Vec::new().into_iter();
	}
	pub fn stale(&self, now: Instant) -> bool {
		!self.is_empty() && now.duration_since(self.progress) >= Duration::from_millis(500)
	}
	pub fn queue(&mut self, packets: Vec<Packet>, now: Instant) {
		// Idle time is not banked into a burst; only the small initial allowance carries over.
		self.credit = self.credit.min(INITIAL_BURST);
		self.updated = now;
		self.packets = packets.into_iter();
		self.deadline = now;
		self.progress = now;
	}
	fn refill(&mut self, now: Instant, bitrate: u32) {
		let elapsed = now
			.saturating_duration_since(self.updated)
			.min(MAX_CATCH_UP)
			.as_secs_f64();
		self.updated = now;
		let target = f64::from(bitrate) / 8.0;
		let added = elapsed * target * PACING_FACTOR;
		// Keep a 5 ms bucket on precise timers; a longer wake may spend what it accrued.
		let limit = (target * PACING_FACTOR * 0.005)
			.max(INITIAL_BURST)
			.max(added);
		self.credit = (self.credit + added).min(limit);
		self.repair_credit = (self.repair_credit + elapsed * target * 0.20).min((2 * MTU) as f64);
	}
	pub fn can_repair(&mut self, now: Instant, bitrate: u32) -> bool {
		self.refill(now, bitrate);
		self.credit >= MTU as f64 && self.repair_credit >= MTU as f64
	}
	pub fn charge_repair(&mut self, payload_len: usize) {
		let bytes = (RTP_HEADER + payload_len + TRANSPORT_OVERHEAD) as f64;
		self.credit = (self.credit - bytes).max(0.0);
		self.repair_credit = (self.repair_credit - bytes).max(0.0);
	}
	pub fn next_batch(&mut self, now: Instant, bitrate: u32) -> impl Iterator<Item = Packet> + '_ {
		self.refill(now, bitrate);
		let mut count = 0;
		let mut shortfall = 0.0;
		for packet in self.packets.as_slice() {
			let bytes = (RTP_HEADER + packet.payload.len() + TRANSPORT_OVERHEAD) as f64;
			if bytes > self.credit {
				shortfall = bytes - self.credit;
				break;
			}
			self.credit -= bytes;
			count += 1;
		}
		// Sleep until the next media packet, or else a pending repair, is affordable.
		let target = f64::from(bitrate.max(1)) / 8.0;
		let wait = if count < self.packets.len() {
			shortfall / (target * PACING_FACTOR)
		} else {
			((MTU as f64 - self.repair_credit) / (target * 0.20))
				.max((MTU as f64 - self.credit) / (target * PACING_FACTOR))
				.max(0.0)
		};
		self.deadline = now + Duration::from_secs_f64(wait.min(0.1)).max(Duration::from_millis(1));
		// A large IDR at a reduced bitrate needs time to drain. Only a lack of
		// progress expires it, otherwise every replacement IDR could be cut off too.
		if count > 0 {
			self.progress = now;
		}
		self.packets.by_ref().take(count)
	}
}

/// Starting target. At 1080p60, 6 Mb/s already shows visible blocks in motion.
const INITIAL_RATE: u32 = 8_000_000;
/// Loss (of 256) that calls for a lower rate, and the loss that cannot wait. Below the first,
/// retransmission repairs the picture; Wi-Fi and VPN paths lose a few percent at any rate, so
/// cutting for that only ruins the picture.
const CONGESTED_LOSS: u8 = 26;
const SEVERE_LOSS: u8 = 51;
/// Loss (of 256) below which the rate may grow.
const HEALTHY_LOSS: u8 = 13;

/// Conservative loss-based control with REMB ceiling, hysteresis cooldown, and smooth recovery.
pub(crate) struct Rate {
	pub target: u32,
	maximum: u32,
	at: Instant,
	last_congestion: Instant,
	last_loss_cut: Option<Instant>,
	loss: Option<u8>,
	limit: Option<(u32, Instant)>,
	estimate: Option<u32>,
}
impl Rate {
	pub fn new(maximum: u32, now: Instant) -> Self {
		// Avoid blasting 16 Mb/s on frame 1 before path capacity is proven; start at up to
		// 8 Mb/s and ramp smoothly to the configured ceiling within seconds when healthy.
		let initial = maximum.min(INITIAL_RATE);
		Self {
			target: initial,
			maximum,
			at: now,
			last_congestion: now,
			last_loss_cut: None,
			loss: None,
			limit: None,
			estimate: None,
		}
	}
	/// The stream now carries another picture size or frame rate.
	pub fn set_maximum(&mut self, maximum: u32) {
		// Keep what the path has proven; only a bigger picture may start higher.
		self.target = if maximum > self.maximum {
			self.target.max(maximum.min(INITIAL_RATE))
		} else {
			self.target.min(maximum)
		};
		self.maximum = maximum;
	}
	pub fn observe(&mut self, loss: Option<u8>, estimate: Option<u32>) {
		if let Some(loss) = loss {
			self.loss = Some(self.loss.map_or(loss, |old| old.max(loss)));
		}
		if let Some(estimate) = estimate {
			// REMB describes the wire rate; leave 10% room for RTP/AEAD and bounded repairs.
			let estimate = (u64::from(estimate) * 9 / 10) as u32;
			self.estimate = Some(self.estimate.map_or(estimate, |old| old.min(estimate)));
		}
	}
	pub fn tick(&mut self, now: Instant) -> Option<u32> {
		if now.duration_since(self.at) < Duration::from_secs(1) {
			return None;
		}
		self.at = now;
		let loss = self.loss.take();
		let estimate = self.estimate.take();
		if let Some(estimate) = estimate {
			self.limit = Some((estimate, now));
		}
		let floor = (self.maximum / 12).max(500_000).min(self.maximum);
		// Smoothly relax a stale REMB ceiling (>5 s without fresh REMB) by +25%/s toward
		// `maximum` instead of jumping abruptly from a low ceiling straight to 16 Mb/s.
		let ceiling = match self.limit {
			Some((limit, at)) if now.duration_since(at) < Duration::from_secs(5) => {
				limit.clamp(floor, self.maximum)
			}
			Some((limit, at)) => {
				let relaxed = limit
					.saturating_add((limit / 4).max(250_000))
					.clamp(floor, self.maximum);
				if relaxed >= self.maximum {
					self.limit = None;
					self.maximum
				} else {
					self.limit = Some((relaxed, at));
					relaxed
				}
			}
			None => self.maximum,
		};
		let remb_target = self.target.min(ceiling);
		// Fraction lost is /256. Take `min(remb_ceiling, loss_reduced)` instead of stacking
		// REMB and loss multiplicatively, and apply a 2 s cooldown between moderate loss cuts
		// so a single transient packet burst does not double-cut or oscillate bitrate.
		let mut target = remb_target;
		if let Some(loss_val) = loss.filter(|loss| *loss >= CONGESTED_LOSS) {
			let severe = loss_val >= SEVERE_LOSS;
			let cooldown_elapsed = self
				.last_loss_cut
				.is_none_or(|at| now.duration_since(at) >= Duration::from_secs(2));
			if severe || cooldown_elapsed {
				// Reduce by half the loss, as libwebrtc does: 10% loss costs 5%, 40% costs 20%.
				let loss_reduced =
					(u64::from(self.target) * (512 - u64::from(loss_val)) / 512) as u32;
				target = remb_target.min(loss_reduced);
				self.last_loss_cut = Some(now);
			}
			self.last_congestion = now;
		} else if remb_target < self.target.saturating_mul(19) / 20 {
			// Only treat a material (>5%) REMB drop as congestion; ignore minor jitter.
			self.last_congestion = now;
		} else if (loss.is_some_and(|loss| loss < HEALTHY_LOSS)
			|| (loss.is_none() && estimate.is_some()))
			&& now.duration_since(self.last_congestion) >= Duration::from_secs(2)
		{
			let step = if self.last_loss_cut.is_none() && self.limit.is_none() {
				(target / 4).max(400_000)
			} else {
				(target / 6).max(250_000)
			};
			target = target.saturating_add(step).min(ceiling);
		} else if loss.is_none()
			&& estimate.is_none()
			&& now.duration_since(self.last_congestion) >= Duration::from_secs(3)
		{
			target = target
				.saturating_add((target / 6).max(250_000))
				.min(ceiling);
		}
		target = target.clamp(floor, self.maximum);
		if target == self.target {
			return None;
		}
		self.target = target;
		Some(target)
	}
}

const HISTORY_PACKETS: usize = 2048;
const HISTORY_BYTES: usize = 2 * 1024 * 1024;
const HISTORY_AGE: Duration = Duration::from_secs(1);
struct Sent {
	packet: Packet,
	at: Instant,
	retries: u8,
	last_retry: Option<Instant>,
}
impl Sent {
	fn bytes(&self) -> usize {
		std::mem::size_of::<Self>() + self.packet.payload.capacity()
	}
}

/// DAVE ciphertext only, cleared across every encryption transition.
#[derive(Default)]
pub(crate) struct History {
	packets: VecDeque<Sent>,
	bytes: usize,
	pending: VecDeque<u16>,
}
impl History {
	pub fn clear(&mut self) {
		self.packets.clear();
		self.pending.clear();
		self.bytes = 0;
	}
	pub fn expire(&mut self, now: Instant) {
		while self
			.packets
			.front()
			.is_some_and(|sent| now.duration_since(sent.at) >= HISTORY_AGE)
		{
			self.bytes -= self.packets.pop_front().unwrap().bytes();
		}
		if self.packets.is_empty() {
			self.pending.clear();
		}
	}
	pub fn remember(&mut self, packet: Packet, now: Instant) {
		self.expire(now);
		let sent = Sent {
			packet,
			at: now,
			retries: 0,
			last_retry: None,
		};
		let bytes = sent.bytes();
		if bytes > HISTORY_BYTES {
			return;
		}
		while self.packets.len() >= HISTORY_PACKETS || self.bytes + bytes > HISTORY_BYTES {
			self.bytes -= self.packets.pop_front().unwrap().bytes();
		}
		self.bytes += bytes;
		self.packets.push_back(sent);
	}
	fn find_index(&self, seq: u16) -> Option<usize> {
		let front = self.packets.front()?;
		let first = u16::from_be_bytes([front.packet.header[2], front.packet.header[3]]);
		let offset = usize::from(seq.wrapping_sub(first));
		if let Some(sent) = self.packets.get(offset)
			&& sent.packet.header[2..4] == seq.to_be_bytes()
		{
			return Some(offset);
		}
		self.packets
			.iter()
			.position(|sent| sent.packet.header[2..4] == seq.to_be_bytes())
	}
	/// A cache miss needs an IDR instead of resending media outside the repair window.
	pub fn request(&mut self, sequences: &[u16], now: Instant) -> bool {
		self.expire(now);
		let mut missing = false;
		for &seq in sequences.iter().take(128) {
			let Some(index) = self.find_index(seq) else {
				missing = true;
				continue;
			};
			let sent = &self.packets[index];
			if sent.retries >= 2 {
				missing = true;
				continue;
			}
			if self.pending.len() < 128
				&& !self.pending.contains(&seq)
				&& sent
					.last_retry
					.is_none_or(|at| now.duration_since(at) >= Duration::from_millis(50))
			{
				self.pending.push_back(seq);
			}
		}
		missing
	}
	pub fn has_pending(&self) -> bool {
		!self.pending.is_empty()
	}
	pub fn repair(&mut self, ssrc: u32, sequence: &mut u16, now: Instant) -> Option<Packet> {
		self.expire(now);
		if ssrc == 0 {
			return None;
		}
		// Drain stale requests in this bounded pass, rather than charging an MTU
		// of repair budget for each one and blocking newer useful retransmissions.
		while let Some(seq) = self.pending.pop_front() {
			let Some(index) = self.find_index(seq) else {
				continue;
			};
			let sent = &mut self.packets[index];
			if sent.retries >= 2 {
				continue;
			}
			sent.retries += 1;
			sent.last_retry = Some(now);
			let mut header = sent.packet.header;
			header[1] = (header[1] & 0x80) | 102;
			header[2..4].copy_from_slice(&sequence.to_be_bytes());
			header[8..12].copy_from_slice(&ssrc.to_be_bytes());
			*sequence = sequence.wrapping_add(1);
			let mut payload = Vec::with_capacity(sent.packet.payload.len() + 2);
			payload.extend_from_slice(&seq.to_be_bytes());
			payload.extend_from_slice(&sent.packet.payload);
			return Some(Packet { header, payload });
		}
		None
	}
}

/// Packetize an already DAVE-encrypted Annex-B H.264 frame as RFC 6184 NAL/FU-A RTP.
pub(crate) fn packetize(
	frame: &[u8],
	sequence: &mut u16,
	timestamp: u32,
	ssrc: u32,
) -> Result<Vec<Packet>, &'static str> {
	if frame.len() > MAX_DAVE_FRAME {
		return Err("DAVE H264 frame exceeds the sharing limit");
	}
	let nalus = nalus(frame)?;
	let mut packets = Vec::new();
	for (index, nalu) in nalus.iter().enumerate() {
		if nalu.is_empty() {
			continue;
		}
		let last_nalu = index + 1 == nalus.len();
		if nalu.len() <= MAX_PAYLOAD {
			push(
				&mut packets,
				sequence,
				timestamp,
				ssrc,
				nalu.to_vec(),
				last_nalu,
			)?;
			continue;
		}
		if nalu.len() < 2 {
			return Err("Invalid H264 NAL unit");
		}
		let indicator = (nalu[0] & 0xe0) | 28;
		let kind = nalu[0] & 0x1f;
		let mut offset = 1;
		while offset < nalu.len() {
			let take = (nalu.len() - offset).min(MAX_PAYLOAD - 2);
			let mut payload = Vec::with_capacity(take + 2);
			payload.push(indicator);
			payload.push(
				kind | if offset == 1 { 0x80 } else { 0 }
					| if offset + take == nalu.len() { 0x40 } else { 0 },
			);
			payload.extend_from_slice(&nalu[offset..offset + take]);
			let last = last_nalu && offset + take == nalu.len();
			push(&mut packets, sequence, timestamp, ssrc, payload, last)?;
			offset += take;
		}
	}
	if packets.is_empty() {
		return Err("H264 frame has no NAL units");
	}
	Ok(packets)
}

pub(crate) fn validate_source(frame: &[u8]) -> Result<(), &'static str> {
	if frame.len() > 2 * 1024 * 1024 {
		return Err("H264 frame exceeds the sharing limit");
	}
	nalus(frame).map(|_| ())
}

fn push(
	packets: &mut Vec<Packet>,
	sequence: &mut u16,
	timestamp: u32,
	ssrc: u32,
	payload: Vec<u8>,
	marker: bool,
) -> Result<(), &'static str> {
	if packets.len() == MAX_FRAGMENTS {
		return Err("H264 frame exceeds fragment limit");
	}
	let mut header = [0; RTP_HEADER];
	header[0] = 0x80;
	header[1] = 101 | u8::from(marker) << 7;
	header[2..4].copy_from_slice(&sequence.to_be_bytes());
	header[4..8].copy_from_slice(&timestamp.to_be_bytes());
	header[8..12].copy_from_slice(&ssrc.to_be_bytes());
	*sequence = sequence.wrapping_add(1);
	packets.push(Packet { header, payload });
	Ok(())
}

fn nalus(frame: &[u8]) -> Result<Vec<&[u8]>, &'static str> {
	let starts =
		crate::video_codec::scan_annex_b(frame, MAX_FRAGMENTS).map_err(|err| match err {
			crate::video_codec::AnnexBError::TooMany => "H264 frame exceeds fragment limit",
			crate::video_codec::AnnexBError::NotAnnexB => "H264 frame is not Annex-B",
		})?;
	let mut out = Vec::with_capacity(starts.len());
	for (index, &(_, nal_start)) in starts.iter().enumerate() {
		let end = starts.get(index + 1).map_or(frame.len(), |next| next.0);
		if nal_start >= end {
			return Err("H264 frame contains an empty NAL unit");
		}
		out.push(&frame[nal_start..end]);
	}
	Ok(out)
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{crypto::Dave, test_mls::Delivery};

	fn depacketize(packets: &[Packet]) -> Vec<u8> {
		let mut frame = Vec::new();
		let mut fragmented = false;
		for packet in packets {
			if packet.payload[0] & 0x1f == 28 {
				if packet.payload[1] & 0x80 != 0 {
					assert!(!fragmented);
					frame.extend([0, 0, 0, 1]);
					frame.push((packet.payload[0] & 0xe0) | (packet.payload[1] & 0x1f));
					fragmented = true;
				} else {
					assert!(fragmented);
				}
				frame.extend_from_slice(&packet.payload[2..]);
				if packet.payload[1] & 0x40 != 0 {
					fragmented = false;
				}
			} else {
				assert!(!fragmented);
				frame.extend([0, 0, 0, 1]);
				frame.extend_from_slice(&packet.payload);
			}
		}
		assert!(!fragmented);
		frame
	}
	#[test]
	fn fragments_annex_b_h264_with_a_final_marker() {
		assert!(validate_source(&[0, 0, 0, 1, 0x65, 1, 0, 0, 1]).is_err());
		let mut frame = vec![0, 0, 0, 1, 0x65];
		frame.resize(frame.len() + MAX_PAYLOAD * 2, 7);
		frame.extend([0, 0, 1, 0x41, 9]);
		let mut sequence = 7;
		let packets = packetize(&frame, &mut sequence, 90_000, 11).unwrap();
		assert!(packets.len() > 2 && packets.len() <= MAX_FRAGMENTS);
		assert!(
			packets[..packets.len() - 1]
				.iter()
				.all(|packet| packet.header[1] & 0x80 == 0)
		);
		assert_eq!(packets.last().unwrap().header[1], 101 | 0x80);
		assert!(
			packets
				.iter()
				.all(
					|packet| packet.header.len() + packet.payload.len() + TRANSPORT_OVERHEAD <= MTU
				)
		);
		assert_eq!(packets[0].payload[0] & 0x1f, 28);
		assert_ne!(packets[0].payload[1] & 0x80, 0);
		let mut rebuilt = Vec::new();
		for packet in packets
			.iter()
			.take_while(|packet| packet.payload[0] & 0x1f == 28)
		{
			if packet.payload[1] & 0x80 != 0 {
				rebuilt.push((packet.payload[0] & 0xe0) | (packet.payload[1] & 0x1f));
			}
			rebuilt.extend_from_slice(&packet.payload[2..]);
		}
		assert_eq!(rebuilt, frame[4..5 + MAX_PAYLOAD * 2]);
	}
	#[test]
	fn dave_h264_ciphertext_packetizes_without_extra_start_codes() {
		let server = Delivery::new();
		let mut alice = Dave::new(1, Some(2), 3).unwrap();
		let mut bob = Dave::new(2, Some(1), 3).unwrap();
		alice.session.set_external_sender(&server.external).unwrap();
		bob.session.set_external_sender(&server.external).unwrap();
		let (commit, welcome) = server.add(&mut alice, &bob.key_package().unwrap());
		let mut committed = vec![0, 5];
		committed.extend(commit);
		let mut welcomed = vec![0, 5];
		welcomed.extend(welcome);
		assert_eq!(alice.group_changed(29, &committed).unwrap(), 5);
		assert_eq!(bob.group_changed(30, &welcomed).unwrap(), 5);
		alice.execute(5).unwrap();
		bob.execute(5).unwrap();

		let mut original = vec![0, 0, 0, 1, 0x67, 0x64, 0, 0x1f, 0xac, 0xd9, 0x40];
		original.extend([0, 0, 0, 1, 0x65, 0x88]);
		original.resize(original.len() + MAX_PAYLOAD * 2, 7);
		let encrypted = alice
			.session
			.encrypt(davey::MediaType::VIDEO, davey::Codec::H264, &original)
			.unwrap()
			.into_owned();
		assert_eq!(nalus(&encrypted).unwrap().len(), 2);
		let mut sequence = 0;
		let packets = packetize(&encrypted, &mut sequence, 90_000, 11).unwrap();
		let restored = depacketize(&packets);
		assert_eq!(restored, encrypted);
		assert_eq!(
			bob.session
				.decrypt(1, davey::MediaType::VIDEO, &restored)
				.unwrap(),
			original
		);
	}
	#[test]
	fn rate_control_avoids_double_penalty_applies_hysteresis_and_recovers_smoothly() {
		let start = Instant::now();
		let mut rate = Rate::new(16_000_000, start);
		assert_eq!(rate.target, 8_000_000);

		// Simultaneous REMB (4_000_000 -> 3_600_000 ceiling) and a loss cut must take the lower
		// of the two instead of stacking them.
		rate.observe(Some(30), Some(4_000_000));
		assert_eq!(rate.tick(start + Duration::from_secs(1)), Some(3_600_000));

		// Lingering moderate loss on the immediately following 1 s tick is absorbed by the 2 s
		// cooldown so a single packet burst does not double-cut bitrate.
		rate.observe(Some(30), None);
		assert_eq!(rate.tick(start + Duration::from_secs(2)), None);
		assert_eq!(rate.target, 3_600_000);

		// Healthy feedback recovers smoothly after 2 s without congestion, staying within REMB ceiling.
		for sec in 3..=6u64 {
			rate.observe(Some(0), Some(6_000_000));
			let _ = rate.tick(start + Duration::from_secs(sec));
		}
		assert!(rate.target > 3_600_000 && rate.target <= 5_400_000);

		// After REMB goes silent for >5 s, the stale ceiling relaxes smoothly (+25%/s) toward max
		// rather than snapping straight to 16_000_000.
		let before_relax = rate.target;
		for sec in 7..=14u64 {
			let _ = rate.tick(start + Duration::from_secs(sec));
		}
		assert!(rate.target > before_relax && rate.target < 16_000_000);
		for sec in 15..=30u64 {
			let _ = rate.tick(start + Duration::from_secs(sec));
		}
		assert_eq!(rate.target, 16_000_000);

		// A steady few percent of loss, normal on Wi-Fi or a VPN, never erodes the picture.
		for sec in 31..=60u64 {
			rate.observe(Some(18), None);
			assert_eq!(rate.tick(start + Duration::from_secs(sec)), None);
		}
		// Real congestion does lower it, down to a floor that suits the picture size.
		for sec in 61..=120u64 {
			rate.observe(Some(120), None);
			let _ = rate.tick(start + Duration::from_secs(sec));
		}
		assert_eq!(rate.target, 16_000_000 / 12);
		// Another picture size keeps the proven rate within its own ceiling.
		rate.target = 12_000_000;
		rate.set_maximum(4_000_000);
		assert_eq!(rate.target, 4_000_000);
		rate.set_maximum(16_000_000);
		assert_eq!(rate.target, 8_000_000);

		// History O(1) lookup handles u16 sequence wraparound cleanly.
		let mut history = History::default();
		for seq in [65_534u16, 65_535, 0, 1] {
			let mut header = [0u8; RTP_HEADER];
			header[2..4].copy_from_slice(&seq.to_be_bytes());
			history.remember(
				Packet {
					header,
					payload: vec![seq as u8],
				},
				start,
			);
		}
		assert!(!history.request(&[65_535, 0], start));
		let mut rtx_seq = 10u16;
		let first = history.repair(99, &mut rtx_seq, start).unwrap();
		assert_eq!(&first.payload[..2], &65_535u16.to_be_bytes());
		let second = history.repair(99, &mut rtx_seq, start).unwrap();
		assert_eq!(&second.payload[..2], &0u16.to_be_bytes());
	}
}
