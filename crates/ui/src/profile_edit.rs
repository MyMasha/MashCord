//! Bounded, session-only drafts for the account's global and per-server profiles,
//! including banner uploads, two-tone profile theme colors, and Server Tag (Clan) selection.
use crate::{avatars::Avatars, design, i18n::translate as tr, icons};
use client_core::{Command, State};
use model::{GuildMemberProfileEdit, Id, ProfileEdit, UserProfile, user_settings::ClanEdit};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ProfileTab {
	#[default]
	Global,
	PerServer,
}

#[derive(Clone, PartialEq, Eq)]
struct Draft {
	name: String,
	bio: String,
	pronouns: String,
	color: Option<u32>,
	/// `Some(Some(uri))` uploads a new picture, `Some(None)` removes the current one.
	avatar: Option<Option<String>>,
	/// `Some(Some(uri))` uploads a new banner, `Some(None)` removes the current one.
	banner: Option<Option<String>>,
	/// Two-tone profile theme colors `[primary, accent]`.
	theme_colors: Option<[u32; 2]>,
}
impl Draft {
	fn from_profile(profile: &UserProfile) -> Self {
		Self {
			name: profile.global_name.clone().unwrap_or_default(),
			bio: profile.bio.clone(),
			pronouns: profile.pronouns.clone(),
			color: profile.accent_color,
			avatar: None,
			banner: None,
			theme_colors: profile.theme_colors,
		}
	}
	fn changes(&self, profile: &UserProfile) -> ProfileEdit {
		let name = (!self.name.is_empty()).then(|| self.name.clone());
		ProfileEdit {
			global_name: (name != profile.global_name).then_some(name),
			bio: (self.bio != profile.bio).then(|| self.bio.clone()),
			pronouns: (self.pronouns != profile.pronouns).then(|| self.pronouns.clone()),
			accent_color: (self.color != profile.accent_color).then_some(self.color),
			avatar: match &self.avatar {
				// Removing a picture the account does not have is not a change.
				Some(None) if profile.user.avatar.is_none() => None,
				other => other.clone(),
			},
			banner: match &self.banner {
				Some(None) if profile.banner.is_none() => None,
				other => other.clone(),
			},
			theme_colors: (self.theme_colors != profile.theme_colors).then_some(self.theme_colors),
		}
	}
	fn rebase(&mut self, before: &Self, fresh: &Self) {
		if self.name == before.name {
			self.name = fresh.name.clone();
		}
		if self.bio == before.bio {
			self.bio = fresh.bio.clone();
		}
		if self.pronouns == before.pronouns {
			self.pronouns = fresh.pronouns.clone();
		}
		if self.color == before.color {
			self.color = fresh.color;
		}
		if self.theme_colors == before.theme_colors {
			self.theme_colors = fresh.theme_colors;
		}
	}
}

#[derive(Clone, PartialEq, Eq)]
struct GuildDraft {
	nick: String,
	bio: String,
	pronouns: String,
	avatar: Option<Option<String>>,
	banner: Option<Option<String>>,
	theme_colors: Option<[u32; 2]>,
}
impl GuildDraft {
	fn from_profile(profile: &UserProfile) -> Self {
		let gp = profile.guild.as_ref();
		Self {
			nick: gp.and_then(|g| g.nick.clone()).unwrap_or_default(),
			bio: gp.map(|g| g.bio.clone()).unwrap_or_default(),
			pronouns: gp.map(|g| g.pronouns.clone()).unwrap_or_default(),
			avatar: None,
			banner: None,
			theme_colors: gp.and_then(|g| g.theme_colors),
		}
	}
	fn changes(&self, profile: &UserProfile) -> GuildMemberProfileEdit {
		let gp = profile.guild.as_ref();
		let current_nick = gp.and_then(|g| g.nick.as_ref());
		let current_bio = gp.map_or("", |g| g.bio.as_str());
		let current_pronouns = gp.map_or("", |g| g.pronouns.as_str());
		let current_avatar = gp.and_then(|g| g.avatar.as_ref());
		let current_banner = gp.and_then(|g| g.banner.as_ref());
		let current_theme = gp.and_then(|g| g.theme_colors);

		let nick = (!self.nick.is_empty()).then(|| self.nick.clone());
		GuildMemberProfileEdit {
			nick: (nick.as_ref() != current_nick).then_some(nick),
			bio: (self.bio != current_bio).then(|| self.bio.clone()),
			pronouns: (self.pronouns != current_pronouns).then(|| self.pronouns.clone()),
			avatar: match &self.avatar {
				Some(None) if current_avatar.is_none() => None,
				other => other.clone(),
			},
			banner: match &self.banner {
				Some(None) if current_banner.is_none() => None,
				other => other.clone(),
			},
			theme_colors: (self.theme_colors != current_theme).then_some(self.theme_colors),
		}
	}
}

