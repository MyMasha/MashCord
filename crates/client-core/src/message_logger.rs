//! Native bounded MessageLogger engine: deleted-message retention, edit history, ghost pings,
//! and structured session logs.
use crate::{Event, State};
use model::{Id, Message, MessagePatch, Patch};
use std::{
	collections::{BTreeMap, BTreeSet, VecDeque},
	mem::size_of,
	time::{SystemTime, UNIX_EPOCH},
};

pub use model::message_log::{
	LOG_ENTRY_OVERHEAD_BYTES, LoggedMessageEntry, LoggedMessageKind, MAX_EDIT_HISTORY_BYTES,
	MAX_LOG_BYTES, MAX_LOG_CONTENT_BYTES, MAX_LOG_ENTRIES, MAX_LOGGED_EDITS,
	MAX_REVISIONS_PER_MESSAGE,
};

const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
const MAX_GHOST_NOTICES: usize = 16;

fn now_unix_ms() -> i64 {
	SystemTime::now()
		.duration_since(UNIX_EPOCH)
		.ok()
		.and_then(|d| i64::try_from(d.as_millis()).ok())
		.unwrap_or(0)
}

fn snowflake_timestamp_ms(id: Id) -> i64 {
	i64::try_from((id.0 >> 22).saturating_add(DISCORD_EPOCH_MS)).unwrap_or(0)
}

fn contains_user_mention(content: &str, user_id: Id) -> bool {
	let raw = user_id.0.to_string();
	let plain = format!("<@{raw}>");
	let nick = format!("<@!{raw}>");
	content.contains(&plain) || content.contains(&nick)
}

fn contains_role_mention(content: &str, role_id: Id) -> bool {
	let tag = format!("<@&{}>", role_id.0);
	content.contains(&tag)
}

fn contains_everyone_mention(content: &str) -> bool {
	content.contains("@everyone") || content.contains("@here")
}

/// Mirrors `session_cache::Timeline::patch` field validation so invalid patches targeting
/// dormant resident windows or oversized bodies are never staged or logged.
fn valid_patch_for_logger(patch: &MessagePatch, ignore_reactions: bool) -> bool {
	!matches!(&patch.poll, Patch::Value(Some(poll)) if !poll.valid())
		&& !matches!(&patch.content, Patch::Value(s) if s.len() > 64 * 1024)
		&& (ignore_reactions
			|| !matches!(&patch.reactions, Patch::Value(r) if !model::valid_reactions(r)))
		&& !matches!(&patch.mentions, Patch::Value(users) if !model::valid_mentions(users))
		&& !matches!(&patch.application_id, Patch::Value(id) if id.0 == 0)
		&& !matches!(&patch.sticker_items, Patch::Value(s) if !model::valid_stickers(s, model::MAX_MESSAGE_STICKERS))
		&& !matches!(&patch.components, Patch::Value(c) if !model::valid_components(c))
		&& !matches!(&patch.embeds, Patch::Value(embeds) if !model::valid_embeds(embeds))
		&& !matches!(&patch.attachments, Patch::Value(attachments) if !model::valid_attachments(attachments))
}

/// Edit-log metadata captured before resident invalidation and committed only after patch admission.
pub(crate) struct StagedMessageEdit {
	message_id: Id,
	channel_id: Id,
	author_id: Id,
	guild_id: Option<Id>,
	author_name: String,
	before_content: String,
	after_content: String,
	ghost_ping: bool,
	previous_timestamp_ms: i64,
	timestamp: i64,
}

/// One prior version of an edited message captured in the session ring buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EditRevision {
	pub content: String,
	/// Unix timestamp in milliseconds for this prior version.
	pub timestamp_ms: i64,
}

impl EditRevision {
	pub fn bytes(&self) -> usize {
		size_of::<Self>() + self.content.len()
	}
}

/// Bounded per-session ring buffer of message edit revisions (FIFO eviction).
#[derive(Default, Debug)]
pub struct MessageEditHistory {
	revisions: BTreeMap<Id, Vec<EditRevision>>,
	order: VecDeque<Id>,
	bytes: usize,
}

impl MessageEditHistory {
	/// Records a previous message body and timestamp, enforcing count, per-message, and byte caps.
	pub fn record(&mut self, message_id: Id, previous_content: &str, timestamp_ms: i64) {
		if message_id.0 == 0 {
			return;
		}
		let revision = EditRevision {
			content: model::message_log::truncate_utf8(previous_content, MAX_LOG_CONTENT_BYTES),
			timestamp_ms,
		};
		let entry_bytes = revision.bytes() + size_of::<Id>();
		if entry_bytes > MAX_EDIT_HISTORY_BYTES {
			return;
		}

		let list = self.revisions.entry(message_id).or_default();
		while list.len() >= MAX_REVISIONS_PER_MESSAGE {
			let removed = list.remove(0);
			self.bytes = self.bytes.saturating_sub(removed.bytes() + size_of::<Id>());
			if let Some(pos) = self.order.iter().position(|id| *id == message_id) {
				self.order.remove(pos);
			}
		}
		list.push(revision);
		self.order.push_back(message_id);
		self.bytes = self.bytes.saturating_add(entry_bytes);

		while self.order.len() > MAX_LOGGED_EDITS || self.bytes > MAX_EDIT_HISTORY_BYTES {
			let Some(oldest_id) = self.order.pop_front() else {
				break;
			};
			let mut remove_key = false;
			if let Some(entries) = self.revisions.get_mut(&oldest_id) {
				if !entries.is_empty() {
					let removed = entries.remove(0);
					self.bytes = self.bytes.saturating_sub(removed.bytes() + size_of::<Id>());
				}
				remove_key = entries.is_empty();
			}
			if remove_key {
				self.revisions.remove(&oldest_id);
			}
		}
	}

