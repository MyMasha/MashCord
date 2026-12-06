use crate::design::Palette;
use crate::icons::{self, Icon};
use client_core::ChannelAccess;
use egui::emath::GuiRounding;
use egui::{Color32, Pos2, Rect, Vec2};

const DIM: f32 = 0.6;
const EYE: f32 = 22.0;
const SCROLL: f32 = 16.0;
const LOCK: f32 = 8.0;
const LOCK_GAP: f32 = 1.5;
const LOCK_U: f32 = 19.5 / 24.0;
const LOCK_V: f32 = 6.25 / 24.0;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Emphasis {
	Unavailable,
	Idle,
	Unread,
	Focused,
	Connected,
}

pub(crate) fn tint(colors: &Palette, access: ChannelAccess, emphasis: Emphasis) -> Color32 {
	if access.dim() {
		return colors.muted.gamma_multiply(DIM);
	}
	match emphasis {
		Emphasis::Unavailable => colors.muted.gamma_multiply(DIM),
		Emphasis::Connected => colors.accent,
		Emphasis::Focused | Emphasis::Unread => colors.text_strong,
		Emphasis::Idle => colors.muted,
	}
}

pub(crate) fn trailing(access: ChannelAccess) -> f32 {
	if access.hidden() { EYE + SCROLL } else { 0.0 }
}

pub(crate) fn paint_glyph(
	painter: &egui::Painter,
	access: ChannelAccess,
	icon: Icon,
	glyph: Rect,
	color: Color32,
) {
	if access.limited() {
		// Leave the backdrop visible around the lock instead of painting a surface over it.
		let cutout = lock_badge(glyph)
			.expand(LOCK_GAP)
			.round_to_pixels(painter.pixels_per_point());
		let clip = painter.clip_rect();
		let left =
			Rect::from_min_max(clip.min, Pos2::new(cutout.left(), clip.bottom())).intersect(clip);
		let bottom =
			Rect::from_min_max(Pos2::new(cutout.left(), cutout.bottom()), clip.max).intersect(clip);
		for region in [left, bottom] {
			if region.is_positive() {
				icons::paint(&painter.with_clip_rect(region), icon, glyph, color);
			}
		}
	} else {
		icons::paint(painter, icon, glyph, color);
	}
}

pub(crate) fn paint(
	painter: &egui::Painter,
	access: ChannelAccess,
	row: Rect,
	glyph: Rect,
	color: Color32,
	show_lock: bool,
) {
	if show_lock && access.limited() {
		let badge = lock_badge(glyph);
		icons::paint(painter, Icon::Lock, badge, color);
	}
	if access.hidden() {
		let center = Pos2::new(row.right() - SCROLL - EYE * 0.5, row.center().y);
		icons::paint(
			painter,
			Icon::EyeSlash,
			Rect::from_center_size(center, Vec2::splat(EYE)),
			color,
		);
	}
}

fn lock_badge(glyph: Rect) -> Rect {
	Rect::from_center_size(
		glyph.min + Vec2::new(glyph.width() * LOCK_U, glyph.height() * LOCK_V),
		Vec2::splat(LOCK),
	)
}

pub(crate) fn label(access: ChannelAccess) -> &'static str {
	match (access.muted(), access.hidden(), access.limited()) {
		(false, false, false) => "",
		(true, false, false) => " · Muted",
		(false, true, false) => " · Hidden",
		(false, false, true) => " · Limited",
		(true, true, false) => " · Muted · Hidden",
		(true, false, true) => " · Muted · Limited",
		(false, true, true) => " · Hidden · Limited",
		(true, true, true) => " · Muted · Hidden · Limited",
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn limited_glyph_cutout_stays_inside_scrolled_clip_rect() {
		let mut state = test_support::demo_state();
		let mut snapshot = test_support::permission_snapshot(&state);
		let guild = snapshot.guilds[0].id;
		let channel_id = snapshot.channels[0].id;
		snapshot.channels[0].overwrites = Some(vec![model::permissions::Overwrite {
			id: guild,
			kind: 0,
			allow: 0,
			deny: model::permissions::VIEW_CHANNEL,
		}]);
		state.permissions.replace(snapshot).unwrap();
		let access = state.channel_access(channel_id);
		assert!(access.limited(), "test channel must be limited");

		let ctx = egui::Context::default();
		let scroll_clip = Rect::from_min_max(Pos2::new(0.0, 20.0), Pos2::new(200.0, 100.0));
		let glyph = Rect::from_min_size(Pos2::new(10.0, 14.0), Vec2::splat(16.0));
		let output = ctx.run_ui(Default::default(), |ui| {
			let painter = ui.painter().with_clip_rect(scroll_clip);
			paint_glyph(&painter, access, Icon::Hash, glyph, Color32::WHITE);
		});
		assert!(
			!output.shapes.is_empty(),
			"partially visible glyph should still paint"
		);
		for clipped in &output.shapes {
			assert!(
				scroll_clip.contains_rect(clipped.clip_rect),
				"shape clip {:?} escaped parent scroll clip {:?}",
				clipped.clip_rect,
				scroll_clip
			);
		}
		output.drop_without_applying_deltas();
	}
}
