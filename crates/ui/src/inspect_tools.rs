//! Native Rust inspection, reading & metadata utilities:
//! - Snowflake timestamp decoding & `CreationDate` formatting
//! - `ViewRaw` bounded JSON serializer & syntax-highlighted inspector modal
//! - `PermissionsViewer` bitmask decoder & interactive permissions modal
//! - `ServerInfo` summary snapshot & modal
//! - `MessageLatency` delivery delta & severity classification
//! - `KeywordNotify` bounded case-insensitive substring/wildcard matcher
use crate::{
	design::{self, LazyHover},
	dialog, highlight, icons,
};
use client_core::State;
use egui::{Color32, RichText, Stroke};
use model::{
	Channel, Guild, Id, Message, User,
	permissions::{self as p, Overwrite},
	power_modules::{MAX_KEYWORD_PATTERN_BYTES, MAX_KEYWORD_PATTERNS},
};
use std::collections::{BTreeMap, BTreeSet};

/// Discord Snowflake epoch: `2015-01-01T00:00:00.000Z` in Unix milliseconds.
pub const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;

/// Hard byte cap for `ViewRaw` formatted JSON output (64 KiB).
pub const MAX_RAW_JSON_BYTES: usize = 64 * 1024;

/// Maximum delivery delta treated as live message latency (5 minutes); older messages are history.
pub const MAX_DISPLAY_LATENCY_MS: u64 = 300_000;

/// Small forward clock-skew tolerance when client clock lags Discord's Snowflake clock (10 seconds).
const MAX_CLOCK_SKEW_MS: u64 = 10_000;

/// Maximum number of message latency timestamps tracked per timeline view.
pub const MAX_TRACKED_LATENCY_ENTRIES: usize = 512;

const PENDING_MODAL_KEY: &str = "inspect-tools-pending-modal";
const TRUNCATION_NOTICE: &str = "\n/* ... truncated at 64 KiB */";

/// Extracts the exact creation timestamp in Unix milliseconds from a Discord Snowflake ID.
pub const fn snowflake_timestamp_ms(id: u64) -> u64 {
	(id >> 22) + DISCORD_EPOCH_MS
}

/// Returns the current system wall-clock time in Unix milliseconds.
pub fn current_unix_ms() -> u64 {
	std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.map_or(DISCORD_EPOCH_MS, |d| d.as_millis() as u64)
}

/// Formats a Snowflake ID's creation timestamp in canonical UTC (`YYYY-MM-DD HH:MM:SS UTC`).
pub fn format_snowflake_utc(id: u64) -> String {
	format_unix_ms_utc(snowflake_timestamp_ms(id))
}

/// Formats a Snowflake ID's creation date only (`YYYY-MM-DD`).
pub fn format_snowflake_date(id: u64) -> String {
	let ms = snowflake_timestamp_ms(id);
	let secs = (ms / 1000) as i64;
	time::OffsetDateTime::from_unix_timestamp(secs)
		.map(|dt| {
			format!(
				"{:04}-{:02}-{:02}",
				dt.year(),
				u8::from(dt.month()),
				dt.day()
			)
		})
		.unwrap_or_else(|_| "Unknown".to_owned())
}

/// Formats a Unix millisecond timestamp as `YYYY-MM-DD HH:MM:SS UTC`.
pub fn format_unix_ms_utc(timestamp_ms: u64) -> String {
	let secs = (timestamp_ms / 1000) as i64;
	time::OffsetDateTime::from_unix_timestamp(secs)
		.map(|dt| {
			format!(
				"{:04}-{:02}-{:02} {:02}:{:02}:{:02} UTC",
				dt.year(),
				u8::from(dt.month()),
				dt.day(),
				dt.hour(),
				dt.minute(),
				dt.second(),
			)
		})
		.unwrap_or_else(|_| "Unknown".to_owned())
}

/// Formats a human-readable relative age between `timestamp_ms` and `now_ms`.
pub fn format_relative_age(timestamp_ms: u64, now_ms: u64) -> String {
	if timestamp_ms > now_ms {
		let ahead_secs = (timestamp_ms - now_ms) / 1000;
		if ahead_secs < 60 {
			return "just now".to_owned();
		}
		return "in the future".to_owned();
	}
	let secs = (now_ms - timestamp_ms) / 1000;
	if secs < 60 {
		return "just now".to_owned();
	}
	let mins = secs / 60;
	if mins < 60 {
		return format!("{mins}m ago");
	}
	let hours = mins / 60;
	if hours < 24 {
		return format!("{hours}h ago");
	}
	let days = hours / 24;
	if days < 30 {
		return format!("{days}d ago");
	}
	let years = days / 365;
	let rem_months = (days % 365) / 30;
	if years == 0 {
		let months = days / 30;
		let rem_days = days % 30;
		if rem_days > 0 {
			format!("{months}mo {rem_days}d ago")
		} else {
			format!("{months}mo ago")
		}
	} else if rem_months > 0 {
		format!("{years}y {rem_months}mo ago")
	} else {
		format!("{years}y ago")
	}
}

/// Formats exact UTC creation date plus relative age for a Snowflake ID.
pub fn format_creation_date_with_age(id: u64, now_ms: u64) -> String {
	let ts = snowflake_timestamp_ms(id);
	format!(
		"{} ({})",
		format_unix_ms_utc(ts),
		format_relative_age(ts, now_ms)
	)
}

/// Formats exact UTC creation date plus relative age against the current clock.
pub fn format_creation_date_now(id: u64) -> String {
	format_creation_date_with_age(id, current_unix_ms())
}

/// Severity bucket for message delivery latency pills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LatencySeverity {
	Good,
	Warn,
	High,
}

/// Computes bounded live delivery latency in milliseconds from Snowflake creation time vs client reception time.
/// Returns `None` for historical messages older than [`MAX_DISPLAY_LATENCY_MS`] or invalid IDs.
pub fn message_latency_ms(message_id: u64, received_at_ms: u64) -> Option<u64> {
	if message_id == 0 {
		return None;
	}
	let created_ms = snowflake_timestamp_ms(message_id);
	if received_at_ms < created_ms {
		let skew = created_ms - received_at_ms;
		return (skew <= MAX_CLOCK_SKEW_MS).then_some(0);
	}
	let delta = received_at_ms - created_ms;
	(delta <= MAX_DISPLAY_LATENCY_MS).then_some(delta)
}

/// Classifies latency into color-coded severity buckets (`<500ms` good, `<2000ms` warn, else high).
pub const fn latency_severity(latency_ms: u64) -> LatencySeverity {
	if latency_ms < 500 {
		LatencySeverity::Good
	} else if latency_ms < 2_000 {
		LatencySeverity::Warn
	} else {
		LatencySeverity::High
	}
}

/// Formats a compact latency pill label (`142ms` or `2.4s`).
pub fn format_latency_pill(latency_ms: u64) -> String {
	if latency_ms < 1_000 {
		format!("{latency_ms}ms")
	} else {
		let tenths = (latency_ms + 50) / 100;
		format!("{}.{}s", tenths / 10, tenths % 10)
	}
}

/// Pure-Rust case-insensitive substring and wildcard (`*`, `?`) matcher for `KeywordNotify`.
/// Uses bounded iterative matching (no regex engine, no recursion, no backtracking blow-up).
pub fn keyword_matches<'a>(text: &str, patterns: &'a [String]) -> Option<&'a str> {
	if text.is_empty() || patterns.is_empty() {
		return None;
	}
	let text_lower: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
	for pattern in patterns.iter().take(MAX_KEYWORD_PATTERNS) {
		let trimmed = pattern.trim();
		if trimmed.is_empty() || trimmed.len() > MAX_KEYWORD_PATTERN_BYTES {
			continue;
		}
		let pat_lower: Vec<char> = trimmed.chars().flat_map(char::to_lowercase).collect();
		if pat_lower.is_empty() {
			continue;
		}
		let matched = if pat_lower.iter().any(|&c| c == '*' || c == '?') {
			wildcard_contains(&text_lower, &pat_lower)
		} else {
			slice_contains(&text_lower, &pat_lower)
		};
		if matched {
			return Some(pattern.as_str());
		}
	}
	None
}

fn slice_contains(haystack: &[char], needle: &[char]) -> bool {
	if needle.is_empty() || needle.len() > haystack.len() {
		return false;
	}
	haystack
		.windows(needle.len())
		.any(|window| window == needle)
}

