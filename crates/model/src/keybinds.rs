//! Device-local keyboard bindings shared by the settings UI and native host.
use std::collections::BTreeSet;

const MAX_KEY_NAME_BYTES: usize = 24;

pub const PRIMARY: u8 = 1;
pub const SHIFT: u8 = 2;
pub const ALT: u8 = 4;
pub const CTRL: u8 = 8;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct KeyChord {
	/// An egui logical key name, for example `K`, `Slash`, or `ArrowUp`.
	pub key: String,
	/// A bounded bitset of [`PRIMARY`], [`SHIFT`], [`ALT`], and [`CTRL`].
	pub modifiers: u8,
}

impl Default for KeyChord {
	fn default() -> Self {
		Self {
			key: "V".into(),
			modifiers: 0,
		}
	}
}

impl KeyChord {
	pub fn new(key: &str, modifiers: u8) -> Self {
		Self {
			key: key.into(),
			modifiers,
		}
	}

	pub fn is_empty(&self) -> bool {
		self.key.is_empty() && self.modifiers == 0
	}

	pub fn is_valid(&self) -> bool {
		!self.key.is_empty()
			&& self.key.len() <= MAX_KEY_NAME_BYTES
			&& self.key.bytes().all(|byte| byte.is_ascii_alphanumeric())
			&& self.modifiers & !(PRIMARY | SHIFT | ALT | CTRL) == 0
	}
}

/// Mouse buttons a binding may use. Left and right click stay reserved for ordinary pointing.
pub fn is_mouse_button(name: &str) -> bool {
	matches!(name, "MouseMiddle" | "MouseExtra1" | "MouseExtra2")
}

/// Upper bound on user-defined extra bindings, keeping saved preferences small.
pub const MAX_CUSTOM_BINDINGS: usize = 32;

#[derive(
	Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum KeybindAction {
	ShowShortcuts,
	SwitchConversation,
	SearchConversation,
	CloseOverlay,
	NavigateBack,
	NavigateForward,
	PreviousChannel,
	NextChannel,
	PreviousUnreadChannel,
	NextUnreadChannel,
	SendMessage,
	InsertNewLine,
	EditLastMessage,
	Bold,
	Italic,
	Underline,
	Strikethrough,
	InlineCode,
	CodeBlock,
	Spoiler,
	PushToTalk,
	PushToMute,
	ToggleMute,
	ToggleDeafen,
	ToggleStreamerMode,
	ToggleCamera,
	ToggleVoiceInputMode,
	CopyIssueDiagnostics,
}

impl KeybindAction {
	pub const ALL: [Self; 28] = [
		Self::ShowShortcuts,
		Self::SwitchConversation,
		Self::SearchConversation,
		Self::CloseOverlay,
		Self::NavigateBack,
		Self::NavigateForward,
		Self::PreviousChannel,
		Self::NextChannel,
		Self::PreviousUnreadChannel,
		Self::NextUnreadChannel,
		Self::SendMessage,
		Self::InsertNewLine,
		Self::EditLastMessage,
		Self::Bold,
		Self::Italic,
		Self::Underline,
		Self::Strikethrough,
		Self::InlineCode,
		Self::CodeBlock,
		Self::Spoiler,
		Self::PushToTalk,
		Self::PushToMute,
		Self::ToggleMute,
		Self::ToggleDeafen,
		Self::ToggleStreamerMode,
		Self::ToggleCamera,
		Self::ToggleVoiceInputMode,
		Self::CopyIssueDiagnostics,
	];

