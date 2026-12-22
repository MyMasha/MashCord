//! Compact theme-aware `SpotifyControls` and `TimeBarAllActivities` mini-card rendered above the
//! bottom-left account card when `PowerModuleId::SpotifyControls` is enabled.
use crate::{
	avatars::Avatars,
	design,
	icons::{self, Icon},
	profiles,
};
use client_core::State;
use egui::RichText;
use model::RichActivity;

/// Selects the active Spotify listening activity (preferred) or any timed activity with
/// `started_at` / `ends_at` timestamps from the current user's active presence.
pub(crate) fn select_activity(activities: &[RichActivity]) -> Option<&RichActivity> {
	if let Some(spotify) = activities
		.iter()
		.find(|activity| profiles::is_spotify(activity))
	{
		return Some(spotify);
	}
	if let Some(bounded) = activities
		.iter()
		.find(|activity| activity.started_at.is_some() && activity.ends_at.is_some())
	{
		return Some(bounded);
	}
	activities
		.iter()
		.find(|activity| activity.started_at.is_some() || activity.ends_at.is_some())
}

/// Computes normalized playback progress in `0.0..=1.0`, returning `0.0` on reversed or zero
/// timestamp ranges without panicking or dividing by zero.
pub(crate) fn progress_ratio(start_ms: u64, end_ms: u64, now_ms: u64) -> f32 {
	if end_ms <= start_ms || now_ms <= start_ms {
		return 0.0;
	}
	if now_ms >= end_ms {
		return 1.0;
	}
	let elapsed = now_ms - start_ms;
	let duration = end_ms - start_ms;
	((elapsed as f64) / (duration as f64)).clamp(0.0, 1.0) as f32
}

/// Formats a millisecond duration as `mm:ss` (or `h:mm:ss` for durations >= 1 hour).
pub(crate) fn format_mm_ss(ms: u64) -> String {
	let total_secs = ms / 1_000;
	let hours = total_secs / 3_600;
	let mins = (total_secs % 3_600) / 60;
	let secs = total_secs % 60;
	if hours > 0 {
		format!("{hours}:{mins:02}:{secs:02}")
	} else {
		format!("{mins:02}:{secs:02}")
	}
}

/// Builds the clipboard summary copied by the `"Copy Track"` button.
pub(crate) fn track_copy_text(activity: &RichActivity) -> String {
	let is_spotify = profiles::is_spotify(activity);
	if is_spotify {
		match (activity.details.as_deref(), activity.state.as_deref()) {
			(Some(track), Some(artist)) => format!("{track} — {artist}"),
			(Some(track), None) => track.to_owned(),
			(None, Some(artist)) => artist.to_owned(),
			(None, None) => activity.name.clone(),
		}
	} else {
		match (activity.details.as_deref(), activity.state.as_deref()) {
			(Some(details), _) => format!("{} — {details}", activity.name),
			(None, Some(state)) => format!("{} — {state}", activity.name),
			(None, None) => activity.name.clone(),
		}
	}
}

