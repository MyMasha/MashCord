//! Bounded Stage Channels, Voice Channel Effects, Default Soundboard, and Scheduled Events models.
use crate::{Id, Patch, server_extras::SoundboardSound};

/// Stage instance bounds matching Discord limits.
pub const MAX_STAGE_INSTANCES: usize = 512;
pub const MAX_STAGE_TOPIC_CHARS: usize = 120;
pub const MAX_STAGE_BYTES: usize = 256 * 1024;
pub const MAX_STAGE_VOICE_STATES: usize = 4096;

/// Default soundboard bounds.
pub const MAX_DEFAULT_SOUNDBOARD_SOUNDS: usize = 64;
pub const MAX_DEFAULT_SOUNDBOARD_BYTES: usize = 128 * 1024;
/// Maximum audio download size from Discord's soundboard CDN (1 MiB).
pub const MAX_SOUNDBOARD_CDN_BYTES: usize = 1024 * 1024;

/// Bounded ephemeral ring for live voice channel emoji/soundboard effects.
pub const MAX_VOICE_EFFECTS_PER_CHANNEL: usize = 16;
pub const MAX_VOICE_EFFECT_CHANNELS: usize = 16;
pub const MAX_VOICE_EFFECT_TOTAL: usize = 64;

/// Scheduled event bounds matching Discord limits.
pub const MAX_SCHEDULED_EVENTS: usize = 256;
pub const MAX_SCHEDULED_EVENT_NAME_CHARS: usize = 100;
pub const MAX_SCHEDULED_EVENT_DESC_CHARS: usize = 1000;
pub const MAX_SCHEDULED_EVENT_LOCATION_CHARS: usize = 100;
pub const MAX_SCHEDULED_EVENT_BYTES: usize = 1024 * 1024;

/// Shared ceiling for any single `Outcome` payload.
pub const MAX_STAGE_EVENTS_BYTES: usize = 1024 * 1024;

/// Stage privacy levels (`2` = Guild Only; `1` = deprecated Public).
pub const STAGE_PRIVACY_PUBLIC: u8 = 1;
pub const STAGE_PRIVACY_GUILD_ONLY: u8 = 2;

/// Scheduled event statuses (`1` = Scheduled, `2` = Active, `3` = Completed, `4` = Canceled).
pub const EVENT_STATUS_SCHEDULED: u8 = 1;
pub const EVENT_STATUS_ACTIVE: u8 = 2;
pub const EVENT_STATUS_COMPLETED: u8 = 3;
pub const EVENT_STATUS_CANCELED: u8 = 4;

/// Scheduled event entity types (`1` = Stage Instance, `2` = Voice, `3` = External).
pub const EVENT_ENTITY_STAGE_INSTANCE: u8 = 1;
pub const EVENT_ENTITY_VOICE: u8 = 2;
pub const EVENT_ENTITY_EXTERNAL: u8 = 3;

fn valid_text(value: &str, max_chars: usize, multiline: bool) -> bool {
	value.len() <= max_chars * 4
		&& value.chars().count() <= max_chars
		&& value
			.chars()
			.all(|c| !c.is_control() || (multiline && matches!(c, '\n' | '\r' | '\t')))
}

fn valid_emoji_name(name: &str) -> bool {
	!name.is_empty() && name.len() <= 64 && !name.chars().any(char::is_control)
}

fn valid_iso_timestamp(ts: &str) -> bool {
	!ts.is_empty() && ts.len() <= 64 && !ts.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn valid_cover_image(image: &str) -> bool {
	crate::valid_avatar_hash(image) || crate::valid_avatar_uri(image)
}

/// Active Stage Channel instance (`GET/POST/PATCH/DELETE /stage-instances/{channel_id}`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageInstance {
	pub id: Id,
	pub guild_id: Id,
	pub channel_id: Id,
	pub topic: String,
	/// `1` = Public (legacy), `2` = Guild Only.
	pub privacy_level: u8,
	pub discoverable_disabled: bool,
	pub guild_scheduled_event_id: Option<Id>,
}

