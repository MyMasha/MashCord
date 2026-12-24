//! Server Settings Soundboard administration: list, preview, upload, edit, and delete sounds.
use crate::{avatars::Avatars, design, dialog, i18n::translate, icons};
use client_core::{Command, State};
use egui::RichText;
use model::{
	Id, Patch,
	server_extras::{
		MAX_SOUNDBOARD_DATA_URI, SoundboardCreate, SoundboardEdit, SoundboardSound,
		valid_soundboard_name,
	},
};

struct StagedSound {
	name: String,
	data_uri: String,
	bytes: usize,
	volume: f32,
	emoji: Option<String>,
}

struct EditDraft {
	sound_id: Id,
	original_name: String,
	original_volume: f64,
	original_emoji: Option<String>,
	name: String,
	volume: f32,
	emoji: Option<String>,
}

#[derive(Default)]
pub(crate) struct SoundboardUi {
	pub request: u64,
	file_requested: bool,
	preparing: bool,
	staged: Option<StagedSound>,
	editing: Option<EditDraft>,
	delete: Option<(Id, String)>,
	error: Option<&'static str>,
	submitted: bool,
	emoji_picker: crate::emoji::picker::Picker,
	/// Sound preview requested by clicking Play `(sound_id, volume 0.0..=1.0)`.
	pub preview_requested: Option<(Id, f32)>,
}

impl SoundboardUi {
	pub fn has_changes(&self) -> bool {
		self.preparing || self.staged.is_some() || self.editing.is_some()
	}

	pub fn take_request(&mut self) -> bool {
		std::mem::take(&mut self.file_requested)
	}

	pub fn accept(&mut self, result: Result<Option<(String, String, usize)>, &'static str>) {
		self.preparing = false;
		match result {
			Ok(Some((name, data_uri, bytes))) if data_uri.len() <= MAX_SOUNDBOARD_DATA_URI => {
				self.staged = Some(StagedSound {
					name,
					data_uri,
					bytes,
					volume: 1.0,
					emoji: None,
				});
				self.error = None;
			}
			Ok(Some(_)) => self.error = Some("Prepared soundboard clip exceeds 512 KB."),
			Ok(None) => {}
			Err(err) => self.error = Some(err),
		}
	}

	pub fn load(&mut self, state: &mut State, guild: Id) -> Option<Command> {
		if state.server_extras.soundboard.loading
			|| state.server_extras.soundboard.saving
			|| state.server_extras.soundboard.error.is_some()
			|| (state.server_extras.guild == Some(guild)
				&& state.server_extras.soundboard.items.is_some())
		{
			return None;
		}
		state.load_soundboard_sounds(guild)
	}

