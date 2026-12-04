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

/// Minimum supported ServerColumns count.
pub const MIN_SERVER_COLUMNS: u8 = 1;
/// Maximum supported ServerColumns count.
pub const MAX_SERVER_COLUMNS: u8 = 4;
/// Default single-column Discord server rail.
pub const DEFAULT_SERVER_COLUMNS: u8 = 1;
/// Maximum number of folder IDs that may store a custom folder icon locally.
pub const MAX_CUSTOM_FOLDER_ICONS: usize = 64;
/// Maximum UTF-8 byte length of a single custom folder icon string (emoji or short glyph).
pub const MAX_CUSTOM_FOLDER_ICON_BYTES: usize = 16;
/// Maximum UTF-8 byte length of a serialized folder ID key in the custom icon map.
pub const MAX_CUSTOM_FOLDER_ID_BYTES: usize = 32;

/// Clamp `ServerColumns` to the supported `1..=4` column grid range.
pub fn clamp_server_columns(columns: u8) -> u8 {
	columns.clamp(MIN_SERVER_COLUMNS, MAX_SERVER_COLUMNS)
}

/// Trim, strip control characters, and truncate a custom folder icon on a UTF-8 char boundary
/// to at most [`MAX_CUSTOM_FOLDER_ICON_BYTES`] bytes.
pub fn sanitize_custom_folder_icon(raw: &str) -> String {
	let mut out = String::new();
	for ch in raw.trim().chars() {
		if ch.is_control() {
			continue;
		}
		if out.len() + ch.len_utf8() > MAX_CUSTOM_FOLDER_ICON_BYTES {
			break;
		}
		out.push(ch);
	}
	out
}

/// Return whether a custom folder icon map satisfies entry-count, key-length, and icon-byte limits.
pub fn custom_folder_icons_valid(icons: &std::collections::BTreeMap<String, String>) -> bool {
	icons.len() <= MAX_CUSTOM_FOLDER_ICONS
		&& icons.iter().all(|(folder_id, icon)| {
			!folder_id.is_empty()
				&& folder_id.len() <= MAX_CUSTOM_FOLDER_ID_BYTES
				&& !folder_id.chars().any(char::is_control)
				&& !icon.is_empty()
				&& icon.len() <= MAX_CUSTOM_FOLDER_ICON_BYTES
				&& !icon.chars().any(char::is_control)
		})
}

/// Return a bounded, sanitized copy of a custom folder icon map (at most 64 folders, 16 bytes/icon).
pub fn sanitize_custom_folder_icons(
	icons: &std::collections::BTreeMap<String, String>,
) -> std::collections::BTreeMap<String, String> {
	let mut cleaned = std::collections::BTreeMap::new();
	for (folder_id, icon) in icons {
		if cleaned.len() >= MAX_CUSTOM_FOLDER_ICONS {
			break;
		}
		let id = folder_id.trim();
		if id.is_empty()
			|| id.len() > MAX_CUSTOM_FOLDER_ID_BYTES
			|| id.chars().any(char::is_control)
		{
			continue;
		}
		let icon = sanitize_custom_folder_icon(icon);
		if !icon.is_empty() {
			cleaned.insert(id.to_owned(), icon);
		}
	}
	cleaned
}
