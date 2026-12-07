//! Versioned, bounded local extensions. No Discord or native platform access is exposed.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

mod runtime;
pub use runtime::invoke;
mod rich_presence;
pub use rich_presence::*;
mod discovery;
pub use discovery::*;
mod conversation_activity;
pub use conversation_activity::*;
mod message_content;
pub use message_content::*;
mod forum_data;
pub use forum_data::*;
mod channel_metadata;
pub use channel_metadata::*;
mod member_details;
pub use member_details::*;
mod app;
pub use app::*;
mod extended;
pub use extended::*;
pub mod compat;

pub const API_VERSION: u32 = 1;
pub const MAX_PACKAGE_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_MODULE_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_BACKGROUND_BYTES: usize = 2 * 1024 * 1024;
pub const MAX_PREVIEW_BYTES: usize = 256 * 1024;
pub const MAX_CATALOG_BYTES: usize = 1024 * 1024;
pub const MAX_IO_BYTES: usize = 256 * 1024;
pub const MAX_EVENT_CONTENT_BYTES: usize = 16 * 1024;
pub const MAX_STORAGE_BYTES: usize = 1024 * 1024;
pub const MAX_PLUGINS: usize = 256;
pub const MAX_PANEL_ELEMENTS: usize = 64;
pub const MAX_CAPABILITIES: usize = 64;
/// Minimum delay between completed host-scheduled appearance ticks.
pub const TICK_MIN_INTERVAL_MS: u64 = 250;

#[derive(Debug, thiserror::Error)]
pub enum Error {
	#[error("Extension exceeds its resource limit")]
	Limit,
	#[error("Invalid extension document")]
	Invalid,
	#[error("Unsupported extension API version")]
	Version,
	#[error("Extension capability was not granted")]
	Capability,
	#[error("Invalid or unsupported WebAssembly module")]
	Module,
	#[error("Extension execution could not start; check its Wasm exports and runtime requirements")]
	Execution,
	#[error("Extension exhausted its execution fuel; reduce handler work or requested data")]
	Fuel,
	#[error(
		"Extension memory or table allocation failed; reduce allocations within the sandbox limits"
	)]
	Memory,
	#[error("Extension exhausted its call stack; reduce recursion and stack allocations")]
	Stack,
	#[error(
		"Extension handler trapped; check for panics, invalid memory access or arithmetic errors"
	)]
	Trap,
	#[error("Extension input is invalid; check the action and input field schema")]
	Input,
	#[error(
		"Extension input exceeds its limits; reduce requested data, form values or saved storage"
	)]
	InputLimit,
	#[error("Extension response exceeds its limits; reduce panel elements, text or saved storage")]
	OutputLimit,
	#[error("Extension returned no response; check SDK input decoding and output serialization")]
	Handler,
	#[error("Extension returned an invalid response; check the output JSON schema and ABI buffer")]
	Output,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionKind {
	Plugin,
	Theme,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Capability {
	ApiProxy,
	RichPresence,
	RelationshipControl,
	AccountControl,
	AudioSettings,
	VoiceConnect,
	CameraControl,

	MessageSend,
	MessageManage,
	ReactionsControl,
	ReadStateControl,
	ThreadsControl,
	ChannelControl,
	ServerControl,
	RoleControl,
	ModerationControl,
	MediaControl,
	ActionFeedback,
	DataQueries,
	MessagingSettings,
	GuildFolders,

	MessageContent,
	ForumData,
	ConversationActivity,
	ChannelMetadata,
	MemberDetails,
	SelectedMessage,
	Composer,
	Storage,
	DeletedMessages,
	ImageSharing,
	Appearance,
	MessageEvents,
	AppContext,
	ChannelDirectory,
	Timeline,
	Members,
	Presence,
	VoiceState,
	ReadState,
	LocalSettings,
	NotificationSettings,
	Navigation,
	LocalNotices,
	ClipboardWrite,
	VoiceControl,
	AppEvents,
	AccountProfile,
	GuildDirectory,
	ChannelDetails,
	DataEvents,
	MessageDetails,
	Relationships,
	ExternalNavigation,
	/// Add entries to user, channel, server and role context menus.
	ContextMenus,
	/// Switch on host-defined interface tweaks from activation and panel actions.
	InterfaceTweaks,
}

impl Capability {
	/// Every capability this host supports, in canonical host-discovery order.
	pub const ALL: &'static [Self] = &[
		Self::ApiProxy,
		Self::RichPresence,
		Self::ActionFeedback,
		Self::DataQueries,
		Self::MessagingSettings,
		Self::GuildFolders,
		Self::RelationshipControl,
		Self::AccountControl,
		Self::AudioSettings,
		Self::VoiceConnect,
		Self::CameraControl,
		Self::MessageSend,
		Self::MessageManage,
		Self::ReactionsControl,
		Self::ReadStateControl,
		Self::ThreadsControl,
		Self::ChannelControl,
		Self::ServerControl,
		Self::RoleControl,
		Self::ModerationControl,
		Self::MediaControl,
		Self::MessageContent,
		Self::ForumData,
		Self::ConversationActivity,
		Self::ChannelMetadata,
		Self::MemberDetails,
		Self::SelectedMessage,
		Self::Composer,
		Self::Storage,
		Self::DeletedMessages,
		Self::ImageSharing,
		Self::Appearance,
		Self::MessageEvents,
		Self::AppContext,
		Self::ChannelDirectory,
		Self::Timeline,
		Self::Members,
		Self::Presence,
		Self::VoiceState,
		Self::ReadState,
		Self::LocalSettings,
		Self::NotificationSettings,
		Self::Navigation,
		Self::LocalNotices,
		Self::ClipboardWrite,
		Self::VoiceControl,
		Self::AppEvents,
		Self::AccountProfile,
		Self::GuildDirectory,
		Self::ChannelDetails,
		Self::DataEvents,
		Self::MessageDetails,
		Self::Relationships,
		Self::ExternalNavigation,
		Self::ContextMenus,
		Self::InterfaceTweaks,
	];
}

