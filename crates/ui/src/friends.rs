//! Friends overview using the retained relationship/presence state and existing user actions.
use crate::{
	MessagingUi, design,
	icons::{self, Icon},
	profiles, user_menu,
};
use client_core::{Command, State};
use egui::{Color32, RichText, vec2};

#[derive(Default)]
pub(super) struct Friends {
	pub(super) presence_warning_dismissed: Option<u64>,
	tab: Tab,
	query: String,
	username: String,
	outgoing: bool,
	list_key: Option<ListKey>,
	list_query: String,
	list: Box<[model::Id]>,
	#[cfg(feature = "demo")]
	focus_search: bool,
}
#[derive(PartialEq, Eq)]
struct ListKey {
	generation: u64,
	relationships: u64,
	online: Option<(bool, u64)>,
	tab: Tab,
}
#[derive(Default, PartialEq, Eq, Clone, Copy)]
enum Tab {
	#[default]
	Online,
	All,
	Pending,
	Restricted,
	Ignored,
	Add,
}
fn contains_ignore_case(haystack: &str, needle: &str) -> bool {
	if needle.is_empty() {
		return true;
	}
	if haystack.is_ascii() && needle.is_ascii() {
		haystack
			.as_bytes()
			.windows(needle.len())
			.any(|window| window.eq_ignore_ascii_case(needle.as_bytes()))
	} else {
		haystack.to_lowercase().contains(needle)
	}
}

