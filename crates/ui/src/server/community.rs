//! Server Settings Community editors: Welcome Screen and Admin Onboarding configuration.
use crate::{design, dialog, i18n::translate, icons};
use client_core::{Command, State};
use egui::RichText;
use model::{
	Id,
	server_extras::{
		AdminOnboarding, AdminOnboardingOption, AdminOnboardingPrompt,
		MAX_ADMIN_ONBOARDING_OPTIONS, MAX_ADMIN_ONBOARDING_PROMPTS,
		MAX_ONBOARDING_DEFAULT_CHANNELS, MAX_ONBOARDING_OPTION_TARGETS,
		MAX_WELCOME_CHANNEL_DESC_CHARS, MAX_WELCOME_CHANNELS, MAX_WELCOME_DESC_CHARS,
		WelcomeScreen, WelcomeScreenChannel,
	},
};

#[derive(Default)]
pub(crate) struct WelcomeScreenUi {
	draft: Option<WelcomeScreen>,
	baseline: Option<WelcomeScreen>,
	revision: u64,
	emoji_picker: crate::emoji::picker::Picker,
}

impl WelcomeScreenUi {
	pub fn has_changes(&self) -> bool {
		self.draft.is_some() && self.draft != self.baseline
	}

	pub fn load(&mut self, state: &mut State, guild: Id) -> Option<Command> {
		if state.server_extras.welcome_screen.loading
			|| state.server_extras.welcome_screen.saving
			|| state.server_extras.welcome_screen.error.is_some()
			|| (state.server_extras.guild == Some(guild)
				&& state.server_extras.welcome_screen.data.is_some())
		{
			return None;
		}
		state.load_welcome_screen(guild)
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
			&& let Some(data) = &state.server_extras.welcome_screen.data
			&& (self.draft.is_none()
				|| self.revision != state.server_extras.welcome_screen.revision)
		{
			self.draft = Some(data.clone());
			self.baseline = Some(data.clone());
			self.revision = state.server_extras.welcome_screen.revision;
		}
		let busy =
			state.server_extras.welcome_screen.loading || state.server_extras.welcome_screen.saving;
		let online = state.demo || state.gateway_connected;
		design::page_header(
			ui,
			"server-settings-page-welcome-screen",
			Some("server-welcome-subtitle"),
			|ui| {
				if ui
					.add_enabled_ui(!busy && online, |ui| {
						design::button(ui, "server-admin-show-reload", design::ButtonKind::Outline)
					})
					.inner
					.clicked() && let Some(command) = state.load_welcome_screen(guild)
				{
					commands.push(command);
				}
			},
		);
		if let Some(error) = state.server_extras.welcome_screen.error {
			dialog::notice(ui, dialog::Level::Error, error);
		}
		if state.server_extras.welcome_screen.loading && self.draft.is_none() {
			ui.weak(translate("server-welcome-loading"));
			return;
		}
		let Some(draft) = &mut self.draft else {
			return;
		};
		let colors = design::palette(ui);
		let channels: Vec<(Id, u8, String)> = state
			.channels
			.iter()
			.filter(|c| {
				c.guild == Some(guild) && matches!(c.kind, 0 | 5 | 15 | 16) && state.can_view(c.id)
			})
			.map(|c| (c.id, c.kind, c.name.clone()))
			.collect();
		design::card(ui, |ui| {
			ui.spacing_mut().item_spacing.y = 10.0;
			ui.add_enabled_ui(!busy && online, |ui| {
				design::switch(
					ui,
					"server-welcome-enable",
					Some("server-welcome-enable-help"),
					&mut draft.enabled,
				);
				design::card_divider(ui);
				dialog::label(ui, "server-welcome-description");
				let mut desc = draft.description.clone().unwrap_or_default();
				if dialog::input(
					ui,
					egui::TextEdit::multiline(&mut desc)
						.char_limit(MAX_WELCOME_DESC_CHARS)
						.desired_rows(2)
						.hint_text(translate("server-welcome-description-hint")),
				)
				.changed()
				{
					draft.description = (!desc.trim().is_empty()).then_some(desc);
				}
				let used = draft
					.description
					.as_deref()
					.map_or(0, |d| d.chars().count());
				ui.label(
					RichText::new(format!("{used}/{MAX_WELCOME_DESC_CHARS}"))
						.size(11.0)
						.color(colors.muted),
				);
			});
		});
		ui.add_space(16.0);
		design::section(
			ui,
			"server-welcome-channels",
			Some("server-welcome-channels-help"),
		);
		let mut remove_idx = None;
		design::card(ui, |ui| {
			ui.spacing_mut().item_spacing.y = 8.0;
			for (idx, entry) in draft.welcome_channels.iter_mut().enumerate() {
				if idx > 0 {
					design::card_divider(ui);
				}
				ui.push_id(("welcome-ch", idx), |ui| {
					ui.horizontal(|ui| {
						self.emoji_picker.unicode_button(ui, &mut entry.emoji_name);
						let current_name = channels
							.iter()
							.find(|(id, _, _)| *id == entry.channel_id)
							.map_or_else(
								|| entry.channel_id.to_string(),
								|(_, _, n)| format!("#{n}"),
							);
						design::Select::from_id_salt(("welcome-ch-select", idx))
							.width(180.0)
							.selected_text(current_name)
							.show_ui(ui, |ui| {
								for (cid, _, cname) in &channels {
									ui.selectable_value(
										&mut entry.channel_id,
										*cid,
										format!("#{cname}"),
									);
								}
							});
						ui.add(
							egui::TextEdit::singleline(&mut entry.description)
								.align(egui::Align2::LEFT_CENTER)
								.char_limit(MAX_WELCOME_CHANNEL_DESC_CHARS)
								.hint_text(translate("server-welcome-channel-desc-hint"))
								.desired_width((ui.available_width() - 40.0).max(120.0)),
						);
						if icons::button(
							ui,
							icons::Icon::Trash,
							26.0,
							"server-welcome-remove-channel",
						)
						.clicked()
						{
							remove_idx = Some(idx);
						}
					});
				});
			}
			if let Some(idx) = remove_idx {
				draft.welcome_channels.remove(idx);
			}
			if draft.welcome_channels.len() < MAX_WELCOME_CHANNELS
				&& let Some((first_id, _, _)) = channels
					.iter()
					.find(|(id, _, _)| !draft.welcome_channels.iter().any(|w| w.channel_id == *id))
					.or_else(|| channels.first())
				&& ui
					.add_enabled_ui(!busy && online, |ui| {
						design::button(
							ui,
							"server-welcome-add-channel",
							design::ButtonKind::Outline,
						)
					})
					.inner
					.clicked()
			{
				draft.welcome_channels.push(WelcomeScreenChannel {
					channel_id: *first_id,
					description: translate("server-welcome-channel-default-desc"),
					emoji_id: None,
					emoji_name: None,
				});
			}
		});
		if self.draft != self.baseline {
			ui.add_space(12.0);
			let valid = self.draft.as_ref().is_some_and(WelcomeScreen::valid);
			let (save, reset) = design::save_bar(
				ui,
				state
					.server_extras
					.welcome_screen
					.saving
					.then_some("server-settings-save-bar-saving-changes"),
				!busy && online && valid,
				!busy,
			);
			if reset {
				self.draft.clone_from(&self.baseline);
			}
			if save
				&& let Some(screen) = self.draft.clone()
				&& let Some(command) = state.update_welcome_screen(guild, screen)
			{
				commands.push(command);
			}
		}
	}
}

