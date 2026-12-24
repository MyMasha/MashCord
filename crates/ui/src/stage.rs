//! Native Stage Channels (`kind == 13`): topic header, live status, speakers,
//! audience, raised-hand queue, moderator controls, and Start/Edit/End Stage modals.
use crate::{MessagingUi, design, dialog, icons};
use client_core::{Command, State, voice::Phase};
use egui::RichText;
use model::{
	Id,
	stage_events::{
		MAX_STAGE_TOPIC_CHARS, STAGE_PRIVACY_GUILD_ONLY, STAGE_PRIVACY_PUBLIC, StageInstanceCreate,
		StageInstanceEdit, VoiceChannelEffect,
	},
};
use std::collections::BTreeSet;

/// Duration (ms) a floating voice emoji effect remains visible.
pub(crate) const VOICE_EFFECT_TTL_MS: u64 = 4_000;

/// Returns the current Unix time in milliseconds.
pub(crate) fn now_unix_ms() -> u64 {
	std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.map_or(0, |d| d.as_millis() as u64)
}

/// Returns the current UTC timestamp formatted as RFC 3339 (`YYYY-MM-DDTHH:MM:SSZ`).
pub(crate) fn now_iso_utc() -> String {
	let dt = time::OffsetDateTime::now_utc();
	format!(
		"{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
		dt.year(),
		u8::from(dt.month()),
		dt.day(),
		dt.hour(),
		dt.minute(),
		dt.second()
	)
}

#[derive(Clone, Debug)]
struct StageStartDraft {
	channel_id: Id,
	topic: String,
	privacy_level: u8,
	send_start_notification: bool,
}

#[derive(Clone, Debug)]
struct StageEditDraft {
	channel_id: Id,
	topic: String,
	privacy_level: u8,
}

#[derive(Default)]
pub(crate) struct StageUi {
	start_modal: Option<StageStartDraft>,
	edit_modal: Option<StageEditDraft>,
	loaded_channels: BTreeSet<Id>,
	last_generation: u64,
}

/// Paints brief floating emoji effect badges over the bottom-left of `rect`.
pub(crate) fn paint_voice_effects(
	ui: &mut egui::Ui,
	state: &State,
	channel: Id,
	rect: egui::Rect,
	avatars: &mut crate::avatars::Avatars,
) {
	let now = now_unix_ms();
	let effects: Vec<&VoiceChannelEffect> =
		state.voice_channel_effects(channel, now, VOICE_EFFECT_TTL_MS);
	if effects.is_empty() {
		return;
	}
	let colors = design::palette(ui);
	let mut any_live = false;
	for (idx, effect) in effects.iter().rev().take(6).enumerate() {
		let age = now.saturating_sub(effect.received_at_ms);
		if age >= VOICE_EFFECT_TTL_MS {
			continue;
		}
		any_live = true;
		let progress = age as f32 / VOICE_EFFECT_TTL_MS as f32;
		let alpha = if progress < 0.7 {
			1.0
		} else {
			((1.0 - progress) / 0.3).clamp(0.0, 1.0)
		};
		let rise = progress * 64.0;
		let x = rect.left() + 20.0 + (idx as f32 % 3.0) * 86.0;
		let y = rect.bottom() - 88.0 - rise - (idx as f32 / 3.0).floor() * 36.0;
		let label = if let Some(name) = effect.emoji_name.as_deref() {
			name.to_owned()
		} else if effect.sound_id.is_some() {
			crate::i18n::translate("voice-effects-sound-badge")
		} else {
			String::new()
		};
		let sender = crate::voice::participant_user(state, channel, effect.user_id)
			.map_or_else(|| format!("{}", effect.user_id), |u| u.name.clone());
		let pill = egui::Rect::from_min_size(egui::pos2(x, y), egui::vec2(78.0, 28.0));
		if !rect.intersects(pill) {
			continue;
		}
		let painter = ui.painter();
		painter.rect_filled(pill, 14, colors.raised.gamma_multiply(0.92 * alpha));
		painter.rect_stroke(
			pill,
			14,
			egui::Stroke::new(1.0, colors.border.gamma_multiply(alpha)),
			egui::StrokeKind::Inside,
		);
		let mut badge_ui = ui.new_child(
			egui::UiBuilder::new()
				.max_rect(pill.shrink2(egui::vec2(8.0, 2.0)))
				.layout(egui::Layout::left_to_right(egui::Align::Center)),
		);
		badge_ui.set_opacity(alpha);
		if let Some(user) = crate::voice::participant_user(state, channel, effect.user_id) {
			avatars.show(&mut badge_ui, user, 18.0, state.demo);
		}
		badge_ui.add(
			egui::Label::new(
				RichText::new(if label.is_empty() { sender } else { label })
					.size(13.0)
					.color(colors.text_strong),
			)
			.truncate()
			.selectable(false),
		);
	}
	if any_live {
		ui.ctx()
			.request_repaint_after(std::time::Duration::from_millis(50));
	}
}

