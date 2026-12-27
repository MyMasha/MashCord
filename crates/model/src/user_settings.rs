//! Account user-settings REST models (connections, authorized apps, sessions, clan)
//! and compact device-local preference groups shared between `local-store`, `ui`, and desktop.
use crate::{GuildMemberProfileEdit, Id, User, UserProfile, valid_avatar_hash};
use serde::{Deserialize, Serialize};

pub const MAX_USER_CONNECTIONS: usize = 64;
pub const MAX_AUTHORIZED_APPS: usize = 200;
pub const MAX_AUTH_SESSIONS: usize = 64;
pub const MAX_APP_SCOPES: usize = 32;
pub const MAX_CONNECTION_ID_BYTES: usize = 128;
pub const MAX_CONNECTION_KIND_BYTES: usize = 32;
pub const MAX_SESSION_HASH_BYTES: usize = 128;
pub const MAX_LOCALE_TAG_BYTES: usize = 35;

const fn is_true(v: &bool) -> bool {
	*v
}
const fn is_false(v: &bool) -> bool {
	!*v
}
const fn is_zero_u8(v: &u8) -> bool {
	*v == 0
}
const fn is_default_ptt_release_delay(v: &u16) -> bool {
	*v == 20
}
const fn is_default_voice_bitrate(v: &u16) -> bool {
	*v == 96
}
const fn is_default_stream_fps(v: &u8) -> bool {
	*v == 30
}
const fn is_default_percent_100(v: &u8) -> bool {
	*v == 100
}
const fn is_default_push_timeout(v: &u8) -> bool {
	*v == 10
}

/// Audio backend subsystem choice for Voice & Video settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioSubsystem {
	#[default]
	Standard,
	Legacy,
	Experimental,
}

impl AudioSubsystem {
	pub const ALL: [Self; 3] = [Self::Standard, Self::Legacy, Self::Experimental];

	pub const fn is_default(&self) -> bool {
		matches!(self, Self::Standard)
	}
}

/// Sticker playback mode in Accessibility settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StickerAnimationMode {
	#[default]
	Always,
	OnInteraction,
	Never,
}

impl StickerAnimationMode {
	pub const ALL: [Self; 3] = [Self::Always, Self::OnInteraction, Self::Never];

	pub const fn is_default(&self) -> bool {
		matches!(self, Self::Always)
	}
}

/// Spoiler reveal mode in Chat settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpoilerMode {
	#[default]
	OnClick,
	Moderate,
	Always,
}

impl SpoilerMode {
	pub const ALL: [Self; 3] = [Self::OnClick, Self::Moderate, Self::Always];

	pub const fn is_default(&self) -> bool {
		matches!(self, Self::OnClick)
	}
}

/// Text-to-Speech notification reading scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TtsNotificationsMode {
	#[default]
	Never,
	CurrentChannel,
	AllChannels,
}

impl TtsNotificationsMode {
	pub const ALL: [Self; 3] = [Self::Never, Self::CurrentChannel, Self::AllChannels];

	pub const fn is_default(&self) -> bool {
		matches!(self, Self::Never)
	}
}

/// Reaction notification delivery scope.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReactionNotificationsMode {
	#[default]
	All,
	DmsOnly,
	Never,
}

impl ReactionNotificationsMode {
	pub const ALL: [Self; 3] = [Self::All, Self::DmsOnly, Self::Never];

	pub const fn is_default(&self) -> bool {
		matches!(self, Self::All)
	}
}