impl StageInstance {
	pub fn bytes(&self) -> usize {
		size_of::<Self>() + self.topic.capacity()
	}

	pub fn valid(&self) -> bool {
		self.id.0 != 0
			&& self.guild_id.0 != 0
			&& self.channel_id.0 != 0
			&& !self.topic.trim().is_empty()
			&& valid_text(&self.topic, MAX_STAGE_TOPIC_CHARS, false)
			&& matches!(self.privacy_level, 1 | 2)
			&& self.guild_scheduled_event_id.is_none_or(|id| id.0 != 0)
			&& self.bytes() <= 4096
	}
}

/// Payload for `POST /stage-instances`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StageInstanceCreate {
	pub channel_id: Id,
	pub topic: String,
	pub privacy_level: u8,
	pub send_start_notification: bool,
	pub guild_scheduled_event_id: Option<Id>,
}

impl StageInstanceCreate {
	pub fn valid(&self) -> bool {
		self.channel_id.0 != 0
			&& !self.topic.trim().is_empty()
			&& self.topic.capacity() <= MAX_STAGE_TOPIC_CHARS * 4 + 32
			&& valid_text(&self.topic, MAX_STAGE_TOPIC_CHARS, false)
			&& matches!(self.privacy_level, 1 | 2)
			&& self.guild_scheduled_event_id.is_none_or(|id| id.0 != 0)
	}
}

/// Partial update for `PATCH /stage-instances/{channel_id}`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StageInstanceEdit {
	pub topic: Option<String>,
	pub privacy_level: Option<u8>,
}

impl StageInstanceEdit {
	pub fn is_empty(&self) -> bool {
		self.topic.is_none() && self.privacy_level.is_none()
	}

	pub fn valid(&self) -> bool {
		!self.is_empty()
			&& self.topic.as_ref().is_none_or(|t| {
				!t.trim().is_empty()
					&& t.capacity() <= MAX_STAGE_TOPIC_CHARS * 4 + 32
					&& valid_text(t, MAX_STAGE_TOPIC_CHARS, false)
			}) && self.privacy_level.is_none_or(|p| matches!(p, 1 | 2))
	}
}

/// Per-user stage speaking metadata tracked alongside the voice roster.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StageVoiceState {
	pub guild_id: Id,
	pub channel_id: Id,
	pub user_id: Id,
	pub suppress: bool,
	/// Unix milliseconds when the user requested to speak; `None` when hand is lowered.
	pub request_to_speak_ms: Option<i64>,
}

impl StageVoiceState {
	pub fn is_speaker(&self) -> bool {
		!self.suppress
	}

	pub fn raised_hand(&self) -> bool {
		self.suppress && self.request_to_speak_ms.is_some()
	}
}

/// Payload for `PATCH /guilds/{g}/voice-states/@me` or `/{user_id}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceStateEdit {
	pub guild_id: Id,
	/// `None` targets `@me`.
	pub user_id: Option<Id>,
	pub channel_id: Option<Id>,
	pub suppress: Option<bool>,
	/// `Value(iso8601)` raises hand, `Null` lowers hand, `Absent` omits field.
	pub request_to_speak_timestamp: Patch<String>,
}

impl VoiceStateEdit {
	pub fn valid(&self) -> bool {
		self.guild_id.0 != 0
			&& self.user_id.is_none_or(|id| id.0 != 0)
			&& self.channel_id.is_none_or(|id| id.0 != 0)
			&& (self.suppress.is_some()
				|| self.request_to_speak_timestamp != Patch::Absent
				|| self.channel_id.is_some())
			&& match &self.request_to_speak_timestamp {
				Patch::Value(ts) => valid_iso_timestamp(ts),
				Patch::Null | Patch::Absent => true,
			}
	}
}

/// Payload for `POST /channels/{id}/voice-channel-effects`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VoiceChannelEffectSend {
	pub emoji_id: Option<Id>,
	pub emoji_name: Option<String>,
	/// `0` = Premium, `1` = Basic.
	pub animation_type: Option<u8>,
	pub animation_id: Option<u8>,
}

