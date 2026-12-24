//! Timeout, kick and ban confirmations opened from a server member's context menu.
use client_core::{Command, State};
use model::{Id, User, server_admin::Action};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
	Timeout,
	Kick,
	Ban,
}

/// Timeout lengths in seconds, the steps Discord offers (60s..=28d); zero removes the timeout.
const TIMEOUTS: [(u32, &str); 8] = [
	(60, "moderation-duration-60-seconds"),
	(300, "forum-settings-module-5-minutes"),
	(600, "forum-settings-module-10-minutes"),
	(3600, "polls-duration-1-hour"),
	(86_400, "server-invite-expiry-label-1-day"),
	(604_800, "polls-duration-1-week"),
	(
		model::server_admin::MAX_TIMEOUT_SECONDS,
		"moderation-duration-28-days",
	),
	(0, "moderation-remove-timeout"),
];
/// Seconds of the member's recent messages that a ban deletes (None, 1h, 6h, 12h, 24h, 3d, 7d).
pub(crate) const HISTORY: [(u32, &str); 7] = [
	(0, "moderation-delete-none"),
	(3600, "moderation-delete-hour"),
	(21_600, "moderation-delete-6-hours"),
	(43_200, "moderation-delete-12-hours"),
	(86_400, "moderation-delete-day"),
	(259_200, "moderation-delete-3-days"),
	(604_800, "moderation-delete-week"),
];
/// Built-in `BetterBanReasons` presets shared by the ban confirmation dialog and Server Bans tab.
pub(crate) const BAN_REASON_PRESETS: [&str; 4] = [
	"Spam / Scam",
	"Harassment",
	"NSFW / Policy Violation",
	"Raid / Alt Account",
];

/// Enforces Discord's 512-character audit log reason limit and strips control characters.
pub(crate) fn sanitize_ban_reason(reason: &mut String) {
	if reason.chars().any(char::is_control) {
		reason.retain(|ch| !ch.is_control());
	}
	if reason.chars().count() > model::server_admin::MAX_AUDIT_LOG_REASON_CHARS {
		*reason = reason
			.chars()
			.take(model::server_admin::MAX_AUDIT_LOG_REASON_CHARS)
			.collect();
	}
}

/// Renders `BetterBanReasons` quick-select presets and a custom reason input capped at 512 chars.
pub(crate) fn ban_reason_picker(ui: &mut egui::Ui, id_salt: &str, reason: &mut String) {
	let colors = crate::design::palette(ui);
	ui.push_id(id_salt, |ui| {
		crate::dialog::label(ui, "Reason (optional)");
		ui.horizontal_wrapped(|ui| {
			ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
			for preset in BAN_REASON_PRESETS {
				let selected = reason == preset;
				let button =
					egui::Button::new(egui::RichText::new(preset).size(12.0).color(if selected {
						colors.text_strong
					} else {
						colors.text
					}))
					.min_size(egui::vec2(0.0, 26.0))
					.selected(selected);
				if ui.add(button).clicked() {
					*reason = preset.to_owned();
				}
			}
		});
		crate::dialog::input(
			ui,
			egui::TextEdit::singleline(reason)
				.align(egui::Align2::LEFT_CENTER)
				.hint_text(crate::i18n::translate("moderation-reason-placeholder"))
				.char_limit(model::server_admin::MAX_AUDIT_LOG_REASON_CHARS)
				.desired_width(f32::INFINITY),
		);
		sanitize_ban_reason(reason);
		let chars = reason.chars().count();
		ui.label(
			egui::RichText::new(format!(
				"{chars}/{}",
				model::server_admin::MAX_AUDIT_LOG_REASON_CHARS
			))
			.size(11.0)
			.color(colors.muted),
		);
	});
}

impl Kind {
	fn options(self) -> &'static [(u32, &'static str)] {
		match self {
			Self::Timeout => &TIMEOUTS,
			Self::Kick => &[],
			Self::Ban => &HISTORY,
		}
	}
	/// The request for `user` with the option at `choice` selected.
	pub(crate) fn action(self, user: Id, choice: usize, reason: Option<String>) -> Action {
		let seconds = self.options().get(choice).map_or(0, |option| option.0);
		let reason = reason
			.map(|value| value.trim().to_owned())
			.filter(|value| !value.is_empty());
		match self {
			Self::Timeout => Action::Timeout {
				user,
				seconds: (seconds != 0).then_some(seconds),
				reason,
			},
			Self::Kick => Action::Kick { user, reason },
			Self::Ban => Action::Ban {
				user,
				delete_seconds: seconds,
				reason,
			},
		}
	}
	/// The menu row, which is also the dialog title; takes the member's `$name`.
	pub(crate) fn menu_key(self) -> &'static str {
		match self {
			Self::Timeout => "moderation-menu-timeout",
			Self::Kick => "moderation-menu-kick",
			Self::Ban => "moderation-menu-ban",
		}
	}
}

