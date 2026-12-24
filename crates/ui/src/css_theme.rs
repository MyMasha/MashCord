//! Native pure-Rust `.theme.css` parser, Discord/BetterDiscord/Vencord CSS variable
//! dictionary, layout-safe metric clamping, surface isolation, and hot-reload engine.
//!
//! All parsing and file loading are strictly bounded (size, rule count, custom property
//! count, `@import` depth/count, `var()` recursion depth) and strictly offline: remote
//! `@import` URLs are rejected with non-fatal diagnostics, and local `@import` paths are
//! restricted to the configured themes directory without path traversal.

use crate::design::{self, Palette};
use egui::Color32;
use extensions::ThemeStyle;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime};

/// Maximum total stylesheet payload in bytes (root file plus all local `@import`s).
pub const MAX_CSS_BYTES: usize = 256 * 1024;
/// Maximum local `@import` recursion depth.
pub const MAX_IMPORT_DEPTH: usize = 4;
/// Maximum number of local `@import` files expanded per bundle.
pub const MAX_IMPORT_COUNT: usize = 8;
/// Maximum number of CSS rules parsed per bundle.
pub const MAX_RULES: usize = 512;
/// Maximum number of custom properties stored per bundle.
pub const MAX_CUSTOM_PROPERTIES: usize = 512;
/// Maximum `var()` expansion recursion depth.
pub const MAX_VAR_DEPTH: usize = 8;
/// Maximum byte length of a single resolved CSS variable expression.
const MAX_RESOLVED_VAR_BYTES: usize = 4096;
/// Maximum total `var()` substitutions performed while resolving one CSS expression.
const MAX_VAR_EXPANSIONS: usize = 64;
/// Maximum number of pending surface declarations retained per stylesheet parse.
const MAX_SURFACE_DECLS: usize = 2048;
/// Maximum number of diagnostics recorded per parse.
pub const MAX_DIAGNOSTICS: usize = 128;
/// Maximum character length of each metadata header field.
const MAX_METADATA_VALUE_CHARS: usize = 200;
/// Maximum nested `@media` / `@supports` block depth.
const MAX_BLOCK_DEPTH: usize = 8;
/// Maximum number of theme files returned by [`CssThemeWatcher::discover_themes`].
const MAX_DISCOVERED_THEMES: usize = 64;
/// Default interval between filesystem metadata checks during hot-reload polling.
pub const DEFAULT_WATCH_INTERVAL: Duration = Duration::from_millis(500);

/// BetterDiscord / Vencord `/** ... */` JSDoc header metadata.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CssThemeMetadata {
	pub name: Option<String>,
	pub author: Option<String>,
	pub description: Option<String>,
	pub version: Option<String>,
	pub source: Option<String>,
	pub website: Option<String>,
}

/// Severity of a non-fatal CSS diagnostic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticSeverity {
	Info,
	Warning,
	Error,
}

/// Structured non-fatal parser/loader diagnostic.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CssDiagnostic {
	pub line: usize,
	pub message: String,
	pub severity: DiagnosticSeverity,
}

/// Isolated UI surface targetable via `[data-surface="..."]` or Discord class aliases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum SurfaceKind {
	ServerRail,
	ChannelList,
	Chat,
	Composer,
	MemberList,
	TitleBar,
	Modal,
}

impl SurfaceKind {
	pub const ALL: [SurfaceKind; 7] = [
		SurfaceKind::ServerRail,
		SurfaceKind::ChannelList,
		SurfaceKind::Chat,
		SurfaceKind::Composer,
		SurfaceKind::MemberList,
		SurfaceKind::TitleBar,
		SurfaceKind::Modal,
	];

	/// Canonical `data-surface` attribute value for this surface.
	pub fn css_name(self) -> &'static str {
		match self {
			SurfaceKind::ServerRail => "server-rail",
			SurfaceKind::ChannelList => "channel-list",
			SurfaceKind::Chat => "chat",
			SurfaceKind::Composer => "composer",
			SurfaceKind::MemberList => "member-list",
			SurfaceKind::TitleBar => "title-bar",
			SurfaceKind::Modal => "modal",
		}
	}

	fn from_data_surface(name: &str) -> Option<SurfaceKind> {
		match name.trim().to_ascii_lowercase().as_str() {
			"server-rail" | "guilds" | "rail" | "server-list" => Some(SurfaceKind::ServerRail),
			"channel-list" | "sidebar" | "channels" => Some(SurfaceKind::ChannelList),
			"chat" | "messages" | "chat-content" => Some(SurfaceKind::Chat),
			"composer" | "input" | "channel-textarea" => Some(SurfaceKind::Composer),
			"member-list" | "members" => Some(SurfaceKind::MemberList),
			"title-bar" | "titlebar" | "header" => Some(SurfaceKind::TitleBar),
			"modal" | "popout" | "dialog" => Some(SurfaceKind::Modal),
			_ => None,
		}
	}
}

/// Per-surface visual overrides, clamped so CSS cannot break layout geometry.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SurfaceOverride {
	pub background: Option<Color32>,
	pub border_color: Option<Color32>,
	pub border_width: Option<f32>,
	pub border_radius: Option<u8>,
	pub opacity: Option<f32>,
}

impl SurfaceOverride {
	pub fn is_empty(&self) -> bool {
		self.background.is_none()
			&& self.border_color.is_none()
			&& self.border_width.is_none()
			&& self.border_radius.is_none()
			&& self.opacity.is_none()
	}

	fn merge(&mut self, other: SurfaceOverride) {
		if other.background.is_some() {
			self.background = other.background;
		}
		if other.border_color.is_some() {
			self.border_color = other.border_color;
		}
		if other.border_width.is_some() {
			self.border_width = other.border_width;
		}
		if other.border_radius.is_some() {
			self.border_radius = other.border_radius;
		}
		if other.opacity.is_some() {
			self.opacity = other.opacity;
		}
	}
}

/// Optional palette token overrides extracted from Discord / BetterDiscord / Vencord CSS variables.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaletteOverrides {
	pub base: Option<Color32>,
	pub sidebar: Option<Color32>,
	pub chat: Option<Color32>,
	pub raised: Option<Color32>,
	pub hover: Option<Color32>,
	pub selected: Option<Color32>,
	pub border: Option<Color32>,
	pub text_strong: Option<Color32>,
	pub text: Option<Color32>,
	pub muted: Option<Color32>,
	pub link: Option<Color32>,
	pub accent: Option<Color32>,
	pub accent_text: Option<Color32>,
	pub positive: Option<Color32>,
	pub warning: Option<Color32>,
	pub danger: Option<Color32>,
	pub mention_bg: Option<Color32>,
	pub mention_text: Option<Color32>,
}

impl PaletteOverrides {
	pub fn is_empty(&self) -> bool {
		self.base.is_none()
			&& self.sidebar.is_none()
			&& self.chat.is_none()
			&& self.raised.is_none()
			&& self.hover.is_none()
			&& self.selected.is_none()
			&& self.border.is_none()
			&& self.text_strong.is_none()
			&& self.text.is_none()
			&& self.muted.is_none()
			&& self.link.is_none()
			&& self.accent.is_none()
			&& self.accent_text.is_none()
			&& self.positive.is_none()
			&& self.warning.is_none()
			&& self.danger.is_none()
			&& self.mention_bg.is_none()
			&& self.mention_text.is_none()
	}

	fn merge(&mut self, other: PaletteOverrides) {
		if other.base.is_some() {
			self.base = other.base;
		}
		if other.sidebar.is_some() {
			self.sidebar = other.sidebar;
		}
		if other.chat.is_some() {
			self.chat = other.chat;
		}
		if other.raised.is_some() {
			self.raised = other.raised;
		}
		if other.hover.is_some() {
			self.hover = other.hover;
		}
		if other.selected.is_some() {
			self.selected = other.selected;
		}
		if other.border.is_some() {
			self.border = other.border;
		}
		if other.text_strong.is_some() {
			self.text_strong = other.text_strong;
		}
		if other.text.is_some() {
			self.text = other.text;
		}
		if other.muted.is_some() {
			self.muted = other.muted;
		}
		if other.link.is_some() {
			self.link = other.link;
		}
		if other.accent.is_some() {
			self.accent = other.accent;
		}
		if other.accent_text.is_some() {
			self.accent_text = other.accent_text;
		}
		if other.positive.is_some() {
			self.positive = other.positive;
		}
		if other.warning.is_some() {
			self.warning = other.warning;
		}
		if other.danger.is_some() {
			self.danger = other.danger;
		}
		if other.mention_bg.is_some() {
			self.mention_bg = other.mention_bg;
		}
		if other.mention_text.is_some() {
			self.mention_text = other.mention_text;
		}
	}
}

/// Compiled, immutable CSS theme overlay ready to apply atomically to MashCord's palette,
/// `ThemeStyle` metrics, and isolated UI surfaces.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CssThemeOverlay {
	pub shared: PaletteOverrides,
	pub dark: PaletteOverrides,
	pub light: PaletteOverrides,
	pub style: ThemeStyle,
	pub surfaces_shared: BTreeMap<SurfaceKind, SurfaceOverride>,
	pub surfaces_dark: BTreeMap<SurfaceKind, SurfaceOverride>,
	pub surfaces_light: BTreeMap<SurfaceKind, SurfaceOverride>,
	pub variable_count: usize,
	pub rule_count: usize,
}

impl CssThemeOverlay {
	pub fn is_empty(&self) -> bool {
		self.shared.is_empty()
			&& self.dark.is_empty()
			&& self.light.is_empty()
			&& self.style == ThemeStyle::default()
			&& self.surfaces_shared.is_empty()
			&& self.surfaces_dark.is_empty()
			&& self.surfaces_light.is_empty()
	}

	/// Effective palette overrides for dark or light mode (`mode` overrides `shared`).
	pub fn effective_palette_overrides(&self, dark: bool) -> PaletteOverrides {
		let mut out = self.shared;
		out.merge(if dark { self.dark } else { self.light });
		out
	}

	/// Whether this overlay overrides the accent color in the given mode.
	pub fn sets_accent(&self, dark: bool) -> bool {
		self.effective_palette_overrides(dark).accent.is_some()
	}

	/// Apply palette overrides for dark or light mode onto `palette`.
	pub fn apply_to_palette(&self, palette: &mut Palette, dark: bool) {
		let overrides = self.effective_palette_overrides(dark);
		if overrides.is_empty() {
			return;
		}
		if let Some(c) = overrides.base {
			palette.base = c;
		}
		if let Some(c) = overrides.sidebar {
			palette.sidebar = c;
		}
		if let Some(c) = overrides.chat {
			palette.chat = c;
		}
		if let Some(c) = overrides.raised {
			palette.raised = c;
		}
		if let Some(c) = overrides.hover {
			palette.hover = c;
		}
		if let Some(c) = overrides.selected {
			palette.selected = c;
		}
		if let Some(c) = overrides.border {
			palette.border = c;
		}
		if let Some(c) = overrides.text_strong {
			palette.text_strong = c;
		}
		if let Some(c) = overrides.text {
			palette.text = c;
		}
		if let Some(c) = overrides.muted {
			palette.muted = c;
		}
		if let Some(c) = overrides.link {
			palette.link = c;
		}
		if let Some(c) = overrides.accent {
			palette.accent = c;
		}
		if let Some(c) = overrides.accent_text {
			palette.accent_text = c;
		}
		if let Some(c) = overrides.positive {
			palette.positive = c;
		}
		if let Some(c) = overrides.warning {
			palette.warning = c;
		}
		if let Some(c) = overrides.danger {
			palette.danger = c;
		}
		if let Some(c) = overrides.mention_bg {
			palette.mention_bg = c;
		}
		if let Some(c) = overrides.mention_text {
			palette.mention_text = c;
		}

		palette.canvas = palette.chat;
		palette.surface = palette.sidebar;

		if overrides.accent.is_some() {
			let surface = palette
				.backdrop
				.map_or(palette.chat.to_opaque(), |[top, bottom]| {
					design::mix(top, bottom, 0.5).to_opaque()
				})
				.blend(palette.chat);
			let accent = surface.blend(palette.accent);
			if overrides.accent_text.is_none() {
				palette.accent_text = design::contrast_text(accent);
			}
			if overrides.mention_bg.is_none() {
				palette.mention_bg = palette.accent.gamma_multiply(76.0 / 255.0);
			}
			if overrides.mention_text.is_none() {
				palette.mention_text = design::readable_tint(accent, surface);
			}
		}
	}

	/// Layer CSS typography, radius, spacing, and window opacity metrics onto `style`.
	pub fn apply_to_style(&self, style: &mut ThemeStyle) {
		let s = self.style;
		if s.transparency_blur.is_some() {
			style.transparency_blur = s.transparency_blur;
		}
		if s.transparency.is_some() {
			style.transparency = s.transparency;
		}
		if s.blur.is_some() {
			style.blur = s.blur;
		}
		if s.body_size.is_some() {
			style.body_size = s.body_size;
		}
		if s.heading_size.is_some() {
			style.heading_size = s.heading_size;
		}
		if s.button_size.is_some() {
			style.button_size = s.button_size;
		}
		if s.icon_size.is_some() {
			style.icon_size = s.icon_size;
		}
		if s.small_size.is_some() {
			style.small_size = s.small_size;
		}
		if s.monospace_size.is_some() {
			style.monospace_size = s.monospace_size;
		}
		if s.item_spacing.is_some() {
			style.item_spacing = s.item_spacing;
		}
		if s.button_padding.is_some() {
			style.button_padding = s.button_padding;
		}
		if s.control_height.is_some() {
			style.control_height = s.control_height;
		}
		if s.widget_radius.is_some() {
			style.widget_radius = s.widget_radius;
		}
		if s.window_radius.is_some() {
			style.window_radius = s.window_radius;
		}
		if s.menu_radius.is_some() {
			style.menu_radius = s.menu_radius;
		}
	}

	/// Effective surface override for `surface` in dark or light mode.
	pub fn surface_override(&self, surface: SurfaceKind, dark: bool) -> Option<SurfaceOverride> {
		let mut out = self
			.surfaces_shared
			.get(&surface)
			.copied()
			.unwrap_or_default();
		let mode_map = if dark {
			&self.surfaces_dark
		} else {
			&self.surfaces_light
		};
		if let Some(mode_ov) = mode_map.get(&surface) {
			out.merge(*mode_ov);
		}
		(!out.is_empty()).then_some(out)
	}