/// What the preview card paints inside the avatar circle.
enum Picture<'a> {
	/// The account's current picture, fetched like any other avatar.
	Remote,
	/// A locally chosen image that has not been saved yet.
	Pending(&'a egui::TextureHandle),
	/// A locally chosen image that was just saved; shown until the CDN copy is fetched.
	Saved(&'a egui::TextureHandle),
	/// Removal is pending, so the initial placeholder is shown.
	Removed,
}

/// What the preview card paints inside the banner strip.
enum BannerArt<'a> {
	Remote,
	Pending(&'a egui::TextureHandle),
	Saved(&'a egui::TextureHandle),
	Removed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MediaAction {
	PickAvatar,
	RemoveAvatar,
	UndoAvatar,
	PickBanner,
	RemoveBanner,
	UndoBanner,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickScope {
	Global,
	Guild(Id),
}

#[derive(Default)]
pub(super) struct Editor {
	generation: Option<u64>,
	tab: ProfileTab,
	draft: Option<Draft>,
	baseline: Option<Draft>,
	submitted: Option<u64>,
	saved: bool,
	preview_link: Option<String>,
	/// Set when the avatar button is pressed; the desktop shell opens the native picker.
	pub avatar_request: Option<(u64, Id, u64)>,
	/// Set when the banner button is pressed; the desktop shell opens the native banner picker.
	pub banner_request: Option<(u64, Id, u64)>,
	revision: u64,
	banner_revision: u64,
	choosing: bool,
	choosing_banner: bool,
	avatar_target: Option<PickScope>,
	banner_target: Option<PickScope>,
	pending_picture: Option<egui::TextureHandle>,
	/// Local copy of the last saved picture, keyed by the avatar hash the service returned.
	saved_picture: Option<(Option<String>, egui::TextureHandle)>,
	pending_banner: Option<egui::TextureHandle>,
	saved_banner: Option<(Option<String>, egui::TextureHandle)>,
	// Per-server profile tab state.
	selected_guild: Option<Id>,
	guild_draft: Option<GuildDraft>,
	guild_draft_guild: Option<Id>,
	guild_saved: bool,
	guild_saving_seen: bool,
	guild_pending_picture: Option<egui::TextureHandle>,
	guild_pending_banner: Option<egui::TextureHandle>,
}

impl Editor {
	/// Result of the native avatar picker. Errors are returned so the caller can toast them.
	pub fn accept_avatar(
		&mut self,
		ctx: &egui::Context,
		request: (u64, Id, u64),
		result: Result<Option<(String, egui::ColorImage)>, &'static str>,
	) -> Result<(), &'static str> {
		if !self.choosing
			|| request
				!= (
					self.generation.unwrap_or_default(),
					request.1,
					self.revision,
				) {
			return Ok(());
		}
		self.choosing = false;
		let target = self.avatar_target.take().unwrap_or(PickScope::Global);
		match result {
			Ok(Some((uri, image))) => {
				if !model::valid_avatar_uri(&uri)
					|| image.resolution()[0] > 512
					|| image.resolution()[1] > 512
				{
					return Err("That picture is too large; choose a simpler image");
				}
				let texture = ctx.load_texture(
					"profile-avatar-preview",
					image,
					egui::TextureOptions::LINEAR,
				);
				match target {
					PickScope::Global => {
						let Some(draft) = self.draft.as_mut() else {
							return Ok(());
						};
						draft.avatar = Some(Some(uri));
						self.pending_picture = Some(texture);
						self.saved = false;
					}
					PickScope::Guild(guild) => {
						if self.guild_draft_guild != Some(guild) {
							return Ok(());
						}
						let Some(draft) = self.guild_draft.as_mut() else {
							return Ok(());
						};
						draft.avatar = Some(Some(uri));
						self.guild_pending_picture = Some(texture);
						self.guild_saved = false;
					}
				}
				Ok(())
			}
			Ok(None) => Ok(()),
			Err(error) => Err(error),
		}
	}

	/// Result of the native banner picker. Errors are returned so the caller can toast them.
	pub fn accept_banner(
		&mut self,
		ctx: &egui::Context,
		request: (u64, Id, u64),
		result: Result<Option<(String, egui::ColorImage)>, &'static str>,
	) -> Result<(), &'static str> {
		if !self.choosing_banner
			|| request
				!= (
					self.generation.unwrap_or_default(),
					request.1,
					self.banner_revision,
				) {
			return Ok(());
		}
		self.choosing_banner = false;
		let target = self.banner_target.take().unwrap_or(PickScope::Global);
		match result {
			Ok(Some((uri, image))) => {
				if !model::valid_banner_uri(&uri) {
					return Err("That banner is too large or unsupported; choose a simpler image");
				}
				let texture = ctx.load_texture(
					"profile-banner-preview",
					image,
					egui::TextureOptions::LINEAR,
				);
				match target {
					PickScope::Global => {
						let Some(draft) = self.draft.as_mut() else {
							return Ok(());
						};
						draft.banner = Some(Some(uri));
						self.pending_banner = Some(texture);
						self.saved = false;
					}
					PickScope::Guild(guild) => {
						if self.guild_draft_guild != Some(guild) {
							return Ok(());
						}
						let Some(draft) = self.guild_draft.as_mut() else {
							return Ok(());
						};
						draft.banner = Some(Some(uri));
						self.guild_pending_banner = Some(texture);
						self.guild_saved = false;
					}
				}
				Ok(())
			}
			Ok(None) => Ok(()),
			Err(error) => Err(error),
		}
	}

	pub fn show(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		avatars: &mut Avatars,
		commands: &mut Vec<Command>,
	) {
		if self.generation != Some(state.generation) {
			*self = Self {
				generation: Some(state.generation),
				..Self::default()
			};
		}

		let tab_labels = [
			tr("profile-edit-tab-user"),
			tr("profile-edit-tab-per-server"),
		];
		let tab_refs = [tab_labels[0].as_str(), tab_labels[1].as_str()];
		let current_tab = match self.tab {
			ProfileTab::Global => 0,
			ProfileTab::PerServer => 1,
		};
		if let Some(next) = design::segmented(ui, &tab_refs, current_tab) {
			self.tab = match next {
				1 => ProfileTab::PerServer,
				_ => ProfileTab::Global,
			};
		}
		ui.add_space(6.0);

		match self.tab {
			ProfileTab::Global => self.show_global(ui, state, avatars, commands),
			ProfileTab::PerServer => self.show_per_server(ui, state, avatars, commands),
		}
		crate::markdown::confirm_external_link(ui.ctx(), &mut self.preview_link, true);
	}

	fn show_global(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		avatars: &mut Avatars,
		commands: &mut Vec<Command>,
	) {
		if state.own_profile.data.is_none()
			&& !state.own_profile.loading
			&& state.own_profile.error.is_none()
			&& let Some(command) = state.load_own_profile()
		{
			commands.push(command);
		}
		if self.submitted == Some(state.own_profile.request) && !state.own_profile.saving {
			self.submitted = None;
			if state.own_profile.error.is_none()
				&& let Some(profile) = &state.own_profile.data
			{
				let uploaded_avatar = self
					.draft
					.as_ref()
					.is_some_and(|draft| matches!(draft.avatar, Some(Some(_))));
				self.saved_picture = match (uploaded_avatar, self.pending_picture.take()) {
					(true, Some(texture)) => Some((profile.user.avatar.clone(), texture)),
					_ => None,
				};
				let uploaded_banner = self
					.draft
					.as_ref()
					.is_some_and(|draft| matches!(draft.banner, Some(Some(_))));
				self.saved_banner = match (uploaded_banner, self.pending_banner.take()) {
					(true, Some(texture)) => Some((profile.banner.clone(), texture)),
					_ => None,
				};
				self.draft = Some(Draft::from_profile(profile));
				self.saved = true;
			}
		}
		let colors = design::palette(ui);
		if state.own_profile.loading && state.own_profile.data.is_some() {
			ui.label(
				egui::RichText::new(tr("profile-edit-show-loading-your-profile"))
					.size(13.0)
					.color(colors.muted),
			);
		}
		if let Some(error) = state.own_profile.error {
			design::notice(ui, design::Level::Error, error);
			if !state.own_profile.loading
				&& !state.own_profile.saving
				&& design::text_action(ui, &tr("profile-edit-show-reload-profile")).clicked()
				&& let Some(command) = state.load_own_profile()
			{
				commands.push(command);
			}
		}
		let Some(profile) = state.own_profile.data.as_ref() else {
			if state.own_profile.loading {
				pending_editor(ui);
			}
			return;
		};
		let fresh = Draft::from_profile(profile);
		if let (Some(draft), Some(before)) = (&mut self.draft, &self.baseline) {
			draft.rebase(before, &fresh);
		}
		self.baseline = Some(fresh);
		let draft = self
			.draft
			.get_or_insert_with(|| Draft::from_profile(profile));
		let before = draft.clone();
		let editable = !state.own_profile.loading && !state.own_profile.saving;
		let picture = match &draft.avatar {
			Some(Some(_)) => self
				.pending_picture
				.as_ref()
				.map_or(Picture::Remote, Picture::Pending),
			Some(None) => Picture::Removed,
			None => match &self.saved_picture {
				Some((hash, texture)) if hash.is_some() && *hash == profile.user.avatar => {
					Picture::Saved(texture)
				}
				_ => Picture::Remote,
			},
		};
		let banner_art = match &draft.banner {
			Some(Some(_)) => self
				.pending_banner
				.as_ref()
				.map_or(BannerArt::Remote, BannerArt::Pending),
			Some(None) => BannerArt::Removed,
			None => match &self.saved_banner {
				Some((hash, texture)) if hash.is_some() && *hash == profile.banner => {
					BannerArt::Saved(texture)
				}
				_ => BannerArt::Remote,
			},
		};
		let mut action = None;
		let width = ui.available_width();
		if let Some(form_width) = columns(width) {
			ui.horizontal_top(|ui| {
				ui.spacing_mut().item_spacing.x = COLUMN_GAP;
				ui.allocate_ui_with_layout(
					egui::vec2(form_width, 0.0),
					egui::Layout::top_down(egui::Align::Min),
					|ui| {
						ui.add_enabled_ui(editable, |ui| {
							action = form(ui, draft, profile, self.choosing, self.choosing_banner);
						});
					},
				);
				let preview_data = PreviewData {
					display_name: &draft.name,
					pronouns: &draft.pronouns,
					bio: &draft.bio,
					accent_color: draft.color,
					theme_colors: draft.theme_colors,
				};
				ui.vertical(|ui| {
					ui.set_width(PREVIEW_WIDTH);
					if let Some(picked) = preview(
						ui,
						&preview_data,
						profile,
						avatars,
						(state.demo, &state.guilds),
						&mut self.preview_link,
						picture,
						banner_art,
						editable && !self.choosing,
					) {
						action = Some(picked);
					}
				});
			});
		} else {
			ui.add_enabled_ui(editable, |ui| {
				action = form(ui, draft, profile, self.choosing, self.choosing_banner);
			});
		}
		match action {
			Some(MediaAction::PickAvatar) if editable && !self.choosing => {
				self.revision = self.revision.wrapping_add(1);
				self.choosing = true;
				self.avatar_target = Some(PickScope::Global);
				self.avatar_request = Some((state.generation, profile.user.id, self.revision));
			}
			Some(MediaAction::RemoveAvatar) => {
				draft.avatar = Some(None);
				self.pending_picture = None;
			}
			Some(MediaAction::UndoAvatar) => {
				draft.avatar = None;
				self.pending_picture = None;
			}
			Some(MediaAction::PickBanner) if editable && !self.choosing_banner => {
				self.banner_revision = self.banner_revision.wrapping_add(1);
				self.choosing_banner = true;
				self.banner_target = Some(PickScope::Global);
				self.banner_request =
					Some((state.generation, profile.user.id, self.banner_revision));
			}
			Some(MediaAction::RemoveBanner) => {
				draft.banner = Some(None);
				self.pending_banner = None;
			}
			Some(MediaAction::UndoBanner) => {
				draft.banner = None;
				self.pending_banner = None;
			}
			_ => {}
		}
		if *draft != before {
			self.saved = false;
		}
		let changes = draft.changes(profile);
		let changed = changes != ProfileEdit::default();
		if !changes.valid() {
			design::notice(
				ui,
				design::Level::Error,
				&tr(
					"profile-edit-show-check-character-limits-and-remove-control-characters-a-display-name",
				),
			);
		}
		ui.add_space(12.0);
		egui::Frame::new()
			.fill(colors.base)
			.corner_radius(8)
			.inner_margin(egui::Margin::symmetric(12, 8))
			.show(ui, |ui| {
				ui.set_width(ui.available_width());
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 12.0;
					if state.own_profile.saving {
						ui.label(
							egui::RichText::new(tr("profile-edit-show-saving-profile"))
								.size(13.0)
								.color(colors.muted),
						);
					} else if self.saved {
						ui.label(
							egui::RichText::new(crate::i18n::translate_if_key(if state.demo {
								"profile-edit-show-saved-in-preview"
							} else {
								"profile-edit-show-profile-saved"
							}))
							.size(13.0)
							.color(colors.positive),
						);
					} else if changed {
						ui.label(
							egui::RichText::new(tr("profile-edit-show-you-have-unsaved-changes"))
								.size(13.0)
								.color(colors.text),
						);
					}
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.add_enabled_ui(
							changed && changes.valid() && state.can_save_own_profile(),
							|ui| {
								if design::button(
									ui,
									&tr("profile-edit-show-save-changes"),
									design::ButtonKind::Primary,
								)
								.clicked() && let Some(command) = state.save_own_profile(changes)
								{
									self.submitted = Some(state.own_profile.request);
									self.saved = false;
									commands.push(command);
								}
							},
						);
						ui.add_enabled_ui(changed && editable, |ui| {
							if design::button(
								ui,
								&tr("profile-edit-show-cancel"),
								design::ButtonKind::Neutral,
							)
							.clicked()
							{
								self.draft =
									state.own_profile.data.as_ref().map(Draft::from_profile);
								self.pending_picture = None;
								self.pending_banner = None;
								self.saved = false;
							}
						});
					});
				});
			});

		// Server Tag (Clan) card sits cleanly below Save/Cancel since PUT /users/@me/clan saves independently.
		ui.add_space(12.0);
		self.show_clan_selector(ui, state, commands);

		if columns(width).is_none()
			&& let (Some(draft), Some(profile)) = (&self.draft, &state.own_profile.data)
		{
			ui.add_space(16.0);
			let picture = match &draft.avatar {
				Some(Some(_)) => self
					.pending_picture
					.as_ref()
					.map_or(Picture::Remote, Picture::Pending),
				Some(None) => Picture::Removed,
				None => Picture::Remote,
			};
			let banner_art = match &draft.banner {
				Some(Some(_)) => self
					.pending_banner
					.as_ref()
					.map_or(BannerArt::Remote, BannerArt::Pending),
				Some(None) => BannerArt::Removed,
				None => BannerArt::Remote,
			};
			let preview_data = PreviewData {
				display_name: &draft.name,
				pronouns: &draft.pronouns,
				bio: &draft.bio,
				accent_color: draft.color,
				theme_colors: draft.theme_colors,
			};
			preview(
				ui,
				&preview_data,
				profile,
				avatars,
				(state.demo, &state.guilds),
				&mut self.preview_link,
				picture,
				banner_art,
				false,
			);
		}
		if !state.demo && !state.gateway_connected {
			design::hint(ui, &tr("profile-edit-show-reconnect-to-save-your-profile"));
		}
	}

	fn show_clan_selector(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let current_clan = state
			.own_profile
			.data
			.as_ref()
			.and_then(|p| p.clan.as_ref())
			.or_else(|| state.user.as_ref().and_then(|u| u.primary_guild.as_deref()))
			.cloned();
		let current_guild = current_clan.as_ref().map(|c| c.guild);
		let current_label = match (&current_clan, current_guild) {
			(Some(clan), Some(guild_id)) => {
				let gname = state.guild(guild_id).map_or("Server", |g| g.name.as_str());
				format!("{} ({})", clan.tag, gname)
			}
			_ => tr("profile-edit-server-tag-none"),
		};
		let clan_saving = state.user_settings.clan.saving;
		let mut selected_next: Option<Option<Id>> = None;

		design::group(ui, &tr("profile-edit-server-tag-group"), |ui| {
			design::row(
				ui,
				"profile-edit-server-tag-label",
				Some("profile-edit-server-tag-description"),
				|ui| {
					ui.add_enabled_ui(!clan_saving, |ui| {
						design::Select::from_id_salt("profile-server-tag")
							.selected_text(&current_label)
							.width(ui.available_width().min(220.0))
							.show_ui(ui, |ui| {
								if ui
									.selectable_label(
										current_guild.is_none(),
										tr("profile-edit-server-tag-none"),
									)
									.clicked() && current_guild.is_some()
								{
									selected_next = Some(None);
								}
								for guild in &state.guilds {
									let is_current = current_guild == Some(guild.id);
									let label = match &current_clan {
										Some(clan) if is_current => {
											format!("{} ({})", clan.tag, guild.name)
										}
										_ => guild.name.clone(),
									};
									if ui.selectable_label(is_current, label).clicked()
										&& !is_current
									{
										selected_next = Some(Some(guild.id));
									}
								}
							});
					});
				},
			);
			if clan_saving {
				design::hint(ui, &tr("profile-edit-server-tag-saving"));
			}
			if let Some(error) = state.user_settings.clan.error {
				design::notice(ui, design::Level::Error, error);
			}
		});

		if let Some(next_guild) = selected_next
			&& let Some(cmd) = state.update_clan(ClanEdit {
				identity_guild_id: next_guild,
				identity_enabled: next_guild.is_some(),
			}) {
			commands.push(cmd);
		}
	}

	fn show_per_server(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		avatars: &mut Avatars,
		commands: &mut Vec<Command>,
	) {
		let colors = design::palette(ui);
		if state.guilds.is_empty() {
			design::empty_state(
				ui,
				icons::Icon::Servers,
				&tr("profile-edit-tab-per-server"),
				&tr("profile-edit-no-servers"),
			);
			return;
		}
		if self
			.selected_guild
			.is_none_or(|id| state.guild(id).is_none())
		{
			self.selected_guild = state.guilds.first().map(|g| g.id);
			self.guild_draft = None;
			self.guild_draft_guild = None;
			self.guild_pending_picture = None;
			self.guild_pending_banner = None;
			self.guild_saved = false;
		}
		let Some(guild) = self.selected_guild else {
			return;
		};
		let guild_name = state
			.guild(guild)
			.map_or_else(String::new, |g| g.name.clone());

		let mut switched_guild = None;
		design::card(ui, |ui| {
			design::row(
				ui,
				"profile-edit-choose-server",
				Some("profile-edit-choose-server-description"),
				|ui| {
					design::Select::from_id_salt("profile-per-server-select")
						.selected_text(&guild_name)
						.width(ui.available_width().min(260.0))
						.show_ui(ui, |ui| {
							for g in &state.guilds {
								if ui.selectable_label(g.id == guild, &g.name).clicked()
									&& g.id != guild
								{
									switched_guild = Some(g.id);
								}
							}
						});
				},
			);
		});
		if let Some(next_guild) = switched_guild {
			self.selected_guild = Some(next_guild);
			self.guild_draft = None;
			self.guild_draft_guild = None;
			self.guild_pending_picture = None;
			self.guild_pending_banner = None;
			self.guild_saved = false;
			self.guild_saving_seen = false;
			state.clear_own_guild_profile();
			if let Some(cmd) = state.load_own_guild_profile(next_guild) {
				commands.push(cmd);
			}
			return;
		}

		// Lazy-load the selected server profile when missing.
		let gp_state = &state.user_settings.guild_profile;
		if gp_state.guild != Some(guild)
			&& !gp_state.loading
			&& !gp_state.saving
			&& gp_state.error.is_none()
			&& let Some(cmd) = state.load_own_guild_profile(guild)
		{
			commands.push(cmd);
		}

		if self.guild_saving_seen && !state.user_settings.guild_profile.saving {
			self.guild_saving_seen = false;
			if state.user_settings.guild_profile.error.is_none()
				&& let Some(profile) = state.user_settings.guild_profile.data.as_ref()
			{
				self.guild_draft = Some(GuildDraft::from_profile(profile));
				self.guild_draft_guild = Some(guild);
				self.guild_pending_picture = None;
				self.guild_pending_banner = None;
				self.guild_saved = true;
			}
		}

		if let Some(error) = state.user_settings.guild_profile.error {
			design::notice(ui, design::Level::Error, error);
			if !state.user_settings.guild_profile.loading
				&& !state.user_settings.guild_profile.saving
				&& design::text_action(ui, &tr("profile-edit-reload-server-profile")).clicked()
				&& let Some(cmd) = state.load_own_guild_profile(guild)
			{
				commands.push(cmd);
			}
		}

		let Some(profile) = state
			.user_settings
			.guild_profile
			.data
			.as_ref()
			.filter(|p| p.guild.as_ref().is_some_and(|g| g.guild == guild))
		else {
			if state.user_settings.guild_profile.loading {
				ui.label(
					egui::RichText::new(tr("profile-edit-loading-server-profile"))
						.size(13.0)
						.color(colors.muted),
				);
			}
			return;
		};

		if self.guild_draft_guild != Some(guild) || self.guild_draft.is_none() {
			self.guild_draft = Some(GuildDraft::from_profile(profile));
			self.guild_draft_guild = Some(guild);
		}
		let draft = self.guild_draft.as_mut().expect("guild draft initialized");
		let before = draft.clone();
		let editable =
			!state.user_settings.guild_profile.loading && !state.user_settings.guild_profile.saving;
		let picture = match &draft.avatar {
			Some(Some(_)) => self
				.guild_pending_picture
				.as_ref()
				.map_or(Picture::Remote, Picture::Pending),
			Some(None) => Picture::Removed,
			None => Picture::Remote,
		};
		let banner_art = match &draft.banner {
			Some(Some(_)) => self
				.guild_pending_banner
				.as_ref()
				.map_or(BannerArt::Remote, BannerArt::Pending),
			Some(None) => BannerArt::Removed,
			None => BannerArt::Remote,
		};
		let mut action = None;
		let width = ui.available_width();
		if let Some(form_width) = columns(width) {
			ui.horizontal_top(|ui| {
				ui.spacing_mut().item_spacing.x = COLUMN_GAP;
				ui.allocate_ui_with_layout(
					egui::vec2(form_width, 0.0),
					egui::Layout::top_down(egui::Align::Min),
					|ui| {
						ui.add_enabled_ui(editable, |ui| {
							action =
								guild_form(ui, draft, profile, self.choosing, self.choosing_banner);
						});
					},
				);
				let effective_name = if !draft.nick.is_empty() {
					draft.nick.as_str()
				} else {
					profile.global_name.as_deref().unwrap_or("")
				};
				let effective_pronouns = if !draft.pronouns.is_empty() {
					draft.pronouns.as_str()
				} else {
					profile.pronouns.as_str()
				};
				let effective_bio = if !draft.bio.is_empty() {
					draft.bio.as_str()
				} else {
					profile.bio.as_str()
				};
				let preview_data = PreviewData {
					display_name: effective_name,
					pronouns: effective_pronouns,
					bio: effective_bio,
					accent_color: profile.accent_color,
					theme_colors: draft.theme_colors.or(profile.theme_colors),
				};
				ui.vertical(|ui| {
					ui.set_width(PREVIEW_WIDTH);
					if let Some(picked) = preview(
						ui,
						&preview_data,
						profile,
						avatars,
						(state.demo, &state.guilds),
						&mut self.preview_link,
						picture,
						banner_art,
						editable && !self.choosing,
					) {
						action = Some(picked);
					}
				});
			});
		} else {
			ui.add_enabled_ui(editable, |ui| {
				action = guild_form(ui, draft, profile, self.choosing, self.choosing_banner);
			});
		}

		match action {
			Some(MediaAction::PickAvatar) if editable && !self.choosing => {
				self.revision = self.revision.wrapping_add(1);
				self.choosing = true;
				self.avatar_target = Some(PickScope::Guild(guild));
				self.avatar_request = Some((state.generation, profile.user.id, self.revision));
			}
			Some(MediaAction::RemoveAvatar) => {
				draft.avatar = Some(None);
				self.guild_pending_picture = None;
			}
			Some(MediaAction::UndoAvatar) => {
				draft.avatar = None;
				self.guild_pending_picture = None;
			}
			Some(MediaAction::PickBanner) if editable && !self.choosing_banner => {
				self.banner_revision = self.banner_revision.wrapping_add(1);
				self.choosing_banner = true;
				self.banner_target = Some(PickScope::Guild(guild));
				self.banner_request =
					Some((state.generation, profile.user.id, self.banner_revision));
			}
			Some(MediaAction::RemoveBanner) => {
				draft.banner = Some(None);
				self.guild_pending_banner = None;
			}
			Some(MediaAction::UndoBanner) => {
				draft.banner = None;
				self.guild_pending_banner = None;
			}
			_ => {}
		}
		if *draft != before {
			self.guild_saved = false;
		}
		let changes = draft.changes(profile);
		let changed = changes != GuildMemberProfileEdit::default();
		if !changes.valid() {
			design::notice(
				ui,
				design::Level::Error,
				&tr(
					"profile-edit-show-check-character-limits-and-remove-control-characters-a-display-name",
				),
			);
		}
		ui.add_space(12.0);
		egui::Frame::new()
			.fill(colors.base)
			.corner_radius(8)
			.inner_margin(egui::Margin::symmetric(12, 8))
			.show(ui, |ui| {
				ui.set_width(ui.available_width());
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 12.0;
					if state.user_settings.guild_profile.saving {
						ui.label(
							egui::RichText::new(tr("profile-edit-saving-server-profile"))
								.size(13.0)
								.color(colors.muted),
						);
					} else if self.guild_saved {
						ui.label(
							egui::RichText::new(tr("profile-edit-server-profile-saved"))
								.size(13.0)
								.color(colors.positive),
						);
					} else if changed {
						ui.label(
							egui::RichText::new(tr("profile-edit-show-you-have-unsaved-changes"))
								.size(13.0)
								.color(colors.text),
						);
					}
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.add_enabled_ui(
							changed && changes.valid() && state.can_save_own_guild_profile(guild),
							|ui| {
								if design::button(
									ui,
									&tr("profile-edit-show-save-changes"),
									design::ButtonKind::Primary,
								)
								.clicked() && let Some(command) =
									state.save_own_guild_profile(guild, changes)
								{
									self.guild_saving_seen = true;
									self.guild_saved = false;
									commands.push(command);
								}
							},
						);
						ui.add_enabled_ui(changed && editable, |ui| {
							if design::button(
								ui,
								&tr("profile-edit-show-cancel"),
								design::ButtonKind::Neutral,
							)
							.clicked()
							{
								self.guild_draft = state
									.user_settings
									.guild_profile
									.data
									.as_ref()
									.map(GuildDraft::from_profile);
								self.guild_pending_picture = None;
								self.guild_pending_banner = None;
								self.guild_saved = false;
							}
						});
					});
				});
			});
	}
}

