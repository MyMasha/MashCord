//! Native VoiceWatcher UI: top `SPAM DETECTED` alert banner and right-hand monitoring panel.
//!
//! Styled after MashCord's layered design tokens (`design::Palette`, `1px` hairlines, semantic
//! alert/ok accents, monospace Discord IDs/counts/timestamps, and zero Unicode emojis).

use crate::{design, icons, split_view};
use client_core::voice_watcher::{ActivityKind, SpamIncident, VoiceWatcherEngine};
use egui::{Color32, CornerRadius, Margin, RichText, Sense, Stroke, Vec2};
use model::power_modules::{
	MAX_VOICE_WATCHER_COOLDOWN_SECS, MAX_VOICE_WATCHER_LEAVES, MAX_VOICE_WATCHER_TARGETS,
	MAX_VOICE_WATCHER_WINDOW_SECS, MIN_VOICE_WATCHER_COOLDOWN_SECS, MIN_VOICE_WATCHER_LEAVES,
	MIN_VOICE_WATCHER_WINDOW_SECS, VoiceWatcherConfig,
};

/// Active tab inside the right-hand VoiceWatcher monitoring panel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WatcherTab {
	#[default]
	Participants,
	Alerts,
	Activity,
}

/// Ephemeral UI state owned by `MessagingUi` for the VoiceWatcher panel.
#[derive(Default)]
pub struct VoiceWatcherUiState {
	pub panel_open: bool,
	pub target_input: String,
	pub search: String,
	pub present_only: bool,
	pub active_tab: WatcherTab,
	pub input_error: Option<String>,
}

/// Actions emitted by [`show_spam_banner`] and [`show_watcher_panel`] for the host UI loop.
#[derive(Default)]
pub struct WatcherPanelOutput {
	pub config_changed: bool,
	pub copy_text: Option<String>,
	pub clear_captured: bool,
	pub clear_filter: Option<String>,
	pub dismiss_banner: bool,
	pub open_panel: bool,
	pub close_panel: bool,
	pub copy_notice: Option<String>,
	pub jump_to_channel: Option<(Option<String>, String)>,
}

/// Pre-resolved labels for the top `SPAM DETECTED` alert banner.
pub struct BannerView<'a> {
	pub incident: &'a SpamIncident,
	pub channel_label: &'a str,
	pub guild_label: Option<&'a str>,
}

/// Pre-resolved live presence row for one watched target user ID.
pub struct TargetRowView {
	pub user_id: String,
	pub display_name: String,
	pub guild_label: Option<String>,
	pub channel_label: Option<String>,
	pub guild_id: Option<String>,
	pub channel_id: Option<String>,
	pub occupant_count: usize,
	pub captured_count: usize,
}

const BANNER_PREVIEW_IDS: usize = 4;

fn alert_color(ui: &egui::Ui, colors: design::Palette) -> Color32 {
	if ui.ctx().theme() == egui::Theme::Dark {
		Color32::from_rgb(0xF8, 0x71, 0x71)
	} else {
		colors.danger
	}
}

fn ok_color(ui: &egui::Ui, colors: design::Palette) -> Color32 {
	if ui.ctx().theme() == egui::Theme::Dark {
		Color32::from_rgb(0x34, 0xD3, 0x99)
	} else {
		colors.positive
	}
}

/// Formats a Unix timestamp in milliseconds as tabular `HH:MM:SS` UTC.
fn format_hms_ms(unix_ms: i64) -> String {
	let secs = unix_ms.div_euclid(1_000).rem_euclid(86_400) as u64;
	let h = secs / 3_600;
	let m = (secs % 3_600) / 60;
	let s = secs % 60;
	format!("{h:02}:{m:02}:{s:02}")
}

fn format_leaver_preview(ids: &[String]) -> String {
	if ids.is_empty() {
		return String::new();
	}
	let shown = ids.len().min(BANNER_PREVIEW_IDS);
	let mut text = ids[..shown].join(", ");
	if ids.len() > shown {
		text.push_str(&format!(" +{}", ids.len() - shown));
	}
	text
}

fn badge_pill(ui: &mut egui::Ui, label: &str, fg: Color32, fill: Color32, border: Color32) {
	egui::Frame::new()
		.fill(fill)
		.stroke(Stroke::new(1.0, border))
		.corner_radius(CornerRadius::same(10))
		.inner_margin(Margin::symmetric(7, 2))
		.show(ui, |ui| {
			ui.label(
				RichText::new(label)
					.monospace()
					.strong()
					.size(10.5)
					.color(fg),
			);
		});
}

