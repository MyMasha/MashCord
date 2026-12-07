//! Transient notices: one outcome, stated once, that then leaves on its own.
//!
//! A status line has no natural end, so a failed action strands its text in the chrome
//! until something unrelated overwrites it. Every toast here carries a deadline instead,
//! which is the whole point of the type: nothing pushed can outlive it. Hovering holds
//! the deadline open so a notice cannot expire out from under someone reading it.
//!
//! Colours, icons and severities come from [`crate::design`], so a toast and an inline
//! [`crate::design::notice`] read as the same message in two places.
use crate::{design, icons};
use egui::{Align2, Stroke};

/// How long a toast rests on screen once drawn. Problems outlast pleasantries.
fn lifetime(level: design::Level) -> f64 {
	match level {
		design::Level::Info | design::Level::Success => 4.0,
		design::Level::Warning => 6.0,
		design::Level::Error => 7.5,
	}
}
/// Trailing fade, counted inside the lifetime.
const FADE: f64 = 0.45;
/// Entry fade and slide; a handful of frames, then the toast is a still image again.
const APPEAR: f64 = 0.18;
const SLIDE: f32 = 10.0;
/// Older notices are dropped past this. A stack of toasts is just a status line again.
const MAX: usize = 3;
/// Longest line before the text wraps; shorter notices shrink the card to fit.
const TEXT_WIDTH: f32 = 340.0;
const BADGE: f32 = 24.0;
const RADIUS: u8 = 10;
const GAP: f32 = 8.0;

struct Toast {
	id: u64,
	level: design::Level,
	text: String,
	/// Deadline, set on the first frame this toast is actually drawn so one pushed while
	/// another view is up does not expire unseen.
	deadline: Option<f64>,
	/// First frame drawn, for the entry animation.
	shown: Option<f64>,
}

#[derive(Default)]
pub struct Toasts {
	items: Vec<Toast>,
	next_id: u64,
}

const PENDING_TOASTS_KEY: &str = "pending-toasts";

/// Queues a brief toast from any widget holding `&egui::Context` (bounded to `MAX` per frame).
pub(crate) fn enqueue(ctx: &egui::Context, level: design::Level, text: impl Into<String>) {
	let text = text.into();
	ctx.data_mut(|data| {
		let queue = data.get_temp_mut_or_default::<Vec<(design::Level, String)>>(egui::Id::unique(
			PENDING_TOASTS_KEY,
		));
		if queue.len() < MAX {
			queue.push((level, text));
		}
	});
}

