//! Bounded per-account workspace snapshot for instant Frame-1 startup hydration.
//!
//! Stores only non-secret workspace structure (user identity, servers, visible channels,
//! DMs, last selection, and compact recent-channel previews). Credentials and session tokens
//! are never stored here.
use super::{LocalStore, Result, StoreError};
use model::{Id, User};
use rusqlite::{OptionalExtension, params};
use std::{collections::BTreeSet, fmt};

/// Hard ceiling for serialized workspace snapshot JSON per account (2 MiB).
pub const MAX_WORKSPACE_SNAPSHOT_BYTES: usize = 2 * 1024 * 1024;
/// Maximum number of guilds retained in a workspace snapshot.
pub const MAX_SNAPSHOT_GUILDS: usize = 256;
/// Maximum number of channels retained per guild in a workspace snapshot.
pub const MAX_SNAPSHOT_CHANNELS_PER_GUILD: usize = 1024;
/// Maximum total channels (guild + DM) retained in a workspace snapshot.
pub const MAX_SNAPSHOT_TOTAL_CHANNELS: usize = 8192;
/// Maximum number of private channels (DMs / group DMs) retained in a workspace snapshot.
pub const MAX_SNAPSHOT_PRIVATE_CHANNELS: usize = 512;
/// Maximum recipients retained on any snapshotted DM / group DM.
pub const MAX_SNAPSHOT_RECIPIENTS_PER_DM: usize = 64;
/// Maximum recent active channel previews retained in a workspace snapshot.
pub const MAX_SNAPSHOT_RECENT_CHANNELS: usize = 64;
/// Maximum UTF-8 byte length of a preview author name.
pub const MAX_SNAPSHOT_NAME_BYTES: usize = 128;
/// Maximum UTF-8 byte length of a preview message excerpt.
pub const MAX_SNAPSHOT_PREVIEW_BYTES: usize = 256;
/// Format version for forward-compatible snapshot validation.
pub const WORKSPACE_SNAPSHOT_VERSION: u8 = 1;

fn default_snapshot_version() -> u8 {
	WORKSPACE_SNAPSHOT_VERSION
}

fn valid_snapshot_user(user: &User) -> bool {
	user.id.0 != 0
		&& !user.name.is_empty()
		&& user.name.len() <= 512
		&& user.avatar.as_deref().is_none_or(model::valid_avatar_hash)
}

/// Compact channel entry persisted inside [`WorkspaceSnapshot`].
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SnapshotChannel {
	pub id: Id,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub parent_id: Option<Id>,
	pub kind: u8,
	#[serde(default)]
	pub position: i32,
	pub name: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub icon: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub last_message: Option<Id>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub recipients: Vec<User>,
	#[serde(default)]
	pub nsfw: bool,
}

impl fmt::Debug for SnapshotChannel {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("SnapshotChannel")
			.field("id", &self.id)
			.field("kind", &self.kind)
			.field("position", &self.position)
			.field("recipients_len", &self.recipients.len())
			.finish_non_exhaustive()
	}
}

impl SnapshotChannel {
	pub fn is_valid(&self) -> bool {
		self.id.0 != 0
			&& self.parent_id.is_none_or(|id| id.0 != 0)
			&& self.last_message.is_none_or(|id| id.0 != 0)
			&& self.name.len() <= 512
			&& self.icon.as_deref().is_none_or(model::valid_avatar_hash)
			&& self.recipients.len() <= MAX_SNAPSHOT_RECIPIENTS_PER_DM
			&& self.recipients.iter().all(valid_snapshot_user)
	}
}

/// Compact guild entry (with its visible channels) persisted inside [`WorkspaceSnapshot`].
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SnapshotGuild {
	pub id: Id,
	pub name: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub icon: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub banner: Option<String>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub channels: Vec<SnapshotChannel>,
}

impl fmt::Debug for SnapshotGuild {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("SnapshotGuild")
			.field("id", &self.id)
			.field("channels_len", &self.channels.len())
			.finish_non_exhaustive()
	}
}

