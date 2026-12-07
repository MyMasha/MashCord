//! Explicitly bounded RAM timeline. Patches live for a page; tombstones live for this window.
use model::{Id, Message, MessagePatch, Patch};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_MESSAGES: usize = 500;
pub const MAX_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_MUTATIONS: usize = 1024;

fn keep_author_membership(message: &mut Message, roles: &[Id], nick: Option<&str>) {
	if message.author_roles.is_empty() && !roles.is_empty() {
		message.author_roles = roles.to_vec();
	}
	if message.author_nick.is_none()
		&& let Some(nick) = nick.filter(|n| !n.is_empty())
	{
		message.author_nick = Some(nick.to_owned());
	}
}

fn message_changed(previous: &Message, next: &Message) -> bool {
	previous.poll != next.poll
		|| previous.content != next.content
		|| previous.mentions != next.mentions
		|| previous.reactions != next.reactions
		|| previous.edited != next.edited
		|| previous.unsupported != next.unsupported
		|| previous.kind != next.kind
		|| previous.reply_deleted != next.reply_deleted
		|| previous.sticker_items != next.sticker_items
		|| previous.extra_content != next.extra_content
		|| previous.embeds != next.embeds
		|| previous.attachments != next.attachments
		|| previous.embeds_suppressed != next.embeds_suppressed
		|| previous.author_roles != next.author_roles
		|| previous.author_nick != next.author_nick
}

