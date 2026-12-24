//! Shared user actions; rendering only records intent, dispatched after borrowed rows finish.
use crate::shortcuts::{Intent, ShortcutView};
use client_core::{Command, State};
use model::{Shortcut, User};

/// The conversation a user row belongs to. Plugin user actions receive it with the user, so
/// a row outside the open conversation never reports that conversation's IDs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Place {
	/// A row inside the open conversation, such as a message author or a member.
	Open,
	/// A row for a specific conversation, such as a sidebar DM or a voice channel.
	Conversation(model::Id),
	/// A row with no conversation, such as the friends list or your own account panel.
	Nowhere,
}

impl Place {
	/// The row's conversation, with `Open` resolved to the selected one.
	fn channel(self, state: &State) -> Option<model::Id> {
		match self {
			Self::Open => state.selected,
			Self::Conversation(id) => Some(id),
			Self::Nowhere => None,
		}
	}
}

#[derive(Clone, PartialEq, Eq)]
pub enum Action {
	Note(User),
	Nickname(User),
	GuildNickname {
		guild: model::Id,
		user: User,
	},
	Mention(User),
	Message(User),
	StartCall(User),
	AddFriend(User),
	RemoveFriend(model::Id),
	CancelFriendRequest(model::Id),
	AcceptFriend(model::Id),
	InviteToServer {
		guild: model::Id,
		user: model::Id,
	},
	RemoveFromGroup {
		channel: model::Id,
		user: model::Id,
	},
	TransferGroupOwner {
		channel: model::Id,
		owner: model::Id,
	},
	MarkRead(model::Id),
	CloseDm(model::Id),
	Block {
		user: model::Id,
		blocked: bool,
	},
	Ignore {
		user: model::Id,
		ignored: bool,
	},
	Mute {
		channel: model::Id,
		muted: bool,
		duration: Option<u32>,
	},
	VoiceLocalMute {
		user: model::Id,
		muted: bool,
	},
	VoiceLocalVolume {
		user: model::Id,
		volume: u16,
	},
	MessageRequest {
		channel: model::Id,
		accept: bool,
	},
	SetRole {
		guild: model::Id,
		user: model::Id,
		role: model::Id,
		assigned: bool,
	},
	Shortcut(Intent),
	OpenSplit(model::Id),
	/// Opens the timeout, kick or ban confirmation for a server member.
	Moderate {
		guild: model::Id,
		user: User,
		kind: crate::moderation::Kind,
	},
	/// Applies a voice moderation change (such as Server Deafen / Undeafen) to a member.
	VoiceModeration {
		guild: model::Id,
		channel: model::Id,
		user: model::Id,
		change: model::server_admin::VoiceChange,
	},
	/// Opens the user's high-resolution avatar in the full-resolution media viewer.
	ViewAvatar(User),
	/// Opens the user's high-resolution banner in the full-resolution media viewer.
	ViewBanner {
		user_name: String,
		url: String,
	},
	/// Invokes a User (`type 2`) context-menu application command targeting `target`.
	ContextCommand {
		command: model::Id,
		target: model::Id,
	},
}
impl std::fmt::Debug for Action {
	fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
		f.write_str("User menu action")
	}
}

pub(super) fn prepare(action: Action, state: &mut State) -> Option<Command> {
	match action {
		Action::Note(_)
		| Action::Nickname(_)
		| Action::GuildNickname { .. }
		| Action::Shortcut(_)
		| Action::OpenSplit(_)
		| Action::Mention(_)
		| Action::Message(_)
		| Action::StartCall(_)
		| Action::Moderate { .. }
		| Action::ViewAvatar(_)
		| Action::ViewBanner { .. }
		| Action::ContextCommand { .. }
		| Action::VoiceLocalMute { .. }
		| Action::VoiceLocalVolume { .. } => None,
		Action::AddFriend(user) => state.add_profile_friend(user.id),
		Action::RemoveFriend(user) => state.remove_friend(user),
		Action::CancelFriendRequest(user) => state.cancel_friend_request(user),
		Action::AcceptFriend(user) => state.resolve_friend_request(user, true),
		Action::InviteToServer { guild, user } => state.invite_user_to_server(guild, user),
		Action::RemoveFromGroup { channel, user } => state.remove_group_recipient(channel, user),
		Action::TransferGroupOwner { channel, owner } => state.transfer_group_owner(channel, owner),
		Action::MarkRead(channel) => state.prepare_mark_channel_read(channel),
		Action::CloseDm(channel) => state.close_dm(channel),
		Action::Block { user, blocked } => state.set_user_blocked(user, blocked),
		Action::Ignore { user, ignored } => state.set_user_ignored(user, ignored),
		Action::Mute {
			channel,
			muted,
			duration,
		} => state.set_dm_muted_for(channel, muted, duration),
		Action::MessageRequest { channel, accept } => {
			state.resolve_message_request(channel, accept)
		}
		Action::SetRole {
			guild,
			user,
			role,
			assigned,
		} => state.request_server_admin(
			guild,
			model::server_admin::Action::SetRole {
				user,
				role,
				assigned,
			},
		),
		Action::VoiceModeration {
			guild,
			channel,
			user,
			change,
		} => state.request_server_admin(
			guild,
			model::server_admin::Action::Voice {
				user,
				channel,
				change,
			},
		),
	}
}

pub(super) fn popup(response: &egui::Response, id: egui::Id) -> egui::Popup<'_> {
	let keyboard = response.has_focus()
		&& response
			.ctx
			.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::F10));
	let passive = !response.sense.senses_click();
	let pointer_opened = if passive {
		response.container_secondary_clicked()
	} else {
		response.secondary_clicked()
	};
	let mut popup = if passive {
		egui::Popup::menu(response)
			.open_memory(if pointer_opened {
				Some(egui::SetOpenCommand::Bool(true))
			} else if response.container_clicked() {
				Some(egui::SetOpenCommand::Bool(false))
			} else {
				None
			})
			.at_pointer_fixed()
	} else {
		egui::Popup::context_menu(response)
	}
	.id(id);
	if keyboard {
		popup = popup
			.open_memory(Some(egui::SetOpenCommand::Bool(true)))
			.at_position(response.rect.right_bottom());
	} else if !pointer_opened && egui::Popup::position_of_id(&response.ctx, id).is_none() {
		// Keyboard-opened menus have no remembered pointer position.
		popup = popup.at_position(response.rect.right_bottom());
	}
	popup
}