	/// Prior revisions for `message_id`, oldest first.
	pub fn revisions(&self, message_id: Id) -> &[EditRevision] {
		self.revisions.get(&message_id).map_or(&[], Vec::as_slice)
	}

	/// Total number of revision entries currently stored across all messages.
	pub fn len(&self) -> usize {
		self.order.len()
	}

	pub fn is_empty(&self) -> bool {
		self.order.is_empty()
	}

	/// Conservative byte footprint of stored revisions.
	pub fn bytes(&self) -> usize {
		self.bytes
	}

	pub fn clear(&mut self) {
		self.revisions.clear();
		self.order.clear();
		self.bytes = 0;
	}
}

/// Non-intrusive notification payload emitted when a ghost ping is detected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GhostPingNotice {
	pub message_id: Id,
	pub channel_id: Id,
	pub guild_id: Option<Id>,
	pub author_name: String,
	/// `true` when the pinging message was deleted; `false` when the mention was edited out.
	pub deleted: bool,
}

/// Bounded in-memory MessageLogger state held on [`State`].
#[derive(Default, Debug)]
pub struct MessageLogger {
	enabled: bool,
	entries: VecDeque<LoggedMessageEntry>,
	entry_bytes: usize,
	edit_history: MessageEditHistory,
	ghost_ping_ids: BTreeSet<Id>,
	pending_ghost_notices: VecDeque<GhostPingNotice>,
	unread_ghost_pings: u32,
	pending_persist: VecDeque<LoggedMessageEntry>,
	pending_persist_bytes: usize,
}

impl MessageLogger {
	pub fn enabled(&self) -> bool {
		self.enabled
	}

	pub(crate) fn set_enabled(&mut self, enabled: bool) {
		self.enabled = enabled;
	}

	/// Logged events, oldest first.
	pub fn entries(&self) -> &VecDeque<LoggedMessageEntry> {
		&self.entries
	}

	pub fn entry_bytes(&self) -> usize {
		self.entry_bytes
	}

	pub fn edit_history(&self) -> &MessageEditHistory {
		&self.edit_history
	}

	pub fn message_edits(&self, message_id: Id) -> &[EditRevision] {
		self.edit_history.revisions(message_id)
	}

	pub fn is_ghost_ping(&self, message_id: Id) -> bool {
		self.ghost_ping_ids.contains(&message_id)
	}

	pub fn unread_ghost_pings(&self) -> u32 {
		self.unread_ghost_pings
	}

	pub fn mark_ghost_pings_seen(&mut self) {
		self.unread_ghost_pings = 0;
	}

	/// Drains queued ghost-ping toast notices for the UI.
	pub fn take_ghost_notices(&mut self) -> Vec<GhostPingNotice> {
		self.pending_ghost_notices.drain(..).collect()
	}

	/// Drains newly recorded entries awaiting opt-in SQLite persistence.
	pub fn take_pending_persist(&mut self) -> Vec<LoggedMessageEntry> {
		self.pending_persist_bytes = 0;
		self.pending_persist.drain(..).collect()
	}

	/// Drops pending persistence records when persistence is disabled.
	pub fn discard_pending_persist(&mut self) {
		self.pending_persist.clear();
		self.pending_persist_bytes = 0;
	}

	/// Clears all in-memory logs, edit history, ghost ping flags, and pending persistence records.
	pub fn clear(&mut self) {
		self.entries.clear();
		self.entry_bytes = 0;
		self.edit_history.clear();
		self.ghost_ping_ids.clear();
		self.pending_ghost_notices.clear();
		self.unread_ghost_pings = 0;
		self.pending_persist.clear();
		self.pending_persist_bytes = 0;
	}

	/// Merges persisted SQLite rows loaded on startup ahead of any entries already captured
	/// in the current session, without emitting retroactive ghost-ping notices.
	pub fn hydrate_persisted(&mut self, persisted: Vec<LoggedMessageEntry>) {
		if persisted.is_empty() {
			return;
		}
		let existing: Vec<LoggedMessageEntry> = self.entries.drain(..).collect();
		self.entry_bytes = 0;
		self.ghost_ping_ids.clear();

		for entry in persisted {
			self.push_entry(entry, false);
		}
		for entry in existing {
			let duplicate = self.entries.iter().any(|known| {
				known.message_id == entry.message_id
					&& known.timestamp == entry.timestamp
					&& known.kind == entry.kind
			});
			if !duplicate {
				self.push_entry(entry, false);
			}
		}
	}

