//! Own messages waiting for Discord: dimmed like Discord's optimistic rows, with every
//! attachment shown and one upload strip for the whole batch.
use client_core::{Pending, State};
use egui::RichText;
use model::Delivery;

use crate::{attachments, design, icons};

/// One file of a pending batch; the texture is the composer thumbnail, never re-decoded here.
pub struct UploadFile {
	pub bytes: u64,
	pub preview: Option<egui::TextureHandle>,
}
pub struct Upload {
	pub nonce: String,
	pub files: Vec<UploadFile>,
	/// Bytes handed to HTTP over the whole batch; never a delivery receipt.
	pub progress: Option<(u64, u64)>,
}
impl Upload {
	pub fn bytes(&self) -> u64 {
		self.files.iter().map(|file| file.bytes).sum()
	}
}

/// Attachment tile width and overall card width follow the confirmed-message layout.
const MAX_WIDTH: f32 = 432.0;

pub fn show(
	ui: &mut egui::Ui,
	pending: &Pending,
	// Whether the row continues a group, and the gap above a new group.
	(compact, gap, irc): (bool, i8, bool),
	state: &State,
	media: (
		&mut crate::avatars::Avatars,
		&mut Option<String>,
		&mut crate::profiles::ProfileSession,
		&mut Option<model::Id>,
		&mut crate::markdown::FormatCache,
	),
	upload: Option<&Upload>,
	(restore, dismiss, cancel): (&mut Option<String>, &mut Option<String>, &mut bool),
) {
	let colors = design::palette(ui);
	let (avatars, opening, profile, channel, formats) = media;
	let compact = compact || irc;
	let upload = upload.filter(|upload| upload.nonce == pending.nonce);
	let sending = pending.delivery == Delivery::Sending;
	let artwork = pending.attachments.len() == 1
		&& attachments::artwork_edge(&pending.attachments[0]).is_some();
	let status = crate::i18n::translate(match pending.delivery {
		Delivery::Sending => "pending-status-sending",
		Delivery::Ambiguous => "pending-status-unknown",
		Delivery::Rejected => "pending-status-not-sent",
		Delivery::Confirmed => "pending-status-sent",
	});
	egui::Frame::NONE
		.inner_margin(egui::Margin {
			left: 16,
			right: 16,
			top: if irc {
				3
			} else if compact {
				1
			} else {
				gap
			},
			bottom: 1,
		})
		.show(ui, |ui| {
			ui.spacing_mut().item_spacing = egui::vec2(16.0, 4.0);
			ui.horizontal_top(|ui| {
				if irc {
					// Match a compact timeline row: a time-wide slot, the author, then the body.
					let body_spacing = ui.spacing().item_spacing.x;
					let line = ui.text_style_height(&egui::TextStyle::Body);
					ui.spacing_mut().item_spacing.x = 8.0;
					let time = ui.painter().layout_no_wrap(
						"00:00".into(),
						egui::FontId::proportional(12.0),
						colors.muted,
					);
					ui.allocate_exact_size(egui::vec2(time.size().x, line), egui::Sense::hover());
					let width = crate::timeline::compact_author_width(ui.available_width());
					crate::timeline::compact_header(
						ui,
						width,
						egui::FontId::new(15.5, design::medium_family(ui.ctx())),
						|ui| {
							ui.set_max_width(width);
							ui.add(
								egui::Label::new(
									design::medium(
										ui,
										state.user.as_ref().map_or_else(
											|| crate::i18n::translate("pending-show-you"),
											|u| u.name.clone(),
										),
										15.5,
									)
									.color(colors.muted),
								)
								.truncate()
								.selectable(false),
							);
						},
					);
					ui.spacing_mut().item_spacing.x = body_spacing;
				} else if compact {
					ui.allocate_exact_size(
						egui::vec2(40.0, crate::timeline::MESSAGE_LINE),
						egui::Sense::hover(),
					);
				} else {
					ui.scope(|ui| {
						ui.set_opacity(0.55);
						if let Some(user) = &state.user {
							avatars.show(ui, user, 40.0, state.demo);
						} else {
							ui.allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
						}
					});
				}
				ui.vertical(|ui| {
					ui.set_width(ui.available_width());
					let mut text_line = egui::Rect::NOTHING;
					if !compact
						|| matches!(pending.delivery, Delivery::Rejected | Delivery::Ambiguous)
					{
						ui.horizontal_wrapped(|ui| {
							ui.spacing_mut().item_spacing.x = 8.0;
							if !compact {
								ui.label(
									design::medium(
										ui,
										state.user.as_ref().map_or_else(
											|| crate::i18n::translate("pending-show-you"),
											|u| u.name.clone(),
										),
										15.5,
									)
									.color(colors.muted),
								);
							}
							ui.label(RichText::new(&status).size(12.0).color(
								if pending.delivery == Delivery::Rejected {
									colors.danger
								} else {
									colors.muted
								},
							));
						});
					}
					if !pending.content.is_empty() {
						ui.scope(|ui| {
							ui.set_opacity(0.55);
							// Pending gray (or failure red) so confirmation visibly replaces the row.
							ui.visuals_mut().override_text_color =
								Some(if pending.delivery == Delivery::Rejected {
									colors.danger
								} else {
									colors.muted
								});
							// Source equality in FormatCache also handles a nonce hash collision.
							let formatted = formats.get(
								model::Id(egui::Id::unique(&pending.nonce).value()),
								&pending.content,
							);
							let id = ui.scope_id().with("spoilers");
							let mut revealed =
								ui.data_mut(|data| data.get_temp::<u32>(id).unwrap_or(0));
							let mut surface = crate::select::Surface::new(ui, "pending-body");
							let jumbo = formatted.jumbo();
							text_line = ui
								.scope(|ui| {
									if jumbo {
										crate::design::jumbo_emoji(ui);
									}
									let source = crate::mentions::MentionSource {
										state,
										channel: pending.channel,
									};
									formatted.show_references(
										ui,
										opening,
										&crate::mentions::known_users(state, pending.channel),
										Some(&source),
										profile,
										(
											&state.channels,
											channel,
											&state.guilds,
											crate::mentions::known_roles(state, pending.channel),
										),
										(avatars, state.demo, &mut revealed),
										&mut surface,
										crate::design::MessageCardSurface::Conversation,
									);
								})
								.response
								.rect;
							surface.finish(ui);
							if revealed != 0 {
								ui.data_mut(|data| data.insert_temp(id, revealed));
							}
						})
						.response
						.on_hover_text(status);
					}
					if let Some(sticker) = &pending.sticker {
						ui.scope(|ui| {
							ui.set_opacity(if sending { 0.55 } else { 1.0 });
							let edge = ui.available_width().min(160.0);
							avatars.sticker_image(ui, sticker, egui::Vec2::splat(edge), state.demo);
						});
					}
					if !pending.attachments.is_empty() {
						ui.scope(|ui| {
							ui.set_max_width(ui.available_width().min(MAX_WIDTH));
							// Discord fades the optimistic row until the server echoes it.
							ui.set_opacity(if sending { 0.6 } else { 1.0 });
							files(ui, pending, upload);
						});
					}
					if sending && !artwork {
						if !pending.attachments.is_empty() {
							ui.add_space(2.0);
							ui.scope(|ui| {
								ui.set_max_width(ui.available_width().min(MAX_WIDTH));
								upload_strip(ui, pending, upload, cancel);
							});
						}
					} else if !sending && pending.delivery != Delivery::Confirmed {
						if pending.delivery == Delivery::Ambiguous {
							ui.label(
								RichText::new(crate::i18n::translate(
									"pending-show-check-the-conversation-before-sending-again",
								))
								.small()
								.color(colors.muted),
							);
						}
						ui.horizontal(|ui| {
							if ui
								.button(crate::i18n::translate_if_key(
									&(if pending.sticker.is_some() {
										crate::i18n::translate("pending-show-dismiss")
									} else {
										crate::i18n::translate("pending-show-restore-to-composer")
									}),
								))
								.clicked()
							{
								*restore = Some(pending.nonce.clone());
							}
							// A sticker row's only action already dismisses it.
							if pending.sticker.is_none()
								&& ui
									.button(crate::i18n::translate("pending-show-dismiss"))
									.clicked()
							{
								*dismiss = Some(pending.nonce.clone());
							}
						});
					}
					crate::timeline::fill_header_line(ui, compact, text_line);
				});
			});
		});
}

