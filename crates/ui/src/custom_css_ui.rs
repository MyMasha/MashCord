//! Live Custom CSS editor and `.theme.css` hot-reload manager embedded in Settings > Themes.
//!
//! All filesystem IO and native file dialogs stay off the UI thread: this module emits bounded
//! [`CustomCssAction`] requests for the desktop host and composes parsed [`CssThemeBundle`]s
//! atomically through [`crate::css_theme`].

use crate::css_theme::{
	self, CssDiagnostic, CssThemeBundle, CssThemeOverlay, DiagnosticSeverity, MAX_CSS_BYTES,
};
use crate::design;
use egui::{Color32, FontId, RichText, Stroke};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Debounce window for live hot-apply while typing in the Custom CSS editor.
pub const LIVE_APPLY_DEBOUNCE: Duration = Duration::from_millis(150);
/// Debounce window for persisting editor changes to SQLite.
pub const PERSIST_DEBOUNCE: Duration = Duration::from_millis(400);
/// Maximum queued host actions from the Custom CSS panel.
const MAX_QUEUED_ACTIONS: usize = 8;

/// Starter snippet: per-surface isolation showcase targeting MashCord's 7 isolated surfaces.
const SNIPPET_SURFACE_ISOLATION: &str = r#"/* Per-surface isolation: each rule only affects its own panel */
[data-surface="server-rail"] {
  background: #14161c;
}

[data-surface="channel-list"] {
  background: #1a1d26;
  border-color: #2b3040;
  border-radius: 10px;
}

[data-surface="chat"] {
  background: #1f232e;
}

[data-surface="composer"] {
  background: #272c3a;
  border-color: #3d455c;
  border-radius: 12px;
}

[data-surface="member-list"] {
  background: #1a1d26;
}

[data-surface="title-bar"] {
  background: #14161c;
}

[data-surface="modal"] {
  background: #222634;
  border-color: #4b5572;
  border-radius: 14px;
}
"#;

/// Starter snippet: rounded geometry & typography metrics (clamped to layout-safe bounds).
const SNIPPET_RADII_AND_TYPE: &str = r#"/* Layout-safe geometry & typography overrides */
:root {
  --radius-sm: 8px;
  --radius-md: 12px;
  --radius-lg: 16px;
  --font-size-base: 14px;
  --font-size-heading: 18px;
}
"#;

/// Starter snippet: high-contrast midnight accent palette.
const SNIPPET_MIDNIGHT_ACCENT: &str = r#"/* Midnight Indigo accent & dark surfaces */
:root, .theme-dark {
  --background-primary: #141720;
  --background-secondary: #10131b;
  --background-tertiary: #0b0d13;
  --background-floating: #1c2130;
  --brand-experiment: #7c5cff;
  --text-link: #9d85ff;
}
"#;

/// Host-executed actions requested by the Custom CSS UI.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CustomCssAction {
	/// Open a native file picker to import a `.theme.css` or `.css` file into the editor.
	ImportFile,
	/// Open a native save dialog to export the stylesheet as a `.theme.css` file.
	ExportFile { content: String },
	/// Rescan `<config_dir>/themes/` for `.theme.css` / `.css` files.
	RefreshThemes,
	/// Reveal `<config_dir>/themes/` in the OS file manager.
	OpenThemesFolder,
}

/// Metadata summary for one discovered `.theme.css` file under `<config_dir>/themes/`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DiscoveredCssTheme {
	/// Filename relative to `<config_dir>/themes/` (e.g. `"midnight.theme.css"`).
	pub file_name: String,
	/// Full path on disk.
	pub path: PathBuf,
	/// Optional `@name` from the BetterDiscord/Vencord JSDoc header.
	pub display_name: Option<String>,
	/// Optional `@author` from the header.
	pub author: Option<String>,
	/// Optional `@description` from the header.
	pub description: Option<String>,
	/// Optional `@version` from the header.
	pub version: Option<String>,
}

/// UI and composition state for Custom CSS and `.theme.css` hot-reload management.
pub struct CustomCssState {
	/// Whether inline Custom CSS is enabled.
	pub enabled: bool,
	/// Whether editor edits hot-apply automatically after [`LIVE_APPLY_DEBOUNCE`].
	pub live_apply: bool,
	/// Inline Custom CSS editor text, strictly clamped to [`MAX_CSS_BYTES`].
	pub css: String,
	/// Selected `.theme.css` filename in `<config_dir>/themes/`, if any.
	pub active_theme_file: Option<String>,
	/// Resolved `<config_dir>/themes/` directory shown to the user.
	pub themes_dir: Option<PathBuf>,
	/// Bounded list of discovered `.theme.css` / `.css` files.
	pub discovered_themes: Vec<DiscoveredCssTheme>,
	/// Last parsed bundle of the active `.theme.css` file (updated by hot-reload watcher).
	pub file_bundle: Option<CssThemeBundle>,
	/// Last parsed bundle of the inline Custom CSS buffer.
	pub inline_bundle: Option<CssThemeBundle>,
	/// Non-blocking status feedback shown in the panel.
	pub status: String,
	/// Bounded queue of host actions (import, export, refresh, open folder).
	pub actions: Vec<CustomCssAction>,
	/// True when persisted fields (`enabled`, `css`, `active_theme_file`) changed and need saving.
	pub dirty_persist: bool,
	/// Signals the desktop watcher that `active_theme_file` changed and must be reloaded/cleared.
	pub active_theme_file_changed: bool,
	/// Number of live external `.theme.css` hot-reloads received in this session.
	pub hot_reload_count: u64,
	/// Whether persisted state has been restored (prevents saving defaults before load completes).
	pub loaded: bool,
	pending_apply_at: Option<Instant>,
	pending_save_at: Option<Instant>,
	diagnostics_expanded: bool,
	unapplied_edits: bool,
	confirm_clear: bool,
}