	/// Layer `other` on top of `self` (e.g. inline Custom CSS overriding a `.theme.css` file).
	pub fn merge(&mut self, other: &Self) {
		self.shared.merge(other.shared);
		self.dark.merge(other.dark);
		self.light.merge(other.light);
		other.apply_to_style(&mut self.style);
		for (surface, ov) in &other.surfaces_shared {
			self.surfaces_shared.entry(*surface).or_default().merge(*ov);
		}
		for (surface, ov) in &other.surfaces_dark {
			self.surfaces_dark.entry(*surface).or_default().merge(*ov);
		}
		for (surface, ov) in &other.surfaces_light {
			self.surfaces_light.entry(*surface).or_default().merge(*ov);
		}
		self.variable_count = self.variable_count.saturating_add(other.variable_count);
		self.rule_count = self.rule_count.saturating_add(other.rule_count);
	}
}

/// Parsed `.theme.css` bundle including header metadata, compiled overlay, and non-fatal diagnostics.
#[derive(Clone, Debug, Default)]
pub struct CssThemeBundle {
	pub metadata: CssThemeMetadata,
	pub overlay: CssThemeOverlay,
	pub diagnostics: Vec<CssDiagnostic>,
	pub source_path: Option<PathBuf>,
	pub imported_files: Vec<PathBuf>,
}

// ---------------------------------------------------------------------------
// Process-wide active CSS state
// ---------------------------------------------------------------------------

static ACTIVE_CSS: RwLock<Option<Arc<CssThemeOverlay>>> = RwLock::new(None);
static ACTIVE_CSS_PRESENT: AtomicBool = AtomicBool::new(false);
static ACTIVE_CSS_REVISION: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
pub(crate) static TEST_ACTIVE_CSS_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Monotonic revision incremented on every active CSS overlay change, for palette cache keying.
pub(crate) fn active_css_revision() -> u64 {
	ACTIVE_CSS_REVISION.load(Ordering::Acquire)
}

/// Install or clear the process-wide active CSS overlay atomically.
pub fn set_active_css(overlay: Option<Arc<CssThemeOverlay>>) {
	let mut guard = ACTIVE_CSS
		.write()
		.unwrap_or_else(|poisoned| poisoned.into_inner());
	let next = overlay.filter(|o| !o.is_empty());
	let present = next.is_some();
	*guard = next;
	ACTIVE_CSS_PRESENT.store(present, Ordering::Release);
	ACTIVE_CSS_REVISION.fetch_add(1, Ordering::Release);
}

/// Parse raw CSS text, install its compiled overlay process-wide, and return the bundle.
pub fn set_active_css_source(css: &str) -> CssThemeBundle {
	let bundle = parse_css_theme(css);
	if bundle.overlay.is_empty() {
		clear_active_css();
	} else {
		set_active_css(Some(Arc::new(bundle.overlay.clone())));
	}
	bundle
}

/// Return a snapshot of the currently active CSS overlay, if any.
pub fn active_css_overlay() -> Option<Arc<CssThemeOverlay>> {
	if !ACTIVE_CSS_PRESENT.load(Ordering::Acquire) {
		return None;
	}
	ACTIVE_CSS
		.read()
		.unwrap_or_else(|poisoned| poisoned.into_inner())
		.clone()
}

/// Clear the process-wide active CSS overlay (e.g. emergency reset `Ctrl+Shift+F12`).
pub fn clear_active_css() {
	set_active_css(None);
}

/// Apply an explicit [`CssThemeOverlay`] onto `palette`.
pub fn apply_overlay_to_palette(overlay: &CssThemeOverlay, palette: &mut Palette, dark: bool) {
	overlay.apply_to_palette(palette, dark);
}

/// Apply an explicit [`CssThemeOverlay`]'s metrics onto `style`.
pub fn apply_overlay_to_style(overlay: &CssThemeOverlay, style: &mut ThemeStyle) {
	overlay.apply_to_style(style);
}

/// Apply the currently active process-wide CSS overlay onto `palette`.
pub fn apply_active_overlay(palette: &mut Palette, dark: bool) {
	if let Some(overlay) = active_css_overlay() {
		overlay.apply_to_palette(palette, dark);
	}
}

/// Apply the currently active process-wide CSS overlay's metrics onto `style`.
pub fn apply_active_style(style: &mut ThemeStyle) {
	if let Some(overlay) = active_css_overlay() {
		overlay.apply_to_style(style);
	}
}

/// Query the currently active process-wide CSS overlay for a per-surface override.
pub fn surface_override(surface: SurfaceKind, dark: bool) -> Option<SurfaceOverride> {
	active_css_overlay().and_then(|overlay| overlay.surface_override(surface, dark))
}

/// Whether the active CSS overlay explicitly sets an accent color for `dark` mode.
pub(crate) fn active_sets_accent(dark: bool) -> bool {
	active_css_overlay().is_some_and(|overlay| overlay.sets_accent(dark))
}

/// Export a MashCord [`Palette`] as a ready-to-edit `.theme.css` stylesheet using
/// standard Discord / BetterDiscord / Vencord custom properties.
pub fn export_palette_as_css_variables(palette: &Palette, dark: bool) -> String {
	let mode_selector = if dark { ".theme-dark" } else { ".theme-light" };
	let mode_label = if dark { "Dark" } else { "Light" };
	let fmt = format_css_color;
	format!(
		concat!(
			"/**\n",
			" * @name MashCord Exported Theme ({mode_label})\n",
			" * @author MashCord\n",
			" * @version 1.0.0\n",
			" * @description Exported native palette tokens for MashCord Custom CSS.\n",
			" */\n\n",
			":root, {mode_selector} {{\n",
			"  /* Surfaces */\n",
			"  --background-primary: {chat};\n",
			"  --background-secondary: {sidebar};\n",
			"  --background-tertiary: {base};\n",
			"  --background-floating: {raised};\n",
			"  --channeltextarea-background: {raised};\n",
			"  --background-modifier-hover: {hover};\n",
			"  --background-modifier-selected: {selected};\n",
			"  --border-subtle: {border};\n\n",
			"  /* Text & Links */\n",
			"  --header-primary: {text_strong};\n",
			"  --text-normal: {text};\n",
			"  --text-muted: {muted};\n",
			"  --text-link: {link};\n\n",
			"  /* Brand & Semantics */\n",
			"  --brand-experiment: {accent};\n",
			"  --brand-experiment-text: {accent_text};\n",
			"  --status-positive: {positive};\n",
			"  --status-warning: {warning};\n",
			"  --status-danger: {danger};\n",
			"  --mention-background: {mention_bg};\n",
			"  --mention-foreground: {mention_text};\n",
			"}}\n"
		),
		mode_label = mode_label,
		mode_selector = mode_selector,
		chat = fmt(palette.chat),
		sidebar = fmt(palette.sidebar),
		base = fmt(palette.base),
		raised = fmt(palette.raised),
		hover = fmt(palette.hover),
		selected = fmt(palette.selected),
		border = fmt(palette.border),
		text_strong = fmt(palette.text_strong),
		text = fmt(palette.text),
		muted = fmt(palette.muted),
		link = fmt(palette.link),
		accent = fmt(palette.accent),
		accent_text = fmt(palette.accent_text),
		positive = fmt(palette.positive),
		warning = fmt(palette.warning),
		danger = fmt(palette.danger),
		mention_bg = fmt(palette.mention_bg),
		mention_text = fmt(palette.mention_text),
	)
}

fn format_css_color(color: Color32) -> String {
	let [r, g, b, a] = color.to_srgba_unmultiplied();
	if a == 255 {
		format!("#{r:02x}{g:02x}{b:02x}")
	} else {
		let alpha = f32::from(a) / 255.0;
		let formatted = format!("{alpha:.3}");
		let trimmed = formatted.trim_end_matches('0').trim_end_matches('.');
		format!("rgba({r}, {g}, {b}, {trimmed})")
	}
}

// ---------------------------------------------------------------------------
// Hot-Reload File Loader & Watcher
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct FileStamp {
	modified: Option<SystemTime>,
	len: u64,
}

impl FileStamp {
	fn read(path: &Path) -> Option<Self> {
		let meta = fs::metadata(path).ok()?;
		Some(Self {
			modified: meta.modified().ok(),
			len: meta.len(),
		})
	}
}

/// Bounded polling file watcher for `.theme.css` hot-reload without blocking UI rendering.
#[derive(Debug)]
pub struct CssThemeWatcher {
	themes_root: PathBuf,
	active_file: Option<PathBuf>,
	watched_stamps: Vec<(PathBuf, Option<FileStamp>)>,
	poll_interval: Duration,
	last_poll: Option<Instant>,
}

impl CssThemeWatcher {
	pub fn new(themes_root: PathBuf) -> Self {
		Self {
			themes_root,
			active_file: None,
			watched_stamps: Vec::new(),
			poll_interval: DEFAULT_WATCH_INTERVAL,
			last_poll: None,
		}
	}

	pub fn with_interval(mut self, interval: Duration) -> Self {
		self.poll_interval = interval;
		self
	}

	pub fn themes_root(&self) -> &Path {
		&self.themes_root
	}

	pub fn active_file(&self) -> Option<&Path> {
		self.active_file.as_deref()
	}

	/// Select an active `.theme.css` file under `themes_root` and load it immediately.
	pub fn set_active_file(&mut self, path: Option<PathBuf>) -> Option<CssThemeBundle> {
		self.last_poll = None;
		self.watched_stamps.clear();
		let Some(path) = path else {
			self.active_file = None;
			return None;
		};
		let resolved = if path.is_absolute() {
			path
		} else {
			self.themes_root.join(path)
		};
		self.active_file = Some(resolved.clone());
		match load_css_theme_file(&resolved, &self.themes_root) {
			Ok(bundle) => {
				self.record_stamps(&resolved, &bundle.imported_files);
				Some(bundle)
			}
			Err(err) => {
				self.record_stamps(&resolved, &[]);
				Some(CssThemeBundle {
					source_path: Some(resolved),
					diagnostics: vec![CssDiagnostic {
						line: 1,
						message: format!("Failed to load theme file: {err}"),
						severity: DiagnosticSeverity::Error,
					}],
					..CssThemeBundle::default()
				})
			}
		}
	}

	/// Poll filesystem metadata (mtime + size) when `poll_interval` has elapsed and reload
	/// the active `.theme.css` bundle if the root file or any local `@import` changed.
	pub fn poll_if_changed(&mut self, now: Instant) -> Option<CssThemeBundle> {
		let active = self.active_file.as_ref()?.clone();
		if let Some(last) = self.last_poll
			&& now.saturating_duration_since(last) < self.poll_interval
		{
			return None;
		}
		self.last_poll = Some(now);

		let changed = self.watched_stamps.is_empty()
			|| self
				.watched_stamps
				.iter()
				.any(|(path, previous)| FileStamp::read(path) != *previous);
		if !changed {
			return None;
		}

		match load_css_theme_file(&active, &self.themes_root) {
			Ok(bundle) => {
				self.record_stamps(&active, &bundle.imported_files);
				Some(bundle)
			}
			Err(err) => {
				self.record_stamps(&active, &[]);
				Some(CssThemeBundle {
					source_path: Some(active),
					diagnostics: vec![CssDiagnostic {
						line: 1,
						message: format!("Failed to reload theme file: {err}"),
						severity: DiagnosticSeverity::Error,
					}],
					..CssThemeBundle::default()
				})
			}
		}
	}

	/// Bounded scan of `themes_root` for `.theme.css` and `.css` files, sorted by name.
	pub fn discover_themes(&self) -> Vec<PathBuf> {
		let Ok(entries) = fs::read_dir(&self.themes_root) else {
			return Vec::new();
		};
		let mut found = Vec::new();
		for entry in entries.flatten() {
			if found.len() >= MAX_DISCOVERED_THEMES {
				break;
			}
			let path = entry.path();
			if !path.is_file() {
				continue;
			}
			let is_css = path
				.file_name()
				.and_then(|name| name.to_str())
				.is_some_and(|name| {
					let lower = name.to_ascii_lowercase();
					lower.ends_with(".theme.css") || lower.ends_with(".css")
				});
			if is_css {
				found.push(path);
			}
		}
		found.sort();
		found
	}

	fn record_stamps(&mut self, root: &Path, imports: &[PathBuf]) {
		self.watched_stamps.clear();
		self.watched_stamps
			.push((root.to_path_buf(), FileStamp::read(root)));
		for imported in imports.iter().take(MAX_IMPORT_COUNT) {
			self.watched_stamps
				.push((imported.clone(), FileStamp::read(imported)));
		}
	}
}

/// Read only the bounded leading JSDoc metadata header (at most 8 KiB) of a `.theme.css` file
/// inside `themes_root`, without parsing the entire stylesheet.
pub fn read_theme_header_metadata(path: &Path, themes_root: &Path) -> CssThemeMetadata {
	const MAX_HEADER_BYTES: usize = 8 * 1024;
	let Ok(canonical_root) = fs::canonicalize(themes_root) else {
		return CssThemeMetadata::default();
	};
	let candidate = if path.is_absolute() {
		path.to_path_buf()
	} else {
		canonical_root.join(path)
	};
	let Ok(canonical_file) = fs::canonicalize(&candidate) else {
		return CssThemeMetadata::default();
	};
	if !canonical_file.starts_with(&canonical_root) {
		return CssThemeMetadata::default();
	}
	let Ok(file) = fs::File::open(&canonical_file) else {
		return CssThemeMetadata::default();
	};
	let mut buf = Vec::new();
	if file
		.take(MAX_HEADER_BYTES as u64)
		.read_to_end(&mut buf)
		.is_err()
	{
		return CssThemeMetadata::default();
	}
	let text = String::from_utf8_lossy(&buf);
	parse_metadata(&text)
}

/// Load a `.theme.css` file from disk, restricting reads and local `@import` resolution
/// strictly to `themes_root`.
pub fn load_css_theme_file(
	path: &Path,
	themes_root: &Path,
) -> Result<CssThemeBundle, std::io::Error> {
	let canonical_root = fs::canonicalize(themes_root)?;
	let candidate = if path.is_absolute() {
		path.to_path_buf()
	} else {
		canonical_root.join(path)
	};
	let canonical_file = fs::canonicalize(&candidate)?;
	if !canonical_file.starts_with(&canonical_root) {
		return Err(std::io::Error::new(
			std::io::ErrorKind::PermissionDenied,
			"theme path escapes configured themes directory",
		));
	}

	let mut diagnostics = Vec::new();
	let mut total_bytes = 0usize;
	let Some(root_source) =
		read_bounded_css(&canonical_file, &mut total_bytes, &mut diagnostics, 1)?
	else {
		return Ok(CssThemeBundle {
			source_path: Some(canonical_file),
			diagnostics,
			..CssThemeBundle::default()
		});
	};

	let metadata = parse_metadata(&root_source);
	let mut import_count = 0usize;
	let mut imported_files = Vec::new();
	let mut active_stack = vec![canonical_file.clone()];
	let expanded = expand_imports(
		&root_source,
		canonical_file.parent().unwrap_or(&canonical_root),
		&canonical_root,
		0,
		&mut import_count,
		&mut total_bytes,
		&mut active_stack,
		&mut imported_files,
		&mut diagnostics,
	);

	let mut bundle = parse_css_internal(&expanded, Some(metadata), diagnostics);
	bundle.source_path = Some(canonical_file);
	bundle.imported_files = imported_files;
	Ok(bundle)
}

