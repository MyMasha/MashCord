//! User settings modal in Discord's layout: a sidebar of pages on the left, the selected page
//! on the right, and a round close control with its Escape hint.
use crate::{MessagingUi, design, i18n::Language, icons};
use client_core::State;
use egui::RichText;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ThemesTab {
	#[default]
	Themes,
	CustomCss,
}

#[derive(Default)]
pub(super) struct Settings {
	pub open: bool,
	page: Page,
	themes_tab: ThemesTab,
	query: String,
	language_time_format: Option<(model::TimeFormat, Language)>,
	pub(super) editor: crate::profile_edit::Editor,
	pub(super) connections: crate::connections_settings::ConnectionsUi,
	pub(super) authorized_apps: crate::authorized_apps::AuthorizedAppsUi,
	pub(super) devices: crate::devices_settings::DevicesUi,
	pub(super) notifications: crate::notification_settings::Navigation,
	pub(super) messaging_permissions: crate::messaging_permissions::Navigation,
	pub(super) games: crate::registered_games::Page,
	pub(super) power_modules: crate::power_modules::PageState,
}

impl Settings {
	pub(super) fn open_page(&mut self, page: Page) {
		self.page = page;
		self.open = true;
	}
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Page {
	Account,
	Profile,
	Connections,
	AuthorizedApps,
	Devices,
	General,
	#[default]
	Appearance,
	Accessibility,
	Chat,
	MessagingPermissions,
	Notifications,
	/// Discord's Registered Games: activity sharing, the current game and Added Games.
	Activity,
	StreamerMode,
	Voice,
	Keybinds,
	/// Display language and clock style.
	LanguageTime,
	Storage,
	Updates,
	PowerModules,
	Extensions,
	Themes,
}
impl Page {
	/// Every page in sidebar order; the narrow-window page picker lists them the same way.
	const ALL: [Self; 21] = [
		Self::Account,
		Self::Profile,
		Self::Connections,
		Self::AuthorizedApps,
		Self::Devices,
		Self::MessagingPermissions,
		Self::Storage,
		Self::Appearance,
		Self::Accessibility,
		Self::Chat,
		Self::Notifications,
		Self::Voice,
		Self::Keybinds,
		Self::Activity,
		Self::StreamerMode,
		Self::LanguageTime,
		Self::General,
		Self::Updates,
		Self::PowerModules,
		Self::Themes,
		Self::Extensions,
	];
	/// Sidebar sections: account-level choices first, then how this app looks and behaves,
	/// then community add-ons.
	const SECTIONS: [(&'static str, &'static [Self]); 3] = [
		(
			"section-user",
			&[
				Self::Account,
				Self::Profile,
				Self::Connections,
				Self::AuthorizedApps,
				Self::Devices,
				Self::MessagingPermissions,
				Self::Storage,
			],
		),
		(
			"section-app",
			&[
				Self::Appearance,
				Self::Accessibility,
				Self::Chat,
				Self::Notifications,
				Self::Voice,
				Self::Keybinds,
				Self::Activity,
				Self::StreamerMode,
				Self::LanguageTime,
				Self::General,
				Self::Updates,
			],
		),
		(
			"section-customization",
			&[Self::PowerModules, Self::Themes, Self::Extensions],
		),
	];
	/// The pages that make sense before signing in: how the app looks and starts, its language
	/// and its updates. Everything else needs an account or a session.
	fn signed_out(self) -> bool {
		matches!(
			self,
			Self::Appearance | Self::LanguageTime | Self::General | Self::Updates
		)
	}
	/// Whether the page is offered: every page when signed in, the few above when not.
	fn offered(self, signed_out: bool) -> bool {
		!signed_out || self.signed_out()
	}
	fn label_key(self) -> &'static str {
		match self {
			Self::Account => "page-account",
			Self::Profile => "page-profile",
			Self::Connections => "page-connections",
			Self::AuthorizedApps => "page-authorized-apps",
			Self::Devices => "page-devices",
			Self::General => "page-general",
			Self::LanguageTime => "page-language-time",
			Self::Appearance => "page-appearance",
			Self::Accessibility => "page-accessibility",
			Self::Chat => "page-chat",
			Self::MessagingPermissions => "page-messaging-permissions",
			Self::Notifications => "page-notifications",
			Self::Activity => "page-registered-games",
			Self::StreamerMode => "page-streamer-mode",
			Self::Voice => "page-voice",
			Self::Keybinds => "page-keybinds",
			Self::Storage => "page-storage",
			Self::Updates => "page-updates",
			Self::PowerModules => "page-power-modules",
			Self::Extensions => "page-extensions",
			Self::Themes => "page-themes",
		}
	}
	fn label(self, language: Language) -> String {
		language.text(self.label_key())
	}
	fn description_key(self) -> &'static str {
		match self {
			Self::Account => "description-account",
			Self::Profile => "description-profile",
			Self::Connections => "description-connections",
			Self::AuthorizedApps => "description-authorized-apps",
			Self::Devices => "description-devices",
			Self::General => "description-general",
			Self::LanguageTime => "description-language-time",
			Self::Appearance => "description-appearance",
			Self::Accessibility => "description-accessibility",
			Self::Chat => "description-chat",
			Self::MessagingPermissions => "description-messaging-permissions",
			Self::Notifications => "description-notifications",
			Self::Activity => "description-registered-games",
			Self::StreamerMode => "description-streamer-mode",
			Self::Voice => "description-voice",
			Self::Keybinds => "description-keybinds",
			Self::Storage => "description-storage",
			Self::Updates => "description-updates",
			Self::PowerModules => "description-power-modules",
			Self::Extensions => "description-extensions",
			Self::Themes => "description-themes",
		}
	}
	fn description(self, language: Language) -> String {
		language.text(self.description_key())
	}
	fn matches(self, query: &str, language: Language) -> bool {
		if self == Page::PowerModules
			&& !query.is_empty()
			&& model::PowerModuleId::ALL
				.iter()
				.any(|&id| crate::power_modules::matches_module(id, query))
		{
			return true;
		}
		let keywords = match self {
			Self::Account => "my account profile logout",
			Self::Profile => {
				"profile edit display name about me bio pronouns color colour banner theme colors server tag clan per server nickname"
			}
			Self::Connections => {
				"connections linked accounts spotify github steam twitch youtube xbox playstation unlink verified friend sync metadata"
			}
			Self::AuthorizedApps => {
				"authorized apps oauth2 third party tokens scopes permissions deauthorize revoke integrations"
			}
			Self::Devices => {
				"devices sessions active logins current device log out known devices security platform location"
			}
			Self::General => {
				"general windows macos linux login menu bar startup autostart automatically open minimized minimize close tray background title bar caption window buttons decorations borderless tiling graphics gpu adapter render discrete integrated hardware acceleration performance battery vrr variable refresh rate steady refresh rate g-sync gsync freesync adaptive sync flicker flickering steady frame rate fps vsync advanced developer mode copy id"
			}
			Self::Appearance => {
				"appearance customization font typography import ttf otf primary accent hex window effects transparency blur gradient names cosmetics decorations theme dark light system mode zoom scale layout sidebar width people members member list reset colour color preset minimal mode voice mode server columns servercolumns custom folder icons grid"
			}
			Self::Accessibility => {
				"accessibility saturation grayscale high contrast underline links reduced motion sync os role dot better role dot animated emoji sticker animation tts text to speech rate send button preview markdown developer mode"
			}
			Self::Chat => {
				"chat messages media reading animate animated gifs autoplay hide image links inline attachments embeds previews reactions spoilers spoiler content confirm confirmation external browser smooth scrolling scroll speed motion trackpad wheel hidden channels channel list reset emoji emojis nitro fake suggestions autocomplete expression locked emoticons chat box automatically convert"
			}
			Self::MessagingPermissions => {
				"messaging permissions spam filters direct messages dm friend requests personalized connected games content filters explicit gore nsfw age restricted private profile privacy"
			}
			Self::Notifications => {
				"notifications desktop system alerts overview sounds badges taskbar flash toast toasts tts text to speech reactions message ring idle away afk timeout lock locked phone mobile push inactive"
			}
			Self::Activity => {
				"game activity playing osu status presence sharing registered games added current game detection detected process program executable rename wrong add hide last played custom rpc"
			}
			Self::StreamerMode => {
				"streamer mode streaming obs broadcast hide personal information invite links disable sounds notifications discord links shortcut privacy"
			}
			Self::Voice => {
				"voice video camera preview mirror audio microphone speakers devices volume gain noise suppression push to talk release delay sensitivity attenuation ducking soundboard subsystem qos hardware acceleration reset"
			}
			Self::LanguageTime => {
				"language time clock 12 hour 24 hour am pm format locale translation sync discord"
			}
			Self::Storage => "data privacy local storage clear cache drafts credentials",
			Self::Updates => {
				"updates auto update release channel production stable nightly download restart version check diagnostics issue bug system info debug"
			}
			Self::Keybinds => {
				"system keybinds keyboard shortcuts custom default formatting navigation unbind clear streamer mode camera voice input mode"
			}
			Self::PowerModules => {
				"modules tweaks vencord betterdiscord equicord native plugins silent typing clear urls message logger volume booster channel tabs view raw"
			}
			Self::Extensions => "extensions plugins shop store catalog import community tools",
			Self::Themes => {
				"themes shop store catalog import community appearance colors custom css stylesheet theme.css hot reload variables"
			}
		};
		keywords.contains(query)
			|| self.label(language).to_lowercase().contains(query)
			|| self.description(language).to_lowercase().contains(query)
	}
}

fn gpu_label(language: Language, preference: model::GpuPreference) -> String {
	language.text(match preference {
		model::GpuPreference::Automatic => "gpu-automatic",
		model::GpuPreference::HighPerformance => "gpu-high-performance",
		model::GpuPreference::PowerSaving => "gpu-power-saving",
	})
}

fn graphics_api_label(language: Language, api: model::GraphicsApi) -> String {
	if api == model::GraphicsApi::Automatic {
		language.text("gpu-automatic")
	} else {
		api.label().to_owned()
	}
}

fn gpu_description(language: Language, preference: model::GpuPreference) -> String {
	language.text(match preference {
		model::GpuPreference::Automatic => "gpu-automatic-description",
		model::GpuPreference::HighPerformance => "gpu-high-performance-description",
		model::GpuPreference::PowerSaving => "gpu-power-saving-description",
	})
}

