//! Native global voice bindings, using the desktop portal on Wayland.
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState, hotkey::HotKey};
use model::{KeyChord, KeybindAction, Keybinds, keybinds::is_mouse_button};
#[cfg(target_os = "linux")]
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, Weak};

const READY: &str = "Global voice keybinds are enabled.";
const DISABLED: &str = "Global keybinds are off. Shortcuts work while MashCord is focused.";
#[cfg(target_os = "linux")]
const WAYLAND_PENDING: &str = "Approve the global voice keybinds in your desktop's dialog.";
#[cfg(target_os = "linux")]
const WAYLAND_UNAVAILABLE: &str = "Global voice keybinds were denied or the desktop GlobalShortcuts portal is unavailable; they still work while MashCord is focused.";
const UNAVAILABLE: &str =
	"Global voice keybinds are unavailable on this system; they work while MashCord is focused.";
const INVALID: &str = "One or more voice bindings cannot be registered globally; they still work while MashCord is focused.";
const MODIFIER_REQUIRED: &str = "Add Ctrl, Alt, Shift, or Command to use a voice binding globally; it still works while MashCord is focused.";

#[cfg(target_os = "windows")]
/// Mouse poller identities, kept out of the range `global-hotkey` assigns to real hotkeys.
const MOUSE_ID: u32 = 1 << 31;

static NATIVE_INPUTS: Mutex<Vec<Weak<NativeInput>>> = Mutex::new(Vec::new());

#[derive(Default)]
struct NativeState {
	/// Registered native hotkeys and the action each one triggers.
	registered: Vec<(u32, KeybindAction)>,
	/// Push-to-talk/mute keys currently held, so releasing one key keeps the others down.
	held: Vec<(u32, KeybindAction)>,
	pending_toggles: u8,
}

struct NativeInput {
	state: Mutex<NativeState>,
	wake: Arc<dyn Fn() + Send + Sync>,
}

impl NativeInput {
	fn handle(&self, event: GlobalHotKeyEvent) {
		let action = self
			.state
			.lock()
			.expect("native hotkey state poisoned")
			.registered
			.iter()
			.find(|(id, _)| *id == event.id())
			.map(|(_, action)| *action);
		if let Some(action) = action {
			self.apply(event.id(), action, event.state() == HotKeyState::Pressed);
		}
	}

	/// Folds one press or release of key `id` and wakes the host.
	fn apply(&self, id: u32, action: KeybindAction, pressed: bool) {
		let mut state = self.state.lock().expect("native hotkey state poisoned");
		let handled = match (action, pressed) {
			(KeybindAction::PushToTalk | KeybindAction::PushToMute, _) => {
				state.held.retain(|(held, _)| *held != id);
				if pressed {
					state.held.push((id, action));
				}
				true
			}
			(KeybindAction::ToggleMute, true) => {
				state.pending_toggles ^= 1;
				true
			}
			(KeybindAction::ToggleDeafen, true) => {
				state.pending_toggles ^= 2;
				true
			}
			_ => false,
		};
		drop(state);
		if handled {
			(self.wake)();
		}
	}

	fn clear(&self) {
		*self.state.lock().expect("native hotkey state poisoned") = NativeState::default();
	}

	fn register(&self, id: u32, action: KeybindAction) {
		self.state
			.lock()
			.expect("native hotkey state poisoned")
			.registered
			.push((id, action));
	}

	fn take_toggles(&self) -> u8 {
		std::mem::take(
			&mut self
				.state
				.lock()
				.expect("native hotkey state poisoned")
				.pending_toggles,
		)
	}

	/// Whether any key currently held triggers `action`.
	fn push_down(&self, action: KeybindAction) -> bool {
		self.state
			.lock()
			.expect("native hotkey state poisoned")
			.held
			.iter()
			.any(|(_, held)| *held == action)
	}
}

fn dispatch_native_event(event: GlobalHotKeyEvent) {
	let inputs = NATIVE_INPUTS
		.lock()
		.expect("native hotkey targets poisoned")
		.iter()
		.filter_map(Weak::upgrade)
		.collect::<Vec<_>>();
	for input in inputs {
		input.handle(event);
	}
}

pub struct Hotkeys {
	manager: Option<GlobalHotKeyManager>,
	/// Registered native hotkeys and the chord/action each one owns.
	registered: Vec<(HotKey, KeybindAction, KeyChord)>,
	bindings: Option<Vec<(KeybindAction, KeyChord)>>,
	native: Arc<NativeInput>,
	status: &'static str,
	#[cfg(target_os = "windows")]
	mouse: Option<mouse::Poller>,
	#[cfg(target_os = "linux")]
	portal: Option<tokio::task::JoinHandle<()>>,
	#[cfg(target_os = "linux")]
	portal_pending: Arc<AtomicU8>,
	#[cfg(target_os = "linux")]
	portal_registered: Arc<AtomicU8>,
	/// Chords the Wayland portal actually bound, so focused input skips only those.
	#[cfg(target_os = "linux")]
	portal_chords: Arc<Mutex<Vec<(KeybindAction, KeyChord)>>>,
	/// Shortcut indices currently held down for push-to-talk and push-to-mute.
	#[cfg(target_os = "linux")]
	portal_ptt_held: Arc<std::sync::atomic::AtomicU64>,
	#[cfg(target_os = "linux")]
	portal_ptm_held: Arc<std::sync::atomic::AtomicU64>,
	#[cfg(target_os = "linux")]
	portal_status: Arc<AtomicU8>,
	#[cfg(target_os = "linux")]
	wake: Arc<dyn Fn() + Send + Sync>,
}

impl Hotkeys {
	pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self {
		let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(wake);
		let native = Arc::new(NativeInput {
			state: Mutex::new(NativeState::default()),
			wake: wake.clone(),
		});
		NATIVE_INPUTS
			.lock()
			.expect("native hotkey targets poisoned")
			.push(Arc::downgrade(&native));
		GlobalHotKeyEvent::set_event_handler(Some(dispatch_native_event));
		let manager = if cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_some()
		{
			None
		} else {
			GlobalHotKeyManager::new().ok()
		};
		let status = if manager.is_some() {
			READY
		} else {
			UNAVAILABLE
		};
		Self {
			manager,
			registered: Vec::new(),
			bindings: None,
			native,
			status,
			#[cfg(target_os = "windows")]
			mouse: None,
			#[cfg(target_os = "linux")]
			portal: None,
			#[cfg(target_os = "linux")]
			portal_pending: Arc::new(AtomicU8::new(0)),
			#[cfg(target_os = "linux")]
			portal_registered: Arc::new(AtomicU8::new(0)),
			#[cfg(target_os = "linux")]
			portal_chords: Arc::new(Mutex::new(Vec::new())),
			#[cfg(target_os = "linux")]
			portal_ptt_held: Arc::new(std::sync::atomic::AtomicU64::new(0)),
			#[cfg(target_os = "linux")]
			portal_ptm_held: Arc::new(std::sync::atomic::AtomicU64::new(0)),
			#[cfg(target_os = "linux")]
			portal_status: Arc::new(AtomicU8::new(0)),
			#[cfg(target_os = "linux")]
			wake,
		}
	}