fn tab_pill(
	ui: &mut egui::Ui,
	label: &str,
	selected: bool,
	alert_tint: Option<Color32>,
	colors: design::Palette,
) -> egui::Response {
	let text_color = if selected {
		colors.accent_text
	} else if let Some(tint) = alert_tint {
		tint
	} else {
		colors.text
	};
	let fill = if selected {
		alert_tint.unwrap_or(colors.accent)
	} else {
		colors.raised
	};
	let stroke = if selected {
		Stroke::NONE
	} else {
		Stroke::new(1.0, alert_tint.map_or(colors.border, |t| t.gamma_multiply(0.45)))
	};
	let btn = ui.add(
		egui::Button::new(design::medium(ui, label, 11.5).color(text_color))
			.fill(fill)
			.stroke(stroke)
			.corner_radius(CornerRadius::same(12))
			.min_size(Vec2::new(0.0, 24.0)),
	);
	btn.widget_info(|| {
		egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), selected, label)
	});
	btn
}

fn compact_button(
	ui: &mut egui::Ui,
	label: &str,
	fg: Color32,
	fill: Color32,
	border: Color32,
) -> egui::Response {
	ui.add(
		egui::Button::new(design::medium(ui, label, 11.5).color(fg))
			.fill(fill)
			.stroke(Stroke::new(1.0, border))
			.corner_radius(CornerRadius::same(6))
			.min_size(Vec2::new(0.0, 24.0)),
	)
}

fn status_dot(ui: &mut egui::Ui, color: Color32, diameter: f32) {
	let (rect, _) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::hover());
	ui.painter()
		.circle_filled(rect.center(), diameter * 0.5, color);
}

fn activity_tag(kind: ActivityKind, ok: Color32, alert: Color32, accent: Color32) -> (&'static str, Color32) {
	match kind {
		ActivityKind::TargetJoined => ("TGT JOIN", ok),
		ActivityKind::TargetMoved => ("TGT MOVE", accent),
		ActivityKind::TargetLeft => ("TGT LEAVE", alert),
		ActivityKind::ParticipantJoined => ("JOIN", ok),
		ActivityKind::ParticipantLeft => ("LEAVE", alert),
		ActivityKind::SpamDetected => ("SPAM", alert),
	}
}

/// Renders the unmistakable top `SPAM DETECTED` banner when a leave-burst alert is active.
///
/// Returns `(rendered_height, actions)` so the caller can offset floating toasts below the banner.
pub fn show_spam_banner(ui: &mut egui::Ui, view: &BannerView<'_>) -> (f32, WatcherPanelOutput) {
	let colors = design::palette(ui);
	let alert = alert_color(ui, colors);
	let banner_fill = design::mix(alert, colors.base, 0.84);
	let border_color = alert.gamma_multiply(0.55);
	let incident = view.incident;
	let mut out = WatcherPanelOutput::default();

	let response = egui::Panel::top("voice-watcher-spam-banner")
		.show_separator_line(false)
		.frame(
			egui::Frame::new()
				.fill(banner_fill)
				.stroke(Stroke::new(1.0, border_color))
				.inner_margin(Margin::symmetric(14, 8)),
		)
		.show(ui, |ui| {
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 8.0;
				icons::inline(ui, icons::Icon::ShieldWarning, 16.0, alert);
				badge_pill(
					ui,
					"SPAM DETECTED",
					Color32::WHITE,
					alert.gamma_multiply(0.88),
					alert,
				);
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					ui.spacing_mut().item_spacing.x = 6.0;
					if compact_button(
						ui,
						"Dismiss",
						colors.text_strong,
						colors.raised.gamma_multiply(0.75),
						colors.border,
					)
					.clicked()
					{
						out.dismiss_banner = true;
					}
					if compact_button(
						ui,
						"Open VoiceWatcher",
						colors.text_strong,
						colors.raised,
						border_color,
					)
					.clicked()
					{
						out.open_panel = true;
					}
					if compact_button(
						ui,
						"Copy IDs",
						Color32::WHITE,
						alert.gamma_multiply(0.85),
						alert,
					)
					.clicked()
					{
						let count = incident.leaver_ids.len();
						out.copy_text = Some(incident.leaver_ids.join("\n"));
						out.copy_notice = Some(format!(
							"Copied {count} leaver {}",
							if count == 1 { "ID" } else { "IDs" }
						));
					}
					ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
						ui.spacing_mut().item_spacing.x = 6.0;
						let target_label = if incident.target_name.is_empty()
							|| incident.target_name == incident.target_user_id
						{
							incident.target_user_id.clone()
						} else {
							format!("{} ({})", incident.target_name, incident.target_user_id)
						};
						ui.label(
							RichText::new(target_label)
								.monospace()
								.strong()
								.size(12.0)
								.color(colors.text_strong),
						);
						let location = match view.guild_label {
							Some(guild) if !guild.is_empty() => {
								format!("in {} ({guild})", view.channel_label)
							}
							_ => format!("in {}", view.channel_label),
						};
						ui.label(RichText::new(location).size(12.0).color(colors.text));
						ui.label(
							RichText::new(format!(
								"{} users left in {}s",
								incident.leaver_ids.len(),
								incident.window_secs
							))
							.monospace()
							.strong()
							.size(12.0)
							.color(alert),
						);
						let preview = format_leaver_preview(&incident.leaver_ids);
						if !preview.is_empty() {
							ui.add(
								egui::Label::new(
									RichText::new(preview)
										.monospace()
										.size(11.0)
										.color(colors.muted),
								)
								.truncate(),
							);
						}
					});
				});
			});
		});

	(response.response.rect.height().max(0.0), out)
}

