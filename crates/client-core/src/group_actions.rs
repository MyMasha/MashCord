//! One explicit group write at a time; image data is never retained in state or echoed back.
use crate::{
	Command, State,
	auth::{AuthState, Failure},
};
use model::{ChannelPatch, Id, Patch};

pub const MAX_ICON_DATA_URI: usize = 22 + 4 * (256_usize * 1024).div_ceil(3);

pub enum Action {
	Leave(Id),
	Edit {
		channel: Id,
		name: Option<String>,
		icon: Patch<String>,
	},
	AddRecipient {
		channel: Id,
		user: Id,
	},
	RemoveRecipient {
		channel: Id,
		user: Id,
	},
	TransferOwner {
		channel: Id,
		owner: Id,
	},
	CreateInvite {
		channel: Id,
		max_age: u32,
		max_uses: u16,
	},
}

impl Action {
	pub fn channel(&self) -> Id {
		match self {
			Self::Leave(channel)
			| Self::Edit { channel, .. }
			| Self::AddRecipient { channel, .. }
			| Self::RemoveRecipient { channel, .. }
			| Self::TransferOwner { channel, .. }
			| Self::CreateInvite { channel, .. } => *channel,
		}
	}
	pub fn valid(&self) -> bool {
		self.channel().0 != 0
			&& match self {
				Self::Leave(_) => true,
				Self::AddRecipient { user, .. } | Self::RemoveRecipient { user, .. } => user.0 != 0,
				Self::TransferOwner { owner, .. } => owner.0 != 0,
				Self::CreateInvite {
					max_age, max_uses, ..
				} => *max_age <= 30 * 86_400 && *max_uses <= 100,
				Self::Edit { name, icon, .. } => {
					(name.is_some() || !matches!(icon, Patch::Absent))
						&& name.as_ref().is_none_or(|name| {
							!name.trim().is_empty()
								&& name.chars().count() <= 100
								&& name.capacity() <= 400
								&& !name.chars().any(char::is_control)
						}) && match icon {
						Patch::Value(uri) => {
							uri.capacity() <= MAX_ICON_DATA_URI
								&& uri
									.strip_prefix("data:image/png;base64,")
									.is_some_and(|data| {
										!data.is_empty()
											&& data.bytes().all(|b| {
												b.is_ascii_alphanumeric() || b"+/=".contains(&b)
											})
									})
						}
						_ => true,
					}
				}
			}
	}
}
pub enum Event {
	Written {
		channel: Id,
		request: u64,
		result: Result<Option<ChannelPatch>, Failure>,
	},
	InviteCreated {
		channel: Id,
		request: u64,
		result: Result<String, Failure>,
	},
}
#[derive(Default)]
pub struct Actions {
	sequence: u64,
	// channel, request, leaving, renaming, newer service change observed
	pending: Option<(Id, u64, bool, bool, bool)>,
	status: Option<(Id, &'static str)>,
	completed: Option<(Id, u64, bool)>,
	created_invite: Option<(Id, String)>,
}
impl Actions {
	pub(crate) fn reset(&mut self) {
		*self = Self {
			sequence: self.sequence,
			// READY can follow a canceled write without changing session generation.
			// Keep its bounded outcome so an open editor can leave the busy state.
			completed: self.completed,
			status: self.status,
			..Self::default()
		};
	}
}
impl State {
	pub fn group_action_pending(&self) -> bool {
		self.group_actions.pending.is_some()
	}
	pub fn group_action_status(&self, channel: Id) -> Option<&'static str> {
		self.group_actions
			.status
			.filter(|(id, _)| *id == channel)
			.map(|(_, text)| text)
	}
	pub fn group_action_completed(&self, channel: Id, request: u64) -> Option<bool> {
		self.group_actions
			.completed
			.filter(|(id, seq, _)| *id == channel && *seq == request)
			.map(|(_, _, success)| success)
	}
	pub fn clear_group_action_result(&mut self, channel: Id) {
		if self
			.group_actions
			.status
			.is_some_and(|(id, _)| id == channel)
		{
			self.group_actions.status = None;
		}
	}
	pub fn is_group_dm(&self, channel: Id) -> bool {
		self.channel(channel)
			.is_some_and(|c| c.guild.is_none() && c.kind == 3)
	}
	pub fn leave_group_reason(&self, channel: Id) -> Option<&'static str> {
		if !self.is_group_dm(channel) {
			return Some("Group is no longer available");
		}
		if self.pending.iter().any(|p| p.channel == channel)
			|| self
				.voice
				.active
				.as_ref()
				.is_some_and(|call| call.channel == channel)
		{
			return Some("Finish pending messages and leave the call before leaving this group");
		}
		None
	}
	pub fn leave_group(&mut self, channel: Id) -> Option<Command> {
		if let Some(reason) = self.leave_group_reason(channel) {
			self.group_actions.status = Some((channel, reason));
			return None;
		}
		self.request_group_action(Action::Leave(channel))
	}
	pub fn edit_group(
		&mut self,
		channel: Id,
		name: Option<String>,
		icon: Patch<String>,
	) -> Option<Command> {
		self.request_group_action(Action::Edit {
			channel,
			name,
			icon,
		})
	}
	pub fn group_created_invite(&self, channel: Id) -> Option<&str> {
		self.group_actions
			.created_invite
			.as_ref()
			.filter(|(id, _)| *id == channel)
			.map(|(_, url)| url.as_str())
	}
	pub fn is_group_owner(&self, channel: Id) -> bool {
		let Some(me) = self.user.as_ref().map(|u| u.id) else {
			return false;
		};
		self.channel(channel)
			.filter(|c| c.guild.is_none() && c.kind == 3)
			.and_then(|c| c.owner_id)
			.is_some_and(|owner| owner == me)
	}
	pub fn add_group_recipient(&mut self, channel: Id, user: Id) -> Option<Command> {
		let group = self
			.channel(channel)
			.filter(|c| c.guild.is_none() && c.kind == 3)?;
		if user.0 == 0
			|| self.user.as_ref().is_some_and(|me| me.id == user)
			|| group.recipients.len() >= crate::user_actions::MAX_GROUP_RECIPIENTS
			|| group.recipients.iter().any(|r| r.id == user)
		{
			return None;
		}
		self.request_group_action(Action::AddRecipient { channel, user })
	}
	pub fn remove_group_recipient(&mut self, channel: Id, user: Id) -> Option<Command> {
		let group = self
			.channel(channel)
			.filter(|c| c.guild.is_none() && c.kind == 3)?;
		if user.0 == 0
			|| self.user.as_ref().is_some_and(|me| me.id == user)
			|| (group.owner_id.is_some() && !self.is_group_owner(channel))
			|| !group.recipients.iter().any(|r| r.id == user)
		{
			return None;
		}
		self.request_group_action(Action::RemoveRecipient { channel, user })
	}
	pub fn transfer_group_owner(&mut self, channel: Id, owner: Id) -> Option<Command> {
		let group = self
			.channel(channel)
			.filter(|c| c.guild.is_none() && c.kind == 3)?;
		if owner.0 == 0
			|| self.user.as_ref().is_some_and(|me| me.id == owner)
			|| (group.owner_id.is_some() && !self.is_group_owner(channel))
			|| !group.recipients.iter().any(|r| r.id == owner)
		{
			return None;
		}
		self.request_group_action(Action::TransferOwner { channel, owner })
	}
	pub fn create_group_invite(
		&mut self,
		channel: Id,
		max_age: u32,
		max_uses: u16,
	) -> Option<Command> {
		self.request_group_action(Action::CreateInvite {
			channel,
			max_age,
			max_uses,
		})
	}
	fn request_group_action(&mut self, action: Action) -> Option<Command> {
		let channel = action.channel();
		if self.group_action_pending() || !self.is_group_dm(channel) {
			return None;
		}
		if !action.valid() {
			self.group_actions.status = Some((
				channel,
				"Use a group name of 1–100 characters and a supported icon",
			));
			return None;
		}
		if !self.demo && (self.auth != AuthState::Authenticated || !self.gateway_connected) {
			self.group_actions.status =
				Some((channel, "Group actions unavailable while disconnected"));
			return None;
		}
		self.group_actions.sequence = self.group_actions.sequence.wrapping_add(1);
		let request = self.group_actions.sequence;
		self.group_actions.pending = Some((
			channel,
			request,
			matches!(action, Action::Leave(_)),
			matches!(&action, Action::Edit { name: Some(_), .. }),
			false,
		));
		self.group_actions.status = None;
		self.group_actions.completed = None;
		Some(Command::GroupAction { action, request })
	}
	pub(crate) fn cancel_group_action(&mut self) {
		if let Some((channel, request, _, _, _)) = self.group_actions.pending.take() {
			self.group_actions.status =
				Some((channel, "Outcome unknown; check Discord before retrying"));
			self.group_actions.completed = Some((channel, request, false));
		}
	}
	pub(crate) fn observe_group_change(&mut self, channel: Id, recreated: bool) {
		if let Some((target, _, leaving, _, observed)) = &mut self.group_actions.pending
			&& *target == channel
			&& (recreated || !*leaving)
		{
			*observed = true;
		}
	}
	pub(crate) fn apply_group_action(&mut self, event: Event) -> Result<(), &'static str> {
		let (channel, request) = match &event {
			Event::Written {
				channel, request, ..
			}
			| Event::InviteCreated {
				channel, request, ..
			} => (*channel, *request),
		};
		let Some((target, sequence, leaving, renaming, observed)) = self.group_actions.pending
		else {
			return Ok(());
		};
		if channel != target || request != sequence {
			return Ok(());
		}
		self.group_actions.pending = None;
		if let Event::InviteCreated { result, .. } = event {
			match result {
				Ok(url) => {
					self.group_actions.created_invite = Some((channel, url));
					self.group_actions.completed = Some((channel, request, true));
					self.group_actions.status = Some((channel, "Group invite created"));
					self.status = "Group invite created";
				}
				Err(failure) => {
					self.group_actions.completed = Some((channel, request, false));
					self.group_actions.status = Some((channel, failure.label()));
					self.status = failure.label();
					if failure.ends_session() {
						self.fail(failure);
					}
				}
			}
			return Ok(());
		}
		let Event::Written { result, .. } = event else {
			unreachable!()
		};
		let result = result.and_then(|patch| {
			if leaving && patch.is_none() {
				return Ok(None);
			}
			if !leaving && patch.is_none() {
				// Recipient add/remove returns 204 empty.
				return Ok(None);
			}
			if !leaving
				&& patch.as_ref().is_some_and(|p| {
					p.id == channel
						&& match &p.name {
							Patch::Value(name) => {
								!name.is_empty()
									&& name.chars().count() <= 100
									&& name.capacity() <= 400
							}
							Patch::Absent => !renaming,
							Patch::Null => false,
						} && match &p.icon {
						Patch::Value(hash) => {
							model::valid_avatar_hash(hash) && hash.capacity() <= 128
						}
						Patch::Null => true,
						Patch::Absent => !matches!(p.owner_id, Patch::Absent) || !renaming,
					}
				}) {
				Ok(patch)
			} else {
				Err(Failure::Ambiguous)
			}
		});
		self.group_actions.completed = Some((channel, request, result.is_ok()));
		let status = match result {
			Err(failure) => {
				if failure.ends_session() {
					self.fail(failure);
				}
				failure.label()
			}
			Ok(_) if observed => "Request completed; latest group settings shown",
			Ok(Some(patch)) => {
				if let Some(index) = self.channel_index(channel)
					&& let Some(group) = self
						.channels
						.get_mut(index)
						.filter(|c| c.kind == 3 && c.guild.is_none())
				{
					if let Patch::Value(name) = patch.name {
						group.name = name;
					}
					match patch.icon {
						Patch::Value(hash) => group.icon = Some(hash),
						Patch::Null => group.icon = None,
						Patch::Absent => {}
					}
					if let Patch::Value(owner) = patch.owner_id {
						group.owner_id = Some(owner);
					}
					self.invalidate_navigation();
				}
				"Group updated"
			}
			Ok(None) if leaving => {
				self.remove_channels(&std::collections::BTreeSet::from([channel]));
				if self.selected == Some(channel) {
					self.arrived_home();
				}
				"Left group"
			}
			Ok(None) => "Group members updated",
		};
		self.group_actions.status = Some((channel, status));
		self.status = status;
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Envelope, Event as CoreEvent};
	fn state() -> State {
		State {
			demo: true,
			selected: Some(Id(10)),
			channels: vec![model::Channel {
				user_limit: None,
				slowmode: 0,
				topic: None,
				owner_id: None,
				nsfw: false,
				id: Id(10),
				guild: None,
				kind: 3,
				name: "Group".into(),
				icon: None,
				last_message: None,
				parent_id: None,
				position: 0,
				recipients: vec![],
				member_list_id: None,
				tags: None,
				message_count: None,
			}],
			..State::default()
		}
	}
	fn patch(name: &str) -> ChannelPatch {
		ChannelPatch {
			user_limit: Patch::Absent,
			slowmode: Patch::Absent,
			topic: Patch::Absent,
			owner_id: Patch::Absent,
			nsfw: Patch::Absent,
			id: Id(10),
			name: Patch::Value(name.into()),
			icon: Patch::Null,
			last_message: Patch::Absent,
			parent_id: Patch::Absent,
			position: Patch::Absent,
			kind: Patch::Absent,
			message_count: Patch::Absent,
			tags: Patch::Absent,
		}
	}
	fn finish(state: &mut State, command: Command, result: Result<Option<ChannelPatch>, Failure>) {
		let Command::GroupAction { action, request } = command else {
			panic!("wrong command");
		};
		state.apply(Envelope {
			generation: state.generation,
			event: CoreEvent::GroupAction(Event::Written {
				channel: action.channel(),
				request,
				result,
			}),
		});
	}
	#[test]
	fn group_actions_confirm_writes_keep_drafts_and_respect_newer_service_state() {
		{
			let mut state = state();
			assert!(state.close_dm(Id(10)).is_none());
			assert!(state.set_dm_muted(Id(10), true).is_some());
			assert!(
				state
					.edit_group(Id(10), Some(" ".into()), Patch::Absent)
					.is_none()
			);
			assert!(
				state
					.edit_group(Id(10), Some("x".repeat(101)), Patch::Absent)
					.is_none()
			);
			let edit = state
				.edit_group(Id(10), Some("New name".into()), Patch::Absent)
				.unwrap();
			assert_eq!(state.channel(Id(10)).unwrap().name, "Group");
			assert!(state.leave_group(Id(10)).is_none());
			finish(&mut state, edit, Err(Failure::Forbidden));
			assert_eq!(state.group_action_completed(Id(10), 1), Some(false));
			assert_eq!(state.channel(Id(10)).unwrap().name, "Group");
			let edit = state
				.edit_group(Id(10), Some("New name".into()), Patch::Absent)
				.unwrap();
			finish(&mut state, edit, Ok(Some(patch("New name"))));
			assert_eq!(state.channel(Id(10)).unwrap().name, "New name");
			assert_eq!(state.group_action_completed(Id(10), 2), Some(true));
			let edit = state
				.edit_group(Id(10), Some("Older".into()), Patch::Absent)
				.unwrap();
			state.apply(Envelope {
				generation: state.generation,
				event: CoreEvent::ChannelChanged(patch("Latest")),
			});
			finish(&mut state, edit, Ok(Some(patch("Older"))));
			assert_eq!(state.channel(Id(10)).unwrap().name, "Latest");
			let stale = state.leave_group(Id(10)).unwrap();
			state.cancel_group_action();
			let current = state.leave_group(Id(10)).unwrap();
			finish(&mut state, stale, Ok(None));
			assert!(state.group_action_pending());
			state.drafts.insert(Id(10), "Keep draft".into());
			finish(&mut state, current, Ok(None));
			assert!(state.channel(Id(10)).is_none());
			assert_eq!(state.selected, None);
			assert_eq!(state.drafts[&Id(10)], "Keep draft");
		}
		{
			let mut state = state();
			let name = "A long recipient name, ".repeat(8);
			state.channels[0].name = name.clone();
			state.channels[0].icon = Some("0123456789abcdef0123456789abcdef".into());
			assert!(state.edit_group(Id(10), None, Patch::Absent).is_none());
			let edit = state.edit_group(Id(10), None, Patch::Null).unwrap();
			let mut response = patch("unused");
			response.name = Patch::Absent;
			finish(&mut state, edit, Ok(Some(response)));
			assert_eq!(state.channels[0].name, name);
			assert!(state.channels[0].icon.is_none());
			let rename = state
				.edit_group(Id(10), Some("Renamed".into()), Patch::Absent)
				.unwrap();
			let mut response = patch("unused");
			response.name = Patch::Absent;
			finish(&mut state, rename, Ok(Some(response)));
			assert_eq!(state.group_action_completed(Id(10), 2), Some(false));
			assert_eq!(state.channels[0].name, name);
		}
	}
	#[test]
	fn group_leave_guards_rejoined_channel_pending_messages_and_session_reset() {
		let mut state = state();
		state.pending.push(crate::Pending {
			sticker: None,
			channel: Id(10),
			nonce: "pending".into(),
			content: "pending".into(),
			attachments: vec![],
			delivery: crate::Delivery::Sending,
			confirmed: None,
			reply: None,
			tts: false,
		});
		assert!(state.leave_group(Id(10)).is_none());
		state.pending.clear();
		let leave = state.leave_group(Id(10)).unwrap();
		let channel = state.channel(Id(10)).unwrap().clone();
		state.apply(Envelope {
			generation: state.generation,
			event: CoreEvent::Unavailable(Id(10)),
		});
		state.apply(Envelope {
			generation: state.generation,
			event: CoreEvent::ChannelCreated(channel),
		});
		finish(&mut state, leave, Ok(None));
		assert!(state.channel(Id(10)).is_some());
		let edit = state
			.edit_group(Id(10), Some("New name".into()), Patch::Absent)
			.unwrap();
		state.command_rejected(edit);
		assert!(!state.group_action_pending());
		let interrupted = state
			.edit_group(Id(10), Some("Interrupted".into()), Patch::Absent)
			.unwrap();
		let request = match &interrupted {
			Command::GroupAction { request, .. } => *request,
			_ => unreachable!(),
		};
		state.apply(Envelope {
			generation: state.generation,
			event: CoreEvent::Ready {
				user: model::User {
					primary_guild: None,
					cosmetics: None,
					id: Id(1),
					name: "Synthetic".into(),
					avatar: None,
					webhook: false,
					kind: Default::default(),
					discriminator: 0,
				},
				channels: state.channels.clone(),
				guilds: vec![],
				permissions: Default::default(),
			},
		});
		assert_eq!(state.group_action_completed(Id(10), request), Some(false));
		finish(&mut state, interrupted, Ok(Some(patch("Interrupted"))));
		assert_eq!(state.channel(Id(10)).unwrap().name, "Group");
		state.demo = false;
		state.gateway_connected = false;
		assert!(state.leave_group(Id(10)).is_none());
		state.demo = true;
		let leave = state.leave_group(Id(10)).unwrap();
		let Command::GroupAction { action, request } = leave else {
			unreachable!()
		};
		let generation = state.generation;
		state.logout();
		state.apply(Envelope {
			generation,
			event: CoreEvent::GroupAction(Event::Written {
				channel: action.channel(),
				request,
				result: Ok(None),
			}),
		});
		assert_eq!(state.group_action_completed(Id(10), request), None);
	}
}
