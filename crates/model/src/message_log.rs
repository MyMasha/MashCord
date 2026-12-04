//! Bounded message logger entries shared between client-core, local-store and UI.
use crate::Id;
use serde::{Deserialize, Serialize};
use std::mem::size_of;

/// Maximum number of logged message events retained in memory or SQLite per account.
pub const MAX_LOG_ENTRIES: usize = 500;
/// Maximum cumulative byte footprint for logged message entries (1 MiB).
pub const MAX_LOG_BYTES: usize = 1024 * 1024;
/// Maximum number of individual edit revisions tracked in the session ring buffer.
pub const MAX_LOGGED_EDITS: usize = 256;
/// Maximum number of prior revisions kept per edited message.
pub const MAX_REVISIONS_PER_MESSAGE: usize = 8;
/// Maximum cumulative byte footprint for session edit history (512 KiB).
pub const MAX_EDIT_HISTORY_BYTES: usize = 512 * 1024;
/// Maximum UTF-8 byte length stored for a single message text field inside a log record.
pub const MAX_LOG_CONTENT_BYTES: usize = 4096;
/// Maximum UTF-8 byte length stored for an author display name inside a log record.
pub const MAX_LOG_AUTHOR_BYTES: usize = 128;
/// Overhead constant accounted per SQLite row / struct entry when enforcing byte caps.
pub const LOG_ENTRY_OVERHEAD_BYTES: usize = size_of::<LoggedMessageEntry>();

/// Truncates `text` to at most `max_bytes` UTF-8 bytes without splitting a character.
#[must_use]
pub fn truncate_utf8(text: &str, max_bytes: usize) -> String {
	if text.len() <= max_bytes {
		return text.to_owned();
	}
	let mut end = max_bytes;
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	text[..end].to_owned()
}

/// Kind of event recorded by the native MessageLogger.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum LoggedMessageKind {
	Deleted,
	Edited { before: String, after: String },
	GhostPing,
}

impl LoggedMessageKind {
	pub fn heap_bytes(&self) -> usize {
		match self {
			Self::Deleted | Self::GhostPing => 0,
			Self::Edited { before, after } => before.len() + after.len(),
		}
	}
}

/// One bounded message-logger event record (in-memory and optional account-scoped SQLite).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoggedMessageEntry {
	pub message_id: Id,
	pub channel_id: Id,
	pub guild_id: Option<Id>,
	pub author_id: Id,
	pub author_name: String,
	/// Unix timestamp in milliseconds when the event was recorded.
	pub timestamp: i64,
	pub kind: LoggedMessageKind,
	/// Primary message body (deleted content, ghost-ping content, or updated content for edits).
	pub content: String,
	/// Whether the deleted message or removed mention pinged the current account.
	pub ghost_ping: bool,
}

impl LoggedMessageEntry {
	/// Returns a copy with all string fields safely truncated to their per-field UTF-8 limits.
	#[must_use]
	pub fn clamped(&self) -> Self {
		let kind = match &self.kind {
			LoggedMessageKind::Deleted => LoggedMessageKind::Deleted,
			LoggedMessageKind::GhostPing => LoggedMessageKind::GhostPing,
			LoggedMessageKind::Edited { before, after } => LoggedMessageKind::Edited {
				before: truncate_utf8(before, MAX_LOG_CONTENT_BYTES),
				after: truncate_utf8(after, MAX_LOG_CONTENT_BYTES),
			},
		};
		let ghost_ping = self.ghost_ping || matches!(kind, LoggedMessageKind::GhostPing);
		Self {
			message_id: self.message_id,
			channel_id: self.channel_id,
			guild_id: self.guild_id.filter(|id| id.0 != 0),
			author_id: self.author_id,
			author_name: truncate_utf8(&self.author_name, MAX_LOG_AUTHOR_BYTES),
			timestamp: self.timestamp,
			kind,
			content: truncate_utf8(&self.content, MAX_LOG_CONTENT_BYTES),
			ghost_ping,
		}
	}

	/// Whether this entry is structurally valid for retention and SQLite persistence.
	pub fn is_valid(&self) -> bool {
		self.message_id.0 != 0
			&& self.channel_id.0 != 0
			&& self.author_id.0 != 0
			&& self.guild_id.is_none_or(|id| id.0 != 0)
			&& self.author_name.len() <= MAX_LOG_AUTHOR_BYTES
			&& self.content.len() <= MAX_LOG_CONTENT_BYTES
			&& match &self.kind {
				LoggedMessageKind::Deleted | LoggedMessageKind::GhostPing => true,
				LoggedMessageKind::Edited { before, after } => {
					before.len() <= MAX_LOG_CONTENT_BYTES && after.len() <= MAX_LOG_CONTENT_BYTES
				}
			}
	}

	/// Whether this entry represents or includes a ghost ping against the current user.
	pub fn is_ghost_ping(&self) -> bool {
		self.ghost_ping || matches!(self.kind, LoggedMessageKind::GhostPing)
	}

	/// Conservative byte charge used to enforce the 1 MiB log cap.
	pub fn bytes(&self) -> usize {
		LOG_ENTRY_OVERHEAD_BYTES
			+ self.author_name.len()
			+ self.content.len()
			+ self.kind.heap_bytes()
	}
}
