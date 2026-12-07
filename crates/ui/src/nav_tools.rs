//! Native Rust navigation & organization suite:
//! - [`ChannelTabsState`] (`PowerModuleId::ChannelTabs`)
//! - [`KeepCurrentChannelState`] (`PowerModuleId::KeepCurrentChannel`)
//! - [`ServerSearchState`] (`PowerModuleId::ServerSearch`)
//! - `ReadAllNotificationsButton`, `ServerListIndicators`, and `UnreadBadgesRedux` helpers.

use crate::{design, icons};
use client_core::State;
use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Vec2};
use model::Id;
use std::collections::BTreeMap;

/// Hard upper bound on open channel tabs.
pub const MAX_TABS: usize = 16;
/// Hard upper bound on closed-tab history used by `Ctrl+Shift+T`.
pub const MAX_CLOSED_HISTORY: usize = 16;
/// Hard upper bound on per-guild remembered channels (`KeepCurrentChannel`).
pub const MAX_REMEMBERED_GUILDS: usize = 256;
/// Hard upper bound on UTF-8 bytes stored in the server rail filter query.
pub const MAX_SERVER_SEARCH_BYTES: usize = 128;
/// Height of the horizontal Channel Tabs bar above the conversation pane.
pub const TAB_BAR_HEIGHT: f32 = 28.0;
/// Minimum interactive hitbox height for navigation controls.
pub const MIN_HITBOX_HEIGHT: f32 = 24.0;

/// One open entry in the Channel Tabs bar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelTab {
	pub guild_id: Option<Id>,
	pub channel_id: Id,
	pub pinned: bool,
}

/// Bounded browser-like channel tabs state with closed-tab history (`Ctrl+Shift+T`).
#[derive(Default, Debug)]
pub struct ChannelTabsState {
	tabs: Vec<ChannelTab>,
	active: Option<usize>,
	closed_history: Vec<ChannelTab>,
	seeded: bool,
}

impl ChannelTabsState {
	/// Currently open tabs in display order (pinned tabs stay ahead of unpinned ones).
	pub fn tabs(&self) -> &[ChannelTab] {
		&self.tabs
	}

	/// Index of the currently active tab, if any.
	pub fn active_index(&self) -> Option<usize> {
		self.active
	}

	/// Recently closed tabs, most recently closed last.
	pub fn closed_history(&self) -> &[ChannelTab] {
		&self.closed_history
	}

	/// Synchronizes the active tab indicator with the currently selected channel.
	/// Seeds the first tab once so enabling Channel Tabs immediately shows the open channel.
	pub fn sync_active(&mut self, guild_id: Option<Id>, channel_id: Option<Id>) {
		let Some(channel_id) = channel_id else {
			self.active = None;
			return;
		};
		if !self.seeded && self.tabs.is_empty() {
			self.seeded = true;
			self.open_tab(guild_id, channel_id);
			return;
		}
		if let Some(index) = self
			.tabs
			.iter()
			.position(|tab| tab.channel_id == channel_id)
		{
			self.tabs[index].guild_id = guild_id;
			self.active = Some(index);
		} else {
			self.active = None;
		}
	}

	/// Opens a tab for `(guild_id, channel_id)`, deduplicating existing tabs and clamping at [`MAX_TABS`].
	pub fn open_tab(&mut self, guild_id: Option<Id>, channel_id: Id) -> usize {
		self.seeded = true;
		if let Some(existing) = self
			.tabs
			.iter()
			.position(|tab| tab.channel_id == channel_id)
		{
			self.tabs[existing].guild_id = guild_id;
			self.active = Some(existing);
			return existing;
		}
		if self.tabs.len() >= MAX_TABS {
			let evict = self.tabs.iter().position(|tab| !tab.pinned).unwrap_or(0);
			self.tabs.remove(evict);
			if let Some(active) = self.active {
				self.active = match active.cmp(&evict) {
					std::cmp::Ordering::Equal => None,
					std::cmp::Ordering::Greater => Some(active - 1),
					std::cmp::Ordering::Less => Some(active),
				};
			}
		}
		self.tabs.push(ChannelTab {
			guild_id,
			channel_id,
			pinned: false,
		});
		let index = self.tabs.len() - 1;
		self.active = Some(index);
		index
	}

	/// Activates the tab at `index` and returns its `(guild_id, channel_id)`.
	pub fn switch_to(&mut self, index: usize) -> Option<(Option<Id>, Id)> {
		let tab = self.tabs.get(index)?;
		self.active = Some(index);
		Some((tab.guild_id, tab.channel_id))
	}

	/// Closes the tab at `index`, records it in bounded `closed_history`, and returns the
	/// replacement tab destination if the active tab was closed.
	pub fn close_tab(&mut self, index: usize) -> Option<(Option<Id>, Id)> {
		if index >= self.tabs.len() {
			return None;
		}
		let removed = self.tabs.remove(index);
		if self.closed_history.len() >= MAX_CLOSED_HISTORY {
			self.closed_history.remove(0);
		}
		self.closed_history.push(removed);
		let was_active = self.active == Some(index);
		if self.tabs.is_empty() {
			self.active = None;
			return None;
		}
		if was_active {
			let next = index.min(self.tabs.len() - 1);
			self.active = Some(next);
			let tab = &self.tabs[next];
			return Some((tab.guild_id, tab.channel_id));
		}
		if let Some(active) = self.active
			&& active > index
		{
			self.active = Some(active - 1);
		}
		None
	}

