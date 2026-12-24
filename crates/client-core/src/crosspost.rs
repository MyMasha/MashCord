//! Announcement channel crossposting (`POST /channels/{c}/messages/{m}/crosspost`)
//! and following (`POST /channels/{id}/followers`).
use crate::{
	Command, State,
	auth::{AuthState, Failure},
};
use model::{Id, Message, MessagePatch, Patch, permissions as p};

#[derive(Default)]
pub struct Crosspost {
	sequence: u64,
	pub pending: Option<(Id, Id, u64)>,
	pub status: Option<(Id, &'static str)>,
	pub follow_pending: Option<(Id, Id, u64)>,
	pub follow_status: Option<(Id, &'static str)>,
}

impl Crosspost {
	pub(crate) fn reset(&mut self) {
		self.pending = None;
		self.status = None;
		self.follow_pending = None;
		self.follow_status = None;
		self.sequence = self.sequence.wrapping_add(1);
	}
}

impl State {
	pub fn crosspost_pending(&self, message: Id) -> bool {
		self.crosspost
			.pending
			.is_some_and(|(_, id, _)| id == message)
	}

	pub fn can_follow_channel(&self, source: Id, target: Id) -> bool {
		if (!self.demo
			&& (self.auth != AuthState::Authenticated
				|| !self.gateway_connected
				|| self.freshness != model::Freshness::Fresh))
			|| self.crosspost.follow_pending.is_some()
			|| source.0 == 0
			|| target.0 == 0
			|| source == target
		{
			return false;
		}
		let Some(src) = self
			.channel(source)
			.filter(|c| c.guild.is_some() && c.is_announcement())
		else {
			return false;
		};
		let Some(dst) = self
			.channel(target)
			.filter(|c| c.guild.is_some() && c.kind == 0)
		else {
			return false;
		};
		if self.demo {
			return src.id != dst.id;
		}
		self.can_view(source) && self.permission(target, p::MANAGE_WEBHOOKS) == Some(true)
	}

	pub fn follow_channel(&mut self, source: Id, target: Id) -> Option<Command> {
		if !self.can_follow_channel(source, target) {
			return None;
		}
		self.crosspost.sequence = self.crosspost.sequence.wrapping_add(1);
		let request = self.crosspost.sequence;
		self.crosspost.follow_pending = Some((source, target, request));
		self.crosspost.follow_status = None;
		Some(Command::FollowChannel {
			source,
			target,
			request,
		})
	}

	pub(crate) fn apply_channel_followed(
		&mut self,
		source: Id,
		target: Id,
		request: u64,
		result: Result<(), Failure>,
	) {
		if self.crosspost.follow_pending != Some((source, target, request)) {
			return;
		}
		self.crosspost.follow_pending = None;
		match result {
			Ok(()) => {
				self.crosspost.follow_status = Some((source, "Announcement channel followed"));
				self.status = "Announcement channel followed";
			}
			Err(failure) => {
				self.crosspost.follow_status = Some((source, failure.label()));
				self.status = failure.label();
				if failure.ends_session() && failure != Failure::Capacity {
					self.fail(failure);
				}
			}
		}
	}

	pub fn can_crosspost(&self, channel: Id, message: Id) -> bool {
		if (!self.demo
			&& (self.auth != AuthState::Authenticated
				|| !self.gateway_connected
				|| self.freshness != model::Freshness::Fresh))
			|| self.crosspost.pending.is_some()
		{
			return false;
		}
		let Some(target) = self
			.channel(channel)
			.filter(|c| c.guild.is_some() && c.is_announcement())
		else {
			return false;
		};
		let Some(msg) = self
			.timeline
			.get(message)
			.filter(|m| m.channel == target.id && !m.is_crossposted() && matches!(m.kind, 0 | 19))
		else {
			return false;
		};
		if self.demo {
			return true;
		}
		let is_own = self.user.as_ref().is_some_and(|me| me.id == msg.author.id);
		if is_own {
			self.permission(channel, p::SEND_MESSAGES) == Some(true)
		} else {
			self.permission(channel, p::MANAGE_MESSAGES) == Some(true)
		}
	}

	pub fn crosspost_message(&mut self, channel: Id, message: Id) -> Option<Command> {
		if !self.can_crosspost(channel, message) {
			return None;
		}
		self.crosspost.sequence = self.crosspost.sequence.wrapping_add(1);
		let request = self.crosspost.sequence;
		self.crosspost.pending = Some((channel, message, request));
		self.crosspost.status = None;
		Some(Command::Crosspost {
			channel,
			message,
			request,
		})
	}

	pub(crate) fn apply_crossposted(
		&mut self,
		channel: Id,
		message: Id,
		request: u64,
		result: Result<Box<Message>, Failure>,
	) -> Result<(), &'static str> {
		if self.crosspost.pending != Some((channel, message, request)) {
			return Ok(());
		}
		self.crosspost.pending = None;
		match result {
			Ok(updated) => {
				if updated.id != message || updated.channel != channel {
					self.crosspost.status = Some((message, "Unexpected crosspost response"));
					return Ok(());
				}
				let flags = updated.flags | model::CROSSPOSTED;
				let _ = self.timeline.patch(MessagePatch {
					poll: Patch::Absent,
					sticker_items: Patch::Absent,
					flags: Patch::Value(flags),
					components: Patch::Absent,
					application_id: Patch::Absent,
					extra_content: Default::default(),
					reactions: Patch::Absent,
					id: message,
					channel,
					content: Patch::Absent,
					mentions: Patch::Absent,
					edited: Patch::Absent,
					embeds: Patch::Absent,
					embeds_suppressed: Patch::Absent,
					attachments: Patch::Absent,
				});
				self.revision += 1;
				self.bump_timeline_revision();
				self.crosspost.status = Some((message, "Message published"));
				self.status = "Message published";
			}
			Err(failure) => {
				self.crosspost.status = Some((message, failure.label()));
				self.status = failure.label();
				if failure.ends_session() && failure != Failure::Capacity {
					self.fail(failure);
				}
			}
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use model::Channel;

	#[test]
	fn crosspost_requires_announcement_channel_and_marks_flag() {
		let mut msg = crate::tests::message(10);
		msg.id = Id(55);
		msg.channel = Id(10);
		msg.kind = 0;
		msg.flags = 0;
		let mut state = State {
			demo: true,
			selected: Some(Id(10)),
			user: Some(msg.author.clone()),
			channels: vec![Channel {
				icon: None,
				last_message: None,
				id: Id(10),
				guild: Some(Id(1)),
				parent_id: None,
				position: 0,
				name: "announcements".into(),
				topic: None,
				owner_id: None,
				kind: 5,
				recipients: vec![],
				member_list_id: None,
				message_count: None,
				user_limit: None,
				slowmode: 0,
				nsfw: false,
				tags: None,
			}],
			..State::default()
		};
		state.timeline.insert(msg.clone(), false, false).unwrap();
		assert!(state.can_crosspost(Id(10), Id(55)));
		let Some(Command::Crosspost {
			channel,
			message,
			request,
		}) = state.crosspost_message(Id(10), Id(55))
		else {
			panic!("expected crosspost command");
		};
		assert!(state.crosspost_pending(Id(55)));
		msg.flags |= model::CROSSPOSTED;
		state
			.apply_crossposted(channel, message, request, Ok(Box::new(msg)))
			.unwrap();
		assert!(!state.crosspost_pending(Id(55)));
		assert!(state.timeline.get(Id(55)).unwrap().is_crossposted());
		assert!(!state.can_crosspost(Id(10), Id(55)));
		state.channels[0].kind = 0;
		assert!(!state.can_crosspost(Id(10), Id(55)));
	}
}
