//! Forum containers list their posts (threads) and create one post at a time.
use crate::{Command, MAX_NAV, State, auth::AuthState, auth::Failure};
use model::{Channel, Id, permissions as p};

pub const MAX_TITLE: usize = 100;
pub const SUMMARY_BATCH: usize = 4;
/// Bounded per-forum LRU cache retaining previews, summaries, and pagination state.
pub const MAX_CACHED_FORUMS: usize = 8;
const MAX_CACHED_FORUM_BYTES: usize = 2 * 1024 * 1024;

struct CachedForum {
	parent: Id,
	loaded: usize,
	fetched: bool,
	more: bool,
	summaries: std::collections::BTreeMap<Id, (Option<Id>, Option<model::forum::Summary>)>,
	previews: std::collections::BTreeMap<Id, model::forum::Starter>,
	bytes: usize,
}

fn forum_cache_bytes(
	summaries: &std::collections::BTreeMap<Id, (Option<Id>, Option<model::forum::Summary>)>,
	previews: &std::collections::BTreeMap<Id, model::forum::Starter>,
) -> usize {
	size_of::<CachedForum>()
		+ summaries
			.values()
			.map(|(_, summary)| {
				size_of::<(Id, Option<Id>, Option<model::forum::Summary>)>()
					+ summary.as_ref().map_or(0, model::forum::Summary::bytes)
			})
			.sum::<usize>()
		+ previews
			.values()
			.map(|starter| size_of::<Id>() + starter.bytes())
			.sum::<usize>()
}

/// The on-demand active-post list of one forum; the gateway only delivers joined posts.
/// The forum on screen and its boundary from before this visit acknowledged it.
#[derive(Clone, Copy)]
pub struct Visit {
	pub forum: Id,
	/// The forum's read row when the visit began; without one nothing is new.
	boundary: Option<Option<Id>>,
	acknowledged: bool,
}

#[derive(Default)]
pub struct Posts {
	// At most 200 fixed-size forum/cursor pairs for the displayed guild.
	sidebar_guild: Option<Id>,
	sidebar_attempts: std::collections::BTreeMap<Id, Option<Id>>,
	// At most 200 summaries of at most 4 KiB each across the current session.
	summaries: std::collections::BTreeMap<Id, (Option<Id>, Option<model::forum::Summary>)>,
	summary_request: u64,
	summary_pending: Option<u64>,
	// At most 200 starter previews, bounded like the summaries they sit beside.
	previews: std::collections::BTreeMap<Id, model::forum::Starter>,
	// Bounded LRU cache of up to 8 recently visited forums (previews, summaries, pagination).
	cached_forums: std::collections::VecDeque<CachedForum>,
	cached_bytes: usize,
	/// Explicit reload marker: allows refetching page 0 while retaining cached posts/previews.
	stale: bool,
	/// Active request started at offset 0 over a retained view; reply replaces `loaded`.
	refresh_reset: bool,
	pub parent: Option<Id>,
	pub request: u64,
	pub loading: bool,
	/// Posts admitted so far, used as the search offset of the next page.
	pub loaded: usize,
	/// The first page answered, even with no active posts; an empty forum is not refetched.
	pub fetched: bool,
	pub more: bool,
	pub error: Option<&'static str>,
}

impl Posts {
	pub fn cached_forum_count(&self) -> usize {
		self.cached_forums.len()
	}

	pub fn cached_forum_bytes(&self) -> usize {
		self.cached_bytes
	}

	pub(crate) fn clear_summaries(&mut self) {
		self.sidebar_guild = None;
		self.sidebar_attempts.clear();
		self.summaries.clear();
		self.summary_pending = None;
		self.previews.clear();
		self.cached_forums.clear();
		self.cached_bytes = 0;
		self.stale = false;
		self.refresh_reset = false;
	}

	pub(crate) fn remove_cached_forum(&mut self, parent: Id) {
		if let Some(index) = self
			.cached_forums
			.iter()
			.position(|entry| entry.parent == parent)
			&& let Some(removed) = self.cached_forums.remove(index)
		{
			self.cached_bytes = self.cached_bytes.saturating_sub(removed.bytes);
		}
	}

	fn park_current_forum(&mut self) {
		let Some(parent) = self.parent else {
			return;
		};
		let summaries = std::mem::take(&mut self.summaries);
		let previews = std::mem::take(&mut self.previews);
		self.summary_pending = None;
		if !self.fetched && self.loaded == 0 && summaries.is_empty() && previews.is_empty() {
			return;
		}
		self.remove_cached_forum(parent);
		let bytes = forum_cache_bytes(&summaries, &previews);
		if bytes > MAX_CACHED_FORUM_BYTES {
			return;
		}
		self.cached_bytes = self.cached_bytes.saturating_add(bytes);
		self.cached_forums.push_back(CachedForum {
			parent,
			loaded: self.loaded,
			fetched: self.fetched,
			more: self.more,
			summaries,
			previews,
			bytes,
		});
		while self.cached_forums.len() > MAX_CACHED_FORUMS
			|| self.cached_bytes > MAX_CACHED_FORUM_BYTES
		{
			let Some(evicted) = self.cached_forums.pop_front() else {
				break;
			};
			self.cached_bytes = self.cached_bytes.saturating_sub(evicted.bytes);
		}
	}

	fn restore_cached_forum(&mut self, parent: Id) -> bool {
		let Some(index) = self
			.cached_forums
			.iter()
			.position(|entry| entry.parent == parent)
		else {
			return false;
		};
		let Some(entry) = self.cached_forums.remove(index) else {
			return false;
		};
		self.cached_bytes = self.cached_bytes.saturating_sub(entry.bytes);
		self.parent = Some(parent);
		self.loaded = entry.loaded;
		self.fetched = entry.fetched;
		self.more = entry.more;
		self.summaries = entry.summaries;
		self.previews = entry.previews;
		self.summary_pending = None;
		self.error = None;
		self.stale = false;
		true
	}

	/// Remember what a post card shows of its starter; fixtures seed theirs the same way.
	pub fn remember_preview(&mut self, post: Id, starter: model::forum::Starter) {
		if post.0 > 0
			&& starter.valid()
			&& (self.previews.contains_key(&post) || self.previews.len() < model::forum::MAX_POSTS)
		{
			self.previews.insert(post, starter);
		}
	}
}

