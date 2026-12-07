//! Native MessageLogger & MessageLoggerV2 filterable logs modal (`dialog::Dialog`).
use crate::{design, dialog, icons};
use client_core::State;
use egui::{Color32, RichText};
use model::{Id, LoggedMessageEntry, LoggedMessageKind};
use std::collections::BTreeSet;

/// Filter for the kind of logged message event shown in the Message Logs modal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogKindFilter {
	#[default]
	All,
	Deleted,
	Edited,
	GhostPings,
}

impl LogKindFilter {
	pub const ALL: [Self; 4] = [Self::All, Self::Deleted, Self::Edited, Self::GhostPings];

	pub const fn label(self) -> &'static str {
		match self {
			Self::All => "All",
			Self::Deleted => "Deleted",
			Self::Edited => "Edited",
			Self::GhostPings => "Ghost Pings",
		}
	}

	pub fn matches(self, entry: &LoggedMessageEntry) -> bool {
		match self {
			Self::All => true,
			Self::Deleted => matches!(entry.kind, LoggedMessageKind::Deleted),
			Self::Edited => matches!(entry.kind, LoggedMessageKind::Edited { .. }),
			Self::GhostPings => entry.is_ghost_ping(),
		}
	}
}

/// Channel or server scope filter for the Message Logs modal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum LogScopeFilter {
	#[default]
	All,
	Guild(Id),
	Channel(Id),
}

/// Action emitted by the Message Logs modal to the surrounding shell.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModalAction {
	Copy(String),
	Jump {
		guild_id: Option<Id>,
		channel_id: Id,
		message_id: Id,
	},
	ClearAll,
}

/// Interactive state for the filterable Message Logs modal.
#[derive(Default)]
pub struct MessageLoggerModal {
	pub open: bool,
	pub query: String,
	pub kind: LogKindFilter,
	pub scope: LogScopeFilter,
	confirm_clear: bool,
}

impl MessageLoggerModal {
	pub fn open_all(&mut self) {
		self.open = true;
		self.scope = LogScopeFilter::All;
		self.confirm_clear = false;
	}

	pub fn open_for_guild(&mut self, guild_id: Id) {
		self.open = true;
		self.scope = LogScopeFilter::Guild(guild_id);
		self.confirm_clear = false;
	}

	pub fn open_for_channel(&mut self, channel_id: Id) {
		self.open = true;
		self.scope = LogScopeFilter::Channel(channel_id);
		self.confirm_clear = false;
	}

	pub fn close(&mut self) {
		self.open = false;
		self.confirm_clear = false;
	}

