//! Guild channel actions share one context menu and a session-scoped editor.
use crate::shortcuts::ShortcutView;
use crate::{design, dialog, icons, user_menu};
use client_core::{
	Command, State,
	channel_actions::{Action, CreateKind, Edit, Mute},
};
use model::{Channel, Id, Shortcut};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
	Edit,
	Duplicate,
	Create,
	CreateCategory,
	Delete,
}

const MAX_VOICE_BULK_TARGETS: usize = 100;

enum Intent {
	Read,
	Dialog(Kind),
	Write(Action),
	/// Add the channel or category to the opt-in channel list, or remove it.
	List(bool),
	/// Bulk move (`Some(target)`) or disconnect (`None`) loaded voice participants.
	VoiceBulk {
		target: Option<Id>,
	},
}

struct VoiceBulkDialog {
	guild: Id,
	source: Id,
	target: Option<Id>,
	pending_users: std::collections::VecDeque<Id>,
	total: usize,
	completed: usize,
	in_flight: bool,
	confirmed: bool,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Page {
	Overview,
	Permissions,
	Invites,
	Integrations,
}

struct Dialog {
	channel: Id,
	guild: Id,
	kind: Kind,
	create_kind: CreateKind,
	create_private: bool,
	create_roles: Vec<Id>,
	create_members: Vec<Id>,
	create_search: String,
	create_member_id: String,
	draft: Edit,
	before: Edit,
	voice_status_draft: String,
	voice_status_submitted: bool,
	sync_reloading: bool,
	loaded: bool,
	submitted: bool,
	page: Page,
	integrations: crate::server::integrations::IntegrationsUi,
	integrations_opened: bool,
	invite_options: client_core::server_actions::InviteOptions,
	invite_revoke: Option<String>,
	invite_copied: Option<(String, f64)>,
	discard: bool,
	permissions: crate::channel::permissions::PermissionsUi,
	forum: crate::forum_settings::ForumSettingsUi,
}

#[derive(Default)]
pub(crate) struct ChannelMenu {
	posts: crate::post_menu::PostMenu,
	pub invite_requested: Option<(Id, Id)>,
	/// Browse Channels was chosen for this server.
	pub browse_requested: Option<Id>,
	list_requested: Option<(Id, client_core::channel_list::Change)>,
	pub shortcut_requested: Option<crate::shortcuts::Intent>,
	pub split_requested: Option<(Id, crate::split_view::SplitKind)>,
	pub export_requested: Option<(Id, crate::export_chat::ExportFormat)>,
	pub hide_muted_requested: Option<(Id, bool)>,
	pub create_thread_requested: Option<Id>,
	pub voice_join_requested: Option<Id>,
	pub voice_disconnect_requested: bool,
	pub voice_chat_requested: Option<Id>,
	pub voice_status_dialog: Option<(Id, String)>,
	pub hide_voice_names: bool,
	pub collapse_category_requested: Option<Id>,
	pub collapse_all_categories_requested: Option<Id>,
	pub mark_category_read_requested: Option<Id>,
	requested: Option<(Id, Intent)>,
	dialog: Option<Dialog>,
	voice_bulk: Option<VoiceBulkDialog>,
	feedback: Option<Id>,
	failure: Option<Id>,
	preference_error: bool,
	generation: u64,
}

impl ChannelMenu {
	pub fn is_open(&self) -> bool {
		self.dialog.is_some() || self.voice_bulk.is_some() || self.voice_status_dialog.is_some()
	}

	/// Opens the Create Channel or Create Category dialog for `guild` using the first manageable anchor.
	pub fn open_create(&mut self, state: &State, guild: Id, category: bool) {
		let Some(anchor) = state
			.channels
			.iter()
			.find(|channel| channel.guild == Some(guild) && state.can_manage_channel(channel.id))
		else {
			return;
		};
		self.generation = state.generation;
		self.requested = Some((
			anchor.id,
			Intent::Dialog(if category {
				Kind::CreateCategory
			} else {
				Kind::Create
			}),
		));
	}

	/// Fixture-only: open the settings dialog for `channel`, as its context menu would.
	#[cfg(feature = "demo")]
	pub fn preview_settings(&mut self, channel: Id, generation: u64) {
		self.generation = generation;
		self.requested = Some((channel, Intent::Dialog(Kind::Edit)));
	}

	/// Fixture-only: open the same creation dialog used by the channel menu.
	#[cfg(feature = "demo")]
	pub fn preview_creation(&mut self, channel: Id, generation: u64) {
		debug_assert_eq!(CreateKind::Announcement.wire_kind(), 5);
		self.generation = generation;
		self.requested = Some((channel, Intent::Dialog(Kind::Create)));
	}

	/// Shows the shared "full" feedback so DM, group and guild pins report capacity alike.
	pub fn report_capacity(&mut self, generation: u64) {
		self.preference_error = true;
		self.generation = generation;
	}

	/// Shows a channel row's context menu, including plugin channel actions, and records the
	/// chosen channel intent.
	pub fn context(
		&mut self,
		response: &egui::Response,
		state: &State,
		channel: &Channel,
		view: ShortcutView<'_>,
	) {
		let Some(guild) = channel.guild else { return };
		// Forum posts and text-channel threads both use the thread menu (close, rename, delete).
		if matches!(channel.kind, 10..=12) && state.is_thread_channel(channel.id) {
			if self.generation != state.generation {
				*self = Self::default();
				self.generation = state.generation;
			}
			self.posts.context(response, state, channel, view);
			if let Some(intent) = self.posts.shortcut_requested.take() {
				self.shortcut_requested = Some(intent);
			}
			if let Some(thread_id) = self.posts.split_requested.take() {
				self.split_requested = Some((thread_id, crate::split_view::SplitKind::Thread));
			}
			return;
		}
		let colors = design::palette_for(&response.ctx);
		user_menu::popup(
			response,
			response.id.with(("channel-menu", state.generation)),
		)
		.frame(
			egui::Frame::popup(&response.ctx.style_of(response.ctx.theme()))
				.fill(colors.chat)
				.inner_margin(6)
				.corner_radius(8),
		)
		.show(|ui| {
			ui.set_width(232.0);
			ui.spacing_mut().button_padding = egui::vec2(12.0, 4.0);
			ui.spacing_mut().item_spacing.y = 2.0;
			let available = (state.demo || state.gateway_connected)
				&& !state.channel_action_pending()
				&& state.can_view(channel.id);
			let mut intent = None;
			crate::extensions_ui::context_menu_items(
				ui,
				extensions::MenuTarget::Channel {
					channel_id: channel.id.to_string(),
					guild_id: Some(guild.to_string()),
				},
			);
			if row(
				ui,
				"channel-menu-context-mark-as-read",
				state.can_mark_channel_read(channel.id),
				false,
			)
			.clicked()
			{
				intent = Some(Intent::Read);
			}
			if channel.kind == 4 {
				if row(ui, "category-menu-collapse", true, false).clicked() {
					self.collapse_category_requested = Some(channel.id);
					self.generation = state.generation;
					ui.close();
				}
				if row(ui, "category-menu-collapse-all", true, false).clicked() {
					self.collapse_all_categories_requested = Some(guild);
					self.generation = state.generation;
					ui.close();
				}
				if row(ui, "category-menu-mark-read", true, false).clicked() {
					self.mark_category_read_requested = Some(channel.id);
					self.generation = state.generation;
					ui.close();
				}
			}
			if matches!(channel.kind, 0 | 5)
				&& state.can_create_thread(channel.id)
				&& row(ui, "channel-menu-create-thread", available, false).clicked()
			{
				self.create_thread_requested = Some(channel.id);
				self.generation = state.generation;
				ui.close();
			}
			if channel.kind == 2 {
				let in_this_voice = state
					.voice
					.active
					.as_ref()
					.is_some_and(|call| call.channel == channel.id);
				if in_this_voice {
					if row(ui, "channel-menu-disconnect-voice", true, true).clicked() {
						self.voice_disconnect_requested = true;
						self.generation = state.generation;
						ui.close();
					}
				} else if row(
					ui,
					"channel-menu-join-voice",
					state.permission(channel.id, model::permissions::CONNECT) == Some(true),
					false,
				)
				.clicked()
				{
					self.voice_join_requested = Some(channel.id);
					self.generation = state.generation;
					ui.close();
				}
				if row(
					ui,
					"channel-menu-open-chat",
					state.can_view(channel.id),
					false,
				)
				.clicked()
				{
					self.voice_chat_requested = Some(channel.id);
					self.generation = state.generation;
					ui.close();
				}
				if state.can_set_voice_status(channel.id)
					&& row(ui, "channel-menu-set-status", available, false).clicked()
				{
					let current = state.voice_status(channel.id).unwrap_or("").to_owned();
					self.voice_status_dialog = Some((channel.id, current));
					self.generation = state.generation;
					ui.close();
				}
				let names_label = if self.hide_voice_names {
					"channel-menu-show-names"
				} else {
					"channel-menu-hide-names"
				};
				if row(ui, names_label, true, false).clicked() {
					self.hide_voice_names = !self.hide_voice_names;
					ui.close();
				}
			}
			if channel.supports_text()
				&& crate::power_modules::enabled(ui.ctx(), model::PowerModuleId::DualChat)
				&& row(ui, "Open in Split View", state.can_view(channel.id), false).clicked()
			{
				self.split_requested = Some((channel.id, crate::split_view::SplitKind::DualChat));
				self.generation = state.generation;
				ui.close();
			}
			ui.separator();
			if channel.kind != 4
				&& row(
					ui,
					if view.contains(Shortcut::Favorite, channel.id) {
						"channel-menu-context-remove-from-favorites"
					} else {
						"channel-menu-context-add-to-favorites"
					},
					view.available(),
					false,
				)
				.on_hover_text(crate::i18n::translate(
					"channel-menu-context-favorites-are-saved-on-this-device",
				))
				.clicked()
			{
				self.shortcut_requested = Some(view.toggle(Shortcut::Favorite, channel.id));
				self.generation = state.generation;
				ui.close();
			}
			if state.channel_list_opt_in(guild).is_some() {
				let followed = state.channel_followed(channel);
				if row(
					ui,
					if followed {
						"channel-menu-context-remove-from-channel-list"
					} else {
						"channel-menu-context-add-to-channel-list"
					},
					state.can_change_channel_list(guild) && state.can_view(channel.id),
					false,
				)
				.clicked()
				{
					intent = Some(Intent::List(!followed));
				}
			}
			ui.separator();
			if state.can_create_server_invite(guild, channel.id)
				&& row(
					ui,
					"channel-menu-context-invite-to-channel",
					available && !state.server_invite_pending() && !state.server_action_pending(),
					false,
				)
				.clicked()
			{
				self.invite_requested = Some((guild, channel.id));
				self.generation = state.generation;
				ui.close();
			}
			if row(ui, "channel-menu-context-copy-link", true, false).clicked() {
				ui.ctx().copy_text(format!(
					"https://discord.com/channels/{guild}/{}",
					channel.id
				));
				ui.close();
			}
			if channel.supports_text() {
				let exportable = state.selected == Some(channel.id);
				for (label, format) in [
					(
						"Export Loaded Chat (Markdown)",
						crate::export_chat::ExportFormat::Markdown,
					),
					(
						"Export Loaded Chat (JSON)",
						crate::export_chat::ExportFormat::Json,
					),
				] {
					if row(ui, label, exportable, false)
						.on_disabled_hover_text("Open this channel to export its loaded messages")
						.clicked()
					{
						self.export_requested = Some((channel.id, format));
						self.generation = state.generation;
						ui.close();
					}
				}
			}
			ui.separator();
			ui.add_enabled_ui(available, |ui| {
				if state.guild_channel_muted(channel.id) == Some(true)
					&& row(ui, "channel-menu-context-unmute-channel", true, false).clicked()
				{
					intent = Some(Intent::Write(Action::Mute(Mute::Unmute)));
				}
				ui.menu_button(
					crate::i18n::translate("channel-menu-context-mute-channel"),
					|ui| {
						for (label, seconds) in [
							("channel-menu-report-capacity-for-15-minutes", 900),
							("channel-menu-report-capacity-for-1-hour", 3600),
							("channel-menu-report-capacity-for-3-hours", 10800),
							("channel-menu-report-capacity-for-8-hours", 28800),
							("channel-menu-report-capacity-for-24-hours", 86400),
						] {
							if row(ui, label, true, false).clicked() {
								intent = Some(Intent::Write(Action::Mute(Mute::For(seconds))));
							}
						}
						if row(
							ui,
							"channel-menu-context-until-i-turn-it-back-on",
							true,
							false,
						)
						.clicked()
						{
							intent = Some(Intent::Write(Action::Mute(Mute::Forever)));
						}
					},
				);
				ui.menu_button(
					crate::i18n::translate("channel-menu-context-notification-settings"),
					|ui| {
						let level = state.channel_notification_level(channel.id);
						for (value, label) in [
							(0, "channel-menu-report-capacity-all-messages"),
							(1, "channel-menu-report-capacity-only-mentions"),
							(2, "channel-menu-report-capacity-nothing"),
							(3, "channel-menu-report-capacity-use-server-default"),
						] {
							if ui
								.selectable_label(
									level == Some(value),
									crate::i18n::translate_if_key(label),
								)
								.clicked()
							{
								intent = Some(Intent::Write(Action::Notifications(value)));
							}
						}
					},
				);
			});
			if state.can_open_channel_settings(channel.id) {
				ui.separator();
				if row(
					ui,
					if channel.kind == 4 {
						"channel-menu-context-edit-category"
					} else {
						"channel-menu-context-edit-channel"
					},
					available,
					false,
				)
				.clicked()
				{
					intent = Some(Intent::Dialog(Kind::Edit));
				}
			}
			if state.can_manage_channel(channel.id) {
				for (label, kind) in [
					(
						if channel.kind == 4 {
							"channel-menu-report-capacity-duplicate-category"
						} else {
							"channel-menu-report-capacity-duplicate-channel"
						},
						Kind::Duplicate,
					),
					("channel-menu-report-capacity-create-channel", Kind::Create),
					("channel-menu-context-create-category", Kind::CreateCategory),
					(
						if channel.kind == 4 {
							"channel-menu-report-capacity-delete-category"
						} else {
							"channel-menu-report-capacity-delete-channel"
						},
						Kind::Delete,
					),
				] {
					if row(ui, label, available, kind == Kind::Delete).clicked() {
						intent = Some(Intent::Dialog(kind));
					}
				}
			}
			let mut hide_muted = state.hides_muted_channels(guild) == Some(true);
			if toggle_row(
				ui,
				"channel-menu-sidebar-context-hide-muted-channels",
				&mut hide_muted,
			)
			.changed()
			{
				self.hide_muted_requested = Some((guild, hide_muted));
				self.generation = state.generation;
				ui.close();
			}
			if channel.kind == 2
				&& state.permission(channel.id, model::permissions::MOVE_MEMBERS) == Some(true)
			{
				let bulk_ready = (state.demo
					|| (state.gateway_connected
						&& state.auth == client_core::auth::AuthState::Authenticated))
					&& !state.server_admin.pending
					&& state.can_view(channel.id);
				let participant_count = voice_bulk_targets(state, guild, channel.id, None).len();
				ui.separator();
				ui.add_enabled_ui(bulk_ready && participant_count > 0, |ui| {
					ui.menu_button("Move All to...", |ui| {
						egui::ScrollArea::vertical()
							.max_height(240.0)
							.show(ui, |ui| {
								let mut any_target = false;
								for target in state.channels.iter().filter(|target| {
									target.guild == Some(guild)
										&& target.kind == 2 && target.id != channel.id
										&& state.can_view(target.id) && state
										.permission(target.id, model::permissions::CONNECT)
										== Some(true)
								}) {
									any_target = true;
									if ui.button(&target.name).clicked() {
										intent = Some(Intent::VoiceBulk {
											target: Some(target.id),
										});
									}
								}
								if !any_target {
									ui.weak("No other reachable voice channels");
								}
							});
					});
					if row(
						ui,
						"Disconnect All",
						bulk_ready && participant_count > 0,
						true,
					)
					.clicked()
					{
						intent = Some(Intent::VoiceBulk { target: None });
					}
				});
			}
			let show_perms =
				crate::power_modules::enabled(ui.ctx(), model::PowerModuleId::PermissionsViewer);
			let show_raw = crate::power_modules::enabled(ui.ctx(), model::PowerModuleId::ViewRaw);
			let show_dev = crate::power_modules::developer_mode(ui.ctx());
			if show_perms || show_raw || show_dev {
				ui.separator();
			}
			if show_perms && row(ui, "View Permissions", true, false).clicked() {
				crate::inspect_tools::open_modal(
					ui.ctx(),
					crate::inspect_tools::channel_permissions_modal(state, channel),
				);
				ui.close();
			}
			if show_raw && row(ui, "View Raw", true, false).clicked() {
				crate::inspect_tools::open_modal(
					ui.ctx(),
					crate::inspect_tools::raw_channel_modal(channel, state),
				);
				ui.close();
			}
			if show_dev && row(ui, "channel-menu-context-copy-channel-id", true, false).clicked() {
				ui.ctx().copy_text(channel.id.to_string());
				ui.close();
			}
			if let Some(intent) = intent {
				self.requested = Some((channel.id, intent));
				self.generation = state.generation;
				ui.close();
			}
		});
	}