#[derive(Default)]
pub struct Posting {
	pub request: u64,
	pub pending: Option<(Id, u64)>,
	pub error: Option<&'static str>,
	/// A freshly created post the UI should open on its next frame.
	pub created: Option<Id>,
}

/// Bounded server-side forum thread search (`GET /channels/{id}/threads/search?name=...`).
#[derive(Default)]
pub struct ForumSearch {
	pub parent: Option<Id>,
	pub query: String,
	pub archived: Option<bool>,
	pub threads: Vec<Channel>,
	pub previews: Vec<(Id, model::forum::Starter)>,
	pub loading: bool,
	pub more: bool,
	pub offset: usize,
	pub error: Option<&'static str>,
	request: u64,
}

impl ForumSearch {
	pub(crate) fn clear(&mut self) {
		self.parent = None;
		self.query.clear();
		self.archived = None;
		self.threads.clear();
		self.previews.clear();
		self.loading = false;
		self.more = false;
		self.offset = 0;
		self.error = None;
		self.request = self.request.wrapping_add(1);
	}
}

impl State {
	pub(crate) fn prune_post_summaries(&mut self) {
		let mut summaries = std::mem::take(&mut self.posts.summaries);
		summaries.retain(|channel, _| self.can_read_history(*channel));
		self.posts.summaries = summaries;
		let mut previews = std::mem::take(&mut self.posts.previews);
		previews.retain(|channel, _| self.can_read_history(*channel));
		self.posts.previews = previews;
		let cached = std::mem::take(&mut self.posts.cached_forums);
		let mut kept = std::collections::VecDeque::with_capacity(cached.len());
		let mut bytes = 0usize;
		for mut entry in cached {
			if !self.can_read_history(entry.parent) {
				continue;
			}
			entry
				.summaries
				.retain(|channel, _| self.can_read_history(*channel));
			entry
				.previews
				.retain(|channel, _| self.can_read_history(*channel));
			entry.bytes = forum_cache_bytes(&entry.summaries, &entry.previews);
			bytes = bytes.saturating_add(entry.bytes);
			kept.push_back(entry);
		}
		self.posts.cached_forums = kept;
		self.posts.cached_bytes = bytes;
	}

	/// The starter message's first image, shown beside the post card.
	pub fn post_preview(&self, post: Id) -> Option<&model::EmbedMedia> {
		self.can_read_history(post)
			.then(|| self.posts.previews.get(&post))
			.flatten()
			.and_then(|starter| starter.image.as_ref())
	}

	/// The reaction a post card shows: the forum's default one when used, else the most used.
	pub fn post_reaction(&self, post: &Channel) -> Option<&model::Reaction> {
		let reactions = &self.posts.previews.get(&post.id)?.reactions;
		let default = post
			.parent_id
			.and_then(|forum| self.channel(forum))
			.and_then(|forum| forum.tags.as_deref())
			.and_then(|tags| tags.reaction.as_ref());
		self.can_read_history(post.id)
			.then(|| {
				default
					.and_then(|emoji| reactions.iter().find(|r| r.emoji.same(emoji)))
					.or_else(|| reactions.first())
			})
			.flatten()
	}

	/// The forum's post defaults, for the list's initial sort, layout and tag matching.
	pub fn forum_defaults(&self, forum: Id) -> Option<&model::forum::Tags> {
		self.channel(forum)
			.filter(|channel| matches!(channel.kind, 15 | 16))
			.and_then(|channel| channel.tags.as_deref())
	}

	/// Tags a forum offers, in the order its moderators arranged them.
	pub fn forum_tags(&self, forum: Id) -> &[model::forum::Tag] {
		self.channel(forum)
			.filter(|channel| matches!(channel.kind, 15 | 16))
			.and_then(|channel| channel.tags.as_deref())
			.map_or(&[], |tags| &tags.available)
	}

	pub fn forum_requires_tag(&self, forum: Id) -> bool {
		self.channel(forum)
			.and_then(|channel| channel.tags.as_deref())
			.is_some_and(|tags| tags.required)
	}

	/// Tags applied to a post that its forum still offers, in the forum's order.
	pub fn post_tags(&self, post: &Channel) -> Vec<&model::forum::Tag> {
		let Some(applied) = post.tags.as_deref().map(|tags| &tags.applied) else {
			return Vec::new();
		};
		post.parent_id
			.map(|forum| self.forum_tags(forum))
			.unwrap_or_default()
			.iter()
			.filter(|tag| applied.contains(&tag.id))
			.collect()
	}

	/// Moderated tags need thread management; everyone else may apply the rest.
	pub fn can_apply_tag(&self, forum: Id, tag: &model::forum::Tag) -> bool {
		!tag.moderated || self.permission(forum, p::MANAGE_THREADS) == Some(true)
	}

	pub fn post_summary(&self, channel: Id) -> Option<&model::forum::Summary> {
		if !self.gateway_connected || !self.can_read_history(channel) {
			return None;
		}
		let (latest, summary) = self.posts.summaries.get(&channel)?;
		(*latest == self.channel(channel)?.last_message)
			.then_some(summary.as_ref())
			.flatten()
	}

	pub fn needs_post_summary(&self, channel: Id) -> bool {
		!self.demo
			&& self.auth == AuthState::Authenticated
			&& self.gateway_connected
			&& (self.posts.summaries.contains_key(&channel)
				|| self.posts.summaries.len() < model::forum::MAX_POSTS)
			&& self.can_read_history(channel)
			&& self.channel(channel).is_some_and(|post| {
				post.parent_id == self.posts.parent
					&& self.selected == self.posts.parent
					&& matches!(post.kind, 11 | 12)
					&& self
						.posts
						.summaries
						.get(&channel)
						.is_none_or(|(latest, _)| *latest != post.last_message)
			})
	}

