//! Bounded Server Settings extras: AutoMod rules, Soundboard admin, Server Widget,
//! Server Templates, Vanity URL, Welcome Screen, and Admin Onboarding configuration.
use crate::{Id, Patch, User};

/// AutoMod bounds matching documented Discord limits.
pub const MAX_AUTOMOD_RULES: usize = 64;
pub const MAX_AUTOMOD_KEYWORDS: usize = 1000;
pub const MAX_AUTOMOD_REGEX: usize = 10;
pub const MAX_AUTOMOD_ALLOW_LIST: usize = 1000;
pub const MAX_AUTOMOD_ACTIONS: usize = 5;
pub const MAX_AUTOMOD_EXEMPT_ROLES: usize = 20;
pub const MAX_AUTOMOD_EXEMPT_CHANNELS: usize = 50;
pub const MAX_AUTOMOD_MENTION_LIMIT: u8 = 50;
pub const MAX_AUTOMOD_CUSTOM_MESSAGE_CHARS: usize = 150;
pub const MAX_AUTOMOD_BYTES: usize = 512 * 1024;

/// Soundboard bounds matching documented Discord limits (512 KiB max audio file).
pub const MAX_SOUNDBOARD_SOUNDS: usize = 64;
pub const MAX_SOUNDBOARD_AUDIO_BYTES: usize = 512 * 1024;
pub const MAX_SOUNDBOARD_DATA_URI: usize = 32 + 4 * MAX_SOUNDBOARD_AUDIO_BYTES.div_ceil(3);
pub const MAX_SOUNDBOARD_BYTES: usize = 512 * 1024;

/// Server Template bounds.
pub const MAX_GUILD_TEMPLATES: usize = 16;
pub const MAX_TEMPLATE_CODE_BYTES: usize = 32;
pub const MAX_TEMPLATE_NAME_CHARS: usize = 100;
pub const MAX_TEMPLATE_DESC_CHARS: usize = 120;

/// Vanity URL bounds.
pub const MAX_VANITY_CODE_BYTES: usize = 32;

/// Welcome Screen bounds.
pub const MAX_WELCOME_CHANNELS: usize = 5;
pub const MAX_WELCOME_DESC_CHARS: usize = 140;
pub const MAX_WELCOME_CHANNEL_DESC_CHARS: usize = 50;

/// Admin Onboarding bounds.
pub const MAX_ONBOARDING_DEFAULT_CHANNELS: usize = 100;
pub const MAX_ADMIN_ONBOARDING_PROMPTS: usize = 50;
pub const MAX_ADMIN_ONBOARDING_OPTIONS: usize = 50;
pub const MAX_ONBOARDING_OPTION_TARGETS: usize = 50;
pub const MAX_ADMIN_ONBOARDING_BYTES: usize = 512 * 1024;

/// Shared ceiling for any single `Outcome` event payload.
pub const MAX_SERVER_EXTRAS_BYTES: usize = 1024 * 1024;

fn valid_text(value: &str, max_chars: usize, multiline: bool) -> bool {
	value.len() <= max_chars * 4
		&& value.chars().count() <= max_chars
		&& value
			.chars()
			.all(|c| !c.is_control() || (multiline && matches!(c, '\n' | '\r' | '\t')))
}

