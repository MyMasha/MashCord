//! Native Rust registry for Vencord, BetterDiscord, Equicord and official client modules & tweaks.
//! All fields and collections are strictly bounded so persisted settings remain small and safe.
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::collections::BTreeMap;

/// Minimum allowed maximum-volume boost percentage (100% = normal volume).
pub const MIN_VOLUME_BOOSTER_PERCENT: u16 = 100;
/// Default maximum-volume boost percentage when Volume Booster is active.
pub const DEFAULT_VOLUME_BOOSTER_PERCENT: u16 = 200;
/// Hard ceiling for Volume Booster percentage.
pub const MAX_VOLUME_BOOSTER_PERCENT: u16 = 500;
/// Maximum number of client-side text replacement rules.
pub const MAX_TEXT_REPLACE_RULES: usize = 64;
/// Maximum UTF-8 byte length of each find or replacement string.
pub const MAX_TEXT_REPLACE_BYTES: usize = 256;
/// Maximum number of keyword notification patterns.
pub const MAX_KEYWORD_PATTERNS: usize = 64;
/// Maximum UTF-8 byte length of each keyword notification pattern.
pub const MAX_KEYWORD_PATTERN_BYTES: usize = 128;
/// Maximum UTF-8 byte length of the custom timestamp format string.
pub const MAX_TIMESTAMP_FORMAT_BYTES: usize = 64;
/// Default strftime-style format for custom timestamps.
pub const DEFAULT_TIMESTAMP_FORMAT: &str = "%H:%M";
/// Minimum server rail column count.
pub const MIN_SERVER_COLUMNS: u8 = 1;
/// Maximum server rail column count.
pub const MAX_SERVER_COLUMNS: u8 = 4;
/// Default vertical gap between message groups, in logical pixels.
pub const DEFAULT_MESSAGE_GROUP_SPACING_PX: u8 = 16;
/// Maximum vertical gap between message groups, in logical pixels.
pub const MAX_MESSAGE_GROUP_SPACING_PX: u8 = 24;
/// Default and maximum UI color saturation percentage.
pub const MAX_SATURATION_PERCENT: u8 = 100;
/// Maximum UTF-8 byte length of the codeblock highlight theme name.
pub const MAX_CODEBLOCK_THEME_BYTES: usize = 64;
/// Default codeblock highlight theme name.
pub const DEFAULT_CODEBLOCK_THEME: &str = "auto";
/// Maximum number of target user IDs tracked by [`PowerModuleId::VoiceWatcher`].
pub const MAX_VOICE_WATCHER_TARGETS: usize = 32;
/// Minimum valid Discord snowflake digit length for Voice Watcher targets.
pub const MIN_SNOWFLAKE_LEN: usize = 15;
/// Maximum valid Discord snowflake digit length for Voice Watcher targets.
pub const MAX_SNOWFLAKE_LEN: usize = 22;
/// Minimum grouped-leave count required to trigger a Voice Watcher alert.
pub const MIN_VOICE_WATCHER_LEAVES: u8 = 2;
/// Default grouped-leave count required to trigger a Voice Watcher alert.
pub const DEFAULT_VOICE_WATCHER_LEAVES: u8 = 3;
/// Maximum grouped-leave count required to trigger a Voice Watcher alert.
pub const MAX_VOICE_WATCHER_LEAVES: u8 = 20;
/// Minimum rolling detection window in seconds for Voice Watcher.
pub const MIN_VOICE_WATCHER_WINDOW_SECS: u16 = 1;
/// Default rolling detection window in seconds for Voice Watcher.
pub const DEFAULT_VOICE_WATCHER_WINDOW_SECS: u16 = 5;
/// Maximum rolling detection window in seconds for Voice Watcher.
pub const MAX_VOICE_WATCHER_WINDOW_SECS: u16 = 30;
/// Minimum alert cooldown in seconds for Voice Watcher.
pub const MIN_VOICE_WATCHER_COOLDOWN_SECS: u16 = 1;
/// Default alert cooldown in seconds for Voice Watcher.
pub const DEFAULT_VOICE_WATCHER_COOLDOWN_SECS: u16 = 5;
/// Maximum alert cooldown in seconds for Voice Watcher.
pub const MAX_VOICE_WATCHER_COOLDOWN_SECS: u16 = 60;
/// Default target language code for [`PowerModuleId::TranslateInline`].
pub const DEFAULT_TRANSLATE_TARGET_LANG: &str = "fr";
/// Maximum byte length of the Translate Inline target language tag.
pub const MAX_TRANSLATE_LANG_BYTES: usize = 16;
/// Maximum byte length of a custom Translate Inline HTTPS endpoint URL.
pub const MAX_TRANSLATE_ENDPOINT_BYTES: usize = 256;
/// Maximum character length of each [`CustomRpcNativeConfig`] text field.
pub const MAX_CUSTOM_RPC_FIELD_CHARS: usize = 128;
/// Hard cap on serialized JSON size in local storage (64 KiB).
pub const MAX_SERIALIZED_BYTES: usize = 64 * 1024;

/// Ecosystem origin badge shown beside each native module.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleOrigin {
	Vencord,
	BetterDiscord,
	Equicord,
	Official,
}

impl ModuleOrigin {
	pub const fn label(self) -> &'static str {
		match self {
			Self::Vencord => "Vencord",
			Self::BetterDiscord => "BetterDiscord",
			Self::Equicord => "Equicord",
			Self::Official => "Discord",
		}
	}
}

/// Functional grouping used by the Settings > Modules & Tweaks catalog.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ModuleCategory {
	Messaging,
	Appearance,
	Privacy,
	Navigation,
	Voice,
	Social,
	Media,
	Inspection,
}

impl ModuleCategory {
	pub const ALL: &'static [Self] = &[
		Self::Messaging,
		Self::Appearance,
		Self::Privacy,
		Self::Navigation,
		Self::Voice,
		Self::Social,
		Self::Media,
		Self::Inspection,
	];

	pub const fn label(self) -> &'static str {
		match self {
			Self::Messaging => "Messaging",
			Self::Appearance => "Appearance",
			Self::Privacy => "Privacy",
			Self::Navigation => "Navigation",
			Self::Voice => "Voice",
			Self::Social => "Social",
			Self::Media => "Media",
			Self::Inspection => "Inspection",
		}
	}
}

macro_rules! define_power_modules {
	(
		$(
			$variant:ident => {
				key: $key:literal,
				origin: $origin:ident,
				category: $category:ident,
				name: $name:literal,
				description: $description:literal,
				default: $default:literal,
			}
		),* $(,)?
	) => {
		/// Stable identifier for every native Rust module & tweak in MashCord.
		#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
		pub enum PowerModuleId {
			$( $variant, )*
		}

		impl PowerModuleId {
			/// Every registered native module in stable display order.
			pub const ALL: &'static [Self] = &[
				$( Self::$variant, )*
			];

			/// Stable `snake_case` persistence key.
			pub const fn key(self) -> &'static str {
				match self {
					$( Self::$variant => $key, )*
				}
			}

			/// Resolves a stable `snake_case` persistence key back to its module ID.
			pub fn from_key(key: &str) -> Option<Self> {
				match key {
					$( $key => Some(Self::$variant), )*
					_ => None,
				}
			}

			/// Source ecosystem tag for this module.
			pub const fn origin(self) -> ModuleOrigin {
				match self {
					$( Self::$variant => ModuleOrigin::$origin, )*
				}
			}

			/// Settings category grouping for this module.
			pub const fn category(self) -> ModuleCategory {
				match self {
					$( Self::$variant => ModuleCategory::$category, )*
				}
			}

			/// Human-readable display name.
			pub const fn name(self) -> &'static str {
				match self {
					$( Self::$variant => $name, )*
				}
			}

			/// Concise explanation of what the native module does.
			pub const fn description(self) -> &'static str {
				match self {
					$( Self::$variant => $description, )*
				}
			}

			/// Whether this module is switched on in a fresh configuration.
			pub const fn default_enabled(self) -> bool {
				match self {
					$( Self::$variant => $default, )*
				}
			}
		}
	};
}