fn read_bounded_css(
	path: &Path,
	total_bytes: &mut usize,
	diagnostics: &mut Vec<CssDiagnostic>,
	line: usize,
) -> Result<Option<String>, std::io::Error> {
	let remaining = MAX_CSS_BYTES.saturating_sub(*total_bytes);
	if remaining == 0 {
		push_diag(
			diagnostics,
			line,
			DiagnosticSeverity::Warning,
			format!("Stylesheet size limit ({MAX_CSS_BYTES} bytes) reached; skipping file"),
		);
		return Ok(None);
	}
	let file = fs::File::open(path)?;
	let mut buf = Vec::new();
	file.take((remaining + 1) as u64).read_to_end(&mut buf)?;
	if buf.len() > remaining {
		buf.truncate(remaining);
		// Ensure truncation lands on a valid UTF-8 boundary.
		while !buf.is_empty() && std::str::from_utf8(&buf).is_err() {
			buf.pop();
		}
		push_diag(
			diagnostics,
			line,
			DiagnosticSeverity::Warning,
			format!(
				"Stylesheet exceeded maximum size ({MAX_CSS_BYTES} bytes) and was truncated safely"
			),
		);
	}
	*total_bytes += buf.len();
	match String::from_utf8(buf) {
		Ok(text) => Ok(Some(text)),
		Err(_) => {
			push_diag(
				diagnostics,
				line,
				DiagnosticSeverity::Error,
				"Theme file is not valid UTF-8",
			);
			Ok(None)
		}
	}
}

#[allow(clippy::too_many_arguments)]
fn expand_imports(
	source: &str,
	current_dir: &Path,
	canonical_root: &Path,
	depth: usize,
	import_count: &mut usize,
	total_bytes: &mut usize,
	active_stack: &mut Vec<PathBuf>,
	imported_files: &mut Vec<PathBuf>,
	diagnostics: &mut Vec<CssDiagnostic>,
) -> String {
	let stripped = strip_comments(source, diagnostics);
	let bytes = stripped.as_bytes();
	let mut out = String::with_capacity(stripped.len());
	let mut i = 0usize;
	let mut line = 1usize;
	let mut brace_depth = 0usize;

	while i < bytes.len() {
		let b = bytes[i];
		if b == b'\n' {
			line += 1;
			out.push('\n');
			i += 1;
			continue;
		}
		if b == b'"' || b == b'\'' {
			let end = scan_string(&stripped, i, &mut line);
			out.push_str(&stripped[i..end]);
			i = end;
			continue;
		}
		if b == b'{' {
			brace_depth += 1;
			out.push('{');
			i += 1;
			continue;
		}
		if b == b'}' {
			brace_depth = brace_depth.saturating_sub(1);
			out.push('}');
			i += 1;
			continue;
		}
		if brace_depth == 0
			&& b == b'@'
			&& bytes[i..]
				.get(..7)
				.is_some_and(|s| s.eq_ignore_ascii_case(b"@import"))
			&& bytes.get(i + 7).is_none_or(|next| !is_ident_char(*next))
		{
			let stmt_line = line;
			let end = scan_until_semicolon(&stripped, i + 7, &mut line);
			let stmt_body = stripped[i + 7..end].trim_end_matches(';').trim();
			if let Some(target) = extract_import_target(stmt_body) {
				if is_remote_import(&target) {
					push_diag(
						diagnostics,
						stmt_line,
						DiagnosticSeverity::Warning,
						format!(
							"Skipped remote @import \"{target}\": external network fetches are disabled"
						),
					);
				} else if depth >= MAX_IMPORT_DEPTH {
					push_diag(
						diagnostics,
						stmt_line,
						DiagnosticSeverity::Warning,
						format!(
							"Skipped @import \"{target}\": maximum recursion depth ({MAX_IMPORT_DEPTH}) exceeded"
						),
					);
				} else if *import_count >= MAX_IMPORT_COUNT {
					push_diag(
						diagnostics,
						stmt_line,
						DiagnosticSeverity::Warning,
						format!(
							"Skipped @import \"{target}\": maximum @import count ({MAX_IMPORT_COUNT}) exceeded"
						),
					);
				} else if !is_safe_relative_import(&target) {
					push_diag(
						diagnostics,
						stmt_line,
						DiagnosticSeverity::Error,
						format!(
							"Rejected unsafe @import path \"{target}\": path traversal and absolute paths are forbidden"
						),
					);
				} else {
					let candidate = current_dir.join(&target);
					match fs::canonicalize(&candidate) {
						Ok(canonical_target) if canonical_target.starts_with(canonical_root) => {
							if active_stack.contains(&canonical_target) {
								push_diag(
									diagnostics,
									stmt_line,
									DiagnosticSeverity::Warning,
									format!("Skipped circular @import \"{target}\""),
								);
							} else {
								*import_count += 1;
								match read_bounded_css(
									&canonical_target,
									total_bytes,
									diagnostics,
									stmt_line,
								) {
									Ok(Some(child_src)) => {
										if !imported_files.contains(&canonical_target) {
											imported_files.push(canonical_target.clone());
										}
										active_stack.push(canonical_target.clone());
										let child_dir =
											canonical_target.parent().unwrap_or(canonical_root);
										let child_expanded = expand_imports(
											&child_src,
											child_dir,
											canonical_root,
											depth + 1,
											import_count,
											total_bytes,
											active_stack,
											imported_files,
											diagnostics,
										);
										active_stack.pop();
										out.push_str(&child_expanded);
										out.push('\n');
									}
									Ok(None) => {}
									Err(err) => {
										push_diag(
											diagnostics,
											stmt_line,
											DiagnosticSeverity::Warning,
											format!("Failed to read @import \"{target}\": {err}"),
										);
									}
								}
							}
						}
						Ok(_) => {
							push_diag(
								diagnostics,
								stmt_line,
								DiagnosticSeverity::Error,
								format!(
									"Rejected @import \"{target}\": resolved path escapes themes directory"
								),
							);
						}
						Err(err) => {
							push_diag(
								diagnostics,
								stmt_line,
								DiagnosticSeverity::Warning,
								format!("Could not resolve @import \"{target}\": {err}"),
							);
						}
					}
				}
			} else {
				push_diag(
					diagnostics,
					stmt_line,
					DiagnosticSeverity::Warning,
					"Malformed @import statement",
				);
			}
			i = end;
			continue;
		}

		let ch = stripped[i..].chars().next().unwrap_or(' ');
		out.push(ch);
		i += ch.len_utf8();
	}

	out
}

fn is_remote_import(target: &str) -> bool {
	let lower = target.trim().to_ascii_lowercase();
	lower.starts_with("http://")
		|| lower.starts_with("https://")
		|| lower.starts_with("//")
		|| lower.starts_with("ftp://")
		|| lower.starts_with("data:")
		|| lower.starts_with("file:")
		|| lower.contains("://")
}

fn is_safe_relative_import(target: &str) -> bool {
	let target = target.trim();
	if target.is_empty() || target.contains('\0') || target.starts_with(['/', '\\']) {
		return false;
	}
	// Reject Windows drive-letter prefixes such as `C:\foo.css` even on Unix hosts.
	if target.len() >= 2
		&& target.as_bytes()[0].is_ascii_alphabetic()
		&& target.as_bytes()[1] == b':'
	{
		return false;
	}
	let path = Path::new(target);
	if path.is_absolute() {
		return false;
	}
	for comp in path.components() {
		match comp {
			Component::Normal(_) | Component::CurDir => {}
			Component::ParentDir | Component::RootDir | Component::Prefix(_) => return false,
		}
	}
	true
}

fn extract_import_target(body: &str) -> Option<String> {
	let trimmed = body.trim();
	if let Some(rest) = trimmed.strip_prefix('"') {
		let end = rest.find('"')?;
		return Some(rest[..end].trim().to_owned());
	}
	if let Some(rest) = trimmed.strip_prefix('\'') {
		let end = rest.find('\'')?;
		return Some(rest[..end].trim().to_owned());
	}
	if trimmed
		.as_bytes()
		.get(..4)
		.is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"url("))
	{
		let inner = &trimmed[4..];
		let close = inner.find(')')?;
		let raw = inner[..close].trim();
		let unquoted = raw
			.strip_prefix('"')
			.and_then(|s| s.strip_suffix('"'))
			.or_else(|| raw.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
			.unwrap_or(raw)
			.trim();
		if !unquoted.is_empty() {
			return Some(unquoted.to_owned());
		}
	}
	None
}

// ---------------------------------------------------------------------------
// Core CSS Parser
// ---------------------------------------------------------------------------

/// Parse a `.theme.css` or Custom CSS snippet into a bounded, layout-safe [`CssThemeBundle`].
pub fn parse_css_theme(css: &str) -> CssThemeBundle {
	let mut diagnostics = Vec::new();
	let bounded = if css.len() > MAX_CSS_BYTES {
		push_diag(
			&mut diagnostics,
			1,
			DiagnosticSeverity::Warning,
			format!(
				"Stylesheet exceeded maximum size ({MAX_CSS_BYTES} bytes) and was truncated safely"
			),
		);
		let mut end = MAX_CSS_BYTES;
		while end > 0 && !css.is_char_boundary(end) {
			end -= 1;
		}
		&css[..end]
	} else {
		css
	};

	let metadata = parse_metadata(bounded);
	let stripped = strip_comments(bounded, &mut diagnostics);
	parse_css_internal(&stripped, Some(metadata), diagnostics)
}

fn parse_metadata(raw: &str) -> CssThemeMetadata {
	let mut meta = CssThemeMetadata::default();
	let trimmed = raw.trim_start_matches('\u{feff}').trim_start();
	let Some(rest) = trimmed.strip_prefix("/**") else {
		return meta;
	};
	let Some(end) = rest.find("*/") else {
		return meta;
	};
	let block = &rest[..end];
	for line in block.lines() {
		let line = line.trim().trim_start_matches('*').trim();
		let Some(tagged) = line.strip_prefix('@') else {
			continue;
		};
		let mut parts = tagged.splitn(2, char::is_whitespace);
		let tag = parts.next().unwrap_or_default().trim().to_ascii_lowercase();
		let value = sanitize_metadata_value(parts.next().unwrap_or_default());
		if value.is_empty() {
			continue;
		}
		match tag.as_str() {
			"name" if meta.name.is_none() => meta.name = Some(value),
			"author" if meta.author.is_none() => meta.author = Some(value),
			"description" if meta.description.is_none() => meta.description = Some(value),
			"version" if meta.version.is_none() => meta.version = Some(value),
			"source" if meta.source.is_none() => meta.source = Some(value),
			"website" if meta.website.is_none() => meta.website = Some(value),
			_ => {}
		}
	}
	meta
}

fn sanitize_metadata_value(raw: &str) -> String {
	raw.chars()
		.filter(|ch| !ch.is_control())
		.take(MAX_METADATA_VALUE_CHARS)
		.collect::<String>()
		.trim()
		.to_owned()
}

fn strip_comments(raw: &str, diagnostics: &mut Vec<CssDiagnostic>) -> String {
	let src = raw.trim_start_matches('\u{feff}');
	let bytes = src.as_bytes();
	let mut out = String::with_capacity(src.len());
	let mut i = 0usize;
	let mut line = 1usize;

	while i < bytes.len() {
		let b = bytes[i];
		if b == b'"' || b == b'\'' {
			let end = scan_string(src, i, &mut line);
			out.push_str(&src[i..end]);
			i = end;
			continue;
		}
		if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
			let comment_line = line;
			i += 2;
			out.push(' ');
			let mut closed = false;
			while i < bytes.len() {
				if bytes[i] == b'\n' {
					line += 1;
					out.push('\n');
					i += 1;
				} else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
					i += 2;
					closed = true;
					break;
				} else {
					i += 1;
				}
			}
			if !closed {
				push_diag(
					diagnostics,
					comment_line,
					DiagnosticSeverity::Warning,
					"Unclosed CSS comment",
				);
			}
			continue;
		}
		if b == b'\n' {
			line += 1;
		}
		let ch = src[i..].chars().next().unwrap_or(' ');
		out.push(ch);
		i += ch.len_utf8();
	}
	out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ThemeScope {
	Shared,
	Dark,
	Light,
}

#[derive(Clone, Debug)]
struct PendingSurfaceDecl {
	surface: SurfaceKind,
	scope: ThemeScope,
	property: String,
	value: String,
	local_vars: Arc<BTreeMap<String, (String, usize)>>,
	line: usize,
}

struct ParseState {
	shared_vars: BTreeMap<String, (String, usize)>,
	dark_vars: BTreeMap<String, (String, usize)>,
	light_vars: BTreeMap<String, (String, usize)>,
	surface_decls: Vec<PendingSurfaceDecl>,
	rule_count: usize,
	total_var_inserts: usize,
	warned_rule_limit: bool,
	warned_var_limit: bool,
	warned_surface_decl_limit: bool,
	diagnostics: Vec<CssDiagnostic>,
}

impl ParseState {
	fn new(diagnostics: Vec<CssDiagnostic>) -> Self {
		Self {
			shared_vars: BTreeMap::new(),
			dark_vars: BTreeMap::new(),
			light_vars: BTreeMap::new(),
			surface_decls: Vec::new(),
			rule_count: 0,
			total_var_inserts: 0,
			warned_rule_limit: false,
			warned_var_limit: false,
			warned_surface_decl_limit: false,
			diagnostics,
		}
	}

	fn insert_var(&mut self, scope: ThemeScope, name: String, value: String, line: usize) {
		let map = match scope {
			ThemeScope::Shared => &mut self.shared_vars,
			ThemeScope::Dark => &mut self.dark_vars,
			ThemeScope::Light => &mut self.light_vars,
		};
		if !map.contains_key(&name) {
			if self.total_var_inserts >= MAX_CUSTOM_PROPERTIES {
				if !self.warned_var_limit {
					self.warned_var_limit = true;
					push_diag(
						&mut self.diagnostics,
						line,
						DiagnosticSeverity::Warning,
						format!(
							"Maximum custom property limit ({MAX_CUSTOM_PROPERTIES}) reached; remaining variables ignored"
						),
					);
				}
				return;
			}
			self.total_var_inserts += 1;
		}
		map.insert(name, (value, line));
	}
}