/// Renders the right-hand VoiceWatcher monitoring, thresholds, captured-IDs, and alerts panel.
pub fn show_watcher_panel(
	ui: &mut egui::Ui,
	ui_state: &mut VoiceWatcherUiState,
	cfg: &mut VoiceWatcherConfig,
	engine: &VoiceWatcherEngine,
	targets: &[TargetRowView],
	guild_name: impl Fn(Option<&str>) -> String,
	channel_name: impl Fn(Option<&str>, &str) -> String,
) -> WatcherPanelOutput {
	let colors = design::palette(ui);
	let alert = alert_color(ui, colors);
	let ok = ok_color(ui, colors);
	let mut out = WatcherPanelOutput::default();

	let (default_width, width_range) =
		split_view::clamped_pane_bounds(ui.available_width(), 300.0, 460.0, 360.0, 260.0);

	egui::Panel::right("voice-watcher-panel")
		.resizable(true)
		.show_separator_line(true)
		.default_size(default_width)
		.size_range(width_range)
		.frame(
			egui::Frame::new()
				.fill(colors.sidebar)
				.inner_margin(Margin::same(12)),
		)
		.show(ui, |ui| {
			ui.spacing_mut().item_spacing.y = 8.0;

			// Header
			let live_count = targets.iter().filter(|t| t.channel_id.is_some()).count();
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 8.0;
				icons::inline(ui, icons::Icon::Bell, 16.0, colors.accent);
				ui.label(design::semibold(ui, "VoiceWatcher", 15.0).color(colors.text_strong));
				if live_count > 0 {
					badge_pill(
						ui,
						&format!("{live_count} LIVE"),
						ok,
						ok.gamma_multiply(0.14),
						ok.gamma_multiply(0.45),
					);
				} else {
					badge_pill(
						ui,
						&format!("{} WATCHED", cfg.target_user_ids.len()),
						colors.muted,
						colors.raised,
						colors.border,
					);
				}
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					if icons::button(ui, icons::Icon::Close, 18.0, "Close VoiceWatcher").clicked() {
						out.close_panel = true;
						ui_state.panel_open = false;
					}
				});
			});

			// Add target snowflake input
			egui::Frame::new()
				.fill(colors.raised)
				.stroke(Stroke::new(
					1.0,
					if ui_state.input_error.is_some() {
						alert.gamma_multiply(0.75)
					} else {
						colors.border
					},
				))
				.corner_radius(CornerRadius::same(8))
				.inner_margin(Margin::symmetric(8, 6))
				.show(ui, |ui| {
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 6.0;
						let input_w = (ui.available_width() - 62.0).max(120.0);
						let edit = ui.add(
							egui::TextEdit::singleline(&mut ui_state.target_input)
								.font(egui::TextStyle::Monospace)
								.hint_text("Discord User ID (15-22 digits)")
								.char_limit(24)
								.frame(egui::Frame::NONE)
								.desired_width(input_w),
						);
						if edit.changed() {
							ui_state.input_error = None;
						}
						let submit_enter =
							edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
						let watch_btn = compact_button(
							ui,
							"Watch",
							colors.accent_text,
							colors.accent,
							colors.accent,
						);
						if watch_btn.clicked() || submit_enter {
							try_add_target(ui_state, cfg, &mut out);
						}
					});
				});
			if let Some(err) = &ui_state.input_error {
				ui.label(RichText::new(err).size(11.5).color(alert));
			}

			// Watched targets list
			show_targets_section(ui, cfg, targets, colors, ok, &mut out);

			// Collapsible thresholds & notification options
			show_thresholds_section(ui, cfg, colors, &mut out);

			// Hairline divider
			let (div, _) =
				ui.allocate_exact_size(Vec2::new(ui.available_width(), 1.0), Sense::hover());
			ui.painter()
				.hline(div.x_range(), div.center().y, Stroke::new(1.0, colors.border));

			// Tab pills
			let captured_count = engine.captured_list().len();
			let spam_count = engine.spam_incidents().len();
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 6.0;
				if tab_pill(
					ui,
					&format!("Captured ({captured_count})"),
					ui_state.active_tab == WatcherTab::Participants,
					None,
					colors,
				)
				.clicked()
				{
					ui_state.active_tab = WatcherTab::Participants;
				}
				if tab_pill(
					ui,
					&format!("SPAM ({spam_count})"),
					ui_state.active_tab == WatcherTab::Alerts,
					(spam_count > 0).then_some(alert),
					colors,
				)
				.clicked()
				{
					ui_state.active_tab = WatcherTab::Alerts;
				}
				if tab_pill(
					ui,
					"Log",
					ui_state.active_tab == WatcherTab::Activity,
					None,
					colors,
				)
				.clicked()
				{
					ui_state.active_tab = WatcherTab::Activity;
				}
			});

			// Tab contents
			match ui_state.active_tab {
				WatcherTab::Participants => {
					show_captured_tab(ui, ui_state, engine, colors, ok, alert, &mut out);
				}
				WatcherTab::Alerts => {
					show_alerts_tab(
						ui,
						engine,
						colors,
						alert,
						&guild_name,
						&channel_name,
						&mut out,
					);
				}
				WatcherTab::Activity => {
					show_activity_tab(ui, engine, colors, ok, alert, &channel_name);
				}
			}
		});

	out
}

