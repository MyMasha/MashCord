//! Synthetic channel responses; this module never reaches a network adapter.
use client_core::{
	Event, State,
	auth::Failure,
	channel_actions::{
		Action, Edit, ForumEdit, InviteAction, Mute, Outcome, PostDetails, VoiceEdit,
	},
};
use model::{Channel, Id};

/// The forum settings a fixture channel carries, as the service would report them.
fn forum_settings(source: &Channel) -> Option<Box<ForumEdit>> {
	if !matches!(source.kind, 15 | 16) {
		return None;
	}
	let tags = source.tags.as_deref().cloned().unwrap_or_default();
	Some(Box::new(ForumEdit {
		tags: tags.available,
		require_tag: tags.required,
		reaction: tags.reaction,
		layout: tags.layout,
		sort: tags.sort,
		match_all: tags.match_all,
		hide_after: 4320,
		..ForumEdit::default()
	}))
}

/// The voice/stage channel settings a fixture channel carries, as the service would report them.
fn voice_settings(state: &State, source: &Channel) -> Option<Box<VoiceEdit>> {
	if !matches!(source.kind, 2 | 13) {
		return None;
	}
	Some(Box::new(VoiceEdit {
		user_limit: source.user_limit.unwrap_or(0),
		voice_status: (source.kind == 2)
			.then(|| state.voice_status(source.id).map(str::to_owned))
			.flatten(),
		..VoiceEdit::default()
	}))
}

