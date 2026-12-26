//! Native Rust "Modules & Tweaks" runtime publication, `InterfaceTweak` bridge, and settings UI.
use crate::{design, icons};
use egui::{Color32, RichText};
use model::{ModuleCategory, ModuleOrigin, PowerModuleId, PowerModulesConfig};
use std::sync::{Arc, LazyLock};

const KEY: &str = "power-modules-config";

static DEFAULT_CONFIG: LazyLock<Arc<PowerModulesConfig>> =
	LazyLock::new(|| Arc::new(PowerModulesConfig::default()));

thread_local! {
	static CONFIG_CACHE: std::cell::RefCell<Option<(egui::Context, Arc<PowerModulesConfig>)>> =
		const { std::cell::RefCell::new(None) };
	static TWEAKS_CACHE: std::cell::RefCell<
		Option<(
			egui::Context,
			Arc<std::collections::BTreeSet<extensions::InterfaceTweak>>,
		)>,
	> = const { std::cell::RefCell::new(None) };
}

/// Publishes this frame's active [`PowerModulesConfig`] into `ctx` for fast widget reads.
pub(crate) fn publish(ctx: &egui::Context, config: &Arc<PowerModulesConfig>) {
	let key = egui::Id::unique(KEY);
	let unchanged = CONFIG_CACHE.with(|cache| {
		let mut cache = cache.borrow_mut();
		if let Some((cached_ctx, cached_cfg)) = &*cache
			&& cached_ctx == ctx
			&& Arc::ptr_eq(cached_cfg, config)
		{
			return true;
		}
		*cache = Some((ctx.clone(), config.clone()));
		false
	});
	if !unchanged {
		let ctx_unchanged = ctx.data(|data| {
			data.get_temp::<Arc<PowerModulesConfig>>(key)
				.is_some_and(|existing| Arc::ptr_eq(&existing, config))
		});
		if !ctx_unchanged {
			ctx.data_mut(|data| data.insert_temp(key, config.clone()));
		}
	}
}

/// Fast per-frame check for whether a native module is currently switched on.
pub fn enabled(ctx: &egui::Context, id: PowerModuleId) -> bool {
	if let Some(value) = CONFIG_CACHE.with(|cache| {
		cache
			.borrow()
			.as_ref()
			.and_then(|(cached_ctx, cfg)| (cached_ctx == ctx).then(|| cfg.is_enabled(id)))
	}) {
		return value;
	}
	ctx.data(|data| {
		data.get_temp::<Arc<PowerModulesConfig>>(egui::Id::unique(KEY))
			.map_or_else(|| id.default_enabled(), |cfg| cfg.is_enabled(id))
	})
}

/// Returns the active frame's [`PowerModulesConfig`] (or the shared default if not yet published).
pub fn config(ctx: &egui::Context) -> Arc<PowerModulesConfig> {
	if let Some(cfg) = CONFIG_CACHE.with(|cache| {
		cache
			.borrow()
			.as_ref()
			.and_then(|(cached_ctx, cfg)| (cached_ctx == ctx).then(|| Arc::clone(cfg)))
	}) {
		return cfg;
	}
	ctx.data(|data| {
		data.get_temp::<Arc<PowerModulesConfig>>(egui::Id::unique(KEY))
			.unwrap_or_else(|| DEFAULT_CONFIG.clone())
	})
}

/// Whether global Reduced Motion is active for this frame.
pub fn reduced_motion(ctx: &egui::Context) -> bool {
	enabled(ctx, PowerModuleId::ReducedMotion)
}

/// Whether Developer Mode (Copy ID actions in context menus) is active for this frame.
pub fn developer_mode(ctx: &egui::Context) -> bool {
	enabled(ctx, PowerModuleId::DeveloperMode)
}

/// How role colors are displayed beside author and member names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoleDotMode {
	/// Tint the author/member name directly with their role color.
	NameOnly,
	/// Show a colored circular role dot beside a default-colored name.
	DotOnly,
	/// Show both a clickable colored role dot (copying `#RRGGBB`) and a role-colored name.
	DotAndName,
}

