//! Device-local microphone processing. Profiles leave the user's custom settings intact.
use serde::{Deserialize, Serialize};

/// Session-local frame-rate target for native camera capture and encoding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CameraFrameRate {
	Fps15,
	#[default]
	Fps30,
}

impl CameraFrameRate {
	/// Return the selected target in frames per second.
	pub const fn fps(self) -> u32 {
		match self {
			Self::Fps15 => 15,
			Self::Fps30 => 30,
		}
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum InputProfile {
	#[default]
	VoiceIsolation,
	Studio,
	Custom,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum NoiseSuppression {
	Off,
	#[default]
	RnNoise,
	WebRtc,
	/// Maximum full-band 48 kHz AI suppression (DeepFilterNet3 + RNNoise Cross-VAD + lookahead gate).
	DeepFilter,
	/// Studio / Close Keyboard AI suppression (DeepFilterNet3 + de-click + spectral gate).
	Studio,
}

const fn default_attenuation_limit_db() -> u8 {
	100
}

/// Live acoustic telemetry from the voice capture pipeline for the microphone test and meters.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceTelemetry {
	/// Raw pre-DSP microphone RMS level in dBFS (`-100.0..=0.0`).
	pub input_db: f32,
	/// Post-DSP processed microphone RMS level in dBFS (`-100.0..=0.0`).
	pub output_db: f32,
	/// Smoothed noise reduction applied in dB (`0.0..=90.0`).
	pub reduction_db: f32,
	/// Adaptive ambient noise floor estimate in dBFS (`-90.0..=-20.0`).
	pub noise_floor_db: f32,
	/// Intelligent VAD speech detection state.
	pub speech_active: bool,
	/// Whether initial 500 ms ambient noise floor calibration has finished.
	pub calibrated: bool,
}

impl Default for VoiceTelemetry {
	fn default() -> Self {
		Self {
			input_db: -100.0,
			output_db: -100.0,
			reduction_db: 0.0,
			noise_floor_db: -60.0,
			speech_active: false,
			calibrated: false,
		}
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Processing {
	pub suppression: NoiseSuppression,
	/// WebRTC suppression strength, from low (0) through very high (3).
	pub suppression_level: u8,
	/// DeepFilterNet3 maximum attenuation limit in dB (`6..=100`; `100` = uncapped).
	#[serde(default = "default_attenuation_limit_db")]
	pub attenuation_limit_db: u8,
	pub echo_cancellation: bool,
	pub automatic_gain: bool,
	/// None is an open microphone; otherwise a dBFS threshold with a short release hold.
	pub sensitivity_db: Option<i16>,
}
impl Default for Processing {
	fn default() -> Self {
		Self {
			suppression: NoiseSuppression::RnNoise,
			suppression_level: 2,
			attenuation_limit_db: default_attenuation_limit_db(),
			echo_cancellation: true,
			automatic_gain: true,
			sensitivity_db: Some(-55),
		}
	}
}
impl Processing {
	pub fn is_valid(self) -> bool {
		self.suppression_level <= 3
			&& (6..=100).contains(&self.attenuation_limit_db)
			&& self.sensitivity_db.is_none_or(|db| (-80..=0).contains(&db))
	}
	pub fn studio() -> Self {
		Self {
			suppression: NoiseSuppression::Off,
			suppression_level: 0,
			attenuation_limit_db: default_attenuation_limit_db(),
			echo_cancellation: false,
			automatic_gain: false,
			sensitivity_db: None,
		}
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceProcessing {
	pub profile: InputProfile,
	pub custom: Processing,
}
impl VoiceProcessing {
	pub fn effective(self) -> Processing {
		match self.profile {
			InputProfile::VoiceIsolation => Processing::default(),
			InputProfile::Studio => Processing::studio(),
			InputProfile::Custom => self.custom,
		}
	}
	pub fn from_legacy(noise_suppression: bool) -> Self {
		Self {
			profile: InputProfile::Custom,
			custom: Processing {
				suppression: if noise_suppression {
					NoiseSuppression::RnNoise
				} else {
					NoiseSuppression::Off
				},
				echo_cancellation: true,
				..Processing::studio()
			},
		}
	}
	/// Editing a preset starts from its visible values, rather than hidden custom values.
	pub fn edit(&mut self) -> &mut Processing {
		if self.profile != InputProfile::Custom {
			self.custom = self.effective();
		}
		self.profile = InputProfile::Custom;
		&mut self.custom
	}
}
