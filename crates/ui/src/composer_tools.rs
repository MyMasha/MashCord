//! Native Rust composer productivity helpers: silent send toggle, permanent character counter,
//! bounded large-message splitting with fenced code-block continuity, auto-unindent, single-pass
//! text replacement, live Markdown preview, default no-reply-mention, and Ctrl+Up/Down quick reply.

use crate::{design, icons, markdown, power_modules};
use egui::{Color32, Pos2, Rect, Response, RichText, Sense, Stroke, Vec2};
use model::{Id, PowerModuleId};

/// Hard upper bound on chunks emitted by [`split_large_message`].
pub const MAX_SPLIT_CHUNKS: usize = 5;
/// Maximum character count allowed in the composer when `SplitLargeMessages` is active (for 2,000-char accounts).
pub const MAX_SPLIT_COMPOSER_CHARS: usize = 10_000;
/// Hard UTF-8 byte ceiling on [`apply_text_replace`] output so expansions remain strictly bounded.
pub const MAX_TEXT_REPLACE_OUTPUT_BYTES: usize = 64 * 1024;
/// Remaining-character threshold below which the counter switches to warning emphasis.
pub const NEAR_LIMIT_THRESHOLD: usize = 200;

const MAX_REOPEN_FENCE_INFO_CHARS: usize = 32;
const MAX_PREVIEW_BYTES: usize = 64 * 1024;
const PREVIEW_MAX_HEIGHT: f32 = 180.0;
const SILENT_TOOLTIP: &str = "Send silently (suppress notifications)";
const PREVIEW_TOOLTIP: &str = "Preview formatted message";

/// Ephemeral per-session composer productivity UI state.
#[derive(Default)]
pub struct ComposerToolsState {
	/// Whether the 1-click SilentMessageToggle button is currently active.
	pub silent_mode: bool,
	/// Whether the live Markdown preview card above the composer is open.
	pub preview_open: bool,
	/// Single-entry bounded cache of the last rendered Markdown preview.
	preview_cache: Option<(String, markdown::Formatted)>,
}

impl ComposerToolsState {
	/// Returns the cached parsed Markdown for `source`, re-parsing only when the preview text changes.
	pub(crate) fn cached_preview(&mut self, source: &str) -> &markdown::Formatted {
		let bounded = truncate_utf8_slice(source, MAX_PREVIEW_BYTES);
		let needs_parse = self
			.preview_cache
			.as_ref()
			.is_none_or(|(cached, _)| cached != bounded);
		if needs_parse {
			let parsed = markdown::Formatted::parse(bounded);
			self.preview_cache = Some((bounded.to_owned(), parsed));
		}
		&self.preview_cache.as_ref().expect("preview cached").1
	}

	/// Releases cached preview memory when the preview card is closed.
	pub(crate) fn clear_preview_cache(&mut self) {
		self.preview_cache = None;
	}
}

/// Direction for [`cycle_reply_target`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyCycle {
	/// `Ctrl+ArrowUp`: start from newest message or move to an older message.
	Older,
	/// `Ctrl+ArrowDown`: move to a newer message, clearing the reply past the newest.
	Newer,
}

/// Returns the composer's character limit when [`PowerModuleId::SplitLargeMessages`] is active.
pub const fn split_composer_limit(max_content: usize) -> usize {
	max_content.saturating_mul(MAX_SPLIT_CHUNKS)
}

/// Creates a new [`client_core::Reply`] draft honoring [`PowerModuleId::NoReplyMention`].
pub fn new_reply(ctx: &egui::Context, target: Id) -> client_core::Reply {
	let mut reply = client_core::Reply::to(target);
	if power_modules::enabled(ctx, PowerModuleId::NoReplyMention) {
		reply.mention = false;
	}
	reply
}

/// Cycles the active reply target through `messages` (ordered oldest to newest).
pub fn cycle_reply_target(
	messages: &[Id],
	current: Option<Id>,
	direction: ReplyCycle,
) -> Option<Id> {
	if messages.is_empty() {
		return None;
	}
	match direction {
		ReplyCycle::Older => match current.and_then(|id| messages.iter().position(|m| *m == id)) {
			None => messages.last().copied(),
			Some(0) => messages.first().copied(),
			Some(index) => messages.get(index - 1).copied(),
		},
		ReplyCycle::Newer => match current.and_then(|id| messages.iter().position(|m| *m == id)) {
			None => None,
			Some(index) if index + 1 < messages.len() => messages.get(index + 1).copied(),
			Some(_) => None,
		},
	}
}

