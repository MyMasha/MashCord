//! Pure-Rust bounded local conversation exporter (Markdown and JSON).
//! Operates strictly on already-loaded messages in memory; never fetches extra history.
use model::{Id, Message};

/// Maximum number of loaded messages included in a single export.
pub const MAX_EXPORT_MESSAGES: usize = 1_000;

/// Hard byte ceiling for exported Markdown or JSON output (2 MiB).
pub const MAX_EXPORT_BYTES: usize = 2 * 1024 * 1024;

const MARKDOWN_TRUNCATION_NOTE: &str =
	"\n---\n_Export truncated at bounded limit (max 1,000 messages / 2 MiB)._\n";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExportFormat {
	Markdown,
	Json,
}

impl ExportFormat {
	pub const fn extension(self) -> &'static str {
		match self {
			Self::Markdown => "md",
			Self::Json => "json",
		}
	}

	pub const fn is_markdown(self) -> bool {
		matches!(self, Self::Markdown)
	}
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExportOutput {
	pub content: String,
	pub exported_count: usize,
	pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatExportRequest {
	pub suggested_filename: String,
	pub format: ExportFormat,
	pub content: String,
	pub message_count: usize,
	pub truncated: bool,
}

/// Builds a filesystem-safe suggested filename for the native save dialog.
pub fn suggested_filename(channel_name: &str, channel_id: Id, format: ExportFormat) -> String {
	let slug: String = channel_name
		.chars()
		.map(|ch| {
			if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
				ch.to_ascii_lowercase()
			} else {
				'-'
			}
		})
		.take(48)
		.collect();
	let slug = slug.trim_matches('-');
	let stem = if slug.is_empty() { "channel" } else { slug };
	format!("mashcord-{stem}-{channel_id}.{}", format.extension())
}

/// Escapes inline Markdown control characters for headings, author labels and filenames.
fn escape_markdown_inline(input: &str) -> String {
	let mut out = String::with_capacity(input.len());
	for ch in input.chars() {
		match ch {
			'\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '|' => {
				out.push('\\');
				out.push(ch);
			}
			'\r' | '\n' => out.push(' '),
			c if c.is_control() => {}
			c => out.push(c),
		}
	}
	out
}

/// Escapes a string value according to RFC 8259 JSON rules (including quotes).
fn push_json_string(out: &mut String, input: &str) {
	out.push('"');
	for ch in input.chars() {
		match ch {
			'"' => out.push_str("\\\""),
			'\\' => out.push_str("\\\\"),
			'\u{08}' => out.push_str("\\b"),
			'\u{0C}' => out.push_str("\\f"),
			'\n' => out.push_str("\\n"),
			'\r' => out.push_str("\\r"),
			'\t' => out.push_str("\\t"),
			c if (c as u32) < 0x20 => {
				use std::fmt::Write as _;
				let _ = write!(out, "\\u{:04x}", c as u32);
			}
			c => out.push(c),
		}
	}
	out.push('"');
}

/// Truncates `text` on a valid UTF-8 char boundary to at most `max_bytes`.
fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
	if text.len() <= max_bytes {
		return text;
	}
	let mut end = max_bytes;
	while end > 0 && !text.is_char_boundary(end) {
		end -= 1;
	}
	&text[..end]
}