fn try_add_target(
	ui_state: &mut VoiceWatcherUiState,
	cfg: &mut VoiceWatcherConfig,
	out: &mut WatcherPanelOutput,
) {
	let trimmed = ui_state.target_input.trim();
	if trimmed.is_empty() {
		return;
	}
	if !VoiceWatcherConfig::is_valid_snowflake(trimmed) {
		ui_state.input_error = Some("Enter a valid 15-22 digit Discord user ID.".to_owned());
		return;
	}
	if cfg.target_user_ids.iter().any(|existing| existing == trimmed) {
		ui_state.input_error = Some("That user ID is already being watched.".to_owned());
		return;
	}
	if cfg.target_user_ids.len() >= MAX_VOICE_WATCHER_TARGETS {
		ui_state.input_error = Some(format!(
			"Maximum of {MAX_VOICE_WATCHER_TARGETS} watched targets reached."
		));
		return;
	}
	if cfg.add_target(trimmed) {
		ui_state.target_input.clear();
		ui_state.input_error = None;
		out.config_changed = true;
	}
}

fn show_targets_section(
	ui: &mut egui::Ui,
	cfg: &mut VoiceWatcherConfig,
	targets: &[TargetRowView],
	colors: design::Palette,
	ok: Color32,
	out: &mut WatcherPanelOutput,
) {
	if cfg.target_user_ids.is_empty() {
		egui::Frame::new()
			.fill(colors.raised)
			.stroke(Stroke::new(1.0, colors.border))
			.corner_radius(CornerRadius::same(8))
			.inner_margin(Margin::same(10))
			.show(ui, |ui| {
				ui.label(
					RichText::new(
						"Add a Discord user ID above to monitor voice rooms and leave bursts.",
					)
					.size(12.0)
					.color(colors.muted),
				);
			});
		return;
	}

	let max_h = (targets.len().max(cfg.target_user_ids.len()).min(4) as f32) * 62.0;
	let mut remove_id: Option<String> = None;
	egui::ScrollArea::vertical()
		.id_salt("voice-watcher-targets-scroll")
		.max_height(max_h.max(64.0))
		.show(ui, |ui| {
			ui.spacing_mut().item_spacing.y = 4.0;
			for id in &cfg.target_user_ids {
				let row = targets.iter().find(|t| t.user_id == *id);
				let in_vc = row.and_then(|t| t.channel_id.as_ref()).is_some();
				egui::Frame::new()
					.fill(colors.raised)
					.stroke(Stroke::new(
						1.0,
						if in_vc {
							ok.gamma_multiply(0.45)
						} else {
							colors.border
						},
					))
					.corner_radius(CornerRadius::same(8))
					.inner_margin(Margin::symmetric(8, 6))
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						ui.horizontal(|ui| {
							ui.spacing_mut().item_spacing.x = 6.0;
							status_dot(ui, if in_vc { ok } else { colors.muted }, 8.0);
							ui.vertical(|ui| {
								ui.spacing_mut().item_spacing.y = 2.0;
								ui.horizontal(|ui| {
									ui.spacing_mut().item_spacing.x = 6.0;
									let name = row.map_or(id.as_str(), |t| t.display_name.as_str());
									ui.add(
										egui::Label::new(
											design::semibold(ui, name, 12.5)
												.color(colors.text_strong),
										)
										.truncate(),
									);
									if in_vc {
										badge_pill(
											ui,
											"IN VC",
											ok,
											ok.gamma_multiply(0.14),
											ok.gamma_multiply(0.4),
										);
									} else {
										badge_pill(
											ui,
											"Offline",
											colors.muted,
											colors.chat,
											colors.border,
										);
									}
								});
								ui.horizontal(|ui| {
									ui.spacing_mut().item_spacing.x = 6.0;
									let id_resp = ui
										.add(
											egui::Label::new(
												RichText::new(id)
													.monospace()
													.size(11.0)
													.color(colors.muted),
											)
											.sense(Sense::click()),
										)
										.on_hover_text("Click to copy user ID");
									if id_resp.clicked() {
										out.copy_text = Some(id.clone());
										out.copy_notice = Some("Copied target user ID".to_owned());
									}
									if let Some(t) = row {
										ui.label(
											RichText::new(format!(
												"{} vc · {} cap",
												t.occupant_count, t.captured_count
											))
											.monospace()
											.size(10.5)
											.color(colors.muted),
										);
									}
								});
								if let Some(t) = row
									&& let Some(ch_id) = &t.channel_id
								{
									let ch_label = t.channel_label.as_deref().unwrap_or(ch_id);
									let text = match t.guild_label.as_deref() {
										Some(g) if !g.is_empty() => format!("#{ch_label} · {g}"),
										_ => format!("#{ch_label}"),
									};
									let jump = ui
										.add(
											egui::Label::new(
												RichText::new(text).size(11.0).color(colors.link),
											)
											.sense(Sense::click())
											.truncate(),
										)
										.on_hover_text("Jump to voice channel");
									if jump.clicked() {
										out.jump_to_channel =
											Some((t.guild_id.clone(), ch_id.clone()));
									}
								}
							});
							ui.with_layout(
								egui::Layout::right_to_left(egui::Align::Center),
								|ui| {
									if icons::button(ui, icons::Icon::Close, 16.0, "Remove target")
										.clicked()
									{
										remove_id = Some(id.clone());
									}
								},
							);
						});
					});
			}
		});

	if let Some(id) = remove_id
		&& cfg.remove_target(&id)
	{
		out.config_changed = true;
	}
}