define_power_modules! {
	// Immediate Native InterfaceTweak replacements (8; NoBlockedMessages is already in Chat/Reading)
	NoTypingAnimation => {
		key: "no_typing_animation",
		origin: Vencord,
		category: Appearance,
		name: "No Typing Animation",
		description: "Show still dots in typing indicators instead of bouncing animation.",
		default: false,
	},
	NoProfileThemes => {
		key: "no_profile_themes",
		origin: Vencord,
		category: Appearance,
		name: "No Profile Themes",
		description: "Render user profiles with MashCord's palette instead of custom profile themes.",
		default: false,
	},
	AlwaysExpandRoles => {
		key: "always_expand_roles",
		origin: Vencord,
		category: Appearance,
		name: "Always Expand Roles",
		description: "Display every role on member profiles instead of collapsing into a +N chip.",
		default: false,
	},
	NoPendingCount => {
		key: "no_pending_count",
		origin: Vencord,
		category: Navigation,
		name: "No Pending Count",
		description: "Hide pending friend and message request counters on Home and tabs.",
		default: false,
	},
	OnePingPerDM => {
		key: "one_ping_per_dm",
		origin: Vencord,
		category: Privacy,
		name: "One Ping Per DM",
		description: "Notify only once per unread direct or group conversation until it is read.",
		default: false,
	},
	BiggerStreamPreview => {
		key: "bigger_stream_preview",
		origin: Vencord,
		category: Media,
		name: "Bigger Stream Preview",
		description: "Double the live stream hover preview size up to the preview's native resolution.",
		default: false,
	},
	DoubleClickReplyEdit => {
		key: "double_click_reply_edit",
		origin: Vencord,
		category: Messaging,
		name: "Double-Click Reply / Edit",
		description: "Double-click blank space on a message to edit your own or reply to others.",
		default: false,
	},
	HideProfileNotes => {
		key: "hide_profile_notes",
		origin: Equicord,
		category: Privacy,
		name: "Hide Profile Notes",
		description: "Omit private user notes from profile cards while keeping editing in the user menu.",
		default: false,
	},

	// Privacy & Automation
	SilentTyping => {
		key: "silent_typing",
		origin: Vencord,
		category: Privacy,
		name: "Silent Typing",
		description: "Prevent MashCord from broadcasting typing indicators while you compose messages.",
		default: false,
	},
	ClearUrls => {
		key: "clear_urls",
		origin: Vencord,
		category: Privacy,
		name: "Clear URLs",
		description: "Strip tracking query parameters from outgoing links automatically.",
		default: false,
	},
	AnonymiseFileNames => {
		key: "anonymise_file_names",
		origin: Vencord,
		category: Privacy,
		name: "Anonymise File Names",
		description: "Replace uploaded attachment file names with randomized names while preserving extensions.",
		default: false,
	},
	BlurNsfw => {
		key: "blur_nsfw",
		origin: Vencord,
		category: Privacy,
		name: "Blur NSFW Media",
		description: "Blur images and previews in age-restricted channels until hovered or clicked.",
		default: false,
	},
	HideMedia => {
		key: "hide_media",
		origin: BetterDiscord,
		category: Privacy,
		name: "Hide Media",
		description: "Collapse inline images, videos and embeds behind an on-demand toggle.",
		default: false,
	},
	DisableCameras => {
		key: "disable_cameras",
		origin: Equicord,
		category: Privacy,
		name: "Disable Cameras",
		description: "Disable camera capture and prevent accidental video activation in calls.",
		default: false,
	},
	DisableCallIdle => {
		key: "disable_call_idle",
		origin: Vencord,
		category: Privacy,
		name: "Disable Call Idle",
		description: "Keep active voice calls from automatically disconnecting due to idle timeout.",
		default: false,
	},
	AutoDndWhilePlaying => {
		key: "auto_dnd_while_playing",
		origin: Equicord,
		category: Privacy,
		name: "Auto DND While Playing",
		description: "Automatically switch status to Do Not Disturb while a detected game is running.",
		default: false,
	},
	StreamerMode => {
		key: "streamer_mode",
		origin: Official,
		category: Privacy,
		name: "Streamer Mode",
		description: "Mask personal details, invites and sensitive notifications while sharing your screen.",
		default: false,
	},
	StreamerModeOnStream => {
		key: "streamer_mode_on_stream",
		origin: Vencord,
		category: Privacy,
		name: "Streamer Mode on Stream",
		description: "Enable Streamer Mode automatically whenever you start a Discord screen share.",
		default: false,
	},
	MentionEveryoneWarning => {
		key: "mention_everyone_warning",
		origin: BetterDiscord,
		category: Privacy,
		name: "Mention Everyone Warning",
		description: "Ask for confirmation before sending messages containing @everyone or @here.",
		default: false,
	},
	ReducedMotion => {
		key: "reduced_motion",
		origin: Official,
		category: Appearance,
		name: "Reduced Motion",
		description: "Minimize transitions, hover animations and decorative motion across the UI.",
		default: false,
	},
	DeveloperMode => {
		key: "developer_mode",
		origin: Official,
		category: Inspection,
		name: "Developer Mode",
		description: "Show Copy ID actions and technical metadata in user, channel and message menus.",
		default: true,
	},

	// Messaging & Composer
	MessageLogger => {
		key: "message_logger",
		origin: Vencord,
		category: Messaging,
		name: "Message Logger",
		description: "Retain deleted messages and edit history in memory during the current session.",
		default: false,
	},
	MessageLoggerPersist => {
		key: "message_logger_persist",
		origin: Equicord,
		category: Messaging,
		name: "Persistent Message Logger",
		description: "Keep bounded message edit and deletion records across restarts in local storage.",
		default: false,
	},
	SilentMessageToggle => {
		key: "silent_message_toggle",
		origin: Vencord,
		category: Messaging,
		name: "Silent Message Toggle",
		description: "Add a composer toggle to send messages with @silent notification suppression.",
		default: false,
	},
	PermanentCharCounter => {
		key: "permanent_char_counter",
		origin: BetterDiscord,
		category: Messaging,
		name: "Permanent Character Counter",
		description: "Always display the current message character count inside the composer.",
		default: false,
	},
	SplitLargeMessages => {
		key: "split_large_messages",
		origin: BetterDiscord,
		category: Messaging,
		name: "Split Large Messages",
		description: "Split messages exceeding the character limit into sequential chunks on send.",
		default: false,
	},
	MessageBurst => {
		key: "message_burst",
		origin: Equicord,
		category: Messaging,
		name: "Message Burst",
		description: "Group rapid consecutive messages from the same author more tightly in chat.",
		default: false,
	},
	AutoUnindent => {
		key: "auto_unindent",
		origin: BetterDiscord,
		category: Messaging,
		name: "Auto Unindent",
		description: "Strip shared leading indentation from fenced code blocks before sending.",
		default: false,
	},
	TextReplace => {
		key: "text_replace",
		origin: Vencord,
		category: Messaging,
		name: "Text Replace",
		description: "Apply bounded client-side find-and-replace rules to outgoing messages.",
		default: false,
	},
	PreviewMessage => {
		key: "preview_message",
		origin: Vencord,
		category: Messaging,
		name: "Preview Message",
		description: "Preview formatted Markdown, mentions and embeds before sending your draft.",
		default: false,
	},
	NoReplyMention => {
		key: "no_reply_mention",
		origin: Vencord,
		category: Messaging,
		name: "No Reply Mention",
		description: "Turn off reply ping mentions by default when replying to another user.",
		default: false,
	},
	QuickReply => {
		key: "quick_reply",
		origin: Vencord,
		category: Messaging,
		name: "Quick Reply",
		description: "Cycle through recent messages to reply using Ctrl+Up and Ctrl+Down.",
		default: false,
	},
	NoDeleteSafety => {
		key: "no_delete_safety",
		origin: Equicord,
		category: Messaging,
		name: "Skip Delete Confirmation",
		description: "Delete messages immediately without requiring Shift or a confirmation modal.",
		default: false,
	},
	QuickMention => {
		key: "quick_mention",
		origin: Vencord,
		category: Messaging,
		name: "Quick Mention",
		description: "Add a one-click mention action to the message hover toolbar.",
		default: false,
	},
	ReplyTimestamp => {
		key: "reply_timestamp",
		origin: Vencord,
		category: Messaging,
		name: "Reply Timestamp",
		description: "Show the referenced message's timestamp inside reply headers.",
		default: false,
	},
	PinIcon => {
		key: "pin_icon",
		origin: Equicord,
		category: Messaging,
		name: "Pin Icon Indicator",
		description: "Mark pinned messages directly in the timeline with a compact pin badge.",
		default: false,
	},
	ShowAllMessageButtons => {
		key: "show_all_message_buttons",
		origin: Vencord,
		category: Messaging,
		name: "Show All Message Buttons",
		description: "Display extended message actions in the hover bar without holding Shift.",
		default: false,
	},
	RevealAllSpoilers => {
		key: "reveal_all_spoilers",
		origin: Vencord,
		category: Messaging,
		name: "Reveal All Spoilers",
		description: "Ctrl-click any spoiler to reveal all spoilers in the same message at once.",
		default: false,
	},
	MessageLatency => {
		key: "message_latency",
		origin: Vencord,
		category: Messaging,
		name: "Message Latency",
		description: "Flag messages that arrived with noticeable gateway or delivery delay.",
		default: false,
	},
	UnsuppressEmbeds => {
		key: "unsuppress_embeds",
		origin: Vencord,
		category: Messaging,
		name: "Unsuppress Embeds",
		description: "Add a context-menu action to restore suppressed embeds on messages.",
		default: false,
	},
	KeywordNotify => {
		key: "keyword_notify",
		origin: Vencord,
		category: Messaging,
		name: "Keyword Notify",
		description: "Highlight and alert on incoming messages matching your custom keyword list.",
		default: false,
	},
	TranslateInline => {
		key: "translate_inline",
		origin: Vencord,
		category: Messaging,
		name: "Translate Inline",
		description: "Offer inline message translation actions inside the timeline toolbar.",
		default: false,
	},
	MessageLinkEmbeds => {
		key: "message_link_embeds",
		origin: Vencord,
		category: Messaging,
		name: "Message Link Embeds",
		description: "Render Discord message links as inline quote cards when the message is cached.",
		default: false,
	},

	// Appearance & Modes
	MinimalMode => {
		key: "minimal_mode",
		origin: BetterDiscord,
		category: Appearance,
		name: "Minimal Mode",
		description: "Tighten chrome padding, message spacing and visual clutter for dense reading.",
		default: false,
	},
	VoiceMode => {
		key: "voice_mode",
		origin: BetterDiscord,
		category: Appearance,
		name: "Voice Focus Mode",
		description: "Prioritize the active voice stage and hide non-essential navigation chrome.",
		default: false,
	},
	ServerColumns => {
		key: "server_columns",
		origin: BetterDiscord,
		category: Appearance,
		name: "Server Columns",
		description: "Arrange the server rail into multiple columns for large guild lists.",
		default: false,
	},
	RoleDot => {
		key: "role_dot",
		origin: Official,
		category: Appearance,
		name: "Role Color Dot",
		description: "Show a colored role dot beside usernames instead of tinting author names.",
		default: false,
	},
	BetterRoleDot => {
		key: "better_role_dot",
		origin: Vencord,
		category: Appearance,
		name: "Better Role Dot",
		description: "Show both the colored role dot and tinted username, with click-to-copy color.",
		default: false,
	},
	RoleColorEverywhere => {
		key: "role_color_everywhere",
		origin: Vencord,
		category: Appearance,
		name: "Role Color Everywhere",
		description: "Apply highest role colors in mentions, voice participants and typing bars.",
		default: false,
	},
	ShowMeYourName => {
		key: "show_me_your_name",
		origin: Vencord,
		category: Appearance,
		name: "Show Me Your Name",
		description: "Display usernames alongside nicknames and display names in chat headers.",
		default: false,
	},
	MentionAvatars => {
		key: "mention_avatars",
		origin: Vencord,
		category: Appearance,
		name: "Mention Avatars",
		description: "Render a small inline avatar beside @user mentions inside messages.",
		default: false,
	},
	UserMessagesPronouns => {
		key: "user_messages_pronouns",
		origin: Vencord,
		category: Appearance,
		name: "Pronouns in Chat",
		description: "Show cached member pronouns beside author names in the message timeline.",
		default: false,
	},
	ShowBadgesInChat => {
		key: "show_badges_in_chat",
		origin: Equicord,
		category: Appearance,
		name: "Show Badges in Chat",
		description: "Display Discord profile badges next to author headers in messages.",
		default: false,
	},
	StaffTag => {
		key: "staff_tag",
		origin: BetterDiscord,
		category: Appearance,
		name: "Staff & Admin Tag",
		description: "Show OWNER, ADMIN and MOD role tags next to privileged server members.",
		default: false,
	},
	StatusEverywhere => {
		key: "status_everywhere",
		origin: BetterDiscord,
		category: Appearance,
		name: "Status Everywhere",
		description: "Overlay online presence dots on message author avatars in chat.",
		default: false,
	},
	PlatformIndicators => {
		key: "platform_indicators",
		origin: Vencord,
		category: Appearance,
		name: "Platform Indicators",
		description: "Show desktop, mobile and web client icons alongside member presence.",
		default: false,
	},
	IrcColors => {
		key: "irc_colors",
		origin: BetterDiscord,
		category: Appearance,
		name: "IRC Name Colors",
		description: "Assign deterministic readable colors to authors who have no role color.",
		default: false,
	},
	BannersEverywhere => {
		key: "banners_everywhere",
		origin: Vencord,
		category: Appearance,
		name: "Banners Everywhere",
		description: "Subtly tint member list rows using each member's profile banner.",
		default: false,
	},
	ForceOwnerCrown => {
		key: "force_owner_crown",
		origin: Vencord,
		category: Appearance,
		name: "Force Owner Crown",
		description: "Always display the server owner crown even when hoist admin roles exist.",
		default: false,
	},
	ShowTimeoutDuration => {
		key: "show_timeout_duration",
		origin: Vencord,
		category: Appearance,
		name: "Show Timeout Duration",
		description: "Display remaining communication timeout duration beside timed-out members.",
		default: false,
	},
	TypingIndicatorChannels => {
		key: "typing_indicator_channels",
		origin: Vencord,
		category: Appearance,
		name: "Channel Typing Indicators",
		description: "Show live typing dots on inactive channels and DMs in the sidebar.",
		default: false,
	},
	ColoredTyping => {
		key: "colored_typing",
		origin: Equicord,
		category: Appearance,
		name: "Colored Typing Names",
		description: "Color typist names in the typing bar using their top server role color.",
		default: false,
	},
	ClanTagsInChat => {
		key: "clan_tags_in_chat",
		origin: Equicord,
		category: Appearance,
		name: "Clan Tags in Chat",
		description: "Show primary guild clan tags next to authors across timeline and replies.",
		default: false,
	},
	AlwaysAnimate => {
		key: "always_animate",
		origin: Vencord,
		category: Appearance,
		name: "Always Animate",
		description: "Keep animated avatars, icons and banners playing without hovering.",
		default: false,
	},
	ShikiLineNumbers => {
		key: "shiki_line_numbers",
		origin: Vencord,
		category: Appearance,
		name: "Codeblock Line Numbers",
		description: "Display line numbers, language label and theme styling on code blocks.",
		default: false,
	},
	CustomTimestamps => {
		key: "custom_timestamps",
		origin: Vencord,
		category: Appearance,
		name: "Custom Timestamps",
		description: "Format message timestamps using your custom strftime pattern.",
		default: false,
	},

	// Navigation & Organization
	ChannelTabs => {
		key: "channel_tabs",
		origin: BetterDiscord,
		category: Navigation,
		name: "Channel Tabs",
		description: "Keep a browser-like bar of open channel tabs and bookmarks across servers.",
		default: false,
	},
	BetterFolders => {
		key: "better_folders",
		origin: Vencord,
		category: Navigation,
		name: "Better Folders",
		description: "Auto-close other guild folders and display nested folder views cleanly.",
		default: false,
	},
	ReadAllNotificationsButton => {
		key: "read_all_notifications_button",
		origin: Vencord,
		category: Navigation,
		name: "Read All Notifications",
		description: "Add a quick button above the server rail to mark unread channels as read.",
		default: false,
	},
	UnreadBadgesRedux => {
		key: "unread_badges_redux",
		origin: Equicord,
		category: Navigation,
		name: "Unread Badges Redux",
		description: "Show numeric unread message counters on channels, servers and folders.",
		default: false,
	},
	ServerListIndicators => {
		key: "server_list_indicators",
		origin: Vencord,
		category: Navigation,
		name: "Server List Indicators",
		description: "Display online friends count and joined server total above the server rail.",
		default: false,
	},
	KeepCurrentChannel => {
		key: "keep_current_channel",
		origin: Vencord,
		category: Navigation,
		name: "Keep Current Channel",
		description: "Restore the last viewed channel after switching back or reconnecting.",
		default: false,
	},
	JumpToTop => {
		key: "jump_to_top",
		origin: Equicord,
		category: Navigation,
		name: "Jump to Top",
		description: "Add a quick action to jump straight to the earliest loaded message.",
		default: false,
	},
	ServerSearch => {
		key: "server_search",
		origin: Equicord,
		category: Navigation,
		name: "Server Search",
		description: "Add an inline filter button on the server rail to search joined guilds.",
		default: false,
	},
	DualChat => {
		key: "dual_chat",
		origin: Equicord,
		category: Navigation,
		name: "Dual Chat Split View",
		description: "Pin a secondary conversation side-by-side next to the active channel.",
		default: false,
	},

	// Inspection & Social
	ViewRaw => {
		key: "view_raw",
		origin: Vencord,
		category: Inspection,
		name: "View Raw",
		description: "Inspect raw Markdown content and structured JSON for any message.",
		default: false,
	},
	PermissionsViewer => {
		key: "permissions_viewer",
		origin: Vencord,
		category: Inspection,
		name: "Permissions Viewer",
		description: "Inspect computed channel and guild permissions for roles and members.",
		default: false,
	},
	ServerInfo => {
		key: "server_info",
		origin: Vencord,
		category: Inspection,
		name: "Server Info Modal",
		description: "Open a detailed server summary with IDs, creation date, boosts and counts.",
		default: false,
	},
	DetailedServerTooltips => {
		key: "detailed_server_tooltips",
		origin: BetterDiscord,
		category: Inspection,
		name: "Detailed Server Tooltips",
		description: "Show member counts, online totals and mute state inside server rail tooltips.",
		default: false,
	},
	FullMemberCount => {
		key: "full_member_count",
		origin: Vencord,
		category: Inspection,
		name: "Full Member Count",
		description: "Display online and total member counts in the server header and member list.",
		default: false,
	},
	CreationDate => {
		key: "creation_date",
		origin: BetterDiscord,
		category: Inspection,
		name: "Account Creation Date",
		description: "Decode snowflake IDs to display exact account and server creation dates.",
		default: false,
	},
	MutualGroupDms => {
		key: "mutual_group_dms",
		origin: Vencord,
		category: Social,
		name: "Mutual Group DMs",
		description: "List shared group DM conversations in user profile modals.",
		default: false,
	},
	RelationshipNotifier => {
		key: "relationship_notifier",
		origin: Vencord,
		category: Social,
		name: "Relationship Notifier",
		description: "Alert when a friend removes you or you are removed from a guild or group.",
		default: false,
	},
	AlwaysExpandProfiles => {
		key: "always_expand_profiles",
		origin: Vencord,
		category: Social,
		name: "Always Expand Profiles",
		description: "Open the full user profile modal directly instead of the compact popout.",
		default: false,
	},
	FriendNotifications => {
		key: "friend_notifications",
		origin: BetterDiscord,
		category: Social,
		name: "Friend Notifications",
		description: "Notify when selected friends come online, go idle or change status.",
		default: false,
	},
	StreamNotifications => {
		key: "stream_notifications",
		origin: Equicord,
		category: Social,
		name: "Stream Notifications",
		description: "Notify when friends start streaming in a shared voice channel.",
		default: false,
	},
	LastMessageDate => {
		key: "last_message_date",
		origin: BetterDiscord,
		category: Social,
		name: "Last Message Date",
		description: "Show the last observed message timestamp for a user in their profile card.",
		default: false,
	},
	MutualServersInTooltip => {
		key: "mutual_servers_in_tooltip",
		origin: Equicord,
		category: Social,
		name: "Mutual Servers in Tooltip",
		description: "List shared servers when hovering over a user's avatar or name.",
		default: false,
	},

	// Voice, Media & Power-User
	OpenStreamsInPopout => {
		key: "open_streams_in_popout",
		origin: Equicord,
		category: Voice,
		name: "Open Streams in Popout",
		description: "Open watched live streams in a dedicated popout view by default.",
		default: false,
	},
	VolumeBooster => {
		key: "volume_booster",
		origin: Vencord,
		category: Voice,
		name: "Volume Booster",
		description: "Raise per-user voice volume sliders above 200% up to your configured ceiling.",
		default: false,
	},
	VoiceChatDoubleClick => {
		key: "voice_chat_double_click",
		origin: Vencord,
		category: Voice,
		name: "Voice Chat Double-Click",
		description: "Require a double-click to join voice channels so single clicks open text chat.",
		default: false,
	},
	VoiceChannelLog => {
		key: "voice_channel_log",
		origin: Equicord,
		category: Voice,
		name: "Voice Channel Log",
		description: "Show bounded join, leave and move events inside the voice channel log.",
		default: false,
	},
	WhosWatching => {
		key: "whos_watching",
		origin: Equicord,
		category: Voice,
		name: "Who's Watching",
		description: "Display which voice participants are currently watching your live stream.",
		default: false,
	},
	FullVcPfp => {
		key: "full_vc_pfp",
		origin: Vencord,
		category: Voice,
		name: "Full Voice Tile Avatars",
		description: "Fill voice stage participant tiles with crisp high-resolution avatars.",
		default: false,
	},
	GameActivityToggle => {
		key: "game_activity_toggle",
		origin: Vencord,
		category: Social,
		name: "Game Activity Toggle",
		description: "Add a quick button in the user area to toggle game activity sharing.",
		default: false,
	},
	SpotifyControls => {
		key: "spotify_controls",
		origin: Vencord,
		category: Media,
		name: "Media / Spotify Controls",
		description: "Show compact now-playing transport controls above the account panel.",
		default: false,
	},
	ImageZoom => {
		key: "image_zoom",
		origin: Vencord,
		category: Media,
		name: "Image Zoom Lens",
		description: "Hold click on images to open a magnifying loupe with scroll-wheel zoom.",
		default: false,
	},
	NoMosaic => {
		key: "no_mosaic",
		origin: Vencord,
		category: Media,
		name: "No Media Mosaic",
		description: "Display multi-image attachments stacked individually instead of cropped grids.",
		default: false,
	},
	ViewIcons => {
		key: "view_icons",
		origin: Vencord,
		category: Media,
		name: "View Icons & Banners",
		description: "Open full-resolution avatars, server icons and banners from context menus.",
		default: false,
	},
	MediaPlaybackSpeed => {
		key: "media_playback_speed",
		origin: Vencord,
		category: Media,
		name: "Media Playback Speed",
		description: "Add playback rate controls (0.25x to 2x) to inline video and audio players.",
		default: false,
	},
	BetterAudioPlayer => {
		key: "better_audio_player",
		origin: Equicord,
		category: Media,
		name: "Better Audio Player",
		description: "Enhance inline audio attachments with waveform preview and fine scrubbing.",
		default: false,
	},
	WhoReacted => {
		key: "who_reacted",
		origin: Vencord,
		category: Social,
		name: "Who Reacted",
		description: "Show avatars of reacting users inline beside compact reaction chips.",
		default: false,
	},
	FakeNitroExtended => {
		key: "fake_nitro_extended",
		origin: Vencord,
		category: Media,
		name: "Fake Nitro Extended",
		description: "Send external custom emoji and stickers as bounded CDN media links.",
		default: false,
	},
	CustomRpcNative => {
		key: "custom_rpc_native",
		origin: Vencord,
		category: Social,
		name: "Native Custom RPC",
		description: "Configure a custom Rich Presence activity natively without external IPC.",
		default: false,
	},
	VoiceWatcher => {
		key: "voice_watcher",
		origin: Official,
		category: Voice,
		name: "Voice Watcher",
		description: "Continuously monitor target users' voice channel, capture occupant and joiner IDs, and raise a SPAM DETECTED alert on grouped leaves.",
		default: false,
	},
	FollowUser => {
		key: "follow_user",
		origin: Equicord,
		category: Voice,
		name: "Follow User",
		description: "Automatically follow a selected user when they join or switch voice channels.",
		default: false,
	},
	CallTimer => {
		key: "call_timer",
		origin: Vencord,
		category: Voice,
		name: "Call Timer",
		description: "Display a live elapsed duration timer for the active voice call.",
		default: false,
	},
	UserVoiceShow => {
		key: "user_voice_show",
		origin: Vencord,
		category: Voice,
		name: "User Voice Show",
		description: "Show an inline voice indicator beside users who are currently in a voice channel.",
		default: false,
	},
	VoiceJoinLeaveNotify => {
		key: "voice_join_leave_notify",
		origin: Equicord,
		category: Voice,
		name: "Voice Join/Leave Notify",
		description: "Trigger lightweight alerts when users join or leave watched voice channels.",
		default: false,
	},
	ShowHiddenChannels => {
		key: "show_hidden_channels",
		origin: BetterDiscord,
		category: Navigation,
		name: "Show Hidden Channels",
		description: "Display permission-hidden channels in the sidebar with read-only metadata details.",
		default: false,
	},
	PinDms => {
		key: "pin_dms",
		origin: Vencord,
		category: Navigation,
		name: "Pin DMs",
		description: "Pin favorite direct messages and group conversations to the top of Home.",
		default: false,
	},
	CopyUserUrl => {
		key: "copy_user_url",
		origin: Vencord,
		category: Inspection,
		name: "Copy User URL",
		description: "Add a context-menu action to copy a user's Discord profile URL.",
		default: false,
	},
	SendTimestamps => {
		key: "send_timestamps",
		origin: Vencord,
		category: Messaging,
		name: "Send Timestamps",
		description: "Insert Discord dynamic timestamp tags directly from the message composer.",
		default: false,
	},
	NormalizeMessageLinks => {
		key: "normalize_message_links",
		origin: Vencord,
		category: Messaging,
		name: "Normalize Message Links",
		description: "Strip canary and ptb subdomains from copied or sent Discord message links.",
		default: false,
	},
	CopyFileContents => {
		key: "copy_file_contents",
		origin: Vencord,
		category: Media,
		name: "Copy File Contents",
		description: "Add a one-click action to copy text attachment contents to the clipboard.",
		default: false,
	},
	ReverseImageSearch => {
		key: "reverse_image_search",
		origin: Vencord,
		category: Media,
		name: "Reverse Image Search",
		description: "Open reverse image search lookups from image attachment context menus.",
		default: false,
	},
}

