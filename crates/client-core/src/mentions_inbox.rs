//! Bounded server-backed Inbox Mentions (`GET /users/@me/mentions`, `DELETE /users/@me/mentions/{id}`).
use crate::{
	State,
	auth::{AuthState, Failure},
};
use model::{Id, Message};

pub const MAX_MENTIONS_PAGE: usize = 25;
pub const MAX_MENTIONS: usize = 200;
pub const MAX_MENTIONS_BYTES: usize = 2 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
	pub guild_id: Option<Id>,
	pub roles: bool,
	pub everyone: bool,
	pub before: Option<Id>,
	pub limit: u8,
}

impl Default for Query {
	fn default() -> Self {
		Self {
			guild_id: None,
			roles: true,
			everyone: true,
			before: None,
			limit: MAX_MENTIONS_PAGE as u8,
		}
	}
}

impl Query {
	pub fn valid(&self) -> bool {
		self.guild_id.is_none_or(|id| id.0 != 0)
			&& self.before.is_none_or(|id| id.0 != 0)
			&& (1..=MAX_MENTIONS_PAGE as u8).contains(&self.limit)
	}
}

pub enum Command {
	Load { query: Query, request: u64 },
	Dismiss { message: Id, request: u64 },
}

pub enum Event {
	Loaded {
		request: u64,
		query: Query,
		result: Result<Vec<Message>, Failure>,
	},
	Dismissed {
		message: Id,
		request: u64,
		result: Result<(), Failure>,
	},
}

impl Event {
	pub fn bytes(&self) -> usize {
		match self {
			Self::Loaded { result, .. } => result.as_ref().map_or(0, |items| {
				items.capacity().saturating_sub(items.len()) * size_of::<Message>()
					+ items.iter().map(Message::bytes).sum::<usize>()
			}),
			Self::Dismissed { .. } => 0,
		}
	}
}

#[derive(Default)]
pub struct MentionsInbox {
	pub messages: Vec<Message>,
	pub loading: bool,
	pub more: bool,
	pub fetched: bool,
	pub error: Option<&'static str>,
	pub query: Query,
	pending_load: Option<u64>,
	pending_dismiss: Option<(Id, u64)>,
	sequence: u64,
	bytes: usize,
}

impl MentionsInbox {
	pub(crate) fn reset(&mut self) {
		self.messages.clear();
		self.loading = false;
		self.more = false;
		self.fetched = false;
		self.error = None;
		self.pending_load = None;
		self.pending_dismiss = None;
		self.bytes = 0;
		self.sequence = self.sequence.wrapping_add(1);
	}

	pub(crate) fn cancel(&mut self) {
		self.loading = false;
		self.pending_load = None;
		self.pending_dismiss = None;
	}

	pub fn dismissing(&self, message: Id) -> bool {
		self.pending_dismiss.is_some_and(|(id, _)| id == message)
	}

	pub fn bytes(&self) -> usize {
		self.bytes
	}
}

impl State {
	pub fn mentions(&self) -> &[Message] {
		&self.mentions_inbox.messages
	}

	pub fn mentions_state(&self) -> &MentionsInbox {
		&self.mentions_inbox
	}

	pub fn request_mentions(&mut self, query: Query) -> Option<crate::Command> {
		if !query.valid()
			|| (!self.demo && (self.auth != AuthState::Authenticated || !self.gateway_connected))
		{
			return None;
		}
		self.mentions_inbox.sequence = self.mentions_inbox.sequence.wrapping_add(1);
		let request = self.mentions_inbox.sequence;
		self.mentions_inbox.pending_load = Some(request);
		self.mentions_inbox.loading = true;
		self.mentions_inbox.error = None;
		if query.before.is_none() {
			self.mentions_inbox.query = query.clone();
		}
		Some(crate::Command::Mentions(Command::Load { query, request }))
	}

	pub fn request_more_mentions(&mut self) -> Option<crate::Command> {
		if self.mentions_inbox.loading || !self.mentions_inbox.more {
			return None;
		}
		let before = self.mentions_inbox.messages.last().map(|m| m.id)?;
		let mut query = self.mentions_inbox.query.clone();
		query.before = Some(before);
		self.request_mentions(query)
	}

	pub fn dismiss_mention(&mut self, message: Id) -> Option<crate::Command> {
		if message.0 == 0
			|| self.mentions_inbox.pending_dismiss.is_some()
			|| (!self.demo && (self.auth != AuthState::Authenticated || !self.gateway_connected))
		{
			return None;
		}
		self.mentions_inbox.sequence = self.mentions_inbox.sequence.wrapping_add(1);
		let request = self.mentions_inbox.sequence;
		self.mentions_inbox.pending_dismiss = Some((message, request));
		self.mentions_inbox.error = None;
		Some(crate::Command::Mentions(Command::Dismiss {
			message,
			request,
		}))
	}