/// Host-defined interface behavior that a plugin may switch on for the whole client from
/// its activation or panel actions. Each tweak stays on while any enabled plugin requests it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceTweak {
	/// Typing indicators show still dots instead of animating.
	StaticTypingIndicator,
	/// Profiles use the client's colors instead of the member's profile theme.
	PlainProfiles,
	/// A member's roles show in full instead of collapsing into a `+N` chip.
	ExpandedRoles,
	/// Pending friend and message request counts stay off the Home button, the Pending tab
	/// and the message-request list.
	HiddenRequestCounts,
	/// A direct or group conversation alerts once until it is read, instead of for every
	/// message.
	OnePingPerDirectMessage,
	/// Messages from users you blocked are left out of conversations.
	HiddenBlockedMessages,
	/// Profiles leave out your private note about the member; the user menu still edits it.
	HiddenProfileNotes,
	/// The stream preview shown on hovering a live participant is twice as large, up to the
	/// preview image's own resolution.
	LargeStreamPreview,
	/// Double-clicking a message's blank space edits your own message or replies to someone
	/// else's, in place of the double-click reaction.
	DoubleClickReplyEdit,
}

impl InterfaceTweak {
	/// Every tweak this host supports.
	pub const ALL: &'static [Self] = &[
		Self::StaticTypingIndicator,
		Self::PlainProfiles,
		Self::ExpandedRoles,
		Self::HiddenRequestCounts,
		Self::OnePingPerDirectMessage,
		Self::HiddenBlockedMessages,
		Self::HiddenProfileNotes,
		Self::LargeStreamPreview,
		Self::DoubleClickReplyEdit,
	];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Surface {
	Message,
	Composer,
	Panel,
	Activation,
	MessageEvent,
	AppEvent,
	/// Host-scheduled appearance update. Each call is a fresh Wasm invocation.
	Tick,
	/// An entry in a user's context menu; the invocation names the user.
	User,
	/// An entry in a channel's context menu; the invocation names the channel.
	Channel,
	/// An entry in a server's context menu; the invocation names the server.
	Server,
	/// An entry in a role's context menu; the invocation names the role and its server.
	Role,
}

impl Surface {
	/// Context-menu surfaces whose invocation carries a [`MenuTarget`].
	pub fn is_context_menu(self) -> bool {
		match self {
			Self::User | Self::Channel | Self::Server | Self::Role => true,
			Self::Message
			| Self::Composer
			| Self::Panel
			| Self::Activation
			| Self::MessageEvent
			| Self::AppEvent
			| Self::Tick => false,
		}
	}

	/// Capability a plugin manifest must declare to register or invoke an action on this surface.
	pub fn required_capability(self) -> Option<Capability> {
		match self {
			Self::Message => Some(Capability::SelectedMessage),
			Self::Composer => Some(Capability::Composer),
			Self::Panel | Self::Activation => None,
			Self::User | Self::Channel | Self::Server | Self::Role => {
				Some(Capability::ContextMenus)
			}
			Self::MessageEvent => Some(Capability::MessageEvents),
			Self::AppEvent => Some(Capability::AppEvents),
			Self::Tick => Some(Capability::Appearance),
		}
	}

	/// Surfaces that may appear at most once in a manifest.
	pub(crate) fn is_unique(self) -> bool {
		match self {
			Self::Activation | Self::MessageEvent | Self::AppEvent | Self::Tick => true,
			Self::Message
			| Self::Composer
			| Self::Panel
			| Self::User
			| Self::Channel
			| Self::Server
			| Self::Role => false,
		}
	}

	/// Surfaces that may return a panel UI tree.
	pub(crate) fn allows_panel(self) -> bool {
		match self {
			Self::Message
			| Self::Composer
			| Self::Panel
			| Self::Activation
			| Self::User
			| Self::Channel
			| Self::Server
			| Self::Role => true,
			Self::MessageEvent | Self::AppEvent | Self::Tick => false,
		}
	}

	/// Foreground surfaces that may propose user-confirmed host effects.
	pub(crate) fn allows_host_effects(self) -> bool {
		match self {
			Self::Message
			| Self::Composer
			| Self::Panel
			| Self::User
			| Self::Channel
			| Self::Server
			| Self::Role => true,
			Self::Activation | Self::MessageEvent | Self::AppEvent | Self::Tick => false,
		}
	}

