//! Bounded wire decoders and encoders for Server Settings extras:
//! AutoMod rules, Soundboard admin, Server Widget, Server Templates,
//! Vanity URL, Welcome Screen, and Admin Onboarding configuration.
use crate::{DecodeError, UserDto, lossy::null_default, permissions::List};
use base64::{Engine as _, engine::general_purpose::STANDARD};
use model::{
	Id, Patch,
	server_extras::{
		AdminOnboarding, AdminOnboardingOption, AdminOnboardingPrompt, AutoModAction, AutoModRule,
		AutoModRuleEdit, AutoModTriggerMetadata, CreateGuildFromTemplate, GuildTemplate,
		GuildTemplateEdit, GuildVanityUrl, GuildWidgetSettings, MAX_ADMIN_ONBOARDING_BYTES,
		MAX_ADMIN_ONBOARDING_OPTIONS, MAX_ADMIN_ONBOARDING_PROMPTS, MAX_AUTOMOD_ACTIONS,
		MAX_AUTOMOD_ALLOW_LIST, MAX_AUTOMOD_BYTES, MAX_AUTOMOD_EXEMPT_CHANNELS,
		MAX_AUTOMOD_EXEMPT_ROLES, MAX_AUTOMOD_KEYWORDS, MAX_AUTOMOD_REGEX, MAX_AUTOMOD_RULES,
		MAX_GUILD_TEMPLATES, MAX_ONBOARDING_DEFAULT_CHANNELS, MAX_ONBOARDING_OPTION_TARGETS,
		MAX_SOUNDBOARD_AUDIO_BYTES, MAX_SOUNDBOARD_BYTES, MAX_SOUNDBOARD_SOUNDS,
		MAX_WELCOME_CHANNELS, SoundboardCreate, SoundboardEdit, SoundboardSound, WelcomeScreen,
		WelcomeScreenChannel, valid_soundboard_data_uri, valid_vanity_code,
	},
};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::collections::BTreeSet;

pub const MAX_SERVER_EXTRAS_WIRE: usize = 1024 * 1024;

fn clean_text(raw: String, max_chars: usize, multiline: bool) -> String {
	let mut out = String::new();
	for ch in raw.chars().take(max_chars) {
		if ch.is_control() && !(multiline && matches!(ch, '\n' | '\r' | '\t')) {
			continue;
		}
		out.push(ch);
	}
	out
}

fn clean_opt(raw: Option<String>, max_chars: usize, multiline: bool) -> Option<String> {
	raw.map(|s| clean_text(s, max_chars, multiline))
		.filter(|s| !s.trim().is_empty())
}

// ---------- AutoMod ----------

#[derive(Default, Deserialize)]
struct AutoModTriggerMetadataWire {
	#[serde(default, deserialize_with = "null_default")]
	keyword_filter: List<String, MAX_AUTOMOD_KEYWORDS>,
	#[serde(default, deserialize_with = "null_default")]
	regex_patterns: List<String, MAX_AUTOMOD_REGEX>,
	#[serde(default, deserialize_with = "null_default")]
	presets: List<u8, 3>,
	#[serde(default, deserialize_with = "null_default")]
	allow_list: List<String, MAX_AUTOMOD_ALLOW_LIST>,
	#[serde(default)]
	mention_total_limit: Option<u8>,
	#[serde(default, deserialize_with = "null_default")]
	mention_raid_protection_enabled: bool,
}

#[derive(Default, Deserialize)]
struct AutoModActionMetadataWire {
	#[serde(default)]
	channel_id: Option<Id>,
	#[serde(default)]
	duration_seconds: Option<u32>,
	#[serde(default)]
	custom_message: Option<String>,
}

#[derive(Deserialize)]
struct AutoModActionWire {
	#[serde(rename = "type")]
	kind: u8,
	#[serde(default, deserialize_with = "null_default")]
	metadata: AutoModActionMetadataWire,
}

#[derive(Deserialize)]
struct AutoModRuleWire {
	id: Id,
	guild_id: Id,
	name: String,
	#[serde(default)]
	creator_id: Option<Id>,
	event_type: u8,
	trigger_type: u8,
	#[serde(default, deserialize_with = "null_default")]
	trigger_metadata: AutoModTriggerMetadataWire,
	#[serde(default, deserialize_with = "null_default")]
	actions: List<AutoModActionWire, MAX_AUTOMOD_ACTIONS>,
	#[serde(default)]
	enabled: bool,
	#[serde(default, deserialize_with = "null_default")]
	exempt_roles: List<Id, MAX_AUTOMOD_EXEMPT_ROLES>,
	#[serde(default, deserialize_with = "null_default")]
	exempt_channels: List<Id, MAX_AUTOMOD_EXEMPT_CHANNELS>,
}