	/// Reopens the most recently closed tab (`Ctrl+Shift+T`) and returns its destination.
	pub fn reopen_closed(&mut self) -> Option<(Option<Id>, Id)> {
		let closed = self.closed_history.pop()?;
		let index = self.open_tab(closed.guild_id, closed.channel_id);
		if closed.pinned {
			self.tabs[index].pinned = true;
			self.reorder_pinned();
		}
		Some((closed.guild_id, closed.channel_id))
	}

	/// Toggles the pin/favorite state on `index`, keeping pinned tabs grouped at the front.
	pub fn toggle_pin(&mut self, index: usize) {
		let Some(tab) = self.tabs.get_mut(index) else {
			return;
		};
		tab.pinned = !tab.pinned;
		self.reorder_pinned();
	}

	fn reorder_pinned(&mut self) {
		let active_channel = self
			.active
			.and_then(|i| self.tabs.get(i))
			.map(|tab| tab.channel_id);
		let mut ordered = Vec::with_capacity(self.tabs.len());
		for pinned in [true, false] {
			ordered.extend(self.tabs.iter().filter(|tab| tab.pinned == pinned).cloned());
		}
		self.tabs = ordered;
		self.active =
			active_channel.and_then(|ch| self.tabs.iter().position(|tab| tab.channel_id == ch));
	}
}

/// Remembers the last selected channel ID per guild, bounded at [`MAX_REMEMBERED_GUILDS`].
#[derive(Default, Debug)]
pub struct KeepCurrentChannelState {
	per_guild: BTreeMap<Id, Id>,
}

impl KeepCurrentChannelState {
	/// Records `channel_id` as the last selected channel for `guild_id`.
	pub fn remember(&mut self, guild_id: Id, channel_id: Id) {
		if !self.per_guild.contains_key(&guild_id) && self.per_guild.len() >= MAX_REMEMBERED_GUILDS
		{
			self.per_guild.pop_first();
		}
		self.per_guild.insert(guild_id, channel_id);
	}

	/// Returns the last remembered channel ID for `guild_id`, if any.
	pub fn get(&self, guild_id: Id) -> Option<Id> {
		self.per_guild.get(&guild_id).copied()
	}

	/// Number of guilds currently remembered.
	pub fn len(&self) -> usize {
		self.per_guild.len()
	}

	/// Whether no guilds are currently remembered.
	pub fn is_empty(&self) -> bool {
		self.per_guild.is_empty()
	}
}

/// Real-time case-insensitive server rail filter state (`ServerSearch`).
#[derive(Default, Debug)]
pub struct ServerSearchState {
	pub open: bool,
	pub query: String,
	pub focus_requested: bool,
}

impl ServerSearchState {
	/// Toggles the server filter popover; closing clears the active query.
	pub fn toggle(&mut self) {
		if self.open {
			self.close();
		} else {
			self.open = true;
			self.focus_requested = true;
		}
	}

	/// Closes the server filter popover and clears the query.
	pub fn close(&mut self) {
		self.open = false;
		self.query.clear();
		self.focus_requested = false;
	}

	/// Clears the filter query while keeping the popover open.
	pub fn clear(&mut self) {
		self.query.clear();
	}

	/// Sets the query clamped cleanly on a UTF-8 boundary to [`MAX_SERVER_SEARCH_BYTES`].
	pub fn set_query(&mut self, raw: &str) {
		self.query = truncate_utf8_bytes(raw, MAX_SERVER_SEARCH_BYTES);
	}

	/// Enforces [`MAX_SERVER_SEARCH_BYTES`] on the current query in place.
	pub fn clamp_query(&mut self) {
		if self.query.len() > MAX_SERVER_SEARCH_BYTES {
			self.query = truncate_utf8_bytes(&self.query, MAX_SERVER_SEARCH_BYTES);
		}
	}

	/// Trimmed query string.
	pub fn trimmed_query(&self) -> &str {
		self.query.trim()
	}

	/// Whether a non-empty filter query is actively narrowing the server rail.
	pub fn is_filtering(&self) -> bool {
		self.open && !self.trimmed_query().is_empty()
	}

	/// Case-insensitive substring match against a guild name.
	pub fn matches_guild(&self, guild_name: &str) -> bool {
		let needle = self.trimmed_query();
		if needle.is_empty() {
			return true;
		}
		guild_name.to_lowercase().contains(&needle.to_lowercase())
	}

