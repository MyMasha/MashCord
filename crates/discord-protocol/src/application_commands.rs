//! Unofficial account command indexes; JSON schemas become bounded typed commands.
//! Reference: discord.py-self http.py application_command_index and commands.py.
use crate::{DecodeError, permissions::List};
use model::{
	Id,
	application_commands::{
		CHAT_INPUT, Command, CommandPermissions, MAX_CATALOG_BYTES, MAX_COMMAND_BYTES,
		MAX_COMMANDS, MAX_PERMISSION_OVERWRITES, MESSAGE, USER, valid_catalog,
	},
};
use serde::{
	Deserialize, Deserializer,
	de::{IgnoredAny, MapAccess, SeqAccess, Visitor},
};
use serde_json::value::RawValue;
use std::{
	collections::{BTreeMap, BTreeSet},
	sync::Arc,
};

const MAX_RAW_ENTRIES: usize = MAX_COMMANDS * 4;

fn chat_input() -> u8 {
	CHAT_INPUT
}
fn null_chat_input<'de, D: Deserializer<'de>>(d: D) -> Result<u8, D::Error> {
	Ok(Option::<u8>::deserialize(d)?.unwrap_or(CHAT_INPUT))
}

#[derive(Deserialize)]
struct Bits(#[serde(deserialize_with = "crate::permissions::bits")] u128);

#[derive(Default, Deserialize)]
struct Permissions {
	#[serde(default)]
	user: Option<bool>,
	#[serde(default, deserialize_with = "permission_map")]
	roles: BTreeMap<Id, bool>,
	#[serde(default, deserialize_with = "permission_map")]
	channels: BTreeMap<Id, bool>,
}
impl Permissions {
	fn checked(self) -> Result<CommandPermissions, DecodeError> {
		let permissions = CommandPermissions {
			user: self.user,
			roles: self.roles,
			channels: self.channels,
		};
		permissions
			.valid()
			.then_some(permissions)
			.ok_or(DecodeError)
	}
}
fn permission_map<'de, D: Deserializer<'de>>(d: D) -> Result<BTreeMap<Id, bool>, D::Error> {
	struct PermissionMap;
	impl<'de> Visitor<'de> for PermissionMap {
		type Value = BTreeMap<Id, bool>;
		fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
			f.write_str("bounded command permission overrides")
		}
		fn visit_unit<E>(self) -> Result<Self::Value, E> {
			Ok(BTreeMap::new())
		}
		fn visit_none<E>(self) -> Result<Self::Value, E> {
			Ok(BTreeMap::new())
		}
		fn visit_some<D2: Deserializer<'de>>(self, d: D2) -> Result<Self::Value, D2::Error> {
			d.deserialize_map(self)
		}
		fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
			let mut permissions = BTreeMap::new();
			while let Some((id, allowed)) = map.next_entry()? {
				if permissions.len() == MAX_PERMISSION_OVERWRITES
					|| permissions.insert(id, allowed).is_some()
				{
					return Err(serde::de::Error::custom(
						"Invalid command permission overrides",
					));
				}
			}
			Ok(permissions)
		}
	}
	d.deserialize_option(PermissionMap)
}

fn raw_entries<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Box<RawValue>>, D::Error> {
	struct Entries;
	impl<'de> Visitor<'de> for Entries {
		type Value = Vec<Box<RawValue>>;
		fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
			f.write_str("a bounded list of JSON objects")
		}
		fn visit_unit<E>(self) -> Result<Self::Value, E> {
			Ok(Vec::new())
		}
		fn visit_none<E>(self) -> Result<Self::Value, E> {
			Ok(Vec::new())
		}
		fn visit_some<D2: Deserializer<'de>>(self, d: D2) -> Result<Self::Value, D2::Error> {
			d.deserialize_seq(self)
		}
		fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
			let mut values = Vec::new();
			while values.len() < MAX_RAW_ENTRIES {
				let Some(value) = seq.next_element::<Box<RawValue>>()? else {
					return Ok(values);
				};
				values.push(value);
			}
			while seq.next_element::<IgnoredAny>()?.is_some() {}
			Ok(values)
		}
	}
	d.deserialize_option(Entries)
}