impl AutoModRuleWire {
	fn checked(self, guild: Id) -> Result<AutoModRule, DecodeError> {
		if self.guild_id != guild || guild.0 == 0 {
			return Err(DecodeError);
		}
		let rule = AutoModRule {
			id: self.id,
			guild_id: self.guild_id,
			name: self.name,
			creator_id: self.creator_id.filter(|id| id.0 != 0),
			event_type: self.event_type,
			trigger_type: self.trigger_type,
			trigger_metadata: AutoModTriggerMetadata {
				keyword_filter: self.trigger_metadata.keyword_filter.0,
				regex_patterns: self.trigger_metadata.regex_patterns.0,
				presets: self.trigger_metadata.presets.0,
				allow_list: self.trigger_metadata.allow_list.0,
				mention_total_limit: self.trigger_metadata.mention_total_limit,
				mention_raid_protection_enabled: self
					.trigger_metadata
					.mention_raid_protection_enabled,
			},
			actions: self
				.actions
				.0
				.into_iter()
				.map(|a| AutoModAction {
					kind: a.kind,
					channel_id: a.metadata.channel_id.filter(|id| id.0 != 0),
					duration_seconds: a.metadata.duration_seconds,
					custom_message: a.metadata.custom_message.filter(|s| !s.is_empty()),
				})
				.collect(),
			enabled: self.enabled,
			exempt_roles: self.exempt_roles.0,
			exempt_channels: self.exempt_channels.0,
		};
		if !rule.valid() {
			return Err(DecodeError);
		}
		Ok(rule)
	}
}

pub fn decode_automod_rules(bytes: &[u8], guild: Id) -> Result<Vec<AutoModRule>, DecodeError> {
	if bytes.len() > MAX_SERVER_EXTRAS_WIRE || guild.0 == 0 {
		return Err(DecodeError);
	}
	let rows: List<AutoModRuleWire, MAX_AUTOMOD_RULES> = crate::decode(bytes)?;
	let mut items = Vec::with_capacity(rows.0.len());
	let mut seen = BTreeSet::new();
	let mut total = 0usize;
	for row in rows.0 {
		let rule = row.checked(guild)?;
		if !seen.insert(rule.id) {
			return Err(DecodeError);
		}
		total = total.saturating_add(rule.bytes());
		if total > MAX_AUTOMOD_BYTES {
			return Err(DecodeError);
		}
		items.push(rule);
	}
	Ok(items)
}

pub fn decode_automod_rule(bytes: &[u8], guild: Id) -> Result<AutoModRule, DecodeError> {
	if bytes.len() > MAX_SERVER_EXTRAS_WIRE || guild.0 == 0 {
		return Err(DecodeError);
	}
	crate::decode::<AutoModRuleWire>(bytes)?.checked(guild)
}

pub fn encode_automod_rule(
	edit: &AutoModRuleEdit,
	include_trigger_type: bool,
) -> Result<Value, DecodeError> {
	if !edit.valid() {
		return Err(DecodeError);
	}
	let mut trigger_meta = Map::new();
	match edit.trigger_type {
		1 | 6 => {
			trigger_meta.insert(
				"keyword_filter".into(),
				json!(edit.trigger_metadata.keyword_filter),
			);
			trigger_meta.insert(
				"regex_patterns".into(),
				json!(edit.trigger_metadata.regex_patterns),
			);
			trigger_meta.insert("allow_list".into(), json!(edit.trigger_metadata.allow_list));
		}
		4 => {
			trigger_meta.insert("presets".into(), json!(edit.trigger_metadata.presets));
			trigger_meta.insert("allow_list".into(), json!(edit.trigger_metadata.allow_list));
		}
		5 => {
			if let Some(limit) = edit.trigger_metadata.mention_total_limit {
				trigger_meta.insert("mention_total_limit".into(), json!(limit));
			}
			trigger_meta.insert(
				"mention_raid_protection_enabled".into(),
				json!(edit.trigger_metadata.mention_raid_protection_enabled),
			);
		}
		_ => {}
	}
	let actions: Vec<Value> = edit
		.actions
		.iter()
		.map(|action| {
			let mut meta = Map::new();
			if let Some(ch) = action.channel_id {
				meta.insert("channel_id".into(), json!(ch));
			}
			if let Some(secs) = action.duration_seconds {
				meta.insert("duration_seconds".into(), json!(secs));
			}
			if let Some(msg) = &action.custom_message {
				meta.insert("custom_message".into(), json!(msg));
			}
			let mut obj = Map::new();
			obj.insert("type".into(), json!(action.kind));
			if !meta.is_empty() {
				obj.insert("metadata".into(), Value::Object(meta));
			}
			Value::Object(obj)
		})
		.collect();
	let mut body = Map::new();
	body.insert("name".into(), json!(edit.name.trim()));
	body.insert("event_type".into(), json!(edit.event_type));
	if include_trigger_type {
		body.insert("trigger_type".into(), json!(edit.trigger_type));
	}
	body.insert("trigger_metadata".into(), Value::Object(trigger_meta));
	body.insert("actions".into(), Value::Array(actions));
	body.insert("enabled".into(), json!(edit.enabled));
	body.insert("exempt_roles".into(), json!(edit.exempt_roles));
	body.insert("exempt_channels".into(), json!(edit.exempt_channels));
	Ok(Value::Object(body))
}

