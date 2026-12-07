//! The message a thread hangs off, fetched once per selected thread and shown at its top.
use crate::{Command, State, auth::AuthState, auth::Failure};
use model::{Id, Message};

/// One bounded starter fetch at a time; the result belongs to exactly one thread.
#[derive(Default)]
pub struct Starter {
	/// Loaded starter message, keyed by the thread it introduces.
	pub loaded: Option<(Id, Message)>,
	pending: Option<(Id, u64)>,
	/// The last thread whose starter could not be loaded; never retried automatically.
	failed: Option<Id>,
	sequence: u64,
}

impl State {
	/// The parent channel and starter id of the selected thread, when it started from a message.
	fn thread_starter_target(&self) -> Option<(Id, Id)> {
		let thread = self.channel(self.selected?)?;
		if !matches!(thread.kind, 10..=12) {
			return None;
		}
		let parent = self.channel(thread.parent_id?)?;
		// Forum posts own their first message; only text/announcement threads have a starter.
		(parent.guild == thread.guild
			&& matches!(parent.kind, 0 | 5)
			&& self.can_read_history(parent.id))
		.then_some((parent.id, thread.id))
	}
	fn starter_online(&self) -> bool {
		self.demo || (self.auth == AuthState::Authenticated && self.gateway_connected)
	}
	/// Starter message of the selected thread, once loaded.
	pub fn thread_starter(&self) -> Option<&Message> {
		if !self.starter_online() {
			return None;
		}
		let (_, thread) = self.thread_starter_target()?;
		self.thread_starter
			.loaded
			.as_ref()
			.filter(|(id, _)| *id == thread)
			.map(|(_, message)| message)
	}
	/// Requests the selected thread's starter once; call each frame like other lazy reads.
	pub fn request_thread_starter(&mut self) -> Option<Command> {
		let (parent, thread) = self.thread_starter_target()?;
		if !self.starter_online()
			|| self.thread_starter.failed == Some(thread)
			|| self.thread_starter.pending.is_some()
			|| self
				.thread_starter
				.loaded
				.as_ref()
				.is_some_and(|(id, _)| *id == thread)
		{
			return None;
		}
		self.thread_starter.sequence = self.thread_starter.sequence.wrapping_add(1);
		let request = self.thread_starter.sequence;
		self.thread_starter.pending = Some((thread, request));
		Some(Command::ThreadStarter {
			thread,
			parent,
			request,
		})
	}
	pub(crate) fn apply_thread_starter(
		&mut self,
		thread: Id,
		request: u64,
		result: Result<Message, Failure>,
	) {
		if self.thread_starter.pending != Some((thread, request)) {
			return;
		}
		self.thread_starter.pending = None;
		match result {
			Ok(message)
				if self.starter_online()
					&& self.thread_starter_target() == Some((message.channel, thread))
					&& message.id == thread
					&& message.bytes() <= crate::MAX_EVENT_BYTES =>
			{
				self.thread_starter.loaded = Some((thread, message));
				self.revision = self.revision.wrapping_add(1);
			}
			Err(failure) if failure.ends_session() && failure != Failure::Capacity => {
				self.fail(failure);
			}
			Ok(_)
				if !self.starter_online()
					|| self.thread_starter_target().map(|(_, id)| id) != Some(thread) => {}
			_ => self.thread_starter.failed = Some(thread),
		}
	}
	/// Drops a loaded, pending, or failed starter when its starter message is deleted.
	pub(crate) fn forget_thread_starter(&mut self, channel: Id, ids: &[Id]) {
		if self
			.thread_starter
			.loaded
			.as_ref()
			.is_some_and(|(thread, message)| message.channel == channel && ids.contains(thread))
		{
			self.thread_starter.loaded = None;
		}
		if self.thread_starter.pending.is_some_and(|(thread, _)| {
			ids.contains(&thread)
				&& self
					.channel(thread)
					.is_some_and(|c| c.parent_id == Some(channel))
		}) {
			self.thread_starter.pending = None;
			self.thread_starter.sequence = self.thread_starter.sequence.wrapping_add(1);
		}
		if self.thread_starter.failed.is_some_and(|thread| {
			ids.contains(&thread)
				&& self
					.channel(thread)
					.is_some_and(|c| c.parent_id == Some(channel))
		}) {
			self.thread_starter.failed = None;
		}
	}
	/// Resets thread starter state if the tracked thread or its parent channel was removed.
	pub(crate) fn forget_thread_starter_channels(
		&mut self,
		removed: &std::collections::BTreeSet<Id>,
	) {
		let affected = self
			.thread_starter
			.loaded
			.as_ref()
			.is_some_and(|(thread, message)| {
				removed.contains(thread) || removed.contains(&message.channel)
			}) || self.thread_starter.pending.is_some_and(|(thread, _)| {
			removed.contains(&thread)
				|| self
					.channel(thread)
					.and_then(|c| c.parent_id)
					.is_some_and(|parent| removed.contains(&parent))
		}) || self.thread_starter.failed.is_some_and(|thread| {
			removed.contains(&thread)
				|| self
					.channel(thread)
					.and_then(|c| c.parent_id)
					.is_some_and(|parent| removed.contains(&parent))
		});
		if affected {
			self.reset_thread_starter();
		}
	}
	/// Forget everything about starters; navigation or session changes make them stale.
	pub(crate) fn reset_thread_starter(&mut self) {
		self.thread_starter = Starter {
			sequence: self.thread_starter.sequence.wrapping_add(1),
			..Starter::default()
		};
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Envelope, Event};
	use model::{Channel, Guild, permissions as p};

