use crate::{
	Command, State,
	auth::{AuthState, Failure},
};
use model::{Freshness, Id, SearchHit, SearchPage};
use std::collections::VecDeque;

const MAX_PINS_CACHE_CHANNELS: usize = 8;
const MAX_PINS_CACHE_BYTES: usize = MAX_PINS_CACHE_CHANNELS * model::MAX_SEARCH_BYTES;

fn clone_search_page(page: &SearchPage) -> SearchPage {
	SearchPage {
		hits: page
			.hits
			.iter()
			.map(|hit| SearchHit {
				id: hit.id,
				channel: hit.channel,
				author: hit.author.clone(),
				mentions: hit.mentions.clone(),
				excerpt: hit.excerpt.clone(),
				attachments: hit.attachments.clone(),
				embeds: hit.embeds.clone(),
			})
			.collect(),
		total: page.total,
		partial: page.partial,
		pin_cursor: page.pin_cursor,
	}
}

struct CachedPins {
	channel: Id,
	page: SearchPage,
	bytes: usize,
}

/// Bounded per-channel LRU cache of recent pinned-message pages (max 8 channels / 2 MiB).
#[derive(Default)]
pub struct PinsCache {
	entries: VecDeque<CachedPins>,
	bytes: usize,
}

impl PinsCache {
	pub fn len(&self) -> usize {
		self.entries.len()
	}
	pub fn is_empty(&self) -> bool {
		self.entries.is_empty()
	}
	pub fn bytes(&self) -> usize {
		self.bytes
	}
	pub(crate) fn clear(&mut self) {
		self.entries.clear();
		self.bytes = 0;
	}
	pub(crate) fn remove(&mut self, channel: Id) {
		if let Some(index) = self
			.entries
			.iter()
			.position(|entry| entry.channel == channel)
			&& let Some(removed) = self.entries.remove(index)
		{
			self.bytes = self.bytes.saturating_sub(removed.bytes);
		}
	}
	pub(crate) fn get_cloned(&mut self, channel: Id) -> Option<SearchPage> {
		let index = self
			.entries
			.iter()
			.position(|entry| entry.channel == channel)?;
		let entry = self.entries.remove(index)?;
		let page = clone_search_page(&entry.page);
		self.entries.push_back(entry);
		Some(page)
	}
	pub(crate) fn put(&mut self, channel: Id, page: SearchPage) {
		self.remove(channel);
		let entry_bytes = size_of::<CachedPins>().saturating_add(page.bytes());
		if entry_bytes > MAX_PINS_CACHE_BYTES {
			return;
		}
		self.bytes = self.bytes.saturating_add(entry_bytes);
		self.entries.push_back(CachedPins {
			channel,
			page,
			bytes: entry_bytes,
		});
		while self.entries.len() > MAX_PINS_CACHE_CHANNELS || self.bytes > MAX_PINS_CACHE_BYTES {
			let Some(evicted) = self.entries.pop_front() else {
				break;
			};
			self.bytes = self.bytes.saturating_sub(evicted.bytes);
		}
	}
}

