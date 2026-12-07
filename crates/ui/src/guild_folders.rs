use crate::{
	MessagingUi, design,
	icons::{self, Icon},
	notifications::{
		RAIL_COL_GAP, RAIL_TILE, rail_badge, rail_indicator_columns, rail_motion,
		rail_unread_badge, voice_badge,
	},
};
use client_core::{Command, State};
use egui::{Color32, Sense};
use model::{
	Id,
	guild_folders::{Folder, Settings},
};
use std::collections::BTreeSet;

struct FolderEditor {
	id: u64,
	name: String,
	color: [u8; 3],
	custom_icon: String,
}

#[derive(Default)]
pub(super) struct FolderUi {
	expanded: BTreeSet<u64>,
	/// Collapsed folders whose servers stay listed until the close animation finishes.
	closing: BTreeSet<u64>,
	editor: Option<FolderEditor>,
	generation: u64,
	key: Option<(u64, u64)>,
	filter_query: String,
	rows: Box<[Row]>,
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Item {
	Server(Id),
	Folder(u64),
}
type Row = (Item, Option<(u64, u32)>);

impl FolderUi {
	#[cfg(test)]
	fn sync_rows(&mut self, state: &State) -> bool {
		self.sync_rows_filtered(state, None)
	}
	fn sync_rows_filtered(
		&mut self,
		state: &State,
		search: Option<&crate::nav_tools::ServerSearchState>,
	) -> bool {
		let query = search
			.filter(|s| s.is_filtering())
			.map_or("", |s| s.trimmed_query());
		let key = (state.generation, state.catalog_revision());
		if self.key == Some(key) && self.filter_query == query {
			return false;
		}
		let filtering = !query.is_empty();
		let guild_matches = |id: Id| -> bool {
			let Some(guild) = state.guild(id) else {
				return false;
			};
			match search.filter(|_| filtering) {
				Some(s) => s.matches_guild(&guild.name),
				None => true,
			}
		};
		let mut seen = BTreeSet::new();
		if let Some(settings) = &state.guild_folders {
			for folder in &settings.folders {
				seen.extend(folder.guild_ids.iter().copied());
			}
		}
		// Servers not yet recorded in folder settings are freshly joined; show them at the
		// top of the list like Discord does, ahead of the user's organized folders.
		let mut rows: Vec<Row> = state
			.guilds
			.iter()
			.filter(|g| !seen.contains(&g.id) && guild_matches(g.id))
			.map(|g| (Item::Server(g.id), None))
			.collect();
		if let Some(settings) = &state.guild_folders {
			for set in [&mut self.expanded, &mut self.closing] {
				set.retain(|id| settings.folders.iter().any(|f| f.id == Some(*id)));
			}
			let shown = |id| filtering || self.expanded.contains(&id) || self.closing.contains(&id);
			for folder in &settings.folders {
				if !folder.guild_ids.iter().any(|&id| state.guild(id).is_some()) {
					continue;
				}
				let folder_name_matches = filtering
					&& search.is_some_and(|s| {
						folder
							.name
							.as_deref()
							.is_some_and(|name| s.matches_guild(name))
					});
				let any_member_matches = folder
					.guild_ids
					.iter()
					.any(|&id| folder_name_matches || guild_matches(id));
				if filtering && !any_member_matches {
					continue;
				}
				if let Some(id) = folder.id {
					rows.push((
						Item::Folder(id),
						shown(id)
							.then_some((id, folder.color.unwrap_or(design::DEFAULT_PRIMARY_RGB))),
					));
				}
				for &id in &folder.guild_ids {
					if folder.id.is_none_or(shown)
						&& state.guild(id).is_some()
						&& (!filtering || folder_name_matches || guild_matches(id))
					{
						rows.push((
							Item::Server(id),
							folder.id.map(|folder_id| {
								(
									folder_id,
									folder.color.unwrap_or(design::DEFAULT_PRIMARY_RGB),
								)
							}),
						));
					}
				}
			}
		}
		self.rows = rows
			.into_iter()
			.take(client_core::MAX_NAV + model::guild_folders::MAX_FOLDERS)
			.collect();
		self.key = Some(key);
		self.filter_query.clear();
		self.filter_query.push_str(query);
		true
	}
	fn toggle(&mut self, id: u64, close_others: bool) {
		if self.expanded.remove(&id) {
			self.closing.insert(id);
		} else {
			if close_others {
				for other in std::mem::take(&mut self.expanded) {
					self.closing.insert(other);
				}
			}
			self.expanded.insert(id);
			self.closing.remove(&id);
		}
		self.key = None;
	}
}
#[derive(Clone, Copy, Debug, PartialEq)]
enum Placement {
	Before,
	Inside,
	After,
}
enum Edit {
	Drop(Item, Item, Placement),
	Outside(Id),
	Dissolve(u64),
	Customize(u64, String, u32),
}

fn entry(settings: &Settings, item: Item) -> Option<usize> {
	settings.folders.iter().position(|f| match item {
		Item::Folder(id) => f.id == Some(id),
		Item::Server(id) => f.guild_ids.contains(&id),
	})
}
fn standalone(id: Id) -> Folder {
	Folder {
		id: None,
		guild_ids: vec![id],
		name: None,
		color: None,
	}
}
fn edit(settings: &mut Settings, edit: Edit) {
	match edit {
		Edit::Customize(id, name, color) => {
			if let Some(f) = settings.folders.iter_mut().find(|f| f.id == Some(id)) {
				f.name = (!name.is_empty()).then_some(name);
				f.color = Some(color);
			}
		}
		Edit::Dissolve(id) => {
			if let Some(i) = entry(settings, Item::Folder(id)) {
				let folder = settings.folders.remove(i);
				settings
					.folders
					.splice(i..i, folder.guild_ids.into_iter().map(standalone));
			}
		}
		Edit::Outside(id) => {
			for f in &mut settings.folders {
				f.guild_ids.retain(|g| *g != id);
			}
			settings.folders.push(standalone(id));
		}
		Edit::Drop(source, target, placement) => {
			if source == target {
				return;
			}
			let Some(source_index) = entry(settings, source) else {
				return;
			};
			let Some(target_index) = entry(settings, target) else {
				return;
			};
			if let Item::Folder(_) = source {
				if source_index != target_index {
					let moved = settings.folders.remove(source_index);
					let index = entry(settings, target).unwrap();
					settings
						.folders
						.insert(index + usize::from(placement == Placement::After), moved);
				}
			} else if let Item::Server(id) = source {
				for folder in &mut settings.folders {
					folder.guild_ids.retain(|g| *g != id);
				}
				match placement {
					Placement::Inside => {
						let next_id = (1..=u32::MAX as u64)
							.find(|id| !settings.folders.iter().any(|f| f.id == Some(*id)))
							.unwrap();
						let folder = &mut settings.folders[target_index];
						if folder.id.is_none() {
							folder.id = Some(next_id);
							folder.color = Some(design::DEFAULT_PRIMARY_RGB);
						}
						folder.guild_ids.push(id);
					}
					Placement::Before | Placement::After => {
						let after = usize::from(placement == Placement::After);
						let folder = &mut settings.folders[target_index];
						if let Item::Server(target) = target
							&& folder.id.is_some()
						{
							let index = folder.guild_ids.iter().position(|g| *g == target).unwrap();
							folder.guild_ids.insert(index + after, id);
						} else {
							settings
								.folders
								.insert(target_index + after, standalone(id));
						}
					}
				}
			}
		}
	}
	settings.folders.retain(|f| !f.guild_ids.is_empty());
}

fn drop_target(
	rows: &[(Item, egui::Rect)],
	source: Item,
	y: f32,
) -> Option<(Item, egui::Rect, Placement)> {
	let &(item, rect) = rows.iter().min_by(|a, b| {
		(a.1.center().y - y)
			.abs()
			.total_cmp(&(b.1.center().y - y).abs())
	})?;
	let placement = if y < rect.top() + rect.height() / 3.0 {
		Placement::Before
	} else if y > rect.bottom() - rect.height() / 3.0 {
		Placement::After
	} else if matches!(source, Item::Folder(_)) {
		if y < rect.center().y {
			Placement::Before
		} else {
			Placement::After
		}
	} else {
		Placement::Inside
	};
	Some((item, rect, placement))
}

fn drop_target_2d(
	rows: &[(Item, egui::Rect)],
	source: Item,
	pos: egui::Pos2,
	columns: u8,
) -> Option<(Item, egui::Rect, Placement)> {
	if columns <= 1 {
		return drop_target(rows, source, pos.y);
	}
	let &(item, rect) = rows.iter().min_by(|a, b| {
		a.1.center()
			.distance_sq(pos)
			.total_cmp(&b.1.center().distance_sq(pos))
	})?;
	let placement = if pos.x < rect.left() + rect.width() / 3.0 {
		Placement::Before
	} else if pos.x > rect.right() - rect.width() / 3.0 {
		Placement::After
	} else if matches!(source, Item::Folder(_)) {
		if pos.x < rect.center().x {
			Placement::Before
		} else {
			Placement::After
		}
	} else {
		Placement::Inside
	};
	Some((item, rect, placement))
}

fn open_id(folder: u64) -> egui::Id {
	egui::Id::unique(("rail-folder-open", folder))
}

/// Ends a folder's partly open server list: the parent advances only by the revealed share.
fn finish_reveal(ui: &mut egui::Ui, (_, _, height, open): (u64, egui::Ui, f32, f32)) {
	ui.add_space(open * (height + ui.spacing().item_spacing.y));
}

const MOSAIC: usize = 4;
const MOSAIC_PREVIEW: f32 = 36.0;
const MOSAIC_ICON: f32 = 17.0;
const MOSAIC_GAP: f32 = 2.0;

fn folder_mosaic<'a>(folder: &Folder, state: &'a State) -> [Option<&'a model::Guild>; MOSAIC] {
	let mut slots = [None; MOSAIC];
	let mut filled = 0;
	for id in &folder.guild_ids {
		if filled == MOSAIC {
			break;
		}
		if let Some(guild) = state.guild(*id) {
			slots[filled] = Some(guild);
			filled += 1;
		}
	}
	slots
}