fn theme_colors_row(
	ui: &mut egui::Ui,
	theme_colors: &mut Option<[u32; 2]>,
	fallback_primary: u32,
	fallback_accent: u32,
) {
	let mut enabled = theme_colors.is_some();
	design::row(
		ui,
		"profile-edit-theme-colors",
		Some("profile-edit-theme-colors-description"),
		|ui| {
			if let Some(pair) = theme_colors.as_mut() {
				for (slot, tooltip) in [
					(0usize, "profile-edit-theme-primary"),
					(1usize, "profile-edit-theme-accent"),
				] {
					let c = pair[slot];
					let mut rgb = [(c >> 16) as u8, (c >> 8) as u8, c as u8];
					if design::color_edit(ui, &mut rgb)
						.on_hover_text(tr(tooltip))
						.changed()
					{
						pair[slot] = (u32::from(rgb[0]) << 16)
							| (u32::from(rgb[1]) << 8)
							| u32::from(rgb[2]);
					}
				}
				if design::text_action(ui, &tr("profile-edit-form-use-default")).clicked() {
					enabled = false;
				}
			} else if design::text_action(ui, &tr("profile-edit-theme-customize")).clicked() {
				enabled = true;
			}
		},
	);
	if enabled != theme_colors.is_some() {
		*theme_colors = enabled.then_some([fallback_primary, fallback_accent]);
	}
}

