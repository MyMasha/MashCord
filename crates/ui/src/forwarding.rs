use crate::{avatars::Avatars, design, dialog, switcher};
use client_core::{Command, State};
use model::{Delivery, Id};

/// Destinations listed at once, like the official client; searching finds the rest.
const DESTINATIONS: usize = 16;

/// The most recently active writable conversations matching `query`.
fn destinations(state: &State, query: &str) -> Vec<Id> {
	let query = switcher::bounded(query).to_lowercase();
	let words: Vec<_> = query.split_whitespace().collect();
	let mut label = String::new();
	let mut matched = vec![false; words.len()];
	let mut found: Vec<_> = state
		.channels
		.iter()
		.filter(|c| {
			state.can_compose(c.id)
				&& switcher::channel_matches(state, c, &words, &mut label, &mut matched)
		})
		.collect();
	switcher::recent_first(&mut found, DESTINATIONS, |c| switcher::activity(c));
	found.into_iter().map(|c| c.id).collect()
}

#[derive(Default)]
pub(super) struct ForwardDialog {
	source: Option<(u64, Id, Id)>,
	query: String,
	note: String,
	targets: Vec<Id>,
	/// Results for `searched`, rebuilt when the query changes and at most once a second otherwise.
	results: Vec<Id>,
	searched: Option<(String, f64)>,
	/// At most ten nonce strings: one forward and optional note per destination.
	sent: Vec<(Id, String)>,
	focus: bool,
	error: Option<&'static str>,
}
impl ForwardDialog {
	pub fn open(&mut self, state: &State, message: Id) {
		if state.can_forward(message)
			&& let Some(channel) = state.selected
		{
			*self = Self {
				source: Some((state.generation, channel, message)),
				focus: true,
				..Self::default()
			};
		}
	}
	pub fn show(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		avatars: &mut Avatars,
		commands: &mut Vec<Command>,
	) {
		let Some((generation, channel, message)) = self.source else {
			return;
		};
		if generation != state.generation
			|| state.selected != Some(channel)
			|| !state.can_read_history(channel)
		{
			*self = Self::default();
			return;
		}
		let mut submit = false;
		let mut close = false;
		let submitted = !self.sent.is_empty();
		if !submitted {
			self.targets
				.retain(|&id| state.channel(id).is_some() && state.can_compose(id));
		}
		let response = dialog::Dialog::new(
			"forward-message",
			crate::i18n::translate("forwarding-show-forward-to"),
		)
		.subtitle(crate::i18n::translate(
			"forwarding-show-select-where-you-want-to-share-this-message",
		))
		.width(480.0)
		.show(ctx, |d| {
			d.content(|ui| {
				let input = ui
					.add_enabled_ui(!submitted, |ui| {
						design::input(
							ui,
							egui::TextEdit::singleline(&mut self.query)
								.align(egui::Align2::LEFT_CENTER)
								.hint_text(crate::i18n::translate("forwarding-show-search"))
								.char_limit(256)
								.desired_width(f32::INFINITY),
						)
					})
					.inner;
				if std::mem::take(&mut self.focus) {
					input.request_focus();
				}
				design::hint(
					ui,
					&format!(
						"{} / 5 {}",
						self.targets.len(),
						crate::i18n::translate("forwarding-show-destinations-selected")
					),
				);
				ui.add_space(8.0);
			});
			d.content(|ui| {
				egui::ScrollArea::vertical()
					.max_height((ctx.content_rect().height() - 340.0).clamp(80.0, 280.0))
					.auto_shrink([false, true])
					.show(ui, |ui| {
						let colors = design::palette(ui);
						let now = ui.input(|input| input.time);
						if self.searched.as_ref().is_none_or(|(query, at)| {
							*query != self.query || !(0.0..1.0).contains(&(now - at))
						}) {
							self.results = destinations(state, &self.query);
							self.searched = Some((self.query.clone(), now));
						}
						// Chosen destinations stay listed so they can be removed after searching.
						let rows = self
							.targets
							.iter()
							.filter(|id| !self.results.contains(id))
							.chain(&self.results)
							.copied()
							.collect::<Vec<_>>();
						let mut found = false;
						for target in rows.into_iter().filter_map(|id| state.channel(id)) {
							let guild = target.guild.and_then(|id| state.guild(id));
							let context = guild.map_or_else(
								|| crate::i18n::translate("forwarding-show-direct-messages"),
								|g| g.name.clone(),
							);
							found = true;
							let selected = self.targets.contains(&target.id);
							let enabled = !submitted
								&& (selected || self.targets.len() < 5)
								&& state.can_compose(target.id);
							let response = ui
								.push_id(target.id.0, |ui| {
									ui.add_enabled_ui(enabled, |ui| {
										design::selection_row(
											ui,
											selected,
											&target.name,
											&context,
											|ui, rect| {
												if let Some(guild) = guild {
													avatars.paint_guild(
														ui, guild, rect, state.demo, 8,
													);
													let badge = egui::Rect::from_center_size(
														rect.right_bottom() - egui::vec2(2.0, 2.0),
														egui::Vec2::splat(16.0),
													);
													ui.painter().circle_filled(
														badge.center(),
														9.0,
														colors.raised,
													);
													crate::icons::paint(
														ui.painter(),
														crate::icons::Icon::Hash,
														badge.shrink(2.0),
														colors.muted,
													);
												} else if let Some(user) = target
													.recipients
													.first()
													.filter(|_| target.kind == 1)
												{
													avatars.paint_user(
														ui, user, 32.0, rect, state.demo,
													);
												} else {
													design::paint_avatar(
														ui,
														&target.name,
														32.0,
														rect,
													);
												}
											},
										)
									})
									.inner
								})
								.inner;
							if response.clicked() {
								if selected {
									self.targets.retain(|id| *id != target.id);
								} else {
									self.targets.push(target.id);
								}
								self.error = None;
							}
						}
						if !found {
							ui.label(crate::i18n::translate(
								"forwarding-show-no-matching-destinations",
							));
						}
					});
			});
			d.content(|ui| {
				crate::design::card_divider(ui);
				ui.add_space(2.0);
				if let Some(source) = state.timeline.get(message) {
					let preview: String = if source.content.contains("||") {
						"[Spoiler hidden]".into()
					} else {
						source
							.content
							.chars()
							.take(240)
							.map(|c| if c.is_whitespace() { ' ' } else { c })
							.collect()
					};
					if preview.is_empty() {
						ui.label(crate::i18n::translate(
							"forwarding-show-attachment-or-embedded-content",
						));
					} else {
						ui.label(&preview);
					}
				} else {
					ui.label(crate::i18n::translate(
						"forwarding-show-source-message-is-no-longer-available",
					));
				}
				ui.add_space(8.0);
				let note_response = ui
					.add_enabled_ui(!submitted, |ui| {
						design::input(
							ui,
							egui::TextEdit::singleline(&mut self.note)
								.align(egui::Align2::LEFT_CENTER)
								.hint_text(crate::i18n::translate(
									"forwarding-show-add-an-optional-message",
								))
								.char_limit(
									client_core::MAX_CONTENT
										+ model::message_options::PREFIX_ALLOWANCE,
								)
								.desired_width(f32::INFINITY),
						)
					})
					.inner;
				if note_response.changed() {
					self.error = None;
				}
				if !submitted
					&& !self.targets.is_empty()
					&& state.can_forward(message)
					&& note_response.lost_focus()
					&& ui.input(|i| i.key_pressed(egui::Key::Enter))
				{
					submit = true;
				}
				if let Some(error) = self.error {
					design::notice(ui, design::Level::Error, error);
				}
				if submitted {
					let colors = design::palette(ui);
					for target in &self.targets {
						let pending: Vec<_> = self
							.sent
							.iter()
							.filter(|(id, _)| id == target)
							.filter_map(|(_, nonce)| {
								state.pending.iter().find(|p| &p.nonce == nonce)
							})
							.collect();
						let (status_key, status_color, in_flight) =
							if pending.iter().any(|p| p.delivery == Delivery::Ambiguous) {
								(
									"forwarding-show-outcome-unknown-check-the-destination-before-resending",
									colors.warning,
									false,
								)
							} else if pending.iter().any(|p| p.delivery == Delivery::Rejected) {
								(
									"forwarding-show-a-message-failed-check-the-destination",
									colors.danger,
									false,
								)
							} else if pending.is_empty() {
								("forwarding-show-sent", colors.positive, false)
							} else {
								("forwarding-show-sending", colors.muted, true)
							};
						let status = crate::i18n::translate_if_key(status_key);
						let conversation = state.channel(*target).map_or_else(
							|| crate::i18n::translate("forwarding-show-conversation"),
							|c| c.name.clone(),
						);
						ui.horizontal_wrapped(|ui| {
							if in_flight {
								ui.add(egui::Spinner::new().size(12.0));
							}
							ui.label(
								egui::RichText::new(format!("{conversation}: {status}"))
									.color(status_color),
							);
						});
					}
				}
			});
			d.footer(|ui| {
				if !submitted {
					submit |= ui
						.add_enabled_ui(
							!self.targets.is_empty() && state.can_forward(message),
							|ui| {
								dialog::action(ui, "forwarding-show-send", dialog::Action::Primary)
							},
						)
						.inner
						.clicked();
				}
				close = dialog::action(
					ui,
					if submitted {
						"forwarding-show-done"
					} else {
						"forwarding-show-cancel"
					},
					dialog::Action::Neutral,
				)
				.clicked();
			});
		});
		if submit {
			let outgoing = state.prepare_forward(message, &self.targets, &self.note);
			self.error = outgoing.is_empty().then_some(state.status);
			for command in &outgoing {
				if let Command::Forward { channel, nonce, .. }
				| Command::Send { channel, nonce, .. } = command
				{
					self.sent.push((*channel, nonce.clone()));
				}
			}
			commands.extend(outgoing);
		}
		if close || response.close {
			*self = Self::default();
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn forward_dialog_prunes_unavailable_target_so_remaining_destinations_send() {
		fn find_text_center(
			shapes: &[egui::epaint::ClippedShape],
			needle: &str,
		) -> Option<egui::Pos2> {
			fn walk(shape: &egui::Shape, needle: &str) -> Option<egui::Pos2> {
				match shape {
					egui::Shape::Text(text) if text.galley.text() == needle => {
						Some(text.visual_bounding_rect().center())
					}
					egui::Shape::Vec(items) => items.iter().find_map(|item| walk(item, needle)),
					_ => None,
				}
			}
			shapes
				.iter()
				.find_map(|clipped| walk(&clipped.shape, needle))
		}

		let ctx = egui::Context::default();
		crate::design::apply(&ctx);
		let mut state = test_support::demo_state();
		state.gateway_connected = true;
		state.auth = client_core::auth::AuthState::Authenticated;
		let source_channel = state.selected.expect("demo selected channel");
		let message = state
			.timeline
			.iter()
			.find(|m| state.can_forward(m.id))
			.expect("demo forwardable message")
			.id;
		let writable: Vec<Id> = state
			.channels
			.iter()
			.map(|c| c.id)
			.filter(|&id| id != source_channel && state.can_compose(id))
			.collect();
		assert!(
			writable.len() >= 2,
			"demo state must have at least two writable non-source channels"
		);
		let (c1, c2) = (writable[0], writable[1]);

		let mut forward = ForwardDialog::default();
		forward.open(&state, message);
		assert!(forward.source.is_some());
		forward.targets = vec![c1, c2];

		state.apply(client_core::Envelope {
			generation: state.generation,
			event: client_core::Event::Unavailable(c1),
		});
		assert!(!state.can_compose(c1));
		assert!(state.can_compose(c2));

		let mut avatars = Avatars::default();
		let mut commands = Vec::new();
		let run = |forward: &mut ForwardDialog,
		           state: &mut State,
		           avatars: &mut Avatars,
		           commands: &mut Vec<Command>,
		           events: Vec<egui::Event>| {
			ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(900.0, 700.0),
					)),
					focused: true,
					events,
					..Default::default()
				},
				|ui| forward.show(ui.ctx(), state, avatars, commands),
			)
		};

		let mut send_pos = None;
		for _ in 0..2 {
			let output = run(
				&mut forward,
				&mut state,
				&mut avatars,
				&mut commands,
				vec![],
			);
			send_pos = find_text_center(&output.shapes, "Send");
			output.drop_without_applying_deltas();
		}
		let send_pos = send_pos.expect("Send button must render in ForwardDialog");

		for pressed in [true, false] {
			let output = run(
				&mut forward,
				&mut state,
				&mut avatars,
				&mut commands,
				vec![
					egui::Event::PointerMoved(send_pos),
					egui::Event::PointerButton {
						pos: send_pos,
						button: egui::PointerButton::Primary,
						pressed,
						modifiers: egui::Modifiers::NONE,
					},
				],
			);
			output.drop_without_applying_deltas();
		}

		assert_eq!(
			forward.targets,
			vec![c2],
			"unavailable destination C1 must be pruned from selected targets"
		);
		assert!(
			forward.error.is_none(),
			"forwarding to remaining valid destination C2 must not fail: {:?}",
			forward.error
		);
		assert!(
			commands
				.iter()
				.any(|cmd| matches!(cmd, Command::Forward { channel, .. } if *channel == c2)),
			"must emit Command::Forward for remaining destination C2"
		);
		assert!(
			!commands
				.iter()
				.any(|cmd| matches!(cmd, Command::Forward { channel, .. } if *channel == c1)),
			"must not emit Command::Forward for unavailable destination C1"
		);
	}
}