/// Image thumbnails in the confirmed-message grid, then one card per other file.
fn files(ui: &mut egui::Ui, pending: &Pending, upload: Option<&Upload>) {
	let colors = design::palette(ui);
	let file = |index: usize| upload.and_then(|upload| upload.files.get(index));
	let images: Vec<(&str, &egui::TextureHandle)> = pending
		.attachments
		.iter()
		.enumerate()
		.filter_map(|(index, filename)| {
			file(index)
				.and_then(|file| file.preview.as_ref())
				.map(|preview| (filename.as_str(), preview))
		})
		.collect();
	if !images.is_empty() {
		let no_mosaic = crate::power_modules::enabled(ui.ctx(), model::PowerModuleId::NoMosaic);
		let (columns, size) =
			attachments::image_layout_for(images.len(), ui.available_width(), no_mosaic);
		ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
		for row in images.chunks(columns) {
			ui.horizontal_top(|ui| {
				for (filename, texture) in row {
					let source = texture.resolution_vec2();
					let scale = (size.x / source.x).min(size.y / source.y);
					let artwork = attachments::artwork_edge(filename);
					let fitted = if let Some(edge) = artwork {
						egui::Vec2::splat(edge.min(size.x).min(size.y))
					} else if !no_mosaic && images.len() > 1 {
						// Grid tiles share one height so rows stay aligned, like Discord.
						egui::vec2(size.x, size.y)
					} else {
						source * scale.clamp(f32::EPSILON, 1.0)
					};
					let (rect, _) = ui.allocate_exact_size(fitted, egui::Sense::hover());
					if artwork.is_none() {
						ui.painter().rect_filled(rect, 8, colors.raised);
					}
					let shown = if images.len() > 1 {
						egui::Rect::from_center_size(rect.center(), source * scale).intersect(rect)
					} else {
						rect
					};
					ui.put(
						shown,
						egui::Image::from_texture(*texture)
							.fit_to_exact_size(shown.size())
							.corner_radius(8),
					);
				}
			});
		}
	}
	for (index, filename) in pending.attachments.iter().enumerate() {
		if file(index).is_some_and(|file| file.preview.is_some()) {
			continue;
		}
		let kind = attachments::file_kind(filename, None);
		egui::Frame::new()
			.fill(colors.raised)
			.stroke(egui::Stroke::new(1.0, colors.border))
			.corner_radius(8)
			.inner_margin(egui::Margin::symmetric(12, 10))
			.show(ui, |ui| {
				ui.set_width(ui.available_width());
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 10.0;
					icons::inline(ui, kind.icon(), 32.0, kind.tint(&colors));
					ui.vertical(|ui| {
						ui.spacing_mut().item_spacing.y = 0.0;
						ui.add(
							egui::Label::new(
								design::medium(ui, filename, 14.0).color(colors.text_strong),
							)
							.truncate()
							.selectable(false),
						)
						.on_hover_text(filename);
						if let Some(file) = file(index) {
							ui.add(
								egui::Label::new(
									RichText::new(attachments::format_size(file.bytes))
										.size(12.0)
										.color(colors.muted),
								)
								.selectable(false),
							);
						}
					});
				});
			});
	}
}