	/// Surfaces that may update long-lived plugin configuration outputs (`api_proxy`,
	/// `rich_presence`, `interface_tweaks`).
	pub(crate) fn allows_config_output(self) -> bool {
		match self {
			Self::Activation | Self::Panel => true,
			Self::Message
			| Self::Composer
			| Self::MessageEvent
			| Self::AppEvent
			| Self::Tick
			| Self::User
			| Self::Channel
			| Self::Server
			| Self::Role => false,
		}
	}
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Action {
	pub id: String,
	pub label: String,
	pub surface: Surface,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
	pub api_version: u32,
	pub id: String,
	pub name: String,
	pub version: String,
	pub author: String,
	pub license: String,
	pub source: String,
	pub kind: ExtensionKind,
	#[serde(default)]
	pub capabilities: Vec<Capability>,
	#[serde(default)]
	pub actions: Vec<Action>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThemePalette {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub background: Option<Background>,
	#[serde(default)]
	pub colors: BTreeMap<String, String>,
	#[serde(default)]
	pub backdrop: Option<[String; 2]>,
}

/// Image settings for the package's single embedded static background.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Background {
	pub opacity: u8,
	pub fit: BackgroundFit,
	pub target: BackgroundTarget,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub sections: Option<SectionOpacity>,
}

impl Default for Background {
	fn default() -> Self {
		Self {
			opacity: 25,
			fit: BackgroundFit::Cover,
			target: BackgroundTarget::Window,
			sections: None,
		}
	}
}

/// Surface coverage over one continuous window image; text and controls stay opaque.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SectionOpacity {
	pub top_bar: u8,
	pub server_list: u8,
	pub channel_list: u8,
	pub message_list: u8,
	pub member_list: u8,
	pub composer: u8,
}
impl Default for SectionOpacity {
	fn default() -> Self {
		Self {
			top_bar: 85,
			server_list: 85,
			channel_list: 85,
			message_list: 75,
			member_list: 85,
			composer: 90,
		}
	}
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundFit {
	#[default]
	Cover,
	Contain,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackgroundTarget {
	#[default]
	Window,
	Chat,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Theme {
	#[serde(default)]
	pub light: ThemePalette,
	#[serde(default)]
	pub dark: ThemePalette,
	#[serde(default)]
	pub style: ThemeStyle,
}

/// Native control metrics in logical pixels. Omitted fields inherit the active theme.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ThemeStyle {
	#[serde(skip_serializing_if = "Option::is_none")]
	pub transparency_blur: Option<bool>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub transparency: Option<u8>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub blur: Option<u8>,
	/// Legacy switch: transparency now always covers every surface. Older themes that still
	/// set it keep parsing; the value is ignored and never written back.
	#[serde(skip_serializing)]
	pub transparent_all: Option<bool>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub body_size: Option<u8>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub heading_size: Option<u8>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub button_size: Option<u8>,
	/// Shared icon glyph size baseline in logical pixels; hit regions stay independent.
	#[serde(skip_serializing_if = "Option::is_none")]
	pub icon_size: Option<u8>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub small_size: Option<u8>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub monospace_size: Option<u8>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub item_spacing: Option<[u8; 2]>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub button_padding: Option<[u8; 2]>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub control_height: Option<u8>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub widget_radius: Option<u8>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub window_radius: Option<u8>,
	#[serde(skip_serializing_if = "Option::is_none")]
	pub menu_radius: Option<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Package {
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub background_image: Vec<u8>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub cover_image: Vec<u8>,
	pub manifest: Manifest,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub theme: Option<Theme>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub wasm: Vec<u8>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
	pub api_version: u32,
	pub entries: Vec<CatalogEntry>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogEntry {
	#[serde(default)]
	pub description: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub preview: Option<Preview>,
	pub manifest: Manifest,
	pub release_url: String,
	pub sha256: String,
	pub download_bytes: u64,
	pub source_commit: String,
}

/// A creator-supplied shop image, pinned independently from executable packages.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Preview {
	pub url: String,
	pub sha256: String,
	pub download_bytes: u64,
}

impl Preview {
	pub fn validate(&self) -> Result<(), Error> {
		if !valid_https_url(&self.url)
			|| !valid_hex_len(&self.sha256, 64)
			|| self.download_bytes == 0
			|| self.download_bytes > MAX_PREVIEW_BYTES as u64
		{
			return Err(Error::Invalid);
		}
		Ok(())
	}
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invocation {
	pub action: String,
	#[serde(default)]
	pub selected_message: Option<String>,
	/// IDs of the message whose menu action was chosen; sent with `selected_message`.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub selected_message_ref: Option<Box<SelectedMessageRef>>,
	/// What a `user`, `channel` or `server` menu action was chosen on.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub menu_target: Option<Box<MenuTarget>>,
	#[serde(default)]
	pub composer: Option<String>,
	#[serde(default)]
	pub storage: Option<String>,
	#[serde(default)]
	pub values: BTreeMap<String, String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub message_event: Option<Box<MessageEvent>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub app: Option<Box<AppSnapshot>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub app_event: Option<AppEventKind>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub action_result: Option<ActionResult>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub queries: Option<Box<QuerySnapshot>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub messaging_settings: Option<Box<MessagingSettingsSnapshot>>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub guild_folders: Option<Box<GuildFoldersSnapshot>>,
	/// Milliseconds elapsed since this plugin was enabled for the current session.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub tick_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageEventKind {
	Create,
	Update,
	Delete,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MessageEvent {
	pub kind: MessageEventKind,
	pub channel_id: String,
	pub message_id: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub author_id: Option<String>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub content: Option<String>,
}

/// The message a `message` action was invoked on. These are the IDs the user just clicked,
/// so they are granted with `selected_message`, like the text itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SelectedMessageRef {
	pub channel_id: String,
	pub message_id: String,
	pub author_id: String,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub guild_id: Option<String>,
}

impl SelectedMessageRef {
	/// Checks that every ID is a Discord snowflake.
	pub fn validate(&self) -> Result<(), Error> {
		for id in [&self.channel_id, &self.message_id, &self.author_id]
			.into_iter()
			.chain(self.guild_id.iter())
		{
			app::entity_id(id)?;
		}
		Ok(())
	}
	/// Serialized ID bytes, for invocation size budgets.
	pub fn bytes(&self) -> usize {
		self.channel_id.len()
			+ self.message_id.len()
			+ self.author_id.len()
			+ self.guild_id.as_ref().map_or(0, String::len)
	}
}

/// The item a context-menu action was chosen on. IDs only: the plugin reads anything else
/// through its own data grants.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MenuTarget {
	User {
		user_id: String,
		/// The server the menu was opened in, if any.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		guild_id: Option<String>,
		/// The conversation the menu was opened in, if any.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		channel_id: Option<String>,
	},
	Channel {
		channel_id: String,
		#[serde(default, skip_serializing_if = "Option::is_none")]
		guild_id: Option<String>,
	},
	Server {
		guild_id: String,
	},
	/// Besides IDs, a role carries the name and color shown on the chip that was clicked.
	Role {
		guild_id: String,
		role_id: String,
		/// The member whose role list the menu was opened from, if any.
		#[serde(default, skip_serializing_if = "Option::is_none")]
		user_id: Option<String>,
		name: String,
		/// `0xRRGGBB`; `0` when the role has no color.
		color: u32,
	},
}

/// Discord's role-name limit, in characters.
pub const MAX_ROLE_NAME_CHARS: usize = 100;

impl MenuTarget {
	/// The menu surface whose actions may receive this target.
	pub fn surface(&self) -> Surface {
		match self {
			Self::User { .. } => Surface::User,
			Self::Channel { .. } => Surface::Channel,
			Self::Server { .. } => Surface::Server,
			Self::Role { .. } => Surface::Role,
		}
	}
	/// Every ID the target carries, required ones first.
	fn ids(&self) -> impl Iterator<Item = &String> {
		let (first, second, third) = match self {
			Self::User {
				user_id,
				guild_id,
				channel_id,
			} => (Some(user_id), guild_id.as_ref(), channel_id.as_ref()),
			Self::Channel {
				channel_id,
				guild_id,
			} => (Some(channel_id), guild_id.as_ref(), None),
			Self::Server { guild_id } => (Some(guild_id), None, None),
			Self::Role {
				guild_id,
				role_id,
				user_id,
				..
			} => (Some(guild_id), Some(role_id), user_id.as_ref()),
		};
		first.into_iter().chain(second).chain(third)
	}
	/// Checks the target's IDs and, for a role, that its color is `0xRRGGBB` and its name is at
	/// most `MAX_ROLE_NAME_CHARS` characters without control characters.
	pub fn validate(&self) -> Result<(), Error> {
		self.ids().try_for_each(|id| app::entity_id(id))?;
		if let Self::Role { name, color, .. } = self {
			app::rgb_color(*color)?;
			if name.chars().count() > MAX_ROLE_NAME_CHARS || name.chars().any(char::is_control) {
				return Err(Error::Invalid);
			}
		}
		Ok(())
	}
	/// Serialized ID and name bytes, for invocation size budgets.
	pub fn bytes(&self) -> usize {
		let name = match self {
			Self::Role { name, .. } => name.len(),
			_ => 0,
		};
		self.ids().map(String::len).sum::<usize>() + name
	}
}

impl MessageEvent {
	pub fn validate(&self) -> Result<(), Error> {
		for id in [&self.channel_id, &self.message_id]
			.into_iter()
			.chain(self.author_id.iter())
		{
			app::entity_id(id)?;
		}
		if self
			.content
			.as_ref()
			.is_some_and(|content| content.len() > MAX_EVENT_CONTENT_BYTES)
		{
			return Err(Error::Limit);
		}
		match self.kind {
			MessageEventKind::Create if self.author_id.is_none() || self.content.is_none() => {
				Err(Error::Invalid)
			}
			MessageEventKind::Delete if self.author_id.is_some() || self.content.is_some() => {
				Err(Error::Invalid)
			}
			_ => Ok(()),
		}
	}
}

/// Connection-scoped REST API routing. No credentials or account data are exposed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum ApiProxyConfig {
	#[default]
	Direct,
	Automatic,
	Url {
		url: String,
	},
}
impl<'de> Deserialize<'de> for ApiProxyConfig {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
		enum Wire {
			Direct {},
			Automatic {},
			Url { url: String },
		}
		Ok(match Wire::deserialize(deserializer)? {
			Wire::Direct {} => Self::Direct,
			Wire::Automatic {} => Self::Automatic,
			Wire::Url { url } => Self::Url { url },
		})
	}
}
impl ApiProxyConfig {
	pub fn validate(&self) -> Result<(), Error> {
		if let Self::Url { url } = self {
			if url.contains('@')
				|| url.contains('\\')
				|| url.len() > 2048
				|| url.chars().any(|c| c.is_control() || c.is_whitespace())
			{
				return Err(Error::Invalid);
			}
			let authority = url
				.split_once("://")
				.map(|(_, tail)| tail)
				.ok_or(Error::Invalid)?;
			if authority
				.strip_suffix('/')
				.unwrap_or(authority)
				.contains('/')
			{
				return Err(Error::Invalid);
			}
			let parsed = url::Url::parse(url).map_err(|_| Error::Invalid)?;
			if !matches!(parsed.scheme(), "http" | "https")
				|| parsed.host_str().is_none()
				|| !parsed.username().is_empty()
				|| parsed.password().is_some()
				|| parsed.path() != "/"
				|| parsed.query().is_some()
				|| parsed.fragment().is_some()
			{
				return Err(Error::Invalid);
			}
		}
		Ok(())
	}
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub api_proxy: Option<ApiProxyConfig>,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub rich_presence: Option<RichPresenceUpdate>,
	#[serde(default)]
	pub image_sharing: bool,
	#[serde(default)]
	pub preserve_deleted_messages: bool,
	#[serde(default)]
	pub appearance: Option<Theme>,
	#[serde(default)]
	pub replacement: Option<String>,
	#[serde(default)]
	pub panel: Vec<Element>,
	#[serde(default)]
	pub storage: Option<String>,
	#[serde(default, skip_serializing_if = "Vec::is_empty")]
	pub effects: Vec<HostEffect>,
	/// Replaces the plugin's interface tweaks; absent keeps them. Activation and panel actions
	/// with `interface_tweaks` only.
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub interface_tweaks: Option<Vec<InterfaceTweak>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Element {
	ActivityPreview {
		presence: Box<CustomRichPresence>,
	},
	Text {
		text: String,
	},
	Heading {
		text: String,
	},
	Separator,
	Row {
		children: Vec<Element>,
	},
	Button {
		id: String,
		label: String,
	},
	TextInput {
		id: String,
		label: String,
		value: String,
	},
	Checkbox {
		id: String,
		label: String,
		checked: bool,
	},
	Select {
		id: String,
		label: String,
		options: Vec<String>,
		value: String,
	},
	Slider {
		id: String,
		label: String,
		min: i32,
		max: i32,
		value: i32,
	},
}

pub fn valid_id(value: &str) -> bool {
	value.len() <= 64
		&& value
			.as_bytes()
			.first()
			.is_some_and(u8::is_ascii_alphanumeric)
		&& value
			.bytes()
			.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
		&& !matches!(
			value,
			"con"
				| "prn" | "aux"
				| "nul" | "com1"
				| "com2" | "com3"
				| "com4" | "com5"
				| "com6" | "com7"
				| "com8" | "com9"
				| "lpt1" | "lpt2"
				| "lpt3" | "lpt4"
				| "lpt5" | "lpt6"
				| "lpt7" | "lpt8"
				| "lpt9"
		)
}

fn valid_hex_len(value: &str, expected_len: usize) -> bool {
	value.len() == expected_len && value.bytes().all(|b| b.is_ascii_hexdigit())
}

fn valid_short_label(value: &str) -> bool {
	!value.is_empty() && value.len() <= 128 && !value.chars().any(char::is_control)
}

/// Parses and validates a credential-free, default-port HTTPS URL within the 2 KiB raw budget.
pub(crate) fn parse_https_url(value: &str) -> Option<url::Url> {
	if value.len() > 2048
		|| value
			.chars()
			.any(|c| c.is_control() || c.is_whitespace() || c == '\\')
	{
		return None;
	}
	let (_, rest) = value.split_once("://")?;
	if rest.starts_with('/')
		|| rest
			.split(['/', '?', '#'])
			.next()
			.unwrap_or_default()
			.contains('@')
	{
		return None;
	}
	let parsed = url::Url::parse(value).ok()?;
	// `url` reports the default HTTPS port as `None`, so this also rejects
	// every explicit port except the implicit or explicit 443.
	(parsed.scheme() == "https"
		&& parsed.host_str().is_some()
		&& parsed.username().is_empty()
		&& parsed.password().is_none()
		&& parsed.port().is_none())
	.then_some(parsed)
}

/// Metadata and extension links never carry credentials, control characters or non-default
/// ports, and are opened only through an explicit host action.
pub fn valid_https_url(value: &str) -> bool {
	parse_https_url(value).is_some()
}

impl Manifest {
	/// Whether this manifest declares `capability`.
	pub fn has_capability(&self, capability: Capability) -> bool {
		self.capabilities.contains(&capability)
	}

