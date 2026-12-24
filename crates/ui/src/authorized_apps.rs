//! Authorized OAuth2 applications settings page backed by `/oauth2/tokens`.
use crate::{MessagingUi, design, i18n::translate as tr, icons};
use client_core::{Command, State};
use egui::RichText;
use model::{Id, user_settings::AuthorizedApp};

#[derive(Default)]
pub(super) struct AuthorizedAppsUi {
	pub requested: bool,
	generation: u64,
	confirm_deauth: Option<(Id, String)>,
}

fn scope_label(scope: &str) -> String {
	match scope {
		"identify" => "Access username & avatar".into(),
		"email" => "Access email address".into(),
		"guilds" => "Know which servers you're in".into(),
		"guilds.join" => "Join servers for you".into(),
		"connections" => "Access linked accounts".into(),
		"bot" => "Add a bot to a server".into(),
		"messages.read" => "Read messages in channels".into(),
		"applications.commands" => "Create slash commands".into(),
		"rpc" => "Control local Discord client".into(),
		other => other.replace(['.', '_'], " "),
	}
}

impl MessagingUi {
	pub(super) fn authorized_apps_settings(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let page = &mut self.settings.authorized_apps;
		if page.generation != state.generation {
			*page = AuthorizedAppsUi {
				generation: state.generation,
				..Default::default()
			};
		}
		let app_state = &state.user_settings.authorized_apps;
		if app_state.items.is_none()
			&& !app_state.loading
			&& !app_state.saving
			&& app_state.error.is_none()
			&& !page.requested
		{
			page.requested = true;
			if let Some(cmd) = state.load_authorized_apps() {
				commands.push(cmd);
			}
		}

		let colors = design::palette(ui);
		let loading = state.user_settings.authorized_apps.loading;
		let saving = state.user_settings.authorized_apps.saving;
		let busy = loading || saving;
		let count = state
			.user_settings
			.authorized_apps
			.items
			.as_ref()
			.map_or(0, Vec::len);

		let mut refresh = false;
		ui.horizontal(|ui| {
			if state.user_settings.authorized_apps.items.is_some() {
				ui.label(
					design::semibold(
						ui,
						crate::i18n::translate_count("authorized-apps-heading-count", count, &[]),
						14.0,
					)
					.color(colors.text_strong),
				);
			}
			if saving {
				ui.label(
					RichText::new(tr("authorized-apps-saving"))
						.size(12.5)
						.color(colors.muted),
				);
			}
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				ui.add_enabled_ui(!busy, |ui| {
					if design::button(
						ui,
						&tr("authorized-apps-refresh"),
						design::ButtonKind::Outline,
					)
					.clicked()
					{
						refresh = true;
					}
				});
			});
		});

		if let Some(error) = state.user_settings.authorized_apps.error {
			design::notice(ui, design::Level::Error, error);
			if !busy && design::text_action(ui, &tr("authorized-apps-retry")).clicked() {
				refresh = true;
			}
		}

		if refresh {
			self.settings.authorized_apps.requested = true;
			self.settings.authorized_apps.confirm_deauth = None;
			if let Some(cmd) = state.load_authorized_apps() {
				commands.push(cmd);
			}
			return;
		}

		let Some(items) = state.user_settings.authorized_apps.items.clone() else {
			if loading {
				ui.label(
					RichText::new(tr("authorized-apps-loading"))
						.size(13.0)
						.color(colors.muted),
				);
			}
			return;
		};

		if items.is_empty() {
			design::empty_state(
				ui,
				icons::Icon::Lock,
				&tr("authorized-apps-empty-title"),
				&tr("authorized-apps-empty-detail"),
			);
			return;
		}

		let mut pending_deauth = None;
		for app in &items {
			ui.push_id(("authorized-app-card", app.id.0), |ui| {
				self.authorized_app_card(ui, app, state.demo, busy, &mut pending_deauth);
			});
		}

		if let Some(id) = pending_deauth {
			self.settings.authorized_apps.confirm_deauth = None;
			if let Some(cmd) = state.deauthorize_app(id) {
				commands.push(cmd);
			}
		}
	}

	fn authorized_app_card(
		&mut self,
		ui: &mut egui::Ui,
		app: &AuthorizedApp,
		demo: bool,
		busy: bool,
		pending_deauth: &mut Option<Id>,
	) {
		let colors = design::palette(ui);
		let confirming = self
			.settings
			.authorized_apps
			.confirm_deauth
			.as_ref()
			.is_some_and(|(id, _)| *id == app.id);

		design::card(ui, |ui| {
			ui.horizontal_top(|ui| {
				ui.spacing_mut().item_spacing.x = 12.0;
				self.avatars
					.show_icon(ui, app.icon_key(), 40.0, demo, &app.name);
				ui.vertical(|ui| {
					ui.spacing_mut().item_spacing.y = 4.0;
					ui.horizontal(|ui| {
						ui.label(design::semibold(ui, &app.name, 15.0).color(colors.text_strong));
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							ui.add_enabled_ui(!busy, |ui| {
								if !confirming
									&& design::button(
										ui,
										&tr("authorized-apps-deauthorize"),
										design::ButtonKind::Outline,
									)
									.clicked()
								{
									self.settings.authorized_apps.confirm_deauth =
										Some((app.id, app.name.clone()));
								}
							});
						});
					});
					if !app.description.is_empty() {
						ui.add(
							egui::Label::new(
								RichText::new(&app.description)
									.size(13.0)
									.color(colors.muted),
							)
							.wrap(),
						);
					}
					if !app.scopes.is_empty() {
						ui.add_space(4.0);
						ui.label(design::eyebrow(
							ui,
							tr("authorized-apps-scopes-label"),
							colors.muted,
						));
						ui.horizontal_wrapped(|ui| {
							ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
							for scope in &app.scopes {
								egui::Frame::new()
									.fill(colors.base)
									.stroke(egui::Stroke::new(1.0, colors.border))
									.corner_radius(10)
									.inner_margin(egui::Margin::symmetric(8, 3))
									.show(ui, |ui| {
										ui.label(
											RichText::new(scope_label(scope))
												.size(11.5)
												.color(colors.text),
										)
										.on_hover_text(scope);
									});
							}
						});
					}
				});
			});

			if confirming {
				ui.add_space(8.0);
				egui::Frame::new()
					.fill(colors.base)
					.stroke(egui::Stroke::new(1.0, colors.danger.gamma_multiply(0.5)))
					.corner_radius(8)
					.inner_margin(egui::Margin::symmetric(12, 8))
					.show(ui, |ui| {
						ui.horizontal(|ui| {
							let label = crate::i18n::translate_args(
								"authorized-apps-deauthorize-confirm",
								&[("name", &app.name)],
							);
							ui.label(design::medium(ui, label, 13.0).color(colors.text_strong));
							ui.with_layout(
								egui::Layout::right_to_left(egui::Align::Center),
								|ui| {
									ui.add_enabled_ui(!busy, |ui| {
										if design::button(
											ui,
											&tr("authorized-apps-deauthorize-confirm-action"),
											design::ButtonKind::Danger,
										)
										.clicked()
										{
											*pending_deauth = Some(app.id);
										}
										if design::button(
											ui,
											&tr("connections-cancel"),
											design::ButtonKind::Neutral,
										)
										.clicked()
										{
											self.settings.authorized_apps.confirm_deauth = None;
										}
									});
								},
							);
						});
					});
			}
		});
	}
}
