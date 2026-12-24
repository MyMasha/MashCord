//! Applies notification device choices to filtered messages, local PowerModule alerts,
//! and explicit call ringing state.
use client_core::{State, auth::AuthState, notifications::LocalAlertKind};
use model::{
	Id, PresenceStatus,
	notification_preferences::{Device, Sound},
};
use std::time::{Duration, Instant};

pub enum Alert {
	Message {
		channel: Id,
		title: String,
		body: String,
		avatar_key: String,
		image_path: Option<String>,
	},
	Local {
		channel: Option<Id>,
		title: String,
		body: String,
		avatar_key: String,
		image_path: Option<String>,
	},
}
#[derive(Default)]
pub struct Runtime {
	sounds: crate::notification_sounds::Sounds,
	/// Push-to-talk blips use their own worker, so a press or release neither cuts off a
	/// message or ring cue nor is cancelled by one.
	ptt_sounds: crate::notification_sounds::Sounds,
	options: Device,
	was_audible: bool,
	ring: Option<((Id, Sound), Instant)>,
	ptt: PttCues,
	badge: Option<u32>,
	badge_check: Option<Instant>,
	badge_state_key: Option<(u64, u64, bool, bool)>,
	badge_mute_expiry: Option<Instant>,
	badge_status: &'static str,
	/// Direct conversations that alerted since they were last read, with the message that
	/// alerted, for one ping per DM.
	pinged_directs: std::collections::BTreeMap<Id, Id>,
}

/// Upper bound on tracked unread direct conversations for one-ping-per-DM suppression.
const MAX_PINGED_DIRECTS: usize = 512;

/// With one ping per direct conversation, keeps a conversation quiet after its first alert
/// until its read marker reaches that message; returns whether this notification stays
/// silent. `read` returns `None` if the conversation no longer exists, or `Some(marker)`
/// with its last read message, if known. Checking records nothing; [`record_ping`] does
/// once an alert or sound was actually produced.
fn quiet_repeat(
	pinged: &mut std::collections::BTreeMap<Id, Id>,
	(direct, channel): (bool, Id),
	read: impl Fn(Id) -> Option<Option<Id>>,
) -> bool {
	pinged.retain(|channel, first| {
		read(*channel).is_some_and(|marker| marker.is_none_or(|marker| marker < *first))
	});
	direct && pinged.contains_key(&channel)
}