/// Opens a user's context menu from `response`; `place` is the conversation of that row.
pub(super) fn show(
	response: &egui::Response,
	state: &State,
	user: &User,
	place: Place,
	profile: &mut crate::profiles::ProfileSession,
	action: &mut Option<Action>,
) {
	show_with_pin(response, state, user, place, profile, action, None);
}

/// `view` is `Some` only where the row is a direct message, so Pin DM stays off member lists.
pub(super) fn show_with_pin(
	response: &egui::Response,
	state: &State,
	user: &User,
	place: Place,
	profile: &mut crate::profiles::ProfileSession,
	action: &mut Option<Action>,
	view: Option<ShortcutView<'_>>,
) {
	popup(response, egui::Popup::default_response_id(response))
		.show(|ui| contents(ui, state, user, place, profile, action, view));
}

const VOICE_AVAILABLE: &str = "user-menu-voice-available";
const APP_COMMANDS_LOAD_REQUESTED: &str = "user-menu-load-app-commands";

/// Publishes this frame's voice availability so every menu caller reflects it without threading it.
pub(super) fn set_voice_available(ctx: &egui::Context, available: bool) {
	ctx.data_mut(|data| data.insert_temp(egui::Id::unique(VOICE_AVAILABLE), available));
}

/// Consumes whether an open user context menu requested the active channel's application commands.
pub(super) fn take_app_commands_load_requested(ctx: &egui::Context) -> bool {
	ctx.data_mut(|data| {
		let id = egui::Id::unique(APP_COMMANDS_LOAD_REQUESTED);
		let requested = data.get_temp::<bool>(id).unwrap_or(false);
		if requested {
			data.insert_temp(id, false);
		}
		requested
	})
}

fn voice_available(ui: &egui::Ui) -> bool {
	ui.data(|data| data.get_temp::<bool>(egui::Id::unique(VOICE_AVAILABLE))) == Some(true)
}

/// Fills a user's context menu, including plugin user actions for non-webhook users. On a
/// one-to-one DM row, plugin channel actions for that DM are offered alongside them.
pub(super) fn contents(
	ui: &mut egui::Ui,
	state: &State,
	user: &User,
	place: Place,
	profile: &mut crate::profiles::ProfileSession,
	action: &mut Option<Action>,
	view: Option<ShortcutView<'_>>,
) {
	contents_inner(ui, state, user, place, profile, action, view, true);
}

/// Variant used by the voice participant popup, which renders Server Deafen alongside
/// Server Mute / Move / Disconnect at the top of the menu.
pub(super) fn contents_without_voice_deafen(
	ui: &mut egui::Ui,
	state: &State,
	user: &User,
	place: Place,
	profile: &mut crate::profiles::ProfileSession,
	action: &mut Option<Action>,
	view: Option<ShortcutView<'_>>,
) {
	contents_inner(ui, state, user, place, profile, action, view, false);
}