/// Transforms a raw composer draft according to active composer modules and splits it if needed.
#[allow(clippy::too_many_arguments)]
pub fn prepare_outgoing_chunks(
	raw_draft: &str,
	max_content: usize,
	convert_emoticons: bool,
	silent_toggle_on: bool,
	auto_unindent: bool,
	text_replace_rules: Option<&[(String, String)]>,
	split_large_messages: bool,
) -> Vec<String> {
	let (effective, draft_silent) = model::message_options::content(raw_draft);
	let is_silent = draft_silent || silent_toggle_on;

	let mut text = if convert_emoticons {
		crate::emoji::emoticons::convert(effective)
	} else {
		effective.to_owned()
	};
	if auto_unindent {
		text = unindent_code_blocks(&text);
	}
	if let Some(rules) = text_replace_rules {
		text = apply_text_replace(&text, rules);
	}

	let mut chunks = if split_large_messages && text.chars().count() > max_content {
		split_large_message(&text, max_content)
	} else {
		vec![text]
	};

	if is_silent {
		for chunk in &mut chunks {
			if chunk.is_empty() {
				*chunk = "@silent".to_owned();
			} else if !model::message_options::content(chunk).1 {
				*chunk = format!("@silent {chunk}");
			}
		}
	}

	chunks
}

/// Splits `text` into at most [`MAX_SPLIT_CHUNKS`] (5) chunks, each at most `max_chars` Unicode
/// scalar values, preferring paragraph, newline, and word boundaries while closing and reopening
/// fenced code blocks (` ```lang ... ``` `) across split points.
pub fn split_large_message(text: &str, max_chars: usize) -> Vec<String> {
	if text.trim().is_empty() || max_chars == 0 {
		return Vec::new();
	}
	if text.chars().count() <= max_chars {
		return vec![text.to_owned()];
	}

	let mut chunks = Vec::with_capacity(MAX_SPLIT_CHUNKS);
	let mut rest = text;
	let mut open_fence: Option<(usize, String)> = None;

	while !rest.is_empty() && chunks.len() < MAX_SPLIT_CHUNKS {
		if let Some((ticks, _)) = open_fence {
			let (first_line, after_first) = match rest.find('\n') {
				Some(nl) => (&rest[..nl], &rest[nl + 1..]),
				None => (rest, ""),
			};
			if is_closing_fence(strip_cr(first_line), ticks) {
				open_fence = None;
				rest = after_first;
				continue;
			}
		} else if rest.trim().is_empty() {
			break;
		}

		let prefix = match &open_fence {
			Some((ticks, fence_line)) => {
				let candidate = format!("{fence_line}\n");
				let close_len = 1 + *ticks;
				if candidate.chars().count().saturating_add(close_len) < max_chars {
					candidate
				} else {
					String::new()
				}
			}
			None => String::new(),
		};
		let prefix_chars = prefix.chars().count();
		let full_budget = max_chars.saturating_sub(prefix_chars);
		if full_budget == 0 {
			break;
		}

		if rest.chars().count() <= full_budget {
			let chunk = format!("{prefix}{rest}");
			if !chunk.trim().is_empty() {
				chunks.push(chunk);
			}
			break;
		}

		let (mut split_end, mut next_start) =
			find_split_point(rest, full_budget, open_fence.is_some());
		let mut after_fence = track_fence_state(open_fence.clone(), &rest[..split_end]);
		if open_fence.is_none() {
			adjust_opening_fence_split(
				rest,
				full_budget,
				&mut split_end,
				&mut next_start,
				&mut after_fence,
			);
		}

		let chunk = if let Some((close_ticks, _)) = after_fence {
			let close_len = 1 + close_ticks;
			if full_budget > close_len {
				let body_budget = full_budget - close_len;
				if rest[..split_end].chars().count() > body_budget {
					let (new_end, new_next) =
						find_split_point(rest, body_budget, open_fence.is_some());
					split_end = new_end;
					next_start = new_next;
					after_fence = track_fence_state(open_fence.clone(), &rest[..split_end]);
					if open_fence.is_none() {
						adjust_opening_fence_split(
							rest,
							full_budget,
							&mut split_end,
							&mut next_start,
							&mut after_fence,
						);
					}
				}
			}
			if let Some((final_ticks, _)) = after_fence {
				let body = &rest[..split_end];
				if prefix_chars + body.chars().count() + 1 + final_ticks <= max_chars {
					format!("{prefix}{body}\n{}", "`".repeat(final_ticks))
				} else {
					format!("{prefix}{body}")
				}
			} else {
				format!("{prefix}{}", &rest[..split_end])
			}
		} else {
			format!("{prefix}{}", &rest[..split_end])
		};

		if !chunk.trim().is_empty() {
			chunks.push(chunk);
		}
		open_fence = after_fence;
		if next_start == 0 {
			break;
		}
		rest = &rest[next_start..];
	}

	chunks
}