fn media_picker_row(
	ui: &mut egui::Ui,
	title: &str,
	has_remote: bool,
	draft_media: &Option<Option<String>>,
	choosing: bool,
	descriptions: (&str, &str, &str),
	actions: (MediaAction, MediaAction, MediaAction),
) -> Option<MediaAction> {
	let mut picked = None;
	let has_media = match draft_media {
		Some(value) => value.is_some(),
		None => has_remote,
	};
	design::row(
		ui,
		title,
		Some(match draft_media {
			Some(Some(_)) => descriptions.0,
			Some(None) => descriptions.1,
			None => descriptions.2,
		}),
		|ui| {
			ui.add_enabled_ui(!choosing, |ui| {
				if design::button(
					ui,
					&tr("profile-edit-form-change"),
					design::ButtonKind::Outline,
				)
				.clicked()
				{
					picked = Some(actions.0);
				}
			});
			if draft_media.is_some() {
				if design::text_action(ui, &tr("profile-edit-form-undo")).clicked() {
					picked = Some(actions.2);
				}
			} else if has_media
				&& design::text_action(ui, &tr("profile-edit-form-remove")).clicked()
			{
				picked = Some(actions.1);
			}
			if choosing {
				ui.weak(tr("theme-editor-toolbar-working"));
			}
		},
	);
	picked
}

