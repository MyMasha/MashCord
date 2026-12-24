//! Bounded wire decoders and encoders for Stage Channels, Default Soundboard,
//! Voice Channel Effects, and Scheduled Events.
use crate::{DecodeError, Timestamp, lossy::null_default, permissions::List};
use model::{
	Id, Patch,
	server_extras::SoundboardSound,
	stage_events::{
		GuildScheduledEvent, GuildScheduledEventCreate, GuildScheduledEventEdit,
		MAX_DEFAULT_SOUNDBOARD_BYTES, MAX_DEFAULT_SOUNDBOARD_SOUNDS, MAX_SCHEDULED_EVENT_BYTES,
		MAX_SCHEDULED_EVENTS, MAX_STAGE_BYTES, MAX_STAGE_INSTANCES, StageInstance,
		StageInstanceCreate, StageInstanceEdit, VoiceChannelEffect, VoiceChannelEffectSend,
		VoiceStateEdit,
	},
};
use serde::{Deserialize, Deserializer, de::Visitor};
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub const MAX_STAGE_EVENTS_WIRE: usize = 1024 * 1024;

/// Accepts `null`, absent, decimal string `"123"`, or non-negative integer `123`.
fn opt_id_or_int<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Id>, D::Error> {
	struct IdOrInt;
	impl Visitor<'_> for IdOrInt {
		type Value = Option<Id>;
		fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
			f.write_str("a Discord ID string, integer, or null")
		}
		fn visit_none<E: serde::de::Error>(self) -> Result<Self::Value, E> {
			Ok(None)
		}
		fn visit_unit<E: serde::de::Error>(self) -> Result<Self::Value, E> {
			Ok(None)
		}
		fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
			Ok((v != 0).then_some(Id(v)))
		}
		fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<Self::Value, E> {
			if v.is_empty() {
				return Ok(None);
			}
			v.parse::<Id>().map(Some).map_err(E::custom)
		}
	}
	d.deserialize_any(IdOrInt)
}

fn default_volume() -> f64 {
	1.0
}

fn default_true() -> bool {
	true
}

fn default_privacy_guild_only() -> u8 {
	2
}

pub fn parse_rfc3339_ms(raw: Option<&str>) -> Option<i64> {
	raw.and_then(|s| Timestamp::parse(s).ok())
		.and_then(|t| t.unix_ms())
}

// ---------- Stage Instances ----------

#[derive(Deserialize)]
pub struct StageInstanceWire {
	id: Id,
	guild_id: Id,
	channel_id: Id,
	topic: String,
	#[serde(default = "default_privacy_guild_only")]
	privacy_level: u8,
	#[serde(default, deserialize_with = "null_default")]
	discoverable_disabled: bool,
	#[serde(default)]
	guild_scheduled_event_id: Option<Id>,
}

impl StageInstanceWire {
	pub fn into_model(self, expected_guild: Option<Id>) -> Result<StageInstance, DecodeError> {
		if expected_guild.is_some_and(|g| self.guild_id != g) {
			return Err(DecodeError);
		}
		let instance = StageInstance {
			id: self.id,
			guild_id: self.guild_id,
			channel_id: self.channel_id,
			topic: self.topic,
			privacy_level: self.privacy_level,
			discoverable_disabled: self.discoverable_disabled,
			guild_scheduled_event_id: self.guild_scheduled_event_id.filter(|id| id.0 != 0),
		};
		if !instance.valid() {
			return Err(DecodeError);
		}
		Ok(instance)
	}
}

pub fn decode_stage_instance(bytes: &[u8]) -> Result<StageInstance, DecodeError> {
	if bytes.len() > 16 * 1024 {
		return Err(DecodeError);
	}
	crate::decode::<StageInstanceWire>(bytes)?.into_model(None)
}

pub fn decode_stage_instances(
	wires: Vec<StageInstanceWire>,
	guild: Id,
) -> Result<Vec<StageInstance>, DecodeError> {
	if guild.0 == 0 || wires.len() > MAX_STAGE_INSTANCES {
		return Err(DecodeError);
	}
	let mut out = Vec::with_capacity(wires.len());
	let mut seen = BTreeSet::new();
	let mut total = 0usize;
	for wire in wires {
		let Ok(inst) = wire.into_model(Some(guild)) else {
			continue;
		};
		if !seen.insert(inst.channel_id) {
			continue;
		}
		total = total.saturating_add(inst.bytes());
		if total > MAX_STAGE_BYTES {
			break;
		}
		out.push(inst);
	}
	Ok(out)
}