	/// Case-insensitive match against a folder name or any of its contained guild names.
	pub fn matches_folder<'a>(
		&self,
		folder_name: Option<&str>,
		guild_names: impl IntoIterator<Item = &'a str>,
	) -> bool {
		let needle = self.trimmed_query();
		if needle.is_empty() {
			return true;
		}
		let needle = needle.to_lowercase();
		if folder_name.is_some_and(|name| name.to_lowercase().contains(&needle)) {
			return true;
		}
		guild_names
			.into_iter()
			.any(|name| name.to_lowercase().contains(&needle))
	}
}

/// Grouped state for the native navigation suite held on [`crate::MessagingUi`].
#[derive(Default, Debug)]
pub struct NavToolsState {
	pub channel_tabs: ChannelTabsState,
	pub server_search: ServerSearchState,
	pub keep_channel: KeepCurrentChannelState,
}

/// Result of rendering the Channel Tabs bar for one frame.
#[derive(Default, Debug)]
pub struct TabBarOutput {
	/// Target `(guild_id, channel_id)` to navigate to this frame, if any.
	pub navigate: Option<(Option<Id>, Id)>,
	/// Recorded interactive hitboxes for layout verification in tests.
	#[cfg(test)]
	pub hitboxes: Vec<Rect>,
}

/// Aggregated unread counts used by `ReadAllNotificationsButton`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnreadSummary {
	pub unread_channels: u32,
	pub total_unread: u32,
	pub total_mentions: u32,
}

fn truncate_utf8_bytes(input: &str, max_bytes: usize) -> String {
	if input.len() <= max_bytes {
		return input.to_owned();
	}
	let mut end = max_bytes;
	while end > 0 && !input.is_char_boundary(end) {
		end -= 1;
	}
	input[..end].to_owned()
}

/// Computes bounded aggregate unread channel/message/mention counts across visible channels.
pub fn unread_summary(state: &State) -> UnreadSummary {
	let mut summary = UnreadSummary::default();
	for channel in state.channels.iter().take(client_core::MAX_NAV) {
		let access = state.channel_access(channel.id);
		if access.hidden() {
			continue;
		}
		let (unread, count) = crate::notifications::row_activity(state, channel, true);
		let mentions = state.mention_count(channel.id);
		if access.muted() && mentions == 0 {
			continue;
		}
		if unread || count > 0 || mentions > 0 {
			summary.unread_channels = summary.unread_channels.saturating_add(1);
			let channel_unread = state
				.unread_count(channel.id)
				.max(count)
				.max(mentions)
				.max(1);
			summary.total_unread = summary.total_unread.saturating_add(channel_unread);
			summary.total_mentions = summary.total_mentions.saturating_add(mentions);
		}
	}
	summary
}

/// Counts online/idle/dnd friends for `ServerListIndicators`.
pub fn online_friends_count(state: &State) -> usize {
	state
		.friends()
		.filter(|user| {
			let (status, _, _, _) = crate::profiles::presence(state, user.id, None);
			matches!(status, Some("online" | "idle" | "dnd"))
		})
		.count()
}

/// Counts joined servers for `ServerListIndicators`.
pub fn joined_servers_count(state: &State) -> usize {
	state.guilds.len()
}

/// Consumes `Ctrl+Shift+T` (or `Cmd+Shift+T` on macOS) to reopen the most recently closed tab.
pub fn consume_reopen_tab_shortcut(ctx: &egui::Context) -> bool {
	ctx.input_mut(|input| {
		let ctrl_shift = egui::Modifiers {
			ctrl: true,
			shift: true,
			..egui::Modifiers::NONE
		};
		let cmd_shift = egui::Modifiers {
			command: true,
			shift: true,
			..egui::Modifiers::NONE
		};
		input.consume_key(ctrl_shift, egui::Key::T) || input.consume_key(cmd_shift, egui::Key::T)
	})
}

fn tab_channel_icon(channel: Option<&model::Channel>, guild_id: Option<Id>) -> icons::Icon {
	match channel {
		Some(c) if c.guild.is_none() => {
			if c.kind == 3 {
				icons::Icon::People
			} else {
				icons::Icon::Profile
			}
		}
		Some(c) => match c.kind {
			2 | 13 => icons::Icon::Speaker,
			5 => icons::Icon::Megaphone,
			15 | 16 => icons::Icon::Forum,
			10..=12 => icons::Icon::Thread,
			_ => icons::Icon::Hash,
		},
		None => {
			if guild_id.is_some() {
				icons::Icon::Hash
			} else {
				icons::Icon::Profile
			}
		}
	}
}

