use crate::Id;

pub const SEARCH_PAGE_SIZE: usize = 25;
/// Maximum offset accepted by the unofficial normal-client search route.
pub const MAX_SEARCH_OFFSET: u32 = 9_975;
pub const MAX_SEARCH_BYTES: usize = 256 * 1024;
/// Excerpt shown in place of a result whose text exceeds the search preview limit; it is not
/// the message text, so text actions on such a result need the message itself.
pub const PREVIEW_LIMIT_NOTICE: &str = "Message exceeds preview limit - open message to read";
pub fn valid_search_query(query: &str) -> bool {
	!query.trim().is_empty() && crate::validation::valid_text_chars(query, 256, false)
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
	/// `channel` is `None` for a server-wide search, whose hits may come from any channel.
	/// Hits follow the requested order: newest first, or oldest first.
	/// A `cursor` page continues past that message: older ones newest first, newer ones oldest
	/// first.
	pub fn valid(&self, channel: Option<Id>, cursor: Option<Id>, oldest: bool) -> bool {
		self.valid_hits(channel)
			&& self.pin_cursor.is_none()
			&& self
				.hits
				.iter()
				.all(|h| cursor.is_none_or(|c| if oldest { h.id > c } else { h.id < c }))
			&& self.hits.windows(2).all(|w| {
				if oldest {
					w[0].id < w[1].id
				} else {
					w[0].id > w[1].id
				}
			})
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
					&& h.author.id.is_valid()
					&& h.author.name.len() <= 512
					&& crate::valid_mentions(&h.mentions)
					&& crate::valid_attachments(&h.attachments)
					&& crate::valid_embeds(&h.embeds)
					&& h.excerpt.len() <= 8192
			}) && crate::validation::all_unique_by(&self.hits, |hit| hit.id)
	}
}

#[cfg(test)]
mod tests {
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

	#[test]
	fn search_page_validates_author_id_attachments_and_embeds() {
		let base_hit = || super::SearchHit {
			id: crate::Id(10),
			channel: crate::Id(20),
			author: crate::User {
				kind: crate::AccountKind::Human,
				webhook: false,
				id: crate::Id(30),
				name: "Alice".into(),
				avatar: None,
				discriminator: 0,
				primary_guild: None,
				cosmetics: None,
			},
			mentions: Vec::new(),
			excerpt: "hello".into(),
			attachments: Vec::new(),
			embeds: Vec::new(),
		};
		let page = |hit| super::SearchPage {
			hits: vec![hit],
			total: 1,
			partial: false,
			pin_cursor: None,
		};
		assert!(page(base_hit()).valid(Some(crate::Id(20)), None, false));

		let mut zero_author = base_hit();
		zero_author.author.id = crate::Id(0);
		assert!(!page(zero_author).valid(Some(crate::Id(20)), None, false));

		let mut bad_attachment = base_hit();
		bad_attachment.attachments.push(crate::Attachment {
			id: crate::Id(1),
			filename: "voice.ogg".into(),
			description: None,
			content_type: Some("audio/ogg".into()),
			size: 512,
			media: crate::EmbedMedia::default(),
			spoiler: false,
			duration_ms: Some(1_000),
			waveform: vec![7; 512],
		});
		assert!(!page(bad_attachment).valid(Some(crate::Id(20)), None, false));

		let mut too_many_fields = base_hit();
		too_many_fields.embeds.push(crate::Embed {
			kind: "rich".into(),
			fields: (0..30)
				.map(|index| crate::EmbedField {
					name: format!("f{index}"),
					value: "v".into(),
					inline: false,
				})
				.collect(),
			..crate::Embed::default()
		});
		assert!(!page(too_many_fields).valid(Some(crate::Id(20)), None, false));

		let mut long_kind = base_hit();
		long_kind.embeds.push(crate::Embed {
			kind: "k".repeat(64),
			..crate::Embed::default()
		});
		assert!(!page(long_kind).valid(Some(crate::Id(20)), None, false));
	}
}