impl Serialize for PowerModuleId {
	fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
		serializer.serialize_str(self.key())
	}
}

impl<'de> Deserialize<'de> for PowerModuleId {
	fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		struct IdVisitor;
		impl serde::de::Visitor<'_> for IdVisitor {
			type Value = PowerModuleId;
			fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
				f.write_str("a snake_case PowerModuleId key")
			}
			fn visit_str<E: serde::de::Error>(self, value: &str) -> Result<Self::Value, E> {
				PowerModuleId::from_key(value)
					.ok_or_else(|| E::unknown_variant(value, &["known PowerModuleId"]))
			}
		}
		deserializer.deserialize_str(IdVisitor)
	}
}

fn deserialize_toggles<'de, D: Deserializer<'de>>(
	deserializer: D,
) -> Result<BTreeMap<PowerModuleId, bool>, D::Error> {
	struct TogglesVisitor;
	impl<'de> serde::de::Visitor<'de> for TogglesVisitor {
		type Value = BTreeMap<PowerModuleId, bool>;
		fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
			f.write_str("a map of power module keys to booleans")
		}
		fn visit_map<A: serde::de::MapAccess<'de>>(
			self,
			mut map: A,
		) -> Result<Self::Value, A::Error> {
			let mut toggles = BTreeMap::new();
			let max_entries = PowerModuleId::ALL.len().saturating_mul(2);
			let mut seen = 0usize;
			while let Some((key, value)) = map.next_entry::<String, bool>()? {
				seen += 1;
				if seen > max_entries {
					return Err(serde::de::Error::custom("too many power module entries"));
				}
				if let Some(id) = PowerModuleId::from_key(&key) {
					toggles.insert(id, value);
				}
			}
			Ok(toggles)
		}
	}
	deserializer.deserialize_map(TogglesVisitor)
}

