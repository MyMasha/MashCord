//! Account-isolated bounded SQLite cache. This is not Discord's authoritative state.
mod account_presence;
mod channel_preferences;
mod workspace_snapshot;
use model::{Id, Message, ReadingPreferences, User};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
	collections::{BTreeMap, BTreeSet},
	ffi::OsString,
	path::{Path, PathBuf},
};
pub use workspace_snapshot::{
	MAX_SNAPSHOT_CHANNELS_PER_GUILD, MAX_SNAPSHOT_GUILDS, MAX_SNAPSHOT_NAME_BYTES,
	MAX_SNAPSHOT_PREVIEW_BYTES, MAX_SNAPSHOT_PRIVATE_CHANNELS, MAX_SNAPSHOT_RECENT_CHANNELS,
	MAX_SNAPSHOT_RECIPIENTS_PER_DM, MAX_SNAPSHOT_TOTAL_CHANNELS, MAX_WORKSPACE_SNAPSHOT_BYTES,
	SnapshotChannel, SnapshotChannelPreview, SnapshotGuild, WORKSPACE_SNAPSHOT_VERSION,
	WorkspaceSnapshot,
};

const MAX_MEDIA_JSON: usize = 256 * 1024;
const MAX_WINDOW_BYTES: usize = 4 * 1024 * 1024;
const NATIVE_SCHEMA: u32 = 30;
const READABLE_SCHEMA: u32 = 30;
#[derive(serde::Deserialize)]
struct CachedMentions(#[serde(deserialize_with = "model::deserialize_mentions")] Vec<User>);
fn parse_author_roles(raw: &str) -> std::result::Result<Vec<Id>, StoreError> {
	let values: Vec<String> = serde_json::from_str(raw).map_err(|_| StoreError::Incompatible)?;
	if values.len() > model::permissions::MAX_MEMBER_ROLES {
		return Err(StoreError::Capacity);
	}
	let mut roles = Vec::with_capacity(values.len());
	let mut seen = BTreeSet::new();
	for value in values {
		let id = value.parse::<Id>().map_err(|_| StoreError::Incompatible)?;
		if id.0 == 0 || !seen.insert(id) {
			return Err(StoreError::Incompatible);
		}
		roles.push(id);
	}
	Ok(roles)
}
fn default_server_columns() -> u8 {
	model::DEFAULT_SERVER_COLUMNS
}

const fn is_false(v: &bool) -> bool {
	!*v
}

const fn is_zero_u8(v: &u8) -> bool {
	*v == 0
}

const fn is_default_camera_rate(v: &u8) -> bool {
	*v == 30
}

fn deserialize_server_columns<'de, D: serde::Deserializer<'de>>(
	deserializer: D,
) -> std::result::Result<u8, D::Error> {
	let value = <u8 as serde::Deserialize>::deserialize(deserializer)?;
	Ok(model::clamp_server_columns(value))
}

/// All small startup singleton rows and the active account's workspace snapshot,
/// read in one consistent read-only SQLite transaction.
pub struct StartupBundle {
	pub app_preferences: Result<AppPreferences>,
	pub appearance: Result<Appearance>,
	pub theme_variant: Result<Option<String>>,
	pub accounts: Result<Vec<model::SavedAccount>>,
	pub account_presences: Result<BTreeMap<Id, model::OwnPresence>>,
	pub minimize_to_tray: Result<bool>,
	pub game_activity: Result<bool>,
	pub reading_preferences: Result<ReadingPreferences>,
	pub power_modules: Result<model::PowerModulesConfig>,
	pub custom_css: Result<CustomCssSettings>,
	pub active_account: Option<Id>,
	pub workspace_snapshot: Result<Option<WorkspaceSnapshot>>,
	pub last_channel_messages: Result<Vec<Message>>,
	pub last_channel_history_start: Result<bool>,
}

struct ReadTransaction<'a>(&'a Connection);
impl<'a> ReadTransaction<'a> {
	fn begin(connection: &'a Connection) -> Result<Self> {
		connection.execute_batch("BEGIN DEFERRED;")?;
		Ok(Self(connection))
	}
}
impl Drop for ReadTransaction<'_> {
	fn drop(&mut self) {
		let _ = self.0.execute_batch("ROLLBACK;");
	}
}

pub struct LocalStore(Connection);
/// Device-local controls, bounded independently of account caches.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct AppPreferences {
	pub window_geometry: Option<WindowGeometry>,
	/// `None` follows the operating-system locale; otherwise this is a bounded BCP 47 tag.
	pub language: Option<String>,
	pub notifications_enabled: bool,
	pub auto_update: bool,
	pub update_nightly: bool,
	pub notification_options: model::notification_preferences::Device,
	pub show_hidden_channels: bool,
	/// Keep custom emoji that need Nitro out of suggestions and lock them in the picker.
	pub hide_nitro_emojis: bool,
	/// Device-local opt-in; older saved preferences deserialize with conversion off.
	pub convert_emoticons: bool,
	/// Hide visible rows authored by blocked users without changing account relationships.
	pub hide_blocked_messages: bool,
	/// When the blocked-message filter is on, also hide rows authored by ignored users.
	pub hide_ignored_messages: bool,
	/// Request a conversation's page while the pointer rests on it. Off unless the owner turns
	/// it on: the official client makes no such requests. A saved value is kept as it is.
	pub preload_on_hover: bool,
	/// Show as Idle after 10 minutes of system inactivity; older preferences enable it.
	pub auto_idle: bool,
	/// Hide the in-app title strip. macOS and Windows then show the system title bar.
	pub hide_title_bar: bool,
	/// Keep the home list's message requests section collapsed after a restart.
	pub message_requests_collapsed: bool,
	pub hide_window_decorations: bool,
	/// Linux: replace the system title bar with MashCord's own GTK 4 style header bar.
	/// On by default, including for saved preferences from before the setting existed.
	pub custom_title_bar: bool,
	pub primary_color: Option<[u8; 3]>,
	/// UI spacing density: Compact, Default, or Spacious.
	pub ui_density: model::UiDensity,
	/// Custom Nitro-style multi-stop gradient preset (2–5 stops, angle and blend).
	pub custom_gradient: model::CustomGradient,
	/// Condense UI chrome (narrower sidebars, compact headers, tighter timeline gutters,
	/// and member list hidden by default unless toggled).
	#[serde(default)]
	pub minimal_mode: bool,
	/// Streamlined Voice-focused layout while in an active call (collapses sidebars to
	/// maximize the voice/video/stream stage).
	#[serde(default)]
	pub voice_mode: bool,
	/// Multi-column server rail grid count (ServerColumns), clamped to 1..=4.
	#[serde(
		default = "default_server_columns",
		deserialize_with = "deserialize_server_columns"
	)]
	pub server_columns: u8,
	/// Custom emoji/glyph icon per server folder ID (bounded: max 64 folders, 16 bytes/icon).
	#[serde(default)]
	pub custom_folder_icons: BTreeMap<String, String>,
	pub transparency_blur: bool,
	pub transparency: u8,
	pub blur: u8,
	#[serde(default)]
	pub voice_noise_suppression: bool,
	/// Absent in older preferences; migrate using the legacy suppression setting.
	#[serde(default)]
	pub voice_processing: Option<model::voice_settings::VoiceProcessing>,
	pub voice_push_to_talk: bool,
	pub voice_muted: bool,
	pub voice_deafened: bool,
	/// Automatically detach the voice stage into its own multi-screen OS window when watching a stream.
	pub voice_open_streams_in_popout: bool,
	pub voice_input: Option<String>,
	pub voice_output: Option<String>,
	/// Device-local camera selection; absent in older preferences.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub voice_camera_device: Option<String>,
	/// Device-local camera frame rate (`15` or `30`); defaults to `30`.
	#[serde(skip_serializing_if = "is_default_camera_rate")]
	pub voice_camera_rate: u8,
	/// Hide local self-view camera tile locally without turning off the camera.
	#[serde(skip_serializing_if = "is_false")]
	pub hide_self_camera_preview: bool,
	/// Extra Voice & Video controls (camera mirror, PTT release delay, attenuation, audio subsystem, etc.).
	#[serde(skip_serializing_if = "model::user_settings::VoiceExtrasPreferences::is_default")]
	pub voice_extras: model::user_settings::VoiceExtrasPreferences,
	/// Extra Accessibility controls (contrast, links, motion sync, sticker/emoji animation, TTS, composer).
	#[serde(skip_serializing_if = "model::user_settings::AccessibilityPreferences::is_default")]
	pub accessibility: model::user_settings::AccessibilityPreferences,
	/// Extra Chat & Media display controls (inline attachments/embeds, reactions, spoilers, suggestions).
	#[serde(skip_serializing_if = "model::user_settings::ChatExtrasPreferences::is_default")]
	pub chat_extras: model::user_settings::ChatExtrasPreferences,
	/// Extra Notification controls (taskbar flash, toasts, TTS/reaction scope, push timeout).
	#[serde(
		skip_serializing_if = "model::user_settings::NotificationExtrasPreferences::is_default"
	)]
	pub notification_extras: model::user_settings::NotificationExtrasPreferences,
	/// Granular Streamer Mode privacy/suppression controls.
	#[serde(skip_serializing_if = "model::user_settings::StreamerModePreferences::is_default")]
	pub streamer_mode: model::user_settings::StreamerModePreferences,
	/// Preferred Unicode emoji skin tone modifier (`0..=5`, default `0`).
	#[serde(skip_serializing_if = "is_zero_u8")]
	pub emoji_skin_tone: u8,
	/// Opt-in synchronization of the chosen display language to Discord's `localization.locale`.
	#[serde(skip_serializing_if = "is_false")]
	pub sync_locale: bool,
	pub input_percent: u16,
	pub output_percent: u16,
	/// Which GPU renders the window; applied on the next start.
	pub gpu_preference: model::GpuPreference,
	/// Preferred graphics API; applied on restart, with Automatic as a driver fallback.
	pub graphics_api: model::GraphicsApi,
	/// Repaint every display refresh while the window is focused, so variable refresh rate
	/// displays hold one rate; older preferences deserialize with it off.
	pub steady_refresh_rate: bool,
	/// The one-time offer of the steady refresh rate on a G-SYNC display was answered; absent
	/// in older preferences, so existing installs are asked once too.
	pub steady_refresh_prompted: bool,
	/// Device-local, account-independent keyboard bindings.
	pub keybinds: model::Keybinds,
	/// Expanded server folders, bounded so one device preference stays small.
	pub expanded_folders: Vec<u64>,
	/// Per-user voice volume overrides, bounded so one device preference stays small.
	pub user_volumes: Vec<(u64, u16)>,
	/// Voice participants silenced on this device only, bounded like the volume overrides.
	pub muted_users: Vec<u64>,
	/// Profile cosmetics shown on this device; older preferences show all of them.
	pub cosmetics: model::CosmeticPreferences,
	/// Disk budgets and retention for downloaded images, from bounded presets.
	pub image_cache: model::CachePreferences,
	/// Clock style for message times; older preferences follow the language.
	pub time_format: model::TimeFormat,
	/// Owner opt-in diagnostic log; older preferences deserialize with logging off.
	pub diagnostics_log: diagnostics::Level,
	/// First-run setup finished or skipped; absent in older preferences, so existing installs
	/// see it once too.
	pub setup_done: bool,
}
impl Default for AppPreferences {
	fn default() -> Self {
		Self {
			window_geometry: None,
			language: None,
			notifications_enabled: true,
			auto_update: true,
			update_nightly: false,
			notification_options: Default::default(),
			show_hidden_channels: false,
			hide_nitro_emojis: false,
			convert_emoticons: false,
			hide_blocked_messages: false,
			hide_ignored_messages: false,
			preload_on_hover: false,
			auto_idle: true,
			hide_title_bar: false,
			message_requests_collapsed: false,
			hide_window_decorations: false,
			custom_title_bar: true,
			primary_color: None,
			ui_density: Default::default(),
			custom_gradient: Default::default(),
			minimal_mode: false,
			voice_mode: false,
			server_columns: model::DEFAULT_SERVER_COLUMNS,
			custom_folder_icons: BTreeMap::new(),
			transparency_blur: false,
			transparency: 15,
			blur: 50,
			voice_noise_suppression: true,
			voice_processing: Some(model::voice_settings::VoiceProcessing::default()),
			voice_push_to_talk: false,
			voice_muted: false,
			voice_deafened: false,
			voice_open_streams_in_popout: false,
			voice_input: None,
			voice_output: None,
			voice_camera_device: None,
			voice_camera_rate: 30,
			hide_self_camera_preview: false,
			voice_extras: Default::default(),
			accessibility: Default::default(),
			chat_extras: Default::default(),
			notification_extras: Default::default(),
			streamer_mode: Default::default(),
			emoji_skin_tone: 0,
			sync_locale: false,
			input_percent: 100,
			output_percent: 100,
			gpu_preference: Default::default(),
			graphics_api: Default::default(),
			steady_refresh_rate: false,
			steady_refresh_prompted: false,
			keybinds: Default::default(),
			expanded_folders: Vec::new(),
			user_volumes: Vec::new(),
			muted_users: Vec::new(),
			cosmetics: Default::default(),
			image_cache: Default::default(),
			time_format: Default::default(),
			diagnostics_log: diagnostics::Level::Off,
			setup_done: false,
		}
	}
}
impl AppPreferences {
	pub fn is_valid(&self) -> bool {
		self.window_geometry.is_none_or(WindowGeometry::is_valid)
			&& self.language.as_ref().is_none_or(|language| {
				!language.is_empty()
					&& language.len() <= 35
					&& language
						.bytes()
						.all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
			}) && self.custom_gradient.is_valid()
			&& (model::MIN_SERVER_COLUMNS..=model::MAX_SERVER_COLUMNS)
				.contains(&self.server_columns)
			&& model::custom_folder_icons_valid(&self.custom_folder_icons)
			&& self.transparency <= 100
			&& self.blur <= 100
			&& self.input_percent <= 200
			&& self.output_percent <= 200
			&& self
				.voice_processing
				.is_none_or(|value| value.custom.is_valid())
			&& self.expanded_folders.len() <= 256
			&& self.user_volumes.len() <= 64
			&& self
				.user_volumes
				.iter()
				.all(|(_, volume)| *volume <= model::power_modules::MAX_VOLUME_BOOSTER_PERCENT)
			&& self.muted_users.len() <= 64
			&& self.keybinds.is_valid()
			&& self.image_cache.is_valid()
			&& matches!(self.voice_camera_rate, 15 | 30)
			&& self.voice_extras.is_valid()
			&& self.accessibility.is_valid()
			&& self.chat_extras.is_valid()
			&& self.notification_extras.is_valid()
			&& self.streamer_mode.is_valid()
			&& self.emoji_skin_tone <= 5
			&& self
				.voice_camera_device
				.as_ref()
				.is_none_or(|value| value.len() <= 512)
			&& [&self.voice_input, &self.voice_output]
				.into_iter()
				.all(|value| value.as_ref().is_none_or(|value| value.len() <= 1024))
	}
}

/// Normal client size in logical pixels; outer position in physical desktop pixels.
/// Position is absent on Wayland, where the compositor owns window placement.
/// While maximized, size and position keep the normal geometry the window restores to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct WindowGeometry {
	pub size: [u32; 2],
	pub position: Option<[i32; 2]>,
	/// Absent in older preferences, which were only saved while not maximized.
	#[serde(default)]
	pub maximized: bool,
}
impl WindowGeometry {
	pub fn is_valid(self) -> bool {
		self.size
			.into_iter()
			.all(|value| (1..=16384).contains(&value))
			&& self.position.is_none_or(|position| {
				position
					.into_iter()
					.all(|value| (-131072..=131072).contains(&value))
			})
	}
}

/// Maximum stored Custom CSS payload in bytes (256 KiB).
pub const MAX_CUSTOM_CSS_BYTES: usize = 256 * 1024;
/// Maximum byte length of a stored `.theme.css` filename.
pub const MAX_CSS_THEME_FILE_BYTES: usize = 256;

/// Device-local Custom CSS and active `.theme.css` file selection.
/// Stored in its own bounded SQLite row so large stylesheets never bloat `app_preferences`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CustomCssSettings {
	pub enabled: bool,
	pub css: String,
	pub active_theme_file: Option<String>,
}

impl CustomCssSettings {
	pub fn is_valid_theme_file(name: &str) -> bool {
		!name.is_empty()
			&& name.len() <= MAX_CSS_THEME_FILE_BYTES
			&& !name.contains('\0')
			&& !name.contains('/')
			&& !name.contains('\\')
			&& name != "."
			&& name != ".."
			&& !name.contains("..")
	}

	pub fn is_valid(&self) -> bool {
		self.css.len() <= MAX_CUSTOM_CSS_BYTES
			&& self
				.active_theme_file
				.as_deref()
				.is_none_or(Self::is_valid_theme_file)
	}

	/// Clamp `css` to [`MAX_CUSTOM_CSS_BYTES`] at a UTF-8 character boundary and drop any
	/// invalid `active_theme_file` name.
	pub fn clamped(mut self) -> Self {
		if self.css.len() > MAX_CUSTOM_CSS_BYTES {
			let mut end = MAX_CUSTOM_CSS_BYTES;
			while end > 0 && !self.css.is_char_boundary(end) {
				end -= 1;
			}
			self.css.truncate(end);
		}
		if self
			.active_theme_file
			.as_deref()
			.is_some_and(|name| !Self::is_valid_theme_file(name))
		{
			self.active_theme_file = None;
		}
		self
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Appearance {
	#[default]
	System,
	Light,
	Dark,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StoreError {
	Unavailable,
	Capacity,
	Incompatible,
}
type Result<T> = std::result::Result<T, StoreError>;
impl From<rusqlite::Error> for StoreError {
	fn from(_: rusqlite::Error) -> Self {
		Self::Unavailable
	}
}

/// Resolves an explicit absolute root without falling back when it is invalid.
fn resolve_data_dir(configured: Option<OsString>, default: Option<PathBuf>) -> Result<PathBuf> {
	match configured {
		Some(root) => {
			let root = PathBuf::from(root);
			if root.as_os_str().is_empty() || !root.is_absolute() {
				return Err(StoreError::Unavailable);
			}
			Ok(root)
		}
		None => default.ok_or(StoreError::Unavailable),
	}
}

/// Keeps application data in `%APPDATA%\.MashCord` across all builds and updates.
fn default_data_dir() -> Option<PathBuf> {
	dirs::config_dir()
		.or_else(dirs::data_local_dir)
		.map(|root| root.join(".MashCord"))
}

/// Creates only missing directories privately on Unix and preserves existing permissions.
fn create_data_dir(root: &Path) -> Result<()> {
	#[cfg(unix)]
	{
		use std::os::unix::fs::DirBuilderExt;
		std::fs::DirBuilder::new()
			.recursive(true)
			.mode(0o700)
			.create(root)
			.map_err(|_| StoreError::Unavailable)
	}
	#[cfg(not(unix))]
	{
		std::fs::create_dir_all(root).map_err(|_| StoreError::Unavailable)
	}
}

/// Shared root for local application data. Developers may select an isolated absolute path.
pub fn data_dir() -> std::result::Result<PathBuf, StoreError> {
	resolve_data_dir(std::env::var_os("MASHCORD_DATA_DIR"), default_data_dir())
}

/// Reject excess entries during parsing, before allocating a whole malformed array.
struct CachedEmbeds(Vec<model::Embed>);
impl<'de> serde::Deserialize<'de> for CachedEmbeds {
	fn deserialize<D: serde::Deserializer<'de>>(
		deserializer: D,
	) -> std::result::Result<Self, D::Error> {
		struct Visitor;
		impl<'de> serde::de::Visitor<'de> for Visitor {
			type Value = CachedEmbeds;
			fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				f.write_str("at most ten cached embeds")
			}
			fn visit_seq<A: serde::de::SeqAccess<'de>>(
				self,
				mut sequence: A,
			) -> std::result::Result<Self::Value, A::Error> {
				let mut embeds = Vec::new();
				for _ in 0..model::MAX_EMBEDS {
					match sequence.next_element()? {
						Some(embed) => embeds.push(embed),
						None => return Ok(CachedEmbeds(embeds)),
					}
				}
				if sequence.next_element::<serde::de::IgnoredAny>()?.is_some() {
					return Err(serde::de::Error::custom("cached embed limit"));
				}
				Ok(CachedEmbeds(embeds))
			}
		}
		deserializer.deserialize_seq(Visitor)
	}
}
fn table_columns(connection: &Connection, table: &str) -> Result<BTreeSet<String>> {
	let mut statement = connection.prepare(&format!("PRAGMA table_info({table})"))?;
	let rows = statement.query_map([], |row| row.get::<_, String>(1))?;
	rows.collect::<rusqlite::Result<_>>().map_err(Into::into)
}