struct Target {
	guild: Id,
	user: User,
	kind: Kind,
	choice: usize,
	reason: String,
	generation: u64,
}

#[derive(Default)]
pub(super) struct Moderation {
	target: Option<Target>,
	/// A request is in flight; its result closes the dialog or becomes `error`.
	submitted: bool,
	error: Option<&'static str>,
	/// The last request may have applied despite its failure, so this dialog must not
	/// repeat it; only a new confirmation opened from the menu may.
	uncertain: bool,
}

/// Parses a `/timeout` duration token (`60s`, `5m`, `10m`, `1h`, `1d`, `1w`, `28d`, `0`/`off`) into a `TIMEOUTS` index.
pub(crate) fn parse_timeout_choice(token: &str) -> Option<usize> {
	let lower = token.trim().to_ascii_lowercase();
	if matches!(lower.as_str(), "0" | "off" | "remove" | "clear" | "none") {
		return Some(TIMEOUTS.len() - 1);
	}
	let (digits, multiplier) = if let Some(n) = lower.strip_suffix('s') {
		(n, 1u64)
	} else if let Some(n) = lower.strip_suffix('m') {
		(n, 60u64)
	} else if let Some(n) = lower.strip_suffix('h') {
		(n, 3600u64)
	} else if let Some(n) = lower.strip_suffix('d') {
		(n, 86_400u64)
	} else {
		let n = lower.strip_suffix('w')?;
		(n, 604_800u64)
	};
	let amount = digits.parse::<u64>().ok().filter(|n| *n > 0)?;
	let seconds = amount.checked_mul(multiplier)?;
	if seconds > u64::from(model::server_admin::MAX_TIMEOUT_SECONDS) {
		return None;
	}
	let choice = if seconds <= 60 {
		0
	} else if seconds <= 300 {
		1
	} else if seconds <= 600 {
		2
	} else if seconds <= 3600 {
		3
	} else if seconds <= 86_400 {
		4
	} else if seconds <= 604_800 {
		5
	} else {
		6
	};
	Some(choice)
}

