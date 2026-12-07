//! Forum containers: a searchable post list with Discord-style cards and one-post creation.
use crate::{avatars::Avatars, design, icons};
use client_core::{Command, MAX_CONTENT, State, forum::MAX_TITLE};
use egui::RichText;
use model::{
	Channel, Id,
	archives::Kind,
	forum::{Layout, Sort, Tag},
};

/// Filter chips beside Sort & View, and the smaller ones on a post card.
const TAG_HEIGHT: f32 = 30.0;
const CARD_TAG_HEIGHT: f32 = 24.0;
/// Tags a card lists before folding the rest into a "+N" pill.
const CARD_TAGS: usize = 3;
/// Edge of the starter image beside a post card.
const PREVIEW: f32 = 72.0;
/// Narrowest gallery tile before a row drops a column.
const GALLERY_TILE: f32 = 300.0;
/// Space between post cards and between gallery tiles.
const POST_GAP: f32 = 12.0;
/// A list [`card`] without tags: title, latest message and stats in its frame.
const POST_CARD_HEIGHT: f32 = 123.0;
/// A gallery [`tile`] below its art: the reserved tag row, title, latest message and stats.
const POST_TILE_TEXT_HEIGHT: f32 = 149.0;

fn sort_label(sort: Sort) -> String {
	crate::i18n::translate_if_key(match sort {
		Sort::Activity => "forum-sort-label-recent-activity",
		Sort::Created => "forum-sort-label-creation-date",
	})
}

#[derive(Default)]
struct Draft {
	title: String,
	body: String,
	/// Forum tags applied to the new post, in the order they were picked.
	tags: Vec<Id>,
	focus: bool,
	submitted: bool,
	/// The hover tray showing every chosen file is open.
	media_open: bool,
}

struct ForumListCache {
	forum: Id,
	generation: u64,
	revision: u64,
	sort: Sort,
	match_all: bool,
	query: String,
	tags: Vec<Id>,
	unlisted: bool,
	active_ids: Vec<Id>,
	archived_indices: Vec<usize>,
}

#[derive(Default)]
pub struct ForumUi {
	forum: Option<Id>,
	query: String,
	sort: Sort,
	layout: Layout,
	/// Tags that filter the list; a post matches when it carries any of them, or all with
	/// `match_all`.
	tags: Vec<Id>,
	match_all: bool,
	draft: Option<Draft>,
	emoji: crate::emoji::picker::Picker,
	/// A field whose context menu asked to paste from the system clipboard.
	pub(crate) paste: Option<egui::Id>,
	list_cache: Option<ForumListCache>,
}

const THUMB: f32 = 72.0;

/// The post title field, so a paste can target it before the composer runs.
pub(crate) fn title_id() -> egui::Id {
	egui::Id::unique("forum-post-title")
}

/// The post's first message field.
pub(crate) fn body_id() -> egui::Id {
	egui::Id::unique("forum-post-body")
}

/// Files chosen for the post's first message. The selection itself lives in the messaging
/// view's upload tray, so a forum never keeps a second copy of anything the user picked.
pub struct Staged<'a> {
	pub files: &'a [model::StagedAttachment],
	pub textures: &'a [Option<egui::TextureHandle>],
	/// Set to ask the desktop shell for the native file chooser.
	pub choose: &'a mut bool,
	/// Set to the index of a card the user removed.
	pub remove: &'a mut Option<usize>,
	/// Set to the index of a card whose spoiler flag the user toggled.
	pub toggle_spoiler: &'a mut Option<usize>,
	/// Set to the index of a card the user asked to edit.
	pub edit: &'a mut Option<usize>,
	/// Set to drop the whole selection, as discarding the draft does.
	pub clear: &'a mut bool,
	pub busy: bool,
}

/// Post open target: an active thread, or an archived row admitted through the archive view.
enum Open {
	Active(Id),
	Archived(Id),
}