/// Device-local extra Voice & Video settings (compact JSON: default values are omitted).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceExtrasPreferences {
	#[serde(skip_serializing_if = "is_true")]
	pub camera_mirror: bool,
	#[serde(skip_serializing_if = "is_default_ptt_release_delay")]
	pub ptt_release_delay_ms: u16,
	#[serde(skip_serializing_if = "is_true")]
	pub voice_auto_sensitivity: bool,
	#[serde(skip_serializing_if = "is_zero_u8")]
	pub voice_attenuation_percent: u8,
	#[serde(skip_serializing_if = "is_false")]
	pub voice_attenuation_self: bool,
	#[serde(skip_serializing_if = "is_false")]
	pub voice_attenuation_others: bool,
	#[serde(skip_serializing_if = "is_default_percent_100")]
	pub soundboard_volume: u8,
	#[serde(skip_serializing_if = "AudioSubsystem::is_default")]
	pub audio_subsystem: AudioSubsystem,
	#[serde(skip_serializing_if = "is_false")]
	pub voice_qos: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub video_hw_accel: bool,
	#[serde(skip_serializing_if = "is_default_voice_bitrate")]
	pub voice_bitrate_kbps: u16,
	/// Last screen-share height: `None` before the first share, zero for the source's own size.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub stream_height: Option<u16>,
	#[serde(skip_serializing_if = "is_default_stream_fps")]
	pub stream_fps: u8,
	#[serde(skip_serializing_if = "is_true")]
	pub stream_cursor: bool,
	/// `None` keeps the platform's own default.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub stream_audio: Option<bool>,
}

impl Default for VoiceExtrasPreferences {
	fn default() -> Self {
		Self {
			camera_mirror: true,
			ptt_release_delay_ms: 20,
			voice_auto_sensitivity: true,
			voice_attenuation_percent: 0,
			voice_attenuation_self: false,
			voice_attenuation_others: false,
			soundboard_volume: 100,
			audio_subsystem: AudioSubsystem::Standard,
			voice_qos: false,
			video_hw_accel: true,
			voice_bitrate_kbps: 96,
			stream_height: None,
			stream_fps: 30,
			stream_cursor: true,
			stream_audio: None,
		}
	}
}

impl VoiceExtrasPreferences {
	pub fn is_default(&self) -> bool {
		*self == Self::default()
	}

	pub fn is_valid(&self) -> bool {
		self.ptt_release_delay_ms <= 2000
			&& self.voice_attenuation_percent <= 100
			&& self.soundboard_volume <= 200
			&& (32..=128).contains(&self.voice_bitrate_kbps)
			&& self
				.stream_height
				.is_none_or(|height| [0, 480, 720, 1080, 1440, 2160].contains(&height))
			&& [15, 30, 60, 90, 120].contains(&self.stream_fps)
	}
}

/// Device-local Accessibility settings (compact JSON: default values are omitted).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AccessibilityPreferences {
	#[serde(skip_serializing_if = "is_false")]
	pub high_contrast: bool,
	#[serde(skip_serializing_if = "is_false")]
	pub always_underline_links: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub sync_reduced_motion: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub animate_emoji: bool,
	#[serde(skip_serializing_if = "StickerAnimationMode::is_default")]
	pub sticker_animation_mode: StickerAnimationMode,
	#[serde(skip_serializing_if = "is_true")]
	pub tts_enabled: bool,
	#[serde(skip_serializing_if = "is_default_percent_100")]
	pub tts_rate_percent: u8,
	#[serde(skip_serializing_if = "is_false")]
	pub show_send_button: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub preview_markdown: bool,
}

impl Default for AccessibilityPreferences {
	fn default() -> Self {
		Self {
			high_contrast: false,
			always_underline_links: false,
			sync_reduced_motion: true,
			animate_emoji: true,
			sticker_animation_mode: StickerAnimationMode::Always,
			tts_enabled: true,
			tts_rate_percent: 100,
			show_send_button: false,
			preview_markdown: true,
		}
	}
}

impl AccessibilityPreferences {
	pub fn is_default(&self) -> bool {
		*self == Self::default()
	}

	pub fn is_valid(&self) -> bool {
		(50..=200).contains(&self.tts_rate_percent)
	}
}

/// Device-local Chat & Media display settings (compact JSON: default values are omitted).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ChatExtrasPreferences {
	#[serde(skip_serializing_if = "is_true")]
	pub show_inline_attachments: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub show_inline_embeds: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub render_embeds: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub show_reactions: bool,
	#[serde(skip_serializing_if = "SpoilerMode::is_default")]
	pub spoiler_mode: SpoilerMode,
	#[serde(skip_serializing_if = "is_true")]
	pub expression_suggestions: bool,
}

