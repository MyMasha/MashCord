//! Bounded on-demand server administration data; absent metadata stays unknown.
use crate::{CustomEmoji, Id, User, permissions};

pub const PAGE_SIZE: usize = 100;
pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_IMAGE_BYTES: usize = 256 * 1024;
pub const MAX_IMAGE_URI: usize = 24 + 4 * MAX_IMAGE_BYTES.div_ceil(3);
pub const MAX_STICKER_FILE_BYTES: usize = 512 * 1024;
pub const MEMBER_CHANNEL_FEATURE: &str = "ENABLED_MODERATION_EXPERIENCE_FOR_NON_COMMUNITY";
/// Discord's longest member timeout, 28 days.
pub const MAX_TIMEOUT_SECONDS: u32 = 28 * 86_400;
/// A ban deletes at most the member's last seven days of messages.
pub const MAX_BAN_DELETE_SECONDS: u32 = 7 * 86_400;
/// Bounded maximum bans accepted per guild bans response page.
pub const MAX_BANS_PAGE: usize = 200;
/// Documented Discord `X-Audit-Log-Reason` character limit.
pub const MAX_AUDIT_LOG_REASON_CHARS: usize = 512;
/// Encoded `X-Audit-Log-Reason` header cap in bytes.
pub const MAX_AUDIT_LOG_REASON_BYTES: usize = 512;
#[derive(Clone, PartialEq, Eq)]
pub struct Ban {
	pub user: User,
	pub reason: Option<String>,
}
#[derive(Clone, PartialEq, Eq)]
pub struct Bans {
	pub guild: Id,
	pub items: Vec<Ban>,
}
#[derive(Clone)]
pub struct Emoji {
	pub emoji: CustomEmoji,
	pub uploader: Option<User>,
}
#[derive(Clone, Default)]
pub struct Emojis {
	pub items: Vec<Emoji>,
	pub static_limit: Option<usize>,
	pub animated_limit: Option<usize>,
}
#[derive(Clone)]
pub struct Sticker {
	pub sticker: crate::Sticker,
	pub uploader: Option<User>,
}
#[derive(Clone, Default)]
pub struct Stickers {
	pub items: Vec<Sticker>,
	pub limit: Option<usize>,
}
#[derive(Clone)]
pub struct Member {
	pub user: User,
	pub nick: Option<String>,
	pub roles: Vec<Id>,
	pub joined_at: Option<i128>,
	pub join_source: Option<u8>,
	pub invite_code: Option<String>,
	pub flags: Option<u64>,
	pub unusual_dm_until: Option<i128>,
	pub timeout_until: Option<i128>,
}
#[derive(Clone)]
pub struct Role {
	pub role: permissions::Role,
	pub managed: bool,
}
#[derive(Clone, Default)]
pub struct Members {
	pub items: Vec<Member>,
	pub roles: Vec<Role>,
	pub total: u64,
	pub next: Option<Cursor>,
	pub features: Vec<String>,
	pub show_in_channel_list: Option<bool>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cursor {
	pub user: Id,
	pub joined_at: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Query {
	pub search: String,
	pub sort: u8,
	pub recent: bool,
	pub after: Option<Cursor>,
}
impl Default for Query {
	fn default() -> Self {
		Self {
			search: String::new(),
			sort: 1,
			recent: false,
			after: None,
		}
	}
}
impl Query {
	pub fn valid(&self) -> bool {
		self.search.capacity() <= 400
			&& self.search.chars().count() <= 100
			&& !self.search.chars().any(char::is_control)
			&& (1..=4).contains(&self.sort)
			&& self
				.after
				.is_none_or(|cursor| cursor.user.0 != 0 && cursor.joined_at >= 0)
	}
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VoiceChange {
	Move(Option<Id>),
	Mute(bool),
	Deafen(bool),
}
#[derive(Clone)]
pub enum Action {
	Voice {
		user: Id,
		channel: Id,
		change: VoiceChange,
	},
	AuditLog(crate::server_audit_log::Query),
	Integrations(crate::server_integrations::Action),
	Invites(crate::server_invites::Action),
	Roles(crate::server_roles::Action),
	LoadBans,
	LoadEmojis,
	CreateEmoji {
		name: String,
		image: String,
	},
	RenameEmoji {
		id: Id,
		name: String,
	},
	DeleteEmoji {
		id: Id,
	},
	LoadStickers,
	CreateSticker {
		name: String,
		description: String,
		tags: String,
		filename: String,
		content_type: String,
		file: Vec<u8>,
	},
	EditSticker {
		id: Id,
		name: String,
		description: String,
		tags: String,
	},
	DeleteSticker {
		id: Id,
	},
	LoadMembers(Query),
	SetRole {
		user: Id,
		role: Id,
		assigned: bool,
	},
	SetNickname {
		user: Id,
		nick: String,
	},
	Kick {
		user: Id,
	},
	/// Also deletes the member's messages from the last `delete_seconds`.
	Ban {
		user: Id,
		delete_seconds: u32,
		reason: Option<String>,
	},
	/// Bans any user ID from the Server Bans management tab (may not be a loaded member).
	BanById {
		user: Id,
		delete_seconds: u32,
		reason: Option<String>,
	},
	/// Removes an existing server ban, with an optional audit log reason.
	Unban {
		user: Id,
		reason: Option<String>,
	},
	/// Times the member out for `seconds` from request admission; `None` removes it.
	Timeout {
		user: Id,
		seconds: Option<u32>,
	},
	Prune {
		days: u8,
		execute: bool,
	},
	ShowMembers {
		enabled: bool,
	},
}
impl Action {
	pub fn write(&self) -> bool {
		if let Self::Integrations(action) = self {
			return action.write();
		}
		if let Self::Invites(action) = self {
			return action.write();
		}
		if let Self::Roles(action) = self {
			return action.write();
		}
		!matches!(
			self,
			Self::AuditLog(_)
				| Self::LoadBans
				| Self::LoadEmojis
				| Self::LoadStickers
				| Self::LoadMembers(_)
				| Self::Prune { execute: false, .. }
		)
	}
	pub fn sticker(&self) -> bool {
		matches!(
			self,
			Self::LoadStickers
				| Self::CreateSticker { .. }
				| Self::EditSticker { .. }
				| Self::DeleteSticker { .. }
		)
	}
	pub fn emoji(&self) -> bool {
		matches!(
			self,
			Self::LoadEmojis
				| Self::CreateEmoji { .. }
				| Self::RenameEmoji { .. }
				| Self::DeleteEmoji { .. }
		)
	}
	pub fn valid(&self) -> bool {
		match self {
			Self::Voice {
				user,
				channel,
				change,
			} => {
				user.0 != 0
					&& channel.0 != 0
					&& !matches!(change, VoiceChange::Move(Some(to)) if to.0 == 0 || to == channel)
			}
			Self::Roles(action) => action.valid(),
			Self::Invites(action) => action.valid(),
			Self::Integrations(action) => action.valid(),
			Self::AuditLog(query) => query.valid(),
			Self::CreateEmoji { name, image } => {
				name.capacity() <= 128
					&& valid_emoji_name(name)
					&& image.capacity() <= MAX_IMAGE_URI
					&& (crate::validation::valid_base64_data_uri(
						image,
						"data:image/png;base64,",
						MAX_IMAGE_URI,
					) || crate::validation::valid_base64_data_uri(
						image,
						"data:image/gif;base64,",
						MAX_IMAGE_URI,
					))
			}
			Self::RenameEmoji { id, name } => {
				id.0 != 0 && name.capacity() <= 128 && valid_emoji_name(name)
			}
			Self::DeleteEmoji { id } => id.0 != 0,
			Self::CreateSticker {
				name,
				description,
				tags,
				filename,
				content_type,
				file,
			} => {
				name.capacity() <= 120
					&& description.capacity() <= 400
					&& tags.capacity() <= 800
					&& valid_sticker_fields(name, description, tags)
					&& filename.capacity() <= 128
					&& (1..=128).contains(&filename.len())
					&& filename.bytes().all(|byte| {
						byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-')
					}) && content_type.capacity() <= 32
					&& filename.rsplit_once('.').is_some_and(|(stem, ext)| {
						!stem.is_empty()
							&& !stem.bytes().all(|byte| byte == b'.')
							&& matches!(
								(content_type.as_str(), ext),
								("image/png", "png")
									| ("image/gif", "gif") | ("application/json", "json")
							)
					}) && !file.is_empty()
					&& file.len() <= MAX_STICKER_FILE_BYTES
					&& file.capacity() <= MAX_STICKER_FILE_BYTES
			}
			Self::EditSticker {
				id,
				name,
				description,
				tags,
			} => {
				id.0 != 0
					&& name.capacity() <= 120
					&& description.capacity() <= 400
					&& tags.capacity() <= 800
					&& valid_sticker_fields(name, description, tags)
			}
			Self::DeleteSticker { id } => id.0 != 0,
			Self::LoadMembers(query) => query.valid(),
			Self::SetRole { user, role, .. } => user.0 != 0 && role.0 != 0,
			Self::SetNickname { user, nick } => {
				user.is_valid()
					&& nick.capacity() <= 128
					&& crate::validation::valid_text_chars(nick, 32, false)
			}
			Self::Kick { user } => user.0 != 0,
			Self::Ban {
				user,
				delete_seconds,
				reason,
			}
			| Self::BanById {
				user,
				delete_seconds,
				reason,
			} => {
				user.0 != 0
					&& *delete_seconds <= MAX_BAN_DELETE_SECONDS
					&& reason.as_ref().is_none_or(|reason| {
						reason.capacity() <= MAX_AUDIT_LOG_REASON_CHARS * 4
							&& valid_audit_reason(reason)
					})
			}
			Self::Unban { user, reason } => {
				user.0 != 0
					&& reason.as_ref().is_none_or(|reason| {
						reason.capacity() <= MAX_AUDIT_LOG_REASON_CHARS * 4
							&& valid_audit_reason(reason)
					})
			}
			Self::Timeout { user, seconds } => {
				user.0 != 0
					&& seconds.is_none_or(|seconds| (1..=MAX_TIMEOUT_SECONDS).contains(&seconds))
			}
			Self::Prune { days, .. } => (1..=30).contains(days),
			_ => true,
		}
	}
}
pub enum Result {
	VoiceUpdated(Id),
	WebhookUrl(crate::server_integrations::WebhookUrl),
	AuditLog(crate::server_audit_log::Page),
	Integrations(crate::server_integrations::Snapshot),
	Invites(crate::server_invites::Snapshot),
	Roles(crate::server_roles::Result),
	Bans(Bans),
	Unbanned(Id),
	Emojis(Emojis),
	Stickers(Stickers),
	Members(Members),
	Member(Member),
	/// The member was removed by a kick or a ban.
	Kicked(Id),
	Pruned(Option<u64>),
	ChannelList(bool),
}
pub fn valid_audit_reason(reason: &str) -> bool {
	crate::validation::valid_text_chars(reason, MAX_AUDIT_LOG_REASON_CHARS, false)
}
pub fn valid_emoji_name(name: &str) -> bool {
	(2..=32).contains(&name.len())
		&& name
			.bytes()
			.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
}
pub fn valid_sticker_fields(name: &str, description: &str, tags: &str) -> bool {
	(2..=30).contains(&name.chars().count())
		&& !name.chars().any(char::is_control)
		&& (description.is_empty() || (2..=100).contains(&description.chars().count()))
		&& !description.chars().any(char::is_control)
		&& (1..=200).contains(&tags.chars().count())
		&& !tags.chars().any(char::is_control)
}
impl Ban {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.user.heap_bytes()
			+ crate::validation::opt_str_capacity(&self.reason)
	}
	pub fn valid(&self) -> bool {
		self.user.id.is_valid()
			&& self.user.heap_bytes() <= 1024
			&& self.reason.as_deref().is_none_or(|reason| {
				reason.chars().count() <= MAX_AUDIT_LOG_REASON_CHARS
					&& reason.len() <= MAX_AUDIT_LOG_REASON_CHARS * 4
			}) && self.bytes() <= 4096
	}
}
impl Bans {
	pub fn bytes(&self) -> usize {
		self.items.iter().map(Ban::bytes).sum::<usize>()
			+ crate::validation::vec_spare_bytes(&self.items)
	}
	pub fn valid(&self) -> bool {
		self.guild.is_valid()
			&& self.items.len() <= MAX_BANS_PAGE
			&& self.bytes() <= MAX_BYTES
			&& self.items.iter().all(Ban::valid)
			&& crate::validation::all_unique_by(&self.items, |ban| ban.user.id)
	}
}
impl Member {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.user.heap_bytes()
			+ crate::validation::opt_str_capacity(&self.nick)
			+ self.roles.capacity() * size_of::<Id>()
			+ crate::validation::opt_str_capacity(&self.invite_code)
	}
	pub fn valid(&self) -> bool {
		self.user.id.0 != 0
			&& self.user.heap_bytes() <= 1024
			&& self.roles.len() <= permissions::MAX_MEMBER_ROLES
			&& self.roles.iter().all(|id| id.0 != 0)
			&& self.nick.as_ref().is_none_or(|nick| nick.len() <= 128)
			&& self
				.invite_code
				.as_ref()
				.is_none_or(|value| value.len() <= 128)
			&& [self.joined_at, self.unusual_dm_until, self.timeout_until]
				.into_iter()
				.all(|value| value.is_none_or(|value| (0..=i128::from(i64::MAX)).contains(&value)))
			&& self.bytes() <= 8192
	}
}
impl Result {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ match self {
				Self::AuditLog(page) => page.bytes(),
				Self::WebhookUrl(url) => url.bytes(),
				Self::Integrations(snapshot) => snapshot.bytes(),
				Self::Roles(result) => result.bytes(),
				Self::Invites(snapshot) => snapshot.bytes(),
				Self::Bans(page) => page.bytes(),
				Self::Emojis(page) => {
					page.items.capacity() * size_of::<Emoji>()
						+ page
							.items
							.iter()
							.map(|row| {
								row.emoji.heap_bytes()
									+ row.uploader.as_ref().map_or(0, User::heap_bytes)
							})
							.sum::<usize>()
				}
				Self::Stickers(page) => {
					page.items.capacity() * size_of::<Sticker>()
						+ page
							.items
							.iter()
							.map(|row| {
								row.sticker.heap_bytes()
									+ row.uploader.as_ref().map_or(0, User::heap_bytes)
							})
							.sum::<usize>()
				}
				Self::Members(page) => page.bytes(),
				Self::Member(member) => member.bytes(),
				_ => 0,
			}
	}
	pub fn valid(&self) -> bool {
		self.bytes() <= MAX_BYTES
			&& match self {
				Self::AuditLog(page) => page.valid_response(),
				Self::Integrations(snapshot) => snapshot.valid(),
				Self::Roles(result) => result.valid(),
				Self::Invites(snapshot) => snapshot.valid(),
				Self::Bans(page) => page.valid(),
				Self::Emojis(page) => {
					page.items.len() <= crate::MAX_GUILD_EMOJIS
						&& page.items.capacity() * size_of::<CustomEmoji>()
							+ page
								.items
								.iter()
								.map(|row| row.emoji.heap_bytes())
								.sum::<usize>() <= crate::MAX_GUILD_EMOJI_BYTES
						&& page.items.iter().all(|row| {
							row.emoji.valid()
								&& row
									.uploader
									.as_ref()
									.is_none_or(|user| user.id.0 != 0 && user.heap_bytes() <= 1024)
						}) && crate::validation::all_unique_by(&page.items, |row| row.emoji.id)
				}
				Self::Stickers(page) => {
					page.items.len() <= crate::MAX_GUILD_STICKERS
						&& page
							.limit
							.is_none_or(|limit| limit <= crate::MAX_GUILD_STICKERS)
						&& crate::validation::vec_spare_bytes(&page.items)
							+ page
								.items
								.iter()
								.map(|row| row.sticker.heap_bytes() + size_of::<crate::Sticker>())
								.sum::<usize>() <= crate::MAX_STICKER_BYTES
						&& page.items.iter().all(|row| {
							row.sticker.valid()
								&& row.sticker.guild_id.is_some()
								&& row.sticker.pack_id.is_none()
								&& matches!(row.sticker.format_type, 1..=4)
								&& row.uploader.as_ref().is_none_or(|user| {
									user.id.is_valid() && user.heap_bytes() <= 1024
								})
						}) && crate::validation::all_unique_by(&page.items, |row| row.sticker.id)
				}
				Self::Members(page) => page.valid(),
				Self::Member(member) => member.valid(),
				Self::Kicked(id) | Self::Unbanned(id) | Self::VoiceUpdated(id) => id.is_valid(),
				_ => true,
			}
	}
}

