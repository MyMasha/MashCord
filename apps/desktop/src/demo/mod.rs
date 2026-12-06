//! Offline synthetic demo fixtures, command handlers, and verification checks.
pub mod access_marks;
#[cfg(debug_assertions)]
pub mod camera_gateway;
pub mod channel;
pub mod components;
pub mod dm;
pub mod onboarding;
pub mod polls;
pub mod post_menu;
pub mod rendering;
pub mod server_settings;
pub mod slash;

/// Collect painted text labels and their translated bounding rects from an egui shape tree.
pub(super) fn collect_text_labels(
	shape: &eframe::egui::Shape,
	found: &mut Vec<(String, eframe::egui::Rect)>,
) {
	match shape {
		eframe::egui::Shape::Text(text) => found.push((
			text.galley.job.text.clone(),
			text.galley.rect.translate(text.pos.to_vec2()),
		)),
		eframe::egui::Shape::Vec(shapes) => shapes
			.iter()
			.for_each(|shape| collect_text_labels(shape, found)),
		_ => {}
	}
}