fn parse_css_internal(
	stripped_css: &str,
	metadata: Option<CssThemeMetadata>,
	diagnostics: Vec<CssDiagnostic>,
) -> CssThemeBundle {
	let mut state = ParseState::new(diagnostics);
	parse_items(stripped_css, 1, ThemeScope::Shared, 0, &mut state);

	let overlay = compile_overlay(&mut state);

	CssThemeBundle {
		metadata: metadata.unwrap_or_default(),
		overlay,
		diagnostics: state.diagnostics,
		source_path: None,
		imported_files: Vec::new(),
	}
}

fn parse_items(
	src: &str,
	start_line: usize,
	scope: ThemeScope,
	block_depth: usize,
	state: &mut ParseState,
) {
	if block_depth > MAX_BLOCK_DEPTH {
		push_diag(
			&mut state.diagnostics,
			start_line,
			DiagnosticSeverity::Warning,
			format!("Nested CSS block depth exceeded limit ({MAX_BLOCK_DEPTH})"),
		);
		return;
	}

	let bytes = src.as_bytes();
	let mut i = 0usize;
	let mut line = start_line;

	while i < bytes.len() {
		skip_ws(src, &mut i, &mut line);
		if i >= bytes.len() {
			break;
		}

		if bytes[i] == b'@' {
			let at_line = line;
			let name_start = i + 1;
			i += 1;
			while i < bytes.len() && is_ident_char(bytes[i]) {
				i += 1;
			}
			let at_name = src[name_start..i].to_ascii_lowercase();
			let prelude_start = i;
			let mut paren_depth = 0usize;
			while i < bytes.len() {
				match bytes[i] {
					b'\n' => {
						line += 1;
						i += 1;
					}
					b'"' | b'\'' => {
						i = scan_string(src, i, &mut line);
					}
					b'(' => {
						paren_depth += 1;
						i += 1;
					}
					b')' => {
						paren_depth = paren_depth.saturating_sub(1);
						i += 1;
					}
					b';' | b'{' if paren_depth == 0 => break,
					_ => i += 1,
				}
			}
			let prelude = src[prelude_start..i].trim();
			if i < bytes.len() && bytes[i] == b';' {
				if at_name == "import" {
					if let Some(target) = extract_import_target(prelude) {
						if is_remote_import(&target) {
							push_diag(
								&mut state.diagnostics,
								at_line,
								DiagnosticSeverity::Warning,
								format!(
									"Skipped remote @import \"{target}\": external network fetches are disabled"
								),
							);
						} else {
							push_diag(
								&mut state.diagnostics,
								at_line,
								DiagnosticSeverity::Warning,
								format!(
									"Skipped local @import \"{target}\": inline CSS has no theme directory context"
								),
							);
						}
					} else {
						push_diag(
							&mut state.diagnostics,
							at_line,
							DiagnosticSeverity::Warning,
							"Malformed @import statement",
						);
					}
				}
				i += 1;
				continue;
			}
			if i < bytes.len() && bytes[i] == b'{' {
				let body_line = line;
				let (body, next_i) = extract_brace_block(src, i, &mut line, &mut state.diagnostics);
				i = next_i;
				match at_name.as_str() {
					"media" => {
						let nested_scope = parse_media_scope(prelude, scope);
						parse_items(body, body_line, nested_scope, block_depth + 1, state);
					}
					"supports" | "layer" => {
						parse_items(body, body_line, scope, block_depth + 1, state);
					}
					_ => {
						// Safely skip @keyframes, @font-face, etc.
					}
				}
				continue;
			}
			continue;
		}

		if bytes[i] == b'}' {
			push_diag(
				&mut state.diagnostics,
				line,
				DiagnosticSeverity::Warning,
				"Unexpected closing brace '}'",
			);
			i += 1;
			continue;
		}

		let rule_line = line;
		let sel_start = i;
		let mut paren_depth = 0usize;
		let mut bracket_depth = 0usize;
		while i < bytes.len() {
			match bytes[i] {
				b'\n' => {
					line += 1;
					i += 1;
				}
				b'"' | b'\'' => {
					i = scan_string(src, i, &mut line);
				}
				b'(' => {
					paren_depth += 1;
					i += 1;
				}
				b')' => {
					paren_depth = paren_depth.saturating_sub(1);
					i += 1;
				}
				b'[' => {
					bracket_depth += 1;
					i += 1;
				}
				b']' => {
					bracket_depth = bracket_depth.saturating_sub(1);
					i += 1;
				}
				b'{' | b'}' if paren_depth == 0 && bracket_depth == 0 => break,
				_ => i += 1,
			}
		}

		let selector_text = src[sel_start..i].trim();
		if i >= bytes.len() || bytes[i] != b'{' {
			if !selector_text.is_empty() {
				push_diag(
					&mut state.diagnostics,
					rule_line,
					DiagnosticSeverity::Warning,
					"Malformed CSS rule: missing '{' block",
				);
			}
			if i < bytes.len() && bytes[i] == b'}' {
				i += 1;
			}
			continue;
		}

		let body_line = line;
		let (body, next_i) = extract_brace_block(src, i, &mut line, &mut state.diagnostics);
		i = next_i;

		if state.rule_count >= MAX_RULES {
			if !state.warned_rule_limit {
				state.warned_rule_limit = true;
				push_diag(
					&mut state.diagnostics,
					rule_line,
					DiagnosticSeverity::Warning,
					format!("Maximum rule limit ({MAX_RULES}) reached; remaining rules ignored"),
				);
			}
			continue;
		}
		state.rule_count += 1;

		let targets = parse_selector_list(selector_text, scope);
		let declarations = parse_declarations(body, body_line, &mut state.diagnostics);
		if declarations.is_empty() {
			continue;
		}

		// Collect custom properties defined locally in this rule so surface rules can
		// reference custom properties declared alongside surface styles.
		let mut rule_local_vars = BTreeMap::new();
		for (prop, val, decl_line) in &declarations {
			if prop.starts_with("--") {
				rule_local_vars.insert(prop.clone(), (val.clone(), *decl_line));
			}
		}
		let rule_local_vars = Arc::new(rule_local_vars);

		for target in targets {
			for (prop, val, decl_line) in &declarations {
				if prop.starts_with("--") {
					if target.surface.is_none() {
						state.insert_var(target.scope, prop.clone(), val.clone(), *decl_line);
					}
				} else if let Some(surface) = target.surface {
					if state.surface_decls.len() >= MAX_SURFACE_DECLS {
						if !state.warned_surface_decl_limit {
							state.warned_surface_decl_limit = true;
							push_diag(
								&mut state.diagnostics,
								*decl_line,
								DiagnosticSeverity::Warning,
								format!(
									"Maximum surface declaration limit ({MAX_SURFACE_DECLS}) reached; remaining surface overrides ignored"
								),
							);
						}
						continue;
					}
					state.surface_decls.push(PendingSurfaceDecl {
						surface,
						scope: target.scope,
						property: prop.clone(),
						value: val.clone(),
						local_vars: Arc::clone(&rule_local_vars),
						line: *decl_line,
					});
				}
			}
		}
	}
}

fn parse_media_scope(prelude: &str, fallback: ThemeScope) -> ThemeScope {
	let lower = prelude.to_ascii_lowercase();
	if let Some(idx) = lower.find("prefers-color-scheme") {
		let tail = &lower[idx + "prefers-color-scheme".len()..];
		if let Some(colon) = tail.find(':') {
			let value = tail[colon + 1..]
				.trim_start()
				.split(|c: char| c.is_whitespace() || c == ')')
				.next()
				.unwrap_or_default();
			if value == "dark" {
				return ThemeScope::Dark;
			}
			if value == "light" {
				return ThemeScope::Light;
			}
		}
	}
	fallback
}

#[derive(Clone, Copy, Debug)]
struct RuleTarget {
	scope: ThemeScope,
	surface: Option<SurfaceKind>,
}

fn parse_selector_list(selector_text: &str, inherited_scope: ThemeScope) -> Vec<RuleTarget> {
	let mut targets = Vec::new();
	for part in split_top_level(selector_text, ',') {
		let sel = part.trim();
		if sel.is_empty() {
			continue;
		}
		let lower = sel.to_ascii_lowercase();
		let scope = if contains_class_token(&lower, "theme-dark")
			|| lower.contains("data-theme=\"dark\"")
			|| lower.contains("data-theme='dark'")
			|| lower.contains("data-theme=dark")
		{
			ThemeScope::Dark
		} else if contains_class_token(&lower, "theme-light")
			|| lower.contains("data-theme=\"light\"")
			|| lower.contains("data-theme='light'")
			|| lower.contains("data-theme=light")
		{
			ThemeScope::Light
		} else {
			inherited_scope
		};

		let surface = detect_surface_selector(sel);
		targets.push(RuleTarget { scope, surface });
	}
	targets
}

fn detect_surface_selector(selector: &str) -> Option<SurfaceKind> {
	// 1. Explicit `[data-surface="..."]` attribute selector.
	let lower = selector.to_ascii_lowercase();
	if let Some(pos) = lower.find("data-surface") {
		let tail = &selector[pos + "data-surface".len()..];
		if let Some(eq) = tail.find('=') {
			let after_eq = tail[eq + 1..].trim_start();
			let value = if let Some(rest) = after_eq.strip_prefix('"') {
				rest.split('"').next().unwrap_or_default()
			} else if let Some(rest) = after_eq.strip_prefix('\'') {
				rest.split('\'').next().unwrap_or_default()
			} else {
				after_eq
					.split(|c: char| c == ']' || c.is_whitespace())
					.next()
					.unwrap_or_default()
			};
			if let Some(kind) = SurfaceKind::from_data_surface(value) {
				return Some(kind);
			}
		}
	}

	// 2. BetterDiscord / Vencord class aliases (matching exact class or Discord's
	//    hash-suffixed variants such as `.chatContent_f75fb0` or `.sidebar-1tnWFu`).
	const CLASS_ALIASES: &[(&str, SurfaceKind)] = &[
		("channeltextarea", SurfaceKind::Composer),
		("scrollablecontainer", SurfaceKind::Composer),
		("composer", SurfaceKind::Composer),
		("chatcontent", SurfaceKind::Chat),
		("messageswrapper", SurfaceKind::Chat),
		("chat", SurfaceKind::Chat),
		("sidebar", SurfaceKind::ChannelList),
		("privatechannels", SurfaceKind::ChannelList),
		("channel-list", SurfaceKind::ChannelList),
		("guilds", SurfaceKind::ServerRail),
		("server-rail", SurfaceKind::ServerRail),
		("members", SurfaceKind::MemberList),
		("memberswrap", SurfaceKind::MemberList),
		("member-list", SurfaceKind::MemberList),
		("titlebar", SurfaceKind::TitleBar),
		("title-bar", SurfaceKind::TitleBar),
		("modal", SurfaceKind::Modal),
		("popout", SurfaceKind::Modal),
	];

	for (alias, kind) in CLASS_ALIASES {
		if contains_discord_class(&lower, alias) {
			return Some(*kind);
		}
	}
	None
}

fn contains_class_token(lower_selector: &str, class_name: &str) -> bool {
	let needle = format!(".{class_name}");
	let mut search_from = 0usize;
	while let Some(rel) = lower_selector[search_from..].find(&needle) {
		let start = search_from + rel;
		let after = start + needle.len();
		let next_ok = lower_selector
			.as_bytes()
			.get(after)
			.is_none_or(|b| !is_ident_char(*b));
		if next_ok {
			return true;
		}
		search_from = after;
	}
	false
}

fn contains_discord_class(lower_selector: &str, prefix: &str) -> bool {
	let needle = format!(".{prefix}");
	let mut search_from = 0usize;
	while let Some(rel) = lower_selector[search_from..].find(&needle) {
		let start = search_from + rel;
		let after = start + needle.len();
		// Match `.foo`, `.foo_abc123`, `.foo-abc123`, or `.foo:hover` / `.foo `.
		let next_ok = lower_selector
			.as_bytes()
			.get(after)
			.is_none_or(|&b| b == b'_' || b == b'-' || !is_ident_char(b));
		if next_ok {
			return true;
		}
		search_from = after;
	}
	false
}

fn parse_declarations(
	body: &str,
	start_line: usize,
	diagnostics: &mut Vec<CssDiagnostic>,
) -> Vec<(String, String, usize)> {
	let mut out = Vec::new();
	let bytes = body.as_bytes();
	let mut i = 0usize;
	let mut line = start_line;

	while i < bytes.len() {
		skip_ws(body, &mut i, &mut line);
		if i >= bytes.len() {
			break;
		}
		if bytes[i] == b';' {
			i += 1;
			continue;
		}
		let decl_line = line;
		let seg_start = i;
		let mut paren_depth = 0usize;
		let mut nested_block = false;
		while i < bytes.len() {
			match bytes[i] {
				b'\n' => {
					line += 1;
					i += 1;
				}
				b'"' | b'\'' => {
					i = scan_string(body, i, &mut line);
				}
				b'(' => {
					paren_depth += 1;
					i += 1;
				}
				b')' => {
					paren_depth = paren_depth.saturating_sub(1);
					i += 1;
				}
				b'{' if paren_depth == 0 => {
					// Skip nested rule block cleanly without aborting parent declarations.
					let (_, next_i) = extract_brace_block(body, i, &mut line, diagnostics);
					i = next_i;
					nested_block = true;
					break;
				}
				b';' if paren_depth == 0 => break,
				_ => i += 1,
			}
		}
		if nested_block {
			continue;
		}
		let segment = body[seg_start..i].trim();
		if i < bytes.len() && bytes[i] == b';' {
			i += 1;
		}
		if segment.is_empty() {
			continue;
		}
		let Some((raw_prop, raw_val)) = segment.split_once(':') else {
			push_diag(
				diagnostics,
				decl_line,
				DiagnosticSeverity::Warning,
				format!("Malformed CSS declaration: missing ':' near \"{segment}\""),
			);
			continue;
		};
		let prop = raw_prop.trim().to_ascii_lowercase();
		let val = strip_important(raw_val.trim()).to_owned();
		if prop.is_empty() || val.is_empty() {
			push_diag(
				diagnostics,
				decl_line,
				DiagnosticSeverity::Warning,
				"Empty CSS property or value",
			);
			continue;
		}
		out.push((prop, val, decl_line));
	}
	out
}

fn strip_important(raw: &str) -> &str {
	let trimmed = raw.trim();
	let bytes = trimmed.as_bytes();
	if let Some(bang) = bytes.iter().rposition(|&b| b == b'!') {
		let after = trimmed[bang + 1..].trim();
		if after.eq_ignore_ascii_case("important") {
			return trimmed[..bang].trim();
		}
	}
	trimmed
}