// ---------- Soundboard ----------

#[derive(Deserialize)]
struct SoundboardSoundWire {
	sound_id: Id,
	name: String,
	#[serde(default = "default_volume")]
	volume: f64,
	#[serde(default)]
	emoji_id: Option<Id>,
	#[serde(default)]
	emoji_name: Option<String>,
	#[serde(default)]
	guild_id: Option<Id>,
	#[serde(default = "default_true")]
	available: bool,
	#[serde(default)]
	user: Option<UserDto>,
}

fn default_volume() -> f64 {
	1.0
}
fn default_true() -> bool {
	true
}

impl SoundboardSoundWire {
	fn checked(self, guild: Id) -> Result<SoundboardSound, DecodeError> {
		if self.guild_id.is_some_and(|id| id != guild) || guild.0 == 0 {
			return Err(DecodeError);
		}
		let sound = SoundboardSound {
			sound_id: self.sound_id,
			name: self.name,
			volume: self.volume,
			emoji_id: self.emoji_id.filter(|id| id.0 != 0),
			emoji_name: self.emoji_name.filter(|s| !s.is_empty()),
			guild_id: self.guild_id.or(Some(guild)),
			available: self.available,
			user: self.user.map(UserDto::into_model),
		};
		if !sound.valid() {
			return Err(DecodeError);
		}
		Ok(sound)
	}
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SoundboardListWire {
	Wrapped {
		items: List<SoundboardSoundWire, MAX_SOUNDBOARD_SOUNDS>,
	},
	Flat(List<SoundboardSoundWire, MAX_SOUNDBOARD_SOUNDS>),
}

/// Encodes bounded MP3 or Ogg bytes (`<= 512 KiB`) as a soundboard audio data URI.
pub fn soundboard_data_uri(bytes: &[u8]) -> Option<String> {
	if bytes.len() < 4 || bytes.len() > MAX_SOUNDBOARD_AUDIO_BYTES {
		return None;
	}
	let prefix = if bytes.starts_with(b"OggS") {
		"data:audio/ogg;base64,"
	} else if bytes.starts_with(b"ID3") || (bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0) {
		"data:audio/mpeg;base64,"
	} else {
		return None;
	};
	let mut uri = String::with_capacity(prefix.len() + 4 * bytes.len().div_ceil(3));
	uri.push_str(prefix);
	STANDARD.encode_string(bytes, &mut uri);
	valid_soundboard_audio_uri(&uri).then_some(uri)
}

/// Validates a soundboard audio data URI (`audio/mpeg`, `audio/mp3`, or `audio/ogg`),
/// confirming base64 decodes to <= 512 KiB with recognized MP3 or Ogg magic headers.
pub fn valid_soundboard_audio_uri(uri: &str) -> bool {
	if !valid_soundboard_data_uri(uri) {
		return false;
	}
	let Some((header, data)) = uri.split_once(";base64,") else {
		return false;
	};
	let Ok(bytes) = STANDARD.decode(data) else {
		return false;
	};
	if bytes.len() < 4 || bytes.len() > MAX_SOUNDBOARD_AUDIO_BYTES {
		return false;
	}
	match header {
		"data:audio/ogg" => bytes.starts_with(b"OggS"),
		"data:audio/mpeg" | "data:audio/mp3" => {
			bytes.starts_with(b"ID3") || (bytes[0] == 0xFF && (bytes[1] & 0xE0) == 0xE0)
		}
		_ => false,
	}
}

pub fn decode_soundboard_sounds(
	bytes: &[u8],
	guild: Id,
) -> Result<Vec<SoundboardSound>, DecodeError> {
	if bytes.len() > MAX_SERVER_EXTRAS_WIRE || guild.0 == 0 {
		return Err(DecodeError);
	}
	let rows = match crate::decode::<SoundboardListWire>(bytes)? {
		SoundboardListWire::Wrapped { items } | SoundboardListWire::Flat(items) => items.0,
	};
	let mut items = Vec::with_capacity(rows.len());
	let mut seen = BTreeSet::new();
	let mut total = 0usize;
	for row in rows {
		let sound = row.checked(guild)?;
		if !seen.insert(sound.sound_id) {
			return Err(DecodeError);
		}
		total = total.saturating_add(sound.bytes());
		if total > MAX_SOUNDBOARD_BYTES {
			return Err(DecodeError);
		}
		items.push(sound);
	}
	Ok(items)
}

pub fn decode_soundboard_sound(bytes: &[u8], guild: Id) -> Result<SoundboardSound, DecodeError> {
	if bytes.len() > MAX_SERVER_EXTRAS_WIRE || guild.0 == 0 {
		return Err(DecodeError);
	}
	crate::decode::<SoundboardSoundWire>(bytes)?.checked(guild)
}

pub fn encode_soundboard_create(create: &SoundboardCreate) -> Result<Value, DecodeError> {
	if !create.valid() || !valid_soundboard_audio_uri(&create.sound) {
		return Err(DecodeError);
	}
	let mut body = Map::new();
	body.insert("name".into(), json!(create.name.trim()));
	body.insert("sound".into(), json!(create.sound));
	if let Some(volume) = create.volume {
		body.insert("volume".into(), json!(volume));
	}
	if let Some(emoji_id) = create.emoji_id {
		body.insert("emoji_id".into(), json!(emoji_id));
	}
	if let Some(emoji_name) = &create.emoji_name {
		body.insert("emoji_name".into(), json!(emoji_name));
	}
	Ok(Value::Object(body))
}

pub fn encode_soundboard_edit(edit: &SoundboardEdit) -> Result<Value, DecodeError> {
	if !edit.valid() {
		return Err(DecodeError);
	}
	let mut body = Map::new();
	if let Some(name) = &edit.name {
		body.insert("name".into(), json!(name.trim()));
	}
	if let Some(volume) = edit.volume {
		body.insert("volume".into(), json!(volume));
	}
	match edit.emoji_id {
		Patch::Value(id) => {
			body.insert("emoji_id".into(), json!(id));
		}
		Patch::Null => {
			body.insert("emoji_id".into(), Value::Null);
		}
		Patch::Absent => {}
	}
	match &edit.emoji_name {
		Patch::Value(name) => {
			body.insert("emoji_name".into(), json!(name));
		}
		Patch::Null => {
			body.insert("emoji_name".into(), Value::Null);
		}
		Patch::Absent => {}
	}
	Ok(Value::Object(body))
}

// ---------- Server Widget ----------

#[derive(Deserialize)]
struct WidgetWire {
	enabled: bool,
	#[serde(default)]
	channel_id: Option<Id>,
}

pub fn decode_widget(bytes: &[u8]) -> Result<GuildWidgetSettings, DecodeError> {
	if bytes.len() > 16 * 1024 {
		return Err(DecodeError);
	}
	let wire: WidgetWire = crate::decode(bytes)?;
	let settings = GuildWidgetSettings {
		enabled: wire.enabled,
		channel_id: wire.channel_id.filter(|id| id.0 != 0),
	};
	if !settings.valid() {
		return Err(DecodeError);
	}
	Ok(settings)
}

pub fn encode_widget(settings: &GuildWidgetSettings) -> Result<Value, DecodeError> {
	if !settings.valid() {
		return Err(DecodeError);
	}
	Ok(json!({
		"enabled": settings.enabled,
		"channel_id": settings.channel_id,
	}))
}

// ---------- Server Templates ----------

#[derive(Deserialize)]
struct TemplateWire {
	code: String,
	name: String,
	#[serde(default)]
	description: Option<String>,
	#[serde(default)]
	usage_count: u64,
	#[serde(default)]
	creator: Option<UserDto>,
	#[serde(default)]
	created_at: Option<String>,
	#[serde(default)]
	updated_at: Option<String>,
	source_guild_id: Id,
	#[serde(default)]
	is_dirty: Option<bool>,
}

impl TemplateWire {
	fn checked(self, expected_guild: Option<Id>) -> Result<GuildTemplate, DecodeError> {
		if expected_guild.is_some_and(|guild| self.source_guild_id != guild) {
			return Err(DecodeError);
		}
		let template = GuildTemplate {
			code: self.code,
			name: self.name,
			description: self.description.filter(|d| !d.is_empty()),
			usage_count: self.usage_count,
			creator: self.creator.map(UserDto::into_model),
			created_at: self.created_at.filter(|t| t.len() <= 64),
			updated_at: self.updated_at.filter(|t| t.len() <= 64),
			source_guild_id: self.source_guild_id,
			is_dirty: self.is_dirty,
		};
		if !template.valid() {
			return Err(DecodeError);
		}
		Ok(template)
	}
}

pub fn decode_templates(bytes: &[u8], guild: Id) -> Result<Vec<GuildTemplate>, DecodeError> {
	if bytes.len() > MAX_SERVER_EXTRAS_WIRE || guild.0 == 0 {
		return Err(DecodeError);
	}
	let rows: List<TemplateWire, MAX_GUILD_TEMPLATES> = crate::decode(bytes)?;
	let mut items = Vec::with_capacity(rows.0.len());
	let mut seen = BTreeSet::new();
	for row in rows.0 {
		let template = row.checked(Some(guild))?;
		if !seen.insert(template.code.clone()) {
			return Err(DecodeError);
		}
		items.push(template);
	}
	Ok(items)
}

pub fn decode_template(
	bytes: &[u8],
	expected_guild: Option<Id>,
) -> Result<GuildTemplate, DecodeError> {
	if bytes.len() > MAX_SERVER_EXTRAS_WIRE {
		return Err(DecodeError);
	}
	crate::decode::<TemplateWire>(bytes)?.checked(expected_guild)
}

pub fn encode_template_edit(edit: &GuildTemplateEdit) -> Result<Value, DecodeError> {
	if !edit.valid() {
		return Err(DecodeError);
	}
	Ok(json!({
		"name": edit.name.trim(),
		"description": edit.description.as_deref().map(str::trim).filter(|s| !s.is_empty()),
	}))
}

pub fn encode_create_guild_from_template(
	req: &CreateGuildFromTemplate,
) -> Result<Value, DecodeError> {
	if !req.valid() {
		return Err(DecodeError);
	}
	if let Some(icon) = &req.icon
		&& !crate::group_actions::valid_icon_data_uri(icon)
	{
		return Err(DecodeError);
	}
	let mut body = Map::new();
	body.insert("name".into(), json!(req.name.trim()));
	if let Some(icon) = &req.icon {
		body.insert("icon".into(), json!(icon));
	}
	Ok(Value::Object(body))
}

pub fn decode_created_guild_id(bytes: &[u8]) -> Result<Id, DecodeError> {
	#[derive(Deserialize)]
	struct CreatedGuild {
		id: Id,
	}
	if bytes.len() > 256 * 1024 {
		return Err(DecodeError);
	}
	let guild: CreatedGuild = crate::decode(bytes)?;
	(guild.id.0 != 0).then_some(guild.id).ok_or(DecodeError)
}

// ---------- Vanity URL ----------

#[derive(Deserialize)]
struct VanityUrlWire {
	#[serde(default)]
	code: Option<String>,
	#[serde(default)]
	uses: u64,
}

pub fn decode_vanity_url(bytes: &[u8]) -> Result<GuildVanityUrl, DecodeError> {
	if bytes.len() > 16 * 1024 {
		return Err(DecodeError);
	}
	let wire: VanityUrlWire = crate::decode(bytes)?;
	let vanity = GuildVanityUrl {
		code: wire.code.filter(|c| !c.is_empty()),
		uses: wire.uses,
	};
	if !vanity.valid() {
		return Err(DecodeError);
	}
	Ok(vanity)
}

pub fn encode_vanity_url(code: Option<&str>) -> Result<Value, DecodeError> {
	let code = code.map(str::trim).filter(|s| !s.is_empty());
	if let Some(c) = code
		&& !valid_vanity_code(c)
	{
		return Err(DecodeError);
	}
	Ok(json!({ "code": code }))
}

// ---------- Welcome Screen ----------

#[derive(Deserialize)]
struct WelcomeChannelWire {
	channel_id: Id,
	#[serde(default, deserialize_with = "null_default")]
	description: String,
	#[serde(default)]
	emoji_id: Option<Id>,
	#[serde(default)]
	emoji_name: Option<String>,
}

#[derive(Deserialize)]
struct WelcomeScreenWire {
	#[serde(default)]
	enabled: Option<bool>,
	#[serde(default)]
	description: Option<String>,
	#[serde(default, deserialize_with = "null_default")]
	welcome_channels: List<WelcomeChannelWire, MAX_WELCOME_CHANNELS>,
}

pub fn decode_welcome_screen(
	bytes: &[u8],
	enabled_hint: bool,
) -> Result<WelcomeScreen, DecodeError> {
	if bytes.len() > 64 * 1024 {
		return Err(DecodeError);
	}
	let wire: WelcomeScreenWire = crate::decode(bytes)?;
	let welcome_channels: Vec<WelcomeScreenChannel> = wire
		.welcome_channels
		.0
		.into_iter()
		.map(|c| WelcomeScreenChannel {
			channel_id: c.channel_id,
			description: clean_text(c.description, 50, false),
			emoji_id: c.emoji_id.filter(|id| id.0 != 0),
			emoji_name: clean_opt(c.emoji_name, 32, false),
		})
		.collect();
	let screen = WelcomeScreen {
		enabled: wire
			.enabled
			.unwrap_or(enabled_hint || !welcome_channels.is_empty()),
		description: clean_opt(wire.description, 140, true),
		welcome_channels,
	};
	if !screen.valid() {
		return Err(DecodeError);
	}
	Ok(screen)
}

pub fn encode_welcome_screen(screen: &WelcomeScreen) -> Result<Value, DecodeError> {
	if !screen.valid() {
		return Err(DecodeError);
	}
	let channels: Vec<Value> = screen
		.welcome_channels
		.iter()
		.map(|c| {
			json!({
				"channel_id": c.channel_id,
				"description": c.description.trim(),
				"emoji_id": c.emoji_id,
				"emoji_name": c.emoji_name,
			})
		})
		.collect();
	Ok(json!({
		"enabled": screen.enabled,
		"description": screen.description.as_deref().map(str::trim).filter(|s| !s.is_empty()),
		"welcome_channels": channels,
	}))
}

// ---------- Admin Onboarding ----------

#[derive(Deserialize)]
struct OnboardingEmojiWire {
	#[serde(default)]
	id: Option<Id>,
	#[serde(default)]
	name: Option<String>,
	#[serde(default)]
	animated: bool,
}

#[derive(Deserialize)]
struct AdminOnboardingOptionWire {
	id: Id,
	#[serde(default, deserialize_with = "null_default")]
	channel_ids: List<Id, MAX_ONBOARDING_OPTION_TARGETS>,
	#[serde(default, deserialize_with = "null_default")]
	role_ids: List<Id, MAX_ONBOARDING_OPTION_TARGETS>,
	#[serde(default)]
	emoji: Option<OnboardingEmojiWire>,
	#[serde(default)]
	emoji_id: Option<Id>,
	#[serde(default)]
	emoji_name: Option<String>,
	#[serde(default)]
	emoji_animated: bool,
	#[serde(default, deserialize_with = "null_default")]
	title: String,
	#[serde(default)]
	description: Option<String>,
}

#[derive(Deserialize)]
struct AdminOnboardingPromptWire {
	id: Id,
	#[serde(rename = "type", default)]
	kind: u8,
	#[serde(default, deserialize_with = "null_default")]
	title: String,
	#[serde(default)]
	single_select: bool,
	#[serde(default)]
	required: bool,
	#[serde(default = "default_true")]
	in_onboarding: bool,
	#[serde(default, deserialize_with = "null_default")]
	options: List<AdminOnboardingOptionWire, MAX_ADMIN_ONBOARDING_OPTIONS>,
}

#[derive(Deserialize)]
struct AdminOnboardingWire {
	guild_id: Id,
	#[serde(default, deserialize_with = "null_default")]
	prompts: List<AdminOnboardingPromptWire, MAX_ADMIN_ONBOARDING_PROMPTS>,
	#[serde(default, deserialize_with = "null_default")]
	default_channel_ids: List<Id, MAX_ONBOARDING_DEFAULT_CHANNELS>,
	#[serde(default)]
	enabled: bool,
	#[serde(default)]
	mode: u8,
}

pub fn decode_admin_onboarding(bytes: &[u8], guild: Id) -> Result<AdminOnboarding, DecodeError> {
	if bytes.len() > MAX_ADMIN_ONBOARDING_BYTES || guild.0 == 0 {
		return Err(DecodeError);
	}
	let wire: AdminOnboardingWire = crate::decode(bytes)?;
	if wire.guild_id != guild {
		return Err(DecodeError);
	}
	let prompts = wire
		.prompts
		.0
		.into_iter()
		.map(|p| AdminOnboardingPrompt {
			id: p.id,
			kind: p.kind,
			title: clean_text(p.title, 100, false),
			single_select: p.single_select,
			required: p.required,
			in_onboarding: p.in_onboarding,
			options: p
				.options
				.0
				.into_iter()
				.map(|o| {
					let (emoji_id, emoji_name, emoji_animated) = match o.emoji {
						Some(e) => (
							e.id.filter(|id| id.0 != 0),
							clean_opt(e.name, 32, false),
							e.animated,
						),
						None => (
							o.emoji_id.filter(|id| id.0 != 0),
							clean_opt(o.emoji_name, 32, false),
							o.emoji_animated,
						),
					};
					AdminOnboardingOption {
						id: o.id,
						channel_ids: o.channel_ids.0,
						role_ids: o.role_ids.0,
						emoji_id,
						emoji_name,
						emoji_animated,
						title: clean_text(o.title, 50, false),
						description: clean_opt(o.description, 100, false),
					}
				})
				.collect(),
		})
		.collect();
	let onboarding = AdminOnboarding {
		guild_id: wire.guild_id,
		prompts,
		default_channel_ids: wire.default_channel_ids.0,
		enabled: wire.enabled,
		mode: wire.mode,
	};
	if !onboarding.valid() {
		return Err(DecodeError);
	}
	Ok(onboarding)
}

pub fn encode_admin_onboarding(onboarding: &AdminOnboarding) -> Result<Value, DecodeError> {
	if !onboarding.valid() {
		return Err(DecodeError);
	}
	let prompts: Vec<Value> = onboarding
		.prompts
		.iter()
		.map(|p| {
			let options: Vec<Value> = p
				.options
				.iter()
				.map(|o| {
					let mut opt = Map::new();
					if o.id.0 != 0 {
						opt.insert("id".into(), json!(o.id));
					}
					opt.insert("channel_ids".into(), json!(o.channel_ids));
					opt.insert("role_ids".into(), json!(o.role_ids));
					opt.insert("title".into(), json!(o.title.trim()));
					opt.insert(
						"description".into(),
						json!(
							o.description
								.as_deref()
								.map(str::trim)
								.filter(|s| !s.is_empty())
						),
					);
					opt.insert("emoji_id".into(), json!(o.emoji_id));
					opt.insert("emoji_name".into(), json!(o.emoji_name));
					opt.insert("emoji_animated".into(), json!(o.emoji_animated));
					Value::Object(opt)
				})
				.collect();
			let mut prompt = Map::new();
			if p.id.0 != 0 {
				prompt.insert("id".into(), json!(p.id));
			}
			prompt.insert("type".into(), json!(p.kind));
			prompt.insert("title".into(), json!(p.title.trim()));
			prompt.insert("single_select".into(), json!(p.single_select));
			prompt.insert("required".into(), json!(p.required));
			prompt.insert("in_onboarding".into(), json!(p.in_onboarding));
			prompt.insert("options".into(), Value::Array(options));
			Value::Object(prompt)
		})
		.collect();
	Ok(json!({
		"prompts": prompts,
		"default_channel_ids": onboarding.default_channel_ids,
		"enabled": onboarding.enabled,
		"mode": onboarding.mode,
	}))
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn automod_decode_encode_rejects_foreign_guild_duplicate_and_oversized() {
		let rule_json = json!({
			"id": "501",
			"guild_id": "10",
			"name": "Block spam links",
			"creator_id": "1",
			"event_type": 1,
			"trigger_type": 1,
			"trigger_metadata": {
				"keyword_filter": ["free nitro", "*scam*"],
				"regex_patterns": ["https?://evil\\.invalid"],
				"allow_list": ["trusted"]
			},
			"actions": [
				{"type": 1, "metadata": {"custom_message": "Not allowed"}},
				{"type": 2, "metadata": {"channel_id": "20"}},
				{"type": 3, "metadata": {"duration_seconds": 300}}
			],
			"enabled": true,
			"exempt_roles": ["30"],
			"exempt_channels": ["40"]
		});
		let list = decode_automod_rules(&serde_json::to_vec(&json!([rule_json])).unwrap(), Id(10))
			.unwrap();
		assert_eq!(list.len(), 1);
		assert_eq!(list[0].actions.len(), 3);
		assert_eq!(list[0].trigger_metadata.keyword_filter.len(), 2);

		// Foreign guild rejected.
		assert!(
			decode_automod_rules(&serde_json::to_vec(&json!([rule_json])).unwrap(), Id(99))
				.is_err()
		);
		// Duplicate rule id rejected.
		assert!(
			decode_automod_rules(
				&serde_json::to_vec(&json!([rule_json, rule_json])).unwrap(),
				Id(10)
			)
			.is_err()
		);
		// Oversized list rejected.
		let too_many: Vec<Value> = (1..=MAX_AUTOMOD_RULES + 1)
			.map(|i| {
				let mut v = rule_json.clone();
				v["id"] = json!(i.to_string());
				v
			})
			.collect();
		assert!(decode_automod_rules(&serde_json::to_vec(&too_many).unwrap(), Id(10)).is_err());

		// Encode round-trip omits trigger_type on PATCH when include_trigger_type == false.
		let edit = AutoModRuleEdit::from_rule(&list[0]);
		let post_body = encode_automod_rule(&edit, true).unwrap();
		assert_eq!(post_body["trigger_type"], json!(1));
		let patch_body = encode_automod_rule(&edit, false).unwrap();
		assert!(patch_body.get("trigger_type").is_none());
	}

	#[test]
	fn soundboard_decode_supports_wrapped_and_flat_and_validates_audio_headers() {
		let sound = json!({
			"sound_id": "700",
			"name": "Airhorn",
			"volume": 0.75,
			"emoji_id": null,
			"emoji_name": "📯",
			"guild_id": "10",
			"available": true
		});
		let wrapped = decode_soundboard_sounds(
			&serde_json::to_vec(&json!({"items": [sound]})).unwrap(),
			Id(10),
		)
		.unwrap();
		assert_eq!(wrapped.len(), 1);
		assert_eq!(wrapped[0].name, "Airhorn");
		let flat = decode_soundboard_sounds(&serde_json::to_vec(&json!([sound])).unwrap(), Id(10))
			.unwrap();
		assert!(flat == wrapped);

		// Out-of-range volume rejected.
		let mut bad = sound.clone();
		bad["volume"] = json!(1.5);
		assert!(decode_soundboard_sound(&serde_json::to_vec(&bad).unwrap(), Id(10)).is_err());

		// Audio data URI validation checks magic bytes and 512 KiB bound.
		let ogg_uri = format!(
			"data:audio/ogg;base64,{}",
			STANDARD.encode(b"OggS\x00\x02data")
		);
		let mp3_uri = format!(
			"data:audio/mpeg;base64,{}",
			STANDARD.encode(b"ID3\x03\x00data")
		);
		let bad_magic = format!("data:audio/ogg;base64,{}", STANDARD.encode(b"NOT_OGG_DATA"));
		let oversized = format!(
			"data:audio/ogg;base64,{}",
			STANDARD.encode([b"OggS".as_slice(), &vec![0u8; MAX_SOUNDBOARD_AUDIO_BYTES]].concat())
		);
		assert!(valid_soundboard_audio_uri(&ogg_uri));
		assert!(valid_soundboard_audio_uri(&mp3_uri));
		assert!(!valid_soundboard_audio_uri(&bad_magic));
		assert!(!valid_soundboard_audio_uri(&oversized));
	}

	#[test]
	fn widget_templates_vanity_welcome_and_onboarding_decode_and_bound_inputs() {
		let widget = decode_widget(br#"{"enabled":true,"channel_id":"25"}"#).unwrap();
		assert_eq!(
			widget,
			GuildWidgetSettings {
				enabled: true,
				channel_id: Some(Id(25))
			}
		);
		assert_eq!(
			encode_widget(&widget).unwrap(),
			json!({"enabled": true, "channel_id": "25"})
		);
		assert!(decode_widget(&vec![b' '; 17_000]).is_err());

		let tpl_json = json!([{
			"code": "hgM48Av",
			"name": "Community Base",
			"description": "Channels and roles",
			"usage_count": 4,
			"source_guild_id": "10",
			"is_dirty": false
		}]);
		let tpls = decode_templates(&serde_json::to_vec(&tpl_json).unwrap(), Id(10)).unwrap();
		assert_eq!(tpls.len(), 1);
		assert_eq!(tpls[0].code, "hgM48Av");
		assert!(decode_templates(&serde_json::to_vec(&tpl_json).unwrap(), Id(99)).is_err());
		assert_eq!(
			decode_created_guild_id(br#"{"id":"555"}"#).unwrap(),
			Id(555)
		);
		assert!(decode_created_guild_id(br#"{"id":"0"}"#).is_err());

		let vanity = decode_vanity_url(br#"{"code":"mashcord","uses":42}"#).unwrap();
		assert_eq!(vanity.code.as_deref(), Some("mashcord"));
		assert_eq!(vanity.uses, 42);
		assert!(decode_vanity_url(br#"{"code":"../bad","uses":0}"#).is_err());
		assert_eq!(encode_vanity_url(None).unwrap(), json!({"code": null}));
		assert!(encode_vanity_url(Some("bad slug!")).is_err());

		let welcome = decode_welcome_screen(
			r#"{"description":"Welcome!","welcome_channels":[{"channel_id":"20","description":"Start here","emoji_id":null,"emoji_name":"👋"}]}"#.as_bytes(),
			true,
		)
		.unwrap();
		assert!(welcome.enabled);
		assert_eq!(welcome.welcome_channels.len(), 1);
		// More than 5 welcome channels rejected.
		let six_channels = json!({
			"welcome_channels": (1..=6).map(|i| json!({"channel_id": i.to_string(), "description": "ch"})).collect::<Vec<_>>()
		});
		assert!(decode_welcome_screen(&serde_json::to_vec(&six_channels).unwrap(), true).is_err());

		let onboarding = decode_admin_onboarding(
			r#"{"guild_id":"10","enabled":true,"mode":1,"default_channel_ids":["20","21"],"prompts":[{"id":"300","type":0,"title":"Pick roles","single_select":false,"required":true,"in_onboarding":true,"options":[{"id":"301","channel_ids":["20"],"role_ids":["40"],"emoji":{"id":null,"name":"🔥","animated":false},"title":"Updates","description":"News alerts"}]}]}"#.as_bytes(),
			Id(10),
		)
		.unwrap();
		assert_eq!(onboarding.mode, 1);
		assert_eq!(onboarding.prompts[0].options[0].role_ids, vec![Id(40)]);
		let encoded = encode_admin_onboarding(&onboarding).unwrap();
		assert_eq!(encoded["enabled"], json!(true));
		assert_eq!(encoded["mode"], json!(1));
		assert!(
			decode_admin_onboarding(
				br#"{"guild_id":"99","enabled":true,"mode":0,"default_channel_ids":[],"prompts":[]}"#,
				Id(10)
			)
			.is_err()
		);
	}
}