	/// Returns matching log entries, newest first.
	pub fn filtered_entries<'a>(&self, state: &'a State) -> Vec<&'a LoggedMessageEntry> {
		let query_lower = self.query.trim().to_lowercase();
		state
			.message_logger
			.entries()
			.iter()
			.rev()
			.filter(|entry| self.matches_entry(state, entry, &query_lower))
			.collect()
	}

	fn matches_entry(&self, state: &State, entry: &LoggedMessageEntry, query_lower: &str) -> bool {
		if !self.kind.matches(entry) {
			return false;
		}
		match self.scope {
			LogScopeFilter::All => {}
			LogScopeFilter::Guild(guild) if entry.guild_id != Some(guild) => return false,
			LogScopeFilter::Channel(channel) if entry.channel_id != channel => return false,
			_ => {}
		}
		if query_lower.is_empty() {
			return true;
		}
		if entry.author_name.to_lowercase().contains(query_lower)
			|| entry.content.to_lowercase().contains(query_lower)
		{
			return true;
		}
		if let LoggedMessageKind::Edited { before, after } = &entry.kind
			&& (before.to_lowercase().contains(query_lower)
				|| after.to_lowercase().contains(query_lower))
		{
			return true;
		}
		if let Some(channel) = state.channel(entry.channel_id)
			&& channel.name.to_lowercase().contains(query_lower)
		{
			return true;
		}
		if let Some(guild) = entry.guild_id.and_then(|id| state.guild(id))
			&& guild.name.to_lowercase().contains(query_lower)
		{
			return true;
		}
		false
	}

	/// Renders the Message Logs modal when open and returns any triggered user action.
	pub fn show(
		&mut self,
		ctx: &egui::Context,
		state: &State,
		persist_enabled: bool,
	) -> Option<ModalAction> {
		if !self.open {
			return None;
		}

		let total_entries = state.message_logger.entries().len();
		let persist_label = if persist_enabled {
			"Persisted locally (bounded)"
		} else {
			"Session memory only"
		};
		let subtitle = format!(
			"{total_entries} logged {} · {persist_label}",
			if total_entries == 1 {
				"event"
			} else {
				"events"
			}
		);

		let mut action = None;
		let mut close_clicked = false;
		let had_confirm = self.confirm_clear;

		let response = dialog::Dialog::new("message-logger-modal", "Message Logs")
			.icon(icons::Icon::FileText)
			.subtitle(subtitle)
			.width(680.0)
			.show(ctx, |d| {
				d.content(|ui| {
					let colors = design::palette(ui);

					// Search input bar.
					egui::Frame::new()
						.fill(colors.raised)
						.stroke(egui::Stroke::new(1.0, colors.border))
						.corner_radius(6)
						.inner_margin(egui::Margin::symmetric(10, 6))
						.show(ui, |ui| {
							ui.horizontal(|ui| {
								ui.spacing_mut().item_spacing.x = 8.0;
								icons::inline(ui, icons::Icon::Search, 16.0, colors.muted);
								let clear_reserve = if self.query.is_empty() { 0.0 } else { 58.0 };
								ui.add(
									egui::TextEdit::singleline(&mut self.query)
										.align(egui::Align2::LEFT_CENTER)
										.hint_text(
											"Filter by message text, author, channel or server…",
										)
										.char_limit(128)
										.frame(egui::Frame::NONE)
										.desired_width(
											(ui.available_width() - clear_reserve).max(120.0),
										),
								);
								if !self.query.is_empty()
									&& filter_pill(ui, "Clear", false, colors).clicked()
								{
									self.query.clear();
								}
							});
						});

					ui.add_space(6.0);

					// Type filter pills (All / Deleted / Edited / Ghost Pings).
					let counts = kind_counts(state);
					ui.horizontal_wrapped(|ui| {
						ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
						for (index, kind) in LogKindFilter::ALL.into_iter().enumerate() {
							let count = counts[index];
							let label = format!("{} ({count})", kind.label());
							if filter_pill(ui, &label, self.kind == kind, colors).clicked() {
								self.kind = kind;
							}
						}
					});

					ui.add_space(4.0);

					// Channel / server scope filter row.
					self.show_scope_bar(ui, state, colors);
					ui.add_space(4.0);
				});

				let visible = self.filtered_entries(state);
				d.scroll(310.0, |ui| {
					let colors = design::palette(ui);
					if visible.is_empty() {
						let (heading, body) = if total_entries == 0 {
							(
								"No logged messages yet",
								"Deleted messages, edits, and ghost pings captured while Message Logger is enabled will appear here.",
							)
						} else {
							(
								"No matching log entries",
								"Try clearing your search query or switching back to All filters.",
							)
						};
						design::empty_state(ui, icons::Icon::FileText, heading, body);
						if total_entries > 0
							&& (!self.query.is_empty()
								|| self.kind != LogKindFilter::All
								|| self.scope != LogScopeFilter::All)
						{
							ui.vertical_centered(|ui| {
								if filter_pill(ui, "Reset filters", false, colors).clicked() {
									self.query.clear();
									self.kind = LogKindFilter::All;
									self.scope = LogScopeFilter::All;
								}
							});
						}
						return;
					}

					for (index, entry) in visible.iter().enumerate() {
						if index > 0 {
							ui.add_space(8.0);
						}
						if let Some(entry_action) = show_log_entry_card(ui, state, entry, colors) {
							action = Some(entry_action);
						}
					}
				});

				d.footer(|ui| {
					if dialog::action(ui, "Close", dialog::Action::Neutral).clicked() {
						close_clicked = true;
					}
					if ui
						.add_enabled_ui(total_entries > 0, |ui| {
							dialog::action(ui, "Clear All Logs", dialog::Action::Danger)
						})
						.inner
						.clicked()
					{
						self.confirm_clear = true;
					}
				});
			});

		if self.confirm_clear {
			match dialog::Confirm::new(
				"message-logger-clear-confirm",
				"Clear all message logs?",
				"All captured deleted messages, edits, and ghost pings will be permanently removed. This cannot be undone.",
			)
			.confirm_label("Clear logs")
			.danger()
			.show(ctx)
			{
				Some(dialog::Choice::Confirmed) => {
					self.confirm_clear = false;
					action = Some(ModalAction::ClearAll);
				}
				Some(dialog::Choice::Cancelled) => {
					self.confirm_clear = false;
				}
				None => {}
			}
		}

		if (response.close && !had_confirm && !self.confirm_clear) || close_clicked {
			self.open = false;
			self.confirm_clear = false;
		}
		if matches!(action, Some(ModalAction::Jump { .. })) {
			self.open = false;
			self.confirm_clear = false;
		}
		action
	}

	fn show_scope_bar(&mut self, ui: &mut egui::Ui, state: &State, colors: design::Palette) {
		let mut logged_guilds: BTreeSet<Id> = BTreeSet::new();
		let mut logged_channels: BTreeSet<Id> = BTreeSet::new();
		for entry in state.message_logger.entries() {
			if let Some(guild) = entry.guild_id {
				logged_guilds.insert(guild);
			}
			logged_channels.insert(entry.channel_id);
		}
		if let Some(channel) = state.selected {
			logged_channels.insert(channel);
			if let Some(guild) = state.channel(channel).and_then(|c| c.guild) {
				logged_guilds.insert(guild);
			}
		}

		let current_label = match self.scope {
			LogScopeFilter::All => "All channels & servers".to_owned(),
			LogScopeFilter::Guild(id) => {
				format!("Server: {}", guild_name(state, id))
			}
			LogScopeFilter::Channel(id) => {
				format!("Channel: {}", channel_label(state, id))
			}
		};

		ui.horizontal_wrapped(|ui| {
			ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
			if filter_pill(ui, "All Scopes", self.scope == LogScopeFilter::All, colors).clicked() {
				self.scope = LogScopeFilter::All;
			}
			if let Some(selected_channel) = state.selected {
				let selected = self.scope == LogScopeFilter::Channel(selected_channel);
				if filter_pill(ui, "Current Channel", selected, colors).clicked() {
					self.scope = LogScopeFilter::Channel(selected_channel);
				}
				if let Some(selected_guild) = state.channel(selected_channel).and_then(|c| c.guild)
				{
					let guild_selected = self.scope == LogScopeFilter::Guild(selected_guild);
					if filter_pill(ui, "Current Server", guild_selected, colors).clicked() {
						self.scope = LogScopeFilter::Guild(selected_guild);
					}
				}
			}
			if !logged_guilds.is_empty() || !logged_channels.is_empty() {
				design::Select::from_id_salt("message-logger-scope-picker")
					.selected_text(current_label)
					.width(210.0)
					.show_ui(ui, |ui| {
						ui.selectable_value(
							&mut self.scope,
							LogScopeFilter::All,
							"All channels & servers",
						);
						if !logged_guilds.is_empty() {
							ui.separator();
							ui.label(design::eyebrow(ui, "SERVERS", colors.muted));
							for guild_id in &logged_guilds {
								ui.selectable_value(
									&mut self.scope,
									LogScopeFilter::Guild(*guild_id),
									guild_name(state, *guild_id),
								);
							}
						}
						if !logged_channels.is_empty() {
							ui.separator();
							ui.label(design::eyebrow(ui, "CHANNELS", colors.muted));
							for channel_id in &logged_channels {
								ui.selectable_value(
									&mut self.scope,
									LogScopeFilter::Channel(*channel_id),
									channel_label(state, *channel_id),
								);
							}
						}
					});
			}
		});
	}
}