fn truncate_utf8(value: &mut String, max_bytes: usize) {
	if value.len() > max_bytes {
		let end = value.floor_char_boundary(max_bytes);
		value.truncate(end);
	}
}

fn truncate_chars(value: &mut String, max_chars: usize) {
	if let Some((end, _)) = value.char_indices().nth(max_chars) {
		value.truncate(end);
	}
}

/// Configuration for [`PowerModuleId::VoiceWatcher`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceWatcherConfig {
	/// Target Discord user snowflake IDs to monitor continuously (max 32 unique IDs).
	pub target_user_ids: Vec<String>,
	/// Minimum grouped leaves inside `window_secs` required to raise a `SPAM DETECTED` alert.
	pub min_leaves: u8,
	/// Rolling detection window in seconds (`1..=30`).
	pub window_secs: u16,
	/// Minimum cooldown in seconds between consecutive alerts (`1..=60`).
	pub cooldown_secs: u16,
	/// Play an alert sound when a grouped-leave burst is detected.
	pub play_sound: bool,
	/// Show an OS desktop notification when a grouped-leave burst is detected.
	pub os_notification: bool,
	/// Count a watched target leaving the channel toward the grouped-leave threshold.
	pub include_target_leave: bool,
}

impl Default for VoiceWatcherConfig {
	fn default() -> Self {
		Self {
			target_user_ids: Vec::new(),
			min_leaves: DEFAULT_VOICE_WATCHER_LEAVES,
			window_secs: DEFAULT_VOICE_WATCHER_WINDOW_SECS,
			cooldown_secs: DEFAULT_VOICE_WATCHER_COOLDOWN_SECS,
			play_sound: true,
			os_notification: true,
			include_target_leave: false,
		}
	}
}