/// Iterative two-pointer wildcard matcher with implicit substring semantics (`*pattern*`).
/// `*` matches zero or more characters; `?` matches any single character.
fn wildcard_contains(text: &[char], pattern: &[char]) -> bool {
	// Wrap pattern with leading and trailing `*` so `err*404` matches inside `"Got error 404!"`.
	let mut full = Vec::with_capacity(pattern.len() + 2);
	if pattern.first() != Some(&'*') {
		full.push('*');
	}
	for &ch in pattern {
		if ch == '*' && full.last() == Some(&'*') {
			continue;
		}
		full.push(ch);
	}
	if full.last() != Some(&'*') {
		full.push('*');
	}
	// A pattern of only `*` carries no literal/single-char constraint; ignore it.
	if full.iter().all(|&c| c == '*') {
		return false;
	}

	let (mut ti, mut pi) = (0usize, 0usize);
	let mut star_pi: Option<usize> = None;
	let mut star_ti = 0usize;

	while ti < text.len() {
		if pi < full.len() && (full[pi] == '?' || full[pi] == text[ti]) {
			ti += 1;
			pi += 1;
		} else if pi < full.len() && full[pi] == '*' {
			star_pi = Some(pi);
			star_ti = ti;
			pi += 1;
		} else if let Some(sp) = star_pi {
			star_ti += 1;
			ti = star_ti;
			pi = sp + 1;
		} else {
			return false;
		}
	}
	while pi < full.len() && full[pi] == '*' {
		pi += 1;
	}
	pi == full.len()
}