fn kind_counts(state: &State) -> [usize; 4] {
	let entries = state.message_logger.entries();
	let all = entries.len();
	let mut deleted = 0;
	let mut edited = 0;
	let mut ghost_pings = 0;
	for entry in entries {
		match entry.kind {
			LoggedMessageKind::Deleted => deleted += 1,
			LoggedMessageKind::Edited { .. } => edited += 1,
			LoggedMessageKind::GhostPing => {}
		}
		if entry.is_ghost_ping() {
			ghost_pings += 1;
		}
	}
	[all, deleted, edited, ghost_pings]
}

fn guild_name(state: &State, guild_id: Id) -> String {
	state
		.guild(guild_id)
		.map(|g| g.name.clone())
		.unwrap_or_else(|| format!("Server {}", guild_id.0))
}

fn channel_label(state: &State, channel_id: Id) -> String {
	if let Some(channel) = state.channel(channel_id) {
		if channel.guild.is_some() {
			format!("#{}", channel.name)
		} else if !channel.name.is_empty() {
			channel.name.clone()
		} else if let Some(recipient) = channel.recipients.first() {
			format!("@{}", recipient.name)
		} else {
			format!("DM {}", channel_id.0)
		}
	} else {
		format!("#{}", channel_id.0)
	}
}

fn entry_location(state: &State, entry: &LoggedMessageEntry) -> String {
	let channel = channel_label(state, entry.channel_id);
	match entry.guild_id {
		Some(guild_id) => format!("{channel} · {}", guild_name(state, guild_id)),
		None => format!("{channel} · Direct Message"),
	}
}