impl Default for ChatExtrasPreferences {
	fn default() -> Self {
		Self {
			show_inline_attachments: true,
			show_inline_embeds: true,
			render_embeds: true,
			show_reactions: true,
			spoiler_mode: SpoilerMode::OnClick,
			expression_suggestions: true,
		}
	}
}

impl ChatExtrasPreferences {
	pub fn is_default(&self) -> bool {
		*self == Self::default()
	}

	pub fn is_valid(&self) -> bool {
		true
	}
}

/// Device-local extra Notification settings (compact JSON: default values are omitted).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NotificationExtrasPreferences {
	#[serde(skip_serializing_if = "is_true")]
	pub taskbar_flash: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub in_app_toasts: bool,
	#[serde(skip_serializing_if = "TtsNotificationsMode::is_default")]
	pub tts_notifications: TtsNotificationsMode,
	#[serde(skip_serializing_if = "ReactionNotificationsMode::is_default")]
	pub reaction_notifications: ReactionNotificationsMode,
	#[serde(skip_serializing_if = "is_default_push_timeout")]
	pub push_inactive_timeout_mins: u8,
}

impl Default for NotificationExtrasPreferences {
	fn default() -> Self {
		Self {
			taskbar_flash: true,
			in_app_toasts: true,
			tts_notifications: TtsNotificationsMode::Never,
			reaction_notifications: ReactionNotificationsMode::All,
			push_inactive_timeout_mins: 10,
		}
	}
}

impl NotificationExtrasPreferences {
	pub fn is_default(&self) -> bool {
		*self == Self::default()
	}

	pub fn is_valid(&self) -> bool {
		(1..=10).contains(&self.push_inactive_timeout_mins)
	}
}

/// Device-local granular Streamer Mode settings (compact JSON: default values are omitted).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StreamerModePreferences {
	#[serde(skip_serializing_if = "is_true")]
	pub streamer_auto_detect: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub streamer_hide_personal: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub streamer_hide_invites: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub streamer_disable_sounds: bool,
	#[serde(skip_serializing_if = "is_true")]
	pub streamer_disable_notifications: bool,
	#[serde(skip_serializing_if = "is_false")]
	pub streamer_hide_links: bool,
}

impl Default for StreamerModePreferences {
	fn default() -> Self {
		Self {
			streamer_auto_detect: true,
			streamer_hide_personal: true,
			streamer_hide_invites: true,
			streamer_disable_sounds: true,
			streamer_disable_notifications: true,
			streamer_hide_links: false,
		}
	}
}

impl StreamerModePreferences {
	pub fn is_default(&self) -> bool {
		*self == Self::default()
	}

	pub fn is_valid(&self) -> bool {
		true
	}
}

/// Validates a path-safe Discord connection `type` slug (e.g., `spotify`, `github`, `steam`).
pub fn valid_connection_kind(kind: &str) -> bool {
	!kind.is_empty()
		&& kind.len() <= MAX_CONNECTION_KIND_BYTES
		&& kind
			.bytes()
			.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'))
}

/// Validates a path-safe Discord connection `id` segment (rejects path traversal and query syntax).
pub fn valid_connection_id(id: &str) -> bool {
	!id.is_empty()
		&& id.len() <= MAX_CONNECTION_ID_BYTES
		&& id != "."
		&& id != ".."
		&& !id.contains("..")
		&& id
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':' | b'@'))
}

/// Validates a session `id_hash` returned by `GET /auth/sessions`.
pub fn valid_session_hash(hash: &str) -> bool {
	!hash.is_empty()
		&& hash.len() <= MAX_SESSION_HASH_BYTES
		&& hash.bytes().all(|b| b.is_ascii_graphic())
}

