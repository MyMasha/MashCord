//! Pure, OS- and UI-free voice-channel watcher engine for [`VoiceWatcherConfig`].
//! Tracks occupants across all voice, stage, and private/hidden channels reported by the gateway,
//! captures IDs of everyone sharing a watched target's channel, and detects grouped-leave bursts.
use model::power_modules::VoiceWatcherConfig;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt::Write as _;
use std::time::{Duration, Instant};

const MAX_TRACKED_USERS: usize = 16_384;
const MAX_CAPTURED_PARTICIPANTS: usize = 2_048;
const MAX_ACTIVITY_LOG: usize = 500;
const MAX_SPAM_INCIDENTS: usize = 100;
const MAX_RECENT_LEAVES_PER_TARGET: usize = 256;
const MAX_NAME_BYTES: usize = 128;

type ChannelKey = (Option<String>, String);

/// Resolved member identity tracked inside a voice channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatcherMember {
	pub user_id: String,
	pub display_name: String,
	pub username: String,
}

/// Snapshot row supplied during initial guild/DM voice hydration.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceSnapshotEntry {
	pub guild_id: Option<String>,
	pub channel_id: String,
	pub user_id: String,
	pub username: Option<String>,
	pub display_name: Option<String>,
}

/// Captured participant who occupied a voice channel alongside one or more watched targets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CapturedParticipant {
	pub user_id: String,
	pub display_name: String,
	pub username: String,
	pub target_user_ids: BTreeSet<String>,
	pub first_seen_unix_ms: i64,
	pub last_seen_unix_ms: i64,
	pub currently_present: bool,
	pub join_count: u32,
	pub leave_count: u32,
}

/// Category of an entry stored in [`VoiceWatcherEngine::activity_log`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ActivityKind {
	TargetJoined,
	TargetMoved,
	TargetLeft,
	ParticipantJoined,
	ParticipantLeft,
	SpamDetected,
}

impl ActivityKind {
	fn as_str(self) -> &'static str {
		match self {
			Self::TargetJoined => "target_joined",
			Self::TargetMoved => "target_moved",
			Self::TargetLeft => "target_left",
			Self::ParticipantJoined => "participant_joined",
			Self::ParticipantLeft => "participant_left",
			Self::SpamDetected => "spam_detected",
		}
	}
}

/// Timestamped watcher event kept in a bounded ring buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatcherActivity {
	pub kind: ActivityKind,
	pub target_user_id: String,
	pub user_id: String,
	pub display_name: String,
	pub guild_id: Option<String>,
	pub channel_id: Option<String>,
	pub unix_ms: i64,
	pub detail: String,
}

/// Grouped-leave burst incident raised when distinct leaves meet `min_leaves` inside `window_secs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SpamIncident {
	pub id: u64,
	pub target_user_id: String,
	pub target_name: String,
	pub guild_id: Option<String>,
	pub channel_id: String,
	pub leaver_ids: Vec<String>,
	pub leaver_names: Vec<String>,
	pub window_secs: u16,
	pub triggered_at_unix_ms: i64,
}

/// Output signal returned by [`VoiceWatcherEngine::on_voice_state_update`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VoiceWatcherSignal {
	SpamDetected(SpamIncident),
	SpamBurstUpdated(SpamIncident),
	TargetJoinedChannel {
		target_user_id: String,
		guild_id: Option<String>,
		channel_id: String,
	},
}

/// Live summary of one watched target user.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TargetLiveStatus {
	pub user_id: String,
	pub display_name: String,
	pub guild_id: Option<String>,
	pub channel_id: Option<String>,
	pub occupant_count: usize,
	pub captured_count: usize,
}

struct LeaveStamp {
	user_id: String,
	display_name: String,
	at: Instant,
}

struct ActiveCooldown {
	incident_id: u64,
	channel: ChannelKey,
	last_triggered_at: Instant,
}

/// Stateful, bounded voice watcher engine.
pub struct VoiceWatcherEngine {
	channel_occupants: HashMap<ChannelKey, BTreeMap<String, WatcherMember>>,
	user_channel: HashMap<String, ChannelKey>,
	known_names: HashMap<String, (String, String)>,
	captured_participants: BTreeMap<String, CapturedParticipant>,
	recent_leaves: HashMap<String, VecDeque<LeaveStamp>>,
	active_cooldowns: HashMap<String, ActiveCooldown>,
	spam_incidents: Vec<SpamIncident>,
	active_banner: Option<u64>,
	activity_log: VecDeque<WatcherActivity>,
	next_incident_id: u64,
}

impl Default for VoiceWatcherEngine {
	fn default() -> Self {
		Self {
			channel_occupants: HashMap::new(),
			user_channel: HashMap::new(),
			known_names: HashMap::new(),
			captured_participants: BTreeMap::new(),
			recent_leaves: HashMap::new(),
			active_cooldowns: HashMap::new(),
			spam_incidents: Vec::new(),
			active_banner: None,
			activity_log: VecDeque::new(),
			next_incident_id: 1,
		}
	}
}

impl VoiceWatcherEngine {
	/// Creates an empty watcher engine.
	pub fn new() -> Self {
		Self::default()
	}

	/// Hydrates occupant maps from an initial voice snapshot and captures occupants already
	/// sharing a watched target's channel. Never triggers a spam alert.
	pub fn seed_snapshot(
		&mut self,
		entries: &[VoiceSnapshotEntry],
		cfg: &VoiceWatcherConfig,
		now_unix_ms: i64,
	) {
		for entry in entries {
			if entry.channel_id.is_empty() || entry.user_id.is_empty() {
				continue;
			}
			let new_key: ChannelKey = (entry.guild_id.clone(), entry.channel_id.clone());
			let is_target = is_target_id(cfg, &entry.user_id);
			let _ = self.place_user_in_channel(
				&entry.user_id,
				entry.username.as_deref(),
				entry.display_name.as_deref(),
				Some(new_key),
				is_target,
			);
		}
		self.sync_targets(cfg, now_unix_ms);
	}