impl ForumUi {
	pub fn show(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		forum: Id,
		commands: &mut Vec<Command>,
		(session, staged, images): (
			&mut crate::scroll::Session,
			&mut Staged<'_>,
			&mut crate::avatars::Avatars,
		),
		(menu, view, allow_escape): (
			&mut crate::channel::menu::ChannelMenu,
			crate::shortcuts::ShortcutView<'_>,
			bool,
		),
	) {
		if self.forum != Some(forum) {
			self.forum = Some(forum);
			self.query.clear();
			self.tags.clear();
			self.list_cache = None;
			// Each forum opens the way its moderators set it up; members may change it.
			let defaults = state.forum_defaults(forum).cloned().unwrap_or_default();
			self.sort = defaults.sort;
			self.layout = defaults.layout;
			self.match_all = defaults.match_all;
			self.discard_draft(staged);
		}
		if let Some(draft) = &mut self.draft
			&& draft.submitted
			&& state.posting.pending.is_none()
		{
			if state.posting.error.is_none() {
				self.draft = None;
			} else {
				draft.submitted = false;
			}
		}
		if allow_escape
			&& self.draft.is_some()
			&& ui.is_enabled()
			&& !self.emoji.is_open()
			&& ui.ctx().memory(|memory| memory.top_modal_layer().is_none())
			&& !egui::Popup::is_any_open(ui.ctx())
			&& ui
				.ctx()
				.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
		{
			if let Some(draft) = self.draft.as_mut().filter(|draft| draft.media_open) {
				draft.media_open = false;
			} else {
				self.discard_draft(staged);
			}
		}
		if let Some(command) = state.request_forum_posts(forum, false) {
			commands.push(command);
		}
		let colors = design::palette(ui);
		let mut open = None;
		let mut archive_request = None;
		let mut posts_request = false;
		let mut summary_requests = Vec::new();
		let mut author_lookup = Vec::new();
		session
			.attach(
				ui,
				("forum", forum),
				egui::ScrollArea::vertical().auto_shrink([false, false]),
			)
			.show(ui, |ui| {
				egui::Frame::new()
					.inner_margin(egui::Margin::symmetric(16, 12))
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						ui.spacing_mut().item_spacing.y = 12.0;
						self.toolbar(ui, state, forum);
						if self.draft.is_some() {
							self.composer(ui, state, forum, commands, staged, images);
						}
						ui.horizontal(|ui| {
							ui.spacing_mut().item_spacing.x = 8.0;
							self.sort_menu(ui);
							self.tag_filter(ui, state, forum, images);
						});
						// Only tags the forum still offers filter; a removed one matches nothing.
						let offered = state.forum_tags(forum);
						self.tags
							.retain(|id| offered.iter().any(|tag| tag.id == *id));
						let query_trimmed = self.query.trim();
						let filtered = !query_trimmed.is_empty() || !self.tags.is_empty();
						let archive = state
							.archives
							.as_ref()
							.filter(|view| view.parent == forum && view.kind == Kind::Public);
						let cache_hit = self.list_cache.as_ref().is_some_and(|cache| {
							cache.forum == forum
								&& cache.generation == state.generation
								&& cache.revision == state.revision
								&& cache.sort == self.sort
								&& cache.match_all == self.match_all
								&& cache.query == query_trimmed
								&& cache.tags == self.tags
						});
						if !cache_hit {
							let query_lower =
								(!query_trimmed.is_empty()).then(|| query_trimmed.to_lowercase());
							let (tags, all) = (&self.tags, self.match_all);
							let matches = |post: &Channel| {
								query_lower
									.as_deref()
									.is_none_or(|q| post.name.to_lowercase().contains(q))
									&& carries(post, tags, all)
							};
							let mut posts: Vec<&Channel> = state.forum_posts(forum);
							let unlisted = posts.is_empty();
							if self.sort == Sort::Created {
								posts.sort_unstable_by_key(|post| std::cmp::Reverse(post.id));
							}
							let mut archived_indices = Vec::new();
							let mut archived_ids = std::collections::HashSet::new();
							if let Some(page) = archive.and_then(|view| view.page.as_ref()) {
								for (idx, post) in page.threads.iter().enumerate() {
									if matches(post) {
										archived_indices.push(idx);
										archived_ids.insert(post.id);
									}
								}
							}
							let active_ids: Vec<Id> = posts
								.into_iter()
								.filter(|post| !archived_ids.contains(&post.id) && matches(post))
								.map(|post| post.id)
								.collect();
							self.list_cache = Some(ForumListCache {
								forum,
								generation: state.generation,
								revision: state.revision,
								sort: self.sort,
								match_all: self.match_all,
								query: query_trimmed.to_owned(),
								tags: self.tags.clone(),
								unlisted,
								active_ids,
								archived_indices,
							});
						}
						let cache = self.list_cache.as_ref().expect("forum cache populated");
						let active: Vec<&Channel> = cache
							.active_ids
							.iter()
							.filter_map(|&id| state.channel(id))
							.collect();
						let archived: Vec<&Channel> = archive
							.and_then(|view| view.page.as_ref())
							.map(|page| {
								cache
									.archived_indices
									.iter()
									.filter_map(|&idx| page.threads.get(idx))
									.collect()
							})
							.unwrap_or_default();
						let now = time::OffsetDateTime::now_utc();
						let loading = state.posts.parent == Some(forum) && state.posts.loading;
						// A first page shows placeholder cards; a later one only the footer line.
						let placeholder = loading && cache.unlisted && archived.is_empty();
						let archive_loading = archive.is_some_and(|view| view.loading);
						if active.is_empty() && archived.is_empty() && !loading {
							ui.add_space(24.0);
							ui.vertical_centered(|ui| {
								ui.label(
									design::semibold(
										ui,
										crate::i18n::translate_if_key(if filtered {
											"forum-show-no-posts-match"
										} else {
											"forum-show-no-posts-loaded"
										}),
										16.0,
									)
									.color(colors.text_strong),
								);
								ui.label(
									RichText::new(crate::i18n::translate_if_key(
										if !query_trimmed.is_empty() {
											"forum-show-press-enter-to-start-a-post-with-this-title"
										} else if filtered {
											"forum-show-no-loaded-post-carries-the-selected-tags-load-more-or"
										} else {
											"forum-show-nothing-is-posted-here-yet-archived-posts-load-on-request"
										},
									))
									.color(colors.muted),
								);
							});
						}
						if placeholder {
							posts_placeholder(
								ui,
								"forum-posts-footer-loading-posts",
								self.layout,
								None,
							);
						}
						let responses =
							posts_view(ui, state, images, (&active, false), self.layout, now);
						for (post, response) in active.iter().zip(responses) {
							if summary_requests.len() < client_core::forum::SUMMARY_BATCH
								&& ui.is_rect_visible(response.rect)
								&& state.needs_post_summary(post.id)
							{
								summary_requests.push(post.id);
							}
							if let Some(latest) = state
								.post_summary(post.id)
								.and_then(|summary| summary.latest.as_ref())
								&& !latest.webhook && latest.roles.is_empty()
								&& author_lookup.len() < client_core::member_search::LIMIT
								&& !author_lookup.contains(&latest.author_id)
							{
								author_lookup.push(latest.author_id);
							}
							menu.context(&response, state, post, view);
							if response.clicked() {
								open = Some(Open::Active(post.id));
							}
						}
						if !placeholder {
							posts_request = posts_footer(ui, state, forum);
						}
						// An archive request clears its page, so a loading archive lists nothing.
						if archive_loading {
							posts_placeholder(
								ui,
								"forum-archive-footer-loading-archived-posts",
								self.layout,
								Some(2),
							);
						}
						let responses =
							posts_view(ui, state, images, (&archived, true), self.layout, now);
						for (post, response) in archived.iter().zip(responses) {
							if summary_requests.len() < client_core::forum::SUMMARY_BATCH
								&& ui.is_rect_visible(response.rect)
								&& state.needs_post_summary(post.id)
							{
								summary_requests.push(post.id);
							}
							menu.context(&response, state, post, view);
							if response.clicked() {
								open = Some(Open::Archived(post.id));
							}
						}
						ui.add_space(4.0);
						archive_request = archive_footer(ui, state, forum, archive);
					});
			});
		if open.is_none()
			&& let Some(command) = state.request_post_summaries(summary_requests)
		{
			commands.push(command);
		}
		if let Some(command) = state.request_author_members(&author_lookup) {
			commands.push(command);
		}
		if let Some(open) = open {
			match open {
				Open::Active(id) => {
					if let Some(command) = state.select(id) {
						commands.push(command);
					}
				}
				Open::Archived(id) => {
					if let Some(command) = state.open_archived_thread(id) {
						commands.push(command);
					}
				}
			}
		} else if let Some(before) = archive_request
			&& let Some(command) = state.request_archives(forum, Kind::Public, before)
		{
			commands.push(command);
		} else if posts_request {
			state.posts.error = None;
			if let Some(command) = state.request_forum_posts(forum, state.posts.loaded > 0) {
				commands.push(command);
			}
		}
	}

	fn toolbar(&mut self, ui: &mut egui::Ui, state: &State, forum: Id) {
		let colors = design::palette(ui);
		egui::Frame::new()
			.fill(colors.raised)
			.stroke(egui::Stroke::new(1.0, colors.border))
			.corner_radius(8)
			.inner_margin(egui::Margin::symmetric(12, 8))
			.show(ui, |ui| {
				ui.set_width(ui.available_width());
				ui.horizontal(|ui| {
					ui.spacing_mut().item_spacing.x = 8.0;
					let allowed = state.can_create_post(forum);
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						let button = ui.add_enabled(
							allowed && self.draft.is_none(),
							egui::Button::new(
								design::medium(
									ui,
									crate::i18n::translate("forum-toolbar-new-post"),
									14.0,
								)
								.color(colors.accent_text),
							)
							.fill(colors.accent)
							.stroke(egui::Stroke::NONE)
							.corner_radius(8)
							.min_size(egui::vec2(0.0, 32.0)),
						);
						if button.clicked() {
							self.start_draft(String::new());
						}
						if !allowed && state.is_forum(forum) {
							button.on_disabled_hover_text(crate::i18n::translate(
								"forum-toolbar-posting-requires-a-connected-session-with-permission-to-send-here",
							));
						}
						ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
							icons::inline(ui, icons::Icon::Search, 20.0, colors.muted);
							let clear_pad = if self.query.is_empty() { 0.0 } else { 28.0 };
							let input = ui.add(
								egui::TextEdit::singleline(&mut self.query)
									.align(egui::Align2::LEFT_CENTER)
									.char_limit(MAX_TITLE)
									.frame(egui::Frame::NONE)
									.hint_text(crate::i18n::translate(
										"forum-toolbar-search-or-create-a-post",
									))
									.font(egui::TextStyle::Body)
									.desired_width((ui.available_width() - clear_pad).max(60.0)),
							);
							let input = input.accessible_name(crate::i18n::translate(
								"forum-toolbar-search-or-create-a-post",
							));
							if !self.query.is_empty()
								&& icons::button(
									ui,
									icons::Icon::Close,
									20.0,
									&crate::i18n::translate("friends-search-clear-search"),
								)
								.clicked()
							{
								self.query.clear();
							}
							if input.lost_focus()
								&& ui.input(|i| i.key_pressed(egui::Key::Enter))
								&& !self.query.trim().is_empty()
								&& self.draft.is_none() && allowed
							{
								let title = std::mem::take(&mut self.query);
								self.start_draft(title);
							}
						});
					});
				});
			});
	}

	#[cfg(feature = "demo")]
	pub(crate) fn preview(&mut self, forum: Id, tags: &[Id], draft: Option<&str>) {
		self.forum = Some(forum);
		self.tags = tags.to_vec();
		if let Some(title) = draft {
			self.start_draft(title.to_owned());
		}
	}

	#[cfg(feature = "demo")]
	pub(crate) fn preview_layout(&mut self, layout: Layout) {
		self.layout = layout;
	}

	fn start_draft(&mut self, title: String) {
		self.draft = Some(Draft {
			title: title.trim().chars().take(MAX_TITLE).collect(),
			body: String::new(),
			// Tags the list is filtered by are a good guess for what the post is about.
			tags: self
				.tags
				.iter()
				.take(model::forum::MAX_APPLIED_TAGS)
				.copied()
				.collect(),
			focus: true,
			submitted: false,
			media_open: false,
		});
	}

	fn sort_menu(&mut self, ui: &mut egui::Ui) {
		let colors = design::palette(ui);
		let button = action_pill(
			ui,
			(
				Some(icons::Icon::SortArrows),
				Some(icons::Icon::ChevronDown),
			),
			"forum-sort-menu-sort-view",
			TAG_HEIGHT,
			false,
		)
		.on_hover_text(format!(
			"{} {}, {} {}",
			crate::i18n::translate("forum-sort-menu-sorted-by"),
			sort_label(self.sort).to_lowercase(),
			crate::i18n::translate_if_key(match self.layout {
				Layout::List => "forum-sort-menu-list-2",
				Layout::Gallery => "forum-sort-menu-gallery-2",
			}),
			crate::i18n::translate("forum-sort-menu-view")
		));
		egui::Popup::menu(&button)
			.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
			.show(|ui| {
				ui.set_min_width(200.0);
				ui.spacing_mut().item_spacing.y = 6.0;
				ui.label(design::eyebrow(
					ui,
					crate::i18n::translate("forum-sort-menu-sort-by"),
					colors.muted,
				));
				for sort in [Sort::Activity, Sort::Created] {
					ui.radio_value(&mut self.sort, sort, sort_label(sort));
				}
				ui.separator();
				ui.label(design::eyebrow(
					ui,
					crate::i18n::translate("forum-sort-menu-view-as"),
					colors.muted,
				));
				ui.radio_value(
					&mut self.layout,
					Layout::List,
					crate::i18n::translate("forum-sort-menu-list"),
				);
				ui.radio_value(
					&mut self.layout,
					Layout::Gallery,
					crate::i18n::translate("forum-sort-menu-gallery"),
				);
			});
	}

	/// Discord's tag bar: the tags that fit as toggles, then a menu holding all of them.
	fn tag_filter(&mut self, ui: &mut egui::Ui, state: &State, forum: Id, images: &mut Avatars) {
		let colors = design::palette(ui);
		let offered = state.forum_tags(forum);
		if offered.is_empty() {
			return;
		}
		let (rule, _) = ui.allocate_exact_size(egui::vec2(1.0, 20.0), egui::Sense::hover());
		ui.painter().rect_filled(rule, 0, colors.border);
		let menu_label = if self.tags.is_empty() {
			crate::i18n::translate("forum-tag-filter-all")
		} else {
			crate::i18n::translate_args(
				"forum-tag-filter-selected",
				&[("count", &self.tags.len().to_string())],
			)
		};
		let menu_width = action_width(ui, &menu_label, TAG_HEIGHT, 1);
		let mut folded = false;
		for tag in offered {
			if pill_width(ui, tag, TAG_HEIGHT) + ui.spacing().item_spacing.x + menu_width
				> ui.available_width()
			{
				folded = true;
				break;
			}
			let selected = self.tags.contains(&tag.id);
			if tag_pill(
				ui,
				(images, state.demo),
				tag,
				selected,
				TAG_HEIGHT,
				egui::Sense::click(),
			)
			.clicked()
			{
				toggle(&mut self.tags, tag.id, usize::MAX);
			}
		}
		let button = action_pill(
			ui,
			(None, Some(icons::Icon::ChevronDown)),
			&menu_label,
			TAG_HEIGHT,
			!self.tags.is_empty(),
		);
		let button = if folded {
			button.on_hover_text(crate::i18n::translate("forum-tag-filter-more-tags"))
		} else {
			button
		};
		egui::Popup::menu(&button)
			.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
			.show(|ui| {
				ui.set_max_width(360.0);
				ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
				ui.horizontal(|ui| {
					ui.label(
						design::semibold(
							ui,
							crate::i18n::translate("forum-tag-filter-select-tags"),
							15.0,
						)
						.color(colors.muted),
					);
					count_badge(ui, self.tags.len());
				});
				ui.horizontal_wrapped(|ui| {
					for tag in offered {
						let selected = self.tags.contains(&tag.id);
						if tag_pill(
							ui,
							(images, state.demo),
							tag,
							selected,
							TAG_HEIGHT,
							egui::Sense::click(),
						)
						.clicked()
						{
							toggle(&mut self.tags, tag.id, usize::MAX);
						}
					}
				});
				ui.horizontal(|ui| {
					ui.label(
						RichText::new(crate::i18n::translate("forum-tag-filter-match"))
							.size(13.0)
							.color(colors.muted),
					);
					ui.radio_value(
						&mut self.match_all,
						false,
						crate::i18n::translate("forum-tag-filter-some"),
					)
					.on_hover_text(crate::i18n::translate(
						"forum-tag-filter-show-posts-with-any-selected-tag",
					));
					ui.radio_value(
						&mut self.match_all,
						true,
						crate::i18n::translate("forum-tag-filter-all"),
					)
					.on_hover_text(crate::i18n::translate(
						"forum-tag-filter-show-only-posts-with-every-selected-tag",
					));
				});
				ui.separator();
				if ui
					.add_enabled(
						!self.tags.is_empty(),
						egui::Button::new(
							RichText::new(crate::i18n::translate("forum-tag-filter-clear-all"))
								.color(colors.link),
						)
						.frame(false),
					)
					.clicked()
				{
					self.tags.clear();
				}
			});
	}

	/// Drop the draft and anything staged with it; a discarded post keeps no selection.
	fn discard_draft(&mut self, staged: &mut Staged<'_>) {
		if self.draft.take().is_some() && !staged.files.is_empty() {
			*staged.clear = true;
		}
	}

	/// Discord's post composer: one card holding the title, the first message, its images and
	/// the actions that send them together.
	fn composer(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		forum: Id,
		commands: &mut Vec<Command>,
		staged: &mut Staged<'_>,
		images: &mut Avatars,
	) {
		let colors = design::palette(ui);
		let files_allowed = state.can_attach_post(forum);
		let posting = state.posting.pending.is_some() || staged.busy;
		let error = state.posting.error;
		let emoji = &mut self.emoji;
		let paste = &mut self.paste;
		let Some(draft) = self.draft.as_mut() else {
			return;
		};
		let mut submit = false;
		let mut cancel = false;
		egui::Frame::new()
			.fill(colors.raised)
			.stroke(egui::Stroke::new(1.0, colors.border))
			.corner_radius(12)
			.show(ui, |ui| {
				ui.set_width(ui.available_width());
				ui.spacing_mut().item_spacing.y = 0.0;
				egui::Frame::new()
					.inner_margin(egui::Margin::symmetric(16, 14))
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						ui.horizontal_top(|ui| {
							ui.spacing_mut().item_spacing.x = 10.0;
							if icons::button(
								ui,
								icons::Icon::Close,
								24.0,
								&crate::i18n::translate("forum-composer-discard-this-post"),
							)
							.clicked()
							{
								cancel = true;
							}
							let fields = (ui.available_width() - THUMB - 10.0).max(160.0);
							ui.vertical(|ui| {
								ui.set_width(fields);
								ui.spacing_mut().item_spacing.y = 4.0;
								let title_selection =
									crate::text_menu::selection_for_menu(ui.ctx(), title_id());
								let mut title = ui.add(
									egui::TextEdit::singleline(&mut draft.title)
										.id(title_id())
										.align(egui::Align2::LEFT_CENTER)
										.char_limit(MAX_TITLE)
										.frame(egui::Frame::NONE)
										.font(egui::FontId::new(
											20.0,
											design::semibold_family(ui.ctx()),
										))
										.text_color(colors.text_strong)
										.hint_text(
											design::semibold(
												ui,
												crate::i18n::translate("forum-composer-title"),
												20.0,
											)
											.color(colors.muted),
										)
										.desired_width(f32::INFINITY),
								);
								if crate::text_menu::show(
									&mut title,
									title_id(),
									&mut draft.title,
									true,
									title_selection,
								) {
									*paste = Some(title_id());
								}
								let title = title.accessible_name(crate::i18n::translate(
									"forum-composer-title",
								));
								if draft.focus {
									title.request_focus();
									draft.focus = false;
								}
								let body_selection =
									crate::text_menu::selection_for_menu(ui.ctx(), body_id());
								let mut body = ui.add(
									egui::TextEdit::multiline(&mut draft.body)
										.id(body_id())
										.char_limit(
											MAX_CONTENT + model::message_options::PREFIX_ALLOWANCE,
										)
										.frame(egui::Frame::NONE)
										.hint_text(
											RichText::new(crate::i18n::translate(
												"forum-composer-enter-a-message",
											))
											.size(15.0)
											.color(colors.muted),
										)
										.desired_rows(3)
										.desired_width(f32::INFINITY),
								);
								if crate::text_menu::show(
									&mut body,
									body_id(),
									&mut draft.body,
									true,
									body_selection,
								) {
									*paste = Some(body_id());
								}
								body.accessible_name(crate::i18n::translate(
									"forum-composer-enter-a-message",
								));
								post_tags(ui, state, forum, &mut draft.tags, images);
							});
							// Discord parks the image control beside the fields, not under them.
							ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
								let enabled = files_allowed
									&& !posting && staged.files.len()
									< client_core::MAX_ATTACHMENTS;
								media_box(
									ui,
									staged,
									enabled,
									files_allowed,
									&mut draft.media_open,
								);
							});
						});
					});
				let (rule, _) = ui.allocate_exact_size(
					egui::vec2(ui.available_width(), 1.0),
					egui::Sense::hover(),
				);
				ui.painter().rect_filled(rule, 0, colors.border);
				egui::Frame::new()
					.inner_margin(egui::Margin::symmetric(12, 10))
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						ui.horizontal(|ui| {
							ui.spacing_mut().item_spacing.x = 8.0;
							let mut inserted = None;
							emoji.unicode_button_with(ui, &mut inserted, false);
							if let Some(text) = inserted {
								// This composer tracks no caret, so a pick lands at the end.
								crate::emoji::picker::insert(
									&mut draft.body,
									&text,
									None,
									MAX_CONTENT,
									false,
								);
							}
							ui.with_layout(
								egui::Layout::right_to_left(egui::Align::Center),
								|ui| {
									let ready = state.can_create_post(forum)
										&& !draft.title.trim().is_empty()
										&& model::message_options::valid(
											model::message_options::starter(&draft.body),
											MAX_CONTENT,
											!staged.files.is_empty(),
										) && (!draft.tags.is_empty()
										|| !state.forum_requires_tag(forum));
									let post = ui.add_enabled(
										ready && !draft.submitted && !posting,
										egui::Button::new(
											design::medium(
												ui,
												crate::i18n::translate("forum-composer-post"),
												14.0,
											)
											.color(colors.accent_text),
										)
										.fill(colors.accent)
										.stroke(egui::Stroke::NONE)
										.corner_radius(8)
										.min_size(egui::vec2(96.0, 34.0)),
									);
									submit = post.clicked();
									if posting {
										ui.label(
											RichText::new(crate::i18n::translate(
												"forum-composer-posting",
											))
											.color(colors.muted),
										);
									} else if let Some(error) = error {
										ui.label(RichText::new(error).color(colors.danger));
									}
									ui.label(
										RichText::new(format!(
											"{}/{MAX_TITLE} · {}/{MAX_CONTENT}",
											draft.title.chars().count(),
											model::message_options::content(
												model::message_options::starter(&draft.body)
											)
											.0
											.chars()
											.count()
										))
										.size(11.0)
										.color(colors.muted),
									);
								},
							);
						});
					});
			});
		if cancel {
			self.discard_draft(staged);
			state.posting.error = None;
		} else if submit {
			let wire_names: Vec<String> = staged
				.files
				.iter()
				.map(model::StagedAttachment::wire_filename)
				.collect();
			let names: Vec<&str> = wire_names.iter().map(String::as_str).collect();
			if let Some(command) = state.create_post_with_attachments(
				forum,
				&draft.title,
				&draft.body,
				&names,
				&draft.tags,
			) {
				draft.submitted = true;
				commands.push(command);
			}
		}
	}
}