impl MessagingUi {
	pub(super) fn open_extension_settings(&mut self, view: extensions::AppView) {
		self.settings.page = match view {
			extensions::AppView::Settings => Page::General,
			extensions::AppView::Account => Page::Account,
			extensions::AppView::ProfileSettings => Page::Profile,
			extensions::AppView::Appearance => Page::Appearance,
			extensions::AppView::MessagingPermissions => Page::MessagingPermissions,
			extensions::AppView::Notifications => Page::Notifications,
			extensions::AppView::Activity => Page::Activity,
			extensions::AppView::Extensions => Page::Extensions,
			extensions::AppView::Themes => Page::Themes,
			extensions::AppView::VoiceSettings => Page::Voice,
			extensions::AppView::Keybinds => Page::Keybinds,
			extensions::AppView::Storage => Page::Storage,
			extensions::AppView::Updates => Page::Updates,
			_ => return,
		};
		self.settings.query.clear();
		self.settings.open = true;
	}

	pub(super) fn theme_preview_navigation(&mut self, ui: &mut egui::Ui) {
		if self.extensions.begin_gallery_preview(ui.ctx()) {
			self.settings.open = false;
		}
		if self.settings.open {
			self.extensions.stop_theme_preview(ui.ctx());
		} else if self.extensions.theme_preview_bar(
			ui,
			if self.shows_title_bar() {
				design::TRAFFIC_LIGHT_INSET
			} else {
				0.0
			},
		) {
			self.settings.open = true;
			self.settings.page = Page::Themes;
			self.settings.query.clear();
		}
	}
	/// Opens settings on the last viewed page, as the macOS Settings menu item does.
	pub fn open_settings(&mut self) {
		self.settings.open = true;
	}
	/// Opens the settings modal on the sign-in screen, limited to the pages that work there.
	pub fn open_sign_in_settings(&mut self) {
		self.settings.open = true;
		if !self.settings.page.signed_out() {
			self.settings.page = Page::Appearance;
		}
		self.settings.query.clear();
	}
	pub fn close_settings(&mut self) {
		self.settings.open = false;
	}
	/// Draws the settings modal over the sign-in screen while it is open.
	pub fn show_sign_in_settings(&mut self, ctx: &egui::Context, state: &mut State) {
		if !self.settings.open {
			return;
		}
		if !self.settings.page.signed_out() {
			self.settings.page = Page::Appearance;
		}
		// The offered pages issue no commands.
		let mut commands = Vec::new();
		self.settings_modal(ctx, state, &mut commands, true);
	}
	pub fn open_update_settings(&mut self) {
		self.settings.open = true;
		self.settings.page = Page::Updates;
		self.settings.query.clear();
	}
	pub fn open_privacy_settings(&mut self, guild: model::Id) {
		self.settings.open = true;
		self.settings.page = Page::MessagingPermissions;
		self.settings.query.clear();
		self.settings.messaging_permissions.scope_guild(guild);
	}

	pub(super) fn keybinds_shortcut(&mut self, ctx: &egui::Context) {
		if !self.server_settings.is_open()
			&& !self.switcher.is_open()
			&& !self.ime_active
			&& !egui::Popup::is_any_open(ctx)
			&& ctx.memory(|memory| memory.top_modal_layer().is_none() || self.settings.open)
			&& ctx.input(|input| {
				input.focused
					&& !input
						.events
						.iter()
						.any(|event| matches!(event, egui::Event::Ime(_)))
			}) && ctx.input_mut(|input| {
			self.keybinds
				.chords(model::KeybindAction::ShowShortcuts)
				.any(|chord| crate::keybinds::pressed(input, chord))
		}) {
			self.settings.open = true;
			self.settings.page = Page::Keybinds;
			self.settings.query.clear();
		}
	}

	pub fn extension_settings_page(&self) -> Option<extensions::ExtensionKind> {
		if !self.settings.open {
			return None;
		}
		match self.settings.page {
			Page::Themes => Some(extensions::ExtensionKind::Theme),
			Page::Extensions => Some(extensions::ExtensionKind::Plugin),
			_ => None,
		}
	}

	pub fn voice_settings_open(&self) -> bool {
		self.settings.open && self.settings.page == Page::Voice
	}

	pub(super) fn open_voice_settings(&mut self) {
		self.settings.open = true;
		self.settings.page = Page::Voice;
		self.settings.query.clear();
	}

	pub(super) fn open_keybinds_settings(&mut self) {
		self.settings.open = true;
		self.settings.page = Page::Keybinds;
		self.settings.query.clear();
	}

	/// Fixture-only entry point: opens the theme maker on the requested editor tab.
	#[cfg(feature = "demo")]
	pub fn preview_theme_maker(&mut self, tab: &str) {
		self.preview_settings("themes");
		self.extensions.preview_theme_maker(tab);
	}
	/// Fixture-only entry point for the native offline settings preview.
	pub fn preview_settings(&mut self, page: &str) {
		self.settings.open = true;
		// A label wins; keywords still reach pages that were merged or renamed ("activity").
		if let Some(page) = Page::ALL
			.into_iter()
			.find(|candidate| {
				candidate
					.label(Language::English)
					.to_lowercase()
					.contains(page)
			})
			.or_else(|| {
				Page::ALL
					.into_iter()
					.find(|candidate| candidate.matches(page, Language::English))
			}) {
			self.settings.page = page;
		}
	}
	pub(super) fn show_settings(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		commands: &mut Vec<client_core::Command>,
	) {
		self.settings_modal(ctx, state, commands, false);
	}