	/// Applies one gateway voice state update, updating occupant maps, captured participants,
	/// activity logs, and rolling spam-leave detection windows.
	#[allow(clippy::too_many_arguments)]
	pub fn on_voice_state_update(
		&mut self,
		guild_id: Option<&str>,
		user_id: &str,
		username: Option<&str>,
		display_name: Option<&str>,
		new_channel_id: Option<&str>,
		now: Instant,
		unix_ms: i64,
		cfg: &VoiceWatcherConfig,
	) -> Vec<VoiceWatcherSignal> {
		let mut signals = Vec::new();
		if user_id.is_empty() {
			return signals;
		}
		let new_key: Option<ChannelKey> = new_channel_id
			.filter(|id| !id.is_empty())
			.map(|cid| (guild_id.map(str::to_owned), cid.to_owned()));
		let is_target = is_target_id(cfg, user_id);
		let (old_key, member) =
			self.place_user_in_channel(user_id, username, display_name, new_key.clone(), is_target);

		// Same-channel metadata update (mute/deafen/stream): refresh name on captured row only.
		if old_key == new_key {
			if let Some(captured) = self.captured_participants.get_mut(user_id) {
				if !member.display_name.is_empty() {
					captured.display_name = member.display_name;
				}
				if !member.username.is_empty() {
					captured.username = member.username;
				}
			}
			return signals;
		}

		// Step 1: Handle the watched target's own transition (join / move / leave).
		if is_target {
			match (&old_key, &new_key) {
				(None, Some(entered)) => {
					self.reset_target_window(user_id);
					self.capture_occupants_for_target(user_id, entered, unix_ms);
					self.push_activity(WatcherActivity {
						kind: ActivityKind::TargetJoined,
						target_user_id: user_id.to_owned(),
						user_id: user_id.to_owned(),
						display_name: member.display_name.clone(),
						guild_id: entered.0.clone(),
						channel_id: Some(entered.1.clone()),
						unix_ms,
						detail: format!("Joined channel {}", entered.1),
					});
					signals.push(VoiceWatcherSignal::TargetJoinedChannel {
						target_user_id: user_id.to_owned(),
						guild_id: entered.0.clone(),
						channel_id: entered.1.clone(),
					});
				}
				(Some(left), Some(entered)) => {
					self.reset_target_window(user_id);
					self.capture_occupants_for_target(user_id, entered, unix_ms);
					self.push_activity(WatcherActivity {
						kind: ActivityKind::TargetMoved,
						target_user_id: user_id.to_owned(),
						user_id: user_id.to_owned(),
						display_name: member.display_name.clone(),
						guild_id: entered.0.clone(),
						channel_id: Some(entered.1.clone()),
						unix_ms,
						detail: format!("Moved from {} to {}", left.1, entered.1),
					});
					signals.push(VoiceWatcherSignal::TargetJoinedChannel {
						target_user_id: user_id.to_owned(),
						guild_id: entered.0.clone(),
						channel_id: entered.1.clone(),
					});
				}
				(Some(left), None) => {
					self.push_activity(WatcherActivity {
						kind: ActivityKind::TargetLeft,
						target_user_id: user_id.to_owned(),
						user_id: user_id.to_owned(),
						display_name: member.display_name.clone(),
						guild_id: left.0.clone(),
						channel_id: Some(left.1.clone()),
						unix_ms,
						detail: format!("Left channel {}", left.1),
					});
					if cfg.include_target_leave
						&& let Some(sig) = self
							.record_leave_and_check_spam(user_id, left, &member, now, unix_ms, cfg)
					{
						signals.push(sig);
					}
					self.reset_target_window(user_id);
				}
				(None, None) => {}
			}
		}

		// Step 2: Evaluate join/leave impact on every watched target currently in a channel.
		let active_targets: Vec<(String, ChannelKey)> = cfg
			.target_user_ids
			.iter()
			.filter(|tid| tid.as_str() != user_id)
			.filter_map(|tid| {
				self.user_channel
					.get(tid)
					.cloned()
					.map(|ch| (tid.clone(), ch))
			})
			.collect();

		let mut joined_any_target_channel = false;
		let mut left_any_target_channel = false;

		for (target_id, target_channel) in active_targets {
			if new_key.as_ref() == Some(&target_channel)
				&& old_key.as_ref() != Some(&target_channel)
			{
				self.upsert_captured(
					&member,
					&target_id,
					unix_ms,
					!joined_any_target_channel,
					false,
				);
				joined_any_target_channel = true;
				self.push_activity(WatcherActivity {
					kind: ActivityKind::ParticipantJoined,
					target_user_id: target_id,
					user_id: member.user_id.clone(),
					display_name: member.display_name.clone(),
					guild_id: target_channel.0.clone(),
					channel_id: Some(target_channel.1.clone()),
					unix_ms,
					detail: format!("Joined channel {}", target_channel.1),
				});
			} else if old_key.as_ref() == Some(&target_channel)
				&& new_key.as_ref() != Some(&target_channel)
			{
				self.upsert_captured(
					&member,
					&target_id,
					unix_ms,
					false,
					!left_any_target_channel,
				);
				left_any_target_channel = true;
				self.push_activity(WatcherActivity {
					kind: ActivityKind::ParticipantLeft,
					target_user_id: target_id.clone(),
					user_id: member.user_id.clone(),
					display_name: member.display_name.clone(),
					guild_id: target_channel.0.clone(),
					channel_id: Some(target_channel.1.clone()),
					unix_ms,
					detail: format!("Left channel {}", target_channel.1),
				});
				if let Some(sig) = self.record_leave_and_check_spam(
					&target_id,
					&target_channel,
					&member,
					now,
					unix_ms,
					cfg,
				) {
					signals.push(sig);
				}
			}
		}

		// Keep `currently_present` accurate if a captured participant leaves all watched channels.
		if left_any_target_channel
			&& !joined_any_target_channel
			&& let Some(captured) = self.captured_participants.get_mut(user_id)
		{
			captured.currently_present = false;
		}
		// If the user is a target leaving their own channel, mark their own capture row absent if
		// they are no longer sharing any other target's channel.
		if is_target
			&& new_key.is_none()
			&& !left_any_target_channel
			&& !joined_any_target_channel
			&& let Some(captured) = self.captured_participants.get_mut(user_id)
		{
			captured.currently_present = false;
			captured.leave_count = captured.leave_count.saturating_add(1);
			captured.last_seen_unix_ms = unix_ms;
		}

		signals
	}

