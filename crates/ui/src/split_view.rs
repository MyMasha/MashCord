//! Resizable side-pane width clamping, Thread Split-View, and `DualChat` side-by-side pane.
use crate::{avatars::Avatars, css_theme, design, icons};
use client_core::{Command, State};
use egui::{Color32, Pos2, Rect, Response, RichText, Sense, Stroke, Vec2};
use model::{Channel, Delivery, Id, Message};
use std::ops::RangeInclusive;

/// Minimum width of the resizable right-hand split pane.
pub(crate) const SPLIT_MIN_WIDTH: f32 = 320.0;
/// Maximum width of the resizable right-hand split pane.
pub(crate) const SPLIT_MAX_WIDTH: f32 = 640.0;
/// Default width of the resizable right-hand split pane.
pub(crate) const SPLIT_DEFAULT_WIDTH: f32 = 400.0;
/// Minimum conversation width preserved to the left of the split pane.
pub(crate) const MIN_MAIN_WIDTH: f32 = 240.0;

/// Minimum and maximum width of the Text-in-Voice chat split beside `voice-stage`.
pub(crate) const VOICE_CHAT_MIN_WIDTH: f32 = 280.0;
pub(crate) const VOICE_CHAT_MAX_WIDTH: f32 = 640.0;
/// Minimum width kept for `voice-stage` itself so the call stage never collapses.
pub(crate) const VOICE_STAGE_MIN_WIDTH: f32 = 280.0;

const MAX_SPLIT_DRAFT_BYTES: usize = 4096;
const MAX_RENDERED_MESSAGES: usize = 120;

/// Computes a safe `(default_width, min..=max)` for a resizable side pane so it can neither
/// collapse nor overflow the remaining conversation area on narrow viewports.
pub(crate) fn clamped_pane_bounds(
	available_width: f32,
	min_width: f32,
	max_width: f32,
	default_width: f32,
	min_remainder: f32,
) -> (f32, RangeInclusive<f32>) {
	let avail = if available_width.is_finite() {
		available_width.max(1.0)
	} else {
		default_width.max(1.0)
	};
	let ceiling = (avail - min_remainder).max(avail * 0.35).min(avail);
	let max = max_width.min(ceiling).max(1.0);
	let min = min_width.min(max);
	let default = default_width.clamp(min, max);
	(default, min..=max)
}

/// Computes `(default_width, min..=max)` for the left `voice-stage` panel when Text-in-Voice chat
/// is open beside it, keeping the Text-in-Voice chat split bounded within `280..=640px` while
/// ensuring `voice-stage` itself never collapses below `280px` (or overflows on narrow windows).
pub(crate) fn voice_stage_split_bounds(available_width: f32) -> (f32, RangeInclusive<f32>) {
	let avail = if available_width.is_finite() {
		available_width.max(1.0)
	} else {
		(VOICE_STAGE_MIN_WIDTH + VOICE_CHAT_MIN_WIDTH).max(1.0)
	};
	let max = (avail - VOICE_CHAT_MIN_WIDTH)
		.max(avail * 0.5)
		.min(avail)
		.max(1.0);
	let min = (avail - VOICE_CHAT_MAX_WIDTH)
		.max(VOICE_STAGE_MIN_WIDTH)
		.min(max);
	let desired_chat = (avail * 0.4).clamp(320.0, 440.0);
	let default = (avail - desired_chat).clamp(min, max);
	(default, min..=max)
}

/// Why the right-hand split pane is currently open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SplitKind {
	/// A thread opened beside its parent channel.
	Thread,
	/// A second text channel or DM pinned side-by-side (`PowerModuleId::DualChat`).
	DualChat,
}

/// Active split-view pane displayed on the right side of the conversation area.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SplitPaneState {
	pub channel_id: Id,
	pub kind: SplitKind,
}

/// Outcome returned from rendering the split pane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
	None,
	Promote(Id),
	Closed,
}

/// Per-session UI state for the resizable right-hand split pane.
#[derive(Default)]
pub struct SplitViewUi {
	pub active: Option<SplitPaneState>,
	pub draft: String,
	draft_channel: Option<Id>,
	focus_composer: bool,
	generation: Option<u64>,
	preload_attempted: Option<Id>,
}

impl SplitViewUi {
	pub fn is_open(&self) -> bool {
		self.active.is_some()
	}

	pub fn channel_id(&self) -> Option<Id> {
		self.active.as_ref().map(|pane| pane.channel_id)
	}

