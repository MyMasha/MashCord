//! Native Rust "Modules & Tweaks" runtime publication, `InterfaceTweak` bridge, and settings UI.
use crate::{design, icons};
use egui::{Color32, RichText};
use model::{ModuleCategory, ModuleOrigin, PowerModuleId, PowerModulesConfig};
use std::sync::{Arc, LazyLock};

const KEY: &str = "power-modules-config";

static DEFAULT_CONFIG: LazyLock<Arc<PowerModulesConfig>> =
	LazyLock::new(|| Arc::new(PowerModulesConfig::default()));

/// Publishes this frame's active [`PowerModulesConfig`] into `ctx` for fast widget reads.
pub(crate) fn publish(ctx: &egui::Context, config: &Arc<PowerModulesConfig>) {
	ctx.data_mut(|data| data.insert_temp(egui::Id::unique(KEY), config.clone()));
}

/// Fast per-frame check for whether a native module is currently switched on.
pub fn enabled(ctx: &egui::Context, id: PowerModuleId) -> bool {
	ctx.data(|data| {
		data.get_temp::<Arc<PowerModulesConfig>>(egui::Id::unique(KEY))
			.map_or_else(|| id.default_enabled(), |cfg| cfg.is_enabled(id))
	})
}

/// Returns the active frame's [`PowerModulesConfig`] (or the shared default if not yet published).
pub fn config(ctx: &egui::Context) -> Arc<PowerModulesConfig> {
	ctx.data(|data| {
		data.get_temp::<Arc<PowerModulesConfig>>(egui::Id::unique(KEY))
			.unwrap_or_else(|| DEFAULT_CONFIG.clone())
	})
}

/// Maps each host [`extensions::InterfaceTweak`] to its immediate native Rust module toggle.
/// `HiddenBlockedMessages` is already controlled natively by Chat's blocked-message preference.
pub(crate) const fn native_module_for_tweak(
	tweak: extensions::InterfaceTweak,
) -> Option<PowerModuleId> {
	match tweak {
		extensions::InterfaceTweak::StaticTypingIndicator => Some(PowerModuleId::NoTypingAnimation),
		extensions::InterfaceTweak::PlainProfiles => Some(PowerModuleId::NoProfileThemes),
		extensions::InterfaceTweak::ExpandedRoles => Some(PowerModuleId::AlwaysExpandRoles),
		extensions::InterfaceTweak::HiddenRequestCounts => Some(PowerModuleId::NoPendingCount),
		extensions::InterfaceTweak::OnePingPerDirectMessage => Some(PowerModuleId::OnePingPerDM),
		extensions::InterfaceTweak::LargeStreamPreview => Some(PowerModuleId::BiggerStreamPreview),
		extensions::InterfaceTweak::DoubleClickReplyEdit => {
			Some(PowerModuleId::DoubleClickReplyEdit)
		}
		extensions::InterfaceTweak::HiddenProfileNotes => Some(PowerModuleId::HideProfileNotes),
		extensions::InterfaceTweak::HiddenBlockedMessages => None,
	}
}

/// UI filter and inline-editor state for Settings > Modules & Tweaks.
#[derive(Default)]
pub(crate) struct PageState {
	pub query: String,
	pub category: Option<ModuleCategory>,
	pub open_message_logs: bool,
	new_replace_find: String,
	new_replace_with: String,
	new_keyword: String,
}

/// Case-insensitive matcher across a module's display name, description, key, origin and category.
pub(crate) fn matches_module(id: PowerModuleId, query_lower: &str) -> bool {
	if query_lower.is_empty() {
		return true;
	}
	id.name().to_lowercase().contains(query_lower)
		|| id.description().to_lowercase().contains(query_lower)
		|| id.key().contains(query_lower)
		|| id.origin().label().to_lowercase().contains(query_lower)
		|| id.category().label().to_lowercase().contains(query_lower)
}

/// Returns the modules currently visible for `state`, in stable registry order.
pub(crate) fn filtered_modules(state: &PageState) -> Vec<PowerModuleId> {
	let query_lower = state.query.trim().to_lowercase();
	PowerModuleId::ALL
		.iter()
		.copied()
		.filter(|&id| {
			state
				.category
				.is_none_or(|category| id.category() == category)
				&& matches_module(id, &query_lower)
		})
		.collect()
}