#[allow(clippy::too_many_arguments)]
fn contents_inner(
	ui: &mut egui::Ui,
	state: &State,
	user: &User,
	place: Place,
	profile: &mut crate::profiles::ProfileSession,
	action: &mut Option<Action>,
	view: Option<ShortcutView<'_>>,
	include_voice_deafen: bool,
) {
	let colors = crate::design::palette(ui);
	ui.set_min_width(200.0);
	ui.spacing_mut().button_padding = egui::vec2(8.0, 3.0);
	ui.spacing_mut().item_spacing.y = 1.0;
	if !user.webhook {
		let channel = place.channel(state).and_then(|id| state.channel(id));
		let mut targets = vec![extensions::MenuTarget::User {
			user_id: user.id.to_string(),
			guild_id: channel.and_then(|c| c.guild).map(|g| g.to_string()),
			channel_id: channel.map(|c| c.id.to_string()),
		}];
		if let Place::Conversation(_) = place
			&& let Some(dm) = channel.filter(|c| c.guild.is_none() && c.kind == 1)
		{
			targets.push(extensions::MenuTarget::Channel {
				channel_id: dm.id.to_string(),
				guild_id: None,
			});
		}
		crate::extensions_ui::context_menu_targets(ui, &targets);
	}
	if ui
		.button(crate::i18n::translate("user-menu-contents-profile"))
		.clicked()
	{
		if !user.webhook
			&& crate::power_modules::enabled(ui.ctx(), model::PowerModuleId::AlwaysExpandProfiles)
		{
			profile.open_full(user.clone());
		} else {
			profile.command_open(user.clone());
		}
		ui.close();
	}
	if !user.webhook
		&& ui
			.button(crate::i18n::translate("profiles-view-full-profile"))
			.clicked()
	{
		profile.open_full(user.clone());
		ui.close();
	}
	if !user.webhook
		&& state.selected.is_some_and(|id| {
			state
				.channel(id)
				.is_some_and(|channel| channel.supports_text())
		}) && ui
		.button(crate::i18n::translate("user-menu-contents-mention"))
		.clicked()
	{
		*action = Some(Action::Mention(user.clone()));
		ui.close();
	}
	if !user.webhook {
		crate::profiles::copy_username_button(ui, state, user);
		if let Some(guild) = place
			.channel(state)
			.and_then(|id| state.channel(id).and_then(|channel| channel.guild))
		{
			if state.can_edit_guild_nickname(guild, user.id)
				&& ui
					.button(crate::i18n::translate("user-menu-change-nickname"))
					.clicked()
			{
				*action = Some(Action::GuildNickname {
					guild,
					user: user.clone(),
				});
				ui.close();
			}
			roles_menu(ui, state, guild, user.id, action);
		}
		if user.id.0 != 0 {
			apps_menu(ui, state, place, user, action);
		}
	}
	if user.webhook || state.user.as_ref().is_some_and(|own| own.id == user.id) {
		view_icon_items(ui, state, user, action);
		inspect_user_items(ui, state, user, place);
		copy_user_url_item(ui, user);
		copy_user_id_item(ui, user);
		return;
	}
	let dm = state
		.channels
		.iter()
		.find(|c| c.guild.is_none() && c.kind == 1 && c.recipients.iter().any(|u| u.id == user.id));
	let enabled = !state.user_action_pending()
		&& (state.demo
			|| (state.gateway_connected
				&& state.auth == client_core::auth::AuthState::Authenticated));
	let reachable = user.id.0 != 0
		&& state.user.as_ref().is_some_and(|own| own.id != user.id)
		&& state.user_blocked(user.id) == Some(false);
	if ui
		.add_enabled(
			state.can_open_user_dm(user),
			egui::Button::new(crate::i18n::translate("friends-message")),
		)
		.clicked()
	{
		*action = Some(Action::Message(user.clone()));
		ui.close();
	}
	if ui
		.add_enabled(
			state.can_open_user_dm(user)
				&& enabled && !state.demo
				&& voice_available(ui)
				&& state
					.voice
					.active
					.as_ref()
					.is_none_or(|call| dm.is_none_or(|channel| call.channel != channel.id))
				&& dm.is_none_or(|channel| state.can_call(channel.id)),
			egui::Button::new(crate::i18n::translate("user-menu-contents-start-a-call")),
		)
		.clicked()
	{
		*action = Some(Action::StartCall(user.clone()));
		ui.close();
	}
	if user.kind == model::AccountKind::Human {
		if state.friend(user.id).is_some() {
			if ui
				.add_enabled(
					enabled,
					egui::Button::new(
						egui::RichText::new(crate::i18n::translate("user-menu-remove-friend"))
							.color(colors.danger),
					),
				)
				.clicked()
			{
				*action = Some(Action::RemoveFriend(user.id));
				ui.close();
			}
		} else {
			let request = state
				.pending_friends()
				.find(|(person, _, _)| person.id == user.id);
			let (label, friend_action) = if let Some((_, _, incoming)) = request {
				if *incoming {
					(
						"profiles-friend-action-accept",
						Some(Action::AcceptFriend(user.id)),
					)
				} else {
					(
						"user-menu-cancel-friend-request",
						Some(Action::CancelFriendRequest(user.id)),
					)
				}
			} else if !state.friends_known() || !state.friend_requests_known() {
				("profiles-friend-action-loading", None)
			} else {
				("friends-add", Some(Action::AddFriend(user.clone())))
			};
			if ui
				.add_enabled(
					enabled
						&& (reachable || state.outgoing_friend_request(user.id))
						&& state.friends_known()
						&& state.friend_requests_known()
						&& friend_action.is_some(),
					egui::Button::new(crate::i18n::translate(label)),
				)
				.clicked()
			{
				*action = friend_action;
				ui.close();
			}
		}
		let invitable = state.invitable_servers();
		ui.add_enabled_ui(enabled && !state.server_invite_pending(), |ui| {
			ui.menu_button(crate::i18n::translate("user-menu-invite-to-server"), |ui| {
				if invitable.is_empty() {
					ui.add_enabled(
						false,
						egui::Button::new(crate::i18n::translate(
							"user-menu-invite-to-server-empty",
						)),
					);
				} else {
					egui::ScrollArea::vertical()
						.max_height(240.0)
						.show(ui, |ui| {
							for (guild_id, guild_name, _) in &invitable {
								if ui.button(*guild_name).clicked() {
									*action = Some(Action::InviteToServer {
										guild: *guild_id,
										user: user.id,
									});
									ui.close();
								}
							}
						});
				}
			});
		});
	}
	ui.separator();
	if ui
		.add_enabled(
			enabled,
			egui::Button::new(crate::i18n::translate("user-menu-contents-add-note")),
		)
		.clicked()
	{
		*action = Some(Action::Note(user.clone()));
		ui.close();
	}
	if ui
		.add_enabled(
			enabled && state.friends().any(|friend| friend.id == user.id),
			egui::Button::new(crate::i18n::translate_if_key(
				&(if state.friend_nickname(user.id).is_some() {
					crate::i18n::translate("user-menu-contents-edit-friend-nickname")
				} else {
					crate::i18n::translate("user-menu-contents-add-friend-nickname")
				}),
			)),
		)
		.on_disabled_hover_text(crate::i18n::translate(
			"user-menu-contents-private-nicknames-are-available-for-confirmed-friends",
		))
		.clicked()
	{
		*action = Some(Action::Nickname(user.clone()));
		ui.close();
	}
	ui.separator();
	if let Some(dm) = dm {
		if crate::power_modules::enabled(ui.ctx(), model::PowerModuleId::DualChat)
			&& ui.button("Open in Split View").clicked()
		{
			*action = Some(Action::OpenSplit(dm.id));
			ui.close();
		}
		if let Some(view) = view {
			let pinned = view.contains(Shortcut::Pinned, dm.id);
			if ui
				.add_enabled(
					view.available(),
					egui::Button::new(crate::i18n::translate_if_key(
						&(if pinned {
							crate::i18n::translate("user-menu-contents-unpin-dm")
						} else {
							crate::i18n::translate("user-menu-contents-pin-dm")
						}),
					)),
				)
				.on_hover_text(crate::i18n::translate(
					"user-menu-contents-pinned-direct-messages-are-saved-on-this-device",
				))
				.clicked()
			{
				*action = Some(Action::Shortcut(view.toggle(Shortcut::Pinned, dm.id)));
				ui.close();
			}
		}
		if state.can_mark_channel_read(dm.id)
			&& ui
				.button(crate::i18n::translate("user-menu-mark-as-read"))
				.clicked()
		{
			*action = Some(Action::MarkRead(dm.id));
			ui.close();
		}
		let muted = state.dm_muted(dm.id) == Some(true);
		ui.add_enabled_ui(enabled, |ui| {
			if muted
				&& ui
					.button(crate::i18n::translate(
						"user-menu-contents-unmute-conversation",
					))
					.clicked()
			{
				*action = Some(Action::Mute {
					channel: dm.id,
					muted: false,
					duration: None,
				});
				ui.close();
			}
			ui.menu_button(
				crate::i18n::translate("user-menu-contents-mute-conversation"),
				|ui| {
					for (key, seconds) in [
						("user-menu-mute-for-15m", Some(900)),
						("user-menu-mute-for-1h", Some(3600)),
						("user-menu-mute-for-3h", Some(10800)),
						("user-menu-mute-for-8h", Some(28800)),
						("user-menu-mute-for-24h", Some(86400)),
						("user-menu-mute-indefinite", None),
					] {
						if ui.button(crate::i18n::translate(key)).clicked() {
							*action = Some(Action::Mute {
								channel: dm.id,
								muted: true,
								duration: seconds,
							});
							ui.close();
						}
					}
				},
			);
		});
		if ui
			.add_enabled(
				enabled,
				egui::Button::new(crate::i18n::translate("user-menu-contents-close-dm")),
			)
			.on_hover_text(crate::i18n::translate(
				"user-menu-contents-remove-this-conversation-from-your-dm-list-messages-are-kept",
			))
			.clicked()
		{
			*action = Some(Action::CloseDm(dm.id));
			ui.close();
		}
	} else {
		ui.add_enabled(
			false,
			egui::Button::new(crate::i18n::translate(
				"user-menu-contents-mute-conversation",
			)),
		)
		.on_disabled_hover_text(crate::i18n::translate(
			"user-menu-contents-no-open-direct-message-with-this-user",
		));
	}
	ui.separator();
	if let Some(ignore) = crate::profiles::ignore_button(ui, state, user, enabled) {
		*action = Some(ignore);
	}
	let blocked = state.user_blocked(user.id) == Some(true);
	if ui
		.add_enabled(
			enabled,
			egui::Button::new(
				egui::RichText::new(crate::i18n::translate_if_key(if blocked {
					"user-menu-contents-unblock"
				} else {
					"user-menu-contents-block"
				}))
				.color(colors.danger),
			),
		)
		.clicked()
	{
		*action = Some(Action::Block {
			user: user.id,
			blocked: !blocked,
		});
		ui.close();
	}
	crate::profiles::report_button(ui, user);
	// Group DM owner controls when right-clicking a member inside a Group DM.
	if let Some(group_channel) = place
		.channel(state)
		.and_then(|id| state.channel(id))
		.filter(|c| c.guild.is_none() && c.kind == 3 && state.is_group_owner(c.id))
	{
		ui.separator();
		let group_enabled = enabled && !state.group_action_pending();
		if ui
			.add_enabled(
				group_enabled,
				egui::Button::new(crate::i18n::translate("user-menu-transfer-owner")),
			)
			.clicked()
		{
			*action = Some(Action::TransferGroupOwner {
				channel: group_channel.id,
				owner: user.id,
			});
			ui.close();
		}
		if ui
			.add_enabled(
				group_enabled,
				egui::Button::new(
					egui::RichText::new(crate::i18n::translate("user-menu-remove-from-group"))
						.color(colors.danger),
				),
			)
			.clicked()
		{
			*action = Some(Action::RemoveFromGroup {
				channel: group_channel.id,
				user: user.id,
			});
			ui.close();
		}
	}
	// The row's own server: a DM or friends row never moderates in the selected server.
	if let Some(guild) = place
		.channel(state)
		.and_then(|id| state.channel(id).and_then(|channel| channel.guild))
	{
		if include_voice_deafen {
			voice_deafen_menu(ui, state, guild, user.id, action);
		}
		moderation_menu(ui, state, guild, user, action);
	}
	view_icon_items(ui, state, user, action);
	inspect_user_items(ui, state, user, place);
	copy_user_url_item(ui, user);
	copy_user_id_item(ui, user);
}