#[derive(Default)]
pub struct Timeline {
	// None preserves only the position of a message deleted while it was loaded.
	messages: BTreeMap<Id, Option<Message>>,
	payload_count: usize,
	bytes: usize,
	changed: BTreeSet<Id>,
	reactions_changed: BTreeSet<Id>,
	patches: BTreeMap<Id, MessagePatch>,
	patch_bytes: usize,
	deleted: BTreeSet<Id>,
	loading: bool,
	retain_older: bool,
	older_evicted: bool,
	replace: bool,
	preserve_deleted_messages: bool,
}
impl Timeline {
	pub fn iter(&self) -> impl DoubleEndedIterator<Item = &Message> {
		let check_deleted = self.preserve_deleted_messages && !self.deleted.is_empty();
		self.messages.iter().filter_map(move |(id, message)| {
			let message = message.as_ref()?;
			(!check_deleted || !self.deleted.contains(id)).then_some(message)
		})
	}
	pub fn get(&self, id: Id) -> Option<&Message> {
		self.get_display(id).filter(|_| !self.is_deleted(id))
	}
	/// Includes deleted payloads for display only; never service actions or persistence.
	pub fn display_iter(&self) -> impl DoubleEndedIterator<Item = &Message> {
		self.messages.values().filter_map(Option::as_ref)
	}
	pub fn get_display(&self, id: Id) -> Option<&Message> {
		self.messages.get(&id).and_then(Option::as_ref)
	}
	pub fn apply_author_membership(&mut self, user: Id, roles: &[Id], nick: Option<&str>) -> bool {
		if user.0 == 0 {
			return false;
		}
		let roles = (!roles.is_empty()
			&& roles.len() <= model::permissions::MAX_MEMBER_ROLES
			&& roles
				.iter()
				.enumerate()
				.all(|(index, role)| role.0 != 0 && !roles[..index].contains(role)))
		.then_some(roles);
		let nick = nick
			.filter(|n| !n.is_empty())
			.map(|n| n.char_indices().nth(128).map_or(n, |(end, _)| &n[..end]));
		if roles.is_none() && nick.is_none() {
			return false;
		}
		let mut any = false;
		for message in self.messages.values_mut().flatten() {
			if message.author.id != user || message.author.webhook {
				continue;
			}
			let next_roles = roles
				.filter(|roles| message.author_roles.as_slice() != *roles)
				.map(<[Id]>::to_vec);
			let next_nick = nick
				.filter(|n| message.author_nick.as_deref() != Some(*n))
				.map(str::to_owned);
			if next_roles.is_none() && next_nick.is_none() {
				continue;
			}
			let before = message.bytes();
			let removed_roles = if next_roles.is_some() {
				message
					.author_roles
					.capacity()
					.saturating_mul(size_of::<Id>())
			} else {
				0
			};
			let added_roles = next_roles
				.as_ref()
				.map_or(0, |r| r.capacity().saturating_mul(size_of::<Id>()));
			let removed_nick = if next_nick.is_some() {
				message.author_nick.as_ref().map_or(0, String::capacity)
			} else {
				0
			};
			let added_nick = next_nick.as_ref().map_or(0, String::capacity);
			if before
				.saturating_sub(removed_roles)
				.saturating_sub(removed_nick)
				.saturating_add(added_roles)
				.saturating_add(added_nick)
				> MAX_BYTES
			{
				continue;
			}
			if let Some(roles) = next_roles {
				message.author_roles = roles;
			}
			if let Some(nick) = next_nick {
				message.author_nick = Some(nick);
			}
			message.revision = message.revision.wrapping_add(1);
			self.bytes = self
				.bytes
				.saturating_sub(before)
				.saturating_add(message.bytes());
			any = true;
		}
		if any {
			self.evict_to_budget(false);
		}
		any
	}
	pub fn set_preserve_deleted_messages(&mut self, enabled: bool) {
		if self.preserve_deleted_messages == enabled {
			return;
		}
		self.preserve_deleted_messages = enabled;
		if !enabled {
			for id in &self.deleted {
				if let Some(old) = self.messages.get_mut(id).and_then(Option::take) {
					self.bytes = self.bytes.saturating_sub(old.bytes());
					self.payload_count = self.payload_count.saturating_sub(1);
				}
			}
		}
	}
	pub fn drop_live_history(&mut self) {
		self.cancel_page();
		self.messages.retain(|id, message| {
			let keep = self.preserve_deleted_messages && self.deleted.contains(id);
			if !keep && let Some(message) = message {
				self.bytes = self.bytes.saturating_sub(message.bytes());
				self.payload_count = self.payload_count.saturating_sub(1);
			}
			keep
		});
	}
	pub fn is_deleted(&self, id: Id) -> bool {
		self.deleted.contains(&id)
	}
	/// Drop a retained deleted payload while keeping the tombstone.
	/// History cannot restore the body. A second call is a no-op.
	pub fn discard_preserved(&mut self, id: Id) -> bool {
		if !self.deleted.contains(&id) {
			return false;
		}
		let Some(old) = self.messages.get_mut(&id).and_then(Option::take) else {
			return false;
		};
		self.bytes = self.bytes.saturating_sub(old.bytes());
		self.payload_count = self.payload_count.saturating_sub(1);
		true
	}
	pub fn len(&self) -> usize {
		if !self.preserve_deleted_messages || self.deleted.is_empty() {
			self.payload_count
		} else {
			self.iter().count()
		}
	}
	pub fn is_empty(&self) -> bool {
		if !self.preserve_deleted_messages || self.deleted.is_empty() {
			self.payload_count == 0
		} else {
			self.iter().next().is_none()
		}
	}
	/// Reading positions, including ID-only placeholders for previously loaded messages.
	pub fn row_ids(&self) -> impl DoubleEndedIterator<Item = Id> {
		self.messages.keys().copied()
	}
	/// Capacity eviction removed rows that an exhausted history page had covered.
	pub fn older_evicted(&self) -> bool {
		self.older_evicted
	}
	/// A short history page establishes the start again; subsequent eviction invalidates it.
	pub fn mark_start_loaded(&mut self) {
		self.older_evicted = false;
	}
	pub fn row_count(&self) -> usize {
		self.messages.len()
	}
	/// Live and deleted payloads; empty row storage is also charged during eviction.
	pub fn bytes(&self) -> usize {
		self.bytes
	}
	fn row_bytes(&self) -> usize {
		self.bytes
			.saturating_sub(self.payload_count.saturating_mul(size_of::<Message>()))
			.saturating_add(
				self.row_count()
					.saturating_mul(size_of::<Option<Message>>()),
			)
	}
	/// Conservative retained allocation estimate, including reconciliation state and
	/// B-tree node slack. This is a budget charge, not an allocator/RSS measurement.
	pub fn retained_bytes(&self) -> usize {
		size_of::<Self>()
			.saturating_add(
				self.bytes
					.saturating_sub(self.payload_count.saturating_mul(size_of::<Message>())),
			)
			.saturating_add(tree_bytes::<(Id, Option<Message>)>(self.messages.len()))
			.saturating_add(tree_bytes::<Id>(self.changed.len()))
			.saturating_add(tree_bytes::<Id>(self.reactions_changed.len()))
			.saturating_add(tree_bytes::<Id>(self.deleted.len()))
			.saturating_add(tree_bytes::<(Id, MessagePatch)>(self.patches.len()))
			.saturating_add(
				self.patch_bytes
					.saturating_sub(self.patches.len().saturating_mul(size_of::<MessagePatch>())),
			)
	}
	fn clear_reconciliation(&mut self) {
		self.changed.clear();
		self.reactions_changed.clear();
		self.patches.clear();
		self.patch_bytes = 0;
	}
	fn evict_to_budget(&mut self, older: bool) {
		while self.row_count() > MAX_MESSAGES || self.row_bytes() > MAX_BYTES {
			let item = if older || self.retain_older {
				self.messages.pop_last()
			} else {
				self.older_evicted = true;
				self.messages.pop_first()
			};
			let Some((_, slot)) = item else {
				break;
			};
			if let Some(old) = slot {
				self.bytes = self.bytes.saturating_sub(old.bytes());
				self.payload_count = self.payload_count.saturating_sub(1);
			}
		}
	}
	pub fn begin_page(&mut self, older: bool) {
		// Set eviction direction before live events can race the history response.
		self.retain_older = older;
		self.replace = !older;
		self.loading = true;
		self.clear_reconciliation();
	}
	pub fn begin_append(&mut self) {
		self.retain_older = false;
		self.replace = false;
		self.loading = true;
		self.clear_reconciliation();
	}
	pub fn cancel_page(&mut self) {
		// Failure stops reconciliation, but preserves the window the user is reading.
		// Starting a recent-page request restores newest-first retention.
		self.loading = false;
		self.clear_reconciliation();
	}
	fn remember(&mut self, id: Id) -> Result<(), &'static str> {
		if self.loading {
			if self.changed.len() >= MAX_MUTATIONS && !self.changed.contains(&id) {
				return Err("Reconciliation capacity exceeded; reload required");
			}
			self.changed.insert(id);
		}
		Ok(())
	}
	fn remember_reactions(&mut self, id: Id) -> Result<(), &'static str> {
		if self.loading {
			if self.reactions_changed.len() >= MAX_MUTATIONS
				&& !self.reactions_changed.contains(&id)
			{
				return Err("Reconciliation capacity exceeded; reload required");
			}
			self.reactions_changed.insert(id);
		}
		Ok(())
	}
	pub fn insert(
		&mut self,
		message: Message,
		live: bool,
		older: bool,
	) -> Result<(), &'static str> {
		let initial_bytes = message.bytes();
		self.observe_deleted_reference_with_bytes(&message, initial_bytes)?;
		if self.deleted.contains(&message.id) {
			return Ok(());
		}
		let mut message = message;
		let mut bytes_dirty = false;
		message.reply_deleted |= matches!(message.kind, 19 | 23)
			&& message.reply_to.is_some_and(|target| {
				target.0 != 0 && target < message.id && self.is_deleted(target)
			});
		if let Some(patch) = self.patches.get(&message.id) {
			apply_patch(&mut message, patch);
			bytes_dirty = true;
		} else if !live && self.changed.contains(&message.id) {
			return Ok(());
		}
		if !live
			&& self.reactions_changed.contains(&message.id)
			&& self
				.patches
				.get(&message.id)
				.is_none_or(|patch| matches!(patch.reactions, Patch::Absent))
			&& let Some(existing) = self.get(message.id)
		{
			message.reactions = existing.reactions.clone();
			bytes_dirty = true;
		}
		if let Some(previous) = self.get(message.id) {
			bytes_dirty = true;
			if let (Some(next), Some(old)) = (&mut message.poll, &previous.poll) {
				next.retain_results(old);
			}
			if previous
				.edited_at
				.is_some_and(|old| message.edited_at.is_none_or(|new| new < old))
			{
				return Ok(());
			}
			keep_author_membership(
				&mut message,
				&previous.author_roles,
				previous.author_nick.as_deref(),
			);
			message.revision = previous
				.revision
				.wrapping_add(u64::from(message_changed(previous, &message)));
		}
		let final_bytes = if bytes_dirty {
			let bytes = message.bytes();
			if !Self::valid_message_with_bytes(&message, bytes) {
				return Err("Message exceeds safe capacity");
			}
			bytes
		} else {
			initial_bytes
		};
		if live {
			self.remember(message.id)?;
			self.reactions_changed.remove(&message.id);
			// Once hydrated by a live message, `changed` protects it from the in-flight history page.
			if let Some(old) = self.patches.remove(&message.id) {
				self.patch_bytes = self.patch_bytes.saturating_sub(patch_bytes(&old));
			}
		}
		self.bytes = self.bytes.saturating_add(final_bytes);
		match self.messages.insert(message.id, Some(message)) {
			Some(Some(old)) => self.bytes = self.bytes.saturating_sub(old.bytes()),
			_ => self.payload_count = self.payload_count.saturating_add(1),
		}
		self.evict_to_budget(older);
		Ok(())
	}
	/// Shared admission check for an atomic history page and a single message.
	pub fn valid_message(message: &Message) -> bool {
		Self::valid_message_with_bytes(message, message.bytes())
	}
	fn valid_message_with_bytes(message: &Message, bytes: usize) -> bool {
		bytes <= MAX_BYTES
			&& message.poll.as_ref().is_none_or(|poll| poll.valid())
			&& (!message.reply_deleted
				|| (matches!(message.kind, 19 | 23)
					&& message
						.reply_to
						.is_some_and(|target| target.0 != 0 && target < message.id)))
			&& message.content.len() <= 64 * 1024
			&& model::valid_mentions(&message.mentions)
			&& model::valid_mention_roles(&message.mention_roles)
			&& message.author_roles.capacity() <= model::permissions::MAX_MEMBER_ROLES
			&& message.author_roles.iter().all(|role| role.0 != 0)
			&& message
				.author_nick
				.as_ref()
				.is_none_or(|nick| nick.len() <= 512)
			&& message.application_id.is_none_or(|id| id.0 != 0)
			&& model::valid_stickers(&message.sticker_items, model::MAX_MESSAGE_STICKERS)
			&& model::valid_components(&message.components)
			&& model::valid_embeds(&message.embeds)
			&& model::valid_attachments(&message.attachments)
			&& message
				.reactions
				.as_ref()
				.is_none_or(|r| model::valid_reactions(r))
	}
	/// Preserve explicit deletion knowledge even when a correlated response must
	/// not replace the source's newer loaded body.
	pub fn observe_deleted_reference(&mut self, message: &Message) -> Result<(), &'static str> {
		self.observe_deleted_reference_with_bytes(message, message.bytes())
	}
	fn observe_deleted_reference_with_bytes(
		&mut self,
		message: &Message,
		bytes: usize,
	) -> Result<(), &'static str> {
		if !Self::valid_message_with_bytes(message, bytes) {
			return Err("Message exceeds safe capacity");
		}
		if message.reply_deleted
			&& let Some(target) = message.reply_to
		{
			self.delete(target)?;
			if let Some(source) = self.messages.get_mut(&message.id).and_then(Option::as_mut)
				&& source.channel == message.channel
				&& source.reply_to == Some(target)
				&& matches!(source.kind, 19 | 23)
				&& !source.reply_deleted
			{
				source.reply_deleted = true;
				source.revision = source.revision.wrapping_add(1);
			}
		}
		Ok(())
	}
	pub fn seed_cache(&mut self, items: Vec<Message>) -> Result<(), &'static str> {
		for item in items {
			self.insert(item, false, false)?;
		}
		Ok(())
	}
	fn apply_deleted_reference_unchecked(&mut self, source_id: Id, channel: Id, target: Id) {
		self.deleted.insert(target);
		if !self.preserve_deleted_messages {
			self.discard_preserved(target);
		}
		if let Some(old) = self.patches.remove(&target) {
			self.patch_bytes = self.patch_bytes.saturating_sub(patch_bytes(&old));
		}
		if let Some(source) = self.messages.get_mut(&source_id).and_then(Option::as_mut)
			&& source.channel == channel
			&& source.reply_to == Some(target)
			&& matches!(source.kind, 19 | 23)
			&& !source.reply_deleted
		{
			source.reply_deleted = true;
			source.revision = source.revision.wrapping_add(1);
		}
	}
	pub fn finish_page(&mut self, items: Vec<Message>, older: bool) -> Result<(), &'static str> {
		struct PageStep {
			source_id: Id,
			channel: Id,
			deleted_target: Option<Id>,
			message: Option<Message>,
		}

		// Stage and validate the entire page on the owned items before mutating the timeline.
		let mut new_deleted = BTreeSet::new();
		let mut new_changed = BTreeSet::new();
		let mut preserve = BTreeSet::new();
		let mut steps: Vec<PageStep> = Vec::with_capacity(items.len());
		let mut staged: BTreeMap<Id, usize> = BTreeMap::new();
		for mut item in items {
			// Inherit only requested rows, before replacement or eviction removes their metadata.
			if let Some(previous) = self.get_display(item.id) {
				keep_author_membership(
					&mut item,
					&previous.author_roles,
					previous.author_nick.as_deref(),
				);
			}
			if !Self::valid_message(&item) {
				return Err("Message exceeds safe capacity");
			}
			let mut deleted_target = None;
			if item.reply_deleted
				&& let Some(target) = item.reply_to
			{
				if !self.deleted.contains(&target) && !new_deleted.contains(&target) {
					if self.deleted.len().saturating_add(new_deleted.len()) >= MAX_MUTATIONS {
						return Err("Deletion reconciliation capacity exceeded; reload required");
					}
					new_deleted.insert(target);
				}
				if self.loading && !self.changed.contains(&target) && !new_changed.contains(&target)
				{
					if self.changed.len().saturating_add(new_changed.len()) >= MAX_MUTATIONS {
						return Err("Reconciliation capacity exceeded; reload required");
					}
					new_changed.insert(target);
				}
				deleted_target = Some(target);
			}
			if self.deleted.contains(&item.id) || new_deleted.contains(&item.id) {
				if let Some(target) = deleted_target {
					steps.push(PageStep {
						source_id: item.id,
						channel: item.channel,
						deleted_target: Some(target),
						message: None,
					});
				}
				continue;
			}
			item.reply_deleted |= matches!(item.kind, 19 | 23)
				&& item.reply_to.is_some_and(|target| {
					target.0 != 0
						&& target < item.id
						&& (self.deleted.contains(&target) || new_deleted.contains(&target))
				});
			let mut bytes_dirty = false;
			if let Some(patch) = self.patches.get(&item.id) {
				apply_patch(&mut item, patch);
				bytes_dirty = true;
			} else if self.changed.contains(&item.id) {
				if let Some(target) = deleted_target {
					steps.push(PageStep {
						source_id: item.id,
						channel: item.channel,
						deleted_target: Some(target),
						message: None,
					});
				}
				continue;
			}
			if self.reactions_changed.contains(&item.id)
				&& self
					.patches
					.get(&item.id)
					.is_none_or(|patch| matches!(patch.reactions, Patch::Absent))
				&& let Some(existing) = self.get(item.id)
			{
				item.reactions = existing.reactions.clone();
				bytes_dirty = true;
			}
			let mut skip_stale = false;
			let mut from_existing = false;
			let previous = staged
				.get(&item.id)
				.and_then(|&index| steps.get(index))
				.and_then(|step| step.message.as_ref())
				.or_else(|| {
					let existing = (!self.replace
						|| self.changed.contains(&item.id)
						|| self.reactions_changed.contains(&item.id))
					.then(|| self.get(item.id))
					.flatten();
					from_existing = existing.is_some();
					existing
				});
			if let Some(previous) = previous {
				bytes_dirty = true;
				if let (Some(next), Some(old)) = (&mut item.poll, &previous.poll) {
					next.retain_results(old);
				}
				if previous
					.edited_at
					.is_some_and(|old| item.edited_at.is_none_or(|new| new < old))
				{
					skip_stale = true;
				} else {
					keep_author_membership(
						&mut item,
						&previous.author_roles,
						previous.author_nick.as_deref(),
					);
					item.revision = previous
						.revision
						.wrapping_add(u64::from(message_changed(previous, &item)));
				}
			}
			if skip_stale {
				if self.replace && from_existing {
					preserve.insert(item.id);
				}
				if let Some(target) = deleted_target {
					steps.push(PageStep {
						source_id: item.id,
						channel: item.channel,
						deleted_target: Some(target),
						message: None,
					});
				}
				continue;
			}
			if bytes_dirty && !Self::valid_message(&item) {
				return Err("Message exceeds safe capacity");
			}
			let id = item.id;
			let channel = item.channel;
			let index = steps.len();
			steps.push(PageStep {
				source_id: id,
				channel,
				deleted_target,
				message: Some(item),
			});
			staged.insert(id, index);
		}
		// Commit phase: every item and capacity bound has been validated.
		self.retain_older = older;
		if self.replace {
			self.messages.retain(|id, message| {
				let keep = self.changed.contains(id)
					|| preserve.contains(id)
					|| (self.preserve_deleted_messages && self.deleted.contains(id));
				if !keep && let Some(message) = message {
					self.bytes = self.bytes.saturating_sub(message.bytes());
					self.payload_count = self.payload_count.saturating_sub(1);
				}
				keep
			});
		}
		for step in steps {
			if let Some(target) = step.deleted_target {
				self.apply_deleted_reference_unchecked(step.source_id, step.channel, target);
			}
			if let Some(message) = step.message {
				if self.deleted.contains(&message.id) {
					continue;
				}
				let final_bytes = message.bytes();
				self.bytes = self.bytes.saturating_add(final_bytes);
				match self.messages.insert(message.id, Some(message)) {
					Some(Some(old)) => self.bytes = self.bytes.saturating_sub(old.bytes()),
					_ => self.payload_count = self.payload_count.saturating_add(1),
				}
				self.evict_to_budget(older);
			}
		}
		self.loading = false;
		self.clear_reconciliation();
		Ok(())
	}
	pub fn patch(&mut self, patch: MessagePatch) -> Result<(), &'static str> {
		if self.deleted.contains(&patch.id) {
			return Ok(());
		}
		if matches!(&patch.poll, Patch::Value(Some(poll)) if !poll.valid())
			|| matches!(&patch.content, Patch::Value(s) if s.len() > 64 * 1024)
			|| matches!(&patch.reactions, Patch::Value(r) if !model::valid_reactions(r))
			|| matches!(&patch.mentions, Patch::Value(users) if !model::valid_mentions(users))
			|| matches!(&patch.application_id, Patch::Value(id) if id.0 == 0)
			|| matches!(&patch.sticker_items, Patch::Value(s) if !model::valid_stickers(s,model::MAX_MESSAGE_STICKERS))
			|| matches!(&patch.components, Patch::Value(c) if !model::valid_components(c))
			|| matches!(&patch.embeds, Patch::Value(embeds) if !model::valid_embeds(embeds))
			|| matches!(&patch.attachments, Patch::Value(attachments) if !model::valid_attachments(attachments))
		{
			return Err("Message patch exceeds capacity");
		}
		if let Some(Some(existing)) = self.messages.get(&patch.id) {
			let old_bytes = existing.bytes();
			let mut updated = existing.clone();
			apply_patch(&mut updated, &patch);
			let new_bytes = updated.bytes();
			if !Self::valid_message_with_bytes(&updated, new_bytes) {
				return Err("Message exceeds safe capacity");
			}
			self.remember(patch.id)?;
			self.reactions_changed.remove(&patch.id);
			// Once hydrated, changed protects this record from the in-flight history page.
			if let Some(old) = self.patches.remove(&patch.id) {
				self.patch_bytes = self.patch_bytes.saturating_sub(patch_bytes(&old));
			}
			self.messages.insert(patch.id, Some(updated));
			self.bytes = self
				.bytes
				.saturating_sub(old_bytes)
				.saturating_add(new_bytes);
			self.evict_to_budget(false);
		} else if self.loading {
			let (merged, replaced) = if let Some(previous) = self.patches.get(&patch.id) {
				if matches!(
					(&previous.edited, &patch.edited),
					(Patch::Value(old), Patch::Value(new)) if new < old
				) {
					return Ok(());
				}
				let replaced = patch_bytes(previous);
				let mut merged = previous.clone();
				let mut next_poll = patch.poll;
				if let (Patch::Value(Some(previous_poll)), Patch::Value(Some(next))) =
					(&merged.poll, &mut next_poll)
				{
					next.retain_results(previous_poll);
				}
				merge_patch(&mut merged.poll, next_poll);
				merge_patch(&mut merged.flags, patch.flags);
				merge_patch(&mut merged.sticker_items, patch.sticker_items);
				merge_patch(&mut merged.components, patch.components);
				merge_patch(&mut merged.application_id, patch.application_id);
				merge_patch(&mut merged.content, patch.content);
				merge_patch(&mut merged.reactions, patch.reactions);
				merge_patch(&mut merged.mentions, patch.mentions);
				merge_patch(&mut merged.edited, patch.edited);
				merge_patch(&mut merged.embeds, patch.embeds);
				merge_patch(&mut merged.attachments, patch.attachments);
				merge_patch(&mut merged.embeds_suppressed, patch.embeds_suppressed);
				merged.extra_content.merge(&patch.extra_content);
				(merged, replaced)
			} else {
				(patch, 0)
			};
			let merged_bytes = patch_bytes(&merged);
			let Some(next_bytes) = self
				.patch_bytes
				.saturating_sub(replaced)
				.checked_add(merged_bytes)
				.filter(|bytes| *bytes <= 1024 * 1024)
			else {
				return Err("Pending patch byte budget exceeded; reload required");
			};
			self.remember(merged.id)?;
			if !matches!(merged.reactions, Patch::Absent) {
				self.reactions_changed.remove(&merged.id);
			}
			self.patch_bytes = next_bytes;
			self.patches.insert(merged.id, merged);
		}
		Ok(())
	}
	pub fn delete(&mut self, id: Id) -> Result<(), &'static str> {
		if self.deleted.len() >= MAX_MUTATIONS && !self.deleted.contains(&id) {
			return Err("Deletion reconciliation capacity exceeded; reload required");
		}
		self.remember(id)?;
		self.reactions_changed.remove(&id);
		self.deleted.insert(id);
		if !self.preserve_deleted_messages {
			self.discard_preserved(id);
		}
		if let Some(old) = self.patches.remove(&id) {
			self.patch_bytes = self.patch_bytes.saturating_sub(patch_bytes(&old));
		}
		Ok(())
	}
	pub fn clear(&mut self) {
		*self = Self::default();
	}
	/// Change the reading range within the same channel without forgetting known
	/// deletions. Use `clear` when changing channel/session ownership instead.
	pub fn clear_window_preserving_deletions(&mut self) {
		let deleted = std::mem::take(&mut self.deleted);
		*self = Self {
			deleted,
			preserve_deleted_messages: self.preserve_deleted_messages,
			..Self::default()
		};
	}
	pub fn set_reactions(
		&mut self,
		id: Id,
		reactions: Option<Vec<model::Reaction>>,
	) -> Result<(), &'static str> {
		if reactions
			.as_ref()
			.is_some_and(|r| !model::valid_reactions(r))
		{
			return Err("Reaction data exceeds safe capacity");
		}
		if self.is_deleted(id) {
			return Ok(());
		}
		let retained = self.row_bytes();
		let Some(existing) = self.messages.get(&id).and_then(Option::as_ref) else {
			return Ok(());
		};
		let old = existing.bytes();
		let new = reactions.as_ref().map_or(0, vec_reaction_bytes);
		let previous = existing.reactions.as_ref().map_or(0, vec_reaction_bytes);
		if retained.saturating_sub(previous).saturating_add(new) > MAX_BYTES {
			return Err("Reaction data exceeds timeline capacity");
		}
		self.remember_reactions(id)?;
		if let Some(message) = self.messages.get_mut(&id).and_then(Option::as_mut) {
			message.reactions = reactions;
			message.revision = message.revision.wrapping_add(1);
			self.bytes = self
				.bytes
				.saturating_sub(old)
				.saturating_add(message.bytes());
		}
		Ok(())
	}
}
fn merge_patch<T>(target: &mut Patch<T>, next: Patch<T>) {
	if !matches!(next, Patch::Absent) {
		*target = next;
	}
}
fn vec_reaction_bytes(reactions: &Vec<model::Reaction>) -> usize {
	model::reaction_bytes(reactions).saturating_add(
		reactions
			.capacity()
			.saturating_sub(reactions.len())
			.saturating_mul(size_of::<model::Reaction>()),
	)
}
fn tree_bytes<T>(len: usize) -> usize {
	if len == 0 {
		0
	} else {
		// Charge node occupancy slack plus a root, with child/parent pointer space.
		len.saturating_add(11)
			.saturating_mul(3)
			.saturating_mul(size_of::<T>().saturating_add(2 * size_of::<usize>()))
	}
}
fn patch_bytes(patch: &MessagePatch) -> usize {
	let content = match &patch.content {
		Patch::Value(value) => value.capacity(),
		_ => 0,
	};
	size_of::<MessagePatch>()
		+ match &patch.poll {
			Patch::Value(Some(poll)) => poll.bytes(),
			_ => 0,
		} + content
		+ match &patch.sticker_items {
			Patch::Value(s) => model::sticker_bytes(s),
			_ => 0,
		} + match &patch.components {
		Patch::Value(c) => model::component_bytes(c),
		_ => 0,
	} + match &patch.reactions {
		Patch::Value(r) => vec_reaction_bytes(r),
		_ => 0,
	} + match &patch.mentions {
		Patch::Value(users) => model::mention_bytes(users),
		_ => 0,
	} + match &patch.embeds {
		Patch::Value(value) => {
			model::embed_bytes(value)
				+ value.capacity().saturating_sub(value.len()) * size_of::<model::Embed>()
		}
		_ => 0,
	} + match &patch.attachments {
		Patch::Value(value) => {
			model::attachment_bytes(value)
				+ value.capacity().saturating_sub(value.len()) * size_of::<model::Attachment>()
		}
		_ => 0,
	}
}
// Reuse ordinary edit allocations, but do not retain a large field after it shrinks.
// The fourfold / 1 KiB hysteresis avoids reallocating on small or oscillating edits.
fn oversized_capacity(capacity: usize, len: usize, item_size: usize) -> bool {
	capacity.saturating_mul(item_size) > 1024 && capacity > len.saturating_mul(4)
}
fn clone_compact_vec<T: Clone>(target: &mut Vec<T>, source: &Vec<T>) {
	if source.is_empty() {
		*target = Vec::new();
	} else if oversized_capacity(target.capacity(), source.len(), size_of::<T>()) {
		*target = source.clone();
	} else {
		target.clone_from(source);
	}
}
fn apply_vec_patch<T: Clone>(target: &mut Vec<T>, patch: &Patch<Vec<T>>) {
	match patch {
		Patch::Value(values) => clone_compact_vec(target, values),
		Patch::Null => *target = Vec::new(),
		Patch::Absent => {}
	}
}
/// Apply a previously bounded patch (the caller must validate component and payload limits).
pub fn apply_patch(message: &mut Message, patch: &MessagePatch) {
	if matches!(patch.edited,Patch::Value(new) if message.edited_at.is_some_and(|old|new<old)) {
		return;
	}
	apply_vec_patch(&mut message.mentions, &patch.mentions);
	match &patch.reactions {
		Patch::Absent => {}
		Patch::Null => message.reactions = Some(vec![]),
		Patch::Value(r) => message.reactions = Some(r.clone()),
	}
	match patch.flags {
		Patch::Value(flags) => {
			message.flags = flags;
			message.ephemeral = flags & 64 != 0;
		}
		Patch::Null => {
			message.flags = 0;
			message.ephemeral = false;
		}
		Patch::Absent => {}
	}
	// Gateway updates describe the outer message, never edits to its frozen snapshot.
	if message.forwarded {
		message.revision = message.revision.wrapping_add(1);
		return;
	}
	match &patch.poll {
		Patch::Absent => {}
		Patch::Null => message.poll = None,
		Patch::Value(value) => {
			let mut value = value.clone();
			if let (Some(next), Some(previous)) = (&mut value, &message.poll) {
				next.retain_results(previous);
			}
			message.poll = value;
		}
	}
	apply_vec_patch(&mut message.sticker_items, &patch.sticker_items);
	apply_vec_patch(&mut message.components, &patch.components);
	match &patch.application_id {
		Patch::Value(id) => message.application_id = Some(*id),
		Patch::Null => message.application_id = None,
		Patch::Absent => {}
	}
	match &patch.content {
		Patch::Value(s) => {
			if s.is_empty() || oversized_capacity(message.content.capacity(), s.len(), 1) {
				message.content = s.clone();
			} else {
				message.content.clone_from(s);
			}
		}
		Patch::Null => message.content = String::new(),
		Patch::Absent => {}
	}
	match &patch.edited {
		Patch::Value(at) => {
			message.edited = true;
			message.edited_at = Some(*at);
		}
		Patch::Null => {
			message.edited = false;
			message.edited_at = None;
		}
		Patch::Absent => {}
	}
	apply_vec_patch(&mut message.embeds, &patch.embeds);
	apply_vec_patch(&mut message.attachments, &patch.attachments);
	match patch.embeds_suppressed {
		Patch::Value(suppressed) => message.embeds_suppressed = suppressed,
		Patch::Null => message.embeds_suppressed = false,
		Patch::Absent => {}
	}
	patch.extra_content.apply(&mut message.extra_content);
	message.revision = message.revision.wrapping_add(1);
}