	/// Captures current occupants immediately for any watched target already sitting in a VC,
	/// and prunes rolling leave windows for targets removed from `cfg`.
	pub fn sync_targets(&mut self, cfg: &VoiceWatcherConfig, now_unix_ms: i64) {
		let active_ids: BTreeSet<&str> = cfg.target_user_ids.iter().map(String::as_str).collect();
		self.recent_leaves
			.retain(|tid, _| active_ids.contains(tid.as_str()));
		self.active_cooldowns
			.retain(|tid, _| active_ids.contains(tid.as_str()));

		let target_channels: Vec<(String, ChannelKey)> = cfg
			.target_user_ids
			.iter()
			.filter_map(|tid| {
				self.user_channel
					.get(tid)
					.cloned()
					.map(|ch| (tid.clone(), ch))
			})
			.collect();
		for (target_id, channel) in target_channels {
			self.capture_occupants_for_target(&target_id, &channel, now_unix_ms);
		}
	}

	/// Returns live status rows for all configured target user IDs in config order.
	pub fn target_statuses(&self, cfg: &VoiceWatcherConfig) -> Vec<TargetLiveStatus> {
		cfg.target_user_ids
			.iter()
			.map(|target_id| {
				let channel = self.user_channel.get(target_id);
				let occupant_count = channel.map_or(0, |key| {
					self.channel_occupants.get(key).map_or(0, BTreeMap::len)
				});
				let captured_count = self
					.captured_participants
					.values()
					.filter(|p| p.target_user_ids.contains(target_id))
					.count();
				let display_name = self
					.display_name_of(target_id)
					.unwrap_or(target_id.as_str())
					.to_owned();
				TargetLiveStatus {
					user_id: target_id.clone(),
					display_name,
					guild_id: channel.and_then(|(g, _)| g.clone()),
					channel_id: channel.map(|(_, c)| c.clone()),
					occupant_count,
					captured_count,
				}
			})
			.collect()
	}

	/// Returns all captured participants ordered by `user_id`.
	pub fn captured_list(&self) -> Vec<&CapturedParticipant> {
		self.captured_participants.values().collect()
	}

	/// Returns recorded spam incidents (oldest first, capped at 100).
	pub fn spam_incidents(&self) -> &[SpamIncident] {
		&self.spam_incidents
	}

	/// Returns the currently active banner incident, if any and not yet dismissed.
	pub fn active_banner_incident(&self) -> Option<&SpamIncident> {
		let id = self.active_banner?;
		self.spam_incidents.iter().find(|inc| inc.id == id)
	}

	/// Returns the bounded chronological activity log (oldest first, capped at 500).
	pub fn activity_log(&self) -> &VecDeque<WatcherActivity> {
		&self.activity_log
	}

	/// Dismisses the active top banner incident without deleting history.
	pub fn dismiss_banner(&mut self) {
		self.active_banner = None;
	}

	/// Clears all captured participants, or only associations with `target_filter`.
	pub fn clear_captured(&mut self, target_filter: Option<&str>) {
		match target_filter {
			None => self.captured_participants.clear(),
			Some(target_id) => {
				self.captured_participants.retain(|_, p| {
					p.target_user_ids.remove(target_id);
					!p.target_user_ids.is_empty()
				});
			}
		}
	}

	/// Exports unique captured user IDs separated by newlines.
	pub fn export_captured_ids(&self, target_filter: Option<&str>, present_only: bool) -> String {
		let mut out = String::new();
		for participant in self.captured_participants.values() {
			if present_only && !participant.currently_present {
				continue;
			}
			if let Some(target_id) = target_filter
				&& !participant.target_user_ids.contains(target_id)
			{
				continue;
			}
			if !out.is_empty() {
				out.push('\n');
			}
			out.push_str(&participant.user_id);
		}
		out
	}