	/// Returns `Err(Error::Capability)` unless this manifest declares `capability`.
	pub fn require_capability(&self, capability: Capability) -> Result<(), Error> {
		self.has_capability(capability)
			.then_some(())
			.ok_or(Error::Capability)
	}

	/// Looks up an action declared by this manifest by its ID.
	pub fn action(&self, id: &str) -> Option<&Action> {
		self.actions.iter().find(|action| action.id == id)
	}

	/// Whether this manifest declares at least one action on `surface`.
	pub fn has_surface(&self, surface: Surface) -> bool {
		self.actions.iter().any(|action| action.surface == surface)
	}

	/// Checks the manifest's version, identity, source URL, capabilities and actions, including
	/// that each action's surface has the capability it requires.
	pub fn validate(&self) -> Result<(), Error> {
		if self.api_version != API_VERSION {
			return Err(Error::Version);
		}
		if !valid_id(&self.id)
			|| !(valid_https_url(&self.source)
				|| self.kind == ExtensionKind::Theme && self.source.is_empty())
		{
			return Err(Error::Invalid);
		}
		for value in [&self.name, &self.version, &self.author, &self.license] {
			if !valid_short_label(value) {
				return Err(Error::Invalid);
			}
		}
		if self.capabilities.len() > MAX_CAPABILITIES || self.actions.len() > 16 {
			return Err(Error::Limit);
		}
		if self.has_capability(Capability::ApiProxy)
			&& (self.kind != ExtensionKind::Plugin
				|| self
					.capabilities
					.iter()
					.any(|cap| !matches!(cap, Capability::ApiProxy | Capability::Storage))
				|| self
					.actions
					.iter()
					.any(|action| !action.surface.allows_config_output()))
		{
			return Err(Error::Capability);
		}
		let mut capabilities = BTreeSet::new();
		if self.capabilities.iter().any(|c| !capabilities.insert(*c)) {
			return Err(Error::Invalid);
		}
		if capabilities.contains(&Capability::DataEvents)
			&& !capabilities.contains(&Capability::AppEvents)
		{
			return Err(Error::Capability);
		}
		for dependent in [Capability::ActionFeedback, Capability::DataQueries] {
			if capabilities.contains(&dependent)
				&& (!capabilities.contains(&Capability::AppEvents)
					|| !self.has_surface(Surface::AppEvent))
			{
				return Err(Error::Capability);
			}
		}
		let mut ids = BTreeSet::new();
		let mut unique_surfaces = Vec::new();
		for action in &self.actions {
			if !valid_id(&action.id)
				|| !ids.insert(action.id.as_str())
				|| !valid_short_label(&action.label)
			{
				return Err(Error::Invalid);
			}
			if action.surface.is_unique() {
				if unique_surfaces.contains(&action.surface) {
					return Err(Error::Invalid);
				}
				unique_surfaces.push(action.surface);
			}
			if action
				.surface
				.required_capability()
				.is_some_and(|c| !capabilities.contains(&c))
			{
				return Err(Error::Capability);
			}
		}
		if self.kind == ExtensionKind::Theme
			&& (!self.actions.is_empty() || !self.capabilities.is_empty())
		{
			return Err(Error::Invalid);
		}
		if self.kind == ExtensionKind::Plugin && self.actions.is_empty() {
			return Err(Error::Invalid);
		}
		Ok(())
	}
}

pub fn parse_color(value: &str) -> Result<[u8; 4], Error> {
	let hex = value.as_bytes().strip_prefix(b"#").ok_or(Error::Invalid)?;
	if !matches!(hex.len(), 6 | 8) || !hex.iter().all(u8::is_ascii_hexdigit) {
		return Err(Error::Invalid);
	}
	let digit = |b: u8| {
		if b.is_ascii_digit() {
			b - b'0'
		} else {
			b.to_ascii_lowercase() - b'a' + 10
		}
	};
	let mut rgba = [0, 0, 0, 255];
	for (slot, &[hi, lo]) in rgba.iter_mut().zip(hex.as_chunks::<2>().0) {
		*slot = digit(hi) * 16 + digit(lo);
	}
	Ok(rgba)
}

impl ThemeStyle {
	fn overlay(&mut self, other: Self) {
		self.body_size = other.body_size.or(self.body_size);
		self.transparency_blur = other.transparency_blur.or(self.transparency_blur);
		self.transparency = other.transparency.or(self.transparency);
		self.blur = other.blur.or(self.blur);
		self.heading_size = other.heading_size.or(self.heading_size);
		self.button_size = other.button_size.or(self.button_size);
		self.icon_size = other.icon_size.or(self.icon_size);
		self.small_size = other.small_size.or(self.small_size);
		self.monospace_size = other.monospace_size.or(self.monospace_size);
		self.item_spacing = other.item_spacing.or(self.item_spacing);
		self.button_padding = other.button_padding.or(self.button_padding);
		self.control_height = other.control_height.or(self.control_height);
		self.widget_radius = other.widget_radius.or(self.widget_radius);
		self.window_radius = other.window_radius.or(self.window_radius);
		self.menu_radius = other.menu_radius.or(self.menu_radius);
	}