impl SnapshotGuild {
	pub fn is_valid(&self) -> bool {
		self.id.0 != 0
			&& self.name.len() <= 512
			&& self.icon.as_deref().is_none_or(model::valid_avatar_hash)
			&& self.banner.as_deref().is_none_or(model::valid_avatar_hash)
			&& self.channels.len() <= MAX_SNAPSHOT_CHANNELS_PER_GUILD
			&& self.channels.iter().all(SnapshotChannel::is_valid)
	}
}

/// Compact preview metadata for a recently active channel.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SnapshotChannelPreview {
	pub channel_id: Id,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub last_message_id: Option<Id>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub author_name: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub excerpt: Option<String>,
}

impl fmt::Debug for SnapshotChannelPreview {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("SnapshotChannelPreview")
			.field("channel_id", &self.channel_id)
			.field("last_message_id", &self.last_message_id)
			.finish_non_exhaustive()
	}
}

impl SnapshotChannelPreview {
	pub fn is_valid(&self) -> bool {
		self.channel_id.0 != 0
			&& self.last_message_id.is_none_or(|id| id.0 != 0)
			&& self
				.author_name
				.as_deref()
				.is_none_or(|name| name.len() <= MAX_SNAPSHOT_NAME_BYTES)
			&& self
				.excerpt
				.as_deref()
				.is_none_or(|text| text.len() <= MAX_SNAPSHOT_PREVIEW_BYTES)
	}
}

/// Account-scoped workspace structure cached locally for zero-splash startup rendering.
///
/// Strictly excludes tokens, credentials, cookies, and private keys.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WorkspaceSnapshot {
	#[serde(default = "default_snapshot_version")]
	pub version: u8,
	pub current_user: User,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub guilds: Vec<SnapshotGuild>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub private_channels: Vec<SnapshotChannel>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub last_selected_guild: Option<Id>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub last_selected_channel: Option<Id>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub recent_channels: Vec<SnapshotChannelPreview>,
}

impl fmt::Debug for WorkspaceSnapshot {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.debug_struct("WorkspaceSnapshot")
			.field("version", &self.version)
			.field("user_id", &self.current_user.id)
			.field("guilds_len", &self.guilds.len())
			.field("private_channels_len", &self.private_channels.len())
			.field("last_selected_guild", &self.last_selected_guild)
			.field("last_selected_channel", &self.last_selected_channel)
			.field("recent_channels_len", &self.recent_channels.len())
			.finish()
	}
}

impl WorkspaceSnapshot {
	pub fn is_valid(&self) -> bool {
		if self.version != WORKSPACE_SNAPSHOT_VERSION
			|| !valid_snapshot_user(&self.current_user)
			|| self.guilds.len() > MAX_SNAPSHOT_GUILDS
			|| self.private_channels.len() > MAX_SNAPSHOT_PRIVATE_CHANNELS
			|| self.recent_channels.len() > MAX_SNAPSHOT_RECENT_CHANNELS
			|| self.last_selected_guild.is_some_and(|id| id.0 == 0)
			|| self.last_selected_channel.is_some_and(|id| id.0 == 0)
		{
			return false;
		}
		let mut guild_ids = BTreeSet::new();
		let mut channel_ids = BTreeSet::new();
		let mut total_channels: usize = 0;
		for guild in &self.guilds {
			if !guild.is_valid() || !guild_ids.insert(guild.id) {
				return false;
			}
			total_channels = total_channels.saturating_add(guild.channels.len());
			if total_channels > MAX_SNAPSHOT_TOTAL_CHANNELS {
				return false;
			}
			for channel in &guild.channels {
				if !channel_ids.insert(channel.id) {
					return false;
				}
			}
		}
		total_channels = total_channels.saturating_add(self.private_channels.len());
		if total_channels > MAX_SNAPSHOT_TOTAL_CHANNELS {
			return false;
		}
		for channel in &self.private_channels {
			if !channel.is_valid() || !channel_ids.insert(channel.id) {
				return false;
			}
		}
		if self
			.last_selected_guild
			.is_some_and(|guild| !guild_ids.contains(&guild))
		{
			return false;
		}
		let mut preview_ids = BTreeSet::new();
		self.recent_channels
			.iter()
			.all(|preview| preview.is_valid() && preview_ids.insert(preview.channel_id))
	}
}