	/// Shows the context menu for the empty channel-list area of a server, including plugin
	/// server actions.
	pub fn sidebar_context(
		&mut self,
		response: &egui::Response,
		state: &State,
		guild: Id,
		hide_muted: &mut bool,
	) {
		let colors = design::palette_for(&response.ctx);
		user_menu::popup(
			response,
			response.id.with(("server-channel-area", state.generation)),
		)
		.frame(
			egui::Frame::popup(&response.ctx.style_of(response.ctx.theme()))
				.fill(colors.chat)
				.inner_margin(6)
				.corner_radius(8),
		)
		.show(|ui| {
			ui.set_width(232.0);
			ui.spacing_mut().button_padding = egui::vec2(12.0, 4.0);
			ui.spacing_mut().item_spacing.y = 2.0;
			crate::extensions_ui::context_menu_items(
				ui,
				extensions::MenuTarget::Server {
					guild_id: guild.to_string(),
				},
			);
			if toggle_row(
				ui,
				"channel-menu-sidebar-context-hide-muted-channels",
				hide_muted,
			)
			.changed()
			{
				ui.close();
			}
			if let Some(opt_in) = state.channel_list_opt_in(guild) {
				let mut show_all = !opt_in;
				ui.add_enabled_ui(state.can_change_channel_list(guild), |ui| {
					if toggle_row(ui, "channel-browser-show-all-channels", &mut show_all).changed()
					{
						self.list_requested =
							Some((guild, client_core::channel_list::Change::ShowAll(show_all)));
						self.generation = state.generation;
						ui.close();
					}
				});
				if row(ui, "channel-browser-title", true, false).clicked() {
					self.browse_requested = Some(guild);
					self.generation = state.generation;
					ui.close();
				}
			}
			ui.separator();
			let available =
				(state.demo || state.gateway_connected) && !state.channel_action_pending();
			let anchor = state.channels.iter().find(|channel| {
				channel.guild == Some(guild) && state.can_manage_channel(channel.id)
			});
			if let Some(anchor) = anchor {
				for (label, kind) in [
					("channel-menu-context-create-channel", Kind::Create),
					("channel-menu-context-create-category", Kind::CreateCategory),
				] {
					if row(ui, label, available, false).clicked() {
						self.requested = Some((anchor.id, Intent::Dialog(kind)));
						self.generation = state.generation;
						ui.close();
					}
				}
			}
			if let Some(channel) = state
				.invite_channel(guild)
				.filter(|channel| state.can_create_server_invite(guild, *channel))
				&& row(
					ui,
					"channel-menu-sidebar-context-invite-to-server",
					available && !state.server_invite_pending() && !state.server_action_pending(),
					false,
				)
				.clicked()
			{
				self.invite_requested = Some((guild, channel));
				self.generation = state.generation;
				ui.close();
			}
		});
	}