	pub fn open(&mut self, channel_id: Id, kind: SplitKind, generation: u64) {
		self.active = Some(SplitPaneState { channel_id, kind });
		self.generation = Some(generation);
		self.focus_composer = true;
		self.preload_attempted = None;
		if self.draft_channel != Some(channel_id) {
			self.draft.clear();
			self.draft_channel = Some(channel_id);
		}
	}

	pub fn close(&mut self) {
		self.active = None;
		self.focus_composer = false;
		self.preload_attempted = None;
	}

	pub fn toggle_header(&mut self, channel_id: Id, generation: u64) {
		if self
			.active
			.as_ref()
			.is_some_and(|pane| pane.channel_id == channel_id)
		{
			self.close();
		} else {
			self.open(channel_id, SplitKind::DualChat, generation);
		}
	}

	/// Drops the split pane when the session resets, `DualChat` is disabled, or the channel can no
	/// longer be viewed.
	pub fn sync(&mut self, state: &State, dual_chat_enabled: bool) {
		if self.generation.is_some_and(|g| g != state.generation) {
			self.close();
			self.draft.clear();
			self.draft_channel = None;
			self.generation = None;
			return;
		}
		let Some(pane) = self.active.as_ref() else {
			return;
		};
		if pane.kind == SplitKind::DualChat && !dual_chat_enabled {
			self.close();
			return;
		}
		let valid = state
			.channel(pane.channel_id)
			.is_some_and(|channel| channel.supports_text() && state.can_view(channel.id));
		if !valid {
			self.close();
		}
	}

	pub(crate) fn show(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		avatars: &mut Avatars,
		commands: &mut Vec<Command>,
		fill: Color32,
	) -> Action {
		let Some(pane) = self.active.clone() else {
			return Action::None;
		};
		let Some(channel) = state
			.channel(pane.channel_id)
			.filter(|channel| channel.supports_text() && state.can_view(channel.id))
			.cloned()
		else {
			self.close();
			return Action::Closed;
		};
		let (default_width, range) = clamped_pane_bounds(
			ui.available_width(),
			SPLIT_MIN_WIDTH,
			SPLIT_MAX_WIDTH,
			SPLIT_DEFAULT_WIDTH,
			MIN_MAIN_WIDTH,
		);
		let colors = design::palette(ui);
		let mut action = Action::None;
		egui::Panel::right("split-view-pane")
			.resizable(true)
			.show_separator_line(!design::has_window_background(ui))
			.default_size(default_width)
			.size_range(range)
			.frame(design::apply_surface_override(
				ui,
				egui::Frame::new()
					.fill(design::section_surface(
						ui,
						fill,
						design::ImageSection::MessageList,
					))
					.inner_margin(0),
				css_theme::SurfaceKind::Chat,
			))
			.show(ui, |ui| {
				action = self.show_contents(ui, state, avatars, commands, &pane, &channel, &colors);
			});
		match action {
			Action::Closed => self.close(),
			Action::Promote(_) => self.close(),
			Action::None => {}
		}
		action
	}

