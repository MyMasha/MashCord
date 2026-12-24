//! Bounded, read-only extension data snapshots over already-loaded client state:
//! loaded forum/thread posts, guild member details, and rich message content summaries.
use super::{
	fresh_readable_channel, is_public_message, name, push, push_with_storage, single_line, text,
	thread_parent_id,
};
use client_core::State;
use extensions::*;
use model::{Freshness, MemberSlot};

/// Loaded thread metadata only; no discovery, requests, or tags absent from core state.
pub fn forum_snapshot(state: &State) -> Option<ForumDataSnapshot> {
	let selected = fresh_readable_channel(state, true)?;
	let current = state.channel(selected)?;
	let guild = current.guild?;
	let parent = state.channel(thread_parent_id(current)?)?;
	if parent.guild != Some(guild)
		|| !matches!(parent.kind, 0 | 5 | 15 | 16)
		|| !state.can_view(parent.id)
		|| !state.can_read_history(parent.id)
	{
		return None;
	}
	let archive = state
		.archives
		.as_ref()
		.filter(|view| {
			view.parent == parent.id
				&& view.guild == guild
				&& !view.loading
				&& view.error.is_none()
				&& state.can_archive(parent.id, view.kind)
		})
		.and_then(|view| view.page.as_ref());
	let mut group = ForumDataSnapshot {
		channel_id: selected.0.to_string(),
		guild_id: guild.0.to_string(),
		parent_id: parent.id.0.to_string(),
		posts: Vec::new(),
		truncated: state.posts.parent != Some(parent.id)
			|| state.posts.loading
			|| state.posts.more
			|| state.posts.error.is_some()
			|| archive.is_some_and(|page| page.next.is_some()),
	};
	let mut budget = MAX_FORUM_DATA_BYTES - 512;
	for post in state.channels.iter().filter(|post| {
		post.guild == Some(guild)
			&& post.parent_id == Some(parent.id)
			&& matches!(post.kind, 10..=12)
			&& state.can_view(post.id)
			&& state.can_read_history(post.id)
	}) {
		let id = post.id.0.to_string();
		if group.posts.iter().any(|known| known.id == id) {
			continue;
		}
		let details = state.post_details(post.id);
		let archived =
			archive.is_some_and(|page| page.threads.iter().any(|thread| thread.id == post.id));
		let item = ForumPostSnapshot {
			id,
			name: name(&post.name),
			kind: post.kind,
			message_count: post.message_count,
			owner_id: details
				.and_then(|details| details.owner)
				.filter(|id| id.0 != 0)
				.map(|id| id.0.to_string()),
			archived: details
				.map(|details| details.archived)
				.or(archived.then_some(true)),
			locked: details.map(|details| details.locked),
			pinned: details.map(|details| details.pinned),
			followed: details.map(|details| details.followed),
		};
		if !push(&mut group.posts, item, &mut budget, MAX_FORUM_POSTS) {
			group.truncated = true;
			break;
		}
	}
	group.validate().ok()?;
	Some(group)
}