	pub fn request_post_summaries(&mut self, channels: Vec<Id>) -> Option<Command> {
		if self.posts.summary_pending.is_some()
			|| channels.is_empty()
			|| channels.len() > SUMMARY_BATCH
			|| channels.iter().enumerate().any(|(i, channel)| {
				channels[..i].contains(channel) || !self.needs_post_summary(*channel)
			}) {
			return None;
		}
		self.posts.summary_request = self.posts.summary_request.wrapping_add(1);
		let request = self.posts.summary_request;
		self.posts.summary_pending = Some(request);
		for channel in &channels {
			let latest = self.channel(*channel).and_then(|post| post.last_message);
			// A failure stays unavailable until Refresh or new activity, without a retry loop.
			self.posts.summaries.insert(*channel, (latest, None));
		}
		Some(Command::ForumSummaries { channels, request })
	}

	pub fn apply_forum_summaries(
		&mut self,
		request: u64,
		results: Vec<(Id, Result<model::forum::Summary, Failure>)>,
	) {
		if self.posts.summary_pending != Some(request) {
			return;
		}
		self.posts.summary_pending = None;
		for (channel, result) in results {
			let current = self.channel(channel).and_then(|post| post.last_message);
			match result {
				Ok(summary)
					if summary.valid(channel)
						&& self.can_read_history(channel)
						&& self.gateway_connected =>
				{
					if let Some((latest, value)) = self.posts.summaries.get_mut(&channel)
						&& *latest == current
					{
						*value = Some(summary);
					}
				}
				Err(failure) if failure.ends_session() && failure != Failure::Capacity => {
					self.fail(failure);
					break;
				}
				_ => {}
			}
		}
	}

	pub fn post_new_count(&self, post: &Channel) -> Option<(usize, bool)> {
		if !self.post_unread(post) {
			return Some((0, true));
		}
		let marker = self.read_marker(post.id)?;
		let summary = self.post_summary(post.id)?;
		let count = summary
			.messages
			.iter()
			.filter(|id| marker.is_none_or(|read| **id > read))
			.count();
		let exact = summary.complete
			|| marker.is_some_and(|read| summary.messages.last().is_some_and(|id| *id <= read));
		Some((count, exact))
	}

	pub fn is_forum(&self, channel: Id) -> bool {
		self.channel(channel)
			.is_some_and(|c| c.guild.is_some() && matches!(c.kind, 15 | 16))
	}

	/// Loaded posts of a forum: active threads the gateway delivered, newest activity first.
	pub fn forum_posts(&self, parent: Id) -> Vec<&Channel> {
		let mut posts: Vec<_> = self
			.channels
			.iter()
			.filter(|c| c.parent_id == Some(parent) && matches!(c.kind, 11 | 12))
			.collect();
		posts.sort_by_key(|c| std::cmp::Reverse(c.last_message.unwrap_or(c.id)));
		posts
	}

	/// Is one post unread on its card? An opened post follows its own read row. A post the
	/// account never opened is only new: created after the forum's boundary as it stood
	/// when this visit began, so the visit's own acknowledgement keeps its cards marked.
	pub fn post_unread(&self, post: &Channel) -> bool {
		if self.read_state.row(post.id).is_some() {
			return self.channel_unread(post) == Some(true) || self.unread_count(post.id) > 0;
		}
		let visit = self
			.forum_visit
			.filter(|visit| post.parent_id == Some(visit.forum))
			.map(|visit| visit.boundary);
		post.parent_id
			.and_then(|forum| visit.unwrap_or_else(|| self.forum_boundary(forum)))
			.is_some_and(|boundary| self.post_new_since(post, boundary))
	}

	/// The forum's own acknowledged boundary. Without a service row nothing in it is new.
	fn forum_boundary(&self, forum: Id) -> Option<Option<Id>> {
		if !self.gateway_connected || !self.is_forum(forum) || !self.can_view(forum) {
			return None;
		}
		self.read_state.row(forum)
	}

	/// An active post the account never opened, created after `boundary`.
	fn post_new_since(&self, post: &Channel, boundary: Option<Id>) -> bool {
		matches!(post.kind, 11 | 12)
			&& Some(post.id) != self.archived_thread
			&& self.read_state.row(post.id).is_none()
			&& boundary.is_none_or(|read| post.id > read)
	}

	/// A post that makes its forum, and the forum's server, unread right now.
	pub(crate) fn post_lights_forum(&self, post: &Channel) -> bool {
		post.parent_id
			.and_then(|forum| self.forum_boundary(forum))
			.is_some_and(|boundary| self.post_new_since(post, boundary))
	}

	/// Discord lights a forum only for posts nobody has shown the account yet; the forum's
	/// own message boundary and replies in opened posts do not count. Joined posts carry
	/// their own unread state on their channel-list rows instead.
	pub fn forum_unread(&self, forum: Id) -> bool {
		self.channel(forum)
			.is_some_and(|channel| self.forum_latest_unseen(channel))
			|| self.forum_new_count(forum) > 0
	}

	/// A forum's latest message is its newest post. One newer than the boundary that this
	/// session never received is new as well; known posts answer for themselves.
	pub(crate) fn forum_latest_unseen(&self, forum: &Channel) -> bool {
		forum.last_message.is_some_and(|latest| {
			self.channel(latest).is_none()
				&& self
					.forum_boundary(forum.id)
					.is_some_and(|boundary| boundary.is_none_or(|read| latest > read))
		})
	}

	/// Known posts newer than the forum's acknowledged boundary that were never opened.
	pub fn forum_new_count(&self, forum: Id) -> u32 {
		let Some(boundary) = self.forum_boundary(forum) else {
			return 0;
		};
		self.channels
			.iter()
			.filter(|post| post.parent_id == Some(forum) && self.post_new_since(post, boundary))
			.count() as u32
	}

	/// Opening a forum acknowledges its newest post, after remembering the previous
	/// boundary for this visit's cards. Attempted once per visit.
	pub fn prepare_forum_visit_read(&mut self) -> Option<Command> {
		let forum = self.selected.filter(|id| self.is_forum(*id));
		if self.forum_visit.map(|visit| visit.forum) != forum {
			self.forum_visit = None;
		}
		let forum = forum?;
		if self.auth != AuthState::Authenticated
			|| !self.gateway_connected
			|| !self.read_state.known()
			|| !self.can_view(forum)
		{
			return None;
		}
		let boundary = self.read_state.row(forum);
		let visit = self.forum_visit.get_or_insert(Visit {
			forum,
			boundary,
			acknowledged: false,
		});
		if visit.acknowledged || self.read_state.busy() {
			return None;
		}
		// A forum's latest message is its newest post; loaded posts may be newer still.
		// Until one is known, a later frame may still find it in the first page.
		let latest = self
			.channels
			.iter()
			.filter(|post| post.parent_id == Some(forum) && matches!(post.kind, 11 | 12))
			.map(|post| post.id)
			.chain(self.channel(forum)?.last_message)
			.max()?;
		if let Some(visit) = self.forum_visit.as_mut() {
			visit.acknowledged = true;
		}
		if boundary.flatten().is_some_and(|read| read >= latest) {
			return None;
		}
		Some(self.mark_read_command(forum, latest, false, None))
	}