impl Friends {
	fn matches(&self, state: &State, user: &model::User, query: &str) -> bool {
		if self.tab == Tab::Online {
			let (status, _, _, _) = profiles::presence(state, user.id, None);
			if !matches!(status, Some("online" | "idle" | "dnd")) {
				return false;
			}
		}
		if query.is_empty() {
			return true;
		}
		let username = if matches!(self.tab, Tab::Restricted | Tab::Ignored) {
			state
				.restricted_user(user.id)
				.map(|(_, name, _)| name.as_str())
		} else {
			state.friend_username(user.id)
		};
		contains_ignore_case(&user.name, query)
			|| contains_ignore_case(state.user_display_name(user), query)
			|| username.is_some_and(|name| contains_ignore_case(name, query))
	}
	fn sync_list(&mut self, state: &State) -> bool {
		let key = ListKey {
			generation: state.generation,
			relationships: state.relationship_view(),
			online: (self.tab == Tab::Online)
				.then(|| (state.gateway_connected, state.direct_presence_epoch())),
			tab: self.tab,
		};
		if self.list_key.as_ref() == Some(&key) && self.list_query == self.query {
			return false;
		}
		let query = self.query.trim().to_lowercase();
		// ponytail: cold Online builds scan bounded presences; index only if rebuilds warrant it.
		let mut friends: Vec<_> = match self.tab {
			Tab::Restricted => state
				.restricted_users()
				.filter(|(_, _, ignored)| !*ignored)
				.map(|(user, _, _)| user)
				.filter(|user| self.matches(state, user, &query))
				.collect(),
			Tab::Ignored => state
				.restricted_users()
				.filter(|(_, _, ignored)| *ignored)
				.map(|(user, _, _)| user)
				.filter(|user| self.matches(state, user, &query))
				.collect(),
			_ => state
				.friends()
				.filter(|user| self.matches(state, user, &query))
				.collect(),
		};
		friends.sort_unstable_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
		// At most MAX_RELATIONSHIPS fixed-size IDs (32,000 bytes); no profiles retained.
		self.list = friends.into_iter().map(|user| user.id).collect();
		self.list_query = self.query.clone();
		self.list_key = Some(key);
		true
	}
}
impl MessagingUi {
	#[cfg(feature = "demo")]
	pub fn prepare_friends_sample(&mut self) {
		self.friends.tab = Tab::Online;
		self.friends.query.clear();
		self.friends.focus_search = true;
	}
	#[cfg(feature = "demo")]
	pub fn preview_friends_tab(&mut self, tab: &str) {
		self.friends.tab = match tab {
			"all" => Tab::All,
			"pending" => Tab::Pending,
			"blocked" => Tab::Restricted,
			"add" => Tab::Add,
			_ => Tab::Online,
		};
	}
	#[cfg(feature = "demo")]
	pub fn friends_sample_focused(&self, ctx: &egui::Context) -> bool {
		ctx.memory(|memory| memory.has_focus(egui::Id::unique("friends-search")))
	}
	fn add_friend_page(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let colors = design::palette(ui);
		let language = self.language;
		egui::Frame::new().inner_margin(24).show(ui, |ui| {
			ui.label(
				design::semibold(ui, language.text("friends-add"), 20.0).color(colors.text_strong),
			);
			ui.add(
				egui::Label::new(
					RichText::new(language.text("friends-add-description"))
						.size(14.0)
						.color(colors.muted),
				)
				.wrap(),
			);
			ui.add_space(16.0);
			design::label(ui, &language.text("friends-username"));
			let busy = state.user_action_pending();
			let enabled = !busy
				&& !self.friends.username.trim().is_empty()
				&& (state.demo
					|| (state.gateway_connected
						&& state.auth == client_core::auth::AuthState::Authenticated));
			let label = if busy {
				language.text("friends-sending")
			} else {
				language.text("friends-send-request")
			};
			let mut send = false;
			let mut field = |ui: &mut egui::Ui, width: f32| {
				ui.allocate_ui(vec2(width, 40.0), |ui| {
					let input = design::input(
						ui,
						egui::TextEdit::singleline(&mut self.friends.username)
							.align(egui::Align2::LEFT_CENTER)
							.hint_text(language.text("friends-enter-username"))
							.char_limit(33),
					);
					enabled
						&& input.lost_focus()
						&& ui.input(|input| input.key_pressed(egui::Key::Enter))
				})
				.inner
			};
			let action = |ui: &mut egui::Ui| {
				ui.add_enabled_ui(enabled, |ui| {
					design::button(ui, &label, design::ButtonKind::Primary)
				})
				.inner
				.clicked()
			};
			// The button sits beside the field when it fits and drops below it otherwise.
			let button = 170.0;
			if ui.available_width() >= 360.0 {
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 8.0;
					send |= field(ui, ui.available_width() - button - 8.0);
					send |= action(ui);
				});
			} else {
				send |= field(ui, ui.available_width());
				ui.add_space(8.0);
				send |= action(ui);
			}
			if send && let Some(command) = state.add_friend(&self.friends.username) {
				commands.push(command);
			}
			if state.demo {
				design::hint(
					ui,
					&crate::i18n::translate(
						"friends-add-friend-page-offline-demo-actions-are-simulated",
					),
				);
			} else if !state.gateway_connected {
				design::hint(ui, &language.text("friends-reconnect"));
			}
			design::hint(ui, &language.text("friends-notes-unsupported"));
			design::divider(ui);
			ui.label(
				design::semibold(ui, language.text("friends-other-places"), 16.0)
					.color(colors.text_strong),
			);
			ui.add(
				egui::Label::new(
					RichText::new(language.text("friends-discover-description"))
						.size(14.0)
						.color(colors.muted),
				)
				.wrap(),
			);
			ui.add_space(8.0);
			ui.hyperlink_to(
				language.text("friends-explore-servers"),
				"https://discord.com/servers",
			);
		});
	}
	fn friend_requests_page(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let colors = design::palette(ui);
		let language = self.language;
		let mut resolve = None;
		egui::Frame::new()
			.inner_margin(egui::Margin::symmetric(24, 16))
			.show(ui, |ui| {
				let [incoming, outgoing] = [false, true].map(|outgoing| {
					state
						.pending_friends()
						.filter(|(_, _, incoming)| *incoming != outgoing)
						.count()
				});
				let labels = [
					format!("{} — {incoming}", language.text("friends-incoming")),
					format!("{} — {outgoing}", language.text("friends-outgoing")),
				];
				if let Some(index) = design::segmented(
					ui,
					&[&labels[0], &labels[1]],
					usize::from(self.friends.outgoing),
				) {
					self.friends.outgoing = index == 1;
				}
				ui.add_space(12.0);
				search(
					ui,
					&mut self.friends.query,
					egui::Id::unique("friend-requests-search"),
					&language.text("friends-search-requests"),
				);
				ui.add_space(16.0);
				let query = self.friends.query.trim().to_lowercase();
				let mut rows: Vec<_> = state
					.pending_friends()
					.filter(|(user, name, incoming)| {
						*incoming != self.friends.outgoing
							&& (contains_ignore_case(&user.name, &query)
								|| contains_ignore_case(name, &query))
					})
					.collect();
				rows.sort_unstable_by(|a, b| a.0.name.cmp(&b.0.name).then(a.0.id.cmp(&b.0.id)));
				if rows.is_empty() {
					let title = if !state.friend_requests_known() {
						language.text("friends-requests-unavailable")
					} else if !query.is_empty() {
						language.text("friends-no-request-search")
					} else if self.friends.outgoing {
						language.text("friends-no-outgoing")
					} else {
						language.text("friends-no-incoming")
					};
					let detail = if query.is_empty() {
						language.text("friends-new-requests")
					} else {
						language.text("friends-try-different")
					};
					design::empty_state(ui, Icon::People, &title, &detail);
					return;
				}
				section_label(
					ui,
					design::eyebrow(
						ui,
						format!(
							"{} — {}",
							if self.friends.outgoing {
								language.text("friends-outgoing")
							} else {
								language.text("friends-incoming")
							},
							rows.len()
						),
						colors.muted,
					),
				);
				ui.add_space(8.0);
				ui.spacing_mut().item_spacing.y = 0.0;
				let enabled =
					!state.user_action_pending() && (state.demo || state.gateway_connected);
				let mut after_hot = false;
				self.scroll
					.attach(
						ui,
						"friend-requests",
						egui::ScrollArea::vertical().auto_shrink([false, false]),
					)
					.show_rows(ui, ROW, rows.len(), |ui, range| {
						for (user, name, incoming) in &rows[range] {
							ui.push_id(user.id.0, |ui| {
								// Requests have no conversation to open, so the row opens the
								// profile like member lists; the round buttons stay on top.
								let (rect, response, hot) =
									person_row(ui, after_hot, egui::Sense::click());
								after_hot = hot;
								let response =
									response.on_hover_cursor(egui::CursorIcon::PointingHand);
								response.widget_info(|| {
									egui::WidgetInfo::labeled(egui::Role::Button, true, &user.name)
								});
								self.profile.person_click(ui, &response, None, user);
								user_menu::show(
									&response,
									state,
									user,
									user_menu::Place::Nowhere,
									&mut self.profile,
									&mut self.user_action,
								);
								let actions = if *incoming { 2 } else { 1 };
								let layout = RowLayout::new(rect, actions);
								self.avatars.show_plain(
									&mut ui
										.new_child(egui::UiBuilder::new().max_rect(layout.avatar)),
									user,
									40.0,
									state.demo,
								);
								let mut text =
									ui.new_child(egui::UiBuilder::new().max_rect(layout.text));
								text.spacing_mut().item_spacing.y = 1.0;
								text.add(
									egui::Label::new(
										design::semibold(ui, state.user_display_name(user), 15.0)
											.color(colors.text_strong),
									)
									.truncate(),
								);
								text.add(
									egui::Label::new(
										RichText::new(if *incoming {
											format!(
												"{name} · {}",
												language.text("friends-incoming-request")
											)
										} else {
											format!(
												"{name} · {}",
												language.text("friends-outgoing-request")
											)
										})
										.size(13.0)
										.color(colors.muted),
									)
									.truncate(),
								);
								let mut row = ui.new_child(
									egui::UiBuilder::new()
										.max_rect(layout.actions)
										.layout(egui::Layout::left_to_right(egui::Align::Center)),
								);
								row.spacing_mut().item_spacing.x = ACTION_GAP;
								row.add_enabled_ui(enabled, |ui| {
									ui.spacing_mut().item_spacing.x = ACTION_GAP;
									let reject_label = language.text(if *incoming {
										"friends-decline-request"
									} else {
										"friends-cancel-request"
									});
									if *incoming
										&& round_action(
											ui,
											Icon::Check,
											&language.text("friends-accept-request"),
											colors.positive,
										)
										.clicked()
									{
										resolve = Some((user.id, true));
									}
									if round_action(ui, Icon::Close, &reject_label, colors.danger)
										.clicked()
									{
										resolve = Some((user.id, false));
									}
								});
							});
						}
					});
			});
		if let Some((user, accept)) = resolve
			&& let Some(command) = state.resolve_friend_request(user, accept)
		{
			commands.push(command);
		}
	}
	/// Draws the Friends page: its tabs with the incoming request count on Pending, the selected
	/// list and its actions.
	pub(super) fn friends_page(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let colors = design::palette(ui);
		let language = self.language;
		egui::Frame::new()
			.inner_margin(egui::Margin::symmetric(16, 8))
			.show(ui, |ui| {
				ui.horizontal_wrapped(|ui| {
					ui.set_min_height(32.0);
					ui.spacing_mut().item_spacing.x = 8.0;
					icons::inline(ui, Icon::People, 20.0, colors.muted);
					ui.label(
						design::semibold(ui, language.text("friends"), 16.0)
							.color(colors.text_strong),
					);
					let (rule, _) = ui.allocate_exact_size(vec2(17.0, 24.0), egui::Sense::hover());
					ui.painter().vline(
						rule.center().x,
						rule.y_range(),
						egui::Stroke::new(1.0, colors.border),
					);
					for (tab, title) in [
						(Tab::Online, language.text("friends-online")),
						(Tab::All, language.text("friends-all")),
						(Tab::Pending, language.text("friends-pending")),
						(Tab::Restricted, language.text("friends-blocked-ignored")),
						(Tab::Ignored, language.text("friends-ignored-tab")),
						(Tab::Add, language.text("friends-add")),
					] {
						let count = (tab == Tab::Pending)
							.then(|| {
								state
									.pending_friends()
									.filter(|(_, _, incoming)| *incoming)
									.count()
							})
							.filter(|count| {
								*count > 0
									&& !crate::power_modules::tweak_on(
										ui.ctx(),
										extensions::InterfaceTweak::HiddenRequestCounts,
									)
							});
						if header_tab(ui, &title, count, self.friends.tab == tab, tab == Tab::Add)
							.clicked() && self.friends.tab != tab
						{
							self.friends.tab = tab;
							self.friends.query.clear();
						}
					}
				});
			});
		ui.separator();
		let show_active_now = ui.ctx().viewport_rect().width() >= ACTIVE_NOW_MIN_VIEWPORT
			&& ui.available_width() >= 580.0;
		let mut selected = None;
		let mut join_voice = None;
		if show_active_now {
			let (default_w, range) = crate::split_view::clamped_pane_bounds(
				ui.available_width(),
				ACTIVE_NOW_MIN_WIDTH,
				ACTIVE_NOW_MAX_WIDTH,
				ACTIVE_NOW_DEFAULT_WIDTH,
				320.0,
			);
			egui::Panel::right("friends-active-now")
				.resizable(true)
				.show_separator_line(!design::has_window_background(ui))
				.default_size(default_w)
				.size_range(range)
				.frame(
					egui::Frame::new()
						.fill(colors.sidebar)
						.inner_margin(egui::Margin::symmetric(16, 16)),
				)
				.show(ui, |ui| {
					self.active_now_panel(ui, state, &mut selected, &mut join_voice);
				});
			egui::CentralPanel::default()
				.frame(egui::Frame::NONE)
				.show(ui, |ui| {
					self.friends_body(ui, state, commands, &mut selected, &mut join_voice);
				});
		} else {
			self.friends_body(ui, state, commands, &mut selected, &mut join_voice);
		}
		if let Some((guild_id, channel_id)) = join_voice
			&& let Err(reason) = self.join_from_profile(state, guild_id, channel_id, commands)
		{
			self.toasts.push(design::Level::Error, reason);
		}
		if let Some(user) = selected
			&& let Some(command) = state.open_friend_dm(user)
		{
			commands.push(command);
		}
	}

	fn friends_body(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
		selected: &mut Option<model::Id>,
		join_voice: &mut Option<(model::Id, model::Id)>,
	) {
		let colors = design::palette(ui);
		let language = self.language;
		if matches!(self.friends.tab, Tab::Online | Tab::All)
			&& state.gateway_connected
			&& state.startup_warnings.presence
			&& self.friends.presence_warning_dismissed != Some(state.generation)
		{
			egui::Frame::new()
				.inner_margin(egui::Margin::symmetric(24, 8))
				.show(ui, |ui| {
					ui.horizontal_top(|ui| {
						icons::inline(ui, Icon::ShieldWarning, 18.0, colors.warning);
						ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
							if icons::button(
								ui,
								Icon::Close,
								24.0,
								&language.text("friends-dismiss-warning"),
							)
							.clicked()
							{
								self.friends.presence_warning_dismissed = Some(state.generation);
							}
							ui.with_layout(egui::Layout::left_to_right(egui::Align::TOP), |ui| {
								ui.add(
									egui::Label::new(language.text("friends-status-warning"))
										.wrap(),
								);
							});
						});
					});
				});
		}
		if self.friends.tab == Tab::Add {
			self.add_friend_page(ui, state, commands);
			return;
		}
		if self.friends.tab == Tab::Pending {
			self.friend_requests_page(ui, state, commands);
			return;
		}
		let voice_users = profiles::voice_users(state);
		let calls_blocked = self.calls_unavailable(state);
		egui::Frame::new()
			.inner_margin(egui::Margin::symmetric(24, 16))
			.show(ui, |ui| {
				let search = search(
					ui,
					&mut self.friends.query,
					egui::Id::unique("friends-search"),
					&language.text("friends-search"),
				);
				#[cfg(feature = "demo")]
				if std::mem::take(&mut self.friends.focus_search) {
					search.request_focus();
				}
				#[cfg(not(feature = "demo"))]
				let _ = search;
				ui.add_space(20.0);
				self.friends.sync_list(state);
				section_label(
					ui,
					design::eyebrow(
						ui,
						format!(
							"{} \u{2014} {}",
							match self.friends.tab {
								Tab::All => language.text("friends-all-heading"),
								Tab::Restricted => language.text("friends-blocked-heading"),
								Tab::Ignored => language.text("friends-ignored-heading"),
								_ => language.text("friends-online"),
							},
							self.friends.list.len()
						),
						colors.muted,
					),
				);
				ui.add_space(8.0);
				ui.spacing_mut().item_spacing.y = 0.0;
				if self.friends.list.is_empty() {
					let searching = !self.friends.query.trim().is_empty();
					let is_restricted = matches!(self.friends.tab, Tab::Restricted | Tab::Ignored);
					let title = if is_restricted && !state.restricted_users_known() {
						language.text("friends-blocked-unavailable")
					} else if !is_restricted && !state.friends_known() {
						language.text("friends-unavailable")
					} else if searching {
						language.text(match self.friends.tab {
							Tab::Restricted => "friends-no-blocked-search",
							Tab::Ignored => "friends-no-ignored-search",
							_ => "friends-no-search",
						})
					} else if self.friends.tab == Tab::Restricted {
						language.text("friends-no-blocked")
					} else if self.friends.tab == Tab::Ignored {
						language.text("friends-no-ignored")
					} else if self.friends.tab == Tab::All {
						language.text("friends-none-yet")
					} else {
						language.text("friends-none-online")
					};
					let detail = if searching {
						language.text("friends-try-different")
					} else if self.friends.tab == Tab::Restricted {
						language.text("friends-blocked-help")
					} else if self.friends.tab == Tab::Ignored {
						language.text("friends-ignored-help")
					} else {
						language.text("friends-add-help")
					};
					design::empty_state(
						ui,
						if is_restricted {
							Icon::ShieldWarning
						} else {
							Icon::People
						},
						&title,
						&detail,
					);
					return;
				}
				let mut after_hot = false;
				let is_restricted = matches!(self.friends.tab, Tab::Restricted | Tab::Ignored);
				self.scroll
					.attach(
						ui,
						if self.friends.tab == Tab::Ignored {
							"ignored-users"
						} else if self.friends.tab == Tab::Restricted {
							"restricted-users"
						} else {
							"friends-list"
						},
						egui::ScrollArea::vertical().auto_shrink([false, false]),
					)
					.show_rows(ui, ROW, self.friends.list.len(), |ui, range| {
						for index in range {
							let restricted = is_restricted
								.then(|| state.restricted_user(self.friends.list[index]))
								.flatten();
							let user = restricted
								.map(|(user, _, _)| user)
								.or_else(|| state.friend(self.friends.list[index]));
							let Some(user) = user else {
								continue;
							};
							ui.push_id(user.id.0, |ui| {
								let (status, custom, activities, clients) = if restricted.is_some()
								{
									(None, None, &[][..], model::ClientPlatforms::default())
								} else {
									let (status, custom, activities, clients) =
										profiles::presence(state, user.id, None);
									(
										profiles::shown_status(state, user.id, status),
										custom,
										activities,
										clients,
									)
								};
								let voice_spot = restricted
									.is_none()
									.then(|| profiles::voice_spot(state, user.id, calls_blocked))
									.flatten();
								let voice_target = voice_spot.as_ref().map(|spot| {
									(spot.guild.id, spot.channel.id, spot.blocked.clone())
								});
								let dm = restricted
									.is_none()
									.then(|| {
										state.channels.iter().find(|c| {
											c.guild.is_none()
												&& c.kind == 1 && c
												.recipients
												.iter()
												.any(|u| u.id == user.id)
										})
									})
									.flatten();
								let can_message = restricted.is_none()
									&& (dm.is_some()
										|| (!state.user_action_pending()
											&& (state.demo
												|| (state.gateway_connected
													&& state.auth == client_core::auth::AuthState::Authenticated))));
								let (rect, response, hot) =
									person_row(ui, after_hot, egui::Sense::click());
								after_hot = hot;
								let response = if can_message {
									response.on_hover_cursor(egui::CursorIcon::PointingHand)
								} else {
									response
								};
								response.widget_info(|| {
									egui::WidgetInfo::labeled(
										egui::Role::Button,
										can_message,
										&user.name,
									)
								});
								if can_message && response.clicked() {
									*selected = Some(user.id);
								}
								user_menu::show(
									&response,
									state,
									user,
									user_menu::Place::Nowhere,
									&mut self.profile,
									&mut self.user_action,
								);
								let extra_action_width = if voice_target.is_some() {
									JOIN_VOICE_ROW_WIDTH + ACTION_GAP
								} else {
									0.0
								};
								let layout = RowLayout::with_extra(
									rect,
									if restricted.is_none() { 2 } else { 1 },
									extra_action_width,
								);
								let avatar = self.avatars.show_plain(
									&mut ui
										.new_child(egui::UiBuilder::new().max_rect(layout.avatar)),
									user,
									40.0,
									state.demo,
								);
								if let Some(status) = status {
									profiles::presence_badge(
										ui,
										avatar.rect,
										status,
										clients,
										if hot { colors.hover } else { colors.chat },
									);
								}
								let mut text = ui.new_child(
									egui::UiBuilder::new()
										.max_rect(layout.text)
										.layout(egui::Layout::top_down(egui::Align::Min)),
								);
								text.spacing_mut().item_spacing.y = 1.0;
								text.spacing_mut().interact_size.y = 0.0;
								text.horizontal(|ui| {
									ui.spacing_mut().item_spacing.x = 6.0;
									ui.add(
										egui::Label::new(
											design::semibold(
												ui,
												state.user_display_name(user),
												15.0,
											)
											.color(colors.text_strong),
										)
										.truncate()
										.selectable(false),
									);
									let username = restricted
										.map(|(_, name, _)| name.as_str())
										.or_else(|| state.friend_username(user.id));
									if hot && let Some(username) = username {
										ui.add(
											egui::Label::new(
												RichText::new(username)
													.size(13.0)
													.color(colors.muted),
											)
											.truncate()
											.selectable(false),
										);
									}
								});
								let subtitle = restricted
									.map(|(_, _, ignored)| {
										language.text(if *ignored {
											"friends-ignored"
										} else {
											"friends-blocked"
										})
									})
									.or_else(|| profiles::subtitle(custom, activities))
									.unwrap_or_else(|| {
										status.map_or_else(
											|| language.text("friends-presence-unavailable"),
											|status| profiles::presence_label(status).to_owned(),
										)
									});
								text.horizontal(|ui| {
									ui.spacing_mut().item_spacing.x = 4.0;
									profiles::voice_badge(
										ui,
										restricted.is_none() && voice_users.contains(&user.id),
										true,
									);
									if let Some(activity) = activities.first() {
										icons::inline(
											ui,
											if activity.kind == 2 {
												Icon::Spotify
											} else {
												Icon::GameController
											},
											14.0,
											colors.positive,
										);
									}
									ui.add(
										egui::Label::new(
											RichText::new(&subtitle).size(13.0).color(colors.muted),
										)
										.truncate()
										.selectable(false),
									)
									.on_hover_text(&subtitle);
								});
								let mut actions = ui.new_child(
									egui::UiBuilder::new()
										.max_rect(layout.actions)
										.layout(egui::Layout::left_to_right(egui::Align::Center)),
								);
								actions.spacing_mut().item_spacing.x = ACTION_GAP;
								if let Some((guild_id, channel_id, blocked)) = voice_target {
									let join_btn = compact_join_voice_button(
										&mut actions,
										blocked.as_deref(),
										JOIN_VOICE_ROW_WIDTH,
									);
									if join_btn.clicked() {
										*join_voice = Some((guild_id, channel_id));
									}
								}
								if restricted.is_none() {
									let message = actions
										.add_enabled_ui(can_message, |ui| {
											round_action(
												ui,
												Icon::Threads,
												&language.text("friends-message"),
												colors.text_strong,
											)
										})
										.inner;
									if message.clicked() {
										*selected = Some(user.id);
									}
								}
								let more = round_action(
									&mut actions,
									Icon::More,
									&language.text("friends-more"),
									colors.text_strong,
								);
								egui::Popup::menu(&more).show(|ui| {
									user_menu::contents(
										ui,
										state,
										user,
										user_menu::Place::Nowhere,
										&mut self.profile,
										&mut self.user_action,
										None,
									)
								});
							});
						}
					});
			});
	}

	fn active_now_panel(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		selected: &mut Option<model::Id>,
		join_voice: &mut Option<(model::Id, model::Id)>,
	) {
		let colors = design::palette(ui);
		let calls_blocked = self.calls_unavailable(state);
		let entries = active_now_entries(state, calls_blocked);
		ui.label(design::semibold(ui, "Active Now", 18.0).color(colors.text_strong));
		ui.add_space(12.0);
		if entries.is_empty() {
			egui::Frame::new()
				.fill(colors.raised)
				.stroke(egui::Stroke::new(1.0, colors.border))
				.corner_radius(8)
				.inner_margin(16)
				.show(ui, |ui| {
					ui.set_width(ui.available_width());
					ui.vertical_centered(|ui| {
						ui.label(
							design::semibold(ui, "It's quiet for now…", 15.0)
								.color(colors.text_strong),
						);
						ui.add_space(6.0);
						ui.add(
							egui::Label::new(
								RichText::new(
									"When a friend starts an activity—like playing a game, listening to Spotify, or hanging out in voice—we'll show it here!",
								)
								.size(13.0)
								.color(colors.muted),
							)
							.wrap(),
						);
					});
				});
			return;
		}
		egui::ScrollArea::vertical()
			.id_salt("friends-active-now-scroll")
			.auto_shrink([false, false])
			.show(ui, |ui| {
				ui.spacing_mut().item_spacing.y = 10.0;
				for entry in &entries {
					let Some(user) = state.friend(entry.user_id) else {
						continue;
					};
					let dm = state.channels.iter().find(|c| {
						c.guild.is_none()
							&& c.kind == 1 && c.recipients.iter().any(|u| u.id == user.id)
					});
					let can_message = dm.is_some()
						|| (!state.user_action_pending()
							&& (state.demo
								|| (state.gateway_connected
									&& state.auth == client_core::auth::AuthState::Authenticated)));
					ui.push_id(("active-now", user.id.0), |ui| {
						egui::Frame::new()
							.fill(colors.raised)
							.stroke(egui::Stroke::new(1.0, colors.border))
							.corner_radius(8)
							.inner_margin(12)
							.show(ui, |ui| {
								ui.set_width(ui.available_width());
								ui.spacing_mut().item_spacing.y = 8.0;
								ui.horizontal(|ui| {
									ui.spacing_mut().item_spacing.x = 10.0;
									let avatar =
										self.avatars.show_plain(ui, user, 32.0, state.demo);
									if let Some(status) = entry.status.as_deref() {
										profiles::presence_badge(
											ui,
											avatar.rect,
											status,
											entry.clients,
											colors.raised,
										);
									}
									ui.vertical(|ui| {
										ui.spacing_mut().item_spacing.y = 1.0;
										ui.add(
											egui::Label::new(
												design::semibold(
													ui,
													state.user_display_name(user),
													14.5,
												)
												.color(colors.text_strong),
											)
											.truncate(),
										);
										let summary = if let Some(voice) = &entry.voice {
											format!("In voice · {}", voice.guild_name)
										} else if let Some(act) = &entry.activity {
											if act.kind == 2 {
												format!("Listening to {}", act.name)
											} else {
												format!("Playing {}", act.name)
											}
										} else {
											String::new()
										};
										if !summary.is_empty() {
											ui.add(
												egui::Label::new(
													RichText::new(summary)
														.size(12.5)
														.color(colors.muted),
												)
												.truncate(),
											);
										}
									});
								});
								if let Some(voice) = &entry.voice {
									egui::Frame::new()
										.fill(colors.base)
										.corner_radius(6)
										.inner_margin(egui::Margin::symmetric(10, 8))
										.show(ui, |ui| {
											ui.set_width(ui.available_width());
											ui.horizontal(|ui| {
												ui.spacing_mut().item_spacing.x = 6.0;
												icons::inline(
													ui,
													Icon::Speaker,
													15.0,
													colors.positive,
												);
												ui.add(
													egui::Label::new(
														design::medium(
															ui,
															&voice.channel_name,
															13.5,
														)
														.color(colors.text_strong),
													)
													.truncate(),
												);
												ui.with_layout(
													egui::Layout::right_to_left(
														egui::Align::Center,
													),
													|ui| {
														ui.label(
															RichText::new(format!(
																"{} in voice",
																voice.participant_count
															))
															.size(11.5)
															.color(colors.muted),
														);
													},
												);
											});
										});
								}
								if let Some(act) = &entry.activity {
									egui::Frame::new()
										.fill(colors.base)
										.corner_radius(6)
										.inner_margin(egui::Margin::symmetric(10, 8))
										.show(ui, |ui| {
											ui.set_width(ui.available_width());
											ui.horizontal(|ui| {
												ui.spacing_mut().item_spacing.x = 6.0;
												icons::inline(
													ui,
													if act.kind == 2 {
														Icon::Spotify
													} else {
														Icon::GameController
													},
													15.0,
													colors.positive,
												);
												ui.vertical(|ui| {
													ui.spacing_mut().item_spacing.y = 1.0;
													ui.add(
														egui::Label::new(
															design::medium(ui, &act.name, 13.5)
																.color(colors.text_strong),
														)
														.truncate(),
													);
													let detail = act
														.details
														.as_deref()
														.filter(|s| !s.is_empty())
														.or_else(|| {
															act.state
																.as_deref()
																.filter(|s| !s.is_empty())
														});
													if let Some(detail) = detail {
														ui.add(
															egui::Label::new(
																RichText::new(detail)
																	.size(12.0)
																	.color(colors.muted),
															)
															.truncate(),
														);
													}
												});
											});
										});
								}
								ui.horizontal(|ui| {
									ui.spacing_mut().item_spacing.x = 8.0;
									if let Some(voice) = &entry.voice {
										let btn = compact_join_voice_button(
											ui,
											voice.blocked.as_deref(),
											JOIN_VOICE_ROW_WIDTH,
										);
										if btn.clicked() {
											*join_voice = Some((voice.guild_id, voice.channel_id));
										}
									}
									let msg_btn = ui
										.add_enabled_ui(can_message, |ui| {
											active_now_action_button(
												ui,
												Icon::Threads,
												"Message",
												colors.base,
												colors.text_strong,
											)
										})
										.inner;
									if msg_btn.clicked() {
										*selected = Some(user.id);
									}
								});
							});
					});
				}
			});
	}
}

