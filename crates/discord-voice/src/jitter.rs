//! Bounded adaptive jitter buffer (40–120 ms) with Opus in-band FEC lookahead
//! and graceful drift/reorder handling for 2.5–120 ms Opus packets.

/// Maximum compressed packets retained per speaker (`16 * 1275 B <= 20.4 KiB`).
const SLOTS: usize = 16;
/// Lower bound on adaptive playout delay (`2 * 20 ms = 40 ms`). One frame leaves nothing for
/// the 20 ms playout tick itself, so ordinary scheduling made voices crackle.
const MIN_TARGET_FRAMES: u8 = 2;
/// Initial playout delay before the network stabilizes (`2 * 20 ms = 40 ms`).
const DEFAULT_TARGET_FRAMES: u8 = 2;
/// Upper bound on adaptive playout delay (`6 * 20 ms = 120 ms`).
const MAX_TARGET_FRAMES: u8 = 6;
/// Maximum consecutive concealed packets before advancing to the earliest queued packet.
const MAX_PLC_STREAK: u8 = 3;
/// Sequence jump large enough to treat as a stream discontinuity rather than burst/drift.
const FAR_JUMP_THRESHOLD: u16 = (SLOTS as u16) * 4;
/// Clean in-order frames required per 1-frame step down during slow jitter release (~1 s).
const STEADY_RELEASE_FRAMES: u16 = 50;
/// Sustained ticks above the queue ceiling before trimming 1 excess frame for clock drift.
const DRIFT_TRIM_STREAK: u8 = 8;

/// Outcome of advancing one packet slot in [`Jitter`].
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PopResult<'a> {
	/// Expected packet `N` arrived and is removed from the buffer.
	Packet(Vec<u8>),
	/// Packet `N` is missing, but packet `N+1` is already queued and can recover `N`
	/// via Opus in-band FEC (`decode_float(next, ..., true)`). Packet `N+1` stays queued.
	Fec(&'a [u8]),
	/// Packet `N` is missing and `N+1` is unavailable; run blind Opus PLC.
	Missing,
	/// Buffer is priming or idle.
	Empty,
}

pub(crate) struct Jitter {
	packets: Vec<(u16, Vec<u8>)>,
	next: Option<u16>,
	highest: Option<u16>,
	wait: u8,
	missing: u8,
	/// Smoothed jitter estimate in 20 ms frames (fast attack, slow release).
	jitter_frames: f32,
	/// Current adaptive playout delay target in 20 ms frames (`[2, 6]` = 40–120 ms).
	target_frames: u8,
	/// Consecutive clean in-order packets popped without late/missing events.
	steady_frames: u16,
	/// Monotonic playout step counter for arrival-burst jitter estimation.
	tick: u64,
	/// Last `(sequence, tick)` pushed for inter-arrival variation measurement.
	last_push: Option<(u16, u64)>,
	/// Consecutive 20 ms ticks with sustained excess queue depth (mild clock drift).
	excess_streak: u8,
}

impl Default for Jitter {
	fn default() -> Self {
		Self {
			packets: Vec::new(),
			next: None,
			highest: None,
			wait: 0,
			missing: 0,
			jitter_frames: f32::from(DEFAULT_TARGET_FRAMES - 1),
			target_frames: DEFAULT_TARGET_FRAMES,
			steady_frames: 0,
			tick: 0,
			last_push: None,
			excess_streak: 0,
		}
	}
}

impl Jitter {
	pub fn clear(&mut self) {
		*self = Self::default();
	}

	/// Clears queued stream state on idle silence while preserving the learned adaptive target.
	fn clear_stream(&mut self) {
		self.packets.clear();
		self.next = None;
		self.highest = None;
		self.wait = 0;
		self.missing = 0;
		self.last_push = None;
		self.excess_streak = 0;
	}

	/// Current adaptive playout target in 20 ms frame units (`2..=6`).
	#[cfg(test)]
	pub fn target_frames(&self) -> u8 {
		self.target_frames
	}

	/// Current adaptive playout target in milliseconds (`40..=120`).
	#[cfg(test)]
	pub fn target_delay_ms(&self) -> u16 {
		u16::from(self.target_frames) * 20
	}