/// Renders the mini-card above the account panel when `PowerModuleId::SpotifyControls` is enabled
/// and the signed-in user has a Spotify listening activity or timed Rich Presence activity.
/// Returns `Some(copied_text)` when the user clicks `"Copy Track"`.
pub(crate) fn show(ui: &mut egui::Ui, state: &State, avatars: &mut Avatars) -> Option<String> {
	if !crate::power_modules::enabled(ui.ctx(), model::PowerModuleId::SpotifyControls) {
		return None;
	}
	let own = state.user.as_ref()?;
	let (_, _, activities, _) = profiles::presence(state, own.id, None);
	let activity = select_activity(activities)?;

	let colors = design::palette(ui);
	let (card_fill, card_edge) = design::account_card_surface(ui);
	let spotify = profiles::is_spotify(activity);
	let accent = if spotify {
		colors.positive
	} else {
		colors.accent
	};
	let title = if spotify {
		activity.details.as_deref().unwrap_or(&activity.name)
	} else {
		activity.name.as_str()
	};
	let subtitle = if spotify {
		activity.state.as_deref()
	} else {
		activity.details.as_deref().or(activity.state.as_deref())
	};
	let copy_payload = track_copy_text(activity);
	let mut copied = None;

	let frame = egui::Frame::new()
		.fill(card_fill)
		.corner_radius(8)
		.inner_margin(egui::Margin::symmetric(8, 7))
		.show(ui, |ui| {
			ui.set_width(ui.available_width());
			ui.spacing_mut().item_spacing.y = 5.0;
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 8.0;
				if let Some(image) = &activity.image {
					avatars.show_icon(
						ui,
						Some(image.key()),
						32.0,
						state.demo,
						&format!("{} artwork", activity.name),
					);
				} else {
					let (icon_rect, _) =
						ui.allocate_exact_size(egui::Vec2::splat(32.0), egui::Sense::hover());
					ui.painter()
						.rect_filled(icon_rect, 6, accent.gamma_multiply(0.16));
					icons::paint(
						ui.painter(),
						if spotify {
							Icon::Spotify
						} else {
							Icon::Activities
						},
						icon_rect.shrink(6.0),
						accent,
					);
				}
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					let copy_btn = icons::button(ui, Icon::Copy, 24.0, "Copy Track");
					if copy_btn.clicked() {
						ui.ctx().copy_text(copy_payload.clone());
						copied = Some(copy_payload.clone());
					}
					ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
						ui.vertical(|ui| {
							ui.set_width(ui.available_width());
							ui.spacing_mut().item_spacing.y = 1.0;
							ui.add(
								egui::Label::new(
									design::semibold(ui, title, 12.0).color(colors.text_strong),
								)
								.truncate()
								.selectable(false),
							)
							.on_hover_text(title);
							if let Some(sub) = subtitle {
								ui.add(
									egui::Label::new(
										RichText::new(sub).size(11.0).color(colors.muted),
									)
									.truncate()
									.selectable(false),
								)
								.on_hover_text(sub);
							}
						});
					});
				});
			});

			let now_ms = crate::inspect_tools::current_unix_ms();
			if let (Some(start_ms), Some(end_ms)) = (activity.started_at, activity.ends_at) {
				let ratio = progress_ratio(start_ms, end_ms, now_ms);
				let duration_ms = end_ms.saturating_sub(start_ms);
				let elapsed_ms = now_ms.saturating_sub(start_ms).min(duration_ms);
				let (bar_rect, _) = ui.allocate_exact_size(
					egui::vec2(ui.available_width(), 4.0),
					egui::Sense::hover(),
				);
				ui.painter().rect_filled(bar_rect, 2.0, colors.raised);
				if ratio > 0.0 {
					let fill_rect = egui::Rect::from_min_size(
						bar_rect.min,
						egui::vec2(bar_rect.width() * ratio, bar_rect.height()),
					);
					ui.painter().rect_filled(fill_rect, 2.0, accent);
				}
				ui.horizontal(|ui| {
					ui.label(
						RichText::new(format_mm_ss(elapsed_ms))
							.monospace()
							.size(10.0)
							.color(colors.muted),
					);
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.label(
							RichText::new(format_mm_ss(duration_ms))
								.monospace()
								.size(10.0)
								.color(colors.muted),
						);
					});
				});
				if end_ms > now_ms
					&& ui.is_rect_visible(bar_rect)
					&& design::viewport_active(ui.ctx())
				{
					ui.ctx()
						.request_repaint_after(std::time::Duration::from_secs(1));
				}
			} else if let Some(start_ms) = activity.started_at {
				let elapsed_ms = now_ms.saturating_sub(start_ms);
				ui.label(
					RichText::new(format!("{} elapsed", format_mm_ss(elapsed_ms)))
						.monospace()
						.size(10.0)
						.color(colors.muted),
				);
				if ui.is_rect_visible(ui.min_rect()) && design::viewport_active(ui.ctx()) {
					ui.ctx()
						.request_repaint_after(std::time::Duration::from_secs(1));
				}
			} else if let Some(end_ms) = activity.ends_at {
				let remaining_ms = end_ms.saturating_sub(now_ms);
				ui.label(
					RichText::new(format!("{} left", format_mm_ss(remaining_ms)))
						.monospace()
						.size(10.0)
						.color(colors.muted),
				);
				if end_ms > now_ms
					&& ui.is_rect_visible(ui.min_rect())
					&& design::viewport_active(ui.ctx())
				{
					ui.ctx()
						.request_repaint_after(std::time::Duration::from_secs(1));
				}
			}
		});
	ui.painter()
		.rect_stroke(frame.response.rect, 8, card_edge, egui::StrokeKind::Inside);
	ui.add_space(6.0);
	copied
}

#[cfg(test)]
mod tests {
	use super::*;

	fn sample_activity(
		kind: u8,
		name: &str,
		details: Option<&str>,
		state: Option<&str>,
		started_at: Option<u64>,
		ends_at: Option<u64>,
	) -> RichActivity {
		RichActivity {
			kind,
			name: name.to_owned(),
			details: details.map(str::to_owned),
			state: state.map(str::to_owned),
			image: None,
			small_image: None,
			started_at,
			ends_at,
		}
	}

	#[test]
	fn progress_ratio_clamps_and_handles_reversed_or_zero_timestamps() {
		assert_eq!(progress_ratio(1_000, 1_000, 1_000), 0.0);
		assert_eq!(progress_ratio(2_000, 1_000, 1_500), 0.0);
		assert_eq!(progress_ratio(1_000, 5_000, 500), 0.0);
		assert_eq!(progress_ratio(1_000, 5_000, 9_000), 1.0);
		assert!((progress_ratio(1_000, 5_000, 3_000) - 0.5).abs() < 1e-6);
		assert_eq!(progress_ratio(0, u64::MAX, u64::MAX), 1.0);
	}

	#[test]
	fn format_mm_ss_formats_minutes_and_hours() {
		assert_eq!(format_mm_ss(0), "00:00");
		assert_eq!(format_mm_ss(9_999), "00:09");
		assert_eq!(format_mm_ss(65_000), "01:05");
		assert_eq!(format_mm_ss(215_000), "03:35");
		assert_eq!(format_mm_ss(3_661_000), "1:01:01");
	}

	#[test]
	fn select_activity_prefers_spotify_then_timed_activities() {
		let untimed = sample_activity(0, "Editor", None, None, None, None);
		let timed_game =
			sample_activity(0, "SynthQuest", Some("Stage 3"), None, Some(10), Some(90));
		let spotify = sample_activity(
			2,
			"Spotify",
			Some("Midnight Pulse"),
			Some("Artist A"),
			Some(100),
			Some(280),
		);

		assert!(select_activity(std::slice::from_ref(&untimed)).is_none());
		assert_eq!(
			select_activity(&[untimed.clone(), timed_game.clone()]),
			Some(&timed_game)
		);
		assert_eq!(
			select_activity(&[timed_game, spotify.clone()]),
			Some(&spotify)
		);
		assert_eq!(track_copy_text(&spotify), "Midnight Pulse — Artist A");
	}
}
