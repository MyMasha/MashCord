use crate::Id;

/// Ordering mode for message search results (`sort_by` / `sort_order`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SearchSort {
	#[default]
	Newest,
	Oldest,
	Relevant,
}
impl SearchSort {
	pub fn from_oldest(oldest: bool) -> Self {
		if oldest { Self::Oldest } else { Self::Newest }
	}
	pub fn is_oldest(self) -> bool {
		self == Self::Oldest
	}
	pub fn query_params(self) -> (&'static str, &'static str) {
		match self {
			Self::Newest => ("timestamp", "desc"),
			Self::Oldest => ("timestamp", "asc"),
			Self::Relevant => ("relevance", "desc"),
		}
	}
}

pub const SEARCH_PAGE_SIZE: usize = 25;
/// Maximum offset accepted by the unofficial normal-client search route.
pub const MAX_SEARCH_OFFSET: u32 = 9_975;
pub const MAX_SEARCH_BYTES: usize = 256 * 1024;
/// Excerpt shown in place of a result whose text exceeds the search preview limit; it is not
/// the message text, so text actions on such a result need the message itself.
pub const PREVIEW_LIMIT_NOTICE: &str = "Message exceeds preview limit - open message to read";
pub fn valid_search_query(query: &str) -> bool {
	!query.trim().is_empty()
		&& query.len() <= 1024
		&& query.chars().count() <= 256
		&& !query.chars().any(char::is_control)
}
/// Bounded query tokens shared by the UI, offline demo and HTTP adapter.
pub type SearchTerms = (String, Vec<(&'static str, String)>);

/// Discord epoch (`2015-01-01T00:00:00.000Z`) in Unix milliseconds.
const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;
/// Milliseconds in one UTC calendar day.
pub const DAY_MILLIS: u64 = 86_400_000;

fn is_leap_year(year: i32) -> bool {
	(year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i32, month: u8) -> u8 {
	match month {
		1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
		4 | 6 | 9 | 11 => 30,
		2 => {
			if is_leap_year(year) {
				29
			} else {
				28
			}
		}
		_ => 0,
	}
}

/// Days since `1970-01-01` for a validated proleptic Gregorian date (Howard Hinnant's algorithm).
fn days_from_civil(year: i32, month: u8, day: u8) -> i64 {
	let y = i64::from(year) - i64::from(month <= 2);
	let era = if y >= 0 { y } else { y - 399 } / 400;
	let yoe = y - era * 400;
	let m = i64::from(month);
	let d = i64::from(day);
	let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
	let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
	era * 146_097 + doe - 719_468
}

/// Converts a `YYYY-MM-DD` UTC calendar date (after `2015-01-01`) into `[min_id, max_id]`
/// Snowflake bounds spanning `[YYYY-MM-DD 00:00:00.000Z, next-day 00:00:00.000Z)`.
pub fn date_day_range(value: &str) -> Result<(u64, u64), &'static str> {
	const ERR: &str = "Enter dates as YYYY-MM-DD, after January 1, 2015.";
	let bytes = value.as_bytes();
	if bytes.len() != 10
		|| bytes[4] != b'-'
		|| bytes[7] != b'-'
		|| !bytes[0..4]
			.iter()
			.chain(&bytes[5..7])
			.chain(&bytes[8..10])
			.all(u8::is_ascii_digit)
	{
		return Err(ERR);
	}
	let year: i32 = value[0..4].parse().map_err(|_| ERR)?;
	let month: u8 = value[5..7].parse().map_err(|_| ERR)?;
	let day: u8 = value[8..10].parse().map_err(|_| ERR)?;
	let max_day = days_in_month(year, month);
	if max_day == 0 || day == 0 || day > max_day {
		return Err(ERR);
	}
	let start_ms = days_from_civil(year, month, day)
		.checked_mul(DAY_MILLIS as i64)
		.ok_or(ERR)?;
	let start_delta = u64::try_from(start_ms - DISCORD_EPOCH_MS).map_err(|_| ERR)?;
	let max_delta = u64::MAX >> 22;
	if start_delta == 0 || start_delta > max_delta {
		return Err(ERR);
	}
	let end_delta = start_delta.checked_add(DAY_MILLIS).ok_or(ERR)?;
	if end_delta > max_delta {
		return Err(ERR);
	}
	Ok((start_delta << 22, end_delta << 22))
}

pub fn search_terms(query: &str) -> Result<SearchTerms, &'static str> {
	if !valid_search_query(query) {
		return Err("Enter a search of at most 256 characters.");
	}
	let mut content = Vec::new();
	let mut filters = Vec::new();
	for token in query.split_whitespace() {
		let Some((key, value)) = token.split_once(':') else {
			content.push(token);
			continue;
		};
		if key == "during" {
			let (min_id, max_id) = date_day_range(value)?;
			if filters.len() + 2 > 16 {
				return Err("Use at most 16 search filters.");
			}
			filters.push(("min_id", min_id.to_string()));
			filters.push(("max_id", max_id.to_string()));
			continue;
		}
		let parameter = match key {
			"from" | "mentions" | "in" | "before_id" | "after_id" => {
				if value.parse::<Id>().is_err() {
					return Err(if key == "in" {
						"Choose a channel from the suggestions."
					} else {
						"Choose a user or enter a valid numeric ID."
					});
				}
				match key {
					"from" => "author_id",
					"mentions" => "mentions",
					"in" => "channel_id",
					"before_id" => "max_id",
					_ => "min_id",
				}
			}
			"has" => {
				if !matches!(
					value,
					"link"
						| "embed" | "file" | "image"
						| "video" | "sound"
						| "poll" | "sticker"
						| "forward"
				) {
					return Err(
						"Choose image, video, link, file, embed, sound, poll, sticker or forward.",
					);
				}
				"has"
			}
			"author_type" => {
				if !matches!(value, "user" | "bot" | "webhook") {
					return Err("Choose user, bot or webhook.");
				}
				"author_type"
			}
			"pinned" => {
				if !matches!(value, "true" | "false") {
					return Err("Choose true or false for Pinned.");
				}
				"pinned"
			}
			"link_hostname" => {
				if !valid_link_hostname(value) {
					return Err("Enter a valid hostname (for example, example.com).");
				}
				"link_hostname"
			}
			"attachment_extension" => {
				if !valid_attachment_extension(value) {
					return Err("Enter a valid file extension (for example, png or pdf).");
				}
				"attachment_extension"
			}
			"attachment_filename" => {
				if !valid_attachment_filename_filter(value) {
					return Err("Enter a valid attachment filename filter.");
				}
				"attachment_filename"
			}
			_ => {
				content.push(token);
				continue;
			}
		};
		if filters.len() >= 16 {
			return Err("Use at most 16 search filters.");
		}
		// Unofficial: Discord's search names forwarded messages `snapshot`.
		let value = if (parameter, value) == ("has", "forward") {
			"snapshot"
		} else {
			value
		};
		filters.push((parameter, value.to_owned()));
	}
	let content = if filters.is_empty() {
		query.to_owned()
	} else {
		content.join(" ")
	};
	Ok((content, filters))
}
pub struct SearchHit {
	pub id: Id,
	pub channel: Id,
	pub author: crate::User,
	pub mentions: Vec<crate::User>,
	pub excerpt: String,
	/// Media shown under the excerpt, bounded like message attachments.
	pub attachments: Vec<crate::Attachment>,
	pub embeds: Vec<crate::Embed>,
}
pub struct SearchPage {
	pub hits: Vec<SearchHit>,
	pub total: u64,
	pub partial: bool,
	/// Oldest pin timestamp in nanoseconds, only when more pins are available.
	pub pin_cursor: Option<i128>,
}
impl SearchPage {
	pub fn bytes(&self) -> usize {
		self.hits.capacity() * size_of::<SearchHit>()
			+ self
				.hits
				.iter()
				.map(|h| {
					h.author.heap_bytes()
						+ crate::mention_bytes(&h.mentions)
						+ h.excerpt.capacity()
						+ h.attachments.capacity() * size_of::<crate::Attachment>()
						+ h.attachments
							.iter()
							.map(crate::Attachment::bytes)
							.sum::<usize>() + h.embeds.capacity() * size_of::<crate::Embed>()
						+ h.embeds.iter().map(crate::Embed::bytes).sum::<usize>()
				})
				.sum::<usize>()
	}
	/// `channel` is `None` for a server-wide or global DM search, whose hits may come from any channel.
	/// Hits follow the requested order: newest first, oldest first, or relevance order.
	pub fn valid(&self, channel: Option<Id>, cursor: Option<Id>, oldest: bool) -> bool {
		self.valid_for_sort(channel, cursor, SearchSort::from_oldest(oldest))
	}
	/// Validates a page of search results for the requested [`SearchSort`].
	/// Relevance-sorted pages are not ordered by message ID.
	pub fn valid_for_sort(
		&self,
		channel: Option<Id>,
		cursor: Option<Id>,
		sort: SearchSort,
	) -> bool {
		if !self.valid_hits(channel) || self.pin_cursor.is_some() {
			return false;
		}
		match sort {
			SearchSort::Relevant => true,
			SearchSort::Oldest => {
				self.hits.iter().all(|h| cursor.is_none_or(|c| h.id > c))
					&& self.hits.windows(2).all(|w| w[0].id < w[1].id)
			}
			SearchSort::Newest => {
				self.hits.iter().all(|h| cursor.is_none_or(|c| h.id < c))
					&& self.hits.windows(2).all(|w| w[0].id > w[1].id)
			}
		}
	}
	/// Pin order follows pin time, not message creation time.
	pub fn valid_pins(&self, channel: Id) -> bool {
		self.valid_hits(Some(channel))
	}
	fn valid_hits(&self, channel: Option<Id>) -> bool {
		self.hits.len() <= SEARCH_PAGE_SIZE
			&& self.bytes() <= MAX_SEARCH_BYTES
			&& self.hits.iter().all(|h| {
				h.id.0 > 0
					&& h.channel.0 > 0
					&& channel.is_none_or(|channel| h.channel == channel)
					&& h.author.name.len() <= 512
					&& crate::valid_mentions(&h.mentions)
					&& h.attachments.len() <= crate::MAX_ATTACHMENTS
					&& h.embeds.len() <= crate::MAX_EMBEDS
					&& h.excerpt.len() <= 8192
			}) && self
			.hits
			.iter()
			.enumerate()
			.all(|(i, h)| self.hits[..i].iter().all(|other| other.id != h.id))
	}
}

fn valid_link_hostname(value: &str) -> bool {
	!value.is_empty()
		&& value.len() <= 253
		&& !value.contains("://")
		&& value
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
		&& value.contains('.')
		&& !value.starts_with('.')
		&& !value.ends_with('.')
}

fn valid_attachment_extension(value: &str) -> bool {
	!value.is_empty() && value.len() <= 16 && value.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn valid_attachment_filename_filter(value: &str) -> bool {
	!value.is_empty()
		&& value.len() <= 128
		&& !value
			.chars()
			.any(|c| c.is_control() || c.is_whitespace() || matches!(c, '/' | '\\'))
}

#[cfg(test)]
mod tests {
	#[test]
	fn link_and_attachment_filters_parse_into_wire_params() {
		let (content, filters) = super::search_terms(
			"docs link_hostname:rust-lang.org attachment_extension:pdf attachment_filename:report.pdf",
		)
		.unwrap();
		assert_eq!(content, "docs");
		assert_eq!(
			filters,
			[
				("link_hostname", "rust-lang.org".to_owned()),
				("attachment_extension", "pdf".to_owned()),
				("attachment_filename", "report.pdf".to_owned()),
			]
		);
		assert!(super::search_terms("link_hostname:https://evil.com").is_err());
		assert!(super::search_terms("link_hostname:localhost").is_err());
		assert!(super::search_terms("attachment_extension:pdf/exe").is_err());
		assert!(super::search_terms("attachment_filename:../secret").is_err());
	}
	#[test]
	fn forwards_polls_and_stickers_are_message_types() {
		let (_, filters) = super::search_terms("has:forward has:poll has:sticker").unwrap();
		assert_eq!(
			filters,
			[
				("has", "snapshot".to_owned()),
				("has", "poll".to_owned()),
				("has", "sticker".to_owned())
			]
		);
		assert!(super::search_terms("has:nothing").is_err());
	}

	#[test]
	fn pinned_and_during_filters_parse_into_bounded_wire_params() {
		let (content, filters) =
			super::search_terms("hello pinned:true during:2026-09-10").unwrap();
		assert_eq!(content, "hello");
		let (min_id, max_id) = super::date_day_range("2026-09-10").unwrap();
		assert_eq!((max_id >> 22) - (min_id >> 22), super::DAY_MILLIS);
		assert_eq!(
			filters,
			[
				("pinned", "true".to_owned()),
				("min_id", min_id.to_string()),
				("max_id", max_id.to_string()),
			]
		);
		let (_, pinned_false) = super::search_terms("pinned:false").unwrap();
		assert_eq!(pinned_false, [("pinned", "false".to_owned())]);
		assert!(super::search_terms("pinned:maybe").is_err());
		assert!(super::date_day_range("2015-01-01").is_err());
		assert!(super::date_day_range("2026-02-29").is_err());
		assert!(super::date_day_range("2024-02-29").is_ok());
		assert!(super::date_day_range("2024-+2-+5").is_err());
		assert!(super::date_day_range("not-a-date").is_err());
		assert!(super::search_terms("from:+123").is_err());
	}
}