#[cfg(test)]
mod tests {
	use super::*;
	fn empty_patch(id: u64) -> MessagePatch {
		MessagePatch {
			poll: model::Patch::Absent,
			id: Id(id),
			channel: Id(1),
			sticker_items: Patch::Absent,
			flags: Patch::Absent,
			components: Patch::Absent,
			application_id: Patch::Absent,
			extra_content: Default::default(),
			reactions: Patch::Absent,
			content: Patch::Absent,
			mentions: Patch::Absent,
			edited: Patch::Absent,
			embeds: Patch::Absent,
			embeds_suppressed: Patch::Absent,
			attachments: Patch::Absent,
		}
	}

	#[test]
	fn shrinking_patches_release_excess_capacity_and_preserve_budget_accounting() {
		{
			let mut timeline = Timeline::default();
			let mut row = message(1);
			row.content = "x".repeat(8192);
			row.mentions = Vec::with_capacity(100);
			row.mentions.push(row.author.clone());
			timeline.insert(row, false, false).unwrap();
			let before = timeline.bytes();
			let mut patch = empty_patch(1);
			patch.content = Patch::Value("short".into());
			patch.mentions = Patch::Value(vec![message(1).author]);
			timeline.begin_page(false);
			timeline.patch(patch).unwrap();
			let row = timeline.get(Id(1)).unwrap();
			assert_eq!(row.content, "short");
			assert_eq!(row.content.capacity(), 5);
			assert_eq!(row.mentions.len(), 1);
			assert_eq!(row.mentions.capacity(), 1);
			assert_eq!(timeline.bytes(), row.bytes());
			assert!(before - timeline.bytes() >= 8192 - 5 + 99 * size_of::<model::User>());
			// The smaller allocation must not weaken protection against an older history page.
			timeline.finish_page(vec![message(1)], false).unwrap();
			assert_eq!(timeline.get(Id(1)).unwrap().content, "short");
		}
		{
			for null in [false, true] {
				let mut row = message(1);
				row.content = "x".repeat(8192);
				row.mentions = Vec::with_capacity(100);
				row.sticker_items = Vec::with_capacity(3);
				row.components = Vec::with_capacity(40);
				row.embeds = Vec::with_capacity(10);
				row.attachments = Vec::with_capacity(10);
				let mut patch = empty_patch(1);
				patch.content = if null {
					Patch::Null
				} else {
					Patch::Value(String::new())
				};
				patch.mentions = if null {
					Patch::Null
				} else {
					Patch::Value(vec![])
				};
				patch.sticker_items = if null {
					Patch::Null
				} else {
					Patch::Value(vec![])
				};
				patch.components = if null {
					Patch::Null
				} else {
					Patch::Value(vec![])
				};
				patch.embeds = if null {
					Patch::Null
				} else {
					Patch::Value(vec![])
				};
				patch.attachments = if null {
					Patch::Null
				} else {
					Patch::Value(vec![])
				};
				apply_patch(&mut row, &patch);
				assert!(row.content.is_empty());
				assert_eq!(row.content.capacity(), 0);
				assert_eq!(row.mentions.capacity(), 0);
				assert_eq!(row.sticker_items.capacity(), 0);
				assert_eq!(row.components.capacity(), 0);
				assert_eq!(row.embeds.capacity(), 0);
				assert_eq!(row.attachments.capacity(), 0);
			}
		}
		{
			let mut row = message(1);
			row.content = "x".repeat(8192);
			let pointer = row.content.as_ptr();
			let mut patch = empty_patch(1);
			apply_patch(&mut row, &patch);
			assert_eq!(row.content.as_ptr(), pointer);
			patch.content = Patch::Value("y".repeat(4096));
			patch.edited = Patch::Value(2);
			apply_patch(&mut row, &patch);
			assert_eq!(row.content.as_ptr(), pointer);
			assert_eq!(row.content.capacity(), 8192);
			patch.content = Patch::Null;
			patch.edited = Patch::Value(1);
			apply_patch(&mut row, &patch);
			assert_eq!(row.content.len(), 4096);
			assert_eq!(row.content.as_ptr(), pointer);
		}
	}

