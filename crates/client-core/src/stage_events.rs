//! Bounded client state & command builders for Stage Channels, Default Soundboard,
//! Voice Channel Effects, and Guild Scheduled Events.
use crate::{
	Command, State,
	auth::{AuthState, Failure},
};
use model::{
	Id, Patch, permissions as p,
	server_extras::SoundboardSound,
	stage_events::{
		Action, GuildScheduledEvent, GuildScheduledEventCreate, GuildScheduledEventEdit, LiveEvent,
		MAX_DEFAULT_SOUNDBOARD_SOUNDS, MAX_SCHEDULED_EVENTS, MAX_STAGE_INSTANCES,
		MAX_STAGE_VOICE_STATES, MAX_VOICE_EFFECT_CHANNELS, MAX_VOICE_EFFECT_TOTAL,
		MAX_VOICE_EFFECTS_PER_CHANNEL, Outcome, StageInstance, StageInstanceCreate,
		StageInstanceEdit, StageVoiceState, VoiceChannelEffect, VoiceChannelEffectSend,
		VoiceStateEdit,
	},
};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

const MAX_PENDING_SOUNDBOARD_PLAYS: usize = 8;

/// Queued remote soundboard playback trigger emitted from `VOICE_CHANNEL_EFFECT_SEND`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SoundboardPlayCue {
	pub channel_id: Id,
	pub user_id: Id,
	pub sound_id: Id,
	pub sound_volume: f64,
}

#[derive(Clone, Copy, Debug)]
enum PendingKind {
	StageLoad(Id),
	StageWrite,
	DefaultSoundboard,
	ScheduledEventsLoad(Id),
	ScheduledEventWrite,
	EffectSend,
}

#[derive(Default)]
pub struct StageEventsState {
	pub stage_instances: BTreeMap<Id, StageInstance>,
	pub stage_voice_states: BTreeMap<(Id, Id), StageVoiceState>,
	pub default_soundboard: Option<Vec<SoundboardSound>>,
	pub default_soundboard_loading: bool,
	pub default_soundboard_error: Option<&'static str>,
	pub scheduled_events: BTreeMap<Id, Vec<GuildScheduledEvent>>,
	pub scheduled_events_loading: BTreeSet<Id>,
	pub scheduled_events_error: Option<&'static str>,
	pub voice_effects: BTreeMap<Id, VecDeque<VoiceChannelEffect>>,
	pub pending_soundboard_plays: VecDeque<SoundboardPlayCue>,
	pub busy: bool,
	pub error: Option<&'static str>,
	pub revision: u64,
	pending: BTreeMap<u64, PendingKind>,
	next_request: u64,
}

impl StageEventsState {
	fn alloc_request(&mut self, kind: PendingKind) -> u64 {
		self.next_request = self.next_request.wrapping_add(1).max(1);
		let request = self.next_request;
		self.pending.insert(request, kind);
		request
	}

	pub(crate) fn reset(&mut self) {
		let next = self.next_request;
		*self = Self {
			next_request: next,
			..Self::default()
		};
	}

	fn bump(&mut self) {
		self.revision = self.revision.wrapping_add(1);
	}

	fn upsert_stage(&mut self, instance: StageInstance) {
		if !instance.valid() {
			return;
		}
		if !self.stage_instances.contains_key(&instance.channel_id)
			&& self.stage_instances.len() >= MAX_STAGE_INSTANCES
		{
			return;
		}
		self.stage_instances.insert(instance.channel_id, instance);
		self.bump();
	}

	fn remove_stage(&mut self, channel_id: Id) {
		if self.stage_instances.remove(&channel_id).is_some() {
			self.bump();
		}
	}

	fn apply_voice_state(&mut self, state: StageVoiceState) {
		if state.guild_id.0 == 0 || state.user_id.0 == 0 {
			return;
		}
		let key = (state.guild_id, state.user_id);
		if state.channel_id.0 == 0 {
			if self.stage_voice_states.remove(&key).is_some() {
				self.bump();
			}
			return;
		}
		if !self.stage_voice_states.contains_key(&key)
			&& self.stage_voice_states.len() >= MAX_STAGE_VOICE_STATES
		{
			return;
		}
		self.stage_voice_states.insert(key, state);
		self.bump();
	}

