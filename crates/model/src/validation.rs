//! Shared internal validation, UTF-8 truncation, memory accounting, and bounded serde helpers.
use serde::{Deserialize, Deserializer};
use std::{fmt, marker::PhantomData};

/// Truncates `text` to the largest valid UTF-8 prefix of at most `max_bytes` bytes.
pub(crate) fn truncate_utf8_str(text: &str, max_bytes: usize) -> &str {
	if text.len() <= max_bytes {
		text
	} else {
		&text[..text.floor_char_boundary(max_bytes)]
	}
}

/// Truncates `text` in-place to at most `max_bytes` UTF-8 bytes without splitting a scalar value.
pub(crate) fn truncate_utf8_in_place(text: &mut String, max_bytes: usize) {
	if text.len() > max_bytes {
		let end = text.floor_char_boundary(max_bytes);
		text.truncate(end);
	}
}

/// Validates bounded UTF-8 text by scalar count and control-character policy.
pub(crate) fn valid_text_chars(value: &str, max_chars: usize, multiline: bool) -> bool {
	value.len() <= max_chars.saturating_mul(4)
		&& value.chars().count() <= max_chars
		&& value
			.chars()
			.all(|c| !c.is_control() || (multiline && matches!(c, '\n' | '\r' | '\t')))
}

/// Validates bounded UTF-8 text by byte length with no control characters.
pub(crate) fn valid_text_bytes(value: &str, max_bytes: usize) -> bool {
	value.len() <= max_bytes && !value.chars().any(char::is_control)
}

/// Validates a 24-bit `0xRRGGBB` color value.
pub(crate) const fn valid_rgb_color(color: u32) -> bool {
	color <= 0xff_ffff
}

/// Validates a bounded ASCII slug consisting of alphanumerics, `_`, and `-`.
pub(crate) fn valid_ascii_slug(value: &str, min_bytes: usize, max_bytes: usize) -> bool {
	(min_bytes..=max_bytes).contains(&value.len())
		&& value
			.bytes()
			.all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

/// Validates a bounded `data:...;base64,...` URI with an RFC 4648 base64 payload.
pub(crate) fn valid_base64_data_uri(uri: &str, prefix: &str, max_bytes: usize) -> bool {
	uri.len() <= max_bytes
		&& uri.strip_prefix(prefix).is_some_and(|data| {
			if data.len() < 4 || !data.len().is_multiple_of(4) {
				return false;
			}
			let body = data
				.strip_suffix("==")
				.or_else(|| data.strip_suffix('='))
				.unwrap_or(data);
			!body.is_empty()
				&& body
					.bytes()
					.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
		})
}

/// Returns whether `path` contains a literal or percent-encoded dot/backslash traversal sequence
/// (`..`, `%2e%2e`, `.%2e`, `%2e.`, or `%5c`, case-insensitively).
pub(crate) fn has_encoded_traversal(path: &str) -> bool {
	if path.contains("..") {
		return true;
	}
	let bytes = path.as_bytes();
	bytes.windows(3).any(|w| w.eq_ignore_ascii_case(b"%5c"))
		|| bytes.windows(4).any(|w| {
			(w[0] == b'.' && w[1..].eq_ignore_ascii_case(b"%2e"))
				|| (w[..3].eq_ignore_ascii_case(b"%2e") && w[3] == b'.')
		}) || bytes
		.windows(6)
		.any(|w| w[..3].eq_ignore_ascii_case(b"%2e") && w[3..].eq_ignore_ascii_case(b"%2e"))
}

/// Validates Discord guild feature flag lists (`UPPER_SNAKE_CASE` ASCII identifiers).
pub(crate) fn valid_feature_list(features: &[String]) -> bool {
	features.len() <= 256
		&& features.iter().all(|feature| {
			!feature.is_empty()
				&& feature.len() <= 128
				&& feature
					.bytes()
					.all(|byte| byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_')
		})
}

/// Checks pairwise uniqueness on small bounded slices without extra heap allocation.
pub(crate) fn all_unique_by<'a, T, K: PartialEq>(items: &'a [T], key: impl Fn(&'a T) -> K) -> bool {
	items.iter().enumerate().all(|(index, item)| {
		let candidate = key(item);
		!items[..index].iter().any(|other| key(other) == candidate)
	})
}

/// Heap capacity owned by an optional `String`.
pub(crate) fn opt_str_capacity(value: &Option<String>) -> usize {
	value.as_ref().map_or(0, String::capacity)
}

/// Spare heap allocation owned by a `Vec<T>` beyond its live elements.
pub(crate) fn vec_spare_bytes<T>(items: &Vec<T>) -> usize {
	items.capacity().saturating_sub(items.len()) * size_of::<T>()
}

/// Enforces a hard sequence length cap during deserialization before allocating excess items.
pub(crate) fn deserialize_bounded_seq<'de, D, T, const MAX: usize>(
	deserializer: D,
	expecting: &'static str,
	limit_error: &'static str,
) -> Result<Vec<T>, D::Error>
where
	D: Deserializer<'de>,
	T: Deserialize<'de>,
{
	struct BoundedSeqVisitor<T, const MAX: usize> {
		expecting: &'static str,
		limit_error: &'static str,
		_marker: PhantomData<T>,
	}
	impl<'de, T: Deserialize<'de>, const MAX: usize> serde::de::Visitor<'de>
		for BoundedSeqVisitor<T, MAX>
	{
		type Value = Vec<T>;
		fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
			f.write_str(self.expecting)
		}
		fn visit_seq<A: serde::de::SeqAccess<'de>>(
			self,
			mut sequence: A,
		) -> Result<Self::Value, A::Error> {
			let mut items = Vec::new();
			for _ in 0..MAX {
				match sequence.next_element()? {
					Some(item) => items.push(item),
					None => return Ok(items.into_boxed_slice().into_vec()),
				}
			}
			if sequence.next_element::<serde::de::IgnoredAny>()?.is_some() {
				return Err(serde::de::Error::custom(self.limit_error));
			}
			Ok(items.into_boxed_slice().into_vec())
		}
	}
	deserializer.deserialize_seq(BoundedSeqVisitor::<T, MAX> {
		expecting,
		limit_error,
		_marker: PhantomData,
	})
}

/// Deserializes a storage-keyed enum, falling back to [`Default`] for unknown future keys.
pub(crate) fn deserialize_keyed_enum<'de, D, T>(
	deserializer: D,
	all: &[T],
	key: fn(T) -> &'static str,
) -> Result<T, D::Error>
where
	D: Deserializer<'de>,
	T: Copy + Default,
{
	let value = <String as Deserialize>::deserialize(deserializer)?;
	Ok(all
		.iter()
		.copied()
		.find(|&candidate| key(candidate) == value)
		.unwrap_or_default())
}