/// Validates a path-safe Discord guild template code.
pub fn valid_template_code(code: &str) -> bool {
	!code.is_empty()
		&& code.len() <= MAX_TEMPLATE_CODE_BYTES
		&& code
			.bytes()
			.all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Validates a Discord guild vanity URL code slug.
pub fn valid_vanity_code(code: &str) -> bool {
	!code.is_empty()
		&& code.len() <= MAX_VANITY_CODE_BYTES
		&& code.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// Validates a soundboard sound name (2..=32 Unicode scalars, no control chars).
pub fn valid_soundboard_name(name: &str) -> bool {
	let trimmed = name.trim();
	let count = trimmed.chars().count();
	(2..=32).contains(&count) && valid_text(name, 32, false)
}

/// Validates the syntax & size ceiling of a soundboard audio data URI (`mp3`/`mpeg` or `ogg`).
pub fn valid_soundboard_data_uri(uri: &str) -> bool {
	uri.len() <= MAX_SOUNDBOARD_DATA_URI
		&& [
			"data:audio/mpeg;base64,",
			"data:audio/mp3;base64,",
			"data:audio/ogg;base64,",
		]
		.into_iter()
		.find_map(|prefix| uri.strip_prefix(prefix))
		.is_some_and(|data| {
			!data.is_empty()
				&& data
					.bytes()
					.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
		})
}

/// Trigger-specific AutoMod rule metadata (`trigger_metadata`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AutoModTriggerMetadata {
	pub keyword_filter: Vec<String>,
	pub regex_patterns: Vec<String>,
	/// Keyword presets: `1` = Profanity, `2` = Sexual Content, `3` = Slurs.
	pub presets: Vec<u8>,
	pub allow_list: Vec<String>,
	pub mention_total_limit: Option<u8>,
	pub mention_raid_protection_enabled: bool,
}

impl AutoModTriggerMetadata {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.keyword_filter.capacity() * size_of::<String>()
			+ self
				.keyword_filter
				.iter()
				.map(String::capacity)
				.sum::<usize>()
			+ self.regex_patterns.capacity() * size_of::<String>()
			+ self
				.regex_patterns
				.iter()
				.map(String::capacity)
				.sum::<usize>()
			+ self.presets.capacity()
			+ self.allow_list.capacity() * size_of::<String>()
			+ self.allow_list.iter().map(String::capacity).sum::<usize>()
	}

	pub fn valid(&self) -> bool {
		self.keyword_filter.len() <= MAX_AUTOMOD_KEYWORDS
			&& self
				.keyword_filter
				.iter()
				.all(|w| !w.is_empty() && valid_text(w, 60, false))
			&& self.regex_patterns.len() <= MAX_AUTOMOD_REGEX
			&& self
				.regex_patterns
				.iter()
				.all(|r| !r.is_empty() && valid_text(r, 260, false))
			&& self.presets.len() <= 3
			&& self.presets.iter().all(|p| matches!(p, 1..=3))
			&& self.allow_list.len() <= MAX_AUTOMOD_ALLOW_LIST
			&& self
				.allow_list
				.iter()
				.all(|w| !w.is_empty() && valid_text(w, 60, false))
			&& self
				.mention_total_limit
				.is_none_or(|n| (1..=MAX_AUTOMOD_MENTION_LIMIT).contains(&n))
	}
}

/// One AutoMod rule action (`1` = Block Message, `2` = Send Alert, `3` = Timeout, `4` = Block Member Interaction).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoModAction {
	pub kind: u8,
	pub channel_id: Option<Id>,
	pub duration_seconds: Option<u32>,
	pub custom_message: Option<String>,
}

impl AutoModAction {
	pub fn bytes(&self) -> usize {
		size_of::<Self>() + self.custom_message.as_ref().map_or(0, String::capacity)
	}

	pub fn valid(&self) -> bool {
		matches!(self.kind, 1..=4)
			&& self.channel_id.is_none_or(|id| id.0 != 0)
			&& self
				.duration_seconds
				.is_none_or(|s| (1..=crate::server_admin::MAX_TIMEOUT_SECONDS).contains(&s))
			&& self
				.custom_message
				.as_deref()
				.is_none_or(|m| valid_text(m, MAX_AUTOMOD_CUSTOM_MESSAGE_CHARS, true))
			&& match self.kind {
				2 => self.channel_id.is_some(),
				3 => self.duration_seconds.is_some(),
				_ => true,
			}
	}
}

/// One guild AutoMod rule (`GET/POST/PATCH /guilds/{guild}/auto-moderation/rules`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoModRule {
	pub id: Id,
	pub guild_id: Id,
	pub name: String,
	pub creator_id: Option<Id>,
	/// `1` = Message Send, `2` = Member Update.
	pub event_type: u8,
	/// `1` = Keyword, `3` = Spam, `4` = Keyword Preset, `5` = Mention Spam, `6` = Member Profile.
	pub trigger_type: u8,
	pub trigger_metadata: AutoModTriggerMetadata,
	pub actions: Vec<AutoModAction>,
	pub enabled: bool,
	pub exempt_roles: Vec<Id>,
	pub exempt_channels: Vec<Id>,
}