/// Hard cap on Active Now cards built from loaded friend presence and voice state.
const MAX_ACTIVE_NOW: usize = 64;
const ACTIVE_NOW_MIN_VIEWPORT: f32 = 960.0;
const ACTIVE_NOW_MIN_WIDTH: f32 = 260.0;
const ACTIVE_NOW_MAX_WIDTH: f32 = 380.0;
const ACTIVE_NOW_DEFAULT_WIDTH: f32 = 310.0;
const JOIN_VOICE_ROW_WIDTH: f32 = 98.0;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActiveVoiceInfo {
	pub guild_id: model::Id,
	pub channel_id: model::Id,
	pub guild_name: String,
	pub channel_name: String,
	pub participant_count: usize,
	pub blocked: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ActiveNowEntry {
	pub user_id: model::Id,
	pub voice: Option<ActiveVoiceInfo>,
	pub activity: Option<model::RichActivity>,
	pub status: Option<String>,
	pub clients: model::ClientPlatforms,
}

/// Collects friends currently playing a game, listening to Spotify, or active in a viewable
/// guild voice channel from already-loaded presence and voice state, bounded to [`MAX_ACTIVE_NOW`].
pub(crate) fn active_now_entries(
	state: &State,
	calls_blocked: Option<&'static str>,
) -> Vec<ActiveNowEntry> {
	let mut entries: Vec<(String, ActiveNowEntry)> = state
		.friends()
		.filter_map(|user| {
			let voice =
				profiles::voice_spot(state, user.id, calls_blocked).map(|spot| ActiveVoiceInfo {
					guild_id: spot.guild.id,
					channel_id: spot.channel.id,
					guild_name: spot.guild.name.clone(),
					channel_name: spot.channel.name.clone(),
					participant_count: spot.count,
					blocked: spot.blocked,
				});
			let (status, _, activities, clients) = profiles::presence(state, user.id, None);
			let shown_status = profiles::shown_status(state, user.id, status).map(str::to_owned);
			let activity = activities.first().cloned();
			if voice.is_none() && activity.is_none() {
				return None;
			}
			Some((
				state.user_display_name(user).to_owned(),
				ActiveNowEntry {
					user_id: user.id,
					voice,
					activity,
					status: shown_status,
					clients,
				},
			))
		})
		.collect();
	entries.sort_unstable_by(|(name_a, a), (name_b, b)| {
		b.voice
			.is_some()
			.cmp(&a.voice.is_some())
			.then_with(|| name_a.cmp(name_b))
			.then_with(|| a.user_id.cmp(&b.user_id))
	});
	entries.truncate(MAX_ACTIVE_NOW);
	entries.into_iter().map(|(_, entry)| entry).collect()
}

/// Compact `>= 24px` "Join Voice" action button used in Active Now cards and friend rows.
fn compact_join_voice_button(
	ui: &mut egui::Ui,
	blocked: Option<&str>,
	width: f32,
) -> egui::Response {
	let colors = design::palette(ui);
	let enabled = blocked.is_none();
	let response = ui
		.add_enabled_ui(enabled, |ui| {
			let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), egui::Sense::click());
			let hot = enabled && (response.hovered() || response.has_focus());
			let fill = if !enabled {
				colors.base
			} else if hot {
				colors.positive.linear_multiply(1.08)
			} else {
				colors.positive
			};
			let fg = if enabled {
				colors.accent_text
			} else {
				colors.muted
			};
			let painter = ui.painter();
			painter.rect_filled(rect, 6, fill);
			if response.has_focus() {
				painter.rect_stroke(
					rect.expand(1.0),
					7,
					egui::Stroke::new(2.0, colors.accent),
					egui::StrokeKind::Outside,
				);
			}
			let galley = painter.layout_no_wrap(
				"Join Voice".to_owned(),
				egui::FontId::new(12.5, design::semibold_family(ui.ctx())),
				fg,
			);
			let content_w = 14.0 + 5.0 + galley.size().x;
			let start_x = rect.center().x - content_w * 0.5;
			icons::paint(
				painter,
				Icon::Speaker,
				egui::Rect::from_center_size(
					egui::pos2(start_x + 7.0, rect.center().y),
					egui::Vec2::splat(14.0),
				),
				fg,
			);
			painter.galley_with_override_text_color(
				egui::pos2(start_x + 19.0, rect.center().y - galley.size().y * 0.5),
				galley,
				fg,
			);
			response.widget_info(|| {
				egui::WidgetInfo::labeled(egui::Role::Button, enabled, "Join Voice")
			});
			response
		})
		.inner;
	if let Some(reason) = blocked {
		response.on_disabled_hover_text(reason)
	} else {
		response.on_hover_text("Join Voice")
	}
}