fn mosaic_cell(tile: egui::Rect, index: usize) -> egui::Rect {
	let preview = egui::Rect::from_center_size(tile.center(), egui::Vec2::splat(MOSAIC_PREVIEW));
	let col = (index % 2) as f32;
	let row = (index / 2) as f32;
	let pitch = MOSAIC_ICON + MOSAIC_GAP;
	egui::Rect::from_min_size(
		preview.min + egui::vec2(col * pitch, row * pitch),
		egui::Vec2::splat(MOSAIC_ICON),
	)
}

fn contrasting_glyph_color(fill: Color32) -> Color32 {
	let luma =
		0.299 * f32::from(fill.r()) + 0.587 * f32::from(fill.g()) + 0.114 * f32::from(fill.b());
	if luma > 170.0 {
		Color32::from_rgb(24, 26, 30)
	} else {
		Color32::WHITE
	}
}

fn paint_folder_glyph(ui: &egui::Ui, rect: egui::Rect, fill: Color32, icon: &str) {
	let count = icon.chars().count();
	let scale = (rect.width().min(rect.height()) / RAIL_TILE).clamp(0.6, 1.0);
	let size = match count {
		0..=1 => 22.0,
		2 => 19.0,
		3 => 15.0,
		_ => 12.5,
	} * scale;
	let font = egui::FontId::new(size, design::semibold_family(ui.ctx()));
	let color = contrasting_glyph_color(fill);
	let clip = rect.shrink(2.0).intersect(ui.clip_rect());
	if clip.is_positive() {
		ui.painter().with_clip_rect(clip).text(
			rect.center(),
			egui::Align2::CENTER_CENTER,
			icon,
			font,
			color,
		);
	}
}

#[allow(clippy::too_many_arguments)]
fn paint_folder_tile(
	ui: &mut egui::Ui,
	avatars: &mut crate::avatars::Avatars,
	rect: egui::Rect,
	fill: Color32,
	mosaic: [Option<&model::Guild>; MOSAIC],
	custom_icon: Option<&str>,
	demo: bool,
	hover: f32,
) {
	let plate = crate::notifications::rail_tile_radius(rect.width().min(rect.height()), hover);
	ui.painter().rect_filled(rect, plate, fill);
	if let Some(icon) = custom_icon.filter(|s| !s.is_empty()) {
		paint_folder_glyph(ui, rect, fill, icon);
		return;
	}
	let circle = (MOSAIC_ICON * 0.5).ceil() as u8;
	for (index, guild) in mosaic.into_iter().enumerate() {
		if let Some(guild) = guild {
			avatars.paint_guild(ui, guild, mosaic_cell(rect, index), demo, circle);
		}
	}
}

fn guild_voice(
	state: &State,
	guild: Id,
	streaming: bool,
) -> impl Clone + Iterator<Item = &client_core::voice::RosterEntry> {
	state
		.voice
		.roster
		.iter()
		.filter(move |entry| entry.guild == guild && (!streaming || entry.participant.streaming))
}

fn detailed_guild_tooltip_summary(state: &State, guild: &model::Guild) -> String {
	let channels = state
		.channels
		.iter()
		.filter(|c| c.guild == Some(guild.id) && c.kind != 4)
		.count();
	let mut parts = vec![format!(
		"{channels} {}",
		if channels == 1 { "channel" } else { "channels" }
	)];

	let settings = state
		.server_settings
		.snapshot
		.as_ref()
		.filter(|s| s.guild == guild.id);
	let mut members = settings.and_then(|s| s.member_count);
	let mut online = settings.and_then(|s| s.online_count);
	if let Some(list) = state.members.as_ref().filter(|m| m.guild == Some(guild.id)) {
		if members.is_none() {
			let loaded = list
				.slots
				.iter()
				.flatten()
				.filter(|s| matches!(s, model::MemberSlot::Person(_)))
				.count() as u64;
			let total = list.total.max(loaded);
			if total > 0 {
				members = Some(total);
			}
		}
		if online.is_none() {
			let group_online: u64 = list
				.groups
				.iter()
				.filter(|(id, _)| id != "offline")
				.map(|(_, count)| *count)
				.sum();
			if group_online > 0 {
				online = Some(group_online);
			}
		}
	}
	if let Some(total) = members {
		if let Some(on) = online {
			parts.push(format!("{on} online / {total} members"));
		} else {
			parts.push(format!("{total} members"));
		}
	}
	if state.server_notification_settings(guild.id).muted == Some(true) {
		parts.push("Muted".to_owned());
	}
	parts.push(format!(
		"Created {}",
		crate::inspect_tools::format_snowflake_date(guild.id.0)
	));
	parts.join(" · ")
}

impl MessagingUi {
	fn guild_rail_name(&mut self, response: &egui::Response, state: &State, guild: &model::Guild) {
		let detailed = crate::power_modules::enabled(
			&response.ctx,
			model::PowerModuleId::DetailedServerTooltips,
		);
		let voice = guild_voice(state, guild.id, false);
		if voice.clone().next().is_none() {
			if detailed {
				design::rail_name(
					response,
					format!(
						"{}\n{}",
						guild.name,
						detailed_guild_tooltip_summary(state, guild)
					),
				);
			} else if crate::power_modules::enabled(
				&response.ctx,
				model::PowerModuleId::CreationDate,
			) {
				design::rail_name(
					response,
					format!(
						"{} · Created {}",
						guild.name,
						crate::inspect_tools::format_creation_date_now(guild.id.0)
					),
				);
			} else {
				design::rail_name(response, &guild.name);
			}
			return;
		}
		let dragging = response
			.ctx
			.input(|input| input.pointer.is_decidedly_dragging());
		// Its own id: the default `response.id.with("popup")` is the right-click menu's, and one
		// area cannot be a tooltip and a menu in the same frame.
		egui::Popup::from_response(response)
			.id(response.id.with("voice-rail-name"))
			.kind(egui::PopupKind::Tooltip)
			.align(egui::RectAlign::RIGHT)
			.open(
				!dragging
					&& !response.context_menu_opened()
					&& (response.contains_pointer() || response.hovered() || response.has_focus()),
			)
			.gap(8.0)
			.width(200.0)
			.interactable(false)
			.show(|ui| {
				ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
				ui.label(design::semibold(ui, &guild.name, 14.0));
				if detailed {
					ui.label(
						egui::RichText::new(detailed_guild_tooltip_summary(state, guild))
							.size(11.0)
							.color(design::palette(ui).muted),
					);
				}
				for (icon, streaming) in [(Icon::Speaker, false), (Icon::ScreenShare, true)] {
					let entries = guild_voice(state, guild.id, streaming);
					if entries.clone().next().is_none() {
						continue;
					}
					ui.horizontal(|ui| {
						let (rect, _) =
							ui.allocate_exact_size(egui::Vec2::splat(16.0), Sense::hover());
						icons::paint(ui.painter(), icon, rect, design::palette(ui).text);
						const VISIBLE: usize = 5;
						let count = entries.clone().count();
						for entry in entries.take(VISIBLE) {
							if let Some(user) = crate::voice::participant_user(
								state,
								entry.channel,
								entry.participant.user,
							) {
								self.avatars.show_plain(ui, user, 24.0, state.demo);
							} else {
								design::avatar(ui, "?", 24.0);
							}
						}
						let overflow = count.saturating_sub(VISIBLE);
						if overflow > 0 {
							ui.label(format!("+{overflow}"));
						}
					});
				}
			});
	}