	pub fn can_load_posts(&self, parent: Id) -> bool {
		// Fixtures ship their own posts; a demo session has nothing to fetch them with.
		!self.demo
			&& self.auth == AuthState::Authenticated
			&& self.gateway_connected
			&& self.is_forum(parent)
			&& self.can_read_history(parent)
	}

	/// Populate unread badges without opening each forum. Share the existing single-page
	/// loader, yielding to an open forum and stopping at its normal 200-post ceiling.
	pub fn request_sidebar_forum_posts(&mut self, guild: Option<Id>) -> Option<Command> {
		if self.posts.sidebar_guild != guild {
			self.posts.sidebar_guild = guild;
			self.posts.sidebar_attempts.clear();
		}
		let guild = guild?;
		if self.posts.loading || self.selected.is_some_and(|id| self.is_forum(id)) {
			return None;
		}
		if let Some(parent) = self.posts.parent
			&& self.channel(parent).and_then(|c| c.guild) == Some(guild)
			&& self.posts.sidebar_attempts.contains_key(&parent)
			&& self.posts.error.is_none()
			&& self.posts.more
			&& self.posts.loaded < model::forum::MAX_POSTS
		{
			return self.request_forum_posts(parent, true);
		}
		let forum = self.channels.iter().find(|channel| {
			channel.guild == Some(guild)
				&& matches!(channel.kind, 15 | 16)
				&& self.can_load_posts(channel.id)
				&& (self.posts.sidebar_attempts.contains_key(&channel.id)
					|| self.posts.sidebar_attempts.len() < model::forum::MAX_POSTS)
				&& self.posts.sidebar_attempts.get(&channel.id) != Some(&channel.last_message)
		})?;
		let (parent, latest) = (forum.id, forum.last_message);
		self.reload_forum_posts(parent);
		let command = self.request_forum_posts(parent, false)?;
		// Failed/empty pages are attempted once per guild visit or new parent activity.
		self.posts.sidebar_attempts.insert(parent, latest);
		Some(command)
	}

	/// Loads the first page of a forum, or the next one when `more` is set.
	pub fn request_forum_posts(&mut self, parent: Id, more: bool) -> Option<Command> {
		if !self.can_load_posts(parent) {
			return None;
		}
		let current = self.posts.parent == Some(parent);
		if self.posts.loading && current {
			return None;
		}
		if more {
			if !current || !self.posts.more || self.posts.loaded >= model::forum::MAX_POSTS {
				return None;
			}
		} else if current
			&& !self.posts.stale
			&& (self.posts.fetched || self.posts.loaded > 0 || self.posts.error.is_some())
		{
			return None;
		}
		let guild = self.channel(parent)?.guild?;
		let offset = if more { self.posts.loaded } else { 0 };
		let restored_cache = if !current {
			self.posts.park_current_forum();
			self.posts.restore_cached_forum(parent)
		} else {
			false
		};
		self.posts.request = self.posts.request.wrapping_add(1);
		self.posts.parent = Some(parent);
		self.posts.loading = true;
		self.posts.error = None;
		self.posts.stale = false;
		if !more {
			// Preserve cached `fetched` / `loaded` / previews when refreshing or reopening a
			// cached forum so Frame 0 displays existing posts with zero skeleton flash.
			if restored_cache || (current && self.posts.fetched) {
				self.posts.refresh_reset = true;
			} else {
				self.posts.loaded = 0;
				self.posts.more = false;
				self.posts.fetched = false;
				self.posts.refresh_reset = false;
			}
		} else {
			self.posts.refresh_reset = false;
		}
		Some(Command::ForumPosts {
			parent,
			guild,
			offset,
			request: self.posts.request,
		})
	}

	/// Re-arms the loader so the next frame of this forum fetches its posts again,
	/// retaining cached previews, summaries, and `fetched` state during the refresh.
	pub fn reload_forum_posts(&mut self, parent: Id) {
		if self.posts.parent == Some(parent) && !self.posts.loading {
			self.posts.stale = true;
			self.posts.loaded = 0;
			self.posts.more = false;
			self.posts.error = None;
		}
	}

	pub fn apply_forum_posts(
		&mut self,
		parent: Id,
		request: u64,
		result: Result<model::forum::Page, Failure>,
	) {
		if let Err(failure) = &result
			&& failure.ends_session()
			&& *failure != Failure::Capacity
		{
			self.fail(*failure);
			return;
		}
		if self.posts.parent != Some(parent) || self.posts.request != request || !self.posts.loading
		{
			return;
		}
		self.posts.loading = false;
		let refresh_reset = std::mem::take(&mut self.posts.refresh_reset);
		let guild = self
			.channel(parent)
			.and_then(|c| c.guild)
			.filter(|_| self.can_load_posts(parent));
		let page = match result {
			Err(failure) => {
				self.posts.error = Some(failure.label());
				return;
			}
			Ok(page) => page,
		};
		let Some(guild) = guild.filter(|guild| page.valid(parent, *guild)) else {
			self.posts.error = Some("The service returned unexpected posts");
			return;
		};
		for (post, starter) in page.previews {
			self.posts.remember_preview(post, starter);
		}
		// Every returned row advances the offset, even one this state already knew.
		let returned = page.threads.len();
		for post in page.threads {
			if let Some(index) = self.channel_index(post.id) {
				let existing = &self.channels[index];
				if existing.parent_id == Some(parent) && existing.guild == Some(guild) {
					let tag_bytes =
						|channel: &Channel| channel.tags.as_ref().map_or(0, |tags| tags.bytes());
					let bytes =
						self.navigation_bytes() - existing.name.capacity() - tag_bytes(existing)
							+ post.name.capacity()
							+ tag_bytes(&post);
					if bytes + self.permissions.bytes() > model::account::MAX_BYTES {
						self.posts.error = Some("Posts exceed the navigation budget");
						self.posts.more = false;
						return;
					}
					let existing = &mut self.channels[index];
					existing.last_message = existing.last_message.max(post.last_message);
					existing.message_count = post.message_count.or(existing.message_count);
					existing.name = post.name;
					existing.tags = post.tags;
					self.set_navigation_bytes(bytes);
				}
				continue;
			}
			let bytes = self.navigation_bytes();
			if self.channels.len() + self.guilds.len() >= MAX_NAV
				|| bytes + post.bytes() + self.permissions.bytes() > model::account::MAX_BYTES
				|| self.channels.try_reserve_exact(1).is_err()
			{
				self.posts.error = Some("Posts exceed the navigation budget");
				self.posts.more = false;
				return;
			}
			self.channels.push(post);
			self.invalidate_navigation();
		}
		self.posts.loaded = if refresh_reset {
			returned
		} else {
			self.posts.loaded.saturating_add(returned)
		};
		self.posts.fetched = true;
		self.posts.more = page.more && returned > 0;
	}