/// Renders the Settings > Modules & Tweaks page. Returns `true` when `config` changed.
pub(crate) fn show_settings_page(
	ui: &mut egui::Ui,
	state: &mut PageState,
	config: &mut PowerModulesConfig,
) -> bool {
	let colors = design::palette(ui);
	let mut changed = false;

	let active_count = config.enabled_count();
	let total_count = PowerModuleId::ALL.len();
	let has_changes = *config != PowerModulesConfig::default();

	// Summary bar with active counter and Reset all button.
	design::card(ui, |ui| {
		ui.horizontal(|ui| {
			ui.vertical(|ui| {
				ui.spacing_mut().item_spacing.y = 2.0;
				ui.label(
					design::semibold(
						ui,
						format!("{active_count} / {total_count} modules active"),
						15.0,
					)
					.color(colors.text_strong),
				);
				ui.label(
					RichText::new(
						"Built natively in Rust — toggle individually without JS plugin overhead.",
					)
					.size(12.5)
					.color(colors.muted),
				);
			});
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				if ui
					.add_enabled_ui(has_changes, |ui| {
						design::button(ui, "Reset all to defaults", design::ButtonKind::Outline)
					})
					.inner
					.clicked()
				{
					config.reset_all();
					changed = true;
				}
			});
		});
	});

	// Search input.
	egui::Frame::new()
		.fill(colors.raised)
		.stroke(egui::Stroke::new(1.0, colors.border))
		.corner_radius(6)
		.inner_margin(egui::Margin::symmetric(10, 6))
		.show(ui, |ui| {
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 8.0;
				icons::inline(ui, icons::Icon::Search, 16.0, colors.muted);
				let clear_reserve = if state.query.is_empty() { 0.0 } else { 56.0 };
				ui.add(
					egui::TextEdit::singleline(&mut state.query)
						.align(egui::Align2::LEFT_CENTER)
						.hint_text("Search modules, tweaks, Vencord, BetterDiscord, Equicord…")
						.char_limit(64)
						.frame(egui::Frame::NONE)
						.desired_width((ui.available_width() - clear_reserve).max(120.0)),
				);
				if !state.query.is_empty() && filter_pill(ui, "Clear", false, colors).clicked() {
					state.query.clear();
				}
			});
		});

	// Category filter bar (All + 8 categories).
	ui.horizontal_wrapped(|ui| {
		ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
		if filter_pill(ui, "All", state.category.is_none(), colors).clicked() {
			state.category = None;
		}
		for &category in ModuleCategory::ALL {
			let selected = state.category == Some(category);
			if filter_pill(ui, category.label(), selected, colors).clicked() {
				state.category = Some(category);
			}
		}
	});

	let visible = filtered_modules(state);
	if visible.is_empty() {
		design::empty_state(
			ui,
			icons::Icon::Search,
			"No matching modules",
			"Try a different keyword or switch back to All categories.",
		);
		return changed;
	}

	let categories: Vec<ModuleCategory> = match state.category {
		Some(category) => vec![category],
		None => ModuleCategory::ALL.to_vec(),
	};

	for category in categories {
		let group: Vec<PowerModuleId> = visible
			.iter()
			.copied()
			.filter(|id| id.category() == category)
			.collect();
		if group.is_empty() {
			continue;
		}
		let group_active = group.iter().filter(|&&id| config.is_enabled(id)).count();
		let heading = if group_active > 0 {
			format!("{} · {group_active}/{}", category.label(), group.len())
		} else {
			format!("{} · {}", category.label(), group.len())
		};
		ui.add_space(4.0);
		ui.label(design::eyebrow(ui, heading, colors.muted));
		design::card(ui, |ui| {
			for (index, id) in group.iter().copied().enumerate() {
				if index > 0 {
					design::card_divider(ui);
				}
				let mut on = config.is_enabled(id);
				if module_toggle_row(ui, id, &mut on, colors).changed() {
					config.set_enabled(id, on);
					changed = true;
				}
				if on && show_inline_module_options(ui, state, id, config, colors) {
					changed = true;
				}
			}
		});
	}

	changed
}

