//! Browse Channels: Discord's opt-in channel list, one checkbox per channel and category.
use crate::{design, dialog, icons};
use client_core::{Command, State, channel_list::Change};
use egui::RichText;
use model::{Channel, Id};

use std::collections::HashMap;

struct CachedGroups {
	guild: Id,
	revision: u64,
	query: String,
	groups: Vec<(Option<Id>, Vec<Id>)>,
}

#[derive(Default)]
pub(crate) struct ChannelBrowser {
	guild: Option<Id>,
	generation: u64,
	query: String,
	cache: Option<CachedGroups>,
}

impl ChannelBrowser {
	pub fn open(&mut self, state: &State, guild: Id) {
		self.guild = Some(guild);
		self.generation = state.generation;
		self.query.clear();
		self.cache = None;
	}

	pub fn show(
		&mut self,
		ctx: &egui::Context,
		state: &mut State,
		active: Option<Id>,
		commands: &mut Vec<Command>,
	) {
		let Some(guild) = self.guild else { return };
		if self.generation != state.generation
			|| active != Some(guild)
			|| state.guild(guild).is_none()
		{
			*self = Self::default();
			return;
		}
		let mut change = None;
		let response = dialog::Dialog::new(
			"browse-channels",
			crate::i18n::translate("channel-browser-title"),
		)
		.subtitle(crate::i18n::translate("channel-browser-subtitle"))
		.icon(icons::Icon::Hash)
		.width(520.0)
		.show(ctx, |body| {
			let enabled = state.can_change_channel_list(guild);
			body.content(|ui| {
				let show_all = state.channel_list_opt_in(guild) != Some(true);
				let mut toggled = show_all;
				ui.add_enabled_ui(enabled, |ui| {
					if crate::channel::menu::toggle_row(
						ui,
						"channel-browser-show-all-channels",
						&mut toggled,
					)
					.changed()
					{
						change = Some(Change::ShowAll(toggled));
					}
				});
				ui.horizontal(|ui| {
					let clear_pad = if self.query.is_empty() { 0.0 } else { 30.0 };
					ui.add(
						egui::TextEdit::singleline(&mut self.query)
							.char_limit(100)
							.hint_text(crate::i18n::translate("channel-browser-search"))
							.desired_width((ui.available_width() - clear_pad).max(120.0)),
					);
					if let Some((end, _)) = self.query.char_indices().nth(100) {
						self.query.truncate(end);
					}
					if !self.query.is_empty()
						&& icons::button(
							ui,
							icons::Icon::Close,
							22.0,
							&crate::i18n::translate("friends-search-clear-search"),
						)
						.clicked()
					{
						self.query.clear();
					}
				});
				if let Some(status) = state.channel_list_status(guild) {
					ui.small(crate::i18n::translate_if_key(status));
				} else if !enabled {
					ui.small(crate::i18n::translate(if state.channel_list_pending() {
						"channel-browser-saving"
					} else {
						"channel-browser-unavailable"
					}));
				}
			});
			let revision = state.channel_list_revision();
			let cached = self.cache.as_ref().is_some_and(|cache| {
				cache.guild == guild && cache.revision == revision && cache.query == self.query
			});
			if !cached {
				self.cache = Some(CachedGroups {
					guild,
					revision,
					query: self.query.clone(),
					groups: groups(state, guild, &self.query),
				});
			}
			body.scroll(220.0, |ui| {
				ui.add_enabled_ui(enabled, |ui| {
					let Some(cache) = self.cache.as_ref() else {
						return;
					};
					if cache.groups.is_empty() {
						design::empty_state(
							ui,
							icons::Icon::Search,
							if self.query.trim().is_empty() {
								"No channels available"
							} else {
								"extensions-ui-settings-no-matches"
							},
							"",
						);
						return;
					}
					for (category_id, channels) in &cache.groups {
						if let Some(category) = category_id.and_then(|id| state.channel(id))
							&& let Some(listed) = category_row(ui, state, category)
						{
							change = Some(Change::List {
								channel: category.id,
								listed,
							});
						}
						for &channel_id in channels {
							if let Some(channel) = state.channel(channel_id)
								&& let Some(listed) = channel_row(ui, state, channel)
							{
								change = Some(Change::List {
									channel: channel.id,
									listed,
								});
							}
						}
					}
				});
			});
		});
		if let Some(change) = change
			&& let Some(command) = state.change_channel_list(guild, change)
		{
			commands.push(command);
		}
		if response.close {
			*self = Self::default();
		}
	}
}

/// Viewable channels grouped like the sidebar: uncategorized first, then each category. A
/// query keeps matching channels and categories whose name matches.
fn groups(state: &State, guild: Id, query: &str) -> Vec<(Option<Id>, Vec<Id>)> {
	let query = query.trim();
	let query_lower = (!query.is_empty()).then(|| query.to_lowercase());
	let rank = |c: &&Channel| (matches!(c.kind, 2 | 13), c.position, c.id);
	let matches = |c: &Channel| {
		query_lower
			.as_deref()
			.is_none_or(|needle| c.name.to_lowercase().contains(needle))
	};
	let mut categories: Vec<&Channel> = Vec::new();
	let mut children: Vec<&Channel> = Vec::new();
	for c in &state.channels {
		if c.guild != Some(guild) || !state.can_view(c.id) {
			continue;
		}
		if c.kind == 4 {
			categories.push(c);
		} else if !matches!(c.kind, 10..=12) {
			children.push(c);
		}
	}
	categories.sort_unstable_by_key(|c| (c.position, c.id));
	let mut cat_index: HashMap<Id, usize> = HashMap::with_capacity(categories.len());
	let mut cat_matches: Vec<bool> = Vec::with_capacity(categories.len());
	for (idx, category) in categories.iter().enumerate() {
		cat_index.insert(category.id, idx);
		cat_matches.push(matches(category));
	}
	let mut uncategorized: Vec<&Channel> = Vec::new();
	let mut buckets: Vec<Vec<&Channel>> = vec![Vec::new(); categories.len()];
	for channel in children {
		if let Some(idx) = channel
			.parent_id
			.and_then(|parent| cat_index.get(&parent).copied())
		{
			if cat_matches[idx] || matches(channel) {
				buckets[idx].push(channel);
			}
		} else if matches(channel) {
			uncategorized.push(channel);
		}
	}
	let mut result = Vec::with_capacity(categories.len() + usize::from(!uncategorized.is_empty()));
	if !uncategorized.is_empty() {
		uncategorized.sort_unstable_by_key(rank);
		result.push((None, uncategorized.into_iter().map(|c| c.id).collect()));
	}
	for ((category, matched), mut list) in categories.into_iter().zip(cat_matches).zip(buckets) {
		if !list.is_empty() || matched {
			list.sort_unstable_by_key(rank);
			result.push((Some(category.id), list.into_iter().map(|c| c.id).collect()));
		}
	}
	result
}