pub fn encode_stage_instance_create(create: &StageInstanceCreate) -> Result<Value, DecodeError> {
	if !create.valid() {
		return Err(DecodeError);
	}
	let mut body = Map::new();
	body.insert("channel_id".into(), json!(create.channel_id));
	body.insert("topic".into(), json!(create.topic.trim()));
	body.insert("privacy_level".into(), json!(create.privacy_level));
	body.insert(
		"send_start_notification".into(),
		json!(create.send_start_notification),
	);
	if let Some(event_id) = create.guild_scheduled_event_id {
		body.insert("guild_scheduled_event_id".into(), json!(event_id));
	}
	Ok(Value::Object(body))
}

pub fn encode_stage_instance_edit(edit: &StageInstanceEdit) -> Result<Value, DecodeError> {
	if !edit.valid() {
		return Err(DecodeError);
	}
	let mut body = Map::new();
	if let Some(topic) = &edit.topic {
		body.insert("topic".into(), json!(topic.trim()));
	}
	if let Some(privacy_level) = edit.privacy_level {
		body.insert("privacy_level".into(), json!(privacy_level));
	}
	Ok(Value::Object(body))
}

pub fn decode_stage_instance_delete(bytes: &[u8]) -> Result<(Id, Id), DecodeError> {
	#[derive(Deserialize)]
	struct Deleted {
		guild_id: Id,
		channel_id: Id,
	}
	if bytes.len() > 16 * 1024 {
		return Err(DecodeError);
	}
	let wire: Deleted = crate::decode(bytes)?;
	if wire.guild_id.0 == 0 || wire.channel_id.0 == 0 {
		return Err(DecodeError);
	}
	Ok((wire.guild_id, wire.channel_id))
}

pub fn encode_voice_state_edit(edit: &VoiceStateEdit) -> Result<Value, DecodeError> {
	if !edit.valid() {
		return Err(DecodeError);
	}
	let mut body = Map::new();
	if let Some(channel_id) = edit.channel_id {
		body.insert("channel_id".into(), json!(channel_id));
	}
	if let Some(suppress) = edit.suppress {
		body.insert("suppress".into(), json!(suppress));
	}
	match &edit.request_to_speak_timestamp {
		Patch::Value(ts) => {
			body.insert("request_to_speak_timestamp".into(), json!(ts));
		}
		Patch::Null => {
			body.insert("request_to_speak_timestamp".into(), Value::Null);
		}
		Patch::Absent => {}
	}
	Ok(Value::Object(body))
}

// ---------- Default Soundboard & Voice Channel Effects ----------

#[derive(Deserialize)]
struct DefaultSoundWire {
	#[serde(deserialize_with = "opt_id_or_int")]
	sound_id: Option<Id>,
	name: String,
	#[serde(default = "default_volume")]
	volume: f64,
	#[serde(default, deserialize_with = "opt_id_or_int")]
	emoji_id: Option<Id>,
	#[serde(default)]
	emoji_name: Option<String>,
	#[serde(default = "default_true")]
	available: bool,
}

pub fn decode_default_soundboard(bytes: &[u8]) -> Result<Vec<SoundboardSound>, DecodeError> {
	if bytes.len() > MAX_STAGE_EVENTS_WIRE {
		return Err(DecodeError);
	}
	let rows: List<DefaultSoundWire, MAX_DEFAULT_SOUNDBOARD_SOUNDS> = crate::decode(bytes)?;
	let mut out = Vec::with_capacity(rows.0.len());
	let mut seen = BTreeSet::new();
	let mut total = 0usize;
	for row in rows.0 {
		let Some(sound_id) = row.sound_id else {
			return Err(DecodeError);
		};
		let sound = SoundboardSound {
			sound_id,
			name: row.name,
			volume: row.volume,
			emoji_id: row.emoji_id,
			emoji_name: row.emoji_name.filter(|s| !s.is_empty()),
			guild_id: None,
			available: row.available,
			user: None,
		};
		if !sound.valid() {
			return Err(DecodeError);
		}
		if !seen.insert(sound.sound_id) {
			return Err(DecodeError);
		}
		total = total.saturating_add(sound.bytes());
		if total > MAX_DEFAULT_SOUNDBOARD_BYTES {
			return Err(DecodeError);
		}
		out.push(sound);
	}
	Ok(out)
}