	fn settings_modal(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		commands: &mut Vec<client_core::Command>,
		signed_out: bool,
	) {
		let colors = design::palette_for(ctx);
		let size = ctx.content_rect().size() - egui::vec2(32.0, 40.0);
		let width = size.x.clamp(280.0, 1100.0);
		let height = size.y.clamp(240.0, 820.0);
		let wide = width >= 620.0;
		let was_capturing_keybind = self.keybind_capture.is_some();
		let modal = egui::Modal::new(egui::Id::unique("user-settings"))
			.backdrop_color(egui::Color32::from_black_alpha(180))
			.frame(
				egui::Frame::new()
					.fill(colors.chat.to_opaque())
					.corner_radius(crate::dialog::RADIUS)
					.shadow(ctx.style_of(ctx.theme()).visuals.window_shadow)
					.stroke(egui::Stroke::new(1.0, colors.border)),
			)
			.show(ctx, |ui| {
				ui.set_width(width);
				ui.set_height(height);
				if wide {
					egui::Panel::left("settings-navigation")
						.exact_size(232.0)
						.resizable(false)
						.frame(
							egui::Frame::new()
								.fill(colors.sidebar.to_opaque())
								.corner_radius(egui::CornerRadius {
									nw: crate::dialog::RADIUS,
									sw: crate::dialog::RADIUS,
									ne: 0,
									se: 0,
								})
								.inner_margin(egui::Margin {
									left: 12,
									right: 8,
									top: 20,
									bottom: 16,
								}),
						)
						.show(ui, |ui| self.settings_navigation(ui, state, signed_out));
				}
				egui::CentralPanel::default()
					.frame(egui::Frame::new().inner_margin(egui::Margin {
						left: if wide { 40 } else { 20 },
						right: 20,
						top: 24,
						bottom: 24,
					}))
					.show(ui, |ui| {
						let editing_theme =
							self.settings.page == Page::Themes && self.extensions.editing_theme();
						let heading = if editing_theme {
							self.language.text("theme-maker")
						} else {
							self.settings.page.label(self.language)
						};
						let description = if editing_theme {
							self.language.text("theme-maker-description")
						} else {
							self.settings.page.description(self.language)
						};
						ui.horizontal_top(|ui| {
							ui.vertical(|ui| {
								ui.spacing_mut().item_spacing.y = 2.0;
								ui.label(
									design::semibold(ui, &heading, 20.0).color(colors.text_strong),
								);
								ui.label(
									RichText::new(&description).size(13.0).color(colors.muted),
								);
							});
							ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
								if close_control(ui).clicked() {
									self.settings.open = false;
								}
							});
						});
						if !wide {
							ui.add_space(8.0);
							self.settings_search(ui, signed_out);
							crate::design::Select::from_id_salt("settings-page")
								.selected_text(self.settings.page.label(self.language))
								.width(ui.available_width())
								.show_ui(ui, |ui| {
									let query = self.settings.query.to_lowercase();
									for page in Page::ALL {
										if page.offered(signed_out)
											&& page.matches(&query, self.language)
										{
											ui.selectable_value(
												&mut self.settings.page,
												page,
												page.label(self.language),
											);
										}
									}
								});
						}
						ui.add_space(16.0);
						if self.settings.page == Page::Themes {
							if self.extensions.editing_theme() {
								self.extensions.theme_editor_toolbar(ui);
								ui.add_space(12.0);
							} else {
								let custom_css_label = if self.custom_css.is_any_active() {
									"Custom CSS ●"
								} else {
									"Custom CSS"
								};
								let selected = match self.settings.themes_tab {
									ThemesTab::Themes => 0,
									ThemesTab::CustomCss => 1,
								};
								if let Some(next) =
									design::segmented(ui, &["Themes", custom_css_label], selected)
								{
									self.settings.themes_tab = match next {
										1 => ThemesTab::CustomCss,
										_ => ThemesTab::Themes,
									};
								}
								ui.add_space(12.0);
							}
						}
						egui::ScrollArea::vertical()
							.id_salt((
								"settings-content",
								self.settings.page as u8,
								self.extensions.theme_editor_tab_key(),
								if self.settings.page == Page::Themes {
									self.settings.themes_tab as u8
								} else {
									0
								},
							))
							.auto_shrink([false, false])
							.show(ui, |ui| {
								crate::dialog::page_fade(
									ui,
									egui::Id::unique((
										"settings-content",
										self.settings.page as u8,
									)),
								);
								let scroll_padding = if self.settings.page == Page::Profile {
									8.0
								} else {
									0.0
								};
								ui.set_width((ui.available_width() - scroll_padding).min(720.0));
								ui.spacing_mut().item_spacing.y = 12.0;
								let query = self.settings.query.to_lowercase();
								if !Page::ALL.into_iter().any(|p| {
									p.offered(signed_out) && p.matches(&query, self.language)
								}) {
									ui.label(
										design::semibold(
											ui,
											self.language.text("no-settings-found"),
											16.0,
										)
										.color(colors.text_strong),
									);
									ui.weak(self.language.text("search-suggestion"));
									return;
								}
								match self.settings.page {
									Page::General => {
										self.general_settings(ui, state.demo, signed_out)
									}
									Page::LanguageTime => {
										self.language_time_settings(ui, state, commands, signed_out)
									}
									Page::Account => self.account_page(ui, state),
									Page::Profile => self.settings.editor.show(
										ui,
										state,
										&mut self.avatars,
										commands,
									),
									Page::Connections => {
										self.connections_settings(ui, state, commands)
									}
									Page::AuthorizedApps => {
										self.authorized_apps_settings(ui, state, commands)
									}
									Page::Devices => self.devices_settings(ui, state, commands),
									Page::Appearance => {
										self.appearance_settings(ui, state.demo, signed_out)
									}
									Page::Accessibility => self.accessibility_settings(ui),
									Page::Chat => self.chat_settings(ui, state.demo),
									Page::MessagingPermissions => {
										self.messaging_permissions_settings(ui, state, commands)
									}
									Page::Notifications => {
										self.notification_settings(ui, state.demo)
									}
									Page::Activity => self.activity_settings(ui, state),
									Page::StreamerMode => self.streamer_mode_settings(ui),
									Page::Voice => self.voice_settings_content(
										ui,
										state.demo,
										state.voice.active.is_some(),
										false,
									),
									Page::Storage => self.storage_page(ui, state),
									Page::Updates => self.update_settings(ui, state.demo),
									Page::Keybinds => crate::keybinds::show(
										ui,
										&mut self.keybinds,
										&mut self.keybind_capture,
										self.global_keybind_status,
									),
									Page::PowerModules => {
										let before = (*self.power_modules).clone();
										let mut next = before.clone();
										if crate::power_modules::show_settings_page(
											ui,
											&mut self.settings.power_modules,
											&mut next,
										) {
											next.sanitize();
											if *self.power_modules != next {
												self.apply_power_modules_from_settings(
													ui.ctx(),
													&before,
													next,
												);
											}
										}
										if std::mem::take(
											&mut self.settings.power_modules.open_message_logs,
										) {
											self.settings.open = false;
											self.message_logger_modal.open_all();
										}
									}
									Page::Extensions => {
										self.extensions.skip_link_confirmation =
											!self.reading_preferences.confirm_external_links;
										self.extensions.select_themes(false);
										self.extensions.settings(ui, state);
									}
									Page::Themes => {
										self.extensions.skip_link_confirmation =
											!self.reading_preferences.confirm_external_links;
										self.extensions.select_themes(true);
										if self.extensions.editing_theme()
											|| self.settings.themes_tab == ThemesTab::Themes
										{
											self.extensions.settings(ui, state);
										} else {
											self.custom_css.show(ui);
										}
									}
								}
								if state.demo {
									ui.add_space(20.0);
									design::hint(ui, &self.language.text("offline-preview"));
								}
								ui.add_space(24.0);
							});
					});
			});
		if modal.should_close() {
			self.settings.open = false;
		}
		if !was_capturing_keybind
			&& self.keybind_capture.is_none()
			&& ctx.input_mut(|input| {
				self.keybinds
					.chords(model::KeybindAction::CloseOverlay)
					.any(|chord| crate::keybinds::pressed_exact(input, chord))
			}) {
			self.settings.open = false;
		}
		if !self.settings.open {
			self.settings.messaging_permissions.requested = false;
			self.settings.connections.requested = false;
			self.settings.authorized_apps.requested = false;
			self.settings.devices.requested = false;
			self.keybind_capture = None;
		} else if !matches!(self.settings.page, Page::Keybinds | Page::Voice) {
			self.keybind_capture = None;
		}
	}

	fn settings_navigation(&mut self, ui: &mut egui::Ui, state: &State, signed_out: bool) {
		let colors = design::palette(ui);
		let language = self.language;
		egui::ScrollArea::vertical()
			.id_salt("settings-navigation-scroll")
			.auto_shrink([false, false])
			.show(ui, |ui| {
				ui.spacing_mut().item_spacing.y = 2.0;
				self.settings_search(ui, signed_out);
				ui.add_space(12.0);
				let query = self.settings.query.to_lowercase();
				for (heading, pages) in Page::SECTIONS {
					let visible: Vec<Page> = pages
						.iter()
						.copied()
						.filter(|page| page.offered(signed_out) && page.matches(&query, language))
						.collect();
					if visible.is_empty() {
						continue;
					}
					ui.add_space(6.0);
					ui.add(egui::Label::new(design::eyebrow(
						ui,
						language.text(heading),
						colors.muted,
					)));
					ui.add_space(2.0);
					for page in visible {
						if nav_item(ui, &page.label(language), self.settings.page == page).clicked()
						{
							if self.settings.page != page {
								match page {
									Page::MessagingPermissions => {
										self.settings.messaging_permissions.requested = false;
									}
									Page::Connections => {
										self.settings.connections.requested = false;
									}
									Page::AuthorizedApps => {
										self.settings.authorized_apps.requested = false;
									}
									Page::Devices => {
										self.settings.devices.requested = false;
									}
									_ => {}
								}
							}
							self.settings.page = page;
						}
						if page == Page::MessagingPermissions && self.settings.page == page {
							ui.indent("messaging-permission-sections", |ui| {
								for tab in crate::messaging_permissions::Tab::ALL {
									if nav_item(
										ui,
										tab.label(),
										self.settings.messaging_permissions.active == tab,
									)
									.clicked()
									{
										self.settings.messaging_permissions.jump = Some(tab);
										self.settings.messaging_permissions.active = tab;
									}
								}
							});
						}
						if page == Page::Notifications && self.settings.page == page {
							ui.indent("notification-sections", |ui| {
								for tab in crate::notification_settings::Tab::ALL {
									if nav_item(
										ui,
										tab.label(),
										self.settings.notifications.active == tab,
									)
									.clicked()
									{
										self.settings.notifications.jump = Some(tab);
										self.settings.notifications.active = tab;
									}
								}
							});
						}
					}
				}
				ui.add_space(8.0);
				ui.separator();
				ui.add_space(4.0);
				if !signed_out {
					self.settings_logout(ui, state.demo);
				}
				ui.add_space(12.0);
				ui.label(
					RichText::new(format!("MashCord {}", self.build.version))
						.size(12.0)
						.color(colors.muted),
				);
				ui.label(
					RichText::new(language.text("unofficial"))
						.size(11.0)
						.color(colors.muted),
				);
			});
	}

	fn settings_search(&mut self, ui: &mut egui::Ui, signed_out: bool) {
		let colors = design::palette(ui);
		let language = self.language;
		egui::Frame::new()
			.fill(colors.raised)
			.corner_radius(6)
			.inner_margin(egui::Margin::symmetric(8, 4))
			.show(ui, |ui| {
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 6.0;
					let response = ui.add(
						egui::TextEdit::singleline(&mut self.settings.query)
							.align(egui::Align2::LEFT_CENTER)
							.hint_text(language.text("search"))
							.char_limit(64)
							.frame(egui::Frame::NONE)
							.desired_width(ui.available_width() - 24.0),
					);
					icons::inline(ui, icons::Icon::Search, 16.0, colors.muted);
					if response.changed() {
						let query = self.settings.query.to_lowercase();
						if !self.settings.page.matches(&query, language)
							&& let Some(page) = Page::ALL
								.into_iter()
								.find(|p| p.offered(signed_out) && p.matches(&query, language))
						{
							self.settings.page = page;
						}
					}
				});
			});
	}

	fn settings_logout(&mut self, ui: &mut egui::Ui, demo: bool) {
		let colors = design::palette(ui);
		let label = self
			.language
			.text(if demo { "exit-preview" } else { "log-out" });
		let (rect, response) =
			ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
		response
			.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label));
		if response.hovered() || response.has_focus() {
			ui.painter().rect_filled(rect, 4, colors.hover);
		}
		ui.painter().text(
			egui::pos2(rect.left() + 10.0, rect.center().y),
			egui::Align2::LEFT_CENTER,
			&label,
			egui::FontId::new(15.0, design::medium_family(ui.ctx())),
			colors.danger,
		);
		icons::paint(
			ui.painter(),
			icons::Icon::External,
			egui::Rect::from_center_size(
				egui::pos2(rect.right() - 18.0, rect.center().y),
				egui::Vec2::splat(16.0),
			),
			colors.danger,
		);
		if response.clicked() {
			self.logout_requested = true;
			self.settings.open = false;
		}
	}

	fn account_page(&mut self, ui: &mut egui::Ui, state: &State) {
		let colors = design::palette(ui);
		let name = state
			.user
			.as_ref()
			.map_or("Your account", |u| u.name.as_str())
			.to_owned();
		egui::Frame::new()
			.fill(colors.raised)
			.stroke(egui::Stroke::new(1.0, colors.border))
			.corner_radius(8)
			.show(ui, |ui| {
				ui.set_width(ui.available_width());
				ui.spacing_mut().item_spacing.y = 0.0;
				let (banner, _) = ui.allocate_exact_size(
					egui::vec2(ui.available_width(), 96.0),
					egui::Sense::hover(),
				);
				ui.painter().rect_filled(
					banner,
					egui::CornerRadius {
						nw: 8,
						ne: 8,
						sw: 0,
						se: 0,
					},
					colors.accent,
				);
				egui::Frame::new()
					.inner_margin(egui::Margin {
						left: 16,
						right: 16,
						top: 12,
						bottom: 16,
					})
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						let streamer_mode = crate::privacy_tools::streamer_hide_personal(ui.ctx());
						let shown_name = if streamer_mode {
							crate::privacy_tools::mask_sensitive_hint(&name)
						} else {
							name.as_str()
						};
						let shown_security = if streamer_mode {
							"Hidden in Streamer Mode"
						} else {
							"Managed in Discord"
						};
						ui.horizontal(|ui| {
							ui.add_space(96.0);
							ui.vertical(|ui| {
								ui.spacing_mut().item_spacing.y = 2.0;
								ui.add(
									egui::Label::new(
										design::semibold(ui, shown_name, 20.0)
											.color(colors.text_strong),
									)
									.truncate(),
								);
								ui.label(
									RichText::new(if streamer_mode {
										"Personal details hidden in Streamer Mode".to_owned()
									} else {
										crate::i18n::translate_if_key(if state.demo {
											"settings-account-page-offline-preview-synthetic-account"
										} else {
											"settings-account-page-signed-in-with-your-discord-account"
										})
									})
									.size(13.0)
									.color(colors.muted),
								);
							});
						});
						ui.add_space(16.0);
						egui::Frame::new()
							.fill(colors.chat)
							.corner_radius(8)
							.inner_margin(egui::Margin::symmetric(16, 12))
							.show(ui, |ui| {
								ui.set_width(ui.available_width());
								ui.spacing_mut().item_spacing.y = 10.0;
								account_row(ui, "settings-account-page-display-name", shown_name);
								ui.separator();
								account_row(
									ui,
									"settings-account-page-email-password-and-security",
									shown_security,
								);
							});
						ui.add_space(12.0);
						ui.horizontal(|ui| {
							ui.with_layout(
								egui::Layout::right_to_left(egui::Align::Center),
								|ui| {
									if design::button(
										ui,
										&crate::i18n::translate(
											"settings-account-page-edit-profile",
										),
										design::ButtonKind::Outline,
									)
									.clicked()
									{
										self.settings.page = Page::Profile;
									}
								},
							);
						});
					});
				// Avatar overlapping the banner edge, ringed by the card surface.
				let avatar = egui::Rect::from_min_size(
					banner.left_bottom() + egui::vec2(16.0, -40.0),
					egui::Vec2::splat(80.0),
				);
				ui.painter()
					.circle_filled(avatar.center(), 44.0, colors.raised);
				ui.scope_builder(egui::UiBuilder::new().max_rect(avatar), |ui| {
					if let Some(user) = &state.user {
						self.avatars.with_avatar_animation(true, |avatars| {
							avatars.show(ui, user, 80.0, state.demo)
						});
					} else {
						design::avatar(ui, &name, 80.0);
					}
				});
			});
		let label = if state.demo {
			"Exit preview"
		} else {
			"Log out"
		};
		design::group(
			ui,
			&crate::i18n::translate("settings-account-page-session"),
			|ui| {
				if design::row(
					ui,
					label,
					Some(if state.demo {
						"settings-account-page-closes-the-offline-fixture-nothing-is-stored-for-the-preview"
					} else {
						"settings-account-page-removes-the-saved-login-and-clears-this-account-s-local"
					}),
					|ui| design::button(ui, label, design::ButtonKind::Danger),
				)
				.clicked()
				{
					self.logout_requested = true;
					self.settings.open = false;
				}
			},
		);
	}

	fn language_time_settings(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<client_core::Command>,
		signed_out: bool,
	) {
		let language = self.language;
		let previous_language = self.language;
		let previous_sync = self.sync_locale;
		let title = language.text("language-group");
		design::group(ui, &title, |ui| {
			let label = language.text("language-label");
			let description = language.text("language-description");
			design::row(ui, &label, Some(&description), |ui| {
				crate::design::Select::from_id_salt("display-language")
					.selected_text(self.language.name(language))
					.width(ui.available_width().min(220.0))
					.show_ui(ui, |ui| {
						for candidate in Language::ALL {
							ui.selectable_value(
								&mut self.language,
								candidate,
								candidate.name(language),
							);
						}
					});
			});
			if !signed_out {
				design::card_divider(ui);
				design::switch(
					ui,
					"language-sync-discord",
					Some("language-sync-discord-description"),
					&mut self.sync_locale,
				);
				if state.user_settings.locale.saving {
					design::hint(ui, &language.text("language-sync-saving"));
				} else if let Some(error) = state.user_settings.locale.error {
					design::notice(ui, design::Level::Error, error);
				} else if self.sync_locale
					&& let Some(synced) = state.user_settings.locale.last_synced.as_deref()
				{
					design::hint(
						ui,
						&crate::i18n::translate_args("language-sync-synced", &[("locale", synced)]),
					);
				}
			}
		});
		if !signed_out && self.sync_locale && (self.language != previous_language || !previous_sync)
		{
			let tag = self.language.resolved().preference().unwrap_or("en-US");
			if state.user_settings.locale.last_synced.as_deref() != Some(tag)
				&& let Some(command) = state.sync_account_locale(tag.to_owned())
			{
				commands.push(command);
			}
		}
		let title = language.text("time-format-group");
		design::group(ui, &title, |ui| {
			for (format, key) in [
				(model::TimeFormat::Auto, "time-format-auto"),
				(model::TimeFormat::TwelveHour, "time-format-12-hour"),
				(model::TimeFormat::TwentyFourHour, "time-format-24-hour"),
			] {
				if design::radio_row(ui, self.time_format == format, &language.text(key), None)
					.clicked()
				{
					self.time_format = format;
				}
			}
		});
		let format = (self.time_format, self.language);
		if self.settings.language_time_format != Some(format) {
			crate::local_time::set_format(self.time_format, self.language);
			self.settings.language_time_format = Some(format);
		}
	}

	/// Open at login and start minimised; shared by Settings > General and setup.
	pub(crate) fn startup_switches(&mut self, ui: &mut egui::Ui) {
		let language = self.language;
		ui.add_enabled_ui(self.startup_available && !self.startup_busy, |ui| {
			let label = language.text("general-open-at-startup");
			let description = language.text("general-open-at-startup-description");
			design::switch(ui, &label, Some(&description), &mut self.startup_enabled);
			design::card_divider(ui);
			ui.add_enabled_ui(self.startup_enabled, |ui| {
				let label = language.text("general-start-minimized");
				let description = language.text("general-start-minimized-description");
				design::switch(ui, &label, Some(&description), &mut self.startup_minimized);
			});
		});
		if !self.startup_available {
			design::hint(ui, &language.text("general-startup-unavailable"));
		} else if !self.startup_status.is_empty() {
			design::hint(ui, self.startup_status);
		}
	}

	/// Title bar and tray switches; shared by Settings > General and setup.
	pub(crate) fn window_switches(&mut self, ui: &mut egui::Ui) {
		let language = self.language;
		#[cfg(target_os = "linux")]
		{
			// Hiding every decoration and drawing MashCord's own bar contradict each other:
			// whichever switch was just turned on wins. The "no title bar" switch is at the
			// bottom of this group, since it is only for tiling window managers.
			let label = language.text("general-custom-title-bar");
			let description = language.text("general-custom-title-bar-description");
			if design::switch(ui, &label, Some(&description), &mut self.custom_title_bar).changed()
				&& self.custom_title_bar
			{
				self.hide_window_decorations = false;
			}
			design::card_divider(ui);
		}
		#[cfg(any(target_os = "windows", target_os = "macos"))]
		{
			let label = language.text("general-hide-title-bar");
			let description = language.text("general-hide-title-bar-description");
			design::switch(ui, &label, Some(&description), &mut self.hide_title_bar);
			design::card_divider(ui);
		}
		ui.add_enabled_ui(self.tray_available, |ui| {
			let label = language.text(if cfg!(target_os = "macos") {
				"general-keep-menu-bar"
			} else {
				"general-keep-system-tray"
			});
			let description = language.text(if cfg!(target_os = "macos") {
				"general-menu-bar-description"
			} else if cfg!(target_os = "linux") {
				"general-linux-tray-description"
			} else {
				"general-windows-tray-description"
			});
			design::switch(ui, &label, Some(&description), &mut self.minimize_to_tray);
		});
		if !self.tray_available {
			design::hint(ui, &language.text("general-tray-unavailable"));
		} else if !self.tray_status.is_empty() {
			design::hint(ui, self.tray_status);
		}
		#[cfg(target_os = "linux")]
		{
			design::card_divider(ui);
			let label = language.text("general-hide-decorations");
			let description = language.text("general-hide-decorations-description");
			if design::switch(
				ui,
				&label,
				Some(&description),
				&mut self.hide_window_decorations,
			)
			.changed() && self.hide_window_decorations
			{
				self.custom_title_bar = false;
			}
		}
	}

	fn general_settings(&mut self, ui: &mut egui::Ui, _demo: bool, signed_out: bool) {
		let language = self.language;
		let title = language.text("general-startup");
		design::group(ui, &title, |ui| self.startup_switches(ui));
		let title = language.text("general-window");
		design::group(ui, &title, |ui| self.window_switches(ui));
		let title = language.text("general-graphics");
		design::group(ui, &title, |ui| {
			let restart = language.text("general-gpu-restart");
			let detail = if self.gpu_adapter.is_empty() {
				restart
			} else {
				format!(
					"{} {}. {}",
					language.text("general-gpu-current-prefix"),
					self.gpu_adapter,
					restart
				)
			};
			let label = language.text("general-render-with");
			design::row(ui, &label, Some(&detail), |ui| {
				crate::design::Select::from_id_salt("gpu-preference")
					.selected_text(gpu_label(language, self.gpu_preference))
					.width(ui.available_width().min(220.0))
					.show_ui(ui, |ui| {
						for preference in model::GpuPreference::ALL {
							ui.selectable_value(
								&mut self.gpu_preference,
								preference,
								gpu_label(language, preference),
							)
							.on_hover_text(gpu_description(language, preference));
						}
					});
			});
			design::card_divider(ui);
			let label = language.text("general-graphics-api");
			let description = language.text(if self.graphics_api_env_override {
				"general-graphics-api-env-override"
			} else {
				"general-graphics-api-description"
			});
			design::row(ui, &label, Some(&description), |ui| {
				ui.add_enabled_ui(!self.graphics_api_env_override, |ui| {
					crate::design::Select::from_id_salt("graphics-api")
						.selected_text(graphics_api_label(language, self.graphics_api))
						.width(ui.available_width().min(220.0))
						.show_ui(ui, |ui| {
							for api in std::iter::once(model::GraphicsApi::Automatic).chain(
								self.available_graphics_apis
									.iter()
									.copied()
									.filter(|api| *api != model::GraphicsApi::Automatic),
							) {
								ui.selectable_value(
									&mut self.graphics_api,
									api,
									graphics_api_label(language, api),
								);
							}
						});
				});
			});
			design::card_divider(ui);
			let label = language.text("general-steady-refresh-rate");
			let description = language.text("general-steady-refresh-rate-description");
			design::switch(
				ui,
				&label,
				Some(&description),
				&mut self.steady_refresh_rate,
			);
		});
		design::group(ui, "Advanced", |ui| {
			let mut dev_mode = self
				.power_modules
				.is_enabled(model::PowerModuleId::DeveloperMode);
			if design::switch(
				ui,
				"Developer Mode",
				Some(
					"Show Copy ID actions in user, channel, server, thread, and message context menus.",
				),
				&mut dev_mode,
			)
			.changed()
			{
				self.set_power_module_enabled(model::PowerModuleId::DeveloperMode, dev_mode);
				self.sync_power_modules_runtime(ui.ctx());
			}
		});
		// The setup walkthrough runs inside the signed-in app.
		if !signed_out {
			design::card(ui, |ui| {
				design::row(
					ui,
					"setup-run-again",
					Some("setup-run-again-description"),
					|ui| {
						if design::button(ui, "setup-run-again-action", design::ButtonKind::Outline)
							.clicked()
						{
							self.preview_setup(0);
							self.settings.open = false;
						}
					},
				);
			});
		}
	}

	fn appearance_settings(&mut self, ui: &mut egui::Ui, demo: bool, signed_out: bool) {
		let colors = design::palette(ui);
		ui.add_space(4.0);
		ui.label(design::eyebrow(
			ui,
			crate::i18n::translate("settings-appearance-settings-theme"),
			colors.muted,
		));
		theme_preference_cards(ui);
		self.colour_preset_settings(ui);
		self.custom_font.show(ui);
		design::group(
			ui,
			&crate::i18n::translate("settings-appearance-settings-accent"),
			|ui| {
				self.primary_color_row(ui);
			},
		);
		design::group(
			ui,
			&crate::i18n::translate("settings-appearance-settings-window-effects"),
			|ui| {
				design::switch(
					ui,
					"settings-appearance-settings-transparency-blur",
					Some(
						"settings-appearance-settings-restart-mashcord-after-changing-this-themes-can-customize-effects-while",
					),
					&mut self.transparency_blur,
				);
				if self.transparency_blur {
					design::card_divider(ui);
					design::slider_row(
						ui,
						"settings-appearance-settings-transparency",
						None,
						&mut self.transparency,
						0..=100,
						"%",
					);
					ui.add_space(8.0);
					design::blur_control(
						ui,
						"settings-appearance-settings-blur",
						"settings-appearance-settings-the-system-applies-its-standard-blur-strength",
						&mut self.blur,
					);
				}
			},
		);
		self.cosmetic_settings(ui);
		self.layout_settings(ui, demo);
		if !signed_out {
			design::group(ui, &self.language.text("page-accessibility"), |ui| {
				if design::row(
					ui,
					"page-accessibility",
					Some("accessibility-appearance-jump-description"),
					|ui| {
						design::button(
							ui,
							&self.language.text("accessibility-appearance-jump-open"),
							design::ButtonKind::Outline,
						)
					},
				)
				.clicked()
				{
					self.settings.page = Page::Accessibility;
					self.settings.query.clear();
				}
			});
		}
	}

	/// Primary colour picker with its reset; shared by Settings > Appearance and setup.
	pub(crate) fn primary_color_row(&mut self, ui: &mut egui::Ui) {
		let themed_accent = design::theme_sets_accent(ui.visuals().dark_mode);
		design::row(
			ui,
			"settings-appearance-settings-primary-color",
			Some(if themed_accent {
				"settings-appearance-settings-the-active-theme-brings-its-own-accent-it-takes-over"
			} else {
				"settings-appearance-settings-used-for-buttons-selection-and-message-highlights"
			}),
			|ui| {
				ui.add_enabled_ui(!themed_accent, |ui| {
					if self.primary_color.is_some()
						&& design::text_action(
							ui,
							&crate::i18n::translate("settings-appearance-settings-reset"),
						)
						.clicked()
					{
						self.primary_color = None;
					}
					let mut color = self.primary_color.unwrap_or(design::DEFAULT_PRIMARY_COLOR);
					if design::color_edit(ui, &mut color)
						.on_hover_text(crate::i18n::translate(
							"settings-appearance-settings-choose-primary-color",
						))
						.changed()
					{
						self.primary_color = Some(color);
					}
				});
			},
		);
	}

	/// Device-local switches for profile cosmetics. Hidden ones are neither drawn nor loaded.
	fn cosmetic_settings(&mut self, ui: &mut egui::Ui) {
		design::group(ui, &crate::i18n::translate("settings-cosmetics"), |ui| {
			cosmetic_switches(ui, &mut self.cosmetics, true);
			design::card_divider(ui);
			design::hint(
				ui,
				&crate::i18n::translate("settings-cosmetics-hidden-are-not-downloaded"),
			);
		});
	}

	/// Shows device-local reading, composer and channel-list preferences.
	fn chat_settings(&mut self, ui: &mut egui::Ui, demo: bool) {
		self.chat_reading_settings(ui, demo);
		design::group(ui, &crate::i18n::translate("settings-chat-box"), |ui| {
			design::switch(
				ui,
				"settings-convert-emoticons",
				Some("settings-convert-emoticons-description"),
				&mut self.convert_emoticons,
			);
		});
		design::group(
			ui,
			&crate::i18n::translate("settings-chat-settings-channel-list"),
			|ui| {
				design::switch(
					ui,
					"settings-chat-settings-show-hidden-channels",
					Some("settings-chat-settings-show-channels-you-cannot-currently-access"),
					&mut self.show_hidden_channels,
				);
				design::switch(
					ui,
					"settings-preload-on-hover",
					Some("settings-preload-on-hover-description"),
					&mut self.preload_on_hover,
				);
			},
		);
		design::group(
			ui,
			&crate::i18n::translate("settings-chat-settings-emoji"),
			|ui| {
				let mut suggest = !self.hide_nitro_emojis;
				design::switch(
					ui,
					"settings-chat-settings-suggest-nitro-emojis",
					Some("settings-chat-settings-suggest-nitro-emojis-description"),
					&mut suggest,
				);
				self.hide_nitro_emojis = !suggest;
			},
		);
	}

	/// Built-in presets plus enabled community themes, one swatch each, followed by the compact
	/// Nitro-style multi-stop custom gradient editor.
	pub(crate) fn colour_preset_settings(&mut self, ui: &mut egui::Ui) {
		let current = design::variant();
		let custom_stops = design::custom_gradient_stops(&self.custom_gradient);
		let custom_angle = self.custom_gradient.angle_deg;
		let mut presets: Vec<_> = design::Variant::ALL
			.into_iter()
			.map(|variant| {
				(
					Some(variant),
					None,
					variant.label().to_owned(),
					design::builtin_colors(ui.visuals().dark_mode, variant),
				)
			})
			.collect();
		presets.extend(self.extensions.entries.iter().filter_map(|entry| {
			if !entry.enabled || entry.manifest.kind != extensions::ExtensionKind::Theme {
				return None;
			}
			Some((
				None,
				Some(entry.manifest.id.clone()),
				entry.manifest.name.clone(),
				design::theme_preview_palette(ui, entry.theme_preview.as_ref()?),
			))
		}));
		design::group(
			ui,
			&crate::i18n::translate("settings-colour-preset-settings-colour-preset"),
			|ui| {
				ui.horizontal_wrapped(|ui| {
					ui.spacing_mut().item_spacing = egui::vec2(12.0, 10.0);
					for (variant, id, label, swatch) in presets {
						let selected = if let Some(active) = &self.extensions.active_theme {
							id.as_ref() == Some(active)
						} else {
							variant == Some(current)
						};
						let custom = (variant == Some(design::Variant::CustomGradient))
							.then_some((custom_stops.as_slice(), custom_angle));
						let response = preset_swatch(ui, &label, &swatch, custom, selected);
						if response.on_hover_text(&label).clicked()
							&& !selected && !self.extensions.busy
						{
							if let Some(variant) = variant {
								design::set_variant(variant);
								design::apply(ui.ctx());
								self.theme_variant_changed = Some(variant);
							}
							self.extensions
								.queue(ui.ctx(), crate::ExtensionRequest::SelectTheme { id });
						}
					}
				});
				design::card_divider(ui);
				self.custom_gradient_editor(ui, current);
			},
		);
	}

	fn custom_gradient_editor(&mut self, ui: &mut egui::Ui, current: design::Variant) {
		let active =
			self.extensions.active_theme.is_none() && current == design::Variant::CustomGradient;
		let colors = design::palette(ui);
		let mut gradient = self.custom_gradient.clamped();
		let mut changed = false;
		if !active {
			design::row(
				ui,
				"Custom Gradient",
				Some("Create a 2–5 stop Nitro-style backdrop gradient with angle and blend."),
				|ui| {
					let (bar, _) =
						ui.allocate_exact_size(egui::vec2(84.0, 20.0), egui::Sense::hover());
					let stops = design::custom_gradient_stops(&gradient);
					design::paint_gradient_mesh(ui.painter(), bar, &stops, gradient.angle_deg);
					ui.painter().rect_stroke(
						bar,
						4,
						egui::Stroke::new(1.0, colors.border),
						egui::StrokeKind::Inside,
					);
					if design::button(ui, "Customize", design::ButtonKind::Outline).clicked()
						&& !self.extensions.busy
					{
						design::set_variant(design::Variant::CustomGradient);
						design::apply(ui.ctx());
						self.theme_variant_changed = Some(design::Variant::CustomGradient);
						self.extensions
							.queue(ui.ctx(), crate::ExtensionRequest::SelectTheme { id: None });
					}
				},
			);
			return;
		}
		ui.horizontal(|ui| {
			ui.label(design::medium(ui, "Custom Gradient", 15.0).color(colors.text_strong));
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				if gradient != design::CustomGradient::default()
					&& design::text_action(ui, "Reset").clicked()
				{
					gradient = design::CustomGradient::default();
					changed = true;
				}
				if gradient.stops.len() < design::CustomGradient::MAX_STOPS
					&& design::text_action(ui, "+ Add stop").clicked()
				{
					let next = gradient
						.stops
						.last()
						.copied()
						.unwrap_or(design::DEFAULT_PRIMARY_COLOR);
					gradient.stops.push(next);
					changed = true;
				}
			});
		});
		ui.add_space(6.0);
		let (preview_rect, _) =
			ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
		let stops = design::custom_gradient_stops(&gradient);
		design::paint_gradient_mesh(ui.painter(), preview_rect, &stops, gradient.angle_deg);
		ui.painter().rect_stroke(
			preview_rect,
			6,
			egui::Stroke::new(1.0, colors.border),
			egui::StrokeKind::Inside,
		);
		ui.add_space(8.0);
		let mut remove_index = None;
		let can_remove = gradient.stops.len() > design::CustomGradient::MIN_STOPS;
		ui.horizontal_wrapped(|ui| {
			ui.spacing_mut().item_spacing = egui::vec2(10.0, 6.0);
			for (index, stop) in gradient.stops.iter_mut().enumerate() {
				ui.push_id(("custom-gradient-stop", index), |ui| {
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 4.0;
						if design::color_edit(ui, stop).changed() {
							changed = true;
						}
						if can_remove
							&& ui
								.small_button("×")
								.on_hover_text("Remove colour stop")
								.clicked()
						{
							remove_index = Some(index);
						}
					});
				});
			}
		});
		if let Some(index) = remove_index {
			gradient.stops.remove(index);
			changed = true;
		}
		ui.add_space(8.0);
		if design::slider_row(ui, "Angle", None, &mut gradient.angle_deg, 0..=360, "°").changed() {
			changed = true;
		}
		ui.add_space(6.0);
		if design::slider_row(ui, "Blend", None, &mut gradient.blend, 0..=100, "%").changed() {
			changed = true;
		}
		if changed {
			let clamped = gradient.clamped();
			self.custom_gradient = clamped.clone();
			design::set_custom_gradient(clamped);
			design::apply(ui.ctx());
		}
	}

	fn activity_settings(&mut self, ui: &mut egui::Ui, state: &State) {
		design::card(ui, |ui| {
			design::switch(
				ui,
				"settings-activity-settings-share-game-activity",
				Some(
					"settings-activity-settings-detect-running-games-and-ask-discord-to-share-them-as",
				),
				&mut self.share_game_activity,
			);
			design::card_divider(ui);
			let playing = self.own_game.is_some() || self.running_game.is_some();
			let action = if self.share_game_activity && state.gateway_connected && !state.demo {
				if self.discord_activity_sharing == Some(false) {
					Some(("settings-activity-enable-on-discord", true))
				} else if self.discord_activity_sharing_retry {
					Some(("settings-activity-check-again", false))
				} else {
					None
				}
			} else {
				None
			};
			// The game itself is shown under Current Game; this row is about sharing it.
			let title = if !self.share_game_activity {
				"settings-activity-sharing-is-off"
			} else if playing {
				"settings-activity-sharing-your-game"
			} else {
				"settings-activity-looking"
			};
			let detail = if state.demo {
				"settings-activity-demo-detail"
			} else {
				self.game_activity_status
			};
			design::row(ui, title, (!detail.is_empty()).then_some(detail), |ui| {
				if let Some((label, enable)) = action {
					ui.add_enabled_ui(!self.discord_activity_sharing_busy, |ui| {
						if design::button(ui, label, design::ButtonKind::Outline).clicked() {
							self.discord_activity_sharing_request = Some(enable);
						}
					});
				}
			});
		});
		ui.add_space(24.0);
		self.registered_games_settings(ui, state.demo);
	}

	fn storage_page(&mut self, ui: &mut egui::Ui, state: &State) {
		design::group(
			ui,
			&crate::i18n::translate("settings-storage-page-local-storage"),
			|ui| {
				design::row(
					ui,
					"settings-storage-page-clear-cache",
					Some(
						"settings-storage-page-removes-cached-messages-and-media-drafts-and-your-login-stay",
					),
					|ui| {
						ui.add_enabled_ui(!state.demo, |ui| {
							if design::button(
								ui,
								&crate::i18n::translate("settings-storage-page-clear-cache"),
								design::ButtonKind::Outline,
							)
							.clicked()
							{
								self.clear_cache_requested = true;
							}
						});
					},
				);
				if !state.demo && !self.storage_status.is_empty() {
					design::hint(ui, self.storage_status);
				}
				design::card_divider(ui);
				design::hint(
					ui,
					&crate::i18n::translate(
						"settings-storage-page-messages-and-drafts-are-cached-on-this-device-inside-bounded",
					),
				);
			},
		);
		self.image_cache_settings(ui, state.demo);
		design::group(
			ui,
			&crate::i18n::translate("settings-storage-page-your-privacy"),
			|ui| {
				design::hint(
					ui,
					&crate::i18n::translate(
						"settings-storage-page-mashcord-does-not-collect-telemetry-or-upload-diagnostics-discord-retains",
					),
				);
			},
		);
	}
}