fn show_thresholds_section(
	ui: &mut egui::Ui,
	cfg: &mut VoiceWatcherConfig,
	colors: design::Palette,
	out: &mut WatcherPanelOutput,
) {
	egui::Frame::new()
		.fill(colors.raised)
		.stroke(Stroke::new(1.0, colors.border))
		.corner_radius(CornerRadius::same(8))
		.inner_margin(Margin::symmetric(8, 6))
		.show(ui, |ui| {
			let header_text = format!(
				"Thresholds ({} in {}s · cd {}s)",
				cfg.min_leaves, cfg.window_secs, cfg.cooldown_secs
			);
			egui::CollapsingHeader::new(
				design::medium(ui, header_text, 12.0).color(colors.text_strong),
			)
			.id_salt("voice-watcher-thresholds")
			.default_open(false)
			.show(ui, |ui| {
				ui.spacing_mut().item_spacing.y = 6.0;
				ui.horizontal_wrapped(|ui| {
					ui.spacing_mut().item_spacing = Vec2::new(8.0, 4.0);
					ui.label(RichText::new("Min leaves").size(11.5).color(colors.muted));
					if ui
						.add(
							egui::DragValue::new(&mut cfg.min_leaves)
								.range(MIN_VOICE_WATCHER_LEAVES..=MAX_VOICE_WATCHER_LEAVES),
						)
						.changed()
					{
						out.config_changed = true;
					}
					ui.label(RichText::new("Window").size(11.5).color(colors.muted));
					if ui
						.add(
							egui::DragValue::new(&mut cfg.window_secs)
								.range(
									MIN_VOICE_WATCHER_WINDOW_SECS..=MAX_VOICE_WATCHER_WINDOW_SECS,
								)
								.suffix("s"),
						)
						.changed()
					{
						out.config_changed = true;
					}
					ui.label(RichText::new("Cooldown").size(11.5).color(colors.muted));
					if ui
						.add(
							egui::DragValue::new(&mut cfg.cooldown_secs)
								.range(
									MIN_VOICE_WATCHER_COOLDOWN_SECS
										..=MAX_VOICE_WATCHER_COOLDOWN_SECS,
								)
								.suffix("s"),
						)
						.changed()
					{
						out.config_changed = true;
					}
				});
				ui.horizontal_wrapped(|ui| {
					ui.spacing_mut().item_spacing = Vec2::new(10.0, 4.0);
					if ui.checkbox(&mut cfg.play_sound, "Sound").changed() {
						out.config_changed = true;
					}
					if ui.checkbox(&mut cfg.os_notification, "OS notify").changed() {
						out.config_changed = true;
					}
					if ui
						.checkbox(&mut cfg.include_target_leave, "Include target")
						.changed()
					{
						out.config_changed = true;
					}
				});
			});
		});
}