	pub fn sync(&mut self, keybinds: &Keybinds, _runtime: &tokio::runtime::Runtime) {
		let next = keybinds.global_enabled.then(|| {
			KeybindAction::ALL
				.into_iter()
				.filter(|action| action.is_global())
				.flat_map(|action| {
					keybinds
						.chords(action)
						.cloned()
						.map(move |chord| (action, chord))
				})
				.collect::<Vec<_>>()
		});
		if self.bindings == next {
			return;
		}
		self.bindings = next.clone();
		self.unregister_all();

		#[cfg(target_os = "linux")]
		{
			if let Some(task) = self.portal.take() {
				task.abort();
			}
			// A cancelled portal task must not publish late input into the new configuration.
			self.portal_pending = Arc::new(AtomicU8::new(0));
			self.portal_registered = Arc::new(AtomicU8::new(0));
			self.portal_chords = Arc::new(Mutex::new(Vec::new()));
			self.portal_ptt_held = Arc::new(std::sync::atomic::AtomicU64::new(0));
			self.portal_ptm_held = Arc::new(std::sync::atomic::AtomicU64::new(0));
			self.portal_status = Arc::new(AtomicU8::new(1));
		}
		let Some(next) = next else {
			return;
		};

		#[cfg(target_os = "linux")]
		if std::env::var_os("WAYLAND_DISPLAY").is_some() {
			let pending = self.portal_pending.clone();
			let registered = self.portal_registered.clone();
			let chords = self.portal_chords.clone();
			let ptt_held = self.portal_ptt_held.clone();
			let ptm_held = self.portal_ptm_held.clone();
			let status = self.portal_status.clone();
			let wake = self.wake.clone();
			self.portal = Some(_runtime.spawn(async move {
				let no_shortcuts = matches!(
					portal(
						next,
						pending,
						registered.clone(),
						chords.clone(),
						(ptt_held.clone(), ptm_held.clone()),
						status.clone(),
						wake.clone(),
					)
					.await,
					Ok(true)
				);
				registered.store(0, Ordering::Relaxed);
				chords.lock().expect("portal chords poisoned").clear();
				ptt_held.store(0, Ordering::Relaxed);
				ptm_held.store(0, Ordering::Relaxed);
				if !no_shortcuts {
					status.store(3, Ordering::Relaxed);
				}
				wake();
			}));
			return;
		}

		let Some(manager) = &self.manager else {
			return;
		};
		let mut failed = false;
		let mut modifier_required = false;
		for (action, chord) in &next {
			// An unassigned binding, such as the default push-to-mute row, is simply absent.
			if chord.key.is_empty() {
				continue;
			}
			if !chord.is_valid() {
				failed = true;
				continue;
			}
			if is_mouse_button(&chord.key) {
				// Windows observes mouse bindings below; elsewhere they stay focused-only.
				failed |= cfg!(not(target_os = "windows"));
				continue;
			}
			if chord.modifiers == 0 && !is_standalone_global_key(&chord.key) {
				modifier_required |= !matches!(
					action,
					KeybindAction::PushToTalk | KeybindAction::PushToMute
				);
				continue;
			}
			let Some(hotkey) = native_hotkey(chord) else {
				failed = true;
				continue;
			};
			// Cmd/Ctrl variants can translate to the same native hotkey. A same-action alias
			// is redundant, while a collision with another action leaves that action's
			// chord focused-only and reports the configuration as invalid.
			if let Some((_, registered, _)) = self
				.registered
				.iter()
				.find(|(existing, ..)| existing == &hotkey)
			{
				failed |= *registered != *action;
				continue;
			}
			match manager.register(hotkey) {
				Ok(()) => {
					self.native.register(hotkey.id(), *action);
					self.registered.push((hotkey, *action, chord.clone()));
				}
				Err(_) => failed = true,
			}
		}
		#[cfg(target_os = "windows")]
		{
			self.mouse = mouse::Poller::start(&next, self.native.clone());
		}
		if failed {
			self.status = INVALID;
		} else if modifier_required {
			self.status = MODIFIER_REQUIRED;
		} else {
			self.status = READY;
		}
	}

	fn unregister_all(&mut self) {
		// Stop the poller first so it cannot publish a stale press after the clear.
		#[cfg(target_os = "windows")]
		drop(self.mouse.take());
		self.native.clear();
		if let Some(manager) = &self.manager {
			for (hotkey, ..) in self.registered.drain(..) {
				let _ = manager.unregister(hotkey);
			}
		} else {
			self.registered.clear();
		}
	}

	pub fn take_toggle_pending(&mut self) -> u8 {
		let pending = self.native.take_toggles();
		#[cfg(target_os = "linux")]
		return pending | self.portal_pending.swap(0, Ordering::Relaxed);
		#[cfg(not(target_os = "linux"))]
		pending
	}

	/// Whether this exact chord is owned by a native global registration.
	pub fn is_global(&self, action: KeybindAction, chord: &KeyChord) -> bool {
		if self
			.registered
			.iter()
			.any(|(_, registered, current)| *registered == action && current == chord)
		{
			return true;
		}
		#[cfg(target_os = "windows")]
		if let Some(poller) = &self.mouse
			&& poller.registers(action, chord)
		{
			return true;
		}
		#[cfg(target_os = "linux")]
		if self
			.portal_chords
			.lock()
			.expect("portal chords poisoned")
			.iter()
			.any(|(registered, current)| *registered == action && current == chord)
		{
			return true;
		}
		false
	}

	/// Bits for mute/deafen bindings currently owned by the native global registrar.
	pub fn global_toggle_mask(&self) -> u8 {
		#[cfg_attr(not(target_os = "windows"), allow(unused_mut))]
		let mut mask = self.registered.iter().fold(0, |mask, (_, action, _)| {
			mask | match action {
				KeybindAction::ToggleMute => 1,
				KeybindAction::ToggleDeafen => 2,
				_ => 0,
			}
		});
		#[cfg(target_os = "windows")]
		if let Some(poller) = &self.mouse {
			mask |= poller.toggle_mask();
		}
		#[cfg(target_os = "linux")]
		return mask | ((self.portal_registered.load(Ordering::Relaxed) >> 1) & 3);
		#[cfg(not(target_os = "linux"))]
		mask
	}

	pub fn push_to_talk_down(&self) -> bool {
		let native = self.native.push_down(KeybindAction::PushToTalk);
		#[cfg(target_os = "linux")]
		return native || self.portal_ptt_held.load(Ordering::Relaxed) != 0;
		#[cfg(not(target_os = "linux"))]
		native
	}

	pub fn push_to_mute_down(&self) -> bool {
		let native = self.native.push_down(KeybindAction::PushToMute);
		#[cfg(target_os = "linux")]
		return native || self.portal_ptm_held.load(Ordering::Relaxed) != 0;
		#[cfg(not(target_os = "linux"))]
		native
	}

	pub fn status(&self) -> &'static str {
		if self.bindings.is_none() {
			return DISABLED;
		}
		#[cfg(target_os = "linux")]
		if std::env::var_os("WAYLAND_DISPLAY").is_some() {
			return match self.portal_status.load(Ordering::Relaxed) {
				1 => WAYLAND_PENDING,
				2 => READY,
				4 => MODIFIER_REQUIRED,
				_ => WAYLAND_UNAVAILABLE,
			};
		}
		self.status
	}
}

impl Drop for Hotkeys {
	fn drop(&mut self) {
		#[cfg(target_os = "linux")]
		if let Some(task) = self.portal.take() {
			task.abort();
		}
		self.unregister_all();
		let native = Arc::downgrade(&self.native);
		NATIVE_INPUTS
			.lock()
			.expect("native hotkey targets poisoned")
			.retain(|current| !current.ptr_eq(&native));
	}
}