/// Minimal pure-Rust JSON value for bounded `ViewRaw` inspection without adding crate dependencies.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum JsonValue {
	Null,
	Bool(bool),
	U64(u64),
	I64(i64),
	Str(String),
	Array(Vec<JsonValue>),
	Object(Vec<(&'static str, JsonValue)>),
}

impl JsonValue {
	fn opt_str(value: Option<&str>) -> Self {
		match value {
			Some(s) => Self::Str(s.to_owned()),
			None => Self::Null,
		}
	}
	fn opt_id(value: Option<Id>) -> Self {
		match value {
			Some(id) => Self::Str(id.to_string()),
			None => Self::Null,
		}
	}
}

/// Formats `value` as pretty-printed JSON, strictly bounded to [`MAX_RAW_JSON_BYTES`] (64 KiB).
pub fn format_raw_json(value: &JsonValue) -> String {
	let mut out = String::with_capacity(1024);
	let mut truncated = false;
	write_json_value(value, 0, &mut out, &mut truncated);
	if truncated || out.len() > MAX_RAW_JSON_BYTES {
		let max_body = MAX_RAW_JSON_BYTES.saturating_sub(TRUNCATION_NOTICE.len());
		if out.len() > max_body {
			let cut = out.floor_char_boundary(max_body);
			out.truncate(cut);
		}
		out.push_str(TRUNCATION_NOTICE);
	}
	out
}

fn push_bounded(out: &mut String, s: &str, truncated: &mut bool) {
	if *truncated {
		return;
	}
	if out.len().saturating_add(s.len()) > MAX_RAW_JSON_BYTES {
		let remaining = MAX_RAW_JSON_BYTES.saturating_sub(out.len());
		let cut = s.floor_char_boundary(remaining);
		out.push_str(&s[..cut]);
		*truncated = true;
	} else {
		out.push_str(s);
	}
}

fn push_json_escaped(out: &mut String, s: &str, truncated: &mut bool) {
	push_bounded(out, "\"", truncated);
	for ch in s.chars() {
		if *truncated {
			return;
		}
		match ch {
			'"' => push_bounded(out, "\\\"", truncated),
			'\\' => push_bounded(out, "\\\\", truncated),
			'\u{0008}' => push_bounded(out, "\\b", truncated),
			'\u{000C}' => push_bounded(out, "\\f", truncated),
			'\n' => push_bounded(out, "\\n", truncated),
			'\r' => push_bounded(out, "\\r", truncated),
			'\t' => push_bounded(out, "\\t", truncated),
			c if (c as u32) < 0x20 => {
				push_bounded(out, &format!("\\u{:04x}", c as u32), truncated);
			}
			c => {
				let mut buf = [0u8; 4];
				push_bounded(out, c.encode_utf8(&mut buf), truncated);
			}
		}
	}
	push_bounded(out, "\"", truncated);
}

fn push_indent(out: &mut String, depth: usize, truncated: &mut bool) {
	let spaces = depth.min(16) * 2;
	for _ in 0..spaces {
		push_bounded(out, " ", truncated);
	}
}

fn write_json_value(value: &JsonValue, depth: usize, out: &mut String, truncated: &mut bool) {
	if *truncated {
		return;
	}
	match value {
		JsonValue::Null => push_bounded(out, "null", truncated),
		JsonValue::Bool(b) => push_bounded(out, if *b { "true" } else { "false" }, truncated),
		JsonValue::U64(n) => push_bounded(out, &n.to_string(), truncated),
		JsonValue::I64(n) => push_bounded(out, &n.to_string(), truncated),
		JsonValue::Str(s) => push_json_escaped(out, s, truncated),
		JsonValue::Array(items) => {
			if items.is_empty() {
				push_bounded(out, "[]", truncated);
				return;
			}
			push_bounded(out, "[\n", truncated);
			for (i, item) in items.iter().enumerate() {
				if *truncated {
					return;
				}
				push_indent(out, depth + 1, truncated);
				write_json_value(item, depth + 1, out, truncated);
				if i + 1 < items.len() {
					push_bounded(out, ",", truncated);
				}
				push_bounded(out, "\n", truncated);
			}
			push_indent(out, depth, truncated);
			push_bounded(out, "]", truncated);
		}
		JsonValue::Object(entries) => {
			if entries.is_empty() {
				push_bounded(out, "{}", truncated);
				return;
			}
			push_bounded(out, "{\n", truncated);
			for (i, (key, val)) in entries.iter().enumerate() {
				if *truncated {
					return;
				}
				push_indent(out, depth + 1, truncated);
				push_json_escaped(out, key, truncated);
				push_bounded(out, ": ", truncated);
				write_json_value(val, depth + 1, out, truncated);
				if i + 1 < entries.len() {
					push_bounded(out, ",", truncated);
				}
				push_bounded(out, "\n", truncated);
			}
			push_indent(out, depth, truncated);
			push_bounded(out, "}", truncated);
		}
	}
}

fn user_json(user: &User, guild_roles: Option<&[Id]>, nick: Option<&str>) -> JsonValue {
	let kind_str = match user.kind {
		model::AccountKind::Human => "human",
		model::AccountKind::Bot => "bot",
		model::AccountKind::App => "app",
		model::AccountKind::VerifiedBot => "verified_bot",
	};
	let mut fields = vec![
		("id", JsonValue::Str(user.id.to_string())),
		("name", JsonValue::Str(user.name.clone())),
		(
			"discriminator",
			JsonValue::U64(u64::from(user.discriminator)),
		),
		("account_kind", JsonValue::Str(kind_str.to_owned())),
		("webhook", JsonValue::Bool(user.webhook)),
		("avatar", JsonValue::opt_str(user.avatar.as_deref())),
		("avatar_url", JsonValue::Str(user.avatar_url())),
		(
			"created_at_utc",
			JsonValue::Str(format_snowflake_utc(user.id.0)),
		),
	];
	if let Some(clan) = &user.primary_guild {
		fields.push((
			"primary_guild",
			JsonValue::Object(vec![
				("guild_id", JsonValue::Str(clan.guild.to_string())),
				("tag", JsonValue::Str(clan.tag.clone())),
				("badge", JsonValue::opt_str(clan.badge.as_deref())),
			]),
		));
	}
	if let Some(nick) = nick {
		fields.push(("nick", JsonValue::Str(nick.to_owned())));
	}
	if let Some(roles) = guild_roles {
		fields.push((
			"roles",
			JsonValue::Array(
				roles
					.iter()
					.map(|r| JsonValue::Str(r.to_string()))
					.collect(),
			),
		));
	}
	JsonValue::Object(fields)
}

/// Builds a `ViewRaw` modal for a Discord message.
pub fn raw_message_modal(message: &Message, pinned: bool, guild: Option<Id>) -> InspectModal {
	let embeds = JsonValue::Array(
		message
			.embeds
			.iter()
			.map(|e| {
				JsonValue::Object(vec![
					("type", JsonValue::Str(e.kind.clone())),
					("title", JsonValue::opt_str(e.title.as_deref())),
					("description", JsonValue::opt_str(e.description.as_deref())),
					("url", JsonValue::opt_str(e.url.as_deref())),
					(
						"color",
						e.color
							.map_or(JsonValue::Null, |c| JsonValue::Str(format!("#{c:06X}"))),
					),
					("timestamp", JsonValue::opt_str(e.timestamp.as_deref())),
					("field_count", JsonValue::U64(e.fields.len() as u64)),
				])
			})
			.collect(),
	);
	let attachments = JsonValue::Array(
		message
			.attachments
			.iter()
			.map(|a| {
				JsonValue::Object(vec![
					("id", JsonValue::Str(a.id.to_string())),
					("filename", JsonValue::Str(a.filename.clone())),
					(
						"content_type",
						JsonValue::opt_str(a.content_type.as_deref()),
					),
					("size", JsonValue::U64(a.size)),
					("spoiler", JsonValue::Bool(a.spoiler)),
					("description", JsonValue::opt_str(a.description.as_deref())),
				])
			})
			.collect(),
	);
	let reactions = match &message.reactions {
		Some(items) => JsonValue::Array(
			items
				.iter()
				.map(|r| {
					JsonValue::Object(vec![
						("name", JsonValue::opt_str(r.emoji.name.as_deref())),
						("id", JsonValue::opt_id(r.emoji.id)),
						("count", JsonValue::U64(u64::from(r.count))),
						("me", JsonValue::Bool(r.me)),
					])
				})
				.collect(),
		),
		None => JsonValue::Null,
	};
	let stickers = JsonValue::Array(
		message
			.sticker_items
			.iter()
			.map(|s| {
				JsonValue::Object(vec![
					("id", JsonValue::Str(s.id.to_string())),
					("name", JsonValue::Str(s.name.clone())),
					("format_type", JsonValue::U64(u64::from(s.format_type))),
				])
			})
			.collect(),
	);
	let mentions = JsonValue::Array(
		message
			.mentions
			.iter()
			.map(|u| {
				JsonValue::Object(vec![
					("id", JsonValue::Str(u.id.to_string())),
					("name", JsonValue::Str(u.name.clone())),
				])
			})
			.collect(),
	);

	let value = JsonValue::Object(vec![
		("id", JsonValue::Str(message.id.to_string())),
		("channel_id", JsonValue::Str(message.channel.to_string())),
		("guild_id", JsonValue::opt_id(guild)),
		("type", JsonValue::U64(u64::from(message.kind))),
		("flags", JsonValue::U64(message.flags)),
		(
			"created_at_utc",
			JsonValue::Str(format_snowflake_utc(message.id.0)),
		),
		("pinned", JsonValue::Bool(pinned)),
		("ephemeral", JsonValue::Bool(message.ephemeral)),
		("forwarded", JsonValue::Bool(message.forwarded)),
		("edited", JsonValue::Bool(message.edited)),
		(
			"edited_at_ns",
			message
				.edited_at
				.map_or(JsonValue::Null, |ts| JsonValue::Str(ts.to_string())),
		),
		(
			"author",
			user_json(
				&message.author,
				(!message.author_roles.is_empty()).then_some(message.author_roles.as_slice()),
				message.author_nick.as_deref(),
			),
		),
		("content", JsonValue::Str(message.content.clone())),
		(
			"mention_everyone",
			JsonValue::Bool(message.mention_everyone),
		),
		("mentions", mentions),
		(
			"mention_roles",
			JsonValue::Array(
				message
					.mention_roles
					.iter()
					.map(|r| JsonValue::Str(r.to_string()))
					.collect(),
			),
		),
		("reply_to", JsonValue::opt_id(message.reply_to)),
		("reply_deleted", JsonValue::Bool(message.reply_deleted)),
		(
			"embeds_suppressed",
			JsonValue::Bool(message.embeds_suppressed),
		),
		("embeds", embeds),
		("attachments", attachments),
		("reactions", reactions),
		("sticker_items", stickers),
		(
			"component_count",
			JsonValue::U64(message.components.len() as u64),
		),
		("application_id", JsonValue::opt_id(message.application_id)),
		("nonce", JsonValue::opt_str(message.nonce.as_deref())),
	]);

	InspectModal::RawJson {
		title: format!("Raw Message · {}", message.id),
		subtitle: format!(
			"Author: {} · Created {}",
			message.author.name,
			format_snowflake_utc(message.id.0)
		),
		json: format_raw_json(&value),
		raw_content: Some(message.content.clone()),
	}
}

/// Builds a `ViewRaw` modal for a Discord user.
pub fn raw_user_modal(user: &User, state: &State, guild: Option<Id>) -> InspectModal {
	let (roles, nick) = guild
		.map(|g| lookup_member_roles_and_nick(state, g, user.id))
		.unwrap_or_default();
	let value = user_json(
		user,
		(!roles.is_empty()).then_some(roles.as_slice()),
		nick.as_deref(),
	);
	InspectModal::RawJson {
		title: format!("Raw User · {}", user.name),
		subtitle: format!(
			"User ID: {} · Created {}",
			user.id,
			format_snowflake_utc(user.id.0)
		),
		json: format_raw_json(&value),
		raw_content: Some(format!("{} ({})", user.name, user.id)),
	}
}

/// Builds a `ViewRaw` modal for a Discord channel.
pub fn raw_channel_modal(channel: &Channel, state: &State) -> InspectModal {
	let overwrites = state
		.permissions
		.channels
		.get(&channel.id)
		.and_then(|c| c.overwrites.as_deref());
	let overwrites_json = match overwrites {
		Some(list) => JsonValue::Array(
			list.iter()
				.map(|o| {
					JsonValue::Object(vec![
						("id", JsonValue::Str(o.id.to_string())),
						(
							"type",
							JsonValue::Str(if o.kind == 0 { "role" } else { "member" }.to_owned()),
						),
						("allow", JsonValue::Str(o.allow.to_string())),
						("deny", JsonValue::Str(o.deny.to_string())),
					])
				})
				.collect(),
		),
		None => JsonValue::Null,
	};
	let value = JsonValue::Object(vec![
		("id", JsonValue::Str(channel.id.to_string())),
		("guild_id", JsonValue::opt_id(channel.guild)),
		("parent_id", JsonValue::opt_id(channel.parent_id)),
		("name", JsonValue::Str(channel.name.clone())),
		("type", JsonValue::U64(u64::from(channel.kind))),
		(
			"type_label",
			JsonValue::Str(channel_kind_name(channel.kind).to_owned()),
		),
		("position", JsonValue::I64(i64::from(channel.position))),
		("nsfw", JsonValue::Bool(channel.nsfw)),
		(
			"slowmode_seconds",
			JsonValue::U64(u64::from(channel.slowmode)),
		),
		(
			"user_limit",
			channel
				.user_limit
				.map_or(JsonValue::Null, |n| JsonValue::U64(u64::from(n))),
		),
		(
			"message_count",
			channel
				.message_count
				.map_or(JsonValue::Null, |n| JsonValue::U64(u64::from(n))),
		),
		("last_message_id", JsonValue::opt_id(channel.last_message)),
		("icon", JsonValue::opt_str(channel.icon.as_deref())),
		(
			"created_at_utc",
			JsonValue::Str(format_snowflake_utc(channel.id.0)),
		),
		(
			"recipients",
			JsonValue::Array(
				channel
					.recipients
					.iter()
					.map(|u| user_json(u, None, None))
					.collect(),
			),
		),
		("permission_overwrites", overwrites_json),
	]);
	InspectModal::RawJson {
		title: format!("Raw Channel · #{}", channel.name),
		subtitle: format!(
			"Channel ID: {} · Created {}",
			channel.id,
			format_snowflake_utc(channel.id.0)
		),
		json: format_raw_json(&value),
		raw_content: Some(format!("#{} ({})", channel.name, channel.id)),
	}
}

/// Builds a `ViewRaw` modal for a Discord server (guild).
pub fn raw_server_modal(guild: &Guild, state: &State) -> InspectModal {
	let perm_guild = state.permissions.guilds.get(&guild.id);
	let settings = state
		.server_settings
		.snapshot
		.as_ref()
		.filter(|s| s.guild == guild.id);
	let channel_count = state
		.channels
		.iter()
		.filter(|c| c.guild == Some(guild.id))
		.count();
	let roles_json = match perm_guild.and_then(|g| g.roles.as_deref()) {
		Some(roles) => JsonValue::Array(
			roles
				.iter()
				.map(|r| {
					JsonValue::Object(vec![
						("id", JsonValue::Str(r.id.to_string())),
						("name", JsonValue::Str(r.name.clone())),
						("position", JsonValue::I64(i64::from(r.position))),
						("color", JsonValue::Str(format!("#{:06X}", r.color))),
						("hoist", JsonValue::Bool(r.hoist)),
						("managed", JsonValue::Bool(r.managed)),
						("permissions", JsonValue::Str(r.bits.to_string())),
					])
				})
				.collect(),
		),
		None => JsonValue::Null,
	};
	let value = JsonValue::Object(vec![
		("id", JsonValue::Str(guild.id.to_string())),
		("name", JsonValue::Str(guild.name.clone())),
		("icon", JsonValue::opt_str(guild.icon.as_deref())),
		("banner", JsonValue::opt_str(guild.banner.as_deref())),
		(
			"created_at_utc",
			JsonValue::Str(format_snowflake_utc(guild.id.0)),
		),
		(
			"owner_id",
			JsonValue::opt_id(perm_guild.and_then(|g| g.owner)),
		),
		(
			"default_message_notifications",
			guild
				.default_message_notifications
				.map_or(JsonValue::Null, |v| JsonValue::U64(u64::from(v))),
		),
		("channel_count", JsonValue::U64(channel_count as u64)),
		(
			"emoji_count",
			guild
				.emojis
				.as_ref()
				.map_or(JsonValue::Null, |e| JsonValue::U64(e.len() as u64)),
		),
		(
			"sticker_count",
			guild
				.stickers
				.as_ref()
				.map_or(JsonValue::Null, |s| JsonValue::U64(s.len() as u64)),
		),
		(
			"verification_level",
			settings.map_or(JsonValue::Null, |s| {
				JsonValue::U64(u64::from(s.verification_level))
			}),
		),
		(
			"member_count",
			settings
				.and_then(|s| s.member_count)
				.map_or(JsonValue::Null, JsonValue::U64),
		),
		(
			"online_count",
			settings
				.and_then(|s| s.online_count)
				.map_or(JsonValue::Null, JsonValue::U64),
		),
		(
			"features",
			settings.map_or(JsonValue::Null, |s| {
				JsonValue::Array(
					s.features
						.iter()
						.map(|f| JsonValue::Str(f.clone()))
						.collect(),
				)
			}),
		),
		("roles", roles_json),
	]);
	InspectModal::RawJson {
		title: format!("Raw Server · {}", guild.name),
		subtitle: format!(
			"Server ID: {} · Created {}",
			guild.id,
			format_snowflake_utc(guild.id.0)
		),
		json: format_raw_json(&value),
		raw_content: Some(format!("{} ({})", guild.name, guild.id)),
	}
}

/// Functional grouping for the Permissions Viewer modal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PermissionGroup {
	General,
	Text,
	Voice,
	Moderation,
}