/// Removes common leading indentation inside well-formed fenced code blocks (` ```...``` `)
/// while preserving relative indentation and leaving prose outside code blocks untouched.
pub fn unindent_code_blocks(text: &str) -> String {
	if text.is_empty() || !text.contains("```") {
		return text.to_owned();
	}

	let lines: Vec<(&str, &str)> = text
		.split_inclusive('\n')
		.map(|raw| {
			if let Some(body) = raw.strip_suffix("\r\n") {
				(body, "\r\n")
			} else if let Some(body) = raw.strip_suffix('\n') {
				(body, "\n")
			} else {
				(raw, "")
			}
		})
		.collect();

	let mut out = String::with_capacity(text.len());
	let mut idx = 0;
	while idx < lines.len() {
		let (body, ending) = lines[idx];
		if let Some((ticks, _)) = opening_fence_info(body)
			&& let Some(close_idx) = ((idx + 1)..lines.len())
				.find(|&candidate| is_closing_fence(lines[candidate].0, ticks))
		{
			let mut common: Option<&str> = None;
			for &(inner, _) in &lines[(idx + 1)..close_idx] {
				if inner.trim().is_empty() {
					continue;
				}
				let indent = leading_indent(inner);
				common = Some(match common {
					None => indent,
					Some(prev) => common_ascii_prefix(prev, indent),
				});
			}
			let prefix = common.unwrap_or("");
			out.push_str(body);
			out.push_str(ending);
			for &(inner, inner_ending) in &lines[(idx + 1)..close_idx] {
				if inner.trim().is_empty() {
					out.push_str(inner_ending);
				} else {
					out.push_str(inner.strip_prefix(prefix).unwrap_or(inner));
					out.push_str(inner_ending);
				}
			}
			out.push_str(lines[close_idx].0);
			out.push_str(lines[close_idx].1);
			idx = close_idx + 1;
			continue;
		}
		out.push_str(body);
		out.push_str(ending);
		idx += 1;
	}

	out
}

/// Applies bounded single-pass `(find, replace)` rules to `text`, leaving fenced and inline
/// code spans untouched and enforcing [`MAX_TEXT_REPLACE_OUTPUT_BYTES`].
pub fn apply_text_replace(text: &str, rules: &[(String, String)]) -> String {
	if text.is_empty() || rules.is_empty() {
		return text.to_owned();
	}
	let active: Vec<(&str, &str)> = rules
		.iter()
		.take(model::power_modules::MAX_TEXT_REPLACE_RULES)
		.filter_map(|(find, replace)| {
			(!find.is_empty()).then_some((find.as_str(), replace.as_str()))
		})
		.collect();
	if active.is_empty() {
		return text.to_owned();
	}

	// Pre-index backtick runs once in O(N) so unmatched ticks never degrade into quadratic scans.
	let mut runs: Vec<(usize, usize, Option<usize>)> = Vec::new();
	let mut scan = 0;
	while let Some(rel) = text[scan..].find('`') {
		let start = scan + rel;
		let end = start
			+ text[start..]
				.bytes()
				.take_while(|&byte| byte == b'`')
				.count();
		runs.push((start, end, None));
		scan = end;
	}
	let mut next_same_len = std::collections::HashMap::new();
	for (start, end, closing) in runs.iter_mut().rev() {
		*closing = next_same_len.insert(*end - *start, *end);
	}
	let mut run_iter = runs.into_iter().peekable();

	let mut out = String::with_capacity(text.len().min(MAX_TEXT_REPLACE_OUTPUT_BYTES));
	let mut offset = 0;
	while offset < text.len() && out.len() < MAX_TEXT_REPLACE_OUTPUT_BYTES {
		let tail = &text[offset..];
		if tail.starts_with('`') {
			while run_iter.peek().is_some_and(|(start, _, _)| *start < offset) {
				run_iter.next();
			}
			if let Some(&(start, end, closing)) = run_iter.peek()
				&& start == offset
			{
				run_iter.next();
				let escaped = text[..start]
					.bytes()
					.rev()
					.take_while(|&byte| byte == b'\\')
					.count() % 2 == 1;
				let span_end = if !escaped && (end - start >= 3 || closing.is_some()) {
					closing.unwrap_or(text.len())
				} else {
					end
				};
				push_bounded(
					&mut out,
					&text[start..span_end],
					MAX_TEXT_REPLACE_OUTPUT_BYTES,
				);
				offset = span_end;
				continue;
			}
			out.push('`');
			offset += 1;
			continue;
		}

		if let Some((find, replace)) = active.iter().find(|(find, _)| tail.starts_with(*find)) {
			push_bounded(&mut out, replace, MAX_TEXT_REPLACE_OUTPUT_BYTES);
			offset += find.len();
		} else {
			let ch = tail.chars().next().expect("non-empty tail");
			let next = offset + ch.len_utf8();
			if out.len() + ch.len_utf8() > MAX_TEXT_REPLACE_OUTPUT_BYTES {
				break;
			}
			out.push(ch);
			offset = next;
		}
	}

	out
}