/// Resolves the active role color display mode from `PowerModuleId::{RoleDot, BetterRoleDot}`.
pub fn role_dot_mode(ctx: &egui::Context) -> RoleDotMode {
	if enabled(ctx, PowerModuleId::BetterRoleDot) {
		RoleDotMode::DotAndName
	} else if enabled(ctx, PowerModuleId::RoleDot) {
		RoleDotMode::DotOnly
	} else {
		RoleDotMode::NameOnly
	}
}

const TWEAKS_KEY: &str = "interface-tweaks";

/// Clears session-scoped caches for power modules and plugin interface tweaks.
pub(crate) fn clear_session_caches(ctx: &egui::Context) {
	CONFIG_CACHE.with(|cache| *cache.borrow_mut() = None);
	TWEAKS_CACHE.with(|cache| *cache.borrow_mut() = None);
	ctx.data_mut(|data| {
		data.remove::<Arc<std::collections::BTreeSet<extensions::InterfaceTweak>>>(
			egui::Id::unique(TWEAKS_KEY),
		);
	});
}

/// Publishes this frame's plugin interface tweaks for [`tweak_on`] to read.
pub(crate) fn publish_tweaks(
	ctx: &egui::Context,
	tweaks: &Arc<std::collections::BTreeSet<extensions::InterfaceTweak>>,
) {
	let key = egui::Id::unique(TWEAKS_KEY);
	let unchanged = TWEAKS_CACHE.with(|cache| {
		let mut cache = cache.borrow_mut();
		if let Some((cached_ctx, cached_tweaks)) = &*cache
			&& cached_ctx == ctx
			&& Arc::ptr_eq(cached_tweaks, tweaks)
		{
			return true;
		}
		*cache = Some((ctx.clone(), tweaks.clone()));
		false
	});
	if !unchanged {
		let ctx_unchanged = ctx.data(|data| {
			data.get_temp::<Arc<std::collections::BTreeSet<extensions::InterfaceTweak>>>(key)
				.is_some_and(|existing| Arc::ptr_eq(&existing, tweaks))
		});
		if !ctx_unchanged {
			ctx.data_mut(|data| data.insert_temp(key, tweaks.clone()));
		}
	}
}

