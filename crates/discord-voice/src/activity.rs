//! Display-only activity; never gates or changes transmitted audio.
// ponytail: a -45 dBFS level threshold detects sound, not speech; use VAD if noise lights it up.
pub(crate) fn hold(energy: f32, previous: u8) -> u8 {
	if energy.is_finite() && energy > 960.0 * 0.000_031_623 {
		10 // 200 ms at the transport's 20 ms cadence.
	} else {
		previous.saturating_sub(1)
	}
}

/// Finite RMS level for the local preview meter, clamped to its display range.
pub(crate) fn level_db(frame: &[f32; 960]) -> f32 {
	let energy: f32 = frame
		.iter()
		.filter(|s| s.is_finite())
		.map(|s| s.clamp(-1.0, 1.0).powi(2))
		.sum();
	(10.0 * (energy / 960.0).max(1e-10).log10()).clamp(-100.0, 0.0)
}

/// Microphone gate supporting manual dBFS sensitivity, neural speech gating, or adaptive noise floor.
pub(crate) struct InputGate {
	remaining: u8,
	gain: f32,
	noise_floor_db: f32,
}
impl Default for InputGate {
	fn default() -> Self {
		Self {
			remaining: 0,
			gain: 0.0,
			noise_floor_db: -65.0,
		}
	}
}
impl InputGate {
	#[cfg(any(test, debug_assertions))]
	pub fn apply(&mut self, frame: &mut [f32; 960], threshold: Option<i16>) -> bool {
		self.apply_with_speech(frame, threshold, false, None)
	}

	pub fn apply_with_speech(
		&mut self,
		frame: &mut [f32; 960],
		threshold: Option<i16>,
		auto_sensitivity: bool,
		neural_speech: Option<bool>,
	) -> bool {
		if auto_sensitivity {
			let db = level_db(frame);
			if let Some(speech) = neural_speech {
				if speech && db > -78.0 {
					self.remaining = 12; // 240 ms hold after neural speech signal.
				} else {
					self.remaining = self.remaining.saturating_sub(1);
				}
			} else {
				// Adaptive noise-floor estimator when no neural VAD is active.
				let closing = self.remaining > 0;
				let dynamic_threshold = (self.noise_floor_db + 8.0).clamp(-65.0, -35.0)
					- if closing { 3.0 } else { 0.0 };
				if db > dynamic_threshold {
					self.remaining = 12;
				} else {
					self.remaining = self.remaining.saturating_sub(1);
					if db.is_finite() {
						let alpha = if db < self.noise_floor_db { 0.15 } else { 0.02 };
						self.noise_floor_db =
							(self.noise_floor_db * (1.0 - alpha) + db * alpha).clamp(-78.0, -42.0);
					}
				}
			}
			let open = self.remaining > 0;
			let audible = open || self.gain > 0.0;
			for sample in frame {
				self.gain =
					(self.gain + if open { 1.0 / 160.0 } else { -1.0 / 320.0 }).clamp(0.0, 1.0);
				*sample *= self.gain;
			}
			return audible;
		}
		let Some(threshold) = threshold else {
			self.gain = 1.0;
			self.remaining = 0;
			return true;
		};
		let closing = self.remaining > 0;
		let threshold = f32::from(threshold.clamp(-80, 0)) - if closing { 3.0 } else { 0.0 };
		if level_db(frame) > threshold {
			self.remaining = 10;
		} else {
			self.remaining = self.remaining.saturating_sub(1);
		}
		let open = self.remaining > 0;
		let audible = open || self.gain > 0.0;
		for sample in frame {
			self.gain = (self.gain + if open { 1.0 / 240.0 } else { -1.0 / 240.0 }).clamp(0.0, 1.0);
			*sample *= self.gain;
		}
		audible
	}
}

pub(crate) fn hold_at(energy: f32, previous: u8, threshold: i16) -> u8 {
	if energy.is_finite()
		&& energy > 960.0 * 10.0_f32.powf(f32::from(threshold.clamp(-80, 0)) / 10.0)
	{
		10
	} else {
		previous.saturating_sub(1)
	}
}