impl AutoModRule {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.name.capacity()
			+ (self.trigger_metadata.bytes() - size_of::<AutoModTriggerMetadata>())
			+ self.actions.capacity() * size_of::<AutoModAction>()
			+ self
				.actions
				.iter()
				.map(|a| a.bytes() - size_of::<AutoModAction>())
				.sum::<usize>()
			+ self.exempt_roles.capacity() * size_of::<Id>()
			+ self.exempt_channels.capacity() * size_of::<Id>()
	}

	pub fn valid(&self) -> bool {
		self.id.0 != 0
			&& self.guild_id.0 != 0
			&& self.creator_id.is_none_or(|id| id.0 != 0)
			&& !self.name.trim().is_empty()
			&& valid_text(&self.name, 100, false)
			&& matches!(self.event_type, 1 | 2)
			&& matches!(self.trigger_type, 1 | 3 | 4 | 5 | 6)
			&& self.trigger_metadata.valid()
			&& self.actions.len() <= MAX_AUTOMOD_ACTIONS
			&& self.actions.iter().all(AutoModAction::valid)
			&& self.exempt_roles.len() <= MAX_AUTOMOD_EXEMPT_ROLES
			&& self.exempt_roles.iter().all(|id| id.0 != 0)
			&& self.exempt_channels.len() <= MAX_AUTOMOD_EXEMPT_CHANNELS
			&& self.exempt_channels.iter().all(|id| id.0 != 0)
			&& self.bytes() <= MAX_AUTOMOD_BYTES
	}
}

/// Payload for creating or updating an AutoMod rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AutoModRuleEdit {
	pub name: String,
	pub event_type: u8,
	pub trigger_type: u8,
	pub trigger_metadata: AutoModTriggerMetadata,
	pub actions: Vec<AutoModAction>,
	pub enabled: bool,
	pub exempt_roles: Vec<Id>,
	pub exempt_channels: Vec<Id>,
}

impl Default for AutoModRuleEdit {
	fn default() -> Self {
		Self {
			name: String::new(),
			event_type: 1,
			trigger_type: 1,
			trigger_metadata: AutoModTriggerMetadata::default(),
			actions: vec![AutoModAction {
				kind: 1,
				channel_id: None,
				duration_seconds: None,
				custom_message: None,
			}],
			enabled: true,
			exempt_roles: Vec::new(),
			exempt_channels: Vec::new(),
		}
	}
}

impl AutoModRuleEdit {
	pub fn from_rule(rule: &AutoModRule) -> Self {
		Self {
			name: rule.name.clone(),
			event_type: rule.event_type,
			trigger_type: rule.trigger_type,
			trigger_metadata: rule.trigger_metadata.clone(),
			actions: rule.actions.clone(),
			enabled: rule.enabled,
			exempt_roles: rule.exempt_roles.clone(),
			exempt_channels: rule.exempt_channels.clone(),
		}
	}

	pub fn valid(&self) -> bool {
		!self.name.trim().is_empty()
			&& valid_text(&self.name, 100, false)
			&& matches!(self.event_type, 1 | 2)
			&& matches!(self.trigger_type, 1 | 3 | 4 | 5 | 6)
			&& self.trigger_metadata.valid()
			&& !self.actions.is_empty()
			&& self.actions.len() <= MAX_AUTOMOD_ACTIONS
			&& self.actions.iter().all(AutoModAction::valid)
			&& self.exempt_roles.len() <= MAX_AUTOMOD_EXEMPT_ROLES
			&& self.exempt_roles.iter().all(|id| id.0 != 0)
			&& self.exempt_channels.len() <= MAX_AUTOMOD_EXEMPT_CHANNELS
			&& self.exempt_channels.iter().all(|id| id.0 != 0)
	}
}

/// One guild soundboard sound (`GET/POST/PATCH/DELETE /guilds/{guild}/soundboard-sounds`).
#[derive(Clone, PartialEq)]
pub struct SoundboardSound {
	pub sound_id: Id,
	pub name: String,
	/// Playback volume in `0.0..=1.0`.
	pub volume: f64,
	pub emoji_id: Option<Id>,
	pub emoji_name: Option<String>,
	pub guild_id: Option<Id>,
	pub available: bool,
	pub user: Option<User>,
}