fn checkbox(ui: &egui::Ui, rect: egui::Rect, on: bool) {
	let colors = design::palette(ui);
	let mark = egui::Rect::from_center_size(
		egui::pos2(rect.right() - 16.0, rect.center().y),
		egui::Vec2::splat(22.0),
	);
	ui.painter().rect(
		mark,
		4,
		if on { colors.accent } else { colors.base },
		egui::Stroke::new(1.0, colors.border),
		egui::StrokeKind::Inside,
	);
	if on {
		icons::paint(
			ui.painter(),
			icons::Icon::Check,
			mark.shrink(4.0),
			colors.text_strong,
		);
	}
}

/// Returns the new listed state when the row was clicked.
fn category_row(ui: &mut egui::Ui, state: &State, category: &Channel) -> Option<bool> {
	let colors = design::palette(ui);
	let on = state.channel_followed(category);
	ui.add_space(8.0);
	let response = ui.add(
		egui::Button::new(())
			.left_text(design::eyebrow(
				ui,
				category.name.to_uppercase(),
				colors.muted,
			))
			.min_size(egui::vec2(ui.available_width(), 32.0))
			.frame_when_inactive(false)
			.corner_radius(4),
	);
	let label = crate::i18n::translate("channel-browser-follow-category");
	response.widget_info(|| {
		egui::WidgetInfo::selected(
			egui::Role::CheckBox,
			ui.is_enabled(),
			on,
			format!("{label}, {}", category.name),
		)
	});
	checkbox(ui, response.rect, on);
	response.on_hover_text(label).clicked().then_some(!on)
}

fn channel_row(ui: &mut egui::Ui, state: &State, channel: &Channel) -> Option<bool> {
	let colors = design::palette(ui);
	let on = state.channel_followed(channel);
	let response = ui
		.scope(|ui| {
			ui.spacing_mut().button_padding = egui::vec2(36.0, 8.0);
			ui.add(
				egui::Button::new(())
					.left_text(RichText::new(&channel.name).color(if on {
						colors.text
					} else {
						colors.muted
					}))
					.min_size(egui::vec2(ui.available_width(), 34.0))
					.frame_when_inactive(false)
					.corner_radius(4),
			)
		})
		.inner;
	response.widget_info(|| {
		egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), on, &channel.name)
	});
	icons::paint(
		ui.painter(),
		icons::channel(channel.kind),
		egui::Rect::from_center_size(
			egui::pos2(response.rect.left() + 18.0, response.rect.center().y),
			egui::Vec2::splat(18.0),
		),
		colors.muted,
	);
	checkbox(ui, response.rect, on);
	response.clicked().then_some(!on)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn channel_browser_bounds_pasted_search_query() {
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
		let guild = Id(10);
		let mut browser = ChannelBrowser::default();
		browser.open(&state, guild);
		browser.query = "findme".into();

		let mut commands = Vec::new();
		let run = |browser: &mut ChannelBrowser,
		           state: &mut State,
		           commands: &mut Vec<Command>,
		           events: Vec<egui::Event>| {
			ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(800.0, 600.0),
					)),
					focused: true,
					events,
					..Default::default()
				},
				|ui| browser.show(ui.ctx(), state, Some(guild), commands),
			)
		};

		let mut search_pos = None;
		for _ in 0..2 {
			let output = run(&mut browser, &mut state, &mut commands, Vec::new());
			search_pos = find_text_center(&output.shapes, "findme");
			output.drop_without_applying_deltas();
		}
		let search_pos = search_pos.expect("ChannelBrowser search input text must render");

		for pressed in [true, false] {
			run(
				&mut browser,
				&mut state,
				&mut commands,
				vec![
					egui::Event::PointerMoved(search_pos),
					egui::Event::PointerButton {
						pos: search_pos,
						button: egui::PointerButton::Primary,
						pressed,
						modifiers: egui::Modifiers::NONE,
					},
				],
			)
			.drop_without_applying_deltas();
		}
		assert!(
			ctx.memory(|m| m.focused().is_some()),
			"ChannelBrowser search input should be focused before paste"
		);

		run(
			&mut browser,
			&mut state,
			&mut commands,
			vec![egui::Event::Paste("a".repeat(10_000))],
		)
		.drop_without_applying_deltas();

		let count = browser.query.chars().count();
		assert!(
			count > "findme".len(),
			"paste event must reach the focused ChannelBrowser search input"
		);
		assert!(
			count <= 100,
			"ChannelBrowser search query must stay bounded on large paste, got {count} chars"
		);
	}
}