/// Renders the horizontal Channel Tabs bar (`28px` height, `>= 24px` hitboxes) above the conversation pane.
pub fn show_channel_tabs_bar(
	ui: &mut egui::Ui,
	state: &State,
	tabs: &mut ChannelTabsState,
) -> TabBarOutput {
	let mut out = TabBarOutput::default();
	let colors = design::palette(ui);
	let current_channel = state.selected;
	let current_guild = current_channel
		.and_then(|id| state.channel(id))
		.and_then(|channel| channel.guild);
	tabs.sync_active(current_guild, current_channel);

	egui::Panel::top("channel-tabs-bar")
		.exact_size(TAB_BAR_HEIGHT)
		.show_separator_line(false)
		.frame(
			egui::Frame::new()
				.fill(design::window_palette(ui).sidebar)
				.inner_margin(egui::Margin::symmetric(8, 2)),
		)
		.show(ui, |ui| {
			let bar_rect = ui.max_rect();
			ui.painter().hline(
				bar_rect.x_range().expand(8.0),
				bar_rect.bottom(),
				egui::Stroke::new(1.0, colors.border),
			);
			let mut clicked_switch: Option<usize> = None;
			let mut clicked_close: Option<usize> = None;
			let mut clicked_pin: Option<usize> = None;
			let mut clicked_add = false;

			ui.horizontal_centered(|ui| {
				ui.spacing_mut().item_spacing.x = 4.0;
				let add_reserve = 28.0;
				let scroll_max_width = (ui.available_width() - add_reserve).max(48.0);
				egui::ScrollArea::horizontal()
					.id_salt("channel-tabs-scroll")
					.max_width(scroll_max_width)
					.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
					.show(ui, |ui| {
						ui.horizontal_centered(|ui| {
							ui.spacing_mut().item_spacing.x = 4.0;
							for (index, tab) in tabs.tabs().iter().enumerate() {
								let is_active = tabs.active_index() == Some(index);
								let channel = state.channel(tab.channel_id);
								let label = channel.map_or_else(
									|| format!("channel-{}", tab.channel_id.0),
									|c| state.conversation_name(c).to_owned(),
								);
								let (unread, mention_count) = channel.map_or((false, 0), |c| {
									let (u, count) =
										crate::notifications::row_activity(state, c, true);
									let mentions = if c.guild.is_some() {
										count
									} else {
										state.mention_count(c.id)
									};
									(u, mentions.max(if c.guild.is_none() { count } else { 0 }))
								});
								let font = FontId::new(12.0, design::medium_family(ui.ctx()));
								let text_width = ui
									.painter()
									.layout_no_wrap(label.clone(), font.clone(), colors.text)
									.size()
									.x;
								let dot_space = if unread || mention_count > 0 {
									10.0
								} else {
									0.0
								};
								// Left pad (6) + icon (14) + gap (4) + text + dot + pin (24) + close (24) + right pad (2)
								let tab_width = (text_width + 74.0 + dot_space).clamp(118.0, 184.0);
								let (tab_rect, _) = ui.allocate_exact_size(
									Vec2::new(tab_width, MIN_HITBOX_HEIGHT),
									Sense::hover(),
								);
								let close_rect = Rect::from_min_size(
									Pos2::new(tab_rect.right() - MIN_HITBOX_HEIGHT, tab_rect.top()),
									Vec2::splat(MIN_HITBOX_HEIGHT),
								);
								let pin_rect = Rect::from_min_size(
									Pos2::new(
										close_rect.left() - MIN_HITBOX_HEIGHT,
										tab_rect.top(),
									),
									Vec2::splat(MIN_HITBOX_HEIGHT),
								);
								let body_rect = Rect::from_min_max(
									tab_rect.min,
									Pos2::new(pin_rect.left(), tab_rect.bottom()),
								);
								let body_resp = ui.interact(
									body_rect,
									ui.make_persistent_id((
										"channel-tab-body",
										tab.channel_id,
										index,
									)),
									Sense::click(),
								);
								let pin_resp = ui.interact(
									pin_rect,
									ui.make_persistent_id((
										"channel-tab-pin",
										tab.channel_id,
										index,
									)),
									Sense::click(),
								);
								let close_resp = ui.interact(
									close_rect,
									ui.make_persistent_id((
										"channel-tab-close",
										tab.channel_id,
										index,
									)),
									Sense::click(),
								);
								#[cfg(test)]
								{
									out.hitboxes.push(body_rect);
									out.hitboxes.push(pin_rect);
									out.hitboxes.push(close_rect);
								}
								let tab_hovered = body_resp.hovered()
									|| pin_resp.hovered() || close_resp.hovered();
								let fill = if is_active {
									colors.selected
								} else if tab_hovered {
									colors.hover
								} else {
									colors.raised.gamma_multiply(0.75)
								};
								ui.painter().rect_filled(tab_rect, 6, fill);
								if is_active {
									ui.painter().hline(
										tab_rect.x_range().shrink(6.0),
										tab_rect.bottom() - 1.0,
										egui::Stroke::new(2.0, colors.accent),
									);
								}
								let icon_rect = Rect::from_center_size(
									Pos2::new(body_rect.left() + 12.0, body_rect.center().y),
									Vec2::splat(13.0),
								);
								let fg = if is_active || unread {
									colors.text_strong
								} else {
									colors.text
								};
								icons::paint(
									ui.painter(),
									tab_channel_icon(channel, tab.guild_id),
									icon_rect,
									if is_active {
										colors.accent
									} else {
										colors.muted
									},
								);
								let text_right = body_rect.right() - 4.0 - dot_space;
								let text_clip = Rect::from_min_max(
									Pos2::new(icon_rect.right() + 5.0, body_rect.top()),
									Pos2::new(
										text_right.max(icon_rect.right() + 6.0),
										body_rect.bottom(),
									),
								);
								let galley = egui::WidgetText::from(
									egui::RichText::new(&label).font(font).color(fg),
								)
								.into_galley(
									ui,
									Some(egui::TextWrapMode::Truncate),
									text_clip.width().max(8.0),
									egui::TextStyle::Body,
								);
								ui.painter().with_clip_rect(text_clip).galley(
									Pos2::new(
										text_clip.left(),
										text_clip.center().y - galley.size().y * 0.5,
									),
									galley,
									fg,
								);
								if mention_count > 0 || unread {
									let dot_color = if mention_count > 0 {
										colors.badge_fill()
									} else {
										colors.accent
									};
									ui.painter().circle_filled(
										Pos2::new(body_rect.right() - 5.0, body_rect.center().y),
										3.5,
										dot_color,
									);
								}
								if pin_resp.hovered() {
									ui.painter()
										.rect_filled(pin_rect.shrink(2.0), 4, colors.hover);
								}
								let star_icon = if tab.pinned {
									icons::Icon::StarFill
								} else {
									icons::Icon::Star
								};
								let star_color = if tab.pinned {
									colors.warning
								} else if pin_resp.hovered() {
									colors.text_strong
								} else {
									colors.muted
								};
								icons::paint(
									ui.painter(),
									star_icon,
									Rect::from_center_size(pin_rect.center(), Vec2::splat(12.0)),
									star_color,
								);
								if close_resp.hovered() {
									ui.painter().rect_filled(
										close_rect.shrink(2.0),
										4,
										colors.hover,
									);
								}
								icons::paint(
									ui.painter(),
									icons::Icon::Close,
									Rect::from_center_size(close_rect.center(), Vec2::splat(11.0)),
									if close_resp.hovered() {
										colors.text_strong
									} else {
										colors.muted
									},
								);

								body_resp.clone().on_hover_text(&label);
								pin_resp.clone().on_hover_text(if tab.pinned {
									"Unpin tab"
								} else {
									"Pin tab"
								});
								close_resp.clone().on_hover_text("Close tab (middle-click)");

								if close_resp.clicked()
									|| body_resp.middle_clicked()
									|| pin_resp.middle_clicked()
									|| close_resp.middle_clicked()
								{
									clicked_close = Some(index);
								} else if pin_resp.clicked() {
									clicked_pin = Some(index);
								} else if body_resp.clicked() {
									clicked_switch = Some(index);
								}
							}
						});
					});

				let (add_rect, add_resp) =
					ui.allocate_exact_size(Vec2::splat(MIN_HITBOX_HEIGHT), Sense::click());
				#[cfg(test)]
				out.hitboxes.push(add_rect);
				let add_fill = if current_channel.is_some() && add_resp.hovered() {
					colors.hover
				} else {
					colors.raised.gamma_multiply(0.75)
				};
				ui.painter().rect_filled(add_rect, 6, add_fill);
				icons::paint(
					ui.painter(),
					icons::Icon::Plus,
					Rect::from_center_size(add_rect.center(), Vec2::splat(13.0)),
					if current_channel.is_some() {
						colors.text_strong
					} else {
						colors.muted
					},
				);
				if add_resp
					.on_hover_text(if current_channel.is_some() {
						"Open tab for current conversation (Ctrl+Shift+T reopens closed)"
					} else {
						"Select a conversation to open a tab (Ctrl+Shift+T reopens closed)"
					})
					.clicked() && current_channel.is_some()
				{
					clicked_add = true;
				}
			});

			if let Some(index) = clicked_close {
				out.navigate = tabs.close_tab(index);
			} else if let Some(index) = clicked_pin {
				tabs.toggle_pin(index);
			} else if let Some(index) = clicked_switch {
				out.navigate = tabs.switch_to(index);
			} else if clicked_add && let Some(channel_id) = current_channel {
				tabs.open_tab(current_guild, channel_id);
			}
		});

	out
}