impl VoiceWatcherConfig {
	/// Checks whether `value` is a syntactically valid Discord snowflake (15..=22 ASCII digits).
	pub fn is_valid_snowflake(value: &str) -> bool {
		(MIN_SNOWFLAKE_LEN..=MAX_SNOWFLAKE_LEN).contains(&value.len())
			&& value.bytes().all(|byte| byte.is_ascii_digit())
	}

	/// Adds a target user snowflake ID if valid, not duplicated, and below [`MAX_VOICE_WATCHER_TARGETS`].
	pub fn add_target(&mut self, raw: &str) -> bool {
		let trimmed = raw.trim();
		if !Self::is_valid_snowflake(trimmed)
			|| self.target_user_ids.len() >= MAX_VOICE_WATCHER_TARGETS
			|| self
				.target_user_ids
				.iter()
				.any(|existing| existing == trimmed)
		{
			return false;
		}
		self.target_user_ids.push(trimmed.to_owned());
		true
	}

	/// Removes a target user snowflake ID, returning whether an entry was removed.
	pub fn remove_target(&mut self, raw: &str) -> bool {
		let trimmed = raw.trim();
		let before = self.target_user_ids.len();
		self.target_user_ids.retain(|existing| existing != trimmed);
		self.target_user_ids.len() != before
	}

	/// Filters invalid or duplicate target IDs, enforces the 32-target cap, and clamps timers/thresholds.
	pub fn sanitize(&mut self) {
		let mut cleaned =
			Vec::with_capacity(self.target_user_ids.len().min(MAX_VOICE_WATCHER_TARGETS));
		for raw in self.target_user_ids.drain(..) {
			let trimmed = raw.trim();
			if Self::is_valid_snowflake(trimmed)
				&& cleaned.len() < MAX_VOICE_WATCHER_TARGETS
				&& !cleaned.iter().any(|existing: &String| existing == trimmed)
			{
				cleaned.push(trimmed.to_owned());
			}
		}
		self.target_user_ids = cleaned;
		self.min_leaves = self
			.min_leaves
			.clamp(MIN_VOICE_WATCHER_LEAVES, MAX_VOICE_WATCHER_LEAVES);
		self.window_secs = self
			.window_secs
			.clamp(MIN_VOICE_WATCHER_WINDOW_SECS, MAX_VOICE_WATCHER_WINDOW_SECS);
		self.cooldown_secs = self.cooldown_secs.clamp(
			MIN_VOICE_WATCHER_COOLDOWN_SECS,
			MAX_VOICE_WATCHER_COOLDOWN_SECS,
		);
	}

	/// Checks whether all Voice Watcher bounds and target IDs are valid without mutating.
	pub fn is_valid(&self) -> bool {
		if self.target_user_ids.len() > MAX_VOICE_WATCHER_TARGETS
			|| !(MIN_VOICE_WATCHER_LEAVES..=MAX_VOICE_WATCHER_LEAVES).contains(&self.min_leaves)
			|| !(MIN_VOICE_WATCHER_WINDOW_SECS..=MAX_VOICE_WATCHER_WINDOW_SECS)
				.contains(&self.window_secs)
			|| !(MIN_VOICE_WATCHER_COOLDOWN_SECS..=MAX_VOICE_WATCHER_COOLDOWN_SECS)
				.contains(&self.cooldown_secs)
		{
			return false;
		}
		for (index, id) in self.target_user_ids.iter().enumerate() {
			if !Self::is_valid_snowflake(id)
				|| self.target_user_ids[..index].iter().any(|prev| prev == id)
			{
				return false;
			}
		}
		true
	}

	/// Approximate heap footprint in bytes, for bounded worker queue accounting.
	pub fn heap_bytes(&self) -> usize {
		self.target_user_ids.capacity() * size_of::<String>()
			+ self
				.target_user_ids
				.iter()
				.map(String::capacity)
				.sum::<usize>()
	}
}

/// Configuration for [`PowerModuleId::TranslateInline`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct TranslateInlineConfig {
	/// Target language tag (trimmed lowercase ASCII alpha/hyphen, max 16 bytes).
	pub target_lang: String,
	/// Optional custom `https://` translation endpoint (empty uses the built-in public fallback).
	pub endpoint_url: String,
}

impl Default for TranslateInlineConfig {
	fn default() -> Self {
		Self {
			target_lang: DEFAULT_TRANSLATE_TARGET_LANG.to_owned(),
			endpoint_url: String::new(),
		}
	}
}

impl TranslateInlineConfig {
	/// Checks whether `url` is either empty (built-in fallback) or a bounded `https://` URL.
	pub fn is_valid_endpoint_url(url: &str) -> bool {
		if url.is_empty() {
			return true;
		}
		if url.len() > MAX_TRANSLATE_ENDPOINT_BYTES
			|| url
				.bytes()
				.any(|byte| byte.is_ascii_whitespace() || byte.is_ascii_control())
		{
			return false;
		}
		let Some(rest) = url.strip_prefix("https://") else {
			return false;
		};
		let host = rest.split(['/', '?', '#']).next().unwrap_or("");
		!host.is_empty() && !host.starts_with(':') && !host.starts_with('.')
	}

	/// Normalizes `target_lang` and clears invalid or non-HTTPS `endpoint_url` values.
	pub fn sanitize(&mut self) {
		let mut lang: String = self
			.target_lang
			.trim()
			.bytes()
			.filter(|byte| byte.is_ascii_alphabetic() || *byte == b'-')
			.map(|byte| char::from(byte.to_ascii_lowercase()))
			.take(MAX_TRANSLATE_LANG_BYTES)
			.collect();
		lang = lang.trim_matches('-').to_owned();
		if lang.is_empty() {
			lang = DEFAULT_TRANSLATE_TARGET_LANG.to_owned();
		}
		self.target_lang = lang;

		let trimmed_url = self.endpoint_url.trim();
		if Self::is_valid_endpoint_url(trimmed_url) {
			if trimmed_url.len() != self.endpoint_url.len() {
				self.endpoint_url = trimmed_url.to_owned();
			}
		} else {
			self.endpoint_url.clear();
		}
	}

	/// Checks whether `target_lang` and `endpoint_url` satisfy all bounds without mutating.
	pub fn is_valid(&self) -> bool {
		!self.target_lang.is_empty()
			&& self.target_lang.len() <= MAX_TRANSLATE_LANG_BYTES
			&& self
				.target_lang
				.bytes()
				.all(|byte| byte.is_ascii_lowercase() || byte == b'-')
			&& Self::is_valid_endpoint_url(&self.endpoint_url)
	}