impl Toasts {
	/// Drains widget-queued toasts into `self`.
	pub(crate) fn drain_queued(&mut self, ctx: &egui::Context) {
		let queued = ctx.data_mut(|data| {
			std::mem::take(
				data.get_temp_mut_or_default::<Vec<(design::Level, String)>>(egui::Id::unique(
					PENDING_TOASTS_KEY,
				)),
			)
		});
		for (level, text) in queued {
			self.push(level, text);
		}
	}
	/// States `text` briefly. Repeating a notice that is still on screen restarts its
	/// deadline rather than stacking a copy, so a repeated failure reads as one event.
	pub fn push(&mut self, level: design::Level, text: impl Into<String>) {
		let text = text.into();
		if let Some(shown) = self
			.items
			.iter_mut()
			.find(|toast| toast.level == level && toast.text == text)
		{
			shown.deadline = None;
			return;
		}
		self.items.push(Toast {
			id: self.next_id,
			level,
			text,
			deadline: None,
			shown: None,
		});
		self.next_id += 1;
		if self.items.len() > MAX {
			self.items.remove(0);
		}
	}
	/// Draws the live toasts stacked under the window chrome. `top` is the inset that
	/// clears whatever the caller draws above them.
	pub fn show(&mut self, ctx: &egui::Context, top: f32) {
		if self.items.is_empty() {
			return;
		}
		let now = ctx.input(|input| input.time);
		let reduced_motion = crate::power_modules::reduced_motion(ctx);
		let colors = design::palette_for(ctx);
		let shadow = ctx.style_of(ctx.theme()).visuals.window_shadow;
		let mut offset = top;
		// Badge, close button and padding take about 80 points beside the text.
		let text_width = TEXT_WIDTH.min((ctx.content_rect().width() - 96.0).max(60.0));
		let mut appearing = false;
		let mut any_dismissed = false;
		let mut any_restored = false;
		for toast in &mut self.items {
			let deadline = *toast.deadline.get_or_insert(now + lifetime(toast.level));
			let remaining = deadline - now;
			if remaining <= 0.0 {
				continue;
			}
			let appear = if reduced_motion {
				1.0_f32
			} else {
				let linear = ((now - *toast.shown.get_or_insert(now)) / APPEAR).clamp(0.0, 1.0);
				appearing |= linear < 1.0;
				// Ease out: quick start, soft landing.
				1.0 - (1.0 - linear as f32).powi(3)
			};
			let (tint, icon) = match toast.level {
				design::Level::Info => (colors.accent, icons::Icon::Bell),
				design::Level::Success => (colors.positive, icons::Icon::Check),
				design::Level::Warning => (colors.warning, icons::Icon::ShieldWarning),
				design::Level::Error => (colors.danger, icons::Icon::ShieldWarning),
			};
			let mut dismissed = false;
			let response = egui::Area::new(egui::Id::unique(("toast", toast.id)))
				.anchor(
					Align2::CENTER_TOP,
					egui::vec2(0.0, offset - SLIDE * (1.0 - appear)),
				)
				.order(egui::Order::Foreground)
				.show(ctx, |ui| {
					let fade = if reduced_motion {
						1.0
					} else {
						(remaining / FADE).clamp(0.0, 1.0) as f32
					};
					ui.set_opacity(fade * appear);
					// Severity lives in the badge alone; the card stays the same neutral
					// surface as every other popover, sized to what it says.
					egui::Frame::new()
						.fill(colors.raised.to_opaque())
						.stroke(Stroke::new(1.0, colors.border))
						.corner_radius(RADIUS)
						.shadow(shadow)
						.inner_margin(egui::Margin {
							left: 10,
							right: 6,
							top: 8,
							bottom: 8,
						})
						.show(ui, |ui| {
							ui.horizontal(|ui| {
								ui.spacing_mut().item_spacing.x = 10.0;
								let (badge, _) = ui.allocate_exact_size(
									egui::Vec2::splat(BADGE),
									egui::Sense::hover(),
								);
								ui.painter().circle_filled(
									badge.center(),
									BADGE / 2.0,
									tint.gamma_multiply(0.16),
								);
								icons::paint(ui.painter(), icon, badge.shrink(5.5), tint);
								let text = ui.painter().layout(
									toast.text.clone(),
									egui::FontId::proportional(13.5),
									colors.text_strong,
									text_width,
								);
								ui.add(egui::Label::new(text).selectable(false));
								ui.spacing_mut().item_spacing.x = 4.0;
								dismissed |= icons::button(
									ui,
									icons::Icon::Close,
									24.0,
									&crate::i18n::translate("toasts-show-dismiss"),
								)
								.clicked();
							});
						});
				})
				.response;
			offset += response.rect.height() + GAP;
			// Reading is not a race: rest the pointer on a toast and it waits.
			if dismissed {
				any_dismissed = true;
				toast.deadline = Some(now);
			} else if response.contains_pointer() {
				if !reduced_motion && remaining < FADE {
					any_restored = true;
				}
				toast.deadline = Some(now + lifetime(toast.level));
			}
		}
		self.items
			.retain(|toast| toast.deadline.is_none_or(|deadline| deadline > now));
		// A resting toast is a still image, so sleep until the soonest fade begins and
		// only then drive frames; repainting for the whole lifetime burns a CPU core to
		// redraw the same pixels. Hovering pushes its deadline out and reschedules here.
		let fade_lead = if reduced_motion { 0.0 } else { FADE };
		let fade_in = self
			.items
			.iter()
			.filter_map(|toast| toast.deadline)
			.map(|deadline| deadline - fade_lead - now)
			.fold(f64::INFINITY, f64::min);
		if appearing || any_dismissed || any_restored || fade_in <= 0.0 {
			ctx.request_repaint();
		} else if fade_in.is_finite() {
			ctx.request_repaint_after(std::time::Duration::from_secs_f64(fade_in));
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn toast_dismiss_button_has_accessible_24px_hitbox() {
		let ctx = egui::Context::default();
		crate::design::apply(&ctx);
		ctx.enable_accesskit();
		let mut toasts = Toasts::default();
		toasts.push(design::Level::Info, "Saved changes");
		let dismiss_label = crate::i18n::translate("toasts-show-dismiss");
		let mut dismiss_bounds = None;
		for frame in 0..2 {
			let output = ctx.run_ui(
				egui::RawInput {
					time: Some(1.0 + f64::from(frame) * 0.5),
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(800.0, 400.0),
					)),
					focused: true,
					..Default::default()
				},
				|ui| {
					toasts.show(ui.ctx(), 16.0);
				},
			);
			if let Some(update) = output.platform_output.accesskit_update.as_ref() {
				for (_, node) in &update.nodes {
					if node.role() == egui::accesskit::Role::Button
						&& node.label() == Some(dismiss_label.as_str())
					{
						dismiss_bounds = node.bounds();
					}
				}
			}
			output.drop_without_applying_deltas();
		}
		let bounds = dismiss_bounds.expect("toast dismiss button accesskit bounds");
		assert!(
			bounds.width() >= 24.0 && bounds.height() >= 24.0,
			"toast dismiss hitbox must be >= 24x24, got {}x{}",
			bounds.width(),
			bounds.height()
		);
	}