// ---------------------------------------------------------------------------
// Compilation: var() Resolution, Discord Variable Dictionary & Metric Clamping
// ---------------------------------------------------------------------------

fn compile_overlay(state: &mut ParseState) -> CssThemeOverlay {
	let shared_vars = state.shared_vars.clone();
	let dark_vars = state.dark_vars.clone();
	let light_vars = state.light_vars.clone();

	let shared_resolved = resolve_var_table(&shared_vars, &BTreeMap::new(), &mut state.diagnostics);
	let dark_resolved = resolve_var_table(&dark_vars, &shared_vars, &mut state.diagnostics);
	let light_resolved = resolve_var_table(&light_vars, &shared_vars, &mut state.diagnostics);

	// Also re-resolve shared variables against mode-specific variables so that
	// `:root { --background-primary: var(--bg); } .theme-light { --bg: #fff; }` works!
	let shared_for_dark =
		resolve_shared_with_mode(&shared_vars, &dark_vars, &mut state.diagnostics);
	let shared_for_light =
		resolve_shared_with_mode(&shared_vars, &light_vars, &mut state.diagnostics);

	let shared_palette = map_palette_overrides(&shared_resolved);
	let mut dark_palette = map_palette_overrides(&shared_for_dark);
	dark_palette.merge(map_palette_overrides(&dark_resolved));
	let mut light_palette = map_palette_overrides(&shared_for_light);
	light_palette.merge(map_palette_overrides(&light_resolved));

	// Keep `shared` minimal when dark/light match, while exposing `dark`/`light` accurately:
	// `dark` and `light` only need to hold overrides that differ from `shared` or were set in mode scope.
	let dark_only = diff_palette_overrides(shared_palette, dark_palette);
	let light_only = diff_palette_overrides(shared_palette, light_palette);

	// Build layout-safe ThemeStyle metrics (shared first, then dark/light fallback if set there).
	let mut style = ThemeStyle::default();
	apply_vars_to_style(&shared_resolved, &mut style);
	apply_vars_to_style(&dark_resolved, &mut style);
	apply_vars_to_style(&light_resolved, &mut style);

	// Implicit surface overrides from specific Discord surface variables (can be overridden by explicit surface rules).
	let mut surfaces_shared = BTreeMap::new();
	let mut surfaces_dark = BTreeMap::new();
	let mut surfaces_light = BTreeMap::new();

	apply_implicit_surface_vars(&shared_resolved, &mut surfaces_shared);
	apply_implicit_surface_vars(&dark_resolved, &mut surfaces_dark);
	apply_implicit_surface_vars(&light_resolved, &mut surfaces_light);

	// Explicit per-surface rules (`[data-surface="..."]`, `.chatContent`, `.channelTextArea`, etc.).
	let surface_decls = std::mem::take(&mut state.surface_decls);
	for decl in surface_decls {
		match decl.scope {
			ThemeScope::Shared => {
				// Resolve with shared+local first; if dark or light overrides a referenced var,
				// reflect that in dark/light surface maps too.
				let val_shared = resolve_var_expr(
					&decl.value,
					&decl.local_vars,
					&shared_vars,
					&BTreeMap::new(),
					decl.line,
					&mut state.diagnostics,
				);
				apply_surface_decl(
					&mut surfaces_shared,
					decl.surface,
					&decl.property,
					&val_shared,
					decl.line,
					&mut state.diagnostics,
				);
				if contains_var_fn(&decl.value) {
					let val_dark = resolve_var_expr(
						&decl.value,
						&decl.local_vars,
						&dark_vars,
						&shared_vars,
						decl.line,
						&mut state.diagnostics,
					);
					if val_dark != val_shared {
						apply_surface_decl(
							&mut surfaces_dark,
							decl.surface,
							&decl.property,
							&val_dark,
							decl.line,
							&mut state.diagnostics,
						);
					}
					let val_light = resolve_var_expr(
						&decl.value,
						&decl.local_vars,
						&light_vars,
						&shared_vars,
						decl.line,
						&mut state.diagnostics,
					);
					if val_light != val_shared {
						apply_surface_decl(
							&mut surfaces_light,
							decl.surface,
							&decl.property,
							&val_light,
							decl.line,
							&mut state.diagnostics,
						);
					}
				}
			}
			ThemeScope::Dark => {
				let resolved = resolve_var_expr(
					&decl.value,
					&decl.local_vars,
					&dark_vars,
					&shared_vars,
					decl.line,
					&mut state.diagnostics,
				);
				apply_surface_decl(
					&mut surfaces_dark,
					decl.surface,
					&decl.property,
					&resolved,
					decl.line,
					&mut state.diagnostics,
				);
			}
			ThemeScope::Light => {
				let resolved = resolve_var_expr(
					&decl.value,
					&decl.local_vars,
					&light_vars,
					&shared_vars,
					decl.line,
					&mut state.diagnostics,
				);
				apply_surface_decl(
					&mut surfaces_light,
					decl.surface,
					&decl.property,
					&resolved,
					decl.line,
					&mut state.diagnostics,
				);
			}
		}
	}

	CssThemeOverlay {
		shared: shared_palette,
		dark: dark_only,
		light: light_only,
		style,
		surfaces_shared,
		surfaces_dark,
		surfaces_light,
		variable_count: state.total_var_inserts,
		rule_count: state.rule_count,
	}
}

fn diff_palette_overrides(base: PaletteOverrides, target: PaletteOverrides) -> PaletteOverrides {
	let pick = |b: Option<Color32>, t: Option<Color32>| if t != b { t } else { None };
	PaletteOverrides {
		base: pick(base.base, target.base),
		sidebar: pick(base.sidebar, target.sidebar),
		chat: pick(base.chat, target.chat),
		raised: pick(base.raised, target.raised),
		hover: pick(base.hover, target.hover),
		selected: pick(base.selected, target.selected),
		border: pick(base.border, target.border),
		text_strong: pick(base.text_strong, target.text_strong),
		text: pick(base.text, target.text),
		muted: pick(base.muted, target.muted),
		link: pick(base.link, target.link),
		accent: pick(base.accent, target.accent),
		accent_text: pick(base.accent_text, target.accent_text),
		positive: pick(base.positive, target.positive),
		warning: pick(base.warning, target.warning),
		danger: pick(base.danger, target.danger),
		mention_bg: pick(base.mention_bg, target.mention_bg),
		mention_text: pick(base.mention_text, target.mention_text),
	}
}

fn resolve_var_table(
	primary: &BTreeMap<String, (String, usize)>,
	fallback: &BTreeMap<String, (String, usize)>,
	diagnostics: &mut Vec<CssDiagnostic>,
) -> BTreeMap<String, String> {
	let empty = BTreeMap::new();
	let mut out = BTreeMap::new();
	for (name, (raw, line)) in primary {
		let mut visiting = BTreeSet::new();
		visiting.insert(name.clone());
		let mut remaining_expansions = MAX_VAR_EXPANSIONS;
		if let Some(resolved) = resolve_var_recursive(
			raw,
			&empty,
			primary,
			fallback,
			0,
			&mut visiting,
			&mut remaining_expansions,
			*line,
			diagnostics,
		) {
			out.insert(name.clone(), resolved);
		}
	}
	out
}

fn resolve_shared_with_mode(
	shared: &BTreeMap<String, (String, usize)>,
	mode: &BTreeMap<String, (String, usize)>,
	diagnostics: &mut Vec<CssDiagnostic>,
) -> BTreeMap<String, String> {
	let empty = BTreeMap::new();
	let mut out = BTreeMap::new();
	for (name, (raw, line)) in shared {
		let mut visiting = BTreeSet::new();
		visiting.insert(name.clone());
		let mut remaining_expansions = MAX_VAR_EXPANSIONS;
		if let Some(resolved) = resolve_var_recursive(
			raw,
			&empty,
			mode,
			shared,
			0,
			&mut visiting,
			&mut remaining_expansions,
			*line,
			diagnostics,
		) {
			out.insert(name.clone(), resolved);
		}
	}
	out
}

fn contains_var_fn(input: &str) -> bool {
	input
		.as_bytes()
		.windows(4)
		.any(|window| window.eq_ignore_ascii_case(b"var("))
}