/// Exports up to `MAX_EXPORT_MESSAGES` loaded messages as bounded Markdown (`<= MAX_EXPORT_BYTES`).
pub fn export_messages_markdown(
	channel_name: &str,
	channel_id: Id,
	messages: &[Message],
) -> ExportOutput {
	let mut truncated = messages.len() > MAX_EXPORT_MESSAGES;
	let mut out = String::new();
	let header = format!(
		"# {} (ID: {channel_id})\n\n",
		escape_markdown_inline(channel_name)
	);
	let safe_header = truncate_utf8(
		&header,
		MAX_EXPORT_BYTES.saturating_sub(MARKDOWN_TRUNCATION_NOTE.len()),
	);
	out.push_str(safe_header);

	let mut exported_count = 0usize;
	for message in messages.iter().take(MAX_EXPORT_MESSAGES) {
		let entry = format_markdown_message(message);
		let reserve = if truncated {
			MARKDOWN_TRUNCATION_NOTE.len()
		} else {
			0
		};
		if out
			.len()
			.saturating_add(entry.len())
			.saturating_add(reserve)
			> MAX_EXPORT_BYTES
		{
			truncated = true;
			break;
		}
		if out
			.len()
			.saturating_add(entry.len())
			.saturating_add(MARKDOWN_TRUNCATION_NOTE.len())
			> MAX_EXPORT_BYTES
			&& exported_count + 1 < messages.len().min(MAX_EXPORT_MESSAGES)
		{
			truncated = true;
			break;
		}
		out.push_str(&entry);
		exported_count += 1;
	}

	if truncated {
		if out.len() + MARKDOWN_TRUNCATION_NOTE.len() <= MAX_EXPORT_BYTES {
			out.push_str(MARKDOWN_TRUNCATION_NOTE);
		} else {
			let keep = MAX_EXPORT_BYTES.saturating_sub(MARKDOWN_TRUNCATION_NOTE.len());
			let end = truncate_utf8(&out, keep).len();
			out.truncate(end);
			out.push_str(MARKDOWN_TRUNCATION_NOTE);
		}
	}

	ExportOutput {
		content: out,
		exported_count,
		truncated,
	}
}

fn format_markdown_message(message: &Message) -> String {
	use std::fmt::Write as _;
	let mut entry = String::new();
	let timestamp = crate::inspect_tools::format_snowflake_utc(message.id.0);
	let author = escape_markdown_inline(&message.author.name);
	let edited = if message.edited { " *(edited)*" } else { "" };
	let _ = writeln!(entry, "### {author} — `{timestamp}`{edited}\n");
	if !message.content.is_empty() {
		// Neutralize bare ATX headings inside message body so export structure stays clean.
		for line in message.content.lines() {
			if line.starts_with('#') {
				entry.push('\\');
			}
			entry.push_str(line);
			entry.push('\n');
		}
		entry.push('\n');
	}
	for attachment in &message.attachments {
		let name = escape_markdown_inline(&attachment.filename);
		if let Some(url) = attachment.media.url.as_deref() {
			let _ = writeln!(entry, "- Attachment: `{name}` ({url})");
		} else {
			let _ = writeln!(entry, "- Attachment: `{name}`");
		}
	}
	for embed in &message.embeds {
		let title = embed
			.title
			.as_deref()
			.map(escape_markdown_inline)
			.unwrap_or_else(|| "Embed".to_owned());
		if let Some(url) = embed.url.as_deref() {
			let _ = writeln!(entry, "- Embed: {title} ({url})");
		} else {
			let _ = writeln!(entry, "- Embed: {title}");
		}
	}
	if !message.attachments.is_empty() || !message.embeds.is_empty() {
		entry.push('\n');
	}
	entry
}

fn format_json_message(message: &Message) -> String {
	let mut item = String::with_capacity(256);
	let timestamp = crate::inspect_tools::format_snowflake_utc(message.id.0);
	item.push_str("    {\n");
	item.push_str("      \"id\": ");
	push_json_string(&mut item, &message.id.to_string());
	item.push_str(",\n      \"timestamp_utc\": ");
	push_json_string(&mut item, &timestamp);
	item.push_str(",\n      \"author_id\": ");
	push_json_string(&mut item, &message.author.id.to_string());
	item.push_str(",\n      \"author_name\": ");
	push_json_string(&mut item, &message.author.name);
	item.push_str(",\n      \"edited\": ");
	item.push_str(if message.edited { "true" } else { "false" });
	item.push_str(",\n      \"content\": ");
	push_json_string(&mut item, &message.content);
	item.push_str(",\n      \"attachments\": [");
	for (idx, attachment) in message.attachments.iter().enumerate() {
		if idx > 0 {
			item.push(',');
		}
		item.push_str("{\"filename\":");
		push_json_string(&mut item, &attachment.filename);
		if let Some(url) = attachment.media.url.as_deref() {
			item.push_str(",\"url\":");
			push_json_string(&mut item, url);
		}
		item.push('}');
	}
	item.push_str("],\n      \"embeds\": [");
	for (idx, embed) in message.embeds.iter().enumerate() {
		if idx > 0 {
			item.push(',');
		}
		item.push('{');
		let mut need_comma = false;
		if let Some(title) = embed.title.as_deref() {
			item.push_str("\"title\":");
			push_json_string(&mut item, title);
			need_comma = true;
		}
		if let Some(url) = embed.url.as_deref() {
			if need_comma {
				item.push(',');
			}
			item.push_str("\"url\":");
			push_json_string(&mut item, url);
		}
		item.push('}');
	}
	item.push_str("]\n    }");
	item
}