#[cfg(target_os = "linux")]
async fn portal(
	bindings: Vec<(KeybindAction, KeyChord)>,
	pending: Arc<AtomicU8>,
	registered: Arc<AtomicU8>,
	chords: Arc<Mutex<Vec<(KeybindAction, KeyChord)>>>,
	(ptt_held, ptm_held): (
		Arc<std::sync::atomic::AtomicU64>,
		Arc<std::sync::atomic::AtomicU64>,
	),
	status: Arc<AtomicU8>,
	wake: Arc<dyn Fn() + Send + Sync>,
) -> Result<bool, ashpd::Error> {
	use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut};
	use futures_util::StreamExt;
	// One action can own several chords, so group chords that translate to the same trigger.
	// A same-action alias shares the bound shortcut; another action's collision stays focused.
	let mut triggers: Vec<(String, KeybindAction, Vec<KeyChord>)> = Vec::new();
	for (action, chord) in &bindings {
		let Some(trigger) = portal_trigger(chord) else {
			continue;
		};
		match triggers
			.iter_mut()
			.find(|(existing, ..)| existing == &trigger)
		{
			Some((_, owner, group)) => {
				if *owner == *action {
					group.push(chord.clone());
				}
			}
			None => triggers.push((trigger, *action, vec![chord.clone()])),
		}
	}
	let mut ids = Vec::with_capacity(triggers.len());
	let mut shortcuts = Vec::with_capacity(triggers.len());
	for (index, (trigger, action, group_chords)) in triggers.iter().enumerate() {
		// Portals remember triggers by ID, so an ID must never move to another action when
		// bindings change. Only an action's own extra triggers are numbered.
		let earlier = triggers[..index]
			.iter()
			.filter(|(_, owner, _)| owner == action)
			.count();
		let id = match earlier {
			0 => portal_id(*action).to_owned(),
			n => format!("{}-{}", portal_id(*action), n + 1),
		};
		ids.push((id.clone(), *action, index as u32, group_chords.clone()));
		shortcuts.push(
			NewShortcut::new(id, portal_description(*action)).preferred_trigger(trigger.as_str()),
		);
	}
	let modifier_required = bindings.iter().any(|(action, chord)| {
		matches!(
			action,
			KeybindAction::ToggleMute | KeybindAction::ToggleDeafen
		) && chord.is_valid()
			&& chord.modifiers == 0
			&& !is_mouse_button(&chord.key)
			&& !is_standalone_global_key(&chord.key)
	});
	if shortcuts.is_empty() {
		status.store(if modifier_required { 4 } else { 3 }, Ordering::Relaxed);
		wake();
		return Ok(true);
	}
	let connection = ashpd::zbus::connection::Builder::session()?
		.max_queued(16)
		.build()
		.await?;
	// A host install has no portal app ID until this connection registers one; Flatpak skips
	// it. Portals without the Registry interface, or without an installed
	// cz.viceverse.mashcord.desktop entry, reject it, so the session request still proceeds.
	if let Ok(app_id) = "cz.viceverse.mashcord".parse() {
		match tokio::time::timeout(
			std::time::Duration::from_secs(5),
			ashpd::register_host_app_with_connection(connection.clone(), app_id),
		)
		.await
		{
			Ok(Ok(())) => {}
			Ok(Err(error)) => {
				eprintln!("Global shortcuts: portal app ID registration failed: {error}")
			}
			Err(_) => eprintln!("Global shortcuts: portal app ID registration timed out"),
		}
	}
	let proxy = GlobalShortcuts::with_connection(connection).await?;
	let session = proxy.create_session(Default::default()).await?;
	let mut activated = proxy.receive_activated().await?;
	let mut deactivated = proxy.receive_deactivated().await?;
	let mut closed = session.receive_closed().await?;
	let response = proxy
		.bind_shortcuts(&session, &shortcuts, None, Default::default())
		.await?
		.response()?;
	let mask = response.shortcuts().iter().fold(0, |mask, shortcut| {
		mask | ids
			.iter()
			.find(|(id, ..)| id.as_str() == shortcut.id())
			.map_or(0, |(_, action, ..)| match action {
				KeybindAction::PushToTalk => 1,
				KeybindAction::ToggleMute => 2,
				KeybindAction::ToggleDeafen => 4,
				KeybindAction::PushToMute => 8,
				_ => 0,
			})
	});
	registered.store(mask, Ordering::Relaxed);
	*chords.lock().expect("portal chords poisoned") = response
		.shortcuts()
		.iter()
		.filter_map(|shortcut| ids.iter().find(|(id, ..)| id.as_str() == shortcut.id()))
		.flat_map(|(_, action, _, group_chords)| {
			group_chords
				.iter()
				.map(move |chord| (*action, chord.clone()))
		})
		.collect();
	status.store(
		if modifier_required {
			4
		} else if mask == 0 {
			3
		} else {
			2
		},
		Ordering::Relaxed,
	);
	wake();
	loop {
		tokio::select! {
			_ = closed.next() => return Ok(false),
			event = activated.next() => {
				let Some(event) = event else { return Ok(false); };
				let Some((_, action, bit, _)) =
					ids.iter().find(|(id, ..)| event.shortcut_id() == id.as_str())
				else {
					continue;
				};
				match action {
					KeybindAction::PushToTalk => {
						if let Some(mask) = 1u64.checked_shl(*bit) {
							ptt_held.fetch_or(mask, Ordering::Relaxed);
						}
					}
					KeybindAction::PushToMute => {
						if let Some(mask) = 1u64.checked_shl(*bit) {
							ptm_held.fetch_or(mask, Ordering::Relaxed);
						}
					}
					KeybindAction::ToggleMute => {
						pending.fetch_xor(1, Ordering::Relaxed);
					}
					KeybindAction::ToggleDeafen => {
						pending.fetch_xor(2, Ordering::Relaxed);
					}
					_ => continue,
				}
				wake();
			}
			event = deactivated.next() => {
				let Some(event) = event else { return Ok(false); };
				let Some((_, action, bit, _)) =
					ids.iter().find(|(id, ..)| event.shortcut_id() == id.as_str())
				else {
					continue;
				};
				match action {
					KeybindAction::PushToTalk => {
						if let Some(mask) = 1u64.checked_shl(*bit) {
							ptt_held.fetch_and(!mask, Ordering::Relaxed);
						}
					}
					KeybindAction::PushToMute => {
						if let Some(mask) = 1u64.checked_shl(*bit) {
							ptm_held.fetch_and(!mask, Ordering::Relaxed);
						}
					}
					_ => continue,
				}
				wake();
			}
		}
	}
}

#[cfg(target_os = "linux")]
fn portal_id(action: KeybindAction) -> &'static str {
	match action {
		KeybindAction::PushToTalk => "push-to-talk",
		KeybindAction::PushToMute => "push-to-mute",
		KeybindAction::ToggleMute => "toggle-mute",
		KeybindAction::ToggleDeafen => "toggle-deafen",
		_ => "voice-shortcut",
	}
}

#[cfg(target_os = "linux")]
fn portal_description(action: KeybindAction) -> &'static str {
	match action {
		KeybindAction::PushToTalk => "MashCord push to talk",
		KeybindAction::PushToMute => "MashCord push to mute",
		KeybindAction::ToggleMute => "Toggle MashCord microphone mute",
		KeybindAction::ToggleDeafen => "Toggle MashCord deafen",
		_ => "MashCord voice shortcut",
	}
}

#[cfg(target_os = "linux")]
fn portal_trigger(chord: &KeyChord) -> Option<String> {
	if !chord.is_valid() || (chord.modifiers == 0 && !is_standalone_global_key(&chord.key)) {
		return None;
	}
	let mut value = String::new();
	if chord.modifiers & (model::keybinds::PRIMARY | model::keybinds::CTRL) != 0 {
		value.push_str("CTRL+");
	}
	if chord.modifiers & model::keybinds::ALT != 0 {
		value.push_str("ALT+");
	}
	if chord.modifiers & model::keybinds::SHIFT != 0 {
		value.push_str("SHIFT+");
	}
	// The portal expects XKB keysyms, not global-hotkey's physical key codes.
	let key = match chord.key.as_str() {
		"ArrowDown" => "Down",
		"ArrowLeft" => "Left",
		"ArrowRight" => "Right",
		"ArrowUp" => "Up",
		"Backspace" => "BackSpace",
		"Enter" => "Return",
		"Space" => "space",
		"PageDown" => "Next",
		"PageUp" => "Prior",
		"Slash" => "slash",
		"Backtick" => "grave",
		"Minus" => "minus",
		"Equals" => "equal",
		"Comma" => "comma",
		"Period" => "period",
		"OpenBracket" => "bracketleft",
		"CloseBracket" => "bracketright",
		"OpenCurlyBracket" => "braceleft",
		"CloseCurlyBracket" => "braceright",
		"Backslash" | "IntlBackslash" => "backslash",
		"Semicolon" => "semicolon",
		"Colon" => "colon",
		"Quote" => "apostrophe",
		"Plus" => "plus",
		"Pipe" => "bar",
		"Questionmark" => "question",
		"Exclamationmark" => "exclam",
		name if name.len() == 1 && name.as_bytes()[0].is_ascii_uppercase() => {
			value.push(name.as_bytes()[0].to_ascii_lowercase() as char);
			return Some(value);
		}
		name if name.starts_with("Num") => name
			.strip_prefix("Num")
			.filter(|digit| digit.len() == 1 && digit.as_bytes()[0].is_ascii_digit())?,
		name => {
			code_name(name)?;
			name
		}
	};
	value.push_str(key);
	Some(value)
}

