//! Server Settings AutoMod rule directory and editor.
use crate::{design, dialog, i18n::translate, icons};
use client_core::{Command, State};
use egui::RichText;
use model::{
	Id,
	server_extras::{
		AutoModAction, AutoModRule, AutoModRuleEdit, AutoModTriggerMetadata,
		MAX_AUTOMOD_ALLOW_LIST, MAX_AUTOMOD_CUSTOM_MESSAGE_CHARS, MAX_AUTOMOD_EXEMPT_CHANNELS,
		MAX_AUTOMOD_EXEMPT_ROLES, MAX_AUTOMOD_KEYWORDS, MAX_AUTOMOD_MENTION_LIMIT,
		MAX_AUTOMOD_REGEX,
	},
};

const TIMEOUT_OPTIONS: [(u32, &str); 6] = [
	(60, "moderation-duration-60-seconds"),
	(300, "forum-settings-module-5-minutes"),
	(600, "forum-settings-module-10-minutes"),
	(3600, "polls-duration-1-hour"),
	(86_400, "server-invite-expiry-label-1-day"),
	(604_800, "polls-duration-1-week"),
];

struct RuleDraft {
	editing_id: Option<Id>,
	name: String,
	trigger_type: u8,
	enabled: bool,
	keywords_text: String,
	regex_text: String,
	allow_list_text: String,
	preset_profanity: bool,
	preset_sexual: bool,
	preset_slurs: bool,
	mention_limit: u8,
	mention_raid_protection: bool,
	action_block: bool,
	block_message: String,
	action_alert: bool,
	alert_channel: Option<Id>,
	action_timeout: bool,
	timeout_seconds: u32,
	exempt_roles: Vec<Id>,
	exempt_channels: Vec<Id>,
}

impl RuleDraft {
	fn new_for_trigger(trigger_type: u8) -> Self {
		Self {
			editing_id: None,
			name: String::new(),
			trigger_type,
			enabled: true,
			keywords_text: String::new(),
			regex_text: String::new(),
			allow_list_text: String::new(),
			preset_profanity: trigger_type == 4,
			preset_sexual: false,
			preset_slurs: false,
			mention_limit: 5,
			mention_raid_protection: false,
			action_block: true,
			block_message: String::new(),
			action_alert: false,
			alert_channel: None,
			action_timeout: false,
			timeout_seconds: 60,
			exempt_roles: Vec::new(),
			exempt_channels: Vec::new(),
		}
	}

	fn from_rule(rule: &AutoModRule) -> Self {
		let block = rule.actions.iter().find(|a| a.kind == 1);
		let alert = rule.actions.iter().find(|a| a.kind == 2);
		let timeout = rule.actions.iter().find(|a| a.kind == 3);
		Self {
			editing_id: Some(rule.id),
			name: rule.name.clone(),
			trigger_type: rule.trigger_type,
			enabled: rule.enabled,
			keywords_text: rule.trigger_metadata.keyword_filter.join(", "),
			regex_text: rule.trigger_metadata.regex_patterns.join("\n"),
			allow_list_text: rule.trigger_metadata.allow_list.join(", "),
			preset_profanity: rule.trigger_metadata.presets.contains(&1),
			preset_sexual: rule.trigger_metadata.presets.contains(&2),
			preset_slurs: rule.trigger_metadata.presets.contains(&3),
			mention_limit: rule
				.trigger_metadata
				.mention_total_limit
				.unwrap_or(5)
				.clamp(1, MAX_AUTOMOD_MENTION_LIMIT),
			mention_raid_protection: rule.trigger_metadata.mention_raid_protection_enabled,
			action_block: block.is_some(),
			block_message: block
				.and_then(|a| a.custom_message.clone())
				.unwrap_or_default(),
			action_alert: alert.is_some(),
			alert_channel: alert.and_then(|a| a.channel_id),
			action_timeout: timeout.is_some(),
			timeout_seconds: timeout.and_then(|a| a.duration_seconds).unwrap_or(60),
			exempt_roles: rule.exempt_roles.clone(),
			exempt_channels: rule.exempt_channels.clone(),
		}
	}

