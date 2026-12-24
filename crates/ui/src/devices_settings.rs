//! Active logged-in devices/sessions settings page backed by `/auth/sessions`.
use crate::{MessagingUi, design, i18n::translate as tr, icons};
use client_core::{Command, State};
use egui::RichText;
use model::user_settings::AuthSession;

#[derive(Default)]
pub(super) struct DevicesUi {
	pub requested: bool,
	generation: u64,
	confirm_logout_one: Option<String>,
	confirm_logout_all: bool,
}

fn device_icon(session: &AuthSession) -> icons::Icon {
	let os = session.os.to_ascii_lowercase();
	let platform = session.platform.to_ascii_lowercase();
	if os.contains("android")
		|| os.contains("ios")
		|| platform.contains("mobile")
		|| platform.contains("iphone")
		|| platform.contains("ipad")
	{
		icons::Icon::DeviceMobile
	} else if platform.contains("web") || platform.contains("browser") {
		icons::Icon::Globe
	} else {
		icons::Icon::Television
	}
}

fn format_last_active(raw: &str) -> String {
	if raw.is_empty() {
		return "—".into();
	}
	if let Ok(parsed) =
		time::OffsetDateTime::parse(raw, &time::format_description::well_known::Rfc3339)
	{
		return crate::local_time::full(parsed);
	}
	raw.to_owned()
}

fn session_title(session: &AuthSession) -> String {
	match (session.os.trim(), session.platform.trim()) {
		("", "") => "Unknown device".into(),
		(os, "") => os.to_owned(),
		("", platform) => platform.to_owned(),
		(os, platform) => format!("{os} · {platform}"),
	}
}