	#[test]
	fn forwarded_snapshot_survives_outer_body_updates() {
		let mut original = message(1);
		original.forwarded = true;
		original.embeds = vec![model::Embed {
			title: Some("Frozen embed".into()),
			..Default::default()
		}];
		let mut timeline = Timeline::default();
		timeline.insert(original.clone(), false, false).unwrap();
		timeline
			.patch(MessagePatch {
				poll: model::Patch::Absent,
				flags: Patch::Absent,
				sticker_items: Patch::Absent,
				components: Patch::Absent,
				application_id: Patch::Absent,
				id: Id(1),
				channel: Id(1),
				content: Patch::Value(String::new()),
				mentions: Patch::Absent,
				reactions: Patch::Value(vec![]),
				edited: Patch::Absent,
				embeds: Patch::Null,
				attachments: Patch::Null,
				embeds_suppressed: Patch::Null,
				extra_content: Default::default(),
			})
			.unwrap();
		let updated = timeline.get(Id(1)).unwrap();
		assert!(updated.forwarded);
		assert_eq!(updated.content, original.content);
		assert_eq!(updated.embeds, original.embeds);
		assert!(updated.revision > original.revision);
	}

	#[test]
	fn explicit_deleted_references_remove_targets_in_both_arrival_orders() {
		{
			for source_first in [false, true] {
				let mut timeline = Timeline::default();
				let mut source = message(100);
				source.reply_to = Some(Id(50));
				source.kind = 19;
				source.reply_deleted = true;
				if !source_first {
					timeline.insert(message(50), false, false).unwrap();
				}
				timeline.insert(source.clone(), false, false).unwrap();
				if source_first {
					timeline.insert(message(50), false, false).unwrap();
				}
				assert!(timeline.is_deleted(Id(50)));
				assert!(timeline.get(Id(50)).is_none());
				assert!(timeline.get(Id(100)).unwrap().reply_deleted);
				source.reply_deleted = false; // Older/partial service knowledge cannot undo deletion.
				timeline.insert(source, false, false).unwrap();
				assert!(timeline.get(Id(100)).unwrap().reply_deleted);
				timeline.clear_window_preserving_deletions();
				timeline.insert(message(50), false, false).unwrap();
				assert!(timeline.get(Id(50)).is_none());
			}
			let mut timeline = Timeline::default();
			let mut source = message(100);
			source.reply_to = Some(Id(50));
			timeline.insert(source.clone(), false, false).unwrap();
			let revision = timeline.get(Id(100)).unwrap().revision;
			source.kind = 19;
			source.reply_deleted = true;
			timeline.insert(source, false, false).unwrap();
			assert_eq!(timeline.get(Id(100)).unwrap().revision, revision + 1);
			for target in [None, Some(Id(0)), Some(Id(100)), Some(Id(101))] {
				let mut invalid = message(100);
				invalid.kind = 19;
				invalid.reply_deleted = true;
				invalid.reply_to = target;
				assert!(Timeline::default().insert(invalid, false, false).is_err());
			}
		}
		{
			let mut timeline = Timeline::default();
			timeline.delete(Id(50)).unwrap();
			for (id, kind, target, expected) in [
				(100, 0, 50, false),
				(101, 19, 50, true),
				(102, 23, 50, true),
				(40, 19, 50, false),
			] {
				let mut source = message(id);
				source.kind = kind;
				source.reply_to = Some(Id(target));
				timeline.insert(source, false, false).unwrap();
				let loaded = timeline.get(Id(id)).unwrap();
				assert_eq!(loaded.kind, kind);
				assert_eq!(loaded.reply_deleted, expected);
				assert!(Timeline::valid_message(loaded));
			}
			let mut source = message(200);
			source.kind = 23;
			source.reply_to = Some(Id(60));
			timeline.insert(source.clone(), false, false).unwrap();
			source.reply_deleted = true;
			timeline.observe_deleted_reference(&source).unwrap();
			assert_eq!(timeline.get(Id(200)).unwrap().kind, 23);
			assert!(timeline.get(Id(200)).unwrap().reply_deleted);
			assert!(timeline.is_deleted(Id(60)));
		}
	}
	#[test]
	fn same_channel_range_reset_keeps_only_bounded_deletion_guards() {
		let mut timeline = Timeline::default();
		timeline.insert(message(100), false, false).unwrap();
		timeline.begin_page(false);
		for id in 1..=MAX_MUTATIONS as u64 {
			timeline.delete(Id(id)).unwrap();
		}
		let retained = timeline.retained_bytes();
		timeline.clear_window_preserving_deletions();
		assert_eq!(timeline.row_count(), 0);
		assert_eq!(timeline.bytes(), 0);
		assert!(timeline.retained_bytes() < retained);
		assert!(timeline.is_deleted(Id(100)));
		assert!(!timeline.is_deleted(Id(2000)));
		timeline.begin_page(true);
		timeline.finish_page(vec![message(100)], true).unwrap();
		assert_eq!(timeline.row_count(), 0);
		assert!(timeline.delete(Id(2000)).is_err()); // Reset does not defeat guard cap.
		timeline.clear();
		assert!(!timeline.is_deleted(Id(100)));
		timeline.insert(message(100), false, false).unwrap();
		assert_eq!(timeline.row_count(), 1);
	}
	#[test]
	fn retained_estimate_charges_rows_mutation_guards_and_pending_patch_capacity() {
		let mut timeline = Timeline::default();
		let empty = timeline.retained_bytes();
		timeline.insert(message(1), false, false).unwrap();
		assert!(timeline.retained_bytes() > empty + timeline.bytes());
		timeline.begin_page(false);
		timeline.delete(Id(2)).unwrap(); // A guard without a loaded row.
		let guarded = timeline.retained_bytes();
		assert_eq!(timeline.row_count(), 1);
		let mut content = String::with_capacity(8192);
		content.push_str("Pending patch");
		timeline
			.patch(MessagePatch {
				poll: model::Patch::Absent,
				flags: Patch::Absent,
				sticker_items: Patch::Absent,
				components: Patch::Absent,
				application_id: Patch::Absent,
				id: Id(3),
				channel: Id(1),
				content: Patch::Value(content),
				extra_content: Default::default(),
				reactions: Patch::Absent,
				mentions: Patch::Absent,
				edited: Patch::Absent,
				embeds: Patch::Absent,
				attachments: Patch::Absent,
				embeds_suppressed: Patch::Absent,
			})
			.unwrap();
		assert!(timeline.retained_bytes() >= guarded + 8192);
		let pending = timeline.retained_bytes();
		timeline.cancel_page();
		assert!(timeline.retained_bytes() < pending);
		assert!(timeline.retained_bytes() > empty);
		assert!(timeline.deleted.contains(&Id(2)));
		timeline.clear();
		assert_eq!(timeline.retained_bytes(), empty);
	}
	#[test]
	fn deleted_rows_keep_payloads_reject_late_content_and_hide_from_get() {
		{
			let mut timeline = Timeline::default();
			timeline.set_preserve_deleted_messages(true);
			let mut loaded = message(10);
			loaded.content = "x".repeat(64 * 1024);
			loaded.author.name = "Synthetic author".repeat(20);
			loaded.mentions = vec![loaded.author.clone()];
			loaded.embeds = vec![model::Embed {
				title: Some("Synthetic embed".into()),
				..Default::default()
			}];
			loaded.attachments = vec![model::Attachment {
				duration_ms: None,
				waveform: Vec::new(),
				id: Id(20),
				filename: "SPOILER_synthetic.png".into(),
				description: Some("Synthetic attachment".into()),
				content_type: Some("image/png".into()),
				size: 100,
				spoiler: true,
				media: model::EmbedMedia {
					url: Some("https://cdn.discordapp.com/attachments/1/20/synthetic.png".into()),
					..Default::default()
				},
			}];
			timeline.insert(loaded, false, false).unwrap();
			let positions = timeline.row_ids().collect::<Vec<_>>();
			let retained_bytes = timeline.bytes();
			assert!(retained_bytes > 64 * 1024);
			timeline.begin_page(false);
			timeline.delete(Id(10)).unwrap();
			timeline.delete(Id(10)).unwrap();
			timeline.delete(Id(5)).unwrap(); // Never loaded: guard only, no fabricated row.
			assert_eq!(timeline.row_ids().collect::<Vec<_>>(), positions);
			assert_eq!(timeline.row_count(), 1);
			assert!(timeline.messages[&Id(10)].is_some());
			assert!(timeline.get_display(Id(10)).is_some());
			assert!(timeline.get(Id(10)).is_none());
			assert_eq!(timeline.len(), 0);
			assert!(timeline.is_empty());
			assert_eq!(timeline.iter().count(), 0);
			assert_eq!(timeline.display_iter().count(), 1);
			assert_eq!(timeline.bytes(), retained_bytes);
			timeline
				.patch(MessagePatch {
					poll: model::Patch::Absent,
					flags: Patch::Absent,
					sticker_items: Patch::Absent,
					components: Patch::Absent,
					application_id: Patch::Absent,
					id: Id(10),
					channel: Id(1),
					content: Patch::Value("late body".into()),
					extra_content: Default::default(),
					reactions: Patch::Absent,
					mentions: Patch::Absent,
					edited: Patch::Absent,
					embeds: Patch::Absent,
					attachments: Patch::Absent,
					embeds_suppressed: Patch::Absent,
				})
				.unwrap();
			timeline
				.finish_page(vec![message(5), message(10)], false)
				.unwrap();
			timeline.insert(message(10), true, false).unwrap();
			timeline.insert(message(10), false, false).unwrap();
			timeline.set_reactions(Id(10), Some(Vec::new())).unwrap();
			assert_eq!(timeline.row_ids().collect::<Vec<_>>(), positions);
			assert_eq!(timeline.bytes(), retained_bytes);
			assert!(timeline.patches.is_empty());
			timeline.begin_page(true);
			timeline.finish_page(vec![message(4)], true).unwrap();
			assert_eq!(timeline.row_ids().collect::<Vec<_>>(), [Id(4), Id(10)]);
			timeline.begin_page(false);
			timeline
				.finish_page(vec![message(10), message(11)], false)
				.unwrap();
			assert_eq!(timeline.row_ids().collect::<Vec<_>>(), [Id(10), Id(11)]);
			assert!(timeline.get(Id(10)).is_none());
			assert!(timeline.get_display(Id(10)).is_some());
			timeline.clear();
			assert_eq!(timeline.row_count(), 0);
			timeline.insert(message(10), false, false).unwrap();
			assert_eq!(timeline.len(), 1);
		}
		{
			let mut timeline = Timeline::default();
			for id in 1001..=1500 {
				timeline.insert(message(id), false, false).unwrap();
			}
			timeline.delete(Id(1001)).unwrap();
			timeline.delete(Id(1500)).unwrap();
			assert_eq!(timeline.len(), 498);
			assert_eq!(timeline.row_count(), MAX_MESSAGES);
			timeline.insert(message(1501), true, false).unwrap();
			assert_eq!(timeline.row_ids().next(), Some(Id(1002)));
			assert_eq!(timeline.len(), 499);
			timeline.begin_page(true);
			timeline.finish_page(vec![message(1000)], true).unwrap();
			assert_eq!(timeline.row_ids().next_back(), Some(Id(1500)));
			assert!(timeline.get(Id(1500)).is_none());
			timeline.begin_page(true);
			timeline.finish_page(vec![message(999)], true).unwrap();
			assert_eq!(timeline.row_ids().next_back(), Some(Id(1499)));
			assert_eq!(timeline.len(), MAX_MESSAGES);
			timeline.insert(message(1500), false, false).unwrap();
			assert_eq!(timeline.row_ids().next_back(), Some(Id(1499)));
			timeline.begin_page(false);
			timeline.cancel_page();
			for id in 2000..2100 {
				let mut large = message(id);
				large.content = "x".repeat(64 * 1024);
				timeline.insert(large, true, false).unwrap();
				if id % 3 == 0 {
					timeline.delete(Id(id)).unwrap();
				}
				assert!(timeline.row_count() <= MAX_MESSAGES);
				assert!(timeline.row_bytes() <= MAX_BYTES);
				assert_eq!(timeline.len(), timeline.iter().count());
			}
			assert!(timeline.row_count() < MAX_MESSAGES);
			assert!(timeline.row_count() > timeline.len());
		}
		{
			let mut timeline = Timeline::default();
			timeline.insert(message(5000), false, false).unwrap();
			for id in 1..=MAX_MUTATIONS as u64 {
				timeline.delete(Id(id)).unwrap();
			}
			assert_eq!(timeline.row_ids().collect::<Vec<_>>(), [Id(5000)]);
			assert_eq!(timeline.deleted.len(), MAX_MUTATIONS);
			timeline.delete(Id(1)).unwrap();
			assert!(timeline.delete(Id(5000)).is_err());
			assert!(timeline.get(Id(5000)).is_some());
			timeline.clear();
			timeline.insert(message(5000), false, false).unwrap();
			timeline.delete(Id(5000)).unwrap();
			assert_eq!(timeline.row_count(), 1);
			assert!(timeline.is_empty());
		}
	}