	pub const fn label(self) -> &'static str {
		match self {
			Self::ShowShortcuts => "Show Keyboard Shortcuts List",
			Self::SwitchConversation => "Switch Conversation",
			Self::SearchConversation => "Search Current Conversation",
			Self::CloseOverlay => "Close Settings or Dialog",
			Self::NavigateBack => "Navigate Back",
			Self::NavigateForward => "Navigate Forward",
			Self::PreviousChannel => "Previous Channel",
			Self::NextChannel => "Next Channel",
			Self::PreviousUnreadChannel => "Previous Unread Channel",
			Self::NextUnreadChannel => "Next Unread Channel",
			Self::SendMessage => "Send Message",
			Self::InsertNewLine => "Insert New Line",
			Self::EditLastMessage => "Edit Last Editable Message",
			Self::Bold => "Bold",
			Self::Italic => "Italic",
			Self::Underline => "Underline",
			Self::Strikethrough => "Strikethrough",
			Self::InlineCode => "Inline Code",
			Self::CodeBlock => "Code Block",
			Self::Spoiler => "Spoiler",
			Self::PushToTalk => "Push to Talk",
			Self::PushToMute => "Push to Mute",
			Self::ToggleMute => "Toggle Mute",
			Self::ToggleDeafen => "Toggle Deafen",
			Self::ToggleStreamerMode => "Toggle Streamer Mode",
			Self::ToggleCamera => "Toggle Camera",
			Self::ToggleVoiceInputMode => "Toggle Voice Activity / Push to Talk",
			Self::CopyIssueDiagnostics => "Copy Issue Diagnostics",
		}
	}

	/// Actions that may stay unassigned by default, stored as an empty key.
	pub const fn is_optional(self) -> bool {
		matches!(
			self,
			Self::PushToMute
				| Self::CopyIssueDiagnostics
				| Self::ToggleStreamerMode
				| Self::ToggleCamera
				| Self::ToggleVoiceInputMode
		)
	}

	pub const fn is_global(self) -> bool {
		matches!(
			self,
			Self::PushToTalk | Self::PushToMute | Self::ToggleMute | Self::ToggleDeafen
		)
	}
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Keybinds {
	pub global_enabled: bool,
	pub show_shortcuts: KeyChord,
	pub switch_conversation: KeyChord,
	pub search_conversation: KeyChord,
	pub close_overlay: KeyChord,
	pub navigate_back: KeyChord,
	pub navigate_forward: KeyChord,
	pub previous_channel: KeyChord,
	pub next_channel: KeyChord,
	pub previous_unread_channel: KeyChord,
	pub next_unread_channel: KeyChord,
	pub send_message: KeyChord,
	pub insert_new_line: KeyChord,
	pub edit_last_message: KeyChord,
	pub bold: KeyChord,
	pub italic: KeyChord,
	pub underline: KeyChord,
	pub strikethrough: KeyChord,
	pub inline_code: KeyChord,
	pub code_block: KeyChord,
	pub spoiler: KeyChord,
	pub push_to_talk: KeyChord,
	/// Unassigned by default, like [`Self::copy_issue_diagnostics`].
	pub push_to_mute: KeyChord,
	pub toggle_mute: KeyChord,
	pub toggle_deafen: KeyChord,
	#[serde(skip_serializing_if = "KeyChord::is_empty")]
	pub toggle_streamer_mode: KeyChord,
	#[serde(skip_serializing_if = "KeyChord::is_empty")]
	pub toggle_camera: KeyChord,
	#[serde(skip_serializing_if = "KeyChord::is_empty")]
	pub toggle_voice_input_mode: KeyChord,
	/// Unassigned by default; the empty key is valid only for optional actions.
	pub copy_issue_diagnostics: KeyChord,
	/// Built-in actions the user explicitly unbound without corrupting their stored default chord.
	#[serde(
		default,
		skip_serializing_if = "BTreeSet::is_empty",
		deserialize_with = "deserialize_unbound"
	)]
	pub unbound: BTreeSet<KeybindAction>,
	/// Extra user-defined bindings for any action; unassigned rows are not saved.
	#[serde(
		default,
		deserialize_with = "deserialize_custom",
		serialize_with = "serialize_custom"
	)]
	pub custom: Vec<CustomBinding>,
}

/// One extra binding on top of the fixed row for [`KeybindAction`].
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CustomBinding {
	pub action: KeybindAction,
	/// The empty key marks a row the user has not recorded yet.
	pub chord: KeyChord,
}

/// Unassigned rows only exist while the user is picking a key, so they never reach the file.
fn serialize_custom<S>(custom: &[CustomBinding], serializer: S) -> Result<S::Ok, S::Error>
where
	S: serde::Serializer,
{
	serializer.collect_seq(
		custom
			.iter()
			.filter(|binding| !binding.chord.key.is_empty()),
	)
}

/// Drops a row naming an action this build does not have instead of failing every preference.
fn deserialize_custom<'de, D>(deserializer: D) -> Result<Vec<CustomBinding>, D::Error>
where
	D: serde::Deserializer<'de>,
{
	#[derive(serde::Deserialize)]
	#[serde(untagged)]
	enum Entry {
		Known(CustomBinding),
		Dropped(serde::de::IgnoredAny),
	}
	let entries = <Vec<Entry> as serde::Deserialize>::deserialize(deserializer)?;
	Ok(entries
		.into_iter()
		.filter_map(|entry| match entry {
			Entry::Known(binding) => Some(binding),
			Entry::Dropped(_) => None,
		})
		.collect())
}

