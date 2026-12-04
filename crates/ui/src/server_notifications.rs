//! One session-only draft; saving changes only the controls the user touched.
use crate::{design, dialog, i18n::translate, icons, local_time};
use client_core::{Command, State, server_actions::NotificationOptions};
use model::Id;

/// Discord server mute duration presets (seconds, or `None` for indefinite).
pub(crate) const MUTE_DURATIONS: &[(Option<u32>, &str)] = &[
	(Some(15 * 60), "For 15 Minutes"),
	(Some(60 * 60), "For 1 Hour"),
	(Some(3 * 60 * 60), "For 3 Hours"),
	(Some(8 * 60 * 60), "For 8 Hours"),
	(Some(24 * 60 * 60), "For 24 Hours"),
	(None, "Until I turn it back on"),
];

fn duration_label(seconds: Option<u32>) -> &'static str {
	MUTE_DURATIONS
		.iter()
		.find(|(preset, _)| *preset == seconds)
		.map_or("Until I turn it back on", |(_, label)| *label)
}

#[derive(Default)]
pub(super) struct Editor {
	edits: NotificationOptions,
	mute_duration: Option<u32>,
	submitted: bool,
}
impl Editor {
	pub fn show(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		guild: Id,
		name: &str,
		commands: &mut Vec<Command>,
	) -> bool {
		let current = state.server_notification_settings(guild);
		let pending = state.server_action_pending();
		if self.submitted && !pending {
			// Show the reconciled account state after completion, including a newer
			// Gateway update. Errors remain visible; another write needs a new choice.
			self.submitted = false;
			self.edits = NotificationOptions::default();
			self.mute_duration = None;
		}
		let available = state.can_update_server_notifications(guild);
		let mut save = false;
		let mut close = false;
		let response = dialog::Dialog::new(
			"server-notification-settings",
			translate("server-notifications-title"),
		)
		.subtitle(name)
		.icon(icons::Icon::Bell)
		.width(440.0)
		.show(ctx, |d| {
			let max_height = (d.available_height() - 220.0).max(100.0);
			d.content(|ui| {
				egui::ScrollArea::vertical()
					.max_height(max_height)
					.show(ui, |ui| {
						ui.add_enabled_ui(available && !pending, |ui| {
							let level = self.edits.level.or(current.level);
							let default = match state
								.guild(guild)
								.and_then(|g| g.default_message_notifications)
							{
								Some(0) => "server-notifications-default-all",
								Some(1) => "server-notifications-default-mentions",
								_ => "server-notifications-default-unknown",
							};
							for (value, label) in [
								(3, "server-notifications-default"),
								(0, "server-notifications-all"),
								(1, "server-notifications-mentions"),
								(2, "server-notifications-nothing"),
							] {
								if design::radio_row(
									ui,
									level == Some(value),
									label,
									(value == 3).then_some(default),
								)
								.clicked()
								{
									self.edits.level = Some(value);
								}
							}
							design::card_divider(ui);
							let mut muted_value =
								self.edits.muted.or(current.muted).unwrap_or(false);
							if design::switch(
								ui,
								"server-notifications-mute",
								None,
								&mut muted_value,
							)
							.changed()
							{
								self.edits.muted = Some(muted_value);
								if muted_value {
									self.edits.mute_duration = self.mute_duration;
								} else {
									self.edits.mute_duration = None;
									self.mute_duration = None;
								}
							}
							if muted_value {
								let selected_duration =
									self.edits.mute_duration.or(self.mute_duration);
								design::row(ui, "Mute duration", None, |ui| {
									design::Select::from_id_salt("server-mute-duration")
										.width(196.0)
										.selected_text(duration_label(selected_duration))
										.show_ui(ui, |ui| {
											for &(preset, label) in MUTE_DURATIONS {
												if ui
													.selectable_label(
														selected_duration == preset,
														label,
													)
													.clicked()
												{
													self.mute_duration = preset;
													self.edits.muted = Some(true);
													self.edits.mute_duration = preset;
												}
											}
										});
								});
								if self.edits.muted.is_none()
									&& let Some(until) = state.server_mute_until(guild)
									&& let Ok(instant) =
										time::OffsetDateTime::from_unix_timestamp(until)
								{
									dialog::hint(
										ui,
										&format!("Muted until {}", local_time::calendar(instant)),
									);
								}
							}
							for (label, original, edit) in [
								(
									"server-notifications-everyone",
									current.suppress_everyone,
									&mut self.edits.suppress_everyone,
								),
								(
									"server-notifications-roles",
									current.suppress_roles,
									&mut self.edits.suppress_roles,
								),
							] {
								let mut value = edit.or(original).unwrap_or(false);
								if design::switch(ui, label, None, &mut value).changed() {
									*edit = Some(value);
								}
							}
						});
						dialog::hint(ui, "server-notifications-overrides");
						if current.level.is_none() || current.muted.is_none() {
							dialog::notice(
								ui,
								dialog::Level::Warning,
								"server-notifications-unknown",
							);
						}
						if !available && !pending {
							dialog::notice(
								ui,
								dialog::Level::Warning,
								"server-notifications-offline",
							);
						}
						if let Some(status) = state.server_action_status(guild) {
							dialog::hint(ui, status);
						}
						if state.demo {
							dialog::hint(ui, "server-menu-show-offline-preview-no-server-changes");
						}
					});
			});
			d.footer(|ui| {
				ui.add_enabled_ui(
					available && !pending && self.edits != NotificationOptions::default(),
					|ui| {
						save = dialog::action(
							ui,
							if pending {
								"server-notifications-saving"
							} else {
								"server-notifications-save"
							},
							dialog::Action::Primary,
						)
						.clicked();
					},
				);
				close =
					dialog::action(ui, "server-menu-show-close", dialog::Action::Neutral).clicked();
			});
		});
		if save && let Some(command) = state.update_server_notifications(guild, self.edits) {
			commands.push(command);
			self.submitted = true;
		}
		close || response.close
	}
}