	/// Approximate heap footprint in bytes, for bounded worker queue accounting.
	pub fn heap_bytes(&self) -> usize {
		self.target_lang.capacity() + self.endpoint_url.capacity()
	}
}

/// Configuration for [`PowerModuleId::CustomRpcNative`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct CustomRpcNativeConfig {
	/// Activity application name (max 128 chars).
	pub app_name: String,
	/// Primary activity details line (max 128 chars).
	pub details: String,
	/// Secondary activity state line (max 128 chars).
	pub state: String,
}

impl CustomRpcNativeConfig {
	/// Truncates each Rich Presence field to [`MAX_CUSTOM_RPC_FIELD_CHARS`] characters.
	pub fn sanitize(&mut self) {
		truncate_chars(&mut self.app_name, MAX_CUSTOM_RPC_FIELD_CHARS);
		truncate_chars(&mut self.details, MAX_CUSTOM_RPC_FIELD_CHARS);
		truncate_chars(&mut self.state, MAX_CUSTOM_RPC_FIELD_CHARS);
	}

	/// Checks whether every field stays within [`MAX_CUSTOM_RPC_FIELD_CHARS`] characters.
	pub fn is_valid(&self) -> bool {
		self.app_name.chars().count() <= MAX_CUSTOM_RPC_FIELD_CHARS
			&& self.details.chars().count() <= MAX_CUSTOM_RPC_FIELD_CHARS
			&& self.state.chars().count() <= MAX_CUSTOM_RPC_FIELD_CHARS
	}

	/// Approximate heap footprint in bytes, for bounded worker queue accounting.
	pub fn heap_bytes(&self) -> usize {
		self.app_name.capacity() + self.details.capacity() + self.state.capacity()
	}
}

/// Device-local native Modules & Tweaks configuration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerModulesConfig {
	/// Explicit overrides keyed by [`PowerModuleId`]; omitted keys use [`PowerModuleId::default_enabled`].
	#[serde(deserialize_with = "deserialize_toggles")]
	pub toggles: BTreeMap<PowerModuleId, bool>,
	/// Maximum per-user voice boost percentage when [`PowerModuleId::VolumeBooster`] is enabled.
	pub volume_booster_max_percent: u16,
	/// Outgoing message `(find, replace)` rules for [`PowerModuleId::TextReplace`].
	pub text_replace_rules: Vec<(String, String)>,
	/// Case-insensitive alert patterns for [`PowerModuleId::KeywordNotify`].
	pub keyword_notify_patterns: Vec<String>,
	/// Custom strftime-style format for [`PowerModuleId::CustomTimestamps`].
	pub custom_timestamp_format: String,
	/// Number of guild rail columns for [`PowerModuleId::ServerColumns`].
	pub server_columns: u8,
	/// Vertical gap between message groups in logical pixels.
	pub message_group_spacing_px: u8,
	/// Global UI accent/surface saturation percentage.
	pub saturation_percent: u8,
	/// Codeblock highlight theme identifier for [`PowerModuleId::ShikiLineNumbers`].
	pub codeblock_theme: String,
	/// Continuous voice-channel watcher settings for [`PowerModuleId::VoiceWatcher`].
	pub voice_watcher: VoiceWatcherConfig,
	/// Inline message translation settings for [`PowerModuleId::TranslateInline`].
	pub translate_inline: TranslateInlineConfig,
	/// Native Rich Presence settings for [`PowerModuleId::CustomRpcNative`].
	pub custom_rpc_native: CustomRpcNativeConfig,
}

impl Default for PowerModulesConfig {
	fn default() -> Self {
		Self {
			toggles: BTreeMap::new(),
			volume_booster_max_percent: DEFAULT_VOLUME_BOOSTER_PERCENT,
			text_replace_rules: Vec::new(),
			keyword_notify_patterns: Vec::new(),
			custom_timestamp_format: DEFAULT_TIMESTAMP_FORMAT.to_owned(),
			server_columns: MIN_SERVER_COLUMNS,
			message_group_spacing_px: DEFAULT_MESSAGE_GROUP_SPACING_PX,
			saturation_percent: MAX_SATURATION_PERCENT,
			codeblock_theme: DEFAULT_CODEBLOCK_THEME.to_owned(),
			voice_watcher: VoiceWatcherConfig::default(),
			translate_inline: TranslateInlineConfig::default(),
			custom_rpc_native: CustomRpcNativeConfig::default(),
		}
	}
}

impl PowerModulesConfig {
	/// Whether `id` is currently enabled.
	pub fn is_enabled(&self, id: PowerModuleId) -> bool {
		self.toggles
			.get(&id)
			.copied()
			.unwrap_or_else(|| id.default_enabled())
	}

	/// Sets whether `id` is enabled, keeping the map canonical by omitting default values.
	pub fn set_enabled(&mut self, id: PowerModuleId, enabled: bool) {
		if enabled == id.default_enabled() {
			self.toggles.remove(&id);
		} else {
			self.toggles.insert(id, enabled);
		}
	}

	/// Number of currently enabled modules across the registry.
	pub fn enabled_count(&self) -> usize {
		PowerModuleId::ALL
			.iter()
			.filter(|&&id| self.is_enabled(id))
			.count()
	}

	/// Restores every toggle and module parameter to its default value.
	pub fn reset_all(&mut self) {
		*self = Self::default();
	}

	/// Clamps every numeric setting, truncates oversized strings on UTF-8 boundaries,
	/// bounds collection lengths, and prunes redundant default-valued toggles.
	pub fn sanitize(&mut self) {
		self.toggles
			.retain(|&id, &mut enabled| enabled != id.default_enabled());
		self.volume_booster_max_percent = self
			.volume_booster_max_percent
			.clamp(MIN_VOLUME_BOOSTER_PERCENT, MAX_VOLUME_BOOSTER_PERCENT);
		self.text_replace_rules.truncate(MAX_TEXT_REPLACE_RULES);
		for (find, replace) in &mut self.text_replace_rules {
			truncate_utf8(find, MAX_TEXT_REPLACE_BYTES);
			truncate_utf8(replace, MAX_TEXT_REPLACE_BYTES);
		}
		self.text_replace_rules.retain(|(find, _)| !find.is_empty());
		self.keyword_notify_patterns.truncate(MAX_KEYWORD_PATTERNS);
		for pattern in &mut self.keyword_notify_patterns {
			truncate_utf8(pattern, MAX_KEYWORD_PATTERN_BYTES);
		}
		self.keyword_notify_patterns
			.retain(|pattern| !pattern.is_empty());
		truncate_utf8(
			&mut self.custom_timestamp_format,
			MAX_TIMESTAMP_FORMAT_BYTES,
		);
		if self.custom_timestamp_format.is_empty() {
			self.custom_timestamp_format = DEFAULT_TIMESTAMP_FORMAT.to_owned();
		}
		self.server_columns = self
			.server_columns
			.clamp(MIN_SERVER_COLUMNS, MAX_SERVER_COLUMNS);
		self.message_group_spacing_px = self
			.message_group_spacing_px
			.min(MAX_MESSAGE_GROUP_SPACING_PX);
		self.saturation_percent = self.saturation_percent.min(MAX_SATURATION_PERCENT);
		truncate_utf8(&mut self.codeblock_theme, MAX_CODEBLOCK_THEME_BYTES);
		if self.codeblock_theme.is_empty() {
			self.codeblock_theme = DEFAULT_CODEBLOCK_THEME.to_owned();
		}
		self.voice_watcher.sanitize();
		self.translate_inline.sanitize();
		self.custom_rpc_native.sanitize();
	}

	/// Checks whether all bounds are currently satisfied without mutating.
	pub fn is_valid(&self) -> bool {
		(MIN_VOLUME_BOOSTER_PERCENT..=MAX_VOLUME_BOOSTER_PERCENT)
			.contains(&self.volume_booster_max_percent)
			&& self.text_replace_rules.len() <= MAX_TEXT_REPLACE_RULES
			&& self.text_replace_rules.iter().all(|(find, replace)| {
				!find.is_empty()
					&& find.len() <= MAX_TEXT_REPLACE_BYTES
					&& replace.len() <= MAX_TEXT_REPLACE_BYTES
			}) && self.keyword_notify_patterns.len() <= MAX_KEYWORD_PATTERNS
			&& self
				.keyword_notify_patterns
				.iter()
				.all(|pattern| !pattern.is_empty() && pattern.len() <= MAX_KEYWORD_PATTERN_BYTES)
			&& !self.custom_timestamp_format.is_empty()
			&& self.custom_timestamp_format.len() <= MAX_TIMESTAMP_FORMAT_BYTES
			&& (MIN_SERVER_COLUMNS..=MAX_SERVER_COLUMNS).contains(&self.server_columns)
			&& self.message_group_spacing_px <= MAX_MESSAGE_GROUP_SPACING_PX
			&& self.saturation_percent <= MAX_SATURATION_PERCENT
			&& !self.codeblock_theme.is_empty()
			&& self.codeblock_theme.len() <= MAX_CODEBLOCK_THEME_BYTES
			&& self.voice_watcher.is_valid()
			&& self.translate_inline.is_valid()
			&& self.custom_rpc_native.is_valid()
	}

