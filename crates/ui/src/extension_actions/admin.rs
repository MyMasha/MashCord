//! Approved channel, conversation, and server administration proposals reuse native admission paths.
use super::{id, queue};
use crate::MessagingUi;
use client_core::{
	Command, State,
	channel_actions::{Action, CreateKind, Edit, Mute},
	server_actions::InviteOptions,
};
use extensions::{
	AppAction, ChannelEditInput, PermissionOverwriteInput, RolePatch, ServerSettingsPatch,
};
use model::{Id, Patch, server_admin, server_roles, server_settings};

fn overwrite(value: PermissionOverwriteInput) -> Result<model::permissions::Overwrite, String> {
	Ok(model::permissions::Overwrite {
		id: id(&value.id)?,
		kind: value.kind,
		allow: value
			.allow
			.parse()
			.map_err(|_| "Invalid permission allow mask")?,
		deny: value
			.deny
			.parse()
			.map_err(|_| "Invalid permission deny mask")?,
	})
}

fn edit(value: ChannelEditInput) -> Result<Edit, String> {
	Ok(Edit {
		name: value.name,
		topic: value.topic,
		slowmode: value.slowmode,
		nsfw: value.nsfw,
		overwrites: value
			.overwrites
			.into_iter()
			.map(overwrite)
			.collect::<Result<_, _>>()?,
		..Edit::default()
	})
}

fn guild_anchor(state: &State, guild: Id, manage: bool) -> Option<Id> {
	state.guild(guild)?;
	state
		.selected
		.filter(|channel| {
			state
				.channel(*channel)
				.is_some_and(|c| c.guild == Some(guild))
				&& if manage {
					state.can_manage_channel(*channel)
				} else {
					state.can_view(*channel)
				}
		})
		.or_else(|| {
			state
				.channels
				.iter()
				.find(|channel| {
					channel.guild == Some(guild)
						&& if manage {
							state.can_manage_channel(channel.id)
						} else {
							state.can_view(channel.id)
						}
				})
				.map(|channel| channel.id)
		})
}

fn optional_id(value: Option<String>, clear: bool) -> Result<Patch<Id>, String> {
	if clear {
		Ok(Patch::Null)
	} else {
		value
			.map(|value| id(&value).map(Patch::Value))
			.transpose()
			.map(|value| value.unwrap_or(Patch::Absent))
	}
}

fn mask(value: Option<String>) -> Result<Option<u128>, String> {
	value
		.map(|value| value.parse().map_err(|_| "Invalid permission mask".into()))
		.transpose()
}

fn settings_edit(value: ServerSettingsPatch) -> Result<server_settings::Edit, String> {
	Ok(server_settings::Edit {
		name: value.name,
		icon: Patch::Absent,
		banner_color: value.banner_color,
		traits: value.traits.map(|values| {
			values
				.into_iter()
				.map(|value| server_settings::Trait {
					label: value.label,
					emoji: value.emoji,
				})
				.collect()
		}),
		description: value.description,
		system_channel_id: optional_id(value.system_channel_id, value.clear_system_channel)?,
		system_channel_flags: value.system_channel_flags,
		activity_feed: value.activity_feed,
		default_message_notifications: value.default_message_notifications,
		afk_channel_id: optional_id(value.afk_channel_id, value.clear_afk_channel)?,
		afk_timeout: value.afk_timeout,
		verification_level: None,
		explicit_content_filter: None,
		..server_settings::Edit::default()
	})
}

fn role_edit(value: RolePatch) -> Result<server_roles::Edit, String> {
	if value.primary_color.is_none()
		&& (value.secondary_color.is_some() || value.tertiary_color.is_some())
		|| value.permissions.is_none() && value.permission_mask.is_some()
	{
		return Err("Incomplete role patch".into());
	}
	let permissions = mask(value.permissions)?;
	let permission_mask = mask(value.permission_mask)?.unwrap_or(u128::MAX);
	Ok(server_roles::Edit {
		name: value.name,
		colors: value.primary_color.map(|primary| server_roles::Colors {
			primary,
			secondary: value.secondary_color,
			tertiary: value.tertiary_color,
		}),
		permissions,
		permission_mask: permissions.map_or(0, |_| permission_mask),
		hoist: value.hoist,
		mentionable: value.mentionable,
		icon: Patch::Absent,
		unicode_emoji: if value.clear_unicode_emoji {
			Patch::Null
		} else {
			value.unicode_emoji.map_or(Patch::Absent, Patch::Value)
		},
	})
}

