//! Unofficial settings-proto/1 interoperability; schema extracted by discord-userdoccers.
//! https://github.com/discord-userdoccers/discord-protos/blob/master/discord_protos/discord_users/v1/PreloadedUserSettings.proto
pub use crate::guild_folders::MAX_SETTINGS_RESPONSE;
use crate::{
	DecodeError,
	guild_folders::{fields, integer_wrapper, message},
};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use model::{
	Id,
	messaging_permissions::{Change, MAX_GUILDS, Snapshot},
};
use serde::Deserialize;
const MAX_SUBTREE: usize = 128 * 1024;
pub struct Settings {
	pub version: u64,
	pub snapshot: Snapshot,
	text: Vec<u8>,
	privacy: Vec<u8>,
}
pub fn decode_response(bytes: &[u8]) -> Result<Settings, DecodeError> {
	#[derive(Deserialize)]
	struct Response {
		settings: String,
		#[serde(default)]
		out_of_date: bool,
	}
	if bytes.len() > MAX_SETTINGS_RESPONSE {
		return Err(DecodeError);
	}
	let response: Response = serde_json::from_slice(bytes).map_err(|_| DecodeError)?;
	if response.out_of_date {
		return Err(DecodeError);
	}
	let wire = STANDARD
		.decode(response.settings)
		.map_err(|_| DecodeError)?;
	let (mut version, mut text, mut privacy) = (None, None, None);
	for field in fields(&wire)? {
		match field.number {
			1 => {
				if version.is_some() {
					return Err(DecodeError);
				}
				let mut data = None;
				for field in fields(field.message()?)? {
					if field.number == 3 {
						if data.is_some() {
							return Err(DecodeError);
						}
						data = Some(u32::try_from(field.integer()?).map_err(|_| DecodeError)?);
					}
				}
				version = Some(u64::from(data.unwrap_or_default()));
			}
			6 | 8 => {
				let target = if field.number == 6 {
					&mut text
				} else {
					&mut privacy
				};
				if target.is_some() {
					return Err(DecodeError);
				}
				let value = field.message()?;
				if value.len() > MAX_SUBTREE {
					return Err(DecodeError);
				}
				*target = Some(value);
			}
			_ => {}
		}
	}
	let text = text.unwrap_or_default();
	let privacy = privacy.unwrap_or_default();
	let mut snapshot = Snapshot::default();
	let mut seen = 0u64;
	for field in fields(text)? {
		if matches!(field.number, 20 | 23 | 27 | 29 | 32) {
			unique(&mut seen, field.number)?;
		}
		match field.number {
			20 => snapshot.view_nsfw_guilds = boolean(u64::from(wrapper(field.message()?)?))?,
			23 => snapshot.view_nsfw_commands = boolean(u64::from(wrapper(field.message()?)?))?,
			27 => {
				snapshot.spam_filter = u32::try_from(field.integer()?).map_err(|_| DecodeError)?
			}
			29 => {
				let (guild, friend_dm, non_friend_dm) = decode_redaction_group(field.message()?)?;
				snapshot.explicit_content_guild = guild;
				snapshot.explicit_content_friend_dm = friend_dm;
				snapshot.explicit_content_non_friend_dm = non_friend_dm;
			}
			32 => {
				let (guild, friend_dm, non_friend_dm) = decode_redaction_group(field.message()?)?;
				snapshot.gore_content_guild = guild;
				snapshot.gore_content_friend_dm = friend_dm;
				snapshot.gore_content_non_friend_dm = non_friend_dm;
			}
			_ => {}
		}
	}
	seen = 0;
	let mut restricted_v2 = None;
	let mut activity_restricted_v2 = None;
	for field in fields(privacy)? {
		if matches!(
			field.number,
			1 | 2 | 4 | 11 | 14 | 17 | 26 | 27 | 28 | 29 | 32 | 33
		) {
			unique(&mut seen, field.number)?;
		}
		match field.number {
			1 => {
				snapshot.allow_activity_party_privacy_friends =
					boolean(u64::from(wrapper(field.message()?)?))?
			}
			2 => {
				snapshot.allow_activity_party_privacy_voice_channel =
					boolean(u64::from(wrapper(field.message()?)?))?
			}
			3 | 16 => {
				let ids = if field.number == 3 {
					&mut snapshot.restricted_guilds
				} else {
					&mut snapshot.unfiltered_guilds
				};
				// Accept both packed and unpacked repeated fixed64 fields.
				let value = if field.raw[0] & 7 == 1 {
					&field.raw[field.raw.len() - 8..]
				} else {
					field.message()?
				};
				if value.len() % 8 != 0 || ids.len() + value.len() / 8 > MAX_GUILDS {
					return Err(DecodeError);
				}
				for bytes in value.as_chunks::<8>().0 {
					let id = Id(u64::from_le_bytes(*bytes));
					if id.0 == 0 {
						return Err(DecodeError);
					}
					ids.push(id);
				}
			}
			4 => snapshot.default_allow_dms = !boolean(field.integer()?)?,
			11 => snapshot.friend_source_flags = wrapper(field.message()?)?,
			14 => {
				snapshot.default_guilds_activity_restricted =
					u32::try_from(field.integer()?).map_err(|_| DecodeError)?
			}
			17 => {
				snapshot.default_filter_requests = !boolean(u64::from(wrapper(field.message()?)?))?
			}
			26 => snapshot.game_friend_dms = boolean(u64::from(wrapper(field.message()?)?))?,
			27 => restricted_v2 = Some(boolean(u64::from(wrapper(field.message()?)?))?),
			28 => snapshot.game_dms = u32::try_from(field.integer()?).map_err(|_| DecodeError)?,
			29 => {
				let v2 = u32::try_from(field.integer()?).map_err(|_| DecodeError)?;
				if v2 > 3 {
					return Err(DecodeError);
				}
				if v2 > 0 {
					activity_restricted_v2 = Some(v2 - 1);
				}
			}
			32 => {
				let visibility = u32::try_from(field.integer()?).map_err(|_| DecodeError)?;
				if visibility > 3 {
					return Err(DecodeError);
				}
				snapshot.private_profile = visibility == 1;
			}
			33 => snapshot.personalized_requests = !boolean(u64::from(wrapper(field.message()?)?))?,
			_ => {}
		}
	}
	if let Some(restricted) = restricted_v2 {
		snapshot.default_allow_dms = !restricted;
	}
	if let Some(activity_restricted) = activity_restricted_v2 {
		snapshot.default_guilds_activity_restricted = activity_restricted;
	}
	for ids in [
		&mut snapshot.restricted_guilds,
		&mut snapshot.unfiltered_guilds,
	] {
		ids.sort_unstable();
		ids.dedup();
		ids.shrink_to_fit();
	}
	if !snapshot.valid() {
		return Err(DecodeError);
	}
	Ok(Settings {
		version: version.ok_or(DecodeError)?,
		snapshot,
		text: text.to_vec(),
		privacy: privacy.to_vec(),
	})
}
fn decode_redaction_group(bytes: &[u8]) -> Result<(u32, u32, u32), DecodeError> {
	let mut seen = 0u64;
	let (mut guild, mut friend_dm, mut non_friend_dm) = (0, 0, 0);
	for field in fields(bytes)? {
		if matches!(field.number, 1..=3) {
			unique(&mut seen, field.number)?;
			let value = u32::try_from(field.integer()?).map_err(|_| DecodeError)?;
			if value > 3 {
				return Err(DecodeError);
			}
			match field.number {
				1 => guild = value,
				2 => friend_dm = value,
				3 => non_friend_dm = value,
				_ => {}
			}
		}
	}
	Ok((guild, friend_dm, non_friend_dm))
}
fn unique(seen: &mut u64, number: u64) -> Result<(), DecodeError> {
	let bit = 1 << number;
	if *seen & bit != 0 {
		return Err(DecodeError);
	}
	*seen |= bit;
	Ok(())
}
fn wrapper(bytes: &[u8]) -> Result<u32, DecodeError> {
	let mut value = None;
	for field in fields(bytes)? {
		if field.number == 1 {
			if value.is_some() {
				return Err(DecodeError);
			}
			value = Some(u32::try_from(field.integer()?).map_err(|_| DecodeError)?);
		}
	}
	Ok(value.unwrap_or_default())
}
fn boolean(value: u64) -> Result<bool, DecodeError> {
	match value {
		0 => Ok(false),
		1 => Ok(true),
		_ => Err(DecodeError),
	}
}
fn integer(number: u64, value: u32, output: &mut Vec<u8>) {
	for mut value in [number << 3, u64::from(value)] {
		while value >= 128 {
			output.push(value as u8 | 0x80);
			value >>= 7;
		}
		output.push(value as u8);
	}
}
fn patch_redaction_submessage(
	parent_wire: &[u8],
	parent_field: u64,
	sub_field: u64,
	value: u32,
	output: &mut Vec<u8>,
) -> Result<(), DecodeError> {
	let existing = fields(parent_wire)?
		.into_iter()
		.find(|field| field.number == parent_field)
		.map(|field| field.message())
		.transpose()?
		.unwrap_or_default();
	let mut sub = Vec::new();
	for field in fields(existing)? {
		if field.number != sub_field {
			sub.extend_from_slice(field.raw);
		}
	}
	integer(sub_field, value, &mut sub);
	message(parent_field, &sub, output);
	Ok(())
}
pub fn encode_patch(current: &Settings, change: &Change) -> Result<String, DecodeError> {
	if !change.valid() {
		return Err(DecodeError);
	}
	let mut wanted = current.snapshot.clone();
	change.apply(&mut wanted);
	if !wanted.valid() {
		return Err(DecodeError);
	}
	let numbers: &[u64] = match change {
		Change::SpamFilter(_) => &[27],
		Change::ViewNsfwGuilds(_) => &[20],
		Change::ViewNsfwCommands(_) => &[23],
		Change::ExplicitContentGuild(_)
		| Change::ExplicitContentFriendDm(_)
		| Change::ExplicitContentNonFriendDm(_) => &[29],
		Change::GoreContentGuild(_)
		| Change::GoreContentFriendDm(_)
		| Change::GoreContentNonFriendDm(_) => &[32],
		Change::AllowActivityPartyPrivacyFriends(_) => &[1],
		Change::AllowActivityPartyPrivacyVoiceChannel(_) => &[2],
		Change::DefaultAllowDms(_) => &[4, 27],
		Change::AllowGuildDms(..) => &[3],
		Change::AllowAllDms { .. } => &[3, 4, 27],
		Change::DefaultGuildsActivityRestricted(_) => &[14, 29],
		Change::DefaultFilterRequests(_) => &[17],
		Change::FilterGuildRequests(..) => &[16],
		Change::FilterAllRequests { .. } => &[16, 17],
		Change::Everyone(_) | Change::FriendsOfFriends(_) | Change::ServerMembers(_) => &[11],
		Change::PersonalizedRequests(_) => &[33],
		Change::GameFriendDms(_) => &[26],
		Change::GameDms(_) => &[28],
		Change::PrivateProfile(_) => &[32],
	};
	let text = matches!(
		change,
		Change::SpamFilter(_)
			| Change::ViewNsfwGuilds(_)
			| Change::ViewNsfwCommands(_)
			| Change::ExplicitContentGuild(_)
			| Change::ExplicitContentFriendDm(_)
			| Change::ExplicitContentNonFriendDm(_)
			| Change::GoreContentGuild(_)
			| Change::GoreContentFriendDm(_)
			| Change::GoreContentNonFriendDm(_)
	);
	let mut subtree = Vec::new();
	for field in fields(if text {
		&current.text
	} else {
		&current.privacy
	})? {
		if !numbers.contains(&field.number) {
			subtree.extend_from_slice(field.raw);
		}
	}
	for &number in numbers {
		match number {
			20 if text => integer_wrapper(20, u64::from(wanted.view_nsfw_guilds), &mut subtree),
			23 if text => integer_wrapper(23, u64::from(wanted.view_nsfw_commands), &mut subtree),
			27 if text => integer(27, wanted.spam_filter, &mut subtree),
			29 if text => {
				let (sub_field, val) = match change {
					Change::ExplicitContentGuild(v) => (1, *v),
					Change::ExplicitContentFriendDm(v) => (2, *v),
					Change::ExplicitContentNonFriendDm(v) => (3, *v),
					_ => return Err(DecodeError),
				};
				patch_redaction_submessage(&current.text, 29, sub_field, val, &mut subtree)?;
			}
			32 if text => {
				let (sub_field, val) = match change {
					Change::GoreContentGuild(v) => (1, *v),
					Change::GoreContentFriendDm(v) => (2, *v),
					Change::GoreContentNonFriendDm(v) => (3, *v),
					_ => return Err(DecodeError),
				};
				patch_redaction_submessage(&current.text, 32, sub_field, val, &mut subtree)?;
			}
			3 | 16 => {
				let ids = if number == 3 {
					&wanted.restricted_guilds
				} else {
					&wanted.unfiltered_guilds
				};
				let packed: Vec<_> = ids.iter().flat_map(|id| id.0.to_le_bytes()).collect();
				message(number, &packed, &mut subtree);
			}
			4 => integer(number, u32::from(!wanted.default_allow_dms), &mut subtree),
			14 => integer(
				number,
				wanted.default_guilds_activity_restricted,
				&mut subtree,
			),
			28 => integer(number, wanted.game_dms, &mut subtree),
			29 => integer(
				number,
				wanted.default_guilds_activity_restricted + 1,
				&mut subtree,
			),
			32 => integer(
				number,
				if wanted.private_profile { 1 } else { 3 },
				&mut subtree,
			),
			_ => {
				let value = match number {
					1 => u32::from(wanted.allow_activity_party_privacy_friends),
					2 => u32::from(wanted.allow_activity_party_privacy_voice_channel),
					11 => wanted.friend_source_flags,
					17 => u32::from(!wanted.default_filter_requests),
					26 => u32::from(wanted.game_friend_dms),
					27 => u32::from(!wanted.default_allow_dms),
					33 => u32::from(!wanted.personalized_requests),
					_ => return Err(DecodeError),
				};
				integer_wrapper(number, u64::from(value), &mut subtree);
			}
		}
	}
	if subtree.len() > MAX_SUBTREE {
		return Err(DecodeError);
	}
	let mut patch = Vec::new();
	message(if text { 6 } else { 8 }, &subtree, &mut patch);
	Ok(STANDARD.encode(patch))
}

