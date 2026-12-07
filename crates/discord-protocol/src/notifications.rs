//! Unofficial normal-user settings/session payloads; unknown guild preferences disable OS alerts.
use model::Id;
use serde::{
	Deserialize, Deserializer,
	de::{DeserializeSeed, MapAccess, SeqAccess, Visitor},
};

const MAX_ENTRIES: usize = model::account::MAX_ENTRIES;

#[derive(Deserialize)]
pub struct MuteConfig {
	#[serde(default)]
	pub end_time: Option<crate::Timestamp>,
}
impl MuteConfig {
	pub fn until(&self) -> Option<i64> {
		self.end_time
			.as_ref()
			.and_then(|at| i64::try_from(at.0 / 1_000_000_000).ok())
	}
}
#[derive(Deserialize)]
#[serde(from = "OverrideWire")]
pub struct Override {
	pub channel_id: Id,
	pub mute_config: Option<MuteConfig>,
	pub muted: Option<bool>,
	pub message_notifications: Option<u8>,
	/// Channel override flags; `OPT_IN_ENABLED` (1 << 12) lists the channel in opt-in mode.
	pub flags: Option<u32>,
	absent: u8,
}
#[derive(Deserialize)]
struct OverrideWire {
	channel_id: Id,
	#[serde(default)]
	mute_config: Option<MuteConfig>,
	#[serde(default)]
	muted: model::Patch<bool>,
	#[serde(default)]
	message_notifications: model::Patch<u8>,
	#[serde(default)]
	flags: model::Patch<u32>,
}
impl From<OverrideWire> for Override {
	fn from(wire: OverrideWire) -> Self {
		let mut absent = 0;
		let muted = match wire.muted {
			model::Patch::Value(value) => Some(value),
			model::Patch::Null => None,
			model::Patch::Absent => {
				absent |= 1;
				None
			}
		};
		let message_notifications = match wire.message_notifications {
			model::Patch::Value(value) => Some(value),
			model::Patch::Null => None,
			model::Patch::Absent => {
				absent |= 2;
				None
			}
		};
		let flags = match wire.flags {
			model::Patch::Value(value) => Some(value),
			model::Patch::Null => None,
			model::Patch::Absent => {
				absent |= 4;
				None
			}
		};
		Self {
			channel_id: wire.channel_id,
			mute_config: wire.mute_config,
			muted,
			message_notifications,
			flags,
			absent,
		}
	}
}
#[derive(Deserialize)]
pub struct Overrides(
	#[serde(deserialize_with = "crate::read_state::account_entries")] pub Vec<Override>,
);
fn take_slot<E: serde::de::Error>(remaining: &mut usize) -> Result<(), E> {
	if *remaining == 0 {
		return Err(E::custom("Notification settings capacity exceeded"));
	}
	*remaining -= 1;
	Ok(())
}
struct OptionalId(Option<Id>);
impl<'de> Deserialize<'de> for OptionalId {
	fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
		crate::read_state::optional_id(d).map(Self)
	}
}
struct OverridesSeed<'a>(&'a mut usize);
impl<'de> DeserializeSeed<'de> for OverridesSeed<'_> {
	type Value = Overrides;
	fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
		struct List<'a>(&'a mut usize);
		impl<'de> Visitor<'de> for List<'_> {
			type Value = Overrides;
			fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				f.write_str("bounded channel notification overrides")
			}
			fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
				let mut values = Vec::new();
				while let Some(value) = seq.next_element::<Override>()? {
					take_slot::<A::Error>(self.0)?;
					values.push(value);
				}
				Ok(Overrides(values))
			}
		}
		d.deserialize_seq(List(self.0))
	}
}
#[derive(Deserialize)]
#[serde(field_identifier, rename_all = "snake_case")]
enum SettingField {
	GuildId,
	MuteConfig,
	Muted,
	SuppressEveryone,
	SuppressRoles,
	HideMutedChannels,
	MessageNotifications,
	Flags,
	ChannelOverrides,
	#[serde(other)]
	Ignore,
}
struct SettingSeed<'a>(&'a mut usize);
impl<'de> DeserializeSeed<'de> for SettingSeed<'_> {
	type Value = Setting;
	fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
		struct SettingVisitor<'a>(&'a mut usize);
		impl<'de> Visitor<'de> for SettingVisitor<'_> {
			type Value = Setting;
			fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				f.write_str("a guild notification setting")
			}
			fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
				take_slot::<M::Error>(self.0)?;
				let mut guild_id: Option<Option<Id>> = None;
				let mut mute_config: Option<Option<MuteConfig>> = None;
				let mut muted: Option<Option<bool>> = None;
				let mut suppress_everyone: Option<Option<bool>> = None;
				let mut suppress_roles: Option<Option<bool>> = None;
				let mut hide_muted_channels: Option<Option<bool>> = None;
				let mut message_notifications: Option<Option<u8>> = None;
				let mut flags: Option<Option<u32>> = None;
				let mut channel_overrides: Option<Overrides> = None;
				while let Some(key) = map.next_key::<SettingField>()? {
					match key {
						SettingField::GuildId => {
							if guild_id.is_some() {
								return Err(serde::de::Error::duplicate_field("guild_id"));
							}
							guild_id = Some(map.next_value::<OptionalId>()?.0);
						}
						SettingField::MuteConfig => {
							if mute_config.is_some() {
								return Err(serde::de::Error::duplicate_field("mute_config"));
							}
							mute_config = Some(map.next_value()?);
						}
						SettingField::Muted => {
							if muted.is_some() {
								return Err(serde::de::Error::duplicate_field("muted"));
							}
							muted = Some(map.next_value()?);
						}
						SettingField::SuppressEveryone => {
							if suppress_everyone.is_some() {
								return Err(serde::de::Error::duplicate_field("suppress_everyone"));
							}
							suppress_everyone = Some(map.next_value()?);
						}
						SettingField::SuppressRoles => {
							if suppress_roles.is_some() {
								return Err(serde::de::Error::duplicate_field("suppress_roles"));
							}
							suppress_roles = Some(map.next_value()?);
						}
						SettingField::HideMutedChannels => {
							if hide_muted_channels.is_some() {
								return Err(serde::de::Error::duplicate_field(
									"hide_muted_channels",
								));
							}
							hide_muted_channels = Some(map.next_value()?);
						}
						SettingField::MessageNotifications => {
							if message_notifications.is_some() {
								return Err(serde::de::Error::duplicate_field(
									"message_notifications",
								));
							}
							message_notifications = Some(map.next_value()?);
						}
						SettingField::Flags => {
							if flags.is_some() {
								return Err(serde::de::Error::duplicate_field("flags"));
							}
							flags = Some(map.next_value()?);
						}
						SettingField::ChannelOverrides => {
							if channel_overrides.is_some() {
								return Err(serde::de::Error::duplicate_field("channel_overrides"));
							}
							channel_overrides = Some(map.next_value_seed(OverridesSeed(self.0))?);
						}
						SettingField::Ignore => {
							map.next_value::<serde::de::IgnoredAny>()?;
						}
					}
				}
				fn field<T>(value: Option<Option<T>>, bit: u8, absent: &mut u8) -> Option<T> {
					match value {
						None => {
							*absent |= bit;
							None
						}
						Some(inner) => inner,
					}
				}
				let mut absent = 0;
				Ok(Setting {
					guild_id: guild_id.flatten(),
					mute_config: mute_config.flatten(),
					muted: field(muted, 1, &mut absent),
					suppress_everyone: field(suppress_everyone, 2, &mut absent),
					suppress_roles: field(suppress_roles, 4, &mut absent),
					hide_muted_channels: field(hide_muted_channels, 8, &mut absent),
					message_notifications: field(message_notifications, 16, &mut absent),
					flags: field(flags, 32, &mut absent),
					channel_overrides,
					absent,
				})
			}
		}
		d.deserialize_map(SettingVisitor(self.0))
	}
}
struct SettingsSeed<'a>(&'a mut usize);
impl<'de> DeserializeSeed<'de> for SettingsSeed<'_> {
	type Value = Vec<Setting>;
	fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Self::Value, D::Error> {
		struct List<'a>(&'a mut usize);
		impl<'de> Visitor<'de> for List<'_> {
			type Value = Vec<Setting>;
			fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				f.write_str("bounded guild notification settings")
			}
			fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
				let mut values = Vec::new();
				while let Some(value) = seq.next_element_seed(SettingSeed(self.0))? {
					values.push(value);
				}
				Ok(values)
			}
		}
		d.deserialize_seq(List(self.0))
	}
}
pub struct Setting {
	pub guild_id: Option<Id>,
	pub mute_config: Option<MuteConfig>,
	pub muted: Option<bool>,
	pub suppress_everyone: Option<bool>,
	pub suppress_roles: Option<bool>,
	pub hide_muted_channels: Option<bool>,
	pub message_notifications: Option<u8>,
	/// Guild settings flags; `OPT_IN_CHANNELS_ON` (1 << 14) hides channels not opted in to.
	pub flags: Option<u32>,
	pub channel_overrides: Option<Overrides>,
	absent: u8,
}
impl<'de> Deserialize<'de> for Setting {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		let mut remaining = MAX_ENTRIES.saturating_add(1);
		SettingSeed(&mut remaining).deserialize(deserializer)
	}
}
impl Setting {
	/// Gateway objects are full settings records. Only omitted fields use service defaults;
	/// explicit null stays unknown. REST acknowledgements skip this conversion, except the
	/// channel list write, whose live echo omits zero `flags`.
	pub fn with_defaults(mut self) -> Self {
		if self.absent & 1 != 0 {
			self.muted = Some(false);
		}
		if self.absent & 2 != 0 {
			self.suppress_everyone = Some(false);
		}
		if self.absent & 4 != 0 {
			self.suppress_roles = Some(false);
		}
		if self.absent & 8 != 0 {
			self.hide_muted_channels = Some(false);
		}
		if self.absent & 16 != 0 {
			self.message_notifications = Some(3);
		}
		if self.absent & 32 != 0 {
			self.flags = Some(0);
		}
		if let Some(overrides) = &mut self.channel_overrides {
			for row in &mut overrides.0 {
				if row.absent & 1 != 0 {
					row.muted = Some(false);
				}
				if row.absent & 2 != 0 {
					row.message_notifications = Some(3);
				}
				if row.absent & 4 != 0 {
					row.flags = Some(0);
				}
			}
		}
		self
	}
}
pub enum Snapshot {
	Versioned {
		entries: Vec<Setting>,
		partial: bool,
	},
	Legacy(Vec<Setting>),
}
impl<'de> Deserialize<'de> for Snapshot {
	fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		#[serde(field_identifier, rename_all = "snake_case")]
		enum Field {
			Entries,
			Partial,
			#[serde(other)]
			Ignore,
		}
		struct SnapshotVisitor;
		impl<'de> Visitor<'de> for SnapshotVisitor {
			type Value = Snapshot;
			fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				f.write_str("a bounded legacy list or versioned notification settings object")
			}
			fn visit_seq<A: SeqAccess<'de>>(self, seq: A) -> Result<Self::Value, A::Error> {
				let mut remaining = MAX_ENTRIES;
				let entries = SettingsSeed(&mut remaining)
					.deserialize(serde::de::value::SeqAccessDeserializer::new(seq))?;
				Ok(Snapshot::Legacy(entries))
			}
			fn visit_map<M: MapAccess<'de>>(self, mut map: M) -> Result<Self::Value, M::Error> {
				let mut entries = None;
				let mut partial = None;
				while let Some(key) = map.next_key::<Field>()? {
					match key {
						Field::Entries => {
							if entries.is_some() {
								return Err(serde::de::Error::duplicate_field("entries"));
							}
							let mut remaining = MAX_ENTRIES;
							entries = Some(map.next_value_seed(SettingsSeed(&mut remaining))?);
						}
						Field::Partial => {
							if partial.is_some() {
								return Err(serde::de::Error::duplicate_field("partial"));
							}
							partial = Some(map.next_value()?);
						}
						Field::Ignore => {
							map.next_value::<serde::de::IgnoredAny>()?;
						}
					}
				}
				let entries = entries.ok_or_else(|| serde::de::Error::missing_field("entries"))?;
				Ok(Snapshot::Versioned {
					entries,
					partial: partial.unwrap_or(false),
				})
			}
		}
		d.deserialize_any(SnapshotVisitor)
	}
}
impl Snapshot {
	pub fn entries(self) -> (Vec<Setting>, bool) {
		match self {
			Self::Versioned { entries, partial } => (entries, !partial),
			Self::Legacy(entries) => (entries, true),
		}
	}
}
#[derive(Deserialize)]
pub struct Session {
	pub status: String,
}
#[derive(Deserialize)]
pub struct Sessions(#[serde(deserialize_with = "crate::read_state::entries")] pub Vec<Session>);
impl Sessions {
	pub fn dnd(&self) -> Option<bool> {
		if self.0.iter().any(|s| s.status == "dnd") {
			return Some(true);
		}
		(!self.0.is_empty()
			&& self.0.iter().all(|s| {
				matches!(
					s.status.as_str(),
					"online" | "idle" | "offline" | "invisible"
				)
			}))
		.then_some(false)
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn defaults_apply_only_to_omitted_gateway_fields_not_rest_confirmation() {
		let sparse: Setting = crate::decode(br#"{"guild_id":"1"}"#).unwrap();
		assert_eq!(sparse.muted, None);
		assert_eq!(sparse.message_notifications, None);
		let defaults = sparse.with_defaults();
		assert_eq!(defaults.muted, Some(false));
		assert_eq!(defaults.message_notifications, Some(3));
		assert_eq!(defaults.suppress_everyone, Some(false));
		assert_eq!(defaults.flags, Some(0));
		let listed: Setting = crate::decode(
			br#"{"guild_id":"1","flags":16384,"channel_overrides":[{"channel_id":"2","flags":4096},{"channel_id":"3"},{"channel_id":"4","flags":null}]}"#,
		)
		.unwrap();
		let listed = listed.with_defaults();
		assert_eq!(listed.flags, Some(1 << 14));
		assert_eq!(
			listed
				.channel_overrides
				.unwrap()
				.0
				.iter()
				.map(|row| row.flags)
				.collect::<Vec<_>>(),
			[Some(1 << 12), Some(0), None]
		);
		let unknown: Setting =
			crate::decode(br#"{"guild_id":"1","muted":null,"message_notifications":null}"#)
				.unwrap();
		let unknown = unknown.with_defaults();
		assert_eq!(unknown.muted, None);
		assert_eq!(unknown.message_notifications, None);
		assert!(crate::decode::<Setting>(br#"{"guild_id":"1","channel_overrides":null}"#).is_err());
	}

	#[test]
	fn mention_suppression_settings_preserve_unknown_false_and_true() {
		for (fields, everyone, roles) in [
			(r#""#, None, None),
			(
				r#", "suppress_everyone":null,"suppress_roles":null"#,
				None,
				None,
			),
			(
				r#", "suppress_everyone":false,"suppress_roles":true"#,
				Some(false),
				Some(true),
			),
			(
				r#", "suppress_everyone":true,"suppress_roles":false"#,
				Some(true),
				Some(false),
			),
		] {
			let setting: Setting =
				crate::decode(format!(r#"{{"guild_id":"1"{fields}}}"#).as_bytes()).unwrap();
			assert_eq!(
				(setting.suppress_everyone, setting.suppress_roles),
				(everyone, roles)
			);
		}
		assert!(crate::decode::<Setting>(br#"{"guild_id":"1","suppress_roles":"false"}"#).is_err());
		assert!(crate::decode::<Setting>(br#"{"guild_id":"1","suppress_everyone":0}"#).is_err());
	}
	#[test]
	fn bounded_preferences_and_unknown_presence_fail_closed() {
		let snapshot: Snapshot = crate::decode(br#"{"entries":[{"guild_id":null,"muted":false,"message_notifications":0,"channel_overrides":[{"channel_id":"2","muted":true,"message_notifications":2}]}],"partial":false}"#).unwrap();
		let (settings, complete) = snapshot.entries();
		assert!(complete);
		assert_eq!(
			settings[0].channel_overrides.as_ref().unwrap().0[0].channel_id,
			Id(2)
		);
		assert_eq!(
			settings[0].channel_overrides.as_ref().unwrap().0[0].muted,
			Some(true)
		);
		assert_eq!(
			crate::decode::<Sessions>(br#"[{"status":"online"},{"status":"dnd"}]"#)
				.unwrap()
				.dnd(),
			Some(true)
		);
		assert_eq!(
			crate::decode::<Sessions>(br#"[{"status":"new-status"}]"#)
				.unwrap()
				.dnd(),
			None
		);
		assert_eq!(crate::decode::<Sessions>(br#"[]"#).unwrap().dnd(), None);
		let oversized = serde_json::json!({"entries":vec![serde_json::json!({"guild_id":null});model::account::MAX_ENTRIES+1]});
		assert!(crate::decode::<Snapshot>(&serde_json::to_vec(&oversized).unwrap()).is_err());
	}

	#[test]
	fn notifications_snapshot_enforces_combined_entry_limit_during_decode() {
		use std::fmt::Write as _;
		let per_guild = model::account::MAX_ENTRIES / 2 + 1000;
		assert!(per_guild < model::account::MAX_ENTRIES);
		assert!(per_guild * 2 > model::account::MAX_ENTRIES);
		let mut payload = String::with_capacity(per_guild * 2 * 24 + 128);
		payload.push_str(r#"{"entries":["#);
		for guild in 0..2usize {
			if guild > 0 {
				payload.push(',');
			}
			let _ = write!(
				payload,
				r#"{{"guild_id":"{}","channel_overrides":["#,
				guild + 1
			);
			let base = guild * per_guild;
			for i in 0..per_guild {
				if i > 0 {
					payload.push(',');
				}
				let _ = write!(payload, r#"{{"channel_id":"{}"}}"#, base + i + 1);
			}
			payload.push_str("]}");
		}
		payload.push_str("]}");
		assert!(payload.len() < crate::MAX_WIRE);
		assert!(crate::decode::<Snapshot>(payload.as_bytes()).is_err());
	}
}