/// Secondary `28px` pill button used beside Join Voice inside Active Now cards.
fn active_now_action_button(
	ui: &mut egui::Ui,
	icon: Icon,
	label: &str,
	base_fill: Color32,
	fg: Color32,
) -> egui::Response {
	let colors = design::palette(ui);
	let enabled = ui.is_enabled();
	let font = egui::FontId::new(12.5, design::medium_family(ui.ctx()));
	let galley = ui.painter().layout_no_wrap(label.to_owned(), font, fg);
	let width = (14.0 + 6.0 + galley.size().x + 20.0).max(80.0);
	let (rect, response) = ui.allocate_exact_size(vec2(width, 28.0), egui::Sense::click());
	let hot = enabled && (response.hovered() || response.has_focus());
	let fill = if hot {
		design::mix(base_fill, colors.text, 0.08)
	} else {
		base_fill
	};
	let painter = ui.painter();
	painter.rect_filled(rect, 6, fill);
	painter.rect_stroke(
		rect,
		6,
		egui::Stroke::new(1.0, colors.border),
		egui::StrokeKind::Inside,
	);
	let ink = if enabled {
		fg
	} else {
		colors.muted.gamma_multiply(0.5)
	};
	let content_w = 14.0 + 6.0 + galley.size().x;
	let start_x = rect.center().x - content_w * 0.5;
	icons::paint(
		painter,
		icon,
		egui::Rect::from_center_size(
			egui::pos2(start_x + 7.0, rect.center().y),
			egui::Vec2::splat(14.0),
		),
		ink,
	);
	painter.galley_with_override_text_color(
		egui::pos2(start_x + 20.0, rect.center().y - galley.size().y * 0.5),
		galley,
		ink,
	);
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
	response
}