impl VoiceChannelEffectSend {
	pub fn valid(&self) -> bool {
		(self.emoji_id.is_some() || self.emoji_name.is_some())
			&& self.emoji_id.is_none_or(|id| id.0 != 0)
			&& self.emoji_name.as_deref().is_none_or(valid_emoji_name)
			&& self.animation_type.is_none_or(|t| t <= 1)
	}
}

/// Live `VOICE_CHANNEL_EFFECT_SEND` event for floating emoji animations & soundboard triggers.
#[derive(Clone, Debug, PartialEq)]
pub struct VoiceChannelEffect {
	pub channel_id: Id,
	pub guild_id: Option<Id>,
	pub user_id: Id,
	pub emoji_id: Option<Id>,
	pub emoji_name: Option<String>,
	pub emoji_animated: bool,
	pub animation_type: Option<u8>,
	pub animation_id: Option<u8>,
	pub sound_id: Option<Id>,
	pub sound_volume: Option<f64>,
	/// Local wall-clock receipt time (Unix ms) for animation expiry.
	pub received_at_ms: u64,
}

impl VoiceChannelEffect {
	pub fn bytes(&self) -> usize {
		size_of::<Self>() + self.emoji_name.as_ref().map_or(0, String::capacity)
	}

	pub fn valid(&self) -> bool {
		self.channel_id.0 != 0
			&& self.user_id.0 != 0
			&& self.guild_id.is_none_or(|id| id.0 != 0)
			&& self.emoji_id.is_none_or(|id| id.0 != 0)
			&& self.emoji_name.as_deref().is_none_or(valid_emoji_name)
			&& self.animation_type.is_none_or(|t| t <= 1)
			&& self.sound_id.is_none_or(|id| id.0 != 0)
			&& self
				.sound_volume
				.is_none_or(|v| v.is_finite() && (0.0..=1.0).contains(&v))
			&& (self.emoji_id.is_some() || self.emoji_name.is_some() || self.sound_id.is_some())
	}
}

/// Guild Scheduled Event (`GET/POST/PATCH/DELETE /guilds/{g}/scheduled-events`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuildScheduledEvent {
	pub id: Id,
	pub guild_id: Id,
	pub channel_id: Option<Id>,
	pub creator_id: Option<Id>,
	pub name: String,
	pub description: Option<String>,
	pub scheduled_start_time: String,
	pub scheduled_end_time: Option<String>,
	pub privacy_level: u8,
	/// `1` = Scheduled, `2` = Active, `3` = Completed, `4` = Canceled.
	pub status: u8,
	/// `1` = Stage Instance, `2` = Voice, `3` = External.
	pub entity_type: u8,
	pub location: Option<String>,
	pub user_count: Option<u64>,
	pub image: Option<String>,
	pub interested_by_me: bool,
}

impl GuildScheduledEvent {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.name.capacity()
			+ self.description.as_ref().map_or(0, String::capacity)
			+ self.scheduled_start_time.capacity()
			+ self.scheduled_end_time.as_ref().map_or(0, String::capacity)
			+ self.location.as_ref().map_or(0, String::capacity)
			+ self.image.as_ref().map_or(0, String::capacity)
	}

	pub fn valid(&self) -> bool {
		self.id.0 != 0
			&& self.guild_id.0 != 0
			&& self.channel_id.is_none_or(|id| id.0 != 0)
			&& self.creator_id.is_none_or(|id| id.0 != 0)
			&& !self.name.trim().is_empty()
			&& valid_text(&self.name, MAX_SCHEDULED_EVENT_NAME_CHARS, false)
			&& self
				.description
				.as_deref()
				.is_none_or(|d| valid_text(d, MAX_SCHEDULED_EVENT_DESC_CHARS, true))
			&& valid_iso_timestamp(&self.scheduled_start_time)
			&& self
				.scheduled_end_time
				.as_deref()
				.is_none_or(valid_iso_timestamp)
			&& self.privacy_level == STAGE_PRIVACY_GUILD_ONLY
			&& matches!(self.status, 1..=4)
			&& matches!(self.entity_type, 1..=3)
			&& self
				.location
				.as_deref()
				.is_none_or(|l| valid_text(l, MAX_SCHEDULED_EVENT_LOCATION_CHARS, false))
			&& self.image.as_deref().is_none_or(valid_cover_image)
			&& self.bytes() <= 16 * 1024
	}
}