	/// Render channel context menu modals, dialogs, and submission handlers.
	pub fn show(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		active: Option<Id>,
		avatars: &mut crate::avatars::Avatars,
		commands: &mut Vec<Command>,
	) {
		if self.generation != state.generation {
			*self = Self::default();
			return;
		}
		if let Some((channel, mut draft)) = self.voice_status_dialog.take() {
			let mut save = false;
			let mut close = false;
			let response = dialog::Dialog::new(
				"voice-channel-status",
				crate::i18n::translate("channel-menu-set-status"),
			)
			.width(420.0)
			.show(ctx, |d| {
				d.content(|ui| {
					dialog::input(
						ui,
						egui::TextEdit::singleline(&mut draft)
							.char_limit(model::voice_channel::MAX_VOICE_STATUS_CHARS)
							.hint_text(crate::i18n::translate("channel-menu-set-status")),
					);
				});
				d.footer(|ui| {
					save = dialog::action(
						ui,
						"user-menu-change-nickname-save",
						dialog::Action::Primary,
					)
					.clicked();
					close |= dialog::action(
						ui,
						"user-menu-change-nickname-cancel",
						dialog::Action::Neutral,
					)
					.clicked();
				});
			});
			if save {
				if let Some(command) = state.set_voice_status(channel, Some(draft)) {
					commands.push(command);
				}
			} else if !close && !response.close {
				self.voice_status_dialog = Some((channel, draft));
			}
		}
		self.posts.show(ctx, state, active, commands);
		if let Some((guild, change)) = self.list_requested.take()
			&& Some(guild) == active
			&& let Some(command) = state.change_channel_list(guild, change)
		{
			commands.push(command);
		}
		if let Some((id, intent)) = self.requested.take()
			&& let Some(channel) = state.channel(id)
			&& let Some(guild) = channel.guild.filter(|g| Some(*g) == active)
		{
			match intent {
				Intent::Read => {
					if let Some(command) = state.prepare_mark_channel_read(id) {
						commands.push(command);
					}
				}
				Intent::List(listed) => {
					if let Some(command) = state.change_channel_list(
						guild,
						client_core::channel_list::Change::List {
							channel: id,
							listed,
						},
					) {
						commands.push(command);
					}
				}
				Intent::Write(action) => {
					let on_fail = matches!(action, Action::Mute(_) | Action::Notifications(_));
					if let Some(command) = state.request_channel_action(id, action) {
						commands.push(command);
						if on_fail {
							self.failure = Some(id);
						} else {
							self.feedback = Some(id);
						}
					} else {
						self.feedback = Some(id);
					}
				}
				Intent::Dialog(kind) => {
					self.dialog = Some(Dialog {
						channel: id,
						guild,
						kind,
						create_kind: CreateKind::Text,
						create_private: false,
						create_roles: Vec::new(),
						create_members: Vec::new(),
						create_search: String::new(),
						create_member_id: String::new(),
						draft: Edit {
							name: if matches!(kind, Kind::Create | Kind::CreateCategory) {
								String::new()
							} else {
								channel.name.chars().take(100).collect()
							},
							..Edit::default()
						},
						voice_status_draft: state.voice_status(id).unwrap_or_default().to_owned(),
						voice_status_submitted: false,
						sync_reloading: false,
						loaded: kind != Kind::Edit,
						before: Edit::default(),
						submitted: false,
						page: Page::Overview,
						integrations: crate::server::integrations::IntegrationsUi::for_channel(id),
						integrations_opened: false,
						invite_options: client_core::server_actions::InviteOptions::default(),
						invite_revoke: None,
						invite_copied: None,
						discard: false,
						permissions: Default::default(),
						forum: Default::default(),
					});
					state.clear_channel_action_result(id);
					state.clear_channel_invites();
					if kind == Kind::Edit
						&& let Some(command) = state.request_channel_action(id, Action::Load)
					{
						commands.push(command);
					}
				}
				Intent::VoiceBulk { target } => {
					let users = voice_bulk_targets(state, guild, id, target);
					if !users.is_empty() {
						self.voice_bulk = Some(VoiceBulkDialog {
							guild,
							source: id,
							target,
							total: users.len(),
							pending_users: users.into(),
							completed: 0,
							in_flight: false,
							confirmed: false,
						});
					}
				}
			}
		}
		self.show_voice_bulk(ctx, state, active, commands);
		if let Some(id) = self.failure.take() {
			if state.channel_action_pending() {
				self.failure = Some(id);
			} else if !state.channel_action_succeeded(id)
				&& state.channel_action_status(id).is_some()
			{
				self.feedback = Some(id);
			}
		}
		self.show_feedback(ctx, state, active);
		let Some(dialog) = &mut self.dialog else {
			return;
		};
		// Saved settings stay open, as in Discord: the saved values become the new baseline.
		if dialog.kind == Kind::Edit && dialog.submitted {
			if state.channel_action_succeeded(dialog.channel) {
				dialog.submitted = false;
				let was_sync = std::mem::take(&mut dialog.sync_reloading);
				let was_voice_status = std::mem::take(&mut dialog.voice_status_submitted);
				state.clear_channel_action_result(dialog.channel);
				if was_voice_status {
					let updated = state.voice_status(dialog.channel).map(str::to_owned);
					dialog.voice_status_draft = updated.clone().unwrap_or_default();
					if let Some(v) = dialog.before.voice.as_deref_mut() {
						v.voice_status.clone_from(&updated);
					}
					if let Some(v) = dialog.draft.voice.as_deref_mut() {
						v.voice_status = updated;
					}
				} else if was_sync {
					if let Some(command) =
						state.request_channel_action(dialog.channel, Action::Load)
					{
						commands.push(command);
						dialog.loaded = false;
					}
				} else if let Some(details) = state.channel_details(dialog.channel) {
					dialog.before = details.clone();
				} else if let Some(command) =
					state.request_channel_action(dialog.channel, Action::Load)
				{
					// The service echo retired the cached snapshot; fetch the saved one again.
					commands.push(command);
					dialog.loaded = false;
				} else {
					dialog.before.clone_from(&dialog.draft);
				}
			} else if !state.channel_action_pending() {
				dialog.submitted = false;
				dialog.sync_reloading = false;
				dialog.voice_status_submitted = false;
			}
		}
		if active != Some(dialog.guild)
			|| state.channel(dialog.channel).is_none()
			|| (dialog.submitted && state.channel_action_succeeded(dialog.channel))
		{
			if dialog.integrations_opened {
				state.close_server_admin();
			}
			state.clear_channel_invites();
			self.dialog = None;
			return;
		}
		dialog.integrations.sync(state, dialog.guild);
		if dialog.page == Page::Integrations {
			if !dialog.integrations_opened {
				state.close_server_admin();
				dialog.integrations_opened = true;
			}
			if let Some(command) = dialog.integrations.load(state, dialog.guild) {
				commands.push(command);
			}
		}
		if dialog.page == Page::Invites
			&& !state.channel_invites.loading
			&& !state.channel_invites.saving
			&& state.channel_invites.error.is_none()
			&& (state.channel_invites.channel != Some(dialog.channel)
				|| state.channel_invites.items.is_none())
			&& state.can_view_channel_invites(dialog.channel)
			&& let Some(command) = state.load_channel_invites(dialog.channel)
		{
			commands.push(command);
		}
		let pending = state.channel_action_pending();
		if !dialog.loaded
			&& !pending
			&& state.channel_action_status(dialog.channel).is_none()
			&& let Some(details) = state.channel_details(dialog.channel)
		{
			dialog.draft = details.clone();
			dialog.before = details.clone();
			dialog.voice_status_draft = details
				.voice
				.as_deref()
				.and_then(|v| v.voice_status.clone())
				.or_else(|| state.voice_status(dialog.channel).map(str::to_owned))
				.unwrap_or_default();
			dialog.loaded = true;
		}
		let pending_now = pending;
		let allowed = if dialog.kind == Kind::Edit {
			state.can_open_channel_settings(dialog.channel)
		} else {
			state.can_manage_channel(dialog.channel)
		};
		let category = state.channel(dialog.channel).is_some_and(|c| c.kind == 4);
		let current = dialog.kind != Kind::Edit || state.channel_details(dialog.channel).is_some();
		let (title, subtitle) = match dialog.kind {
			Kind::Edit => (
				if category {
					"channel-menu-dialog-category-settings"
				} else {
					"channel-menu-dialog-channel-settings"
				},
				"channel-menu-dialog-settings-subtitle",
			),
			Kind::Duplicate => (
				if category {
					"channel-menu-report-capacity-duplicate-category"
				} else {
					"channel-menu-report-capacity-duplicate-channel"
				},
				"channel-menu-dialog-duplicate-subtitle",
			),
			Kind::Create => (
				"channel-menu-report-capacity-create-channel",
				"channel-menu-dialog-create-channel-subtitle",
			),
			Kind::CreateCategory => (
				"channel-menu-context-create-category",
				"channel-menu-dialog-create-category-subtitle",
			),
			Kind::Delete => (
				if category {
					"channel-menu-dialog-delete-category-title"
				} else {
					"dialog-module-delete-channel"
				},
				if category {
					"channel-menu-dialog-delete-category-subtitle"
				} else {
					"channel-menu-dialog-delete-channel-subtitle"
				},
			),
		};
		let (close, delete_requested) = if dialog.kind == Kind::Edit {
			dialog.settings(
				ctx,
				state,
				avatars,
				commands,
				(allowed, pending_now, current),
				self.generation,
			)
		} else {
			let mut close = false;
			let mut builder = dialog::Dialog::new(("channel-dialog", self.generation), title)
				.subtitle(subtitle)
				.width(if dialog.kind == Kind::Create {
					500.0
				} else {
					420.0
				});
			if dialog.kind == Kind::Delete {
				builder = builder.danger();
			}
			let response = builder.show(ctx, |d| {
				d.scroll(220.0, |ui| {
					ui.spacing_mut().item_spacing.y = 10.0;
					let gate = (allowed, pending_now, current);
					dialog.guarded(ui, state, commands, gate, |dialog, ui, state, commands| {
						if dialog.kind == Kind::Delete {
							let colors = design::palette(ui);
							let key = if category {
								"channel-menu-delete-category-confirm"
							} else {
								"channel-menu-delete-channel-confirm"
							};
							ui.add(
								egui::Label::new(
									egui::RichText::new(crate::i18n::translate_args(
										key,
										&[("name", &dialog.draft.name)],
									))
									.size(14.0)
									.color(colors.text),
								)
								.wrap(),
							);
						} else if let Some(channel) = state.channel(dialog.channel).cloned() {
							ui.add_enabled_ui(allowed && !pending_now, |ui| {
								dialog.overview(ui, state, &channel, commands);
							});
							if dialog.kind == Kind::Create {
								let parent = if channel.kind == 4 {
									Some(&channel)
								} else {
									channel.parent_id.and_then(|id| state.channel(id))
								};
								if let Some(parent) = parent {
									dialog::hint(
										ui,
										&crate::i18n::translate_args(
											"channel-menu-dialog-in-category",
											&[("category", &parent.name)],
										),
									);
								} else if channel.parent_id.is_some() {
									dialog::hint(
										ui,
										"channel-menu-show-in-this-channels-category-inherits-category-permissions",
									);
								} else {
									dialog::hint(
										ui,
										"channel-menu-show-at-the-top-of-this-server-uses-server-permissions",
									);
								}
							}
						}
					});
				});
				d.footer(|ui| {
					let valid = dialog.kind == Kind::Delete
						|| if dialog.kind == Kind::Edit {
							dialog.draft.valid()
						} else {
							client_core::channel_actions::valid_name(&dialog.draft.name)
						};
					let label = if pending_now {
						"theme-editor-toolbar-working"
					} else {
						match dialog.kind {
							Kind::Edit => "design-save-bar-save-changes",
							Kind::Duplicate => {
								if category {
									"channel-menu-report-capacity-duplicate-category"
								} else {
									"channel-menu-report-capacity-duplicate-channel"
								}
							}
							Kind::Create => "channel-menu-report-capacity-create-channel",
							Kind::CreateCategory => "channel-menu-context-create-category",
							Kind::Delete => {
								if category {
									"channel-menu-report-capacity-delete-category"
								} else {
									"channel-menu-report-capacity-delete-channel"
								}
							}
						}
					};
					let kind = if dialog.kind == Kind::Delete {
						dialog::Action::Danger
					} else {
						dialog::Action::Primary
					};
					if dialog.page != Page::Integrations {
						ui.add_enabled_ui(
							allowed
								&& dialog.loaded && current
								&& valid && !pending_now && !dialog.integrations.has_changes()
								&& !(dialog.integrations_opened && state.server_admin.saving)
								&& (dialog.kind != Kind::Edit || dialog.draft != dialog.before)
								&& (state.demo || state.gateway_connected),
							|ui| {
								if dialog::action(ui, label, kind).clicked() {
									let action = match dialog.kind {
										Kind::Edit => Action::Edit {
											before: dialog.before.clone(),
											after: dialog.draft.clone(),
										},
										Kind::Duplicate => Action::Duplicate {
											name: dialog.draft.name.clone(),
										},
										Kind::Create => Action::Create {
											name: dialog.draft.name.clone(),
											kind: dialog.create_kind,
											overwrites: dialog.create_private.then(|| {
												state.private_channel_overwrites(
													dialog.guild,
													&dialog.create_roles,
													&dialog.create_members,
												)
											}),
										},
										Kind::CreateCategory => Action::CreateCategory {
											name: dialog.draft.name.clone(),
										},
										Kind::Delete => Action::Delete,
									};
									if let Some(command) =
										state.request_channel_action(dialog.channel, action)
									{
										commands.push(command);
										dialog.submitted = true;
									}
								}
							},
						);
					}
					close |= dialog::action(
						ui,
						if pending_now {
							"channel-menu-show-close"
						} else {
							"channel-menu-show-cancel"
						},
						dialog::Action::Neutral,
					)
					.clicked();
					// Status lives at the start of the footer, the way Discord's save bar reads.
					if state.demo {
						ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
							let colors = design::palette(ui);
							ui.add(
								egui::Label::new(
									egui::RichText::new(crate::i18n::translate(
										"channel-menu-show-offline-preview-no-server-changes",
									))
									.size(12.0)
									.color(colors.muted),
								)
								.truncate(),
							);
						});
					}
				});
			});
			(close || response.close, false)
		};
		let overlay_was_open = dialog.integrations.overlay_open();
		dialog
			.integrations
			.overlays(ctx, state, dialog.guild, commands);
		let mut dismiss = close && !overlay_was_open;
		let unsaved_settings = dialog.kind == Kind::Edit
			&& dialog.loaded
			&& !dialog.submitted
			&& dialog.draft != dialog.before;
		if dismiss
			&& (unsaved_settings
				|| dialog.integrations.has_changes()
				|| state.server_admin.saving && dialog.integrations_opened)
		{
			dialog.discard = true;
			dismiss = false;
		}
		if dialog.discard {
			match dialog::Confirm::new(
				"discard-channel-settings",
				"channel-menu-discard-title",
				"channel-menu-discard-message",
			)
			.danger()
			.confirm_label("channel-menu-discard-confirm")
			.cancel_label("channel-menu-discard-keep")
			.enabled(!state.server_admin.saving)
			.show(ctx)
			{
				Some(dialog::Choice::Confirmed) => dismiss = true,
				Some(dialog::Choice::Cancelled) => dialog.discard = false,
				None => {}
			}
		}
		if delete_requested {
			self.requested = Some((dialog.channel, Intent::Dialog(Kind::Delete)));
			if dialog.integrations_opened {
				state.close_server_admin();
			}
			state.clear_channel_invites();
			self.dialog = None;
		} else if dismiss {
			if dialog.integrations_opened {
				state.close_server_admin();
			}
			state.clear_channel_invites();
			if pending {
				self.feedback = Some(dialog.channel);
			}
			self.dialog = None;
		}
	}

	fn show_voice_bulk(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		active: Option<Id>,
		commands: &mut Vec<Command>,
	) {
		let Some(bulk) = &mut self.voice_bulk else {
			return;
		};
		if active != Some(bulk.guild) || state.channel(bulk.source).is_none() {
			self.voice_bulk = None;
			return;
		}
		let source_name = state
			.channel(bulk.source)
			.map_or_else(|| "voice".to_owned(), |c| c.name.clone());
		let target_name = bulk
			.target
			.and_then(|id| state.channel(id).map(|c| c.name.clone()));
		if bulk.target.is_some() && target_name.is_none() {
			self.voice_bulk = None;
			return;
		}
		if bulk.confirmed {
			if bulk.in_flight && !state.server_admin.pending {
				bulk.in_flight = false;
				bulk.completed += 1;
				if state.server_admin.error.is_some() {
					// Stop remaining queued commands if the server refused or failed.
					self.voice_bulk = None;
					return;
				}
			}
			if !bulk.in_flight && !state.server_admin.pending {
				let change = model::server_admin::VoiceChange::Move(bulk.target);
				while let Some(user) = bulk.pending_users.pop_front() {
					if state.can_moderate_voice(bulk.guild, bulk.source, user, change)
						&& let Some(command) = state.request_server_admin(
							bulk.guild,
							model::server_admin::Action::Voice {
								user,
								channel: bulk.source,
								change,
							},
						) {
						commands.push(command);
						bulk.in_flight = true;
						break;
					}
				}
				if !bulk.in_flight && bulk.pending_users.is_empty() {
					self.voice_bulk = None;
					return;
				}
			}
			let title = if target_name.is_some() {
				"Moving participants..."
			} else {
				"Disconnecting participants..."
			};
			let mut cancel = false;
			let response = dialog::Dialog::new(("voice-bulk-progress", self.generation), title)
				.subtitle(format!(
					"Completed {} of {} participant(s) from #{source_name}.",
					bulk.completed, bulk.total
				))
				.width(420.0)
				.show(ctx, |d| {
					d.content(|ui| {
						ui.weak("Running bounded sequential moderation commands...");
					});
					d.footer(|ui| {
						cancel =
							dialog::action(ui, "Stop Remaining", dialog::Action::Neutral).clicked();
					});
				});
			if cancel || response.close {
				self.voice_bulk = None;
			}
			return;
		}
		let current_targets = voice_bulk_targets(state, bulk.guild, bulk.source, bulk.target);
		let count = current_targets.len();
		let title = match &target_name {
			Some(name) => format!("Move All to #{name}?"),
			None => "Disconnect All?".to_owned(),
		};
		let body = match &target_name {
			Some(name) => format!(
				"Move {count} participant(s) from #{source_name} to #{name}? Commands run one by one for the loaded voice roster."
			),
			None => format!(
				"Disconnect {count} participant(s) from #{source_name}? Commands run one by one for the loaded voice roster."
			),
		};
		let confirm_label = if bulk.target.is_some() {
			"Move All"
		} else {
			"Disconnect All"
		};
		let mut confirm =
			dialog::Confirm::new(("voice-bulk-confirm", self.generation), title, body)
				.confirm_label(confirm_label)
				.cancel_label("Cancel")
				.enabled(count > 0 && !state.server_admin.pending);
		if bulk.target.is_none() {
			confirm = confirm.danger();
		}
		match confirm.show(ctx) {
			Some(dialog::Choice::Confirmed) => {
				bulk.total = current_targets.len();
				bulk.pending_users = current_targets.into();
				bulk.confirmed = true;
			}
			Some(dialog::Choice::Cancelled) => {
				self.voice_bulk = None;
			}
			None => {}
		}
	}

	fn show_feedback(&mut self, ctx: &egui::Context, state: &State, active: Option<Id>) {
		if self.feedback.is_some_and(|id| {
			state.channel_action_succeeded(id)
				|| state.channel(id).is_none_or(|c| c.guild != active)
		}) {
			self.feedback = None;
		}
		if self.feedback.is_none() && !self.preference_error {
			return;
		}
		let mut message = String::new();
		if self.preference_error {
			message.push_str(
				"Saved channel preferences are full. Remove a favorite or pin, or expand a category.",
			);
		}
		if let Some(id) = self.feedback {
			if !message.is_empty() {
				message.push_str("\n\n");
			}
			message.push_str(if state.channel_action_pending() {
				"Updating channel settings…"
			} else {
				state
					.channel_action_status(id)
					.unwrap_or("The channel action could not be started.")
			});
		}
		let dismissed = dialog::Dialog::new(
			"channel-feedback",
			crate::i18n::translate("channel-menu-show-feedback-channel-action"),
		)
		.width(380.0)
		.show(ctx, |d| {
			let mut dismissed = false;
			d.content(|ui| dialog::notice(ui, dialog::Level::Warning, &message));
			d.footer(|ui| {
				dismissed = dialog::action(
					ui,
					"channel-menu-show-feedback-dismiss",
					dialog::Action::Primary,
				)
				.clicked();
			});
			dismissed
		});
		if dismissed.inner || dismissed.close {
			self.feedback = None;
			self.preference_error = false;
		}
	}
}