	fn upsert_event(&mut self, mut event: GuildScheduledEvent) {
		if !event.valid() {
			return;
		}
		let list = self.scheduled_events.entry(event.guild_id).or_default();
		if let Some(existing) = list.iter_mut().find(|e| e.id == event.id) {
			event.interested_by_me = existing.interested_by_me;
			if event.user_count.is_none() {
				event.user_count = existing.user_count;
			}
			*existing = event;
			self.bump();
		} else if list.len() < MAX_SCHEDULED_EVENTS {
			list.push(event);
			self.bump();
		}
	}

	fn remove_event(&mut self, guild_id: Id, event_id: Id) {
		let mut removed = false;
		if let Some(list) = self.scheduled_events.get_mut(&guild_id) {
			let before = list.len();
			list.retain(|e| e.id != event_id);
			removed = list.len() != before;
			if list.is_empty() {
				self.scheduled_events.remove(&guild_id);
			}
		}
		if removed {
			self.bump();
		}
	}

	fn total_effects(&self) -> usize {
		self.voice_effects.values().map(VecDeque::len).sum()
	}

	fn push_effect(&mut self, effect: VoiceChannelEffect, active_voice_channel: Option<Id>) {
		if !effect.valid() {
			return;
		}
		if let Some(sound_id) = effect.sound_id
			&& active_voice_channel == Some(effect.channel_id)
		{
			if self.pending_soundboard_plays.len() >= MAX_PENDING_SOUNDBOARD_PLAYS {
				self.pending_soundboard_plays.pop_front();
			}
			self.pending_soundboard_plays.push_back(SoundboardPlayCue {
				channel_id: effect.channel_id,
				user_id: effect.user_id,
				sound_id,
				sound_volume: effect.sound_volume.unwrap_or(1.0).clamp(0.0, 1.0),
			});
		}
		if !self.voice_effects.contains_key(&effect.channel_id)
			&& self.voice_effects.len() >= MAX_VOICE_EFFECT_CHANNELS
			&& let Some(oldest_key) = self.voice_effects.keys().next().copied()
		{
			self.voice_effects.remove(&oldest_key);
		}
		while self.total_effects() >= MAX_VOICE_EFFECT_TOTAL {
			let victim = self
				.voice_effects
				.iter_mut()
				.find(|(_, q)| !q.is_empty())
				.map(|(k, q)| {
					q.pop_front();
					(*k, q.is_empty())
				});
			match victim {
				Some((k, true)) => {
					self.voice_effects.remove(&k);
				}
				Some((_, false)) => {}
				None => break,
			}
		}
		let ring = self.voice_effects.entry(effect.channel_id).or_default();
		if ring.len() >= MAX_VOICE_EFFECTS_PER_CHANNEL {
			ring.pop_front();
		}
		ring.push_back(effect);
		self.bump();
	}
}

impl State {
	fn stage_events_online(&self) -> bool {
		self.user.as_ref().is_some_and(|u| u.id.0 != 0)
			&& (self.demo || (self.auth == AuthState::Authenticated && self.gateway_connected))
	}

	pub fn can_manage_stage(&self, channel_id: Id) -> bool {
		let required = p::MANAGE_CHANNELS | p::MUTE_MEMBERS | p::MOVE_MEMBERS;
		self.permission(channel_id, required) == Some(true)
	}

	pub fn can_request_to_speak(&self, channel_id: Id) -> bool {
		self.permission(channel_id, p::REQUEST_TO_SPEAK) == Some(true)
	}

	pub fn can_use_soundboard(&self, channel_id: Id) -> bool {
		self.permission(channel_id, p::USE_SOUNDBOARD) == Some(true)
	}

	pub fn can_create_events(&self, guild_id: Id) -> bool {
		self.guild_permission(guild_id, p::CREATE_EVENTS)
			|| self.guild_permission(guild_id, p::MANAGE_EVENTS)
	}

	pub fn can_manage_events(&self, guild_id: Id) -> bool {
		self.guild_permission(guild_id, p::MANAGE_EVENTS)
	}

	// ---- Stage queries ----

	pub fn stage_instance(&self, channel_id: Id) -> Option<&StageInstance> {
		self.stage_events.stage_instances.get(&channel_id)
	}