/// List heading aligned with the row content inset.
fn section_label(ui: &mut egui::Ui, text: RichText) {
	ui.horizontal(|ui| {
		ui.spacing_mut().interact_size.y = 0.0;
		ui.add_space(10.0);
		ui.label(text);
	});
}

/// Row height shared by the friend, request and restricted lists.
const ROW: f32 = 62.0;
const ACTION: f32 = 36.0;
const ACTION_GAP: f32 = 10.0;

/// Avatar, text and right-aligned action slots inside one person row.
struct RowLayout {
	avatar: egui::Rect,
	text: egui::Rect,
	actions: egui::Rect,
}
impl RowLayout {
	fn new(rect: egui::Rect, actions: usize) -> Self {
		Self::with_extra(rect, actions, 0.0)
	}
	fn with_extra(rect: egui::Rect, actions: usize, extra_width: f32) -> Self {
		let inner = rect.shrink2(vec2(10.0, 0.0));
		let width =
			actions as f32 * ACTION + actions.saturating_sub(1) as f32 * ACTION_GAP + extra_width;
		let actions = egui::Rect::from_min_max(
			egui::pos2(inner.right() - width, rect.center().y - ACTION / 2.0),
			egui::pos2(inner.right(), rect.center().y + ACTION / 2.0),
		);
		Self {
			avatar: egui::Rect::from_min_size(
				egui::pos2(inner.left(), rect.center().y - 20.0),
				vec2(40.0, 40.0),
			),
			text: egui::Rect::from_min_max(
				egui::pos2(inner.left() + 52.0, rect.center().y - 19.0),
				egui::pos2(
					(actions.left() - 12.0).max(inner.left() + 53.0),
					rect.center().y + 21.0,
				),
			),
			actions,
		}
	}
}