	#[test]
	fn page_membership_preserves_original_and_explicit_values() {
		{
			for older in [false, true] {
				let mut timeline = Timeline::default();
				for id in 1..=3 {
					let mut row = message(id);
					row.author_roles = vec![Id(10)];
					row.author_nick = Some("Original nickname".into());
					timeline.insert(row, false, false).unwrap();
				}
				timeline.begin_page(older);
				let mut explicit = message(2);
				explicit.author_roles = vec![Id(20)];
				explicit.author_nick = Some("Explicit nickname".into());
				let mut duplicate = explicit.clone();
				duplicate.id = Id(3);
				timeline
					.finish_page(vec![message(1), explicit, duplicate, message(3)], older)
					.unwrap();
				for id in [1, 3] {
					let row = timeline.get(Id(id)).unwrap();
					assert_eq!(row.author_roles, [Id(10)]);
					assert_eq!(row.author_nick.as_deref(), Some("Original nickname"));
				}
				let row = timeline.get(Id(2)).unwrap();
				assert_eq!(row.author_roles, [Id(20)]);
				assert_eq!(row.author_nick.as_deref(), Some("Explicit nickname"));
			}
			let mut timeline = Timeline::default();
			for id in 100..164 {
				let mut row = message(id);
				row.content = "x".repeat(64 * 1024);
				row.author_roles = vec![Id(10)];
				row.author_nick = Some("Original nickname".into());
				timeline.insert(row, false, false).unwrap();
			}
			timeline.begin_page(true);
			let mut first = message(1);
			first.content = "x".repeat(64 * 1024);
			// First evict the highest ID, then free bytes before reinserting it.
			timeline
				.finish_page(vec![first, message(1), message(163)], true)
				.unwrap();
			let row = timeline.get(Id(163)).unwrap();
			assert_eq!(row.author_roles, [Id(10)]);
			assert_eq!(row.author_nick.as_deref(), Some("Original nickname"));
		}
		{
			let update = |extra_content| MessagePatch {
				poll: model::Patch::Absent,
				flags: Patch::Absent,
				sticker_items: Patch::Absent,
				components: Patch::Absent,
				application_id: Patch::Absent,
				id: Id(1),
				channel: Id(1),
				extra_content,
				reactions: Patch::Absent,
				content: Patch::Absent,
				mentions: Patch::Absent,
				edited: Patch::Absent,
				embeds: Patch::Absent,
				embeds_suppressed: Patch::Absent,
				attachments: Patch::Absent,
			};
			let sticker = model::Sticker {
				id: Id(90),
				name: "Wave".into(),
				description: String::new(),
				tags: String::new(),
				format_type: 1,
				guild_id: None,
				pack_id: None,
				available: true,
			};
			let mut sticker_timeline = Timeline::default();
			sticker_timeline.begin_page(false);
			let mut sticker_patch = update(Default::default());
			sticker_patch.sticker_items = Patch::Value(vec![sticker.clone()]);
			sticker_timeline.patch(sticker_patch).unwrap();
			sticker_timeline.patch(update(Default::default())).unwrap();
			sticker_timeline
				.finish_page(vec![message(1)], false)
				.unwrap();
			assert_eq!(
				sticker_timeline.get(Id(1)).unwrap().sticker_items,
				vec![sticker]
			);
			let mut clear = update(Default::default());
			clear.sticker_items = Patch::Null;
			sticker_timeline.patch(clear).unwrap();
			assert!(
				sticker_timeline
					.get(Id(1))
					.unwrap()
					.sticker_items
					.is_empty()
			);
			let mut original = message(1);
			original.extra_content.sticker_items = true;
			original.extra_content.poll = true;
			let mut timeline = Timeline::default();
			timeline.begin_page(false);
			timeline
				.patch(update(model::ExtraContentPatch {
					components: Patch::Value(true),
					..Default::default()
				}))
				.unwrap();
			timeline
				.patch(update(model::ExtraContentPatch {
					poll: Patch::Null,
					components_v2: Patch::Value(true),
					..Default::default()
				}))
				.unwrap();
			timeline
				.patch(update(model::ExtraContentPatch {
					components: Patch::Value(false),
					..Default::default()
				}))
				.unwrap();
			timeline.finish_page(vec![original.clone()], false).unwrap();
			let current = timeline.get(Id(1)).unwrap();
			assert!(!current.extra_content.poll && !current.extra_content.components);
			assert!(current.extra_content.sticker_items && current.extra_content.components_v2);

			timeline.begin_page(false);
			timeline
				.patch(update(model::ExtraContentPatch {
					sticker_items: Patch::Null,
					stickers: Patch::Value(true),
					..Default::default()
				}))
				.unwrap();
			timeline
				.patch(update(model::ExtraContentPatch {
					components_v2: Patch::Null,
					..Default::default()
				}))
				.unwrap();
			timeline.finish_page(vec![original], false).unwrap();
			let current = timeline.get(Id(1)).unwrap();
			assert_eq!(
				current.extra_content,
				model::ExtraContent {
					stickers: true,
					..Default::default()
				}
			);
			let mut cleared = update(model::ExtraContentPatch {
				stickers: Patch::Null,
				..Default::default()
			});
			cleared.edited = Patch::Value(10);
			timeline.patch(cleared).unwrap();
			let mut stale = update(model::ExtraContentPatch {
				poll: Patch::Value(true),
				..Default::default()
			});
			stale.edited = Patch::Value(9);
			timeline.patch(stale).unwrap();
			assert!(!timeline.get(Id(1)).unwrap().extra_content.any());

			let mut replacement = timeline.get(Id(1)).unwrap().clone();
			let before = replacement.revision;
			replacement.extra_content.components = true;
			timeline.insert(replacement, true, false).unwrap();
			assert_eq!(timeline.get(Id(1)).unwrap().revision, before + 1);
			let mut replacement = timeline.get(Id(1)).unwrap().clone();
			replacement.unsupported = true;
			timeline.insert(replacement.clone(), true, false).unwrap();
			assert_eq!(timeline.get(Id(1)).unwrap().revision, before + 2);
			timeline.begin_page(false);
			timeline.delete(Id(1)).unwrap();
			timeline
				.patch(update(model::ExtraContentPatch {
					poll: Patch::Value(true),
					..Default::default()
				}))
				.unwrap();
			timeline.finish_page(vec![replacement], false).unwrap();
			assert!(timeline.is_empty());
			assert!(timeline.get_display(Id(1)).is_none());
			assert_eq!(timeline.bytes(), 0);
		}
	}