	fn custom_folder_icon(&self, id: u64) -> Option<String> {
		self.custom_folder_icons
			.get(&id.to_string())
			.map(|raw| model::sanitize_custom_folder_icon(raw))
			.filter(|icon| !icon.is_empty())
	}

	/// Renders a single server or folder tile inside the rail (shared by 1-col and multi-col grids).
	#[allow(clippy::too_many_arguments)]
	fn render_rail_item(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
		item: Item,
		shown: f32,
		columns: u8,
		enabled: bool,
		call_guild: Option<Id>,
		colors: &design::Palette,
		change: &mut Option<Edit>,
		refresh: &mut bool,
	) -> egui::Rect {
		let row = ui.push_id(
			match item {
				Item::Server(id) => (0, id.0),
				Item::Folder(id) => (1, id),
			},
			|ui| {
				if egui::DragAndDrop::payload::<Item>(ui.ctx())
					.is_some_and(|dragged| *dragged == item)
				{
					ui.set_opacity(0.0);
				}
				let response = match item {
					Item::Server(id) => {
						let Some(guild) = state.guild(id) else {
							return;
						};
						let response = self.avatars.show_guild_rail(
							ui,
							guild,
							self.guild == Some(id),
							state.demo,
						);
						let (unread, count) = self.rail_cache.guild_badge(id);
						let unread_badges = self
							.power_modules
							.is_enabled(model::PowerModuleId::UnreadBadgesRedux);
						rail_indicator_columns(
							ui,
							response.id,
							response.rect,
							self.guild == Some(id),
							response.hovered() || response.has_focus(),
							unread,
							columns,
						);
						if call_guild == Some(id) || self.rail_cache.guild_voice(id) {
							voice_badge(ui, response.rect, call_guild == Some(id));
						}
						if count > 0 || !unread_badges {
							rail_badge(ui, response.id, response.rect, count, colors.base);
						} else {
							let unread_count = self.rail_cache.guild_unread_count(id);
							rail_unread_badge(
								ui,
								response.id,
								response.rect,
								unread_count,
								colors.base,
							);
						}
						self.guild_rail_name(&response, state, guild);
						self.preload.guild(&response, state, id);
						if response.clicked()
							&& let Some(command) = self.select_guild_with_nav(state, id)
						{
							commands.push(command);
						}
						response
					}
					Item::Folder(id) => {
						let Some(folder) = state
							.guild_folders
							.as_ref()
							.and_then(|s| s.folders.iter().find(|f| f.id == Some(id)))
						else {
							return;
						};
						let rgb = folder.color.unwrap_or(design::DEFAULT_PRIMARY_RGB);
						let tint =
							Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
						let (rect, response) = ui.allocate_exact_size(
							egui::Vec2::splat(RAIL_TILE),
							Sense::click_and_drag(),
						);
						let open = self.folder_ui.expanded.contains(&id);
						let custom_icon = self.custom_folder_icon(id);
						if shown > 0.0 {
							icons::paint(
								ui.painter(),
								Icon::FolderOpen,
								rect.shrink(7.5 + 3.5 * (1.0 - shown)),
								tint.gamma_multiply(shown),
							);
						}
						if shown < 1.0 {
							let hover = if ui.is_rect_visible(rect) {
								ui.ctx().animate_bool_with_time(
									response.id.with("rail-hover"),
									response.hovered() || response.has_focus(),
									rail_motion(ui),
								)
							} else {
								0.0
							};
							let fill = tint.lerp_to_gamma(Color32::WHITE, 0.1 * hover);
							let opacity = ui.opacity();
							ui.multiply_opacity(1.0 - shown);
							paint_folder_tile(
								ui,
								&mut self.avatars,
								rect.shrink(3.5 * shown),
								fill,
								folder_mosaic(folder, state),
								custom_icon.as_deref(),
								state.demo,
								hover,
							);
							ui.set_opacity(opacity);
						}

						let unread = folder
							.guild_ids
							.iter()
							.any(|g| self.rail_cache.guild_badge(*g).0);
						let count = folder.guild_ids.iter().fold(0u32, |sum, g| {
							sum.saturating_add(self.rail_cache.guild_badge(*g).1)
						});
						let unread_count = folder.guild_ids.iter().fold(0u32, |sum, g| {
							sum.saturating_add(self.rail_cache.guild_unread_count(*g))
						});
						let unread_badges = self
							.power_modules
							.is_enabled(model::PowerModuleId::UnreadBadgesRedux);
						// Always tracked so the pill shrinks away when the folder opens.
						rail_indicator_columns(
							ui,
							response.id,
							rect,
							false,
							!open && (response.hovered() || response.has_focus()),
							!open && unread,
							columns,
						);
						if !open {
							let own = call_guild.is_some_and(|g| folder.guild_ids.contains(&g));
							if own {
								voice_badge(ui, rect, true);
							}
						}
						if open || count > 0 || !unread_badges {
							rail_badge(
								ui,
								response.id,
								rect,
								if open { 0 } else { count },
								colors.base,
							);
						} else {
							rail_unread_badge(ui, response.id, rect, unread_count, colors.base);
						}
						let name = folder.name.as_deref().unwrap_or("Server folder");
						response.widget_info(|| {
							egui::WidgetInfo::labeled(
								egui::Role::Button,
								true,
								format!(
									"{name}, {} {}, {}",
									folder.guild_ids.len(),
									crate::i18n::translate("guild-folders-server-folders-servers"),
									crate::i18n::translate_if_key(if open {
										"guild-folders-server-folders-expanded"
									} else {
										"guild-folders-server-folders-collapsed"
									})
								),
							)
						});
						if response.clicked() {
							let auto_close = self
								.power_modules
								.is_enabled(model::PowerModuleId::BetterFolders);
							self.folder_ui.toggle(id, auto_close);
							self.expanded_folders =
								self.folder_ui.expanded.iter().copied().take(256).collect();
						}
						design::rail_name(
							&response,
							format!("{name} · {} servers", folder.guild_ids.len()),
						);
						response
					}
				};
				response.context_menu(|ui| {
					if let Item::Server(id) = item {
						ui.set_width(232.0);
						crate::extensions_ui::context_menu_items(
							ui,
							extensions::MenuTarget::Server {
								guild_id: id.to_string(),
							},
						);
						// The invite dialog belongs to the active server, so choosing it
						// from the rail also opens that server, like settings do.
						let invite = self.server_menu.invite_item(ui, state, id);
						if invite {
							self.guild = Some(id);
						}
						self.server_menu.read_item(ui, state, id);
						ui.separator();
						let settings = self.server_menu.settings_item(ui, state, id);
						let notifications = self.server_menu.notifications_item(ui, state, id);
						let leave = self.server_menu.leave_item(ui, state, id);
						if settings || notifications || leave {
							self.guild = Some(id);
						}
						self.server_menu.inspect_items(ui, state, id);
						self.server_menu.copy_id_item(ui, id);
						ui.separator();
					}
					if let Item::Folder(id) = item {
						ui.set_width(232.0);
						let guilds = state
							.guild_folders
							.as_ref()
							.and_then(|settings| {
								settings.folders.iter().find(|folder| folder.id == Some(id))
							})
							.map_or(&[][..], |folder| folder.guild_ids.as_slice());
						self.server_menu.folder_read_item(ui, state, guilds);
						ui.separator();
					}
					if ui
						.add_enabled(
							!state.folders_pending,
							egui::Button::new(crate::i18n::translate(
								"guild-folders-server-folders-refresh-folders-from-discord",
							)),
						)
						.clicked()
					{
						*refresh = true;
						ui.close();
					}
					ui.add_enabled_ui(enabled, |ui| match item {
						Item::Folder(id) => {
							if ui
								.button(crate::i18n::translate(
									"guild-folders-server-folders-folder-name-and-color",
								))
								.clicked()
							{
								if let Some(f) = state
									.guild_folders
									.as_ref()
									.and_then(|s| s.folders.iter().find(|f| f.id == Some(id)))
								{
									let color = f.color.unwrap_or(design::DEFAULT_PRIMARY_RGB);
									self.folder_ui.editor = Some(FolderEditor {
										id,
										name: f.name.clone().unwrap_or_default(),
										color: [
											(color >> 16) as u8,
											(color >> 8) as u8,
											color as u8,
										],
										custom_icon: self
											.custom_folder_icon(id)
											.unwrap_or_default(),
									});
								}
								ui.close();
							}
							if ui
								.button(crate::i18n::translate(
									"guild-folders-server-folders-ungroup-servers",
								))
								.clicked()
							{
								*change = Some(Edit::Dissolve(id));
								ui.close();
							}
						}
						Item::Server(id) => {
							if ui
								.button(crate::i18n::translate(
									"guild-folders-server-folders-move-outside-folders",
								))
								.clicked()
							{
								*change = Some(Edit::Outside(id));
								ui.close();
							}
							if state.guilds.len() > 1 {
								ui.menu_button(
									crate::i18n::translate(
										"guild-folders-server-folders-group-with-server",
									),
									|ui| {
										egui::ScrollArea::vertical().max_height(300.0).show(
											ui,
											|ui| {
												for guild in
													state.guilds.iter().filter(|g| g.id != id)
												{
													if ui.button(&guild.name).clicked() {
														*change = Some(Edit::Drop(
															item,
															Item::Server(guild.id),
															Placement::Inside,
														));
														ui.close();
													}
												}
											},
										);
									},
								);
							}
						}
					});
				});
				if enabled && response.drag_started_by(egui::PointerButton::Primary) {
					response.dnd_set_drag_payload(item);
				}
			},
		);
		row.response.rect
	}

