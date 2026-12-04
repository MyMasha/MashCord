//! One compact, theme-aware account name/badge row for chat and people.
use crate::{
	design::{self, LazyHover},
	icons,
	power_modules::{RoleDotMode, role_dot_mode},
};
use egui::{Color32, Response, Sense, Stroke, Ui, vec2};
use model::User;

/// Diameter of the official RoleDot / BetterRoleDot swatch in logical pixels.
pub(crate) const ROLE_DOT_DIAMETER: f32 = 8.0;
const ROLE_DOT_RADIUS: f32 = ROLE_DOT_DIAMETER * 0.5;
const ROLE_DOT_SLOT: f32 = 10.0;

pub(crate) fn format_role_hex(rgb: u32) -> String {
	format!("#{:06X}", rgb & 0x00FF_FFFF)
}

pub(super) fn name(
	ui: &mut Ui,
	user: &User,
	name: &str,
	size: f32,
	color: (Color32, Option<model::server_roles::Colors>, Color32),
	sense: Sense,
	trailing: f32,
) -> Response {
	let colors = design::palette(ui);
	let dot_mode = role_dot_mode(ui.ctx());
	let dot_rgb = color
		.1
		.map(|role| role.primary)
		.filter(|&rgb| rgb != 0)
		.filter(|_| matches!(dot_mode, RoleDotMode::DotOnly | RoleDotMode::DotAndName));
	let account_label = user.account_label();
	let verified = user.kind == model::AccountKind::VerifiedBot;
	let badge = account_label.map(|text| {
		let key = match text {
			"BOT" => "account-badge-bot",
			"APP" => "account-badge-app",
			_ => "account-badge-webhook",
		};
		ui.painter().layout_no_wrap(
			crate::i18n::translate_if_key(key),
			egui::FontId::proportional(10.0),
			colors.accent_text,
		)
	});
	let reserve = badge.as_ref().map_or(0.0, |text| {
		text.size().x + 8.0 + if verified { 10.0 } else { 0.0 } + ui.spacing().item_spacing.x
	});
	if let Some(rgb) = dot_rgb {
		let clickable = dot_mode == RoleDotMode::DotAndName;
		let (dot_rect, dot_response) = ui.allocate_exact_size(
			vec2(ROLE_DOT_SLOT, 16.0),
			if clickable {
				Sense::click()
			} else {
				Sense::hover()
			},
		);
		let raw = Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
		let dot_color = design::apply_saturation(raw);
		let painter = ui.painter();
		painter.circle_filled(dot_rect.center(), ROLE_DOT_RADIUS, dot_color);
		if design::contrast(dot_color, color.2) < 1.8 {
			painter.circle_stroke(
				dot_rect.center(),
				ROLE_DOT_RADIUS,
				Stroke::new(1.0, colors.border),
			);
		}
		if clickable {
			if dot_response.hovered() || dot_response.has_focus() {
				painter.circle_stroke(
					dot_rect.center(),
					ROLE_DOT_RADIUS + 1.5,
					Stroke::new(1.0, colors.text_strong.gamma_multiply(0.5)),
				);
			}
			let dot_response = dot_response
				.on_hover_cursor(egui::CursorIcon::PointingHand)
				.on_hover_text_with(|| {
					format!("Role color {} — click to copy", format_role_hex(rgb))
				});
			dot_response.widget_info(|| {
				egui::WidgetInfo::labeled(
					egui::Role::Button,
					ui.is_enabled(),
					format!("Copy role color {}", format_role_hex(rgb)),
				)
			});
			if dot_response.clicked() {
				let hex = format_role_hex(rgb);
				ui.ctx().copy_text(hex.clone());
				crate::toasts::enqueue(
					ui.ctx(),
					design::Level::Info,
					format!("Copied role color {hex}"),
				);
			}
		} else {
			dot_response.widget_info(|| {
				egui::WidgetInfo::labeled(
					egui::Role::Label,
					ui.is_enabled(),
					format!("Role color {}", format_role_hex(rgb)),
				)
			});
			dot_response.on_hover_text_with(|| format!("Role color {}", format_role_hex(rgb)));
		}
	}
	let name_role_colors = if dot_mode == RoleDotMode::DotOnly {
		None
	} else {
		color.1
	};
	let width = (ui.available_width() - reserve - trailing).max(0.0);
	// A Nitro name style, when switched on, replaces the role colour like Discord's.
	let response = ui
		.scope(|ui| {
			ui.set_max_width(width);
			crate::name_styles::label(
				ui,
				crate::name_styles::style(user),
				name,
				egui::FontId::new(size, design::medium_family(ui.ctx())),
				name_role_colors,
				color.2,
				color.0,
				sense,
				false,
			)
		})
		.inner;
	if let Some(text) = badge {
		let verified_width = if verified { 10.0 } else { 0.0 };
		let (rect, badge) = ui.allocate_exact_size(
			vec2(text.size().x + 8.0 + verified_width, 16.0),
			Sense::hover(),
		);
		ui.painter().rect_filled(rect, 3, colors.accent);
		if verified {
			icons::paint(
				ui.painter(),
				icons::Icon::Check,
				egui::Rect::from_center_size(
					egui::pos2(rect.left() + 8.5, rect.center().y),
					vec2(9.0, 9.0),
				),
				colors.accent_text,
			);
		}
		ui.painter().galley(
			egui::pos2(
				rect.left() + 4.0 + verified_width,
				rect.center().y - text.size().y * 0.5,
			),
			text,
			colors.accent_text,
		);
		let description_key = match (account_label, verified) {
			(_, true) => "account-badge-verified-bot-description",
			(Some("BOT"), _) => "account-badge-bot-description",
			(Some("APP"), _) => "account-badge-app-description",
			_ => "account-badge-webhook-description",
		};
		let description = crate::i18n::translate_if_key(description_key);
		badge.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &description));
		badge.on_hover_text(description);
	}
	response
}
