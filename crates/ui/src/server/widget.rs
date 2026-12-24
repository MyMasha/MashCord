//! Server Settings Widget configuration and embed snippets.
use crate::{design, dialog, i18n::translate, icons};
use client_core::{Command, State};
use egui::RichText;
use model::{Id, server_extras::GuildWidgetSettings};

pub(crate) struct WidgetUi {
	draft: Option<GuildWidgetSettings>,
	baseline: Option<GuildWidgetSettings>,
	revision: u64,
	dark_theme: bool,
	copied_field: Option<(&'static str, f64)>,
}

impl Default for WidgetUi {
	fn default() -> Self {
		Self {
			draft: None,
			baseline: None,
			revision: 0,
			dark_theme: true,
			copied_field: None,
		}
	}
}

impl WidgetUi {
	pub fn has_changes(&self) -> bool {
		self.draft.is_some() && self.draft != self.baseline
	}

	pub fn load(&mut self, state: &mut State, guild: Id) -> Option<Command> {
		if state.server_extras.widget.loading
			|| state.server_extras.widget.saving
			|| state.server_extras.widget.error.is_some()
			|| (state.server_extras.guild == Some(guild)
				&& state.server_extras.widget.data.is_some())
		{
			return None;
		}
		state.load_guild_widget(guild)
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
			&& let Some(data) = state.server_extras.widget.data
			&& (self.draft.is_none() || self.revision != state.server_extras.widget.revision)
		{
			self.draft = Some(data);
			self.baseline = Some(data);
			self.revision = state.server_extras.widget.revision;
		}
		let busy = state.server_extras.widget.loading || state.server_extras.widget.saving;
		let online = state.demo || state.gateway_connected;
		design::page_header(
			ui,
			"server-settings-page-widget",
			Some("server-widget-subtitle"),
			|ui| {
				if ui
					.add_enabled_ui(!busy && online, |ui| {
						design::button(ui, "server-admin-show-reload", design::ButtonKind::Outline)
					})
					.inner
					.clicked() && let Some(command) = state.load_guild_widget(guild)
				{
					commands.push(command);
				}
			},
		);
		if let Some(error) = state.server_extras.widget.error {
			dialog::notice(ui, dialog::Level::Error, error);
		}
		if state.server_extras.widget.loading && self.draft.is_none() {
			ui.weak(translate("server-widget-loading"));
			return;
		}
		let Some(draft) = &mut self.draft else {
			return;
		};
		let colors = design::palette(ui);
		design::card(ui, |ui| {
			ui.add_enabled_ui(!busy && online, |ui| {
				design::switch(
					ui,
					"server-widget-enable",
					Some("server-widget-enable-help"),
					&mut draft.enabled,
				);
				design::card_divider(ui);
				let choices: Vec<(Id, u8, String)> = state
					.channels
					.iter()
					.filter(|c| {
						c.guild == Some(guild)
							&& matches!(c.kind, 0 | 2 | 5 | 13 | 15 | 16)
							&& state.can_view(c.id)
					})
					.map(|c| (c.id, c.kind, c.name.clone()))
					.collect();
				let current_label = draft
					.channel_id
					.and_then(|id| choices.iter().find(|(cid, _, _)| *cid == id))
					.map_or_else(
						|| translate("server-widget-no-invite-channel"),
						|(_, _, name)| name.clone(),
					);
				design::row(
					ui,
					"server-widget-invite-channel",
					Some("server-widget-invite-channel-help"),
					|ui| {
						design::Select::from_id_salt("guild-widget-channel")
							.width(240.0)
							.selected_text(current_label)
							.show_ui(ui, |ui| {
								ui.selectable_value(
									&mut draft.channel_id,
									None,
									translate("server-widget-no-invite-channel"),
								);
								for (cid, kind, cname) in &choices {
									ui.selectable_value(
										&mut draft.channel_id,
										Some(*cid),
										(
											icons::atom(icons::channel(*kind), 14.0, colors.muted),
											cname.as_str(),
										),
									);
								}
							});
					},
				);
			});
		});
		if self.draft != self.baseline {
			ui.add_space(12.0);
			let (save, reset) = design::save_bar(
				ui,
				state
					.server_extras
					.widget
					.saving
					.then_some("server-settings-save-bar-saving-changes"),
				!busy && online,
				!busy,
			);
			if reset {
				self.draft = self.baseline;
			}
			if save
				&& let Some(next) = self.draft
				&& let Some(command) = state.update_guild_widget(guild, next)
			{
				commands.push(command);
			}
		}
		ui.add_space(20.0);
		let json_url = format!("https://discord.com/api/guilds/{guild}/widget.json");
		let theme_param = if self.dark_theme { "dark" } else { "light" };
		let html_embed = format!(
			"<iframe src=\"https://discord.com/widget?id={guild}&theme={theme_param}\" width=\"350\" height=\"500\" allowtransparency=\"true\" frameborder=\"0\" sandbox=\"allow-popups allow-popups-to-escape-sandbox allow-same-origin allow-scripts\"></iframe>"
		);
		let mut copied_tag = None;
		design::group(ui, "server-widget-json-api", |ui| {
			let copied = self.is_copied(ui, "json");
			if copy_row(ui, &json_url, copied) {
				copied_tag = Some(("json", json_url.clone()));
			}
		});
		ui.add_space(14.0);
		design::group(ui, "server-widget-embed-html", |ui| {
			ui.horizontal(|ui| {
				ui.selectable_value(
					&mut self.dark_theme,
					true,
					translate("server-widget-theme-dark"),
				);
				ui.selectable_value(
					&mut self.dark_theme,
					false,
					translate("server-widget-theme-light"),
				);
			});
			ui.add_space(4.0);
			let copied = self.is_copied(ui, "html");
			if copy_row(ui, &html_embed, copied) {
				copied_tag = Some(("html", html_embed.clone()));
			}
		});
		if let Some((tag, value)) = copied_tag {
			ui.ctx().copy_text(value);
			self.mark_copied(ui, tag);
		}
	}

	fn is_copied(&self, ui: &egui::Ui, field: &'static str) -> bool {
		self.copied_field
			.is_some_and(|(tag, until)| tag == field && ui.input(|i| i.time) < until)
	}

	fn mark_copied(&mut self, ui: &egui::Ui, field: &'static str) {
		self.copied_field = Some((field, ui.input(|i| i.time) + 2.0));
		ui.ctx()
			.request_repaint_after(std::time::Duration::from_secs(2));
	}
}

fn copy_row(ui: &mut egui::Ui, value: &str, copied: bool) -> bool {
	let colors = design::palette(ui);
	ui.horizontal(|ui| {
		egui::Frame::new()
			.fill(colors.base)
			.stroke(egui::Stroke::new(1.0, colors.border))
			.corner_radius(8)
			.inner_margin(egui::Margin::symmetric(10, 8))
			.show(ui, |ui| {
				ui.set_width((ui.available_width() - 96.0).max(120.0));
				ui.add(
					egui::Label::new(
						RichText::new(value)
							.monospace()
							.size(12.0)
							.color(colors.text),
					)
					.wrap(),
				);
			});
		design::button(
			ui,
			if copied {
				"server-invites-show-copied"
			} else {
				"server-settings-profile-copy-id"
			},
			design::ButtonKind::Outline,
		)
		.clicked()
	})
	.inner
}