/// Drops unknown action names in `unbound` so downgrading never fails preference loading.
fn deserialize_unbound<'de, D>(deserializer: D) -> Result<BTreeSet<KeybindAction>, D::Error>
where
	D: serde::Deserializer<'de>,
{
	#[derive(serde::Deserialize)]
	#[serde(untagged)]
	enum Entry {
		Known(KeybindAction),
		Dropped(serde::de::IgnoredAny),
	}
	let entries = <Vec<Entry> as serde::Deserialize>::deserialize(deserializer)?;
	Ok(entries
		.into_iter()
		.filter_map(|entry| match entry {
			Entry::Known(action) => Some(action),
			Entry::Dropped(_) => None,
		})
		.collect())
}

impl Default for Keybinds {
	fn default() -> Self {
		Self {
			global_enabled: true,
			show_shortcuts: KeyChord::new("Slash", PRIMARY),
			switch_conversation: KeyChord::new("K", PRIMARY),
			search_conversation: KeyChord::new("F", PRIMARY),
			close_overlay: KeyChord::new("Escape", 0),
			navigate_back: KeyChord::new("ArrowLeft", ALT),
			navigate_forward: KeyChord::new("ArrowRight", ALT),
			previous_channel: KeyChord::new("ArrowUp", ALT),
			next_channel: KeyChord::new("ArrowDown", ALT),
			previous_unread_channel: KeyChord::new("ArrowUp", PRIMARY | SHIFT),
			next_unread_channel: KeyChord::new("ArrowDown", PRIMARY | SHIFT),
			send_message: KeyChord::new("Enter", 0),
			insert_new_line: KeyChord::new("Enter", SHIFT),
			edit_last_message: KeyChord::new("ArrowUp", 0),
			bold: KeyChord::new("B", PRIMARY),
			italic: KeyChord::new("I", PRIMARY),
			underline: KeyChord::new("U", PRIMARY),
			strikethrough: KeyChord::new("X", PRIMARY | SHIFT),
			inline_code: KeyChord::new("E", PRIMARY),
			code_block: KeyChord::new("C", PRIMARY | SHIFT),
			spoiler: KeyChord::new("P", PRIMARY | SHIFT),
			push_to_talk: KeyChord::new("V", 0),
			push_to_mute: KeyChord::new("", 0),
			toggle_mute: KeyChord::new("M", PRIMARY | SHIFT),
			toggle_deafen: KeyChord::new("D", PRIMARY | SHIFT),
			toggle_streamer_mode: KeyChord::new("", 0),
			toggle_camera: KeyChord::new("", 0),
			toggle_voice_input_mode: KeyChord::new("", 0),
			copy_issue_diagnostics: KeyChord::new("", 0),
			unbound: BTreeSet::new(),
			custom: Vec::new(),
		}
	}
}

impl Keybinds {
	pub fn chord(&self, action: KeybindAction) -> &KeyChord {
		match action {
			KeybindAction::ShowShortcuts => &self.show_shortcuts,
			KeybindAction::SwitchConversation => &self.switch_conversation,
			KeybindAction::SearchConversation => &self.search_conversation,
			KeybindAction::CloseOverlay => &self.close_overlay,
			KeybindAction::NavigateBack => &self.navigate_back,
			KeybindAction::NavigateForward => &self.navigate_forward,
			KeybindAction::PreviousChannel => &self.previous_channel,
			KeybindAction::NextChannel => &self.next_channel,
			KeybindAction::PreviousUnreadChannel => &self.previous_unread_channel,
			KeybindAction::NextUnreadChannel => &self.next_unread_channel,
			KeybindAction::SendMessage => &self.send_message,
			KeybindAction::InsertNewLine => &self.insert_new_line,
			KeybindAction::EditLastMessage => &self.edit_last_message,
			KeybindAction::Bold => &self.bold,
			KeybindAction::Italic => &self.italic,
			KeybindAction::Underline => &self.underline,
			KeybindAction::Strikethrough => &self.strikethrough,
			KeybindAction::InlineCode => &self.inline_code,
			KeybindAction::CodeBlock => &self.code_block,
			KeybindAction::Spoiler => &self.spoiler,
			KeybindAction::PushToTalk => &self.push_to_talk,
			KeybindAction::PushToMute => &self.push_to_mute,
			KeybindAction::ToggleMute => &self.toggle_mute,
			KeybindAction::ToggleDeafen => &self.toggle_deafen,
			KeybindAction::ToggleStreamerMode => &self.toggle_streamer_mode,
			KeybindAction::ToggleCamera => &self.toggle_camera,
			KeybindAction::ToggleVoiceInputMode => &self.toggle_voice_input_mode,
			KeybindAction::CopyIssueDiagnostics => &self.copy_issue_diagnostics,
		}
	}

