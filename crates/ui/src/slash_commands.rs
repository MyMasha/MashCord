//! Composer command discovery and session-only inline application arguments.
use crate::{avatars::Avatars, design, icons, mentions, slash_builtin};
use client_core::{Command, State};
use model::{
	Id,
	application_commands::{CommandOption, Value},
};

const RESULTS: usize = 64;
const ROW: f32 = 56.0;
/// Rows standing in for application commands while they load.
const PLACEHOLDER_ROWS: usize = 4;
const RAIL: f32 = 56.0;
const HEADING: f32 = 30.0;
const FOOTER: f32 = 28.0;
const HELP: f32 = 44.0;
const CHIP: f32 = 32.0;
const AUTOCOMPLETE_DEBOUNCE_SECS: f64 = 0.3;
const NO_PERMISSION: &str = "You don't have permission to use this command in this channel.";

#[derive(Clone)]
pub(super) struct Pick {
	id: Option<Id>,
	path: Vec<String>,
	name: String,
	description: String,
	application: String,
	application_id: Option<Id>,
	icon: Option<String>,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Filter {
	#[default]
	All,
	Builtins,
	Application(Id),
}

#[derive(Clone)]
pub(super) struct Active {
	pub id: Id,
	pub path: Vec<String>,
	pub values: Vec<(String, String)>,
	name: String,
}

#[derive(Clone)]
struct SubmittedDraft {
	channel: Id,
	generation: u64,
	nonce: String,
	active: Active,
}

struct AutocompleteDebounce {
	command_id: Id,
	option_name: String,
	last_value: String,
	dirty_since: Option<f64>,
}

#[derive(Default)]
pub(super) struct Menu {
	channel: Option<Id>,
	generation: u64,
	query: Option<String>,
	was_slash: bool,
	stamp: (u64, bool, usize, bool, bool, bool, bool, bool),
	filter: Filter,
	items: Vec<Pick>,
	applications: std::collections::BTreeSet<Id>,
	selected: usize,
	dismissed: bool,
	enabled: bool,
	follow: bool,
	rect: Option<egui::Rect>,
	argument_rect: Option<egui::Rect>,
	focus_argument: bool,
	focused_option: usize,
	files: Vec<(String, (usize, String))>,
	autocomplete_debounce: Option<AutocompleteDebounce>,
	autocomplete_selected: usize,
	autocomplete_follow: bool,
	autocomplete_dismissed: bool,
	last_submitted: Option<SubmittedDraft>,
	pub active: Option<Active>,
	pub error: Option<&'static str>,
	pub run: bool,
	pub retry: bool,
	pub file_request: Option<String>,
	pub file_remove: Option<String>,
	pub autocomplete_pending: Option<String>,
	pub clear_autocomplete: bool,
}

impl Menu {
	pub fn suspend(&mut self, state: &State, channel: Id) {
		if self.channel != Some(channel) || self.generation != state.generation {
			*self = Self::default();
			self.clear_autocomplete = true;
		}
		self.enabled = false;
		self.rect = None;
		self.argument_rect = None;
		self.run = false;
		self.retry = false;
	}
	pub fn set_files(&mut self, option_name: &str, files: Vec<(usize, String)>) {
		let Some(active) = self.active.as_mut() else {
			return;
		};
		if option_name.len() > 128 || files.iter().any(|(_, name)| name.len() > 1024) {
			return;
		}
		self.files.retain(|(key, _)| key != option_name);
		if let Some((index, name)) = files.into_iter().next() {
			if self.files.len() < 10 {
				self.files.push((option_name.to_owned(), (index, name)));
			}
			let text = index.to_string();
			if let Some((_, value)) = active
				.values
				.iter_mut()
				.find(|(name, _)| *name == option_name)
			{
				*value = text;
			} else {
				active.values.push((option_name.to_owned(), text));
			}
		} else if let Some((_, value)) = active
			.values
			.iter_mut()
			.find(|(name, _)| *name == option_name)
		{
			value.clear();
		}
	}
	pub fn sync_submitted(&mut self, state: &State, channel: Id) {
		let Some(submitted) = self.last_submitted.as_ref() else {
			return;
		};
		if submitted.channel != channel
			|| submitted.generation != state.generation
			|| state.interactions.modal.is_some()
		{
			self.last_submitted = None;
			return;
		}
		let still_pending = state
			.interactions
			.pending
			.as_ref()
			.is_some_and(|pending| pending.nonce == submitted.nonce);
		if !still_pending && state.interactions.error.is_none() {
			self.last_submitted = None;
		}
	}
	pub fn clear_submitted(&mut self) {
		self.last_submitted = None;
	}
	pub fn can_restore_submitted(&self, state: &State, channel: Id) -> bool {
		self.last_submitted.as_ref().is_some_and(|submitted| {
			submitted.channel == channel
				&& submitted.generation == state.generation
				&& state
					.application_commands
					.commands
					.iter()
					.any(|command| command.id == submitted.active.id)
		})
	}
	pub fn restore_submitted(&mut self, state: &mut State, channel: Id) -> bool {
		let Some(submitted) = self.last_submitted.take() else {
			return false;
		};
		if submitted.channel != channel || submitted.generation != state.generation {
			return false;
		}
		let mut restored = submitted.active;
		let completion = format!("/{} ", restored.name);
		let existing = state.drafts.get(&channel).map_or(0, String::capacity);
		if state.draft_bytes().saturating_sub(existing) + completion.capacity()
			> client_core::MAX_DRAFT_BYTES
		{
			self.last_submitted = Some(SubmittedDraft {
				active: restored,
				..submitted
			});
			state.status = "Free some draft space before restoring this command.";
			return false;
		}
		// Previously staged attachment files are already consumed or dropped; clear their
		// indices so the user can re-pick files cleanly while keeping all other arguments.
		if let Some(options) = state
			.application_commands
			.commands
			.iter()
			.find(|command| command.id == restored.id)
			.and_then(|command| command.options_at(&restored.path).ok())
		{
			for (name, value) in &mut restored.values {
				if options
					.iter()
					.any(|option| option.name == *name && option.kind == 11)
				{
					value.clear();
				}
			}
		}
		state.drafts.insert(channel, completion);
		state.interactions.error = None;
		self.active = Some(restored);
		self.files.clear();
		self.file_request = None;
		self.file_remove = None;
		self.autocomplete_debounce = None;
		self.autocomplete_pending = None;
		self.clear_autocomplete = true;
		self.error = None;
		self.dismissed = false;
		self.focus_argument = true;
		self.focused_option = 0;
		true
	}
	/// Dismissible danger banner shown directly above the composer when an interaction fails.
	pub fn interaction_error_banner(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		channel: Id,
	) -> bool {
		if self.active.is_some() || state.interactions.modal.is_some() {
			return false;
		}
		let Some(error) = state.interactions.error else {
			return false;
		};
		let colors = design::palette(ui);
		let can_restore = self.can_restore_submitted(state, channel);
		let mut restored = false;
		let mut dismissed = false;
		let fill = design::mix(colors.danger, colors.raised, 0.86);
		design::glass_frame(ui, fill, egui::Margin::symmetric(12, 6))
			.corner_radius(egui::CornerRadius::same(8))
			.stroke(egui::Stroke::new(1.0, colors.danger))
			.show(ui, |ui| {
				ui.set_min_width(ui.available_width().max(0.0));
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 8.0;
					let (icon_rect, _) =
						ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
					icons::paint(
						ui.painter(),
						icons::Icon::ShieldWarning,
						icon_rect,
						colors.danger,
					);
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.spacing_mut().item_spacing.x = 6.0;
						if icons::button(
							ui,
							icons::Icon::Close,
							22.0,
							&crate::i18n::translate("slash-commands-error-dismiss"),
						)
						.clicked()
						{
							dismissed = true;
						}
						if can_restore
							&& ui
								.add(
									egui::Button::new((
										egui::Atom::paint(
											egui::Vec2::splat(14.0),
											move |ui, args| {
												icons::paint(
													ui.painter(),
													icons::Icon::Reload,
													args.rect,
													colors.text_strong,
												);
											},
										),
										design::medium(
											ui,
											crate::i18n::translate("slash-commands-error-restore"),
											12.5,
										)
										.color(colors.text_strong),
									))
									.fill(colors.raised)
									.stroke(egui::Stroke::new(1.0, colors.border))
									.corner_radius(6)
									.min_size(egui::vec2(0.0, 24.0)),
								)
								.clicked()
						{
							restored = true;
						}
						ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
							ui.add(
								egui::Label::new(
									design::medium(ui, error, 13.0).color(colors.text_strong),
								)
								.truncate(),
							)
							.on_hover_text(error);
						});
					});
				});
			});
		if dismissed {
			state.interactions.error = None;
			self.last_submitted = None;
			self.error = None;
			return false;
		}
		if restored {
			return self.restore_submitted(state, channel);
		}
		false
	}
	fn focused_autocomplete_option<'a>(
		&self,
		state: &'a State,
	) -> Option<(&'a model::application_commands::Command, &'a CommandOption)> {
		let active = self.active.as_ref()?;
		let command = state
			.application_commands
			.commands
			.iter()
			.find(|command| command.id == active.id)?;
		let option = command
			.options_at(&active.path)
			.ok()?
			.get(self.focused_option)?;
		(option.autocomplete && matches!(option.kind, 3 | 4 | 10)).then_some((command, option))
	}
	fn autocomplete_visible(&self, state: &State) -> bool {
		self.visible()
			&& !self.autocomplete_dismissed
			&& self
				.focused_autocomplete_option(state)
				.is_some_and(|(command, option)| {
					let ac = &state.application_commands.autocomplete;
					ac.command_id == Some(command.id)
						&& ac.option_name.as_deref() == Some(option.name.as_str())
						&& !ac.choices.is_empty()
				})
	}
	fn autocomplete_panel_visible(&self, state: &State) -> bool {
		self.visible()
			&& !self.autocomplete_dismissed
			&& self
				.focused_autocomplete_option(state)
				.is_some_and(|(command, option)| {
					let ac = &state.application_commands.autocomplete;
					ac.command_id == Some(command.id)
						&& ac.option_name.as_deref() == Some(option.name.as_str())
						&& (ac.loading || !ac.choices.is_empty() || ac.error.is_some())
				})
	}
	fn apply_autocomplete_choice(
		&mut self,
		option_name: &str,
		choice: &model::application_commands::Choice,
	) {
		let Some(active) = self.active.as_mut() else {
			return;
		};
		let text = value_text(&choice.value);
		if let Some((_, value)) = active
			.values
			.iter_mut()
			.find(|(name, _)| *name == option_name)
		{
			*value = text.clone();
		} else {
			active.values.push((option_name.to_owned(), text.clone()));
		}
		if let Some(debounce) = self.autocomplete_debounce.as_mut()
			&& debounce.option_name == option_name
		{
			debounce.last_value = text;
			debounce.dirty_since = None;
		}
		self.autocomplete_dismissed = true;
		self.clear_autocomplete = true;
	}
	fn clear_active(&mut self) {
		self.active = None;
		self.error = None;
		self.files.clear();
		self.file_request = None;
		self.file_remove = None;
		self.autocomplete_debounce = None;
		self.autocomplete_pending = None;
		self.autocomplete_dismissed = false;
		self.clear_autocomplete = true;
	}
	pub fn pointer_interacting(&self, ctx: &egui::Context, channel: Id) -> bool {
		self.channel == Some(channel)
			&& self.rect.is_some_and(|rect| {
				ctx.input(|i| {
					i.pointer
						.interact_pos()
						.is_some_and(|point| rect.contains(point))
				})
			})
	}
	pub fn form_has_focus(&self, ctx: &egui::Context) -> bool {
		self.active.is_some()
			&& ctx
				.memory(|memory| memory.focused())
				.and_then(|id| ctx.read_response(id))
				.is_some_and(|response| {
					self.rect
						.is_some_and(|rect| rect.contains(response.rect.center()))
						|| self
							.argument_rect
							.is_some_and(|rect| rect.contains(response.rect.center()))
				})
	}
	pub fn refresh(&mut self, state: &State, channel: Id, draft: &str, enabled: bool) {
		if self.channel != Some(channel) || self.generation != state.generation {
			*self = Self {
				channel: Some(channel),
				generation: state.generation,
				clear_autocomplete: true,
				..Self::default()
			};
		}
		self.enabled = enabled;
		if self
			.active
			.as_ref()
			.is_some_and(|active| draft.trim_end() != format!("/{}", active.name))
		{
			self.clear_active();
		}
		let query = draft
			.strip_prefix('/')
			.filter(|query| {
				enabled
					&& query.len() <= 128
					&& !query.contains('\n')
					&& (slash_builtin::query(draft).is_some()
						|| slash_builtin::parse(draft).is_none())
			})
			.map(|query| query.trim_end().to_lowercase());
		let is_slash = query.is_some();
		if is_slash
			&& !self.was_slash
			&& state.application_commands.error.is_some()
			&& !state.application_commands.loading
			&& state.can_request_application_commands(channel)
		{
			self.retry = true;
		}
		self.was_slash = is_slash;
		let catalog = &state.application_commands;
		let stamp = (
			catalog.request,
			catalog.loading,
			catalog.commands.len(),
			catalog.error.is_some(),
			catalog.stale,
			state.can_compose(channel),
			state.can_request_application_commands(channel),
			state.can_view(channel),
		);
		if self.query == query && self.stamp == stamp {
			return;
		}
		if self.query != query {
			self.dismissed = false;
			self.selected = 0;
			self.follow = true;
			if query.is_none() {
				self.filter = Filter::All;
			}
		}
		self.query = query;
		self.stamp = stamp;
		self.rebuild(state);
	}
	fn rebuild(&mut self, state: &State) {
		self.items.clear();
		self.applications.clear();
		let Some(query) = self.query.as_deref() else {
			return;
		};
		let Some(channel) = self.channel else {
			return;
		};
		let filter = if query.is_empty() {
			self.filter
		} else {
			Filter::All
		};
		if matches!(filter, Filter::All | Filter::Builtins) {
			for entry in slash_builtin::ALL {
				if entry.command.available(state, channel)
					&& (entry.name.contains(query)
						|| entry.description.to_lowercase().contains(query))
				{
					self.items.push(Pick {
						id: None,
						path: Vec::new(),
						name: entry.name.into(),
						description: entry.description.into(),
						application: "Built-In".into(),
						application_id: None,
						icon: None,
					});
				}
			}
		}
		for command in &state.application_commands.commands {
			if !state.can_use_application_command(channel, command) {
				continue;
			}
			self.applications.insert(command.application_id);
			if filter != Filter::Builtins {
				if self.items.len() >= RESULTS
					|| matches!(filter, Filter::Application(id) if id != command.application_id)
				{
					continue;
				}
				let mut leaves = Vec::new();
				if command
					.options
					.iter()
					.any(|option| matches!(option.kind, 1 | 2))
				{
					for option in &command.options {
						if option.kind == 1 {
							leaves.push((vec![option.name.clone()], option.description.as_str()));
						} else if option.kind == 2 {
							for child in &option.options {
								leaves.push((
									vec![option.name.clone(), child.name.clone()],
									child.description.as_str(),
								));
							}
						}
					}
				} else {
					leaves.push((Vec::new(), command.description.as_str()));
				}
				for (path, description) in leaves {
					let name = if path.is_empty() {
						command.name.clone()
					} else {
						format!("{} {}", command.name, path.join(" "))
					};
					if query.is_empty()
						|| [name.as_str(), description, &command.application_name]
							.iter()
							.any(|text| text.to_lowercase().contains(query))
					{
						self.items.push(Pick {
							id: Some(command.id),
							path,
							name,
							description: description.into(),
							application: command.application_name.clone(),
							application_id: Some(command.application_id),
							icon: command.application_icon.clone(),
						});
						if self.items.len() >= RESULTS {
							break;
						}
					}
				}
			}
		}
		self.items.sort_by(|a, b| {
			(
				a.application_id.is_none(),
				&a.application,
				a.application_id,
				&a.name,
			)
				.cmp(&(
					b.application_id.is_none(),
					&b.application,
					b.application_id,
					&b.name,
				))
		});
		self.selected = self.selected.min(self.items.len().saturating_sub(1));
	}
	pub fn visible(&self) -> bool {
		self.enabled && !self.dismissed && (self.query.is_some() || self.active.is_some())
	}
	/// Whether [`Self::keys`] accepts Tab, so the composer must keep it from focus navigation.
	pub fn claims_tab(&self, ctx: &egui::Context, state: &State) -> bool {
		self.visible()
			&& !egui::Popup::is_any_open(ctx)
			&& ((self.active.is_none() && !self.items.is_empty())
				|| self.autocomplete_visible(state))
	}
	pub fn keys(&mut self, ctx: &egui::Context, state: &State) -> Option<Pick> {
		if !self.visible() || egui::Popup::is_any_open(ctx) {
			return None;
		}
		if self.active.is_some() {
			if self.autocomplete_visible(state) {
				let (_, option) = self.focused_autocomplete_option(state)?;
				let option_name = option.name.clone();
				let choices = &state.application_commands.autocomplete.choices;
				let count = choices
					.len()
					.min(model::application_commands::MAX_AUTOCOMPLETE_CHOICES);
				if count == 0 {
					return None;
				}
				self.autocomplete_selected = self.autocomplete_selected.min(count - 1);
				let mut chosen = None;
				let mut dismissed = false;
				ctx.input_mut(|input| {
					input.events.retain(|event| {
						!matches!(
							event,
							egui::Event::Key {
								key: egui::Key::Enter | egui::Key::Tab,
								repeat: true,
								..
							}
						)
					});
					if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
						dismissed = true;
						return;
					}
					if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
						self.autocomplete_selected = (self.autocomplete_selected + 1) % count;
						self.autocomplete_follow = true;
					}
					if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
						self.autocomplete_selected =
							(self.autocomplete_selected + count - 1) % count;
						self.autocomplete_follow = true;
					}
					if input.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
						|| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
					{
						chosen = choices.get(self.autocomplete_selected).cloned();
					}
				});
				if dismissed {
					self.autocomplete_dismissed = true;
					self.clear_autocomplete = true;
				} else if let Some(choice) = chosen {
					self.apply_autocomplete_choice(&option_name, &choice);
				}
				return None;
			}
			ctx.input_mut(|input| {
				input.events.retain(|event| {
					!matches!(
						event,
						egui::Event::Key {
							key: egui::Key::Enter | egui::Key::Tab,
							repeat: true,
							..
						}
					)
				});
				if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
					self.dismissed = true;
				}
			});
			// Inline fields own Enter; choice controls must open their dropdown first.
			return None;
		}
		ctx.input_mut(|input| {
			input.events.retain(|event| {
				!matches!(
					event,
					egui::Event::Key {
						key: egui::Key::Enter | egui::Key::Tab,
						repeat: true,
						..
					}
				)
			});
			if input.consume_key(egui::Modifiers::NONE, egui::Key::Escape) {
				self.dismissed = true;
				return None;
			}
			if self.items.is_empty() {
				return None;
			}
			if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
				self.selected = (self.selected + 1) % self.items.len();
				self.follow = true;
			}
			if input.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
				self.selected = (self.selected + self.items.len() - 1) % self.items.len();
				self.follow = true;
			}
			if input.consume_key(egui::Modifiers::NONE, egui::Key::Tab)
				|| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
			{
				return self.items.get(self.selected).cloned();
			}
			None
		})
	}
	pub fn accept(&mut self, pick: Pick, draft: &mut String, remaining: usize) -> Option<usize> {
		let completion = format!("/{} ", pick.name);
		if completion.capacity() > remaining.saturating_add(draft.capacity()) {
			self.error = Some("Free some draft space before choosing a command.");
			return None;
		}
		*draft = completion;
		self.active = pick.id.map(|id| Active {
			id,
			path: pick.path,
			values: Vec::new(),
			name: pick.name,
		});
		self.files.clear();
		self.file_request = None;
		self.file_remove = None;
		self.autocomplete_debounce = None;
		self.autocomplete_pending = None;
		self.autocomplete_dismissed = false;
		self.clear_autocomplete = true;
		self.error = None;
		self.dismissed = false;
		self.focus_argument = self.active.is_some();
		self.focused_option = 0;
		Some(draft.chars().count())
	}
	pub fn show(
		&mut self,
		ui: &egui::Ui,
		anchor: egui::Rect,
		state: &State,
		channel: Id,
		avatars: &mut Avatars,
	) -> Option<Pick> {
		self.rect = None;
		if !self.visible() {
			return None;
		}
		let colors = design::palette(ui);
		let bounds = ui.ctx().content_rect().shrink(8.0);
		let width = anchor.width().min(bounds.width());
		// Discord parity: a bare "/" browses by application beside an icon rail; once the
		// user types a name, one flat "commands matching" list with per-row icons takes over.
		let flat = self.query.as_deref().is_some_and(|query| !query.is_empty());
		let footer = self.active.is_none();
		let footer_height = if footer { FOOTER } else { 0.0 };
		// Application commands still loading lead the list as one group of placeholder rows.
		let pending =
			state.application_commands.loading && (flat || self.filter != Filter::Builtins);
		let placeholders = if pending { PLACEHOLDER_ROWS } else { 0 };
		let groups = self
			.items
			.iter()
			.map(|item| item.application_id)
			.collect::<std::collections::BTreeSet<_>>()
			.len() + usize::from(pending);
		let rows = self.items.len() + placeholders;
		let show_autocomplete = self.autocomplete_panel_visible(state);
		let ac_row_height = design::density_row_height(34.0);
		let ac_height = if show_autocomplete {
			let ac = &state.application_commands.autocomplete;
			let count = ac
				.choices
				.len()
				.min(model::application_commands::MAX_AUTOCOMPLETE_CHOICES)
				.clamp(1, 7);
			(count as f32 * ac_row_height + 12.0).min(256.0)
		} else {
			0.0
		};
		let height = if self.active.is_some() {
			if show_autocomplete {
				(HELP + 1.0 + ac_height).min(320.0)
			} else {
				HELP
			}
		} else if flat {
			(HEADING + (rows.clamp(1, 6) as f32) * ROW + 10.0 + footer_height).min(420.0)
		} else {
			((rows.clamp(2, 6) as f32) * ROW
				+ groups.min(3) as f32 * HEADING
				+ 16.0 + footer_height)
				.min(420.0)
		};
		let height = height
			.min((anchor.top() - bounds.top() - 8.0).max(HELP))
			.min(bounds.height());
		let position = egui::pos2(
			anchor
				.left()
				.clamp(bounds.left(), (bounds.right() - width).max(bounds.left())),
			(anchor.top() - height - 8.0).max(bounds.top()),
		);
		let mut picked = None;
		let response = egui::Area::new(egui::Id::unique(("slash-commands", channel)))
			.kind(egui::UiKind::Popup)
			.order(egui::Order::Foreground)
			.fixed_pos(position)
			.constrain_to(bounds)
			.show(ui.ctx(), |ui| {
				let (rect, _) =
					ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::hover());
				ui.painter().rect_filled(
					rect.translate(egui::vec2(0.0, 3.0)).expand(1.0),
					10,
					egui::Color32::from_black_alpha(if ui.visuals().dark_mode { 70 } else { 28 }),
				);
				ui.painter().rect_filled(rect, 8, colors.sidebar);
				ui.painter().rect_stroke(
					rect,
					8,
					egui::Stroke::new(1.0, colors.border),
					egui::StrokeKind::Inside,
				);
				if self.active.is_some() {
					let help_rect = egui::Rect::from_min_size(
						rect.min,
						egui::vec2(rect.width(), HELP.min(rect.height())),
					);
					let mut body = ui.new_child(
						egui::UiBuilder::new()
							.max_rect(help_rect.shrink2(egui::vec2(14.0, 0.0)))
							.layout(egui::Layout::left_to_right(egui::Align::Center)),
					);
					body.set_clip_rect(help_rect.shrink(1.0));
					body.spacing_mut().item_spacing.x = 8.0;
					self.help(&mut body, state, channel);
					if show_autocomplete && rect.height() > HELP + 4.0 {
						let sep_y = help_rect.bottom();
						ui.painter().line_segment(
							[
								egui::pos2(rect.left() + 1.0, sep_y),
								egui::pos2(rect.right() - 1.0, sep_y),
							],
							egui::Stroke::new(1.0, colors.border),
						);
						let list_rect = egui::Rect::from_min_max(
							egui::pos2(rect.left() + 6.0, sep_y + 4.0),
							rect.max - egui::vec2(6.0, 4.0),
						);
						let mut list_ui = ui.new_child(
							egui::UiBuilder::new()
								.id_salt("autocomplete-choices")
								.max_rect(list_rect),
						);
						list_ui.set_clip_rect(list_rect);
						self.autocomplete_list(&mut list_ui, state, ac_row_height);
					}
					return;
				}
				if flat {
					let content_rect = egui::Rect::from_min_max(
						rect.min + egui::vec2(6.0, 6.0),
						rect.max - egui::vec2(6.0, 4.0 + footer_height),
					);
					let mut body = ui.new_child(
						egui::UiBuilder::new()
							.id_salt("command-content")
							.max_rect(content_rect),
					);
					body.set_clip_rect(content_rect);
					body.spacing_mut().item_spacing.y = 0.0;
					let (heading, _) = body.allocate_exact_size(
						egui::vec2(body.available_width(), HEADING),
						egui::Sense::hover(),
					);
					let title = format!(
						"Commands matching /{}",
						self.query.as_deref().unwrap_or_default()
					)
					.to_uppercase();
					let mut label = body.new_child(egui::UiBuilder::new().max_rect(
						egui::Rect::from_min_max(heading.min + egui::vec2(10.0, 0.0), heading.max),
					));
					label.add(
						egui::Label::new(design::semibold(ui, title, 12.0).color(colors.muted))
							.truncate(),
					);
					let follow = std::mem::take(&mut self.follow);
					egui::ScrollArea::vertical()
						.id_salt("command-results")
						.max_height(content_rect.height() - HEADING)
						.auto_shrink([false, false])
						.show(&mut body, |ui| {
							if pending {
								command_placeholders(ui, true);
							}
							for (index, item) in self.items.iter().enumerate() {
								let response = command_row(
									ui,
									item,
									index == self.selected,
									Some((avatars, state.demo)),
								);
								if follow && index == self.selected {
									response.scroll_to_me(None);
								}
								if response.clicked() {
									picked = Some(item.clone());
								}
							}
							if self.items.is_empty() && !pending {
								empty_row(ui);
							}
						});
					if footer {
						self.footer(ui, rect, state, channel);
					}
					return;
				}
				let rail_rect =
					egui::Rect::from_min_size(rect.min, egui::vec2(RAIL, height - footer_height));
				ui.painter().rect_filled(
					rail_rect.shrink(1.0),
					egui::CornerRadius {
						nw: 7,
						sw: if footer { 0 } else { 7 },
						..Default::default()
					},
					colors.base,
				);
				let mut rail = ui.new_child(
					egui::UiBuilder::new()
						.id_salt("command-rail")
						.max_rect(rail_rect.shrink2(egui::vec2(8.0, 8.0))),
				);
				rail.set_clip_rect(rail_rect.shrink(1.0));
				rail.spacing_mut().item_spacing.y = 6.0;
				let mut filter = self.filter;
				if rail_button(
					&mut rail,
					Filter::All,
					filter,
					None,
					"All commands",
					avatars,
					state.demo,
				)
				.clicked()
				{
					filter = Filter::All;
				}
				egui::ScrollArea::vertical()
					.id_salt("command-apps")
					.max_height((rail_rect.height() - 62.0).max(24.0))
					.auto_shrink([false, true])
					.scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
					.show(&mut rail, |ui| {
						let mut seen = std::collections::BTreeSet::new();
						for command in &state.application_commands.commands {
							if !self.applications.contains(&command.application_id)
								|| !seen.insert(command.application_id)
							{
								continue;
							}
							let target = Filter::Application(command.application_id);
							if rail_button(
								ui,
								target,
								filter,
								command.application_icon.as_deref(),
								&command.application_name,
								avatars,
								state.demo,
							)
							.clicked()
							{
								filter = target;
							}
						}
						ui.separator();
						if rail_button(
							ui,
							Filter::Builtins,
							filter,
							None,
							"Built-In",
							avatars,
							state.demo,
						)
						.clicked()
						{
							filter = Filter::Builtins;
						}
					});
				if filter != self.filter {
					self.filter = filter;
					self.selected = 0;
					self.follow = true;
					self.rebuild(state);
				}
				let content_rect = egui::Rect::from_min_max(
					rect.min + egui::vec2(RAIL + 6.0, 6.0),
					rect.max - egui::vec2(6.0, 4.0 + footer_height),
				);
				let mut body = ui.new_child(
					egui::UiBuilder::new()
						.id_salt("command-content")
						.max_rect(content_rect),
				);
				body.set_clip_rect(content_rect);
				body.spacing_mut().item_spacing.y = 0.0;
				let follow = std::mem::take(&mut self.follow);
				egui::ScrollArea::vertical()
					.id_salt("command-results")
					.max_height(content_rect.height())
					.auto_shrink([false, false])
					.show(&mut body, |ui| {
						if pending {
							command_placeholders(ui, false);
						}
						let mut previous = None;
						for (index, item) in self.items.iter().enumerate() {
							if previous != Some(item.application_id) {
								if index > 0 || pending {
									ui.add_space(6.0);
								}
								let (heading, _) = ui.allocate_exact_size(
									egui::vec2(ui.available_width(), HEADING),
									egui::Sense::hover(),
								);
								let icon_rect = egui::Rect::from_min_size(
									heading.min + egui::vec2(10.0, 7.0),
									egui::Vec2::splat(16.0),
								);
								command_icon(
									ui,
									icon_rect,
									item.application_id
										.map_or(Filter::Builtins, Filter::Application),
									item.icon.as_deref(),
									avatars,
									state.demo,
									&item.application,
								);
								let mut label = ui.new_child(
									egui::UiBuilder::new()
										.max_rect(egui::Rect::from_min_max(
											heading.min + egui::vec2(34.0, 0.0),
											heading.max,
										))
										.layout(egui::Layout::left_to_right(egui::Align::Center)),
								);
								label.add(
									egui::Label::new(
										design::semibold(ui, item.application.to_uppercase(), 12.0)
											.color(colors.muted),
									)
									.truncate(),
								);
								previous = Some(item.application_id);
							}
							let response = command_row(ui, item, index == self.selected, None);
							if follow && index == self.selected {
								response.scroll_to_me(None);
							}
							if response.clicked() {
								picked = Some(item.clone());
							}
						}
						if self.items.is_empty() && !pending {
							empty_row(ui);
						}
					});
				if footer {
					self.footer(ui, rect, state, channel);
				}
			});
		self.rect = Some(response.response.rect);
		picked
	}
	fn autocomplete_list(&mut self, ui: &mut egui::Ui, state: &State, row_height: f32) {
		let Some((_, option)) = self.focused_autocomplete_option(state) else {
			return;
		};
		let option_name = option.name.clone();
		let ac = &state.application_commands.autocomplete;
		let colors = design::palette(ui);
		let choices: Vec<_> = ac
			.choices
			.iter()
			.take(model::application_commands::MAX_AUTOCOMPLETE_CHOICES)
			.cloned()
			.collect();
		let count = choices.len();
		if count > 0 {
			self.autocomplete_selected = self.autocomplete_selected.min(count - 1);
		}
		let follow = std::mem::take(&mut self.autocomplete_follow);
		let mut picked = None;
		egui::ScrollArea::vertical()
			.id_salt("slash-autocomplete-scroll")
			.max_height(ui.available_height())
			.auto_shrink([false, false])
			.show(ui, |ui| {
				ui.spacing_mut().item_spacing.y = 2.0;
				if ac.loading && choices.is_empty() {
					let (rect, _) = ui.allocate_exact_size(
						egui::vec2(ui.available_width(), row_height),
						egui::Sense::hover(),
					);
					ui.painter().text(
						rect.center(),
						egui::Align2::CENTER_CENTER,
						crate::i18n::translate("slash-commands-autocomplete-loading"),
						egui::FontId::proportional(13.0),
						colors.muted,
					);
					return;
				}
				if let Some(error) = ac.error
					&& choices.is_empty()
				{
					let (rect, _) = ui.allocate_exact_size(
						egui::vec2(ui.available_width(), row_height),
						egui::Sense::hover(),
					);
					ui.painter().text(
						rect.center(),
						egui::Align2::CENTER_CENTER,
						error,
						egui::FontId::proportional(13.0),
						colors.danger,
					);
					return;
				}
				if choices.is_empty() {
					let (rect, _) = ui.allocate_exact_size(
						egui::vec2(ui.available_width(), row_height),
						egui::Sense::hover(),
					);
					ui.painter().text(
						rect.center(),
						egui::Align2::CENTER_CENTER,
						crate::i18n::translate("slash-commands-autocomplete-empty"),
						egui::FontId::proportional(13.0),
						colors.muted,
					);
					return;
				}
				for (index, choice) in choices.iter().enumerate() {
					let selected = index == self.autocomplete_selected;
					let (rect, response) = ui.allocate_exact_size(
						egui::vec2(ui.available_width(), row_height),
						egui::Sense::click(),
					);
					if selected || response.hovered() {
						ui.painter().rect_filled(
							rect,
							6,
							if selected {
								colors.selected
							} else {
								colors.hover
							},
						);
					}
					let val = value_text(&choice.value);
					let show_val = val != choice.name && !val.is_empty();
					let val_width = if show_val {
						(rect.width() * 0.32).min(140.0)
					} else {
						0.0
					};
					let name_rect = egui::Rect::from_min_max(
						rect.min + egui::vec2(10.0, 0.0),
						egui::pos2(rect.right() - val_width - 10.0, rect.bottom()),
					);
					let mut name_ui = ui.new_child(
						egui::UiBuilder::new()
							.max_rect(name_rect)
							.layout(egui::Layout::left_to_right(egui::Align::Center)),
					);
					name_ui.add(
						egui::Label::new(
							design::medium(ui, &choice.name, 14.0).color(colors.text_strong),
						)
						.truncate(),
					);
					if show_val {
						let val_rect = egui::Rect::from_min_max(
							egui::pos2(rect.right() - val_width - 8.0, rect.top()),
							rect.max - egui::vec2(10.0, 0.0),
						);
						let mut val_ui = ui.new_child(
							egui::UiBuilder::new()
								.max_rect(val_rect)
								.layout(egui::Layout::right_to_left(egui::Align::Center)),
						);
						val_ui.add(
							egui::Label::new(
								egui::RichText::new(&val).size(12.0).color(colors.muted),
							)
							.truncate(),
						);
					}
					if follow && selected {
						response.scroll_to_me(None);
					}
					if response.hovered() {
						self.autocomplete_selected = index;
					}
					if response.clicked() {
						picked = Some(choice.clone());
					}
				}
			});
		if let Some(choice) = picked {
			self.apply_autocomplete_choice(&option_name, &choice);
		}
	}
	/// Subtle status footer with an always-available Refresh control; errors surface in danger tone with Retry.
	fn footer(&mut self, ui: &mut egui::Ui, rect: egui::Rect, state: &State, channel: Id) {
		let colors = design::palette(ui);
		let footer_rect = egui::Rect::from_min_max(
			egui::pos2(rect.left() + 1.0, rect.bottom() - FOOTER),
			rect.max - egui::vec2(1.0, 1.0),
		);
		ui.painter().rect_filled(
			footer_rect,
			egui::CornerRadius {
				sw: 7,
				se: 7,
				..Default::default()
			},
			colors.base,
		);
		ui.painter().line_segment(
			[
				egui::pos2(footer_rect.left(), footer_rect.top()),
				egui::pos2(footer_rect.right(), footer_rect.top()),
			],
			egui::Stroke::new(1.0, colors.border),
		);
		let mut body = ui.new_child(
			egui::UiBuilder::new()
				.id_salt("command-footer")
				.max_rect(footer_rect.shrink2(egui::vec2(10.0, 0.0)))
				.layout(egui::Layout::right_to_left(egui::Align::Center)),
		);
		body.set_clip_rect(footer_rect);
		body.spacing_mut().item_spacing.x = 8.0;
		let can_refresh = state.can_request_application_commands(channel);
		let loading = state.application_commands.loading;
		if let Some(hint) = self.error.or(state.application_commands.error) {
			if can_refresh
				&& !loading && body
				.add(
					egui::Button::new((
						egui::Atom::paint(egui::Vec2::splat(13.0), move |ui, args| {
							icons::paint(
								ui.painter(),
								icons::Icon::Reload,
								args.rect,
								colors.text_strong,
							);
						}),
						design::medium(
							&body,
							crate::i18n::translate("slash-commands-footer-retry"),
							12.0,
						)
						.color(colors.text_strong),
					))
					.fill(colors.raised)
					.stroke(egui::Stroke::new(1.0, colors.border))
					.corner_radius(5)
					.min_size(egui::vec2(0.0, 20.0)),
				)
				.on_hover_text(crate::i18n::translate(
					"slash-commands-footer-refresh-application-commands",
				))
				.clicked()
			{
				self.retry = true;
			}
			body.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
				ui.spacing_mut().item_spacing.x = 6.0;
				let (icon_rect, _) =
					ui.allocate_exact_size(egui::Vec2::splat(14.0), egui::Sense::hover());
				icons::paint(
					ui.painter(),
					icons::Icon::ShieldWarning,
					icon_rect,
					colors.danger,
				);
				ui.add(
					egui::Label::new(egui::RichText::new(hint).size(12.0).color(colors.danger))
						.truncate(),
				)
				.on_hover_text(hint);
			});
			return;
		}
		if can_refresh
			&& body
				.add_enabled_ui(!loading, |ui| {
					icons::button(
						ui,
						icons::Icon::Reload,
						22.0,
						&crate::i18n::translate(
							"slash-commands-footer-refresh-application-commands",
						),
					)
				})
				.inner
				.on_hover_text(crate::i18n::translate(
					"slash-commands-footer-refresh-application-commands",
				))
				.clicked()
		{
			self.retry = true;
		}
		let status = if loading {
			crate::i18n::translate("slash-commands-list-loading-application-commands")
		} else if can_refresh {
			let app_commands = state
				.application_commands
				.commands
				.iter()
				.filter(|command| state.can_use_application_command(channel, command))
				.count();
			if app_commands > 0 {
				crate::i18n::translate_args(
					"slash-commands-footer-summary",
					&[
						("commands", &app_commands.to_string()),
						("apps", &self.applications.len().to_string()),
					],
				)
			} else {
				crate::i18n::translate("slash-commands-footer-no-apps")
			}
		} else {
			crate::i18n::translate("slash-commands-footer-no-apps")
		};
		body.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
			ui.add(
				egui::Label::new(egui::RichText::new(&status).size(12.0).color(colors.muted))
					.truncate(),
			);
		});
	}
	/// The active application's icon replaces the attach button, as in the official client.
	pub fn composer_badge(&self, ui: &mut egui::Ui, state: &State, avatars: &mut Avatars) -> bool {
		let Some(active) = self.active.as_ref() else {
			return false;
		};
		let Some(command) = state
			.application_commands
			.commands
			.iter()
			.find(|command| command.id == active.id)
		else {
			return false;
		};
		let (rect, response) =
			ui.allocate_exact_size(egui::Vec2::splat(28.0), egui::Sense::hover());
		command_icon(
			ui,
			rect,
			Filter::Application(command.application_id),
			command.application_icon.as_deref(),
			avatars,
			state.demo,
			&command.application_name,
		);
		response.on_hover_text(&command.application_name);
		true
	}
	pub fn can_submit(&self, state: &State, channel: Id) -> bool {
		self.active.as_ref().is_some_and(|active| {
			!state.interactions.busy()
				&& state.interactions.modal.is_none()
				&& state.application_commands_cover(channel)
				&& !state.application_commands.loading
				&& state.application_commands.error.is_none()
				&& state.application_commands.commands.iter().any(|command| {
					command.id == active.id
						&& state.can_use_application_command(channel, command)
						&& command.options_at(&active.path).is_ok()
				})
		})
	}
	/// Replace the draft editor with a command token and compact, wrapping argument chips.
	pub fn composer(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		channel: Id,
		bindings: &model::Keybinds,
	) -> bool {
		self.argument_rect = None;
		let submit_failed = self.error.is_some();
		let ac_visible = self.autocomplete_visible(state);
		let now = ui.input(|input| input.time);
		let Some(active) = self.active.as_mut() else {
			return false;
		};
		let command = state
			.application_commands
			.commands
			.iter()
			.find(|command| command.id == active.id);
		let allowed =
			command.is_some_and(|command| state.can_use_application_command(channel, command));
		let options = command.and_then(|command| command.options_at(&active.path).ok());
		if allowed && let Some(options) = options {
			active
				.values
				.retain(|(name, _)| options.iter().any(|option| option.name == *name));
		}
		let colors = design::palette(ui);
		let width = ui.available_width();
		let focus_first = allowed && std::mem::take(&mut self.focus_argument);
		let mut back = false;
		let mut demo_pick: Option<String> = None;
		let mut demo_remove: Option<String> = None;
		let mut focused_ac: Option<(Id, String, String)> = None;
		let (mut focused_option, mut hovered_option) = (None, None);
		let response = egui::ScrollArea::vertical()
			.id_salt(("inline-arguments", channel, active.id))
			.max_height(112.0)
			// Request room from the bottom panel; auto-shrink keeps short commands compact.
			.min_scrolled_height(112.0)
			.auto_shrink([false, true])
			.show(ui, |ui| {
				ui.horizontal_wrapped(|ui| {
					// Discord separates the command token and its argument chips by 12px.
					ui.spacing_mut().item_spacing = egui::vec2(12.0, 6.0);
					let name_id = egui::Id::unique(("slash-command", channel, active.id));
					let no_options = options.is_some_and(<[_]>::is_empty);
					let name_submit = no_options
						&& allowed && ui.memory(|memory| memory.has_focus(name_id))
						&& inline_submit(ui, bindings);
					let mut name_job = egui::text::LayoutJob::simple_singleline(
						format!("/{}", active.name),
						egui::FontId::new(15.0, design::semibold_family(ui.ctx())),
						colors.text_strong,
					);
					name_job.wrap.max_width = (width - 12.0).max(1.0);
					name_job.wrap.max_rows = 1;
					let galley = ui.fonts_mut(|fonts| fonts.layout_job(name_job));
					let (rect, _) = ui.allocate_exact_size(
						egui::vec2((galley.size().x + 12.0).min(width), CHIP),
						egui::Sense::hover(),
					);
					let name = ui.interact(rect, name_id, egui::Sense::click());
					if name.hovered() || name.has_focus() {
						ui.painter().rect_filled(rect, 6, colors.hover);
					}
					ui.painter().galley(
						rect.min + egui::vec2(6.0, (rect.height() - galley.size().y) * 0.5),
						galley,
						colors.text_strong,
					);
					if no_options && allowed {
						if focus_first {
							name.request_focus();
						}
						self.run |= name_submit;
					}
					back = name.clicked() && !name_submit;
					name.widget_info(|| {
						egui::WidgetInfo::labeled(
							egui::Role::Button,
							true,
							format!(
								"/{} · {}",
								active.name,
								crate::i18n::translate(
									"slash-commands-composer-choose-a-different-command"
								)
							),
						)
					});
					name.on_hover_text(format!(
						"/{} · {}",
						active.name,
						crate::i18n::translate(
							"slash-commands-composer-choose-a-different-command"
						)
					));
					if !allowed {
						ui.add(
							egui::Label::new(
								egui::RichText::new(crate::i18n::translate_if_key(
									if command.is_some() {
										NO_PERMISSION
									} else {
										"slash-commands-composer-command-unavailable-your-arguments-are-kept"
									},
								))
								.color(colors.muted),
							)
							.truncate(),
						);
						return;
					}
					for (index, option) in options.unwrap_or_default().iter().enumerate() {
						if !active.values.iter().any(|(name, _)| *name == option.name) {
							active.values.push((option.name.clone(), String::new()));
						}
						let value = &mut active
							.values
							.iter_mut()
							.find(|(name, _)| *name == option.name)
							.unwrap()
							.1;
						// Two-tone chip: the option name on a lighter segment, its value on a
						// darker one; the focused chip gets a hairline ring.
						let label = option.name.as_str();
						let label_font = egui::FontId::new(14.0, design::medium_family(ui.ctx()));
						let label_width = ui
							.fonts_mut(|fonts| {
								fonts.layout_no_wrap(
									label.to_owned(),
									label_font.clone(),
									colors.text,
								)
							})
							.size()
							.x
							.min(140.0);
						let attached_name = (option.kind == 11)
							.then(|| {
								self.files
									.iter()
									.find(|(key, _)| *key == option.name)
									.map(|(_, (_, filename))| filename.as_str())
							})
							.flatten();
						// Size the value segment for what the control shows: the file name, the
						// mention and its arrow, or the typed text.
						let shown = if option.kind == 11 {
							attached_name.map_or_else(
								|| {
									crate::i18n::translate("slash-commands-argument-pick-file")
										.chars()
										.count() + 4
								},
								|filename| filename.chars().count() + 6,
							)
						} else if matches!(option.kind, 6..=9) {
							value.chars().count().max("ID or choose…".chars().count()) + 3
						} else {
							value.chars().count()
						};
						let value_width = if is_select(option) {
							// Measured, so ordinary choices are not cut short.
							let text = ui.fonts_mut(|fonts| {
								fonts
									.layout_no_wrap(
										select_text(option, value),
										egui::FontId::proportional(14.0),
										colors.text,
									)
									.size()
									.x
							});
							(text.ceil() + design::Select::INLINE_EXTRA + 17.0).clamp(60.0, 260.0)
						} else {
							(shown as f32 * 7.5 + 30.0).clamp(
								if option.kind == 11 { 96.0 } else { 60.0 },
								if option.kind == 11 { 240.0 } else { 220.0 },
							)
						};
						let label_span = label_width + 20.0;
						let chip_width = (label_span + value_width).min(width);
						let id =
							egui::Id::unique(("slash-argument", channel, active.id, &option.name));
						let had_focus = ui.memory(|memory| memory.has_focus(id));
						// Discord rings the offending chip in red: a value outside its limits,
						// or a required value still missing after a submission attempt.
						let invalid = option.problem(value).is_some()
							|| (value.is_empty() && option.required && submit_failed);
						ui.allocate_ui_with_layout(
							egui::vec2(chip_width, CHIP),
							egui::Layout::left_to_right(egui::Align::Center),
							|ui| {
								let rect = egui::Rect::from_min_size(
									ui.max_rect().min,
									egui::vec2(chip_width, CHIP),
								);
								let painter = ui.painter();
								// The value sinks below the composer surface; the label sits above it.
								let value_fill = if ui.visuals().dark_mode {
									colors.base
								} else {
									colors.chat
								};
								painter.rect_filled(rect, 6, value_fill);
								painter.rect_filled(
									egui::Rect::from_min_size(
										rect.min,
										egui::vec2(label_span, CHIP),
									),
									egui::CornerRadius {
										nw: 6,
										sw: 6,
										..Default::default()
									},
									colors.hover,
								);
								if invalid || had_focus {
									painter.rect_stroke(
										rect,
										6,
										egui::Stroke::new(
											1.0,
											if invalid { colors.danger } else { colors.muted },
										),
										egui::StrokeKind::Inside,
									);
								}
								ui.set_max_width(chip_width - 8.0);
								ui.spacing_mut().item_spacing.x = 0.0;
								// Choice and mention controls sit flat on the value segment.
								let widgets = &mut ui.visuals_mut().widgets;
								widgets.inactive.weak_bg_fill = egui::Color32::TRANSPARENT;
								widgets.inactive.bg_stroke = egui::Stroke::NONE;
								widgets.hovered.bg_stroke = egui::Stroke::NONE;
								widgets.active.bg_stroke = egui::Stroke::NONE;
								widgets.open.bg_stroke = egui::Stroke::NONE;
								ui.add_space(10.0);
								ui.add_sized(
									egui::vec2(label_width, CHIP),
									egui::Label::new(
										egui::RichText::new(label).font(label_font).color(
											if option.required {
												colors.text
											} else {
												colors.muted
											},
										),
									)
									.truncate(),
								)
								.on_hover_text(&option.description);
								ui.add_space(18.0);
								if had_focus
									&& !ac_visible && option.kind != 11
									// Enter opens an empty choice control, and sends a filled one.
									&& (!is_select(option) || !value.is_empty())
									&& inline_submit(ui, bindings)
								{
									self.run = true;
								}
								let mut file_pick = false;
								let mut file_clear = false;
								let response = argument(
									ui,
									option,
									value,
									attached_name,
									(&mut file_pick, &mut file_clear),
									state,
									channel,
									id,
								);
								if file_pick {
									if state.demo {
										demo_pick = Some(option.name.clone());
									} else {
										self.file_request = Some(option.name.clone());
									}
								}
								if file_clear {
									value.clear();
									if state.demo {
										demo_remove = Some(option.name.clone());
									} else {
										self.file_remove = Some(option.name.clone());
									}
								}
								if focus_first && index == 0 {
									response.request_focus();
								}
								if response.gained_focus() || (focus_first && index == 0) {
									response.scroll_to_me(None);
								}
								if response.has_focus() {
									focused_option = Some(index);
								} else if response.hovered() {
									hovered_option = Some(index);
								}
								if (response.has_focus() || (focus_first && index == 0))
									&& option.autocomplete && matches!(option.kind, 3 | 4 | 10)
								{
									focused_ac =
										Some((active.id, option.name.clone(), value.clone()));
								}
							},
						);
					}
				})
			});
		self.argument_rect = Some(response.inner_rect);
		// A pointer resting on another chip must not take the help line or the autocomplete
		// list away from the argument being typed.
		if let Some(index) = focused_option.or(hovered_option) {
			self.focused_option = index;
		}
		if let Some(option_name) = demo_remove {
			self.files.retain(|(key, _)| *key != option_name);
			let reassigned: Vec<_> = self
				.files
				.iter()
				.enumerate()
				.map(|(idx, (key, (_, name)))| (key.clone(), idx, name.clone()))
				.collect();
			self.set_files(&option_name, Vec::new());
			for (key, idx, name) in reassigned {
				self.set_files(&key, vec![(idx, name)]);
			}
		}
		if let Some(option_name) = demo_pick {
			let index = self
				.files
				.iter()
				.position(|(key, _)| *key == option_name)
				.unwrap_or(self.files.len());
			self.set_files(
				&option_name,
				vec![(index, format!("synthetic-{option_name}.png"))],
			);
		}
		if let Some(option_name) = self.file_remove.as_deref() {
			self.files.retain(|(key, _)| key != option_name);
		}
		if let Some((cmd_id, opt_name, current_value)) = focused_ac {
			let changed_target = self.autocomplete_debounce.as_ref().is_none_or(|debounce| {
				debounce.command_id != cmd_id || debounce.option_name != opt_name
			});
			if changed_target {
				self.clear_autocomplete = true;
				self.autocomplete_selected = 0;
				self.autocomplete_follow = true;
				self.autocomplete_dismissed = false;
				self.autocomplete_debounce = Some(AutocompleteDebounce {
					command_id: cmd_id,
					option_name: opt_name,
					last_value: current_value,
					dirty_since: Some(now),
				});
			} else if let Some(debounce) = self.autocomplete_debounce.as_mut()
				&& debounce.last_value != current_value
			{
				debounce.last_value = current_value;
				debounce.dirty_since = Some(now);
				self.autocomplete_selected = 0;
				self.autocomplete_follow = true;
				self.autocomplete_dismissed = false;
			}
			if let Some(debounce) = self.autocomplete_debounce.as_mut()
				&& let Some(since) = debounce.dirty_since
			{
				let elapsed = now - since;
				if elapsed >= AUTOCOMPLETE_DEBOUNCE_SECS {
					debounce.dirty_since = None;
					self.autocomplete_pending = Some(debounce.option_name.clone());
				} else {
					let wait_ms = ((AUTOCOMPLETE_DEBOUNCE_SECS - elapsed) * 1000.0)
						.ceil()
						.clamp(16.0, 300.0) as u64;
					ui.ctx()
						.request_repaint_after(std::time::Duration::from_millis(wait_ms));
				}
			}
		} else if self.autocomplete_debounce.is_some()
			&& self.focused_autocomplete_option(state).is_none()
		{
			self.autocomplete_debounce = None;
			self.autocomplete_pending = None;
			self.clear_autocomplete = true;
		}
		if back {
			self.clear_active();
			self.dismissed = false;
			self.focus_argument = false;
		}
		true
	}
	fn help(&mut self, ui: &mut egui::Ui, state: &State, channel: Id) {
		let Some(active) = self.active.as_ref() else {
			return;
		};
		let command = state
			.application_commands
			.commands
			.iter()
			.find(|command| command.id == active.id);
		let option = command
			.and_then(|command| command.options_at(&active.path).ok())
			.and_then(|options| options.get(self.focused_option));
		let colors = design::palette(ui);
		// One line, as in the official client: the focused argument's name, then its
		// description. Problems replace the description instead of stacking below it.
		let error = if command
			.is_some_and(|command| !state.can_use_application_command(channel, command))
		{
			Some(NO_PERMISSION)
		} else {
			self.error.or(state.interactions.error)
		};
		let title = option.map_or(active.name.as_str(), |option| option.name.as_str());
		ui.add(
			egui::Label::new(design::semibold(ui, title, 15.0).color(colors.text_strong))
				.truncate(),
		);
		// The focused argument's own problem beats the generic submission error.
		let problem = option.and_then(|option| {
			active
				.values
				.iter()
				.find(|(name, _)| *name == option.name)
				.and_then(|(_, value)| option.problem(value))
		});
		let error = error.filter(|_| problem.is_none());
		let (detail, color) = if let Some(problem) = problem.as_deref() {
			(problem, colors.danger)
		} else if let Some(error) = error {
			(error, colors.danger)
		} else if state.interactions.busy() {
			("Waiting for the application…", colors.muted)
		} else {
			(
				option
					.map(|option| option.description.as_str())
					.or_else(|| command.map(|command| command.description.as_str()))
					.unwrap_or("This command is unavailable. Your arguments are kept."),
				colors.muted,
			)
		};
		let detail = if error.is_none() && option.is_some_and(|option| !option.required) {
			format!("{detail} · Optional")
		} else {
			detail.to_owned()
		};
		ui.add(egui::Label::new(egui::RichText::new(&detail).size(15.0).color(color)).truncate())
			.on_hover_text(detail);
	}
}

