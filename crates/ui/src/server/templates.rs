//! Server Settings Templates: create, edit, sync, copy link, and delete guild templates.
use crate::{design, dialog, i18n::translate, icons};
use client_core::{Command, State};
use egui::RichText;
use model::{
	Id,
	server_extras::{GuildTemplateEdit, MAX_TEMPLATE_DESC_CHARS, MAX_TEMPLATE_NAME_CHARS},
};

#[derive(Default)]
pub(crate) struct TemplatesUi {
	create_name: String,
	create_desc: String,
	editing_code: Option<String>,
	edit_name: String,
	edit_desc: String,
	delete_code: Option<String>,
	copied: Option<(String, f64)>,
	submitted: bool,
}

impl TemplatesUi {
	pub fn has_changes(&self) -> bool {
		self.editing_code.is_some()
			|| !self.create_name.trim().is_empty()
			|| !self.create_desc.trim().is_empty()
	}

	pub fn load(&mut self, state: &mut State, guild: Id) -> Option<Command> {
		if state.server_extras.templates.loading
			|| state.server_extras.templates.saving
			|| state.server_extras.templates.error.is_some()
			|| (state.server_extras.guild == Some(guild)
				&& state.server_extras.templates.items.is_some())
		{
			return None;
		}
		state.load_guild_templates(guild)
	}

