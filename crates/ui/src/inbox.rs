//! Global Inbox popout (`Unreads` / `Mentions` / `Saved`) and bounded message bookmarks state.
use crate::{design, icons};
use client_core::{Command, State};
use egui::{Color32, RichText};
use model::{
	Id, MessageBookmark,
	bookmarks::{MAX_BOOKMARKS, MAX_NOTE_BYTES, enforce_bookmark_bounds, sanitize_utf8_in_place},
};
use std::collections::BTreeSet;

const POPOUT_WIDTH: f32 = 440.0;
const MAX_MENTION_ITEMS: usize = 200;
const MAX_PENDING_MUTATIONS: usize = 256;
const MAX_SEARCH_QUERY_BYTES: usize = 128;

/// Active tab inside the Global Inbox popout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InboxTab {
	#[default]
	Unreads,
	Mentions,
	Saved,
}

impl InboxTab {
	pub const ALL: [Self; 3] = [Self::Unreads, Self::Mentions, Self::Saved];

	pub const fn label(self) -> &'static str {
		match self {
			Self::Unreads => "Unreads",
			Self::Mentions => "Mentions",
			Self::Saved => "Saved",
		}
	}
}

/// Pending persistence mutation produced by local bookmark changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BookmarkMutation {
	Upsert(MessageBookmark),
	Remove(Id),
}

/// Navigation target requested from an Inbox row or Jump action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InboxNavigation {
	pub guild_id: Option<Id>,
	pub channel_id: Id,
	pub message_id: Option<Id>,
}

/// Snapshot of an unread channel or DM displayed in the `Unreads` tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnreadEntry {
	pub channel_id: Id,
	pub guild_id: Option<Id>,
	pub channel_name: String,
	pub guild_name: Option<String>,
	pub preview: Option<String>,
	pub mention_count: u32,
	pub unread_count: u32,
	pub activity: Id,
	pub can_mark_read: bool,
}

/// Snapshot of a loaded message mentioning the current account for the `Mentions` tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MentionEntry {
	pub message_id: Id,
	pub channel_id: Id,
	pub guild_id: Option<Id>,
	pub author_name: String,
	pub channel_label: String,
	pub excerpt: String,
	pub everyone: bool,
}

/// Returns `(unread_channel_count, total_mention_count)` across visible channels and DMs.
pub fn unread_summary(state: &State) -> (usize, u32) {
	let mut channels = 0usize;
	let mut mentions = 0u32;
	for channel in &state.channels {
		if !is_inbox_channel(state, channel) {
			continue;
		}
		let mention_count = state.mention_count(channel.id);
		let unread_count = state.unread_count(channel.id);
		let unread =
			state.channel_unread(channel) == Some(true) || unread_count > 0 || mention_count > 0;
		if unread {
			channels += 1;
			mentions = mentions.saturating_add(mention_count);
		}
	}
	(channels, mentions)
}

fn is_inbox_channel(state: &State, channel: &model::Channel) -> bool {
	if !state.can_view(channel.id) || !(channel.supports_text() || matches!(channel.kind, 15 | 16))
	{
		return false;
	}
	if channel.guild.is_none()
		&& (state.message_request(channel.id) || state.spam_direct(channel.id))
	{
		return false;
	}
	true
}

/// Collects all currently unread channels and DMs, mentions first then most recent activity.
pub fn collect_unreads(state: &State) -> Vec<UnreadEntry> {
	let mut entries = Vec::new();
	for channel in &state.channels {
		if !is_inbox_channel(state, channel) {
			continue;
		}
		let mention_count = state.mention_count(channel.id);
		let unread_count = state.unread_count(channel.id);
		let unread =
			state.channel_unread(channel) == Some(true) || unread_count > 0 || mention_count > 0;
		if !unread {
			continue;
		}
		let guild_name = channel
			.guild
			.and_then(|gid| state.guild(gid))
			.map(|g| g.name.clone());
		let preview = state
			.loaded_messages()
			.filter(|m| m.channel == channel.id)
			.max_by_key(|m| m.id)
			.map(|m| {
				let mut text = crate::i18n::message_text(m).into_owned();
				if text.trim().is_empty() && !m.attachments.is_empty() {
					text = format!("[{} attachment(s)]", m.attachments.len());
				}
				sanitize_utf8_in_place(&mut text, model::bookmarks::MAX_EXCERPT_BYTES);
				format!("{}: {text}", state.message_author_name(m))
			});
		entries.push(UnreadEntry {
			channel_id: channel.id,
			guild_id: channel.guild,
			channel_name: state.conversation_name(channel).to_owned(),
			guild_name,
			preview,
			mention_count,
			unread_count,
			activity: state.channel_activity(channel),
			can_mark_read: state.can_mark_channel_read(channel.id),
		});
	}
	entries.sort_unstable_by(|a, b| {
		(b.mention_count > 0)
			.cmp(&(a.mention_count > 0))
			.then_with(|| b.mention_count.cmp(&a.mention_count))
			.then_with(|| b.activity.cmp(&a.activity))
			.then_with(|| b.channel_id.cmp(&a.channel_id))
	});
	entries
}

/// Collects mentions from the server inbox (`GET /users/@me/mentions`) when loaded,
/// falling back to locally loaded messages when offline/demo before first fetch.
pub fn collect_mentions(state: &State) -> Vec<MentionEntry> {
	let inbox = state.mentions_state();
	if inbox.fetched && !inbox.messages.is_empty() {
		return inbox
			.messages
			.iter()
			.take(MAX_MENTION_ITEMS)
			.map(|message| format_mention_entry(state, message))
			.collect();
	}
	if inbox.fetched {
		return Vec::new();
	}
	let Some(me_id) = state.user.as_ref().map(|u| u.id) else {
		return Vec::new();
	};
	let mut seen = std::collections::HashSet::new();
	let mut mentions = Vec::new();
	for message in state.loaded_messages() {
		let hits_me = message.mention_everyone || message.mentions.iter().any(|u| u.id == me_id);
		if !hits_me || !seen.insert(message.id) {
			continue;
		}
		mentions.push(format_mention_entry(state, message));
	}
	mentions.sort_unstable_by_key(|a| std::cmp::Reverse(a.message_id));
	mentions.truncate(MAX_MENTION_ITEMS);
	mentions
}