impl Default for CustomCssState {
	fn default() -> Self {
		Self {
			enabled: false,
			live_apply: true,
			css: String::new(),
			active_theme_file: None,
			themes_dir: None,
			discovered_themes: Vec::new(),
			file_bundle: None,
			inline_bundle: None,
			status: String::new(),
			actions: Vec::new(),
			dirty_persist: false,
			active_theme_file_changed: false,
			hot_reload_count: 0,
			loaded: false,
			pending_apply_at: None,
			pending_save_at: None,
			diagnostics_expanded: false,
			unapplied_edits: false,
			confirm_clear: false,
		}
	}
}

impl CustomCssState {
	/// Whether either inline Custom CSS or an active `.theme.css` file is currently enabled.
	pub fn is_any_active(&self) -> bool {
		(self.enabled && !self.css.trim().is_empty()) || self.active_theme_file.is_some()
	}

	/// Clamp `self.css` to [`MAX_CSS_BYTES`] at a UTF-8 character boundary.
	/// Returns `true` if truncation occurred.
	pub fn clamp_css(&mut self) -> bool {
		if self.css.len() <= MAX_CSS_BYTES {
			return false;
		}
		let mut end = MAX_CSS_BYTES;
		while end > 0 && !self.css.is_char_boundary(end) {
			end -= 1;
		}
		self.css.truncate(end);
		true
	}

	fn queue_action(&mut self, action: CustomCssAction) {
		if self.actions.len() < MAX_QUEUED_ACTIONS {
			self.actions.push(action);
		} else {
			self.status =
				"Too many pending theme actions. Wait for the current operation to finish.".into();
		}
	}

	/// Schedule debounced live apply and debounced persistence after an editor edit.
	fn mark_css_edited(&mut self, ctx: &egui::Context, now: Instant) {
		if self.clamp_css() {
			self.status = format!(
				"Custom CSS reached the {} KiB limit; extra text was trimmed.",
				MAX_CSS_BYTES / 1024
			);
		}
		self.dirty_persist = true;
		self.pending_save_at = Some(now + PERSIST_DEBOUNCE);
		if self.live_apply {
			self.pending_apply_at = Some(now + LIVE_APPLY_DEBOUNCE);
			ctx.request_repaint_after(LIVE_APPLY_DEBOUNCE);
		} else {
			self.unapplied_edits = true;
			ctx.request_repaint_after(PERSIST_DEBOUNCE);
		}
	}

	/// Flush pending debounced live-apply work. Call once per frame from the UI root.
	pub fn tick(&mut self, ctx: &egui::Context, now: Instant) {
		if let Some(at) = self.pending_apply_at {
			if now >= at {
				self.pending_apply_at = None;
				self.recompute_active_overlay(ctx);
			} else {
				ctx.request_repaint_after(at.saturating_duration_since(now));
			}
		}
		if self.dirty_persist
			&& let Some(at) = self.pending_save_at
			&& now < at
		{
			ctx.request_repaint_after(at.saturating_duration_since(now));
		}
	}

	/// Whether a debounced persistence write is ready to be flushed to SQLite.
	pub fn ready_to_persist(&self, now: Instant) -> bool {
		self.loaded && self.dirty_persist && self.pending_save_at.is_none_or(|at| now >= at)
	}

	/// Snapshot current persistable fields and clear the dirty flag.
	pub fn take_persist_snapshot(&mut self) -> (bool, String, Option<String>) {
		self.clamp_css();
		self.dirty_persist = false;
		self.pending_save_at = None;
		(
			self.enabled,
			self.css.clone(),
			self.active_theme_file.clone(),
		)
	}

	/// Restore persisted Custom CSS settings on startup and apply immediately.
	pub fn restore(
		&mut self,
		ctx: &egui::Context,
		enabled: bool,
		css: String,
		active_theme_file: Option<String>,
	) {
		self.loaded = true;
		self.enabled = enabled;
		self.css = css;
		self.clamp_css();
		if self.active_theme_file != active_theme_file {
			self.file_bundle = None;
			self.active_theme_file_changed = true;
		}
		self.active_theme_file = active_theme_file;
		self.dirty_persist = false;
		self.pending_apply_at = None;
		self.pending_save_at = None;
		self.recompute_active_overlay(ctx);
	}

	/// Populate discovered `.theme.css` files from `<config_dir>/themes/`.
	pub fn set_discovered_themes(&mut self, themes_root: PathBuf, paths: Vec<PathBuf>) {
		self.themes_dir = Some(themes_root.clone());
		self.discovered_themes = paths
			.into_iter()
			.filter_map(|path| {
				let file_name = path.file_name()?.to_str()?.to_owned();
				let meta = css_theme::read_theme_header_metadata(&path, &themes_root);
				Some(DiscoveredCssTheme {
					file_name,
					path,
					display_name: meta.name,
					author: meta.author,
					description: meta.description,
					version: meta.version,
				})
			})
			.collect();
	}

	/// Receive a newly loaded or hot-reloaded `.theme.css` bundle from the desktop watcher.
	pub fn receive_file_bundle(
		&mut self,
		ctx: &egui::Context,
		file_name: &str,
		bundle: CssThemeBundle,
		is_reload: bool,
	) {
		if self.active_theme_file.as_deref() != Some(file_name) {
			return;
		}
		let error_count = bundle
			.diagnostics
			.iter()
			.filter(|d| d.severity == DiagnosticSeverity::Error)
			.count();
		self.file_bundle = Some(bundle);
		if is_reload {
			self.hot_reload_count = self.hot_reload_count.saturating_add(1);
			self.status = if error_count == 0 {
				format!("Hot-reloaded {file_name} (#{}).", self.hot_reload_count)
			} else {
				format!("Hot-reloaded {file_name} with {error_count} error(s).")
			};
		}
		self.recompute_active_overlay(ctx);
	}