/// Marks a direct conversation as having alerted with `message`, keeping its first alert.
fn record_ping(
	pinged: &mut std::collections::BTreeMap<Id, Id>,
	(direct, channel, message): (bool, Id, Id),
) {
	if direct {
		if !pinged.contains_key(&channel)
			&& pinged.len() >= MAX_PINGED_DIRECTS
			&& let Some(oldest) = pinged
				.iter()
				.min_by_key(|(_, first)| **first)
				.map(|(id, _)| *id)
		{
			pinged.remove(&oldest);
		}
		pinged.entry(channel).or_insert(message);
	}
}
/// Push-to-talk edges: one start cue per press and one stop cue per release.
#[derive(Default)]
struct PttCues {
	active: bool,
}
impl PttCues {
	/// `mode` is the push-to-talk setting, `in_call` a live voice session and `held` the key.
	/// A state without a live push-to-talk session resets silently: ending the call or turning
	/// the mode off while holding is not a key release and must not cue.
	fn update(&mut self, mode: bool, in_call: bool, held: bool) -> Option<Sound> {
		if !(mode && in_call) {
			self.active = false;
			return None;
		}
		let active = std::mem::replace(&mut self.active, held);
		(active != held).then_some(if held {
			Sound::PttStart
		} else {
			Sound::PttStop
		})
	}
}
impl Runtime {
	/// Unread mentions and direct messages as last counted for the app badge; zero while the
	/// badge is off.
	pub fn pings(&self) -> u32 {
		self.badge.unwrap_or(0)
	}
	fn ring_cue(&mut self, ringing: Option<(Id, Sound)>, now: Instant) -> Option<Sound> {
		if self.ring.map(|(key, _)| key) != ringing {
			if self.ring.is_some() {
				self.sounds.stop();
			}
			self.ring = ringing.map(|key| (key, now));
			return ringing.map(|(_, cue)| cue);
		}
		if let Some(((_, cue), played)) = &mut self.ring {
			let interval = if *cue == Sound::OutgoingRing {
				crate::notification_sounds::OUTGOING_RING_INTERVAL
			} else {
				crate::notification_sounds::RING_INTERVAL
			};
			if now.duration_since(*played) >= interval {
				*played = now;
				return Some(*cue);
			}
		}
		None
	}
	/// Plays one local push-to-talk cue per key edge. Direct playback keeps the cue in the
	/// frame that saw the key change, leaves the settings-preview slot to previews and uses
	/// the PTT worker so an ordinary cue cannot cancel it.
	pub fn ptt(
		&mut self,
		mode: bool,
		in_call: bool,
		held: bool,
		options: Device,
		ctx: &eframe::egui::Context,
	) {
		if let Some(cue) = self.ptt.update(mode, in_call, held)
			&& options.allows(cue)
		{
			self.ptt_sounds.play(cue, options.volume, ctx);
		}
	}
	pub fn clear(&mut self, window: &winit::window::Window) {
		self.sounds.stop();
		self.ptt_sounds.stop();
		self.ring = None;
		if self.badge.is_some_and(|count| count > 0) {
			let _ = platform::badge::set(window, 0);
		}
		self.badge = None;
		self.badge_check = None;
		self.badge_state_key = None;
		self.badge_mute_expiry = None;
		// Another account may sign in next; its conversations start without alert history.
		self.pinged_directs.clear();
	}
	/// Returns a coalesced desktop alert request. Sound is independent of desktop alerts.
	pub fn poll(
		&mut self,
		state: &mut State,
		ui: &mut ui::MessagingUi,
		window: &winit::window::Window,
		ctx: &eframe::egui::Context,
		fixture: bool,
	) -> Option<Alert> {
		let live = !fixture && !state.demo && state.auth == AuthState::Authenticated;
		let streamer_active = ui.streamer_mode_active();
		let dnd = ui.own_presence.status == PresenceStatus::DoNotDisturb;
		let desktop_allowed = live
			&& !dnd && !ui.auto_dnd_active
			&& !(streamer_active && ui.streamer_mode.streamer_disable_notifications);
		let sound_allowed = live
			&& !dnd && !ui.auto_dnd_active
			&& !(streamer_active && ui.streamer_mode.streamer_disable_sounds);
		let options = ui.notification_options;
		let badges = platform::badge::supported() && options.unread_badge;
		if options != self.options || (self.was_audible && !sound_allowed) {
			self.sounds.stop();
			self.ptt_sounds.stop();
			self.options = options;
		}
		self.was_audible = sound_allowed;
		let focused = ctx.input(|i| {
			i.focused
				&& i.viewport().visible() != Some(false)
				&& i.viewport().minimized != Some(true)
		});
		let incoming = state.voice.incoming.filter(|id| {
			sound_allowed && state.notification_allowed(*id) && options.allows(Sound::IncomingRing)
		});
		// Dialing is explicit local feedback, like mute/camera cues; DND only silences alerts.
		let outgoing = state.outgoing_ring().filter(|_| {
			live && !(streamer_active && ui.streamer_mode.streamer_disable_sounds)
				&& options.allows(Sound::OutgoingRing)
		});
		let ringing = incoming
			.map(|id| (id, Sound::IncomingRing))
			.or_else(|| outgoing.map(|id| (id, Sound::OutgoingRing)));
		let (alert, sound) = self.deliver(
			state,
			ui,
			desktop_allowed,
			sound_allowed,
			focused,
			ringing,
			Instant::now(),
		);
		if self.ring.is_some() {
			ctx.request_repaint_after(Duration::from_millis(250));
		}
		if let Some(sound) = sound {
			self.sounds.play(sound, options.volume, ctx);
		}
		// Recount only when unread/mute state changed (or a timed mute lapsed), and only
		// schedule a trailing 1 s wake when state actually changed during the throttle window.
		let now = Instant::now();
		let state_key = (state.generation, state.revision, live, badges);
		let state_changed = self.badge_state_key != Some(state_key);
		let mute_expired = self.badge_mute_expiry.is_some_and(|expiry| now >= expiry);
		let since = self
			.badge_check
			.map(|time| now.saturating_duration_since(time));
		if !badges || !live {
			if state_changed || self.badge.is_some_and(|count| count > 0) {
				self.badge_check = Some(now);
				self.badge_state_key = Some(state_key);
				self.badge_mute_expiry = None;
				if platform::badge::supported() && self.badge != Some(0) {
					self.badge_status = platform::badge::set(window, 0).err().unwrap_or("");
					self.badge = Some(0);
				}
			}
		} else if state_changed || mute_expired {
			if since.is_none_or(|elapsed| elapsed >= Duration::from_secs(1)) {
				self.badge_check = Some(now);
				self.badge_state_key = Some(state_key);
				let pings = badge_count(state);
				if platform::badge::supported() && self.badge != Some(pings) {
					self.badge_status = platform::badge::set(window, pings).err().unwrap_or("");
					self.badge = Some(pings);
				}
				// A lapsing timed mute changes the count without any other activity.
				if let Some(expiry) = state.next_mute_expiry() {
					self.badge_mute_expiry = Some(now + expiry);
					ctx.request_repaint_after(expiry);
				} else {
					self.badge_mute_expiry = None;
				}
			} else if let Some(elapsed) = since {
				ctx.request_repaint_after(Duration::from_secs(1).saturating_sub(elapsed));
			}
		}
		let ptt_error = self.ptt_sounds.error();
		let sound_status = if !ptt_error.is_empty() {
			ptt_error
		} else if self.sounds.status().is_empty() {
			self.ptt_sounds.status()
		} else {
			self.sounds.status()
		};
		ui.notification_sound_status = if sound_status.is_empty() {
			self.badge_status
		} else {
			sound_status
		};
		alert
	}
	/// Turns queued message notifications, local PowerModule alerts, the call ringtone,
	/// and a settings preview into at most one desktop alert and one sound, and records
	/// which direct conversations used up their one ping.
	#[allow(clippy::too_many_arguments)]
	fn deliver(
		&mut self,
		state: &mut State,
		ui: &mut ui::MessagingUi,
		desktop_allowed: bool,
		sound_allowed: bool,
		focused: bool,
		ringing: Option<(Id, Sound)>,
		now: Instant,
	) -> (Option<Alert>, Option<Sound>) {
		let options = ui.notification_options;
		let mut alert = None;
		let mut sound = None;
		let one_ping = ui.interface_tweak_on(extensions::InterfaceTweak::OnePingPerDirectMessage);
		if !one_ping {
			self.pinged_directs.clear();
		}
		// Alerts and sounds in one poll coalesce to the last eligible one of each; only the
		// conversations behind those use up their one ping.
		let (mut alerted, mut sounded) = (None, None);
		while let Some(notification) = state.take_notification() {
			let current = focused && ui.viewing_latest(notification.channel);
			let cue = if current {
				Sound::CurrentChannel
			} else {
				Sound::Message
			};
			let desktop = desktop_allowed && ui.notifications_enabled && !current;
			let audio = sound_allowed && options.allows(cue);
			let key = (
				notification.is_direct(),
				notification.channel,
				notification.message,
			);
			if !(desktop || audio)
				|| one_ping
					&& quiet_repeat(&mut self.pinged_directs, (key.0, key.1), |id| {
						state
							.channels
							.iter()
							.any(|channel| channel.id == id)
							.then(|| state.read_marker(id).flatten())
					}) {
				continue;
			}
			if desktop {
				let image_path = state.user.as_ref().and_then(|user| {
					crate::avatars::notification_image_path(user.id, &notification.avatar_key)
				});
				alert = Some(Alert::Message {
					channel: notification.channel,
					title: notification.sender,
					body: notification.preview,
					avatar_key: notification.avatar_key,
					image_path,
				});
				alerted = Some(key);
			}
			if audio {
				sound = Some(cue);
				sounded = Some((key, cue));
			}
		}
		while let Some(local) = state.take_local_alert() {
			let image_path = (!local.avatar_key.is_empty())
				.then(|| {
					state.user.as_ref().and_then(|user| {
						crate::avatars::notification_image_path(user.id, &local.avatar_key)
					})
				})
				.flatten();
			match local.kind {
				LocalAlertKind::KeywordMatch => {
					let current = focused && local.channel.is_some_and(|ch| ui.viewing_latest(ch));
					if current {
						continue;
					}
					if desktop_allowed && ui.notifications_enabled {
						alert = Some(match local.channel {
							Some(channel) => Alert::Message {
								channel,
								title: local.title,
								body: local.body,
								avatar_key: local.avatar_key,
								image_path,
							},
							None => Alert::Local {
								channel: None,
								title: local.title,
								body: local.body,
								avatar_key: local.avatar_key,
								image_path,
							},
						});
					}
					if sound_allowed && options.allows(Sound::Message) {
						sound = Some(Sound::Message);
					}
				}
				LocalAlertKind::FriendOnline
				| LocalAlertKind::StreamStarted
				| LocalAlertKind::FriendRemoved
				| LocalAlertKind::GuildRemoved => {
					if desktop_allowed && ui.notification_extras.in_app_toasts {
						ui.toasts.push(
							ui::design::Level::Info,
							format!("{}: {}", local.title, local.body),
						);
					}
					if desktop_allowed && ui.notifications_enabled {
						alert = Some(Alert::Local {
							channel: local.channel,
							title: local.title,
							body: local.body,
							avatar_key: local.avatar_key,
							image_path,
						});
					}
					if sound_allowed && options.allows(Sound::Message) {
						sound = Some(Sound::Message);
					}
				}
			}
		}
		// A ringtone or preview chosen below replaces the message sound and its attribution.
		if let Some(cue) = self.ring_cue(ringing, now) {
			sound = Some(cue);
			sounded = None;
		}
		// Explicit previews are allowed in the offline demo and intentionally ignore automatic mute choices.
		if let Some(preview) = ui.notification_preview.take() {
			sound = Some(preview);
			sounded = None;
		}
		// Only the alert shown and a message sound that actually plays use up a
		// conversation's one ping.
		if one_ping {
			for key in alerted.into_iter().chain(sounded.map(|(key, _)| key)) {
				record_ping(&mut self.pinged_directs, key);
			}
		}
		(alert, sound)
	}
}