	fn to_edit(&self) -> AutoModRuleEdit {
		let split_terms = |text: &str, max_items: usize, max_chars: usize| -> Vec<String> {
			text.split([',', '\n'])
				.map(str::trim)
				.filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
				.map(|s| s.chars().take(max_chars).collect::<String>())
				.take(max_items)
				.collect()
		};
		let mut metadata = AutoModTriggerMetadata::default();
		match self.trigger_type {
			1 => {
				metadata.keyword_filter =
					split_terms(&self.keywords_text, MAX_AUTOMOD_KEYWORDS, 60);
				metadata.regex_patterns = self
					.regex_text
					.lines()
					.map(str::trim)
					.filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
					.map(|s| s.chars().take(260).collect())
					.take(MAX_AUTOMOD_REGEX)
					.collect();
				metadata.allow_list =
					split_terms(&self.allow_list_text, MAX_AUTOMOD_ALLOW_LIST, 60);
			}
			4 => {
				if self.preset_profanity {
					metadata.presets.push(1);
				}
				if self.preset_sexual {
					metadata.presets.push(2);
				}
				if self.preset_slurs {
					metadata.presets.push(3);
				}
				metadata.allow_list =
					split_terms(&self.allow_list_text, MAX_AUTOMOD_ALLOW_LIST, 60);
			}
			5 => {
				metadata.mention_total_limit =
					Some(self.mention_limit.clamp(1, MAX_AUTOMOD_MENTION_LIMIT));
				metadata.mention_raid_protection_enabled = self.mention_raid_protection;
			}
			_ => {}
		}
		let mut actions = Vec::new();
		if self.action_block {
			let msg = self.block_message.trim();
			actions.push(AutoModAction {
				kind: 1,
				channel_id: None,
				duration_seconds: None,
				custom_message: (!msg.is_empty())
					.then(|| msg.chars().take(MAX_AUTOMOD_CUSTOM_MESSAGE_CHARS).collect()),
			});
		}
		if self.action_alert
			&& let Some(channel_id) = self.alert_channel
		{
			actions.push(AutoModAction {
				kind: 2,
				channel_id: Some(channel_id),
				duration_seconds: None,
				custom_message: None,
			});
		}
		if self.action_timeout {
			actions.push(AutoModAction {
				kind: 3,
				channel_id: None,
				duration_seconds: Some(self.timeout_seconds.clamp(1, 2_419_200)),
				custom_message: None,
			});
		}
		AutoModRuleEdit {
			name: self.name.trim().to_owned(),
			event_type: if self.trigger_type == 6 { 2 } else { 1 },
			trigger_type: self.trigger_type,
			trigger_metadata: metadata,
			actions,
			enabled: self.enabled,
			exempt_roles: self
				.exempt_roles
				.iter()
				.copied()
				.take(MAX_AUTOMOD_EXEMPT_ROLES)
				.collect(),
			exempt_channels: self
				.exempt_channels
				.iter()
				.copied()
				.take(MAX_AUTOMOD_EXEMPT_CHANNELS)
				.collect(),
		}
	}
}

#[derive(Default)]
pub(crate) struct AutoModUi {
	draft: Option<RuleDraft>,
	submitted: bool,
	delete: Option<(Id, String)>,
}

impl AutoModUi {
	pub fn has_changes(&self) -> bool {
		self.draft.is_some()
	}

	pub fn load(&mut self, state: &mut State, guild: Id) -> Option<Command> {
		if state.server_extras.automod.loading
			|| state.server_extras.automod.saving
			|| state.server_extras.automod.error.is_some()
			|| (state.server_extras.guild == Some(guild)
				&& state.server_extras.automod.items.is_some())
		{
			return None;
		}
		state.load_automod_rules(guild)
	}