	fn validate(self) -> Result<(), Error> {
		if [self.transparency, self.blur]
			.into_iter()
			.flatten()
			.any(|value| value > 100)
			|| ![
				self.body_size,
				self.button_size,
				self.small_size,
				self.monospace_size,
			]
			.into_iter()
			.flatten()
			.all(|size| (10..=28).contains(&size))
			|| self
				.heading_size
				.is_some_and(|size| !(12..=40).contains(&size))
			|| self
				.icon_size
				.is_some_and(|size| !(16..=24).contains(&size))
			|| self
				.control_height
				.is_some_and(|size| !(24..=56).contains(&size))
			|| self
				.item_spacing
				.is_some_and(|sizes| sizes.into_iter().any(|size| size > 24))
			|| self
				.button_padding
				.is_some_and(|sizes| sizes.into_iter().any(|size| size > 24))
			|| [self.widget_radius, self.window_radius, self.menu_radius]
				.into_iter()
				.flatten()
				.any(|size| size > 24)
		{
			return Err(Error::Invalid);
		}
		Ok(())
	}
}

impl Background {
	fn validate(self) -> Result<(), Error> {
		if self.opacity > 100
			|| self.sections.is_some_and(|s| {
				[
					s.top_bar,
					s.server_list,
					s.channel_list,
					s.message_list,
					s.member_list,
					s.composer,
				]
				.into_iter()
				.any(|opacity| opacity > 100)
			}) {
			return Err(Error::Invalid);
		}
		Ok(())
	}
}

impl Theme {
	/// Apply only explicitly supplied values, preserving the underlying theme's other tokens.
	pub fn overlay(&mut self, other: &Self) {
		for (base, overlay) in [
			(&mut self.light, &other.light),
			(&mut self.dark, &other.dark),
		] {
			base.colors.extend(overlay.colors.clone());
			base.background = overlay.background.or(base.background);
			if overlay.backdrop.is_some() {
				base.backdrop.clone_from(&overlay.backdrop);
			}
		}
		self.style.overlay(other.style);
	}