	#[test]
	fn mention_patches_survive_stale_pages_and_release_replaced_users() {
		let mut timeline = Timeline::default();
		let mut original = message(1);
		original.mentions = vec![original.author.clone()];
		timeline.insert(original.clone(), false, false).unwrap();
		let before = timeline.bytes;
		let patch = MessagePatch {
			poll: model::Patch::Absent,
			flags: Patch::Absent,
			sticker_items: Patch::Absent,
			components: Patch::Absent,
			application_id: Patch::Absent,
			extra_content: Default::default(),
			reactions: model::Patch::Absent,
			id: Id(1),
			channel: original.channel,
			content: Patch::Absent,
			mentions: Patch::Value(vec![]),
			edited: Patch::Absent,
			embeds: Patch::Absent,
			embeds_suppressed: Patch::Absent,
			attachments: Patch::Absent,
		};
		timeline.patch(patch.clone()).unwrap();
		assert!(timeline.get(Id(1)).unwrap().mentions.is_empty());
		assert!(timeline.bytes < before);
		timeline.clear();
		timeline.begin_page(false);
		timeline.patch(patch).unwrap();
		timeline.finish_page(vec![original], false).unwrap();
		assert!(timeline.get(Id(1)).unwrap().mentions.is_empty());
	}
	fn message(id: u64) -> Message {
		Message {
			poll: None,
			flags: 0,
			sticker_items: vec![],
			components: vec![],
			application_id: None,
			ephemeral: false,
			reactions: Some(vec![]),
			id: Id(id),
			channel: Id(1),
			author: model::User {
				primary_guild: None,
				cosmetics: None,
				avatar: None,
				webhook: false,
				kind: Default::default(),
				discriminator: 0,
				id: Id(2),
				name: "Synthetic".into(),
			},
			content: "before".into(),
			edited: false,
			edited_at: None,
			revision: 0,
			nonce: None,
			reply_to: None,
			kind: 0,
			reply_deleted: false,
			interaction: None,
			forwarded: false,
			unsupported: false,
			extra_content: Default::default(),
			attachments: Vec::new(),
			embeds: Vec::new(),
			author_nick: None,
			author_roles: vec![],
			mention_roles: vec![],
			mention_everyone: false,
			suppress_notifications: false,
			mentions: Vec::new(),
			embeds_suppressed: false,
		}
	}
	#[test]
	fn pending_and_cancelled_older_pages_preserve_the_reading_window() {
		{
			let mut timeline = Timeline::default();
			for id in 1..=MAX_MESSAGES as u64 {
				timeline.insert(message(id), false, false).unwrap();
			}
			timeline.begin_page(true);
			timeline.insert(message(501), true, false).unwrap();
			assert!(timeline.get(Id(1)).is_some());
			assert!(timeline.get(Id(501)).is_none());
			timeline.cancel_page(); // Failed/queue-rejected page does not change reading position.
			timeline.insert(message(502), true, false).unwrap();
			assert!(timeline.get(Id(1)).is_some());
			assert!(timeline.get(Id(502)).is_none());
			timeline.begin_page(true);
			timeline.finish_page(vec![message(0)], true).unwrap();
			timeline.begin_page(true); // A further older-page failure preserves that older window.
			timeline.cancel_page();
			timeline.insert(message(503), true, false).unwrap();
			assert!(timeline.get(Id(0)).is_some());
			assert!(timeline.get(Id(503)).is_none());
			timeline.begin_page(false); // Jump/reload latest resets retention immediately.
			timeline.insert(message(504), true, false).unwrap();
			assert!(timeline.get(Id(0)).is_none());
			assert!(timeline.get(Id(504)).is_some());
			timeline.cancel_page();
			timeline.insert(message(505), true, false).unwrap();
			assert!(timeline.get(Id(505)).is_some());
			assert_eq!(timeline.len(), MAX_MESSAGES);
			assert!(timeline.bytes() <= MAX_BYTES);
		}
		{
			let mut timeline = Timeline::default();
			for id in 1001..=1500 {
				timeline.insert(message(id), false, false).unwrap();
			}
			timeline.begin_page(true);
			timeline
				.finish_page((951..=1000).map(message).collect(), true)
				.unwrap();
			assert_eq!(timeline.iter().next().unwrap().id, Id(951));
			assert_eq!(timeline.iter().next_back().unwrap().id, Id(1450));
			timeline.insert(message(1501), true, false).unwrap();
			assert_eq!(timeline.iter().next().unwrap().id, Id(951));
			assert!(timeline.get(Id(1501)).is_none()); // live arrivals do not evict the reading anchor
			assert_eq!(timeline.len(), MAX_MESSAGES);

			timeline.clear();
			timeline.begin_page(false);
			for (at, content) in [(20, "new edit"), (10, "old edit")] {
				timeline
					.patch(MessagePatch {
						poll: model::Patch::Absent,
						flags: Patch::Absent,
						sticker_items: Patch::Absent,
						components: Patch::Absent,
						application_id: Patch::Absent,
						extra_content: Default::default(),
						reactions: model::Patch::Absent,
						id: Id(1),
						channel: Id(1),
						content: Patch::Value(content.into()),
						edited: Patch::Value(at),
						embeds: Patch::Absent,
						mentions: Patch::Absent,
						embeds_suppressed: Patch::Absent,
						attachments: Patch::Absent,
					})
					.unwrap();
			}
			timeline.insert(message(1), true, false).unwrap();
			assert_eq!(timeline.get(Id(1)).unwrap().content, "new edit");
			timeline.finish_page(vec![message(1)], false).unwrap();
			assert_eq!(timeline.get(Id(1)).unwrap().edited_at, Some(20));

			timeline.begin_page(false);
			timeline.delete(Id(1)).unwrap();
			timeline.cancel_page();
			timeline.begin_page(false);
			timeline
				.finish_page(vec![message(1), message(2)], false)
				.unwrap();
			assert!(timeline.get(Id(1)).is_none());
			assert_eq!(timeline.get(Id(2)).unwrap().content, "before");
		}
	}

