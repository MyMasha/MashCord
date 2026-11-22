use serde::{Deserialize, Serialize};

/// Host-defined interface behavior an activation or panel action may switch on for the whole
/// client. Requires the `interface_tweaks` capability; check `HostInfo::supports_tweak` first.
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
	/// Suppresses outgoing typing indicators so others do not see "is typing...".
	SilentTyping,
	/// Defaults reply mentions off (`@ OFF`) when starting a reply.
	NoReplyMention,
	/// Shows each member's `@username` beside their server nickname in chat headers.
	ShowMeYourName,
	/// Strips common tracking query parameters (`utm_*`, `si`, `fbclid`, `gclid`, etc.)
	/// from links before sending messages.
	ClearUrls,
	/// Displays the server's total and online member count at the top of the channel sidebar.
	MemberCount,
	/// Shows a quick "Mark all read" control at the top of the server rail when unread
	/// channels exist.
	ReadAllNotifications,
}

/// Activation or panel output that sets the plugin's interface tweaks, preserving `Output`
/// struct literals. `None` keeps the current set; `Some` replaces it, and an empty list turns
/// the plugin's tweaks off. List each tweak once; the host keeps a tweak on while any enabled
/// plugin requests it.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct InterfaceTweaksOutput {
	#[serde(flatten)]
	pub output: crate::Output,
	#[serde(default, skip_serializing_if = "Option::is_none")]
	pub interface_tweaks: Option<Vec<InterfaceTweak>>,
}