impl Moderation {
	pub fn open(&mut self, guild: Id, user: User, kind: Kind, state: &State) {
		self.open_prefilled(guild, user, kind, 0, String::new(), state);
	}
	pub fn open_prefilled(
		&mut self,
		guild: Id,
		user: User,
		kind: Kind,
		choice: usize,
		mut reason: String,
		state: &State,
	) {
		if self.submitted {
			return;
		}
		sanitize_ban_reason(&mut reason);
		let options = kind.options();
		let bounded_choice = if options.is_empty() {
			0
		} else {
			choice.min(options.len() - 1)
		};
		*self = Self {
			target: Some(Target {
				guild,
				user,
				kind,
				choice: bounded_choice,
				reason,
				generation: state.generation,
			}),
			..Self::default()
		};
	}
	/// `settings_open` leaves the shared administration state to Server Settings.
	pub fn show(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		commands: &mut Vec<Command>,
		settings_open: bool,
	) {
		if self.submitted && !state.server_admin.pending {
			self.submitted = false;
			self.error = state.server_admin.error;
			self.uncertain = state.server_admin.needs_refresh;
			// The failure and its retry block are kept here, so release the shared state.
			if !settings_open {
				state.close_server_admin();
			}
			if self.error.is_none() {
				self.target = None;
			}
		}
		let Some(target) = &mut self.target else {
			return;
		};
		if target.generation != state.generation {
			*self = Self::default();
			return;
		}
		let (guild, kind) = (target.guild, target.kind);
		let preview_action =
			kind.action(target.user.id, target.choice, Some(target.reason.clone()));
		let ready = !self.submitted
			&& !self.uncertain
			&& !state.server_admin.pending
			&& !state.server_admin.needs_refresh
			&& !state.server_settings.saving
			&& (state.demo
				|| (state.gateway_connected
					&& state.auth == client_core::auth::AuthState::Authenticated))
			&& state.server_admin_action_allowed(guild, &preview_action);
		let confirm = match &preview_action {
			Action::Timeout { seconds: None, .. } => "server-admin-dialog-save",
			Action::Timeout { .. } => "moderation-confirm-timeout",
			Action::Ban { .. } => "moderation-confirm-ban",
			_ => "server-admin-member-menu-kick",
		};
		let (detail, label) = match kind {
			Kind::Timeout => ("moderation-timeout-detail", "polls-creator-duration"),
			Kind::Kick => ("moderation-kick-detail", ""),
			Kind::Ban => ("moderation-ban-detail", "moderation-delete-history"),
		};
		let title = crate::i18n::translate_args(kind.menu_key(), &[("name", &target.user.name)]);
		let error = self.error;
		let choice = &mut target.choice;
		let reason = &mut target.reason;
		let (mut confirmed, mut cancelled) = (false, false);
		let response = crate::dialog::Dialog::new("member-moderation", title)
			.subtitle(crate::i18n::translate(detail))
			.width(460.0)
			.danger()
			.show(ctx, |d| {
				d.content(|ui| {
					ui.spacing_mut().item_spacing.y = 10.0;
					let options = kind.options();
					if let Some(selected) = options.get(*choice) {
						crate::dialog::label(ui, label);
						crate::design::Select::from_id_salt("member-moderation-option")
							.selected_text(crate::i18n::translate(selected.1))
							.width(ui.available_width())
							.show_ui(ui, |ui| {
								for (index, option) in options.iter().enumerate() {
									ui.selectable_value(
										choice,
										index,
										crate::i18n::translate(option.1),
									);
								}
							});
					}
					ban_reason_picker(ui, "member-moderation-reason", reason);
					if let Some(error) = error {
						crate::dialog::notice(ui, crate::dialog::Level::Error, error);
					}
				});
				d.footer(|ui| {
					ui.add_enabled_ui(ready, |ui| {
						confirmed =
							crate::dialog::action(ui, confirm, crate::dialog::Action::Danger)
								.clicked();
					});
					cancelled = crate::dialog::action(
						ui,
						"server-admin-dialog-cancel",
						crate::dialog::Action::Neutral,
					)
					.clicked();
				});
			});
		let action = kind.action(target.user.id, target.choice, Some(target.reason.clone()));
		if confirmed && let Some(command) = state.request_server_admin(guild, action) {
			commands.push(command);
			self.submitted = true;
			self.error = None;
		} else if (cancelled || response.close) && !self.submitted {
			*self = Self::default();
		}
	}
}

#[cfg(test)]
pub(crate) mod tests {
	use super::*;
	use client_core::auth::Failure;
	use egui::{Event, Modifiers, PointerButton, Pos2, Rect};

