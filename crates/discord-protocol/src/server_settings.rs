//! Guild metadata uses the documented guild route; profile metadata is unofficial.
//! Observed profile schema: https://docs.discord.food/resources/discovery#guild-profile-object
use crate::DecodeError;
use model::{
	Id, Patch,
	server_settings::{ACTIVITY_DISABLED, ACTIVITY_ENABLED, Edit, Settings, Trait},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};

pub const MAX_SETTINGS_WIRE: usize = 1024 * 1024;

#[derive(Deserialize)]
struct Guild {
	id: Id,
	#[serde(default)]
	owner_id: Option<Id>,
	#[serde(default)]
	banner: Option<String>,
	#[serde(default)]
	splash: Option<String>,
	system_channel_id: Option<Id>,
	system_channel_flags: u64,
	features: Vec<String>,
	default_message_notifications: u8,
	afk_channel_id: Option<Id>,
	afk_timeout: u32,
	#[serde(default)]
	verification_level: u8,
	#[serde(default)]
	explicit_content_filter: u8,
	#[serde(default)]
	preferred_locale: Option<String>,
	#[serde(default)]
	premium_progress_bar_enabled: bool,
	#[serde(default)]
	mfa_level: u8,
	#[serde(default)]
	premium_tier: u8,
	#[serde(default)]
	premium_subscription_count: Option<u32>,
}
#[derive(Deserialize)]
struct Profile {
	id: Id,
	name: String,
	icon_hash: Option<String>,
	description: Option<String>,
	brand_color_primary: Option<String>,
	traits: Vec<ProfileTrait>,
	online_count: Option<u64>,
	member_count: Option<u64>,
}
#[derive(Deserialize)]
struct ProfileTrait {
	label: String,
	emoji_name: Option<String>,
	emoji_id: Option<Id>,
	emoji_animated: bool,
	position: u8,
}
pub fn decode_settings(
	guild: Id,
	guild_bytes: &[u8],
	profile_bytes: &[u8],
) -> Result<Settings, DecodeError> {
	if guild_bytes.len() > MAX_SETTINGS_WIRE || profile_bytes.len() > MAX_SETTINGS_WIRE {
		return Err(DecodeError);
	}
	let metadata: Guild = crate::decode(guild_bytes)?;
	let mut profile: Profile = crate::decode(profile_bytes)?;
	if metadata.id != guild
		|| profile.id != guild
		|| profile.traits.len() > 5
		|| metadata.features.len() > 256
	{
		return Err(DecodeError);
	}
	profile.traits.sort_by_key(|value| value.position);
	if profile.traits.iter().enumerate().any(|(position, value)| {
		usize::from(value.position) != position || value.emoji_id.is_some() || value.emoji_animated
	}) {
		return Err(DecodeError);
	}
	let banner_color = profile
		.brand_color_primary
		.map(|color| {
			let hex = color.strip_prefix('#').ok_or(DecodeError)?;
			if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
				return Err(DecodeError);
			}
			u32::from_str_radix(hex, 16).map_err(|_| DecodeError)
		})
		.transpose()?;
	let enabled = metadata
		.features
		.iter()
		.any(|value| value == ACTIVITY_ENABLED);
	let disabled = metadata
		.features
		.iter()
		.any(|value| value == ACTIVITY_DISABLED);
	if enabled && disabled {
		return Err(DecodeError);
	}
	let settings = Settings {
		guild,
		owner_id: metadata.owner_id,
		name: profile.name,
		icon: profile.icon_hash,
		banner: metadata
			.banner
			.filter(|hash| model::valid_avatar_hash(hash)),
		splash: metadata
			.splash
			.filter(|hash| model::valid_avatar_hash(hash)),
		banner_color,
		traits: profile
			.traits
			.into_iter()
			.map(|value| Trait {
				label: value.label,
				emoji: value.emoji_name,
			})
			.collect(),
		description: profile.description.unwrap_or_default(),
		online_count: profile.online_count,
		member_count: profile.member_count,
		system_channel_id: metadata.system_channel_id,
		system_channel_flags: metadata.system_channel_flags,
		activity_feed: if enabled {
			Some(true)
		} else if disabled {
			Some(false)
		} else {
			None
		},
		default_message_notifications: metadata.default_message_notifications,
		afk_channel_id: metadata.afk_channel_id,
		afk_timeout: metadata.afk_timeout,
		verification_level: metadata.verification_level,
		explicit_content_filter: metadata.explicit_content_filter,
		preferred_locale: metadata
			.preferred_locale
			.filter(|locale| model::user_settings::valid_locale_tag(locale))
			.unwrap_or_else(|| "en-US".into()),
		premium_progress_bar_enabled: metadata.premium_progress_bar_enabled,
		mfa_level: metadata.mfa_level,
		premium_tier: metadata.premium_tier,
		premium_subscription_count: metadata.premium_subscription_count.unwrap_or(0),
		features: metadata.features,
	};
	if !settings.valid() {
		return Err(DecodeError);
	}
	Ok(settings)
}

