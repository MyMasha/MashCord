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
pub(crate) struct Editor {
	edits: NotificationOptions,
	mute_duration: Option<u32>,
	submitted: bool,
	added_overrides: Vec<Id>,
	override_search: String,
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
		.width(500.0)
		.show(ctx, |d| {
			let max_height = (d.available_height() - 220.0).max(160.0);
			d.content(|ui| {
				egui::ScrollArea::vertical()
					.max_height(max_height)
					.show(ui, |ui| {
						let colors = design::palette(ui);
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
								(
									"server-notifications-mute-events",
									current.mute_scheduled_events,
									&mut self.edits.mute_scheduled_events,
								),
							] {
								let mut value = edit.or(original).unwrap_or(false);
								if design::switch(ui, label, None, &mut value).changed() {
									*edit = Some(value);
								}
							}
							let highlights = self
								.edits
								.notify_highlights
								.or(current.notify_highlights)
								.unwrap_or(0);
							design::row(
								ui,
								"server-notifications-highlights",
								Some("server-notifications-highlights-help"),
								|ui| {
									let selected_label = match highlights {
										1 => "server-notifications-highlights-suppress",
										2 => "server-notifications-highlights-enabled",
										_ => "server-notifications-highlights-default",
									};
									design::Select::from_id_salt("server-notify-highlights")
										.width(196.0)
										.selected_text(translate(selected_label))
										.show_ui(ui, |ui| {
											for (val, key) in [
												(0u8, "server-notifications-highlights-default"),
												(1u8, "server-notifications-highlights-suppress"),
												(2u8, "server-notifications-highlights-enabled"),
											] {
												if ui
													.selectable_label(
														highlights == val,
														translate(key),
													)
													.clicked()
												{
													self.edits.notify_highlights = Some(val);
												}
											}
										});
								},
							);
							let mut mobile_push = self
								.edits
								.mobile_push
								.or(current.mobile_push)
								.unwrap_or(true);
							if design::switch(
								ui,
								"server-notifications-mobile-push",
								Some("server-notifications-mobile-push-help"),
								&mut mobile_push,
							)
							.changed()
							{
								self.edits.mobile_push = Some(mobile_push);
							}
						});
						design::card_divider(ui);
						ui.add_space(4.0);
						ui.label(design::eyebrow(
							ui,
							translate("server-notifications-channel-overrides-title"),
							colors.muted,
						));
						dialog::hint(ui, "server-notifications-overrides");
						let channel_busy = state.channel_action_pending();
						let channel_writable =
							(state.demo || state.gateway_connected) && !channel_busy;
						let mut guild_channels: Vec<(Id, u8, String)> = state
							.channels
							.iter()
							.filter(|c| {
								c.guild == Some(guild)
									&& matches!(c.kind, 0 | 2 | 4 | 5 | 13 | 15 | 16)
									&& state.can_view(c.id)
							})
							.map(|c| (c.id, c.kind, c.name.clone()))
							.collect();
						guild_channels.sort_by_key(|a| a.2.to_lowercase());
						let mut override_ids: Vec<Id> = guild_channels
							.iter()
							.filter(|(id, _, _)| {
								state.guild_channel_muted(*id) == Some(true)
									|| matches!(state.channel_notification_level(*id), Some(0..=2))
							})
							.map(|(id, _, _)| *id)
							.collect();
						self.added_overrides
							.retain(|id| guild_channels.iter().any(|(cid, _, _)| cid == id));
						for &id in &self.added_overrides {
							if !override_ids.contains(&id) {
								override_ids.push(id);
							}
						}
						ui.add_enabled_ui(channel_writable, |ui| {
							let add_btn = ui.button(translate("server-notifications-add-override"));
							egui::Popup::menu(&add_btn)
								.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
								.show(|ui| {
									ui.set_width(240.0);
									ui.add(
										egui::TextEdit::singleline(&mut self.override_search)
											.align(egui::Align2::LEFT_CENTER)
											.hint_text(translate(
												"server-notifications-search-channels",
											))
											.char_limit(64)
											.desired_width(f32::INFINITY),
									);
									let q = self.override_search.trim().to_lowercase();
									egui::ScrollArea::vertical()
										.max_height(200.0)
										.show(ui, |ui| {
											for (cid, kind, cname) in &guild_channels {
												if override_ids.contains(cid) {
													continue;
												}
												if !q.is_empty()
													&& !cname.to_lowercase().contains(&q)
												{
													continue;
												}
												let icon = if *kind == 4 {
													icons::Icon::Folder
												} else {
													icons::channel(*kind)
												};
												if ui
													.selectable_label(
														false,
														(
															icons::atom(icon, 14.0, colors.muted),
															cname.as_str(),
														),
													)
													.clicked()
												{
													self.added_overrides.push(*cid);
													self.override_search.clear();
													ui.close();
												}
											}
										});
								});
						});
						if !override_ids.is_empty() {
							ui.add_space(6.0);
							let mut pending_channel_action: Option<(
								Id,
								client_core::channel_actions::Action,
							)> = None;
							let mut remove_local: Option<Id> = None;
							design::card(ui, |ui| {
								for (index, cid) in override_ids.iter().enumerate() {
									let Some((_, kind, cname)) =
										guild_channels.iter().find(|(id, _, _)| id == cid)
									else {
										continue;
									};
									if index > 0 {
										design::card_divider(ui);
									}
									let ch_muted = state.guild_channel_muted(*cid).unwrap_or(false);
									let ch_level =
										state.channel_notification_level(*cid).unwrap_or(3);
									ui.push_id(("notif-override", *cid), |ui| {
										ui.add_enabled_ui(channel_writable, |ui| {
											ui.horizontal(|ui| {
												let icon = if *kind == 4 {
													icons::Icon::Folder
												} else {
													icons::channel(*kind)
												};
												icons::inline(ui, icon, 14.0, colors.muted);
												ui.add(
													egui::Label::new(
														design::medium(ui, cname, 13.0)
															.color(colors.text_strong),
													)
													.truncate(),
												);
												ui.with_layout(
													egui::Layout::right_to_left(
														egui::Align::Center,
													),
													|ui| {
														if icons::button(
															ui,
															icons::Icon::Close,
															24.0,
															"server-notifications-remove-override",
														)
														.clicked()
														{
															remove_local = Some(*cid);
															if ch_muted {
																pending_channel_action = Some((
																	*cid,
																	client_core::channel_actions::Action::Mute(
																		client_core::channel_actions::Mute::Unmute,
																	),
																));
															} else if ch_level != 3 {
																pending_channel_action = Some((
																	*cid,
																	client_core::channel_actions::Action::Notifications(3),
																));
															}
														}
														let mut muted_flag = ch_muted;
														if ui
															.checkbox(
																&mut muted_flag,
																translate(
																	"server-notifications-override-mute",
																),
															)
															.changed()
														{
															let mute = if muted_flag {
																client_core::channel_actions::Mute::Forever
															} else {
																client_core::channel_actions::Mute::Unmute
															};
															pending_channel_action = Some((
																*cid,
																client_core::channel_actions::Action::Mute(mute),
															));
														}
														let level_key = match ch_level {
															0 => "server-notifications-all",
															1 => "server-notifications-mentions",
															2 => "server-notifications-nothing",
															_ => "server-notifications-default",
														};
														design::Select::from_id_salt((
															"override-level",
															*cid,
														))
														.width(134.0)
														.selected_text(translate(level_key))
														.show_ui(ui, |ui| {
															for (val, key) in [
																(
																	3u8,
																	"server-notifications-default",
																),
																(0u8, "server-notifications-all"),
																(
																	1u8,
																	"server-notifications-mentions",
																),
																(
																	2u8,
																	"server-notifications-nothing",
																),
															] {
																if ui
																	.selectable_label(
																		ch_level == val,
																		translate(key),
																	)
																	.clicked() && ch_level != val
																{
																	pending_channel_action = Some((
																		*cid,
																		client_core::channel_actions::Action::Notifications(val),
																	));
																}
															}
														});
													},
												);
											});
										});
									});
								}
							});
							if let Some(id) = remove_local {
								self.added_overrides.retain(|existing| *existing != id);
							}
							if let Some((cid, action)) = pending_channel_action
								&& let Some(command) = state.request_channel_action(cid, action)
							{
								commands.push(command);
							}
						}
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

#[cfg(test)]
mod tests {
	// Synthetic input checks for account notification controls; no service requests are sent.
	use crate::{MessagingUi, design};
	use client_core::{
		Command, Envelope, Event, State,
		server_actions::{Action, NotificationOptions},
	};
	use egui::{Pos2, Rect};
	use model::Id;

	struct Harness {
		ctx: egui::Context,
		view: MessagingUi,
		state: State,
		commands: Vec<Command>,
		size: egui::Vec2,
	}

	fn labels(shape: &egui::Shape, clip: Rect, output: &mut Vec<(String, Rect)>) {
		match shape {
			egui::Shape::Text(text) => {
				let rect = text.visual_bounding_rect();
				if clip.intersects(rect) {
					output.push((text.galley.job.text.clone(), rect));
				}
			}
			egui::Shape::Vec(shapes) => {
				for shape in shapes {
					labels(shape, clip, output);
				}
			}
			_ => {}
		}
	}

	impl Harness {
		fn new(width: f32, height: f32, light: bool) -> Self {
			let ctx = egui::Context::default();
			design::apply(&ctx);
			ctx.set_visuals(if light {
				egui::Visuals::light()
			} else {
				egui::Visuals::dark()
			});
			let mut state = test_support::chat_demo_state();
			let mut snapshot = test_support::permission_snapshot(&state);
			for guild in &mut snapshot.guilds {
				guild.owner = Some(Id(u64::MAX));
				for role in guild.roles.iter_mut().flatten() {
					role.bits = model::permissions::VIEW_CHANNEL;
				}
			}
			state.apply(Envelope {
				generation: state.generation,
				event: Event::Permissions(client_core::permissions::Event::Snapshot(snapshot)),
			});
			assert!(!state.can_manage_guild(Id(10)));
			state.guild_folders = Some(model::guild_folders::Settings {
				folders: vec![model::guild_folders::Folder {
					guild_ids: vec![Id(10)],
					..Default::default()
				}],
				..Default::default()
			});
			state.folders_pending = false;
			state.folders_stale = false;
			Self {
				ctx,
				state,
				commands: vec![],
				size: egui::vec2(width, height),
				view: MessagingUi {
					guild: Some(Id(10)),
					..Default::default()
				},
			}
		}

		fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, Rect)> {
			let mut text = vec![];
			let output = self.ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
					events,
					focused: true,
					..Default::default()
				},
				|ui| {
					self.view.server_menu.header(
						ui,
						&mut self.state,
						Id(10),
						"Synthetic server",
						false,
					);
					self.view.server_menu.show(
						ui.ctx(),
						&mut self.state,
						self.view.guild,
						&mut self.commands,
						&mut self.view.avatars,
					);
				},
			);
			for shape in &output.shapes {
				labels(&shape.shape, shape.clip_rect, &mut text);
			}
			output.drop_without_applying_deltas();
			text
		}

		fn settle(&mut self) -> Vec<(String, Rect)> {
			self.frame(vec![]);
			self.frame(vec![])
		}

		fn point(&mut self, label: &str) -> Pos2 {
			let text = self.settle();
			text.iter()
				.rev()
				.find(|(text, _)| text == label)
				.unwrap_or_else(|| panic!("missing visible control {label}: {text:?}"))
				.1
				.center()
		}

		fn click_at(&mut self, point: Pos2, button: egui::PointerButton) {
			for pressed in [true, false] {
				self.frame(vec![
					egui::Event::PointerMoved(point),
					egui::Event::PointerButton {
						pos: point,
						button,
						pressed,
						modifiers: egui::Modifiers::NONE,
					},
				]);
			}
		}

		fn click(&mut self, label: &str) {
			let point = self.point(label);
			self.click_at(point, egui::PointerButton::Primary);
		}

		fn open(&mut self) {
			self.view
				.server_menu
				.open_notifications(&mut self.state, Id(10));
			self.settle();
		}

		fn shown(&mut self) -> bool {
			self.settle()
				.iter()
				.any(|(text, _)| text == "Use server default")
		}
	}

	#[test]
	fn notification_edits_require_save_and_submit_one_sparse_write() {
		let mut h = Harness::new(900.0, 900.0, false);
		let original = h.state.server_notification_settings(Id(10));
		h.open();
		h.click("Only mentions");
		h.click("Suppress role mentions");
		assert!(h.commands.is_empty());
		assert_eq!(h.state.server_notification_settings(Id(10)), original);
		h.click("Save changes");
		assert_eq!(h.commands.len(), 1);
		let Command::ServerAction { action, request } = h.commands[0] else {
			panic!("expected account settings write");
		};
		assert_eq!(
			action,
			Action::Notifications {
				guild: Id(10),
				options: NotificationOptions {
					level: Some(1),
					suppress_roles: Some(!original.suppress_roles.unwrap_or(false)),
					..Default::default()
				},
			}
		);
		assert!(h.state.server_action_pending());
		h.click("Saving…");
		h.click("All messages");
		assert_eq!(
			h.commands.len(),
			1,
			"pending controls cannot enqueue a second write"
		);
		h.state.apply(Envelope {
			generation: h.state.generation,
			event: Event::ServerAction(client_core::server_actions::Event::Written {
				action,
				request,
				result: Ok(None),
			}),
		});
		h.settle();
		assert!(!h.state.server_action_pending());
		assert_eq!(h.state.server_notification_settings(Id(10)).level, Some(1));
		h.click("Save changes");
		assert_eq!(h.commands.len(), 1, "acknowledged draft is clean");
	}

	#[test]
	fn closing_or_changing_context_discards_unsaved_notification_edits() {
		for reason in 0..4 {
			let mut h = Harness::new(900.0, 900.0, false);
			h.open();
			h.click("Nothing");
			match reason {
				0 => h.click("Close"),
				1 => {
					h.state.generation += 1;
				}
				2 => {
					h.view.guild = None;
				}
				_ => {
					h.state.guilds.retain(|guild| guild.id != Id(10));
				}
			}
			assert!(!h.shown());
			assert!(h.commands.is_empty());
			if reason != 3 {
				h.view.guild = Some(Id(10));
				h.open();
				h.click("Save changes");
				assert!(
					h.commands.is_empty(),
					"reopening must not save an old draft"
				);
			}
		}
	}

	#[test]
	fn timed_server_mute_submits_selected_duration_and_sets_expiry() {
		let mut h = Harness::new(900.0, 900.0, false);
		h.open();
		h.click("Mute server");
		h.click("Until I turn it back on");
		h.click("For 1 Hour");
		h.click("Save changes");
		assert_eq!(h.commands.len(), 1);
		let Command::ServerAction { action, request } = h.commands[0] else {
			panic!("expected server notification write");
		};
		assert_eq!(
			action,
			Action::Notifications {
				guild: Id(10),
				options: NotificationOptions {
					muted: Some(true),
					mute_duration: Some(3600),
					..Default::default()
				},
			}
		);
		h.state.apply(Envelope {
			generation: h.state.generation,
			event: Event::ServerAction(client_core::server_actions::Event::Written {
				action,
				request,
				result: Ok(None),
			}),
		});
		h.settle();
		assert_eq!(
			h.state.server_notification_settings(Id(10)).muted,
			Some(true)
		);
		assert!(h.state.server_mute_until(Id(10)).is_some());
	}
}