	pub fn chord_mut(&mut self, action: KeybindAction) -> &mut KeyChord {
		match action {
			KeybindAction::ShowShortcuts => &mut self.show_shortcuts,
			KeybindAction::SwitchConversation => &mut self.switch_conversation,
			KeybindAction::SearchConversation => &mut self.search_conversation,
			KeybindAction::CloseOverlay => &mut self.close_overlay,
			KeybindAction::NavigateBack => &mut self.navigate_back,
			KeybindAction::NavigateForward => &mut self.navigate_forward,
			KeybindAction::PreviousChannel => &mut self.previous_channel,
			KeybindAction::NextChannel => &mut self.next_channel,
			KeybindAction::PreviousUnreadChannel => &mut self.previous_unread_channel,
			KeybindAction::NextUnreadChannel => &mut self.next_unread_channel,
			KeybindAction::SendMessage => &mut self.send_message,
			KeybindAction::InsertNewLine => &mut self.insert_new_line,
			KeybindAction::EditLastMessage => &mut self.edit_last_message,
			KeybindAction::Bold => &mut self.bold,
			KeybindAction::Italic => &mut self.italic,
			KeybindAction::Underline => &mut self.underline,
			KeybindAction::Strikethrough => &mut self.strikethrough,
			KeybindAction::InlineCode => &mut self.inline_code,
			KeybindAction::CodeBlock => &mut self.code_block,
			KeybindAction::Spoiler => &mut self.spoiler,
			KeybindAction::PushToTalk => &mut self.push_to_talk,
			KeybindAction::PushToMute => &mut self.push_to_mute,
			KeybindAction::ToggleMute => &mut self.toggle_mute,
			KeybindAction::ToggleDeafen => &mut self.toggle_deafen,
			KeybindAction::ToggleStreamerMode => &mut self.toggle_streamer_mode,
			KeybindAction::ToggleCamera => &mut self.toggle_camera,
			KeybindAction::ToggleVoiceInputMode => &mut self.toggle_voice_input_mode,
			KeybindAction::CopyIssueDiagnostics => &mut self.copy_issue_diagnostics,
		}
	}

	/// Whether a built-in action currently has no active built-in binding.
	pub fn is_unbound(&self, action: KeybindAction) -> bool {
		self.unbound.contains(&action) || !self.chord(action).is_valid()
	}

	/// Returns the active built-in chord for `action`, or `None` when unbound/unassigned.
	pub fn effective_chord(&self, action: KeybindAction) -> Option<&KeyChord> {
		(!self.unbound.contains(&action))
			.then(|| self.chord(action))
			.filter(|chord| chord.is_valid())
	}

	/// Clears/unbinds a single built-in action cleanly without invalidating stored preferences.
	pub fn unbind(&mut self, action: KeybindAction) {
		if action.is_optional() {
			*self.chord_mut(action) = KeyChord::new("", 0);
			self.unbound.remove(&action);
		} else {
			self.unbound.insert(action);
		}
	}

	/// Assigns `chord` to a built-in action and clears any prior unbound override.
	pub fn rebind(&mut self, action: KeybindAction, chord: KeyChord) {
		self.unbound.remove(&action);
		*self.chord_mut(action) = chord;
	}

	/// Restores a built-in action to its factory default chord and clears any unbound override.
	pub fn reset(&mut self, action: KeybindAction) {
		self.unbound.remove(&action);
		*self.chord_mut(action) = Keybinds::default().chord(action).clone();
	}

	/// The built-in chord when assigned, then every custom chord for `action`.
	pub fn chords(&self, action: KeybindAction) -> impl Iterator<Item = &KeyChord> {
		self.effective_chord(action).into_iter().chain(
			self.custom
				.iter()
				.filter(move |binding| binding.action == action)
				.map(|binding| &binding.chord)
				.filter(|chord| chord.is_valid()),
		)
	}

	/// First action already bound to `chord`, ignoring one built-in action and one custom row.
	pub fn conflict(
		&self,
		chord: &KeyChord,
		ignore_builtin: Option<KeybindAction>,
		ignore_custom: Option<usize>,
	) -> Option<KeybindAction> {
		KeybindAction::ALL
			.into_iter()
			.filter(|action| Some(*action) != ignore_builtin)
			.find(|action| self.effective_chord(*action) == Some(chord))
			.or_else(|| {
				self.custom
					.iter()
					.enumerate()
					.find(|(index, binding)| {
						Some(*index) != ignore_custom && binding.chord == *chord
					})
					.map(|(_, binding)| binding.action)
			})
	}