fn voice_deafen_menu(
	ui: &mut egui::Ui,
	state: &State,
	guild: model::Id,
	user: model::Id,
	action: &mut Option<Action>,
) {
	let Some(entry) = state
		.voice
		.roster
		.iter()
		.find(|entry| entry.guild == guild && entry.participant.user == user)
	else {
		return;
	};
	let muted = entry.participant.server_muted;
	let deafened = entry.participant.server_deafened;
	let mute_change = model::server_admin::VoiceChange::Mute(!muted);
	let deafen_change = model::server_admin::VoiceChange::Deafen(!deafened);
	let can_mute = state.can_moderate_voice(guild, entry.channel, user, mute_change);
	let can_deafen = state.can_moderate_voice(guild, entry.channel, user, deafen_change);
	let can_move = state.can_moderate_voice(
		guild,
		entry.channel,
		user,
		model::server_admin::VoiceChange::Move(None),
	);
	let enabled = !state.server_admin.pending
		&& (state.demo
			|| (state.gateway_connected
				&& state.auth == client_core::auth::AuthState::Authenticated));
	ui.separator();
	let mut local_muted = ui.data(|d| {
		d.get_temp::<std::collections::BTreeSet<model::Id>>(egui::Id::unique(
			"voice-local-mutes-snapshot",
		))
		.is_some_and(|set| set.contains(&user))
	});
	if ui
		.button(crate::i18n::translate(if local_muted {
			"user-menu-voice-local-unmute"
		} else {
			"user-menu-voice-local-mute"
		}))
		.clicked()
	{
		local_muted = !local_muted;
		*action = Some(Action::VoiceLocalMute {
			user,
			muted: local_muted,
		});
		ui.close();
	}
	let mut volume: u16 = ui.data(|d| {
		d.get_temp::<Vec<(u64, u16)>>(egui::Id::unique("voice-user-volumes-snapshot"))
			.and_then(|list| {
				list.into_iter()
					.find(|(id, _)| *id == user.0)
					.map(|(_, v)| v)
			})
			.unwrap_or(100)
	});
	let slider = ui.add(
		egui::Slider::new(&mut volume, 0..=200).text(crate::i18n::translate(
			"voice-voice-participant-menu-user-volume",
		)),
	);
	if slider.changed() {
		*action = Some(Action::VoiceLocalVolume { user, volume });
	}
	if can_mute || can_deafen || can_move {
		ui.add_enabled_ui(enabled, |ui| {
			if can_mute
				&& ui
					.button(crate::i18n::translate(if muted {
						"user-menu-voice-server-unmute"
					} else {
						"user-menu-voice-server-mute"
					}))
					.clicked()
			{
				*action = Some(Action::VoiceModeration {
					guild,
					channel: entry.channel,
					user,
					change: mute_change,
				});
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
				*action = Some(Action::VoiceModeration {
					guild,
					channel: entry.channel,
					user,
					change: deafen_change,
				});
				ui.close();
			}
			if can_move {
				ui.menu_button(crate::i18n::translate("user-menu-voice-move"), |ui| {
					egui::ScrollArea::vertical()
						.max_height(240.0)
						.show(ui, |ui| {
							for target in state.channels.iter().filter(|target| {
								target.guild == Some(guild)
									&& target.kind == 2 && target.id != entry.channel
							}) {
								let change =
									model::server_admin::VoiceChange::Move(Some(target.id));
								if state.can_view(target.id)
									&& state.permission(target.id, model::permissions::CONNECT)
										== Some(true) && ui.button(&target.name).clicked()
								{
									*action = Some(Action::VoiceModeration {
										guild,
										channel: entry.channel,
										user,
										change,
									});
									ui.close();
								}
							}
						});
				});
				if ui
					.button(crate::i18n::translate("user-menu-voice-disconnect"))
					.clicked()
				{
					*action = Some(Action::VoiceModeration {
						guild,
						channel: entry.channel,
						user,
						change: model::server_admin::VoiceChange::Move(None),
					});
					ui.close();
				}
			}
		});
	}
}