impl SoundboardSound {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.name.capacity()
			+ self.emoji_name.as_ref().map_or(0, String::capacity)
			+ self.user.as_ref().map_or(0, User::heap_bytes)
	}

	pub fn valid(&self) -> bool {
		self.sound_id.0 != 0
			&& valid_soundboard_name(&self.name)
			&& self.volume.is_finite()
			&& (0.0..=1.0).contains(&self.volume)
			&& self.emoji_id.is_none_or(|id| id.0 != 0)
			&& self
				.emoji_name
				.as_deref()
				.is_none_or(|e| !e.is_empty() && e.len() <= 64 && !e.chars().any(char::is_control))
			&& self.guild_id.is_none_or(|id| id.0 != 0)
			&& self
				.user
				.as_ref()
				.is_none_or(|u| u.id.0 != 0 && u.heap_bytes() <= 1024)
	}
}

/// Payload for `POST /guilds/{guild}/soundboard-sounds` (audio data URI <= 512 KiB).
#[derive(Clone, Debug, PartialEq)]
pub struct SoundboardCreate {
	pub name: String,
	pub sound: String,
	pub volume: Option<f64>,
	pub emoji_id: Option<Id>,
	pub emoji_name: Option<String>,
}

impl SoundboardCreate {
	pub fn valid(&self) -> bool {
		valid_soundboard_name(&self.name)
			&& self.name.capacity() <= 128
			&& self.sound.capacity() <= MAX_SOUNDBOARD_DATA_URI
			&& valid_soundboard_data_uri(&self.sound)
			&& self
				.volume
				.is_none_or(|v| v.is_finite() && (0.0..=1.0).contains(&v))
			&& self.emoji_id.is_none_or(|id| id.0 != 0)
			&& self
				.emoji_name
				.as_deref()
				.is_none_or(|e| !e.is_empty() && e.len() <= 64 && !e.chars().any(char::is_control))
	}
}

/// Partial update for `PATCH /guilds/{guild}/soundboard-sounds/{sound_id}`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SoundboardEdit {
	pub name: Option<String>,
	pub volume: Option<f64>,
	pub emoji_id: Patch<Id>,
	pub emoji_name: Patch<String>,
}

impl SoundboardEdit {
	pub fn is_empty(&self) -> bool {
		self.name.is_none()
			&& self.volume.is_none()
			&& self.emoji_id == Patch::Absent
			&& self.emoji_name == Patch::Absent
	}

	pub fn valid(&self) -> bool {
		!self.is_empty()
			&& self
				.name
				.as_ref()
				.is_none_or(|n| n.capacity() <= 128 && valid_soundboard_name(n))
			&& self
				.volume
				.is_none_or(|v| v.is_finite() && (0.0..=1.0).contains(&v))
			&& !matches!(self.emoji_id, Patch::Value(Id(0)))
			&& match &self.emoji_name {
				Patch::Value(e) => {
					!e.is_empty() && e.len() <= 64 && !e.chars().any(char::is_control)
				}
				_ => true,
			}
	}
}

/// Guild widget settings (`GET/PATCH /guilds/{guild}/widget`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GuildWidgetSettings {
	pub enabled: bool,
	pub channel_id: Option<Id>,
}

impl GuildWidgetSettings {
	pub fn valid(&self) -> bool {
		self.channel_id.is_none_or(|id| id.0 != 0)
	}
}

/// One guild template (`GET/POST/PUT/PATCH/DELETE /guilds/{guild}/templates`).
#[derive(Clone, PartialEq, Eq)]
pub struct GuildTemplate {
	pub code: String,
	pub name: String,
	pub description: Option<String>,
	pub usage_count: u64,
	pub creator: Option<User>,
	pub created_at: Option<String>,
	pub updated_at: Option<String>,
	pub source_guild_id: Id,
	pub is_dirty: Option<bool>,
}