	pub fn is_valid(&self) -> bool {
		KeybindAction::ALL.into_iter().all(|action| {
			let chord = self.chord(action);
			chord.is_valid()
				|| (action.is_optional() && chord.key.is_empty() && chord.modifiers == 0)
		}) && self.unbound.len() <= KeybindAction::ALL.len()
			&& self.custom.len() <= MAX_CUSTOM_BINDINGS
			&& self.custom.iter().all(|binding| {
				// A row the user added but has not recorded yet is not an invalid preference.
				binding.chord.is_valid()
					|| (binding.chord.key.is_empty() && binding.chord.modifiers == 0)
			})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn diagnostics_is_optional_without_relaxing_other_binding_validation() {
		let mut bindings = Keybinds::default();
		assert!(bindings.is_valid());
		assert!(bindings.copy_issue_diagnostics.key.is_empty());
		assert!(!KeybindAction::CopyIssueDiagnostics.is_global());
		assert!(bindings.push_to_mute.key.is_empty());
		assert!(bindings.toggle_streamer_mode.is_empty());
		assert!(bindings.toggle_camera.is_empty());
		assert!(bindings.toggle_voice_input_mode.is_empty());
		bindings.push_to_mute = KeyChord::new("MouseExtra1", 0);
		assert!(bindings.is_valid());
		bindings.copy_issue_diagnostics.modifiers = CTRL;
		assert!(!bindings.is_valid());
		bindings.copy_issue_diagnostics = KeyChord::new("D", CTRL | SHIFT);
		assert!(bindings.is_valid());
		bindings.send_message = KeyChord::new("", 0);
		assert!(!bindings.is_valid());
	}

	#[test]
	fn unbinding_single_builtin_action_suppresses_chords_and_conflicts_until_rebound() {
		let mut bindings = Keybinds::default();
		assert_eq!(
			bindings.effective_chord(KeybindAction::Bold),
			Some(&KeyChord::new("B", PRIMARY))
		);
		bindings.unbind(KeybindAction::Bold);
		assert!(bindings.is_valid());
		assert!(bindings.is_unbound(KeybindAction::Bold));
		assert_eq!(bindings.effective_chord(KeybindAction::Bold), None);
		assert_eq!(bindings.chords(KeybindAction::Bold).count(), 0);
		assert_eq!(
			bindings.conflict(&KeyChord::new("B", PRIMARY), None, None),
			None
		);

		bindings.rebind(
			KeybindAction::ToggleStreamerMode,
			KeyChord::new("B", PRIMARY),
		);
		assert_eq!(
			bindings.effective_chord(KeybindAction::ToggleStreamerMode),
			Some(&KeyChord::new("B", PRIMARY))
		);
		bindings.unbind(KeybindAction::ToggleStreamerMode);
		assert!(bindings.is_unbound(KeybindAction::ToggleStreamerMode));

		bindings.reset(KeybindAction::Bold);
		assert!(!bindings.is_unbound(KeybindAction::Bold));
		assert_eq!(
			bindings.effective_chord(KeybindAction::Bold),
			Some(&KeyChord::new("B", PRIMARY))
		);
	}

	#[test]
	fn custom_bindings_extend_actions_and_skip_unrecorded_rows() {
		let mut bindings = Keybinds {
			custom: vec![
				CustomBinding {
					action: KeybindAction::PushToTalk,
					chord: KeyChord::new("Y", 0),
				},
				CustomBinding {
					action: KeybindAction::PushToTalk,
					chord: KeyChord::new("", 0),
				},
				CustomBinding {
					action: KeybindAction::Bold,
					chord: KeyChord::new("G", CTRL),
				},
			],
			..Default::default()
		};
		assert!(bindings.is_valid());
		assert_eq!(
			bindings
				.chords(KeybindAction::PushToTalk)
				.cloned()
				.collect::<Vec<_>>(),
			vec![KeyChord::new("V", 0), KeyChord::new("Y", 0)]
		);
		assert_eq!(
			bindings.conflict(&KeyChord::new("Y", 0), None, None),
			Some(KeybindAction::PushToTalk)
		);
		assert_eq!(
			bindings.conflict(&KeyChord::new("Y", 0), None, Some(0)),
			None
		);
		assert_eq!(
			bindings.conflict(
				&KeyChord::new("V", 0),
				Some(KeybindAction::PushToTalk),
				None
			),
			None
		);
		bindings.custom = (0..=MAX_CUSTOM_BINDINGS)
			.map(|index| CustomBinding {
				action: KeybindAction::Bold,
				chord: KeyChord::new(&format!("G{index}"), 0),
			})
			.collect();
		assert!(!bindings.is_valid());
	}
}