impl Members {
	pub fn bytes(&self) -> usize {
		self.items.iter().map(Member::bytes).sum::<usize>()
			+ crate::validation::vec_spare_bytes(&self.items)
			+ self.roles.capacity() * size_of::<Role>()
			+ self
				.roles
				.iter()
				.map(|role| role.role.name.capacity())
				.sum::<usize>()
			+ self.features.capacity() * size_of::<String>()
			+ self.features.iter().map(String::capacity).sum::<usize>()
	}
	pub fn valid(&self) -> bool {
		self.bytes() <= MAX_BYTES
			&& self.items.len() <= PAGE_SIZE
			&& self.items.iter().all(Member::valid)
			&& crate::validation::all_unique_by(&self.items, |member| member.user.id)
			&& self.roles.len() <= permissions::MAX_ROLES
			&& self
				.roles
				.iter()
				.all(|role| role.role.id.is_valid() && role.role.name.len() <= 400)
			&& crate::validation::all_unique_by(&self.roles, |role| role.role.id)
			&& self.features.len() <= 256
			&& self.features.iter().all(|value| value.len() <= 128)
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn create_emoji_rejects_empty_and_non_base64_image_uris() {
		assert!(
			Action::CreateEmoji {
				name: "wave".into(),
				image: "data:image/png;base64,iVBORw0KGgo=".into(),
			}
			.valid()
		);
		assert!(
			Action::CreateEmoji {
				name: "wave".into(),
				image: "data:image/gif;base64,R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw=="
					.into(),
			}
			.valid()
		);
		for bad in [
			"data:image/png;base64,",
			"data:image/gif;base64,",
			"data:image/png;base64,bad!",
			"data:image/gif;base64,a b",
		] {
			assert!(
				!Action::CreateEmoji {
					name: "wave".into(),
					image: bad.into(),
				}
				.valid(),
				"{bad}"
			);
		}
	}

	#[test]
	fn create_sticker_rejects_missing_dot_or_empty_stem_filenames() {
		let sticker = |filename: &str, content_type: &str| Action::CreateSticker {
			name: "wave".into(),
			description: "friendly wave".into(),
			tags: "wave".into(),
			filename: filename.into(),
			content_type: content_type.into(),
			file: vec![1, 2, 3, 4],
		};
		for (filename, content_type) in [
			("wave.png", "image/png"),
			("wave.gif", "image/gif"),
			("wave.json", "application/json"),
		] {
			assert!(sticker(filename, content_type).valid(), "{filename}");
		}
		for (filename, content_type) in [
			("png", "image/png"),
			(".png", "image/png"),
			("gif", "image/gif"),
			(".gif", "image/gif"),
			("json", "application/json"),
			(".json", "application/json"),
		] {
			assert!(!sticker(filename, content_type).valid(), "{filename}");
		}
	}

	fn user(id: u64) -> User {
		User {
			kind: crate::AccountKind::Human,
			webhook: false,
			id: Id(id),
			name: format!("user_{id}"),
			avatar: None,
			discriminator: 0,
			primary_guild: None,
			cosmetics: None,
		}
	}

	fn emoji_row(id: u64) -> Emoji {
		Emoji {
			emoji: CustomEmoji {
				id: Id(id),
				name: format!("emoji_{id}"),
				animated: false,
				available: true,
				managed: false,
				roles: Some(Vec::new()),
			},
			uploader: None,
		}
	}

	#[test]
	fn ban_and_unban_actions_reject_oversized_reason_capacity() {
		assert!(
			Action::Ban {
				user: Id(1),
				delete_seconds: 0,
				reason: Some("spam".into()),
			}
			.valid()
		);
		assert!(
			!Action::Ban {
				user: Id(1),
				delete_seconds: 0,
				reason: Some(String::with_capacity(1_000_000)),
			}
			.valid()
		);
		assert!(
			!Action::BanById {
				user: Id(1),
				delete_seconds: 0,
				reason: Some(String::with_capacity(1_000_000)),
			}
			.valid()
		);
		assert!(
			!Action::Unban {
				user: Id(1),
				reason: Some(String::with_capacity(1_000_000)),
			}
			.valid()
		);
	}

	#[test]
	fn bans_and_emojis_reject_duplicate_ids() {
		let valid_bans = Bans {
			guild: Id(1),
			items: vec![
				Ban {
					user: user(10),
					reason: None,
				},
				Ban {
					user: user(11),
					reason: None,
				},
			],
		};
		assert!(valid_bans.valid());
		let dup_bans = Bans {
			guild: Id(1),
			items: vec![
				Ban {
					user: user(10),
					reason: None,
				},
				Ban {
					user: user(10),
					reason: None,
				},
			],
		};
		assert!(!dup_bans.valid());

		let valid_emojis = Result::Emojis(Emojis {
			items: vec![emoji_row(10), emoji_row(11)],
			static_limit: None,
			animated_limit: None,
		});
		assert!(valid_emojis.valid());
		let dup_emojis = Result::Emojis(Emojis {
			items: vec![emoji_row(10), emoji_row(10)],
			static_limit: None,
			animated_limit: None,
		});
		assert!(!dup_emojis.valid());
	}

	#[test]
	fn stickers_result_counts_spare_item_capacity_against_sticker_budget() {
		let capacity = crate::MAX_STICKER_BYTES / size_of::<crate::Sticker>() + 1;
		let result = Result::Stickers(Stickers {
			items: Vec::with_capacity(capacity),
			limit: None,
		});
		assert!(result.bytes() <= MAX_BYTES);
		assert!(!result.valid());
	}
}