impl LocalStore {
	/// Persists a bounded workspace snapshot for `account` (strictly `<= 2 MiB` serialized JSON).
	pub fn save_workspace_snapshot(
		&mut self,
		account: Id,
		snapshot: &WorkspaceSnapshot,
	) -> Result<()> {
		if account.0 == 0 || snapshot.current_user.id != account || !snapshot.is_valid() {
			return Err(StoreError::Capacity);
		}
		let serialized = serde_json::to_string(snapshot).map_err(|_| StoreError::Incompatible)?;
		if serialized.len() > MAX_WORKSPACE_SNAPSHOT_BYTES {
			return Err(StoreError::Capacity);
		}
		let account_key = account.to_string();
		let transaction = self.0.transaction()?;
		transaction.execute(
			"INSERT INTO workspace_snapshot(account,value,updated_at)
             VALUES(?1,?2,MAX(unixepoch('subsec')*1000,(SELECT IFNULL(MAX(updated_at),0)+1 FROM workspace_snapshot)))
             ON CONFLICT(account) DO UPDATE SET value=excluded.value, updated_at=excluded.updated_at",
			params![account_key, serialized],
		)?;
		// Keep at most MAX_SAVED_ACCOUNTS workspace snapshots on disk (oldest updated_at pruned).
		transaction.execute(
			"DELETE FROM workspace_snapshot WHERE account NOT IN (
                SELECT account FROM workspace_snapshot ORDER BY updated_at DESC, account LIMIT ?1
             )",
			params![model::MAX_SAVED_ACCOUNTS as i64],
		)?;
		transaction.commit()?;
		Ok(())
	}

	/// Loads the cached workspace snapshot for `account`, returning `Ok(None)` when absent.
	pub fn load_workspace_snapshot(&self, account: Id) -> Result<Option<WorkspaceSnapshot>> {
		if account.0 == 0 {
			return Ok(None);
		}
		let stored: Option<Option<String>> = self
			.0
			.query_row(
				"SELECT CASE WHEN typeof(value)='text' AND length(CAST(value AS BLOB))<=2097152 THEN value ELSE NULL END
                 FROM workspace_snapshot WHERE account=?1",
				[account.to_string()],
				|row| row.get(0),
			)
			.optional()?;
		match stored {
			None => Ok(None),
			Some(None) => Err(StoreError::Incompatible),
			Some(Some(raw)) => {
				let snapshot: WorkspaceSnapshot =
					serde_json::from_str(&raw).map_err(|_| StoreError::Incompatible)?;
				if snapshot.current_user.id != account || !snapshot.is_valid() {
					return Err(StoreError::Incompatible);
				}
				Ok(Some(snapshot))
			}
		}
	}

	/// Deletes any cached workspace snapshot for `account`.
	pub fn delete_workspace_snapshot(&self, account: Id) -> Result<()> {
		if account.0 == 0 {
			return Ok(());
		}
		self.0.execute(
			"DELETE FROM workspace_snapshot WHERE account=?1",
			[account.to_string()],
		)?;
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use rusqlite::Connection;

	fn sample_user(id: u64, name: &str) -> User {
		User {
			kind: model::AccountKind::Human,
			webhook: false,
			id: Id(id),
			name: name.into(),
			avatar: Some("0123456789abcdef0123456789abcdef".into()),
			discriminator: 0,
			primary_guild: None,
			cosmetics: None,
		}
	}

	fn sample_snapshot(account: u64) -> WorkspaceSnapshot {
		WorkspaceSnapshot {
			version: WORKSPACE_SNAPSHOT_VERSION,
			current_user: sample_user(account, "SyntheticUser"),
			guilds: vec![SnapshotGuild {
				id: Id(100),
				name: "Synthetic Guild".into(),
				icon: Some("abcdef0123456789abcdef0123456789".into()),
				banner: None,
				channels: vec![
					SnapshotChannel {
						id: Id(101),
						parent_id: None,
						kind: 4,
						position: 0,
						name: "Text Channels".into(),
						icon: None,
						last_message: None,
						recipients: Vec::new(),
						nsfw: false,
					},
					SnapshotChannel {
						id: Id(102),
						parent_id: Some(Id(101)),
						kind: 0,
						position: 1,
						name: "general".into(),
						icon: None,
						last_message: Some(Id(9001)),
						recipients: Vec::new(),
						nsfw: false,
					},
				],
			}],
			private_channels: vec![SnapshotChannel {
				id: Id(201),
				parent_id: None,
				kind: 1,
				position: 0,
				name: String::new(),
				icon: None,
				last_message: Some(Id(9002)),
				recipients: vec![sample_user(55, "Friend")],
				nsfw: false,
			}],
			last_selected_guild: Some(Id(100)),
			last_selected_channel: Some(Id(102)),
			recent_channels: vec![SnapshotChannelPreview {
				channel_id: Id(102),
				last_message_id: Some(Id(9001)),
				author_name: Some("Friend".into()),
				excerpt: Some("Hello from cached workspace".into()),
			}],
		}
	}

	#[test]
	fn workspace_snapshot_round_trip_enforces_2mib_cap_and_purges_on_forget() {
		let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		let account_a = Id(42);
		let account_b = Id(99);
		assert_eq!(store.load_workspace_snapshot(account_a).unwrap(), None);

		// Round-trip save and load preserves full compact structure and isolates accounts.
		let snap_a = sample_snapshot(account_a.0);
		let snap_b = sample_snapshot(account_b.0);
		store.save_workspace_snapshot(account_a, &snap_a).unwrap();
		store.save_workspace_snapshot(account_b, &snap_b).unwrap();
		assert_eq!(
			store.load_workspace_snapshot(account_a).unwrap(),
			Some(snap_a.clone())
		);
		assert_eq!(
			store.load_workspace_snapshot(account_b).unwrap(),
			Some(snap_b.clone())
		);

		// Account mismatch is rejected.
		assert_eq!(
			store.save_workspace_snapshot(account_b, &snap_a),
			Err(StoreError::Capacity)
		);

		// 2 MiB serialized JSON cap enforcement: valid counts that exceed 2 MiB JSON are rejected.
		let mut oversized = sample_snapshot(account_a.0);
		oversized.guilds.clear();
		oversized.last_selected_guild = None;
		let long_name = "a".repeat(500);
		for g in 0..10u64 {
			let mut channels = Vec::with_capacity(500);
			for c in 0..500u64 {
				channels.push(SnapshotChannel {
					id: Id(10_000 + g * 1_000 + c),
					parent_id: None,
					kind: 0,
					position: c as i32,
					name: long_name.clone(),
					icon: None,
					last_message: Some(Id(1)),
					recipients: Vec::new(),
					nsfw: false,
				});
			}
			oversized.guilds.push(SnapshotGuild {
				id: Id(500 + g),
				name: long_name.clone(),
				icon: None,
				banner: None,
				channels,
			});
		}
		assert!(oversized.is_valid());
		assert!(serde_json::to_string(&oversized).unwrap().len() > MAX_WORKSPACE_SNAPSHOT_BYTES);
		assert_eq!(
			store.save_workspace_snapshot(account_a, &oversized),
			Err(StoreError::Capacity)
		);
		// Previous valid snapshot remains intact after rejected oversized save.
		assert_eq!(
			store.load_workspace_snapshot(account_a).unwrap(),
			Some(snap_a)
		);

		// Purge on forget_account removes account_a's snapshot without touching account_b.
		store.forget_account(account_a).unwrap();
		assert_eq!(store.load_workspace_snapshot(account_a).unwrap(), None);
		assert_eq!(
			store.load_workspace_snapshot(account_b).unwrap(),
			Some(snap_b)
		);

		// Tampered > 2 MiB DB row bypassing SQLite CHECK constraints is rejected on load.
		store
			.0
			.execute_batch(
				"PRAGMA ignore_check_constraints=ON;
				 UPDATE workspace_snapshot SET value = printf('%.*c', 2097153, 'x') WHERE account = '99';
				 PRAGMA ignore_check_constraints=OFF;",
			)
			.unwrap();
		assert_eq!(
			store.load_workspace_snapshot(account_b),
			Err(StoreError::Incompatible)
		);
	}
}
