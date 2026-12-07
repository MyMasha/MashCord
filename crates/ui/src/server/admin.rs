//! On-demand emoji and member administration inside the shared server settings shell.
use crate::{avatars::Avatars, design, icons, user_menu};
use client_core::{Command, State};
use egui::RichText;
use model::{
	Id,
	server_admin::{Action, Member, Query},
};

struct Upload {
	name: String,
	image: String,
	animated: bool,
	texture: egui::TextureHandle,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum AdminTab {
	Emoji,
	Members,
	Bans,
}
enum Dialog {
	Rename {
		id: Id,
		name: String,
	},
	Delete {
		id: Id,
		name: String,
	},
	Nickname {
		user: Id,
		name: String,
	},
	Kick {
		user: Id,
		name: String,
	},
	Unban {
		user: Id,
		name: String,
		reason: String,
	},
	BanById {
		user: Id,
		delete_seconds: u32,
		delete_label_key: &'static str,
		reason: String,
	},
	Prune {
		days: u8,
		counted: Option<u8>,
	},
}
#[derive(Default)]
pub(crate) struct Admin {
	pub request: u64,
	files: Option<Vec<std::path::PathBuf>>,
	preparing: bool,
	uploads: Vec<Upload>,
	uploading: bool,
	submitted_upload: bool,
	error: Option<&'static str>,
	dialog: Option<Dialog>,
	dialog_submitted: bool,
	query: Query,
	query_initialized: bool,
	query_changed: Option<f64>,
	ban_search: String,
	ban_user_id: String,
	ban_delete_choice: usize,
	ban_reason: String,
	ban_submitted: bool,
	pub user_action: Option<user_menu::Action>,
	pub message: Option<Id>,
}
impl Admin {
	pub fn preparing(&self) -> bool {
		self.preparing || self.uploading
	}
	pub fn overlay_open(&self) -> bool {
		self.dialog.is_some()
	}
	pub fn has_changes(&self) -> bool {
		self.preparing || !self.uploads.is_empty() || self.dialog_submitted || self.ban_submitted
	}
	pub fn queue_files(&mut self, paths: Vec<std::path::PathBuf>) {
		if self.preparing() {
			self.error =
				Some("Wait for the current emoji images to finish preparing or uploading.");
			return;
		}
		if paths.len() > 10
			|| paths.iter().any(|path| path.as_os_str().len() > 32768)
			|| !self.uploads.is_empty()
		{
			self.error =
				Some("Finish the current uploads first. Choose up to 10 images at a time.");
			return;
		}
		self.files = Some(paths);
		self.preparing = true;
		self.error = None;
	}
	pub fn take_files(&mut self) -> Option<Vec<std::path::PathBuf>> {
		self.files.take()
	}
	pub fn navigation_error(&mut self) {
		self.error =
			Some("Save or discard your server settings changes before opening the conversation.");
	}
	pub fn accept_files(
		&mut self,
		ctx: &egui::Context,
		result: Result<Vec<(String, String, bool, egui::ColorImage)>, &'static str>,
	) {
		if !self.preparing {
			return;
		}
		self.preparing = false;
		match result {
			Err(error) => self.error = Some(error),
			Ok(files)
				if files.len() <= 10
					&& files.iter().all(|(name, data, _, image)| {
						name.len() <= 128
							&& data.len() <= model::server_admin::MAX_IMAGE_URI
							&& (1..=128).contains(&image.resolution()[0])
							&& (1..=128).contains(&image.resolution()[1])
							&& image.pixels().len() == image.resolution()[0] * image.resolution()[1]
					}) =>
			{
				self.uploads = files
					.into_iter()
					.enumerate()
					.map(|(i, (name, image, animated, preview))| Upload {
						name,
						image,
						animated,
						texture: ctx.load_texture(
							format!("server-emoji-upload-{i}"),
							preview,
							egui::TextureOptions::LINEAR,
						),
					})
					.collect();
			}
			Ok(_) => self.error = Some("The selected images exceed the emoji upload limits."),
		}
	}
	pub fn load(&mut self, state: &mut State, guild: Id, tab: AdminTab) -> Option<Command> {
		if tab == AdminTab::Members && !self.query_initialized {
			if state.server_admin.guild == Some(guild) {
				self.query.clone_from(&state.server_admin.query);
			}
			self.query_initialized = true;
		}
		if state.server_admin.pending
			|| (state.server_admin.guild == Some(guild)
				&& (state.server_admin.error.is_some()
					|| match tab {
						AdminTab::Members => state.server_admin.members.is_some(),
						AdminTab::Emoji => state.server_admin.emojis.is_some(),
						AdminTab::Bans => state.server_admin.bans.is_some(),
					})) {
			return None;
		}
		state.request_server_admin(
			guild,
			match tab {
				AdminTab::Members => Action::LoadMembers(self.query.clone()),
				AdminTab::Emoji => Action::LoadEmojis,
				AdminTab::Bans => Action::LoadBans,
			},
		)
	}
	pub fn sync(&mut self, state: &mut State, guild: Id, commands: &mut Vec<Command>) {
		if self.submitted_upload && !state.server_admin.pending {
			self.submitted_upload = false;
			if state.server_admin.error.is_none() {
				if !self.uploads.is_empty() {
					self.uploads.remove(0);
				}
			} else {
				self.uploading = false;
			}
		}
		if self.dialog_submitted && !state.server_admin.pending {
			self.dialog_submitted = false;
			if state.server_admin.error.is_none()
				&& !matches!(self.dialog, Some(Dialog::Prune { .. }))
			{
				self.dialog = None;
			}
		}
		if self.ban_submitted && !state.server_admin.pending {
			self.ban_submitted = false;
			if state.server_admin.error.is_none() {
				self.ban_user_id.clear();
				self.ban_reason.clear();
				self.ban_delete_choice = 0;
				if let Some(command) = state.request_server_admin(guild, Action::LoadBans) {
					commands.push(command);
				}
			}
		}
		if !state.can_create_guild_emoji(guild) {
			self.uploads.clear();
			self.uploading = false;
			self.preparing = false;
			self.files = None;
		}
		if self.uploading && !state.server_admin.pending {
			if let Some(upload) = self.uploads.first() {
				if let Some(command) = state.request_server_admin(
					guild,
					Action::CreateEmoji {
						name: upload.name.clone(),
						image: upload.image.clone(),
					},
				) {
					self.submitted_upload = true;
					commands.push(command);
				} else {
					self.uploading = false;
					self.error = Some(
						"This emoji cannot be uploaded. Check its name, available slots, and your permissions.",
					);
				}
			} else {
				self.uploading = false;
			}
		}
	}
	#[allow(clippy::too_many_arguments)]
	pub fn show(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		guild: Id,
		tab: AdminTab,
		avatars: &mut Avatars,
		profile: &mut crate::profiles::ProfileSession,
		commands: &mut Vec<Command>,
	) {
		ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
		self.sync(state, guild, commands);
		match tab {
			AdminTab::Members => {
				design::page_header(
					ui,
					"server-admin-members-server-members",
					Some("server-members-header-subtitle"),
					|ui| {
						if state.can_prune_guild(guild)
							&& ui
								.add_enabled_ui(
									!state.server_admin.pending
										&& !state.server_admin.needs_refresh,
									|ui| {
										design::button(
											ui,
											"server-admin-members-prune",
											design::ButtonKind::Outline,
										)
									},
								)
								.inner
								.clicked()
						{
							self.dialog = Some(Dialog::Prune {
								days: 7,
								counted: None,
							});
						}
					},
				);
			}
			AdminTab::Emoji => {
				design::page_header(
					ui,
					"server-admin-emojis-emoji",
					Some("server-admin-emojis-add-custom-emoji-that-anyone-can-use-in-this-server"),
					|ui| {
						if state.can_create_guild_emoji(guild)
							&& ui
								.add_enabled_ui(
									!self.preparing()
										&& self.uploads.is_empty() && !state.server_admin.pending
										&& !state.server_admin.needs_refresh,
									|ui| {
										design::button(
											ui,
											"server-admin-emojis-upload-emoji",
											design::ButtonKind::Primary,
										)
									},
								)
								.inner
								.clicked()
						{
							self.queue_files(Vec::new());
						}
					},
				);
			}
			AdminTab::Bans => {
				design::page_header(
					ui,
					"Bans",
					Some(
						"Manage banned accounts, inspect reasons, unban users, or ban by Discord User ID.",
					),
					|ui| {
						if ui
							.add_enabled_ui(!state.server_admin.pending, |ui| {
								design::button(
									ui,
									"server-admin-show-reload",
									design::ButtonKind::Outline,
								)
							})
							.inner
							.clicked() && let Some(command) =
							state.request_server_admin(guild, Action::LoadBans)
						{
							commands.push(command);
							self.error = None;
						}
					},
				);
			}
		}
		if let Some(error) = state.server_admin.error.or(self.error) {
			design::notice(ui, design::Level::Error, error);
			if ui
				.add_enabled(
					!state.server_admin.pending,
					egui::Button::new(crate::i18n::translate("server-admin-show-reload")),
				)
				.clicked() && let Some(command) = state.request_server_admin(
				guild,
				match tab {
					AdminTab::Members => Action::LoadMembers(self.query.clone()),
					AdminTab::Emoji => Action::LoadEmojis,
					AdminTab::Bans => Action::LoadBans,
				},
			) {
				commands.push(command);
				self.error = None;
			}
		}
		let loaded = match tab {
			AdminTab::Members => state.server_admin.members.is_some(),
			AdminTab::Emoji => state.server_admin.emojis.is_some(),
			AdminTab::Bans => state.server_admin.bans.is_some(),
		};
		// A first load sketches the list where it will appear; saves and reloads keep this line.
		if state.server_admin.pending && (loaded || state.server_admin.saving) {
			ui.horizontal(|ui| {
				ui.spinner();
				ui.weak(crate::i18n::translate_if_key(
					if state.server_admin.saving {
						"server-admin-show-saving-changes"
					} else {
						"server-admin-show-loading"
					},
				));
			});
		}
		ui.add_enabled_ui(!state.server_admin.needs_refresh, |ui| match tab {
			AdminTab::Members => self.members(ui, state, guild, avatars, profile, commands),
			AdminTab::Emoji => self.emojis(ui, state, guild, avatars, profile),
			AdminTab::Bans => self.bans(ui, state, guild, avatars, profile),
		});
	}
	fn bans(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		guild: Id,
		avatars: &mut Avatars,
		profile: &mut crate::profiles::ProfileSession,
	) {
		let colors = design::palette(ui);
		// Inline Ban User by ID form with BetterBanReasons presets.
		design::group(ui, "Ban User by ID", |ui| {
			ui.spacing_mut().item_spacing.y = 8.0;
			let id_label = crate::dialog::label(ui, "Discord User ID");
			crate::dialog::input(
				ui,
				egui::TextEdit::singleline(&mut self.ban_user_id)
					.align(egui::Align2::LEFT_CENTER)
					.hint_text("Enter numeric User ID (e.g. 123456789012345678)")
					.char_limit(24)
					.desired_width(f32::INFINITY),
			)
			.labelled_by(id_label.id);
			let parsed_id = self
				.ban_user_id
				.trim()
				.parse::<u64>()
				.ok()
				.filter(|&id| id != 0)
				.map(Id);
			crate::dialog::label(ui, "moderation-delete-history");
			let history = &crate::moderation::HISTORY;
			let selected_history = history
				.get(self.ban_delete_choice)
				.copied()
				.unwrap_or(history[0]);
			crate::design::Select::from_id_salt("server-bans-delete-history")
				.selected_text(crate::i18n::translate(selected_history.1))
				.width(ui.available_width().min(280.0))
				.show_ui(ui, |ui| {
					for (index, option) in history.iter().enumerate() {
						ui.selectable_value(
							&mut self.ban_delete_choice,
							index,
							crate::i18n::translate(option.1),
						);
					}
				});
			crate::moderation::ban_reason_picker(
				ui,
				"server-bans-ban-by-id-reason",
				&mut self.ban_reason,
			);
			let can_submit = parsed_id.is_some_and(|user| state.can_ban_by_id(guild, user))
				&& !state.server_admin.pending
				&& !state.server_admin.needs_refresh
				&& (state.demo
					|| (state.gateway_connected
						&& state.auth == client_core::auth::AuthState::Authenticated));
			ui.horizontal(|ui| {
				if ui
					.add_enabled_ui(can_submit, |ui| {
						design::button(ui, "Ban User", design::ButtonKind::Danger)
					})
					.inner
					.clicked() && let Some(user) = parsed_id
				{
					self.dialog = Some(Dialog::BanById {
						user,
						delete_seconds: selected_history.0,
						delete_label_key: selected_history.1,
						reason: self.ban_reason.trim().to_owned(),
					});
					self.error = None;
				}
				if !self.ban_user_id.trim().is_empty() && parsed_id.is_none() {
					ui.label(
						RichText::new("Enter a valid numeric Discord User ID.")
							.size(12.0)
							.color(colors.danger),
					);
				}
			});
		});
		ui.add_space(16.0);
		design::section(ui, "Banned Users", None);
		let search_width = (ui.available_width() - 44.0).clamp(140.0, 360.0);
		egui::Frame::new()
			.stroke(egui::Stroke::new(1.0, colors.border))
			.corner_radius(7)
			.inner_margin(egui::Margin::symmetric(8, 5))
			.show(ui, |ui| {
				ui.horizontal(|ui| {
					icons::inline(ui, icons::Icon::Search, 14.0, colors.muted);
					let clear_pad = if self.ban_search.is_empty() {
						0.0
					} else {
						24.0
					};
					ui.add(
						egui::TextEdit::singleline(&mut self.ban_search)
							.align(egui::Align2::LEFT_CENTER)
							.frame(egui::Frame::NONE)
							.font(egui::FontId::proportional(13.0))
							.hint_text("Search banned users by username, ID, or reason...")
							.desired_width((search_width - clear_pad).max(100.0))
							.char_limit(100),
					);
					if !self.ban_search.is_empty()
						&& icons::button(
							ui,
							icons::Icon::Close,
							18.0,
							&crate::i18n::translate("friends-search-clear-search"),
						)
						.clicked()
					{
						self.ban_search.clear();
					}
				});
			});
		ui.add_space(10.0);
		let Some(bans) = state.server_admin.bans.as_ref() else {
			if state.server_admin.pending {
				ui.horizontal(|ui| {
					ui.spinner();
					ui.weak("Loading bans...");
				});
			}
			return;
		};
		let query = self.ban_search.trim().to_lowercase();
		let matched: Vec<_> = bans
			.items
			.iter()
			.filter(|entry| {
				query.is_empty()
					|| entry.user.name.to_lowercase().contains(&query)
					|| entry.user.id.to_string().contains(&query)
					|| entry
						.reason
						.as_deref()
						.is_some_and(|r| r.to_lowercase().contains(&query))
			})
			.collect();
		if matched.is_empty() {
			design::card(ui, |ui| {
				design::empty_state(
					ui,
					icons::Icon::ShieldWarning,
					if bans.items.is_empty() {
						"No banned users"
					} else {
						"No matching bans"
					},
					if bans.items.is_empty() {
						"Users banned from this server will appear here."
					} else {
						"Try clearing or broadening your search filter."
					},
				);
			});
			return;
		}
		design::card(ui, |ui| {
			for (index, entry) in matched.iter().enumerate() {
				if index > 0 {
					ui.separator();
				}
				ui.push_id(entry.user.id, |ui| {
					ui.horizontal(|ui| {
						let avatar = avatars.show(ui, &entry.user, 32.0, state.demo);
						profile.person_click(ui, &avatar, None, &entry.user);
						ui.vertical(|ui| {
							ui.spacing_mut().item_spacing.y = 2.0;
							ui.horizontal(|ui| {
								ui.label(
									design::medium(ui, &entry.user.name, 14.0)
										.color(colors.text_strong),
								);
								ui.label(
									RichText::new(format!("({})", entry.user.id))
										.size(11.0)
										.color(colors.muted),
								);
							});
							let reason_text =
								entry.reason.as_deref().unwrap_or("No reason provided");
							ui.add(
								egui::Label::new(RichText::new(reason_text).size(12.0).color(
									if entry.reason.is_some() {
										colors.text
									} else {
										colors.muted
									},
								))
								.wrap(),
							);
						});
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							if ui
								.add_enabled_ui(
									!state.server_admin.pending
										&& state.can_unban_guild_member(guild, entry.user.id),
									|ui| design::button(ui, "Unban", design::ButtonKind::Outline),
								)
								.inner
								.clicked()
							{
								self.dialog = Some(Dialog::Unban {
									user: entry.user.id,
									name: entry.user.name.clone(),
									reason: String::new(),
								});
							}
						});
					});
				});
			}
		});
	}
	fn emojis(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		guild: Id,
		avatars: &mut Avatars,
		profile: &mut crate::profiles::ProfileSession,
	) {
		let colors = design::palette(ui);
		if state.can_create_guild_emoji(guild) {
			design::hint(
				ui,
				"server-admin-emojis-drag-and-drop-up-to-10-images-onto-this-page",
			);
			ui.add_space(12.0);
		}
		if self.preparing {
			ui.weak(crate::i18n::translate(
				"server-admin-emojis-preparing-emoji-images",
			));
		}
		if !self.uploads.is_empty() {
			design::group(ui, "server-admin-emojis-review-uploads", |ui| {
				let mut remove = None;
				for (index, upload) in self.uploads.iter_mut().enumerate() {
					ui.push_id(index, |ui| {
						ui.horizontal(|ui| {
							ui.add(
								egui::Image::from_texture(&upload.texture)
									.fit_to_exact_size(egui::Vec2::splat(32.0)),
							);
							ui.add_enabled(
								!self.uploading,
								egui::TextEdit::singleline(&mut upload.name)
									.align(egui::Align2::LEFT_CENTER)
									.desired_width((ui.available_width() - 130.0).max(60.0))
									.char_limit(32),
							)
							.on_hover_text(crate::i18n::translate(
								"server-admin-emojis-emoji-name-232-letters-numbers-or-underscores",
							));
							ui.weak(crate::i18n::translate_if_key(if upload.animated {
								"server-admin-emojis-animated"
							} else {
								"server-admin-emojis-static"
							}));
							if ui
								.add_enabled(
									!self.uploading,
									egui::Button::new(crate::i18n::translate(
										"server-admin-emojis-remove",
									)),
								)
								.clicked()
							{
								remove = Some(index);
							}
						});
					});
				}
				if let Some(index) = remove {
					self.uploads.remove(index);
				}
				let valid = self
					.uploads
					.iter()
					.all(|upload| model::server_admin::valid_emoji_name(&upload.name));
				if !valid {
					design::notice(
						ui,
						design::Level::Error,
						&crate::i18n::translate(
							"server-admin-emojis-emoji-names-must-use-232-letters-numbers-or-underscores",
						),
					);
				}
				ui.horizontal(|ui| {
					if ui
						.add_enabled_ui(
							valid && !self.uploading && !state.server_admin.pending,
							|ui| {
								design::button(
									ui,
									"server-admin-emojis-upload",
									design::ButtonKind::Primary,
								)
							},
						)
						.inner
						.clicked()
					{
						self.uploading = true;
					}
					if ui
						.add_enabled_ui(!self.uploading, |ui| {
							design::button(
								ui,
								"server-admin-emojis-cancel",
								design::ButtonKind::Neutral,
							)
						})
						.inner
						.clicked()
					{
						self.uploads.clear();
					}
				});
			});
		}
		ui.add_space(24.0);
		let Some(catalog) = state.server_admin.emojis.as_ref() else {
			if first_load(state, state.server_admin.emojis.is_some()) {
				pending_emojis(ui);
			}
			return;
		};
		for animated in [false, true] {
			let count = catalog
				.items
				.iter()
				.filter(|row| row.emoji.animated == animated)
				.count();
			let limit = if animated {
				catalog.animated_limit
			} else {
				catalog.static_limit
			};
			let available = limit.map_or_else(
				|| {
					format!(
						"{count} {}",
						crate::i18n::translate("server-admin-emojis-emoji-2")
					)
				},
				|limit| {
					format!(
						"{} {}",
						limit.saturating_sub(count),
						crate::i18n::translate("server-admin-emojis-slots-available")
					)
				},
			);
			design::section(
				ui,
				if animated {
					"server-admin-emojis-animated-emoji"
				} else {
					"server-emoji-section-static"
				},
				Some(&available),
			);
			if count == 0 {
				design::card(ui, |ui| {
					design::empty_state(
						ui,
						icons::Icon::Smile,
						if animated {
							"server-emoji-empty-animated"
						} else {
							"server-emoji-empty-static"
						},
						if state.can_create_guild_emoji(guild) {
							"server-emoji-empty-detail"
						} else {
							""
						},
					);
				});
			} else {
				design::card(ui, |ui| {
					let (name_width, by_width) = emoji_table_header(ui);
					for row in catalog
						.items
						.iter()
						.filter(|row| row.emoji.animated == animated)
					{
						ui.push_id(row.emoji.id, |ui| {
							ui.horizontal(|ui| {
								ui.allocate_ui_with_layout(
									egui::vec2(IMAGE_COLUMN, ROW),
									egui::Layout::left_to_right(egui::Align::Center),
									|ui| {
										if let Some(image) = avatars.custom_image(
											ui.ctx(),
											row.emoji.id,
											36.0,
											state.demo,
										) {
											ui.add(image);
										}
									},
								);
								cell_text(ui, &format!(":{}:", row.emoji.name), name_width, false);
								ui.allocate_ui_with_layout(
									egui::vec2(by_width, ROW),
									egui::Layout::left_to_right(egui::Align::Center),
									|ui| {
										ui.set_max_width(by_width);
										if let Some(user) = &row.uploader {
											let avatar = avatars.show(ui, user, 24.0, state.demo);
											profile.person_click(ui, &avatar, None, user);
											ui.add(egui::Label::new(&user.name).truncate());
										} else {
											ui.weak(crate::i18n::translate(
												"server-admin-emojis-unknown",
											));
										}
									},
								);
								if state.can_edit_guild_emoji(guild, row.emoji.id) {
									let button = icons::button(
										ui,
										icons::Icon::More,
										24.0,
										&crate::i18n::translate(
											"server-admin-emojis-emoji-actions",
										),
									);
									egui::Popup::menu(&button).show(|ui| {
										if ui
											.button(crate::i18n::translate(
												"server-admin-emojis-rename",
											))
											.clicked()
										{
											self.dialog = Some(Dialog::Rename {
												id: row.emoji.id,
												name: row.emoji.name.clone(),
											});
											ui.close();
										}
										if ui
											.button(
												RichText::new(crate::i18n::translate(
													"server-admin-emojis-delete-emoji",
												))
												.color(colors.danger),
											)
											.clicked()
										{
											self.dialog = Some(Dialog::Delete {
												id: row.emoji.id,
												name: row.emoji.name.clone(),
											});
											ui.close();
										}
									});
								}
							});
						});
					}
				});
			}
			ui.add_space(24.0);
		}
	}
	fn members(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		guild: Id,
		avatars: &mut Avatars,
		profile: &mut crate::profiles::ProfileSession,
		commands: &mut Vec<Command>,
	) {
		let colors = design::palette(ui);
		let mut action = None;
		if let Some(mut enabled) = state
			.server_admin
			.members
			.as_ref()
			.and_then(|members| members.show_in_channel_list)
			&& state.can_show_members_in_channel_list(guild)
		{
			design::card(ui, |ui| {
				ui.add_enabled_ui(!state.server_admin.pending, |ui| {
					if design::switch(
						ui,
						"server-members-show-in-channel-list",
						Some(
							"server-admin-members-show-the-members-page-in-the-channel-list-to-quickly",
						),
						&mut enabled,
					)
					.changed()
					{
						action = Some(Action::ShowMembers { enabled });
					}
				});
			});
			ui.add_space(24.0);
		}
		design::section(ui, "server-admin-members-recent-members", None);
		let search_width = (ui.available_width() - 44.0).clamp(100.0, 260.0);
		ui.horizontal_wrapped(|ui| {
			ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
			egui::Frame::new()
				.stroke(egui::Stroke::new(1.0, colors.border))
				.corner_radius(7)
				.inner_margin(egui::Margin::symmetric(8, 5))
				.show(ui, |ui| {
					ui.horizontal(|ui| {
						icons::inline(ui, icons::Icon::Search, 14.0, colors.muted);
						let clear_pad = if self.query.search.is_empty() {
							0.0
						} else {
							24.0
						};
						if ui
							.add(
								egui::TextEdit::singleline(&mut self.query.search)
									.align(egui::Align2::LEFT_CENTER)
									.frame(egui::Frame::NONE)
									.font(egui::FontId::proportional(13.0))
									.hint_text(crate::i18n::translate(
										"server-admin-members-search-by-username-or-id",
									))
									.desired_width((search_width - clear_pad).max(80.0))
									.char_limit(100),
							)
							.changed()
						{
							self.query.after = None;
							self.query_changed = Some(ui.input(|input| input.time));
						}
						if !self.query.search.is_empty()
							&& icons::button(
								ui,
								icons::Icon::Close,
								18.0,
								&crate::i18n::translate("friends-search-clear-search"),
							)
							.clicked()
						{
							self.query.search.clear();
							self.query.after = None;
							self.query_changed = Some(0.0);
						}
					});
				});
			let before = self.query.sort;
			let sorts = [
				crate::i18n::translate("server-admin-members-newest-members"),
				crate::i18n::translate("server-admin-members-oldest-members"),
				crate::i18n::translate("server-admin-members-newest-discord-accounts"),
				crate::i18n::translate("server-admin-members-oldest-discord-accounts"),
			];
			crate::design::Select::from_id_salt("member-sort")
				.selected_text(&sorts[usize::from(self.query.sort.saturating_sub(1)).min(3)])
				.width(200.0)
				.show_ui(ui, |ui| {
					for (index, name) in sorts.iter().enumerate() {
						ui.selectable_value(&mut self.query.sort, index as u8 + 1, name);
					}
				});
			if before != self.query.sort {
				self.query.after = None;
				self.query_changed = Some(0.0);
			}
			if ui
				.checkbox(
					&mut self.query.recent,
					crate::i18n::translate("server-admin-members-joined-in-the-last-7-days"),
				)
				.changed()
			{
				self.query.after = None;
				self.query_changed = Some(0.0);
			}
		});
		if self
			.query_changed
			.is_some_and(|at| ui.input(|input| input.time) - at >= 0.3)
			&& !state.server_admin.pending
		{
			action = Some(Action::LoadMembers(self.query.clone()));
			self.query_changed = None;
		}
		if self.query_changed.is_some() {
			ui.ctx()
				.request_repaint_after(std::time::Duration::from_millis(300));
		}
		ui.add_space(10.0);
		ui.separator();
		if let Some(members) = &state.server_admin.members {
			if ui.available_width() < WIDE_MEMBERS {
				for member in &members.items {
					ui.push_id(member.user.id, |ui| {
						self.member_card(
							ui,
							state,
							guild,
							member,
							&members.roles,
							avatars,
							profile,
							&mut action,
						);
					});
				}
			} else {
				ui.scope(|ui| {
					let MemberColumns {
						names,
						dates,
						method,
						roles,
					} = member_table_header(ui);
					for member in &members.items {
						ui.push_id(member.user.id, |ui| {
							ui.horizontal(|ui| {
								let user_row = ui
									.allocate_ui_with_layout(
										egui::vec2(names, ROW),
										egui::Layout::left_to_right(egui::Align::Center),
										|ui| {
											ui.set_width(names);
											ui.set_min_height(ROW);
											let avatar =
												avatars.show(ui, &member.user, 30.0, state.demo);
											profile.person_click(ui, &avatar, None, &member.user);
											ui.vertical(|ui| {
												ui.set_width((names - 40.0).max(40.0));
												ui.add(
													egui::Label::new(design::medium(
														ui,
														member
															.nick
															.as_deref()
															.unwrap_or(&member.user.name),
														13.0,
													))
													.truncate(),
												);
												ui.add(
													egui::Label::new(
														RichText::new(&member.user.name)
															.size(11.0)
															.color(colors.muted),
													)
													.truncate(),
												);
											});
										},
									)
									.response;
								user_menu::popup(&user_row, user_row.id.with("member-menu")).show(
									|ui| {
										self.member_menu(
											ui,
											state,
											guild,
											member,
											&members.roles,
											profile,
											&mut action,
										)
									},
								);
								cell_text(ui, &date(member.joined_at), dates, false);
								cell_text(
									ui,
									&date(Some(i128::from(
										(member.user.id.0 >> 22) + 1_420_070_400_000,
									))),
									dates,
									false,
								);
								if let Some(code) = &member.invite_code {
									ui.allocate_ui_with_layout(
										egui::vec2(method, ROW),
										egui::Layout::left_to_right(egui::Align::Center),
										|ui| {
											ui.set_width(method);
											ui.set_min_height(ROW);
											egui::Frame::new()
												.fill(colors.raised)
												.corner_radius(3)
												.inner_margin(3)
												.show(ui, |ui| {
													ui.set_max_width(method - 6.0);
													ui.spacing_mut().item_spacing.x = 4.0;
													icons::inline(
														ui,
														icons::Icon::Link,
														12.0,
														colors.muted,
													);
													ui.add(
														egui::Label::new(
															RichText::new(code).size(12.0),
														)
														.truncate(),
													)
													.on_hover_text(code);
												});
										},
									);
								} else {
									cell_text(ui, &join_method(member), method, false);
								}
								ui.allocate_ui_with_layout(
									egui::vec2(roles, ROW),
									egui::Layout::left_to_right(egui::Align::Center),
									|ui| {
										ui.set_width(roles);
										ui.set_min_height(ROW);
										let mut known = members
											.roles
											.iter()
											.filter(|role| member.roles.contains(&role.role.id));
										if let Some(role) = known.next() {
											egui::Frame::new()
												.fill(colors.raised)
												.corner_radius(4)
												.inner_margin(4)
												.show(ui, |ui| {
													ui.set_max_width((roles - 30.0).max(30.0));
													ui.add(
														egui::Label::new(
															RichText::new(&role.role.name)
																.size(12.0)
																.color(colors.text),
														)
														.truncate(),
													)
													.on_hover_text(&role.role.name);
												});
											let extra = known.count();
											if extra > 0 {
												ui.small(format!("+{extra}"));
											}
										}
									},
								);
								cell_text(ui, &signals(member), 64.0, false);
								let button = icons::button(
									ui,
									icons::Icon::More,
									24.0,
									&crate::i18n::translate("server-admin-members-member-actions"),
								);
								egui::Popup::menu(&button).show(|ui| {
									self.member_menu(
										ui,
										state,
										guild,
										member,
										&members.roles,
										profile,
										&mut action,
									)
								});
							});
							ui.separator();
						});
					}
				});
			}
			if members.items.is_empty() {
				design::empty_state(
					ui,
					icons::Icon::Search,
					"server-admin-members-no-members-match-this-search",
					"",
				);
			}
			ui.horizontal_wrapped(|ui| {
				ui.weak(format!(
					"{} {} {} {}",
					crate::i18n::translate("server-admin-members-showing"),
					members.items.len(),
					crate::i18n::translate("server-admin-members-of"),
					members.total
				));
				if self.query.after.is_some()
					&& ui
						.add_enabled(
							!state.server_admin.pending,
							egui::Button::new(crate::i18n::translate(
								"server-admin-members-first-page",
							)),
						)
						.clicked()
				{
					self.query.after = None;
					action = Some(Action::LoadMembers(self.query.clone()));
				}
				if let Some(cursor) = members.next
					&& ui
						.add_enabled(
							!state.server_admin.pending,
							egui::Button::new(crate::i18n::translate(
								"server-admin-members-next-page",
							)),
						)
						.clicked()
				{
					self.query.after = Some(cursor);
					action = Some(Action::LoadMembers(self.query.clone()));
				}
			});
		} else if first_load(state, state.server_admin.members.is_some()) {
			pending_members(ui);
		}
		if let Some(action) = action
			&& let Some(command) = state.request_server_admin(guild, action)
		{
			commands.push(command);
		}
	}
	#[allow(clippy::too_many_arguments)]
	fn member_card(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		guild: Id,
		member: &Member,
		roles: &[model::server_admin::Role],
		avatars: &mut Avatars,
		profile: &mut crate::profiles::ProfileSession,
		action: &mut Option<Action>,
	) {
		let colors = design::palette(ui);
		design::card(ui, |ui| {
			let row = ui
				.horizontal(|ui| {
					let avatar = avatars.show(ui, &member.user, 32.0, state.demo);
					profile.person_click(ui, &avatar, None, &member.user);
					ui.vertical(|ui| {
						ui.set_width((ui.available_width() - 40.0).max(40.0));
						let name = member.nick.as_deref().unwrap_or(&member.user.name);
						let name_response = ui
							.add(
								egui::Label::new(design::medium(ui, name, 14.0))
									.truncate()
									.sense(egui::Sense::click()),
							)
							.on_hover_text(name);
						profile.person_click(ui, &name_response, None, &member.user);
						if member
							.nick
							.as_ref()
							.is_some_and(|nick| nick != &member.user.name)
						{
							ui.add(
								egui::Label::new(
									RichText::new(&member.user.name).color(colors.muted),
								)
								.truncate(),
							)
							.on_hover_text(&member.user.name);
						}
					});
					let button = icons::button(
						ui,
						icons::Icon::More,
						28.0,
						&crate::i18n::translate("server-admin-member-card-member-actions"),
					);
					egui::Popup::menu(&button).show(|ui| {
						self.member_menu(ui, state, guild, member, roles, profile, action)
					});
				})
				.response;
			user_menu::popup(&row, row.id.with("member-menu"))
				.show(|ui| self.member_menu(ui, state, guild, member, roles, profile, action));
			ui.label(
				RichText::new(format!(
					"{} {}",
					crate::i18n::translate("server-admin-member-card-member-since"),
					date(member.joined_at).replace('\n', " · ")
				))
				.color(colors.muted),
			);
			let signals = signals(member);
			if !signals.is_empty() {
				ui.label(signals);
			}
			egui::CollapsingHeader::new(crate::i18n::translate(
				"server-admin-member-card-member-details",
			))
			.show(ui, |ui| {
				ui.label(format!(
					"{}: {}",
					crate::i18n::translate("server-admin-member-card-joined-discord"),
					date(Some(i128::from(
						(member.user.id.0 >> 22) + 1_420_070_400_000
					)))
					.replace('\n', " · ")
				));
				ui.label(format!(
					"{}: {}",
					crate::i18n::translate("server-admin-member-card-join-method"),
					join_method(member)
				));
				if let Some(code) = &member.invite_code {
					ui.label(format!(
						"{}: {code}",
						crate::i18n::translate("server-admin-member-card-invite")
					));
				}
				ui.horizontal_wrapped(|ui| {
					for role in roles
						.iter()
						.filter(|role| member.roles.contains(&role.role.id))
					{
						ui.label(&role.role.name);
					}
				});
			});
		});
	}
	#[allow(clippy::too_many_arguments)]
	fn member_menu(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		guild: Id,
		member: &Member,
		roles: &[model::server_admin::Role],
		profile: &mut crate::profiles::ProfileSession,
		action: &mut Option<Action>,
	) {
		ui.set_width(190.0);
		let colors = design::palette(ui);
		if ui
			.button(crate::i18n::translate("server-admin-member-menu-profile"))
			.clicked()
		{
			if !member.user.webhook
				&& crate::power_modules::enabled(
					ui.ctx(),
					model::PowerModuleId::AlwaysExpandProfiles,
				) {
				profile.open_full(member.user.clone());
			} else {
				profile.command_open(member.user.clone());
			}
			ui.close();
		}
		if let Some(dm) = state.channels.iter().find(|channel| {
			channel.kind == 1
				&& channel
					.recipients
					.iter()
					.any(|user| user.id == member.user.id)
		}) && ui
			.button(crate::i18n::translate("server-admin-member-menu-message"))
			.clicked()
		{
			self.message = Some(dm.id);
			ui.close();
		}
		ui.separator();
		if state.can_edit_guild_nickname(guild, member.user.id)
			&& ui
				.button(crate::i18n::translate(
					"server-admin-member-menu-change-nickname",
				))
				.clicked()
		{
			self.dialog = Some(Dialog::Nickname {
				user: member.user.id,
				name: member.nick.clone().unwrap_or_default(),
			});
			ui.close();
		}
		if state
			.user
			.as_ref()
			.is_none_or(|user| user.id != member.user.id)
		{
			let blocked = state.user_blocked(member.user.id) == Some(true);
			if ui
				.add_enabled(
					!state.user_action_pending(),
					egui::Button::new(
						RichText::new(crate::i18n::translate_if_key(if blocked {
							"server-admin-member-menu-unblock"
						} else {
							"server-admin-member-menu-block"
						}))
						.color(colors.danger),
					),
				)
				.clicked()
			{
				self.user_action = Some(user_menu::Action::Block {
					user: member.user.id,
					blocked: !blocked,
				});
				ui.close();
			}
		}
		if roles
			.iter()
			.any(|role| state.can_edit_member_role(guild, member.user.id, role.role.id))
		{
			ui.separator();
			ui.menu_button(
				crate::i18n::translate("server-admin-member-menu-roles"),
				|ui| {
					for role in roles.iter().filter(|role| {
						state.can_edit_member_role(guild, member.user.id, role.role.id)
					}) {
						let mut assigned = member.roles.contains(&role.role.id);
						if ui
							.add_enabled(
								!state.server_admin.pending,
								egui::Checkbox::new(&mut assigned, &role.role.name),
							)
							.changed()
						{
							*action = Some(Action::SetRole {
								user: member.user.id,
								role: role.role.id,
								assigned,
							});
							ui.close();
						}
					}
				},
			);
		}
		if state.can_kick_guild_member(guild, member.user.id)
			&& ui
				.button(
					RichText::new(format!(
						"{} {}",
						crate::i18n::translate("server-admin-member-menu-kick"),
						member.user.name
					))
					.color(colors.danger),
				)
				.clicked()
		{
			self.dialog = Some(Dialog::Kick {
				user: member.user.id,
				name: member.user.name.clone(),
			});
			ui.close();
		}
		if crate::power_modules::developer_mode(ui.ctx()) {
			ui.separator();
			if ui
				.button(crate::i18n::translate(
					"server-admin-member-menu-copy-user-id",
				))
				.clicked()
			{
				ui.ctx().copy_text(member.user.id.to_string());
				ui.close();
			}
		}
	}
	pub fn overlays(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		guild: Id,
		commands: &mut Vec<Command>,
	) {
		let Some(dialog) = &mut self.dialog else {
			return;
		};
		let mut close = false;
		let mut action = None;
		let mut submit_enter = false;
		let ready = !state.server_admin.pending && !state.server_admin.needs_refresh;
		let (title, subtitle) = match &*dialog {
			Dialog::Rename { .. } => (
				"Rename emoji".to_owned(),
				"Names use letters, numbers and underscores.".to_owned(),
			),
			Dialog::Delete { name, .. } => (
				"Delete emoji?".to_owned(),
				format!("Removing :{name}: cannot be undone."),
			),
			Dialog::Nickname { .. } => (
				"Change nickname".to_owned(),
				"Only affects how this member appears in this server.".to_owned(),
			),
			Dialog::Kick { name, .. } => (
				format!("Kick {name}?"),
				"They can rejoin using a new invite.".to_owned(),
			),
			Dialog::Unban { name, .. } => (
				format!("Unban {name}?"),
				"This user will be able to rejoin the server with a new invite.".to_owned(),
			),
			Dialog::BanById { user, .. } => (
				format!("Ban user {user}?"),
				"This user will be banned from this server and unable to rejoin until unbanned."
					.to_owned(),
			),
			Dialog::Prune { .. } => (
				"Prune members".to_owned(),
				"Removes inactive members who hold no additional roles.".to_owned(),
			),
		};
		let destructive = matches!(
			&*dialog,
			Dialog::Delete { .. }
				| Dialog::Kick { .. }
				| Dialog::BanById { .. }
				| Dialog::Prune { .. }
		);
		let mut builder = crate::dialog::Dialog::new("server-admin-confirmation", title)
			.subtitle(subtitle)
			.width(440.0);
		if destructive {
			builder = builder.danger();
		}
		let response = builder.show(ctx, |d| {
			d.content(|ui| {
				ui.spacing_mut().item_spacing.y = 10.0;
				match dialog {
					Dialog::Rename { name, .. } => {
						let label = crate::dialog::label(ui, "server-admin-dialog-emoji-name");
						let input = crate::dialog::input(
							ui,
							egui::TextEdit::singleline(name)
								.align(egui::Align2::LEFT_CENTER)
								.char_limit(32),
						)
						.labelled_by(label.id);
						if input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
							submit_enter = true;
						}
						if !model::server_admin::valid_emoji_name(name) {
							crate::dialog::notice(
								ui,
								crate::dialog::Level::Error,
								"server-admin-emojis-emoji-names-must-use-232-letters-numbers-or-underscores",
							);
						}
					}
					Dialog::Delete { .. } | Dialog::Kick { .. } => {}
					Dialog::BanById {
						delete_label_key,
						reason,
						..
					} => {
						let colors = design::palette(ui);
						ui.label(
							RichText::new(format!(
								"{}: {}",
								crate::i18n::translate("moderation-delete-history"),
								crate::i18n::translate(delete_label_key)
							))
							.size(13.0)
							.color(colors.text),
						);
						if !reason.is_empty() {
							ui.label(
								RichText::new(format!("Reason: {reason}"))
									.size(13.0)
									.color(colors.muted),
							);
						}
					}
					Dialog::Unban { reason, .. } => {
						let label = crate::dialog::label(ui, "Audit log reason (optional)");
						let input = crate::dialog::input(
							ui,
							egui::TextEdit::singleline(reason)
								.align(egui::Align2::LEFT_CENTER)
								.hint_text("Optional reason for unbanning...")
								.char_limit(model::server_admin::MAX_AUDIT_LOG_REASON_CHARS),
						)
						.labelled_by(label.id);
						crate::moderation::sanitize_ban_reason(reason);
						if input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
							submit_enter = true;
						}
					}
					Dialog::Nickname { name, .. } => {
						let label = crate::dialog::label(ui, "server-admin-dialog-nickname");
						let input = crate::dialog::input(
							ui,
							egui::TextEdit::singleline(name)
								.align(egui::Align2::LEFT_CENTER)
								.hint_text(crate::i18n::translate(
									"server-admin-dialog-use-their-username",
								))
								.char_limit(32),
						)
						.labelled_by(label.id);
						if input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
							submit_enter = true;
						}
						crate::dialog::hint(
							ui,
							"server-admin-dialog-leave-blank-to-use-their-username",
						);
					}
					Dialog::Prune { days, counted } => {
						crate::dialog::label(ui, "server-admin-dialog-inactive-for");
						let before = *days;
						let label = |value| match value {
							7 => crate::i18n::translate("server-admin-dialog-7-days"),
							30 => crate::i18n::translate("server-admin-dialog-30-days"),
							_ => value.to_string(),
						};
						crate::design::Select::from_id_salt("prune-days")
							.selected_text(label(*days))
							.width(ui.available_width())
							.show_ui(ui, |ui| {
								for value in [7, 30] {
									ui.selectable_value(days, value, label(value));
								}
							});
						if before != *days {
							*counted = None;
						}
						if *counted == Some(*days)
							&& !state.server_admin.pending
							&& state.server_admin.error.is_none()
							&& let Some(count) = state.server_admin.pruned
						{
							crate::dialog::notice(
								ui,
								crate::dialog::Level::Warning,
								&format!("{count} members would be removed."),
							);
						}
					}
				}
				if let Some(error) = state.server_admin.error {
					crate::dialog::notice(ui, crate::dialog::Level::Error, error);
				}
			});
			d.footer(|ui| {
				let kind = if destructive {
					crate::dialog::Action::Danger
				} else {
					crate::dialog::Action::Primary
				};
				match dialog {
					Dialog::Rename { id, name } => {
						let can_save = ready
							&& state.can_edit_guild_emoji(guild, *id)
							&& model::server_admin::valid_emoji_name(name);
						ui.add_enabled_ui(can_save, |ui| {
							if crate::dialog::action(ui, "server-admin-dialog-save", kind).clicked()
								|| (can_save && submit_enter)
							{
								action = Some(Action::RenameEmoji {
									id: *id,
									name: name.clone(),
								});
							}
						});
					}
					Dialog::Delete { id, .. } => {
						ui.add_enabled_ui(ready && state.can_edit_guild_emoji(guild, *id), |ui| {
							if crate::dialog::action(ui, "server-admin-dialog-delete-emoji", kind)
								.clicked()
							{
								action = Some(Action::DeleteEmoji { id: *id });
							}
						});
					}
					Dialog::Nickname { user, name } => {
						let can_save = ready
							&& state.can_edit_guild_nickname(guild, *user)
							&& !name.chars().any(char::is_control);
						ui.add_enabled_ui(can_save, |ui| {
							if crate::dialog::action(ui, "server-admin-dialog-save", kind).clicked()
								|| (can_save && submit_enter)
							{
								action = Some(Action::SetNickname {
									user: *user,
									nick: name.clone(),
								});
							}
						});
					}
					Dialog::Kick { user, .. } => {
						ui.add_enabled_ui(
							ready && state.can_kick_guild_member(guild, *user),
							|ui| {
								if crate::dialog::action(
									ui,
									"server-admin-dialog-kick-member",
									kind,
								)
								.clicked()
								{
									action = Some(Action::Kick { user: *user });
								}
							},
						);
					}
					Dialog::Unban { user, reason, .. } => {
						let can_unban = ready && state.can_unban_guild_member(guild, *user);
						ui.add_enabled_ui(can_unban, |ui| {
							if crate::dialog::action(ui, "Unban", kind).clicked()
								|| (can_unban && submit_enter)
							{
								action = Some(Action::Unban {
									user: *user,
									reason: (!reason.trim().is_empty())
										.then(|| reason.trim().to_owned()),
								});
							}
						});
					}
					Dialog::BanById {
						user,
						delete_seconds,
						reason,
						..
					} => {
						let can_ban = ready && state.can_ban_by_id(guild, *user);
						ui.add_enabled_ui(can_ban, |ui| {
							if crate::dialog::action(ui, "Ban User", kind).clicked() {
								action = Some(Action::BanById {
									user: *user,
									delete_seconds: *delete_seconds,
									reason: (!reason.is_empty()).then(|| reason.clone()),
								});
							}
						});
					}
					Dialog::Prune { days, counted } => {
						let previewed = *counted == Some(*days)
							&& !state.server_admin.pending
							&& state.server_admin.error.is_none();
						let count = state.server_admin.pruned.unwrap_or(0);
						ui.add_enabled_ui(
							previewed && count > 0 && state.can_prune_guild(guild),
							|ui| {
								if crate::dialog::action(
									ui,
									"server-admin-dialog-prune-members",
									kind,
								)
								.clicked()
								{
									action = Some(Action::Prune {
										days: *days,
										execute: true,
									});
									*counted = None;
								}
							},
						);
						ui.add_enabled_ui(ready && state.can_prune_guild(guild), |ui| {
							if crate::dialog::action(
								ui,
								"server-admin-dialog-preview",
								crate::dialog::Action::Outline,
							)
							.clicked()
							{
								*counted = Some(*days);
								action = Some(Action::Prune {
									days: *days,
									execute: false,
								});
							}
						});
					}
				}
				ui.add_enabled_ui(!state.server_admin.saving, |ui| {
					close |= crate::dialog::action(
						ui,
						"server-admin-dialog-cancel",
						crate::dialog::Action::Neutral,
					)
					.clicked();
				});
			});
		});
		if let Some(action) = action
			&& let Some(command) = state.request_server_admin(guild, action)
		{
			if matches!(self.dialog, Some(Dialog::BanById { .. })) {
				self.ban_submitted = true;
			}
			commands.push(command);
			self.dialog_submitted = true;
		}
		if close || (response.close && !state.server_admin.saving) {
			self.dialog = None;
		}
	}
}
/// Height of a member or emoji table row, and of the tables' heading rows.
const ROW: f32 = 44.0;
const HEADING_ROW: f32 = 32.0;
/// Width of the emoji table's image column.
const IMAGE_COLUMN: f32 = 44.0;
/// Pages at least this wide list members in a table instead of cards.
const WIDE_MEMBERS: f32 = 820.0;

