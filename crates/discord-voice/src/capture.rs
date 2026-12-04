//! Pace callback batches into 20 ms packets without discarding normal speech or drifting.
use crate::Frame;
use std::{collections::VecDeque, sync::mpsc::Receiver};

/// Up to 80 ms of lookahead absorbs callback/worker jitter while bounding clock-drift lag.
const MAX_QUEUED_FRAMES: usize = 4;

#[derive(Default)]
pub(crate) struct CapturePacer {
	queue: VecDeque<Frame>,
}

impl CapturePacer {
	/// Local detection while alone: consume audio without retaining it for transmission.
	pub fn preview(&mut self, input: &Receiver<Frame>) -> Option<Frame> {
		self.queue.clear();
		let mut latest = None;
		for _ in 0..16 {
			let Ok(frame) = input.try_recv() else {
				break;
			};
			latest = Some(frame);
		}
		latest
	}

	pub fn next(&mut self, input: &Receiver<Frame>, enabled: bool, stalled: bool) -> Option<Frame> {
		if !enabled || stalled {
			self.queue.clear();
			for _ in 0..16 {
				if input.try_recv().is_err() {
					break;
				}
			}
			return None;
		}
		for _ in 0..16 {
			let Ok(frame) = input.try_recv() else {
				break;
			};
			if self.queue.len() >= MAX_QUEUED_FRAMES {
				let _ = self.queue.pop_front();
			}
			self.queue.push_back(frame);
		}
		self.queue.pop_front()
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::mpsc;

	#[test]
	fn paces_immediately_without_gap_and_bounds_clock_drift_backlog() {
		let (send, recv) = mpsc::sync_channel(8);
		let mut pacer = CapturePacer::default();
		// A single arriving frame after silence sends immediately (no spurious 20 ms gap).
		send.try_send([1.0; 960]).unwrap();
		assert_eq!(pacer.next(&recv, true, false).unwrap()[0], 1.0);
		assert!(pacer.next(&recv, true, false).is_none());

		// A burst / drifted backlog trims oldest excess frames to keep latency bounded at 80 ms.
		for i in 1..=7 {
			send.try_send([i as f32; 960]).unwrap();
		}
		let first = pacer.next(&recv, true, false).unwrap()[0];
		assert_eq!(first, 4.0);
	}
}
