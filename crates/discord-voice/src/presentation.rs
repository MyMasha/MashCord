//! Session-only media timing. The audio callback publishes device playback timing
//! with atomics; video rendering reads it without touching codecs or audio devices.
use std::{
	sync::{
		Arc,
		atomic::{AtomicI64, AtomicU64, Ordering},
	},
	time::{Duration, Instant},
};

pub(crate) const INITIAL: Duration = Duration::from_millis(100);
pub(crate) const MAX_AHEAD: Duration = Duration::from_millis(500);
pub(crate) const MAX_LATE: Duration = Duration::from_millis(250);
pub(crate) const DECODE_LEAD: Duration = Duration::from_millis(40);

const OFFSET_FRESH_US: u64 = 2_000_000;
const OFFSET_DECAY_US: u64 = 500_000;
const MAX_LINKED_CLOCKS: usize = 7;
/// Amplitude knee where the soft-clipping limiter begins smoothly saturating boosted audio.
const SOFT_LIMIT_KNEE: f32 = 0.9;

/// Smooth C1-continuous soft-knee limiter above [`SOFT_LIMIT_KNEE`] amplitude (`tanh` saturation).
/// Preserves samples within `[-0.9, 0.9]` untouched and smoothly bounds boosted peaks to `[-1.0, 1.0]`
/// without harsh digital clipping.
#[inline]
pub(crate) fn soft_limit_sample(sample: f32) -> f32 {
	if !sample.is_finite() {
		return 0.0;
	}
	let abs = sample.abs();
	if abs <= SOFT_LIMIT_KNEE {
		sample
	} else {
		let headroom = 1.0 - SOFT_LIMIT_KNEE;
		let excess = (abs - SOFT_LIMIT_KNEE) / headroom;
		let limited = SOFT_LIMIT_KNEE + headroom * excess.tanh();
		limited.clamp(0.0, 1.0).copysign(sample)
	}
}

#[derive(Clone, Debug)]
struct LinkedClock {
	at: Instant,
	clock: Arc<Clock>,
	generation: u64,
}

impl LinkedClock {
	fn is_current(&self) -> bool {
		self.generation == self.clock.generation.load(Ordering::Acquire)
	}
}

fn record_clock_played(clock: &Clock, generation: u64, logical_at: Instant, device_at: Instant) {
	if generation != clock.generation.load(Ordering::Acquire) {
		return;
	}
	let offset = difference(device_at, logical_at) / 1000;
	if offset.abs() > 1_000_000 {
		return;
	}
	let now_us = device_at.saturating_duration_since(clock.epoch).as_micros() as u64 + 1;
	let prev_seen = clock.seen.load(Ordering::Acquire);
	let fresh = prev_seen != 0 && now_us.saturating_sub(prev_seen) < OFFSET_FRESH_US;
	let filtered = if clock.played_generation.load(Ordering::Acquire) == generation && fresh {
		let old = clock.offset.load(Ordering::Relaxed);
		old + (offset as i64 - old) / 16
	} else {
		offset as i64
	};
	clock.offset.store(filtered, Ordering::Relaxed);
	clock.seen.store(now_us, Ordering::Release);
	clock.played_generation.store(generation, Ordering::Release);
}

#[derive(Debug)]
pub(crate) struct Clock {
	epoch: Instant,
	generation: AtomicU64,
	// Device time minus logical media time, in microseconds; bounded to one second.
	offset: AtomicI64,
	seen: AtomicU64,
	played_generation: AtomicU64,
	audio_wait_until: AtomicU64,
}
impl Default for Clock {
	fn default() -> Self {
		Self {
			epoch: Instant::now(),
			generation: AtomicU64::new(1),
			offset: AtomicI64::new(0),
			seen: AtomicU64::new(0),
			played_generation: AtomicU64::new(0),
			audio_wait_until: AtomicU64::new(0),
		}
	}
}
impl Clock {
	pub fn reset(&self) {
		self.generation.fetch_add(1, Ordering::AcqRel);
		self.seen.store(0, Ordering::Release);
		self.audio_wait_until.store(0, Ordering::Release);
	}
	pub fn expect_audio(&self, now: Instant) {
		let until = (now + Duration::from_millis(200))
			.saturating_duration_since(self.epoch)
			.as_micros() as u64;
		let _ =
			self.audio_wait_until
				.compare_exchange(0, until, Ordering::Relaxed, Ordering::Relaxed);
	}
	pub fn stamp(self: &Arc<Self>, at: Instant) -> Presentation {
		Presentation {
			at,
			clock: self.clone(),
			generation: self.generation.load(Ordering::Acquire),
			linked: [const { None }; MAX_LINKED_CLOCKS],
		}
	}
}

