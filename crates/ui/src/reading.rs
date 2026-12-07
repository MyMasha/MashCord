use crate::{MessagingUi, design};
use egui::containers::panel::PanelState;
use model::ReadingPreferences;

impl MessagingUi {
	/// Updates avatar/GIF playback state from `ReadingPreferences::animate_gifs` and `ReducedMotion`
	/// without destroying the user's saved GIF preference.
	pub(crate) fn sync_avatar_animation(&mut self) {
		let allow_motion = self.reading_preferences.animate_gifs
			&& !self
				.power_modules
				.is_enabled(model::PowerModuleId::ReducedMotion);
		self.avatars.set_animation(allow_motion);
	}

	pub fn apply_reading_preferences(&mut self, ctx: &egui::Context, value: ReadingPreferences) {
		if !value.is_valid() {
			return;
		}
		self.reading_preferences = value;
		self.sync_avatar_animation();
		self.reading_sidebar_applied = None;
		let zoom = f32::from(value.zoom_percent) / 100.0;
		if (ctx.zoom_factor() - zoom).abs() > 0.001 {
			// egui applies zoom after this pass, not synchronously inside the settings menu.
			self.reading_zoom_pending = true;
			ctx.set_zoom_factor(zoom);
		}
		ctx.request_repaint();
	}

	/// Called once per desktop frame, before loading preferences, including on sign-in.
	pub fn sync_reading_zoom(&mut self, ctx: &egui::Context) {
		self.sync_avatar_animation();
		if std::mem::take(&mut self.reading_zoom_pending) {
			return;
		}
		let percent = (ctx.zoom_factor() * 100.0).round().clamp(50.0, 150.0) as u16;
		self.reading_preferences.zoom_percent = percent;
		let zoom = f32::from(percent) / 100.0;
		if (ctx.zoom_factor() - zoom).abs() > 0.001 {
			ctx.set_zoom_factor(zoom);
		}
	}

	/// Zoom row shared by the settings page and the signed-out appearance menu.
	pub(crate) fn zoom_row(&mut self, ui: &mut egui::Ui, value: &mut ReadingPreferences) {
		let mut zoom = self.reading_zoom_draft.unwrap_or(value.zoom_percent);
		let response = design::slider_row(
			ui,
			"reading-zoom-row-zoom",
			Some("reading-zoom-row-scales-text-and-controls-across-the-app"),
			&mut zoom,
			50..=150,
			"%",
		);
		// Applying zoom rescales this slider under the pointer, so commit only
		// once the drag ends; keyboard nudges apply immediately.
		if response.dragged() {
			self.reading_zoom_draft = Some(zoom);
		} else {
			self.reading_zoom_draft = None;
			value.zoom_percent = zoom;
		}
	}