	#[allow(clippy::too_many_arguments)]
	fn show_contents(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		avatars: &mut Avatars,
		commands: &mut Vec<Command>,
		pane: &SplitPaneState,
		channel: &Channel,
		colors: &design::Palette,
	) -> Action {
		let mut action = Action::None;
		// Header bar matching the main conversation header height.
		egui::Panel::top("split-view-header")
			.exact_size(48.0)
			.show_separator_line(false)
			.frame(
				egui::Frame::new()
					.fill(Color32::TRANSPARENT)
					.inner_margin(egui::Margin::symmetric(12, 0)),
			)
			.show(ui, |ui| {
				let rect = ui.max_rect();
				ui.painter().line_segment(
					[
						Pos2::new(rect.left() - 12.0, rect.bottom() - 0.5),
						Pos2::new(rect.right() + 12.0, rect.bottom() - 0.5),
					],
					Stroke::new(1.0, colors.border),
				);
				ui.horizontal_centered(|ui| {
					ui.spacing_mut().item_spacing.x = 6.0;
					match channel.kind {
						1 => {
							if let Some(user) = channel.recipients.first() {
								avatars.show_plain(ui, user, 22.0, state.demo);
							} else {
								icons::inline(ui, icons::Icon::People, 18.0, colors.muted);
							}
						}
						3 => {
							avatars.show_group(ui, channel, 22.0, state.demo);
						}
						5 => {
							icons::inline(ui, icons::Icon::Megaphone, 18.0, colors.muted);
						}
						10..=12 => {
							icons::inline(ui, icons::Icon::Thread, 18.0, colors.muted);
						}
						_ => {
							icons::inline(ui, icons::Icon::Hash, 18.0, colors.muted);
						}
					}
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.spacing_mut().item_spacing.x = 4.0;
						if icons::button(ui, icons::Icon::Close, 28.0, "Close split view").clicked()
						{
							action = Action::Closed;
						}
						let promote = ui
							.add(
								egui::Button::new(
									design::medium(ui, "Open Full", 12.5).color(colors.text_strong),
								)
								.fill(colors.raised)
								.stroke(Stroke::new(1.0, colors.border))
								.corner_radius(6)
								.min_size(egui::vec2(68.0, 26.0)),
							)
							.on_hover_text("Open this conversation in the main pane");
						if promote.clicked() {
							action = Action::Promote(pane.channel_id);
						}
						ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
							let title = split_title(channel, pane.kind);
							let parent_hint = channel
								.parent_id
								.and_then(|parent| state.channel(parent))
								.map(|parent| format!("Thread in #{}", parent.name));
							let label = ui.add(
								egui::Label::new(
									design::semibold(ui, &title, 14.5).color(colors.text_strong),
								)
								.truncate()
								.selectable(false),
							);
							if let Some(hint) = parent_hint {
								label.on_hover_text(format!("{title} · {hint}"));
							} else {
								label.on_hover_text(&title);
							}
						});
					});
				});
			});

		// Compact composer docked at the bottom of the split pane.
		egui::Panel::bottom("split-view-composer")
			.show_separator_line(false)
			.frame(
				egui::Frame::new()
					.fill(Color32::TRANSPARENT)
					.inner_margin(egui::Margin::symmetric(10, 8)),
			)
			.show(ui, |ui| {
				self.show_composer(ui, state, commands, pane, channel, colors);
			});

		// Message feed fills the middle of the split pane.
		egui::CentralPanel::default()
			.frame(
				egui::Frame::new()
					.fill(Color32::TRANSPARENT)
					.inner_margin(egui::Margin::symmetric(10, 8)),
			)
			.show(ui, |ui| {
				if self.show_messages(ui, state, avatars, commands, pane, colors) {
					action = Action::Promote(pane.channel_id);
				}
			});
		action
	}

	fn show_messages(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		avatars: &mut Avatars,
		commands: &mut Vec<Command>,
		pane: &SplitPaneState,
		colors: &design::Palette,
	) -> bool {
		let channel_id = pane.channel_id;
		let mut promote = false;
		let resident_loaded = state.resident_messages(channel_id).is_some();

		if !resident_loaded
			&& self.preload_attempted != Some(channel_id)
			&& let Some(command) =
				state.preload_split_channel(channel_id, std::time::Instant::now())
		{
			self.preload_attempted = Some(channel_id);
			commands.push(command);
		}

		egui::ScrollArea::vertical()
			.id_salt(("split-view-scroll", channel_id))
			.auto_shrink([false, false])
			.stick_to_bottom(true)
			.show(ui, |ui| {
				ui.spacing_mut().item_spacing.y = 8.0;
				let mut rendered_any = false;
				if let Some(timeline) = state.resident_messages(channel_id) {
					let total = timeline.len();
					let skip = total.saturating_sub(MAX_RENDERED_MESSAGES);
					for message in timeline.iter().skip(skip) {
						rendered_any = true;
						render_compact_message(ui, state, avatars, message, colors);
					}
				} else if pane.kind == SplitKind::Thread
					&& let Some(preview) = state.thread_preview(channel_id)
					&& let Some(last) = preview.last
				{
					rendered_any = true;
					ui.label(
						RichText::new("Latest thread reply preview")
							.size(11.5)
							.color(colors.muted),
					);
					render_compact_message(ui, state, avatars, last, colors);
					ui.add_space(4.0);
					if ui
						.add(
							egui::Button::new(
								design::medium(ui, "Load full thread", 12.5).color(colors.link),
							)
							.frame_when_inactive(false)
							.min_size(egui::vec2(0.0, 26.0)),
						)
						.clicked()
					{
						promote = true;
					}
				}

				for pending in state
					.pending
					.iter()
					.filter(|entry| entry.channel == channel_id && entry.confirmed.is_none())
				{
					rendered_any = true;
					render_pending_message(ui, state, pending, colors);
				}

				if !rendered_any {
					ui.add_space(20.0);
					ui.vertical_centered(|ui| {
						let loading =
							!resident_loaded && self.preload_attempted == Some(channel_id);
						if loading {
							ui.add(egui::Spinner::new().size(18.0).color(colors.muted));
							ui.add_space(6.0);
						}
						let status = if loading {
							"Loading messages…"
						} else if resident_loaded {
							"No messages in this conversation yet."
						} else if !state.can_read_history(channel_id) {
							"Message history is unavailable in this conversation."
						} else {
							"No loaded messages in this pane yet."
						};
						ui.label(RichText::new(status).size(13.0).color(colors.muted));
						ui.add_space(8.0);
						if ui
							.add(
								egui::Button::new(
									design::medium(ui, "Open Full", 13.0).color(colors.text_strong),
								)
								.fill(colors.raised)
								.stroke(Stroke::new(1.0, colors.border))
								.corner_radius(6)
								.min_size(egui::vec2(88.0, 28.0)),
							)
							.clicked()
						{
							promote = true;
						}
					});
				}
			});
		promote
	}

	fn show_composer(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
		pane: &SplitPaneState,
		channel: &Channel,
		colors: &design::Palette,
	) {
		let channel_id = pane.channel_id;
		let can_send = state.can_send_to(channel_id);
		let hint = if !can_send {
			"Sending unavailable in this conversation".to_owned()
		} else if pane.kind == SplitKind::Thread {
			format!("Reply in {}…", channel.name)
		} else if channel.guild.is_none() {
			format!("Message {}…", split_title(channel, pane.kind))
		} else {
			format!("Message #{}…", channel.name)
		};

		let mut submit = false;
		egui::Frame::new()
			.fill(colors.raised)
			.stroke(Stroke::new(1.0, colors.border))
			.corner_radius(8)
			.inner_margin(egui::Margin::symmetric(8, 5))
			.show(ui, |ui| {
				ui.horizontal_centered(|ui| {
					ui.spacing_mut().item_spacing.x = 6.0;
					let input_width = (ui.available_width() - 34.0).max(80.0);
					let composer_id = egui::Id::unique(("split-view-composer", channel_id));
					let response = ui.add_enabled(
						can_send,
						egui::TextEdit::singleline(&mut self.draft)
							.id(composer_id)
							.hint_text(hint)
							.frame(egui::Frame::NONE)
							.desired_width(input_width)
							.char_limit(state.content_limit()),
					);
					if self.draft.len() > MAX_SPLIT_DRAFT_BYTES {
						let mut boundary = MAX_SPLIT_DRAFT_BYTES;
						while boundary > 0 && !self.draft.is_char_boundary(boundary) {
							boundary -= 1;
						}
						self.draft.truncate(boundary);
					}
					if self.focus_composer && can_send {
						response.request_focus();
						self.focus_composer = false;
					}
					if can_send
						&& response.lost_focus()
						&& ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift)
					{
						submit = true;
						response.request_focus();
					}
					let send_enabled = can_send && !self.draft.trim().is_empty();
					if ui
						.add_enabled_ui(send_enabled, |ui| {
							icons::button(ui, icons::Icon::Send, 26.0, "Send split message")
						})
						.inner
						.clicked()
					{
						submit = true;
					}
				});
			});

		if submit {
			let text = self.draft.trim().to_owned();
			if !text.is_empty()
				&& let Some(command) = state.prepare_channel_text_send(channel_id, &text)
			{
				commands.push(command);
				self.draft.clear();
			}
		}
	}
}