	fn record_jitter_spike(&mut self, frames: f32) {
		let clamped = frames.clamp(0.0, f32::from(MAX_TARGET_FRAMES));
		// Fast attack: immediately raise the envelope on late/reordered/bursty packets.
		if clamped > self.jitter_frames {
			self.jitter_frames = clamped;
		} else {
			self.jitter_frames += (clamped - self.jitter_frames) * 0.25;
		}
		self.steady_frames = 0;
		let desired = (self.jitter_frames.ceil() as u8)
			.saturating_add(1)
			.clamp(MIN_TARGET_FRAMES, MAX_TARGET_FRAMES);
		if desired > self.target_frames {
			self.target_frames = desired;
		}
	}

	fn record_steady_frame(&mut self) {
		self.steady_frames = self.steady_frames.saturating_add(1);
		// Slow release (`1/32` frame per clean 20 ms frame, exact in IEEE-754): steps down
		// at most 1 frame per second of clean in-order playout.
		self.jitter_frames = (self.jitter_frames - 0.03125).max(0.0);
		if self.steady_frames >= STEADY_RELEASE_FRAMES {
			let desired =
				(self.jitter_frames.ceil() as u8).clamp(MIN_TARGET_FRAMES, MAX_TARGET_FRAMES);
			if desired < self.target_frames {
				self.target_frames -= 1;
				self.steady_frames = 0;
			}
		}
	}

	pub fn push(&mut self, sequence: u16, opus: Vec<u8>) {
		if opus.len() > 1275 {
			return;
		}
		if self.next.is_none() {
			self.next = Some(sequence);
			self.highest = Some(sequence);
			self.wait = self.target_frames;
			self.missing = 0;
			self.excess_streak = 0;
			self.last_push = Some((sequence, self.tick));
			self.packets.push((sequence, opus));
			return;
		}
		let next = self.next.unwrap();
		let distance = sequence.wrapping_sub(next);
		if distance >= 32768 {
			// Packet arrived after playout already passed its sequence number.
			let lag = next.wrapping_sub(sequence);
			if lag <= SLOTS as u16 {
				self.record_jitter_spike(f32::from(lag) + 1.0);
			}
			return;
		}
		if let Some(highest) = self.highest {
			if sequence.wrapping_sub(highest) >= 32768 {
				let reorder = highest.wrapping_sub(sequence);
				if reorder <= SLOTS as u16 {
					self.record_jitter_spike(f32::from(reorder));
				}
			} else if sequence != highest {
				self.highest = Some(sequence);
			}
		} else {
			self.highest = Some(sequence);
		}
		if self.wait == 0
			&& let Some((last_seq, last_tick)) = self.last_push
		{
			let seq_delta = sequence.wrapping_sub(last_seq);
			if (1..=SLOTS as u16).contains(&seq_delta) {
				let tick_delta = self.tick.saturating_sub(last_tick);
				let arrival_delay = tick_delta.saturating_sub(u64::from(seq_delta));
				if (1..=SLOTS as u64).contains(&arrival_delay) {
					self.record_jitter_spike(arrival_delay as f32);
				}
			}
		}
		self.last_push = Some((sequence, self.tick));

		if distance >= FAR_JUMP_THRESHOLD {
			// Genuine far sequence discontinuity: re-anchor cleanly.
			self.packets.clear();
			self.next = Some(sequence);
			self.highest = Some(sequence);
			self.wait = self.target_frames;
			self.missing = 0;
			self.excess_streak = 0;
		} else if distance >= SLOTS as u16 {
			// Graceful resync: slide the window forward just enough to admit `sequence`
			// while preserving all newest valid packets already queued.
			let new_next = sequence.wrapping_sub((SLOTS - 1) as u16);
			self.packets
				.retain(|(id, _)| id.wrapping_sub(new_next) < SLOTS as u16);
			self.next = Some(new_next);
			self.missing = 0;
			self.excess_streak = 0;
		}
		if !self.packets.iter().any(|(id, _)| *id == sequence) {
			if self.packets.len() >= SLOTS {
				let cur_next = self.next.unwrap();
				if let Some((oldest, _)) = self
					.packets
					.iter()
					.enumerate()
					.min_by_key(|(_, (id, _))| id.wrapping_sub(cur_next))
				{
					self.packets.swap_remove(oldest);
				}
			}
			self.packets.push((sequence, opus));
		}
	}