impl Dialog {
	fn overview(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		channel: &Channel,
		commands: &mut Vec<Command>,
	) {
		if self.kind == Kind::Create {
			dialog::label(ui, "channel-menu-overview-channel-type");
			design::card(ui, |ui| {
				ui.spacing_mut().item_spacing.y = 2.0;
				for (kind, label, description) in [
					(
						CreateKind::Text,
						"channel-create-type-text",
						"channel-create-type-text-desc",
					),
					(
						CreateKind::Voice,
						"channel-create-type-voice",
						"channel-create-type-voice-desc",
					),
					(
						CreateKind::Announcement,
						"channel-create-type-announcement",
						"channel-create-type-announcement-desc",
					),
					(
						CreateKind::Stage,
						"channel-create-type-stage",
						"channel-create-type-stage-desc",
					),
					(
						CreateKind::Forum,
						"channel-create-type-forum",
						"channel-create-type-forum-desc",
					),
					(
						CreateKind::Media,
						"channel-create-type-media",
						"channel-create-type-media-desc",
					),
				] {
					if design::radio_row(ui, self.create_kind == kind, label, Some(description))
						.clicked()
					{
						self.create_kind = kind;
					}
				}
			});
			ui.add_space(6.0);
		}
		let label = dialog::label(
			ui,
			if self.kind == Kind::CreateCategory || (channel.kind == 4 && self.kind != Kind::Create)
			{
				"channel-menu-overview-category-name"
			} else {
				"channel-menu-overview-channel-name"
			},
		);
		let name = dialog::input(
			ui,
			egui::TextEdit::singleline(&mut self.draft.name)
				.align(egui::Align2::LEFT_CENTER)
				.hint_text(crate::i18n::translate_if_key(
					&(if self.kind == Kind::CreateCategory {
						crate::i18n::translate("channel-menu-overview-new-category")
					} else {
						crate::i18n::translate("channel-menu-overview-new-channel")
					}),
				))
				.char_limit(100),
		)
		.labelled_by(label.id);
		if name.changed() {
			self.draft.name.shrink_to_fit();
		}
		if self.kind == Kind::Create && state.can_create_private_channel(channel.id) {
			ui.add_space(10.0);
			design::card(ui, |ui| {
				design::switch(
					ui,
					"channel-permissions-show-private-channel",
					Some("channel-create-private-desc"),
					&mut self.create_private,
				);
				if self.create_private {
					design::card_divider(ui);
					self.private_channel_targets(ui, state);
				}
			});
		}
		if self.kind == Kind::Edit && matches!(channel.kind, 0 | 5) {
			ui.add_space(14.0);
			let label = dialog::label(ui, "channel-menu-overview-topic");
			let topic = dialog::input(
				ui,
				egui::TextEdit::multiline(&mut self.draft.topic)
					.hint_text(crate::i18n::translate(
						"channel-menu-overview-let-everyone-know-how-to-use-this-channel",
					))
					.char_limit(1024)
					.desired_rows(TOPIC_ROWS),
			)
			.labelled_by(label.id);
			if topic.changed() {
				self.draft.topic.shrink_to_fit();
			}
			ui.add_space(14.0);
			dialog::label(ui, "channel-menu-overview-slowmode");
			crate::forum_settings::slowmode(ui, "slowmode", &mut self.draft.slowmode);
			dialog::hint(
				ui,
				"channel-menu-overview-members-will-be-restricted-to-one-message-in-this-interval",
			);
			ui.add_space(10.0);
			dialog::label(ui, "channel-overview-auto-archive-label");
			let current_archive = self.draft.default_auto_archive_duration.unwrap_or(1440);
			let archive_label = auto_archive_label(current_archive);
			design::Select::from_id_salt("channel-default-auto-archive")
				.width(ui.available_width().min(320.0))
				.selected_text(crate::i18n::translate(archive_label))
				.show_ui(ui, |ui| {
					for minutes in client_core::channel_actions::HIDE_AFTER {
						let chosen = current_archive == minutes;
						if ui
							.selectable_label(
								chosen,
								crate::i18n::translate(auto_archive_label(minutes)),
							)
							.clicked()
						{
							self.draft.default_auto_archive_duration = Some(minutes);
						}
					}
				});
			dialog::hint(ui, "channel-overview-auto-archive-help");
			ui.add_space(10.0);
			design::switch(
				ui,
				"channel-menu-overview-age-restricted-channel",
				Some("channel-menu-overview-members-must-confirm-they-are-of-age-before-viewing"),
				&mut self.draft.nsfw,
			);
			let known_non_community = state
				.server_settings
				.snapshot
				.as_ref()
				.filter(|s| s.guild == self.guild)
				.is_some_and(|s| !s.community());
			let can_toggle_announcement = !known_non_community || channel.kind == 5;
			let mut is_announcement = self.draft.kind.unwrap_or(channel.kind) == 5;
			ui.add_space(6.0);
			ui.add_enabled_ui(can_toggle_announcement, |ui| {
				if design::switch(
					ui,
					"channel-overview-announcement-toggle",
					Some("channel-overview-announcement-help"),
					&mut is_announcement,
				)
				.changed()
				{
					self.draft.kind = Some(if is_announcement { 5 } else { 0 });
				}
			});
		} else if self.kind == Kind::Edit && channel.kind == 2 {
			let colors = design::palette(ui);
			if let Some(voice) = self.draft.voice.as_deref_mut() {
				ui.add_space(14.0);
				let mut kbps = (voice.bitrate / 1000).clamp(
					model::voice_channel::MIN_BITRATE_BPS / 1000,
					model::voice_channel::MAX_BITRATE_BPS / 1000,
				);
				ui.horizontal(|ui| {
					dialog::label(ui, "Bitrate");
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.label(
							egui::RichText::new(format!("{kbps} kbps"))
								.size(13.0)
								.color(colors.text_strong),
						);
					});
				});
				let bitrate_slider = ui.add(
					egui::Slider::new(
						&mut kbps,
						(model::voice_channel::MIN_BITRATE_BPS / 1000)
							..=(model::voice_channel::MAX_BITRATE_BPS / 1000),
					)
					.show_value(false)
					.step_by(1.0),
				);
				if bitrate_slider.changed() {
					voice.bitrate = kbps * 1000;
				}
				dialog::hint(
					ui,
					"Standard servers support 8–96 kbps; boosted servers allow up to 384 kbps.",
				);

				ui.add_space(14.0);
				let mut limit = voice.user_limit.min(model::voice_channel::MAX_USER_LIMIT);
				let limit_text = if limit == 0 {
					"Unlimited".to_owned()
				} else if limit == 1 {
					"1 user".to_owned()
				} else {
					format!("{limit} users")
				};
				ui.horizontal(|ui| {
					dialog::label(ui, "User Limit");
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.label(
							egui::RichText::new(&limit_text)
								.size(13.0)
								.color(colors.text_strong),
						);
					});
				});
				let limit_slider = ui.add(
					egui::Slider::new(&mut limit, 0..=model::voice_channel::MAX_USER_LIMIT)
						.show_value(false)
						.step_by(1.0),
				);
				if limit_slider.changed() {
					voice.user_limit = limit;
				}
				dialog::hint(
					ui,
					"Limit the number of users that can connect to this voice channel (0 for unlimited).",
				);

				ui.add_space(14.0);
				dialog::label(ui, "Region Override");
				let selected_region = voice
					.rtc_region
					.as_deref()
					.map_or("Automatic", model::voice_channel::region_label);
				design::Select::from_id_salt("voice-rtc-region")
					.width(ui.available_width().min(560.0))
					.selected_text(selected_region)
					.show_ui(ui, |ui| {
						ui.selectable_value(&mut voice.rtc_region, None, "Automatic");
						for (slug, label) in model::voice_channel::RTC_REGIONS {
							let chosen = voice.rtc_region.as_deref() == Some(slug);
							if ui.selectable_label(chosen, label).clicked() {
								voice.rtc_region = Some(slug.to_owned());
							}
						}
						if let Some(custom) = voice.rtc_region.as_deref()
							&& !model::voice_channel::RTC_REGIONS
								.iter()
								.any(|(slug, _)| *slug == custom)
						{
							let _ = ui.selectable_label(true, custom);
						}
					});
				dialog::hint(
					ui,
					"Automatic picks the closest voice server region for participants.",
				);

				ui.add_space(14.0);
				dialog::label(ui, "Video Quality");
				design::card(ui, |ui| {
					ui.spacing_mut().item_spacing.y = 2.0;
					for (mode, label, description) in [
						(
							model::voice_channel::VideoQualityMode::Auto,
							"Auto",
							"Discord chooses camera quality for optimal performance.",
						),
						(
							model::voice_channel::VideoQualityMode::Full,
							"720p Full",
							"Prioritize crisp 720p camera video quality.",
						),
					] {
						if design::radio_row(
							ui,
							voice.video_quality_mode == mode,
							label,
							Some(description),
						)
						.clicked()
						{
							voice.video_quality_mode = mode;
						}
					}
				});
			}
			ui.add_space(14.0);
			dialog::label(ui, "channel-menu-overview-slowmode");
			crate::forum_settings::slowmode(ui, "voice-slowmode", &mut self.draft.slowmode);
			dialog::hint(
				ui,
				"channel-menu-overview-members-will-be-restricted-to-one-message-in-this-interval",
			);
			ui.add_space(6.0);
			design::switch(
				ui,
				"channel-menu-overview-age-restricted-channel",
				Some("channel-menu-overview-members-must-confirm-they-are-of-age-before-viewing"),
				&mut self.draft.nsfw,
			);
			if state.can_set_voice_status(channel.id) {
				ui.add_space(14.0);
				design::group(ui, "channel-overview-voice-status-label", |ui| {
					let status_input = dialog::input(
						ui,
						egui::TextEdit::singleline(&mut self.voice_status_draft)
							.align(egui::Align2::LEFT_CENTER)
							.hint_text(crate::i18n::translate(
								"channel-overview-voice-status-placeholder",
							))
							.char_limit(model::voice_channel::MAX_VOICE_STATUS_CHARS),
					);
					if status_input.changed() {
						self.voice_status_draft.retain(|c| !c.is_control());
					}
					let current_status = state.voice_status(channel.id).unwrap_or("");
					let has_current = !current_status.is_empty();
					let trimmed = self.voice_status_draft.trim().to_owned();
					let status_valid =
						trimmed.is_empty() || model::voice_channel::valid_voice_status(&trimmed);
					let status_changed = trimmed != current_status;
					let busy = state.channel_action_pending();
					let (save_clicked, clear_clicked) = ui
						.horizontal(|ui| {
							let save = ui
								.add_enabled_ui(!busy && status_valid && status_changed, |ui| {
									design::button(
										ui,
										"channel-overview-voice-status-save",
										design::ButtonKind::Primary,
									)
								})
								.inner
								.clicked();
							let clear = has_current
								&& ui
									.add_enabled_ui(!busy, |ui| {
										design::button(
											ui,
											"channel-overview-voice-status-clear",
											design::ButtonKind::Outline,
										)
									})
									.inner
									.clicked();
							(save, clear)
						})
						.inner;
					if save_clicked {
						let value = (!trimmed.is_empty()).then_some(trimmed);
						if let Some(command) = state.set_voice_status(channel.id, value) {
							commands.push(command);
							self.submitted = true;
							self.voice_status_submitted = true;
						}
					} else if clear_clicked {
						self.voice_status_draft.clear();
						if let Some(command) = state.set_voice_status(channel.id, None) {
							commands.push(command);
							self.submitted = true;
							self.voice_status_submitted = true;
						}
					}
				});
			}
		} else if self.kind == Kind::Edit && channel.kind == 13 {
			let colors = design::palette(ui);
			ui.add_space(14.0);
			let label = dialog::label(ui, "channel-menu-overview-topic");
			let topic = dialog::input(
				ui,
				egui::TextEdit::multiline(&mut self.draft.topic)
					.hint_text(crate::i18n::translate(
						"channel-menu-overview-let-everyone-know-how-to-use-this-channel",
					))
					.char_limit(1024)
					.desired_rows(TOPIC_ROWS),
			)
			.labelled_by(label.id);
			if topic.changed() {
				self.draft.topic.shrink_to_fit();
			}
			if let Some(voice) = self.draft.voice.as_deref_mut() {
				ui.add_space(14.0);
				let mut kbps = (voice.bitrate / 1000).clamp(
					model::voice_channel::MIN_BITRATE_BPS / 1000,
					model::voice_channel::MAX_BITRATE_BPS / 1000,
				);
				ui.horizontal(|ui| {
					dialog::label(ui, "Bitrate");
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.label(
							egui::RichText::new(format!("{kbps} kbps"))
								.size(13.0)
								.color(colors.text_strong),
						);
					});
				});
				if ui
					.add(
						egui::Slider::new(
							&mut kbps,
							(model::voice_channel::MIN_BITRATE_BPS / 1000)
								..=(model::voice_channel::MAX_BITRATE_BPS / 1000),
						)
						.show_value(false)
						.step_by(1.0),
					)
					.changed()
				{
					voice.bitrate = kbps * 1000;
				}
				ui.add_space(14.0);
				let mut limit = voice
					.user_limit
					.min(model::voice_channel::MAX_STAGE_USER_LIMIT);
				let limit_text = if limit == 0 {
					"Unlimited".to_owned()
				} else {
					format!("{limit}")
				};
				ui.horizontal(|ui| {
					dialog::label(ui, "User Limit");
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.label(
							egui::RichText::new(&limit_text)
								.size(13.0)
								.color(colors.text_strong),
						);
					});
				});
				if ui
					.add(
						egui::Slider::new(
							&mut limit,
							0..=model::voice_channel::MAX_STAGE_USER_LIMIT,
						)
						.show_value(false)
						.step_by(1.0),
					)
					.changed()
				{
					voice.user_limit = limit;
				}
				dialog::hint(ui, "channel-overview-stage-user-limit-help");
				ui.add_space(14.0);
				dialog::label(ui, "Region Override");
				let selected_region = voice
					.rtc_region
					.as_deref()
					.map_or("Automatic", model::voice_channel::region_label);
				design::Select::from_id_salt("stage-rtc-region")
					.width(ui.available_width().min(560.0))
					.selected_text(selected_region)
					.show_ui(ui, |ui| {
						ui.selectable_value(&mut voice.rtc_region, None, "Automatic");
						for (slug, label) in model::voice_channel::RTC_REGIONS {
							let chosen = voice.rtc_region.as_deref() == Some(slug);
							if ui.selectable_label(chosen, label).clicked() {
								voice.rtc_region = Some(slug.to_owned());
							}
						}
					});
			}
			ui.add_space(14.0);
			dialog::label(ui, "channel-menu-overview-slowmode");
			crate::forum_settings::slowmode(ui, "stage-slowmode", &mut self.draft.slowmode);
			ui.add_space(6.0);
			design::switch(
				ui,
				"channel-menu-overview-age-restricted-channel",
				Some("channel-menu-overview-members-must-confirm-they-are-of-age-before-viewing"),
				&mut self.draft.nsfw,
			);
		}
	}

	fn private_channel_targets(&mut self, ui: &mut egui::Ui, state: &State) {
		let colors = design::palette(ui);
		dialog::label(ui, "channel-create-private-access-label");
		ui.add(
			egui::TextEdit::singleline(&mut self.create_search)
				.align(egui::Align2::LEFT_CENTER)
				.hint_text(crate::i18n::translate(
					"channel-permissions-targets-search-roles-or-loaded-members",
				))
				.char_limit(64)
				.desired_width(f32::INFINITY),
		);
		let query = self.create_search.trim().to_lowercase();
		let roles = state
			.permissions
			.guilds
			.get(&self.guild)
			.and_then(|g| g.roles.as_deref())
			.unwrap_or_default();
		let mut members: Vec<(Id, String)> = Vec::new();
		for user in state
			.members
			.iter()
			.filter(|m| m.guild == Some(self.guild))
			.flat_map(|m| {
				m.slots.iter().flatten().filter_map(|slot| match slot {
					model::MemberSlot::Person(m) => Some(&m.user),
					_ => None,
				})
			}) {
			if !members.iter().any(|(id, _)| *id == user.id) {
				members.push((user.id, user.name.clone()));
			}
		}
		egui::ScrollArea::vertical()
			.id_salt("create-private-targets")
			.max_height(140.0)
			.show(ui, |ui| {
				for role in roles.iter().filter(|r| {
					r.id != self.guild
						&& (query.is_empty() || r.name.to_lowercase().contains(&query))
				}) {
					let mut selected = self.create_roles.contains(&role.id);
					if ui
						.checkbox(
							&mut selected,
							format!(
								"{}: {}",
								crate::i18n::translate("channel-permissions-targets-role"),
								role.name
							),
						)
						.changed()
					{
						if selected {
							self.create_roles.push(role.id);
						} else {
							self.create_roles.retain(|id| *id != role.id);
						}
					}
				}
				for (uid, uname) in members
					.iter()
					.filter(|(_, name)| query.is_empty() || name.to_lowercase().contains(&query))
				{
					let mut selected = self.create_members.contains(uid);
					if ui
						.checkbox(
							&mut selected,
							format!(
								"{}: {uname}",
								crate::i18n::translate("channel-permissions-targets-member")
							),
						)
						.changed()
					{
						if selected {
							self.create_members.push(*uid);
						} else {
							self.create_members.retain(|id| id != uid);
						}
					}
				}
			});
		ui.horizontal(|ui| {
			ui.add(
				egui::TextEdit::singleline(&mut self.create_member_id)
					.align(egui::Align2::LEFT_CENTER)
					.hint_text(crate::i18n::translate(
						"channel-permissions-targets-member-id",
					))
					.char_limit(20)
					.desired_width(180.0),
			);
			let parsed = self
				.create_member_id
				.trim()
				.parse::<u64>()
				.ok()
				.filter(|&id| id != 0 && Id(id) != self.guild)
				.map(Id);
			if ui
				.add_enabled(
					parsed.is_some(),
					egui::Button::new(crate::i18n::translate(
						"channel-permissions-targets-add-member",
					)),
				)
				.clicked() && let Some(id) = parsed
			{
				if !self.create_members.contains(&id) {
					self.create_members.push(id);
				}
				self.create_member_id.clear();
			}
		});
		if !self.create_roles.is_empty() || !self.create_members.is_empty() {
			ui.label(
				egui::RichText::new(crate::i18n::translate_args(
					"channel-create-private-selected-count",
					&[
						("roles", &self.create_roles.len().to_string()),
						("members", &self.create_members.len().to_string()),
					],
				))
				.size(12.0)
				.color(colors.muted),
			);
		}
	}

	fn invites_page(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		channel: &Channel,
		avatars: &mut crate::avatars::Avatars,
		commands: &mut Vec<Command>,
	) {
		let colors = design::palette(ui);
		let busy = state.channel_invites.loading || state.channel_invites.saving;
		let online = state.demo || state.gateway_connected;
		design::page_header(
			ui,
			"server-settings-page-invites",
			Some("channel-invites-subtitle"),
			|ui| {
				if state.can_view_channel_invites(channel.id)
					&& ui
						.add_enabled_ui(!busy && online, |ui| {
							design::button(
								ui,
								"server-invites-show-reload",
								design::ButtonKind::Outline,
							)
						})
						.inner
						.clicked() && let Some(command) = state.load_channel_invites(channel.id)
				{
					commands.push(command);
				}
			},
		);
		if let Some(error) = state.channel_invites.error {
			dialog::notice(ui, dialog::Level::Error, error);
		}
		if state.can_create_channel_invite(channel.id) {
			design::group(ui, "server-invites-show-create-invite-link", |ui| {
				ui.horizontal_wrapped(|ui| {
					let age_label = invite_age_label(self.invite_options.max_age);
					design::Select::from_id_salt("channel-invite-age")
						.width(150.0)
						.selected_text(crate::i18n::translate_if_key(age_label))
						.show_ui(ui, |ui| {
							for &(secs, key) in &[
								(1800u32, "server-invite-expiry-label-30-minutes"),
								(3600, "server-invite-expiry-label-1-hour"),
								(21_600, "server-invite-expiry-label-6-hours"),
								(43_200, "server-invite-expiry-label-12-hours"),
								(86_400, "server-invite-expiry-label-1-day"),
								(604_800, "server-invite-expiry-label-7-days"),
								(30 * 86_400, "server-invite-expiry-label-30-days"),
								(0, "server-invite-expiry-label-never"),
							] {
								ui.selectable_value(
									&mut self.invite_options.max_age,
									secs,
									crate::i18n::translate_if_key(key),
								);
							}
						});
					let uses_label = if self.invite_options.max_uses == 0 {
						crate::i18n::translate("channel-invites-uses-unlimited")
					} else {
						self.invite_options.max_uses.to_string()
					};
					design::Select::from_id_salt("channel-invite-uses")
						.width(130.0)
						.selected_text(uses_label)
						.show_ui(ui, |ui| {
							for uses in [0u16, 1, 5, 10, 25, 50, 100] {
								let label = if uses == 0 {
									crate::i18n::translate("channel-invites-uses-unlimited")
								} else {
									uses.to_string()
								};
								ui.selectable_value(&mut self.invite_options.max_uses, uses, label);
							}
						});
					ui.checkbox(
						&mut self.invite_options.temporary,
						crate::i18n::translate("channel-invites-temporary"),
					);
					if ui
						.add_enabled_ui(!busy && online, |ui| {
							design::button(
								ui,
								"server-menu-header-create-invite",
								design::ButtonKind::Primary,
							)
						})
						.inner
						.clicked() && let Some(command) =
						state.create_channel_invite(channel.id, self.invite_options)
					{
						commands.push(command);
					}
				});
			});
			ui.add_space(12.0);
		}
		if state.channel_invites.loading {
			ui.weak(crate::i18n::translate(
				"server-invites-show-loading-invites",
			));
			return;
		}
		let Some(items) = state.channel_invites.items.clone() else {
			return;
		};
		if items.is_empty() {
			design::card(ui, |ui| {
				design::empty_state(
					ui,
					icons::Icon::Link,
					"server-invites-show-no-active-invite-links",
					"channel-invites-empty-detail",
				);
			});
			return;
		}
		let now = time::OffsetDateTime::now_utc().unix_timestamp_nanos();
		design::card(ui, |ui| {
			for (index, invite) in items.iter().enumerate() {
				if index > 0 {
					design::card_divider(ui);
				}
				ui.push_id(&invite.code, |ui| {
					ui.horizontal(|ui| {
						if let Some(user) = &invite.inviter {
							avatars.show(ui, user, 28.0, state.demo);
						} else {
							icons::inline(ui, icons::Icon::Link, 20.0, colors.muted);
						}
						let streamer = crate::privacy_tools::streamer_hide_invites(ui.ctx());
						let copied = self.invite_copied.as_ref().is_some_and(|(code, until)| {
							code == &invite.code && ui.input(|i| i.time) < *until
						});
						let shown = if streamer {
							crate::privacy_tools::mask_invite_code(&invite.code)
						} else {
							invite.code.clone()
						};
						ui.vertical(|ui| {
							ui.spacing_mut().item_spacing.y = 2.0;
							ui.horizontal(|ui| {
								ui.label(
									egui::RichText::new(&shown)
										.monospace()
										.size(13.0)
										.color(colors.text_strong),
								);
								let uses_text = match (invite.uses, invite.max_uses) {
									(Some(u), Some(m)) if m > 0 => format!("{u}/{m}"),
									(Some(u), _) => u.to_string(),
									_ => "—".into(),
								};
								ui.label(
									egui::RichText::new(format!("({uses_text})"))
										.monospace()
										.size(12.0)
										.color(colors.muted),
								);
							});
							let inviter_name =
								invite.inviter.as_ref().map_or("—", |u| u.name.as_str());
							let exp = invite.expires_at.map_or_else(
								|| {
									if invite.max_age == Some(0) {
										"∞".into()
									} else {
										"—".into()
									}
								},
								|expires| {
									let secs = expires.saturating_sub(now).max(0) / 1_000_000_000;
									if secs == 0 {
										"Expired".into()
									} else if secs >= 86_400 {
										format!("{}d", secs / 86_400)
									} else if secs >= 3600 {
										format!("{}h", secs / 3600)
									} else {
										format!("{}m", (secs / 60).max(1))
									}
								},
							);
							ui.label(
								egui::RichText::new(format!("{inviter_name} · {exp}"))
									.size(12.0)
									.color(colors.muted),
							);
						});
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							if state.can_revoke_channel_invite(channel.id, &invite.code)
								&& ui
									.add_enabled_ui(!busy && online, |ui| {
										design::button(
											ui,
											"server-invites-show-revoke-invite",
											design::ButtonKind::Danger,
										)
									})
									.inner
									.clicked()
							{
								self.invite_revoke = Some(invite.code.clone());
							}
							if design::button(
								ui,
								if copied {
									"server-invites-show-copied"
								} else {
									"server-settings-profile-copy-id"
								},
								design::ButtonKind::Outline,
							)
							.clicked()
							{
								ui.ctx()
									.copy_text(format!("https://discord.gg/{}", invite.code));
								self.invite_copied =
									Some((invite.code.clone(), ui.input(|i| i.time) + 2.0));
								ui.ctx()
									.request_repaint_after(std::time::Duration::from_secs(2));
							}
						});
					});
				});
			}
		});
		if let Some(code) = self.invite_revoke.clone() {
			match dialog::Confirm::new(
				"revoke-channel-invite",
				"server-invites-revoke-title",
				crate::i18n::translate_args("server-invites-revoke-message", &[("code", &code)]),
			)
			.danger()
			.confirm_label("server-invites-show-revoke-invite")
			.enabled(!busy && online)
			.show(ui.ctx())
			{
				Some(dialog::Choice::Confirmed) => {
					self.invite_revoke = None;
					if let Some(command) = state.revoke_channel_invite(channel.id, code) {
						commands.push(command);
					}
				}
				Some(dialog::Choice::Cancelled) => {
					self.invite_revoke = None;
				}
				None => {}
			}
		}
	}
	/// Sidebar of settings pages, or inline tabs when `compact`. Returns whether the
	/// destructive "Delete Channel" entry was clicked.
	fn navigation(
		&mut self,
		ui: &mut egui::Ui,
		channel: &Channel,
		can_delete: bool,
		can_invites: bool,
		can_integrate: bool,
		compact: bool,
	) -> bool {
		let pages: Vec<(Page, &str)> = [
			(Page::Overview, "channel-menu-editor-overview"),
			(Page::Permissions, "server-roles-editor-permissions"),
			(Page::Invites, "server-settings-page-invites"),
			(Page::Integrations, "server-settings-page-integrations"),
		]
		.into_iter()
		.filter(|(page, _)| {
			(*page != Page::Integrations || can_integrate)
				&& (*page != Page::Invites || can_invites)
		})
		.collect();
		if compact {
			let labels: Vec<&str> = pages.iter().map(|(_, label)| *label).collect();
			let selected = pages
				.iter()
				.position(|(page, _)| *page == self.page)
				.unwrap_or(usize::MAX);
			if let Some(index) = design::segmented(ui, &labels, selected) {
				self.page = pages[index].0;
			}
		} else {
			ui.add(
				egui::Label::new(design::eyebrow(
					ui,
					&channel.name,
					design::palette(ui).muted,
				))
				.truncate(),
			);
			ui.add_space(12.0);
			for (page, label) in &pages {
				if crate::settings::nav_item(ui, label, self.page == *page).clicked() {
					self.page = *page;
				}
			}
			ui.add_space(16.0);
			ui.separator();
			ui.add_space(12.0);
		}
		ui.add_enabled_ui(can_delete && !self.integrations.has_changes(), |ui| {
			dialog::danger_nav_item(
				ui,
				if channel.kind == 4 {
					"channel-menu-navigation-delete-category"
				} else {
					"channel-menu-navigation-delete-channel"
				},
			)
		})
		.inner
		.clicked()
	}

	/// Load, permission and freshness notices around `add`, which runs once settings loaded.
	/// `gate` is `(allowed, pending, current)`.
	fn guarded(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
		(allowed, pending, current): (bool, bool, bool),
		add: impl FnOnce(&mut Self, &mut egui::Ui, &mut State, &mut Vec<Command>),
	) {
		if !allowed {
			dialog::notice(
				ui,
				dialog::Level::Warning,
				"channel-menu-show-you-no-longer-have-permission-to-manage-this-channel",
			);
		}
		if !self.loaded {
			if pending {
				self.pending_page(ui, state);
			} else {
				dialog::notice(
					ui,
					dialog::Level::Error,
					"channel-menu-show-channel-settings-could-not-be-loaded",
				);
				if ui
					.add_enabled_ui(allowed, |ui| {
						dialog::action(ui, "channel-menu-show-retry", dialog::Action::Neutral)
					})
					.inner
					.clicked() && let Some(command) =
					state.request_channel_action(self.channel, Action::Load)
				{
					commands.push(command);
				}
			}
		} else {
			add(self, ui, state, commands);
		}
		if let Some(status) = state.channel_action_status(self.channel) {
			dialog::notice(ui, dialog::Level::Error, status);
		}
		if self.loaded && !current {
			dialog::notice(
				ui,
				dialog::Level::Warning,
				"channel-menu-show-channel-settings-need-to-be-refreshed-before-saving-reloading-replaces",
			);
			if ui
				.add_enabled_ui(allowed && !pending, |ui| {
					dialog::action(
						ui,
						"channel-menu-show-reload-channel",
						dialog::Action::Neutral,
					)
				})
				.inner
				.clicked() && let Some(command) =
				state.request_channel_action(self.channel, Action::Load)
			{
				commands.push(command);
				self.loaded = false;
			}
		}
	}

	/// Calm local-first view while channel settings metadata refreshes in the background.
	fn pending_page(&self, ui: &mut egui::Ui, state: &State) {
		let colors = design::palette(ui);
		let channel = state.channel(self.channel);
		let category = channel.is_some_and(|c| c.kind == 4);
		match self.page {
			Page::Overview => {
				design::page_title(ui, "channel-menu-editor-overview");
				if let Some(ch) = channel {
					dialog::label(
						ui,
						if category {
							"channel-menu-overview-category-name"
						} else {
							"channel-menu-overview-channel-name"
						},
					);
					ui.label(
						egui::RichText::new(&ch.name)
							.size(14.0)
							.color(colors.text_strong),
					);
					ui.add_space(8.0);
				}
				ui.label(
					egui::RichText::new(crate::i18n::translate(
						"channel-menu-show-loading-channel-settings",
					))
					.size(13.0)
					.color(colors.muted),
				);
			}
			Page::Permissions => {
				design::page_title(ui, "server-roles-editor-permissions");
				ui.label(
					egui::RichText::new(crate::i18n::translate(
						"channel-menu-show-loading-channel-settings",
					))
					.size(13.0)
					.color(colors.muted),
				);
			}
			Page::Invites => {
				design::page_title(ui, "server-settings-page-invites");
				ui.label(
					egui::RichText::new(crate::i18n::translate(
						"server-invites-show-loading-invites",
					))
					.size(13.0)
					.color(colors.muted),
				);
			}
			Page::Integrations => {
				ui.set_max_width(ui.available_width().min(720.0));
				design::page_header(
					ui,
					"server-integrations-show-integrations-2",
					Some(
						"server-integrations-overview-manage-webhooks-and-followed-channels-posting-to-this-channel",
					),
					|_| {},
				);
				ui.label(
					egui::RichText::new(crate::i18n::translate(
						"channel-menu-show-loading-channel-settings",
					))
					.size(13.0)
					.color(colors.muted),
				);
			}
		}
	}

	/// Channel settings in the shared settings layer: page sidebar, page body and the
	/// unsaved-changes bar. Returns `(close requested, delete requested)`.
	fn settings(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		avatars: &mut crate::avatars::Avatars,
		commands: &mut Vec<Command>,
		gate: (bool, bool, bool),
		generation: u64,
	) -> (bool, bool) {
		let (allowed, pending, current) = gate;
		let Some(channel) = state.channel(self.channel).cloned() else {
			return (true, false);
		};
		let can_delete = state.can_manage_channel(channel.id)
			&& !pending
			&& !(self.integrations_opened && state.server_admin.saving);
		let can_integrate = state.can_manage_webhook_channel(self.guild, channel.id);
		let can_invites = state.can_view_channel_invites(channel.id)
			|| state.can_create_channel_invite(channel.id);
		if self.page == Page::Integrations && !can_integrate {
			self.page = Page::Overview;
		}
		if self.page == Page::Invites && !can_invites {
			self.page = Page::Overview;
		}
		let unsaved = self.loaded && self.draft != self.before;
		let mut delete = false;
		let close = dialog::SettingsShell::new(("channel-settings", generation))
			.save_bar(unsaved || self.submitted && pending)
			.show(ctx, |ui, region| match region {
				dialog::ShellRegion::Navigation { compact } => {
					delete |= self.navigation(
						ui,
						&channel,
						can_delete,
						can_invites,
						can_integrate,
						compact,
					);
				}
				dialog::ShellRegion::SaveBar => {
					dialog::save_bar_frame(ctx).show(ui, |ui| {
						self.save_bar(ui, state, commands, gate);
					});
				}
				dialog::ShellRegion::Body => {
					let mut body = |this: &mut Self, ui: &mut egui::Ui| {
						ui.spacing_mut().item_spacing.y = 10.0;
						this.guarded(ui, state, commands, gate, |this, ui, state, commands| {
							ui.add_enabled_ui(allowed && !pending && current, |ui| {
								this.page(ui, state, &channel, can_delete, avatars, commands);
							});
						});
						if state.demo {
							dialog::hint(ui, "channel-menu-show-offline-preview-no-server-changes");
						}
					};
					// The integration lists virtualize their rows and own the page scroll.
					if self.page == Page::Integrations && self.integrations.scrolls_itself() {
						dialog::fixed_width(ui, |ui| body(self, ui));
					} else {
						dialog::settings_page(ui, ("channel-settings-page", self.page), |ui| {
							body(self, ui);
						});
					}
				}
			});
		(close, delete)
	}

	/// Discord's "Careful — you have unsaved changes!" bar for the channel draft.
	fn save_bar(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
		(allowed, pending, current): (bool, bool, bool),
	) {
		let can_save =
			allowed
				&& self.loaded
				&& current && self.draft.valid()
				&& !pending && self.draft != self.before
				&& !self.integrations.has_changes()
				&& !(self.integrations_opened && state.server_admin.saving)
				&& (state.demo || state.gateway_connected);
		let (save, reset) = design::save_bar(
			ui,
			(self.submitted && pending).then_some("server-settings-save-bar-saving-changes"),
			can_save,
			!pending,
		);
		if reset {
			self.draft.clone_from(&self.before);
		}
		if save
			&& let Some(command) = state.request_channel_action(
				self.channel,
				Action::Edit {
					before: self.before.clone(),
					after: self.draft.clone(),
				},
			) {
			commands.push(command);
			self.submitted = true;
		}
	}

	/// The selected settings page, without scroll chrome.
	fn page(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		channel: &Channel,
		can_delete: bool,
		avatars: &mut crate::avatars::Avatars,
		commands: &mut Vec<Command>,
	) {
		match self.page {
			Page::Permissions => {
				design::page_title(ui, "server-roles-editor-permissions");
				if self
					.permissions
					.show(ui, state, channel, &mut self.draft.overwrites, commands)
				{
					self.submitted = true;
					self.sync_reloading = true;
				}
			}
			Page::Invites => {
				self.invites_page(ui, state, channel, avatars, commands);
			}
			Page::Integrations => {
				self.integrations
					.show(ui, state, self.guild, avatars, commands);
			}
			Page::Overview => {
				design::page_title(ui, "channel-menu-editor-overview");
				ui.add_enabled_ui(can_delete, |ui| {
					self.overview(ui, state, channel, commands);
					if matches!(channel.kind, 15 | 16) {
						self.forum
							.show(ui, state, self.guild, &mut self.draft, avatars);
					}
				});
			}
		}
	}
}