impl MessagingUi {
	/// Disk budgets for downloaded images, their measured use, and per-cache removal.
	fn image_cache_settings(&mut self, ui: &mut egui::Ui, demo: bool) {
		let usage = self.image_cache_usage;
		let detail = |description: &str, partition: model::CachePartition, limit: u32| {
			let used = match usage {
				Some(usage) => crate::i18n::translate_args(
					"settings-image-cache-usage",
					&[
						(
							"used",
							&crate::attachments::format_size(usage[partition as usize].bytes),
						),
						("limit", &cache_size_label(limit)),
					],
				),
				None => crate::i18n::translate("settings-image-cache-usage-unavailable"),
			};
			format!("{} {used}", crate::i18n::translate(description))
		};
		let media = detail(
			"settings-image-cache-media-description",
			model::CachePartition::Media,
			self.image_cache.media_mib,
		);
		let artwork = detail(
			"settings-image-cache-artwork-description",
			model::CachePartition::Artwork,
			self.image_cache.artwork_mib,
		);
		let mut clear = None;
		let cache = &mut self.image_cache;
		design::group(ui, &crate::i18n::translate("settings-image-cache"), |ui| {
			for (index, (title, detail, partition, value, presets)) in [
				(
					"settings-image-cache-media",
					&media,
					model::CachePartition::Media,
					&mut cache.media_mib,
					&model::MEDIA_CACHE_MIB[..],
				),
				(
					"settings-image-cache-artwork",
					&artwork,
					model::CachePartition::Artwork,
					&mut cache.artwork_mib,
					&model::ARTWORK_CACHE_MIB[..],
				),
			]
			.into_iter()
			.enumerate()
			{
				if index > 0 {
					design::card_divider(ui);
				}
				design::row(ui, title, Some(detail), |ui| {
					preset_combo(ui, title, value, presets, |mib| cache_size_label(*mib));
					ui.add_enabled_ui(!demo, |ui| {
						if design::text_action(
							ui,
							&crate::i18n::translate("settings-image-cache-clear"),
						)
						.on_hover_text(crate::i18n::translate(
							"settings-image-cache-clear-description",
						))
						.clicked()
						{
							clear = Some(partition);
						}
					});
				});
			}
			design::card_divider(ui);
			design::row(
				ui,
				"settings-image-cache-retention",
				Some("settings-image-cache-retention-description"),
				|ui| {
					preset_combo(
						ui,
						"settings-image-cache-retention",
						&mut cache.retention_days,
						&model::CACHE_RETENTION_DAYS,
						|days| {
							crate::i18n::translate_count(
								"settings-image-cache-days",
								usize::from(*days),
								&[],
							)
						},
					);
				},
			);
		});
		if clear.is_some() {
			self.clear_image_cache = clear;
		}
	}
}