fn toggle_icon_button(
	ui: &mut egui::Ui,
	active: bool,
	tooltip: &str,
	paint_glyph: impl FnOnce(&egui::Painter, Rect, Color32),
) -> Response {
	let colors = design::palette(ui);
	let size = 28.0_f32.max(icons::MIN_BUTTON_SIZE);
	let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
	let hot = response.hovered() || response.has_focus();
	if active {
		let fill = colors.accent.gamma_multiply(if hot { 0.28 } else { 0.18 });
		ui.painter().rect_filled(rect, 6, fill);
	} else if hot {
		ui.painter().rect_filled(rect, 6, colors.hover);
	}
	let color = if !ui.is_enabled() {
		colors.muted.gamma_multiply(0.5)
	} else if active {
		colors.accent
	} else if hot {
		colors.text_strong
	} else {
		colors.muted
	};
	let glyph_rect =
		Rect::from_center_size(rect.center(), Vec2::splat(icons::button_glyph_size(size)));
	paint_glyph(ui.painter(), glyph_rect, color);
	response.widget_info(|| {
		egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), active, tooltip)
	});
	response.on_hover_text(tooltip)
}

/// Renders the 1-click SilentMessageToggle composer button (`>= 24px` hitbox).
pub(crate) fn silent_toggle_button(ui: &mut egui::Ui, active: bool) -> Response {
	toggle_icon_button(ui, active, SILENT_TOOLTIP, |painter, glyph_rect, color| {
		icons::paint(painter, icons::Icon::Bell, glyph_rect, color);
		if active {
			painter.line_segment(
				[
					glyph_rect.left_bottom() + Vec2::new(2.0, -2.0),
					glyph_rect.right_top() + Vec2::new(-2.0, 2.0),
				],
				Stroke::new(1.75, color),
			);
		}
	})
}

/// Renders the 1-click PreviewMessage eye toggle button (`>= 24px` hitbox).
pub(crate) fn preview_toggle_button(ui: &mut egui::Ui, active: bool) -> Response {
	toggle_icon_button(ui, active, PREVIEW_TOOLTIP, paint_eye_glyph)
}

/// Renders the composer character counter, honoring [`PowerModuleId::PermanentCharCounter`]
/// and [`PowerModuleId::SplitLargeMessages`].
pub(crate) fn char_counter_label(
	ui: &mut egui::Ui,
	count: usize,
	limit: usize,
	split_limit: Option<usize>,
	permanent: bool,
) {
	let colors = design::palette(ui);
	let hard_limit = split_limit.unwrap_or(limit);
	if permanent {
		let display_limit = if split_limit.is_some() && count > limit {
			hard_limit
		} else {
			limit
		};
		let color = counter_color(count, limit, split_limit, colors);
		ui.add(
			egui::Label::new(
				RichText::new(format!("{count} / {display_limit}"))
					.size(11.0)
					.color(color),
			)
			.selectable(false),
		);
	} else if count + NEAR_LIMIT_THRESHOLD >= hard_limit {
		let color = if count >= hard_limit {
			colors.danger
		} else {
			colors.muted
		};
		ui.add(
			egui::Label::new(
				RichText::new(hard_limit.saturating_sub(count).to_string())
					.size(11.0)
					.color(color),
			)
			.selectable(false),
		);
	}
}