/// Compact toggleable `"Split"` icon button (`32×32`, `>= 24px` hitbox) for the conversation header.
pub(crate) fn header_split_button(ui: &mut egui::Ui, active: bool, label: &str) -> Response {
	let colors = design::palette(ui);
	let hit_size = 32.0_f32.max(icons::MIN_BUTTON_SIZE);
	let (rect, response) = ui.allocate_exact_size(Vec2::splat(hit_size), Sense::click());
	if response.hovered() || response.has_focus() {
		ui.painter().rect_filled(rect, 6, colors.hover);
	}
	let color = if active || response.hovered() || response.has_focus() {
		colors.text_strong
	} else {
		colors.muted
	};
	let glyph = Rect::from_center_size(rect.center(), Vec2::new(16.0, 14.0));
	ui.painter().rect_stroke(
		glyph,
		3.0,
		Stroke::new(1.5, color),
		egui::StrokeKind::Inside,
	);
	let mid_x = glyph.center().x + 1.0;
	ui.painter().line_segment(
		[
			Pos2::new(mid_x, glyph.top() + 1.0),
			Pos2::new(mid_x, glyph.bottom() - 1.0),
		],
		Stroke::new(1.5, color),
	);
	if active {
		let right_pane = Rect::from_min_max(
			Pos2::new(mid_x + 1.0, glyph.top() + 2.0),
			Pos2::new(glyph.right() - 2.0, glyph.bottom() - 2.0),
		);
		ui.painter()
			.rect_filled(right_pane, 1.0, color.gamma_multiply(0.35));
	}
	response.widget_info(|| {
		egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), active, label)
	});
	response.on_hover_text(label)
}

