use crate::channel::marks::{self as channel_marks, Emphasis};
use crate::design::LazyHover;
use crate::{MessagingUi, design};
use client_core::{
	Command, State,
	auth::AuthState,
	voice::{Participant, Phase, RosterEntry},
};
use egui::RichText;
use model::{
	Id,
	server_admin::VoiceChange,
	voice_settings::{CameraFrameRate, InputProfile, NoiseSuppression},
};

/// Local mutes share the 64 per-user volume slots sent to the mixer.
const MAX_USER_MUTES: usize = 64;

/// Maximum number of retained voice join/leave/switch/mute/deafen events in [`VoiceChannelLogState`].
pub(crate) const MAX_VOICE_LOG_ENTRIES: usize = 200;

/// Maximum number of retained shaped stage/overlay label galleys in [`VoiceLabelCache`].
const MAX_VOICE_LABEL_CACHE: usize = 32;

/// Bounded ring cache of shaped `egui::Galley`s for hot voice stage name badges and labels.
#[derive(Default)]
pub(crate) struct VoiceLabelCache {
	entries: Vec<(u64, std::sync::Arc<egui::Galley>)>,
	cursor: usize,
}

impl VoiceLabelCache {
	fn get_or_insert(
		&mut self,
		key: u64,
		build: impl FnOnce() -> std::sync::Arc<egui::Galley>,
	) -> std::sync::Arc<egui::Galley> {
		if let Some((_, galley)) = self.entries.iter().find(|(k, _)| *k == key) {
			return galley.clone();
		}
		let galley = build();
		if self.entries.len() < MAX_VOICE_LABEL_CACHE {
			self.entries.push((key, galley.clone()));
		} else {
			self.entries[self.cursor] = (key, galley.clone());
			self.cursor = (self.cursor + 1) % MAX_VOICE_LABEL_CACHE;
		}
		galley
	}
}

/// Deferred stream watch change emitted by stage tile or bar interactions.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WatchRequest {
	Start(Id),
	Stop(Id),
	StopAll,
}

/// Voice state transition recorded by `PowerModuleId::VoiceChannelLog`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum VoiceLogKind {
	Joined,
	Left,
	Switched,
	Muted,
	Unmuted,
	Deafened,
	Undeafened,
}

impl VoiceLogKind {
	pub(crate) const fn label(self) -> &'static str {
		match self {
			Self::Joined => "Joined",
			Self::Left => "Left",
			Self::Switched => "Switched",
			Self::Muted => "Muted",
			Self::Unmuted => "Unmuted",
			Self::Deafened => "Deafened",
			Self::Undeafened => "Undeafened",
		}
	}
}

/// One timestamped voice event stored in the bounded ring buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct VoiceLogEntry {
	pub timestamp: String,
	pub user_name: String,
	pub channel_name: String,
	pub kind: VoiceLogKind,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct VoiceParticipantSnapshot {
	name: String,
	muted: bool,
	deafened: bool,
}

/// Bounded in-memory voice event log (`VecDeque` capped at [`MAX_VOICE_LOG_ENTRIES`]).
#[derive(Default)]
pub(crate) struct VoiceChannelLogState {
	pub open: bool,
	pub entries: std::collections::VecDeque<VoiceLogEntry>,
	tracked_channel: Option<Id>,
	snapshot: std::collections::BTreeMap<Id, VoiceParticipantSnapshot>,
}

impl VoiceChannelLogState {
	/// Appends an entry while strictly enforcing the [`MAX_VOICE_LOG_ENTRIES`] ring buffer cap.
	pub(crate) fn push_entry(&mut self, entry: VoiceLogEntry) {
		while self.entries.len() >= MAX_VOICE_LOG_ENTRIES {
			self.entries.pop_front();
		}
		self.entries.push_back(entry);
	}

	pub(crate) fn clear(&mut self) {
		self.entries.clear();
	}

	pub(crate) fn reset_tracking(&mut self) {
		self.tracked_channel = None;
		self.snapshot.clear();
	}
}

fn current_voice_log_timestamp() -> String {
	let now = time::OffsetDateTime::now_local().unwrap_or_else(|_| time::OffsetDateTime::now_utc());
	format!("{:02}:{:02}:{:02}", now.hour(), now.minute(), now.second())
}

pub(super) struct VoiceDrag(pub Id, pub Id, pub Id);

pub(super) struct CallSwitch {
	from: (Id, u64),
	channel: Id,
	ring: bool,
	generation: u64,
	confirmed_at: Option<std::time::Instant>,
	audio: Option<(bool, bool)>,
	/// Server whose voice channel opens once the switch starts the join (a profile's Join).
	open: Option<Id>,
}

/// Corner placement for the floating in-app Picture-in-Picture voice/stream card.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PipCorner {
	TopLeft,
	TopRight,
	BottomLeft,
	#[default]
	BottomRight,
}

impl PipCorner {
	const MARGIN: f32 = 16.0;

	fn anchor_pos(self, screen: egui::Rect, size: egui::Vec2, top_inset: f32) -> egui::Pos2 {
		let min_x = screen.left() + Self::MARGIN;
		let max_x = (screen.right() - Self::MARGIN - size.x).max(min_x);
		let min_y = screen.top() + top_inset.max(Self::MARGIN);
		let max_y = (screen.bottom() - Self::MARGIN - size.y).max(min_y);
		match self {
			Self::TopLeft => egui::pos2(min_x, min_y),
			Self::TopRight => egui::pos2(max_x, min_y),
			Self::BottomLeft => egui::pos2(min_x, max_y),
			Self::BottomRight => egui::pos2(max_x, max_y),
		}
	}

	fn nearest(screen: egui::Rect, center: egui::Pos2) -> Self {
		let mid = screen.center();
		match (center.x >= mid.x, center.y >= mid.y) {
			(false, false) => Self::TopLeft,
			(true, false) => Self::TopRight,
			(false, true) => Self::BottomLeft,
			(true, true) => Self::BottomRight,
		}
	}
}

/// Framing and zoom mode for focused video and screen-share tiles on the voice stage.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VideoScaleMode {
	/// Preserve entire frame letterboxed inside the tile.
	#[default]
	Fit,
	/// Crop edges to fill the tile edge to edge without distortion.
	Cover,
	/// Zoom 1.5x into the frame with drag-to-pan support.
	Zoom150,
	/// Zoom 2.0x into the frame with drag-to-pan support.
	Zoom200,
}

impl VideoScaleMode {
	pub const ALL: [Self; 4] = [Self::Fit, Self::Cover, Self::Zoom150, Self::Zoom200];

	pub const fn label(self) -> &'static str {
		match self {
			Self::Fit => "Fit",
			Self::Cover => "Cover",
			Self::Zoom150 => "1.5×",
			Self::Zoom200 => "2.0×",
		}
	}

	pub const fn zoom_factor(self) -> f32 {
		match self {
			Self::Fit | Self::Cover => 1.0,
			Self::Zoom150 => 1.5,
			Self::Zoom200 => 2.0,
		}
	}

	pub const fn is_zoomed(self) -> bool {
		matches!(self, Self::Zoom150 | Self::Zoom200)
	}

	/// Computes `(destination_rect, uv_rect)` inside `container` for an `image` of size `image`,
	/// preserving aspect ratio with optional zoom, clamped `pan` offset, and horizontal `mirror`.
	pub fn uv_and_rect(
		self,
		container: egui::Rect,
		image: egui::Vec2,
		pan: egui::Vec2,
		mirror: bool,
	) -> (egui::Rect, egui::Rect) {
		let mut default_uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
		if mirror {
			std::mem::swap(&mut default_uv.min.x, &mut default_uv.max.x);
		}
		if image.x <= 0.0 || image.y <= 0.0 || container.width() <= 0.0 || container.height() <= 0.0
		{
			return (container, default_uv);
		}
		match self {
			Self::Fit => (design::fit_rect(container, image), default_uv),
			Self::Cover => {
				let mut uv = design::cover_uv(image, container.size());
				if mirror {
					std::mem::swap(&mut uv.min.x, &mut uv.max.x);
				}
				(container, uv)
			}
			Self::Zoom150 | Self::Zoom200 => {
				let zoom = self.zoom_factor();
				let fit_scale = (container.width() / image.x).min(container.height() / image.y);
				let scaled = image * (fit_scale * zoom);
				let dest_size = egui::vec2(
					scaled.x.min(container.width()),
					scaled.y.min(container.height()),
				);
				let dest = egui::Rect::from_center_size(container.center(), dest_size);
				let vis = egui::vec2(
					(dest_size.x / scaled.x).clamp(0.05, 1.0),
					(dest_size.y / scaled.y).clamp(0.05, 1.0),
				);
				let clamped = self.clamp_pan_for_vis(vis, pan);
				let center = egui::pos2(0.5 + clamped.x, 0.5 + clamped.y);
				let mut uv = egui::Rect::from_center_size(center, vis);
				if mirror {
					std::mem::swap(&mut uv.min.x, &mut uv.max.x);
				}
				(dest, uv)
			}
		}
	}

	/// Clamps normalized UV pan offsets so the viewport stays within `[0, 1]`.
	pub fn clamp_pan(
		self,
		container: egui::Rect,
		image: egui::Vec2,
		pan: egui::Vec2,
	) -> egui::Vec2 {
		if !self.is_zoomed()
			|| image.x <= 0.0
			|| image.y <= 0.0
			|| container.width() <= 0.0
			|| container.height() <= 0.0
		{
			return egui::Vec2::ZERO;
		}
		let fit_scale = (container.width() / image.x).min(container.height() / image.y);
		let scaled = image * (fit_scale * self.zoom_factor());
		let dest_size = egui::vec2(
			scaled.x.min(container.width()),
			scaled.y.min(container.height()),
		);
		let vis = egui::vec2(
			(dest_size.x / scaled.x).clamp(0.05, 1.0),
			(dest_size.y / scaled.y).clamp(0.05, 1.0),
		);
		self.clamp_pan_for_vis(vis, pan)
	}

	fn clamp_pan_for_vis(self, vis: egui::Vec2, pan: egui::Vec2) -> egui::Vec2 {
		let max_x = ((1.0 - vis.x) * 0.5).max(0.0);
		let max_y = ((1.0 - vis.y) * 0.5).max(0.0);
		egui::vec2(pan.x.clamp(-max_x, max_x), pan.y.clamp(-max_y, max_y))
	}
}

/// Session-scoped layout controls for the inline and detached pop-out voice stages.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StageViewState {
	/// Hide audio-only participant tiles while at least one video or screen-share tile is present.
	pub hide_non_video: bool,
	/// Hide the local user's self-view camera tile locally without turning off the camera.
	pub hide_self_camera_preview: bool,
	/// Participants whose incoming video feed is disabled locally on this device.
	pub disabled_video_users: std::collections::BTreeSet<Id>,
	/// Explicitly pinned / spotlighted participant or video tile kept in the main focus slot.
	pub pinned_tile: Option<StageFocus>,
	/// Framing / zoom mode applied to the focused video or screen-share tile.
	pub video_scale_mode: VideoScaleMode,
	/// Normalized UV pan offset when zoomed into a focused video or screen-share tile.
	pub video_pan: egui::Vec2,
}

impl StageViewState {
	pub fn set_scale_mode(&mut self, mode: VideoScaleMode) {
		self.video_scale_mode = mode;
		if !mode.is_zoomed() {
			self.video_pan = egui::Vec2::ZERO;
		}
	}

	pub fn toggle_pin(&mut self, target: StageFocus) {
		if self.pinned_tile == Some(target) {
			self.pinned_tile = None;
		} else {
			self.pinned_tile = Some(target);
		}
		self.video_pan = egui::Vec2::ZERO;
	}

	pub fn clear_call_ephemeral(&mut self) {
		self.pinned_tile = None;
		self.video_pan = egui::Vec2::ZERO;
	}
}

impl MessagingUi {
	pub(super) fn active_stage_focus(&self) -> Option<StageFocus> {
		self.voice_stage.pinned_tile.or(self.voice_focus)
	}

	pub(super) fn exit_voice_fullscreen(&mut self) {
		if let Some((_, ctx, previous, focus)) = self.voice_fullscreen.take() {
			self.voice_fullscreen_request = Some(previous);
			ctx.memory_mut(|memory| memory.request_focus(focus));
			ctx.request_repaint();
		}
	}

	pub fn is_voice_fullscreen(&self) -> bool {
		self.voice_fullscreen.is_some()
	}

	/// Synchronize detached pop-out and in-app PiP state with the active voice call lifecycle.
	///
	/// Automatically closes the pop-out window and clears PiP dismissal when the call ends or fails.
	pub(crate) fn sync_voice_popout_state(&mut self, state: &State) {
		match state
			.voice
			.active
			.as_ref()
			.filter(|call| call.phase != Phase::Failed)
		{
			Some(call) => {
				if self
					.voice_pip_dismissed_call
					.is_some_and(|key| key != (call.channel, call.request))
				{
					self.voice_pip_dismissed_call = None;
					self.voice_pip_drag_pos = None;
				}
			}
			None => {
				self.voice_popout_open = false;
				self.voice_pip_dismissed_call = None;
				self.voice_pip_drag_pos = None;
				self.voice_stream_muted_ids.clear();
				self.voice_stream_volumes.clear();
				self.voice_stage.clear_call_ephemeral();
			}
		}
	}

	/// Active call channel currently detached into the multi-screen OS pop-out window.
	pub(crate) fn active_voice_popout_channel(&self, state: &State) -> Option<Id> {
		if !self.voice_popout_open {
			return None;
		}
		state
			.voice
			.active
			.as_ref()
			.filter(|call| call.phase != Phase::Failed)
			.map(|call| call.channel)
	}

	pub(crate) fn is_voice_popped_out(&self, state: &State, channel: Id) -> bool {
		self.active_voice_popout_channel(state) == Some(channel)
	}

	pub(crate) fn open_voice_popout(&mut self) {
		self.exit_voice_fullscreen();
		self.voice_popout_open = true;
		self.voice_pip_drag_pos = None;
	}

	pub(crate) fn close_voice_popout(&mut self) {
		self.voice_popout_open = false;
	}

	/// Whether the compact in-app floating Picture-in-Picture card should appear.
	pub(crate) fn should_show_voice_pip(&self, state: &State) -> bool {
		let Some(call) = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.phase != Phase::Failed)
		else {
			return false;
		};
		if self.voice_popout_open || self.is_voice_fullscreen() {
			return false;
		}
		if self.voice_pip_dismissed_call == Some((call.channel, call.request)) {
			return false;
		}
		if self.settings.open || self.server_settings.is_open() {
			return false;
		}
		state.selected != Some(call.channel)
	}

	/// The fullscreen share's call channel, while it is still the tile the stage would show.
	fn voice_fullscreen_channel(&self, state: &State) -> Option<Id> {
		let (focus, _, _, _) = self.voice_fullscreen.as_ref()?;
		state
			.voice
			.active
			.as_ref()
			.filter(|call| {
				call.phase != Phase::Failed
					&& match focus {
						StageFocus::LocalScreen => {
							self.screen.context
								== Some((state.generation, call.channel, call.request))
								&& self.screen.busy && (self.screen.preview.is_some()
								|| self.screen.preview_paused)
						}
						StageFocus::Stream(user) => call.is_watching(*user),
						StageFocus::Participant(_) => false,
					}
			})
			.map(|call| call.channel)
	}

	pub(super) fn show_fullscreen_voice(&mut self, ctx: &egui::Context, state: &mut State) -> bool {
		let Some((focus, _, _, _)) = self.voice_fullscreen else {
			return false;
		};
		let Some(channel) = self.voice_fullscreen_channel(state) else {
			self.exit_voice_fullscreen();
			return false;
		};
		let screen = ctx.content_rect();
		let id = egui::Id::unique("voice-fullscreen");
		let has_foreground_modal = self
			.voice_switch
			.as_ref()
			.is_some_and(|switch| switch.confirmed_at.is_none());
		let mut exit = false;
		let overlay = egui::Modal::new(id)
			.area(
				egui::Modal::default_area(id)
					.anchor(egui::Align2::LEFT_TOP, egui::Vec2::ZERO)
					.fade_in(false),
			)
			.backdrop_color(egui::Color32::BLACK)
			.frame(egui::Frame::NONE)
			.show(ctx, |ui| {
				ui.set_min_size(screen.size());
				let rect = egui::Rect::from_min_size(screen.min, screen.size());
				ui.painter().rect_filled(rect, 0, STAGE_FILL);
				match focus {
					StageFocus::LocalScreen => self.screen_tile(ui, rect, false, true),
					StageFocus::Stream(user) => {
						self.stream_tile(ui, state, rect, channel, user, true, true)
					}
					StageFocus::Participant(_) => unreachable!("validated screen share"),
				}
				self.video_scale_selector(ui, rect, true);
				let button = ui.put(
					egui::Rect::from_min_size(
						rect.right_top() + egui::vec2(-52.0, 12.0),
						egui::Vec2::splat(40.0),
					),
					egui::Button::new("")
						.fill(egui::Color32::from_black_alpha(180))
						.corner_radius(8),
				);
				crate::icons::paint(
					ui.painter(),
					crate::icons::Icon::Close,
					button.rect.shrink(9.0),
					egui::Color32::WHITE,
				);
				button.widget_info(|| {
					egui::WidgetInfo::labeled(egui::Role::Button, true, "Exit fullscreen")
				});
				exit |= button
					.on_hover_text_with(|| "Exit fullscreen (Esc)".to_owned())
					.clicked();
			});
		// "Stop watching" inside the fullscreen tile applies now, not after leaving fullscreen.
		self.apply_watch_request(state);
		// Let open popups (e.g. Stream audio) and foreground confirmation modals (e.g. Switch
		// call) consume Escape before fullscreen exits.
		let modal_layer = egui::LayerId::new(egui::Order::Foreground, id);
		let modal_close = if has_foreground_modal {
			false
		} else {
			overlay.should_close()
		};
		let escape_exit = !has_foreground_modal
			&& !overlay.any_popup_open
			&& !egui::Popup::is_any_open(ctx)
			&& ctx.memory(|m| {
				let top = m.top_modal_layer();
				top.is_none() || top == Some(modal_layer)
			}) && ctx
			.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
		exit |= modal_close || escape_exit || self.voice_fullscreen_channel(state).is_none();
		if exit {
			self.exit_voice_fullscreen();
		}
		true
	}

	/// Floating incoming-call overlay shown above fullscreen voice or attachment video so calls
	/// can be answered or declined without leaving fullscreen blind.
	pub(super) fn show_fullscreen_incoming_call(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		commands: &mut Vec<Command>,
		fullscreen_modal_id: &str,
	) {
		let Some(channel) = state.voice.incoming else {
			return;
		};
		let colors = design::palette_for(ctx);
		let shadow = ctx.style_of(ctx.theme()).visuals.window_shadow;
		let unavailable = self.call_unavailable(state, channel);
		let area_id = egui::Id::unique("fullscreen-incoming-call");
		let mut answer_clicked = false;
		let mut decline_clicked = false;
		egui::Area::new(area_id)
			.anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 16.0))
			.order(egui::Order::Foreground)
			.show(ctx, |ui| {
				egui::Frame::new()
					.fill(colors.raised.to_opaque())
					.stroke(egui::Stroke::new(1.0, colors.border))
					.corner_radius(12)
					.shadow(shadow)
					.inner_margin(egui::Margin::symmetric(14, 10))
					.show(ui, |ui| {
						ui.set_max_width(400.0);
						ui.horizontal(|ui| {
							ui.spacing_mut().item_spacing.x = 12.0;
							let conversation = state.channel(channel);
							let name = conversation.map_or("Direct message", |c| c.name.as_str());
							match conversation {
								Some(group) if group.kind == 3 => {
									self.avatars.show_group(ui, group, 36.0, state.demo);
								}
								Some(dm) if dm.kind == 1 && !dm.recipients.is_empty() => {
									self.avatars.show(ui, &dm.recipients[0], 36.0, state.demo);
								}
								_ => {
									design::avatar(ui, name, 36.0);
								}
							}
							ui.vertical(|ui| {
								ui.spacing_mut().item_spacing.y = 2.0;
								ui.add(
									egui::Label::new(
										design::semibold(ui, name, 14.0).color(colors.text_strong),
									)
									.truncate()
									.selectable(false),
								);
								ui.label(
									RichText::new(crate::i18n::translate_if_key(
										unavailable.unwrap_or("voice-call-bar-incoming-call"),
									))
									.size(12.0)
									.color(colors.muted),
								);
							});
							let answer = round_action(
								ui,
								crate::icons::Icon::Phone,
								colors.positive,
								unavailable.is_none(),
								"Answer",
							)
							.on_disabled_hover_text(unavailable.unwrap_or(""));
							if answer.clicked() {
								answer_clicked = true;
							}
							let decline = round_action(
								ui,
								crate::icons::Icon::HangUp,
								colors.danger,
								!state.demo,
								"Decline",
							);
							if decline.clicked() {
								decline_clicked = true;
							}
						});
					});
			});
		ctx.set_sublayer(
			egui::LayerId::new(
				egui::Order::Foreground,
				egui::Id::unique(fullscreen_modal_id),
			),
			egui::LayerId::new(egui::Order::Foreground, area_id),
		);
		if decline_clicked && let Some(command) = state.decline_call() {
			commands.push(command);
		}
		if answer_clicked {
			self.request_call(state, channel, false, commands);
			// If the call started immediately (no Switch-Call confirmation pending), leave
			// fullscreen so the answered call stage is visible.
			if self.voice_switch.is_none() {
				self.exit_voice_fullscreen();
				self.timeline.video.exit_fullscreen();
			}
		}
	}

	/// Compact top panel replacing the inline voice stage while detached in the OS pop-out window.
	pub(super) fn voice_popout_banner_panel(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		channel: Id,
	) {
		let colors = design::palette(ui);
		egui::Panel::top("voice-popout-banner")
			.show_separator_line(false)
			.frame(
				egui::Frame::new()
					.fill(colors.chat)
					.inner_margin(egui::Margin::symmetric(12, 8)),
			)
			.show(ui, |ui| {
				self.voice_popout_banner(ui, state, channel);
			});
	}

	/// Streamlined Voice Mode top bar shown while Voice Mode is active during a call.
	/// Keeps mic/deafen/leave accessible and provides a clear one-click "Exit Voice Mode" pill.
	pub(super) fn voice_mode_bar(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let Some(call) = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.phase != Phase::Failed)
		else {
			return;
		};
		let channel_id = call.channel;
		let guild_id = call.guild;
		let colors = design::palette(ui);
		let channel_name = state
			.channel(channel_id)
			.map_or("Voice call", |c| c.name.as_str());
		let guild_name = guild_id
			.and_then(|id| state.guild(id))
			.map(|g| g.name.as_str());
		let heading = match guild_name {
			Some(guild) => format!("Voice Mode · {channel_name} / {guild}"),
			None => format!("Voice Mode · {channel_name}"),
		};
		let can_speak = state.can_speak(channel_id);
		let deafened = self.voice_deafened;
		let muted = self.voice_muted || deafened || !can_speak;
		let voice_toggles = self.controls_enabled(state) || state.demo;
		let mut mute_clicked = false;
		let mut deafen_clicked = false;
		let mut leave_clicked = false;
		let mut open_stage = false;
		let mut exit_voice_mode = false;
		let bar_height = if self.minimal_mode { 40.0 } else { 44.0 };
		egui::Panel::top("voice-mode-bar")
			.exact_size(bar_height)
			.show_separator_line(false)
			.frame(
				egui::Frame::new()
					.fill(colors.sidebar)
					.inner_margin(egui::Margin::symmetric(12, 0)),
			)
			.show(ui, |ui| {
				let rect = ui.max_rect();
				ui.painter().hline(
					rect.x_range().expand(12.0),
					rect.bottom(),
					egui::Stroke::new(1.0, colors.border),
				);
				ui.horizontal_centered(|ui| {
					ui.spacing_mut().item_spacing.x = 8.0;
					let (icon_rect, _) =
						ui.allocate_exact_size(egui::Vec2::splat(24.0), egui::Sense::hover());
					ui.painter().rect_filled(icon_rect, 6, colors.raised);
					crate::icons::paint(
						ui.painter(),
						crate::icons::Icon::InCall,
						icon_rect.shrink(5.0),
						colors.positive,
					);
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.spacing_mut().item_spacing.x = 6.0;
						let exit_btn = ui.add(
							egui::Button::new(
								design::medium(ui, "Exit Voice Mode", 13.0)
									.color(colors.accent_text),
							)
							.fill(colors.accent)
							.corner_radius(14)
							.min_size(egui::vec2(124.0, 28.0)),
						);
						exit_btn.widget_info(|| {
							egui::WidgetInfo::labeled(egui::Role::Button, true, "Exit Voice Mode")
						});
						if exit_btn
							.on_hover_text_with(|| {
								"Restore server rail, channel sidebar, and member list".to_owned()
							})
							.clicked()
						{
							exit_voice_mode = true;
						}
						if state.selected != Some(channel_id) {
							let stage_btn = ui.add(
								egui::Button::new(
									design::medium(ui, "Open Stage", 12.5)
										.color(colors.text_strong),
								)
								.fill(colors.raised)
								.corner_radius(14)
								.min_size(egui::vec2(92.0, 28.0)),
							);
							if stage_btn
								.on_hover_text_with(|| {
									"Switch to the active voice channel stage".to_owned()
								})
								.clicked()
							{
								open_stage = true;
							}
						}
						let leave = ui
							.add_enabled_ui(!state.demo, |ui| {
								crate::icons::button(
									ui,
									crate::icons::Icon::HangUp,
									28.0,
									&crate::i18n::translate("voice-voice-card-section-disconnect"),
								)
							})
							.inner;
						if leave.clicked() {
							leave_clicked = true;
						}
						let deafen = pip_icon_button(
							ui,
							if deafened {
								crate::icons::Icon::HeadphonesSlash
							} else {
								crate::icons::Icon::Headphones
							},
							28.0,
							voice_toggles,
							deafened,
							if deafened {
								colors.danger
							} else {
								colors.text_strong
							},
							colors.hover,
							if deafened { "Undeafen" } else { "Deafen" },
							if deafened {
								"Turn on call audio"
							} else {
								"Mute incoming call audio and microphone"
							},
						);
						if deafen.clicked() {
							deafen_clicked = true;
						}
						let mic = pip_icon_button(
							ui,
							if muted {
								crate::icons::Icon::MicrophoneSlash
							} else {
								crate::icons::Icon::Microphone
							},
							28.0,
							voice_toggles && (can_speak || state.demo),
							muted,
							if muted {
								colors.danger
							} else {
								colors.text_strong
							},
							colors.hover,
							if muted { "Unmute" } else { "Mute" },
							if muted {
								"Turn on microphone"
							} else {
								"Turn off microphone"
							},
						);
						if mic.clicked() {
							mute_clicked = true;
						}
						ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
							ui.add(
								egui::Label::new(
									design::semibold(ui, &heading, 13.5).color(colors.text_strong),
								)
								.truncate()
								.selectable(false),
							);
						});
					});
				});
			});
		if exit_voice_mode {
			self.voice_mode = false;
			ui.ctx().request_repaint();
		}
		if open_stage {
			self.guild = guild_id;
			if state.selected != Some(channel_id)
				&& let Some(command) = state.select(channel_id)
			{
				commands.push(command);
			}
			self.navigation_channel = Some(channel_id);
		}
		for (clicked, deafen) in [(mute_clicked, false), (deafen_clicked, true)] {
			if clicked {
				let (muted, deafened) = self.toggle_voice(deafen);
				if let Some(command) = state.set_call_mute(muted, deafened) {
					commands.push(command);
				}
			}
		}
		if leave_clicked && let Some(command) = state.leave_call() {
			commands.push(command);
		}
	}

	/// Banner shown inside the main window whenever the active voice/stream stage is popped out.
	pub(super) fn voice_popout_banner(&mut self, ui: &mut egui::Ui, state: &State, channel: Id) {
		let colors = design::palette(ui);
		let detail = self.voice_popout_summary(state, channel);
		let mut bring_back = false;
		egui::Frame::new()
			.fill(colors.raised)
			.stroke(egui::Stroke::new(1.0, colors.border))
			.corner_radius(10)
			.inner_margin(egui::Margin::symmetric(12, 8))
			.show(ui, |ui| {
				ui.set_width(ui.available_width());
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 10.0;
					let (icon_rect, _) =
						ui.allocate_exact_size(egui::Vec2::splat(28.0), egui::Sense::hover());
					ui.painter().rect_filled(icon_rect, 7, colors.base);
					crate::icons::paint(
						ui.painter(),
						crate::icons::Icon::External,
						icon_rect.shrink(6.0),
						colors.positive,
					);
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						let button = ui.add(
							egui::Button::new(
								design::medium(ui, "Bring Back", 13.0).color(colors.accent_text),
							)
							.fill(colors.accent)
							.corner_radius(8)
							.min_size(egui::vec2(96.0, 28.0)),
						);
						button.widget_info(|| {
							egui::WidgetInfo::labeled(
								egui::Role::Button,
								true,
								"Bring Back voice & stream to main window",
							)
						});
						if button
							.on_hover_text_with(|| {
								"Re-attach the voice & stream stage to the main window".to_owned()
							})
							.clicked()
						{
							bring_back = true;
						}
						ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
							ui.vertical(|ui| {
								ui.spacing_mut().item_spacing.y = 1.0;
								ui.add(
									egui::Label::new(
										design::semibold(
											ui,
											"Voice & stream detached in pop-out window",
											13.0,
										)
										.color(colors.text_strong),
									)
									.truncate()
									.selectable(false),
								);
								ui.add(
									egui::Label::new(
										RichText::new(detail).size(12.0).color(colors.muted),
									)
									.truncate()
									.selectable(false),
								);
							});
						});
					});
				});
			});
		if bring_back {
			self.close_voice_popout();
			ui.ctx().request_repaint();
		}
	}

	fn voice_popout_summary(&self, state: &State, channel: Id) -> String {
		let channel_name = state
			.channel(channel)
			.map_or("Voice call", |c| c.name.as_str());
		if let Some(call) = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.channel == channel && call.watching_any())
		{
			if call.watching.len() > 1 {
				format!("Watching {} streams · {channel_name}", call.watching.len())
			} else if let Some(streamer) = call.primary_watched() {
				let streamer_name = participant_user(state, channel, streamer)
					.map_or("Participant", |user| user.name.as_str());
				format!("Watching {streamer_name}'s screen · {channel_name}")
			} else {
				channel_name.to_owned()
			}
		} else if let Some(guild_name) = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.channel == channel)
			.and_then(|call| call.guild)
			.and_then(|id| state.guild(id))
			.map(|guild| guild.name.as_str())
		{
			format!("{channel_name} · {guild_name}")
		} else {
			channel_name.to_owned()
		}
	}

	/// Render the detached multi-screen OS pop-out window while `voice_popout_open` is active.
	///
	/// Uses `show_viewport_immediate` so the secondary OS window shares `&mut self` and every
	/// decoded stream/camera/avatar texture on the same `egui::Context`. Closing the OS window
	/// cleanly re-attaches back into the main window without hanging up the call.
	pub(super) fn show_voice_popout(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		self.sync_voice_popout_state(state);
		let Some(channel) = self.active_voice_popout_channel(state) else {
			return;
		};
		let dm = state
			.voice
			.active
			.as_ref()
			.is_some_and(|call| call.channel == channel && call.guild.is_none());
		let summary = self.voice_popout_summary(state, channel);
		let title = format!("MashCord · {summary}");
		let viewport_id = egui::ViewportId::from_hash_of("mashcord-voice-popout");
		let level = if self.voice_popout_always_on_top {
			egui::WindowLevel::AlwaysOnTop
		} else {
			egui::WindowLevel::Normal
		};
		let builder = egui::ViewportBuilder::default()
			.with_title(title)
			.with_inner_size(egui::vec2(960.0, 580.0))
			.with_min_inner_size(egui::vec2(420.0, 300.0))
			.with_resizable(true)
			.with_decorations(true)
			.with_window_level(level);

		let mut reattach = false;
		ctx.show_viewport_immediate(viewport_id, builder, |ui, class| {
			if class != egui::ViewportClass::EmbeddedWindow
				&& ui.ctx().input(|input| input.viewport().close_requested())
			{
				reattach = true;
			}
			// Keep the pop-out stage dark so video tiles and stage chrome stay high contrast.
			if !ui.visuals().dark_mode {
				ui.visuals_mut().dark_mode = true;
			}
			let colors = design::palette(ui);

			egui::Panel::top("voice-popout-header")
				.show_separator_line(false)
				.frame(
					egui::Frame::new()
						.fill(colors.base)
						.stroke(egui::Stroke::new(1.0, colors.border))
						.inner_margin(egui::Margin::symmetric(12, 8)),
				)
				.show(ui, |ui| {
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 8.0;
						let (dot, _) =
							ui.allocate_exact_size(egui::Vec2::splat(10.0), egui::Sense::hover());
						ui.painter()
							.circle_filled(dot.center(), 4.5, colors.positive);
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							ui.spacing_mut().item_spacing.x = 6.0;
							let reattach_btn = popout_header_button(
								ui,
								crate::icons::Icon::External,
								"Re-attach",
								false,
								"Re-attach voice & stream stage back to the main window",
							);
							if reattach_btn.clicked() {
								reattach = true;
							}
							let pin_active = self.voice_popout_always_on_top;
							let pin_btn = popout_header_button(
								ui,
								crate::icons::Icon::Pin,
								"Always on Top",
								pin_active,
								if pin_active {
									"Unpin pop-out window from staying on top"
								} else {
									"Keep pop-out window above other windows"
								},
							);
							if pin_btn.clicked() {
								self.voice_popout_always_on_top = !pin_active;
								let next_level = if self.voice_popout_always_on_top {
									egui::WindowLevel::AlwaysOnTop
								} else {
									egui::WindowLevel::Normal
								};
								ui.ctx()
									.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
										next_level,
									));
							}
							let hide_non_video = self.voice_stage.hide_non_video;
							let hide_btn = popout_header_button(
								ui,
								crate::icons::Icon::EyeSlash,
								"Hide Non-Video",
								hide_non_video,
								if hide_non_video {
									"Show audio-only participants in the stage"
								} else {
									"Hide audio-only participants while video or streams are active"
								},
							);
							if hide_btn.clicked() {
								self.voice_stage.hide_non_video = !hide_non_video;
							}
							ui.with_layout(
								egui::Layout::left_to_right(egui::Align::Center),
								|ui| {
									ui.add(
										egui::Label::new(
											design::semibold(ui, &summary, 13.0)
												.color(colors.text_strong),
										)
										.truncate()
										.selectable(false),
									);
								},
							);
						});
					});
				});

			egui::CentralPanel::default()
				.frame(egui::Frame::new().fill(colors.base).inner_margin(0))
				.show(ui, |ui| {
					let stage = ui.available_rect_before_wrap();
					let (rect, _) = ui.allocate_exact_size(stage.size(), egui::Sense::hover());
					let notices = self.stage_notices(state, channel, true);
					let bottom = CONTROL_HEIGHT + 2.0 * STAGE_MARGIN;
					let body = egui::Rect::from_min_max(
						rect.left_top() + egui::vec2(STAGE_MARGIN, STAGE_MARGIN),
						egui::pos2(
							rect.right() - STAGE_MARGIN,
							(rect.bottom() - bottom).max(rect.top() + STAGE_MARGIN),
						),
					);
					let mut body_ui = ui.new_child(
						egui::UiBuilder::new()
							.max_rect(body)
							.layout(egui::Layout::top_down(egui::Align::Min)),
					);
					body_ui.set_clip_rect(body.intersect(ui.clip_rect()));
					stage_notices(&mut body_ui, &notices);
					call_failure(
						&mut body_ui,
						state
							.voice
							.active
							.as_ref()
							.filter(|c| c.channel == channel)
							.and_then(|c| c.error),
						colors.text_strong,
					);
					let entries = stage_participants(state, channel);
					if !entries.is_empty() {
						self.voice_chrome_hidden = 0.0;
						self.participant_tiles(&mut body_ui, state, channel, &entries, dm);
					}
					self.apply_watch_request(state);
					let bar = egui::Rect::from_min_max(
						egui::pos2(rect.left(), rect.bottom() - bottom),
						rect.right_bottom(),
					);
					let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(
						egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
					));
					self.call_controls(&mut bar_ui, state, channel, commands, true);
				});
		});

		self.apply_watch_request(state);
		if reattach || state.voice.active.is_none() {
			self.close_voice_popout();
			ctx.request_repaint();
		}
	}

	/// Floating in-app Picture-in-Picture card when connected to a call and browsing another channel.
	pub(super) fn show_voice_pip(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		if !self.should_show_voice_pip(state) {
			return;
		}
		let Some(call) = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.phase != Phase::Failed)
		else {
			return;
		};
		let channel = call.channel;
		let guild = call.guild;
		let call_request = call.request;
		let watched_count = call.watching.len();
		let watching = match self.voice_focus {
			Some(StageFocus::Stream(user)) if call.is_watching(user) => Some(user),
			_ => call.primary_watched(),
		};
		let pip_stream_tex = watching.and_then(|streamer| self.stream_view(streamer).copied());
		let local_camera = call.camera && !self.voice_stage.hide_self_camera_preview;
		let has_video = pip_stream_tex.is_some()
			|| (self.screen.context == Some((state.generation, channel, call_request))
				&& self.screen.busy
				&& self.screen.preview.is_some())
			|| !self.voice_remote_video.is_empty()
			|| (local_camera && self.voice_camera_preview.is_some());
		let card_size = if has_video {
			egui::vec2(288.0, 206.0)
		} else {
			egui::vec2(268.0, 146.0)
		};
		let screen = ctx.content_rect();
		let top_inset = if self.shows_title_bar() { 68.0 } else { 20.0 };
		let default_pos = self
			.voice_pip_corner
			.anchor_pos(screen, card_size, top_inset);
		let origin = self.voice_pip_drag_pos.unwrap_or(default_pos);
		let clamped_origin = egui::pos2(
			origin.x.clamp(
				screen.left() + PipCorner::MARGIN,
				(screen.right() - PipCorner::MARGIN - card_size.x)
					.max(screen.left() + PipCorner::MARGIN),
			),
			origin.y.clamp(
				screen.top() + top_inset.max(PipCorner::MARGIN),
				(screen.bottom() - PipCorner::MARGIN - card_size.y)
					.max(screen.top() + top_inset.max(PipCorner::MARGIN)),
			),
		);

		let channel_name = state
			.channel(channel)
			.map_or("Voice call", |c| c.name.as_str())
			.to_owned();
		let mut dismiss = false;
		let mut open_popout = false;
		let mut jump_to_channel = false;
		let mut mute_clicked = false;
		let mut leave_clicked = false;

		let area_resp = egui::Area::new(egui::Id::unique("voice-pip-card"))
			.order(egui::Order::Middle)
			.constrain(true)
			.fade_in(false)
			.default_size(card_size)
			.fixed_pos(clamped_origin)
			.show(ctx, |ui| {
				let colors = design::palette(ui);
				let frame = egui::Frame::new()
					.fill(colors.raised)
					.stroke(egui::Stroke::new(1.0, colors.border))
					.corner_radius(12)
					.shadow(ui.visuals().popup_shadow)
					.inner_margin(egui::Margin::same(8));
				frame.show(ui, |ui| {
					ui.set_width(card_size.x - 16.0);
					ui.spacing_mut().item_spacing.y = 6.0;

					// Header: draggable strip + dismiss button.
					let header_resp = ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 6.0;
						let (dot, _) =
							ui.allocate_exact_size(egui::Vec2::splat(8.0), egui::Sense::hover());
						ui.painter()
							.circle_filled(dot.center(), 4.0, colors.positive);
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							let close = pip_icon_button(
								ui,
								crate::icons::Icon::Close,
								24.0,
								true,
								false,
								colors.muted,
								colors.hover,
								"Dismiss PiP",
								"Hide Picture-in-Picture for this call",
							);
							if close.clicked() {
								dismiss = true;
							}
							ui.with_layout(
								egui::Layout::left_to_right(egui::Align::Center),
								|ui| {
									ui.add(
										egui::Label::new(
											design::semibold(ui, &channel_name, 12.0)
												.color(colors.text_strong),
										)
										.truncate()
										.selectable(false),
									);
								},
							);
						});
					});
					let drag_rect = egui::Rect::from_min_max(
						header_resp.response.rect.min,
						egui::pos2(
							(header_resp.response.rect.right() - 28.0)
								.max(header_resp.response.rect.left() + 16.0),
							header_resp.response.rect.bottom(),
						),
					);
					let drag = ui.interact(
						drag_rect,
						ui.scope_id().with("voice-pip-drag"),
						egui::Sense::drag(),
					);
					if drag.dragged() {
						let current = self.voice_pip_drag_pos.unwrap_or(clamped_origin);
						self.voice_pip_drag_pos = Some(current + drag.drag_delta());
					}
					if drag.drag_stopped() {
						let final_origin = self.voice_pip_drag_pos.take().unwrap_or(clamped_origin);
						let final_center = final_origin + card_size * 0.5;
						self.voice_pip_corner = PipCorner::nearest(screen, final_center);
					}
					if drag.hovered() || drag.dragged() {
						ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
					}

					// Preview body: live video/stream or compact active-speaker avatars.
					let preview_height = if has_video { 118.0 } else { 58.0 };
					let (preview_rect, preview_resp) = ui.allocate_exact_size(
						egui::vec2(ui.available_width(), preview_height),
						egui::Sense::click(),
					);
					ui.painter().rect_filled(preview_rect, 8, colors.base);
					if let Some(tex) = pip_stream_tex {
						let content = design::fit_rect(preview_rect, tex.size);
						ui.put(
							content,
							egui::Image::from_texture((tex.id, content.size())).corner_radius(8),
						);
						let badge_text = if watched_count > 1 {
							format!("LIVE · {watched_count}")
						} else {
							"LIVE".to_owned()
						};
						let badge_width = if watched_count > 1 { 54.0 } else { 34.0 };
						let badge = egui::Rect::from_min_size(
							preview_rect.left_top() + egui::vec2(6.0, 6.0),
							egui::vec2(badge_width, 16.0),
						);
						ui.painter().rect_filled(badge, 4, colors.badge_fill());
						ui.painter().text(
							badge.center(),
							egui::Align2::CENTER_CENTER,
							badge_text,
							egui::FontId::new(10.0, design::medium_family(ui.ctx())),
							colors.accent_text,
						);
					} else if self.screen.context == Some((state.generation, channel, call_request))
						&& self.screen.busy
						&& let Some(tex) = self.screen.preview.as_ref()
					{
						let content = design::fit_rect(preview_rect, tex.resolution_vec2());
						ui.put(
							content,
							egui::Image::from_texture((tex.id(), content.size())).corner_radius(8),
						);
					} else if let Some((_, tex)) = self.voice_remote_video.first() {
						let content = design::fit_rect(preview_rect, tex.size);
						ui.put(
							content,
							egui::Image::from_texture((tex.id, content.size())).corner_radius(8),
						);
					} else if local_camera && let Some(tex) = self.voice_camera_preview.as_ref() {
						let content = design::fit_rect(preview_rect, tex.resolution_vec2());
						ui.put(
							content,
							egui::Image::from_texture((tex.id(), content.size())).corner_radius(8),
						);
					} else {
						// Audio-only or connecting stream: show active speaker avatars.
						let mut entries = stage_participants(state, channel);
						entries.sort_by_key(|entry| {
							!self.is_speaking(state, channel, &entry.participant)
						});
						let shown = entries.len().min(4);
						if shown > 0 {
							let avatar_size = 34.0;
							let gap = 8.0;
							let row_w =
								shown as f32 * avatar_size + (shown.saturating_sub(1)) as f32 * gap;
							let mut x = preview_rect.center().x - row_w * 0.5;
							let y = preview_rect.center().y - avatar_size * 0.5;
							for entry in entries.iter().take(shown) {
								let (user, name) = resolve_member(state, entry);
								let a_rect = egui::Rect::from_min_size(
									egui::pos2(x, y),
									egui::Vec2::splat(avatar_size),
								);
								x += avatar_size + gap;
								let mut a_ui =
									ui.new_child(egui::UiBuilder::new().max_rect(a_rect));
								let avatar = if let Some(user) = user {
									self.avatars.show(&mut a_ui, user, avatar_size, state.demo)
								} else {
									design::avatar(&mut a_ui, name, avatar_size)
								};
								if self.is_speaking(state, channel, &entry.participant) {
									ui.painter().circle_stroke(
										avatar.rect.center(),
										avatar_size * 0.5 + 1.5,
										egui::Stroke::new(2.0, colors.positive),
									);
								}
							}
						} else {
							ui.painter().text(
								preview_rect.center(),
								egui::Align2::CENTER_CENTER,
								"Voice connected",
								egui::FontId::proportional(12.0),
								colors.muted,
							);
						}
					}
					if preview_resp
						.on_hover_cursor(egui::CursorIcon::PointingHand)
						.on_hover_text("Return to voice channel")
						.clicked()
					{
						jump_to_channel = true;
					}

					// Quick action row (all hitboxes >= 28px).
					let can_speak = state.can_speak(channel);
					let controls = self.controls_enabled(state);
					let voice_toggles = controls || state.demo;
					let muted = self.voice_muted || self.voice_deafened || !can_speak;
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 6.0;
						let mute_btn = pip_icon_button(
							ui,
							if muted {
								crate::icons::Icon::MicrophoneSlash
							} else {
								crate::icons::Icon::Microphone
							},
							28.0,
							voice_toggles && (can_speak || state.demo),
							muted,
							if muted {
								colors.danger
							} else {
								colors.text_strong
							},
							colors.hover,
							if muted { "Unmute" } else { "Mute" },
							if muted {
								"Turn on microphone"
							} else {
								"Turn off microphone"
							},
						);
						if mute_btn.clicked() {
							mute_clicked = true;
						}
						let popout_btn = pip_icon_button(
							ui,
							crate::icons::Icon::External,
							28.0,
							true,
							false,
							colors.text_strong,
							colors.hover,
							"Pop Out",
							"Detach voice & stream into a separate multi-screen window",
						);
						if popout_btn.clicked() {
							open_popout = true;
						}
						let expand_btn = pip_icon_button(
							ui,
							crate::icons::Icon::Fullscreen,
							28.0,
							true,
							false,
							colors.text_strong,
							colors.hover,
							"Return to voice channel",
							"Switch back to the active voice channel",
						);
						if expand_btn.clicked() {
							jump_to_channel = true;
						}
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							let leave_btn = pip_icon_button(
								ui,
								crate::icons::Icon::HangUp,
								28.0,
								!state.demo,
								true,
								colors.accent_text,
								colors.danger,
								"Disconnect",
								if state.demo {
									"Leaving is unavailable in the offline preview"
								} else {
									"Leave voice call"
								},
							);
							if leave_btn.clicked() {
								leave_clicked = true;
							}
						});
					});
				});
			});
		let _ = area_resp;

		if dismiss {
			self.voice_pip_dismissed_call = Some((channel, call_request));
			self.voice_pip_drag_pos = None;
			ctx.request_repaint();
		}
		if open_popout {
			self.open_voice_popout();
			ctx.request_repaint();
		}
		if jump_to_channel {
			self.guild = guild;
			if state.selected != Some(channel)
				&& let Some(command) = state.select(channel)
			{
				commands.push(command);
			}
			self.navigation_channel = Some(channel);
		}
		if mute_clicked {
			let (muted, deafened) = self.toggle_voice(false);
			if let Some(command) = state.set_call_mute(muted, deafened) {
				commands.push(command);
			}
		}
		if leave_clicked && let Some(command) = state.leave_call() {
			commands.push(command);
		}
	}

	/// Effective screen-share audio level, independent of participant voice levels.
	pub fn voice_stream_volume(&self) -> u16 {
		if self.voice_stream_muted {
			0
		} else {
			self.voice_stream_volume.unwrap_or(100).min(200)
		}
	}

	/// Per-stream playback volume (`0..=200`), returning `0` when globally or individually muted.
	pub fn voice_stream_volume_for(&self, streamer: Id) -> u8 {
		if self.voice_stream_muted || self.voice_stream_muted_ids.contains(&streamer) {
			0
		} else {
			self.voice_stream_volumes
				.get(&streamer)
				.copied()
				.unwrap_or(100)
				.min(200)
		}
	}

	/// Playback volume for the active call's primary watched stream, falling back to the global level.
	pub fn voice_stream_volume_for_call(&self, call: &client_core::voice::Call) -> u16 {
		call.primary_watched().map_or_else(
			|| self.voice_stream_volume(),
			|streamer| u16::from(self.voice_stream_volume_for(streamer)),
		)
	}

	/// Effective per-user volume ceiling: up to `config.volume_booster_max_percent` (200..=500%)
	/// when `PowerModuleId::VolumeBooster` is enabled, or Discord's standard 200% when disabled.
	pub(crate) fn user_volume_max_percent(&self) -> u16 {
		if self
			.power_modules
			.is_enabled(model::PowerModuleId::VolumeBooster)
		{
			self.power_modules.volume_booster_max_percent.clamp(
				model::power_modules::DEFAULT_VOLUME_BOOSTER_PERCENT,
				model::power_modules::MAX_VOLUME_BOOSTER_PERCENT,
			)
		} else {
			200
		}
	}

	/// Fixed session overrides; zero IDs are unused slots. A locally muted speaker is mixed at
	/// zero gain, so unmuting restores the volume chosen for them.
	pub fn voice_user_volumes(&self) -> [(u64, u16); 64] {
		let max_volume = self.user_volume_max_percent();
		let mut values = self
			.voice_user_volumes
			.as_deref()
			.copied()
			.unwrap_or([(0, 100); 64]);
		for (id, volume) in &mut values {
			if *id != 0 {
				*volume = (*volume).min(max_volume);
			}
		}
		for user in self.voice_user_muted.iter().copied() {
			if let Some(slot) = values.iter_mut().find(|(id, _)| *id == user) {
				slot.1 = 0;
			} else if let Some(index) = values.iter().position(|(id, _)| *id == 0).or_else(|| {
				values
					.iter()
					.rposition(|(id, _)| !self.voice_user_muted.contains(id))
			}) {
				values[index] = (user, 0);
			}
		}
		values
	}

	/// Locally muted speakers, for persistence to device settings.
	pub fn voice_user_mutes(&self) -> &[u64] {
		&self.voice_user_muted
	}

	/// Restore persisted local mutes, e.g. at startup.
	pub fn set_voice_user_mutes(&mut self, values: &[u64]) {
		self.voice_user_muted = values
			.iter()
			.copied()
			.filter(|user| *user != 0)
			.take(MAX_USER_MUTES)
			.collect();
	}

	pub(super) fn voice_user_locally_muted(&self, user: Id) -> bool {
		self.voice_user_muted.contains(&user.0)
	}

	pub(super) fn set_voice_user_locally_muted(&mut self, user: Id, muted: bool) {
		self.voice_user_muted.retain(|id| *id != user.0);
		if muted && self.voice_user_muted.len() < MAX_USER_MUTES {
			self.voice_user_muted.push(user.0);
		}
	}

	/// Non-default volume overrides, for persistence to device settings.
	pub fn voice_user_volume_overrides(&self) -> Vec<(u64, u16)> {
		self.voice_user_volumes
			.as_deref()
			.into_iter()
			.flatten()
			.filter(|(id, volume)| *id != 0 && *volume != 100)
			.copied()
			.collect()
	}

	/// Restore persisted per-user volume overrides, e.g. at startup.
	pub fn set_voice_user_volume_overrides(&mut self, values: &[(u64, u16)]) {
		if values.is_empty() {
			self.voice_user_volumes = None;
			return;
		}
		let mut array = [(0u64, 100u16); 64];
		for (slot, (user, volume)) in array.iter_mut().zip(values.iter().take(64)) {
			*slot = (
				*user,
				(*volume).min(model::power_modules::MAX_VOLUME_BOOSTER_PERCENT),
			);
		}
		self.voice_user_volumes = Some(Box::new(array));
	}

	pub(super) fn set_voice_user_volume(&mut self, user: Id, volume: u16) {
		let volume = volume.min(model::power_modules::MAX_VOLUME_BOOSTER_PERCENT);
		if volume == 100 {
			if let Some(slot) = self
				.voice_user_volumes
				.as_deref_mut()
				.and_then(|values| values.iter_mut().find(|(id, _)| *id == user.0))
			{
				*slot = (0, 100);
			}
			return;
		}
		let values = self
			.voice_user_volumes
			.get_or_insert_with(|| Box::new([(0, 100); 64]));
		let index = values
			.iter()
			.position(|(id, _)| *id == user.0)
			.or_else(|| values.iter().position(|(id, _)| *id == 0))
			.unwrap_or_else(|| {
				values.rotate_left(1);
				63
			});
		values[index] = (user.0, volume);
	}

	fn voice_participant_menu(
		&mut self,
		response: &egui::Response,
		state: &State,
		entry: &RosterEntry,
	) {
		crate::user_menu::popup(response, egui::Popup::default_response_id(response))
			.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
			.show(|ui| {
				ui.set_width(220.0);
				let id = entry.participant.user.0;
				let focus_key = StageFocus::Participant(entry.participant.user);
				let pinned = self.voice_stage.pinned_tile == Some(focus_key);
				if ui
					.button(if pinned {
						"Unpin from Stage"
					} else {
						"Pin to Stage"
					})
					.on_hover_text(if pinned {
						"Return this participant tile to the grid"
					} else {
						"Keep this participant tile spotlighted in the main stage slot"
					})
					.clicked()
				{
					self.voice_stage.toggle_pin(focus_key);
					if pinned && self.voice_focus == Some(focus_key) {
						self.voice_focus = None;
					}
					ui.close();
				}
				let is_own = state.user.as_ref().is_some_and(|own| own.id.0 == id);
				if is_own && self.own_camera_active(state, entry.channel) {
					let hidden = self.voice_stage.hide_self_camera_preview;
					if ui
						.button(if hidden {
							"Show My Camera Preview"
						} else {
							"Hide My Camera Preview"
						})
						.on_hover_text(
							"Hide or show your local camera tile without turning off your camera for others",
						)
						.clicked()
					{
						self.voice_stage.hide_self_camera_preview = !hidden;
						ui.close();
					}
				} else if !is_own {
					let video_disabled = self
						.voice_stage
						.disabled_video_users
						.contains(&entry.participant.user);
					if ui
						.button(crate::i18n::translate(if video_disabled {
							"voice-enable-video"
						} else {
							"voice-disable-video"
						}))
						.clicked()
					{
						if video_disabled {
							self.voice_stage
								.disabled_video_users
								.remove(&entry.participant.user);
						} else {
							self.voice_stage
								.disabled_video_users
								.insert(entry.participant.user);
						}
						ui.close();
					}
				}
				ui.separator();
				if let Some(call) = state
					.voice
					.active
					.as_ref()
					.filter(|call| call.channel == entry.channel && call.guild.is_none())
					&& state.user.as_ref().is_some_and(|own| own.id.0 != id)
					&& !call.participants.iter().any(|p| p.user.0 == id)
				{
					let stop = state
						.voice
						.ringing(call.channel)
						.contains(&entry.participant.user);
					let enabled = state
						.ring_recipient(call.channel, call.request, entry.participant.user, stop)
						.is_some();
					if ui
						.add_enabled(
							enabled,
							egui::Button::new(crate::i18n::translate(if stop {
								"voice-recipient-stop-ringing"
							} else {
								"voice-recipient-ring"
							})),
						)
						.clicked()
					{
						self.ring_request =
							Some((call.channel, call.request, entry.participant.user, stop));
						ui.close();
					}
					ui.separator();
				}
				if state.user.as_ref().is_some_and(|own| own.id.0 != id)
					&& !inactive_recipient(state, entry.channel, entry.participant.user)
				{
					let muted = self.voice_user_locally_muted(entry.participant.user);
					if ui
						.button(crate::i18n::translate_if_key(
							&(if muted {
								crate::i18n::translate("voice-voice-participant-menu-unmute")
							} else {
								crate::i18n::translate("voice-voice-participant-menu-mute")
							}),
						))
						.on_hover_text(crate::i18n::translate(
							"voice-voice-participant-menu-silence-this-person-on-this-device-only-nobody-else-is",
						))
						.clicked()
					{
						self.set_voice_user_locally_muted(entry.participant.user, !muted);
					}
					let max_volume = self.user_volume_max_percent();
					let mut volume = self
						.voice_user_volumes
						.as_deref()
						.and_then(|values| values.iter().find(|(user, _)| *user == id))
						.map_or(100, |(_, volume)| (*volume).min(max_volume));
					let changed = gain_slider_with_max(
						ui,
						&mut volume,
						max_volume,
						"voice-voice-participant-menu-user-volume",
					)
					.changed();
					let reset = ui
						.add_enabled(
							volume != 100,
							egui::Button::new(crate::i18n::translate(
								"voice-voice-participant-menu-reset-volume",
							)),
						)
						.clicked();
					if changed || reset {
						self.set_voice_user_volume(
							entry.participant.user,
							if reset { 100 } else { volume },
						);
					}
					ui.separator();
				}
				let (guild, channel, user) = (entry.guild, entry.channel, entry.participant.user);
				let can_move =
					state.can_moderate_voice(guild, channel, user, VoiceChange::Move(None));
				let muted = entry.participant.server_muted;
				let can_mute =
					state.can_moderate_voice(guild, channel, user, VoiceChange::Mute(!muted));
				let deafened = entry.participant.server_deafened;
				let can_deafen =
					state.can_moderate_voice(guild, channel, user, VoiceChange::Deafen(!deafened));
				if can_move || can_mute || can_deafen {
					let enabled = !state.server_admin.pending
						&& (state.demo
							|| (state.gateway_connected && state.auth == AuthState::Authenticated));
					ui.add_enabled_ui(enabled, |ui| {
						if can_mute
							&& ui
								.button(crate::i18n::translate(if muted {
									"voice-server-unmute"
								} else {
									"voice-server-mute"
								}))
								.clicked()
						{
							self.voice_moderation =
								Some((guild, channel, user, VoiceChange::Mute(!muted)));
							ui.close();
						}
						if can_deafen
							&& ui
								.button(if deafened {
									"Server Undeafen"
								} else {
									"Server Deafen"
								})
								.clicked()
						{
							self.voice_moderation =
								Some((guild, channel, user, VoiceChange::Deafen(!deafened)));
							ui.close();
						}
						if can_move {
							ui.menu_button(crate::i18n::translate("voice-move-to"), |ui| {
								egui::ScrollArea::vertical()
									.max_height(240.0)
									.show(ui, |ui| {
										for target in state.channels.iter().filter(|target| {
											target.guild == Some(guild)
												&& target.kind == 2 && target.id != channel
										}) {
											let change = VoiceChange::Move(Some(target.id));
											if state.can_view(target.id)
												&& state.permission(
													target.id,
													model::permissions::CONNECT,
												) == Some(true) && ui.button(&target.name).clicked()
											{
												self.voice_moderation =
													Some((guild, channel, user, change));
												ui.close();
											}
										}
									});
							});
							if ui
								.button(crate::i18n::translate("voice-disconnect-member"))
								.clicked()
							{
								self.voice_moderation =
									Some((guild, channel, user, VoiceChange::Move(None)));
								ui.close();
							}
						}
					});
					ui.separator();
				}
				if let Some(user) = resolve_member(state, entry).0 {
					crate::user_menu::contents_without_voice_deafen(
						ui,
						state,
						user,
						crate::user_menu::Place::Conversation(entry.channel),
						&mut self.profile,
						&mut self.user_action,
						None,
					);
				}
			});
	}

	fn is_speaking(&self, state: &State, channel: Id, participant: &Participant) -> bool {
		!inactive_recipient(state, channel, participant.user)
			&& !self.voice_user_locally_muted(participant.user)
			&& !participant.muted
			&& !participant.deafened
			&& !participant.server_muted
			&& !participant.server_deafened
			&& state.voice.active.as_ref().is_some_and(|call| {
				call.channel == channel
					&& matches!(call.phase, Phase::Connected | Phase::Waiting)
					&& !call.deafened
					&& !call.server_deafened
			}) && self.voice_speaking.contains(&participant.user)
	}

	pub(super) fn voice_channel_button(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		channel: &model::Channel,
		selected: bool,
		draggable: bool,
	) -> egui::Response {
		let colors = design::palette(ui);
		let call = state
			.voice
			.active
			.as_ref()
			.filter(|c| c.channel == channel.id);
		let connected = call.is_some_and(|c| matches!(c.phase, Phase::Waiting | Phase::Connected));
		let elapsed = call.and_then(elapsed_label);
		let access = state.channel_access(channel.id);
		let viewable = !access.hidden();
		let (rect, response) = ui
			.push_id(channel.id, |ui| {
				ui.allocate_exact_size(
					egui::vec2(ui.available_width(), 34.0),
					if viewable {
						if draggable {
							egui::Sense::click_and_drag()
						} else {
							egui::Sense::click()
						}
					} else {
						egui::Sense::hover()
					},
				)
			})
			.inner;
		let row = rect.shrink2(egui::vec2(0.0, 1.0));
		let hovered = viewable && (response.hovered() || response.has_focus());
		if selected {
			ui.painter().rect_filled(row, 8, colors.selected);
		} else if hovered {
			ui.painter()
				.rect_filled(row, 8, crate::design::row_highlight(ui, colors.hover, 1.0));
		}
		let (unread, count) = crate::notifications::row_activity(state, channel, viewable);
		let unread_while_connected = unread && connected;
		let text_color = channel_marks::tint(
			&colors,
			access,
			if !viewable {
				Emphasis::Unavailable
			} else if connected {
				Emphasis::Connected
			} else if selected || hovered {
				Emphasis::Focused
			} else {
				Emphasis::Idle
			},
		);
		if unread_while_connected && !selected && !access.muted() {
			ui.painter().rect_filled(
				egui::Rect::from_center_size(
					egui::pos2(row.left() - 6.0, row.center().y),
					egui::vec2(4.0, 8.0),
				),
				2,
				colors.text_strong,
			);
		}
		let glyph = egui::Rect::from_center_size(
			row.left_center() + egui::vec2(18.0, 0.0),
			egui::Vec2::splat(20.0),
		);
		let locked = voice_channel_locked(state, channel);
		let icon = if locked {
			crate::icons::Icon::Lock
		} else {
			crate::icons::Icon::Speaker
		};
		if locked {
			// A full lock replaces the speaker, so no cutout or small corner badge is needed.
			crate::icons::paint(ui.painter(), icon, glyph, text_color);
		} else {
			channel_marks::paint_glyph(ui.painter(), access, icon, glyph, text_color);
		}
		channel_marks::paint(ui.painter(), access, row, glyph, text_color, !locked);
		let marks = channel_marks::trailing(access);
		let occupancy = channel.user_limit.map(|limit| {
			let people = state
				.voice
				.roster
				.iter()
				.filter(|r| r.channel == channel.id)
				.count();
			(people, limit)
		});
		let limit_width = if occupancy.is_some() { 56.0 } else { 0.0 };
		let elapsed_width = if elapsed.is_some() { 64.0 } else { 0.0 };
		let badge_width = if count > 0 { 34.0 } else { 0.0 };
		let name_width =
			(row.width() - 40.0 - limit_width - elapsed_width - badge_width - marks).max(10.0);
		let voice_status = state
			.voice_status(channel.id)
			.filter(|s| !s.trim().is_empty());
		let mut name_job = egui::text::LayoutJob::simple_singleline(
			channel.name.clone(),
			egui::FontId::new(15.0, design::medium_family(ui.ctx())),
			text_color,
		);
		name_job.wrap.max_width = name_width;
		name_job.wrap.max_rows = 1;
		name_job.wrap.break_anywhere = true;
		let name = ui.painter().layout_job(name_job);
		let name_y = if voice_status.is_some() {
			row.top() + 2.0
		} else {
			row.center().y - name.size().y * 0.5
		};
		let name_rect = egui::Rect::from_min_size(
			egui::pos2(row.left() + 34.0, name_y),
			egui::vec2(name_width, name.size().y),
		);
		ui.painter()
			.with_clip_rect(name_rect)
			.galley(name_rect.min, name, text_color);
		if let Some(status) = voice_status {
			let mut status_job = egui::text::LayoutJob::simple_singleline(
				status.to_owned(),
				egui::FontId::proportional(11.0),
				colors.muted,
			);
			status_job.wrap.max_width = name_width;
			status_job.wrap.max_rows = 1;
			status_job.wrap.break_anywhere = true;
			let status_galley = ui.painter().layout_job(status_job);
			let status_rect = egui::Rect::from_min_size(
				egui::pos2(
					row.left() + 34.0,
					(row.bottom() - status_galley.size().y - 1.0).max(name_rect.bottom() - 2.0),
				),
				egui::vec2(name_width, status_galley.size().y),
			);
			ui.painter().with_clip_rect(status_rect).galley(
				status_rect.min,
				status_galley,
				colors.muted,
			);
		}
		if let Some((people, limit)) = occupancy {
			user_limit_pill(
				ui,
				row.right_center() - egui::vec2(8.0 + marks, 0.0),
				people,
				limit,
			);
		}
		if let Some(elapsed) = &elapsed {
			ui.painter().text(
				row.right_center() - egui::vec2(8.0 + marks + limit_width, 0.0),
				egui::Align2::RIGHT_CENTER,
				elapsed,
				egui::FontId::monospace(11.0),
				text_color,
			);
		}
		if count > 0 {
			crate::notifications::badge(
				ui,
				row.right_center() - egui::vec2(20.0 + marks + limit_width + elapsed_width, 0.0),
				count,
				if selected {
					colors.selected
				} else if hovered {
					colors.hover
				} else {
					colors.sidebar
				},
			);
		}
		if elapsed.is_some()
			&& ui.is_rect_visible(response.rect)
			&& design::viewport_active(ui.ctx())
		{
			ui.ctx()
				.request_repaint_after(std::time::Duration::from_secs(1));
		}
		response.widget_info(|| {
			egui::WidgetInfo::selected(
				egui::Role::Button,
				viewable,
				selected,
				format!(
					"{} {}{}{}{}{}{}; {} {}",
					channel.name,
					crate::i18n::translate("voice-voice-channel-button-voice-channel"),
					occupancy.map_or(String::new(), |(people, limit)| format!(
						", {people}/{limit}"
					)),
					if locked {
						format!(
							", {}",
							crate::i18n::translate("profiles-in-voice-unavailable")
						)
					} else {
						String::new()
					},
					channel_marks::label(access),
					if connected {
						crate::i18n::translate("voice-voice-channel-button-connected")
					} else {
						String::new()
					},
					if unread_while_connected {
						crate::i18n::translate("categories-channel-list-unread")
					} else {
						String::new()
					},
					count,
					crate::i18n::translate("categories-channel-list-notifications")
				),
			)
		});
		let double_click_voice = self
			.power_modules
			.is_enabled(model::PowerModuleId::VoiceChatDoubleClick);
		response.on_hover_text_with(|| {
			format!(
				"{} · {}{}{}{}{}",
				channel.name,
				if double_click_voice {
					"Open text chat · Double-click to join voice"
				} else {
					"View voice channel"
				},
				occupancy.map_or(String::new(), |(people, limit)| format!(
					" · {people} of {limit} people"
				)),
				if locked {
					format!(
						" · {}",
						crate::i18n::translate("profiles-in-voice-unavailable")
					)
				} else {
					String::new()
				},
				channel_marks::label(access),
				if connected { " · Connected" } else { "" }
			)
		})
	}

	pub(super) fn voice_participant(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		entry: &RosterEntry,
	) {
		let colors = design::palette(ui);
		let (user, name) = resolve_member(state, entry);
		ui.push_id(
			("voice-participant", entry.channel, entry.participant.user),
			|ui| {
				let draggable = !state.server_admin.pending
					&& (state.demo
						|| (state.gateway_connected && state.auth == AuthState::Authenticated))
					&& state.can_moderate_voice(
						entry.guild,
						entry.channel,
						entry.participant.user,
						VoiceChange::Move(None),
					);
				let (rect, row) = ui.allocate_exact_size(
					egui::vec2(ui.available_width(), 34.0),
					if draggable {
						egui::Sense::click_and_drag()
					} else {
						egui::Sense::click()
					},
				);
				if draggable && row.drag_started_by(egui::PointerButton::Primary) {
					row.dnd_set_drag_payload(VoiceDrag(
						entry.guild,
						entry.channel,
						entry.participant.user,
					));
				}
				row.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
				let hovered = row.contains_pointer() || row.has_focus();
				if hovered {
					ui.painter().rect_filled(
						rect.shrink2(egui::vec2(0.0, 1.0)),
						8,
						crate::design::row_highlight(ui, colors.hover, 1.0),
					);
				}
				let base_name_color = if hovered {
					colors.text_strong
				} else {
					colors.muted
				};
				let name_color = if crate::power_modules::enabled(
					ui.ctx(),
					model::PowerModuleId::RoleColorEverywhere,
				) {
					let guild = (entry.guild.0 != 0)
						.then_some(entry.guild)
						.or_else(|| state.channel(entry.channel).and_then(|c| c.guild));
					crate::identity_tools::user_role_color_rgb(
						state,
						guild,
						Some(entry.channel),
						entry.participant.user,
					)
					.map_or(base_name_color, |rgb| {
						design::role_name_color(rgb, colors.sidebar, base_name_color)
					})
				} else {
					base_name_color
				};
				// Keep the avatar and LIVE pill clear of the row's rounded hover edge while
				// the row itself still spans the full width for hit testing.
				let content = rect.shrink2(egui::vec2(8.0, 0.0));
				let mut inner = ui.new_child(
					egui::UiBuilder::new()
						.max_rect(content)
						.layout(egui::Layout::left_to_right(egui::Align::Center)),
				);
				inner.spacing_mut().item_spacing.x = 6.0;
				// The name label carries the row's only tooltip.
				let avatar = match user {
					Some(user) => self.avatars.show_quiet(&mut inner, user, 28.0, state.demo),
					None => {
						let (r, response) = inner
							.allocate_exact_size(egui::Vec2::splat(28.0), egui::Sense::hover());
						design::paint_avatar(&inner, name, 28.0, r);
						response
					}
				};
				if self.is_speaking(state, entry.channel, &entry.participant) {
					speaking_avatar(&inner, &avatar, name);
				}
				let locally_muted = self.voice_user_locally_muted(entry.participant.user);
				let shown = shown_participant(state, entry);
				inner.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					// Deafening implies muted; Discord shows only the headphones then.
					if shown.deafened || shown.server_deafened {
						status_icon(
							ui,
							crate::icons::Icon::HeadphonesSlash,
							colors.muted,
							if shown.server_deafened {
								"voice-voice-participant-deafened-by-server"
							} else {
								"voice-voice-participant-deafened"
							},
						);
					} else if shown.muted || shown.server_muted {
						status_icon(
							ui,
							crate::icons::Icon::MicrophoneSlash,
							colors.muted,
							if shown.server_muted {
								"voice-voice-participant-muted-by-server"
							} else {
								"voice-voice-participant-microphone-muted"
							},
						);
					}
					if locally_muted {
						status_icon(
							ui,
							crate::icons::Icon::Speaker,
							colors.danger,
							"voice-voice-participant-muted-for-you-on-this-device",
						);
					}
					if entry.participant.streaming {
						live_badge(ui);
					}
					ui.allocate_ui_with_layout(
						egui::vec2(ui.available_width(), 28.0),
						egui::Layout::left_to_right(egui::Align::Center),
						|ui| {
							ui.add(
								egui::Label::new(RichText::new(name).color(name_color))
									.truncate()
									.show_tooltip_when_elided(false)
									.selectable(false),
							)
							.on_hover_text(name);
						},
					);
				});
				self.voice_participant_menu(&row, state, entry);
				if entry.participant.streaming {
					self.stream_preview_popup(ui, &row, state, entry);
				}
				if let Some(user) = user {
					self.profile.person_click(ui, &row, None, user);
				}
			},
		);
	}

	/// Shows the hover preview of a participant's live stream with a Watch button, requesting the
	/// preview image when the popup opens and sizing it for the large-preview tweak.
	fn stream_preview_popup(
		&mut self,
		ui: &mut egui::Ui,
		row: &egui::Response,
		state: &State,
		entry: &RosterEntry,
	) {
		let target = (entry.guild, entry.channel, entry.participant.user);
		// A large-preview tweak doubles the image; the popup grows around it.
		let scale: f32 = if crate::power_modules::tweak_on(
			ui.ctx(),
			extensions::InterfaceTweak::LargeStreamPreview,
		) {
			2.0
		} else {
			1.0
		};
		// The popup opens beside the row and keeps that anchor. Fit the image to the space
		// below the row instead of letting a too-tall card flip above it after the first
		// measurement; the tweak still doubles the image when the window has room.
		let viewport = ui.ctx().content_rect();
		let fit = ((viewport.right() - row.rect.right() - 8.0 - 24.0) / 300.0)
			.min((viewport.bottom() - row.rect.top() - 8.0 - 110.0) / 169.0)
			.max(0.4);
		let image = egui::vec2(300.0, 169.0)
			* if scale > 1.0 {
				scale.min(fit)
			} else {
				fit.min(1.0)
			};
		// Keep the card at a position computed from its known height. A popup area would
		// otherwise re-clamp after measuring the content, visibly shifting the card after it
		// first appears. The top is clamped once so the whole card stays on screen.
		let height = image.y + 110.0;
		let top = row.rect.top().clamp(
			viewport.top() + 8.0,
			(viewport.bottom() - height - 8.0).max(viewport.top() + 8.0),
		);
		// Stream previews are a direct roster interaction, so don't wait for the general tooltip
		// delay. Keep the popup open while the pointer crosses the gap from the row into its
		// contents.
		let pointer = ui.ctx().pointer_hover_pos();
		let over_popup = pointer.is_some_and(|pointer| {
			self.stream_preview_hover.is_some_and(|(previous, rect)| {
				previous == target && rect.expand(8.0).contains(pointer)
			})
		});
		let everything_visible = ui.ctx().memory(|memory| memory.everything_is_visible());
		let open = everything_visible || row.contains_pointer() || over_popup;
		if open {
			let frame = ui.ctx().cumulative_frame_nr();
			if !self
				.stream_preview_open
				.is_some_and(|(previous, last_frame)| {
					previous == target && frame <= last_frame.saturating_add(1)
				}) {
				self.stream_preview_request = Some(target);
			}
			self.stream_preview_open = Some((target, frame));
		}
		let colors = design::palette(ui);
		let mut watch_clicked = false;
		let shown = open.then(|| {
			egui::Area::new(egui::Id::unique(("stream-preview", target)))
				.order(egui::Order::Tooltip)
				.fixed_pos(egui::pos2(row.rect.right() + 8.0, top))
				// The position is already clamped above; disabling the area's own constraint
				// keeps the card from moving once its measured size is known.
				.constrain(false)
				.interactable(true)
				.sense(egui::Sense::click())
				.accessibility_parent(row.id)
				.accessible_name("Stream preview")
				.show(ui.ctx(), |ui| {
					egui::Frame::popup(&row.ctx.style_of(row.ctx.theme()))
						.fill(colors.raised)
						.inner_margin(12)
						.corner_radius(10)
						.show(ui, |ui| {
							ui.set_width(image.x);
							ui.spacing_mut().item_spacing.y = 10.0;
							ui.horizontal(|ui| {
								ui.label(
									design::semibold(ui, "Streaming Now", 15.0)
										.color(colors.text_strong),
								);
								live_badge(ui);
							});
							let watching = state.voice.active.as_ref().is_some_and(|call| {
								call.channel == entry.channel
									&& call.is_watching(entry.participant.user)
							});
							let at_limit = state.voice.active.as_ref().is_some_and(|call| {
								call.channel == entry.channel
									&& call.watching.len()
										>= client_core::voice::MAX_WATCHED_STREAMS
							});
							let connected = state.voice.active.as_ref().is_some_and(|call| {
								call.channel == entry.channel
									&& matches!(call.phase, Phase::Connected | Phase::Waiting)
							});
							let is_own = state
								.user
								.as_ref()
								.is_some_and(|user| user.id == entry.participant.user);
							let can_watch = !is_own
								&& !watching && !at_limit
								&& (connected
									|| (state.voice.active.is_none()
										&& state.can_call(entry.channel)));
							let url = state
								.voice
								.preview
								.as_ref()
								.filter(|preview| {
									(preview.guild, preview.channel, preview.user) == target
								})
								.and_then(|preview| preview.url.clone())
								.or_else(|| {
									state.demo.then(|| {
										format!(
											"https://cdn.discordapp.com/streams/guild:{}:{}:{}/0123456789abcdef.png",
											entry.guild, entry.channel, entry.participant.user
										)
									})
								});
							let image_rect = if let Some(url) = url {
								self.avatars
									.show_media(
										ui,
										&model::EmbedMedia {
											url: Some(url),
											width: 512,
											height: 288,
											..Default::default()
										},
										image,
										state.demo,
										crate::avatars::Surface::Banner,
									)
									.response
									.rect
							} else {
								let (rect, _) = ui.allocate_exact_size(image, egui::Sense::hover());
								ui.painter().rect_filled(rect, 8, colors.canvas);
								let preview = state.voice.preview.as_ref().filter(|preview| {
									(preview.guild, preview.channel, preview.user) == target
								});
								if preview.is_some_and(|preview| preview.loading) {
									ui.painter().text(
										rect.center(),
										egui::Align2::CENTER_CENTER,
										"Loading preview…",
										egui::FontId::proportional(13.0),
										colors.muted,
									);
								} else {
									ui.painter().text(
										rect.center(),
										egui::Align2::CENTER_CENTER,
										preview
											.and_then(|preview| preview.error)
											.unwrap_or("Preview hidden or unavailable"),
										egui::FontId::proportional(13.0),
										colors.muted,
									);
								}
								rect
							};
							// The preview frame itself is a second watch target. Its hover overlay makes the
							// action explicit without relying on the button below it.
							let preview_response = ui.interact(
								image_rect,
								ui.scope_id().with("stream-preview-click"),
								if can_watch {
									egui::Sense::click()
								} else {
									egui::Sense::hover()
								},
							);
							let overlay = if is_own {
								Some("You're streaming")
							} else if watching {
								Some("Watching")
							} else if can_watch {
								Some("Watch Stream")
							} else {
								None
							};
							if let Some(label) = overlay
								&& preview_response.hovered()
							{
								ui.painter().rect_filled(
									image_rect,
									8,
									egui::Color32::from_black_alpha(150),
								);
								ui.painter().text(
									image_rect.center(),
									egui::Align2::CENTER_CENTER,
									label,
									egui::FontId::new(16.0, design::medium_family(ui.ctx())),
									egui::Color32::WHITE,
								);
								if can_watch {
									ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
								}
							}
							if can_watch && preview_response.clicked() {
								self.stream_preview_watch =
									Some((entry.channel, entry.participant.user));
								watch_clicked = true;
							}
							let button_label = if is_own {
								"You're streaming"
							} else if watching {
								"Watching"
							} else {
								"Watch Stream"
							};
							let button = ui
								.add_enabled_ui(can_watch, |ui| {
									design::positive_icon_button(
										ui,
										crate::icons::Icon::ScreenShare,
										button_label,
									)
								})
								.inner
								.on_disabled_hover_text(if is_own {
									"You are already streaming in this channel"
								} else if watching {
									"Already watching this stream"
								} else {
									"Join this voice channel before watching"
								});
							if button.clicked() {
								self.stream_preview_watch =
									Some((entry.channel, entry.participant.user));
								watch_clicked = true;
							}
						})
						.inner
				})
		});
		if watch_clicked {
			// The watch action closes the preview instead of reopening it under the pointer.
			self.stream_preview_hover = None;
			self.stream_preview_open = None;
		} else if open {
			self.stream_preview_hover = shown.as_ref().map(|shown| (target, shown.response.rect));
		} else if self
			.stream_preview_hover
			.is_some_and(|(previous, _)| previous == target)
		{
			// A later streaming row must not clear the card owned by the row under the pointer.
			self.stream_preview_hover = None;
		}
		if !open
			&& self
				.stream_preview_open
				.is_some_and(|(previous, _)| previous == target)
		{
			self.stream_preview_open = None;
		}
	}

	pub(super) fn apply_stream_preview_watch(
		&mut self,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let Some((channel, user)) = self.stream_preview_watch else {
			return;
		};
		// DM calls have no guild roster entry; their live shares come from the call itself.
		let live = state.voice.roster.iter().any(|entry| {
			entry.channel == channel
				&& entry.participant.user == user
				&& entry.participant.streaming
		}) || state.voice.active.as_ref().is_some_and(|call| {
			call.channel == channel
				&& call.guild.is_none()
				&& matches!(call.phase, Phase::Connected | Phase::Waiting)
				&& call
					.participants
					.iter()
					.any(|participant| participant.user == user && participant.streaming)
		});
		if !live {
			self.stream_preview_watch = None;
			state.status = "This stream is no longer live";
			return;
		}
		let mut open_stage = false;
		match state
			.voice
			.active
			.as_ref()
			.map(|call| (call.channel, call.phase))
		{
			None => {
				if self
					.request_call_audio(state, channel, false, None, commands)
					.is_err()
				{
					self.stream_preview_watch = None;
					state.status = "Could not join this stream's voice channel";
				} else {
					open_stage = true;
				}
			}
			Some((active, _)) if active != channel => {
				self.stream_preview_watch = None;
				state.status = "Leave the current call before watching this stream";
			}
			Some((_, Phase::Connected | Phase::Waiting)) => {
				self.stream_preview_watch = None;
				let already = state
					.voice
					.active
					.as_ref()
					.is_some_and(|call| call.is_watching(user));
				if already || state.watch_stream(user).is_some() {
					let watched_count = state
						.voice
						.active
						.as_ref()
						.map_or(0, |call| call.watching.len());
					if watched_count >= 2 {
						self.voice_focus = None;
						self.voice_stage.pinned_tile = None;
					} else {
						self.voice_focus = Some(StageFocus::Stream(user));
					}
					if self.voice_open_streams_in_popout {
						self.open_voice_popout();
					} else {
						open_stage = true;
					}
				} else if state.voice.active.as_ref().is_some_and(|call| {
					call.watching.len() >= client_core::voice::MAX_WATCHED_STREAMS
				}) {
					self.toasts
						.push(design::Level::Info, "You can watch up to 4 streams at once");
				} else {
					state.status = "This stream is not available in the connected voice channel";
				}
			}
			Some((_, Phase::Failed)) => {
				self.stream_preview_watch = None;
			}
			Some((_, _)) => {}
		}
		// Watching from the sidebar preview must bring its stage into view instead of leaving
		// the user reading another conversation while the share starts behind it.
		if open_stage && let Some(command) = state.select(channel) {
			commands.push(command);
		}
	}

	/// Guild voice channel: Discord-style black stage with participant tiles and, when
	/// connected, the call control bar; otherwise a Join Voice button.
	pub(super) fn voice_channel(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		channel: Id,
		commands: &mut Vec<Command>,
	) {
		if self.is_voice_popped_out(state, channel) {
			egui::Frame::new()
				.fill(design::palette(ui).chat)
				.inner_margin(egui::Margin::same(16))
				.show(ui, |ui| {
					self.voice_popout_banner(ui, state, channel);
				});
			return;
		}
		let connected = state
			.voice
			.active
			.as_ref()
			.is_some_and(|call| call.channel == channel);
		let stage = ui.available_rect_before_wrap();
		ui.painter().rect_filled(stage, 0, STAGE_FILL);
		let (rect, _) = ui.allocate_exact_size(stage.size(), egui::Sense::hover());
		let notices = self.stage_notices(state, channel, connected);
		let bottom = CONTROL_HEIGHT + 2.0 * STAGE_MARGIN;
		// In the call, the bar fades in on hover and an enlarged video fills the stage.
		let reveal = if connected {
			chrome_reveal(ui, rect, "voice-stage-chrome")
		} else {
			1.0
		};
		let full =
			connected && self.active_stage_focus().is_some() && !self.voice_focus_participants;
		let body = if full {
			rect
		} else {
			egui::Rect::from_min_max(
				rect.left_top() + egui::vec2(STAGE_MARGIN, STAGE_MARGIN),
				egui::pos2(rect.right() - STAGE_MARGIN, rect.bottom() - bottom),
			)
		};
		let mut body_ui = ui.new_child(
			egui::UiBuilder::new()
				.max_rect(body)
				.layout(egui::Layout::top_down(egui::Align::Min)),
		);
		// A short stage clips notices and tiles instead of drawing them over the call bar.
		body_ui.set_clip_rect(body.intersect(ui.clip_rect()));
		stage_notices(&mut body_ui, &notices);
		call_failure(
			&mut body_ui,
			state
				.voice
				.active
				.as_ref()
				.filter(|c| c.channel == channel)
				.and_then(|c| c.error),
			STAGE_TEXT,
		);

		let entries = stage_participants(state, channel);
		if entries.is_empty() {
			body_ui.add_space((body_ui.available_height() * 0.4).max(0.0));
			body_ui.vertical_centered(|ui| {
				ui.label(
					design::semibold(
						ui,
						crate::i18n::translate_if_key(if !state.demo && !state.gateway_connected {
							"voice-voice-channel-participant-list-unavailable-while-disconnected"
						} else {
							"voice-voice-channel-no-one-s-here-yet"
						}),
						18.0,
					)
					.color(STAGE_TEXT),
				);
			});
		} else {
			if !state.demo && !state.gateway_connected {
				body_ui.label(
					RichText::new(crate::i18n::translate(
						"voice-voice-channel-last-known-participants-a-reconnect-to-refresh",
					))
					.small()
					.color(STAGE_MUTED),
				);
			}
			self.voice_chrome_hidden = 1.0 - reveal;
			self.participant_tiles(&mut body_ui, state, channel, &entries, false);
			self.voice_chrome_hidden = 0.0;
		}

		self.apply_watch_request(state);
		crate::stage::paint_voice_effects(ui, state, channel, rect, &mut self.avatars);
		let bar = egui::Rect::from_min_max(
			egui::pos2(rect.left(), rect.bottom() - bottom),
			rect.right_bottom(),
		);
		if full {
			chrome_shade(ui, rect, 96.0, false, reveal);
		}
		if connected {
			if reveal > 0.0 || egui::Popup::is_any_open(ui.ctx()) {
				let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(
					egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
				));
				bar_ui.set_opacity(reveal);
				self.call_controls(&mut bar_ui, state, channel, commands, false);
			}
		} else {
			let mut bar_ui = ui.new_child(egui::UiBuilder::new().max_rect(bar).layout(
				egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
			));
			bar_ui.horizontal_centered(|ui| {
				ui.add_space((ui.available_width() - 160.0).max(0.0) * 0.5);
				self.call_button(ui, state, channel, commands);
			});
		}
	}

	/// Which stage tiles a channel would show, in stage order.
	fn stage_tiles<'a>(
		&self,
		state: &State,
		channel: Id,
		entries: &'a [std::borrow::Cow<'_, RosterEntry>],
	) -> Vec<Tile<'a>> {
		let call = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.channel == channel && call.phase != Phase::Failed);
		let mut tiles = Vec::with_capacity(entries.len() + 2);
		if call.is_some_and(|call| {
			self.screen.context == Some((state.generation, channel, call.request))
				&& self.screen.busy
				&& (self.screen.preview.is_some() || self.screen.preview_paused)
		}) {
			tiles.push(Tile::LocalScreen);
		}
		// Like Discord, every remote share gets its own box beside its streamer's tile; watched
		// streams lead in multi-stream order, the rest stay previews until someone clicks to watch.
		let watched: &[Id] = call.map_or(&[], |call| call.watching.as_slice());
		for &streamer in watched {
			tiles.push(Tile::Stream(streamer));
		}
		let own = state.user.as_ref().map(|user| user.id);
		tiles.extend(
			entries
				.iter()
				.filter(|entry| {
					entry.participant.streaming
						&& Some(entry.participant.user) != own
						&& !watched.contains(&entry.participant.user)
				})
				.map(|entry| Tile::Stream(entry.participant.user)),
		);
		tiles.extend(
			entries
				.iter()
				.map(|entry| Tile::Participant(entry.as_ref())),
		);
		tiles
	}

	fn own_camera_active(&self, state: &State, channel: Id) -> bool {
		state.voice.active.as_ref().is_some_and(|call| {
			call.channel == channel && call.camera && call.phase != Phase::Failed
		})
	}

	fn tile_is_video_source(&self, state: &State, channel: Id, tile: &Tile<'_>) -> bool {
		match tile {
			Tile::LocalScreen | Tile::Stream(_) => true,
			Tile::Participant(entry) => {
				if self
					.power_modules
					.is_enabled(model::PowerModuleId::DisableCameras)
				{
					return false;
				}
				let own = state
					.user
					.as_ref()
					.is_some_and(|user| user.id == entry.participant.user);
				if own {
					self.own_camera_active(state, channel)
				} else if self
					.voice_stage
					.disabled_video_users
					.contains(&entry.participant.user)
				{
					false
				} else {
					entry.participant.video || self.remote_texture(entry.participant.user).is_some()
				}
			}
		}
	}

	/// Applies `Hide My Camera Preview` and `Hide Non-Video Participants` filters to stage tiles.
	///
	/// Returns `(visible_tiles, hidden_audio_only_count, self_camera_preview_hidden)`.
	fn visible_stage_tiles<'a>(
		&self,
		state: &State,
		channel: Id,
		entries: &'a [std::borrow::Cow<'_, RosterEntry>],
	) -> (Vec<Tile<'a>>, usize, bool) {
		let mut tiles = self.stage_tiles(state, channel, entries);
		let own_id = state.user.as_ref().map(|user| user.id);
		let self_preview_hidden =
			self.voice_stage.hide_self_camera_preview && self.own_camera_active(state, channel);
		if self_preview_hidden && let Some(own) = own_id {
			tiles.retain(
				|tile| !matches!(tile, Tile::Participant(entry) if entry.participant.user == own),
			);
		}
		let has_video = tiles
			.iter()
			.any(|tile| self.tile_is_video_source(state, channel, tile));
		let mut hidden_audio_only = 0usize;
		if self.voice_stage.hide_non_video && has_video {
			let pinned = self.voice_stage.pinned_tile;
			let before = tiles.len();
			tiles.retain(|tile| {
				self.tile_is_video_source(state, channel, tile) || pinned == Some(tile.focus())
			});
			hidden_audio_only = before.saturating_sub(tiles.len());
		}
		(tiles, hidden_audio_only, self_preview_hidden)
	}

	/// True once any stage tile carries video or a live share, so the direct-message stage
	/// can grow.
	pub(super) fn stage_shows_video(&self, state: &State, channel: Id) -> bool {
		let call = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.channel == channel && call.phase != Phase::Failed);
		if call.is_some_and(|call| {
			self.screen.context == Some((state.generation, channel, call.request))
				&& self.screen.busy
				&& (self.screen.preview.is_some() || self.screen.preview_paused)
		}) {
			return true;
		}
		if call.is_some_and(|call| !call.watching.is_empty()) {
			return true;
		}
		let cameras_disabled = self
			.power_modules
			.is_enabled(model::PowerModuleId::DisableCameras);
		if !cameras_disabled
			&& state.user.is_some()
			&& self.voice_camera_preview.is_some()
			&& !self.voice_stage.hide_self_camera_preview
			&& call.is_some_and(|call| call.camera)
		{
			return true;
		}
		let own = state.user.as_ref().map(|user| user.id);
		let participant_has_video = |p: &Participant| {
			let remote = Some(p.user) != own;
			(remote && p.streaming)
				|| (!cameras_disabled && remote && p.video && self.remote_texture(p.user).is_some())
		};
		if let Some(call) = call.filter(|call| call.guild.is_none()) {
			call.participants.iter().any(participant_has_video)
		} else {
			state
				.voice
				.roster
				.iter()
				.filter(|entry| entry.channel == channel)
				.any(|entry| participant_has_video(&entry.participant))
		}
	}

	/// Stage tiles: a best-fit grid, or one enlarged video/pinned tile with the rest in a strip below.
	///
	/// `dm` drops the tile plates while no one shares video, matching Discord's
	/// direct-message calls where idle participants are avatars on the stage.
	fn participant_tiles(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		channel: Id,
		entries: &[std::borrow::Cow<'_, RosterEntry>],
		dm: bool,
	) {
		let (tiles, hidden_audio_only, self_preview_hidden) =
			self.visible_stage_tiles(state, channel, entries);
		let watched_count = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.channel == channel && call.phase != Phase::Failed)
			.map_or(0, |call| call.watching.len());
		if watched_count >= 2 || hidden_audio_only > 0 || self_preview_hidden {
			let colors = design::palette(ui);
			ui.horizontal_wrapped(|ui| {
				ui.spacing_mut().item_spacing = egui::vec2(8.0, 4.0);
				if watched_count >= 2 {
					let badge = format!(
						"Multi-Stream · {watched_count}/{}",
						client_core::voice::MAX_WATCHED_STREAMS
					);
					egui::Frame::new()
						.fill(colors.accent.gamma_multiply(0.18))
						.stroke(egui::Stroke::new(1.0, colors.accent.gamma_multiply(0.55)))
						.corner_radius(13)
						.inner_margin(egui::Margin::symmetric(10, 4))
						.show(ui, |ui| {
							ui.label(
								RichText::new(badge)
									.size(12.0)
									.strong()
									.color(colors.text_strong),
							);
						});
					if self.voice_focus.is_some() || self.voice_stage.pinned_tile.is_some() {
						let grid = ui.add_sized(
							egui::vec2(0.0, 26.0),
							egui::Button::new(
								RichText::new("Grid view")
									.size(12.0)
									.color(colors.text_strong),
							)
							.fill(colors.raised)
							.stroke(egui::Stroke::new(1.0, colors.border))
							.corner_radius(13),
						);
						if grid
							.on_hover_cursor(egui::CursorIcon::PointingHand)
							.on_hover_text("Show all watched streams side by side")
							.clicked()
						{
							self.voice_focus = None;
							self.voice_stage.pinned_tile = None;
							self.voice_stage.video_pan = egui::Vec2::ZERO;
						}
					}
					let stop_all = ui.add_sized(
						egui::vec2(0.0, 26.0),
						egui::Button::new(
							RichText::new("Stop all").size(12.0).color(colors.danger),
						)
						.fill(colors.raised)
						.stroke(egui::Stroke::new(1.0, colors.border))
						.corner_radius(13),
					);
					if stop_all
						.on_hover_cursor(egui::CursorIcon::PointingHand)
						.on_hover_text("Stop watching every active stream")
						.clicked()
					{
						self.watch_request = Some(WatchRequest::StopAll);
					}
				}
				if hidden_audio_only > 0 {
					let label = format!("+{hidden_audio_only} audio-only hidden");
					let pill = ui.add_sized(
						egui::vec2(0.0, 26.0),
						egui::Button::new(
							RichText::new(label).size(12.0).color(colors.text_strong),
						)
						.fill(colors.raised)
						.stroke(egui::Stroke::new(1.0, colors.border))
						.corner_radius(13),
					);
					if pill
						.on_hover_cursor(egui::CursorIcon::PointingHand)
						.on_hover_text("Click to show audio-only participants")
						.clicked()
					{
						self.voice_stage.hide_non_video = false;
					}
				}
				if self_preview_hidden {
					let pill = ui.add_sized(
						egui::vec2(0.0, 26.0),
						egui::Button::new(
							RichText::new("Camera preview hidden · Show")
								.size(12.0)
								.color(colors.accent),
						)
						.fill(colors.raised)
						.stroke(egui::Stroke::new(1.0, colors.border))
						.corner_radius(13),
					);
					if pill
						.on_hover_cursor(egui::CursorIcon::PointingHand)
						.on_hover_text(
							"Your camera is still visible to others; click to show your local preview",
						)
						.clicked()
					{
						self.voice_stage.hide_self_camera_preview = false;
					}
				}
			});
			ui.add_space(6.0);
		}
		if tiles.is_empty() {
			return;
		}
		// Pinned tiles survive even without video; video focus survives while that tile still
		// shows video. Escape restores the grid once no modal, popup or overlay owns it.
		let mut pinned = self
			.voice_stage
			.pinned_tile
			.filter(|pinned| tiles.iter().any(|tile| tile.focus() == *pinned));
		let mut focus = self.voice_focus.filter(|focus| {
			tiles
				.iter()
				.any(|tile| tile.focus() == *focus && self.tile_has_video(state, channel, tile))
		});
		if (pinned.is_some() || focus.is_some())
			&& ui.is_enabled()
			&& !self.overlay_blocks_escape()
			&& ui.ctx().memory(|memory| memory.top_modal_layer().is_none())
			&& !egui::Popup::is_any_open(ui.ctx())
			&& ui
				.ctx()
				.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
		{
			pinned = None;
			focus = None;
			self.voice_stage.video_pan = egui::Vec2::ZERO;
		}
		self.voice_stage.pinned_tile = pinned;
		self.voice_focus = focus;
		let effective_focus = pinned.or(focus);
		// A live share turns the avatar-only DM stage into boxed tiles, as in Discord.
		let video = tiles.iter().any(|tile| {
			matches!(tile, Tile::Stream(_) | Tile::LocalScreen)
				|| self.tile_has_video(state, channel, tile)
		});
		let frameless = dm && !video && !state.is_group_dm(channel);
		let area = ui.available_rect_before_wrap();
		if area.width() < 40.0 || area.height() < 40.0 {
			return;
		}
		let multi_stream_primary: Vec<usize> = if effective_focus.is_none() && watched_count >= 2 {
			tiles
				.iter()
				.enumerate()
				.filter(
					|(_, tile)| matches!(tile, Tile::Stream(streamer) if self.watching(state, channel, *streamer)),
				)
				.map(|(index, _)| index)
				.collect()
		} else {
			Vec::new()
		};
		let mut toggle = None;
		if let Some(focus) = effective_focus {
			let index = tiles
				.iter()
				.position(|tile| tile.focus() == focus)
				.expect("validated focus");
			// The enlarged tile keeps the stage; everyone else becomes a small strip below it,
			// only when the pill-bar toggle asks for them.
			// A short stage drops the strip instead of squeezing the enlarged tile.
			let strip = if tiles.len() > 1
				&& self.voice_focus_participants
				&& area.height() >= MIN_STRIP + TILE_GAP + MIN_FOCUS
			{
				(area.height() * 0.18).clamp(MIN_STRIP, 124.0)
			} else {
				0.0
			};
			let main = egui::Rect::from_min_size(
				area.min,
				egui::vec2(
					area.width(),
					area.height() - strip - if strip > 0.0 { TILE_GAP } else { 0.0 },
				),
			);
			toggle = self.tile(ui, state, channel, &tiles[index], main, false, true);
			if strip > 0.0 {
				// Narrow stages show as many square-or-wider tiles as fit, never clipped ones.
				let fits = ((area.width() + TILE_GAP) / (strip + TILE_GAP)).floor() as usize;
				let shown = (tiles.len() - 1).min(fits.max(1));
				let width = ((area.width() - TILE_GAP * (shown as f32 - 1.0)) / shown as f32)
					.min(strip * 16.0 / 9.0);
				let size = egui::vec2(width, strip);
				let row = size.x * shown as f32 + TILE_GAP * (shown as f32 - 1.0);
				let mut x = area.center().x - row * 0.5;
				let top = main.bottom() + TILE_GAP;
				for (_, tile) in tiles
					.iter()
					.enumerate()
					.filter(|(position, _)| *position != index)
					.take(shown)
				{
					let rect = egui::Rect::from_min_size(egui::pos2(x, top), size);
					x += size.x + TILE_GAP;
					if let Some(focus) = self.tile(ui, state, channel, tile, rect, false, false) {
						toggle = Some(focus);
					}
				}
			}
		} else if multi_stream_primary.len() >= 2 {
			// Multi-Stream Grid: watched streams share the full main stage side by side (2x1 or
			// 2x2) without the 620 px single-tile cap, while other participants sit in the strip.
			let secondary_count = tiles.len().saturating_sub(multi_stream_primary.len());
			let strip = if secondary_count > 0
				&& self.voice_focus_participants
				&& area.height() >= MIN_STRIP + TILE_GAP + MIN_FOCUS
			{
				(area.height() * 0.18).clamp(MIN_STRIP, 124.0)
			} else {
				0.0
			};
			let main = egui::Rect::from_min_size(
				area.min,
				egui::vec2(
					area.width(),
					area.height() - strip - if strip > 0.0 { TILE_GAP } else { 0.0 },
				),
			);
			let (columns, size) = best_fit(multi_stream_primary.len(), main.size(), f32::INFINITY);
			if size.x >= 24.0 && size.y >= 24.0 {
				let rows = multi_stream_primary.len().div_ceil(columns);
				let content = size.y * rows as f32 + TILE_GAP * (rows as f32 - 1.0);
				let top = main.top() + ((main.height() - content) * 0.5).max(0.0);
				for row in 0..rows {
					let first = row * columns;
					let in_row = (multi_stream_primary.len() - first).min(columns);
					let width = size.x * in_row as f32 + TILE_GAP * (in_row as f32 - 1.0);
					let mut x = main.center().x - width * 0.5;
					let y = top + (size.y + TILE_GAP) * row as f32;
					for &tile_index in &multi_stream_primary[first..first + in_row] {
						let rect = egui::Rect::from_min_size(egui::pos2(x, y), size);
						x += size.x + TILE_GAP;
						if let Some(focus) =
							self.tile(ui, state, channel, &tiles[tile_index], rect, false, false)
						{
							toggle = Some(focus);
						}
					}
				}
			}
			if strip > 0.0 {
				let fits = ((area.width() + TILE_GAP) / (strip + TILE_GAP)).floor() as usize;
				let shown = secondary_count.min(fits.max(1));
				let width = ((area.width() - TILE_GAP * (shown as f32 - 1.0)) / shown as f32)
					.min(strip * 16.0 / 9.0);
				let size = egui::vec2(width, strip);
				let row = size.x * shown as f32 + TILE_GAP * (shown as f32 - 1.0);
				let mut x = area.center().x - row * 0.5;
				let top = main.bottom() + TILE_GAP;
				for (position, tile) in tiles
					.iter()
					.enumerate()
					.filter(|(position, _)| !multi_stream_primary.contains(position))
					.take(shown)
				{
					let _ = position;
					let rect = egui::Rect::from_min_size(egui::pos2(x, top), size);
					x += size.x + TILE_GAP;
					if let Some(focus) = self.tile(ui, state, channel, tile, rect, false, false) {
						toggle = Some(focus);
					}
				}
			}
		} else {
			// Pick the column count that makes the tiles largest inside the stage, so two
			// participants fill the width instead of sitting in a corner. Frameless DM avatars
			// instead keep Discord's tight spacing and shrink to fit a short panel.
			let (columns, size) = if frameless {
				frameless_fit(tiles.len(), area.size())
			} else {
				best_fit(tiles.len(), area.size(), 620.0)
			};
			if size.x < 24.0 || size.y < 24.0 {
				return;
			}
			let rows = tiles.len().div_ceil(columns);
			let content = size.y * rows as f32 + TILE_GAP * (rows as f32 - 1.0);
			let top = area.top() + ((area.height() - content) * 0.5).max(0.0);
			for row in 0..rows {
				let first = row * columns;
				let in_row = (tiles.len() - first).min(columns);
				let width = size.x * in_row as f32 + TILE_GAP * (in_row as f32 - 1.0);
				let mut x = area.center().x - width * 0.5;
				let y = top + (size.y + TILE_GAP) * row as f32;
				for tile in &tiles[first..first + in_row] {
					let rect = egui::Rect::from_min_size(egui::pos2(x, y), size);
					x += size.x + TILE_GAP;
					if let Some(focus) = self.tile(ui, state, channel, tile, rect, frameless, false)
					{
						toggle = Some(focus);
					}
				}
			}
		}
		if let Some(focus) = toggle {
			if self.voice_stage.pinned_tile == Some(focus) {
				self.voice_stage.pinned_tile = None;
				self.voice_focus = None;
			} else {
				self.voice_focus = (self.voice_focus != Some(focus)).then_some(focus);
			}
			self.voice_stage.video_pan = egui::Vec2::ZERO;
		}
	}

	fn watching(&self, state: &State, channel: Id, streamer: Id) -> bool {
		state.voice.active.as_ref().is_some_and(|call| {
			call.channel == channel && call.phase != Phase::Failed && call.is_watching(streamer)
		})
	}

	fn stream_view(&self, streamer: Id) -> Option<&egui::load::SizedTexture> {
		self.voice_stream_views
			.iter()
			.find(|(id, _)| *id == streamer)
			.map(|(_, texture)| texture)
			.or_else(|| {
				self.voice_stream_views
					.is_empty()
					.then_some(self.voice_stream_view.as_ref())
					.flatten()
			})
	}

	fn stream_status(&self, streamer: Id) -> &'static str {
		self.voice_stream_statuses
			.iter()
			.find(|(id, _)| *id == streamer)
			.map_or(self.voice_stream_status, |(_, status)| *status)
	}

	fn remote_texture(&self, user: Id) -> Option<&egui::load::SizedTexture> {
		self.voice_remote_video
			.iter()
			.find(|(id, _)| *id == user)
			.map(|(_, texture)| texture)
	}

	fn tile_has_video(&self, state: &State, channel: Id, tile: &Tile<'_>) -> bool {
		match tile {
			Tile::LocalScreen => self.screen.preview.is_some() || self.screen.preview_paused,
			Tile::Stream(streamer) => self.watching(state, channel, *streamer),
			Tile::Participant(entry) => {
				if self
					.power_modules
					.is_enabled(model::PowerModuleId::DisableCameras)
				{
					return false;
				}
				let own = state
					.user
					.as_ref()
					.is_some_and(|user| user.id == entry.participant.user);
				if own {
					self.voice_camera_preview.is_some()
						&& !self.voice_stage.hide_self_camera_preview
						&& state.voice.active.as_ref().is_some_and(|call| {
							call.channel == channel && call.camera && call.phase != Phase::Failed
						})
				} else {
					entry.participant.video && self.remote_texture(entry.participant.user).is_some()
				}
			}
		}
	}

	fn tile_video_dimensions(
		&self,
		state: &State,
		channel: Id,
		tile: &Tile<'_>,
	) -> Option<(egui::Vec2, bool)> {
		match tile {
			Tile::LocalScreen => self
				.screen
				.preview
				.as_ref()
				.map(|texture| (texture.resolution_vec2(), false)),
			Tile::Stream(streamer) if self.watching(state, channel, *streamer) => self
				.stream_view(*streamer)
				.map(|texture| (texture.size, false)),
			Tile::Participant(entry) => {
				let own = state
					.user
					.as_ref()
					.is_some_and(|user| user.id == entry.participant.user);
				if own && self.own_camera_active(state, channel) {
					self.voice_camera_preview
						.as_ref()
						.map(|texture| (texture.resolution_vec2(), self.voice_extras.camera_mirror))
				} else if entry.participant.video {
					self.remote_texture(entry.participant.user)
						.map(|texture| (texture.size, false))
				} else {
					None
				}
			}
			_ => None,
		}
	}

	/// Floating `Fit` / `Cover` / `1.5×` / `2.0×` selector for focused or fullscreen video tiles.
	/// Returns `true` if the user clicked any mode button (so the parent tile ignores that click).
	fn video_scale_selector(
		&mut self,
		ui: &mut egui::Ui,
		rect: egui::Rect,
		fullscreen: bool,
	) -> bool {
		if rect.width() < 240.0 || rect.height() < 96.0 {
			return false;
		}
		let colors = design::palette(ui);
		let btn_h = 26.0;
		let btn_w = 46.0;
		let gap = 4.0;
		let total_w = btn_w * VideoScaleMode::ALL.len() as f32
			+ gap * (VideoScaleMode::ALL.len() - 1) as f32
			+ 8.0;
		let right_offset = if fullscreen { 64.0 } else { 44.0 };
		let bar_rect = egui::Rect::from_min_size(
			egui::pos2(
				(rect.right() - right_offset - total_w).max(rect.left() + 8.0),
				rect.top() + 8.0,
			),
			egui::vec2(total_w, btn_h + 6.0),
		);
		ui.painter()
			.rect_filled(bar_rect, 8, colors.base.gamma_multiply(0.88));
		ui.painter().rect_stroke(
			bar_rect,
			8,
			egui::Stroke::new(1.0, colors.border),
			egui::StrokeKind::Inside,
		);
		let mut consumed = false;
		let mut x = bar_rect.left() + 4.0;
		let y = bar_rect.top() + 3.0;
		for mode in VideoScaleMode::ALL {
			let b_rect = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(btn_w, btn_h));
			x += btn_w + gap;
			let active = self.voice_stage.video_scale_mode == mode;
			let resp = ui.interact(
				b_rect,
				ui.scope_id().with(("video-scale-mode", mode.label())),
				egui::Sense::click(),
			);
			let fill = if active {
				colors.accent
			} else if resp.hovered() {
				colors.hover
			} else {
				colors.raised
			};
			let fg = if active {
				colors.accent_text
			} else {
				colors.text_strong
			};
			ui.painter().rect_filled(b_rect, 6, fill);
			ui.painter().text(
				b_rect.center(),
				egui::Align2::CENTER_CENTER,
				mode.label(),
				egui::FontId::new(11.5, design::medium_family(ui.ctx())),
				fg,
			);
			resp.widget_info(|| {
				egui::WidgetInfo::labeled(
					egui::Role::Button,
					true,
					format!("Video scale: {}", mode.label()),
				)
			});
			if resp
				.on_hover_cursor(egui::CursorIcon::PointingHand)
				.on_hover_text_with(|| {
					match mode {
						VideoScaleMode::Fit => "Fit whole video inside the frame",
						VideoScaleMode::Cover => "Crop edges to fill the frame",
						VideoScaleMode::Zoom150 => "Zoom 1.5× (drag video to pan)",
						VideoScaleMode::Zoom200 => "Zoom 2.0× (drag video to pan)",
					}
					.to_owned()
				})
				.clicked()
			{
				self.voice_stage.set_scale_mode(mode);
				consumed = true;
			}
		}
		consumed
	}

	/// Top-right Pin / Spotlight and (on local camera tile) Hide Self Preview overlay buttons.
	/// Returns `true` if any overlay button was clicked.
	fn tile_corner_actions(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		channel: Id,
		tile: &Tile<'_>,
		rect: egui::Rect,
		compact: bool,
	) -> bool {
		if rect.width() < 64.0 || rect.height() < 48.0 {
			return false;
		}
		let focus_key = tile.focus();
		let pinned = self.voice_stage.pinned_tile == Some(focus_key);
		let is_own_camera = matches!(tile, Tile::Participant(entry) if state
			.user
			.as_ref()
			.is_some_and(|u| u.id == entry.participant.user)
			&& self.own_camera_active(state, channel));
		let watched_streamer = match tile {
			Tile::Stream(streamer) if self.watching(state, channel, *streamer) => Some(*streamer),
			_ => None,
		};
		let stream_muted = watched_streamer
			.is_some_and(|streamer| self.voice_stream_muted_ids.contains(&streamer));
		let pointer_over = ui.rect_contains_pointer(rect);
		if !pinned && !stream_muted && !pointer_over {
			return false;
		}
		let colors = design::palette(ui);
		let btn_size = if compact { 24.0 } else { 28.0 };
		let margin = if compact { 5.0 } else { 8.0 };
		let mut right = rect.right() - margin;
		let top = rect.top() + margin;
		let mut consumed = false;

		if let Some(streamer) = watched_streamer
			&& pointer_over
			&& right - btn_size > rect.left() + margin
		{
			let close_rect = egui::Rect::from_min_size(
				egui::pos2(right - btn_size, top),
				egui::Vec2::splat(btn_size),
			);
			right -= btn_size + 4.0;
			let close_resp = ui.interact(
				close_rect,
				ui.scope_id().with(("voice-tile-stop-stream", tile.key())),
				egui::Sense::click(),
			);
			let close_fill = if close_resp.hovered() {
				colors.danger
			} else {
				colors.raised.gamma_multiply(0.92)
			};
			let close_fg = if close_resp.hovered() {
				colors.accent_text
			} else {
				colors.text_strong
			};
			ui.painter().rect_filled(close_rect, 6, close_fill);
			ui.painter().rect_stroke(
				close_rect,
				6,
				egui::Stroke::new(1.0, colors.border),
				egui::StrokeKind::Inside,
			);
			crate::icons::paint(
				ui.painter(),
				crate::icons::Icon::Close,
				close_rect.shrink(6.0),
				close_fg,
			);
			close_resp.widget_info(|| {
				egui::WidgetInfo::labeled(egui::Role::Button, true, "Stop watching stream")
			});
			if close_resp
				.on_hover_cursor(egui::CursorIcon::PointingHand)
				.on_hover_text_with(|| "Stop watching this stream".to_owned())
				.clicked()
			{
				self.watch_request = Some(WatchRequest::Stop(streamer));
				consumed = true;
			}
		}

		if (pinned || pointer_over) && right - btn_size > rect.left() + margin {
			let pin_rect = egui::Rect::from_min_size(
				egui::pos2(right - btn_size, top),
				egui::Vec2::splat(btn_size),
			);
			right -= btn_size + 4.0;
			let pin_resp = ui.interact(
				pin_rect,
				ui.scope_id().with(("voice-tile-pin", tile.key())),
				egui::Sense::click(),
			);
			let pin_fill = if pinned {
				colors.accent
			} else if pin_resp.hovered() {
				colors.hover
			} else {
				colors.raised.gamma_multiply(0.92)
			};
			let pin_fg = if pinned {
				colors.accent_text
			} else {
				colors.text_strong
			};
			ui.painter().rect_filled(pin_rect, 6, pin_fill);
			ui.painter().rect_stroke(
				pin_rect,
				6,
				egui::Stroke::new(1.0, colors.border),
				egui::StrokeKind::Inside,
			);
			crate::icons::paint(
				ui.painter(),
				crate::icons::Icon::Pin,
				pin_rect.shrink(5.0),
				pin_fg,
			);
			pin_resp.widget_info(|| {
				egui::WidgetInfo::labeled(
					egui::Role::Button,
					true,
					if pinned {
						"Unpin participant"
					} else {
						"Pin participant"
					},
				)
			});
			if pin_resp
				.on_hover_cursor(egui::CursorIcon::PointingHand)
				.on_hover_text_with(|| {
					if pinned {
						"Unpin from main stage slot"
					} else {
						"Pin / spotlight in main stage slot"
					}
					.to_owned()
				})
				.clicked()
			{
				self.voice_stage.toggle_pin(focus_key);
				if pinned && self.voice_focus == Some(focus_key) {
					self.voice_focus = None;
				}
				consumed = true;
			}
		}

		if let Some(streamer) = watched_streamer
			&& (pointer_over || stream_muted)
			&& right - btn_size > rect.left() + margin
		{
			let mute_rect = egui::Rect::from_min_size(
				egui::pos2(right - btn_size, top),
				egui::Vec2::splat(btn_size),
			);
			right -= btn_size + 4.0;
			let mute_resp = ui.interact(
				mute_rect,
				ui.scope_id().with(("voice-tile-mute-stream", tile.key())),
				egui::Sense::click(),
			);
			let mute_fill = if stream_muted {
				colors.danger
			} else if mute_resp.hovered() {
				colors.hover
			} else {
				colors.raised.gamma_multiply(0.92)
			};
			let mute_fg = if stream_muted {
				colors.accent_text
			} else {
				colors.text_strong
			};
			ui.painter().rect_filled(mute_rect, 6, mute_fill);
			ui.painter().rect_stroke(
				mute_rect,
				6,
				egui::Stroke::new(1.0, colors.border),
				egui::StrokeKind::Inside,
			);
			crate::icons::paint(
				ui.painter(),
				crate::icons::Icon::Speaker,
				mute_rect.shrink(5.0),
				mute_fg,
			);
			mute_resp.widget_info(|| {
				egui::WidgetInfo::labeled(
					egui::Role::Button,
					true,
					if stream_muted {
						"Unmute stream"
					} else {
						"Mute stream"
					},
				)
			});
			if mute_resp
				.on_hover_cursor(egui::CursorIcon::PointingHand)
				.on_hover_text_with(|| {
					if stream_muted {
						"Unmute this stream's audio"
					} else {
						"Mute this stream's audio"
					}
					.to_owned()
				})
				.clicked()
			{
				if stream_muted {
					self.voice_stream_muted_ids.remove(&streamer);
				} else {
					self.voice_stream_muted_ids.insert(streamer);
				}
				consumed = true;
			}
		}

		if is_own_camera && pointer_over && right - btn_size > rect.left() + margin {
			let hide_rect = egui::Rect::from_min_size(
				egui::pos2(right - btn_size, top),
				egui::Vec2::splat(btn_size),
			);
			let hide_resp = ui.interact(
				hide_rect,
				ui.scope_id().with(("voice-tile-hide-self", tile.key())),
				egui::Sense::click(),
			);
			let hide_fill = if hide_resp.hovered() {
				colors.hover
			} else {
				colors.raised.gamma_multiply(0.92)
			};
			ui.painter().rect_filled(hide_rect, 6, hide_fill);
			ui.painter().rect_stroke(
				hide_rect,
				6,
				egui::Stroke::new(1.0, colors.border),
				egui::StrokeKind::Inside,
			);
			crate::icons::paint(
				ui.painter(),
				crate::icons::Icon::EyeSlash,
				hide_rect.shrink(5.0),
				colors.text_strong,
			);
			hide_resp.widget_info(|| {
				egui::WidgetInfo::labeled(egui::Role::Button, true, "Hide My Camera Preview")
			});
			if hide_resp
				.on_hover_cursor(egui::CursorIcon::PointingHand)
				.on_hover_text_with(|| {
					"Hide your self-view camera tile locally (others still see your camera)"
						.to_owned()
				})
				.clicked()
			{
				self.voice_stage.hide_self_camera_preview = true;
				consumed = true;
			}
		}

		consumed
	}

	/// One stage tile. Returns its focus key when a video tile is clicked to enlarge or restore.
	#[allow(clippy::too_many_arguments)] // Placement and framing flags of one tile.
	fn tile(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		channel: Id,
		tile: &Tile<'_>,
		rect: egui::Rect,
		frameless: bool,
		focused: bool,
	) -> Option<StageFocus> {
		let has_video = self.tile_has_video(state, channel, tile);
		let zoomed_drag = focused && has_video && self.voice_stage.video_scale_mode.is_zoomed();
		let response = ui.interact(
			rect,
			ui.scope_id().with(("voice-tile", tile.key())),
			if zoomed_drag {
				egui::Sense::click_and_drag()
			} else if has_video || matches!(tile, Tile::Participant(_) | Tile::Stream(_)) {
				egui::Sense::click()
			} else {
				egui::Sense::hover()
			},
		);
		if !ui.is_rect_visible(rect) {
			return None;
		}
		if zoomed_drag
			&& let Some((image_size, mirror)) = self.tile_video_dimensions(state, channel, tile)
		{
			if response.dragged() {
				let delta = response.drag_delta();
				let fit_scale = (rect.width() / image_size.x).min(rect.height() / image_size.y);
				let scaled =
					image_size * (fit_scale * self.voice_stage.video_scale_mode.zoom_factor());
				if scaled.x > 0.0 && scaled.y > 0.0 {
					let sign_x = if mirror { 1.0 } else { -1.0 };
					let next = self.voice_stage.video_pan
						+ egui::vec2(sign_x * delta.x / scaled.x, -delta.y / scaled.y);
					self.voice_stage.video_pan = self
						.voice_stage
						.video_scale_mode
						.clamp_pan(rect, image_size, next);
				}
			}
			if response.double_clicked() {
				self.voice_stage.video_pan = egui::Vec2::ZERO;
			}
		}
		let compact = rect.height() < 132.0;
		let hint = match tile {
			Tile::LocalScreen => {
				self.screen_tile(ui, rect, compact, focused);
				self.screen
					.capture_status
					.unwrap_or("Your screen · local preview")
			}
			Tile::Stream(streamer) if has_video => {
				self.stream_tile(ui, state, rect, channel, *streamer, false, focused);
				egui::Popup::context_menu(&response)
					.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
					.show(|ui| {
						let multi = state
							.voice
							.active
							.as_ref()
							.is_some_and(|call| call.watching.len() > 1);
						let streamer_name = participant_user(state, channel, *streamer)
							.map_or("Participant", |user| user.name.as_str());
						let mut muted = self.voice_stream_muted_ids.contains(streamer);
						if ui
							.checkbox(&mut muted, format!("Mute {streamer_name}'s stream"))
							.changed()
						{
							if muted {
								self.voice_stream_muted_ids.insert(*streamer);
							} else {
								self.voice_stream_muted_ids.remove(streamer);
							}
						}
						self.stream_audio_controls(ui, Some(state), Some(*streamer));
						ui.separator();
						if ui
							.button(format!("Stop watching {streamer_name}"))
							.clicked()
						{
							self.watch_request = Some(WatchRequest::Stop(*streamer));
							ui.close();
						}
						if multi && ui.button("Stop watching all streams").clicked() {
							self.watch_request = Some(WatchRequest::StopAll);
							ui.close();
						}
					});
				"Screen share you are watching"
			}
			Tile::Stream(streamer) => {
				let watch = self.stream_invite_tile(ui, state, rect, channel, *streamer, compact);
				let can_watch = self.can_watch(state, channel, *streamer);
				response.widget_info(|| {
					egui::WidgetInfo::labeled(egui::Role::Button, can_watch, "Watch Stream")
				});
				if can_watch && (watch || response.clicked()) {
					// In the call, watch directly (DM calls have no guild roster entry);
					// otherwise join the channel first, like the hover preview's button.
					if state
						.voice
						.active
						.as_ref()
						.is_some_and(|call| call.channel == channel)
					{
						self.watch_request = Some(WatchRequest::Start(*streamer));
					} else {
						self.stream_preview_watch = Some((channel, *streamer));
					}
				}
				if can_watch {
					response.on_hover_cursor(egui::CursorIcon::PointingHand);
					return None;
				}
				"Join this voice channel before watching"
			}
			Tile::Participant(entry) => {
				self.participant_tile(ui, state, entry, rect, frameless, compact, focused);
				self.voice_participant_menu(&response, state, entry);
				""
			}
		};
		let mut overlay_consumed = false;
		if focused && has_video {
			overlay_consumed |= self.video_scale_selector(ui, rect, false);
		}
		overlay_consumed |= self.tile_corner_actions(ui, state, channel, tile, rect, compact);
		if has_video {
			let label = if zoomed_drag {
				"Drag to pan · double-click to center · Escape to exit"
			} else if focused {
				"Click or press Escape to return to the grid"
			} else {
				"Click to enlarge"
			};
			response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
			if !overlay_consumed && response.clicked() && !zoomed_drag {
				return Some(tile.focus());
			}
			let response = if zoomed_drag {
				let cursor = if response.dragged() {
					egui::CursorIcon::Grabbing
				} else {
					egui::CursorIcon::Grab
				};
				response.on_hover_cursor(cursor)
			} else {
				response
			};
			response.on_hover_text_with(|| {
				if hint.is_empty() {
					label.to_owned()
				} else {
					format!("{hint} · {label}")
				}
			});
		} else if !hint.is_empty() {
			response.on_hover_text_with(|| hint.to_owned());
		}
		None
	}

	fn screen_tile(&mut self, ui: &mut egui::Ui, rect: egui::Rect, compact: bool, focused: bool) {
		if self.screen.preview_paused {
			Self::paint_paused_preview(ui, rect);
			return;
		}
		let content = self
			.screen
			.preview
			.as_ref()
			.map(|texture| {
				let mode = if focused {
					self.voice_stage.video_scale_mode
				} else {
					VideoScaleMode::Fit
				};
				let pan = if focused {
					self.voice_stage.video_pan
				} else {
					egui::Vec2::ZERO
				};
				paint_scaled_video(
					ui,
					rect,
					texture.id(),
					texture.resolution_vec2(),
					mode,
					pan,
					false,
				)
			})
			.unwrap_or(rect);
		let opacity = self.badge_opacity();
		if !compact && opacity > 0.0 {
			name_badge_cached(
				&mut self.voice_label_cache,
				ui,
				content,
				"Your screen",
				"",
				STAGE_TEXT,
				None,
				opacity,
			);
		}
	}

	fn paint_paused_preview(ui: &egui::Ui, rect: egui::Rect) {
		ui.painter().rect_filled(rect, 8, egui::Color32::BLACK);
		let width = (rect.width() - 48.0).max(40.0);
		let title_size = if rect.height() < 160.0 { 16.0 } else { 22.0 };
		let body_size = if rect.height() < 160.0 { 13.0 } else { 16.0 };
		let title = ui.painter().layout(
			crate::i18n::translate("screen-preview-paused-title"),
			egui::FontId::new(title_size, design::semibold_family(ui.ctx())),
			egui::Color32::WHITE,
			width,
		);
		let body = ui.painter().layout(
			crate::i18n::translate("screen-preview-paused-body"),
			egui::FontId::proportional(body_size),
			STAGE_MUTED,
			width,
		);
		let gap = 8.0;
		let top = rect.center().y - (title.size().y + gap + body.size().y) / 2.0;
		let title_height = title.size().y;
		ui.painter().galley(
			egui::pos2(rect.center().x - title.size().x / 2.0, top),
			title,
			egui::Color32::WHITE,
		);
		ui.painter().galley(
			egui::pos2(
				rect.center().x - body.size().x / 2.0,
				top + title_height + gap,
			),
			body,
			STAGE_MUTED,
		);
	}

	/// The screen share this device chose to watch: the latest decoded picture or a status.
	#[allow(clippy::too_many_arguments)]
	fn stream_tile(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		rect: egui::Rect,
		channel: Id,
		streamer: Id,
		overlay: bool,
		focused: bool,
	) {
		let content = match self.stream_view(streamer).copied() {
			Some(texture) => {
				let mode = if focused {
					self.voice_stage.video_scale_mode
				} else {
					VideoScaleMode::Fit
				};
				let pan = if focused {
					self.voice_stage.video_pan
				} else {
					egui::Vec2::ZERO
				};
				paint_scaled_video(ui, rect, texture.id, texture.size, mode, pan, false)
			}
			None => {
				ui.painter().rect_filled(rect, 8, TILE_FILL);
				if rect.height() >= 132.0 {
					let raw_status = self.stream_status(streamer);
					let status = if raw_status.is_empty() {
						"Connecting to the stream…"
					} else {
						raw_status
					};
					let icon_rect = egui::Rect::from_center_size(
						rect.center() - egui::vec2(0.0, 18.0),
						egui::Vec2::splat(24.0),
					);
					crate::icons::paint(
						ui.painter(),
						crate::icons::Icon::ScreenShare,
						icon_rect,
						STAGE_MUTED,
					);
					ui.painter().text(
						rect.center() + egui::vec2(0.0, 18.0),
						egui::Align2::CENTER_CENTER,
						status,
						egui::FontId::proportional(13.0),
						STAGE_MUTED,
					);
				}
				rect
			}
		};
		// Even a small strip-sized share names whose screen it is.
		let opacity = self.badge_opacity();
		if content.height() >= 72.0 && opacity > 0.0 {
			let name = participant_user(state, channel, streamer)
				.map_or("Participant", |user| user.name.as_str());
			name_badge_cached(
				&mut self.voice_label_cache,
				ui,
				content,
				name,
				"'s screen",
				STAGE_TEXT,
				None,
				opacity,
			);
		}
		// Fullscreen has no call bar, so it keeps its own small audio and stop actions.
		if overlay {
			self.stream_overlay_controls(ui, content, streamer);
		}
	}

	/// Bottom-right actions over a fullscreen share: stream audio and Stop watching.
	fn stream_overlay_controls(&mut self, ui: &mut egui::Ui, content: egui::Rect, streamer: Id) {
		let height = 40.0;
		let stop_label = "Stop watching";
		let galley = cached_singleline_galley(
			&mut self.voice_label_cache,
			ui,
			stop_label,
			13.0,
			egui::Color32::WHITE,
		);
		let stop = egui::Rect::from_min_size(
			content.right_bottom() - egui::vec2(16.0 + galley.size().x + 24.0, 16.0 + height),
			egui::vec2(galley.size().x + 24.0, height),
		);
		let audio = egui::Rect::from_min_size(
			stop.left_top() - egui::vec2(8.0 + height, 0.0),
			egui::Vec2::splat(height),
		);
		let danger = design::palette(ui).danger;
		let muted = self.voice_stream_volume_for(streamer) == 0;
		let response = ui.allocate_rect(audio, egui::Sense::click());
		ui.painter().rect_filled(
			audio,
			8,
			egui::Color32::from_black_alpha(if response.hovered() { 220 } else { 170 }),
		);
		crate::icons::paint(
			ui.painter(),
			crate::icons::Icon::Speaker,
			audio.shrink(10.0),
			if muted { danger } else { egui::Color32::WHITE },
		);
		response
			.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Stream audio"));
		egui::Popup::menu(&response)
			.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
			.show(|ui| {
				let mut stream_muted = self.voice_stream_muted_ids.contains(&streamer);
				if ui.checkbox(&mut stream_muted, "Mute this stream").changed() {
					if stream_muted {
						self.voice_stream_muted_ids.insert(streamer);
					} else {
						self.voice_stream_muted_ids.remove(&streamer);
					}
				}
				self.stream_audio_controls(ui, None, Some(streamer));
			});
		let response = ui.allocate_rect(stop, egui::Sense::click());
		ui.painter().rect_filled(
			stop,
			8,
			if response.hovered() {
				danger
			} else {
				egui::Color32::from_black_alpha(170)
			},
		);
		ui.painter().galley(
			stop.center() - galley.size() * 0.5,
			galley,
			egui::Color32::WHITE,
		);
		response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, stop_label));
		if response
			.on_hover_text_with(|| "Stop receiving this screen share".to_owned())
			.clicked()
		{
			self.watch_request = Some(WatchRequest::Stop(streamer));
		}
	}

	/// Whether a click on a live share's box may start watching it (joining if needed).
	fn can_watch(&self, state: &State, channel: Id, streamer: Id) -> bool {
		let connected = state.voice.active.as_ref().is_some_and(|call| {
			call.channel == channel && matches!(call.phase, Phase::Connected | Phase::Waiting)
		});
		(connected || (state.voice.active.is_none() && state.can_call(channel)))
			&& state.user.as_ref().is_none_or(|user| user.id != streamer)
	}

	/// A live share nobody here watches yet: a dark box with a LIVE pill,
	/// the streamer's name and a Watch Stream button. Returns true when the box is clicked.
	fn stream_invite_tile(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		rect: egui::Rect,
		channel: Id,
		streamer: Id,
		compact: bool,
	) -> bool {
		let colors = design::palette(ui);
		ui.painter().rect_filled(rect, 8, PILL_FILL);
		let name = participant_user(state, channel, streamer)
			.map_or("Participant", |user| user.name.as_str());
		paint_live_pill(ui, rect, compact, colors.badge_fill());
		let enabled = self.can_watch(state, channel, streamer);
		if !compact {
			self.watch_stream_button(ui, rect, name, enabled);
		}
		// One click target over the whole box, button included.
		let response = ui.interact(
			rect,
			ui.scope_id().with(("voice-watch-stream", streamer)),
			if enabled {
				egui::Sense::click()
			} else {
				egui::Sense::hover()
			},
		);
		enabled && response.clicked()
	}

	fn watch_stream_button(
		&mut self,
		ui: &mut egui::Ui,
		rect: egui::Rect,
		name: &str,
		enabled: bool,
	) {
		let opacity = self.badge_opacity();
		if opacity > 0.0 {
			name_badge_cached(
				&mut self.voice_label_cache,
				ui,
				rect,
				name,
				"'s screen",
				STAGE_TEXT,
				None,
				opacity,
			);
		}
		let label = "Watch Stream";
		let galley = cached_singleline_galley(
			&mut self.voice_label_cache,
			ui,
			label,
			14.0,
			egui::Color32::WHITE,
		);
		let icon = 18.0;
		let size = egui::vec2(galley.size().x + icon + 8.0 + 32.0, 36.0);
		let button = egui::Rect::from_center_size(rect.center(), size);
		if !rect.contains_rect(button) {
			return;
		}
		let fill = if !enabled {
			egui::Color32::from_white_alpha(24)
		} else if ui.rect_contains_pointer(button) {
			egui::Color32::from_white_alpha(56)
		} else {
			egui::Color32::from_white_alpha(36)
		};
		ui.painter().rect_filled(button, 8, fill);
		let text = if enabled {
			egui::Color32::WHITE
		} else {
			STAGE_MUTED
		};
		let left = button.center().x - (galley.size().x + icon + 8.0) * 0.5;
		crate::icons::paint(
			ui.painter(),
			crate::icons::Icon::ScreenShare,
			egui::Rect::from_min_size(
				egui::pos2(left, button.center().y - icon * 0.5),
				egui::Vec2::splat(icon),
			),
			text,
		);
		ui.painter().galley(
			egui::pos2(left + icon + 8.0, button.center().y - galley.size().y * 0.5),
			galley,
			text,
		);
	}

	fn stream_audio_controls(
		&mut self,
		ui: &mut egui::Ui,
		state: Option<&State>,
		streamer: Option<Id>,
	) {
		ui.set_width(240.0);
		if let Some(id) = streamer {
			let mut vol = u16::from(self.voice_stream_volumes.get(&id).copied().unwrap_or(100));
			if gain_slider(ui, &mut vol, "voice-stream-audio-controls-stream-volume").changed() {
				self.voice_stream_volumes.insert(id, vol.min(200) as u8);
			}
			return;
		}
		ui.checkbox(
			&mut self.voice_stream_muted,
			crate::i18n::translate("voice-stream-audio-controls-mute-stream-audio"),
		);
		let watched: Vec<Id> = state
			.and_then(|s| s.voice.active.as_ref())
			.map(|call| call.watching.clone())
			.unwrap_or_default();
		if watched.is_empty() {
			gain_slider(
				ui,
				self.voice_stream_volume.get_or_insert(100),
				"voice-stream-audio-controls-stream-volume",
			);
			return;
		}
		let channel = state
			.and_then(|s| s.voice.active.as_ref())
			.map(|call| call.channel);
		for id in watched {
			let name = state
				.zip(channel)
				.and_then(|(s, c)| participant_user(s, c, id))
				.map_or_else(|| format!("User {id}"), |u| u.name.clone());
			let mut muted = self.voice_stream_muted_ids.contains(&id);
			if ui.checkbox(&mut muted, &name).changed() {
				if muted {
					self.voice_stream_muted_ids.insert(id);
				} else {
					self.voice_stream_muted_ids.remove(&id);
				}
			}
			let mut vol = u16::from(self.voice_stream_volumes.get(&id).copied().unwrap_or(100));
			if gain_slider(ui, &mut vol, "voice-stream-audio-controls-stream-volume").changed() {
				self.voice_stream_volumes.insert(id, vol.min(200) as u8);
			}
		}
	}

	/// Apply a tile's watch click once the stage has mutable state again.
	pub(super) fn apply_watch_request(&mut self, state: &mut State) {
		match self.watch_request.take() {
			// A single share opens enlarged; adding a second opens the side-by-side multi-stream grid.
			Some(WatchRequest::Start(user)) => {
				if state.watch_stream(user).is_some() {
					let watched_count = state
						.voice
						.active
						.as_ref()
						.map_or(0, |call| call.watching.len());
					if watched_count >= 2 {
						self.voice_focus = None;
						self.voice_stage.pinned_tile = None;
					} else {
						self.voice_focus = Some(StageFocus::Stream(user));
					}
					if self.voice_open_streams_in_popout {
						self.open_voice_popout();
					}
				} else if state.voice.active.as_ref().is_some_and(|call| {
					!call.is_watching(user)
						&& call.watching.len() >= client_core::voice::MAX_WATCHED_STREAMS
				}) {
					self.toasts
						.push(design::Level::Info, "You can watch up to 4 streams at once");
				}
			}
			Some(WatchRequest::Stop(user)) => {
				state.stop_watching_stream(user);
				self.voice_stream_muted_ids.remove(&user);
				self.voice_stream_volumes.remove(&user);
				if self.voice_focus == Some(StageFocus::Stream(user)) {
					self.voice_focus = None;
				}
				if self.voice_stage.pinned_tile == Some(StageFocus::Stream(user)) {
					self.voice_stage.pinned_tile = None;
				}
			}
			Some(WatchRequest::StopAll) => {
				state.stop_watching();
				self.voice_stream_muted_ids.clear();
				self.voice_stream_volumes.clear();
				if matches!(self.voice_focus, Some(StageFocus::Stream(_))) {
					self.voice_focus = None;
				}
				if matches!(self.voice_stage.pinned_tile, Some(StageFocus::Stream(_))) {
					self.voice_stage.pinned_tile = None;
				}
			}
			None => {}
		}
	}
	pub(super) fn apply_ring_request(&mut self, state: &mut State, commands: &mut Vec<Command>) {
		if let Some((channel, request, recipient, stop)) = self.ring_request.take()
			&& let Some(command) = state.ring_recipient(channel, request, recipient, stop)
		{
			state.voice.ring_error = None;
			commands.push(command);
		}
	}

	#[allow(clippy::too_many_arguments)]
	fn participant_tile(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		entry: &RosterEntry,
		rect: egui::Rect,
		frameless: bool,
		compact: bool,
		focused: bool,
	) {
		let size = rect.size();
		let (user, name) = resolve_member(state, entry);
		let colors = design::palette(ui);
		let own = state
			.user
			.as_ref()
			.is_some_and(|user| user.id == entry.participant.user);
		let call = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.channel == entry.channel && call.phase != Phase::Failed);
		let inactive = inactive_recipient(state, entry.channel, entry.participant.user);
		let cameras_disabled = self
			.power_modules
			.is_enabled(model::PowerModuleId::DisableCameras);
		let user_video_disabled = !own
			&& self
				.voice_stage
				.disabled_video_users
				.contains(&entry.participant.user);
		let camera_suppressed = (cameras_disabled || user_video_disabled)
			&& ((!own && entry.participant.video) || (own && call.is_some_and(|call| call.camera)));
		// The local preview is mirrored like a webcam; remote cameras fill the tile edge to edge.
		let video = if cameras_disabled || user_video_disabled {
			None
		} else if own
			&& call.is_some_and(|call| call.camera)
			&& !self.voice_stage.hide_self_camera_preview
		{
			self.voice_camera_preview.as_ref().map(|texture| {
				(
					texture.id(),
					texture.resolution_vec2(),
					self.voice_extras.camera_mirror,
				)
			})
		} else if entry.participant.video {
			self.remote_texture(entry.participant.user)
				.map(|texture| (texture.id, texture.size, false))
		} else {
			None
		};
		if !frameless {
			ui.painter().rect_filled(rect, 8, TILE_FILL);
		}
		if let Some((id, image, mirror)) = video {
			if focused {
				paint_scaled_video(
					ui,
					rect,
					id,
					image,
					self.voice_stage.video_scale_mode,
					self.voice_stage.video_pan,
					mirror,
				);
			} else {
				cover_image(ui, rect, id, image, mirror);
			}
		}
		let full_vc_pfp = self
			.power_modules
			.is_enabled(model::PowerModuleId::FullVcPfp)
			&& video.is_none()
			&& !frameless;
		let full_pfp_painted = full_vc_pfp
			&& user
				.is_some_and(|user| self.avatars.paint_user_cover(ui, user, rect, 8, state.demo));
		let speaking = self.is_speaking(state, entry.channel, &entry.participant);
		let avatar_size = tile_avatar(size, frameless);
		let ringing = inactive
			&& state
				.voice
				.ringing(entry.channel)
				.contains(&entry.participant.user);
		if full_pfp_painted {
			// Subtle dark vignette at the bottom of the tile keeps the name badge legible.
			chrome_shade(ui, rect, (size.y * 0.48).clamp(28.0, 72.0), true, 0.85);
			if ringing {
				ui.painter()
					.rect_filled(rect, 8, egui::Color32::from_black_alpha(120));
			}
		}
		let offset = if compact {
			0.0
		} else if frameless {
			14.0
		} else {
			10.0
		};
		let avatar_rect = egui::Rect::from_center_size(
			rect.center() - egui::vec2(0.0, offset),
			egui::Vec2::splat(avatar_size),
		);
		let avatar = if full_pfp_painted {
			ui.interact(
				rect,
				ui.scope_id()
					.with(("voice-tile-full-pfp", entry.participant.user)),
				egui::Sense::click(),
			)
		} else {
			let mut avatar_ui = ui.new_child(egui::UiBuilder::new().max_rect(avatar_rect));
			if video.is_some() {
				avatar_ui.set_opacity(0.0);
			} else if ringing {
				// Only a ringing recipient keeps a faded seat before joining.
				avatar_ui.set_opacity(0.45);
			}
			if ringing && video.is_none() {
				ringing_pulse(ui, avatar_rect);
			}
			if let Some(user) = user {
				self.avatars
					.show(&mut avatar_ui, user, avatar_size, state.demo)
			} else {
				design::avatar(&mut avatar_ui, name, avatar_size)
			}
		};
		// Mute state reads as Discord's red ring plus the matching slashed glyph.
		let shown = shown_participant(state, entry);
		let silenced = if inactive {
			None
		} else if shown.deafened || shown.server_deafened {
			Some(crate::icons::Icon::HeadphonesSlash)
		} else if shown.muted || shown.server_muted {
			Some(crate::icons::Icon::MicrophoneSlash)
		} else if self.voice_user_locally_muted(entry.participant.user) {
			// Silenced on this device only; the speaker glyph separates it from a microphone mute.
			Some(crate::icons::Icon::Speaker)
		} else {
			None
		};
		if let Some(icon) = silenced
			&& video.is_none()
		{
			if full_pfp_painted {
				if compact {
					let badge = rect.right_bottom() - egui::Vec2::splat(11.0);
					ui.painter().circle_filled(badge, 9.0, STAGE_FILL);
					ui.painter().circle_filled(badge, 7.0, colors.badge_fill());
					crate::icons::paint(
						ui.painter(),
						icon,
						egui::Rect::from_center_size(badge, egui::Vec2::splat(9.0)),
						egui::Color32::WHITE,
					);
				}
			} else {
				ui.painter().circle_stroke(
					avatar.rect.center(),
					avatar.rect.width() * 0.5 + 2.0,
					egui::Stroke::new(2.0, colors.danger),
				);
				// The badge scales down with small avatars so it never hides the face.
				let radius = (avatar_size * 0.2).clamp(7.0, 12.0);
				let badge = avatar.rect.right_bottom() - egui::Vec2::splat(avatar_size * 0.14);
				ui.painter().circle_filled(badge, radius, STAGE_FILL);
				ui.painter()
					.circle_filled(badge, radius - 2.0, colors.badge_fill());
				crate::icons::paint(
					ui.painter(),
					icon,
					egui::Rect::from_center_size(badge, egui::Vec2::splat(radius)),
					egui::Color32::WHITE,
				);
			}
		}
		if silenced.is_none() && speaking {
			if video.is_none() && frameless {
				speaking_avatar(ui, &avatar, name);
			}
			if !frameless {
				ui.painter().rect_stroke(
					rect.shrink(1.0),
					8,
					egui::Stroke::new(2.0, colors.positive),
					egui::StrokeKind::Inside,
				);
			}
		}
		self.voice_participant_menu(&avatar, state, entry);
		if inactive {
			let label = crate::i18n::translate(if ringing {
				"voice-recipient-ringing"
			} else {
				"voice-recipient-not-in-call"
			});
			avatar.widget_info(|| {
				egui::WidgetInfo::labeled(egui::Role::Image, true, format!("{name} · {label}"))
			});
			avatar
				.clone()
				.on_hover_text_with(|| format!("{name} · {label}"));
			// Plates keep a small corner status; the frameless DM stage relies on the ring.
			if !frameless && !compact {
				ui.put(
					egui::Rect::from_min_size(
						rect.left_top() + egui::vec2(8.0, 6.0),
						egui::vec2((size.x - 16.0).max(16.0), 18.0),
					),
					egui::Label::new(RichText::new(label).size(11.0).color(STAGE_MUTED)).truncate(),
				);
			}
		}
		if let Some(user) = user {
			self.profile.person_click(ui, &avatar, None, user);
		}
		// Discord's LIVE pill marks a streamer on every tile size; strip tiles get a small one
		// so it never covers the avatar. Clicking a remote streamer's LIVE pill starts watching.
		if entry.participant.streaming {
			let live = paint_live_pill(ui, rect, compact, colors.badge_fill());
			let can_watch = !own && self.can_watch(state, entry.channel, entry.participant.user);
			if can_watch {
				let live_resp = ui.interact(
					live.expand(4.0),
					ui.scope_id()
						.with(("voice-live-pill", entry.participant.user)),
					egui::Sense::click(),
				);
				if live_resp
					.on_hover_cursor(egui::CursorIcon::PointingHand)
					.on_hover_text("Watch Stream")
					.clicked()
				{
					if state
						.voice
						.active
						.as_ref()
						.is_some_and(|call| call.channel == entry.channel)
					{
						self.watch_request = Some(WatchRequest::Start(entry.participant.user));
					} else {
						self.stream_preview_watch = Some((entry.channel, entry.participant.user));
					}
				}
			}
		}
		if camera_suppressed && !compact {
			let label = "Cameras disabled";
			let font = egui::FontId::new(11.0, design::medium_family(ui.ctx()));
			let galley = ui
				.painter()
				.layout_no_wrap(label.to_owned(), font, STAGE_MUTED);
			let pill_w = (galley.size().x + 28.0).min((size.x - 16.0).max(28.0));
			let pill_h = 20.0;
			let badge_rect = egui::Rect::from_min_size(
				egui::pos2(rect.right() - 8.0 - pill_w, rect.top() + 8.0),
				egui::vec2(pill_w, pill_h),
			);
			ui.painter().rect_filled(badge_rect, 6, PILL_FILL);
			let icon_rect = egui::Rect::from_center_size(
				egui::pos2(badge_rect.left() + 11.0, badge_rect.center().y),
				egui::Vec2::splat(12.0),
			);
			crate::icons::paint(
				ui.painter(),
				crate::icons::Icon::VideoSlash,
				icon_rect,
				STAGE_MUTED,
			);
			if pill_w > 34.0 {
				ui.painter().galley(
					egui::pos2(
						icon_rect.right() + 5.0,
						badge_rect.center().y - galley.size().y * 0.5,
					),
					galley,
					STAGE_MUTED,
				);
			}
		}
		if compact {
			return;
		}
		// Name label with the mute glyph: a bottom-left badge on plates, centred under the
		// avatar once the plates are gone.
		let tile_name_color =
			if crate::power_modules::enabled(ui.ctx(), model::PowerModuleId::RoleColorEverywhere) {
				let guild = (entry.guild.0 != 0)
					.then_some(entry.guild)
					.or_else(|| state.channel(entry.channel).and_then(|c| c.guild));
				crate::identity_tools::user_role_color_rgb(
					state,
					guild,
					Some(entry.channel),
					entry.participant.user,
				)
				.map_or(STAGE_TEXT, |rgb| {
					design::role_name_color(rgb, STAGE_FILL, STAGE_TEXT)
				})
			} else {
				STAGE_TEXT
			};
		if frameless {
			// One truncated line: tight avatar spacing must not wrap long names into the bar.
			let mut job = egui::text::LayoutJob::simple_singleline(
				name.to_owned(),
				egui::FontId::new(13.0, design::medium_family(ui.ctx())),
				tile_name_color,
			);
			job.wrap = egui::text::TextWrapping::truncate_at_width((size.x - 8.0).max(20.0));
			let galley = ui.painter().layout_job(job);
			ui.painter().galley(
				egui::pos2(
					rect.center().x - galley.size().x * 0.5,
					avatar_rect.bottom() + 24.0 - galley.size().y * 0.5,
				),
				galley,
				tile_name_color,
			);
		} else {
			let opacity = self.badge_opacity();
			if opacity > 0.0 {
				name_badge_cached(
					&mut self.voice_label_cache,
					ui,
					rect,
					name,
					"",
					tile_name_color,
					silenced.filter(|_| video.is_some()),
					opacity,
				);
			}
		}
	}

	fn stage_notices(
		&self,
		state: &State,
		channel: Id,
		connected: bool,
	) -> Vec<(&'static str, bool)> {
		let mut notices = Vec::new();
		if let Some(call) = state.voice.active.as_ref().filter(|c| c.channel == channel) {
			if let Some((_, _, error)) = state
				.voice
				.ring_error
				.filter(|(id, request, _)| *id == channel && *request == call.request)
			{
				notices.push((error, true));
			}
			// Screen-share and stream outcomes arrive as toasts; progress lives in the
			// tiles and control tooltips, so the stage carries no status line for them.
			if !self.voice_camera_status.is_empty() {
				notices.push((self.voice_camera_status, false));
			}
			if call.server_deafened {
				notices.push(("Deafened by the server", false));
			} else if call.server_muted {
				notices.push(("Muted by the server", false));
			}
			if !state.demo && !state.can_speak(channel) {
				notices.push((
					"Speaking is unavailable in this channel. You can still listen.",
					false,
				));
			} else if !state.demo
				&& state.permission(channel, model::permissions::USE_VAD) != Some(true)
			{
				notices.push((
					"Push-to-talk is required to speak here. Enable it in Voice settings.",
					false,
				));
			}
		} else if !connected {
			if state.demo {
				notices.push((
					"Synthetic participants · microphone and speakers are off.",
					false,
				));
			} else if let Some(reason) = self.call_unavailable(state, channel) {
				notices.push((reason, false));
			}
		}
		notices
	}

	pub(crate) fn call_unavailable(&self, state: &State, channel: Id) -> Option<&'static str> {
		self.calls_unavailable(state).or_else(|| {
			if state
				.voice
				.active
				.as_ref()
				.is_some_and(|call| call.channel == channel)
			{
				Some("You are already in this call.")
			} else if !state.can_call(channel) {
				Some("Joining this channel is unavailable with current permission information.")
			} else {
				// Refused here, before any switch leaves the current call for a full room.
				state.call_full(channel)
			}
		})
	}

	/// Why no call can start right now, whichever channel: the part of [`Self::call_unavailable`]
	/// that profile cards receive each frame, as they cannot see this view.
	pub(crate) fn calls_unavailable(&self, state: &State) -> Option<&'static str> {
		if state.demo {
			Some("Calls are unavailable in the offline preview. No microphone is accessed.")
		} else if !self.voice_available {
			Some("Voice is unavailable in this session.")
		} else if state.auth != AuthState::Authenticated || !state.gateway_connected {
			Some("Reconnect to Discord before calling.")
		} else if self
			.voice_switch
			.as_ref()
			.is_some_and(|switch| switch.confirmed_at.is_some())
		{
			Some("Waiting for the previous call to disconnect.")
		} else {
			None
		}
	}

	/// Device-free membership check with a synthetic connected DM call.
	#[cfg(all(debug_assertions, feature = "demo"))]
	pub fn debug_call_membership_check(mut state: State) {
		state.demo = false;
		let call = state.voice.active.as_ref().unwrap();
		let channel = call.channel;
		let own = state.user.as_ref().unwrap().id;
		let peer = call
			.participants
			.iter()
			.find(|p| p.user != own)
			.unwrap()
			.user;
		assert!(
			stage_participants(&state, channel)
				.iter()
				.any(|p| p.participant.user == peer)
		);
		state.apply_voice(client_core::voice::Event::State {
			guild: None,
			member: None,
			server_muted: false,
			server_deafened: false,
			request: None,
			channel: None,
			user: peer,
			session: None,
			negotiation_revision: None,
			muted: false,
			deafened: false,
			video: false,
			streaming: false,
		});
		assert!(
			!stage_participants(&state, channel)
				.iter()
				.any(|p| p.participant.user == peer)
		);
		for ringing in [vec![peer], vec![]] {
			let expected = !ringing.is_empty();
			state.apply_voice(client_core::voice::Event::Call {
				channel,
				ringing: Some(ringing),
				participants: None,
				unavailable: false,
			});
			assert_eq!(
				stage_participants(&state, channel)
					.iter()
					.any(|p| p.participant.user == peer),
				expected
			);
		}
	}

	/// Device-free check; the caller supplies an offline synthetic call fixture.
	#[cfg(all(debug_assertions, feature = "demo"))]
	pub fn debug_call_switch_check(mut state: State) {
		state.demo = false;
		state.gateway_connected = true;
		assert!(state.start_call(Id(25), false).is_some());
		let mut view = Self {
			voice_available: true,
			..Default::default()
		};
		let mut commands = Vec::new();
		view.request_call(&mut state, Id(22), false, &mut commands);
		assert!(commands.is_empty());
		let from = view
			.voice_switch
			.as_ref()
			.expect("switch requires confirmation")
			.from;
		assert_eq!(state.voice.active.as_ref().unwrap().channel, from.0);
		assert!(state.leave_call().is_some());
		view.voice_switch.as_mut().unwrap().confirmed_at = Some(std::time::Instant::now());
		let ctx = egui::Context::default();
		state.apply_voice(client_core::voice::Event::Departed {
			channel: from.0,
			request: from.1 + 1,
		});
		view.show_call_switch(&ctx, &mut state, &mut commands);
		assert!(commands.is_empty());
		state.apply_voice(client_core::voice::Event::Departed {
			channel: from.0,
			request: from.1,
		});
		view.show_call_switch(&ctx, &mut state, &mut commands);
		assert!(commands.is_empty(), "audio teardown must complete too");
		view.voice_switch_ready = true;
		view.show_call_switch(&ctx, &mut state, &mut commands);
		assert!(matches!(
			commands.as_slice(),
			[Command::Voice(client_core::voice::Command::Join {
				channel: Id(22),
				ring: false,
				..
			})]
		));
		assert!(view.voice_switch.is_none());
		view.request_call(&mut state, Id(25), false, &mut commands);
		assert!(view.voice_switch.is_some());
		state.gateway_connected = false;
		view.show_call_switch(&ctx, &mut state, &mut commands);
		assert!(view.voice_switch.is_none());
	}

	pub(super) fn apply_voice_join(&mut self, state: &mut State, commands: &mut Vec<Command>) {
		if let Some(channel) = self.voice_join.take() {
			self.request_call(state, channel, false, commands);
			// A double-clicked row has no disabled button to explain why nothing joined.
			if let Some(full) = state.call_full(channel) {
				self.toasts.push(crate::design::Level::Error, full);
			}
		}
	}

	pub(crate) fn request_call(
		&mut self,
		state: &mut State,
		channel: Id,
		ring: bool,
		commands: &mut Vec<Command>,
	) {
		let _ = self.request_call_audio(state, channel, ring, None, commands);
	}

	pub(crate) fn request_call_with_audio(
		&mut self,
		state: &mut State,
		channel: Id,
		ring: bool,
		muted: bool,
		deafened: bool,
		commands: &mut Vec<Command>,
	) -> Result<(), String> {
		self.request_call_audio(state, channel, ring, Some((muted, deafened)), commands)
	}

	pub(crate) fn request_call_audio(
		&mut self,
		state: &mut State,
		channel: Id,
		ring: bool,
		audio: Option<(bool, bool)>,
		commands: &mut Vec<Command>,
	) -> Result<(), String> {
		if let Some(reason) = self.call_unavailable(state, channel) {
			return Err(reason.into());
		}
		if let Some(call) = &state.voice.active {
			// A failed call has nothing left to keep, so it is ended without asking.
			let failed = call.phase == Phase::Failed;
			self.voice_switch = Some(CallSwitch {
				from: (call.channel, call.request),
				channel,
				ring,
				generation: state.generation,
				confirmed_at: None,
				audio,
				open: None,
			});
			if failed && let Some(command) = state.leave_call() {
				self.voice_switch
					.as_mut()
					.expect("pending switch")
					.confirmed_at = Some(std::time::Instant::now());
				commands.push(command);
			}
		} else {
			let (muted, deafened) = audio.unwrap_or((self.voice_muted, self.voice_deafened));
			let command = state.try_start_call(channel, ring, muted, deafened)?;
			if audio.is_some() {
				self.voice_muted = muted;
				self.voice_deafened = deafened;
			}
			commands.push(command);
		}
		Ok(())
	}

	/// A profile's Join: a non-ringing join that opens the channel once it starts. When another
	/// call must be left first, the channel opens only after that switch is confirmed, so
	/// "Stay in call" leaves the user where they were. A refused join says why and goes nowhere.
	pub(crate) fn join_from_profile(
		&mut self,
		state: &mut State,
		guild: Id,
		channel: Id,
		commands: &mut Vec<Command>,
	) -> Result<(), String> {
		self.request_call_audio(state, channel, false, None, commands)?;
		if let Some(switch) = self
			.voice_switch
			.as_mut()
			.filter(|switch| switch.channel == channel)
		{
			switch.open = Some(guild);
		} else if state
			.voice
			.active
			.as_ref()
			.is_some_and(|call| call.channel == channel)
		{
			self.open_voice_channel(state, guild, channel, commands);
		}
		Ok(())
	}

	fn open_voice_channel(
		&mut self,
		state: &mut State,
		guild: Id,
		channel: Id,
		commands: &mut Vec<Command>,
	) {
		if self.server_settings.navigate_away(state) {
			self.guild = Some(guild);
			if let Some(command) = state.select(channel) {
				commands.push(command);
			}
		}
	}

	pub(super) fn show_call_switch(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let Some(switch) = &self.voice_switch else {
			return;
		};
		if switch.generation != state.generation
			|| !self.voice_available
			|| !state.can_call(switch.channel)
		{
			self.voice_switch = None;
			return;
		}
		if let Some(started) = switch.confirmed_at {
			if state.voice.active.is_some() {
				self.voice_switch = None;
			} else if (state.voice.departed == Some(switch.from)
				|| state.voice.abandoned == Some(switch.from))
				&& self.voice_switch_ready
			{
				let switch = self.voice_switch.take().expect("pending switch");
				let (muted, deafened) = switch
					.audio
					.unwrap_or((self.voice_muted, self.voice_deafened));
				match state.try_start_call(switch.channel, switch.ring, muted, deafened) {
					Ok(command) => {
						if switch.audio.is_some() {
							self.voice_muted = muted;
							self.voice_deafened = deafened;
						}
						commands.push(command);
						if let Some(guild) = switch.open {
							self.open_voice_channel(state, guild, switch.channel, commands);
						}
					}
					// The room filled while the old call ended: say why nothing joined.
					Err(reason) => self.toasts.push(crate::design::Level::Error, reason),
				}
			} else if started.elapsed() >= std::time::Duration::from_secs(12) {
				self.voice_switch = None;
				state.status = "Call switch cancelled: previous call did not finish disconnecting. Try joining again.";
			} else {
				ctx.request_repaint_after(std::time::Duration::from_millis(100));
			}
			return;
		}
		if state
			.voice
			.active
			.as_ref()
			.map(|call| (call.channel, call.request))
			!= Some(switch.from)
		{
			self.voice_switch = None;
			return;
		}
		let name = state
			.channel(switch.channel)
			.map_or("the selected channel", |channel| channel.name.as_str());
		match crate::dialog::Confirm::new(
			"switch-call",
			"Switch calls?",
			format!("You are already in another call. Leave it and join {name}?"),
		)
		.confirm_label("Switch call")
		.cancel_label("Stay in call")
		.show(ctx)
		{
			Some(crate::dialog::Choice::Confirmed) => {
				if let Some(command) = state.leave_call() {
					self.voice_switch
						.as_mut()
						.expect("pending switch")
						.confirmed_at = Some(std::time::Instant::now());
					commands.push(command);
				}
			}
			Some(crate::dialog::Choice::Cancelled) => self.voice_switch = None,
			None => {}
		}
	}

	pub(super) fn call_button(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		channel: Id,
		commands: &mut Vec<Command>,
	) -> egui::Response {
		let unavailable = self.call_unavailable(state, channel);
		let incoming = state.voice.incoming == Some(channel);
		let guild = state
			.channels
			.iter()
			.any(|c| c.id == channel && c.kind == 2);
		let label = if guild {
			"Join Voice"
		} else if incoming {
			"Answer call"
		} else if state.voice.has_dm_call(channel) {
			"Join call"
		} else {
			"Start voice call"
		};
		let hint = unavailable.unwrap_or(if state.can_speak(channel) {
			"Join audio. Your microphone starts after the call is secured."
		} else {
			"Join to listen. Speaking is unavailable in this channel."
		});
		let label = crate::i18n::translate_if_key(label);
		let hint = crate::i18n::translate_if_key(hint);
		// Guild channels keep Discord's green Join Voice button; DM headers use an icon.
		let response = if guild {
			let colors = design::palette(ui);
			ui.add_enabled(
				unavailable.is_none(),
				egui::Button::new(design::medium(ui, &label, 15.0).color(egui::Color32::WHITE))
					.fill(colors.positive)
					.stroke(egui::Stroke::NONE)
					.corner_radius(8)
					.min_size(egui::vec2(160.0, 40.0)),
			)
		} else {
			ui.add_enabled_ui(unavailable.is_none(), |ui| {
				crate::icons::button(ui, crate::icons::Icon::Phone, 32.0, &label)
			})
			.inner
		}
		.on_hover_text(&hint)
		.on_disabled_hover_text(hint);
		if response.clicked() {
			self.request_call(state, channel, !guild && !incoming, commands);
		}
		response
	}

	pub(super) fn voice_settings(&mut self, ui: &mut egui::Ui, demo: bool, active: bool) {
		let trigger = crate::icons::button(
			ui,
			crate::icons::Icon::Headphones,
			32.0,
			&crate::i18n::translate("voice-voice-settings-output-settings"),
		);
		self.voice_settings_popup(&trigger, demo, active, false);
	}

	/// Input or output half of Discord's voice popout, matching the chevron that opened it.
	fn voice_settings_popup(
		&mut self,
		trigger: &egui::Response,
		demo: bool,
		active: bool,
		input: bool,
	) {
		let id = trigger.id.with("voice-settings-open");
		let mut open = trigger
			.ctx
			.data_mut(|data| *data.get_temp_mut_or_default::<bool>(id));

		if trigger.clicked() {
			open = !open;
		}
		// Device dropdowns use egui's popup memory; keep the parent independently open.
		let close_behavior = if egui::Popup::is_any_open(&trigger.ctx) {
			egui::PopupCloseBehavior::IgnoreClicks
		} else {
			egui::PopupCloseBehavior::CloseOnClickOutside
		};
		egui::Popup::menu(trigger)
			.open_bool(&mut open)
			.style(|_: &mut egui::Style| {})
			.width(340.0)
			.close_behavior(close_behavior)
			.frame(
				egui::Frame::popup(&trigger.ctx.style_of(trigger.ctx.theme()))
					.inner_margin(16)
					.corner_radius(12),
			)
			.show(|ui| {
				ui.set_width(308.0);
				ui.spacing_mut().item_spacing.y = 10.0;
				ui.label(design::semibold(
					ui,
					crate::i18n::translate_if_key(if input {
						"voice-voice-settings-popup-input"
					} else {
						"voice-voice-settings-popup-output"
					}),
					18.0,
				));
				egui::ScrollArea::vertical()
					.max_height((ui.ctx().content_rect().height() - 180.0).clamp(180.0, 460.0))
					.show(ui, |ui| self.voice_popup_content(ui, demo, active, input));
				ui.separator();
				if design::full_width_button(
					ui,
					"voice-voice-settings-popup-all-voice-settings",
					design::ButtonKind::Outline,
				)
				.clicked()
				{
					self.open_voice_settings();
					ui.close();
				}
			});
		trigger.ctx.data_mut(|data| data.insert_temp(id, open));
	}

	/// One half of the voice popout: the device, its level and the toggles that belong to it.
	fn voice_popup_content(&mut self, ui: &mut egui::Ui, demo: bool, active: bool, input: bool) {
		let colors = design::palette(ui);
		ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
		if !demo && !self.voice_available {
			design::notice(
				ui,
				design::Level::Info,
				&crate::i18n::translate(
					"voice-voice-popup-content-install-a-voice-enabled-build-to-use-these-controls",
				),
			);
		}
		ui.add_enabled_ui(!demo && self.voice_available, |ui| {
			// Both settings surfaces share this path. Queue discovery once, without opening streams.
			if ui.is_enabled() && self.voice_device_status.is_empty() {
				self.voice_device_status = VOICE_DEVICES_LOOKING;
				self.voice_refresh_devices = true;
				ui.ctx().request_repaint();
			}
			let label = ui.label(design::medium(
				ui,
				crate::i18n::translate_if_key(if input {
					"voice-voice-popup-content-microphone"
				} else {
					"voice-voice-popup-content-speakers"
				}),
				15.0,
			));
			if input {
				device_combo(
					ui,
					"voice-input",
					crate::icons::Icon::Microphone,
					&self.voice_inputs,
					&mut self.voice_input,
				)
				.labelled_by(label.id);
				gain_slider(
					ui,
					&mut self.voice_gain.input_percent,
					"voice-voice-popup-content-microphone-gain",
				);
			} else {
				device_combo(
					ui,
					"voice-output",
					crate::icons::Icon::Headphones,
					&self.voice_outputs,
					&mut self.voice_output,
				)
				.labelled_by(label.id);
				gain_slider(
					ui,
					&mut self.voice_gain.output_percent,
					"voice-voice-popup-content-speaker-volume",
				);
			}
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 4.0;
				if design::text_action(ui, "voice-voice-popup-content-refresh-devices").clicked() {
					self.voice_refresh_devices = true;
				}
				if self.voice_gain != crate::VoiceGain::default()
					&& design::text_action(ui, "voice-voice-popup-content-reset-levels").clicked()
				{
					self.voice_gain = crate::VoiceGain::default();
				}
			});
			if input {
				ui.separator();
				let choices = [
					(NoiseSuppression::Off, "voice-voice-processing-controls-off"),
					(NoiseSuppression::RnNoise, "voice-popup-ns-rnnoise"),
					(NoiseSuppression::DeepFilter, "voice-popup-ns-deepfilter"),
					(NoiseSuppression::Studio, "voice-popup-ns-studio"),
					(NoiseSuppression::WebRtc, "voice-popup-ns-webrtc"),
				];
				let current_ns = self.voice_processing.effective().suppression;
				ui.label(design::medium(
					ui,
					crate::i18n::translate("voice-voice-processing-controls-noise-suppression"),
					14.0,
				));
				crate::design::Select::from_id_salt("quick-popup-noise-suppression")
					.selected_text(crate::i18n::translate_if_key(
						choices
							.iter()
							.find(|(v, _)| *v == current_ns)
							.map_or("voice-voice-processing-controls-off", |(_, k)| *k),
					))
					.width(ui.available_width())
					.show_ui(ui, |ui| {
						for (value, label_key) in choices {
							if ui
								.selectable_label(
									current_ns == value,
									crate::i18n::translate(label_key),
								)
								.clicked()
							{
								self.voice_processing.edit().suppression = value;
							}
						}
					});
				let mut echo = self.voice_processing.effective().echo_cancellation;
				if design::switch(
					ui,
					"voice-voice-processing-controls-echo-cancellation",
					None,
					&mut echo,
				)
				.changed()
				{
					self.voice_processing.edit().echo_cancellation = echo;
				}
				let mut agc = self.voice_processing.effective().automatic_gain;
				if design::switch(ui, "voice-popup-auto-gain", None, &mut agc).changed() {
					self.voice_processing.edit().automatic_gain = agc;
				}
				let mut sensitivity = self.voice_processing.effective().sensitivity_db.is_some();
				if design::switch(
					ui,
					"voice-voice-processing-controls-input-threshold",
					None,
					&mut sensitivity,
				)
				.changed()
				{
					self.voice_processing.edit().sensitivity_db = sensitivity.then_some(-55);
				}
				if sensitivity {
					let mut db = self
						.voice_processing
						.effective()
						.sensitivity_db
						.unwrap_or(-55);
					if design::slider(ui, &mut db, -80..=0, " dBFS").changed() {
						self.voice_processing.edit().sensitivity_db = Some(db);
					}
				}
				design::switch(
					ui,
					"voice-voice-popup-content-push-to-talk",
					None,
					&mut self.voice_push_to_talk,
				);
			}
			ui.separator();
			design::slider_row(
				ui,
				"voice-extras-soundboard-volume",
				None,
				&mut self.voice_extras.soundboard_volume,
				0..=200,
				"%",
			);
		});
		if self.voice_microphone_unavailable {
			ui.label(
				RichText::new(crate::i18n::translate(
					"voice-voice-popup-content-microphone-unavailable-a-choose-another-input-you-are-still-connected",
				))
				.size(12.0)
				.color(colors.warning),
			);
		}
		if let Some(problem) = device_problem(self.voice_device_status) {
			ui.label(
				RichText::new(crate::i18n::translate_if_key(problem))
					.size(12.0)
					.color(colors.warning),
			);
		}
		if active
			&& !input && let Some(code) = &self.voice_privacy_code
		{
			egui::CollapsingHeader::new(crate::i18n::translate(
				"voice-voice-popup-content-voice-privacy-code",
			))
			.show(ui, |ui| {
				ui.add(
					egui::Label::new(RichText::new(code).monospace())
						.selectable(true)
						.wrap(),
				);
			});
		}
	}

	fn microphone_preview_controls(&mut self, ui: &mut egui::Ui, active: bool) {
		let colors = design::palette(ui);
		ui.label(design::medium(
			ui,
			crate::i18n::translate("voice-microphone-preview-controls-microphone-test"),
			15.0,
		));
		ui.label(
			RichText::new(crate::i18n::translate_if_key(if active {
				"voice-microphone-preview-controls-leave-the-call-to-test-your-microphone-locally"
			} else {
				"voice-microphone-preview-controls-hear-yourself-through-your-selected-speakers-use-headphones-to-avoid"
			}))
			.size(13.0)
			.color(colors.muted),
		);
		let telemetry = self.voice_preview_telemetry;
		let output_db = telemetry
			.map(|t| t.output_db)
			.or(self.voice_preview_level)
			.unwrap_or(-100.0);
		let input_db = telemetry.map(|t| t.input_db).unwrap_or(output_db);
		let reduction_db = telemetry.map_or(0.0, |t| t.reduction_db);

		ui.horizontal_wrapped(|ui| {
			ui.spacing_mut().item_spacing = egui::vec2(10.0, 6.0);
			ui.add_enabled_ui(!active, |ui| {
				if design::button(
					ui,
					&crate::i18n::translate_if_key(if self.voice_preview_requested {
						"voice-microphone-preview-controls-stop-testing"
					} else {
						"voice-microphone-preview-controls-start-testing"
					}),
					if self.voice_preview_requested {
						design::ButtonKind::Outline
					} else {
						design::ButtonKind::Primary
					},
				)
				.clicked()
				{
					self.voice_preview_requested = !self.voice_preview_requested;
					self.voice_preview_status = "";
					self.voice_preview_level = None;
					self.voice_preview_telemetry = None;
					ui.ctx().request_repaint();
				}
			});
			if self.voice_preview_requested || active {
				let pill =
					|ui: &mut egui::Ui, text: String, fill: egui::Color32, fg: egui::Color32| {
						egui::Frame::new()
							.fill(fill)
							.corner_radius(6.0)
							.inner_margin(egui::Margin::symmetric(8, 3))
							.show(ui, |ui| {
								ui.label(RichText::new(text).size(12.0).color(fg));
							});
					};
				if reduction_db >= 0.5 {
					pill(
						ui,
						format!("Noise reduced: -{reduction_db:.1} dB"),
						colors.accent.gamma_multiply(0.22),
						colors.text_strong,
					);
				} else {
					pill(
						ui,
						"Noise reduced: 0.0 dB".to_owned(),
						colors.raised,
						colors.muted,
					);
				}
				if let Some(t) = telemetry {
					let (vad_label, vad_fill, vad_fg) = if t.speech_active {
						(
							"VAD: Speech",
							colors.positive.gamma_multiply(0.22),
							colors.positive,
						)
					} else {
						("VAD: Quiet", colors.raised, colors.muted)
					};
					pill(ui, vad_label.to_owned(), vad_fill, vad_fg);
					let floor_text = if t.calibrated {
						format!("Floor: {:.0} dBFS", t.noise_floor_db)
					} else {
						"Calibrating floor…".to_owned()
					};
					ui.label(RichText::new(floor_text).size(12.0).color(colors.muted));
				}
			}
		});

		let paint_meter = |ui: &mut egui::Ui, label: &str, db: f32, accent_color: egui::Color32| {
			ui.horizontal(|ui| {
				ui.label(RichText::new(label).size(12.0).color(colors.muted));
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					ui.label(
						RichText::new(format!("{db:.0} dBFS"))
							.size(12.0)
							.color(colors.muted),
					);
				});
			});
			let (rect, _) = ui
				.allocate_exact_size(egui::vec2(ui.available_width(), 14.0), egui::Sense::hover());
			let level = ((db + 80.0) / 80.0).clamp(0.0, 1.0);
			let bars = (rect.width() / 9.0).floor().max(1.0) as usize;
			for index in 0..bars {
				let fraction = index as f32 / bars as f32;
				let color = if fraction < level {
					if fraction > 0.9 {
						colors.danger
					} else if fraction > 0.7 {
						colors.warning
					} else {
						accent_color
					}
				} else {
					colors.border
				};
				let left = rect.left() + index as f32 * rect.width() / bars as f32;
				ui.painter().rect_filled(
					egui::Rect::from_min_size(
						egui::pos2(left, rect.top()),
						egui::vec2((rect.width() / bars as f32 - 3.0).max(1.0), rect.height()),
					),
					2.0,
					color,
				);
			}
		};

		ui.add_space(4.0);
		paint_meter(ui, "Raw microphone input", input_db, colors.accent);
		ui.add_space(4.0);
		paint_meter(
			ui,
			"Processed output (loopback / transmitted)",
			output_db,
			colors.positive,
		);

		if !self.voice_preview_status.is_empty() {
			ui.label(
				RichText::new(crate::i18n::translate_if_key(self.voice_preview_status))
					.size(13.0)
					.color(colors.muted),
			);
		}
	}

	/// Options a new screen share starts with; the share dialog changes them too.
	fn stream_defaults(&mut self, ui: &mut egui::Ui) {
		let saved = &mut self.voice_extras;
		let height_label = |height: Option<u16>| match height {
			None => crate::i18n::translate("voice-extras-stream-automatic"),
			Some(0) => crate::i18n::translate("screen-body-source"),
			Some(height) => format!("{height}p"),
		};
		design::row(
			ui,
			"voice-extras-stream-resolution",
			Some("voice-extras-stream-resolution-description"),
			|ui| {
				crate::design::Select::from_id_salt("voice-stream-resolution")
					.selected_text(height_label(saved.stream_height))
					.width(ui.available_width().min(180.0))
					.show_ui(ui, |ui| {
						for height in [
							None,
							Some(480),
							Some(720),
							Some(1080),
							Some(1440),
							Some(2160),
							Some(0),
						] {
							ui.selectable_value(
								&mut saved.stream_height,
								height,
								height_label(height),
							);
						}
					});
			},
		);
		design::card_divider(ui);
		design::row(ui, "screen-body-frame-rate", None, |ui| {
			crate::design::Select::from_id_salt("voice-stream-fps")
				.selected_text(format!("{} fps", saved.stream_fps))
				.width(ui.available_width().min(180.0))
				.show_ui(ui, |ui| {
					for fps in [15, 30, 60, 90, 120] {
						ui.selectable_value(&mut saved.stream_fps, fps, format!("{fps} fps"));
					}
				});
		});
		design::card_divider(ui);
		design::switch(
			ui,
			"screen-body-show-cursor",
			Some("screen-body-include-the-pointer-in-the-shared-video"),
			&mut saved.stream_cursor,
		);
		design::card_divider(ui);
		let mut audio = saved.stream_audio.unwrap_or(cfg!(target_os = "macos"));
		if design::switch(ui, "screen-body-share-system-audio", None, &mut audio).changed() {
			saved.stream_audio = Some(audio);
		}
	}

	pub(super) fn voice_settings_content(
		&mut self,
		ui: &mut egui::Ui,
		demo: bool,
		active: bool,
		compact: bool,
	) {
		let colors = design::palette(ui);
		ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
		ui.spacing_mut().item_spacing.y = if compact { 6.0 } else { 12.0 };
		if !demo && !self.voice_available {
			design::notice(
				ui,
				design::Level::Info,
				&crate::i18n::translate(
					"voice-voice-settings-content-install-a-voice-enabled-build-to-use-these-controls",
				),
			);
		}
		ui.add_enabled_ui(!demo && self.voice_available, |ui| {
			if compact {
				self.voice_audio_controls(ui);
				egui::CollapsingHeader::new(crate::i18n::translate(
					"voice-voice-settings-content-voice-processing-input-mode",
				))
				.show(ui, |ui| self.voice_processing_controls(ui));
			} else {
				design::group(
					ui,
					&crate::i18n::translate("voice-voice-settings-content-devices-levels"),
					|ui| {
						self.voice_audio_controls(ui);
						design::card_divider(ui);
						self.microphone_preview_controls(ui, active);
					},
				);
				design::group(
					ui,
					&crate::i18n::translate("voice-voice-settings-content-voice-processing"),
					|ui| self.voice_processing_controls(ui),
				);
			}
		});
		if !compact {
			crate::keybinds::show_voice(
				ui,
				&mut self.keybinds,
				&mut self.keybind_capture,
				self.global_keybind_status,
			);
		}
		design::group(
			ui,
			&crate::i18n::translate("voice-voice-settings-content-camera"),
			|ui| self.camera_settings_content(ui, demo),
		);
		if !compact {
			design::group(ui, "Pop-out & Streams", |ui| {
				if design::switch(
					ui,
					"Open watched streams in pop-out window automatically",
					Some(
						"Automatically detach the voice stage into a separate OS window when you start watching a screen share so you can keep messages on another monitor.",
					),
					&mut self.voice_open_streams_in_popout,
				)
				.changed()
				{
					self.set_power_module_enabled(
						model::PowerModuleId::OpenStreamsInPopout,
						self.voice_open_streams_in_popout,
					);
					self.sync_power_modules_runtime(ui.ctx());
				}
			});
			design::group(
				ui,
				&crate::i18n::translate("voice-extras-stream-group"),
				|ui| self.stream_defaults(ui),
			);
			// Only Windows lets an app change the volume of others.
			if cfg!(target_os = "windows") {
				design::group(
					ui,
					&crate::i18n::translate("voice-extras-attenuation-group"),
					|ui| {
						design::slider_row(
							ui,
							"voice-extras-attenuation",
							Some("voice-extras-attenuation-description"),
							&mut self.voice_extras.voice_attenuation_percent,
							0..=100,
							"%",
						);
						design::card_divider(ui);
						design::switch(
							ui,
							"voice-extras-attenuation-self",
							None,
							&mut self.voice_extras.voice_attenuation_self,
						);
						design::card_divider(ui);
						design::switch(
							ui,
							"voice-extras-attenuation-others",
							None,
							&mut self.voice_extras.voice_attenuation_others,
						);
					},
				);
			}
			design::group(
				ui,
				&crate::i18n::translate("voice-extras-advanced-group"),
				|ui| {
					design::slider_row(
						ui,
						"voice-extras-soundboard-volume",
						Some("voice-extras-soundboard-volume-description"),
						&mut self.voice_extras.soundboard_volume,
						0..=200,
						"%",
					);
					design::card_divider(ui);
					design::slider_row(
						ui,
						"voice-extras-bitrate",
						Some("voice-extras-bitrate-description"),
						&mut self.voice_extras.voice_bitrate_kbps,
						32..=128,
						" kb/s",
					);
					design::card_divider(ui);
					design::switch(
						ui,
						"voice-extras-qos",
						Some("voice-extras-qos-description"),
						&mut self.voice_extras.voice_qos,
					);
					design::card_divider(ui);
					design::switch(
						ui,
						"voice-extras-video-hw-accel",
						Some("voice-extras-video-hw-accel-description"),
						&mut self.voice_extras.video_hw_accel,
					);
				},
			);
			design::card(ui, |ui| {
				if design::row(
					ui,
					"voice-extras-reset",
					Some("voice-extras-reset-description"),
					|ui| {
						design::button(
							ui,
							&crate::i18n::translate("voice-extras-reset-action"),
							design::ButtonKind::Outline,
						)
					},
				)
				.clicked()
				{
					self.voice_gain = crate::VoiceGain::default();
					self.voice_processing = model::voice_settings::VoiceProcessing::default();
					self.voice_push_to_talk = false;
					self.voice_open_streams_in_popout = false;
					self.voice_camera_rate = CameraFrameRate::default();
					self.voice_stage.hide_self_camera_preview = false;
					self.voice_extras = model::user_settings::VoiceExtrasPreferences::default();
					self.set_power_module_enabled(model::PowerModuleId::OpenStreamsInPopout, false);
					self.sync_power_modules_runtime(ui.ctx());
				}
			});
		}
		if active && let Some(code) = &self.voice_privacy_code {
			egui::CollapsingHeader::new(crate::i18n::translate(
				"voice-voice-settings-content-voice-privacy-code",
			))
			.show(ui, |ui| {
				ui.add(
					egui::Label::new(RichText::new(code).monospace())
						.selectable(true)
						.wrap(),
				);
				ui.label(
					RichText::new(crate::i18n::translate(
						"voice-voice-settings-content-compare-with-the-other-participants-this-code-changes-with-the",
					))
					.size(12.0)
					.color(colors.muted),
				);
			});
		}
	}

	fn camera_settings_content(&mut self, ui: &mut egui::Ui, demo: bool) {
		let colors = design::palette(ui);
		ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
		if !cfg!(any(
			target_os = "windows",
			target_os = "macos",
			target_os = "linux"
		)) {
			ui.label(crate::i18n::translate(
				"voice-camera-settings-content-camera-capture-is-unavailable-on-this-platform",
			));
			return;
		}
		if demo && self.voice_cameras.is_empty() {
			self.voice_cameras = vec![
				(
					"synthetic-integrated".into(),
					"Integrated Camera (preview)".into(),
				),
				("synthetic-usb".into(), "USB Camera (preview)".into()),
			];
		}
		if ui.is_enabled()
			&& !demo && self.voice_camera_device_status.is_empty()
			&& !self.voice_camera_devices_loading
		{
			self.voice_camera_device_status = "Looking for cameras...";
			self.voice_refresh_cameras = true;
			ui.ctx().request_repaint();
		}
		let label = ui.label(design::medium(
			ui,
			crate::i18n::translate("voice-camera-settings-content-camera-device"),
			15.0,
		));
		device_combo(
			ui,
			"voice-camera",
			crate::icons::Icon::Video,
			&self.voice_cameras,
			&mut self.voice_camera_device,
		)
		.labelled_by(label.id);
		ui.add_space(8.0);
		ui.label(design::medium(
			ui,
			crate::i18n::translate("screen-body-frame-rate"),
			15.0,
		));
		let selected = usize::from(self.voice_camera_rate == CameraFrameRate::Fps30);
		if let Some(selected) = design::segmented(ui, &["15 fps", "30 fps"], selected) {
			self.voice_camera_rate = if selected == 0 {
				CameraFrameRate::Fps15
			} else {
				CameraFrameRate::Fps30
			};
		}
		ui.horizontal(|ui| {
			ui.spacing_mut().item_spacing.x = 4.0;
			ui.add_enabled_ui(!demo && !self.voice_camera_devices_loading, |ui| {
				if design::text_action(
					ui,
					&crate::i18n::translate("voice-camera-settings-content-refresh-cameras"),
				)
				.clicked()
				{
					self.voice_refresh_cameras = true;
				}
			});
			if !self.voice_camera_device_status.is_empty() && !demo {
				ui.label(
					RichText::new(crate::i18n::translate_if_key(
						self.voice_camera_device_status,
					))
					.size(12.0)
					.color(colors.muted),
				);
			}
		});
		if !demo {
			design::hint(
				ui,
				&crate::i18n::translate(
					"voice-camera-settings-content-changing-devices-stops-your-camera-and-takes-effect-the-next",
				),
			);
		}
		if self.voice_settings_open() {
			design::card_divider(ui);
			let width = ui.available_width();
			let (rect, _) = ui.allocate_exact_size(
				egui::vec2(width, (width * 9.0 / 16.0).clamp(160.0, 300.0)),
				egui::Sense::hover(),
			);
			ui.painter().rect_filled(rect, 12, colors.base);
			let texture = self
				.camera_test_texture
				.as_ref()
				.or(self.voice_camera_preview.as_ref());
			let has_picture = texture.is_some();
			if let Some(texture) = texture {
				let size = texture.resolution_vec2();
				if size.x > 0.0 && size.y > 0.0 {
					let uv = if self.voice_extras.camera_mirror {
						egui::Rect::from_min_max(egui::pos2(1.0, 0.0), egui::pos2(0.0, 1.0))
					} else {
						egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
					};
					egui::Image::new(texture)
						.uv(uv)
						.corner_radius(12)
						.paint_at(ui, design::fit_rect(rect, size));
				}
			}
			if !has_picture || self.camera_test_requested {
				let center = if has_picture {
					egui::pos2(rect.center().x, rect.bottom() - 34.0)
				} else {
					rect.center()
				};
				let button_rect =
					egui::Rect::from_center_size(center, egui::vec2(184.0_f32.min(width), 44.0));
				ui.scope_builder(egui::UiBuilder::new().max_rect(button_rect), |ui| {
					ui.add_enabled_ui(!demo && self.camera_test_available, |ui| {
						let (icon, label) = if self.camera_test_requested {
							(crate::icons::Icon::VideoSlash, "Stop preview")
						} else {
							(crate::icons::Icon::Video, "Preview camera")
						};
						let mut response = design::primary_icon_button(ui, icon, label);
						if !self.camera_test_blocked.is_empty() {
							response = response.on_disabled_hover_text(self.camera_test_blocked);
						}
						if response.clicked() {
							self.camera_test_requested = !self.camera_test_requested;
							self.camera_test_status = "";
						}
					});
				});
			}
			if !self.camera_test_status.is_empty() {
				design::hint(ui, self.camera_test_status);
			}
		}
		ui.add_space(6.0);
		design::switch(
			ui,
			"Hide my camera preview locally",
			Some("Hides your self-view camera tile without turning off your camera for others."),
			&mut self.voice_stage.hide_self_camera_preview,
		);
		design::card_divider(ui);
		design::switch(
			ui,
			"voice-extras-camera-mirror",
			Some("voice-extras-camera-mirror-description"),
			&mut self.voice_extras.camera_mirror,
		);
	}

	fn camera_settings_popup(&mut self, trigger: &egui::Response, demo: bool) {
		let id = trigger.id.with("camera-settings-open");
		let mut open = trigger
			.ctx
			.data_mut(|data| *data.get_temp_mut_or_default::<bool>(id));
		if trigger.clicked() {
			open = !open;
		}
		let close_behavior = if egui::Popup::is_any_open(&trigger.ctx) {
			egui::PopupCloseBehavior::IgnoreClicks
		} else {
			egui::PopupCloseBehavior::CloseOnClickOutside
		};
		egui::Popup::menu(trigger)
			.open_bool(&mut open)
			.style(|_: &mut egui::Style| {})
			.width(300.0)
			.close_behavior(close_behavior)
			.show(|ui| self.camera_settings_content(ui, demo));
		trigger.ctx.data_mut(|data| data.insert_temp(id, open));
	}

	fn voice_audio_controls(&mut self, ui: &mut egui::Ui) {
		// Both settings surfaces use this path. Queue discovery once, without opening streams.
		if ui.is_enabled() && self.voice_device_status.is_empty() {
			self.voice_device_status = VOICE_DEVICES_LOOKING;
			self.voice_refresh_devices = true;
			ui.ctx().request_repaint();
		}
		let colors = design::palette(ui);
		let mut device = |ui: &mut egui::Ui, input: bool| {
			let label = ui.label(design::medium(
				ui,
				crate::i18n::translate_if_key(if input {
					"voice-voice-audio-controls-microphone"
				} else {
					"voice-voice-audio-controls-speakers"
				}),
				15.0,
			));
			if input {
				device_combo(
					ui,
					"voice-input",
					crate::icons::Icon::Microphone,
					&self.voice_inputs,
					&mut self.voice_input,
				)
				.labelled_by(label.id);
			} else {
				device_combo(
					ui,
					"voice-output",
					crate::icons::Icon::Headphones,
					&self.voice_outputs,
					&mut self.voice_output,
				)
				.labelled_by(label.id);
			}
		};
		if ui.available_width() >= 480.0 {
			ui.columns(2, |columns| {
				device(&mut columns[0], true);
				device(&mut columns[1], false);
			});
		} else {
			device(ui, true);
			device(ui, false);
		}
		gain_controls(ui, &mut self.voice_gain);
		ui.horizontal(|ui| {
			ui.spacing_mut().item_spacing.x = 4.0;
			if design::text_action(
				ui,
				&crate::i18n::translate("voice-voice-audio-controls-refresh-devices"),
			)
			.clicked()
			{
				self.voice_refresh_devices = true;
			}
			if self.voice_gain != crate::VoiceGain::default()
				&& design::text_action(
					ui,
					&crate::i18n::translate("voice-voice-audio-controls-reset-levels"),
				)
				.clicked()
			{
				self.voice_gain = crate::VoiceGain::default();
			}
			if let Some(problem) = device_problem(self.voice_device_status) {
				ui.label(
					RichText::new(crate::i18n::translate_if_key(problem))
						.size(12.0)
						.color(colors.warning),
				);
			}
		});
		if self.voice_microphone_unavailable {
			design::notice(
				ui,
				design::Level::Warning,
				&crate::i18n::translate(
					"voice-voice-audio-controls-microphone-unavailable-a-choose-another-input-you-are-still-connected",
				),
			);
		}
	}

	fn voice_processing_controls(&mut self, ui: &mut egui::Ui) {
		let colors = design::palette(ui);
		let effective = self.voice_processing.effective();

		// Dedicated AI Noise Suppression (MashKrisp / DeepFilter) control with live status badge.
		let (badge_text, badge_fill, badge_fg) = match effective.suppression {
			NoiseSuppression::Studio => (
				"ACTIVE • STUDIO AI",
				colors.accent.gamma_multiply(0.28),
				colors.text_strong,
			),
			NoiseSuppression::DeepFilter => (
				"ACTIVE • MAXIMUM AI",
				colors.accent.gamma_multiply(0.24),
				colors.text_strong,
			),
			NoiseSuppression::RnNoise => (
				"ACTIVE • BALANCED (LOW CPU)",
				colors.positive.gamma_multiply(0.22),
				colors.positive,
			),
			NoiseSuppression::WebRtc => ("ACTIVE • WEBRTC", colors.raised, colors.text),
			NoiseSuppression::Off => ("OFF", colors.raised, colors.muted),
		};
		ui.horizontal_wrapped(|ui| {
			ui.label(design::semibold(
				ui,
				"AI Noise Suppression (MashKrisp / DeepFilter)",
				15.0,
			));
			egui::Frame::new()
				.fill(badge_fill)
				.stroke(egui::Stroke::new(1.0, colors.border))
				.corner_radius(6.0)
				.inner_margin(egui::Margin::symmetric(8, 2))
				.show(ui, |ui| {
					ui.label(RichText::new(badge_text).size(11.0).color(badge_fg));
				});
		});

		let mut ai_enabled = matches!(
			effective.suppression,
			NoiseSuppression::RnNoise | NoiseSuppression::DeepFilter | NoiseSuppression::Studio
		);
		if design::switch(
			ui,
			"Enable AI Noise Suppression",
			Some("Suppresses mechanical keyboards, mouse clicks, PC fans and background voices locally in real time."),
			&mut ai_enabled,
		)
		.changed()
		{
			let target = self.voice_processing.edit();
			target.suppression = if ai_enabled {
				NoiseSuppression::DeepFilter
			} else {
				NoiseSuppression::Off
			};
		}

		let current_mode = self.voice_processing.effective().suppression;
		for (mode, label, detail) in [
			(
				NoiseSuppression::RnNoise,
				"Balanced (Low CPU)",
				"Ultra-light RNNoise + 120 Hz 4th-order HPF + 15 ms lookahead voice gate (-72 dB pauses, ~0.05 ms/frame).",
			),
			(
				NoiseSuppression::DeepFilter,
				"Maximum (AI Clarity)",
				"DeepFilterNet3 48 kHz AI + RNNoise cross-VAD + 135 Hz HPF / 10.5 kHz LPF + 15 ms lookahead gate (-78 dB pauses).",
			),
			(
				NoiseSuppression::Studio,
				"Studio (Close Keyboard)",
				"160 Hz HPF + 2 ms pre-neural de-click guard + DeepFilterNet3 + RNNoise cross-VAD + 9 kHz LPF + lookahead gate (-82 dB pauses).",
			),
		] {
			if design::radio_row(ui, current_mode == mode, label, Some(detail)).clicked() {
				self.voice_processing.edit().suppression = mode;
			}
		}

		if matches!(
			self.voice_processing.effective().suppression,
			NoiseSuppression::DeepFilter | NoiseSuppression::Studio
		) {
			ui.add_space(4.0);
			let mut atten = self.voice_processing.effective().attenuation_limit_db;
			ui.horizontal(|ui| {
				ui.label(design::medium(ui, "Attenuation limit", 14.0));
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					let value_label = if atten >= 100 {
						"Uncapped (100 dB)".to_owned()
					} else {
						format!("{atten} dB")
					};
					ui.label(RichText::new(value_label).size(13.0).color(colors.muted));
				});
			});
			if design::slider(ui, &mut atten, 12..=100, " dB").changed() {
				self.voice_processing.edit().attenuation_limit_db = atten;
			}
			design::hint(
				ui,
				"Limits maximum DeepFilterNet3 suppression (100 dB uncapped recommended for cleanest keyboard and fan removal).",
			);
		}

		design::card_divider(ui);
		design::section(
			ui,
			&crate::i18n::translate("voice-voice-processing-controls-input-profile"),
			Some(&crate::i18n::translate(
				"voice-voice-processing-controls-applies-to-calls-and-your-local-microphone-test",
			)),
		);
		for (profile, label, detail) in [
			(
				InputProfile::VoiceIsolation,
				"Voice Isolation",
				"Balanced AI suppression, echo cancellation and automatic gain for speech.",
			),
			(
				InputProfile::Studio,
				"Studio",
				"Open microphone without suppression, echo cancellation or automatic gain.",
			),
			(
				InputProfile::Custom,
				"Custom",
				"Choose your noise suppression, sensitivity and processing.",
			),
		] {
			if design::radio_row(
				ui,
				self.voice_processing.profile == profile,
				label,
				Some(detail),
			)
			.clicked()
			{
				self.voice_processing.profile = profile;
			}
		}
		if self.voice_processing.profile == InputProfile::Custom {
			design::card_divider(ui);
			let processing = &mut self.voice_processing.custom;
			let mut sensitivity = processing.sensitivity_db.is_some();
			if design::switch(
				ui,
				"voice-voice-processing-controls-input-threshold",
				Some(if sensitivity {
					"voice-voice-processing-controls-only-transmit-sound-above-this-level-lower-values-pick-up"
				} else {
					"voice-voice-processing-controls-open-microphone-mute-and-push-to-talk-still-apply"
				}),
				&mut sensitivity,
			)
			.changed()
			{
				processing.sensitivity_db = sensitivity.then_some(-55);
			}
			if let Some(db) = &mut processing.sensitivity_db {
				ui.add_space(4.0);
				design::slider(ui, db, -80..=0, " dBFS");
			}
			if let Some(level) = self.voice_preview_level {
				ui.add(
					egui::ProgressBar::new(((level + 80.0) / 80.0).clamp(0.0, 1.0))
						.text(format!("Input level: {level:.0} dBFS"))
						.fill(
							if processing
								.sensitivity_db
								.is_none_or(|threshold| level >= f32::from(threshold))
							{
								colors.positive
							} else {
								colors.warning
							},
						),
				);
			} else {
				design::hint(
					ui,
					&crate::i18n::translate(
						"voice-voice-processing-controls-start-the-microphone-test-or-join-a-call-to-see",
					),
				);
			}
			design::card_divider(ui);
			let choices = [
				(NoiseSuppression::Off, "Off"),
				(NoiseSuppression::RnNoise, "Balanced (RNNoise)"),
				(NoiseSuppression::DeepFilter, "Maximum (DeepFilter AI)"),
				(NoiseSuppression::Studio, "Studio (Close Keyboard)"),
				(NoiseSuppression::WebRtc, "WebRTC"),
			];
			design::row(
				ui,
				"voice-voice-processing-controls-noise-suppression",
				Some(
					"voice-voice-processing-controls-removes-keyboard-fan-and-room-noise-from-your-microphone",
				),
				|ui| {
					crate::design::Select::from_id_salt("voice-noise-suppression")
						.selected_text(crate::i18n::translate_if_key(
							choices
								.iter()
								.find(|(value, _)| *value == processing.suppression)
								.map_or("voice-voice-processing-controls-off", |(_, label)| *label),
						))
						.width(ui.available_width().min(180.0))
						.show_ui(ui, |ui| {
							for (value, label) in choices {
								ui.selectable_value(
									&mut processing.suppression,
									value,
									crate::i18n::translate_if_key(label),
								);
							}
						});
				},
			);
			if processing.suppression == NoiseSuppression::WebRtc {
				ui.add_space(6.0);
				let strength = ["Low", "Moderate", "High", "Very high"];
				design::row(
					ui,
					"voice-voice-processing-controls-suppression-strength",
					None,
					|ui| {
						crate::design::Select::from_id_salt("voice-suppression-strength")
							.selected_text(crate::i18n::translate_if_key(
								strength[usize::from(processing.suppression_level.min(3))],
							))
							.width(ui.available_width().min(160.0))
							.show_ui(ui, |ui| {
								for (index, label) in strength.iter().enumerate() {
									ui.selectable_value(
										&mut processing.suppression_level,
										index as u8,
										crate::i18n::translate_if_key(label),
									);
								}
							});
					},
				);
			}
			design::card_divider(ui);
			design::switch(
				ui,
				"voice-voice-processing-controls-echo-cancellation",
				Some(
					"voice-voice-processing-controls-reduce-speaker-audio-picked-up-by-your-microphone",
				),
				&mut processing.echo_cancellation,
			);
			design::card_divider(ui);
			design::switch(
				ui,
				"voice-voice-processing-controls-automatic-gain-control",
				Some("voice-voice-processing-controls-adjust-microphone-loudness-automatically"),
				&mut processing.automatic_gain,
			);
		}
		design::card_divider(ui);
		design::switch(
			ui,
			"voice-extras-auto-sensitivity",
			Some("voice-extras-auto-sensitivity-description"),
			&mut self.voice_extras.voice_auto_sensitivity,
		);
		design::card_divider(ui);
		design::switch(
			ui,
			"voice-voice-processing-controls-push-to-talk",
			Some(
				"voice-voice-processing-controls-hold-your-configured-shortcut-when-you-want-to-speak",
			),
			&mut self.voice_push_to_talk,
		)
		.on_hover_text(crate::i18n::translate(
			"voice-voice-processing-controls-mute-and-deafen-always-take-priority",
		));
		ui.add_enabled_ui(self.voice_push_to_talk, |ui| {
			ui.add_space(6.0);
			design::slider_row(
				ui,
				"voice-extras-ptt-release-delay",
				Some("voice-extras-ptt-release-delay-description"),
				&mut self.voice_extras.ptt_release_delay_ms,
				0..=2000,
				" ms",
			);
		});
	}

	/// Whether the local mute/deafen controls may emit commands for the active call.
	fn controls_enabled(&self, state: &State) -> bool {
		self.voice_available
			&& !state.demo
			&& state
				.voice
				.active
				.as_ref()
				.is_some_and(|call| call.phase != Phase::Failed)
	}

	fn queue_voice_toggle_cue(&mut self, deafen: bool, active: bool) {
		let cue = match (deafen, active) {
			(true, true) => model::notification_preferences::Sound::Deafen,
			(true, false) => model::notification_preferences::Sound::Undeafen,
			(false, true) => model::notification_preferences::Sound::Mute,
			(false, false) => model::notification_preferences::Sound::Unmute,
		};
		if self.notification_options.allows(cue) {
			self.notification_preview = Some(cue);
		}
	}

	/// Applies one mute (`deafen == false`) or deafen toggle to the newest local choice and
	/// queues its cue. Deafening implies muted; undeafening restores the earlier microphone.
	pub fn toggle_voice(&mut self, deafen: bool) -> (bool, bool) {
		let before = (self.voice_muted, self.voice_deafened);
		let after = client_core::voice::toggle_self_voice(before.0, before.1, deafen);
		(self.voice_muted, self.voice_deafened) = after;
		if after.1 != before.1 {
			self.queue_voice_toggle_cue(true, after.1);
		} else {
			self.queue_voice_toggle_cue(false, after.0);
		}
		after
	}

	/// Which glyph the mute/deafen toggle paints. `ptm_held` is a held push-to-mute
	/// on an otherwise live microphone: still slashed, but the caller paints it in
	/// the neutral tone rather than the red latched-mute tone. A toggled mute keeps
	/// red even while the key is held, and deafen never shows a microphone.
	fn mute_toggle_icon(deafen: bool, muted: bool, ptm_held: bool) -> crate::icons::Icon {
		match (deafen, muted) {
			(true, true) => crate::icons::Icon::HeadphonesSlash,
			(true, false) => crate::icons::Icon::Headphones,
			(false, _) if muted || ptm_held => crate::icons::Icon::MicrophoneSlash,
			(false, _) => crate::icons::Icon::Microphone,
		}
	}

	/// Mute or deafen toggle: red slashed glyph while active, like Discord's user area.
	/// A held push-to-mute on an otherwise live microphone shows the slashed
	/// microphone in the neutral tone instead, so a momentary hold reads
	/// differently from a latched mute.
	pub(super) fn mute_toggle(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
		deafen: bool,
		size: f32,
	) -> egui::Response {
		let colors = design::palette(ui);
		let Some(call) = state.voice.active.as_ref() else {
			let active = if deafen {
				self.voice_deafened
			} else {
				self.voice_muted || self.voice_deafened
			};
			let label = crate::i18n::translate_if_key(match (deafen, active) {
				(true, true) => "voice-mute-toggle-undeafen",
				(true, false) => "voice-mute-toggle-deafen",
				(false, true) => "voice-mute-toggle-unmute",
				(false, false) => "voice-mute-toggle-mute",
			});
			let (rect, response) =
				ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::click());
			if response.hovered() || response.has_focus() {
				ui.painter().rect_filled(rect, 6, colors.hover);
			}
			crate::icons::paint(
				ui.painter(),
				match (deafen, active) {
					(true, true) => crate::icons::Icon::HeadphonesSlash,
					(true, false) => crate::icons::Icon::Headphones,
					(false, true) => crate::icons::Icon::MicrophoneSlash,
					(false, false) => crate::icons::Icon::Microphone,
				},
				rect.shrink(size * 0.2),
				if active { colors.danger } else { colors.muted },
			);
			response.widget_info(|| {
				egui::WidgetInfo::selected(egui::Role::Button, true, active, &label)
			});
			if response.clicked() {
				self.toggle_voice(deafen);
			}
			return response.on_hover_text_with(|| {
				format!(
					"{label}; {}",
					crate::i18n::translate("voice-mute-toggle-applies-to-your-next-call")
				)
			});
		};
		let channel = call.channel;
		let can_speak = state.can_speak(channel);
		let active = if deafen {
			self.voice_deafened
		} else {
			self.voice_muted || self.voice_deafened || !can_speak
		};
		// A momentary push-to-mute stays neutral unless mute/deafen is latched.
		let ptm = !deafen && !active && self.voice_ptm_active;
		let enabled =
			(self.controls_enabled(state) || state.demo) && (deafen || can_speak || state.demo);
		let label = crate::i18n::translate_if_key(match (deafen, active) {
			(true, true) => "voice-mute-toggle-undeafen",
			(true, false) => "voice-mute-toggle-deafen",
			(false, true) => "voice-mute-toggle-unmute",
			(false, false) => "voice-mute-toggle-mute",
		});
		let response = ui
			.add_enabled_ui(enabled, |ui| {
				let (rect, response) =
					ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::click());
				if response.hovered() || response.has_focus() {
					ui.painter().rect_filled(rect, 6, colors.hover);
				}
				let icon = Self::mute_toggle_icon(deafen, active, ptm);
				let color = if !enabled {
					colors.muted.gamma_multiply(0.5)
				} else if active {
					colors.danger
				} else if ptm {
					colors.muted
				} else if response.hovered() || response.has_focus() {
					colors.text_strong
				} else {
					colors.muted
				};
				crate::icons::paint(ui.painter(), icon, rect.shrink(size * 0.2), color);
				response.widget_info(|| {
					egui::WidgetInfo::selected(egui::Role::Button, enabled, active, &label)
				});
				response
			})
			.inner
			.on_hover_text(crate::i18n::translate_if_key(
				&(if enabled {
					label.clone()
				} else if !can_speak && !deafen {
					crate::i18n::translate(
						"voice-mute-toggle-speaking-is-unavailable-in-this-channel",
					)
				} else {
					crate::i18n::translate(
						"voice-mute-toggle-controls-are-unavailable-in-this-build-or-preview",
					)
				}),
			));
		if response.clicked() {
			let (muted, deafened) = self.toggle_voice(deafen);
			if let Some(command) = state.set_call_mute(muted, deafened) {
				commands.push(command);
			}
		}
		response
	}

	/// Discord's call control bar: one media pill and the red hang-up button.
	fn call_controls(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		channel: Id,
		commands: &mut Vec<Command>,
		in_popout: bool,
	) {
		let colors = design::palette(ui);
		let Some(call) = state.voice.active.as_ref() else {
			return;
		};
		let phase = call.phase;
		let camera = call.camera;
		let can_camera = self.voice_camera_available
			&& state.can_camera(channel)
			&& matches!(phase, Phase::Connected | Phase::Waiting);
		let can_speak = state.can_speak(channel);
		let deafened = self.voice_deafened;
		let muted = self.voice_muted || deafened || !can_speak;
		let controls = self.controls_enabled(state);
		let voice_toggles = controls || state.demo;
		let active_focus = self.active_stage_focus();
		let focused = active_focus.is_some();
		let screen_focused = matches!(
			active_focus,
			Some(StageFocus::LocalScreen | StageFocus::Stream(_))
		);
		// Discord's call bar: microphone and camera with their device menus, then share and
		// more, then the red action; view actions sit at the right edge.
		let watching_any = call.watching_any();
		let show_participants_toggle = focused || call.watching.len() >= 2;
		let watched = match active_focus {
			Some(StageFocus::Stream(user)) if call.is_watching(user) => Some(user),
			_ => None,
		};
		let bar = ui.max_rect();
		// A narrow stage sheds secondary controls (view toggles, device chevrons, then
		// share/more) before anything overlaps; mute, camera and hang-up always stay.
		let show_fullscreen = screen_focused && !in_popout;
		let show_popout = !in_popout && phase != Phase::Failed;
		let show_voice_mode = !in_popout && phase != Phase::Failed;
		let show_hide_non_video = phase != Phase::Failed;
		let extras_shown = !in_popout && phase != Phase::Failed;
		let actions = if extras_shown { 4.0 * 48.0 } else { 2.0 * 48.0 };
		let essential = 2.0 * 48.0 + BAR_GAP + HANG_UP;
		let side = [
			watching_any,
			show_participants_toggle,
			show_hide_non_video,
			show_fullscreen,
			show_popout,
			show_voice_mode,
		]
		.iter()
		.filter(|shown| **shown)
		.count() as f32
			* 44.0 + if show_fullscreen { 4.0 } else { 0.0 };
		let side_shown = bar.width() - 2.0 * STAGE_MARGIN >= essential + BAR_GAP + side;
		let side = if side_shown { side } else { 0.0 };
		let room = bar.width() - 2.0 * STAGE_MARGIN - if side > 0.0 { side + BAR_GAP } else { 0.0 };
		let chevrons = room >= 2.0 * 28.0 + actions + BAR_GAP + essential;
		let media = if chevrons {
			2.0 * (48.0 + 28.0)
		} else {
			2.0 * 48.0
		};
		let actions_shown = room >= media + BAR_GAP + actions + BAR_GAP + HANG_UP;
		let width = media
			+ BAR_GAP + if actions_shown {
			actions + BAR_GAP
		} else {
			0.0
		} + HANG_UP;
		let left = (bar.center().x - width * 0.5)
			.min(bar.right() - STAGE_MARGIN - side - BAR_GAP - width)
			.max(bar.left() + STAGE_MARGIN);
		let mut camera_clicked = false;
		let mut mute_clicked = false;
		let mut deafen_clicked = false;
		let mut leave = false;
		let mut stop_watching = false;
		let mut popout_toggled = false;
		let mut voice_mode_toggled = false;
		let mut row = ui.new_child(
			egui::UiBuilder::new()
				.max_rect(egui::Rect::from_min_size(
					egui::pos2(left, bar.center().y - CONTROL_HEIGHT * 0.5),
					egui::vec2(width, CONTROL_HEIGHT),
				))
				.layout(egui::Layout::left_to_right(egui::Align::Center)),
		);
		row.spacing_mut().item_spacing.x = BAR_GAP;
		pill(&mut row, media, |ui| {
			let mic = control(
				ui,
				if muted {
					crate::icons::Icon::MicrophoneSlash
				} else {
					crate::icons::Icon::Microphone
				},
				48.0,
				voice_toggles && (can_speak || state.demo),
				if muted { colors.danger } else { STAGE_TEXT },
				if muted { "Unmute" } else { "Mute" },
				if !can_speak {
					"Speaking is unavailable in this channel."
				} else if muted {
					"Turn on microphone"
				} else {
					"Turn off microphone"
				},
			);
			mute_clicked = mic.clicked();
			if chevrons {
				let settings = control(
					ui,
					crate::icons::Icon::ChevronDown,
					28.0,
					true,
					STAGE_TEXT,
					"Voice settings",
					"Microphone and speaker settings",
				);
				self.voice_settings_popup(&settings, state.demo, true, true);
			}
			let cameras_disabled = self
				.power_modules
				.is_enabled(model::PowerModuleId::DisableCameras);
			camera_clicked = control(
				ui,
				if camera {
					crate::icons::Icon::Video
				} else {
					crate::icons::Icon::VideoSlash
				},
				48.0,
				controls && (camera || (can_camera && !cameras_disabled)),
				if camera { colors.positive } else { STAGE_TEXT },
				if camera {
					"Turn off camera"
				} else {
					"Turn on camera"
				},
				if camera {
					"Stop sharing your camera"
				} else if cameras_disabled {
					"Cameras disabled in Modules & Tweaks"
				} else if state.demo {
					"Camera is off in the offline preview"
				} else if !cfg!(any(
					target_os = "macos",
					target_os = "windows",
					target_os = "linux"
				)) {
					"Camera capture is unavailable on this platform"
				} else if !self.voice_camera_available {
					"Camera requires H264 support from the voice server"
				} else if !state.can_camera(channel) {
					"Camera is unavailable with current channel permissions"
				} else {
					"Share your selected camera with this call"
				},
			)
			.clicked();
			if chevrons {
				let camera_settings = control(
					ui,
					crate::icons::Icon::ChevronDown,
					28.0,
					true,
					STAGE_TEXT,
					"Camera settings",
					"Choose a camera",
				);
				self.camera_settings_popup(&camera_settings, state.demo);
			}
		});
		if actions_shown {
			pill(&mut row, actions, |ui| {
				self.screen_share_control(ui, state);
				if !in_popout && phase != Phase::Failed {
					self.soundboard_popover_button(ui, state, channel, commands, true);
					self.voice_effects_popover_button(ui, state, channel, commands, true);
				}
				if in_popout {
					let deafen = control(
						ui,
						if deafened {
							crate::icons::Icon::HeadphonesSlash
						} else {
							crate::icons::Icon::Headphones
						},
						48.0,
						voice_toggles,
						if deafened {
							colors.danger
						} else {
							colors.accent_text
						},
						if deafened { "Undeafen" } else { "Deafen" },
						if deafened {
							"Turn on call audio"
						} else {
							"Mute incoming call audio and microphone"
						},
					);
					if deafen.clicked() {
						deafen_clicked = true;
					}
				} else {
					let more = control(
						ui,
						crate::icons::Icon::More,
						48.0,
						true,
						STAGE_TEXT,
						"More options",
						"More call options",
					);
					egui::Popup::menu(&more)
						.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
						.show(|ui| {
							let label = crate::i18n::translate_if_key(if deafened {
								"Undeafen"
							} else {
								"Deafen"
							});
							if ui
								.add_enabled(voice_toggles, egui::Button::new(label))
								.clicked()
							{
								deafen_clicked = true;
								ui.close();
							}
							ui.separator();
							if ui
								.checkbox(
									&mut self.voice_stage.hide_non_video,
									"Hide Non-Video Participants",
								)
								.clicked()
							{
								ui.close();
							}
							if camera
								&& ui
									.checkbox(
										&mut self.voice_stage.hide_self_camera_preview,
										"Hide My Camera Preview",
									)
									.clicked()
							{
								ui.close();
							}
						});
				}
			});
		}
		// While a watched share is enlarged, the red action stops watching, as in Discord.
		let hang_up = {
			let (rect, response) =
				row.allocate_exact_size(egui::vec2(HANG_UP, CONTROL_HEIGHT), egui::Sense::click());
			let enabled = watched.is_some() || !state.demo;
			let fill = if !enabled {
				colors.danger.gamma_multiply(0.45)
			} else if response.hovered() || response.has_focus() {
				colors.danger.gamma_multiply(0.85)
			} else {
				colors.danger
			};
			row.painter().rect_filled(rect, 12, fill);
			crate::icons::paint(
				row.painter(),
				if watched.is_some() {
					crate::icons::Icon::Close
				} else {
					crate::icons::Icon::HangUp
				},
				egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(22.0)),
				colors.accent_text,
			);
			let label_key = if watched.is_some() {
				"Stop watching"
			} else if phase == Phase::Failed {
				"voice-call-controls-dismiss-call"
			} else {
				"voice-call-controls-disconnect"
			};
			response.widget_info(|| {
				egui::WidgetInfo::labeled(
					egui::Role::Button,
					enabled,
					crate::i18n::translate_if_key(label_key),
				)
			});
			response.on_hover_text_with(|| {
				if enabled {
					crate::i18n::translate_if_key(label_key)
				} else {
					crate::i18n::translate(
						"voice-call-controls-leaving-is-unavailable-in-the-offline-preview",
					)
				}
			})
		};
		if hang_up.clicked() {
			if watched.is_some() {
				stop_watching = true;
			} else {
				leave = !state.demo;
			}
		}
		let mut view = ui.new_child(
			egui::UiBuilder::new()
				.max_rect(egui::Rect::from_min_max(
					egui::pos2(bar.right() - STAGE_MARGIN - side, bar.top()),
					egui::pos2(bar.right() - STAGE_MARGIN, bar.bottom()),
				))
				.layout(egui::Layout::right_to_left(egui::Align::Center)),
		);
		view.spacing_mut().item_spacing.x = 4.0;
		if show_fullscreen && side_shown {
			let fullscreen = fullscreen_control(&mut view, STAGE_TEXT);
			if fullscreen.clicked() {
				let previous = view.input(|input| input.viewport().fullscreen.unwrap_or(false));
				self.voice_fullscreen =
					active_focus.map(|focus| (focus, view.ctx().clone(), previous, fullscreen.id));
				self.voice_fullscreen_request = Some(true);
			}
		}
		if show_popout && side_shown {
			let popout = popout_stage_control(&mut view, self.voice_popout_open);
			if popout.clicked() {
				popout_toggled = true;
			}
		}
		if show_voice_mode && side_shown {
			let active = self.voice_mode;
			if control(
				&mut view,
				crate::icons::Icon::Television,
				40.0,
				true,
				if active { colors.accent } else { STAGE_TEXT },
				if active {
					"Exit Voice Mode"
				} else {
					"Voice Mode"
				},
				if active {
					"Exit Voice Mode and restore sidebars"
				} else {
					"Collapse sidebars to maximize the voice and stream stage"
				},
			)
			.clicked()
			{
				voice_mode_toggled = true;
			}
		}
		if show_hide_non_video && side_shown {
			let hiding = self.voice_stage.hide_non_video;
			if control(
				&mut view,
				crate::icons::Icon::EyeSlash,
				40.0,
				true,
				if hiding { colors.accent } else { STAGE_TEXT },
				if hiding {
					"Show Non-Video Participants"
				} else {
					"Hide Non-Video Participants"
				},
				if hiding {
					"Show audio-only participants in the voice stage"
				} else {
					"Hide audio-only participants when camera or screen-share video is active"
				},
			)
			.clicked()
			{
				self.voice_stage.hide_non_video = !hiding;
			}
		}
		if show_participants_toggle && side_shown {
			let shown = self.voice_focus_participants;
			if control(
				&mut view,
				crate::icons::Icon::People,
				40.0,
				true,
				if shown { colors.accent } else { STAGE_TEXT },
				if shown {
					"Hide participants"
				} else {
					"Show participants"
				},
				if shown {
					"Hide the participant strip under the enlarged video"
				} else {
					"Show the other participants under the enlarged video"
				},
			)
			.clicked()
			{
				self.voice_focus_participants = !shown;
			}
		}
		if watching_any && side_shown {
			let volume = control(
				&mut view,
				crate::icons::Icon::Speaker,
				40.0,
				true,
				if self.voice_stream_volume() == 0 {
					colors.danger
				} else {
					STAGE_TEXT
				},
				"Stream volume",
				"Stream audio",
			);
			egui::Popup::menu(&volume)
				.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
				.show(|ui| self.stream_audio_controls(ui, Some(state), None));
		}
		if popout_toggled {
			if self.voice_popout_open {
				self.close_voice_popout();
			} else {
				self.open_voice_popout();
			}
			ui.ctx().request_repaint();
		}
		if voice_mode_toggled {
			self.voice_mode = !self.voice_mode;
			ui.ctx().request_repaint();
		}
		if stop_watching {
			self.watch_request = Some(watched.map_or(WatchRequest::StopAll, WatchRequest::Stop));
			self.voice_focus = None;
		}
		if camera_clicked && let Some(command) = state.set_call_camera(!camera) {
			self.voice_camera_status = "";
			commands.push(command);
		}
		// Each toggle reads the newest choice, so two in one frame never undo each other.
		for (clicked, deafen) in [(mute_clicked, false), (deafen_clicked, true)] {
			if clicked {
				let (muted, deafened) = self.toggle_voice(deafen);
				if let Some(command) = state.set_call_mute(muted, deafened) {
					commands.push(command);
				}
			}
		}
		if leave && let Some(command) = state.leave_call() {
			commands.push(command);
		}
	}

	fn screen_share_control(&mut self, ui: &mut egui::Ui, state: &State) {
		let enabled = self.screen.busy
			|| state.demo
			|| (self.screen.supported
				&& state.voice.active.as_ref().is_some_and(|call| {
					matches!(call.phase, Phase::Connected | Phase::Waiting)
						&& state.can_stream(call.channel)
				}));
		let label = if self.screen.busy {
			"Stop sharing"
		} else {
			"Share your screen"
		};
		let color = if self.screen.busy {
			egui::Color32::WHITE
		} else {
			STAGE_TEXT
		};
		// While sharing, the button sits on a filled accent plate like Discord's live state.
		let plate = ui.painter().add(egui::Shape::Noop);
		let response = control(
			ui,
			if self.screen.busy {
				crate::icons::Icon::StopScreenShare
			} else {
				crate::icons::Icon::ScreenShare
			},
			48.0,
			enabled,
			color,
			label,
			if enabled {
				self.screen
					.capture_status
					.unwrap_or(if self.screen.status.is_empty() {
						label
					} else {
						&*self.screen.status
					})
			} else {
				"Screen sharing requires a connected call and video permission on a supported desktop."
			},
		);
		if self.screen.busy {
			let accent = design::palette(ui).accent;
			let fill = if response.hovered() || response.has_focus() {
				accent.gamma_multiply(1.15)
			} else {
				accent
			};
			ui.painter().set(
				plate,
				egui::Shape::rect_filled(response.rect.shrink(4.0), 8, fill),
			);
		}
		self.screen_share_action(&response, state);
	}

	/// Opens the share dialog, or the change and stop menu while a share is running.
	fn screen_share_action(&mut self, response: &egui::Response, state: &State) {
		if !self.screen.busy {
			if response.clicked() {
				self.screen.launch(state);
			}
			return;
		}
		egui::Popup::menu(response)
			.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
			.show(|ui| {
				let mut change = ui
					.button(crate::i18n::translate("screen-live-change-source"))
					.clicked();
				change |= ui
					.button(crate::i18n::translate("screen-live-change-quality"))
					.clicked();
				if change {
					self.screen.launch(state);
					ui.close();
				}
				ui.separator();
				if ui
					.button(crate::i18n::translate("screen-live-stop"))
					.clicked()
				{
					self.screen.stop();
					ui.close();
				}
			});
	}

	/// Soundboard popover trigger shared by the Voice control bar and Stage channel view.
	pub(super) fn soundboard_popover_button(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		channel: Id,
		commands: &mut Vec<Command>,
		compact_bar: bool,
	) {
		let can_use = state.can_use_soundboard(channel) || state.demo;
		let label = crate::i18n::translate("soundboard-button");
		let response = if compact_bar {
			control(
				ui,
				crate::icons::Icon::Soundboard,
				48.0,
				can_use,
				STAGE_TEXT,
				&label,
				&label,
			)
		} else {
			ui.add_enabled_ui(can_use, |ui| {
				design::button(ui, "soundboard-button", design::ButtonKind::Outline)
			})
			.inner
		};
		let open_id = response.id.with("soundboard-popover-open");
		let mut open = response
			.ctx
			.data_mut(|data| *data.get_temp_mut_or_default::<bool>(open_id));
		if response.clicked() && can_use {
			open = !open;
			if open {
				if state.stage_events.default_soundboard.is_none()
					&& !state.stage_events.default_soundboard_loading
					&& let Some(cmd) = state.load_default_soundboard()
				{
					commands.push(cmd);
				}
				if let Some(guild) = state.channel(channel).and_then(|c| c.guild)
					&& (state.server_extras.guild != Some(guild)
						|| state.server_extras.soundboard.items.is_none())
					&& let Some(cmd) = state.load_soundboard_sounds(guild)
				{
					commands.push(cmd);
				}
			}
		}
		let guild_id = state.channel(channel).and_then(|c| c.guild);
		let mut play_sound: Option<(Id, Option<Id>)> = None;
		egui::Popup::menu(&response)
			.open_bool(&mut open)
			.width(300.0)
			.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
			.show(|ui| {
				ui.set_width(276.0);
				let colors = design::palette(ui);
				ui.label(
					design::semibold(ui, crate::i18n::translate("soundboard-title"), 15.0)
						.color(colors.text_strong),
				);
				egui::ScrollArea::vertical()
					.max_height(260.0)
					.show(ui, |ui| {
						let server_items: Vec<_> = if state.server_extras.guild == guild_id {
							state
								.server_extras
								.soundboard
								.items
								.as_deref()
								.unwrap_or(&[])
								.to_vec()
						} else {
							Vec::new()
						};
						if !server_items.is_empty() {
							ui.label(design::eyebrow(
								ui,
								crate::i18n::translate("soundboard-server-heading"),
								colors.muted,
							));
							ui.horizontal_wrapped(|ui| {
								ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
								for s in &server_items {
									if ui
										.add_enabled(
											s.available,
											egui::Button::new(format!(
												"{}{}",
												s.emoji_name.as_deref().map_or("", |e| e),
												s.name
											)),
										)
										.clicked()
									{
										play_sound = Some((s.sound_id, s.guild_id));
									}
								}
							});
							ui.add_space(8.0);
						}
						let defaults = state.default_soundboard();
						ui.label(design::eyebrow(
							ui,
							crate::i18n::translate("soundboard-default-heading"),
							colors.muted,
						));
						if state.stage_events.default_soundboard_loading && defaults.is_empty() {
							ui.label(
								RichText::new(crate::i18n::translate("soundboard-loading"))
									.size(12.0)
									.color(colors.muted),
							);
						} else if defaults.is_empty() {
							ui.label(
								RichText::new(crate::i18n::translate("soundboard-empty"))
									.size(12.0)
									.color(colors.muted),
							);
						} else {
							ui.horizontal_wrapped(|ui| {
								ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
								for s in defaults {
									if ui
										.add_enabled(
											s.available,
											egui::Button::new(format!(
												"{}{}",
												s.emoji_name.as_deref().map_or("", |e| e),
												s.name
											)),
										)
										.clicked()
									{
										play_sound = Some((s.sound_id, None));
									}
								}
							});
						}
					});
				ui.separator();
				design::slider_row(
					ui,
					"voice-extras-soundboard-volume",
					None,
					&mut self.voice_extras.soundboard_volume,
					0..=200,
					"%",
				);
			});
		if let Some((sound_id, source_guild_id)) = play_sound
			&& let Some(cmd) = state.send_soundboard_sound(channel, sound_id, source_guild_id)
		{
			commands.push(cmd);
		}
		response
			.ctx
			.data_mut(|data| data.insert_temp(open_id, open));
	}

	/// Voice emoji effects picker shared by the Voice control bar and Stage channel view.
	pub(super) fn voice_effects_popover_button(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		channel: Id,
		commands: &mut Vec<Command>,
		compact_bar: bool,
	) {
		const QUICK_EFFECTS: [&str; 16] = [
			"🎉", "🔥", "😂", "👏", "❤", "👍", "😮", "😢", "💯", "🙌", "✨", "💀", "🥳", "🚀",
			"😎", "🎵",
		];
		let label = crate::i18n::translate("voice-effects-button");
		let response = if compact_bar {
			control(
				ui,
				crate::icons::Icon::Smile,
				48.0,
				true,
				STAGE_TEXT,
				&label,
				&label,
			)
		} else {
			design::button(ui, "voice-effects-button", design::ButtonKind::Outline)
		};
		let mut picked: Option<&'static str> = None;
		egui::Popup::menu(&response)
			.width(220.0)
			.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
			.show(|ui| {
				ui.label(design::semibold(
					ui,
					crate::i18n::translate("voice-effects-title"),
					14.0,
				));
				ui.add_space(4.0);
				ui.horizontal_wrapped(|ui| {
					ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
					for emoji in QUICK_EFFECTS {
						if ui
							.add(
								egui::Button::new(RichText::new(emoji).size(20.0))
									.min_size(egui::vec2(42.0, 38.0)),
							)
							.clicked()
						{
							picked = Some(emoji);
							ui.close();
						}
					}
				});
			});
		if let Some(emoji) = picked {
			let effect = model::stage_events::VoiceChannelEffectSend {
				emoji_id: None,
				emoji_name: Some(emoji.to_owned()),
				animation_type: Some(1),
				animation_id: Some(0),
			};
			if let Some(cmd) = state.send_voice_channel_effect(channel, effect) {
				commands.push(cmd);
			}
		}
	}

	fn badge_opacity(&self) -> f32 {
		1.0 - self.voice_chrome_hidden
	}

	/// The DM call this conversation shows as a stage, if any.
	pub(super) fn dm_call_stage(&self, state: &State) -> Option<Id> {
		state
			.voice
			.active
			.as_ref()
			.filter(|call| {
				call.guild.is_none()
					&& Some(call.channel) == state.selected
					&& !self.is_voice_popped_out(state, call.channel)
			})
			.map(|call| call.channel)
	}

	/// DM call stage above the conversation, plus the incoming-call banner. `header` carries
	/// the conversation header's flags when the stage draws that header itself.
	pub(super) fn call_bar(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
		header: Option<(bool, bool, bool)>,
	) {
		let colors = design::palette(ui);
		let selected = state.selected;
		if let Some(channel) = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.guild.is_none() && Some(call.channel) == selected)
			.map(|call| call.channel)
		{
			if self.is_voice_popped_out(state, channel) {
				self.voice_popout_banner_panel(ui, state, channel);
			} else {
				let stage = self.stage_shows_video(state, channel) || state.is_group_dm(channel);
				let available_h = ui.available_height();
				let header_height = self.header_height();
				// The stage also carries the conversation header when it draws one.
				let height = if stage {
					(available_h * 0.74).clamp(320.0, 900.0)
				} else {
					(available_h * 0.36).clamp(240.0, 320.0)
						+ if header.is_some() { header_height } else { 0.0 }
				};
				// Dragging the bottom edge resizes the call; video and voice-only keep separate sizes.
				// When expanded via the bottom-left chevron arrow, the call fills the full panel height.
				let maximum = (available_h - 160.0).max(180.0);
				let id = if self.dm_call_expanded {
					"dm-call-expanded"
				} else if stage {
					"dm-call-video"
				} else {
					"dm-call-voice"
				};
				let panel = if self.dm_call_expanded {
					egui::Panel::top(id)
						.resizable(false)
						.exact_size(available_h.max(180.0))
				} else {
					egui::Panel::top(id)
						.resizable(true)
						.default_size(height)
						.size_range(180.0..=maximum)
				};
				panel
					.show_separator_line(false)
					.frame(egui::Frame::new().fill(STAGE_FILL))
					.show(ui, |ui| {
						let rect = ui.max_rect();
						// The children below do not grow this Ui; claim the whole panel so its
						// background follows a resize and egui keeps the dragged size.
						ui.expand_to_include_rect(rect);
						let force_header =
							header.is_some() && (self.search.open || self.inbox.open);
						let reveal = chrome_reveal_with(ui, rect, "dm-call-chrome", force_header);
						let top = rect.top() + if header.is_some() { header_height } else { 0.0 };
						let notices = self.stage_notices(state, channel, true);
						let error = state.voice.active.as_ref().and_then(|c| c.error);
						let bar_top = rect.bottom() - CONTROL_HEIGHT - STAGE_MARGIN - TILE_GAP;
						let notice_rect = egui::Rect::from_min_max(
							egui::pos2(rect.left() + STAGE_MARGIN, top + STAGE_MARGIN),
							egui::pos2(rect.right() - STAGE_MARGIN, bar_top),
						);
						let mut notice_ui = ui.new_child(
							egui::UiBuilder::new()
								.max_rect(notice_rect)
								.layout(egui::Layout::top_down(egui::Align::Min)),
						);
						notice_ui.set_clip_rect(notice_rect.intersect(ui.clip_rect()));
						stage_notices(&mut notice_ui, &notices);
						call_failure(&mut notice_ui, error, STAGE_TEXT);
						// Without notices the avatars may use the whole height of a shrunken panel.
						let body_top = if notices.is_empty() && error.is_none() {
							top + TILE_GAP
						} else {
							notice_ui.cursor().top() + TILE_GAP
						};
						// An enlarged video fills the whole stage under the hover chrome, like
						// Discord; the grid keeps clear of the header and the call bar.
						let body = if self.active_stage_focus().is_some() {
							egui::Rect::from_min_max(
								rect.min,
								egui::pos2(
									rect.right(),
									if self.voice_focus_participants {
										bar_top
									} else {
										rect.bottom()
									},
								),
							)
						} else {
							egui::Rect::from_min_max(
								egui::pos2(rect.left() + STAGE_MARGIN, body_top),
								egui::pos2(rect.right() - STAGE_MARGIN, bar_top.max(body_top)),
							)
						};
						let mut body_ui = ui.new_child(
							egui::UiBuilder::new()
								.max_rect(body)
								.layout(egui::Layout::top_down(egui::Align::Min)),
						);
						body_ui.set_clip_rect(body.intersect(ui.clip_rect()));
						self.voice_chrome_hidden = 1.0 - reveal;
						self.participant_tiles(
							&mut body_ui,
							state,
							channel,
							&stage_participants(state, channel),
							true,
						);
						self.voice_chrome_hidden = 0.0;
						if self.active_stage_focus().is_some() {
							chrome_shade(ui, rect, 72.0, true, reveal);
							chrome_shade(ui, rect, 96.0, false, reveal);
						}
						if reveal > 0.0 || force_header || egui::Popup::is_any_open(ui.ctx()) {
							if let Some((selected_voice, show_members, wide_members)) = header {
								let mut header_ui = ui.new_child(
									egui::UiBuilder::new()
										.max_rect(egui::Rect::from_min_max(
											egui::pos2(rect.left() + 16.0, rect.top()),
											egui::pos2(rect.right() - 16.0, top),
										))
										.layout(egui::Layout::left_to_right(egui::Align::Center)),
								);
								// The stage stays black in every theme, so its header reads as dark.
								if !header_ui.visuals().dark_mode {
									header_ui.visuals_mut().dark_mode = true;
								}
								header_ui.set_opacity(reveal);
								self.channel_header_row(
									&mut header_ui,
									state,
									selected_voice,
									show_members,
									wide_members,
									commands,
								);
							}
							let bar = egui::Rect::from_min_max(
								egui::pos2(
									rect.left(),
									rect.bottom() - CONTROL_HEIGHT - STAGE_MARGIN,
								),
								egui::pos2(rect.right(), rect.bottom() - STAGE_MARGIN),
							);
							let mut bar_ui = ui.new_child(
								egui::UiBuilder::new()
									.max_rect(bar)
									.layout(egui::Layout::left_to_right(egui::Align::Center)),
							);
							bar_ui.set_opacity(reveal);
							self.call_controls(&mut bar_ui, state, channel, commands, false);
							// Bottom-left chevron arrow to expand the DM call stage to full panel
							// height or collapse it back to show chat below (Discord DM stage arrow).
							let expand_rect = egui::Rect::from_min_size(
								egui::pos2(bar.left() + STAGE_MARGIN, bar.center().y - 20.0),
								egui::Vec2::splat(40.0),
							);
							let mut expand_ui = ui.new_child(
								egui::UiBuilder::new()
									.max_rect(expand_rect)
									.layout(egui::Layout::left_to_right(egui::Align::Center)),
							);
							expand_ui.set_opacity(reveal);
							let (chevron_label, chevron_tip) = if self.dm_call_expanded {
								("Show chat", "Collapse call to show chat messages")
							} else {
								("Expand call", "Expand call to full window height")
							};
							let (btn_rect, btn_resp) = expand_ui
								.allocate_exact_size(egui::Vec2::splat(40.0), egui::Sense::click());
							if btn_resp.hovered() || btn_resp.has_focus() {
								expand_ui.painter().rect_filled(
									btn_rect.shrink(4.0),
									8,
									egui::Color32::from_white_alpha(28),
								);
							}
							let c = btn_rect.center();
							let stroke = egui::Stroke::new(2.0, STAGE_TEXT);
							if self.dm_call_expanded {
								// Upward chevron (^) to collapse call and reveal chat below (image 6).
								expand_ui.painter().line_segment(
									[egui::pos2(c.x - 5.5, c.y + 2.5), egui::pos2(c.x, c.y - 3.0)],
									stroke,
								);
								expand_ui.painter().line_segment(
									[egui::pos2(c.x, c.y - 3.0), egui::pos2(c.x + 5.5, c.y + 2.5)],
									stroke,
								);
							} else {
								// Downward chevron (v) to expand call to full panel height (image 5).
								crate::icons::paint(
									expand_ui.painter(),
									crate::icons::Icon::ChevronDown,
									egui::Rect::from_center_size(c, egui::Vec2::splat(20.0)),
									STAGE_TEXT,
								);
							}
							btn_resp.widget_info(|| {
								egui::WidgetInfo::labeled(egui::Role::Button, true, chevron_label)
							});
							if btn_resp
								.on_hover_text_with(|| chevron_tip.to_owned())
								.clicked()
							{
								self.dm_call_expanded = !self.dm_call_expanded;
							}
						}
					});
				self.apply_watch_request(state);
			}
		}
		let existing = selected.filter(|channel| {
			state.voice.has_dm_call(*channel)
				&& state.can_view(*channel)
				&& state
					.voice
					.active
					.as_ref()
					.is_none_or(|call| call.channel != *channel)
		});
		if let Some(channel) = state.voice.incoming.or(existing) {
			let incoming = state.voice.incoming == Some(channel);
			let conversation = state.channel(channel).cloned();
			let name = state
				.channels
				.iter()
				.find(|c| c.id == channel)
				.map_or("Direct message", |c| c.name.as_str())
				.to_owned();
			let unavailable = self.call_unavailable(state, channel);
			egui::Panel::top("dm-incoming")
				.show_separator_line(false)
				.frame(
					egui::Frame::new()
						.fill(colors.raised)
						.inner_margin(egui::Margin::symmetric(16, 10)),
				)
				.show(ui, |ui| {
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 12.0;
						match conversation.as_ref() {
							Some(group) if group.kind == 3 => {
								self.avatars.show_group(ui, group, 40.0, state.demo);
							}
							Some(dm) if dm.kind == 1 && !dm.recipients.is_empty() => {
								let user = &dm.recipients[0];
								self.avatars.show(ui, user, 40.0, state.demo);
							}
							_ => {
								design::avatar(ui, &name, 40.0);
							}
						}
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							ui.spacing_mut().item_spacing.x = 8.0;
							if incoming {
								let decline = round_action(
									ui,
									crate::icons::Icon::HangUp,
									colors.danger,
									!state.demo,
									"Decline",
								);
								if decline.clicked()
									&& let Some(command) = state.decline_call()
								{
									commands.push(command);
								}
							}
							let answer = if incoming {
								round_action(
									ui,
									crate::icons::Icon::Phone,
									colors.positive,
									unavailable.is_none(),
									"Answer",
								)
							} else {
								ui.add_enabled(
									unavailable.is_none(),
									egui::Button::new(
										design::medium(
											ui,
											crate::i18n::translate("voice-call-bar-join-call"),
											13.0,
										)
										.color(egui::Color32::WHITE),
									)
									.fill(colors.positive)
									.min_size(egui::vec2(84.0, 36.0)),
								)
							}
							.on_disabled_hover_text(unavailable.unwrap_or(""));
							if answer.clicked() {
								self.request_call(state, channel, false, commands);
							}
							ui.with_layout(
								egui::Layout::left_to_right(egui::Align::Center),
								|ui| {
									ui.vertical(|ui| {
										ui.spacing_mut().item_spacing.y = 2.0;
										ui.add(
											egui::Label::new(
												design::semibold(ui, &name, 15.0)
													.color(colors.text_strong),
											)
											.truncate(),
										);
										ui.label(
											RichText::new(crate::i18n::translate_if_key(
												if incoming {
													unavailable
														.unwrap_or("voice-call-bar-incoming-call")
												} else if !state.gateway_connected {
													"voice-call-bar-reconnect-to-refresh-call"
												} else {
													"voice-call-bar-call-in-progress"
												},
											))
											.size(13.0)
											.color(colors.muted),
										);
									});
								},
							);
						});
					});
				});
		}
	}

	/// Discord's live strip above "Voice Connected" while this device's own share is
	/// capturing: source, chosen quality and a stop control. Returns whether it drew.
	pub(super) fn voice_stream_section(&mut self, ui: &mut egui::Ui, state: &State) -> bool {
		let Some(call) = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.phase != Phase::Failed)
		else {
			return false;
		};
		if !self.screen.sharing
			|| !self.screen.busy
			|| self.screen.context != Some((state.generation, call.channel, call.request))
		{
			return false;
		}
		let Some(share) = self.screen.started.as_ref() else {
			return false;
		};
		let colors = design::palette(ui);
		let title = share.title.as_deref().unwrap_or("Your screen");
		let quality = format!("{}p {}FPS", share.height, share.fps);
		let whos_watching = self
			.power_modules
			.is_enabled(model::PowerModuleId::WhosWatching);
		let channel_id = call.channel;
		let viewers = self.screen.viewers;
		let viewer_ids = self.screen.viewer_ids.as_slice();
		let mut stop = false;
		egui::Frame::new()
			.inner_margin(egui::Margin::same(8))
			.show(ui, |ui| {
				ui.set_width(ui.available_width());
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 10.0;
					let (tile, _) =
						ui.allocate_exact_size(egui::Vec2::splat(40.0), egui::Sense::hover());
					ui.painter().rect_filled(tile, 8, colors.base);
					crate::icons::paint(
						ui.painter(),
						crate::icons::Icon::ScreenShare,
						tile.shrink(10.0),
						colors.text_strong,
					);
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						stop = crate::icons::button(
							ui,
							crate::icons::Icon::StopScreenShare,
							32.0,
							"Stop streaming",
						)
						.clicked();
						ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
							ui.vertical(|ui| {
								ui.spacing_mut().item_spacing.y = 2.0;
								ui.add(
									egui::Label::new(
										design::semibold(ui, title, 15.0).color(colors.text_strong),
									)
									.truncate()
									.selectable(false),
								);
								ui.horizontal(|ui| {
									ui.spacing_mut().item_spacing.x = 6.0;
									ui.add(
										egui::Label::new(
											RichText::new(quality).size(12.0).color(colors.accent),
										)
										.truncate()
										.selectable(false),
									);
									if whos_watching {
										whos_watching_pill(
											ui, state, channel_id, viewers, viewer_ids,
										);
									}
								});
							});
						});
					});
				});
			});
		if stop {
			self.screen.stop();
		}
		true
	}

	/// Call details drawn inside the account card while connected: Discord's "Voice
	/// Connected" header, then a row of quick actions above the identity row.
	pub(super) fn voice_card_section(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let Some(call) = state.voice.active.as_ref() else {
			return;
		};
		let colors = design::palette(ui);
		let phase = call.phase;
		let channel_id = call.channel;
		let guild_id = call.guild;
		let camera = call.camera;
		let watching_stream = call.watching_any();
		let connected = matches!(phase, Phase::Connected | Phase::Waiting);
		let error = call.error;
		let reconnecting = call.reconnecting;
		let reconnecting_title =
			reconnecting.map(|_| crate::i18n::translate("voice-voice-card-section-reconnecting"));
		let channel = state.channel(call.channel).map_or(
			if call.guild.is_some() {
				"Private channel"
			} else {
				"Direct message"
			},
			|c| c.name.as_str(),
		);
		let guild = call
			.guild
			.and_then(|id| state.guild(id))
			.map(|g| g.name.as_str());
		let detail: std::borrow::Cow<'_, str> = match guild {
			Some(guild) => std::borrow::Cow::Owned(format!("{channel} / {guild}")),
			None => std::borrow::Cow::Borrowed(channel),
		};
		let title = if state.demo && phase != Phase::Failed {
			"Voice preview"
		} else if phase == Phase::Failed {
			"Call failed"
		} else if connected {
			"Voice Connected"
		} else if let Some(title) = &reconnecting_title {
			title.as_str()
		} else {
			"Connecting…"
		};
		let color = if phase == Phase::Failed {
			colors.danger
		} else if connected || state.demo {
			colors.positive
		} else {
			colors.warning
		};
		let voice_log_enabled = self
			.power_modules
			.is_enabled(model::PowerModuleId::VoiceChannelLog);
		let whos_watching_bar = self.screen.sharing
			&& self
				.power_modules
				.is_enabled(model::PowerModuleId::WhosWatching);
		let bar_viewers = self.screen.viewers;
		let rtc_video_active =
			camera || watching_stream || self.screen.sharing || !self.voice_remote_video.is_empty();
		let mut leave_clicked = false;
		let mut switch_to_channel = false;
		let mut camera_clicked = false;
		egui::Frame::new()
			.inner_margin(egui::Margin {
				left: 8,
				right: 8,
				top: 8,
				bottom: 8,
			})
			.show(ui, |ui| {
				ui.set_width(ui.available_width());
				ui.spacing_mut().item_spacing.y = 8.0;
				if self.voice_microphone_unavailable {
					ui.label(
						RichText::new(crate::i18n::translate(
							"voice-voice-card-section-microphone-unavailable-a-still-connected-choose-another-input-in-audio",
						))
						.size(12.0)
						.color(colors.warning),
					);
				}
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 10.0;
					// Square status tile like Discord's, tinted with the connection colour.
					let sense = if connected { egui::Sense::click() } else { egui::Sense::hover() };
					let (tile, connection) = ui.allocate_exact_size(egui::Vec2::splat(40.0), sense);
					let highlighted = connected && (connection.hovered() || connection.has_focus());
					ui.painter().rect_filled(tile, 8, if highlighted { colors.hover } else { colors.base });
					crate::icons::paint(
						ui.painter(),
						crate::icons::Icon::InCall,
						tile.shrink(10.0),
						color,
					);
					if connected {
						connection.widget_info(|| egui::WidgetInfo::labeled(
							egui::Role::Button,
							true,
							crate::i18n::translate("voice-connection-title"),
						));
						let rtc_info = crate::voice_latency::RtcConnectionInfo {
							endpoint: self
								.voice_rtc_endpoint
								.as_deref()
								.or(state.demo.then_some("synthetic.discord.media")),
							audio_codec: crate::voice_latency::DEFAULT_AUDIO_CODEC,
							video_codec: rtc_video_active.then_some("H264"),
							transport_cipher: crate::voice_latency::DEFAULT_TRANSPORT_CIPHER,
							dave_privacy_code: self.voice_privacy_code.as_deref(),
							packet_loss_tenths: None,
						};
						self.voice_latency.popup(
							connection.on_hover_cursor(egui::CursorIcon::PointingHand),
							&rtc_info,
						);
					}
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.spacing_mut().item_spacing.x = 2.0;
						let leave = ui
							.add_enabled_ui(!state.demo, |ui| {
								crate::icons::button(
									ui,
									crate::icons::Icon::HangUp,
									32.0,
									&crate::i18n::translate_if_key(if phase == Phase::Failed {
										"voice-voice-card-section-dismiss-call"
									} else {
										"voice-voice-card-section-disconnect"
									}),
								)
							})
							.inner;
						if leave.clicked() {
							leave_clicked = true;
						}
						if phase != Phase::Failed {
							let popped = self.voice_popout_open;
							let popout = pip_icon_button(
								ui,
								crate::icons::Icon::External,
								32.0,
								true,
								popped,
								if popped {
									colors.accent
								} else {
									colors.text_strong
								},
								colors.hover,
								if popped {
									"Re-attach voice window"
								} else {
									"Pop out voice window"
								},
								if popped {
									"Bring voice & stream back to the main window"
								} else {
									"Detach voice & stream into a separate multi-screen window"
								},
							);
							if popout.clicked() {
								if popped {
									self.close_voice_popout();
								} else {
									self.open_voice_popout();
								}
								ui.ctx().request_repaint();
							}
							let voice_mode = self.voice_mode;
							let voice_mode_btn = pip_icon_button(
								ui,
								crate::icons::Icon::Television,
								32.0,
								true,
								voice_mode,
								if voice_mode {
									colors.accent
								} else {
									colors.text_strong
								},
								colors.hover,
								if voice_mode {
									"Exit Voice Mode"
								} else {
									"Voice Mode"
								},
								if voice_mode {
									"Restore sidebars and exit Voice Mode"
								} else {
									"Collapse sidebars to maximize the voice and stream stage"
								},
							);
							if voice_mode_btn.clicked() {
								self.voice_mode = !voice_mode;
								ui.ctx().request_repaint();
							}
							if voice_log_enabled {
								let log_open = self.voice_channel_log.open;
								let log_btn = pip_icon_button(
									ui,
									crate::icons::Icon::FileText,
									28.0,
									true,
									log_open,
									if log_open {
										colors.accent
									} else {
										colors.text_strong
									},
									colors.hover,
									"Voice Log",
									"Open bounded Voice Channel Log (joins, leaves, mute & deafen events)",
								);
								if log_btn.clicked() {
									self.voice_channel_log.open = !log_open;
									ui.ctx().request_repaint();
								}
							}
						}
						ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
							ui.vertical(|ui| {
								ui.spacing_mut().item_spacing.y = 0.0;
								ui.add(
									egui::Label::new(
										design::semibold(ui, title, 15.0).color(color),
									)
									.truncate()
									.selectable(false),
								);
								let response = ui.add(
									egui::Label::new(
										RichText::new(detail.as_ref())
											.size(12.0)
											.color(colors.muted),
									)
									.truncate()
									.selectable(false)
									.sense(egui::Sense::click()),
								);

								if response.clicked() {
									switch_to_channel = true;
								}

								response
									.on_hover_cursor(egui::CursorIcon::PointingHand)
									.on_hover_text_with(|| "Switch to this voice channel".to_owned());
							});
						});
					});
				});
				if whos_watching_bar {
					ui.horizontal(|ui| {
						whos_watching_pill(
							ui,
							state,
							channel_id,
							bar_viewers,
							&self.screen.viewer_ids,
						);
					});
				}
				call_failure(ui, error, colors.text_strong);
				if let Some((attempt, reason)) = reconnecting {
					ui.add(
						egui::Label::new(
							RichText::new(reconnect_detail(reason, attempt))
								.size(12.0)
								.color(colors.muted),
						)
						.wrap()
						.selectable(true),
					);
				}
				let controls = self.controls_enabled(state);
				let cameras_disabled = self
					.power_modules
					.is_enabled(model::PowerModuleId::DisableCameras);
				let can_camera = !cameras_disabled
					&& self.voice_camera_available
					&& state.can_camera(channel_id)
					&& matches!(phase, Phase::Connected | Phase::Waiting);
				let can_share = self.screen.busy
					|| state.demo || (self.screen.supported
					&& matches!(phase, Phase::Connected | Phase::Waiting)
					&& state.can_stream(channel_id));
				let processing = !state.demo && self.voice_available;
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 8.0;
					let width = ((ui.available_width() - 3.0 * 8.0 - 24.0) / 3.0).max(24.0);
					camera_clicked = card_action(
						ui,
						width,
						if camera {
							crate::icons::Icon::Video
						} else {
							crate::icons::Icon::VideoSlash
						},
						controls && (camera || can_camera),
						camera,
						if camera {
							"Turn off camera"
						} else {
							"Turn on camera"
						},
						if camera {
							"Stop sharing your camera"
						} else if cameras_disabled {
							"Cameras disabled in Modules & Tweaks"
						} else if state.demo {
							"Camera is off in the offline preview"
						} else if !self.voice_camera_available {
							"Camera requires H264 support from the voice server"
						} else if !state.can_camera(channel_id) {
							"Camera is unavailable with current channel permissions"
						} else {
							"Share your selected camera with this call"
						},
					)
					.clicked();
					let camera_settings = crate::icons::button(
						ui,
						crate::icons::Icon::ChevronDown,
						24.0,
						&crate::i18n::translate("voice-voice-card-section-camera-settings"),
					);
					self.camera_settings_popup(&camera_settings, state.demo);
					let share = card_action(
						ui,
						width,
						if self.screen.busy {
							crate::icons::Icon::StopScreenShare
						} else {
							crate::icons::Icon::ScreenShare
						},
						can_share,
						self.screen.busy,
						if self.screen.busy {
							"screen-live-options"
						} else {
							"Share your screen"
						},
						if can_share {
							if let Some(status) = self.screen.capture_status {
								status
							} else if self.screen.busy {
								"screen-live-options"
							} else {
								"Share a screen or window"
							}
						} else {
							"Screen sharing requires a connected call and video permission on a supported desktop."
						},
					);
					self.screen_share_action(&share, state);
					if card_action(
						ui,
						width,
						crate::icons::Icon::Soundboard,
						processing,
						self.voice_processing.effective().suppression != NoiseSuppression::Off,
						if self.voice_processing.effective().suppression != NoiseSuppression::Off {
							"Turn off noise suppression"
						} else {
							"Turn on noise suppression"
						},
						if processing {
							"Noise suppression reduces keyboard noise, breathing and fans locally."
						} else {
							"Noise suppression is unavailable in this build or preview."
						},
					)
					.clicked()
					{
						let enabled =
							self.voice_processing.effective().suppression != NoiseSuppression::Off;
						self.voice_processing.edit().suppression = if enabled {
							NoiseSuppression::Off
						} else {
							NoiseSuppression::default()
						};
					}
				});
			});
		drop(detail);
		if leave_clicked && let Some(command) = state.leave_call() {
			commands.push(command);
		}
		if switch_to_channel {
			self.guild = guild_id;
			if state.selected != Some(channel_id)
				&& let Some(command) = state.select(channel_id)
			{
				commands.push(command);
			}
			self.navigation_channel = Some(channel_id);
		}
		if camera_clicked && let Some(command) = state.set_call_camera(!camera) {
			self.voice_camera_status = "";
			commands.push(command);
		}
	}

	/// Mic or headphones toggle followed by Discord's small chevron opening voice settings.
	pub(super) fn mute_toggle_with_settings(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
		deafen: bool,
	) {
		let chevron = crate::icons::button(
			ui,
			crate::icons::Icon::ChevronDown,
			20.0,
			&crate::i18n::translate_if_key(if deafen {
				"voice-mute-toggle-with-settings-output-settings"
			} else {
				"voice-mute-toggle-with-settings-input-settings"
			}),
		);
		self.voice_settings_popup(&chevron, state.demo, state.voice.active.is_some(), !deafen);
		self.mute_toggle(ui, state, commands, deafen, 32.0);
	}

	/// Allocation-free check verifying whether the active channel's participants and
	/// mute/deafen flags still match `self.voice_channel_log.snapshot`.
	fn voice_channel_log_unchanged(&self, state: &State, channel: Id) -> bool {
		let call = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.channel == channel && call.phase != Phase::Failed);
		let own_id = state.user.as_ref().map(|u| u.id);
		let mut seen_own = false;
		let mut count = 0usize;
		let mut check = |user: Id, muted: bool, deafened: bool| -> bool {
			if inactive_recipient(state, channel, user) {
				return true;
			}
			if Some(user) == own_id {
				if seen_own {
					return true;
				}
				seen_own = true;
			}
			count += 1;
			self.voice_channel_log
				.snapshot
				.get(&user)
				.is_some_and(|prev| prev.muted == muted && prev.deafened == deafened)
		};
		let resolve_flags = |participant: Participant| -> (bool, bool) {
			let mut p = participant;
			if let Some(call) = call
				&& Some(p.user) == own_id
			{
				p.deafened = call.deafened;
				p.muted = call.self_muted();
				p.server_muted |= call.server_muted;
				p.server_deafened |= call.server_deafened;
			}
			(p.muted || p.server_muted, p.deafened || p.server_deafened)
		};
		if let Some(call) = call.filter(|call| call.guild.is_none()) {
			for participant in &call.participants {
				let (muted, deafened) = resolve_flags(*participant);
				if !check(participant.user, muted, deafened) {
					return false;
				}
			}
		} else {
			for entry in state
				.voice
				.roster
				.iter()
				.filter(|entry| entry.channel == channel)
			{
				let (muted, deafened) = resolve_flags(entry.participant);
				if !check(entry.participant.user, muted, deafened) {
					return false;
				}
			}
		}
		if !seen_own
			&& let Some(call) = call
			&& let Some(own) = own_id
			&& !inactive_recipient(state, channel, own)
		{
			let muted = call.self_muted() || call.server_muted;
			let deafened = call.deafened || call.server_deafened;
			count += 1;
			if !self
				.voice_channel_log
				.snapshot
				.get(&own)
				.is_some_and(|prev| prev.muted == muted && prev.deafened == deafened)
			{
				return false;
			}
		}
		count == self.voice_channel_log.snapshot.len()
	}

	/// Observes voice state transitions in the active call/channel and appends bounded events
	/// into `self.voice_channel_log` (capped at [`MAX_VOICE_LOG_ENTRIES`]).
	pub(crate) fn record_voice_channel_log(&mut self, state: &State) {
		if !self
			.power_modules
			.is_enabled(model::PowerModuleId::VoiceChannelLog)
		{
			self.voice_channel_log.open = false;
			self.voice_channel_log.reset_tracking();
			return;
		}
		let active_channel = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.phase != Phase::Failed)
			.map(|call| call.channel);
		let Some(channel) = active_channel else {
			if let Some(prev_channel) = self.voice_channel_log.tracked_channel.take() {
				let channel_name = state
					.channel(prev_channel)
					.map_or_else(|| "Voice channel".to_owned(), |c| c.name.clone());
				let own_name = state
					.user
					.as_ref()
					.map_or_else(|| "You".to_owned(), |u| u.name.clone());
				self.voice_channel_log.push_entry(VoiceLogEntry {
					timestamp: current_voice_log_timestamp(),
					user_name: own_name,
					channel_name,
					kind: VoiceLogKind::Left,
				});
				self.voice_channel_log.snapshot.clear();
			}
			return;
		};
		if self.voice_channel_log.tracked_channel == Some(channel)
			&& self.voice_channel_log_unchanged(state, channel)
		{
			return;
		}
		let channel_name = state
			.channel(channel)
			.map_or_else(|| "Voice channel".to_owned(), |c| c.name.clone());
		let mut current = std::collections::BTreeMap::new();
		for entry in stage_participants(state, channel) {
			if inactive_recipient(state, channel, entry.participant.user) {
				continue;
			}
			let (_, name) = resolve_member(state, entry.as_ref());
			let shown = shown_participant(state, entry.as_ref());
			current.insert(
				entry.participant.user,
				VoiceParticipantSnapshot {
					name: name.to_owned(),
					muted: shown.muted || shown.server_muted,
					deafened: shown.deafened || shown.server_deafened,
				},
			);
		}
		let timestamp = current_voice_log_timestamp();
		if self.voice_channel_log.tracked_channel != Some(channel) {
			let switched = self.voice_channel_log.tracked_channel.is_some();
			self.voice_channel_log.tracked_channel = Some(channel);
			self.voice_channel_log.snapshot = current;
			let own_name = state
				.user
				.as_ref()
				.map_or_else(|| "You".to_owned(), |u| u.name.clone());
			self.voice_channel_log.push_entry(VoiceLogEntry {
				timestamp,
				user_name: own_name,
				channel_name,
				kind: if switched {
					VoiceLogKind::Switched
				} else {
					VoiceLogKind::Joined
				},
			});
			return;
		}
		let previous = std::mem::replace(&mut self.voice_channel_log.snapshot, current);
		let mut events = Vec::new();
		for (user_id, next) in &self.voice_channel_log.snapshot {
			match previous.get(user_id) {
				None => {
					events.push(VoiceLogEntry {
						timestamp: timestamp.clone(),
						user_name: next.name.clone(),
						channel_name: channel_name.clone(),
						kind: VoiceLogKind::Joined,
					});
				}
				Some(prev) => {
					if prev.muted != next.muted {
						events.push(VoiceLogEntry {
							timestamp: timestamp.clone(),
							user_name: next.name.clone(),
							channel_name: channel_name.clone(),
							kind: if next.muted {
								VoiceLogKind::Muted
							} else {
								VoiceLogKind::Unmuted
							},
						});
					}
					if prev.deafened != next.deafened {
						events.push(VoiceLogEntry {
							timestamp: timestamp.clone(),
							user_name: next.name.clone(),
							channel_name: channel_name.clone(),
							kind: if next.deafened {
								VoiceLogKind::Deafened
							} else {
								VoiceLogKind::Undeafened
							},
						});
					}
				}
			}
		}
		for (user_id, prev) in &previous {
			if !self.voice_channel_log.snapshot.contains_key(user_id) {
				let moved_to = state
					.voice
					.roster
					.iter()
					.find(|e| e.participant.user == *user_id && e.channel != channel)
					.and_then(|e| state.channel(e.channel))
					.map(|c| c.name.clone());
				let (kind, target_channel) = match moved_to {
					Some(dest) => (VoiceLogKind::Switched, dest),
					None => (VoiceLogKind::Left, channel_name.clone()),
				};
				events.push(VoiceLogEntry {
					timestamp: timestamp.clone(),
					user_name: prev.name.clone(),
					channel_name: target_channel,
					kind,
				});
			}
		}
		for event in events {
			self.voice_channel_log.push_entry(event);
		}
	}

	/// Renders the compact `dialog::Dialog` listing timestamped voice join/leave/mute events.
	pub(crate) fn show_voice_channel_log_dialog(&mut self, ctx: &egui::Context) {
		if !self.voice_channel_log.open
			|| !self
				.power_modules
				.is_enabled(model::PowerModuleId::VoiceChannelLog)
		{
			self.voice_channel_log.open = false;
			return;
		}
		let count = self.voice_channel_log.entries.len();
		let subtitle = format!(
			"{count} / {MAX_VOICE_LOG_ENTRIES} voice {} · session memory",
			if count == 1 { "event" } else { "events" }
		);
		let mut clear_clicked = false;
		let mut close_clicked = false;
		let response = crate::dialog::Dialog::new("voice-channel-log-modal", "Voice Channel Log")
			.icon(crate::icons::Icon::FileText)
			.subtitle(subtitle)
			.width(520.0)
			.show(ctx, |d| {
				d.content(|ui| {
					let colors = design::palette(ui);
					if self.voice_channel_log.entries.is_empty() {
						design::empty_state(
							ui,
							crate::icons::Icon::Speaker,
							"No voice events yet",
							"Joins, leaves, channel switches, mutes and deafens appear here.",
						);
						return;
					}
					egui::ScrollArea::vertical()
						.max_height(340.0)
						.auto_shrink([false, false])
						.show(ui, |ui| {
							ui.spacing_mut().item_spacing.y = 4.0;
							for entry in self.voice_channel_log.entries.iter().rev() {
								let badge_color = match entry.kind {
									VoiceLogKind::Joined => colors.positive,
									VoiceLogKind::Left => colors.danger,
									VoiceLogKind::Switched => colors.accent,
									VoiceLogKind::Muted | VoiceLogKind::Deafened => colors.warning,
									VoiceLogKind::Unmuted | VoiceLogKind::Undeafened => {
										colors.muted
									}
								};
								egui::Frame::new()
									.fill(colors.raised)
									.stroke(egui::Stroke::new(1.0, colors.border))
									.corner_radius(6)
									.inner_margin(egui::Margin::symmetric(10, 6))
									.show(ui, |ui| {
										ui.set_width(ui.available_width());
										ui.horizontal(|ui| {
											ui.spacing_mut().item_spacing.x = 8.0;
											ui.label(
												RichText::new(&entry.timestamp)
													.monospace()
													.size(11.5)
													.color(colors.muted),
											);
											ui.label(
												design::semibold(ui, entry.kind.label(), 11.5)
													.color(badge_color),
											);
											ui.add(
												egui::Label::new(
													design::semibold(ui, &entry.user_name, 12.5)
														.color(colors.text_strong),
												)
												.truncate(),
											);
											ui.add(
												egui::Label::new(
													RichText::new(format!(
														"· {}",
														entry.channel_name
													))
													.size(12.0)
													.color(colors.muted),
												)
												.truncate(),
											);
										});
									});
							}
						});
				});
				d.footer(|ui| {
					if design::button(ui, "Close", design::ButtonKind::Primary).clicked() {
						close_clicked = true;
					}
					if ui
						.add_enabled_ui(!self.voice_channel_log.entries.is_empty(), |ui| {
							design::button(ui, "Clear", design::ButtonKind::Outline)
						})
						.inner
						.clicked()
					{
						clear_clicked = true;
					}
				});
			});
		if clear_clicked {
			self.voice_channel_log.clear();
		}
		if close_clicked || response.close {
			self.voice_channel_log.open = false;
		}
	}
}

/// Quick action in the in-call account card: filled cell, accent glyph while the feature is on.
fn card_action(
	ui: &mut egui::Ui,
	width: f32,
	icon: crate::icons::Icon,
	enabled: bool,
	active: bool,
	label: &str,
	hint: &str,
) -> egui::Response {
	let colors = design::palette(ui);
	let (rect, response) = ui.allocate_exact_size(
		egui::vec2(width, 40.0),
		if enabled {
			egui::Sense::click()
		} else {
			egui::Sense::hover()
		},
	);
	let fill = if enabled && (response.hovered() || response.has_focus()) {
		colors.selected
	} else {
		colors.hover
	};
	ui.painter().rect_filled(rect, 8, fill);
	let color = if !enabled {
		colors.muted.gamma_multiply(0.5)
	} else if active {
		colors.accent
	} else {
		colors.text_strong
	};
	crate::icons::paint(
		ui.painter(),
		icon,
		egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(20.0)),
		color,
	);
	response.widget_info(|| {
		egui::WidgetInfo::selected(
			egui::Role::Button,
			enabled,
			active,
			crate::i18n::translate_if_key(label),
		)
	});
	response.on_hover_text_with(|| crate::i18n::translate_if_key(hint))
}

/// Discord's call stage is black in every appearance; pills and tiles sit on it in fixed greys.
const STAGE_FILL: egui::Color32 = egui::Color32::BLACK;
const TILE_FILL: egui::Color32 = egui::Color32::from_rgb(0x2b, 0x2d, 0x31);
const PILL_FILL: egui::Color32 = egui::Color32::from_rgb(0x1e, 0x1f, 0x22);
const STAGE_TEXT: egui::Color32 = egui::Color32::from_rgb(0xdb, 0xde, 0xe1);
const STAGE_MUTED: egui::Color32 = egui::Color32::from_rgb(0x9a, 0x9b, 0xa1);
const STAGE_MARGIN: f32 = 16.0;
const TILE_GAP: f32 = 8.0;
/// Frameless DM tile height and the horizontal room beside each avatar for its name.
const FRAMELESS_HEIGHT: f32 = 132.0;
const FRAMELESS_MARGIN: f32 = 20.0;
/// Below these, the enlarged view hides its participant strip instead of overlapping it.
const MIN_STRIP: f32 = 64.0;
const MIN_FOCUS: f32 = 80.0;
/// Height shared by every control, pill and the hang-up button in the call bar.
const CONTROL_HEIGHT: f32 = 48.0;
const HANG_UP: f32 = 64.0;
const BAR_GAP: f32 = 12.0;

/// Green ring like Discord's speaking indicator; the accessible label still names the state.
/// Which stage tile is enlarged; cleared automatically when it stops showing video.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageFocus {
	LocalScreen,
	Stream(Id),
	Participant(Id),
}

enum Tile<'a> {
	LocalScreen,
	Stream(Id),
	Participant(&'a RosterEntry),
}
impl Tile<'_> {
	fn focus(&self) -> StageFocus {
		match self {
			Self::LocalScreen => StageFocus::LocalScreen,
			Self::Stream(streamer) => StageFocus::Stream(*streamer),
			Self::Participant(entry) => StageFocus::Participant(entry.participant.user),
		}
	}
	/// Stable interaction identity, so a tile keeps its hover while the layout changes.
	fn key(&self) -> (u8, u64) {
		match self.focus() {
			StageFocus::LocalScreen => (0, 0),
			StageFocus::Stream(user) => (1, user.0),
			StageFocus::Participant(user) => (2, user.0),
		}
	}
}

/// Avatar diameter for a stage tile, never larger than the tile itself.
fn tile_avatar(size: egui::Vec2, frameless: bool) -> f32 {
	let avatar = if size.y < 132.0 {
		(size.y * 0.5).clamp(28.0, 48.0)
	} else if frameless {
		(size.y * 0.58).clamp(56.0, 112.0)
	} else {
		(size.y * 0.42).clamp(48.0, 128.0)
	};
	avatar.min(size.x - 8.0).min(size.y - 8.0).max(12.0)
}

/// Frameless DM avatars: Discord-tight columns (avatar plus a small name margin), wrapping
/// and shrinking so every row stays inside `area`.
fn frameless_fit(count: usize, area: egui::Vec2) -> (usize, egui::Vec2) {
	let count = count.max(1);
	let mut height = area.y.min(FRAMELESS_HEIGHT);
	loop {
		let width = tile_avatar(egui::vec2(f32::INFINITY, height), true) + FRAMELESS_MARGIN;
		let columns = (((area.x + TILE_GAP) / (width + TILE_GAP)).floor() as usize).clamp(1, count);
		let rows = count.div_ceil(columns);
		let needed = height * rows as f32 + TILE_GAP * (rows as f32 - 1.0);
		if needed <= area.y || height <= 24.0 {
			let fitted = ((area.y - TILE_GAP * (rows as f32 - 1.0)) / rows as f32).min(height);
			return (columns, egui::vec2(width.min(area.x), fitted));
		}
		height = (height - 8.0).max(24.0);
	}
}

/// Column count and tile size that make the tiles largest inside `area`, at 16:9.
fn best_fit(count: usize, area: egui::Vec2, cap: f32) -> (usize, egui::Vec2) {
	let mut best = (1, egui::Vec2::ZERO);
	for columns in 1..=count.max(1) {
		let rows = count.div_ceil(columns);
		let width = (area.x - TILE_GAP * (columns - 1) as f32) / columns as f32;
		let height = (area.y - TILE_GAP * (rows - 1) as f32) / rows as f32;
		if width <= 0.0 || height <= 0.0 {
			continue;
		}
		let width = width.min(height * 16.0 / 9.0).min(cap);
		// Prefer side-by-side tiles when the size cap makes multiple layouts tie.
		if width >= best.1.x {
			best = (columns, egui::vec2(width, width * 9.0 / 16.0));
		}
	}
	if best.1.x <= 0.0 {
		best = (count.max(1), egui::Vec2::ZERO);
	}
	best
}

/// Paints a video/stream texture inside `rect` according to [`VideoScaleMode`], `pan`, and `mirror`.
fn paint_scaled_video(
	ui: &mut egui::Ui,
	rect: egui::Rect,
	id: egui::TextureId,
	image: egui::Vec2,
	mode: VideoScaleMode,
	pan: egui::Vec2,
	mirror: bool,
) -> egui::Rect {
	if image.x <= 0.0 || image.y <= 0.0 {
		return rect;
	}
	let (dest, uv) = mode.uv_and_rect(rect, image, pan, mirror);
	ui.put(
		dest,
		egui::Image::from_texture((id, dest.size()))
			.uv(uv)
			.corner_radius(8),
	);
	dest
}

fn paint_live_pill(
	ui: &egui::Ui,
	rect: egui::Rect,
	compact: bool,
	fill: egui::Color32,
) -> egui::Rect {
	let (pill, font, margin) = if compact {
		(egui::vec2(30.0, 15.0), 9.0, 5.0)
	} else {
		(egui::vec2(40.0, 20.0), 11.0, 8.0)
	};
	let live = egui::Rect::from_min_size(rect.left_top() + egui::Vec2::splat(margin), pill);
	ui.painter().rect_filled(live, 4, fill);
	ui.painter().text(
		live.center(),
		egui::Align2::CENTER_CENTER,
		"LIVE",
		egui::FontId::new(font, design::medium_family(ui.ctx())),
		egui::Color32::WHITE,
	);
	live
}

/// Fill the tile edge to edge, cropping the overflow (Discord's camera framing).
fn cover_image(
	ui: &mut egui::Ui,
	rect: egui::Rect,
	id: egui::TextureId,
	image: egui::Vec2,
	mirror: bool,
) {
	let _ = paint_scaled_video(
		ui,
		rect,
		id,
		image,
		VideoScaleMode::Cover,
		egui::Vec2::ZERO,
		mirror,
	);
}

/// Bottom-left translucent name plate, optionally with the mute glyph.
/// Bottom-left translucent name plate with an explicit foreground color, cached across frames.
#[allow(clippy::too_many_arguments)]
fn name_badge_cached(
	cache: &mut VoiceLabelCache,
	ui: &mut egui::Ui,
	rect: egui::Rect,
	name: &str,
	suffix: &str,
	color: egui::Color32,
	icon: Option<crate::icons::Icon>,
	opacity: f32,
) {
	if opacity <= 0.0 {
		return;
	}
	use std::hash::{DefaultHasher, Hash, Hasher};
	let icon_width = if icon.is_some() { 20.0 } else { 0.0 };
	let max_width = (rect.width() * 0.6 - icon_width).max(20.0);
	let mut hasher = DefaultHasher::new();
	0u8.hash(&mut hasher);
	name.hash(&mut hasher);
	suffix.hash(&mut hasher);
	color.hash(&mut hasher);
	max_width.to_bits().hash(&mut hasher);
	crate::fonts::revision(ui.ctx()).hash(&mut hasher);
	ui.ctx().pixels_per_point().to_bits().hash(&mut hasher);
	let key = hasher.finish();
	let galley = cache.get_or_insert(key, || {
		let font = egui::FontId::new(13.0, design::medium_family(ui.ctx()));
		let text = if suffix.is_empty() {
			name.to_owned()
		} else {
			let mut text = String::with_capacity(name.len() + suffix.len());
			text.push_str(name);
			text.push_str(suffix);
			text
		};
		// One line, truncated with an ellipsis; the tile hover text carries the full name.
		let mut job = egui::text::LayoutJob::simple_singleline(text, font, color);
		job.wrap.max_width = max_width;
		job.wrap.max_rows = 1;
		job.wrap.break_anywhere = true;
		ui.painter().layout_job(job)
	});
	let mut painter = ui.painter().clone();
	painter.multiply_opacity(opacity);
	let badge = egui::Rect::from_min_size(
		rect.left_bottom() + egui::vec2(8.0, -8.0 - 24.0),
		egui::vec2(galley.size().x + 16.0 + icon_width, 24.0),
	);
	painter.rect_filled(badge, 6, egui::Color32::from_black_alpha(160));
	painter.galley(
		egui::pos2(badge.left() + 8.0, badge.center().y - galley.size().y * 0.5),
		galley,
		color,
	);
	if let Some(icon) = icon {
		crate::icons::paint(
			&painter,
			icon,
			egui::Rect::from_center_size(
				egui::pos2(badge.right() - 14.0, badge.center().y),
				egui::Vec2::splat(14.0),
			),
			design::palette(ui).danger,
		);
	}
}

/// Cached single-line medium-weight label galley for static hot-path stage buttons.
fn cached_singleline_galley(
	cache: &mut VoiceLabelCache,
	ui: &egui::Ui,
	text: &'static str,
	size: f32,
	color: egui::Color32,
) -> std::sync::Arc<egui::Galley> {
	use std::hash::{DefaultHasher, Hash, Hasher};
	let mut hasher = DefaultHasher::new();
	1u8.hash(&mut hasher);
	text.hash(&mut hasher);
	size.to_bits().hash(&mut hasher);
	color.hash(&mut hasher);
	crate::fonts::revision(ui.ctx()).hash(&mut hasher);
	ui.ctx().pixels_per_point().to_bits().hash(&mut hasher);
	let key = hasher.finish();
	cache.get_or_insert(key, || {
		let font = egui::FontId::new(size, design::medium_family(ui.ctx()));
		ui.painter().layout_no_wrap(text.to_owned(), font, color)
	})
}

/// Call chrome fades in while the pointer is over the stage, a chrome control holds focus,
/// or one of its menus is open.
fn chrome_reveal(ui: &egui::Ui, stage: egui::Rect, id: &str) -> f32 {
	chrome_reveal_with(ui, stage, id, false)
}

fn chrome_reveal_with(ui: &egui::Ui, stage: egui::Rect, id: &str, force: bool) -> f32 {
	let ctx = ui.ctx();
	let has_focus = ctx
		.memory(|m| m.focused())
		.and_then(|focused| ctx.read_response(focused))
		.is_some_and(|response| stage.intersects(response.rect));
	let shown =
		force || ui.rect_contains_pointer(stage) || has_focus || egui::Popup::is_any_open(ctx);
	ctx.animate_bool_with_time(egui::Id::unique(id), shown, 0.15)
}

/// A dark gradient behind the header (`top`) or the call bar over an enlarged video.
fn chrome_shade(ui: &egui::Ui, stage: egui::Rect, height: f32, top: bool, reveal: f32) {
	if reveal <= 0.0 {
		return;
	}
	let dark = egui::Color32::from_black_alpha((170.0 * reveal) as u8);
	let rect = if top {
		egui::Rect::from_min_size(stage.min, egui::vec2(stage.width(), height))
	} else {
		egui::Rect::from_min_max(egui::pos2(stage.left(), stage.bottom() - height), stage.max)
	};
	let (start, end) = if top {
		(dark, egui::Color32::TRANSPARENT)
	} else {
		(egui::Color32::TRANSPARENT, dark)
	};
	let mut mesh = egui::Mesh::default();
	mesh.colored_vertex(rect.left_top(), start);
	mesh.colored_vertex(rect.right_top(), start);
	mesh.colored_vertex(rect.left_bottom(), end);
	mesh.colored_vertex(rect.right_bottom(), end);
	mesh.add_triangle(0, 1, 2);
	mesh.add_triangle(1, 2, 3);
	ui.painter().add(mesh);
}

/// Discord's ringing seat: a grey ring breathing outward from the avatar.
fn ringing_pulse(ui: &egui::Ui, avatar: egui::Rect) {
	const PERIOD: f64 = 1.6;
	let animate =
		design::viewport_active(ui.ctx()) && !crate::power_modules::reduced_motion(ui.ctx());
	let phase = if animate {
		(ui.input(|input| input.time) % PERIOD / PERIOD) as f32
	} else {
		0.35
	};
	ui.painter().circle_stroke(
		avatar.center(),
		avatar.width() * 0.5 + 4.0 + phase * 14.0,
		egui::Stroke::new(3.0, STAGE_MUTED.gamma_multiply(0.9 * (1.0 - phase))),
	);
	if animate {
		// The pulse only needs a smooth 30 fps while focused and someone is being rung.
		ui.ctx()
			.request_repaint_after(std::time::Duration::from_millis(33));
	}
}

fn speaking_avatar(ui: &egui::Ui, avatar: &egui::Response, name: &str) {
	let colors = design::palette(ui);
	// Inset the centered stroke so the ring stays inside the avatar.
	ui.painter().circle_stroke(
		avatar.rect.center(),
		avatar.rect.width() * 0.5 - 1.5,
		egui::Stroke::new(3.0, colors.positive),
	);
	// Callers own the avatar's tooltip; a second one here would stack under it.
	avatar.widget_info(|| {
		egui::WidgetInfo::labeled(egui::Role::Image, true, format!("{name} · Speaking"))
	});
}

/// Why media dropped and how far the automatic rejoin is; transport advice to rejoin by
/// hand does not apply while the client is already doing it.
fn reconnect_detail(reason: &str, attempt: u8) -> String {
	crate::i18n::translate_args(
		"voice-voice-card-section-reconnect-attempt",
		&[
			("reason", reason.trim_end_matches("; rejoin the call")),
			("attempt", &attempt.to_string()),
			(
				"total",
				&client_core::voice::MAX_REJOIN_ATTEMPTS.to_string(),
			),
		],
	)
}

fn call_failure(ui: &mut egui::Ui, error: Option<&str>, color: egui::Color32) {
	let Some(error) = error else { return };
	ui.horizontal_top(|ui| {
		ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
			if crate::icons::button(
				ui,
				crate::icons::Icon::Copy,
				28.0,
				&crate::i18n::translate("voice-call-failure-copy-failure-reason"),
			)
			.clicked()
			{
				ui.ctx()
					.copy_text(format!("MashCord call failed\nReason: {error}"));
			}
			ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
				ui.add(
					egui::Label::new(RichText::new(error).size(12.0).color(color))
						.wrap()
						.selectable(true),
				);
			});
		});
	});
}

fn stage_notices(ui: &mut egui::Ui, notices: &[(&'static str, bool)]) {
	if notices.is_empty() {
		return;
	}
	ui.spacing_mut().item_spacing.y = 2.0;
	for &(text, strong) in notices {
		ui.add(
			egui::Label::new(
				RichText::new(text)
					.size(if strong { 13.0 } else { 12.0 })
					.color(if strong { STAGE_TEXT } else { STAGE_MUTED }),
			)
			.truncate()
			.selectable(false),
		);
	}
	ui.add_space(6.0);
	ui.spacing_mut().item_spacing.y = 8.0;
}

/// Rounded dark group holding several call controls. Every pill is exactly `CONTROL_HEIGHT`
/// tall and `width` wide so the groups and the hang-up button share one baseline.
fn pill<R>(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
	let (rect, _) = ui.allocate_exact_size(egui::vec2(width, CONTROL_HEIGHT), egui::Sense::hover());
	ui.painter().rect_filled(rect, 12, PILL_FILL);
	ui.painter().rect_stroke(
		rect,
		12,
		egui::Stroke::new(1.0, PILL_FILL.blend(egui::Color32::from_white_alpha(18))),
		egui::StrokeKind::Inside,
	);
	let mut inner = ui.new_child(
		egui::UiBuilder::new()
			.max_rect(rect)
			.layout(egui::Layout::left_to_right(egui::Align::Center)),
	);
	inner.spacing_mut().item_spacing.x = 0.0;
	add(&mut inner)
}

/// One control inside a pill; disabled controls stay visible but inert, like Discord's.
fn control(
	ui: &mut egui::Ui,
	icon: crate::icons::Icon,
	width: f32,
	enabled: bool,
	color: egui::Color32,
	label: &str,
	hint: &str,
) -> egui::Response {
	let (rect, response) = ui.allocate_exact_size(
		egui::vec2(width, CONTROL_HEIGHT),
		if enabled {
			egui::Sense::click()
		} else {
			egui::Sense::hover()
		},
	);
	if enabled && (response.hovered() || response.has_focus()) {
		ui.painter()
			.rect_filled(rect.shrink(4.0), 8, egui::Color32::from_white_alpha(28));
	}
	let size = if width < 40.0 { 14.0 } else { 22.0 };
	crate::icons::paint(
		ui.painter(),
		icon,
		egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(size)),
		if enabled {
			color
		} else {
			STAGE_MUTED.gamma_multiply(0.45)
		},
	);
	response.widget_info(|| {
		egui::WidgetInfo::labeled(
			egui::Role::Button,
			enabled,
			crate::i18n::translate_if_key(label),
		)
	});
	response.on_hover_text_with(|| crate::i18n::translate_if_key(hint))
}

fn fullscreen_control(ui: &mut egui::Ui, color: egui::Color32) -> egui::Response {
	let (rect, response) =
		ui.allocate_exact_size(egui::vec2(48.0, CONTROL_HEIGHT), egui::Sense::click());
	if response.hovered() || response.has_focus() {
		ui.painter()
			.rect_filled(rect.shrink(4.0), 8, egui::Color32::from_white_alpha(28));
	}
	crate::icons::paint(
		ui.painter(),
		crate::icons::Icon::Fullscreen,
		egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(22.0)),
		color,
	);
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "Fullscreen"));
	response.on_hover_text_with(|| "View this screen share in fullscreen".to_owned())
}

fn popout_stage_control(ui: &mut egui::Ui, popped: bool) -> egui::Response {
	let colors = design::palette(ui);
	let (rect, response) =
		ui.allocate_exact_size(egui::vec2(40.0, CONTROL_HEIGHT), egui::Sense::click());
	if response.hovered() || response.has_focus() {
		ui.painter()
			.rect_filled(rect.shrink(4.0), 8, colors.accent_text.gamma_multiply(0.14));
	}
	let color = if popped {
		colors.accent
	} else {
		colors.accent_text
	};
	crate::icons::paint(
		ui.painter(),
		crate::icons::Icon::External,
		egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(20.0)),
		color,
	);
	let label = if popped { "Re-attach" } else { "Pop Out" };
	let hint = if popped {
		"Bring voice & stream back to the main window"
	} else {
		"Detach voice & stream into a separate multi-screen window"
	};
	response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, popped, label));
	response.on_hover_text_with(|| hint.to_owned())
}

fn popout_header_button(
	ui: &mut egui::Ui,
	icon: crate::icons::Icon,
	label: &str,
	active: bool,
	hint: &str,
) -> egui::Response {
	let colors = design::palette(ui);
	let font = egui::FontId::new(12.0, design::medium_family(ui.ctx()));
	let fg = if active {
		colors.accent_text
	} else {
		colors.text_strong
	};
	let galley = ui.painter().layout_no_wrap(label.to_owned(), font, fg);
	let width = (galley.size().x + 36.0).max(28.0);
	let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 28.0), egui::Sense::click());
	let fill = if active {
		if response.hovered() || response.has_focus() {
			colors.accent.gamma_multiply(0.88)
		} else {
			colors.accent
		}
	} else if response.hovered() || response.has_focus() {
		colors.hover
	} else {
		colors.raised
	};
	ui.painter().rect(
		rect,
		7,
		fill,
		egui::Stroke::new(1.0, if active { colors.accent } else { colors.border }),
		egui::StrokeKind::Inside,
	);
	let icon_rect = egui::Rect::from_min_size(
		egui::pos2(rect.left() + 8.0, rect.center().y - 7.0),
		egui::Vec2::splat(14.0),
	);
	crate::icons::paint(ui.painter(), icon, icon_rect, fg);
	ui.painter().galley(
		egui::pos2(
			icon_rect.right() + 6.0,
			rect.center().y - galley.size().y * 0.5,
		),
		galley,
		fg,
	);
	response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, active, label));
	response
		.on_hover_cursor(egui::CursorIcon::PointingHand)
		.on_hover_text_with(|| hint.to_owned())
}

#[allow(clippy::too_many_arguments)]
fn pip_icon_button(
	ui: &mut egui::Ui,
	icon: crate::icons::Icon,
	size: f32,
	enabled: bool,
	active: bool,
	icon_color: egui::Color32,
	active_fill: egui::Color32,
	label: &str,
	hint: &str,
) -> egui::Response {
	let colors = design::palette(ui);
	let size = size.max(24.0);
	let (rect, response) = ui.allocate_exact_size(
		egui::Vec2::splat(size),
		if enabled {
			egui::Sense::click()
		} else {
			egui::Sense::hover()
		},
	);
	let fill = if !enabled {
		if active {
			active_fill.gamma_multiply(0.45)
		} else {
			colors.base.gamma_multiply(0.5)
		}
	} else if active {
		if response.hovered() || response.has_focus() {
			active_fill.gamma_multiply(0.88)
		} else {
			active_fill
		}
	} else if response.hovered() || response.has_focus() {
		colors.hover
	} else {
		colors.base
	};
	ui.painter().rect_filled(rect, 7, fill);
	let glyph_size = (size * 0.56).clamp(13.0, 18.0);
	crate::icons::paint(
		ui.painter(),
		icon,
		egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(glyph_size)),
		if enabled {
			icon_color
		} else {
			colors.muted.gamma_multiply(0.5)
		},
	);
	response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, enabled, active, label));
	let response = if enabled {
		response.on_hover_cursor(egui::CursorIcon::PointingHand)
	} else {
		response
	};
	response.on_hover_text_with(|| hint.to_owned())
}

/// Circular filled action (answer/decline) used by the incoming-call banner.
fn round_action(
	ui: &mut egui::Ui,
	icon: crate::icons::Icon,
	fill: egui::Color32,
	enabled: bool,
	label: &str,
) -> egui::Response {
	let (rect, response) = ui.allocate_exact_size(
		egui::Vec2::splat(40.0),
		if enabled {
			egui::Sense::click()
		} else {
			egui::Sense::hover()
		},
	);
	let fill = if !enabled {
		fill.gamma_multiply(0.45)
	} else if response.hovered() || response.has_focus() {
		fill.gamma_multiply(0.85)
	} else {
		fill
	};
	ui.painter().circle_filled(rect.center(), 20.0, fill);
	crate::icons::paint(
		ui.painter(),
		icon,
		egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(20.0)),
		egui::Color32::WHITE,
	);
	response.widget_info(|| {
		egui::WidgetInfo::labeled(
			egui::Role::Button,
			enabled,
			crate::i18n::translate_if_key(label),
		)
	});
	response.on_hover_text_with(|| crate::i18n::translate_if_key(label))
}

/// Resolve the display name and user for a roster entry from the entry, member list or self.
/// Include the local call participant before its gateway roster update arrives.
/// Borrows guild roster entries without cloning `Member` strings/roles on every frame.
fn stage_participants<'a>(state: &'a State, channel: Id) -> Vec<std::borrow::Cow<'a, RosterEntry>> {
	use std::borrow::Cow;
	let call = state
		.voice
		.active
		.as_ref()
		.filter(|call| call.channel == channel);
	let mut entries: Vec<Cow<'a, RosterEntry>> =
		if let Some(call) = call.filter(|call| call.guild.is_none()) {
			call.participants
				.iter()
				.map(|participant| {
					Cow::Owned(RosterEntry {
						guild: Id(0),
						channel,
						participant: *participant,
						member: None,
					})
				})
				.collect()
		} else {
			state
				.voice
				.roster
				.iter()
				.filter(|entry| entry.channel == channel)
				.map(Cow::Borrowed)
				.collect()
		};
	if call.is_some_and(|call| call.guild.is_none() && call.phase != Phase::Failed)
		&& let Some(conversation) = state.channel(channel)
	{
		for user in conversation
			.recipients
			.iter()
			.take(client_core::voice::MAX_PARTICIPANTS - 1)
		{
			if state.voice.ringing(channel).contains(&user.id)
				&& entries.len() < client_core::voice::MAX_PARTICIPANTS
				&& !entries
					.iter()
					.any(|entry| entry.participant.user == user.id)
			{
				entries.push(Cow::Owned(RosterEntry {
					guild: Id(0),
					channel,
					member: None,
					participant: Participant {
						user: user.id,
						muted: false,
						deafened: false,
						server_muted: false,
						server_deafened: false,
						video: false,
						streaming: false,
					},
				}));
			}
		}
	}
	if let Some(call) = call.filter(|call| call.phase != Phase::Failed)
		&& let Some(user) = &state.user
	{
		if let Some(index) = entries
			.iter()
			.position(|entry| entry.participant.user == user.id)
		{
			entries.swap(0, index);
		} else {
			entries.insert(
				0,
				Cow::Owned(RosterEntry {
					guild: call.guild.unwrap_or(Id(0)),
					channel,
					participant: Participant {
						user: user.id,
						muted: call.muted,
						deafened: call.deafened,
						server_muted: call.server_muted,
						server_deafened: call.server_deafened,
						video: call.camera,
						streaming: false,
					},
					member: None,
				}),
			);
		}
	}
	entries
}

/// The local participant follows this device's toggles at once instead of waiting for the
/// gateway echo, so a deafen shows the deafened glyph immediately (and in the offline preview).
fn shown_participant(state: &State, entry: &RosterEntry) -> Participant {
	let mut participant = entry.participant;
	if let Some(call) = state
		.voice
		.active
		.as_ref()
		.filter(|call| call.channel == entry.channel && call.phase != Phase::Failed)
		&& state
			.user
			.as_ref()
			.is_some_and(|own| own.id == participant.user)
	{
		participant.deafened = call.deafened;
		participant.muted = call.self_muted();
		participant.server_muted |= call.server_muted;
		participant.server_deafened |= call.server_deafened;
	}
	participant
}

fn inactive_recipient(state: &State, channel: Id, user: Id) -> bool {
	state.voice.active.as_ref().is_some_and(|call| {
		call.channel == channel
			&& call.guild.is_none()
			&& state.user.as_ref().is_some_and(|own| own.id != user)
			&& !call
				.participants
				.iter()
				.any(|participant| participant.user == user)
	})
}

pub(crate) fn resolve_member<'a>(
	state: &'a State,
	entry: &'a RosterEntry,
) -> (Option<&'a model::User>, &'a str) {
	let member = entry.member.as_ref().or_else(|| {
		state
			.members
			.as_ref()
			.filter(|list| list.guild == Some(entry.guild))
			.and_then(|list| {
				list.slots
					.iter()
					.flatten()
					.filter_map(|slot| match slot {
						model::MemberSlot::Person(m) => Some(m),
						_ => None,
					})
					.find(|m| m.user.id == entry.participant.user)
			})
	});
	let user = member
		.map(|m| &m.user)
		.or_else(|| participant_user(state, entry.channel, entry.participant.user));
	let name = member
		.and_then(|m| m.nick.as_deref())
		.or_else(|| user.map(|u| u.name.as_str()))
		.unwrap_or("Participant");
	(user, name)
}

/// Find a call participant's user from self, DM recipients or the roster.
pub(super) fn participant_user(state: &State, channel: Id, user: Id) -> Option<&model::User> {
	state
		.user
		.as_ref()
		.filter(|u| u.id == user)
		.or_else(|| {
			state
				.channels
				.iter()
				.find(|c| c.id == channel)
				.and_then(|c| c.recipients.iter().find(|u| u.id == user))
		})
		.or_else(|| {
			state
				.voice
				.roster
				.iter()
				.find(|e| e.channel == channel && e.participant.user == user)
				.and_then(|e| e.member.as_ref())
				.map(|m| &m.user)
		})
}

/// Crisp viewer-count pill shown while screen-sharing when `PowerModuleId::WhosWatching` is enabled.
fn whos_watching_pill(
	ui: &mut egui::Ui,
	state: &State,
	channel: Id,
	count: u16,
	viewer_ids: &[Id],
) {
	let colors = design::palette(ui);
	let label = format!("👁 {count} watching");
	let text_color = if count > 0 {
		colors.text_strong
	} else {
		colors.muted
	};
	let galley = ui.painter().layout_no_wrap(
		label.clone(),
		egui::FontId::new(11.0, design::medium_family(ui.ctx())),
		text_color,
	);
	let size = egui::vec2(galley.size().x + 12.0, 18.0);
	let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
	let fill = if count > 0 {
		colors.accent.gamma_multiply(0.22)
	} else {
		colors.base
	};
	let border = if count > 0 {
		colors.accent.gamma_multiply(0.55)
	} else {
		colors.border
	};
	ui.painter().rect_filled(rect, 9, fill);
	ui.painter().rect_stroke(
		rect,
		9,
		egui::Stroke::new(1.0, border),
		egui::StrokeKind::Inside,
	);
	ui.painter()
		.galley(rect.center() - galley.size() * 0.5, galley, text_color);
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
	response.on_hover_text_with(|| {
		if count == 0 {
			return "No one is watching your stream yet".to_owned();
		}
		let mut names = Vec::new();
		for id in viewer_ids {
			if let Some(user) = participant_user(state, channel, *id) {
				names.push(user.name.clone());
			} else if let Some(entry) = state
				.voice
				.roster
				.iter()
				.find(|e| e.participant.user == *id)
			{
				let (_, name) = resolve_member(state, entry);
				names.push(name.to_owned());
			}
		}
		if names.is_empty() {
			format!(
				"{count} {} watching your stream",
				if count == 1 { "viewer" } else { "viewers" }
			)
		} else {
			let extra = usize::from(count).saturating_sub(names.len());
			if extra > 0 {
				format!("Watching: {} (+{extra} more)", names.join(", "))
			} else {
				format!("Watching: {}", names.join(", "))
			}
		}
	});
}

/// Labelled percentage slider with configurable ceiling (up to 500% when `VolumeBooster` is on).
fn gain_slider_with_max(
	ui: &mut egui::Ui,
	value: &mut u16,
	max_percent: u16,
	title: &str,
) -> egui::Response {
	let title = crate::i18n::translate_if_key(title);
	ui.scope(|ui| {
		let colors = design::palette(ui);
		ui.spacing_mut().item_spacing.y = 4.0;
		let label = ui.label(RichText::new(title).size(13.0).color(colors.muted));
		design::slider(ui, value, 0..=max_percent.max(100), "%").labelled_by(label.id)
	})
	.inner
}

/// Labelled percentage slider shared by the voice popout and the settings page.
fn gain_slider(ui: &mut egui::Ui, value: &mut u16, title: &str) -> egui::Response {
	gain_slider_with_max(ui, value, 200, title)
}

fn gain_controls(ui: &mut egui::Ui, gain: &mut crate::VoiceGain) -> [egui::Response; 2] {
	let slider = gain_slider;
	if ui.available_width() >= 480.0 {
		ui.columns(2, |columns| {
			[
				slider(&mut columns[0], &mut gain.input_percent, "Microphone gain"),
				slider(&mut columns[1], &mut gain.output_percent, "Speaker volume"),
			]
		})
	} else {
		[
			slider(ui, &mut gain.input_percent, "Microphone gain"),
			slider(ui, &mut gain.output_percent, "Speaker volume"),
		]
	}
}

fn elapsed_label(call: &client_core::voice::Call) -> Option<String> {
	if !matches!(call.phase, Phase::Waiting | Phase::Connected) {
		return None;
	}
	let seconds = call
		.channel_started_at
		.or(call.connected_at)?
		.elapsed()
		.as_secs();
	Some(if seconds < 600 {
		format!("{:01}:{:02}", seconds / 60, seconds % 60)
	} else if seconds < 3600 {
		format!("{:02}:{:02}", seconds / 60, seconds % 60)
	} else {
		format!(
			"{:02}:{:02}:{:02}",
			seconds / 3600,
			seconds / 60 % 60,
			seconds % 60
		)
	})
}

fn status_icon(ui: &mut egui::Ui, icon: crate::icons::Icon, color: egui::Color32, label: &str) {
	let (rect, response) = ui.allocate_exact_size(egui::vec2(20.0, 20.0), egui::Sense::hover());
	crate::icons::paint(ui.painter(), icon, rect.shrink(1.0), color);
	response.widget_info(|| {
		egui::WidgetInfo::labeled(
			egui::Role::Label,
			true,
			crate::i18n::translate_if_key(label),
		)
	});
	response.on_hover_text_with(|| crate::i18n::translate_if_key(label));
}

/// Discord's LIVE pill, sized for the channel list row rather than a stage tile.
fn live_badge(ui: &mut egui::Ui) {
	let text = crate::i18n::translate("voice-live-badge-live");
	let font_id = egui::FontId::new(9.0, design::medium_family(ui.ctx()));
	let galley = ui
		.painter()
		.layout_no_wrap(text, font_id, egui::Color32::WHITE);
	let width = (galley.size().x + 8.0).max(32.0);
	let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 16.0), egui::Sense::hover());
	let colors = design::palette(ui);
	ui.painter().rect_filled(rect, 4, colors.badge_fill());
	ui.painter().galley(
		rect.center() - galley.size() * 0.5,
		galley,
		egui::Color32::WHITE,
	);
	response.widget_info(|| {
		egui::WidgetInfo::labeled(
			egui::Role::Label,
			true,
			crate::i18n::translate("voice-live-badge-live-2"),
		)
	});
	response.on_hover_text_with(|| crate::i18n::translate("voice-live-badge-streaming"));
}

/// Device discovery is underway; shown only as the select's contents, never as text.
pub const VOICE_DEVICES_LOOKING: &str = "Looking for audio devices…";
/// Devices are listed; the selects say everything this would.
pub const VOICE_DEVICES_LOADED: &str = "Audio devices loaded";

/// A device status worth showing: a failure, not routine discovery progress.
fn device_problem(status: &'static str) -> Option<&'static str> {
	(!status.is_empty() && status != VOICE_DEVICES_LOOKING && status != VOICE_DEVICES_LOADED)
		.then_some(status)
}

fn device_combo(
	ui: &mut egui::Ui,
	id: &str,
	icon: crate::icons::Icon,
	devices: &[(String, String)],
	selected: &mut Option<String>,
) -> egui::Response {
	let label = match selected.as_ref() {
		None => crate::i18n::translate("voice-device-default"),
		Some(id) => devices.iter().find(|(key, _)| key == id).map_or_else(
			|| crate::i18n::translate("voice-device-combo-device-unavailable"),
			|(_, label)| label.clone(),
		),
	};
	crate::design::Select::from_id_salt(id)
		.icon(icon)
		.selected_text(&label)
		.width(ui.available_width())
		.truncate()
		.height(220.0)
		.show_ui(ui, |ui| {
			ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
			ui.selectable_value(
				selected,
				None,
				crate::i18n::translate("voice-device-default"),
			);
			for (id, label) in devices.iter().take(32) {
				ui.selectable_value(selected, Some(id.clone()), label)
					.on_hover_text(label);
			}
		})
		.response
		.on_hover_text(&label)
}

/// Discord replaces a voice channel's speaker with a full lock when this account cannot connect.
/// Unknown permissions leave the normal icon alone; only a proven denial locks it.
fn voice_channel_locked(state: &State, channel: &model::Channel) -> bool {
	channel.guild.is_some()
		&& state.permission(channel.id, model::permissions::CONNECT) == Some(false)
}

/// Discord's two-part occupancy pill, people then limit, right-aligned to `right`.
fn user_limit_pill(ui: &egui::Ui, right: egui::Pos2, people: usize, limit: u16) {
	let colors = design::palette(ui);
	let pill = egui::Rect::from_min_size(right - egui::vec2(48.0, 10.0), egui::vec2(48.0, 20.0));
	let (left, right) = pill.split_left_right_at_fraction(0.5);
	let painter = ui.painter();
	painter.rect_filled(
		left,
		egui::CornerRadius {
			nw: 10,
			sw: 10,
			ne: 0,
			se: 0,
		},
		colors.base,
	);
	painter.rect_filled(
		right,
		egui::CornerRadius {
			nw: 0,
			sw: 0,
			ne: 10,
			se: 10,
		},
		colors.raised,
	);
	for (rect, value) in [(left, people.min(99)), (right, usize::from(limit.min(99)))] {
		painter.text(
			rect.center(),
			egui::Align2::CENTER_CENTER,
			format!("{value:02}"),
			egui::FontId::monospace(11.0),
			colors.text,
		);
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn profile_join_opens_its_channel_only_once_a_switch_starts_the_join() {
		let mut state = test_support::call_demo_state();
		state.demo = false;
		state.gateway_connected = true;
		let before = state.selected;
		assert_ne!(before, Some(Id(25)));
		let mut view = MessagingUi {
			voice_available: true,
			voice_switch_ready: true,
			..Default::default()
		};
		let mut commands = Vec::new();
		// A full room is refused before the live call is left for it.
		let base = state.voice.roster.len();
		state
			.voice
			.roster
			.extend((1000..1064).map(|user| client_core::voice::RosterEntry {
				guild: Id(10),
				channel: Id(25),
				participant: client_core::voice::Participant {
					user: Id(user),
					muted: false,
					deafened: false,
					server_muted: false,
					server_deafened: false,
					video: false,
					streaming: false,
				},
				member: None,
			}));
		assert_eq!(
			view.join_from_profile(&mut state, Id(10), Id(25), &mut commands),
			Err(client_core::voice::CALL_FULL.to_owned())
		);
		assert!(view.voice_switch.is_none() && commands.is_empty());
		assert!(state.voice.active.is_some(), "the live call is kept");
		state.voice.roster.truncate(base);
		view.join_from_profile(&mut state, Id(10), Id(25), &mut commands)
			.unwrap();
		assert!(commands.is_empty(), "the live call asks first");
		assert_eq!(state.selected, before, "nothing opens before the switch");
		// "Stay in call" drops the switch, and with it the channel it would have opened.
		let pending = view.voice_switch.take();
		view.show_call_switch(&egui::Context::default(), &mut state, &mut commands);
		assert!(commands.is_empty());
		assert_eq!(state.selected, before);
		// Confirming leaves the old call, joins without ringing, then opens the channel.
		view.voice_switch = pending;
		let origin = view.voice_switch.as_ref().unwrap().from;
		assert!(state.leave_call().is_some());
		view.voice_switch.as_mut().unwrap().confirmed_at = Some(std::time::Instant::now());
		// While the old call finishes leaving, a card's Join says so instead of being offered.
		assert!(
			crate::profiles::join_blocked(&state, Id(25), view.calls_unavailable(&state)).is_some()
				&& view.call_unavailable(&state, Id(25)).is_some()
		);
		state.apply_voice(client_core::voice::Event::Departed {
			channel: origin.0,
			request: origin.1,
		});
		view.show_call_switch(&egui::Context::default(), &mut state, &mut commands);
		assert!(matches!(
			commands.first(),
			Some(Command::Voice(client_core::voice::Command::Join {
				channel: Id(25),
				ring: false,
				..
			}))
		));
		assert_eq!((view.guild, state.selected), (Some(Id(10)), Some(Id(25))));
	}

	#[test]
	fn explicit_join_audio_waits_for_call_switch_and_survives_teardown() {
		let mut state = test_support::call_demo_state();
		state.demo = false;
		state.gateway_connected = true;
		let mut view = MessagingUi {
			voice_available: true,
			..Default::default()
		};
		let before = (view.voice_muted, view.voice_deafened);
		let mut commands = Vec::new();
		view.request_call_with_audio(&mut state, Id(25), false, true, true, &mut commands)
			.unwrap();
		assert_eq!((view.voice_muted, view.voice_deafened), before);
		assert!(commands.is_empty());
		let origin = view.voice_switch.as_ref().unwrap().from;
		assert!(state.leave_call().is_some());
		view.voice_switch.as_mut().unwrap().confirmed_at = Some(std::time::Instant::now());
		state.apply_voice(client_core::voice::Event::Departed {
			channel: origin.0,
			request: origin.1,
		});
		let ctx = egui::Context::default();
		view.show_call_switch(&ctx, &mut state, &mut commands);
		assert!(commands.is_empty());
		assert_eq!((view.voice_muted, view.voice_deafened), before);
		view.voice_switch_ready = true;
		view.show_call_switch(&ctx, &mut state, &mut commands);
		assert!(matches!(
			&commands[..],
			[Command::Voice(client_core::voice::Command::Join {
				channel: Id(25),
				mute: true,
				deaf: true,
				..
			})]
		));
		assert_eq!((view.voice_muted, view.voice_deafened), (true, true));
		commands.clear();
		assert!(
			view.request_call_with_audio(
				&mut state,
				Id(999999),
				false,
				false,
				false,
				&mut commands
			)
			.is_err()
		);
		assert_eq!((view.voice_muted, view.voice_deafened), (true, true));
		assert!(commands.is_empty());
	}

	#[test]
	fn deafening_mutes_and_undeafening_restores_the_microphone() {
		let mut view = MessagingUi::default();
		assert_eq!(view.toggle_voice(true), (false, true));
		assert_eq!(
			view.notification_preview,
			Some(model::notification_preferences::Sound::Deafen)
		);
		assert_eq!(view.toggle_voice(true), (false, false));
		view.toggle_voice(false);
		assert_eq!(view.toggle_voice(true), (true, true));
		assert_eq!(view.toggle_voice(true), (true, false));
		view.toggle_voice(true);
		// The microphone button while deafened clears both, with Discord's undeafen cue.
		assert_eq!(view.toggle_voice(false), (false, false));
		assert_eq!(
			view.notification_preview,
			Some(model::notification_preferences::Sound::Undeafen)
		);
	}

	#[test]
	fn local_mutes_zero_one_speaker_and_keep_their_stored_volume() {
		let mut view = MessagingUi::default();
		view.set_voice_user_volume_overrides(&[(7, 150)]);
		assert!(!view.voice_user_locally_muted(Id(7)));
		view.set_voice_user_locally_muted(Id(7), true);
		assert_eq!(view.voice_user_mutes(), [7]);
		assert!(view.voice_user_volumes().contains(&(7, 0)));
		// Muting is device-local and never rewrites the volume chosen for that speaker.
		assert_eq!(view.voice_user_volume_overrides(), vec![(7, 150)]);
		view.set_voice_user_locally_muted(Id(9), true);
		assert!(view.voice_user_volumes().contains(&(9, 0)));
		view.set_voice_user_locally_muted(Id(7), false);
		assert!(view.voice_user_volumes().contains(&(7, 150)));
		assert_eq!(view.voice_user_mutes(), [9]);
		view.set_voice_user_mutes(&(0..200).collect::<Vec<u64>>());
		assert_eq!(view.voice_user_mutes().len(), MAX_USER_MUTES);
		assert!(!view.voice_user_mutes().contains(&0));
	}

	#[test]
	fn voice_moderation_checks_permissions_source_and_reconciles_demo_actions() {
		use model::{
			permissions as p,
			server_admin::{Action, Result as Outcome},
		};
		let mut state = test_support::voice_demo_state();
		let guild = Id(10);
		let metadata = state.permissions.guilds.get_mut(&guild).unwrap();
		metadata.owner = Some(Id(99));
		metadata
			.roles
			.as_mut()
			.unwrap()
			.iter_mut()
			.find(|role| role.id == guild)
			.unwrap()
			.bits = p::VIEW_CHANNEL | p::CONNECT | p::MUTE_MEMBERS | p::DEAFEN_MEMBERS | p::MOVE_MEMBERS;
		for id in [Id(25), Id(26)] {
			state.permissions.channels.insert(
				id,
				p::Channel {
					id,
					guild,
					overwrites: Some(vec![]),
				},
			);
		}
		state.permissions.clear_cache();
		assert!(state.can_moderate_voice(guild, Id(25), Id(2), VoiceChange::Move(Some(Id(26)))));
		assert!(!state.can_moderate_voice(guild, Id(25), Id(1), VoiceChange::Mute(true)));
		assert!(!state.can_moderate_voice(guild, Id(25), Id(2), VoiceChange::Move(Some(Id(25)))));
		assert!(!state.can_moderate_voice(guild, Id(25), Id(2), VoiceChange::Move(Some(Id(20)))));
		state
			.permissions
			.channels
			.get_mut(&Id(26))
			.unwrap()
			.overwrites = Some(vec![p::Overwrite {
			id: guild,
			kind: 0,
			allow: 0,
			deny: p::CONNECT,
		}]);
		state.permissions.clear_cache();
		assert!(!state.can_moderate_voice(guild, Id(25), Id(2), VoiceChange::Move(Some(Id(26)))));
		state
			.permissions
			.channels
			.get_mut(&Id(26))
			.unwrap()
			.overwrites = Some(vec![]);
		state.permissions.clear_cache();
		for change in [
			VoiceChange::Mute(true),
			VoiceChange::Mute(false),
			VoiceChange::Deafen(true),
			VoiceChange::Deafen(false),
			VoiceChange::Move(Some(Id(26))),
			VoiceChange::Move(None),
		] {
			let channel = state
				.voice
				.roster
				.iter()
				.find(|entry| entry.participant.user == Id(2))
				.unwrap()
				.channel;
			let action = Action::Voice {
				user: Id(2),
				channel,
				change,
			};
			let Command::ServerAdmin { request, .. } =
				state.request_server_admin(guild, action.clone()).unwrap()
			else {
				panic!()
			};
			assert!(
				state.request_server_admin(guild, action.clone()).is_none(),
				"one outstanding mutation"
			);
			assert!(state.server_admin_command_allowed(guild, request, &action));
			state.apply(client_core::Envelope {
				generation: state.generation,
				event: client_core::Event::ServerAdmin(client_core::server_admin::Event {
					guild,
					request,
					result: Ok(Outcome::VoiceUpdated(Id(2))),
				}),
			});
			assert!(!state.server_admin.pending);
			match change {
				VoiceChange::Mute(muted) => assert_eq!(
					state
						.voice
						.roster
						.iter()
						.find(|entry| entry.participant.user == Id(2))
						.unwrap()
						.participant
						.server_muted,
					muted
				),
				VoiceChange::Deafen(deafened) => assert_eq!(
					state
						.voice
						.roster
						.iter()
						.find(|entry| entry.participant.user == Id(2))
						.unwrap()
						.participant
						.server_deafened,
					deafened
				),
				VoiceChange::Move(to) => assert_eq!(
					state
						.voice
						.roster
						.iter()
						.find(|entry| entry.participant.user == Id(2))
						.map(|entry| entry.channel),
					to
				),
			}
		}
		assert!(
			!state.can_moderate_voice(guild, Id(26), Id(2), VoiceChange::Mute(true)),
			"departed source cannot be moderated"
		);
	}

	#[test]
	fn voice_moderation_menu_click_records_server_action() {
		for (label, change) in [
			("Server mute", VoiceChange::Mute(true)),
			("Server Deafen", VoiceChange::Deafen(true)),
			("Disconnect", VoiceChange::Move(None)),
		] {
			let mut state = test_support::voice_demo_state();
			state.permissions.guilds.get_mut(&Id(10)).unwrap().owner =
				Some(state.user.as_ref().unwrap().id);
			state.permissions.clear_cache();
			let entry = state
				.voice
				.roster
				.iter()
				.find(|entry| entry.participant.user == Id(2))
				.unwrap()
				.clone();
			let ctx = egui::Context::default();
			crate::design::apply(&ctx);
			let mut view = MessagingUi::default();
			let frame = |view: &mut MessagingUi, events| {
				let output = ctx.run_ui(
					egui::RawInput {
						screen_rect: Some(egui::Rect::from_min_size(
							egui::Pos2::ZERO,
							egui::vec2(600.0, 700.0),
						)),
						events,
						..Default::default()
					},
					|ui| view.voice_participant(ui, &state, &entry),
				);
				let button = output.shapes.iter().find_map(|shape| match &shape.shape {
					egui::Shape::Text(text) if text.galley.job.text == label => {
						Some(text.galley.rect.translate(text.pos.to_vec2()).center())
					}
					_ => None,
				});
				output.drop_without_applying_deltas();
				button
			};
			frame(&mut view, vec![]);
			let point = egui::pos2(100.0, 17.0);
			let click = |point, button, pressed| {
				vec![
					egui::Event::PointerMoved(point),
					egui::Event::PointerButton {
						pos: point,
						button,
						pressed,
						modifiers: egui::Modifiers::NONE,
					},
				]
			};
			for pressed in [true, false] {
				frame(
					&mut view,
					click(point, egui::PointerButton::Secondary, pressed),
				);
			}
			let point = frame(&mut view, vec![]).expect("moderation menu item");
			for pressed in [true, false] {
				frame(
					&mut view,
					click(point, egui::PointerButton::Primary, pressed),
				);
			}
			assert_eq!(view.voice_moderation, Some((Id(10), Id(25), Id(2), change)));
			assert!(
				view.voice_user_mutes().is_empty(),
				"server mute is distinct from local mute"
			);
		}
	}

	#[test]
	fn voice_move_controls_dispatch_and_reject_denied_destinations() {
		use model::{permissions as p, server_admin::Action};
		for dragging in [false, true] {
			for denied in [false, true] {
				let mut state = test_support::voice_demo_state();
				let guild = Id(10);
				let metadata = state.permissions.guilds.get_mut(&guild).unwrap();
				metadata.owner = Some(Id(99));
				metadata
					.roles
					.as_mut()
					.unwrap()
					.iter_mut()
					.find(|role| role.id == guild)
					.unwrap()
					.bits = p::VIEW_CHANNEL | p::CONNECT | p::MOVE_MEMBERS;
				for id in [Id(25), Id(26)] {
					state.permissions.channels.insert(
						id,
						p::Channel {
							id,
							guild,
							overwrites: Some(vec![]),
						},
					);
				}
				if denied {
					state
						.permissions
						.channels
						.get_mut(&Id(26))
						.unwrap()
						.overwrites = Some(vec![p::Overwrite {
						id: guild,
						kind: 0,
						allow: 0,
						deny: p::CONNECT,
					}]);
				}
				state.permissions.clear_cache();
				let entry = state
					.voice
					.roster
					.iter()
					.find(|e| e.participant.user == Id(2))
					.unwrap()
					.clone();
				let ctx = egui::Context::default();
				crate::design::apply(&ctx);
				let mut view = MessagingUi {
					guild: Some(guild),
					..Default::default()
				};
				let frame = |view: &mut MessagingUi, state: &mut State, events| {
					let output = ctx.run_ui(
						egui::RawInput {
							screen_rect: Some(egui::Rect::from_min_size(
								egui::Pos2::ZERO,
								egui::vec2(600.0, 900.0),
							)),
							events,
							..Default::default()
						},
						|ui| {
							if dragging {
								view.channel_list(ui, state);
							} else {
								view.voice_participant(ui, state, &entry);
							}
						},
					);
					let text: Vec<_> = output
						.shapes
						.iter()
						.filter_map(|shape| match &shape.shape {
							egui::Shape::Text(t) => Some((
								t.galley.job.text.clone(),
								t.galley.rect.translate(t.pos.to_vec2()).center(),
							)),
							_ => None,
						})
						.collect();
					output.drop_without_applying_deltas();
					text
				};
				let click = |pos, button, pressed| {
					vec![
						egui::Event::PointerMoved(pos),
						egui::Event::PointerButton {
							pos,
							button,
							pressed,
							modifiers: egui::Modifiers::NONE,
						},
					]
				};
				let text = frame(&mut view, &mut state, vec![]);
				if dragging {
					let source = text
						.iter()
						.find(|(text, _)| text.starts_with("Robin"))
						.expect("participant row")
						.1;
					let target = text
						.iter()
						.find(|(text, _)| text == "Quiet room")
						.expect("destination channel")
						.1;
					frame(
						&mut view,
						&mut state,
						click(source, egui::PointerButton::Primary, true),
					);
					frame(
						&mut view,
						&mut state,
						vec![egui::Event::PointerMoved(source + egui::vec2(16.0, 0.0))],
					);
					assert!(
						egui::DragAndDrop::has_payload_of_type::<super::VoiceDrag>(&ctx),
						"participant begins voice drag"
					);
					frame(
						&mut view,
						&mut state,
						vec![egui::Event::PointerMoved(target)],
					);
					frame(
						&mut view,
						&mut state,
						click(target, egui::PointerButton::Primary, false),
					);
				} else {
					for pressed in [true, false] {
						frame(
							&mut view,
							&mut state,
							click(
								egui::pos2(100.0, 17.0),
								egui::PointerButton::Secondary,
								pressed,
							),
						);
					}
					let text = frame(&mut view, &mut state, vec![]);
					let submenu = text
						.iter()
						.find(|(text, _)| text == "Move to")
						.expect("move submenu")
						.1;
					for pressed in [true, false] {
						frame(
							&mut view,
							&mut state,
							click(submenu, egui::PointerButton::Primary, pressed),
						);
					}
					let text = frame(&mut view, &mut state, vec![]);
					let destination = text.iter().find(|(text, _)| text == "Quiet room");
					if denied {
						assert!(destination.is_none(), "denied destination is excluded");
					} else {
						for pressed in [true, false] {
							frame(
								&mut view,
								&mut state,
								click(
									destination.unwrap().1,
									egui::PointerButton::Primary,
									pressed,
								),
							);
						}
					}
				}
				let expected =
					(!denied).then_some((guild, Id(25), Id(2), VoiceChange::Move(Some(Id(26)))));
				assert_eq!(
					view.voice_moderation, expected,
					"dragging={dragging}, denied={denied}"
				);
				let mut commands = Vec::new();
				ctx.run_ui(
					egui::RawInput {
						screen_rect: Some(egui::Rect::from_min_size(
							egui::Pos2::ZERO,
							egui::vec2(1000.0, 900.0),
						)),
						..Default::default()
					},
					|ui| commands = view.show(ui, &mut state),
				)
				.drop_without_applying_deltas();
				let actions: Vec<_> = commands
					.into_iter()
					.filter_map(|command| match command {
						client_core::Command::ServerAdmin { action, .. } => match *action {
							Action::Voice {
								user,
								channel,
								change,
							} => Some((user, channel, change)),
							_ => None,
						},
						_ => None,
					})
					.collect();
				assert_eq!(
					actions,
					if denied {
						vec![]
					} else {
						vec![(Id(2), Id(25), VoiceChange::Move(Some(Id(26))))]
					}
				);
			}
		}
	}

	#[test]
	fn camera_settings_bound_layout_and_only_request_discovery_once() {
		let mut disabled = MessagingUi::default();
		egui::Context::default()
			.run_ui(Default::default(), |ui| {
				ui.add_enabled_ui(false, |ui| disabled.camera_settings_content(ui, false));
			})
			.drop_without_applying_deltas();
		assert!(!disabled.voice_refresh_cameras);
		assert!(disabled.voice_camera_device_status.is_empty());
		for demo in [false, true] {
			for theme in [egui::Theme::Dark, egui::Theme::Light] {
				let ctx = egui::Context::default();
				ctx.set_theme(theme);
				let mut messaging = MessagingUi {
					voice_cameras: vec![(
						"synthetic-camera".into(),
						"Long synthetic camera name ".repeat(20),
					)],
					voice_camera_device: Some("synthetic-camera".into()),
					..Default::default()
				};
				for width in [240.0, 640.0] {
					for frame in 0..2 {
						let mut output = ctx.run_ui(
							egui::RawInput {
								screen_rect: Some(egui::Rect::from_min_size(
									egui::Pos2::ZERO,
									egui::vec2(width, 600.0),
								)),
								..Default::default()
							},
							|ui| {
								let available = ui.available_width();
								let content =
									ui.scope(|ui| messaging.camera_settings_content(ui, demo));
								assert!(content.response.rect.width() <= available + 1.0);
							},
						);
						output.textures_delta.clear();
						assert_eq!(
							messaging.voice_camera_device.as_deref(),
							Some("synthetic-camera")
						);
						assert_eq!(
							messaging.voice_refresh_cameras,
							!demo
								&& cfg!(any(
									target_os = "windows",
									target_os = "macos",
									target_os = "linux"
								)) && width == 240.0 && frame == 0
						);
						assert!(messaging.voice_camera_preview.is_none());
						messaging.voice_refresh_cameras = false;
					}
				}
			}
		}
	}

	#[test]
	fn camera_popup_selects_second_device_without_starting_capture() {
		fn labels(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
			match shape {
				egui::Shape::Text(text) => out.push((
					text.galley.job.text.clone(),
					text.galley.rect.translate(text.pos.to_vec2()),
				)),
				egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| labels(shape, out)),
				_ => {}
			}
		}
		let ctx = egui::Context::default();
		let frame = |messaging: &mut MessagingUi, events: Vec<egui::Event>| {
			let mut output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(640.0, 600.0),
					)),
					events,
					..Default::default()
				},
				|ui| {
					let trigger = ui.button(crate::i18n::translate("voice-labels-choose-camera"));
					messaging.camera_settings_popup(&trigger, true);
				},
			);
			output.textures_delta.clear();
			let mut text = vec![];
			for shape in output.shapes {
				labels(&shape.shape, &mut text);
			}
			text
		};
		let click = |messaging: &mut MessagingUi, pos: egui::Pos2| {
			for pressed in [true, false] {
				frame(
					messaging,
					vec![
						egui::Event::PointerMoved(pos),
						egui::Event::PointerButton {
							pos,
							button: egui::PointerButton::Primary,
							pressed,
							modifiers: egui::Modifiers::NONE,
						},
					],
				);
			}
		};
		let mut messaging = MessagingUi::default();
		for label in ["Choose camera", "System default", "USB Camera (preview)"] {
			frame(&mut messaging, vec![]);
			let text = frame(&mut messaging, vec![]);
			let pos = text
				.iter()
				.find(|(text, _)| text == label)
				.unwrap_or_else(|| panic!("Missing control: {label}"))
				.1
				.center();
			click(&mut messaging, pos);
		}
		assert_eq!(
			messaging.voice_camera_device.as_deref(),
			Some("synthetic-usb")
		);
		assert!(!messaging.voice_refresh_cameras);
		assert!(messaging.voice_camera_preview.is_none());
		assert!(
			frame(&mut messaging, vec![])
				.iter()
				.any(|(text, _)| text == "Camera device"),
			"Selecting a device keeps the parent camera popup open"
		);
		let text = frame(&mut messaging, vec![]);
		let fifteen = text
			.iter()
			.find(|(text, _)| text == "15 fps")
			.expect("Missing 15 fps option")
			.1
			.center();
		click(&mut messaging, fifteen);
		assert_eq!(messaging.voice_camera_rate, CameraFrameRate::Fps15);
		assert!(messaging.voice_camera_preview.is_none());
		let text = frame(&mut messaging, vec![]);
		let thirty = text
			.iter()
			.find(|(text, _)| text == "30 fps")
			.expect("Missing 30 fps option")
			.1
			.center();
		click(&mut messaging, thirty);
		assert_eq!(messaging.voice_camera_rate, CameraFrameRate::Fps30);
	}

	#[test]
	fn existing_call_can_offer_recipient_action_after_prejoin_metadata_and_confirmation() {
		let mut state = test_support::existing_call_demo_state();
		state.demo = false;
		state.apply_voice(client_core::voice::Event::Call {
			channel: Id(22),
			ringing: Some(vec![]),
			participants: Some(vec![]),
			unavailable: false,
		});
		assert!(state.start_call(Id(22), false).is_some());
		let call = state.voice.active.as_mut().unwrap();
		let request = call.request;
		// Synthetic confirmed media phase; this test never starts a transport/device.
		call.phase = Phase::Waiting;
		let mut view = MessagingUi {
			voice_available: true,
			..Default::default()
		};
		view.ring_request = Some((Id(22), request, Id(2), false));
		let mut commands = vec![];
		view.apply_ring_request(&mut state, &mut commands);
		assert!(matches!(
			commands.as_slice(),
			[Command::Voice(client_core::voice::Command::RingRecipient {
				channel: Id(22),
				recipient: Id(2),
				stop: false,
				..
			})]
		));
		assert!(inactive_recipient(&state, Id(22), Id(2)));
	}

	#[test]
	fn dm_stage_includes_only_ringing_absent_recipients_without_speaking_or_mute_state() {
		let mut state = test_support::call_demo_state();
		let call = state.voice.active.as_mut().unwrap();
		let channel = call.channel;
		let request = call.request;
		call.participants.retain(|p| p.user == Id(1));
		assert_eq!(stage_participants(&state, channel).len(), 1);
		state.demo = false;
		state.apply_voice(client_core::voice::Event::Call {
			channel,
			ringing: Some(vec![Id(2)]),
			participants: None,
			unavailable: false,
		});
		let entries = stage_participants(&state, channel);
		assert_eq!(entries.len(), 2);
		assert_eq!(entries[0].participant.user, Id(1));
		let peer = entries
			.iter()
			.find(|entry| entry.participant.user == Id(2))
			.unwrap();
		assert!(inactive_recipient(&state, channel, Id(2)));
		assert!(!peer.participant.muted);
		let mut view = MessagingUi::default();
		view.voice_speaking.push(Id(2));
		assert!(!view.is_speaking(&state, channel, &peer.participant));
		state.voice.ring_error = Some((channel, request, "Synthetic recipient error"));
		assert!(
			view.stage_notices(&state, channel, true)
				.contains(&("Synthetic recipient error", true))
		);
		state.voice.ring_error = Some((channel, request + 1, "Stale recipient error"));
		assert!(
			!view
				.stage_notices(&state, channel, true)
				.iter()
				.any(|(text, _)| *text == "Stale recipient error")
		);
		view.ring_request = Some((channel, request + 1, Id(2), false));
		let mut commands = vec![];
		view.apply_ring_request(&mut state, &mut commands);
		assert!(commands.is_empty());
		assert!(view.ring_request.is_none());
	}

	#[test]
	fn existing_dm_call_banner_joins_without_ringing_and_disables_unavailable_actions() {
		fn frame(
			ctx: &egui::Context,
			messaging: &mut MessagingUi,
			state: &mut State,
			width: f32,
			events: Vec<egui::Event>,
		) -> (Vec<(String, egui::Rect)>, Vec<Command>) {
			fn labels(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect)>) {
				match shape {
					egui::Shape::Text(text) => out.push((
						text.galley.job.text.clone(),
						text.galley.rect.translate(text.pos.to_vec2()),
					)),
					egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| labels(shape, out)),
					_ => {}
				}
			}
			let mut commands = vec![];
			let mut output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(width, 480.0),
					)),
					events,
					..Default::default()
				},
				|ui| messaging.call_bar(ui, state, &mut commands, None),
			);
			output.textures_delta.clear();
			let mut text = vec![];
			for shape in output.shapes {
				labels(&shape.shape, &mut text);
			}
			(text, commands)
		}
		for width in [320.0, 900.0] {
			for dark in [false, true] {
				for mode in 0..5 {
					let mut state = test_support::existing_call_demo_state();
					state.demo = mode == 1;
					state.gateway_connected = mode != 2;
					if mode == 4 {
						assert!(state.start_call(Id(25), false).is_some());
					}
					state
						.channels
						.iter_mut()
						.find(|c| c.id == Id(22))
						.unwrap()
						.name = "A long synthetic caller name ".repeat(8);
					let mut messaging = MessagingUi {
						voice_available: mode != 3,
						..Default::default()
					};
					let ctx = egui::Context::default();
					ctx.set_visuals(if dark {
						egui::Visuals::dark()
					} else {
						egui::Visuals::light()
					});
					frame(&ctx, &mut messaging, &mut state, width, vec![]);
					let (text, commands) = frame(&ctx, &mut messaging, &mut state, width, vec![]);
					assert!(
						commands.is_empty(),
						"Showing an ongoing call must never join"
					);
					let join = text
						.iter()
						.find(|(label, _)| label == "Join call")
						.expect("Visible Join call button")
						.1;
					assert!(
						join.left() >= 0.0 && join.right() <= width,
						"Join must fit narrow layouts"
					);
					assert!(text.iter().any(|(label, _)| label
						== if mode == 2 {
							"Reconnect to refresh call"
						} else {
							"Call in progress"
						}));
					let mut sent = vec![];
					for pressed in [true, false] {
						let (_, commands) = frame(
							&ctx,
							&mut messaging,
							&mut state,
							width,
							vec![
								egui::Event::PointerMoved(join.center()),
								egui::Event::PointerButton {
									pos: join.center(),
									button: egui::PointerButton::Primary,
									pressed,
									modifiers: egui::Modifiers::NONE,
								},
							],
						);
						sent.extend(commands);
					}
					if mode == 0 {
						assert!(matches!(
							sent.as_slice(),
							[Command::Voice(client_core::voice::Command::Join {
								channel: Id(22),
								ring: false,
								..
							})]
						));
					} else {
						assert!(
							sent.is_empty(),
							"Demo, offline, voice-unavailable and busy states cannot join"
						);
					}
					state.apply_voice(client_core::voice::Event::Deleted { channel: Id(22) });
					let (text, _) = frame(&ctx, &mut messaging, &mut state, width, vec![]);
					assert!(
						!text
							.iter()
							.any(|(label, _)| label == "Join call" || label == "Call in progress")
					);
				}
			}
		}
	}

	#[test]
	fn guild_voice_requires_explicit_keyboard_join_and_demo_never_emits_media() {
		let mut state = test_support::demo_state();
		state.demo = false;
		assert!(matches!(
			state.select(Id(25)),
			Some(client_core::Command::History {
				channel: Id(25),
				..
			})
		));
		assert_eq!(state.selected, Some(Id(25)));
		assert!(state.voice.active.is_none());
		let mut messaging = MessagingUi {
			voice_available: true,
			..Default::default()
		};
		let context = egui::Context::default();
		let mut commands = vec![];
		context
			.run_ui(Default::default(), |ui| {
				messaging
					.call_button(ui, &mut state, Id(25), &mut commands)
					.request_focus();
			})
			.drop_without_applying_deltas();
		assert!(commands.is_empty());
		assert!(state.voice.active.is_none());
		let enter = egui::RawInput {
			events: vec![egui::Event::Key {
				key: egui::Key::Enter,
				physical_key: None,
				pressed: true,
				repeat: false,
				modifiers: egui::Modifiers::NONE,
			}],
			..Default::default()
		};
		context
			.run_ui(enter, |ui| {
				messaging.call_button(ui, &mut state, Id(25), &mut commands);
			})
			.drop_without_applying_deltas();
		assert!(matches!(
			commands.as_slice(),
			[Command::Voice(client_core::voice::Command::Join {
				channel: Id(25),
				ring: false,
				..
			})]
		));
		let call = state.voice.active.as_mut().unwrap();
		assert!(elapsed_label(call).is_none());
		call.connected_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(3663));
		call.phase = Phase::Waiting;
		assert_eq!(elapsed_label(call).as_deref(), Some("01:01:03"));
		call.connected_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(65));
		assert_eq!(elapsed_label(call).as_deref(), Some("1:05"));
		call.connected_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(3599));
		assert_eq!(elapsed_label(call).as_deref(), Some("59:59"));
		call.connected_at = Some(std::time::Instant::now() - std::time::Duration::from_secs(3600));
		assert_eq!(elapsed_label(call).as_deref(), Some("01:00:00"));
		call.channel_started_at =
			Some(std::time::Instant::now() - std::time::Duration::from_secs(7540));
		assert_eq!(elapsed_label(call).as_deref(), Some("02:05:40"));
		call.phase = Phase::Failed;
		assert!(elapsed_label(call).is_none());
		state.demo = true;
		for width in [640.0, 1120.0] {
			let mut output = context.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(width, 480.0),
					)),
					..Default::default()
				},
				|ui| {
					assert!(
						messaging
							.show(ui, &mut state)
							.iter()
							.all(|c| !matches!(c, Command::Voice(_) | Command::History { .. }))
					);
				},
			);
			output.textures_delta.clear();
		}
		assert!(messaging.take_avatar_requests().is_empty());
		state.voice.active = None;
		assert!(messaging.call_unavailable(&state, Id(25)).is_some());
		state.demo = false;
		messaging.voice_available = false;
		assert!(
			messaging
				.call_unavailable(&state, Id(25))
				.unwrap()
				.contains("Voice is unavailable")
		);
	}

	/// Checks that the large-stream-preview tweak doubles the hover preview image.
	#[test]
	fn large_stream_preview_tweak_doubles_the_preview() {
		let mut state = test_support::demo_state();
		state.voice.roster = vec![RosterEntry {
			guild: Id(10),
			channel: Id(25),
			participant: client_core::voice::Participant {
				user: Id(2),
				muted: false,
				deafened: false,
				server_muted: false,
				server_deafened: false,
				video: false,
				streaming: true,
			},
			member: None,
		}];
		// The image area: a tile of the preview's exact size.
		let preview = |large: bool| {
			let mut messaging = MessagingUi::default();
			if large {
				messaging
					.set_interface_tweaks([extensions::InterfaceTweak::LargeStreamPreview].into());
			}
			let ctx = egui::Context::default();
			ctx.memory_mut(|memory| memory.set_everything_is_visible(true));
			let mut sizes = Vec::new();
			for _ in 0..2 {
				let output = ctx.run_ui(
					egui::RawInput {
						screen_rect: Some(egui::Rect::from_min_size(
							egui::Pos2::ZERO,
							egui::vec2(1400.0, 900.0),
						)),
						..Default::default()
					},
					|ui| {
						crate::power_modules::publish_tweaks(ui.ctx(), &messaging.interface_tweaks);
						ui.set_width(190.0);
						messaging.voice_participant(ui, &state, &state.voice.roster[0]);
					},
				);
				sizes.clear();
				let mut stack: Vec<_> =
					output.shapes.iter().map(|clipped| &clipped.shape).collect();
				while let Some(shape) = stack.pop() {
					match shape {
						egui::Shape::Vec(shapes) => stack.extend(shapes),
						egui::Shape::Rect(rect) => sizes.push(rect.rect.size()),
						_ => {}
					}
				}
				output.drop_without_applying_deltas();
			}
			sizes
		};
		// The popup frame is the largest rectangle; media never upscales past its 512 px source.
		let frame = |sizes: &[egui::Vec2]| {
			sizes
				.iter()
				.copied()
				.max_by(|a, b| (a.x * a.y).total_cmp(&(b.x * b.y)))
				.unwrap()
		};
		let normal = preview(false);
		assert!(
			normal
				.iter()
				.any(|size| (*size - egui::vec2(300.0, 169.0)).length() < 2.0),
			"{normal:?}"
		);
		let large = preview(true);
		assert!(
			frame(&large).x > frame(&normal).x * 1.8,
			"{normal:?} -> {large:?}"
		);
		assert!(
			large
				.iter()
				.any(|size| size.x >= 511.0 && size.y >= 287.0 && size.y < 400.0),
			"preview image at full source size: {large:?}"
		);
	}

	#[test]
	fn streaming_roster_hover_requests_preview_without_delay() {
		let mut state = test_support::demo_state();
		state.voice.roster = vec![RosterEntry {
			guild: Id(10),
			channel: Id(25),
			participant: client_core::voice::Participant {
				user: Id(2),
				muted: false,
				deafened: false,
				server_muted: false,
				server_deafened: false,
				video: false,
				streaming: true,
			},
			member: None,
		}];
		let mut messaging = MessagingUi::default();
		let ctx = egui::Context::default();
		fn render(
			ctx: &egui::Context,
			messaging: &mut MessagingUi,
			state: &State,
			pointer: egui::Pos2,
			time: f64,
		) {
			ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(640.0, 420.0),
					)),
					events: vec![egui::Event::PointerMoved(pointer)],
					time: Some(time),
					..Default::default()
				},
				|ui| {
					ui.set_width(190.0);
					messaging.voice_participant(ui, state, &state.voice.roster[0]);
				},
			)
			.drop_without_applying_deltas();
		}
		// The first pass only establishes the pointer position.
		render(&ctx, &mut messaging, &state, egui::pos2(20.0, 17.0), 0.0);
		render(&ctx, &mut messaging, &state, egui::pos2(20.0, 17.0), 0.01);
		assert!(
			messaging.stream_preview_open.is_some(),
			"hovering the row opens the preview without waiting for a tooltip delay"
		);
		assert_eq!(
			messaging.stream_preview_request,
			Some((Id(10), Id(25), Id(2)))
		);
		render(&ctx, &mut messaging, &state, egui::pos2(20.0, 17.0), 0.02);
		assert_eq!(
			messaging.stream_preview_request.take(),
			Some((Id(10), Id(25), Id(2))),
			"An uninterrupted hover requests only once"
		);
		render(&ctx, &mut messaging, &state, egui::pos2(620.0, 400.0), 0.03);
		assert!(
			messaging.stream_preview_open.is_none(),
			"the preview must close once the pointer leaves the row"
		);
		assert!(
			messaging.stream_preview_hover.is_none(),
			"a closed preview must not claim the pointer is still over it"
		);
	}

	#[test]
	fn stream_preview_keeps_its_anchor_near_the_window_bottom() {
		let mut state = test_support::demo_state();
		state.voice.roster = vec![RosterEntry {
			guild: Id(10),
			channel: Id(25),
			participant: client_core::voice::Participant {
				user: Id(2),
				muted: false,
				deafened: false,
				server_muted: false,
				server_deafened: false,
				video: false,
				streaming: true,
			},
			member: None,
		}];
		let mut messaging = MessagingUi::default();
		let ctx = egui::Context::default();
		fn render(
			ctx: &egui::Context,
			messaging: &mut MessagingUi,
			state: &State,
			pointer: egui::Pos2,
			time: f64,
		) {
			ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(640.0, 400.0),
					)),
					events: vec![egui::Event::PointerMoved(pointer)],
					time: Some(time),
					..Default::default()
				},
				|ui| {
					ui.set_width(190.0);
					ui.add_space(300.0);
					messaging.voice_participant(ui, state, &state.voice.roster[0]);
				},
			)
			.drop_without_applying_deltas();
		}
		let pointer = egui::pos2(20.0, 317.0);
		let mut tops = Vec::new();
		for frame in 0..5 {
			render(
				&ctx,
				&mut messaging,
				&state,
				pointer,
				f64::from(frame) * 0.01,
			);
			tops.push(messaging.stream_preview_hover.map(|(_, rect)| rect.top()));
		}
		assert!(tops[1].is_some(), "hovering near the bottom opens the card");
		assert!(
			tops[1..].iter().all(|top| *top == tops[1]),
			"the card must not move after its first visible frame: {tops:?}"
		);
	}

	#[test]
	fn stream_preview_cards_stay_open_with_two_streamers_in_one_channel() {
		let participant = |user| RosterEntry {
			guild: Id(10),
			channel: Id(25),
			participant: client_core::voice::Participant {
				user,
				muted: false,
				deafened: false,
				server_muted: false,
				server_deafened: false,
				video: false,
				streaming: true,
			},
			member: None,
		};
		let mut state = test_support::demo_state();
		state.voice.roster = vec![participant(Id(2)), participant(Id(3))];
		let mut messaging = MessagingUi::default();
		let ctx = egui::Context::default();
		fn render(
			ctx: &egui::Context,
			messaging: &mut MessagingUi,
			state: &State,
			pointer: egui::Pos2,
			time: f64,
		) {
			ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(640.0, 800.0),
					)),
					events: vec![egui::Event::PointerMoved(pointer)],
					time: Some(time),
					..Default::default()
				},
				|ui| {
					ui.set_width(190.0);
					ui.add_space(300.0);
					for entry in &state.voice.roster {
						messaging.voice_participant(ui, state, entry);
					}
				},
			)
			.drop_without_applying_deltas();
		}
		let first = (Id(10), Id(25), Id(2));
		let second = (Id(10), Id(25), Id(3));
		render(&ctx, &mut messaging, &state, egui::pos2(20.0, 317.0), 0.0);
		render(&ctx, &mut messaging, &state, egui::pos2(20.0, 317.0), 0.01);
		assert_eq!(
			messaging.stream_preview_hover.map(|(target, _)| target),
			Some(first),
			"the first card owns the hover after its row"
		);
		// Move into the first card without crossing the second row.
		render(&ctx, &mut messaging, &state, egui::pos2(210.0, 310.0), 0.02);
		assert_eq!(
			messaging.stream_preview_hover.map(|(target, _)| target),
			Some(first),
			"the second streaming row must not clear the open card's hover"
		);
		// Switching to the second row and then into its card still works.
		render(&ctx, &mut messaging, &state, egui::pos2(20.0, 351.0), 0.03);
		assert_eq!(
			messaging.stream_preview_hover.map(|(target, _)| target),
			Some(second)
		);
		render(&ctx, &mut messaging, &state, egui::pos2(210.0, 344.0), 0.04);
		assert_eq!(
			messaging.stream_preview_hover.map(|(target, _)| target),
			Some(second),
			"the second card stays open once the pointer enters it"
		);
	}

	#[test]
	fn live_stream_section_shows_only_this_devices_capturing_share_in_the_active_call() {
		let mut state = test_support::voice_demo_state();
		state.demo = false;
		let call = state.voice.active.as_ref().unwrap();
		let context = (state.generation, call.channel, call.request);
		let mut messaging = MessagingUi::default();
		messaging.screen.context = Some(context);
		messaging.screen.busy = true;
		messaging.screen.sharing = true;
		messaging.screen.started = Some(crate::screen::LiveShare {
			title: None,
			height: 720,
			fps: 60,
		});
		let ctx = egui::Context::default();
		let drawn = |messaging: &mut MessagingUi| {
			let mut shown = false;
			ctx.run_ui(egui::RawInput::default(), |ui| {
				shown = messaging.voice_stream_section(ui, &state);
			})
			.textures_delta
			.clear();
			shown
		};
		assert!(drawn(&mut messaging));
		// Capture has not produced a frame yet, e.g. the system picker is still open.
		messaging.screen.sharing = false;
		assert!(!drawn(&mut messaging));
		messaging.screen.sharing = true;
		// A share left over from an earlier call never labels this one.
		messaging.screen.context = Some((context.0, context.1, context.2 + 1));
		assert!(!drawn(&mut messaging));
		messaging.screen.context = Some(context);
		messaging.screen.busy = false;
		assert!(!drawn(&mut messaging));
	}

	#[test]
	fn stream_preview_watch_clears_rejected_and_completed_intents() {
		for phase in [Phase::Connected, Phase::Waiting] {
			for present in [false, true] {
				let mut state = test_support::voice_demo_state();
				// Watching from the sidebar while another conversation is open.
				state.selected = Some(Id(20));
				let call = state.voice.active.as_mut().unwrap();
				call.phase = phase;
				if !present {
					call.participants
						.retain(|participant| participant.user != Id(3));
				}
				let mut messaging = MessagingUi {
					stream_preview_watch: Some((Id(25), Id(3))),
					..Default::default()
				};
				let mut commands = vec![];
				messaging.apply_stream_preview_watch(&mut state, &mut commands);
				assert!(messaging.stream_preview_watch.is_none());
				assert_eq!(
					state.voice.active.as_ref().unwrap().watching,
					if present { vec![Id(3)] } else { vec![] }
				);
				assert_eq!(
					state.selected,
					Some(if present { Id(25) } else { Id(20) }),
					"a successful watch opens its stage; a rejected one leaves navigation alone"
				);
				assert_eq!(
					messaging.voice_focus,
					present.then_some(StageFocus::Stream(Id(3)))
				);
				if !present {
					assert!(commands.is_empty());
					assert_eq!(
						state.status,
						"This stream is not available in the connected voice channel"
					);
				} else {
					state.status = "";
					state.selected = Some(Id(20));
					messaging.voice_focus = None;
					messaging.stream_preview_watch = Some((Id(25), Id(3)));
					messaging.apply_stream_preview_watch(&mut state, &mut commands);
					assert!(messaging.stream_preview_watch.is_none());
					assert!(state.status.is_empty());
					assert_eq!(state.selected, Some(Id(25)));
					assert_eq!(messaging.voice_focus, Some(StageFocus::Stream(Id(3))));
				}
			}
		}
	}

	#[test]
	fn viewing_an_incoming_call_never_answers_and_preview_cannot_call() {
		let mut state = State {
			demo: true,
			selected: Some(Id(1)),
			auth: AuthState::Authenticated,
			gateway_connected: true,
			channels: vec![model::Channel {
				user_limit: None,
				slowmode: 0,
				topic: None,
				owner_id: None,
				nsfw: false,
				last_message: None,
				id: Id(1),
				guild: None,
				parent_id: None,
				position: 0,
				name: "Synthetic DM".into(),
				kind: 1,
				recipients: vec![model::User {
					id: Id(2),
					name: "Synthetic peer".into(),
					avatar: None,
					webhook: false,
					kind: Default::default(),
					discriminator: 0,
					primary_guild: None,
					cosmetics: None,
				}],
				member_list_id: None,
				tags: None,
				message_count: None,
				icon: None,
			}],
			..Default::default()
		};
		state.voice.incoming = Some(Id(1));
		let mut messaging = MessagingUi {
			voice_available: true,
			..Default::default()
		};
		let context = egui::Context::default();
		let output = context.run_ui(Default::default(), |ui| {
			let commands = messaging.show(ui, &mut state);
			assert!(
				commands
					.iter()
					.all(|command| !matches!(command, Command::Voice(_)))
			);
		});
		output.drop_without_applying_deltas();
		assert!(state.voice.active.is_none());
		assert_eq!(state.voice.incoming, Some(Id(1)));
		assert!(messaging.call_unavailable(&state, Id(1)).is_some());
		state.demo = false;
		let output = context.run_ui(Default::default(), |ui| {
			let commands = messaging.show(ui, &mut state);
			assert!(
				commands
					.iter()
					.all(|command| !matches!(command, Command::Voice(_)))
			);
		});
		output.drop_without_applying_deltas();
		assert!(
			state.voice.active.is_none(),
			"Incoming calls require an explicit answer"
		);
		messaging.voice_available = false;
		assert!(
			messaging
				.call_unavailable(&state, Id(1))
				.unwrap()
				.contains("Voice is unavailable")
		);
		messaging.voice_available = true;
		assert!(messaging.call_unavailable(&state, Id(1)).is_none());
	}

	#[test]
	fn live_badge_expands_to_fit_multilingual_label() {
		let prev_lang = crate::i18n::current();
		crate::i18n::set_current(crate::i18n::Language::Spanish);
		let ctx = egui::Context::default();
		let text = crate::i18n::translate("voice-live-badge-live");
		let font_id = egui::FontId::new(9.0, design::medium_family(&ctx));
		let mut expected_width = 0.0;
		let output = ctx.run_ui(Default::default(), |ui| {
			let galley =
				ui.painter()
					.layout_no_wrap(text.clone(), font_id.clone(), egui::Color32::WHITE);
			expected_width = (galley.size().x + 8.0).max(32.0);
		});
		output.drop_without_applying_deltas();
		assert!(expected_width > 32.0);
		let mut badge_width = 0.0;
		let output = ctx.run_ui(Default::default(), |ui| {
			live_badge(ui);
			badge_width = ui.min_rect().width();
		});
		output.drop_without_applying_deltas();
		assert_eq!(badge_width, expected_width);
		crate::i18n::set_current(prev_lang);
	}

	#[test]
	fn inaccessible_voice_channels_use_a_lock_instead_of_the_speaker() {
		use model::permissions as p;
		let mut state = test_support::voice_demo_state();
		let channel = state.channel(Id(26)).unwrap().clone();
		// An unknown permission is not a denial: the speaker stays.
		let known = std::mem::take(&mut state.permissions);
		assert_eq!(state.permission(channel.id, p::CONNECT), None);
		assert!(!voice_channel_locked(&state, &channel));
		state.permissions = known;
		let guild = Id(10);
		let metadata = state.permissions.guilds.get_mut(&guild).unwrap();
		metadata.owner = Some(Id(99));
		metadata
			.roles
			.as_mut()
			.unwrap()
			.iter_mut()
			.find(|role| role.id == guild)
			.unwrap()
			.bits = p::VIEW_CHANNEL | p::CONNECT;
		state.permissions.channels.insert(
			channel.id,
			p::Channel {
				id: channel.id,
				guild,
				overwrites: Some(vec![]),
			},
		);
		state.permissions.clear_cache();
		assert!(!voice_channel_locked(&state, &channel));
		state
			.permissions
			.channels
			.get_mut(&channel.id)
			.unwrap()
			.overwrites = Some(vec![p::Overwrite {
			id: guild,
			kind: 0,
			allow: 0,
			deny: p::CONNECT,
		}]);
		state.permissions.clear_cache();
		assert!(voice_channel_locked(&state, &channel));
	}

	#[test]
	fn locked_voice_row_paints_the_lock_without_the_corner_badge() {
		use model::permissions as p;
		let mut state = test_support::voice_demo_state();
		let channel = state.channel(Id(26)).unwrap().clone();
		let guild = Id(10);
		let member = state.user.as_ref().unwrap().id;
		let metadata = state.permissions.guilds.get_mut(&guild).unwrap();
		metadata.owner = Some(Id(99));
		metadata
			.roles
			.as_mut()
			.unwrap()
			.iter_mut()
			.find(|role| role.id == guild)
			.unwrap()
			.bits = p::VIEW_CHANNEL | p::CONNECT;
		state.permissions.channels.insert(
			channel.id,
			p::Channel {
				id: channel.id,
				guild,
				overwrites: Some(vec![]),
			},
		);
		state.permissions.clear_cache();

		// Capture the atlas UV of each glyph by painting it on its own.
		let icon_uv = |icon: crate::icons::Icon| {
			let ctx = egui::Context::default();
			let output = ctx.run_ui(Default::default(), |ui| {
				crate::icons::paint(
					ui.painter(),
					icon,
					egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(20.0, 20.0)),
					egui::Color32::WHITE,
				);
			});
			let uv = output
				.shapes
				.iter()
				.find_map(|shape| match &shape.shape {
					egui::Shape::Mesh(mesh) => Some(mesh.vertices[0].uv),
					_ => None,
				})
				.expect("reference icon mesh");
			output.drop_without_applying_deltas();
			uv
		};
		let lock_uv = icon_uv(crate::icons::Icon::Lock);
		let speaker_uv = icon_uv(crate::icons::Icon::Speaker);
		// Both lock sizes share one atlas UV, so keep each mesh's bounds with it.
		let row_meshes = |state: &State| {
			let ctx = egui::Context::default();
			let mut view = MessagingUi::default();
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(280.0, 40.0),
					)),
					..Default::default()
				},
				|ui| {
					view.voice_channel_button(ui, state, &channel, false, false);
				},
			);
			let meshes: Vec<_> = output
				.shapes
				.iter()
				.filter_map(|shape| match &shape.shape {
					egui::Shape::Mesh(mesh) => Some((mesh.vertices[0].uv, mesh.calc_bounds())),
					_ => None,
				})
				.collect();
			output.drop_without_applying_deltas();
			meshes
		};

		let allowed = row_meshes(&state);
		let speaker = allowed
			.iter()
			.find(|(uv, _)| *uv == speaker_uv)
			.expect("allowed row keeps the speaker");
		assert!(
			!allowed.iter().any(|(uv, _)| *uv == lock_uv),
			"allowed row has no lock"
		);

		// Deny both to @everyone so the row qualifies for the corner badge, then give
		// this member VIEW_CHANNEL back so the row stays viewable but CONNECT stays denied.
		state
			.permissions
			.channels
			.get_mut(&channel.id)
			.unwrap()
			.overwrites = Some(vec![
			p::Overwrite {
				id: guild,
				kind: 0,
				allow: 0,
				deny: p::VIEW_CHANNEL | p::CONNECT,
			},
			p::Overwrite {
				id: member,
				kind: 1,
				allow: p::VIEW_CHANNEL,
				deny: 0,
			},
		]);
		state.permissions.clear_cache();
		let access = state.channel_access(channel.id);
		assert!(
			access.limited() && !access.hidden() && voice_channel_locked(&state, &channel),
			"the denied fixture must be limited, viewable and locked"
		);
		let denied = row_meshes(&state);
		let locks: Vec<_> = denied.iter().filter(|(uv, _)| *uv == lock_uv).collect();
		assert_eq!(
			locks.len(),
			1,
			"the corner lock is suppressed under the full lock"
		);
		assert!(
			!denied.iter().any(|(uv, _)| *uv == speaker_uv),
			"denied row drops the speaker"
		);
		let lock = locks[0].1;
		let size_gap = (lock.width() - speaker.1.width())
			.abs()
			.max((lock.height() - speaker.1.height()).abs());
		let center_gap = (lock.center().x - speaker.1.center().x)
			.abs()
			.max((lock.center().y - speaker.1.center().y).abs());
		assert!(
			size_gap < 1.0 && center_gap < 1.0,
			"the lock must fill the speaker slot: {lock:?} vs {:?}",
			speaker.1
		);
	}

	#[test]
	fn voice_focus_escape_yields_to_overlays_and_consumes_when_clear() {
		let escape_event = || egui::Event::Key {
			key: egui::Key::Escape,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: egui::Modifiers::NONE,
		};

		let ctx = egui::Context::default();
		crate::design::apply(&ctx);
		let mut state = test_support::voice_demo_state();
		let channel = Id(25);
		state.selected = Some(channel);
		state.voice.active.as_mut().unwrap().watching = vec![Id(3)];
		let target_focus = StageFocus::Stream(Id(3));
		let mut view = MessagingUi {
			voice_available: true,
			voice_focus: Some(target_focus),
			..Default::default()
		};
		let mut commands = Vec::new();
		let run = |events: Vec<egui::Event>, body: &mut dyn FnMut(&mut egui::Ui)| {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(960.0, 640.0),
					)),
					focused: true,
					events,
					..Default::default()
				},
				body,
			);
			output.drop_without_applying_deltas();
		};

		// 1. Open popup: Escape closes the popup while keeping voice_focus.
		let popup_id = egui::Id::unique("voice-stage-test-popup");
		run(vec![], &mut |ui| {
			let anchor = ui.allocate_response(egui::vec2(24.0, 24.0), egui::Sense::click());
			egui::Popup::open_id(ui.ctx(), popup_id);
			view.voice_channel(ui, &mut state, channel, &mut commands);
			egui::Popup::from_response(&anchor).id(popup_id).show(|ui| {
				ui.label("Stage menu");
			});
		});
		assert!(egui::Popup::is_any_open(&ctx));
		run(vec![escape_event()], &mut |ui| {
			let anchor = ui.allocate_response(egui::vec2(24.0, 24.0), egui::Sense::click());
			view.voice_channel(ui, &mut state, channel, &mut commands);
			egui::Popup::from_response(&anchor).id(popup_id).show(|ui| {
				ui.label("Stage menu");
			});
		});
		assert_eq!(
			view.voice_focus,
			Some(target_focus),
			"Escape must not exit voice_focus while a popup is open"
		);
		assert!(
			!egui::Popup::is_any_open(&ctx),
			"Escape must stay available so the popup closes"
		);

		// 2. Open modal: Escape reaches the modal while keeping voice_focus.
		let modal_id = egui::Id::unique("voice-stage-test-modal");
		run(vec![], &mut |ui| {
			view.voice_channel(ui, &mut state, channel, &mut commands);
			egui::Modal::new(modal_id).show(ui.ctx(), |ui| {
				ui.label("Foreground modal");
			});
		});
		assert!(ctx.memory(|m| m.top_modal_layer().is_some()));
		let mut modal_closed = false;
		run(vec![escape_event()], &mut |ui| {
			view.voice_channel(ui, &mut state, channel, &mut commands);
			let modal = egui::Modal::new(modal_id).show(ui.ctx(), |ui| {
				ui.label("Foreground modal");
			});
			modal_closed = modal.should_close();
		});
		assert_eq!(
			view.voice_focus,
			Some(target_focus),
			"Escape must not exit voice_focus while a modal is open"
		);
		assert!(
			modal_closed,
			"Escape must remain unconsumed for the foreground modal"
		);
		// Settle modal removal.
		run(vec![], &mut |ui| {
			view.voice_channel(ui, &mut state, channel, &mut commands);
		});
		assert!(ctx.memory(|m| m.top_modal_layer().is_none()));

		// 3. Disabled parent UI (e.g. settings open): voice_focus stays and Escape stays unconsumed.
		let mut escape_remaining = false;
		run(vec![escape_event()], &mut |ui| {
			ui.disable();
			view.voice_channel(ui, &mut state, channel, &mut commands);
			escape_remaining = ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
		});
		assert_eq!(view.voice_focus, Some(target_focus));
		assert!(
			escape_remaining,
			"disabled voice stage must not consume Escape"
		);

		// 4. With no overlay active, Escape exits voice_focus and consumes Key::Escape.
		let mut escape_remaining = true;
		let mut escape_consumable = true;
		run(vec![escape_event()], &mut |ui| {
			view.voice_channel(ui, &mut state, channel, &mut commands);
			escape_remaining = ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
			escape_consumable = ui
				.ctx()
				.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
		});
		assert_eq!(
			view.voice_focus, None,
			"Escape must exit voice_focus when no modal or popup is open"
		);
		assert!(
			!escape_remaining && !escape_consumable,
			"exiting voice_focus on Escape must consume Key::Escape"
		);

		// 5. Full MessagingUi frame: dismissing a profile popout keeps voice_focus,
		//    then the next Escape exits voice_focus.
		let full_ctx = egui::Context::default();
		crate::design::apply(&full_ctx);
		let mut full_state = test_support::voice_demo_state();
		full_state.selected = Some(channel);
		full_state.voice.active.as_mut().unwrap().watching = vec![Id(3)];
		let user = full_state.user.clone().expect("voice demo state has user");
		let mut full_view = MessagingUi {
			voice_available: true,
			voice_focus: Some(target_focus),
			navigation_channel: Some(channel),
			guild: Some(Id(10)),
			..Default::default()
		};
		let run_view = |view: &mut MessagingUi, state: &mut State, events: Vec<egui::Event>| {
			let output = full_ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(1280.0, 900.0),
					)),
					focused: true,
					events,
					..Default::default()
				},
				|ui| {
					view.show(ui, state);
				},
			);
			output.drop_without_applying_deltas();
		};
		run_view(&mut full_view, &mut full_state, vec![]);
		full_view.profile.command_open(user);
		run_view(&mut full_view, &mut full_state, vec![]);
		assert!(full_view.profile.open_user().is_some());
		assert_eq!(full_view.voice_focus, Some(target_focus));

		run_view(&mut full_view, &mut full_state, vec![escape_event()]);
		assert!(
			full_view.profile.open_user().is_none(),
			"Escape must dismiss the foreground profile popout"
		);
		assert_eq!(
			full_view.voice_focus,
			Some(target_focus),
			"dismissing the profile popout must not also exit voice_focus"
		);

		run_view(&mut full_view, &mut full_state, vec![escape_event()]);
		assert_eq!(
			full_view.voice_focus, None,
			"next Escape exits voice_focus once the profile popout is closed"
		);
	}

	#[test]
	fn voice_popout_lifecycle_reattach_always_on_top_and_call_end() {
		let ctx = egui::Context::default();
		crate::design::apply(&ctx);
		let mut state = test_support::voice_demo_state();
		let channel = Id(25);
		state.selected = Some(channel);
		state.voice.active.as_mut().unwrap().watching = vec![Id(3)];

		let mut view = MessagingUi {
			voice_available: true,
			voice_open_streams_in_popout: true,
			..Default::default()
		};
		let mut commands = Vec::new();
		let run = |events: Vec<egui::Event>, body: &mut dyn FnMut(&mut egui::Ui)| {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(1100.0, 720.0),
					)),
					focused: true,
					events,
					..Default::default()
				},
				body,
			);
			let shapes = output.shapes.clone();
			output.drop_without_applying_deltas();
			shapes
		};
		let click = |pos: egui::Pos2| {
			vec![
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
			]
		};
		fn find_in_shape(shape: &egui::Shape, needle: &str) -> Option<egui::Rect> {
			match shape {
				egui::Shape::Text(text) if text.galley.text().contains(needle) => {
					Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
				}
				egui::Shape::Vec(children) => children
					.iter()
					.find_map(|child| find_in_shape(child, needle)),
				_ => None,
			}
		}
		let find_text =
			|shapes: &[egui::epaint::ClippedShape], needle: &str| -> Option<egui::Rect> {
				shapes
					.iter()
					.find_map(|clipped| find_in_shape(&clipped.shape, needle))
			};

		// 1. Detach into pop-out: main window shows the detached banner + Bring Back button.
		view.open_voice_popout();
		assert!(view.is_voice_popped_out(&state, channel));
		let banner_shapes = run(vec![], &mut |ui| {
			view.voice_channel(ui, &mut state, channel, &mut commands);
		});
		assert!(
			find_text(&banner_shapes, "Voice & stream detached in pop-out window").is_some(),
			"detached banner must replace the inline voice stage while popped out"
		);
		assert!(
			find_text(&banner_shapes, "Bring Back").is_some(),
			"Bring Back button must appear in the detached banner"
		);

		// 2. Render pop-out viewport (embedded fallback in headless egui): Always on Top toggles
		//    and Re-attach restores inline stage without disconnecting the call.
		let _ = run(vec![], &mut |ui| {
			view.show_voice_popout(ui.ctx(), &mut state, &mut commands);
		});
		let popout_shapes = run(vec![], &mut |ui| {
			view.show_voice_popout(ui.ctx(), &mut state, &mut commands);
		});
		let pin_rect = find_text(&popout_shapes, "Always on Top")
			.expect("Always on Top toggle must render in pop-out header");
		let reattach_rect = find_text(&popout_shapes, "Re-attach")
			.expect("Re-attach button must render in pop-out header");
		assert!(!view.voice_popout_always_on_top);
		run(click(pin_rect.center()), &mut |ui| {
			view.show_voice_popout(ui.ctx(), &mut state, &mut commands);
		});
		assert!(
			view.voice_popout_always_on_top,
			"clicking Always on Top must toggle pin state"
		);
		run(click(reattach_rect.center()), &mut |ui| {
			view.show_voice_popout(ui.ctx(), &mut state, &mut commands);
		});
		assert!(
			!view.voice_popout_open,
			"clicking Re-attach must restore inline stage"
		);
		assert!(
			state.voice.active.is_some() && commands.is_empty(),
			"re-attaching must never hang up the active call"
		);

		// 3. Re-open pop-out, then click Bring Back in main window banner.
		view.open_voice_popout();
		let banner_shapes = run(vec![], &mut |ui| {
			view.voice_channel(ui, &mut state, channel, &mut commands);
		});
		let bring_back = find_text(&banner_shapes, "Bring Back")
			.expect("Bring Back button must appear after re-opening pop-out");
		run(click(bring_back.center()), &mut |ui| {
			view.voice_channel(ui, &mut state, channel, &mut commands);
		});
		assert!(
			!view.voice_popout_open,
			"clicking Bring Back in main window banner must re-attach"
		);
		assert!(state.voice.active.is_some());

		// 4. Call ending automatically closes the pop-out and clears per-stream mutes; logout
		//    closes pop-out while preserving the device-level OpenStreamsInPopout preference.
		view.open_voice_popout();
		view.voice_stream_muted_ids.insert(Id(3));
		state.voice.active = None;
		view.sync_voice_popout_state(&state);
		assert!(
			!view.voice_popout_open,
			"ending the call must close the pop-out window"
		);
		assert!(
			view.voice_stream_muted_ids.is_empty(),
			"ending the call must clear per-stream muted IDs"
		);

		view.voice_popout_open = true;
		view.clear();
		assert!(
			!view.voice_popout_open,
			"logging out must close the pop-out window"
		);
		assert!(
			view.voice_open_streams_in_popout,
			"device-level OpenStreamsInPopout preference must survive account clear"
		);
	}

	#[test]
	fn voice_pip_visibility_rules_and_corner_snapping() {
		fn shape_contains_text(shape: &egui::Shape, needle: &str) -> bool {
			match shape {
				egui::Shape::Text(text) => text.galley.text().contains(needle),
				egui::Shape::Vec(children) => children
					.iter()
					.any(|child| shape_contains_text(child, needle)),
				_ => false,
			}
		}
		let ctx = egui::Context::default();
		crate::design::apply(&ctx);
		let mut state = test_support::voice_demo_state();
		let voice_channel = Id(25);
		let text_channel = Id(20);
		let channel_name = state
			.channel(voice_channel)
			.map_or("Voice call", |c| c.name.as_str())
			.to_owned();
		let mut view = MessagingUi {
			voice_available: true,
			..Default::default()
		};

		// Hidden while viewing the active voice channel itself.
		state.selected = Some(voice_channel);
		assert!(!view.should_show_voice_pip(&state));

		// Visible once the user navigates away to a different text channel.
		state.selected = Some(text_channel);
		assert!(view.should_show_voice_pip(&state));

		// Hidden while detached into the OS pop-out window.
		view.open_voice_popout();
		assert!(!view.should_show_voice_pip(&state));
		view.close_voice_popout();
		assert!(view.should_show_voice_pip(&state));

		// Headless render of the PiP card while on another text channel succeeds and stays active.
		let mut commands = Vec::new();
		for _ in 0..2 {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(1024.0, 680.0),
					)),
					focused: true,
					..Default::default()
				},
				|ui| {
					view.show_voice_pip(ui.ctx(), &mut state, &mut commands);
				},
			);
			output.drop_without_applying_deltas();
		}
		let output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(1024.0, 680.0),
				)),
				focused: true,
				..Default::default()
			},
			|ui| {
				view.show_voice_pip(ui.ctx(), &mut state, &mut commands);
			},
		);
		let has_pip_title = output
			.shapes
			.iter()
			.any(|clipped| shape_contains_text(&clipped.shape, &channel_name));
		output.drop_without_applying_deltas();
		assert!(
			has_pip_title,
			"PiP card should render active voice channel name {channel_name:?}"
		);

		// Dismissing hides PiP for the current call request, and a new call request clears dismissal.
		let call = state.voice.active.as_ref().unwrap();
		view.voice_pip_dismissed_call = Some((call.channel, call.request));
		assert!(!view.should_show_voice_pip(&state));
		state.voice.active.as_mut().unwrap().request += 1;
		view.sync_voice_popout_state(&state);
		assert!(view.should_show_voice_pip(&state));

		// 4-corner nearest snap math.
		let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 800.0));
		assert_eq!(
			PipCorner::nearest(screen, egui::pos2(100.0, 100.0)),
			PipCorner::TopLeft
		);
		assert_eq!(
			PipCorner::nearest(screen, egui::pos2(900.0, 100.0)),
			PipCorner::TopRight
		);
		assert_eq!(
			PipCorner::nearest(screen, egui::pos2(100.0, 700.0)),
			PipCorner::BottomLeft
		);
		assert_eq!(
			PipCorner::nearest(screen, egui::pos2(900.0, 700.0)),
			PipCorner::BottomRight
		);
	}

	#[test]
	fn open_streams_in_popout_preference_controls_auto_detach_on_watch() {
		// Disabled by default: watching a stream keeps stage inline.
		let mut state = test_support::voice_demo_state();
		state.voice.active.as_mut().unwrap().phase = Phase::Connected;
		let mut view = MessagingUi {
			watch_request: Some(WatchRequest::Start(Id(3))),
			..Default::default()
		};
		view.apply_watch_request(&mut state);
		assert_eq!(state.voice.active.as_ref().unwrap().watching, vec![Id(3)]);
		assert_eq!(view.voice_focus, Some(StageFocus::Stream(Id(3))));
		assert!(
			!view.voice_popout_open,
			"watching must stay inline when OpenStreamsInPopout is disabled"
		);
		// Watching a second stream automatically switches from single focus to multi-stream grid.
		if let Some(call) = state.voice.active.as_mut() {
			call.participants.push(Participant {
				user: Id(4),
				muted: false,
				deafened: false,
				server_muted: false,
				server_deafened: false,
				video: false,
				streaming: true,
			});
		}
		view.watch_request = Some(WatchRequest::Start(Id(4)));
		view.apply_watch_request(&mut state);
		assert_eq!(
			state.voice.active.as_ref().unwrap().watching,
			vec![Id(3), Id(4)]
		);
		assert_eq!(
			view.voice_focus, None,
			"watching a second stream must switch to the multi-stream grid"
		);
		view.watch_request = Some(WatchRequest::Stop(Id(3)));
		view.apply_watch_request(&mut state);
		assert_eq!(state.voice.active.as_ref().unwrap().watching, vec![Id(4)]);

		// Enabled: watching via tile request automatically opens the pop-out window.
		let mut state = test_support::voice_demo_state();
		state.voice.active.as_mut().unwrap().phase = Phase::Connected;
		let mut view = MessagingUi {
			voice_open_streams_in_popout: true,
			..Default::default()
		};
		view.watch_request = Some(WatchRequest::Start(Id(3)));
		view.apply_watch_request(&mut state);
		assert!(
			view.voice_popout_open,
			"watching must auto-open pop-out when OpenStreamsInPopout is enabled"
		);

		// Enabled: watching via sidebar preview while reading another channel keeps main channel
		// selected and opens the pop-out window.
		let mut state = test_support::voice_demo_state();
		state.selected = Some(Id(20));
		state.voice.active.as_mut().unwrap().phase = Phase::Connected;
		let mut view = MessagingUi {
			voice_open_streams_in_popout: true,
			stream_preview_watch: Some((Id(25), Id(3))),
			..Default::default()
		};
		let mut commands = Vec::new();
		view.apply_stream_preview_watch(&mut state, &mut commands);
		assert!(view.voice_popout_open);
		assert_eq!(
			state.selected,
			Some(Id(20)),
			"auto-popout from sidebar preview should leave the user on their text channel"
		);
	}

	#[test]
	fn voice_channel_log_ring_buffer_cap_and_state_tracking() {
		let mut log = VoiceChannelLogState::default();
		for i in 0..250 {
			log.push_entry(VoiceLogEntry {
				timestamp: format!("12:00:{:02}", i % 60),
				user_name: format!("User{i}"),
				channel_name: "General".into(),
				kind: VoiceLogKind::Joined,
			});
		}
		assert_eq!(log.entries.len(), MAX_VOICE_LOG_ENTRIES);
		assert_eq!(log.entries.front().unwrap().user_name, "User50");
		assert_eq!(log.entries.back().unwrap().user_name, "User249");
		log.clear();
		assert!(log.entries.is_empty());

		// Live state diffing: join, mute toggle, participant leave.
		let mut state = test_support::voice_demo_state();
		state.voice.active.as_mut().unwrap().phase = Phase::Connected;
		let mut view = MessagingUi::default();
		let mut cfg = model::PowerModulesConfig::default();
		cfg.set_enabled(model::PowerModuleId::VoiceChannelLog, true);
		view.set_power_modules(cfg);

		view.record_voice_channel_log(&state);
		assert_eq!(view.voice_channel_log.entries.len(), 1);
		assert_eq!(view.voice_channel_log.entries[0].kind, VoiceLogKind::Joined);

		// Toggle mute on an existing remote participant in the active call.
		let active_channel = state.voice.active.as_ref().unwrap().channel;
		let target_id = state
			.voice
			.roster
			.iter()
			.find(|e| {
				e.channel == active_channel
					&& state
						.user
						.as_ref()
						.is_none_or(|u| u.id != e.participant.user)
			})
			.map(|e| e.participant.user)
			.expect("remote participant in demo call");
		let before_muted = state
			.voice
			.roster
			.iter()
			.find(|e| e.channel == active_channel && e.participant.user == target_id)
			.unwrap()
			.participant
			.muted;
		for entry in &mut state.voice.roster {
			if entry.channel == active_channel && entry.participant.user == target_id {
				entry.participant.muted = !before_muted;
			}
		}
		view.record_voice_channel_log(&state);
		assert_eq!(
			view.voice_channel_log.entries.back().unwrap().kind,
			if before_muted {
				VoiceLogKind::Unmuted
			} else {
				VoiceLogKind::Muted
			}
		);

		// Remove that participant from the call roster -> Left event.
		state
			.voice
			.roster
			.retain(|e| !(e.channel == active_channel && e.participant.user == target_id));
		if let Some(call) = state.voice.active.as_mut() {
			call.participants.retain(|p| p.user != target_id);
		}
		view.record_voice_channel_log(&state);
		assert_eq!(
			view.voice_channel_log.entries.back().unwrap().kind,
			VoiceLogKind::Left
		);
	}

	#[test]
	fn volume_booster_respects_config_ceiling_and_200_default() {
		let mut view = MessagingUi::default();
		// Disabled by default: ceiling is 200%, and stored 400% clamps to 200% for the mixer.
		assert_eq!(view.user_volume_max_percent(), 200);
		view.set_voice_user_volume(Id(7), 400);
		assert!(view.voice_user_volumes().contains(&(7, 200)));

		// Enable VolumeBooster with 350% ceiling: mixer receives 350%.
		let mut cfg = model::PowerModulesConfig::default();
		cfg.set_enabled(model::PowerModuleId::VolumeBooster, true);
		cfg.volume_booster_max_percent = 350;
		view.set_power_modules(cfg.clone());
		assert_eq!(view.user_volume_max_percent(), 350);
		assert!(view.voice_user_volumes().contains(&(7, 350)));

		// Raise ceiling to 500%: full 400% boost reaches mixer, and >500% clamps at 500%.
		cfg.volume_booster_max_percent = 500;
		view.set_power_modules(cfg);
		assert_eq!(view.user_volume_max_percent(), 500);
		assert!(view.voice_user_volumes().contains(&(7, 400)));
		view.set_voice_user_volume(Id(9), 999);
		assert!(view.voice_user_volumes().contains(&(9, 500)));
	}

	#[test]
	fn hide_non_video_filters_audio_only_tiles_only_when_video_tiles_exist() {
		let mut state = test_support::voice_demo_state();
		let channel = state.voice.active.as_ref().unwrap().channel;
		state.voice.active.as_mut().unwrap().phase = Phase::Connected;
		state.voice.active.as_mut().unwrap().camera = false;
		state.voice.active.as_mut().unwrap().watching.clear();
		for entry in &mut state.voice.roster {
			if entry.channel == channel {
				entry.participant.video = false;
				entry.participant.streaming = false;
			}
		}
		if let Some(call) = state.voice.active.as_mut() {
			for p in &mut call.participants {
				p.video = false;
				p.streaming = false;
			}
		}
		let entries = stage_participants(&state, channel);
		assert!(entries.len() >= 2, "expected multiple demo participants");

		let mut view = MessagingUi::default();
		view.voice_stage.hide_non_video = true;

		// No video or streams active: audio-only tiles must NOT be hidden.
		let (visible, hidden, self_hidden) = view.visible_stage_tiles(&state, channel, &entries);
		assert_eq!(hidden, 0);
		assert!(!self_hidden);
		assert_eq!(visible.len(), entries.len());

		// Turn on camera for one remote participant -> non-video tiles are filtered out.
		let remote_id = entries
			.iter()
			.find(|e| {
				state
					.user
					.as_ref()
					.is_none_or(|u| u.id != e.participant.user)
			})
			.unwrap()
			.participant
			.user;
		let other_id = entries
			.iter()
			.find(|e| e.participant.user != remote_id)
			.unwrap()
			.participant
			.user;
		for entry in &mut state.voice.roster {
			if entry.channel == channel && entry.participant.user == remote_id {
				entry.participant.video = true;
			}
		}
		let entries_with_video = stage_participants(&state, channel);
		let (visible, hidden, _) = view.visible_stage_tiles(&state, channel, &entries_with_video);
		assert_eq!(visible.len(), 1);
		assert_eq!(hidden, entries_with_video.len() - 1);
		assert_eq!(visible[0].focus(), StageFocus::Participant(remote_id));

		// Pinning an audio-only participant keeps them visible even when Hide Non-Video is on.
		view.voice_stage
			.toggle_pin(StageFocus::Participant(other_id));
		let (visible_pinned, hidden_pinned, _) =
			view.visible_stage_tiles(&state, channel, &entries_with_video);
		assert_eq!(visible_pinned.len(), 2);
		assert_eq!(hidden_pinned, entries_with_video.len() - 2);

		// Logout clears session stage view state cleanly.
		view.clear();
		assert_eq!(view.voice_stage, StageViewState::default());
	}

	#[test]
	fn video_scale_mode_computes_fit_cover_and_zoom_uv_rects_with_clamped_pan() {
		let square = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 800.0));
		let hd = egui::vec2(1600.0, 900.0);

		// Fit: full [0..1] UV and letterboxed 800x450 destination rect.
		let (dest, uv) = VideoScaleMode::Fit.uv_and_rect(square, hd, egui::Vec2::ZERO, false);
		assert!((dest.width() - 800.0).abs() < 0.01);
		assert!((dest.height() - 450.0).abs() < 0.01);
		assert_eq!(
			uv,
			egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0))
		);

		// Cover: fills 800x800 container and crops horizontal UVs symmetrically to 9/16 = 0.5625.
		let (dest, uv) = VideoScaleMode::Cover.uv_and_rect(square, hd, egui::Vec2::ZERO, false);
		assert_eq!(dest, square);
		assert!((uv.width() - 0.5625).abs() < 0.001, "uv={uv:?}");
		assert!((uv.height() - 1.0).abs() < 0.001, "uv={uv:?}");
		assert!((uv.center().x - 0.5).abs() < 0.001);

		// Zoom150 / Zoom200 on matching 16:9 container shrink UV spans to 2/3 and 1/2.
		let wide = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 900.0));
		let (dest150, uv150) =
			VideoScaleMode::Zoom150.uv_and_rect(wide, hd, egui::Vec2::ZERO, false);
		assert_eq!(dest150, wide);
		assert!((uv150.width() - (2.0 / 3.0)).abs() < 0.001);
		assert!((uv150.height() - (2.0 / 3.0)).abs() < 0.001);

		// Excessive pan clamps cleanly within [0.0, 1.0].
		let (dest200, uv200) =
			VideoScaleMode::Zoom200.uv_and_rect(wide, hd, egui::vec2(5.0, -5.0), false);
		assert_eq!(dest200, wide);
		assert!((uv200.width() - 0.5).abs() < 0.001);
		assert!((uv200.height() - 0.5).abs() < 0.001);
		assert!((uv200.max.x - 1.0).abs() < 0.001);
		assert!((uv200.min.y - 0.0).abs() < 0.001);

		// Mirroring flips horizontal UV endpoints.
		let (_, mirrored_uv) = VideoScaleMode::Fit.uv_and_rect(wide, hd, egui::Vec2::ZERO, true);
		assert_eq!(mirrored_uv.min.x, 1.0);
		assert_eq!(mirrored_uv.max.x, 0.0);
	}

	#[test]
	fn hide_my_camera_preview_keeps_local_camera_active_while_hiding_self_tile() {
		let mut state = test_support::voice_demo_state();
		let channel = state.voice.active.as_ref().unwrap().channel;
		let own_id = state.user.as_ref().unwrap().id;
		state.voice.active.as_mut().unwrap().phase = Phase::Connected;
		state.voice.active.as_mut().unwrap().camera = true;

		let entries = stage_participants(&state, channel);
		assert!(
			entries.iter().any(|e| e.participant.user == own_id),
			"own participant should be in roster"
		);

		let mut view = MessagingUi::default();
		view.voice_stage.hide_self_camera_preview = true;

		let (visible, _, self_hidden) = view.visible_stage_tiles(&state, channel, &entries);
		assert!(self_hidden);
		assert!(
			state.voice.active.as_ref().unwrap().camera,
			"hiding local preview must NOT turn off camera transmission for others"
		);
		assert!(
			!visible
				.iter()
				.any(|tile| tile.focus() == StageFocus::Participant(own_id)),
			"local self-view tile must be hidden when Hide My Camera Preview is enabled"
		);

		// Disabling the toggle restores the self-view tile.
		view.voice_stage.hide_self_camera_preview = false;
		let (restored, _, self_hidden) = view.visible_stage_tiles(&state, channel, &entries);
		assert!(!self_hidden);
		assert!(
			restored
				.iter()
				.any(|tile| tile.focus() == StageFocus::Participant(own_id)),
			"self-view tile must reappear when Hide My Camera Preview is turned off"
		);
	}

	#[test]
	fn fullscreen_voice_yields_escape_to_overlays_and_keeps_toasts_incoming_and_voice_log() {
		fn collect_texts(shape: &egui::Shape, out: &mut Vec<String>) {
			match shape {
				egui::Shape::Text(text) => out.push(text.galley.job.text.clone()),
				egui::Shape::Vec(shapes) => {
					for child in shapes {
						collect_texts(child, out);
					}
				}
				_ => {}
			}
		}
		let escape_event = || egui::Event::Key {
			key: egui::Key::Escape,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: egui::Modifiers::NONE,
		};

		let ctx = egui::Context::default();
		crate::design::apply(&ctx);
		let mut state = test_support::voice_demo_state();
		state.demo = false;
		state.gateway_connected = true;
		let channel = Id(25);
		state.selected = Some(channel);
		state.voice.active.as_mut().unwrap().phase = Phase::Connected;
		state.voice.active.as_mut().unwrap().watching = vec![Id(3)];
		let incoming_dm = state
			.channels
			.iter()
			.find(|c| c.guild.is_none() && c.kind == 1)
			.map(|c| c.id)
			.expect("demo state has DM channel");
		state.voice.incoming = Some(incoming_dm);

		let mut view = MessagingUi {
			voice_available: true,
			voice_fullscreen: Some((
				StageFocus::Stream(Id(3)),
				ctx.clone(),
				false,
				egui::Id::unique("fs-origin"),
			)),
			..Default::default()
		};
		let mut cfg = model::PowerModulesConfig::default();
		cfg.set_enabled(model::PowerModuleId::VoiceChannelLog, true);
		view.set_power_modules(cfg);
		view.toasts
			.push(design::Level::Warning, "Fullscreen toast visible");
		assert!(view.is_voice_fullscreen());
		assert!(view.is_media_fullscreen());

		let mut frame_time = 0.0_f64;
		let mut run_frame = |view: &mut MessagingUi,
		                     state: &mut State,
		                     events: Vec<egui::Event>,
		                     extra: &mut dyn FnMut(&egui::Context)| {
			frame_time += 0.25;
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(1280.0, 720.0),
					)),
					time: Some(frame_time),
					focused: true,
					events,
					..Default::default()
				},
				|ui| {
					view.show(ui, state);
					extra(ui.ctx());
				},
			);
			let mut texts = Vec::new();
			for clipped in &output.shapes {
				collect_texts(&clipped.shape, &mut texts);
			}
			output.drop_without_applying_deltas();
			texts
		};

		// First frame sizes newly opened Areas (modal, toast, incoming-call card); second frame paints them.
		let _ = run_frame(&mut view, &mut state, vec![], &mut |_| {});
		let texts = run_frame(&mut view, &mut state, vec![], &mut |_| {});
		assert!(
			texts.iter().any(|t| t.contains("Fullscreen toast visible")),
			"toasts must remain visible during fullscreen voice: {texts:?}"
		);
		let dm_name = state.channel(incoming_dm).unwrap().name.clone();
		assert!(
			texts.iter().any(|t| t == &dm_name),
			"incoming call overlay must render during fullscreen voice: {texts:?}"
		);
		assert_eq!(
			view.voice_channel_log.entries.len(),
			1,
			"voice channel log must record initial join during fullscreen"
		);

		// Mutate a participant mute flag while in fullscreen -> log must observe it.
		for entry in &mut state.voice.roster {
			if entry.channel == channel && entry.participant.user == Id(3) {
				entry.participant.muted = !entry.participant.muted;
			}
		}
		let _ = run_frame(&mut view, &mut state, vec![], &mut |_| {});
		assert_eq!(
			view.voice_channel_log.entries.len(),
			2,
			"voice channel log must record state transitions during fullscreen"
		);

		// Open popup while in fullscreen: Escape closes the popup without exiting fullscreen.
		let popup_id = egui::Id::unique("fullscreen-test-popup");
		let _ = run_frame(&mut view, &mut state, vec![], &mut |ctx| {
			egui::Popup::open_id(ctx, popup_id);
			egui::Popup::new(
				popup_id,
				ctx.clone(),
				egui::pos2(100.0, 100.0),
				egui::LayerId::background(),
			)
			.show(|ui| {
				ui.label("Stream audio");
			});
		});
		assert!(egui::Popup::is_any_open(&ctx));
		let _ = run_frame(&mut view, &mut state, vec![escape_event()], &mut |ctx| {
			egui::Popup::new(
				popup_id,
				ctx.clone(),
				egui::pos2(100.0, 100.0),
				egui::LayerId::background(),
			)
			.show(|ui| {
				ui.label("Stream audio");
			});
		});
		assert!(
			view.is_voice_fullscreen(),
			"Escape while a popup is open must close the popup, not exit fullscreen"
		);
		assert!(
			!egui::Popup::is_any_open(&ctx),
			"popup should consume Escape and close"
		);

		// Pending call-switch modal in fullscreen: Escape cancels switch without exiting fullscreen.
		let mut cmds = Vec::new();
		view.request_call(&mut state, incoming_dm, false, &mut cmds);
		assert!(view.voice_switch.is_some());
		let _ = run_frame(&mut view, &mut state, vec![], &mut |_| {});
		let _ = run_frame(&mut view, &mut state, vec![escape_event()], &mut |_| {});
		assert!(
			view.voice_switch.is_none(),
			"Escape must cancel the foreground Switch-Call confirmation dialog"
		);
		assert!(
			view.is_voice_fullscreen(),
			"cancelling Switch-Call on Escape must not exit fullscreen"
		);

		// Settle modal close frame, then Escape cleanly exits fullscreen.
		let _ = run_frame(&mut view, &mut state, vec![], &mut |_| {});
		let _ = run_frame(&mut view, &mut state, vec![escape_event()], &mut |_| {});
		assert!(
			!view.is_voice_fullscreen() && !view.is_media_fullscreen(),
			"Escape when no popup or foreground modal is open must exit fullscreen"
		);
	}

	#[test]
	fn voice_mode_drains_sidebar_independent_requests_and_borrows_guild_roster() {
		let ctx = egui::Context::default();
		crate::design::apply(&ctx);
		let mut state = test_support::voice_demo_state();
		state.demo = false;
		state.auth = AuthState::Authenticated;
		state.gateway_connected = true;
		let voice_channel = Id(25);
		state.voice.active.as_mut().unwrap().phase = Phase::Connected;
		let text_channel = state
			.channels
			.iter()
			.find(|c| c.guild.is_some() && c.kind == 0)
			.map(|c| c.id)
			.expect("demo state has guild text channel");
		assert!(state.can_archive(text_channel, model::archives::Kind::Public));
		state.selected = Some(voice_channel);

		// Guild roster entries are borrowed via Cow::Borrowed rather than deep-cloned.
		let participants = stage_participants(&state, voice_channel);
		assert!(
			participants
				.iter()
				.any(|entry| matches!(entry, std::borrow::Cow::Borrowed(_))),
			"guild roster entries should borrow without cloning"
		);

		// In Voice Mode (sidebar skipped), queued archive_parent still drains in show().
		let mut view = MessagingUi {
			voice_available: true,
			voice_mode: true,
			archive_parent: Some(text_channel),
			..Default::default()
		};
		assert!(view.voice_mode_active(&state));
		let mut emitted = Vec::new();
		let output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(1280.0, 800.0),
				)),
				focused: true,
				..Default::default()
			},
			|ui| {
				emitted.extend(view.show(ui, &mut state));
			},
		);
		output.drop_without_applying_deltas();
		assert!(
			view.archive_parent.is_none(),
			"Voice Mode must still drain archive_parent when sidebar is skipped"
		);
		assert!(
			emitted.iter().any(
				|cmd| matches!(cmd, Command::Archives { parent, .. } if *parent == text_channel)
			),
			"draining archive_parent in Voice Mode must emit Command::Archives"
		);
	}
}
