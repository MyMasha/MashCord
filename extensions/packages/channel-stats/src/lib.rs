use mashcord_extension_sdk::{AppInvocation, AppOutput, Element, HostEffect, TimelineSnapshot};
use std::collections::BTreeMap;
use std::fmt::Write;

const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;
const MS_PER_HOUR: u64 = 3_600_000;
const MAX_TEXT_BYTES: usize = 4096;

struct Stats {
	channel_label: String,
	message_count: usize,
	truncated: bool,
	avg_chars: f64,
	total_chars: usize,
	link_count: usize,
	messages_with_links: usize,
	attachment_count: u64,
	messages_with_attachments: usize,
	edited_count: usize,
	top_authors: Vec<(String, usize)>,
	hour_buckets: [usize; 24],
	snowflake_count: usize,
}

fn snowflake_utc_hour(id: &str) -> Option<usize> {
	let value = id.parse::<u64>().ok()?;
	// Reject tiny synthetic numbers that are not real Discord snowflakes (> 0 timestamp bits).
	if value < (1_u64 << 22) {
		return None;
	}
	let ts_ms = (value >> 22).checked_add(DISCORD_EPOCH_MS)?;
	Some(((ts_ms / MS_PER_HOUR) % 24) as usize)
}

fn count_links(content: &str) -> usize {
	content
		.split_whitespace()
		.filter(|tok| {
			let clean = tok.trim_matches(|c: char| matches!(c, '(' | ')' | '<' | '>' | '[' | ']'));
			clean.starts_with("https://") || clean.starts_with("http://")
		})
		.count()
}

fn compute_stats(channel_label: String, timeline: &TimelineSnapshot) -> Stats {
	let mut authors: BTreeMap<String, (String, usize)> = BTreeMap::new();
	let mut total_chars = 0_usize;
	let mut link_count = 0_usize;
	let mut messages_with_links = 0_usize;
	let mut attachment_count = 0_u64;
	let mut messages_with_attachments = 0_usize;
	let mut edited_count = 0_usize;
	let mut hour_buckets = [0_usize; 24];
	let mut snowflake_count = 0_usize;

	for msg in &timeline.messages {
		let entry = authors
			.entry(msg.author.id.clone())
			.or_insert_with(|| (msg.author.name.clone(), 0));
		entry.1 += 1;

		total_chars = total_chars.saturating_add(msg.content.chars().count());
		let links = count_links(&msg.content);
		if links > 0 {
			link_count = link_count.saturating_add(links);
			messages_with_links += 1;
		}
		if msg.attachment_count > 0 {
			attachment_count = attachment_count.saturating_add(u64::from(msg.attachment_count));
			messages_with_attachments += 1;
		}
		if msg.edited {
			edited_count += 1;
		}
		if let Some(hour) = snowflake_utc_hour(&msg.id) {
			hour_buckets[hour] += 1;
			snowflake_count += 1;
		}
	}

	let mut top_authors: Vec<(String, usize)> = authors.into_values().collect();
	top_authors.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
	top_authors.truncate(5);

	let message_count = timeline.messages.len();
	let avg_chars = if message_count == 0 {
		0.0
	} else {
		total_chars as f64 / message_count as f64
	};

	Stats {
		channel_label,
		message_count,
		truncated: timeline.truncated,
		avg_chars,
		total_chars,
		link_count,
		messages_with_links,
		attachment_count,
		messages_with_attachments,
		edited_count,
		top_authors,
		hour_buckets,
		snowflake_count,
	}
}

fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
	if text.len() <= max_bytes {
		return text;
	}
	let mut end = max_bytes;
	while !text.is_char_boundary(end) {
		end -= 1;
	}
	&text[..end]
}

fn format_report(stats: &Stats) -> String {
	let mut out = String::new();
	let _ = writeln!(out, "Channel: {}", stats.channel_label);
	let _ = writeln!(
		out,
		"Messages analyzed: {}{}",
		stats.message_count,
		if stats.truncated {
			" (loaded window truncated)"
		} else {
			""
		}
	);
	let _ = writeln!(
		out,
		"Average length: {:.1} chars ({} total chars)",
		stats.avg_chars, stats.total_chars
	);
	let _ = writeln!(
		out,
		"Links: {} across {} msg(s) | Media attachments: {} across {} msg(s) | Edited: {}",
		stats.link_count,
		stats.messages_with_links,
		stats.attachment_count,
		stats.messages_with_attachments,
		stats.edited_count
	);

	out.push_str("\nTop authors:\n");
	if stats.top_authors.is_empty() {
		out.push_str("- none\n");
	} else {
		for (idx, (name, count)) in stats.top_authors.iter().enumerate() {
			let pct = if stats.message_count > 0 {
				(*count as f64 / stats.message_count as f64) * 100.0
			} else {
				0.0
			};
			let _ = writeln!(
				out,
				"{}. {} — {} msg(s) ({:.0}%)",
				idx + 1,
				name,
				count,
				pct
			);
		}
	}

	out.push_str("\nActive hours (UTC, from snowflake IDs):\n");
	if stats.snowflake_count == 0 {
		out.push_str("- No snowflake timestamps available in loaded messages.\n");
	} else {
		let mut active: Vec<(usize, usize)> = stats
			.hour_buckets
			.iter()
			.copied()
			.enumerate()
			.filter(|&(_, count)| count > 0)
			.collect();
		active.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
		for (hour, count) in active.into_iter().take(6) {
			let _ = writeln!(out, "- {hour:02}:00 UTC: {count} msg(s)");
		}
	}
	truncate_utf8(out.trim_end(), MAX_TEXT_BYTES).to_owned()
}