/// Read-only metadata from the selected, readable guild's loaded member pane.
pub fn member_details_snapshot(state: &State) -> Option<MemberDetailsSnapshot> {
	let channel = fresh_readable_channel(state, false)?;
	let guild = state.channel(channel)?.guild?;
	let members = state.members.as_ref().filter(|m| {
		m.channel == channel && m.guild == Some(guild) && m.freshness == Freshness::Fresh
	})?;
	let catalog = state.guild_roles(guild);
	let mut group = MemberDetailsSnapshot {
		channel_id: channel.0.to_string(),
		guild_id: guild.0.to_string(),
		items: Vec::new(),
		truncated: false,
		roles: catalog.map(|_| Vec::new()),
		roles_truncated: false,
	};
	// Reserve fixed group keys and vector/scalar overhead; push counts each item's wire and storage bytes.
	let mut budget = MAX_MEMBER_DETAILS_BYTES - 512;
	let mut role_budget = budget.min(2048);
	if let (Some(source), Some(roles)) = (catalog, &mut group.roles) {
		for role in source.iter().filter(|r| r.id.0 != 0) {
			let id = role.id.0.to_string();
			if roles.iter().any(|r| r.id == id) {
				continue;
			}
			let before = role_budget;
			if !push(
				roles,
				MemberRoleSnapshot {
					id,
					name: name(&role.name),
					color: role.color & 0xffffff,
					position: role.position,
				},
				&mut role_budget,
				MAX_MEMBER_ROLE_CATALOG,
			) {
				group.roles_truncated = true;
				break;
			}
			budget -= before - role_budget;
		}
	}
	for member in members
		.slots
		.iter()
		.flatten()
		.filter_map(|slot| match slot {
			MemberSlot::Person(m) => Some(m),
			_ => None,
		})
		.filter(|m| m.user.id.0 != 0)
	{
		let id = member.user.id.0.to_string();
		if group.items.iter().any(|m| m.user.id == id) {
			continue;
		}
		let loaded = state
			.profile
			.as_ref()
			.filter(|p| {
				p.user == member.user.id
					&& p.guild == Some(guild)
					&& !p.loading && p.error.is_none()
			})
			.and_then(|p| p.data.as_ref())
			.filter(|p| p.user.id == member.user.id && !p.limited);
		let profile = loaded
			.and_then(|p| p.guild.as_ref())
			.filter(|p| p.guild == guild)
			.map(|p| MemberProfileSnapshot {
				nick: p.nick.as_deref().map(name),
				avatar: p
					.avatar
					.as_ref()
					.filter(|h| model::valid_avatar_hash(h))
					.cloned(),
				bio: text(&p.bio, 1024),
				pronouns: single_line(&p.pronouns, 256),
				joined_at: p.joined_at.as_deref().map(|v| single_line(v, 64)),
			});
		let nick = member.nick.as_deref().map(name);
		let display_name = nick
			.clone()
			.or_else(|| loaded.and_then(|p| p.global_name.as_deref()).map(name))
			.unwrap_or_else(|| name(&member.user.name));
		let mut role_ids = Vec::new();
		let mut roles_truncated = false;
		for role in member.roles.iter().filter(|r| r.0 != 0) {
			let id = role.0.to_string();
			if role_ids.contains(&id) {
				continue;
			}
			if role_ids.len() == MAX_MEMBER_DETAIL_ROLES {
				roles_truncated = true;
				break;
			}
			role_ids.push(id);
		}
		let item = MemberDetailSnapshot {
			user: UserSnapshot {
				id,
				name: name(&member.user.name),
			},
			nick,
			display_name,
			role_ids,
			roles_truncated,
			profile,
		};
		let nested_storage = item.role_ids.capacity() * std::mem::size_of::<String>();
		if !push_with_storage(
			&mut group.items,
			item,
			&mut budget,
			nested_storage,
			MAX_MEMBER_DETAILS,
		) {
			group.truncated = true;
			break;
		}
	}
	group.truncated |= members.total > group.items.len() as u64;
	group.validate().ok()?;
	Some(group)
}

fn embed_summary(source: &model::Embed) -> EmbedSummarySnapshot {
	let mut result = EmbedSummarySnapshot {
		kind: text(&source.kind, 32),
		title: source.title.as_deref().map(|s| text(s, 256)),
		description: source.description.as_deref().map(|s| text(s, 512)),
		author: source.author.as_ref().map(|a| text(&a.name, 128)),
		footer: source.footer.as_ref().map(|f| text(&f.text, 256)),
		color: source.color.map(|c| c & 0xffffff),
		fields: Vec::new(),
		fields_truncated: false,
		has_image: source.image.is_some(),
		has_thumbnail: source.thumbnail.is_some(),
		has_video: source.video.is_some(),
		limited: source.limited,
	};
	result.limited |= source.kind.len() > 32
		|| source.title.as_ref().is_some_and(|s| s.len() > 256)
		|| source.description.as_ref().is_some_and(|s| s.len() > 512)
		|| source.author.as_ref().is_some_and(|a| a.name.len() > 128)
		|| source.footer.as_ref().is_some_and(|f| f.text.len() > 256);
	let mut budget = 768;
	for field in &source.fields {
		result.limited |= field.name.len() > 128 || field.value.len() > 256;
		if !push(
			&mut result.fields,
			EmbedFieldSnapshot {
				name: text(&field.name, 128),
				value: text(&field.value, 256),
				inline: field.inline,
			},
			&mut budget,
			MAX_MESSAGE_EMBED_FIELDS,
		) {
			result.fields_truncated = true;
			break;
		}
	}
	result
}