	/// Clear any active `.theme.css` file bundle (e.g. when the user disables it).
	pub fn clear_file_bundle(&mut self, ctx: &egui::Context) {
		self.file_bundle = None;
		self.recompute_active_overlay(ctx);
	}

	/// Accept imported `.theme.css` content into the inline editor and apply live.
	pub fn receive_imported_css(&mut self, ctx: &egui::Context, file_name: &str, content: String) {
		self.css = content;
		let trimmed = self.clamp_css();
		self.enabled = true;
		self.dirty_persist = true;
		self.pending_save_at = Some(Instant::now());
		self.status = if trimmed {
			format!(
				"Imported {file_name} (trimmed to {} KiB limit).",
				MAX_CSS_BYTES / 1024
			)
		} else {
			format!("Imported {file_name}.")
		};
		self.apply_now(ctx);
	}

	/// Immediately cancel any pending debounce and recompile + apply the composed CSS overlay.
	pub fn apply_now(&mut self, ctx: &egui::Context) {
		self.pending_apply_at = None;
		self.recompute_active_overlay(ctx);
	}

	/// Emergency escape (`Ctrl+Shift+F12`): immediately disable Custom CSS and any active
	/// `.theme.css` file, clear the process-wide CSS overlay, and persist the safe state.
	/// Preserves the editor text buffer so the user can fix the broken rule without losing work.
	pub fn emergency_reset(&mut self, ctx: &egui::Context) {
		let had_active = self.enabled
			|| self.active_theme_file.is_some()
			|| css_theme::active_css_overlay().is_some();
		self.enabled = false;
		self.active_theme_file = None;
		self.active_theme_file_changed = true;
		self.file_bundle = None;
		self.pending_apply_at = None;
		css_theme::clear_active_css();
		design::apply(ctx);
		if had_active {
			self.dirty_persist = true;
			self.pending_save_at = Some(Instant::now());
			self.status =
				"Emergency reset (Ctrl+Shift+F12): Custom CSS and active .theme.css disabled."
					.into();
		}
		ctx.request_repaint();
	}

	/// Recompile inline CSS and compose it cleanly on top of any active `.theme.css` file.
	pub fn recompute_active_overlay(&mut self, ctx: &egui::Context) {
		self.unapplied_edits = false;
		let inline_bundle = if self.css.trim().is_empty() {
			None
		} else {
			Some(css_theme::parse_css_theme(&self.css))
		};
		let inline_overlay = if self.enabled {
			inline_bundle
				.as_ref()
				.map(|bundle| bundle.overlay.clone())
				.filter(|overlay| !overlay.is_empty())
		} else {
			None
		};
		self.inline_bundle = inline_bundle;

		let file_overlay = self
			.active_theme_file
			.as_ref()
			.and(self.file_bundle.as_ref())
			.map(|bundle| bundle.overlay.clone())
			.filter(|overlay| !overlay.is_empty());

		// Composition order: active `.theme.css` file first, inline Custom CSS overrides on top.
		let composed: Option<CssThemeOverlay> = match (file_overlay, inline_overlay) {
			(Some(mut base), Some(top)) => {
				base.merge(&top);
				Some(base)
			}
			(Some(base), None) => Some(base),
			(None, Some(top)) => Some(top),
			(None, None) => None,
		};

		match composed {
			Some(overlay) if !overlay.is_empty() => {
				css_theme::set_active_css(Some(Arc::new(overlay)));
			}
			_ => {
				css_theme::clear_active_css();
			}
		}
		design::apply(ctx);
		ctx.request_repaint();
	}

	/// Collect all current diagnostics from both the active `.theme.css` file and inline editor.
	pub fn all_diagnostics(&self) -> Vec<(String, &CssDiagnostic)> {
		let mut out = Vec::new();
		if let (Some(file_name), Some(bundle)) = (&self.active_theme_file, &self.file_bundle) {
			for diag in &bundle.diagnostics {
				out.push((file_name.clone(), diag));
			}
		}
		if let Some(bundle) = &self.inline_bundle {
			for diag in &bundle.diagnostics {
				out.push(("Custom CSS".to_owned(), diag));
			}
		}
		out
	}