fn view_icon_items(ui: &mut egui::Ui, state: &State, user: &User, action: &mut Option<Action>) {
	if user.id.0 == 0 || !crate::power_modules::enabled(ui.ctx(), model::PowerModuleId::ViewIcons) {
		return;
	}
	ui.separator();
	if ui.button("View Avatar HD").clicked() {
		*action = Some(Action::ViewAvatar(user.clone()));
		ui.close();
	}
	if let Some(url) = state
		.known_profile(user.id)
		.and_then(|profile| profile.banner_url())
		&& ui.button("View Banner HD").clicked()
	{
		*action = Some(Action::ViewBanner {
			user_name: user.name.clone(),
			url,
		});
		ui.close();
	}
}

fn copy_user_url_item(ui: &mut egui::Ui, user: &User) {
	if user.id.0 == 0 || user.webhook {
		return;
	}
	ui.separator();
	if ui.button("Copy User Profile Link").clicked() {
		ui.ctx()
			.copy_text(format!("https://discord.com/users/{}", user.id));
		ui.close();
	}
}
fn inspect_user_items(ui: &mut egui::Ui, state: &State, user: &User, place: Place) {
	if user.id.0 == 0 {
		return;
	}
	let channel_id = place.channel(state);
	let guild = channel_id.and_then(|id| state.channel(id).and_then(|channel| channel.guild));
	let show_perms = guild.is_some()
		&& crate::power_modules::enabled(ui.ctx(), model::PowerModuleId::PermissionsViewer);
	let show_raw = crate::power_modules::enabled(ui.ctx(), model::PowerModuleId::ViewRaw);
	if !show_perms && !show_raw {
		return;
	}
	ui.separator();
	if let Some(guild) = guild
		&& show_perms
		&& ui.button("View Permissions").clicked()
	{
		crate::inspect_tools::open_modal(
			ui.ctx(),
			crate::inspect_tools::user_permissions_modal(state, guild, channel_id, user),
		);
		ui.close();
	}
	if show_raw && ui.button("View Raw").clicked() {
		crate::inspect_tools::open_modal(
			ui.ctx(),
			crate::inspect_tools::raw_user_modal(user, state, guild),
		);
		ui.close();
	}
}

fn copy_user_id_item(ui: &mut egui::Ui, user: &User) {
	if user.id.0 == 0 || !crate::power_modules::developer_mode(ui.ctx()) {
		return;
	}
	ui.separator();
	if ui
		.button(crate::i18n::translate(
			"server-admin-member-menu-copy-user-id",
		))
		.clicked()
	{
		ui.ctx().copy_text(user.id.to_string());
		ui.close();
	}
}

/// Timeout, kick and ban for a member of the selected server whom you may moderate.
fn moderation_menu(
	ui: &mut egui::Ui,
	state: &State,
	guild: model::Id,
	user: &User,
	action: &mut Option<Action>,
) {
	use crate::moderation::Kind;
	let kinds: Vec<_> = [Kind::Timeout, Kind::Kick, Kind::Ban]
		.into_iter()
		.filter(|kind| state.server_admin_action_allowed(guild, &kind.action(user.id, 0, None)))
		.collect();
	if kinds.is_empty() {
		return;
	}
	let danger = crate::design::palette(ui).danger;
	ui.separator();
	for kind in kinds {
		let label = crate::i18n::translate_args(kind.menu_key(), &[("name", &user.name)]);
		if ui
			.button(egui::RichText::new(label).color(danger))
			.clicked()
		{
			*action = Some(Action::Moderate {
				guild,
				user: user.clone(),
				kind,
			});
			ui.close();
		}
	}
}

/// Lists User (`type 2`) context-menu application commands for the selected conversation.
fn apps_menu(
	ui: &mut egui::Ui,
	state: &State,
	place: Place,
	user: &User,
	action: &mut Option<Action>,
) {
	let Some(channel) = place.channel(state) else {
		return;
	};
	if state.selected != Some(channel) || !state.can_request_application_commands(channel) {
		return;
	}
	let covered = state.application_commands_cover(channel);
	if !covered || state.application_commands.stale {
		ui.ctx().data_mut(|data| {
			data.insert_temp(egui::Id::unique(APP_COMMANDS_LOAD_REQUESTED), true);
		});
	}
	let commands = state.context_commands(channel, model::application_commands::USER);
	let loading = state.application_commands.loading || !covered;
	if commands.is_empty() && !loading {
		return;
	}
	let colors = crate::design::palette(ui);
	let can_run = !state.interactions.busy() && state.interactions.modal.is_none();
	ui.menu_button(crate::i18n::translate("context-menu-apps"), |ui| {
		ui.set_min_width(180.0);
		if loading {
			ui.add_enabled(
				false,
				egui::Button::new(crate::i18n::translate(
					"slash-commands-list-loading-application-commands",
				)),
			);
		} else if commands.is_empty() {
			ui.add_enabled(
				false,
				egui::Button::new(crate::i18n::translate("context-menu-apps-empty")),
			);
		} else {
			egui::ScrollArea::vertical()
				.max_height(280.0)
				.show(ui, |ui| {
					for command in &commands {
						let mut job = egui::text::LayoutJob::default();
						job.append(
							&command.name,
							0.0,
							egui::TextFormat {
								font_id: egui::FontId::proportional(14.0),
								color: colors.text,
								..Default::default()
							},
						);
						if !command.application_name.is_empty() {
							job.append(
								&format!("  {}", command.application_name),
								0.0,
								egui::TextFormat {
									font_id: egui::FontId::proportional(12.0),
									color: colors.muted,
									..Default::default()
								},
							);
						}
						if ui.add_enabled(can_run, egui::Button::new(job)).clicked() {
							*action = Some(Action::ContextCommand {
								command: command.id,
								target: user.id,
							});
							ui.close();
						}
					}
				});
		}
	});
}

