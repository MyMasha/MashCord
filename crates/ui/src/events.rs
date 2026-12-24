//! Guild Scheduled Events modal: upcoming/live list, Interested toggle, and
//! Create / Edit / Start / End / Cancel / Delete forms.
use crate::{MessagingUi, design, dialog, icons};
use client_core::{Command, State};
use egui::RichText;
use model::{
	Id, Patch,
	stage_events::{
		EVENT_ENTITY_EXTERNAL, EVENT_ENTITY_STAGE_INSTANCE, EVENT_ENTITY_VOICE,
		EVENT_STATUS_ACTIVE, EVENT_STATUS_CANCELED, EVENT_STATUS_COMPLETED, EVENT_STATUS_SCHEDULED,
		GuildScheduledEvent, GuildScheduledEventCreate, GuildScheduledEventEdit,
		MAX_SCHEDULED_EVENT_DESC_CHARS, MAX_SCHEDULED_EVENT_LOCATION_CHARS,
		MAX_SCHEDULED_EVENT_NAME_CHARS, STAGE_PRIVACY_GUILD_ONLY,
	},
};
use std::collections::BTreeSet;

fn default_iso_offset(seconds_ahead: i64) -> String {
	let dt = time::OffsetDateTime::now_utc() + time::Duration::seconds(seconds_ahead);
	format!(
		"{:04}-{:02}-{:02}T{:02}:{:02}:00Z",
		dt.year(),
		u8::from(dt.month()),
		dt.day(),
		dt.hour(),
		dt.minute()
	)
}

#[derive(Clone, Debug)]
struct EventForm {
	name: String,
	description: String,
	entity_type: u8,
	channel_id: Option<Id>,
	location: String,
	scheduled_start_time: String,
	scheduled_end_time: String,
}

impl EventForm {
	fn fresh(state: &State, guild: Id) -> Self {
		let default_voice = state
			.channels
			.iter()
			.find(|c| c.guild == Some(guild) && c.kind == 2)
			.map(|c| c.id);
		Self {
			name: String::new(),
			description: String::new(),
			entity_type: EVENT_ENTITY_VOICE,
			channel_id: default_voice,
			location: String::new(),
			scheduled_start_time: default_iso_offset(3600),
			scheduled_end_time: default_iso_offset(7200),
		}
	}

	fn from_event(ev: &GuildScheduledEvent) -> Self {
		Self {
			name: ev.name.clone(),
			description: ev.description.clone().unwrap_or_default(),
			entity_type: ev.entity_type,
			channel_id: ev.channel_id,
			location: ev.location.clone().unwrap_or_default(),
			scheduled_start_time: ev.scheduled_start_time.clone(),
			scheduled_end_time: ev.scheduled_end_time.clone().unwrap_or_default(),
		}
	}
}

#[derive(Default)]
pub(crate) struct EventsUi {
	open_guild: Option<Id>,
	create_mode: bool,
	editing_event: Option<Id>,
	form: Option<EventForm>,
	form_error: Option<&'static str>,
	loaded_guilds: BTreeSet<Id>,
	last_generation: u64,
}

impl EventsUi {
	pub(crate) fn open(&mut self, state: &State, guild: Id, create_mode: bool) {
		if self.last_generation != state.generation {
			self.loaded_guilds.clear();
			self.last_generation = state.generation;
		}
		self.open_guild = Some(guild);
		self.create_mode = create_mode;
		self.editing_event = None;
		self.form_error = None;
		self.form = create_mode.then(|| EventForm::fresh(state, guild));
	}

	pub(crate) fn active_or_upcoming_count(state: &State, guild: Id) -> usize {
		state
			.scheduled_events(guild)
			.iter()
			.filter(|ev| matches!(ev.status, EVENT_STATUS_SCHEDULED | EVENT_STATUS_ACTIVE))
			.count()
	}
}

fn status_key_and_color(
	status: u8,
	colors: &design::Palette,
) -> (&'static str, egui::Color32, egui::Color32) {
	match status {
		EVENT_STATUS_ACTIVE => (
			"events-status-live",
			colors.badge_fill(),
			egui::Color32::WHITE,
		),
		EVENT_STATUS_COMPLETED => ("events-status-completed", colors.hover, colors.muted),
		EVENT_STATUS_CANCELED => ("events-status-canceled", colors.hover, colors.danger),
		_ => (
			"events-status-scheduled",
			colors.accent.gamma_multiply(0.22),
			colors.text_strong,
		),
	}
}