/// Full-width person row with a rounded hover fill and inset dividers that step aside for
/// the hovered row. Returns whether the row is hot so the next row can hide its divider.
fn person_row(
	ui: &mut egui::Ui,
	after_hot: bool,
	sense: egui::Sense,
) -> (egui::Rect, egui::Response, bool) {
	let colors = design::palette(ui);
	let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), ROW), sense);
	let hot = response.contains_pointer() || response.has_focus();
	if hot {
		ui.painter()
			.rect_filled(rect, 8, design::row_highlight(ui, colors.hover, 1.0));
	} else if !after_hot {
		ui.painter().hline(
			egui::Rangef::new(rect.left() + 10.0, rect.right() - 10.0),
			rect.top(),
			egui::Stroke::new(1.0, colors.border),
		);
	}
	(rect, response, hot)
}

/// Round row action; `tint` colours the glyph while hovered.
fn round_action(ui: &mut egui::Ui, icon: Icon, label: &str, tint: Color32) -> egui::Response {
	let colors = design::palette(ui);
	let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(ACTION), egui::Sense::click());
	let enabled = ui.is_enabled();
	let hot = enabled && (response.hovered() || response.has_focus());
	let painter = ui.painter();
	painter.circle_filled(
		rect.center(),
		ACTION / 2.0,
		if hot {
			design::mix(colors.base, colors.text, 0.08)
		} else {
			colors.base
		},
	);
	if response.has_focus() {
		painter.circle_stroke(
			rect.center(),
			ACTION / 2.0 + 1.0,
			egui::Stroke::new(2.0, colors.accent),
		);
	}
	icons::paint(
		painter,
		icon,
		egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(18.0)),
		if !enabled {
			colors.muted.gamma_multiply(0.5)
		} else if hot {
			tint
		} else {
			colors.text
		},
	);
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, label));
	response.on_hover_text(label)
}

/// Pill tab in the friends header; `accent` is the filled Add Friend call to action.
fn header_tab(
	ui: &mut egui::Ui,
	title: &str,
	count: Option<usize>,
	selected: bool,
	accent: bool,
) -> egui::Response {
	let colors = design::palette(ui);
	let font = egui::FontId::new(14.0, design::medium_family(ui.ctx()));
	let galley = ui
		.painter()
		.layout_no_wrap(title.to_owned(), font, Color32::WHITE);
	let badge = count.map(|count| {
		ui.painter().layout_no_wrap(
			count.min(99).to_string(),
			egui::FontId::new(11.0, design::semibold_family(ui.ctx())),
			Color32::WHITE,
		)
	});
	let badge_width = badge.as_ref().map_or(0.0, |b| b.size().x.max(8.0) + 14.0);
	let (rect, response) = ui.allocate_exact_size(
		vec2(galley.size().x + 20.0 + badge_width, 30.0),
		egui::Sense::click(),
	);
	let hot = response.hovered() || response.has_focus();
	let (fill, text) = if accent && selected {
		(colors.accent.gamma_multiply(0.18), colors.accent)
	} else if accent {
		(
			if hot {
				colors.accent.linear_multiply(1.1)
			} else {
				colors.accent
			},
			colors.accent_text,
		)
	} else if selected {
		(colors.selected, colors.text_strong)
	} else if hot {
		(colors.hover, colors.text)
	} else {
		(Color32::TRANSPARENT, colors.muted)
	};
	let painter = ui.painter();
	painter.rect_filled(rect, 6, fill);
	if response.has_focus() {
		painter.rect_stroke(
			rect.expand(1.0),
			7,
			egui::Stroke::new(2.0, colors.accent),
			egui::StrokeKind::Outside,
		);
	}
	let left = rect.left() + 10.0;
	painter.galley_with_override_text_color(
		egui::pos2(left, rect.center().y - galley.size().y / 2.0),
		galley.clone(),
		text,
	);
	if let Some(badge) = badge {
		let pill = egui::Rect::from_center_size(
			egui::pos2(
				left + galley.size().x + 6.0 + badge_width / 2.0 - 3.0,
				rect.center().y,
			),
			vec2(badge.size().x.max(8.0) + 8.0, 16.0),
		);
		painter.rect_filled(pill, 8, colors.badge_fill());
		painter.galley_with_override_text_color(
			pill.center() - badge.size() / 2.0,
			badge,
			Color32::WHITE,
		);
	}
	response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, title));
	response
}