/// Widths of the wide member table's columns.
struct MemberColumns {
	names: f32,
	dates: f32,
	method: f32,
	roles: f32,
}

/// The wide member table's headings and separator; returns the column widths under them.
fn member_table_header(ui: &mut egui::Ui) -> MemberColumns {
	ui.spacing_mut().item_spacing = egui::vec2(8.0, 0.0);
	let width = ui.available_width();
	ui.set_width(width);
	let names = (width * 0.24).clamp(190.0, 310.0);
	let dates = 112.0;
	let method = 108.0;
	let roles = width - names - dates * 2.0 - method - 136.0;
	ui.horizontal(|ui| {
		for (text, width) in [
			("server-stickers-show-name", names),
			("server-admin-member-card-member-since", dates),
			("server-admin-member-card-joined-discord", dates),
			("server-admin-member-card-join-method", method),
			("server-settings-page-roles", roles),
			("server-admin-members-signals", 64.0),
		] {
			cell_text(ui, &crate::i18n::translate(text), width, true);
		}
	});
	ui.separator();
	MemberColumns {
		names,
		dates,
		method,
		roles,
	}
}

/// An emoji section's table headings and separator; returns the name and uploader widths.
fn emoji_table_header(ui: &mut egui::Ui) -> (f32, f32) {
	let width = ui.available_width();
	let name_width = ((width - 116.0) * 0.47).max(60.0);
	let by_width = (width - name_width - 116.0).max(40.0);
	ui.horizontal(|ui| {
		cell_text(ui, "server-admin-emojis-image", IMAGE_COLUMN, true);
		cell_text(ui, "server-admin-emojis-name", name_width, true);
		cell_text(ui, "server-admin-emojis-uploaded-by", by_width, true);
	});
	ui.separator();
	(name_width, by_width)
}