impl GuildTemplate {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.code.capacity()
			+ self.name.capacity()
			+ self.description.as_ref().map_or(0, String::capacity)
			+ self.creator.as_ref().map_or(0, User::heap_bytes)
			+ self.created_at.as_ref().map_or(0, String::capacity)
			+ self.updated_at.as_ref().map_or(0, String::capacity)
	}

	pub fn valid(&self) -> bool {
		valid_template_code(&self.code)
			&& !self.name.trim().is_empty()
			&& valid_text(&self.name, MAX_TEMPLATE_NAME_CHARS, false)
			&& self
				.description
				.as_deref()
				.is_none_or(|d| valid_text(d, MAX_TEMPLATE_DESC_CHARS, true))
			&& self.source_guild_id.0 != 0
			&& self
				.creator
				.as_ref()
				.is_none_or(|u| u.id.0 != 0 && u.heap_bytes() <= 1024)
			&& self.created_at.as_deref().is_none_or(|t| t.len() <= 64)
			&& self.updated_at.as_deref().is_none_or(|t| t.len() <= 64)
	}
}

/// Payload for creating or editing a guild template.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuildTemplateEdit {
	pub name: String,
	pub description: Option<String>,
}

impl GuildTemplateEdit {
	pub fn valid(&self) -> bool {
		!self.name.trim().is_empty()
			&& self.name.capacity() <= 400
			&& valid_text(&self.name, MAX_TEMPLATE_NAME_CHARS, false)
			&& self
				.description
				.as_ref()
				.is_none_or(|d| d.capacity() <= 512 && valid_text(d, MAX_TEMPLATE_DESC_CHARS, true))
	}
}

/// Payload for creating a new guild from an existing template (`POST /guilds/templates/{code}`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CreateGuildFromTemplate {
	pub code: String,
	pub name: String,
	pub icon: Option<String>,
}

impl CreateGuildFromTemplate {
	pub fn valid(&self) -> bool {
		valid_template_code(&self.code)
			&& self.code.capacity() <= 64
			&& self.name.trim().chars().count() >= 2
			&& self.name.capacity() <= 400
			&& valid_text(&self.name, 100, false)
			&& self.icon.as_deref().is_none_or(crate::valid_avatar_uri)
	}
}

/// Guild vanity invite URL (`GET/PATCH /guilds/{guild}/vanity-url`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GuildVanityUrl {
	pub code: Option<String>,
	pub uses: u64,
}

impl GuildVanityUrl {
	pub fn bytes(&self) -> usize {
		size_of::<Self>() + self.code.as_ref().map_or(0, String::capacity)
	}

	pub fn valid(&self) -> bool {
		self.code.as_deref().is_none_or(valid_vanity_code)
	}
}

/// One recommended channel entry in a guild Welcome Screen (max 5).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WelcomeScreenChannel {
	pub channel_id: Id,
	pub description: String,
	pub emoji_id: Option<Id>,
	pub emoji_name: Option<String>,
}

impl WelcomeScreenChannel {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.description.capacity()
			+ self.emoji_name.as_ref().map_or(0, String::capacity)
	}

	pub fn valid(&self) -> bool {
		self.channel_id.0 != 0
			&& !self.description.trim().is_empty()
			&& valid_text(&self.description, MAX_WELCOME_CHANNEL_DESC_CHARS, false)
			&& self.emoji_id.is_none_or(|id| id.0 != 0)
			&& self
				.emoji_name
				.as_deref()
				.is_none_or(|e| !e.is_empty() && e.len() <= 64 && !e.chars().any(char::is_control))
	}
}

/// Guild Welcome Screen configuration (`GET/PATCH /guilds/{guild}/welcome-screen`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WelcomeScreen {
	pub enabled: bool,
	pub description: Option<String>,
	pub welcome_channels: Vec<WelcomeScreenChannel>,
}

impl WelcomeScreen {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.description.as_ref().map_or(0, String::capacity)
			+ self.welcome_channels.capacity() * size_of::<WelcomeScreenChannel>()
			+ self
				.welcome_channels
				.iter()
				.map(|c| c.bytes() - size_of::<WelcomeScreenChannel>())
				.sum::<usize>()
	}

	pub fn valid(&self) -> bool {
		self.description
			.as_deref()
			.is_none_or(|d| valid_text(d, MAX_WELCOME_DESC_CHARS, true))
			&& self.welcome_channels.len() <= MAX_WELCOME_CHANNELS
			&& self
				.welcome_channels
				.iter()
				.all(WelcomeScreenChannel::valid)
	}
}

/// One option inside an admin-editable Onboarding prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminOnboardingOption {
	pub id: Id,
	pub channel_ids: Vec<Id>,
	pub role_ids: Vec<Id>,
	pub emoji_id: Option<Id>,
	pub emoji_name: Option<String>,
	pub emoji_animated: bool,
	pub title: String,
	pub description: Option<String>,
}