fn is_standalone_global_key(name: &str) -> bool {
	matches!(
		name,
		"PageDown"
			| "PageUp"
			| "Insert"
			| "F1" | "F2"
			| "F3" | "F4"
			| "F5" | "F6"
			| "F7" | "F8"
			| "F9" | "F10"
			| "F11" | "F12"
			| "F13" | "F14"
			| "F15" | "F16"
			| "F17" | "F18"
			| "F19" | "F20"
			| "F21" | "F22"
			| "F23" | "F24"
	)
}

fn native_hotkey(chord: &KeyChord) -> Option<HotKey> {
	if !chord.is_valid() || (chord.modifiers == 0 && !is_standalone_global_key(&chord.key)) {
		return None;
	}
	let mut value = String::new();
	if chord.modifiers & model::keybinds::PRIMARY != 0 {
		value.push_str(if cfg!(target_os = "macos") {
			"super+"
		} else {
			"control+"
		});
	}
	if chord.modifiers & model::keybinds::CTRL != 0 {
		value.push_str("control+");
	}
	if chord.modifiers & model::keybinds::ALT != 0 {
		value.push_str("alt+");
	}
	if chord.modifiers & model::keybinds::SHIFT != 0 {
		value.push_str("shift+");
	}
	value.push_str(code_name(&chord.key)?);
	value.parse().ok()
}

fn code_name(name: &str) -> Option<&'static str> {
	match name {
		"ArrowDown" => Some("ArrowDown"),
		"ArrowLeft" => Some("ArrowLeft"),
		"ArrowRight" => Some("ArrowRight"),
		"ArrowUp" => Some("ArrowUp"),
		"Escape" => Some("Escape"),
		"Tab" => Some("Tab"),
		"Backspace" => Some("Backspace"),
		"Enter" => Some("Enter"),
		"Space" => Some("Space"),
		"Delete" => Some("Delete"),
		"Home" => Some("Home"),
		"End" => Some("End"),
		"PageDown" => Some("PageDown"),
		"PageUp" => Some("PageUp"),
		"Insert" => Some("Insert"),
		"Slash" => Some("Slash"),
		"Backtick" => Some("Backquote"),
		"Minus" => Some("Minus"),
		"Equals" => Some("Equal"),
		"Comma" => Some("Comma"),
		"Period" => Some("Period"),
		"OpenBracket" | "OpenCurlyBracket" => Some("BracketLeft"),
		"CloseBracket" | "CloseCurlyBracket" => Some("BracketRight"),
		"Backslash" | "IntlBackslash" => Some("Backslash"),
		"Semicolon" | "Colon" => Some("Semicolon"),
		"Quote" => Some("Quote"),
		"Plus" => Some("Equal"),
		"Pipe" => Some("Backslash"),
		"Questionmark" => Some("Slash"),
		"Exclamationmark" => Some("Digit1"),
		"Num0" => Some("Digit0"),
		"Num1" => Some("Digit1"),
		"Num2" => Some("Digit2"),
		"Num3" => Some("Digit3"),
		"Num4" => Some("Digit4"),
		"Num5" => Some("Digit5"),
		"Num6" => Some("Digit6"),
		"Num7" => Some("Digit7"),
		"Num8" => Some("Digit8"),
		"Num9" => Some("Digit9"),
		"A" => Some("KeyA"),
		"B" => Some("KeyB"),
		"C" => Some("KeyC"),
		"D" => Some("KeyD"),
		"E" => Some("KeyE"),
		"F" => Some("KeyF"),
		"G" => Some("KeyG"),
		"H" => Some("KeyH"),
		"I" => Some("KeyI"),
		"J" => Some("KeyJ"),
		"K" => Some("KeyK"),
		"L" => Some("KeyL"),
		"M" => Some("KeyM"),
		"N" => Some("KeyN"),
		"O" => Some("KeyO"),
		"P" => Some("KeyP"),
		"Q" => Some("KeyQ"),
		"R" => Some("KeyR"),
		"S" => Some("KeyS"),
		"T" => Some("KeyT"),
		"U" => Some("KeyU"),
		"V" => Some("KeyV"),
		"W" => Some("KeyW"),
		"X" => Some("KeyX"),
		"Y" => Some("KeyY"),
		"Z" => Some("KeyZ"),
		"F1" => Some("F1"),
		"F2" => Some("F2"),
		"F3" => Some("F3"),
		"F4" => Some("F4"),
		"F5" => Some("F5"),
		"F6" => Some("F6"),
		"F7" => Some("F7"),
		"F8" => Some("F8"),
		"F9" => Some("F9"),
		"F10" => Some("F10"),
		"F11" => Some("F11"),
		"F12" => Some("F12"),
		"F13" => Some("F13"),
		"F14" => Some("F14"),
		"F15" => Some("F15"),
		"F16" => Some("F16"),
		"F17" => Some("F17"),
		"F18" => Some("F18"),
		"F19" => Some("F19"),
		"F20" => Some("F20"),
		"F21" => Some("F21"),
		"F22" => Some("F22"),
		"F23" => Some("F23"),
		"F24" => Some("F24"),
		_ => None,
	}
}

/// Windows has no global mouse-button hotkeys, so a hidden message-only window observes
/// mouse buttons via Raw Input (`RIDEV_INPUTSINK`) with zero idle CPU and falls back to
/// allocation-free polling only if Raw Input registration fails.
#[cfg(target_os = "windows")]
mod mouse {
	use super::{KeyChord, KeybindAction, MOUSE_ID, NativeInput};
	use model::keybinds::{ALT, CTRL, PRIMARY, SHIFT};
	use std::sync::{
		Arc, OnceLock,
		atomic::{AtomicBool, Ordering},
		mpsc,
	};
	use std::time::Duration;
	use windows::{
		Win32::{
			Foundation::{
				ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM,
			},
			System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
			UI::{
				Input::{
					GetRawInputData, GetRegisteredRawInputDevices, HRAWINPUT,
					KeyboardAndMouse::{
						GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_MBUTTON, VK_MENU, VK_SHIFT,
						VK_XBUTTON1, VK_XBUTTON2,
					},
					RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RAWMOUSE, RID_INPUT, RIDEV_INPUTSINK,
					RIDEV_REMOVE, RIM_TYPEMOUSE, RegisterRawInputDevices,
				},
				WindowsAndMessaging::{
					CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
					HWND_MESSAGE, IsWindow, MSG, PostMessageW, PostQuitMessage, PostThreadMessageW,
					RI_MOUSE_BUTTON_4_DOWN, RI_MOUSE_BUTTON_4_UP, RI_MOUSE_BUTTON_5_DOWN,
					RI_MOUSE_BUTTON_5_UP, RI_MOUSE_MIDDLE_BUTTON_DOWN, RI_MOUSE_MIDDLE_BUTTON_UP,
					RegisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_INPUT, WM_QUIT,
					WNDCLASSW,
				},
			},
		},
		core::{PCWSTR, w},
	};

	const HID_USAGE_PAGE_GENERIC: u16 = 0x01;
	const HID_USAGE_GENERIC_MOUSE: u16 = 0x02;
	const WINDOW_CLASS: PCWSTR = w!("MashCord.MouseHotkeys");

	/// Fallback polling cadence used only if Raw Input registration fails.
	const FALLBACK_PERIOD: Duration = Duration::from_millis(10);