fn message_summary(message: &model::Message) -> RichMessageSnapshot {
	let mut result = RichMessageSnapshot {
		id: message.id.0.to_string(),
		embeds: Vec::new(),
		embeds_truncated: false,
		embeds_suppressed: message.embeds_suppressed,
		stickers: Vec::new(),
		stickers_truncated: false,
		reference: (message.reply_to.is_some_and(|id| id.0 != 0)
			|| message.reply_deleted
			|| message.forwarded)
			.then(|| MessageReferenceSnapshot {
				message_id: message
					.reply_to
					.filter(|id| id.0 != 0)
					.map(|id| id.0.to_string()),
				deleted: message.reply_deleted,
				forwarded: message.forwarded,
			}),
		poll: if message.extra_content.poll {
			PollAvailability::Unsupported
		} else {
			PollAvailability::Absent
		},
	};
	let mut budget = 2 * 1024;
	for sticker in &message.sticker_items {
		if sticker.id.0 == 0 {
			result.stickers_truncated = true;
			continue;
		}
		let id = sticker.id.0.to_string();
		if result.stickers.iter().any(|s| s.id == id) {
			continue;
		}
		if !push(
			&mut result.stickers,
			MessageStickerSnapshot {
				id,
				name: name(&sticker.name),
				format_type: sticker.format_type,
			},
			&mut budget,
			MAX_CONTENT_STICKERS,
		) {
			result.stickers_truncated = true;
			break;
		}
	}
	result.stickers_truncated |= message.extra_content.stickers
		|| (message.extra_content.sticker_items && message.sticker_items.is_empty());
	for embed in &message.embeds {
		let value = embed_summary(embed);
		let storage = value.fields.capacity() * std::mem::size_of::<EmbedFieldSnapshot>();
		if !push_with_storage(
			&mut result.embeds,
			value,
			&mut budget,
			storage,
			MAX_MESSAGE_EMBEDS,
		) {
			result.embeds_truncated = true;
			break;
		}
	}
	result
}

/// Bounded summaries of already-loaded rich messages; no media fetches or raw service payloads.
pub fn message_content_snapshot(state: &State) -> Option<MessageContentSnapshot> {
	let channel = fresh_readable_channel(state, false)?;
	if !state.channel(channel)?.supports_text() {
		return None;
	}
	let mut result = MessageContentSnapshot {
		channel_id: channel.0.to_string(),
		items: Vec::new(),
		truncated: state.history_before.is_some()
			|| state.history_after.is_some()
			|| !state.older_exhausted,
	};
	let mut budget = MAX_MESSAGE_CONTENT_BYTES - 512;
	for message in state.timeline.iter().rev().filter(|m| {
		m.channel == channel && m.id.0 != 0 && m.author.id.0 != 0 && is_public_message(m)
	}) {
		let item = message_summary(message);
		let storage = item.embeds.capacity() * std::mem::size_of::<EmbedSummarySnapshot>()
			+ item.stickers.capacity() * std::mem::size_of::<MessageStickerSnapshot>()
			+ item
				.embeds
				.iter()
				.map(|e| e.fields.capacity() * std::mem::size_of::<EmbedFieldSnapshot>())
				.sum::<usize>();
		if !push_with_storage(
			&mut result.items,
			item,
			&mut budget,
			storage,
			MAX_RICH_MESSAGES,
		) {
			result.truncated = true;
			break;
		}
	}
	result.items.reverse();
	result.validate().ok()?;
	Some(result)
}

#[cfg(test)]
mod tests {
	use super::*;
	use model::Id;