/// Whether a server settings page waits on its first data, not yet `loaded`, rather than on a
/// save or a reload. A first load is sketched in place; saves and reloads keep their spinner line.
pub(crate) fn first_load(state: &State, loaded: bool) -> bool {
	state.server_admin.pending && !state.server_admin.saving && !loaded
}

/// Height of the 12px cell text, which sits at the top of its cell.
fn cell_line(ui: &egui::Ui) -> f32 {
	ui.fonts_mut(|fonts| fonts.row_height(&egui::FontId::proportional(12.0)))
}

/// The first page of members while it loads: member cards on narrow pages, rows under the
/// real table headings on wide ones. Roles and signals are optional, so names and dates show.
fn pending_members(ui: &mut egui::Ui) {
	use crate::skeleton::{bar, circle, custom, visible_count, width_factor};
	use egui::vec2;
	let label = crate::i18n::translate("server-admin-show-loading");
	let label = |index: usize| if index == 0 { label.as_str() } else { "" };
	let spacing = ui.spacing().item_spacing;
	if ui.available_width() < WIDE_MEMBERS {
		// A card's avatar row and Member Details toggle are one control tall each, around
		// the Member Since line; the card pads them by 12px inside a 1px border.
		let control = ui.spacing().interact_size.y;
		let body = ui.text_style_height(&egui::TextStyle::Body);
		// The name sits at the top of its column.
		let name = ui.fonts_mut(|fonts| {
			fonts.row_height(&egui::FontId::new(14.0, design::medium_family(ui.ctx())))
		});
		let since = control + spacing.y;
		let details = since + body + spacing.y;
		let content = details + control;
		for index in 0..visible_count(ui, content + 26.0 + spacing.y, 8) {
			design::card(ui, |ui| {
				custom(
					ui,
					label(index),
					vec2(ui.available_width(), content),
					|painter, rect, fill| {
						let factor = width_factor(index);
						circle(painter, fill, rect.min + vec2(16.0, control * 0.5), 16.0);
						bar(
							painter,
							fill,
							rect.min + vec2(32.0 + spacing.x, (name - 12.0) * 0.5),
							vec2(72.0 + 48.0 * factor, 12.0),
						);
						bar(
							painter,
							fill,
							rect.min + vec2(0.0, since + (body - 10.0) * 0.5),
							vec2(160.0 + 80.0 * factor, 10.0),
						);
						bar(
							painter,
							fill,
							rect.min + vec2(0.0, details + (control - 10.0) * 0.5),
							vec2(112.0, 10.0),
						);
					},
				);
			});
		}
	} else {
		ui.scope(|ui| {
			let MemberColumns {
				names,
				dates,
				method,
				..
			} = member_table_header(ui);
			let row = crate::skeleton::Row {
				height: ROW,
				avatar: 30.0,
				square: false,
				lines: 2,
				inset: 0.0,
			};
			let line = cell_line(ui);
			// Every row sits over a 6px separator.
			for index in 0..visible_count(ui, ROW + 6.0, 12) {
				custom(
					ui,
					label(index),
					vec2(ui.available_width(), ROW),
					|painter, rect, fill| {
						let name = egui::Rect::from_min_size(rect.min, vec2(names, ROW));
						crate::skeleton::paint_row(painter, fill, name, row, index);
						let mut left = names + spacing.x;
						for width in [dates, dates, method] {
							bar(
								painter,
								fill,
								rect.min + vec2(left, (line - 10.0) * 0.5),
								vec2(width * 0.6 * width_factor(index).max(0.7), 10.0),
							);
							left += width + spacing.x;
						}
					},
				);
				ui.separator();
			}
		});
	}
}

