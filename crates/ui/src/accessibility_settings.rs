//! Dedicated Accessibility settings page covering color saturation, high contrast,
//! link underlining, reduced motion, role colors, emoji/sticker animation, TTS, and chat aids.
use crate::{MessagingUi, design, i18n::translate as tr};
use egui::RichText;
use model::{
	PowerModuleId,
	user_settings::{AccessibilityPreferences, StickerAnimationMode},
};

impl MessagingUi {
	/// Accessibility settings page backed by [`PowerModulesConfig`] and
	/// [`AccessibilityPreferences`].
	pub fn accessibility_settings(&mut self, ui: &mut egui::Ui) {
		let colors = design::palette(ui);
		let mut next = (*self.power_modules).clone();

		let mut reset = false;
		ui.add_space(4.0);
		ui.horizontal(|ui| {
			ui.label(design::eyebrow(ui, "Accessibility", colors.muted));
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				reset = design::text_action(ui, "Reset accessibility").clicked();
			});
		});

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
			design::switch(
				ui,
				"accessibility-sync-reduced-motion",
				Some("accessibility-sync-reduced-motion-description"),
				&mut self.accessibility.sync_reduced_motion,
			);
			design::card_divider(ui);
			ui.label(design::medium(ui, "Role color display", 16.0).color(colors.text_strong));
			ui.label(
				RichText::new("Choose how member role colors appear in chat and member lists.")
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

		design::group(ui, &tr("accessibility-contrast-group"), |ui| {
			if design::switch(
				ui,
				"accessibility-high-contrast",
				Some("accessibility-high-contrast-description"),
				&mut self.accessibility.high_contrast,
			)
			.changed()
			{
				design::set_high_contrast(self.accessibility.high_contrast);
				design::apply(ui.ctx());
			}
			design::card_divider(ui);
			design::switch(
				ui,
				"accessibility-underline-links",
				Some("accessibility-underline-links-description"),
				&mut self.accessibility.always_underline_links,
			);
		});

		design::group(ui, &tr("accessibility-media-group"), |ui| {
			design::switch(
				ui,
				"accessibility-animate-emoji",
				Some("accessibility-animate-emoji-description"),
				&mut self.accessibility.animate_emoji,
			);
			design::card_divider(ui);
			design::row(
				ui,
				"accessibility-sticker-animation",
				Some("accessibility-sticker-animation-description"),
				|ui| {
					let labels = [
						tr("accessibility-sticker-always"),
						tr("accessibility-sticker-on-interaction"),
						tr("accessibility-sticker-never"),
					];
					let refs = [labels[0].as_str(), labels[1].as_str(), labels[2].as_str()];
					let selected = match self.accessibility.sticker_animation_mode {
						StickerAnimationMode::Always => 0,
						StickerAnimationMode::OnInteraction => 1,
						StickerAnimationMode::Never => 2,
					};
					if let Some(choice) = design::segmented(ui, &refs, selected) {
						self.accessibility.sticker_animation_mode = match choice {
							0 => StickerAnimationMode::Always,
							1 => StickerAnimationMode::OnInteraction,
							_ => StickerAnimationMode::Never,
						};
					}
				},
			);
		});

		design::group(ui, &tr("accessibility-tts-group"), |ui| {
			design::switch(
				ui,
				"accessibility-tts-enabled",
				Some("accessibility-tts-enabled-description"),
				&mut self.accessibility.tts_enabled,
			);
			design::card_divider(ui);
			ui.add_enabled_ui(self.accessibility.tts_enabled, |ui| {
				design::slider_row(
					ui,
					"accessibility-tts-rate",
					Some("accessibility-tts-rate-description"),
					&mut self.accessibility.tts_rate_percent,
					50..=200,
					"%",
				);
			});
		});

		design::group(ui, &tr("accessibility-chat-group"), |ui| {
			design::switch(
				ui,
				"accessibility-show-send-button",
				Some("accessibility-show-send-button-description"),
				&mut self.accessibility.show_send_button,
			);
			design::card_divider(ui);
			design::switch(
				ui,
				"accessibility-preview-markdown",
				Some("accessibility-preview-markdown-description"),
				&mut self.accessibility.preview_markdown,
			);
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
			self.accessibility = AccessibilityPreferences::default();
			design::set_high_contrast(false);
			design::apply(ui.ctx());
		}
		next.sanitize();
		if next != *self.power_modules {
			self.power_modules = std::sync::Arc::new(next);
			self.power_modules_changed = true;
			self.sync_power_modules_runtime(ui.ctx());
		}
	}
}