	/// Runs only while a global voice action is bound to a mouse button.
	pub(super) struct Poller {
		stop: Arc<AtomicBool>,
		/// `(hwnd, thread_id)` of the hidden `HWND_MESSAGE` window when Raw Input is active.
		raw_target: Option<(isize, u32)>,
		thread: Option<std::thread::JoinHandle<()>>,
		toggles: u8,
		chords: Vec<(KeybindAction, KeyChord)>,
	}

	impl Poller {
		pub(super) fn start(
			bindings: &[(KeybindAction, KeyChord)],
			native: Arc<NativeInput>,
		) -> Option<Self> {
			let watched: Vec<_> = bindings
				.iter()
				.filter_map(|(action, chord)| Some((*action, button(&chord.key)?, chord.modifiers)))
				.collect();
			if watched.is_empty() {
				return None;
			}
			let toggles = watched.iter().fold(0, |mask, (action, ..)| {
				mask | match action {
					KeybindAction::ToggleMute => 1,
					KeybindAction::ToggleDeafen => 2,
					_ => 0,
				}
			});
			// Only mouse chords are watched, so keyboard chords never count as global here.
			let chords: Vec<_> = bindings
				.iter()
				.filter(|(_, chord)| button(&chord.key).is_some())
				.cloned()
				.collect();
			// One group per action and physical button; modifier variants within a group OR.
			let mut toggle_groups: Vec<(KeybindAction, VIRTUAL_KEY)> = Vec::new();
			for (action, button, _) in &watched {
				if matches!(
					action,
					KeybindAction::ToggleMute | KeybindAction::ToggleDeafen
				) && !toggle_groups.iter().any(|(group_action, group_button)| {
					group_action == action && group_button.0 == button.0
				}) {
					toggle_groups.push((*action, *button));
				}
			}
			let stop = Arc::new(AtomicBool::new(false));
			let stopped = stop.clone();
			let (ready_tx, ready_rx) = mpsc::sync_channel::<Option<(isize, u32)>>(1);
			let thread = std::thread::Builder::new()
				.name("mashcord-mouse-keybinds".into())
				.spawn(move || {
					let mut tracker = MouseTracker::new(watched, toggle_groups);
					if let Some((hwnd, thread_id, previous)) = setup_raw_input() {
						let _ = ready_tx.send(Some((hwnd.0 as isize, thread_id)));
						run_raw_input_loop(&mut tracker, &native, &stopped);
						teardown_raw_input(hwnd, previous);
					} else {
						let _ = ready_tx.send(None);
						run_fallback_poll_loop(&mut tracker, &native, &stopped);
					}
				})
				.ok()?;
			let raw_target = ready_rx.recv().ok().flatten();
			Some(Self {
				stop,
				raw_target,
				thread: Some(thread),
				toggles,
				chords,
			})
		}

		/// Mute/deafen bits this listener owns, so focused input does not toggle them twice.
		pub(super) fn toggle_mask(&self) -> u8 {
			self.toggles
		}

		/// Whether this listener watches the exact chord.
		pub(super) fn registers(&self, action: KeybindAction, chord: &KeyChord) -> bool {
			self.chords
				.iter()
				.any(|(watched, current)| *watched == action && current == chord)
		}

		#[cfg(test)]
		pub(super) fn uses_raw_input(&self) -> bool {
			self.raw_target.is_some()
		}
	}

	impl Drop for Poller {
		fn drop(&mut self) {
			self.stop.store(true, Ordering::Release);
			if let Some((raw_hwnd, thread_id)) = self.raw_target.take() {
				wake_raw_input_thread(raw_hwnd, thread_id);
			}
			if let Some(thread) = self.thread.take() {
				let _ = thread.join();
			}
		}
	}

	/// Allocation-free transition state shared by the event-driven Raw Input loop and the
	/// polling fallback.
	struct MouseTracker {
		watched: Vec<(KeybindAction, VIRTUAL_KEY, u8)>,
		toggle_groups: Vec<(KeybindAction, VIRTUAL_KEY)>,
		held: Vec<bool>,
		next: Vec<bool>,
		held_toggles: Vec<bool>,
		watched_down_flags: u16,
		watched_up_flags: u16,
	}

	impl MouseTracker {
		fn new(
			watched: Vec<(KeybindAction, VIRTUAL_KEY, u8)>,
			toggle_groups: Vec<(KeybindAction, VIRTUAL_KEY)>,
		) -> Self {
			let mut watched_down_flags = 0u16;
			let mut watched_up_flags = 0u16;
			for (_, vk, _) in &watched {
				let (down, up) = button_raw_flags(*vk);
				watched_down_flags |= down;
				watched_up_flags |= up;
			}
			let len = watched.len();
			let toggle_len = toggle_groups.len();
			Self {
				watched,
				toggle_groups,
				held: vec![false; len],
				next: vec![false; len],
				held_toggles: vec![false; toggle_len],
				watched_down_flags,
				watched_up_flags,
			}
		}

		fn watched_flags(&self) -> u16 {
			self.watched_down_flags | self.watched_up_flags
		}

		/// Processes `RAWMOUSE.usButtonFlags` without heap allocation. Down transitions run
		/// before up transitions so a coalesced down+up packet triggers toggles and releases push
		/// actions cleanly.
		fn handle_raw_flags(
			&mut self,
			button_flags: u16,
			modifiers_match: impl Fn(u8) -> bool,
			native: &NativeInput,
		) {
			if button_flags & self.watched_flags() == 0 {
				return;
			}
			let downs = button_flags & self.watched_down_flags;
			if downs != 0 {
				self.next.copy_from_slice(&self.held);
				for (slot, (_, vk, modifiers)) in self.next.iter_mut().zip(&self.watched) {
					let (down_flag, _) = button_raw_flags(*vk);
					if downs & down_flag != 0 {
						*slot = modifiers_match(*modifiers);
					}
				}
				self.commit_transitions(native);
			}
			let ups = button_flags & self.watched_up_flags;
			if ups != 0 {
				self.next.copy_from_slice(&self.held);
				for (slot, (_, vk, _)) in self.next.iter_mut().zip(&self.watched) {
					let (_, up_flag) = button_raw_flags(*vk);
					if ups & up_flag != 0 {
						*slot = false;
					}
				}
				self.commit_transitions(native);
			}
		}

		/// Fallback single-tick evaluation reusing `self.next` with zero per-tick allocations.
		fn poll_once(
			&mut self,
			is_down: impl Fn(VIRTUAL_KEY) -> bool,
			modifiers_match: impl Fn(u8) -> bool,
			native: &NativeInput,
		) {
			self.next.clear();
			self.next.extend(
				self.watched
					.iter()
					.map(|(_, vk, modifiers)| is_down(*vk) && modifiers_match(*modifiers)),
			);
			self.commit_transitions(native);
		}

		fn commit_transitions(&mut self, native: &NativeInput) {
			for (index, ((action, ..), (was, now))) in self
				.watched
				.iter()
				.zip(self.held.iter().zip(&self.next))
				.enumerate()
			{
				// Toggle chords fold into one transition per button below.
				if was != now
					&& !matches!(
						action,
						KeybindAction::ToggleMute | KeybindAction::ToggleDeafen
					) {
					native.apply(MOUSE_ID + index as u32, *action, *now);
				}
			}
			for (group, (action, button)) in self.toggle_groups.iter().enumerate() {
				let down = self.watched.iter().zip(&self.next).any(
					|((watched, watched_button, _), down)| {
						watched == action && watched_button.0 == button.0 && *down
					},
				);
				if down != self.held_toggles[group] {
					self.held_toggles[group] = down;
					native.apply(MOUSE_ID + 64 + group as u32, *action, down);
				}
			}
			std::mem::swap(&mut self.held, &mut self.next);
		}
	}