/// Exports up to `MAX_EXPORT_MESSAGES` loaded messages as strictly valid, bounded JSON
/// (`<= MAX_EXPORT_BYTES`).
pub fn export_messages_json(
	channel_name: &str,
	channel_id: Id,
	messages: &[Message],
) -> ExportOutput {
	let mut truncated = messages.len() > MAX_EXPORT_MESSAGES;

	// Build wrapper prefix/suffix budget conservatively ("false" is 5 bytes, count <= 1000 is 4 bytes).
	let build_prefix = |exported_count: usize, is_truncated: bool| -> String {
		let mut p = String::with_capacity(160);
		p.push_str("{\n  \"channel\": {\n    \"id\": ");
		push_json_string(&mut p, &channel_id.to_string());
		p.push_str(",\n    \"name\": ");
		push_json_string(&mut p, channel_name);
		p.push_str("\n  },\n  \"truncated\": ");
		p.push_str(if is_truncated { "true" } else { "false" });
		p.push_str(",\n  \"exported_count\": ");
		p.push_str(&exported_count.to_string());
		p.push_str(",\n  \"messages\": [");
		p
	};
	const SUFFIX_EMPTY: &str = "]\n}\n";
	const SUFFIX_NONEMPTY: &str = "\n  ]\n}\n";

	let worst_prefix_len = build_prefix(MAX_EXPORT_MESSAGES, false).len();
	let max_body_bytes = MAX_EXPORT_BYTES
		.saturating_sub(worst_prefix_len)
		.saturating_sub(SUFFIX_NONEMPTY.len());

	let mut body = String::new();
	let mut exported_count = 0usize;
	for message in messages.iter().take(MAX_EXPORT_MESSAGES) {
		let item = format_json_message(message);
		let sep = if exported_count == 0 { "\n" } else { ",\n" };
		if body
			.len()
			.saturating_add(sep.len())
			.saturating_add(item.len())
			> max_body_bytes
		{
			truncated = true;
			break;
		}
		body.push_str(sep);
		body.push_str(&item);
		exported_count += 1;
	}

	let mut out = build_prefix(exported_count, truncated);
	out.push_str(&body);
	out.push_str(if exported_count == 0 {
		SUFFIX_EMPTY
	} else {
		SUFFIX_NONEMPTY
	});

	ExportOutput {
		content: out,
		exported_count,
		truncated,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	fn synthetic_message(id: u64, author: &str, content: &str, edited: bool) -> Message {
		let mut message = test_support::message(id, Id(10));
		message.author.name = author.to_owned();
		message.content = content.to_owned();
		message.edited = edited;
		message
	}

	#[test]
	fn export_markdown_formats_and_escapes_special_characters() {
		let mut msg = synthetic_message(
			1_200_000_000_000_000_000,
			"Alice *_[Mod]_",
			"# Heading\nHello world!",
			true,
		);
		msg.attachments.push(model::Attachment {
			id: Id(99),
			filename: "shot_[1].png".into(),
			description: None,
			content_type: Some("image/png".into()),
			size: 1024,
			media: model::EmbedMedia {
				url: Some("https://cdn.discordapp.com/attachments/1/2/shot.png".into()),
				..Default::default()
			},
			spoiler: false,
			duration_ms: None,
			waveform: Vec::new(),
		});
		let out = export_messages_markdown("general *chat*", Id(42), &[msg]);
		assert!(!out.truncated);
		assert_eq!(out.exported_count, 1);
		assert!(out.content.starts_with("# general \\*chat\\* (ID: 42)\n"));
		assert!(out.content.contains("Alice \\*\\_\\[Mod\\]\\_"));
		assert!(out.content.contains("*(edited)*"));
		assert!(out.content.contains("\\# Heading"));
		assert!(out.content.contains("shot\\_\\[1\\].png"));
	}

	#[test]
	fn export_json_escapes_control_chars_and_produces_valid_json() {
		let msg = synthetic_message(
			1_200_000_000_000_000_001,
			"Bob \"Quote\" \\Slash",
			"Line1\nLine2\t\"hi\"\u{0007}",
			false,
		);
		let out = export_messages_json("dev \"room\"", Id(77), &[msg]);
		assert!(!out.truncated);
		assert_eq!(out.exported_count, 1);
		assert!(out.content.starts_with("{\n"));
		assert!(out.content.ends_with("\n  ]\n}\n"));
		assert!(out.content.contains("\"id\": \"77\""));
		assert!(out.content.contains("\"name\": \"dev \\\"room\\\"\""));
		assert!(out.content.contains("\"truncated\": false"));
		assert!(out.content.contains("\"exported_count\": 1"));
		assert!(
			out.content
				.contains("\"author_name\": \"Bob \\\"Quote\\\" \\\\Slash\"")
		);
		assert!(
			out.content
				.contains("\"content\": \"Line1\\nLine2\\t\\\"hi\\\"\\u0007\"")
		);
		// No unescaped ASCII control chars (< 0x20 except whitespace outside strings).
		assert!(!out.content.contains('\u{0007}'));
	}

	#[test]
	fn export_enforces_1000_message_and_2mib_byte_caps() {
		// 1,050 short messages -> capped at 1,000.
		let many: Vec<Message> = (1..=1_050_u64)
			.map(|i| synthetic_message(1_200_000_000_000_000_000 + i, "User", "short", false))
			.collect();
		let md = export_messages_markdown("busy", Id(1), &many);
		assert!(md.truncated);
		assert_eq!(md.exported_count, MAX_EXPORT_MESSAGES);
		assert!(md.content.len() <= MAX_EXPORT_BYTES);

		let js = export_messages_json("busy", Id(1), &many);
		assert!(js.truncated);
		assert_eq!(js.exported_count, MAX_EXPORT_MESSAGES);
		assert!(js.content.len() <= MAX_EXPORT_BYTES);
		assert!(js.content.contains("\"truncated\": true"));
		assert!(js.content.contains("\"exported_count\": 1000"));
		assert!(js.content.ends_with("\n  ]\n}\n"));

		// Large payloads exceeding 2 MiB -> truncated strictly under 2 MiB with closed JSON.
		let huge_body = "A".repeat(4_000);
		let big: Vec<Message> = (1..=700_u64)
			.map(|i| synthetic_message(1_200_000_000_000_000_000 + i, "User", &huge_body, false))
			.collect();
		let big_md = export_messages_markdown("huge", Id(2), &big);
		assert!(big_md.truncated);
		assert!(big_md.exported_count < big.len());
		assert!(big_md.content.len() <= MAX_EXPORT_BYTES);

		let big_js = export_messages_json("huge", Id(2), &big);
		assert!(big_js.truncated);
		assert!(big_js.exported_count < big.len());
		assert!(big_js.content.len() <= MAX_EXPORT_BYTES);
		assert!(big_js.content.contains("\"truncated\": true"));
		assert!(
			big_js
				.content
				.contains(&format!("\"exported_count\": {}", big_js.exported_count))
		);
		assert!(big_js.content.ends_with("\n  ]\n}\n"));
	}
}