/// Toggles assignable server roles on a member shown in the selected channel's live list.
fn roles_menu(
	ui: &mut egui::Ui,
	state: &State,
	guild: model::Id,
	user: model::Id,
	action: &mut Option<Action>,
) {
	let roles = state.member_menu_roles(guild, user);
	if roles.is_empty() {
		return;
	}
	let enabled = !state.server_admin.pending
		&& !state.server_settings.saving
		&& (state.demo
			|| (state.gateway_connected
				&& state.auth == client_core::auth::AuthState::Authenticated));
	let text = crate::design::palette(ui).text;
	ui.menu_button(crate::i18n::translate("user-menu-contents-roles"), |ui| {
		ui.set_min_width(180.0);
		let background = ui.visuals().window_fill;
		egui::ScrollArea::vertical()
			.max_height(320.0)
			.show(ui, |ui| {
				for (role, assigned) in roles {
					let mut checked = assigned;
					let mut name = egui::RichText::new(&role.name);
					if role.color != 0 {
						name = name
							.color(crate::design::role_name_color(role.color, background, text));
					}
					if ui
						.add_enabled(enabled, egui::Checkbox::new(&mut checked, name))
						.clicked()
					{
						*action = Some(Action::SetRole {
							guild,
							user,
							role: role.id,
							assigned: !assigned,
						});
						ui.close();
					}
				}
			});
	});
}

#[cfg(test)]
mod tests {
	use super::*;
	use egui::{Event, Modifiers, PointerButton, Pos2, Rect};

