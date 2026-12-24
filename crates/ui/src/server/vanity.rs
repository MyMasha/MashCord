//! Server Settings Vanity URL custom invite link editor.
use crate::{design, dialog, i18n::translate};
use client_core::{Command, State};
use egui::RichText;
use model::{
	Id,
	server_extras::{MAX_VANITY_CODE_BYTES, valid_vanity_code},
};

#[derive(Default)]
pub(crate) struct VanityUrlUi {
	draft_code: String,
	baseline_code: String,
	revision: u64,
	loaded_once: bool,
	copied_until: Option<f64>,
}

impl VanityUrlUi {
	pub fn has_changes(&self) -> bool {
		self.loaded_once && self.draft_code.trim() != self.baseline_code.as_str()
	}

	pub fn load(&mut self, state: &mut State, guild: Id) -> Option<Command> {
		if state.server_extras.vanity.loading
			|| state.server_extras.vanity.saving
			|| state.server_extras.vanity.error.is_some()
			|| (state.server_extras.guild == Some(guild)
				&& state.server_extras.vanity.data.is_some())
		{
			return None;
		}
		state.load_vanity_url(guild)
	}

	pub fn show(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		guild: Id,
		commands: &mut Vec<Command>,
	) {
		ui.set_max_width(ui.available_width().min(850.0));
		if state.server_extras.guild == Some(guild)
			&& let Some(data) = &state.server_extras.vanity.data
			&& (!self.loaded_once || self.revision != state.server_extras.vanity.revision)
		{
			self.baseline_code = data.code.clone().unwrap_or_default();
			self.draft_code.clone_from(&self.baseline_code);
			self.revision = state.server_extras.vanity.revision;
			self.loaded_once = true;
		}
		let busy = state.server_extras.vanity.loading || state.server_extras.vanity.saving;
		let online = state.demo || state.gateway_connected;
		design::page_header(
			ui,
			"server-settings-page-vanity",
			Some("server-vanity-subtitle"),
			|ui| {
				if ui
					.add_enabled_ui(!busy && online, |ui| {
						design::button(ui, "server-admin-show-reload", design::ButtonKind::Outline)
					})
					.inner
					.clicked() && let Some(command) = state.load_vanity_url(guild)
				{
					commands.push(command);
				}
			},
		);
		dialog::notice(ui, dialog::Level::Info, "server-vanity-tier-note");
		ui.add_space(10.0);
		if let Some(error) = state.server_extras.vanity.error {
			dialog::notice(ui, dialog::Level::Error, error);
		}
		if state.server_extras.vanity.loading && !self.loaded_once {
			ui.weak(translate("server-vanity-loading"));
			return;
		}
		let colors = design::palette(ui);
		let uses = state
			.server_extras
			.vanity
			.data
			.as_ref()
			.map_or(0, |d| d.uses);
		design::card(ui, |ui| {
			ui.spacing_mut().item_spacing.y = 10.0;
			ui.horizontal(|ui| {
				ui.label(
					design::semibold(ui, translate("server-vanity-current"), 14.0)
						.color(colors.text_strong),
				);
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					ui.label(
						RichText::new(crate::i18n::translate_args(
							"server-vanity-uses",
							&[("count", &uses.to_string())],
						))
						.monospace()
						.size(12.0)
						.color(colors.muted),
					);
				});
			});
			ui.horizontal(|ui| {
				ui.label(
					RichText::new("https://discord.gg/")
						.monospace()
						.size(14.0)
						.color(colors.muted),
				);
				ui.add_enabled_ui(!busy && online, |ui| {
					ui.add(
						egui::TextEdit::singleline(&mut self.draft_code)
							.align(egui::Align2::LEFT_CENTER)
							.char_limit(MAX_VANITY_CODE_BYTES)
							.hint_text(translate("server-vanity-code-hint"))
							.desired_width(220.0),
					);
				});
				if !self.baseline_code.is_empty() {
					let copied = self
						.copied_until
						.is_some_and(|until| ui.input(|i| i.time) < until);
					if design::button(
						ui,
						if copied {
							"server-invites-show-copied"
						} else {
							"server-templates-copy-link"
						},
						design::ButtonKind::Outline,
					)
					.clicked()
					{
						ui.ctx()
							.copy_text(format!("https://discord.gg/{}", self.baseline_code));
						self.copied_until = Some(ui.input(|i| i.time) + 2.0);
						ui.ctx()
							.request_repaint_after(std::time::Duration::from_secs(2));
					}
				}
			});
			let trimmed = self.draft_code.trim();
			let valid = trimmed.is_empty() || valid_vanity_code(trimmed);
			if !valid {
				dialog::notice(ui, dialog::Level::Error, "server-vanity-invalid-code");
			}
			let changed = trimmed != self.baseline_code.as_str();
			ui.horizontal(|ui| {
				if ui
					.add_enabled_ui(!busy && online && valid && changed, |ui| {
						design::button(
							ui,
							if state.server_extras.vanity.saving {
								"server-settings-save-bar-saving-changes"
							} else {
								"design-save-bar-save-changes"
							},
							design::ButtonKind::Primary,
						)
					})
					.inner
					.clicked()
				{
					let value = (!trimmed.is_empty()).then(|| trimmed.to_owned());
					if let Some(command) = state.update_vanity_url(guild, value) {
						commands.push(command);
					}
				}
				if !self.baseline_code.is_empty()
					&& ui
						.add_enabled_ui(!busy && online, |ui| {
							design::button(ui, "server-vanity-remove", design::ButtonKind::Danger)
						})
						.inner
						.clicked() && let Some(command) = state.update_vanity_url(guild, None)
				{
					commands.push(command);
				}
			});
		});
	}
}