	fn starter_state() -> State {
		let user = crate::tests::message(1).author;
		let mut state = State {
			auth: AuthState::Authenticated,
			gateway_connected: true,
			selected: Some(Id(70)),
			user: Some(user.clone()),
			guilds: vec![Guild {
				banner: None,
				default_message_notifications: None,
				stickers: None,
				emojis: None,
				id: Id(2),
				name: "Synthetic".into(),
				icon: None,
			}],
			channels: vec![
				Channel {
					user_limit: None,
					slowmode: 0,
					nsfw: false,
					id: Id(10),
					guild: Some(Id(2)),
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
				},
				Channel {
					user_limit: None,
					slowmode: 0,
					nsfw: false,
					id: Id(70),
					guild: Some(Id(2)),
					parent_id: Some(Id(10)),
					kind: 11,
					position: 1,
					name: "thread".into(),
					recipients: vec![],
					last_message: None,
					icon: None,
					member_list_id: None,
					tags: None,
					message_count: None,
				},
			],
			..State::default()
		};
		state
			.permissions
			.replace(p::Snapshot {
				guilds: vec![p::Guild {
					id: Id(2),
					owner: Some(user.id),
					roles: None,
					member: None,
				}],
				channels: vec![p::Channel {
					id: Id(10),
					guild: Id(2),
					overwrites: Some(vec![]),
				}],
			})
			.unwrap();
		state
	}

	fn starter_message() -> Message {
		let mut msg = crate::tests::message(70);
		msg.channel = Id(10);
		msg
	}

	#[test]
	fn thread_starter_recovers_after_disconnect_and_clears_on_delete_or_expiry() {
		{
			let mut state = starter_state();
			assert!(matches!(
				state.request_thread_starter(),
				Some(Command::ThreadStarter {
					thread: Id(70),
					parent: Id(10),
					..
				})
			));
			assert!(state.request_thread_starter().is_none());
			state.apply(Envelope {
				generation: state.generation,
				event: Event::Disconnected,
			});
			state.apply(Envelope {
				generation: state.generation,
				event: Event::Resumed,
			});
			assert!(matches!(
				state.request_thread_starter(),
				Some(Command::ThreadStarter {
					thread: Id(70),
					parent: Id(10),
					..
				})
			));
		}
		{
			let mut state = starter_state();
			let Some(Command::ThreadStarter { request, .. }) = state.request_thread_starter()
			else {
				panic!("expected thread starter request");
			};
			state.apply(Envelope {
				generation: state.generation,
				event: Event::ThreadStarter {
					thread: Id(70),
					request,
					result: Ok(starter_message()),
				},
			});
			assert!(state.thread_starter().is_some());
			state.apply(Envelope {
				generation: state.generation,
				event: Event::Delete {
					channel: Id(10),
					id: Id(70),
				},
			});
			assert!(state.thread_starter().is_none());
		}
		{
			let mut state = starter_state();
			let Some(Command::ThreadStarter { request, .. }) = state.request_thread_starter()
			else {
				panic!("expected thread starter request");
			};
			state.apply(Envelope {
				generation: state.generation,
				event: Event::ThreadStarter {
					thread: Id(70),
					request,
					result: Ok(starter_message()),
				},
			});
			assert!(state.thread_starter().is_some());
			state.apply(Envelope {
				generation: state.generation,
				event: Event::Failure(Failure::Expired),
			});
			assert!(state.thread_starter().is_none());
		}
	}
}