fn filter_pill(
	ui: &mut egui::Ui,
	label: &str,
	selected: bool,
	colors: design::Palette,
) -> egui::Response {
	let text_color = if selected {
		colors.accent_text
	} else {
		colors.text
	};
	let galley = ui.painter().layout_no_wrap(
		label.to_owned(),
		egui::FontId::new(13.0, design::medium_family(ui.ctx())),
		text_color,
	);
	let size = egui::vec2((galley.size().x + 20.0).max(44.0), 28.0);
	let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
	response.widget_info(|| {
		egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, label)
	});
	let fill = if selected {
		colors.accent
	} else if response.hovered() {
		colors.hover
	} else {
		colors.raised
	};
	ui.painter().rect_filled(rect, 14, fill);
	if !selected {
		ui.painter().rect_stroke(
			rect,
			14,
			egui::Stroke::new(1.0, colors.border),
			egui::StrokeKind::Inside,
		);
	}
	if response.has_focus() {
		ui.painter().rect_stroke(
			rect.expand(2.0),
			16,
			egui::Stroke::new(2.0, colors.accent),
			egui::StrokeKind::Outside,
		);
	}
	ui.painter().galley(
		egui::pos2(
			rect.center().x - galley.size().x / 2.0,
			rect.center().y - galley.size().y / 2.0,
		),
		galley,
		text_color,
	);
	response
}

fn origin_badge_colors(origin: ModuleOrigin, colors: design::Palette) -> (Color32, Color32) {
	let tint = match origin {
		ModuleOrigin::Vencord => colors.accent,
		ModuleOrigin::BetterDiscord => colors.positive,
		ModuleOrigin::Equicord => colors.warning,
		ModuleOrigin::Official => colors.muted,
	};
	let fill = design::mix(colors.raised, tint, 0.22);
	let text = if design::contrast(tint, fill) >= 3.0 {
		tint
	} else {
		colors.text_strong
	};
	(fill, text)
}

fn module_toggle_row(
	ui: &mut egui::Ui,
	id: PowerModuleId,
	enabled: &mut bool,
	colors: design::Palette,
) -> egui::Response {
	let width = ui.available_width();
	let badge_label = id.origin().label();
	let (badge_fill, badge_text) = origin_badge_colors(id.origin(), colors);
	let badge_galley = ui.painter().layout_no_wrap(
		badge_label.to_owned(),
		egui::FontId::new(11.0, design::semibold_family(ui.ctx())),
		badge_text,
	);
	let badge_w = badge_galley.size().x + 12.0;
	let badge_h = 18.0;
	let text_width = (width - 64.0).max(100.0);
	let title_width = (text_width - badge_w - 8.0).max(80.0);

	let title = ui.painter().layout(
		id.name().to_owned(),
		egui::FontId::new(15.0, design::medium_family(ui.ctx())),
		colors.text_strong,
		title_width,
	);
	let detail = ui.painter().layout(
		id.description().to_owned(),
		egui::FontId::proportional(13.0),
		colors.muted,
		text_width,
	);
	let text_height = title.size().y.max(badge_h) + 4.0 + detail.size().y;
	let (rect, mut response) = ui.allocate_exact_size(
		egui::vec2(width, text_height.max(28.0) + 16.0),
		egui::Sense::click(),
	);
	if response.clicked() {
		*enabled = !*enabled;
		response.mark_changed();
	}
	response.widget_info(|| {
		egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *enabled, id.name())
	});

	let painter = ui.painter();
	if response.hovered() {
		painter.rect_filled(rect.expand2(egui::vec2(4.0, 0.0)), 6, colors.hover);
	}

	let top_y = rect.top() + 8.0;
	painter.galley(
		egui::pos2(rect.left(), top_y),
		title.clone(),
		colors.text_strong,
	);

	let badge_rect = egui::Rect::from_min_size(
		egui::pos2(
			(rect.left() + title.size().x + 8.0).min(rect.right() - 52.0 - badge_w),
			top_y + ((title.size().y - badge_h) * 0.5).max(0.0),
		),
		egui::vec2(badge_w, badge_h),
	);
	painter.rect_filled(badge_rect, 9, badge_fill);
	painter.galley(
		egui::pos2(
			badge_rect.center().x - badge_galley.size().x / 2.0,
			badge_rect.center().y - badge_galley.size().y / 2.0,
		),
		badge_galley,
		badge_text,
	);

	let detail_y = top_y + title.size().y.max(badge_h) + 4.0;
	painter.galley(egui::pos2(rect.left(), detail_y), detail, colors.muted);

	let pill = egui::Rect::from_center_size(
		egui::pos2(rect.right() - 20.0, top_y + title.size().y * 0.5),
		egui::vec2(40.0, 24.0),
	);
	let on = ui.ctx().animate_bool_with_time_and_easing(
		response.id.with(("power-module-switch", id.key())),
		*enabled,
		ui.style().animation_time * 1.25,
		egui::emath::easing::cubic_out,
	);
	let fill = colors.base.lerp_to_gamma(colors.accent, on);
	painter.rect_filled(pill, 12, fill);
	painter.rect_stroke(
		pill,
		12,
		egui::Stroke::new(1.0, colors.border.lerp_to_gamma(fill, on)),
		egui::StrokeKind::Inside,
	);
	let knob = egui::pos2(
		egui::lerp((pill.left() + 12.0)..=(pill.right() - 12.0), on),
		pill.center().y,
	);
	painter.circle_filled(knob, 9.0, Color32::WHITE);
	if response.has_focus() {
		painter.rect_stroke(
			pill.expand(3.0),
			15,
			egui::Stroke::new(2.0, colors.accent),
			egui::StrokeKind::Outside,
		);
	}
	response
}