	#[test]
	fn reduced_motion_does_not_spin_and_dismiss_repaints_immediately() {
		let ctx = egui::Context::default();
		crate::design::apply(&ctx);
		let mut cfg = model::PowerModulesConfig::default();
		cfg.set_enabled(model::PowerModuleId::ReducedMotion, true);
		crate::power_modules::publish(&ctx, &std::sync::Arc::new(cfg));

		let mut toasts = Toasts::default();
		toasts.push(design::Level::Info, "Saved changes");

		let run = |time: f64, events: Vec<egui::Event>, toasts: &mut Toasts| {
			let output = ctx.run_ui(
				egui::RawInput {
					time: Some(time),
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(800.0, 400.0),
					)),
					focused: true,
					events,
					..Default::default()
				},
				|ui| toasts.show(ui.ctx(), 16.0),
			);
			let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
			output.drop_without_applying_deltas();
			delay
		};

		// First frames settle the new Area and set deadline = 1.0 + 4.0 = 5.0; at t = 4.8
		// (0.2s left, inside the normal 0.45s fade window), reduced motion renders no fade and
		// must sleep until expiry rather than spin.
		run(1.0, vec![], &mut toasts);
		run(2.0, vec![], &mut toasts);
		let delay = run(4.8, vec![], &mut toasts);
		assert!(
			delay > std::time::Duration::from_millis(100),
			"reduced motion must not spin continuous repaints near expiry: {delay:?}"
		);

		// Clicking the dismiss button removes the only toast and must schedule an immediate repaint.
		ctx.enable_accesskit();
		let dismiss_label = crate::i18n::translate("toasts-show-dismiss");
		let output = ctx.run_ui(
			egui::RawInput {
				time: Some(4.85),
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(800.0, 400.0),
				)),
				focused: true,
				..Default::default()
			},
			|ui| toasts.show(ui.ctx(), 16.0),
		);
		let bounds = output
			.platform_output
			.accesskit_update
			.as_ref()
			.and_then(|update| {
				update.nodes.iter().find_map(|(_, node)| {
					(node.role() == egui::accesskit::Role::Button
						&& node.label() == Some(dismiss_label.as_str()))
					.then(|| node.bounds())
					.flatten()
				})
			})
			.expect("dismiss button bounds");
		output.drop_without_applying_deltas();
		let center = egui::pos2(
			((bounds.x0 + bounds.x1) * 0.5) as f32,
			((bounds.y0 + bounds.y1) * 0.5) as f32,
		);
		run(
			4.86,
			vec![
				egui::Event::PointerMoved(center),
				egui::Event::PointerButton {
					pos: center,
					button: egui::PointerButton::Primary,
					pressed: true,
					modifiers: egui::Modifiers::NONE,
				},
			],
			&mut toasts,
		);
		let dismiss_delay = run(
			4.87,
			vec![
				egui::Event::PointerMoved(center),
				egui::Event::PointerButton {
					pos: center,
					button: egui::PointerButton::Primary,
					pressed: false,
					modifiers: egui::Modifiers::NONE,
				},
			],
			&mut toasts,
		);
		assert!(toasts.items.is_empty(), "clicked toast must be removed");
		assert_eq!(
			dismiss_delay,
			std::time::Duration::ZERO,
			"dismissing the last toast must request an immediate repaint"
		);
	}
}
