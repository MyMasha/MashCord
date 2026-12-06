//! Extension host data collectors: bounded snapshots, live message event admission,
//! and scalar invalidation hints over already-loaded client state. No IO.
pub mod data_events;
pub mod events;
mod snapshots;

pub use snapshots::{forum_snapshot, member_details_snapshot, message_content_snapshot};

pub(super) use crate::extension_app::{name, push, text};
use client_core::{State, auth::AuthState};
use model::{Channel, Freshness, Id, Message};

/// Strip all control characters after bounded UTF-8 truncation (for single-line fields).
pub(super) fn single_line(value: &str, limit: usize) -> String {
	text(value, limit)
		.chars()
		.filter(|c| !c.is_control())
		.collect()
}

/// Only non-ephemeral, non-flag-64 messages may cross into extension snapshots or events.
pub(super) fn is_public_message(message: &Message) -> bool {
	!message.ephemeral && message.flags & 64 == 0
}

/// Non-ephemeral, attributed, non-deleted message loaded in the current timeline.
pub(super) fn is_ordinary_loaded_message(state: &State, message: &Message) -> bool {
	is_public_message(message) && message.author.id.0 != 0 && !state.timeline.is_deleted(message.id)
}

/// Parent container id for a forum/text channel or one of its threads (kinds 10..=12).
pub(super) fn thread_parent_id(channel: &Channel) -> Option<Id> {
	match channel.kind {
		0 | 5 | 15 | 16 => Some(channel.id),
		10..=12 => channel.parent_id,
		_ => None,
	}
}

/// Selected channel when the session is connected, fresh, and readable by the current user.
pub(super) fn fresh_readable_channel(state: &State, require_user: bool) -> Option<Id> {
	let session_ok = if require_user {
		crate::extension_app::available(state)
	} else {
		state.demo || state.auth == AuthState::Authenticated
	};
	if !session_ok || !state.gateway_connected || state.freshness != Freshness::Fresh {
		return None;
	}
	let channel = state.selected?;
	(state.can_view(channel) && state.can_read_history(channel)).then_some(channel)
}

/// Bounded push accounting for both nested heap storage and serialized wire bytes.
pub(super) fn push_with_storage<T: serde::Serialize>(
	items: &mut Vec<T>,
	item: T,
	budget: &mut usize,
	extra_storage: usize,
	max: usize,
) -> bool {
	if extra_storage > *budget {
		return false;
	}
	let mut remaining = *budget - extra_storage;
	if !push(items, item, &mut remaining, max) {
		return false;
	}
	*budget = remaining;
	true
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn shared_redaction_and_budget_helpers_enforce_bounds() {
		assert_eq!(single_line("hi\nthere\t\x07!", 8), "hithere");
		let mut items = Vec::new();
		let mut budget = 32usize;
		assert!(!push_with_storage(&mut items, "a", &mut budget, 33, 4));
		assert_eq!(budget, 32);
		assert!(items.is_empty());
		assert!(push_with_storage(&mut items, "a", &mut budget, 8, 1));
		assert_eq!(items.len(), 1);
		assert!(budget < 24);
		assert!(!push_with_storage(&mut items, "b", &mut budget, 0, 1));
	}
}