/// Validates a bounded BCP 47 locale tag sent to Discord's `localization.locale`.
pub fn valid_locale_tag(locale: &str) -> bool {
	!locale.is_empty()
		&& locale.len() <= MAX_LOCALE_TAG_BYTES
		&& locale
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// One linked third-party account from `GET /users/@me/connections`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserConnection {
	pub id: String,
	pub kind: String,
	pub name: String,
	pub verified: bool,
	/// `0` = hidden on profile, `1` = visible to everyone.
	pub visibility: u8,
	pub show_activity: bool,
	pub friend_sync: bool,
	/// `0` = metadata hidden, `1` = metadata visible.
	pub metadata_visibility: u8,
}

impl UserConnection {
	pub fn valid(&self) -> bool {
		valid_connection_id(&self.id)
			&& valid_connection_kind(&self.kind)
			&& self.name.len() <= 512
			&& self.visibility <= 1
			&& self.metadata_visibility <= 1
	}

	pub fn bytes(&self) -> usize {
		size_of::<Self>() + self.id.capacity() + self.kind.capacity() + self.name.capacity()
	}
}

/// Partial update for `PATCH /users/@me/connections/{kind}/{id}`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConnectionEdit {
	pub visibility: Option<u8>,
	pub show_activity: Option<bool>,
	pub friend_sync: Option<bool>,
	pub metadata_visibility: Option<u8>,
}

impl ConnectionEdit {
	pub fn is_empty(&self) -> bool {
		self.visibility.is_none()
			&& self.show_activity.is_none()
			&& self.friend_sync.is_none()
			&& self.metadata_visibility.is_none()
	}

	pub fn valid(&self) -> bool {
		!self.is_empty()
			&& self.visibility.is_none_or(|v| v <= 1)
			&& self.metadata_visibility.is_none_or(|v| v <= 1)
	}
}

/// One OAuth2 authorized application token from `GET /oauth2/tokens`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorizedApp {
	pub id: Id,
	pub application_id: Id,
	pub name: String,
	pub icon: Option<String>,
	pub description: String,
	pub scopes: Vec<String>,
}

impl AuthorizedApp {
	pub fn icon_key(&self) -> Option<String> {
		self.icon
			.as_deref()
			.filter(|hash| valid_avatar_hash(hash))
			.map(|hash| format!("application-icon-{}-{hash}", self.application_id))
	}

	pub fn valid(&self) -> bool {
		self.id.0 != 0
			&& self.application_id.0 != 0
			&& self.name.len() <= 512
			&& self.icon.as_deref().is_none_or(valid_avatar_hash)
			&& self.description.len() <= 2048
			&& self.scopes.len() <= MAX_APP_SCOPES
			&& self.scopes.iter().all(|scope| {
				!scope.is_empty()
					&& scope.len() <= 64
					&& scope.bytes().all(|b| b.is_ascii_graphic())
			})
	}

	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.name.capacity()
			+ self.icon.as_ref().map_or(0, String::capacity)
			+ self.description.capacity()
			+ self.scopes.capacity() * size_of::<String>()
			+ self.scopes.iter().map(String::capacity).sum::<usize>()
	}
}

/// One active logged-in device/session from `GET /auth/sessions`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthSession {
	pub id_hash: String,
	pub os: String,
	pub platform: String,
	pub location: String,
	pub approx_last_used_time: String,
	pub current: bool,
}

impl AuthSession {
	pub fn valid(&self) -> bool {
		valid_session_hash(&self.id_hash)
			&& self.os.len() <= 128
			&& self.platform.len() <= 128
			&& self.location.len() <= 256
			&& self.approx_last_used_time.len() <= 64
	}

	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.id_hash.capacity()
			+ self.os.capacity()
			+ self.platform.capacity()
			+ self.location.capacity()
			+ self.approx_last_used_time.capacity()
	}
}

/// Server Tag / Primary Guild update for `PUT /users/@me/clan`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClanEdit {
	pub identity_guild_id: Option<Id>,
	pub identity_enabled: bool,
}

impl ClanEdit {
	pub fn valid(&self) -> bool {
		self.identity_guild_id.is_none_or(|id| id.0 != 0)
	}
}