	#[test]
	fn embed_only_mutations_merge_clear_and_survive_late_history() {
		{
			let embed = |title: &str| model::Embed {
				title: Some(title.into()),
				..Default::default()
			};
			let update = |embeds| MessagePatch {
				poll: model::Patch::Absent,
				flags: Patch::Absent,
				sticker_items: Patch::Absent,
				components: Patch::Absent,
				application_id: Patch::Absent,
				extra_content: Default::default(),
				reactions: model::Patch::Absent,
				id: Id(1),
				channel: Id(1),
				content: Patch::Absent,
				edited: Patch::Absent,
				embeds,
				mentions: Patch::Absent,
				embeds_suppressed: Patch::Absent,
				attachments: Patch::Absent,
			};
			let mut timeline = Timeline::default();
			timeline.begin_page(false);
			timeline
				.patch(update(Patch::Value(vec![embed("first")])))
				.unwrap();
			let mut suppression = update(Patch::Absent);
			suppression.embeds_suppressed = Patch::Value(true);
			timeline.patch(suppression).unwrap();
			timeline.insert(message(1), true, false).unwrap();
			assert_eq!(
				timeline.get(Id(1)).unwrap().embeds[0].title.as_deref(),
				Some("first")
			);
			assert!(timeline.get(Id(1)).unwrap().embeds_suppressed);
			let revision = timeline.get(Id(1)).unwrap().revision;
			timeline
				.patch(update(Patch::Value(vec![embed("newer")])))
				.unwrap();
			timeline.finish_page(vec![message(1)], false).unwrap();
			assert_eq!(
				timeline.get(Id(1)).unwrap().embeds[0].title.as_deref(),
				Some("newer")
			);
			assert!(timeline.get(Id(1)).unwrap().revision > revision);
			for clear in [Patch::Null, Patch::Value(Vec::new())] {
				timeline.begin_page(false);
				let mut old = message(1);
				old.embeds = vec![embed("stale")];
				timeline.patch(update(clear)).unwrap();
				timeline.finish_page(vec![old], false).unwrap();
				assert!(timeline.get(Id(1)).unwrap().embeds.is_empty());
				assert_eq!(
					timeline.bytes(),
					timeline.iter().map(Message::bytes).sum::<usize>()
				);
			}
			timeline.clear();
			timeline.begin_page(false);
			let large = model::Embed {
				description: Some("x".repeat(16_384)),
				..Default::default()
			};
			let mut rejected = false;
			for id in 1..100 {
				let mut patch = update(Patch::Value(vec![large.clone()]));
				patch.id = Id(id);
				if timeline.patch(patch).is_err() {
					rejected = true;
					break;
				}
			}
			assert!(
				rejected,
				"Pending embeds must share the one MiB patch budget"
			);
		}
		{
			let attachment = |id| model::Attachment {
				duration_ms: None,
				waveform: Vec::new(),
				id: Id(id),
				filename: "synthetic.png".into(),
				description: None,
				content_type: Some("image/png".into()),
				size: 1024,
				media: model::EmbedMedia {
					url: Some(format!(
						"https://cdn.discordapp.com/attachments/1/{id}/synthetic.png"
					)),
					width: 640,
					height: 480,
					..Default::default()
				},
				spoiler: false,
			};
			let update = |attachments| MessagePatch {
				poll: model::Patch::Absent,
				flags: Patch::Absent,
				sticker_items: Patch::Absent,
				components: Patch::Absent,
				application_id: Patch::Absent,
				extra_content: Default::default(),
				reactions: model::Patch::Absent,
				id: Id(1),
				channel: Id(1),
				content: Patch::Absent,
				edited: Patch::Absent,
				embeds: Patch::Absent,
				mentions: Patch::Absent,
				embeds_suppressed: Patch::Absent,
				attachments,
			};
			let mut timeline = Timeline::default();
			timeline.begin_page(false);
			timeline
				.patch(update(Patch::Value(vec![attachment(10)])))
				.unwrap();
			timeline.patch(update(Patch::Absent)).unwrap();
			timeline.insert(message(1), true, false).unwrap();
			assert_eq!(timeline.get(Id(1)).unwrap().attachments[0].id, Id(10));
			let revision = timeline.get(Id(1)).unwrap().revision;
			timeline
				.patch(update(Patch::Value(vec![attachment(11)])))
				.unwrap();
			timeline.finish_page(vec![message(1)], false).unwrap();
			assert_eq!(timeline.get(Id(1)).unwrap().attachments[0].id, Id(11));
			assert!(timeline.get(Id(1)).unwrap().revision > revision);
			for clear in [Patch::Null, Patch::Value(Vec::new())] {
				timeline.begin_page(false);
				let mut old = message(1);
				old.attachments = vec![attachment(10)];
				timeline.patch(update(clear)).unwrap();
				timeline.finish_page(vec![old], false).unwrap();
				assert!(timeline.get(Id(1)).unwrap().attachments.is_empty());
				assert_eq!(
					timeline.bytes(),
					timeline.iter().map(Message::bytes).sum::<usize>()
				);
			}
			timeline.begin_page(false);
			timeline.delete(Id(1)).unwrap();
			timeline
				.patch(update(Patch::Value(vec![attachment(12)])))
				.unwrap();
			timeline.finish_page(vec![message(1)], false).unwrap();
			assert!(timeline.is_empty());
			assert!(timeline.get_display(Id(1)).is_none());
			timeline.clear();
			timeline.begin_page(false);
			let mut large = attachment(10);
			large.media.url = Some(format!("https://cdn.discordapp.com/{}", "x".repeat(1900)));
			large.media.proxy_url = large.media.url.clone();
			let mut rejected = false;
			for id in 1..100 {
				let mut patch = update(Patch::Value(vec![large.clone(); model::MAX_ATTACHMENTS]));
				patch.id = Id(id);
				if timeline.patch(patch).is_err() {
					rejected = true;
					break;
				}
			}
			assert!(
				rejected,
				"Pending attachments share the one MiB mutation budget"
			);
			assert!(
				!timeline.patches.is_empty(),
				"The budget test uses valid attachments"
			);
		}
	}
	#[test]
	fn mutations_win_over_late_history_and_memory_is_bounded() {
		let mut t = Timeline::default();
		t.begin_page(false);
		t.delete(Id(1)).unwrap();
		t.patch(MessagePatch {
			poll: model::Patch::Absent,
			flags: Patch::Absent,
			sticker_items: Patch::Absent,
			components: Patch::Absent,
			application_id: Patch::Absent,
			extra_content: Default::default(),
			reactions: model::Patch::Absent,
			id: Id(2),
			channel: Id(1),
			content: Patch::Value("after".into()),
			edited: Patch::Value(1),
			embeds: Patch::Absent,
			mentions: Patch::Absent,
			embeds_suppressed: Patch::Absent,
			attachments: Patch::Absent,
		})
		.unwrap();
		t.finish_page(vec![message(1), message(2)], false).unwrap();
		assert!(t.get(Id(1)).is_none());
		assert!(t.get_display(Id(1)).is_none());
		t.patch(MessagePatch {
			poll: model::Patch::Absent,
			flags: Patch::Absent,
			sticker_items: Patch::Absent,
			components: Patch::Absent,
			application_id: Patch::Absent,
			extra_content: Default::default(),
			reactions: model::Patch::Absent,
			id: Id(1),
			channel: Id(1),
			content: Patch::Value("late edit".into()),
			edited: Patch::Absent,
			embeds: Patch::Absent,
			mentions: Patch::Absent,
			embeds_suppressed: Patch::Absent,
			attachments: Patch::Absent,
		})
		.unwrap();
		t.insert(message(1), false, false).unwrap();
		assert!(t.get(Id(1)).is_none());
		assert_eq!(t.get(Id(2)).unwrap().content, "after");
		let mut old = message(2);
		old.edited = true;
		old.edited_at = Some(0);
		t.insert(old, true, false).unwrap();
		assert_eq!(t.get(Id(2)).unwrap().content, "after");
		for id in 3..10_000 {
			t.insert(message(id), true, false).unwrap();
		}
		assert_eq!(t.len(), MAX_MESSAGES);
		assert!(t.bytes() <= MAX_BYTES);
		t.clear();
		assert_eq!(t.bytes(), 0);
		t.begin_page(false);
		t.seed_cache(vec![message(1), message(2)]).unwrap();
		t.finish_page(vec![message(2)], false).unwrap();
		assert!(t.get(Id(1)).is_none());
	}