/// Renders the compact online-friends and joined-servers indicator badges below Home.
pub fn show_server_list_indicators(ui: &mut egui::Ui, state: &State, inner_width: f32) {
	let colors = design::palette(ui);
	let online = online_friends_count(state);
	let servers = joined_servers_count(state);
	let tooltip = format!("{online} online friends · {servers} servers");
	let width = inner_width.max(48.0);
	let wide = width >= 96.0;
	let height = if wide { 24.0 } else { 32.0 };
	let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
	ui.painter()
		.rect_filled(rect, 8, colors.raised.gamma_multiply(0.85));
	let font_small = FontId::new(10.0, design::semibold_family(ui.ctx()));
	if wide {
		let dot_center = Pos2::new(rect.left() + 10.0, rect.center().y);
		ui.painter().circle_filled(dot_center, 3.5, colors.positive);
		ui.painter().text(
			Pos2::new(dot_center.x + 7.0, rect.center().y),
			Align2::LEFT_CENTER,
			format!("{online} online · {servers} srv"),
			font_small,
			colors.text,
		);
	} else {
		let top_y = rect.top() + 9.0;
		let bot_y = rect.bottom() - 8.5;
		let online_label = format!("{online}");
		let galley =
			ui.painter()
				.layout_no_wrap(online_label, font_small.clone(), colors.text_strong);
		let row_w = 6.0 + 4.0 + galley.size().x;
		let start_x = rect.center().x - row_w * 0.5;
		ui.painter()
			.circle_filled(Pos2::new(start_x + 3.0, top_y), 3.0, colors.positive);
		ui.painter().galley(
			Pos2::new(start_x + 10.0, top_y - galley.size().y * 0.5),
			galley,
			colors.text_strong,
		);
		ui.painter().text(
			Pos2::new(rect.center().x, bot_y),
			Align2::CENTER_CENTER,
			format!("{servers} srv"),
			FontId::new(9.5, design::medium_family(ui.ctx())),
			colors.muted,
		);
	}
	response.on_hover_text(tooltip);
}