/// Payload for `POST /guilds/{g}/scheduled-events`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuildScheduledEventCreate {
	pub channel_id: Option<Id>,
	pub name: String,
	pub description: Option<String>,
	pub scheduled_start_time: String,
	pub scheduled_end_time: Option<String>,
	pub privacy_level: u8,
	pub entity_type: u8,
	pub location: Option<String>,
	pub image: Option<String>,
}

impl GuildScheduledEventCreate {
	pub fn valid(&self) -> bool {
		!self.name.trim().is_empty()
			&& self.name.capacity() <= MAX_SCHEDULED_EVENT_NAME_CHARS * 4 + 32
			&& valid_text(&self.name, MAX_SCHEDULED_EVENT_NAME_CHARS, false)
			&& self
				.description
				.as_deref()
				.is_none_or(|d| valid_text(d, MAX_SCHEDULED_EVENT_DESC_CHARS, true))
			&& valid_iso_timestamp(&self.scheduled_start_time)
			&& self
				.scheduled_end_time
				.as_deref()
				.is_none_or(valid_iso_timestamp)
			&& self.privacy_level == STAGE_PRIVACY_GUILD_ONLY
			&& matches!(self.entity_type, 1..=3)
			&& self.channel_id.is_none_or(|id| id.0 != 0)
			&& self.location.as_deref().is_none_or(|l| {
				!l.trim().is_empty() && valid_text(l, MAX_SCHEDULED_EVENT_LOCATION_CHARS, false)
			}) && self.image.as_deref().is_none_or(crate::valid_avatar_uri)
			&& match self.entity_type {
				EVENT_ENTITY_STAGE_INSTANCE | EVENT_ENTITY_VOICE => self.channel_id.is_some(),
				EVENT_ENTITY_EXTERNAL => {
					self.channel_id.is_none()
						&& self.location.is_some()
						&& self.scheduled_end_time.is_some()
				}
				_ => false,
			}
	}
}

/// Partial update for `PATCH /guilds/{g}/scheduled-events/{event_id}`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuildScheduledEventEdit {
	pub channel_id: Patch<Id>,
	pub name: Option<String>,
	pub description: Patch<String>,
	pub scheduled_start_time: Option<String>,
	pub scheduled_end_time: Patch<String>,
	pub privacy_level: Option<u8>,
	pub status: Option<u8>,
	pub entity_type: Option<u8>,
	pub location: Patch<String>,
	pub image: Patch<String>,
}

impl GuildScheduledEventEdit {
	pub fn is_empty(&self) -> bool {
		self.channel_id == Patch::Absent
			&& self.name.is_none()
			&& self.description == Patch::Absent
			&& self.scheduled_start_time.is_none()
			&& self.scheduled_end_time == Patch::Absent
			&& self.privacy_level.is_none()
			&& self.status.is_none()
			&& self.entity_type.is_none()
			&& self.location == Patch::Absent
			&& self.image == Patch::Absent
	}

	pub fn valid(&self) -> bool {
		!self.is_empty()
			&& !matches!(self.channel_id, Patch::Value(Id(0)))
			&& self.name.as_deref().is_none_or(|n| {
				!n.trim().is_empty() && valid_text(n, MAX_SCHEDULED_EVENT_NAME_CHARS, false)
			}) && match &self.description {
			Patch::Value(d) => valid_text(d, MAX_SCHEDULED_EVENT_DESC_CHARS, true),
			_ => true,
		} && self
			.scheduled_start_time
			.as_deref()
			.is_none_or(valid_iso_timestamp)
			&& match &self.scheduled_end_time {
				Patch::Value(t) => valid_iso_timestamp(t),
				_ => true,
			} && self
			.privacy_level
			.is_none_or(|p| p == STAGE_PRIVACY_GUILD_ONLY)
			&& self.status.is_none_or(|s| matches!(s, 1..=4))
			&& self.entity_type.is_none_or(|e| matches!(e, 1..=3))
			&& match &self.location {
				Patch::Value(l) => {
					!l.trim().is_empty() && valid_text(l, MAX_SCHEDULED_EVENT_LOCATION_CHARS, false)
				}
				_ => true,
			} && match &self.image {
			Patch::Value(i) => crate::valid_avatar_uri(i),
			_ => true,
		}
	}
}