	/// Appends a structured log entry directly (enforcing `MAX_LOG_ENTRIES` and `MAX_LOG_BYTES`).
	pub fn push_entry(&mut self, entry: LoggedMessageEntry, queue_persist: bool) {
		let entry = entry.clamped();
		if !entry.is_valid() {
			return;
		}
		let bytes = entry.bytes();
		if bytes > MAX_LOG_BYTES {
			return;
		}
		if entry.is_ghost_ping() {
			self.ghost_ping_ids.insert(entry.message_id);
		}
		if queue_persist {
			self.pending_persist.push_back(entry.clone());
			self.pending_persist_bytes = self.pending_persist_bytes.saturating_add(bytes);
			while self.pending_persist.len() > MAX_LOG_ENTRIES
				|| self.pending_persist_bytes > MAX_LOG_BYTES
			{
				let Some(dropped) = self.pending_persist.pop_front() else {
					break;
				};
				self.pending_persist_bytes =
					self.pending_persist_bytes.saturating_sub(dropped.bytes());
			}
		}
		self.entries.push_back(entry);
		self.entry_bytes = self.entry_bytes.saturating_add(bytes);
		while self.entries.len() > MAX_LOG_ENTRIES || self.entry_bytes > MAX_LOG_BYTES {
			let Some(evicted) = self.entries.pop_front() else {
				break;
			};
			self.entry_bytes = self.entry_bytes.saturating_sub(evicted.bytes());
			if evicted.is_ghost_ping()
				&& !self
					.entries
					.iter()
					.any(|e| e.message_id == evicted.message_id && e.is_ghost_ping())
			{
				self.ghost_ping_ids.remove(&evicted.message_id);
			}
		}
	}

	fn push_ghost_notice(&mut self, notice: GhostPingNotice) {
		self.unread_ghost_pings = self.unread_ghost_pings.saturating_add(1);
		if self.pending_ghost_notices.len() >= MAX_GHOST_NOTICES {
			self.pending_ghost_notices.pop_front();
		}
		self.pending_ghost_notices.push_back(notice);
	}

	fn record_delete(
		&mut self,
		message: &Message,
		guild_id: Option<Id>,
		author_name: String,
		ghost_ping: bool,
		timestamp: i64,
	) {
		let entry = LoggedMessageEntry {
			message_id: message.id,
			channel_id: message.channel,
			guild_id,
			author_id: message.author.id,
			author_name: author_name.clone(),
			timestamp,
			kind: LoggedMessageKind::Deleted,
			content: message.content.clone(),
			ghost_ping,
		};
		self.push_entry(entry, true);
		if ghost_ping {
			self.push_ghost_notice(GhostPingNotice {
				message_id: message.id,
				channel_id: message.channel,
				guild_id,
				author_name: model::message_log::truncate_utf8(
					&author_name,
					model::message_log::MAX_LOG_AUTHOR_BYTES,
				),
				deleted: true,
			});
		}
	}

	fn record_edit(&mut self, edit: StagedMessageEdit) {
		self.edit_history.record(
			edit.message_id,
			&edit.before_content,
			edit.previous_timestamp_ms,
		);
		let entry = LoggedMessageEntry {
			message_id: edit.message_id,
			channel_id: edit.channel_id,
			guild_id: edit.guild_id,
			author_id: edit.author_id,
			author_name: edit.author_name.clone(),
			timestamp: edit.timestamp,
			kind: LoggedMessageKind::Edited {
				before: edit.before_content,
				after: edit.after_content.clone(),
			},
			content: edit.after_content,
			ghost_ping: edit.ghost_ping,
		};
		self.push_entry(entry, true);
		if edit.ghost_ping {
			self.push_ghost_notice(GhostPingNotice {
				message_id: edit.message_id,
				channel_id: edit.channel_id,
				guild_id: edit.guild_id,
				author_name: model::message_log::truncate_utf8(
					&edit.author_name,
					model::message_log::MAX_LOG_AUTHOR_BYTES,
				),
				deleted: false,
			});
		}
	}
}

impl State {
	/// Enables or disables the native MessageLogger module, activating deleted-message retention
	/// independently of Wasm extensions.
	pub fn set_message_logger_enabled(&mut self, enabled: bool) {
		if self.message_logger.enabled() == enabled {
			return;
		}
		self.message_logger.set_enabled(enabled);
		self.sync_preserve_deleted_messages();
	}

	/// Prior edit revisions recorded for `message_id` in this session (oldest first).
	pub fn message_edits(&self, message_id: Id) -> &[EditRevision] {
		self.message_logger.message_edits(message_id)
	}

	/// Clears all session message logs, edit history, and ghost-ping indicators.
	pub fn clear_message_logs(&mut self) {
		self.message_logger.clear();
		self.revision = self.revision.wrapping_add(1);
	}

	/// Returns an already-loaded, non-deleted message from the active timeline or a dormant
	/// resident window for `channel`.
	fn loaded_message_for_logger(&self, channel: Id, id: Id) -> Option<&Message> {
		if self.selected == Some(channel) {
			if self.timeline.is_deleted(id) {
				return None;
			}
			if let Some(message) = self.timeline.get(id).filter(|m| m.channel == channel) {
				return Some(message);
			}
		}
		let resident = self.resident_timeline(channel)?;
		if resident.is_deleted(id) {
			return None;
		}
		resident.get(id).filter(|m| m.channel == channel)
	}