pub fn encode_send_soundboard_sound(
	sound_id: Id,
	source_guild_id: Option<Id>,
) -> Result<Value, DecodeError> {
	if sound_id.0 == 0 || source_guild_id.is_some_and(|id| id.0 == 0) {
		return Err(DecodeError);
	}
	let mut body = Map::new();
	body.insert("sound_id".into(), json!(sound_id));
	if let Some(guild_id) = source_guild_id {
		body.insert("source_guild_id".into(), json!(guild_id));
	}
	Ok(Value::Object(body))
}

pub fn encode_voice_channel_effect(effect: &VoiceChannelEffectSend) -> Result<Value, DecodeError> {
	if !effect.valid() {
		return Err(DecodeError);
	}
	let mut body = Map::new();
	if let Some(emoji_id) = effect.emoji_id {
		body.insert("emoji_id".into(), json!(emoji_id));
	}
	if let Some(emoji_name) = &effect.emoji_name {
		body.insert("emoji_name".into(), json!(emoji_name));
	}
	if let Some(animation_type) = effect.animation_type {
		body.insert("animation_type".into(), json!(animation_type));
	}
	if let Some(animation_id) = effect.animation_id {
		body.insert("animation_id".into(), json!(animation_id));
	}
	Ok(Value::Object(body))
}

#[derive(Deserialize)]
struct EffectEmojiWire {
	#[serde(default, deserialize_with = "opt_id_or_int")]
	id: Option<Id>,
	#[serde(default)]
	name: Option<String>,
	#[serde(default, deserialize_with = "null_default")]
	animated: bool,
}

#[derive(Deserialize)]
struct VoiceChannelEffectWire {
	channel_id: Id,
	#[serde(default)]
	guild_id: Option<Id>,
	user_id: Id,
	#[serde(default)]
	emoji: Option<EffectEmojiWire>,
	#[serde(default)]
	animation_type: Option<u8>,
	#[serde(default)]
	animation_id: Option<u8>,
	#[serde(default, deserialize_with = "opt_id_or_int")]
	sound_id: Option<Id>,
	#[serde(default)]
	sound_volume: Option<f64>,
}

pub fn decode_voice_channel_effect(
	bytes: &[u8],
	received_at_ms: u64,
) -> Result<VoiceChannelEffect, DecodeError> {
	if bytes.len() > 16 * 1024 {
		return Err(DecodeError);
	}
	let wire: VoiceChannelEffectWire = crate::decode(bytes)?;
	let (emoji_id, emoji_name, emoji_animated) = match wire.emoji {
		Some(e) => (e.id, e.name.filter(|s| !s.is_empty()), e.animated),
		None => (None, None, false),
	};
	let effect = VoiceChannelEffect {
		channel_id: wire.channel_id,
		guild_id: wire.guild_id.filter(|id| id.0 != 0),
		user_id: wire.user_id,
		emoji_id,
		emoji_name,
		emoji_animated,
		animation_type: wire.animation_type,
		animation_id: wire.animation_id,
		sound_id: wire.sound_id,
		sound_volume: wire.sound_volume,
		received_at_ms,
	};
	if !effect.valid() {
		return Err(DecodeError);
	}
	Ok(effect)
}

// ---------- Guild Scheduled Events ----------

#[derive(Default, Deserialize)]
struct EventMetadataWire {
	#[serde(default)]
	location: Option<String>,
}

#[derive(Deserialize)]
pub struct GuildScheduledEventWire {
	id: Id,
	guild_id: Id,
	#[serde(default)]
	channel_id: Option<Id>,
	#[serde(default)]
	creator_id: Option<Id>,
	name: String,
	#[serde(default)]
	description: Option<String>,
	scheduled_start_time: String,
	#[serde(default)]
	scheduled_end_time: Option<String>,
	#[serde(default = "default_privacy_guild_only")]
	privacy_level: u8,
	status: u8,
	entity_type: u8,
	#[serde(default)]
	entity_metadata: Option<EventMetadataWire>,
	#[serde(default)]
	user_count: Option<u64>,
	#[serde(default)]
	image: Option<String>,
}