/// Compact picker for one bounded preset list.
fn preset_combo<T: Copy + PartialEq>(
	ui: &mut egui::Ui,
	id: &str,
	value: &mut T,
	presets: &[T],
	label: impl Fn(&T) -> String,
) {
	crate::design::Select::from_id_salt(id)
		.selected_text(label(value))
		.width(ui.available_width().min(120.0))
		.show_ui(ui, |ui| {
			for preset in presets {
				ui.selectable_value(value, *preset, label(preset));
			}
		});
}

fn cache_size_label(mib: u32) -> String {
	if mib >= 1024 && mib.is_multiple_of(1024) {
		format!("{} GB", mib / 1024)
	} else {
		format!("{mib} MB")
	}
}

fn account_row(ui: &mut egui::Ui, label: &str, value: &str) {
	let label = crate::i18n::translate_if_key(label);
	let colors = design::palette(ui);
	ui.horizontal(|ui| {
		ui.vertical(|ui| {
			ui.set_width((ui.available_width() - 160.0).max(100.0));
			ui.spacing_mut().item_spacing.y = 2.0;
			ui.label(design::eyebrow(ui, label, colors.muted));
			ui.add(
				egui::Label::new(RichText::new(value).size(15.0).color(colors.text_strong))
					.truncate(),
			);
		});
	});
}