/// Intended presentation time, retained through decoded pictures and PCM queues.
/// Device timing is an OS estimate, not a measurement of physical speaker latency.
#[derive(Clone, Debug)]
pub struct Presentation {
	pub(crate) at: Instant,
	clock: Arc<Clock>,
	generation: u64,
	/// Additional watched-stream clocks mixed into the same PCM frame so all active streams
	/// receive device `played(at)` updates without heap allocations in the RT audio callback.
	linked: [Option<LinkedClock>; MAX_LINKED_CLOCKS],
}
impl Presentation {
	/// An independent presentation target, for sources without an audio master.
	pub fn new(at: Instant) -> Self {
		Arc::new(Clock::default()).stamp(at)
	}
	pub fn is_current(&self) -> bool {
		self.generation == self.clock.generation.load(Ordering::Acquire)
			|| self.linked.iter().flatten().any(LinkedClock::is_current)
	}
	/// Releases the initial 200 ms audio startup hold (for example while a watched stream is muted).
	pub fn clear_audio_wait(&self) {
		self.clock.audio_wait_until.store(0, Ordering::Release);
		for peer in self.linked.iter().flatten() {
			peer.clock.audio_wait_until.store(0, Ordering::Release);
		}
	}
	/// Attaches another watched stream's clock to this frame so `played(at)` updates every
	/// mixed stream concurrently, bounded to [`MAX_LINKED_CLOCKS`] extra streams.
	pub fn merge(&mut self, other: Self) {
		let mut insert = |at: Instant, clock: Arc<Clock>, generation: u64| {
			if Arc::ptr_eq(&self.clock, &clock)
				|| self
					.linked
					.iter()
					.flatten()
					.any(|existing| Arc::ptr_eq(&existing.clock, &clock))
			{
				return;
			}
			if let Some(slot) = self.linked.iter_mut().find(|slot| slot.is_none()) {
				*slot = Some(LinkedClock {
					at,
					clock,
					generation,
				});
			}
		};
		insert(other.at, other.clock, other.generation);
		for peer in other.linked.into_iter().flatten() {
			insert(peer.at, peer.clock, peer.generation);
		}
	}
	pub(crate) fn decode_deadline(&self, now: Instant, lead: Duration) -> Instant {
		let target = self.deadline(now);
		let due = target.checked_sub(lead).unwrap_or(target);
		let wait = self.clock.audio_wait_until.load(Ordering::Relaxed);
		if self.clock.seen.load(Ordering::Acquire) == 0 && wait != 0 {
			due.max(self.clock.epoch + Duration::from_micros(wait))
		} else {
			due
		}
	}
	pub fn deadline(&self, now: Instant) -> Instant {
		let seen = self.clock.seen.load(Ordering::Acquire);
		let age = now.saturating_duration_since(self.clock.epoch).as_micros() as u64;
		let elapsed = age.saturating_sub(seen);
		let offset = if self.generation == self.clock.generation.load(Ordering::Acquire)
			&& self.clock.played_generation.load(Ordering::Acquire) == self.generation
			&& seen != 0
		{
			if elapsed < OFFSET_FRESH_US {
				self.clock.offset.load(Ordering::Relaxed)
			} else if elapsed < OFFSET_FRESH_US + OFFSET_DECAY_US {
				// Smoothly slew stale offsets back to zero instead of snapping backward at 2.0 s.
				let remaining = (OFFSET_FRESH_US + OFFSET_DECAY_US - elapsed) as i128;
				let raw = i128::from(self.clock.offset.load(Ordering::Relaxed));
				(raw * remaining / i128::from(OFFSET_DECAY_US)) as i64
			} else {
				0
			}
		} else {
			0
		};
		shift(self.at, i128::from(offset) * 1000).unwrap_or(self.at)
	}
	/// Called only as the first sample reaches the output callback. No locks,
	/// allocations, media retention or channels are involved.
	pub fn played(&self, at: Instant) {
		record_clock_played(&self.clock, self.generation, self.at, at);
		for peer in self.linked.iter().flatten() {
			record_clock_played(&peer.clock, peer.generation, peer.at, at);
		}
	}
}