impl PermissionGroup {
	pub const ALL: [Self; 4] = [Self::General, Self::Text, Self::Voice, Self::Moderation];

	pub const fn label(self) -> &'static str {
		match self {
			Self::General => "General",
			Self::Text => "Text",
			Self::Voice => "Voice",
			Self::Moderation => "Moderation",
		}
	}
}

/// Static definition of a Discord permission bit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PermissionDef {
	pub bit: u128,
	pub name: &'static str,
	pub group: PermissionGroup,
}

const CREATE_INSTANT_INVITE: u128 = 1 << 0;
const PRIORITY_SPEAKER: u128 = 1 << 8;

/// All Discord permission bits rendered in the Permissions Viewer, grouped by category.
pub const PERMISSION_DEFS: &[PermissionDef] = &[
	// General
	PermissionDef {
		bit: p::ADMINISTRATOR,
		name: "Administrator",
		group: PermissionGroup::General,
	},
	PermissionDef {
		bit: p::VIEW_CHANNEL,
		name: "View Channels",
		group: PermissionGroup::General,
	},
	PermissionDef {
		bit: p::MANAGE_CHANNELS,
		name: "Manage Channels",
		group: PermissionGroup::General,
	},
	PermissionDef {
		bit: p::MANAGE_ROLES,
		name: "Manage Roles",
		group: PermissionGroup::General,
	},
	PermissionDef {
		bit: p::MANAGE_GUILD,
		name: "Manage Server",
		group: PermissionGroup::General,
	},
	PermissionDef {
		bit: p::MANAGE_GUILD_EXPRESSIONS,
		name: "Manage Expressions",
		group: PermissionGroup::General,
	},
	PermissionDef {
		bit: p::CREATE_GUILD_EXPRESSIONS,
		name: "Create Expressions",
		group: PermissionGroup::General,
	},
	PermissionDef {
		bit: p::VIEW_AUDIT_LOG,
		name: "View Audit Log",
		group: PermissionGroup::General,
	},
	PermissionDef {
		bit: p::MANAGE_WEBHOOKS,
		name: "Manage Webhooks",
		group: PermissionGroup::General,
	},
	PermissionDef {
		bit: CREATE_INSTANT_INVITE,
		name: "Create Invite",
		group: PermissionGroup::General,
	},
	PermissionDef {
		bit: p::CHANGE_NICKNAME,
		name: "Change Nickname",
		group: PermissionGroup::General,
	},
	// Text
	PermissionDef {
		bit: p::SEND_MESSAGES,
		name: "Send Messages",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::SEND_MESSAGES_IN_THREADS,
		name: "Send Messages in Threads",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::CREATE_PUBLIC_THREADS,
		name: "Create Public Threads",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::CREATE_PRIVATE_THREADS,
		name: "Create Private Threads",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::EMBED_LINKS,
		name: "Embed Links",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::ATTACH_FILES,
		name: "Attach Files",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::ADD_REACTIONS,
		name: "Add Reactions",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::USE_EXTERNAL_EMOJIS,
		name: "Use External Emojis",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::USE_EXTERNAL_STICKERS,
		name: "Use External Stickers",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::MENTION_EVERYONE,
		name: "Mention @everyone & Roles",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::READ_MESSAGE_HISTORY,
		name: "Read Message History",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::SEND_TTS_MESSAGES,
		name: "Send TTS Messages",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::USE_APPLICATION_COMMANDS,
		name: "Use Application Commands",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::SEND_POLLS,
		name: "Send Polls",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::PIN_MESSAGES,
		name: "Pin Messages",
		group: PermissionGroup::Text,
	},
	PermissionDef {
		bit: p::BYPASS_SLOWMODE,
		name: "Bypass Slowmode",
		group: PermissionGroup::Text,
	},
	// Voice
	PermissionDef {
		bit: p::CONNECT,
		name: "Connect",
		group: PermissionGroup::Voice,
	},
	PermissionDef {
		bit: p::SPEAK,
		name: "Speak",
		group: PermissionGroup::Voice,
	},
	PermissionDef {
		bit: p::STREAM,
		name: "Video / Stream",
		group: PermissionGroup::Voice,
	},
	PermissionDef {
		bit: p::USE_VAD,
		name: "Use Voice Activity",
		group: PermissionGroup::Voice,
	},
	PermissionDef {
		bit: PRIORITY_SPEAKER,
		name: "Priority Speaker",
		group: PermissionGroup::Voice,
	},
	PermissionDef {
		bit: p::MUTE_MEMBERS,
		name: "Mute Members",
		group: PermissionGroup::Voice,
	},
	PermissionDef {
		bit: p::DEAFEN_MEMBERS,
		name: "Deafen Members",
		group: PermissionGroup::Voice,
	},
	PermissionDef {
		bit: p::MOVE_MEMBERS,
		name: "Move Members",
		group: PermissionGroup::Voice,
	},
	// Moderation
	PermissionDef {
		bit: p::KICK_MEMBERS,
		name: "Kick Members",
		group: PermissionGroup::Moderation,
	},
	PermissionDef {
		bit: p::BAN_MEMBERS,
		name: "Ban Members",
		group: PermissionGroup::Moderation,
	},
	PermissionDef {
		bit: p::MODERATE_MEMBERS,
		name: "Timeout Members",
		group: PermissionGroup::Moderation,
	},
	PermissionDef {
		bit: p::MANAGE_MESSAGES,
		name: "Manage Messages",
		group: PermissionGroup::Moderation,
	},
	PermissionDef {
		bit: p::MANAGE_THREADS,
		name: "Manage Threads",
		group: PermissionGroup::Moderation,
	},
	PermissionDef {
		bit: p::MANAGE_NICKNAMES,
		name: "Manage Nicknames",
		group: PermissionGroup::Moderation,
	},
];

/// One decoded permission entry with resolved allowance state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodedPermission {
	pub bit: u128,
	pub name: &'static str,
	pub group: PermissionGroup,
	pub allowed: bool,
}

/// Decodes a Discord permission bitmask into named, grouped permissions.
/// If `ADMINISTRATOR` is set, every permission resolves as allowed.
pub fn decode_permissions(bits: u128) -> Vec<DecodedPermission> {
	let is_admin = (bits & p::ADMINISTRATOR) != 0;
	PERMISSION_DEFS
		.iter()
		.map(|def| DecodedPermission {
			bit: def.bit,
			name: def.name,
			group: def.group,
			allowed: is_admin || (bits & def.bit) != 0,
		})
		.collect()
}

/// Selectable permission view inside [`InspectModal::Permissions`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PermissionTarget {
	pub label: String,
	pub bits: u128,
	pub note: Option<String>,
}

fn lookup_member_roles_and_nick(state: &State, guild: Id, user: Id) -> (Vec<Id>, Option<String>) {
	if state.user.as_ref().is_some_and(|own| own.id == user)
		&& let Some(member) = state
			.permissions
			.guilds
			.get(&guild)
			.and_then(|g| g.member.as_ref())
	{
		return (member.roles.clone(), None);
	}
	if let Some(list) = state.members.as_ref().filter(|m| m.guild == Some(guild)) {
		for slot in list.slots.iter().flatten() {
			if let model::MemberSlot::Person(member) = slot
				&& member.user.id == user
			{
				return (member.roles.clone(), member.nick.clone());
			}
		}
	}
	for msg in state.timeline.iter().rev() {
		if !msg.author.webhook
			&& msg.author.id == user
			&& state.channel(msg.channel).and_then(|c| c.guild) == Some(guild)
			&& (!msg.author_roles.is_empty() || msg.author_nick.is_some())
		{
			return (msg.author_roles.clone(), msg.author_nick.clone());
		}
	}
	(Vec::new(), None)
}