fn entity_label(entity_type: u8) -> &'static str {
	match entity_type {
		EVENT_ENTITY_STAGE_INSTANCE => "events-entity-stage",
		EVENT_ENTITY_VOICE => "events-entity-voice",
		_ => "events-entity-external",
	}
}

impl MessagingUi {
	/// Renders the Scheduled Events modal (list + create/edit form) when open.
	pub(super) fn show_events_modal(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let Some(guild) = self.events_ui.open_guild else {
			return;
		};
		if self.events_ui.last_generation != state.generation {
			self.events_ui.loaded_guilds.clear();
			self.events_ui.open_guild = None;
			self.events_ui.form = None;
			self.events_ui.last_generation = state.generation;
			return;
		}
		if self.events_ui.loaded_guilds.insert(guild)
			&& let Some(cmd) = state.load_scheduled_events(guild)
		{
			commands.push(cmd);
		}
		let guild_name = state
			.guild(guild)
			.map_or_else(|| "Server".to_owned(), |g| g.name.clone());
		let can_create = state.can_create_events(guild);
		let can_manage = state.can_manage_events(guild);

		if self.events_ui.create_mode || self.events_ui.editing_event.is_some() {
			self.show_event_form_modal(ctx, state, guild, &guild_name, commands);
			return;
		}

		let mut close = false;
		let mut open_create = false;
		let mut start_edit: Option<GuildScheduledEvent> = None;
		let mut toggle_interest: Option<(Id, bool)> = None;
		let mut set_status: Option<(Id, u8)> = None;
		let mut delete_event: Option<Id> = None;

		let mut events: Vec<GuildScheduledEvent> = state.scheduled_events(guild).to_vec();
		events.sort_by_key(|ev| {
			let rank = match ev.status {
				EVENT_STATUS_ACTIVE => 0,
				EVENT_STATUS_SCHEDULED => 1,
				EVENT_STATUS_COMPLETED => 2,
				_ => 3,
			};
			(rank, ev.scheduled_start_time.clone(), ev.id)
		});

		let res = dialog::Dialog::new(
			("guild-events-modal", guild),
			crate::i18n::translate("events-modal-title"),
		)
		.subtitle(guild_name)
		.icon(icons::Icon::Calendar)
		.width(540.0)
		.show(ctx, |d| {
			d.scroll(380.0, |ui| {
				let colors = design::palette(ui);
				if let Some(err) = state.stage_events.scheduled_events_error {
					design::notice(ui, design::Level::Error, err);
					ui.add_space(8.0);
				}
				if state.stage_events.scheduled_events_loading.contains(&guild) && events.is_empty()
				{
					ui.label(
						RichText::new(crate::i18n::translate("events-loading"))
							.size(13.0)
							.color(colors.muted),
					);
					return;
				}
				if events.is_empty() {
					ui.label(
						RichText::new(crate::i18n::translate("events-empty"))
							.size(14.0)
							.color(colors.muted),
					);
					return;
				}
				for ev in &events {
					let (status_key, status_bg, status_fg) =
						status_key_and_color(ev.status, &colors);
					egui::Frame::new()
						.fill(colors.raised)
						.stroke(egui::Stroke::new(1.0, colors.border))
						.corner_radius(10)
						.inner_margin(egui::Margin::same(12))
						.show(ui, |ui| {
							ui.set_width(ui.available_width());
							ui.horizontal_wrapped(|ui| {
								ui.spacing_mut().item_spacing = egui::vec2(6.0, 4.0);
								egui::Frame::new()
									.fill(status_bg)
									.corner_radius(5)
									.inner_margin(egui::Margin::symmetric(6, 2))
									.show(ui, |ui| {
										ui.label(
											design::semibold(
												ui,
												crate::i18n::translate(status_key),
												10.0,
											)
											.color(status_fg),
										);
									});
								ui.label(
									RichText::new(ev.scheduled_start_time.as_str())
										.size(12.0)
										.color(colors.muted),
								);
								ui.label(
									RichText::new(format!(
										"· {}",
										crate::i18n::translate(entity_label(ev.entity_type))
									))
									.size(12.0)
									.color(colors.muted),
								);
							});
							ui.add_space(4.0);
							ui.label(
								design::semibold(ui, ev.name.as_str(), 15.0)
									.color(colors.text_strong),
							);
							if let Some(desc) = ev.description.as_deref()
								&& !desc.trim().is_empty()
							{
								ui.label(RichText::new(desc).size(13.0).color(colors.text));
							}
							let where_text = if let Some(cid) = ev.channel_id {
								state.channel(cid).map(|c| format!("#{}", c.name))
							} else {
								ev.location.clone()
							};
							if let Some(loc) = where_text {
								ui.label(RichText::new(loc).size(12.0).color(colors.muted));
							}
							ui.add_space(6.0);
							ui.horizontal_wrapped(|ui| {
								ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
								let interested = ev.interested_by_me;
								let interest_label = if interested {
									"events-interested-active"
								} else {
									"events-interested-button"
								};
								if matches!(ev.status, EVENT_STATUS_SCHEDULED | EVENT_STATUS_ACTIVE)
									&& design::button(
										ui,
										interest_label,
										if interested {
											design::ButtonKind::Primary
										} else {
											design::ButtonKind::Outline
										},
									)
									.clicked()
								{
									toggle_interest = Some((ev.id, !interested));
								}
								let count = ev.user_count.unwrap_or(0);
								ui.label(
									RichText::new(crate::i18n::translate_args(
										"events-interested-count",
										&[("count", &count.to_string())],
									))
									.size(12.0)
									.color(colors.muted),
								);
								if can_manage {
									if ev.status == EVENT_STATUS_SCHEDULED
										&& design::button(
											ui,
											"events-start-button",
											design::ButtonKind::Outline,
										)
										.clicked()
									{
										set_status = Some((ev.id, EVENT_STATUS_ACTIVE));
									}
									if ev.status == EVENT_STATUS_ACTIVE
										&& design::button(
											ui,
											"events-end-button",
											design::ButtonKind::Outline,
										)
										.clicked()
									{
										set_status = Some((ev.id, EVENT_STATUS_COMPLETED));
									}
									if ev.status == EVENT_STATUS_SCHEDULED
										&& design::button(
											ui,
											"events-cancel-event-button",
											design::ButtonKind::Outline,
										)
										.clicked()
									{
										set_status = Some((ev.id, EVENT_STATUS_CANCELED));
									}
									if matches!(
										ev.status,
										EVENT_STATUS_SCHEDULED | EVENT_STATUS_ACTIVE
									) && design::button(
										ui,
										"events-edit-button",
										design::ButtonKind::Outline,
									)
									.clicked()
									{
										start_edit = Some(ev.clone());
									}
									if design::button(
										ui,
										"events-delete-button",
										design::ButtonKind::Danger,
									)
									.clicked()
									{
										delete_event = Some(ev.id);
									}
								}
							});
						});
					ui.add_space(8.0);
				}
			});
			d.footer(|ui| {
				if can_create
					&& design::button(ui, "events-create-button", dialog::Action::Primary).clicked()
				{
					open_create = true;
				}
				close =
					dialog::action(ui, "events-close-button", dialog::Action::Neutral).clicked();
			});
		});

		if let Some((event_id, interested)) = toggle_interest
			&& let Some(cmd) = state.set_scheduled_event_interest(guild, event_id, interested)
		{
			commands.push(cmd);
		}
		if let Some((event_id, status)) = set_status {
			let edit = GuildScheduledEventEdit {
				status: Some(status),
				..Default::default()
			};
			if let Some(cmd) = state.update_scheduled_event(guild, event_id, edit) {
				commands.push(cmd);
			}
		}
		if let Some(event_id) = delete_event
			&& let Some(cmd) = state.delete_scheduled_event(guild, event_id)
		{
			commands.push(cmd);
		}
		if open_create {
			self.events_ui.create_mode = true;
			self.events_ui.editing_event = None;
			self.events_ui.form_error = None;
			self.events_ui.form = Some(EventForm::fresh(state, guild));
		} else if let Some(ev) = start_edit {
			self.events_ui.create_mode = false;
			self.events_ui.editing_event = Some(ev.id);
			self.events_ui.form_error = None;
			self.events_ui.form = Some(EventForm::from_event(&ev));
		} else if close || res.close {
			self.events_ui.open_guild = None;
			self.events_ui.form = None;
		}
	}