fn inline_submit(ui: &egui::Ui, bindings: &model::Keybinds) -> bool {
	!egui::Popup::is_any_open(ui.ctx())
		&& ui.input_mut(|input| {
			!input
				.events
				.iter()
				.any(|event| matches!(event, egui::Event::Ime(_)))
				&& bindings
					.chords(model::KeybindAction::SendMessage)
					.any(|chord| crate::keybinds::pressed_exact(input, chord))
		})
}

fn rail_button(
	ui: &mut egui::Ui,
	target: Filter,
	selected: Filter,
	icon: Option<&str>,
	label: &str,
	avatars: &mut Avatars,
	demo: bool,
) -> egui::Response {
	let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(40.0), egui::Sense::click());
	let colors = design::palette(ui);
	if target == selected || response.hovered() {
		ui.painter().rect_filled(rect, 10, colors.hover);
	}
	if target == selected {
		ui.painter().rect_filled(
			egui::Rect::from_min_size(rect.min - egui::vec2(7.0, -10.0), egui::vec2(3.0, 20.0)),
			2,
			colors.text_strong,
		);
	}
	command_icon(ui, rect.shrink(5.0), target, icon, avatars, demo, label);
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
	response.on_hover_text(label)
}

fn command_icon(
	ui: &mut egui::Ui,
	rect: egui::Rect,
	source: Filter,
	icon: Option<&str>,
	avatars: &mut Avatars,
	demo: bool,
	label: &str,
) {
	let colors = design::palette(ui);
	match source {
		Filter::All => {
			for y in 0..2 {
				for x in 0..2 {
					let size = rect.width() * 0.32;
					let min = rect.min
						+ rect.size() * 0.1
						+ egui::vec2(x as f32, y as f32) * rect.width() * 0.48;
					ui.painter().rect_filled(
						egui::Rect::from_min_size(min, egui::Vec2::splat(size)),
						2,
						colors.text,
					);
				}
			}
		}
		Filter::Builtins => {
			ui.painter().rect_filled(rect.shrink(2.0), 3, colors.text);
			ui.painter().line_segment(
				[
					rect.min + rect.size() * egui::vec2(0.65, 0.22),
					rect.min + rect.size() * egui::vec2(0.35, 0.78),
				],
				egui::Stroke::new(rect.width() * 0.14, colors.base),
			);
		}
		Filter::Application(id) => {
			if let Some(hash) = icon {
				let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
				avatars.show_icon(
					&mut child,
					Some(format!("application-icon-{id}-{hash}")),
					rect.width(),
					demo,
					label,
				);
			} else {
				icons::paint(
					ui.painter(),
					icons::Icon::GameController,
					rect.shrink(2.0),
					colors.text,
				);
			}
		}
	}
}