fn compute_member_bits(
	guild_perm: &p::Guild,
	user: Id,
	member_roles: &[Id],
	overwrites: Option<&[Overwrite]>,
) -> (u128, Option<String>) {
	if guild_perm.owner == Some(user) {
		return (
			u128::MAX,
			Some("Server Owner — all permissions granted.".to_owned()),
		);
	}
	let Some(roles) = guild_perm.roles.as_deref() else {
		return (
			0,
			Some("Role metadata not loaded for this server yet.".to_owned()),
		);
	};
	let role_map: BTreeMap<Id, u128> = roles.iter().map(|r| (r.id, r.bits)).collect();
	let mut bits = role_map.get(&guild_perm.id).copied().unwrap_or(0);
	let mut role_set = BTreeSet::new();
	for &rid in member_roles {
		if rid != guild_perm.id
			&& role_set.insert(rid)
			&& let Some(&rbits) = role_map.get(&rid)
		{
			bits |= rbits;
		}
	}
	if bits & p::ADMINISTRATOR != 0 {
		return (
			u128::MAX,
			Some("Administrator — bypasses channel overwrites.".to_owned()),
		);
	}
	let Some(overwrites) = overwrites else {
		return (bits, None);
	};
	let mut everyone = None;
	let mut role_allow = 0u128;
	let mut role_deny = 0u128;
	let mut member_ow = None;
	for ow in overwrites {
		match ow.kind {
			0 if ow.id == guild_perm.id => everyone = Some(ow),
			0 if role_set.contains(&ow.id) => {
				role_allow |= ow.allow;
				role_deny |= ow.deny;
			}
			1 if ow.id == user => member_ow = Some(ow),
			_ => {}
		}
	}
	if let Some(ow) = everyone {
		bits = (bits & !ow.deny) | ow.allow;
	}
	bits = (bits & !role_deny) | role_allow;
	if let Some(ow) = member_ow {
		bits = (bits & !ow.deny) | ow.allow;
	}
	(bits, None)
}

/// Builds a `PermissionsViewer` modal for a user inside a guild (and optional channel).
pub fn user_permissions_modal(
	state: &State,
	guild_id: Id,
	channel_id: Option<Id>,
	user: &User,
) -> InspectModal {
	let guild_name = state.guild(guild_id).map_or("Server", |g| g.name.as_str());
	let (roles, _) = lookup_member_roles_and_nick(state, guild_id, user.id);
	let guild_perm = state.permissions.guilds.get(&guild_id);
	let mut targets = Vec::new();

	if let Some(ch_id) = channel_id
		&& let Some(ch) = state.channel(ch_id)
	{
		let overwrites = state
			.permissions
			.channels
			.get(&ch_id)
			.and_then(|c| c.overwrites.as_deref());
		let (bits, note) = match guild_perm {
			Some(gp) => compute_member_bits(gp, user.id, &roles, overwrites),
			None => (0, Some("Permission metadata not loaded.".to_owned())),
		};
		targets.push(PermissionTarget {
			label: format!("#{} (Effective)", ch.name),
			bits,
			note,
		});
	}
	let (guild_bits, guild_note) = match guild_perm {
		Some(gp) => compute_member_bits(gp, user.id, &roles, None),
		None => (0, Some("Permission metadata not loaded.".to_owned())),
	};
	targets.push(PermissionTarget {
		label: format!("{guild_name} (Guild Base)"),
		bits: guild_bits,
		note: guild_note,
	});

	InspectModal::Permissions {
		title: format!("Permissions · {}", user.name),
		subtitle: format!("User ID: {} · Server: {guild_name}", user.id),
		targets,
		selected: 0,
	}
}

/// Builds a `PermissionsViewer` modal for a channel (effective permissions + `@everyone` overwrite view).
pub fn channel_permissions_modal(state: &State, channel: &Channel) -> InspectModal {
	let mut targets = Vec::new();
	if let Some(guild_id) = channel.guild {
		let guild_perm = state.permissions.guilds.get(&guild_id);
		let overwrites = state
			.permissions
			.channels
			.get(&channel.id)
			.and_then(|c| c.overwrites.as_deref());
		if let Some(own) = &state.user {
			let (own_roles, _) = lookup_member_roles_and_nick(state, guild_id, own.id);
			let (bits, note) = match guild_perm {
				Some(gp) => compute_member_bits(gp, own.id, &own_roles, overwrites),
				None => (0, Some("Permission metadata not loaded.".to_owned())),
			};
			targets.push(PermissionTarget {
				label: "Your Effective".to_owned(),
				bits,
				note,
			});
		}
		if let Some(gp) = guild_perm {
			let (ev_bits, ev_note) = compute_member_bits(gp, Id(0), &[], overwrites);
			targets.push(PermissionTarget {
				label: "@everyone".to_owned(),
				bits: ev_bits,
				note: ev_note.or_else(|| {
					overwrites.map(|ow| format!("{} channel overwrites applied.", ow.len()))
				}),
			});
		}
	}
	if targets.is_empty() {
		targets.push(PermissionTarget {
			label: "Channel".to_owned(),
			bits: 0,
			note: Some("No guild permission metadata available for this channel.".to_owned()),
		});
	}
	InspectModal::Permissions {
		title: format!("Permissions · #{}", channel.name),
		subtitle: format!(
			"Channel ID: {} · {}",
			channel.id,
			channel_kind_name(channel.kind)
		),
		targets,
		selected: 0,
	}
}

/// Builds a `PermissionsViewer` modal for a server (your effective permissions + all guild roles).
pub fn server_permissions_modal(state: &State, guild: &Guild) -> InspectModal {
	let mut targets = Vec::new();
	let guild_perm = state.permissions.guilds.get(&guild.id);
	if let Some(own) = &state.user {
		let (own_roles, _) = lookup_member_roles_and_nick(state, guild.id, own.id);
		let (bits, note) = match guild_perm {
			Some(gp) => compute_member_bits(gp, own.id, &own_roles, None),
			None => (0, Some("Permission metadata not loaded.".to_owned())),
		};
		targets.push(PermissionTarget {
			label: "Your Effective".to_owned(),
			bits,
			note,
		});
	}
	if let Some(roles) = guild_perm.and_then(|g| g.roles.as_deref()) {
		let mut sorted: Vec<&p::Role> = roles.iter().collect();
		sorted.sort_by(|a, b| b.position.cmp(&a.position).then_with(|| a.id.cmp(&b.id)));
		for role in sorted.into_iter().take(64) {
			targets.push(PermissionTarget {
				label: role.name.clone(),
				bits: role.bits,
				note: Some(format!(
					"Role ID: {} · Position: {}{}",
					role.id,
					role.position,
					if role.managed { " · Managed" } else { "" }
				)),
			});
		}
	}
	if targets.is_empty() {
		targets.push(PermissionTarget {
			label: guild.name.clone(),
			bits: 0,
			note: Some("Role metadata not loaded.".to_owned()),
		});
	}
	InspectModal::Permissions {
		title: format!("Permissions · {}", guild.name),
		subtitle: format!("Server ID: {}", guild.id),
		targets,
		selected: 0,
	}
}

/// Snapshot rendered inside [`InspectModal::ServerInfo`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerInfoSnapshot {
	pub id: Id,
	pub name: String,
	pub created_utc: String,
	pub created_age: String,
	pub owner: String,
	pub text_channels: usize,
	pub voice_channels: usize,
	pub forum_channels: usize,
	pub categories: usize,
	pub threads: usize,
	pub total_channels: usize,
	pub role_count: Option<usize>,
	pub emoji_count: Option<usize>,
	pub sticker_count: Option<usize>,
	pub online_members: Option<u64>,
	pub total_members: Option<u64>,
	pub verification_summary: String,
	pub boost_summary: String,
}

fn channel_kind_name(kind: u8) -> &'static str {
	match kind {
		0 => "Text Channel",
		1 => "Direct Message",
		2 => "Voice Channel",
		3 => "Group DM",
		4 => "Category",
		5 => "Announcement Channel",
		10 => "Announcement Thread",
		11 => "Public Thread",
		12 => "Private Thread",
		13 => "Stage Channel",
		15 => "Forum Channel",
		16 => "Media Channel",
		_ => "Channel",
	}
}

fn verification_label(level: u8) -> &'static str {
	match level {
		0 => "None (Unrestricted)",
		1 => "Low (Verified email)",
		2 => "Medium (5 min on Discord)",
		3 => "High (10 min in server)",
		4 => "Very High (Verified phone)",
		_ => "Unknown",
	}
}

fn lookup_owner_display(state: &State, guild_id: Id) -> String {
	let Some(owner_id) = state
		.permissions
		.guilds
		.get(&guild_id)
		.and_then(|g| g.owner)
	else {
		return "Unknown".to_owned();
	};
	if let Some(own) = state.user.as_ref().filter(|u| u.id == owner_id) {
		return format!("{} ({owner_id})", own.name);
	}
	if let Some(list) = state.members.as_ref().filter(|m| m.guild == Some(guild_id)) {
		for slot in list.slots.iter().flatten() {
			if let model::MemberSlot::Person(member) = slot
				&& member.user.id == owner_id
			{
				return format!("{} ({owner_id})", member.user.name);
			}
		}
	}
	for msg in state.timeline.iter().rev() {
		if msg.author.id == owner_id {
			return format!("{} ({owner_id})", msg.author.name);
		}
	}
	format!("User ID {owner_id}")
}