pub fn execute(
	state: &State,
	guild: Id,
	channel: Id,
	request: u64,
	action: Action,
	next_id: &mut u64,
) -> Event {
	let result = state
		.channel(channel)
		.ok_or(Failure::Forbidden)
		.map(|source| match action {
			Action::Move { .. } => Outcome::Moved,
			Action::Load => {
				Outcome::Details(state.channel_details(channel).cloned().unwrap_or_else(|| {
					Edit {
						name: source.name.clone(),
						kind: Some(source.kind),
						default_auto_archive_duration: matches!(source.kind, 0 | 5).then_some(4320),
						overwrites: state
							.permissions
							.channels
							.get(&channel)
							.and_then(|p| p.overwrites.clone())
							.unwrap_or_default(),
						forum: forum_settings(source),
						voice: voice_settings(state, source),
						..Edit::default()
					}
				}))
			}
			Action::SyncPermissions => {
				let overwrites = source
					.parent_id
					.and_then(|parent| state.permissions.channels.get(&parent))
					.and_then(|p| p.overwrites.clone())
					.unwrap_or_default();
				Outcome::Channel {
					channel: Box::new(source.clone()),
					permissions: Some(model::permissions::Channel {
						id: source.id,
						guild,
						overwrites: Some(overwrites),
					}),
				}
			}
			Action::SetVoiceStatus { status } => Outcome::VoiceStatus(status),
			action @ (Action::PostLoad
			| Action::PostFollow(_)
			| Action::PostArchive(_)
			| Action::PostLock(_)
			| Action::PostRename(_)
			| Action::PostPin(_)
			| Action::PostMute(_)
			| Action::PostNotifications(_)
			| Action::EditThread(_)) => {
				let mut details = state.post_details(channel).copied().unwrap_or(PostDetails {
					owner: state.user.as_ref().map(|u| u.id),
					level: 3,
					..PostDetails::default()
				});
				let mut updated = source.clone();
				match action {
					Action::PostFollow(value) => details.followed = value,
					Action::PostArchive(value) => details.archived = value,
					Action::PostLock(value) => details.locked = value,
					Action::PostRename(value) => updated.name = value,
					Action::PostPin(value) => details.pinned = value,
					Action::PostNotifications(value) => details.level = value,
					Action::EditThread(edit) => {
						if let Some(name) = edit.name {
							updated.name = name;
						}
						if let Some(archived) = edit.archived {
							details.archived = archived;
						}
						if let Some(locked) = edit.locked {
							details.locked = locked;
						}
					}
					Action::PostMute(value) => {
						details.muted = value != Mute::Unmute;
						details.mute_until = if let Mute::For(seconds) = value {
							Some(
								std::time::SystemTime::now()
									.duration_since(std::time::UNIX_EPOCH)
									.unwrap_or_default()
									.as_secs() as i64 + i64::from(seconds),
							)
						} else {
							None
						};
					}
					_ => {}
				}
				Outcome::Post {
					channel: Box::new(updated),
					details,
				}
			}
			Action::ThreadMemberAdd { user } => Outcome::ThreadMemberChanged { user, added: true },
			Action::ThreadMemberRemove { user } => {
				Outcome::ThreadMemberChanged { user, added: false }
			}
			Action::Delete => Outcome::Deleted,
			Action::CreateThread { name, private, .. } => {
				*next_id += 1;
				let mut thread = source.clone();
				thread.id = Id(*next_id);
				thread.kind = if private { 12 } else { 11 };
				thread.parent_id = Some(source.id);
				thread.name = name;
				thread.last_message = None;
				thread.message_count = Some(0);
				thread.icon = None;
				Outcome::Channel {
					channel: Box::new(thread),
					permissions: None,
				}
			}
			Action::Mute(mute) => Outcome::Preferences {
				muted: Some(mute != Mute::Unmute),
				level: None,
				mute_until: if let Mute::For(seconds) = mute {
					Some(
						std::time::SystemTime::now()
							.duration_since(std::time::UNIX_EPOCH)
							.unwrap_or_default()
							.as_secs() as i64 + i64::from(seconds),
					)
				} else {
					None
				},
			},
			Action::Notifications(level) => Outcome::Preferences {
				muted: None,
				level: Some(level),
				mute_until: None,
			},
			Action::HideMuted(hide) => Outcome::HideMuted(hide),
			action => {
				let mut updated = source.clone();
				let permission_source = if matches!(action, Action::Create { .. }) {
					if source.kind == 4 {
						Some(source.id)
					} else {
						source.parent_id
					}
				} else if matches!(action, Action::CreateCategory { .. }) {
					None
				} else {
					Some(source.id)
				};
				if let Action::Create { kind, .. } = &action {
					updated.kind = kind.wire_kind();
					updated.parent_id = if source.kind == 4 {
						Some(source.id)
					} else {
						source.parent_id
					};
				} else if matches!(action, Action::CreateCategory { .. }) {
					updated.kind = 4;
					updated.parent_id = None;
				}
				let mut edited_overwrites = None;
				match action {
					Action::Edit { after, .. } => {
						updated.name = after.name;
						if let Some(kind) = after.kind {
							updated.kind = kind;
						}
						edited_overwrites = Some(after.overwrites);
						if let Some(forum) = after.forum {
							let mut tags = updated.tags.take().unwrap_or_default();
							tags.available = forum.tags;
							for tag in &mut tags.available {
								if tag.id.0 == 0 {
									*next_id += 1;
									tag.id = Id(*next_id);
								}
							}
							tags.required = forum.require_tag;
							tags.reaction = forum.reaction;
							tags.layout = forum.layout;
							tags.sort = forum.sort;
							tags.match_all = forum.match_all;
							updated.tags = (!tags.is_empty()).then_some(tags);
						}
						if let Some(voice) = after.voice {
							updated.user_limit = (voice.user_limit > 0).then_some(voice.user_limit);
						}
					}
					Action::Create {
						name, overwrites, ..
					} => {
						*next_id += 1;
						updated.id = Id(*next_id);
						updated.name = name;
						updated.last_message = None;
						updated.message_count = None;
						updated.icon = None;
						if let Some(overwrites) = overwrites {
							edited_overwrites = Some(overwrites);
						}
					}
					Action::Duplicate { name } | Action::CreateCategory { name } => {
						*next_id += 1;
						updated.id = Id(*next_id);
						updated.name = name;
						updated.last_message = None;
						updated.message_count = None;
						updated.icon = None;
					}
					_ => unreachable!(),
				}
				Outcome::Channel {
					permissions: Some(model::permissions::Channel {
						id: updated.id,
						guild,
						overwrites: edited_overwrites.or_else(|| {
							permission_source
								.and_then(|id| state.permissions.channels.get(&id))
								.and_then(|p| p.overwrites.clone())
								.or(Some(vec![]))
						}),
					}),
					channel: Box::new(updated),
				}
			}
		});
	Event::ChannelAction(client_core::channel_actions::Event::Finished {
		guild,
		channel,
		request,
		result,
	})
}