/// Sidebar entry in the settings modal; the selected page uses the strong surface and text.
pub(super) fn nav_item(ui: &mut egui::Ui, label: &str, selected: bool) -> egui::Response {
	let label = crate::i18n::translate_if_key(label);
	let colors = design::palette(ui);
	let (rect, response) = ui.allocate_exact_size(
		egui::vec2(ui.available_width(), design::density_row_height(34.0)),
		egui::Sense::click(),
	);
	response.widget_info(|| {
		egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, &label)
	});
	let hot = response.hovered() || response.has_focus();
	// Hover and selection ease in instead of snapping; idle rows cost no repaint.
	let time = ui.style().animation_time;
	let lit = ui
		.ctx()
		.animate_bool_with_time(response.id.with("nav-hover"), hot, time);
	let chosen =
		ui.ctx()
			.animate_bool_with_time(response.id.with("nav-selected"), selected, time * 1.5);
	if chosen > 0.0 || lit > 0.0 {
		let fill = colors
			.hover
			.gamma_multiply(lit.max(chosen))
			.lerp_to_gamma(colors.selected, chosen);
		ui.painter().rect_filled(rect, 8, fill);
	}
	if chosen > 0.0 {
		// Discord marks the open page with an accent rail at the left edge.
		let height = 16.0 * egui::emath::easing::cubic_out(chosen);
		ui.painter().rect_filled(
			egui::Rect::from_min_size(
				egui::pos2(rect.left(), rect.center().y - height * 0.5),
				egui::vec2(3.0, height),
			),
			2,
			colors.accent,
		);
	}
	if response.has_focus() {
		ui.painter().rect_stroke(
			rect.shrink(1.0),
			8,
			egui::Stroke::new(1.0, colors.accent),
			egui::StrokeKind::Inside,
		);
	}
	let color = if selected {
		colors.text_strong
	} else if hot {
		colors.text
	} else {
		colors.muted
	};
	// Long localized page names elide inside the row; hovering shows the full name.
	let mut job = egui::text::LayoutJob::simple_singleline(
		label.clone(),
		egui::FontId::new(15.0, design::medium_family(ui.ctx())),
		color,
	);
	job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - 24.0);
	let galley = ui.painter().layout_job(job);
	let elided = galley.elided;
	ui.painter().galley(
		egui::pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0),
		galley,
		color,
	);
	if elided {
		response.on_hover_text(label)
	} else {
		response
	}
}