/// Rounded search field with a trailing search glyph that becomes a clear button.
fn search(ui: &mut egui::Ui, query: &mut String, id: egui::Id, hint: &str) -> egui::Response {
	let colors = design::palette(ui);
	let frame = egui::Frame::new()
		.fill(colors.base)
		.corner_radius(8)
		.inner_margin(egui::Margin::symmetric(12, 6))
		.show(ui, |ui| {
			ui.horizontal(|ui| {
				let edit = ui.add(
					egui::TextEdit::singleline(query)
						.align(egui::Align2::LEFT_CENTER)
						.id(id)
						.hint_text(hint)
						.char_limit(128)
						.frame(egui::Frame::NONE)
						.desired_width((ui.available_width() - 32.0).max(40.0)),
				);
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					if query.is_empty() {
						icons::inline(ui, Icon::Search, 18.0, colors.muted);
					} else if icons::button(
						ui,
						Icon::Close,
						24.0,
						&crate::i18n::translate("friends-search-clear-search"),
					)
					.clicked()
					{
						query.clear();
					}
				});
				edit
			})
			.inner
		});
	let edit = frame.inner;
	ui.painter().rect_stroke(
		frame.response.rect,
		8,
		if edit.has_focus() {
			egui::Stroke::new(2.0, colors.accent)
		} else {
			egui::Stroke::new(1.0, colors.border)
		},
		egui::StrokeKind::Inside,
	);
	edit
}

#[cfg(test)]
mod tests {
	use super::*;
	use client_core::{Envelope, Event, user_actions::Event as Relationship};
	use model::{Id, Patch};

	fn apply(state: &mut State, event: Event) {
		state.apply(Envelope {
			generation: state.generation,
			event,
		});
	}

	// Keep the pre-cache selection algorithm as a behavioral oracle.
	fn uncached(friends: &Friends, state: &State) -> Vec<Id> {
		let query = friends.query.trim().to_lowercase();
		let filter = |user: &&model::User| {
			let (status, _, _, _) = profiles::presence(state, user.id, None);
			(friends.tab != Tab::Online || matches!(status, Some("online" | "idle" | "dnd")))
				&& (user.name.to_lowercase().contains(&query)
					|| state
						.user_display_name(user)
						.to_lowercase()
						.contains(&query)
					|| if matches!(friends.tab, Tab::Restricted | Tab::Ignored) {
						state
							.restricted_user(user.id)
							.map(|(_, name, _)| name.as_str())
					} else {
						state.friend_username(user.id)
					}
					.is_some_and(|name| name.to_lowercase().contains(&query)))
		};
		let mut rows: Vec<_> = match friends.tab {
			Tab::Restricted => state
				.restricted_users()
				.filter(|(_, _, ignored)| !*ignored)
				.map(|(user, _, _)| user)
				.filter(filter)
				.collect(),
			Tab::Ignored => state
				.restricted_users()
				.filter(|(_, _, ignored)| *ignored)
				.map(|(user, _, _)| user)
				.filter(filter)
				.collect(),
			_ => state.friends().filter(filter).collect(),
		};
		rows.sort_unstable_by(|a, b| a.name.cmp(&b.name).then(a.id.cmp(&b.id)));
		rows.into_iter().map(|user| user.id).collect()
	}

	fn check_cache(friends: &mut Friends, state: &State) {
		friends.sync_list(state);
		assert_eq!(&*friends.list, uncached(friends, state));
		assert!(
			!friends.sync_list(state),
			"unchanged paint rebuilt the list"
		);
	}

	#[test]
	fn friends_cache_matches_uncached_across_relationship_and_session_changes() {
		let mut state = test_support::friends_demo_state();
		let mut friends = Friends::default();
		check_cache(&mut friends, &state);
		for _ in 0..100 {
			assert!(!friends.sync_list(&state));
		}
		for event in [Event::Disconnected, Event::Resumed] {
			apply(&mut state, event);
			assert!(friends.sync_list(&state));
			check_cache(&mut friends, &state);
		}
		for tab in [Tab::All, Tab::Online, Tab::Restricted] {
			friends.tab = tab;
			for query in ["", "robin.synthetic", " CASEY ", "no-match"] {
				friends.query = query.into();
				check_cache(&mut friends, &state);
			}
		}
		friends.tab = Tab::All;
		friends.query = "renamed".into();
		check_cache(&mut friends, &state);
		let mut user = state.friend(Id(1001)).unwrap().clone();
		user.name = "Renamed".into();
		for event in [
			Relationship::FriendProfile((user.clone(), "new.username".into())),
			Relationship::Nickname {
				user: user.id,
				text: "Other name".into(),
			},
			Relationship::Nicknames(vec![(user.id, "Renamed nickname".into())]),
			Relationship::Relationship {
				user: user.id,
				blocked: true,
			},
			Relationship::Relationship {
				user: user.id,
				blocked: false,
			},
			Relationship::Friend {
				user: user.id,
				friend: true,
				profile: Some((user.clone(), "new.username".into())),
			},
			Relationship::Friend {
				user: user.id,
				friend: false,
				profile: None,
			},
			Relationship::Friends(Some(vec![(user, "new.username".into())])),
			Relationship::Relationships(None),
			Relationship::Relationships(Some(vec![(Id(1001), false)])),
			Relationship::Friends(None),
		] {
			apply(&mut state, Event::UserAction(event));
			check_cache(&mut friends, &state);
		}
		state.logout();
		check_cache(&mut friends, &state);
		assert!(friends.list.is_empty());

		{
			let mut state = test_support::friends_demo_state();
			let mut friends = Friends::default();
			check_cache(&mut friends, &state);
			for status in [
				Patch::Absent,
				Patch::Value("idle".into()),
				Patch::Value("dnd".into()),
			] {
				apply(
					&mut state,
					Event::DirectPresence(vec![client_core::presence::Update {
						user: Id(1001),
						avatar: Patch::Absent,
						status,
						custom_status: Patch::Null,
						activities: Patch::Value(vec![model::RichActivity {
							kind: 0,
							name: "Synthetic game".into(),
							details: None,
							state: None,
							image: None,
							small_image: None,
							ends_at: None,
							started_at: None,
						}]),
						clients: Patch::Absent,
					}]),
				);
				assert!(!friends.sync_list(&state));
				let (_, custom, activities, _) = profiles::presence(&state, Id(1001), None);
				assert_eq!(
					profiles::subtitle(custom, activities).as_deref(),
					Some("Playing Synthetic game")
				);
				check_cache(&mut friends, &state);
			}
			for status in [
				Patch::Null,
				Patch::Value("online".into()),
				Patch::Value("offline".into()),
			] {
				apply(
					&mut state,
					Event::DirectPresence(vec![client_core::presence::Update {
						user: Id(1001),
						avatar: Patch::Absent,
						status,
						custom_status: Patch::Absent,
						activities: Patch::Absent,
						clients: Patch::Absent,
					}]),
				);
				assert!(friends.sync_list(&state));
				check_cache(&mut friends, &state);
			}
			friends.tab = Tab::All;
			check_cache(&mut friends, &state);
			apply(&mut state, Event::Disconnected);
			assert!(!friends.sync_list(&state));
			apply(&mut state, Event::Resumed);
			assert!(!friends.sync_list(&state));
			state.apply(Envelope {
				generation: state.generation + 1,
				event: Event::UserAction(Relationship::Friends(None)),
			});
			assert!(!friends.sync_list(&state));
			apply(&mut state, Event::Resync);
			check_cache(&mut friends, &state);
		}
	}