/// Both bodies are partial. Unknown guild flags and features come from a fresh GET.
pub fn encode_edit(edit: &Edit, latest: &Settings) -> Result<(Value, Value), DecodeError> {
	if !edit.valid() || !latest.valid() || !edit.keeps_community_requirements(latest) {
		return Err(DecodeError);
	}
	let mut profile = Map::new();
	let mut guild = Map::new();
	if let Some(name) = &edit.name {
		profile.insert("name".into(), json!(name));
	}
	match &edit.icon {
		Patch::Null => {
			profile.insert("icon".into(), Value::Null);
		}
		Patch::Value(uri) => {
			if !crate::group_actions::valid_icon_data_uri(uri) {
				return Err(DecodeError);
			}
			profile.insert("icon".into(), json!(uri));
		}
		Patch::Absent => {}
	}
	if let Some(color) = edit.banner_color {
		profile.insert("brand_color_primary".into(), json!(format!("#{color:06x}")));
	}
	if let Some(description) = &edit.description {
		profile.insert("description".into(), json!(description));
	}
	if let Some(traits) = &edit.traits {
		profile.insert("traits".into(), Value::Array(traits.iter().enumerate().map(|(position, value)| json!({"label":value.label,"emoji_name":value.emoji,"emoji_id":null,"emoji_animated":false,"position":position})).collect()));
	}
	insert_id(&mut guild, "system_channel_id", &edit.system_channel_id);
	insert_id(&mut guild, "afk_channel_id", &edit.afk_channel_id);
	if let Some(value) = edit.system_channel_flags {
		let mask = model::server_settings::SYSTEM_MESSAGE_MASK;
		guild.insert(
			"system_channel_flags".into(),
			json!((latest.system_channel_flags & !mask) | (value & mask)),
		);
	}
	if let Some(value) = edit.default_message_notifications {
		guild.insert("default_message_notifications".into(), json!(value));
	}
	if let Some(value) = edit.afk_timeout {
		guild.insert("afk_timeout".into(), json!(value));
	}
	if let Some(value) = edit.verification_level {
		guild.insert("verification_level".into(), json!(value));
	}
	if let Some(value) = edit.explicit_content_filter {
		guild.insert("explicit_content_filter".into(), json!(value));
	}
	for (field, patch) in [("banner", &edit.banner), ("splash", &edit.splash)] {
		match patch {
			Patch::Null => {
				guild.insert(field.into(), Value::Null);
			}
			Patch::Value(uri) => {
				if !valid_guild_image_uri(uri) {
					return Err(DecodeError);
				}
				guild.insert(field.into(), json!(uri));
			}
			Patch::Absent => {}
		}
	}
	if let Some(locale) = &edit.preferred_locale {
		guild.insert("preferred_locale".into(), json!(locale));
	}
	if let Some(value) = edit.premium_progress_bar_enabled {
		guild.insert("premium_progress_bar_enabled".into(), json!(value));
	}
	if let Some(owner_id) = edit.owner_id {
		guild.insert("owner_id".into(), json!(owner_id));
	}
	if let Some(value) = edit.activity_feed {
		let mut features: Vec<&str> = latest
			.features
			.iter()
			.map(String::as_str)
			.filter(|value| *value != ACTIVITY_ENABLED && *value != ACTIVITY_DISABLED)
			.collect();
		features.push(if value {
			ACTIVITY_ENABLED
		} else {
			ACTIVITY_DISABLED
		});
		guild.insert("features".into(), json!(features));
	}
	Ok((Value::Object(profile), Value::Object(guild)))
}
fn insert_id(body: &mut Map<String, Value>, key: &str, patch: &Patch<Id>) {
	match patch {
		Patch::Value(id) => {
			body.insert(key.into(), json!(id));
		}
		Patch::Null => {
			body.insert(key.into(), Value::Null);
		}
		Patch::Absent => {}
	}
}
pub fn confirm_guild(bytes: &[u8], guild: Id) -> Result<(), DecodeError> {
	#[derive(Deserialize)]
	struct Identity {
		id: Id,
	}
	let response: Identity = crate::decode(bytes)?;
	if response.id != guild {
		return Err(DecodeError);
	}
	Ok(())
}

pub fn confirm_guild_owner(bytes: &[u8], guild: Id, expected_owner: Id) -> Result<(), DecodeError> {
	#[derive(Deserialize)]
	struct Identity {
		id: Id,
		owner_id: Id,
	}
	let response: Identity = crate::decode(bytes)?;
	if response.id != guild || response.owner_id != expected_owner {
		return Err(DecodeError);
	}
	Ok(())
}

/// Decodes the documented `POST /guilds/{guild}/mfa` response `{"level": 0 | 1}`.
pub fn decode_mfa_level(bytes: &[u8]) -> Result<u8, DecodeError> {
	#[derive(Deserialize)]
	struct MfaResponse {
		level: u8,
	}
	if bytes.len() > 4096 {
		return Err(DecodeError);
	}
	let response: MfaResponse = crate::decode(bytes)?;
	if response.level > model::server_settings::MAX_MFA_LEVEL {
		return Err(DecodeError);
	}
	Ok(response.level)
}