fn split_title(channel: &Channel, kind: SplitKind) -> String {
	if channel.guild.is_none() {
		if channel.kind == 1
			&& let Some(user) = channel.recipients.first()
		{
			return user.name.clone();
		}
		return channel.name.clone();
	}
	if kind == SplitKind::Thread || matches!(channel.kind, 10..=12) {
		channel.name.clone()
	} else {
		format!("#{}", channel.name)
	}
}

fn message_timestamp(id: Id) -> String {
	let seconds = ((id.0 >> 22) / 1000) as i64 + 1_420_070_400;
	time::OffsetDateTime::from_unix_timestamp(seconds)
		.map(|utc| crate::local_time::clock(crate::local_time::local(utc)))
		.unwrap_or_default()
}

fn render_compact_message(
	ui: &mut egui::Ui,
	state: &State,
	avatars: &mut Avatars,
	message: &Message,
	colors: &design::Palette,
) {
	ui.horizontal_top(|ui| {
		ui.spacing_mut().item_spacing.x = 8.0;
		avatars.show_plain(ui, &message.author, 24.0, state.demo);
		ui.vertical(|ui| {
			ui.spacing_mut().item_spacing.y = 2.0;
			ui.horizontal_wrapped(|ui| {
				ui.spacing_mut().item_spacing.x = 6.0;
				let name_color = state
					.message_author_colors(message)
					.map_or(colors.text_strong, |role| {
						design::role_name_color(role.primary, colors.chat, colors.text_strong)
					});
				ui.label(
					design::semibold(ui, state.message_author_name(message), 13.0)
						.color(name_color),
				);
				let time = message_timestamp(message.id);
				if !time.is_empty() {
					ui.label(RichText::new(time).size(11.0).color(colors.muted));
				}
				if message.edited_at.is_some() {
					ui.label(RichText::new("(edited)").size(11.0).color(colors.muted));
				}
			});
			let body = crate::i18n::message_text(message);
			if !body.is_empty() {
				ui.add(egui::Label::new(RichText::new(body).size(13.5).color(colors.text)).wrap());
			}
			if !message.attachments.is_empty() {
				let count = message.attachments.len();
				let label = if count == 1 {
					"1 attachment".to_owned()
				} else {
					format!("{count} attachments")
				};
				ui.label(RichText::new(label).size(12.0).color(colors.muted));
			}
		});
	});
}