/// Renders the `"Will send as N messages"` indicator below the composer when splitting is active.
pub(crate) fn split_indicator(ui: &mut egui::Ui, chunks: usize) {
	if chunks <= 1 {
		return;
	}
	let colors = design::palette(ui);
	ui.add(
		egui::Label::new(
			RichText::new(format!("Will send as {chunks} messages"))
				.small()
				.color(colors.warning),
		)
		.selectable(false),
	);
}

/// Renders the live Markdown preview card directly above the composer.
/// Returns `true` when the user clicks its close button.
#[allow(clippy::too_many_arguments)]
pub(crate) fn show_preview_card(
	ui: &mut egui::Ui,
	tools: &mut ComposerToolsState,
	channel: Id,
	preview_text: &str,
	users: &[model::User],
	guilds: &[model::Guild],
	avatars: &mut crate::avatars::Avatars,
	demo: bool,
) -> bool {
	let colors = design::palette(ui);
	let mut closed = false;
	design::glass_frame(
		ui,
		design::mix(colors.raised, colors.base, 0.35),
		egui::Margin::symmetric(12, 8),
	)
	.corner_radius(8)
	.stroke(Stroke::new(1.0, colors.border))
	.show(ui, |ui| {
		ui.set_min_width(ui.available_width().max(0.0));
		ui.horizontal(|ui| {
			ui.label(design::eyebrow(ui, "Preview", colors.muted));
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				if icons::button(ui, icons::Icon::Close, 24.0, "Close preview").clicked() {
					closed = true;
				}
			});
		});
		ui.add_space(4.0);
		if preview_text.trim().is_empty() {
			ui.label(
				RichText::new("Type a message to preview formatted Markdown…")
					.size(13.0)
					.color(colors.muted),
			);
		} else {
			let formatted = tools.cached_preview(preview_text);
			let mut opening = None;
			let mut profile = crate::profiles::ProfileSession::default();
			egui::ScrollArea::vertical()
				.id_salt(("composer-markdown-preview", channel))
				.max_height(PREVIEW_MAX_HEIGHT)
				.auto_shrink([false, true])
				.show(ui, |ui| {
					ui.set_width(ui.available_width());
					formatted.show_with_images(
						ui,
						&mut opening,
						users,
						None,
						&mut profile,
						(avatars, demo, guilds),
						design::MessageCardSurface::Opaque,
					);
				});
		}
	});
	ui.add_space(6.0);
	closed
}

fn counter_color(
	count: usize,
	limit: usize,
	split_limit: Option<usize>,
	colors: design::Palette,
) -> Color32 {
	match split_limit {
		Some(hard) => {
			if count > hard {
				colors.danger
			} else if count > limit || count + NEAR_LIMIT_THRESHOLD >= limit {
				colors.warning
			} else {
				colors.muted
			}
		}
		None => {
			if count >= limit {
				colors.danger
			} else if count + NEAR_LIMIT_THRESHOLD >= limit {
				colors.warning
			} else {
				colors.muted
			}
		}
	}
}

fn paint_eye_glyph(painter: &egui::Painter, rect: Rect, color: Color32) {
	let center = rect.center();
	let rx = rect.width() * 0.44;
	let ry = rect.height() * 0.30;
	let left = Pos2::new(center.x - rx, center.y);
	let right = Pos2::new(center.x + rx, center.y);
	let top_ctrl = Pos2::new(center.x, center.y - ry * 1.45);
	let bot_ctrl = Pos2::new(center.x, center.y + ry * 1.45);
	let stroke = Stroke::new(1.5, color);

	let mut upper = Vec::with_capacity(11);
	let mut lower = Vec::with_capacity(11);
	for step in 0..=10 {
		let t = step as f32 / 10.0;
		let inv = 1.0 - t;
		let ux = inv * inv * left.x + 2.0 * inv * t * top_ctrl.x + t * t * right.x;
		let uy = inv * inv * left.y + 2.0 * inv * t * top_ctrl.y + t * t * right.y;
		let lx = inv * inv * left.x + 2.0 * inv * t * bot_ctrl.x + t * t * right.x;
		let ly = inv * inv * left.y + 2.0 * inv * t * bot_ctrl.y + t * t * right.y;
		upper.push(Pos2::new(ux, uy));
		lower.push(Pos2::new(lx, ly));
	}
	painter.add(egui::Shape::line(upper, stroke));
	painter.add(egui::Shape::line(lower, stroke));
	painter.circle_filled(center, (rect.height() * 0.16).max(2.0), color);
}