/// Unified REST action dispatched via `Command::StageEvents`.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
	LoadStageInstance {
		channel_id: Id,
	},
	CreateStageInstance(StageInstanceCreate),
	UpdateStageInstance {
		channel_id: Id,
		edit: StageInstanceEdit,
	},
	DeleteStageInstance {
		channel_id: Id,
	},
	UpdateVoiceState(VoiceStateEdit),
	LoadDefaultSoundboard,
	SendSoundboardSound {
		channel_id: Id,
		sound_id: Id,
		source_guild_id: Option<Id>,
	},
	SendVoiceChannelEffect {
		channel_id: Id,
		effect: VoiceChannelEffectSend,
	},
	LoadScheduledEvents {
		guild_id: Id,
	},
	CreateScheduledEvent {
		guild_id: Id,
		create: Box<GuildScheduledEventCreate>,
	},
	UpdateScheduledEvent {
		guild_id: Id,
		event_id: Id,
		edit: Box<GuildScheduledEventEdit>,
	},
	DeleteScheduledEvent {
		guild_id: Id,
		event_id: Id,
	},
	SetScheduledEventInterest {
		guild_id: Id,
		event_id: Id,
		interested: bool,
	},
}

impl Action {
	pub fn is_write(&self) -> bool {
		!matches!(
			self,
			Self::LoadStageInstance { .. }
				| Self::LoadDefaultSoundboard
				| Self::LoadScheduledEvents { .. }
		)
	}

	pub fn valid(&self) -> bool {
		match self {
			Self::LoadStageInstance { channel_id } | Self::DeleteStageInstance { channel_id } => {
				channel_id.0 != 0
			}
			Self::CreateStageInstance(create) => create.valid(),
			Self::UpdateStageInstance { channel_id, edit } => channel_id.0 != 0 && edit.valid(),
			Self::UpdateVoiceState(edit) => edit.valid(),
			Self::LoadDefaultSoundboard => true,
			Self::SendSoundboardSound {
				channel_id,
				sound_id,
				source_guild_id,
			} => channel_id.0 != 0 && sound_id.0 != 0 && source_guild_id.is_none_or(|id| id.0 != 0),
			Self::SendVoiceChannelEffect { channel_id, effect } => {
				channel_id.0 != 0 && effect.valid()
			}
			Self::LoadScheduledEvents { guild_id } => guild_id.0 != 0,
			Self::CreateScheduledEvent { guild_id, create } => guild_id.0 != 0 && create.valid(),
			Self::UpdateScheduledEvent {
				guild_id,
				event_id,
				edit,
			} => guild_id.0 != 0 && event_id.0 != 0 && edit.valid(),
			Self::DeleteScheduledEvent { guild_id, event_id }
			| Self::SetScheduledEventInterest {
				guild_id, event_id, ..
			} => guild_id.0 != 0 && event_id.0 != 0,
		}
	}
}

/// REST response delivered in `Event::StageEvents`.
#[derive(Clone, PartialEq)]
pub enum Outcome {
	StageInstance(Option<StageInstance>),
	StageInstanceSaved(StageInstance),
	StageInstanceDeleted {
		channel_id: Id,
	},
	VoiceStateUpdated,
	DefaultSoundboardSounds(Vec<SoundboardSound>),
	SoundboardSoundSent,
	VoiceChannelEffectSent,
	ScheduledEvents {
		guild_id: Id,
		events: Vec<GuildScheduledEvent>,
	},
	ScheduledEventSaved(Box<GuildScheduledEvent>),
	ScheduledEventDeleted {
		guild_id: Id,
		event_id: Id,
	},
	ScheduledEventInterest {
		guild_id: Id,
		event_id: Id,
		interested: bool,
	},
}