	fn show_event_form_modal(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		guild: Id,
		guild_name: &str,
		commands: &mut Vec<Command>,
	) {
		let editing_id = self.events_ui.editing_event;
		let mut form = self
			.events_ui
			.form
			.take()
			.unwrap_or_else(|| EventForm::fresh(state, guild));
		let mut save = false;
		let mut back = false;
		let title_key = if editing_id.is_some() {
			"events-edit-modal-title"
		} else {
			"events-create-modal-title"
		};

		let target_kind = match form.entity_type {
			EVENT_ENTITY_STAGE_INSTANCE => Some(13),
			EVENT_ENTITY_VOICE => Some(2),
			_ => None,
		};
		let channels: Vec<(Id, String)> = target_kind
			.map(|kind| {
				state
					.channels
					.iter()
					.filter(|c| c.guild == Some(guild) && c.kind == kind)
					.map(|c| (c.id, c.name.clone()))
					.collect()
			})
			.unwrap_or_default();
		if target_kind.is_some()
			&& form
				.channel_id
				.is_none_or(|cid| !channels.iter().any(|(id, _)| *id == cid))
		{
			form.channel_id = channels.first().map(|(id, _)| *id);
		}

		let res = dialog::Dialog::new(
			("guild-event-form", guild, editing_id),
			crate::i18n::translate(title_key),
		)
		.subtitle(guild_name.to_owned())
		.icon(icons::Icon::Calendar)
		.width(480.0)
		.show(ctx, |d| {
			d.scroll(380.0, |ui| {
				let colors = design::palette(ui);
				ui.label(design::eyebrow(
					ui,
					crate::i18n::translate("events-name-label"),
					colors.muted,
				));
				ui.add_space(4.0);
				ui.add(
					egui::TextEdit::singleline(&mut form.name)
						.desired_width(f32::INFINITY)
						.char_limit(MAX_SCHEDULED_EVENT_NAME_CHARS),
				);
				ui.add_space(10.0);

				ui.label(design::eyebrow(
					ui,
					crate::i18n::translate("events-type-label"),
					colors.muted,
				));
				ui.add_space(4.0);
				design::Select::from_id_salt("event-entity-type")
					.width(ui.available_width())
					.selected_text(crate::i18n::translate(entity_label(form.entity_type)))
					.show_ui(ui, |ui| {
						for et in [
							EVENT_ENTITY_VOICE,
							EVENT_ENTITY_STAGE_INSTANCE,
							EVENT_ENTITY_EXTERNAL,
						] {
							ui.selectable_value(
								&mut form.entity_type,
								et,
								crate::i18n::translate(entity_label(et)),
							);
						}
					});
				ui.add_space(10.0);

				if form.entity_type == EVENT_ENTITY_EXTERNAL {
					ui.label(design::eyebrow(
						ui,
						crate::i18n::translate("events-location-label"),
						colors.muted,
					));
					ui.add_space(4.0);
					ui.add(
						egui::TextEdit::singleline(&mut form.location)
							.desired_width(f32::INFINITY)
							.char_limit(MAX_SCHEDULED_EVENT_LOCATION_CHARS),
					);
				} else {
					ui.label(design::eyebrow(
						ui,
						crate::i18n::translate("events-channel-label"),
						colors.muted,
					));
					ui.add_space(4.0);
					let selected_name = form
						.channel_id
						.and_then(|cid| channels.iter().find(|(id, _)| *id == cid))
						.map_or_else(
							|| crate::i18n::translate("events-no-channel"),
							|(_, n)| n.clone(),
						);
					design::Select::from_id_salt("event-channel")
						.width(ui.available_width())
						.selected_text(selected_name)
						.show_ui(ui, |ui| {
							for (cid, cname) in &channels {
								ui.selectable_value(&mut form.channel_id, Some(*cid), cname);
							}
						});
				}
				ui.add_space(10.0);

				ui.label(design::eyebrow(
					ui,
					crate::i18n::translate("events-start-time-label"),
					colors.muted,
				));
				ui.add_space(4.0);
				ui.add(
					egui::TextEdit::singleline(&mut form.scheduled_start_time)
						.desired_width(f32::INFINITY),
				);
				ui.add_space(10.0);

				ui.label(design::eyebrow(
					ui,
					crate::i18n::translate("events-end-time-label"),
					colors.muted,
				));
				ui.add_space(4.0);
				ui.add(
					egui::TextEdit::singleline(&mut form.scheduled_end_time)
						.desired_width(f32::INFINITY),
				);
				ui.add_space(10.0);

				ui.label(design::eyebrow(
					ui,
					crate::i18n::translate("events-description-label"),
					colors.muted,
				));
				ui.add_space(4.0);
				ui.add(
					egui::TextEdit::multiline(&mut form.description)
						.desired_width(f32::INFINITY)
						.desired_rows(3)
						.char_limit(MAX_SCHEDULED_EVENT_DESC_CHARS),
				);
				if let Some(err) = self.events_ui.form_error {
					ui.add_space(8.0);
					design::notice(ui, design::Level::Error, err);
				}
			});
			d.footer(|ui| {
				let save_key = if editing_id.is_some() {
					"events-save-button"
				} else {
					"events-create-button"
				};
				ui.add_enabled_ui(!state.stage_events.busy, |ui| {
					save = dialog::action(ui, save_key, dialog::Action::Primary).clicked();
				});
				back = dialog::action(ui, "screen-show-cancel", dialog::Action::Neutral).clicked();
			});
		});

		if save {
			let name = form.name.trim().to_owned();
			let description =
				(!form.description.trim().is_empty()).then(|| form.description.trim().to_owned());
			let start = form.scheduled_start_time.trim().to_owned();
			let end = (!form.scheduled_end_time.trim().is_empty())
				.then(|| form.scheduled_end_time.trim().to_owned());
			let location = (form.entity_type == EVENT_ENTITY_EXTERNAL
				&& !form.location.trim().is_empty())
			.then(|| form.location.trim().to_owned());
			let channel_id = (form.entity_type != EVENT_ENTITY_EXTERNAL)
				.then_some(form.channel_id)
				.flatten();

			if let Some(event_id) = editing_id {
				let edit = GuildScheduledEventEdit {
					channel_id: if form.entity_type == EVENT_ENTITY_EXTERNAL {
						Patch::Null
					} else {
						channel_id.map_or(Patch::Absent, Patch::Value)
					},
					name: Some(name),
					description: description.map_or(Patch::Null, Patch::Value),
					scheduled_start_time: Some(start),
					scheduled_end_time: end.map_or(Patch::Absent, Patch::Value),
					privacy_level: Some(STAGE_PRIVACY_GUILD_ONLY),
					status: None,
					entity_type: Some(form.entity_type),
					location: location.map_or(Patch::Absent, Patch::Value),
					image: Patch::Absent,
				};
				if edit.valid() {
					if let Some(cmd) = state.update_scheduled_event(guild, event_id, edit) {
						commands.push(cmd);
					}
					self.events_ui.create_mode = false;
					self.events_ui.editing_event = None;
					self.events_ui.form_error = None;
					self.events_ui.form = None;
				} else {
					self.events_ui.form_error = Some("Check event name, schedule, and location");
					self.events_ui.form = Some(form);
				}
			} else {
				let create = GuildScheduledEventCreate {
					channel_id,
					name,
					description,
					scheduled_start_time: start,
					scheduled_end_time: end,
					privacy_level: STAGE_PRIVACY_GUILD_ONLY,
					entity_type: form.entity_type,
					location,
					image: None,
				};
				if create.valid() {
					if let Some(cmd) = state.create_scheduled_event(guild, create) {
						commands.push(cmd);
					}
					self.events_ui.create_mode = false;
					self.events_ui.editing_event = None;
					self.events_ui.form_error = None;
					self.events_ui.form = None;
				} else {
					self.events_ui.form_error = Some("Check event name, schedule, and location");
					self.events_ui.form = Some(form);
				}
			}
		} else if back || res.close {
			self.events_ui.create_mode = false;
			self.events_ui.editing_event = None;
			self.events_ui.form_error = None;
			self.events_ui.form = None;
		} else {
			self.events_ui.form = Some(form);
		}
	}
}