fn format_mention_entry(state: &State, message: &model::Message) -> MentionEntry {
	let channel = state.channel(message.channel);
	let guild_id = channel.and_then(|c| c.guild);
	let channel_label = match channel {
		Some(c) if c.guild.is_some() => {
			let guild_name = guild_id
				.and_then(|gid| state.guild(gid))
				.map(|g| g.name.as_str());
			match guild_name {
				Some(gname) => format!("#{} · {gname}", state.conversation_name(c)),
				None => format!("#{}", state.conversation_name(c)),
			}
		}
		Some(c) => format!("DM · {}", state.conversation_name(c)),
		None => format!("#{}", message.channel),
	};
	let mut excerpt = crate::i18n::message_text(message).into_owned();
	if excerpt.trim().is_empty() && !message.attachments.is_empty() {
		excerpt = format!("[{} attachment(s)]", message.attachments.len());
	}
	sanitize_utf8_in_place(&mut excerpt, model::bookmarks::MAX_EXCERPT_BYTES);
	MentionEntry {
		message_id: message.id,
		channel_id: message.channel,
		guild_id,
		author_name: state.message_author_name(message).to_owned(),
		channel_label,
		excerpt,
		everyone: message.mention_everyone,
	}
}

/// Navigates `state` to a specific message (or channel fallback) and records emitted commands.
pub fn jump_to_message(
	state: &mut State,
	guild_id: Option<Id>,
	channel_id: Id,
	message_id: Id,
	commands: &mut Vec<Command>,
) {
	if state.selected == Some(channel_id) && state.timeline.get_display(message_id).is_some() {
		state.search_target = Some(message_id);
		state.restore_scroll = false;
		state.revision += 1;
		return;
	}
	match state.open_chat_link(guild_id, channel_id, Some(message_id)) {
		Ok(Some(command)) => commands.push(command),
		Ok(None) => {}
		Err(_) => {
			if let Some(command) = state.select(channel_id) {
				commands.push(command);
			}
		}
	}
}

/// Interactive state for the Global Inbox popout and account-scoped local bookmarks.
pub struct InboxPopout {
	pub open: bool,
	pub tab: InboxTab,
	pub saved_query: String,
	mention_this_server: bool,
	mention_everyone: bool,
	mention_roles: bool,
	mention_query_dirty: bool,
	bookmarks: Vec<MessageBookmark>,
	bookmarked_ids: BTreeSet<Id>,
	bookmarks_revision: u64,
	editing_note: Option<(Id, String)>,
	pending_mutations: Vec<BookmarkMutation>,
	unreads_cache: Option<(u64, u64, Vec<UnreadEntry>)>,
	mentions_cache: Option<(u64, u64, Vec<MentionEntry>)>,
}

impl Default for InboxPopout {
	fn default() -> Self {
		Self {
			open: false,
			tab: InboxTab::default(),
			saved_query: String::new(),
			mention_this_server: false,
			mention_everyone: true,
			mention_roles: true,
			mention_query_dirty: true,
			bookmarks: Vec::new(),
			bookmarked_ids: BTreeSet::new(),
			bookmarks_revision: 0,
			editing_note: None,
			pending_mutations: Vec::new(),
			unreads_cache: None,
			mentions_cache: None,
		}
	}
}

impl InboxPopout {
	pub fn toggle(&mut self) {
		self.open = !self.open;
		if !self.open {
			self.editing_note = None;
			self.unreads_cache = None;
			self.mentions_cache = None;
		}
	}

	pub fn close(&mut self) {
		self.open = false;
		self.editing_note = None;
		self.unreads_cache = None;
		self.mentions_cache = None;
	}

	pub fn bookmarks(&self) -> &[MessageBookmark] {
		&self.bookmarks
	}

	pub fn bookmarked_ids(&self) -> &BTreeSet<Id> {
		&self.bookmarked_ids
	}

	pub fn bookmarks_revision(&self) -> u64 {
		self.bookmarks_revision
	}

	pub fn is_bookmarked(&self, message_id: Id) -> bool {
		self.bookmarked_ids.contains(&message_id)
	}

	/// Clears all in-memory bookmarks and pending persistence mutations (on logout / account switch).
	pub fn clear_bookmarks(&mut self) {
		self.bookmarks.clear();
		self.bookmarked_ids.clear();
		self.editing_note = None;
		self.pending_mutations.clear();
		self.bookmarks_revision = self.bookmarks_revision.wrapping_add(1);
	}

	/// Hydrates bookmarks loaded from SQLite, preserving any unsaved mutations from this session.
	pub fn hydrate_bookmarks(&mut self, mut loaded: Vec<MessageBookmark>) {
		if !self.bookmarks.is_empty() {
			let local_ids: BTreeSet<Id> = self.bookmarks.iter().map(|b| b.message_id).collect();
			loaded.retain(|b| !local_ids.contains(&b.message_id));
			loaded.extend(self.bookmarks.iter().cloned());
		}
		enforce_bookmark_bounds(&mut loaded);
		self.bookmarks = loaded;
		self.rebuild_index();
	}

	/// Inserts or updates a bookmark locally and queues an async SQLite upsert.
	pub fn upsert_bookmark(&mut self, mut bookmark: MessageBookmark) -> bool {
		bookmark.sanitize();
		if !bookmark.is_valid() {
			return false;
		}
		if let Some(existing) = self
			.bookmarks
			.iter_mut()
			.find(|entry| entry.message_id == bookmark.message_id)
		{
			*existing = bookmark.clone();
		} else {
			self.bookmarks.push(bookmark.clone());
		}
		enforce_bookmark_bounds(&mut self.bookmarks);
		self.rebuild_index();
		self.push_mutation(BookmarkMutation::Upsert(bookmark));
		true
	}

	/// Removes a bookmark locally and queues an async SQLite delete.
	pub fn remove_bookmark(&mut self, message_id: Id) -> bool {
		let before = self.bookmarks.len();
		self.bookmarks
			.retain(|entry| entry.message_id != message_id);
		if self.bookmarks.len() == before {
			return false;
		}
		if self
			.editing_note
			.as_ref()
			.is_some_and(|(id, _)| *id == message_id)
		{
			self.editing_note = None;
		}
		self.rebuild_index();
		self.push_mutation(BookmarkMutation::Remove(message_id));
		true
	}

	/// Updates the reminder note on an existing bookmark and queues an async SQLite upsert.
	pub fn set_reminder_note(&mut self, message_id: Id, mut note: String) -> bool {
		sanitize_utf8_in_place(&mut note, MAX_NOTE_BYTES);
		let updated = {
			let Some(entry) = self
				.bookmarks
				.iter_mut()
				.find(|entry| entry.message_id == message_id)
			else {
				return false;
			};
			entry.reminder_note = note;
			entry.sanitize();
			entry.clone()
		};
		enforce_bookmark_bounds(&mut self.bookmarks);
		self.rebuild_index();
		self.push_mutation(BookmarkMutation::Upsert(updated));
		true
	}

	/// Drains pending persistence mutations for the desktop host to queue to SQLite.
	pub fn take_mutations(&mut self) -> Vec<BookmarkMutation> {
		std::mem::take(&mut self.pending_mutations)
	}