	#[test]
	fn author_membership_is_bounded_and_idempotent_on_long_nicks() {
		let mut t = Timeline::default();
		let mut msg = message(1);
		msg.author.id = Id(42);
		t.insert(msg, false, false).unwrap();
		let long_nick = "é".repeat(160);
		assert!(t.apply_author_membership(Id(42), &[Id(7)], Some(&long_nick)));
		assert!(!t.apply_author_membership(Id(42), &[Id(7)], Some(&long_nick)));
		assert_eq!(
			t.get(Id(1)).unwrap().author_nick.as_deref(),
			Some("é".repeat(128).as_str())
		);
		let too_many_roles: Vec<Id> = (1..=(model::permissions::MAX_MEMBER_ROLES as u64 + 1))
			.map(Id)
			.collect();
		assert!(!t.apply_author_membership(Id(42), &too_many_roles, None));
		assert!(!t.apply_author_membership(Id(42), &[Id(0)], None));
		assert!(!t.apply_author_membership(Id(42), &[Id(7), Id(7)], None));
		assert_eq!(t.get(Id(1)).unwrap().author_roles, vec![Id(7)]);
		assert!(Timeline::valid_message(t.get(Id(1)).unwrap()));
	}

	#[test]
	fn failed_patch_leaves_changed_set_and_hydrated_message_intact() {
		let empty_patch = |id: Id, content: String| MessagePatch {
			poll: Patch::Absent,
			flags: Patch::Absent,
			sticker_items: Patch::Absent,
			components: Patch::Absent,
			application_id: Patch::Absent,
			extra_content: Default::default(),
			reactions: Patch::Absent,
			id,
			channel: Id(1),
			content: Patch::Value(content),
			edited: Patch::Absent,
			embeds: Patch::Absent,
			mentions: Patch::Absent,
			embeds_suppressed: Patch::Absent,
			attachments: Patch::Absent,
		};
		let mut t = Timeline::default();
		t.begin_page(false);
		let mut huge_cap = String::with_capacity(1024 * 1024 + 1);
		huge_cap.push_str("hi");
		assert!(t.patch(empty_patch(Id(9), huge_cap)).is_err());
		t.finish_page(vec![message(9)], false).unwrap();
		assert!(
			t.get(Id(9)).is_some(),
			"Rejected pending patch must not mark id as changed and drop it from finish_page"
		);

		let mut t = Timeline::default();
		let mut near_limit = message(10);
		near_limit.author.name = "a".repeat(MAX_BYTES - 4096);
		t.insert(near_limit, false, false).unwrap();
		assert!(t.patch(empty_patch(Id(10), "x".repeat(8192))).is_err());
		assert_eq!(
			t.get(Id(10)).map(|m| m.content.as_str()),
			Some("before"),
			"Rejected patch on hydrated message must preserve original row"
		);
	}

	#[test]
	fn live_hydration_consumes_pending_patch_and_failed_finish_page_is_atomic() {
		let mut t = Timeline::default();
		t.insert(message(1), false, false).unwrap();
		t.begin_page(false);
		let mut patch = empty_patch(2);
		patch.embeds_suppressed = Patch::Value(true);
		t.patch(patch).unwrap();
		assert!(t.patch_bytes > 0);
		let mut live = message(2);
		live.content = "live body".into();
		t.insert(live, true, false).unwrap();
		assert_eq!(t.patch_bytes, 0);
		assert!(t.patches.is_empty());

		let mut invalid = message(3);
		invalid.content = "x".repeat(64 * 1024 + 1);
		assert!(t.finish_page(vec![message(4), invalid], false).is_err());
		assert_eq!(
			t.get(Id(1)).map(|m| m.content.as_str()),
			Some("before"),
			"Rejected replacement page must keep existing rows intact"
		);

		let mut stale = message(2);
		stale.content = "stale body".into();
		t.finish_page(vec![stale], false).unwrap();
		let hydrated = t.get(Id(2)).unwrap();
		assert_eq!(hydrated.content, "live body");
		assert!(hydrated.embeds_suppressed);
	}

	#[test]
	fn finish_page_is_atomic_on_spare_capacity_and_duplicate_id_overflow() {
		// Path A: spare author.name capacity is dropped by item.clone() during pre-validation,
		// so applying the pending patch overflows MAX_BYTES only after replace has cleared Id(1).
		let mut t = Timeline::default();
		t.insert(message(1), false, false).unwrap();
		t.begin_page(false);
		let mut patch = empty_patch(10);
		patch.content = Patch::Value("x".repeat(16_384));
		t.patch(patch).unwrap();
		let mut item = message(10);
		item.author.name = String::new();
		let spare = MAX_BYTES - item.bytes() - 4096;
		item.author.name = String::with_capacity(spare);
		item.author.name.push('a');
		assert!(Timeline::valid_message(&item));
		assert!(t.finish_page(vec![item], false).is_err());
		assert_eq!(
			t.get(Id(1)).map(|m| m.content.as_str()),
			Some("before"),
			"Path A: failed finish_page must keep prior row Id(1) intact"
		);
		assert!(
			t.get(Id(10)).is_none(),
			"Path A: failed finish_page must leave Id(10) absent"
		);

		// Path B: duplicate Id(10) in items where the second entry inherits author membership
		// from the first entry during insert, pushing it past MAX_BYTES after replace cleared Id(1).
		let mut t = Timeline::default();
		t.insert(message(1), false, false).unwrap();
		t.begin_page(false);
		let mut first = message(10);
		first.author_roles = (1..=256).map(Id).collect();
		first.author_nick = Some("n".repeat(512));
		let mut second = message(10);
		second.author.name = String::new();
		let pad = MAX_BYTES - second.bytes() - 512;
		second.author.name = "a".repeat(pad);
		assert!(Timeline::valid_message(&first));
		assert!(Timeline::valid_message(&second));
		assert!(t.finish_page(vec![first, second], false).is_err());
		assert_eq!(
			t.get(Id(1)).map(|m| m.content.as_str()),
			Some("before"),
			"Path B: failed finish_page must keep prior row Id(1) intact"
		);
		assert!(
			t.get(Id(10)).is_none(),
			"Path B: failed finish_page must leave Id(10) absent"
		);
	}

	#[test]
	fn pending_patch_merge_retains_known_poll_results() {
		let answer = |id: u32, text: &str, votes: u32, me: bool| model::polls::Answer {
			id,
			media: model::polls::Media {
				text: text.into(),
				emoji: None,
			},
			votes,
			me,
		};
		let known = model::polls::Poll {
			question: "Lunch?".into(),
			answers: vec![answer(1, "Soup", 7, true), answer(2, "Salad", 3, false)],
			expiry: Some(1_700_000_000_000),
			multiselect: false,
			results_known: true,
			finalized: true,
		};
		let partial = model::polls::Poll {
			question: "Lunch?".into(),
			answers: vec![answer(1, "Soup", 0, false), answer(2, "Salad", 0, false)],
			expiry: Some(1_700_000_000_000),
			multiselect: false,
			results_known: false,
			finalized: false,
		};
		let mut t = Timeline::default();
		t.begin_page(false);
		let mut first = empty_patch(1);
		first.poll = Patch::Value(Some(Box::new(known)));
		t.patch(first).unwrap();
		let mut second = empty_patch(1);
		second.poll = Patch::Value(Some(Box::new(partial)));
		t.patch(second).unwrap();
		t.finish_page(vec![message(1)], false).unwrap();
		let poll = t.get(Id(1)).unwrap().poll.as_deref().unwrap();
		assert!(poll.results_known);
		assert!(poll.finalized);
		assert_eq!(poll.answers[0].votes, 7);
		assert!(poll.answers[0].me);
		assert_eq!(poll.answers[1].votes, 3);
		assert!(!poll.answers[1].me);
	}

	#[test]
	fn apply_author_membership_bumps_revision_and_set_reactions_survives_finish_page() {
		let mut t = Timeline::default();
		let mut msg = message(1);
		msg.author.id = Id(42);
		t.insert(msg, false, false).unwrap();
		let rev_before = t.get(Id(1)).unwrap().revision;
		assert!(t.apply_author_membership(Id(42), &[Id(7)], Some("Nick")));
		assert!(
			t.get(Id(1)).unwrap().revision > rev_before,
			"apply_author_membership must bump message revision"
		);

		t.begin_page(false);
		let reaction = model::Reaction {
			emoji: model::ReactionEmoji {
				id: None,
				name: Some("🔥".into()),
			},
			count: 1,
			me: true,
			me_burst: false,
		};
		t.set_reactions(Id(1), Some(vec![reaction.clone()]))
			.unwrap();
		let mut stale = message(1);
		stale.author.id = Id(42);
		stale.reactions = Some(Vec::new());
		t.finish_page(vec![stale], false).unwrap();
		assert_eq!(
			t.get(Id(1)).unwrap().reactions.as_deref(),
			Some(std::slice::from_ref(&reaction)),
			"set_reactions while a page is in flight must survive finish_page"
		);
	}

	#[test]
	fn set_reactions_on_newer_edited_message_survives_stale_replacement_page() {
		let mut timeline = Timeline::default();
		let mut newer = message(1);
		newer.content = "edited".into();
		newer.edited = true;
		newer.edited_at = Some(20);
		newer.reactions = Some(Vec::new());
		timeline.insert(newer, false, false).unwrap();

		timeline.begin_page(false);
		let reaction = model::Reaction {
			emoji: model::ReactionEmoji {
				id: None,
				name: Some("🔥".into()),
			},
			count: 1,
			me: true,
			me_burst: false,
		};
		timeline
			.set_reactions(Id(1), Some(vec![reaction.clone()]))
			.unwrap();

		let mut stale = message(1);
		stale.content = "older".into();
		stale.edited = true;
		stale.edited_at = Some(10);
		stale.reactions = Some(Vec::new());
		timeline.finish_page(vec![stale], false).unwrap();

		let kept = timeline
			.get(Id(1))
			.expect("newer edited row with reaction update must not be dropped by stale page");
		assert_eq!(kept.content, "edited");
		assert_eq!(
			kept.reactions.as_deref(),
			Some(std::slice::from_ref(&reaction))
		);
	}
}