	/// Render the Custom CSS & `.theme.css` Manager panel inside Settings > Themes.
	pub fn show(&mut self, ui: &mut egui::Ui) {
		let colors = design::palette(ui);
		let dark = ui.visuals().dark_mode;
		let now = Instant::now();

		// 1. Master controls & live status card
		design::card(ui, |ui| {
			let mut enabled = self.enabled;
			if design::switch(
				ui,
				"Enable Custom CSS",
				Some(
					"Apply your custom Discord / BetterDiscord / Vencord stylesheet live. Press Ctrl+Shift+F12 anytime for an emergency reset.",
				),
				&mut enabled,
			)
			.changed()
			{
				self.enabled = enabled;
				self.dirty_persist = true;
				self.pending_save_at = Some(now);
				self.apply_now(ui.ctx());
			}
			design::card_divider(ui);
			let mut live = self.live_apply;
			if design::switch(
				ui,
				"Live Hot-Apply",
				Some("Recompile and preview edits automatically (~150 ms debounce) while typing."),
				&mut live,
			)
			.changed()
			{
				self.live_apply = live;
				if self.live_apply && self.enabled {
					self.apply_now(ui.ctx());
				}
			}

			// Active composition indicator
			let active_file = self.active_theme_file.clone();
			let inline_active = self.enabled && !self.css.trim().is_empty();
			if active_file.is_some() || inline_active {
				design::card_divider(ui);
				ui.horizontal_wrapped(|ui| {
					ui.spacing_mut().item_spacing.x = 8.0;
					let summary = match (active_file.as_deref(), inline_active) {
						(Some(file), true) => {
							format!("Active composition: {file} + inline Custom CSS overrides")
						}
						(Some(file), false) => format!("Active .theme.css: {file}"),
						(None, true) => "Active: inline Custom CSS".to_owned(),
						(None, false) => String::new(),
					};
					ui.label(
						RichText::new(summary)
							.size(12.5)
							.color(colors.positive)
							.strong(),
					);
				});
			}
		});

		if !self.status.is_empty() {
			ui.add_space(4.0);
			let mut dismiss = false;
			egui::Frame::new()
				.fill(colors.raised)
				.corner_radius(9)
				.stroke(Stroke::new(1.0, colors.border))
				.inner_margin(egui::Margin::symmetric(12, 8))
				.show(ui, |ui| {
					ui.set_width((ui.available_width() - 24.0).max(1.0));
					ui.horizontal(|ui| {
						ui.label(RichText::new(&self.status).size(12.5).color(colors.text));
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							if ui.small_button("Dismiss").clicked() {
								dismiss = true;
							}
						});
					});
				});
			if dismiss {
				self.status.clear();
			}
		}

		// 2. Quick tools, snippets, import/export, reset
		ui.horizontal_wrapped(|ui| {
			ui.spacing_mut().item_spacing = egui::vec2(8.0, 8.0);
			if !self.live_apply
				&& design::button(ui, "Apply Now", design::ButtonKind::Primary).clicked()
			{
				self.enabled = true;
				self.dirty_persist = true;
				self.pending_save_at = Some(now);
				self.apply_now(ui.ctx());
			}
			if design::button(
				ui,
				"Insert Discord CSS Variables",
				design::ButtonKind::Outline,
			)
			.on_hover_text("Insert the current palette as standard Discord CSS custom properties.")
			.clicked()
			{
				let exported = css_theme::export_palette_as_css_variables(&colors, dark);
				if self.css.trim().is_empty() {
					self.css = exported;
				} else {
					if !self.css.ends_with('\n') {
						self.css.push('\n');
					}
					self.css.push('\n');
					self.css.push_str(&exported);
				}
				self.enabled = true;
				let trimmed = self.clamp_css();
				self.dirty_persist = true;
				self.pending_save_at = Some(now);
				self.status = if trimmed {
					format!(
						"Inserted Discord CSS variables (trimmed to {} KiB limit).",
						MAX_CSS_BYTES / 1024
					)
				} else {
					"Inserted current theme as Discord CSS variables.".into()
				};
				self.apply_now(ui.ctx());
			}
			let snippets_btn = design::button(ui, "Snippets ▾", design::ButtonKind::Outline);
			egui::Popup::menu(&snippets_btn).show(|ui| {
				ui.set_min_width(210.0);
				for (label, snippet) in [
					("Per-Surface Isolation", SNIPPET_SURFACE_ISOLATION),
					("Rounded Radii & Typography", SNIPPET_RADII_AND_TYPE),
					("Midnight Indigo Accent", SNIPPET_MIDNIGHT_ACCENT),
				] {
					if ui.button(label).clicked() {
						if !self.css.trim().is_empty() {
							if !self.css.ends_with('\n') {
								self.css.push('\n');
							}
							self.css.push('\n');
						}
						self.css.push_str(snippet);
						self.enabled = true;
						let trimmed = self.clamp_css();
						self.dirty_persist = true;
						self.pending_save_at = Some(now);
						self.status = if trimmed {
							format!(
								"Inserted snippet: {label} (trimmed to {} KiB limit).",
								MAX_CSS_BYTES / 1024
							)
						} else {
							format!("Inserted snippet: {label}.")
						};
						self.apply_now(ui.ctx());
						ui.close();
					}
				}
			});
			if design::button(ui, "Import .theme.css", design::ButtonKind::Outline).clicked() {
				self.queue_action(CustomCssAction::ImportFile);
			}
			if design::button(ui, "Export .theme.css", design::ButtonKind::Outline).clicked() {
				let content = if self.css.trim().is_empty() {
					css_theme::export_palette_as_css_variables(&colors, dark)
				} else {
					self.css.clone()
				};
				self.queue_action(CustomCssAction::ExportFile { content });
			}
			let can_clear =
				!self.css.is_empty() || self.enabled || self.active_theme_file.is_some();
			if ui
				.add_enabled_ui(can_clear, |ui| {
					design::button(ui, "Clear / Reset CSS", design::ButtonKind::Danger)
						.on_hover_text(
							"Clear inline Custom CSS and disable active CSS theme overrides.",
						)
				})
				.inner
				.clicked()
			{
				if !self.css.trim().is_empty() || self.active_theme_file.is_some() {
					self.confirm_clear = true;
				} else {
					self.clear_all_css(ui.ctx(), now);
				}
			}
		});

		// 3. Syntax-highlighted multiline CSS editor with line numbers and byte counter
		self.show_editor(ui, &colors, now);

		// 4. Non-blocking Diagnostics Bar
		self.show_diagnostics(ui, &colors);

		// 5. Local `.theme.css` Hot-Reload Manager
		self.show_theme_files(ui, &colors, now);

		if self.confirm_clear {
			match crate::dialog::Confirm::new(
				"confirm-clear-custom-css",
				"Clear Custom CSS?",
				"This will clear your inline stylesheet and disable any active .theme.css override. This cannot be undone.",
			)
			.confirm_label("Clear / Reset CSS")
			.danger()
			.show(ui.ctx())
			{
				Some(crate::dialog::Choice::Confirmed) => {
					self.confirm_clear = false;
					self.clear_all_css(ui.ctx(), now);
				}
				Some(crate::dialog::Choice::Cancelled) => {
					self.confirm_clear = false;
				}
				None => {}
			}
		}
	}

	fn clear_all_css(&mut self, ctx: &egui::Context, now: Instant) {
		self.css.clear();
		self.enabled = false;
		self.active_theme_file = None;
		self.active_theme_file_changed = true;
		self.file_bundle = None;
		self.inline_bundle = None;
		self.unapplied_edits = false;
		self.dirty_persist = true;
		self.pending_save_at = Some(now);
		self.status = "Cleared Custom CSS and reset active CSS overrides.".into();
		self.apply_now(ctx);
	}

	fn show_editor(&mut self, ui: &mut egui::Ui, colors: &design::Palette, now: Instant) {
		let bytes = self.css.len();
		let chars = self.css.chars().count();
		let lines = self.css.bytes().filter(|&b| b == b'\n').count() + 1;
		let pct = (bytes as f64 / MAX_CSS_BYTES as f64 * 100.0).min(100.0);
		let counter_color = if bytes >= MAX_CSS_BYTES {
			colors.danger
		} else if bytes * 100 >= MAX_CSS_BYTES * 85 {
			colors.warning
		} else {
			colors.muted
		};

		// Map inline diagnostic line numbers to highest severity for gutter coloring.
		let mut line_severity: BTreeMap<usize, DiagnosticSeverity> = BTreeMap::new();
		if let Some(bundle) = &self.inline_bundle {
			for diag in &bundle.diagnostics {
				line_severity
					.entry(diag.line)
					.and_modify(|existing| {
						if severity_rank(diag.severity) > severity_rank(*existing) {
							*existing = diag.severity;
						}
					})
					.or_insert(diag.severity);
			}
		}

		egui::Frame::new()
			.fill(colors.raised)
			.corner_radius(10)
			.stroke(Stroke::new(1.0, colors.border))
			.inner_margin(egui::Margin::same(10))
			.show(ui, |ui| {
				ui.set_width((ui.available_width()).max(1.0));
				// Editor header strip
				ui.horizontal(|ui| {
					ui.label(
						design::semibold(ui, "Custom CSS Stylesheet", 13.5)
							.color(colors.text_strong),
					);
					if self.pending_apply_at.is_some() {
						ui.label(RichText::new("· updating…").size(12.0).color(colors.accent));
					} else if !self.live_apply && self.unapplied_edits {
						ui.label(
							RichText::new("· unapplied changes (Ctrl/Cmd+Enter to apply)")
								.size(12.0)
								.color(colors.warning),
						);
					}
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
						ui.label(
							RichText::new(format!(
								"{bytes} / {MAX_CSS_BYTES} B ({pct:.1}%) · {chars} chars · {lines} lines"
							))
							.monospace()
							.size(11.5)
							.color(counter_color),
						);
					});
				});
				ui.add_space(6.0);

				let code_colors = design::code_colors(ui);
				let plain_color = colors.text;
				let font_size = 13.0_f32;
				let mut layouter =
					move |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, _wrap_width: f32| {
						let job = build_css_layout_job(
							buffer.as_str(),
							font_size,
							code_colors,
							plain_color,
						);
						ui.fonts_mut(|fonts| fonts.layout_job(job))
					};

				let gutter_lines = lines.max(14);
				let digits = gutter_lines.to_string().len().max(2);
				let gutter_width = (digits as f32 * 8.0 + 14.0).max(32.0);
				let mut edited = false;

				let mut apply_shortcut = false;
				egui::Frame::new()
					.fill(colors.base)
					.corner_radius(8)
					.stroke(Stroke::new(1.0, colors.border))
					.inner_margin(egui::Margin::symmetric(6, 6))
					.show(ui, |ui| {
						egui::ScrollArea::both()
							.id_salt("custom-css-editor-scroll")
							.max_height(320.0)
							.min_scrolled_height(240.0)
							.auto_shrink([false, false])
							.show(ui, |ui| {
								ui.horizontal_top(|ui| {
									ui.spacing_mut().item_spacing.x = 8.0;
									// Line-number gutter aligned 1:1 with non-wrapped monospace rows.
									let mut gutter_job = egui::text::LayoutJob::default();
									gutter_job.wrap.max_width = f32::INFINITY;
									for line_no in 1..=gutter_lines {
										let color = match line_severity.get(&line_no) {
											Some(DiagnosticSeverity::Error) => colors.danger,
											Some(DiagnosticSeverity::Warning) => colors.warning,
											_ => colors.muted,
										};
										let prefix = if line_no > 1 { "\n" } else { "" };
										gutter_job.append(
											&format!("{prefix}{line_no:>digits$}"),
											0.0,
											egui::TextFormat {
												font_id: FontId::monospace(font_size),
												color,
												..Default::default()
											},
										);
									}
									ui.allocate_ui_with_layout(
										egui::vec2(gutter_width, 0.0),
										egui::Layout::top_down(egui::Align::RIGHT),
										|ui| {
											ui.add_space(2.0);
											ui.add(egui::Label::new(gutter_job).selectable(false));
										},
									);

									// Subtle vertical separator between gutter and editor
									let sep_rect = egui::Rect::from_min_size(
										ui.cursor().min,
										egui::vec2(1.0, (gutter_lines as f32 * (font_size + 3.0)).max(220.0)),
									);
									ui.painter().rect_filled(sep_rect, 0.0, colors.border);
									ui.add_space(4.0);

									let response = ui.add(
										egui::TextEdit::multiline(&mut self.css)
											.id_salt("custom-css-code-editor")
											.code_editor()
											.desired_rows(14)
											.desired_width(f32::INFINITY)
											.frame(egui::Frame::NONE)
											.hint_text(
												"/* Paste or write Discord / MashCord CSS here…\n   :root { --brand-experiment: #5865f2; }\n   [data-surface=\"chat\"] { background: #181b24; } */",
											)
											.layouter(&mut layouter),
									);
									if response.changed() {
										edited = true;
									}
									if response.has_focus()
										&& ui.input_mut(|input| {
											input.consume_key(
												egui::Modifiers::COMMAND,
												egui::Key::Enter,
											)
										}) {
										apply_shortcut = true;
									}
								});
							});
					});

				if edited {
					self.mark_css_edited(ui.ctx(), now);
				}
				if apply_shortcut {
					self.enabled = true;
					self.dirty_persist = true;
					self.pending_save_at = Some(now);
					self.apply_now(ui.ctx());
				}
			});
	}

	fn show_diagnostics(&mut self, ui: &mut egui::Ui, colors: &design::Palette) {
		let mut expanded = self.diagnostics_expanded;
		let diagnostics = self.all_diagnostics();
		let errors = diagnostics
			.iter()
			.filter(|(_, d)| d.severity == DiagnosticSeverity::Error)
			.count();
		let warnings = diagnostics
			.iter()
			.filter(|(_, d)| d.severity == DiagnosticSeverity::Warning)
			.count();
		let infos = diagnostics
			.iter()
			.filter(|(_, d)| d.severity == DiagnosticSeverity::Info)
			.count();

		let (border_color, summary_color, summary_text) = if errors > 0 {
			(
				colors.danger,
				colors.danger,
				format!(
					"{errors} error(s), {warnings} warning(s) — invalid rules are safely ignored."
				),
			)
		} else if warnings > 0 {
			(
				colors.warning,
				colors.warning,
				format!("{warnings} warning(s) — stylesheet applied safely."),
			)
		} else if infos > 0 {
			(
				colors.border,
				colors.muted,
				format!("{infos} info notice(s)."),
			)
		} else if let Some(overlay) = css_theme::active_css_overlay() {
			(
				colors.border,
				colors.positive,
				format!(
					"Valid CSS · {} variables · {} rules active",
					overlay.variable_count, overlay.rule_count
				),
			)
		} else {
			(
				colors.border,
				colors.muted,
				"No active CSS overrides. Diagnostics appear here without blocking edits."
					.to_owned(),
			)
		};

		egui::Frame::new()
			.fill(colors.raised)
			.corner_radius(9)
			.stroke(Stroke::new(1.0, border_color))
			.inner_margin(egui::Margin::symmetric(12, 8))
			.show(ui, |ui| {
				ui.set_width((ui.available_width()).max(1.0));
				ui.horizontal(|ui| {
					ui.label(RichText::new(summary_text).size(12.5).color(summary_color));
					if diagnostics.len() > 3 {
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							let label = if expanded { "Show less" } else { "Show all" };
							if ui.small_button(label).clicked() {
								expanded = !expanded;
							}
						});
					}
				});

				if !diagnostics.is_empty() {
					ui.add_space(4.0);
					let limit = if expanded {
						diagnostics.len()
					} else {
						diagnostics.len().min(3)
					};
					for (source, diag) in diagnostics.iter().take(limit) {
						let (tag, color) = match diag.severity {
							DiagnosticSeverity::Error => ("ERR", colors.danger),
							DiagnosticSeverity::Warning => ("WARN", colors.warning),
							DiagnosticSeverity::Info => ("INFO", colors.muted),
						};
						ui.horizontal_wrapped(|ui| {
							ui.spacing_mut().item_spacing.x = 6.0;
							ui.label(
								RichText::new(format!("[{tag} · {source}:L{}]", diag.line))
									.monospace()
									.size(11.5)
									.color(color),
							);
							ui.label(RichText::new(&diag.message).size(12.0).color(colors.text));
						});
					}
					if !expanded && diagnostics.len() > 3 {
						ui.label(
							RichText::new(format!("… and {} more.", diagnostics.len() - 3))
								.size(11.5)
								.color(colors.muted),
						);
					}
				}
			});
		self.diagnostics_expanded = expanded;
	}

	fn show_theme_files(&mut self, ui: &mut egui::Ui, colors: &design::Palette, now: Instant) {
		design::group(ui, "Local .theme.css Files (Hot-Reload)", |ui| {
			let dir_text = self
				.themes_dir
				.as_deref()
				.map(Path::display)
				.map_or_else(|| "<config_dir>/themes/".to_owned(), |d| d.to_string());

			ui.horizontal_wrapped(|ui| {
				ui.spacing_mut().item_spacing = egui::vec2(8.0, 6.0);
				ui.label(
					RichText::new(format!("Folder: {dir_text}"))
						.monospace()
						.size(11.5)
						.color(colors.muted),
				);
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					if design::button(ui, "Open Folder", design::ButtonKind::Outline).clicked() {
						self.queue_action(CustomCssAction::OpenThemesFolder);
					}
					if design::button(ui, "Refresh", design::ButtonKind::Outline).clicked() {
						self.queue_action(CustomCssAction::RefreshThemes);
					}
				});
			});

			design::card_divider(ui);

			if self.discovered_themes.is_empty() {
				ui.label(
					RichText::new(
						"No .theme.css files found yet. Drop any BetterDiscord, Vencord, or MashCord .theme.css file into the themes folder and click Refresh. Edits in VS Code or any external editor hot-reload live every 500 ms.",
					)
					.size(12.5)
					.color(colors.muted),
				);
				return;
			}

			let mut select_file: Option<Option<String>> = None;
			let themes_snapshot = self.discovered_themes.clone();
			for (idx, theme) in themes_snapshot.iter().enumerate() {
				if idx > 0 {
					design::card_divider(ui);
				}
				let active = self.active_theme_file.as_deref() == Some(theme.file_name.as_str());
				let title = theme
					.display_name
					.as_deref()
					.unwrap_or(&theme.file_name)
					.to_owned();
				let mut meta_parts = Vec::new();
				meta_parts.push(theme.file_name.clone());
				if let Some(version) = &theme.version {
					meta_parts.push(format!("v{version}"));
				}
				if let Some(author) = &theme.author {
					meta_parts.push(format!("by {author}"));
				}
				if active {
					meta_parts.push("Active · Hot-Reloading".to_owned());
				}
				let mut detail = meta_parts.join(" · ");
				if let Some(desc) = &theme.description {
					detail.push('\n');
					detail.push_str(desc);
				}

				design::row(ui, &title, Some(&detail), |ui| {
					if active {
						if design::button(ui, "Disable", design::ButtonKind::Outline).clicked() {
							select_file = Some(None);
						}
					} else if design::button(ui, "Enable", design::ButtonKind::Primary).clicked() {
						select_file = Some(Some(theme.file_name.clone()));
					}
				});
			}

			if let Some(next_file) = select_file
				&& self.active_theme_file != next_file
			{
				self.active_theme_file = next_file;
				self.active_theme_file_changed = true;
				self.file_bundle = None;
				self.recompute_active_overlay(ui.ctx());
				self.dirty_persist = true;
				self.pending_save_at = Some(now);
			}
		});
	}
}

