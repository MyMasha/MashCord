use mashcord_extension_sdk::{
	AppInvocation, AppOutput, AppSnapshot, Element, HostEffect, serde_json,
};
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write;

const MAX_TEXT_BYTES: usize = 4096;

#[derive(Serialize)]
struct AuditReport {
	active_guild_id: Option<String>,
	active_channel: Option<ChannelEntry>,
	guilds_count: usize,
	guilds_truncated: bool,
	guilds: Vec<GuildEntry>,
	channels_count: usize,
	channels_truncated: bool,
	channels_by_kind: BTreeMap<u8, usize>,
	channels: Vec<ChannelEntry>,
	roles_count: usize,
	roles_truncated: bool,
	roles: Vec<RoleEntry>,
	sampled_members_count: usize,
	members_truncated: bool,
	channel_metadata: Option<MetadataEntry>,
}

#[derive(Serialize)]
struct GuildEntry {
	id: String,
	name: String,
}

#[derive(Serialize)]
struct ChannelEntry {
	id: String,
	name: String,
	kind: u8,
	guild_id: Option<String>,
}

#[derive(Serialize)]
struct RoleEntry {
	id: String,
	name: String,
	position: i32,
	color_hex: String,
}

#[derive(Serialize)]
struct MetadataEntry {
	channel_id: String,
	guild_id: String,
	topic: Option<String>,
	slowmode_seconds: Option<u32>,
	nsfw: Option<bool>,
	granted_permissions: Vec<String>,
}

fn channel_kind_label(kind: u8) -> &'static str {
	match kind {
		0 => "text",
		1 => "dm",
		2 => "voice",
		3 => "group_dm",
		4 => "category",
		5 => "announcement",
		10..=12 => "thread",
		13 => "stage",
		15 => "forum",
		16 => "media",
		_ => "other",
	}
}