	pub fn stage_voice_state(&self, guild_id: Id, user_id: Id) -> Option<&StageVoiceState> {
		self.stage_events
			.stage_voice_states
			.get(&(guild_id, user_id))
	}

	pub fn stage_speakers(&self, guild_id: Id, channel_id: Id) -> Vec<Id> {
		self.stage_events
			.stage_voice_states
			.values()
			.filter(|s| s.guild_id == guild_id && s.channel_id == channel_id && s.is_speaker())
			.map(|s| s.user_id)
			.collect()
	}

	pub fn stage_audience(&self, guild_id: Id, channel_id: Id) -> Vec<Id> {
		self.stage_events
			.stage_voice_states
			.values()
			.filter(|s| s.guild_id == guild_id && s.channel_id == channel_id && !s.is_speaker())
			.map(|s| s.user_id)
			.collect()
	}

	/// Returns users raising their hand in `channel_id`, ordered oldest request first.
	pub fn stage_raised_hands(&self, guild_id: Id, channel_id: Id) -> Vec<(Id, i64)> {
		let mut out: Vec<(Id, i64)> = self
			.stage_events
			.stage_voice_states
			.values()
			.filter_map(|s| {
				(s.guild_id == guild_id && s.channel_id == channel_id && s.suppress)
					.then_some(s.request_to_speak_ms.map(|ts| (s.user_id, ts)))
					.flatten()
			})
			.collect();
		out.sort_by_key(|&(user, ts)| (ts, user));
		out
	}

	// ---- Soundboard & Effects queries ----

	pub fn default_soundboard(&self) -> &[SoundboardSound] {
		self.stage_events
			.default_soundboard
			.as_deref()
			.unwrap_or(&[])
	}

	pub fn voice_channel_effects(
		&self,
		channel_id: Id,
		now_ms: u64,
		max_age_ms: u64,
	) -> Vec<&VoiceChannelEffect> {
		let Some(ring) = self.stage_events.voice_effects.get(&channel_id) else {
			return Vec::new();
		};
		ring.iter()
			.filter(|e| now_ms.saturating_sub(e.received_at_ms) <= max_age_ms)
			.collect()
	}

	pub fn take_pending_soundboard_plays(&mut self) -> Vec<SoundboardPlayCue> {
		self.stage_events
			.pending_soundboard_plays
			.drain(..)
			.collect()
	}

	// ---- Scheduled Events queries ----

	pub fn scheduled_events(&self, guild_id: Id) -> &[GuildScheduledEvent] {
		self.stage_events
			.scheduled_events
			.get(&guild_id)
			.map_or(&[], Vec::as_slice)
	}

	// ---- Command builders ----