fn format_timestamp_ms(timestamp_ms: i64) -> String {
	time::OffsetDateTime::from_unix_timestamp_nanos(i128::from(timestamp_ms) * 1_000_000)
		.map(crate::local_time::full)
		.unwrap_or_else(|_| "Unknown time".to_owned())
}

fn copyable_content(entry: &LoggedMessageEntry) -> String {
	match &entry.kind {
		LoggedMessageKind::Edited { before, after } => {
			format!("Before: {before}\nAfter: {after}")
		}
		LoggedMessageKind::Deleted | LoggedMessageKind::GhostPing => entry.content.clone(),
	}
}

fn show_log_entry_card(
	ui: &mut egui::Ui,
	state: &State,
	entry: &LoggedMessageEntry,
	colors: design::Palette,
) -> Option<ModalAction> {
	let accent = if entry.is_ghost_ping() || matches!(entry.kind, LoggedMessageKind::Deleted) {
		colors.danger
	} else {
		colors.warning
	};

	let mut action = None;
	let frame = egui::Frame::new()
		.fill(colors.raised)
		.stroke(egui::Stroke::new(1.0, colors.border))
		.corner_radius(8)
		.inner_margin(egui::Margin::symmetric(12, 10));
	let card = frame.show(ui, |ui| {
		ui.set_width(ui.available_width());
		ui.spacing_mut().item_spacing.y = 6.0;

		// Header row: badges, author, location, timestamp.
		ui.horizontal_wrapped(|ui| {
			ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
			match entry.kind {
				LoggedMessageKind::Deleted => status_pill(ui, "Deleted", colors.danger),
				LoggedMessageKind::Edited { .. } => status_pill(ui, "Edited", colors.warning),
				LoggedMessageKind::GhostPing => {}
			}
			if entry.is_ghost_ping() {
				status_pill(ui, "Ghost Ping", colors.danger);
			}
			ui.label(design::semibold(ui, &entry.author_name, 13.5).color(colors.text_strong));
			ui.label(
				RichText::new(entry_location(state, entry))
					.size(12.0)
					.color(colors.muted),
			);
			ui.label(
				RichText::new(format!("· {}", format_timestamp_ms(entry.timestamp)))
					.size(11.5)
					.color(colors.muted),
			);
		});

		// Body content.
		match &entry.kind {
			LoggedMessageKind::Edited { before, after } => {
				ui.vertical(|ui| {
					ui.spacing_mut().item_spacing.y = 3.0;
					ui.horizontal_wrapped(|ui| {
						ui.label(RichText::new("Before:").size(12.0).color(colors.muted));
						ui.label(
							RichText::new(if before.is_empty() {
								"(empty)"
							} else {
								before.as_str()
							})
							.size(13.0)
							.color(colors.muted)
							.strikethrough(),
						);
					});
					ui.horizontal_wrapped(|ui| {
						ui.label(RichText::new("After:").size(12.0).color(colors.muted));
						ui.label(
							RichText::new(if after.is_empty() {
								"(empty)"
							} else {
								after.as_str()
							})
							.size(13.0)
							.color(colors.text),
						);
					});
				});
			}
			LoggedMessageKind::Deleted | LoggedMessageKind::GhostPing => {
				if entry.content.is_empty() {
					ui.label(
						RichText::new("(No text content)")
							.size(13.0)
							.italics()
							.color(colors.muted),
					);
				} else {
					ui.label(RichText::new(&entry.content).size(13.5).color(colors.text));
				}
			}
		}

		// Footer action buttons (>= 24px hitbox height).
		ui.horizontal(|ui| {
			ui.spacing_mut().item_spacing.x = 8.0;
			if small_action_button(ui, icons::Icon::Copy, "Copy content", colors).clicked() {
				action = Some(ModalAction::Copy(copyable_content(entry)));
			}
			if small_action_button(ui, icons::Icon::ArrowUp, "Jump to message", colors).clicked() {
				action = Some(ModalAction::Jump {
					guild_id: entry.guild_id,
					channel_id: entry.channel_id,
					message_id: entry.message_id,
				});
			}
		});
	});

	// Subtle left accent bar matching MashCord message highlights.
	let bar = egui::Rect::from_min_size(
		card.response.rect.min + egui::vec2(0.0, 4.0),
		egui::vec2(3.0, (card.response.rect.height() - 8.0).max(0.0)),
	);
	ui.painter().rect_filled(bar, 2, accent);

	action
}