/// Builds a [`ServerInfoSnapshot`] modal for `guild`.
pub fn server_info_modal(state: &State, guild: &Guild) -> InspectModal {
	let now_ms = current_unix_ms();
	let created_ms = snowflake_timestamp_ms(guild.id.0);

	let mut text_channels = 0usize;
	let mut voice_channels = 0usize;
	let mut forum_channels = 0usize;
	let mut categories = 0usize;
	let mut threads = 0usize;
	let mut total_channels = 0usize;

	for ch in state.channels.iter().filter(|c| c.guild == Some(guild.id)) {
		total_channels += 1;
		match ch.kind {
			0 | 5 => text_channels += 1,
			2 | 13 => voice_channels += 1,
			15 | 16 => forum_channels += 1,
			4 => categories += 1,
			10..=12 => threads += 1,
			_ => {}
		}
	}

	let role_count = state
		.permissions
		.guilds
		.get(&guild.id)
		.and_then(|g| g.roles.as_ref())
		.map(Vec::len);

	let settings = state
		.server_settings
		.snapshot
		.as_ref()
		.filter(|s| s.guild == guild.id);

	let (mut online_members, mut total_members) = settings
		.map(|s| (s.online_count, s.member_count))
		.unwrap_or((None, None));

	if let Some(list) = state.members.as_ref().filter(|m| m.guild == Some(guild.id)) {
		if total_members.is_none() {
			let loaded = list
				.slots
				.iter()
				.flatten()
				.filter(|s| matches!(s, model::MemberSlot::Person(_)))
				.count() as u64;
			total_members = Some(list.total.max(loaded));
		}
		if online_members.is_none() {
			let group_online: u64 = list
				.groups
				.iter()
				.filter(|(id, _)| id != "offline")
				.map(|(_, count)| *count)
				.sum();
			if group_online > 0 {
				online_members = Some(group_online);
			} else {
				let loaded_online = list
					.slots
					.iter()
					.flatten()
					.filter(|s| {
						matches!(
							s,
							model::MemberSlot::Person(m)
								if matches!(m.status.as_deref(), Some("online" | "idle" | "dnd"))
						)
					})
					.count() as u64;
				online_members = Some(loaded_online);
			}
		}
	}

	let notif = match guild.default_message_notifications {
		Some(0) => "All Messages",
		Some(1) => "Only @mentions",
		_ => "Default",
	};
	let verification_summary = match settings {
		Some(s) => format!(
			"{} · Notifications: {notif}",
			verification_label(s.verification_level)
		),
		None => format!("Not loaded (open Server Settings to fetch) · Notifications: {notif}"),
	};

	let mut perks = Vec::new();
	if let Some(s) = settings {
		if s.community() {
			perks.push("Community");
		}
		if s.features.iter().any(|f| f == "VERIFIED") {
			perks.push("Verified");
		}
		if s.features.iter().any(|f| f == "PARTNERED") {
			perks.push("Partnered");
		}
		if s.features.iter().any(|f| f == "VANITY_URL") {
			perks.push("Vanity URL");
		}
		if s.features.iter().any(|f| f == "ANIMATED_BANNER") {
			perks.push("Animated Banner");
		}
	}
	if guild.banner.is_some() {
		perks.push("Server Banner");
	}
	if guild
		.icon
		.as_deref()
		.is_some_and(|hash| hash.starts_with("a_"))
	{
		perks.push("Animated Icon");
	}
	let boost_summary = if perks.is_empty() {
		"Standard tier (no banner/animated perks detected)".to_owned()
	} else {
		perks.join(" · ")
	};

	InspectModal::ServerInfo(ServerInfoSnapshot {
		id: guild.id,
		name: guild.name.clone(),
		created_utc: format_unix_ms_utc(created_ms),
		created_age: format_relative_age(created_ms, now_ms),
		owner: lookup_owner_display(state, guild.id),
		text_channels,
		voice_channels,
		forum_channels,
		categories,
		threads,
		total_channels,
		role_count,
		emoji_count: guild.emojis.as_ref().map(Vec::len),
		sticker_count: guild.stickers.as_ref().map(Vec::len),
		online_members,
		total_members,
		verification_summary,
		boost_summary,
	})
}

/// Active inspection dialog managed by the UI shell.
#[derive(Clone, Debug)]
pub enum InspectModal {
	RawJson {
		title: String,
		subtitle: String,
		json: String,
		raw_content: Option<String>,
	},
	Permissions {
		title: String,
		subtitle: String,
		targets: Vec<PermissionTarget>,
		selected: usize,
	},
	ServerInfo(ServerInfoSnapshot),
}

/// Requests that the top-level UI shell display `modal` on the current/next pass.
pub fn open_modal(ctx: &egui::Context, modal: InspectModal) {
	ctx.data_mut(|data| {
		data.insert_temp(egui::Id::unique(PENDING_MODAL_KEY), Some(modal));
	});
	ctx.request_repaint();
}

/// Drains any inspection modal queued by context menus or toolbar actions.
pub(crate) fn take_requested(ctx: &egui::Context) -> Option<InspectModal> {
	ctx.data_mut(|data| {
		data.get_temp_mut_or_default::<Option<InspectModal>>(egui::Id::unique(PENDING_MODAL_KEY))
			.take()
	})
}

impl InspectModal {
	/// Renders the modal using MashCord's shared [`dialog::Dialog`] chrome.
	/// Returns `true` to remain open, or `false` when dismissed via Close, Escape, or backdrop click.
	pub fn show(&mut self, ctx: &egui::Context) -> bool {
		match self {
			Self::RawJson {
				title,
				subtitle,
				json,
				raw_content,
			} => show_raw_json_modal(ctx, title, subtitle, json, raw_content.as_deref()),
			Self::Permissions {
				title,
				subtitle,
				targets,
				selected,
			} => show_permissions_modal(ctx, title, subtitle, targets, selected),
			Self::ServerInfo(info) => show_server_info_modal(ctx, info),
		}
	}
}

fn show_raw_json_modal(
	ctx: &egui::Context,
	title: &str,
	subtitle: &str,
	json: &str,
	raw_content: Option<&str>,
) -> bool {
	let mut keep_open = true;
	let response = dialog::Dialog::new("inspect-raw-json", title)
		.subtitle(subtitle)
		.icon(icons::Icon::FileCode)
		.width(640.0)
		.show(ctx, |d| {
			d.scroll(180.0, |ui| {
				let colors = design::palette(ui);
				let code_colors = design::code_colors(ui);
				egui::Frame::new()
					.fill(colors.base)
					.stroke(Stroke::new(1.0, colors.border))
					.corner_radius(8)
					.inner_margin(12)
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						let mut job = egui::text::LayoutJob::default();
						let font = egui::FontId::monospace(12.5);
						for (start, end, token) in
							highlight::tokenize(highlight::Language::Json, json)
						{
							let Some(slice) = json.get(start as usize..end as usize) else {
								continue;
							};
							job.append(
								slice,
								0.0,
								egui::TextFormat {
									font_id: font.clone(),
									color: code_colors.color(token, colors.text),
									..Default::default()
								},
							);
						}
						ui.add(egui::Label::new(job).selectable(true).wrap());
					});
			});
			d.footer(|ui| {
				if dialog::action(ui, "Close", dialog::Action::Neutral).clicked() {
					keep_open = false;
				}
				if let Some(raw) = raw_content
					&& dialog::action(ui, "Copy Raw Content", dialog::Action::Outline).clicked()
				{
					ui.ctx().copy_text(raw.to_owned());
					crate::toasts::enqueue(
						ui.ctx(),
						design::Level::Success,
						"Copied raw content to clipboard.",
					);
				}
				if dialog::action(ui, "Copy JSON", dialog::Action::Primary).clicked() {
					ui.ctx().copy_text(json.to_owned());
					crate::toasts::enqueue(
						ui.ctx(),
						design::Level::Success,
						"Copied raw JSON to clipboard.",
					);
				}
			});
		});
	keep_open && !response.close
}