	pub fn show(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		guild: Id,
		commands: &mut Vec<Command>,
	) {
		ui.set_max_width(ui.available_width().min(850.0));
		if self.submitted && !state.server_extras.automod.saving {
			self.submitted = false;
			if state.server_extras.automod.error.is_none() {
				self.draft = None;
			}
		}
		let busy = state.server_extras.automod.loading || state.server_extras.automod.saving;
		let online = state.demo || state.gateway_connected;
		design::page_header(
			ui,
			"server-settings-page-automod",
			Some("server-automod-subtitle"),
			|ui| {
				if ui
					.add_enabled_ui(!busy && online && self.draft.is_none(), |ui| {
						design::button(
							ui,
							"server-automod-create-rule",
							design::ButtonKind::Primary,
						)
					})
					.inner
					.clicked()
				{
					self.draft = Some(RuleDraft::new_for_trigger(1));
				}
				if ui
					.add_enabled_ui(!busy && online, |ui| {
						design::button(ui, "server-admin-show-reload", design::ButtonKind::Outline)
					})
					.inner
					.clicked() && let Some(command) = state.load_automod_rules(guild)
				{
					commands.push(command);
				}
			},
		);
		if let Some(error) = state.server_extras.automod.error {
			dialog::notice(ui, dialog::Level::Error, error);
		}
		if self.draft.is_some() {
			self.show_editor(ui, state, guild, commands);
			return;
		}
		if state.server_extras.automod.loading {
			ui.weak(translate("server-automod-loading"));
			return;
		}
		let Some(rules) = state.server_extras.automod.items.clone() else {
			return;
		};
		if rules.is_empty() {
			design::card(ui, |ui| {
				design::empty_state(
					ui,
					icons::Icon::ShieldWarning,
					"server-automod-empty-title",
					"server-automod-empty-detail",
				);
			});
		} else {
			let colors = design::palette(ui);
			design::card(ui, |ui| {
				for (index, rule) in rules.iter().enumerate() {
					if index > 0 {
						design::card_divider(ui);
					}
					ui.push_id(rule.id, |ui| {
						ui.horizontal(|ui| {
							ui.vertical(|ui| {
								ui.spacing_mut().item_spacing.y = 3.0;
								ui.horizontal_wrapped(|ui| {
									ui.label(
										design::semibold(ui, &rule.name, 14.0)
											.color(colors.text_strong),
									);
									let trigger_label = translate(trigger_key(rule.trigger_type));
									egui::Frame::new()
										.fill(colors.base)
										.stroke(egui::Stroke::new(1.0, colors.border))
										.corner_radius(6)
										.inner_margin(egui::Margin::symmetric(6, 2))
										.show(ui, |ui| {
											ui.label(
												RichText::new(trigger_label)
													.size(11.0)
													.color(colors.muted),
											);
										});
								});
								let actions_summary = rule
									.actions
									.iter()
									.map(|a| translate(action_key(a.kind)))
									.collect::<Vec<_>>()
									.join(" · ");
								if !actions_summary.is_empty() {
									ui.label(
										RichText::new(actions_summary)
											.size(12.0)
											.color(colors.muted),
									);
								}
							});
							ui.with_layout(
								egui::Layout::right_to_left(egui::Align::Center),
								|ui| {
									ui.add_enabled_ui(!busy && online, |ui| {
										if icons::button(
											ui,
											icons::Icon::Trash,
											28.0,
											"server-automod-delete-rule",
										)
										.clicked()
										{
											self.delete = Some((rule.id, rule.name.clone()));
										}
										if design::button(
											ui,
											"server-automod-edit-rule",
											design::ButtonKind::Outline,
										)
										.clicked()
										{
											self.draft = Some(RuleDraft::from_rule(rule));
										}
										let mut enabled = rule.enabled;
										if ui
											.checkbox(
												&mut enabled,
												translate("server-automod-enabled"),
											)
											.changed()
										{
											let mut edit = AutoModRuleEdit::from_rule(rule);
											edit.enabled = enabled;
											if let Some(command) =
												state.update_automod_rule(guild, rule.id, edit)
											{
												commands.push(command);
											}
										}
									});
								},
							);
						});
					});
				}
			});
		}
		if let Some((rule_id, rule_name)) = self.delete.clone() {
			match dialog::Confirm::new(
				"delete-automod-rule",
				"server-automod-delete-confirm-title",
				crate::i18n::translate_args(
					"server-automod-delete-confirm-body",
					&[("name", &rule_name)],
				),
			)
			.danger()
			.confirm_label("server-automod-delete-rule")
			.enabled(!busy && online)
			.show(ui.ctx())
			{
				Some(dialog::Choice::Confirmed) => {
					self.delete = None;
					if let Some(command) = state.delete_automod_rule(guild, rule_id) {
						commands.push(command);
					}
				}
				Some(dialog::Choice::Cancelled) => {
					self.delete = None;
				}
				None => {}
			}
		}
	}