fn severity_rank(severity: DiagnosticSeverity) -> u8 {
	match severity {
		DiagnosticSeverity::Info => 0,
		DiagnosticSeverity::Warning => 1,
		DiagnosticSeverity::Error => 2,
	}
}

/// Build a syntax-highlighted [`egui::text::LayoutJob`] for CSS text using [`crate::highlight`].
pub(crate) fn build_css_layout_job(
	code: &str,
	font_size: f32,
	code_colors: design::CodeColors,
	plain: Color32,
) -> egui::text::LayoutJob {
	let mut job = egui::text::LayoutJob::default();
	job.wrap.max_width = f32::INFINITY;
	if code.is_empty() {
		return job;
	}
	let segments = crate::highlight::tokenize(crate::highlight::Language::Css, code);
	for (start, end, token) in segments {
		let Some(slice) = code.get(start as usize..end as usize) else {
			continue;
		};
		let color = code_colors.color(token, plain);
		job.append(
			slice,
			0.0,
			egui::TextFormat {
				font_id: FontId::monospace(font_size),
				color,
				italics: token == crate::highlight::Token::Comment,
				..Default::default()
			},
		);
	}
	job
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::css_theme::SurfaceKind;

	#[test]
	fn headless_live_editing_diagnostics_composition_and_emergency_reset() {
		let _guard = css_theme::TEST_ACTIVE_CSS_LOCK
			.lock()
			.unwrap_or_else(|e| e.into_inner());
		let ctx = egui::Context::default();
		css_theme::clear_active_css();

		let mut state = CustomCssState {
			enabled: true,
			live_apply: true,
			..Default::default()
		};

		// 1. Live editing updates css_theme::active_css_overlay() after debounce tick.
		let t0 = Instant::now();
		state.css =
			":root { --brand-experiment: #ff3366; }\n[data-surface=\"chat\"] { background: #102030; }"
				.into();
		state.mark_css_edited(&ctx, t0);
		assert!(state.pending_apply_at.is_some());
		// Before debounce elapses, overlay has not yet applied.
		state.tick(&ctx, t0 + Duration::from_millis(50));
		assert!(css_theme::active_css_overlay().is_none());
		// Once debounce elapses, active overlay updates automatically.
		state.tick(&ctx, t0 + LIVE_APPLY_DEBOUNCE + Duration::from_millis(5));
		let overlay = css_theme::active_css_overlay().expect("live edit installed overlay");
		assert_eq!(
			overlay.shared.accent,
			Some(Color32::from_rgb(0xff, 0x33, 0x66))
		);
		assert_eq!(
			css_theme::surface_override(SurfaceKind::Chat, true).and_then(|s| s.background),
			Some(Color32::from_rgb(0x10, 0x20, 0x30))
		);
		// Per-surface isolation: Chat override does not leak into ChannelList or ServerRail.
		let chat_frame = design::apply_surface_override_for(
			&ctx,
			egui::Frame::new().fill(Color32::from_rgb(0x01, 0x02, 0x03)),
			SurfaceKind::Chat,
		);
		let rail_frame = design::apply_surface_override_for(
			&ctx,
			egui::Frame::new().fill(Color32::from_rgb(0x01, 0x02, 0x03)),
			SurfaceKind::ServerRail,
		);
		assert_eq!(chat_frame.fill, Color32::from_rgb(0x10, 0x20, 0x30));
		assert_eq!(rail_frame.fill, Color32::from_rgb(0x01, 0x02, 0x03));

		// 2. Combined composition: `.theme.css` file first, inline Custom CSS overrides on top.
		state.active_theme_file = Some("base.theme.css".into());
		let file_bundle = css_theme::parse_css_theme(
			":root { --brand-experiment: #00aa00; --background-tertiary: #090a0f; }\n[data-surface=\"server-rail\"] { background: #111218; }",
		);
		state.receive_file_bundle(&ctx, "base.theme.css", file_bundle, true);
		assert_eq!(state.hot_reload_count, 1);
		let composed = css_theme::active_css_overlay().expect("composed overlay active");
		// Inline accent overrides file accent:
		assert_eq!(
			composed.shared.accent,
			Some(Color32::from_rgb(0xff, 0x33, 0x66))
		);
		// File tertiary background & server-rail surface preserved:
		assert_eq!(
			composed.shared.base,
			Some(Color32::from_rgb(0x09, 0x0a, 0x0f))
		);
		assert_eq!(
			composed
				.surface_override(SurfaceKind::ServerRail, true)
				.and_then(|s| s.background),
			Some(Color32::from_rgb(0x11, 0x12, 0x18))
		);

		// 3. Invalid CSS produces diagnostics and renders in headless egui without panicking.
		state.css = "@import url(\"https://example.com/remote.css\");\n:root { --brand-experiment: #112233; ".into();
		state.apply_now(&ctx);
		let diags = state.all_diagnostics();
		assert!(
			!diags.is_empty(),
			"remote @import and unclosed brace must produce non-blocking diagnostics"
		);

		let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
			egui::CentralPanel::default().show(ui, |ui| {
				state.show(ui);
			});
		});
		out.textures_delta.clear();

		// 4. Ctrl+Shift+F12 emergency reset via MessagingUi clears active CSS cleanly.
		let mut ui_app = crate::MessagingUi {
			custom_css: state,
			..Default::default()
		};
		let mut input = egui::RawInput::default();
		input.events.push(egui::Event::Key {
			key: egui::Key::F12,
			physical_key: Some(egui::Key::F12),
			pressed: true,
			repeat: false,
			modifiers: egui::Modifiers::CTRL | egui::Modifiers::SHIFT,
		});
		let mut out = ctx.run_ui(input, |_ui| {
			if ui_app.extensions.reset_theme_shortcut(&ctx) {
				ui_app.custom_css.emergency_reset(&ctx);
			}
		});
		out.textures_delta.clear();
		assert!(
			css_theme::active_css_overlay().is_none(),
			"Ctrl+Shift+F12 must clear active CSS overlay"
		);
		assert!(!ui_app.custom_css.enabled);
		assert!(ui_app.custom_css.active_theme_file.is_none());
		assert!(
			!ui_app.custom_css.css.is_empty(),
			"emergency reset keeps the editor buffer so the user can fix broken CSS"
		);
	}

	#[test]
	fn switching_theme_file_clears_stale_file_bundle_and_diagnostics() {
		let _lock = css_theme::TEST_ACTIVE_CSS_LOCK
			.lock()
			.unwrap_or_else(|e| e.into_inner());
		struct ClearGuard;
		impl Drop for ClearGuard {
			fn drop(&mut self) {
				css_theme::clear_active_css();
			}
		}
		let _guard = ClearGuard;

		let ctx = egui::Context::default();
		let mut state = CustomCssState {
			active_theme_file: Some("first.theme.css".into()),
			..Default::default()
		};
		let bad_bundle = css_theme::parse_css_theme(
			"@import url(\"https://example.com/a.css\");\n:root { --brand-experiment: #112233; }",
		);
		state.receive_file_bundle(&ctx, "first.theme.css", bad_bundle, false);
		assert!(state.file_bundle.is_some());
		assert!(
			state
				.all_diagnostics()
				.iter()
				.any(|(src, _)| src == "first.theme.css")
		);

		// Restoring with a different active theme file must drop the previous file's bundle.
		state.restore(&ctx, false, String::new(), Some("second.theme.css".into()));
		assert!(
			state.file_bundle.is_none(),
			"stale file_bundle must be cleared when switching active_theme_file"
		);
		assert!(
			state.all_diagnostics().is_empty(),
			"diagnostics from previous file must not be attributed to the new file"
		);
		assert!(
			css_theme::active_css_overlay().is_none(),
			"stale file overlay must not remain active after switching files"
		);
	}

	#[test]
	fn restore_to_none_signals_active_theme_file_changed() {
		let _lock = css_theme::TEST_ACTIVE_CSS_LOCK
			.lock()
			.unwrap_or_else(|e| e.into_inner());
		struct ClearGuard;
		impl Drop for ClearGuard {
			fn drop(&mut self) {
				css_theme::clear_active_css();
			}
		}
		let _guard = ClearGuard;

		let ctx = egui::Context::default();
		let mut state = CustomCssState {
			active_theme_file: Some("first.theme.css".into()),
			active_theme_file_changed: false,
			..Default::default()
		};
		let bundle = css_theme::parse_css_theme(":root { --brand-experiment: #112233; }");
		state.receive_file_bundle(&ctx, "first.theme.css", bundle, false);
		assert!(state.file_bundle.is_some());
		assert!(!state.active_theme_file_changed);

		state.restore(&ctx, false, String::new(), None);
		assert!(state.active_theme_file.is_none());
		assert!(state.file_bundle.is_none());
		assert!(
			state.active_theme_file_changed,
			"clearing active_theme_file from Some to None must signal sync_custom_css to clear the watcher"
		);
		assert!(css_theme::active_css_overlay().is_none());

		// A no-op restore from None to None after syncing must not spuriously re-trigger.
		state.active_theme_file_changed = false;
		state.restore(&ctx, false, String::new(), None);
		assert!(!state.active_theme_file_changed);
	}
}