	/// Header eyebrow with a quiet reset on the right, so the reset stays reachable above a tall card.
	fn header_with_reset(ui: &mut egui::Ui, title: &str, reset: &str) -> bool {
		let title = crate::i18n::translate_if_key(title);
		let colors = design::palette(ui);
		let mut clicked = false;
		ui.add_space(4.0);
		ui.horizontal(|ui| {
			ui.label(design::eyebrow(ui, title, colors.muted));
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				clicked = design::text_action(ui, reset).clicked();
			});
		});
		clicked
	}

	/// Zoom, sidebar width, member list and visual modes: the Layout group of the Appearance page.
	pub fn layout_settings(&mut self, ui: &mut egui::Ui, demo: bool) {
		let mut value = self.reading_preferences;
		let mut power_next = (*self.power_modules).clone();
		let reset = Self::header_with_reset(
			ui,
			"reading-layout-settings-layout",
			"reading-layout-settings-reset-layout",
		);
		design::card(ui, |ui| {
			design::row(
				ui,
				"UI Density",
				Some("Adjust row heights, list spacing, and control padding across the app."),
				|ui| {
					let selected = design::UiDensity::ALL
						.iter()
						.position(|density| *density == self.ui_density)
						.unwrap_or(1);
					if let Some(choice) =
						design::segmented(ui, &["Compact", "Default", "Spacious"], selected)
					{
						let density = design::UiDensity::ALL[choice];
						if density != self.ui_density {
							self.ui_density = density;
							design::set_ui_density(density);
							design::apply(ui.ctx());
						}
					}
				},
			);
			design::card_divider(ui);
			self.zoom_row(ui, &mut value);
			ui.add_space(10.0);
			design::slider_row(
				ui,
				"reading-layout-settings-sidebar-width",
				Some("reading-layout-settings-channel-and-conversation-list-width-in-wide-windows"),
				&mut value.sidebar_width,
				190..=360,
				" px",
			);
			ui.add_space(10.0);
			design::slider_row(
				ui,
				"Message group spacing",
				Some("Vertical gap between message groups in logical pixels (0–24px)."),
				&mut power_next.message_group_spacing_px,
				0..=model::power_modules::MAX_MESSAGE_GROUP_SPACING_PX,
				" px",
			);
			design::card_divider(ui);
			design::switch(
				ui,
				"reading-layout-settings-show-people-in-servers",
				Some("reading-layout-settings-keep-the-server-member-list-open"),
				&mut value.show_members,
			);
			design::card_divider(ui);
			design::switch(
				ui,
				"reading-layout-settings-show-people-in-direct-messages",
				Some("reading-layout-settings-keep-the-member-list-open-in-direct-messages"),
				&mut value.show_members_dms,
			);
		});
		let was_minimal = self.minimal_mode;
		let was_voice_mode = self.voice_mode;
		let was_server_columns = self.effective_server_columns();
		design::group(ui, "Layout & Visual Modes", |ui| {
			design::switch(
				ui,
				"Minimal Mode",
				Some(
					"Condense sidebars, headers, and message gutters, and hide the member list by default.",
				),
				&mut self.minimal_mode,
			);
			if was_minimal && !self.minimal_mode {
				self.minimal_members_override = None;
			}
			design::card_divider(ui);
			design::switch(
				ui,
				"Voice Mode",
				Some(
					"Automatically collapse sidebars while in a call to maximize the voice and stream stage.",
				),
				&mut self.voice_mode,
			);
			design::card_divider(ui);
			design::row(
				ui,
				"Server Columns",
				Some("Arrange the server rail into a multi-column grid (1–4 columns)."),
				|ui| {
					let selected = usize::from(self.effective_server_columns().saturating_sub(1));
					if let Some(choice) = design::segmented(ui, &["1", "2", "3", "4"], selected) {
						self.server_columns = model::clamp_server_columns((choice as u8) + 1);
					}
				},
			);
			design::card_divider(ui);
			design::row(
				ui,
				"Custom Folder Icons",
				Some(
					"Right-click a server folder and open Folder Settings to assign a custom emoji or symbol.",
				),
				|ui| {
					let colors = design::palette(ui);
					let count = self.custom_folder_icons.len();
					let summary = if count == 0 {
						"None set".to_owned()
					} else if count == 1 {
						"1 folder customized".to_owned()
					} else {
						format!("{count} folders customized")
					};
					ui.label(egui::RichText::new(summary).size(12.5).color(colors.muted));
					if count > 0 && design::text_action(ui, "Reset all").clicked() {
						self.custom_folder_icons.clear();
					}
				},
			);
		});
		if reset {
			let defaults = ReadingPreferences::default();
			value.zoom_percent = defaults.zoom_percent;
			value.sidebar_width = defaults.sidebar_width;
			value.show_members = defaults.show_members;
			value.show_members_dms = defaults.show_members_dms;
			power_next.message_group_spacing_px =
				model::power_modules::DEFAULT_MESSAGE_GROUP_SPACING_PX;
			if self.ui_density != design::UiDensity::Default {
				self.ui_density = design::UiDensity::Default;
				design::set_ui_density(self.ui_density);
				design::apply(ui.ctx());
			}
			self.minimal_mode = false;
			self.minimal_members_override = None;
			self.voice_mode = false;
			self.server_columns = model::DEFAULT_SERVER_COLUMNS;
			self.custom_folder_icons.clear();
			self.reading_save_requested = true;
		}
		if self.minimal_mode != was_minimal || reset {
			power_next.set_enabled(model::PowerModuleId::MinimalMode, self.minimal_mode);
		}
		if self.voice_mode != was_voice_mode || reset {
			power_next.set_enabled(model::PowerModuleId::VoiceMode, self.voice_mode);
		}
		let next_server_columns = self.effective_server_columns();
		if next_server_columns != was_server_columns || reset {
			power_next.set_enabled(
				model::PowerModuleId::ServerColumns,
				next_server_columns > model::DEFAULT_SERVER_COLUMNS,
			);
			power_next.server_columns = next_server_columns;
		}
		power_next.sanitize();
		if power_next != *self.power_modules {
			self.power_modules = std::sync::Arc::new(power_next);
			self.power_modules_changed = true;
			self.sync_power_modules_runtime(ui.ctx());
		}
		self.reading_save_notice(ui, demo);
		if value != self.reading_preferences {
			self.apply_reading_preferences(ui.ctx(), value);
		}
	}

	/// Official Accessibility & Developer Mode controls shown in Settings > Appearance,
	/// backed directly by [`model::PowerModulesConfig`].
	pub fn accessibility_settings(&mut self, ui: &mut egui::Ui) {
		use model::PowerModuleId;
		let mut next = (*self.power_modules).clone();
		let reset = Self::header_with_reset(ui, "Accessibility", "Reset accessibility");
		design::card(ui, |ui| {
			design::slider_row(
				ui,
				"Color saturation",
				Some("Adjust chromatic intensity of accents, roles, links, and badges."),
				&mut next.saturation_percent,
				0..=model::power_modules::MAX_SATURATION_PERCENT,
				"%",
			);
			design::card_divider(ui);
			let mut reduced_motion = next.is_enabled(PowerModuleId::ReducedMotion);
			if design::switch(
				ui,
				"Reduced motion",
				Some(
					"Freeze animated GIFs, avatars, cosmetics, typing dots, smooth scrolling, and UI transitions.",
				),
				&mut reduced_motion,
			)
			.changed()
			{
				next.set_enabled(PowerModuleId::ReducedMotion, reduced_motion);
			}
			design::card_divider(ui);
			let colors = design::palette(ui);
			ui.label(design::medium(ui, "Role color display", 16.0).color(colors.text_strong));
			ui.label(
				egui::RichText::new(
					"Choose how member role colors appear in chat and member lists.",
				)
				.size(13.0)
				.color(colors.muted),
			);
			ui.add_space(4.0);
			let better_dot = next.is_enabled(PowerModuleId::BetterRoleDot);
			let role_dot = next.is_enabled(PowerModuleId::RoleDot);
			let color_name_selected = !role_dot && !better_dot;
			let role_dot_selected = role_dot && !better_dot;
			if design::radio_row(
				ui,
				color_name_selected,
				"Color Name",
				Some("Tint usernames directly using each member's top role color."),
			)
			.clicked()
			{
				next.set_enabled(PowerModuleId::RoleDot, false);
				next.set_enabled(PowerModuleId::BetterRoleDot, false);
			}
			if design::radio_row(
				ui,
				role_dot_selected,
				"Role Dot",
				Some("Show a colored dot beside default-colored usernames for high legibility."),
			)
			.clicked()
			{
				next.set_enabled(PowerModuleId::RoleDot, true);
				next.set_enabled(PowerModuleId::BetterRoleDot, false);
			}
			if design::radio_row(
				ui,
				better_dot,
				"Better Role Dot (Dot + Color + Copy HEX)",
				Some(
					"Show both the colored dot and tinted username; click the dot to copy its #RRGGBB hex.",
				),
			)
			.clicked()
			{
				next.set_enabled(PowerModuleId::RoleDot, false);
				next.set_enabled(PowerModuleId::BetterRoleDot, true);
			}
			design::card_divider(ui);
			let mut dev_mode = next.is_enabled(PowerModuleId::DeveloperMode);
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
				next.set_enabled(PowerModuleId::DeveloperMode, dev_mode);
			}
		});
		if reset {
			next.saturation_percent = model::power_modules::MAX_SATURATION_PERCENT;
			for id in [
				PowerModuleId::ReducedMotion,
				PowerModuleId::RoleDot,
				PowerModuleId::BetterRoleDot,
				PowerModuleId::DeveloperMode,
			] {
				next.set_enabled(id, id.default_enabled());
			}
		}
		next.sanitize();
		if next != *self.power_modules {
			self.power_modules = std::sync::Arc::new(next);
			self.power_modules_changed = true;
			self.sync_power_modules_runtime(ui.ctx());
		}
	}

	/// Media, link and scrolling behaviour shown on the Chat page.
	pub fn chat_reading_settings(&mut self, ui: &mut egui::Ui, demo: bool) {
		let mut value = self.reading_preferences;
		let reset = Self::header_with_reset(
			ui,
			"reading-chat-reading-settings-messages-and-media",
			"reading-chat-reading-settings-reset-chat",
		);
		design::card(ui, |ui| {
			design::switch(
				ui,
				"reading-chat-reading-settings-animate-gifs",
				Some("reading-chat-reading-settings-visible-chat-gifs-play-automatically"),
				&mut value.animate_gifs,
			);
			design::card_divider(ui);
			design::switch(
				ui,
				"reading-chat-reading-settings-hide-image-and-gif-links",
				Some(
					"reading-chat-reading-settings-hide-standalone-links-when-their-image-or-gif-preview-is",
				),
				&mut value.hide_media_links,
			);
			design::card_divider(ui);
			design::switch(
				ui,
				"reading-chat-reading-settings-hide-blocked-messages",
				Some("reading-chat-reading-settings-hide-blocked-messages-description"),
				&mut self.hide_blocked_messages,
			);
			design::card_divider(ui);
			ui.add_enabled_ui(self.hide_blocked_messages, |ui| {
				design::switch(
					ui,
					"reading-chat-reading-settings-hide-ignored-messages",
					Some("reading-chat-reading-settings-hide-ignored-messages-description"),
					&mut self.hide_ignored_messages,
				);
			});
			design::card_divider(ui);
			design::switch(
				ui,
				"reading-chat-reading-settings-compact-message-spacing",
				Some("reading-chat-reading-settings-tighter-gaps-between-message-groups"),
				&mut value.compact_messages,
			);
			design::card_divider(ui);
			design::switch(
				ui,
				"reading-double-click-reaction",
				None,
				&mut value.double_click_reaction_enabled,
			);
			ui.add_enabled_ui(value.double_click_reaction_enabled, |ui| {
				design::row(ui, "emoji-picker-popup-emoji", None, |ui| {
					crate::design::Select::from_id_salt("double-click-reaction")
						.width(96.0)
						.selected_text(egui::RichText::new(value.double_click_emoji()).size(22.0))
						.show_ui(ui, |ui| {
							for (index, emoji) in ReadingPreferences::DOUBLE_CLICK_REACTIONS
								.iter()
								.enumerate()
							{
								ui.selectable_value(
									&mut value.double_click_reaction,
									index as u8,
									egui::RichText::new(*emoji).size(22.0),
								);
							}
						});
				});
			});
		});
		design::group(
			ui,
			&crate::i18n::translate("reading-chat-reading-settings-links"),
			|ui| {
				design::switch(
					ui,
					"reading-chat-reading-settings-confirm-before-opening-links",
					Some(
						"reading-chat-reading-settings-ask-before-opening-external-links-discord-links-always-open-directly",
					),
					&mut value.confirm_external_links,
				);
			},
		);
		design::group(
			ui,
			&crate::i18n::translate("reading-chat-reading-settings-scrolling"),
			|ui| {
				design::switch(
					ui,
					"reading-chat-reading-settings-smooth-scrolling",
					Some(
						"reading-chat-reading-settings-animate-wheel-movement-and-jumps-between-messages",
					),
					&mut value.smooth_scrolling,
				);
				ui.add_space(10.0);
				design::slider_row(
					ui,
					"reading-chat-reading-settings-scrolling-speed",
					Some(
						"reading-chat-reading-settings-mouse-wheel-and-trackpad-movement-100-is-the-default",
					),
					&mut value.scroll_speed_percent,
					25..=300,
					"%",
				);
			},
		);
		if reset {
			let defaults = ReadingPreferences::default();
			value.animate_gifs = defaults.animate_gifs;
			value.hide_media_links = defaults.hide_media_links;
			self.hide_blocked_messages = false;
			self.hide_ignored_messages = false;
			value.compact_messages = defaults.compact_messages;
			value.double_click_reaction_enabled = defaults.double_click_reaction_enabled;
			value.double_click_reaction = defaults.double_click_reaction;
			value.confirm_external_links = defaults.confirm_external_links;
			value.smooth_scrolling = defaults.smooth_scrolling;
			value.scroll_speed_percent = defaults.scroll_speed_percent;
			self.reading_save_requested = true;
		}
		self.reading_save_notice(ui, demo);
		if value != self.reading_preferences {
			self.apply_reading_preferences(ui.ctx(), value);
		}
	}

	fn reading_save_notice(&mut self, ui: &mut egui::Ui, demo: bool) {
		if !demo && self.reading_status.contains("could not") {
			design::notice(ui, design::Level::Warning, self.reading_status);
			if design::text_action(
				ui,
				&crate::i18n::translate(
					"reading-reading-save-notice-retry-saving-reading-settings",
				),
			)
			.clicked()
			{
				self.reading_save_requested = true;
			}
		}
	}

	/// `panel` is the resizable panel id and `reserved` the fixed width it holds besides the list.
	pub(super) fn prepare_reading_sidebar(
		&mut self,
		ui: &egui::Ui,
		panel: &str,
		reserved: f32,
	) -> f32 {
		// Preserve space for the conversation at high zoom. Temporary viewport limits
		// must not replace the user's preferred width on disk.
		let maximum = (ui.available_width() - reserved - 260.0).clamp(190.0, 360.0);
		let desired = self.effective_sidebar_width();
		let constrained = desired > maximum;
		let rail_changed = self
			.reading_rail_applied
			.is_some_and(|applied| (applied - reserved).abs() > 0.5)
			|| self.reading_rail_applied.is_none();
		if self.reading_sidebar_applied != Some(self.reading_preferences.sidebar_width)
			|| self.reading_sidebar_constrained != constrained
			|| self.minimal_sidebar_applied != self.minimal_mode
			|| rail_changed
		{
			ui.ctx()
				.data_mut(|data| data.remove::<PanelState>(ui.scope_id().with(panel)));
			self.reading_sidebar_applied = Some(self.reading_preferences.sidebar_width);
			self.minimal_sidebar_applied = self.minimal_mode;
			self.reading_rail_applied = Some(reserved);
		}
		self.reading_sidebar_constrained = constrained;
		maximum
	}

	pub(super) fn record_reading_sidebar(&mut self, width: f32) {
		// Applying settings from within this panel invalidates its old geometry;
		// wait for the following frame before observing a user resize.
		// Minimal Mode temporarily tightens the sidebar without overwriting the user's saved width.
		if !self.minimal_mode
			&& !self.reading_sidebar_constrained
			&& self.reading_sidebar_applied == Some(self.reading_preferences.sidebar_width)
			&& width.is_finite()
			&& (190.0..=360.0).contains(&width.round())
		{
			self.reading_preferences.sidebar_width = width.round() as u16;
			self.reading_sidebar_applied = Some(self.reading_preferences.sidebar_width);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn reading_controls_reset_retry_and_preserve_session_notification_opt_in() {
		fn labels(shape: &egui::Shape, found: &mut Vec<(String, egui::Rect)>) {
			match shape {
				egui::Shape::Text(text) => found.push((
					text.galley.job.text.clone(),
					text.galley.rect.translate(text.pos.to_vec2()),
				)),
				egui::Shape::Vec(shapes) => {
					for shape in shapes {
						labels(shape, found);
					}
				}
				_ => {}
			}
		}
		// Labels are looked up by their English text, whatever the host locale is.
		crate::i18n::set_current(crate::i18n::Language::English);
		let ctx = egui::Context::default();
		let mut view = MessagingUi {
			notifications_enabled: true,
			..Default::default()
		};
		let frame = |view: &mut MessagingUi, events| {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(480.0, 2000.0),
					)),
					events,
					..Default::default()
				},
				|ui| {
					view.layout_settings(ui, false);
					view.chat_reading_settings(ui, false);
				},
			);
			assert!(output.platform_output.commands.is_empty());
			let mut found = vec![];
			for shape in &output.shapes {
				labels(&shape.shape, &mut found);
			}
			output.drop_without_applying_deltas();
			found
		};
		let custom = ReadingPreferences {
			zoom_percent: 125,
			sidebar_width: 300,
			show_members: false,
			show_members_dms: false,
			compact_messages: true,
			double_click_reaction_enabled: false,
			double_click_reaction: 0,
			animate_gifs: false,
			smooth_scrolling: true,
			scroll_speed_percent: 100,
			hide_media_links: true,
			confirm_external_links: true,
		};
		view.apply_reading_preferences(&ctx, custom);
		for _ in 0..3 {
			frame(&mut view, vec![]);
		}
		assert!((ctx.zoom_factor() - 1.25).abs() < 0.001);
		assert_eq!(view.reading_preferences, custom);
		let found = frame(&mut view, vec![]);
		let people = found
			.iter()
			.find(|(text, _)| text == "Show People in servers")
			.unwrap()
			.1
			.center();
		for pressed in [true, false] {
			frame(
				&mut view,
				vec![
					egui::Event::PointerMoved(people),
					egui::Event::PointerButton {
						pos: people,
						button: egui::PointerButton::Primary,
						pressed,
						modifiers: egui::Modifiers::NONE,
					},
				],
			);
		}
		assert!(view.reading_preferences.show_members);
		let found = frame(&mut view, vec![]);
		let smooth = found
			.iter()
			.find(|(text, _)| text == "Smooth scrolling")
			.unwrap()
			.1
			.center();
		for pressed in [true, false] {
			frame(
				&mut view,
				vec![
					egui::Event::PointerMoved(smooth),
					egui::Event::PointerButton {
						pos: smooth,
						button: egui::PointerButton::Primary,
						pressed,
						modifiers: egui::Modifiers::NONE,
					},
				],
			);
		}
		assert!(!view.reading_preferences.smooth_scrolling);
		for _ in 0..2 {
			for label in ["Reset layout", "Reset chat"] {
				let found = frame(&mut view, vec![]);
				let reset = found
					.iter()
					.find(|(text, _)| text == label)
					.unwrap()
					.1
					.center();
				for pressed in [true, false] {
					frame(
						&mut view,
						vec![
							egui::Event::PointerMoved(reset),
							egui::Event::PointerButton {
								pos: reset,
								button: egui::PointerButton::Primary,
								pressed,
								modifiers: egui::Modifiers::NONE,
							},
						],
					);
				}
			}
			assert_eq!(view.reading_preferences, ReadingPreferences::default());
			assert!(
				std::mem::take(&mut view.reading_save_requested),
				"Even an already-default reset overrides a pending startup load"
			);
			for _ in 0..2 {
				frame(&mut view, vec![]);
			}
		}
		assert!(
			view.notifications_enabled,
			"Reading defaults do not change OS notification consent"
		);
		view.reading_status = "Reading settings could not be saved";
		let found = frame(&mut view, vec![]);
		let retry = found
			.iter()
			.find(|(text, _)| text == "Retry saving reading settings")
			.unwrap()
			.1
			.center();
		for pressed in [true, false] {
			frame(
				&mut view,
				vec![
					egui::Event::PointerMoved(retry),
					egui::Event::PointerButton {
						pos: retry,
						button: egui::PointerButton::Primary,
						pressed,
						modifiers: egui::Modifiers::NONE,
					},
				],
			);
		}
		assert!(view.reading_save_requested);
		view.apply_reading_preferences(
			&ctx,
			ReadingPreferences {
				zoom_percent: 151,
				..custom
			},
		);
		assert_eq!(view.reading_preferences, ReadingPreferences::default());
	}

	#[test]
	fn minimal_mode_and_voice_mode_toggles_update_layout_state_cleanly() {
		fn labels(shape: &egui::Shape, found: &mut Vec<(String, egui::Rect)>) {
			match shape {
				egui::Shape::Text(text) => found.push((
					text.galley.job.text.clone(),
					text.galley.rect.translate(text.pos.to_vec2()),
				)),
				egui::Shape::Vec(shapes) => {
					for shape in shapes {
						labels(shape, found);
					}
				}
				_ => {}
			}
		}

		crate::i18n::set_current(crate::i18n::Language::English);
		let ctx = egui::Context::default();
		let mut view = MessagingUi::default();
		assert!(!view.minimal_mode);
		assert!(!view.voice_mode);
		assert_eq!(
			view.effective_sidebar_width(),
			f32::from(ReadingPreferences::default().sidebar_width)
		);
		assert_eq!(view.header_height(), 48.0);

		let run_settings = |view: &mut MessagingUi, events| {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(520.0, 1400.0),
					)),
					events,
					..Default::default()
				},
				|ui| view.layout_settings(ui, false),
			);
			let mut found = vec![];
			for shape in &output.shapes {
				labels(&shape.shape, &mut found);
			}
			output.drop_without_applying_deltas();
			found
		};

		// Toggle Minimal Mode and Voice Mode via Settings > Appearance controls.
		for (title, check) in [("Minimal Mode", 0usize), ("Voice Mode", 1usize)] {
			let found = run_settings(&mut view, vec![]);
			let target = found
				.iter()
				.find(|(text, _)| text == title)
				.unwrap_or_else(|| panic!("expected settings toggle '{title}'"))
				.1
				.center();
			for pressed in [true, false] {
				run_settings(
					&mut view,
					vec![
						egui::Event::PointerMoved(target),
						egui::Event::PointerButton {
							pos: target,
							button: egui::PointerButton::Primary,
							pressed,
							modifiers: egui::Modifiers::NONE,
						},
					],
				);
			}
			if check == 0 {
				assert!(view.minimal_mode);
				assert_eq!(view.effective_sidebar_width(), 200.0);
				assert_eq!(view.header_height(), 40.0);
			} else {
				assert!(view.voice_mode);
			}
		}

		// With an active call, Voice Mode collapses sidebars and exposes the "Exit Voice Mode" pill.
		let mut state = test_support::demo_state();
		state.voice.active = Some(client_core::voice::Call {
			channel: model::Id(20),
			guild: Some(model::Id(10)),
			connected_at: None,
			channel_started_at: None,
			server_muted: false,
			server_deafened: false,
			request: 1,
			phase: client_core::voice::Phase::Connected,
			muted: false,
			deafened: false,
			participants: vec![],
			camera: false,
			watching: Vec::new(),
			error: None,
			reconnecting: None,
		});
		assert!(view.voice_mode_active(&state));

		let run_main = |view: &mut MessagingUi, state: &mut client_core::State, events| {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(1120.0, 760.0),
					)),
					events,
					..Default::default()
				},
				|ui| {
					let _ = view.show(ui, state);
				},
			);
			let mut found = vec![];
			for shape in &output.shapes {
				labels(&shape.shape, &mut found);
			}
			output.drop_without_applying_deltas();
			found
		};

		let found = run_main(&mut view, &mut state, vec![]);
		let exit_pos = found
			.iter()
			.find(|(text, _)| text == "Exit Voice Mode")
			.expect("Voice Mode must show Exit Voice Mode pill while in a call")
			.1
			.center();
		for pressed in [true, false] {
			run_main(
				&mut view,
				&mut state,
				vec![
					egui::Event::PointerMoved(exit_pos),
					egui::Event::PointerButton {
						pos: exit_pos,
						button: egui::PointerButton::Primary,
						pressed,
						modifiers: egui::Modifiers::NONE,
					},
				],
			);
		}
		assert!(
			!view.voice_mode,
			"clicking Exit Voice Mode pill must disable Voice Mode and restore sidebars"
		);
	}

	#[test]
	fn appearance_layout_changes_sync_back_to_power_modules_config() {
		fn labels(shape: &egui::Shape, found: &mut Vec<(String, egui::Rect)>) {
			match shape {
				egui::Shape::Text(text) => found.push((
					text.galley.job.text.clone(),
					text.galley.rect.translate(text.pos.to_vec2()),
				)),
				egui::Shape::Vec(shapes) => {
					for shape in shapes {
						labels(shape, found);
					}
				}
				_ => {}
			}
		}

		crate::i18n::set_current(crate::i18n::Language::English);
		let ctx = egui::Context::default();
		let mut view = MessagingUi::default();
		view.set_power_module_enabled(model::PowerModuleId::MinimalMode, true);
		assert!(view.minimal_mode);
		assert!(
			view.power_modules()
				.is_enabled(model::PowerModuleId::MinimalMode)
		);

		let run_settings = |view: &mut MessagingUi, events: Vec<egui::Event>| {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(520.0, 1400.0),
					)),
					events,
					..Default::default()
				},
				|ui| view.layout_settings(ui, false),
			);
			let mut found = Vec::new();
			for shape in &output.shapes {
				labels(&shape.shape, &mut found);
			}
			output.drop_without_applying_deltas();
			found
		};

		let click_label = |view: &mut MessagingUi, title: &str| {
			let found = run_settings(view, vec![]);
			let target = found
				.iter()
				.find(|(text, _)| text == title)
				.unwrap_or_else(|| panic!("expected Appearance control '{title}'"))
				.1
				.center();
			for pressed in [true, false] {
				run_settings(
					view,
					vec![
						egui::Event::PointerMoved(target),
						egui::Event::PointerButton {
							pos: target,
							button: egui::PointerButton::Primary,
							pressed,
							modifiers: egui::Modifiers::NONE,
						},
					],
				);
			}
		};

		// Turning off Minimal Mode in Appearance must also update PowerModulesConfig.
		click_label(&mut view, "Minimal Mode");
		assert!(!view.minimal_mode);
		assert!(
			!view
				.power_modules()
				.is_enabled(model::PowerModuleId::MinimalMode),
			"toggling Minimal Mode off in Appearance must sync back to PowerModulesConfig"
		);

		let mut restored = MessagingUi::default();
		restored.set_power_modules(view.power_modules().clone());
		assert!(
			!restored.minimal_mode,
			"restoring persisted PowerModulesConfig must keep minimal_mode disabled"
		);

		// Re-enabling MinimalMode then clicking Reset layout must also clear it in PowerModulesConfig.
		view.set_power_module_enabled(model::PowerModuleId::MinimalMode, true);
		assert!(view.minimal_mode);
		click_label(&mut view, "Reset layout");
		assert!(!view.minimal_mode);
		assert!(
			!view
				.power_modules()
				.is_enabled(model::PowerModuleId::MinimalMode),
			"Reset layout must clear MinimalMode in PowerModulesConfig"
		);
	}
}