/// Discord's post media control: an add button, or the first chosen file with the number
/// chosen; hovering it opens a tray with every file, its remove buttons and another add button.
fn media_box(
	ui: &mut egui::Ui,
	staged: &mut Staged<'_>,
	enabled: bool,
	files_allowed: bool,
	open: &mut bool,
) {
	let colors = design::palette(ui);
	let hint = if files_allowed {
		crate::i18n::translate("forum-composer-add-images-or-files-up-to-10-files-and-500")
	} else {
		crate::i18n::translate("forum-composer-attaching-files-is-unavailable-in-this-forum")
	};
	if staged.files.is_empty() {
		*open = false;
		let response = add_tile(ui, enabled);
		if response.clicked() {
			*staged.choose = true;
		}
		response.on_hover_text(hint);
		return;
	}
	let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(THUMB), egui::Sense::click());
	media_tile(ui, rect, staged, 0);
	let count = staged.files.len().to_string();
	let badge = egui::Rect::from_center_size(
		rect.right_top() + egui::vec2(-4.0, 4.0),
		egui::vec2(if count.len() > 1 { 26.0 } else { 20.0 }, 20.0),
	);
	ui.painter().rect(
		badge,
		10,
		colors.accent,
		egui::Stroke::new(2.0, colors.raised),
		egui::StrokeKind::Outside,
	);
	ui.painter().text(
		badge.center(),
		egui::Align2::CENTER_CENTER,
		&count,
		egui::FontId::new(12.0, design::semibold_family(ui.ctx())),
		colors.accent_text,
	);
	response.widget_info(|| {
		egui::WidgetInfo::labeled(
			egui::Role::Button,
			true,
			crate::i18n::translate_count("forum-composer-attached-files", staged.files.len(), &[]),
		)
	});
	if response.hovered() || response.has_focus() || response.clicked() {
		*open = true;
	}
	if !*open {
		return;
	}
	const GAP: f32 = 8.0;
	const PAD: f32 = 8.0;
	let tiles = staged.files.len() + usize::from(enabled);
	let width = tiles as f32 * THUMB + (tiles - 1) as f32 * GAP + 2.0 * PAD;
	let width = width.min(ui.ctx().viewport_rect().width() - 2.0 * PAD);
	let mut tray_focused = false;
	let tray_id = ui.scope_id().with("post-media-tray");
	let shown = egui::Area::new(tray_id)
		.order(egui::Order::Foreground)
		.fixed_pos(rect.right_top() + egui::vec2(PAD - width, -PAD))
		.show(ui.ctx(), |ui| {
			egui::Frame::new()
				.fill(colors.raised)
				.stroke(egui::Stroke::new(1.0, colors.border))
				.corner_radius(12)
				.inner_margin(PAD)
				.shadow(ui.visuals().popup_shadow)
				.show(ui, |ui| {
					ui.set_width((width - 2.0 * PAD).max(THUMB));
					ui.horizontal_wrapped(|ui| {
						ui.spacing_mut().item_spacing.x = GAP;
						for index in 0..staged.files.len() {
							let (tile, hovered) = ui.allocate_exact_size(
								egui::Vec2::splat(THUMB),
								egui::Sense::hover(),
							);
							media_tile(ui, tile, staged, index);
							let sense = if staged.busy {
								egui::Sense::hover()
							} else {
								egui::Sense::click()
							};
							let spoiler_rect =
								egui::Rect::from_min_size(tile.left_top(), egui::Vec2::splat(24.0));
							let edit_rect = egui::Rect::from_min_size(
								tile.left_top() + egui::vec2(24.0, 0.0),
								egui::Vec2::splat(24.0),
							);
							let remove_rect = egui::Rect::from_min_size(
								tile.left_top() + egui::vec2(48.0, 0.0),
								egui::Vec2::splat(24.0),
							);
							let spoiler_btn =
								ui.interact(spoiler_rect, tray_id.with(("spoiler", index)), sense);
							let edit_btn =
								ui.interact(edit_rect, tray_id.with(("edit", index)), sense);
							let remove_btn =
								ui.interact(remove_rect, tray_id.with(("remove", index)), sense);
							tray_focused |= spoiler_btn.has_focus()
								|| edit_btn.has_focus() || remove_btn.has_focus();
							let show_controls = !staged.busy
								&& (hovered.hovered()
									|| spoiler_btn.hovered() || spoiler_btn.has_focus()
									|| edit_btn.hovered() || edit_btn.has_focus()
									|| remove_btn.hovered() || remove_btn.has_focus());
							let file = &staged.files[index];
							if show_controls {
								for (rect, btn, icon, tint) in [
									(
										spoiler_rect,
										&spoiler_btn,
										icons::Icon::EyeSlash,
										if file.spoiler {
											colors.accent
										} else {
											colors.text_strong
										},
									),
									(
										edit_rect,
										&edit_btn,
										icons::Icon::Pencil,
										colors.text_strong,
									),
									(remove_rect, &remove_btn, icons::Icon::Trash, colors.danger),
								] {
									ui.painter().rect_filled(
										rect.shrink(1.0),
										6,
										egui::Color32::from_black_alpha(if btn.hovered() {
											225
										} else {
											175
										}),
									);
									icons::paint(ui.painter(), icon, rect.shrink(5.0), tint);
								}
							}
							let name = &file.filename;
							spoiler_btn.widget_info(|| {
								egui::WidgetInfo::labeled(
									egui::Role::Button,
									!staged.busy,
									crate::i18n::translate(if file.spoiler {
										"attachments-pending-card-remove-spoiler"
									} else {
										"attachments-pending-card-mark-spoiler"
									}),
								)
							});
							edit_btn.widget_info(|| {
								egui::WidgetInfo::labeled(
									egui::Role::Button,
									!staged.busy,
									crate::i18n::translate(
										"attachments-pending-card-edit-attachment",
									),
								)
							});
							remove_btn.widget_info(|| {
								egui::WidgetInfo::labeled(
									egui::Role::Button,
									!staged.busy,
									crate::i18n::translate_args(
										"forum-composer-remove-file",
										&[("file", name)],
									),
								)
							});
							if spoiler_btn.clicked() {
								*staged.toggle_spoiler = Some(index);
							}
							if edit_btn.clicked() {
								*staged.edit = Some(index);
							}
							if remove_btn.clicked() {
								*staged.remove = Some(index);
							}
							hovered.on_hover_text(name);
						}
						if enabled {
							let add = add_tile(ui, true);
							tray_focused |= add.has_focus();
							if add.clicked() {
								*staged.choose = true;
							}
							add.on_hover_text(hint.clone());
						}
					});
				});
		});
	// Keep keyboard controls alive even when the pointer is outside the tray.
	let pointer = ui.ctx().pointer_hover_pos();
	let kept = pointer.is_some_and(|pointer| {
		shown.response.rect.expand(4.0).contains(pointer) || rect.contains(pointer)
	}) || response.has_focus()
		|| tray_focused;
	if !kept {
		*open = false;
	}
}