/// Renders a compact theme-aware status pill (`"Deleted"`, `"Edited"`, `"Ghost Ping"`).
pub(crate) fn status_pill(ui: &mut egui::Ui, label: &str, color: Color32) {
	egui::Frame::new()
		.fill(color.gamma_multiply(0.16))
		.stroke(egui::Stroke::new(1.0, color.gamma_multiply(0.45)))
		.corner_radius(4)
		.inner_margin(egui::Margin::symmetric(6, 1))
		.show(ui, |ui| {
			ui.label(design::semibold(ui, label, 10.5).color(color));
		});
}

fn filter_pill(
	ui: &mut egui::Ui,
	label: &str,
	selected: bool,
	colors: design::Palette,
) -> egui::Response {
	let text_color = if selected {
		colors.accent_text
	} else {
		colors.text
	};
	let galley = ui.painter().layout_no_wrap(
		label.to_owned(),
		egui::FontId::new(12.5, design::medium_family(ui.ctx())),
		text_color,
	);
	let size = egui::vec2((galley.size().x + 18.0).max(44.0), 28.0);
	let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
	response.widget_info(|| {
		egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, label)
	});
	let fill = if selected {
		colors.accent
	} else if response.hovered() || response.has_focus() {
		colors.hover
	} else {
		colors.raised
	};
	ui.painter().rect_filled(rect, 6, fill);
	if !selected {
		ui.painter().rect_stroke(
			rect,
			6,
			egui::Stroke::new(1.0, colors.border),
			egui::StrokeKind::Inside,
		);
	}
	ui.painter()
		.galley(rect.center() - galley.size() * 0.5, galley, text_color);
	response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn small_action_button(
	ui: &mut egui::Ui,
	icon: icons::Icon,
	label: &str,
	colors: design::Palette,
) -> egui::Response {
	let galley = ui.painter().layout_no_wrap(
		label.to_owned(),
		egui::FontId::new(12.0, design::medium_family(ui.ctx())),
		colors.text,
	);
	let size = egui::vec2((galley.size().x + 34.0).max(64.0), 26.0);
	let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), label));
	let fill = if response.hovered() || response.has_focus() {
		colors.hover
	} else {
		colors.chat
	};
	ui.painter().rect_filled(rect, 5, fill);
	ui.painter().rect_stroke(
		rect,
		5,
		egui::Stroke::new(1.0, colors.border),
		egui::StrokeKind::Inside,
	);
	let icon_rect = egui::Rect::from_center_size(
		egui::pos2(rect.left() + 14.0, rect.center().y),
		egui::Vec2::splat(13.0),
	);
	icons::paint(ui.painter(), icon, icon_rect, colors.muted);
	ui.painter().galley(
		egui::pos2(rect.left() + 25.0, rect.center().y - galley.size().y * 0.5),
		galley,
		colors.text,
	);
	response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[cfg(test)]
mod tests {
	use super::*;
	use model::{Channel, Guild};