impl AdminOnboardingOption {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.channel_ids.capacity() * size_of::<Id>()
			+ self.role_ids.capacity() * size_of::<Id>()
			+ self.emoji_name.as_ref().map_or(0, String::capacity)
			+ self.title.capacity()
			+ self.description.as_ref().map_or(0, String::capacity)
	}

	pub fn valid(&self) -> bool {
		!self.title.trim().is_empty()
			&& valid_text(&self.title, 50, false)
			&& self
				.description
				.as_deref()
				.is_none_or(|d| valid_text(d, 100, false))
			&& self.channel_ids.len() <= MAX_ONBOARDING_OPTION_TARGETS
			&& self.channel_ids.iter().all(|id| id.0 != 0)
			&& self.role_ids.len() <= MAX_ONBOARDING_OPTION_TARGETS
			&& self.role_ids.iter().all(|id| id.0 != 0)
			&& self.emoji_id.is_none_or(|id| id.0 != 0)
			&& self
				.emoji_name
				.as_deref()
				.is_none_or(|e| !e.is_empty() && e.len() <= 64 && !e.chars().any(char::is_control))
	}
}

/// One admin-editable Onboarding prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminOnboardingPrompt {
	pub id: Id,
	/// `0` = Multiple Choice, `1` = Dropdown.
	pub kind: u8,
	pub title: String,
	pub single_select: bool,
	pub required: bool,
	pub in_onboarding: bool,
	pub options: Vec<AdminOnboardingOption>,
}

impl AdminOnboardingPrompt {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.title.capacity()
			+ self.options.capacity() * size_of::<AdminOnboardingOption>()
			+ self
				.options
				.iter()
				.map(|o| o.bytes() - size_of::<AdminOnboardingOption>())
				.sum::<usize>()
	}

	pub fn valid(&self) -> bool {
		self.kind <= 1
			&& !self.title.trim().is_empty()
			&& valid_text(&self.title, 100, false)
			&& self.options.len() <= MAX_ADMIN_ONBOARDING_OPTIONS
			&& self.options.iter().all(AdminOnboardingOption::valid)
	}
}

/// Admin Onboarding configuration (`GET/PUT /guilds/{guild}/onboarding`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdminOnboarding {
	pub guild_id: Id,
	pub prompts: Vec<AdminOnboardingPrompt>,
	pub default_channel_ids: Vec<Id>,
	pub enabled: bool,
	/// `0` = Default (only default channels count), `1` = Advanced (prompts + default channels count).
	pub mode: u8,
}

impl AdminOnboarding {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.default_channel_ids.capacity() * size_of::<Id>()
			+ self.prompts.capacity() * size_of::<AdminOnboardingPrompt>()
			+ self
				.prompts
				.iter()
				.map(|p| p.bytes() - size_of::<AdminOnboardingPrompt>())
				.sum::<usize>()
	}

	pub fn valid(&self) -> bool {
		self.guild_id.0 != 0
			&& self.mode <= 1
			&& self.default_channel_ids.len() <= MAX_ONBOARDING_DEFAULT_CHANNELS
			&& self.default_channel_ids.iter().all(|id| id.0 != 0)
			&& self.prompts.len() <= MAX_ADMIN_ONBOARDING_PROMPTS
			&& self.prompts.iter().all(AdminOnboardingPrompt::valid)
			&& self.bytes() <= MAX_ADMIN_ONBOARDING_BYTES
	}
}

/// Server Settings extras REST action dispatched through `Command::ServerExtras`.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
	LoadAutoMod,
	CreateAutoMod(Box<AutoModRuleEdit>),
	UpdateAutoMod {
		rule_id: Id,
		edit: Box<AutoModRuleEdit>,
	},
	DeleteAutoMod {
		rule_id: Id,
	},
	LoadSoundboard,
	CreateSoundboard(Box<SoundboardCreate>),
	UpdateSoundboard {
		sound_id: Id,
		edit: Box<SoundboardEdit>,
	},
	DeleteSoundboard {
		sound_id: Id,
	},
	LoadWidget,
	UpdateWidget(GuildWidgetSettings),
	LoadTemplates,
	CreateTemplate(GuildTemplateEdit),
	UpdateTemplate {
		code: String,
		edit: GuildTemplateEdit,
	},
	SyncTemplate {
		code: String,
	},
	DeleteTemplate {
		code: String,
	},
	PreviewTemplate {
		code: String,
	},
	CreateGuildFromTemplate(CreateGuildFromTemplate),
	LoadVanityUrl,
	UpdateVanityUrl {
		code: Option<String>,
	},
	LoadWelcomeScreen,
	UpdateWelcomeScreen(WelcomeScreen),
	LoadAdminOnboarding,
	UpdateAdminOnboarding(Box<AdminOnboarding>),
}