	#[allow(unsafe_code)]
	unsafe extern "system" fn raw_input_wnd_proc(
		hwnd: HWND,
		msg: u32,
		wparam: WPARAM,
		lparam: LPARAM,
	) -> LRESULT {
		if msg == WM_CLOSE {
			// Leave `DestroyWindow` to the post-loop cleanup so Raw Input unregistration runs
			// while `hwnd` is still valid.
			// SAFETY: `PostQuitMessage` only posts `WM_QUIT` to the current thread's queue.
			unsafe { PostQuitMessage(0) };
			return LRESULT(0);
		}
		// SAFETY: forwards unhandled messages (including `WM_INPUT` buffer cleanup) to Windows.
		unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
	}

	#[allow(unsafe_code)]
	fn ensure_window_class(hinstance: HINSTANCE) -> bool {
		static REGISTERED: OnceLock<bool> = OnceLock::new();
		*REGISTERED.get_or_init(|| {
			let class = WNDCLASSW {
				lpfnWndProc: Some(raw_input_wnd_proc),
				hInstance: hinstance,
				lpszClassName: WINDOW_CLASS,
				..Default::default()
			};
			// SAFETY: `WINDOW_CLASS` is a static NUL-terminated UTF-16 string and
			// `raw_input_wnd_proc` is a valid `extern "system"` window procedure.
			let atom = unsafe { RegisterClassW(&class) };
			if atom != 0 {
				return true;
			}
			// SAFETY: read immediately after `RegisterClassW` returned 0.
			unsafe { GetLastError() == ERROR_CLASS_ALREADY_EXISTS }
		})
	}

	#[allow(unsafe_code)]
	fn registered_raw_mouse_device() -> Option<RAWINPUTDEVICE> {
		let mut count = 0u32;
		let stride = size_of::<RAWINPUTDEVICE>() as u32;
		// SAFETY: querying device count with a null buffer only writes `count`.
		let _ = unsafe { GetRegisteredRawInputDevices(None, &mut count, stride) };
		if count == 0 {
			return None;
		}
		let mut devices = vec![RAWINPUTDEVICE::default(); count as usize];
		// SAFETY: `devices` has capacity for `count` `RAWINPUTDEVICE` entries.
		let written =
			unsafe { GetRegisteredRawInputDevices(Some(devices.as_mut_ptr()), &mut count, stride) };
		if written == u32::MAX {
			return None;
		}
		devices.into_iter().take(written as usize).find(|device| {
			device.usUsagePage == HID_USAGE_PAGE_GENERIC
				&& device.usUsage == HID_USAGE_GENERIC_MOUSE
		})
	}

	#[allow(unsafe_code)]
	fn setup_raw_input() -> Option<(HWND, u32, Option<RAWINPUTDEVICE>)> {
		// SAFETY: `None` requests the current executable's HMODULE.
		let module = unsafe { GetModuleHandleW(None) }.ok()?;
		let hinstance = HINSTANCE(module.0);
		if !ensure_window_class(hinstance) {
			return None;
		}
		// SAFETY: `WINDOW_CLASS` is registered above and `HWND_MESSAGE` creates a hidden
		// message-only window owned by this worker thread.
		let hwnd = unsafe {
			CreateWindowExW(
				WINDOW_EX_STYLE::default(),
				WINDOW_CLASS,
				w!(""),
				WINDOW_STYLE::default(),
				0,
				0,
				0,
				0,
				Some(HWND_MESSAGE),
				None,
				Some(hinstance),
				None,
			)
		}
		.ok()?;
		let previous = registered_raw_mouse_device();
		let device = RAWINPUTDEVICE {
			usUsagePage: HID_USAGE_PAGE_GENERIC,
			usUsage: HID_USAGE_GENERIC_MOUSE,
			dwFlags: RIDEV_INPUTSINK,
			hwndTarget: hwnd,
		};
		// SAFETY: `device` references the live message-only window created on this thread.
		if unsafe { RegisterRawInputDevices(&[device], size_of::<RAWINPUTDEVICE>() as u32) }
			.is_err()
		{
			// SAFETY: cleans up the message-only window after failed registration.
			let _ = unsafe { DestroyWindow(hwnd) };
			return None;
		}
		// SAFETY: `GetCurrentThreadId` takes no parameters and returns this thread's Win32 ID.
		let thread_id = unsafe { GetCurrentThreadId() };
		Some((hwnd, thread_id, previous))
	}

	#[allow(unsafe_code)]
	fn run_raw_input_loop(tracker: &mut MouseTracker, native: &NativeInput, stopped: &AtomicBool) {
		let mut msg = MSG::default();
		loop {
			// SAFETY: `msg` is stack-allocated; `None` waits on this thread's message queue.
			let status = unsafe { GetMessageW(&mut msg, None, 0, 0) };
			if status.0 <= 0 {
				// `0` is `WM_QUIT`; `-1` indicates an OS error.
				break;
			}
			if msg.message == WM_INPUT && !stopped.load(Ordering::Acquire) {
				let hrawinput = HRAWINPUT(msg.lParam.0 as *mut _);
				if let Some(button_flags) = read_raw_mouse_button_flags(hrawinput) {
					tracker.handle_raw_flags(button_flags, modifiers_match, native);
				}
			}
			// SAFETY: dispatches `WM_CLOSE` (which posts `WM_QUIT`) and lets `DefWindowProcW`
			// release `WM_INPUT` handles cleanly.
			unsafe {
				DispatchMessageW(&msg);
			}
		}
	}

	#[allow(unsafe_code)]
	fn read_raw_mouse_button_flags(hrawinput: HRAWINPUT) -> Option<u16> {
		let mut raw = RAWINPUT::default();
		let mut size = size_of::<RAWINPUT>() as u32;
		// SAFETY: `raw` is a writable stack buffer of `size` bytes and `cbSizeHeader` matches
		// `RAWINPUTHEADER`.
		let read = unsafe {
			GetRawInputData(
				hrawinput,
				RID_INPUT,
				Some((&mut raw as *mut RAWINPUT).cast()),
				&mut size,
				size_of::<RAWINPUTHEADER>() as u32,
			)
		};
		let min_mouse_size = size_of::<RAWINPUTHEADER>() + size_of::<RAWMOUSE>();
		if read == u32::MAX || (read as usize) < min_mouse_size {
			return None;
		}
		if raw.header.dwType != RIM_TYPEMOUSE.0 {
			return None;
		}
		// SAFETY: `dwType == RIM_TYPEMOUSE.0` and `read >= min_mouse_size` guarantee the
		// `mouse` union payload was populated by `GetRawInputData`.
		Some(unsafe { raw.data.mouse.Anonymous.Anonymous.usButtonFlags })
	}

	#[allow(unsafe_code)]
	fn teardown_raw_input(hwnd: HWND, previous: Option<RAWINPUTDEVICE>) {
		// Only alter the process's mouse Raw Input registration if we still own it.
		if registered_raw_mouse_device().is_some_and(|current| current.hwndTarget == hwnd) {
			let restored = previous
				.filter(|prev| {
					prev.hwndTarget.0.is_null() || {
						// SAFETY: validates that the previously registered target window is still live.
						unsafe { IsWindow(Some(prev.hwndTarget)) }.as_bool()
					}
				})
				.is_some_and(|prev| {
					// SAFETY: restores the previously registered Raw Input mouse target.
					unsafe { RegisterRawInputDevices(&[prev], size_of::<RAWINPUTDEVICE>() as u32) }
						.is_ok()
				});
			if !restored {
				let remove = RAWINPUTDEVICE {
					usUsagePage: HID_USAGE_PAGE_GENERIC,
					usUsage: HID_USAGE_GENERIC_MOUSE,
					dwFlags: RIDEV_REMOVE,
					hwndTarget: HWND::default(),
				};
				// SAFETY: `RIDEV_REMOVE` with null `hwndTarget` unregisters mouse Raw Input.
				let _ = unsafe {
					RegisterRawInputDevices(&[remove], size_of::<RAWINPUTDEVICE>() as u32)
				};
			}
		}
		// SAFETY: `hwnd` was created on this thread and has not been destroyed yet.
		let _ = unsafe { DestroyWindow(hwnd) };
	}