	pub fn load_stage_instance(&mut self, channel_id: Id) -> Option<Command> {
		if channel_id.0 == 0 || !self.stage_events_online() {
			return None;
		}
		let request = self
			.stage_events
			.alloc_request(PendingKind::StageLoad(channel_id));
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::LoadStageInstance { channel_id }),
		})
	}

	pub fn create_stage_instance(&mut self, create: StageInstanceCreate) -> Option<Command> {
		if !create.valid() || !self.stage_events_online() {
			self.stage_events.error = Some("Enter a valid stage topic (1-120 characters)");
			return None;
		}
		let request = self.stage_events.alloc_request(PendingKind::StageWrite);
		self.stage_events.busy = true;
		self.stage_events.error = None;
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::CreateStageInstance(create)),
		})
	}

	pub fn update_stage_instance(
		&mut self,
		channel_id: Id,
		edit: StageInstanceEdit,
	) -> Option<Command> {
		if channel_id.0 == 0 || !edit.valid() || !self.stage_events_online() {
			self.stage_events.error = Some("Enter a valid stage update");
			return None;
		}
		let request = self.stage_events.alloc_request(PendingKind::StageWrite);
		self.stage_events.busy = true;
		self.stage_events.error = None;
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::UpdateStageInstance { channel_id, edit }),
		})
	}

	pub fn delete_stage_instance(&mut self, channel_id: Id) -> Option<Command> {
		if channel_id.0 == 0 || !self.stage_events_online() {
			return None;
		}
		let request = self.stage_events.alloc_request(PendingKind::StageWrite);
		self.stage_events.busy = true;
		self.stage_events.error = None;
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::DeleteStageInstance { channel_id }),
		})
	}

	pub fn set_request_to_speak(
		&mut self,
		guild_id: Id,
		channel_id: Id,
		raise: bool,
		now_iso: String,
	) -> Option<Command> {
		if guild_id.0 == 0 || channel_id.0 == 0 || !self.stage_events_online() {
			return None;
		}
		let edit = VoiceStateEdit {
			guild_id,
			user_id: None,
			channel_id: Some(channel_id),
			suppress: raise.then_some(true),
			request_to_speak_timestamp: if raise {
				Patch::Value(now_iso)
			} else {
				Patch::Null
			},
		};
		if !edit.valid() {
			return None;
		}
		let request = self.stage_events.alloc_request(PendingKind::StageWrite);
		self.stage_events.error = None;
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::UpdateVoiceState(edit)),
		})
	}

	pub fn set_stage_speaker(
		&mut self,
		guild_id: Id,
		channel_id: Id,
		user_id: Option<Id>,
		speaker: bool,
	) -> Option<Command> {
		if guild_id.0 == 0 || channel_id.0 == 0 || !self.stage_events_online() {
			return None;
		}
		let edit = VoiceStateEdit {
			guild_id,
			user_id,
			channel_id: Some(channel_id),
			suppress: Some(!speaker),
			request_to_speak_timestamp: if speaker { Patch::Null } else { Patch::Absent },
		};
		if !edit.valid() {
			return None;
		}
		let request = self.stage_events.alloc_request(PendingKind::StageWrite);
		self.stage_events.error = None;
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::UpdateVoiceState(edit)),
		})
	}

	pub fn load_default_soundboard(&mut self) -> Option<Command> {
		if self.stage_events.default_soundboard_loading || !self.stage_events_online() {
			return None;
		}
		let request = self
			.stage_events
			.alloc_request(PendingKind::DefaultSoundboard);
		self.stage_events.default_soundboard_loading = true;
		self.stage_events.default_soundboard_error = None;
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::LoadDefaultSoundboard),
		})
	}

	pub fn send_soundboard_sound(
		&mut self,
		channel_id: Id,
		sound_id: Id,
		source_guild_id: Option<Id>,
	) -> Option<Command> {
		if channel_id.0 == 0 || sound_id.0 == 0 || !self.stage_events_online() {
			return None;
		}
		let request = self.stage_events.alloc_request(PendingKind::EffectSend);
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::SendSoundboardSound {
				channel_id,
				sound_id,
				source_guild_id,
			}),
		})
	}

	pub fn send_voice_channel_effect(
		&mut self,
		channel_id: Id,
		effect: VoiceChannelEffectSend,
	) -> Option<Command> {
		if channel_id.0 == 0 || !effect.valid() || !self.stage_events_online() {
			return None;
		}
		let request = self.stage_events.alloc_request(PendingKind::EffectSend);
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::SendVoiceChannelEffect { channel_id, effect }),
		})
	}

	pub fn load_scheduled_events(&mut self, guild_id: Id) -> Option<Command> {
		if guild_id.0 == 0
			|| self
				.stage_events
				.scheduled_events_loading
				.contains(&guild_id)
			|| !self.stage_events_online()
		{
			return None;
		}
		let request = self
			.stage_events
			.alloc_request(PendingKind::ScheduledEventsLoad(guild_id));
		self.stage_events.scheduled_events_loading.insert(guild_id);
		self.stage_events.scheduled_events_error = None;
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::LoadScheduledEvents { guild_id }),
		})
	}

	pub fn create_scheduled_event(
		&mut self,
		guild_id: Id,
		create: GuildScheduledEventCreate,
	) -> Option<Command> {
		if guild_id.0 == 0 || !create.valid() || !self.stage_events_online() {
			self.stage_events.scheduled_events_error =
				Some("Check event name, schedule, and location");
			return None;
		}
		let request = self
			.stage_events
			.alloc_request(PendingKind::ScheduledEventWrite);
		self.stage_events.busy = true;
		self.stage_events.scheduled_events_error = None;
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::CreateScheduledEvent {
				guild_id,
				create: Box::new(create),
			}),
		})
	}

	pub fn update_scheduled_event(
		&mut self,
		guild_id: Id,
		event_id: Id,
		edit: GuildScheduledEventEdit,
	) -> Option<Command> {
		if guild_id.0 == 0 || event_id.0 == 0 || !edit.valid() || !self.stage_events_online() {
			self.stage_events.scheduled_events_error = Some("Invalid event update");
			return None;
		}
		let request = self
			.stage_events
			.alloc_request(PendingKind::ScheduledEventWrite);
		self.stage_events.busy = true;
		self.stage_events.scheduled_events_error = None;
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::UpdateScheduledEvent {
				guild_id,
				event_id,
				edit: Box::new(edit),
			}),
		})
	}

	pub fn delete_scheduled_event(&mut self, guild_id: Id, event_id: Id) -> Option<Command> {
		if guild_id.0 == 0 || event_id.0 == 0 || !self.stage_events_online() {
			return None;
		}
		let request = self
			.stage_events
			.alloc_request(PendingKind::ScheduledEventWrite);
		self.stage_events.busy = true;
		self.stage_events.scheduled_events_error = None;
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::DeleteScheduledEvent { guild_id, event_id }),
		})
	}

	pub fn set_scheduled_event_interest(
		&mut self,
		guild_id: Id,
		event_id: Id,
		interested: bool,
	) -> Option<Command> {
		if guild_id.0 == 0 || event_id.0 == 0 || !self.stage_events_online() {
			return None;
		}
		let request = self
			.stage_events
			.alloc_request(PendingKind::ScheduledEventWrite);
		self.stage_events.scheduled_events_error = None;
		Some(Command::StageEvents {
			request,
			action: Box::new(Action::SetScheduledEventInterest {
				guild_id,
				event_id,
				interested,
			}),
		})
	}

	// ---- Event reducers ----

	pub(crate) fn reject_stage_events(&mut self, request: u64) {
		self.apply_stage_events(
			request,
			Err(Failure::ProtocolAt("Request was not queued; try again")),
		);
	}

	pub(crate) fn invalidate_stage_events(&mut self, failure: Option<Failure>) {
		let label = failure.map(Failure::label);
		self.stage_events.busy = false;
		self.stage_events.default_soundboard_loading = false;
		self.stage_events.scheduled_events_loading.clear();
		self.stage_events.pending.clear();
		if let Some(msg) = label {
			self.stage_events.error = Some(msg);
		}
	}

	pub(crate) fn apply_stage_events(&mut self, request: u64, result: Result<Outcome, Failure>) {
		let Some(kind) = self.stage_events.pending.remove(&request) else {
			return;
		};
		match kind {
			PendingKind::StageLoad(channel_id) => match result {
				Ok(Outcome::StageInstance(Some(inst))) => self.stage_events.upsert_stage(inst),
				Ok(Outcome::StageInstance(None)) => self.stage_events.remove_stage(channel_id),
				Err(f) => self.stage_events.error = Some(f.label()),
				_ => {}
			},
			PendingKind::StageWrite => {
				self.stage_events.busy = false;
				match result {
					Ok(Outcome::StageInstanceSaved(inst)) => {
						self.stage_events.error = None;
						self.stage_events.upsert_stage(inst);
					}
					Ok(Outcome::StageInstanceDeleted { channel_id }) => {
						self.stage_events.error = None;
						self.stage_events.remove_stage(channel_id);
					}
					Ok(Outcome::VoiceStateUpdated) => {
						self.stage_events.error = None;
					}
					Err(f) => self.stage_events.error = Some(f.label()),
					_ => {}
				}
			}
			PendingKind::DefaultSoundboard => {
				self.stage_events.default_soundboard_loading = false;
				match result {
					Ok(Outcome::DefaultSoundboardSounds(mut items)) => {
						items.truncate(MAX_DEFAULT_SOUNDBOARD_SOUNDS);
						self.stage_events.default_soundboard = Some(items);
						self.stage_events.default_soundboard_error = None;
						self.stage_events.bump();
					}
					Err(f) => self.stage_events.default_soundboard_error = Some(f.label()),
					_ => {}
				}
			}
			PendingKind::ScheduledEventsLoad(guild_id) => {
				self.stage_events.scheduled_events_loading.remove(&guild_id);
				match result {
					Ok(Outcome::ScheduledEvents {
						guild_id: resp_guild,
						mut events,
					}) if resp_guild == guild_id => {
						events.truncate(MAX_SCHEDULED_EVENTS);
						if let Some(existing) = self.stage_events.scheduled_events.get(&guild_id) {
							for ev in &mut events {
								if let Some(prev) = existing.iter().find(|e| e.id == ev.id) {
									ev.interested_by_me = prev.interested_by_me;
								}
							}
						}
						self.stage_events.scheduled_events.insert(guild_id, events);
						self.stage_events.scheduled_events_error = None;
						self.stage_events.bump();
					}
					Err(f) => self.stage_events.scheduled_events_error = Some(f.label()),
					_ => {}
				}
			}
			PendingKind::ScheduledEventWrite => {
				self.stage_events.busy = false;
				match result {
					Ok(Outcome::ScheduledEventSaved(ev)) => {
						self.stage_events.scheduled_events_error = None;
						self.stage_events.upsert_event(*ev);
					}
					Ok(Outcome::ScheduledEventDeleted { guild_id, event_id }) => {
						self.stage_events.scheduled_events_error = None;
						self.stage_events.remove_event(guild_id, event_id);
					}
					Ok(Outcome::ScheduledEventInterest {
						guild_id,
						event_id,
						interested,
					}) => {
						self.stage_events.scheduled_events_error = None;
						if let Some(list) = self.stage_events.scheduled_events.get_mut(&guild_id)
							&& let Some(ev) = list.iter_mut().find(|e| e.id == event_id)
							&& ev.interested_by_me != interested
						{
							ev.interested_by_me = interested;
							ev.user_count = Some(if interested {
								ev.user_count.unwrap_or(0).saturating_add(1)
							} else {
								ev.user_count.unwrap_or(1).saturating_sub(1)
							});
							self.stage_events.bump();
						}
					}
					Err(f) => self.stage_events.scheduled_events_error = Some(f.label()),
					_ => {}
				}
			}
			PendingKind::EffectSend => {
				if let Err(f) = result {
					self.stage_events.error = Some(f.label());
				}
			}
		}
	}

	pub(crate) fn apply_stage_events_live(&mut self, event: LiveEvent) {
		let own = self.user.as_ref().map(|u| u.id);
		let active_voice = self.voice.active.as_ref().map(|c| c.channel);
		match event {
			LiveEvent::StageInstanceCreate(inst) | LiveEvent::StageInstanceUpdate(inst) => {
				self.stage_events.upsert_stage(inst);
			}
			LiveEvent::StageInstanceDelete { channel_id, .. } => {
				self.stage_events.remove_stage(channel_id);
			}
			LiveEvent::StageInstancesSnapshot {
				guild_id,
				instances,
			} => {
				self.stage_events
					.stage_instances
					.retain(|_, s| s.guild_id != guild_id);
				for inst in instances {
					self.stage_events.upsert_stage(inst);
				}
				self.stage_events.bump();
			}
			LiveEvent::VoiceState(vs) => {
				self.stage_events.apply_voice_state(vs);
			}
			LiveEvent::VoiceStatesSnapshot { guild_id, states } => {
				if let Some(gid) = guild_id {
					self.stage_events
						.stage_voice_states
						.retain(|(g, _), _| *g != gid);
				}
				for vs in states {
					self.stage_events.apply_voice_state(vs);
				}
				self.stage_events.bump();
			}
			LiveEvent::VoiceChannelEffect(effect) => {
				self.stage_events.push_effect(effect, active_voice);
			}
			LiveEvent::GuildScheduledEventCreate(ev) | LiveEvent::GuildScheduledEventUpdate(ev) => {
				self.stage_events.upsert_event(*ev);
			}
			LiveEvent::GuildScheduledEventDelete { guild_id, event_id } => {
				self.stage_events.remove_event(guild_id, event_id);
			}
			LiveEvent::GuildScheduledEventsSnapshot { guild_id, events } => {
				let prev = self.stage_events.scheduled_events.remove(&guild_id);
				let mut next = events;
				next.truncate(MAX_SCHEDULED_EVENTS);
				if let Some(prev) = prev {
					for ev in &mut next {
						if let Some(old) = prev.iter().find(|e| e.id == ev.id) {
							ev.interested_by_me = old.interested_by_me;
						}
					}
				}
				if !next.is_empty() {
					self.stage_events.scheduled_events.insert(guild_id, next);
				}
				self.stage_events.bump();
			}
			LiveEvent::GuildScheduledEventUserAdd {
				guild_id,
				event_id,
				user_id,
			} => {
				if let Some(list) = self.stage_events.scheduled_events.get_mut(&guild_id)
					&& let Some(ev) = list.iter_mut().find(|e| e.id == event_id)
				{
					let is_me = own == Some(user_id);
					if !is_me || !ev.interested_by_me {
						ev.user_count = Some(ev.user_count.unwrap_or(0).saturating_add(1));
					}
					if is_me {
						ev.interested_by_me = true;
					}
					self.stage_events.bump();
				}
			}
			LiveEvent::GuildScheduledEventUserRemove {
				guild_id,
				event_id,
				user_id,
			} => {
				if let Some(list) = self.stage_events.scheduled_events.get_mut(&guild_id)
					&& let Some(ev) = list.iter_mut().find(|e| e.id == event_id)
				{
					let is_me = own == Some(user_id);
					if !is_me || ev.interested_by_me {
						ev.user_count = Some(ev.user_count.unwrap_or(1).saturating_sub(1));
					}
					if is_me {
						ev.interested_by_me = false;
					}
					self.stage_events.bump();
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use model::stage_events::{
		EVENT_ENTITY_STAGE_INSTANCE, EVENT_STATUS_SCHEDULED, STAGE_PRIVACY_GUILD_ONLY,
	};

	fn sample_stage(channel: Id, topic: &str) -> StageInstance {
		StageInstance {
			id: Id(1000 + channel.0),
			guild_id: Id(10),
			channel_id: channel,
			topic: topic.into(),
			privacy_level: STAGE_PRIVACY_GUILD_ONLY,
			discoverable_disabled: false,
			guild_scheduled_event_id: None,
		}
	}

	fn sample_event(id: Id, guild_id: Id, user_count: Option<u64>) -> GuildScheduledEvent {
		GuildScheduledEvent {
			id,
			guild_id,
			channel_id: Some(Id(20)),
			creator_id: Some(Id(1)),
			name: "Town Hall".into(),
			description: Some("Updates".into()),
			scheduled_start_time: "2026-12-25T18:00:00Z".into(),
			scheduled_end_time: None,
			privacy_level: STAGE_PRIVACY_GUILD_ONLY,
			status: EVENT_STATUS_SCHEDULED,
			entity_type: EVENT_ENTITY_STAGE_INSTANCE,
			location: None,
			user_count,
			image: None,
			interested_by_me: false,
		}
	}

	#[test]
	fn stage_instance_and_raised_hands_lifecycle() {
		let mut state = State::default();
		state.apply_stage_events_live(LiveEvent::StageInstanceCreate(sample_stage(
			Id(20),
			"Opening",
		)));
		assert_eq!(state.stage_instance(Id(20)).unwrap().topic, "Opening");

		state.apply_stage_events_live(LiveEvent::StageInstanceUpdate(sample_stage(Id(20), "Q&A")));
		assert_eq!(state.stage_instance(Id(20)).unwrap().topic, "Q&A");

		// Speakers vs audience vs raised hands ordered oldest-first.
		state.apply_stage_events_live(LiveEvent::VoiceState(StageVoiceState {
			guild_id: Id(10),
			channel_id: Id(20),
			user_id: Id(1),
			suppress: false,
			request_to_speak_ms: None,
		}));
		state.apply_stage_events_live(LiveEvent::VoiceState(StageVoiceState {
			guild_id: Id(10),
			channel_id: Id(20),
			user_id: Id(2),
			suppress: true,
			request_to_speak_ms: Some(500),
		}));
		state.apply_stage_events_live(LiveEvent::VoiceState(StageVoiceState {
			guild_id: Id(10),
			channel_id: Id(20),
			user_id: Id(3),
			suppress: true,
			request_to_speak_ms: Some(200),
		}));
		assert_eq!(state.stage_speakers(Id(10), Id(20)), vec![Id(1)]);
		assert_eq!(state.stage_audience(Id(10), Id(20)), vec![Id(2), Id(3)]);
		assert_eq!(
			state.stage_raised_hands(Id(10), Id(20)),
			vec![(Id(3), 200), (Id(2), 500)]
		);

		state.apply_stage_events_live(LiveEvent::StageInstanceDelete {
			guild_id: Id(10),
			channel_id: Id(20),
		});
		assert!(state.stage_instance(Id(20)).is_none());
	}

	#[test]
	fn voice_effects_ring_and_soundboard_cue_filter_by_active_channel() {
		let mut state = State::default();
		for i in 1..=(MAX_VOICE_EFFECTS_PER_CHANNEL as u64 + 4) {
			state.apply_stage_events_live(LiveEvent::VoiceChannelEffect(VoiceChannelEffect {
				channel_id: Id(20),
				guild_id: Some(Id(10)),
				user_id: Id(7),
				emoji_id: None,
				emoji_name: Some("🔥".into()),
				emoji_animated: false,
				animation_type: Some(1),
				animation_id: Some(1),
				sound_id: Some(Id(i)),
				sound_volume: Some(0.5),
				received_at_ms: i * 1000,
			}));
		}
		assert_eq!(
			state.voice_channel_effects(Id(20), 25_000, 100_000).len(),
			MAX_VOICE_EFFECTS_PER_CHANNEL
		);
		// Not in channel 20 -> no soundboard playback queued.
		assert!(state.take_pending_soundboard_plays().is_empty());

		state.voice.active = Some(crate::voice::Call {
			channel: Id(20),
			guild: Some(Id(10)),
			connected_at: None,
			channel_started_at: None,
			server_muted: false,
			server_deafened: false,
			request: 1,
			phase: crate::voice::Phase::Connected,
			muted: false,
			deafened: false,
			participants: Vec::new(),
			camera: false,
			watching: Vec::new(),
			error: None,
			reconnecting: None,
		});
		state.apply_stage_events_live(LiveEvent::VoiceChannelEffect(VoiceChannelEffect {
			channel_id: Id(20),
			guild_id: Some(Id(10)),
			user_id: Id(7),
			emoji_id: None,
			emoji_name: None,
			emoji_animated: false,
			animation_type: None,
			animation_id: None,
			sound_id: Some(Id(99)),
			sound_volume: Some(0.75),
			received_at_ms: 30_000,
		}));
		let plays = state.take_pending_soundboard_plays();
		assert_eq!(plays.len(), 1);
		assert_eq!(plays[0].sound_id, Id(99));
		assert_eq!(plays[0].sound_volume, 0.75);
	}

	#[test]
	fn scheduled_events_interest_and_live_updates() {
		let mut state = State {
			user: Some(model::User {
				kind: model::AccountKind::Human,
				webhook: false,
				id: Id(42),
				name: "alice".into(),
				avatar: None,
				discriminator: 0,
				primary_guild: None,
				cosmetics: None,
			}),
			..State::default()
		};
		state.apply_stage_events_live(LiveEvent::GuildScheduledEventCreate(Box::new(
			sample_event(Id(500), Id(10), Some(10)),
		)));
		assert_eq!(state.scheduled_events(Id(10)).len(), 1);
		state.apply_stage_events_live(LiveEvent::GuildScheduledEventUserAdd {
			guild_id: Id(10),
			event_id: Id(500),
			user_id: Id(42),
		});
		let ev = &state.scheduled_events(Id(10))[0];
		assert!(ev.interested_by_me);
		assert_eq!(ev.user_count, Some(11));
		// Duplicate USER_ADD for self doesn't double count.
		state.apply_stage_events_live(LiveEvent::GuildScheduledEventUserAdd {
			guild_id: Id(10),
			event_id: Id(500),
			user_id: Id(42),
		});
		assert_eq!(state.scheduled_events(Id(10))[0].user_count, Some(11));

		state.apply_stage_events_live(LiveEvent::GuildScheduledEventUserRemove {
			guild_id: Id(10),
			event_id: Id(500),
			user_id: Id(42),
		});
		let ev = &state.scheduled_events(Id(10))[0];
		assert!(!ev.interested_by_me);
		assert_eq!(ev.user_count, Some(10));

		state.apply_stage_events_live(LiveEvent::GuildScheduledEventDelete {
			guild_id: Id(10),
			event_id: Id(500),
		});
		assert!(state.scheduled_events(Id(10)).is_empty());
	}
}