	/// Filtered saved bookmarks matching `saved_query`, newest first.
	pub fn filtered_bookmarks(&self) -> Vec<&MessageBookmark> {
		let query = self.saved_query.trim().to_lowercase();
		if query.is_empty() {
			return self.bookmarks.iter().collect();
		}
		self.bookmarks
			.iter()
			.filter(|b| {
				b.author_name.to_lowercase().contains(&query)
					|| b.channel_name.to_lowercase().contains(&query)
					|| b.excerpt.to_lowercase().contains(&query)
					|| b.reminder_note.to_lowercase().contains(&query)
			})
			.collect()
	}

	fn rebuild_index(&mut self) {
		self.bookmarked_ids = self.bookmarks.iter().map(|b| b.message_id).collect();
		self.bookmarks_revision = self.bookmarks_revision.wrapping_add(1);
	}

	fn push_mutation(&mut self, mutation: BookmarkMutation) {
		if self.pending_mutations.len() >= MAX_PENDING_MUTATIONS {
			self.pending_mutations.remove(0);
		}
		self.pending_mutations.push(mutation);
	}

	/// Renders the anchored Global Inbox popout when open.
	///
	/// Emits channel-ack / mark-all-read / jump commands into `commands` and returns
	/// [`InboxNavigation`] when the user navigates to a channel or message.
	pub fn show(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		anchor: egui::Rect,
		commands: &mut Vec<Command>,
		escape_blocked: bool,
	) -> Option<InboxNavigation> {
		if !self.open {
			return None;
		}
		if !escape_blocked
			&& ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
		{
			if self.editing_note.is_some() {
				self.editing_note = None;
			} else {
				self.close();
			}
			ctx.request_repaint();
			return None;
		}

		let colors = design::palette_for(ctx);
		let bounds = ctx.content_rect().shrink(8.0);
		let width = POPOUT_WIDTH.min(bounds.width()).max(260.0);
		let max_height = (bounds.height() * 0.72).clamp(260.0, 580.0);
		let x = (anchor.right() - width)
			.min(bounds.right() - width)
			.max(bounds.left());
		let y = (anchor.bottom() + 8.0).min(bounds.bottom() - 120.0);

		let rail_rev = state.rail_revision();
		if !self
			.unreads_cache
			.as_ref()
			.is_some_and(|(g, r, _)| *g == state.generation && *r == rail_rev)
		{
			self.unreads_cache = Some((state.generation, rail_rev, collect_unreads(state)));
		}
		if !self
			.mentions_cache
			.as_ref()
			.is_some_and(|(g, r, _)| *g == state.generation && *r == state.revision)
		{
			self.mentions_cache = Some((state.generation, state.revision, collect_mentions(state)));
		}
		let unreads = self
			.unreads_cache
			.as_ref()
			.map_or(&[][..], |(_, _, entries)| entries.as_slice());
		let mentions = self
			.mentions_cache
			.as_ref()
			.map_or(&[][..], |(_, _, entries)| entries.as_slice());
		let unread_count = unreads.len();
		let mention_count = mentions.len();
		let saved_count = self.bookmarks.len();

		let mut navigation = None;
		let mut mark_read_channel: Option<Id> = None;
		let mut mark_all_read = false;
		let mut dismiss_mention_id: Option<Id> = None;
		let mut load_more_mentions = false;
		let mut refresh_mentions = false;
		let mut remove_bookmark_id: Option<Id> = None;
		let mut save_note: Option<(Id, String)> = None;
		let mut close_requested = false;
		let active_guild = state
			.selected
			.and_then(|id| state.channel(id))
			.and_then(|c| c.guild);
		let mentions_loading = state.mentions_state().loading;
		let mentions_more = state.mentions_state().more;
		let mentions_fetched = state.mentions_state().fetched;
		let mentions_error = state.mentions_state().error;
		let dismissing_ids: BTreeSet<Id> = mentions
			.iter()
			.filter(|m| state.mentions_state().dismissing(m.message_id))
			.map(|m| m.message_id)
			.collect();

		let area = egui::Area::new(egui::Id::unique("inbox-popout"))
			.kind(egui::UiKind::Popup)
			.order(egui::Order::Foreground)
			.fixed_pos(egui::pos2(x, y))
			.constrain_to(bounds)
			.interactable(true)
			.show(ctx, |ui| {
				egui::Frame::new()
					.fill(colors.sidebar)
					.stroke(egui::Stroke::new(1.0, colors.border))
					.corner_radius(8)
					.shadow(egui::epaint::Shadow {
						offset: [0, 8],
						blur: 24,
						spread: 0,
						color: Color32::from_black_alpha(96),
					})
					.show(ui, |ui| {
						ui.set_width(width);
						ui.set_max_height(max_height);
						ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);

						// Header bar with title, Close button, and 3-tab strip.
						egui::Frame::new()
							.fill(colors.base)
							.corner_radius(egui::CornerRadius {
								nw: 8,
								ne: 8,
								..Default::default()
							})
							.inner_margin(egui::Margin {
								left: 14,
								right: 12,
								top: 10,
								bottom: 8,
							})
							.show(ui, |ui| {
								ui.set_width(ui.available_width());
								ui.horizontal(|ui| {
									ui.spacing_mut().item_spacing.x = 8.0;
									icons::inline(ui, icons::Icon::Inbox, 20.0, colors.text_strong);
									ui.label(
										design::semibold(ui, "Inbox", 16.0)
											.color(colors.text_strong),
									);
									ui.with_layout(
										egui::Layout::right_to_left(egui::Align::Center),
										|ui| {
											if icons::button(
												ui,
												icons::Icon::Close,
												28.0,
												"Close Inbox",
											)
											.clicked()
											{
												close_requested = true;
											}
										},
									);
								});
								ui.add_space(8.0);
								ui.horizontal(|ui| {
									ui.spacing_mut().item_spacing.x = 6.0;
									for tab in InboxTab::ALL {
										let count = match tab {
											InboxTab::Unreads => unread_count,
											InboxTab::Mentions => mention_count,
											InboxTab::Saved => saved_count,
										};
										let selected = self.tab == tab;
										let text = if count > 0 {
											format!("{} ({count})", tab.label())
										} else {
											tab.label().to_owned()
										};
										let fill = if selected {
											colors.accent
										} else {
											colors.raised
										};
										let fg = if selected {
											Color32::WHITE
										} else {
											colors.text
										};
										let btn = ui.add(
											egui::Button::new(
												RichText::new(text).size(12.5).color(fg),
											)
											.fill(fill)
											.corner_radius(6)
											.min_size(egui::vec2(72.0, 26.0)),
										);
										if btn.clicked() {
											self.tab = tab;
											self.editing_note = None;
										}
									}
								});
							});

						ui.painter().hline(
							ui.max_rect().x_range(),
							ui.cursor().top(),
							egui::Stroke::new(1.0, colors.border),
						);

						// Tab content body.
						egui::Frame::new()
							.inner_margin(egui::Margin::symmetric(12, 10))
							.show(ui, |ui| {
								ui.set_width(ui.available_width());
								match self.tab {
									InboxTab::Unreads => {
										ui.horizontal(|ui| {
											let summary = if unread_count == 0 {
												"All caught up".to_owned()
											} else if unread_count == 1 {
												"1 unread channel".to_owned()
											} else {
												format!("{unread_count} unread channels")
											};
											ui.label(
												RichText::new(summary)
													.size(12.0)
													.color(colors.muted),
											);
											ui.with_layout(
												egui::Layout::right_to_left(egui::Align::Center),
												|ui| {
													let can_mark_all = state.can_mark_all_read();
													let btn = ui.add_enabled(
														can_mark_all,
														egui::Button::new(
															RichText::new("Mark All Read")
																.size(12.0)
																.color(if can_mark_all {
																	colors.text_strong
																} else {
																	colors.muted
																}),
														)
														.fill(colors.raised)
														.corner_radius(6)
														.min_size(egui::vec2(96.0, 24.0)),
													);
													if btn.clicked() {
														mark_all_read = true;
													}
												},
											);
										});
										ui.add_space(8.0);
										if unreads.is_empty() {
											Self::empty_state(
												ui,
												icons::Icon::Check,
												"You're all caught up!",
												"Unread channels and direct messages will appear here.",
											);
										} else {
											egui::ScrollArea::vertical()
												.id_salt("inbox-unreads-scroll")
												.max_height((max_height - 150.0).max(120.0))
												.auto_shrink([false, true])
												.show(ui, |ui| {
													ui.spacing_mut().item_spacing.y = 6.0;
													for entry in unreads {
														Self::unread_row(
															ui,
															entry,
															&mut navigation,
															&mut mark_read_channel,
														);
													}
												});
										}
									}
									InboxTab::Mentions => {
										ui.horizontal_wrapped(|ui| {
											ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
											if active_guild.is_some()
												&& ui
													.selectable_label(
														self.mention_this_server,
														crate::i18n::translate(
															"inbox-mentions-this-server",
														),
													)
													.clicked()
											{
												self.mention_this_server =
													!self.mention_this_server;
												self.mention_query_dirty = true;
											}
											if ui
												.selectable_label(
													self.mention_everyone,
													crate::i18n::translate(
														"inbox-mentions-include-everyone",
													),
												)
												.clicked()
											{
												self.mention_everyone = !self.mention_everyone;
												self.mention_query_dirty = true;
											}
											if ui
												.selectable_label(
													self.mention_roles,
													crate::i18n::translate(
														"inbox-mentions-include-roles",
													),
												)
												.clicked()
											{
												self.mention_roles = !self.mention_roles;
												self.mention_query_dirty = true;
											}
											if ui
												.add_enabled(
													!mentions_loading,
													egui::Button::new(
														RichText::new(crate::i18n::translate(
															"inbox-mentions-refresh",
														))
														.size(11.5),
													)
													.fill(colors.raised)
													.corner_radius(5),
												)
												.clicked()
											{
												refresh_mentions = true;
											}
										});
										ui.add_space(6.0);
										if let Some(err) = mentions_error {
											ui.label(
												RichText::new(err).size(11.5).color(colors.danger),
											);
											ui.add_space(4.0);
										}
										if mentions_loading && mentions.is_empty() {
											ui.label(
												RichText::new(crate::i18n::translate(
													"inbox-mentions-loading",
												))
												.size(12.5)
												.color(colors.muted),
											);
										} else if mentions.is_empty() {
											Self::empty_state(
												ui,
												icons::Icon::Bell,
												&crate::i18n::translate("inbox-mentions-empty"),
												&crate::i18n::translate(
													"inbox-mentions-empty-hint",
												),
											);
										} else {
											egui::ScrollArea::vertical()
												.id_salt("inbox-mentions-scroll")
												.max_height((max_height - 170.0).max(120.0))
												.auto_shrink([false, true])
												.show(ui, |ui| {
													ui.spacing_mut().item_spacing.y = 8.0;
													for entry in mentions {
														let is_dismissing = dismissing_ids
															.contains(&entry.message_id);
														Self::mention_card(
															ui,
															entry,
															mentions_fetched,
															is_dismissing,
															&mut navigation,
															&mut dismiss_mention_id,
														);
													}
													if mentions_more {
														ui.add_space(4.0);
														if ui
															.add_enabled(
																!mentions_loading,
																egui::Button::new(
																	RichText::new(
																		crate::i18n::translate(
																			if mentions_loading {
																				"inbox-mentions-loading"
																			} else {
																				"inbox-mentions-load-more"
																			},
																		),
																	)
																	.size(12.0),
																)
																.fill(colors.raised)
																.corner_radius(6),
															)
															.clicked()
														{
															load_more_mentions = true;
														}
													}
												});
										}
									}
									InboxTab::Saved => {
										ui.horizontal(|ui| {
											ui.spacing_mut().item_spacing.x = 6.0;
											icons::inline(
												ui,
												icons::Icon::Search,
												16.0,
												colors.muted,
											);
											let edit = ui.add(
												egui::TextEdit::singleline(&mut self.saved_query)
													.hint_text("Filter saved messages or notes...")
													.desired_width(
														(ui.available_width() - 56.0).max(120.0),
													),
											);
											if edit.changed() {
												sanitize_utf8_in_place(
													&mut self.saved_query,
													MAX_SEARCH_QUERY_BYTES,
												);
											}
											ui.label(
												RichText::new(format!(
													"{saved_count}/{MAX_BOOKMARKS}"
												))
												.size(11.5)
												.color(colors.muted),
											);
										});
										ui.add_space(8.0);
										let query = self.saved_query.trim();
										let query_lower =
											(!query.is_empty()).then(|| query.to_lowercase());
										let filtered_indices: Vec<usize> = self
											.bookmarks
											.iter()
											.enumerate()
											.filter(|(_, b)| {
												query_lower.as_deref().is_none_or(|q| {
													b.author_name.to_lowercase().contains(q)
														|| b.channel_name.to_lowercase().contains(q)
														|| b.excerpt.to_lowercase().contains(q) || b
														.reminder_note
														.to_lowercase()
														.contains(q)
												})
											})
											.map(|(i, _)| i)
											.collect();
										if filtered_indices.is_empty() {
											let (title, body) = if self.bookmarks.is_empty() {
												(
													"No saved messages yet",
													"Right-click any message and choose \"Save Message (Bookmark)\" to save it for later.",
												)
											} else {
												(
													"No matching bookmarks",
													"Try a different search filter for author, channel, text, or note.",
												)
											};
											Self::empty_state(ui, icons::Icon::Star, title, body);
										} else {
											egui::ScrollArea::vertical()
												.id_salt("inbox-saved-scroll")
												.max_height((max_height - 150.0).max(120.0))
												.auto_shrink([false, true])
												.show(ui, |ui| {
													ui.spacing_mut().item_spacing.y = 8.0;
													for idx in filtered_indices {
														Self::bookmark_card(
															ui,
															&mut self.editing_note,
															&self.bookmarks[idx],
															&mut navigation,
															&mut remove_bookmark_id,
															&mut save_note,
														);
													}
												});
										}
									}
								}
							});
					});
			});