	/// Approximate heap footprint in bytes, for bounded worker queue accounting.
	pub fn heap_bytes(&self) -> usize {
		self.toggles.len() * (size_of::<PowerModuleId>() + size_of::<bool>() + 24)
			+ self.text_replace_rules.capacity() * size_of::<(String, String)>()
			+ self
				.text_replace_rules
				.iter()
				.map(|(find, replace)| find.capacity() + replace.capacity())
				.sum::<usize>()
			+ self.keyword_notify_patterns.capacity() * size_of::<String>()
			+ self
				.keyword_notify_patterns
				.iter()
				.map(String::capacity)
				.sum::<usize>()
			+ self.custom_timestamp_format.capacity()
			+ self.codeblock_theme.capacity()
			+ self.voice_watcher.heap_bytes()
			+ self.translate_inline.heap_bytes()
			+ self.custom_rpc_native.heap_bytes()
	}
}

/// Pure-Rust case-insensitive substring and wildcard (`*`, `?`) matcher for `KeywordNotify`.
/// Uses bounded iterative matching (no regex engine, no recursion, no backtracking blow-up).
pub fn keyword_matches<'a>(text: &str, patterns: &'a [String]) -> Option<&'a str> {
	if text.is_empty() || patterns.is_empty() {
		return None;
	}
	let text_lower: Vec<char> = text.chars().flat_map(char::to_lowercase).collect();
	for pattern in patterns.iter().take(MAX_KEYWORD_PATTERNS) {
		let trimmed = pattern.trim();
		if trimmed.is_empty() || trimmed.len() > MAX_KEYWORD_PATTERN_BYTES {
			continue;
		}
		let pat_lower: Vec<char> = trimmed.chars().flat_map(char::to_lowercase).collect();
		if pat_lower.is_empty() {
			continue;
		}
		let matched = if pat_lower.iter().any(|&c| c == '*' || c == '?') {
			wildcard_contains(&text_lower, &pat_lower)
		} else {
			slice_contains(&text_lower, &pat_lower)
		};
		if matched {
			return Some(pattern.as_str());
		}
	}
	None
}

fn slice_contains(haystack: &[char], needle: &[char]) -> bool {
	if needle.is_empty() || needle.len() > haystack.len() {
		return false;
	}
	haystack
		.windows(needle.len())
		.any(|window| window == needle)
}