	#[test]
	fn forum_data_contains_only_loaded_readable_children_and_known_flags() {
		let mut state = test_support::demo_state();
		let parent = state.channel(state.selected.unwrap()).unwrap().clone();
		state
			.channels
			.retain(|post| post.parent_id != Some(parent.id) || !matches!(post.kind, 10..=12));
		state.permissions.clear_cache();
		for id in 1000..1012 {
			let mut post = parent.clone();
			post.id = Id(id);
			post.parent_id = Some(parent.id);
			post.kind = 11;
			post.name = "Synthetic post".into();
			state.channels.push(post);
		}
		let first = state
			.channels
			.iter()
			.find(|post| post.id == Id(1000))
			.unwrap()
			.clone();
		let mut not_resident = first.clone();
		not_resident.id = Id(9000);
		state.archives = Some(client_core::archives::View {
			parent: parent.id,
			guild: parent.guild.unwrap(),
			kind: model::archives::Kind::Public,
			before: None,
			request: 1,
			loading: false,
			error: None,
			page: Some(model::archives::Page {
				threads: vec![first, not_resident],
				next: None,
			}),
		});
		let group = forum_snapshot(&state).unwrap();
		assert_eq!(group.posts.len(), MAX_FORUM_POSTS);
		assert!(group.truncated);
		assert_eq!(group.posts[0].archived, Some(true));
		assert!(
			group
				.posts
				.iter()
				.all(|post| post.followed.is_none() && post.locked.is_none())
		);
		assert!(group.posts.iter().all(|post| post.id != "9000"));
		assert!(serde_json::to_vec(&group).unwrap().len() <= MAX_FORUM_DATA_BYTES);
		state
			.channels
			.iter_mut()
			.find(|post| post.id == Id(1000))
			.unwrap()
			.guild = Some(Id(999));
		state.permissions.clear_cache();
		assert!(
			forum_snapshot(&state)
				.unwrap()
				.posts
				.iter()
				.all(|post| post.id != "1000")
		);
	}

	#[test]
	fn member_details_are_current_scoped_and_byte_bounded() {
		let mut state = test_support::demo_state();
		let channel = state.selected.unwrap();
		let guild = state.channel(channel).unwrap().guild.unwrap();
		let user = state.user.clone().unwrap();
		state.members = Some(model::MemberList {
			guild: Some(guild),
			channel,
			request: state.member_request,
			start: 0,
			slots: (1..=30)
				.map(|id| {
					Some(MemberSlot::Person(model::Member {
						user: model::User {
							id: model::Id(id + 9000),
							..user.clone()
						},
						nick: Some("Nick".repeat(80)),
						roles: (1..=40).map(model::Id).collect(),
						status: None,
						custom_status: None,
						clients: model::ClientPlatforms::default(),
						activities: vec![],
					}))
				})
				.collect(),
			total: 30,
			lazy: true,
			freshness: Freshness::Fresh,
			groups: vec![],
			ranges: vec![],
		});
		let value = member_details_snapshot(&state).unwrap();
		assert!(value.truncated);
		assert!(value.items.len() <= MAX_MEMBER_DETAILS);
		assert!(
			value
				.items
				.iter()
				.all(|m| m.role_ids.len() <= MAX_MEMBER_DETAIL_ROLES
					&& m.roles_truncated
					&& m.profile.is_none())
		);
		assert!(serde_json::to_vec(&value).unwrap().len() <= MAX_MEMBER_DETAILS_BYTES);
		value.validate().unwrap();

		let member = match state.members.as_ref().unwrap().slots[0].as_ref().unwrap() {
			MemberSlot::Person(m) => m.user.clone(),
			_ => unreachable!(),
		};
		state.profile = Some(client_core::profile::ProfileView {
			user: member.id,
			guild: Some(guild),
			request: state.profile_request,
			loading: false,
			error: None,
			data: Some(model::UserProfile {
				user: member,
				username: "User".into(),
				global_name: Some("Display".into()),
				banner: None,
				accent_color: None,
				bio: String::new(),
				pronouns: String::new(),
				badges: vec![],
				connections: vec![],
				mutual_guilds: vec![],
				mutual_friends: vec![],
				guild: Some(model::GuildProfile {
					guild,
					roles: vec![],
					nick: Some("Server nick".into()),
					avatar: None,
					banner: None,
					bio: "Server bio".into(),
					pronouns: "they/them".into(),
					joined_at: Some("2026-01-01T00:00:00Z".into()),
					theme_colors: None,
				}),
				theme_colors: None,
				clan: None,
				board: None,
				effect_sku: None,
				frame_sku: None,
				effect: None,
				frame: None,
				badge_catalog: None,
				private: false,
				limited: false,
			}),
		});
		assert_eq!(
			member_details_snapshot(&state).unwrap().items[0]
				.profile
				.as_ref()
				.unwrap()
				.bio,
			"Server bio"
		);
		let package = parse_package(include_bytes!(
			"../../../../examples/extensions/packages/guild-inspector.mashcord-extension"
		))
		.unwrap();
		let invocation = Invocation {
			action: "show".into(),
			app: Some(Box::new(AppSnapshot {
				member_details: member_details_snapshot(&state),
				..Default::default()
			})),
			..Default::default()
		};
		let output = invoke(&package, &invocation)
			.expect("packaged Guild Inspector must accept the collected member metadata within existing sandbox limits");
		output.validate(&package.manifest, &invocation).unwrap();
		assert!(!output.panel.is_empty() && output.effects.is_empty());
		state.profile.as_mut().unwrap().guild = Some(model::Id(999));
		assert!(
			member_details_snapshot(&state).unwrap().items[0]
				.profile
				.is_none()
		);
		state.members.as_mut().unwrap().guild = Some(model::Id(999));
		assert!(member_details_snapshot(&state).is_none());
		state.members.as_mut().unwrap().guild = Some(guild);
		state.freshness = Freshness::Stale;
		assert!(member_details_snapshot(&state).is_none());
	}