	/// Draws the server rail with its folders, drag-and-drop ordering and each server's context
	/// menu, including plugin server actions.
	pub(super) fn server_folders(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		if self.folder_ui.generation != state.generation {
			self.folder_ui = FolderUi {
				generation: state.generation,
				expanded: self.expanded_folders.iter().copied().collect(),
				..Default::default()
			};
		}
		// A change reported by Discord also retries after an earlier failure.
		if (state.folders_stale || (state.guild_folders.is_none() && state.folders_error.is_none()))
			&& !state.folders_pending
			&& (state.gateway_connected || state.demo)
			&& let Some(command) = state.load_guild_folders()
		{
			commands.push(command);
		}
		let columns = self.effective_server_columns();
		// Quicker than the rail hover easing so opening a folder never feels sluggish.
		let motion = rail_motion(ui) * 0.6;
		let closing = self.folder_ui.closing.len();
		self.folder_ui
			.closing
			.retain(|&id| ui.ctx().animate_bool_with_time(open_id(id), false, motion) > 0.0);
		if self.folder_ui.closing.len() != closing {
			self.folder_ui.key = None;
		}
		let server_search = self
			.power_modules
			.is_enabled(model::PowerModuleId::ServerSearch)
			.then_some(&self.nav_tools.server_search);
		let filtering = server_search.is_some_and(|s| s.is_filtering());
		self.folder_ui.sync_rows_filtered(state, server_search);
		let colors = design::palette(ui);
		if filtering && self.folder_ui.rows.is_empty() {
			ui.label(
				egui::RichText::new("No match")
					.size(10.0)
					.color(colors.muted),
			);
		}
		let enabled = state.guild_folders.is_some()
			&& !state.folders_pending
			&& (state.gateway_connected || state.demo);
		let mut change = None;
		let mut refresh = false;
		let mut drop_rows = Vec::new();
		let call_guild = state.voice.active.as_ref().and_then(|call| {
			if call.phase == client_core::voice::Phase::Failed {
				None
			} else {
				call.guild
			}
		});
		if columns > 1 {
			let cols = usize::from(columns);
			let total = self.folder_ui.rows.len();
			let mut row_start = 0;
			while row_start < total {
				let row_end = (row_start + cols).min(total);
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = RAIL_COL_GAP;
					let mut run_bg: Option<(u64, egui::layers::ShapeIdx, egui::Rect, Color32)> =
						None;
					for index in row_start..row_end {
						let (item, group) = self.folder_ui.rows[index];
						let shown = match item {
							Item::Folder(id) => {
								if filtering {
									1.0
								} else {
									let open = self.folder_ui.expanded.contains(&id);
									ui.ctx().animate_bool_with_time(open_id(id), open, motion)
								}
							}
							Item::Server(_) => 1.0,
						};
						if group.map(|g| g.0) != run_bg.as_ref().map(|b| b.0) {
							run_bg = group.map(|(id, rgb)| {
								let tint = Color32::from_rgb(
									(rgb >> 16) as u8,
									(rgb >> 8) as u8,
									rgb as u8,
								);
								let open_alpha = if filtering {
									1.0
								} else {
									ui.ctx().animate_bool_with_time(
										open_id(id),
										self.folder_ui.expanded.contains(&id),
										motion,
									)
								};
								(
									id,
									ui.painter().add(egui::Shape::Noop),
									egui::Rect::NOTHING,
									colors
										.raised
										.lerp_to_gamma(tint, 0.18)
										.gamma_multiply(open_alpha),
								)
							});
						}
						let tile_rect = self.render_rail_item(
							ui,
							state,
							commands,
							item,
							shown,
							columns,
							enabled,
							call_guild,
							&colors,
							&mut change,
							&mut refresh,
						);
						drop_rows.push((item, tile_rect));
						if let Some((_, shape, rect, fill)) = &mut run_bg
							&& tile_rect.is_positive()
						{
							*rect = rect.union(tile_rect);
							ui.painter().set(
								*shape,
								egui::Shape::rect_filled(rect.expand(3.0), 14, *fill),
							);
						}
					}
				});
				row_start = row_end;
			}
		} else {
			let mut background: Option<(u64, egui::layers::ShapeIdx, egui::Rect, Color32)> = None;
			// The latest folder row's openness, and the clipped child `Ui` its servers slide out of.
			let mut openness = (0, 1.0);
			let mut reveal: Option<(u64, egui::Ui, f32, f32)> = None;
			for index in 0..self.folder_ui.rows.len() {
				let (item, group) = self.folder_ui.rows[index];
				if let Item::Folder(id) = item {
					let open = filtering || self.folder_ui.expanded.contains(&id);
					openness = (
						id,
						if filtering {
							1.0
						} else {
							ui.ctx().animate_bool_with_time(open_id(id), open, motion)
						},
					);
				}
				let parent = match item {
					Item::Server(_) => group.map(|g| g.0),
					Item::Folder(_) => None,
				};
				if reveal.as_ref().is_some_and(|r| Some(r.0) != parent) {
					finish_reveal(ui, reveal.take().unwrap());
				}
				if reveal.is_none()
					&& let Some(folder) = parent
					&& openness.0 == folder
					&& openness.1 < 1.0
				{
					let count = self.folder_ui.rows[index..]
						.iter()
						.take_while(|(item, group)| {
							matches!(item, Item::Server(_)) && group.is_some_and(|g| g.0 == folder)
						})
						.count() as f32;
					let spacing = ui.spacing().item_spacing.y;
					let height = count * (RAIL_TILE + spacing) - spacing;
					let mut child = ui.new_child(egui::UiBuilder::new().scope_id(ui.scope_id()));
					let top = child.max_rect().top();
					let mut clip = child.clip_rect();
					clip.max.y = clip
						.max
						.y
						.min(top + openness.1 * (height + spacing) - spacing)
						.max(top);
					child.set_clip_rect(clip);
					reveal = Some((folder, child, height, openness.1));
				}
				if group.map(|g| g.0) != background.as_ref().map(|b| b.0) {
					background = group.map(|(id, rgb)| {
						let tint =
							Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8);
						(
							id,
							ui.painter().add(egui::Shape::Noop),
							egui::Rect::NOTHING,
							colors
								.raised
								.lerp_to_gamma(tint, 0.18)
								.gamma_multiply(openness.1),
						)
					});
				}
				let target = match &mut reveal {
					Some((_, child, _, _)) => child,
					None => &mut *ui,
				};
				let mut row_rect = self.render_rail_item(
					target,
					state,
					commands,
					item,
					openness.1,
					columns,
					enabled,
					call_guild,
					&colors,
					&mut change,
					&mut refresh,
				);
				if let Some((_, child, _, _)) = &reveal {
					row_rect.max.y = row_rect.max.y.min(child.clip_rect().max.y);
				} else {
					drop_rows.push((item, row_rect));
				}
				if let Some((_, shape, rect, fill)) = &mut background
					&& row_rect.is_positive()
				{
					*rect = rect.union(row_rect);
					ui.painter().set(
						*shape,
						egui::Shape::rect_filled(rect.expand(3.5), 14, *fill),
					);
				}
			}
			if let Some(reveal) = reveal {
				finish_reveal(ui, reveal);
			}
		}
		if enabled
			&& let Some(source) = egui::DragAndDrop::payload::<Item>(ui.ctx())
			&& let Some(pointer) = ui.ctx().pointer_hover_pos()
			&& ui.clip_rect().contains(pointer)
		{
			if let Some((target, rect, placement)) =
				drop_target_2d(&drop_rows, *source, pointer, columns)
				&& target != *source
			{
				if placement == Placement::Inside {
					ui.painter().rect_stroke(
						rect.expand(2.0),
						12,
						(2.0, colors.accent),
						egui::StrokeKind::Outside,
					);
				} else if columns > 1 {
					let x = if placement == Placement::Before {
						rect.left() - 4.0
					} else {
						rect.right() + 4.0
					};
					ui.painter().vline(
						x.max(ui.clip_rect().left() + 2.0)
							.min(ui.clip_rect().right() - 2.0),
						rect.y_range(),
						(3.0, colors.accent),
					);
				} else {
					let mut rect = rect;
					if (matches!(*source, Item::Folder(_)) || matches!(target, Item::Folder(_)))
						&& let Some(settings) = &state.guild_folders
						&& let Some(index) = entry(settings, target)
					{
						for (item, sibling) in &drop_rows {
							if entry(settings, *item) == Some(index) {
								rect = rect.union(*sibling);
							}
						}
					}
					let y = if placement == Placement::Before {
						rect.top() - 6.0
					} else {
						rect.bottom() + 6.0
					};
					ui.painter().hline(
						rect.x_range(),
						y.max(ui.clip_rect().top() + 2.0)
							.min(ui.clip_rect().bottom() - 2.0),
						(3.0, colors.accent),
					);
				}
				if ui.input(|i| i.pointer.any_released()) {
					egui::DragAndDrop::take_payload::<Item>(ui.ctx());
					change = Some(Edit::Drop(*source, target, placement));
				}
			}
			if ui.input(|i| i.pointer.primary_down()) {
				let clip = ui.clip_rect();
				let direction = if pointer.y < clip.top() + 28.0 {
					1.0
				} else if pointer.y > clip.bottom() - 28.0 {
					-1.0
				} else {
					0.0
				};
				if direction != 0.0 {
					ui.scroll_with_delta(egui::vec2(0.0, direction * 8.0));
					ui.ctx()
						.request_repaint_after(std::time::Duration::from_millis(16));
				}
			}
		}
		if let Some(item) = egui::DragAndDrop::payload::<Item>(ui.ctx())
			&& let Some(pointer) = ui.ctx().pointer_hover_pos()
		{
			let clip = ui.clip_rect();
			let top = clip.top();
			let bottom = (clip.bottom() - RAIL_TILE).max(top);
			let x = if columns > 1 {
				let left = clip.left();
				let right = (clip.right() - RAIL_TILE).max(left);
				(pointer.x - RAIL_TILE / 2.0).clamp(left, right)
			} else {
				ui.max_rect().left()
			};
			let position = egui::pos2(x, (pointer.y - RAIL_TILE / 2.0).clamp(top, bottom));
			ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
			egui::Area::new(egui::Id::unique("server-drag-preview"))
				.order(egui::Order::Tooltip)
				.fixed_pos(position)
				.interactable(false)
				.show(ui.ctx(), |ui| {
					ui.set_clip_rect(clip);
					match *item {
						Item::Server(id) => {
							if let Some(guild) = state.guild(id) {
								self.avatars
									.show_guild_sized(ui, guild, false, state.demo, RAIL_TILE);
							}
						}
						Item::Folder(id) => {
							if let Some(folder) = state
								.guild_folders
								.as_ref()
								.and_then(|s| s.folders.iter().find(|f| f.id == Some(id)))
							{
								let rgb = folder.color.unwrap_or(design::DEFAULT_PRIMARY_RGB);
								let tint = Color32::from_rgb(
									(rgb >> 16) as u8,
									(rgb >> 8) as u8,
									rgb as u8,
								);
								let (rect, _) = ui.allocate_exact_size(
									egui::Vec2::splat(RAIL_TILE),
									Sense::hover(),
								);
								let custom_icon = self.custom_folder_icon(id);
								paint_folder_tile(
									ui,
									&mut self.avatars,
									rect,
									tint,
									folder_mosaic(folder, state),
									custom_icon.as_deref(),
									state.demo,
									1.0,
								);
							}
						}
					}
				});
		}
		if state.folders_pending {
			ui.label(
				egui::RichText::new(crate::i18n::translate("guild-folders-server-folders-sync"))
					.small(),
			)
			.on_hover_text(crate::i18n::translate(
				"guild-folders-server-folders-syncing-server-folders-with-discord",
			));
		}
		if let Some(error) = state.folders_error
			&& ui
				.small_button(crate::i18n::translate("guild-folders-server-folders-retry"))
				.on_hover_text(error)
				.clicked()
			&& let Some(command) = state.load_guild_folders()
		{
			commands.push(command);
		}
		let mut close = false;
		let mut custom_icon_save: Option<(u64, String)> = None;
		if let Some(editor) = &mut self.folder_ui.editor {
			let mut submit_enter = false;
			let response = crate::dialog::Dialog::new(
				"folder-settings",
				crate::i18n::translate("guild-folders-server-folders-folder-settings"),
			)
			.subtitle(crate::i18n::translate(
				"guild-folders-server-folders-name-this-folder-and-pick-the-colour-shown-on-the",
			))
			.width(400.0)
			.show(ui.ctx(), |d| {
				d.content(|ui| {
					let label =
						crate::dialog::label(ui, "guild-folders-server-folders-folder-name");
					let name_input = crate::dialog::input(
						ui,
						egui::TextEdit::singleline(&mut editor.name)
							.align(egui::Align2::LEFT_CENTER)
							.hint_text(crate::i18n::translate(
								"guild-folders-server-folders-folder-name",
							))
							.char_limit(100),
					)
					.labelled_by(label.id);
					if name_input.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
						submit_enter = true;
					}
					ui.add_space(14.0);
					crate::dialog::label(ui, "guild-folders-server-folders-colour");
					design::color_edit(ui, &mut editor.color);
					ui.add_space(14.0);
					let icon_label = crate::dialog::label(ui, "Custom folder icon");
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 8.0;
						let preview_fill =
							Color32::from_rgb(editor.color[0], editor.color[1], editor.color[2]);
						let (preview_rect, _) =
							ui.allocate_exact_size(egui::Vec2::splat(36.0), Sense::hover());
						ui.painter().rect_filled(preview_rect, 12, preview_fill);
						let preview_glyph = model::sanitize_custom_folder_icon(&editor.custom_icon);
						if !preview_glyph.is_empty() {
							paint_folder_glyph(ui, preview_rect, preview_fill, &preview_glyph);
						} else {
							icons::paint(
								ui.painter(),
								Icon::Folder,
								preview_rect.shrink(8.0),
								contrasting_glyph_color(preview_fill),
							);
						}
						let input_width = (ui.available_width() - 78.0).max(120.0);
						let edit_resp = ui
							.add_sized(
								egui::vec2(input_width, 32.0),
								egui::TextEdit::singleline(&mut editor.custom_icon)
									.align(egui::Align2::LEFT_CENTER)
									.hint_text("Emoji or symbol (e.g. ★)")
									.char_limit(model::MAX_CUSTOM_FOLDER_ICON_BYTES),
							)
							.labelled_by(icon_label.id);
						if edit_resp.changed() {
							editor.custom_icon =
								model::sanitize_custom_folder_icon(&editor.custom_icon);
						}
						if edit_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
							submit_enter = true;
						}
						let reset_btn = ui.add_enabled(
							!editor.custom_icon.is_empty(),
							egui::Button::new("Reset")
								.min_size(egui::vec2(64.0, 32.0))
								.corner_radius(6),
						);
						if reset_btn.clicked() {
							editor.custom_icon.clear();
						}
					});
					ui.add_space(4.0);
					ui.label(
						egui::RichText::new(
							"Shown inside the collapsed folder tile instead of the 2×2 server grid (up to 16 bytes).",
						)
						.size(12.0)
						.color(colors.muted),
					);
				});
				d.footer(|ui| {
					ui.add_enabled_ui(enabled, |ui| {
						if crate::dialog::action(
							ui,
							"guild-folders-server-folders-save",
							crate::dialog::Action::Primary,
						)
						.clicked() || (enabled && submit_enter)
						{
							change = Some(Edit::Customize(
								editor.id,
								editor.name.clone(),
								((editor.color[0] as u32) << 16)
									| ((editor.color[1] as u32) << 8)
									| editor.color[2] as u32,
							));
							custom_icon_save = Some((editor.id, editor.custom_icon.clone()));
							close = true;
						}
					});
					close |= crate::dialog::action(
						ui,
						"guild-folders-server-folders-cancel",
						crate::dialog::Action::Neutral,
					)
					.clicked();
				});
			});
			close |= response.close;
		}
		if let Some((folder_id, raw_icon)) = custom_icon_save {
			self.set_custom_folder_icon(folder_id, &raw_icon);
		}
		if close {
			self.folder_ui.editor = None;
		}
		if refresh && let Some(command) = state.load_guild_folders() {
			commands.push(command);
		}
		if let Some(change) = change
			&& let Some(mut settings) = state.guild_folders.clone()
		{
			if let Edit::Dissolve(id) = change {
				self.custom_folder_icons.remove(&id.to_string());
			}
			// Include newly joined servers without deleting unknown remote memberships;
			// keep them at the front so they stay put once seen by `sync_rows` above.
			let new_folders: Vec<_> = state
				.guilds
				.iter()
				.filter(|guild| {
					!settings
						.folders
						.iter()
						.any(|f| f.guild_ids.contains(&guild.id))
				})
				.map(|guild| standalone(guild.id))
				.collect();
			settings.folders.splice(0..0, new_folders);
			edit(&mut settings, change);
			if let Some(command) = state.save_guild_folders(settings) {
				commands.push(command);
			}
		}
		if let Some(guilds) = self.server_menu.mark_read_folder_requested.take()
			&& let Some(command) = state.prepare_mark_guilds_read(&guilds)
		{
			commands.push(command);
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use client_core::read_state::Event as ReadEvent;
	use model::{Channel, permissions as perms};

	fn readable_guild_state() -> State {
		let mut state = test_support::demo_state();
		test_support::seed_demo_folder_mosaic(&mut state);
		state.channels.push(Channel {
			user_limit: None,
			slowmode: 0,
			nsfw: false,
			id: Id(111),
			guild: Some(Id(11)),
			parent_id: None,
			kind: 0,
			position: 0,
			name: "synthetic-unread".into(),
			recipients: vec![],
			last_message: Some(Id(500)),
			icon: None,
			member_list_id: None,
			message_count: None,
			tags: None,
		});
		state.permissions.guilds.insert(
			Id(11),
			perms::Guild {
				id: Id(11),
				owner: Some(Id(1)),
				roles: None,
				member: None,
			},
		);
		state.permissions.channels.insert(
			Id(111),
			perms::Channel {
				id: Id(111),
				guild: Id(11),
				overwrites: Some(vec![]),
			},
		);
		state
			.apply_read_state(ReadEvent::Snapshot {
				entries: Some(vec![
					(Id(20), Some(Id(495)), 0),
					(Id(22), Some(Id(1)), 0),
					(Id(111), Some(Id(1)), 0),
				]),
				version: None,
				partial: false,
			})
			.unwrap();
		if let Some(dm) = state
			.channels
			.iter_mut()
			.find(|channel| channel.id == Id(22))
		{
			dm.last_message = Some(Id(500));
		}
		state
	}

	#[test]
	fn server_icon_restores_channel_once_in_standalone_and_expanded_folder() {
		for grouped in [false, true] {
			let mut state = test_support::demo_state();
			state.guilds[0].name = "Click target".into();
			state.guilds[0].icon = None;
			state.guild_folders = Some(Settings {
				folders: vec![Folder {
					id: grouped.then_some(7),
					..standalone(Id(10))
				}],
				..Default::default()
			});
			let _ = state.select(Id(21));
			let _ = state.select(Id(22));
			assert_eq!(state.selected, Some(Id(22)));
			let ctx = egui::Context::default();
			let mut view = MessagingUi::default();
			view.expanded_folders.push(7);
			view.folder_ui.expanded.insert(7);
			let frame = |view: &mut MessagingUi, state: &mut State, events| {
				let mut commands = Vec::new();
				let output = ctx.run_ui(
					egui::RawInput {
						screen_rect: Some(egui::Rect::from_min_size(
							egui::Pos2::ZERO,
							egui::vec2(200.0, 400.0),
						)),
						events,
						..Default::default()
					},
					|ui| view.server_folders(ui, state, &mut commands),
				);
				let position = output
					.shapes
					.iter()
					.find_map(|shape| match &shape.shape {
						egui::Shape::Text(text) if text.galley.text() == "Ct" => {
							Some(text.pos + text.galley.rect.center().to_vec2())
						}
						_ => None,
					})
					.expect("server icon must be rendered");
				output.drop_without_applying_deltas();
				(commands, position)
			};
			for _ in 0..3 {
				assert!(frame(&mut view, &mut state, vec![]).0.is_empty());
			}
			for repeat in [false, true] {
				let (_, pos) = frame(&mut view, &mut state, vec![]);
				let mut commands = Vec::new();
				for pressed in [true, false] {
					commands.extend(
						frame(
							&mut view,
							&mut state,
							vec![
								egui::Event::PointerMoved(pos),
								egui::Event::PointerButton {
									pos,
									button: egui::PointerButton::Primary,
									pressed,
									modifiers: egui::Modifiers::NONE,
								},
							],
						)
						.0,
					);
				}
				assert_eq!(view.guild, Some(Id(10)));
				assert_eq!(state.selected, Some(Id(21)));
				if repeat {
					assert!(
						commands.is_empty(),
						"repeated server clicks must not reload or join voice"
					);
				} else {
					assert!(
						matches!(
							commands.as_slice(),
							[Command::History {
								channel: Id(21),
								..
							}]
						),
						"server click must request only the selected channel history"
					);
				}
			}
		}
	}

	#[test]
	fn empty_and_left_server_folders_disappear_without_changing_settings() {
		for expanded in [false, true] {
			let mut state = test_support::demo_state();
			state.guild_folders = Some(Settings {
				folders: vec![
					Folder {
						id: Some(7),
						..Default::default()
					},
					Folder {
						id: Some(8),
						guild_ids: vec![Id(999)],
						..Default::default()
					},
					Folder {
						id: Some(9),
						guild_ids: vec![Id(10), Id(9999)],
						..Default::default()
					},
				],
				..Default::default()
			});
			let settings = state.guild_folders.clone();
			let mut folders = FolderUi::default();
			if expanded {
				folders.expanded.extend([7, 8, 9]);
			}
			assert!(folders.sync_rows(&state));
			assert!(
				!folders
					.rows
					.iter()
					.any(|(item, _)| matches!(item, Item::Folder(7 | 8)))
			);
			assert!(
				folders
					.rows
					.iter()
					.any(|(item, _)| *item == Item::Folder(9))
			);
			let guild = state.guild(Id(10)).unwrap().clone();
			state.guilds.retain(|guild| guild.id != Id(10));
			state.invalidate_navigation();
			assert!(folders.sync_rows(&state));
			assert!(
				!folders
					.rows
					.iter()
					.any(|(item, _)| matches!(item, Item::Folder(_)))
			);
			assert_eq!(state.guild_folders, settings);
			// A temporarily missing guild can return without losing its folder layout.
			state.guilds.push(guild);
			state.invalidate_navigation();
			assert!(folders.sync_rows(&state));
			assert!(
				folders
					.rows
					.iter()
					.any(|(item, _)| *item == Item::Folder(9))
			);
		}
	}

	#[test]
	fn folder_mark_read_acks_only_the_folder_servers_in_one_bulk_request() {
		let mut state = readable_guild_state();
		assert!(state.can_mark_guild_read(Id(10)));
		assert!(state.can_mark_guild_read(Id(11)));
		assert_eq!(state.unread(Id(22)), Some(true));
		assert!(state.can_mark_guilds_read(&[Id(999), Id(11)]));
		assert!(!state.can_mark_guilds_read(&[Id(999)]));

		let Some(Command::MarkAllRead { request, channels }) =
			state.prepare_mark_guilds_read(&[Id(10), Id(10), Id(999), Id(11)])
		else {
			panic!("folder should send one bulk acknowledgement");
		};
		assert!(!channels.is_empty());
		assert!(channels.iter().all(|(channel, _)| {
			state
				.channel(*channel)
				.is_some_and(|channel| matches!(channel.guild, Some(Id(10) | Id(11))))
		}));
		assert!(channels.iter().any(|(channel, _)| *channel == Id(111)));
		assert!(!state.can_mark_guilds_read(&[Id(10), Id(11)]));

		let acked = channels.len();
		state
			.apply_read_state(ReadEvent::AllAck {
				request,
				acked,
				result: Ok(()),
			})
			.unwrap();
		assert!(!state.can_mark_guilds_read(&[Id(10), Id(11)]));
		assert_eq!(
			state.unread(Id(22)),
			Some(true),
			"direct messages stay unread"
		);
		assert!(state.continue_mark_all_read().is_none());
	}

	#[test]
	fn folder_rows_reuse_the_catalog_during_message_churn() {
		let mut state = test_support::demo_state();
		let mut folders = FolderUi::default();
		assert!(folders.sync_rows(&state));
		let rows = folders.rows.as_ptr();
		for id in 1_000_000..1_000_010 {
			state.apply(client_core::Envelope {
				generation: state.generation,
				event: client_core::Event::Message(test_support::message(
					id,
					state.selected.unwrap(),
				)),
			});
			assert!(!folders.sync_rows(&state));
			assert_eq!(folders.rows.as_ptr(), rows);
		}
		state.revision += 1;
		assert!(folders.sync_rows(&state));
		state.invalidate_navigation();
		assert!(folders.sync_rows(&state));

		{
			let settings = Settings {
				folders: vec![
					Folder {
						id: Some(7),
						guild_ids: vec![Id(1), Id(2)],
						name: Some("Synthetic folder".into()),
						color: Some(0x123456),
					},
					standalone(Id(3)),
				],
				..Default::default()
			};
			let mut state = State {
				demo: true,
				guilds: (1..=3)
					.map(|id| model::Guild {
						banner: None,
						default_message_notifications: None,
						stickers: None,
						id: Id(id),
						name: "Synthetic server".into(),
						icon: None,
						emojis: None,
					})
					.collect(),
				guild_folders: Some(settings),
				..State::default()
			};
			let mut folders = FolderUi::default();
			assert!(folders.sync_rows(&state));
			assert_eq!(
				&*folders.rows,
				&[(Item::Folder(7), None), (Item::Server(Id(3)), None)]
			);
			for _ in 0..10 {
				assert!(!folders.sync_rows(&state));
			}
			folders.toggle(7, false);
			assert!(folders.sync_rows(&state));
			assert_eq!(
				&*folders.rows,
				&[
					(Item::Folder(7), Some((7, 0x123456))),
					(Item::Server(Id(1)), Some((7, 0x123456))),
					(Item::Server(Id(2)), Some((7, 0x123456))),
					(Item::Server(Id(3)), None),
				]
			);
			let mut changed = state.guild_folders.clone().unwrap();
			edit(
				&mut changed,
				Edit::Drop(Item::Server(Id(2)), Item::Server(Id(1)), Placement::Before),
			);
			edit(
				&mut changed,
				Edit::Customize(7, "New name".into(), 0xabcdef),
			);
			state.save_guild_folders(changed);
			assert!(folders.sync_rows(&state));
			assert_eq!(folders.rows[1], (Item::Server(Id(2)), Some((7, 0xabcdef))));
			assert_eq!(folders.rows[2], (Item::Server(Id(1)), Some((7, 0xabcdef))));
			let original = folders.rows.clone();
			state.demo = false;
			state.auth = client_core::auth::AuthState::Authenticated;
			state.gateway_connected = true;
			let mut changed = state.guild_folders.clone().unwrap();
			edit(&mut changed, Edit::Dissolve(7));
			let command = state.save_guild_folders(changed.clone()).unwrap();
			assert!(!folders.sync_rows(&state));
			state.command_rejected(command);
			assert!(!folders.sync_rows(&state));
			assert!(state.folders_error.is_some());
			assert_eq!(folders.rows, original);
			let client_core::Command::GuildFolders { request, .. } =
				state.save_guild_folders(changed.clone()).unwrap()
			else {
				panic!("expected GuildFolders command");
			};
			state.apply(client_core::Envelope {
				generation: state.generation,
				event: client_core::Event::GuildFolders {
					request,
					result: Ok(changed),
				},
			});
			assert!(folders.sync_rows(&state));
			assert_eq!(
				&*folders.rows,
				&[
					(Item::Server(Id(2)), None),
					(Item::Server(Id(1)), None),
					(Item::Server(Id(3)), None),
				]
			);
			assert!(folders.expanded.is_empty());
			let original = folders.rows.clone();
			let client_core::Command::GuildFolders { request, .. } =
				state.load_guild_folders().unwrap()
			else {
				panic!("expected GuildFolders command");
			};
			state.apply(client_core::Envelope {
				generation: state.generation,
				event: client_core::Event::GuildFolders {
					request,
					result: Err(client_core::auth::Failure::Network),
				},
			});
			assert!(folders.sync_rows(&state));
			assert!(state.folders_error.is_some());
			assert_eq!(folders.rows, original);
			state.logout();
			assert!(folders.sync_rows(&state));
			assert!(folders.rows.is_empty());
		}
	}

	#[test]
	fn wide_drop_zones_and_order_preserve_folder_membership() {
		let first = Item::Server(Id(1));
		let second = Item::Server(Id(2));
		let rows = [
			(
				first,
				egui::Rect::from_min_size(egui::pos2(12.0, 100.0), egui::Vec2::splat(48.0)),
			),
			(
				second,
				egui::Rect::from_min_size(egui::pos2(12.0, 160.0), egui::Vec2::splat(48.0)),
			),
		];
		for (y, expected) in [
			(40.0, Placement::Before),
			(114.0, Placement::Before),
			(124.0, Placement::Inside),
			(150.0, Placement::After),
			(250.0, Placement::After),
		] {
			assert_eq!(
				drop_target(&rows, Item::Server(Id(3)), y).unwrap().2,
				expected
			);
		}
		let mut settings = Settings {
			folders: vec![standalone(Id(1)), standalone(Id(2)), standalone(Id(3))],
			..Default::default()
		};
		edit(
			&mut settings,
			Edit::Drop(Item::Server(Id(3)), first, Placement::Before),
		);
		assert_eq!(
			settings
				.folders
				.iter()
				.flat_map(|f| &f.guild_ids)
				.copied()
				.collect::<Vec<_>>(),
			vec![Id(3), Id(1), Id(2)]
		);
		edit(
			&mut settings,
			Edit::Drop(Item::Server(Id(3)), second, Placement::After),
		);
		assert_eq!(
			settings
				.folders
				.iter()
				.flat_map(|f| &f.guild_ids)
				.copied()
				.collect::<Vec<_>>(),
			vec![Id(1), Id(2), Id(3)]
		);
		edit(&mut settings, Edit::Drop(first, second, Placement::Inside));
		let folder = settings.folders[0].id;
		edit(&mut settings, Edit::Drop(first, second, Placement::Before));
		assert_eq!(settings.folders[0].id, folder);
		assert_eq!(settings.folders[0].guild_ids, vec![Id(1), Id(2)]);
		assert!(settings.valid());
	}

	#[test]
	fn collapsed_folder_voice_badge_only_renders_for_own_call() {
		let mut state = test_support::demo_state();
		state.voice.active = None;
		state.guild_folders = Some(Settings {
			folders: vec![Folder {
				id: Some(42),
				name: Some("Voice Folder".into()),
				guild_ids: vec![Id(10)],
				..Default::default()
			}],
			..Default::default()
		});
		state.voice.roster = vec![client_core::voice::RosterEntry {
			guild: Id(10),
			channel: Id(20),
			participant: client_core::voice::Participant {
				user: Id(99),
				muted: false,
				deafened: false,
				server_muted: false,
				server_deafened: false,
				video: false,
				streaming: false,
			},
			member: None,
		}];
		let ctx = egui::Context::default();
		let mut view = MessagingUi::default();
		view.rail_cache.sync(&state);
		assert!(view.rail_cache.guild_voice(Id(10)));

		let run_render = |view: &mut MessagingUi, state: &mut State| {
			let mut commands = Vec::new();
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(200.0, 400.0),
					)),
					..Default::default()
				},
				|ui| view.server_folders(ui, state, &mut commands),
			);
			let shapes = output.shapes.clone();
			output.drop_without_applying_deltas();
			shapes
		};

		// When not in a call, collapsed folder must NOT paint a voice badge circle (radius 11.0 / 9.0)
		let shapes_without_own_call = run_render(&mut view, &mut state);
		let has_voice_badge = shapes_without_own_call
			.iter()
			.any(|shape| match &shape.shape {
				egui::Shape::Circle(circle) => {
					(circle.radius - 11.0).abs() < 0.1 || (circle.radius - 9.0).abs() < 0.1
				}
				_ => false,
			});
		assert!(
			!has_voice_badge,
			"Collapsed folder must not render a voice badge when other users are in voice"
		);

		// When the user IS in a call in that guild, the voice badge must be rendered
		state.voice.active = Some(client_core::voice::Call {
			channel: Id(20),
			guild: Some(Id(10)),
			connected_at: None,
			channel_started_at: None,
			server_muted: false,
			server_deafened: false,
			request: 1,
			phase: client_core::voice::Phase::Connected,
			muted: false,
			deafened: false,
			participants: vec![],
			camera: false,
			watching: Vec::new(),
			error: None,
			reconnecting: None,
		});
		let shapes_with_own_call = run_render(&mut view, &mut state);
		let has_voice_badge = shapes_with_own_call.iter().any(|shape| match &shape.shape {
			egui::Shape::Circle(circle) => {
				(circle.radius - 11.0).abs() < 0.1 || (circle.radius - 9.0).abs() < 0.1
			}
			_ => false,
		});
		assert!(
			has_voice_badge,
			"Collapsed folder must render a voice badge when local user is in call"
		);

		// When the call phase is Failed, the voice badge must NOT be rendered
		state.voice.active.as_mut().unwrap().phase = client_core::voice::Phase::Failed;
		let shapes_with_failed_call = run_render(&mut view, &mut state);
		let has_voice_badge_failed =
			shapes_with_failed_call
				.iter()
				.any(|shape| match &shape.shape {
					egui::Shape::Circle(circle) => {
						(circle.radius - 11.0).abs() < 0.1 || (circle.radius - 9.0).abs() < 0.1
					}
					_ => false,
				});
		assert!(
			!has_voice_badge_failed,
			"Collapsed folder must not render a voice badge when call phase is Failed"
		);
	}

	#[test]
	fn server_columns_widens_rail_and_lays_out_grid_cleanly() {
		let mut view = MessagingUi::default();
		// Clamping & exact widths for 1..=4 columns.
		for (cols, expected_width) in [
			(0, 72.0),
			(1, 72.0),
			(2, 128.0),
			(3, 184.0),
			(4, 240.0),
			(99, 240.0),
		] {
			view.server_columns = cols;
			assert_eq!(view.server_rail_width(), expected_width);
		}

		// Render a 2-column grid of 4 servers and confirm tiles sit across two columns.
		let mut state = test_support::demo_state();
		state.guilds = (1..=4)
			.map(|id| model::Guild {
				id: Id(id),
				name: format!("Col{id} Server"),
				icon: None,
				banner: None,
				default_message_notifications: None,
				emojis: None,
				stickers: None,
			})
			.collect();
		state.guild_folders = Some(Settings {
			folders: (1..=4).map(|id| standalone(Id(id))).collect(),
			..Default::default()
		});
		state.invalidate_navigation();

		let ctx = egui::Context::default();
		view.server_columns = 2;
		let mut commands = Vec::new();
		let output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(260.0, 500.0),
				)),
				..Default::default()
			},
			|ui| view.notification_rail(ui, &mut state, &mut commands),
		);
		let mut centers = Vec::new();
		for clipped in &output.shapes {
			if let egui::Shape::Text(text) = &clipped.shape
				&& matches!(text.galley.text(), "CS")
			{
				centers.push(text.pos + text.galley.rect.center().to_vec2());
			}
		}
		output.drop_without_applying_deltas();
		assert_eq!(centers.len(), 4, "all 4 server tiles must render");
		let min_x = centers.iter().map(|p| p.x).fold(f32::INFINITY, f32::min);
		let max_x = centers
			.iter()
			.map(|p| p.x)
			.fold(f32::NEG_INFINITY, f32::max);
		assert!(
			max_x - min_x >= 48.0,
			"2-column grid must place tiles in distinct horizontal columns (min_x={min_x}, max_x={max_x})"
		);
	}

	#[test]
	fn custom_folder_icon_renders_in_collapsed_tile_and_clamps_bounds() {
		let mut state = test_support::demo_state();
		state.guilds[0].name = "Alpha Guild".into();
		state.guilds[0].icon = None;
		state.guild_folders = Some(Settings {
			folders: vec![Folder {
				id: Some(77),
				name: Some("Favorites".into()),
				guild_ids: vec![Id(10)],
				color: Some(0x5865F2),
			}],
			..Default::default()
		});
		state.invalidate_navigation();

		let mut view = MessagingUi::default();
		// Overlong icon with control characters is sanitized & clamped <= 16 bytes.
		view.set_custom_folder_icon(77, " \n★\t ");
		assert_eq!(
			view.custom_folder_icons.get("77").map(String::as_str),
			Some("★")
		);
		view.set_custom_folder_icon(78, "🎮🎮🎮🎮🎮");
		let clamped = view.custom_folder_icons.get("78").unwrap();
		assert!(clamped.len() <= model::MAX_CUSTOM_FOLDER_ICON_BYTES);
		assert_eq!(clamped, "🎮🎮🎮🎮");

		// Enforce max 64 custom folder icon entries.
		for id in 100..200 {
			view.set_custom_folder_icon(id, "★");
		}
		assert_eq!(
			view.custom_folder_icons.len(),
			model::MAX_CUSTOM_FOLDER_ICONS
		);

		// Render collapsed folder tile with custom icon "★" and confirm glyph paints cleanly.
		let ctx = egui::Context::default();
		let mut commands = Vec::new();
		let output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(200.0, 400.0),
				)),
				..Default::default()
			},
			|ui| view.server_folders(ui, &mut state, &mut commands),
		);
		let painted_custom_glyph = output.shapes.iter().any(|shape| match &shape.shape {
			egui::Shape::Text(text) => text.galley.text() == "★",
			_ => false,
		});
		let painted_mosaic_initials = output.shapes.iter().any(|shape| match &shape.shape {
			egui::Shape::Text(text) => text.galley.text() == "AG",
			_ => false,
		});
		output.drop_without_applying_deltas();
		assert!(
			painted_custom_glyph,
			"collapsed folder must paint custom folder icon glyph when set"
		);
		assert!(
			!painted_mosaic_initials,
			"custom folder icon must replace the default 2x2 mosaic in collapsed folder tile"
		);
	}

	#[test]
	fn better_folders_auto_closes_previous_folder_in_headless_ui() {
		let mut state = test_support::demo_state();
		state.guilds = vec![
			model::Guild {
				id: Id(10),
				name: "Alpha".into(),
				icon: None,
				banner: None,
				default_message_notifications: None,
				emojis: None,
				stickers: None,
			},
			model::Guild {
				id: Id(11),
				name: "Beta".into(),
				icon: None,
				banner: None,
				default_message_notifications: None,
				emojis: None,
				stickers: None,
			},
		];
		state.guild_folders = Some(Settings {
			folders: vec![
				Folder {
					id: Some(1),
					name: Some("First".into()),
					guild_ids: vec![Id(10)],
					color: Some(0x5865F2),
				},
				Folder {
					id: Some(2),
					name: Some("Second".into()),
					guild_ids: vec![Id(11)],
					color: Some(0x57F287),
				},
			],
			..Default::default()
		});
		state.invalidate_navigation();

		let ctx = egui::Context::default();
		let mut view = MessagingUi::default();
		view.set_power_module_enabled(model::PowerModuleId::BetterFolders, true);
		view.set_custom_folder_icon(1, "F1");
		view.set_custom_folder_icon(2, "F2");

		let run_frame = |view: &mut MessagingUi, state: &mut State, events: Vec<egui::Event>| {
			let mut commands = Vec::new();
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(200.0, 400.0),
					)),
					events,
					..Default::default()
				},
				|ui| view.server_folders(ui, state, &mut commands),
			);
			let find_text = |needle: &str| {
				output.shapes.iter().find_map(|shape| match &shape.shape {
					egui::Shape::Text(text) if text.galley.text() == needle => {
						Some(text.pos + text.galley.rect.center().to_vec2())
					}
					_ => None,
				})
			};
			let f1 = find_text("F1");
			let f2 = find_text("F2");
			output.drop_without_applying_deltas();
			(f1, f2)
		};

		let click_at = |view: &mut MessagingUi, state: &mut State, pos: egui::Pos2| {
			for pressed in [true, false] {
				run_frame(
					view,
					state,
					vec![
						egui::Event::PointerMoved(pos),
						egui::Event::PointerButton {
							pos,
							button: egui::PointerButton::Primary,
							pressed,
							modifiers: egui::Modifiers::NONE,
						},
					],
				);
			}
		};

		let (f1, _) = run_frame(&mut view, &mut state, vec![]);
		let f1 = f1.expect("first folder tile rendered");
		click_at(&mut view, &mut state, f1);
		assert!(view.folder_ui.expanded.contains(&1));
		assert!(!view.folder_ui.expanded.contains(&2));

		let (_, f2) = run_frame(&mut view, &mut state, vec![]);
		let f2 = f2.expect("second folder tile rendered");
		click_at(&mut view, &mut state, f2);
		assert!(
			!view.folder_ui.expanded.contains(&1),
			"BetterFolders must auto-close the previously open folder"
		);
		assert!(
			view.folder_ui.expanded.contains(&2),
			"BetterFolders must expand the clicked folder"
		);
		assert_eq!(view.expanded_folders, vec![2]);
	}
}