impl Action {
	pub fn is_write(&self) -> bool {
		!matches!(
			self,
			Self::LoadAutoMod
				| Self::LoadSoundboard
				| Self::LoadWidget
				| Self::LoadTemplates
				| Self::PreviewTemplate { .. }
				| Self::LoadVanityUrl
				| Self::LoadWelcomeScreen
				| Self::LoadAdminOnboarding
		)
	}

	pub fn requires_guild(&self) -> bool {
		!matches!(
			self,
			Self::PreviewTemplate { .. } | Self::CreateGuildFromTemplate(_)
		)
	}

	pub fn valid(&self) -> bool {
		match self {
			Self::LoadAutoMod
			| Self::LoadSoundboard
			| Self::LoadWidget
			| Self::LoadTemplates
			| Self::LoadVanityUrl
			| Self::LoadWelcomeScreen
			| Self::LoadAdminOnboarding => true,
			Self::CreateAutoMod(edit) => edit.valid(),
			Self::UpdateAutoMod { rule_id, edit } => rule_id.0 != 0 && edit.valid(),
			Self::DeleteAutoMod { rule_id } => rule_id.0 != 0,
			Self::CreateSoundboard(create) => create.valid(),
			Self::UpdateSoundboard { sound_id, edit } => sound_id.0 != 0 && edit.valid(),
			Self::DeleteSoundboard { sound_id } => sound_id.0 != 0,
			Self::UpdateWidget(settings) => settings.valid(),
			Self::CreateTemplate(edit) => edit.valid(),
			Self::UpdateTemplate { code, edit } => valid_template_code(code) && edit.valid(),
			Self::SyncTemplate { code }
			| Self::DeleteTemplate { code }
			| Self::PreviewTemplate { code } => valid_template_code(code),
			Self::CreateGuildFromTemplate(req) => req.valid(),
			Self::UpdateVanityUrl { code } => code.as_deref().is_none_or(valid_vanity_code),
			Self::UpdateWelcomeScreen(screen) => screen.valid(),
			Self::UpdateAdminOnboarding(onboarding) => onboarding.valid(),
		}
	}
}

/// Server Settings extras REST outcome delivered in `Event::ServerExtras`.
#[derive(Clone, PartialEq)]
pub enum Outcome {
	AutoModRules(Vec<AutoModRule>),
	AutoModRuleSaved(Box<AutoModRule>),
	AutoModRuleDeleted { rule_id: Id },
	SoundboardSounds(Vec<SoundboardSound>),
	SoundboardSoundSaved(Box<SoundboardSound>),
	SoundboardSoundDeleted { sound_id: Id },
	Widget(GuildWidgetSettings),
	Templates(Vec<GuildTemplate>),
	TemplateSaved(Box<GuildTemplate>),
	TemplateDeleted { code: String },
	TemplatePreview(Box<GuildTemplate>),
	GuildCreatedFromTemplate(Id),
	VanityUrl(GuildVanityUrl),
	WelcomeScreen(WelcomeScreen),
	AdminOnboarding(Box<AdminOnboarding>),
}

