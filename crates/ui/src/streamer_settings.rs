//! Streamer Mode settings page with master switch, auto-detection, granular redaction,
//! and quick keybind navigation.
use crate::{MessagingUi, design, i18n::translate as tr, icons};
use egui::RichText;
use model::{KeybindAction, PowerModuleId};

impl MessagingUi {
	pub(super) fn streamer_mode_settings(&mut self, ui: &mut egui::Ui) {
		let colors = design::palette(ui);

		if self.streamer_mode_active() {
			egui::Frame::new()
				.fill(design::mix(colors.accent, colors.raised, 0.22))
				.stroke(egui::Stroke::new(1.0, colors.accent.gamma_multiply(0.55)))
				.corner_radius(8)
				.inner_margin(egui::Margin::symmetric(14, 10))
				.show(ui, |ui| {
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 10.0;
						icons::inline(ui, icons::Icon::ShieldWarning, 18.0, colors.accent);
						ui.vertical(|ui| {
							ui.spacing_mut().item_spacing.y = 2.0;
							ui.label(
								design::semibold(ui, tr("streamer-status-active"), 14.0)
									.color(colors.text_strong),
							);
							ui.label(
								RichText::new(tr("streamer-status-active-detail"))
									.size(12.5)
									.color(colors.muted),
							);
						});
					});
				});
		}

		design::group(ui, &tr("streamer-general-group"), |ui| {
			let mut enabled = self.power_modules.is_enabled(PowerModuleId::StreamerMode);
			if design::switch(
				ui,
				"streamer-enable",
				Some("streamer-enable-description"),
				&mut enabled,
			)
			.changed()
			{
				self.set_power_module_enabled(PowerModuleId::StreamerMode, enabled);
				if enabled {
					self.streamer_mode_stream_dismissed = false;
				}
				self.sync_power_modules_runtime(ui.ctx());
			}
			design::card_divider(ui);
			let mut auto_detect = self.streamer_mode.streamer_auto_detect
				|| self
					.power_modules
					.is_enabled(PowerModuleId::StreamerModeOnStream);
			if design::switch(
				ui,
				"streamer-auto-detect",
				Some("streamer-auto-detect-description"),
				&mut auto_detect,
			)
			.changed()
			{
				self.streamer_mode.streamer_auto_detect = auto_detect;
				self.set_power_module_enabled(PowerModuleId::StreamerModeOnStream, auto_detect);
				if auto_detect {
					self.streamer_mode_stream_dismissed = false;
				}
				self.sync_power_modules_runtime(ui.ctx());
			}
		});

		design::group(ui, &tr("streamer-options-group"), |ui| {
			design::switch(
				ui,
				"streamer-hide-personal",
				Some("streamer-hide-personal-description"),
				&mut self.streamer_mode.streamer_hide_personal,
			);
			design::card_divider(ui);
			design::switch(
				ui,
				"streamer-hide-invites",
				Some("streamer-hide-invites-description"),
				&mut self.streamer_mode.streamer_hide_invites,
			);
			design::card_divider(ui);
			design::switch(
				ui,
				"streamer-disable-sounds",
				Some("streamer-disable-sounds-description"),
				&mut self.streamer_mode.streamer_disable_sounds,
			);
			design::card_divider(ui);
			design::switch(
				ui,
				"streamer-disable-notifications",
				Some("streamer-disable-notifications-description"),
				&mut self.streamer_mode.streamer_disable_notifications,
			);
			design::card_divider(ui);
			design::switch(
				ui,
				"streamer-hide-links",
				Some("streamer-hide-links-description"),
				&mut self.streamer_mode.streamer_hide_links,
			);
		});

		design::group(ui, &tr("streamer-shortcut-group"), |ui| {
			let chord_text = self
				.keybinds
				.chords(KeybindAction::ToggleStreamerMode)
				.next()
				.map(crate::keybinds::format_chord)
				.unwrap_or_else(|| tr("streamer-shortcut-unassigned"));
			design::row(
				ui,
				"streamer-shortcut-label",
				Some("streamer-shortcut-description"),
				|ui| {
					egui::Frame::new()
						.fill(colors.base)
						.stroke(egui::Stroke::new(1.0, colors.border))
						.corner_radius(6)
						.inner_margin(egui::Margin::symmetric(10, 4))
						.show(ui, |ui| {
							ui.label(
								design::medium(ui, &chord_text, 12.5).color(colors.text_strong),
							);
						});
					if design::button(
						ui,
						&tr("streamer-open-keybinds"),
						design::ButtonKind::Outline,
					)
					.clicked()
					{
						self.open_keybinds_settings();
					}
				},
			);
		});
	}
}