#[cfg(test)]
mod tests {
	use super::*;

	fn wrap_response(wire: &[u8]) -> Vec<u8> {
		serde_json::to_vec(&serde_json::json!({"settings": STANDARD.encode(wire)})).unwrap()
	}

	fn apply_wire_patch(
		base_version: u32,
		other_subtree: Option<(u64, &[u8])>,
		patch_b64: &str,
	) -> Settings {
		let patch_bytes = STANDARD.decode(patch_b64).unwrap();
		let mut wire = Vec::new();
		let mut ver = Vec::new();
		integer(3, base_version, &mut ver);
		message(1, &ver, &mut wire);
		if let Some((num, body)) = other_subtree {
			message(num, body, &mut wire);
		}
		wire.extend_from_slice(&patch_bytes);
		decode_response(&wrap_response(&wire)).unwrap()
	}

	#[test]
	fn content_filters_and_privacy_round_trip_while_preserving_unknown_fields() {
		let mut text = Vec::new();
		integer(27, 2, &mut text);
		message(55, b"unknown-text", &mut text);
		let mut explicit = Vec::new();
		integer(1, 2, &mut explicit);
		message(9, b"unknown-explicit", &mut explicit);
		message(29, &explicit, &mut text);

		let mut privacy = Vec::new();
		message(56, b"unknown-privacy", &mut privacy);
		integer_wrapper(1, 1, &mut privacy);

		let mut wire = Vec::new();
		let mut ver = Vec::new();
		integer(3, 10, &mut ver);
		message(1, &ver, &mut wire);
		message(6, &text, &mut wire);
		message(8, &privacy, &mut wire);

		let mut current = decode_response(&wrap_response(&wire)).unwrap();
		assert_eq!(current.snapshot.spam_filter, 2);
		assert_eq!(current.snapshot.explicit_content_guild, 2);
		assert_eq!(current.snapshot.explicit_content_friend_dm, 0);
		assert!(current.snapshot.allow_activity_party_privacy_friends);
		assert!(current.snapshot.allow_activity_party_privacy_voice_channel);
		assert!(!current.snapshot.private_profile);

		// Patch explicit friend DM -> must keep guild=2, unknown-text, and unknown-explicit.
		let patch = encode_patch(&current, &Change::ExplicitContentFriendDm(3)).unwrap();
		current = apply_wire_patch(11, Some((8, &current.privacy)), &patch);
		assert_eq!(current.snapshot.explicit_content_guild, 2);
		assert_eq!(current.snapshot.explicit_content_friend_dm, 3);
		let text_fields = fields(&current.text).unwrap();
		assert!(
			text_fields
				.iter()
				.any(|f| f.number == 55 && f.message().unwrap() == b"unknown-text")
		);
		let exp_raw = text_fields
			.iter()
			.find(|f| f.number == 29)
			.unwrap()
			.message()
			.unwrap();
		assert!(
			fields(exp_raw)
				.unwrap()
				.iter()
				.any(|f| f.number == 9 && f.message().unwrap() == b"unknown-explicit")
		);

		// Patch gore + NSFW toggles.
		for change in [
			Change::GoreContentGuild(2),
			Change::GoreContentFriendDm(1),
			Change::GoreContentNonFriendDm(3),
			Change::ViewNsfwGuilds(true),
			Change::ViewNsfwCommands(true),
		] {
			let patch = encode_patch(&current, &change).unwrap();
			current = apply_wire_patch(12, Some((8, &current.privacy)), &patch);
		}
		assert_eq!(current.snapshot.gore_content_guild, 2);
		assert_eq!(current.snapshot.gore_content_friend_dm, 1);
		assert_eq!(current.snapshot.gore_content_non_friend_dm, 3);
		assert!(current.snapshot.view_nsfw_guilds);
		assert!(current.snapshot.view_nsfw_commands);

		// Patch activity & profile privacy toggles while preserving unknown-privacy.
		for change in [
			Change::DefaultGuildsActivityRestricted(2),
			Change::AllowActivityPartyPrivacyFriends(false),
			Change::AllowActivityPartyPrivacyVoiceChannel(false),
			Change::PrivateProfile(true),
		] {
			let patch = encode_patch(&current, &change).unwrap();
			current = apply_wire_patch(13, Some((6, &current.text)), &patch);
		}
		assert_eq!(current.snapshot.default_guilds_activity_restricted, 2);
		assert!(!current.snapshot.allow_activity_party_privacy_friends);
		assert!(!current.snapshot.allow_activity_party_privacy_voice_channel);
		assert!(current.snapshot.private_profile);
		let privacy_fields = fields(&current.privacy).unwrap();
		assert!(
			privacy_fields
				.iter()
				.any(|f| f.number == 56 && f.message().unwrap() == b"unknown-privacy")
		);

		// Toggle PrivateProfile back to false -> confirms round-trip.
		let patch = encode_patch(&current, &Change::PrivateProfile(false)).unwrap();
		current = apply_wire_patch(14, Some((6, &current.text)), &patch);
		assert!(!current.snapshot.private_profile);
	}
}