fn resolve_var_expr(
	raw: &str,
	local: &BTreeMap<String, (String, usize)>,
	primary: &BTreeMap<String, (String, usize)>,
	fallback: &BTreeMap<String, (String, usize)>,
	line: usize,
	diagnostics: &mut Vec<CssDiagnostic>,
) -> String {
	let mut visiting = BTreeSet::new();
	let mut remaining_expansions = MAX_VAR_EXPANSIONS;
	resolve_var_recursive(
		raw,
		local,
		primary,
		fallback,
		0,
		&mut visiting,
		&mut remaining_expansions,
		line,
		diagnostics,
	)
	.unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn resolve_var_recursive(
	input: &str,
	local: &BTreeMap<String, (String, usize)>,
	primary: &BTreeMap<String, (String, usize)>,
	fallback: &BTreeMap<String, (String, usize)>,
	depth: usize,
	visiting: &mut BTreeSet<String>,
	remaining_expansions: &mut usize,
	line: usize,
	diagnostics: &mut Vec<CssDiagnostic>,
) -> Option<String> {
	if !contains_var_fn(input) {
		let trimmed = input.trim();
		if trimmed.len() > MAX_RESOLVED_VAR_BYTES {
			push_diag(
				diagnostics,
				line,
				DiagnosticSeverity::Warning,
				format!(
					"CSS var() expansion exceeded maximum size ({MAX_RESOLVED_VAR_BYTES} bytes)"
				),
			);
			return None;
		}
		return Some(trimmed.to_owned());
	}
	let mut out = String::with_capacity(input.len().min(MAX_RESOLVED_VAR_BYTES));
	let bytes = input.as_bytes();
	let mut i = 0usize;

	while i < bytes.len() {
		if i + 4 <= bytes.len()
			&& bytes[i..i + 4].eq_ignore_ascii_case(b"var(")
			&& (i == 0 || !is_ident_char(bytes[i - 1]))
		{
			let open_paren = i + 3;
			if let Some(close_paren) = find_matching_paren(input, open_paren) {
				let inner = &input[open_paren + 1..close_paren];
				let (var_name_raw, fallback_raw) = split_var_args(inner);
				let var_name = var_name_raw.trim().to_ascii_lowercase();

				if *remaining_expansions == 0 {
					push_diag(
						diagnostics,
						line,
						DiagnosticSeverity::Warning,
						format!(
							"CSS var() expansion budget ({MAX_VAR_EXPANSIONS}) exceeded for \"{var_name}\""
						),
					);
					return None;
				}
				*remaining_expansions -= 1;

				let resolved_piece = if depth >= MAX_VAR_DEPTH {
					push_diag(
						diagnostics,
						line,
						DiagnosticSeverity::Warning,
						format!(
							"CSS var() recursion limit ({MAX_VAR_DEPTH}) exceeded for \"{var_name}\""
						),
					);
					fallback_raw.map(|fb| fb.trim().to_owned())
				} else if visiting.contains(&var_name) {
					push_diag(
						diagnostics,
						line,
						DiagnosticSeverity::Warning,
						format!("Circular CSS variable reference detected: \"{var_name}\""),
					);
					fallback_raw.and_then(|fb| {
						resolve_var_recursive(
							fb,
							local,
							primary,
							fallback,
							depth + 1,
							visiting,
							remaining_expansions,
							line,
							diagnostics,
						)
					})
				} else if let Some((val, _)) = local
					.get(&var_name)
					.or_else(|| primary.get(&var_name))
					.or_else(|| fallback.get(&var_name))
				{
					visiting.insert(var_name.clone());
					let expanded = resolve_var_recursive(
						val,
						local,
						primary,
						fallback,
						depth + 1,
						visiting,
						remaining_expansions,
						line,
						diagnostics,
					);
					visiting.remove(&var_name);
					expanded.or_else(|| {
						if *remaining_expansions == 0 {
							return None;
						}
						fallback_raw.and_then(|fb| {
							resolve_var_recursive(
								fb,
								local,
								primary,
								fallback,
								depth + 1,
								visiting,
								remaining_expansions,
								line,
								diagnostics,
							)
						})
					})
				} else {
					fallback_raw.and_then(|fb| {
						resolve_var_recursive(
							fb,
							local,
							primary,
							fallback,
							depth + 1,
							visiting,
							remaining_expansions,
							line,
							diagnostics,
						)
					})
				};

				let piece = resolved_piece?;
				if out.len().saturating_add(piece.len()) > MAX_RESOLVED_VAR_BYTES {
					push_diag(
						diagnostics,
						line,
						DiagnosticSeverity::Warning,
						format!(
							"CSS var() expansion exceeded maximum size ({MAX_RESOLVED_VAR_BYTES} bytes) for \"{var_name}\""
						),
					);
					return None;
				}
				out.push_str(&piece);
				i = close_paren + 1;
				continue;
			}
		}
		let ch = input[i..].chars().next().unwrap_or(' ');
		if out.len().saturating_add(ch.len_utf8()) > MAX_RESOLVED_VAR_BYTES {
			push_diag(
				diagnostics,
				line,
				DiagnosticSeverity::Warning,
				format!(
					"CSS var() expansion exceeded maximum size ({MAX_RESOLVED_VAR_BYTES} bytes)"
				),
			);
			return None;
		}
		out.push(ch);
		i += ch.len_utf8();
	}
	Some(out.trim().to_owned())
}

fn find_matching_paren(input: &str, open_idx: usize) -> Option<usize> {
	let bytes = input.as_bytes();
	let mut depth = 0usize;
	let mut i = open_idx;
	while i < bytes.len() {
		match bytes[i] {
			b'"' | b'\'' => {
				let mut dummy_line = 0;
				i = scan_string(input, i, &mut dummy_line);
				continue;
			}
			b'(' => depth += 1,
			b')' => {
				depth = depth.saturating_sub(1);
				if depth == 0 {
					return Some(i);
				}
			}
			_ => {}
		}
		i += 1;
	}
	None
}

fn split_var_args(inner: &str) -> (&str, Option<&str>) {
	let bytes = inner.as_bytes();
	let mut depth = 0usize;
	let mut i = 0usize;
	while i < bytes.len() {
		match bytes[i] {
			b'"' | b'\'' => {
				let mut dummy_line = 0;
				i = scan_string(inner, i, &mut dummy_line);
				continue;
			}
			b'(' => depth += 1,
			b')' => depth = depth.saturating_sub(1),
			b',' if depth == 0 => {
				return (&inner[..i], Some(&inner[i + 1..]));
			}
			_ => {}
		}
		i += 1;
	}
	(inner, None)
}

fn map_palette_overrides(vars: &BTreeMap<String, String>) -> PaletteOverrides {
	let pick = |names: &[&str]| -> Option<Color32> {
		for name in names {
			if let Some(raw) = vars.get(*name)
				&& let Some(color) = parse_css_color(raw)
			{
				return Some(color);
			}
		}
		None
	};

	PaletteOverrides {
		chat: pick(&[
			"--background-primary",
			"--bg-base-primary",
			"--bg-overlay-chat",
			"--bg-overlay-1",
			"--chat-background",
			"--chat",
		]),
		sidebar: pick(&[
			"--background-secondary",
			"--background-secondary-alt",
			"--bg-base-secondary",
			"--bg-overlay-2",
			"--sidebar",
		]),
		base: pick(&[
			"--background-tertiary",
			"--bg-base-tertiary",
			"--background-primary-alt",
			"--bg-overlay-3",
			"--base",
		]),
		raised: pick(&[
			"--background-floating",
			"--channeltextarea-background",
			"--input-background",
			"--modal-background",
			"--background-modifier-accent",
			"--raised",
		]),
		hover: pick(&["--background-modifier-hover", "--hover-color", "--hover"]),
		selected: pick(&[
			"--background-modifier-selected",
			"--background-modifier-active",
			"--selected",
		]),
		border: pick(&[
			"--border-subtle",
			"--border-strong",
			"--background-accent",
			"--primary-600",
			"--border",
		]),
		text_strong: pick(&["--header-primary", "--text-primary", "--text-strong"]),
		text: pick(&[
			"--text-normal",
			"--interactive-normal",
			"--interactive-active",
			"--channels-default",
			"--text",
		]),
		muted: pick(&[
			"--text-muted",
			"--interactive-muted",
			"--header-secondary",
			"--muted",
		]),
		link: pick(&["--text-link", "--link"]),
		accent: pick(&[
			"--brand-experiment",
			"--brand-500",
			"--brand-experiment-500",
			"--accent",
			"--accent-color",
			"--main-color",
		]),
		accent_text: pick(&["--brand-experiment-text", "--accent-text"]),
		positive: pick(&[
			"--status-positive",
			"--text-positive",
			"--green-360",
			"--positive",
		]),
		warning: pick(&[
			"--status-warning",
			"--text-warning",
			"--yellow-300",
			"--yellow-360",
			"--warning",
		]),
		danger: pick(&["--status-danger", "--text-danger", "--red-400", "--danger"]),
		mention_bg: pick(&[
			"--mention-background",
			"--background-mentioned",
			"--mention-bg",
		]),
		mention_text: pick(&["--mention-foreground", "--mention-text"]),
	}
}

fn apply_implicit_surface_vars(
	vars: &BTreeMap<String, String>,
	surfaces: &mut BTreeMap<SurfaceKind, SurfaceOverride>,
) {
	for var in ["--channeltextarea-background", "--input-background"] {
		if let Some(raw) = vars.get(var)
			&& let Some(color) = parse_css_color(raw)
		{
			surfaces
				.entry(SurfaceKind::Composer)
				.or_default()
				.background = Some(color);
			break;
		}
	}
	if let Some(raw) = vars.get("--modal-background")
		&& let Some(color) = parse_css_color(raw)
	{
		surfaces.entry(SurfaceKind::Modal).or_default().background = Some(color);
	}
}

fn apply_vars_to_style(vars: &BTreeMap<String, String>, style: &mut ThemeStyle) {
	let pick_px = |names: &[&str], pct_base: f32| -> Option<f32> {
		for name in names {
			if let Some(raw) = vars.get(*name)
				&& let Some(px) = parse_css_length_px(raw, pct_base)
			{
				return Some(px);
			}
		}
		None
	};

	if let Some(px) = pick_px(&["--font-size-body"], 15.0) {
		style.body_size = Some(clamp_u8(px, 10, 28));
	}
	if let Some(px) = pick_px(&["--font-size-heading"], 20.0) {
		style.heading_size = Some(clamp_u8(px, 12, 40));
	}
	if let Some(px) = pick_px(&["--font-size-small"], 12.0) {
		style.small_size = Some(clamp_u8(px, 10, 28));
	}
	if let Some(px) = pick_px(&["--font-size-code", "--font-size-monospace"], 14.0) {
		style.monospace_size = Some(clamp_u8(px, 10, 28));
	}
	if let Some(px) = pick_px(&["--font-size-button"], 14.0) {
		style.button_size = Some(clamp_u8(px, 10, 28));
	}
	if let Some(px) = pick_px(&["--icon-size"], 20.0) {
		style.icon_size = Some(clamp_u8(px, 16, 24));
	}
	if let Some(px) = pick_px(&["--widget-radius", "--radius-md", "--radius-sm"], 16.0) {
		style.widget_radius = Some(clamp_u8(px, 0, 24));
	}
	if let Some(px) = pick_px(&["--window-radius", "--radius-lg"], 24.0) {
		style.window_radius = Some(clamp_u8(px, 0, 24));
	}
	if let Some(px) = pick_px(&["--menu-radius"], 24.0) {
		style.menu_radius = Some(clamp_u8(px, 0, 24));
	}
	if let Some(raw) = vars
		.get("--spacing-item")
		.or_else(|| vars.get("--item-spacing"))
		&& let Some(pair) = parse_spacing_pair(raw, 8.0)
	{
		style.item_spacing = Some(pair);
	}
	if let Some(raw) = vars.get("--button-padding")
		&& let Some(pair) = parse_spacing_pair(raw, 12.0)
	{
		style.button_padding = Some(pair);
	}
	if let Some(px) = pick_px(&["--control-height"], 32.0) {
		style.control_height = Some(clamp_u8(px, 24, 56));
	}
	for name in ["--app-opacity", "--window-opacity"] {
		if let Some(raw) = vars.get(name)
			&& let Some(opacity) = parse_opacity(raw)
		{
			// Keep at least 15% opacity so a theme can never render the app invisible.
			let clamped_opacity = opacity.clamp(0.15, 1.0);
			let transparency = ((1.0 - clamped_opacity) * 100.0).round().clamp(0.0, 85.0) as u8;
			style.transparency = Some(transparency);
			if transparency > 0 {
				style.transparency_blur = Some(true);
			}
			break;
		}
	}
	for name in ["--app-blur", "--window-blur"] {
		if let Some(raw) = vars.get(name)
			&& let Some(px) = parse_css_length_px(raw, 100.0)
		{
			style.blur = Some(clamp_u8(px, 0, 100));
			break;
		}
	}
}

fn apply_surface_decl(
	surfaces: &mut BTreeMap<SurfaceKind, SurfaceOverride>,
	surface: SurfaceKind,
	property: &str,
	value: &str,
	line: usize,
	diagnostics: &mut Vec<CssDiagnostic>,
) {
	match property {
		"background" | "background-color" => {
			if let Some(color) = parse_background_color(value) {
				surfaces.entry(surface).or_default().background = Some(color);
			} else if !value.trim().is_empty() {
				push_diag(
					diagnostics,
					line,
					DiagnosticSeverity::Info,
					format!("Unsupported color value for `{property}`: \"{value}\""),
				);
			}
		}
		"border-color" => {
			if let Some(color) = parse_css_color(value) {
				surfaces.entry(surface).or_default().border_color = Some(color);
			}
		}
		"border-width" => {
			if let Some(px) = parse_css_length_px(value, 1.0) {
				surfaces.entry(surface).or_default().border_width = Some(px.clamp(0.0, 4.0));
			}
		}
		"border" => {
			if value.trim().eq_ignore_ascii_case("none") {
				let entry = surfaces.entry(surface).or_default();
				entry.border_width = Some(0.0);
				entry.border_color = Some(Color32::TRANSPARENT);
			} else {
				let mut width = None;
				let mut color = None;
				for token in split_css_value_tokens(value) {
					if width.is_none()
						&& let Some(px) = parse_css_length_px(token, 1.0)
					{
						width = Some(px.clamp(0.0, 4.0));
						continue;
					}
					if color.is_none()
						&& !matches!(
							token.to_ascii_lowercase().as_str(),
							"solid"
								| "dashed" | "dotted" | "double"
								| "groove" | "ridge" | "inset"
								| "outset"
						) && let Some(c) = parse_css_color(token)
					{
						color = Some(c);
					}
				}
				if width.is_some() || color.is_some() {
					let entry = surfaces.entry(surface).or_default();
					if let Some(w) = width {
						entry.border_width = Some(w);
					}
					if let Some(c) = color {
						entry.border_color = Some(c);
					}
				}
			}
		}
		"border-radius" => {
			if let Some(first) = split_css_value_tokens(value).into_iter().next()
				&& let Some(px) = parse_css_length_px(first, 24.0)
			{
				surfaces.entry(surface).or_default().border_radius = Some(clamp_u8(px, 0, 24));
			}
		}
		"opacity" => {
			if let Some(op) = parse_opacity(value) {
				surfaces.entry(surface).or_default().opacity = Some(op.clamp(0.0, 1.0));
			}
		}
		_ => {}
	}
}

fn parse_background_color(value: &str) -> Option<Color32> {
	if let Some(c) = parse_css_color(value) {
		return Some(c);
	}
	for token in split_css_value_tokens(value) {
		if let Some(c) = parse_css_color(token) {
			return Some(c);
		}
	}
	None
}

// ---------------------------------------------------------------------------
// Color, Length, and Number Parsers
// ---------------------------------------------------------------------------

/// Parse a CSS color literal (`#RGB`, `#RGBA`, `#RRGGBB`, `#RRGGBBAA`, `rgb()`, `rgba()`,
/// `hsl()`, `hsla()`, or standard CSS named color).
pub fn parse_css_color(raw: &str) -> Option<Color32> {
	let text = raw.trim();
	if text.is_empty() {
		return None;
	}
	if let Some(hex) = text.strip_prefix('#') {
		return parse_hex(hex);
	}
	let lower = text.to_ascii_lowercase();
	if let Some(inner) = strip_fn(&lower, "rgb").or_else(|| strip_fn(&lower, "rgba")) {
		return parse_rgb_fn(inner);
	}
	if let Some(inner) = strip_fn(&lower, "hsl").or_else(|| strip_fn(&lower, "hsla")) {
		return parse_hsl_fn(inner);
	}
	parse_named_color(&lower)
}

fn strip_fn<'a>(lower: &'a str, name: &str) -> Option<&'a str> {
	let rest = lower.strip_prefix(name)?;
	let rest = rest.strip_prefix('(')?;
	rest.strip_suffix(')')
}

fn parse_hex(hex: &str) -> Option<Color32> {
	let bytes = hex.as_bytes();
	if !bytes.iter().all(|b| b.is_ascii_hexdigit()) {
		return None;
	}
	let nib = |b: u8| -> u8 {
		match b {
			b'0'..=b'9' => b - b'0',
			b'a'..=b'f' => b - b'a' + 10,
			b'A'..=b'F' => b - b'A' + 10,
			_ => 0,
		}
	};
	let pair = |a: u8, b: u8| (nib(a) << 4) | nib(b);
	match bytes.len() {
		3 => Some(Color32::from_rgb(
			pair(bytes[0], bytes[0]),
			pair(bytes[1], bytes[1]),
			pair(bytes[2], bytes[2]),
		)),
		4 => Some(Color32::from_rgba_unmultiplied(
			pair(bytes[0], bytes[0]),
			pair(bytes[1], bytes[1]),
			pair(bytes[2], bytes[2]),
			pair(bytes[3], bytes[3]),
		)),
		6 => Some(Color32::from_rgb(
			pair(bytes[0], bytes[1]),
			pair(bytes[2], bytes[3]),
			pair(bytes[4], bytes[5]),
		)),
		8 => Some(Color32::from_rgba_unmultiplied(
			pair(bytes[0], bytes[1]),
			pair(bytes[2], bytes[3]),
			pair(bytes[4], bytes[5]),
			pair(bytes[6], bytes[7]),
		)),
		_ => None,
	}
}

fn parse_rgb_fn(inner: &str) -> Option<Color32> {
	let (channels, alpha_str) = split_color_args(inner)?;
	if channels.len() != 3 {
		return None;
	}
	let parse_channel = |s: &str| -> Option<u8> {
		let s = s.trim();
		if let Some(pct) = s.strip_suffix('%') {
			let v: f32 = pct.trim().parse().ok()?;
			if !v.is_finite() {
				return None;
			}
			Some((v.clamp(0.0, 100.0) * 2.55).round() as u8)
		} else {
			let v: f32 = s.parse().ok()?;
			if !v.is_finite() {
				return None;
			}
			Some(v.clamp(0.0, 255.0).round() as u8)
		}
	};
	let r = parse_channel(channels[0])?;
	let g = parse_channel(channels[1])?;
	let b = parse_channel(channels[2])?;
	let a = match alpha_str {
		Some(a_str) => (parse_opacity(a_str)?.clamp(0.0, 1.0) * 255.0).round() as u8,
		None => 255,
	};
	Some(Color32::from_rgba_unmultiplied(r, g, b, a))
}

fn parse_hsl_fn(inner: &str) -> Option<Color32> {
	let (channels, alpha_str) = split_color_args(inner)?;
	if channels.len() != 3 {
		return None;
	}
	let h = parse_hue_degrees(channels[0])?;
	let s = parse_percent_unit(channels[1])?;
	let l = parse_percent_unit(channels[2])?;
	let (r, g, b) = hsl_to_rgb(h, s, l);
	let a = match alpha_str {
		Some(a_str) => (parse_opacity(a_str)?.clamp(0.0, 1.0) * 255.0).round() as u8,
		None => 255,
	};
	Some(Color32::from_rgba_unmultiplied(r, g, b, a))
}

fn split_color_args(inner: &str) -> Option<(Vec<&str>, Option<&str>)> {
	let inner = inner.trim();
	if inner.contains(',') {
		let parts: Vec<&str> = inner
			.split(',')
			.map(str::trim)
			.filter(|s| !s.is_empty())
			.collect();
		match parts.len() {
			3 => Some((parts, None)),
			4 => Some((parts[..3].to_vec(), Some(parts[3]))),
			_ => None,
		}
	} else if let Some((left, right)) = inner.split_once('/') {
		let channels: Vec<&str> = left.split_whitespace().collect();
		let alpha = right.trim();
		if channels.len() == 3 && !alpha.is_empty() {
			Some((channels, Some(alpha)))
		} else {
			None
		}
	} else {
		let channels: Vec<&str> = inner.split_whitespace().collect();
		if channels.len() == 3 {
			Some((channels, None))
		} else {
			None
		}
	}
}