fn truncate_utf8_slice(value: &str, max_bytes: usize) -> &str {
	if value.len() <= max_bytes {
		return value;
	}
	&value[..value.floor_char_boundary(max_bytes)]
}

fn push_bounded(out: &mut String, segment: &str, max_bytes: usize) {
	let available = max_bytes.saturating_sub(out.len());
	if available == 0 {
		return;
	}
	if segment.len() <= available {
		out.push_str(segment);
	} else {
		out.push_str(truncate_utf8_slice(segment, available));
	}
}

fn strip_cr(line: &str) -> &str {
	line.strip_suffix('\r').unwrap_or(line)
}

fn leading_indent(line: &str) -> &str {
	let end = line
		.bytes()
		.take_while(|&byte| byte == b' ' || byte == b'\t')
		.count();
	&line[..end]
}

fn common_ascii_prefix<'a>(a: &'a str, b: &str) -> &'a str {
	let shared = a
		.bytes()
		.zip(b.bytes())
		.take_while(|(left, right)| left == right)
		.count();
	&a[..shared]
}

fn opening_fence_info(line: &str) -> Option<(usize, String)> {
	let trimmed = line.trim_start_matches([' ', '\t']);
	let ticks = trimmed.bytes().take_while(|&byte| byte == b'`').count();
	if ticks < 3 {
		return None;
	}
	let after = &trimmed[ticks..];
	if after.contains('`') {
		return None;
	}
	let capped_ticks = ticks.min(6);
	let info: String = after
		.trim()
		.chars()
		.take(MAX_REOPEN_FENCE_INFO_CHARS)
		.collect();
	Some((
		capped_ticks,
		format!("{}{}", "`".repeat(capped_ticks), info),
	))
}

fn is_closing_fence(line: &str, open_ticks: usize) -> bool {
	let trimmed = line.trim_start_matches([' ', '\t']);
	let ticks = trimmed.bytes().take_while(|&byte| byte == b'`').count();
	ticks >= open_ticks && trimmed[ticks..].trim().is_empty()
}

fn track_fence_state(mut open: Option<(usize, String)>, text: &str) -> Option<(usize, String)> {
	for raw_line in text.split('\n') {
		let line = strip_cr(raw_line);
		if let Some((ticks, _)) = open {
			if is_closing_fence(line, ticks) {
				open = None;
			}
		} else if let Some(found) = opening_fence_info(line) {
			open = Some(found);
		}
	}
	open
}

fn byte_index_at_chars(text: &str, max_chars: usize) -> usize {
	text.char_indices()
		.nth(max_chars)
		.map_or(text.len(), |(index, _)| index)
}

fn adjust_opening_fence_split(
	rest: &str,
	full_budget: usize,
	split_end: &mut usize,
	next_start: &mut usize,
	after_fence: &mut Option<(usize, String)>,
) {
	let Some((ticks, _)) = after_fence.as_ref() else {
		return;
	};
	let close_len = 1 + *ticks;
	let last_line_start = rest[..*split_end].rfind('\n').map_or(0, |i| i + 1);
	if opening_fence_info(strip_cr(&rest[last_line_start..*split_end])).is_none() {
		return;
	}
	// If non-whitespace prose precedes the opening fence, defer the whole fence to the next chunk.
	if last_line_start > 0 && !rest[..last_line_start - 1].trim().is_empty() {
		*split_end = last_line_start - 1;
		*next_start = last_line_start;
		*after_fence = track_fence_state(None, &rest[..*split_end]);
		return;
	}
	// Opening fence is on the first line (or preceded only by whitespace): force-split inside the
	// following content line so we never emit an empty "```lang\n```" chunk.
	let body_budget = full_budget.saturating_sub(close_len);
	let header_chars = rest[..*next_start].chars().count();
	if body_budget > header_chars && *next_start < rest.len() {
		let (sub_end, sub_next) =
			find_split_point(&rest[*next_start..], body_budget - header_chars, true);
		if sub_end > 0 {
			*split_end = *next_start + sub_end;
			*next_start += sub_next;
			*after_fence = track_fence_state(None, &rest[..*split_end]);
		}
	}
}