impl MessagingUi {
	pub(crate) fn apply_extension_admin_action(
		&mut self,
		state: &mut State,
		action: AppAction,
		commands: &mut Vec<Command>,
	) -> Result<(), String> {
		action.validate().map_err(|error| error.to_string())?;
		let command = match action {
			AppAction::SetChannelMute {
				channel_id,
				duration_seconds,
			} => {
				let channel = id(&channel_id)?;
				let mute = match duration_seconds {
					None => Mute::Unmute,
					Some(0) => Mute::Forever,
					Some(seconds) => Mute::For(seconds),
				};
				state.request_channel_action(
					channel,
					if state.is_thread_channel(channel) {
						Action::PostMute(mute)
					} else {
						Action::Mute(mute)
					},
				)
			}
			AppAction::SetChannelNotifications { channel_id, level } => {
				let channel = id(&channel_id)?;
				state.request_channel_action(
					channel,
					if state.is_thread_channel(channel) {
						Action::PostNotifications(level)
					} else {
						Action::Notifications(level)
					},
				)
			}
			AppAction::SetGuildHideMuted { guild_id, hide } => {
				let guild = id(&guild_id)?;
				let channel = guild_anchor(state, guild, false)
					.ok_or("The server has no accessible channel")?;
				state.request_channel_action(channel, Action::HideMuted(hide))
			}
			AppAction::CreateChannel {
				guild_id,
				name,
				kind,
			} => {
				let guild = id(&guild_id)?;
				let channel = guild_anchor(state, guild, true)
					.ok_or("The server has no manageable channel")?;
				let kind = match kind.as_str() {
					"text" => CreateKind::Text,
					"voice" => CreateKind::Voice,
					"stage" => CreateKind::Stage,
					"forum" => CreateKind::Forum,
					"media" => CreateKind::Media,
					_ => return Err("Invalid channel kind".into()),
				};
				state.request_channel_action(
					channel,
					Action::Create {
						name,
						kind,
						overwrites: None,
					},
				)
			}
			AppAction::CreateCategory { guild_id, name } => {
				let guild = id(&guild_id)?;
				let channel = guild_anchor(state, guild, true)
					.ok_or("The server has no manageable channel")?;
				state.request_channel_action(channel, Action::CreateCategory { name })
			}
			AppAction::DuplicateChannel { channel_id, name } => {
				state.request_channel_action(id(&channel_id)?, Action::Duplicate { name })
			}
			AppAction::EditChannel {
				channel_id,
				before,
				after,
			} => state.request_channel_action(
				id(&channel_id)?,
				Action::Edit {
					before: edit(before)?,
					after: edit(after)?,
				},
			),
			AppAction::DeleteChannel { channel_id } => {
				state.request_channel_action(id(&channel_id)?, Action::Delete)
			}
			AppAction::MoveChannel {
				channel_id,
				parent_id,
				position,
				lock_permissions,
				shifts,
			} => state.request_channel_action(
				id(&channel_id)?,
				Action::Move {
					parent: parent_id.as_deref().map(id).transpose()?,
					position,
					lock_permissions,
					shifts: shifts
						.into_iter()
						.map(|row| Ok((id(&row.channel_id)?, row.position)))
						.collect::<Result<_, String>>()?,
				},
			),
			AppAction::CreateServerInvite {
				guild_id,
				channel_id,
				max_age,
				max_uses,
				temporary,
			} => {
				let guild = id(&guild_id)?;
				let channel = channel_id
					.as_deref()
					.map(id)
					.transpose()?
					.or_else(|| state.invite_channel(guild))
					.ok_or("The server has no channel where invites can be created")?;
				state.create_server_invite_with_options(
					guild,
					channel,
					InviteOptions {
						max_age,
						max_uses,
						temporary,
					},
				)
			}
			AppAction::LeaveServer { guild_id } => state.leave_server(id(&guild_id)?),
			AppAction::LeaveGroup { channel_id } => state.leave_group(id(&channel_id)?),
			AppAction::RenameGroup { channel_id, name } => {
				state.edit_group(id(&channel_id)?, Some(name), Patch::Absent)
			}
			AppAction::CloseDm { channel_id } => state.close_dm(id(&channel_id)?),
			AppAction::SetConversationMuted { channel_id, muted } => {
				state.set_dm_muted(id(&channel_id)?, muted)
			}
			AppAction::UpdateServerSettings { guild_id, settings } => {
				let guild = id(&guild_id)?;
				if state.server_settings.guild != Some(guild) {
					return Err("Load this server's settings before changing them".into());
				}
				state.save_server_settings(settings_edit(settings)?)
			}
			AppAction::CreateRole { guild_id, role } => state.request_server_admin(
				id(&guild_id)?,
				server_admin::Action::Roles(server_roles::Action::Create(role_edit(role)?)),
			),
			AppAction::EditRole {
				guild_id,
				role_id,
				role,
			} => state.request_server_admin(
				id(&guild_id)?,
				server_admin::Action::Roles(server_roles::Action::Edit {
					id: id(&role_id)?,
					edit: role_edit(role)?,
				}),
			),
			AppAction::DeleteRole { guild_id, role_id } => state.request_server_admin(
				id(&guild_id)?,
				server_admin::Action::Roles(server_roles::Action::Delete(id(&role_id)?)),
			),
			AppAction::MoveRole {
				guild_id,
				role_id,
				position,
			} => state.request_server_admin(
				id(&guild_id)?,
				server_admin::Action::Roles(server_roles::Action::Move {
					id: id(&role_id)?,
					position,
				}),
			),
			AppAction::SetMemberRole {
				guild_id,
				user_id,
				role_id,
				assigned,
			} => state.request_server_admin(
				id(&guild_id)?,
				server_admin::Action::SetRole {
					user: id(&user_id)?,
					role: id(&role_id)?,
					assigned,
				},
			),
			AppAction::SetMemberNickname {
				guild_id,
				user_id,
				nickname,
			} => state.request_server_admin(
				id(&guild_id)?,
				server_admin::Action::SetNickname {
					user: id(&user_id)?,
					nick: nickname,
				},
			),
			AppAction::KickMember { guild_id, user_id } => state.request_server_admin(
				id(&guild_id)?,
				server_admin::Action::Kick {
					user: id(&user_id)?,
					reason: None,
				},
			),
			AppAction::PruneMembers {
				guild_id,
				days,
				execute,
			} => state.request_server_admin(
				id(&guild_id)?,
				server_admin::Action::Prune { days, execute },
			),
			AppAction::SetMemberListVisible { guild_id, enabled } => state.request_server_admin(
				id(&guild_id)?,
				server_admin::Action::ShowMembers { enabled },
			),
			AppAction::RenameServerEmoji {
				guild_id,
				emoji_id,
				name,
			} => state.request_server_admin(
				id(&guild_id)?,
				server_admin::Action::RenameEmoji {
					id: id(&emoji_id)?,
					name,
				},
			),
			AppAction::DeleteServerEmoji { guild_id, emoji_id } => state.request_server_admin(
				id(&guild_id)?,
				server_admin::Action::DeleteEmoji { id: id(&emoji_id)? },
			),
			_ => return Err("Unsupported app action".into()),
		};
		queue(command, commands)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn apply(action: AppAction) -> (State, Command) {
		let mut state = test_support::demo_state();
		let mut commands = Vec::new();
		MessagingUi::default()
			.apply_extension_admin_action(&mut state, action, &mut commands)
			.unwrap();
		assert_eq!(commands.len(), 1);
		(state, commands.pop().unwrap())
	}

	#[test]
	fn channel_and_server_actions_use_native_admission() {
		let (_, command) = apply(AppAction::SetChannelMute {
			channel_id: "20".into(),
			duration_seconds: Some(3600),
		});
		assert!(matches!(
			command,
			Command::ChannelAction {
				channel: Id(20),
				action: Action::Mute(Mute::For(3600)),
				..
			}
		));

		let (_, command) = apply(AppAction::SetChannelNotifications {
			channel_id: "20".into(),
			level: 1,
		});
		assert!(matches!(
			command,
			Command::ChannelAction {
				channel: Id(20),
				action: Action::Notifications(1),
				..
			}
		));

		let (_, command) = apply(AppAction::SetGuildHideMuted {
			guild_id: "10".into(),
			hide: true,
		});
		assert!(matches!(
			command,
			Command::ChannelAction {
				guild: Id(10),
				action: Action::HideMuted(true),
				..
			}
		));

		let (_, command) = apply(AppAction::CreateChannel {
			guild_id: "10".into(),
			name: "sdk-room".into(),
			kind: "forum".into(),
		});
		assert!(
			matches!(command, Command::ChannelAction { guild: Id(10), action: Action::Create { name, kind: CreateKind::Forum, .. }, .. } if name == "sdk-room")
		);

		let (_, command) = apply(AppAction::CreateServerInvite {
			guild_id: "10".into(),
			channel_id: Some("20".into()),
			max_age: 3600,
			max_uses: 5,
			temporary: true,
		});
		assert!(matches!(
			command,
			Command::ServerAction {
				action: client_core::server_actions::Action::CreateInvite {
					guild: Id(10),
					channel: Id(20),
					options: InviteOptions {
						max_age: 3600,
						max_uses: 5,
						temporary: true
					}
				},
				..
			}
		));
	}

	#[test]
	fn destructive_and_conversation_actions_keep_native_guards() {
		let (_, command) = apply(AppAction::DeleteChannel {
			channel_id: "20".into(),
		});
		assert!(matches!(
			command,
			Command::ChannelAction {
				channel: Id(20),
				action: Action::Delete,
				..
			}
		));

		let (_, command) = apply(AppAction::RenameGroup {
			channel_id: "29".into(),
			name: "SDK group".into(),
		});
		assert!(
			matches!(command, Command::GroupAction { action: client_core::group_actions::Action::Edit { channel: Id(29), name: Some(name), icon: Patch::Absent }, .. } if name == "SDK group")
		);

		let (_, command) = apply(AppAction::CloseDm {
			channel_id: "22".into(),
		});
		assert!(matches!(
			command,
			Command::UserAction {
				action: client_core::user_actions::Action::CloseDm(Id(22)),
				..
			}
		));

		let (_, command) = apply(AppAction::SetConversationMuted {
			channel_id: "29".into(),
			muted: true,
		});
		assert!(matches!(
			command,
			Command::UserAction {
				action: client_core::user_actions::Action::Mute {
					channel: Id(29),
					muted: true,
					duration: None,
				},
				..
			}
		));

		let mut state = test_support::demo_state();
		let mut commands = Vec::new();
		assert!(
			MessagingUi::default()
				.apply_extension_admin_action(
					&mut state,
					AppAction::CloseDm {
						channel_id: "29".into()
					},
					&mut commands,
				)
				.is_err()
		);
		assert!(commands.is_empty());
	}

	#[test]
	fn patches_map_to_native_bounded_models() {
		let edit = role_edit(RolePatch {
			name: Some("Helpers".into()),
			permissions: Some("8".into()),
			permission_mask: Some("12".into()),
			primary_color: Some(0x12_34_56),
			unicode_emoji: Some("🧰".into()),
			..Default::default()
		})
		.unwrap();
		assert_eq!(edit.permissions, Some(8));
		assert_eq!(edit.permission_mask, 12);
		assert_eq!(edit.colors.unwrap().primary, 0x12_34_56);
		assert_eq!(edit.unicode_emoji, Patch::Value("🧰".into()));
		assert!(edit.valid());

		let settings = settings_edit(ServerSettingsPatch {
			name: Some("SDK server".into()),
			clear_system_channel: true,
			afk_channel_id: Some("21".into()),
			afk_timeout: Some(300),
			..Default::default()
		})
		.unwrap();
		assert_eq!(settings.system_channel_id, Patch::Null);
		assert_eq!(settings.afk_channel_id, Patch::Value(Id(21)));
		assert!(settings.valid());
	}

	#[test]
	fn unloaded_server_controls_are_rejected_by_native_admission() {
		let mut state = test_support::demo_state();
		let mut commands = Vec::new();
		assert!(
			MessagingUi::default()
				.apply_extension_admin_action(
					&mut state,
					AppAction::KickMember {
						guild_id: "10".into(),
						user_id: "2".into(),
					},
					&mut commands,
				)
				.is_err()
		);
		assert!(commands.is_empty());
	}
}