impl LocalStore {
	/// Opens the SQLite store beneath the selected application-data root.
	pub fn open_default() -> Result<Self> {
		let root = data_dir()?;
		create_data_dir(&root)?;
		Self::open(&root.join("client.sqlite3"))
	}
	pub fn open(path: &Path) -> Result<Self> {
		Self::initialize(Connection::open(path)?)
	}
	fn initialize(mut connection: Connection) -> Result<Self> {
		connection.busy_timeout(std::time::Duration::from_secs(2))?;
		let version: u32 = connection.pragma_query_value(None, "user_version", |r| r.get(0))?;
		if version > READABLE_SCHEMA {
			return Err(StoreError::Incompatible);
		}
		connection.execute_batch(
			"PRAGMA page_size=4096; PRAGMA max_page_count=16384; PRAGMA cache_size=-2048; PRAGMA temp_store=MEMORY; PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA wal_autocheckpoint=256; PRAGMA journal_size_limit=8388608; PRAGMA secure_delete=ON; PRAGMA auto_vacuum=INCREMENTAL;",
		)?;
		let transaction = connection.transaction()?;
		transaction.execute_batch("
            CREATE TABLE IF NOT EXISTS messages(
                account TEXT NOT NULL,
                channel TEXT NOT NULL,
                id TEXT NOT NULL,
                author TEXT NOT NULL,
                name TEXT NOT NULL,
                content TEXT NOT NULL,
                edited INTEGER NOT NULL,
                reply TEXT,
                unsupported INTEGER NOT NULL,
                avatar TEXT,
                discriminator INTEGER NOT NULL DEFAULT 0,
                embeds TEXT NOT NULL DEFAULT '[]',
                embeds_suppressed INTEGER NOT NULL DEFAULT 0,
                attachments TEXT NOT NULL DEFAULT '[]',
                mentions TEXT NOT NULL DEFAULT '[]',
                interaction TEXT CHECK(interaction IS NULL OR length(CAST(interaction AS BLOB))<=4096),
                original_flags TEXT NOT NULL DEFAULT '0' CHECK(typeof(original_flags)='text' AND length(CAST(original_flags AS BLOB)) BETWEEN 1 AND 20),
                application_id TEXT,
                sticker_items TEXT NOT NULL DEFAULT '[]' CHECK(length(CAST(sticker_items AS BLOB))<=32768),
                reactions TEXT CHECK(reactions IS NULL OR (typeof(reactions)='text' AND length(CAST(reactions AS BLOB))<=16384)),
                components TEXT NOT NULL DEFAULT '[]' CHECK(length(CAST(components AS BLOB))<=262144),
                forwarded INTEGER NOT NULL DEFAULT 0 CHECK(typeof(forwarded)='integer' AND forwarded IN (0,1)),
                account_kind INTEGER NOT NULL DEFAULT 0 CHECK(typeof(account_kind)='integer' AND account_kind BETWEEN 0 AND 2),
                webhook INTEGER NOT NULL DEFAULT 0 CHECK(typeof(webhook)='integer' AND webhook IN (0,1)),
                verified_bot INTEGER NOT NULL DEFAULT 0 CHECK(typeof(verified_bot)='integer' AND verified_bot IN (0,1)),
                reply_deleted INTEGER NOT NULL DEFAULT 0 CHECK(typeof(reply_deleted)='integer' AND reply_deleted IN (0,1)),
                extra_content INTEGER NOT NULL DEFAULT 0 CHECK(typeof(extra_content)='integer' AND extra_content BETWEEN 0 AND 31),
                message_kind INTEGER NOT NULL DEFAULT 0 CHECK(typeof(message_kind)='integer' AND message_kind BETWEEN 0 AND 255),
                author_roles TEXT NOT NULL DEFAULT '[]',
                author_nick TEXT,
                PRIMARY KEY(account,channel,id));
            CREATE INDEX IF NOT EXISTS messages_channel_order ON messages(account,channel,length(id),id);
            CREATE TABLE IF NOT EXISTS channels(account TEXT NOT NULL,channel TEXT NOT NULL,touched INTEGER NOT NULL,PRIMARY KEY(account,channel));
            CREATE TABLE IF NOT EXISTS history_starts(account TEXT NOT NULL,channel TEXT NOT NULL,first TEXT NOT NULL CHECK(length(first) BETWEEN 1 AND 20),PRIMARY KEY(account,channel));
            CREATE TABLE IF NOT EXISTS drafts(account TEXT NOT NULL,channel TEXT NOT NULL,content TEXT NOT NULL,PRIMARY KEY(account,channel));
            CREATE TABLE IF NOT EXISTS appearance(singleton INTEGER PRIMARY KEY CHECK(singleton=1),theme TEXT NOT NULL CHECK(theme IN ('light','dark')));
            CREATE TABLE IF NOT EXISTS theme_variant(singleton INTEGER PRIMARY KEY CHECK(singleton=1),variant TEXT NOT NULL CHECK(length(variant) BETWEEN 1 AND 32));
            CREATE TABLE IF NOT EXISTS gif_favorites(account TEXT NOT NULL,position INTEGER NOT NULL CHECK(typeof(position)='integer' AND position BETWEEN 0 AND 99),id TEXT NOT NULL CHECK(length(id) BETWEEN 1 AND 64),title TEXT NOT NULL CHECK(length(title) <= 256),url TEXT NOT NULL CHECK(length(url) BETWEEN 1 AND 512),preview TEXT NOT NULL CHECK(length(preview) BETWEEN 1 AND 512),width INTEGER NOT NULL CHECK(typeof(width)='integer' AND width BETWEEN 1 AND 4096),height INTEGER NOT NULL CHECK(typeof(height)='integer' AND height BETWEEN 1 AND 4096),PRIMARY KEY(account,position));
            CREATE TABLE IF NOT EXISTS app_preferences(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                value TEXT NOT NULL CHECK(typeof(value)='text' AND length(CAST(value AS BLOB))<=16384));
            CREATE TABLE IF NOT EXISTS power_modules(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                value TEXT NOT NULL CHECK(typeof(value)='text' AND length(CAST(value AS BLOB))<=65536));
            CREATE TABLE IF NOT EXISTS message_logs(
                account TEXT NOT NULL,
                seq INTEGER PRIMARY KEY AUTOINCREMENT,
                message_id TEXT NOT NULL CHECK(length(message_id) BETWEEN 1 AND 20),
                channel_id TEXT NOT NULL CHECK(length(channel_id) BETWEEN 1 AND 20),
                guild_id TEXT CHECK(guild_id IS NULL OR length(guild_id) BETWEEN 1 AND 20),
                author_id TEXT NOT NULL CHECK(length(author_id) BETWEEN 1 AND 20),
                author_name TEXT NOT NULL CHECK(typeof(author_name)='text' AND length(CAST(author_name AS BLOB))<=128),
                timestamp INTEGER NOT NULL CHECK(typeof(timestamp)='integer'),
                kind TEXT NOT NULL CHECK(kind IN ('deleted','edited','ghost_ping')),
                content TEXT NOT NULL CHECK(typeof(content)='text' AND length(CAST(content AS BLOB))<=4096),
                before_content TEXT CHECK(before_content IS NULL OR (typeof(before_content)='text' AND length(CAST(before_content AS BLOB))<=4096)),
                ghost_ping INTEGER NOT NULL DEFAULT 0 CHECK(typeof(ghost_ping)='integer' AND ghost_ping IN (0,1)));
            CREATE INDEX IF NOT EXISTS idx_message_logs_account_seq ON message_logs(account,seq);
            CREATE TABLE IF NOT EXISTS message_bookmarks(
                account TEXT NOT NULL,
                message_id TEXT NOT NULL CHECK(length(message_id) BETWEEN 1 AND 20),
                channel_id TEXT NOT NULL CHECK(length(channel_id) BETWEEN 1 AND 20),
                guild_id TEXT CHECK(guild_id IS NULL OR length(guild_id) BETWEEN 1 AND 20),
                author_name TEXT NOT NULL CHECK(typeof(author_name)='text' AND length(CAST(author_name AS BLOB))<=128),
                channel_name TEXT NOT NULL CHECK(typeof(channel_name)='text' AND length(CAST(channel_name AS BLOB))<=128),
                excerpt TEXT NOT NULL CHECK(typeof(excerpt)='text' AND length(CAST(excerpt AS BLOB))<=512),
                saved_at_unix_ms INTEGER NOT NULL CHECK(typeof(saved_at_unix_ms)='integer' AND saved_at_unix_ms>=0),
                reminder_note TEXT NOT NULL CHECK(typeof(reminder_note)='text' AND length(CAST(reminder_note AS BLOB))<=256),
                PRIMARY KEY(account,message_id));
            CREATE INDEX IF NOT EXISTS idx_message_bookmarks_account_saved ON message_bookmarks(account,saved_at_unix_ms DESC,message_id DESC);
            CREATE TABLE IF NOT EXISTS custom_font(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                name TEXT NOT NULL CHECK(typeof(name)='text' AND length(CAST(name AS BLOB)) BETWEEN 1 AND 128),
                data BLOB NOT NULL CHECK(typeof(data)='blob' AND length(data) BETWEEN 1 AND 33554432));
            CREATE TABLE IF NOT EXISTS custom_css(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                enabled INTEGER NOT NULL CHECK(typeof(enabled)='integer' AND enabled IN (0,1)),
                css TEXT NOT NULL CHECK(typeof(css)='text' AND length(CAST(css AS BLOB))<=262144),
                active_theme_file TEXT CHECK(active_theme_file IS NULL OR (typeof(active_theme_file)='text' AND length(CAST(active_theme_file AS BLOB)) BETWEEN 1 AND 256)));
            CREATE TABLE IF NOT EXISTS reading_preferences(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                zoom_percent INTEGER NOT NULL CHECK(typeof(zoom_percent)='integer' AND zoom_percent BETWEEN 50 AND 150),
                sidebar_width INTEGER NOT NULL CHECK(typeof(sidebar_width)='integer' AND sidebar_width BETWEEN 190 AND 360),
                show_members INTEGER NOT NULL CHECK(typeof(show_members)='integer' AND show_members IN (0,1)),
                animate_gifs INTEGER NOT NULL DEFAULT 0 CHECK(typeof(animate_gifs)='integer' AND animate_gifs IN (0,1)),
                hide_media_links INTEGER NOT NULL DEFAULT 1 CHECK(typeof(hide_media_links)='integer' AND hide_media_links IN (0,1)),
                confirm_external_links INTEGER NOT NULL DEFAULT 1 CHECK(typeof(confirm_external_links)='integer' AND confirm_external_links IN (0,1)),
                smooth_scrolling INTEGER NOT NULL DEFAULT 1 CHECK(typeof(smooth_scrolling)='integer' AND smooth_scrolling IN (0,1)),
                scroll_speed_percent INTEGER NOT NULL DEFAULT 100 CHECK(typeof(scroll_speed_percent)='integer' AND scroll_speed_percent BETWEEN 25 AND 300),
                show_members_dms INTEGER NOT NULL DEFAULT 1 CHECK(typeof(show_members_dms)='integer' AND show_members_dms IN (0,1)),
                compact_messages INTEGER NOT NULL DEFAULT 0 CHECK(typeof(compact_messages)='integer' AND compact_messages IN (0,1)),
                double_click_reaction INTEGER NOT NULL DEFAULT 0 CHECK(typeof(double_click_reaction)='integer' AND double_click_reaction BETWEEN 0 AND 5),
                double_click_reaction_enabled INTEGER NOT NULL DEFAULT 0 CHECK(typeof(double_click_reaction_enabled)='integer' AND double_click_reaction_enabled IN (0,1))
            );
            CREATE TABLE IF NOT EXISTS game_activity(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                enabled INTEGER NOT NULL CHECK(typeof(enabled)='integer' AND enabled IN (0,1))
            );
            CREATE TABLE IF NOT EXISTS minimize_to_tray(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                enabled INTEGER NOT NULL CHECK(typeof(enabled)='integer' AND enabled IN (0,1))
            );
            CREATE TABLE IF NOT EXISTS channel_preferences(
                account TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL CHECK(typeof(value)='text' AND length(CAST(value AS BLOB))<=8192)
            );
            CREATE TABLE IF NOT EXISTS account_presence(
                account TEXT PRIMARY KEY NOT NULL,
                status TEXT NOT NULL CHECK(status IN ('online','idle','dnd','invisible')),
                custom_status TEXT NOT NULL CHECK(typeof(custom_status)='text' AND length(CAST(custom_status AS BLOB))<=512),
                expires INTEGER CHECK(expires IS NULL OR (typeof(expires)='integer' AND expires>=0)),
                emoji_id TEXT CHECK(emoji_id IS NULL OR (typeof(emoji_id)='text' AND length(emoji_id) BETWEEN 1 AND 20)),
                emoji_name TEXT CHECK(emoji_name IS NULL OR (typeof(emoji_name)='text' AND length(CAST(emoji_name AS BLOB)) BETWEEN 1 AND 128))
            );
            CREATE TABLE IF NOT EXISTS accounts(
                account TEXT PRIMARY KEY NOT NULL,
                name TEXT NOT NULL CHECK(typeof(name)='text' AND length(CAST(name AS BLOB)) BETWEEN 1 AND 64),
                display TEXT CHECK(display IS NULL OR (typeof(display)='text' AND length(CAST(display AS BLOB)) BETWEEN 1 AND 64)),
                avatar TEXT CHECK(avatar IS NULL OR (typeof(avatar)='text' AND length(avatar) BETWEEN 1 AND 34)),
                discriminator INTEGER NOT NULL CHECK(typeof(discriminator)='integer' AND discriminator BETWEEN 0 AND 9999),
                touched INTEGER NOT NULL CHECK(typeof(touched)='integer'),
                has_token INTEGER NOT NULL DEFAULT 0 CHECK(typeof(has_token)='integer' AND has_token IN (0,1))
            );
            CREATE TABLE IF NOT EXISTS workspace_snapshot(
                account TEXT PRIMARY KEY NOT NULL,
                value TEXT NOT NULL CHECK(typeof(value)='text' AND length(CAST(value AS BLOB))<=2097152),
                updated_at INTEGER NOT NULL DEFAULT 0 CHECK(typeof(updated_at)='integer')
            );")?;

		// Single PRAGMA table_info pass per migrated table instead of one query per column.
		// Schema 7 was used independently for markers and system-message kinds; detect all columns
		// and apply their union atomically inside this transaction.
		const MESSAGE_COLUMNS: [(&str, &str); 21] = [
			("avatar", "ALTER TABLE messages ADD COLUMN avatar TEXT;"),
			(
				"discriminator",
				"ALTER TABLE messages ADD COLUMN discriminator INTEGER NOT NULL DEFAULT 0;",
			),
			(
				"embeds",
				"ALTER TABLE messages ADD COLUMN embeds TEXT NOT NULL DEFAULT '[]';",
			),
			(
				"embeds_suppressed",
				"ALTER TABLE messages ADD COLUMN embeds_suppressed INTEGER NOT NULL DEFAULT 0;",
			),
			(
				"attachments",
				"ALTER TABLE messages ADD COLUMN attachments TEXT NOT NULL DEFAULT '[]';",
			),
			(
				"mentions",
				"ALTER TABLE messages ADD COLUMN mentions TEXT NOT NULL DEFAULT '[]';",
			),
			(
				"interaction",
				"ALTER TABLE messages ADD COLUMN interaction TEXT CHECK(interaction IS NULL OR length(CAST(interaction AS BLOB))<=4096);",
			),
			(
				"original_flags",
				"ALTER TABLE messages ADD COLUMN original_flags TEXT NOT NULL DEFAULT '0' CHECK(typeof(original_flags)='text' AND length(CAST(original_flags AS BLOB)) BETWEEN 1 AND 20);",
			),
			(
				"application_id",
				"ALTER TABLE messages ADD COLUMN application_id TEXT;",
			),
			(
				"sticker_items",
				"ALTER TABLE messages ADD COLUMN sticker_items TEXT NOT NULL DEFAULT '[]' CHECK(length(CAST(sticker_items AS BLOB))<=32768);",
			),
			(
				"reactions",
				"ALTER TABLE messages ADD COLUMN reactions TEXT CHECK(reactions IS NULL OR (typeof(reactions)='text' AND length(CAST(reactions AS BLOB))<=16384));",
			),
			(
				"components",
				"ALTER TABLE messages ADD COLUMN components TEXT NOT NULL DEFAULT '[]' CHECK(length(CAST(components AS BLOB))<=262144);",
			),
			(
				"forwarded",
				"ALTER TABLE messages ADD COLUMN forwarded INTEGER NOT NULL DEFAULT 0 CHECK(typeof(forwarded)='integer' AND forwarded IN (0,1));",
			),
			(
				"account_kind",
				"ALTER TABLE messages ADD COLUMN account_kind INTEGER NOT NULL DEFAULT 0 CHECK(typeof(account_kind)='integer' AND account_kind BETWEEN 0 AND 2);",
			),
			(
				"webhook",
				"ALTER TABLE messages ADD COLUMN webhook INTEGER NOT NULL DEFAULT 0 CHECK(typeof(webhook)='integer' AND webhook IN (0,1));",
			),
			(
				"verified_bot",
				"ALTER TABLE messages ADD COLUMN verified_bot INTEGER NOT NULL DEFAULT 0 CHECK(typeof(verified_bot)='integer' AND verified_bot IN (0,1));",
			),
			(
				"reply_deleted",
				"ALTER TABLE messages ADD COLUMN reply_deleted INTEGER NOT NULL DEFAULT 0 CHECK(typeof(reply_deleted)='integer' AND reply_deleted IN (0,1));",
			),
			(
				"extra_content",
				"ALTER TABLE messages ADD COLUMN extra_content INTEGER NOT NULL DEFAULT 0 CHECK(typeof(extra_content)='integer' AND extra_content BETWEEN 0 AND 31);",
			),
			(
				"message_kind",
				"ALTER TABLE messages ADD COLUMN message_kind INTEGER NOT NULL DEFAULT 0 CHECK(typeof(message_kind)='integer' AND message_kind BETWEEN 0 AND 255); UPDATE messages SET message_kind=255 WHERE unsupported<>0;",
			),
			(
				"author_roles",
				"ALTER TABLE messages ADD COLUMN author_roles TEXT NOT NULL DEFAULT '[]';",
			),
			(
				"author_nick",
				"ALTER TABLE messages ADD COLUMN author_nick TEXT;",
			),
		];
		let message_cols = table_columns(&transaction, "messages")?;
		for (column, sql) in MESSAGE_COLUMNS {
			if !message_cols.contains(column) {
				transaction.execute_batch(sql)?;
			}
		}

		let presence_cols = table_columns(&transaction, "account_presence")?;
		if !presence_cols.contains("emoji_id") {
			transaction.execute_batch("ALTER TABLE account_presence ADD COLUMN emoji_id TEXT CHECK(emoji_id IS NULL OR (typeof(emoji_id)='text' AND length(emoji_id) BETWEEN 1 AND 20));")?;
		}
		if !presence_cols.contains("emoji_name") {
			transaction.execute_batch("ALTER TABLE account_presence ADD COLUMN emoji_name TEXT CHECK(emoji_name IS NULL OR (typeof(emoji_name)='text' AND length(CAST(emoji_name AS BLOB)) BETWEEN 1 AND 128));")?;
		}

		let account_cols = table_columns(&transaction, "accounts")?;
		if !account_cols.contains("has_token") {
			// Rows predating the flag came from a build that wrote a per-account entry on every
			// connect, so their entries exist. Claiming otherwise would rewrite each one, which
			// on macOS is an access-controlled keychain operation; a wrong claim self-heals on
			// the next switch instead.
			transaction.execute_batch("ALTER TABLE accounts ADD COLUMN has_token INTEGER NOT NULL DEFAULT 0 CHECK(typeof(has_token)='integer' AND has_token IN (0,1)); UPDATE accounts SET has_token=1;")?;
		}

		const READING_COLUMNS: [(&str, &str); 9] = [
			(
				"animate_gifs",
				"ALTER TABLE reading_preferences ADD COLUMN animate_gifs INTEGER NOT NULL DEFAULT 0 CHECK(typeof(animate_gifs)='integer' AND animate_gifs IN (0,1));",
			),
			(
				"hide_media_links",
				"ALTER TABLE reading_preferences ADD COLUMN hide_media_links INTEGER NOT NULL DEFAULT 1 CHECK(typeof(hide_media_links)='integer' AND hide_media_links IN (0,1));",
			),
			(
				"confirm_external_links",
				"ALTER TABLE reading_preferences ADD COLUMN confirm_external_links INTEGER NOT NULL DEFAULT 1 CHECK(typeof(confirm_external_links)='integer' AND confirm_external_links IN (0,1));",
			),
			(
				"smooth_scrolling",
				"ALTER TABLE reading_preferences ADD COLUMN smooth_scrolling INTEGER NOT NULL DEFAULT 1 CHECK(typeof(smooth_scrolling)='integer' AND smooth_scrolling IN (0,1));",
			),
			(
				"scroll_speed_percent",
				"ALTER TABLE reading_preferences ADD COLUMN scroll_speed_percent INTEGER NOT NULL DEFAULT 100 CHECK(typeof(scroll_speed_percent)='integer' AND scroll_speed_percent BETWEEN 25 AND 300);",
			),
			// Direct messages start from the single member-list choice saved before the split.
			(
				"show_members_dms",
				"ALTER TABLE reading_preferences ADD COLUMN show_members_dms INTEGER NOT NULL DEFAULT 1 CHECK(typeof(show_members_dms)='integer' AND show_members_dms IN (0,1)); UPDATE reading_preferences SET show_members_dms=show_members;",
			),
			(
				"compact_messages",
				"ALTER TABLE reading_preferences ADD COLUMN compact_messages INTEGER NOT NULL DEFAULT 0 CHECK(typeof(compact_messages)='integer' AND compact_messages IN (0,1));",
			),
			(
				"double_click_reaction",
				"ALTER TABLE reading_preferences ADD COLUMN double_click_reaction INTEGER NOT NULL DEFAULT 0 CHECK(typeof(double_click_reaction)='integer' AND double_click_reaction BETWEEN 0 AND 5);",
			),
			(
				"double_click_reaction_enabled",
				"ALTER TABLE reading_preferences ADD COLUMN double_click_reaction_enabled INTEGER NOT NULL DEFAULT 0 CHECK(typeof(double_click_reaction_enabled)='integer' AND double_click_reaction_enabled IN (0,1));",
			),
		];
		let reading_cols = table_columns(&transaction, "reading_preferences")?;
		for (column, sql) in READING_COLUMNS {
			if !reading_cols.contains(column) {
				transaction.execute_batch(sql)?;
			}
		}

		// Skip table-recreate migrations on fresh databases (version == 0), which already created
		// the current CHECK constraints directly above.
		if version > 0 && version < 27 {
			transaction.execute_batch("CREATE TABLE custom_font_v27(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                name TEXT NOT NULL CHECK(typeof(name)='text' AND length(CAST(name AS BLOB)) BETWEEN 1 AND 128),
                data BLOB NOT NULL CHECK(typeof(data)='blob' AND length(data) BETWEEN 1 AND 33554432));
                INSERT INTO custom_font_v27 SELECT * FROM custom_font;
                DROP TABLE custom_font;
                ALTER TABLE custom_font_v27 RENAME TO custom_font;")?;
		}
		if version > 0 && version < 26 {
			// SQLite cannot alter a CHECK constraint. Preserve all fixed-size settings
			// in the same transaction that upgrades the schema.
			transaction.execute_batch("CREATE TABLE reading_preferences_zoom(
				singleton INTEGER PRIMARY KEY CHECK(singleton=1),
				zoom_percent INTEGER NOT NULL CHECK(typeof(zoom_percent)='integer' AND zoom_percent BETWEEN 50 AND 150),
				sidebar_width INTEGER NOT NULL CHECK(typeof(sidebar_width)='integer' AND sidebar_width BETWEEN 190 AND 360),
				show_members INTEGER NOT NULL CHECK(typeof(show_members)='integer' AND show_members IN (0,1)),
				animate_gifs INTEGER NOT NULL DEFAULT 0 CHECK(typeof(animate_gifs)='integer' AND animate_gifs IN (0,1)),
				hide_media_links INTEGER NOT NULL DEFAULT 1 CHECK(typeof(hide_media_links)='integer' AND hide_media_links IN (0,1)),
				confirm_external_links INTEGER NOT NULL DEFAULT 1 CHECK(typeof(confirm_external_links)='integer' AND confirm_external_links IN (0,1)),
				smooth_scrolling INTEGER NOT NULL DEFAULT 1 CHECK(typeof(smooth_scrolling)='integer' AND smooth_scrolling IN (0,1)),
				scroll_speed_percent INTEGER NOT NULL DEFAULT 100 CHECK(typeof(scroll_speed_percent)='integer' AND scroll_speed_percent BETWEEN 25 AND 300),
				show_members_dms INTEGER NOT NULL DEFAULT 1 CHECK(typeof(show_members_dms)='integer' AND show_members_dms IN (0,1)),
				compact_messages INTEGER NOT NULL DEFAULT 0 CHECK(typeof(compact_messages)='integer' AND compact_messages IN (0,1)),
				double_click_reaction INTEGER NOT NULL DEFAULT 0 CHECK(typeof(double_click_reaction)='integer' AND double_click_reaction BETWEEN 0 AND 5),
				double_click_reaction_enabled INTEGER NOT NULL DEFAULT 0 CHECK(typeof(double_click_reaction_enabled)='integer' AND double_click_reaction_enabled IN (0,1))
			); INSERT INTO reading_preferences_zoom SELECT singleton,zoom_percent,sidebar_width,show_members,animate_gifs,hide_media_links,confirm_external_links,smooth_scrolling,scroll_speed_percent,show_members_dms,compact_messages,double_click_reaction,double_click_reaction_enabled FROM reading_preferences;
			DROP TABLE reading_preferences; ALTER TABLE reading_preferences_zoom RENAME TO reading_preferences;")?;
		}
		transaction.pragma_update(None, "user_version", version.max(NATIVE_SCHEMA))?;
		transaction.commit()?;
		Ok(Self(connection))
	}
	/// Reads all small startup singleton rows, the most recently used account's workspace
	/// snapshot, and that snapshot's last selected channel messages in a single read-only
	/// SQLite transaction. Large blobs (such as custom fonts) remain on their own async path.
	pub fn load_startup_bundle(&self) -> Result<StartupBundle> {
		let _read_txn = ReadTransaction::begin(&self.0)?;
		let app_preferences = self.app_preferences();
		let appearance = self.appearance();
		let theme_variant = self.theme_variant();
		let accounts = self.accounts();
		let account_presences = self.account_presences();
		let minimize_to_tray = self.minimize_to_tray();
		let game_activity = self.game_activity_enabled();
		let reading_preferences = self.reading_preferences();
		let power_modules = self.load_power_modules();
		let custom_css = self.load_custom_css();
		let active_account = accounts
			.as_ref()
			.ok()
			.and_then(|roster| roster.first())
			.map(|account| account.id);
		let workspace_snapshot = match active_account {
			Some(account) => self.load_workspace_snapshot(account),
			None => Ok(None),
		};
		let (last_channel_messages, last_channel_history_start) = match (
			active_account,
			workspace_snapshot
				.as_ref()
				.ok()
				.and_then(|snap| snap.as_ref())
				.and_then(|snap| snap.last_selected_channel),
		) {
			(Some(account), Some(channel)) => match self.load_channel(account, channel) {
				Ok(messages) => {
					let start = self.history_start(account, channel, &messages);
					(Ok(messages), start)
				}
				Err(error) => (Err(error), Ok(false)),
			},
			_ => (Ok(Vec::new()), Ok(false)),
		};
		Ok(StartupBundle {
			app_preferences,
			appearance,
			theme_variant,
			accounts,
			account_presences,
			minimize_to_tray,
			game_activity,
			reading_preferences,
			power_modules,
			custom_css,
			active_account,
			workspace_snapshot,
			last_channel_messages,
			last_channel_history_start,
		})
	}
	pub fn app_preferences(&self) -> Result<AppPreferences> {
		let value: Option<Option<String>> = self
			.0
			.query_row(
				"SELECT CASE WHEN typeof(value)='text' AND length(CAST(value AS BLOB))<=16384 THEN value ELSE NULL END FROM app_preferences WHERE singleton=1",
				[],
				|row| row.get(0),
			)
			.optional()?;
		let value: AppPreferences = match value {
			Some(Some(value)) => {
				serde_json::from_str(&value).map_err(|_| StoreError::Incompatible)?
			}
			Some(None) => return Err(StoreError::Incompatible),
			None => AppPreferences::default(),
		};
		if !value.is_valid() {
			return Err(StoreError::Incompatible);
		}
		Ok(value)
	}
	/// One device-local font, atomically replaced; account logout leaves it intact.
	pub fn custom_font(&self) -> Result<Option<(String, Vec<u8>)>> {
		self.0.query_row(
			"SELECT
             CASE WHEN typeof(name)='text' AND length(CAST(name AS BLOB)) BETWEEN 1 AND 128 THEN name ELSE NULL END,
             CASE WHEN typeof(data)='blob' AND length(data) BETWEEN 1 AND 33554432 THEN data ELSE NULL END
             FROM custom_font WHERE singleton=1",
			[], |row| Ok((row.get(0)?, row.get(1)?)),
		).optional().map_err(Into::into)
	}
	pub fn save_custom_font(&self, font: Option<(&str, &[u8])>) -> Result<()> {
		if let Some((name, bytes)) = font {
			if name.is_empty()
				|| name.len() > 128
				|| bytes.is_empty()
				|| bytes.len() > 32 * 1024 * 1024
			{
				return Err(StoreError::Capacity);
			}
			self.0.execute(
				"INSERT INTO custom_font VALUES(1,?1,?2)
                 ON CONFLICT(singleton) DO UPDATE SET name=excluded.name,data=excluded.data",
				params![name, bytes],
			)?;
		} else {
			self.0.execute("DELETE FROM custom_font", [])?;
		}
		Ok(())
	}
	/// Device-local Custom CSS and active `.theme.css` selection; survives account logout.
	pub fn load_custom_css(&self) -> Result<CustomCssSettings> {
		use rusqlite::types::ValueRef;
		let stored = self
			.0
			.query_row(
				"SELECT enabled,css,active_theme_file FROM custom_css WHERE singleton=1",
				[],
				|row| {
					let enabled = match row.get_ref(0)? {
						ValueRef::Integer(value @ 0..=1) => Some(value == 1),
						_ => None,
					};
					let css = match row.get_ref(1)? {
						ValueRef::Text(bytes) => std::str::from_utf8(bytes)
							.ok()
							.filter(|text| text.len() <= MAX_CUSTOM_CSS_BYTES)
							.map(str::to_owned),
						_ => None,
					};
					let active_theme_file = match row.get_ref(2)? {
						ValueRef::Null => Some(None),
						ValueRef::Text(bytes) => std::str::from_utf8(bytes)
							.ok()
							.filter(|name| CustomCssSettings::is_valid_theme_file(name))
							.map(|name| Some(name.to_owned())),
						_ => None,
					};
					Ok(match (enabled, css, active_theme_file) {
						(Some(enabled), Some(css), Some(active_theme_file)) => {
							Some(CustomCssSettings {
								enabled,
								css,
								active_theme_file,
							})
						}
						_ => None,
					})
				},
			)
			.optional()?;
		match stored {
			None => Ok(CustomCssSettings::default()),
			Some(Some(settings)) => Ok(settings),
			Some(None) => Err(StoreError::Incompatible),
		}
	}
	pub fn save_custom_css(&self, settings: &CustomCssSettings) -> Result<()> {
		if settings.css.len() > MAX_CUSTOM_CSS_BYTES {
			return Err(StoreError::Capacity);
		}
		if settings
			.active_theme_file
			.as_deref()
			.is_some_and(|name| !CustomCssSettings::is_valid_theme_file(name))
		{
			return Err(StoreError::Incompatible);
		}
		if !settings.enabled && settings.css.is_empty() && settings.active_theme_file.is_none() {
			self.0
				.execute("DELETE FROM custom_css WHERE singleton=1", [])?;
			return Ok(());
		}
		self.0.execute(
			"INSERT INTO custom_css(singleton,enabled,css,active_theme_file) VALUES(1,?1,?2,?3)
             ON CONFLICT(singleton) DO UPDATE SET enabled=excluded.enabled,css=excluded.css,active_theme_file=excluded.active_theme_file",
			params![
				i64::from(settings.enabled),
				settings.css.as_str(),
				settings.active_theme_file.as_deref()
			],
		)?;
		Ok(())
	}
	pub fn save_app_preferences(&self, value: &AppPreferences) -> Result<()> {
		if !value.is_valid() {
			return Err(StoreError::Incompatible);
		}
		let value = serde_json::to_string(value).map_err(|_| StoreError::Incompatible)?;
		if value.len() > 16384 {
			return Err(StoreError::Capacity);
		}
		self.0.execute(
			"INSERT INTO app_preferences VALUES(1,?1)
            ON CONFLICT(singleton) DO UPDATE SET value=excluded.value",
			[value],
		)?;
		Ok(())
	}
	/// Loads native Modules & Tweaks configuration, defaulting gracefully if absent or corrupt.
	pub fn load_power_modules(&self) -> Result<model::PowerModulesConfig> {
		let raw: Option<String> = self
			.0
			.query_row(
				"SELECT CASE WHEN typeof(value)='text' AND length(CAST(value AS BLOB))<=65536 THEN value ELSE NULL END FROM power_modules WHERE singleton=1",
				[],
				|row| row.get::<_, Option<String>>(0),
			)
			.optional()?
			.flatten();
		let Some(raw) = raw else {
			return Ok(model::PowerModulesConfig::default());
		};
		let Ok(mut config) = serde_json::from_str::<model::PowerModulesConfig>(&raw) else {
			return Ok(model::PowerModulesConfig::default());
		};
		config.sanitize();
		Ok(config)
	}
	/// Saves native Modules & Tweaks configuration, rejecting payloads above 64 KiB.
	pub fn save_power_modules(&self, config: &model::PowerModulesConfig) -> Result<()> {
		let mut sanitized = config.clone();
		sanitized.sanitize();
		let value = serde_json::to_string(&sanitized).map_err(|_| StoreError::Incompatible)?;
		if value.len() > model::power_modules::MAX_SERIALIZED_BYTES {
			return Err(StoreError::Capacity);
		}
		self.0.execute(
			"INSERT INTO power_modules(singleton,value) VALUES(1,?1)
            ON CONFLICT(singleton) DO UPDATE SET value=excluded.value",
			[value],
		)?;
		Ok(())
	}
	/// Appends opt-in message logger entries for `account`, pruning oldest rows first to enforce
	/// both the 500-row and 1 MiB per-account caps.
	pub fn append_message_logs(
		&mut self,
		account: Id,
		entries: &[model::LoggedMessageEntry],
	) -> Result<()> {
		if account.0 == 0 {
			return Err(StoreError::Capacity);
		}
		if entries.is_empty() {
			return Ok(());
		}
		let account_key = account.to_string();
		let transaction = self.0.transaction()?;
		{
			let mut insert = transaction.prepare(
				"INSERT INTO message_logs(account,message_id,channel_id,guild_id,author_id,author_name,timestamp,kind,content,before_content,ghost_ping)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
			)?;
			for raw in entries {
				let entry = raw.clamped();
				if !entry.is_valid() {
					return Err(StoreError::Capacity);
				}
				let (kind, before_content, content) = match &entry.kind {
					model::LoggedMessageKind::Deleted => ("deleted", None, entry.content.as_str()),
					model::LoggedMessageKind::GhostPing => {
						("ghost_ping", None, entry.content.as_str())
					}
					model::LoggedMessageKind::Edited { before, after } => {
						("edited", Some(before.as_str()), after.as_str())
					}
				};
				insert.execute(params![
					account_key,
					entry.message_id.to_string(),
					entry.channel_id.to_string(),
					entry.guild_id.map(|id| id.to_string()),
					entry.author_id.to_string(),
					entry.author_name,
					entry.timestamp,
					kind,
					content,
					before_content,
					i64::from(entry.is_ghost_ping()),
				])?;
			}
		}
		// Enforce row cap oldest-first.
		transaction.execute(
			"DELETE FROM message_logs WHERE account=?1 AND seq NOT IN (
                SELECT seq FROM message_logs WHERE account=?1 ORDER BY seq DESC LIMIT ?2
             )",
			params![account_key, model::message_log::MAX_LOG_ENTRIES as i64],
		)?;
		// Enforce byte cap oldest-first across the remaining rows for this account.
		let prune_up_to: Option<i64> = {
			let mut query = transaction.prepare(
				"SELECT seq,
                        length(CAST(author_name AS BLOB))
                        + length(CAST(content AS BLOB))
                        + coalesce(length(CAST(before_content AS BLOB)), 0)
                 FROM message_logs
                 WHERE account=?1
                 ORDER BY seq DESC",
			)?;
			let mut rows = query.query([&account_key])?;
			let mut total_bytes: usize = 0;
			let mut cutoff = None;
			while let Some(row) = rows.next()? {
				let seq: i64 = row.get(0)?;
				let payload_bytes = usize::try_from(row.get::<_, i64>(1)?.max(0)).unwrap_or(0);
				let row_bytes =
					model::message_log::LOG_ENTRY_OVERHEAD_BYTES.saturating_add(payload_bytes);
				total_bytes = total_bytes.saturating_add(row_bytes);
				if total_bytes > model::message_log::MAX_LOG_BYTES {
					cutoff = Some(seq);
					break;
				}
			}
			cutoff
		};
		if let Some(seq) = prune_up_to {
			transaction.execute(
				"DELETE FROM message_logs WHERE account=?1 AND seq<=?2",
				params![account_key, seq],
			)?;
		}
		transaction.commit()?;
		Ok(())
	}
	/// Loads persisted message logger entries for `account`, oldest first, bounded by count and bytes.
	pub fn load_message_logs(&self, account: Id) -> Result<Vec<model::LoggedMessageEntry>> {
		if account.0 == 0 {
			return Ok(Vec::new());
		}
		let mut query = self.0.prepare(
			"SELECT message_id,channel_id,guild_id,author_id,author_name,timestamp,kind,content,before_content,ghost_ping
             FROM message_logs
             WHERE account=?1
               AND typeof(author_name)='text' AND length(CAST(author_name AS BLOB))<=128
               AND typeof(content)='text' AND length(CAST(content AS BLOB))<=4096
               AND (before_content IS NULL OR (typeof(before_content)='text' AND length(CAST(before_content AS BLOB))<=4096))
             ORDER BY seq DESC
             LIMIT ?2",
		)?;
		let mut rows = query.query(params![
			account.to_string(),
			model::message_log::MAX_LOG_ENTRIES as i64
		])?;
		let mut entries = Vec::new();
		let mut total_bytes: usize = 0;
		while let Some(row) = rows.next()? {
			let Ok(message_id) = row
				.get_ref(0)?
				.as_str()
				.ok()
				.and_then(|s| s.parse::<Id>().ok())
				.ok_or(())
			else {
				continue;
			};
			let Ok(channel_id) = row
				.get_ref(1)?
				.as_str()
				.ok()
				.and_then(|s| s.parse::<Id>().ok())
				.ok_or(())
			else {
				continue;
			};
			let guild_id = match row.get_ref(2)? {
				rusqlite::types::ValueRef::Null => None,
				rusqlite::types::ValueRef::Text(bytes) => {
					match std::str::from_utf8(bytes)
						.ok()
						.and_then(|s| s.parse::<Id>().ok())
					{
						Some(id) if id.0 != 0 => Some(id),
						_ => continue,
					}
				}
				_ => continue,
			};
			let Ok(author_id) = row
				.get_ref(3)?
				.as_str()
				.ok()
				.and_then(|s| s.parse::<Id>().ok())
				.ok_or(())
			else {
				continue;
			};
			let author_name: String = row.get(4)?;
			let timestamp: i64 = row.get(5)?;
			let Ok(kind_raw) = row.get_ref(6)?.as_str() else {
				continue;
			};
			let content: String = row.get(7)?;
			let before_content: Option<String> = row.get(8)?;
			let ghost_ping: bool = row.get::<_, i64>(9)? != 0;
			let kind = match kind_raw {
				"deleted" => model::LoggedMessageKind::Deleted,
				"ghost_ping" => model::LoggedMessageKind::GhostPing,
				"edited" => model::LoggedMessageKind::Edited {
					before: before_content.unwrap_or_default(),
					after: content.clone(),
				},
				_ => continue,
			};
			let entry = model::LoggedMessageEntry {
				message_id,
				channel_id,
				guild_id,
				author_id,
				author_name,
				timestamp,
				kind,
				content,
				ghost_ping,
			}
			.clamped();
			if !entry.is_valid() {
				continue;
			}
			let next_bytes = total_bytes.saturating_add(entry.bytes());
			if next_bytes > model::message_log::MAX_LOG_BYTES {
				break;
			}
			total_bytes = next_bytes;
			entries.push(entry);
		}
		entries.reverse();
		Ok(entries)
	}
	/// Removes all persisted message logger entries for `account`.
	pub fn clear_message_logs(&mut self, account: Id) -> Result<()> {
		if account.0 == 0 {
			return Ok(());
		}
		self.0.execute(
			"DELETE FROM message_logs WHERE account=?1",
			[account.to_string()],
		)?;
		self.0
			.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA incremental_vacuum(64);")?;
		Ok(())
	}
	/// Loads saved message bookmarks for `account`, newest first, bounded by count and bytes.
	pub fn load_bookmarks(&self, account: Id) -> Result<Vec<model::MessageBookmark>> {
		if account.0 == 0 {
			return Ok(Vec::new());
		}
		let mut query = self.0.prepare(
			"SELECT message_id,channel_id,guild_id,author_name,channel_name,excerpt,saved_at_unix_ms,reminder_note
             FROM message_bookmarks
             WHERE account=?1
               AND typeof(author_name)='text' AND length(CAST(author_name AS BLOB))<=128
               AND typeof(channel_name)='text' AND length(CAST(channel_name AS BLOB))<=128
               AND typeof(excerpt)='text' AND length(CAST(excerpt AS BLOB))<=512
               AND typeof(reminder_note)='text' AND length(CAST(reminder_note AS BLOB))<=256
             ORDER BY saved_at_unix_ms DESC, length(message_id) DESC, message_id DESC
             LIMIT ?2",
		)?;
		let mut rows = query.query(params![
			account.to_string(),
			model::bookmarks::MAX_BOOKMARKS as i64
		])?;
		let mut bookmarks = Vec::new();
		let mut total_bytes: usize = 0;
		while let Some(row) = rows.next()? {
			let Ok(message_id) = row
				.get_ref(0)?
				.as_str()
				.ok()
				.and_then(|s| s.parse::<Id>().ok())
				.ok_or(())
			else {
				continue;
			};
			let Ok(channel_id) = row
				.get_ref(1)?
				.as_str()
				.ok()
				.and_then(|s| s.parse::<Id>().ok())
				.ok_or(())
			else {
				continue;
			};
			let guild_id = match row.get_ref(2)? {
				rusqlite::types::ValueRef::Null => None,
				rusqlite::types::ValueRef::Text(bytes) => {
					match std::str::from_utf8(bytes)
						.ok()
						.and_then(|s| s.parse::<Id>().ok())
					{
						Some(id) if id.0 != 0 => Some(id),
						_ => continue,
					}
				}
				_ => continue,
			};
			let author_name: String = row.get(3)?;
			let channel_name: String = row.get(4)?;
			let excerpt: String = row.get(5)?;
			let saved_at_raw: i64 = row.get(6)?;
			let saved_at_unix_ms = u64::try_from(saved_at_raw.max(0)).unwrap_or(0);
			let reminder_note: String = row.get(7)?;
			let mut bookmark = model::MessageBookmark {
				message_id,
				channel_id,
				guild_id,
				author_name,
				channel_name,
				excerpt,
				saved_at_unix_ms,
				reminder_note,
			};
			bookmark.sanitize();
			if !bookmark.is_valid() {
				continue;
			}
			let next_bytes = total_bytes.saturating_add(bookmark.bytes());
			if next_bytes > model::bookmarks::MAX_BOOKMARKS_TOTAL_BYTES {
				break;
			}
			total_bytes = next_bytes;
			bookmarks.push(bookmark);
		}
		Ok(bookmarks)
	}
	/// Inserts or updates a bookmark for `account`, pruning oldest rows past 200 items or 256 KiB.
	pub fn upsert_bookmark(
		&mut self,
		account: Id,
		bookmark: &model::MessageBookmark,
	) -> Result<()> {
		if account.0 == 0 {
			return Err(StoreError::Capacity);
		}
		let entry = bookmark.sanitized();
		if !entry.is_valid() {
			return Err(StoreError::Capacity);
		}
		let account_key = account.to_string();
		let saved_at = i64::try_from(entry.saved_at_unix_ms).unwrap_or(i64::MAX);
		let transaction = self.0.transaction()?;
		transaction.execute(
			"INSERT INTO message_bookmarks(account,message_id,channel_id,guild_id,author_name,channel_name,excerpt,saved_at_unix_ms,reminder_note)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)
             ON CONFLICT(account,message_id) DO UPDATE SET
                 channel_id=excluded.channel_id,
                 guild_id=excluded.guild_id,
                 author_name=excluded.author_name,
                 channel_name=excluded.channel_name,
                 excerpt=excluded.excerpt,
                 saved_at_unix_ms=excluded.saved_at_unix_ms,
                 reminder_note=excluded.reminder_note",
			params![
				account_key,
				entry.message_id.to_string(),
				entry.channel_id.to_string(),
				entry.guild_id.map(|id| id.to_string()),
				entry.author_name,
				entry.channel_name,
				entry.excerpt,
				saved_at,
				entry.reminder_note,
			],
		)?;
		// Enforce 200-row cap oldest-first per account.
		transaction.execute(
			"DELETE FROM message_bookmarks WHERE account=?1 AND message_id NOT IN (
                SELECT message_id FROM message_bookmarks
                WHERE account=?1
                ORDER BY saved_at_unix_ms DESC, length(message_id) DESC, message_id DESC
                LIMIT ?2
             )",
			params![account_key, model::bookmarks::MAX_BOOKMARKS as i64],
		)?;
		// Enforce 256 KiB byte cap oldest-first across the remaining rows for this account.
		let prune_ids: Vec<String> = {
			let mut query = transaction.prepare(
				"SELECT message_id,
                        length(CAST(author_name AS BLOB))
                        + length(CAST(channel_name AS BLOB))
                        + length(CAST(excerpt AS BLOB))
                        + length(CAST(reminder_note AS BLOB))
                 FROM message_bookmarks
                 WHERE account=?1
                 ORDER BY saved_at_unix_ms DESC, length(message_id) DESC, message_id DESC",
			)?;
			let mut rows = query.query([&account_key])?;
			let mut total_bytes: usize = 0;
			let mut excess = Vec::new();
			while let Some(row) = rows.next()? {
				let id: String = row.get(0)?;
				let payload = usize::try_from(row.get::<_, i64>(1)?.max(0)).unwrap_or(0);
				let row_bytes = model::bookmarks::BOOKMARK_OVERHEAD_BYTES.saturating_add(payload);
				let next = total_bytes.saturating_add(row_bytes);
				if next > model::bookmarks::MAX_BOOKMARKS_TOTAL_BYTES {
					excess.push(id);
				} else {
					total_bytes = next;
				}
			}
			excess
		};
		if !prune_ids.is_empty() {
			let mut delete = transaction.prepare_cached(
				"DELETE FROM message_bookmarks WHERE account=?1 AND message_id=?2",
			)?;
			for id in prune_ids {
				delete.execute(params![account_key, id])?;
			}
		}
		transaction.commit()?;
		Ok(())
	}
	/// Removes one saved bookmark for `account`.
	pub fn remove_bookmark(&mut self, account: Id, message_id: Id) -> Result<()> {
		if account.0 == 0 || message_id.0 == 0 {
			return Ok(());
		}
		self.0.execute(
			"DELETE FROM message_bookmarks WHERE account=?1 AND message_id=?2",
			params![account.to_string(), message_id.to_string()],
		)?;
		Ok(())
	}
	fn load_flag(&self, sql: &str, default: bool) -> Result<bool> {
		let stored = self
			.0
			.query_row(sql, [], |row| {
				Ok(match row.get_ref(0)? {
					rusqlite::types::ValueRef::Integer(enabled @ 0..=1) => Some(enabled == 1),
					_ => None,
				})
			})
			.optional()?;
		match stored {
			None => Ok(default),
			Some(Some(enabled)) => Ok(enabled),
			Some(None) => Err(StoreError::Incompatible),
		}
	}
	/// Application-wide opt-in; an absent override never enables activity sharing.
	pub fn game_activity_enabled(&self) -> Result<bool> {
		self.load_flag("SELECT enabled FROM game_activity WHERE singleton=1", false)
	}
	pub fn save_game_activity_enabled(&self, enabled: bool) -> Result<()> {
		if enabled {
			self.0.execute(
				"INSERT INTO game_activity(singleton,enabled) VALUES(1,1)
                ON CONFLICT(singleton) DO UPDATE SET enabled=1",
				[],
			)?;
		} else {
			self.0
				.execute("DELETE FROM game_activity WHERE singleton=1", [])?;
		}
		Ok(())
	}
	/// Application-wide opt-out; an absent override keeps the tray icon enabled.
	pub fn minimize_to_tray(&self) -> Result<bool> {
		self.load_flag(
			"SELECT enabled FROM minimize_to_tray WHERE singleton=1",
			true,
		)
	}
	pub fn save_minimize_to_tray(&self, enabled: bool) -> Result<()> {
		if enabled {
			self.0
				.execute("DELETE FROM minimize_to_tray WHERE singleton=1", [])?;
		} else {
			self.0.execute(
				"INSERT INTO minimize_to_tray(singleton,enabled) VALUES(1,0)
                ON CONFLICT(singleton) DO UPDATE SET enabled=0",
				[],
			)?;
		}
		Ok(())
	}
	/// Application-wide settings survive account logout; missing override means defaults.
	pub fn reading_preferences(&self) -> Result<ReadingPreferences> {
		use rusqlite::types::ValueRef;
		let stored = self
			.0
			.query_row(
				"SELECT zoom_percent,sidebar_width,show_members,animate_gifs,hide_media_links,confirm_external_links,smooth_scrolling,scroll_speed_percent,show_members_dms,compact_messages,double_click_reaction,double_click_reaction_enabled FROM reading_preferences WHERE singleton=1",
				[],
				|row| {
					Ok(match (
						row.get_ref(0)?,
						row.get_ref(1)?,
						row.get_ref(2)?,
						row.get_ref(3)?,
						row.get_ref(4)?,
						row.get_ref(5)?,
						row.get_ref(6)?,
						row.get_ref(7)?,
						row.get_ref(8)?,
						row.get_ref(9)?,
						row.get_ref(10)?,
						row.get_ref(11)?,
					) {
						(
							ValueRef::Integer(zoom @ 50..=150),
							ValueRef::Integer(width @ 190..=360),
							ValueRef::Integer(members @ 0..=1),
							ValueRef::Integer(animate_gifs @ 0..=1),
							ValueRef::Integer(hide_media_links @ 0..=1),
							ValueRef::Integer(confirm_external_links @ 0..=1),
							ValueRef::Integer(smooth_scrolling @ 0..=1),
							ValueRef::Integer(scroll_speed_percent @ 25..=300),
							ValueRef::Integer(members_dms @ 0..=1),
							ValueRef::Integer(compact_messages @ 0..=1),
							ValueRef::Integer(double_click_reaction @ 0..=5),
							ValueRef::Integer(double_click_enabled @ 0..=1),
						) => Some(ReadingPreferences {
							zoom_percent: zoom as u16,
							sidebar_width: width as u16,
							show_members: members == 1,
							show_members_dms: members_dms == 1,
							compact_messages: compact_messages == 1,
							double_click_reaction: double_click_reaction as u8,
							double_click_reaction_enabled: double_click_enabled == 1,
							animate_gifs: animate_gifs == 1,
							hide_media_links: hide_media_links == 1,
							confirm_external_links: confirm_external_links == 1,
							smooth_scrolling: smooth_scrolling == 1,
							scroll_speed_percent: scroll_speed_percent as u16,
						}),
						_ => None,
					})
				},
			)
			.optional()?;
		match stored {
			None => Ok(ReadingPreferences::default()),
			Some(Some(preferences)) => Ok(preferences),
			Some(None) => Err(StoreError::Incompatible),
		}
	}
	pub fn save_reading_preferences(&self, preferences: ReadingPreferences) -> Result<()> {
		if !preferences.is_valid() {
			return Err(StoreError::Capacity);
		}
		// Each statement is one SQLite transaction; reset only removes this override.
		if preferences == ReadingPreferences::default() {
			self.0
				.execute("DELETE FROM reading_preferences WHERE singleton=1", [])?;
		} else {
			self.0.execute("INSERT INTO reading_preferences(singleton,zoom_percent,sidebar_width,show_members,animate_gifs,hide_media_links,confirm_external_links,smooth_scrolling,scroll_speed_percent,show_members_dms,compact_messages,double_click_reaction,double_click_reaction_enabled)
				VALUES(1,?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) ON CONFLICT(singleton) DO UPDATE SET
				zoom_percent=excluded.zoom_percent,sidebar_width=excluded.sidebar_width,show_members=excluded.show_members,animate_gifs=excluded.animate_gifs,hide_media_links=excluded.hide_media_links,confirm_external_links=excluded.confirm_external_links,smooth_scrolling=excluded.smooth_scrolling,scroll_speed_percent=excluded.scroll_speed_percent,show_members_dms=excluded.show_members_dms,compact_messages=excluded.compact_messages,double_click_reaction=excluded.double_click_reaction,double_click_reaction_enabled=excluded.double_click_reaction_enabled",
				params![preferences.zoom_percent, preferences.sidebar_width, preferences.show_members, preferences.animate_gifs, preferences.hide_media_links, preferences.confirm_external_links, preferences.smooth_scrolling, preferences.scroll_speed_percent, preferences.show_members_dms, preferences.compact_messages, preferences.double_click_reaction, preferences.double_click_reaction_enabled])?;
		}
		Ok(())
	}
	/// One account-independent application preference. System deletes the override.
	pub fn appearance(&self) -> Result<Appearance> {
		match self
			.0
			.query_row("SELECT theme FROM appearance WHERE singleton=1", [], |r| {
				r.get::<_, String>(0)
			})
			.optional()?
			.as_deref()
		{
			None => Ok(Appearance::System),
			Some("light") => Ok(Appearance::Light),
			Some("dark") => Ok(Appearance::Dark),
			Some(_) => Err(StoreError::Incompatible),
		}
	}
	pub fn save_appearance(&self, appearance: Appearance) -> Result<()> {
		match appearance {
			Appearance::System => {
				self.0.execute("DELETE FROM appearance", [])?;
			}
			Appearance::Light | Appearance::Dark => {
				let theme = if appearance == Appearance::Light {
					"light"
				} else {
					"dark"
				};
				self.0.execute("INSERT INTO appearance VALUES(1,?1) ON CONFLICT(singleton) DO UPDATE SET theme=excluded.theme", [theme])?;
			}
		}
		Ok(())
	}
	/// Recolour preset key (see the UI crate's theme variants); `None` means the default.
	pub fn theme_variant(&self) -> Result<Option<String>> {
		let value: Option<Option<String>> = self
			.0
			.query_row(
				"SELECT CASE WHEN typeof(variant)='text' AND length(CAST(variant AS BLOB)) BETWEEN 1 AND 32 THEN variant ELSE NULL END FROM theme_variant WHERE singleton=1",
				[],
				|r| r.get(0),
			)
			.optional()?;
		match value {
			None => Ok(None),
			Some(Some(variant)) => Ok(Some(variant)),
			Some(None) => Err(StoreError::Incompatible),
		}
	}
	pub fn save_theme_variant(&self, variant: Option<&str>) -> Result<()> {
		match variant {
			None => {
				self.0.execute("DELETE FROM theme_variant", [])?;
			}
			Some(variant) if (1..=32).contains(&variant.len()) => {
				self.0.execute("INSERT INTO theme_variant VALUES(1,?1) ON CONFLICT(singleton) DO UPDATE SET variant=excluded.variant", [variant])?;
			}
			Some(_) => return Err(StoreError::Capacity),
		}
		Ok(())
	}
	/// Apply a bounded changed-row batch while retaining exactly the current window IDs.
	/// `start`: the saved window reaches the channel's first message.
	pub fn save_changes(
		&mut self,
		account: Id,
		channel: Id,
		messages: &[Message],
		retained: &[Id],
		start: bool,
	) -> Result<()> {
		if retained.len() > 500
			|| messages.len() > 500
			|| messages.iter().map(Message::bytes).sum::<usize>() > MAX_WINDOW_BYTES
		{
			return Err(StoreError::Capacity);
		}
		let retained: std::collections::BTreeSet<_> = retained.iter().copied().collect();
		let existing = self.load_channel(account, channel)?;
		let mut window: BTreeMap<_, _> = existing
			.iter()
			.filter(|m| retained.contains(&m.id))
			.map(|m| (m.id, m))
			.collect();
		for message in messages {
			if !retained.contains(&message.id) {
				return Err(StoreError::Capacity);
			}
			window.insert(message.id, message);
		}
		self.save_channel_loaded(
			account,
			channel,
			&window.into_values().collect::<Vec<_>>(),
			&existing,
			start,
		)
	}
	/// `start`: the saved window reaches the channel's first message.
	pub fn save_channel(
		&mut self,
		account: Id,
		channel: Id,
		messages: &[Message],
		start: bool,
	) -> Result<()> {
		if messages.len() > 500 {
			return Err(StoreError::Capacity);
		}
		let existing = self.load_channel(account, channel)?;
		self.save_channel_loaded(
			account,
			channel,
			&messages.iter().collect::<Vec<_>>(),
			&existing,
			start,
		)
	}
	fn save_channel_loaded(
		&mut self,
		account: Id,
		channel: Id,
		messages: &[&Message],
		existing: &[Message],
		start: bool,
	) -> Result<()> {
		if messages.len() > 500
			|| messages
				.iter()
				.map(|message| message.bytes())
				.sum::<usize>()
				> MAX_WINDOW_BYTES
			|| messages.iter().any(|m| {
				m.channel != channel
					|| (m.reply_deleted
						&& (!matches!(m.kind, 19 | 23)
							|| !m.reply_to.is_some_and(|id| id.0 > 0 && id < m.id)))
					|| !model::valid_mentions(&m.mentions)
					|| m.ephemeral || m.flags & 64 != 0
					|| m.application_id.is_some_and(|id| id.0 == 0)
					|| !model::valid_stickers(&m.sticker_items, model::MAX_MESSAGE_STICKERS)
					|| !model::valid_components(&m.components)
					|| !model::valid_embeds(&m.embeds)
					|| !model::valid_attachments(&m.attachments)
					|| m.reactions
						.as_ref()
						.is_some_and(|reactions| !model::valid_reactions(reactions))
			}) {
			return Err(StoreError::Capacity);
		}
		// Compare on the storage worker; unchanged rows need no serialization or write.
		let transaction = self.0.transaction()?;
		let account = account.to_string();
		let channel = channel.to_string();
		let retained: std::collections::BTreeSet<_> = messages.iter().map(|m| m.id).collect();
		let previous: BTreeMap<_, _> = existing.iter().map(|m| (m.id, m)).collect();
		let mut deleted = false;
		{
			let mut delete = transaction
				.prepare_cached("DELETE FROM messages WHERE account=?1 AND channel=?2 AND id=?3")?;
			for message in existing {
				if !retained.contains(&message.id) {
					deleted |=
						delete.execute(params![account, channel, message.id.to_string()])? > 0;
				}
			}
		}
		let mut insert = transaction.prepare_cached(
            "INSERT OR REPLACE INTO messages(account,channel,id,author,name,content,edited,reply,unsupported,avatar,discriminator,embeds,embeds_suppressed,attachments,mentions,extra_content,message_kind,reply_deleted,webhook,account_kind,forwarded,author_roles,author_nick,components,application_id,original_flags,sticker_items,interaction,reactions,verified_bot) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24,?25,?26,?27,?28,?29,?30)")?;
		for message in messages {
			if previous
				.get(&message.id)
				.is_some_and(|old| *old == *message)
			{
				continue;
			}
			fn serialize_list<T: serde::Serialize>(
				items: &[T],
				limit: usize,
			) -> Result<std::borrow::Cow<'static, str>> {
				if items.is_empty() {
					return Ok(std::borrow::Cow::Borrowed("[]"));
				}
				let json = serde_json::to_string(items).map_err(|_| StoreError::Incompatible)?;
				if json.len() > limit {
					return Err(StoreError::Capacity);
				}
				Ok(std::borrow::Cow::Owned(json))
			}
			let mentions = serialize_list(&message.mentions, 128 * 1024)?;
			if message.author_roles.len() > model::permissions::MAX_MEMBER_ROLES
				|| message.author_roles.iter().any(|role| role.0 == 0)
			{
				return Err(StoreError::Capacity);
			}
			if message.author_roles.len() > 1 {
				let mut seen = BTreeSet::new();
				if message.author_roles.iter().any(|role| !seen.insert(*role)) {
					return Err(StoreError::Capacity);
				}
			}
			let author_roles = serialize_list(&message.author_roles, 16 * 1024)?;
			if message
				.author_nick
				.as_ref()
				.is_some_and(|nick| nick.len() > 512)
			{
				return Err(StoreError::Capacity);
			}
			let sticker_items = serialize_list(&message.sticker_items, 32768)?;
			let interaction = message
				.interaction
				.as_deref()
				.map(serde_json::to_string)
				.transpose()
				.map_err(|_| StoreError::Incompatible)?;
			if interaction.as_ref().is_some_and(|json| json.len() > 4096) {
				return Err(StoreError::Capacity);
			}
			let reactions = message
				.reactions
				.as_ref()
				.map(serde_json::to_string)
				.transpose()
				.map_err(|_| StoreError::Incompatible)?;
			if reactions.as_ref().is_some_and(|json| json.len() > 16384) {
				return Err(StoreError::Capacity);
			}
			let components = serialize_list(&message.components, MAX_MEDIA_JSON)?;
			let embeds = serialize_list(&message.embeds, MAX_MEDIA_JSON)?;
			let attachments = serialize_list(&message.attachments, MAX_MEDIA_JSON)?;
			let verified_bot = message.author.kind == model::AccountKind::VerifiedBot;
			let account_kind = if verified_bot {
				model::AccountKind::Bot
			} else {
				message.author.kind
			};
			insert.execute(params![
				account,
				channel,
				message.id.to_string(),
				message.author.id.to_string(),
				message.author.name,
				message.content,
				message.edited,
				message.reply_to.map(|id| id.to_string()),
				message.unsupported,
				message.author.avatar,
				message.author.discriminator,
				embeds.as_ref(),
				message.embeds_suppressed,
				attachments.as_ref(),
				mentions.as_ref(),
				message.extra_content.bits(),
				message.kind,
				message.reply_deleted,
				message.author.webhook,
				account_kind as u8,
				message.forwarded,
				author_roles.as_ref(),
				message.author_nick.as_deref(),
				components.as_ref(),
				message.application_id.map(|id| id.to_string()),
				message.flags.to_string(),
				sticker_items.as_ref(),
				interaction,
				reactions,
				verified_bot,
			])?;
		}
		drop(insert);
		transaction.execute("INSERT INTO channels VALUES(?1,?2,unixepoch('subsec')*1000) ON CONFLICT(account,channel) DO UPDATE SET touched=excluded.touched",params![account,channel])?;
		// The start holds only while the window still begins at the same first message.
		match messages
			.iter()
			.map(|message| message.id)
			.min()
			.filter(|_| start)
		{
			Some(first) => transaction.execute(
				"INSERT OR REPLACE INTO history_starts VALUES(?1,?2,?3)",
				params![account, channel, first.to_string()],
			)?,
			None => transaction.execute(
				"DELETE FROM history_starts WHERE account=?1 AND channel=?2",
				params![account, channel],
			)?,
		};
		// Global limit: 20 channel windows, 10000 messages AND 48 MiB content, below the 64 MiB database page ceiling.
		loop {
			let channels: i64 =
				transaction.query_row("SELECT count(*) FROM channels", [], |row| row.get(0))?;
			let page_count: i64 =
				transaction.pragma_query_value(None, "page_count", |row| row.get(0))?;
			let free_pages: i64 =
				transaction.pragma_query_value(None, "freelist_count", |row| row.get(0))?;
			let page_size: i64 =
				transaction.pragma_query_value(None, "page_size", |row| row.get(0))?;
			let bytes = if page_count
				.saturating_sub(free_pages)
				.saturating_mul(page_size)
				<= 48 * 1024 * 1024
			{
				0
			} else {
				transaction.query_row("SELECT coalesce(sum(length(CAST(content AS BLOB))+length(CAST(name AS BLOB))+length(CAST(original_flags AS BLOB))+length(CAST(components AS BLOB))+length(CAST(sticker_items AS BLOB))+coalesce(length(CAST(application_id AS BLOB)),0)+length(CAST(embeds AS BLOB))+length(CAST(attachments AS BLOB))+length(CAST(mentions AS BLOB))+length(CAST(author_roles AS BLOB))+coalesce(length(CAST(author_nick AS BLOB)),0)+coalesce(length(CAST(interaction AS BLOB)),0)+coalesce(length(CAST(reactions AS BLOB)),0)+256),0) FROM messages",[],|row|row.get(0))?
			};
			if channels <= 20 && bytes <= 48 * 1024 * 1024 {
				break;
			}
			let Some((a, c)): Option<(String, String)> = transaction
				.query_row(
					"SELECT account,channel FROM channels ORDER BY touched,account,channel LIMIT 1",
					[],
					|r| Ok((r.get(0)?, r.get(1)?)),
				)
				.optional()?
			else {
				break;
			};
			transaction.execute(
				"DELETE FROM messages WHERE account=?1 AND channel=?2",
				params![a, c],
			)?;
			transaction.execute(
				"DELETE FROM channels WHERE account=?1 AND channel=?2",
				params![a, c],
			)?;
			transaction.execute(
				"DELETE FROM history_starts WHERE account=?1 AND channel=?2",
				params![a, c],
			)?;
			deleted = true;
		}
		transaction.commit()?;
		if deleted {
			self.0.execute_batch("PRAGMA incremental_vacuum(64);")?;
		}
		Ok(())
	}
	/// Whether a cached window that begins with `messages` reaches the channel's first message.
	pub fn history_start(&self, account: Id, channel: Id, messages: &[Message]) -> Result<bool> {
		let Some(first) = messages.iter().map(|message| message.id).min() else {
			return Ok(false);
		};
		let saved: Option<String> = self
			.0
			.query_row(
				"SELECT first FROM history_starts WHERE account=?1 AND channel=?2",
				params![account.to_string(), channel.to_string()],
				|row| row.get(0),
			)
			.optional()?;
		Ok(saved.is_some_and(|saved| saved.parse::<Id>().ok() == Some(first)))
	}
	pub fn load_channel(&self, account: Id, channel: Id) -> Result<Vec<Message>> {
		let mut query = self.0.prepare_cached("SELECT id,author,name,content,edited,reply,unsupported,avatar,discriminator,embeds,embeds_suppressed,attachments,mentions,extra_content,message_kind,reply_deleted,webhook,account_kind,forwarded,author_roles,author_nick,components,application_id,original_flags,sticker_items,interaction,reactions,verified_bot FROM messages WHERE account=?1 AND channel=?2 ORDER BY length(id),id LIMIT 500")?;
		let mut rows = query.query(params![account.to_string(), channel.to_string()])?;
		let mut messages = Vec::new();
		let mut bytes = 0;
		while let Some(row) = rows.next()? {
			let mut account_kind = match row.get_ref(17)? {
				rusqlite::types::ValueRef::Integer(0) => model::AccountKind::Human,
				rusqlite::types::ValueRef::Integer(1) => model::AccountKind::Bot,
				rusqlite::types::ValueRef::Integer(2) => model::AccountKind::App,
				_ => return Err(StoreError::Incompatible),
			};
			match row.get_ref(27)? {
				rusqlite::types::ValueRef::Integer(0) => {}
				rusqlite::types::ValueRef::Integer(1)
					if account_kind == model::AccountKind::Bot =>
				{
					account_kind = model::AccountKind::VerifiedBot;
				}
				_ => return Err(StoreError::Incompatible),
			}
			let webhook = match row.get_ref(16)? {
				rusqlite::types::ValueRef::Integer(0) => false,
				rusqlite::types::ValueRef::Integer(1) => true,
				_ => return Err(StoreError::Incompatible),
			};
			let reply_deleted = match row.get_ref(15)? {
				rusqlite::types::ValueRef::Integer(0) => false,
				rusqlite::types::ValueRef::Integer(1) => true,
				_ => return Err(StoreError::Incompatible),
			};
			let extra_content = row
				.get_ref(13)?
				.as_i64()
				.ok()
				.and_then(|bits| u8::try_from(bits).ok())
				.and_then(model::ExtraContent::from_bits)
				.ok_or(StoreError::Incompatible)?;
			// Inspect borrowed SQLite fields before allocating attacker-controlled cache strings.
			for (column, maximum) in [
				(0, 20),
				(1, 20),
				(2, 512),
				(3, 64 * 1024),
				(9, MAX_MEDIA_JSON),
				(11, MAX_MEDIA_JSON),
				(12, 128 * 1024),
				(19, 16 * 1024),
				(21, MAX_MEDIA_JSON),
				(23, 20),
				(24, 32768),
			] {
				if row
					.get_ref(column)?
					.as_str()
					.map_err(|_| StoreError::Incompatible)?
					.len() > maximum
				{
					return Err(StoreError::Capacity);
				}
			}
			for (column, maximum) in [(5, 20), (7, 34), (20, 512), (22, 20), (25, 4096)] {
				let value = row.get_ref(column)?;
				if !matches!(value, rusqlite::types::ValueRef::Null)
					&& value.as_str().map_err(|_| StoreError::Incompatible)?.len() > maximum
				{
					return Err(StoreError::Capacity);
				}
			}
			fn parse_json_col<W: serde::de::DeserializeOwned, T>(
				row: &rusqlite::Row<'_>,
				column: usize,
				into_vec: fn(W) -> Vec<T>,
			) -> Result<Vec<T>> {
				let raw = row
					.get_ref(column)?
					.as_str()
					.map_err(|_| StoreError::Incompatible)?;
				if raw == "[]" {
					return Ok(Vec::new());
				}
				serde_json::from_str::<W>(raw)
					.map(into_vec)
					.map_err(|_| StoreError::Incompatible)
			}
			let embeds = parse_json_col::<CachedEmbeds, _>(row, 9, |w| w.0)?;
			let attachments = parse_json_col::<model::AttachmentList, _>(row, 11, |w| w.0)?;
			let mentions = parse_json_col::<CachedMentions, _>(row, 12, |w| w.0)?;
			if !model::valid_mentions(&mentions)
				|| !model::valid_embeds(&embeds)
				|| !model::valid_attachments(&attachments)
			{
				return Err(StoreError::Capacity);
			}
			let parse_id_col = |column: usize| -> Result<Id> {
				row.get_ref(column)?
					.as_str()
					.map_err(|_| StoreError::Incompatible)?
					.parse::<Id>()
					.map_err(|_| StoreError::Incompatible)
			};
			let parse_opt_id_col = |column: usize| -> Result<Option<Id>> {
				match row.get_ref(column)? {
					rusqlite::types::ValueRef::Null => Ok(None),
					value => value
						.as_str()
						.map_err(|_| StoreError::Incompatible)?
						.parse::<Id>()
						.map(Some)
						.map_err(|_| StoreError::Incompatible),
				}
			};
			let roles_raw = row
				.get_ref(19)?
				.as_str()
				.map_err(|_| StoreError::Incompatible)?;
			let author_roles = if roles_raw == "[]" {
				Vec::new()
			} else {
				parse_author_roles(roles_raw)?
			};
			let author_nick = match row.get_ref(20)? {
				rusqlite::types::ValueRef::Null => None,
				rusqlite::types::ValueRef::Text(bytes) => {
					let nick = std::str::from_utf8(bytes).map_err(|_| StoreError::Incompatible)?;
					if nick.is_empty() {
						None
					} else {
						Some(nick.chars().take(128).collect())
					}
				}
				_ => return Err(StoreError::Incompatible),
			};
			let flags_text = row
				.get_ref(23)?
				.as_str()
				.map_err(|_| StoreError::Incompatible)?;
			if flags_text.is_empty() || !flags_text.bytes().all(|b| b.is_ascii_digit()) {
				return Err(StoreError::Incompatible);
			}
			let flags = flags_text
				.parse::<u64>()
				.map_err(|_| StoreError::Incompatible)?;
			if flags & 64 != 0 {
				return Err(StoreError::Incompatible);
			}
			let interaction = match row.get_ref(25)? {
				rusqlite::types::ValueRef::Null => None,
				rusqlite::types::ValueRef::Text(bytes) => {
					let interaction = serde_json::from_slice::<model::Interaction>(bytes)
						.map_err(|_| StoreError::Incompatible)?;
					if interaction.user.name.len() > 512 || interaction.command.len() > 256 {
						return Err(StoreError::Capacity);
					}
					Some(Box::new(interaction))
				}
				_ => return Err(StoreError::Incompatible),
			};
			let reactions = match row.get_ref(26)? {
				rusqlite::types::ValueRef::Null => None,
				rusqlite::types::ValueRef::Text(bytes) => {
					let text = std::str::from_utf8(bytes).map_err(|_| StoreError::Incompatible)?;
					if text.len() > 16384 {
						return Err(StoreError::Capacity);
					}
					let reactions = if text == "[]" {
						Vec::new()
					} else {
						let reactions = serde_json::from_str::<Vec<model::Reaction>>(text)
							.map_err(|_| StoreError::Incompatible)?;
						if !model::valid_reactions(&reactions) {
							return Err(StoreError::Incompatible);
						}
						reactions
					};
					Some(reactions)
				}
				_ => return Err(StoreError::Incompatible),
			};
			let sticker_items = parse_json_col::<
				model::StickerList<{ model::MAX_MESSAGE_STICKERS }>,
				_,
			>(row, 24, |w| w.0)?;
			let components = parse_json_col::<model::ComponentList, _>(row, 21, |w| w.0)?;
			let message = Message {
				poll: None,
				sticker_items,
				flags,
				ephemeral: false,
				loading: flags & model::MESSAGE_LOADING != 0,
				application_id: parse_opt_id_col(22)?,
				components,
				reactions,
				id: parse_id_col(0)?,
				channel,
				author: User {
					primary_guild: None,
					cosmetics: None,
					id: parse_id_col(1)?,
					name: row.get(2)?,
					avatar: row.get(7)?,
					webhook,
					kind: account_kind,
					discriminator: row.get(8)?,
				},
				content: row.get(3)?,
				edited: row.get(4)?,
				edited_at: None,
				reply_to: parse_opt_id_col(5)?,
				unsupported: row.get(6)?,
				extra_content,
				kind: row.get(14)?,
				reply_deleted,
				forwarded: row.get(18)?,
				interaction,
				nonce: None,
				revision: 0,
				embeds,
				author_nick,
				author_roles,
				mention_roles: vec![],
				mention_everyone: false,
				suppress_notifications: false,
				tts: false,
				mentions,
				embeds_suppressed: row.get(10)?,
				attachments,
			};
			if message.reply_deleted
				&& (!matches!(message.kind, 19 | 23)
					|| !message
						.reply_to
						.is_some_and(|id| id.0 > 0 && id < message.id))
			{
				return Err(StoreError::Incompatible);
			}
			bytes += message.bytes();
			if bytes > MAX_WINDOW_BYTES {
				return Err(StoreError::Capacity);
			}
			messages.push(message);
		}
		Ok(messages)
	}
	pub fn save_draft(&mut self, account: Id, channel: Id, content: &str) -> Result<()> {
		if content.len() > 8192 {
			return Err(StoreError::Capacity);
		}
		let account = account.to_string();
		let channel = channel.to_string();
		let transaction = self.0.transaction()?;
		transaction.execute(
			"DELETE FROM drafts WHERE account=?1 AND channel=?2",
			params![account, channel],
		)?;
		if !content.is_empty() {
			transaction.execute(
				"INSERT INTO drafts VALUES(?1,?2,?3)",
				params![account, channel, content],
			)?;
		}
		let (count, bytes): (i64, i64) = transaction.query_row(
			"SELECT count(*),coalesce(sum(length(CAST(content AS BLOB))),0) FROM drafts",
			[],
			|r| Ok((r.get(0)?, r.get(1)?)),
		)?;
		if count > 64 || bytes > 2 * 1024 * 1024 {
			return Err(StoreError::Capacity);
		}
		transaction.commit()?;
		Ok(())
	}
	pub fn load_drafts(&self, account: Id) -> Result<BTreeMap<Id, String>> {
		let mut query = self.0.prepare(
			"SELECT channel, CASE WHEN typeof(content)='text' AND length(CAST(content AS BLOB))<=8192 THEN content ELSE NULL END FROM drafts WHERE account=?1 LIMIT 64",
		)?;
		let rows = query.query_map([account.to_string()], |r| {
			Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?))
		})?;
		let mut drafts = BTreeMap::new();
		let mut bytes: usize = 0;
		for row in rows {
			let (id, content) = row?;
			let Some(content) = content else {
				return Err(StoreError::Capacity);
			};
			bytes = bytes.saturating_add(content.len());
			if bytes > 2 * 1024 * 1024 || content.len() > 8192 {
				return Err(StoreError::Capacity);
			}
			drafts.insert(id.parse().map_err(|_| StoreError::Incompatible)?, content);
		}
		Ok(drafts)
	}
	pub fn clear_history(&mut self, account: Id) -> Result<()> {
		let account = account.to_string();
		let transaction = self.0.transaction()?;
		transaction.execute("DELETE FROM messages WHERE account=?1", [&account])?;
		transaction.execute("DELETE FROM channels WHERE account=?1", [&account])?;
		transaction.execute("DELETE FROM history_starts WHERE account=?1", [&account])?;
		transaction.execute(
			"DELETE FROM workspace_snapshot WHERE account=?1",
			[&account],
		)?;
		transaction.commit()?;
		self.0
			.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA incremental_vacuum(64);")?;
		Ok(())
	}
	pub fn delete_messages(&mut self, account: Id, channel: Id, ids: &[Id]) -> Result<()> {
		if ids.len() > 100 || account.0 == 0 || channel.0 == 0 || ids.iter().any(|id| id.0 == 0) {
			return Err(StoreError::Capacity);
		}
		let account = account.to_string();
		let channel = channel.to_string();
		let transaction = self.0.transaction()?;
		{
			let mut statement = transaction
				.prepare_cached("DELETE FROM messages WHERE account=?1 AND channel=?2 AND id=?3")?;
			for id in ids {
				statement.execute(params![account, channel, id.to_string()])?;
			}
		}
		transaction.commit()?;
		self.0
			.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA incremental_vacuum(64);")?;
		Ok(())
	}
	/// Saved GIF favorites for one account, newest first. Rejected rows are skipped.
	pub fn gif_favorites(&self, account: Id) -> Result<Vec<model::Gif>> {
		let mut statement = self.0.prepare(
			"SELECT id,title,url,preview,width,height
             FROM gif_favorites
             WHERE account=?1
               AND typeof(id)='text' AND length(CAST(id AS BLOB))<=64
               AND typeof(title)='text' AND length(CAST(title AS BLOB))<=1024
               AND typeof(url)='text' AND length(CAST(url AS BLOB))<=512
               AND typeof(preview)='text' AND length(CAST(preview AS BLOB))<=512
             ORDER BY position
             LIMIT 100",
		)?;
		let rows = statement.query_map([account.to_string()], |row| {
			Ok(model::Gif {
				id: row.get(0)?,
				title: row.get(1)?,
				url: row.get(2)?,
				preview: row.get(3)?,
				width: row.get::<_, u32>(4)?,
				height: row.get::<_, u32>(5)?,
			})
		})?;
		let mut favorites = Vec::new();
		for gif in rows {
			let gif = gif?;
			if gif.valid()
				&& !favorites
					.iter()
					.any(|known: &model::Gif| known.id == gif.id)
			{
				favorites.push(gif);
			}
		}
		Ok(favorites)
	}
	/// Replaces the account's favorites atomically; the list is bounded like the in-memory one.
	pub fn save_gif_favorites(&mut self, account: Id, favorites: &[model::Gif]) -> Result<()> {
		if favorites.len() > model::MAX_GIF_FAVORITES || !favorites.iter().all(model::Gif::valid) {
			return Err(StoreError::Capacity);
		}
		let account = account.to_string();
		let transaction = self.0.transaction()?;
		transaction.execute("DELETE FROM gif_favorites WHERE account=?1", [&account])?;
		{
			let mut insert = transaction
				.prepare_cached("INSERT INTO gif_favorites VALUES(?1,?2,?3,?4,?5,?6,?7,?8)")?;
			for (position, gif) in favorites.iter().enumerate() {
				insert.execute(rusqlite::params![
					account,
					position as i64,
					gif.id,
					gif.title,
					gif.url,
					gif.preview,
					gif.width,
					gif.height
				])?;
			}
		}
		transaction.commit()?;
		Ok(())
	}
	/// Switcher roster, most recently used first. Damaged rows are skipped, never fatal.
	pub fn accounts(&self) -> Result<Vec<model::SavedAccount>> {
		Ok(Self::ordered_accounts_from(&self.0)?.0)
	}
	/// Valid rows newest first, bounded, plus the IDs of every row that cannot produce a
	/// usable account. Filtering happens before the bound, so a row the switcher could never
	/// offer — a damaged ID or avatar written outside this client — cannot hide a real one.
	fn ordered_accounts_from(
		connection: &Connection,
	) -> Result<(Vec<model::SavedAccount>, Vec<String>)> {
		let mut query = connection.prepare(
			"SELECT account,name,display,avatar,discriminator,has_token FROM accounts ORDER BY touched DESC,account",
		)?;
		let mut rows = query.query([])?;
		let mut accounts = Vec::new();
		let mut damaged = Vec::new();
		while let Some(row) = rows.next()? {
			let stored: String = row.get(0)?;
			let account = stored.parse::<Id>().ok().map(|id| {
				Ok::<_, rusqlite::Error>(model::SavedAccount {
					id,
					name: row.get(1)?,
					display: row.get(2)?,
					avatar: row.get(3)?,
					discriminator: row.get::<_, i64>(4)?.clamp(0, 9999) as u16,
					has_token: row.get::<_, i64>(5)? == 1,
				})
			});
			match account {
				Some(account) if account.as_ref().is_ok_and(model::SavedAccount::is_valid) => {
					accounts.push(account?);
				}
				_ => damaged.push(stored),
			}
		}
		accounts.truncate(model::MAX_SAVED_ACCOUNTS);
		Ok((accounts, damaged))
	}
	/// Records whether the credential store holds this account's own entry. Separate from
	/// `save_account` so an identity refresh can never claim a token that was never written.
	pub fn set_account_token(&self, account: Id, has_token: bool) -> Result<()> {
		self.0.execute(
			"UPDATE accounts SET has_token=?2 WHERE account=?1",
			params![account.to_string(), i64::from(has_token)],
		)?;
		Ok(())
	}
	/// Remembers one account and returns the IDs pruned to keep the roster bounded.
	/// Callers own removing the pruned accounts' credential-store entries.
	pub fn save_account(&mut self, account: &model::SavedAccount) -> Result<Vec<Id>> {
		if !account.is_valid() {
			return Err(StoreError::Capacity);
		}
		let transaction = self.0.transaction()?;
		transaction.execute(
			"INSERT INTO accounts(account,name,display,avatar,discriminator,touched) VALUES(?1,?2,?3,?4,?5,
             MAX(unixepoch('subsec')*1000,(SELECT IFNULL(MAX(touched),0)+1 FROM accounts)))
             ON CONFLICT(account) DO UPDATE SET name=excluded.name,display=excluded.display,avatar=excluded.avatar,discriminator=excluded.discriminator,touched=excluded.touched",
			params![
				account.id.to_string(),
				account.name,
				account.display,
				account.avatar,
				account.discriminator
			],
		)?;
		// Keep the newest valid rows and drop everything else, damaged rows included, so a row
		// that cannot be offered never costs a real account its place.
		let (keep, damaged) = Self::ordered_accounts_from(&transaction)?;
		let keep: std::collections::BTreeSet<Id> = keep.into_iter().map(|a| a.id).collect();
		let mut pruned = Vec::new();
		{
			let mut query = transaction.prepare("SELECT account FROM accounts")?;
			let mut rows = query.query([])?;
			while let Some(row) = rows.next()? {
				let stored: String = row.get(0)?;
				match stored.parse::<Id>() {
					Ok(id) if keep.contains(&id) => {}
					Ok(id) => pruned.push(id),
					Err(_) => {}
				}
			}
		}
		for id in pruned.iter().map(Id::to_string).chain(damaged) {
			transaction.execute("DELETE FROM accounts WHERE account=?1", [id])?;
		}
		transaction.commit()?;
		Ok(pruned)
	}
	pub fn forget_account(&mut self, account: Id) -> Result<()> {
		let account = account.to_string();
		let transaction = self.0.transaction()?;
		for table in [
			"messages",
			"channels",
			"history_starts",
			"drafts",
			"gif_favorites",
			"channel_preferences",
			"account_presence",
			"message_logs",
			"message_bookmarks",
			"workspace_snapshot",
			"accounts",
		] {
			transaction.execute(&format!("DELETE FROM {table} WHERE account=?1"), [&account])?;
		}
		transaction.commit()?;
		self.0
			.execute_batch("PRAGMA wal_checkpoint(TRUNCATE); PRAGMA incremental_vacuum(64);")?;
		Ok(())
	}
}
#[cfg(test)]
mod tests {
	#[test]
	fn custom_font_migration_preserves_saved_data_and_accepts_cjk_sizes() {
		let connection = rusqlite::Connection::open_in_memory().unwrap();
		connection.execute_batch("PRAGMA user_version=26;
            CREATE TABLE custom_font(
                singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                name TEXT NOT NULL CHECK(typeof(name)='text' AND length(CAST(name AS BLOB)) BETWEEN 1 AND 128),
                data BLOB NOT NULL CHECK(typeof(data)='blob' AND length(data) BETWEEN 1 AND 8388608));
            INSERT INTO custom_font VALUES(1,'Saved',X'010203');").unwrap();
		let store = super::LocalStore::initialize(connection).unwrap();
		assert_eq!(
			store.custom_font().unwrap(),
			Some(("Saved".into(), vec![1, 2, 3]))
		);
		let bytes = vec![0; 20 * 1024 * 1024];
		store.save_custom_font(Some(("CJK", &bytes))).unwrap();
		assert_eq!(store.custom_font().unwrap().unwrap().1, bytes);
		assert_eq!(
			store.save_custom_font(Some(("Oversized", &vec![0; 32 * 1024 * 1024 + 1]))),
			Err(super::StoreError::Capacity)
		);
		assert_eq!(store.custom_font().unwrap().unwrap().0, "CJK");
	}

	#[test]
	fn data_directory_override_is_absolute_and_never_falls_back() {
		let default = std::env::temp_dir();
		assert!(default.is_absolute());
		assert_eq!(
			resolve_data_dir(None, Some(default.clone())),
			Ok(default.clone())
		);
		let configured = default.join("mashcord-development");
		assert_eq!(
			resolve_data_dir(Some(configured.clone().into_os_string()), None),
			Ok(configured)
		);
		assert_eq!(
			resolve_data_dir(Some(OsString::new()), Some(default.clone())),
			Err(StoreError::Unavailable)
		);
		assert_eq!(
			resolve_data_dir(Some(OsString::from("relative")), Some(default)),
			Err(StoreError::Unavailable)
		);
	}

	#[cfg(feature = "development-data")]
	#[cfg(unix)]
	#[test]
	fn existing_data_directory_permissions_are_preserved() {
		use std::os::unix::fs::PermissionsExt;
		let root = std::env::temp_dir().join(format!(
			"mashcord-existing-permissions-{}-{}",
			std::process::id(),
			std::time::SystemTime::now()
				.duration_since(std::time::UNIX_EPOCH)
				.unwrap()
				.as_nanos()
		));
		std::fs::create_dir(&root).unwrap();
		std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
		create_data_dir(&root).unwrap();
		assert_eq!(
			std::fs::metadata(&root).unwrap().permissions().mode() & 0o777,
			0o755
		);
		std::fs::remove_dir(root).unwrap();
	}

	#[cfg(not(feature = "development-data"))]
	#[test]
	fn changed_rows_preserve_retained_data_and_rollback_invalid_updates() {
		let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		for (account, channel, id) in [(1, 2, 10), (1, 2, 20), (1, 2, 30), (9, 2, 10), (1, 9, 10)] {
			store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES(?1,?2,?3,'4','Synthetic','original',0,0)", params![account.to_string(), channel.to_string(), id.to_string()]).unwrap();
		}
		let original = store.load_channel(Id(1), Id(2)).unwrap();
		let mut edited = original[1].clone();
		edited.content = "edited".into();
		edited.edited = true;
		let mut added = original[0].clone();
		added.id = Id(40);
		let mut superseded = edited.clone();
		superseded.content = "superseded".into();
		let retained = [Id(10), Id(20), Id(40)];
		store
			.save_changes(
				Id(1),
				Id(2),
				&[superseded, edited.clone(), added.clone()],
				&retained,
				false,
			)
			.unwrap();
		let expected = vec![original[0].clone(), edited.clone(), added];
		assert!(store.load_channel(Id(1), Id(2)).unwrap() == expected);
		assert_eq!(
			store.load_channel(Id(9), Id(2)).unwrap()[0].content,
			"original"
		);
		assert_eq!(
			store.load_channel(Id(1), Id(9)).unwrap()[0].content,
			"original"
		);
		// Invalid author metadata is discovered after deletions begin: roll them back too.
		edited.author_roles = vec![Id(0)];
		assert_eq!(
			store.save_changes(
				Id(1),
				Id(2),
				std::slice::from_ref(&edited),
				&[Id(20)],
				false
			),
			Err(StoreError::Capacity)
		);
		assert!(store.load_channel(Id(1), Id(2)).unwrap() == expected);
		edited.author_roles.clear();
		assert_eq!(
			store.save_changes(
				Id(1),
				Id(2),
				std::slice::from_ref(&edited),
				&[Id(10)],
				false
			),
			Err(StoreError::Capacity)
		);
		edited.ephemeral = true;
		assert_eq!(
			store.save_changes(
				Id(1),
				Id(2),
				std::slice::from_ref(&edited),
				&retained,
				false
			),
			Err(StoreError::Capacity)
		);
		edited.ephemeral = false;
		// The changed batch fits by itself, but its retained neighbors exceed the window budget.
		edited.content = "x".repeat(MAX_WINDOW_BYTES - edited.bytes() + edited.content.capacity());
		assert_eq!(edited.bytes(), MAX_WINDOW_BYTES);
		assert_eq!(
			store.save_changes(
				Id(1),
				Id(2),
				std::slice::from_ref(&edited),
				&retained,
				false
			),
			Err(StoreError::Capacity)
		);
		assert!(store.load_channel(Id(1), Id(2)).unwrap() == expected);
		store.save_changes(Id(1), Id(2), &[], &[], false).unwrap();
		assert!(store.load_channel(Id(1), Id(2)).unwrap().is_empty());
	}

	#[test]
	fn channel_order_index_upgrades_existing_cache_and_preserves_unsigned_ids() {
		let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		let ids = [9, 10, 99, 100, i64::MAX as u64 + 1, u64::MAX];
		for id in ids.into_iter().rev() {
			store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2',?1,'4','Synthetic','body',0,0)", [id.to_string()]).unwrap();
		}
		store
			.0
			.execute_batch("DROP INDEX messages_channel_order")
			.unwrap();
		let store = LocalStore::initialize(store.0).unwrap();
		for _ in 0..2 {
			assert_eq!(
				store
					.load_channel(Id(1), Id(2))
					.unwrap()
					.iter()
					.map(|m| m.id.0)
					.collect::<Vec<_>>(),
				ids
			);
			assert!(store.load_channel(Id(2), Id(2)).unwrap().is_empty());
		}
		let mut query = store.0.prepare("EXPLAIN QUERY PLAN SELECT id,content FROM messages WHERE account=?1 AND channel=?2 ORDER BY length(id),id LIMIT 500").unwrap();
		let plan = query
			.query_map(["1", "2"], |row| row.get::<_, String>(3))
			.unwrap()
			.collect::<rusqlite::Result<Vec<_>>>()
			.unwrap();
		assert!(
			plan.iter()
				.any(|step| step.contains("messages_channel_order")),
			"{plan:?}"
		);
		assert!(
			!plan.iter().any(|step| step.contains("TEMP B-TREE")),
			"{plan:?}"
		);
	}

	#[test]
	fn switcher_roster_orders_by_last_use_prunes_and_clears_with_the_account() {
		use super::{Id, LocalStore};
		let path =
			std::env::temp_dir().join(format!("mashcord-accounts-{}.sqlite", std::process::id()));
		let _ = std::fs::remove_file(&path);
		let mut store = LocalStore::open(&path).unwrap();
		let entry = |id: u64| model::SavedAccount {
			id: Id(id),
			name: format!("synthetic{id}"),
			display: Some(format!("Synthetic {id}")),
			avatar: None,
			discriminator: 0,
			has_token: false,
		};
		assert!(store.accounts().unwrap().is_empty());
		// One extra account beyond the bound: the least recently used entry is pruned.
		let mut pruned = Vec::new();
		for id in 1..=(model::MAX_SAVED_ACCOUNTS as u64 + 1) {
			pruned.extend(store.save_account(&entry(id)).unwrap());
		}
		assert_eq!(pruned, vec![Id(1)]);
		let accounts = store.accounts().unwrap();
		assert_eq!(accounts.len(), model::MAX_SAVED_ACCOUNTS);
		assert_eq!(accounts[0].id, Id(model::MAX_SAVED_ACCOUNTS as u64 + 1));
		assert!(!accounts.iter().any(|account| account.id == Id(1)));
		// Re-saving moves an account back to the front and updates its identity.
		let mut renamed = entry(2);
		renamed.display = Some("Renamed".into());
		assert!(store.save_account(&renamed).unwrap().is_empty());
		let accounts = store.accounts().unwrap();
		assert_eq!(accounts[0], renamed);
		// The token flag is owned by set_account_token: an identity refresh never claims one,
		// so the client cannot be tricked into skipping the write that backs the switcher.
		assert!(!store.accounts().unwrap()[0].has_token);
		store.set_account_token(Id(2), true).unwrap();
		assert!(
			store
				.accounts()
				.unwrap()
				.iter()
				.find(|account| account.id == Id(2))
				.unwrap()
				.has_token
		);
		let mut renamed_again = renamed.clone();
		renamed_again.display = Some("Renamed twice".into());
		assert!(store.save_account(&renamed_again).unwrap().is_empty());
		let refreshed = store.accounts().unwrap();
		let refreshed = refreshed
			.iter()
			.find(|account| account.id == Id(2))
			.unwrap();
		assert_eq!(refreshed.display.as_deref(), Some("Renamed twice"));
		assert!(refreshed.has_token);
		store.set_account_token(Id(2), false).unwrap();
		assert!(
			!store
				.accounts()
				.unwrap()
				.iter()
				.find(|account| account.id == Id(2))
				.unwrap()
				.has_token
		);
		store.set_account_token(Id(2), true).unwrap();
		// A row that could never be offered — written outside this client — neither occupies a
		// slot in the bounded roster nor survives the next write.
		store
			.0
			.execute(
				"INSERT INTO accounts(account,name,display,avatar,discriminator,touched,has_token)
                 VALUES('0','damaged',NULL,NULL,0,unixepoch('subsec')*1000+5000,0)",
				[],
			)
			.unwrap();
		let listed = store.accounts().unwrap();
		// The damaged row is newest, so an unfiltered LIMIT would have dropped a real account.
		assert_eq!(listed.len(), model::MAX_SAVED_ACCOUNTS);
		assert!(listed.iter().all(|account| account.id != Id(0)));
		for id in 2..=(model::MAX_SAVED_ACCOUNTS as u64 + 1) {
			assert!(listed.iter().any(|account| account.id == Id(id)), "{id}");
		}
		assert!(store.save_account(&entry(2)).unwrap().is_empty());
		let damaged: i64 = store
			.0
			.query_row(
				"SELECT COUNT(*) FROM accounts WHERE account='0'",
				[],
				|row| row.get(0),
			)
			.unwrap();
		assert_eq!(damaged, 0, "a damaged row is dropped, not counted");
		// Oversized identities never reach the table, and forgetting an account drops its row.
		let mut invalid = entry(3);
		invalid.name = "n".repeat(65);
		assert!(store.save_account(&invalid).is_err());
		store.forget_account(Id(2)).unwrap();
		let accounts = store.accounts().unwrap();
		assert!(!accounts.iter().any(|account| account.id == Id(2)));
		assert_eq!(accounts.len(), model::MAX_SAVED_ACCOUNTS - 1);
		drop(store);
		let _ = std::fs::remove_file(&path);
	}
	#[test]
	fn roster_upgrade_keeps_existing_accounts_switchable_without_rewriting_their_entries() {
		use super::{Id, LocalStore};
		let path = std::env::temp_dir().join(format!(
			"mashcord-roster-upgrade-{}.sqlite",
			std::process::id()
		));
		let _ = std::fs::remove_file(&path);
		let mut store = LocalStore::open(&path).unwrap();
		store
			.save_account(&model::SavedAccount {
				id: Id(7),
				name: "synthetic".into(),
				display: None,
				avatar: None,
				discriminator: 0,
				has_token: false,
			})
			.unwrap();
		// Reopen as a build that predates the flag, then upgrade again.
		store
			.0
			.execute_batch("ALTER TABLE accounts DROP COLUMN has_token;")
			.unwrap();
		drop(store);
		let store = LocalStore::open(&path).unwrap();
		let accounts = store.accounts().unwrap();
		assert_eq!(accounts.len(), 1);
		assert!(accounts[0].has_token, "upgraded rows keep their entry");
		drop(store);
		let _ = std::fs::remove_file(&path);
	}

	#[test]
	fn forwarded_snapshot_survives_cache_reopen_and_upgrade() {
		let path =
			std::env::temp_dir().join(format!("mashcord-forwarded-{}.sqlite", std::process::id()));
		let _ = std::fs::remove_file(&path);
		let store = LocalStore::open(&path).unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2','100','4','Synthetic','snapshot text',0,0)", []).unwrap();
		store
			.0
			.execute_batch("ALTER TABLE messages DROP COLUMN forwarded; PRAGMA user_version=15;")
			.unwrap();
		drop(store);
		let mut store = LocalStore::open(&path).unwrap();
		let mut messages = store.load_channel(Id(1), Id(2)).unwrap();
		assert!(!messages[0].forwarded);
		messages[0].forwarded = true;
		store.save_channel(Id(1), Id(2), &messages, false).unwrap();
		drop(store);
		let store = LocalStore::open(&path).unwrap();
		let restored = store.load_channel(Id(1), Id(2)).unwrap();
		assert!(restored[0].forwarded);
		assert_eq!(restored[0].content, "snapshot text");
		assert!(
			store
				.0
				.execute("UPDATE messages SET forwarded=2", [])
				.is_err()
		);
		drop(store);
		std::fs::remove_file(path).unwrap();
	}
	#[test]
	fn webhook_author_survives_cache_and_legacy_migration() {
		let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2','100','3','Synthetic webhook','body',0,0)", []).unwrap();
		let mut message = store.load_channel(Id(1), Id(2)).unwrap().remove(0);
		message.author.webhook = true;
		store.save_channel(Id(1), Id(2), &[message], false).unwrap();
		assert!(store.load_channel(Id(1), Id(2)).unwrap()[0].author.webhook);
		store
			.0
			.execute_batch("ALTER TABLE messages DROP COLUMN webhook; PRAGMA user_version=12;")
			.unwrap();
		let store = LocalStore::initialize(store.0).unwrap();
		assert!(!store.load_channel(Id(1), Id(2)).unwrap()[0].author.webhook);
		assert!(
			store
				.0
				.execute("UPDATE messages SET webhook=2", [])
				.is_err()
		);
		store
			.0
			.execute_batch("PRAGMA ignore_check_constraints=ON; UPDATE messages SET webhook=2;")
			.unwrap();
		assert!(matches!(
			store.load_channel(Id(1), Id(2)),
			Err(StoreError::Incompatible)
		));
	}
	#[test]
	fn account_kinds_survive_cache_and_migrate_legacy_without_guessing() {
		let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2','100','3','Synthetic','body',0,0)", []).unwrap();
		let mut message = store.load_channel(Id(1), Id(2)).unwrap().remove(0);
		for kind in [
			model::AccountKind::Human,
			model::AccountKind::Bot,
			model::AccountKind::App,
			model::AccountKind::VerifiedBot,
		] {
			message.author.kind = kind;
			store
				.save_channel(Id(1), Id(2), &[message.clone()], false)
				.unwrap();
			assert_eq!(
				store.load_channel(Id(1), Id(2)).unwrap()[0].author.kind,
				kind
			);
		}
		message.author.kind = model::AccountKind::Human;
		store
			.save_channel(Id(1), Id(2), &[message.clone()], false)
			.unwrap();
		store
			.0
			.execute_batch("ALTER TABLE messages DROP COLUMN account_kind; ALTER TABLE messages DROP COLUMN verified_bot; PRAGMA user_version=13;")
			.unwrap();
		let store = LocalStore::initialize(store.0).unwrap();
		assert_eq!(
			store.load_channel(Id(1), Id(2)).unwrap()[0].author.kind,
			model::AccountKind::Human
		);
		assert!(
			store
				.0
				.execute("UPDATE messages SET account_kind=3", [])
				.is_err()
		);
		assert!(
			store
				.0
				.execute("UPDATE messages SET verified_bot=2", [])
				.is_err()
		);
		store
			.0
			.execute("UPDATE messages SET verified_bot=1", [])
			.unwrap();
		assert!(matches!(
			store.load_channel(Id(1), Id(2)),
			Err(StoreError::Incompatible)
		));
		store
			.0
			.execute("UPDATE messages SET verified_bot=0", [])
			.unwrap();
		store
			.0
			.execute_batch(
				"PRAGMA ignore_check_constraints=ON; UPDATE messages SET account_kind=3;",
			)
			.unwrap();
		assert!(matches!(
			store.load_channel(Id(1), Id(2)),
			Err(StoreError::Incompatible)
		));
	}
	#[test]
	fn emoticon_conversion_defaults_off_and_persists_across_reopens() {
		let legacy: AppPreferences = serde_json::from_str("{}").unwrap();
		assert!(!legacy.convert_emoticons);
		let root = std::env::temp_dir().join(format!("mashcord-emoticons-{}", std::process::id()));
		std::fs::create_dir(&root).unwrap();
		let path = root.join("preferences.sqlite3");
		for enabled in [true, false] {
			{
				let store = LocalStore::open(&path).unwrap();
				let mut preferences = store.app_preferences().unwrap();
				assert_eq!(preferences.convert_emoticons, !enabled);
				preferences.convert_emoticons = enabled;
				store.save_app_preferences(&preferences).unwrap();
			}
			let store = LocalStore::open(&path).unwrap();
			assert_eq!(store.app_preferences().unwrap().convert_emoticons, enabled);
		}
		std::fs::remove_dir_all(root).unwrap();
	}

	#[test]
	fn collapsed_message_requests_defaults_open_and_persists_across_reopens() {
		let legacy: AppPreferences = serde_json::from_str("{}").unwrap();
		assert!(!legacy.message_requests_collapsed);
		let root =
			std::env::temp_dir().join(format!("mashcord-message-requests-{}", std::process::id()));
		std::fs::create_dir(&root).unwrap();
		let path = root.join("preferences.sqlite3");
		for collapsed in [true, false] {
			{
				let store = LocalStore::open(&path).unwrap();
				let mut preferences = store.app_preferences().unwrap();
				assert_eq!(preferences.message_requests_collapsed, !collapsed);
				preferences.message_requests_collapsed = collapsed;
				store.save_app_preferences(&preferences).unwrap();
			}
			let store = LocalStore::open(&path).unwrap();
			assert_eq!(
				store.app_preferences().unwrap().message_requests_collapsed,
				collapsed
			);
		}
		std::fs::remove_dir_all(root).unwrap();
	}
	#[test]
	fn app_preferences_round_trip_and_reject_invalid_replacement() {
		let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		assert_eq!(store.app_preferences().unwrap(), AppPreferences::default());
		let legacy: AppPreferences =
			serde_json::from_str(r#"{"voice_noise_suppression":true}"#).unwrap();
		assert!(legacy.voice_processing.is_none());
		assert!(legacy.voice_noise_suppression);
		assert!(!legacy.hide_blocked_messages && !legacy.hide_ignored_messages);
		assert!(!legacy.setup_done);
		// Existing serialized bindings omit the newly optional diagnostics shortcut.
		let mut old_bindings = serde_json::to_value(model::Keybinds::default()).unwrap();
		old_bindings
			.as_object_mut()
			.unwrap()
			.remove("copy_issue_diagnostics");
		// Files written before custom bindings existed have no `custom` key at all.
		old_bindings.as_object_mut().unwrap().remove("custom");
		let restored: model::Keybinds = serde_json::from_value(old_bindings).unwrap();
		assert!(restored.is_valid());
		assert!(restored.custom.is_empty());
		assert_eq!(restored.copy_issue_diagnostics, model::KeyChord::new("", 0));
		assert_eq!(
			restored.send_message,
			model::Keybinds::default().send_message
		);
		// An action this build no longer has drops only its own row.
		let lenient: model::Keybinds = serde_json::from_value(serde_json::json!({
			"custom": [
				{"action": "push_to_talk", "chord": {"key": "Y", "modifiers": 0}},
				{"action": "removed_action", "chord": {"key": "Q", "modifiers": 0}},
				{"action": "bold", "chord": {"key": "G", "modifiers": 0}},
			]
		}))
		.unwrap();
		assert_eq!(
			lenient.custom,
			vec![
				model::CustomBinding {
					action: model::KeybindAction::PushToTalk,
					chord: model::KeyChord::new("Y", 0),
				},
				model::CustomBinding {
					action: model::KeybindAction::Bold,
					chord: model::KeyChord::new("G", 0),
				},
			]
		);
		// The saved file keeps the full action and chord of every extra binding.
		let saved = AppPreferences {
			keybinds: model::Keybinds {
				custom: vec![model::CustomBinding {
					action: model::KeybindAction::ToggleDeafen,
					chord: model::KeyChord::new("F9", 0),
				}],
				..Default::default()
			},
			..Default::default()
		};
		store.save_app_preferences(&saved).unwrap();
		assert_eq!(
			store.app_preferences().unwrap().keybinds.custom,
			saved.keybinds.custom
		);
		let mut value = AppPreferences {
			language: Some("cs".into()),
			notifications_enabled: true,
			hide_title_bar: true,
			primary_color: Some([80, 120, 220]),
			ui_density: model::UiDensity::Compact,
			custom_gradient: model::CustomGradient {
				stops: vec![[0x58, 0x65, 0xF2], [0xEB, 0x45, 0x9E], [0x12, 0x12, 0x14]],
				angle_deg: 210,
				blend: 70,
			},
			transparency_blur: true,
			transparency: 30,
			blur: 60,
			notification_options: model::notification_preferences::Device {
				current_channel: true,
				disable_sounds: true,
				unread_badge: false,
				..Default::default()
			},
			hide_blocked_messages: true,
			hide_ignored_messages: true,
			voice_noise_suppression: true,
			voice_processing: Some(model::voice_settings::VoiceProcessing::from_legacy(true)),
			voice_muted: true,
			voice_deafened: true,
			voice_input: Some("synthetic microphone".into()),
			output_percent: 75,
			gpu_preference: model::GpuPreference::PowerSaving,
			graphics_api: model::GraphicsApi::OpenGl,
			steady_refresh_rate: true,
			steady_refresh_prompted: true,
			..Default::default()
		};
		store.save_app_preferences(&value).unwrap();
		assert_eq!(store.app_preferences().unwrap(), value);
		let mut bad_gradient = value.clone();
		bad_gradient.custom_gradient.stops = vec![[0x58, 0x65, 0xF2]];
		assert!(store.save_app_preferences(&bad_gradient).is_err());
		bad_gradient.custom_gradient.stops = vec![[0; 3]; 6];
		assert!(store.save_app_preferences(&bad_gradient).is_err());
		bad_gradient.custom_gradient = model::CustomGradient {
			stops: vec![[0; 3], [255; 3]],
			angle_deg: 361,
			blend: 50,
		};
		assert!(store.save_app_preferences(&bad_gradient).is_err());
		bad_gradient.custom_gradient.angle_deg = 135;
		bad_gradient.custom_gradient.blend = 101;
		assert!(store.save_app_preferences(&bad_gradient).is_err());
		value
			.voice_processing
			.as_mut()
			.unwrap()
			.custom
			.sensitivity_db = Some(-81);
		assert!(store.save_app_preferences(&value).is_err());
		value
			.voice_processing
			.as_mut()
			.unwrap()
			.custom
			.sensitivity_db = None;
		value
			.voice_processing
			.as_mut()
			.unwrap()
			.custom
			.suppression_level = 4;
		assert!(store.save_app_preferences(&value).is_err());
		value
			.voice_processing
			.as_mut()
			.unwrap()
			.custom
			.suppression_level = 0;
		value.voice_processing.as_mut().unwrap().custom.suppression =
			model::voice_settings::NoiseSuppression::DeepFilter;
		value
			.voice_processing
			.as_mut()
			.unwrap()
			.custom
			.attenuation_limit_db = 5;
		assert!(store.save_app_preferences(&value).is_err());
		value
			.voice_processing
			.as_mut()
			.unwrap()
			.custom
			.attenuation_limit_db = 101;
		assert!(store.save_app_preferences(&value).is_err());
		value
			.voice_processing
			.as_mut()
			.unwrap()
			.custom
			.attenuation_limit_db = 35;
		store.save_app_preferences(&value).unwrap();
		assert_eq!(store.app_preferences().unwrap(), value);
		value.voice_processing.as_mut().unwrap().custom.suppression =
			model::voice_settings::NoiseSuppression::Studio;
		value
			.voice_processing
			.as_mut()
			.unwrap()
			.custom
			.attenuation_limit_db = 100;
		store.save_app_preferences(&value).unwrap();
		assert_eq!(store.app_preferences().unwrap(), value);
		value.transparency = 101;
		assert!(store.save_app_preferences(&value).is_err());
		value.transparency = 30;
		value.input_percent = 201;
		assert!(store.save_app_preferences(&value).is_err());
		assert_eq!(store.app_preferences().unwrap().input_percent, 100);
		value.input_percent = 100;
		value.voice_input = Some("x".repeat(1025));
		assert!(store.save_app_preferences(&value).is_err());
		assert_eq!(
			store.app_preferences().unwrap().voice_input.as_deref(),
			Some("synthetic microphone")
		);
		assert_eq!(
			store.app_preferences().unwrap().gpu_preference,
			model::GpuPreference::PowerSaving
		);
		// Older rows show no cosmetics (they are opt-in) and keep the historical budgets.
		let legacy: AppPreferences = serde_json::from_str("{}").unwrap();
		assert_eq!(legacy.graphics_api, model::GraphicsApi::Automatic);
		assert_eq!(legacy.cosmetics, model::CosmeticPreferences::default());
		assert_eq!(legacy.image_cache, model::CachePreferences::default());
		assert_eq!(legacy.time_format, model::TimeFormat::Auto);
		assert!(
			legacy.auto_idle,
			"older preferences enable Go idle when away"
		);
		for (key, format) in [
			("12-hour", model::TimeFormat::TwelveHour),
			("24-hour", model::TimeFormat::TwentyFourHour),
			("36-hour", model::TimeFormat::Auto),
		] {
			let saved: AppPreferences =
				serde_json::from_str(&format!(r#"{{"time_format":"{key}"}}"#)).unwrap();
			assert_eq!(saved.time_format, format);
		}
		let partial: AppPreferences = serde_json::from_str(
			r#"{"cosmetics":{"nameplates":true},"image_cache":{"media_mib":512}}"#,
		)
		.unwrap();
		assert!(partial.cosmetics.nameplates && !partial.cosmetics.decorations);
		assert_eq!(partial.image_cache.artwork_mib, 128);
		let mut cache = AppPreferences {
			cosmetics: model::CosmeticPreferences::SHOWN,
			..Default::default()
		};
		cache.image_cache.media_mib = 2048;
		store.save_app_preferences(&cache).unwrap();
		assert_eq!(store.app_preferences().unwrap(), cache);
		cache.image_cache.media_mib = 3000;
		assert!(store.save_app_preferences(&cache).is_err());
		assert_eq!(store.app_preferences().unwrap().image_cache.media_mib, 2048);
		value.voice_input = None;
		value.language = Some("../cs".into());
		assert!(store.save_app_preferences(&value).is_err());

		{
			let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
			store
				.0
				.execute(
					"INSERT INTO app_preferences VALUES(1,?1)",
					[
						r#"{"gpu_preference":"quantum-gpu","graphics_api":"future-api","steady_refresh_rate":true}"#,
					],
				)
				.unwrap();
			assert_eq!(
				store.app_preferences().unwrap().gpu_preference,
				model::GpuPreference::Automatic
			);
			let saved = store.app_preferences().unwrap();
			assert_eq!(saved.graphics_api, model::GraphicsApi::Automatic);
			assert!(saved.steady_refresh_rate);
		}
	}

	#[test]
	fn visual_modes_preferences_round_trip_clamp_and_bound() {
		let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();

		// Legacy rows without the new fields deserialize with safe defaults.
		let legacy: AppPreferences = serde_json::from_str("{}").unwrap();
		assert!(!legacy.minimal_mode);
		assert!(!legacy.voice_mode);
		assert_eq!(legacy.server_columns, 1);
		assert!(legacy.custom_folder_icons.is_empty());

		// server_columns clamps out-of-range values during deserialization (0 -> 1, 99 -> 4).
		let zero_cols: AppPreferences = serde_json::from_str(r#"{"server_columns":0}"#).unwrap();
		assert_eq!(zero_cols.server_columns, 1);
		let huge_cols: AppPreferences = serde_json::from_str(r#"{"server_columns":99}"#).unwrap();
		assert_eq!(huge_cols.server_columns, 4);
		assert_eq!(model::clamp_server_columns(0), 1);
		assert_eq!(model::clamp_server_columns(99), 4);

		// Valid visual modes round-trip through SQLite.
		let mut icons = BTreeMap::new();
		icons.insert("7".to_owned(), "🎮".to_owned());
		icons.insert("42".to_owned(), "★".to_owned());
		let mut prefs = AppPreferences {
			minimal_mode: true,
			voice_mode: true,
			server_columns: 3,
			custom_folder_icons: icons.clone(),
			..Default::default()
		};
		store.save_app_preferences(&prefs).unwrap();
		let loaded = store.app_preferences().unwrap();
		assert!(loaded.minimal_mode);
		assert!(loaded.voice_mode);
		assert_eq!(loaded.server_columns, 3);
		assert_eq!(loaded.custom_folder_icons, icons);

		// Reject direct out-of-range server_columns on save.
		prefs.server_columns = 0;
		assert!(store.save_app_preferences(&prefs).is_err());
		prefs.server_columns = 5;
		assert!(store.save_app_preferences(&prefs).is_err());
		prefs.server_columns = 2;

		// Reject custom_folder_icons exceeding 16 bytes per icon.
		prefs
			.custom_folder_icons
			.insert("99".to_owned(), "a".repeat(17));
		assert!(store.save_app_preferences(&prefs).is_err());
		prefs
			.custom_folder_icons
			.insert("99".to_owned(), "a".repeat(16));
		store.save_app_preferences(&prefs).unwrap();

		// Reject custom_folder_icons exceeding 64 entries.
		let mut too_many = BTreeMap::new();
		for id in 0..=model::MAX_CUSTOM_FOLDER_ICONS {
			too_many.insert(id.to_string(), "★".to_owned());
		}
		assert_eq!(too_many.len(), 65);
		prefs.custom_folder_icons = too_many.clone();
		assert!(store.save_app_preferences(&prefs).is_err());

		// Sanitizer enforces <= 64 entries and <= 16 bytes on UTF-8 boundaries.
		let sanitized = model::sanitize_custom_folder_icons(&too_many);
		assert_eq!(sanitized.len(), model::MAX_CUSTOM_FOLDER_ICONS);
		assert_eq!(model::sanitize_custom_folder_icon("🎮🎮🎮🎮🎮"), "🎮🎮🎮🎮");
		assert!(model::sanitize_custom_folder_icon("🎮🎮🎮🎮🎮").len() <= 16);
		prefs.custom_folder_icons = sanitized;
		store.save_app_preferences(&prefs).unwrap();
		assert_eq!(
			store.app_preferences().unwrap().custom_folder_icons.len(),
			model::MAX_CUSTOM_FOLDER_ICONS
		);
	}

	#[test]
	fn user_settings_extras_preserve_legacy_defaults_round_trip_and_stay_under_16k_cap() {
		let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();

		// Legacy empty JSON must restore every `true` and non-zero default verbatim.
		let legacy: AppPreferences = serde_json::from_str("{}").unwrap();
		assert_eq!(legacy.voice_camera_device, None);
		assert_eq!(legacy.voice_camera_rate, 30);
		assert!(!legacy.hide_self_camera_preview);
		assert!(legacy.voice_extras.camera_mirror);
		assert_eq!(legacy.voice_extras.ptt_release_delay_ms, 20);
		assert!(legacy.voice_extras.voice_auto_sensitivity);
		assert_eq!(legacy.voice_extras.voice_attenuation_percent, 0);
		assert_eq!(legacy.voice_extras.soundboard_volume, 100);
		assert_eq!(
			legacy.voice_extras.audio_subsystem,
			model::AudioSubsystem::Standard
		);
		assert!(legacy.voice_extras.video_hw_accel);
		assert!(legacy.accessibility.sync_reduced_motion);
		assert!(legacy.accessibility.animate_emoji);
		assert_eq!(
			legacy.accessibility.sticker_animation_mode,
			model::StickerAnimationMode::Always
		);
		assert!(legacy.accessibility.tts_enabled);
		assert_eq!(legacy.accessibility.tts_rate_percent, 100);
		assert!(legacy.accessibility.preview_markdown);
		assert!(legacy.chat_extras.show_inline_attachments);
		assert!(legacy.chat_extras.show_inline_embeds);
		assert!(legacy.chat_extras.render_embeds);
		assert!(legacy.chat_extras.show_reactions);
		assert_eq!(legacy.chat_extras.spoiler_mode, model::SpoilerMode::OnClick);
		assert!(legacy.chat_extras.expression_suggestions);
		assert!(legacy.notification_extras.taskbar_flash);
		assert!(legacy.notification_extras.in_app_toasts);
		assert_eq!(
			legacy.notification_extras.tts_notifications,
			model::TtsNotificationsMode::Never
		);
		assert_eq!(
			legacy.notification_extras.reaction_notifications,
			model::ReactionNotificationsMode::All
		);
		assert_eq!(legacy.notification_extras.push_inactive_timeout_mins, 10);
		assert!(legacy.streamer_mode.streamer_auto_detect);
		assert!(legacy.streamer_mode.streamer_hide_personal);
		assert!(legacy.streamer_mode.streamer_hide_invites);
		assert!(legacy.streamer_mode.streamer_disable_sounds);
		assert!(legacy.streamer_mode.streamer_disable_notifications);
		assert!(!legacy.streamer_mode.streamer_hide_links);
		assert_eq!(legacy.emoji_skin_tone, 0);
		assert!(!legacy.sync_locale);

		// Default preference groups serialize to empty `{}` so default AppPreferences stays compact.
		assert_eq!(
			serde_json::to_string(&model::user_settings::VoiceExtrasPreferences::default())
				.unwrap(),
			"{}"
		);
		assert_eq!(
			serde_json::to_string(&model::user_settings::AccessibilityPreferences::default())
				.unwrap(),
			"{}"
		);
		assert_eq!(
			serde_json::to_string(&model::user_settings::ChatExtrasPreferences::default()).unwrap(),
			"{}"
		);
		assert_eq!(
			serde_json::to_string(&model::user_settings::NotificationExtrasPreferences::default())
				.unwrap(),
			"{}"
		);
		assert_eq!(
			serde_json::to_string(&model::user_settings::StreamerModePreferences::default())
				.unwrap(),
			"{}"
		);

		// All new fields set to non-default values round-trip cleanly and stay well below 16,384 B.
		let mut populated = AppPreferences {
			language: Some("fr".into()),
			voice_camera_device: Some("dshow:USB-Camera-1080p".into()),
			voice_camera_rate: 15,
			hide_self_camera_preview: true,
			voice_extras: model::user_settings::VoiceExtrasPreferences {
				camera_mirror: false,
				ptt_release_delay_ms: 2000,
				voice_auto_sensitivity: false,
				voice_attenuation_percent: 65,
				voice_attenuation_self: true,
				voice_attenuation_others: true,
				soundboard_volume: 175,
				audio_subsystem: model::AudioSubsystem::Experimental,
				voice_qos: true,
				video_hw_accel: false,
				voice_bitrate_kbps: 128,
				stream_height: Some(1080),
				stream_fps: 60,
				stream_cursor: false,
				stream_audio: Some(true),
			},
			accessibility: model::user_settings::AccessibilityPreferences {
				high_contrast: true,
				always_underline_links: true,
				sync_reduced_motion: false,
				animate_emoji: false,
				sticker_animation_mode: model::StickerAnimationMode::OnInteraction,
				tts_enabled: false,
				tts_rate_percent: 150,
				show_send_button: true,
				preview_markdown: false,
			},
			chat_extras: model::user_settings::ChatExtrasPreferences {
				show_inline_attachments: false,
				show_inline_embeds: false,
				render_embeds: false,
				show_reactions: false,
				spoiler_mode: model::SpoilerMode::Moderate,
				expression_suggestions: false,
			},
			notification_extras: model::user_settings::NotificationExtrasPreferences {
				taskbar_flash: false,
				in_app_toasts: false,
				tts_notifications: model::TtsNotificationsMode::AllChannels,
				reaction_notifications: model::ReactionNotificationsMode::DmsOnly,
				push_inactive_timeout_mins: 3,
			},
			streamer_mode: model::user_settings::StreamerModePreferences {
				streamer_auto_detect: false,
				streamer_hide_personal: false,
				streamer_hide_invites: false,
				streamer_disable_sounds: false,
				streamer_disable_notifications: false,
				streamer_hide_links: true,
			},
			emoji_skin_tone: 5,
			sync_locale: true,
			voice_input: Some("a".repeat(256)),
			voice_output: Some("b".repeat(256)),
			expanded_folders: (1..=64).collect(),
			user_volumes: (1..=32).map(|id| (id, 250)).collect(),
			muted_users: (1..=32).collect(),
			..Default::default()
		};
		populated.keybinds.unbind(model::KeybindAction::Bold);
		populated.keybinds.rebind(
			model::KeybindAction::ToggleStreamerMode,
			model::KeyChord::new("S", model::keybinds::PRIMARY | model::keybinds::SHIFT),
		);
		let serialized = serde_json::to_vec(&populated).unwrap();
		assert!(
			serialized.len() < 8192,
			"populated AppPreferences JSON should stay well below 16,384 B cap, got {} B",
			serialized.len()
		);
		store.save_app_preferences(&populated).unwrap();
		let reloaded = store.app_preferences().unwrap();
		assert_eq!(reloaded, populated);
		assert!(reloaded.keybinds.is_unbound(model::KeybindAction::Bold));
		assert_eq!(
			reloaded
				.keybinds
				.effective_chord(model::KeybindAction::ToggleStreamerMode),
			Some(&model::KeyChord::new(
				"S",
				model::keybinds::PRIMARY | model::keybinds::SHIFT
			))
		);

		// Invalid bounds are rejected.
		let mut bad = AppPreferences {
			voice_camera_rate: 60,
			..Default::default()
		};
		assert!(!bad.is_valid());
		bad.voice_camera_rate = 30;
		bad.voice_extras.ptt_release_delay_ms = 2001;
		assert!(!bad.is_valid());
		bad.voice_extras.ptt_release_delay_ms = 20;
		bad.voice_extras.voice_attenuation_percent = 101;
		assert!(!bad.is_valid());
		bad.voice_extras.voice_attenuation_percent = 0;
		bad.voice_extras.soundboard_volume = 201;
		assert!(!bad.is_valid());
		bad.voice_extras.soundboard_volume = 100;
		bad.accessibility.tts_rate_percent = 49;
		assert!(!bad.is_valid());
		bad.accessibility.tts_rate_percent = 201;
		assert!(!bad.is_valid());
		bad.accessibility.tts_rate_percent = 100;
		bad.notification_extras.push_inactive_timeout_mins = 0;
		assert!(!bad.is_valid());
		bad.notification_extras.push_inactive_timeout_mins = 11;
		assert!(!bad.is_valid());
		bad.notification_extras.push_inactive_timeout_mins = 10;
		bad.emoji_skin_tone = 6;
		assert!(!bad.is_valid());
		bad.emoji_skin_tone = 0;
		bad.voice_camera_device = Some("c".repeat(513));
		assert!(!bad.is_valid());
	}
	use super::*;
	#[test]
	fn reply_deletion_schema_migrates_reopens_and_rejects_invalid_markers() {
		let root = std::env::temp_dir().join(format!(
			"mashcord-synthetic-reply-schema-{}",
			std::process::id()
		));
		std::fs::create_dir_all(&root).unwrap();
		let path = root.join("test.sqlite3");
		let mut store = LocalStore::open(&path).unwrap();
		store.save_draft(Id(1), Id(2), "preserved draft").unwrap();
		let prefs = ReadingPreferences {
			zoom_percent: 125,
			..Default::default()
		};
		store.save_reading_preferences(prefs).unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported,message_kind,extra_content,reply) VALUES('1','2','100','4','Synthetic','reply body',0,0,19,31,'50')", []).unwrap();
		store
			.0
			.execute_batch("ALTER TABLE messages DROP COLUMN reply_deleted; PRAGMA user_version=9;")
			.unwrap();
		drop(store);
		let mut store = LocalStore::open(&path).unwrap();
		let mut messages = store.load_channel(Id(1), Id(2)).unwrap();
		assert!(!messages[0].reply_deleted);
		assert_eq!(messages[0].reply_to, Some(Id(50)));
		assert_eq!(messages[0].kind, 19);
		assert_eq!(messages[0].extra_content.bits(), 31);
		assert_eq!(store.reading_preferences().unwrap(), prefs);
		assert_eq!(store.load_drafts(Id(1)).unwrap()[&Id(2)], "preserved draft");
		messages[0].reply_deleted = true;
		store.save_channel(Id(1), Id(2), &messages, false).unwrap();
		for target in [None, Some(Id(0)), Some(Id(100)), Some(Id(101))] {
			messages[0].reply_to = target;
			assert_eq!(
				store.save_channel(Id(1), Id(2), &messages, false),
				Err(StoreError::Capacity)
			);
		}
		drop(store);
		let store = LocalStore::open(&path).unwrap();
		let messages = store.load_channel(Id(1), Id(2)).unwrap();
		assert!(messages[0].reply_deleted);
		assert_eq!(messages[0].reply_to, Some(Id(50)));
		assert_eq!(messages[0].content, "reply body");
		let version: u32 = store
			.0
			.pragma_query_value(None, "user_version", |row| row.get(0))
			.unwrap();
		assert_eq!(version, NATIVE_SCHEMA);
		for invalid in ["-1", "2", "1.5", "'bad'"] {
			assert!(
				store
					.0
					.execute(&format!("UPDATE messages SET reply_deleted={invalid}"), [])
					.is_err()
			);
		}
		// SQLite files remain untrusted even if constraints were deliberately disabled.
		store
			.0
			.execute_batch(
				"PRAGMA ignore_check_constraints=ON; UPDATE messages SET reply_deleted=2;",
			)
			.unwrap();
		assert!(matches!(
			store.load_channel(Id(1), Id(2)),
			Err(StoreError::Incompatible)
		));
		store
			.0
			.execute_batch("UPDATE messages SET reply_deleted=1,reply='100';")
			.unwrap();
		assert!(matches!(
			store.load_channel(Id(1), Id(2)),
			Err(StoreError::Incompatible)
		));
		drop(store);
		std::fs::remove_dir_all(root).unwrap();
	}
	#[test]
	fn divergent_schema_seven_and_eight_preserve_union_after_reopen() {
		let root = std::env::temp_dir().join(format!(
			"mashcord-synthetic-union-schema-{}",
			std::process::id()
		));
		std::fs::create_dir_all(&root).unwrap();
		let preferences = ReadingPreferences {
			zoom_percent: 125,
			sidebar_width: 300,
			show_members: false,
			show_members_dms: false,
			compact_messages: false,
			double_click_reaction_enabled: false,
			double_click_reaction: 0,
			animate_gifs: false,
			smooth_scrolling: true,
			scroll_speed_percent: 100,
			hide_media_links: true,
			confirm_external_links: true,
		};
		for (name, legacy, expected_kind, expected_markers, expected_preferences) in [
			(
				"system7",
				"ALTER TABLE messages DROP COLUMN extra_content; DROP TABLE reading_preferences; PRAGMA user_version=7;",
				7,
				0,
				ReadingPreferences::default(),
			),
			(
				"markers7",
				"ALTER TABLE messages DROP COLUMN message_kind; DROP TABLE reading_preferences; PRAGMA user_version=7;",
				255,
				31,
				ReadingPreferences::default(),
			),
			(
				"reading8",
				"ALTER TABLE messages DROP COLUMN message_kind; PRAGMA user_version=8;",
				255,
				31,
				preferences,
			),
		] {
			let path = root.join(format!("{name}.sqlite3"));
			let mut store = LocalStore::open(&path).unwrap();
			store.save_draft(Id(1), Id(2), "preserved draft").unwrap();
			store.save_appearance(Appearance::Dark).unwrap();
			store.save_reading_preferences(preferences).unwrap();
			store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported,message_kind,extra_content) VALUES('1','2','3','4','Synthetic','preserved body',0,1,7,31)", []).unwrap();
			store.0.execute_batch(legacy).unwrap();
			drop(store);

			let mut store = LocalStore::open(&path).unwrap();
			let version: u32 = store
				.0
				.pragma_query_value(None, "user_version", |row| row.get(0))
				.unwrap();
			assert_eq!(version, NATIVE_SCHEMA);
			let mut messages = store.load_channel(Id(1), Id(2)).unwrap();
			assert_eq!(messages[0].kind, expected_kind);
			assert_eq!(messages[0].extra_content.bits(), expected_markers);
			assert_eq!(messages[0].content, "preserved body");
			assert_eq!(store.reading_preferences().unwrap(), expected_preferences);
			assert_eq!(store.appearance().unwrap(), Appearance::Dark);
			assert_eq!(store.load_drafts(Id(1)).unwrap()[&Id(2)], "preserved draft");
			messages[0].kind = 9;
			messages[0].extra_content = model::ExtraContent::from_bits(31).unwrap();
			store.save_channel(Id(1), Id(2), &messages, false).unwrap();
			store
				.save_reading_preferences(ReadingPreferences::default())
				.unwrap();
			drop(store);

			let store = LocalStore::open(&path).unwrap();
			let messages = store.load_channel(Id(1), Id(2)).unwrap();
			assert_eq!(messages[0].kind, 9);
			assert_eq!(messages[0].extra_content.bits(), 31);
			assert_eq!(store.load_drafts(Id(1)).unwrap()[&Id(2)], "preserved draft");
			assert_eq!(store.appearance().unwrap(), Appearance::Dark);
			assert_eq!(
				store.reading_preferences().unwrap(),
				ReadingPreferences::default()
			);
		}
		std::fs::remove_dir_all(root).unwrap();
	}

	#[test]
	fn union_migration_failure_rolls_back_columns_and_schema_version() {
		let root = std::env::temp_dir().join(format!(
			"mashcord-synthetic-union-rollback-{}",
			std::process::id()
		));
		std::fs::create_dir_all(&root).unwrap();
		let path = root.join("test.sqlite3");
		let store = LocalStore::open(&path).unwrap();
		store.0.execute_batch("ALTER TABLE messages DROP COLUMN extra_content; ALTER TABLE messages DROP COLUMN message_kind; PRAGMA user_version=7;").unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2','3','4','Synthetic','preserved body',0,1)", []).unwrap();
		store.0.execute_batch("CREATE TRIGGER reject_kind_migration BEFORE UPDATE ON messages BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;").unwrap();
		drop(store);
		assert!(matches!(
			LocalStore::open(&path),
			Err(StoreError::Unavailable)
		));
		let connection = Connection::open(&path).unwrap();
		let version: u32 = connection
			.pragma_query_value(None, "user_version", |row| row.get(0))
			.unwrap();
		assert_eq!(version, 7);
		let columns: u32 = connection.query_row("SELECT count(*) FROM pragma_table_info('messages') WHERE name IN ('extra_content','message_kind')", [], |row| row.get(0)).unwrap();
		assert_eq!(columns, 0);
		connection
			.execute_batch("DROP TRIGGER reject_kind_migration;")
			.unwrap();
		let store = LocalStore::initialize(connection).unwrap();
		let messages = store.load_channel(Id(1), Id(2)).unwrap();
		assert_eq!(messages[0].content, "preserved body");
		assert_eq!(messages[0].kind, 255);
		assert_eq!(messages[0].extra_content.bits(), 0);
		drop(store);
		std::fs::remove_dir_all(root).unwrap();
	}

	#[test]
	fn message_kind_migration_round_trip_and_bounds() {
		let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		store
			.0
			.execute_batch("ALTER TABLE messages DROP COLUMN message_kind; PRAGMA user_version=6;")
			.unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2','3','4','Synthetic','',0,1),('1','2','4','4','Synthetic','body',0,0)", []).unwrap();
		let mut store = LocalStore::initialize(store.0).unwrap();
		let mut messages = store.load_channel(Id(1), Id(2)).unwrap();
		assert_eq!(messages[0].kind, 255);
		assert_eq!(messages[1].kind, 0);
		messages[0].kind = 7;
		store.save_channel(Id(1), Id(2), &messages, false).unwrap();
		let store = LocalStore::initialize(store.0).unwrap();
		assert_eq!(store.load_channel(Id(1), Id(2)).unwrap()[0].kind, 7);
		for value in ["-1", "256", "1.5", "'invalid'"] {
			assert!(
				store
					.0
					.execute(&format!("UPDATE messages SET message_kind={value}"), [])
					.is_err()
			);
		}
		// Column detection also handles another feature using this schema version.
		store
			.0
			.execute_batch("ALTER TABLE messages DROP COLUMN message_kind; PRAGMA user_version=7;")
			.unwrap();
		let store = LocalStore::initialize(store.0).unwrap();
		assert_eq!(store.load_channel(Id(1), Id(2)).unwrap()[0].kind, 255);
	}
	#[test]
	fn minimize_to_tray_is_bounded_opt_out_surviving_restart_and_logout() {
		let root = std::env::temp_dir().join(format!(
			"mashcord-synthetic-minimize-to-tray-{}",
			std::process::id()
		));
		std::fs::create_dir_all(&root).unwrap();
		let path = root.join("test.sqlite3");
		let store = LocalStore::open(&path).unwrap();
		assert!(store.minimize_to_tray().unwrap());
		store
			.0
			.execute_batch("DROP TABLE minimize_to_tray;")
			.unwrap();
		drop(store);
		let store = LocalStore::open(&path).unwrap();
		assert!(store.minimize_to_tray().unwrap());
		store.save_minimize_to_tray(false).unwrap();
		store.save_minimize_to_tray(false).unwrap();
		assert!(
			store
				.0
				.execute("INSERT INTO minimize_to_tray VALUES(2,0)", [])
				.is_err()
		);
		assert!(
			store
				.0
				.execute("UPDATE minimize_to_tray SET enabled=2", [])
				.is_err()
		);
		drop(store);
		let mut store = LocalStore::open(&path).unwrap();
		assert!(!store.minimize_to_tray().unwrap());
		store.forget_account(Id(1)).unwrap();
		assert!(!store.minimize_to_tray().unwrap());
		store.0.execute_batch("PRAGMA query_only=ON;").unwrap();
		assert_eq!(
			store.save_minimize_to_tray(true),
			Err(StoreError::Unavailable)
		);
		assert!(!store.minimize_to_tray().unwrap());
		store
			.0
			.execute_batch("PRAGMA query_only=OFF; PRAGMA ignore_check_constraints=ON;")
			.unwrap();
		for invalid in ["2", "-1", "0.5", "'invalid'", "x'01'"] {
			store
				.0
				.execute(
					&format!("UPDATE minimize_to_tray SET enabled={invalid}"),
					[],
				)
				.unwrap();
			assert_eq!(store.minimize_to_tray(), Err(StoreError::Incompatible));
		}
		store.save_minimize_to_tray(true).unwrap();
		let count: u32 = store
			.0
			.query_row("SELECT count(*) FROM minimize_to_tray", [], |row| {
				row.get(0)
			})
			.unwrap();
		assert_eq!(count, 0);
		drop(store);
		let store = LocalStore::open(&path).unwrap();
		assert!(store.minimize_to_tray().unwrap());
		store
			.0
			.execute_batch("DROP TABLE minimize_to_tray;")
			.unwrap();
		assert_eq!(store.minimize_to_tray(), Err(StoreError::Unavailable));
		drop(store);
		std::fs::remove_dir_all(root).unwrap();
	}

	#[test]
	fn game_activity_defaults_migrates_reopens_and_survives_logout() {
		let root = std::env::temp_dir().join(format!(
			"mashcord-synthetic-game-activity-{}",
			std::process::id()
		));
		std::fs::create_dir_all(&root).unwrap();
		let path = root.join("test.sqlite3");
		let mut store = LocalStore::open(&path).unwrap();
		assert!(!store.game_activity_enabled().unwrap());
		store.save_draft(Id(1), Id(2), "Synthetic draft").unwrap();
		store.0.execute_batch("DROP TABLE game_activity;").unwrap();
		drop(store);

		let store = LocalStore::open(&path).unwrap();
		assert!(!store.game_activity_enabled().unwrap());
		store.save_game_activity_enabled(true).unwrap();
		drop(store);
		let mut store = LocalStore::open(&path).unwrap();
		assert!(store.game_activity_enabled().unwrap());
		store.forget_account(Id(1)).unwrap();
		assert!(store.game_activity_enabled().unwrap());
		assert!(store.load_drafts(Id(1)).unwrap().is_empty());
		store.0.execute_batch("PRAGMA query_only=ON;").unwrap();
		assert_eq!(
			store.save_game_activity_enabled(false),
			Err(StoreError::Unavailable)
		);
		assert!(store.game_activity_enabled().unwrap());
		store.0.execute_batch("PRAGMA query_only=OFF;").unwrap();
		store.save_game_activity_enabled(false).unwrap();
		let count: u32 = store
			.0
			.query_row("SELECT count(*) FROM game_activity", [], |row| row.get(0))
			.unwrap();
		assert_eq!(count, 0);
		drop(store);
		let store = LocalStore::open(&path).unwrap();
		assert!(!store.game_activity_enabled().unwrap());
		drop(store);
		std::fs::remove_dir_all(root).unwrap();

		{
			let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
			store.save_game_activity_enabled(true).unwrap();
			assert!(
				store
					.0
					.execute("INSERT INTO game_activity VALUES(2,1)", [])
					.is_err()
			);
			assert!(
				store
					.0
					.execute("UPDATE game_activity SET enabled=2", [])
					.is_err()
			);
			store
				.0
				.execute_batch("PRAGMA ignore_check_constraints=ON;")
				.unwrap();
			for invalid in ["2", "-1", "0.5", "'invalid'", "x'01'"] {
				store
					.0
					.execute(&format!("UPDATE game_activity SET enabled={invalid}"), [])
					.unwrap();
				assert_eq!(store.game_activity_enabled(), Err(StoreError::Incompatible));
			}
			store.save_game_activity_enabled(false).unwrap();
			assert!(!store.game_activity_enabled().unwrap());
			store.0.execute_batch("DROP TABLE game_activity;").unwrap();
			assert_eq!(store.game_activity_enabled(), Err(StoreError::Unavailable));
		}
	}

	#[test]
	fn schema_seven_reading_preferences_migrate_reopen_reset_and_survive_logout() {
		let root = std::env::temp_dir().join(format!(
			"mashcord-synthetic-reading-preferences-{}",
			std::process::id()
		));
		std::fs::create_dir_all(&root).unwrap();
		let path = root.join("test.sqlite3");
		let mut store = LocalStore::open(&path).unwrap();
		store.save_draft(Id(1), Id(2), "preserved draft").unwrap();
		store.save_appearance(Appearance::Dark).unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2','3','4','Synthetic','preserved body',0,0)", []).unwrap();
		store
			.0
			.execute_batch("DROP TABLE reading_preferences; PRAGMA user_version=7;")
			.unwrap();
		drop(store);

		let store = LocalStore::open(&path).unwrap();
		let version: u32 = store
			.0
			.pragma_query_value(None, "user_version", |row| row.get(0))
			.unwrap();
		assert_eq!(version, NATIVE_SCHEMA);
		assert_eq!(
			store.reading_preferences().unwrap(),
			ReadingPreferences::default()
		);
		let preferences = ReadingPreferences {
			zoom_percent: 125,
			sidebar_width: 300,
			show_members: false,
			show_members_dms: false,
			compact_messages: false,
			double_click_reaction_enabled: false,
			double_click_reaction: 0,
			animate_gifs: false,
			smooth_scrolling: true,
			scroll_speed_percent: 100,
			hide_media_links: true,
			confirm_external_links: true,
		};
		store.save_reading_preferences(preferences).unwrap();
		drop(store);

		let store = LocalStore::open(&path).unwrap();
		assert_eq!(store.reading_preferences().unwrap(), preferences);
		store.0.execute_batch("PRAGMA query_only=ON;").unwrap();
		for replacement in [
			ReadingPreferences::default(),
			ReadingPreferences {
				zoom_percent: 150,
				sidebar_width: 360,
				show_members: true,
				show_members_dms: true,
				compact_messages: false,
				double_click_reaction_enabled: false,
				double_click_reaction: 0,
				animate_gifs: false,
				smooth_scrolling: true,
				scroll_speed_percent: 100,
				hide_media_links: true,
				confirm_external_links: true,
			},
		] {
			assert_eq!(
				store.save_reading_preferences(replacement),
				Err(StoreError::Unavailable)
			);
			assert_eq!(store.reading_preferences().unwrap(), preferences);
		}
		drop(store);

		let store = LocalStore::open(&path).unwrap();
		assert_eq!(store.reading_preferences().unwrap(), preferences);
		store
			.save_reading_preferences(ReadingPreferences::default())
			.unwrap();
		let count: u32 = store
			.0
			.query_row("SELECT count(*) FROM reading_preferences", [], |row| {
				row.get(0)
			})
			.unwrap();
		assert_eq!(count, 0);
		drop(store);

		let mut store = LocalStore::open(&path).unwrap();
		assert_eq!(
			store.reading_preferences().unwrap(),
			ReadingPreferences::default()
		);
		assert_eq!(store.appearance().unwrap(), Appearance::Dark);
		assert_eq!(store.load_drafts(Id(1)).unwrap()[&Id(2)], "preserved draft");
		assert_eq!(
			store.load_channel(Id(1), Id(2)).unwrap()[0].content,
			"preserved body"
		);
		store.save_reading_preferences(preferences).unwrap();
		store.forget_account(Id(1)).unwrap();
		drop(store);

		let store = LocalStore::open(&path).unwrap();
		assert_eq!(store.reading_preferences().unwrap(), preferences);
		assert_eq!(store.appearance().unwrap(), Appearance::Dark);
		assert!(store.load_drafts(Id(1)).unwrap().is_empty());
		assert!(store.load_channel(Id(1), Id(2)).unwrap().is_empty());
		drop(store);
		std::fs::remove_dir_all(root).unwrap();

		{
			let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
			store
				.save_reading_preferences(ReadingPreferences {
					animate_gifs: true,
					..Default::default()
				})
				.unwrap();
			store
				.0
				.execute_batch(
					"ALTER TABLE reading_preferences DROP COLUMN hide_media_links; PRAGMA user_version=11;",
				)
				.unwrap();
			let store = LocalStore::initialize(store.0).unwrap();
			let mut preferences = store.reading_preferences().unwrap();
			assert!(preferences.animate_gifs && preferences.hide_media_links);
			preferences.hide_media_links = false;
			store.save_reading_preferences(preferences).unwrap();
			let store = LocalStore::initialize(store.0).unwrap();
			assert_eq!(store.reading_preferences().unwrap(), preferences);
		}

		{
			let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
			store
				.save_reading_preferences(ReadingPreferences {
					smooth_scrolling: false,
					scroll_speed_percent: 100,
					..Default::default()
				})
				.unwrap();
			store
				.0
				.execute_batch(
					"ALTER TABLE reading_preferences DROP COLUMN smooth_scrolling; PRAGMA user_version=18;",
				)
				.unwrap();
			let store = LocalStore::initialize(store.0).unwrap();
			let mut preferences = store.reading_preferences().unwrap();
			assert!(preferences.smooth_scrolling);
			preferences.smooth_scrolling = false;
			store.save_reading_preferences(preferences).unwrap();
			let store = LocalStore::initialize(store.0).unwrap();
			assert_eq!(store.reading_preferences().unwrap(), preferences);
		}

		{
			let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
			store
				.save_reading_preferences(ReadingPreferences {
					zoom_percent: 125,
					..Default::default()
				})
				.unwrap();
			store
				.0
				.execute_batch(
					"ALTER TABLE reading_preferences DROP COLUMN animate_gifs; PRAGMA user_version=10;",
				)
				.unwrap();
			let store = LocalStore::initialize(store.0).unwrap();
			let mut preferences = store.reading_preferences().unwrap();
			assert_eq!(preferences.zoom_percent, 125);
			assert!(!preferences.animate_gifs);
			preferences.animate_gifs = true;
			store.save_reading_preferences(preferences).unwrap();
			let store = LocalStore::initialize(store.0).unwrap();
			assert_eq!(store.reading_preferences().unwrap(), preferences);
		}
	}

	#[test]
	fn gif_favorites_round_trip_and_remain_account_isolated() {
		let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		let gif = model::Gif {
			id: "chat-synthetic".into(),
			title: "Synthetic GIF".into(),
			url: "https://static.klipy.com/synthetic/wave.gif".into(),
			preview: "https://static.klipy.com/synthetic/wave.png".into(),
			width: 320,
			height: 180,
		};
		store
			.save_gif_favorites(Id(1), std::slice::from_ref(&gif))
			.unwrap();
		let mut store = LocalStore::initialize(store.0).unwrap();
		assert_eq!(store.gif_favorites(Id(1)).unwrap(), vec![gif]);
		let video = model::Gif {
			id: "discord-video".into(),
			title: String::new(),
			url: "https://tenor.com/view/synthetic-video".into(),
			preview: "https://media.tenor.com/synthetic/video.mp4".into(),
			width: 300,
			height: 200,
		};
		store
			.save_gif_favorites(Id(1), std::slice::from_ref(&video))
			.unwrap();
		assert_eq!(store.gif_favorites(Id(1)).unwrap(), vec![video]);
		assert!(store.gif_favorites(Id(2)).unwrap().is_empty());
		store.save_gif_favorites(Id(1), &[]).unwrap();
		assert!(store.gif_favorites(Id(1)).unwrap().is_empty());
	}

	#[test]
	fn older_zoom_constraint_migrates_without_losing_reading_settings() {
		let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		let preferences = ReadingPreferences {
			zoom_percent: 80,
			sidebar_width: 310,
			show_members: false,
			show_members_dms: false,
			animate_gifs: true,
			hide_media_links: false,
			confirm_external_links: false,
			smooth_scrolling: false,
			compact_messages: true,
			double_click_reaction_enabled: false,
			double_click_reaction: 0,
			scroll_speed_percent: 140,
		};
		store.save_reading_preferences(preferences).unwrap();
		let sql: String = store
			.0
			.query_row(
				"SELECT sql FROM sqlite_schema WHERE name='reading_preferences'",
				[],
				|row| row.get(0),
			)
			.unwrap();
		let old = sql
			.replace("reading_preferences", "old_reading_preferences")
			.replace("BETWEEN 50 AND 150", "BETWEEN 80 AND 150");
		store.0.execute_batch(&format!("{old}; INSERT INTO old_reading_preferences SELECT * FROM reading_preferences; DROP TABLE reading_preferences; ALTER TABLE old_reading_preferences RENAME TO reading_preferences; PRAGMA user_version=25;")).unwrap();
		assert!(
			store
				.0
				.execute("UPDATE reading_preferences SET zoom_percent=50", [])
				.is_err()
		);
		store.0.execute_batch("DELETE FROM reading_preferences; INSERT INTO reading_preferences(singleton,zoom_percent,sidebar_width,show_members) VALUES(1,80,236,1);").unwrap();
		assert_eq!(
			store.reading_preferences().unwrap(),
			ReadingPreferences {
				zoom_percent: 80,
				animate_gifs: false,
				..ReadingPreferences::default()
			}
		);
		store.save_reading_preferences(preferences).unwrap();
		let upgraded = LocalStore::initialize(store.0).unwrap();
		assert_eq!(upgraded.reading_preferences().unwrap(), preferences);
		let smaller = ReadingPreferences {
			zoom_percent: 50,
			..preferences
		};
		upgraded.save_reading_preferences(smaller).unwrap();
		let reopened = LocalStore::initialize(upgraded.0).unwrap();
		assert_eq!(reopened.reading_preferences().unwrap(), smaller);
		reopened.0.execute_batch("DELETE FROM reading_preferences; INSERT INTO reading_preferences(singleton,zoom_percent,sidebar_width,show_members) VALUES(1,50,236,1);").unwrap();
		assert_eq!(
			reopened.reading_preferences().unwrap(),
			ReadingPreferences {
				zoom_percent: 50,
				animate_gifs: false,
				..ReadingPreferences::default()
			}
		);
		assert!(
			reopened
				.0
				.execute("UPDATE reading_preferences SET zoom_percent=49", [])
				.is_err()
		);
	}

	#[test]
	fn reading_preferences_validate_storage_types_bounds_and_atomic_replacement() {
		let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		for (zoom_percent, sidebar_width) in [(50, 190), (80, 190), (150, 360)] {
			for show_members in [false, true] {
				let preferences = ReadingPreferences {
					zoom_percent,
					sidebar_width,
					show_members,
					show_members_dms: show_members,
					compact_messages: false,
					double_click_reaction_enabled: false,
					double_click_reaction: 0,
					animate_gifs: false,
					smooth_scrolling: true,
					scroll_speed_percent: 100,
					hide_media_links: true,
					confirm_external_links: true,
				};
				store.save_reading_preferences(preferences).unwrap();
				assert_eq!(store.reading_preferences().unwrap(), preferences);
			}
		}
		let previous = store.reading_preferences().unwrap();
		for (zoom_percent, sidebar_width) in [
			(0, 236),
			(49, 236),
			(151, 236),
			(u16::MAX, 236),
			(100, 189),
			(100, 361),
			(100, u16::MAX),
		] {
			assert_eq!(
				store.save_reading_preferences(ReadingPreferences {
					zoom_percent,
					sidebar_width,
					show_members: false,
					show_members_dms: false,
					compact_messages: false,
					double_click_reaction_enabled: false,
					double_click_reaction: 0,
					animate_gifs: false,
					smooth_scrolling: true,
					scroll_speed_percent: 100,
					hide_media_links: true,
					confirm_external_links: true,
				}),
				Err(StoreError::Capacity)
			);
			assert_eq!(store.reading_preferences().unwrap(), previous);
		}
		store.0.execute_batch("CREATE TRIGGER reject_reading_update AFTER UPDATE ON reading_preferences BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;").unwrap();
		assert_eq!(
			store.save_reading_preferences(ReadingPreferences {
				zoom_percent: 90,
				sidebar_width: 200,
				show_members: false,
				show_members_dms: false,
				compact_messages: false,
				double_click_reaction_enabled: false,
				double_click_reaction: 0,
				animate_gifs: false,
				smooth_scrolling: true,
				scroll_speed_percent: 100,
				hide_media_links: true,
				confirm_external_links: true,
			}),
			Err(StoreError::Unavailable)
		);
		assert_eq!(store.reading_preferences().unwrap(), previous);
		store
			.0
			.execute_batch("DROP TRIGGER reject_reading_update;")
			.unwrap();
		assert!(
			store
				.0
				.execute("INSERT INTO reading_preferences(singleton,zoom_percent,sidebar_width,show_members) VALUES(2,100,236,1)", [])
				.is_err()
		);
		assert!(
			store
				.0
				.execute("UPDATE reading_preferences SET show_members=2", [])
				.is_err()
		);
		store
			.0
			.execute_batch("PRAGMA ignore_check_constraints=ON;")
			.unwrap();
		for invalid in [
			"zoom_percent=49",
			"zoom_percent=151",
			"zoom_percent=-1",
			"zoom_percent=65536",
			"zoom_percent=80.5",
			"zoom_percent='invalid'",
			"sidebar_width=189",
			"sidebar_width=361",
			"sidebar_width=x'00'",
			"show_members=2",
			"show_members=-1",
			"show_members='invalid'",
		] {
			store.save_reading_preferences(previous).unwrap();
			store
				.0
				.execute(&format!("UPDATE reading_preferences SET {invalid}"), [])
				.unwrap();
			assert_eq!(store.reading_preferences(), Err(StoreError::Incompatible));
		}
		store
			.save_reading_preferences(ReadingPreferences::default())
			.unwrap();
		assert_eq!(
			store.reading_preferences().unwrap(),
			ReadingPreferences::default()
		);
	}

	#[test]
	fn known_deletions_survive_reopen_and_preserve_other_channels_accounts_and_drafts() {
		let root = std::env::temp_dir().join(format!(
			"mashcord-synthetic-deletions-{}",
			std::process::id()
		));
		std::fs::create_dir_all(&root).unwrap();
		let path = root.join("test.sqlite3");
		let mut store = LocalStore::open(&path).unwrap();
		for (account, channel, id) in [(1, 2, 10), (1, 2, 11), (1, 3, 10), (9, 2, 10)] {
			store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES(?1,?2,?3,'4','Synthetic','deleted synthetic body',0,0)", params![account.to_string(), channel.to_string(), id.to_string()]).unwrap();
		}
		store.save_draft(Id(1), Id(2), "preserved draft").unwrap();
		store.0.execute_batch("CREATE TRIGGER reject_second_deletion BEFORE DELETE ON messages WHEN old.id='11' BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;").unwrap();
		assert_eq!(
			store.delete_messages(Id(1), Id(2), &[Id(10), Id(11)]),
			Err(StoreError::Unavailable)
		);
		assert_eq!(store.load_channel(Id(1), Id(2)).unwrap().len(), 2);
		store
			.0
			.execute_batch("DROP TRIGGER reject_second_deletion;")
			.unwrap();
		// Disk deletion is independent of whether a channel is selected, stale, or loading.
		store.delete_messages(Id(1), Id(2), &[Id(10)]).unwrap();
		store
			.delete_messages(Id(1), Id(2), &[Id(11), Id(11), Id(999)])
			.unwrap();
		assert_eq!(
			store.delete_messages(Id(9), Id(2), &[Id(10); 101]),
			Err(StoreError::Capacity)
		);
		drop(store);
		let store = LocalStore::open(&path).unwrap();
		assert!(store.load_channel(Id(1), Id(2)).unwrap().is_empty());
		assert_eq!(store.load_channel(Id(1), Id(3)).unwrap().len(), 1);
		assert_eq!(store.load_channel(Id(9), Id(2)).unwrap().len(), 1);
		assert_eq!(store.load_drafts(Id(1)).unwrap()[&Id(2)], "preserved draft");
		drop(store);
		std::fs::remove_dir_all(root).unwrap();
	}

	#[test]
	fn schema_six_marker_migration_preserves_rows_and_rejects_invalid_bits() {
		let root = std::env::temp_dir().join(format!(
			"mashcord-synthetic-content-markers-{}",
			std::process::id()
		));
		std::fs::create_dir_all(&root).unwrap();
		let path = root.join("test.sqlite3");
		let mut store = LocalStore::open(&path).unwrap();
		store.save_draft(Id(1), Id(2), "preserved draft").unwrap();
		store.save_appearance(Appearance::Dark).unwrap();
		store
			.0
			.execute_batch("ALTER TABLE messages DROP COLUMN extra_content; PRAGMA user_version=6;")
			.unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2','3','4','Synthetic','preserved body',1,1)", []).unwrap();
		drop(store);
		let mut store = LocalStore::open(&path).unwrap();
		let legacy = store.load_channel(Id(1), Id(2)).unwrap();
		assert_eq!(legacy.len(), 1);
		assert_eq!(legacy[0].extra_content, model::ExtraContent::default());
		assert_eq!(legacy[0].content, "preserved body");
		assert!(legacy[0].edited && legacy[0].unsupported);
		assert_eq!(store.load_drafts(Id(1)).unwrap()[&Id(2)], "preserved draft");
		assert_eq!(store.appearance().unwrap(), Appearance::Dark);
		let version: u32 = store
			.0
			.pragma_query_value(None, "user_version", |row| row.get(0))
			.unwrap();
		assert_eq!(version, NATIVE_SCHEMA);
		let messages: Vec<_> = (0..32_u8)
			.map(|bits| {
				let mut message = legacy[0].clone();
				message.id = Id(100 + u64::from(bits));
				message.extra_content = model::ExtraContent::from_bits(bits).unwrap();
				message
			})
			.collect();
		store.save_channel(Id(1), Id(2), &messages, false).unwrap();
		drop(store);
		let store = LocalStore::open(&path).unwrap();
		let reopened = store.load_channel(Id(1), Id(2)).unwrap();
		assert_eq!(reopened.len(), 32);
		for (actual, expected) in reopened.iter().zip(&messages) {
			assert_eq!(actual.id, expected.id);
			assert_eq!(actual.extra_content, expected.extra_content);
			assert_eq!(actual.content, "preserved body");
			assert!(actual.edited && actual.unsupported);
		}
		assert!(store.load_channel(Id(9), Id(2)).unwrap().is_empty());
		for value in [
			rusqlite::types::Value::Integer(-1),
			rusqlite::types::Value::Integer(32),
			rusqlite::types::Value::Integer(256),
			rusqlite::types::Value::Real(1.5),
			rusqlite::types::Value::Text("invalid".into()),
		] {
			assert!(
				store
					.0
					.execute(
						"UPDATE messages SET extra_content=?1 WHERE id='131'",
						[&value]
					)
					.is_err()
			);
			// A tampered local database still cannot introduce unknown marker bits.
			store
				.0
				.execute_batch("PRAGMA ignore_check_constraints=ON;")
				.unwrap();
			store
				.0
				.execute(
					"UPDATE messages SET extra_content=?1 WHERE id='131'",
					[&value],
				)
				.unwrap();
			assert!(matches!(
				store.load_channel(Id(1), Id(2)),
				Err(StoreError::Incompatible)
			));
			store
				.0
				.execute("UPDATE messages SET extra_content=31 WHERE id='131'", [])
				.unwrap();
			store
				.0
				.execute_batch("PRAGMA ignore_check_constraints=OFF;")
				.unwrap();
		}
		assert_eq!(store.load_drafts(Id(1)).unwrap()[&Id(2)], "preserved draft");
		assert_eq!(store.appearance().unwrap(), Appearance::Dark);
		drop(store);
		std::fs::remove_dir_all(root).unwrap();
	}
	#[test]
	fn schema_five_mentions_round_trip_and_reject_oversized_metadata() {
		let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		store.save_draft(Id(1), Id(2), "kept draft").unwrap();
		store
			.0
			.execute_batch("ALTER TABLE messages DROP COLUMN mentions; PRAGMA user_version=5;")
			.unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2','3','4','Synthetic','<@5>',0,0)",[]).unwrap();
		let mut store = LocalStore::initialize(store.0).unwrap();
		let mut messages = store.load_channel(Id(1), Id(2)).unwrap();
		assert!(messages[0].reactions.is_none());
		assert!(messages[0].mentions.is_empty());
		assert_eq!(store.load_drafts(Id(1)).unwrap()[&Id(2)], "kept draft");
		messages[0].mentions = vec![User {
			primary_guild: None,
			cosmetics: None,
			id: Id(5),
			name: "Mentioned user".into(),
			avatar: None,
			webhook: false,
			kind: Default::default(),
			discriminator: 0,
		}];
		store.save_channel(Id(1), Id(2), &messages, false).unwrap();
		assert_eq!(
			store.load_channel(Id(1), Id(2)).unwrap()[0].mentions[0].name,
			"Mentioned user"
		);
		let excessive = serde_json::to_string(&vec![messages[0].mentions[0].clone(); 101]).unwrap();
		store
			.0
			.execute("UPDATE messages SET mentions=?1", [excessive])
			.unwrap();
		assert!(matches!(
			store.load_channel(Id(1), Id(2)),
			Err(StoreError::Incompatible)
		));
		store
			.0
			.execute(
				"UPDATE messages SET mentions=?1",
				[" ".repeat(128 * 1024 + 1)],
			)
			.unwrap();
		assert!(matches!(
			store.load_channel(Id(1), Id(2)),
			Err(StoreError::Capacity)
		));
	}
	#[test]
	fn schema_four_attachment_migration_reopen_and_limits() {
		let root = std::env::temp_dir().join(format!(
			"mashcord-synthetic-attachments-{}",
			std::process::id()
		));
		std::fs::create_dir_all(&root).unwrap();
		let path = root.join("test.sqlite3");
		let mut store = LocalStore::open(&path).unwrap();
		store.save_draft(Id(1), Id(2), "synthetic draft").unwrap();
		store
			.0
			.execute_batch("ALTER TABLE messages DROP COLUMN attachments; PRAGMA user_version=4;")
			.unwrap();
		store.0.execute(r#"INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported,embeds,embeds_suppressed) VALUES('1','2','3','4','Synthetic','body',0,0,'[{"title":"kept embed"}]',1)"#, []).unwrap();
		drop(store);
		let mut store = LocalStore::open(&path).unwrap();
		let mut loaded = store.load_channel(Id(1), Id(2)).unwrap();
		assert!(loaded[0].attachments.is_empty());
		assert_eq!(loaded[0].embeds[0].title.as_deref(), Some("kept embed"));
		assert!(loaded[0].embeds_suppressed);
		assert_eq!(store.load_drafts(Id(1)).unwrap()[&Id(2)], "synthetic draft");
		loaded[0].attachments = vec![model::Attachment {
			duration_ms: None,
			waveform: Vec::new(),
			id: Id(5),
			filename: "SPOILER_synthetic.png".into(),
			description: Some("Synthetic alt text".into()),
			content_type: Some("image/png".into()),
			size: 2048,
			spoiler: true,
			media: model::EmbedMedia {
				url: Some("https://cdn.discordapp.com/attachments/2/5/synthetic.png".into()),
				width: 640,
				height: 480,
				..Default::default()
			},
		}];
		store.save_channel(Id(1), Id(2), &loaded, false).unwrap();
		drop(store);
		let store = LocalStore::open(&path).unwrap();
		assert_eq!(
			store.load_channel(Id(1), Id(2)).unwrap()[0].attachments,
			loaded[0].attachments
		);
		assert!(store.load_channel(Id(9), Id(2)).unwrap().is_empty());
		for (json, error) in [
			("invalid JSON".to_owned(), StoreError::Incompatible),
			(
				serde_json::to_string(&vec![loaded[0].attachments[0].clone(); 11]).unwrap(),
				StoreError::Incompatible,
			),
			(" ".repeat(MAX_MEDIA_JSON + 1), StoreError::Capacity),
		] {
			store
				.0
				.execute("UPDATE messages SET attachments=?1", [json])
				.unwrap();
			assert!(matches!(store.load_channel(Id(1), Id(2)), Err(actual) if actual == error));
		}
		drop(store);
		std::fs::remove_dir_all(root).unwrap();
	}
	#[test]
	fn schema_three_and_untrusted_cached_embeds_remain_bounded() {
		let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		store.0.execute_batch("ALTER TABLE messages DROP COLUMN embeds; ALTER TABLE messages DROP COLUMN embeds_suppressed; PRAGMA user_version=3;").unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2','3','4','Synthetic','body',0,0)", []).unwrap();
		let store = LocalStore::initialize(store.0).unwrap();
		let loaded = store.load_channel(Id(1), Id(2)).unwrap();
		assert_eq!(loaded[0].content, "body");
		assert!(loaded[0].embeds.is_empty());
		assert!(!loaded[0].embeds_suppressed);
		let version: u32 = store
			.0
			.pragma_query_value(None, "user_version", |r| r.get(0))
			.unwrap();
		assert_eq!(version, NATIVE_SCHEMA);
		for (json, error) in [
			("broken JSON".to_owned(), StoreError::Incompatible),
			(
				serde_json::to_string(&vec![model::Embed::default(); 11]).unwrap(),
				StoreError::Incompatible,
			),
			(
				serde_json::json!([{"fields": vec![model::EmbedField::default(); 26]}]).to_string(),
				StoreError::Incompatible,
			),
			(" ".repeat(MAX_MEDIA_JSON + 1), StoreError::Capacity),
		] {
			store
				.0
				.execute("UPDATE messages SET embeds=?1", [json])
				.unwrap();
			assert!(matches!(store.load_channel(Id(1), Id(2)), Err(actual) if actual == error));
		}
		store
			.0
			.execute(
				"UPDATE messages SET embeds='[]',content=?1",
				["x".repeat(64 * 1024 + 1)],
			)
			.unwrap();
		assert!(matches!(
			store.load_channel(Id(1), Id(2)),
			Err(StoreError::Capacity)
		));
	}
	#[test]
	fn account_isolation_draft_reopen_eviction_and_logout() {
		let root =
			std::env::temp_dir().join(format!("mashcord-synthetic-store-{}", std::process::id()));
		std::fs::create_dir_all(&root).unwrap();
		let path = root.join("test.sqlite3");
		let legacy = Connection::open(&path).unwrap();
		legacy.execute_batch("CREATE TABLE IF NOT EXISTS messages(account TEXT NOT NULL,channel TEXT NOT NULL,id TEXT NOT NULL,author TEXT NOT NULL,name TEXT NOT NULL,content TEXT NOT NULL,edited INTEGER NOT NULL,reply TEXT,unsupported INTEGER NOT NULL,PRIMARY KEY(account,channel,id)); PRAGMA user_version=1;").unwrap();
		legacy.execute("INSERT OR REPLACE INTO messages(account,channel,id,author,name,content,edited,reply,unsupported) VALUES('9','90','900','9','Legacy','Synthetic',0,NULL,0)", []).unwrap();
		drop(legacy);
		let mut store = LocalStore::open(&path).unwrap();
		let upgraded = store.load_channel(Id(9), Id(90)).unwrap();
		assert!(upgraded[0].author.avatar.is_none());
		assert_eq!(upgraded[0].author.discriminator, 0);
		assert!(upgraded[0].embeds.is_empty());
		assert!(!upgraded[0].embeds_suppressed);
		assert_eq!(store.appearance().unwrap(), Appearance::System);
		store.save_appearance(Appearance::Light).unwrap();
		store.save_draft(Id(1), Id(20), "synthetic draft").unwrap();
		// The prior schema remains readable and is upgraded without losing drafts.
		store.0.pragma_update(None, "user_version", 1).unwrap();
		drop(store);
		let mut store = LocalStore::open(&path).unwrap();
		assert_eq!(store.appearance().unwrap(), Appearance::Light);
		store.save_appearance(Appearance::Dark).unwrap();
		store.0.execute_batch("PRAGMA query_only=ON;").unwrap();
		assert_eq!(
			store.save_appearance(Appearance::System),
			Err(StoreError::Unavailable)
		);
		assert_eq!(store.appearance().unwrap(), Appearance::Dark);
		store.0.execute_batch("PRAGMA query_only=OFF;").unwrap();
		assert_eq!(
			store.load_drafts(Id(1)).unwrap()[&Id(20)],
			"synthetic draft"
		);
		assert!(store.load_drafts(Id(2)).unwrap().is_empty());
		for channel in 1..=63 {
			store
				.save_draft(Id(3), Id(channel), "other synthetic draft")
				.unwrap();
		}
		assert_eq!(
			store.save_draft(Id(1), Id(21), "over capacity"),
			Err(StoreError::Capacity)
		);
		assert_eq!(store.load_drafts(Id(1)).unwrap().len(), 1);
		assert_eq!(
			store.load_drafts(Id(1)).unwrap()[&Id(20)],
			"synthetic draft"
		);
		for channel in 1..=30 {
			let mut message = Message {
				poll: None,
				flags: 0,
				sticker_items: vec![],
				components: vec![],
				application_id: None,
				ephemeral: false,
				loading: false,
				reactions: Some(vec![]),
				id: Id(100),
				channel: Id(channel),
				author: User {
					primary_guild: None,
					cosmetics: None,
					id: Id(1),
					name: "Synthetic".into(),
					avatar: Some("0123456789abcdef0123456789abcdef".into()),
					webhook: false,
					kind: Default::default(),
					discriminator: 1234,
				},
				content: "synthetic".into(),
				edited: false,
				edited_at: None,
				reply_to: None,
				unsupported: false,
				extra_content: model::ExtraContent::default(),
				kind: 0,
				reply_deleted: false,
				interaction: None,
				forwarded: false,
				embeds: vec![model::Embed {
					title: Some("Cached synthetic embed".into()),
					..Default::default()
				}],
				author_nick: None,
				author_roles: vec![],
				mention_roles: vec![],
				mention_everyone: false,
				suppress_notifications: false,
				tts: false,
				mentions: Vec::new(),
				embeds_suppressed: true,
				attachments: Vec::new(),
				nonce: None,
				revision: 0,
			};
			// Notification targeting is session-only; disk hydration never replays it.
			message.mention_roles = vec![Id(77)];
			message.mention_everyone = true;
			message.suppress_notifications = true;
			store
				.save_channel(Id(1), Id(channel), &[message], false)
				.unwrap();
		}
		let count: i64 = store
			.0
			.query_row("SELECT count(*) FROM channels", [], |r| r.get(0))
			.unwrap();
		assert_eq!(count, 20);
		assert!(store.load_channel(Id(2), Id(30)).unwrap().is_empty());
		drop(store);
		let mut store = LocalStore::open(&path).unwrap();
		let cached = store.load_channel(Id(1), Id(30)).unwrap();
		assert_eq!(
			cached[0].embeds[0].title.as_deref(),
			Some("Cached synthetic embed")
		);
		assert!(cached[0].embeds_suppressed);
		assert!(cached[0].mention_roles.is_empty());
		assert!(!cached[0].mention_everyone);
		assert!(!cached[0].suppress_notifications);
		let cached_author = &cached[0].author;
		assert_eq!(
			cached_author.avatar.as_deref(),
			Some("0123456789abcdef0123456789abcdef")
		);
		assert_eq!(cached_author.discriminator, 1234);
		// A failed logout must leave the whole account transaction intact.
		store.0.execute_batch("CREATE TRIGGER reject_draft_delete BEFORE DELETE ON drafts BEGIN SELECT RAISE(ABORT, 'synthetic failure'); END;").unwrap();
		assert_eq!(store.forget_account(Id(1)), Err(StoreError::Unavailable));
		assert!(!store.load_channel(Id(1), Id(30)).unwrap().is_empty());
		assert!(!store.load_drafts(Id(1)).unwrap().is_empty());
		store
			.0
			.execute_batch("DROP TRIGGER reject_draft_delete;")
			.unwrap();
		store.forget_account(Id(1)).unwrap();
		assert!(store.load_drafts(Id(1)).unwrap().is_empty());
		assert!(store.load_channel(Id(1), Id(30)).unwrap().is_empty());
		assert_eq!(store.appearance().unwrap(), Appearance::Dark);
		assert_eq!(store.theme_variant().unwrap(), None);
		store.save_theme_variant(Some("onyx")).unwrap();
		assert_eq!(store.theme_variant().unwrap().as_deref(), Some("onyx"));
		store.save_theme_variant(Some("sunset")).unwrap();
		assert_eq!(store.theme_variant().unwrap().as_deref(), Some("sunset"));
		assert_eq!(
			store.save_theme_variant(Some(&"x".repeat(40))),
			Err(StoreError::Capacity)
		);
		store.save_theme_variant(None).unwrap();
		assert_eq!(store.theme_variant().unwrap(), None);
		store.save_appearance(Appearance::System).unwrap();
		drop(store);
		let store = LocalStore::open(&path).unwrap();
		assert_eq!(store.appearance().unwrap(), Appearance::System);
		drop(store);
		std::fs::remove_dir_all(root).unwrap();
	}
}

#[cfg(test)]
mod component_storage_tests {
	use super::*;

	#[test]
	fn components_migrate_round_trip_and_never_persist_private_replies() {
		let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2','3','4','Synthetic','kept',0,0)", []).unwrap();
		for column in ["components", "application_id", "original_flags"] {
			store
				.0
				.execute_batch(&format!(
					"ALTER TABLE messages DROP COLUMN {column}; PRAGMA user_version=18;"
				))
				.unwrap();
			store = LocalStore::initialize(store.0).unwrap();
		}
		let mut messages = store.load_channel(Id(1), Id(2)).unwrap();
		messages[0].flags = !64;
		messages[0].application_id = Some(Id(4));
		messages[0].components = vec![model::Component {
			kind: 2,
			custom_id: Some("synthetic".into()),
			label: Some("Press".into()),
			style: Some(1),
			..Default::default()
		}];
		store.save_channel(Id(1), Id(2), &messages, false).unwrap();
		store = LocalStore::initialize(store.0).unwrap();
		let loaded = store.load_channel(Id(1), Id(2)).unwrap();
		assert_eq!(loaded[0].components, messages[0].components);
		assert_eq!(loaded[0].application_id, Some(Id(4)));
		assert_eq!(loaded[0].flags, !64);
		messages[0].ephemeral = true;
		messages[0].content = "private synthetic reply".into();
		assert_eq!(
			store.save_channel(Id(1), Id(2), &messages, false),
			Err(StoreError::Capacity)
		);
		assert_eq!(store.load_channel(Id(1), Id(2)).unwrap()[0].content, "kept");
	}
	#[test]
	fn stickers_migrate_round_trip_and_reject_oversized_metadata() {
		let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		store.0.execute("INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported) VALUES('1','2','3','4','Synthetic','kept',0,0)", []).unwrap();
		store
			.0
			.execute_batch(
				"ALTER TABLE messages DROP COLUMN sticker_items; PRAGMA user_version=20;",
			)
			.unwrap();
		store = LocalStore::initialize(store.0).unwrap();
		let mut messages = store.load_channel(Id(1), Id(2)).unwrap();
		assert!(messages[0].sticker_items.is_empty());
		messages[0].sticker_items.push(model::Sticker {
			id: Id(99),
			name: "Wave".into(),
			description: String::new(),
			tags: String::new(),
			format_type: 1,
			guild_id: None,
			pack_id: None,
			available: true,
		});
		store.save_channel(Id(1), Id(2), &messages, false).unwrap();
		store = LocalStore::initialize(store.0).unwrap();
		assert_eq!(
			store.load_channel(Id(1), Id(2)).unwrap()[0].sticker_items,
			messages[0].sticker_items
		);
		messages[0].sticker_items[0].name = "x".repeat(121);
		assert_eq!(
			store.save_channel(Id(1), Id(2), &messages, false),
			Err(StoreError::Capacity)
		);
	}
	#[test]
	fn power_modules_round_trip_corrupt_fallback_and_size_cap() {
		let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		assert_eq!(
			store.load_power_modules().unwrap(),
			model::PowerModulesConfig::default()
		);

		let mut config = model::PowerModulesConfig::default();
		config.set_enabled(model::PowerModuleId::AlwaysExpandRoles, true);
		config.set_enabled(model::PowerModuleId::OnePingPerDM, true);
		config.set_enabled(model::PowerModuleId::VolumeBooster, true);
		config.volume_booster_max_percent = 350;
		config.server_columns = 3;
		config.message_group_spacing_px = 12;
		config.saturation_percent = 80;
		config.custom_timestamp_format = "%H:%M:%S".into();
		config.codeblock_theme = "github-dark".into();
		config
			.text_replace_rules
			.push(("shrug".into(), "¯\\_(ツ)_/¯".into()));
		config.keyword_notify_patterns.push("release".into());
		config.set_enabled(model::PowerModuleId::VoiceWatcher, true);
		config.voice_watcher.add_target("123456789012345678");
		config.voice_watcher.min_leaves = 4;
		config.voice_watcher.window_secs = 8;
		config.voice_watcher.cooldown_secs = 10;
		config.voice_watcher.play_sound = false;
		config.voice_watcher.os_notification = true;
		config.voice_watcher.include_target_leave = true;
		config.translate_inline.target_lang = "en".into();
		config.translate_inline.endpoint_url = "https://translate.example/api".into();
		config.custom_rpc_native.app_name = "MashCord".into();
		config.custom_rpc_native.details = "Testing".into();
		config.custom_rpc_native.state = "Active".into();

		store.save_power_modules(&config).unwrap();
		let loaded = store.load_power_modules().unwrap();
		assert_eq!(loaded, config);

		// Oversized serialized payload (> 64 KiB via JSON escaping expansion) is rejected
		// with StoreError::Capacity without overwriting the last valid saved row.
		let mut oversized = config.clone();
		let escaped = "\u{0001}".repeat(model::power_modules::MAX_TEXT_REPLACE_BYTES);
		oversized.text_replace_rules = (0..model::power_modules::MAX_TEXT_REPLACE_RULES)
			.map(|_| (escaped.clone(), escaped.clone()))
			.collect();
		assert_eq!(
			store.save_power_modules(&oversized),
			Err(StoreError::Capacity)
		);
		assert_eq!(store.load_power_modules().unwrap(), config);

		// Unknown module keys from a newer build are ignored while known toggles survive,
		// and omitted newer config structs fall back to defaults.
		store
			.0
			.execute(
				"UPDATE power_modules SET value=?1 WHERE singleton=1",
				[
					r#"{"toggles":{"always_expand_roles":true,"future_unknown_mod":true},"server_columns":9}"#,
				],
			)
			.unwrap();
		let forward = store.load_power_modules().unwrap();
		assert!(forward.is_enabled(model::PowerModuleId::AlwaysExpandRoles));
		assert_eq!(
			forward.server_columns,
			model::power_modules::MAX_SERVER_COLUMNS
		);
		assert_eq!(
			forward.voice_watcher,
			model::power_modules::VoiceWatcherConfig::default()
		);
		assert_eq!(
			forward.translate_inline,
			model::power_modules::TranslateInlineConfig::default()
		);
		assert_eq!(
			forward.custom_rpc_native,
			model::power_modules::CustomRpcNativeConfig::default()
		);

		// Corrupt JSON gracefully falls back to defaults.
		store
			.0
			.execute(
				"UPDATE power_modules SET value='{not valid json' WHERE singleton=1",
				[],
			)
			.unwrap();
		assert_eq!(
			store.load_power_modules().unwrap(),
			model::PowerModulesConfig::default()
		);
	}

	#[test]
	fn custom_css_round_trip_size_cap_and_validation() {
		let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		assert_eq!(
			store.load_custom_css().unwrap(),
			CustomCssSettings::default()
		);

		let saved = CustomCssSettings {
			enabled: true,
			css: ":root { --brand-experiment: #ff3366; }\n[data-surface=\"chat\"] { background: #101418; }".into(),
			active_theme_file: Some("midnight.theme.css".into()),
		};
		store.save_custom_css(&saved).unwrap();
		assert_eq!(store.load_custom_css().unwrap(), saved);

		// Re-initializing keeps the saved Custom CSS row intact.
		let store = LocalStore::initialize(store.0).unwrap();
		assert_eq!(store.load_custom_css().unwrap(), saved);

		// Exact 256 KiB payload is accepted.
		let at_cap = CustomCssSettings {
			enabled: true,
			css: "a".repeat(MAX_CUSTOM_CSS_BYTES),
			active_theme_file: Some("cap.theme.css".into()),
		};
		store.save_custom_css(&at_cap).unwrap();
		assert_eq!(
			store.load_custom_css().unwrap().css.len(),
			MAX_CUSTOM_CSS_BYTES
		);

		// Exceeding 256 KiB is rejected without clobbering previously saved state.
		let over_cap = CustomCssSettings {
			enabled: true,
			css: "b".repeat(MAX_CUSTOM_CSS_BYTES + 1),
			active_theme_file: None,
		};
		assert_eq!(store.save_custom_css(&over_cap), Err(StoreError::Capacity));
		assert_eq!(store.load_custom_css().unwrap(), at_cap);

		// Clamping respects UTF-8 character boundaries (4-byte emoji near boundary).
		let mut multibyte = "x".repeat(MAX_CUSTOM_CSS_BYTES - 2);
		multibyte.push('🎨');
		let clamped = CustomCssSettings {
			enabled: true,
			css: multibyte,
			active_theme_file: Some("../escape.css".into()),
		}
		.clamped();
		assert!(clamped.css.len() <= MAX_CUSTOM_CSS_BYTES);
		assert_eq!(clamped.css.len(), MAX_CUSTOM_CSS_BYTES - 2);
		assert_eq!(clamped.active_theme_file, None);

		// Path traversal / invalid theme filenames are rejected.
		for bad in [
			"",
			"../secret.css",
			"sub/theme.css",
			"sub\\theme.css",
			"/etc/passwd",
			"a\0b.css",
			&"x".repeat(MAX_CSS_THEME_FILE_BYTES + 1),
		] {
			let invalid = CustomCssSettings {
				enabled: false,
				css: String::new(),
				active_theme_file: Some(bad.into()),
			};
			assert_eq!(
				store.save_custom_css(&invalid),
				Err(StoreError::Incompatible),
				"expected invalid theme file {bad:?} to be rejected"
			);
		}

		// Resetting to defaults deletes the singleton row cleanly.
		store
			.save_custom_css(&CustomCssSettings::default())
			.unwrap();
		assert_eq!(
			store.load_custom_css().unwrap(),
			CustomCssSettings::default()
		);
		let count: i64 = store
			.0
			.query_row("SELECT count(*) FROM custom_css", [], |row| row.get(0))
			.unwrap();
		assert_eq!(count, 0);
	}

	#[test]
	fn message_logs_round_trip_cap_eviction_and_clear_on_purge() {
		let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		let account_a = Id(11);
		let account_b = Id(22);

		let sample = vec![
			model::LoggedMessageEntry {
				message_id: Id(101),
				channel_id: Id(20),
				guild_id: Some(Id(10)),
				author_id: Id(2),
				author_name: "Alice".into(),
				timestamp: 1_700_000_001_000,
				kind: model::LoggedMessageKind::Deleted,
				content: "deleted hello".into(),
				ghost_ping: true,
			},
			model::LoggedMessageEntry {
				message_id: Id(102),
				channel_id: Id(20),
				guild_id: Some(Id(10)),
				author_id: Id(3),
				author_name: "Bob".into(),
				timestamp: 1_700_000_002_000,
				kind: model::LoggedMessageKind::Edited {
					before: "before text".into(),
					after: "after text".into(),
				},
				content: "after text".into(),
				ghost_ping: false,
			},
			model::LoggedMessageEntry {
				message_id: Id(103),
				channel_id: Id(21),
				guild_id: None,
				author_id: Id(4),
				author_name: "Cara".into(),
				timestamp: 1_700_000_003_000,
				kind: model::LoggedMessageKind::GhostPing,
				content: "dm ghost ping".into(),
				ghost_ping: true,
			},
		];
		store.append_message_logs(account_a, &sample).unwrap();
		store.append_message_logs(account_b, &sample[..1]).unwrap();
		assert_eq!(store.load_message_logs(account_a).unwrap(), sample);
		assert_eq!(store.load_message_logs(account_b).unwrap(), &sample[..1]);

		// Explicit clear removes only account_a's logs.
		store.clear_message_logs(account_a).unwrap();
		assert!(store.load_message_logs(account_a).unwrap().is_empty());
		assert_eq!(store.load_message_logs(account_b).unwrap().len(), 1);

		// Logout purge via forget_account clears account_b's logs too.
		store.forget_account(account_b).unwrap();
		assert!(store.load_message_logs(account_b).unwrap().is_empty());

		// Row-cap eviction keeps only the newest MAX_LOG_ENTRIES rows oldest-first.
		let overflow: Vec<model::LoggedMessageEntry> = (1..=(model::message_log::MAX_LOG_ENTRIES
			as u64 + 25))
			.map(|i| model::LoggedMessageEntry {
				message_id: Id(i),
				channel_id: Id(20),
				guild_id: Some(Id(10)),
				author_id: Id(2),
				author_name: "Alice".into(),
				timestamp: i as i64,
				kind: model::LoggedMessageKind::Deleted,
				content: format!("entry-{i}"),
				ghost_ping: false,
			})
			.collect();
		store.append_message_logs(account_a, &overflow).unwrap();
		let loaded = store.load_message_logs(account_a).unwrap();
		assert_eq!(loaded.len(), model::message_log::MAX_LOG_ENTRIES);
		assert_eq!(loaded.first().unwrap().message_id, Id(26));
		assert_eq!(
			loaded.last().unwrap().message_id,
			Id(model::message_log::MAX_LOG_ENTRIES as u64 + 25)
		);

		// Byte-cap eviction prunes oldest rows when cumulative size exceeds 1 MiB.
		store.clear_message_logs(account_a).unwrap();
		let big_text = "b".repeat(model::message_log::MAX_LOG_CONTENT_BYTES);
		let heavy: Vec<model::LoggedMessageEntry> = (1..=320_u64)
			.map(|i| model::LoggedMessageEntry {
				message_id: Id(i),
				channel_id: Id(20),
				guild_id: Some(Id(10)),
				author_id: Id(2),
				author_name: "Alice".into(),
				timestamp: i as i64,
				kind: model::LoggedMessageKind::Deleted,
				content: big_text.clone(),
				ghost_ping: false,
			})
			.collect();
		store.append_message_logs(account_a, &heavy).unwrap();
		let bounded = store.load_message_logs(account_a).unwrap();
		let total_bytes: usize = bounded.iter().map(model::LoggedMessageEntry::bytes).sum();
		assert!(total_bytes <= model::message_log::MAX_LOG_BYTES);
		assert!(bounded.len() < 320);
		assert_eq!(bounded.last().unwrap().message_id, Id(320));
	}

	#[test]
	fn message_bookmarks_round_trip_cap_isolation_and_forget_cleanup() {
		let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		let account_a = Id(101);
		let account_b = Id(202);

		let first = model::MessageBookmark {
			message_id: Id(5001),
			channel_id: Id(20),
			guild_id: Some(Id(10)),
			author_name: "Alice".into(),
			channel_name: "general".into(),
			excerpt: "Important deploy checklist".into(),
			saved_at_unix_ms: 1_700_000_001_000,
			reminder_note: "Review before release".into(),
		};
		let dm_bookmark = model::MessageBookmark {
			message_id: Id(5002),
			channel_id: Id(21),
			guild_id: None,
			author_name: "Bob".into(),
			channel_name: "Bob".into(),
			excerpt: "Meeting notes".into(),
			saved_at_unix_ms: 1_700_000_002_000,
			reminder_note: String::new(),
		};
		store.upsert_bookmark(account_a, &first).unwrap();
		store.upsert_bookmark(account_a, &dm_bookmark).unwrap();
		store.upsert_bookmark(account_b, &first).unwrap();

		// Newest first ordering & account isolation.
		let loaded_a = store.load_bookmarks(account_a).unwrap();
		assert_eq!(loaded_a, vec![dm_bookmark.clone(), first.clone()]);
		assert_eq!(
			store.load_bookmarks(account_b).unwrap(),
			vec![first.clone()]
		);

		// Upsert updates reminder_note in place without duplicating.
		let mut updated = first.clone();
		updated.reminder_note = "Updated note".into();
		store.upsert_bookmark(account_a, &updated).unwrap();
		let loaded_a = store.load_bookmarks(account_a).unwrap();
		assert_eq!(loaded_a.len(), 2);
		assert_eq!(loaded_a[1].reminder_note, "Updated note");

		// Remove deletes only the targeted message for that account.
		store.remove_bookmark(account_a, first.message_id).unwrap();
		assert_eq!(store.load_bookmarks(account_a).unwrap(), vec![dm_bookmark]);
		assert_eq!(store.load_bookmarks(account_b).unwrap(), vec![first]);

		// forget_account removes all bookmarks for account_b without affecting account_a.
		store.forget_account(account_b).unwrap();
		assert!(store.load_bookmarks(account_b).unwrap().is_empty());
		assert_eq!(store.load_bookmarks(account_a).unwrap().len(), 1);

		// 200-item cap prunes oldest bookmarks per account.
		store.forget_account(account_a).unwrap();
		let total_inserted = model::bookmarks::MAX_BOOKMARKS as u64 + 12;
		for i in 1..=total_inserted {
			let entry = model::MessageBookmark {
				message_id: Id(i),
				channel_id: Id(20),
				guild_id: Some(Id(10)),
				author_name: "Alice".into(),
				channel_name: "general".into(),
				excerpt: format!("bookmark-{i}"),
				saved_at_unix_ms: i * 1_000,
				reminder_note: String::new(),
			};
			store.upsert_bookmark(account_a, &entry).unwrap();
		}
		let capped = store.load_bookmarks(account_a).unwrap();
		assert_eq!(capped.len(), model::bookmarks::MAX_BOOKMARKS);
		assert_eq!(capped.first().unwrap().message_id, Id(total_inserted));
		assert_eq!(capped.last().unwrap().message_id, Id(13));
		let total_bytes: usize = capped.iter().map(model::MessageBookmark::bytes).sum();
		assert!(total_bytes <= model::bookmarks::MAX_BOOKMARKS_TOTAL_BYTES);
	}

	#[test]
	fn rejects_oversized_tampered_rows_and_zero_presence_expiry() {
		let store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		// Tampered oversized app_preferences must classify as Incompatible, not Unavailable.
		store
			.0
			.execute_batch(
				"PRAGMA ignore_check_constraints=ON;
				 INSERT INTO app_preferences VALUES(1, printf('%.*c', 16385, 'x'));
				 INSERT INTO theme_variant VALUES(1, printf('%.*c', 33, 'x'));
				 INSERT INTO drafts VALUES('1', '2', printf('%.*c', 8193, 'x'));
				 PRAGMA ignore_check_constraints=OFF;",
			)
			.unwrap();
		assert_eq!(store.app_preferences(), Err(StoreError::Incompatible));
		assert_eq!(store.theme_variant(), Err(StoreError::Incompatible));
		assert_eq!(store.load_drafts(Id(1)), Err(StoreError::Capacity));

		// Zero expiry would be silently dropped by account_presences(), so save must reject it.
		let bad_presence = model::OwnPresence {
			status: model::PresenceStatus::Online,
			custom_status: "Busy".into(),
			emoji_id: None,
			emoji_name: None,
			expires_at_ms: Some(0),
		};
		assert_eq!(
			store.save_account_presence(Id(1), &bad_presence),
			Err(StoreError::Capacity)
		);
	}

	#[test]
	fn startup_bundle_reads_all_singletons_and_active_workspace_in_one_transaction() {
		let mut store = LocalStore::initialize(Connection::open_in_memory().unwrap()).unwrap();
		// Empty database returns defaults and no active workspace snapshot.
		let empty = store.load_startup_bundle().unwrap();
		assert_eq!(empty.app_preferences.unwrap(), AppPreferences::default());
		assert_eq!(empty.appearance.unwrap(), Appearance::System);
		assert_eq!(empty.theme_variant.unwrap(), None);
		assert!(empty.accounts.unwrap().is_empty());
		assert!(empty.account_presences.unwrap().is_empty());
		assert!(empty.minimize_to_tray.unwrap());
		assert!(!empty.game_activity.unwrap());
		assert_eq!(
			empty.reading_preferences.unwrap(),
			ReadingPreferences::default()
		);
		assert_eq!(
			empty.power_modules.unwrap(),
			model::PowerModulesConfig::default()
		);
		assert_eq!(empty.custom_css.unwrap(), CustomCssSettings::default());
		assert_eq!(empty.active_account, None);
		assert_eq!(empty.workspace_snapshot.unwrap(), None);
		assert!(empty.last_channel_messages.unwrap().is_empty());
		assert!(!empty.last_channel_history_start.unwrap());

		// Populate singletons, active account, workspace snapshot, and cached messages.
		let prefs = AppPreferences {
			hide_title_bar: true,
			..Default::default()
		};
		store.save_app_preferences(&prefs).unwrap();
		store.save_appearance(Appearance::Dark).unwrap();
		store.save_theme_variant(Some("midnight")).unwrap();
		store.save_minimize_to_tray(false).unwrap();
		store.save_game_activity_enabled(true).unwrap();
		let reading = ReadingPreferences {
			zoom_percent: 110,
			..Default::default()
		};
		store.save_reading_preferences(reading).unwrap();
		let css = CustomCssSettings {
			enabled: true,
			css: "/* synthetic */".into(),
			active_theme_file: Some("custom.theme.css".into()),
		};
		store.save_custom_css(&css).unwrap();
		let account = model::SavedAccount {
			id: Id(77),
			name: "bundleuser".into(),
			display: Some("Bundle User".into()),
			avatar: None,
			discriminator: 0,
			has_token: true,
		};
		store.save_account(&account).unwrap();
		let presence = model::OwnPresence {
			status: model::PresenceStatus::DoNotDisturb,
			custom_status: "Focusing".into(),
			emoji_id: Some(Id(99)),
			emoji_name: Some("focus".into()),
			expires_at_ms: None,
		};
		store.save_account_presence(account.id, &presence).unwrap();
		let snapshot = WorkspaceSnapshot {
			version: WORKSPACE_SNAPSHOT_VERSION,
			current_user: account.user(),
			guilds: vec![SnapshotGuild {
				id: Id(10),
				name: "Guild".into(),
				icon: None,
				banner: None,
				channels: vec![SnapshotChannel {
					id: Id(20),
					parent_id: None,
					kind: 0,
					position: 0,
					name: "general".into(),
					icon: None,
					last_message: Some(Id(500)),
					recipients: Vec::new(),
					nsfw: false,
				}],
			}],
			private_channels: Vec::new(),
			last_selected_guild: Some(Id(10)),
			last_selected_channel: Some(Id(20)),
			recent_channels: Vec::new(),
		};
		store
			.save_workspace_snapshot(account.id, &snapshot)
			.unwrap();
		store
			.0
			.execute(
				"INSERT INTO messages(account,channel,id,author,name,content,edited,unsupported)
                 VALUES('77','20','500','77','Bundle User','Instant Frame 1',0,0)",
				[],
			)
			.unwrap();
		store
			.0
			.execute("INSERT INTO history_starts VALUES('77','20','500')", [])
			.unwrap();

		let bundle = store.load_startup_bundle().unwrap();
		assert_eq!(bundle.app_preferences.unwrap(), prefs);
		assert_eq!(bundle.appearance.unwrap(), Appearance::Dark);
		assert_eq!(bundle.theme_variant.unwrap().as_deref(), Some("midnight"));
		assert_eq!(bundle.accounts.unwrap().len(), 1);
		assert_eq!(
			bundle.account_presences.unwrap().get(&Id(77)),
			Some(&presence)
		);
		assert!(!bundle.minimize_to_tray.unwrap());
		assert!(bundle.game_activity.unwrap());
		assert_eq!(bundle.reading_preferences.unwrap(), reading);
		assert_eq!(bundle.custom_css.unwrap(), css);
		assert_eq!(bundle.active_account, Some(Id(77)));
		assert_eq!(bundle.workspace_snapshot.unwrap(), Some(snapshot));
		let messages = bundle.last_channel_messages.unwrap();
		assert_eq!(messages.len(), 1);
		assert_eq!(messages[0].content, "Instant Frame 1");
		assert!(bundle.last_channel_history_start.unwrap());
	}
}

#[cfg(debug_assertions)]
impl LocalStore {
	/// In-memory migration and persistence check; never opens the account database.
	pub fn debug_double_click_reaction_check() {
		let store = Self::initialize(Connection::open_in_memory().unwrap()).unwrap();
		let mut preferences = ReadingPreferences {
			zoom_percent: 125,
			..Default::default()
		};
		store.save_reading_preferences(preferences).unwrap();
		store
			.0
			.execute_batch(
				"ALTER TABLE reading_preferences DROP COLUMN double_click_reaction; ALTER TABLE reading_preferences DROP COLUMN double_click_reaction_enabled; PRAGMA user_version=27;",
			)
			.unwrap();
		let store = Self::initialize(store.0).unwrap();
		assert_eq!(store.reading_preferences().unwrap(), preferences);
		assert!(
			!store
				.reading_preferences()
				.unwrap()
				.double_click_reaction_enabled
		);
		assert_eq!(preferences.double_click_emoji(), "❤️");
		preferences.double_click_reaction = 3;
		store.save_reading_preferences(preferences).unwrap();
		store.0.execute_batch("ALTER TABLE reading_preferences DROP COLUMN double_click_reaction_enabled; PRAGMA user_version=28;").unwrap();
		let store = Self::initialize(store.0).unwrap();
		assert_eq!(
			store.reading_preferences().unwrap(),
			preferences,
			"migration preserves the chosen emoji and defaults to disabled"
		);
		preferences.double_click_reaction_enabled = true;
		store.save_reading_preferences(preferences).unwrap();
		let store = Self::initialize(store.0).unwrap();
		assert_eq!(store.reading_preferences().unwrap(), preferences);
		assert_eq!(
			store.reading_preferences().unwrap().double_click_emoji(),
			"🎉"
		);
		let invalid = ReadingPreferences {
			double_click_reaction_enabled: false,
			double_click_reaction: u8::MAX,
			..preferences
		};
		assert_eq!(
			store.save_reading_preferences(invalid),
			Err(StoreError::Capacity)
		);
		assert_eq!(store.reading_preferences().unwrap(), preferences);
		println!("Double-click reaction migration, roundtrip and bounds passed in memory");
	}
}
