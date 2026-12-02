//! Adaptive ambient noise floor estimation calibrated on the initial 500 ms window.

/// Number of 10 ms frames used for initial ambient calibration (50 * 10 ms = 500 ms).
pub const CALIBRATION_FRAMES: usize = 50;

/// Minimum clamp for estimated noise floor (dBFS).
const MIN_FLOOR_DB: f32 = -90.0;
/// Maximum clamp for estimated noise floor (dBFS).
const MAX_FLOOR_DB: f32 = -20.0;
/// Default initial estimate before calibration completes.
const INITIAL_FLOOR_DB: f32 = -60.0;

/// Estimates the room/microphone ambient noise floor without heap allocations.
///
/// During the first 500 ms (50 × 10 ms frames), stores frame energies in a fixed-size stack
/// buffer and computes the 25th-percentile energy so even if speech begins during calibration,
/// the true ambient floor (fans, HVAC, mic self-noise) is accurately captured. After calibration,
/// tracks non-speech frames with an asymmetric EMA (fast downward, slow upward).
#[derive(Clone, Debug)]
pub struct AdaptiveNoiseFloor {
	window: [f32; CALIBRATION_FRAMES],
	scratch: [f32; CALIBRATION_FRAMES],
	count: usize,
	calibrated: bool,
	floor_db: f32,
}

impl Default for AdaptiveNoiseFloor {
	fn default() -> Self {
		Self::new()
	}
}

impl AdaptiveNoiseFloor {
	/// Creates a fresh uncalibrated noise floor estimator.
	pub fn new() -> Self {
		Self {
			window: [INITIAL_FLOOR_DB; CALIBRATION_FRAMES],
			scratch: [INITIAL_FLOOR_DB; CALIBRATION_FRAMES],
			count: 0,
			calibrated: false,
			floor_db: INITIAL_FLOOR_DB,
		}
	}

	/// Resets calibration state so the next 500 ms re-estimates the ambient floor.
	#[inline]
	pub fn reset(&mut self) {
		self.window.fill(INITIAL_FLOOR_DB);
		self.count = 0;
		self.calibrated = false;
		self.floor_db = INITIAL_FLOOR_DB;
	}

	/// Returns whether the initial 500 ms calibration window has completed.
	#[inline]
	pub fn is_calibrated(&self) -> bool {
		self.calibrated
	}

	/// Current estimated ambient noise floor in dBFS (`-90.0..=-20.0`).
	#[inline]
	pub fn floor_db(&self) -> f32 {
		self.floor_db
	}

	/// Updates the estimator with one 10 ms frame's pre-DSP RMS level (`input_db`)
	/// and neural non-speech hint (`likely_noise`).
	///
	/// Strictly zero-allocation.
	#[inline]
	pub fn update(&mut self, input_db: f32, likely_noise: bool) -> f32 {
		let level = if input_db.is_finite() {
			input_db.clamp(MIN_FLOOR_DB, MAX_FLOOR_DB)
		} else {
			MIN_FLOOR_DB
		};

		if !self.calibrated {
			self.window[self.count] = level;
			self.count += 1;

			// Compute 25th percentile over collected frames using insertion sort on stack scratch.
			self.scratch[..self.count].copy_from_slice(&self.window[..self.count]);
			let slice = &mut self.scratch[..self.count];
			for i in 1..slice.len() {
				let key = slice[i];
				let mut j = i;
				while j > 0 && slice[j - 1] > key {
					slice[j] = slice[j - 1];
					j -= 1;
				}
				slice[j] = key;
			}
			let q25_idx = self.count / 4;
			self.floor_db = slice[q25_idx].clamp(MIN_FLOOR_DB, MAX_FLOOR_DB);
			if self.count >= CALIBRATION_FRAMES {
				self.calibrated = true;
			}
			return self.floor_db;
		}

		// Continuous post-calibration tracking: drop fast when room quiets, rise very slowly
		// only during non-speech frames so steady fans adapt without speech pulling the floor up.
		if level < self.floor_db {
			let alpha = 0.08;
			self.floor_db += alpha * (level - self.floor_db);
		} else if likely_noise && level <= self.floor_db + 12.0 {
			let alpha = 0.015;
			self.floor_db += alpha * (level - self.floor_db);
		}
		self.floor_db = self.floor_db.clamp(MIN_FLOOR_DB, MAX_FLOOR_DB);
		self.floor_db
	}
}