/// A normal call frame has no stream timestamp. A watched frame keeps its timestamp
/// while mixed with the call, queued to the device and resampled for its output rate.
#[derive(Clone, Debug)]
pub struct PlaybackFrame {
	pub samples: crate::Frame,
	pub presentation: Option<Presentation>,
	// Stream invalidation must not discard participant speech already mixed in.
	pub(crate) mixed: bool,
}
impl PlaybackFrame {
	/// Applies a `0..=200` percent level, replacing non-finite samples with silence.
	pub fn apply_volume(&mut self, volume: u16) {
		let gain = f32::from(volume.min(200)) / 100.0;
		for sample in &mut self.samples {
			*sample = if sample.is_finite() {
				(*sample * gain).clamp(-1.0, 1.0)
			} else {
				0.0
			};
		}
	}
	/// Mixes another watched stream's frame into `self` with soft limiting and preserves
	/// both streams' presentation clocks so multi-watch A/V sync stays locked.
	pub fn mix_stream(&mut self, other: Self) {
		for (out, sample) in self.samples.iter_mut().zip(other.samples) {
			let sum = (if out.is_finite() { *out } else { 0.0 })
				+ (if sample.is_finite() { sample } else { 0.0 });
			*out = soft_limit_sample(sum);
		}
		match (&mut self.presentation, other.presentation) {
			(Some(primary), Some(extra)) => primary.merge(extra),
			(None, Some(extra)) => self.presentation = Some(extra),
			(_, None) => {}
		}
	}
	pub(crate) fn mix(call: Option<crate::Frame>, stream: Option<Self>) -> Option<Self> {
		let stream = stream.filter(|frame| {
			frame
				.presentation
				.as_ref()
				.is_none_or(Presentation::is_current)
		});
		match (call, stream) {
			(Some(mut samples), Some(stream)) => {
				for (out, sample) in samples.iter_mut().zip(stream.samples) {
					*out = soft_limit_sample(*out + sample);
				}
				Some(Self {
					samples,
					presentation: stream.presentation,
					mixed: true,
				})
			}
			(Some(samples), None) => Some(samples.into()),
			(None, stream) => stream,
		}
	}
}
impl From<crate::Frame> for PlaybackFrame {
	fn from(samples: crate::Frame) -> Self {
		Self {
			samples,
			presentation: None,
			mixed: false,
		}
	}
}

pub(crate) fn difference(a: Instant, b: Instant) -> i128 {
	if a >= b {
		a.duration_since(b).as_nanos() as i128
	} else {
		-(b.duration_since(a).as_nanos() as i128)
	}
}
pub(crate) fn shift(at: Instant, nanos: i128) -> Option<Instant> {
	let duration = Duration::from_nanos(u64::try_from(nanos.unsigned_abs()).ok()?);
	if nanos < 0 {
		at.checked_sub(duration)
	} else {
		at.checked_add(duration)
	}
}

