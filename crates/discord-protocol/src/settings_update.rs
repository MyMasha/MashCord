//! Unofficial USER_SETTINGS_PROTO_UPDATE interoperability: which account settings another
//! session changed. Values are re-read over REST; this only says what to refresh.
use crate::{DecodeError, guild_folders::fields};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::Deserialize;

const MAX_UPDATE_BYTES: usize = crate::guild_folders::MAX_SETTINGS_RESPONSE;
const PRELOADED_SETTINGS: u8 = 1;
const VOICE_FIELD: u64 = 5;
const TEXT_AND_IMAGES_FIELD: u64 = 6;
const PRIVACY_FIELD: u64 = 8;
const STATUS_FIELD: u64 = 11;
const LOCALIZATION_FIELD: u64 = 12;
/// `PreloadedUserSettings.proto` field 13 is `AppearanceSettings` (field 9 is `DebugSettings`).
const APPEARANCE_FIELD: u64 = 13;
const FOLDERS_FIELD: u64 = 14;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Touched {
	pub voice_and_video: bool,
	pub text_and_images: bool,
	pub privacy: bool,
	pub appearance: bool,
	pub status: bool,
	pub localization: bool,
	pub folders: bool,
}

impl Touched {
	pub const fn everything() -> Self {
		Self {
			voice_and_video: true,
			text_and_images: true,
			privacy: true,
			appearance: true,
			status: true,
			localization: true,
			folders: true,
		}
	}

	pub const fn any(self) -> bool {
		self.voice_and_video
			|| self.text_and_images
			|| self.privacy
			|| self.appearance
			|| self.status
			|| self.localization
			|| self.folders
	}
}

/// `None` for other settings types. An undecodable preloaded-settings proto refreshes all
/// tracked subtrees so a schema change degrades into extra reads instead of missed updates.
pub fn decode(bytes: &[u8]) -> Result<Option<Touched>, DecodeError> {
	#[derive(Deserialize)]
	struct Update {
		settings: Proto,
	}
	#[derive(Deserialize)]
	struct Proto {
		#[serde(rename = "type")]
		kind: u8,
		proto: String,
	}
	if bytes.len() > MAX_UPDATE_BYTES {
		return Err(DecodeError);
	}
	let update: Update = serde_json::from_slice(bytes).map_err(|_| DecodeError)?;
	if update.settings.kind != PRELOADED_SETTINGS {
		return Ok(None);
	}
	let everything = Touched::everything();
	let Ok(wire) = STANDARD.decode(update.settings.proto) else {
		return Ok(Some(everything));
	};
	let Ok(fields) = fields(&wire) else {
		return Ok(Some(everything));
	};
	Ok(Some(Touched {
		voice_and_video: fields.iter().any(|field| field.number == VOICE_FIELD),
		text_and_images: fields
			.iter()
			.any(|field| field.number == TEXT_AND_IMAGES_FIELD),
		privacy: fields.iter().any(|field| field.number == PRIVACY_FIELD),
		appearance: fields.iter().any(|field| field.number == APPEARANCE_FIELD),
		status: fields.iter().any(|field| field.number == STATUS_FIELD),
		localization: fields
			.iter()
			.any(|field| field.number == LOCALIZATION_FIELD),
		folders: fields.iter().any(|field| field.number == FOLDERS_FIELD),
	}))
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::guild_folders::message;

	fn update(kind: u8, wire: &[u8]) -> Vec<u8> {
		serde_json::to_vec(&serde_json::json!({
			"settings": {"type": kind, "proto": STANDARD.encode(wire)},
			"partial": true,
		}))
		.unwrap()
	}

	#[test]
	fn reports_all_tracked_preloaded_settings_subtrees() {
		let mut voice = Vec::new();
		message(5, &[], &mut voice);
		let mut text = Vec::new();
		message(6, &[], &mut text);
		let mut privacy = Vec::new();
		message(8, &[], &mut privacy);
		let mut debug = Vec::new();
		message(9, &[8, 1], &mut debug);
		let mut status = Vec::new();
		message(11, &[10, 5, 10, 3, b'd', b'n', b'd'], &mut status);
		let mut localization = Vec::new();
		message(12, &[], &mut localization);
		let mut appearance = Vec::new();
		message(13, &[8, 1], &mut appearance);
		let mut folders = Vec::new();
		message(14, &[], &mut folders);

		assert_eq!(
			decode(&update(1, &status)).unwrap(),
			Some(Touched {
				status: true,
				..Default::default()
			})
		);
		assert_eq!(
			decode(&update(1, &[folders.clone(), status.clone()].concat())).unwrap(),
			Some(Touched {
				status: true,
				folders: true,
				..Default::default()
			})
		);
		let multi = [voice, text, privacy, localization, appearance].concat();
		assert_eq!(
			decode(&update(1, &multi)).unwrap(),
			Some(Touched {
				voice_and_video: true,
				text_and_images: true,
				privacy: true,
				localization: true,
				appearance: true,
				status: false,
				folders: false,
			})
		);
		// Unrelated field 9 (DebugSettings) does not trigger any tracked refresh.
		assert_eq!(
			decode(&update(1, &debug)).unwrap(),
			Some(Touched::default())
		);
		assert_eq!(decode(&update(2, &folders)).unwrap(), None);
		assert_eq!(
			decode(&update(1, &[0xff])).unwrap(),
			Some(Touched::everything())
		);
		assert!(decode(b"{}").is_err());
	}
}