fn form(
	ui: &mut egui::Ui,
	draft: &mut Draft,
	profile: &UserProfile,
	choosing: bool,
	choosing_banner: bool,
) -> Option<MediaAction> {
	ui.spacing_mut().item_spacing.y = 6.0;
	let mut action = media_picker_row(
		ui,
		"profile-edit-form-profile-picture",
		profile.user.avatar.is_some(),
		&draft.avatar,
		choosing,
		(
			"profile-edit-form-new-picture-chosen-save-to-upload-it",
			"profile-edit-form-your-picture-will-be-removed-when-you-save",
			"profile-edit-form-png-jpeg-gif-or-webp-up-to-8-mb-cropped",
		),
		(
			MediaAction::PickAvatar,
			MediaAction::RemoveAvatar,
			MediaAction::UndoAvatar,
		),
	);
	ui.add_space(6.0);
	if let Some(banner_action) = media_picker_row(
		ui,
		"profile-edit-banner",
		profile.banner.is_some(),
		&draft.banner,
		choosing_banner,
		(
			"profile-edit-banner-pending",
			"profile-edit-banner-removed",
			"profile-edit-banner-description",
		),
		(
			MediaAction::PickBanner,
			MediaAction::RemoveBanner,
			MediaAction::UndoBanner,
		),
	) {
		action = Some(banner_action);
	}
	ui.add_space(8.0);
	field(
		ui,
		"profile-edit-form-display-name",
		"profile-display-name",
		&mut draft.name,
		model::MAX_PROFILE_NAME_CHARS,
		false,
	);
	name_hint(ui);
	ui.add_space(6.0);
	field(
		ui,
		"profile-edit-form-pronouns",
		"profile-pronouns",
		&mut draft.pronouns,
		model::MAX_PROFILE_PRONOUNS_CHARS,
		false,
	);
	ui.add_space(6.0);
	field(
		ui,
		"profile-edit-form-about-me",
		"profile-about-me",
		&mut draft.bio,
		model::MAX_PROFILE_BIO_CHARS,
		true,
	);
	ui.add_space(6.0);
	let mut enabled = draft.color.is_some();
	design::row(
		ui,
		"profile-edit-form-profile-color",
		Some("profile-edit-form-tints-your-banner-when-you-have-not-set-a-banner"),
		|ui| {
			if let Some(color) = &mut draft.color {
				let mut rgb = [(*color >> 16) as u8, (*color >> 8) as u8, *color as u8];
				if design::color_edit(ui, &mut rgb)
					.on_hover_text(tr("profile-edit-form-choose-profile-color"))
					.changed()
				{
					*color =
						(u32::from(rgb[0]) << 16) | (u32::from(rgb[1]) << 8) | u32::from(rgb[2]);
				}
				if design::text_action(ui, &tr("profile-edit-form-use-default")).clicked() {
					enabled = false;
				}
			} else if design::text_action(ui, &tr("profile-edit-form-custom-color")).clicked() {
				enabled = true;
			}
		},
	);
	if enabled != draft.color.is_some() {
		draft.color = enabled.then(|| {
			profile
				.accent_color
				.or(profile.theme_colors.map(|[top, _]| top))
				.unwrap_or(design::DEFAULT_PRIMARY_RGB)
		});
	}
	ui.add_space(4.0);
	let fallback_primary = draft
		.color
		.or(profile.accent_color)
		.unwrap_or(design::DEFAULT_PRIMARY_RGB);
	let fallback_accent = profile.theme_colors.map_or(0x2B2D31, |[_, bottom]| bottom);
	theme_colors_row(
		ui,
		&mut draft.theme_colors,
		fallback_primary,
		fallback_accent,
	);
	action
}

