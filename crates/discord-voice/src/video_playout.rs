//! Bounded decode scheduling. RTP clock ownership lives only in stream_sync.
use crate::{
	Presentation,
	presentation::{DECODE_LEAD, MAX_AHEAD, MAX_LATE},
	video_receive::Encoded,
};
use std::{collections::VecDeque, time::Instant};
const MAX_FRAMES: usize = 64;
const MAX_BYTES: usize = 8 * 1024 * 1024;
pub(crate) struct Timed {
	pub frame: Encoded,
	pub source: u32,
}
struct Pending {
	frame: Encoded,
	source: u32,
	deadline: Instant,
	presentation: Option<Presentation>,
}
#[derive(Default)]
pub(crate) struct Stats {
	pub late: u64,
	pub resets: u64,
	pub dropped: u64,
	pub depth: u64,
	pub rewinds: u64,
	pub source_changes: u64,
	pub expired: u64,
	pub pressure: u64,
	pub ahead: u64,
}
#[derive(Default)]
pub(crate) struct Playout {
	queue: VecDeque<Pending>,
	bytes: usize,
	stats: Stats,
	lead: std::time::Duration,
}
impl Playout {
	/// A codec change retires only the affected viewer's pending pictures.
	pub fn remove(&mut self, user: u64) {
		if self
			.queue
			.front()
			.is_some_and(|pending| pending.frame.user == user)
		{
			self.clear();
		}
	}
	pub fn set_decode_lead(&mut self, lead: std::time::Duration) {
		// Keep lead within <=45 ms (<3 frames at 60 fps) so decoded pictures never
		// overflow the desktop presentation queue into a sustained eviction loop.
		self.lead = lead.clamp(
			std::time::Duration::from_millis(8),
			std::time::Duration::from_millis(45),
		);
	}
	#[cfg(test)]
	pub fn push_at(
		&mut self,
		timed: Timed,
		now: Instant,
		deadline: Option<Instant>,
	) -> Result<(), u64> {
		self.insert(timed, now, deadline.unwrap_or(now), None)
	}
	pub fn push_presented(
		&mut self,
		timed: Timed,
		now: Instant,
		presentation: Presentation,
	) -> Result<(), u64> {
		self.insert(timed, now, presentation.at, Some(presentation))
	}
	fn insert(
		&mut self,
		timed: Timed,
		now: Instant,
		mut deadline: Instant,
		mut presentation: Option<Presentation>,
	) -> Result<(), u64> {
		let user = timed.frame.user;
		let rewind = self
			.queue
			.back()
			.is_some_and(|pending| deadline < pending.deadline);
		let source_change = self
			.queue
			.back()
			.is_some_and(|pending| pending.frame.user != user || pending.source != timed.source);
		let ahead = deadline > now + MAX_AHEAD;
		let expired = now.saturating_duration_since(deadline) > MAX_LATE;
		if rewind || source_change || ahead || expired {
			self.stats.rewinds += u64::from(rewind);
			self.stats.source_changes += u64::from(source_change);
			self.stats.ahead += u64::from(ahead);
			self.stats.expired += u64::from(expired);
			self.clear();
			if !timed.frame.keyframe {
				return Err(user);
			}
			// Re-anchor an already-expired or over-ahead keyframe so pop_timed does not
			// immediately reject the fresh IDR we just accepted and loop PLIs.
			if expired {
				deadline = now;
				if let Some(stamp) = &mut presentation {
					stamp.at = now;
				}
			} else if ahead {
				deadline = now + MAX_AHEAD;
				if let Some(stamp) = &mut presentation {
					stamp.at = deadline;
				}
			}
		}
		let cap = timed.frame.data.capacity();
		if self.queue.len() >= MAX_FRAMES || cap > MAX_BYTES.saturating_sub(self.bytes) {
			self.stats.pressure += 1;
			if timed.frame.keyframe && cap <= MAX_BYTES {
				self.clear();
			} else {
				// Evict whole superseded GOPs starting at newer keyframes without ever
				// leaving orphaned P-frames after a dropped reference picture.
				while self.queue.len() >= MAX_FRAMES || cap > MAX_BYTES.saturating_sub(self.bytes) {
					let Some(next_keyframe) = self
						.queue
						.iter()
						.enumerate()
						.skip(1)
						.find_map(|(index, pending)| pending.frame.keyframe.then_some(index))
					else {
						break;
					};
					for _ in 0..next_keyframe {
						let dropped = self.queue.pop_front().expect("superseded GOP frame");
						self.bytes -= dropped.frame.data.capacity();
						self.stats.dropped += 1;
					}
				}
				if self.queue.len() >= MAX_FRAMES || cap > MAX_BYTES.saturating_sub(self.bytes) {
					self.clear();
					return Err(user);
				}
			}
		}
		self.stats.late += u64::from(deadline < now);
		self.bytes += cap;
		self.queue.push_back(Pending {
			frame: timed.frame,
			source: timed.source,
			deadline,
			presentation,
		});
		self.stats.depth = self.stats.depth.max(self.queue.len() as u64);
		Ok(())
	}
	fn deadline_at(&self, now: Instant) -> Option<Instant> {
		let lead = if self.lead.is_zero() {
			DECODE_LEAD
		} else {
			self.lead
		};
		self.queue.front().map(|pending| {
			pending
				.presentation
				.as_ref()
				.map_or(pending.deadline, |stamp| stamp.decode_deadline(now, lead))
		})
	}
	pub fn deadline(&self) -> Option<Instant> {
		self.deadline_at(Instant::now())
	}
	pub fn pop_timed(
		&mut self,
		now: Instant,
	) -> Result<Option<(Encoded, Option<Presentation>)>, u64> {
		let Some(due) = self.deadline_at(now) else {
			return Ok(None);
		};
		if now < due {
			return Ok(None);
		}
		let pending = self.queue.front().expect("deadline has a picture");
		let target = pending
			.presentation
			.as_ref()
			.map_or(pending.deadline, |stamp| stamp.deadline(now));
		if now.saturating_duration_since(target) > MAX_LATE {
			self.stats.expired += 1;
			let user = pending.frame.user;
			self.clear();
			return Err(user);
		}
		let pending = self.queue.pop_front().expect("front is ready");
		self.bytes -= pending.frame.data.capacity();
		Ok(Some((pending.frame, pending.presentation)))
	}
	#[cfg(test)]
	pub fn pop(&mut self, now: Instant) -> Result<Option<Encoded>, u64> {
		self.pop_timed(now)
			.map(|frame| frame.map(|(frame, _)| frame))
	}
	pub fn clear(&mut self) -> bool {
		let discarded = !self.queue.is_empty();
		self.stats.resets += u64::from(discarded);
		self.stats.dropped += self.queue.len() as u64;
		self.queue.clear();
		self.bytes = 0;
		discarded
	}
	pub fn take_stats(&mut self) -> Stats {
		std::mem::take(&mut self.stats)
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	use std::time::Duration;
	fn frame(_timestamp: u32) -> Timed {
		Timed {
			frame: Encoded {
				codec: crate::video_codec::Codec::H264,
				user: 7,
				data: vec![1],
				keyframe: true,
			},
			source: 70,
		}
	}
	#[test]
	fn decode_starts_before_presentation_without_reordering_reference_pictures() {
		let start = Instant::now();
		let clock = std::sync::Arc::new(crate::presentation::Clock::default());
		let mut queue = Playout::default();
		for n in 0..8 {
			let at = start + Duration::from_millis(100 + n * 16);
			queue
				.push_presented(frame(n as u32 * 1500), start, clock.stamp(at))
				.unwrap();
		}
		for n in 0..8 {
			let due = start + Duration::from_millis(60 + n * 16);
			assert_eq!(queue.deadline(), Some(due));
			assert!(
				queue
					.pop_timed(due - Duration::from_nanos(1))
					.unwrap()
					.is_none()
			);
			let (_, tag) = queue.pop_timed(due).unwrap().unwrap();
			assert_eq!(tag.unwrap().at, due + DECODE_LEAD);
		}
	}
	#[test]
	fn queued_decode_deadlines_follow_device_playback_feedback() {
		let now = Instant::now();
		let clock = std::sync::Arc::new(crate::presentation::Clock::default());
		let mut queue = Playout::default();
		queue
			.push_presented(frame(0), now, clock.stamp(now + Duration::from_millis(100)))
			.unwrap();
		clock.stamp(now).played(now + Duration::from_millis(73));
		assert_eq!(queue.deadline(), Some(now + Duration::from_millis(133)));
		assert!(
			queue
				.pop_timed(now + Duration::from_millis(132))
				.unwrap()
				.is_none()
		);
		assert!(
			queue
				.pop_timed(now + Duration::from_millis(133))
				.unwrap()
				.is_some()
		);
		// Once feedback ages past the 2-second freshness window at `now`, pop_timed must not
		// apply the stale audio offset via wall-clock Instant::now().
		let later = now + Duration::from_secs(3);
		queue
			.push_presented(
				frame(1),
				later,
				clock.stamp(later + Duration::from_millis(100)),
			)
			.unwrap();
		assert!(
			queue
				.pop_timed(later + Duration::from_millis(60))
				.unwrap()
				.is_some()
		);
	}

	#[test]
	fn pressure_and_discontinuities_require_reference_chain_recovery() {
		let now = Instant::now();
		for large in [false, true] {
			let mut queue = Playout::default();
			for index in 0..if large { 8 } else { MAX_FRAMES } {
				let mut frame = frame(index as u32);
				frame.frame.keyframe = index == 0;
				if large {
					frame.frame.data = vec![0; 1024 * 1024];
				}
				queue.push_at(frame, now, Some(now)).unwrap();
			}
			let mut extra = frame(99);
			extra.frame.keyframe = false;
			if large {
				extra.frame.data = vec![0; 1024 * 1024];
			}
			assert_eq!(queue.push_at(extra, now, Some(now)), Err(7));
			assert!(queue.deadline().is_none());
		}
		let mut queue = Playout::default();
		queue
			.push_at(frame(0), now, Some(now + Duration::from_millis(100)))
			.unwrap();
		let mut prediction = frame(1500);
		prediction.frame.keyframe = false;
		assert_eq!(
			queue.push_at(prediction, now, Some(now + Duration::from_millis(80))),
			Err(7)
		);
		assert!(queue.deadline().is_none());
		queue.push_at(frame(0), now, Some(now)).unwrap();
		assert!(
			queue
				.pop(now + MAX_LATE + Duration::from_millis(1))
				.is_err()
		);
		assert!(queue.deadline().is_none());
		queue.push_at(frame(0), now, Some(now)).unwrap();
		queue.remove(8);
		assert!(
			queue.deadline().is_some(),
			"another source's codec change preserves this queue"
		);
		queue.remove(7);
		assert!(queue.deadline().is_none());
	}

	#[test]
	fn pressure_replaces_stale_gop_for_keyframes_and_never_orphans_p_frames() {
		let now = Instant::now();
		let mut queue = Playout::default();
		for index in 0..MAX_FRAMES {
			let mut timed = frame(index as u32);
			timed.frame.keyframe = index == 0;
			timed.frame.data = vec![index as u8];
			queue.push_at(timed, now, Some(now)).unwrap();
		}
		// (a) A fresh keyframe under pressure replaces stale frames cleanly without Err.
		let mut fresh_keyframe = frame(200);
		fresh_keyframe.frame.keyframe = true;
		fresh_keyframe.frame.data = vec![0xaa];
		assert_eq!(queue.push_at(fresh_keyframe, now, Some(now)), Ok(()));
		let stats = queue.take_stats();
		assert_eq!((stats.pressure, stats.dropped), (1, MAX_FRAMES as u64));
		let popped = queue.pop(now).unwrap().unwrap();
		assert!(popped.keyframe && popped.data == [0xaa]);
		assert!(queue.pop(now).unwrap().is_none());

		// (b) When a newer keyframe exists mid-queue, non-keyframe overflow drops the
		// whole superseded older GOP so the queue still starts on an intact keyframe.
		for index in 0..MAX_FRAMES {
			let mut timed = frame(index as u32);
			timed.frame.keyframe = index == 0 || index == 32;
			timed.frame.data = vec![index as u8];
			queue.push_at(timed, now, Some(now)).unwrap();
		}
		let mut trailing_p = frame(64);
		trailing_p.frame.keyframe = false;
		trailing_p.frame.data = vec![64];
		assert_eq!(queue.push_at(trailing_p, now, Some(now)), Ok(()));
		let first = queue.pop(now).unwrap().unwrap();
		assert!(first.keyframe && first.data == [32]);
		let mut remaining = 1;
		while let Some(next) = queue.pop(now).unwrap() {
			assert!(!next.keyframe);
			remaining += 1;
		}
		assert_eq!(remaining, 33);

		// (c) Single-GOP non-keyframe overflow never drops the leading keyframe to leave
		// orphaned P-frames; it clears and returns Err(user) to request a keyframe.
		for index in 0..MAX_FRAMES {
			let mut timed = frame(index as u32);
			timed.frame.keyframe = index == 0;
			queue.push_at(timed, now, Some(now)).unwrap();
		}
		let mut orphan_trigger = frame(65);
		orphan_trigger.frame.keyframe = false;
		assert_eq!(queue.push_at(orphan_trigger, now, Some(now)), Err(7));
		assert!(queue.pop(now).unwrap().is_none());
	}
}