fn show_inline_module_options(
	ui: &mut egui::Ui,
	state: &mut PageState,
	id: PowerModuleId,
	config: &mut PowerModulesConfig,
	colors: design::Palette,
) -> bool {
	let mut changed = false;
	match id {
		PowerModuleId::VolumeBooster => {
			ui.indent(("module-opt", id.key()), |ui| {
				if design::slider_row(
					ui,
					"Max volume ceiling",
					Some("Maximum per-user volume boost percentage."),
					&mut config.volume_booster_max_percent,
					model::power_modules::MIN_VOLUME_BOOSTER_PERCENT
						..=model::power_modules::MAX_VOLUME_BOOSTER_PERCENT,
					"%",
				)
				.changed()
				{
					changed = true;
				}
			});
		}
		PowerModuleId::ServerColumns => {
			ui.indent(("module-opt", id.key()), |ui| {
				if design::slider_row(
					ui,
					"Server rail columns",
					Some("Number of guild icon columns (1 to 4)."),
					&mut config.server_columns,
					model::power_modules::MIN_SERVER_COLUMNS
						..=model::power_modules::MAX_SERVER_COLUMNS,
					"",
				)
				.changed()
				{
					changed = true;
				}
			});
		}
		PowerModuleId::MinimalMode => {
			ui.indent(("module-opt", id.key()), |ui| {
				if design::slider_row(
					ui,
					"Message group spacing",
					Some("Vertical gap between message groups in logical pixels."),
					&mut config.message_group_spacing_px,
					0..=model::power_modules::MAX_MESSAGE_GROUP_SPACING_PX,
					"px",
				)
				.changed()
				{
					changed = true;
				}
				if design::slider_row(
					ui,
					"Color saturation",
					Some("Overall UI saturation scale."),
					&mut config.saturation_percent,
					0..=model::power_modules::MAX_SATURATION_PERCENT,
					"%",
				)
				.changed()
				{
					changed = true;
				}
			});
		}
		PowerModuleId::CustomTimestamps => {
			ui.indent(("module-opt", id.key()), |ui| {
				ui.horizontal(|ui| {
					ui.label(RichText::new("Format").size(13.0).color(colors.muted));
					if design::input(
						ui,
						egui::TextEdit::singleline(&mut config.custom_timestamp_format)
							.char_limit(model::power_modules::MAX_TIMESTAMP_FORMAT_BYTES)
							.hint_text(model::power_modules::DEFAULT_TIMESTAMP_FORMAT)
							.desired_width(180.0),
					)
					.changed()
					{
						changed = true;
					}
				});
			});
		}
		PowerModuleId::ShikiLineNumbers => {
			ui.indent(("module-opt", id.key()), |ui| {
				ui.horizontal(|ui| {
					ui.label(
						RichText::new("Codeblock theme")
							.size(13.0)
							.color(colors.muted),
					);
					if design::input(
						ui,
						egui::TextEdit::singleline(&mut config.codeblock_theme)
							.char_limit(model::power_modules::MAX_CODEBLOCK_THEME_BYTES)
							.hint_text(model::power_modules::DEFAULT_CODEBLOCK_THEME)
							.desired_width(180.0),
					)
					.changed()
					{
						changed = true;
					}
				});
			});
		}
		PowerModuleId::TextReplace => {
			ui.indent(("module-opt", id.key()), |ui| {
				ui.label(
					RichText::new(format!(
						"{} / {} replacement rules",
						config.text_replace_rules.len(),
						model::power_modules::MAX_TEXT_REPLACE_RULES
					))
					.size(12.0)
					.color(colors.muted),
				);
				let mut remove_index = None;
				for (index, (find, replace)) in config.text_replace_rules.iter().enumerate() {
					ui.horizontal(|ui| {
						ui.label(
							RichText::new(format!("{find} → {replace}"))
								.size(13.0)
								.color(colors.text),
						);
						if filter_pill(ui, "Remove", false, colors).clicked() {
							remove_index = Some(index);
						}
					});
				}
				if let Some(index) = remove_index {
					config.text_replace_rules.remove(index);
					changed = true;
				}
				if config.text_replace_rules.len() < model::power_modules::MAX_TEXT_REPLACE_RULES {
					ui.horizontal(|ui| {
						design::input(
							ui,
							egui::TextEdit::singleline(&mut state.new_replace_find)
								.char_limit(model::power_modules::MAX_TEXT_REPLACE_BYTES)
								.hint_text("Find")
								.desired_width(140.0),
						);
						design::input(
							ui,
							egui::TextEdit::singleline(&mut state.new_replace_with)
								.char_limit(model::power_modules::MAX_TEXT_REPLACE_BYTES)
								.hint_text("Replace with")
								.desired_width(140.0),
						);
						if filter_pill(ui, "Add", false, colors).clicked()
							&& !state.new_replace_find.is_empty()
						{
							config.text_replace_rules.push((
								std::mem::take(&mut state.new_replace_find),
								std::mem::take(&mut state.new_replace_with),
							));
							changed = true;
						}
					});
				}
			});
		}
		PowerModuleId::KeywordNotify => {
			ui.indent(("module-opt", id.key()), |ui| {
				ui.label(
					RichText::new(format!(
						"{} / {} keyword patterns",
						config.keyword_notify_patterns.len(),
						model::power_modules::MAX_KEYWORD_PATTERNS
					))
					.size(12.0)
					.color(colors.muted),
				);
				let mut remove_index = None;
				for (index, pattern) in config.keyword_notify_patterns.iter().enumerate() {
					ui.horizontal(|ui| {
						ui.label(RichText::new(pattern).size(13.0).color(colors.text));
						if filter_pill(ui, "Remove", false, colors).clicked() {
							remove_index = Some(index);
						}
					});
				}
				if let Some(index) = remove_index {
					config.keyword_notify_patterns.remove(index);
					changed = true;
				}
				if config.keyword_notify_patterns.len() < model::power_modules::MAX_KEYWORD_PATTERNS
				{
					ui.horizontal(|ui| {
						design::input(
							ui,
							egui::TextEdit::singleline(&mut state.new_keyword)
								.char_limit(model::power_modules::MAX_KEYWORD_PATTERN_BYTES)
								.hint_text("Keyword")
								.desired_width(180.0),
						);
						if filter_pill(ui, "Add", false, colors).clicked()
							&& !state.new_keyword.is_empty()
						{
							config
								.keyword_notify_patterns
								.push(std::mem::take(&mut state.new_keyword));
							changed = true;
						}
					});
				}
			});
		}
		PowerModuleId::MessageLogger => {
			ui.indent(("module-opt", id.key()), |ui| {
				ui.horizontal(|ui| {
					if design::button(ui, "Open Message Logs", design::ButtonKind::Outline)
						.clicked()
					{
						state.open_message_logs = true;
					}
					ui.label(
						RichText::new("Shortcut: Ctrl+Shift+L")
							.size(12.0)
							.color(colors.muted),
					);
				});
			});
		}
		_ => {}
	}
	changed
}