/// A bounded jitter envelope: quick attack, slow release. RTP timestamps, not
/// packet count, determine how much media is being buffered. Reordered arrivals
/// do not move the estimator backwards and discontinuities start a new epoch.
pub(crate) struct Delay {
	last: Option<(u32, Instant)>,
	envelope: f64,
	target: f64,
}
impl Default for Delay {
	fn default() -> Self {
		Self {
			last: None,
			envelope: 0.0,
			target: 100.0,
		}
	}
}
impl Delay {
	pub fn observe(&mut self, timestamp: u32, rate: u32, now: Instant) {
		if let Some((last, at)) = self.last {
			let ticks = timestamp.wrapping_sub(last);
			if ticks == 0 || ticks >= 0x8000_0000 {
				return;
			}
			let elapsed = now.saturating_duration_since(at).as_secs_f64();
			let media = f64::from(ticks) / f64::from(rate);
			if elapsed > 1.0 || media > 1.0 {
				self.last = Some((timestamp, now));
				return;
			}
			let variation = ((elapsed - media) * 1000.0).abs();
			self.envelope = variation.max(self.envelope * (-elapsed / 10.0).exp());
			let desired = (60.0 + self.envelope * 2.0).clamp(60.0, 240.0);
			// At most 100 ms/s increase, 2 ms/s decrease; isolated packet bursts
			// cannot instantly move either playback clock or fill the whole queue.
			self.target += (desired - self.target).clamp(-elapsed * 2.0, elapsed * 100.0);
		}
		self.last = Some((timestamp, now));
	}
	pub fn target(&self) -> Duration {
		Duration::from_secs_f64(self.target / 1000.0)
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn device_timing_moves_matching_video_and_expires_across_epochs() {
		let clock = Arc::new(Clock::default());
		let at = clock.epoch + Duration::from_millis(100);
		let audio = clock.stamp(at);
		let video = clock.stamp(at + Duration::from_millis(20));
		audio.played(at + Duration::from_millis(73));
		assert_eq!(
			video.deadline(at + Duration::from_millis(74)),
			at + Duration::from_millis(93)
		);
		clock.reset();
		audio.played(at + Duration::from_millis(200));
		assert!(!video.is_current());
		assert_eq!(clock.stamp(at).deadline(at), at);
	}
	#[test]
	fn jitter_attack_is_bounded_and_release_is_slow() {
		let start = Instant::now();
		let mut delay = Delay::default();
		for n in 0..1000u32 {
			// Four correctly ordered packets arrive together every 80 ms.
			let arrival = if n < 100 {
				u64::from(n) * 20
			} else {
				u64::from(n / 4) * 80 + 60
			};
			delay.observe(n * 960, 48_000, start + Duration::from_millis(arrival));
		}
		assert!(delay.target() > INITIAL);
		let high = delay.target();
		for n in 1000..1100u32 {
			delay.observe(
				n * 960,
				48_000,
				start + Duration::from_millis(u64::from(n) * 20),
			);
		}
		assert!(delay.target() >= high - Duration::from_millis(5));
		assert!(delay.target() <= Duration::from_millis(240));
	}
	#[test]
	fn merged_presentations_propagate_played_and_decay_smoothly_without_snap() {
		let primary_clock = Arc::new(Clock::default());
		let secondary_clock = Arc::new(Clock::default());
		let base = primary_clock.epoch.max(secondary_clock.epoch) + Duration::from_millis(100);
		let mut first = PlaybackFrame {
			samples: [0.6; 960],
			presentation: Some(primary_clock.stamp(base)),
			mixed: false,
		};
		let second = PlaybackFrame {
			samples: [0.6; 960],
			presentation: Some(secondary_clock.stamp(base + Duration::from_millis(10))),
			mixed: false,
		};
		first.mix_stream(second);
		assert!(first.samples[0] > 0.9 && first.samples[0] < 1.0);
		let played_at = base + Duration::from_millis(100);
		first.presentation.as_ref().unwrap().played(played_at);
		let video_a = primary_clock.stamp(base + Duration::from_millis(20));
		let video_b = secondary_clock.stamp(base + Duration::from_millis(20));
		assert_eq!(
			video_a.deadline(played_at + Duration::from_millis(10)),
			base + Duration::from_millis(120)
		);
		assert_eq!(
			video_b.deadline(played_at + Duration::from_millis(10)),
			base + Duration::from_millis(110)
		);
		// Mid-way through the 500 ms decay window after 2 s silence, offset is halved (not snapped to 0).
		let mid_decay = played_at + Duration::from_millis(2250);
		let decayed = video_a.deadline(mid_decay);
		let expected_mid = base + Duration::from_millis(70);
		assert!(difference(decayed, expected_mid).abs() <= 2_000_000);
		// Resuming after >2 s silence re-seeds offset fresh instead of blending from stale pre-mute state.
		let resume_logical = played_at + Duration::from_secs(3);
		primary_clock
			.stamp(resume_logical)
			.played(resume_logical + Duration::from_millis(20));
		assert_eq!(
			primary_clock
				.stamp(resume_logical)
				.deadline(resume_logical + Duration::from_millis(25)),
			resume_logical + Duration::from_millis(20)
		);
	}
}