/// Both emoji sections while the catalog loads: each real title over its slot count and a
/// card with the real table headings and two rows of image, name and uploader.
fn pending_emojis(ui: &mut egui::Ui) {
	use crate::skeleton::{bar, block, custom, width_factor};
	use egui::vec2;
	const ROWS: usize = 2;
	let colors = design::palette(ui);
	let mut label = crate::i18n::translate("server-admin-show-loading");
	let help = ui.fonts_mut(|fonts| fonts.row_height(&egui::FontId::proportional(13.0)));
	let line = cell_line(ui);
	let gap = ui.spacing().item_spacing.x;
	for (section, title) in [
		"server-emoji-section-static",
		"server-admin-emojis-animated-emoji",
	]
	.into_iter()
	.enumerate()
	{
		// The section heading, with its slot count as a placeholder line.
		ui.label(design::medium(ui, crate::i18n::translate(title), 16.0).color(colors.text_strong));
		custom(
			ui,
			&std::mem::take(&mut label),
			vec2(ui.available_width(), help),
			|painter, rect, fill| {
				bar(
					painter,
					fill,
					rect.min + vec2(0.0, (help - 10.0) * 0.5),
					vec2(104.0, 10.0),
				);
			},
		);
		ui.add_space(6.0);
		design::card(ui, |ui| {
			let (name_width, _) = emoji_table_header(ui);
			for row in 0..ROWS {
				custom(
					ui,
					"",
					vec2(ui.available_width(), ROW),
					|painter, rect, fill| {
						let factor = width_factor(section * ROWS + row);
						block(
							painter,
							fill,
							egui::Rect::from_min_size(
								rect.min + vec2(0.0, (ROW - 36.0) * 0.5),
								vec2(36.0, 36.0),
							),
							8.0,
						);
						let name = IMAGE_COLUMN + gap;
						bar(
							painter,
							fill,
							rect.min + vec2(name, (line - 10.0) * 0.5),
							vec2((name_width * 0.4 * factor).max(40.0), 10.0),
						);
						bar(
							painter,
							fill,
							rect.min + vec2(name + name_width + gap, ROW * 0.5 - 6.0),
							vec2(80.0 + 40.0 * factor, 12.0),
						);
					},
				);
			}
		});
		ui.add_space(24.0);
	}
}

