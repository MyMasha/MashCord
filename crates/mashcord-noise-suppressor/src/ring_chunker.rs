//! Lock-free SPSC sample ring buffer for real-time audio callback to DSP worker framing.

use crate::FRAME_SAMPLES;

/// Default sample capacity: 16 frames of 10 ms (160 ms @ 48 kHz = 7,680 samples = 30 KiB).
pub const DEFAULT_RING_FRAMES: usize = 16;

/// Producer half owned by the real-time OS audio capture callback.
///
/// Strictly wait-free, lock-free, and zero-allocation.
pub struct CaptureRingProducer {
	producer: rtrb::Producer<f32>,
	dropped_samples: u64,
}

/// Consumer half owned by the DSP worker thread.
///
/// Reassembles exact 480-sample (10 ms @ 48 kHz) frames into a pre-allocated buffer.
pub struct CaptureRingConsumer {
	consumer: rtrb::Consumer<f32>,
}

/// Creates a bounded lock-free SPSC ring buffer holding `capacity_frames` 10 ms frames.
pub fn capture_ring(capacity_frames: usize) -> (CaptureRingProducer, CaptureRingConsumer) {
	let frames = capacity_frames.clamp(4, 64);
	let (producer, consumer) = rtrb::RingBuffer::new(frames * FRAME_SAMPLES);
	(
		CaptureRingProducer {
			producer,
			dropped_samples: 0,
		},
		CaptureRingConsumer { consumer },
	)
}

impl CaptureRingProducer {
	/// Pushes a slice of mono `f32` samples without locking or allocating.
	///
	/// Returns the number of samples written; any overflow is counted without blocking.
	#[inline]
	pub fn push_samples(&mut self, samples: &[f32]) -> usize {
		let available = self.producer.slots();
		let to_write = samples.len().min(available);
		let written = if to_write > 0
			&& let Ok(chunk) = self.producer.write_chunk_uninit(to_write)
		{
			chunk.fill_from_iter(samples[..to_write].iter().copied());
			to_write
		} else {
			0
		};
		let dropped = samples.len().saturating_sub(written);
		self.dropped_samples = self.dropped_samples.saturating_add(dropped as u64);
		written
	}

	/// Total samples dropped due to ring overrun since construction or reset.
	#[inline]
	pub fn dropped_samples(&self) -> u64 {
		self.dropped_samples
	}
}

impl CaptureRingConsumer {
	/// Pops one exact 10 ms (`480`-sample) frame into `dst` if at least 480 samples are queued.
	///
	/// Strictly lock-free and zero-allocation.
	#[inline]
	pub fn pop_frame(&mut self, dst: &mut [f32; FRAME_SAMPLES]) -> bool {
		if self.consumer.slots() < FRAME_SAMPLES {
			return false;
		}
		if let Ok(chunk) = self.consumer.read_chunk(FRAME_SAMPLES) {
			let (first, second) = chunk.as_slices();
			dst[..first.len()].copy_from_slice(first);
			dst[first.len()..].copy_from_slice(second);
			chunk.commit_all();
			true
		} else {
			false
		}
	}

	/// Drops all queued samples without allocating (e.g. on mute or stream reset).
	#[inline]
	pub fn clear(&mut self) {
		let queued = self.consumer.slots();
		if queued > 0
			&& let Ok(chunk) = self.consumer.read_chunk(queued)
		{
			chunk.commit_all();
		}
	}

	/// Number of complete 10 ms frames currently queued.
	#[inline]
	pub fn available_frames(&self) -> usize {
		self.consumer.slots() / FRAME_SAMPLES
	}
}