/// Account User Settings REST action dispatched through `Command::UserSettings`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
	LoadConnections,
	UpdateConnection {
		kind: String,
		id: String,
		edit: ConnectionEdit,
	},
	DeleteConnection {
		kind: String,
		id: String,
	},
	LoadAuthorizedApps,
	DeauthorizeApp {
		id: Id,
	},
	LoadSessions,
	LogoutSessions {
		session_id_hashes: Vec<String>,
	},
	UpdateClan(ClanEdit),
	LoadGuildProfile {
		guild: Id,
	},
	UpdateGuildProfile {
		guild: Id,
		changes: Box<GuildMemberProfileEdit>,
	},
	SetLocale {
		locale: String,
	},
}

impl Action {
	pub fn is_write(&self) -> bool {
		!matches!(
			self,
			Self::LoadConnections
				| Self::LoadAuthorizedApps
				| Self::LoadSessions
				| Self::LoadGuildProfile { .. }
		)
	}

	pub fn valid(&self) -> bool {
		match self {
			Self::LoadConnections | Self::LoadAuthorizedApps | Self::LoadSessions => true,
			Self::UpdateConnection { kind, id, edit } => {
				valid_connection_kind(kind) && valid_connection_id(id) && edit.valid()
			}
			Self::DeleteConnection { kind, id } => {
				valid_connection_kind(kind) && valid_connection_id(id)
			}
			Self::DeauthorizeApp { id } => id.0 != 0,
			Self::LogoutSessions { session_id_hashes } => {
				!session_id_hashes.is_empty()
					&& session_id_hashes.len() <= MAX_AUTH_SESSIONS
					&& session_id_hashes.iter().all(|h| valid_session_hash(h))
			}
			Self::UpdateClan(edit) => edit.valid(),
			Self::LoadGuildProfile { guild } => guild.0 != 0,
			Self::UpdateGuildProfile { guild, changes } => {
				guild.0 != 0
					&& changes.as_ref() != &GuildMemberProfileEdit::default()
					&& changes.valid()
			}
			Self::SetLocale { locale } => valid_locale_tag(locale),
		}
	}
}

/// Account User Settings REST outcome delivered in `Event::UserSettings`.
#[derive(Clone)]
pub enum Outcome {
	Connections(Vec<UserConnection>),
	ConnectionUpdated(UserConnection),
	ConnectionDeleted { kind: String, id: String },
	AuthorizedApps(Vec<AuthorizedApp>),
	AppDeauthorized { id: Id },
	Sessions(Vec<AuthSession>),
	SessionsLoggedOut { session_id_hashes: Vec<String> },
	ClanUpdated(Box<User>),
	GuildProfile(Box<UserProfile>),
	LocaleUpdated(String),
}