		if self.tab == InboxTab::Mentions
			&& (refresh_mentions
				|| (self.mention_query_dirty && !mentions_loading)
				|| (!mentions_fetched && !mentions_loading && !state.demo))
		{
			self.mention_query_dirty = false;
			let query = client_core::mentions_inbox::Query {
				guild_id: self.mention_this_server.then_some(active_guild).flatten(),
				roles: self.mention_roles,
				everyone: self.mention_everyone,
				before: None,
				limit: client_core::mentions_inbox::MAX_MENTIONS_PAGE as u8,
			};
			if let Some(command) = state.request_mentions(query) {
				commands.push(command);
			}
		}
		if load_more_mentions && let Some(command) = state.request_more_mentions() {
			commands.push(command);
		}
		if let Some(message_id) = dismiss_mention_id
			&& let Some(command) = state.dismiss_mention(message_id)
		{
			commands.push(command);
		}
		if let Some((message_id, note)) = save_note {
			self.set_reminder_note(message_id, note);
			self.editing_note = None;
		}
		if let Some(message_id) = remove_bookmark_id {
			self.remove_bookmark(message_id);
		}
		if let Some(channel_id) = mark_read_channel
			&& let Some(command) = state.prepare_mark_channel_read(channel_id)
		{
			commands.push(command);
		}
		if mark_all_read && let Some(command) = state.prepare_mark_all_read() {
			commands.push(command);
		}
		if let Some(nav) = navigation {
			if let Some(message_id) = nav.message_id {
				jump_to_message(state, nav.guild_id, nav.channel_id, message_id, commands);
			} else if let Some(command) = state.select(nav.channel_id) {
				commands.push(command);
			}
			self.close();
			ctx.request_repaint();
			return Some(nav);
		}
		if close_requested {
			self.close();
			return None;
		}