/// One compact progress card for the whole batch, with Discord's dismiss cross.
fn upload_strip(ui: &mut egui::Ui, pending: &Pending, upload: Option<&Upload>, cancel: &mut bool) {
	let colors = design::palette(ui);
	let count = pending.attachments.len();
	let title = if count == 1 {
		format!("Uploading {}", pending.attachments[0])
	} else {
		format!("Uploading {count} files")
	};
	let (fraction, detail) = match upload.and_then(|u| u.progress) {
		Some((sent, total)) if total > 0 && sent < total => (
			(sent as f32 / total as f32).clamp(0.0, 1.0),
			format!(
				"{} of {} · {}%",
				attachments::format_size(sent),
				attachments::format_size(total),
				sent.saturating_mul(100) / total
			),
		),
		Some((_, total)) if total > 0 => (1.0, "Sending message…".into()),
		_ => (
			0.0,
			match upload {
				Some(upload) => format!(
					"Preparing upload · {}",
					attachments::format_size(upload.bytes())
				),
				None => "Preparing upload…".into(),
			},
		),
	};
	egui::Frame::new()
		.fill(colors.raised)
		.stroke(egui::Stroke::new(1.0, colors.border))
		.corner_radius(8)
		.inner_margin(egui::Margin::symmetric(12, 10))
		.show(ui, |ui| {
			ui.set_width(ui.available_width());
			ui.spacing_mut().item_spacing.y = 4.0;
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 8.0;
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					if upload.is_some()
						&& icons::button(
							ui,
							icons::Icon::Close,
							24.0,
							&crate::i18n::translate("pending-upload-strip-cancel-upload"),
						)
						.on_hover_text(crate::i18n::translate(
							"pending-upload-strip-the-message-may-already-have-reached-discord-check-the-conversation",
						))
						.clicked()
					{
						*cancel = true;
					}
					ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
						ui.vertical(|ui| {
							ui.spacing_mut().item_spacing.y = 0.0;
							ui.add(
								egui::Label::new(
									design::medium(ui, title, 14.0).color(colors.text_strong),
								)
								.truncate()
								.selectable(false),
							);
							ui.add(
								egui::Label::new(
									RichText::new(detail).size(12.0).color(colors.muted),
								)
								.truncate()
								.selectable(false),
							);
						});
					});
				});
			});
			let (bar, _) =
				ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
			ui.painter().rect_filled(bar, 3, colors.hover);
			if fraction > 0.0 {
				let fill = egui::Rect::from_min_size(
					bar.min,
					egui::vec2((bar.width() * fraction).max(6.0), bar.height()),
				);
				ui.painter().rect_filled(fill, 3, colors.accent);
			}
		});
}