	fn show_editor(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		guild: Id,
		commands: &mut Vec<Command>,
	) {
		let Some(draft) = &mut self.draft else {
			return;
		};
		let colors = design::palette(ui);
		let busy = state.server_extras.automod.saving;
		let online = state.demo || state.gateway_connected;
		let is_new = draft.editing_id.is_none();
		let (save_action, cancel_clicked) = design::card(ui, |ui| {
			ui.spacing_mut().item_spacing.y = 10.0;
			ui.label(
				design::semibold(
					ui,
					translate(if is_new {
						"server-automod-create-rule"
					} else {
						"server-automod-edit-rule"
					}),
					16.0,
				)
				.color(colors.text_strong),
			);
			let name_label = dialog::label(ui, "server-automod-rule-name");
			dialog::input(
				ui,
				egui::TextEdit::singleline(&mut draft.name)
					.align(egui::Align2::LEFT_CENTER)
					.char_limit(100)
					.hint_text(translate("server-automod-rule-name-placeholder")),
			)
			.labelled_by(name_label.id);
			if is_new {
				dialog::label(ui, "server-automod-trigger-type");
				design::Select::from_id_salt("automod-trigger-type")
					.width(260.0)
					.selected_text(translate(trigger_key(draft.trigger_type)))
					.show_ui(ui, |ui| {
						for trigger in [1u8, 4, 5, 3] {
							ui.selectable_value(
								&mut draft.trigger_type,
								trigger,
								translate(trigger_key(trigger)),
							);
						}
					});
			}
			design::switch(ui, "server-automod-enabled", None, &mut draft.enabled);
			design::card_divider(ui);
			match draft.trigger_type {
				1 => {
					dialog::label(ui, "server-automod-keywords");
					dialog::input(
						ui,
						egui::TextEdit::multiline(&mut draft.keywords_text)
							.hint_text(translate("server-automod-keywords-hint"))
							.desired_rows(3),
					);
					dialog::label(ui, "server-automod-regex");
					dialog::input(
						ui,
						egui::TextEdit::multiline(&mut draft.regex_text)
							.hint_text(translate("server-automod-regex-hint"))
							.desired_rows(2),
					);
					dialog::label(ui, "server-automod-allow-list");
					dialog::input(
						ui,
						egui::TextEdit::multiline(&mut draft.allow_list_text)
							.hint_text(translate("server-automod-allow-list-hint"))
							.desired_rows(2),
					);
				}
				4 => {
					dialog::label(ui, "server-automod-presets");
					ui.checkbox(
						&mut draft.preset_profanity,
						translate("server-automod-preset-profanity"),
					);
					ui.checkbox(
						&mut draft.preset_sexual,
						translate("server-automod-preset-sexual"),
					);
					ui.checkbox(
						&mut draft.preset_slurs,
						translate("server-automod-preset-slurs"),
					);
					dialog::label(ui, "server-automod-allow-list");
					dialog::input(
						ui,
						egui::TextEdit::multiline(&mut draft.allow_list_text)
							.hint_text(translate("server-automod-allow-list-hint"))
							.desired_rows(2),
					);
				}
				5 => {
					ui.horizontal(|ui| {
						dialog::label(ui, "server-automod-mention-limit");
						ui.label(
							RichText::new(draft.mention_limit.to_string())
								.monospace()
								.color(colors.text_strong),
						);
					});
					ui.add(
						egui::Slider::new(&mut draft.mention_limit, 1..=MAX_AUTOMOD_MENTION_LIMIT)
							.show_value(false),
					);
					design::switch(
						ui,
						"server-automod-mention-raid",
						None,
						&mut draft.mention_raid_protection,
					);
				}
				_ => {
					dialog::hint(ui, "server-automod-spam-help");
				}
			}
			design::card_divider(ui);
			dialog::label(ui, "server-automod-actions");
			ui.checkbox(
				&mut draft.action_block,
				translate("server-automod-action-block"),
			);
			if draft.action_block {
				dialog::input(
					ui,
					egui::TextEdit::singleline(&mut draft.block_message)
						.align(egui::Align2::LEFT_CENTER)
						.char_limit(MAX_AUTOMOD_CUSTOM_MESSAGE_CHARS)
						.hint_text(translate("server-automod-custom-message-hint")),
				);
			}
			ui.checkbox(
				&mut draft.action_alert,
				translate("server-automod-action-alert"),
			);
			if draft.action_alert {
				let channels: Vec<_> = state
					.channels
					.iter()
					.filter(|c| c.guild == Some(guild) && matches!(c.kind, 0 | 5))
					.collect();
				let current_name = draft
					.alert_channel
					.and_then(|id| channels.iter().find(|c| c.id == id))
					.map_or_else(
						|| translate("server-automod-select-alert-channel"),
						|c| format!("#{}", c.name),
					);
				design::Select::from_id_salt("automod-alert-channel")
					.width(260.0)
					.selected_text(current_name)
					.show_ui(ui, |ui| {
						for ch in &channels {
							ui.selectable_value(
								&mut draft.alert_channel,
								Some(ch.id),
								format!("#{}", ch.name),
							);
						}
					});
			}
			ui.checkbox(
				&mut draft.action_timeout,
				translate("server-automod-action-timeout"),
			);
			if draft.action_timeout {
				let current_label = TIMEOUT_OPTIONS
					.iter()
					.find(|(secs, _)| *secs == draft.timeout_seconds)
					.map_or("moderation-duration-60-seconds", |(_, k)| *k);
				design::Select::from_id_salt("automod-timeout-duration")
					.width(200.0)
					.selected_text(translate(current_label))
					.show_ui(ui, |ui| {
						for (secs, key) in TIMEOUT_OPTIONS {
							ui.selectable_value(&mut draft.timeout_seconds, secs, translate(key));
						}
					});
			}
			design::card_divider(ui);
			dialog::label(ui, "server-automod-exempt-roles");
			let roles = state
				.permissions
				.guilds
				.get(&guild)
				.and_then(|g| g.roles.as_deref())
				.unwrap_or_default();
			ui.horizontal_wrapped(|ui| {
				let mut remove_role = None;
				for &rid in &draft.exempt_roles {
					let rname = roles
						.iter()
						.find(|r| r.id == rid)
						.map_or_else(|| rid.to_string(), |r| r.name.clone());
					if ui.button(format!("{rname} ×")).clicked() {
						remove_role = Some(rid);
					}
				}
				if let Some(rid) = remove_role {
					draft.exempt_roles.retain(|id| *id != rid);
				}
				if draft.exempt_roles.len() < MAX_AUTOMOD_EXEMPT_ROLES {
					let mut picked: Option<Id> = None;
					design::Select::from_id_salt("automod-add-exempt-role")
						.width(180.0)
						.selected_text(translate("server-automod-add-role"))
						.show_ui(ui, |ui| {
							for role in roles {
								if role.id != guild
									&& !draft.exempt_roles.contains(&role.id)
									&& ui.selectable_label(false, &role.name).clicked()
								{
									picked = Some(role.id);
								}
							}
						});
					if let Some(rid) = picked {
						draft.exempt_roles.push(rid);
					}
				}
			});
			dialog::label(ui, "server-automod-exempt-channels");
			let all_channels: Vec<(Id, String)> = state
				.channels
				.iter()
				.filter(|c| {
					c.guild == Some(guild) && matches!(c.kind, 0 | 2 | 4 | 5 | 13 | 15 | 16)
				})
				.map(|c| (c.id, c.name.clone()))
				.collect();
			ui.horizontal_wrapped(|ui| {
				let mut remove_ch = None;
				for &cid in &draft.exempt_channels {
					let cname = all_channels
						.iter()
						.find(|(id, _)| *id == cid)
						.map_or_else(|| cid.to_string(), |(_, n)| format!("#{n}"));
					if ui.button(format!("{cname} ×")).clicked() {
						remove_ch = Some(cid);
					}
				}
				if let Some(cid) = remove_ch {
					draft.exempt_channels.retain(|id| *id != cid);
				}
				if draft.exempt_channels.len() < MAX_AUTOMOD_EXEMPT_CHANNELS {
					let mut picked: Option<Id> = None;
					design::Select::from_id_salt("automod-add-exempt-channel")
						.width(180.0)
						.selected_text(translate("server-automod-add-channel"))
						.show_ui(ui, |ui| {
							for (cid, cname) in &all_channels {
								if !draft.exempt_channels.contains(cid)
									&& ui.selectable_label(false, format!("#{cname}")).clicked()
								{
									picked = Some(*cid);
								}
							}
						});
					if let Some(cid) = picked {
						draft.exempt_channels.push(cid);
					}
				}
			});
			let edit = draft.to_edit();
			let valid = edit.valid();
			let editing_id = draft.editing_id;
			let mut save_clicked = false;
			let mut cancel_clicked = false;
			ui.add_space(6.0);
			ui.horizontal(|ui| {
				if ui
					.add_enabled_ui(!busy && online && valid, |ui| {
						design::button(
							ui,
							if busy {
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
					save_clicked = true;
				}
				if ui
					.add_enabled_ui(!busy, |ui| {
						design::button(
							ui,
							"server-admin-dialog-cancel",
							design::ButtonKind::Outline,
						)
					})
					.inner
					.clicked()
				{
					cancel_clicked = true;
				}
			});
			if save_clicked {
				(Some((editing_id, edit)), false)
			} else {
				(None, cancel_clicked)
			}
		});
		if let Some((editing_id, edit)) = save_action {
			let command = match editing_id {
				Some(id) => state.update_automod_rule(guild, id, edit),
				None => state.create_automod_rule(guild, edit),
			};
			if let Some(command) = command {
				commands.push(command);
				self.submitted = true;
			}
		} else if cancel_clicked {
			self.draft = None;
		}
	}
}

fn trigger_key(trigger: u8) -> &'static str {
	match trigger {
		1 => "server-automod-trigger-keyword",
		3 => "server-automod-trigger-spam",
		4 => "server-automod-trigger-preset",
		5 => "server-automod-trigger-mention-spam",
		_ => "server-automod-trigger-profile",
	}
}

fn action_key(kind: u8) -> &'static str {
	match kind {
		1 => "server-automod-action-block",
		2 => "server-automod-action-alert",
		3 => "server-automod-action-timeout",
		_ => "server-automod-action-block-interaction",
	}
}