fn valid_guild_image_uri(uri: &str) -> bool {
	use base64::{Engine as _, engine::general_purpose::STANDARD};
	if !model::valid_banner_uri(uri) {
		return false;
	}
	let Some((_, encoded)) = uri.split_once(";base64,") else {
		return false;
	};
	let Ok(bytes) = STANDARD.decode(encoded) else {
		return false;
	};
	!bytes.is_empty() && bytes.len() <= crate::user_settings::MAX_PROFILE_BANNER_RAW_BYTES
}

#[cfg(test)]
mod tests {
	use super::*;

	const GUILD: &[u8] = br#"{"id":"10","system_channel_id":null,"system_channel_flags":0,"features":["COMMUNITY"],"default_message_notifications":1,"afk_channel_id":null,"afk_timeout":300,"verification_level":2,"explicit_content_filter":2}"#;
	const PROFILE: &[u8] = br#"{"id":"10","name":"Synthetic","icon_hash":null,"description":null,"brand_color_primary":null,"traits":[],"online_count":1,"member_count":2}"#;

	#[test]
	fn safety_levels_round_trip_and_keep_community_requirements() {
		let settings = decode_settings(Id(10), GUILD, PROFILE).unwrap();
		assert_eq!(settings.verification_level, 2);
		assert_eq!(settings.explicit_content_filter, 2);
		assert!(settings.community());

		let mut draft = settings.clone();
		draft.verification_level = 4;
		let (profile, guild) = encode_edit(&Edit::between(&settings, &draft), &settings).unwrap();
		assert_eq!(profile, json!({}));
		assert_eq!(guild, json!({"verification_level": 4}));

		draft.verification_level = 0;
		assert!(encode_edit(&Edit::between(&settings, &draft), &settings).is_err());
		draft.verification_level = 1;
		draft.explicit_content_filter = 1;
		assert!(encode_edit(&Edit::between(&settings, &draft), &settings).is_err());

		let mut plain = settings.clone();
		plain.features.clear();
		let (_, guild) = encode_edit(&Edit::between(&plain, &draft), &plain).unwrap();
		assert_eq!(
			guild,
			json!({"verification_level": 1, "explicit_content_filter": 1})
		);
		draft.verification_level = 5;
		assert!(!Edit::between(&plain, &draft).valid());
		let bad_color = br##"{"id":"10","name":"Synthetic","icon_hash":null,"description":null,"brand_color_primary":"#+12345","traits":[],"online_count":1,"member_count":2}"##;
		assert!(decode_settings(Id(10), GUILD, bad_color).is_err());

		let extended = br#"{"id":"10","owner_id":"77","banner":"0123456789abcdef0123456789abcdef","splash":"fedcba9876543210fedcba9876543210","preferred_locale":"fr","premium_progress_bar_enabled":true,"mfa_level":1,"premium_tier":2,"premium_subscription_count":8,"system_channel_id":null,"system_channel_flags":0,"features":["COMMUNITY"],"default_message_notifications":1,"afk_channel_id":null,"afk_timeout":300,"verification_level":2,"explicit_content_filter":2}"#;
		let loaded = decode_settings(Id(10), extended, PROFILE).unwrap();
		assert_eq!(loaded.owner_id, Some(Id(77)));
		assert_eq!(
			loaded.banner.as_deref(),
			Some("0123456789abcdef0123456789abcdef")
		);
		assert_eq!(
			loaded.splash.as_deref(),
			Some("fedcba9876543210fedcba9876543210")
		);
		assert_eq!(loaded.preferred_locale, "fr");
		assert!(loaded.premium_progress_bar_enabled);
		assert_eq!(loaded.mfa_level, 1);
		assert_eq!(loaded.premium_tier, 2);
		assert_eq!(loaded.premium_subscription_count, 8);

		let edit = Edit {
			banner: Patch::Null,
			splash: Patch::Value(
				crate::user_settings::banner_data_uri(b"\x89PNG\r\n\x1a\n1234", "image/png")
					.unwrap(),
			),
			preferred_locale: Some("ja".into()),
			premium_progress_bar_enabled: Some(false),
			owner_id: Some(Id(88)),
			..Default::default()
		};
		let (_, patch) = encode_edit(&edit, &loaded).unwrap();
		assert_eq!(patch["banner"], Value::Null);
		assert!(
			patch["splash"]
				.as_str()
				.unwrap()
				.starts_with("data:image/png;base64,")
		);
		assert_eq!(patch["preferred_locale"], json!("ja"));
		assert_eq!(patch["premium_progress_bar_enabled"], json!(false));
		assert_eq!(patch["owner_id"], json!("88"));

		assert_eq!(decode_mfa_level(br#"{"level":1}"#).unwrap(), 1);
		assert!(decode_mfa_level(br#"{"level":2}"#).is_err());
		assert!(confirm_guild_owner(br#"{"id":"10","owner_id":"88"}"#, Id(10), Id(88)).is_ok());
		assert!(confirm_guild_owner(br#"{"id":"10","owner_id":"77"}"#, Id(10), Id(88)).is_err());
	}
}