impl MessagingUi {
	pub(super) fn devices_settings(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let page = &mut self.settings.devices;
		if page.generation != state.generation {
			*page = DevicesUi {
				generation: state.generation,
				..Default::default()
			};
		}
		let sess_state = &state.user_settings.sessions;
		if sess_state.items.is_none()
			&& !sess_state.loading
			&& !sess_state.saving
			&& sess_state.error.is_none()
			&& !page.requested
		{
			page.requested = true;
			if let Some(cmd) = state.load_auth_sessions() {
				commands.push(cmd);
			}
		}

		let colors = design::palette(ui);
		let loading = state.user_settings.sessions.loading;
		let saving = state.user_settings.sessions.saving;
		let busy = loading || saving;

		let mut refresh = false;
		ui.horizontal(|ui| {
			if saving {
				ui.label(
					RichText::new(tr("devices-saving"))
						.size(12.5)
						.color(colors.muted),
				);
			}
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				ui.add_enabled_ui(!busy, |ui| {
					if design::button(ui, &tr("devices-refresh"), design::ButtonKind::Outline)
						.clicked()
					{
						refresh = true;
					}
				});
			});
		});

		if let Some(error) = state.user_settings.sessions.error {
			design::notice(ui, design::Level::Error, error);
			if !busy && design::text_action(ui, &tr("devices-retry")).clicked() {
				refresh = true;
			}
		}

		if refresh {
			self.settings.devices.requested = true;
			self.settings.devices.confirm_logout_one = None;
			self.settings.devices.confirm_logout_all = false;
			if let Some(cmd) = state.load_auth_sessions() {
				commands.push(cmd);
			}
			return;
		}

		let Some(items) = state.user_settings.sessions.items.clone() else {
			if loading {
				ui.label(
					RichText::new(tr("devices-loading"))
						.size(13.0)
						.color(colors.muted),
				);
			}
			return;
		};

		if items.is_empty() {
			design::empty_state(
				ui,
				icons::Icon::Television,
				&tr("devices-empty-title"),
				&tr("devices-empty-detail"),
			);
			return;
		}

		let mask_personal =
			self.streamer_mode_active() && self.streamer_mode.streamer_hide_personal;
		let current_sessions: Vec<&AuthSession> = items.iter().filter(|s| s.current).collect();
		let other_sessions: Vec<&AuthSession> = items.iter().filter(|s| !s.current).collect();

		let mut pending_logout: Option<Vec<String>> = None;

		if !current_sessions.is_empty() {
			design::group(ui, &tr("devices-current-device"), |ui| {
				for (idx, session) in current_sessions.iter().enumerate() {
					if idx > 0 {
						design::card_divider(ui);
					}
					self.session_row(ui, session, busy, mask_personal, &mut pending_logout);
				}
			});
		}

		design::group(ui, &tr("devices-other-devices"), |ui| {
			if other_sessions.is_empty() {
				design::hint(ui, &tr("devices-no-other-devices"));
			} else {
				for (idx, session) in other_sessions.iter().enumerate() {
					if idx > 0 {
						design::card_divider(ui);
					}
					ui.push_id(("device-row", &session.id_hash), |ui| {
						self.session_row(ui, session, busy, mask_personal, &mut pending_logout);
					});
				}
			}
		});

		if !other_sessions.is_empty() {
			design::card(ui, |ui| {
				if self.settings.devices.confirm_logout_all {
					ui.horizontal(|ui| {
						ui.label(
							design::medium(ui, tr("devices-logout-all-confirm"), 13.5)
								.color(colors.text_strong),
						);
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							ui.add_enabled_ui(!busy, |ui| {
								if design::button(
									ui,
									&tr("devices-logout-all"),
									design::ButtonKind::Danger,
								)
								.clicked()
								{
									pending_logout = Some(
										other_sessions.iter().map(|s| s.id_hash.clone()).collect(),
									);
								}
								if design::button(
									ui,
									&tr("connections-cancel"),
									design::ButtonKind::Neutral,
								)
								.clicked()
								{
									self.settings.devices.confirm_logout_all = false;
								}
							});
						});
					});
				} else {
					design::row(
						ui,
						"devices-logout-all",
						Some("devices-logout-all-description"),
						|ui| {
							ui.add_enabled_ui(!busy, |ui| {
								if design::button(
									ui,
									&tr("devices-logout-all"),
									design::ButtonKind::Danger,
								)
								.clicked()
								{
									self.settings.devices.confirm_logout_all = true;
									self.settings.devices.confirm_logout_one = None;
								}
							});
						},
					);
				}
			});
		}

		if let Some(hashes) = pending_logout {
			self.settings.devices.confirm_logout_one = None;
			self.settings.devices.confirm_logout_all = false;
			if let Some(cmd) = state.logout_auth_sessions(hashes) {
				commands.push(cmd);
			}
		}
	}

	fn session_row(
		&mut self,
		ui: &mut egui::Ui,
		session: &AuthSession,
		busy: bool,
		mask_personal: bool,
		pending_logout: &mut Option<Vec<String>>,
	) {
		let colors = design::palette(ui);
		let confirming =
			self.settings.devices.confirm_logout_one.as_deref() == Some(session.id_hash.as_str());
		let location = if session.location.is_empty() {
			String::new()
		} else if mask_personal {
			crate::privacy_tools::mask_sensitive_hint(&session.location).to_owned()
		} else {
			session.location.clone()
		};
		let last_active = format_last_active(&session.approx_last_used_time);
		let meta = if location.is_empty() {
			crate::i18n::translate_args("devices-last-active", &[("time", &last_active)])
		} else {
			format!(
				"{location} · {}",
				crate::i18n::translate_args("devices-last-active", &[("time", &last_active)])
			)
		};

		ui.horizontal(|ui| {
			ui.spacing_mut().item_spacing.x = 12.0;
			let (icon_rect, _) =
				ui.allocate_exact_size(egui::Vec2::splat(36.0), egui::Sense::hover());
			ui.painter().rect_filled(icon_rect, 8, colors.base);
			icons::paint(
				ui.painter(),
				device_icon(session),
				icon_rect.shrink(8.0),
				if session.current {
					colors.accent
				} else {
					colors.text_strong
				},
			);
			ui.vertical(|ui| {
				ui.spacing_mut().item_spacing.y = 2.0;
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 6.0;
					ui.label(
						design::semibold(ui, session_title(session), 14.5)
							.color(colors.text_strong),
					);
					if session.current {
						egui::Frame::new()
							.fill(colors.accent.gamma_multiply(0.2))
							.corner_radius(6)
							.inner_margin(egui::Margin::symmetric(6, 1))
							.show(ui, |ui| {
								ui.label(
									design::semibold(ui, tr("devices-current-badge"), 11.0)
										.color(colors.accent),
								);
							});
					}
				});
				ui.label(RichText::new(meta).size(12.5).color(colors.muted));
			});
			if !session.current {
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					ui.add_enabled_ui(!busy, |ui| {
						if confirming {
							if design::button(
								ui,
								&tr("devices-logout-confirm"),
								design::ButtonKind::Danger,
							)
							.clicked()
							{
								*pending_logout = Some(vec![session.id_hash.clone()]);
							}
							if design::button(
								ui,
								&tr("connections-cancel"),
								design::ButtonKind::Neutral,
							)
							.clicked()
							{
								self.settings.devices.confirm_logout_one = None;
							}
						} else if design::button(
							ui,
							&tr("devices-logout"),
							design::ButtonKind::Outline,
						)
						.clicked()
						{
							self.settings.devices.confirm_logout_one =
								Some(session.id_hash.clone());
							self.settings.devices.confirm_logout_all = false;
						}
					});
				});
			}
		});
	}
}