fn guild_form(
	ui: &mut egui::Ui,
	draft: &mut GuildDraft,
	profile: &UserProfile,
	choosing: bool,
	choosing_banner: bool,
) -> Option<MediaAction> {
	ui.spacing_mut().item_spacing.y = 6.0;
	let gp = profile.guild.as_ref();
	let mut action = media_picker_row(
		ui,
		"profile-edit-server-avatar",
		gp.and_then(|g| g.avatar.as_ref()).is_some(),
		&draft.avatar,
		choosing,
		(
			"profile-edit-form-new-picture-chosen-save-to-upload-it",
			"profile-edit-form-your-picture-will-be-removed-when-you-save",
			"profile-edit-form-png-jpeg-gif-or-webp-up-to-8-mb-cropped",
		),
		(
			MediaAction::PickAvatar,
			MediaAction::RemoveAvatar,
			MediaAction::UndoAvatar,
		),
	);
	ui.add_space(6.0);
	if let Some(banner_action) = media_picker_row(
		ui,
		"profile-edit-server-banner",
		gp.and_then(|g| g.banner.as_ref()).is_some(),
		&draft.banner,
		choosing_banner,
		(
			"profile-edit-banner-pending",
			"profile-edit-banner-removed",
			"profile-edit-banner-description",
		),
		(
			MediaAction::PickBanner,
			MediaAction::RemoveBanner,
			MediaAction::UndoBanner,
		),
	) {
		action = Some(banner_action);
	}
	ui.add_space(8.0);
	field(
		ui,
		"profile-edit-server-nickname",
		"profile-server-nickname",
		&mut draft.nick,
		model::MAX_PROFILE_NAME_CHARS,
		false,
	);
	ui.add_space(6.0);
	field(
		ui,
		"profile-edit-form-pronouns",
		"profile-server-pronouns",
		&mut draft.pronouns,
		model::MAX_PROFILE_PRONOUNS_CHARS,
		false,
	);
	ui.add_space(6.0);
	field(
		ui,
		"profile-edit-form-about-me",
		"profile-server-about-me",
		&mut draft.bio,
		model::MAX_PROFILE_BIO_CHARS,
		true,
	);
	ui.add_space(6.0);
	let fallback_primary = profile.theme_colors.map_or(
		profile.accent_color.unwrap_or(design::DEFAULT_PRIMARY_RGB),
		|[t, _]| t,
	);
	let fallback_accent = profile.theme_colors.map_or(0x2B2D31, |[_, b]| b);
	theme_colors_row(
		ui,
		&mut draft.theme_colors,
		fallback_primary,
		fallback_accent,
	);
	action
}

fn field(
	ui: &mut egui::Ui,
	label: &str,
	id: &str,
	value: &mut String,
	limit: usize,
	multiline: bool,
) {
	let colors = design::palette(ui);
	let counter = multiline.then(|| format!("{} / {limit}", value.chars().count()));
	let label_id = field_label(ui, label, counter);
	let edit = if multiline {
		egui::TextEdit::multiline(value).desired_rows(BIO_ROWS)
	} else {
		egui::TextEdit::singleline(value).align(egui::Align2::LEFT_CENTER)
	};
	design::input(
		ui,
		edit.id(egui::Id::unique(id))
			.char_limit(limit)
			.font(field_font())
			.text_color(colors.text),
	)
	.labelled_by(label_id);
}