/// Calm status row for application commands still loading (no grey skeleton bars).
fn command_placeholders(ui: &mut egui::Ui, _flat: bool) {
	let (rect, _) =
		ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::hover());
	ui.painter().text(
		rect.center(),
		egui::Align2::CENTER_CENTER,
		crate::i18n::translate("slash-commands-list-loading-application-commands"),
		egui::FontId::proportional(13.0),
		design::palette(ui).muted,
	);
}

fn empty_row(ui: &mut egui::Ui) {
	let (rect, _) =
		ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::hover());
	ui.painter().text(
		rect.center(),
		egui::Align2::CENTER_CENTER,
		"No commands match",
		egui::FontId::proportional(14.0),
		design::palette(ui).muted,
	);
}

/// `icon` paints the source application beside the row; grouped lists carry it in the heading.
fn command_row(
	ui: &mut egui::Ui,
	item: &Pick,
	selected: bool,
	icon: Option<(&mut Avatars, bool)>,
) -> egui::Response {
	let colors = design::palette(ui);
	let (rect, response) =
		ui.allocate_exact_size(egui::vec2(ui.available_width(), ROW), egui::Sense::click());
	if !ui.is_rect_visible(rect) {
		return response;
	}
	if selected || response.hovered() {
		ui.painter().rect_filled(
			rect.shrink2(egui::vec2(0.0, 1.0)),
			6,
			if selected {
				colors.selected
			} else {
				colors.hover
			},
		);
	}
	let text_left = if icon.is_some() { 60.0 } else { 12.0 };
	if let Some((avatars, demo)) = icon {
		let icon_rect = egui::Rect::from_min_size(
			rect.min + egui::vec2(12.0, (ROW - 36.0) * 0.5),
			egui::Vec2::splat(36.0),
		);
		command_icon(
			ui,
			icon_rect,
			item.application_id
				.map_or(Filter::Builtins, Filter::Application),
			item.icon.as_deref(),
			avatars,
			demo,
			&item.application,
		);
	}
	let source_width = (rect.width() * 0.26).min(160.0);
	let label_width = (rect.width() - text_left - source_width - 16.0).max(32.0);
	let mut name = egui::text::LayoutJob::simple_singleline(
		format!("/{}", item.name),
		egui::FontId::new(15.0, design::semibold_family(ui.ctx())),
		colors.text_strong,
	);
	name.wrap = egui::text::TextWrapping {
		max_width: label_width,
		max_rows: 1,
		break_anywhere: true,
		..Default::default()
	};
	let mut description = egui::text::LayoutJob::simple_singleline(
		item.description.clone(),
		egui::FontId::proportional(13.0),
		colors.muted,
	);
	description.wrap = egui::text::TextWrapping {
		max_width: label_width,
		max_rows: 1,
		break_anywhere: true,
		..Default::default()
	};
	ui.painter().galley(
		rect.min + egui::vec2(text_left, 9.0),
		ui.fonts_mut(|f| f.layout_job(name)),
		colors.text_strong,
	);
	ui.painter().galley(
		rect.min + egui::vec2(text_left, 30.0),
		ui.fonts_mut(|f| f.layout_job(description)),
		colors.muted,
	);
	let mut source = ui.new_child(
		egui::UiBuilder::new()
			.max_rect(egui::Rect::from_min_max(
				egui::pos2(rect.right() - source_width, rect.top()),
				rect.max - egui::vec2(12.0, 0.0),
			))
			.layout(egui::Layout::right_to_left(egui::Align::Center)),
	);
	source.add(
		egui::Label::new(
			egui::RichText::new(&item.application)
				.size(13.0)
				.color(colors.muted),
		)
		.truncate(),
	);
	response.widget_info(|| {
		egui::WidgetInfo::labeled(
			egui::Role::Button,
			true,
			format!(
				"/{} · {} · {}",
				item.name, item.description, item.application
			),
		)
	});
	let tooltip = slash_builtin::ALL
		.iter()
		.find(|entry| item.id.is_none() && entry.name == item.name)
		.map_or_else(
			|| item.description.clone(),
			|entry| format!("{}\n{}", item.description, entry.usage),
		);
	response.on_hover_text(tooltip)
}