	#[test]
	fn friends_cache_replaces_ready_rows_and_rolls_back_optimistic_blocks() {
		for tab in [Tab::Online, Tab::All] {
			let mut state = test_support::friends_demo_state();
			let mut friends = Friends {
				tab,
				..Default::default()
			};
			check_cache(&mut friends, &state);
			let previous = friends.list.clone();
			let replacement: Vec<_> = state
				.friends()
				.map(|user| {
					let mut replacement = user.clone();
					replacement.id = Id(user.id.0 + 10_000);
					(
						replacement,
						state.friend_username(user.id).unwrap().to_owned(),
					)
				})
				.collect();
			let target = replacement[0].0.id;
			let presence = replacement
				.iter()
				.enumerate()
				.map(|(index, (user, _))| client_core::presence::Update {
					user: user.id,
					avatar: Patch::Absent,
					status: Patch::Value(if index < 7 { "online" } else { "offline" }.into()),
					custom_status: Patch::Null,
					activities: Patch::Null,
					clients: Patch::Absent,
				})
				.collect();
			let owner = state.user.clone().unwrap();
			let generation = state.generation;
			apply(
				&mut state,
				Event::Ready {
					permissions: Default::default(),
					user: owner,
					guilds: vec![],
					channels: vec![],
				},
			);
			apply(
				&mut state,
				Event::UserAction(Relationship::Relationships(Some(vec![]))),
			);
			apply(
				&mut state,
				Event::UserAction(Relationship::Friends(Some(replacement))),
			);
			apply(&mut state, Event::DirectPresence(presence));
			// Keep the old UI cache through READY and repopulation: equal row counts are not a key.
			assert_eq!(state.generation, generation);
			assert!(friends.sync_list(&state));
			assert_eq!(friends.list.len(), previous.len());
			assert!(friends.list.iter().all(|id| !previous.contains(id)));
			check_cache(&mut friends, &state);
			let restored = friends.list.clone();
			let revision = state.revision;
			let command = state.set_user_blocked(target, true).unwrap();
			assert_eq!(state.revision, revision);
			assert!(friends.sync_list(&state));
			assert_eq!(friends.list.len() + 1, restored.len());
			assert!(!friends.list.contains(&target));
			check_cache(&mut friends, &state);
			state.command_rejected(command);
			assert_eq!(state.revision, revision);
			assert!(friends.sync_list(&state));
			assert_eq!(friends.list, restored);
			check_cache(&mut friends, &state);
		}
	}

	#[test]
	fn active_now_filters_active_friends_and_shows_only_on_wide_layout() {
		let mut state = test_support::friends_demo_state();
		// Pick an existing viewable guild voice channel from the demo state.
		let (guild_id, voice_channel_id) = state
			.channels
			.iter()
			.find_map(|c| {
				c.guild
					.filter(|_| c.kind == 2 && state.can_view(c.id))
					.map(|g| (g, c.id))
			})
			.expect("demo state includes a viewable guild voice channel");
		let friend_ids: Vec<Id> = state.friends().map(|u| u.id).collect();
		assert!(friend_ids.len() >= 3);
		let active_game_user = friend_ids[0];
		let active_voice_user = friend_ids[1];
		let quiet_user = friend_ids[2];

		// Clear all friend activities first so assertions are exact.
		let clear_updates: Vec<_> = friend_ids
			.iter()
			.map(|&id| client_core::presence::Update {
				user: id,
				avatar: Patch::Absent,
				status: Patch::Value("online".into()),
				custom_status: Patch::Null,
				activities: Patch::Null,
				clients: Patch::Absent,
			})
			.collect();
		apply(&mut state, Event::DirectPresence(clear_updates));
		state.voice.roster.clear();
		assert!(active_now_entries(&state, None).is_empty());

		// Give one friend a game activity and put another friend in the viewable voice channel.
		apply(
			&mut state,
			Event::DirectPresence(vec![client_core::presence::Update {
				user: active_game_user,
				avatar: Patch::Absent,
				status: Patch::Value("online".into()),
				custom_status: Patch::Null,
				activities: Patch::Value(vec![model::RichActivity {
					kind: 0,
					name: "Celeste".into(),
					details: Some("Chapter 9".into()),
					state: None,
					image: None,
					small_image: None,
					ends_at: None,
					started_at: None,
				}]),
				clients: Patch::Absent,
			}]),
		);
		state.voice.roster.push(client_core::voice::RosterEntry {
			guild: guild_id,
			channel: voice_channel_id,
			participant: client_core::voice::Participant {
				user: active_voice_user,
				muted: false,
				deafened: false,
				server_muted: false,
				server_deafened: false,
				video: false,
				streaming: false,
			},
			member: None,
		});

		let entries = active_now_entries(&state, None);
		assert_eq!(entries.len(), 2);
		// Friends in voice sort ahead of activity-only friends; quiet friends are omitted.
		assert_eq!(entries[0].user_id, active_voice_user);
		assert!(entries[0].voice.is_some());
		assert_eq!(entries[1].user_id, active_game_user);
		assert_eq!(
			entries[1].activity.as_ref().map(|a| a.name.as_str()),
			Some("Celeste")
		);
		assert!(entries.iter().all(|e| e.user_id != quiet_user));

		// Render on wide layout (>= 960px): "Active Now" and "Join Voice" appear.
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut view = MessagingUi::default();
		let mut commands = Vec::new();
		let collect_text = |output: &egui::FullOutput| -> Vec<String> {
			fn walk(shape: &egui::Shape, out: &mut Vec<String>) {
				match shape {
					egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
					egui::Shape::Vec(shapes) => {
						for s in shapes {
							walk(s, out);
						}
					}
					_ => {}
				}
			}
			let mut out = Vec::new();
			for s in &output.shapes {
				walk(&s.shape, &mut out);
			}
			out
		};
		let wide_out = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					vec2(1200.0, 720.0),
				)),
				..Default::default()
			},
			|ui| view.friends_page(ui, &mut state, &mut commands),
		);
		let wide_texts = collect_text(&wide_out);
		wide_out.drop_without_applying_deltas();
		assert!(wide_texts.iter().any(|t| t == "Active Now"));
		assert!(wide_texts.iter().any(|t| t == "Join Voice"));
		assert!(wide_texts.iter().any(|t| t == "Message"));

		// Render on narrow layout (< 960px): "Active Now" panel is omitted.
		let narrow_out = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					vec2(820.0, 720.0),
				)),
				..Default::default()
			},
			|ui| view.friends_page(ui, &mut state, &mut commands),
		);
		let narrow_texts = collect_text(&narrow_out);
		narrow_out.drop_without_applying_deltas();
		assert!(!narrow_texts.iter().any(|t| t == "Active Now"));
		// Compact Join Voice button on the friend row itself still renders!
		assert!(narrow_texts.iter().any(|t| t == "Join Voice"));
	}
}