/// Width of the preview column beside the form, and the gap between them.
const PREVIEW_WIDTH: f32 = 300.0;
const COLUMN_GAP: f32 = 24.0;
/// The preview's banner height, avatar size and the least height of its details panel.
const BANNER: f32 = 90.0;
const AVATAR: f32 = 80.0;
/// The card-coloured ring behind the preview avatar.
const AVATAR_RING: f32 = AVATAR * 0.5 + 6.0;
/// The preview banner is the card's top: only its upper corners are rounded.
const BANNER_CORNERS: egui::CornerRadius = egui::CornerRadius {
	nw: 12,
	ne: 12,
	sw: 0,
	se: 0,
};
const PANEL_MIN_HEIGHT: f32 = 138.0;
/// Text rows the About Me field shows.
const BIO_ROWS: usize = 3;

/// The form column's width when the preview fits beside it, or `None` when it stacks below.
fn columns(width: f32) -> Option<f32> {
	(width >= 620.0).then_some(width - PREVIEW_WIDTH - COLUMN_GAP)
}

fn field_font() -> egui::FontId {
	egui::FontId::proportional(15.0)
}

/// A field's uppercase label row, with its character counter on the right when given.
fn field_label(ui: &mut egui::Ui, label: &str, counter: Option<String>) -> egui::Id {
	let colors = design::palette(ui);
	let label = crate::i18n::translate_if_key(label);
	ui.horizontal(|ui| {
		let label = ui.label(design::eyebrow(ui, &label, colors.muted));
		if let Some(counter) = counter {
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				ui.label(egui::RichText::new(counter).size(11.0).color(colors.muted));
			});
		}
		label.id
	})
	.inner
}

fn name_hint(ui: &mut egui::Ui) {
	ui.label(
		egui::RichText::new(tr("profile-edit-form-leave-blank-to-use-your-username"))
			.size(12.0)
			.color(design::palette(ui).muted),
	);
}

fn preview_heading(ui: &mut egui::Ui) {
	ui.label(design::eyebrow(
		ui,
		tr("profile-edit-preview-preview"),
		design::palette(ui).muted,
	));
	ui.add_space(4.0);
}

/// Calm status label while profile data loads (no grey skeleton form).
fn pending_editor(ui: &mut egui::Ui) {
	ui.label(
		egui::RichText::new(tr("profile-edit-show-loading-your-profile"))
			.size(13.0)
			.color(design::palette(ui).muted),
	);
}

struct PreviewData<'a> {
	display_name: &'a str,
	pronouns: &'a str,
	bio: &'a str,
	accent_color: Option<u32>,
	theme_colors: Option<[u32; 2]>,
}