	fn labels(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
		match shape {
			egui::Shape::Text(t) => out.push((
				t.galley.job.text.clone(),
				t.galley.rect.translate(t.pos.to_vec2()),
			)),
			egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| labels(s, out)),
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
	fn frame(
		ctx: &egui::Context,
		state: &State,
		user: &User,
		events: Vec<Event>,
		profile: &mut crate::profiles::ProfileSession,
		action: &mut Option<Action>,
	) -> (egui::Response, Vec<(String, Rect)>) {
		let mut response = None;
		let mut output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(320.0, 420.0))),
				events,
				..Default::default()
			},
			|ui| {
				let row = ui.button(&user.name);
				show(&row, state, user, Place::Open, profile, action);
				response = Some(row);
			},
		);
		output.textures_delta.clear();
		let mut text = vec![];
		for shape in output.shapes {
			labels(&shape.shape, &mut text);
		}
		(response.unwrap(), text)
	}

	fn apply_user_event(state: &mut State, event: client_core::user_actions::Event) {
		state.apply(client_core::Envelope {
			generation: state.generation,
			event: client_core::Event::UserAction(event),
		});
	}

	fn menu_labels(state: &State, user: &User) -> Vec<String> {
		labels_at(state, user, Place::Open)
	}

	fn labels_at(state: &State, user: &User, place: Place) -> Vec<String> {
		let ctx = egui::Context::default();
		let (mut profile, mut action) = (crate::profiles::ProfileSession::default(), None);
		let output = ctx.run_ui(egui::RawInput::default(), |ui| {
			contents(ui, state, user, place, &mut profile, &mut action, None);
		});
		let mut text = vec![];
		for shape in &output.shapes {
			labels(&shape.shape, &mut text);
		}
		output.drop_without_applying_deltas();
		text.into_iter().map(|(text, _)| text).collect()
	}

	fn click_menu_action(
		state: &State,
		user: &User,
		label: &str,
		light: bool,
		keyboard: bool,
		voice: bool,
	) -> Option<Action> {
		let ctx = egui::Context::default();
		set_voice_available(&ctx, voice);
		ctx.set_visuals(if light {
			egui::Visuals::light()
		} else {
			egui::Visuals::dark()
		});
		let (mut profile, mut action) = (crate::profiles::ProfileSession::default(), None);
		let (row, _) = frame(&ctx, state, user, vec![], &mut profile, &mut action);
		if keyboard {
			row.request_focus();
			frame(
				&ctx,
				state,
				user,
				vec![Event::Key {
					key: egui::Key::F10,
					physical_key: None,
					pressed: true,
					repeat: false,
					modifiers: Modifiers::SHIFT,
				}],
				&mut profile,
				&mut action,
			);
		} else {
			for pressed in [true, false] {
				frame(
					&ctx,
					state,
					user,
					pointer(row.rect.center(), PointerButton::Secondary, pressed),
					&mut profile,
					&mut action,
				);
			}
		}
		let (_, text) = frame(&ctx, state, user, vec![], &mut profile, &mut action);
		if let Some((_, rect)) = text.iter().find(|(text, _)| text == label) {
			for pressed in [true, false] {
				frame(
					&ctx,
					state,
					user,
					pointer(rect.center(), PointerButton::Primary, pressed),
					&mut profile,
					&mut action,
				);
			}
		}
		action
	}

	#[test]
	fn nonfriend_message_call_and_friend_actions_use_relationship_state() {
		use client_core::user_actions::Event as UserEvent;
		for light in [false, true] {
			for keyboard in [false, true] {
				let mut state = test_support::demo_state();
				let mut user = state
					.channels
					.iter()
					.find(|channel| channel.kind == 1)
					.unwrap()
					.recipients[0]
					.clone();
				user.id = model::Id(99001);
				assert!(state.friend(user.id).is_none());
				assert_eq!(
					click_menu_action(&state, &user, "Message", light, keyboard, true),
					Some(Action::Message(user.clone()))
				);
				assert_eq!(
					click_menu_action(&state, &user, "Start a Call", light, keyboard, true),
					None,
					"Demo never starts a call"
				);
				assert_eq!(
					click_menu_action(&state, &user, "Add Friend", light, keyboard, true),
					Some(Action::AddFriend(user.clone()))
				);
				apply_user_event(
					&mut state,
					UserEvent::Requests(Some(vec![(user.clone(), "synthetic".into(), true)])),
				);
				assert_eq!(
					click_menu_action(
						&state,
						&user,
						"Accept Friend Request",
						light,
						keyboard,
						true
					),
					Some(Action::AcceptFriend(user.id))
				);
				apply_user_event(
					&mut state,
					UserEvent::Requests(Some(vec![(user.clone(), "synthetic".into(), false)])),
				);
				assert_eq!(
					click_menu_action(&state, &user, "Friend Request Sent", light, keyboard, true),
					None
				);
				apply_user_event(&mut state, UserEvent::Requests(Some(vec![])));
				apply_user_event(&mut state, UserEvent::Relationships(Some(vec![])));
				state.demo = false;
				state.gateway_connected = true;
				state.auth = client_core::auth::AuthState::Authenticated;
				assert_eq!(
					click_menu_action(&state, &user, "Start a Call", light, keyboard, true),
					Some(Action::StartCall(user.clone()))
				);
				assert_eq!(
					click_menu_action(&state, &user, "Start a Call", light, keyboard, false),
					None,
					"Builds without voice never offer a call"
				);
				state.gateway_connected = false;
				for label in ["Message", "Start a Call", "Add Friend"] {
					assert_eq!(
						click_menu_action(&state, &user, label, light, keyboard, true),
						None
					);
				}
				state.gateway_connected = true;
				apply_user_event(
					&mut state,
					UserEvent::Relationships(Some(vec![(user.id, true)])),
				);
				for label in ["Message", "Start a Call", "Add Friend"] {
					assert_eq!(
						click_menu_action(&state, &user, label, light, keyboard, true),
						None
					);
				}
				apply_user_event(&mut state, UserEvent::Relationships(None));
				for label in ["Message", "Start a Call", "Add Friend"] {
					assert_eq!(
						click_menu_action(&state, &user, label, light, keyboard, true),
						None
					);
				}
				apply_user_event(&mut state, UserEvent::Relationships(Some(vec![])));
				assert!(prepare(Action::AddFriend(user.clone()), &mut state).is_some());
				for label in ["Message", "Start a Call", "Add Friend"] {
					assert_eq!(
						click_menu_action(&state, &user, label, light, keyboard, true),
						None
					);
				}
			}
		}
	}

	#[test]
	fn start_call_allows_switch_confirmation_but_disables_current_dm_call() {
		use client_core::voice::{Call, Phase};
		for light in [false, true] {
			for keyboard in [false, true] {
				let mut state = test_support::demo_state();
				apply_user_event(
					&mut state,
					client_core::user_actions::Event::Relationships(Some(vec![])),
				);
				state.demo = false;
				state.gateway_connected = true;
				state.auth = client_core::auth::AuthState::Authenticated;
				let dm = state
					.channels
					.iter()
					.find(|channel| channel.kind == 1)
					.unwrap();
				let channel = dm.id;
				let user = dm.recipients[0].clone();
				state.voice.active = Some(Call {
					channel: model::Id(99002),
					guild: None,
					connected_at: None,
					channel_started_at: None,
					server_muted: false,
					server_deafened: false,
					request: 1,
					phase: Phase::Connected,
					muted: true,
					deafened: true,
					participants: vec![],
					camera: false,
					watching: Vec::new(),
					error: None,
					reconnecting: None,
				});
				assert_eq!(
					click_menu_action(&state, &user, "Start a Call", light, keyboard, true),
					Some(Action::StartCall(user.clone()))
				);
				state.voice.active.as_mut().unwrap().channel = channel;
				assert_eq!(
					click_menu_action(&state, &user, "Start a Call", light, keyboard, true),
					None
				);
			}
		}
	}

	#[test]
	fn moderation_rows_follow_the_clicked_rows_server_not_the_selected_one() {
		let (state, mika) = crate::moderation::tests::owned_server_with_member();
		let rows = |place| {
			labels_at(&state, &mika, place)
				.iter()
				.filter(|label| label.starts_with("Ban "))
				.count()
		};
		assert_eq!(rows(Place::Open), 1, "a member row of the open server");
		let dm = state
			.channels
			.iter()
			.find(|channel| channel.guild.is_none() && channel.kind == 1)
			.unwrap()
			.id;
		assert_eq!(rows(Place::Conversation(dm)), 0, "a DM row");
		assert_eq!(rows(Place::Nowhere), 0, "a row with no conversation");
	}

	#[test]
	fn friend_menu_excludes_add_friend_and_self_or_webhook_excludes_contact_actions() {
		for light in [false, true] {
			let state = test_support::demo_state();
			let friend = state.friends().next().unwrap();
			assert!(
				!menu_labels(&state, friend)
					.iter()
					.any(|label| label == "Add Friend")
			);
			assert_eq!(
				click_menu_action(&state, friend, "Add Friend", light, false, true),
				None
			);
			let own = state.user.as_ref().unwrap();
			let mut webhook = friend.clone();
			webhook.webhook = true;
			for user in [own, &webhook] {
				let text = menu_labels(&state, user);
				for label in ["Message", "Start a Call", "Add Friend"] {
					assert!(!text.iter().any(|text| text == label));
					assert_eq!(
						click_menu_action(&state, user, label, light, false, true),
						None
					);
				}
			}
		}
	}

	#[test]
	fn dm_row_and_avatar_open_menu_without_navigation_and_dispatch_once() {
		for avatar in [false, true] {
			let ctx = egui::Context::default();
			let mut view = crate::MessagingUi::default();
			let mut state = test_support::demo_state();
			let selected = state.selected;
			let render = |view: &mut crate::MessagingUi, state: &mut State, events| {
				let mut commands = vec![];
				let mut output = ctx.run_ui(
					egui::RawInput {
						screen_rect: Some(Rect::from_min_size(
							Pos2::ZERO,
							egui::vec2(1000.0, 700.0),
						)),
						events,
						..Default::default()
					},
					|ui| {
						view.channel_list(ui, state);
						if let Some(action) = view.user_action.take()
							&& let Some(command) = prepare(action, state)
						{
							commands.push(command);
						}
					},
				);
				output.textures_delta.clear();
				let mut text = vec![];
				for shape in output.shapes {
					labels(&shape.shape, &mut text);
				}
				(commands, text)
			};
			render(&mut view, &mut state, vec![]);
			let (_, text) = render(&mut view, &mut state, vec![]);
			let name = text
				.iter()
				.find(|(s, _)| s == "Robin (synthetic)")
				.unwrap()
				.1;
			let pos = if avatar {
				egui::pos2(name.left() - 28.0, name.center().y)
			} else {
				name.center()
			};
			for pressed in [true, false] {
				let (commands, _) = render(
					&mut view,
					&mut state,
					pointer(pos, PointerButton::Secondary, pressed),
				);
				assert!(commands.is_empty());
			}
			let (_, text) = render(&mut view, &mut state, vec![]);
			assert_eq!(state.selected, selected);
			assert!(view.profile.open_user().is_none());
			let pos = text
				.iter()
				.find(|(s, _)| s == "Close DM")
				.unwrap()
				.1
				.center();
			let mut writes = 0;
			for pressed in [true, false] {
				let (commands, _) = render(
					&mut view,
					&mut state,
					pointer(pos, PointerButton::Primary, pressed),
				);
				writes += commands
					.iter()
					.filter(|c| {
						matches!(
							c,
							Command::UserAction {
								action: client_core::user_actions::Action::CloseDm(model::Id(22)),
								..
							}
						)
					})
					.count();
			}
			assert_eq!(writes, 1);
			assert!(
				state.channels.iter().any(|c| c.id == model::Id(22)),
				"Wait for transport confirmation"
			);
			assert!(render(&mut view, &mut state, vec![]).0.is_empty());
		}
	}

	#[test]
	fn roles_menu_follows_row_place_not_selected_server() {
		let mut state = test_support::demo_state();
		let guild = state.guilds[0].id;
		let guild_channel = state
			.channels
			.iter()
			.find(|c| c.guild == Some(guild))
			.unwrap()
			.id;
		let dm_channel = state
			.channels
			.iter()
			.find(|c| c.guild.is_none() && c.kind == 1)
			.unwrap()
			.id;
		let own = state.user.clone().unwrap();
		state.selected = Some(guild_channel);
		state.permissions.guilds.get_mut(&guild).unwrap().owner = Some(own.id);
		state
			.permissions
			.guilds
			.get_mut(&guild)
			.unwrap()
			.roles
			.as_mut()
			.unwrap()
			.push(model::permissions::Role {
				id: model::Id(777),
				name: "Synthetic Role".into(),
				color: 0,
				secondary_color: None,
				tertiary_color: None,
				position: 1,
				hoist: false,
				managed: false,
				bits: 0,
			});
		state.permissions.clear_cache();
		assert!(!state.member_menu_roles(guild, own.id).is_empty());

		let has_roles_item = |place: Place| {
			let ctx = egui::Context::default();
			let mut profile = crate::profiles::ProfileSession::default();
			let mut action = None;
			let output = ctx.run_ui(egui::RawInput::default(), |ui| {
				contents(ui, &state, &own, place, &mut profile, &mut action, None);
			});
			let mut text = Vec::new();
			for shape in &output.shapes {
				labels(&shape.shape, &mut text);
			}
			output.drop_without_applying_deltas();
			let roles_label = crate::i18n::translate("user-menu-contents-roles");
			text.iter().any(|(label, _)| label == &roles_label)
		};

		assert!(has_roles_item(Place::Open));
		assert!(!has_roles_item(Place::Nowhere));
		assert!(!has_roles_item(Place::Conversation(dm_channel)));
	}

	#[test]
	fn apps_submenu_requests_catalog_and_lists_user_context_commands() {
		let mut state = test_support::demo_state();
		state.auth = client_core::auth::AuthState::Authenticated;
		state.gateway_connected = true;
		state.freshness = model::Freshness::Fresh;
		let guild = state.guilds[0].id;
		let channel = state
			.channels
			.iter()
			.find(|c| c.guild == Some(guild))
			.unwrap()
			.id;
		state.selected = Some(channel);
		let own = state.user.clone().unwrap();
		state.permissions.guilds.get_mut(&guild).unwrap().owner = Some(own.id);
		state.permissions.clear_cache();

		let ctx = egui::Context::default();
		let mut profile = crate::profiles::ProfileSession::default();
		let mut action = None;
		let output = ctx.run_ui(egui::RawInput::default(), |ui| {
			contents(
				ui,
				&state,
				&own,
				Place::Open,
				&mut profile,
				&mut action,
				None,
			);
		});
		output.drop_without_applying_deltas();
		assert!(
			take_app_commands_load_requested(&ctx),
			"opening user context menu requests missing application commands"
		);

		let Some(Command::ApplicationCommands { request, .. }) =
			state.request_application_commands(channel, true)
		else {
			panic!("catalog request");
		};
		let user_cmd = model::application_commands::Command {
			id: model::Id(801),
			version: model::Id(1),
			application_id: model::Id(800),
			guild_id: Some(guild),
			kind: model::application_commands::USER,
			name: "Inspect Profile".into(),
			name_default: None,
			description: String::new(),
			description_default: None,
			options: Vec::new(),
			contexts: Some(vec![0]),
			integration_types: None,
			raw: String::new(),
			application_name: "AuditBot".into(),
			application_icon: None,
			default_member_permissions: None,
			permissions: Default::default(),
			application_permissions: Default::default(),
			user_installed: false,
		};
		state.apply_application_commands(channel, request, Ok(vec![user_cmd]));
		let output = ctx.run_ui(egui::RawInput::default(), |ui| {
			contents(
				ui,
				&state,
				&own,
				Place::Open,
				&mut profile,
				&mut action,
				None,
			);
		});
		let mut text = Vec::new();
		for shape in &output.shapes {
			labels(&shape.shape, &mut text);
		}
		output.drop_without_applying_deltas();
		let apps_label = crate::i18n::translate("context-menu-apps");
		assert!(
			text.iter().any(|(label, _)| label == &apps_label),
			"Apps submenu appears when USER context commands exist: {text:?}"
		);
	}
}