	pub fn validate(&self) -> Result<(), Error> {
		self.style.validate()?;
		const NAMES: &[&str] = &[
			"base",
			"sidebar",
			"chat",
			"raised",
			"hover",
			"selected",
			"border",
			"text_strong",
			"text",
			"muted",
			"link",
			"accent",
			"accent_text",
			"positive",
			"warning",
			"danger",
			"mention_bg",
			"mention_text",
		];
		for palette in [&self.light, &self.dark] {
			if let Some(background) = palette.background {
				background.validate()?;
			}
			if palette.colors.len() > NAMES.len() {
				return Err(Error::Limit);
			}
			for (name, color) in &palette.colors {
				if !NAMES.contains(&name.as_str()) {
					return Err(Error::Invalid);
				}
				parse_color(color)?;
			}
			if let Some(stops) = &palette.backdrop {
				for color in stops {
					parse_color(color)?;
				}
			}
		}
		Ok(())
	}
}

impl Package {
	pub fn validate(&self) -> Result<(), Error> {
		self.manifest.validate()?;
		if self.background_image.len() > MAX_BACKGROUND_BYTES
			|| self.cover_image.len() > MAX_BACKGROUND_BYTES
		{
			return Err(Error::Limit);
		}
		match self.manifest.kind {
			ExtensionKind::Theme if self.wasm.is_empty() => {
				self.theme.as_ref().ok_or(Error::Invalid)?.validate()
			}
			ExtensionKind::Plugin
				if self.theme.is_none()
					&& self.background_image.is_empty()
					&& self.cover_image.is_empty() =>
			{
				if self.wasm.len() > MAX_MODULE_BYTES {
					return Err(Error::Limit);
				}
				runtime::validate_module(&self.wasm)
			}
			_ => Err(Error::Invalid),
		}
	}
}

pub fn parse_package(bytes: &[u8]) -> Result<Package, Error> {
	if bytes.len() > MAX_PACKAGE_BYTES {
		return Err(Error::Limit);
	}
	let mut package: Package = match serde_json::from_slice(bytes) {
		Ok(pkg) => pkg,
		Err(_) => return compat::parse_external_package(bytes),
	};
	// Creator theme IDs are case-insensitive; storage still uses validated lowercase IDs.
	// Keep plugin identities unchanged, including their action/capability references.
	if package.manifest.kind == ExtensionKind::Theme {
		package.manifest.id.make_ascii_lowercase();
	}
	package.validate()?;
	Ok(package)
}

pub fn parse_catalog(bytes: &[u8]) -> Result<Catalog, Error> {
	if bytes.len() > MAX_CATALOG_BYTES {
		return Err(Error::Limit);
	}
	let catalog: Catalog = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
	if catalog.api_version != API_VERSION {
		return Err(Error::Version);
	}
	if catalog.entries.len() > 1024 {
		return Err(Error::Limit);
	}
	let mut ids = BTreeSet::new();
	for entry in &catalog.entries {
		entry.manifest.validate()?;
		if !valid_https_url(&entry.manifest.source) {
			return Err(Error::Invalid);
		}
		if entry.description.len() > 1024
			|| entry.description.chars().count() > 256
			|| entry.description.chars().any(char::is_control)
		{
			return Err(Error::Invalid);
		}
		if let Some(preview) = &entry.preview {
			preview.validate()?;
		}
		if !ids.insert(entry.manifest.id.as_str())
			|| !valid_https_url(&entry.release_url)
			|| !valid_hex_len(&entry.sha256, 64)
		{
			return Err(Error::Invalid);
		}
		if entry.download_bytes == 0
			|| entry.download_bytes > MAX_PACKAGE_BYTES as u64
			|| !(valid_hex_len(&entry.source_commit, 40) || valid_hex_len(&entry.source_commit, 64))
		{
			return Err(Error::Invalid);
		}
	}
	Ok(catalog)
}

impl Invocation {
	/// Checks the invocation against the plugin's manifest: the action exists, each optional
	/// input is allowed for its surface and granted capability, and every field fits its limit.
	pub fn validate(&self, manifest: &Manifest) -> Result<(), Error> {
		let action = manifest.action(&self.action).ok_or(Error::Invalid)?;
		if let Some(required) = action.surface.required_capability() {
			manifest.require_capability(required)?;
		}
		if let Some(snapshot) = &self.app {
			snapshot.validate(manifest)?;
		}
		if action.surface == Surface::AppEvent {
			if self.selected_message.is_some() || self.composer.is_some() || !self.values.is_empty()
			{
				return Err(Error::Capability);
			}
			self.app_event.ok_or(Error::Invalid)?.validate(manifest)?;
		} else if self.app_event.is_some() {
			return Err(Error::Capability);
		}
		if let Some(result) = &self.action_result {
			if action.surface != Surface::AppEvent || self.app_event != Some(AppEventKind::Context)
			{
				return Err(Error::Capability);
			}
			manifest.require_capability(Capability::ActionFeedback)?;
			result.validate()?;
		}
		if let Some(queries) = &self.queries {
			manifest.require_capability(Capability::DataQueries)?;
			queries.validate()?;
		}
		if let Some(settings) = &self.messaging_settings {
			manifest.require_capability(Capability::MessagingSettings)?;
			settings.validate()?;
		}
		if let Some(folders) = &self.guild_folders {
			manifest.require_capability(Capability::GuildFolders)?;
			folders.validate()?;
		}
		if action.surface == Surface::MessageEvent {
			if self.selected_message.is_some() || self.composer.is_some() || !self.values.is_empty()
			{
				return Err(Error::Capability);
			}
			self.message_event
				.as_ref()
				.ok_or(Error::Invalid)?
				.validate()?;
		} else if self.message_event.is_some() {
			return Err(Error::Capability);
		}
		for (data, capability) in [
			(&self.selected_message, Capability::SelectedMessage),
			(&self.composer, Capability::Composer),
			(&self.storage, Capability::Storage),
		] {
			if let Some(data) = data {
				manifest.require_capability(capability)?;
				if data.len() > MAX_IO_BYTES {
					return Err(Error::Limit);
				}
			}
		}
		// Context-menu actions always name their item, and nothing else receives one.
		match (&self.menu_target, action.surface.is_context_menu()) {
			(Some(target), true) if target.surface() == action.surface => target.validate()?,
			(None, false) => {}
			_ => return Err(Error::Invalid),
		}
		if let Some(reference) = &self.selected_message_ref {
			// The IDs describe the selected text; they never travel without it.
			if self.selected_message.is_none() {
				return Err(Error::Invalid);
			}
			reference.validate()?;
		}
		if self.selected_message.is_some() && action.surface != Surface::Message
			|| self.composer.is_some() && action.surface != Surface::Composer
			|| self.tick_ms.is_some() && action.surface != Surface::Tick
			|| self.tick_ms.is_none() && action.surface == Surface::Tick
		{
			return Err(Error::Capability);
		}
		if action.surface == Surface::Tick
			&& (!self.values.is_empty()
				|| self.message_event.is_some()
				|| self.app.is_some()
				|| self.app_event.is_some()
				|| self.action_result.is_some()
				|| self.queries.is_some()
				|| self.messaging_settings.is_some()
				|| self.guild_folders.is_some())
		{
			return Err(Error::Capability);
		}
		if self.values.len() > MAX_PANEL_ELEMENTS {
			return Err(Error::Limit);
		}
		for (id, value) in &self.values {
			if !valid_id(id) {
				return Err(Error::Invalid);
			}
			if value.len() > 4096 {
				return Err(Error::Limit);
			}
		}
		Ok(())
	}
}

impl Output {
	/// Checks the output against the action's surface and the manifest's capabilities: which
	/// fields that surface may return, each field's limits and that host effects are allowed.
	pub fn validate(&self, manifest: &Manifest, input: &Invocation) -> Result<(), Error> {
		let surface = manifest
			.action(&input.action)
			.ok_or(Error::Invalid)?
			.surface;
		if let Some(tweaks) = &self.interface_tweaks {
			if !surface.allows_config_output() {
				return Err(Error::Capability);
			}
			manifest.require_capability(Capability::InterfaceTweaks)?;
			if tweaks.len() > InterfaceTweak::ALL.len() {
				return Err(Error::Invalid);
			}
			let mut unique = BTreeSet::new();
			if tweaks.iter().any(|tweak| !unique.insert(*tweak)) {
				return Err(Error::Invalid);
			}
		}
		if surface == Surface::Tick
			&& (self.api_proxy.is_some()
				|| self.rich_presence.is_some()
				|| self.image_sharing
				|| self.preserve_deleted_messages
				|| self.replacement.is_some()
				|| !self.panel.is_empty()
				|| self.storage.is_some()
				|| !self.effects.is_empty()
				|| self.interface_tweaks.is_some())
		{
			return Err(Error::Capability);
		}
		if let Some(config) = &self.api_proxy {
			if !surface.allows_config_output() {
				return Err(Error::Capability);
			}
			manifest.require_capability(Capability::ApiProxy)?;
			config.validate()?;
		}
		if let Some(update) = &self.rich_presence {
			if !surface.allows_config_output() {
				return Err(Error::Capability);
			}
			manifest.require_capability(Capability::RichPresence)?;
			if let RichPresenceUpdate::Set { presence } = update {
				presence.validate()?;
			}
		}
		if !self.panel.is_empty() && !surface.allows_panel() {
			return Err(Error::Capability);
		}
		if !self.effects.is_empty() {
			if self.replacement.is_some() || !surface.allows_host_effects() {
				return Err(Error::Capability);
			}
			app::validate_effects(&self.effects, manifest)?;
		}
		if let Some(appearance) = &self.appearance {
			manifest.require_capability(Capability::Appearance)?;
			appearance.validate()?;
		}
		if self.image_sharing {
			if surface != Surface::Activation {
				return Err(Error::Capability);
			}
			manifest.require_capability(Capability::ImageSharing)?;
		}
		if self.preserve_deleted_messages {
			if surface != Surface::Activation {
				return Err(Error::Capability);
			}
			manifest.require_capability(Capability::DeletedMessages)?;
		}
		if self.replacement.is_some() {
			if surface != Surface::Composer || input.composer.is_none() {
				return Err(Error::Capability);
			}
			manifest.require_capability(Capability::Composer)?;
		}
		if self.storage.is_some() {
			manifest.require_capability(Capability::Storage)?;
		}
		if self
			.replacement
			.as_ref()
			.is_some_and(|s| s.len() > MAX_IO_BYTES)
			|| self
				.storage
				.as_ref()
				.is_some_and(|s| s.len() > MAX_STORAGE_BYTES)
		{
			return Err(Error::Limit);
		}
		let mut count = 0;
		let mut ids = BTreeSet::new();
		validate_elements(&self.panel, 0, &mut count, &mut ids, manifest)
	}
}

fn validate_elements<'a>(
	elements: &'a [Element],
	depth: usize,
	count: &mut usize,
	ids: &mut BTreeSet<&'a str>,
	manifest: &Manifest,
) -> Result<(), Error> {
	if depth > 8 || elements.len() > MAX_PANEL_ELEMENTS {
		return Err(Error::Limit);
	}
	for element in elements {
		*count += 1;
		if *count > MAX_PANEL_ELEMENTS {
			return Err(Error::Limit);
		}
		let (id, label) = match element {
			Element::ActivityPreview { presence } => {
				presence.validate()?;
				continue;
			}
			Element::Text { text } => {
				if text.len() > 4096 {
					return Err(Error::Limit);
				}
				continue;
			}
			Element::Heading { text } => {
				if !valid_short_label(text) {
					return Err(Error::Invalid);
				}
				continue;
			}
			Element::Separator => continue,
			Element::Row { children } => {
				validate_elements(children, depth + 1, count, ids, manifest)?;
				continue;
			}
			Element::Button { id, label } => {
				if !manifest
					.action(id)
					.is_some_and(|a| a.surface == Surface::Panel)
				{
					return Err(Error::Invalid);
				}
				(id, label)
			}
			Element::TextInput { id, label, value } => {
				if value.len() > 4096 {
					return Err(Error::Limit);
				}
				(id, label)
			}
			Element::Checkbox { id, label, .. } => (id, label),
			Element::Select {
				id,
				label,
				options,
				value,
			} => {
				if options.len() > 32 {
					return Err(Error::Limit);
				}
				let mut unique = BTreeSet::new();
				if options.is_empty()
					|| !options.contains(value)
					|| options
						.iter()
						.any(|option| !valid_short_label(option) || !unique.insert(option.as_str()))
				{
					return Err(Error::Invalid);
				}
				(id, label)
			}
			Element::Slider {
				id,
				label,
				min,
				max,
				value,
			} => {
				if min >= max || !(*min..=*max).contains(value) {
					return Err(Error::Invalid);
				}
				(id, label)
			}
		};
		if !valid_id(id) || !ids.insert(id.as_str()) || !valid_short_label(label) {
			return Err(Error::Invalid);
		}
	}
	Ok(())
}