#[allow(clippy::too_many_arguments)]
fn preview(
	ui: &mut egui::Ui,
	data: &PreviewData<'_>,
	profile: &UserProfile,
	avatars: &mut Avatars,
	media: (bool, &[model::Guild]),
	opening: &mut Option<String>,
	picture: Picture<'_>,
	banner_art: BannerArt<'_>,
	clickable: bool,
) -> Option<MediaAction> {
	let (demo, guilds) = media;
	let colors = design::palette(ui);
	let mut action = None;
	preview_heading(ui);
	let theme = crate::profiles::Theme::new(&colors, data.theme_colors);
	let rgb = |c: u32| egui::Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8);
	ui.scope(|ui| {
		let background = ui.painter().add(egui::Shape::Noop);
		ui.visuals_mut().override_text_color = Some(theme.text);
		ui.visuals_mut().hyperlink_color = theme.link;
		ui.set_width(ui.available_width());
		ui.spacing_mut().item_spacing.y = 0.0;
		{
			let (banner, _) = ui.allocate_exact_size(
				egui::vec2(ui.available_width(), BANNER),
				egui::Sense::hover(),
			);
			let corner = BANNER_CORNERS;
			let paint_banner_color = |ui: &egui::Ui| {
				let color = data
					.theme_colors
					.map(crate::profiles::Theme::banner)
					.or_else(|| data.accent_color.map(rgb))
					.unwrap_or(colors.raised);
				ui.painter().rect_filled(banner, corner, color);
			};
			match banner_art {
				BannerArt::Pending(texture) | BannerArt::Saved(texture) => {
					let source = texture.resolution_vec2();
					if source.x > 0.0 && source.y > 0.0 {
						egui::Image::new(texture)
							.uv(design::cover_uv(source, banner.size()))
							.corner_radius(corner)
							.paint_at(ui, banner);
					} else {
						paint_banner_color(ui);
					}
				}
				BannerArt::Removed => paint_banner_color(ui),
				BannerArt::Remote => {
					if profile.banner_key().is_some() {
						avatars.paint_banner(ui, profile, banner, corner, demo);
					} else {
						paint_banner_color(ui);
					}
				}
			}
			let avatar = egui::Rect::from_min_size(
				banner.left_bottom() + egui::vec2(16.0, -AVATAR * 0.5),
				egui::Vec2::splat(AVATAR),
			);
			ui.painter()
				.circle_filled(avatar.center(), AVATAR_RING, theme.card);
			let response =
				ui.scope_builder(
					egui::UiBuilder::new().max_rect(avatar),
					|ui| match picture {
						Picture::Pending(texture) | Picture::Saved(texture) => ui.add(
							egui::Image::new(texture)
								.fit_to_exact_size(egui::Vec2::splat(80.0))
								.corner_radius(40.0),
						),
						Picture::Removed => design::avatar(ui, &profile.user.name, 80.0),
						Picture::Remote => avatars.with_avatar_animation(true, |avatars| {
							avatars.show_plain(ui, &profile.user, 80.0, demo)
						}),
					},
				);
			if clickable {
				let hit = ui.interact(
					avatar,
					ui.scope_id().with("change-avatar"),
					egui::Sense::click(),
				);
				let hit = hit.on_hover_text(tr("profile-edit-preview-change-profile-picture"));
				if hit.hovered() || hit.has_focus() {
					ui.painter().circle_filled(
						avatar.center(),
						40.0,
						egui::Color32::from_black_alpha(120),
					);
					icons::paint(
						ui.painter(),
						icons::Icon::Pencil,
						egui::Rect::from_center_size(avatar.center(), egui::Vec2::splat(22.0)),
						egui::Color32::WHITE,
					);
				}
				if hit.clicked() {
					action = Some(MediaAction::PickAvatar);
				}
			}
			drop(response);
			ui.add_space((avatar.bottom() + 12.0 - ui.cursor().top()).max(0.0));
			egui::Frame::new()
				.inner_margin(egui::Margin {
					left: 12,
					right: 12,
					top: 0,
					bottom: 12,
				})
				.show(ui, |ui| {
					egui::Frame::new()
						.fill(theme.panel)
						.corner_radius(8)
						.inner_margin(12)
						.show(ui, |ui| {
							ui.set_width(ui.available_width());
							ui.set_min_height(PANEL_MIN_HEIGHT);
							ui.spacing_mut().item_spacing.y = 4.0;
							let name = if data.display_name.is_empty() {
								&profile.username
							} else {
								data.display_name
							};
							ui.add(
								egui::Label::new(
									design::semibold(ui, name, 20.0).color(theme.text),
								)
								.wrap(),
							);
							ui.label(
								egui::RichText::new(&profile.username)
									.size(13.0)
									.color(theme.text),
							);
							if !data.pronouns.is_empty() {
								ui.label(
									egui::RichText::new(data.pronouns)
										.size(12.0)
										.color(theme.muted),
								);
							}
							if !data.bio.is_empty() {
								ui.add_space(8.0);
								ui.separator();
								ui.add_space(8.0);
								ui.label(design::eyebrow(
									ui,
									tr("profile-edit-preview-about-me"),
									theme.text,
								));
								let mut mentions = crate::profiles::ProfileSession::default();
								crate::markdown::Formatted::parse(data.bio).show_with_images(
									ui,
									opening,
									&[],
									None,
									&mut mentions,
									(avatars, demo, guilds),
									crate::design::MessageCardSurface::Opaque,
								);
							}
						});
				});
		}
		let rect = ui.min_rect();
		ui.painter().set(background, theme.background(rect));
	});
	action
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn draft_only_sends_changed_fields_and_can_clear_values() {
		let user = model::User {
			id: model::Id(1),
			name: "Synthetic".into(),
			avatar: None,
			webhook: false,
			kind: Default::default(),
			discriminator: 0,
			primary_guild: None,
			cosmetics: None,
		};
		let mut profile = crate::profiles::synthetic(&user, None);
		profile.global_name = Some("Before".into());
		profile.accent_color = Some(0x123456);
		let mut draft = Draft::from_profile(&profile);
		assert!(draft.changes(&profile) == ProfileEdit::default());
		draft.name.clear();
		draft.bio.clear();
		draft.color = None;
		let changes = draft.changes(&profile);
		assert_eq!(changes.global_name, Some(None));
		assert_eq!(changes.bio, Some(String::new()));
		assert_eq!(changes.accent_color, Some(None));
		assert_eq!(changes.pronouns, None);
		assert!(changes.valid());
		// A reload retains edited values but adopts remote changes to untouched fields.
		let before = Draft::from_profile(&profile);
		profile.pronouns = "she/her".into();
		draft.rebase(&before, &Draft::from_profile(&profile));
		assert_eq!(draft.pronouns, "she/her");
		assert!(draft.name.is_empty() && draft.bio.is_empty());
		assert_eq!(draft.changes(&profile).pronouns, None);
	}
	#[test]
	fn editor_saves_once_preserves_failed_draft_and_cancels_in_both_themes() {
		fn frame(
			ctx: &egui::Context,
			editor: &mut Editor,
			state: &mut State,
			avatars: &mut Avatars,
			width: f32,
			events: Vec<egui::Event>,
		) -> (Vec<Command>, Vec<(String, egui::Rect)>) {
			let mut commands = vec![];
			let mut output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(width, 1100.0),
					)),
					events,
					..Default::default()
				},
				|ui| editor.show(ui, state, avatars, &mut commands),
			);
			output.textures_delta.clear();
			fn text(shape: &egui::Shape, labels: &mut Vec<(String, egui::Rect)>) {
				match shape {
					egui::Shape::Text(text) => labels.push((
						text.galley.job.text.clone(),
						text.galley.rect.translate(text.pos.to_vec2()),
					)),
					egui::Shape::Vec(shapes) => {
						for shape in shapes {
							text(shape, labels);
						}
					}
					_ => {}
				}
			}
			let mut labels = vec![];
			for shape in output.shapes {
				text(&shape.shape, &mut labels);
			}
			(commands, labels)
		}
		for theme in [egui::ThemePreference::Dark, egui::ThemePreference::Light] {
			for width in [320.0, 720.0] {
				let ctx = egui::Context::default();
				ctx.set_theme(theme);
				let mut editor = Editor::default();
				let mut avatars = Avatars::default();
				let mut state = test_support::demo_state();
				let (commands, _) =
					frame(&ctx, &mut editor, &mut state, &mut avatars, width, vec![]);
				assert_eq!(commands.len(), 1);
				let Command::EditProfile {
					user,
					request,
					changes: None,
				} = commands.into_iter().next().unwrap()
				else {
					panic!("load expected")
				};
				state.apply(client_core::Envelope {
					generation: state.generation,
					event: client_core::Event::ProfileEdited {
						user,
						request,
						result: Ok(Box::new(crate::profiles::synthetic(
							state.user.as_ref().unwrap(),
							None,
						))),
					},
				});
				frame(&ctx, &mut editor, &mut state, &mut avatars, width, vec![]);
				ctx.memory_mut(|memory| {
					memory.request_focus(egui::Id::unique("profile-display-name"))
				});
				frame(
					&ctx,
					&mut editor,
					&mut state,
					&mut avatars,
					width,
					vec![egui::Event::Text(" Edited".into())],
				);
				let draft = editor.draft.as_ref().unwrap().clone();
				assert!(draft.name.contains("Edited"));
				let (_, labels) = frame(&ctx, &mut editor, &mut state, &mut avatars, width, vec![]);
				let save = labels
					.iter()
					.find(|(text, _)| text == "Save changes")
					.unwrap()
					.1;
				assert!(save.left() >= 0.0 && save.right() <= width);
				let mut sent = vec![];
				for pressed in [true, false] {
					let pos = save.center();
					let (commands, _) = frame(
						&ctx,
						&mut editor,
						&mut state,
						&mut avatars,
						width,
						vec![
							egui::Event::PointerMoved(pos),
							egui::Event::PointerButton {
								pos,
								button: egui::PointerButton::Primary,
								pressed,
								modifiers: egui::Modifiers::NONE,
							},
						],
					);
					sent.extend(commands);
				}
				assert_eq!(sent.len(), 1);
				assert!(
					frame(&ctx, &mut editor, &mut state, &mut avatars, width, vec![])
						.0
						.is_empty()
				);
				let Command::EditProfile {
					user,
					request,
					changes: Some(changes),
				} = sent.pop().unwrap()
				else {
					panic!("save expected")
				};
				assert_eq!(changes.global_name, Some(Some(draft.name.clone())));
				state.apply(client_core::Envelope {
					generation: state.generation,
					event: client_core::Event::ProfileEdited {
						user,
						request,
						result: Err(client_core::auth::Failure::Ambiguous),
					},
				});
				let (_, labels) = frame(&ctx, &mut editor, &mut state, &mut avatars, width, vec![]);
				assert!(editor.draft.as_ref() == Some(&draft));
				assert!(!state.can_save_own_profile());
				let cancel = labels
					.iter()
					.find(|(text, _)| text == "Cancel")
					.unwrap()
					.1
					.center();
				for pressed in [true, false] {
					assert!(
						frame(
							&ctx,
							&mut editor,
							&mut state,
							&mut avatars,
							width,
							vec![
								egui::Event::PointerMoved(cancel),
								egui::Event::PointerButton {
									pos: cancel,
									button: egui::PointerButton::Primary,
									pressed,
									modifiers: egui::Modifiers::NONE
								}
							]
						)
						.0
						.is_empty()
					);
				}
				assert!(
					editor.draft.as_ref()
						== Some(&Draft::from_profile(
							state.own_profile.data.as_ref().unwrap()
						))
				);
			}
		}
	}
}