fn show_permissions_modal(
	ctx: &egui::Context,
	title: &str,
	subtitle: &str,
	targets: &[PermissionTarget],
	selected: &mut usize,
) -> bool {
	if targets.is_empty() {
		return false;
	}
	if *selected >= targets.len() {
		*selected = 0;
	}
	let current = &targets[*selected];
	let decoded = decode_permissions(current.bits);
	let allowed_count = decoded.iter().filter(|p| p.allowed).count();
	let total_count = decoded.len();
	let bits_str = current.bits.to_string();

	let filter_id = egui::Id::unique("inspect-permissions-filter");
	let mut filter = ctx.data(|data| data.get_temp::<usize>(filter_id).unwrap_or(0));

	let mut keep_open = true;
	let response = dialog::Dialog::new("inspect-permissions", title)
		.subtitle(subtitle)
		.icon(icons::Icon::ShieldWarning)
		.width(580.0)
		.show(ctx, |d| {
			if targets.len() > 1 {
				d.content(|ui| {
					let mut render_targets = |ui: &mut egui::Ui| {
						ui.horizontal_wrapped(|ui| {
							ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
							for (idx, target) in targets.iter().enumerate() {
								let active = idx == *selected;
								let kind = if active {
									design::ButtonKind::Primary
								} else {
									design::ButtonKind::Outline
								};
								if design::button(ui, &target.label, kind).clicked() {
									*selected = idx;
								}
							}
						});
					};
					if targets.len() > 6 {
						egui::ScrollArea::vertical()
							.id_salt("inspect-perm-targets")
							.max_height(88.0)
							.auto_shrink([false, true])
							.show(ui, render_targets);
					} else {
						render_targets(ui);
					}
				});
			}
			d.content(|ui| {
				let colors = design::palette(ui);
				ui.horizontal_wrapped(|ui| {
					ui.label(
						design::semibold(
							ui,
							format!("{allowed_count} / {total_count} permissions allowed"),
							13.0,
						)
						.color(colors.text_strong),
					);
					ui.label(
						RichText::new(format!("· Bitmask: {bits_str}"))
							.size(12.0)
							.color(colors.muted),
					);
				});
				if let Some(note) = &current.note {
					ui.label(RichText::new(note).size(12.0).color(colors.muted));
				}
				ui.add_space(6.0);
				if let Some(next) = design::segmented(ui, &["All", "Allowed", "Denied"], filter) {
					filter = next;
				}
			});
			d.scroll(220.0, |ui| {
				let colors = design::palette(ui);
				let mut any_shown = false;
				for group in PermissionGroup::ALL {
					let matching: Vec<&DecodedPermission> = decoded
						.iter()
						.filter(|p| {
							p.group == group
								&& match filter {
									1 => p.allowed,
									2 => !p.allowed,
									_ => true,
								}
						})
						.collect();
					if matching.is_empty() {
						continue;
					}
					any_shown = true;
					ui.add_space(4.0);
					ui.label(design::semibold(ui, group.label(), 13.5).color(colors.text_strong));
					ui.add_space(2.0);
					egui::Frame::new()
						.fill(colors.raised)
						.stroke(Stroke::new(1.0, colors.border))
						.corner_radius(8)
						.inner_margin(egui::Margin::symmetric(10, 6))
						.show(ui, |ui| {
							ui.set_width(ui.available_width());
							for perm in matching {
								ui.horizontal(|ui| {
									ui.label(
										RichText::new(perm.name).size(13.0).color(colors.text),
									);
									ui.with_layout(
										egui::Layout::right_to_left(egui::Align::Center),
										|ui| {
											let (label, fg) = if perm.allowed {
												("Allowed", colors.positive)
											} else {
												("Denied", colors.danger)
											};
											let bg = fg.gamma_multiply(0.18);
											egui::Frame::new()
												.fill(bg)
												.stroke(Stroke::new(1.0, fg.gamma_multiply(0.45)))
												.corner_radius(10)
												.inner_margin(egui::Margin::symmetric(8, 2))
												.show(ui, |ui| {
													ui.label(
														RichText::new(label)
															.size(11.5)
															.strong()
															.color(fg),
													);
												});
										},
									);
								});
							}
						});
				}
				if !any_shown {
					let message = if filter == 1 {
						"No permissions are allowed for this target."
					} else {
						"No permissions are denied for this target."
					};
					design::hint(ui, message);
					if design::text_action(ui, "Show all").clicked() {
						filter = 0;
					}
				}
			});
			d.footer(|ui| {
				if dialog::action(ui, "Close", dialog::Action::Neutral).clicked() {
					keep_open = false;
				}
				if dialog::action(ui, "Copy Bitmask", dialog::Action::Outline).clicked() {
					ui.ctx().copy_text(bits_str.clone());
					crate::toasts::enqueue(
						ui.ctx(),
						design::Level::Success,
						"Copied permission bitmask.",
					);
				}
			});
		});
	let open = keep_open && !response.close;
	ctx.data_mut(|data| {
		if open {
			data.insert_temp(filter_id, filter);
		} else {
			data.remove_temp::<usize>(filter_id);
		}
	});
	open
}

fn show_server_info_modal(ctx: &egui::Context, info: &ServerInfoSnapshot) -> bool {
	let mut keep_open = true;
	let response = dialog::Dialog::new("inspect-server-info", &info.name)
		.subtitle(format!("Server ID: {}", info.id))
		.icon(icons::Icon::Servers)
		.width(540.0)
		.show(ctx, |d| {
			d.scroll(180.0, |ui| {
				let colors = design::palette(ui);
				let row = |ui: &mut egui::Ui, label: &str, value: String| {
					ui.horizontal_wrapped(|ui| {
						ui.label(
							design::semibold(ui, format!("{label}:"), 13.0).color(colors.muted),
						);
						ui.label(RichText::new(value).size(13.0).color(colors.text_strong));
					});
				};
				egui::Frame::new()
					.fill(colors.raised)
					.stroke(Stroke::new(1.0, colors.border))
					.corner_radius(10)
					.inner_margin(12)
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						ui.spacing_mut().item_spacing.y = 6.0;
						row(ui, "Server Name", info.name.clone());
						row(ui, "Server ID", info.id.to_string());
						row(
							ui,
							"Created",
							format!("{} ({})", info.created_utc, info.created_age),
						);
						row(ui, "Owner", info.owner.clone());
						row(
							ui,
							"Channels",
							format!(
								"{} total ({} text, {} voice/stage, {} forum, {} categories, {} threads)",
								info.total_channels,
								info.text_channels,
								info.voice_channels,
								info.forum_channels,
								info.categories,
								info.threads,
							),
						);
						row(
							ui,
							"Roles",
							info.role_count
								.map_or_else(|| "Not loaded".to_owned(), |n| n.to_string()),
						);
						row(
							ui,
							"Emojis / Stickers",
							format!(
								"{} emojis · {} stickers",
								info.emoji_count
									.map_or_else(|| "?".to_owned(), |n| n.to_string()),
								info.sticker_count
									.map_or_else(|| "?".to_owned(), |n| n.to_string()),
							),
						);
						let members = match (info.online_members, info.total_members) {
							(Some(online), Some(total)) => {
								format!("{online} online / {total} total")
							}
							(None, Some(total)) => format!("{total} total"),
							(Some(online), None) => format!("{online} online (loaded)"),
							(None, None) => "Not loaded".to_owned(),
						};
						row(ui, "Members", members);
						row(ui, "Verification", info.verification_summary.clone());
						row(ui, "Boost / Perks", info.boost_summary.clone());
					});
			});
			d.footer(|ui| {
				if dialog::action(ui, "Close", dialog::Action::Neutral).clicked() {
					keep_open = false;
				}
				if dialog::action(ui, "Copy Server ID", dialog::Action::Outline).clicked() {
					ui.ctx().copy_text(info.id.to_string());
					crate::toasts::enqueue(
						ui.ctx(),
						design::Level::Success,
						"Copied server ID to clipboard.",
					);
				}
			});
		});
	keep_open && !response.close
}