#[derive(Default)]
pub(crate) struct AdminOnboardingUi {
	draft: Option<AdminOnboarding>,
	baseline: Option<AdminOnboarding>,
	revision: u64,
	emoji_picker: crate::emoji::picker::Picker,
}

impl AdminOnboardingUi {
	pub fn has_changes(&self) -> bool {
		self.draft.is_some() && self.draft != self.baseline
	}

	pub fn load(&mut self, state: &mut State, guild: Id) -> Option<Command> {
		if state.server_extras.onboarding.loading
			|| state.server_extras.onboarding.saving
			|| state.server_extras.onboarding.error.is_some()
			|| (state.server_extras.guild == Some(guild)
				&& state.server_extras.onboarding.data.is_some())
		{
			return None;
		}
		state.load_admin_onboarding(guild)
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
			&& let Some(data) = &state.server_extras.onboarding.data
			&& (self.draft.is_none() || self.revision != state.server_extras.onboarding.revision)
		{
			self.draft = Some(data.clone());
			self.baseline = Some(data.clone());
			self.revision = state.server_extras.onboarding.revision;
		}
		let busy = state.server_extras.onboarding.loading || state.server_extras.onboarding.saving;
		let online = state.demo || state.gateway_connected;
		design::page_header(
			ui,
			"server-settings-page-onboarding",
			Some("server-onboarding-subtitle"),
			|ui| {
				if ui
					.add_enabled_ui(!busy && online, |ui| {
						design::button(ui, "server-admin-show-reload", design::ButtonKind::Outline)
					})
					.inner
					.clicked() && let Some(command) = state.load_admin_onboarding(guild)
				{
					commands.push(command);
				}
			},
		);
		if let Some(error) = state.server_extras.onboarding.error {
			dialog::notice(ui, dialog::Level::Error, error);
		}
		if state.server_extras.onboarding.loading && self.draft.is_none() {
			ui.weak(translate("server-onboarding-loading"));
			return;
		}
		let Some(draft) = &mut self.draft else {
			return;
		};
		let channels: Vec<(Id, String)> = state
			.channels
			.iter()
			.filter(|c| c.guild == Some(guild) && matches!(c.kind, 0 | 2 | 5 | 13 | 15 | 16))
			.map(|c| (c.id, c.name.clone()))
			.collect();
		let roles: Vec<(Id, String)> = state
			.permissions
			.guilds
			.get(&guild)
			.and_then(|g| g.roles.as_deref())
			.unwrap_or_default()
			.iter()
			.filter(|r| r.id != guild && !r.managed)
			.map(|r| (r.id, r.name.clone()))
			.collect();
		design::card(ui, |ui| {
			ui.add_enabled_ui(!busy && online, |ui| {
				design::switch(
					ui,
					"server-onboarding-enable",
					Some("server-onboarding-enable-help"),
					&mut draft.enabled,
				);
				design::card_divider(ui);
				design::row(
					ui,
					"server-onboarding-mode",
					Some("server-onboarding-mode-help"),
					|ui| {
						let mode_key = if draft.mode == 1 {
							"server-onboarding-mode-advanced"
						} else {
							"server-onboarding-mode-default"
						};
						design::Select::from_id_salt("onboarding-mode")
							.width(200.0)
							.selected_text(translate(mode_key))
							.show_ui(ui, |ui| {
								ui.selectable_value(
									&mut draft.mode,
									0,
									translate("server-onboarding-mode-default"),
								);
								ui.selectable_value(
									&mut draft.mode,
									1,
									translate("server-onboarding-mode-advanced"),
								);
							});
					},
				);
			});
		});
		ui.add_space(16.0);
		design::section(
			ui,
			"server-onboarding-default-channels",
			Some("server-onboarding-default-channels-help"),
		);
		design::card(ui, |ui| {
			ui.horizontal_wrapped(|ui| {
				let mut remove_ch = None;
				for &cid in &draft.default_channel_ids {
					let cname = channels
						.iter()
						.find(|(id, _)| *id == cid)
						.map_or_else(|| cid.to_string(), |(_, n)| format!("#{n}"));
					if ui.button(format!("{cname} ×")).clicked() {
						remove_ch = Some(cid);
					}
				}
				if let Some(cid) = remove_ch {
					draft.default_channel_ids.retain(|id| *id != cid);
				}
				if draft.default_channel_ids.len() < MAX_ONBOARDING_DEFAULT_CHANNELS {
					let mut add_ch = None;
					design::Select::from_id_salt("onboarding-add-default-channel")
						.width(200.0)
						.selected_text(translate("server-automod-add-channel"))
						.show_ui(ui, |ui| {
							for (cid, cname) in &channels {
								if !draft.default_channel_ids.contains(cid)
									&& ui.selectable_label(false, format!("#{cname}")).clicked()
								{
									add_ch = Some(*cid);
								}
							}
						});
					if let Some(cid) = add_ch {
						draft.default_channel_ids.push(cid);
					}
				}
			});
		});
		ui.add_space(16.0);
		design::section(
			ui,
			"server-onboarding-prompts",
			Some("server-onboarding-prompts-help"),
		);
		let mut remove_prompt = None;
		for (p_idx, prompt) in draft.prompts.iter_mut().enumerate() {
			ui.push_id(("onboarding-prompt", p_idx), |ui| {
				design::card(ui, |ui| {
					ui.spacing_mut().item_spacing.y = 8.0;
					ui.horizontal(|ui| {
						ui.add(
							egui::TextEdit::singleline(&mut prompt.title)
								.align(egui::Align2::LEFT_CENTER)
								.char_limit(100)
								.hint_text(translate("server-onboarding-prompt-title-hint"))
								.desired_width((ui.available_width() - 40.0).max(160.0)),
						);
						if icons::button(
							ui,
							icons::Icon::Trash,
							26.0,
							"server-onboarding-delete-prompt",
						)
						.clicked()
						{
							remove_prompt = Some(p_idx);
						}
					});
					ui.horizontal_wrapped(|ui| {
						let kind_key = if prompt.kind == 1 {
							"server-onboarding-prompt-dropdown"
						} else {
							"server-onboarding-prompt-multiple-choice"
						};
						design::Select::from_id_salt(("prompt-kind", p_idx))
							.width(160.0)
							.selected_text(translate(kind_key))
							.show_ui(ui, |ui| {
								ui.selectable_value(
									&mut prompt.kind,
									0,
									translate("server-onboarding-prompt-multiple-choice"),
								);
								ui.selectable_value(
									&mut prompt.kind,
									1,
									translate("server-onboarding-prompt-dropdown"),
								);
							});
						ui.checkbox(
							&mut prompt.required,
							translate("server-onboarding-prompt-required"),
						);
						ui.checkbox(
							&mut prompt.single_select,
							translate("server-onboarding-prompt-single-select"),
						);
						ui.checkbox(
							&mut prompt.in_onboarding,
							translate("server-onboarding-prompt-in-onboarding"),
						);
					});
					design::card_divider(ui);
					let mut remove_opt = None;
					for (o_idx, opt) in prompt.options.iter_mut().enumerate() {
						ui.push_id(("opt", o_idx), |ui| {
							ui.horizontal(|ui| {
								self.emoji_picker.unicode_button(ui, &mut opt.emoji_name);
								ui.add(
									egui::TextEdit::singleline(&mut opt.title)
										.align(egui::Align2::LEFT_CENTER)
										.char_limit(50)
										.hint_text(translate("server-onboarding-option-title-hint"))
										.desired_width(180.0),
								);
								let mut desc = opt.description.clone().unwrap_or_default();
								if ui
									.add(
										egui::TextEdit::singleline(&mut desc)
											.align(egui::Align2::LEFT_CENTER)
											.char_limit(100)
											.hint_text(translate(
												"server-onboarding-option-desc-hint",
											))
											.desired_width(
												(ui.available_width() - 36.0).max(100.0),
											),
									)
									.changed()
								{
									opt.description = (!desc.trim().is_empty()).then_some(desc);
								}
								if icons::button(
									ui,
									icons::Icon::Close,
									24.0,
									"server-onboarding-delete-option",
								)
								.clicked()
								{
									remove_opt = Some(o_idx);
								}
							});
							ui.horizontal_wrapped(|ui| {
								let mut rm_role = None;
								for &rid in &opt.role_ids {
									let rname = roles
										.iter()
										.find(|(id, _)| *id == rid)
										.map_or_else(|| rid.to_string(), |(_, n)| format!("@{n}"));
									if ui.small_button(format!("{rname} ×")).clicked() {
										rm_role = Some(rid);
									}
								}
								if let Some(rid) = rm_role {
									opt.role_ids.retain(|id| *id != rid);
								}
								if opt.role_ids.len() < MAX_ONBOARDING_OPTION_TARGETS {
									let mut add_r = None;
									design::Select::from_id_salt(("opt-role", p_idx, o_idx))
										.width(140.0)
										.selected_text(translate("server-automod-add-role"))
										.show_ui(ui, |ui| {
											for (rid, rname) in &roles {
												if !opt.role_ids.contains(rid)
													&& ui.selectable_label(false, rname).clicked()
												{
													add_r = Some(*rid);
												}
											}
										});
									if let Some(rid) = add_r {
										opt.role_ids.push(rid);
									}
								}
								let mut rm_ch = None;
								for &cid in &opt.channel_ids {
									let cname = channels
										.iter()
										.find(|(id, _)| *id == cid)
										.map_or_else(|| cid.to_string(), |(_, n)| format!("#{n}"));
									if ui.small_button(format!("{cname} ×")).clicked() {
										rm_ch = Some(cid);
									}
								}
								if let Some(cid) = rm_ch {
									opt.channel_ids.retain(|id| *id != cid);
								}
								if opt.channel_ids.len() < MAX_ONBOARDING_OPTION_TARGETS {
									let mut add_c = None;
									design::Select::from_id_salt(("opt-ch", p_idx, o_idx))
										.width(150.0)
										.selected_text(translate("server-automod-add-channel"))
										.show_ui(ui, |ui| {
											for (cid, cname) in &channels {
												if !opt.channel_ids.contains(cid)
													&& ui
														.selectable_label(
															false,
															format!("#{cname}"),
														)
														.clicked()
												{
													add_c = Some(*cid);
												}
											}
										});
									if let Some(cid) = add_c {
										opt.channel_ids.push(cid);
									}
								}
							});
						});
					}
					if let Some(idx) = remove_opt {
						prompt.options.remove(idx);
					}
					if prompt.options.len() < MAX_ADMIN_ONBOARDING_OPTIONS
						&& design::button(
							ui,
							"server-onboarding-add-option",
							design::ButtonKind::Outline,
						)
						.clicked()
					{
						prompt.options.push(AdminOnboardingOption {
							id: Id(0),
							channel_ids: Vec::new(),
							role_ids: Vec::new(),
							emoji_id: None,
							emoji_name: None,
							emoji_animated: false,
							title: translate("server-onboarding-option-default-title"),
							description: None,
						});
					}
				});
			});
			ui.add_space(8.0);
		}
		if let Some(idx) = remove_prompt {
			draft.prompts.remove(idx);
		}
		if draft.prompts.len() < MAX_ADMIN_ONBOARDING_PROMPTS
			&& ui
				.add_enabled_ui(!busy && online, |ui| {
					design::button(
						ui,
						"server-onboarding-add-prompt",
						design::ButtonKind::Outline,
					)
				})
				.inner
				.clicked()
		{
			draft.prompts.push(AdminOnboardingPrompt {
				id: Id(0),
				kind: 0,
				title: translate("server-onboarding-prompt-default-title"),
				single_select: false,
				required: false,
				in_onboarding: true,
				options: Vec::new(),
			});
		}
		if self.draft != self.baseline {
			ui.add_space(12.0);
			let valid = self.draft.as_ref().is_some_and(AdminOnboarding::valid);
			let (save, reset) = design::save_bar(
				ui,
				state
					.server_extras
					.onboarding
					.saving
					.then_some("server-settings-save-bar-saving-changes"),
				!busy && online && valid,
				!busy,
			);
			if reset {
				self.draft.clone_from(&self.baseline);
			}
			if save
				&& let Some(onboarding) = self.draft.clone()
				&& let Some(command) = state.update_admin_onboarding(guild, onboarding)
			{
				commands.push(command);
			}
		}
	}
}