	pub fn can_create_post(&self, parent: Id) -> bool {
		self.posting.pending.is_none() && self.can_post(parent)
	}

	fn can_post(&self, parent: Id) -> bool {
		self.auth == AuthState::Authenticated
			&& self.gateway_connected
			&& self.is_forum(parent)
			&& self.can_view(parent)
			&& self.permission(parent, p::SEND_MESSAGES) == Some(true)
	}

	/// A forum container is not a text channel, so `can_attach` never covers it; the starter
	/// message still needs the container's own attachment permission, including while pending.
	pub fn can_attach_post(&self, parent: Id) -> bool {
		self.can_post(parent) && self.permission(parent, p::ATTACH_FILES) == Some(true)
	}

	pub fn create_post(&mut self, parent: Id, title: &str, content: &str) -> Option<Command> {
		self.create_post_with_attachments(parent, title, content, &[], &[])
	}

	/// Create one post, optionally with files staged for its starter message.
	pub fn create_post_with_attachments(
		&mut self,
		parent: Id,
		title: &str,
		content: &str,
		filenames: &[&str],
		tags: &[Id],
	) -> Option<Command> {
		let title = title.trim();
		let content = model::message_options::starter(content);
		if !self.can_create_post(parent)
			|| title.is_empty()
			|| title.chars().count() > MAX_TITLE
			|| !model::message_options::valid(content, self.content_limit(), !filenames.is_empty())
		{
			return None;
		}
		if !filenames.is_empty() && !self.can_attach_post(parent) {
			return None;
		}
		if filenames.len() > crate::MAX_ATTACHMENTS
			|| filenames.iter().any(|name| {
				name.trim().is_empty()
					|| name.len() > 256
					|| matches!(*name, "." | "..")
					|| name
						.chars()
						.any(|c| c.is_control() || matches!(c, '/' | '\\' | ':'))
			}) {
			self.posting.error = Some("Attachment filename is invalid or too long");
			return None;
		}
		let offered = self.forum_tags(parent);
		if tags.len() > model::forum::MAX_APPLIED_TAGS
			|| tags.iter().enumerate().any(|(i, id)| {
				tags[..i].contains(id)
					|| !offered
						.iter()
						.any(|tag| tag.id == *id && self.can_apply_tag(parent, tag))
			}) {
			self.posting.error = Some("Choose up to 5 tags this forum offers");
			return None;
		}
		if tags.is_empty() && self.forum_requires_tag(parent) {
			self.posting.error = Some("This forum requires at least one tag");
			return None;
		}
		let guild = self.channel(parent)?.guild?;
		self.posting.request = self.posting.request.wrapping_add(1);
		self.posting.pending = Some((parent, self.posting.request));
		self.posting.error = None;
		Some(Command::CreatePost {
			parent,
			guild,
			title: title.to_owned(),
			content: content.to_owned(),
			attachments: filenames.iter().map(|name| (*name).to_owned()).collect(),
			tags: tags.to_vec(),
			request: self.posting.request,
		})
	}

	pub fn apply_post(&mut self, parent: Id, request: u64, result: Result<Channel, Failure>) {
		if self.posting.pending != Some((parent, request)) {
			return;
		}
		self.posting.pending = None;
		let guild = self.channel(parent).and_then(|c| c.guild);
		let post = match result {
			Err(failure) if failure.ends_session() && failure != Failure::Capacity => {
				self.fail(failure);
				return;
			}
			Err(failure) => {
				self.posting.error = Some(failure.label());
				return;
			}
			Ok(post) => post,
		};
		if guild.is_none()
			|| post.id.0 == 0
			|| post.kind != 11
			|| post.parent_id != Some(parent)
			|| post.guild != guild
			|| post.name.len() > 512
		{
			self.posting.error = Some("The service returned an unexpected post");
			return;
		}
		let post_id = post.id;
		if let Some(index) = self.channel_index(post_id) {
			let existing = &self.channels[index];
			if existing.parent_id != post.parent_id || existing.guild != post.guild {
				self.posting.error = Some("Post conflicts with current navigation");
				return;
			}
			let tag_bytes =
				|channel: &Channel| channel.tags.as_ref().map_or(0, |tags| tags.bytes());
			let bytes = self.navigation_bytes() - tag_bytes(existing) + tag_bytes(&post);
			if bytes + self.permissions.bytes() > model::account::MAX_BYTES {
				self.posting.error = Some("Post exceeds the navigation budget");
				return;
			}
			let existing = &mut self.channels[index];
			existing.message_count = post.message_count.or(existing.message_count);
			existing.tags = post.tags;
			self.set_navigation_bytes(bytes);
		} else {
			let bytes = self.navigation_bytes();
			if self.channels.len() + self.guilds.len() >= MAX_NAV
				|| bytes + post.bytes() + self.permissions.bytes() > model::account::MAX_BYTES
				|| self.channels.try_reserve_exact(1).is_err()
			{
				self.posting.error = Some("Post exceeds the navigation budget");
				return;
			}
			self.channels.push(post);
			self.invalidate_navigation();
		}
		self.posting.created = Some(post_id);
	}