/// The square add-images button.
fn add_tile(ui: &mut egui::Ui, enabled: bool) -> egui::Response {
	let colors = design::palette(ui);
	let (rect, response) = ui.allocate_exact_size(
		egui::Vec2::splat(THUMB),
		if enabled {
			egui::Sense::click()
		} else {
			egui::Sense::hover()
		},
	);
	let hovered = enabled && (response.hovered() || response.has_focus());
	ui.painter().rect(
		rect,
		10,
		if hovered {
			colors.hover
		} else {
			colors.sidebar
		},
		egui::Stroke::new(1.0, colors.border),
		egui::StrokeKind::Inside,
	);
	icons::paint(
		ui.painter(),
		icons::Icon::Image,
		egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(30.0)),
		if !enabled {
			colors.muted.gamma_multiply(0.5)
		} else if hovered {
			colors.text_strong
		} else {
			colors.text
		},
	);
	response.widget_info(|| {
		egui::WidgetInfo::labeled(
			egui::Role::Button,
			enabled,
			crate::i18n::translate("forum-composer-add-images-to-this-post"),
		)
	});
	response
}

/// One chosen file: its image, or its file-type icon.
fn media_tile(ui: &egui::Ui, rect: egui::Rect, staged: &Staged<'_>, index: usize) {
	let colors = design::palette(ui);
	let file = &staged.files[index];
	match staged.textures.get(index).and_then(Option::as_ref) {
		Some(texture) => {
			crate::emoji::picker::paint_cover(ui, rect, (texture.id(), texture.resolution()), 10);
		}
		None => {
			ui.painter().rect(
				rect,
				10,
				colors.sidebar,
				egui::Stroke::new(1.0, colors.border),
				egui::StrokeKind::Inside,
			);
			let kind = crate::attachments::file_kind(&file.filename, None);
			icons::paint(
				ui.painter(),
				kind.icon(),
				egui::Rect::from_center_size(rect.center(), egui::Vec2::splat(30.0)),
				colors.text,
			);
		}
	}
	if file.spoiler {
		ui.painter().rect_filled(
			rect,
			10,
			egui::Color32::from_rgba_unmultiplied(15, 16, 20, 180),
		);
		ui.painter().text(
			rect.center(),
			egui::Align2::CENTER_CENTER,
			crate::i18n::translate("attachments-pending-card-spoiler-pill"),
			egui::FontId::new(9.5, design::semibold_family(ui.ctx())),
			egui::Color32::WHITE,
		);
	}
}

/// Add or remove one tag, refusing additions past `limit`.
fn toggle(tags: &mut Vec<Id>, id: Id, limit: usize) {
	if let Some(index) = tags.iter().position(|known| *known == id) {
		tags.remove(index);
	} else if tags.len() < limit {
		tags.push(id);
	}
}

/// Does a post carry the selected tags: any of them, or every one with `all`?
fn carries(post: &Channel, selected: &[Id], all: bool) -> bool {
	let applied = post
		.tags
		.as_deref()
		.map_or(&[][..], |tags| tags.applied.as_slice());
	selected.is_empty()
		|| if all {
			selected.iter().all(|id| applied.contains(id))
		} else {
			selected.iter().any(|id| applied.contains(id))
		}
}

/// The composer's tag row: picked tags (click to remove) and a menu offering the rest.
fn post_tags(
	ui: &mut egui::Ui,
	state: &State,
	forum: Id,
	picked: &mut Vec<Id>,
	images: &mut Avatars,
) {
	let offered = state.forum_tags(forum);
	if offered.is_empty() {
		return;
	}
	let colors = design::palette(ui);
	let demo = state.demo;
	let required = state.forum_requires_tag(forum);
	picked.retain(|id| offered.iter().any(|tag| tag.id == *id));
	ui.add_space(6.0);
	ui.horizontal_wrapped(|ui| {
		ui.spacing_mut().item_spacing = egui::vec2(6.0, 6.0);
		let mut removed = None;
		for tag in offered.iter().filter(|tag| picked.contains(&tag.id)) {
			if tag_pill(
				ui,
				(images, demo),
				tag,
				true,
				CARD_TAG_HEIGHT,
				egui::Sense::click(),
			)
			.on_hover_text(crate::i18n::translate("forum-post-tags-remove-tag"))
			.clicked()
			{
				removed = Some(tag.id);
			}
		}
		picked.retain(|id| Some(*id) != removed);
		let full = picked.len() >= model::forum::MAX_APPLIED_TAGS;
		let button = ui
			.add_enabled_ui(!full, |ui| {
				action_pill(
					ui,
					(Some(icons::Icon::Plus), None),
					if picked.is_empty() {
						"forum-post-tags-add-tags"
					} else {
						"forum-post-tags-add-tag"
					},
					CARD_TAG_HEIGHT,
					false,
				)
			})
			.inner;
		let button = if full {
			button.on_disabled_hover_text(crate::i18n::translate(
				"forum-post-tags-a-post-can-carry-up-to-5-tags",
			))
		} else {
			button
		};
		if required && picked.is_empty() {
			ui.label(
				RichText::new(crate::i18n::translate(
					"forum-post-tags-this-forum-requires-a-tag",
				))
				.size(12.0)
				.color(colors.muted),
			);
		}
		egui::Popup::menu(&button)
			.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
			.show(|ui| {
				ui.set_max_width(360.0);
				ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
				ui.horizontal(|ui| {
					ui.label(
						design::semibold(
							ui,
							crate::i18n::translate("forum-post-tags-select-tags"),
							15.0,
						)
						.color(colors.muted),
					);
					count_badge(ui, picked.len());
					ui.label(
						RichText::new(format!(
							"{} {}",
							crate::i18n::translate("forum-post-tags-up-to"),
							model::forum::MAX_APPLIED_TAGS
						))
						.size(12.0)
						.color(colors.muted),
					);
				});
				ui.horizontal_wrapped(|ui| {
					for tag in offered {
						let selected = picked.contains(&tag.id);
						let allowed = selected
							|| (picked.len() < model::forum::MAX_APPLIED_TAGS
								&& state.can_apply_tag(forum, tag));
						let pill = ui
							.add_enabled_ui(allowed, |ui| {
								tag_pill(
									ui,
									(images, demo),
									tag,
									selected,
									TAG_HEIGHT,
									egui::Sense::click(),
								)
							})
							.inner;
						let pill = if tag.moderated && !state.can_apply_tag(forum, tag) {
							pill.on_disabled_hover_text(crate::i18n::translate(
								"forum-post-tags-only-moderators-can-apply-this-tag",
							))
						} else {
							pill
						};
						if pill.clicked() {
							toggle(picked, tag.id, model::forum::MAX_APPLIED_TAGS);
						}
					}
				});
			});
	});
}

fn action_width(ui: &egui::Ui, label: &str, height: f32, icons: usize) -> f32 {
	let text = ui
		.painter()
		.layout_no_wrap(label.to_owned(), tag_font(ui, height), egui::Color32::WHITE)
		.size()
		.x;
	(height * 0.45).round() * 2.0 + text + icons as f32 * ((height * 0.5).round() + 6.0)
}

/// A pill button with an optional icon before and after its label.
fn action_pill(
	ui: &mut egui::Ui,
	(leading, trailing): (Option<icons::Icon>, Option<icons::Icon>),
	label: &str,
	height: f32,
	active: bool,
) -> egui::Response {
	let label = crate::i18n::translate_if_key(label);
	let colors = design::palette(ui);
	let count = usize::from(leading.is_some()) + usize::from(trailing.is_some());
	let (rect, response) = ui.allocate_exact_size(
		egui::vec2(action_width(ui, &label, height, count), height),
		egui::Sense::click(),
	);
	let enabled = ui.is_enabled();
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, &label));
	if !ui.is_rect_visible(rect) {
		return response;
	}
	let hot = enabled && (response.hovered() || response.has_focus());
	let fill = if active || response.is_pointer_button_down_on() {
		colors.selected
	} else if hot {
		colors.hover
	} else {
		colors.raised
	};
	let text = match (enabled, active || hot) {
		(false, _) => colors.muted.gamma_multiply(0.5),
		(true, true) => colors.text_strong,
		(true, false) => colors.muted,
	};
	let painter = ui.painter();
	painter.rect(
		rect,
		height / 2.0,
		fill,
		egui::Stroke::new(1.0, colors.border),
		egui::StrokeKind::Inside,
	);
	if response.has_focus() {
		painter.rect_stroke(
			rect.expand(2.0),
			height / 2.0 + 2.0,
			egui::Stroke::new(2.0, colors.accent),
			egui::StrokeKind::Outside,
		);
	}
	let icon_size = (height * 0.5).round();
	let mut x = rect.left() + (height * 0.45).round();
	let icon_rect = |x: f32| {
		egui::Rect::from_min_size(
			egui::pos2(x, rect.center().y - icon_size / 2.0),
			egui::Vec2::splat(icon_size),
		)
	};
	if let Some(icon) = leading {
		icons::paint(painter, icon, icon_rect(x), text);
		x += icon_size + 6.0;
	}
	let galley = painter.layout_no_wrap(label, tag_font(ui, height), text);
	let width = galley.size().x;
	painter.galley(
		egui::pos2(x, rect.center().y - galley.size().y / 2.0),
		galley,
		text,
	);
	if let Some(icon) = trailing {
		icons::paint(painter, icon, icon_rect(x + width + 6.0), text);
	}
	response
}

/// The accent count beside "Select Tags".
fn count_badge(ui: &mut egui::Ui, count: usize) {
	let colors = design::palette(ui);
	let galley = ui.painter().layout_no_wrap(
		count.to_string(),
		egui::FontId::new(12.0, design::semibold_family(ui.ctx())),
		colors.accent_text,
	);
	let (rect, _) = ui.allocate_exact_size(
		egui::vec2((galley.size().x + 10.0).max(20.0), 20.0),
		egui::Sense::hover(),
	);
	ui.painter().rect_filled(rect, 10, colors.accent);
	ui.painter().galley(
		rect.center() - galley.size() / 2.0,
		galley,
		colors.accent_text,
	);
}

fn tag_font(ui: &egui::Ui, height: f32) -> egui::FontId {
	egui::FontId::new(
		if height < TAG_HEIGHT { 12.0 } else { 14.0 },
		design::semibold_family(ui.ctx()),
	)
}

/// Does this emoji have artwork to paint: a custom emoji, or a Unicode one in the atlas?
fn has_emoji(ctx: &egui::Context, id: Option<Id>, name: Option<&str>) -> bool {
	id.is_some()
		|| name.is_some_and(|name| crate::emoji::lookup(name).is_some() && crate::emoji::ready(ctx))
}

/// Paint a custom emoji from the image cache, or a Unicode one from the Twemoji atlas.
pub(crate) fn paint_emoji(
	ui: &egui::Ui,
	(images, demo): (&mut Avatars, bool),
	(id, name): (Option<Id>, Option<&str>),
	rect: egui::Rect,
) {
	let image = match id {
		Some(id) => images.custom_image(ui.ctx(), id, rect.width(), demo),
		None => name.and_then(|name| crate::emoji::image(ui.ctx(), name, rect.width())),
	};
	if let Some(image) = image {
		image.paint_at(ui, rect);
	}
}