	/// Exports captured participants, spam incidents, and recent activity as compact valid JSON.
	pub fn export_json(&self) -> String {
		let mut out = String::with_capacity(512);
		out.push_str("{\"captured_participants\":[");
		for (idx, p) in self.captured_participants.values().enumerate() {
			if idx > 0 {
				out.push(',');
			}
			out.push_str("{\"user_id\":");
			push_json_str(&mut out, &p.user_id);
			out.push_str(",\"display_name\":");
			push_json_str(&mut out, &p.display_name);
			out.push_str(",\"username\":");
			push_json_str(&mut out, &p.username);
			out.push_str(",\"target_user_ids\":[");
			for (t_idx, tid) in p.target_user_ids.iter().enumerate() {
				if t_idx > 0 {
					out.push(',');
				}
				push_json_str(&mut out, tid);
			}
			let _ = write!(
				out,
				"],\"first_seen_unix_ms\":{},\"last_seen_unix_ms\":{},\"currently_present\":{},\"join_count\":{},\"leave_count\":{}}}",
				p.first_seen_unix_ms,
				p.last_seen_unix_ms,
				p.currently_present,
				p.join_count,
				p.leave_count
			);
		}
		out.push_str("],\"spam_incidents\":[");
		for (idx, inc) in self.spam_incidents.iter().enumerate() {
			if idx > 0 {
				out.push(',');
			}
			let _ = write!(out, "{{\"id\":{},\"target_user_id\":", inc.id);
			push_json_str(&mut out, &inc.target_user_id);
			out.push_str(",\"target_name\":");
			push_json_str(&mut out, &inc.target_name);
			out.push_str(",\"guild_id\":");
			push_json_opt_str(&mut out, inc.guild_id.as_deref());
			out.push_str(",\"channel_id\":");
			push_json_str(&mut out, &inc.channel_id);
			out.push_str(",\"leaver_ids\":[");
			for (l_idx, lid) in inc.leaver_ids.iter().enumerate() {
				if l_idx > 0 {
					out.push(',');
				}
				push_json_str(&mut out, lid);
			}
			out.push_str("],\"leaver_names\":[");
			for (n_idx, name) in inc.leaver_names.iter().enumerate() {
				if n_idx > 0 {
					out.push(',');
				}
				push_json_str(&mut out, name);
			}
			let _ = write!(
				out,
				"],\"window_secs\":{},\"triggered_at_unix_ms\":{}}}",
				inc.window_secs, inc.triggered_at_unix_ms
			);
		}
		out.push_str("],\"activity_log\":[");
		for (idx, act) in self.activity_log.iter().enumerate() {
			if idx > 0 {
				out.push(',');
			}
			out.push_str("{\"kind\":");
			push_json_str(&mut out, act.kind.as_str());
			out.push_str(",\"target_user_id\":");
			push_json_str(&mut out, &act.target_user_id);
			out.push_str(",\"user_id\":");
			push_json_str(&mut out, &act.user_id);
			out.push_str(",\"display_name\":");
			push_json_str(&mut out, &act.display_name);
			out.push_str(",\"guild_id\":");
			push_json_opt_str(&mut out, act.guild_id.as_deref());
			out.push_str(",\"channel_id\":");
			push_json_opt_str(&mut out, act.channel_id.as_deref());
			let _ = write!(out, ",\"unix_ms\":{},\"detail\":", act.unix_ms);
			push_json_str(&mut out, &act.detail);
			out.push('}');
		}
		out.push_str("]}");
		out
	}

	/// Returns the current `(guild_id, channel_id)` of `user_id`, if currently in voice.
	pub fn current_channel_of(&self, user_id: &str) -> Option<&(Option<String>, String)> {
		self.user_channel.get(user_id)
	}

	/// Returns the number of tracked occupants currently in `(guild_id, channel_id)`.
	pub fn occupants_in(&self, guild_id: Option<&str>, channel_id: &str) -> usize {
		let key = (guild_id.map(str::to_owned), channel_id.to_owned());
		self.channel_occupants.get(&key).map_or(0, BTreeMap::len)
	}

	/// Returns the best known display name for `user_id`, if observed.
	pub fn display_name_of(&self, user_id: &str) -> Option<&str> {
		if let Some(key) = self.user_channel.get(user_id)
			&& let Some(member) = self.channel_occupants.get(key).and_then(|m| m.get(user_id))
			&& !member.display_name.is_empty()
		{
			return Some(member.display_name.as_str());
		}
		if let Some(captured) = self.captured_participants.get(user_id)
			&& !captured.display_name.is_empty()
		{
			return Some(captured.display_name.as_str());
		}
		self.known_names
			.get(user_id)
			.map(|(display, _)| display.as_str())
			.filter(|s| !s.is_empty())
	}

	fn place_user_in_channel(
		&mut self,
		user_id: &str,
		username: Option<&str>,
		display_name: Option<&str>,
		new_key: Option<ChannelKey>,
		is_target: bool,
	) -> (Option<ChannelKey>, WatcherMember) {
		let old_key = self.user_channel.get(user_id).cloned();
		let prev_member = old_key
			.as_ref()
			.and_then(|k| self.channel_occupants.get(k))
			.and_then(|m| m.get(user_id))
			.cloned();

		let member = self.resolve_member(user_id, username, display_name, prev_member.as_ref());

		// Remove from old channel if leaving or moving.
		if old_key != new_key
			&& let Some(ref prev_ch) = old_key
		{
			let mut empty = false;
			if let Some(map) = self.channel_occupants.get_mut(prev_ch) {
				map.remove(user_id);
				empty = map.is_empty();
			}
			if empty {
				self.channel_occupants.remove(prev_ch);
			}
		}

		match new_key {
			Some(ref next_ch) => {
				let has_room = is_target
					|| self.user_channel.contains_key(user_id)
					|| self.user_channel.len() < MAX_TRACKED_USERS;
				if has_room {
					self.user_channel
						.insert(user_id.to_owned(), next_ch.clone());
					self.channel_occupants
						.entry(next_ch.clone())
						.or_default()
						.insert(user_id.to_owned(), member.clone());
				}
			}
			None => {
				self.user_channel.remove(user_id);
			}
		}

		(old_key, member)
	}