	pub fn forum_search_state(&self) -> &ForumSearch {
		&self.forum_search
	}

	pub fn clear_forum_search(&mut self) {
		self.forum_search.clear();
	}

	pub fn search_forum_threads(
		&mut self,
		parent: Id,
		query: &str,
		archived: Option<bool>,
		more: bool,
	) -> Option<Command> {
		let trimmed = query.trim();
		if trimmed.is_empty()
			|| trimmed.chars().count() > MAX_TITLE
			|| trimmed.len() > 400
			|| trimmed.chars().any(char::is_control)
			|| !self.can_load_posts(parent)
		{
			return None;
		}
		let guild = self.channel(parent)?.guild?;
		let offset = if more {
			if self.forum_search.parent != Some(parent)
				|| self.forum_search.query != trimmed
				|| self.forum_search.archived != archived
				|| self.forum_search.loading
				|| !self.forum_search.more
				|| self.forum_search.offset >= model::forum::MAX_POSTS
			{
				return None;
			}
			self.forum_search.offset
		} else {
			0
		};
		self.forum_search.request = self.forum_search.request.wrapping_add(1);
		let request = self.forum_search.request;
		self.forum_search.parent = Some(parent);
		if !more {
			self.forum_search.query = trimmed.to_owned();
			self.forum_search.archived = archived;
			self.forum_search.threads.clear();
			self.forum_search.previews.clear();
			self.forum_search.offset = 0;
			self.forum_search.more = false;
		}
		self.forum_search.loading = true;
		self.forum_search.error = None;
		Some(Command::ForumSearch {
			parent,
			guild,
			query: trimmed.to_owned(),
			archived,
			offset,
			request,
		})
	}

	pub(crate) fn apply_forum_search(
		&mut self,
		parent: Id,
		request: u64,
		result: Result<model::forum::Page, Failure>,
	) {
		if let Err(failure) = &result
			&& failure.ends_session()
			&& *failure != Failure::Capacity
		{
			self.fail(*failure);
			return;
		}
		if self.forum_search.parent != Some(parent)
			|| self.forum_search.request != request
			|| !self.forum_search.loading
		{
			return;
		}
		self.forum_search.loading = false;
		let page = match result {
			Ok(page) => page,
			Err(failure) => {
				self.forum_search.error = Some(failure.label());
				return;
			}
		};
		let Some(guild) = self.channel(parent).and_then(|c| c.guild) else {
			return;
		};
		if !page.valid(parent, guild) {
			self.forum_search.error = Some("The service returned unexpected search results");
			return;
		}
		let returned = page.threads.len();
		for thread in page.threads {
			if self.forum_search.threads.len() >= model::forum::MAX_POSTS {
				break;
			}
			if !self
				.forum_search
				.threads
				.iter()
				.any(|existing| existing.id == thread.id)
			{
				self.forum_search.threads.push(thread);
			}
		}
		for (id, starter) in page.previews {
			if self.forum_search.previews.len() >= model::forum::MAX_POSTS {
				break;
			}
			if !self
				.forum_search
				.previews
				.iter()
				.any(|(known, _)| *known == id)
			{
				self.forum_search.previews.push((id, starter));
			}
		}
		self.forum_search.offset = self.forum_search.offset.saturating_add(returned);
		self.forum_search.more =
			page.more && returned > 0 && self.forum_search.offset < model::forum::MAX_POSTS;
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Envelope, Event, MAX_CONTENT};

	fn channel(id: u64, parent: Option<Id>, kind: u8) -> Channel {
		Channel {
			user_limit: None,
			slowmode: 0,
			topic: None,
			owner_id: None,
			nsfw: false,
			id: Id(id),
			guild: Some(Id(1)),
			parent_id: parent,
			kind,
			name: "Synthetic".into(),
			position: 0,
			recipients: vec![],
			last_message: None,
			icon: None,
			member_list_id: None,
			tags: None,
			message_count: Some(3),
		}
	}
	fn state() -> State {
		let mut state = State {
			auth: AuthState::Authenticated,
			gateway_connected: true,
			user: Some(model::User {
				primary_guild: None,
				cosmetics: None,
				id: Id(2),
				name: "Synthetic".into(),
				avatar: None,
				webhook: false,
				kind: Default::default(),
				discriminator: 0,
			}),
			guilds: vec![model::Guild {
				banner: None,
				default_message_notifications: None,
				stickers: None,
				emojis: None,
				id: Id(1),
				name: "Synthetic".into(),
				icon: None,
			}],
			channels: vec![
				channel(10, None, 0),
				channel(20, None, 15),
				channel(21, Some(Id(20)), 11),
				channel(22, Some(Id(20)), 11),
			],
			..State::default()
		};
		state.channels[3].last_message = Some(Id(500));
		crate::tests::grant_permissions(&mut state);
		state
	}

	#[test]
	fn forum_visit_acknowledges_once_a_post_is_known_and_keeps_its_card_boundary() {
		let mut state = state();
		state
			.apply_read_state(crate::read_state::Event::Snapshot {
				entries: Some(vec![(Id(20), Some(Id(1)), 0)]),
				version: None,
				partial: false,
			})
			.unwrap();
		let posts = state.channels.split_off(2);
		state.invalidate_navigation();
		state.selected = Some(Id(20));
		assert!(
			state.prepare_forum_visit_read().is_none(),
			"nothing to acknowledge before the first page"
		);
		state.channels.extend(posts);
		state.invalidate_navigation();
		assert!(state.forum_unread(Id(20)));
		let Some(Command::MarkRead {
			channel: Id(20),
			message: Id(22),
			request,
			..
		}) = state.prepare_forum_visit_read()
		else {
			panic!("the first page's newest post is acknowledged in the same visit");
		};
		state
			.apply_read_state(crate::read_state::Event::Result {
				channel: Id(20),
				message: Id(22),
				request,
				result: Ok(()),
			})
			.unwrap();
		assert!(!state.forum_unread(Id(20)));
		assert!(
			state.post_unread(state.channel(Id(21)).unwrap()),
			"cards keep the boundary from before the visit"
		);
		assert!(state.prepare_forum_visit_read().is_none());
		state.selected = Some(Id(10));
		assert!(state.prepare_forum_visit_read().is_none());
		assert!(!state.post_unread(state.channel(Id(21)).unwrap()));
	}