#[cfg(test)]
mod tests {
	use crate::timeline::TimelineView;
	use client_core::{Command, Envelope, Event, State, auth::Failure};
	use model::{Delivery, Id};

	fn send(state: &mut State, text: &str) -> String {
		state.drafts.insert(state.selected.unwrap(), text.into());
		let Command::Send { nonce, .. } = state.prepare_send().unwrap() else {
			panic!("expected send command")
		};
		nonce
	}

	fn apply(state: &mut State, event: Event) {
		state.apply(Envelope {
			generation: state.generation,
			event,
		});
	}

	fn render(
		ctx: &egui::Context,
		view: &mut TimelineView,
		state: &mut State,
		width: f32,
		mut events: Vec<egui::Event>,
	) -> Vec<(String, egui::Rect, egui::Color32)> {
		fn collect(shape: &egui::Shape, out: &mut Vec<(String, egui::Rect, egui::Color32)>) {
			match shape {
				egui::Shape::Text(text) => out.push((
					text.galley.job.text.clone(),
					text.visual_bounding_rect(),
					text.galley.job.sections[0].format.color,
				)),
				egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| collect(s, out)),
				_ => {}
			}
		}
		let mut painted = Vec::new();
		let mut avatars = crate::avatars::Avatars::default();
		for _ in 0..6 {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(width, 600.0),
					)),
					events: std::mem::take(&mut events),
					..Default::default()
				},
				|ui| {
					view.show(
						ui,
						state,
						&mut None,
						&mut None,
						(
							&mut avatars,
							&mut crate::profiles::ProfileSession::default(),
						),
						None,
					)
				},
			);
			painted.clear();
			for shape in &output.shapes {
				collect(&shape.shape, &mut painted);
			}
			output.drop_without_applying_deltas();
		}
		painted
	}

	#[test]
	fn pending_full_body_turns_into_one_confirmed_row_in_either_arrival_order() {
		for (width, theme) in [(900.0, egui::Theme::Dark), (300.0, egui::Theme::Light)] {
			for gateway_first in [false, true] {
				let ctx = egui::Context::default();
				crate::design::apply(&ctx);
				ctx.set_theme(theme);
				let mut state = test_support::demo_state();
				state.timeline.clear();
				state.read_state.reset();
				let body = "This synthetic outgoing message is deliberately longer than eighty characters so its complete body must be visible while sending.";
				let nonce = send(&mut state, body);
				let mut view = TimelineView::default();
				let pending = render(&ctx, &mut view, &mut state, width, vec![]);
				let rows: Vec<_> = pending.iter().filter(|(s, _, _)| s == body).collect();
				assert_eq!(rows.len(), 1, "pending body must appear without truncation");
				let pending_color = rows[0].2;
				if width < 400.0 {
					assert!(rows[0].1.height() > 30.0, "long body must wrap");
				}
				let mut message = test_support::message(900, state.selected.unwrap());
				message.author = state.user.clone().unwrap();
				message.content = body.into();
				message.nonce = Some(nonce.clone());
				let gateway = Event::Message(message.clone());
				let rest = Event::SendResult {
					nonce,
					result: Ok(message),
				};
				let events = if gateway_first {
					[gateway, rest]
				} else {
					[rest, gateway]
				};
				for event in events {
					apply(&mut state, event);
					let confirmed = render(&ctx, &mut view, &mut state, width, vec![]);
					let rows: Vec<_> = confirmed.iter().filter(|(s, _, _)| s == body).collect();
					assert_eq!(
						rows.len(),
						1,
						"confirmation must replace, not duplicate, pending text"
					);
					assert_ne!(
						rows[0].2, pending_color,
						"confirmed text must lose pending gray"
					);
					assert!(state.pending.is_empty());
				}
			}
		}
	}

	#[test]
	fn pending_failures_keep_restore_action_and_other_channels_stay_hidden() {
		for (failure, label) in [
			(Failure::Forbidden, "Not sent"),
			(Failure::Ambiguous, "Delivery unknown"),
		] {
			let ctx = egui::Context::default();
			crate::design::apply(&ctx);
			let mut state = test_support::demo_state();
			state.timeline.clear();
			state.read_state.reset();
			let nonce = send(&mut state, "Failed synthetic body");
			let other = send(&mut state, "Other channel body");
			state
				.pending
				.iter_mut()
				.find(|p| p.nonce == other)
				.unwrap()
				.channel = Id(21);
			apply(
				&mut state,
				Event::SendResult {
					nonce: nonce.clone(),
					result: Err(failure),
				},
			);
			let mut view = TimelineView::default();
			let painted = render(&ctx, &mut view, &mut state, 500.0, vec![]);
			assert!(painted.iter().any(|(s, _, _)| s == "Failed synthetic body"));
			assert!(painted.iter().any(|(s, _, _)| s == label));
			assert!(!painted.iter().any(|(s, _, _)| s == "Other channel body"));
			let position = painted
				.iter()
				.find(|(s, _, _)| s == "Restore to composer")
				.unwrap()
				.1
				.center();
			let click = [true, false].map(|pressed| egui::Event::PointerButton {
				pos: position,
				button: egui::PointerButton::Primary,
				pressed,
				modifiers: egui::Modifiers::NONE,
			});
			render(
				&ctx,
				&mut view,
				&mut state,
				500.0,
				vec![
					egui::Event::PointerMoved(position),
					click[0].clone(),
					click[1].clone(),
				],
			);
			assert_eq!(view.restore_pending.as_deref(), Some(nonce.as_str()));
			state.selected = Some(Id(21));
			let painted = render(&ctx, &mut view, &mut state, 500.0, vec![]);
			assert!(painted.iter().any(|(s, _, _)| s == "Other channel body"));
			assert!(!painted.iter().any(|(s, _, _)| s == "Failed synthetic body"));
		}
	}

	#[test]
	fn many_pending_rows_follow_the_last_row_and_prune_on_channel_switch() {
		let ctx = egui::Context::default();
		crate::design::apply(&ctx);
		let mut state = test_support::demo_state();
		state.timeline.clear();
		state.read_state.reset();
		for index in 0..40 {
			send(&mut state, &format!("Pending synthetic row {index}"));
		}
		let mut view = TimelineView::default();
		let painted = render(&ctx, &mut view, &mut state, 320.0, vec![]);
		let last = painted
			.iter()
			.find(|(s, _, _)| s == "Pending synthetic row 39")
			.unwrap();
		assert!(
			last.1.top() >= 0.0 && last.1.bottom() <= 600.0,
			"last pending row must be visible"
		);
		assert!(view.following);
		state.selected = Some(Id(21));
		render(&ctx, &mut view, &mut state, 320.0, vec![]);
		assert!(view.pending_heights.is_empty());
	}

	#[test]
	fn restore_processing_preserves_existing_drafts_and_ignores_late_confirmations() {
		for scenario in 0..4 {
			let ctx = egui::Context::default();
			crate::design::apply(&ctx);
			let mut state = test_support::demo_state();
			let channel = state.selected.unwrap();
			let nonce = send(&mut state, "Text to recover");
			state.pending[0].delivery = Delivery::Ambiguous;
			state.pending[0].attachments = vec!["example.txt".into()];
			if scenario == 1 {
				state.drafts.insert(channel, "Newer draft".into());
			} else if scenario == 2 {
				state.pending.clear(); // Confirmation can arrive after the restore click.
			} else if scenario == 3 {
				for id in 1000..1064 {
					state.drafts.insert(Id(id), "Other draft".into());
				}
			}
			let mut messaging = crate::MessagingUi::default();
			messaging.restore_pending(&mut state, channel, &nonce);
			match scenario {
				0 => {
					assert_eq!(state.drafts[&channel], "Text to recover");
					assert!(state.pending.is_empty());
					assert!(state.status.contains("reselect the attachment"));
					assert!(messaging.draft_changes.contains(&channel));
				}
				1 => {
					assert_eq!(state.drafts[&channel], "Newer draft");
					assert_eq!(state.pending.len(), 1);
				}
				2 => assert!(!state.drafts.contains_key(&channel)),
				_ => {
					assert!(!state.drafts.contains_key(&channel));
					assert_eq!(state.pending.len(), 1);
					assert_eq!(state.drafts.len(), 64);
				}
			}
		}
	}

	#[test]
	fn sending_from_scrolled_history_returns_to_latest_without_resending() {
		fn composer_rect(shape: &egui::Shape) -> Option<egui::Rect> {
			match shape {
				egui::Shape::Text(text) if text.galley.job.text == "Send from historical view" => {
					Some(text.visual_bounding_rect())
				}
				egui::Shape::Vec(shapes) => shapes.iter().find_map(composer_rect),
				_ => None,
			}
		}
		for targeted in [false, true] {
			let ctx = egui::Context::default();
			crate::design::apply(&ctx);
			let mut state = test_support::demo_state();
			state.read_state.reset();
			let channel = state.selected.unwrap();
			state
				.drafts
				.insert(channel, "Send from historical view".into());
			let mut messaging = crate::MessagingUi::default();
			let frame = |messaging: &mut crate::MessagingUi, state: &mut State, events| {
				let mut commands = Vec::new();
				let output = ctx.run_ui(
					egui::RawInput {
						screen_rect: Some(egui::Rect::from_min_size(
							egui::Pos2::ZERO,
							egui::vec2(1000.0, 700.0),
						)),
						events,
						..Default::default()
					},
					|ui| commands.extend(messaging.show(ui, state)),
				);
				let rect = output
					.shapes
					.iter()
					.find_map(|shape| composer_rect(&shape.shape));
				output.drop_without_applying_deltas();
				(commands, rect)
			};
			for _ in 0..6 {
				frame(&mut messaging, &mut state, vec![]);
			}
			let position = frame(&mut messaging, &mut state, vec![])
				.1
				.expect("draft is rendered")
				.center();
			let click = [true, false].map(|pressed| egui::Event::PointerButton {
				pos: position,
				button: egui::PointerButton::Primary,
				pressed,
				modifiers: egui::Modifiers::NONE,
			});
			frame(
				&mut messaging,
				&mut state,
				vec![
					egui::Event::PointerMoved(position),
					click[0].clone(),
					click[1].clone(),
				],
			);
			let editor = ctx
				.memory(|memory| memory.focused())
				.expect("click focuses composer");
			messaging.timeline.browse_away();
			messaging.timeline.anchor = Some((state.timeline.row_ids().next().unwrap(), 0.0));
			messaging.timeline.revision = u64::MAX;
			state.history_targeted = targeted;
			frame(&mut messaging, &mut state, vec![]);
			assert!(!messaging.timeline.following);
			ctx.memory_mut(|memory| memory.request_focus(editor));
			let (commands, _) = frame(
				&mut messaging,
				&mut state,
				vec![egui::Event::Key {
					key: egui::Key::Enter,
					physical_key: None,
					pressed: true,
					repeat: false,
					modifiers: egui::Modifiers::NONE,
				}],
			);
			assert_eq!(
				commands
					.iter()
					.filter(|c| matches!(c, Command::Send { .. }))
					.count(),
				1
			);
			assert_eq!(
				commands
					.iter()
					.filter(|c| matches!(c, Command::History { .. }))
					.count(),
				usize::from(targeted)
			);
			assert!(!state.history_targeted);
			assert_eq!(state.pending.len(), 1);
			assert_eq!(state.pending[0].content, "Send from historical view");
			for _ in 0..6 {
				assert!(
					!frame(&mut messaging, &mut state, vec![])
						.0
						.iter()
						.any(|c| matches!(c, Command::Send { .. }))
				);
			}
			assert!(messaging.timeline.following);
		}
	}

	#[test]
	fn restore_returns_the_reply_and_the_cap_keeps_its_author() {
		let mut state = test_support::demo_state();
		let channel = state.selected.unwrap();
		let target = state.timeline.iter().next().unwrap();
		let (target, author) = (target.id, target.author.name.clone());
		let mut messaging = crate::MessagingUi::default();
		state.reply = Some(client_core::Reply::to(target));
		assert_eq!(messaging.reply_author(&state, target), author);
		let nonce = send(&mut state, "Caption to recover");
		assert!(state.reply.is_none());
		apply(
			&mut state,
			Event::SendResult {
				nonce: nonce.clone(),
				result: Err(Failure::ProtocolAt("Synthetic failure")),
			},
		);
		assert_eq!(state.pending[0].delivery, Delivery::Rejected);
		// The target leaves the loaded window, as after jumping to the latest page.
		state.timeline.clear();
		messaging.restore_pending(&mut state, channel, &nonce);
		assert_eq!(state.drafts[&channel], "Caption to recover");
		assert_eq!(state.reply_target(), Some(target));
		assert_eq!(messaging.reply_author(&state, target), author);
		// Another target without a loaded message falls back to the generic label.
		assert_eq!(
			messaging.reply_author(&state, Id(target.0 + 1)),
			"an earlier message"
		);
	}

	#[test]
	fn restore_never_swaps_or_resurrects_a_reply_target() {
		let mut state = test_support::demo_state();
		let channel = state.selected.unwrap();
		let ids: Vec<_> = state.timeline.iter().map(|message| message.id).collect();
		let (first, second) = (ids[0], ids[1]);
		let mut messaging = crate::MessagingUi::default();
		let fail = |state: &mut State, target| {
			state.reply = Some(client_core::Reply::to(target));
			let nonce = send(state, "Reply caption");
			apply(
				state,
				Event::SendResult {
					nonce: nonce.clone(),
					result: Err(Failure::ProtocolAt("Synthetic failure")),
				},
			);
			nonce
		};
		let nonce = fail(&mut state, first);
		// A newer reply with an empty draft keeps both its target and the failed row.
		state.reply = Some(client_core::Reply::to(second));
		messaging.restore_pending(&mut state, channel, &nonce);
		assert_eq!(state.reply_target(), Some(second));
		assert!(!state.drafts.contains_key(&channel));
		assert_eq!(state.pending.len(), 1);
		assert!(state.status.contains("Cancel the current reply"));
		state.reply = None;
		messaging.restore_pending(&mut state, channel, &nonce);
		assert_eq!(state.reply_target(), Some(first));
		assert_eq!(state.drafts[&channel], "Reply caption");
		// A target deleted while its window was not resident is not restored.
		state.drafts.remove(&channel);
		let nonce = fail(&mut state, second);
		state.timeline.clear();
		state.selected = Some(Id(21));
		apply(
			&mut state,
			Event::Delete {
				channel,
				id: second,
			},
		);
		state.selected = Some(channel);
		messaging.restore_pending(&mut state, channel, &nonce);
		assert_eq!(state.drafts[&channel], "Reply caption");
		assert_eq!(state.reply_target(), None);
	}
}