fn auto_archive_label(minutes: u32) -> &'static str {
	match minutes {
		60 => "polls-duration-1-hour",
		4320 => "polls-duration-3-days",
		10080 => "polls-duration-1-week",
		_ => "polls-duration-24-hours",
	}
}

fn invite_age_label(seconds: u32) -> &'static str {
	match seconds {
		0 => "server-invite-expiry-label-never",
		1800 => "server-invite-expiry-label-30-minutes",
		3600 => "server-invite-expiry-label-1-hour",
		21_600 => "server-invite-expiry-label-6-hours",
		43_200 => "server-invite-expiry-label-12-hours",
		86_400 => "server-invite-expiry-label-1-day",
		604_800 => "server-invite-expiry-label-7-days",
		_ => "server-invite-expiry-label-30-days",
	}
}

/// Text rows the topic field shows.
const TOPIC_ROWS: usize = 3;

pub(crate) fn toggle_row(ui: &mut egui::Ui, label: &str, value: &mut bool) -> egui::Response {
	let mut response = row(ui, label, true, false);
	if response.clicked() {
		*value = !*value;
		response.mark_changed();
	}
	response.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *value, label));
	let colors = design::palette(ui);
	let mark = egui::Rect::from_center_size(
		egui::pos2(response.rect.right() - 16.0, response.rect.center().y),
		egui::Vec2::splat(24.0),
	);
	ui.painter().rect(
		mark,
		4,
		if *value { colors.accent } else { colors.base },
		egui::Stroke::new(1.0, colors.border),
		egui::StrokeKind::Inside,
	);
	if *value {
		icons::paint(
			ui.painter(),
			icons::Icon::Check,
			mark.shrink(4.0),
			colors.text_strong,
		);
	}
	response
}