/// Discord's round close button with the "ESC" hint underneath.
pub(super) fn close_control(ui: &mut egui::Ui) -> egui::Response {
	let colors = design::palette(ui);
	let (rect, response) = ui.allocate_exact_size(egui::vec2(40.0, 56.0), egui::Sense::click());
	response.widget_info(|| {
		egui::WidgetInfo::labeled(
			egui::Role::Button,
			ui.is_enabled(),
			crate::i18n::translate("settings-close-control-close-settings-esc"),
		)
	});
	let hot = response.hovered() || response.has_focus();
	let center = egui::pos2(rect.center().x, rect.top() + 18.0);
	ui.painter().circle(
		center,
		18.0,
		if hot {
			colors.hover
		} else {
			egui::Color32::TRANSPARENT
		},
		egui::Stroke::new(2.0, if hot { colors.text } else { colors.muted }),
	);
	icons::paint(
		ui.painter(),
		icons::Icon::Close,
		egui::Rect::from_center_size(center, egui::Vec2::splat(16.0)),
		if hot {
			colors.text_strong
		} else {
			colors.muted
		},
	);
	ui.painter().text(
		egui::pos2(rect.center().x, rect.bottom() - 6.0),
		egui::Align2::CENTER_CENTER,
		"ESC",
		egui::FontId::new(11.0, design::semibold_family(ui.ctx())),
		colors.muted,
	);
	response.on_hover_text(crate::i18n::translate(
		"settings-close-control-close-settings-esc",
	))
}

/// Dark, light or system cards with a miniature of each palette and a radio marker.
/// One colour-preset cell: the palette circles, the selection ring and the caption.
fn preset_swatch(
	ui: &mut egui::Ui,
	label: &str,
	swatch: &design::Palette,
	custom_gradient: Option<(&[egui::Color32], u16)>,
	selected: bool,
) -> egui::Response {
	let label = crate::i18n::translate_if_key(label);
	let colors = design::palette(ui);
	let (rect, response) = ui.allocate_exact_size(egui::vec2(76.0, 70.0), egui::Sense::click());
	response.widget_info(|| {
		egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, &label)
	});
	let painter = &ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
	if response.hovered() || response.has_focus() {
		painter.rect_filled(rect, 6, colors.hover);
	}
	let center = egui::pos2(rect.center().x, rect.top() + 24.0);
	if let Some((stops, angle_deg)) = custom_gradient {
		gradient_circle(painter, center, 20.0, stops, angle_deg);
	} else {
		let fallback = swatch.backdrop.unwrap_or_else(|| {
			// Opaque presets run from their lightest surface to their darkest one.
			let mut surfaces = [swatch.chat, swatch.selected, swatch.base];
			surfaces.sort_by(|a, b| design::luminance(*b).total_cmp(&design::luminance(*a)));
			[surfaces[0], surfaces[2]]
		});
		gradient_circle(painter, center, 20.0, &fallback, 135);
	}
	painter.circle_stroke(
		center,
		20.0,
		egui::Stroke::new(
			if selected { 2.5 } else { 1.0 },
			if selected {
				colors.accent
			} else {
				colors.border
			},
		),
	);
	if selected {
		painter.circle_filled(center, 10.0, colors.accent);
		icons::paint(
			painter,
			icons::Icon::Check,
			egui::Rect::from_center_size(center, egui::Vec2::splat(12.0)),
			colors.accent_text,
		);
	}
	painter.text(
		egui::pos2(rect.center().x, rect.bottom() - 10.0),
		egui::Align2::CENTER_CENTER,
		&label,
		egui::FontId::proportional(11.0),
		if selected {
			colors.text_strong
		} else {
			colors.muted
		},
	);
	response
}

/// Multi-stop circular gradient swatch along `angle_deg` (`135°` runs top-left to bottom-right).
fn gradient_circle(
	painter: &egui::Painter,
	center: egui::Pos2,
	radius: f32,
	stops: &[egui::Color32],
	angle_deg: u16,
) {
	const SEGMENTS: u32 = 48;
	let axis = design::gradient_axis(angle_deg);
	let color_at = |offset: egui::Vec2| {
		let t = ((offset.x * axis.x + offset.y * axis.y) / (2.0 * radius) + 0.5).clamp(0.0, 1.0);
		design::sample_gradient(stops, t)
	};
	let mut mesh = egui::Mesh::default();
	mesh.colored_vertex(center, color_at(egui::Vec2::ZERO));
	for i in 0..SEGMENTS {
		let offset =
			egui::Vec2::angled(i as f32 * std::f32::consts::TAU / SEGMENTS as f32) * radius;
		mesh.colored_vertex(center + offset, color_at(offset));
		mesh.add_triangle(0, 1 + i, 1 + (i + 1) % SEGMENTS);
	}
	painter.add(egui::Shape::mesh(mesh));
}

/// One switch per cosmetic under a master that shows everything or nothing; Settings and
/// first-run setup share it; setup leaves out the per-cosmetic `details` to fit one screen.
pub(crate) fn cosmetic_switches(
	ui: &mut egui::Ui,
	cosmetics: &mut model::CosmeticPreferences,
	details: bool,
) {
	let mut all = *cosmetics == model::CosmeticPreferences::SHOWN;
	if design::switch(
		ui,
		"settings-cosmetics-all",
		Some("settings-cosmetics-all-description"),
		&mut all,
	)
	.changed()
	{
		*cosmetics = if all {
			model::CosmeticPreferences::SHOWN
		} else {
			model::CosmeticPreferences {
				solid_names: true,
				hide_clan_tags: true,
				..Default::default()
			}
		};
	}
	let mut gradients = !cosmetics.solid_names;
	let mut clan_tags = !cosmetics.hide_clan_tags;
	let switches = [
		(
			"settings-cosmetics-decorations",
			"settings-cosmetics-decorations-description",
			&mut cosmetics.decorations,
		),
		(
			"settings-cosmetics-nameplates",
			"settings-cosmetics-nameplates-description",
			&mut cosmetics.nameplates,
		),
		(
			"settings-cosmetics-effects",
			"settings-cosmetics-effects-description",
			&mut cosmetics.effects,
		),
		(
			"settings-cosmetics-frames",
			"settings-cosmetics-frames-description",
			&mut cosmetics.frames,
		),
		(
			"settings-cosmetics-name-styles",
			"settings-cosmetics-name-styles-description",
			&mut cosmetics.name_styles,
		),
		(
			"settings-cosmetics-gradient-names",
			"settings-cosmetics-gradient-names-description",
			&mut gradients,
		),
		(
			"settings-cosmetics-clan-tags",
			"settings-cosmetics-clan-tags-description",
			&mut clan_tags,
		),
	];
	if details {
		for (label, detail, value) in switches {
			design::card_divider(ui);
			design::switch(ui, label, Some(detail), value);
		}
	} else {
		// Labels alone fit two to a row; each row is its own pair so a wrapped label keeps
		// its neighbour level with it.
		design::card_divider(ui);
		ui.spacing_mut().item_spacing.x = 24.0;
		let mut switches = switches.into_iter();
		while let Some((label, _, value)) = switches.next() {
			let next = switches.next();
			ui.columns(2, |columns| {
				design::switch(&mut columns[0], label, None, value);
				if let Some((label, _, value)) = next {
					design::switch(&mut columns[1], label, None, value);
				}
			});
		}
	}
	cosmetics.solid_names = !gradients;
	cosmetics.hide_clan_tags = !clan_tags;
}

pub(crate) fn theme_preference_cards(ui: &mut egui::Ui) {
	let colors = design::palette(ui);
	let current = ui.ctx().options(|options| options.theme_preference);
	let mut chosen = None;
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 10.0;
		let width = ((ui.available_width() - 20.0) / 3.0).clamp(88.0, 240.0);
		// Narrow cards (the signed-out appearance popup) cannot hold the long system label.
		for (preference, label) in [
			(
				egui::ThemePreference::Dark,
				"theme-editor-appearance-switch-dark",
			),
			(
				egui::ThemePreference::Light,
				"theme-editor-appearance-switch-light",
			),
			(
				egui::ThemePreference::System,
				if width < 140.0 {
					"language-system"
				} else {
					"settings-appearance-sync-with-system"
				},
			),
		] {
			let label = crate::i18n::translate_if_key(label);
			let selected = current == preference;
			let (rect, response) =
				ui.allocate_exact_size(egui::vec2(width, 76.0), egui::Sense::click());
			response.widget_info(|| {
				egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, &label)
			});
			let painter = ui.painter();
			painter.rect(
				rect,
				8,
				if response.hovered() {
					colors.hover
				} else {
					colors.raised
				},
				egui::Stroke::new(
					if selected { 2.0 } else { 1.0 },
					if selected {
						colors.accent
					} else {
						colors.border
					},
				),
				egui::StrokeKind::Inside,
			);
			let swatch = egui::Rect::from_min_size(
				rect.min + egui::vec2(12.0, 12.0),
				egui::vec2(52.0, 34.0),
			);
			let variant = design::variant();
			let (left, right) = match preference {
				egui::ThemePreference::Dark => {
					let p = design::control_colors(true, variant);
					(p.sidebar.to_opaque(), p.chat.to_opaque())
				}
				egui::ThemePreference::Light => {
					let p = design::control_colors(false, variant);
					(p.sidebar.to_opaque(), p.chat.to_opaque())
				}
				egui::ThemePreference::System => (
					design::control_colors(true, variant).chat,
					design::control_colors(false, variant).chat,
				),
			};
			painter.rect_filled(swatch, 6, right);
			painter.rect_filled(
				swatch.with_max_x(swatch.left() + swatch.width() * 0.42),
				egui::CornerRadius {
					nw: 6,
					sw: 6,
					ne: 0,
					se: 0,
				},
				left,
			);
			painter.rect_stroke(
				swatch,
				6,
				egui::Stroke::new(1.0, colors.border),
				egui::StrokeKind::Inside,
			);
			let radio = egui::pos2(rect.right() - 20.0, rect.top() + 20.0);
			painter.circle_stroke(
				radio,
				8.0,
				egui::Stroke::new(
					2.0,
					if selected {
						colors.accent
					} else {
						colors.muted
					},
				),
			);
			if selected {
				painter.circle_filled(radio, 4.5, colors.accent);
			}
			painter.text(
				egui::pos2(rect.left() + 12.0, rect.bottom() - 14.0),
				egui::Align2::LEFT_CENTER,
				&label,
				egui::FontId::new(14.0, design::medium_family(ui.ctx())),
				if selected {
					colors.text_strong
				} else {
					colors.text
				},
			);
			if response.clicked() {
				chosen = Some(preference);
			}
		}
	});
	if let Some(preference) = chosen {
		ui.ctx().set_theme(preference);
	}
}