pub(crate) fn pill_width(ui: &egui::Ui, tag: &Tag, height: f32) -> f32 {
	let text = ui
		.painter()
		.layout_no_wrap(tag.name.clone(), tag_font(ui, height), egui::Color32::WHITE)
		.size()
		.x;
	let emoji = if has_emoji(ui.ctx(), tag.emoji_id, tag.emoji_name.as_deref()) {
		(height * 0.6).round() + 6.0
	} else {
		0.0
	};
	(height * 0.45).round() * 2.0 + text + emoji
}

/// One rounded tag with its emoji: accent-filled when selected, quiet otherwise.
pub(crate) fn tag_pill(
	ui: &mut egui::Ui,
	(images, demo): (&mut Avatars, bool),
	tag: &Tag,
	selected: bool,
	height: f32,
	sense: egui::Sense,
) -> egui::Response {
	let colors = design::palette(ui);
	let has_tag_emoji = has_emoji(ui.ctx(), tag.emoji_id, tag.emoji_name.as_deref());
	let galley = ui.painter().layout_no_wrap(
		tag.name.clone(),
		tag_font(ui, height),
		egui::Color32::PLACEHOLDER,
	);
	let emoji_width = if has_tag_emoji {
		(height * 0.6).round() + 6.0
	} else {
		0.0
	};
	let width = (height * 0.45).round() * 2.0 + galley.size().x + emoji_width;
	let (rect, response) = ui.allocate_exact_size(egui::vec2(width, height), sense);
	let enabled = ui.is_enabled();
	let interactive = sense.senses_click();
	if interactive {
		response.widget_info(|| {
			egui::WidgetInfo::selected(egui::Role::CheckBox, enabled, selected, &tag.name)
		});
	}
	if !ui.is_rect_visible(rect) {
		return response;
	}
	let hot = interactive && enabled && (response.hovered() || response.has_focus());
	let (fill, stroke, text) = if selected {
		(colors.accent, colors.accent, colors.accent_text)
	} else if hot {
		(colors.hover, colors.border, colors.text_strong)
	} else {
		(colors.raised, colors.border, colors.text_strong)
	};
	let text = if enabled {
		text
	} else {
		text.gamma_multiply(0.45)
	};
	ui.painter().rect(
		rect,
		height / 2.0,
		fill,
		egui::Stroke::new(1.0, stroke),
		egui::StrokeKind::Inside,
	);
	if response.has_focus() {
		ui.painter().rect_stroke(
			rect.expand(2.0),
			height / 2.0 + 2.0,
			egui::Stroke::new(2.0, colors.accent),
			egui::StrokeKind::Outside,
		);
	}
	let mut x = rect.left() + (height * 0.45).round();
	if has_tag_emoji {
		let size = (height * 0.6).round();
		paint_emoji(
			ui,
			(images, demo),
			(tag.emoji_id, tag.emoji_name.as_deref()),
			egui::Rect::from_min_size(
				egui::pos2(x, rect.center().y - size / 2.0),
				egui::Vec2::splat(size),
			),
		);
		x += size + 6.0;
	}
	ui.painter().galley(
		egui::pos2(x, rect.center().y - galley.size().y / 2.0),
		galley,
		text,
	);
	response
}

/// A post's tags in the forum's order, folding extras past `limit` into "+N" like Discord.
fn card_tags(ui: &mut egui::Ui, (images, demo): (&mut Avatars, bool), tags: &[&Tag], limit: usize) {
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 6.0;
		for tag in tags.iter().take(limit) {
			tag_pill(
				ui,
				(images, demo),
				tag,
				false,
				CARD_TAG_HEIGHT,
				egui::Sense::hover(),
			);
		}
		if tags.len() > limit {
			let more = Tag {
				id: Id(0),
				name: format!("+{}", tags.len() - limit),
				moderated: false,
				emoji_id: None,
				emoji_name: None,
			};
			tag_pill(
				ui,
				(images, demo),
				&more,
				false,
				CARD_TAG_HEIGHT,
				egui::Sense::hover(),
			)
			.on_hover_text(
				tags[limit..]
					.iter()
					.map(|tag| tag.name.as_str())
					.collect::<Vec<_>>()
					.join(", "),
			);
		}
	});
}

/// The starter's reaction count, highlighted when it is one of yours.
fn reaction_chip(ui: &mut egui::Ui, images: (&mut Avatars, bool), reaction: &model::Reaction) {
	let colors = design::palette(ui);
	let height = 26.0;
	let galley = ui.painter().layout_no_wrap(
		reaction.count.to_string(),
		egui::FontId::new(13.0, design::semibold_family(ui.ctx())),
		if reaction.me {
			colors.text_strong
		} else {
			colors.text
		},
	);
	let emoji = 18.0;
	let (rect, response) = ui.allocate_exact_size(
		egui::vec2(10.0 + emoji + 8.0 + galley.size().x + 12.0, height),
		egui::Sense::hover(),
	);
	response.widget_info(|| {
		egui::WidgetInfo::labeled(
			egui::Role::Label,
			true,
			format!("{} {}", reaction.emoji.label(), reaction.count),
		)
	});
	if !ui.is_rect_visible(rect) {
		return;
	}
	ui.painter().rect(
		rect,
		8,
		if reaction.me {
			colors.accent.gamma_multiply(0.18)
		} else {
			colors.sidebar
		},
		egui::Stroke::new(
			1.0,
			if reaction.me {
				colors.accent
			} else {
				colors.border
			},
		),
		egui::StrokeKind::Inside,
	);
	paint_emoji(
		ui,
		images,
		(reaction.emoji.id, reaction.emoji.name.as_deref()),
		egui::Rect::from_min_size(
			egui::pos2(rect.left() + 10.0, rect.center().y - emoji / 2.0),
			egui::Vec2::splat(emoji),
		),
	);
	let color = if reaction.me {
		colors.text_strong
	} else {
		colors.text
	};
	ui.painter().galley(
		egui::pos2(
			rect.left() + 10.0 + emoji + 8.0,
			rect.center().y - galley.size().y / 2.0,
		),
		galley,
		color,
	);
}

/// A post's title; read posts stay quiet and unread ones bright, like Discord.
fn title_row(ui: &mut egui::Ui, post: &Channel, unread: bool, size: f32) {
	let colors = design::palette(ui);
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 8.0;
		if unread {
			let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
			ui.painter()
				.circle_filled(rect.center(), 4.0, colors.text_strong);
		}
		ui.add(
			egui::Label::new(if unread {
				design::semibold(ui, &post.name, size).color(colors.text_strong)
			} else {
				design::medium(ui, &post.name, size).color(colors.muted)
			})
			.truncate()
			.selectable(false),
		);
	});
}

/// "Author: latest message" under the title.
fn latest_row(ui: &mut egui::Ui, state: &State, post: &Channel) {
	let colors = design::palette(ui);
	let latest = state
		.post_summary(post.id)
		.and_then(|summary| summary.latest.as_ref());
	let Some(latest) = latest else {
		ui.label(
			RichText::new(crate::i18n::translate(
				"forum-latest-row-latest-message-unavailable",
			))
			.size(14.0)
			.color(colors.muted),
		);
		return;
	};
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 5.0;
		ui.label(crate::role_names::galley(
			ui,
			&format!("{}:", latest.author),
			egui::FontId::new(14.0, design::semibold_family(ui.ctx())),
			state.forum_author_colors(post.id, latest.author_id, latest.webhook, &latest.roles),
			colors.raised,
			colors.text_strong,
			ui.available_width(),
		));
		ui.add(
			egui::Label::new(
				RichText::new(crate::i18n::translate_if_key(
					if latest.excerpt.trim().is_empty() {
						"forum-latest-row-attachment-or-non-text-message"
					} else {
						&latest.excerpt
					},
				))
				.size(14.0)
				.color(colors.text),
			)
			.truncate()
			.selectable(false),
		);
	});
}

/// Reaction, reply count, new-message count and age along a card's bottom edge.
fn stats_row(
	ui: &mut egui::Ui,
	state: &State,
	images: &mut Avatars,
	post: &Channel,
	(archived, unread): (bool, bool),
	now: time::OffsetDateTime,
) {
	let colors = design::palette(ui);
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 6.0;
		if let Some(reaction) = state.post_reaction(post) {
			reaction_chip(ui, (images, state.demo), reaction);
			ui.add_space(4.0);
		}
		if let Some(count) = post.message_count {
			icons::inline(ui, icons::Icon::Forum, 16.0, colors.muted);
			ui.label(design::medium(ui, count.to_string(), 13.0).color(colors.text));
		}
		if unread {
			let label = match state.post_new_count(post) {
				Some((count, exact)) if count > 0 => {
					format!(
						"({count}{} {})",
						if exact { "" } else { "+" },
						crate::i18n::translate("forum-stats-row-new")
					)
				}
				_ => format!("({})", crate::i18n::translate("forum-stats-row-new")),
			};
			ui.label(design::medium(ui, label, 13.0).color(colors.accent));
		}
		ui.label(RichText::new("·").color(colors.muted));
		ui.label(
			RichText::new(ago(post.last_message.unwrap_or(post.id), now))
				.size(13.0)
				.color(colors.muted),
		);
		if archived {
			ui.label(RichText::new("·").color(colors.muted));
			ui.label(
				RichText::new(crate::i18n::translate("forum-stats-row-archived"))
					.size(13.0)
					.color(colors.muted),
			);
		}
	});
}

fn describe(response: &egui::Response, post: &Channel, (archived, unread): (bool, bool)) {
	response.widget_info(|| {
		egui::WidgetInfo::labeled(
			egui::Role::Button,
			true,
			format!(
				"{}{}{}; {} {}",
				post.name,
				if unread {
					crate::i18n::translate("forum-describe-unread")
				} else {
					String::new()
				},
				if archived {
					crate::i18n::translate("forum-describe-archived")
				} else {
					String::new()
				},
				post.message_count.map_or_else(
					|| crate::i18n::translate("forum-describe-unknown"),
					|n| n.to_string()
				),
				crate::i18n::translate("forum-describe-replies")
			),
		)
	});
}

/// List view: one full-width card per post with the starter image at its right edge.
fn card(
	ui: &mut egui::Ui,
	state: &State,
	images: &mut Avatars,
	post: &Channel,
	flags: (bool, bool),
	now: time::OffsetDateTime,
) -> egui::Response {
	let response = ui
		.scope_builder(
			egui::UiBuilder::new()
				.id_salt(("post", post.id, flags.0))
				.sense(egui::Sense::click()),
			|ui| {
				let response = ui.response();
				design::interactive_card_frame(ui, &response)
					.inner_margin(egui::Margin::symmetric(16, 14))
					.show(ui, |ui| {
						ui.set_width(ui.available_width());
						let preview = state.post_preview(post.id);
						let tags = state.post_tags(post);
						ui.horizontal_top(|ui| {
							ui.spacing_mut().item_spacing.x = 12.0;
							let width =
								ui.available_width() - preview.map_or(0.0, |_| PREVIEW + 12.0);
							ui.vertical(|ui| {
								ui.set_width(width.max(120.0));
								ui.spacing_mut().item_spacing.y = 6.0;
								if !tags.is_empty() {
									card_tags(ui, (images, state.demo), &tags, CARD_TAGS);
								}
								title_row(ui, post, flags.1, 16.0);
								latest_row(ui, state, post);
								stats_row(ui, state, images, post, flags, now);
							});
							// Discord shows the starter's first image at the card's right edge.
							if let Some(media) = preview {
								images.show_media(
									ui,
									media,
									egui::Vec2::splat(PREVIEW),
									state.demo,
									crate::avatars::media::Surface::Banner,
								);
							}
						});
					});
			},
		)
		.response;
	describe(&response, post, flags);
	response
}