#[cfg(test)]
mod tests {
	use super::*;
	use extensions::InterfaceTweak;

	#[test]
	fn native_toggles_activate_interface_tweaks_without_wasm_plugins() {
		let ctx = egui::Context::default();
		let mut view = crate::MessagingUi::default();
		let mut state = test_support::demo_state();
		let mut frame = |view: &mut crate::MessagingUi| {
			let output = ctx.run_ui(Default::default(), |ui| {
				view.show(ui, &mut state);
			});
			output.drop_without_applying_deltas();
		};

		frame(&mut view);
		for &(tweak, module) in &[
			(
				InterfaceTweak::StaticTypingIndicator,
				PowerModuleId::NoTypingAnimation,
			),
			(
				InterfaceTweak::PlainProfiles,
				PowerModuleId::NoProfileThemes,
			),
			(
				InterfaceTweak::ExpandedRoles,
				PowerModuleId::AlwaysExpandRoles,
			),
			(
				InterfaceTweak::HiddenRequestCounts,
				PowerModuleId::NoPendingCount,
			),
			(
				InterfaceTweak::OnePingPerDirectMessage,
				PowerModuleId::OnePingPerDM,
			),
			(
				InterfaceTweak::LargeStreamPreview,
				PowerModuleId::BiggerStreamPreview,
			),
			(
				InterfaceTweak::DoubleClickReplyEdit,
				PowerModuleId::DoubleClickReplyEdit,
			),
			(
				InterfaceTweak::HiddenProfileNotes,
				PowerModuleId::HideProfileNotes,
			),
		] {
			assert!(!crate::interface_tweaks::on(&ctx, tweak));
			assert!(!view.interface_tweak_on(tweak));
			assert!(!enabled(&ctx, module));
		}

		// Enable native modules directly with zero Wasm plugins installed.
		view.set_power_module_enabled(PowerModuleId::AlwaysExpandRoles, true);
		view.set_power_module_enabled(PowerModuleId::NoProfileThemes, true);
		view.set_power_module_enabled(PowerModuleId::NoTypingAnimation, true);
		view.set_power_module_enabled(PowerModuleId::OnePingPerDM, true);
		frame(&mut view);

		assert!(crate::interface_tweaks::on(
			&ctx,
			InterfaceTweak::ExpandedRoles
		));
		assert!(crate::interface_tweaks::on(
			&ctx,
			InterfaceTweak::PlainProfiles
		));
		assert!(crate::interface_tweaks::on(
			&ctx,
			InterfaceTweak::StaticTypingIndicator
		));
		assert!(crate::interface_tweaks::on(
			&ctx,
			InterfaceTweak::OnePingPerDirectMessage
		));
		assert!(view.interface_tweak_on(InterfaceTweak::OnePingPerDirectMessage));
		assert!(!crate::interface_tweaks::on(
			&ctx,
			InterfaceTweak::HiddenProfileNotes
		));
		assert!(config(&ctx).is_enabled(PowerModuleId::AlwaysExpandRoles));

		// Switching off turns the bridged InterfaceTweak off on the next frame.
		view.set_power_module_enabled(PowerModuleId::AlwaysExpandRoles, false);
		frame(&mut view);
		assert!(!crate::interface_tweaks::on(
			&ctx,
			InterfaceTweak::ExpandedRoles
		));
		assert!(crate::interface_tweaks::on(
			&ctx,
			InterfaceTweak::PlainProfiles
		));
	}