	#[test]
	fn an_empty_first_forum_page_is_not_refetched_every_frame() {
		let mut state = state();
		state.request_forum_posts(Id(20), false).unwrap();
		let request = state.posts.request;
		state.apply_forum_posts(
			Id(20),
			request,
			Ok(model::forum::Page {
				threads: Vec::new(),
				more: false,
				previews: Vec::new(),
			}),
		);
		assert!(state.request_forum_posts(Id(20), false).is_none());
		state.reload_forum_posts(Id(20));
		assert!(state.request_forum_posts(Id(20), false).is_some());
	}

	#[test]
	fn header_reload_refreshes_forum_posts_without_leaving_the_channel() {
		for kind in [15, 16] {
			let mut state = state();
			state.channels[1].kind = kind;
			assert!(state.select(Id(20)).is_none());
			state.request_forum_posts(Id(20), false).unwrap();
			let previous = state.posts.request;
			state.apply_forum_posts(
				Id(20),
				previous,
				Ok(model::forum::Page {
					threads: vec![channel(21, Some(Id(20)), 11)],
					more: true,
					previews: Vec::new(),
				}),
			);
			assert!(matches!(
				state.history(None),
				Command::ForumPosts { parent: Id(20), offset: 0, request, .. }
					if request > previous
			));
			assert_eq!(state.selected, Some(Id(20)));
			assert_eq!(state.freshness, model::Freshness::Fresh);
			assert!(!state.history_pending);
			assert!(state.posts.loading);
			let request = state.posts.request;
			assert!(matches!(state.history(None), Command::CancelSearch));
			assert_eq!(state.posts.request, request);
			assert_eq!(state.selected, Some(Id(20)));
			assert!(matches!(
				state.select(Id(21)),
				Some(Command::History {
					channel: Id(21),
					..
				})
			));
		}
	}

	#[test]
	fn forum_title_replacement_updates_budget_and_preserves_original_when_full() {
		let mut state = state();
		let before = state.navigation_bytes();
		let previous_capacity = state.channel(Id(21)).unwrap().name.capacity();
		state.request_forum_posts(Id(20), false).unwrap();
		let mut post = channel(21, Some(Id(20)), 11);
		post.name = "Longer synthetic title".into();
		let expected = before - previous_capacity + post.name.capacity();
		state.apply_forum_posts(
			Id(20),
			state.posts.request,
			Ok(model::forum::Page {
				threads: vec![post],
				more: false,
				previews: Vec::new(),
			}),
		);
		assert_eq!(state.navigation_bytes(), expected);
		state.guilds[0].name = String::with_capacity(
			model::account::MAX_BYTES - expected - state.permissions.bytes()
				+ state.guilds[0].name.capacity()
				- 32,
		);
		state.invalidate_navigation();
		let original = state.channel(Id(21)).unwrap().clone();
		state.reload_forum_posts(Id(20));
		state.request_forum_posts(Id(20), false).unwrap();
		let mut post = original.clone();
		post.name = "x".repeat(128);
		post.last_message = Some(Id(900));
		state.apply_forum_posts(
			Id(20),
			state.posts.request,
			Ok(model::forum::Page {
				threads: vec![post],
				more: true,
				previews: Vec::new(),
			}),
		);
		assert!(state.channel(Id(21)) == Some(&original));
		assert_eq!(
			state.posts.error,
			Some("Posts exceed the navigation budget")
		);
		assert!(!state.posts.more && !state.posts.loading);
		assert!(state.navigation_bytes() + state.permissions.bytes() <= model::account::MAX_BYTES);
	}

	#[test]
	fn forum_posts_load_on_demand_page_forward_and_reload_after_a_sync() {
		{
			let mut state = state();
			// Only joined posts arrive over the gateway, so the list fetches the rest.
			let Some(Command::ForumPosts {
				parent: Id(20),
				guild: Id(1),
				offset: 0,
				request,
			}) = state.request_forum_posts(Id(20), false)
			else {
				panic!("the first page should be requested");
			};
			assert!(state.request_forum_posts(Id(20), false).is_none());
			assert!(state.request_forum_posts(Id(20), true).is_none());
			let page = |ids: &[u64], more| model::forum::Page {
				threads: ids
					.iter()
					.map(|id| channel(*id, Some(Id(20)), 11))
					.collect(),
				more,
				previews: Vec::new(),
			};
			// A stale reply for another request is ignored.
			state.apply_forum_posts(Id(20), request.wrapping_sub(1), Ok(page(&[30], false)));
			assert!(state.channels.iter().all(|c| c.id != Id(30)));
			state.apply_forum_posts(Id(20), request, Ok(page(&[23, 21], true)));
			let posts: Vec<_> = state.forum_posts(Id(20)).iter().map(|c| c.id).collect();
			assert_eq!(posts, vec![Id(22), Id(23), Id(21)]);
			assert_eq!(state.posts.loaded, 2);
			let Some(Command::ForumPosts { offset: 2, .. }) =
				state.request_forum_posts(Id(20), true)
			else {
				panic!("the next page continues from the loaded count");
			};
			state.apply_forum_posts(Id(20), state.posts.request, Ok(page(&[], false)));
			assert!(!state.posts.more && state.posts.error.is_none());
			assert!(state.request_forum_posts(Id(20), true).is_none());
			// A page scoped to another parent or guild never reaches navigation.
			state.reload_forum_posts(Id(20));
			let request = match state.request_forum_posts(Id(20), false) {
				Some(Command::ForumPosts { request, .. }) => request,
				_ => panic!("a reloaded forum fetches again"),
			};
			let mut foreign = page(&[31], false);
			foreign.threads[0].guild = Some(Id(7));
			state.apply_forum_posts(Id(20), request, Ok(foreign));
			assert_eq!(
				state.posts.error,
				Some("The service returned unexpected posts")
			);
			assert!(state.channels.iter().all(|c| c.id != Id(31)));
			// A failure surfaces once and only a retry clears it.
			state.reload_forum_posts(Id(20));
			let request = match state.request_forum_posts(Id(20), false) {
				Some(Command::ForumPosts { request, .. }) => request,
				_ => panic!("a reloaded forum fetches again"),
			};
			state.apply_forum_posts(Id(20), request, Err(Failure::Capacity));
			assert!(state.posts.error.is_some() && !state.posts.loading);
			assert!(state.request_forum_posts(Id(20), false).is_none());
			// A thread snapshot replaces this scope, so the fetched page must be taken again.
			state
				.apply_threads_sync(Id(1), Some(vec![Id(20)]), vec![], vec![])
				.unwrap();
			assert!(state.posts.error.is_none() && state.posts.loaded == 0);
			assert!(matches!(
				state.request_forum_posts(Id(20), false),
				Some(Command::ForumPosts { offset: 0, .. })
			));
			// A disconnected session asks for nothing.
			state.gateway_connected = false;
			state.posts = Posts::default();
			assert!(!state.can_load_posts(Id(20)));
			assert!(state.request_forum_posts(Id(20), false).is_none());
		}
		{
			let mut state = state();
			assert!(state.select(Id(20)).is_none());
			assert_eq!(state.selected, Some(Id(20)));
			assert!(!state.history_pending);
			let posts: Vec<_> = state.forum_posts(Id(20)).iter().map(|c| c.id).collect();
			assert_eq!(posts, vec![Id(22), Id(21)]);
			let message = model::Message {
				poll: None,
				sticker_items: Vec::new(),
				reactions: Some(vec![]),
				id: Id(600),
				channel: Id(21),
				author: state.user.clone().unwrap(),
				content: "Synthetic reply".into(),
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
				components: vec![],
				application_id: None,
				flags: 0,
				ephemeral: false,
				loading: false,
				tts: false,
				extra_content: Default::default(),
				embeds: vec![],
				attachments: vec![],
				author_nick: None,
				author_roles: vec![],
				mention_roles: vec![],
				mention_everyone: false,
				suppress_notifications: false,
				mentions: Vec::new(),
				embeds_suppressed: false,
			};
			state.apply(Envelope {
				generation: state.generation,
				event: Event::Message(message),
			});
			let post = state.channels.iter().find(|c| c.id == Id(21)).unwrap();
			assert_eq!(post.message_count, Some(4));
			assert_eq!(post.last_message, Some(Id(600)));
			assert_eq!(state.forum_posts(Id(20))[0].id, Id(21));
		}
	}

