//! Device-local appearance controls shared across persistence and UI: UI density and
//! configurable Nitro-style multi-stop gradient presets.

/// Official Discord-style UI spacing density across lists, controls and padding.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum UiDensity {
	Compact = 0,
	#[default]
	Default = 1,
	Spacious = 2,
}

impl UiDensity {
	pub const ALL: [Self; 3] = [Self::Compact, Self::Default, Self::Spacious];

	/// Stable storage key; unknown keys from a newer build fall back to [`Self::Default`].
	pub fn key(self) -> &'static str {
		match self {
			Self::Compact => "compact",
			Self::Default => "default",
			Self::Spacious => "spacious",
		}
	}

	pub fn label(self) -> &'static str {
		match self {
			Self::Compact => "Compact",
			Self::Default => "Default",
			Self::Spacious => "Spacious",
		}
	}

	pub fn from_u8(value: u8) -> Self {
		Self::ALL
			.into_iter()
			.find(|density| *density as u8 == value)
			.unwrap_or_default()
	}
}

impl serde::Serialize for UiDensity {
	fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		serializer.serialize_str(self.key())
	}
}

impl<'de> serde::Deserialize<'de> for UiDensity {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		let value = <String as serde::Deserialize>::deserialize(deserializer)?;
		Ok(Self::ALL
			.into_iter()
			.find(|candidate| candidate.key() == value)
			.unwrap_or_default())
	}
}

/// Configurable Nitro-style multi-stop backdrop gradient (2–5 RGB stops, angle and blend).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CustomGradient {
	/// 2 to 5 sRGB stops ordered along the gradient axis.
	pub stops: Vec<[u8; 3]>,
	/// Direction in degrees (`0..=360`, where `135` runs top-left to bottom-right).
	pub angle_deg: u16,
	/// Tint intensity (`0..=100`, where `100` uses full stop colours and `0` blends to dark neutral).
	pub blend: u8,
}

impl CustomGradient {
	pub const MIN_STOPS: usize = 2;
	pub const MAX_STOPS: usize = 5;
	pub const DEFAULT_STOPS: [[u8; 3]; 3] =
		[[0x58, 0x65, 0xF2], [0x9B, 0x59, 0xB6], [0x1B, 0x14, 0x40]];

	pub fn is_valid(&self) -> bool {
		(Self::MIN_STOPS..=Self::MAX_STOPS).contains(&self.stops.len())
			&& self.angle_deg <= 360
			&& self.blend <= 100
	}

	/// Return a bounded copy guaranteed to hold 2–5 stops, `angle_deg <= 360` and `blend <= 100`.
	pub fn clamped(&self) -> Self {
		let mut stops = if self.stops.is_empty() {
			Self::DEFAULT_STOPS.to_vec()
		} else {
			self.stops.iter().copied().take(Self::MAX_STOPS).collect()
		};
		if stops.len() < Self::MIN_STOPS {
			let only = stops[0];
			stops.push(only);
		}
		Self {
			stops,
			angle_deg: self.angle_deg.min(360),
			blend: self.blend.min(100),
		}
	}
}

impl Default for CustomGradient {
	fn default() -> Self {
		Self {
			stops: Self::DEFAULT_STOPS.to_vec(),
			angle_deg: 135,
			blend: 85,
		}
	}
}