	pub fn show(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		guild: Id,
		avatars: &mut Avatars,
		commands: &mut Vec<Command>,
	) {
		ui.set_max_width(ui.available_width().min(850.0));
		if self.submitted && !state.server_extras.soundboard.saving {
			self.submitted = false;
			if state.server_extras.soundboard.error.is_none() {
				self.staged = None;
				self.editing = None;
			}
		}
		let busy = state.server_extras.soundboard.loading || state.server_extras.soundboard.saving;
		let online = state.demo || state.gateway_connected;
		let can_create = state.can_create_soundboard(guild);
		design::page_header(
			ui,
			"server-settings-page-soundboard",
			Some("server-soundboard-subtitle"),
			|ui| {
				if can_create
					&& ui
						.add_enabled_ui(!busy && online && !self.preparing, |ui| {
							design::button(
								ui,
								if self.preparing {
									"theme-editor-toolbar-working"
								} else {
									"server-soundboard-upload"
								},
								design::ButtonKind::Primary,
							)
						})
						.inner
						.clicked()
				{
					self.file_requested = true;
					self.preparing = true;
					self.error = None;
				}
				if ui
					.add_enabled_ui(!busy && online, |ui| {
						design::button(ui, "server-admin-show-reload", design::ButtonKind::Outline)
					})
					.inner
					.clicked() && let Some(command) = state.load_soundboard_sounds(guild)
				{
					commands.push(command);
				}
			},
		);
		if let Some(error) = state.server_extras.soundboard.error.or(self.error) {
			dialog::notice(ui, dialog::Level::Error, error);
		}
		if let Some(staged) = &mut self.staged {
			let mut upload_clicked = false;
			let mut cancel_clicked = false;
			let colors = design::palette(ui);
			design::card(ui, |ui| {
				ui.spacing_mut().item_spacing.y = 8.0;
				ui.label(
					design::semibold(ui, translate("server-soundboard-upload-title"), 15.0)
						.color(colors.text_strong),
				);
				ui.label(
					RichText::new(crate::i18n::translate_args(
						"server-soundboard-file-size",
						&[("kb", &format!("{:.1}", staged.bytes as f64 / 1024.0))],
					))
					.size(12.0)
					.color(colors.muted),
				);
				ui.horizontal(|ui| {
					self.emoji_picker.unicode_button(ui, &mut staged.emoji);
					dialog::input(
						ui,
						egui::TextEdit::singleline(&mut staged.name)
							.align(egui::Align2::LEFT_CENTER)
							.char_limit(32)
							.hint_text(translate("server-soundboard-name-hint")),
					);
				});
				let mut pct = (staged.volume * 100.0).round() as u8;
				ui.horizontal(|ui| {
					dialog::label(ui, "server-soundboard-volume");
					ui.label(
						RichText::new(format!("{pct}%"))
							.monospace()
							.color(colors.text_strong),
					);
				});
				if ui
					.add(egui::Slider::new(&mut pct, 0..=100).show_value(false))
					.changed()
				{
					staged.volume = f32::from(pct) / 100.0;
				}
				let valid = valid_soundboard_name(&staged.name);
				ui.horizontal(|ui| {
					if ui
						.add_enabled_ui(!busy && online && valid, |ui| {
							design::button(
								ui,
								"server-soundboard-upload-submit",
								design::ButtonKind::Primary,
							)
						})
						.inner
						.clicked()
					{
						upload_clicked = true;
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
			});
			if upload_clicked {
				let create = SoundboardCreate {
					name: staged.name.trim().to_owned(),
					sound: staged.data_uri.clone(),
					volume: Some(f64::from(staged.volume)),
					emoji_id: None,
					emoji_name: staged.emoji.clone().filter(|e| !e.is_empty()),
				};
				if let Some(command) = state.create_soundboard_sound(guild, create) {
					commands.push(command);
					self.submitted = true;
				}
			} else if cancel_clicked {
				self.staged = None;
			}
			ui.add_space(12.0);
		}
		if let Some(edit) = &mut self.editing {
			let mut save_clicked = false;
			let mut cancel_clicked = false;
			let colors = design::palette(ui);
			design::card(ui, |ui| {
				ui.spacing_mut().item_spacing.y = 8.0;
				ui.label(
					design::semibold(ui, translate("server-soundboard-edit-title"), 15.0)
						.color(colors.text_strong),
				);
				ui.horizontal(|ui| {
					self.emoji_picker.unicode_button(ui, &mut edit.emoji);
					dialog::input(
						ui,
						egui::TextEdit::singleline(&mut edit.name)
							.align(egui::Align2::LEFT_CENTER)
							.char_limit(32)
							.hint_text(translate("server-soundboard-name-hint")),
					);
				});
				let mut pct = (edit.volume * 100.0).round() as u8;
				ui.horizontal(|ui| {
					dialog::label(ui, "server-soundboard-volume");
					ui.label(
						RichText::new(format!("{pct}%"))
							.monospace()
							.color(colors.text_strong),
					);
				});
				if ui
					.add(egui::Slider::new(&mut pct, 0..=100).show_value(false))
					.changed()
				{
					edit.volume = f32::from(pct) / 100.0;
				}
				let valid = valid_soundboard_name(&edit.name);
				ui.horizontal(|ui| {
					if ui
						.add_enabled_ui(!busy && online && valid, |ui| {
							design::button(
								ui,
								"design-save-bar-save-changes",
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
			});
			if save_clicked {
				let trimmed = edit.name.trim().to_owned();
				let next_vol = f64::from(edit.volume);
				let next_emoji = edit.emoji.clone().filter(|e| !e.is_empty());
				let patch = SoundboardEdit {
					name: (trimmed != edit.original_name).then_some(trimmed),
					volume: ((next_vol - edit.original_volume).abs() > 0.005).then_some(next_vol),
					emoji_id: Patch::Absent,
					emoji_name: if next_emoji == edit.original_emoji {
						Patch::Absent
					} else {
						next_emoji.map_or(Patch::Null, Patch::Value)
					},
				};
				if patch.is_empty() {
					self.editing = None;
				} else if let Some(command) =
					state.update_soundboard_sound(guild, edit.sound_id, patch)
				{
					commands.push(command);
					self.submitted = true;
				}
			} else if cancel_clicked {
				self.editing = None;
			}
			ui.add_space(12.0);
		}
		if state.server_extras.soundboard.loading {
			ui.weak(translate("server-soundboard-loading"));
			return;
		}
		let Some(items) = state.server_extras.soundboard.items.clone() else {
			return;
		};
		if items.is_empty() {
			design::card(ui, |ui| {
				design::empty_state(
					ui,
					icons::Icon::Soundboard,
					"server-soundboard-empty-title",
					"server-soundboard-empty-detail",
				);
			});
		} else {
			let colors = design::palette(ui);
			design::card(ui, |ui| {
				for (index, sound) in items.iter().enumerate() {
					if index > 0 {
						design::card_divider(ui);
					}
					self.sound_row(ui, state, guild, sound, avatars, colors, busy, online);
				}
			});
		}
		if let Some((sound_id, sound_name)) = self.delete.clone() {
			match dialog::Confirm::new(
				"delete-soundboard-sound",
				"server-soundboard-delete-title",
				crate::i18n::translate_args(
					"server-soundboard-delete-body",
					&[("name", &sound_name)],
				),
			)
			.danger()
			.confirm_label("server-soundboard-delete")
			.enabled(!busy && online)
			.show(ui.ctx())
			{
				Some(dialog::Choice::Confirmed) => {
					self.delete = None;
					if let Some(command) = state.delete_soundboard_sound(guild, sound_id) {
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

	#[allow(clippy::too_many_arguments)]
	fn sound_row(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		guild: Id,
		sound: &SoundboardSound,
		avatars: &mut Avatars,
		colors: design::Palette,
		busy: bool,
		online: bool,
	) {
		let can_edit = state.can_edit_soundboard(guild, sound.sound_id);
		ui.push_id(sound.sound_id, |ui| {
			ui.horizontal(|ui| {
				if let Some(emoji_id) = sound.emoji_id {
					if let Some(image) =
						avatars.custom_emoji(ui.ctx(), emoji_id, false, 24.0, state.demo)
					{
						ui.add(image);
					} else {
						icons::inline(ui, icons::Icon::Soundboard, 20.0, colors.muted);
					}
				} else if let Some(unicode) = &sound.emoji_name {
					ui.label(RichText::new(unicode).size(18.0));
				} else {
					icons::inline(ui, icons::Icon::Soundboard, 20.0, colors.muted);
				}
				ui.vertical(|ui| {
					ui.spacing_mut().item_spacing.y = 2.0;
					ui.label(design::semibold(ui, &sound.name, 14.0).color(colors.text_strong));
					let pct = (sound.volume * 100.0).round() as u32;
					let meta = match &sound.user {
						Some(user) => format!("{pct}% · {}", user.name),
						None => format!("{pct}%"),
					};
					ui.label(RichText::new(meta).size(12.0).color(colors.muted));
				});
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					if can_edit {
						ui.add_enabled_ui(!busy && online, |ui| {
							if icons::button(
								ui,
								icons::Icon::Trash,
								28.0,
								"server-soundboard-delete",
							)
							.clicked()
							{
								self.delete = Some((sound.sound_id, sound.name.clone()));
							}
							if icons::button(
								ui,
								icons::Icon::Pencil,
								28.0,
								"server-soundboard-edit-title",
							)
							.clicked()
							{
								self.editing = Some(EditDraft {
									sound_id: sound.sound_id,
									original_name: sound.name.clone(),
									original_volume: sound.volume,
									original_emoji: sound.emoji_name.clone(),
									name: sound.name.clone(),
									volume: sound.volume as f32,
									emoji: sound.emoji_name.clone(),
								});
							}
						});
					}
					if design::button(ui, "server-soundboard-preview", design::ButtonKind::Outline)
						.clicked()
					{
						self.preview_requested = Some((sound.sound_id, sound.volume as f32));
					}
				});
			});
		});
	}
}