#[cfg(test)]
mod keybind_tests {
	use super::*;

	#[test]
	fn keybinds_shortcut_opens_page_and_respects_ime() {
		let ctx = egui::Context::default();
		let mut view = MessagingUi::default();
		for ime in [true, false] {
			view.ime_active = ime;
			view.settings.query = "theme".into();
			let mut output = ctx.run_ui(
				egui::RawInput {
					events: vec![egui::Event::Key {
						key: egui::Key::Slash,
						physical_key: None,
						pressed: true,
						repeat: false,
						modifiers: egui::Modifiers::COMMAND,
					}],
					..Default::default()
				},
				|ui| view.keybinds_shortcut(ui.ctx()),
			);
			output.textures_delta.clear();
			assert_eq!(view.settings.open, !ime);
			if !ime {
				assert!(view.settings.page == Page::Keybinds);
				assert!(view.settings.query.is_empty());
			}
		}
	}

	#[test]
	fn escape_cancels_keybind_capture_without_closing_settings() {
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut state = test_support::demo_state();
		let mut commands = Vec::new();
		let mut view = MessagingUi::default();
		view.settings.open = true;
		view.settings.page = Page::Keybinds;

		let run_frame = |view: &mut MessagingUi,
		                 state: &mut State,
		                 commands: &mut Vec<client_core::Command>,
		                 events: Vec<egui::Event>| {
			let mut output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(1280.0, 800.0),
					)),
					events,
					..Default::default()
				},
				|ui| view.show_settings(ui.ctx(), state, commands),
			);
			output.textures_delta.clear();
		};

		// Warm up one frame so the settings modal registers as the topmost modal layer.
		run_frame(&mut view, &mut state, &mut commands, Vec::new());
		assert!(view.settings.open);

		// Pressing Escape during capture cancels capture without closing User Settings.
		let original_mute = view
			.keybinds
			.chord(model::KeybindAction::ToggleMute)
			.clone();
		view.keybind_capture = Some(crate::keybinds::CaptureTarget::BuiltIn(
			model::KeybindAction::ToggleMute,
		));
		let escape = egui::Event::Key {
			key: egui::Key::Escape,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: egui::Modifiers::NONE,
		};
		run_frame(&mut view, &mut state, &mut commands, vec![escape.clone()]);
		assert_eq!(view.keybind_capture, None);
		assert!(
			view.settings.open,
			"Escape canceling keybind capture must not close User Settings"
		);
		assert_eq!(
			view.keybinds.chord(model::KeybindAction::ToggleMute),
			&original_mute
		);

		// Capturing a key currently bound to CloseOverlay also keeps User Settings open.
		*view.keybinds.chord_mut(model::KeybindAction::CloseOverlay) =
			model::KeyChord::new("F9", 0);
		view.keybind_capture = Some(crate::keybinds::CaptureTarget::BuiltIn(
			model::KeybindAction::ToggleMute,
		));
		run_frame(
			&mut view,
			&mut state,
			&mut commands,
			vec![egui::Event::Key {
				key: egui::Key::F9,
				physical_key: None,
				pressed: true,
				repeat: false,
				modifiers: egui::Modifiers::NONE,
			}],
		);
		assert_eq!(view.keybind_capture, None);
		assert!(
			view.settings.open,
			"Capturing a key bound to CloseOverlay must not close User Settings"
		);

		// A subsequent Escape when not capturing closes User Settings.
		*view.keybinds.chord_mut(model::KeybindAction::CloseOverlay) =
			model::KeyChord::new("Escape", 0);
		run_frame(&mut view, &mut state, &mut commands, vec![escape]);
		assert!(
			!view.settings.open,
			"Second Escape after capture ends must close User Settings"
		);
	}

	#[test]
	fn closing_settings_or_leaving_keybinds_page_cancels_active_capture() {
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut state = test_support::demo_state();
		let mut commands = Vec::new();
		let mut view = MessagingUi::default();
		view.settings.open = true;
		view.settings.page = Page::Keybinds;
		view.keybind_capture = Some(crate::keybinds::CaptureTarget::BuiltIn(
			model::KeybindAction::ToggleMute,
		));

		let run_frame = |view: &mut MessagingUi,
		                 state: &mut State,
		                 commands: &mut Vec<client_core::Command>| {
			let mut output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(1280.0, 800.0),
					)),
					..Default::default()
				},
				|ui| view.show_settings(ui.ctx(), state, commands),
			);
			output.textures_delta.clear();
		};

		// Navigating away from Keybinds/Voice clears active capture instead of stranding it.
		view.settings.page = Page::Appearance;
		run_frame(&mut view, &mut state, &mut commands);
		assert_eq!(view.keybind_capture, None);

		// Closing User Settings while capturing on Keybinds clears active capture.
		view.settings.page = Page::Keybinds;
		view.keybind_capture = Some(crate::keybinds::CaptureTarget::BuiltIn(
			model::KeybindAction::ToggleMute,
		));
		view.settings.open = false;
		run_frame(&mut view, &mut state, &mut commands);
		assert_eq!(view.keybind_capture, None);
	}

	#[test]
	fn wave2b_duplicate_power_modules_sync_bidirectionally() {
		let ctx = egui::Context::default();
		let mut view = MessagingUi::default();

		// PowerModules -> dedicated UI fields
		view.set_power_module_enabled(model::PowerModuleId::MinimalMode, true);
		assert!(view.minimal_mode);
		view.set_power_module_enabled(model::PowerModuleId::VoiceMode, true);
		assert!(view.voice_mode);
		view.set_power_module_enabled(model::PowerModuleId::ServerColumns, true);
		assert_eq!(view.effective_server_columns(), 2);
		view.set_power_module_enabled(model::PowerModuleId::OpenStreamsInPopout, true);
		assert!(view.voice_open_streams_in_popout);
		view.set_power_module_enabled(model::PowerModuleId::StreamerModeOnStream, true);
		assert!(view.streamer_mode.streamer_auto_detect);

		// PowerModules settings page batch apply -> dedicated UI fields
		let before = (*view.power_modules()).clone();
		let mut next = before.clone();
		next.server_columns = 3;
		next.set_enabled(model::PowerModuleId::MinimalMode, false);
		view.apply_power_modules_from_settings(&ctx, &before, next);
		assert!(!view.minimal_mode);
		assert_eq!(view.effective_server_columns(), 3);
		assert!(
			view.power_modules()
				.is_enabled(model::PowerModuleId::ServerColumns)
		);

		// Dedicated UI fields -> PowerModules via sync_power_modules_runtime
		view.minimal_mode = true;
		view.voice_mode = false;
		view.server_columns = 4;
		view.voice_open_streams_in_popout = false;
		view.streamer_mode.streamer_auto_detect = false;
		view.sync_power_modules_runtime(&ctx);
		assert!(
			view.power_modules()
				.is_enabled(model::PowerModuleId::MinimalMode)
		);
		assert!(
			!view
				.power_modules()
				.is_enabled(model::PowerModuleId::VoiceMode)
		);
		assert_eq!(view.power_modules().server_columns, 4);
		assert!(
			view.power_modules()
				.is_enabled(model::PowerModuleId::ServerColumns)
		);
		assert!(
			!view
				.power_modules()
				.is_enabled(model::PowerModuleId::OpenStreamsInPopout)
		);
		assert!(
			!view
				.power_modules()
				.is_enabled(model::PowerModuleId::StreamerModeOnStream)
		);
	}

	#[test]
	fn wave2b_new_settings_pages_render_and_are_searchable() {
		crate::i18n::set_current(crate::i18n::Language::English);
		let ctx = egui::Context::default();
		let mut state = State::default();
		let mut commands = Vec::new();
		let mut view = MessagingUi::default();
		view.settings.open = true;

		for (page, query) in [
			(Page::Connections, "spotify"),
			(Page::AuthorizedApps, "oauth"),
			(Page::Devices, "sessions"),
			(Page::StreamerMode, "obs"),
			(Page::Accessibility, "contrast"),
		] {
			assert!(
				page.matches(query, crate::i18n::Language::English),
				"expected {} to match search query {query:?}",
				page.label_key()
			);
			view.settings.page = page;
			let mut output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(1280.0, 800.0),
					)),
					..Default::default()
				},
				|ui| view.show_settings(ui.ctx(), &mut state, &mut commands),
			);
			output.textures_delta.clear();
		}
	}

	#[test]
	fn wave2b_granular_streamer_flags_and_high_contrast_apply() {
		let ctx = egui::Context::default();
		let mut view = MessagingUi::default();
		view.set_power_module_enabled(model::PowerModuleId::StreamerMode, true);
		view.streamer_mode.streamer_hide_personal = true;
		view.streamer_mode.streamer_hide_invites = false;
		view.streamer_mode.streamer_hide_links = true;
		view.sync_power_modules_runtime(&ctx);
		crate::privacy_tools::publish_streamer_mode(&ctx, view.streamer_mode_active());
		assert!(crate::privacy_tools::streamer_hide_personal(&ctx));
		assert!(!crate::privacy_tools::streamer_hide_invites(&ctx));
		assert!(crate::privacy_tools::streamer_hide_links(&ctx));

		// High contrast modifies resolved palette cleanly and restores on disable.
		let normal_border = crate::design::palette_for(&ctx).border;
		view.accessibility.high_contrast = true;
		view.sync_power_modules_runtime(&ctx);
		let high_border = crate::design::palette_for(&ctx).border;
		assert_ne!(normal_border, high_border);
		view.accessibility.high_contrast = false;
		view.sync_power_modules_runtime(&ctx);
		assert_eq!(crate::design::palette_for(&ctx).border, normal_border);
	}
}