	#[test]
	fn settings_page_renders_and_filters_by_query_and_category() {
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut page_state = PageState::default();
		let mut cfg = PowerModulesConfig::default();
		cfg.set_enabled(PowerModuleId::VolumeBooster, true);

		assert_eq!(
			filtered_modules(&page_state).len(),
			PowerModuleId::ALL.len()
		);

		let render = |page_state: &mut PageState, cfg: &mut PowerModulesConfig| {
			let mut changed = false;
			let mut output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(720.0, 900.0),
					)),
					..Default::default()
				},
				|ui| {
					changed = show_settings_page(ui, page_state, cfg);
				},
			);
			output.textures_delta.clear();
			changed
		};

		assert!(!render(&mut page_state, &mut cfg));

		// Search query narrows to the exact matching module.
		page_state.query = "Always Expand Roles".into();
		assert_eq!(
			filtered_modules(&page_state),
			vec![PowerModuleId::AlwaysExpandRoles]
		);
		assert!(!render(&mut page_state, &mut cfg));

		// Category filter narrows to only Voice modules.
		page_state.query.clear();
		page_state.category = Some(ModuleCategory::Voice);
		let voice_only = filtered_modules(&page_state);
		assert!(!voice_only.is_empty());
		assert!(
			voice_only
				.iter()
				.all(|id| id.category() == ModuleCategory::Voice)
		);
		assert!(!render(&mut page_state, &mut cfg));

		// Empty result search renders empty state cleanly.
		page_state.query = "zzznomatchzzz".into();
		assert!(filtered_modules(&page_state).is_empty());
		assert!(!render(&mut page_state, &mut cfg));
	}
}
