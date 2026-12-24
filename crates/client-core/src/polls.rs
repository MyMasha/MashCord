//! One bounded in-flight poll action, with authoritative readback and no replay.
use crate::{
	State,
	auth::{AuthState, Failure},
};
use model::{Freshness, Id, Message, Patch, polls::Create};

pub enum Action {
	Create(Box<Create>),
	Vote(Vec<u32>),
	End,
	Read,
	Voters { answer: u32, after: Option<Id> },
}
pub struct Request {
	pub channel: Id,
	pub message: Option<Id>,
	pub request: u64,
	pub nonce: String,
	pub action: Action,
}
pub enum Event {
	Result {
		channel: Id,
		message: Option<Id>,
		request: u64,
		result: Result<Box<Message>, Failure>,
	},
	Voters {
		channel: Id,
		message: Id,
		answer: u32,
		request: u64,
		result: Result<Vec<model::User>, Failure>,
	},
	Vote {
		channel: Id,
		message: Id,
		user: Id,
		answer: u32,
		add: bool,
	},
}
/// Session-only voter breakdown state for one poll answer.
pub struct PollVoters {
	pub channel: Id,
	pub message: Id,
	pub answer: u32,
	pub users: Vec<model::User>,
	pub loading: bool,
	pub exhausted: bool,
	pub error: Option<&'static str>,
	request: u64,
	bytes: usize,
}
#[derive(Default)]
pub struct Polls {
	pub pending: Option<(Id, Option<Id>, u64)>,
	pub voters: Option<PollVoters>,
	pub created: u64,
	pub error: Option<&'static str>,
	sequence: u64,
	revision: Option<u64>,
}
impl Polls {
	pub fn reset(&mut self) {
		self.pending = None;
		self.voters = None;
		self.error = None;
		self.sequence = self.sequence.wrapping_add(1);
	}
}
pub fn now_ms() -> i128 {
	std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.unwrap_or_default()
		.as_millis() as i128
}
impl State {
	pub fn can_create_poll(&self, channel: Id) -> bool {
		self.can_send(channel)
			&& self.permission(channel, model::permissions::SEND_POLLS) == Some(true)
	}
	pub fn can_vote_poll(&self, message: &Message) -> bool {
		self.auth == AuthState::Authenticated
			&& self.gateway_connected
			&& self.selected == Some(message.channel)
			&& self.freshness == Freshness::Fresh
			&& self.can_read_history(message.channel)
			&& !message.forwarded
			&& !message.ephemeral
			&& !self.timeline.is_deleted(message.id)
			&& message.poll.as_ref().is_some_and(|p| !p.ended(now_ms()))
	}
	pub fn close_poll_voters(&mut self) {
		self.polls.voters = None;
	}
	pub fn request_poll_voters(
		&mut self,
		message: Id,
		answer: u32,
		after: Option<Id>,
	) -> Option<crate::Command> {
		if (!self.demo
			&& (self.auth != AuthState::Authenticated
				|| !self.gateway_connected
				|| self.freshness != Freshness::Fresh))
			|| answer == 0
		{
			return None;
		}
		let channel = self.selected?;
		if !self.can_read_history(channel) {
			return None;
		}
		let source = self.timeline.get(message)?;
		let poll = source.poll.as_ref()?;
		if source.channel != channel || !poll.answers.iter().any(|a| a.id == answer) {
			return None;
		}
		if after.is_some()
			&& self.polls.voters.as_ref().is_some_and(|v| {
				v.channel == channel
					&& v.message == message
					&& v.answer == answer
					&& (v.loading || v.exhausted || v.users.len() >= model::polls::MAX_VOTERS)
			}) {
			return None;
		}
		self.polls.sequence = self.polls.sequence.wrapping_add(1);
		let request = self.polls.sequence;
		if let Some(existing) = self.polls.voters.as_mut().filter(|v| {
			after.is_some() && v.channel == channel && v.message == message && v.answer == answer
		}) {
			existing.loading = true;
			existing.error = None;
			existing.request = request;
		} else {
			self.polls.voters = Some(PollVoters {
				channel,
				message,
				answer,
				users: Vec::new(),
				loading: true,
				exhausted: false,
				error: None,
				request,
				bytes: 0,
			});
		}
		Some(crate::Command::Polls(Request {
			channel,
			message: Some(message),
			request,
			nonce: String::new(),
			action: Action::Voters { answer, after },
		}))
	}
	pub fn prepare_poll(&mut self, message: Option<Id>, action: Action) -> Option<crate::Command> {
		let channel = self.selected?;
		if self.polls.pending.is_some() {
			self.status = "Wait for the current poll action";
			return None;
		}
		let valid = match &action {
			Action::Create(create) => {
				message.is_none() && create.valid() && self.can_create_poll(channel)
			}
			_ => {
				let source = self.timeline.get(message?)?;
				let poll = source.poll.as_ref()?;
				if source.channel != channel
					|| source.forwarded
					|| source.ephemeral
					|| self.timeline.is_deleted(source.id)
				{
					return None;
				}
				match &action {
					Action::Vote(answers) => {
						self.can_vote_poll(source)
							&& answers.len() <= model::polls::MAX_ANSWERS
							&& (poll.multiselect || answers.len() <= 1)
							&& answers.iter().enumerate().all(|(i, id)| {
								poll.answers.iter().any(|a| a.id == *id)
									&& !answers[..i].contains(id)
							})
					}
					Action::End => {
						self.can_vote_poll(source)
							&& self.user.as_ref().is_some_and(|u| u.id == source.author.id)
					}
					Action::Read | Action::Voters { .. } => {
						self.auth == AuthState::Authenticated
							&& self.gateway_connected
							&& self.can_read_history(channel)
					}
					Action::Create(_) => false,
				}
			}
		};
		if !valid {
			self.status = "Poll action is unavailable with the current permissions or poll state";
			return None;
		}
		self.polls.sequence = self.polls.sequence.wrapping_add(1);
		let request = self.polls.sequence;
		self.polls.pending = Some((channel, message, request));
		self.polls.revision = message.and_then(|id| self.timeline.get(id).map(|m| m.revision));
		self.polls.error = None;
		self.send_sequence = self.send_sequence.wrapping_add(1);
		let nonce = crate::fingerprint::nonce(now_ms() as u128, self.send_sequence);
		Some(crate::Command::Polls(Request {
			channel,
			message,
			request,
			nonce,
			action,
		}))
	}
	pub(crate) fn apply_poll(&mut self, event: Event) -> Result<(), &'static str> {
		match event {
			Event::Result {
				channel,
				message,
				request,
				result,
			} => {
				if self.polls.pending != Some((channel, message, request)) {
					return Ok(());
				}
				self.polls.pending = None;
				match result {
					Ok(updated)
						if updated.channel == channel
							&& message.is_none_or(|id| id == updated.id)
							&& updated.poll.is_some()
							&& session_cache::Timeline::valid_message(&updated) =>
					{
						let updated = *updated;
						self.resident.mark_dirty(channel);
						if message.is_none() {
							self.polls.created = self.polls.created.wrapping_add(1);
							self.apply(crate::Envelope {
								generation: self.generation,
								event: crate::Event::Message(updated),
							});
						} else if self.selected == Some(channel)
							&& self.can_read_history(channel)
							&& self.timeline.get(updated.id).is_some_and(|m| {
								Some(m.revision) == self.polls.revision
									|| updated.poll.as_ref().is_some_and(|p| p.finalized)
							}) {
							// Later Gateway mutations win unless this is the finalized tally.
							let mut patch = crate::message_actions::content_patch(
								channel,
								updated.id,
								String::new(),
							);
							patch.content = Patch::Absent;
							patch.poll = Patch::Value(updated.poll);
							patch.extra_content.poll = Patch::Value(true);
							self.timeline.patch(patch)?;
							self.revision += 1;
							self.bump_timeline_revision();
						}
					}
					result => {
						let failure = result.err().unwrap_or(Failure::Protocol);
						if failure.ends_session() {
							self.fail(failure);
							return Ok(());
						}
						self.polls.error = Some(
							if matches!(failure, Failure::Network | Failure::Ambiguous) {
								"Poll action could not be confirmed. Refresh before trying again."
							} else {
								"Poll action failed. Check permissions and refresh the conversation."
							},
						);
						self.status = self.polls.error.unwrap();
					}
				}
			}
			Event::Voters {
				channel,
				message,
				answer,
				request,
				result,
			} => {
				let Some(view) = self.polls.voters.as_mut() else {
					return Ok(());
				};
				if view.channel != channel
					|| view.message != message
					|| view.answer != answer
					|| view.request != request
				{
					return Ok(());
				}
				view.loading = false;
				match result {
					Ok(users) => {
						if users.len() > model::polls::MAX_VOTERS_PAGE
							|| users.iter().any(|u| u.id.0 == 0)
						{
							view.error = Some("Poll voters response was invalid");
							return Ok(());
						}
						let full_page = users.len() == model::polls::MAX_VOTERS_PAGE;
						for user in users {
							if view.users.len() >= model::polls::MAX_VOTERS {
								break;
							}
							if !view.users.iter().any(|known| known.id == user.id) {
								let bytes = size_of::<model::User>() + user.heap_bytes();
								if view.bytes.saturating_add(bytes) > 256 * 1024 {
									view.exhausted = true;
									break;
								}
								view.bytes += bytes;
								view.users.push(user);
							}
						}
						view.exhausted |=
							!full_page || view.users.len() >= model::polls::MAX_VOTERS;
						view.error = None;
					}
					Err(failure) => {
						view.error = Some(failure.label());
						if failure.ends_session() && failure != Failure::Capacity {
							self.fail(failure);
						}
					}
				}
			}
			Event::Vote {
				channel,
				message,
				user,
				answer,
				add,
			} => {
				self.resident.mark_dirty(channel);
				if self.selected != Some(channel) || !self.can_read_history(channel) {
					return Ok(());
				}
				let Some(source) = self.timeline.get(message).filter(|m| !m.forwarded) else {
					return Ok(());
				};
				let Some(mut poll) = source
					.poll
					.clone()
					.filter(|p| p.results_known && !p.finalized)
				else {
					return Ok(());
				};
				let Some(option) = poll.answers.iter_mut().find(|a| a.id == answer) else {
					return Ok(());
				};
				let own = self.user.as_ref().is_some_and(|u| u.id == user);
				if own && option.me == add {
					return Ok(());
				}
				option.votes = if add {
					option.votes.saturating_add(1)
				} else {
					option.votes.saturating_sub(1)
				};
				if own {
					option.me = add;
				}
				let mut patch =
					crate::message_actions::content_patch(channel, message, String::new());
				patch.content = Patch::Absent;
				patch.poll = Patch::Value(Some(poll));
				self.timeline.patch(patch)?;
				self.revision += 1;
				self.bump_timeline_revision();
			}
		}
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn session_ending_poll_failure_preserves_session_status() {
		let mut state = State {
			auth: AuthState::Authenticated,
			gateway_connected: true,
			selected: Some(Id(1)),
			polls: Polls {
				pending: Some((Id(1), Some(Id(10)), 1)),
				..Default::default()
			},
			..State::default()
		};
		state
			.apply_poll(Event::Result {
				channel: Id(1),
				message: Some(Id(10)),
				request: 1,
				result: Err(Failure::Expired),
			})
			.unwrap();
		assert_eq!(state.auth, AuthState::Expired);
		assert_eq!(state.status, Failure::Expired.label());
		assert!(state.polls.error.is_none());
	}
}