#[derive(Deserialize)]
struct Application {
	id: Id,
	name: String,
	#[serde(default)]
	icon: Option<String>,
	#[serde(default)]
	permissions: Option<Permissions>,
}
#[derive(Deserialize)]
struct ApplicationIdOnly {
	id: Id,
}
#[derive(Deserialize)]
struct Index {
	#[serde(default, deserialize_with = "raw_entries")]
	application_commands: Vec<Box<RawValue>>,
	#[serde(default, deserialize_with = "raw_entries")]
	applications: Vec<Box<RawValue>>,
}
#[derive(Deserialize)]
struct Header {
	#[serde(
		rename = "type",
		default = "chat_input",
		deserialize_with = "null_chat_input"
	)]
	kind: u8,
	#[serde(default)]
	guild_id: Option<Id>,
	#[serde(default)]
	contexts: Option<List<u8, 16>>,
	#[serde(default)]
	dm_permission: Option<bool>,
	#[serde(default, deserialize_with = "crate::lossy::null_default")]
	nsfw: bool,
	#[serde(default)]
	default_member_permissions: Option<Bits>,
	#[serde(default)]
	permissions: Option<Permissions>,
}

pub fn decode(bytes: &[u8], guild: Option<Id>) -> Result<Vec<Command>, DecodeError> {
	let index: Index = crate::decode(bytes)?;
	let empty_permissions = Arc::new(CommandPermissions::default());
	let mut applications = BTreeMap::new();
	let mut invalid_applications = BTreeSet::new();
	let mut application_bytes = 0usize;
	for raw in index.applications {
		let Ok(application) = serde_json::from_str::<Application>(raw.get()) else {
			if let Ok(only) = serde_json::from_str::<ApplicationIdOnly>(raw.get()) {
				invalid_applications.insert(only.id);
			}
			continue;
		};
		let Ok(permissions) = application.permissions.unwrap_or_default().checked() else {
			invalid_applications.insert(application.id);
			continue;
		};
		if application.id.0 == 0
			|| application.name.is_empty()
			|| application.name.chars().count() > 100
			|| application.name.chars().any(char::is_control)
		{
			invalid_applications.insert(application.id);
			continue;
		}
		let next_bytes = application_bytes
			.saturating_add(application.name.capacity())
			.saturating_add(application.icon.as_ref().map_or(0, String::capacity))
			.saturating_add(permissions.bytes())
			.saturating_add(512);
		if next_bytes > MAX_CATALOG_BYTES {
			break;
		}
		let permissions = if permissions == CommandPermissions::default() {
			Arc::clone(&empty_permissions)
		} else {
			Arc::new(permissions)
		};
		if applications
			.insert(
				application.id,
				(
					application.name,
					application
						.icon
						.filter(|hash| model::valid_avatar_hash(hash)),
					permissions,
				),
			)
			.is_none()
		{
			application_bytes = next_bytes;
		}
	}
	let mut commands = Vec::new();
	let mut seen_ids = BTreeSet::new();
	let mut seen_perm_arcs = BTreeSet::new();
	let mut command_bytes = 0usize;
	for raw in index.application_commands {
		let raw_json = raw.get();
		let Ok(header) = serde_json::from_str::<Header>(raw_json) else {
			continue;
		};
		let context_ok = header.contexts.as_ref().is_none_or(|contexts| {
			if guild.is_some() {
				contexts.0.contains(&0)
			} else {
				contexts.0.contains(&1) || contexts.0.contains(&2)
			}
		});
		// Account/channel age eligibility is not represented by this client yet.
		if !matches!(header.kind, CHAT_INPUT | USER | MESSAGE)
			|| header.nsfw
			|| header.guild_id.is_some_and(|id| Some(id) != guild)
			|| !context_ok
			|| (guild.is_none() && header.contexts.is_none() && header.dm_permission == Some(false))
		{
			continue;
		}
		let Ok(permissions) = header.permissions.unwrap_or_default().checked() else {
			continue;
		};
		let Ok(mut command) = serde_json::from_str::<Command>(raw_json) else {
			continue;
		};
		if invalid_applications.contains(&command.application_id) || !seen_ids.insert(command.id) {
			continue;
		}
		command.default_member_permissions = header.default_member_permissions.map(|bits| bits.0);
		command.permissions = permissions;
		if let Some((name, icon, app_permissions)) = applications.get(&command.application_id) {
			command.application_name = name.clone();
			command.application_icon = icon.clone();
			command.application_permissions = Arc::clone(app_permissions);
		} else {
			command.application_name = command.application_id.to_string();
			command.application_permissions = Arc::clone(&empty_permissions);
		}
		if raw_json.len() <= MAX_COMMAND_BYTES {
			command.raw = raw_json.to_owned();
			if command.bytes() > MAX_COMMAND_BYTES {
				command.raw = String::new();
			}
		}
		if !command.valid() {
			continue;
		}
		let perm_ptr = Arc::as_ptr(&command.application_permissions) as usize;
		let perm_bytes = if seen_perm_arcs.contains(&perm_ptr) {
			0
		} else {
			command.application_permissions.bytes()
		};
		let next_bytes = command_bytes
			.saturating_add(command.own_bytes())
			.saturating_add(perm_bytes);
		if commands.len() >= MAX_COMMANDS || next_bytes > MAX_CATALOG_BYTES {
			break;
		}
		seen_perm_arcs.insert(perm_ptr);
		command_bytes = next_bytes;
		commands.push(command);
	}
	commands.shrink_to_fit();
	if !valid_catalog(&commands) {
		return Err(DecodeError);
	}
	Ok(commands)
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn resilient_decoder_handles_nulls_missing_type_dedup_raw_context_cmds_and_bad_entries() {
		let payload = json!({
			"application_commands": [
				// Missing type defaults to CHAT_INPUT (1); explicit nulls tolerated.
				{
					"id": "10",
					"version": "11",
					"application_id": "12",
					"name": "meteo",
					"name_default": "weather",
					"description": "Line1\nLine2",
					"description_default": "Forecast",
					"nsfw": null,
					"options": [
						{
							"type": 3,
							"name": "ville",
							"name_default": "city",
							"description": "",
							"required": null,
							"autocomplete": null,
							"options": null,
							"choices": null,
							"channel_types": null
						}
					],
					"permissions": { "user": null, "roles": null, "channels": null }
				},
				// Duplicate id is silently deduplicated.
				{
					"id": "10",
					"version": "11",
					"application_id": "12",
					"name": "duplicate",
					"description": "Should be skipped"
				},
				// Malformed entry does not poison the rest of the catalog.
				{
					"id": "not-a-snowflake",
					"type": 1,
					"name": "broken"
				},
				// Unknown option type skipped per entry.
				{
					"id": "15",
					"version": "1",
					"application_id": "12",
					"type": 1,
					"name": "future",
					"description": "Future option",
					"options": [{"type": 99, "name": "x", "description": "x"}]
				},
				// User context command (type 2) and Message context command (type 3) preserved.
				{
					"id": "20",
					"version": "1",
					"application_id": "12",
					"type": 2,
					"name": "Inspect Member",
					"description": "",
					"contexts": [0, 2, 3]
				},
				{
					"id": "21",
					"version": "1",
					"application_id": "12",
					"type": 3,
					"name": "Bookmark Message",
					"contexts": [0, 2]
				}
			],
			"applications": [
				{
					"id": "12",
					"name": "Weather Bot",
					"permissions": { "roles": null, "channels": null }
				}
			]
		});
		let commands = decode(&serde_json::to_vec(&payload).unwrap(), Some(Id(99))).unwrap();
		assert_eq!(commands.len(), 3);
		assert_eq!(commands[0].id, Id(10));
		assert_eq!(commands[0].kind, CHAT_INPUT);
		assert_eq!(commands[0].name_default.as_deref(), Some("weather"));
		assert_eq!(commands[0].options[0].name_default.as_deref(), Some("city"));
		assert!(!commands[0].raw.is_empty());
		assert_eq!(commands[1].id, Id(20));
		assert_eq!(commands[1].kind, USER);
		assert_eq!(commands[2].id, Id(21));
		assert_eq!(commands[2].kind, MESSAGE);
		assert!(Arc::ptr_eq(
			&commands[0].application_permissions,
			&commands[1].application_permissions
		));

		// Context 2 (PRIVATE_CHANNEL) commands survive DM decode even with legacy dm_permission: false.
		let dm_payload = json!({
			"application_commands": [
				{
					"id": "30",
					"version": "1",
					"application_id": "12",
					"type": 1,
					"name": "private",
					"description": "Private DM",
					"contexts": [2],
					"dm_permission": false
				}
			]
		});
		let dm_commands = decode(&serde_json::to_vec(&dm_payload).unwrap(), None).unwrap();
		assert_eq!(dm_commands.len(), 1);

		// Null application_commands array decodes as empty index.
		assert!(
			decode(br#"{"application_commands":null}"#, None)
				.unwrap()
				.is_empty()
		);
	}
}