	#[allow(unsafe_code)]
	fn wake_raw_input_thread(raw_hwnd: isize, thread_id: u32) {
		let hwnd = HWND(raw_hwnd as *mut _);
		// SAFETY: `hwnd` remains alive until the worker thread exits its `GetMessageW` loop
		// upon receiving `WM_CLOSE`/`WM_QUIT`, before `Drop` joins the thread.
		if unsafe { PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)) }.is_err() {
			// SAFETY: fallback wake directly targeting the live worker thread's message queue.
			let _ = unsafe { PostThreadMessageW(thread_id, WM_QUIT, WPARAM(0), LPARAM(0)) };
		}
	}

	fn run_fallback_poll_loop(
		tracker: &mut MouseTracker,
		native: &NativeInput,
		stopped: &AtomicBool,
	) {
		while !stopped.load(Ordering::Acquire) {
			tracker.poll_once(key_down, modifiers_match, native);
			std::thread::sleep(FALLBACK_PERIOD);
		}
	}

	const fn button_raw_flags(button: VIRTUAL_KEY) -> (u16, u16) {
		match button.0 {
			x if x == VK_MBUTTON.0 => (
				RI_MOUSE_MIDDLE_BUTTON_DOWN as u16,
				RI_MOUSE_MIDDLE_BUTTON_UP as u16,
			),
			x if x == VK_XBUTTON1.0 => (RI_MOUSE_BUTTON_4_DOWN as u16, RI_MOUSE_BUTTON_4_UP as u16),
			x if x == VK_XBUTTON2.0 => (RI_MOUSE_BUTTON_5_DOWN as u16, RI_MOUSE_BUTTON_5_UP as u16),
			_ => (0, 0),
		}
	}

	fn button(name: &str) -> Option<VIRTUAL_KEY> {
		match name {
			"MouseMiddle" => Some(VK_MBUTTON),
			"MouseExtra1" => Some(VK_XBUTTON1),
			"MouseExtra2" => Some(VK_XBUTTON2),
			_ => None,
		}
	}

	/// Mirrors egui's `matches_logically` for focused input: extra Shift or Alt still
	/// match, while Ctrl must agree so Ctrl+button stays a distinct binding.
	fn modifiers_match(modifiers: u8) -> bool {
		key_down(VK_CONTROL) == (modifiers & (PRIMARY | CTRL) != 0)
			&& (modifiers & SHIFT == 0 || key_down(VK_SHIFT))
			&& (modifiers & ALT == 0 || key_down(VK_MENU))
	}

	#[allow(unsafe_code)]
	fn key_down(key: VIRTUAL_KEY) -> bool {
		// SAFETY: GetAsyncKeyState only reads global input state for a virtual-key code.
		unsafe { GetAsyncKeyState(i32::from(key.0)) < 0 }
	}

	#[cfg(test)]
	mod tests {
		use super::*;
		use crate::hotkeys::NativeState;
		use std::sync::{
			Mutex,
			atomic::{AtomicUsize, Ordering},
		};
		use std::time::Instant;

		fn test_native() -> (Arc<NativeInput>, Arc<AtomicUsize>) {
			let wakes = Arc::new(AtomicUsize::new(0));
			let counter = wakes.clone();
			let native = Arc::new(NativeInput {
				state: Mutex::new(NativeState::default()),
				wake: Arc::new(move || {
					counter.fetch_add(1, Ordering::Relaxed);
				}),
			});
			(native, wakes)
		}

		#[test]
		fn raw_flags_drive_ptt_and_toggle_groups_without_movement_wakes() {
			let (native, wakes) = test_native();
			let mut tracker = MouseTracker::new(
				vec![
					(KeybindAction::PushToTalk, VK_XBUTTON1, 0),
					(KeybindAction::ToggleMute, VK_XBUTTON2, 0),
					(KeybindAction::ToggleMute, VK_XBUTTON2, SHIFT),
				],
				vec![(KeybindAction::ToggleMute, VK_XBUTTON2)],
			);

			// Mouse motion (button_flags == 0) and unwatched middle button produce zero wakes.
			tracker.handle_raw_flags(0, |_| true, &native);
			tracker.handle_raw_flags(RI_MOUSE_MIDDLE_BUTTON_DOWN as u16, |_| true, &native);
			assert_eq!(wakes.load(Ordering::Relaxed), 0);
			assert!(!native.push_down(KeybindAction::PushToTalk));

			// XButton1 press activates PTT; release clears it.
			tracker.handle_raw_flags(RI_MOUSE_BUTTON_4_DOWN as u16, |_| true, &native);
			assert!(native.push_down(KeybindAction::PushToTalk));
			tracker.handle_raw_flags(RI_MOUSE_BUTTON_4_UP as u16, |_| true, &native);
			assert!(!native.push_down(KeybindAction::PushToTalk));

			// XButton2 with Shift matches both modifier variants but folds into one toggle.
			tracker.handle_raw_flags(RI_MOUSE_BUTTON_5_DOWN as u16, |_| true, &native);
			assert_eq!(native.take_toggles(), 1);
			tracker.handle_raw_flags(RI_MOUSE_BUTTON_5_UP as u16, |_| true, &native);
			assert_eq!(native.take_toggles(), 0);

			// Coalesced down+up in a single packet still triggers toggle and releases cleanly.
			tracker.handle_raw_flags(
				(RI_MOUSE_BUTTON_5_DOWN | RI_MOUSE_BUTTON_5_UP) as u16,
				|_| true,
				&native,
			);
			assert_eq!(native.take_toggles(), 1);
			// Second press still triggers because the up phase cleared `held_toggles`.
			tracker.handle_raw_flags(RI_MOUSE_BUTTON_5_DOWN as u16, |_| true, &native);
			assert_eq!(native.take_toggles(), 1);
		}

		#[test]
		fn raw_flags_respect_modifiers_on_press_and_always_release_on_up() {
			let (native, _) = test_native();
			let mut tracker = MouseTracker::new(
				vec![(KeybindAction::PushToTalk, VK_XBUTTON1, CTRL)],
				Vec::new(),
			);

			// Pressing without Ctrl must not activate Ctrl+XButton1.
			tracker.handle_raw_flags(RI_MOUSE_BUTTON_4_DOWN as u16, |_| false, &native);
			assert!(!native.push_down(KeybindAction::PushToTalk));

			// Pressing with Ctrl activates PTT.
			tracker.handle_raw_flags(RI_MOUSE_BUTTON_4_DOWN as u16, |m| m == CTRL, &native);
			assert!(native.push_down(KeybindAction::PushToTalk));

			// Releasing XButton1 must release PTT even if Ctrl was already released beforehand.
			tracker.handle_raw_flags(RI_MOUSE_BUTTON_4_UP as u16, |_| false, &native);
			assert!(!native.push_down(KeybindAction::PushToTalk));
		}

		#[test]
		fn fallback_poll_once_reuses_buffers_and_tracks_transitions() {
			let (native, _) = test_native();
			let mut tracker =
				MouseTracker::new(vec![(KeybindAction::PushToMute, VK_MBUTTON, 0)], Vec::new());
			let held_cap = tracker.held.capacity();
			let next_cap = tracker.next.capacity();

			tracker.poll_once(|vk| vk == VK_MBUTTON, |_| true, &native);
			assert!(native.push_down(KeybindAction::PushToMute));
			tracker.poll_once(|_| false, |_| true, &native);
			assert!(!native.push_down(KeybindAction::PushToMute));

			assert_eq!(tracker.held.capacity(), held_cap);
			assert_eq!(tracker.next.capacity(), next_cap);
		}

		#[test]
		fn raw_input_listener_registers_and_shuts_down_promptly() {
			let (native, _) = test_native();
			let bindings = vec![(KeybindAction::PushToTalk, KeyChord::new("MouseExtra1", 0))];
			let poller = Poller::start(&bindings, native).expect("mouse listener starts");
			assert!(
				poller.uses_raw_input(),
				"Windows mouse keybinds should use event-driven Raw Input"
			);
			assert!(poller.registers(KeybindAction::PushToTalk, &KeyChord::new("MouseExtra1", 0)));
			let registered = registered_raw_mouse_device()
				.expect("mouse Raw Input device should be registered while listener is active");
			assert!(registered.dwFlags.contains(RIDEV_INPUTSINK));
			assert_eq!(registered.usUsagePage, HID_USAGE_PAGE_GENERIC);
			assert_eq!(registered.usUsage, HID_USAGE_GENERIC_MOUSE);
			let listener_hwnd = registered.hwndTarget;
			let started_drop = Instant::now();
			drop(poller);
			assert!(
				started_drop.elapsed() < Duration::from_secs(2),
				"WM_CLOSE shutdown must wake GetMessageW immediately"
			);
			// Listener must unregister its own HWND on drop so no stale target remains.
			assert!(
				registered_raw_mouse_device()
					.is_none_or(|current| current.hwndTarget != listener_hwnd)
			);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::atomic::{AtomicBool, Ordering};

	#[cfg(target_os = "linux")]
	#[test]
	fn portal_triggers_use_xkb_keysyms() {
		use model::keybinds::{ALT, CTRL, PRIMARY, SHIFT};
		for (key, keysym) in [
			("M", "m"),
			("D", "d"),
			("Num1", "1"),
			("ArrowDown", "Down"),
			("Backspace", "BackSpace"),
			("Enter", "Return"),
			("Space", "space"),
			("PageDown", "Next"),
			("PageUp", "Prior"),
			("Slash", "slash"),
			("Backtick", "grave"),
			("Minus", "minus"),
			("Equals", "equal"),
			("Comma", "comma"),
			("Period", "period"),
			("OpenBracket", "bracketleft"),
			("CloseBracket", "bracketright"),
			("Backslash", "backslash"),
			("Semicolon", "semicolon"),
			("Quote", "apostrophe"),
			("F12", "F12"),
			("Tab", "Tab"),
		] {
			assert_eq!(
				portal_trigger(&KeyChord::new(key, PRIMARY | SHIFT)),
				Some(format!("CTRL+SHIFT+{keysym}"))
			);
		}
		assert_eq!(
			portal_trigger(&KeyChord::new("D", CTRL | ALT)),
			Some("CTRL+ALT+d".into())
		);
		assert_eq!(
			portal_trigger(&KeyChord::new("PageDown", 0)),
			Some("Next".into())
		);
		for chord in [
			KeyChord::default(),
			KeyChord::new("MouseExtra1", ALT),
			KeyChord::new("Num10", ALT),
			KeyChord::new("unknown", ALT),
		] {
			assert_eq!(portal_trigger(&chord), None);
		}
	}

	#[test]
	fn modifier_bindings_have_native_codes_and_plain_keys_stay_focused() {
		for key in [
			"OpenBracket",
			"CloseBracket",
			"OpenCurlyBracket",
			"CloseCurlyBracket",
			"Backslash",
			"IntlBackslash",
			"Semicolon",
			"Colon",
			"Quote",
			"Plus",
			"Pipe",
			"Questionmark",
			"Exclamationmark",
		] {
			assert!(
				native_hotkey(&KeyChord::new(key, model::keybinds::PRIMARY)).is_some(),
				"native hotkey mapping missing for {key}"
			);
		}
		assert!(
			native_hotkey(&KeyChord::new(
				"M",
				model::keybinds::PRIMARY | model::keybinds::SHIFT
			))
			.is_some()
		);
		assert!(native_hotkey(&KeyChord::default()).is_none());
		assert!(native_hotkey(&KeyChord::new("unknown", model::keybinds::PRIMARY)).is_none());
		// Plain letter key stays focused-only so typing is not swallowed
		assert!(native_hotkey(&KeyChord::new("M", 0)).is_none());
		// Standalone navigation and function keys can be registered globally
		assert!(native_hotkey(&KeyChord::new("PageDown", 0)).is_some());
		assert!(native_hotkey(&KeyChord::new("PageUp", 0)).is_some());
		assert!(native_hotkey(&KeyChord::new("Insert", 0)).is_some());
		assert!(native_hotkey(&KeyChord::new("F12", 0)).is_some());
		assert!(native_hotkey(&KeyChord::new("F13", 0)).is_some());
		assert!(native_hotkey(&KeyChord::new("F24", 0)).is_some());
		// Mouse buttons have no native hotkey code.
		assert!(native_hotkey(&KeyChord::new("MouseExtra1", 0)).is_none());
	}

	#[test]
	fn push_to_mute_follows_press_and_release() {
		let input = NativeInput {
			state: Mutex::new(NativeState::default()),
			wake: Arc::new(|| {}),
		};
		input.register(7, KeybindAction::PushToMute);
		input.handle(GlobalHotKeyEvent {
			id: 7,
			state: HotKeyState::Pressed,
		});
		assert!(input.push_down(KeybindAction::PushToMute));
		assert!(!input.push_down(KeybindAction::PushToTalk));
		input.handle(GlobalHotKeyEvent {
			id: 7,
			state: HotKeyState::Released,
		});
		assert!(!input.push_down(KeybindAction::PushToMute));
		assert_eq!(input.take_toggles(), 0);
	}

	#[test]
	fn each_push_key_releases_without_clearing_the_other() {
		let input = NativeInput {
			state: Mutex::new(NativeState::default()),
			wake: Arc::new(|| {}),
		};
		input.register(3, KeybindAction::PushToTalk);
		input.register(5, KeybindAction::PushToTalk);
		for id in [3, 5] {
			input.handle(GlobalHotKeyEvent {
				id,
				state: HotKeyState::Pressed,
			});
		}
		assert!(input.push_down(KeybindAction::PushToTalk));
		input.handle(GlobalHotKeyEvent {
			id: 3,
			state: HotKeyState::Released,
		});
		assert!(input.push_down(KeybindAction::PushToTalk));
		input.handle(GlobalHotKeyEvent {
			id: 5,
			state: HotKeyState::Released,
		});
		assert!(!input.push_down(KeybindAction::PushToTalk));
	}

	#[test]
	fn native_events_wake_and_fold_without_a_queue() {
		let woke = Arc::new(AtomicBool::new(false));
		let wake_flag = woke.clone();
		let input = NativeInput {
			state: Mutex::new(NativeState::default()),
			wake: Arc::new(move || {
				wake_flag.store(true, Ordering::Relaxed);
			}),
		};
		input.register(42, KeybindAction::ToggleMute);
		input.handle(GlobalHotKeyEvent {
			id: 42,
			state: HotKeyState::Pressed,
		});
		assert_eq!(input.take_toggles(), 1);
		assert!(woke.load(Ordering::Relaxed));
	}

	#[test]
	fn native_events_reach_each_live_matching_input() {
		let first = Arc::new(NativeInput {
			state: Mutex::new(NativeState::default()),
			wake: Arc::new(|| {}),
		});
		let second = Arc::new(NativeInput {
			state: Mutex::new(NativeState::default()),
			wake: Arc::new(|| {}),
		});
		first.register(42, KeybindAction::ToggleMute);
		second.register(84, KeybindAction::ToggleDeafen);
		{
			let mut inputs = NATIVE_INPUTS
				.lock()
				.expect("native hotkey targets poisoned");
			inputs.clear();
			inputs.extend([Arc::downgrade(&first), Arc::downgrade(&second)]);
		}

		dispatch_native_event(GlobalHotKeyEvent {
			id: 42,
			state: HotKeyState::Pressed,
		});
		dispatch_native_event(GlobalHotKeyEvent {
			id: 84,
			state: HotKeyState::Pressed,
		});

		assert_eq!(first.take_toggles(), 1);
		assert_eq!(second.take_toggles(), 2);
		NATIVE_INPUTS
			.lock()
			.expect("native hotkey targets poisoned")
			.clear();
	}
}
