//! Bounded local message bookmarks ("Save for Later") shared between local-store, UI, and desktop.
use crate::Id;
use serde::{Deserialize, Serialize};
use std::mem::size_of;

/// Maximum number of saved message bookmarks retained per account.
pub const MAX_BOOKMARKS: usize = 200;
/// Maximum UTF-8 byte length for a bookmarked message excerpt.
pub const MAX_EXCERPT_BYTES: usize = 512;
/// Maximum UTF-8 byte length for a user's optional reminder note on a bookmark.
pub const MAX_NOTE_BYTES: usize = 256;
/// Maximum UTF-8 byte length for the cached author display name on a bookmark.
pub const MAX_AUTHOR_NAME_BYTES: usize = 128;
/// Maximum UTF-8 byte length for the cached channel/DM name on a bookmark.
pub const MAX_CHANNEL_NAME_BYTES: usize = 128;
/// Maximum cumulative byte footprint for all bookmarks retained for one account (256 KiB).
pub const MAX_BOOKMARKS_TOTAL_BYTES: usize = 256 * 1024;
/// Fixed per-bookmark struct overhead accounted when enforcing [`MAX_BOOKMARKS_TOTAL_BYTES`].
pub const BOOKMARK_OVERHEAD_BYTES: usize = size_of::<MessageBookmark>();

/// Truncates `text` in-place to at most `max_bytes` UTF-8 bytes without splitting a character,
/// and strips embedded NUL bytes.
pub fn sanitize_utf8_in_place(text: &mut String, max_bytes: usize) {
	if text.contains('\0') {
		text.retain(|ch| ch != '\0');
	}
	if text.len() > max_bytes {
		let mut end = max_bytes;
		while end > 0 && !text.is_char_boundary(end) {
			end -= 1;
		}
		text.truncate(end);
	}
}

/// One locally saved message bookmark ("Save for Later").
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageBookmark {
	pub message_id: Id,
	pub channel_id: Id,
	pub guild_id: Option<Id>,
	pub author_name: String,
	pub channel_name: String,
	pub excerpt: String,
	pub saved_at_unix_ms: u64,
	pub reminder_note: String,
}

impl MessageBookmark {
	/// Clamps all string fields to their per-field UTF-8 byte limits, strips NUL bytes,
	/// and normalizes an invalid zero `guild_id` to `None`.
	pub fn sanitize(&mut self) {
		self.guild_id = self.guild_id.filter(|id| id.0 != 0);
		sanitize_utf8_in_place(&mut self.author_name, MAX_AUTHOR_NAME_BYTES);
		sanitize_utf8_in_place(&mut self.channel_name, MAX_CHANNEL_NAME_BYTES);
		sanitize_utf8_in_place(&mut self.excerpt, MAX_EXCERPT_BYTES);
		sanitize_utf8_in_place(&mut self.reminder_note, MAX_NOTE_BYTES);
	}

	/// Returns a sanitized copy of this bookmark.
	#[must_use]
	pub fn sanitized(&self) -> Self {
		let mut copy = self.clone();
		copy.sanitize();
		copy
	}

	/// Whether this bookmark satisfies all structural and byte-bound invariants.
	pub fn is_valid(&self) -> bool {
		self.message_id.0 != 0
			&& self.channel_id.0 != 0
			&& self.guild_id.is_none_or(|id| id.0 != 0)
			&& self.author_name.len() <= MAX_AUTHOR_NAME_BYTES
			&& self.channel_name.len() <= MAX_CHANNEL_NAME_BYTES
			&& self.excerpt.len() <= MAX_EXCERPT_BYTES
			&& self.reminder_note.len() <= MAX_NOTE_BYTES
			&& !self.author_name.contains('\0')
			&& !self.channel_name.contains('\0')
			&& !self.excerpt.contains('\0')
			&& !self.reminder_note.contains('\0')
	}

	/// Conservative byte footprint accounted against [`MAX_BOOKMARKS_TOTAL_BYTES`].
	pub fn bytes(&self) -> usize {
		BOOKMARK_OVERHEAD_BYTES
			+ self.author_name.len()
			+ self.channel_name.len()
			+ self.excerpt.len()
			+ self.reminder_note.len()
	}
}