fn find_split_point(rest: &str, budget: usize, in_code: bool) -> (usize, usize) {
	let hard_end = byte_index_at_chars(rest, budget);
	if hard_end >= rest.len() {
		return (rest.len(), rest.len());
	}
	let window = &rest[..hard_end];

	if !in_code
		&& let Some(pos) = window.rfind("\n\n")
		&& pos > 0
		&& !window[..pos].trim().is_empty()
	{
		return (pos, pos + 2);
	}
	if let Some(pos) = window.rfind('\n')
		&& pos > 0
		&& !window[..pos].trim().is_empty()
	{
		return (pos, pos + 1);
	}
	if let Some((pos, ch)) = window
		.char_indices()
		.rev()
		.find(|&(pos, ch)| ch.is_whitespace() && pos > 0 && !window[..pos].trim().is_empty())
	{
		return (pos, pos + ch.len_utf8());
	}
	(hard_end, hard_end)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn split_large_message_keeps_short_text_as_one_chunk() {
		assert_eq!(split_large_message("", 2000), Vec::<String>::new());
		assert_eq!(split_large_message("hello world", 0), Vec::<String>::new());
		assert_eq!(
			split_large_message("hello world", 2000),
			vec!["hello world".to_owned()]
		);
		let exact = "é".repeat(2000);
		assert_eq!(split_large_message(&exact, 2000), vec![exact]);
	}

	#[test]
	fn split_large_message_splits_on_word_and_newline_boundaries_and_is_utf8_safe() {
		let paragraph_a = "alpha ".repeat(220); // 1320 chars
		let paragraph_b = "beta ".repeat(220); // 1100 chars
		let text = format!("{paragraph_a}\n\n{paragraph_b}");
		let chunks = split_large_message(&text, 2000);
		assert_eq!(chunks.len(), 2);
		assert_eq!(chunks[0], paragraph_a);
		assert_eq!(chunks[1], paragraph_b);
		assert!(chunks.iter().all(|c| c.chars().count() <= 2000));

		// Word boundary split without newlines
		let words = (0..500)
			.map(|i| format!("w{i:03}"))
			.collect::<Vec<_>>()
			.join(" ");
		let word_chunks = split_large_message(&words, 2000);
		assert_eq!(word_chunks.len(), 2);
		assert!(word_chunks.iter().all(|c| c.chars().count() <= 2000));
		assert!(!word_chunks[0].ends_with(' '));
		assert!(!word_chunks[1].starts_with(' '));
		assert_eq!(word_chunks.join(" "), words);

		// Multi-byte UTF-8 without spaces splits cleanly on char boundaries
		let emoji_wall = "🦀🚀é".repeat(900); // 2700 scalar chars
		let utf8_chunks = split_large_message(&emoji_wall, 2000);
		assert_eq!(utf8_chunks.len(), 2);
		assert_eq!(utf8_chunks[0].chars().count(), 2000);
		assert_eq!(utf8_chunks[1].chars().count(), 700);
		assert_eq!(utf8_chunks.concat(), emoji_wall);
	}

	#[test]
	fn split_large_message_preserves_fenced_code_blocks_and_caps_at_five_chunks() {
		let mut code = String::from("```rust\n");
		for line in 0..120 {
			code.push_str(&format!("    let value_{line:03} = \"hello world\";\n"));
		}
		code.push_str("```");
		let chunks = split_large_message(&code, 2000);
		assert!(chunks.len() >= 2 && chunks.len() <= MAX_SPLIT_CHUNKS);
		for chunk in &chunks {
			assert!(
				chunk.chars().count() <= 2000,
				"chunk exceeded limit: {}",
				chunk.chars().count()
			);
			assert!(
				chunk.starts_with("```rust\n"),
				"expected reopened rust fence, got: {:?}",
				&chunk[..chunk.len().min(32)]
			);
			assert!(
				chunk.ends_with("\n```") || chunk.ends_with("```"),
				"expected closed fence, got tail: {:?}",
				&chunk[chunk.len().saturating_sub(32)..]
			);
		}

		// Capped strictly at MAX_SPLIT_CHUNKS (5) even for huge inputs.
		let huge = "a ".repeat(12_000);
		let capped = split_large_message(&huge, 2000);
		assert_eq!(capped.len(), MAX_SPLIT_CHUNKS);
		assert!(capped.iter().all(|c| c.chars().count() <= 2000));
	}

	#[test]
	fn unindent_code_blocks_strips_common_indent_and_preserves_prose() {
		let input = concat!(
			"    indented prose stays\n",
			"```rust\n",
			"    fn main() {\n",
			"        println!(\"hi\");\n",
			"\n",
			"    }\n",
			"```\n",
			"  trailing prose\n",
			"```py\n",
			"\t\tdef f():\n",
			"\t\t\treturn 1\n",
			"```"
		);
		let expected = concat!(
			"    indented prose stays\n",
			"```rust\n",
			"fn main() {\n",
			"    println!(\"hi\");\n",
			"\n",
			"}\n",
			"```\n",
			"  trailing prose\n",
			"```py\n",
			"def f():\n",
			"\treturn 1\n",
			"```"
		);
		assert_eq!(unindent_code_blocks(input), expected);

		// Unclosed fences and inline code are left untouched.
		let unclosed = "```rust\n    fn unfinished() {}";
		assert_eq!(unindent_code_blocks(unclosed), unclosed);
	}

	#[test]
	fn apply_text_replace_transforms_prose_skips_code_and_stays_bounded() {
		let rules = vec![
			("shrug".into(), r"¯\_(ツ)_/¯".into()),
			("foo".into(), "foobar".into()),
		];
		let input = "say shrug and foo, keep `shrug foo` and ```\nshrug\nfoo\n```";
		let output = apply_text_replace(input, &rules);
		assert_eq!(
			output,
			"say ¯\\_(ツ)_/¯ and foobar, keep `shrug foo` and ```\nshrug\nfoo\n```"
		);

		// Cyclic rules apply in a single pass without looping.
		let cyclic = vec![("a".into(), "b".into()), ("b".into(), "a".into())];
		assert_eq!(apply_text_replace("ab `ab`", &cyclic), "ba `ab`");

		// Single-pass prevents infinite expansion loops and enforces byte ceiling.
		let expanding = vec![("x".into(), "é".repeat(128))];
		let bounded = apply_text_replace(&"x".repeat(2000), &expanding);
		assert!(bounded.len() <= MAX_TEXT_REPLACE_OUTPUT_BYTES);
		assert!(!bounded.is_empty());

		// A rule whose match ends mid-backtick-run must not panic or skip intervening text.
		let mid_run = vec![("a`".into(), "X".into()), ("mid".into(), "MID".into())];
		assert_eq!(apply_text_replace("a``", &mid_run), "X`");
		assert_eq!(
			apply_text_replace("a`` mid `mid`", &mid_run),
			"X` MID `mid`"
		);
	}

	#[test]
	fn cycle_reply_target_moves_older_newer_and_clears_past_newest() {
		let messages = [Id(10), Id(20), Id(30)];
		assert_eq!(cycle_reply_target(&[], None, ReplyCycle::Older), None);
		assert_eq!(
			cycle_reply_target(&messages, None, ReplyCycle::Older),
			Some(Id(30))
		);
		assert_eq!(
			cycle_reply_target(&messages, Some(Id(30)), ReplyCycle::Older),
			Some(Id(20))
		);
		assert_eq!(
			cycle_reply_target(&messages, Some(Id(10)), ReplyCycle::Older),
			Some(Id(10))
		);
		assert_eq!(
			cycle_reply_target(&messages, Some(Id(10)), ReplyCycle::Newer),
			Some(Id(20))
		);
		assert_eq!(
			cycle_reply_target(&messages, Some(Id(30)), ReplyCycle::Newer),
			None
		);
		assert_eq!(cycle_reply_target(&messages, None, ReplyCycle::Newer), None);
	}

	#[test]
	fn split_large_message_avoids_whitespace_only_chunks_and_empty_first_line_fences() {
		let leading_ws = format!("   \n{}", "a".repeat(2001));
		let ws_chunks = split_large_message(&leading_ws, 2000);
		assert!(!ws_chunks.is_empty());
		assert!(
			ws_chunks
				.iter()
				.all(|chunk| model::message_options::valid(chunk, 2000, false)),
			"split_large_message emitted an invalid or whitespace-only chunk: {ws_chunks:?}"
		);

		let fenced = format!("```rust\n{}\n```", "x".repeat(2000));
		let fence_chunks = split_large_message(&fenced, 2000);
		assert!(!fence_chunks.is_empty());
		assert!(
			fence_chunks.iter().all(|chunk| chunk != "```rust\n```"),
			"split_large_message must not emit an empty opening/closing fence chunk: {fence_chunks:?}"
		);
		assert!(
			fence_chunks
				.iter()
				.all(|chunk| model::message_options::valid(chunk, 2000, false)),
			"every fenced chunk must satisfy message length and validity bounds"
		);
	}
}