	fn resolve_member(
		&mut self,
		user_id: &str,
		username: Option<&str>,
		display_name: Option<&str>,
		prev: Option<&WatcherMember>,
	) -> WatcherMember {
		let incoming_display = display_name
			.map(str::trim)
			.filter(|s| !s.is_empty())
			.map(|s| truncate_utf8(s, MAX_NAME_BYTES));
		let incoming_user = username
			.map(str::trim)
			.filter(|s| !s.is_empty())
			.map(|s| truncate_utf8(s, MAX_NAME_BYTES));
		let known = self.known_names.get(user_id);

		let resolved_username = incoming_user
			.or_else(|| prev.map(|m| m.username.clone()).filter(|s| !s.is_empty()))
			.or_else(|| known.map(|(_, u)| u.clone()).filter(|s| !s.is_empty()))
			.or_else(|| incoming_display.clone())
			.unwrap_or_else(|| user_id.to_owned());

		let resolved_display = incoming_display
			.or_else(|| {
				prev.map(|m| m.display_name.clone())
					.filter(|s| !s.is_empty() && s != user_id)
			})
			.or_else(|| {
				known
					.map(|(d, _)| d.clone())
					.filter(|s| !s.is_empty() && s != user_id)
			})
			.unwrap_or_else(|| resolved_username.clone());

		if self.known_names.contains_key(user_id) || self.known_names.len() < MAX_TRACKED_USERS {
			self.known_names.insert(
				user_id.to_owned(),
				(resolved_display.clone(), resolved_username.clone()),
			);
		}

		WatcherMember {
			user_id: user_id.to_owned(),
			display_name: resolved_display,
			username: resolved_username,
		}
	}

	fn capture_occupants_for_target(
		&mut self,
		target_id: &str,
		channel: &ChannelKey,
		now_unix_ms: i64,
	) {
		let Some(occupants) = self.channel_occupants.get(channel) else {
			return;
		};
		let members: Vec<WatcherMember> = occupants.values().cloned().collect();
		for member in members {
			let existing = self.captured_participants.get(&member.user_id);
			let already_linked_and_present = existing
				.is_some_and(|p| p.currently_present && p.target_user_ids.contains(target_id));
			self.upsert_captured(
				&member,
				target_id,
				now_unix_ms,
				!already_linked_and_present,
				false,
			);
		}
	}

	fn upsert_captured(
		&mut self,
		member: &WatcherMember,
		target_id: &str,
		unix_ms: i64,
		is_join: bool,
		is_leave: bool,
	) {
		if !self.captured_participants.contains_key(&member.user_id)
			&& self.captured_participants.len() >= MAX_CAPTURED_PARTICIPANTS
		{
			let victim = self
				.captured_participants
				.iter()
				.filter(|(_, p)| !p.currently_present)
				.min_by_key(|(_, p)| p.last_seen_unix_ms)
				.map(|(id, _)| id.clone());
			if let Some(id) = victim {
				self.captured_participants.remove(&id);
			} else {
				return;
			}
		}

		let entry = self
			.captured_participants
			.entry(member.user_id.clone())
			.or_insert_with(|| CapturedParticipant {
				user_id: member.user_id.clone(),
				display_name: member.display_name.clone(),
				username: member.username.clone(),
				target_user_ids: BTreeSet::new(),
				first_seen_unix_ms: unix_ms,
				last_seen_unix_ms: unix_ms,
				currently_present: !is_leave,
				join_count: 0,
				leave_count: 0,
			});

		if !member.display_name.is_empty() {
			entry.display_name = member.display_name.clone();
		}
		if !member.username.is_empty() {
			entry.username = member.username.clone();
		}
		entry.target_user_ids.insert(target_id.to_owned());
		entry.last_seen_unix_ms = unix_ms;
		if is_join {
			entry.currently_present = true;
			entry.join_count = entry.join_count.saturating_add(1);
		}
		if is_leave {
			entry.leave_count = entry.leave_count.saturating_add(1);
		}
	}

	fn reset_target_window(&mut self, target_id: &str) {
		self.recent_leaves.remove(target_id);
		self.active_cooldowns.remove(target_id);
	}