fn cell_text(ui: &mut egui::Ui, text: &str, width: f32, heading: bool) {
	let translated = heading.then(|| crate::i18n::translate_if_key(text));
	let text = translated.as_deref().unwrap_or(text);
	ui.allocate_ui_with_layout(
		egui::vec2(width, if heading { HEADING_ROW } else { ROW }),
		egui::Layout::left_to_right(egui::Align::Center),
		|ui| {
			ui.set_width(width);
			ui.set_min_height(if heading { HEADING_ROW } else { ROW });
			ui.vertical(|ui| {
				ui.set_width(width);
				ui.spacing_mut().item_spacing.y = 0.0;
				for line in text.lines().take(2) {
					ui.add(
						egui::Label::new(if heading {
							design::semibold(ui, line, 11.0)
						} else {
							RichText::new(line).size(12.0)
						})
						.truncate(),
					)
					.on_hover_text(text);
				}
			});
		},
	);
}
fn join_method(member: &Member) -> String {
	if member.invite_code.is_some() {
		return crate::i18n::translate("server-admin-join-method-invite");
	}
	crate::i18n::translate_if_key(match member.join_source {
		Some(1) => "server-admin-join-method-bot",
		Some(2) => "server-admin-join-method-integration",
		Some(3) => "server-admin-join-method-discovery",
		Some(4) => "server-admin-join-method-student-hub",
		Some(5) => "server-admin-join-method-invite",
		Some(6) => "server-admin-join-method-vanity-url",
		Some(7) => "server-admin-join-method-application",
		Some(8) => "server-admin-join-method-linked-lobby",
		_ => "server-admin-join-method-unknown",
	})
}
fn date(millis: Option<i128>) -> String {
	millis
		.and_then(|millis| millis.checked_mul(1_000_000))
		.and_then(|nanos| time::OffsetDateTime::from_unix_timestamp_nanos(nanos).ok())
		.map_or_else(
			|| crate::i18n::translate("server-admin-date-unknown"),
			|date| {
				let date = crate::local_time::local(date);
				format!(
					"{} {}, {}\n{}:{:02} {}",
					&date.month().to_string()[..3],
					date.day(),
					date.year(),
					match date.hour() % 12 {
						0 => 12,
						hour => hour,
					},
					date.minute(),
					if date.hour() < 12 { "AM" } else { "PM" }
				)
			},
		)
}
fn signals(member: &Member) -> String {
	let now = time::OffsetDateTime::now_utc().unix_timestamp_nanos() / 1_000_000;
	let mut signals = Vec::new();
	if member.timeout_until.is_some_and(|until| until > now) {
		signals.push(crate::i18n::translate("server-admin-signals-timed-out"));
	}
	if member.unusual_dm_until.is_some_and(|until| until > now) {
		signals.push(crate::i18n::translate(
			"server-admin-signals-unusual-dm-activity",
		));
	}
	if let Some(flags) = member.flags {
		if flags & (1 << 7) != 0 {
			signals.push(crate::i18n::translate(
				"server-admin-signals-username-flagged",
			));
		}
		if flags & (1 << 10) != 0 {
			signals.push(crate::i18n::translate(
				"server-admin-signals-server-tag-flagged",
			));
		}
		if flags & 1 != 0 {
			signals.push(crate::i18n::translate("server-admin-signals-rejoined"));
		}
	}
	signals.join(", ")
}