fn show_captured_tab(
	ui: &mut egui::Ui,
	ui_state: &mut VoiceWatcherUiState,
	engine: &VoiceWatcherEngine,
	colors: design::Palette,
	ok: Color32,
	alert: Color32,
	out: &mut WatcherPanelOutput,
) {
	// Search & Present only filter
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 6.0;
		egui::Frame::new()
			.fill(colors.raised)
			.stroke(Stroke::new(1.0, colors.border))
			.corner_radius(CornerRadius::same(6))
			.inner_margin(Margin::symmetric(6, 4))
			.show(ui, |ui| {
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 4.0;
					icons::inline(ui, icons::Icon::Search, 14.0, colors.muted);
					let w = (ui.available_width() - 96.0).max(80.0);
					ui.add(
						egui::TextEdit::singleline(&mut ui_state.search)
							.hint_text("Filter name or ID")
							.char_limit(64)
							.frame(egui::Frame::NONE)
							.desired_width(w),
					);
				});
			});
		if tab_pill(
			ui,
			"Present only",
			ui_state.present_only,
			ui_state.present_only.then_some(ok),
			colors,
		)
		.clicked()
		{
			ui_state.present_only = !ui_state.present_only;
		}
	});

	let captured = engine.captured_list();
	let needle = ui_state.search.trim().to_ascii_lowercase();
	let filtered: Vec<_> = captured
		.iter()
		.copied()
		.filter(|p| !ui_state.present_only || p.currently_present)
		.filter(|p| {
			needle.is_empty()
				|| p.user_id.to_ascii_lowercase().contains(&needle)
				|| p.display_name.to_ascii_lowercase().contains(&needle)
				|| p.username.to_ascii_lowercase().contains(&needle)
		})
		.collect();

	// Action bar
	ui.horizontal_wrapped(|ui| {
		ui.spacing_mut().item_spacing = Vec2::new(6.0, 4.0);
		if compact_button(
			ui,
			"Copy all IDs",
			colors.text_strong,
			colors.raised,
			colors.border,
		)
		.clicked()
		{
			let text = engine.export_captured_ids(None, false);
			let count = captured.len();
			out.copy_text = Some(text);
			out.copy_notice = Some(format!("Copied {count} captured IDs"));
		}
		if compact_button(
			ui,
			"Copy present",
			ok,
			colors.raised,
			ok.gamma_multiply(0.4),
		)
		.clicked()
		{
			let text = engine.export_captured_ids(None, true);
			let count = captured.iter().filter(|p| p.currently_present).count();
			out.copy_text = Some(text);
			out.copy_notice = Some(format!("Copied {count} present IDs"));
		}
		if compact_button(
			ui,
			"Export JSON",
			colors.text_strong,
			colors.raised,
			colors.border,
		)
		.clicked()
		{
			out.copy_text = Some(engine.export_json());
			out.copy_notice = Some("Copied VoiceWatcher JSON export".to_owned());
		}
		if compact_button(
			ui,
			"Clear",
			alert,
			colors.raised,
			alert.gamma_multiply(0.4),
		)
		.clicked()
		{
			out.clear_captured = true;
		}
	});

	if filtered.is_empty() {
		design::empty_state(
			ui,
			icons::Icon::People,
			"No captured participants",
			"Users seen in watched targets' voice channels will appear here.",
		);
		return;
	}

	egui::ScrollArea::vertical()
		.id_salt("voice-watcher-captured-scroll")
		.auto_shrink([false, false])
		.show(ui, |ui| {
			ui.spacing_mut().item_spacing.y = 4.0;
			for p in filtered {
				egui::Frame::new()
					.fill(colors.raised)
					.stroke(Stroke::new(1.0, colors.border))
					.corner_radius(CornerRadius::same(6))
					.inner_margin(Margin::symmetric(8, 6))
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						ui.horizontal(|ui| {
							ui.spacing_mut().item_spacing.x = 6.0;
							status_dot(
								ui,
								if p.currently_present {
									ok
								} else {
									colors.muted
								},
								7.0,
							);
							ui.vertical(|ui| {
								ui.spacing_mut().item_spacing.y = 1.0;
								let label = if p.display_name.is_empty() {
									p.user_id.as_str()
								} else {
									p.display_name.as_str()
								};
								ui.add(
									egui::Label::new(
										design::medium(ui, label, 12.5).color(colors.text_strong),
									)
									.truncate(),
								);
								let id_resp = ui
									.add(
										egui::Label::new(
											RichText::new(&p.user_id)
												.monospace()
												.size(11.0)
												.color(colors.link),
										)
										.sense(Sense::click()),
									)
									.on_hover_text("Click to copy ID");
								if id_resp.clicked() {
									out.copy_text = Some(p.user_id.clone());
									out.copy_notice = Some(format!("Copied {}", p.user_id));
								}
							});
							ui.with_layout(
								egui::Layout::right_to_left(egui::Align::Center),
								|ui| {
									ui.label(
										RichText::new(format!(
											"+{} / -{}",
											p.join_count, p.leave_count
										))
										.monospace()
										.size(11.0)
										.color(colors.muted),
									);
								},
							);
						});
					});
			}
		});
}