/// Whether an enabled plugin or native module toggle switched `tweak` on.
pub(crate) fn tweak_on(ctx: &egui::Context, tweak: extensions::InterfaceTweak) -> bool {
	let plugin_on = if let Some(on) = TWEAKS_CACHE.with(|cache| {
		cache.borrow().as_ref().and_then(|(cached_ctx, tweaks)| {
			(cached_ctx == ctx).then(|| !tweaks.is_empty() && tweaks.contains(&tweak))
		})
	}) {
		on
	} else {
		ctx.data(|data| {
			data.get_temp::<Arc<std::collections::BTreeSet<extensions::InterfaceTweak>>>(
				egui::Id::unique(TWEAKS_KEY),
			)
			.is_some_and(|tweaks| !tweaks.is_empty() && tweaks.contains(&tweak))
		})
	};
	plugin_on || native_module_for_tweak(tweak).is_some_and(|module| enabled(ctx, module))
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
					let current_label = design::CODEBLOCK_THEMES
						.iter()
						.find(|(key, _)| key.eq_ignore_ascii_case(&config.codeblock_theme))
						.map_or("Default", |(_, label)| *label);
					design::Select::from_id_salt("shiki-codeblock-theme")
						.width(160.0)
						.selected_text(current_label)
						.show_ui(ui, |ui| {
							for &(key, label) in design::CODEBLOCK_THEMES {
								let selected = if key == "default" {
									config.codeblock_theme.eq_ignore_ascii_case("default")
										|| config.codeblock_theme.eq_ignore_ascii_case("auto")
								} else {
									config.codeblock_theme.eq_ignore_ascii_case(key)
								};
								if ui.selectable_label(selected, label).clicked() && !selected {
									config.codeblock_theme = key.to_owned();
									changed = true;
								}
							}
						});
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
		PowerModuleId::TranslateInline => {
			ui.indent(("module-opt", id.key()), |ui| {
				ui.horizontal(|ui| {
					ui.label(
						RichText::new("Target language")
							.size(13.0)
							.color(colors.muted),
					);
					if design::input(
						ui,
						egui::TextEdit::singleline(&mut config.translate_inline.target_lang)
							.char_limit(model::power_modules::MAX_TRANSLATE_LANG_BYTES)
							.hint_text(model::power_modules::DEFAULT_TRANSLATE_TARGET_LANG)
							.desired_width(96.0),
					)
					.changed()
					{
						changed = true;
					}
				});
			});
		}
		PowerModuleId::CustomRpcNative => {
			ui.indent(("module-opt", id.key()), |ui| {
				for (label, field, hint) in [
					(
						"Activity name",
						&mut config.custom_rpc_native.app_name,
						"Playing MashCord",
					),
					(
						"Details",
						&mut config.custom_rpc_native.details,
						"Optional top line",
					),
					(
						"State",
						&mut config.custom_rpc_native.state,
						"Optional second line",
					),
				] {
					ui.horizontal(|ui| {
						ui.label(RichText::new(label).size(13.0).color(colors.muted));
						if design::input(
							ui,
							egui::TextEdit::singleline(field)
								.char_limit(model::power_modules::MAX_CUSTOM_RPC_FIELD_CHARS)
								.hint_text(hint)
								.desired_width(220.0),
						)
						.changed()
						{
							changed = true;
						}
					});
				}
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
			assert!(!tweak_on(&ctx, tweak));
			assert!(!view.interface_tweak_on(tweak));
			assert!(!enabled(&ctx, module));
		}

		// Enable native modules directly with zero Wasm plugins installed.
		view.set_power_module_enabled(PowerModuleId::AlwaysExpandRoles, true);
		view.set_power_module_enabled(PowerModuleId::NoProfileThemes, true);
		view.set_power_module_enabled(PowerModuleId::NoTypingAnimation, true);
		view.set_power_module_enabled(PowerModuleId::OnePingPerDM, true);
		frame(&mut view);

		assert!(tweak_on(&ctx, InterfaceTweak::ExpandedRoles));
		assert!(tweak_on(&ctx, InterfaceTweak::PlainProfiles));
		assert!(tweak_on(&ctx, InterfaceTweak::StaticTypingIndicator));
		assert!(tweak_on(&ctx, InterfaceTweak::OnePingPerDirectMessage));
		assert!(view.interface_tweak_on(InterfaceTweak::OnePingPerDirectMessage));
		assert!(!tweak_on(&ctx, InterfaceTweak::HiddenProfileNotes));
		assert!(config(&ctx).is_enabled(PowerModuleId::AlwaysExpandRoles));

		// Switching off turns the bridged InterfaceTweak off on the next frame.
		view.set_power_module_enabled(PowerModuleId::AlwaysExpandRoles, false);
		frame(&mut view);
		assert!(!tweak_on(&ctx, InterfaceTweak::ExpandedRoles));
		assert!(tweak_on(&ctx, InterfaceTweak::PlainProfiles));
	}

	/// Checks that tweaks set on the client reach widgets through a full frame, and that
	/// clearing them switches them off on the next frame.
	#[test]
	fn client_frame_publishes_and_clears_plugin_tweaks() {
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
		assert!(!tweak_on(&ctx, InterfaceTweak::ExpandedRoles));
		view.set_interface_tweaks(
			[InterfaceTweak::ExpandedRoles, InterfaceTweak::PlainProfiles].into(),
		);
		frame(&mut view);
		assert!(tweak_on(&ctx, InterfaceTweak::ExpandedRoles));
		assert!(tweak_on(&ctx, InterfaceTweak::PlainProfiles));
		assert!(!tweak_on(&ctx, InterfaceTweak::StaticTypingIndicator));
		view.set_interface_tweaks(std::collections::BTreeSet::new());
		frame(&mut view);
		assert!(!tweak_on(&ctx, InterfaceTweak::ExpandedRoles));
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

	fn collect_labels(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect, Color32)>) {
		match shape {
			egui::Shape::Text(text) => {
				let color = text
					.galley
					.rows
					.first()
					.and_then(|row| row.row.visuals.mesh.vertices.first())
					.map_or(text.fallback_color, |v| v.color);
				out.push((
					text.galley.job.text.clone(),
					text.galley.rect.translate(text.pos.to_vec2()),
					color,
				));
			}
			egui::Shape::Vec(shapes) => {
				for shape in shapes {
					collect_labels(shape, out);
				}
			}
			_ => {}
		}
	}

	fn collect_circles(shape: &egui::Shape, out: &mut Vec<(egui::Pos2, f32, Color32)>) {
		match shape {
			egui::Shape::Circle(circle) => out.push((circle.center, circle.radius, circle.fill)),
			egui::Shape::Vec(shapes) => {
				for shape in shapes {
					collect_circles(shape, out);
				}
			}
			_ => {}
		}
	}

	#[test]
	fn reduced_motion_freezes_animations_and_preserves_gif_preference() {
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut view = crate::MessagingUi::default();
		let mut state = test_support::demo_state();
		let mut frame = |view: &mut crate::MessagingUi| {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(960.0, 640.0),
					)),
					..Default::default()
				},
				|ui| {
					view.show(ui, &mut state);
				},
			);
			output.drop_without_applying_deltas();
		};

		frame(&mut view);
		assert!(!reduced_motion(&ctx));
		assert!(ctx.style_of(egui::Theme::Dark).animation_time > 0.0);
		assert!(view.avatars.animate_gifs);
		assert!(view.reading_preferences.animate_gifs);
		assert!(view.reading_preferences.smooth_scrolling);
		assert!(!view.timeline.instant_scrolling);

		// Enable ReducedMotion: transitions, GIF playback, and smooth scroll freeze without
		// destroying the user's saved ReadingPreferences.
		view.set_power_module_enabled(PowerModuleId::ReducedMotion, true);
		frame(&mut view);
		assert!(reduced_motion(&ctx));
		assert_eq!(ctx.style_of(egui::Theme::Dark).animation_time, 0.0);
		assert_eq!(ctx.style_of(egui::Theme::Light).animation_time, 0.0);
		assert!(!view.avatars.animate_gifs);
		assert!(view.timeline.instant_scrolling);
		assert!(view.reading_preferences.animate_gifs);
		assert!(view.reading_preferences.smooth_scrolling);

		// Disable ReducedMotion: transitions and GIF animation restore cleanly.
		view.set_power_module_enabled(PowerModuleId::ReducedMotion, false);
		frame(&mut view);
		assert!(!reduced_motion(&ctx));
		assert!(ctx.style_of(egui::Theme::Dark).animation_time > 0.0);
		assert!(view.avatars.animate_gifs);
		assert!(!view.timeline.instant_scrolling);
	}

	#[test]
	fn role_dot_and_better_role_dot_paint_dots_and_copy_hex_with_toast() {
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let user = model::User {
			id: model::Id(42),
			name: "Alice".into(),
			avatar: None,
			webhook: false,
			kind: model::AccountKind::Human,
			discriminator: 0,
			primary_guild: None,
			cosmetics: None,
		};
		let role = model::server_roles::Colors {
			primary: 0xE67E22,
			secondary: None,
			tertiary: None,
		};
		let bg = design::palette_for(&ctx).chat;
		let default_text = design::palette_for(&ctx).text_strong;
		let expected_role_text = design::role_name_color(role.primary, bg, default_text);

		let render = |cfg: &PowerModulesConfig, events: Vec<egui::Event>| {
			publish(&ctx, &Arc::new(cfg.clone()));
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(320.0, 80.0),
					)),
					events,
					..Default::default()
				},
				|ui| {
					ui.horizontal(|ui| {
						crate::account_badge::name(
							ui,
							&user,
							"Alice",
							15.5,
							(default_text, Some(role), bg),
							egui::Sense::click(),
							0.0,
						);
					});
				},
			);
			let mut circles = Vec::new();
			let mut labels = Vec::new();
			for clipped in &output.shapes {
				collect_circles(&clipped.shape, &mut circles);
				collect_labels(&clipped.shape, &mut labels);
			}
			let copied: Vec<String> = output
				.platform_output
				.commands
				.iter()
				.filter_map(|cmd| match cmd {
					egui::OutputCommand::CopyText(text) => Some(text.clone()),
					_ => None,
				})
				.collect();
			output.drop_without_applying_deltas();
			(circles, labels, copied)
		};

		// 1. Default (Color Name): no 8px role dot, name tinted with role color.
		let cfg = PowerModulesConfig::default();
		let (circles, labels, _) = render(&cfg, vec![]);
		assert!(circles.is_empty());
		let alice = labels.iter().find(|(t, _, _)| t == "Alice").unwrap();
		assert_eq!(alice.2, expected_role_text);

		// 2. RoleDot: 8px (radius 4.0) colored dot painted, name kept in default text_strong.
		let mut role_dot_cfg = PowerModulesConfig::default();
		role_dot_cfg.set_enabled(PowerModuleId::RoleDot, true);
		let (circles, labels, _) = render(&role_dot_cfg, vec![]);
		let dot = circles
			.iter()
			.find(|(_, radius, _)| (*radius - 4.0).abs() < 0.01)
			.expect("RoleDot must paint an 8px diameter dot");
		assert_eq!(dot.2, Color32::from_rgb(0xE6, 0x7E, 0x22));
		let alice = labels.iter().find(|(t, _, _)| t == "Alice").unwrap();
		assert_eq!(alice.2, default_text);

		// 3. BetterRoleDot: BOTH 8px colored dot AND tinted name, click copies #RRGGBB + queues toast.
		let mut better_cfg = PowerModulesConfig::default();
		better_cfg.set_enabled(PowerModuleId::BetterRoleDot, true);
		let (circles, labels, _) = render(&better_cfg, vec![]);
		let dot = circles
			.iter()
			.find(|(_, radius, _)| (*radius - 4.0).abs() < 0.01)
			.expect("BetterRoleDot must paint an 8px diameter dot");
		let alice = labels.iter().find(|(t, _, _)| t == "Alice").unwrap();
		assert_eq!(alice.2, expected_role_text);

		let dot_center = dot.0;
		let (_, _, _) = render(
			&better_cfg,
			vec![
				egui::Event::PointerMoved(dot_center),
				egui::Event::PointerButton {
					pos: dot_center,
					button: egui::PointerButton::Primary,
					pressed: true,
					modifiers: egui::Modifiers::NONE,
				},
			],
		);
		let (_, _, copied) = render(
			&better_cfg,
			vec![
				egui::Event::PointerMoved(dot_center),
				egui::Event::PointerButton {
					pos: dot_center,
					button: egui::PointerButton::Primary,
					pressed: false,
					modifiers: egui::Modifiers::NONE,
				},
			],
		);
		assert_eq!(copied, vec!["#E67E22".to_owned()]);
		let mut toasts = crate::toasts::Toasts::default();
		toasts.drain_queued(&ctx);
		let mut toast_labels = Vec::new();
		for time in [1.0, 1.5] {
			let toast_out = ctx.run_ui(
				egui::RawInput {
					time: Some(time),
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(640.0, 240.0),
					)),
					..Default::default()
				},
				|ui| {
					toasts.show(ui.ctx(), 24.0);
				},
			);
			toast_labels.clear();
			for clipped in &toast_out.shapes {
				collect_labels(&clipped.shape, &mut toast_labels);
			}
			toast_out.drop_without_applying_deltas();
		}
		assert!(
			toast_labels
				.iter()
				.any(|(t, _, _)| t.contains("Copied role color #E67E22")),
			"expected copy toast, got {toast_labels:?}"
		);
	}

	#[test]
	fn developer_mode_toggle_gates_copy_id_menu_entries() {
		crate::i18n::set_current(crate::i18n::Language::English);
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let state = test_support::demo_state();
		let friend = state.friends().next().unwrap().clone();
		let guild = state.guilds.first().unwrap().id;
		let server_menu = crate::server::menu::ServerMenu::default();

		let menu_texts = |dev_on: bool| -> Vec<String> {
			let mut cfg = PowerModulesConfig::default();
			cfg.set_enabled(PowerModuleId::DeveloperMode, dev_on);
			publish(&ctx, &Arc::new(cfg));
			let mut profile = crate::profiles::ProfileSession::default();
			let mut action = None;
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(480.0, 640.0),
					)),
					..Default::default()
				},
				|ui| {
					crate::user_menu::contents(
						ui,
						&state,
						&friend,
						crate::user_menu::Place::Open,
						&mut profile,
						&mut action,
						None,
					);
					server_menu.copy_id_item(ui, guild);
				},
			);
			let mut labels = Vec::new();
			for clipped in &output.shapes {
				collect_labels(&clipped.shape, &mut labels);
			}
			output.drop_without_applying_deltas();
			labels.into_iter().map(|(text, _, _)| text).collect()
		};

		let with_dev = menu_texts(true);
		assert!(with_dev.iter().any(|text| text == "Copy User ID"));
		assert!(with_dev.iter().any(|text| text == "Copy Server ID"));

		let without_dev = menu_texts(false);
		assert!(!without_dev.iter().any(|text| text == "Copy User ID"));
		assert!(!without_dev.iter().any(|text| text == "Copy Server ID"));
	}

	#[test]
	fn accessibility_settings_controls_update_power_modules_and_reset() {
		crate::i18n::set_current(crate::i18n::Language::English);
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut view = crate::MessagingUi::default();

		let render = |view: &mut crate::MessagingUi, events: Vec<egui::Event>| {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(520.0, 900.0),
					)),
					events,
					..Default::default()
				},
				|ui| {
					view.accessibility_settings(ui);
				},
			);
			let mut labels = Vec::new();
			for clipped in &output.shapes {
				collect_labels(&clipped.shape, &mut labels);
			}
			output.drop_without_applying_deltas();
			labels
		};

		let click = |view: &mut crate::MessagingUi, target: &str| {
			let labels = render(view, vec![]);
			let pos = labels
				.iter()
				.find(|(text, _, _)| text == target)
				.unwrap_or_else(|| panic!("missing accessibility control {target:?}"))
				.1
				.center();
			for pressed in [true, false] {
				render(
					view,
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
			}
		};

		click(&mut view, "Reduced motion");
		assert!(
			view.power_modules()
				.is_enabled(PowerModuleId::ReducedMotion)
		);
		assert!(view.take_power_modules_changed().is_some());

		click(&mut view, "Role Dot");
		assert!(view.power_modules().is_enabled(PowerModuleId::RoleDot));
		assert!(
			!view
				.power_modules()
				.is_enabled(PowerModuleId::BetterRoleDot)
		);

		click(&mut view, "Better Role Dot (Dot + Color + Copy HEX)");
		assert!(!view.power_modules().is_enabled(PowerModuleId::RoleDot));
		assert!(
			view.power_modules()
				.is_enabled(PowerModuleId::BetterRoleDot)
		);

		click(&mut view, "Developer Mode");
		assert!(
			!view
				.power_modules()
				.is_enabled(PowerModuleId::DeveloperMode)
		);

		click(&mut view, "Reset accessibility");
		assert!(
			!view
				.power_modules()
				.is_enabled(PowerModuleId::ReducedMotion)
		);
		assert!(!view.power_modules().is_enabled(PowerModuleId::RoleDot));
		assert!(
			!view
				.power_modules()
				.is_enabled(PowerModuleId::BetterRoleDot)
		);
		assert!(
			view.power_modules()
				.is_enabled(PowerModuleId::DeveloperMode)
		);
		assert_eq!(
			view.power_modules().saturation_percent,
			model::power_modules::MAX_SATURATION_PERCENT
		);
	}
}