impl GuildScheduledEventWire {
	pub fn into_model(
		self,
		expected_guild: Option<Id>,
	) -> Result<GuildScheduledEvent, DecodeError> {
		if expected_guild.is_some_and(|g| self.guild_id != g) {
			return Err(DecodeError);
		}
		let event = GuildScheduledEvent {
			id: self.id,
			guild_id: self.guild_id,
			channel_id: self.channel_id.filter(|id| id.0 != 0),
			creator_id: self.creator_id.filter(|id| id.0 != 0),
			name: self.name,
			description: self.description.filter(|s| !s.is_empty()),
			scheduled_start_time: self.scheduled_start_time,
			scheduled_end_time: self.scheduled_end_time.filter(|s| !s.is_empty()),
			privacy_level: self.privacy_level,
			status: self.status,
			entity_type: self.entity_type,
			location: self
				.entity_metadata
				.and_then(|m| m.location)
				.filter(|s| !s.is_empty()),
			user_count: self.user_count,
			image: self.image.filter(|s| !s.is_empty()),
			interested_by_me: false,
		};
		if !event.valid() {
			return Err(DecodeError);
		}
		Ok(event)
	}
}

pub fn decode_scheduled_event(
	bytes: &[u8],
	expected_guild: Option<Id>,
) -> Result<GuildScheduledEvent, DecodeError> {
	if bytes.len() > 64 * 1024 {
		return Err(DecodeError);
	}
	crate::decode::<GuildScheduledEventWire>(bytes)?.into_model(expected_guild)
}

pub fn decode_scheduled_events(
	bytes: &[u8],
	guild: Id,
) -> Result<Vec<GuildScheduledEvent>, DecodeError> {
	if bytes.len() > MAX_STAGE_EVENTS_WIRE || guild.0 == 0 {
		return Err(DecodeError);
	}
	let rows: List<GuildScheduledEventWire, MAX_SCHEDULED_EVENTS> = crate::decode(bytes)?;
	decode_scheduled_event_wires(rows.0, guild, true)
}

pub fn decode_scheduled_event_wires(
	wires: Vec<GuildScheduledEventWire>,
	guild: Id,
	strict: bool,
) -> Result<Vec<GuildScheduledEvent>, DecodeError> {
	if guild.0 == 0 || wires.len() > MAX_SCHEDULED_EVENTS {
		return Err(DecodeError);
	}
	let mut out = Vec::with_capacity(wires.len());
	let mut seen = BTreeSet::new();
	let mut total = 0usize;
	for wire in wires {
		let event = match wire.into_model(Some(guild)) {
			Ok(ev) => ev,
			Err(err) if strict => return Err(err),
			Err(_) => continue,
		};
		if !seen.insert(event.id) {
			if strict {
				return Err(DecodeError);
			}
			continue;
		}
		total = total.saturating_add(event.bytes());
		if total > MAX_SCHEDULED_EVENT_BYTES {
			if strict {
				return Err(DecodeError);
			}
			break;
		}
		out.push(event);
	}
	Ok(out)
}

pub fn decode_scheduled_event_user(bytes: &[u8]) -> Result<(Id, Id, Id), DecodeError> {
	#[derive(Deserialize)]
	struct EventUserWire {
		guild_scheduled_event_id: Id,
		user_id: Id,
		guild_id: Id,
	}
	if bytes.len() > 8 * 1024 {
		return Err(DecodeError);
	}
	let wire: EventUserWire = crate::decode(bytes)?;
	if wire.guild_id.0 == 0 || wire.guild_scheduled_event_id.0 == 0 || wire.user_id.0 == 0 {
		return Err(DecodeError);
	}
	Ok((wire.guild_id, wire.guild_scheduled_event_id, wire.user_id))
}

pub fn encode_scheduled_event_create(
	create: &GuildScheduledEventCreate,
) -> Result<Value, DecodeError> {
	if !create.valid() {
		return Err(DecodeError);
	}
	let mut body = Map::new();
	body.insert("name".into(), json!(create.name.trim()));
	body.insert("privacy_level".into(), json!(create.privacy_level));
	body.insert("entity_type".into(), json!(create.entity_type));
	body.insert(
		"scheduled_start_time".into(),
		json!(create.scheduled_start_time),
	);
	if let Some(channel_id) = create.channel_id {
		body.insert("channel_id".into(), json!(channel_id));
	}
	if let Some(desc) = create
		.description
		.as_deref()
		.map(str::trim)
		.filter(|s| !s.is_empty())
	{
		body.insert("description".into(), json!(desc));
	}
	if let Some(end) = &create.scheduled_end_time {
		body.insert("scheduled_end_time".into(), json!(end));
	}
	if let Some(loc) = create
		.location
		.as_deref()
		.map(str::trim)
		.filter(|s| !s.is_empty())
	{
		body.insert("entity_metadata".into(), json!({ "location": loc }));
	}
	if let Some(image) = &create.image {
		body.insert("image".into(), json!(image));
	}
	Ok(Value::Object(body))
}