/// Paints a compact inline badge pill used in message headers (pin badge, latency pill, keyword match).
pub(crate) fn compact_pill(
	ui: &mut egui::Ui,
	text: &str,
	tint: Color32,
	hover: impl FnOnce() -> String,
) -> egui::Response {
	let frame = egui::Frame::new()
		.fill(tint.gamma_multiply(0.16))
		.stroke(Stroke::new(1.0, tint.gamma_multiply(0.45)))
		.corner_radius(8)
		.inner_margin(egui::Margin::symmetric(5, 1));
	frame
		.show(ui, |ui| {
			ui.label(RichText::new(text).size(10.5).strong().color(tint));
		})
		.response
		.on_hover_text_with(hover)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn snowflake_timestamp_ms_matches_discord_epoch_and_known_ids() {
		assert_eq!(snowflake_timestamp_ms(0), DISCORD_EPOCH_MS);
		assert_eq!(format_snowflake_utc(0), "2015-01-01 00:00:00 UTC");
		// Official Discord documentation example Snowflake: 175928847299117063 -> 2016-04-30T11:18:25.796Z
		let doc_id: u64 = 175_928_847_299_117_063;
		assert_eq!(snowflake_timestamp_ms(doc_id), 1_462_015_105_796);
		assert_eq!(format_snowflake_utc(doc_id), "2016-04-30 11:18:25 UTC");
		assert_eq!(format_snowflake_date(doc_id), "2016-04-30");
		assert_eq!(
			format_relative_age(DISCORD_EPOCH_MS, DISCORD_EPOCH_MS + 45_000),
			"just now"
		);
		assert_eq!(
			format_relative_age(DISCORD_EPOCH_MS, DISCORD_EPOCH_MS + 3 * 3600 * 1000),
			"3h ago"
		);
		assert_eq!(
			format_relative_age(DISCORD_EPOCH_MS, DISCORD_EPOCH_MS + 400 * 86_400 * 1000),
			"1y 1mo ago"
		);
	}

	#[test]
	fn format_raw_json_produces_valid_output_and_bounds_at_64_kib() {
		let sample = JsonValue::Object(vec![
			("id", JsonValue::Str("12345".into())),
			("escaped", JsonValue::Str("line1\n\"quoted\"\\tab\t".into())),
			("pinned", JsonValue::Bool(true)),
			("count", JsonValue::U64(42)),
			("empty", JsonValue::Null),
			(
				"tags",
				JsonValue::Array(vec![JsonValue::Str("a".into()), JsonValue::Str("b".into())]),
			),
		]);
		let formatted = format_raw_json(&sample);
		assert!(formatted.starts_with("{\n"));
		assert!(formatted.ends_with('}'));
		assert!(formatted.contains("\"escaped\": \"line1\\n\\\"quoted\\\"\\\\tab\\t\""));
		assert!(formatted.contains("\"pinned\": true"));
		assert!(formatted.contains("\"empty\": null"));
		assert!(formatted.len() <= MAX_RAW_JSON_BYTES);

		// Oversized payload with multi-byte UTF-8 must strictly stay <= 64 KiB on a valid UTF-8 boundary.
		let huge = JsonValue::Object(vec![("content", JsonValue::Str("é".repeat(50_000)))]);
		let bounded = format_raw_json(&huge);
		assert!(bounded.len() <= MAX_RAW_JSON_BYTES);
		assert!(bounded.ends_with(TRUNCATION_NOTICE));
	}

	#[test]
	fn keyword_matches_handles_case_insensitivity_wildcards_empty_guards_and_multi_pattern() {
		let empty: Vec<String> = vec![String::new(), "   ".into(), "***".into()];
		assert_eq!(keyword_matches("anything at all", &empty), None);
		assert_eq!(keyword_matches("", &["alert".into()]), None);

		let patterns = vec![
			String::new(),
			"deploy*prod".into(),
			"URGENT".into(),
			"fix?bug".into(),
		];
		assert_eq!(
			keyword_matches("This is an urgent notice!", &patterns),
			Some("URGENT")
		);
		assert_eq!(
			keyword_matches("Ready to DEPLOY to PROD now", &patterns),
			Some("deploy*prod")
		);
		assert_eq!(
			keyword_matches("please fix4bug today", &patterns),
			Some("fix?bug")
		);
		assert_eq!(keyword_matches("ordinary chat message", &patterns), None);
	}

	#[test]
	fn decode_permissions_maps_bitmask_into_named_grouped_permissions() {
		let bits = p::VIEW_CHANNEL | p::SEND_MESSAGES | p::CONNECT | p::BAN_MEMBERS;
		let decoded = decode_permissions(bits);
		let is_allowed = |name: &str| decoded.iter().find(|d| d.name == name).map(|d| d.allowed);
		assert_eq!(is_allowed("View Channels"), Some(true));
		assert_eq!(is_allowed("Send Messages"), Some(true));
		assert_eq!(is_allowed("Connect"), Some(true));
		assert_eq!(is_allowed("Ban Members"), Some(true));
		assert_eq!(is_allowed("Manage Server"), Some(false));
		assert_eq!(is_allowed("Kick Members"), Some(false));

		// Administrator grants every permission.
		let admin = decode_permissions(p::ADMINISTRATOR);
		assert!(admin.iter().all(|d| d.allowed));
	}

	#[test]
	fn message_latency_respects_bounds_and_severity_thresholds() {
		let id: u64 = 175_928_847_299_117_063;
		let created = snowflake_timestamp_ms(id);
		assert_eq!(message_latency_ms(0, created + 100), None);
		assert_eq!(message_latency_ms(id, created + 142), Some(142));
		assert_eq!(message_latency_ms(id, created - 500), Some(0)); // slight clock skew
		assert_eq!(
			message_latency_ms(id, created + MAX_DISPLAY_LATENCY_MS + 1),
			None
		);
		assert_eq!(latency_severity(142), LatencySeverity::Good);
		assert_eq!(latency_severity(750), LatencySeverity::Warn);
		assert_eq!(latency_severity(2_500), LatencySeverity::High);
		assert_eq!(format_latency_pill(142), "142ms");
		assert_eq!(format_latency_pill(2_420), "2.4s");
	}

	#[test]
	fn inspect_modal_renders_all_variants_and_dismisses_on_escape() {
		fn collect_text(shape: &egui::Shape, out: &mut Vec<String>) {
			match shape {
				egui::Shape::Text(t) => out.push(t.galley.job.text.clone()),
				egui::Shape::Vec(v) => {
					for s in v {
						collect_text(s, out);
					}
				}
				_ => {}
			}
		}

		let variants: Vec<(&str, InspectModal)> = vec![
			(
				"Copy JSON",
				InspectModal::RawJson {
					title: "Raw Message · 42".into(),
					subtitle: "Author: Ada".into(),
					json: "{\n  \"id\": \"42\"\n}".into(),
					raw_content: Some("hello world".into()),
				},
			),
			(
				"View Channels",
				InspectModal::Permissions {
					title: "Permissions · Ada".into(),
					subtitle: "User ID: 7".into(),
					targets: vec![PermissionTarget {
						label: "#general".into(),
						bits: p::VIEW_CHANNEL | p::SEND_MESSAGES,
						note: None,
					}],
					selected: 0,
				},
			),
			(
				"Test Guild",
				InspectModal::ServerInfo(ServerInfoSnapshot {
					id: Id(175_928_847_299_117_063),
					name: "Test Guild".into(),
					created_utc: "2016-04-30 11:18:25 UTC".into(),
					created_age: "10y ago".into(),
					owner: "Ada (1)".into(),
					text_channels: 3,
					voice_channels: 1,
					forum_channels: 1,
					categories: 2,
					threads: 0,
					total_channels: 7,
					role_count: Some(5),
					emoji_count: Some(12),
					sticker_count: Some(4),
					online_members: Some(8),
					total_members: Some(25),
					verification_summary: "Medium".into(),
					boost_summary: "Community".into(),
				}),
			),
		];

		for (expected_text, mut modal) in variants {
			let ctx = egui::Context::default();
			let mut stayed_open = false;
			let mut texts = Vec::new();
			let input = egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(1024.0, 768.0),
				)),
				..Default::default()
			};
			for _ in 0..2 {
				texts.clear();
				let out = ctx.run_ui(input.clone(), |ui| {
					stayed_open = modal.show(ui.ctx());
				});
				for clipped in &out.shapes {
					collect_text(&clipped.shape, &mut texts);
				}
				out.drop_without_applying_deltas();
			}
			assert!(stayed_open, "modal should remain open before Escape");
			assert!(
				texts.iter().any(|t| t.contains(expected_text)),
				"expected {expected_text:?} in rendered modal text: {texts:?}"
			);

			// Pressing Escape must dismiss the dialog cleanly.
			let mut esc_input = input;
			esc_input.events.push(egui::Event::Key {
				key: egui::Key::Escape,
				physical_key: Some(egui::Key::Escape),
				pressed: true,
				repeat: false,
				modifiers: egui::Modifiers::NONE,
			});
			let mut after_escape = true;
			let esc_out = ctx.run_ui(esc_input, |ui| {
				after_escape &= modal.show(ui.ctx());
			});
			esc_out.drop_without_applying_deltas();
			assert!(!after_escape, "Escape must dismiss InspectModal");
		}
	}

	#[test]
	fn raw_user_modal_does_not_leak_cross_guild_timeline_roles_or_nick() {
		let mut state = test_support::demo_state();
		let guild_a = Id(10);
		let guild_b = Id(99_999);
		let user = state
			.timeline
			.iter()
			.find(|msg| {
				state.channel(msg.channel).and_then(|c| c.guild) == Some(guild_a)
					&& state
						.user
						.as_ref()
						.is_none_or(|own| own.id != msg.author.id)
			})
			.expect("demo Guild A timeline message from another user")
			.author
			.clone();
		assert!(
			state
				.timeline
				.apply_author_membership(user.id, &[Id(777_001)], Some("GuildANick")),
			"timeline message should accept Guild A author membership"
		);
		state.members = None;

		let InspectModal::RawJson {
			json: guild_b_json, ..
		} = raw_user_modal(&user, &state, Some(guild_b))
		else {
			panic!("expected RawJson modal for Guild B");
		};
		assert!(
			!guild_b_json.contains("GuildANick"),
			"inspecting a user in Guild B must not leak Guild A timeline author_nick: {guild_b_json}"
		);
		assert!(
			!guild_b_json.contains("777001"),
			"inspecting a user in Guild B must not leak Guild A timeline author_roles: {guild_b_json}"
		);

		let InspectModal::RawJson {
			json: guild_a_json, ..
		} = raw_user_modal(&user, &state, Some(guild_a))
		else {
			panic!("expected RawJson modal for Guild A");
		};
		assert!(
			guild_a_json.contains("GuildANick") && guild_a_json.contains("777001"),
			"inspecting a user in Guild A should retain Guild A timeline nick and roles: {guild_a_json}"
		);
	}
}