/// Renders the compact `"Read All"` pill button (`>= 24px` height) in the server rail.
/// Returns `true` when clicked while `state.can_mark_all_read()` is true.
pub fn show_read_all_button(ui: &mut egui::Ui, state: &State, inner_width: f32) -> bool {
	let colors = design::palette(ui);
	let summary = unread_summary(state);
	let can_mark = state.can_mark_all_read();
	let width = inner_width.max(48.0);
	let wide = width >= 96.0;
	let (rect, response) =
		ui.allocate_exact_size(Vec2::new(width, MIN_HITBOX_HEIGHT), Sense::click());
	let hovered = can_mark && (response.hovered() || response.has_focus());
	let fill = if hovered {
		colors.accent
	} else if can_mark {
		colors.raised
	} else {
		colors.raised.gamma_multiply(0.55)
	};
	let text_color = if hovered {
		colors.accent_text
	} else if can_mark {
		colors.text_strong
	} else {
		colors.muted
	};
	ui.painter().rect_filled(rect, 8, fill);
	let label = if wide && summary.total_unread > 0 {
		if summary.total_unread > 99 {
			"Read All (99+)".to_owned()
		} else {
			format!("Read All ({})", summary.total_unread)
		}
	} else {
		"Read All".to_owned()
	};
	ui.painter().text(
		rect.center(),
		Align2::CENTER_CENTER,
		label,
		FontId::new(10.0, design::semibold_family(ui.ctx())),
		text_color,
	);
	if !wide && summary.total_unread > 0 {
		let count_text = if summary.total_unread > 99 {
			"99+".to_owned()
		} else {
			summary.total_unread.to_string()
		};
		let badge_w = if summary.total_unread > 99 {
			24.0
		} else if summary.total_unread > 9 {
			18.0
		} else {
			14.0
		};
		let badge_rect = Rect::from_center_size(
			Pos2::new(rect.right() - 4.0, rect.top() + 2.0),
			Vec2::new(badge_w, 13.0),
		);
		let badge_fill = if summary.total_mentions > 0 {
			colors.badge_fill()
		} else {
			colors.accent
		};
		ui.painter().rect_filled(badge_rect, 6, badge_fill);
		ui.painter().text(
			badge_rect.center(),
			Align2::CENTER_CENTER,
			count_text,
			FontId::new(9.0, design::semibold_family(ui.ctx())),
			Color32::WHITE,
		);
	}
	let tooltip = if summary.unread_channels > 0 {
		format!(
			"Mark all unread channels as read ({} unread across {} channels)",
			summary.total_unread, summary.unread_channels
		)
	} else if can_mark {
		"Mark all unread channels as read".to_owned()
	} else {
		"All caught up — no unread notifications".to_owned()
	};
	response.widget_info(|| {
		egui::WidgetInfo::labeled(egui::Role::Button, can_mark, "Read All notifications")
	});
	response.on_hover_text(tooltip).clicked() && can_mark
}