	fn sample_state_with_logs() -> State {
		let mut state = State::default();
		state.guilds.push(Guild {
			default_message_notifications: None,
			stickers: None,
			emojis: None,
			id: Id(10),
			name: "Alpha Guild".into(),
			icon: None,
			banner: None,
		});
		state.channels.push(Channel {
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
		});
		state.selected = Some(Id(20));

		state.message_logger.push_entry(
			LoggedMessageEntry {
				message_id: Id(101),
				channel_id: Id(20),
				guild_id: Some(Id(10)),
				author_id: Id(2),
				author_name: "Alice".into(),
				timestamp: 1_700_000_001_000,
				kind: LoggedMessageKind::Deleted,
				content: "secret deleted note".into(),
				ghost_ping: false,
			},
			false,
		);
		state.message_logger.push_entry(
			LoggedMessageEntry {
				message_id: Id(102),
				channel_id: Id(20),
				guild_id: Some(Id(10)),
				author_id: Id(3),
				author_name: "Bob".into(),
				timestamp: 1_700_000_002_000,
				kind: LoggedMessageKind::Edited {
					before: "typo original".into(),
					after: "fixed final".into(),
				},
				content: "fixed final".into(),
				ghost_ping: false,
			},
			false,
		);
		state.message_logger.push_entry(
			LoggedMessageEntry {
				message_id: Id(103),
				channel_id: Id(21),
				guild_id: None,
				author_id: Id(4),
				author_name: "Cara".into(),
				timestamp: 1_700_000_003_000,
				kind: LoggedMessageKind::Deleted,
				content: "hey <@1> sneaky ping".into(),
				ghost_ping: true,
			},
			false,
		);
		state
	}

	#[test]
	fn message_logger_modal_filters_searches_and_clears_logs() {
		let ctx = egui::Context::default();
		crate::design::apply(&ctx);
		let mut state = sample_state_with_logs();
		let mut modal = MessageLoggerModal::default();
		modal.open_all();

		let run_frame = |modal: &mut MessageLoggerModal,
		                 state: &State,
		                 input: egui::RawInput,
		                 target_label: &str| {
			let mut action = None;
			let mut button_rect = None;
			let mut output = ctx.run_ui(input, |ui| {
				action = modal.show(ui.ctx(), state, false);
			});
			if let Some(update) = output.platform_output.accesskit_update.as_ref() {
				for (_, node) in &update.nodes {
					if node.label() == Some(target_label)
						&& let Some(bounds) = node.bounds()
					{
						button_rect = Some(egui::Rect::from_min_max(
							egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
							egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
						));
					}
				}
			}
			output.textures_delta.clear();
			(action, button_rect)
		};

		// All filter shows all 3 entries (newest first).
		assert_eq!(modal.filtered_entries(&state).len(), 3);
		assert_eq!(modal.filtered_entries(&state)[0].message_id, Id(103));

		// Type filter: Deleted (103 + 101), Edited (102), Ghost Pings (103).
		modal.kind = LogKindFilter::Deleted;
		assert_eq!(
			modal
				.filtered_entries(&state)
				.iter()
				.map(|e| e.message_id)
				.collect::<Vec<_>>(),
			vec![Id(103), Id(101)]
		);

		modal.kind = LogKindFilter::Edited;
		assert_eq!(
			modal
				.filtered_entries(&state)
				.iter()
				.map(|e| e.message_id)
				.collect::<Vec<_>>(),
			vec![Id(102)]
		);

		modal.kind = LogKindFilter::GhostPings;
		assert_eq!(
			modal
				.filtered_entries(&state)
				.iter()
				.map(|e| e.message_id)
				.collect::<Vec<_>>(),
			vec![Id(103)]
		);

		// Search filter matches edit "before" text and author names case-insensitively.
		modal.kind = LogKindFilter::All;
		modal.query = "TYPO".into();
		assert_eq!(
			modal
				.filtered_entries(&state)
				.iter()
				.map(|e| e.message_id)
				.collect::<Vec<_>>(),
			vec![Id(102)]
		);

		// Scope filter isolates by guild / channel.
		modal.query.clear();
		modal.scope = LogScopeFilter::Guild(Id(10));
		assert_eq!(modal.filtered_entries(&state).len(), 2);
		modal.scope = LogScopeFilter::Channel(Id(21));
		assert_eq!(modal.filtered_entries(&state).len(), 1);
		modal.scope = LogScopeFilter::All;

		// Headless egui pass renders Clear All Logs with >= 24px hitbox and requires confirmation before clearing.
		ctx.enable_accesskit();
		let base = egui::RawInput {
			screen_rect: Some(egui::Rect::from_min_size(
				egui::Pos2::ZERO,
				egui::vec2(1024.0, 768.0),
			)),
			..Default::default()
		};
		let click = |center: egui::Pos2| {
			let mut input = base.clone();
			input.events = vec![
				egui::Event::PointerMoved(center),
				egui::Event::PointerButton {
					pos: center,
					button: egui::PointerButton::Primary,
					pressed: true,
					modifiers: egui::Modifiers::NONE,
				},
				egui::Event::PointerButton {
					pos: center,
					button: egui::PointerButton::Primary,
					pressed: false,
					modifiers: egui::Modifiers::NONE,
				},
			];
			input
		};
		let _ = run_frame(&mut modal, &state, base.clone(), "Clear All Logs");
		let (_, clear_rect) = run_frame(&mut modal, &state, base.clone(), "Clear All Logs");
		let rect = clear_rect.expect("Clear All Logs button should be rendered");
		assert!(rect.height() >= 24.0, "button hitbox must be >= 24px tall");

		// First click opens the confirmation dialog instead of wiping immediately.
		let (action, _) = run_frame(&mut modal, &state, click(rect.center()), "Clear All Logs");
		assert_eq!(action, None);
		assert!(modal.confirm_clear);

		// Escape cancels only the confirmation dialog, keeping Message Logs open.
		let _ = run_frame(&mut modal, &state, base.clone(), "Clear logs");
		let mut esc = base.clone();
		esc.events = vec![egui::Event::Key {
			key: egui::Key::Escape,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: egui::Modifiers::NONE,
		}];
		let (action, _) = run_frame(&mut modal, &state, esc, "Clear logs");
		assert_eq!(action, None);
		assert!(!modal.confirm_clear);
		assert!(modal.open);

		// Render one frame without the dismissed confirmation backdrop before clicking again.
		let _ = run_frame(&mut modal, &state, base.clone(), "Clear All Logs");

		// Confirming emits ModalAction::ClearAll.
		let (action, _) = run_frame(&mut modal, &state, click(rect.center()), "Clear All Logs");
		assert_eq!(action, None);
		let _ = run_frame(&mut modal, &state, base.clone(), "Clear logs");
		let (_, confirm_rect) = run_frame(&mut modal, &state, base.clone(), "Clear logs");
		let confirm = confirm_rect.expect("Clear logs confirmation button should be rendered");
		let (action, _) = run_frame(&mut modal, &state, click(confirm.center()), "Clear logs");
		assert_eq!(action, Some(ModalAction::ClearAll));
		state.clear_message_logs();
		assert!(modal.filtered_entries(&state).is_empty());
	}