		// Close cleanly on outside pointer press (unless clicking the anchor button itself or a child popup).
		let clicked_outside = ctx.input(|i| i.pointer.any_pressed())
			&& !area.response.rect.contains(
				ctx.input(|i| i.pointer.interact_pos())
					.unwrap_or(area.response.rect.center()),
			) && !anchor.contains(
			ctx.input(|i| i.pointer.interact_pos())
				.unwrap_or(anchor.center()),
		);
		if clicked_outside && !egui::Popup::is_any_open(ctx) {
			self.close();
		}

		None
	}

	fn empty_state(ui: &mut egui::Ui, icon: icons::Icon, title: &str, subtitle: &str) {
		let colors = design::palette(ui);
		egui::Frame::new()
			.inner_margin(egui::Margin::symmetric(16, 28))
			.show(ui, |ui| {
				ui.set_width(ui.available_width());
				ui.vertical_centered(|ui| {
					let (rect, _) =
						ui.allocate_exact_size(egui::Vec2::splat(52.0), egui::Sense::hover());
					ui.painter().circle_filled(
						rect.center(),
						26.0,
						colors.muted.gamma_multiply(0.25),
					);
					icons::paint(ui.painter(), icon, rect.shrink(14.0), colors.text);
					ui.add_space(12.0);
					ui.label(design::semibold(ui, title, 14.5).color(colors.text_strong));
					ui.add_space(4.0);
					ui.label(RichText::new(subtitle).size(12.5).color(colors.muted));
				});
			});
	}

	fn unread_row(
		ui: &mut egui::Ui,
		entry: &UnreadEntry,
		navigation: &mut Option<InboxNavigation>,
		mark_read_channel: &mut Option<Id>,
	) {
		let colors = design::palette(ui);
		ui.push_id(("inbox-unread", entry.channel_id), |ui| {
			egui::Frame::new()
				.fill(colors.base)
				.stroke(egui::Stroke::new(1.0, colors.border))
				.corner_radius(6)
				.inner_margin(egui::Margin::symmetric(10, 8))
				.show(ui, |ui| {
					ui.set_width(ui.available_width());
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 8.0;
						let prefix = if entry.guild_id.is_some() { "#" } else { "@" };
						let title = format!("{prefix}{}", entry.channel_name);
						let jump_btn = ui.add(
							egui::Button::new(
								RichText::new(title)
									.size(13.5)
									.strong()
									.color(colors.text_strong),
							)
							.frame(false)
							.min_size(egui::vec2(0.0, 24.0)),
						);
						if jump_btn.clicked() {
							*navigation = Some(InboxNavigation {
								guild_id: entry.guild_id,
								channel_id: entry.channel_id,
								message_id: None,
							});
						}
						if let Some(guild_name) = &entry.guild_name {
							ui.label(RichText::new(guild_name).size(11.5).color(colors.muted));
						} else {
							ui.label(RichText::new("DM").size(11.5).color(colors.muted));
						}

						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							ui.spacing_mut().item_spacing.x = 6.0;
							let mark_btn = ui.add_enabled(
								entry.can_mark_read,
								egui::Button::new(RichText::new("Mark Read").size(11.5).color(
									if entry.can_mark_read {
										colors.text_strong
									} else {
										colors.muted
									},
								))
								.fill(colors.raised)
								.corner_radius(5)
								.min_size(egui::vec2(70.0, 24.0)),
							);
							if mark_btn.clicked() {
								*mark_read_channel = Some(entry.channel_id);
							}
							if entry.mention_count > 0 {
								Self::badge_pill(
									ui,
									&format!("@{}", entry.mention_count),
									colors.danger,
									Color32::WHITE,
								);
							} else if entry.unread_count > 0 {
								Self::badge_pill(
									ui,
									&entry.unread_count.to_string(),
									colors.accent,
									Color32::WHITE,
								);
							} else {
								Self::badge_pill(
									ui,
									"Unread",
									colors.accent.gamma_multiply(0.25),
									colors.accent,
								);
							}
						});
					});
					if let Some(preview) = &entry.preview {
						ui.add_space(2.0);
						ui.add(
							egui::Label::new(RichText::new(preview).size(11.5).color(colors.muted))
								.truncate(),
						);
					}
				});
		});
	}

	fn mention_card(
		ui: &mut egui::Ui,
		entry: &MentionEntry,
		can_dismiss: bool,
		dismissing: bool,
		navigation: &mut Option<InboxNavigation>,
		dismiss_mention_id: &mut Option<Id>,
	) {
		let colors = design::palette(ui);
		ui.push_id(("inbox-mention", entry.message_id), |ui| {
			egui::Frame::new()
				.fill(colors.base)
				.stroke(egui::Stroke::new(1.0, colors.border))
				.corner_radius(6)
				.inner_margin(egui::Margin::symmetric(10, 8))
				.show(ui, |ui| {
					ui.set_width(ui.available_width());
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 6.0;
						ui.label(
							design::semibold(ui, &entry.author_name, 13.0)
								.color(colors.text_strong),
						);
						Self::badge_pill(
							ui,
							if entry.everyone { "@everyone" } else { "@you" },
							colors.danger.gamma_multiply(0.2),
							colors.danger,
						);
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							ui.spacing_mut().item_spacing.x = 4.0;
							if can_dismiss {
								let dismiss_btn = ui.add_enabled(
									!dismissing,
									egui::Button::new(
										RichText::new(crate::i18n::translate(
											"inbox-mentions-dismiss",
										))
										.size(11.5)
										.color(colors.muted),
									)
									.fill(colors.raised)
									.corner_radius(5)
									.min_size(egui::vec2(52.0, 24.0)),
								);
								if dismiss_btn.clicked() {
									*dismiss_mention_id = Some(entry.message_id);
								}
							}
							let jump_btn = ui.add(
								egui::Button::new(
									RichText::new("Jump").size(11.5).color(colors.text_strong),
								)
								.fill(colors.raised)
								.corner_radius(5)
								.min_size(egui::vec2(52.0, 24.0)),
							);
							if jump_btn.clicked() {
								*navigation = Some(InboxNavigation {
									guild_id: entry.guild_id,
									channel_id: entry.channel_id,
									message_id: Some(entry.message_id),
								});
							}
						});
					});
					ui.label(
						RichText::new(&entry.channel_label)
							.size(11.5)
							.color(colors.muted),
					);
					ui.add_space(4.0);
					ui.add(
						egui::Label::new(
							RichText::new(&entry.excerpt).size(12.5).color(colors.text),
						)
						.wrap(),
					);
				});
		});
	}

	fn bookmark_card(
		ui: &mut egui::Ui,
		editing_note: &mut Option<(Id, String)>,
		bookmark: &MessageBookmark,
		navigation: &mut Option<InboxNavigation>,
		remove_bookmark_id: &mut Option<Id>,
		save_note: &mut Option<(Id, String)>,
	) {
		let colors = design::palette(ui);
		let is_editing = editing_note
			.as_ref()
			.is_some_and(|(id, _)| *id == bookmark.message_id);
		ui.push_id(("inbox-bookmark", bookmark.message_id), |ui| {
			egui::Frame::new()
				.fill(colors.base)
				.stroke(egui::Stroke::new(1.0, colors.border))
				.corner_radius(6)
				.inner_margin(egui::Margin::symmetric(10, 8))
				.show(ui, |ui| {
					ui.set_width(ui.available_width());
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 6.0;
						icons::inline(ui, icons::Icon::StarFill, 14.0, colors.accent);
						ui.label(
							design::semibold(ui, &bookmark.author_name, 13.0)
								.color(colors.text_strong),
						);
						let channel_prefix = if bookmark.guild_id.is_some() {
							"#"
						} else {
							"DM · "
						};
						ui.label(
							RichText::new(format!("{channel_prefix}{}", bookmark.channel_name))
								.size(11.5)
								.color(colors.muted),
						);
					});
					ui.add_space(4.0);
					let body = if bookmark.excerpt.trim().is_empty() {
						"(No text content)"
					} else {
						bookmark.excerpt.as_str()
					};
					ui.add(
						egui::Label::new(RichText::new(body).size(12.5).color(colors.text)).wrap(),
					);
					if is_editing {
						ui.add_space(6.0);
						let mut cancel_edit = false;
						if let Some((_, draft)) = editing_note {
							let edit = ui.add(
								egui::TextEdit::singleline(draft)
									.hint_text("Reminder note (max 256 bytes)...")
									.desired_width(ui.available_width()),
							);
							if edit.changed() {
								sanitize_utf8_in_place(draft, MAX_NOTE_BYTES);
							}
							let enter =
								edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
							ui.add_space(4.0);
							ui.horizontal(|ui| {
								ui.spacing_mut().item_spacing.x = 6.0;
								let save_btn = ui.add(
									egui::Button::new(
										RichText::new("Save Note").size(11.5).color(Color32::WHITE),
									)
									.fill(colors.accent)
									.corner_radius(5)
									.min_size(egui::vec2(72.0, 24.0)),
								);
								if save_btn.clicked() || enter {
									*save_note = Some((bookmark.message_id, draft.clone()));
								}
								let cancel_btn = ui.add(
									egui::Button::new(
										RichText::new("Cancel").size(11.5).color(colors.text),
									)
									.fill(colors.raised)
									.corner_radius(5)
									.min_size(egui::vec2(56.0, 24.0)),
								);
								if cancel_btn.clicked() {
									cancel_edit = true;
								}
							});
						}
						if cancel_edit {
							*editing_note = None;
						}
					} else if !bookmark.reminder_note.is_empty() {
						ui.add_space(4.0);
						egui::Frame::new()
							.fill(colors.accent.gamma_multiply(0.12))
							.corner_radius(4)
							.inner_margin(egui::Margin::symmetric(6, 3))
							.show(ui, |ui| {
								ui.add(
									egui::Label::new(
										RichText::new(format!("Note: {}", bookmark.reminder_note))
											.size(11.5)
											.italics()
											.color(colors.text_strong),
									)
									.wrap(),
								);
							});
					}
					ui.add_space(6.0);
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 6.0;
						let jump_btn = ui.add(
							egui::Button::new(
								RichText::new("Jump").size(11.5).color(colors.text_strong),
							)
							.fill(colors.raised)
							.corner_radius(5)
							.min_size(egui::vec2(52.0, 24.0)),
						);
						if jump_btn.clicked() {
							*navigation = Some(InboxNavigation {
								guild_id: bookmark.guild_id,
								channel_id: bookmark.channel_id,
								message_id: Some(bookmark.message_id),
							});
						}
						let note_label = if bookmark.reminder_note.is_empty() {
							"Add Note"
						} else {
							"Edit Note"
						};
						let note_btn = ui.add(
							egui::Button::new(
								RichText::new(note_label).size(11.5).color(colors.text),
							)
							.fill(colors.raised)
							.corner_radius(5)
							.min_size(egui::vec2(66.0, 24.0)),
						);
						if note_btn.clicked() {
							*editing_note =
								Some((bookmark.message_id, bookmark.reminder_note.clone()));
						}
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							let remove_btn = ui.add(
								egui::Button::new(
									RichText::new("Remove").size(11.5).color(colors.danger),
								)
								.fill(colors.raised)
								.corner_radius(5)
								.min_size(egui::vec2(62.0, 24.0)),
							);
							if remove_btn.clicked() {
								*remove_bookmark_id = Some(bookmark.message_id);
							}
						});
					});
				});
		});
	}

	fn badge_pill(ui: &mut egui::Ui, label: &str, fill: Color32, text: Color32) {
		egui::Frame::new()
			.fill(fill)
			.corner_radius(10)
			.inner_margin(egui::Margin::symmetric(6, 2))
			.show(ui, |ui| {
				ui.label(RichText::new(label).size(11.0).strong().color(text));
			});
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use client_core::{Event, Startup, auth::AuthState, read_state};
	use model::{Channel, Guild, Message, User};

	fn sample_user(id: u64, name: &str) -> User {
		User {
			kind: model::AccountKind::Human,
			webhook: false,
			id: Id(id),
			name: name.into(),
			avatar: None,
			discriminator: 0,
			primary_guild: None,
			cosmetics: None,
		}
	}

	fn sample_channel(
		id: u64,
		guild: Option<u64>,
		name: &str,
		last_message: Option<u64>,
	) -> Channel {
		Channel {
			icon: None,
			last_message: last_message.map(Id),
			id: Id(id),
			guild: guild.map(Id),
			parent_id: None,
			position: 0,
			name: name.into(),
			kind: if guild.is_some() { 0 } else { 1 },
			recipients: if guild.is_none() {
				vec![sample_user(50, name)]
			} else {
				Vec::new()
			},
			member_list_id: None,
			message_count: None,
			user_limit: None,
			slowmode: 0,
			topic: None,
			owner_id: None,
			nsfw: false,
			tags: None,
		}
	}

	fn sample_message(
		id: u64,
		channel: u64,
		author: User,
		content: &str,
		mentions: Vec<User>,
		mention_everyone: bool,
	) -> Message {
		Message {
			poll: None,
			tts: false,
			sticker_items: Vec::new(),
			flags: 0,
			ephemeral: false,
			loading: false,
			components: Vec::new(),
			application_id: None,
			reactions: None,
			id: Id(id),
			channel: Id(channel),
			author,
			author_roles: Vec::new(),
			author_nick: None,
			content: content.into(),
			mentions,
			mention_roles: Vec::new(),
			mention_everyone,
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
			extra_content: model::ExtraContent::default(),
			embeds: Vec::new(),
			embeds_suppressed: false,
			attachments: Vec::new(),
		}
	}

	fn sample_inbox_state() -> State {
		let me = sample_user(1, "Masha");
		let alice = sample_user(2, "Alice");
		let mut state = State::default();
		let startup = Startup {
			premium_type: 0,
			user: me.clone(),
			guilds: vec![Guild {
				default_message_notifications: None,
				stickers: None,
				emojis: None,
				id: Id(10),
				name: "MashHQ".into(),
				icon: None,
				banner: None,
			}],
			channels: vec![
				sample_channel(20, Some(10), "general", Some(200)),
				sample_channel(21, Some(10), "alerts", Some(300)),
				sample_channel(22, None, "Alice", Some(400)),
			],
			permissions: model::permissions::Snapshot {
				guilds: vec![model::permissions::Guild {
					id: Id(10),
					owner: Some(Id(1)),
					roles: Some(Vec::new()),
					member: None,
				}],
				channels: Vec::new(),
			},
			read_state: read_state::Event::Snapshot {
				entries: Some(vec![
					(Id(20), Some(Id(200)), 0), // read
					(Id(21), Some(Id(150)), 2), // unread + 2 mentions
					(Id(22), Some(Id(350)), 1), // unread DM + 1 mention
				]),
				version: Some(1),
				partial: false,
			},
			notifications: None,
			session_dnd: None,
			warnings: Default::default(),
			threads: Vec::new(),
			initial_status: None,
			initial_guild_folders: None,
			initial_activity_sharing: None,
			initial_messaging_permissions: None,
			has_user_settings_proto: false,
		};
		let prepared = startup.prepare().expect("valid startup");
		state.apply(client_core::Envelope {
			generation: state.generation,
			event: Event::Startup(Box::new(prepared)),
		});
		assert_eq!(state.auth, AuthState::Authenticated);
		let _ = state.select(Id(20));
		state.apply(client_core::Envelope {
			generation: state.generation,
			event: Event::History {
				channel: Id(20),
				older: false,
				request: state.request,
				messages: vec![
					sample_message(199, 20, alice.clone(), "Normal message", vec![], false),
					sample_message(
						200,
						20,
						alice,
						"Hey @Masha check the deploy!",
						vec![me],
						false,
					),
				],
			},
		});
		state
	}

	fn click_at(base: &egui::RawInput, pos: egui::Pos2) -> egui::RawInput {
		let mut input = base.clone();
		input.events = vec![
			egui::Event::PointerMoved(pos),
			egui::Event::PointerButton {
				pos,
				button: egui::PointerButton::Primary,
				pressed: true,
				modifiers: egui::Modifiers::NONE,
			},
			egui::Event::PointerButton {
				pos,
				button: egui::PointerButton::Primary,
				pressed: false,
				modifiers: egui::Modifiers::NONE,
			},
		];
		input
	}

	fn find_button_rect(output: &egui::FullOutput, label_contains: &str) -> Option<egui::Rect> {
		let update = output.platform_output.accesskit_update.as_ref()?;
		let mut best: Option<egui::Rect> = None;
		for (_, node) in &update.nodes {
			if let Some(label) = node.label()
				&& label.contains(label_contains)
				&& let Some(bounds) = node.bounds()
			{
				let rect = egui::Rect::from_min_max(
					egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
					egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
				);
				if best.is_none_or(|prev| {
					rect.min.y < prev.min.y
						|| ((rect.min.y - prev.min.y).abs() < 0.5 && rect.min.x < prev.min.x)
				}) {
					best = Some(rect);
				}
			}
		}
		best
	}

	#[test]
	fn inbox_popout_tabs_bookmarks_jumps_and_escape_dismissal() {
		let ctx = egui::Context::default();
		ctx.enable_accesskit();
		crate::design::apply(&ctx);

		let mut state = sample_inbox_state();
		let mut inbox = InboxPopout {
			open: true,
			..Default::default()
		};

		let anchor = egui::Rect::from_min_size(egui::pos2(900.0, 12.0), egui::vec2(32.0, 32.0));
		let base = egui::RawInput {
			screen_rect: Some(egui::Rect::from_min_size(
				egui::Pos2::ZERO,
				egui::vec2(1024.0, 768.0),
			)),
			..Default::default()
		};

		// Unread summary reports the 2 unread channels (#alerts + DM Alice) and 3 mentions.
		assert_eq!(unread_summary(&state), (2, 3));

		// Add a bookmark and verify index + pending mutation queue.
		let bookmark = MessageBookmark {
			message_id: Id(200),
			channel_id: Id(20),
			guild_id: Some(Id(10)),
			author_name: "Alice".into(),
			channel_name: "general".into(),
			excerpt: "Hey @Masha check the deploy!".into(),
			saved_at_unix_ms: 1_700_000_000_000,
			reminder_note: "Follow up tomorrow".into(),
		};
		assert!(inbox.upsert_bookmark(bookmark.clone()));
		assert!(inbox.is_bookmarked(Id(200)));
		assert_eq!(
			inbox.take_mutations(),
			vec![BookmarkMutation::Upsert(bookmark)]
		);

		let run = |inbox: &mut InboxPopout,
		           state: &mut State,
		           input: egui::RawInput,
		           escape_blocked: bool| {
			let mut commands = Vec::new();
			let mut nav = None;
			let mut output = ctx.run_ui(input, |ui| {
				nav = inbox.show(ui.ctx(), state, anchor, &mut commands, escape_blocked);
			});
			output.textures_delta.clear();
			(output, commands, nav)
		};

		// Render Unreads tab and verify Mark Read button emits Command::MarkRead.
		let _ = run(&mut inbox, &mut state, base.clone(), false);
		let (out, _, _) = run(&mut inbox, &mut state, base.clone(), false);
		let mark_read_rect =
			find_button_rect(&out, "Mark Read").expect("Mark Read button should be visible");
		assert!(mark_read_rect.height() >= 24.0);
		let (_, cmds, _) = run(
			&mut inbox,
			&mut state,
			click_at(&base, mark_read_rect.center()),
			false,
		);
		assert!(
			cmds.iter().any(|c| matches!(c, Command::MarkRead { .. })),
			"Mark Read should emit Command::MarkRead"
		);

		// Switch to Mentions tab via clicking the tab button.
		let (out, _, _) = run(&mut inbox, &mut state, base.clone(), false);
		let mentions_tab =
			find_button_rect(&out, "Mentions").expect("Mentions tab should be visible");
		assert!(mentions_tab.height() >= 24.0);
		let _ = run(
			&mut inbox,
			&mut state,
			click_at(&base, mentions_tab.center()),
			false,
		);
		assert_eq!(inbox.tab, InboxTab::Mentions);

		// Render Mentions tab and click Jump on the mention in #general (message 200).
		let (out, _, _) = run(&mut inbox, &mut state, base.clone(), false);
		let jump_rect = find_button_rect(&out, "Jump").expect("Jump button should be visible");
		assert!(jump_rect.height() >= 24.0);
		let (_, _, nav) = run(
			&mut inbox,
			&mut state,
			click_at(&base, jump_rect.center()),
			false,
		);
		assert_eq!(
			nav,
			Some(InboxNavigation {
				guild_id: Some(Id(10)),
				channel_id: Id(20),
				message_id: Some(Id(200)),
			})
		);
		assert_eq!(state.search_target, Some(Id(200)));
		assert!(!inbox.open, "Jump should close the popout cleanly");

		// Re-open, switch to Saved tab, and test Jump to another channel emitting a Command.
		inbox.open = true;
		assert!(inbox.upsert_bookmark(MessageBookmark {
			message_id: Id(300),
			channel_id: Id(21),
			guild_id: Some(Id(10)),
			author_name: "Alice".into(),
			channel_name: "alerts".into(),
			excerpt: "Server alert".into(),
			saved_at_unix_ms: 1_700_000_005_000,
			reminder_note: String::new(),
		}));
		let _ = inbox.take_mutations();

		let (out, _, _) = run(&mut inbox, &mut state, base.clone(), false);
		let saved_tab = find_button_rect(&out, "Saved").expect("Saved tab should be visible");
		let _ = run(
			&mut inbox,
			&mut state,
			click_at(&base, saved_tab.center()),
			false,
		);
		assert_eq!(inbox.tab, InboxTab::Saved);

		// Render Saved tab and remove the newest bookmark (Id(300)) via Remove button.
		let (out, _, _) = run(&mut inbox, &mut state, base.clone(), false);
		let remove_rect =
			find_button_rect(&out, "Remove").expect("Remove button should be visible");
		assert!(remove_rect.height() >= 24.0);
		let _ = run(
			&mut inbox,
			&mut state,
			click_at(&base, remove_rect.center()),
			false,
		);
		assert!(!inbox.is_bookmarked(Id(300)));
		assert_eq!(
			inbox.take_mutations(),
			vec![BookmarkMutation::Remove(Id(300))]
		);

		// Re-add bookmark on channel 21 so Jump emits a cross-channel History command.
		assert!(inbox.upsert_bookmark(MessageBookmark {
			message_id: Id(300),
			channel_id: Id(21),
			guild_id: Some(Id(10)),
			author_name: "Alice".into(),
			channel_name: "alerts".into(),
			excerpt: "Server alert".into(),
			saved_at_unix_ms: 1_700_000_009_000,
			reminder_note: String::new(),
		}));
		let (out, _, _) = run(&mut inbox, &mut state, base.clone(), false);
		let saved_jump = find_button_rect(&out, "Jump").expect("Saved Jump button should exist");
		let (_, cmds, nav) = run(
			&mut inbox,
			&mut state,
			click_at(&base, saved_jump.center()),
			false,
		);
		assert_eq!(
			nav,
			Some(InboxNavigation {
				guild_id: Some(Id(10)),
				channel_id: Id(21),
				message_id: Some(Id(300)),
			})
		);
		assert!(
			cmds.iter()
				.any(|c| matches!(c, Command::History { channel, .. } if *channel == Id(21))),
			"Cross-channel bookmark Jump should emit Command::History"
		);

		// Escape must NOT dismiss Inbox when another modal blocks Escape.
		inbox.open = true;
		let mut esc = base.clone();
		esc.events = vec![egui::Event::Key {
			key: egui::Key::Escape,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: egui::Modifiers::NONE,
		}];
		let _ = run(&mut inbox, &mut state, esc.clone(), true);
		assert!(
			inbox.open,
			"Escape must not dismiss Inbox while another modal owns Escape"
		);

		// Escape dismisses Inbox cleanly when unblocked.
		let _ = run(&mut inbox, &mut state, esc, false);
		assert!(!inbox.open, "Escape should close Inbox popout");
	}
}