fn handle(input: AppInvocation) -> AppOutput {
	let channel_label = input
		.app
		.as_ref()
		.and_then(|app| app.context.as_ref())
		.and_then(|ctx| ctx.channel.as_ref())
		.map(|ch| format!("#{} ({})", ch.name, ch.id));

	let Some(timeline) = input.app.as_ref().and_then(|app| app.timeline.as_ref()) else {
		return AppOutput {
			output: mashcord_extension_sdk::Output {
				panel: vec![
					Element::Heading {
						text: "Channel Stats".to_owned(),
					},
					Element::Text {
						text: "No timeline snapshot was provided. Open a channel and grant timeline access to compute stats from loaded messages.".to_owned(),
					},
				],
				..Default::default()
			},
			effects: Vec::new(),
		};
	};

	let label = channel_label.unwrap_or_else(|| format!("channel {}", timeline.channel_id));
	let stats = compute_stats(label, timeline);
	let report = format_report(&stats);

	let mut effects = Vec::new();
	let status = if input.invocation.action == "copy-stats" {
		effects.push(HostEffect::CopyText {
			text: report.clone(),
		});
		"Proposed copying channel stats summary to the clipboard."
	} else {
		"Computed from the host-provided loaded message window only."
	};

	AppOutput {
		output: mashcord_extension_sdk::Output {
			panel: vec![
				Element::Heading {
					text: "Channel Stats".to_owned(),
				},
				Element::Text {
					text: status.to_owned(),
				},
				Element::Separator,
				Element::Text { text: report },
				Element::Button {
					id: "copy-stats".to_owned(),
					label: "Copy stats summary".to_owned(),
				},
			],
			..Default::default()
		},
		effects,
	}
}

mashcord_extension_sdk::export!(handle);

#[cfg(test)]
mod tests {
	use super::*;
	use mashcord_extension_sdk::{MessageSnapshot, UserSnapshot, dispatch_typed, serde_json};

	#[test]
	fn computes_stats_and_snowflake_hours() {
		// 1234567890123456512 >> 22 = 294343898316 ms after Discord epoch
		let timeline = TimelineSnapshot {
			channel_id: "100".to_owned(),
			truncated: true,
			messages: vec![
				MessageSnapshot {
					id: "1234567890123456512".to_owned(),
					author: UserSnapshot {
						id: "1".to_owned(),
						name: "Alice".to_owned(),
					},
					content: "check https://example.com now".to_owned(),
					attachment_count: 2,
					edited: true,
				},
				MessageSnapshot {
					id: "1234567890123456513".to_owned(),
					author: UserSnapshot {
						id: "1".to_owned(),
						name: "Alice".to_owned(),
					},
					content: "hello".to_owned(),
					attachment_count: 0,
					edited: false,
				},
				MessageSnapshot {
					id: "42".to_owned(),
					author: UserSnapshot {
						id: "2".to_owned(),
						name: "Bob".to_owned(),
					},
					content: "http://test.local (https://foo.bar)".to_owned(),
					attachment_count: 1,
					edited: false,
				},
			],
		};
		let stats = compute_stats("#general (100)".to_owned(), &timeline);
		assert_eq!(stats.message_count, 3);
		assert_eq!(stats.link_count, 3);
		assert_eq!(stats.messages_with_links, 2);
		assert_eq!(stats.attachment_count, 3);
		assert_eq!(stats.edited_count, 1);
		assert_eq!(stats.top_authors[0], ("Alice".to_owned(), 2));
		assert_eq!(stats.snowflake_count, 2);
		assert!(snowflake_utc_hour("42").is_none());

		let payload = serde_json::json!({
			"action": "copy-stats",
			"app": { "timeline": timeline }
		});
		let out: AppOutput = serde_json::from_slice(
			&dispatch_typed(&serde_json::to_vec(&payload).unwrap(), handle).unwrap(),
		)
		.unwrap();
		assert_eq!(out.effects.len(), 1);
		assert!(matches!(out.effects[0], HostEffect::CopyText { .. }));
	}
}