	#[test]
	fn rich_summaries_are_bounded_and_omit_media_payloads() {
		let mut state = test_support::demo_state();
		let channel = state.selected.unwrap();
		let mut message = test_support::message(90000, channel);
		message.reply_to = Some(model::Id(89999));
		message.extra_content.poll = true;
		message.embeds = vec![
			model::Embed {
				kind: "rich".into(),
				title: Some("Title".into()),
				description: Some("description".repeat(200)),
				url: Some("PRIVATE_URL".into()),
				image: Some(model::EmbedMedia {
					url: Some("PRIVATE_IMAGE".into()),
					..Default::default()
				}),
				fields: vec![
					model::EmbedField {
						name: "Field".into(),
						value: "Value".into(),
						inline: false
					};
					6
				],
				..Default::default()
			};
			5
		];
		message.sticker_items = vec![model::Sticker {
			id: model::Id(77),
			name: "Wave".into(),
			description: "PRIVATE_STICKER_DESCRIPTION".into(),
			tags: "PRIVATE_TAG".into(),
			format_type: 1,
			guild_id: None,
			pack_id: None,
			available: true,
		}];
		let item = message_summary(&message);
		assert_eq!(item.poll, PollAvailability::Unsupported);
		assert!(item.embeds_truncated);
		assert!(item.embeds.iter().all(|e| e.limited && e.fields_truncated));
		assert_eq!(
			item.reference.as_ref().unwrap().message_id.as_deref(),
			Some("89999")
		);
		assert!(!serde_json::to_string(&item).unwrap().contains("PRIVATE_"));
		state
			.timeline
			.insert(message.clone(), false, false)
			.unwrap();
		message.id = model::Id(90001);
		message.ephemeral = true;
		state.timeline.insert(message, false, false).unwrap();
		let value = message_content_snapshot(&state).unwrap();
		assert!(value.items.iter().any(|m| m.id == "90000"));
		assert!(!value.items.iter().any(|m| m.id == "90001"));
		assert!(serde_json::to_vec(&value).unwrap().len() <= MAX_MESSAGE_CONTENT_BYTES);
		value.validate().unwrap();
	}
}