	#[test]
	fn posts_are_created_once_validated_and_opened_by_the_ui() {
		let mut state = state();
		assert!(state.create_post(Id(10), "Title", "Body").is_none());
		assert!(state.create_post(Id(20), "", "Body").is_none());
		assert!(state.create_post(Id(20), "Title", " ").is_none());
		assert!(state.create_post(Id(20), "Title", "@silent ").is_none());
		assert!(state.posting.pending.is_none());
		let formatted = "@silent\n    code\n  ";
		let quiet = state.create_post(Id(20), "Title", formatted).unwrap();
		assert!(matches!(&quiet, Command::CreatePost { content, .. } if content == formatted));
		state.command_rejected(quiet);
		let full = format!("@silent {}", "x".repeat(MAX_CONTENT));
		let quiet = state.create_post(Id(20), "Title", &full).unwrap();
		assert!(matches!(&quiet, Command::CreatePost { content, .. } if content == &full));
		state.command_rejected(quiet);
		assert!(
			state
				.create_post(
					Id(20),
					"Title",
					&format!("@silent {}", "x".repeat(MAX_CONTENT + 1))
				)
				.is_none()
		);
		let Some(Command::CreatePost { request, .. }) =
			state.create_post(Id(20), " Title ", "Body")
		else {
			panic!("forum post command expected");
		};
		assert!(!state.can_create_post(Id(20)), "One post at a time");
		state.apply_post(
			Id(20),
			request.wrapping_add(1),
			Ok(channel(30, Some(Id(20)), 11)),
		);
		assert!(state.posting.pending.is_some());
		state.apply_post(Id(20), request, Ok(channel(30, Some(Id(10)), 11)));
		assert!(state.posting.error.is_some());
		assert!(state.channels.iter().all(|c| c.id != Id(30)));
		let Some(Command::CreatePost { request, .. }) = state.create_post(Id(20), "Title", "Body")
		else {
			panic!("forum post command expected");
		};
		state.apply_post(Id(20), request, Ok(channel(30, Some(Id(20)), 11)));
		assert_eq!(state.posting.created.take(), Some(Id(30)));
		assert!(state.channels.iter().any(|c| c.id == Id(30)));
		assert!(state.select(Id(30)).is_some());
		let command = state.create_post(Id(20), "Title", "Body").unwrap();
		state.command_rejected(command);
		assert!(state.posting.pending.is_none());
		assert!(state.posting.error.is_some());
		// Updating an existing post via apply_post must keep navigation_bytes in sync and enforce MAX_BYTES.
		let Some(Command::CreatePost { request, .. }) = state.create_post(Id(20), "Title", "Body")
		else {
			panic!("forum post command expected");
		};
		let _ = state.navigation_bytes();
		let mut tagged = channel(30, Some(Id(20)), 11);
		tagged.tags = Some(Box::new(model::forum::Tags {
			applied: vec![Id(1), Id(2)],
			..Default::default()
		}));
		state.apply_post(Id(20), request, Ok(tagged.clone()));
		assert!(state.posting.error.is_none());
		assert_eq!(
			state
				.channel(Id(30))
				.unwrap()
				.tags
				.as_ref()
				.unwrap()
				.applied,
			vec![Id(1), Id(2)]
		);
		let cached = state.navigation_bytes();
		state.invalidate_navigation();
		assert_eq!(cached, state.navigation_bytes());
		// Oversized tags on an existing post must be rejected instead of bypassing MAX_BYTES.
		let Some(Command::CreatePost { request, .. }) = state.create_post(Id(20), "Title", "Body")
		else {
			panic!("forum post command expected");
		};
		let mut oversized = channel(30, Some(Id(20)), 11);
		oversized.tags = Some(Box::new(model::forum::Tags {
			applied: Vec::with_capacity(model::account::MAX_BYTES / size_of::<Id>() + 1),
			..Default::default()
		}));
		state.apply_post(Id(20), request, Ok(oversized));
		assert!(state.posting.error.is_some());
	}
}