fn badge_count(state: &State) -> u32 {
	state
		.channels
		.iter()
		.try_fold(0u32, |total, channel| {
			if total >= 100 {
				return None;
			}
			let count = state.mention_count(channel.id);
			if count == 0 {
				return Some(total);
			}
			let muted = if channel.guild.is_some() {
				state.muted_for_guild_rail(channel)
			} else {
				state.dm_muted(channel.id) == Some(true)
			};
			Some(if muted {
				total
			} else {
				total.saturating_add(count).min(100)
			})
		})
		.unwrap_or(100)
}

#[cfg(any(test, all(debug_assertions, feature = "demo")))]
pub fn debug_badge_check() {
	use client_core::{Envelope, Event, notifications};
	let mut state = test_support::demo_state();
	state.read_state.reset();
	state.apply(Envelope {
		generation: state.generation,
		event: Event::ReadState(client_core::read_state::Event::Snapshot {
			entries: Some(vec![(Id(20), None, 3), (Id(22), None, 4)]),
			version: Some(1),
			partial: false,
		}),
	});
	assert_eq!(badge_count(&state), 7);
	for (guild, channels, muted, expected) in [
		(None, vec![(Id(22), Some(true), None)], false, 3),
		(Some(Id(10)), vec![(Id(20), Some(true), None)], false, 0),
		(None, vec![(Id(22), Some(false), None)], false, 4),
		(Some(Id(10)), vec![(Id(23), Some(true), None)], false, 4),
		(Some(Id(10)), vec![], true, 4),
		(Some(Id(10)), vec![], false, 7),
	] {
		state
			.apply_notification_preferences(notifications::Event::Settings {
				entries: vec![notifications::Setting {
					guild,
					muted: Some(muted),
					channels,
					overrides_known: true,
					..Default::default()
				}],
				replace: false,
			})
			.unwrap();
		assert_eq!(badge_count(&state), expected);
	}
	assert_eq!(state.mention_count(Id(20)), 3);
	assert_eq!(state.mention_count(Id(22)), 4);
	state
		.channels
		.iter_mut()
		.find(|c| c.id == Id(22))
		.unwrap()
		.kind = 3;
	for (until, expected) in [(i64::MAX, 3), (1, 7)] {
		state
			.apply_notification_preferences(notifications::Event::Settings {
				entries: vec![notifications::Setting {
					guild: None,
					muted: Some(false),
					channels: vec![(Id(22), Some(true), None)],
					channel_mute_until: vec![(Id(22), until)],
					..Default::default()
				}],
				replace: false,
			})
			.unwrap();
		assert_eq!(badge_count(&state), expected);
		assert_eq!(state.next_mute_expiry().is_some(), until == i64::MAX);
	}
	state.apply(Envelope {
		generation: state.generation,
		event: Event::ReadState(client_core::read_state::Event::Snapshot {
			entries: Some(vec![(Id(20), None, u32::MAX), (Id(22), None, 4)]),
			version: Some(2),
			partial: false,
		}),
	});
	assert_eq!(badge_count(&state), 100);
	println!("Notification badge debug check passed: mutes, expiry, unmute and count cap.");
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Feeds real direct and server messages through delivery with one ping per DM: a DM
	/// alerts once until read while a server mention alerts every time, a DM silenced by Do
	/// Not Disturb does not use up its ping, and a settings preview that replaces a DM's
	/// sound leaves the DM eligible.
	#[test]
	fn one_ping_delivery_follows_real_messages_dnd_and_previews() {
		use client_core::{Envelope, Event, notifications, read_state};
		let mut state = test_support::demo_state();
		let owner = state.user.clone().unwrap();
		let dm = state
			.channels
			.iter()
			.find(|c| c.guild.is_none() && c.kind == 1)
			.expect("demo has a one-to-one DM")
			.clone();
		let friend = dm.recipients[0].clone();
		let server = state
			.channels
			.iter()
			.find(|c| c.guild.is_some() && c.kind == 0)
			.expect("demo has a server text channel")
			.clone();
		state
			.apply_notification_preferences(notifications::Event::Settings {
				entries: vec![notifications::Setting {
					guild: server.guild,
					muted: Some(false),
					level: Some(1),
					..Default::default()
				}],
				replace: true,
			})
			.unwrap();
		state
			.apply_notification_preferences(notifications::Event::Presence(Some(false)))
			.unwrap();
		let mut next = 9_000_000_000u64;
		let mut send = |state: &mut State, channel: Id| {
			next += 1;
			let mut message = test_support::message(next, channel);
			message.author = friend.clone();
			if channel == server.id {
				message.mentions = vec![owner.clone()];
			}
			state.apply(Envelope {
				generation: state.generation,
				event: Event::Message(message),
			});
			Id(next)
		};
		let mut ui = ui::MessagingUi::default();
		ui.notifications_enabled = true;
		ui.set_interface_tweaks([extensions::InterfaceTweak::OnePingPerDirectMessage].into());
		let now = Instant::now();
		let mut runtime = Runtime::default();
		let deliver =
			|runtime: &mut Runtime, state: &mut State, ui: &mut ui::MessagingUi, audible: bool| {
				let (alert, sound) = runtime.deliver(state, ui, audible, audible, false, None, now);
				(alert.is_some(), sound)
			};
		let first = send(&mut state, dm.id);
		assert_eq!(
			deliver(&mut runtime, &mut state, &mut ui, true),
			(true, Some(Sound::Message))
		);
		send(&mut state, dm.id);
		assert_eq!(
			deliver(&mut runtime, &mut state, &mut ui, true),
			(false, None),
			"an unread DM stays quiet"
		);
		for _ in 0..2 {
			send(&mut state, server.id);
			assert_eq!(
				deliver(&mut runtime, &mut state, &mut ui, true),
				(true, Some(Sound::Message)),
				"server mentions alert every time"
			);
		}
		state
			.apply_read_state(read_state::Event::Ack {
				channel: dm.id,
				message: Some(first),
				manual: true,
				mention_count: Some(0),
				version: None,
			})
			.unwrap();
		send(&mut state, dm.id);
		assert_eq!(
			deliver(&mut runtime, &mut state, &mut ui, true),
			(true, Some(Sound::Message)),
			"reading the DM re-arms its ping"
		);

		// Do Not Disturb drops the alert without spending the DM's ping.
		let mut runtime = Runtime::default();
		send(&mut state, dm.id);
		assert_eq!(
			deliver(&mut runtime, &mut state, &mut ui, false),
			(false, None)
		);
		send(&mut state, dm.id);
		assert_eq!(
			deliver(&mut runtime, &mut state, &mut ui, true),
			(true, Some(Sound::Message)),
			"the first audible DM after Do Not Disturb alerts"
		);

		// With desktop alerts off, a preview with the same cue replaces the DM's sound and
		// leaves the DM eligible for its next message.
		let mut runtime = Runtime::default();
		ui.notifications_enabled = false;
		ui.notification_preview = Some(Sound::Message);
		send(&mut state, dm.id);
		assert_eq!(
			deliver(&mut runtime, &mut state, &mut ui, true),
			(false, Some(Sound::Message))
		);
		send(&mut state, dm.id);
		assert_eq!(
			deliver(&mut runtime, &mut state, &mut ui, true),
			(false, Some(Sound::Message)),
			"the DM still sounds after the preview"
		);
		send(&mut state, dm.id);
		assert_eq!(
			deliver(&mut runtime, &mut state, &mut ui, true),
			(false, None),
			"the DM's own sound used up its ping"
		);
	}

	#[test]
	fn muted_conversations_do_not_count_toward_native_badge() {
		debug_badge_check();
	}

	/// Checks that one ping per DM silences repeats until the conversation is read through the
	/// alerting message, leaves server channels alone, tracks each conversation separately and
	/// records nothing for a notification that was checked but never alerted.
	#[test]
	fn one_ping_per_direct_message_waits_for_read() {
		let mut pinged = std::collections::BTreeMap::new();
		let mut read = std::collections::BTreeMap::<Id, Id>::new();
		let mut open = std::collections::BTreeSet::from([Id(1), Id(2), Id(3)]);
		let check = |pinged: &mut std::collections::BTreeMap<Id, Id>,
		             open: &std::collections::BTreeSet<Id>,
		             read: &std::collections::BTreeMap<Id, Id>,
		             direct,
		             channel| {
			let open = open.clone();
			let read = read.clone();
			quiet_repeat(pinged, (direct, Id(channel)), move |id| {
				open.contains(&id).then(|| read.get(&id).copied())
			})
		};
		// A checked notification that a later one replaced in the same poll leaves no mark.
		assert!(!check(&mut pinged, &open, &read, true, 1));
		assert!(
			!check(&mut pinged, &open, &read, true, 1),
			"an unalerted DM stays eligible"
		);
		// The rest of the scenario alerts every eligible notification.
		let quiet = |pinged: &mut std::collections::BTreeMap<Id, Id>,
		             open: &std::collections::BTreeSet<Id>,
		             read: &std::collections::BTreeMap<Id, Id>,
		             direct,
		             channel,
		             message| {
			let quiet = check(pinged, open, read, direct, channel);
			if !quiet {
				record_ping(pinged, (direct, Id(channel), Id(message)));
			}
			quiet
		};
		assert!(
			!quiet(&mut pinged, &open, &read, true, 1, 100),
			"first DM message alerts"
		);
		assert!(
			quiet(&mut pinged, &open, &read, true, 1, 101),
			"repeat stays quiet"
		);
		assert!(
			!quiet(&mut pinged, &open, &read, true, 2, 102),
			"another DM alerts"
		);
		assert!(
			!quiet(&mut pinged, &open, &read, false, 3, 103),
			"server channel alerts"
		);
		assert!(
			!quiet(&mut pinged, &open, &read, false, 3, 104),
			"server repeats alert"
		);
		read.insert(Id(1), Id(99));
		assert!(
			quiet(&mut pinged, &open, &read, true, 1, 105),
			"read before the alert keeps quiet"
		);
		read.insert(Id(1), Id(101));
		assert!(
			!quiet(&mut pinged, &open, &read, true, 1, 106),
			"reading through it resets"
		);
		assert!(
			quiet(&mut pinged, &open, &read, true, 1, 107),
			"then quiet again"
		);
		// Closing a DM prunes its entry instead of pinning it forever.
		open.remove(&Id(2));
		assert!(quiet(&mut pinged, &open, &read, true, 1, 108));
		assert!(!pinged.contains_key(&Id(2)));
		// Tracked direct channels stay bounded by evicting the oldest alerted message.
		let mut capped = std::collections::BTreeMap::new();
		for index in 1..=(MAX_PINGED_DIRECTS as u64 + 10) {
			record_ping(&mut capped, (true, Id(index), Id(index * 10)));
		}
		assert_eq!(capped.len(), MAX_PINGED_DIRECTS);
		assert!(!capped.contains_key(&Id(1)));
		assert!(capped.contains_key(&Id(MAX_PINGED_DIRECTS as u64 + 10)));
	}

	#[test]
	fn ringtone_timer_repeats_each_cue_and_stops_on_clear() {
		let mut runtime = Runtime::default();
		let now = Instant::now();
		let outgoing = Some((Id(2), Sound::OutgoingRing));
		assert_eq!(runtime.ring_cue(outgoing, now), Some(Sound::OutgoingRing));
		assert_eq!(
			runtime.ring_cue(outgoing, now + Duration::from_secs(2)),
			None
		);
		assert_eq!(
			runtime.ring_cue(outgoing, now + Duration::from_secs(3)),
			Some(Sound::OutgoingRing)
		);
		let incoming = Some((Id(2), Sound::IncomingRing));
		assert_eq!(
			runtime.ring_cue(incoming, now + Duration::from_secs(3)),
			Some(Sound::IncomingRing)
		);
		assert_eq!(
			runtime.ring_cue(incoming, now + Duration::from_secs(6)),
			None
		);
		assert_eq!(
			runtime.ring_cue(incoming, now + Duration::from_secs(9)),
			Some(Sound::IncomingRing)
		);
		assert_eq!(runtime.ring_cue(None, now + Duration::from_secs(9)), None);
		assert!(runtime.ring.is_none());
		assert_eq!(runtime.ring_cue(None, now + Duration::from_secs(15)), None);
	}

	#[test]
	fn push_to_talk_cues_fire_once_per_press_and_release() {
		let mut cues = PttCues::default();
		assert_eq!(cues.update(true, true, false), None);
		assert_eq!(cues.update(true, true, true), Some(Sound::PttStart));
		for _ in 0..50 {
			assert_eq!(cues.update(true, true, true), None);
		}
		assert_eq!(cues.update(true, true, false), Some(Sound::PttStop));
		assert_eq!(cues.update(true, true, false), None);
		// Ending the call while held or turning the mode off is not a key release.
		assert_eq!(cues.update(true, true, true), Some(Sound::PttStart));
		assert_eq!(cues.update(true, false, true), None);
		assert_eq!(cues.update(true, true, false), None);
		// Held while connecting stays silent; becoming live mid-hold starts transmission.
		assert_eq!(cues.update(true, false, true), None);
		assert_eq!(cues.update(true, false, true), None);
		assert_eq!(cues.update(true, true, true), Some(Sound::PttStart));
		assert_eq!(cues.update(true, true, true), None);
		assert_eq!(cues.update(true, true, false), Some(Sound::PttStop));
		assert_eq!(cues.update(true, true, true), Some(Sound::PttStart));
		assert_eq!(cues.update(false, true, false), None);
		assert_eq!(cues.update(true, true, false), None);
	}

	#[test]
	fn keyword_notify_and_power_module_alerts_respect_mutes_dnd_and_granular_streamer_mode() {
		use client_core::{
			Envelope, Event,
			notifications::{self, LocalNotificationConfig},
			permissions, presence, user_actions, voice,
		};

		let mut state = test_support::demo_state();
		let server = state
			.channels
			.iter()
			.find(|c| c.guild.is_some() && c.kind == 0)
			.expect("demo has a server text channel")
			.clone();
		let dm = state
			.channels
			.iter()
			.find(|c| c.guild.is_none() && c.kind == 1)
			.expect("demo has a DM")
			.clone();
		let friend = dm.recipients[0].clone();

		state
			.apply_notification_preferences(notifications::Event::Settings {
				entries: vec![notifications::Setting {
					guild: server.guild,
					muted: Some(false),
					level: Some(1), // Only @mentions
					..Default::default()
				}],
				replace: true,
			})
			.unwrap();
		state
			.apply_notification_preferences(notifications::Event::Presence(Some(false)))
			.unwrap();
		state.apply(Envelope {
			generation: state.generation,
			event: Event::UserAction(user_actions::Event::Friends(Some(vec![(
				friend.clone(),
				"demo_friend".into(),
			)]))),
		});
		state.apply(Envelope {
			generation: state.generation,
			event: Event::UserAction(user_actions::Event::Relationships(Some(vec![]))),
		});
		state.set_local_notification_config(LocalNotificationConfig {
			keyword_notify: true,
			keyword_patterns: vec!["deploy*prod".into(), "urgent".into()],
			friend_notifications: true,
			stream_notifications: true,
			relationship_notifier: true,
		});

		let mut ui = ui::MessagingUi::default();
		ui.notifications_enabled = true;
		let now = Instant::now();
		let mut runtime = Runtime::default();

		// 1. Background keyword match in mentions-only channel fires desktop alert + sound.
		let mut msg = test_support::message(9_100_000_001, server.id);
		msg.author = friend.clone();
		msg.content = "We are about to DEPLOY to PROD right now".into();
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Message(msg),
		});
		let (alert, sound) = runtime.deliver(&mut state, &mut ui, true, true, false, None, now);
		assert!(matches!(
			alert,
			Some(Alert::Message { channel, ref title, .. }) if channel == server.id && title.contains("deploy*prod")
		));
		assert_eq!(sound, Some(Sound::Message));

		// 2. Non-matching message produces nothing.
		let mut msg2 = test_support::message(9_100_000_002, server.id);
		msg2.author = friend.clone();
		msg2.content = "Just saying hello".into();
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Message(msg2),
		});
		let (alert, sound) = runtime.deliver(&mut state, &mut ui, true, true, false, None, now);
		assert!(alert.is_none() && sound.is_none());

		// 3. Granular Streamer Mode: notifications blocked while sounds still play (and vice versa).
		let mut msg3 = test_support::message(9_100_000_003, server.id);
		msg3.author = friend.clone();
		msg3.content = "URGENT ping".into();
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Message(msg3),
		});
		let (alert, sound) = runtime.deliver(&mut state, &mut ui, false, true, false, None, now);
		assert!(alert.is_none());
		assert_eq!(sound, Some(Sound::Message));

		// 4. Muted channel suppresses KeywordNotify.
		state
			.apply_notification_preferences(notifications::Event::Settings {
				entries: vec![notifications::Setting {
					guild: server.guild,
					muted: Some(true),
					level: Some(1),
					..Default::default()
				}],
				replace: true,
			})
			.unwrap();
		let mut msg4 = test_support::message(9_100_000_004, server.id);
		msg4.author = friend.clone();
		msg4.content = "URGENT muted".into();
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Message(msg4),
		});
		let (alert, sound) = runtime.deliver(&mut state, &mut ui, true, true, false, None, now);
		assert!(alert.is_none() && sound.is_none());

		// 5. FriendNotifications emits FriendOnline alert when friend transitions online.
		state.apply(Envelope {
			generation: state.generation,
			event: Event::DirectPresence(vec![presence::Update {
				user: friend.id,
				avatar: model::Patch::Absent,
				status: model::Patch::Value("offline".into()),
				custom_status: model::Patch::Null,
				activities: model::Patch::Null,
				clients: model::Patch::Null,
			}]),
		});
		state.apply(Envelope {
			generation: state.generation,
			event: Event::DirectPresence(vec![presence::Update {
				user: friend.id,
				avatar: model::Patch::Absent,
				status: model::Patch::Value("online".into()),
				custom_status: model::Patch::Null,
				activities: model::Patch::Null,
				clients: model::Patch::Null,
			}]),
		});
		let (alert, _) = runtime.deliver(&mut state, &mut ui, true, true, false, None, now);
		assert!(matches!(
			alert,
			Some(Alert::Local { ref title, .. }) if title.contains("online")
		));

		// 6. StreamNotifications emits StreamStarted alert on streaming false -> true.
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Voice(voice::Event::State {
				guild: server.guild,
				channel: Some(server.id),
				user: friend.id,
				member: None,
				request: None,
				negotiation_revision: None,
				session: None,
				muted: false,
				deafened: false,
				server_muted: false,
				server_deafened: false,
				video: false,
				streaming: true,
			}),
		});
		let (alert, _) = runtime.deliver(&mut state, &mut ui, true, true, false, None, now);
		assert!(matches!(
			alert,
			Some(Alert::Local { ref title, .. }) if title.contains("started streaming")
		));

		// 7. RelationshipNotifier emits FriendRemoved on unexpected removal.
		state.apply(Envelope {
			generation: state.generation,
			event: Event::UserAction(user_actions::Event::Friend {
				user: friend.id,
				friend: false,
				profile: None,
			}),
		});
		let (alert, _) = runtime.deliver(&mut state, &mut ui, true, true, false, None, now);
		assert!(matches!(
			alert,
			Some(Alert::Local { ref title, .. }) if title == "Friend removed"
		));

		// 8. RelationshipNotifier emits GuildRemoved on unexpected guild removal (not outage/self-leave).
		let guild_id = server.guild.expect("server channel has guild");
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Permissions(permissions::Event::UnavailableGuild(guild_id)),
		});
		let (alert, _) = runtime.deliver(&mut state, &mut ui, true, true, false, None, now);
		assert!(matches!(
			alert,
			Some(Alert::Local { ref title, .. }) if title == "Removed from server"
		));

		// 9. Do Not Disturb suppresses local power-module alerts.
		state
			.apply_notification_preferences(notifications::Event::Presence(Some(true)))
			.unwrap();
		state.apply(Envelope {
			generation: state.generation,
			event: Event::UserAction(user_actions::Event::Friend {
				user: friend.id,
				friend: false,
				profile: None,
			}),
		});
		let (alert, sound) = runtime.deliver(&mut state, &mut ui, true, true, false, None, now);
		assert!(alert.is_none() && sound.is_none());
	}
}