pub fn execute_invites(
	state: &State,
	guild: Id,
	channel: Id,
	request: u64,
	action: InviteAction,
) -> Event {
	use model::server_invites::Invite;
	let now = std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.unwrap_or_default()
		.as_nanos() as i128;
	let channel_name = state.channel(channel).map(|c| c.name.clone());
	let mut items = state
		.channel_invites
		.items
		.as_ref()
		.filter(|_| state.channel_invites.channel == Some(channel))
		.cloned()
		.unwrap_or_else(|| {
			vec![Invite {
				code: format!("ch-demo-{}", channel.0),
				inviter: state.user.clone(),
				channel: Some(channel),
				channel_name: channel_name.clone(),
				uses: Some(2),
				max_uses: Some(0),
				max_age: Some(86_400),
				created_at: Some(now - 3600 * 1_000_000_000),
				expires_at: Some(now + 82_800 * 1_000_000_000),
				temporary: Some(false),
				roles: None,
			}]
		});
	match action {
		InviteAction::Load => {}
		InviteAction::Create(options) => {
			items.push(Invite {
				code: format!("ch-synthetic-{request}"),
				inviter: state.user.clone(),
				channel: Some(channel),
				channel_name,
				uses: Some(0),
				max_uses: Some(u64::from(options.max_uses)),
				max_age: Some(u64::from(options.max_age)),
				created_at: Some(now),
				expires_at: (options.max_age != 0)
					.then_some(now + i128::from(options.max_age) * 1_000_000_000),
				temporary: Some(options.temporary),
				roles: None,
			});
		}
		InviteAction::Revoke { code } => items.retain(|invite| invite.code != code),
	}
	Event::ChannelInvites {
		guild,
		channel,
		request,
		result: Ok(items),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn offline_edit_create_and_delete_use_the_real_reducer() {
		let mut state = test_support::chat_demo_state();
		let mut permissions = test_support::permission_snapshot(&state);
		for guild in &mut permissions.guilds {
			guild.owner = state.user.as_ref().map(|u| u.id);
		}
		state.permissions.replace(permissions).unwrap();
		let mut next_id = 100_000;
		let run = |state: &mut State, channel, action, next_id: &mut u64| {
			let client_core::Command::ChannelAction {
				guild,
				channel,
				request,
				action,
			} = state.request_channel_action(channel, action).unwrap()
			else {
				panic!("channel command")
			};
			let event = execute(state, guild, channel, request, action, next_id);
			state.apply(client_core::Envelope {
				generation: state.generation,
				event,
			});
		};
		run(&mut state, Id(20), Action::Load, &mut next_id);
		let before = state.channel_details(Id(20)).unwrap().clone();
		let after = Edit {
			name: "renamed".into(),
			topic: "new topic".into(),
			..before.clone()
		};
		run(
			&mut state,
			Id(20),
			Action::Edit {
				before,
				after: after.clone(),
			},
			&mut next_id,
		);
		run(&mut state, Id(20), Action::Load, &mut next_id);
		assert_eq!(state.channel_details(Id(20)), Some(&after));
		run(
			&mut state,
			Id(20),
			Action::CreateCategory {
				name: "spaces".into(),
			},
			&mut next_id,
		);
		let category = Id(next_id);
		assert_eq!(state.channel(category).unwrap().kind, 4);
		assert_eq!(state.channel(category).unwrap().parent_id, None);
		use client_core::channel_actions::CreateKind;
		for kind in [
			CreateKind::Text,
			CreateKind::Voice,
			CreateKind::Stage,
			CreateKind::Forum,
			CreateKind::Media,
		] {
			run(
				&mut state,
				category,
				Action::Create {
					name: "new-channel".into(),
					kind,
					overwrites: None,
				},
				&mut next_id,
			);
			assert!(state.can_view(Id(next_id)));
			assert_eq!(state.channel(Id(next_id)).unwrap().kind, kind.wire_kind());
			assert_eq!(
				state.channel(Id(next_id)).unwrap().parent_id,
				Some(category)
			);
		}
		let created = Id(next_id);
		run(&mut state, created, Action::Delete, &mut next_id);
		assert!(state.channel(created).is_none());
	}

	#[test]
	fn offline_threads_are_started_from_a_message_and_closed_from_the_channel_list() {
		let mut state = test_support::chat_demo_state();
		state
			.permissions
			.replace(test_support::permission_snapshot(&state))
			.unwrap();
		let mut next_id = 300_000;
		let parent = Id(20);
		assert!(state.can_create_thread(parent));
		let starter = state
			.timeline
			.iter()
			.find(|message| message.channel == parent)
			.map(|message| message.id)
			.expect("the fixture channel has messages");
		let client_core::Command::ChannelAction {
			guild,
			channel,
			request,
			action,
		} = state
			.request_channel_action(
				parent,
				Action::CreateThread {
					name: "Synthetic thread".into(),
					message: Some(starter),
					private: false,
					invitable: true,
					auto_archive_duration: 1440,
					starter_content: None,
				},
			)
			.expect("a thread may be started here")
		else {
			panic!("channel command")
		};
		let event = execute(&state, guild, channel, request, action, &mut next_id);
		state.apply(client_core::Envelope {
			generation: state.generation,
			event,
		});
		let thread = Id(next_id);
		let created = state.channel(thread).expect("the thread joined navigation");
		assert_eq!(created.parent_id, Some(parent));
		assert_eq!(created.kind, 11);
		assert!(
			state.is_thread_channel(thread) && state.can_manage_post(thread),
			"a text-channel thread supports the same close/delete actions as a forum post"
		);
		let client_core::Command::ChannelAction {
			guild,
			channel,
			request,
			action,
		} = state
			.request_channel_action(thread, Action::Delete)
			.expect("a managed thread can be deleted")
		else {
			panic!("channel command")
		};
		let event = execute(&state, guild, channel, request, action, &mut next_id);
		state.apply(client_core::Envelope {
			generation: state.generation,
			event,
		});
		assert!(state.channel(thread).is_none());
	}
}