fn value_text(value: &Value) -> String {
	match value {
		Value::String(value) => value.clone(),
		Value::Integer(value) => value.to_string(),
		Value::Number(value) => value.to_string(),
		Value::Boolean(value) => value.to_string(),
	}
}

/// Options picked from a fixed list instead of typed.
fn is_select(option: &CommandOption) -> bool {
	!option.choices.is_empty() || option.kind == 5
}

/// What a closed choice control shows for `value`.
fn select_text(option: &CommandOption, value: &str) -> String {
	if value.is_empty() {
		return crate::i18n::translate("slash-commands-argument-choose");
	}
	if option.kind == 5 {
		return crate::i18n::translate(if value == "true" {
			"slash-commands-argument-true"
		} else {
			"slash-commands-argument-false"
		});
	}
	option
		.choices
		.iter()
		.find(|choice| value_text(&choice.value) == value)
		.map_or_else(|| value.to_owned(), |choice| choice.name.clone())
}

#[allow(clippy::too_many_arguments)]
fn argument(
	ui: &mut egui::Ui,
	option: &CommandOption,
	value: &mut String,
	attached_name: Option<&str>,
	(file_pick, file_clear): (&mut bool, &mut bool),
	state: &State,
	channel: Id,
	id: egui::Id,
) -> egui::Response {
	if is_select(option) {
		let before = value.clone();
		let color = if value.is_empty() {
			design::palette(ui).muted
		} else {
			design::palette(ui).text_strong
		};
		let text = egui::RichText::new(select_text(option, value))
			.font(egui::FontId::proportional(14.0))
			.color(color);
		let response = design::Select::from_id_salt(id)
			.inline(id, CHIP)
			.width(ui.available_width())
			.selected_text(text)
			.show_ui(ui, |ui| {
				ui.selectable_value(
					value,
					String::new(),
					crate::i18n::translate("slash-commands-argument-not-set"),
				);
				if option.kind == 5 {
					ui.selectable_value(
						value,
						"true".into(),
						crate::i18n::translate("slash-commands-argument-true"),
					);
					ui.selectable_value(
						value,
						"false".into(),
						crate::i18n::translate("slash-commands-argument-false"),
					);
				}
				for choice in &option.choices {
					ui.selectable_value(value, value_text(&choice.value), &choice.name);
				}
			})
			.response;
		// The closing list drops focus; keep it here so Enter and Tab still work.
		if response.clicked() || *value != before {
			response.request_focus();
		}
		response
	} else if matches!(option.kind, 6..=9) {
		ui.horizontal(|ui| {
			let response = ui.add(
				egui::TextEdit::singleline(value)
					.align(egui::Align2::LEFT_CENTER)
					.id(id)
					.frame(egui::Frame::NONE)
					.hint_text(crate::i18n::translate(
						"slash-commands-argument-id-or-choose",
					))
					.char_limit(22)
					.desired_width((ui.available_width() - 25.0).max(24.0)),
			);
			ui.menu_button("▾", |ui| {
				egui::ScrollArea::vertical()
					.max_height(180.0)
					.show(ui, |ui| {
						if matches!(option.kind, 6 | 9) {
							for user in mentions::known_users(state, channel) {
								if ui.button(format!("@{}", user.name)).clicked() {
									*value = user.id.to_string();
									ui.close();
								}
							}
						}
						if matches!(option.kind, 8 | 9) {
							for role in mentions::known_roles(state, channel) {
								if ui.button(format!("@{}", role.name)).clicked() {
									*value = role.id.to_string();
									ui.close();
								}
							}
						}
						if option.kind == 7 {
							let guild = state.channel(channel).and_then(|channel| channel.guild);
							for target in state
								.channels
								.iter()
								.filter(|target| {
									target.guild == guild
										&& state.can_view(target.id) && (option
										.channel_types
										.is_empty() || option
										.channel_types
										.contains(&target.kind))
								})
								.take(256)
							{
								if ui.button(format!("#{}", target.name)).clicked() {
									*value = target.id.to_string();
									ui.close();
								}
							}
						}
					});
			});
			response
		})
		.inner
	} else if option.kind == 11 {
		let colors = design::palette(ui);
		ui.horizontal(|ui| {
			ui.spacing_mut().item_spacing.x = 4.0;
			if let Some(filename) = attached_name {
				let pick = ui
					.add(
						egui::Button::new((
							egui::Atom::paint(egui::Vec2::splat(14.0), move |ui, args| {
								icons::paint(
									ui.painter(),
									icons::Icon::File,
									args.rect,
									colors.accent,
								);
							}),
							design::medium(ui, filename, 13.0).color(colors.text_strong),
						))
						.frame(false)
						.truncate()
						.min_size(egui::vec2((ui.available_width() - 24.0).max(40.0), 24.0)),
					)
					.on_hover_text(filename);
				if pick.clicked() {
					*file_pick = true;
				}
				if icons::button(
					ui,
					icons::Icon::Close,
					18.0,
					&crate::i18n::translate("slash-commands-argument-remove-file"),
				)
				.clicked()
				{
					*file_clear = true;
				}
				pick
			} else {
				let label = crate::i18n::translate("slash-commands-argument-pick-file");
				let pick = ui
					.add(
						egui::Button::new((
							egui::Atom::paint(egui::Vec2::splat(14.0), move |ui, args| {
								icons::paint(
									ui.painter(),
									icons::Icon::Attach,
									args.rect,
									colors.muted,
								);
							}),
							design::medium(ui, &label, 13.0).color(colors.text),
						))
						.frame(false)
						.min_size(egui::vec2(ui.available_width().max(48.0), 24.0)),
					)
					.on_hover_text(&option.description);
				if pick.clicked() {
					*file_pick = true;
				}
				pick
			}
		})
		.inner
	} else {
		ui.add(
			egui::TextEdit::singleline(value)
				.align(egui::Align2::LEFT_CENTER)
				.id(id)
				.frame(egui::Frame::NONE)
				.font(egui::FontId::proportional(14.0))
				.text_color(design::palette(ui).text_strong)
				.char_limit(usize::from(option.max_length.unwrap_or(6000)).min(6000))
				.desired_width(ui.available_width()),
		)
	}
}