	/// Whether `message` pings the current user via direct mention, `@everyone`/`@here`,
	/// or one of the current user's roles in the message's guild.
	pub(crate) fn message_mentions_me(&self, message: &Message) -> bool {
		let Some(me) = self.user.as_ref() else {
			return false;
		};
		if message.author.id == me.id {
			return false;
		}
		if message.mentions.iter().any(|user| user.id == me.id) {
			return true;
		}
		if message.mention_everyone {
			return true;
		}
		if !message.mention_roles.is_empty()
			&& let Some(guild) = self.channel(message.channel).and_then(|c| c.guild)
			&& self
				.permissions
				.guilds
				.get(&guild)
				.and_then(|g| g.member.as_ref())
				.is_some_and(|member| {
					message
						.mention_roles
						.iter()
						.any(|role| member.roles.contains(role))
				}) {
			return true;
		}
		false
	}

	/// Whether applying `patch` to `old` removes a mention of the current user (ghost ping edit).
	fn patch_removed_my_mention(&self, old: &Message, patch: &MessagePatch) -> bool {
		if !self.message_mentions_me(old) {
			return false;
		}
		let Some(me) = self.user.as_ref() else {
			return false;
		};
		let new_content = match &patch.content {
			Patch::Value(content) => Some(content.as_str()),
			_ => None,
		};

		let had_direct = old.mentions.iter().any(|user| user.id == me.id);
		let still_direct = match &patch.mentions {
			Patch::Value(mentions) => mentions.iter().any(|user| user.id == me.id),
			Patch::Null => false,
			Patch::Absent => {
				if !had_direct {
					false
				} else if let Some(content) = new_content {
					if contains_user_mention(&old.content, me.id) {
						contains_user_mention(content, me.id)
					} else {
						true
					}
				} else {
					true
				}
			}
		};

		let still_everyone = if !old.mention_everyone {
			false
		} else if let Some(content) = new_content {
			if contains_everyone_mention(&old.content) {
				contains_everyone_mention(content)
			} else {
				true
			}
		} else {
			true
		};

		let matching_roles: Vec<Id> = if old.mention_roles.is_empty() {
			Vec::new()
		} else {
			self.channel(old.channel)
				.and_then(|c| c.guild)
				.and_then(|guild| self.permissions.guilds.get(&guild))
				.and_then(|g| g.member.as_ref())
				.map(|member| {
					old.mention_roles
						.iter()
						.copied()
						.filter(|role| member.roles.contains(role))
						.collect()
				})
				.unwrap_or_default()
		};
		let still_role = if matching_roles.is_empty() {
			false
		} else if let Some(content) = new_content {
			matching_roles.iter().any(|role| {
				if contains_role_mention(&old.content, *role) {
					contains_role_mention(content, *role)
				} else {
					true
				}
			})
		} else {
			true
		};

		!(still_direct || still_everyone || still_role)
	}

	/// Captures edit-log metadata before `invalidate_resident_event` and `timeline.patch` run.
	/// Callers must commit the returned edit only after the patch is accepted.
	pub(crate) fn prepare_message_patch_log(
		&self,
		patch: &MessagePatch,
	) -> Option<StagedMessageEdit> {
		if !self.message_logger.enabled()
			|| !valid_patch_for_logger(patch, self.reactions.invalidated(patch.id))
		{
			return None;
		}
		let Patch::Value(new_content) = &patch.content else {
			return None;
		};
		let old = self.loaded_message_for_logger(patch.channel, patch.id)?;
		// Gateway updates describe the outer message, never edits to its frozen snapshot.
		if old.forwarded {
			return None;
		}
		// Ignore out-of-order older edits, mirroring timeline reconciliation.
		if matches!(patch.edited, Patch::Value(at) if old.edited_at.is_some_and(|prev| at < prev)) {
			return None;
		}
		// If this is our own optimistic edit landing back from the gateway, recover the
		// pre-edit content captured before optimistic patching.
		let before_content = self
			.message_actions
			.pending_edit_before(patch.channel, patch.id)
			.map(str::to_owned)
			.unwrap_or_else(|| old.content.clone());
		// Ignore no-op edits where message content did not change (e.g., embed unfurls).
		if before_content == *new_content {
			return None;
		}
		let guild_id = self.channel(patch.channel).and_then(|c| c.guild);
		let author_name = self.message_author_name(old).to_owned();
		let ghost_ping = self.patch_removed_my_mention(old, patch);
		let previous_timestamp_ms = old
			.edited_at
			.and_then(|ns| i64::try_from(ns / 1_000_000).ok())
			.unwrap_or_else(|| snowflake_timestamp_ms(old.id));
		let timestamp = match patch.edited {
			Patch::Value(ns) => i64::try_from(ns / 1_000_000).unwrap_or_else(|_| now_unix_ms()),
			_ => now_unix_ms(),
		};
		Some(StagedMessageEdit {
			message_id: old.id,
			channel_id: old.channel,
			author_id: old.author.id,
			guild_id,
			author_name,
			before_content,
			after_content: new_content.clone(),
			ghost_ping,
			previous_timestamp_ms,
			timestamp,
		})
	}