fn show_alerts_tab(
	ui: &mut egui::Ui,
	engine: &VoiceWatcherEngine,
	colors: design::Palette,
	alert: Color32,
	guild_name: &impl Fn(Option<&str>) -> String,
	channel_name: &impl Fn(Option<&str>, &str) -> String,
	out: &mut WatcherPanelOutput,
) {
	let incidents = engine.spam_incidents();
	if incidents.is_empty() {
		design::empty_state(
			ui,
			icons::Icon::ShieldWarning,
			"No SPAM alerts",
			"Grouped leave bursts exceeding the configured threshold appear here.",
		);
		return;
	}

	egui::ScrollArea::vertical()
		.id_salt("voice-watcher-alerts-scroll")
		.auto_shrink([false, false])
		.show(ui, |ui| {
			ui.spacing_mut().item_spacing.y = 6.0;
			for incident in incidents.iter().rev() {
				egui::Frame::new()
					.fill(design::mix(alert, colors.raised, 0.90))
					.stroke(Stroke::new(1.0, alert.gamma_multiply(0.5)))
					.corner_radius(CornerRadius::same(8))
					.inner_margin(Margin::same(8))
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						ui.spacing_mut().item_spacing.y = 4.0;
						ui.horizontal(|ui| {
							ui.spacing_mut().item_spacing.x = 6.0;
							badge_pill(
								ui,
								"SPAM DETECTED",
								Color32::WHITE,
								alert.gamma_multiply(0.85),
								alert,
							);
							ui.label(
								RichText::new(format_hms_ms(incident.triggered_at_unix_ms))
									.monospace()
									.size(11.0)
									.color(colors.muted),
							);
							ui.with_layout(
								egui::Layout::right_to_left(egui::Align::Center),
								|ui| {
									if compact_button(
										ui,
										"Copy IDs",
										Color32::WHITE,
										alert.gamma_multiply(0.82),
										alert,
									)
									.clicked()
									{
										let count = incident.leaver_ids.len();
										out.copy_text = Some(incident.leaver_ids.join("\n"));
										out.copy_notice = Some(format!(
											"Copied {count} leaver {}",
											if count == 1 { "ID" } else { "IDs" }
										));
									}
								},
							);
						});
						let g_label = guild_name(incident.guild_id.as_deref());
						let c_label =
							channel_name(incident.guild_id.as_deref(), &incident.channel_id);
						let target = if incident.target_name.is_empty()
							|| incident.target_name == incident.target_user_id
						{
							incident.target_user_id.clone()
						} else {
							format!("{} ({})", incident.target_name, incident.target_user_id)
						};
						ui.label(
							RichText::new(format!("{target} · #{c_label} ({g_label})"))
								.monospace()
								.size(11.5)
								.color(colors.text_strong),
						);
						ui.label(
							RichText::new(format!(
								"{} users left in {}s",
								incident.leaver_ids.len(),
								incident.window_secs
							))
							.monospace()
							.size(11.5)
							.color(alert),
						);
						if !incident.leaver_ids.is_empty() {
							ui.add(
								egui::Label::new(
									RichText::new(incident.leaver_ids.join(", "))
										.monospace()
										.size(10.5)
										.color(colors.muted),
								)
								.wrap(),
							);
						}
					});
			}
		});
}