fn render_pending_message(
	ui: &mut egui::Ui,
	state: &State,
	pending: &client_core::Pending,
	colors: &design::Palette,
) {
	let author = state.user.as_ref().map_or("You", |user| user.name.as_str());
	let (status, status_color) = match pending.delivery {
		Delivery::Sending => ("Sending…", colors.muted),
		Delivery::Rejected | Delivery::Ambiguous => ("Failed to send", colors.danger),
		Delivery::Confirmed => ("", colors.muted),
	};
	ui.vertical(|ui| {
		ui.spacing_mut().item_spacing.y = 2.0;
		ui.horizontal_wrapped(|ui| {
			ui.spacing_mut().item_spacing.x = 6.0;
			ui.label(design::semibold(ui, author, 13.0).color(colors.muted));
			if !status.is_empty() {
				ui.label(RichText::new(status).size(11.0).color(status_color));
			}
		});
		if !pending.content.is_empty() {
			ui.add(
				egui::Label::new(
					RichText::new(&pending.content)
						.size(13.5)
						.color(colors.muted),
				)
				.wrap(),
			);
		}
	});
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::MessagingUi;
	use client_core::State;
	use egui::{Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect};
	use model::{Channel, Id, PowerModuleId};

	fn painted_texts(shape: &egui::Shape, out: &mut Vec<String>) {
		match shape {
			egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
			egui::Shape::Vec(shapes) => {
				for shape in shapes {
					painted_texts(shape, out);
				}
			}
			_ => {}
		}
	}

	fn run_ui_frame(
		ctx: &egui::Context,
		view: &mut MessagingUi,
		state: &mut State,
		screen: Rect,
		events: Vec<Event>,
	) -> (Vec<Command>, Vec<String>, egui::FullOutput) {
		run_ui_frame_with_modifiers(ctx, view, state, screen, events, Modifiers::NONE)
	}

	fn run_ui_frame_with_modifiers(
		ctx: &egui::Context,
		view: &mut MessagingUi,
		state: &mut State,
		screen: Rect,
		mut events: Vec<Event>,
		modifiers: Modifiers,
	) -> (Vec<Command>, Vec<String>, egui::FullOutput) {
		events.insert(0, Event::ModifiersChanged(modifiers));
		let mut commands = Vec::new();
		let output = ctx.run_ui(
			RawInput {
				screen_rect: Some(screen),
				events,
				..Default::default()
			},
			|ui| {
				commands = view.show(ui, state);
			},
		);
		let mut texts = Vec::new();
		for shape in &output.shapes {
			painted_texts(&shape.shape, &mut texts);
		}
		(commands, texts, output)
	}

	fn click_events(pos: Pos2, modifiers: Modifiers) -> Vec<Event> {
		vec![
			Event::PointerMoved(pos),
			Event::PointerButton {
				pos,
				button: PointerButton::Primary,
				pressed: true,
				modifiers,
			},
			Event::PointerButton {
				pos,
				button: PointerButton::Primary,
				pressed: false,
				modifiers,
			},
		]
	}

	fn key_press(key: Key, modifiers: Modifiers) -> Event {
		Event::Key {
			key,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers,
		}
	}

	fn find_accessible_rect(output: &egui::FullOutput, needle: &str) -> Option<Rect> {
		find_accessible_rect_where(output, needle, |_| true)
	}

	fn find_accessible_rect_where(
		output: &egui::FullOutput,
		needle: &str,
		predicate: impl Fn(Rect) -> bool,
	) -> Option<Rect> {
		let update = output.platform_output.accesskit_update.as_ref()?;
		for (_, node) in &update.nodes {
			if node.label().is_some_and(|label| label.contains(needle))
				&& let Some(bounds) = node.bounds()
			{
				let rect = Rect::from_min_max(
					Pos2::new(bounds.x0 as f32, bounds.y0 as f32),
					Pos2::new(bounds.x1 as f32, bounds.y1 as f32),
				);
				if predicate(rect) {
					return Some(rect);
				}
			}
		}
		None
	}

	fn fixture_with_thread() -> (State, Id, Id) {
		let mut state = test_support::chat_demo_state();
		state
			.permissions
			.replace(test_support::permission_snapshot(&state))
			.unwrap();
		let parent = Id(20);
		let thread = Id(20_999);
		state.channels.push(Channel {
			user_limit: None,
			slowmode: 0,
			nsfw: false,
			id: thread,
			guild: Some(Id(10)),
			parent_id: Some(parent),
			kind: 11,
			position: 10,
			name: "Split Feature Thread".into(),
			recipients: Vec::new(),
			last_message: Some(Id(90_002)),
			member_list_id: None,
			tags: None,
			message_count: Some(2),
			icon: None,
		});
		// Populate the thread's resident window by visiting it first, then returning to parent.
		state.select(thread);
		state.timeline.clear();
		let mut thread_msg = test_support::message(90_002, thread);
		thread_msg.content = "Thread reply visible inside split view".into();
		state.timeline.insert(thread_msg, false, false).unwrap();
		state.history_pending = false;
		state.freshness = model::Freshness::Fresh;
		state.older_exhausted = true;

		// Switch back to parent; `select` parks the thread window in `state.resident`.
		state.select(parent);
		state.timeline.clear();
		let mut starter = test_support::message(thread.0, parent);
		starter.flags = model::HAS_THREAD;
		starter.content = "Parent channel starter message".into();
		state.timeline.insert(starter, false, false).unwrap();
		state.history_pending = false;
		state.freshness = model::Freshness::Fresh;
		state.older_exhausted = true;
		assert!(
			state.resident_messages(thread).is_some(),
			"thread timeline should be resident while parent is selected"
		);
		(state, parent, thread)
	}

	#[test]
	fn thread_split_view_keeps_parent_selected_and_sends_to_thread() {
		let ctx = egui::Context::default();
		design::apply(&ctx);
		ctx.enable_accesskit();
		let (mut state, parent, thread) = fixture_with_thread();
		let mut view = MessagingUi::default();
		let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0));

		// Open the thread in split view via Shift+Click on its thread starter card in the timeline.
		let (_, _, out) = run_ui_frame(&ctx, &mut view, &mut state, screen, vec![]);
		let card_rect = find_accessible_rect_where(&out, "Split Feature Thread", |rect| {
			rect.center().x > 320.0
		})
		.expect("thread starter card should be rendered in parent timeline");
		out.drop_without_applying_deltas();

		let (_, _, out) = run_ui_frame_with_modifiers(
			&ctx,
			&mut view,
			&mut state,
			screen,
			click_events(card_rect.center(), Modifiers::SHIFT),
			Modifiers::SHIFT,
		);
		out.drop_without_applying_deltas();

		// Parent channel remains selected while the thread split pane is open.
		assert_eq!(state.selected, Some(parent));
		assert_eq!(
			view.split_view.active,
			Some(SplitPaneState {
				channel_id: thread,
				kind: SplitKind::Thread,
			})
		);

		// Render split view and verify both parent and thread messages appear side-by-side.
		let (_, texts, out) = run_ui_frame(&ctx, &mut view, &mut state, screen, vec![]);
		assert!(
			texts
				.iter()
				.any(|t| t.contains("Parent channel starter message")),
			"parent timeline should stay rendered: {texts:?}"
		);
		assert!(
			texts
				.iter()
				.any(|t| t.contains("Thread reply visible inside split view")),
			"thread messages should render inside split view: {texts:?}"
		);

		// Type into the split composer and click Send; Command::Send must target the thread.
		view.split_view.draft = "Reply straight to thread".into();
		out.drop_without_applying_deltas();
		let (_, _, out) = run_ui_frame(&ctx, &mut view, &mut state, screen, vec![]);
		let send_rect =
			find_accessible_rect(&out, "Send split message").expect("split send button");
		assert!(
			send_rect.width() >= icons::MIN_BUTTON_SIZE
				&& send_rect.height() >= icons::MIN_BUTTON_SIZE
		);
		out.drop_without_applying_deltas();

		let (commands, _, out) = run_ui_frame(
			&ctx,
			&mut view,
			&mut state,
			screen,
			click_events(send_rect.center(), Modifiers::NONE),
		);
		out.drop_without_applying_deltas();

		assert_eq!(
			state.selected,
			Some(parent),
			"sending in thread split must not replace the parent channel"
		);
		assert!(
			commands.iter().any(|cmd| matches!(
				cmd,
				Command::Send { channel, content, .. }
					if *channel == thread && content == "Reply straight to thread"
			)),
			"expected Command::Send targeting thread {thread:?}, got {} command(s)",
			commands.len()
		);
		assert!(
			view.split_view.draft.is_empty(),
			"split draft should clear after queueing send"
		);
	}

	#[test]
	fn dual_chat_renders_side_by_side_promotes_and_closes_on_escape_or_close_button() {
		let ctx = egui::Context::default();
		design::apply(&ctx);
		ctx.enable_accesskit();
		let mut state = test_support::chat_demo_state();
		state
			.permissions
			.replace(test_support::permission_snapshot(&state))
			.unwrap();
		let primary = Id(20);
		let secondary = Id(21);
		assert!(
			state.channel(secondary).is_some(),
			"fixture secondary channel"
		);

		// Seed secondary channel into resident cache, then select primary.
		state.select(secondary);
		state.timeline.clear();
		let mut secondary_msg = test_support::message(80_001, secondary);
		secondary_msg.content = "Secondary DualChat message".into();
		state.timeline.insert(secondary_msg, false, false).unwrap();
		state.history_pending = false;
		state.freshness = model::Freshness::Fresh;
		state.older_exhausted = true;

		state.select(primary);
		state.timeline.clear();
		let mut primary_msg = test_support::message(80_002, primary);
		primary_msg.content = "Primary conversation message".into();
		state.timeline.insert(primary_msg, false, false).unwrap();
		state.history_pending = false;
		state.freshness = model::Freshness::Fresh;
		state.older_exhausted = true;

		let mut view = MessagingUi::default();
		view.set_power_module_enabled(PowerModuleId::DualChat, true);
		let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1360.0, 820.0));

		// Header Split icon button is present and has a >= 24px hitbox when DualChat is enabled.
		let (_, _, out) = run_ui_frame(&ctx, &mut view, &mut state, screen, vec![]);
		let split_btn =
			find_accessible_rect(&out, "Split view").expect("header Split button when DualChat on");
		assert!(
			split_btn.width() >= 24.0 && split_btn.height() >= 24.0,
			"Split button hitbox must be >= 24px: {split_btn:?}"
		);
		out.drop_without_applying_deltas();

		// Open secondary channel in DualChat split view alongside primary.
		view.split_view
			.open(secondary, SplitKind::DualChat, state.generation);
		let (_, texts, out) = run_ui_frame(&ctx, &mut view, &mut state, screen, vec![]);
		assert!(
			texts
				.iter()
				.any(|t| t.contains("Primary conversation message")),
			"primary channel should render: {texts:?}"
		);
		assert!(
			texts
				.iter()
				.any(|t| t.contains("Secondary DualChat message")),
			"secondary DualChat channel should render side-by-side: {texts:?}"
		);
		let close_rect =
			find_accessible_rect(&out, "Close split view").expect("Close × button in split header");
		assert!(
			close_rect.width() >= 24.0 && close_rect.height() >= 24.0,
			"Close × button hitbox must be >= 24px: {close_rect:?}"
		);
		out.drop_without_applying_deltas();

		// Escape yields when a modal/overlay (e.g. Quick Switcher / Search) is open.
		view.search.toggle(false);
		let (_, _, out) = run_ui_frame(
			&ctx,
			&mut view,
			&mut state,
			screen,
			vec![key_press(Key::Escape, Modifiers::NONE)],
		);
		out.drop_without_applying_deltas();
		assert!(
			view.split_view.is_open(),
			"Escape must yield to open overlays/popups instead of closing split view"
		);
		view.search.open = false;

		// With no modal or popup open, Escape closes the split pane cleanly.
		let (_, _, out) = run_ui_frame(&ctx, &mut view, &mut state, screen, vec![]);
		out.drop_without_applying_deltas();
		let (_, _, out) = run_ui_frame(
			&ctx,
			&mut view,
			&mut state,
			screen,
			vec![key_press(Key::Escape, Modifiers::NONE)],
		);
		out.drop_without_applying_deltas();
		assert!(
			!view.split_view.is_open(),
			"Escape with no open modal/popup should close split view"
		);

		// Re-open and click "Open Full" -> promotes secondary into main pane and closes split view.
		view.split_view
			.open(secondary, SplitKind::DualChat, state.generation);
		let (_, _, out) = run_ui_frame(&ctx, &mut view, &mut state, screen, vec![]);
		let promote_rect =
			find_accessible_rect(&out, "Open Full").expect("Open Full promote button");
		out.drop_without_applying_deltas();
		let (_, _, out) = run_ui_frame(
			&ctx,
			&mut view,
			&mut state,
			screen,
			click_events(promote_rect.center(), Modifiers::NONE),
		);
		out.drop_without_applying_deltas();
		assert_eq!(
			state.selected,
			Some(secondary),
			"Open Full should promote the split channel into the main pane"
		);
		assert!(
			!view.split_view.is_open(),
			"Open Full should close the split pane after promoting"
		);

		// Re-open and click Close × button -> closes cleanly.
		view.split_view
			.open(primary, SplitKind::DualChat, state.generation);
		let (_, _, out) = run_ui_frame(&ctx, &mut view, &mut state, screen, vec![]);
		let close_rect = find_accessible_rect(&out, "Close split view").expect("Close × button");
		out.drop_without_applying_deltas();
		let (_, _, out) = run_ui_frame(
			&ctx,
			&mut view,
			&mut state,
			screen,
			click_events(close_rect.center(), Modifiers::NONE),
		);
		out.drop_without_applying_deltas();
		assert!(
			!view.split_view.is_open(),
			"Close × button should close split view"
		);
	}

	#[test]
	fn side_pane_bounds_stay_within_narrow_viewports() {
		let panes = [
			("people-pane", 180.0, 380.0, 240.0, 280.0),
			("search-pane", 280.0, 560.0, 420.0, 280.0),
			("dm-profile-pane", 260.0, 420.0, 340.0, 280.0),
			(
				"split-view-pane",
				SPLIT_MIN_WIDTH,
				SPLIT_MAX_WIDTH,
				SPLIT_DEFAULT_WIDTH,
				MIN_MAIN_WIDTH,
			),
		];
		for viewport in [1440.0, 1024.0, 760.0, 480.0, 260.0] {
			for (name, min_w, max_w, def_w, min_rem) in panes {
				let (default, range) = clamped_pane_bounds(viewport, min_w, max_w, def_w, min_rem);
				assert!(
					*range.start() <= default && default <= *range.end(),
					"{name} at {viewport}px: default {default} outside {range:?}"
				);
				assert!(
					*range.end() <= viewport,
					"{name} at {viewport}px: max {} exceeds viewport",
					range.end()
				);
				assert!(
					*range.start() > 0.0,
					"{name} at {viewport}px: min collapsed to {}",
					range.start()
				);
			}
			let (stage_def, stage_range) = voice_stage_split_bounds(viewport);
			assert!(
				*stage_range.start() <= stage_def && stage_def <= *stage_range.end(),
				"voice-stage at {viewport}px: default {stage_def} outside {stage_range:?}"
			);
			assert!(
				*stage_range.end() <= viewport,
				"voice-stage at {viewport}px: max {} exceeds viewport",
				stage_range.end()
			);
			if viewport >= 960.0 {
				let min_chat = viewport - *stage_range.end();
				let max_chat = viewport - *stage_range.start();
				assert!((min_chat - VOICE_CHAT_MIN_WIDTH).abs() < 0.01);
				assert!((max_chat - VOICE_CHAT_MAX_WIDTH).abs() < 0.01);
			}
		}
	}
}