pub struct SearchView {
	pub pins: bool,
	/// Conversation the search was started from; results route back to it.
	pub channel: Id,
	/// Server-wide text searches keep their results while the selection stays in this server.
	pub guild: Option<Id>,
	/// True when searching across all DMs (`GET /users/@me/messages/search`).
	pub global_dm: bool,
	pub query: String,
	pub before: Option<Id>,
	/// Discord sorts the whole result set oldest first; later pages keep this order.
	pub oldest: bool,
	/// Sort mode (`Newest`, `Oldest`, or `Relevant`).
	pub sort: model::SearchSort,
	pub offset: u32,
	/// Retained during navigation and failures without retaining previous result pages.
	pub total: Option<u64>,
	pub pin_before: Option<i128>,
	pub request: u64,
	pub loading: bool,
	pub error: Option<&'static str>,
	pub page: Option<SearchPage>,
}
impl SearchView {
	pub fn page_count(&self) -> u32 {
		self.total
			.unwrap_or(0)
			.div_ceil(model::SEARCH_PAGE_SIZE as u64)
			.clamp(
				1,
				u64::from(model::MAX_SEARCH_OFFSET) / model::SEARCH_PAGE_SIZE as u64 + 1,
			) as u32
	}
}
pub enum Outcome {
	Page(SearchPage),
	Pins(SearchPage),
	Indexing,
}
impl State {
	pub fn can_search(&self) -> bool {
		self.auth == AuthState::Authenticated
			&& self.gateway_connected
			&& self.freshness != Freshness::Unavailable
			&& self
				.selected
				.and_then(|id| self.channel(id))
				.is_some_and(|c| c.supports_text() && self.can_read_history(c.id))
	}
	pub fn request_search(&mut self, query: String, before: Option<Id>) -> Option<Command> {
		let sort = model::SearchSort::from_oldest(self.search_oldest);
		self.request_search_with(query, before, sort, false)
	}
	pub fn request_search_sorted(
		&mut self,
		query: String,
		before: Option<Id>,
		sort: model::SearchSort,
	) -> Option<Command> {
		self.request_search_with(query, before, sort, false)
	}
	/// Searches across all DM/Group DM conversations (`GET /users/@me/messages/search`).
	pub fn request_dm_search(&mut self, query: String, sort: model::SearchSort) -> Option<Command> {
		if self.auth != AuthState::Authenticated
			|| !self.gateway_connected
			|| self.freshness == Freshness::Unavailable
			|| !model::valid_search_query(&query)
		{
			return None;
		}
		let channel = self
			.selected
			.or_else(|| self.channels.first().map(|c| c.id))
			.unwrap_or(Id(0));
		self.search_request = self.search_request.wrapping_add(1);
		self.archives = None;
		let oldest = sort.is_oldest();
		self.search = Some(SearchView {
			pins: false,
			channel,
			guild: None,
			global_dm: true,
			query: query.clone(),
			before: None,
			oldest,
			sort,
			offset: 0,
			total: None,
			pin_before: None,
			request: self.search_request,
			loading: true,
			error: None,
			page: None,
		});
		Some(Command::Search {
			channel,
			guild: None,
			global_dm: true,
			query,
			before: None,
			offset: 0,
			oldest,
			sort,
			request: self.search_request,
		})
	}
	fn request_search_with(
		&mut self,
		query: String,
		before: Option<Id>,
		sort: model::SearchSort,
		global_dm: bool,
	) -> Option<Command> {
		if !self.can_search() || !model::valid_search_query(&query) {
			return None;
		}
		let channel = self.channel(self.selected?)?;
		let (channel, guild) = (channel.id, if global_dm { None } else { channel.guild });
		let oldest = sort.is_oldest();
		if before.is_some()
			&& !self.search.as_ref().is_some_and(|s| {
				!s.pins
					&& s.channel == channel
					&& s.query == query
					&& !s.loading && s.page.as_ref().and_then(|p| p.hits.last()).map(|h| h.id) == before
			}) {
			return None;
		}
		self.search_request = self.search_request.wrapping_add(1);
		self.archives = None;
		// Retain previous search results in the same scope during refresh to avoid skeleton flashes.
		let (retained_page, retained_total) = if before.is_none()
			&& let Some(prev) = self.search.take()
			&& !prev.pins
			&& prev.global_dm == global_dm
			&& (prev.channel == channel || (guild.is_some() && prev.guild == guild))
		{
			let total = (prev.query == query).then_some(prev.total).flatten();
			(prev.page, total)
		} else {
			(None, None)
		};
		self.search = Some(SearchView {
			pins: false,
			channel,
			guild,
			global_dm,
			query: query.clone(),
			before,
			oldest,
			sort,
			offset: 0,
			total: retained_total,
			pin_before: None,
			request: self.search_request,
			loading: true,
			error: None,
			page: retained_page,
		});
		Some(Command::Search {
			channel,
			guild,
			global_dm,
			query,
			before,
			offset: 0,
			oldest,
			sort,
			request: self.search_request,
		})
	}
	/// Select a zero-based page within the original query and cursor scope.
	pub fn request_search_page(&mut self, page: u32) -> Option<Command> {
		if !self.can_search() {
			return None;
		}
		let view = self.search.as_ref()?;
		if view.pins || view.loading || !self.search_in_scope(view) || page >= view.page_count() {
			return None;
		}
		let offset = page.checked_mul(model::SEARCH_PAGE_SIZE as u32)?;
		if offset > model::MAX_SEARCH_OFFSET {
			return None;
		}
		let guild = view.guild;
		let global_dm = view.global_dm;
		let sort = view.sort;
		self.search_request = self.search_request.wrapping_add(1);
		self.archives = None;
		let view = self.search.as_mut()?;
		view.offset = offset;
		view.request = self.search_request;
		view.loading = true;
		view.error = None;
		// Retain previous page while fetching the newly requested page in the background.
		Some(Command::Search {
			channel: view.channel,
			guild,
			global_dm,
			query: view.query.clone(),
			before: view.before,
			offset,
			oldest: view.oldest,
			sort,
			request: view.request,
		})
	}
	pub fn request_pins(&mut self) -> Option<Command> {
		self.request_pins_page(None)
	}
	pub fn request_older_pins(&mut self) -> Option<Command> {
		let view = self.search.as_ref()?;
		if !view.pins || view.loading || Some(view.channel) != self.selected {
			return None;
		}
		let before = if view.error.is_some() {
			view.pin_before?
		} else {
			view.page.as_ref()?.pin_cursor?
		};
		self.request_pins_page(Some(before))
	}
	fn request_pins_page(&mut self, before: Option<i128>) -> Option<Command> {
		if !self.can_search() {
			return None;
		}
		let channel = self.selected?;
		self.search_request = self.search_request.wrapping_add(1);
		self.archives = None;
		// Retain previous/cached first-page pins while refreshing; older cursor pagination loads fresh.
		let retained_page = if before.is_none() {
			self.search
				.take()
				.filter(|prev| prev.pins && prev.channel == channel && prev.pin_before.is_none())
				.and_then(|prev| prev.page)
				.or_else(|| self.pins_cache.get_cloned(channel))
		} else {
			None
		};
		self.search = Some(SearchView {
			pins: true,
			channel,
			guild: None,
			global_dm: false,
			query: String::new(),
			before: None,
			oldest: false,
			sort: model::SearchSort::Newest,
			offset: 0,
			total: None,
			pin_before: before,
			request: self.search_request,
			loading: true,
			error: None,
			page: retained_page,
		});
		Some(Command::Pins {
			channel,
			before,
			request: self.search_request,
		})
	}
	pub fn clear_search(&mut self) -> Command {
		self.search_request = self.search_request.wrapping_add(1);
		self.search = None;
		self.archives = None;
		Command::CancelSearch
	}
	pub fn apply_search(&mut self, channel: Id, request: u64, result: Result<Outcome, Failure>) {
		if let Err(f) = &result
			&& f.ends_session()
			&& *f != Failure::Capacity
		{
			self.fail(*f);
			return;
		}
		if !self
			.search
			.as_ref()
			.is_some_and(|view| view.global_dm || (self.can_search() && self.search_in_scope(view)))
		{
			return;
		}
		let Some(view) = self
			.search
			.as_mut()
			.filter(|s| s.channel == channel && s.request == request && s.loading)
		else {
			return;
		};
		view.loading = false;
		let scope = (view.guild.is_none() && !view.global_dm).then_some(channel);
		match result {
			Ok(Outcome::Page(page))
				if !view.pins && page.valid_for_sort(scope, view.before, view.sort) =>
			{
				view.total = Some(page.total);
				view.page = Some(page);
				view.error = None;
			}
			Ok(Outcome::Pins(page))
				if view.pins
					&& page.valid_pins(channel)
					&& page.partial == page.pin_cursor.is_some()
					&& page.pin_cursor.is_none_or(|cursor| {
						!page.hits.is_empty() && view.pin_before.is_none_or(|b| cursor < b)
					}) =>
			{
				let is_first = view.pin_before.is_none();
				self.message_actions
					.reconcile_pins(channel, &page, is_first);
				if is_first {
					self.pins_cache.put(channel, clone_search_page(&page));
				}
				view.page = Some(page);
				view.error = None;
				if self.selected == Some(channel) {
					self.bump_timeline_revision();
				}
			}
			Ok(Outcome::Indexing) if !view.pins => {
				view.error = Some("Discord is indexing this conversation. Try Search again later.")
			}
			Ok(_) => view.error = Some("Message results were invalid or too large"),
			Err(f) => view.error = Some(f.label()),
		}
	}
	/// Server-wide and global DM results stay valid across channel switches inside their scope.
	fn search_in_scope(&self, view: &SearchView) -> bool {
		view.global_dm
			|| Some(view.channel) == self.selected
			|| view.guild.is_some_and(|guild| {
				!view.pins
					&& self
						.selected
						.and_then(|id| self.channel(id))
						.is_some_and(|channel| channel.guild == Some(guild))
			})
	}
	pub fn open_search_hit(&mut self, message: Id) -> Option<Command> {
		if !self.can_search() {
			return None;
		}
		let view = self.search.as_ref()?;
		if !self.search_in_scope(view) {
			return None;
		}
		let channel = view
			.page
			.as_ref()?
			.hits
			.iter()
			.find(|h| h.id == message)?
			.channel;
		if Some(channel) == self.selected {
			return self.open_target_window(message);
		}
		let guild = view.guild?;
		// Opening another channel clears search; keep the results beside it like Discord does.
		let view = self.search.take();
		let result = self.open_chat_link(Some(guild), channel, Some(message));
		self.search = view;
		result.unwrap_or_else(|status| {
			self.status = status;
			None
		})
	}
}