fn show_activity_tab(
	ui: &mut egui::Ui,
	engine: &VoiceWatcherEngine,
	colors: design::Palette,
	ok: Color32,
	alert: Color32,
	channel_name: &impl Fn(Option<&str>, &str) -> String,
) {
	let events = engine.activity_log();
	if events.is_empty() {
		design::empty_state(
			ui,
			icons::Icon::FileText,
			"No activity yet",
			"Joins, leaves, switches, and alerts will stream here.",
		);
		return;
	}

	egui::ScrollArea::vertical()
		.id_salt("voice-watcher-activity-scroll")
		.auto_shrink([false, false])
		.show(ui, |ui| {
			ui.spacing_mut().item_spacing.y = 4.0;
			for entry in events.iter().rev() {
				let (tag, tag_color) = activity_tag(entry.kind, ok, alert, colors.accent);
				egui::Frame::new()
					.fill(colors.raised)
					.stroke(Stroke::new(1.0, colors.border))
					.corner_radius(CornerRadius::same(6))
					.inner_margin(Margin::symmetric(8, 5))
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						ui.horizontal(|ui| {
							ui.spacing_mut().item_spacing.x = 6.0;
							ui.label(
								RichText::new(format_hms_ms(entry.unix_ms))
									.monospace()
									.size(10.5)
									.color(colors.muted),
							);
							ui.label(
								RichText::new(tag)
									.monospace()
									.strong()
									.size(10.5)
									.color(tag_color),
							);
							let label = if entry.display_name.is_empty() {
								entry.user_id.as_str()
							} else {
								entry.display_name.as_str()
							};
							ui.add(
								egui::Label::new(
									RichText::new(label).size(11.5).color(colors.text_strong),
								)
								.truncate(),
							);
							if let Some(ch_id) = &entry.channel_id {
								let ch_label = channel_name(entry.guild_id.as_deref(), ch_id);
								ui.add(
									egui::Label::new(
										RichText::new(format!("#{ch_label}"))
											.size(11.0)
											.color(colors.muted),
									)
									.truncate(),
								);
							}
						});
					});
			}
		});
}