/// Gallery view: a tile led by the starter image, or a quiet stand-in when it has none.
fn tile(
	ui: &mut egui::Ui,
	state: &State,
	images: &mut Avatars,
	post: &Channel,
	flags: (bool, bool),
	(width, now): (f32, time::OffsetDateTime),
) -> egui::Response {
	let colors = design::palette(ui);
	let response = ui
		.scope_builder(
			egui::UiBuilder::new()
				.id_salt(("tile", post.id, flags.0))
				.layout(egui::Layout::top_down(egui::Align::Min))
				.sense(egui::Sense::click()),
			|ui| {
				let response = ui.response();
				design::interactive_card_frame(ui, &response)
					.inner_margin(egui::Margin::same(8))
					.show(ui, |ui| {
						let inner = width - 18.0;
						ui.set_width(inner);
						ui.set_max_width(inner);
						ui.spacing_mut().item_spacing.y = 8.0;
						let art = egui::vec2(inner, (inner * 0.6).round());
						match state.post_preview(post.id) {
							Some(media) => {
								images.show_media(
									ui,
									media,
									art,
									state.demo,
									crate::avatars::media::Surface::Banner,
								);
							}
							None => {
								let (rect, _) = ui.allocate_exact_size(art, egui::Sense::hover());
								ui.painter().rect_filled(rect, 8, colors.sidebar);
								icons::paint(
									ui.painter(),
									icons::Icon::Forum,
									egui::Rect::from_center_size(
										rect.center(),
										egui::Vec2::splat(36.0),
									),
									colors.muted.gamma_multiply(0.6),
								);
							}
						}
						egui::Frame::new()
							.inner_margin(egui::Margin::symmetric(6, 0))
							.show(ui, |ui| {
								ui.set_width(inner - 12.0);
								ui.spacing_mut().item_spacing.y = 6.0;
								// Every tile keeps a tag row so a gallery row lines up.
								let tags = state.post_tags(post);
								if tags.is_empty() {
									ui.allocate_exact_size(
										egui::vec2(1.0, CARD_TAG_HEIGHT),
										egui::Sense::hover(),
									);
								} else {
									card_tags(ui, (images, state.demo), &tags, 2);
								}
								title_row(ui, post, flags.1, 15.0);
								latest_row(ui, state, post);
								stats_row(ui, state, images, post, flags, now);
							});
					});
			},
		)
		.response;
	describe(&response, post, flags);
	response
}

/// Lay out one group of posts as list cards or gallery tiles, returning each post's response.
fn posts_view(
	ui: &mut egui::Ui,
	state: &State,
	images: &mut Avatars,
	(posts, archived): (&[&Channel], bool),
	layout: Layout,
	now: time::OffsetDateTime,
) -> Vec<egui::Response> {
	let flags = |post: &Channel| (archived, state.post_unread(post));
	match layout {
		Layout::List => posts
			.iter()
			.map(|post| card(ui, state, images, post, flags(post), now))
			.collect(),
		Layout::Gallery => {
			let (columns, tile_width) = gallery_grid(ui.available_width());
			let mut responses = Vec::with_capacity(posts.len());
			for row in posts.chunks(columns) {
				ui.horizontal_top(|ui| {
					ui.spacing_mut().item_spacing.x = POST_GAP;
					for post in row {
						responses.push(tile(
							ui,
							state,
							images,
							post,
							flags(post),
							(tile_width, now),
						));
					}
				});
			}
			responses
		}
	}
}

/// Gallery columns for `width`, and the width of each tile.
fn gallery_grid(width: f32) -> (usize, f32) {
	let columns = ((width + POST_GAP) / (GALLERY_TILE + POST_GAP))
		.floor()
		.max(1.0) as usize;
	let tile_width = ((width - POST_GAP * (columns - 1) as f32) / columns as f32).floor();
	(columns, tile_width)
}

/// Bars for a post's title, latest message and stats, stacked from `origin`.
fn post_text_bars(
	painter: &egui::Painter,
	fill: egui::Color32,
	origin: egui::Pos2,
	width: f32,
	seed: usize,
) {
	let mut top = origin.y;
	for (line, (height, share)) in [(14.0, 0.6), (12.0, 0.85), (12.0, 0.4)]
		.into_iter()
		.enumerate()
	{
		crate::skeleton::bar(
			painter,
			fill,
			egui::pos2(origin.x, top),
			egui::vec2(
				width * share * crate::skeleton::width_factor(seed + line),
				height,
			),
		);
		top += height + 10.0;
	}
}

/// Placeholder post cards, or gallery tiles, shaped like [`card`] and [`tile`] without their
/// optional tags, reaction and starter image. `rows` of them, or as many as fit the view.
/// `key` names the translated label.
fn posts_placeholder(ui: &mut egui::Ui, key: &str, layout: Layout, rows: Option<usize>) {
	let label = crate::i18n::translate(key);
	let fit = |ui: &egui::Ui, pitch: f32| {
		rows.unwrap_or_else(|| {
			// Scroll contents have unbounded height; fill only what is in view.
			let room = ui.clip_rect().bottom() - ui.cursor().top();
			crate::skeleton::fitting_count(room, pitch, POST_GAP)
		})
	};
	match layout {
		Layout::List => {
			let count = fit(ui, POST_CARD_HEIGHT + POST_GAP);
			crate::skeleton::cards(
				ui,
				&label,
				crate::skeleton::Card {
					height: POST_CARD_HEIGHT,
					avatar: 0.0,
					gap: POST_GAP,
					lines: 3,
				},
				count,
			);
		}
		Layout::Gallery => {
			let width = ui.available_width();
			let (columns, tile_width) = gallery_grid(width);
			let art = ((tile_width - 18.0) * 0.6).round();
			let tile_height = art + POST_TILE_TEXT_HEIGHT;
			let count = columns * fit(ui, tile_height + POST_GAP);
			let size = egui::vec2(
				width,
				count.div_ceil(columns) as f32 * (tile_height + POST_GAP) - POST_GAP,
			);
			crate::skeleton::custom(ui, &label, size, |painter, rect, fill| {
				for index in 0..count {
					let (row, column) = (index / columns, index % columns);
					let frame = egui::Rect::from_min_size(
						rect.min
							+ egui::vec2(
								column as f32 * (tile_width + POST_GAP),
								row as f32 * (tile_height + POST_GAP),
							),
						egui::vec2(tile_width, tile_height),
					);
					crate::skeleton::outline(painter, fill, frame, 8.0);
					let inner = frame.shrink(9.0);
					// Every tile leads with its art area, a stand-in when the post has no image.
					crate::skeleton::block(
						painter,
						fill,
						egui::Rect::from_min_size(inner.min, egui::vec2(inner.width(), art)),
						8.0,
					);
					post_text_bars(
						painter,
						fill,
						egui::pos2(
							inner.left() + 6.0,
							inner.top() + art + 8.0 + CARD_TAG_HEIGHT + 6.0,
						),
						inner.width() - 12.0,
						index,
					);
				}
			});
		}
	}
}

/// Active-post status under the list; returns true when the user asks for another page.
fn posts_footer(ui: &mut egui::Ui, state: &State, forum: Id) -> bool {
	let colors = design::palette(ui);
	if state.posts.parent != Some(forum) {
		return false;
	}
	let mut request = false;
	ui.horizontal_wrapped(|ui| {
		if state.posts.loading {
			ui.label(
				RichText::new(crate::i18n::translate("forum-posts-footer-loading-posts"))
					.size(13.0)
					.color(colors.muted),
			);
		} else if let Some(error) = state.posts.error {
			ui.label(RichText::new(error).size(13.0).color(colors.danger));
			request = ui
				.add_enabled(
					state.can_load_posts(forum),
					egui::Button::new(
						RichText::new(crate::i18n::translate("forum-posts-footer-retry"))
							.size(13.0),
					),
				)
				.clicked();
		} else if state.posts.more {
			request = ui
				.add(
					egui::Button::new(
						RichText::new(crate::i18n::translate("forum-posts-footer-load-more-posts"))
							.size(13.0)
							.color(colors.link),
					)
					.frame(false),
				)
				.clicked();
		}
	});
	request
}

/// Archive controls under the list; returns a page cursor request when the user asks for one.
fn archive_footer(
	ui: &mut egui::Ui,
	state: &State,
	forum: Id,
	view: Option<&client_core::archives::View>,
) -> Option<Option<model::archives::Cursor>> {
	let colors = design::palette(ui);
	let allowed = state.can_archive(forum, Kind::Public);
	let mut request = None;
	ui.horizontal_wrapped(|ui| match view {
		None => {
			let button = ui.add_enabled(
				allowed,
				egui::Button::new(
					RichText::new(crate::i18n::translate(
						"forum-archive-footer-load-archived-posts",
					))
					.size(13.0)
					.color(colors.link),
				)
				.frame(false),
			);
			if button.clicked() {
				request = Some(None);
			}
			if !allowed {
				ui.label(
					RichText::new(crate::i18n::translate(
						"forum-archive-footer-archived-posts-need-a-connected-session-with-history-access",
					))
					.size(12.0)
					.color(colors.muted),
				);
			}
		}
		// Placeholder cards above stand in for the archive page while it loads.
		Some(view) if view.loading => {}
		Some(view) => {
			if let Some(error) = view.error {
				ui.label(RichText::new(error).size(13.0).color(colors.danger));
				if ui
					.add_enabled(
						allowed,
						egui::Button::new(
							RichText::new(crate::i18n::translate("forum-archive-footer-retry"))
								.size(13.0),
						),
					)
					.clicked()
				{
					request = Some(view.before);
				}
			} else if let Some(page) = &view.page {
				if let Some(next) = page.next {
					if ui
						.add_enabled(
							allowed,
							egui::Button::new(
								RichText::new(crate::i18n::translate(
									"forum-archive-footer-older-archived-posts",
								))
								.size(13.0)
								.color(colors.link),
							)
							.frame(false),
						)
						.clicked()
					{
						request = Some(Some(next));
					}
				} else {
					ui.label(
						RichText::new(crate::i18n::translate(
							"forum-archive-footer-no-older-archived-posts-reported",
						))
						.size(12.0)
						.color(colors.muted),
					);
				}
			}
		}
	});
	request
}