	fn record_leave_and_check_spam(
		&mut self,
		target_id: &str,
		channel: &ChannelKey,
		leaver: &WatcherMember,
		now: Instant,
		unix_ms: i64,
		cfg: &VoiceWatcherConfig,
	) -> Option<VoiceWatcherSignal> {
		let window = Duration::from_secs(u64::from(cfg.window_secs));
		let cooldown = Duration::from_secs(u64::from(cfg.cooldown_secs));
		let min_leaves = usize::from(cfg.min_leaves);

		let queue = self.recent_leaves.entry(target_id.to_owned()).or_default();
		queue.push_back(LeaveStamp {
			user_id: leaver.user_id.clone(),
			display_name: leaver.display_name.clone(),
			at: now,
		});
		while let Some(front) = queue.front() {
			if now
				.checked_duration_since(front.at)
				.is_some_and(|elapsed| elapsed > window)
			{
				queue.pop_front();
			} else {
				break;
			}
		}
		while queue.len() > MAX_RECENT_LEAVES_PER_TARGET {
			queue.pop_front();
		}

		// Collect distinct leavers inside the rolling window in first-seen order.
		let mut seen = BTreeSet::new();
		let mut distinct_ids = Vec::new();
		let mut distinct_names = Vec::new();
		for stamp in queue.iter() {
			if seen.insert(stamp.user_id.as_str()) {
				distinct_ids.push(stamp.user_id.clone());
				distinct_names.push(stamp.display_name.clone());
			}
		}

		if distinct_ids.len() < min_leaves {
			return None;
		}

		let in_cooldown = self.active_cooldowns.get(target_id).is_some_and(|cd| {
			cd.channel == *channel
				&& now
					.checked_duration_since(cd.last_triggered_at)
					.is_some_and(|elapsed| elapsed < cooldown)
		});

		if in_cooldown {
			let incident_id = self.active_cooldowns.get(target_id)?.incident_id;
			if let Some(inc) = self
				.spam_incidents
				.iter_mut()
				.find(|inc| inc.id == incident_id)
			{
				let mut merged = false;
				for (lid, lname) in distinct_ids.into_iter().zip(distinct_names) {
					if !inc.leaver_ids.iter().any(|existing| existing == &lid) {
						inc.leaver_ids.push(lid);
						inc.leaver_names.push(lname);
						merged = true;
					}
				}
				if merged {
					return Some(VoiceWatcherSignal::SpamBurstUpdated(inc.clone()));
				}
			}
			return None;
		}

		let id = self.next_incident_id;
		self.next_incident_id = self.next_incident_id.saturating_add(1);
		let target_name = self
			.display_name_of(target_id)
			.unwrap_or(target_id)
			.to_owned();
		let incident = SpamIncident {
			id,
			target_user_id: target_id.to_owned(),
			target_name: target_name.clone(),
			guild_id: channel.0.clone(),
			channel_id: channel.1.clone(),
			leaver_ids: distinct_ids,
			leaver_names: distinct_names,
			window_secs: cfg.window_secs,
			triggered_at_unix_ms: unix_ms,
		};

		if self.spam_incidents.len() >= MAX_SPAM_INCIDENTS {
			let evicted = self.spam_incidents.remove(0);
			if self.active_banner == Some(evicted.id) {
				self.active_banner = None;
			}
		}
		self.spam_incidents.push(incident.clone());
		self.active_banner = Some(id);
		self.active_cooldowns.insert(
			target_id.to_owned(),
			ActiveCooldown {
				incident_id: id,
				channel: channel.clone(),
				last_triggered_at: now,
			},
		);

		self.push_activity(WatcherActivity {
			kind: ActivityKind::SpamDetected,
			target_user_id: target_id.to_owned(),
			user_id: leaver.user_id.clone(),
			display_name: target_name,
			guild_id: channel.0.clone(),
			channel_id: Some(channel.1.clone()),
			unix_ms,
			detail: format!(
				"{} distinct leaves within {}s",
				incident.leaver_ids.len(),
				cfg.window_secs
			),
		});

		Some(VoiceWatcherSignal::SpamDetected(incident))
	}

	fn push_activity(&mut self, activity: WatcherActivity) {
		if self.activity_log.len() >= MAX_ACTIVITY_LOG {
			self.activity_log.pop_front();
		}
		self.activity_log.push_back(activity);
	}
}

fn is_target_id(cfg: &VoiceWatcherConfig, user_id: &str) -> bool {
	cfg.target_user_ids.iter().any(|id| id == user_id)
}

fn truncate_utf8(input: &str, max_bytes: usize) -> String {
	if input.len() <= max_bytes {
		return input.to_owned();
	}
	let mut end = max_bytes;
	while end > 0 && !input.is_char_boundary(end) {
		end -= 1;
	}
	input[..end].to_owned()
}

fn push_json_opt_str(out: &mut String, value: Option<&str>) {
	match value {
		Some(s) => push_json_str(out, s),
		None => out.push_str("null"),
	}
}

fn push_json_str(out: &mut String, value: &str) {
	out.push('"');
	for ch in value.chars() {
		match ch {
			'"' => out.push_str("\\\""),
			'\\' => out.push_str("\\\\"),
			'\n' => out.push_str("\\n"),
			'\r' => out.push_str("\\r"),
			'\t' => out.push_str("\\t"),
			c if (c as u32) < 0x20 => {
				let _ = write!(out, "\\u{:04x}", c as u32);
			}
			c => out.push(c),
		}
	}
	out.push('"');
}

#[cfg(test)]
mod tests {
	use super::*;

	fn test_cfg(targets: &[&str]) -> VoiceWatcherConfig {
		VoiceWatcherConfig {
			target_user_ids: targets.iter().map(|s| (*s).to_owned()).collect(),
			min_leaves: 3,
			window_secs: 5,
			cooldown_secs: 5,
			play_sound: true,
			os_notification: true,
			include_target_leave: false,
		}
	}

	fn entry(guild: Option<&str>, ch: &str, uid: &str, name: &str) -> VoiceSnapshotEntry {
		VoiceSnapshotEntry {
			guild_id: guild.map(str::to_owned),
			channel_id: ch.to_owned(),
			user_id: uid.to_owned(),
			username: Some(name.to_lowercase()),
			display_name: Some(name.to_owned()),
		}
	}

	#[test]
	fn snapshot_seeding_captures_occupants_without_firing_spam_alert() {
		let mut engine = VoiceWatcherEngine::new();
		let cfg = test_cfg(&["100000000000000001"]);
		let entries = vec![
			entry(Some("g1"), "vc1", "100000000000000001", "Target"),
			entry(Some("g1"), "vc1", "200000000000000001", "Alice"),
			entry(Some("g1"), "vc1", "200000000000000002", "Bob"),
			entry(Some("g1"), "vc2", "200000000000000003", "Charlie"),
		];
		engine.seed_snapshot(&entries, &cfg, 1_000);

		assert!(engine.spam_incidents().is_empty());
		assert!(engine.active_banner_incident().is_none());
		assert_eq!(engine.occupants_in(Some("g1"), "vc1"), 3);
		assert_eq!(engine.occupants_in(Some("g1"), "vc2"), 1);

		let ids = engine.export_captured_ids(Some("100000000000000001"), true);
		assert!(ids.contains("200000000000000001"));
		assert!(ids.contains("200000000000000002"));
		assert!(!ids.contains("200000000000000003"));
	}