pub fn encode_scheduled_event_edit(edit: &GuildScheduledEventEdit) -> Result<Value, DecodeError> {
	if !edit.valid() {
		return Err(DecodeError);
	}
	let mut body = Map::new();
	match edit.channel_id {
		Patch::Value(id) => {
			body.insert("channel_id".into(), json!(id));
		}
		Patch::Null => {
			body.insert("channel_id".into(), Value::Null);
		}
		Patch::Absent => {}
	}
	if let Some(name) = &edit.name {
		body.insert("name".into(), json!(name.trim()));
	}
	match &edit.description {
		Patch::Value(d) => {
			body.insert("description".into(), json!(d.trim()));
		}
		Patch::Null => {
			body.insert("description".into(), Value::Null);
		}
		Patch::Absent => {}
	}
	if let Some(start) = &edit.scheduled_start_time {
		body.insert("scheduled_start_time".into(), json!(start));
	}
	match &edit.scheduled_end_time {
		Patch::Value(end) => {
			body.insert("scheduled_end_time".into(), json!(end));
		}
		Patch::Null => {
			body.insert("scheduled_end_time".into(), Value::Null);
		}
		Patch::Absent => {}
	}
	if let Some(privacy) = edit.privacy_level {
		body.insert("privacy_level".into(), json!(privacy));
	}
	if let Some(status) = edit.status {
		body.insert("status".into(), json!(status));
	}
	if let Some(entity_type) = edit.entity_type {
		body.insert("entity_type".into(), json!(entity_type));
	}
	match &edit.location {
		Patch::Value(loc) => {
			body.insert("entity_metadata".into(), json!({ "location": loc.trim() }));
		}
		Patch::Null => {
			body.insert("entity_metadata".into(), Value::Null);
		}
		Patch::Absent => {}
	}
	match &edit.image {
		Patch::Value(img) => {
			body.insert("image".into(), json!(img));
		}
		Patch::Null => {
			body.insert("image".into(), Value::Null);
		}
		Patch::Absent => {}
	}
	Ok(Value::Object(body))
}

#[cfg(test)]
mod tests {
	use super::*;
	use model::stage_events::{
		EVENT_ENTITY_EXTERNAL, EVENT_ENTITY_STAGE_INSTANCE, EVENT_STATUS_ACTIVE,
		EVENT_STATUS_SCHEDULED, STAGE_PRIVACY_GUILD_ONLY,
	};

	#[test]
	fn stage_instance_decode_and_encode_roundtrip() {
		let raw = br#"{
			"id":"101","guild_id":"10","channel_id":"20",
			"topic":"Town Hall Q&A","privacy_level":2,
			"discoverable_disabled":true,"guild_scheduled_event_id":"30"
		}"#;
		let inst = decode_stage_instance(raw).unwrap();
		assert_eq!(inst.id, Id(101));
		assert_eq!(inst.guild_id, Id(10));
		assert_eq!(inst.channel_id, Id(20));
		assert_eq!(inst.topic, "Town Hall Q&A");
		assert_eq!(inst.privacy_level, STAGE_PRIVACY_GUILD_ONLY);
		assert!(inst.discoverable_disabled);
		assert_eq!(inst.guild_scheduled_event_id, Some(Id(30)));

		let create = encode_stage_instance_create(&StageInstanceCreate {
			channel_id: Id(20),
			topic: "  Town Hall  ".into(),
			privacy_level: 2,
			send_start_notification: true,
			guild_scheduled_event_id: Some(Id(30)),
		})
		.unwrap();
		assert_eq!(create["topic"], "Town Hall");
		assert_eq!(create["send_start_notification"], true);