impl crate::MessagingUi {
	#[cfg(feature = "demo")]
	pub fn preview_slash_command_options(&mut self, state: &mut State) {
		if !state.demo || self.slash_commands.active.is_some() {
			return;
		}
		let Some(channel) = state.selected else {
			return;
		};
		let Some(draft) = state.drafts.get(&channel) else {
			return;
		};
		self.slash_commands.refresh(state, channel, draft, true);
		let Some(name) = draft.strip_prefix('/') else {
			return;
		};
		let Some(pick) = self
			.slash_commands
			.items
			.iter()
			.find(|pick| pick.id.is_some() && pick.name == name.trim_end())
			.cloned()
		else {
			return;
		};
		let remaining = client_core::MAX_DRAFT_BYTES.saturating_sub(state.draft_bytes());
		self.slash_commands
			.accept(pick, state.drafts.get_mut(&channel).unwrap(), remaining);
		self.preview_slash_commands();
	}
	pub(super) fn send_application_command(
		&mut self,
		state: &mut State,
		channel: Id,
		commands: &mut Vec<Command>,
	) -> bool {
		let Some(active) = self.slash_commands.active.as_ref() else {
			let Some(draft) = state
				.drafts
				.get(&channel)
				.filter(|draft| draft.starts_with('/'))
			else {
				return false;
			};
			if slash_builtin::parse(draft).is_some() {
				return false;
			}
			let name = draft[1..].split_whitespace().next().unwrap_or("");
			let mut matching = state
				.application_commands
				.commands
				.iter()
				.filter(|command| command.name == name)
				.peekable();
			if matching.peek().is_some()
				&& !matching.any(|command| state.can_use_application_command(channel, command))
			{
				state.status = NO_PERMISSION;
				self.slash_commands.error = Some(NO_PERMISSION);
				return true;
			}
			if state.application_commands.loading
				|| self.slash_commands.visible()
				|| state
					.application_commands
					.commands
					.iter()
					.any(|command| command.name == name)
			{
				state.status = "Choose a command from the list before running it.";
				self.slash_commands.dismissed = false;
				return true;
			}
			return false;
		};
		match state.prepare_application_command(active.id, &active.path, &active.values) {
			Ok(command) => {
				let last_submitted = match &command {
					Command::Interaction(request) => Some(SubmittedDraft {
						channel,
						generation: state.generation,
						nonce: request.nonce.clone(),
						active: active.clone(),
					}),
					_ => None,
				};
				commands.push(command);
				self.clear_draft(state, channel);
				self.slash_commands = Menu {
					channel: Some(channel),
					generation: state.generation,
					last_submitted,
					clear_autocomplete: true,
					..Default::default()
				};
			}
			Err(error) => {
				self.slash_commands.error = Some(error);
				state.status = error;
			}
		}
		true
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn slash_picker_selects_before_sending_and_preserves_failed_fields() {
		for (width, theme) in [(1000.0, egui::Theme::Dark), (390.0, egui::Theme::Light)] {
			let ctx = egui::Context::default();
			design::apply(&ctx);
			ctx.set_theme(theme);
			let mut state = test_support::demo_state();
			let channel = state.selected.unwrap();
			let mut view = crate::MessagingUi::default();
			state.drafts.insert(channel, "/shr".into());
			let frame = |view: &mut crate::MessagingUi,
			             state: &mut State,
			             key: Option<(egui::Key, bool)>| {
				let mut commands = Vec::new();
				let output = ctx.run_ui(
					egui::RawInput {
						screen_rect: Some(egui::Rect::from_min_size(
							egui::Pos2::ZERO,
							egui::vec2(width, 720.0),
						)),
						events: key
							.map(|(key, repeat)| egui::Event::Key {
								key,
								physical_key: None,
								pressed: true,
								repeat,
								modifiers: egui::Modifiers::NONE,
							})
							.into_iter()
							.collect(),
						..Default::default()
					},
					|ui| {
						ui.add_space(610.0);
						let editor = view.slash_commands.active.as_ref().map_or_else(
							|| ui.make_persistent_id("message-input"),
							|active| {
								state
									.application_commands
									.commands
									.iter()
									.find(|command| command.id == active.id)
									.and_then(|command| command.options_at(&active.path).ok())
									.and_then(|options| options.first())
									.map_or_else(
										|| egui::Id::unique(("slash-command", channel, active.id)),
										|option| {
											egui::Id::unique((
												"slash-argument",
												channel,
												active.id,
												&option.name,
											))
										},
									)
							},
						);
						ctx.memory_mut(|memory| memory.request_focus(editor));
						view.composer(ui, state, channel, &ctx, &mut commands);
					},
				);
				output.drop_without_applying_deltas();
				ctx.input_mut(|input| input.keys_down.clear());
				commands
			};
			for _ in 0..3 {
				frame(&mut view, &mut state, None);
			}
			let rect = view.slash_commands.rect.unwrap();
			assert!(
				rect.width() <= width
					&& rect.height() <= 420.0
					&& rect.left() >= 0.0
					&& rect.right() <= width + 1.0,
				"bounded popup: {rect:?}"
			);
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
			assert_eq!(state.drafts[&channel], "/shrug ");
			let commands = frame(&mut view, &mut state, Some((egui::Key::Enter, false)));
			assert!(
				matches!(commands.as_slice(), [Command::Send { content, .. }] if !content.starts_with('/'))
			);
			state.auth = client_core::auth::AuthState::Authenticated;
			state.gateway_connected = true;
			let mut permissions = test_support::permission_snapshot(&state);
			for guild in &mut permissions.guilds {
				for role in guild.roles.iter_mut().flatten() {
					role.bits |= model::permissions::USE_APPLICATION_COMMANDS;
					role.bits &= !model::permissions::SEND_MESSAGES;
				}
			}
			state.permissions.replace(permissions).unwrap();
			assert!(!state.can_compose(channel));
			assert!(!state.can_request_application_commands(channel));
			for source in [
				"/ask",
				"/msg @user hi",
				"/gif cats",
				"/sticker cats",
				"/shrug hello",
			] {
				state.drafts.insert(channel, source.into());
				assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
				assert_eq!(state.drafts[&channel], source);
				assert!(!view.slash_commands.visible());
			}
			let mut permissions = test_support::permission_snapshot(&state);
			for guild in &mut permissions.guilds {
				for role in guild.roles.iter_mut().flatten() {
					role.bits |= model::permissions::USE_APPLICATION_COMMANDS
						| model::permissions::SEND_MESSAGES;
				}
			}
			state.permissions.replace(permissions).unwrap();
			assert!(state.can_request_application_commands(channel));
			let app = model::application_commands::Command {
				id: Id(987),
				version: Id(1),
				application_id: Id(986),
				guild_id: None,
				kind: 1,
				name: "ask".into(),
				name_default: None,
				description: "Ask the synthetic app".into(),
				description_default: None,
				options: vec![CommandOption {
					kind: 3,
					name: "a_long_required_option_name".into(),
					description: "Enter a question".into(),
					required: true,
					..Default::default()
				}],
				contexts: None,
				integration_types: None,
				raw: String::new(),
				application_name: "Synthetic app".into(),
				application_icon: None,
				default_member_permissions: None,
				permissions: Default::default(),
				application_permissions: Default::default(),
				user_installed: false,
			};
			let Some(Command::ApplicationCommands { request, .. }) =
				state.request_application_commands(channel, true)
			else {
				panic!("catalog request");
			};
			let mut denied = app.clone();
			denied.id = Id(988);
			denied.application_id = Id(989);
			denied.name = "restricted".into();
			denied.permissions.user = Some(false);
			state.apply_application_commands(channel, request, Ok(vec![app, denied]));
			state.drafts.insert(channel, "/".into());
			for _ in 0..3 {
				frame(&mut view, &mut state, None);
			}
			assert_eq!(
				view.slash_commands
					.items
					.iter()
					.filter(|item| item.application_id.is_some())
					.map(|item| item.name.as_str())
					.collect::<Vec<_>>(),
				vec!["ask"],
				"hide denied apps"
			);
			assert_eq!(
				view.slash_commands
					.applications
					.iter()
					.copied()
					.collect::<Vec<_>>(),
				vec![Id(986)]
			);
			state.drafts.insert(channel, "/restricted".into());
			frame(&mut view, &mut state, None);
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
			assert_eq!(state.drafts[&channel], "/restricted");
			assert_eq!(state.status, NO_PERMISSION);
			assert!(!view.emoji_picker.is_open());
			state.drafts.insert(channel, "/ask".into());
			for _ in 0..3 {
				frame(&mut view, &mut state, None);
			}
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
			assert_eq!(state.drafts[&channel], "/ask ");
			assert!(view.slash_commands.active.is_some());
			assert!(
				view.slash_commands.can_submit(&state, channel),
				"message and application permissions enable the normal Send action"
			);
			ctx.run_ui(
				egui::RawInput {
					events: vec![egui::Event::Key {
						key: egui::Key::Enter,
						physical_key: None,
						pressed: true,
						repeat: false,
						modifiers: egui::Modifiers::NONE,
					}],
					..Default::default()
				},
				|_| {
					assert!(view.slash_commands.keys(&ctx, &state).is_none());
					assert!(!view.slash_commands.run, "field controls must retain Enter");
					assert!(ctx.input(|input| input.key_pressed(egui::Key::Enter)));
				},
			)
			.drop_without_applying_deltas();
			ctx.input_mut(|input| input.keys_down.clear());
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, true))).is_empty());
			assert!(
				!state.interactions.busy(),
				"holding Enter must not execute a selection"
			);
			let rect = view.slash_commands.rect.unwrap();
			assert!(
				rect.right() <= width + 1.0 && rect.height() <= 90.0,
				"compact contextual help: {rect:?}"
			);
			let inline = view.slash_commands.argument_rect.unwrap();
			assert!(inline.width() <= width && inline.height() <= 112.0);
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
			assert!(
				view.slash_commands.error.is_some(),
				"required blank input is rejected"
			);
			view.slash_commands.active.as_mut().unwrap().values[0].1 = "Hello".into();
			state.application_commands.commands[0].permissions.user = Some(false);
			state.application_commands.request += 1;
			frame(&mut view, &mut state, None);
			assert!(view.slash_commands.items.is_empty());
			assert!(view.slash_commands.applications.is_empty());
			assert!(!view.slash_commands.can_submit(&state, channel));
			assert!(frame(&mut view, &mut state, Some((egui::Key::Enter, false))).is_empty());
			assert_eq!(Some(state.status), view.slash_commands.error);
			assert_eq!(state.drafts[&channel], "/ask ");
			assert_eq!(
				view.slash_commands.active.as_ref().unwrap().values[0].1,
				"Hello"
			);
			view.slash_commands.suspend(&state, channel);
			assert!(!view.slash_commands.visible());
			assert_eq!(
				view.slash_commands.active.as_ref().unwrap().values[0].1,
				"Hello"
			);
			state.application_commands.commands[0].permissions.user = Some(true);
			state.application_commands.request += 1;
			frame(&mut view, &mut state, None);
			assert!(
				view.slash_commands
					.items
					.iter()
					.any(|item| item.id == Some(Id(987)))
			);
			assert!(view.slash_commands.applications.contains(&Id(986)));
			let commands = frame(&mut view, &mut state, Some((egui::Key::Enter, false)));
			assert!(matches!(commands.as_slice(), [Command::Interaction(_)]));
			assert!(
				view.slash_commands.active.is_none(),
				"a sent command leaves no sticky status behind"
			);
			assert!(state.drafts.get(&channel).is_none_or(String::is_empty));
			state.drafts.insert(channel, "/unknown".into());
			state.application_commands.loading = true;
			let mut commands = Vec::new();
			assert!(view.send_application_command(&mut state, channel, &mut commands));
			assert!(commands.is_empty());
			assert_eq!(state.drafts[&channel], "/unknown");
			view.slash_commands.active = Some(Active {
				id: Id(999),
				path: Vec::new(),
				values: vec![("text".into(), "keep me".into())],
				name: "missing".into(),
			});
			assert!(view.send_application_command(&mut state, channel, &mut commands));
			assert_eq!(
				view.slash_commands.active.as_ref().unwrap().values[0].1,
				"keep me"
			);
			state.application_commands.loading = false;
			state.interactions = Default::default();
			state.application_commands.commands[0].options = (0..25)
				.map(|index| CommandOption {
					kind: 3,
					name: format!("option_{index}"),
					description: "Synthetic argument".into(),
					..Default::default()
				})
				.collect();
			state.drafts.insert(channel, "/ask ".into());
			view.slash_commands.active = Some(Active {
				id: Id(987),
				name: "ask".into(),
				path: vec![],
				values: vec![],
			});
			for _ in 0..3 {
				frame(&mut view, &mut state, None);
			}
			let inline = view.slash_commands.argument_rect.unwrap();
			assert!(
				inline.width() <= width && (100.0..=112.0).contains(&inline.height()),
				"25 options stay inside the composer: {inline:?}"
			);
			state.application_commands.commands[0].options.clear();
			view.slash_commands.focus_argument = true;
			frame(&mut view, &mut state, None);
			assert!(view.slash_commands.can_submit(&state, channel));
			assert!(
				matches!(
					frame(&mut view, &mut state, Some((egui::Key::Enter, false))).as_slice(),
					[Command::Interaction(_)]
				),
				"a command without options accepts Send from its focused token"
			);
			view.slash_commands.suspend(&state, Id(9999));
			assert!(view.slash_commands.active.is_none());
		}
	}

	#[test]
	fn rail_filter_does_not_hide_flat_search_and_resets_when_leaving_slash() {
		let mut state = test_support::demo_state();
		state.auth = client_core::auth::AuthState::Authenticated;
		state.gateway_connected = true;
		let channel = state.selected.unwrap();
		let mut permissions = test_support::permission_snapshot(&state);
		for guild in &mut permissions.guilds {
			for role in guild.roles.iter_mut().flatten() {
				role.bits |= model::permissions::USE_APPLICATION_COMMANDS
					| model::permissions::SEND_MESSAGES;
			}
		}
		state.permissions.replace(permissions).unwrap();
		state
			.application_commands
			.commands
			.push(model::application_commands::Command {
				id: Id(987),
				version: Id(1),
				application_id: Id(986),
				guild_id: None,
				kind: 1,
				name: "ask".into(),
				name_default: None,
				description: "Ask a synthetic question".into(),
				description_default: None,
				options: Vec::new(),
				contexts: None,
				integration_types: None,
				raw: String::new(),
				application_name: "SynthBot".into(),
				application_icon: None,
				default_member_permissions: None,
				permissions: Default::default(),
				application_permissions: Default::default(),
				user_installed: false,
			});

		let mut ui = Menu::default();
		ui.refresh(&state, channel, "/", true);
		ui.filter = Filter::Builtins;
		ui.rebuild(&state);
		assert!(
			ui.items.iter().all(|item| item.id.is_none()),
			"bare slash with Builtins filter only lists built-ins"
		);

		// Typing a query enters flat search mode (rail hidden) and must search across all apps.
		ui.refresh(&state, channel, "/ask", true);
		assert!(
			ui.items.iter().any(|item| item.id == Some(Id(987))),
			"flat query must not be silently blocked by the hidden rail filter"
		);

		// Clearing the slash draft resets the rail filter back to All.
		ui.refresh(&state, channel, "", true);
		assert!(ui.filter == Filter::All);
	}

	#[test]
	fn auto_retry_on_open_draft_recovery_attachments_and_autocomplete_flow() {
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut state = test_support::demo_state();
		state.auth = client_core::auth::AuthState::Authenticated;
		state.gateway_connected = true;
		state.freshness = model::Freshness::Fresh;
		let channel = state.selected.unwrap();
		let mut permissions = test_support::permission_snapshot(&state);
		for guild in &mut permissions.guilds {
			for role in guild.roles.iter_mut().flatten() {
				role.bits |= model::permissions::USE_APPLICATION_COMMANDS
					| model::permissions::SEND_MESSAGES;
			}
		}
		state.permissions.replace(permissions).unwrap();

		// 1. Opening `/` auto-retries once when catalog had an error, without spinning while open.
		let Some(Command::ApplicationCommands { request, .. }) =
			state.request_application_commands(channel, true)
		else {
			panic!("catalog request");
		};
		state.apply_application_commands(
			channel,
			request,
			Err(client_core::auth::Failure::Protocol),
		);
		assert!(state.application_commands.error.is_some());
		let mut menu = Menu::default();
		menu.refresh(&state, channel, "/", true);
		assert!(
			std::mem::take(&mut menu.retry),
			"opening `/` retries a previously failed catalog"
		);
		menu.refresh(&state, channel, "/a", true);
		assert!(
			!menu.retry,
			"staying inside `/` must not spin-retry every frame"
		);

		// 2. Load command with autocomplete + required attachment option (`kind == 11`).
		let cmd = model::application_commands::Command {
			id: Id(990),
			version: Id(1),
			application_id: Id(986),
			guild_id: None,
			kind: 1,
			name: "upload".into(),
			name_default: None,
			description: "Upload with city tag".into(),
			description_default: None,
			options: vec![
				CommandOption {
					kind: 3,
					name: "city".into(),
					description: "City".into(),
					required: true,
					autocomplete: true,
					..Default::default()
				},
				CommandOption {
					kind: 11,
					name: "file".into(),
					description: "Attachment".into(),
					required: true,
					..Default::default()
				},
			],
			contexts: None,
			integration_types: None,
			raw: String::new(),
			application_name: "SynthBot".into(),
			application_icon: None,
			default_member_permissions: None,
			permissions: Default::default(),
			application_permissions: Default::default(),
			user_installed: false,
		};
		let Some(Command::ApplicationCommands { request, .. }) =
			state.request_application_commands(channel, true)
		else {
			panic!("refresh catalog");
		};
		state.apply_application_commands(channel, request, Ok(vec![cmd]));

		let mut view = crate::MessagingUi::default();
		view.slash_commands.refresh(&state, channel, "/", true);
		state.drafts.insert(channel, "/upload ".into());
		view.slash_commands.active = Some(Active {
			id: Id(990),
			path: Vec::new(),
			values: vec![("city".into(), "Pr".into()), ("file".into(), String::new())],
			name: "upload".into(),
		});
		assert!(
			view.slash_commands.can_submit(&state, channel),
			"required kind == 11 attachment options are no longer blocked"
		);
		view.set_interaction_files("file", vec![(0, "diagram.png".into())]);
		assert_eq!(
			view.slash_commands
				.active
				.as_ref()
				.unwrap()
				.values
				.iter()
				.find(|(k, _)| k == "file")
				.map(|(_, v)| v.as_str()),
			Some("0")
		);

		// 3. Dynamic autocomplete: 300ms debounce triggers request, response renders and accepts Enter.
		let run_at = |view: &mut crate::MessagingUi,
		              state: &mut State,
		              time: f64,
		              key: Option<egui::Key>| {
			let mut commands = Vec::new();
			let output = ctx.run_ui(
				egui::RawInput {
					time: Some(time),
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(960.0, 720.0),
					)),
					events: key
						.map(|key| egui::Event::Key {
							key,
							physical_key: None,
							pressed: true,
							repeat: false,
							modifiers: egui::Modifiers::NONE,
						})
						.into_iter()
						.collect(),
					..Default::default()
				},
				|ui| {
					ui.add_space(600.0);
					let focus_id = egui::Id::unique(("slash-argument", channel, Id(990), "city"));
					ctx.memory_mut(|m| m.request_focus(focus_id));
					view.composer(ui, state, channel, &ctx, &mut commands);
				},
			);
			output.drop_without_applying_deltas();
			ctx.input_mut(|i| i.keys_down.clear());
			commands
		};
		assert!(run_at(&mut view, &mut state, 1.0, None).is_empty());
		assert!(run_at(&mut view, &mut state, 1.15, None).is_empty());
		let cmds = run_at(&mut view, &mut state, 1.35, None);
		let [Command::ApplicationCommandAutocomplete(ac_req)] = cmds.as_slice() else {
			panic!(
				"expected debounced autocomplete command, got {}",
				cmds.len()
			);
		};
		let ac_nonce = ac_req.nonce.clone();
		state.apply_application_command_autocomplete_response(
			&ac_nonce,
			vec![
				model::application_commands::Choice {
					name: "Prague, CZ".into(),
					value: Value::String("Prague".into()),
				},
				model::application_commands::Choice {
					name: "Providence, US".into(),
					value: Value::String("Providence".into()),
				},
			],
		);
		// Render once with choices visible, then Down + Enter selects "Providence".
		let _ = run_at(&mut view, &mut state, 1.4, None);
		let _ = run_at(&mut view, &mut state, 1.45, Some(egui::Key::ArrowDown));
		let _ = run_at(&mut view, &mut state, 1.5, Some(egui::Key::Enter));
		assert_eq!(
			view.slash_commands
				.active
				.as_ref()
				.unwrap()
				.values
				.iter()
				.find(|(k, _)| k == "city")
				.map(|(_, v)| v.as_str()),
			Some("Providence")
		);

		// 4. Submit with attachment, simulate failure, verify Restore recovers draft & clears stale file index.
		let mut commands = Vec::new();
		assert!(view.send_application_command(&mut state, channel, &mut commands));
		let [Command::Interaction(req)] = commands.as_slice() else {
			panic!("expected Command::Interaction");
		};
		let client_core::interactions::Data::ApplicationCommand { invocation } = &req.data else {
			panic!("expected ApplicationCommand data");
		};
		assert!(invocation.has_attachments());
		assert_eq!(invocation.attachment_indices(), vec![0]);
		let nonce = req.nonce.clone();
		state
			.apply_interaction(client_core::interactions::Event::Failed {
				nonce: Some(nonce),
				id: None,
			})
			.unwrap();
		assert!(state.interactions.error.is_some());
		view.slash_commands.sync_submitted(&state, channel);
		assert!(view.slash_commands.can_restore_submitted(&state, channel));
		assert!(view.slash_commands.restore_submitted(&mut state, channel));
		assert!(state.interactions.error.is_none());
		let restored = view.slash_commands.active.as_ref().unwrap();
		assert_eq!(
			restored
				.values
				.iter()
				.find(|(k, _)| k == "city")
				.map(|(_, v)| v.as_str()),
			Some("Providence")
		);
		assert_eq!(
			restored
				.values
				.iter()
				.find(|(k, _)| k == "file")
				.map(|(_, v)| v.as_str()),
			Some(""),
			"stale attachment indices clear on restore so user can re-pick"
		);
	}

	#[test]
	fn choice_control_picks_by_mouse_then_sends_with_enter() {
		let ctx = egui::Context::default();
		design::apply(&ctx);
		let mut state = test_support::demo_state();
		state.auth = client_core::auth::AuthState::Authenticated;
		state.gateway_connected = true;
		state.freshness = model::Freshness::Fresh;
		let channel = state.selected.unwrap();
		let mut permissions = test_support::permission_snapshot(&state);
		for guild in &mut permissions.guilds {
			for role in guild.roles.iter_mut().flatten() {
				role.bits |= model::permissions::USE_APPLICATION_COMMANDS
					| model::permissions::SEND_MESSAGES;
			}
		}
		state.permissions.replace(permissions).unwrap();
		let Some(Command::ApplicationCommands { request, .. }) =
			state.request_application_commands(channel, true)
		else {
			panic!("catalog request");
		};
		let option = |kind, name: &str| CommandOption {
			kind,
			name: name.into(),
			description: "Synthetic argument".into(),
			..Default::default()
		};
		let command = model::application_commands::Command {
			id: Id(990),
			version: Id(1),
			application_id: Id(986),
			guild_id: None,
			kind: 1,
			name: "download".into(),
			name_default: None,
			description: "Synthetic download".into(),
			description_default: None,
			options: vec![option(3, "url"), option(5, "verbose")],
			contexts: None,
			integration_types: None,
			raw: String::new(),
			application_name: "SynthBot".into(),
			application_icon: None,
			default_member_permissions: None,
			permissions: Default::default(),
			application_permissions: Default::default(),
			user_installed: false,
		};
		state.apply_application_commands(channel, request, Ok(vec![command]));
		state.drafts.insert(channel, "/download ".into());
		let mut view = crate::MessagingUi::default();
		view.slash_commands
			.refresh(&state, channel, "/download ", true);
		view.slash_commands.active = Some(Active {
			id: Id(990),
			path: Vec::new(),
			values: Vec::new(),
			name: "download".into(),
		});
		view.slash_commands.focus_argument = true;
		let mut time = 0.0;
		let mut frame = |view: &mut crate::MessagingUi, state: &mut State, events| {
			let mut commands = Vec::new();
			time += 0.1;
			ctx.run_ui(
				egui::RawInput {
					time: Some(time),
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(960.0, 720.0),
					)),
					events,
					..Default::default()
				},
				|ui| {
					ui.add_space(600.0);
					view.composer(ui, state, channel, &ctx, &mut commands);
				},
			)
			.drop_without_applying_deltas();
			commands
		};
		let button = |pos, pressed| egui::Event::PointerButton {
			pos,
			button: egui::PointerButton::Primary,
			pressed,
			modifiers: egui::Modifiers::NONE,
		};
		for _ in 0..3 {
			frame(&mut view, &mut state, vec![]);
		}
		let id = egui::Id::unique(("slash-argument", channel, Id(990), "verbose"));
		let field = ctx.read_response(id).expect("choice control");
		let at = field.rect.center();
		for _ in 0..2 {
			frame(&mut view, &mut state, vec![egui::Event::PointerMoved(at)]);
		}
		assert_eq!(
			view.slash_commands.focused_option, 0,
			"hovering a chip must not replace the argument being typed"
		);
		frame(&mut view, &mut state, vec![button(at, true)]);
		frame(&mut view, &mut state, vec![button(at, false)]);
		for _ in 0..3 {
			frame(&mut view, &mut state, vec![]);
		}
		let popup = ctx
			.memory(|memory| memory.area_rect(egui::Popup::default_response_id(&field)))
			.expect("open choices");
		let last = egui::pos2(popup.center().x, popup.bottom() - 20.0);
		frame(&mut view, &mut state, vec![egui::Event::PointerMoved(last)]);
		frame(&mut view, &mut state, vec![button(last, true)]);
		frame(&mut view, &mut state, vec![button(last, false)]);
		frame(&mut view, &mut state, vec![]);
		let values = &view.slash_commands.active.as_ref().unwrap().values;
		assert_eq!(values[1], ("verbose".into(), "false".into()));
		let commands = frame(
			&mut view,
			&mut state,
			vec![egui::Event::Key {
				key: egui::Key::Enter,
				physical_key: None,
				pressed: true,
				repeat: false,
				modifiers: egui::Modifiers::NONE,
			}],
		);
		assert!(matches!(commands.as_slice(), [Command::Interaction(_)]));
	}
}