	pub(crate) fn apply_mentions_event(&mut self, event: Event) -> Result<(), &'static str> {
		match event {
			Event::Loaded {
				request,
				query,
				result,
			} => {
				if self.mentions_inbox.pending_load != Some(request) {
					return Ok(());
				}
				self.mentions_inbox.pending_load = None;
				self.mentions_inbox.loading = false;
				match result {
					Ok(items) => {
						if items.len() > MAX_MENTIONS_PAGE
							|| items.iter().any(|m| m.id.0 == 0 || m.channel.0 == 0)
						{
							self.mentions_inbox.error =
								Some("The service returned invalid mentions");
							return Ok(());
						}
						let full_page = items.len() >= usize::from(query.limit);
						let mut added = 0usize;
						if query.before.is_none() {
							self.mentions_inbox.messages.clear();
							self.mentions_inbox.bytes = 0;
						}
						for message in items {
							if self.mentions_inbox.messages.len() >= MAX_MENTIONS {
								self.mentions_inbox.more = false;
								break;
							}
							if self
								.mentions_inbox
								.messages
								.iter()
								.any(|known| known.id == message.id)
							{
								continue;
							}
							let size = message.bytes();
							if self.mentions_inbox.bytes.saturating_add(size) > MAX_MENTIONS_BYTES {
								self.mentions_inbox.more = false;
								break;
							}
							self.mentions_inbox.bytes =
								self.mentions_inbox.bytes.saturating_add(size);
							self.mentions_inbox.messages.push(message);
							added += 1;
						}
						self.mentions_inbox
							.messages
							.sort_by_key(|m| std::cmp::Reverse(m.id));
						self.mentions_inbox.fetched = true;
						self.mentions_inbox.more =
							full_page
								&& added > 0 && self.mentions_inbox.messages.len() < MAX_MENTIONS;
					}
					Err(failure) => {
						self.mentions_inbox.error = Some(failure.label());
						if failure.ends_session() && failure != Failure::Capacity {
							self.fail(failure);
						}
					}
				}
			}
			Event::Dismissed {
				message,
				request,
				result,
			} => {
				if self.mentions_inbox.pending_dismiss != Some((message, request)) {
					return Ok(());
				}
				self.mentions_inbox.pending_dismiss = None;
				match result {
					Ok(()) => {
						if let Some(pos) = self
							.mentions_inbox
							.messages
							.iter()
							.position(|m| m.id == message)
						{
							let removed = self.mentions_inbox.messages.remove(pos);
							self.mentions_inbox.bytes =
								self.mentions_inbox.bytes.saturating_sub(removed.bytes());
						}
					}
					Err(failure) => {
						self.mentions_inbox.error = Some(failure.label());
						if failure.ends_session() && failure != Failure::Capacity {
							self.fail(failure);
						}
					}
				}
			}
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn mentions_inbox_loads_paginates_dedups_and_dismisses() {
		let mut state = State {
			demo: true,
			..State::default()
		};
		let Some(crate::Command::Mentions(Command::Load { request, query })) = state
			.request_mentions(Query {
				limit: 2,
				..Query::default()
			})
		else {
			panic!()
		};
		let mut m1 = crate::tests::message(10);
		m1.id = Id(20);
		let mut m2 = crate::tests::message(10);
		m2.id = Id(15);
		state
			.apply_mentions_event(Event::Loaded {
				request,
				query,
				result: Ok(vec![m2.clone(), m1.clone()]),
			})
			.unwrap();
		assert_eq!(state.mentions().len(), 2);
		assert_eq!(state.mentions()[0].id, Id(20));
		assert!(state.mentions_state().more);

		let Some(crate::Command::Mentions(Command::Load {
			request: r2,
			query: q2,
		})) = state.request_more_mentions()
		else {
			panic!()
		};
		assert_eq!(q2.before, Some(Id(15)));
		let mut m3 = crate::tests::message(10);
		m3.id = Id(12);
		state
			.apply_mentions_event(Event::Loaded {
				request: r2,
				query: q2,
				result: Ok(vec![m2.clone(), m3]),
			})
			.unwrap();
		assert_eq!(state.mentions().len(), 3);
		assert!(state.mentions_state().more);

		let Some(crate::Command::Mentions(Command::Load {
			request: r2b,
			query: q2b,
		})) = state.request_more_mentions()
		else {
			panic!()
		};
		state
			.apply_mentions_event(Event::Loaded {
				request: r2b,
				query: q2b,
				result: Ok(vec![m2]),
			})
			.unwrap();
		assert_eq!(state.mentions().len(), 3);
		assert!(!state.mentions_state().more);

		let Some(crate::Command::Mentions(Command::Dismiss {
			message,
			request: r3,
		})) = state.dismiss_mention(Id(15))
		else {
			panic!()
		};
		assert_eq!(message, Id(15));
		state
			.apply_mentions_event(Event::Dismissed {
				message,
				request: r3,
				result: Ok(()),
			})
			.unwrap();
		assert_eq!(
			state.mentions().iter().map(|m| m.id).collect::<Vec<_>>(),
			vec![Id(20), Id(12)]
		);
	}
}