fn build_report(app: &AppSnapshot) -> AuditReport {
	let active_channel = app
		.context
		.as_ref()
		.and_then(|ctx| ctx.channel.as_ref())
		.map(|ch| ChannelEntry {
			id: ch.id.clone(),
			name: ch.name.clone(),
			kind: ch.kind,
			guild_id: ch.guild_id.clone(),
		});

	let active_guild_id = app
		.channel_metadata
		.as_ref()
		.map(|m| m.guild_id.clone())
		.or_else(|| app.member_details.as_ref().map(|m| m.guild_id.clone()))
		.or_else(|| active_channel.as_ref().and_then(|c| c.guild_id.clone()));

	let (guilds, guilds_truncated) = match app.guilds.as_ref() {
		Some(dir) => (
			dir.items
				.iter()
				.map(|g| GuildEntry {
					id: g.id.clone(),
					name: g.name.clone(),
				})
				.collect::<Vec<_>>(),
			dir.truncated,
		),
		None => (Vec::new(), false),
	};

	let mut channels_by_kind = BTreeMap::new();
	let (channels, channels_truncated) = match app.channels.as_ref() {
		Some(dir) => {
			let items = dir
				.items
				.iter()
				.map(|c| {
					*channels_by_kind.entry(c.kind).or_insert(0) += 1;
					ChannelEntry {
						id: c.id.clone(),
						name: c.name.clone(),
						kind: c.kind,
						guild_id: c.guild_id.clone(),
					}
				})
				.collect::<Vec<_>>();
			(items, dir.truncated)
		}
		None => (Vec::new(), false),
	};

	let (roles, roles_truncated, sampled_members_count, members_truncated) =
		match app.member_details.as_ref() {
			Some(md) => {
				let mut roles = md
					.roles
					.as_ref()
					.map(|list| {
						list.iter()
							.map(|r| RoleEntry {
								id: r.id.clone(),
								name: r.name.clone(),
								position: r.position,
								color_hex: format!("#{:06x}", r.color & 0x00ff_ffff),
							})
							.collect::<Vec<_>>()
					})
					.unwrap_or_default();
				roles.sort_by(|a, b| {
					b.position
						.cmp(&a.position)
						.then_with(|| a.name.cmp(&b.name))
				});
				(roles, md.roles_truncated, md.items.len(), md.truncated)
			}
			None => (Vec::new(), false, 0, false),
		};

	let channel_metadata = app.channel_metadata.as_ref().map(|meta| {
		let granted_permissions = meta
			.permissions
			.iter()
			.filter_map(|(perm, allowed)| {
				if *allowed == Some(true) {
					serde_json::to_string(perm)
						.ok()
						.map(|s| s.trim_matches('"').to_owned())
				} else {
					None
				}
			})
			.collect::<Vec<_>>();
		MetadataEntry {
			channel_id: meta.channel_id.clone(),
			guild_id: meta.guild_id.clone(),
			topic: meta.topic.clone(),
			slowmode_seconds: meta.slowmode_seconds,
			nsfw: meta.nsfw,
			granted_permissions,
		}
	});

	AuditReport {
		active_guild_id,
		active_channel,
		guilds_count: guilds.len(),
		guilds_truncated,
		guilds,
		channels_count: channels.len(),
		channels_truncated,
		channels_by_kind,
		channels,
		roles_count: roles.len(),
		roles_truncated,
		roles,
		sampled_members_count,
		members_truncated,
		channel_metadata,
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

fn format_markdown(report: &AuditReport) -> String {
	let mut out = String::new();
	out.push_str("# Guild Audit Summary\n\n");
	if let Some(guild_id) = &report.active_guild_id {
		let name = report
			.guilds
			.iter()
			.find(|g| &g.id == guild_id)
			.map(|g| g.name.as_str())
			.unwrap_or("Unknown");
		let _ = writeln!(out, "- Active guild: **{name}** (`{guild_id}`)");
	}
	if let Some(ch) = &report.active_channel {
		let _ = writeln!(
			out,
			"- Active channel: **#{}** (`{}`, {})",
			ch.name,
			ch.id,
			channel_kind_label(ch.kind)
		);
	}
	let _ = writeln!(
		out,
		"- Guilds loaded: {}{}",
		report.guilds_count,
		if report.guilds_truncated {
			" (truncated)"
		} else {
			""
		}
	);
	let _ = writeln!(
		out,
		"- Channels loaded: {}{}",
		report.channels_count,
		if report.channels_truncated {
			" (truncated)"
		} else {
			""
		}
	);
	let _ = writeln!(
		out,
		"- Roles loaded: {}{}",
		report.roles_count,
		if report.roles_truncated {
			" (truncated)"
		} else {
			""
		}
	);
	let _ = writeln!(
		out,
		"- Sampled members: {}{}",
		report.sampled_members_count,
		if report.members_truncated {
			" (truncated)"
		} else {
			""
		}
	);

	if !report.channels_by_kind.is_empty() {
		out.push_str("\n## Channels by kind\n");
		for (kind, count) in &report.channels_by_kind {
			let _ = writeln!(out, "- {}: {count}", channel_kind_label(*kind));
		}
	}

	if !report.roles.is_empty() {
		out.push_str("\n## Roles (top 15)\n");
		for role in report.roles.iter().take(15) {
			let _ = writeln!(
				out,
				"- `{}` **{}** (pos {}, `{}`)",
				role.color_hex, role.name, role.position, role.id
			);
		}
	}

	if let Some(meta) = &report.channel_metadata {
		out.push_str("\n## Active channel metadata\n");
		if let Some(topic) = &meta.topic {
			let _ = writeln!(out, "- Topic: {topic}");
		}
		if let Some(slowmode) = meta.slowmode_seconds {
			let _ = writeln!(out, "- Slowmode: {slowmode}s");
		}
		if let Some(nsfw) = meta.nsfw {
			let _ = writeln!(out, "- NSFW: {nsfw}");
		}
		let _ = writeln!(
			out,
			"- Granted permissions sampled: {}",
			meta.granted_permissions.len()
		);
	}

	truncate_utf8(out.trim_end(), MAX_TEXT_BYTES).to_owned()
}

fn format_json(report: &AuditReport) -> String {
	match serde_json::to_string_pretty(report) {
		Ok(text) => truncate_utf8(&text, MAX_TEXT_BYTES).to_owned(),
		Err(_) => "{\"error\":\"failed to serialize audit report\"}".to_owned(),
	}
}

fn handle(input: AppInvocation) -> AppOutput {
	let Some(app) = input.app.as_ref() else {
		return AppOutput {
			output: mashcord_extension_sdk::Output {
				panel: vec![
					Element::Heading {
						text: "Guild Audit Export".to_owned(),
					},
					Element::Text {
						text: "No app snapshot was supplied. Grant guild/channel/member directory capabilities to export an audit report.".to_owned(),
					},
				],
				..Default::default()
			},
			effects: Vec::new(),
		};
	};

	let format = match input.invocation.action.as_str() {
		"export-json" => "json",
		"export-markdown" => "markdown",
		_ => match input.invocation.value("format") {
			Some("json") => "json",
			_ => "markdown",
		},
	};

	let report = build_report(app);
	let rendered = if format == "json" {
		format_json(&report)
	} else {
		format_markdown(&report)
	};

	let mut effects = Vec::new();
	let status = if input.invocation.action == "copy-export" {
		effects.push(HostEffect::CopyText {
			text: rendered.clone(),
		});
		format!("Proposed copying {format} report to clipboard (max 4,096 bytes).")
	} else {
		format!("Rendered {format} summary from loaded host snapshot.")
	};

	AppOutput {
		output: mashcord_extension_sdk::Output {
			panel: vec![
				Element::Heading {
					text: "Guild Audit Export".to_owned(),
				},
				Element::Text { text: status },
				Element::Select {
					id: "format".to_owned(),
					label: "Export format".to_owned(),
					options: vec!["markdown".to_owned(), "json".to_owned()],
					value: format.to_owned(),
				},
				Element::Row {
					children: vec![
						Element::Button {
							id: "export-markdown".to_owned(),
							label: "Markdown".to_owned(),
						},
						Element::Button {
							id: "export-json".to_owned(),
							label: "JSON".to_owned(),
						},
						Element::Button {
							id: "copy-export".to_owned(),
							label: "Copy".to_owned(),
						},
					],
				},
				Element::Separator,
				Element::Text { text: rendered },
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
	use mashcord_extension_sdk::{
		AppContextSnapshot, ChannelDirectorySnapshot, ChannelSnapshot, GuildDirectorySnapshot,
		GuildSnapshot, MemberDetailsSnapshot, MemberRoleSnapshot, dispatch_typed, serde_json,
	};

	fn sample_app() -> AppSnapshot {
		AppSnapshot {
			context: Some(AppContextSnapshot {
				connected: true,
				user: None,
				channel: Some(ChannelSnapshot {
					id: "10".to_owned(),
					guild_id: Some("1".to_owned()),
					name: "general".to_owned(),
					kind: 0,
				}),
			}),
			guilds: Some(GuildDirectorySnapshot {
				items: vec![GuildSnapshot {
					id: "1".to_owned(),
					name: "MashCord Lab".to_owned(),
					icon: None,
				}],
				truncated: false,
			}),
			channels: Some(ChannelDirectorySnapshot {
				items: vec![
					ChannelSnapshot {
						id: "10".to_owned(),
						guild_id: Some("1".to_owned()),
						name: "general".to_owned(),
						kind: 0,
					},
					ChannelSnapshot {
						id: "20".to_owned(),
						guild_id: Some("1".to_owned()),
						name: "voice-lobby".to_owned(),
						kind: 2,
					},
				],
				truncated: true,
			}),
			member_details: Some(MemberDetailsSnapshot {
				channel_id: "10".to_owned(),
				guild_id: "1".to_owned(),
				items: Vec::new(),
				truncated: false,
				roles: Some(vec![MemberRoleSnapshot {
					id: "99".to_owned(),
					name: "Admin".to_owned(),
					color: 0xff5500,
					position: 10,
				}]),
				roles_truncated: false,
			}),
			..Default::default()
		}
	}

	#[test]
	fn exports_markdown_json_and_copy() {
		let md_in = serde_json::json!({
			"action": "export-markdown",
			"app": sample_app()
		});
		let md_out: AppOutput = serde_json::from_slice(
			&dispatch_typed(&serde_json::to_vec(&md_in).unwrap(), handle).unwrap(),
		)
		.unwrap();
		let md_text = md_out
			.output
			.panel
			.iter()
			.filter_map(|e| match e {
				Element::Text { text } => Some(text.as_str()),
				_ => None,
			})
			.next_back()
			.unwrap();
		assert!(md_text.contains("# Guild Audit Summary"));
		assert!(md_text.contains("MashCord Lab"));
		assert!(md_text.contains("Admin"));

		let json_in = serde_json::json!({
			"action": "copy-export",
			"values": { "format": "json" },
			"app": sample_app()
		});
		let json_out: AppOutput = serde_json::from_slice(
			&dispatch_typed(&serde_json::to_vec(&json_in).unwrap(), handle).unwrap(),
		)
		.unwrap();
		assert_eq!(json_out.effects.len(), 1);
		match &json_out.effects[0] {
			HostEffect::CopyText { text } => {
				let parsed: serde_json::Value = serde_json::from_str(text).unwrap();
				assert_eq!(parsed["guilds_count"], 1);
				assert_eq!(parsed["channels_count"], 2);
				assert_eq!(parsed["roles"][0]["name"], "Admin");
			}
			_ => panic!("expected CopyText"),
		}
	}
}