/// Orders `bookmarks` newest-first and trims oldest entries so both [`MAX_BOOKMARKS`]
/// and [`MAX_BOOKMARKS_TOTAL_BYTES`] hold.
pub fn enforce_bookmark_bounds(bookmarks: &mut Vec<MessageBookmark>) {
	for bookmark in bookmarks.iter_mut() {
		bookmark.sanitize();
	}
	bookmarks.retain(MessageBookmark::is_valid);
	bookmarks.sort_by(|a, b| {
		b.saved_at_unix_ms
			.cmp(&a.saved_at_unix_ms)
			.then_with(|| b.message_id.cmp(&a.message_id))
	});
	// Deduplicate by message_id, keeping the newest entry.
	let mut seen = std::collections::BTreeSet::new();
	bookmarks.retain(|b| seen.insert(b.message_id));

	if bookmarks.len() > MAX_BOOKMARKS {
		bookmarks.truncate(MAX_BOOKMARKS);
	}
	let mut total_bytes: usize = 0;
	let mut keep = 0;
	for bookmark in bookmarks.iter() {
		let next = total_bytes.saturating_add(bookmark.bytes());
		if next > MAX_BOOKMARKS_TOTAL_BYTES {
			break;
		}
		total_bytes = next;
		keep += 1;
	}
	bookmarks.truncate(keep);
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn sanitize_truncates_utf8_boundaries_and_strips_nul_and_zero_guild() {
		// 4-byte emoji repeated so raw byte slicing at 512/256/128 would split mid-character.
		let multibyte = format!("a{}", "🦀".repeat(200));
		let mut bookmark = MessageBookmark {
			message_id: Id(42),
			channel_id: Id(99),
			guild_id: Some(Id(0)),
			author_name: format!("Al\0ice{multibyte}"),
			channel_name: format!("gen\0eral{multibyte}"),
			excerpt: format!("hi\0{multibyte}"),
			saved_at_unix_ms: 1_700_000_000_000,
			reminder_note: format!("note\0{multibyte}"),
		};

		assert!(!bookmark.is_valid());
		bookmark.sanitize();
		assert!(bookmark.is_valid());
		assert_eq!(bookmark.guild_id, None);
		assert!(bookmark.author_name.len() <= MAX_AUTHOR_NAME_BYTES);
		assert!(bookmark.channel_name.len() <= MAX_CHANNEL_NAME_BYTES);
		assert!(bookmark.excerpt.len() <= MAX_EXCERPT_BYTES);
		assert!(bookmark.reminder_note.len() <= MAX_NOTE_BYTES);
		assert!(!bookmark.author_name.contains('\0'));
		assert!(!bookmark.channel_name.contains('\0'));
		assert!(!bookmark.excerpt.contains('\0'));
		assert!(!bookmark.reminder_note.contains('\0'));
		// Confirm exact UTF-8 floor boundary: `hi` (2) + `a` (1) = 3 bytes + 127 crabs (508) = 511 <= 512.
		assert_eq!(bookmark.excerpt.len(), 511);
	}

	#[test]
	fn is_valid_rejects_zero_ids_and_enforce_bounds_caps_count_and_bytes() {
		let invalid = MessageBookmark {
			message_id: Id(0),
			channel_id: Id(10),
			guild_id: None,
			author_name: "Alice".into(),
			channel_name: "general".into(),
			excerpt: "hello".into(),
			saved_at_unix_ms: 1,
			reminder_note: String::new(),
		};
		assert!(!invalid.is_valid());

		let mut list: Vec<MessageBookmark> = (1..=(MAX_BOOKMARKS as u64 + 15))
			.map(|i| MessageBookmark {
				message_id: Id(i),
				channel_id: Id(10),
				guild_id: Some(Id(5)),
				author_name: "Alice".into(),
				channel_name: "general".into(),
				excerpt: format!("msg-{i}"),
				saved_at_unix_ms: i * 1000,
				reminder_note: String::new(),
			})
			.collect();
		list.push(invalid);
		enforce_bookmark_bounds(&mut list);
		assert_eq!(list.len(), MAX_BOOKMARKS);
		assert_eq!(list[0].message_id, Id(MAX_BOOKMARKS as u64 + 15));
		assert_eq!(list.last().unwrap().message_id, Id(16));
		let total: usize = list.iter().map(MessageBookmark::bytes).sum();
		assert!(total <= MAX_BOOKMARKS_TOTAL_BYTES);
	}
}