impl Outcome {
	pub fn bytes(&self) -> usize {
		match self {
			Self::StageInstance(opt) => opt.as_ref().map_or(0, StageInstance::bytes),
			Self::StageInstanceSaved(stage) => stage.bytes(),
			Self::DefaultSoundboardSounds(items) => {
				items.capacity() * size_of::<SoundboardSound>()
					+ items
						.iter()
						.map(|s| s.bytes() - size_of::<SoundboardSound>())
						.sum::<usize>()
			}
			Self::ScheduledEvents { events, .. } => {
				events.capacity() * size_of::<GuildScheduledEvent>()
					+ events
						.iter()
						.map(|e| e.bytes() - size_of::<GuildScheduledEvent>())
						.sum::<usize>()
			}
			Self::ScheduledEventSaved(event) => event.bytes(),
			Self::StageInstanceDeleted { .. }
			| Self::VoiceStateUpdated
			| Self::SoundboardSoundSent
			| Self::VoiceChannelEffectSent
			| Self::ScheduledEventDeleted { .. }
			| Self::ScheduledEventInterest { .. } => 0,
		}
	}
}

/// Gateway dispatch events delivered in `Event::StageEventsLive`.
#[derive(Clone, Debug, PartialEq)]
pub enum LiveEvent {
	StageInstanceCreate(StageInstance),
	StageInstanceUpdate(StageInstance),
	StageInstanceDelete {
		guild_id: Id,
		channel_id: Id,
	},
	StageInstancesSnapshot {
		guild_id: Id,
		instances: Vec<StageInstance>,
	},
	VoiceState(StageVoiceState),
	VoiceStatesSnapshot {
		guild_id: Option<Id>,
		states: Vec<StageVoiceState>,
	},
	VoiceChannelEffect(VoiceChannelEffect),
	GuildScheduledEventCreate(Box<GuildScheduledEvent>),
	GuildScheduledEventUpdate(Box<GuildScheduledEvent>),
	GuildScheduledEventDelete {
		guild_id: Id,
		event_id: Id,
	},
	GuildScheduledEventsSnapshot {
		guild_id: Id,
		events: Vec<GuildScheduledEvent>,
	},
	GuildScheduledEventUserAdd {
		guild_id: Id,
		event_id: Id,
		user_id: Id,
	},
	GuildScheduledEventUserRemove {
		guild_id: Id,
		event_id: Id,
		user_id: Id,
	},
}

impl LiveEvent {
	pub fn bytes(&self) -> usize {
		match self {
			Self::StageInstanceCreate(s) | Self::StageInstanceUpdate(s) => s.bytes(),
			Self::StageInstancesSnapshot { instances, .. } => {
				instances.capacity() * size_of::<StageInstance>()
					+ instances
						.iter()
						.map(|s| s.bytes() - size_of::<StageInstance>())
						.sum::<usize>()
			}
			Self::VoiceStatesSnapshot { states, .. } => {
				states.capacity() * size_of::<StageVoiceState>()
			}
			Self::VoiceChannelEffect(e) => e.bytes(),
			Self::GuildScheduledEventCreate(e) | Self::GuildScheduledEventUpdate(e) => e.bytes(),
			Self::GuildScheduledEventsSnapshot { events, .. } => {
				events.capacity() * size_of::<GuildScheduledEvent>()
					+ events
						.iter()
						.map(|e| e.bytes() - size_of::<GuildScheduledEvent>())
						.sum::<usize>()
			}
			Self::StageInstanceDelete { .. }
			| Self::VoiceState(_)
			| Self::GuildScheduledEventDelete { .. }
			| Self::GuildScheduledEventUserAdd { .. }
			| Self::GuildScheduledEventUserRemove { .. } => 0,
		}
	}
}