fn parse_hue_degrees(raw: &str) -> Option<f32> {
	let s = raw.trim();
	let deg = if let Some(v) = s.strip_suffix("deg") {
		v.trim().parse::<f32>().ok()?
	} else if let Some(v) = s.strip_suffix("rad") {
		v.trim().parse::<f32>().ok()?.to_degrees()
	} else if let Some(v) = s.strip_suffix("grad") {
		v.trim().parse::<f32>().ok()? * 0.9
	} else if let Some(v) = s.strip_suffix("turn") {
		v.trim().parse::<f32>().ok()? * 360.0
	} else {
		s.parse::<f32>().ok()?
	};
	deg.is_finite().then_some(deg)
}

fn parse_percent_unit(raw: &str) -> Option<f32> {
	let s = raw.trim();
	let v = if let Some(pct) = s.strip_suffix('%') {
		pct.trim().parse::<f32>().ok()? / 100.0
	} else {
		let num = s.parse::<f32>().ok()?;
		if num > 1.0 { num / 100.0 } else { num }
	};
	v.is_finite().then_some(v.clamp(0.0, 1.0))
}

fn hsl_to_rgb(h_deg: f32, s: f32, l: f32) -> (u8, u8, u8) {
	let h = h_deg.rem_euclid(360.0);
	let s = s.clamp(0.0, 1.0);
	let l = l.clamp(0.0, 1.0);
	let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
	let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
	let m = l - c / 2.0;
	let (r1, g1, b1) = if h < 60.0 {
		(c, x, 0.0)
	} else if h < 120.0 {
		(x, c, 0.0)
	} else if h < 180.0 {
		(0.0, c, x)
	} else if h < 240.0 {
		(0.0, x, c)
	} else if h < 300.0 {
		(x, 0.0, c)
	} else {
		(c, 0.0, x)
	};
	(
		((r1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
		((g1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
		((b1 + m) * 255.0).round().clamp(0.0, 255.0) as u8,
	)
}

fn parse_named_color(lower: &str) -> Option<Color32> {
	let color = match lower {
		"transparent" => Color32::TRANSPARENT,
		"black" => Color32::from_rgb(0x00, 0x00, 0x00),
		"white" => Color32::from_rgb(0xff, 0xff, 0xff),
		"red" => Color32::from_rgb(0xff, 0x00, 0x00),
		"green" => Color32::from_rgb(0x00, 0x80, 0x00),
		"lime" => Color32::from_rgb(0x00, 0xff, 0x00),
		"blue" => Color32::from_rgb(0x00, 0x00, 0xff),
		"yellow" => Color32::from_rgb(0xff, 0xff, 0x00),
		"cyan" | "aqua" => Color32::from_rgb(0x00, 0xff, 0xff),
		"magenta" | "fuchsia" => Color32::from_rgb(0xff, 0x00, 0xff),
		"gray" | "grey" => Color32::from_rgb(0x80, 0x80, 0x80),
		"darkgray" | "darkgrey" => Color32::from_rgb(0xa9, 0xa9, 0xa9),
		"lightgray" | "lightgrey" => Color32::from_rgb(0xd3, 0xd3, 0xd3),
		"silver" => Color32::from_rgb(0xc0, 0xc0, 0xc0),
		"maroon" => Color32::from_rgb(0x80, 0x00, 0x00),
		"olive" => Color32::from_rgb(0x80, 0x80, 0x00),
		"teal" => Color32::from_rgb(0x00, 0x80, 0x80),
		"navy" => Color32::from_rgb(0x00, 0x00, 0x80),
		"purple" => Color32::from_rgb(0x80, 0x00, 0x80),
		"rebeccapurple" => Color32::from_rgb(0x66, 0x33, 0x99),
		"orange" => Color32::from_rgb(0xff, 0xa5, 0x00),
		"pink" => Color32::from_rgb(0xff, 0xc0, 0xcb),
		"indigo" => Color32::from_rgb(0x4b, 0x00, 0x82),
		"violet" => Color32::from_rgb(0xee, 0x82, 0xee),
		"gold" => Color32::from_rgb(0xff, 0xd7, 0x00),
		"coral" => Color32::from_rgb(0xff, 0x7f, 0x50),
		"crimson" => Color32::from_rgb(0xdc, 0x14, 0x3c),
		"salmon" => Color32::from_rgb(0xfa, 0x80, 0x72),
		"turquoise" => Color32::from_rgb(0x40, 0xe0, 0xd0),
		"slategray" | "slategrey" => Color32::from_rgb(0x70, 0x80, 0x90),
		"darkslategray" | "darkslategrey" => Color32::from_rgb(0x2f, 0x4f, 0x4f),
		"whitesmoke" => Color32::from_rgb(0xf5, 0xf5, 0xf5),
		"ivory" => Color32::from_rgb(0xff, 0xff, 0xf0),
		"beige" => Color32::from_rgb(0xf5, 0xf5, 0xdc),
		"brown" => Color32::from_rgb(0xa5, 0x2a, 0x2a),
		_ => return None,
	};
	Some(color)
}

/// Parse a CSS length (`px`, `rem`, `em`, `%`, `pt`, or bare number) into logical pixels.
pub fn parse_css_length_px(raw: &str, percent_base: f32) -> Option<f32> {
	let s = raw.trim().to_ascii_lowercase();
	let value = if let Some(num) = s.strip_suffix("px") {
		num.trim().parse::<f32>().ok()?
	} else if let Some(num) = s.strip_suffix("rem") {
		num.trim().parse::<f32>().ok()? * 16.0
	} else if let Some(num) = s.strip_suffix("em") {
		num.trim().parse::<f32>().ok()? * 16.0
	} else if let Some(num) = s.strip_suffix("pt") {
		num.trim().parse::<f32>().ok()? * (4.0 / 3.0)
	} else if let Some(num) = s.strip_suffix('%') {
		num.trim().parse::<f32>().ok()? * percent_base / 100.0
	} else {
		s.parse::<f32>().ok()?
	};
	value.is_finite().then_some(value)
}

fn parse_opacity(raw: &str) -> Option<f32> {
	let s = raw.trim();
	let v = if let Some(pct) = s.strip_suffix('%') {
		pct.trim().parse::<f32>().ok()? / 100.0
	} else {
		s.parse::<f32>().ok()?
	};
	v.is_finite().then_some(v)
}

fn parse_spacing_pair(raw: &str, pct_base: f32) -> Option<[u8; 2]> {
	let tokens = split_css_value_tokens(raw);
	match tokens.as_slice() {
		[single] => {
			let v = clamp_u8(parse_css_length_px(single, pct_base)?, 0, 24);
			Some([v, v])
		}
		[x, y, ..] => {
			let vx = clamp_u8(parse_css_length_px(x, pct_base)?, 0, 24);
			let vy = clamp_u8(parse_css_length_px(y, pct_base)?, 0, 24);
			Some([vx, vy])
		}
		[] => None,
	}
}

fn clamp_u8(value: f32, min: u8, max: u8) -> u8 {
	value.round().clamp(f32::from(min), f32::from(max)) as u8
}

// ---------------------------------------------------------------------------
// Low-level scanning helpers
// ---------------------------------------------------------------------------

fn push_diag(
	diagnostics: &mut Vec<CssDiagnostic>,
	line: usize,
	severity: DiagnosticSeverity,
	message: impl Into<String>,
) {
	if diagnostics.len() < MAX_DIAGNOSTICS {
		diagnostics.push(CssDiagnostic {
			line: line.max(1),
			message: message.into(),
			severity,
		});
	}
}

fn is_ident_char(b: u8) -> bool {
	b.is_ascii_alphanumeric() || b == b'-' || b == b'_'
}

fn skip_ws(src: &str, i: &mut usize, line: &mut usize) {
	let bytes = src.as_bytes();
	while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
		if bytes[*i] == b'\n' {
			*line += 1;
		}
		*i += 1;
	}
}

fn scan_string(src: &str, start: usize, line: &mut usize) -> usize {
	let bytes = src.as_bytes();
	let quote = bytes[start];
	let mut i = start + 1;
	while i < bytes.len() {
		let b = bytes[i];
		if b == b'\\' && i + 1 < bytes.len() {
			if bytes[i + 1] == b'\n' {
				*line += 1;
			}
			i += 2;
			continue;
		}
		if b == b'\n' {
			*line += 1;
		}
		i += 1;
		if b == quote {
			break;
		}
	}
	i
}

fn scan_until_semicolon(src: &str, start: usize, line: &mut usize) -> usize {
	let bytes = src.as_bytes();
	let mut i = start;
	let mut paren_depth = 0usize;
	while i < bytes.len() {
		match bytes[i] {
			b'\n' => {
				*line += 1;
				i += 1;
			}
			b'"' | b'\'' => {
				i = scan_string(src, i, line);
			}
			b'(' => {
				paren_depth += 1;
				i += 1;
			}
			b')' => {
				paren_depth = paren_depth.saturating_sub(1);
				i += 1;
			}
			b';' if paren_depth == 0 => return i + 1,
			_ => i += 1,
		}
	}
	i
}

fn extract_brace_block<'a>(
	src: &'a str,
	open_brace: usize,
	line: &mut usize,
	diagnostics: &mut Vec<CssDiagnostic>,
) -> (&'a str, usize) {
	let bytes = src.as_bytes();
	let open_line = *line;
	let mut depth = 0usize;
	let mut i = open_brace;
	while i < bytes.len() {
		match bytes[i] {
			b'\n' => {
				*line += 1;
				i += 1;
			}
			b'"' | b'\'' => {
				i = scan_string(src, i, line);
			}
			b'{' => {
				depth += 1;
				i += 1;
			}
			b'}' => {
				depth = depth.saturating_sub(1);
				if depth == 0 {
					return (&src[open_brace + 1..i], i + 1);
				}
				i += 1;
			}
			_ => i += 1,
		}
	}
	push_diag(
		diagnostics,
		open_line,
		DiagnosticSeverity::Warning,
		"Unclosed CSS block '{'",
	);
	(&src[open_brace + 1..], bytes.len())
}

fn split_top_level(src: &str, sep: char) -> Vec<&str> {
	let mut parts = Vec::new();
	let bytes = src.as_bytes();
	let mut start = 0usize;
	let mut paren_depth = 0usize;
	let mut bracket_depth = 0usize;
	let mut i = 0usize;
	while i < bytes.len() {
		match bytes[i] {
			b'"' | b'\'' => {
				let mut dummy = 0;
				i = scan_string(src, i, &mut dummy);
				continue;
			}
			b'(' => paren_depth += 1,
			b')' => paren_depth = paren_depth.saturating_sub(1),
			b'[' => bracket_depth += 1,
			b']' => bracket_depth = bracket_depth.saturating_sub(1),
			b if b == sep as u8 && paren_depth == 0 && bracket_depth == 0 => {
				parts.push(&src[start..i]);
				start = i + 1;
			}
			_ => {}
		}
		i += 1;
	}
	parts.push(&src[start..]);
	parts
}

fn split_css_value_tokens(value: &str) -> Vec<&str> {
	let mut tokens = Vec::new();
	let bytes = value.as_bytes();
	let mut i = 0usize;
	while i < bytes.len() {
		while i < bytes.len() && bytes[i].is_ascii_whitespace() {
			i += 1;
		}
		if i >= bytes.len() {
			break;
		}
		let start = i;
		let mut paren_depth = 0usize;
		while i < bytes.len() {
			match bytes[i] {
				b'"' | b'\'' => {
					let mut dummy = 0;
					i = scan_string(value, i, &mut dummy);
					continue;
				}
				b'(' => paren_depth += 1,
				b')' => paren_depth = paren_depth.saturating_sub(1),
				b if b.is_ascii_whitespace() && paren_depth == 0 => break,
				_ => {}
			}
			i += 1;
		}
		tokens.push(&value[start..i]);
	}
	tokens
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
	use super::*;
	use std::sync::atomic::{AtomicU64, Ordering};

	struct TestTempDir {
		path: PathBuf,
	}

	impl TestTempDir {
		fn new(label: &str) -> Self {
			static COUNTER: AtomicU64 = AtomicU64::new(0);
			let id = COUNTER.fetch_add(1, Ordering::Relaxed);
			let path = std::env::temp_dir().join(format!(
				"mashcord-css-theme-{label}-{}-{id}",
				std::process::id()
			));
			let _ = fs::remove_dir_all(&path);
			fs::create_dir_all(&path).expect("create temp dir");
			Self { path }
		}

		fn path(&self) -> &Path {
			&self.path
		}
	}

	impl Drop for TestTempDir {
		fn drop(&mut self) {
			let _ = fs::remove_dir_all(&self.path);
		}
	}

	#[test]
	fn parses_metadata_scopes_color_formats_and_var_cycles() {
		let css = r#"
/**
 * @name Midnight Nebula
 * @author Masha
 * @version 2.4.1
 * @description Sleek BetterDiscord & Vencord compatible theme
 * @source https://example.com/midnight-nebula
 * @website https://example.com
 */
:root {
  --base-hue: 235;
  --accent-root: hsl(235, 85.6%, 64.7%);
  --brand-experiment: var(--accent-root);
  --text-normal: rgb(220, 221, 222);
  --text-muted: rgba(150, 152, 157, 0.8);
  --cycle-a: var(--cycle-b, #123456);
  --cycle-b: var(--cycle-a);
  --status-positive: var(--cycle-a);
  --status-warning: #fa0 !important;
  --status-danger: crimson;
}
.theme-dark {
  --background-primary: #1e1f22;
  --background-secondary: #2b2d31;
}
.theme-light {
  --background-primary: #ffffff;
  --background-secondary: #f2f3f5;
}
@media (prefers-color-scheme: light) {
  :root {
    --text-link: #006ce7;
  }
}
"#;
		let bundle = parse_css_theme(css);
		assert_eq!(bundle.metadata.name.as_deref(), Some("Midnight Nebula"));
		assert_eq!(bundle.metadata.author.as_deref(), Some("Masha"));
		assert_eq!(bundle.metadata.version.as_deref(), Some("2.4.1"));
		assert_eq!(
			bundle.metadata.source.as_deref(),
			Some("https://example.com/midnight-nebula")
		);
		assert_eq!(
			bundle.metadata.website.as_deref(),
			Some("https://example.com")
		);

		let dark = bundle.overlay.effective_palette_overrides(true);
		assert_eq!(dark.chat, Some(Color32::from_rgb(0x1e, 0x1f, 0x22)));
		assert_eq!(dark.sidebar, Some(Color32::from_rgb(0x2b, 0x2d, 0x31)));
		assert_eq!(dark.accent, Some(Color32::from_rgb(0x58, 0x65, 0xf2)));
		assert_eq!(dark.text, Some(Color32::from_rgb(220, 221, 222)));
		assert_eq!(
			dark.muted,
			Some(Color32::from_rgba_unmultiplied(150, 152, 157, 204))
		);
		assert_eq!(dark.warning, Some(Color32::from_rgb(0xff, 0xaa, 0x00)));
		assert_eq!(dark.danger, Some(Color32::from_rgb(0xdc, 0x14, 0x3c)));
		// Circular var() safely falls back to `#123456` and records a diagnostic.
		assert_eq!(dark.positive, Some(Color32::from_rgb(0x12, 0x34, 0x56)));
		assert!(
			bundle
				.diagnostics
				.iter()
				.any(|d| d.message.contains("Circular CSS variable"))
		);

		let light = bundle.overlay.effective_palette_overrides(false);
		assert_eq!(light.chat, Some(Color32::WHITE));
		assert_eq!(light.sidebar, Some(Color32::from_rgb(0xf2, 0xf3, 0xf5)));
		assert_eq!(light.link, Some(Color32::from_rgb(0x00, 0x6c, 0xe7)));
		assert_eq!(dark.link, None);
	}

	#[test]
	fn maps_discord_variables_to_palette_with_auto_wcag_accent_text() {
		let css = r#"
:root {
  --background-primary: #101218;
  --background-secondary: #161922;
  --background-tertiary: #0b0d12;
  --channeltextarea-background: #232735;
  --text-normal: #e6e9f2;
  --header-primary: #ffffff;
  --brand-experiment: #facc15;
}
"#;
		let bundle = parse_css_theme(css);
		let mut palette = design::builtin_colors(true, design::Variant::Standard);
		apply_overlay_to_palette(&bundle.overlay, &mut palette, true);

		assert_eq!(palette.chat, Color32::from_rgb(0x10, 0x12, 0x18));
		assert_eq!(palette.canvas, palette.chat);
		assert_eq!(palette.sidebar, Color32::from_rgb(0x16, 0x19, 0x22));
		assert_eq!(palette.surface, palette.sidebar);
		assert_eq!(palette.base, Color32::from_rgb(0x0b, 0x0d, 0x12));
		assert_eq!(palette.raised, Color32::from_rgb(0x23, 0x27, 0x35));
		assert_eq!(palette.text, Color32::from_rgb(0xe6, 0xe9, 0xf2));
		assert_eq!(palette.text_strong, Color32::WHITE);
		assert_eq!(palette.accent, Color32::from_rgb(0xfa, 0xcc, 0x15));
		// Bright yellow accent requires black text for WCAG >= 4.5 contrast.
		assert_eq!(palette.accent_text, Color32::BLACK);
		assert!(design::contrast(palette.accent_text, palette.accent) >= 4.5);

		// Also verify exported CSS round-trips cleanly back into the same palette tokens.
		let exported = export_palette_as_css_variables(&palette, true);
		let reparsed = parse_css_theme(&exported);
		let mut roundtrip = design::builtin_colors(true, design::Variant::Standard);
		apply_overlay_to_palette(&reparsed.overlay, &mut roundtrip, true);
		assert_eq!(roundtrip.chat, palette.chat);
		assert_eq!(roundtrip.accent, palette.accent);
		assert_eq!(roundtrip.accent_text, palette.accent_text);
	}

	#[test]
	fn isolates_surfaces_and_clamps_unsafe_layout_metrics() {
		let css = r#"
:root {
  --font-size-body: 500px;
  --font-size-heading: 999px;
  --font-size-small: 2px;
  --font-size-code: 1.5rem;
  --widget-radius: 9999px;
  --window-radius: 400px;
  --menu-radius: -10px;
  --spacing-item: 120px 80px;
  --control-height: 300px;
  --app-opacity: 0.0;
}
[data-surface="sidebar"] {
  background: #141824;
  border: 10px solid #334155;
  border-radius: 9999px;
  opacity: 0.85;
}
[data-surface="composer"] {
  background-color: rgba(30, 41, 59, 0.9);
  border-radius: 12px;
}
"#;
		let bundle = parse_css_theme(css);
		let mut style = ThemeStyle::default();
		apply_overlay_to_style(&bundle.overlay, &mut style);

		// All metrics remain strictly inside `extensions::ThemeStyle::validate()` bounds.
		assert_eq!(style.body_size, Some(28));
		assert_eq!(style.heading_size, Some(40));
		assert_eq!(style.small_size, Some(10));
		assert_eq!(style.monospace_size, Some(24));
		assert_eq!(style.widget_radius, Some(24));
		assert_eq!(style.window_radius, Some(24));
		assert_eq!(style.menu_radius, Some(0));
		assert_eq!(style.item_spacing, Some([24, 24]));
		assert_eq!(style.control_height, Some(56));
		assert_eq!(style.transparency, Some(85));

		let theme = extensions::Theme {
			style,
			..extensions::Theme::default()
		};
		assert!(theme.validate().is_ok());

		let sidebar = bundle
			.overlay
			.surface_override(SurfaceKind::ChannelList, true)
			.expect("sidebar override");
		assert_eq!(
			sidebar.background,
			Some(Color32::from_rgb(0x14, 0x18, 0x24))
		);
		assert_eq!(
			sidebar.border_color,
			Some(Color32::from_rgb(0x33, 0x41, 0x55))
		);
		assert_eq!(sidebar.border_width, Some(4.0));
		assert_eq!(sidebar.border_radius, Some(24));
		assert_eq!(sidebar.opacity, Some(0.85));

		let composer = bundle
			.overlay
			.surface_override(SurfaceKind::Composer, true)
			.expect("composer override");
		assert_eq!(
			composer.background,
			Some(Color32::from_rgba_unmultiplied(30, 41, 59, 230))
		);
		assert_eq!(composer.border_radius, Some(12));
		assert!(
			bundle
				.overlay
				.surface_override(SurfaceKind::Chat, true)
				.is_none()
		);
	}

	#[test]
	fn enforces_import_security_bounds_and_hot_reload() {
		let dir = TestTempDir::new("hot-reload");
		let themes_root = dir.path().join("themes");
		fs::create_dir_all(&themes_root).expect("create themes dir");

		// Outside file that an attacker tries to read via `../secret.css`.
		fs::write(
			dir.path().join("secret.css"),
			":root { --background-primary: #ff00ff; }",
		)
		.expect("write outside secret");

		// Valid local import inside `themes/`.
		let palette_file = themes_root.join("palette.css");
		fs::write(&palette_file, ":root { --brand-experiment: #22c55e; }")
			.expect("write local import");

		let main_theme = themes_root.join("custom.theme.css");
		fs::write(
			&main_theme,
			r#"
@import url("https://evil.example/remote.css");
@import "../secret.css";
@import "palette.css";
:root { --background-primary: #111111; }
"#,
		)
		.expect("write main theme");

		let mut watcher =
			CssThemeWatcher::new(themes_root.clone()).with_interval(Duration::from_millis(200));
		let initial = watcher
			.set_active_file(Some(main_theme.clone()))
			.expect("initial load");

		let dark = initial.overlay.effective_palette_overrides(true);
		// Remote and traversal imports were rejected; valid local import + main rule applied.
		assert_eq!(dark.chat, Some(Color32::from_rgb(0x11, 0x11, 0x11)));
		assert_eq!(dark.accent, Some(Color32::from_rgb(0x22, 0xc5, 0x5e)));
		assert!(
			initial
				.diagnostics
				.iter()
				.any(|d| d.message.contains("remote @import"))
		);
		assert!(
			initial
				.diagnostics
				.iter()
				.any(|d| d.message.contains("path traversal"))
		);

		let t0 = Instant::now();
		// No change yet.
		assert!(watcher.poll_if_changed(t0).is_none());

		// Modify the imported local file (different byte length -> immediate deterministic detection).
		fs::write(
			&palette_file,
			":root { --brand-experiment: #ef4444; /* updated */ }",
		)
		.expect("update imported palette");

		// Before poll interval elapses, watcher stays quiet.
		assert!(
			watcher
				.poll_if_changed(t0 + Duration::from_millis(50))
				.is_none()
		);

		// Once interval elapses, watcher hot-reloads the updated accent color.
		let reloaded = watcher
			.poll_if_changed(t0 + Duration::from_millis(250))
			.expect("hot-reload triggered");
		assert_eq!(
			reloaded.overlay.effective_palette_overrides(true).accent,
			Some(Color32::from_rgb(0xef, 0x44, 0x44))
		);

		// Oversized stylesheet is safely truncated with a diagnostic instead of panicking or OOMing.
		let huge = format!(
			":root {{ --background-primary: #123456; /* {} */ }}",
			"x".repeat(MAX_CSS_BYTES + 1024)
		);
		let truncated = parse_css_theme(&huge);
		assert!(
			truncated
				.diagnostics
				.iter()
				.any(|d| d.message.contains("maximum size"))
		);
	}

	#[test]
	fn enforces_import_depth_limit() {
		let dir = TestTempDir::new("depth");
		let themes_root = dir.path();
		for idx in 0..=MAX_IMPORT_DEPTH + 1 {
			let body = if idx <= MAX_IMPORT_DEPTH {
				format!(
					"@import \"layer{}.css\";\n:root {{ --layer-{idx}: #{idx:02x}0000; }}\n",
					idx + 1
				)
			} else {
				":root { --background-primary: #abcdef; }\n".to_owned()
			};
			fs::write(themes_root.join(format!("layer{idx}.css")), body).expect("write layer");
		}
		let bundle = load_css_theme_file(&themes_root.join("layer0.css"), themes_root)
			.expect("load depth chain");
		// Layer beyond MAX_IMPORT_DEPTH was skipped cleanly with a diagnostic.
		assert!(
			bundle
				.diagnostics
				.iter()
				.any(|d| d.message.contains("maximum recursion depth"))
		);
		assert_eq!(bundle.overlay.effective_palette_overrides(true).chat, None);
	}

	#[test]
	fn active_css_state_recolors_design_palette_and_resets_cleanly() {
		let _lock = TEST_ACTIVE_CSS_LOCK
			.lock()
			.unwrap_or_else(|e| e.into_inner());
		struct ClearGuard;
		impl Drop for ClearGuard {
			fn drop(&mut self) {
				clear_active_css();
			}
		}
		let _guard = ClearGuard;

		let baseline = design::colors(true, design::Variant::Standard).warning;
		let bundle = set_active_css_source(
			r#"
:root { --status-warning: #ff8800; }
[data-surface="modal"] { border-radius: 14px; }
"#,
		);
		assert!(bundle.diagnostics.is_empty());
		assert!(active_css_overlay().is_some());
		assert_eq!(
			design::colors(true, design::Variant::Standard).warning,
			Color32::from_rgb(0xff, 0x88, 0x00)
		);
		assert_eq!(
			surface_override(SurfaceKind::Modal, true).and_then(|s| s.border_radius),
			Some(14)
		);

		clear_active_css();
		assert!(active_css_overlay().is_none());
		assert_eq!(
			design::colors(true, design::Variant::Standard).warning,
			baseline
		);
	}

	#[test]
	fn multibyte_utf8_near_import_url_and_var_never_panics() {
		// Multi-byte UTF-8 sequences positioned so fixed ASCII lookahead offsets (4 and 7)
		// would fall inside a character if sliced as &str instead of &[u8].
		let css = concat!(
			"@😀😀 { --unused: #111111; }\n",
			"@import a😀;\n",
			":root {\n",
			"  --accent-src: #44aa88;\n",
			"  --prefixed: a😀 var(--accent-src);\n",
			"  --brand-experiment: vAr(--accent-src);\n",
			"}\n",
		);
		let bundle = parse_css_theme(css);
		assert_eq!(
			bundle.overlay.effective_palette_overrides(true).accent,
			Some(Color32::from_rgb(0x44, 0xaa, 0x88))
		);
	}

	#[test]
	fn exponential_var_expansion_and_surface_decl_fanout_are_bounded() {
		// Classic billion-laughs chain within MAX_VAR_DEPTH that would explode exponentially
		// without expansion count and output byte budgets.
		let mut bomb = String::from(":root {\n  --v0: #112233;\n");
		for level in 1..=7 {
			let prev = level - 1;
			bomb.push_str(&format!("  --v{level}:"));
			for _ in 0..8 {
				bomb.push_str(&format!(" var(--v{prev})"));
			}
			bomb.push_str(";\n");
		}
		bomb.push_str("  --brand-experiment: var(--v7);\n}\n");
		let bundle = parse_css_theme(&bomb);
		assert!(
			bundle
				.diagnostics
				.iter()
				.any(|d| d.message.contains("expansion budget")
					|| d.message.contains("maximum size")),
			"expected var() expansion bound diagnostic, got: {:?}",
			bundle.diagnostics
		);

		// Quadratic selector × declaration fanout must stay bounded by MAX_SURFACE_DECLS.
		let selectors = std::iter::repeat_n("[data-surface=\"chat\"]", 120)
			.collect::<Vec<_>>()
			.join(", ");
		let decls = std::iter::repeat_n("border-radius: 6px;", 30)
			.collect::<Vec<_>>()
			.join(" ");
		let fanout = format!("{selectors} {{ {decls} }}");
		let fanout_bundle = parse_css_theme(&fanout);
		assert!(
			fanout_bundle
				.diagnostics
				.iter()
				.any(|d| d.message.contains("surface declaration limit")),
			"expected surface declaration cap diagnostic, got: {:?}",
			fanout_bundle.diagnostics
		);
	}

	#[test]
	fn root_selector_does_not_collide_with_modal_surface_and_theme_scopes_work() {
		let css = r#"
.root {
  --background-primary: #112233;
  background: #ff0000;
  border-radius: 20px;
}
.theme-dark {
  --brand-experiment: #3366ff;
}
.theme-light {
  --brand-experiment: #ff6633;
}
.modal_abc123 {
  border-radius: 12px;
}
"#;
		let bundle = parse_css_theme(css);
		assert_eq!(
			bundle.overlay.effective_palette_overrides(true).chat,
			Some(Color32::from_rgb(0x11, 0x22, 0x33)),
			"custom properties inside .root must not be swallowed as a surface rule"
		);
		assert_eq!(
			bundle.overlay.effective_palette_overrides(true).accent,
			Some(Color32::from_rgb(0x33, 0x66, 0xff)),
			".theme-dark scope should apply to dark palette"
		);
		assert_eq!(
			bundle.overlay.effective_palette_overrides(false).accent,
			Some(Color32::from_rgb(0xff, 0x66, 0x33)),
			".theme-light scope should apply to light palette"
		);
		let modal = bundle.overlay.surface_override(SurfaceKind::Modal, true);
		assert_eq!(
			modal.and_then(|s| s.background),
			None,
			".root background must not leak into SurfaceKind::Modal"
		);
		assert_eq!(
			modal.and_then(|s| s.border_radius),
			Some(12),
			"explicit .modal selector must still target SurfaceKind::Modal"
		);
	}
}