		assert!(
			decode_stage_instance(
				br#"{"id":"1","guild_id":"10","channel_id":"20","topic":"","privacy_level":2}"#
			)
			.is_err()
		);
		assert!(
			decode_stage_instance(
				br#"{"id":"1","guild_id":"10","channel_id":"20","topic":"x","privacy_level":9}"#
			)
			.is_err()
		);
		let vs = encode_voice_state_edit(&VoiceStateEdit {
			guild_id: Id(10),
			user_id: None,
			channel_id: Some(Id(20)),
			suppress: Some(false),
			request_to_speak_timestamp: Patch::Null,
		})
		.unwrap();
		assert_eq!(vs["suppress"], false);
		assert!(vs["request_to_speak_timestamp"].is_null());
	}

	#[test]
	fn default_soundboard_and_voice_effect_decode() {
		let defaults = decode_default_soundboard(
			br#"[
				{"sound_id":"1","name":"Quack","volume":1.0,"emoji_name":"quack"},
				{"sound_id":2,"name":"Airhorn","volume":0.8,"emoji_id":"999","available":true}
			]"#,
		)
		.unwrap();
		assert_eq!(defaults.len(), 2);
		assert_eq!(defaults[0].sound_id, Id(1));
		assert_eq!(defaults[1].sound_id, Id(2));
		assert_eq!(defaults[1].guild_id, None);
		assert!(decode_default_soundboard(br#"[{"sound_id":"0","name":"Bad"}]"#).is_err());

		let effect = decode_voice_channel_effect(
			r#"{
				"channel_id":"20","guild_id":"10","user_id":"7",
				"emoji":{"id":null,"name":"🔥","animated":false},
				"animation_type":1,"animation_id":3,
				"sound_id":1,"sound_volume":0.75
			}"#
			.as_bytes(),
			12345,
		)
		.unwrap();
		assert_eq!(effect.channel_id, Id(20));
		assert_eq!(effect.user_id, Id(7));
		assert_eq!(effect.sound_id, Some(Id(1)));
		assert_eq!(effect.animation_type, Some(1));
		assert_eq!(effect.received_at_ms, 12345);
		assert!(decode_voice_channel_effect(br#"{"channel_id":"20","user_id":"7"}"#, 1).is_err());

		let payload = encode_voice_channel_effect(&VoiceChannelEffectSend {
			emoji_id: None,
			emoji_name: Some("👏".into()),
			animation_type: Some(0),
			animation_id: Some(2),
		})
		.unwrap();
		assert_eq!(payload["animation_type"], 0);
		assert_eq!(payload["emoji_name"], "👏");
	}

	#[test]
	fn scheduled_event_decode_bounds_and_crud_payloads() {
		let raw = br#"[
			{
				"id":"500","guild_id":"10","channel_id":"20","creator_id":"7",
				"name":"Launch Stream","description":"Live demo",
				"scheduled_start_time":"2026-12-25T18:00:00+00:00",
				"privacy_level":2,"status":1,"entity_type":1,"user_count":42
			},
			{
				"id":"501","guild_id":"10","channel_id":null,
				"name":"Meetup","scheduled_start_time":"2026-12-26T18:00:00+00:00",
				"scheduled_end_time":"2026-12-26T20:00:00+00:00",
				"privacy_level":2,"status":2,"entity_type":3,
				"entity_metadata":{"location":"Paris"}
			}
		]"#;
		let events = decode_scheduled_events(raw, Id(10)).unwrap();
		assert_eq!(events.len(), 2);
		assert_eq!(events[0].status, EVENT_STATUS_SCHEDULED);
		assert_eq!(events[0].entity_type, EVENT_ENTITY_STAGE_INSTANCE);
		assert_eq!(events[0].user_count, Some(42));
		assert_eq!(events[1].status, EVENT_STATUS_ACTIVE);
		assert_eq!(events[1].entity_type, EVENT_ENTITY_EXTERNAL);
		assert_eq!(events[1].location.as_deref(), Some("Paris"));

		// Wrong guild rejected in strict mode.
		assert!(decode_scheduled_events(raw, Id(99)).is_err());

		// External event requires location & end time.
		let bad_external = GuildScheduledEventCreate {
			channel_id: None,
			name: "Bad".into(),
			description: None,
			scheduled_start_time: "2026-12-26T18:00:00Z".into(),
			scheduled_end_time: None,
			privacy_level: 2,
			entity_type: EVENT_ENTITY_EXTERNAL,
			location: None,
			image: None,
		};
		assert!(encode_scheduled_event_create(&bad_external).is_err());

		let edit = encode_scheduled_event_edit(&GuildScheduledEventEdit {
			status: Some(EVENT_STATUS_ACTIVE),
			location: Patch::Value(" Lyon ".into()),
			..Default::default()
		})
		.unwrap();
		assert_eq!(edit["status"], EVENT_STATUS_ACTIVE);
		assert_eq!(edit["entity_metadata"]["location"], "Lyon");

		let (g, ev, u) = decode_scheduled_event_user(
			br#"{"guild_id":"10","guild_scheduled_event_id":"500","user_id":"7"}"#,
		)
		.unwrap();
		assert_eq!((g, ev, u), (Id(10), Id(500), Id(7)));
	}
}