	/// Commits a previously staged edit log after the corresponding patch was accepted.
	pub(crate) fn commit_message_patch_log(&mut self, edit: StagedMessageEdit) {
		self.message_logger.record_edit(edit);
	}

	/// Observes incoming delete events before `timeline` and `resident` mutate.
	/// `Event::Patch` is staged via `prepare_message_patch_log` and committed only if accepted.
	pub(crate) fn observe_message_logger(&mut self, event: &Event) {
		if !self.message_logger.enabled() {
			return;
		}
		match event {
			Event::Delete { channel, id } => {
				let Some(old) = self.loaded_message_for_logger(*channel, *id).cloned() else {
					return;
				};
				let guild_id = self.channel(*channel).and_then(|c| c.guild);
				let author_name = self.message_author_name(&old).to_owned();
				let ghost_ping = self.message_mentions_me(&old);
				self.message_logger.record_delete(
					&old,
					guild_id,
					author_name,
					ghost_ping,
					now_unix_ms(),
				);
			}
			Event::DeleteBulk { channel, ids } if ids.len() <= 100 => {
				let guild_id = self.channel(*channel).and_then(|c| c.guild);
				let timestamp = now_unix_ms();
				let mut seen = BTreeSet::new();
				let mut recorded = Vec::new();
				for id in ids {
					if !seen.insert(*id) {
						continue;
					}
					if let Some(old) = self.loaded_message_for_logger(*channel, *id) {
						recorded.push((
							old.clone(),
							self.message_author_name(old).to_owned(),
							self.message_mentions_me(old),
						));
					}
				}
				for (old, author_name, ghost_ping) in recorded {
					self.message_logger.record_delete(
						&old,
						guild_id,
						author_name,
						ghost_ping,
						timestamp,
					);
				}
			}
			_ => {}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Envelope, Event, State};
	use model::{Channel, Guild, User};

	fn user(id: u64, name: &str) -> User {
		User {
			primary_guild: None,
			cosmetics: None,
			id: Id(id),
			name: name.into(),
			avatar: None,
			discriminator: 0,
			kind: Default::default(),
			webhook: false,
		}
	}

	fn sample_message(id: u64, channel: u64, author: User, content: &str) -> Message {
		Message {
			poll: None,
			sticker_items: vec![],
			flags: 0,
			ephemeral: false,
			components: vec![],
			application_id: None,
			reactions: None,
			id: Id(id),
			channel: Id(channel),
			author,
			author_roles: vec![],
			author_nick: None,
			content: content.into(),
			mentions: vec![],
			mention_roles: vec![],
			mention_everyone: false,
			suppress_notifications: false,
			edited: false,
			edited_at: None,
			revision: 0,
			nonce: None,
			reply_to: None,
			kind: 0,
			reply_deleted: false,
			forwarded: false,
			interaction: None,
			unsupported: false,
			extra_content: Default::default(),
			embeds: vec![],
			embeds_suppressed: false,
			attachments: vec![],
		}
	}

	fn content_patch(
		channel: u64,
		id: u64,
		content: &str,
		edited_at: Option<i128>,
		mentions: Patch<Vec<User>>,
	) -> MessagePatch {
		MessagePatch {
			poll: Patch::Absent,
			sticker_items: Patch::Absent,
			flags: Patch::Absent,
			components: Patch::Absent,
			application_id: Patch::Absent,
			extra_content: Default::default(),
			reactions: Patch::Absent,
			id: Id(id),
			channel: Id(channel),
			content: Patch::Value(content.into()),
			mentions,
			edited: edited_at.map_or(Patch::Absent, Patch::Value),
			embeds: Patch::Absent,
			embeds_suppressed: Patch::Absent,
			attachments: Patch::Absent,
		}
	}

	fn ready_state() -> State {
		let mut state = State {
			auth: crate::auth::AuthState::Authenticated,
			gateway_connected: true,
			..State::default()
		};
		let me = user(1, "Me");
		let guild = Guild {
			default_message_notifications: None,
			stickers: None,
			emojis: None,
			id: Id(10),
			name: "Test Guild".into(),
			icon: None,
			banner: None,
		};
		let channel = Channel {
			user_limit: None,
			slowmode: 0,
			nsfw: false,
			id: Id(20),
			guild: Some(Id(10)),
			parent_id: None,
			kind: 0,
			position: 0,
			name: "general".into(),
			recipients: vec![],
			last_message: None,
			icon: None,
			member_list_id: None,
			tags: None,
			message_count: None,
		};
		let permissions = model::permissions::Snapshot {
			guilds: vec![model::permissions::Guild {
				id: Id(10),
				owner: Some(Id(99)),
				roles: Some(vec![
					model::permissions::Role {
						id: Id(10),
						bits: model::permissions::VIEW_CHANNEL
							| model::permissions::READ_MESSAGE_HISTORY
							| model::permissions::SEND_MESSAGES,
						name: "@everyone".into(),
						color: 0,
						secondary_color: None,
						tertiary_color: None,
						position: 0,
						hoist: false,
						managed: false,
					},
					model::permissions::Role {
						id: Id(777),
						bits: 0,
						name: "Pingable".into(),
						color: 0,
						secondary_color: None,
						tertiary_color: None,
						position: 1,
						hoist: false,
						managed: false,
					},
				]),
				member: Some(model::permissions::Member {
					roles: vec![Id(777)],
					timeout_until: None,
				}),
			}],
			channels: vec![model::permissions::Channel {
				id: Id(20),
				guild: Id(10),
				overwrites: Some(vec![]),
			}],
		};
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Ready {
				permissions,
				user: me,
				guilds: vec![guild],
				channels: vec![channel],
			},
		});
		assert_eq!(
			state.auth,
			crate::auth::AuthState::Authenticated,
			"{}",
			state.status
		);
		let _ = state.select(Id(20));
		assert_eq!(state.selected, Some(Id(20)));
		state.freshness = model::Freshness::Fresh;
		state
	}

	fn apply_event(state: &mut State, event: Event) {
		let generation = state.generation;
		state.apply(Envelope { generation, event });
	}

	#[test]
	fn deleted_message_retention_works_natively_when_enabled_and_stays_off_when_disabled() {
		// Disabled by default: deleted message payload is dropped and nothing is logged.
		let mut off = ready_state();
		let alice = user(2, "Alice");
		apply_event(
			&mut off,
			Event::Message(sample_message(100, 20, alice.clone(), "gone forever")),
		);
		apply_event(
			&mut off,
			Event::Delete {
				channel: Id(20),
				id: Id(100),
			},
		);
		assert!(off.timeline.is_deleted(Id(100)));
		assert!(off.timeline.get_display(Id(100)).is_none());
		assert!(off.message_logger.entries().is_empty());

		// Enabled natively (with zero Wasm extensions): payload is retained and logged.
		let mut on = ready_state();
		on.set_message_logger_enabled(true);
		assert!(on.preserve_deleted_messages);
		apply_event(
			&mut on,
			Event::Message(sample_message(101, 20, alice, "retained body")),
		);
		apply_event(
			&mut on,
			Event::Delete {
				channel: Id(20),
				id: Id(101),
			},
		);
		assert!(on.timeline.is_deleted(Id(101)));
		assert_eq!(
			on.timeline.get_display(Id(101)).map(|m| m.content.as_str()),
			Some("retained body")
		);
		assert_eq!(on.message_logger.entries().len(), 1);
		let entry = &on.message_logger.entries()[0];
		assert_eq!(entry.message_id, Id(101));
		assert_eq!(entry.channel_id, Id(20));
		assert_eq!(entry.guild_id, Some(Id(10)));
		assert_eq!(entry.kind, LoggedMessageKind::Deleted);
		assert_eq!(entry.content, "retained body");
		assert!(!entry.ghost_ping);

		// Turning native logger off drops retained deleted payloads from the timeline.
		on.set_message_logger_enabled(false);
		assert!(!on.preserve_deleted_messages);
		assert!(on.timeline.get_display(Id(101)).is_none());
	}

	#[test]
	fn edit_history_records_revisions_ignores_noops_and_enforces_fifo_bounds() {
		let mut state = ready_state();
		state.set_message_logger_enabled(true);
		let bob = user(3, "Bob");
		apply_event(
			&mut state,
			Event::Message(sample_message(200, 20, bob, "v1")),
		);

		// No-op content edit (same content, e.g. embed unfurl) is ignored.
		apply_event(
			&mut state,
			Event::Patch(content_patch(
				20,
				200,
				"v1",
				Some(1_000_000_000),
				Patch::Absent,
			)),
		);
		assert!(state.message_edits(Id(200)).is_empty());
		assert!(state.message_logger.entries().is_empty());

		// Three real edits produce three prior revisions in chronological order.
		apply_event(
			&mut state,
			Event::Patch(content_patch(
				20,
				200,
				"v2",
				Some(2_000_000_000),
				Patch::Absent,
			)),
		);
		apply_event(
			&mut state,
			Event::Patch(content_patch(
				20,
				200,
				"v3",
				Some(3_000_000_000),
				Patch::Absent,
			)),
		);
		apply_event(
			&mut state,
			Event::Patch(content_patch(
				20,
				200,
				"v4",
				Some(4_000_000_000),
				Patch::Absent,
			)),
		);
		let edits: Vec<&str> = state
			.message_edits(Id(200))
			.iter()
			.map(|rev| rev.content.as_str())
			.collect();
		assert_eq!(edits, vec!["v1", "v2", "v3"]);
		assert_eq!(state.message_logger.entries().len(), 3);
		assert_eq!(
			state.message_logger.entries()[2].kind,
			LoggedMessageKind::Edited {
				before: "v3".into(),
				after: "v4".into(),
			}
		);

		// Per-message cap (MAX_REVISIONS_PER_MESSAGE = 8) evicts oldest for that message.
		let mut history = MessageEditHistory::default();
		for i in 0..12 {
			history.record(Id(500), &format!("rev-{i}"), i as i64);
		}
		assert_eq!(history.revisions(Id(500)).len(), MAX_REVISIONS_PER_MESSAGE);
		assert_eq!(history.revisions(Id(500))[0].content, "rev-4");
		assert_eq!(
			history.revisions(Id(500))[MAX_REVISIONS_PER_MESSAGE - 1].content,
			"rev-11"
		);

		// Global count cap (MAX_LOGGED_EDITS = 256) evicts oldest across messages FIFO.
		let mut count_capped = MessageEditHistory::default();
		for id in 1..=(MAX_LOGGED_EDITS as u64 + 20) {
			count_capped.record(Id(id), "short", id as i64);
		}
		assert_eq!(count_capped.len(), MAX_LOGGED_EDITS);
		assert!(count_capped.revisions(Id(1)).is_empty());
		assert!(count_capped.revisions(Id(20)).is_empty());
		assert_eq!(count_capped.revisions(Id(21)).len(), 1);

		// Global byte cap (MAX_EDIT_HISTORY_BYTES = 512 KiB) evicts oldest FIFO.
		let mut byte_capped = MessageEditHistory::default();
		let big = "x".repeat(MAX_LOG_CONTENT_BYTES);
		for id in 1..=200_u64 {
			byte_capped.record(Id(id), &big, id as i64);
		}
		assert!(byte_capped.bytes() <= MAX_EDIT_HISTORY_BYTES);
		assert!(byte_capped.revisions(Id(1)).is_empty());
		assert_eq!(byte_capped.revisions(Id(200)).len(), 1);
	}

	#[test]
	fn ghost_ping_detection_flags_deleted_mentions_and_removed_mention_edits() {
		let mut state = ready_state();
		state.set_message_logger_enabled(true);
		let me = user(1, "Me");
		let eve = user(4, "Eve");

		// 1. Deleted message with direct @me mention -> ghost ping.
		let mut direct_msg = sample_message(300, 20, eve.clone(), "hey <@1> look!");
		direct_msg.mentions.push(me.clone());
		apply_event(&mut state, Event::Message(direct_msg));
		apply_event(
			&mut state,
			Event::Delete {
				channel: Id(20),
				id: Id(300),
			},
		);
		assert!(state.message_logger.is_ghost_ping(Id(300)));
		let deleted_entry = &state.message_logger.entries()[0];
		assert!(deleted_entry.ghost_ping);
		assert_eq!(deleted_entry.kind, LoggedMessageKind::Deleted);

		// 2. Deleted message with matching guild role (Id(777)) -> ghost ping.
		let mut role_msg = sample_message(301, 20, eve.clone(), "calling <@&777>");
		role_msg.mention_roles.push(Id(777));
		apply_event(&mut state, Event::Message(role_msg));
		apply_event(
			&mut state,
			Event::Delete {
				channel: Id(20),
				id: Id(301),
			},
		);
		assert!(state.message_logger.is_ghost_ping(Id(301)));

		// 3. Edit that removes @me mention -> ghost ping.
		let mut edited_msg = sample_message(302, 20, eve.clone(), "pinging <@1> now");
		edited_msg.mentions.push(me.clone());
		apply_event(&mut state, Event::Message(edited_msg));
		apply_event(
			&mut state,
			Event::Patch(content_patch(
				20,
				302,
				"never mind",
				Some(5_000_000_000),
				Patch::Value(vec![]),
			)),
		);
		assert!(state.message_logger.is_ghost_ping(Id(302)));
		let edit_entry = state.message_logger.entries().back().unwrap();
		assert!(edit_entry.ghost_ping);
		assert_eq!(
			edit_entry.kind,
			LoggedMessageKind::Edited {
				before: "pinging <@1> now".into(),
				after: "never mind".into(),
			}
		);

		// 4. Self-authored deletion mentioning @everyone is NOT a ghost ping.
		let mut self_msg = sample_message(303, 20, me, "@everyone oops");
		self_msg.mention_everyone = true;
		apply_event(&mut state, Event::Message(self_msg));
		apply_event(
			&mut state,
			Event::Delete {
				channel: Id(20),
				id: Id(303),
			},
		);
		assert!(!state.message_logger.is_ghost_ping(Id(303)));

		// Three ghost ping notices were emitted (300, 301, 302).
		assert_eq!(state.message_logger.unread_ghost_pings(), 3);
		let notices = state.message_logger.take_ghost_notices();
		assert_eq!(notices.len(), 3);
		assert!(notices[0].deleted);
		assert!(notices[1].deleted);
		assert!(!notices[2].deleted);
	}

	#[test]
	fn structured_log_store_enforces_entry_and_byte_caps() {
		let mut logger = MessageLogger::default();
		for i in 1..=(MAX_LOG_ENTRIES as u64 + 50) {
			logger.push_entry(
				LoggedMessageEntry {
					message_id: Id(i),
					channel_id: Id(20),
					guild_id: Some(Id(10)),
					author_id: Id(2),
					author_name: "Alice".into(),
					timestamp: i as i64,
					kind: LoggedMessageKind::Deleted,
					content: format!("msg {i}"),
					ghost_ping: false,
				},
				true,
			);
		}
		assert_eq!(logger.entries().len(), MAX_LOG_ENTRIES);
		assert_eq!(logger.entries()[0].message_id, Id(51));
		assert!(logger.entry_bytes() <= MAX_LOG_BYTES);

		// Byte cap enforcement with max-sized payloads.
		let mut byte_logger = MessageLogger::default();
		let payload = "a".repeat(MAX_LOG_CONTENT_BYTES);
		for i in 1..=400_u64 {
			byte_logger.push_entry(
				LoggedMessageEntry {
					message_id: Id(i),
					channel_id: Id(20),
					guild_id: None,
					author_id: Id(2),
					author_name: "Alice".into(),
					timestamp: i as i64,
					kind: LoggedMessageKind::Deleted,
					content: payload.clone(),
					ghost_ping: false,
				},
				false,
			);
		}
		assert!(byte_logger.entry_bytes() <= MAX_LOG_BYTES);
		assert!(byte_logger.entries().len() < 400);
	}

	#[test]
	fn delete_bulk_deduplicates_repeated_message_ids() {
		let mut state = ready_state();
		state.set_message_logger_enabled(true);
		let me = user(1, "Me");
		let eve = user(4, "Eve");
		let mut ping = sample_message(300, 20, eve, "hey <@1>!");
		ping.mentions.push(me);
		apply_event(&mut state, Event::Message(ping));
		apply_event(
			&mut state,
			Event::DeleteBulk {
				channel: Id(20),
				ids: vec![Id(300), Id(300), Id(300)],
			},
		);
		assert_eq!(state.message_logger.entries().len(), 1);
		assert_eq!(state.message_logger.unread_ghost_pings(), 1);
		assert_eq!(state.message_logger.take_ghost_notices().len(), 1);
	}

	#[test]
	fn forwarded_message_outer_patch_does_not_log_edit_or_ghost_ping() {
		let mut state = ready_state();
		state.set_message_logger_enabled(true);
		let me = user(1, "Me");
		let eve = user(4, "Eve");
		let mut forwarded = sample_message(400, 20, eve, "Forwarded <@1>");
		forwarded.forwarded = true;
		forwarded.mentions.push(me);
		apply_event(&mut state, Event::Message(forwarded));
		apply_event(
			&mut state,
			Event::Patch(content_patch(20, 400, "", None, Patch::Value(vec![]))),
		);
		assert!(
			state.message_edits(Id(400)).is_empty(),
			"outer patch on forwarded message must not record an edit revision"
		);
		assert!(
			state.message_logger.entries().is_empty(),
			"outer patch on forwarded message must not emit a message log entry"
		);
		assert!(
			!state.message_logger.is_ghost_ping(Id(400)),
			"outer patch on forwarded message must not flag a ghost ping"
		);
	}

	#[test]
	fn rejected_oversized_patch_does_not_record_edit_or_ghost_ping() {
		let me = user(1, "Me");
		let eve = user(4, "Eve");

		// 1. Oversized content patch (> 64 KiB) rejected by timeline.patch must not log.
		{
			let mut state = ready_state();
			state.set_message_logger_enabled(true);
			let mut ping = sample_message(500, 20, eve.clone(), "hey <@1>!");
			ping.mentions.push(me.clone());
			apply_event(&mut state, Event::Message(ping));
			let oversized = "x".repeat(64 * 1024 + 1);
			apply_event(
				&mut state,
				Event::Patch(content_patch(
					20,
					500,
					&oversized,
					Some(5_000_000_000),
					Patch::Value(vec![]),
				)),
			);
			assert_eq!(state.status, "Message patch exceeds capacity");
			assert!(state.message_edits(Id(500)).is_empty());
			assert!(state.message_logger.entries().is_empty());
			assert!(!state.message_logger.is_ghost_ping(Id(500)));
			assert_eq!(state.message_logger.unread_ghost_pings(), 0);
			assert!(state.message_logger.take_ghost_notices().is_empty());
		}

		// 2. Small content patch that passes field checks yet fails timeline.patch reconciliation
		//    must also never record an edit or ghost ping.
		{
			let mut state = ready_state();
			state.set_message_logger_enabled(true);
			let mut ping = sample_message(501, 20, eve, "hey <@1>!");
			ping.mentions.push(me);
			apply_event(&mut state, Event::Message(ping));
			state.timeline.begin_page(false);
			for id in 1000..(1000 + session_cache::MAX_MUTATIONS as u64) {
				state.timeline.delete(Id(id)).unwrap();
			}
			apply_event(
				&mut state,
				Event::Patch(content_patch(
					20,
					501,
					"never mind",
					Some(6_000_000_000),
					Patch::Value(vec![]),
				)),
			);
			assert_eq!(
				state.status,
				"Reconciliation capacity exceeded; reload required"
			);
			assert!(state.message_edits(Id(501)).is_empty());
			assert!(state.message_logger.entries().is_empty());
			assert!(!state.message_logger.is_ghost_ping(Id(501)));
			assert_eq!(state.message_logger.unread_ghost_pings(), 0);
			assert!(state.message_logger.take_ghost_notices().is_empty());
		}
	}
}