	fn labels(shape: &egui::Shape, out: &mut Vec<(String, Rect)>) {
		match shape {
			egui::Shape::Text(t) => out.push((
				t.galley.job.text.clone(),
				t.galley.rect.translate(t.pos.to_vec2()),
			)),
			egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| labels(s, out)),
			_ => {}
		}
	}
	struct Harness {
		ctx: egui::Context,
		state: State,
		view: Moderation,
		commands: Vec<Command>,
	}
	impl Harness {
		fn frame(&mut self, events: Vec<Event>) -> Vec<(String, Rect)> {
			let mut output = self.ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(900.0, 700.0))),
					events,
					..Default::default()
				},
				|ui| {
					self.view
						.show(ui.ctx(), &mut self.state, &mut self.commands, false)
				},
			);
			output.textures_delta.clear();
			let mut text = vec![];
			for shape in output.shapes {
				labels(&shape.shape, &mut text);
			}
			text
		}
		/// Clicks the confirming button and returns the request it sent, if any.
		fn confirm(&mut self, label: &str) -> Option<(Id, u64, Action)> {
			let text = self.frame(vec![]);
			let (_, rect) = text
				.iter()
				.find(|(text, _)| text == label)
				.unwrap_or_else(|| panic!("no {label} button in {text:?}"));
			for pressed in [true, false] {
				self.frame(vec![
					Event::PointerMoved(rect.center()),
					Event::PointerButton {
						pos: rect.center(),
						button: PointerButton::Primary,
						pressed,
						modifiers: Modifiers::NONE,
					},
				]);
			}
			match self.commands.pop() {
				Some(Command::ServerAdmin {
					guild,
					request,
					action,
				}) => Some((guild, request, *action)),
				_ => None,
			}
		}
		fn deliver(&mut self, request: u64, result: Result<model::server_admin::Result, Failure>) {
			self.state.apply(client_core::Envelope {
				generation: self.state.generation,
				event: client_core::Event::ServerAdmin(client_core::server_admin::Event {
					guild: Id(10),
					request,
					result,
				}),
			});
		}
	}

	/// You own the synthetic server; Mika is listed in the open channel.
	pub(crate) fn owned_server_with_member() -> (State, User) {
		let mut state = test_support::demo_state();
		let own = state.user.clone().unwrap();
		let mut permissions = test_support::permission_snapshot(&state);
		for guild in &mut permissions.guilds {
			guild.owner = Some(own.id);
		}
		state.apply(client_core::Envelope {
			generation: state.generation,
			event: client_core::Event::Permissions(client_core::permissions::Event::Snapshot(
				permissions,
			)),
		});
		let mika = User {
			id: Id(77),
			name: "Mika".into(),
			..own
		};
		state.members = Some(model::MemberList {
			guild: Some(Id(10)),
			channel: state.selected.unwrap(),
			request: 0,
			start: 0,
			slots: vec![Some(model::MemberSlot::Person(model::Member {
				roles: vec![],
				user: mika.clone(),
				nick: None,
				status: None,
				custom_status: None,
				activities: vec![],
				clients: Default::default(),
			}))],
			total: 1,
			lazy: true,
			freshness: model::Freshness::Fresh,
			groups: vec![],
			ranges: vec![],
		});
		(state, mika)
	}

	#[test]
	fn a_refusal_can_be_retried_but_an_uncertain_result_needs_a_new_confirmation() {
		let (state, mika) = owned_server_with_member();
		let mut h = Harness {
			ctx: egui::Context::default(),
			state,
			view: Moderation::default(),
			commands: vec![],
		};
		h.view.open(Id(10), mika.clone(), Kind::Ban, &h.state);

		let (guild, request, action) = h.confirm("Ban").unwrap();
		assert_eq!(guild, Id(10));
		assert!(matches!(
			action,
			Action::Ban {
				user: Id(77),
				delete_seconds: 0,
				reason: None,
			}
		));
		h.deliver(request, Err(Failure::Forbidden));
		let text = h.frame(vec![]);
		assert!(
			text.iter()
				.any(|(text, _)| text.contains(Failure::Forbidden.label())),
			"the refusal is shown in the dialog: {text:?}"
		);

		// A definite refusal changed nothing, so the same dialog may try again.
		let (_, request, _) = h.confirm("Ban").unwrap();
		h.deliver(request, Err(Failure::Ambiguous));
		assert!(
			h.confirm("Ban").is_none(),
			"a ban that may have applied is not repeated from the same dialog"
		);

		h.view.open(Id(10), mika, Kind::Ban, &h.state);
		let (_, request, _) = h.confirm("Ban").unwrap();
		h.deliver(request, Ok(model::server_admin::Result::Kicked(Id(77))));
		assert!(h.frame(vec![]).is_empty(), "a completed ban closes");
		assert!(!h.state.server_admin.pending && h.state.server_admin.guild.is_none());
	}

	#[test]
	fn better_ban_reasons_preset_selection_and_512_char_bound() {
		let (state, mika) = owned_server_with_member();
		let mut h = Harness {
			ctx: egui::Context::default(),
			state,
			view: Moderation::default(),
			commands: vec![],
		};
		h.view.open(Id(10), mika, Kind::Ban, &h.state);

		// Click the "Spam / Scam" BetterBanReasons preset in the ban dialog.
		let text = h.frame(vec![]);
		let (_, preset_rect) = text
			.iter()
			.find(|(text, _)| text == "Spam / Scam")
			.expect("expected Spam / Scam preset button");
		for pressed in [true, false] {
			h.frame(vec![
				Event::PointerMoved(preset_rect.center()),
				Event::PointerButton {
					pos: preset_rect.center(),
					button: PointerButton::Primary,
					pressed,
					modifiers: Modifiers::NONE,
				},
			]);
		}
		let (_, _, action) = h.confirm("Ban").unwrap();
		assert!(matches!(
			action,
			Action::Ban {
				user: Id(77),
				delete_seconds: 0,
				reason: Some(ref r),
			} if r == "Spam / Scam"
		));

		// Verify 512-char bound and control character stripping.
		let mut overlong = format!("{}\n\r\t{}", "a".repeat(520), "tail");
		sanitize_ban_reason(&mut overlong);
		assert_eq!(
			overlong.chars().count(),
			model::server_admin::MAX_AUDIT_LOG_REASON_CHARS
		);
		assert!(!overlong.chars().any(char::is_control));
	}
}