impl Outcome {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ match self {
				Self::Connections(items) => {
					items.capacity() * size_of::<UserConnection>()
						+ items
							.iter()
							.map(|c| c.bytes() - size_of::<UserConnection>())
							.sum::<usize>()
				}
				Self::ConnectionUpdated(item) => item.bytes() - size_of::<UserConnection>(),
				Self::ConnectionDeleted { kind, id } => kind.capacity() + id.capacity(),
				Self::AuthorizedApps(items) => {
					items.capacity() * size_of::<AuthorizedApp>()
						+ items
							.iter()
							.map(|a| a.bytes() - size_of::<AuthorizedApp>())
							.sum::<usize>()
				}
				Self::AppDeauthorized { .. } => 0,
				Self::Sessions(items) => {
					items.capacity() * size_of::<AuthSession>()
						+ items
							.iter()
							.map(|s| s.bytes() - size_of::<AuthSession>())
							.sum::<usize>()
				}
				Self::SessionsLoggedOut { session_id_hashes } => {
					session_id_hashes.capacity() * size_of::<String>()
						+ session_id_hashes
							.iter()
							.map(String::capacity)
							.sum::<usize>()
				}
				Self::ClanUpdated(user) => size_of::<User>() + user.heap_bytes(),
				Self::GuildProfile(profile) => profile.bytes(),
				Self::LocaleUpdated(locale) => locale.capacity(),
			}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn preference_groups_defaults_and_validation_bounds() {
		let voice = VoiceExtrasPreferences::default();
		assert!(voice.is_default() && voice.is_valid());
		assert!(voice.camera_mirror && voice.voice_auto_sensitivity && voice.video_hw_accel);
		assert_eq!(voice.ptt_release_delay_ms, 20);
		assert_eq!(voice.soundboard_volume, 100);
		assert!(
			!VoiceExtrasPreferences {
				ptt_release_delay_ms: 2001,
				..voice
			}
			.is_valid()
		);
		assert!(
			!VoiceExtrasPreferences {
				voice_attenuation_percent: 101,
				..voice
			}
			.is_valid()
		);
		assert!(
			!VoiceExtrasPreferences {
				soundboard_volume: 201,
				..voice
			}
			.is_valid()
		);
		assert!(
			!VoiceExtrasPreferences {
				stream_height: Some(1081),
				..voice
			}
			.is_valid()
		);
		assert!(
			!VoiceExtrasPreferences {
				voice_bitrate_kbps: 0,
				..voice
			}
			.is_valid()
		);

		let a11y = AccessibilityPreferences::default();
		assert!(a11y.is_default() && a11y.is_valid());
		assert!(
			a11y.sync_reduced_motion
				&& a11y.animate_emoji
				&& a11y.tts_enabled
				&& a11y.preview_markdown
		);
		assert_eq!(a11y.tts_rate_percent, 100);
		assert!(
			!AccessibilityPreferences {
				tts_rate_percent: 49,
				..a11y
			}
			.is_valid()
		);
		assert!(
			!AccessibilityPreferences {
				tts_rate_percent: 201,
				..a11y
			}
			.is_valid()
		);

		let chat = ChatExtrasPreferences::default();
		assert!(chat.is_default());
		assert!(
			chat.show_inline_attachments
				&& chat.show_inline_embeds
				&& chat.render_embeds
				&& chat.show_reactions
				&& chat.expression_suggestions
		);

		let notif = NotificationExtrasPreferences::default();
		assert!(notif.is_default() && notif.is_valid());
		assert!(notif.taskbar_flash && notif.in_app_toasts);
		assert_eq!(notif.push_inactive_timeout_mins, 10);
		assert!(
			!NotificationExtrasPreferences {
				push_inactive_timeout_mins: 0,
				..notif
			}
			.is_valid()
		);
		assert!(
			!NotificationExtrasPreferences {
				push_inactive_timeout_mins: 11,
				..notif
			}
			.is_valid()
		);

		let streamer = StreamerModePreferences::default();
		assert!(streamer.is_default());
		assert!(
			streamer.streamer_auto_detect
				&& streamer.streamer_hide_personal
				&& streamer.streamer_hide_invites
				&& streamer.streamer_disable_sounds
				&& streamer.streamer_disable_notifications
				&& !streamer.streamer_hide_links
		);
	}

	#[test]
	fn connection_session_and_locale_validators_reject_traversal_and_bounds() {
		assert!(valid_connection_kind("spotify"));
		assert!(valid_connection_kind("riot_games"));
		assert!(!valid_connection_kind("Spotify"));
		assert!(!valid_connection_kind("../spotify"));
		assert!(!valid_connection_kind(""));

		assert!(valid_connection_id("user_123-abc.test"));
		assert!(!valid_connection_id(".."));
		assert!(!valid_connection_id("a/../b"));
		assert!(!valid_connection_id("a/b"));
		assert!(!valid_connection_id("a?x=1"));
		assert!(!valid_connection_id("a#frag"));
		assert!(!valid_connection_id("a%2fb"));

		assert!(valid_session_hash("YWJjZGVmMTIzNDU2=="));
		assert!(!valid_session_hash(""));
		assert!(!valid_session_hash("has space"));

		assert!(valid_locale_tag("en-US"));
		assert!(valid_locale_tag("ko"));
		assert!(!valid_locale_tag(""));
		assert!(!valid_locale_tag("en_US"));
		assert!(!valid_locale_tag(&"a".repeat(MAX_LOCALE_TAG_BYTES + 1)));
	}
}