	/// Advances one packet slot, returning the next packet, an in-band FEC lookahead slice
	/// from packet `N+1` when `N` is missing, blind PLC request, or `Empty` while priming/idle.
	pub fn pop_next(&mut self) -> PopResult<'_> {
		self.tick = self.tick.wrapping_add(1);
		if self.wait > 0 {
			// Short packets can fill the bounded window before priming finishes. Start before
			// the next arrival would slide the window past unplayed audio.
			if self.packets.len() < SLOTS {
				self.wait -= 1;
				return PopResult::Empty;
			}
			self.wait = 0;
		}
		let Some(next) = self.next else {
			return PopResult::Empty;
		};
		if let Some(index) = self.packets.iter().position(|(id, _)| *id == next) {
			self.next = Some(next.wrapping_add(1));
			self.missing = 0;
			self.record_steady_frame();
			return PopResult::Packet(self.packets.swap_remove(index).1);
		}
		self.next = Some(next.wrapping_add(1));
		self.missing += 1;
		if self.missing > MAX_PLC_STREAK {
			// Stop concealing the gap, but retain speech that already arrived after it.
			if let Some((index, (sequence, _))) = self
				.packets
				.iter()
				.enumerate()
				.min_by_key(|(_, (sequence, _))| sequence.wrapping_sub(next))
			{
				let sequence = *sequence;
				self.next = Some(sequence.wrapping_add(1));
				self.missing = 0;
				return PopResult::Packet(self.packets.swap_remove(index).1);
			}
			self.clear_stream();
			return PopResult::Empty;
		}
		// If packet N+1 is already buffered, recover lost packet N via Opus in-band FEC.
		let lookahead = next.wrapping_add(1);
		if let Some((_, opus)) = self.packets.iter().find(|(id, _)| *id == lookahead) {
			return PopResult::Fec(opus.as_slice());
		}
		PopResult::Missing
	}

	/// Smoothly trims a single excess queued packet when sustained clock drift keeps the
	/// buffer above its adaptive target ceiling, avoiding a full-buffer reset.
	pub fn trim_drift(&mut self, packet_samples: usize) {
		let packet_samples = packet_samples.clamp(120, 5760);
		let target_packets = (usize::from(self.target_frames) * 960)
			.div_ceil(packet_samples)
			.clamp(1, SLOTS - 1);
		let ceiling = (target_packets + 3).min(SLOTS - 1);
		if self.wait == 0 && self.packets.len() > ceiling {
			self.excess_streak = self.excess_streak.saturating_add(1);
			if self.excess_streak >= DRIFT_TRIM_STREAK {
				self.excess_streak = 0;
				if let Some(next) = self.next {
					if let Some(index) = self.packets.iter().position(|(id, _)| *id == next) {
						self.packets.swap_remove(index);
					}
					self.next = Some(next.wrapping_add(1));
				}
			}
		} else {
			self.excess_streak = 0;
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn burst_loss_preserves_buffered_recovery_and_resets_on_far_jump() {
		for first in [0u16, u16::MAX - 2] {
			let mut jitter = Jitter::default();
			jitter.push(first, vec![0]);
			for offset in [7, 5, 6] {
				jitter.push(first.wrapping_add(offset), vec![offset as u8]);
			}
			assert_eq!(jitter.pop_next(), PopResult::Empty);
			assert_eq!(jitter.pop_next(), PopResult::Empty);
			assert_eq!(jitter.pop_next(), PopResult::Packet(vec![0]));
			for _ in 0..3 {
				assert_eq!(jitter.pop_next(), PopResult::Missing);
			}
			for offset in [5, 6, 7] {
				assert_eq!(jitter.pop_next(), PopResult::Packet(vec![offset]));
			}
			for _ in 0..2 {
				assert_eq!(jitter.pop_next(), PopResult::Missing);
			}
			jitter.push(first.wrapping_add(100), vec![100]);
			assert_eq!(jitter.missing, 0);
			for _ in 0..jitter.target_frames() {
				assert_eq!(jitter.pop_next(), PopResult::Empty);
			}
			assert_eq!(jitter.pop_next(), PopResult::Packet(vec![100]));
		}
	}

	#[test]
	fn bounded_reordering_loss_duplicates_and_wrap() {
		let mut jitter = Jitter::default();
		jitter.push(u16::MAX, vec![1]);
		jitter.push(1, vec![3]);
		jitter.push(0, vec![2]);
		jitter.push(0, vec![9]);
		assert_eq!(jitter.pop_next(), PopResult::Empty);
		assert_eq!(jitter.pop_next(), PopResult::Empty);
		assert_eq!(jitter.pop_next(), PopResult::Packet(vec![1]));
		assert_eq!(jitter.pop_next(), PopResult::Packet(vec![2]));
		assert_eq!(jitter.pop_next(), PopResult::Packet(vec![3]));
		for _ in 0..3 {
			assert_eq!(jitter.pop_next(), PopResult::Missing);
		}
		assert_eq!(jitter.pop_next(), PopResult::Empty);
		assert_eq!(jitter.pop_next(), PopResult::Empty);
		for sequence in 0..1000 {
			jitter.push(sequence, vec![1; 1275]);
			assert!(jitter.packets.len() <= SLOTS);
		}
		jitter.push(1000, vec![0; 1276]);
		assert!(jitter.packets.len() <= SLOTS);
	}

	#[test]
	fn adaptive_target_expands_on_jitter_spike_and_relaxes_within_bounds() {
		let mut jitter = Jitter::default();
		assert_eq!(jitter.target_delay_ms(), 40);

		// A steady in-order stream stays at the 40 ms floor.
		let mut seq = 0u16;
		jitter.push(seq, vec![0]);
		seq = seq.wrapping_add(1);
		assert_eq!(jitter.pop_next(), PopResult::Empty);
		assert_eq!(jitter.pop_next(), PopResult::Empty);
		for _ in 0..80 {
			jitter.push(seq, vec![seq as u8]);
			seq = seq.wrapping_add(1);
			assert!(matches!(jitter.pop_next(), PopResult::Packet(_)));
		}
		assert_eq!(jitter.target_delay_ms(), 40);

		// Late packet spike expands quickly and clamps cleanly at 120 ms ceiling.
		let late_seq = seq.wrapping_sub(5);
		jitter.push(late_seq, vec![99]);
		let spiked = jitter.target_delay_ms();
		assert!((80..=120).contains(&spiked), "spiked={spiked}");

		// Extreme spike must never exceed 120 ms.
		jitter.push(seq.wrapping_sub(12), vec![88]);
		assert_eq!(jitter.target_delay_ms(), 120);

		// Sustained steady playback relaxes gradually back down to 40 ms.
		for _ in 0..450 {
			jitter.push(seq, vec![seq as u8]);
			seq = seq.wrapping_add(1);
			assert!(matches!(jitter.pop_next(), PopResult::Packet(_)));
		}
		assert_eq!(jitter.target_delay_ms(), 40);
	}

	#[test]
	fn single_packet_loss_with_successor_queued_triggers_fec_without_consuming_next() {
		let mut jitter = Jitter::default();
		jitter.push(10, vec![10]);
		// Packet 11 is lost; packet 12 is already in the buffer.
		jitter.push(12, vec![12]);
		assert_eq!(jitter.pop_next(), PopResult::Empty);
		assert_eq!(jitter.pop_next(), PopResult::Empty);
		assert_eq!(jitter.pop_next(), PopResult::Packet(vec![10]));
		// Slot 11 yields FEC lookahead using packet 12 without removing packet 12.
		assert_eq!(jitter.pop_next(), PopResult::Fec(&[12][..]));
		// Slot 12 then plays packet 12 normally.
		assert_eq!(jitter.pop_next(), PopResult::Packet(vec![12]));
	}

	#[test]
	fn moderate_forward_burst_preserves_newest_valid_queued_packets() {
		let mut jitter = Jitter::default();
		jitter.push(0, vec![0]);
		assert_eq!(jitter.pop_next(), PopResult::Empty);
		assert_eq!(jitter.pop_next(), PopResult::Empty);
		assert_eq!(jitter.pop_next(), PopResult::Packet(vec![0]));
		// Now `next` is 1. Queue an out-of-order burst spanning beyond `SLOTS` (16),
		// e.g. packets 12..=18 (distance of 18 from next=1 is 17 >= SLOTS).
		for seq in [15u16, 13, 14, 12, 16, 18, 17] {
			jitter.push(seq, vec![seq as u8]);
		}
		// Valid queued packets 12..=18 must ALL survive the graceful window slide.
		let mut recovered = Vec::new();
		for _ in 0..24 {
			if let PopResult::Packet(data) = jitter.pop_next() {
				recovered.push(data[0]);
			}
		}
		assert_eq!(recovered, vec![12, 13, 14, 15, 16, 17, 18]);
	}
}