impl Outcome {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ match self {
				Self::AutoModRules(rules) => {
					rules.capacity() * size_of::<AutoModRule>()
						+ rules
							.iter()
							.map(|r| r.bytes() - size_of::<AutoModRule>())
							.sum::<usize>()
				}
				Self::AutoModRuleSaved(rule) => rule.bytes(),
				Self::AutoModRuleDeleted { .. } => 0,
				Self::SoundboardSounds(sounds) => {
					sounds.capacity() * size_of::<SoundboardSound>()
						+ sounds
							.iter()
							.map(|s| s.bytes() - size_of::<SoundboardSound>())
							.sum::<usize>()
				}
				Self::SoundboardSoundSaved(sound) => sound.bytes(),
				Self::SoundboardSoundDeleted { .. } => 0,
				Self::Widget(_) => 0,
				Self::Templates(items) => {
					items.capacity() * size_of::<GuildTemplate>()
						+ items
							.iter()
							.map(|t| t.bytes() - size_of::<GuildTemplate>())
							.sum::<usize>()
				}
				Self::TemplateSaved(template) | Self::TemplatePreview(template) => template.bytes(),
				Self::TemplateDeleted { code } => code.capacity(),
				Self::GuildCreatedFromTemplate(_) => 0,
				Self::VanityUrl(vanity) => vanity.bytes() - size_of::<GuildVanityUrl>(),
				Self::WelcomeScreen(screen) => screen.bytes() - size_of::<WelcomeScreen>(),
				Self::AdminOnboarding(onboarding) => onboarding.bytes(),
			}
	}

	pub fn valid(&self) -> bool {
		self.bytes() <= MAX_SERVER_EXTRAS_BYTES
			&& match self {
				Self::AutoModRules(rules) => {
					rules.len() <= MAX_AUTOMOD_RULES && rules.iter().all(AutoModRule::valid)
				}
				Self::AutoModRuleSaved(rule) => rule.valid(),
				Self::AutoModRuleDeleted { rule_id } => rule_id.0 != 0,
				Self::SoundboardSounds(sounds) => {
					sounds.len() <= MAX_SOUNDBOARD_SOUNDS
						&& sounds.iter().all(SoundboardSound::valid)
				}
				Self::SoundboardSoundSaved(sound) => sound.valid(),
				Self::SoundboardSoundDeleted { sound_id } => sound_id.0 != 0,
				Self::Widget(widget) => widget.valid(),
				Self::Templates(items) => {
					items.len() <= MAX_GUILD_TEMPLATES && items.iter().all(GuildTemplate::valid)
				}
				Self::TemplateSaved(template) | Self::TemplatePreview(template) => template.valid(),
				Self::TemplateDeleted { code } => valid_template_code(code),
				Self::GuildCreatedFromTemplate(id) => id.0 != 0,
				Self::VanityUrl(vanity) => vanity.valid(),
				Self::WelcomeScreen(screen) => screen.valid(),
				Self::AdminOnboarding(onboarding) => onboarding.valid(),
			}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn automod_soundboard_template_and_vanity_validators_enforce_bounds() {
		assert!(valid_template_code("abcXYZ_12-3"));
		assert!(!valid_template_code(""));
		assert!(!valid_template_code("../escape"));
		assert!(!valid_template_code(
			&"a".repeat(MAX_TEMPLATE_CODE_BYTES + 1)
		));

		assert!(valid_vanity_code("mashcord-dev"));
		assert!(!valid_vanity_code("bad_slug"));
		assert!(!valid_vanity_code(""));

		assert!(valid_soundboard_name("Airhorn"));
		assert!(!valid_soundboard_name("a"));
		assert!(!valid_soundboard_name("bad\nname"));
		assert!(valid_soundboard_data_uri("data:audio/mpeg;base64,SUQz"));
		assert!(valid_soundboard_data_uri("data:audio/ogg;base64,T2dnUw=="));
		assert!(!valid_soundboard_data_uri("data:image/png;base64,AAAA"));
		assert!(!valid_soundboard_data_uri("data:audio/mpeg;base64,"));

		let mut rule_edit = AutoModRuleEdit {
			name: "Block Bad Words".into(),
			..Default::default()
		};
		assert!(rule_edit.valid());
		rule_edit.actions = vec![AutoModAction {
			kind: 2,
			channel_id: None,
			duration_seconds: None,
			custom_message: None,
		}];
		assert!(!rule_edit.valid());
		rule_edit.actions[0].channel_id = Some(Id(10));
		assert!(rule_edit.valid());
		rule_edit.actions = vec![AutoModAction {
			kind: 3,
			channel_id: None,
			duration_seconds: Some(crate::server_admin::MAX_TIMEOUT_SECONDS + 1),
			custom_message: None,
		}];
		assert!(!rule_edit.valid());
	}
}