	#[test]
	fn ctrl_shift_l_toggles_message_logger_modal_closed_after_opening() {
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut state = test_support::demo_state();
		let mut view = crate::MessagingUi::default();
		view.set_power_module_enabled(model::PowerModuleId::MessageLogger, true);

		let shortcut_mods = egui::Modifiers::COMMAND | egui::Modifiers::SHIFT;
		let shortcut = || {
			vec![egui::Event::Key {
				key: egui::Key::L,
				physical_key: None,
				pressed: true,
				repeat: false,
				modifiers: shortcut_mods,
			}]
		};
		let run = |view: &mut crate::MessagingUi, state: &mut State, events: Vec<egui::Event>| {
			ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(1024.0, 720.0),
					)),
					focused: true,
					events,
					..Default::default()
				},
				|ui| {
					let _ = view.show(ui, state);
				},
			)
			.drop_without_applying_deltas();
		};

		// First Ctrl+Shift+L opens the modal; second frame settles its modal layer.
		run(&mut view, &mut state, shortcut());
		run(&mut view, &mut state, vec![]);
		assert!(
			view.message_logger_modal.open,
			"Ctrl+Shift+L must open message_logger_modal when MessageLogger is enabled"
		);

		// Second Ctrl+Shift+L must toggle the already-open modal closed.
		run(&mut view, &mut state, shortcut());
		assert!(
			!view.message_logger_modal.open,
			"second Ctrl+Shift+L must toggle message_logger_modal closed"
		);
	}
}