	pub fn show(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		guild: Id,
		commands: &mut Vec<Command>,
	) {
		ui.set_max_width(ui.available_width().min(850.0));
		if self.submitted && !state.server_extras.templates.saving {
			self.submitted = false;
			if state.server_extras.templates.error.is_none() {
				self.create_name.clear();
				self.create_desc.clear();
				self.editing_code = None;
			}
		}
		let busy = state.server_extras.templates.loading || state.server_extras.templates.saving;
		let online = state.demo || state.gateway_connected;
		design::page_header(
			ui,
			"server-settings-page-templates",
			Some("server-templates-subtitle"),
			|ui| {
				if ui
					.add_enabled_ui(!busy && online, |ui| {
						design::button(ui, "server-admin-show-reload", design::ButtonKind::Outline)
					})
					.inner
					.clicked() && let Some(command) = state.load_guild_templates(guild)
				{
					commands.push(command);
				}
			},
		);
		if let Some(error) = state.server_extras.templates.error {
			dialog::notice(ui, dialog::Level::Error, error);
		}
		if state.server_extras.templates.loading {
			ui.weak(translate("server-templates-loading"));
			return;
		}
		let items = state
			.server_extras
			.templates
			.items
			.clone()
			.unwrap_or_default();
		let colors = design::palette(ui);
		if items.is_empty() {
			design::group(ui, "server-templates-create-title", |ui| {
				ui.spacing_mut().item_spacing.y = 8.0;
				let name_label = dialog::label(ui, "server-templates-name");
				dialog::input(
					ui,
					egui::TextEdit::singleline(&mut self.create_name)
						.align(egui::Align2::LEFT_CENTER)
						.char_limit(MAX_TEMPLATE_NAME_CHARS)
						.hint_text(translate("server-templates-name-hint")),
				)
				.labelled_by(name_label.id);
				let desc_label = dialog::label(ui, "server-templates-description");
				dialog::input(
					ui,
					egui::TextEdit::multiline(&mut self.create_desc)
						.char_limit(MAX_TEMPLATE_DESC_CHARS)
						.desired_rows(2)
						.hint_text(translate("server-templates-description-hint")),
				)
				.labelled_by(desc_label.id);
				let edit = GuildTemplateEdit {
					name: self.create_name.trim().to_owned(),
					description: (!self.create_desc.trim().is_empty())
						.then(|| self.create_desc.trim().to_owned()),
				};
				if ui
					.add_enabled_ui(!busy && online && edit.valid(), |ui| {
						design::button(ui, "server-templates-generate", design::ButtonKind::Primary)
					})
					.inner
					.clicked() && let Some(command) = state.create_guild_template(guild, edit)
				{
					commands.push(command);
					self.submitted = true;
				}
			});
			return;
		}
		for tpl in &items {
			ui.push_id(&tpl.code, |ui| {
				design::card(ui, |ui| {
					ui.spacing_mut().item_spacing.y = 8.0;
					ui.horizontal(|ui| {
						icons::inline(ui, icons::Icon::FileText, 20.0, colors.accent);
						ui.vertical(|ui| {
							ui.label(
								design::semibold(ui, &tpl.name, 16.0).color(colors.text_strong),
							);
							if let Some(desc) = tpl.description.as_deref().filter(|d| !d.is_empty())
							{
								ui.add(
									egui::Label::new(
										RichText::new(desc).size(13.0).color(colors.text),
									)
									.wrap(),
								);
							}
							ui.label(
								RichText::new(crate::i18n::translate_args(
									"server-templates-usage-count",
									&[("count", &tpl.usage_count.to_string())],
								))
								.size(12.0)
								.color(colors.muted),
							);
						});
					});
					if tpl.is_dirty == Some(true) {
						dialog::notice(ui, dialog::Level::Info, "server-templates-dirty-note");
					}
					let link = format!("https://discord.new/{}", tpl.code);
					let copied = self
						.copied
						.as_ref()
						.is_some_and(|(c, until)| c == &tpl.code && ui.input(|i| i.time) < *until);
					ui.horizontal(|ui| {
						egui::Frame::new()
							.fill(colors.base)
							.stroke(egui::Stroke::new(1.0, colors.border))
							.corner_radius(8)
							.inner_margin(egui::Margin::symmetric(10, 6))
							.show(ui, |ui| {
								ui.label(
									RichText::new(&link)
										.monospace()
										.size(13.0)
										.color(colors.text),
								);
							});
						if design::button(
							ui,
							if copied {
								"server-invites-show-copied"
							} else {
								"server-templates-copy-link"
							},
							design::ButtonKind::Primary,
						)
						.clicked()
						{
							ui.ctx().copy_text(link);
							self.copied = Some((tpl.code.clone(), ui.input(|i| i.time) + 2.0));
							ui.ctx()
								.request_repaint_after(std::time::Duration::from_secs(2));
						}
					});
					if self.editing_code.as_deref() == Some(tpl.code.as_str()) {
						design::card_divider(ui);
						dialog::label(ui, "server-templates-name");
						dialog::input(
							ui,
							egui::TextEdit::singleline(&mut self.edit_name)
								.align(egui::Align2::LEFT_CENTER)
								.char_limit(MAX_TEMPLATE_NAME_CHARS),
						);
						dialog::label(ui, "server-templates-description");
						dialog::input(
							ui,
							egui::TextEdit::multiline(&mut self.edit_desc)
								.char_limit(MAX_TEMPLATE_DESC_CHARS)
								.desired_rows(2),
						);
						let edit = GuildTemplateEdit {
							name: self.edit_name.trim().to_owned(),
							description: (!self.edit_desc.trim().is_empty())
								.then(|| self.edit_desc.trim().to_owned()),
						};
						ui.horizontal(|ui| {
							if ui
								.add_enabled_ui(!busy && online && edit.valid(), |ui| {
									design::button(
										ui,
										"design-save-bar-save-changes",
										design::ButtonKind::Primary,
									)
								})
								.inner
								.clicked() && let Some(command) =
								state.update_guild_template(guild, tpl.code.clone(), edit)
							{
								commands.push(command);
								self.submitted = true;
							}
							if design::button(
								ui,
								"server-admin-dialog-cancel",
								design::ButtonKind::Outline,
							)
							.clicked()
							{
								self.editing_code = None;
							}
						});
					} else {
						ui.horizontal_wrapped(|ui| {
							ui.add_enabled_ui(!busy && online, |ui| {
								if design::button(
									ui,
									"server-templates-sync",
									design::ButtonKind::Outline,
								)
								.clicked() && let Some(command) =
									state.sync_guild_template(guild, tpl.code.clone())
								{
									commands.push(command);
								}
								if design::button(
									ui,
									"server-automod-edit-rule",
									design::ButtonKind::Outline,
								)
								.clicked()
								{
									self.editing_code = Some(tpl.code.clone());
									self.edit_name = tpl.name.clone();
									self.edit_desc = tpl.description.clone().unwrap_or_default();
								}
								if design::button(
									ui,
									"server-templates-delete",
									design::ButtonKind::Danger,
								)
								.clicked()
								{
									self.delete_code = Some(tpl.code.clone());
								}
							});
						});
					}
				});
			});
			ui.add_space(10.0);
		}
		if let Some(code) = self.delete_code.clone() {
			match dialog::Confirm::new(
				"delete-guild-template",
				"server-templates-delete-title",
				"server-templates-delete-body",
			)
			.danger()
			.confirm_label("server-templates-delete")
			.enabled(!busy && online)
			.show(ui.ctx())
			{
				Some(dialog::Choice::Confirmed) => {
					self.delete_code = None;
					if let Some(command) = state.delete_guild_template(guild, code) {
						commands.push(command);
					}
				}
				Some(dialog::Choice::Cancelled) => {
					self.delete_code = None;
				}
				None => {}
			}
		}
	}
}