	#[test]
	fn join_captures_new_participants_with_counts() {
		let mut engine = VoiceWatcherEngine::new();
		let cfg = test_cfg(&["100000000000000001"]);
		let t0 = Instant::now();

		engine.on_voice_state_update(
			Some("g1"),
			"100000000000000001",
			Some("target"),
			Some("Target"),
			Some("vc1"),
			t0,
			100,
			&cfg,
		);
		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000001",
			Some("alice"),
			Some("Alice"),
			Some("vc1"),
			t0 + Duration::from_secs(1),
			200,
			&cfg,
		);
		// Same-channel mute/deafen update must NOT bump join_count.
		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000001",
			Some("alice"),
			Some("Alice Muted"),
			Some("vc1"),
			t0 + Duration::from_secs(2),
			300,
			&cfg,
		);
		// Leave and rejoin increments both counts.
		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000001",
			None,
			None,
			None,
			t0 + Duration::from_secs(3),
			400,
			&cfg,
		);
		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000001",
			None,
			None,
			Some("vc1"),
			t0 + Duration::from_secs(4),
			500,
			&cfg,
		);

		let alice = engine
			.captured_list()
			.into_iter()
			.find(|p| p.user_id == "200000000000000001")
			.unwrap();
		assert_eq!(alice.join_count, 2);
		assert_eq!(alice.leave_count, 1);
		assert!(alice.currently_present);
		assert_eq!(alice.first_seen_unix_ms, 200);
		assert_eq!(alice.last_seen_unix_ms, 500);
		assert_eq!(alice.display_name, "Alice Muted");
	}

	#[test]
	fn target_moving_captures_new_vc_and_resets_leave_window() {
		let mut engine = VoiceWatcherEngine::new();
		let cfg = test_cfg(&["100000000000000001"]);
		let t0 = Instant::now();

		engine.seed_snapshot(
			&[
				entry(Some("g1"), "vc1", "100000000000000001", "Target"),
				entry(Some("g1"), "vc1", "200000000000000001", "U1"),
				entry(Some("g1"), "vc1", "200000000000000002", "U2"),
				entry(Some("g1"), "vc2", "200000000000000003", "U3"),
				entry(Some("g1"), "vc2", "200000000000000004", "U4"),
			],
			&cfg,
			100,
		);

		// Two leaves in vc1 before target moves.
		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000001",
			None,
			None,
			None,
			t0,
			110,
			&cfg,
		);
		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000002",
			None,
			None,
			None,
			t0 + Duration::from_secs(1),
			120,
			&cfg,
		);

		// Target moves to vc2 -> emits TargetJoinedChannel, captures U3 & U4, resets window.
		let sigs = engine.on_voice_state_update(
			Some("g1"),
			"100000000000000001",
			None,
			None,
			Some("vc2"),
			t0 + Duration::from_secs(2),
			130,
			&cfg,
		);
		assert!(sigs.iter().any(|s| matches!(
			s,
			VoiceWatcherSignal::TargetJoinedChannel { target_user_id, channel_id, .. }
			if target_user_id == "100000000000000001" && channel_id == "vc2"
		)));
		let ids = engine.export_captured_ids(None, false);
		assert!(ids.contains("200000000000000003"));
		assert!(ids.contains("200000000000000004"));

		// One leave in vc2 must NOT combine with the 2 leaves from vc1.
		let sigs = engine.on_voice_state_update(
			Some("g1"),
			"200000000000000003",
			None,
			None,
			None,
			t0 + Duration::from_secs(3),
			140,
			&cfg,
		);
		assert!(sigs.is_empty());
		assert!(engine.spam_incidents().is_empty());
	}

	#[test]
	fn leaves_below_min_leaves_do_not_trigger_spam() {
		let mut engine = VoiceWatcherEngine::new();
		let cfg = test_cfg(&["100000000000000001"]);
		let t0 = Instant::now();
		engine.seed_snapshot(
			&[
				entry(Some("g1"), "vc1", "100000000000000001", "Target"),
				entry(Some("g1"), "vc1", "200000000000000001", "U1"),
				entry(Some("g1"), "vc1", "200000000000000002", "U2"),
			],
			&cfg,
			100,
		);

		assert!(
			engine
				.on_voice_state_update(
					Some("g1"),
					"200000000000000001",
					None,
					None,
					None,
					t0,
					110,
					&cfg
				)
				.is_empty()
		);
		assert!(
			engine
				.on_voice_state_update(
					Some("g1"),
					"200000000000000002",
					None,
					None,
					None,
					t0 + Duration::from_secs(1),
					120,
					&cfg,
				)
				.is_empty()
		);
		// Same user rejoining and leaving again is still only 2 distinct leavers.
		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000001",
			None,
			None,
			Some("vc1"),
			t0 + Duration::from_secs(2),
			130,
			&cfg,
		);
		assert!(
			engine
				.on_voice_state_update(
					Some("g1"),
					"200000000000000001",
					None,
					None,
					None,
					t0 + Duration::from_secs(3),
					140,
					&cfg,
				)
				.is_empty()
		);
		assert!(engine.spam_incidents().is_empty());
	}

	#[test]
	fn distinct_leaves_in_window_trigger_spam_and_cooldown_merges_burst() {
		let mut engine = VoiceWatcherEngine::new();
		let cfg = test_cfg(&["100000000000000001"]);
		let t0 = Instant::now();
		engine.seed_snapshot(
			&[
				entry(Some("g1"), "vc1", "100000000000000001", "Target"),
				entry(Some("g1"), "vc1", "200000000000000001", "U1"),
				entry(Some("g1"), "vc1", "200000000000000002", "U2"),
				entry(Some("g1"), "vc1", "200000000000000003", "U3"),
				entry(Some("g1"), "vc1", "200000000000000004", "U4"),
			],
			&cfg,
			1_000,
		);

		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000001",
			None,
			None,
			None,
			t0,
			1_100,
			&cfg,
		);
		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000002",
			None,
			None,
			None,
			t0 + Duration::from_secs(1),
			1_200,
			&cfg,
		);
		let sigs = engine.on_voice_state_update(
			Some("g1"),
			"200000000000000003",
			None,
			None,
			None,
			t0 + Duration::from_secs(2),
			1_300,
			&cfg,
		);
		assert_eq!(sigs.len(), 1);
		assert!(matches!(sigs[0], VoiceWatcherSignal::SpamDetected(_)));
		assert_eq!(engine.spam_incidents().len(), 1);
		assert_eq!(engine.active_banner_incident().unwrap().leaver_ids.len(), 3);

		// 4th distinct leave during cooldown merges into incident #1 instead of duplicating.
		let sigs = engine.on_voice_state_update(
			Some("g1"),
			"200000000000000004",
			None,
			None,
			None,
			t0 + Duration::from_secs(3),
			1_400,
			&cfg,
		);
		assert_eq!(sigs.len(), 1);
		assert!(matches!(sigs[0], VoiceWatcherSignal::SpamBurstUpdated(_)));
		assert_eq!(engine.spam_incidents().len(), 1);
		assert_eq!(engine.active_banner_incident().unwrap().leaver_ids.len(), 4);
		assert!(
			engine
				.active_banner_incident()
				.unwrap()
				.leaver_ids
				.iter()
				.any(|id| id == "200000000000000004")
		);
	}

	#[test]
	fn leaves_outside_window_expire_cleanly() {
		let mut engine = VoiceWatcherEngine::new();
		let cfg = test_cfg(&["100000000000000001"]);
		let t0 = Instant::now();
		engine.seed_snapshot(
			&[
				entry(Some("g1"), "vc1", "100000000000000001", "Target"),
				entry(Some("g1"), "vc1", "200000000000000001", "U1"),
				entry(Some("g1"), "vc1", "200000000000000002", "U2"),
				entry(Some("g1"), "vc1", "200000000000000003", "U3"),
			],
			&cfg,
			100,
		);

		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000001",
			None,
			None,
			None,
			t0,
			110,
			&cfg,
		);
		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000002",
			None,
			None,
			None,
			t0 + Duration::from_secs(1),
			120,
			&cfg,
		);
		// 3rd leave arrives 6s after t0 (> 5s window), expiring U1's leave.
		let sigs = engine.on_voice_state_update(
			Some("g1"),
			"200000000000000003",
			None,
			None,
			None,
			t0 + Duration::from_secs(6),
			130,
			&cfg,
		);
		assert!(sigs.is_empty());
		assert!(engine.spam_incidents().is_empty());
	}

	#[test]
	fn sync_targets_captures_occupants_when_adding_id_already_in_vc() {
		let mut engine = VoiceWatcherEngine::new();
		let empty_cfg = test_cfg(&[]);
		engine.seed_snapshot(
			&[
				entry(Some("g1"), "vc1", "100000000000000001", "LateTarget"),
				entry(Some("g1"), "vc1", "200000000000000001", "PresentPeer"),
			],
			&empty_cfg,
			100,
		);
		assert!(engine.captured_list().is_empty());

		let cfg = test_cfg(&["100000000000000001"]);
		engine.sync_targets(&cfg, 200);
		let ids = engine.export_captured_ids(Some("100000000000000001"), true);
		assert!(ids.contains("200000000000000001"));
		let statuses = engine.target_statuses(&cfg);
		assert_eq!(statuses.len(), 1);
		assert_eq!(statuses[0].channel_id.as_deref(), Some("vc1"));
		assert_eq!(statuses[0].occupant_count, 2);
		assert_eq!(statuses[0].captured_count, 2);
		assert_eq!(statuses[0].display_name, "LateTarget");
	}

	#[test]
	fn export_clear_dismiss_and_include_target_leave() {
		let mut engine = VoiceWatcherEngine::new();
		let mut cfg = test_cfg(&["100000000000000001"]);
		cfg.include_target_leave = true;
		let t0 = Instant::now();

		engine.seed_snapshot(
			&[
				entry(Some("g1"), "vc1", "100000000000000001", "Target"),
				entry(Some("g1"), "vc1", "200000000000000001", "U1"),
				entry(Some("g1"), "vc1", "200000000000000002", "U2 \"Quoted\""),
			],
			&cfg,
			100,
		);
		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000001",
			None,
			None,
			None,
			t0,
			110,
			&cfg,
		);
		engine.on_voice_state_update(
			Some("g1"),
			"200000000000000002",
			None,
			None,
			None,
			t0 + Duration::from_secs(1),
			120,
			&cfg,
		);
		// Target leaves -> counts as 3rd leave with include_target_leave == true!
		let sigs = engine.on_voice_state_update(
			Some("g1"),
			"100000000000000001",
			None,
			None,
			None,
			t0 + Duration::from_secs(2),
			130,
			&cfg,
		);
		assert!(matches!(sigs[0], VoiceWatcherSignal::SpamDetected(_)));
		assert!(engine.active_banner_incident().is_some());

		engine.dismiss_banner();
		assert!(engine.active_banner_incident().is_none());
		assert_eq!(engine.spam_incidents().len(), 1);

		let json = engine.export_json();
		assert!(json.contains("\"captured_participants\":["));
		assert!(json.contains("U2 \\\"Quoted\\\""));
		assert!(json.contains("\"spam_incidents\":["));

		// Only absent participants remain, so present_only export is empty.
		assert!(engine.export_captured_ids(None, true).is_empty());
		assert_eq!(engine.export_captured_ids(None, false).lines().count(), 3);

		engine.clear_captured(Some("100000000000000001"));
		assert!(engine.captured_list().is_empty());
	}
}