/// Renders the compact server rail search trigger (`>= 24px`) and its floating filter popover.
pub fn show_server_search_control(
	ui: &mut egui::Ui,
	search: &mut ServerSearchState,
	inner_width: f32,
	total_guilds: usize,
	matched_guilds: usize,
) {
	let colors = design::palette(ui);
	let width = inner_width.max(48.0);
	let (rect, response) =
		ui.allocate_exact_size(Vec2::new(width, MIN_HITBOX_HEIGHT), Sense::click());
	let active = search.open || search.is_filtering();
	let hovered = response.hovered() || response.has_focus();
	let fill = if active {
		colors.accent
	} else if hovered {
		colors.hover
	} else {
		colors.raised
	};
	let fg = if active {
		colors.accent_text
	} else if hovered {
		colors.text_strong
	} else {
		colors.muted
	};
	ui.painter().rect_filled(rect, 8, fill);
	if width >= 96.0 {
		let icon_rect = Rect::from_center_size(
			Pos2::new(rect.left() + 14.0, rect.center().y),
			Vec2::splat(13.0),
		);
		icons::paint(ui.painter(), icons::Icon::Search, icon_rect, fg);
		let label = if search.is_filtering() {
			format!("{matched_guilds}/{total_guilds}")
		} else {
			"Search".to_owned()
		};
		ui.painter().text(
			Pos2::new(icon_rect.right() + 6.0, rect.center().y),
			Align2::LEFT_CENTER,
			label,
			FontId::new(11.0, design::medium_family(ui.ctx())),
			fg,
		);
	} else {
		icons::paint(
			ui.painter(),
			icons::Icon::Search,
			Rect::from_center_size(rect.center(), Vec2::splat(14.0)),
			fg,
		);
	}
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Search servers"));
	let trigger_clicked = response.on_hover_text("Filter servers by name").clicked();
	if trigger_clicked {
		search.toggle();
	}

	if !search.open {
		return;
	}
	let no_modal = ui.ctx().memory(|memory| memory.top_modal_layer().is_none());
	if no_modal
		&& !egui::Popup::is_any_open(ui.ctx())
		&& ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
	{
		search.close();
		return;
	}
	let anchor = Pos2::new(rect.right() + 10.0, rect.top());
	let area = egui::Area::new(egui::Id::unique("server-search-popover"))
		.order(egui::Order::Foreground)
		.constrain(true)
		.fixed_pos(anchor)
		.show(ui.ctx(), |ui| {
			egui::Frame::new()
				.fill(colors.surface)
				.stroke(egui::Stroke::new(1.0, colors.border))
				.corner_radius(8)
				.inner_margin(egui::Margin::symmetric(8, 6))
				.show(ui, |ui| {
					ui.horizontal_centered(|ui| {
						ui.spacing_mut().item_spacing.x = 4.0;
						let edit_id = ui.make_persistent_id("server-search-input");
						let edit = ui.add_sized(
							Vec2::new(152.0, MIN_HITBOX_HEIGHT),
							egui::TextEdit::singleline(&mut search.query)
								.id(edit_id)
								.hint_text("Filter servers…")
								.char_limit(MAX_SERVER_SEARCH_BYTES),
						);
						search.clamp_query();
						if std::mem::take(&mut search.focus_requested) {
							edit.request_focus();
						}
						if search.is_filtering() {
							ui.label(
								egui::RichText::new(format!("{matched_guilds}/{total_guilds}"))
									.size(11.0)
									.color(colors.muted),
							);
						}
						let (clear_rect, clear_resp) =
							ui.allocate_exact_size(Vec2::splat(MIN_HITBOX_HEIGHT), Sense::click());
						if clear_resp.hovered() {
							ui.painter().rect_filled(clear_rect, 6, colors.hover);
						}
						icons::paint(
							ui.painter(),
							icons::Icon::Close,
							Rect::from_center_size(clear_rect.center(), Vec2::splat(12.0)),
							if clear_resp.hovered() {
								colors.text_strong
							} else {
								colors.muted
							},
						);
						if clear_resp
							.on_hover_text(if search.query.is_empty() {
								"Close server search (Esc)"
							} else {
								"Clear filter"
							})
							.clicked()
						{
							if search.query.is_empty() {
								search.close();
							} else {
								search.clear();
								search.focus_requested = true;
							}
						}
					});
				});
		});
	let clicked_outside_rail = ui.ctx().input(|input| {
		input.pointer.any_pressed()
			&& input
				.pointer
				.interact_pos()
				.is_some_and(|pos| !area.response.rect.contains(pos) && pos.x > rect.right() + 8.0)
	});
	if !trigger_clicked && no_modal && clicked_outside_rail {
		search.close();
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn channel_tabs_add_switch_close_reopen_dedup_and_max_bound() {
		let mut tabs = ChannelTabsState::default();
		let i0 = tabs.open_tab(Some(Id(1)), Id(100));
		let i1 = tabs.open_tab(Some(Id(1)), Id(101));
		let i2 = tabs.open_tab(None, Id(200));
		assert_eq!((i0, i1, i2), (0, 1, 2));
		assert_eq!(tabs.tabs().len(), 3);
		assert_eq!(tabs.active_index(), Some(2));

		// Duplicate deduplication switches to existing tab without adding a second copy.
		let dup = tabs.open_tab(Some(Id(1)), Id(101));
		assert_eq!(dup, 1);
		assert_eq!(tabs.tabs().len(), 3);
		assert_eq!(tabs.active_index(), Some(1));

		// Switching tabs returns the target (guild_id, channel_id).
		assert_eq!(tabs.switch_to(0), Some((Some(Id(1)), Id(100))));
		assert_eq!(tabs.active_index(), Some(0));

		// Closing active tab records history and moves focus to neighbor.
		assert_eq!(tabs.close_tab(0), Some((Some(Id(1)), Id(101))));
		assert_eq!(tabs.tabs().len(), 2);
		assert_eq!(tabs.closed_history().len(), 1);
		assert_eq!(tabs.closed_history()[0].channel_id, Id(100));

		// Reopening (Ctrl+Shift+T) pops the most recently closed tab and restores it.
		assert_eq!(tabs.reopen_closed(), Some((Some(Id(1)), Id(100))));
		assert!(tabs.closed_history().is_empty());
		assert_eq!(tabs.tabs().len(), 3);
		assert_eq!(
			tabs.tabs()[tabs.active_index().unwrap()].channel_id,
			Id(100)
		);

		// Pinning moves pinned tab ahead of unpinned tabs.
		let active = tabs.active_index().unwrap();
		tabs.toggle_pin(active);
		assert!(tabs.tabs()[0].pinned);
		assert_eq!(tabs.tabs()[0].channel_id, Id(100));

		// Hard bound MAX_TABS enforcement (and pinned tabs are preserved over unpinned ones).
		for n in 0..(MAX_TABS + 8) {
			tabs.open_tab(Some(Id(10)), Id(1000 + n as u64));
		}
		assert_eq!(tabs.tabs().len(), MAX_TABS);
		assert!(
			tabs.tabs()
				.iter()
				.any(|t| t.channel_id == Id(100) && t.pinned),
			"pinned tab stays while unpinned tabs are evicted"
		);

		// Hard bound MAX_CLOSED_HISTORY enforcement.
		for _ in 0..(MAX_CLOSED_HISTORY + 5) {
			let idx = tabs.open_tab(Some(Id(99)), Id(9000));
			tabs.close_tab(idx);
		}
		assert_eq!(tabs.closed_history().len(), MAX_CLOSED_HISTORY);
	}

	#[test]
	fn keep_current_channel_remembers_per_guild_and_clamps_cap() {
		let mut keep = KeepCurrentChannelState::default();
		keep.remember(Id(10), Id(101));
		keep.remember(Id(20), Id(202));
		assert_eq!(keep.get(Id(10)), Some(Id(101)));
		assert_eq!(keep.get(Id(20)), Some(Id(202)));

		// Updating an existing guild overwrites its channel without growing the map.
		keep.remember(Id(10), Id(105));
		assert_eq!(keep.get(Id(10)), Some(Id(105)));
		assert_eq!(keep.len(), 2);

		// Enforces MAX_REMEMBERED_GUILDS (256) cap.
		for n in 0..(MAX_REMEMBERED_GUILDS + 32) {
			keep.remember(Id(1000 + n as u64), Id(5000 + n as u64));
		}
		assert_eq!(keep.len(), MAX_REMEMBERED_GUILDS);
		assert_eq!(
			keep.get(Id(1000 + (MAX_REMEMBERED_GUILDS + 31) as u64)),
			Some(Id(5000 + (MAX_REMEMBERED_GUILDS + 31) as u64))
		);
	}

	#[test]
	fn server_search_filters_guilds_and_folders_case_insensitively() {
		let mut search = ServerSearchState::default();
		assert!(search.matches_guild("Rust Community"));
		assert!(!search.is_filtering());

		search.open = true;
		search.set_query("  rUsT ");
		assert!(search.is_filtering());
		assert!(search.matches_guild("Rust Community"));
		assert!(search.matches_guild("TRUSTED"));
		assert!(!search.matches_guild("Design Guild"));

		// Folder matches either by folder name or by any member guild name.
		assert!(search.matches_folder(Some("Rustacean Hub"), ["Alpha", "Beta"]));
		assert!(search.matches_folder(Some("Tools"), ["Alpha", "Rustacean"]));
		assert!(!search.matches_folder(Some("Tools"), ["Alpha", "Beta"]));

		// Closing clears query and stops filtering.
		search.close();
		assert!(!search.open);
		assert!(!search.is_filtering());
		assert!(search.query.is_empty());
	}

	#[test]
	fn channel_tabs_bar_renders_with_minimum_24px_hitboxes() {
		let ctx = egui::Context::default();
		let state = test_support::demo_state();
		let mut tabs = ChannelTabsState::default();
		tabs.open_tab(Some(Id(10)), Id(20));
		tabs.open_tab(Some(Id(10)), Id(21));
		tabs.open_tab(None, Id(22));

		let mut hitboxes = Vec::new();
		let output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0))),
				..Default::default()
			},
			|ui| {
				let res = show_channel_tabs_bar(ui, &state, &mut tabs);
				hitboxes = res.hitboxes;
			},
		);
		output.drop_without_applying_deltas();

		// 3 tabs * 3 hitboxes (body, pin, close) + 1 add button = 10 hitboxes.
		assert_eq!(hitboxes.len(), 10);
		for rect in &hitboxes {
			assert!(
				rect.height() >= MIN_HITBOX_HEIGHT,
				"hitbox height {} < {MIN_HITBOX_HEIGHT}",
				rect.height()
			);
			assert!(
				rect.width() >= MIN_HITBOX_HEIGHT,
				"hitbox width {} < {MIN_HITBOX_HEIGHT}",
				rect.width()
			);
		}
	}
}