impl MessagingUi {
	/// Renders a native Stage channel (`kind == 13`) view in the main conversation pane.
	pub(super) fn stage_channel_view(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		channel: Id,
		commands: &mut Vec<Command>,
	) {
		if self.stage_ui.last_generation != state.generation {
			self.stage_ui.loaded_channels.clear();
			self.stage_ui.start_modal = None;
			self.stage_ui.edit_modal = None;
			self.stage_ui.last_generation = state.generation;
		}
		if self.stage_ui.loaded_channels.insert(channel)
			&& let Some(cmd) = state.load_stage_instance(channel)
		{
			commands.push(cmd);
		}

		let colors = design::palette(ui);
		let guild_id = state.channel(channel).and_then(|c| c.guild);
		let channel_name = state
			.channel(channel)
			.map_or_else(|| "Stage".to_owned(), |c| c.name.clone());
		let instance = state.stage_instance(channel).cloned();
		let is_live = instance.is_some();
		let can_manage = state.can_manage_stage(channel);
		let can_request = state.can_request_to_speak(channel);
		let own_id = state.user.as_ref().map(|u| u.id);
		let connected = state.voice.active.as_ref().is_some_and(|c| {
			c.channel == channel && matches!(c.phase, Phase::Connected | Phase::Waiting)
		});
		let own_stage_state = guild_id
			.zip(own_id)
			.and_then(|(g, u)| state.stage_voice_state(g, u).copied());
		let own_suppressed = own_stage_state.is_none_or(|s| s.suppress);
		let own_hand_raised = own_stage_state.is_some_and(|s| s.raised_hand());

		let speakers: Vec<Id> = guild_id
			.map(|g| state.stage_speakers(g, channel))
			.unwrap_or_default();
		let audience: Vec<Id> = guild_id
			.map(|g| state.stage_audience(g, channel))
			.unwrap_or_default();
		let raised_hands: Vec<(Id, i64)> = guild_id
			.map(|g| state.stage_raised_hands(g, channel))
			.unwrap_or_default();

		let full_rect = ui.available_rect_before_wrap();
		let mut join_clicked = false;
		let mut leave_clicked = false;
		let mut raise_toggle: Option<bool> = None;
		let mut move_speaker: Option<(Id, bool)> = None;
		let mut end_stage = false;
		let mut open_start = false;
		let mut open_edit = false;

		egui::Frame::new()
			.fill(colors.chat)
			.inner_margin(egui::Margin::same(16))
			.show(ui, |ui| {
				// Header card: live status badge, Stage Topic, privacy & moderator actions.
				egui::Frame::new()
					.fill(colors.raised)
					.stroke(egui::Stroke::new(1.0, colors.border))
					.corner_radius(12)
					.inner_margin(egui::Margin::same(16))
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						ui.horizontal_wrapped(|ui| {
							ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
							let (badge_key, badge_fill, badge_fg) = if is_live {
								(
									"stage-status-live",
									colors.badge_fill(),
									egui::Color32::WHITE,
								)
							} else {
								("stage-status-offline", colors.hover, colors.muted)
							};
							egui::Frame::new()
								.fill(badge_fill)
								.corner_radius(6)
								.inner_margin(egui::Margin::symmetric(8, 3))
								.show(ui, |ui| {
									ui.label(
										design::semibold(
											ui,
											crate::i18n::translate(badge_key),
											11.0,
										)
										.color(badge_fg),
									);
								});
							if let Some(inst) = &instance {
								let privacy_key = if inst.privacy_level == STAGE_PRIVACY_PUBLIC {
									"stage-privacy-public"
								} else {
									"stage-privacy-guild-only"
								};
								ui.label(
									RichText::new(crate::i18n::translate(privacy_key))
										.size(12.0)
										.color(colors.muted),
								);
							}
							ui.with_layout(
								egui::Layout::right_to_left(egui::Align::Center),
								|ui| {
									if can_manage {
										if is_live {
											if design::button(
												ui,
												"stage-end-button",
												design::ButtonKind::Danger,
											)
											.clicked()
											{
												end_stage = true;
											}
											if design::button(
												ui,
												"stage-edit-button",
												design::ButtonKind::Outline,
											)
											.clicked()
											{
												open_edit = true;
											}
										} else if design::button(
											ui,
											"stage-start-button",
											design::ButtonKind::Primary,
										)
										.clicked()
										{
											open_start = true;
										}
									}
								},
							);
						});
						ui.add_space(6.0);
						let heading = instance
							.as_ref()
							.map_or(channel_name.as_str(), |inst| inst.topic.as_str());
						ui.label(design::semibold(ui, heading, 20.0).color(colors.text_strong));
						if instance.is_none() {
							ui.label(
								RichText::new(crate::i18n::translate("stage-no-topic-hint"))
									.size(13.0)
									.color(colors.muted),
							);
						}
						if let Some(err) = state.stage_events.error {
							ui.add_space(6.0);
							design::notice(ui, design::Level::Error, err);
						}
						ui.add_space(10.0);
						ui.horizontal_wrapped(|ui| {
							ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
							if connected {
								if design::button(
									ui,
									"stage-leave-button",
									design::ButtonKind::Danger,
								)
								.clicked()
								{
									leave_clicked = true;
								}
								if own_suppressed && can_request {
									let key = if own_hand_raised {
										"stage-lower-hand"
									} else {
										"stage-raise-hand"
									};
									if design::button(
										ui,
										key,
										if own_hand_raised {
											design::ButtonKind::Outline
										} else {
											design::ButtonKind::Primary
										},
									)
									.clicked()
									{
										raise_toggle = Some(!own_hand_raised);
									}
								}
								self.soundboard_popover_button(ui, state, channel, commands, false);
								self.voice_effects_popover_button(
									ui, state, channel, commands, false,
								);
							} else if design::button(
								ui,
								"stage-join-button",
								design::ButtonKind::Primary,
							)
							.clicked()
							{
								join_clicked = true;
							}
						});
					});

				ui.add_space(12.0);
				egui::ScrollArea::vertical()
					.id_salt(("stage-scroll", channel))
					.auto_shrink([false, false])
					.show(ui, |ui| {
						// Raised-Hand Queue
						if !raised_hands.is_empty() {
							ui.label(design::eyebrow(
								ui,
								crate::i18n::translate_args(
									"stage-raised-hands-heading",
									&[("count", &raised_hands.len().to_string())],
								),
								colors.warning,
							));
							ui.add_space(6.0);
							ui.horizontal_wrapped(|ui| {
								ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
								for (user_id, _ts) in &raised_hands {
									egui::Frame::new()
										.fill(colors.raised)
										.stroke(egui::Stroke::new(1.0, colors.warning))
										.corner_radius(8)
										.inner_margin(egui::Margin::symmetric(10, 8))
										.show(ui, |ui| {
											ui.horizontal(|ui| {
												let display_name = self.stage_user_avatar(
													ui, state, channel, *user_id, 28.0,
												);
												ui.label(
													design::medium(ui, &display_name, 14.0)
														.color(colors.text_strong),
												);
												if can_manage
													&& design::button(
														ui,
														"stage-move-to-speaker",
														design::ButtonKind::Primary,
													)
													.clicked()
												{
													move_speaker = Some((*user_id, true));
												}
											});
										});
								}
							});
							ui.add_space(14.0);
						}

						// Speakers Grid
						ui.label(design::eyebrow(
							ui,
							crate::i18n::translate_args(
								"stage-speakers-heading",
								&[("count", &speakers.len().to_string())],
							),
							colors.muted,
						));
						ui.add_space(6.0);
						if speakers.is_empty() {
							ui.label(
								RichText::new(crate::i18n::translate("stage-no-speakers"))
									.size(13.0)
									.color(colors.muted),
							);
						} else {
							ui.horizontal_wrapped(|ui| {
								ui.spacing_mut().item_spacing = egui::vec2(10.0, 10.0);
								for user_id in &speakers {
									let speaking = self.voice_speaking.contains(user_id);
									egui::Frame::new()
										.fill(colors.raised)
										.stroke(egui::Stroke::new(
											if speaking { 2.0 } else { 1.0 },
											if speaking {
												colors.positive
											} else {
												colors.border
											},
										))
										.corner_radius(12)
										.inner_margin(egui::Margin::same(14))
										.show(ui, |ui| {
											ui.set_min_width(148.0);
											ui.vertical_centered(|ui| {
												let display_name = self.stage_user_avatar(
													ui, state, channel, *user_id, 52.0,
												);
												ui.add_space(6.0);
												ui.label(
													design::semibold(ui, &display_name, 14.0)
														.color(colors.text_strong),
												);
												if can_manage {
													ui.add_space(6.0);
													if design::button(
														ui,
														"stage-move-to-audience",
														design::ButtonKind::Outline,
													)
													.clicked()
													{
														move_speaker = Some((*user_id, false));
													}
												}
											});
										});
								}
							});
						}

						ui.add_space(16.0);

						// Audience List
						ui.label(design::eyebrow(
							ui,
							crate::i18n::translate_args(
								"stage-audience-heading",
								&[("count", &audience.len().to_string())],
							),
							colors.muted,
						));
						ui.add_space(6.0);
						if audience.is_empty() {
							ui.label(
								RichText::new(crate::i18n::translate("stage-no-audience"))
									.size(13.0)
									.color(colors.muted),
							);
						} else {
							ui.horizontal_wrapped(|ui| {
								ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
								for user_id in &audience {
									egui::Frame::new()
										.fill(colors.raised)
										.stroke(egui::Stroke::new(1.0, colors.border))
										.corner_radius(8)
										.inner_margin(egui::Margin::symmetric(10, 6))
										.show(ui, |ui| {
											ui.horizontal(|ui| {
												let display_name = self.stage_user_avatar(
													ui, state, channel, *user_id, 24.0,
												);
												ui.label(
													design::medium(ui, &display_name, 13.0)
														.color(colors.text),
												);
												if can_manage
													&& icons::button(
														ui,
														icons::Icon::Microphone,
														22.0,
														&crate::i18n::translate(
															"stage-move-to-speaker",
														),
													)
													.clicked()
												{
													move_speaker = Some((*user_id, true));
												}
											});
										});
								}
							});
						}
					});
			});

		paint_voice_effects(ui, state, channel, full_rect, &mut self.avatars);

		if join_clicked {
			let _ = self.request_call_audio(state, channel, false, None, commands);
		}
		if leave_clicked && let Some(cmd) = state.leave_call() {
			commands.push(cmd);
		}
		if let Some(raise) = raise_toggle
			&& let Some(guild) = guild_id
			&& let Some(cmd) = state.set_request_to_speak(guild, channel, raise, now_iso_utc())
		{
			commands.push(cmd);
		}
		if let Some((user_id, speaker)) = move_speaker
			&& let Some(guild) = guild_id
			&& let Some(cmd) = state.set_stage_speaker(guild, channel, Some(user_id), speaker)
		{
			commands.push(cmd);
		}
		if end_stage && let Some(cmd) = state.delete_stage_instance(channel) {
			commands.push(cmd);
		}
		if open_start {
			self.stage_ui.start_modal = Some(StageStartDraft {
				channel_id: channel,
				topic: String::new(),
				privacy_level: STAGE_PRIVACY_GUILD_ONLY,
				send_start_notification: true,
			});
		}
		if open_edit && let Some(inst) = instance {
			self.stage_ui.edit_modal = Some(StageEditDraft {
				channel_id: channel,
				topic: inst.topic,
				privacy_level: inst.privacy_level,
			});
		}
	}

	fn stage_user_avatar(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		channel: Id,
		user_id: Id,
		size: f32,
	) -> String {
		if let Some(user) = crate::voice::participant_user(state, channel, user_id) {
			let name = user.name.clone();
			self.avatars.show(ui, user, size, state.demo);
			name
		} else {
			let fallback = format!("User {user_id}");
			design::avatar(ui, &fallback, size);
			fallback
		}
	}

	/// Shows Start Stage / Edit Stage modal dialogs when active.
	pub(super) fn show_stage_modals(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		if let Some(mut draft) = self.stage_ui.start_modal.take() {
			let mut save = false;
			let mut cancel = false;
			let res = dialog::Dialog::new(
				("stage-start-modal", draft.channel_id),
				crate::i18n::translate("stage-start-modal-title"),
			)
			.icon(icons::Icon::Speaker)
			.width(440.0)
			.show(ctx, |d| {
				d.scroll(320.0, |ui| {
					ui.label(design::eyebrow(
						ui,
						crate::i18n::translate("stage-topic-label"),
						design::palette(ui).muted,
					));
					ui.add_space(4.0);
					ui.add(
						egui::TextEdit::singleline(&mut draft.topic)
							.desired_width(f32::INFINITY)
							.char_limit(MAX_STAGE_TOPIC_CHARS)
							.hint_text(crate::i18n::translate("stage-topic-placeholder")),
					);
					ui.add_space(10.0);
					ui.label(design::eyebrow(
						ui,
						crate::i18n::translate("stage-privacy-label"),
						design::palette(ui).muted,
					));
					ui.add_space(4.0);
					design::Select::from_id_salt("stage-start-privacy")
						.width(ui.available_width())
						.selected_text(crate::i18n::translate(
							if draft.privacy_level == STAGE_PRIVACY_PUBLIC {
								"stage-privacy-public"
							} else {
								"stage-privacy-guild-only"
							},
						))
						.show_ui(ui, |ui| {
							ui.selectable_value(
								&mut draft.privacy_level,
								STAGE_PRIVACY_GUILD_ONLY,
								crate::i18n::translate("stage-privacy-guild-only"),
							);
							ui.selectable_value(
								&mut draft.privacy_level,
								STAGE_PRIVACY_PUBLIC,
								crate::i18n::translate("stage-privacy-public"),
							);
						});
					ui.add_space(10.0);
					design::switch(
						ui,
						"stage-send-notification",
						None,
						&mut draft.send_start_notification,
					);
				});
				d.footer(|ui| {
					let valid = !draft.topic.trim().is_empty()
						&& draft.topic.chars().count() <= MAX_STAGE_TOPIC_CHARS;
					ui.add_enabled_ui(valid && !state.stage_events.busy, |ui| {
						save = dialog::action(ui, "stage-start-button", dialog::Action::Primary)
							.clicked();
					});
					cancel =
						dialog::action(ui, "screen-show-cancel", dialog::Action::Neutral).clicked();
				});
			});
			if save {
				let create = StageInstanceCreate {
					channel_id: draft.channel_id,
					topic: draft.topic.trim().to_owned(),
					privacy_level: draft.privacy_level,
					send_start_notification: draft.send_start_notification,
					guild_scheduled_event_id: None,
				};
				if let Some(cmd) = state.create_stage_instance(create) {
					commands.push(cmd);
				}
			} else if !cancel && !res.close {
				self.stage_ui.start_modal = Some(draft);
			}
		}

		if let Some(mut draft) = self.stage_ui.edit_modal.take() {
			let mut save = false;
			let mut cancel = false;
			let res = dialog::Dialog::new(
				("stage-edit-modal", draft.channel_id),
				crate::i18n::translate("stage-edit-modal-title"),
			)
			.icon(icons::Icon::Pencil)
			.width(440.0)
			.show(ctx, |d| {
				d.scroll(280.0, |ui| {
					ui.label(design::eyebrow(
						ui,
						crate::i18n::translate("stage-topic-label"),
						design::palette(ui).muted,
					));
					ui.add_space(4.0);
					ui.add(
						egui::TextEdit::singleline(&mut draft.topic)
							.desired_width(f32::INFINITY)
							.char_limit(MAX_STAGE_TOPIC_CHARS)
							.hint_text(crate::i18n::translate("stage-topic-placeholder")),
					);
					ui.add_space(10.0);
					ui.label(design::eyebrow(
						ui,
						crate::i18n::translate("stage-privacy-label"),
						design::palette(ui).muted,
					));
					ui.add_space(4.0);
					design::Select::from_id_salt("stage-edit-privacy")
						.width(ui.available_width())
						.selected_text(crate::i18n::translate(
							if draft.privacy_level == STAGE_PRIVACY_PUBLIC {
								"stage-privacy-public"
							} else {
								"stage-privacy-guild-only"
							},
						))
						.show_ui(ui, |ui| {
							ui.selectable_value(
								&mut draft.privacy_level,
								STAGE_PRIVACY_GUILD_ONLY,
								crate::i18n::translate("stage-privacy-guild-only"),
							);
							ui.selectable_value(
								&mut draft.privacy_level,
								STAGE_PRIVACY_PUBLIC,
								crate::i18n::translate("stage-privacy-public"),
							);
						});
				});
				d.footer(|ui| {
					let valid = !draft.topic.trim().is_empty()
						&& draft.topic.chars().count() <= MAX_STAGE_TOPIC_CHARS;
					ui.add_enabled_ui(valid && !state.stage_events.busy, |ui| {
						save = dialog::action(ui, "events-save-button", dialog::Action::Primary)
							.clicked();
					});
					cancel =
						dialog::action(ui, "screen-show-cancel", dialog::Action::Neutral).clicked();
				});
			});
			if save {
				let edit = StageInstanceEdit {
					topic: Some(draft.topic.trim().to_owned()),
					privacy_level: Some(draft.privacy_level),
				};
				if let Some(cmd) = state.update_stage_instance(draft.channel_id, edit) {
					commands.push(cmd);
				}
			} else if !cancel && !res.close {
				self.stage_ui.edit_modal = Some(draft);
			}
		}
	}
}