/// Iterative two-pointer wildcard matcher with implicit substring semantics (`*pattern*`).
/// `*` matches zero or more characters; `?` matches any single character.
fn wildcard_contains(text: &[char], pattern: &[char]) -> bool {
	let mut full = Vec::with_capacity(pattern.len() + 2);
	if pattern.first() != Some(&'*') {
		full.push('*');
	}
	for &ch in pattern {
		if ch == '*' && full.last() == Some(&'*') {
			continue;
		}
		full.push(ch);
	}
	if full.last() != Some(&'*') {
		full.push('*');
	}
	if full.iter().all(|&c| c == '*') {
		return false;
	}

	let (mut ti, mut pi) = (0usize, 0usize);
	let mut star_pi: Option<usize> = None;
	let mut star_ti = 0usize;

	while ti < text.len() {
		if pi < full.len() && (full[pi] == '?' || full[pi] == text[ti]) {
			ti += 1;
			pi += 1;
		} else if pi < full.len() && full[pi] == '*' {
			star_pi = Some(pi);
			star_ti = ti;
			pi += 1;
		} else if let Some(sp) = star_pi {
			star_ti += 1;
			ti = star_ti;
			pi = sp + 1;
		} else {
			return false;
		}
	}
	while pi < full.len() && full[pi] == '*' {
		pi += 1;
	}
	pi == full.len()
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde::de::value::{Error as DeError, StrDeserializer};
	use std::collections::BTreeSet;

	#[test]
	fn every_module_has_unique_snake_case_key_and_round_trips() {
		let mut seen_keys = BTreeSet::new();
		let mut seen_ids = BTreeSet::new();
		for &id in PowerModuleId::ALL {
			let key = id.key();
			assert!(
				seen_ids.insert(id),
				"duplicate PowerModuleId in ALL: {id:?}"
			);
			assert!(
				seen_keys.insert(key),
				"duplicate persistence key {key:?} for {id:?}"
			);
			assert!(
				!key.is_empty()
					&& key
						.bytes()
						.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
				"key {key:?} must be lowercase snake_case"
			);
			assert_eq!(PowerModuleId::from_key(key), Some(id));
			let parsed = PowerModuleId::deserialize(StrDeserializer::<DeError>::new(key)).unwrap();
			assert_eq!(parsed, id);
			assert!(!id.name().is_empty());
			assert!(!id.description().is_empty());
		}
		assert!(PowerModuleId::from_key("unknown_future_module").is_none());
		// Ensure all 8 categories and all 4 origins are represented.
		for &category in ModuleCategory::ALL {
			assert!(
				PowerModuleId::ALL
					.iter()
					.any(|id| id.category() == category),
				"category {category:?} has no registered modules"
			);
		}
		for origin in [
			ModuleOrigin::Vencord,
			ModuleOrigin::BetterDiscord,
			ModuleOrigin::Equicord,
			ModuleOrigin::Official,
		] {
			assert!(
				PowerModuleId::ALL.iter().any(|id| id.origin() == origin),
				"origin {origin:?} has no registered modules"
			);
		}
	}

	#[test]
	fn sanitize_clamps_bounds_and_preserves_utf8_boundaries() {
		let mut config = PowerModulesConfig {
			toggles: [
				(PowerModuleId::AlwaysExpandRoles, true),
				(PowerModuleId::NoProfileThemes, false),
			]
			.into_iter()
			.collect(),
			volume_booster_max_percent: 999,
			text_replace_rules: (0..100)
				.map(|index| {
					if index == 0 {
						(String::new(), "dropped".into())
					} else {
						("é".repeat(200), "🚀".repeat(100))
					}
				})
				.collect(),
			keyword_notify_patterns: (0..100)
				.map(|index| {
					if index == 0 {
						String::new()
					} else {
						"あ".repeat(80)
					}
				})
				.collect(),
			custom_timestamp_format: "é".repeat(50),
			server_columns: 99,
			message_group_spacing_px: 200,
			saturation_percent: 250,
			codeblock_theme: String::new(),
			voice_watcher: VoiceWatcherConfig::default(),
			translate_inline: TranslateInlineConfig::default(),
			custom_rpc_native: CustomRpcNativeConfig::default(),
		};

		assert!(!config.is_valid());
		config.sanitize();
		assert!(config.is_valid());

		assert_eq!(
			config.volume_booster_max_percent,
			MAX_VOLUME_BOOSTER_PERCENT
		);
		assert_eq!(config.server_columns, MAX_SERVER_COLUMNS);
		assert_eq!(
			config.message_group_spacing_px,
			MAX_MESSAGE_GROUP_SPACING_PX
		);
		assert_eq!(config.saturation_percent, MAX_SATURATION_PERCENT);
		assert!(config.custom_timestamp_format.len() <= MAX_TIMESTAMP_FORMAT_BYTES);
		assert_eq!(config.codeblock_theme, DEFAULT_CODEBLOCK_THEME);
		assert_eq!(config.text_replace_rules.len(), MAX_TEXT_REPLACE_RULES - 1);
		assert!(
			config.text_replace_rules.iter().all(
				|(f, r)| f.len() <= MAX_TEXT_REPLACE_BYTES && r.len() <= MAX_TEXT_REPLACE_BYTES
			)
		);
		assert_eq!(
			config.keyword_notify_patterns.len(),
			MAX_KEYWORD_PATTERNS - 1
		);
		assert!(
			config
				.keyword_notify_patterns
				.iter()
				.all(|p| p.len() <= MAX_KEYWORD_PATTERN_BYTES)
		);
		let default_on = PowerModulesConfig::default().enabled_count();
		assert!(PowerModulesConfig::default().is_enabled(PowerModuleId::DeveloperMode));
		// Default-valued `false` entry was pruned; `true` entry remains.
		assert_eq!(config.toggles.len(), 1);
		assert!(config.is_enabled(PowerModuleId::AlwaysExpandRoles));
		assert!(!config.is_enabled(PowerModuleId::NoProfileThemes));
		assert_eq!(config.enabled_count(), default_on + 1);

		// Lower-bound clamping as well.
		config.volume_booster_max_percent = 0;
		config.server_columns = 0;
		config.custom_timestamp_format.clear();
		config.sanitize();
		assert_eq!(
			config.volume_booster_max_percent,
			MIN_VOLUME_BOOSTER_PERCENT
		);
		assert_eq!(config.server_columns, MIN_SERVER_COLUMNS);
		assert_eq!(config.custom_timestamp_format, DEFAULT_TIMESTAMP_FORMAT);

		config.reset_all();
		assert_eq!(config, PowerModulesConfig::default());
		assert_eq!(config.enabled_count(), default_on);
		config.set_enabled(PowerModuleId::DeveloperMode, false);
		assert!(!config.is_enabled(PowerModuleId::DeveloperMode));
		assert_eq!(config.enabled_count(), default_on - 1);
	}

	#[test]
	fn registry_contains_116_modules_including_voice_watcher_pack() {
		assert_eq!(PowerModuleId::ALL.len(), 116);
		assert_eq!(PowerModuleId::VoiceWatcher.origin(), ModuleOrigin::Official);
		assert_eq!(
			PowerModuleId::VoiceWatcher.category(),
			ModuleCategory::Voice
		);
		assert_eq!(PowerModuleId::FollowUser.origin(), ModuleOrigin::Equicord);
		assert_eq!(PowerModuleId::FollowUser.category(), ModuleCategory::Voice);
		assert_eq!(PowerModuleId::CallTimer.origin(), ModuleOrigin::Vencord);
		assert_eq!(PowerModuleId::CallTimer.category(), ModuleCategory::Voice);
		assert_eq!(PowerModuleId::UserVoiceShow.origin(), ModuleOrigin::Vencord);
		assert_eq!(
			PowerModuleId::UserVoiceShow.category(),
			ModuleCategory::Voice
		);
		assert_eq!(
			PowerModuleId::VoiceJoinLeaveNotify.origin(),
			ModuleOrigin::Equicord
		);
		assert_eq!(
			PowerModuleId::VoiceJoinLeaveNotify.category(),
			ModuleCategory::Voice
		);
		assert_eq!(
			PowerModuleId::ShowHiddenChannels.origin(),
			ModuleOrigin::BetterDiscord
		);
		assert_eq!(
			PowerModuleId::ShowHiddenChannels.category(),
			ModuleCategory::Navigation
		);
		assert_eq!(PowerModuleId::PinDms.origin(), ModuleOrigin::Vencord);
		assert_eq!(PowerModuleId::PinDms.category(), ModuleCategory::Navigation);
		assert_eq!(PowerModuleId::CopyUserUrl.origin(), ModuleOrigin::Vencord);
		assert_eq!(
			PowerModuleId::CopyUserUrl.category(),
			ModuleCategory::Inspection
		);
		assert_eq!(
			PowerModuleId::SendTimestamps.origin(),
			ModuleOrigin::Vencord
		);
		assert_eq!(
			PowerModuleId::SendTimestamps.category(),
			ModuleCategory::Messaging
		);
		assert_eq!(
			PowerModuleId::NormalizeMessageLinks.origin(),
			ModuleOrigin::Vencord
		);
		assert_eq!(
			PowerModuleId::NormalizeMessageLinks.category(),
			ModuleCategory::Messaging
		);
		assert_eq!(
			PowerModuleId::CopyFileContents.origin(),
			ModuleOrigin::Vencord
		);
		assert_eq!(
			PowerModuleId::CopyFileContents.category(),
			ModuleCategory::Media
		);
		assert_eq!(
			PowerModuleId::ReverseImageSearch.origin(),
			ModuleOrigin::Vencord
		);
		assert_eq!(
			PowerModuleId::ReverseImageSearch.category(),
			ModuleCategory::Media
		);
	}

	#[test]
	fn new_config_structs_sanitize_validate_and_round_trip() {
		let mut config = PowerModulesConfig {
			voice_watcher: VoiceWatcherConfig {
				target_user_ids: (0..40)
					.map(|index| match index {
						0 => "not-a-snowflake".into(),
						1 => "12345".into(),                   // too short (<15)
						2 => "12345678901234567890123".into(), // too long (>22)
						3 => " 123456789012345678 ".into(),
						4 => "123456789012345678".into(), // duplicate of index 3
						_ => format!("{:018}", 100_000_000_000_000_000u64 + index),
					})
					.collect(),
				min_leaves: 99,
				window_secs: 0,
				cooldown_secs: 120,
				play_sound: false,
				os_notification: true,
				include_target_leave: true,
			},
			translate_inline: TranslateInlineConfig {
				target_lang: "  EN-US!123  ".into(),
				endpoint_url: "http://insecure.example/translate".into(),
			},
			custom_rpc_native: CustomRpcNativeConfig {
				app_name: "é".repeat(160),
				details: "a".repeat(200),
				state: "🦀".repeat(140),
			},
			..PowerModulesConfig::default()
		};
		config.set_enabled(PowerModuleId::VoiceWatcher, true);

		assert!(!config.is_valid());
		config.sanitize();
		assert!(config.is_valid());

		assert_eq!(
			config.voice_watcher.target_user_ids.len(),
			MAX_VOICE_WATCHER_TARGETS
		);
		assert_eq!(
			config.voice_watcher.target_user_ids[0],
			"123456789012345678"
		);
		assert_eq!(config.voice_watcher.min_leaves, MAX_VOICE_WATCHER_LEAVES);
		assert_eq!(
			config.voice_watcher.window_secs,
			MIN_VOICE_WATCHER_WINDOW_SECS
		);
		assert_eq!(
			config.voice_watcher.cooldown_secs,
			MAX_VOICE_WATCHER_COOLDOWN_SECS
		);
		assert!(!config.voice_watcher.play_sound);
		assert!(config.voice_watcher.os_notification);
		assert!(config.voice_watcher.include_target_leave);

		assert_eq!(config.translate_inline.target_lang, "en-us");
		assert_eq!(config.translate_inline.endpoint_url, "");

		assert_eq!(
			config.custom_rpc_native.app_name.chars().count(),
			MAX_CUSTOM_RPC_FIELD_CHARS
		);
		assert_eq!(
			config.custom_rpc_native.details.chars().count(),
			MAX_CUSTOM_RPC_FIELD_CHARS
		);
		assert_eq!(
			config.custom_rpc_native.state.chars().count(),
			MAX_CUSTOM_RPC_FIELD_CHARS
		);

		// Valid HTTPS endpoint survives sanitization and round-trips through JSON.
		config.translate_inline.endpoint_url =
			"  https://libretranslate.example/translate  ".into();
		config.sanitize();
		assert_eq!(
			config.translate_inline.endpoint_url,
			"https://libretranslate.example/translate"
		);
		assert!(config.is_valid());
		assert!(config.heap_bytes() > 0);

		assert!(config.voice_watcher.remove_target("123456789012345678"));
		assert!(!config.voice_watcher.remove_target("123456789012345678"));
		assert!(config.voice_watcher.add_target("123456789012345678"));
		assert!(!config.voice_watcher.add_target("123456789012345678"));
		assert!(!config.voice_watcher.add_target("bad"));
	}

	#[test]
	fn translate_endpoint_and_lang_bounds_are_enforced() {
		let mut config = TranslateInlineConfig {
			target_lang: "----".into(),
			endpoint_url: format!(
				"https://example.com/{}",
				"a".repeat(MAX_TRANSLATE_ENDPOINT_BYTES)
			),
		};
		assert!(!config.is_valid());
		config.sanitize();
		assert_eq!(config.target_lang, DEFAULT_TRANSLATE_TARGET_LANG);
		assert_eq!(config.endpoint_url, "");
		assert!(config.is_valid());

		assert!(!TranslateInlineConfig::is_valid_endpoint_url("https://"));
		assert!(!TranslateInlineConfig::is_valid_endpoint_url(
			"https:///path"
		));
		assert!(!TranslateInlineConfig::is_valid_endpoint_url(
			"https://example.com/with space"
		));
		assert!(TranslateInlineConfig::is_valid_endpoint_url(
			"https://translate.example.org/v1"
		));

		let mut vw = VoiceWatcherConfig {
			min_leaves: 1,
			window_secs: 99,
			cooldown_secs: 0,
			..VoiceWatcherConfig::default()
		};
		assert!(!vw.is_valid());
		vw.sanitize();
		assert_eq!(vw.min_leaves, MIN_VOICE_WATCHER_LEAVES);
		assert_eq!(vw.window_secs, MAX_VOICE_WATCHER_WINDOW_SECS);
		assert_eq!(vw.cooldown_secs, MIN_VOICE_WATCHER_COOLDOWN_SECS);
		assert!(vw.is_valid());
	}

	#[test]
	fn keyword_matcher_handles_case_insensitivity_wildcards_and_bounds() {
		let patterns = vec![
			"deploy".to_owned(),
			"err*404".to_owned(),
			"v1.?".to_owned(),
			"***".to_owned(),
		];
		assert_eq!(
			keyword_matches("Production DEPLOY complete", &patterns),
			Some("deploy")
		);
		assert_eq!(
			keyword_matches("Got error 404 from edge", &patterns),
			Some("err*404")
		);
		assert_eq!(
			keyword_matches("Release v1.9 live", &patterns),
			Some("v1.?")
		);
		assert_eq!(keyword_matches("unrelated chat", &patterns), None);
		assert_eq!(keyword_matches("only stars", &[String::from("***")]), None);
	}
}