// Discord snowflakes carry milliseconds since 2015-01-01; all u64 IDs fit time's range.
fn ago(id: Id, now: time::OffsetDateTime) -> String {
	let created =
		time::OffsetDateTime::from_unix_timestamp(((id.0 >> 22) / 1000) as i64 + 1_420_070_400)
			.expect("snowflake timestamp is in range");
	let seconds = (now - created).whole_seconds().max(0);
	match seconds {
		0..60 => "just now".to_owned(),
		60..3_600 => format!("{}m ago", seconds / 60),
		3_600..86_400 => format!("{}h ago", seconds / 3_600),
		86_400..2_592_000 => format!("{}d ago", seconds / 86_400),
		2_592_000..31_536_000 => format!("{}mo ago", seconds / 2_592_000),
		_ => format!("{}y ago", seconds / 31_536_000),
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	/// Nothing is staged in these fixtures; the tray lives in the messaging view.
	#[derive(Default)]
	struct Scratch {
		choose: bool,
		remove: Option<usize>,
		toggle_spoiler: Option<usize>,
		edit: Option<usize>,
		clear: bool,
	}
	fn staged(scratch: &mut Scratch) -> Staged<'_> {
		Staged {
			files: &[],
			textures: &[],
			choose: &mut scratch.choose,
			remove: &mut scratch.remove,
			toggle_spoiler: &mut scratch.toggle_spoiler,
			edit: &mut scratch.edit,
			clear: &mut scratch.clear,
			busy: false,
		}
	}

	fn frame(ctx: &egui::Context, draw: impl FnMut(&mut egui::Ui)) {
		let output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(720.0, 640.0),
				)),
				..Default::default()
			},
			draw,
		);
		output.drop_without_applying_deltas();
	}

	#[test]
	fn post_composer_stages_images_and_sends_them_with_the_first_message() {
		let ctx = egui::Context::default();
		let mut state = test_support::demo_state();
		state.gateway_connected = true;
		state.auth = client_core::auth::AuthState::Authenticated;
		assert!(state.select(Id(26)).is_none());
		assert!(
			state.can_attach_post(Id(26)),
			"the fixture forum allows files"
		);
		let mut forum = ForumUi::default();
		let mut commands = Vec::new();
		let mut scratch = Scratch::default();
		let files = [model::StagedAttachment::new("synthetic.png", 2_048)];
		let textures = [None];
		let render = |forum: &mut ForumUi,
		              state: &mut client_core::State,
		              commands: &mut Vec<Command>,
		              scratch: &mut Scratch| {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(720.0, 640.0),
					)),
					..Default::default()
				},
				|ui| {
					let mut staged = Staged {
						files: &files,
						textures: &textures,
						choose: &mut scratch.choose,
						remove: &mut scratch.remove,
						toggle_spoiler: &mut scratch.toggle_spoiler,
						edit: &mut scratch.edit,
						clear: &mut scratch.clear,
						busy: false,
					};
					forum.show(
						ui,
						state,
						Id(26),
						commands,
						(
							&mut crate::scroll::Session::default(),
							&mut staged,
							&mut crate::avatars::Avatars::default(),
						),
						(
							&mut crate::channel::menu::ChannelMenu::default(),
							crate::shortcuts::ShortcutView::new(&Default::default(), true),
							true,
						),
					);
				},
			);
			output.drop_without_applying_deltas();
		};
		render(&mut forum, &mut state, &mut commands, &mut scratch);
		forum.start_draft("Roadmap ideas".into());
		render(&mut forum, &mut state, &mut commands, &mut scratch);
		assert!(commands.is_empty(), "rendering never posts by itself");
		// An image without text is still a post; Discord accepts an empty starter body.
		let draft = forum.draft.as_ref().expect("composer stays open");
		let command = state
			.create_post_with_attachments(
				Id(26),
				&draft.title,
				&draft.body,
				&["synthetic.png"],
				&[],
			)
			.expect("staged files travel with the post");
		let Command::CreatePost {
			parent,
			attachments,
			..
		} = &command
		else {
			panic!("post creation command expected");
		};
		assert_eq!(
			(*parent, attachments.as_slice()),
			(Id(26), &["synthetic.png".to_owned()][..])
		);
		// Discarding the draft releases the selection instead of leaving it staged.
		state.posting.pending = None;
		forum.discard_draft(&mut staged(&mut scratch));
		assert!(forum.draft.is_none());
	}

	#[test]
	fn forum_pane_lists_posts_and_creates_then_opens_one() {
		for dark in [false, true] {
			let ctx = egui::Context::default();
			ctx.set_visuals(if dark {
				egui::Visuals::dark()
			} else {
				egui::Visuals::light()
			});
			let mut state = test_support::demo_state();
			state.gateway_connected = true;
			state.auth = client_core::auth::AuthState::Authenticated;
			assert!(state.select(Id(26)).is_none());
			assert!(state.is_forum(Id(26)));
			let posts = state.forum_posts(Id(26));
			assert!(posts.len() >= 3, "fixture ships several posts");
			assert!(posts.iter().all(|post| post.parent_id == Some(Id(26))));
			let mut forum = ForumUi::default();
			let mut scratch = Scratch::default();
			let mut commands = Vec::new();
			frame(&ctx, |ui| {
				forum.show(
					ui,
					&mut state,
					Id(26),
					&mut commands,
					(
						&mut crate::scroll::Session::default(),
						&mut staged(&mut scratch),
						&mut crate::avatars::Avatars::default(),
					),
					(
						&mut crate::channel::menu::ChannelMenu::default(),
						crate::shortcuts::ShortcutView::new(&Default::default(), true),
						true,
					),
				)
			});
			assert!(
				commands.is_empty(),
				"Rendering never requests history or archives"
			);
			forum.query = "synthetic".into();
			frame(&ctx, |ui| {
				forum.show(
					ui,
					&mut state,
					Id(26),
					&mut commands,
					(
						&mut crate::scroll::Session::default(),
						&mut staged(&mut scratch),
						&mut crate::avatars::Avatars::default(),
					),
					(
						&mut crate::channel::menu::ChannelMenu::default(),
						crate::shortcuts::ShortcutView::new(&Default::default(), true),
						true,
					),
				)
			});
			assert!(commands.is_empty());
			forum.start_draft("Roadmap ideas".into());
			forum.draft.as_mut().unwrap().body = "First message".into();
			frame(&ctx, |ui| {
				forum.show(
					ui,
					&mut state,
					Id(26),
					&mut commands,
					(
						&mut crate::scroll::Session::default(),
						&mut staged(&mut scratch),
						&mut crate::avatars::Avatars::default(),
					),
					(
						&mut crate::channel::menu::ChannelMenu::default(),
						crate::shortcuts::ShortcutView::new(&Default::default(), true),
						true,
					),
				)
			});
			let draft = forum.draft.as_mut().unwrap();
			let command = state
				.create_post(Id(26), &draft.title, &draft.body)
				.expect("fixture permissions allow posting");
			draft.submitted = true;
			let Command::CreatePost {
				parent,
				request,
				title,
				..
			} = &command
			else {
				panic!("post creation command expected");
			};
			assert_eq!((*parent, title.as_str()), (Id(26), "Roadmap ideas"));
			state.apply_post(
				Id(26),
				*request,
				Ok(Channel {
					user_limit: None,
					slowmode: 0,
					nsfw: false,
					id: Id(1_548_000_000_000_000_000),
					guild: Some(Id(10)),
					parent_id: Some(Id(26)),
					position: 0,
					name: title.clone(),
					kind: 11,
					recipients: vec![],
					last_message: None,
					member_list_id: None,
					tags: None,
					message_count: Some(0),
					icon: None,
				}),
			);
			assert_eq!(state.posting.created, Some(Id(1_548_000_000_000_000_000)));
			frame(&ctx, |ui| {
				forum.show(
					ui,
					&mut state,
					Id(26),
					&mut commands,
					(
						&mut crate::scroll::Session::default(),
						&mut staged(&mut scratch),
						&mut crate::avatars::Avatars::default(),
					),
					(
						&mut crate::channel::menu::ChannelMenu::default(),
						crate::shortcuts::ShortcutView::new(&Default::default(), true),
						true,
					),
				)
			});
			assert!(
				forum.draft.is_none(),
				"A confirmed post closes the composer"
			);
			assert!(
				commands.is_empty(),
				"Opening the created post is the layout's job"
			);
			assert_eq!(
				state.forum_posts(Id(26))[0].id,
				Id(1_548_000_000_000_000_000)
			);
			assert!(matches!(
				state.select(Id(1_548_000_000_000_000_000)),
				Some(Command::History {
					channel: Id(1_548_000_000_000_000_000),
					..
				})
			));
			// A live session fetches the posts the gateway never delivered, exactly once.
			state.demo = false;
			let mut forum = ForumUi::default();
			frame(&ctx, |ui| {
				forum.show(
					ui,
					&mut state,
					Id(26),
					&mut commands,
					(
						&mut crate::scroll::Session::default(),
						&mut staged(&mut scratch),
						&mut crate::avatars::Avatars::default(),
					),
					(
						&mut crate::channel::menu::ChannelMenu::default(),
						crate::shortcuts::ShortcutView::new(&Default::default(), true),
						true,
					),
				)
			});
			let Some(Command::ForumPosts {
				parent: Id(26),
				offset: 0,
				request,
				..
			}) = commands.pop()
			else {
				panic!("the post list loads itself");
			};
			assert!(commands.is_empty());
			frame(&ctx, |ui| {
				forum.show(
					ui,
					&mut state,
					Id(26),
					&mut commands,
					(
						&mut crate::scroll::Session::default(),
						&mut staged(&mut scratch),
						&mut crate::avatars::Avatars::default(),
					),
					(
						&mut crate::channel::menu::ChannelMenu::default(),
						crate::shortcuts::ShortcutView::new(&Default::default(), true),
						true,
					),
				)
			});
			assert!(commands.is_empty(), "A pending page is never re-requested");
			state.apply_forum_posts(
				Id(26),
				request,
				Ok(model::forum::Page {
					threads: vec![Channel {
						user_limit: None,
						slowmode: 0,
						nsfw: false,
						id: Id(1_549_000_000_000_000_000),
						guild: Some(Id(10)),
						parent_id: Some(Id(26)),
						position: 0,
						name: "Fetched post".into(),
						kind: 11,
						recipients: vec![],
						last_message: None,
						member_list_id: None,
						tags: None,
						message_count: Some(2),
						icon: None,
					}],
					more: false,
					previews: Vec::new(),
				}),
			);
			forum.query.clear();
			frame(&ctx, |ui| {
				forum.show(
					ui,
					&mut state,
					Id(26),
					&mut commands,
					(
						&mut crate::scroll::Session::default(),
						&mut staged(&mut scratch),
						&mut crate::avatars::Avatars::default(),
					),
					(
						&mut crate::channel::menu::ChannelMenu::default(),
						crate::shortcuts::ShortcutView::new(&Default::default(), true),
						true,
					),
				)
			});
			assert!(commands.is_empty(), "A loaded forum stays quiet");
			assert!(
				state
					.forum_posts(Id(26))
					.iter()
					.any(|post| post.id == Id(1_549_000_000_000_000_000)),
				"Fetched posts join the list"
			);
		}
	}

	#[test]
	fn escape_preserves_forum_draft_while_overlay_is_open_and_discards_when_clear() {
		fn escape_event() -> egui::Event {
			egui::Event::Key {
				key: egui::Key::Escape,
				physical_key: None,
				pressed: true,
				repeat: false,
				modifiers: egui::Modifiers::NONE,
			}
		}

		let ctx = egui::Context::default();
		let mut state = test_support::demo_state();
		state.gateway_connected = true;
		state.auth = client_core::auth::AuthState::Authenticated;
		assert!(state.select(Id(26)).is_none());
		let mut forum = ForumUi::default();
		let mut commands = Vec::new();
		let mut scratch = Scratch::default();
		let files = [model::StagedAttachment::new("synthetic.png", 2_048)];
		let textures = [None];
		let run = |events: Vec<egui::Event>, draw: &mut dyn FnMut(&mut egui::Ui)| {
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(720.0, 640.0),
					)),
					events,
					focused: true,
					..Default::default()
				},
				draw,
			);
			output.drop_without_applying_deltas();
		};
		let draw_forum = |ui: &mut egui::Ui,
		                  forum: &mut ForumUi,
		                  state: &mut State,
		                  commands: &mut Vec<Command>,
		                  scratch: &mut Scratch,
		                  allow_escape: bool| {
			let mut staged = Staged {
				files: &files,
				textures: &textures,
				choose: &mut scratch.choose,
				remove: &mut scratch.remove,
				toggle_spoiler: &mut scratch.toggle_spoiler,
				edit: &mut scratch.edit,
				clear: &mut scratch.clear,
				busy: false,
			};
			forum.show(
				ui,
				state,
				Id(26),
				commands,
				(
					&mut crate::scroll::Session::default(),
					&mut staged,
					&mut crate::avatars::Avatars::default(),
				),
				(
					&mut crate::channel::menu::ChannelMenu::default(),
					crate::shortcuts::ShortcutView::new(&Default::default(), true),
					allow_escape,
				),
			);
		};

		// Initialize forum channel and open a draft with a staged attachment.
		run(vec![], &mut |ui| {
			draw_forum(
				ui,
				&mut forum,
				&mut state,
				&mut commands,
				&mut scratch,
				true,
			);
		});
		forum.start_draft("Keep this draft".into());
		forum.draft.as_mut().unwrap().body = "Draft body".into();

		// 1. Open popup (e.g. tag dropdown or context menu): Escape dismisses popup, keeps draft.
		let popup_id = egui::Id::unique("forum-test-popup");
		egui::Popup::open_id(&ctx, popup_id);
		run(vec![escape_event()], &mut |ui| {
			draw_forum(
				ui,
				&mut forum,
				&mut state,
				&mut commands,
				&mut scratch,
				true,
			);
			egui::Popup::new(
				popup_id,
				ui.ctx().clone(),
				egui::PopupAnchor::Position(egui::pos2(120.0, 120.0)),
				ui.layer_id(),
			)
			.open_memory(None)
			.show(|ui| {
				ui.label("Tag menu");
			});
		});
		assert!(
			forum.draft.is_some(),
			"Escape must not discard the forum draft while a popup is open"
		);
		assert!(
			!scratch.clear,
			"Escape must not clear staged attachments while a popup is open"
		);
		assert!(
			!egui::Popup::is_any_open(&ctx),
			"Escape must stay available so the popup can close itself"
		);

		// 2. Post-panel modal open: Escape reaches the modal and keeps the draft.
		let modal_id = egui::Id::unique("forum-test-modal");
		run(vec![], &mut |ui| {
			draw_forum(
				ui,
				&mut forum,
				&mut state,
				&mut commands,
				&mut scratch,
				true,
			);
			egui::Modal::new(modal_id).show(ui.ctx(), |ui| {
				ui.label("Foreground dialog");
			});
		});
		assert!(ctx.memory(|m| m.top_modal_layer().is_some()));
		let mut modal_closed = false;
		run(vec![escape_event()], &mut |ui| {
			draw_forum(
				ui,
				&mut forum,
				&mut state,
				&mut commands,
				&mut scratch,
				true,
			);
			let modal = egui::Modal::new(modal_id).show(ui.ctx(), |ui| {
				ui.label("Foreground dialog");
			});
			modal_closed = modal.should_close();
		});
		assert!(
			forum.draft.is_some() && !scratch.clear,
			"Escape must not discard the forum draft while a modal is open"
		);
		assert!(
			modal_closed,
			"Escape must remain unconsumed for the foreground modal"
		);
		// Settle modal removal before testing non-modal overlays and bare Escape.
		run(vec![], &mut |ui| {
			draw_forum(
				ui,
				&mut forum,
				&mut state,
				&mut commands,
				&mut scratch,
				true,
			);
		});
		assert!(ctx.memory(|m| m.top_modal_layer().is_none()));

		// 3. Disabled parent UI (e.g. settings) or foreground overlay (allow_escape = false).
		let mut escape_remaining = false;
		run(vec![escape_event()], &mut |ui| {
			ui.disable();
			draw_forum(
				ui,
				&mut forum,
				&mut state,
				&mut commands,
				&mut scratch,
				true,
			);
			escape_remaining = ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
		});
		assert!(forum.draft.is_some() && !scratch.clear && escape_remaining);

		escape_remaining = false;
		run(vec![escape_event()], &mut |ui| {
			draw_forum(
				ui,
				&mut forum,
				&mut state,
				&mut commands,
				&mut scratch,
				false,
			);
			escape_remaining = ui.ctx().input(|i| i.key_pressed(egui::Key::Escape));
		});
		assert!(forum.draft.is_some() && !scratch.clear && escape_remaining);

		// 4. With no modal, popup, or overlay active, Escape discards the draft and staged files.
		run(vec![escape_event()], &mut |ui| {
			draw_forum(
				ui,
				&mut forum,
				&mut state,
				&mut commands,
				&mut scratch,
				true,
			);
		});
		assert!(
			forum.draft.is_none(),
			"Escape discards the forum draft when no overlay is open"
		);
		assert!(
			scratch.clear,
			"Discarding the forum draft clears staged attachments"
		);

		// 5. End-to-end in MessagingUi: Escape closes an open profile popout before the draft.
		let full_ctx = egui::Context::default();
		crate::design::apply(&full_ctx);
		let mut full_state = test_support::demo_state();
		full_state.gateway_connected = true;
		full_state.auth = client_core::auth::AuthState::Authenticated;
		assert!(full_state.select(Id(26)).is_none());
		let user = full_state.user.clone().expect("demo state provides a user");
		let mut view = crate::MessagingUi {
			navigation_channel: Some(Id(26)),
			guild: Some(Id(10)),
			..Default::default()
		};
		let run_view =
			|view: &mut crate::MessagingUi, state: &mut State, events: Vec<egui::Event>| {
				let output = full_ctx.run_ui(
					egui::RawInput {
						screen_rect: Some(egui::Rect::from_min_size(
							egui::Pos2::ZERO,
							egui::vec2(1280.0, 900.0),
						)),
						events,
						focused: true,
						..Default::default()
					},
					|ui| {
						view.show(ui, state);
					},
				);
				output.drop_without_applying_deltas();
			};
		run_view(&mut view, &mut full_state, vec![]);
		view.forum.start_draft("Keep across profile popout".into());
		view.profile.command_open(user);
		run_view(&mut view, &mut full_state, vec![]);
		assert!(view.forum.draft.is_some());
		assert!(view.profile.open_user().is_some());

		run_view(&mut view, &mut full_state, vec![escape_event()]);
		assert!(
			view.profile.open_user().is_none(),
			"Escape closes the foreground profile popout"
		);
		assert!(
			view.forum.draft.is_some(),
			"Closing the profile popout must preserve the forum draft"
		);

		run_view(&mut view, &mut full_state, vec![escape_event()]);
		assert!(
			view.forum.draft.is_none(),
			"Next Escape discards the forum draft once the profile popout is gone"
		);
	}

	#[test]
	fn failed_forum_post_resets_submitted_so_user_can_retry() {
		let ctx = egui::Context::default();
		crate::design::apply(&ctx);
		let mut state = test_support::demo_state();
		state.gateway_connected = true;
		state.auth = client_core::auth::AuthState::Authenticated;
		let mut forum = ForumUi {
			forum: Some(Id(26)),
			..Default::default()
		};
		forum.start_draft("Retry title".into());
		forum.draft.as_mut().unwrap().body = "Retry body".into();
		forum.draft.as_mut().unwrap().submitted = true;
		state.posting.pending = None;
		state.posting.error = Some("temporary failure");
		let mut commands = Vec::new();
		let mut scratch = Scratch::default();
		let output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(900.0, 700.0),
				)),
				..Default::default()
			},
			|ui| {
				let mut staged = Staged {
					files: &[],
					textures: &[],
					choose: &mut scratch.choose,
					remove: &mut scratch.remove,
					toggle_spoiler: &mut scratch.toggle_spoiler,
					edit: &mut scratch.edit,
					clear: &mut scratch.clear,
					busy: false,
				};
				forum.show(
					ui,
					&mut state,
					Id(26),
					&mut commands,
					(
						&mut crate::scroll::Session::default(),
						&mut staged,
						&mut crate::avatars::Avatars::default(),
					),
					(
						&mut crate::channel::menu::ChannelMenu::default(),
						crate::shortcuts::ShortcutView::new(&Default::default(), true),
						true,
					),
				);
			},
		);
		output.drop_without_applying_deltas();
		let draft = forum
			.draft
			.as_ref()
			.expect("failed post keeps draft open for retry");
		assert!(
			!draft.submitted,
			"failed post must clear submitted flag so Post button re-enables"
		);
	}

	#[test]
	fn forum_search_enter_does_not_wipe_active_post_draft() {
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
		assert!(state.can_create_post(Id(26)));

		let mut forum = ForumUi {
			forum: Some(Id(26)),
			..Default::default()
		};
		forum.start_draft("Existing Post Title".into());
		let draft = forum.draft.as_mut().expect("draft opened");
		draft.body = "Unsaved post body".into();
		draft.focus = false;
		forum.query = "searchneedle".into();

		let mut commands = Vec::new();
		let mut scratch = Scratch::default();
		let mut session = crate::scroll::Session::default();
		let mut images = crate::avatars::Avatars::default();
		let mut menu = crate::channel::menu::ChannelMenu::default();
		let run = |forum: &mut ForumUi,
		           state: &mut State,
		           commands: &mut Vec<Command>,
		           scratch: &mut Scratch,
		           session: &mut crate::scroll::Session,
		           images: &mut crate::avatars::Avatars,
		           menu: &mut crate::channel::menu::ChannelMenu,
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
				|ui| {
					let mut staged = Staged {
						files: &[],
						textures: &[],
						choose: &mut scratch.choose,
						remove: &mut scratch.remove,
						toggle_spoiler: &mut scratch.toggle_spoiler,
						edit: &mut scratch.edit,
						clear: &mut scratch.clear,
						busy: false,
					};
					forum.show(
						ui,
						state,
						Id(26),
						commands,
						(session, &mut staged, images),
						(
							menu,
							crate::shortcuts::ShortcutView::new(&Default::default(), true),
							true,
						),
					);
				},
			)
		};

		let mut search_pos = None;
		for _ in 0..2 {
			let output = run(
				&mut forum,
				&mut state,
				&mut commands,
				&mut scratch,
				&mut session,
				&mut images,
				&mut menu,
				Vec::new(),
			);
			search_pos = find_text_center(&output.shapes, "searchneedle");
			output.drop_without_applying_deltas();
		}
		let search_pos = search_pos.expect("forum search query text must render");

		for pressed in [true, false] {
			run(
				&mut forum,
				&mut state,
				&mut commands,
				&mut scratch,
				&mut session,
				&mut images,
				&mut menu,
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
			"forum search input should be focused before pressing Enter"
		);

		run(
			&mut forum,
			&mut state,
			&mut commands,
			&mut scratch,
			&mut session,
			&mut images,
			&mut menu,
			vec![egui::Event::Key {
				key: egui::Key::Enter,
				physical_key: None,
				pressed: true,
				repeat: false,
				modifiers: egui::Modifiers::NONE,
			}],
		)
		.drop_without_applying_deltas();

		let draft = forum
			.draft
			.as_ref()
			.expect("active post draft must remain open");
		assert_eq!(
			draft.title, "Existing Post Title",
			"pressing Enter in forum search must not overwrite an active draft title"
		);
		assert_eq!(
			draft.body, "Unsaved post body",
			"pressing Enter in forum search must not wipe an active draft body"
		);
	}
}