fn voice_bulk_targets(state: &State, guild: Id, source: Id, target: Option<Id>) -> Vec<Id> {
	let change = model::server_admin::VoiceChange::Move(target);
	state
		.voice
		.roster
		.iter()
		.filter(|entry| entry.guild == guild && entry.channel == source)
		.map(|entry| entry.participant.user)
		.filter(|&user| state.can_moderate_voice(guild, source, user, change))
		.take(MAX_VOICE_BULK_TARGETS)
		.collect()
}

pub(crate) fn row(ui: &mut egui::Ui, label: &str, enabled: bool, danger: bool) -> egui::Response {
	let colors = design::palette(ui);
	let label = crate::i18n::translate_if_key(label);
	ui.add_enabled(
		enabled,
		egui::Button::new(())
			.left_text(design::medium(ui, label, 14.0).color(if danger {
				colors.danger
			} else {
				colors.text
			}))
			.min_size(egui::vec2(ui.available_width(), 34.0))
			.frame_when_inactive(false)
			.corner_radius(4),
	)
}

/// Offline debug command: exercise the real selector, submit button and permission gate.
#[cfg(all(debug_assertions, feature = "demo"))]
pub(crate) fn debug_creation(mut state: State) {
	fn locate(shape: &egui::Shape, label: &str) -> Option<egui::Pos2> {
		match shape {
			egui::Shape::Text(text) if text.galley.job.text == label => {
				Some(text.galley.rect.translate(text.pos.to_vec2()).center())
			}
			egui::Shape::Vec(shapes) => shapes.iter().rev().find_map(|s| locate(s, label)),
			_ => None,
		}
	}
	let ctx = egui::Context::default();
	design::apply(&ctx);
	assert!(state.demo);
	let channel = state
		.channels
		.iter()
		.find(|c| state.can_manage_channel(c.id))
		.unwrap()
		.id;
	let guild = state.channel(channel).unwrap().guild;
	let mut menu = ChannelMenu::default();
	menu.preview_creation(channel, state.generation);
	let mut commands = Vec::new();
	let mut frame = |menu: &mut ChannelMenu, state: &mut State, events, label| {
		let output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(760.0, 760.0),
				)),
				events,
				..Default::default()
			},
			|ui| {
				menu.show(
					ui.ctx(),
					state,
					guild,
					&mut crate::avatars::Avatars::default(),
					&mut commands,
				);
			},
		);
		let position = output
			.shapes
			.iter()
			.rev()
			.find_map(|s| locate(&s.shape, label));
		output.drop_without_applying_deltas();
		position
	};
	let pointer = |pos, pressed| {
		vec![
			egui::Event::PointerMoved(pos),
			egui::Event::PointerButton {
				pos,
				button: egui::PointerButton::Primary,
				pressed,
				modifiers: egui::Modifiers::NONE,
			},
		]
	};
	frame(&mut menu, &mut state, vec![], "Announcement");
	let choice = frame(&mut menu, &mut state, vec![], "Announcement").unwrap();
	for pressed in [true, false] {
		frame(
			&mut menu,
			&mut state,
			pointer(choice, pressed),
			"Announcement",
		);
	}
	assert_eq!(
		menu.dialog.as_ref().unwrap().create_kind,
		CreateKind::Announcement
	);
	menu.dialog.as_mut().unwrap().draft.name = "announcements".into();
	let permissions = state.permissions.clone();
	let metadata = state.permissions.guilds.get_mut(&guild.unwrap()).unwrap();
	metadata.owner = Some(Id(u64::MAX));
	for role in metadata.roles.as_mut().unwrap() {
		role.bits &= !(model::permissions::MANAGE_CHANNELS | model::permissions::ADMINISTRATOR);
	}
	state.permissions.clear_cache();
	assert!(state.can_view(channel) && !state.can_manage_channel(channel));
	assert!(
		state
			.request_channel_action(
				channel,
				Action::Create {
					name: "announcements".into(),
					kind: CreateKind::Announcement,
					overwrites: None,
				}
			)
			.is_none()
	);
	frame(&mut menu, &mut state, vec![], "Create Channel");
	let submit = frame(&mut menu, &mut state, vec![], "Create Channel").unwrap();
	for pressed in [true, false] {
		frame(
			&mut menu,
			&mut state,
			pointer(submit, pressed),
			"Create Channel",
		);
	}
	assert!(!menu.dialog.as_ref().unwrap().submitted);
	state.permissions = permissions;
	state.clear_channel_action_result(channel);
	frame(&mut menu, &mut state, vec![], "Create Channel");
	let submit = frame(&mut menu, &mut state, vec![], "Create Channel").unwrap();
	for pressed in [true, false] {
		frame(
			&mut menu,
			&mut state,
			pointer(submit, pressed),
			"Create Channel",
		);
	}
	assert!(menu.dialog.as_ref().unwrap().submitted);
	assert!(matches!(commands.as_slice(), [Command::ChannelAction {
		action: Action::Create { name, kind: CreateKind::Announcement, .. }, ..
	}] if name == "announcements"));
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{Event, Modifiers, PointerButton, Pos2, Rect};
	use model::ChannelPreferences;

	fn labels(shape: &egui::Shape, output: &mut Vec<(String, Rect)>) {
		match shape {
			egui::Shape::Text(text) => output.push((
				text.galley.job.text.clone(),
				text.galley.rect.translate(text.pos.to_vec2()),
			)),
			egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| labels(s, output)),
			_ => {}
		}
	}
	fn pointer(pos: Pos2, button: PointerButton, pressed: bool) -> Vec<Event> {
		vec![
			Event::PointerMoved(pos),
			Event::PointerButton {
				pos,
				button,
				pressed,
				modifiers: Modifiers::NONE,
			},
		]
	}
	struct Harness {
		state: State,
		menu: ChannelMenu,
		prefs: ChannelPreferences,
		commands: Vec<Command>,
		copied: Vec<String>,
		width: f32,
	}
	impl Harness {
		fn frame(
			&mut self,
			ctx: &egui::Context,
			events: Vec<Event>,
		) -> (egui::Response, Vec<(String, Rect)>) {
			let mut row = None;
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(Rect::from_min_size(
						Pos2::ZERO,
						egui::vec2(self.width, 760.0),
					)),
					events,
					..Default::default()
				},
				|ui| {
					let response = ui.button("#getting-started");
					self.menu.context(
						&response,
						&self.state,
						self.state.channel(Id(20)).unwrap(),
						ShortcutView::new(&self.prefs, true),
					);
					row = Some(response);
					self.menu.show(
						ui.ctx(),
						&mut self.state,
						Some(Id(10)),
						&mut crate::avatars::Avatars::default(),
						&mut self.commands,
					);
				},
			);
			let mut text = vec![];
			for shape in &output.shapes {
				labels(&shape.shape, &mut text);
			}
			for command in &output.platform_output.commands {
				if let egui::OutputCommand::CopyText(value) = command {
					self.copied.push(value.clone());
				}
			}
			output.drop_without_applying_deltas();
			(row.unwrap(), text)
		}
		fn click(&mut self, ctx: &egui::Context, pos: Pos2, button: PointerButton) {
			for pressed in [true, false] {
				self.frame(ctx, pointer(pos, button, pressed));
			}
		}
	}
	#[test]
	fn channel_integrations_load_and_create_in_the_selected_channel() {
		use model::server_integrations::{Action as IntegrationAction, Snapshot};
		for (width, light) in [(1120.0, false), (720.0, true)] {
			let ctx = egui::Context::default();
			design::apply(&ctx);
			if light {
				ctx.set_visuals(egui::Visuals::light());
			}
			let mut state = test_support::chat_demo_state();
			let mut permissions = test_support::permission_snapshot(&state);
			for guild in &mut permissions.guilds {
				guild.owner = state.user.as_ref().map(|u| u.id);
			}
			state.permissions.replace(permissions).unwrap();
			let mut h = Harness {
				state,
				menu: ChannelMenu::default(),
				prefs: Default::default(),
				commands: vec![],
				copied: vec![],
				width,
			};
			h.menu.generation = h.state.generation;
			h.menu.requested = Some((Id(20), Intent::Dialog(Kind::Edit)));
			h.frame(&ctx, vec![]);
			let Command::ChannelAction {
				guild,
				channel,
				request,
				..
			} = h.commands.pop().unwrap()
			else {
				panic!()
			};
			h.state.apply(client_core::Envelope {
				generation: h.state.generation,
				event: client_core::Event::ChannelAction(
					client_core::channel_actions::Event::Finished {
						guild,
						channel,
						request,
						result: Ok(client_core::channel_actions::Outcome::Details(Edit {
							name: "getting-started".into(),
							..Default::default()
						})),
					},
				),
			});
			let (_, text) = h.frame(&ctx, vec![]);
			let nav = text.iter().find(|(s, _)| s == "Integrations").unwrap().1;
			assert!(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 760.0)).contains_rect(nav));
			h.click(&ctx, nav.center(), PointerButton::Primary);
			h.frame(&ctx, vec![]);
			let Command::ServerAdmin {
				request, action, ..
			} = h.commands.pop().unwrap()
			else {
				panic!()
			};
			assert!(matches!(
				*action,
				model::server_admin::Action::Integrations(IntegrationAction::Load {
					channel: Some(Id(20)),
					integrations: false,
					webhooks: true
				})
			));
			h.state.apply(client_core::Envelope {
				generation: h.state.generation,
				event: client_core::Event::ServerAdmin(client_core::server_admin::Event {
					guild,
					request,
					result: Ok(model::server_admin::Result::Integrations(Snapshot {
						guild,
						channel: Some(channel),
						integrations: None,
						webhooks: Some(vec![]),
					})),
				}),
			});
			h.frame(&ctx, vec![]);
			let (_, text) = h.frame(&ctx, vec![]);
			h.click(
				&ctx,
				text.iter()
					.find(|(s, _)| s == "Webhooks")
					.unwrap()
					.1
					.center(),
				PointerButton::Primary,
			);
			let (_, text) = h.frame(&ctx, vec![]);
			assert!(
				text.iter().any(|(s, _)| s == "No webhooks yet."),
				"width {width}: {text:?}"
			);
			h.click(
				&ctx,
				text.iter()
					.find(|(s, _)| {
						s == &crate::i18n::translate("server-integrations-show-create-webhook")
					})
					.unwrap()
					.1
					.center(),
				PointerButton::Primary,
			);
			if width < 850.0 {
				h.frame(
					&ctx,
					vec![
						Event::PointerMoved(egui::pos2(width / 2.0, 500.0)),
						Event::MouseWheel {
							phase: egui::TouchPhase::Move,
							source: egui::MouseWheelSource::Unknown,
							unit: egui::MouseWheelUnit::Point,
							delta: egui::vec2(0.0, -260.0),
							modifiers: Modifiers::NONE,
						},
					],
				);
			}
			let (_, text) = h.frame(&ctx, vec![]);
			let save = text
				.iter()
				.find(|(s, _)| s == &crate::i18n::translate("profile-edit-show-save-changes"))
				.unwrap()
				.1;
			assert!(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 760.0)).contains_rect(save));
			h.click(&ctx, save.center(), PointerButton::Primary);
			assert!(h.commands.iter().any(|c| matches!(c, Command::ServerAdmin { action, .. } if matches!(action.as_ref(), model::server_admin::Action::Integrations(IntegrationAction::CreateWebhook { scope: Some(Id(20)), channel: Id(20), .. })))), "width {width}; commands {}; text {text:?}; error {:?}", h.commands.len(), h.state.server_admin.error);
		}
	}

	#[test]
	fn settings_pages_keep_one_modal_size_and_align_permission_toggles() {
		use model::server_integrations::Snapshot;
		for width in [1280.0, 1120.0, 760.0, 640.0] {
			let ctx = egui::Context::default();
			design::apply(&ctx);
			let mut state = test_support::chat_demo_state();
			let mut permissions = test_support::permission_snapshot(&state);
			for guild in &mut permissions.guilds {
				guild.owner = state.user.as_ref().map(|u| u.id);
			}
			state.permissions.replace(permissions).unwrap();
			let mut h = Harness {
				state,
				menu: ChannelMenu::default(),
				prefs: Default::default(),
				commands: vec![],
				copied: vec![],
				width,
			};
			h.menu.generation = h.state.generation;
			h.menu.requested = Some((Id(20), Intent::Dialog(Kind::Edit)));
			h.frame(&ctx, vec![]);
			let Command::ChannelAction {
				guild,
				channel,
				request,
				..
			} = h.commands.pop().unwrap()
			else {
				panic!()
			};
			h.state.apply(client_core::Envelope {
				generation: h.state.generation,
				event: client_core::Event::ChannelAction(
					client_core::channel_actions::Event::Finished {
						guild,
						channel,
						request,
						result: Ok(client_core::channel_actions::Outcome::Details(Edit {
							name: "getting-started".into(),
							..Default::default()
						})),
					},
				),
			});
			let area = egui::Id::unique(("channel-settings", h.state.generation));
			let delete_label = crate::i18n::translate("channel-menu-navigation-delete-channel");
			let measure = |h: &mut Harness| {
				for _ in 0..3 {
					h.frame(&ctx, vec![]);
				}
				let (_, text) = h.frame(&ctx, vec![]);
				let rect = ctx.memory(|memory| memory.area_rect(area)).unwrap();
				let delete = text
					.iter()
					.find(|(s, _)| *s == delete_label)
					.unwrap_or_else(|| panic!("width {width}: no Delete Channel in {text:?}"))
					.1;
				(rect, delete, text)
			};
			let (overview, delete, _) = measure(&mut h);
			let mut sizes = vec![("Overview", overview, delete)];
			for page in ["Permissions", "Integrations"] {
				let (_, text) = h.frame(&ctx, vec![]);
				let tab = text.iter().find(|(s, _)| s == page).unwrap().1;
				h.click(&ctx, tab.center(), PointerButton::Primary);
				if page == "Integrations"
					&& let Some(Command::ServerAdmin { request, .. }) = h.commands.pop()
				{
					h.state.apply(client_core::Envelope {
						generation: h.state.generation,
						event: client_core::Event::ServerAdmin(client_core::server_admin::Event {
							guild,
							request,
							result: Ok(model::server_admin::Result::Integrations(Snapshot {
								guild,
								channel: Some(channel),
								integrations: None,
								webhooks: Some(vec![]),
							})),
						}),
					});
				}
				let (rect, delete, text) = measure(&mut h);
				if page == "Permissions" {
					let toggles = |text: &[(String, Rect)]| {
						text.iter()
							.filter(|(s, _)| s == "\u{2713}")
							.map(|(_, r)| r.right())
							.collect::<Vec<f32>>()
					};
					let mut rights = toggles(&text);
					// Scroll the page so rows further down the list are measured too.
					for _ in 0..4 {
						let (_, text) = h.frame(
							&ctx,
							vec![
								Event::PointerMoved(rect.center()),
								Event::MouseWheel {
									phase: egui::TouchPhase::Move,
									source: egui::MouseWheelSource::Unknown,
									unit: egui::MouseWheelUnit::Point,
									delta: egui::vec2(0.0, -300.0),
									modifiers: Modifiers::NONE,
								},
							],
						);
						rights.extend(toggles(&text));
					}
					assert!(rights.len() > 6, "width {width}: {rights:?}");
					assert!(
						rights.iter().all(|x| (x - rights[0]).abs() < 0.5),
						"width {width}: toggles drift {rights:?}"
					);
					assert!(rights[0] < rect.right(), "width {width}: toggles outside");
				}
				sizes.push((page, rect, delete));
			}
			let (_, first, first_delete) = sizes[0];
			for (page, rect, delete) in &sizes {
				assert!(
					(rect.size() - first.size()).length() < 0.5,
					"width {width}: {page} {rect:?} != Overview {first:?}"
				);
				// The page list stays put; only the page body changes.
				assert!(
					(delete.min - first_delete.min).length() < 0.5,
					"width {width}: {page} moved Delete Channel {delete:?} != {first_delete:?}"
				);
			}

			// An edit raises the unsaved-changes bar without resizing the layer; Reset drops it.
			let careful =
				crate::i18n::translate("design-save-bar-careful-you-have-unsaved-changes");
			let reset = crate::i18n::translate("design-save-bar-reset");
			let save = crate::i18n::translate("design-save-bar-save-changes");
			let has = |text: &[(String, Rect)], label: &str| {
				text.iter().find(|(s, _)| s == label).map(|(_, rect)| *rect)
			};
			let (_, _, text) = measure(&mut h);
			assert!(
				has(&text, &careful).is_none(),
				"width {width}: clean draft shows the bar"
			);
			h.menu.dialog.as_mut().unwrap().draft.name.push_str("-x");
			let (rect, _, text) = measure(&mut h);
			assert!((rect.size() - first.size()).length() < 0.5);
			let bar = has(&text, &careful).expect("unsaved changes bar");
			assert!(
				rect.contains_rect(bar),
				"width {width}: bar outside {bar:?}"
			);
			h.click(
				&ctx,
				has(&text, &reset).unwrap().center(),
				PointerButton::Primary,
			);
			let (_, _, text) = measure(&mut h);
			let dialog = h.menu.dialog.as_ref().unwrap();
			assert_eq!(dialog.draft, dialog.before);
			assert!(
				has(&text, &careful).is_none(),
				"width {width}: reset kept the bar"
			);

			// Save submits the draft and keeps the settings open on the saved baseline.
			h.menu.dialog.as_mut().unwrap().draft.name = "renamed".into();
			let (_, _, text) = measure(&mut h);
			h.click(
				&ctx,
				has(&text, &save).unwrap().center(),
				PointerButton::Primary,
			);
			let Some(Command::ChannelAction {
				request,
				action: Action::Edit { after, .. },
				..
			}) = h.commands.pop()
			else {
				panic!("width {width}: save must issue an edit")
			};
			assert_eq!(after.name, "renamed");
			h.state.apply(client_core::Envelope {
				generation: h.state.generation,
				event: client_core::Event::ChannelAction(
					client_core::channel_actions::Event::Finished {
						guild,
						channel,
						request,
						result: Ok(client_core::channel_actions::Outcome::Channel {
							channel: Box::new(model::Channel {
								name: "renamed".into(),
								..h.state.channel(channel).unwrap().clone()
							}),
							permissions: None,
						}),
					},
				),
			});
			h.frame(&ctx, vec![]);
			// The service echo can retire the cached snapshot; the layer then reloads it.
			if let Some(Command::ChannelAction {
				request,
				action: Action::Load,
				..
			}) = h.commands.pop()
			{
				h.state.apply(client_core::Envelope {
					generation: h.state.generation,
					event: client_core::Event::ChannelAction(
						client_core::channel_actions::Event::Finished {
							guild,
							channel,
							request,
							result: Ok(client_core::channel_actions::Outcome::Details(after)),
						},
					),
				});
			}
			let (_, _, text) = measure(&mut h);
			assert!(h.state.channel_action_status(channel).is_none());
			let dialog = h
				.menu
				.dialog
				.as_ref()
				.expect("settings stay open after saving");
			assert!(dialog.loaded && dialog.draft == dialog.before && !dialog.submitted);
			assert!(
				has(&text, &careful).is_none(),
				"width {width}: saved draft kept the bar"
			);

			// Closing with unsaved edits asks first.
			h.menu.dialog.as_mut().unwrap().draft.name.push_str("-y");
			h.frame(
				&ctx,
				vec![Event::Key {
					key: egui::Key::Escape,
					physical_key: None,
					pressed: true,
					repeat: false,
					modifiers: Modifiers::NONE,
				}],
			);
			let (_, _, text) = measure(&mut h);
			assert!(h.menu.dialog.as_ref().is_some_and(|d| d.discard));
			assert!(has(&text, &crate::i18n::translate("channel-menu-discard-title")).is_some());
		}
	}

	#[test]
	fn create_channel_selects_type_before_submitting() {
		for (kind, label, width, light) in [
			(CreateKind::Text, "Text", 1120.0, false),
			(CreateKind::Voice, "Voice", 760.0, true),
			(CreateKind::Forum, "Forum", 320.0, false),
		] {
			let ctx = egui::Context::default();
			design::apply(&ctx);
			ctx.set_visuals(if light {
				egui::Visuals::light()
			} else {
				egui::Visuals::dark()
			});
			let mut state = test_support::chat_demo_state();
			state
				.channels
				.iter_mut()
				.find(|c| c.id == Id(20))
				.unwrap()
				.kind = 4;
			let mut permissions = test_support::permission_snapshot(&state);
			for guild in &mut permissions.guilds {
				guild.owner = state.user.as_ref().map(|u| u.id);
			}
			state.permissions.replace(permissions).unwrap();
			let mut h = Harness {
				state,
				menu: ChannelMenu::default(),
				prefs: Default::default(),
				commands: vec![],
				copied: vec![],
				width,
			};
			let (row, _) = h.frame(&ctx, vec![]);
			h.click(&ctx, row.rect.center(), PointerButton::Secondary);
			let (_, text) = h.frame(&ctx, vec![]);
			h.click(
				&ctx,
				text.iter()
					.find(|(s, _)| s == "Create Channel")
					.unwrap()
					.1
					.center(),
				PointerButton::Primary,
			);
			let (_, text) = h.frame(&ctx, vec![]);
			assert!(text.iter().any(|(s, _)| s == "CHANNEL NAME"));
			assert!(!text.iter().any(|(s, _)| s == "CATEGORY NAME"));
			let viewport = Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 760.0));
			for choice in ["Text", "Voice", "Forum"] {
				assert!(viewport.contains_rect(text.iter().find(|(s, _)| s == choice).unwrap().1));
			}
			h.click(
				&ctx,
				text.iter().find(|(s, _)| s == label).unwrap().1.center(),
				PointerButton::Primary,
			);
			assert_eq!(h.menu.dialog.as_ref().unwrap().create_kind, kind);
			assert!(h.commands.is_empty());
			h.menu.dialog.as_mut().unwrap().draft.name = "new-space".into();
			let (_, text) = h.frame(&ctx, vec![]);
			let submit = text
				.iter()
				.rev()
				.find(|(s, _)| s == "Create Channel")
				.unwrap()
				.1;
			assert!(viewport.contains_rect(submit));
			h.click(&ctx, submit.center(), PointerButton::Primary);
			assert!(matches!(h.commands.as_slice(), [Command::ChannelAction {
				action: Action::Create { name, kind: sent, .. }, ..
			}] if name == "new-space" && *sent == kind));
		}
	}

	#[test]
	fn category_and_channel_permissions_load_edit_and_submit_a_preserved_snapshot() {
		use client_core::channel_actions::{Event as ChannelEvent, Outcome};
		use model::permissions as p;
		for (kind, width) in [(4, 1120.0), (0, 720.0), (2, 1120.0)] {
			let ctx = egui::Context::default();
			design::apply(&ctx);
			let mut state = test_support::chat_demo_state();
			state
				.channels
				.iter_mut()
				.find(|c| c.id == Id(20))
				.unwrap()
				.kind = kind;
			let mut permissions = test_support::permission_snapshot(&state);
			for guild in &mut permissions.guilds {
				guild.owner = state.user.as_ref().map(|u| u.id);
			}
			state.permissions.replace(permissions).unwrap();
			let mut h = Harness {
				state,
				menu: ChannelMenu::default(),
				prefs: Default::default(),
				commands: vec![],
				copied: vec![],
				width,
			};
			let (row, _) = h.frame(&ctx, vec![]);
			h.click(&ctx, row.rect.center(), PointerButton::Secondary);
			let (_, text) = h.frame(&ctx, vec![]);
			let label = if kind == 4 {
				"Edit Category"
			} else {
				"Edit Channel"
			};
			h.click(
				&ctx,
				text.iter().find(|(s, _)| s == label).unwrap().1.center(),
				PointerButton::Primary,
			);
			let Command::ChannelAction {
				guild,
				channel,
				request,
				action: Action::Load,
			} = h.commands.pop().unwrap()
			else {
				panic!("open must load fresh settings")
			};
			let preserved = p::Overwrite {
				id: Id(88),
				kind: 1,
				allow: 1 << 90,
				deny: p::SEND_MESSAGES,
			};
			let before = Edit {
				name: "information".into(),
				overwrites: vec![preserved],
				..Default::default()
			};
			h.state.apply(client_core::Envelope {
				generation: h.state.generation,
				event: client_core::Event::ChannelAction(ChannelEvent::Finished {
					guild,
					channel,
					request,
					result: Ok(Outcome::Details(before.clone())),
				}),
			});
			let (_, text) = h.frame(&ctx, vec![]);
			h.click(
				&ctx,
				text.iter()
					.find(|(s, _)| s == "Permissions")
					.unwrap()
					.1
					.center(),
				PointerButton::Primary,
			);
			let (_, text) = h.frame(&ctx, vec![]);
			let private = if kind == 4 {
				"Private Category"
			} else {
				"Private Channel"
			};
			let rect = text.iter().find(|(s, _)| s == private).unwrap().1;
			assert!(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 760.0)).contains_rect(rect));
			h.click(&ctx, rect.center(), PointerButton::Primary);
			let (_, text) = h.frame(&ctx, vec![]);
			h.click(
				&ctx,
				text.iter()
					.find(|(s, _)| s == "Member 88")
					.unwrap()
					.1
					.center(),
				PointerButton::Primary,
			);
			let (_, text) = h.frame(&ctx, vec![]);
			h.click(
				&ctx,
				text.iter()
					.find(|(s, _)| s == "\u{2713}")
					.unwrap()
					.1
					.center(),
				PointerButton::Primary,
			);
			let (_, text) = h.frame(&ctx, vec![]);
			let save = text
				.iter()
				.find(|(s, _)| s == &crate::i18n::translate("design-save-bar-save-changes"))
				.unwrap()
				.1;
			assert!(Rect::from_min_size(Pos2::ZERO, egui::vec2(width, 760.0)).contains_rect(save));
			h.click(&ctx, save.center(), PointerButton::Primary);
			let Command::ChannelAction {
				action: Action::Edit {
					before: sent_before,
					after,
				},
				..
			} = h.commands.pop().unwrap()
			else {
				panic!("save must issue an edit")
			};
			assert_eq!(sent_before, before);
			assert!(after.overwrites.contains(&p::Overwrite {
				allow: preserved.allow | p::VIEW_CHANNEL,
				..preserved
			}));
			assert!(
				after.overwrites.iter().any(|o| o.id == guild
					&& o.kind == 0 && o.deny & p::VIEW_CHANNEL != 0
					&& o.allow & p::VIEW_CHANNEL == 0)
			);
			assert_eq!(after.name, before.name);
			assert!(h.commands.is_empty());
		}
	}

	/// Verify clicking inside the Add Role or Member search input retains the open popup.
	#[test]
	fn channel_permissions_add_target_popup_search_click_retains_open_popup() {
		use client_core::channel_actions::{Event as ChannelEvent, Outcome};
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut state = test_support::chat_demo_state();
		// Channel 20 is in guild 10
		state
			.channels
			.iter_mut()
			.find(|c| c.id == Id(20))
			.unwrap()
			.kind = 2; // Voice channel
		let mut permissions = test_support::permission_snapshot(&state);
		for guild in &mut permissions.guilds {
			guild.owner = state.user.as_ref().map(|u| u.id);
		}
		state.permissions.replace(permissions).unwrap();
		let mut h = Harness {
			state,
			menu: ChannelMenu::default(),
			prefs: Default::default(),
			commands: vec![],
			copied: vec![],
			width: 1120.0,
		};
		let (row, _) = h.frame(&ctx, vec![]);
		h.click(&ctx, row.rect.center(), PointerButton::Secondary);
		let (_, text) = h.frame(&ctx, vec![]);
		let edit_label = text.iter().find(|(s, _)| s == "Edit Channel").unwrap().1;
		h.click(&ctx, edit_label.center(), PointerButton::Primary);

		let Command::ChannelAction {
			guild,
			channel,
			request,
			action: Action::Load,
		} = h.commands.pop().unwrap()
		else {
			panic!("open must load fresh settings");
		};
		h.state.apply(client_core::Envelope {
			generation: h.state.generation,
			event: client_core::Event::ChannelAction(ChannelEvent::Finished {
				guild,
				channel,
				request,
				result: Ok(Outcome::Details(Edit {
					name: "voice".into(),
					..Default::default()
				})),
			}),
		});

		let (_, text) = h.frame(&ctx, vec![]);
		let perm_tab = text.iter().find(|(s, _)| s == "Permissions").unwrap().1;
		h.click(&ctx, perm_tab.center(), PointerButton::Primary);

		let (_, text) = h.frame(&ctx, vec![]);
		let add_button = text
			.iter()
			.find(|(s, _)| {
				s == &crate::i18n::translate("channel-permissions-targets-add-role-or-member")
			})
			.unwrap()
			.1;
		h.click(&ctx, add_button.center(), PointerButton::Primary);

		let (_, text) = h.frame(&ctx, vec![]);
		let search_hint =
			crate::i18n::translate("channel-permissions-targets-search-roles-or-loaded-members");
		let search_entry = text.iter().find(|(s, _)| s == &search_hint);
		assert!(search_entry.is_some(), "popup must open with search field");
		let search_rect = search_entry.unwrap().1;

		// Click inside the search text field
		h.click(&ctx, search_rect.center(), PointerButton::Primary);

		let (_, text_after_click) = h.frame(&ctx, vec![]);
		assert!(
			text_after_click.iter().any(|(s, _)| s == &search_hint),
			"clicking inside search field must not dismiss the Add Role or Member popup"
		);
	}

	#[test]
	fn context_menu_keyboard_mouse_permissions_and_delete_confirmation() {
		for light in [false, true] {
			for action in [
				"Add To Favorites",
				"Copy Channel ID",
				"Invite to Channel",
				"Delete Channel",
			] {
				let ctx = egui::Context::default();
				design::apply(&ctx);
				ctx.set_visuals(if light {
					egui::Visuals::light()
				} else {
					egui::Visuals::dark()
				});
				let mut state = test_support::chat_demo_state();
				let mut permissions = test_support::permission_snapshot(&state);
				for guild in &mut permissions.guilds {
					guild.owner = state.user.as_ref().map(|u| u.id);
				}
				state.permissions.replace(permissions).unwrap();
				let mut h = Harness {
					state,
					menu: ChannelMenu::default(),
					prefs: ChannelPreferences::default(),
					commands: vec![],
					copied: vec![],
					width: 320.0,
				};
				let (row, _) = h.frame(&ctx, vec![]);
				if light {
					row.request_focus();
					h.frame(
						&ctx,
						vec![Event::Key {
							key: egui::Key::F10,
							physical_key: None,
							pressed: true,
							repeat: false,
							modifiers: Modifiers::SHIFT,
						}],
					);
				} else {
					h.click(&ctx, row.rect.center(), PointerButton::Secondary);
				}
				let (_, text) = h.frame(&ctx, vec![]);
				for expected in [
					"Mark As Read",
					"Add To Favorites",
					"Invite to Channel",
					"Copy Link",
					"Mute Channel",
					"Notification Settings",
					"Edit Channel",
					"Duplicate Channel",
					"Create Channel",
					"Delete Channel",
					"Copy Channel ID",
				] {
					let rect = text
						.iter()
						.find(|(label, _)| label == expected)
						.unwrap_or_else(|| panic!("Missing {expected}: {text:?}"))
						.1;
					assert!(
						Rect::from_min_size(Pos2::ZERO, egui::vec2(320.0, 760.0))
							.contains_rect(rect),
						"{expected} stays inside the viewport: {rect:?}"
					);
				}
				assert!(h.commands.is_empty());
				h.click(
					&ctx,
					text.iter()
						.find(|(label, _)| label == action)
						.unwrap()
						.1
						.center(),
					PointerButton::Primary,
				);
				assert!(
					h.commands.is_empty(),
					"Opening a dialog does not send a destructive action"
				);
				match action {
					"Add To Favorites" => assert_eq!(
						h.menu.shortcut_requested,
						Some(crate::shortcuts::Intent {
							channel: Id(20),
							kind: Shortcut::Favorite,
							on: true,
						})
					),
					"Copy Channel ID" => assert_eq!(h.copied, ["20"]),
					"Invite to Channel" => {
						assert_eq!(h.menu.invite_requested, Some((Id(10), Id(20))))
					}
					_ => {
						let (_, text) = h.frame(&ctx, vec![]);
						h.click(
							&ctx,
							text.iter()
								.find(|(label, _)| label == "Delete Channel")
								.unwrap()
								.1
								.center(),
							PointerButton::Primary,
						);
						assert_eq!(h.commands.len(), 1);
						assert!(matches!(
							&h.commands[0],
							Command::ChannelAction {
								channel: Id(20),
								action: Action::Delete,
								..
							}
						));
						h.state.generation += 1;
						h.frame(&ctx, vec![]);
						assert!(h.menu.dialog.is_none());
					}
				}
				// A fresh menu with unknown permissions never exposes administrative actions.
				egui::Popup::close_all(&ctx);
				h.state.permissions = Default::default();
				let (row, _) = h.frame(&ctx, vec![]);
				h.click(&ctx, row.rect.center(), PointerButton::Secondary);
				let (_, text) = h.frame(&ctx, vec![]);
				for hidden in [
					"Invite to Channel",
					"Edit Channel",
					"Duplicate Channel",
					"Create Channel",
					"Delete Channel",
				] {
					assert!(!text.iter().any(|(label, _)| label == hidden));
				}
			}
		}
	}

	#[test]
	fn voice_channel_settings_renders_controls_and_submits_voice_edit() {
		use client_core::channel_actions::{Event as ChannelEvent, Outcome, VoiceEdit};
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut state = test_support::chat_demo_state();
		state
			.channels
			.iter_mut()
			.find(|c| c.id == Id(20))
			.unwrap()
			.kind = 2;
		let mut permissions = test_support::permission_snapshot(&state);
		for guild in &mut permissions.guilds {
			guild.owner = state.user.as_ref().map(|u| u.id);
		}
		state.permissions.replace(permissions).unwrap();
		let mut h = Harness {
			state,
			menu: ChannelMenu::default(),
			prefs: Default::default(),
			commands: vec![],
			copied: vec![],
			width: 1120.0,
		};
		h.menu.generation = h.state.generation;
		h.menu.requested = Some((Id(20), Intent::Dialog(Kind::Edit)));
		h.frame(&ctx, vec![]);
		let Command::ChannelAction {
			guild,
			channel,
			request,
			action: Action::Load,
		} = h.commands.pop().unwrap()
		else {
			panic!("open must load fresh settings");
		};
		let before = Edit {
			name: "Lounge".into(),
			voice: Some(Box::new(VoiceEdit::default())),
			..Default::default()
		};
		h.state.apply(client_core::Envelope {
			generation: h.state.generation,
			event: client_core::Event::ChannelAction(ChannelEvent::Finished {
				guild,
				channel,
				request,
				result: Ok(Outcome::Details(before.clone())),
			}),
		});

		let (_, text) = h.frame(&ctx, vec![]);
		for expected in [
			"BITRATE",
			"64 kbps",
			"USER LIMIT",
			"Unlimited",
			"REGION OVERRIDE",
			"Automatic",
			"VIDEO QUALITY",
			"720p Full",
		] {
			assert!(
				text.iter().any(|(s, _)| s == expected),
				"missing voice channel setting label {expected:?} in {text:?}"
			);
		}

		// Click "720p Full" radio row and save changes.
		let full_rect = text.iter().find(|(s, _)| s == "720p Full").unwrap().1;
		h.click(&ctx, full_rect.center(), PointerButton::Primary);
		h.frame(&ctx, vec![]);
		let (_, text) = h.frame(&ctx, vec![]);
		let save = text
			.iter()
			.find(|(s, _)| s == &crate::i18n::translate("design-save-bar-save-changes"))
			.unwrap()
			.1;
		h.click(&ctx, save.center(), PointerButton::Primary);

		let Command::ChannelAction {
			action: Action::Edit {
				before: sent_before,
				after,
			},
			..
		} = h.commands.pop().unwrap()
		else {
			panic!("save must issue Action::Edit");
		};
		assert_eq!(sent_before, before);
		assert_eq!(
			after.voice.as_deref().unwrap().video_quality_mode,
			model::voice_channel::VideoQualityMode::Full
		);
	}

	#[test]
	fn thread_context_after_generation_bump_clears_stale_dialog() {
		let ctx = egui::Context::default();
		let mut state = test_support::demo_state();
		let thread = state
			.channels
			.iter()
			.find(|c| matches!(c.kind, 10..=12) && state.is_thread_channel(c.id))
			.cloned()
			.expect("demo state includes a thread channel");
		let mut menu = ChannelMenu {
			generation: state.generation,
			dialog: Some(Dialog {
				guild: Id(10),
				channel: Id(20),
				kind: Kind::Delete,
				create_kind: CreateKind::Text,
				create_private: false,
				create_roles: Vec::new(),
				create_members: Vec::new(),
				create_search: String::new(),
				create_member_id: String::new(),
				page: Page::Overview,
				draft: Edit::default(),
				before: Edit::default(),
				voice_status_draft: String::new(),
				voice_status_submitted: false,
				sync_reloading: false,
				loaded: true,
				submitted: false,
				discard: false,
				permissions: Default::default(),
				forum: Default::default(),
				integrations: Default::default(),
				integrations_opened: false,
				invite_options: Default::default(),
				invite_revoke: None,
				invite_copied: None,
			}),
			..Default::default()
		};
		state.generation += 1;
		let prefs = Default::default();
		let output = ctx.run_ui(Default::default(), |ui| {
			let response = ui.allocate_response(egui::vec2(100.0, 24.0), egui::Sense::click());
			menu.context(&response, &state, &thread, ShortcutView::new(&prefs, true));
		});
		output.drop_without_applying_deltas();
		assert!(
			menu.dialog.is_none(),
			"thread context on a new session generation must reset stale dialogs"
		);
		assert_eq!(menu.generation, state.generation);
	}
}
