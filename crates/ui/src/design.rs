//! MashCord theme tokens, presets and typography shared by every native view.
//!
//! The palette is resolved from egui's light/dark mode plus a process-wide [`Variant`]
//! (the cool MashCord neutrals, deep black, blue-grey, or a gradient recolour). Gradient
//! variants paint a backdrop under translucent surfaces; see [`paint_backdrop`].
use egui::{Color32, FontFamily, FontId, RichText, Stroke, epaint::FontColorTransferFunction};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

/// Tooltip text that is only formatted while the tooltip is actually shown.
///
/// `Response::on_hover_text(format!(..))` evaluates its argument every frame for every widget;
/// lists of messages, reactions and channels otherwise allocate a string per row per frame.
pub trait LazyHover {
	fn on_hover_text_with(self, text: impl FnOnce() -> String) -> Self;
}
impl LazyHover for egui::Response {
	fn on_hover_text_with(self, text: impl FnOnce() -> String) -> Self {
		self.on_hover_ui(|ui| {
			// Same layout as `on_hover_text`: keep dynamic tooltips from shrinking (egui #5167).
			ui.set_max_width(ui.spacing().tooltip_width);
			ui.label(text());
		})
	}
}

pub fn rail_name(response: &egui::Response, name: impl AsRef<str>) {
	let name = name.as_ref();
	if name.is_empty() {
		return;
	}
	let dragging = response
		.ctx
		.input(|input| input.pointer.is_decidedly_dragging());
	// The right-click menu replaces the name card; both would cover the same spot.
	if dragging || response.context_menu_opened() {
		return;
	}
	if !response.contains_pointer() && !response.hovered() && !response.has_focus() {
		return;
	}
	let ctx = &response.ctx;
	let style = ctx.style_of(ctx.theme());
	let painter = ctx.layer_painter(egui::LayerId::new(
		egui::Order::Tooltip,
		response.id.with("rail-name"),
	));
	let font_id = egui::TextStyle::Body.resolve(style.as_ref());
	let text_color = style.visuals.widgets.noninteractive.fg_stroke.color;
	let galley = painter.layout(
		name.to_owned(),
		font_id,
		text_color,
		style.spacing.tooltip_width,
	);
	let margin = style.spacing.menu_margin;
	let size = galley.size() + margin.sum();
	let screen = ctx.content_rect();
	let mut min = egui::pos2(
		response.rect.right() + 8.0,
		response.rect.center().y - size.y * 0.5,
	);
	if min.x + size.x > screen.right() {
		min.x = (response.rect.left() - 8.0 - size.x).max(screen.left());
	}
	min.y = min
		.y
		.clamp(screen.top(), (screen.bottom() - size.y).max(screen.top()));
	let rect = egui::Rect::from_min_size(min, size);
	painter.rect(
		rect,
		style.visuals.menu_corner_radius,
		style.visuals.window_fill(),
		style.visuals.window_stroke(),
		egui::StrokeKind::Inside,
	);
	painter.galley(rect.min + margin.left_top(), galley, text_color);
}

pub use model::{CustomGradient, UiDensity};

/// Recolour preset layered over the light/dark preference.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
#[repr(u8)]
pub enum Variant {
	/// Official Discord 2025–2026 Refresh palette, following the light/dark preference.
	#[default]
	Standard = 0,
	/// Classic Discord Ash charcoal surfaces.
	Ash = 1,
	/// Deep OLED black surfaces (Discord Onyx).
	Onyx = 2,
	/// MashCord Classic neutral grey surfaces with azure accent.
	MashCord = 3,
	/// Lighter blue-grey surfaces.
	Slate = 4,
	Nightfall = 5,
	Ember = 6,
	Verdant = 7,
	Afterglow = 8,
	/// User-configured Nitro-style multi-stop gradient (2–5 colour stops, angle and blend).
	CustomGradient = 9,
}
impl Variant {
	pub const ALL: [Variant; 10] = [
		Variant::Standard,
		Variant::Ash,
		Variant::Onyx,
		Variant::MashCord,
		Variant::Slate,
		Variant::Nightfall,
		Variant::Ember,
		Variant::Verdant,
		Variant::Afterglow,
		Variant::CustomGradient,
	];
	pub fn label(self) -> &'static str {
		match self {
			Variant::Standard => "Discord",
			Variant::Ash => "Ash",
			Variant::Onyx => "Onyx",
			Variant::MashCord => "MashCord",
			Variant::Slate => "Slate",
			Variant::Nightfall => "Nightfall",
			Variant::Ember => "Ember",
			Variant::Verdant => "Verdant",
			Variant::Afterglow => "Afterglow",
			Variant::CustomGradient => "Custom",
		}
	}
	/// Stable identifier for persistence.
	pub fn key(self) -> &'static str {
		match self {
			Variant::Standard => "standard",
			Variant::Ash => "ash",
			Variant::Onyx => "onyx",
			Variant::MashCord => "mashcord",
			Variant::Slate => "slate",
			Variant::Nightfall => "nightfall",
			Variant::Ember => "ember",
			Variant::Verdant => "verdant",
			Variant::Afterglow => "afterglow",
			Variant::CustomGradient => "custom-gradient",
		}
	}
	/// Keys written by builds that shipped previous theme names.
	fn legacy_key(self) -> &'static str {
		match self {
			Variant::Standard => "discord",
			Variant::Ash => "ash",
			Variant::Onyx => "eclipse",
			Variant::MashCord => "mashcord",
			Variant::Slate => "slate",
			Variant::Nightfall => "midnight-blurple",
			Variant::Ember => "crimson-moon",
			Variant::Verdant => "forest",
			Variant::Afterglow => "sunset",
			Variant::CustomGradient => "custom",
		}
	}
	pub fn from_key(key: &str) -> Option<Variant> {
		Variant::ALL
			.into_iter()
			.find(|v| v.key() == key || v.legacy_key() == key)
	}
	/// Gradient variants ignore the light/dark preference and always use dark text.
	pub fn is_gradient(self) -> bool {
		matches!(
			self,
			Variant::Nightfall
				| Variant::Ember
				| Variant::Verdant
				| Variant::Afterglow
				| Variant::CustomGradient
		)
	}
	fn from_u8(value: u8) -> Variant {
		Variant::ALL
			.into_iter()
			.find(|v| *v as u8 == value)
			.unwrap_or_default()
	}
}
static VARIANT: AtomicU8 = AtomicU8::new(0);
static PRIMARY_COLOR: AtomicU32 = AtomicU32::new(0);
static UI_DENSITY: AtomicU8 = AtomicU8::new(UiDensity::Default as u8);
static SATURATION_PERCENT: AtomicU8 = AtomicU8::new(model::power_modules::MAX_SATURATION_PERCENT);
static HIGH_CONTRAST: AtomicBool = AtomicBool::new(false);
static ALWAYS_UNDERLINE_LINKS: AtomicBool = AtomicBool::new(false);
static CUSTOM_GRADIENT: std::sync::OnceLock<std::sync::RwLock<CustomGradient>> =
	std::sync::OnceLock::new();
static CUSTOM_GRADIENT_REV: AtomicU64 = AtomicU64::new(0);

/// Whether Accessibility High Contrast Mode is active globally.
pub fn high_contrast() -> bool {
	HIGH_CONTRAST.load(Ordering::Relaxed)
}

/// Updates Accessibility High Contrast Mode globally.
pub fn set_high_contrast(enabled: bool) {
	HIGH_CONTRAST.store(enabled, Ordering::Relaxed);
}

/// Whether Accessibility Always Underline Links is active globally.
pub fn always_underline_links() -> bool {
	ALWAYS_UNDERLINE_LINKS.load(Ordering::Relaxed)
}

/// Updates Accessibility Always Underline Links globally.
pub fn set_always_underline_links(enabled: bool) {
	ALWAYS_UNDERLINE_LINKS.store(enabled, Ordering::Relaxed);
}

fn custom_gradient_lock() -> &'static std::sync::RwLock<CustomGradient> {
	CUSTOM_GRADIENT.get_or_init(|| std::sync::RwLock::new(CustomGradient::default()))
}

/// Active global UI color saturation percentage (`0..=100`, default `100`).
pub fn saturation_percent() -> u8 {
	SATURATION_PERCENT
		.load(Ordering::Relaxed)
		.min(model::power_modules::MAX_SATURATION_PERCENT)
}

/// Updates the global UI color saturation percentage (`0..=100`).
pub fn set_saturation_percent(percent: u8) {
	SATURATION_PERCENT.store(
		percent.min(model::power_modules::MAX_SATURATION_PERCENT),
		Ordering::Relaxed,
	);
}

/// Applies luma-preserving Rec. 709 desaturation to `color` at `percent` (`0` = grayscale, `100` = identity).
pub fn apply_saturation_at(color: Color32, percent: u8) -> Color32 {
	if percent >= model::power_modules::MAX_SATURATION_PERCENT {
		return color;
	}
	let [r, g, b, a] = color.to_srgba_unmultiplied();
	if a == 0 {
		return color;
	}
	let luma = 0.2126 * f32::from(r) + 0.7152 * f32::from(g) + 0.0722 * f32::from(b);
	let s = f32::from(percent) / 100.0;
	let channel = |c: u8| (luma + (f32::from(c) - luma) * s).round().clamp(0.0, 255.0) as u8;
	let (nr, ng, nb) = (channel(r), channel(g), channel(b));
	if a == 255 {
		Color32::from_rgb(nr, ng, nb)
	} else {
		Color32::from_rgba_unmultiplied(nr, ng, nb, a)
	}
}

/// Applies the active global UI saturation scale to `color`.
pub fn apply_saturation(color: Color32) -> Color32 {
	apply_saturation_at(color, saturation_percent())
}

pub fn ui_density() -> UiDensity {
	UiDensity::from_u8(UI_DENSITY.load(Ordering::Relaxed))
}

/// Select the global UI spacing density; call [`apply`] afterwards so egui styles update.
pub fn set_ui_density(density: UiDensity) {
	UI_DENSITY.store(density as u8, Ordering::Relaxed);
}

/// Scale a baseline row height (`Default` = 1.0x) according to the active [`UiDensity`].
pub fn density_row_height(base: f32) -> f32 {
	let scale = match ui_density() {
		UiDensity::Compact => 0.85,
		UiDensity::Default => 1.0,
		UiDensity::Spacious => 1.18,
	};
	(base * scale).round().clamp(20.0, 96.0)
}

/// Compute bounded `(item_spacing, button_padding, control_height, menu_margin)` for `density`.
pub fn density_spacing(
	density: UiDensity,
	item: [u8; 2],
	button: [u8; 2],
	control_height: u8,
) -> (egui::Vec2, egui::Vec2, f32, i8) {
	let (space_scale, height_scale, menu_margin) = match density {
		UiDensity::Compact => (0.75_f32, 0.8125_f32, 6_i8),
		UiDensity::Default => (1.0_f32, 1.0_f32, 8_i8),
		UiDensity::Spacious => (1.25_f32, 1.1875_f32, 10_i8),
	};
	let item_spacing = egui::vec2(
		(f32::from(item[0]) * space_scale).clamp(4.0, 24.0),
		(f32::from(item[1]) * space_scale).clamp(4.0, 24.0),
	);
	let button_padding = egui::vec2(
		(f32::from(button[0]) * space_scale).clamp(4.0, 24.0),
		(f32::from(button[1]) * space_scale).clamp(3.0, 16.0),
	);
	let height = (f32::from(control_height) * height_scale)
		.round()
		.clamp(24.0, 48.0);
	(item_spacing, button_padding, height, menu_margin)
}

pub fn custom_gradient() -> CustomGradient {
	custom_gradient_lock()
		.read()
		.map_or_else(|_| CustomGradient::default(), |guard| guard.clone())
}

/// Update the Nitro-style multi-stop gradient preset, clamping stops, angle and blend.
pub fn set_custom_gradient(gradient: CustomGradient) {
	let clamped = gradient.clamped();
	if let Ok(mut guard) = custom_gradient_lock().write() {
		*guard = clamped;
		CUSTOM_GRADIENT_REV.fetch_add(1, Ordering::Release);
	}
}

/// Resolve the blended sRGB stops for `gradient` (2–5 stops mixed over dark neutral by `blend`).
pub fn custom_gradient_stops(gradient: &CustomGradient) -> Vec<Color32> {
	let clamped = gradient.clamped();
	let strength = f32::from(clamped.blend) / 100.0;
	let neutral = rgb(0x141418);
	clamped
		.stops
		.into_iter()
		.map(|[r, g, b]| mix(neutral, Color32::from_rgb(r, g, b), strength))
		.collect()
}

/// Sample a multi-stop colour gradient at normalized position `t` in `[0.0, 1.0]`.
pub fn sample_gradient(stops: &[Color32], t: f32) -> Color32 {
	match stops {
		[] => Color32::BLACK,
		[only] => *only,
		stops => {
			let t = t.clamp(0.0, 1.0);
			let segments = stops.len() - 1;
			let scaled = t * segments as f32;
			let index = (scaled.floor() as usize).min(segments - 1);
			let local = (scaled - index as f32).clamp(0.0, 1.0);
			mix(stops[index], stops[index + 1], local)
		}
	}
}

/// Unit direction vector for CSS-style gradient degrees (`0°` up, `90°` right, `135°` down-right).
pub(crate) fn gradient_axis(angle_deg: u16) -> egui::Vec2 {
	let rad = f32::from(angle_deg % 360).to_radians();
	egui::vec2(rad.sin(), -rad.cos())
}

/// Paint a smooth 2–5 stop linear gradient across `rect` at `angle_deg` using a lightweight grid.
pub(crate) fn paint_gradient_mesh(
	painter: &egui::Painter,
	rect: egui::Rect,
	stops: &[Color32],
	angle_deg: u16,
) {
	const GRID: usize = 8;
	if !rect.is_positive() || stops.is_empty() {
		return;
	}
	let axis = gradient_axis(angle_deg);
	let half = 0.5 * (axis.x.abs() + axis.y.abs()).max(0.001);
	let mut mesh = egui::Mesh::default();
	let stride = GRID + 1;
	for row in 0..=GRID {
		let v = row as f32 / GRID as f32;
		let y = egui::lerp(rect.top()..=rect.bottom(), v);
		for col in 0..=GRID {
			let u = col as f32 / GRID as f32;
			let x = egui::lerp(rect.left()..=rect.right(), u);
			let proj = ((u - 0.5) * axis.x + (v - 0.5) * axis.y) / (2.0 * half) + 0.5;
			mesh.colored_vertex(egui::pos2(x, y), sample_gradient(stops, proj));
		}
	}
	for row in 0..GRID {
		for col in 0..GRID {
			let i0 = (row * stride + col) as u32;
			let i1 = i0 + 1;
			let i2 = i0 + stride as u32;
			let i3 = i2 + 1;
			mesh.add_triangle(i0, i1, i3);
			mesh.add_triangle(i0, i3, i2);
		}
	}
	painter.add(egui::Shape::mesh(mesh));
}

pub fn primary_color() -> Option<[u8; 3]> {
	let value = PRIMARY_COLOR.load(Ordering::Relaxed);
	(value != 0).then_some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}
pub fn set_primary_color(primary: Option<[u8; 3]>) {
	// The high byte distinguishes custom black from the default accent.
	PRIMARY_COLOR.store(
		primary.map_or(0, |[r, g, b]| u32::from_be_bytes([1, r, g, b])),
		Ordering::Relaxed,
	);
}
/// Shared swatch and direct #RRGGBB input for app, profile and folder colors.
pub fn color_edit(ui: &mut egui::Ui, color: &mut [u8; 3]) -> egui::Response {
	let swatch = ui.color_edit_button_srgb(color);
	let mut value = u32::from_be_bytes([0, color[0], color[1], color[2]]);
	let hex = ui
		.add(
			egui::DragValue::new(&mut value)
				.clip_text(true)
				.range(0..=0xFFFFFF)
				.hexadecimal(6, false, true)
				.prefix("#")
				.custom_parser(|text| parse_hex_color(text).map(f64::from))
				.update_while_editing(false),
		)
		.on_hover_text(crate::i18n::translate(
			"design-color-edit-hex-color-rrggbb-click-to-type-or-paste",
		));
	if hex.changed() {
		let [_, r, g, b] = value.to_be_bytes();
		*color = [r, g, b];
	}
	swatch | hex
}
fn parse_hex_color(text: &str) -> Option<u32> {
	let text = text.trim();
	let text = text.strip_prefix('#').unwrap_or(text);
	if text.len() != 6 || !text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
		return None;
	}
	u32::from_str_radix(text, 16).ok()
}
pub fn variant() -> Variant {
	Variant::from_u8(VARIANT.load(Ordering::Relaxed))
}
/// Select a variant; call [`apply`] afterwards so egui's own widgets follow it.
pub fn set_variant(variant: Variant) {
	VARIANT.store(variant as u8, Ordering::Relaxed);
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Palette {
	/// Window frame: title bar and server rail.
	pub base: Color32,
	/// Channel and member lists.
	pub sidebar: Color32,
	/// Conversation area.
	pub chat: Color32,
	/// Composer, cards, inputs and popovers.
	pub raised: Color32,
	pub hover: Color32,
	pub selected: Color32,
	pub border: Color32,
	/// Headings and author names.
	pub text_strong: Color32,
	pub text: Color32,
	pub muted: Color32,
	pub link: Color32,
	pub accent: Color32,
	pub accent_text: Color32,
	pub positive: Color32,
	pub warning: Color32,
	pub danger: Color32,
	pub mention_bg: Color32,
	pub mention_text: Color32,
	/// Two-stop backdrop gradient (top-left to bottom-right) under translucent surfaces.
	pub backdrop: Option<[Color32; 2]>,
	/// Alias of `chat`, kept for older call sites.
	pub canvas: Color32,
	/// Alias of `sidebar`, kept for older call sites.
	pub surface: Color32,
}
/// Dark themes' default danger red, tuned for red text and outlines on dark surfaces.
const DARK_DANGER: Color32 = rgb(0xef5561);
/// Discord's solid count-badge and LIVE-pill red, deeper so white text stays crisp.
const BADGE_RED: Color32 = rgb(0xd22d39);
impl Palette {
	/// Fill for solid badges and pills carrying white text. A theme's own danger color is
	/// kept; the dark default text red would read washed out as a fill.
	pub fn badge_fill(&self) -> Color32 {
		if self.danger == apply_saturation(DARK_DANGER) {
			apply_saturation(BADGE_RED)
		} else {
			self.danger
		}
	}
	/// Translucent fill for search match highlights, derived from the active warning token.
	pub(crate) fn search_highlight(&self) -> Color32 {
		let [r, g, b, _] = self.warning.to_srgba_unmultiplied();
		Color32::from_rgba_unmultiplied(r, g, b, 85)
	}
}
const fn rgb(value: u32) -> Color32 {
	Color32::from_rgb((value >> 16) as u8, (value >> 8) as u8, value as u8)
}
const fn rgba(value: u32, alpha: u8) -> Color32 {
	Color32::from_rgba_premultiplied(
		((value >> 16) as u8 as u32 * alpha as u32 / 255) as u8,
		((value >> 8) as u8 as u32 * alpha as u32 / 255) as u8,
		(value as u8 as u32 * alpha as u32 / 255) as u8,
		alpha,
	)
}
/// Official Discord Blurple (`#5865F2`), packed for call sites that speak in integer colours.
pub const DEFAULT_PRIMARY_RGB: u32 = 0x5865f2;
pub const DEFAULT_PRIMARY_COLOR: [u8; 3] = [
	(DEFAULT_PRIMARY_RGB >> 16) as u8,
	(DEFAULT_PRIMARY_RGB >> 8) as u8,
	DEFAULT_PRIMARY_RGB as u8,
];
const PRIMARY: Color32 = Color32::from_rgb(
	DEFAULT_PRIMARY_COLOR[0],
	DEFAULT_PRIMARY_COLOR[1],
	DEFAULT_PRIMARY_COLOR[2],
);
const MENTION_BG: Color32 = rgba(DEFAULT_PRIMARY_RGB, 76);
/// MashCord Classic azure accent (`#1A72E8`), preserved for the MashCord preset.
const MASHCORD_PRIMARY_RGB: u32 = 0x1a72e8;
const MASHCORD_PRIMARY: Color32 = rgb(MASHCORD_PRIMARY_RGB);
const MASHCORD_MENTION_BG: Color32 = rgba(MASHCORD_PRIMARY_RGB, 76);

fn discord_dark(
	base: Color32,
	sidebar: Color32,
	chat: Color32,
	raised: Color32,
	hover: Color32,
	selected: Color32,
	border: Color32,
) -> Palette {
	Palette {
		base,
		sidebar,
		chat,
		raised,
		hover,
		selected,
		border,
		text_strong: rgb(0xf2f3f5),
		text: rgb(0xdbdee1),
		muted: rgb(0x949ba4),
		link: rgb(0x00a8fc),
		accent: PRIMARY,
		accent_text: Color32::WHITE,
		positive: rgb(0x23a55a),
		warning: rgb(0xf0b232),
		danger: DARK_DANGER,
		mention_bg: MENTION_BG,
		mention_text: rgb(0xc9cdfb),
		backdrop: None,
		canvas: chat,
		surface: sidebar,
	}
}
fn dark_common(
	base: Color32,
	sidebar: Color32,
	chat: Color32,
	raised: Color32,
	hover: Color32,
	selected: Color32,
	border: Color32,
) -> Palette {
	Palette {
		base,
		sidebar,
		chat,
		raised,
		hover,
		selected,
		border,
		text_strong: rgb(0xededef),
		text: rgb(0xcfcfd4),
		muted: rgb(0x94949c),
		link: rgb(0x54abff),
		accent: MASHCORD_PRIMARY,
		accent_text: Color32::WHITE,
		positive: rgb(0x2fb87a),
		warning: rgb(0xe8a33d),
		danger: DARK_DANGER,
		mention_bg: MASHCORD_MENTION_BG,
		mention_text: rgb(0xbcd9ff),
		backdrop: None,
		canvas: chat,
		surface: sidebar,
	}
}
/// Gradient preset with an opaque border, like the flat presets, for stable fractional-scale edges.
fn gradient(stops: [u32; 2], border: u32) -> Palette {
	let mut p = discord_dark(
		Color32::from_black_alpha(140),
		Color32::from_black_alpha(90),
		Color32::from_black_alpha(90),
		Color32::from_black_alpha(120),
		Color32::from_white_alpha(18),
		Color32::from_white_alpha(34),
		rgb(border),
	);
	p.text = rgb(0xe6eaf2);
	p.muted = rgb(0xafb6c4);
	p.backdrop = Some([rgb(stops[0]), rgb(stops[1])]);
	p
}
/// Resolve a built-in preset with the current accent, before extension overrides or surface blending.
pub fn builtin_colors(dark: bool, variant: Variant) -> Palette {
	let palette = match variant {
		Variant::Standard if dark => discord_dark(
			rgb(0x121214),
			rgb(0x1a1a1e),
			rgb(0x202024),
			rgb(0x27272c),
			rgb(0x2d2d33),
			rgb(0x35353c),
			rgb(0x323238),
		),
		Variant::Standard => Palette {
			base: rgb(0xe3e5e8),
			sidebar: rgb(0xf2f3f5),
			chat: Color32::WHITE,
			raised: rgb(0xebedef),
			hover: rgb(0xdfe1e5),
			selected: rgb(0xd4d7dc),
			border: rgb(0xd8dade),
			text_strong: rgb(0x060607),
			text: rgb(0x2e3338),
			muted: rgb(0x5c5e66),
			link: rgb(0x006ce7),
			accent: PRIMARY,
			accent_text: Color32::WHITE,
			positive: rgb(0x23a55a),
			warning: rgb(0xc8860f),
			danger: rgb(0xda373c),
			mention_bg: rgba(DEFAULT_PRIMARY_RGB, 56),
			mention_text: rgb(0x3c45a5),
			backdrop: None,
			canvas: Color32::WHITE,
			surface: rgb(0xf2f3f5),
		},
		Variant::Ash => discord_dark(
			rgb(0x1e1f22),
			rgb(0x2b2d31),
			rgb(0x313338),
			rgb(0x383a40),
			rgb(0x3c3f45),
			rgb(0x43464d),
			rgb(0x3f4147),
		),
		Variant::Onyx => discord_dark(
			Color32::BLACK,
			rgb(0x070709),
			rgb(0x0c0c0e),
			rgb(0x141418),
			rgb(0x19191e),
			rgb(0x232329),
			rgb(0x1e1e24),
		),
		Variant::MashCord if dark => dark_common(
			rgb(0x0e0e10),
			rgb(0x141416),
			rgb(0x18181b),
			rgb(0x202023),
			rgb(0x242427),
			rgb(0x2e2e32),
			rgb(0x27272a),
		),
		Variant::MashCord => Palette {
			base: rgb(0xe4e4e7),
			sidebar: rgb(0xf2f2f4),
			chat: Color32::WHITE,
			raised: rgb(0xebebee),
			hover: rgb(0xe8e8eb),
			selected: rgb(0xdadade),
			border: rgb(0xe0e0e4),
			text_strong: rgb(0x0f0f11),
			text: rgb(0x2f2f34),
			muted: rgb(0x62626a),
			link: rgb(0x0b63d6),
			accent: MASHCORD_PRIMARY,
			accent_text: Color32::WHITE,
			positive: rgb(0x1c9c63),
			warning: rgb(0xc8860f),
			danger: rgb(0xd23742),
			mention_bg: MASHCORD_MENTION_BG,
			mention_text: rgb(0x14508f),
			backdrop: None,
			canvas: Color32::WHITE,
			surface: rgb(0xf2f2f4),
		},
		Variant::Slate => dark_common(
			rgb(0x1b1f2a),
			rgb(0x262b38),
			rgb(0x2c3140),
			rgb(0x343a4b),
			rgb(0x313747),
			rgb(0x3d4456),
			rgb(0x3a4152),
		),
		Variant::Nightfall => gradient([0x35519f, 0x1b1440], 0x2f3451),
		Variant::Ember => gradient([0x8c2340, 0x140609], 0x41262e),
		Variant::Verdant => gradient([0x2b6350, 0x081a15], 0x283934),
		Variant::Afterglow => gradient([0xd9663c, 0x35205e], 0x5b3b40),
		Variant::CustomGradient => {
			let custom = custom_gradient();
			let stops = custom_gradient_stops(&custom);
			let first = *stops.first().unwrap_or(&rgb(0x5865f2));
			let last = *stops.last().unwrap_or(&rgb(0x1b1440));
			let border = mix(sample_gradient(&stops, 0.5), rgb(0x1c1c22), 0.55);
			let mut p = discord_dark(
				Color32::from_black_alpha(140),
				Color32::from_black_alpha(90),
				Color32::from_black_alpha(90),
				Color32::from_black_alpha(120),
				Color32::from_white_alpha(18),
				Color32::from_white_alpha(34),
				border,
			);
			p.text = rgb(0xe6eaf2);
			p.muted = rgb(0xafb6c4);
			p.backdrop = Some([first, last]);
			p
		}
	};
	customize(palette, primary_color())
}
#[derive(Clone, Copy)]
struct ExtensionPalette {
	colors: [Option<Color32>; 18],
	backdrop: Option<[Color32; 2]>,
	background: Option<extensions::Background>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
struct PaletteCacheKey {
	variant: Variant,
	primary: u32,
	saturation: u8,
	high_contrast: bool,
	custom_gradient_rev: u64,
	extension_theme_rev: u64,
	css_rev: u64,
}
#[derive(Clone, Copy)]
struct PaletteCacheEntry {
	key: PaletteCacheKey,
	resolved: Palette,
	control: Palette,
}
#[derive(Clone, Copy)]
struct StyleCacheEntry {
	extension_theme_rev: u64,
	css_rev: u64,
	style: extensions::ThemeStyle,
}
/// Static or frame-animated theme background decoded off the UI thread.
#[derive(Clone)]
pub enum ThemeBackground {
	Static(std::sync::Arc<egui::ColorImage>),
	Animated(std::sync::Arc<crate::avatars::GifFrames>),
}

impl ThemeBackground {
	pub fn first_frame(&self) -> Option<&std::sync::Arc<egui::ColorImage>> {
		match self {
			Self::Static(image) => Some(image),
			Self::Animated(frames) => frames.first().map(|(_, image)| image),
		}
	}

	pub fn is_animated(&self) -> bool {
		matches!(self, Self::Animated(frames) if frames.len() > 1)
	}

	pub fn resolution(&self) -> [usize; 2] {
		self.first_frame()
			.map_or([0, 0], |image| image.resolution())
	}

	pub fn first_frame_bytes(&self) -> usize {
		self.first_frame()
			.map_or(0, |image| image.pixels().len().saturating_mul(4))
	}

	pub fn ptr_eq(&self, other: &Self) -> bool {
		match (self, other) {
			(Self::Static(a), Self::Static(b)) => std::sync::Arc::ptr_eq(a, b),
			(Self::Animated(a), Self::Animated(b)) => std::sync::Arc::ptr_eq(a, b),
			_ => false,
		}
	}
}

impl From<std::sync::Arc<egui::ColorImage>> for ThemeBackground {
	fn from(image: std::sync::Arc<egui::ColorImage>) -> Self {
		Self::Static(image)
	}
}

struct BackgroundTexture {
	media: ThemeBackground,
	texture: egui::TextureHandle,
	total: std::time::Duration,
	started: std::time::Instant,
	next_upload: std::time::Instant,
	frame: usize,
}

const BACKGROUND_ANIMATION_INTERVAL: std::time::Duration = std::time::Duration::from_millis(33);

/// Whether the root viewport is focused and visible (neither minimized nor occluded).
pub(crate) fn viewport_active(ctx: &egui::Context) -> bool {
	ctx.input(|input| {
		input.focused
			&& input.viewport().minimized != Some(true)
			&& input.viewport().occluded != Some(true)
	})
}

/// Whether an animated theme background is actively advancing in a focused, visible window.
pub fn animated_background_active(ctx: &egui::Context) -> bool {
	if crate::power_modules::reduced_motion(ctx) || !viewport_active(ctx) {
		return false;
	}
	BACKGROUND_IMAGE.with(|image| {
		image
			.borrow()
			.as_ref()
			.is_some_and(|slot| slot.media.is_animated() && !slot.total.is_zero())
	})
}

impl BackgroundTexture {
	fn advance(&mut self, ctx: &egui::Context) {
		let ThemeBackground::Animated(frames) = &self.media else {
			return;
		};
		if frames.len() <= 1 || self.total.is_zero() {
			return;
		}
		if crate::power_modules::reduced_motion(ctx) || !viewport_active(ctx) {
			// Keep the current frame frozen on the GPU so focus loss/regain incurs zero uploads.
			return;
		}
		let now = std::time::Instant::now();
		let total_ns = self.total.as_nanos().max(1);
		let mut elapsed = std::time::Duration::from_nanos(
			(now.saturating_duration_since(self.started).as_nanos() % total_ns) as u64,
		);
		let mut target = 0usize;
		let mut remaining = frames[0].0;
		for (index, (delay, _)) in frames.iter().enumerate() {
			if elapsed < *delay {
				target = index;
				remaining = delay.saturating_sub(elapsed);
				break;
			}
			elapsed = elapsed.saturating_sub(*delay);
		}
		if target != self.frame && now >= self.next_upload {
			let next = frames[target].1.clone();
			if self.texture.resolution() == next.resolution() {
				self.texture
					.set_partial([0, 0], next, egui::TextureOptions::LINEAR);
			} else {
				self.texture.set(next, egui::TextureOptions::LINEAR);
			}
			self.frame = target;
			self.next_upload = now + BACKGROUND_ANIMATION_INTERVAL;
		}
		let wait = if target != self.frame {
			self.next_upload
				.saturating_duration_since(now)
				.max(BACKGROUND_ANIMATION_INTERVAL)
		} else {
			remaining
				.max(self.next_upload.saturating_duration_since(now))
				.max(BACKGROUND_ANIMATION_INTERVAL)
		};
		ctx.request_repaint_after(wait);
	}
}

thread_local! {
	static EXTENSION_THEME: std::cell::Cell<Option<[ExtensionPalette; 2]>> = const { std::cell::Cell::new(None) };
	static EXTENSION_THEME_REV: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
	static EXTENSION_STYLE: std::cell::Cell<extensions::ThemeStyle> = std::cell::Cell::new(extensions::ThemeStyle::default());
	static STYLE_CACHE: std::cell::Cell<Option<StyleCacheEntry>> = const { std::cell::Cell::new(None) };
	static WINDOW_EFFECTS: std::cell::Cell<(bool, u8, u8)> = const { std::cell::Cell::new((false, 15, 50)) };
	static BACKGROUND_IMAGE: std::cell::RefCell<Option<BackgroundTexture>> = const { std::cell::RefCell::new(None) };
	static PALETTE_CACHE: std::cell::RefCell<[Option<PaletteCacheEntry>; 2]> = const { std::cell::RefCell::new([None, None]) };
}

fn effective_style() -> extensions::ThemeStyle {
	let extension_theme_rev = EXTENSION_THEME_REV.get();
	let css_rev = crate::css_theme::active_css_revision();
	if let Some(cached) = STYLE_CACHE.get()
		&& cached.extension_theme_rev == extension_theme_rev
		&& cached.css_rev == css_rev
	{
		return cached.style;
	}
	let mut style = EXTENSION_STYLE.get();
	crate::css_theme::apply_active_style(&mut style);
	STYLE_CACHE.set(Some(StyleCacheEntry {
		extension_theme_rev,
		css_rev,
		style,
	}));
	style
}

/// Transparency always covers every surface: rail, sidebars, headers, chat and composer.
pub fn set_window_effects(enabled: bool, transparency: u8, blur: u8) {
	WINDOW_EFFECTS.set((enabled, transparency.min(100), blur.min(100)));
}

pub fn default_window_effects() -> (bool, u8, u8) {
	WINDOW_EFFECTS.get()
}

/// Relative glyph scale shared by standard icon controls. Custom paint/layout geometry is unchanged.
pub fn icon_scale() -> f32 {
	f32::from(effective_style().icon_size.unwrap_or(20)) / 20.0
}

pub fn window_effects() -> (bool, u8, u8) {
	let defaults = default_window_effects();
	if !defaults.0 {
		return defaults;
	}
	let style = effective_style();
	(
		defaults.0 && style.transparency_blur.unwrap_or(true),
		style.transparency.unwrap_or(defaults.1),
		style.blur.unwrap_or(defaults.2),
	)
}
const THEME_FIELDS: [&str; 18] = [
	"base",
	"sidebar",
	"chat",
	"raised",
	"hover",
	"selected",
	"border",
	"text_strong",
	"text",
	"muted",
	"link",
	"accent",
	"accent_text",
	"positive",
	"warning",
	"danger",
	"mention_bg",
	"mention_text",
];
fn extension_palette(theme: &extensions::ThemePalette) -> Option<ExtensionPalette> {
	let color = |text: &str| {
		extensions::parse_color(text)
			.ok()
			.map(|[r, g, b, a]| Color32::from_rgba_unmultiplied(r, g, b, a))
	};
	let mut colors = [None; 18];
	for (name, value) in &theme.colors {
		let index = THEME_FIELDS.iter().position(|field| *field == name)?;
		colors[index] = Some(color(value)?);
	}
	let backdrop = match &theme.backdrop {
		Some([a, b]) => Some([color(a)?, color(b)?]),
		None => None,
	};
	Some(ExtensionPalette {
		colors,
		backdrop,
		background: theme.background,
	})
}
/// Install color and native control overrides; malformed themes reset to built-in appearance.
/// Call [`apply`] after changing this value. No parsing or allocation runs while drawing.
pub fn set_extension_theme(theme: Option<&extensions::Theme>) {
	let theme = theme.filter(|theme| theme.validate().is_ok());
	let palettes = theme.and_then(|theme| {
		Some([
			extension_palette(&theme.light)?,
			extension_palette(&theme.dark)?,
		])
	});
	EXTENSION_THEME.set(palettes);
	EXTENSION_THEME_REV.set(EXTENSION_THEME_REV.get().wrapping_add(1));
	EXTENSION_STYLE.set(theme.map_or_else(extensions::ThemeStyle::default, |theme| theme.style));
	if theme.is_none() {
		BACKGROUND_IMAGE.with(|image| *image.borrow_mut() = None);
	}
}

/// Upload only a changed worker-decoded image or animation; slider changes reuse the texture.
pub fn set_background_image(ctx: &egui::Context, image: Option<ThemeBackground>) {
	BACKGROUND_IMAGE.with(|current| {
		let mut current = current.borrow_mut();
		if let Some(media) = image {
			let Some(first) = media.first_frame() else {
				*current = None;
				return;
			};
			let max_side = ctx.input(|input| input.max_texture_side);
			if first
				.resolution()
				.iter()
				.any(|side| *side == 0 || *side > max_side)
			{
				*current = None;
				return;
			}
			if current.as_ref().is_some_and(|old| old.media.ptr_eq(&media)) {
				return;
			}
			let total = match &media {
				ThemeBackground::Static(_) => std::time::Duration::ZERO,
				ThemeBackground::Animated(frames) => frames
					.iter()
					.fold(std::time::Duration::ZERO, |acc, (delay, _)| {
						acc.saturating_add(*delay)
					}),
			};
			let now = std::time::Instant::now();
			let texture = ctx.load_texture(
				"theme-background",
				first.clone(),
				egui::TextureOptions::LINEAR,
			);
			*current = Some(BackgroundTexture {
				media,
				texture,
				total,
				started: now,
				next_upload: now,
				frame: 0,
			});
		} else {
			*current = None;
		}
	});
}

pub fn has_window_background(ui: &egui::Ui) -> bool {
	BACKGROUND_IMAGE.with(|image| image.borrow().is_some())
		&& EXTENSION_THEME.get().is_some_and(|palettes| {
			palettes[usize::from(ui.visuals().dark_mode)]
				.background
				.unwrap_or_default()
				.target == extensions::BackgroundTarget::Window
		})
}

#[derive(Clone, Copy)]
pub enum ImageSection {
	TopBar,
	ServerList,
	ChannelList,
	MessageList,
	MemberList,
	Composer,
}

/// Cover one window image with a section surface. Only the surface changes opacity.
pub fn section_surface(ui: &egui::Ui, color: Color32, section: ImageSection) -> Color32 {
	let (enabled, transparency, _) = window_effects();
	if !has_window_background(ui) {
		return color;
	}
	let Some(sections) = EXTENSION_THEME.get().and_then(|palettes| {
		palettes[usize::from(ui.visuals().dark_mode)]
			.background?
			.sections
	}) else {
		return color;
	};
	let mut opacity = match section {
		ImageSection::TopBar => sections.top_bar,
		ImageSection::ServerList => sections.server_list,
		ImageSection::ChannelList => sections.channel_list,
		ImageSection::MessageList => sections.message_list,
		ImageSection::MemberList => sections.member_list,
		ImageSection::Composer => sections.composer,
	};
	if enabled {
		opacity = (u16::from(opacity) * u16::from(100 - transparency) / 100) as u8;
	}
	let [r, g, b, _] = color.to_srgba_unmultiplied();
	Color32::from_rgba_unmultiplied(r, g, b, (u16::from(opacity) * 255 / 100) as u8)
}

fn scale_color_opacity(color: Color32, opacity: f32) -> Color32 {
	let [r, g, b, a] = color.to_srgba_unmultiplied();
	let scaled = (f32::from(a) * opacity.clamp(0.0, 1.0))
		.round()
		.clamp(0.0, 255.0) as u8;
	Color32::from_rgba_unmultiplied(r, g, b, scaled)
}

/// Apply an active Custom CSS per-surface fill/opacity override to a single painted surface color,
/// isolated strictly to `surface`.
pub fn apply_surface_color(
	ui: &egui::Ui,
	base: Color32,
	surface: crate::css_theme::SurfaceKind,
) -> Color32 {
	let Some(ov) = crate::css_theme::surface_override(surface, ui.visuals().dark_mode) else {
		return base;
	};
	let mut color = ov.background.unwrap_or(base);
	if let Some(opacity) = ov.opacity {
		color = scale_color_opacity(color, opacity);
	}
	color
}

fn apply_surface_override_raw(
	dark: bool,
	border_fallback: Color32,
	mut frame: egui::Frame,
	surface: crate::css_theme::SurfaceKind,
) -> egui::Frame {
	let Some(ov) = crate::css_theme::surface_override(surface, dark) else {
		return frame;
	};
	if let Some(bg) = ov.background {
		frame.fill = bg;
	}
	if let Some(opacity) = ov.opacity
		&& frame.fill != Color32::TRANSPARENT
	{
		frame.fill = scale_color_opacity(frame.fill, opacity);
	}
	if ov.border_color.is_some() || ov.border_width.is_some() {
		let fallback_width = if frame.stroke.width > 0.0 {
			frame.stroke.width
		} else {
			1.0
		};
		let width = ov.border_width.unwrap_or(fallback_width);
		let fallback_color = if frame.stroke.color != Color32::TRANSPARENT {
			frame.stroke.color
		} else {
			border_fallback
		};
		let color = ov.border_color.unwrap_or(fallback_color);
		frame.stroke = Stroke::new(width, color);
	}
	if let Some(radius) = ov.border_radius {
		frame.corner_radius = egui::CornerRadius::same(radius);
	}
	frame
}

/// Apply an active Custom CSS per-surface override onto `frame` without altering layout margins
/// or leaking into sibling panels.
pub fn apply_surface_override(
	ui: &egui::Ui,
	frame: egui::Frame,
	surface: crate::css_theme::SurfaceKind,
) -> egui::Frame {
	apply_surface_override_raw(ui.visuals().dark_mode, palette(ui).border, frame, surface)
}

/// Context-level variant of [`apply_surface_override`] for modals and frames built from `&Context`.
pub fn apply_surface_override_for(
	ctx: &egui::Context,
	frame: egui::Frame,
	surface: crate::css_theme::SurfaceKind,
) -> egui::Frame {
	let dark = ctx.theme() == egui::Theme::Dark;
	apply_surface_override_raw(dark, palette_for(ctx).border, frame, surface)
}

/// Opacity of the conversation surface; below 255 the desktop or an image shows through.
pub fn chat_alpha(ui: &egui::Ui) -> u8 {
	section_surface(ui, window_palette(ui).chat, ImageSection::MessageList).a()
}

/// Message cards sit on an already-painted chat surface. Opaque chat lifts the card a step
/// away from the conversation. Translucent chat gets a thin frosted coat instead, so nested
/// cards and answer rows stay distinguishable without covering the background again.
pub fn message_card_fill(ui: &egui::Ui, color: Color32) -> Color32 {
	let alpha = chat_alpha(ui);
	let dark = ui.visuals().dark_mode;
	if alpha == 255 {
		return card_lift(dark, color);
	}
	let [r, g, b, _] = color.to_srgba_unmultiplied();
	let tone = if dark {
		mix(Color32::from_rgb(r, g, b), Color32::WHITE, 0.55)
	} else {
		Color32::from_rgb(r, g, b)
	};
	tone.gamma_multiply(f32::from(16 + u16::from(alpha) * 8 / 255) / 255.0)
}

/// Moves an opaque card fill slightly away from the conversation colour.
fn card_lift(dark: bool, color: Color32) -> Color32 {
	if dark {
		mix(color, Color32::WHITE, 0.03)
	} else {
		mix(color, Color32::BLACK, 0.015)
	}
}

/// Opaque card fill for containers that must not let translucent chat show through.
pub fn opaque_card_fill(ui: &egui::Ui, color: Color32) -> Color32 {
	card_lift(ui.visuals().dark_mode, color)
}

/// Edge for message cards: the palette border on opaque chat, a hairline on glass.
pub fn message_card_stroke(ui: &egui::Ui) -> Stroke {
	if chat_alpha(ui) == 255 {
		Stroke::new(1.0, palette(ui).border)
	} else {
		hairline(ui)
	}
}

/// Surface underneath a message card or fenced code block.
#[derive(Clone, Copy)]
pub(crate) enum MessageCardSurface {
	Opaque,
	Conversation,
}

impl MessageCardSurface {
	pub(crate) fn fill(self, ui: &egui::Ui, color: Color32) -> Color32 {
		match self {
			Self::Opaque => color,
			Self::Conversation => message_card_fill(ui, color),
		}
	}
}

/// Controls floating on a see-through conversation become frosted glass with a hairline
/// edge: always denser than the surface behind them, so text stays legible at any setting.
pub fn glass(ui: &egui::Ui, color: Color32) -> (Color32, Stroke) {
	let behind = u16::from(chat_alpha(ui));
	if behind == 255 {
		return (color, Stroke::NONE);
	}
	let alpha = behind + (255 - behind) * 9 / 20;
	let [r, g, b, _] = color.to_srgba_unmultiplied();
	(
		Color32::from_rgba_unmultiplied(r, g, b, alpha as u8),
		hairline(ui),
	)
}

/// The faint edge that outlines glass and see-through cards.
fn hairline(ui: &egui::Ui) -> Stroke {
	Stroke::new(
		1.0,
		if ui.visuals().dark_mode {
			Color32::from_white_alpha(18)
		} else {
			Color32::from_black_alpha(18)
		},
	)
}

/// A [`glass`] frame whose hairline sits inside `margin`, so see-through and opaque surfaces
/// keep the same size and the composer stays level with the account card.
pub fn glass_frame(ui: &egui::Ui, color: Color32, margin: egui::Margin) -> egui::Frame {
	let (fill, edge) = glass(ui, color);
	let inset = edge.width as i8;
	egui::Frame::new()
		.fill(fill)
		.stroke(edge)
		.inner_margin(egui::Margin {
			left: margin.left - inset,
			right: margin.right - inset,
			top: margin.top - inset,
			bottom: margin.bottom - inset,
		})
}

/// Whether every chrome section must paint only its own surface. Translucent coats stack, so
/// under a window image or desktop transparency no shared column fill may sit beneath them;
/// otherwise the title bar, rail and account strip would each show a different opacity.
pub fn layered_sections(ui: &egui::Ui) -> bool {
	let (enabled, transparency, _) = window_effects();
	has_window_background(ui) || (enabled && transparency > 0)
}

/// Fill the notches outside a rounded corner at `corner`, for surfaces that cannot paint a
/// shared coat underneath. `inward` points from the corner into the rounded rect.
pub fn paint_corner_notch(
	painter: &egui::Painter,
	corner: egui::Pos2,
	inward: egui::Vec2,
	radius: f32,
	color: Color32,
) {
	const STEPS: usize = 8;
	let center = corner + inward * radius;
	// A fan from the square corner covers the concave notch without overlapping the arc.
	let mut points = vec![corner];
	points.extend((0..=STEPS).map(|step| {
		let angle = std::f32::consts::FRAC_PI_2 * step as f32 / STEPS as f32;
		center - egui::vec2(inward.x * angle.cos(), inward.y * angle.sin()) * radius
	}));
	painter.add(egui::Shape::convex_polygon(points, color, Stroke::NONE));
}

/// Fill and edge of the account card. With layered sections a second coat would make the card
/// denser than the rail beside it, so it adds none and is outlined by a hairline instead;
/// opaque chrome keeps the raised card.
pub fn account_card_surface(ui: &egui::Ui) -> (Color32, Stroke) {
	if layered_sections(ui) {
		(Color32::TRANSPARENT, hairline(ui))
	} else {
		(palette(ui).raised, Stroke::NONE)
	}
}

pub fn has_section_background(ui: &egui::Ui) -> bool {
	has_window_background(ui)
		&& EXTENSION_THEME.get().is_some_and(|palettes| {
			palettes[usize::from(ui.visuals().dark_mode)]
				.background
				.is_some_and(|background| background.sections.is_some())
		})
}

/// Keep large hover rows translucent over a shared background image.
pub fn row_highlight(ui: &egui::Ui, color: Color32, strength: f32) -> Color32 {
	if has_section_background(ui) {
		let [r, g, b, _] = color.to_srgba_unmultiplied();
		Color32::from_rgba_unmultiplied(r, g, b, 48)
	} else {
		color.gamma_multiply(strength)
	}
}

/// A message-area image sits above the chat surface and below message content.
pub fn paint_chat_background(ui: &egui::Ui, rect: egui::Rect) {
	let background = EXTENSION_THEME
		.get()
		.and_then(|palettes| palettes[usize::from(ui.visuals().dark_mode)].background)
		.unwrap_or_default();
	if background.target != extensions::BackgroundTarget::Chat {
		return;
	}
	BACKGROUND_IMAGE.with(|image| {
		if let Some(slot) = image.borrow_mut().as_mut() {
			slot.advance(ui.ctx());
			paint_background_image(
				ui.painter(),
				rect,
				&slot.texture,
				translucent_background(background),
			);
		}
	});
}

// Only app backgrounds follow desktop transparency; editor thumbnails stay unchanged.
fn translucent_background(mut background: extensions::Background) -> extensions::Background {
	let (enabled, transparency, _) = window_effects();
	if enabled {
		background.opacity =
			(u16::from(background.opacity) * u16::from(100 - transparency) / 100) as u8;
	}
	background
}

/// Draw a centered static image without changing its aspect ratio.
pub fn paint_background_image(
	painter: &egui::Painter,
	rect: egui::Rect,
	texture: &egui::TextureHandle,
	background: extensions::Background,
) {
	if rect.width() <= 0.0 || rect.height() <= 0.0 || background.opacity == 0 {
		return;
	}
	let size = texture.resolution_vec2();
	let ratio = rect.size() / size;
	let scale = match background.fit {
		extensions::BackgroundFit::Cover => ratio.x.max(ratio.y),
		extensions::BackgroundFit::Contain => ratio.x.min(ratio.y),
	};
	let image_rect = egui::Rect::from_center_size(rect.center(), size * scale);
	painter
		.with_clip_rect(rect.intersect(painter.clip_rect()))
		.image(
			texture.id(),
			image_rect,
			egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
			Color32::from_white_alpha((u16::from(background.opacity) * 255 / 100) as u8),
		);
}

/// Centred UV rectangle of a `source`-sized image that covers `target` without distortion.
/// Returns the full `[0, 1]` UV rect if any input dimension is non-positive or non-finite.
pub(crate) fn cover_uv(source: egui::Vec2, target: egui::Vec2) -> egui::Rect {
	if !source.x.is_finite()
		|| !source.y.is_finite()
		|| !target.x.is_finite()
		|| !target.y.is_finite()
		|| source.x <= 0.0
		|| source.y <= 0.0
		|| target.x <= 0.0
		|| target.y <= 0.0
	{
		return egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
	}
	let scale = (target.x / source.x).max(target.y / source.y);
	let uv_size = egui::vec2(
		(target.x / (source.x * scale)).min(1.0),
		(target.y / (source.y * scale)).min(1.0),
	);
	egui::Rect::from_center_size(egui::pos2(0.5, 0.5), uv_size)
}

/// Largest centred rectangle of `source`'s aspect ratio that fits inside `container`.
/// Returns `container` unchanged if any dimension is non-positive or non-finite.
pub(crate) fn fit_rect(container: egui::Rect, source: egui::Vec2) -> egui::Rect {
	if !source.x.is_finite()
		|| !source.y.is_finite()
		|| !container.width().is_finite()
		|| !container.height().is_finite()
		|| source.x <= 0.0
		|| source.y <= 0.0
		|| container.width() <= 0.0
		|| container.height() <= 0.0
	{
		return container;
	}
	let scale = (container.width() / source.x).min(container.height() / source.y);
	egui::Rect::from_center_size(container.center(), source * scale)
}

fn recolor(mut palette: Palette, theme: ExtensionPalette) -> Palette {
	for (destination, color) in [
		&mut palette.base,
		&mut palette.sidebar,
		&mut palette.chat,
		&mut palette.raised,
		&mut palette.hover,
		&mut palette.selected,
		&mut palette.border,
		&mut palette.text_strong,
		&mut palette.text,
		&mut palette.muted,
		&mut palette.link,
		&mut palette.accent,
		&mut palette.accent_text,
		&mut palette.positive,
		&mut palette.warning,
		&mut palette.danger,
		&mut palette.mention_bg,
		&mut palette.mention_text,
	]
	.into_iter()
	.zip(theme.colors)
	{
		if let Some(color) = color {
			*destination = color;
		}
	}
	palette.backdrop = theme.backdrop;
	palette.canvas = palette.chat;
	palette.surface = palette.sidebar;
	if theme.colors[ACCENT_FIELD].is_some() {
		let surface = palette
			.backdrop
			.map_or(palette.chat.to_opaque(), |[top, bottom]| {
				mix(top, bottom, 0.5).to_opaque()
			})
			.blend(palette.chat);
		let accent = surface.blend(palette.accent);
		if theme.colors[ACCENT_TEXT_FIELD].is_none() {
			palette.accent_text = contrast_text(accent);
		}
		if theme.colors[MENTION_BG_FIELD].is_none() {
			palette.mention_bg = palette.accent.gamma_multiply(76.0 / 255.0);
		}
		if theme.colors[MENTION_TEXT_FIELD].is_none() {
			palette.mention_text = readable_tint(accent, surface);
		}
	}
	palette
}
/// Indices in [`THEME_FIELDS`] whose defaults follow `accent`.
const ACCENT_FIELD: usize = 11;
const ACCENT_TEXT_FIELD: usize = 12;
const MENTION_BG_FIELD: usize = 16;
const MENTION_TEXT_FIELD: usize = 17;
/// Whether the active community theme brings its own accent for this mode. Such a theme
/// replaces the user's primary colour instead of being tinted by it.
pub fn theme_sets_accent(dark: bool) -> bool {
	EXTENSION_THEME
		.get()
		.is_some_and(|palettes| palettes[usize::from(dark)].colors[ACCENT_FIELD].is_some())
		|| crate::css_theme::active_sets_accent(dark)
}
/// Applies saturation scaling to chromatic roles on `palette` while preserving WCAG AA contrast.
pub(crate) fn apply_palette_saturation(mut palette: Palette, percent: u8) -> Palette {
	if percent >= model::power_modules::MAX_SATURATION_PERCENT {
		return palette;
	}
	palette.accent = apply_saturation_at(palette.accent, percent);
	palette.accent_text = contrast_text(palette.accent);
	palette.link = apply_saturation_at(palette.link, percent);
	palette.positive = apply_saturation_at(palette.positive, percent);
	palette.warning = apply_saturation_at(palette.warning, percent);
	palette.danger = apply_saturation_at(palette.danger, percent);
	palette.mention_bg = apply_saturation_at(palette.mention_bg, percent);
	palette.mention_text = apply_saturation_at(palette.mention_text, percent);
	palette.backdrop = palette
		.backdrop
		.map(|stops| stops.map(|stop| apply_saturation_at(stop, percent)));
	let surface = palette
		.backdrop
		.map_or(palette.chat.to_opaque(), |[top, bottom]| {
			mix(top, bottom, 0.5).to_opaque().blend(palette.chat)
		});
	let fallback = palette.text_strong;
	for token in [&mut palette.link, &mut palette.mention_text] {
		*token = ensure_contrast(*token, surface, fallback);
	}
	palette
}

/// Boosts text, muted, link, and border contrast when Accessibility High Contrast is enabled.
pub(crate) fn apply_high_contrast(mut palette: Palette, dark: bool) -> Palette {
	let strong = if dark { Color32::WHITE } else { Color32::BLACK };
	palette.text_strong = strong;
	palette.text = mix(palette.text, strong, 0.72);
	palette.muted = mix(palette.muted, strong, 0.45);
	palette.border = mix(palette.border.to_opaque(), strong, 0.55);
	let surface = palette.chat.to_opaque();
	palette.link = ensure_contrast(mix(palette.link, strong, 0.25), surface, strong);
	palette.mention_text = ensure_contrast(palette.mention_text, surface, strong);
	palette.accent_text = contrast_text(palette.accent);
	palette
}

fn palette_cache_key(variant: Variant) -> PaletteCacheKey {
	PaletteCacheKey {
		variant,
		primary: PRIMARY_COLOR.load(Ordering::Relaxed),
		saturation: saturation_percent(),
		high_contrast: high_contrast(),
		custom_gradient_rev: CUSTOM_GRADIENT_REV.load(Ordering::Acquire),
		extension_theme_rev: EXTENSION_THEME_REV.get(),
		css_rev: crate::css_theme::active_css_revision(),
	}
}

/// Resolve theme and accent colors before applying desktop opacity.
fn compute_resolved_colors(dark: bool, variant: Variant) -> Palette {
	let mut palette = builtin_colors(dark, variant);
	let mut themed_accent = false;
	if let Some(palettes) = EXTENSION_THEME.get() {
		let theme = palettes[usize::from(dark)];
		themed_accent = theme.colors[ACCENT_FIELD].is_some();
		palette = recolor(palette, theme);
	}
	if !themed_accent {
		palette = customize(palette, primary_color());
	}
	crate::css_theme::apply_active_overlay(&mut palette, dark);
	palette = apply_palette_saturation(palette, saturation_percent());
	if high_contrast() {
		palette = apply_high_contrast(palette, dark);
	}
	palette
}

fn cached_palette(dark: bool, variant: Variant, control: bool) -> Palette {
	let slot = usize::from(dark);
	let key = palette_cache_key(variant);
	if let Some(cached) = PALETTE_CACHE.with(|cache| {
		cache.borrow()[slot]
			.filter(|entry| entry.key == key)
			.map(|entry| {
				if control {
					entry.control
				} else {
					entry.resolved
				}
			})
	}) {
		return cached;
	}
	let resolved = compute_resolved_colors(dark, variant);
	let control_palette = opaque_surfaces(resolved);
	// Only populate the cache if no concurrent global revision change raced with resolution.
	if palette_cache_key(variant) == key {
		PALETTE_CACHE.with(|cache| {
			cache.borrow_mut()[slot] = Some(PaletteCacheEntry {
				key,
				resolved,
				control: control_palette,
			});
		});
	}
	if control { control_palette } else { resolved }
}

fn resolved_colors(dark: bool, variant: Variant) -> Palette {
	cached_palette(dark, variant, false)
}
pub fn colors(dark: bool, variant: Variant) -> Palette {
	let mut palette = resolved_colors(dark, variant);
	let (enabled, transparency, _) = window_effects();
	if enabled && transparency > 0 {
		let alpha = 100 - u16::from(transparency);
		for surface in [
			&mut palette.base,
			&mut palette.sidebar,
			&mut palette.chat,
			&mut palette.raised,
			&mut palette.canvas,
			&mut palette.surface,
		] {
			let [r, g, b, a] = surface.to_srgba_unmultiplied();
			*surface = Color32::from_rgba_unmultiplied(r, g, b, (u16::from(a) * alpha / 100) as u8);
		}
		palette.backdrop = palette.backdrop.map(|stops| {
			stops.map(|color| {
				let [r, g, b, a] = color.to_srgba_unmultiplied();
				Color32::from_rgba_unmultiplied(r, g, b, (u16::from(a) * alpha / 100) as u8)
			})
		});
	}
	palette
}

/// High-contrast foreground (white or black) against an opaque `background`,
/// preferring white whenever it clears WCAG AA (4.5:1) and otherwise using black.
pub(crate) fn contrast_text(background: Color32) -> Color32 {
	if contrast(Color32::WHITE, background) >= 4.5 {
		Color32::WHITE
	} else {
		Color32::BLACK
	}
}

fn customize(mut palette: Palette, primary: Option<[u8; 3]>) -> Palette {
	if let Some([r, g, b]) = primary {
		palette.accent = Color32::from_rgb(r, g, b);
		palette.accent_text = contrast_text(palette.accent);
		// Mention pills tint with the user's accent too, not just the default house colour.
		palette.mention_bg = palette.accent.gamma_multiply(76.0 / 255.0);
		palette.mention_text = readable_tint(palette.accent, palette.chat);
	}
	palette
}
/// Whichever of a light or dark tint of `base` reads better against `background`.
pub(crate) fn readable_tint(base: Color32, background: Color32) -> Color32 {
	let light = base.lerp_to_gamma(Color32::WHITE, 0.55);
	let dark = base.lerp_to_gamma(Color32::BLACK, 0.45);
	if contrast(light, background) >= contrast(dark, background) {
		light
	} else {
		dark
	}
}
pub(crate) fn theme_preview_palette(ui: &egui::Ui, theme: &extensions::Theme) -> Palette {
	let base = builtin_colors(ui.visuals().dark_mode, variant());
	let theme = if ui.visuals().dark_mode {
		&theme.dark
	} else {
		&theme.light
	};
	match extension_palette(theme) {
		Some(overrides) if overrides.colors[ACCENT_FIELD].is_some() => {
			opaque_surfaces(recolor(base, overrides))
		}
		Some(overrides) => opaque_surfaces(customize(recolor(base, overrides), primary_color())),
		None => opaque_surfaces(customize(base, primary_color())),
	}
}
pub fn palette(ui: &egui::Ui) -> Palette {
	control_colors(ui.visuals().dark_mode, variant())
}
pub fn palette_for(ctx: &egui::Context) -> Palette {
	control_colors(ctx.theme() == egui::Theme::Dark, variant())
}
/// Controls and popouts retain the theme's composited colors at every window opacity.
/// Resolve them before desktop transparency: fully transparent premultiplied colors
/// have already lost their RGB, so restoring their alpha would create black controls.
pub(crate) fn control_colors(dark: bool, variant: Variant) -> Palette {
	cached_palette(dark, variant, true)
}
/// Main surfaces preserve gradient presets; widgets and popouts use opaque surfaces.
pub fn window_palette(ui: &egui::Ui) -> Palette {
	colors(ui.visuals().dark_mode, variant())
}
/// Composite surface fills while preserving theme tokens for each consumer's own background.
fn opaque_surfaces(mut palette: Palette) -> Palette {
	let backdrop = palette
		.backdrop
		.map_or(palette.chat.to_opaque(), |[top, bottom]| {
			mix(top, bottom, 0.5).to_opaque()
		});
	for surface in [
		&mut palette.base,
		&mut palette.sidebar,
		&mut palette.chat,
		&mut palette.raised,
		&mut palette.canvas,
		&mut palette.surface,
	] {
		*surface = backdrop.blend(*surface);
	}
	palette
}
/// Paint the gradient backdrop behind every panel; a no-op for opaque variants.
pub fn paint_backdrop(ctx: &egui::Context) {
	let dark = ctx.theme() == egui::Theme::Dark;
	let current_variant = variant();
	let palette = colors(dark, current_variant);
	let has_image = BACKGROUND_IMAGE.with(|image| image.borrow().is_some());
	if palette.backdrop.is_none() && !has_image {
		return;
	}
	let rect = ctx.content_rect();
	let painter = ctx.layer_painter(egui::LayerId::background());
	let window_background = has_image.then(|| {
		EXTENSION_THEME
			.get()
			.and_then(|palettes| palettes[usize::from(dark)].background)
			.unwrap_or_default()
	});
	// Skip full-viewport gradient overdraw when an opaque Cover window image completely fills it.
	let opaque_cover_image = window_background.is_some_and(|bg| {
		bg.target == extensions::BackgroundTarget::Window
			&& bg.fit == extensions::BackgroundFit::Cover
			&& bg.opacity == 100
			&& !window_effects().0
	});
	if !opaque_cover_image {
		let extension_backdrop = EXTENSION_THEME
			.get()
			.is_some_and(|palettes| palettes[usize::from(dark)].backdrop.is_some());
		if current_variant == Variant::CustomGradient && !extension_backdrop {
			let custom = custom_gradient();
			let mut stops: Vec<Color32> = custom_gradient_stops(&custom)
				.into_iter()
				.map(apply_saturation)
				.collect();
			let (enabled, transparency, _) = window_effects();
			if enabled && transparency > 0 {
				let alpha = 100 - u16::from(transparency);
				for color in &mut stops {
					let [r, g, b, a] = color.to_srgba_unmultiplied();
					*color = Color32::from_rgba_unmultiplied(
						r,
						g,
						b,
						(u16::from(a) * alpha / 100) as u8,
					);
				}
			}
			paint_gradient_mesh(&painter, rect, &stops, custom.angle_deg);
		} else {
			let [top, bottom] = palette.backdrop.unwrap_or_else(|| {
				let (enabled, transparency, _) = window_effects();
				let mut base = resolved_colors(dark, current_variant).base.to_opaque();
				if enabled {
					base = base.gamma_multiply(f32::from(100 - transparency) / 100.0);
				}
				[base; 2]
			});
			let mut mesh = egui::Mesh::default();
			let mid = Color32::from_rgba_premultiplied(
				((top.r() as u16 + bottom.r() as u16) / 2) as u8,
				((top.g() as u16 + bottom.g() as u16) / 2) as u8,
				((top.b() as u16 + bottom.b() as u16) / 2) as u8,
				((top.a() as u16 + bottom.a() as u16) / 2) as u8,
			);
			mesh.colored_vertex(rect.left_top(), top);
			mesh.colored_vertex(rect.right_top(), mid);
			mesh.colored_vertex(rect.right_bottom(), bottom);
			mesh.colored_vertex(rect.left_bottom(), mid);
			mesh.add_triangle(0, 1, 2);
			mesh.add_triangle(0, 2, 3);
			painter.add(egui::Shape::mesh(mesh));
		}
	}
	BACKGROUND_IMAGE.with(|image| {
		if let Some(slot) = image.borrow_mut().as_mut() {
			let background = window_background.unwrap_or_default();
			if background.target != extensions::BackgroundTarget::Window {
				return;
			}
			slot.advance(ctx);
			paint_background_image(
				&ctx.layer_painter(egui::LayerId::background()),
				rect,
				&slot.texture,
				translucent_background(background),
			);
		}
	});
}

pub const SEMIBOLD: &str = "semibold";
pub const MEDIUM: &str = "medium";
#[derive(Default)]
struct WeightsInstalledPlugin;
impl egui::Plugin for WeightsInstalledPlugin {
	fn debug_name(&self) -> &'static str {
		"Font weights installed"
	}
}
// Called by `fonts::install` for one context; until then the weight families resolve to
// the default face so headless contexts (tests) never reference an unknown family.
thread_local! {
	// One context per UI thread, compared by egui's Arc identity; headless contexts stay isolated.
	static WEIGHT_CONTEXT: std::cell::RefCell<Option<(egui::Context, bool)>> = const { std::cell::RefCell::new(None) };
}
pub fn weights_installed(ctx: &egui::Context) {
	ctx.add_plugin(WeightsInstalledPlugin);
	WEIGHT_CONTEXT.with(|cache| *cache.borrow_mut() = Some((ctx.clone(), true)));
}
fn weight(ctx: &egui::Context, name: &str) -> FontFamily {
	let installed = WEIGHT_CONTEXT.with(|cache| {
		let mut cache = cache.borrow_mut();
		if let Some((cached, installed)) = &*cache
			&& cached == ctx
		{
			return *installed;
		}
		let installed = ctx.plugin_opt::<WeightsInstalledPlugin>().is_some();
		*cache = Some((ctx.clone(), installed));
		installed
	});
	if installed {
		{
			static MEDIUM_NAME: std::sync::OnceLock<std::sync::Arc<str>> =
				std::sync::OnceLock::new();
			static SEMIBOLD_NAME: std::sync::OnceLock<std::sync::Arc<str>> =
				std::sync::OnceLock::new();
			let cached = if name == MEDIUM {
				&MEDIUM_NAME
			} else {
				&SEMIBOLD_NAME
			};
			FontFamily::Name(cached.get_or_init(|| name.into()).clone())
		}
	} else {
		FontFamily::Proportional
	}
}
pub fn semibold_family(ctx: &egui::Context) -> FontFamily {
	weight(ctx, SEMIBOLD)
}
pub fn medium_family(ctx: &egui::Context) -> FontFamily {
	weight(ctx, MEDIUM)
}
pub fn semibold(ui: &egui::Ui, text: impl Into<String>, size: f32) -> RichText {
	RichText::new(text).font(FontId::new(size, semibold_family(ui.ctx())))
}
pub fn medium(ui: &egui::Ui, text: impl Into<String>, size: f32) -> RichText {
	RichText::new(text).font(FontId::new(size, medium_family(ui.ctx())))
}
/// Emoji-only messages: Discord paints their artwork at about three times the body size.
/// Scaling the body style grows every inline emoji slot with it, text included.
pub(crate) fn jumbo_emoji(ui: &mut egui::Ui) {
	if let Some(font) = ui.style_mut().text_styles.get_mut(&egui::TextStyle::Body) {
		font.size *= 1.875;
	}
}
/// Uppercase section heading used above channel categories and member groups.
pub fn eyebrow(ui: &egui::Ui, text: impl Into<String>, color: Color32) -> RichText {
	let text = text.into();
	semibold(
		ui,
		crate::i18n::translate_if_key(&text).to_uppercase(),
		12.0,
	)
	.color(color)
}

fn is_activate_target(sense: egui::Sense) -> bool {
	sense.senses_click() && (!sense.senses_drag() || sense.is_focusable())
}

pub(crate) fn menu_anchor_sense() -> egui::Sense {
	egui::Sense::focusable_noninteractive()
}

// Registered once per context, including when appearance settings reapply the theme.
struct ClickableCursor;
impl egui::Plugin for ClickableCursor {
	fn debug_name(&self) -> &'static str {
		"Clickable cursor"
	}
	fn on_end_pass(&mut self, ui: &mut egui::Ui) {
		let ctx = ui.ctx();
		if ctx.output(|output| output.cursor_icon) != egui::CursorIcon::Default {
			return;
		}
		let hovered = ctx.interaction_snapshot(|snapshot| snapshot.hovered.clone());
		if hovered.into_iter().any(|id| {
			ctx.read_response(id).is_some_and(|response| {
				response.enabled() && response.hovered() && is_activate_target(response.sense)
			})
		}) {
			ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
		}
	}
}

pub fn apply(ctx: &egui::Context) {
	ctx.options_mut(|options| {
		let settle = std::num::NonZeroUsize::new(3).unwrap();
		if options.max_passes < settle {
			options.max_passes = settle;
		}
	});
	ctx.add_plugin(ClickableCursor);
	crate::select::install(ctx);
	let variant = variant();
	let density = ui_density();
	let metrics = effective_style();
	let (item_spacing, button_padding, control_height, menu_margin) = density_spacing(
		density,
		metrics.item_spacing.unwrap_or([8, 8]),
		metrics.button_padding.unwrap_or([12, 6]),
		metrics.control_height.unwrap_or(32),
	);
	for theme in [egui::Theme::Dark, egui::Theme::Light] {
		let p = control_colors(theme == egui::Theme::Dark, variant);
		let mut style = (*ctx.style_of(theme)).clone();
		style.text_styles.insert(
			egui::TextStyle::Heading,
			FontId::new(
				f32::from(metrics.heading_size.unwrap_or(20)),
				semibold_family(ctx),
			),
		);
		style.text_styles.insert(
			egui::TextStyle::Body,
			FontId::proportional(f32::from(metrics.body_size.unwrap_or(15))),
		);
		style.text_styles.insert(
			egui::TextStyle::Button,
			FontId::new(
				f32::from(metrics.button_size.unwrap_or(14)),
				medium_family(ctx),
			),
		);
		style.text_styles.insert(
			egui::TextStyle::Small,
			FontId::proportional(f32::from(metrics.small_size.unwrap_or(12))),
		);
		style.text_styles.insert(
			egui::TextStyle::Monospace,
			FontId::monospace(f32::from(metrics.monospace_size.unwrap_or(14))),
		);
		style.spacing.item_spacing = item_spacing;
		style.spacing.button_padding = button_padding;
		style.spacing.interact_size.y = control_height;
		style.spacing.menu_margin = egui::Margin::same(menu_margin);
		style.visuals.panel_fill = p.chat;
		style.visuals.text_options.font_hinting = false;
		style.visuals.text_options.subpixel_binning = true;
		style.visuals.text_options.color_transfer_function = if theme == egui::Theme::Dark {
			FontColorTransferFunction::Gamma(0.5)
		} else {
			FontColorTransferFunction::Off
		};
		style.visuals.interact_cursor = Some(egui::CursorIcon::PointingHand);
		style.visuals.window_fill = p.raised.to_opaque();
		style.visuals.window_corner_radius = metrics.window_radius.unwrap_or(12).into();
		style.visuals.menu_corner_radius = metrics.menu_radius.unwrap_or(12).into();
		style.visuals.window_stroke =
			Stroke::new(if high_contrast() { 1.5 } else { 1.0 }, p.border);
		style.visuals.window_shadow = egui::epaint::Shadow {
			offset: [0, 8],
			blur: 24,
			spread: 0,
			color: Color32::from_black_alpha(
				if p.backdrop.is_some() || theme == egui::Theme::Dark {
					120
				} else {
					40
				},
			),
		};
		style.visuals.popup_shadow = style.visuals.window_shadow;
		style.visuals.override_text_color = Some(p.text);
		style.visuals.weak_text_color = Some(p.muted);
		style.visuals.hyperlink_color = p.link;
		style.visuals.extreme_bg_color = p.raised;
		style.visuals.text_edit_bg_color = Some(p.raised);
		style.visuals.code.bg_color = p.raised;
		style.visuals.faint_bg_color = p.hover;
		style.visuals.selection.bg_fill = p.accent.gamma_multiply(0.35);
		style.visuals.selection.stroke = Stroke::new(1.0, p.accent);
		style.visuals.text_cursor.stroke = Stroke::new(2.0, p.text);
		for widget in [
			&mut style.visuals.widgets.noninteractive,
			&mut style.visuals.widgets.inactive,
			&mut style.visuals.widgets.hovered,
			&mut style.visuals.widgets.active,
			&mut style.visuals.widgets.open,
		] {
			widget.corner_radius = metrics.widget_radius.unwrap_or(8).into();
			widget.fg_stroke = Stroke::new(1.0, p.text);
			widget.bg_stroke = Stroke::NONE;
			widget.expansion = 0.0;
		}
		style.visuals.widgets.noninteractive.bg_fill = p.sidebar;
		style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, p.border);
		style.visuals.widgets.inactive.bg_fill = p.raised;
		style.visuals.widgets.inactive.weak_bg_fill = p.raised;
		style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, p.text);
		style.visuals.widgets.hovered.bg_fill = p.selected;
		style.visuals.widgets.hovered.weak_bg_fill = p.hover;
		style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, p.text_strong);
		style.visuals.widgets.active.bg_fill = p.selected;
		style.visuals.widgets.active.weak_bg_fill = p.selected;
		style.visuals.widgets.active.fg_stroke = Stroke::new(1.0, p.text_strong);
		style.visuals.widgets.open.bg_fill = p.selected;
		style.visuals.widgets.open.weak_bg_fill = p.selected;
		style.visuals.widgets.open.fg_stroke = Stroke::new(1.0, p.text_strong);
		ctx.set_style_of(theme, style);
	}
	ctx.options_mut(|options| {
		options.input_options.line_scroll_speed = crate::scroll::DISCORD_LINE_SCROLL_SPEED;
		// egui times double clicks release to release with 0.3 s, shorter than the 0.5 s
		// macOS and Windows default, so ordinary double clicks fell back to caret placement
		// instead of selecting a word.
		options.input_options.max_double_click_delay = 0.5;
	});
	apply_reduced_motion(ctx, crate::power_modules::reduced_motion(ctx));
}

/// Applies or restores egui's UI transition duration for [`model::PowerModuleId::ReducedMotion`].
pub(crate) fn apply_reduced_motion(ctx: &egui::Context, reduced: bool) {
	let target = if reduced {
		0.0
	} else {
		egui::Style::default().animation_time
	};
	for theme in [egui::Theme::Dark, egui::Theme::Light] {
		let current = ctx.style_of(theme).animation_time;
		if (current - target).abs() > f32::EPSILON {
			ctx.style_mut_of(theme, |style| {
				style.animation_time = target;
			});
		}
	}
}
/// Height of the messaging window's custom title strip, in egui points.
pub const TITLE_BAR_HEIGHT: f32 = 36.0;
/// Space reserved at the left of window strips for macOS traffic lights.
pub const TRAFFIC_LIGHT_INSET: f32 = if cfg!(target_os = "macos") { 72.0 } else { 0.0 };

/// Width of the Windows caption buttons drawn by [`window_controls`]; zero elsewhere.
pub const WINDOW_CONTROLS_WIDTH: f32 = if cfg!(target_os = "windows") {
	3.0 * 46.0
} else {
	0.0
};

/// Tallest caption strip that draws [`window_controls`]: on Windows the login
/// header (56 pt) above the sign-in header (44 pt) and the title strip
/// ([`TITLE_BAR_HEIGHT`]); on Linux the sign-in header (60 pt) above the login
/// header (56 pt) and the title strip. Resize handles start below it so corner
/// clicks reach Close on every screen, not just the title strip.
pub const WINDOW_CAPTION_HEIGHT: f32 = if cfg!(target_os = "windows") {
	56.0
} else if cfg!(target_os = "linux") {
	60.0
} else {
	TITLE_BAR_HEIGHT
};

const GTK_WINDOW_CONTROL_SIZE: f32 = 24.0;
const GTK_WINDOW_CONTROL_GAP: f32 = 6.0;
const GTK_WINDOW_CONTROL_RIGHT_PAD: f32 = 8.0;
/// Largest outer right margin among Linux headers that host [`gtk_window_controls`]
/// (16 pt on login/restoring headers, 12 pt on the title bar, 0 pt on sign-in).
const GTK_WINDOW_CONTROL_MAX_INSET: f32 = 16.0;
/// Width from the right edge excluded from the north resize handle on Linux so
/// Close, Maximize and Minimize stay clear on every custom header strip.
const GTK_WINDOW_CONTROLS_EXCLUSION_WIDTH: f32 = GTK_WINDOW_CONTROL_MAX_INSET
	+ GTK_WINDOW_CONTROL_RIGHT_PAD
	+ 3.0 * GTK_WINDOW_CONTROL_SIZE
	+ 2.0 * GTK_WINDOW_CONTROL_GAP;

/// Make `rect` behave like a native title bar: drag moves the window and a double click
/// toggles maximize.
pub fn window_drag(ui: &mut egui::Ui, rect: egui::Rect) {
	// The OS owns dragging. Sensing only clicks lets child caption buttons win hit testing.
	let response = ui.interact(
		rect,
		ui.scope_id().with("window-drag"),
		egui::Sense::click(),
	);
	// StartDrag must reach the window backend on the press, before egui's drag threshold.
	if !response.is_pointer_button_down_on()
		|| !ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary))
	{
		return;
	}
	// The OS drag loop swallows the release on macOS and Linux, so egui never reports a
	// double click there; pair consecutive presses instead.
	let press_id = response.id.with("last-press");
	let (time, pos, maximized) = ui.input(|i| {
		(
			i.time,
			i.pointer.interact_pos(),
			i.viewport().maximized.unwrap_or(false),
		)
	});
	let (delay, distance) = ui.ctx().options(|options| {
		(
			options.input_options.max_double_click_delay,
			options.input_options.max_click_dist,
		)
	});
	let last = ui.data_mut(|data| data.remove_temp::<(f64, egui::Pos2)>(press_id));
	let double = last.zip(pos).is_some_and(|((last_time, last_pos), pos)| {
		time - last_time < delay && last_pos.distance(pos) <= distance
	});
	if double {
		ui.ctx()
			.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
		return;
	}
	if let Some(pos) = pos {
		ui.data_mut(|data| data.insert_temp(press_id, (time, pos)));
	}
	ui.ctx().send_viewport_cmd(egui::ViewportCommand::StartDrag);
}

/// Hit boxes for the native resize handles within `rect`, each paired with its
/// resize direction and cursor. On Windows and Linux (when the custom GTK
/// title bar is active), the top-right caption area is excluded so clicks on
/// Close, Maximize and Minimize never trigger a resize: the north handle stops
/// left of the caption buttons, the east handle starts below
/// [`WINDOW_CAPTION_HEIGHT`], covering the tallest caption strip, and the
/// north-east handle is empty.
pub(crate) fn resize_handles(
	rect: egui::Rect,
) -> [(egui::Rect, egui::ResizeDirection, egui::CursorIcon); 8] {
	use egui::{CursorIcon as C, ResizeDirection as D};
	let (l, r, t, b) = (rect.left(), rect.right(), rect.top(), rect.bottom());
	let edge = 5.0;
	let corner = 12.0;
	let exclude_top_right = cfg!(any(target_os = "windows", target_os = "linux"));
	let (north_end, east_start) = if cfg!(target_os = "windows") {
		(WINDOW_CONTROLS_WIDTH, WINDOW_CAPTION_HEIGHT)
	} else if cfg!(target_os = "linux") {
		(GTK_WINDOW_CONTROLS_EXCLUSION_WIDTH, WINDOW_CAPTION_HEIGHT)
	} else {
		(corner, corner)
	};
	let rect_at = |min: [f32; 2], max: [f32; 2]| egui::Rect::from_min_max(min.into(), max.into());
	[
		(
			rect_at([l, t], [l + corner, t + corner]),
			D::NorthWest,
			C::ResizeNwSe,
		),
		(
			rect_at([l, b - corner], [l + corner, b]),
			D::SouthWest,
			C::ResizeNeSw,
		),
		(
			rect_at([r - corner, b - corner], [r, b]),
			D::SouthEast,
			C::ResizeNwSe,
		),
		(
			rect_at([l + corner, t], [r - north_end, t + edge]),
			D::North,
			C::ResizeVertical,
		),
		(
			rect_at([l + corner, b - edge], [r - corner, b]),
			D::South,
			C::ResizeVertical,
		),
		(
			rect_at([l, t + corner], [l + edge, b - corner]),
			D::West,
			C::ResizeHorizontal,
		),
		(
			rect_at([r - edge, t + east_start], [r, b - corner]),
			D::East,
			C::ResizeHorizontal,
		),
		(
			if exclude_top_right {
				egui::Rect::NOTHING
			} else {
				rect_at([r - corner, t], [r, t + corner])
			},
			D::NorthEast,
			C::ResizeNeSw,
		),
	]
}

/// Native resize handles for the undecorated Windows viewport, including sign-in.
/// The top-right caption area is excluded so clicking the corner always reaches Close.
pub fn window_resize(ctx: &egui::Context) {
	window_resize_if(ctx, cfg!(target_os = "windows"));
}

/// [`window_resize`] when `active`; Linux enables it for the custom GTK 4 style title bar.
pub fn window_resize_if(ctx: &egui::Context, active: bool) {
	if !active
		|| ctx.input(|i| {
			i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)
		}) {
		return;
	}
	let rect = ctx.viewport_rect();
	let handles = resize_handles(rect).into_iter().enumerate();
	for (index, (handle, direction, cursor)) in
		handles.filter(|(_, (handle, ..))| handle.is_positive())
	{
		egui::Area::new(egui::Id::unique(("window-resize", index)))
			.order(egui::Order::Foreground)
			.fixed_pos(handle.min)
			.constrain(false)
			.default_size(handle.size())
			.movable(false)
			.show(ctx, |ui| {
				let (_, response) = ui.allocate_exact_size(handle.size(), egui::Sense::click());
				let response = response.on_hover_cursor(cursor);
				if response.is_pointer_button_down_on()
					&& ui.input(|i| i.pointer.button_pressed(egui::PointerButton::Primary))
				{
					ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(direction));
				}
			});
	}
}

/// Native-fidelity Windows caption buttons (minimize, maximize/restore, close) for the
/// undecorated Windows frame, or Linux's GTK 4 style header bar buttons; callers decide
/// whether Linux's custom title bar is active. Lay out in a right-to-left `ui`; a no-op on macOS.
pub fn window_controls(ui: &mut egui::Ui) {
	if cfg!(target_os = "linux") {
		gtk_window_controls(ui);
		return;
	}
	if !cfg!(target_os = "windows") {
		return;
	}
	let p = palette(ui);
	let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
	let height = ui.available_height().max(TITLE_BAR_HEIGHT);
	let saved_spacing = ui.spacing().item_spacing.x;
	ui.spacing_mut().item_spacing.x = 0.0;
	let caption =
		|ui: &mut egui::Ui, label: &str, danger: bool| -> (egui::Response, egui::Rect, Color32) {
			let (rect, response) =
				ui.allocate_exact_size(egui::vec2(46.0, height), egui::Sense::click());
			response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
			let hovered = response.hovered() || response.has_focus();
			let active = response.is_pointer_button_down_on();
			if active && danger {
				ui.painter().rect_filled(rect, 0.0, rgb(0x8b0a14));
			} else if hovered && danger {
				ui.painter().rect_filled(rect, 0.0, rgb(0xc42b1c));
			} else if active {
				ui.painter().rect_filled(rect, 0.0, p.selected);
			} else if hovered {
				ui.painter().rect_filled(rect, 0.0, p.hover);
			}
			let color = if (hovered || active) && danger {
				Color32::WHITE
			} else if hovered || active {
				p.text_strong
			} else {
				p.text
			};
			(response, rect, color)
		};

	let (close, rect, color) = caption(ui, "Close", true);
	let c = rect.center();
	let stroke = Stroke::new(1.0, color);
	ui.painter().line_segment(
		[c + egui::vec2(-5.0, -5.0), c + egui::vec2(5.0, 5.0)],
		stroke,
	);
	ui.painter().line_segment(
		[c + egui::vec2(-5.0, 5.0), c + egui::vec2(5.0, -5.0)],
		stroke,
	);
	if close.clicked() {
		ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
	}

	let (toggle, rect, color) = caption(ui, if maximized { "Restore" } else { "Maximize" }, false);
	let c = rect.center();
	let stroke = Stroke::new(1.0, color);
	if maximized {
		// Native Windows 11 restore glyph: two overlapping squares with 1px stroke.
		let back_top_left = c + egui::vec2(-2.0, -5.0);
		let back_top_right = c + egui::vec2(5.0, -5.0);
		let back_bottom_right = c + egui::vec2(5.0, 2.0);
		ui.painter()
			.line_segment([back_top_left, back_top_right], stroke);
		ui.painter()
			.line_segment([back_top_right, back_bottom_right], stroke);
		ui.painter()
			.line_segment([c + egui::vec2(3.0, 2.0), back_bottom_right], stroke);
		ui.painter()
			.line_segment([back_top_left, c + egui::vec2(-2.0, -3.0)], stroke);

		let front = egui::Rect::from_min_max(c + egui::vec2(-5.0, -2.0), c + egui::vec2(3.0, 6.0));
		let base_color = window_palette(ui).base;
		ui.painter().rect_filled(front, 0.0, base_color);
		ui.painter()
			.rect_stroke(front, 0.0, stroke, egui::StrokeKind::Middle);
	} else {
		let square = egui::Rect::from_center_size(c, egui::Vec2::splat(10.0));
		ui.painter()
			.rect_stroke(square, 0.0, stroke, egui::StrokeKind::Middle);
	}
	if toggle.clicked() {
		ui.ctx()
			.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
	}

	let (minimize, rect, color) = caption(ui, "Minimize", false);
	let c = rect.center();
	let stroke = Stroke::new(1.0, color);
	ui.painter().line_segment(
		[c + egui::vec2(-5.0, 0.0), c + egui::vec2(5.0, 0.0)],
		stroke,
	);
	if minimize.clicked() {
		ui.ctx()
			.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
	}
	ui.add_space(12.0);
	ui.spacing_mut().item_spacing.x = saved_spacing;
}

/// GTK 4 / libadwaita style header bar buttons: round 24 pt buttons with a soft fill that
/// darkens on hover, symbolic glyphs, close on the far right. Lay out in a right-to-left `ui`.
fn gtk_window_controls(ui: &mut egui::Ui) -> [egui::Rect; 3] {
	let p = palette(ui);
	let maximized = ui.input(|i| i.viewport().maximized.unwrap_or(false));
	let saved_spacing = ui.spacing().item_spacing.x;
	ui.spacing_mut().item_spacing.x = GTK_WINDOW_CONTROL_GAP;
	ui.add_space(GTK_WINDOW_CONTROL_RIGHT_PAD);
	let button = |ui: &mut egui::Ui, label: &str| -> (egui::Response, egui::Rect, Color32) {
		let (rect, response) = ui.allocate_exact_size(
			egui::Vec2::splat(GTK_WINDOW_CONTROL_SIZE),
			egui::Sense::click(),
		);
		response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
		let active = response.is_pointer_button_down_on();
		let hovered = response.hovered() || response.has_focus();
		let fill = if active {
			p.selected
		} else if hovered {
			p.hover
		} else {
			p.hover.gamma_multiply(0.55)
		};
		ui.painter()
			.circle_filled(rect.center(), GTK_WINDOW_CONTROL_SIZE * 0.5, fill);
		let color = if hovered || active {
			p.text_strong
		} else {
			p.text
		};
		(response, rect, color)
	};
	let (close, close_rect, color) = button(ui, "Close");
	let (c, stroke) = (close_rect.center(), Stroke::new(1.6, color));
	ui.painter().line_segment(
		[c + egui::vec2(-3.5, -3.5), c + egui::vec2(3.5, 3.5)],
		stroke,
	);
	ui.painter().line_segment(
		[c + egui::vec2(-3.5, 3.5), c + egui::vec2(3.5, -3.5)],
		stroke,
	);
	if close.clicked() {
		ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
	}
	let (toggle, toggle_rect, color) = button(ui, if maximized { "Restore" } else { "Maximize" });
	let (c, stroke) = (toggle_rect.center(), Stroke::new(1.6, color));
	if maximized {
		// The back window shows only where the front one does not cover it; the button fill
		// is translucent, so it cannot mask the overlap.
		let back = [
			(-2.0, -2.0),
			(-2.0, -4.5),
			(4.5, -4.5),
			(4.5, 2.0),
			(2.0, 2.0),
		]
		.map(|(x, y)| c + egui::vec2(x, y));
		ui.painter().add(egui::Shape::line(back.to_vec(), stroke));
		let front = egui::Rect::from_min_max(c + egui::vec2(-4.5, -2.0), c + egui::vec2(2.0, 4.5));
		ui.painter()
			.rect_stroke(front, 1.0, stroke, egui::StrokeKind::Middle);
	} else {
		let square = egui::Rect::from_center_size(c, egui::Vec2::splat(8.0));
		ui.painter()
			.rect_stroke(square, 1.5, stroke, egui::StrokeKind::Middle);
	}
	if toggle.clicked() {
		ui.ctx()
			.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized));
	}
	let (minimize, minimize_rect, color) = button(ui, "Minimize");
	let c = minimize_rect.center();
	ui.painter().line_segment(
		[c + egui::vec2(-4.0, 3.0), c + egui::vec2(4.0, 3.0)],
		Stroke::new(1.6, color),
	);
	if minimize.clicked() {
		ui.ctx()
			.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
	}
	ui.spacing_mut().item_spacing.x = saved_spacing;
	[close_rect, toggle_rect, minimize_rect]
}

/// Full-width accent call to action with centred text and an optional leading icon.
pub fn primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
	let p = palette(ui);
	wide_button(ui, label, None, p.accent, Stroke::NONE, p.accent_text)
}
pub fn primary_icon_button(
	ui: &mut egui::Ui,
	icon: crate::icons::Icon,
	label: &str,
) -> egui::Response {
	let p = palette(ui);
	wide_button(ui, label, Some(icon), p.accent, Stroke::NONE, p.accent_text)
}
pub fn positive_icon_button(
	ui: &mut egui::Ui,
	icon: crate::icons::Icon,
	label: &str,
) -> egui::Response {
	let p = palette(ui);
	wide_button(
		ui,
		label,
		Some(icon),
		p.positive,
		Stroke::NONE,
		Color32::WHITE,
	)
}
/// Full-width neutral companion to [`primary_button`].
/// Outlined companion to `primary_icon_button`, for the quieter of two full-width actions.
pub fn secondary_icon_button(
	ui: &mut egui::Ui,
	icon: crate::icons::Icon,
	label: &str,
) -> egui::Response {
	let p = palette(ui);
	wide_button(
		ui,
		label,
		Some(icon),
		Color32::TRANSPARENT,
		Stroke::new(1.0, p.border),
		p.text_strong,
	)
}
pub fn secondary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
	let p = palette(ui);
	wide_button(
		ui,
		label,
		None,
		p.raised,
		Stroke::new(1.0, p.border),
		p.text_strong,
	)
}
fn wide_button(
	ui: &mut egui::Ui,
	label: &str,
	icon: Option<crate::icons::Icon>,
	fill: Color32,
	stroke: Stroke,
	text: Color32,
) -> egui::Response {
	let label = crate::i18n::translate_if_key(label);
	let p = palette(ui);
	let (rect, response) =
		ui.allocate_exact_size(egui::vec2(ui.available_width(), 44.0), egui::Sense::click());
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label));
	let enabled = ui.is_enabled();
	let fill = if !enabled {
		fill.gamma_multiply(0.5)
	} else if response.is_pointer_button_down_on() {
		fill.gamma_multiply(0.85)
	} else if response.hovered() {
		fill.linear_multiply(1.12)
	} else {
		fill
	};
	let text = if enabled {
		text
	} else {
		text.gamma_multiply(0.6)
	};
	let painter = ui.painter();
	painter.rect(rect, 8, fill, stroke, egui::StrokeKind::Inside);
	if response.has_focus() {
		painter.rect_stroke(
			rect.expand(2.0),
			10,
			Stroke::new(2.0, p.accent),
			egui::StrokeKind::Outside,
		);
	}
	let galley = painter.layout_no_wrap(
		label.to_owned(),
		FontId::new(15.0, medium_family(ui.ctx())),
		text,
	);
	let icon_size = if icon.is_some() { 20.0 } else { 0.0 };
	let gap = if icon.is_some() { 10.0 } else { 0.0 };
	let total = icon_size + gap + galley.size().x;
	let mut x = rect.center().x - total * 0.5;
	if let Some(icon) = icon {
		let icon_rect = egui::Rect::from_center_size(
			egui::pos2(x + icon_size * 0.5, rect.center().y),
			egui::Vec2::splat(icon_size),
		);
		crate::icons::paint(painter, icon, icon_rect, text);
		x += icon_size + gap;
	}
	painter.galley(
		egui::pos2(x, rect.center().y - galley.size().y * 0.5),
		galley,
		text,
	);
	if enabled && response.hovered() {
		ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
	}
	response
}
/// Deterministic fallback avatar colours drawn from the MashCord palette, keyed by the display name.
fn fallback_avatar_color(name: &str) -> Color32 {
	const COLORS: [u32; 5] = [DEFAULT_PRIMARY_RGB, 0x6b7a94, 0x2fb87a, 0xe8a33d, 0xef5561];
	let hash = name
		.bytes()
		.fold(0u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
	rgb(COLORS[(hash % COLORS.len() as u32) as usize])
}
pub fn avatar(ui: &mut egui::Ui, name: &str, size: f32) -> egui::Response {
	let (rect, response) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
	paint_avatar(ui, name, size, rect);
	response.on_hover_text(name)
}
/// The initials avatar painted into `rect`, for a place the layout does not allocate.
pub fn paint_avatar(ui: &egui::Ui, name: &str, size: f32, rect: egui::Rect) {
	let initials: String = name
		.split_whitespace()
		.take(2)
		.filter_map(|part| part.chars().find(|c| c.is_alphanumeric()))
		.flat_map(char::to_uppercase)
		.take(2)
		.collect();
	ui.painter()
		.circle_filled(rect.center(), size * 0.5, fallback_avatar_color(name));
	ui.painter().text(
		rect.center(),
		egui::Align2::CENTER_CENTER,
		initials,
		FontId::new(size * 0.36, semibold_family(ui.ctx())),
		Color32::WHITE,
	);
}
/// One selectable identity: initials avatar, name, handle and a trailing chevron.
/// Painted from local data only, so the sign-in screen never fetches before a session exists.
pub fn account_row(ui: &mut egui::Ui, name: &str, handle: &str) -> egui::Response {
	account_row_with_remove(ui, name, handle, false).0
}

/// `account_row` with an optional trailing remove control in place of the chevron. The
/// second response is that control; it is registered after the row so it wins the click.
pub fn account_row_with_remove(
	ui: &mut egui::Ui,
	name: &str,
	handle: &str,
	removable: bool,
) -> (egui::Response, Option<egui::Response>) {
	let p = palette(ui);
	let (rect, response) =
		ui.allocate_exact_size(egui::vec2(ui.available_width(), 54.0), egui::Sense::click());
	let enabled = ui.is_enabled();
	let hot = enabled && (response.hovered() || response.has_focus());
	if ui.is_rect_visible(rect) {
		let fill = if hot {
			row_highlight(ui, p.raised, 1.0)
		} else {
			p.raised
		};
		let border = if hot {
			p.accent.gamma_multiply(0.7)
		} else {
			p.border
		};
		ui.painter().rect(
			rect,
			12,
			if enabled {
				fill
			} else {
				fill.gamma_multiply(0.6)
			},
			Stroke::new(1.0, border),
			egui::StrokeKind::Inside,
		);
		let avatar = egui::Rect::from_center_size(
			egui::pos2(rect.left() + 30.0, rect.center().y),
			egui::Vec2::splat(34.0),
		);
		paint_avatar(ui, name, 34.0, avatar);
		let text = egui::Rect::from_min_max(
			egui::pos2(rect.left() + 58.0, rect.top() + 8.0),
			egui::pos2(rect.right() - 34.0, rect.bottom() - 8.0),
		);
		ui.scope_builder(egui::UiBuilder::new().max_rect(text), |ui| {
			ui.spacing_mut().item_spacing.y = 1.0;
			ui.add(
				egui::Label::new(medium(ui, name, 15.0).color(p.text_strong))
					.truncate()
					.selectable(false),
			);
			ui.add(
				egui::Label::new(RichText::new(handle).size(12.5).color(p.muted))
					.truncate()
					.selectable(false),
			);
		});
		if !removable {
			crate::icons::paint(
				ui.painter(),
				crate::icons::Icon::ChevronRight,
				egui::Rect::from_center_size(
					egui::pos2(rect.right() - 22.0, rect.center().y),
					egui::Vec2::splat(16.0),
				),
				if hot { p.text } else { p.muted },
			);
		}
		if response.has_focus() {
			ui.painter().rect_stroke(
				rect.expand(2.0),
				14,
				Stroke::new(2.0, p.accent),
				egui::StrokeKind::Outside,
			);
		}
	}
	response.widget_info(|| {
		egui::WidgetInfo::labeled(egui::Role::Button, enabled, format!("{name} {handle}"))
	});
	let remove = removable.then(|| {
		let bin = egui::Rect::from_center_size(
			egui::pos2(rect.right() - 22.0, rect.center().y),
			egui::Vec2::splat(28.0),
		);
		let remove = ui.interact(bin, response.id.with("remove"), egui::Sense::click());
		if ui.is_rect_visible(rect) {
			let over = enabled && (remove.hovered() || remove.has_focus());
			if over {
				ui.painter()
					.circle_filled(bin.center(), 14.0, p.danger.gamma_multiply(0.16));
			}
			crate::icons::paint(
				ui.painter(),
				crate::icons::Icon::Close,
				bin.shrink(8.0),
				if over { p.danger } else { p.muted },
			);
		}
		remove.widget_info(|| {
			egui::WidgetInfo::labeled(
				egui::Role::Button,
				enabled,
				format!(
					"{} {name}",
					crate::i18n::translate("design-account-row-with-remove-forget")
				),
			)
		});
		remove.on_hover_text(crate::i18n::translate(
			"design-account-row-with-remove-forget-this-account-on-this-device",
		))
	});
	(response, remove)
}

/// Quiet expander row: a chevron and a label, for secondary panels that stay folded away.
pub fn disclosure(ui: &mut egui::Ui, label: &str, open: bool) -> egui::Response {
	let label = crate::i18n::translate_if_key(label);
	let p = palette(ui);
	let (rect, response) =
		ui.allocate_exact_size(egui::vec2(ui.available_width(), 32.0), egui::Sense::click());
	if ui.is_rect_visible(rect) {
		if response.hovered() || response.has_focus() {
			ui.painter().rect_filled(rect, 8, p.hover);
		}
		let icon = if open {
			crate::icons::Icon::ChevronDown
		} else {
			crate::icons::Icon::ChevronRight
		};
		crate::icons::paint(
			ui.painter(),
			icon,
			egui::Rect::from_center_size(
				egui::pos2(rect.left() + 13.0, rect.center().y),
				egui::Vec2::splat(14.0),
			),
			p.muted,
		);
		ui.painter().text(
			egui::pos2(rect.left() + 30.0, rect.center().y),
			egui::Align2::LEFT_CENTER,
			&label,
			FontId::new(13.0, medium_family(ui.ctx())),
			if response.hovered() {
				p.text_strong
			} else {
				p.text
			},
		);
	}
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
	response
}

/// Discord's status glyph with a surface-coloured ring, bottom-right of an avatar `rect`.
pub fn presence_dot(ui: &egui::Ui, rect: egui::Rect, status: &str, ring: Color32) {
	let colors = palette(ui);
	let radius = (rect.width() * 0.16).clamp(4.0, 8.0);
	let center = rect.right_bottom() - egui::vec2(radius + 0.5, radius + 0.5);
	crate::profiles::paint_status(
		ui.painter(),
		&colors,
		center,
		radius,
		status,
		false,
		(ring, 2.0),
	);
}

/// Role mentions paint the role color at this alpha. The text sits on that tint
/// composited over the panel, not on the panel alone.
const ROLE_MENTION_ALPHA: u8 = 38;

/// Translucent role-mention fill, and the opaque color that fill paints over `panel`.
pub(crate) fn role_mention_fill(rgb: u32, panel: Color32) -> (Color32, Color32) {
	let tint = apply_saturation(Color32::from_rgba_unmultiplied(
		(rgb >> 16) as u8,
		(rgb >> 8) as u8,
		rgb as u8,
		ROLE_MENTION_ALPHA,
	));
	(tint, panel.blend(tint))
}

/// Keep the role hue (scaled by global saturation). Lighten or darken along that hue until the
/// name clears WCAG AA on `background`. Desaturate only when the extreme value still fails.
pub fn role_name_color(rgb: u32, background: Color32, fallback: Color32) -> Color32 {
	let role = apply_saturation(Color32::from_rgb(
		(rgb >> 16) as u8,
		(rgb >> 8) as u8,
		rgb as u8,
	));
	ensure_contrast(role, background, fallback)
}

/// Adjusts `color` along its hue/value until it clears WCAG AA (4.5:1) against `background`.
fn ensure_contrast(color: Color32, background: Color32, fallback: Color32) -> Color32 {
	if contrast(color, background) >= 4.5 {
		return color;
	}
	let hsva = egui::ecolor::Hsva::from_srgb([color.r(), color.g(), color.b()]);
	let lighten = luminance(fallback) >= luminance(background);
	let paint = |value: f32, saturation: f32| {
		let [r, g, b] = egui::ecolor::Hsva {
			h: hsva.h,
			s: saturation,
			v: value,
			a: 1.0,
		}
		.to_srgb();
		Color32::from_rgb(r, g, b)
	};
	let found = if lighten {
		closest_readable(hsva.v, 1.0, false, background, |value| paint(value, hsva.s))
			.or_else(|| closest_readable(0.0, hsva.s, true, background, |sat| paint(1.0, sat)))
	} else {
		// Value 0 is black at every saturation, so a light background only moves value.
		closest_readable(0.0, hsva.v, true, background, |value| paint(value, hsva.s))
	};
	found.unwrap_or(fallback)
}

/// Binary search for the sample closest to the original that still clears contrast.
/// `keep_high` keeps the largest passing input (darken, or desaturate as little as possible).
/// Otherwise the search keeps the smallest passing input (lighten as little as possible).
fn closest_readable(
	mut low: f32,
	mut high: f32,
	keep_high: bool,
	background: Color32,
	mut sample: impl FnMut(f32) -> Color32,
) -> Option<Color32> {
	let passes = |color: Color32| contrast(color, background) >= 4.5;
	let extreme = sample(if keep_high { low } else { high });
	if !passes(extreme) {
		return None;
	}
	for _ in 0..12 {
		let mid = (low + high) * 0.5;
		if keep_high {
			if passes(sample(mid)) {
				low = mid;
			} else {
				high = mid;
			}
		} else if passes(sample(mid)) {
			high = mid;
		} else {
			low = mid;
		}
	}
	let chosen = sample(if keep_high { low } else { high });
	if passes(chosen) {
		Some(chosen)
	} else {
		Some(extreme)
	}
}
pub(crate) fn luminance(c: Color32) -> f32 {
	let channel = |v: u8| {
		let v = v as f32 / 255.0;
		if v <= 0.03928 {
			v / 12.92
		} else {
			((v + 0.055) / 1.055).powf(2.4)
		}
	};
	0.2126 * channel(c.r()) + 0.7152 * channel(c.g()) + 0.0722 * channel(c.b())
}
pub(crate) fn contrast(a: Color32, b: Color32) -> f32 {
	let (l1, l2) = (luminance(a) + 0.05, luminance(b) + 0.05);
	l1.max(l2) / l1.min(l2)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn role_name_color_keeps_hue_while_meeting_contrast() {
		let chat = Color32::from_rgb(0x16, 0x16, 0x17);
		let text = Color32::from_rgb(0xED, 0xED, 0xEF);
		let hsv = |color: Color32| egui::ecolor::Hsva::from_srgb([color.r(), color.g(), color.b()]);
		let hue_delta = |left: f32, right: f32| {
			let delta = (left - right).abs();
			delta.min(1.0 - delta)
		};

		// A dark red that fails on the chat surface stays red instead of mixing toward white.
		let raw_red = Color32::from_rgb(0xBD, 0x20, 0x2A);
		let red = role_name_color(0x00BD_202A, chat, text);
		assert!(super::contrast(red, chat) >= 4.5);
		let (raw, lifted) = (hsv(raw_red), hsv(red));
		assert!(
			lifted.s + 0.05 >= raw.s,
			"saturation {:.3} fell away from {:.3}",
			lifted.s,
			raw.s
		);
		assert!(hue_delta(lifted.h, raw.h) < 0.03);

		// An already readable pink is left alone, so it does not collapse into the red.
		assert_eq!(
			role_name_color(0x00FF_7C7C, chat, text),
			Color32::from_rgb(0xFF, 0x7C, 0x7C)
		);

		// Full-value blue cannot clear a dark surface. Desaturate, but stay blue.
		let blue = role_name_color(0x0000_00FF, chat, text);
		assert!(super::contrast(blue, chat) >= 4.5);
		let blue_hsv = hsv(blue);
		assert!(hue_delta(blue_hsv.h, hsv(Color32::BLUE).h) < 0.03);
		assert!(blue_hsv.s > 0.2, "blue saturation {:.3}", blue_hsv.s);
		assert!(blue.b() > blue.r() && blue.b() > blue.g());

		// Light surfaces darken along the same hue.
		let pale = role_name_color(0x00FF_7C7C, Color32::WHITE, Color32::BLACK);
		assert!(super::contrast(pale, Color32::WHITE) >= 4.5);
		let (pink, darkened) = (hsv(Color32::from_rgb(0xFF, 0x7C, 0x7C)), hsv(pale));
		assert!(darkened.v < pink.v);
		assert!(darkened.s + 0.08 >= pink.s);
		assert!(hue_delta(darkened.h, pink.h) < 0.03);
	}

	#[test]
	fn role_mention_text_needs_the_composited_pill() {
		let panel = Color32::from_rgb(0x18, 0x18, 0x1b);
		let fallback = Color32::from_rgb(0xBC, 0xD9, 0xFF);
		let rgb = 0x00BD_202A;
		let (tint, surface) = role_mention_fill(rgb, panel);
		assert!(tint.a() < 255);
		assert_ne!(surface, panel);
		let on_pill = role_name_color(rgb, surface, fallback);
		let on_panel = role_name_color(rgb, panel, fallback);
		assert!(super::contrast(on_pill, surface) >= 4.5);
		assert!(
			super::contrast(on_panel, surface) < 4.5,
			"checking the bare panel already cleared the pill"
		);
	}

	#[test]
	fn solid_badges_use_discord_red_unless_the_theme_changed_danger() {
		for variant in Variant::ALL {
			let dark = builtin_colors(true, variant);
			assert_eq!(dark.badge_fill(), BADGE_RED, "{variant:?}");
			// Red text keeps its lighter, readable shade.
			assert_eq!(dark.danger, DARK_DANGER);
		}
		let light = builtin_colors(false, Variant::Standard);
		assert_eq!(light.badge_fill(), light.danger);
		let mut custom = builtin_colors(true, Variant::Standard);
		custom.danger = rgb(0x00ff00);
		assert_eq!(custom.badge_fill(), custom.danger);
	}

	#[test]
	fn compositing_surfaces_preserves_custom_border_alpha() {
		let authored = extensions::ThemePalette {
			colors: [
				("base".into(), "#0c3658".into()),
				("raised".into(), "#762438".into()),
				("border".into(), "#ffffff60".into()),
			]
			.into(),
			..Default::default()
		};
		let themed = recolor(
			builtin_colors(true, Variant::Ember),
			extension_palette(&authored).unwrap(),
		);
		let border = themed.border;
		assert_eq!(opaque_surfaces(themed).border, border);
	}

	#[test]
	fn theme_accent_auto_contrasts_accent_text_and_derives_mentions() {
		for (hex, expected_accent) in [("#F5E042", rgb(0xF5E042)), ("#FFFFFF", Color32::WHITE)] {
			let authored = extensions::ThemePalette {
				colors: [("accent".into(), hex.into())].into(),
				..Default::default()
			};
			for dark in [true, false] {
				let base = customize(
					builtin_colors(dark, Variant::Standard),
					Some([0xD0, 0x20, 0x20]),
				);
				let themed = recolor(base, extension_palette(&authored).unwrap());
				assert_eq!(themed.accent, expected_accent);
				assert_eq!(themed.accent_text, Color32::BLACK, "{hex} dark={dark}");
				assert!(
					contrast(themed.accent_text, themed.accent) >= 4.5,
					"{hex} dark={dark} contrast {}",
					contrast(themed.accent_text, themed.accent)
				);
				assert_eq!(
					themed.mention_bg,
					expected_accent.gamma_multiply(76.0 / 255.0)
				);
				assert_eq!(
					themed.mention_text,
					readable_tint(expected_accent, themed.chat)
				);
			}
		}

		// Dark accents keep white text with >= 4.5 contrast.
		let dark_accent = extensions::ThemePalette {
			colors: [("accent".into(), "#1A237E".into())].into(),
			..Default::default()
		};
		let themed_dark = recolor(
			builtin_colors(true, Variant::Standard),
			extension_palette(&dark_accent).unwrap(),
		);
		assert_eq!(themed_dark.accent_text, Color32::WHITE);
		assert!(contrast(themed_dark.accent_text, themed_dark.accent) >= 4.5);

		// Explicit accent_text and mention colors in the theme are preserved.
		let explicit = extensions::ThemePalette {
			colors: [
				("accent".into(), "#F5E042".into()),
				("accent_text".into(), "#1A1405".into()),
				("mention_bg".into(), "#332612".into()),
				("mention_text".into(), "#F3D899".into()),
			]
			.into(),
			..Default::default()
		};
		let themed_explicit = recolor(
			builtin_colors(true, Variant::Standard),
			extension_palette(&explicit).unwrap(),
		);
		assert_eq!(themed_explicit.accent_text, rgb(0x1A1405));
		assert_eq!(themed_explicit.mention_bg, rgb(0x332612));
		assert_eq!(themed_explicit.mention_text, rgb(0xF3D899));

		// End-to-end resolved_colors with an installed extension theme.
		let _css_guard = crate::css_theme::TEST_ACTIVE_CSS_LOCK
			.lock()
			.unwrap_or_else(|e| e.into_inner());
		crate::css_theme::clear_active_css();
		let mut theme = extensions::Theme::default();
		theme.dark.colors.insert("accent".into(), "#F5E042".into());
		set_extension_theme(Some(&theme));
		assert!(theme_sets_accent(true));
		let resolved = resolved_colors(true, Variant::Standard);
		assert_eq!(resolved.accent, rgb(0xF5E042));
		assert_eq!(resolved.accent_text, Color32::BLACK);
		assert!(contrast(resolved.accent_text, resolved.accent) >= 4.5);
		set_extension_theme(None);
	}

	#[test]
	fn contrast_text_and_search_highlight_adapt_to_theme() {
		// Light/yellow/white surfaces take dark foreground; dark surfaces take white.
		assert_eq!(contrast_text(rgb(0xF1C40F)), Color32::BLACK);
		assert_eq!(contrast_text(Color32::WHITE), Color32::BLACK);
		assert_eq!(contrast_text(Color32::BLACK), Color32::WHITE);
		assert_eq!(contrast_text(rgb(0x1A237E)), Color32::WHITE);
		assert_eq!(contrast_text(PRIMARY), Color32::WHITE);

		// Every semantic pill token in light and dark modes clears WCAG AA (4.5:1).
		for dark in [true, false] {
			let palette = builtin_colors(dark, Variant::Standard);
			for bg in [
				palette.danger,
				palette.muted,
				palette.positive,
				palette.warning,
				palette.accent,
			] {
				let fg = contrast_text(bg);
				assert!(
					contrast(fg, bg) >= 4.5,
					"dark={dark} bg={bg:?} fg={fg:?} contrast={}",
					contrast(fg, bg)
				);
			}
		}

		// Search highlight derives its hue from palette.warning and adapts to theme overrides.
		let dark = builtin_colors(true, Variant::Standard);
		let light = builtin_colors(false, Variant::Standard);
		assert_ne!(dark.search_highlight(), light.search_highlight());
		let authored = extensions::ThemePalette {
			colors: [("warning".into(), "#40C8FF".into())].into(),
			..Default::default()
		};
		let themed = recolor(dark, extension_palette(&authored).unwrap());
		assert_eq!(
			themed.search_highlight(),
			Color32::from_rgba_unmultiplied(0x40, 0xC8, 0xFF, 85)
		);
	}

	#[test]
	fn opaque_presets_keep_readable_text_and_keys_round_trip() {
		for variant in Variant::ALL {
			assert_eq!(Variant::from_key(variant.key()), Some(variant));
			for dark in [true, false] {
				let p = colors(dark, variant);
				assert_eq!(p.canvas, p.chat);
				assert_eq!(p.surface, p.sidebar);
				if p.backdrop.is_none() {
					assert!(
						contrast(p.text, p.chat) >= 7.0,
						"{variant:?} dark={dark} body text contrast {:.2}",
						contrast(p.text, p.chat)
					);
					assert!(
						contrast(p.muted, p.sidebar) >= 4.5,
						"{variant:?} dark={dark} muted text contrast {:.2}",
						contrast(p.muted, p.sidebar)
					);
					assert!(
						contrast(p.accent_text, p.accent) >= 4.5,
						"{variant:?} dark={dark} accent text contrast {:.2}",
						contrast(p.accent_text, p.accent)
					);
				} else {
					assert!(variant.is_gradient());
				}
			}
		}
		assert_eq!(Variant::from_key("nonsense"), None);
		assert_eq!(Variant::from_u8(200), Variant::Standard);

		{
			for variant in Variant::ALL {
				for dark in [false, true] {
					let base = colors(dark, variant);
					let popup = opaque_surfaces(base);
					for surface in [
						popup.base,
						popup.sidebar,
						popup.chat,
						popup.raised,
						popup.canvas,
						popup.surface,
					] {
						assert_eq!(surface.a(), 255);
					}
					assert_eq!(popup.text, base.text);
				}
			}
		}
	}

	#[test]
	fn discord_default_theme_uses_blurple_and_migrates_legacy_keys() {
		assert_eq!(Variant::default(), Variant::Standard);
		assert_eq!(DEFAULT_PRIMARY_RGB, 0x5865f2);
		let blurple = rgb(0x5865f2);
		for (dark, variant) in [
			(true, Variant::Standard),
			(false, Variant::Standard),
			(true, Variant::Ash),
			(true, Variant::Onyx),
		] {
			let p = builtin_colors(dark, variant);
			assert_eq!(p.accent, blurple, "{variant:?} dark={dark}");
			assert_eq!(p.accent_text, Color32::WHITE);
			assert!(contrast(p.accent_text, p.accent) >= 4.5);
			assert!(contrast(p.text, p.chat) >= 7.0);
			assert!(contrast(p.muted, p.sidebar) >= 4.5);
		}
		// MashCord Classic remains available with its azure accent in both dark and light modes.
		for dark in [true, false] {
			let classic = builtin_colors(dark, Variant::MashCord);
			assert_eq!(classic.accent, MASHCORD_PRIMARY);
			assert!(contrast(classic.text, classic.chat) >= 7.0);
			assert!(contrast(classic.muted, classic.sidebar) >= 4.5);
			assert!(contrast(classic.accent_text, classic.accent) >= 4.5);
		}
		// All current and legacy persisted preset keys resolve cleanly.
		for (key, expected) in [
			("standard", Variant::Standard),
			("discord", Variant::Standard),
			("ash", Variant::Ash),
			("onyx", Variant::Onyx),
			("eclipse", Variant::Onyx),
			("mashcord", Variant::MashCord),
			("slate", Variant::Slate),
			("nightfall", Variant::Nightfall),
			("midnight-blurple", Variant::Nightfall),
			("ember", Variant::Ember),
			("crimson-moon", Variant::Ember),
			("verdant", Variant::Verdant),
			("forest", Variant::Verdant),
			("afterglow", Variant::Afterglow),
			("sunset", Variant::Afterglow),
			("custom-gradient", Variant::CustomGradient),
			("custom", Variant::CustomGradient),
		] {
			assert_eq!(Variant::from_key(key), Some(expected), "key={key}");
		}
	}

	#[test]
	fn ui_density_scaling_is_monotonic_and_bounded() {
		let compact = density_spacing(UiDensity::Compact, [8, 8], [12, 6], 32);
		let default = density_spacing(UiDensity::Default, [8, 8], [12, 6], 32);
		let spacious = density_spacing(UiDensity::Spacious, [8, 8], [12, 6], 32);
		assert!(compact.0.y < default.0.y && default.0.y < spacious.0.y);
		assert!(compact.1.x < default.1.x && default.1.x < spacious.1.x);
		assert!(compact.2 < default.2 && default.2 < spacious.2);
		assert!(compact.3 < default.3 && default.3 < spacious.3);
		// Extreme extension inputs stay within safe bounds.
		let tiny = density_spacing(UiDensity::Compact, [0, 0], [0, 0], 1);
		assert!(tiny.0.x >= 4.0 && tiny.1.y >= 3.0 && tiny.2 >= 24.0);
		let huge = density_spacing(UiDensity::Spacious, [255, 255], [255, 255], 255);
		assert!(huge.0.x <= 24.0 && huge.1.x <= 24.0 && huge.1.y <= 16.0 && huge.2 <= 48.0);
	}

	#[test]
	fn apply_saturation_identity_grayscale_midpoint_and_wcag_contrast() {
		let vivid = Color32::from_rgb(0x58, 0x65, 0xF2);
		// 100% is exact identity (default global saturation is 100%).
		assert_eq!(saturation_percent(), 100);
		assert_eq!(apply_saturation(vivid), vivid);
		assert_eq!(apply_saturation_at(vivid, 100), vivid);

		// 0% yields exact Rec. 709 grayscale with equal RGB channels.
		let luma = (0.2126 * f32::from(0x58_u8)
			+ 0.7152 * f32::from(0x65_u8)
			+ 0.0722 * f32::from(0xF2_u8))
		.round() as u8;
		let gray = apply_saturation_at(vivid, 0);
		assert_eq!(gray, Color32::from_rgb(luma, luma, luma));
		assert_eq!(gray.r(), gray.g());
		assert_eq!(gray.g(), gray.b());

		// 50% yields the exact midpoint between grayscale luma and the original channels.
		let luma_f =
			0.2126 * f32::from(0x58_u8) + 0.7152 * f32::from(0x65_u8) + 0.0722 * f32::from(0xF2_u8);
		let expected_mid = Color32::from_rgb(
			(luma_f + (f32::from(0x58_u8) - luma_f) * 0.5).round() as u8,
			(luma_f + (f32::from(0x65_u8) - luma_f) * 0.5).round() as u8,
			(luma_f + (f32::from(0xF2_u8) - luma_f) * 0.5).round() as u8,
		);
		assert_eq!(apply_saturation_at(vivid, 50), expected_mid);

		// Translucent colors preserve alpha and stay grayscale at 0%.
		let translucent = Color32::from_rgba_unmultiplied(0xE6, 0x7E, 0x22, 96);
		let translucent_gray = apply_saturation_at(translucent, 0);
		let [r, g, b, a] = translucent_gray.to_srgba_unmultiplied();
		assert_eq!(a, 96);
		assert!((i16::from(r) - i16::from(g)).abs() <= 1);
		assert!((i16::from(g) - i16::from(b)).abs() <= 1);

		// Desaturating built-in palettes keeps chromatic tokens grayscale at 0% and preserves WCAG AA.
		for dark in [true, false] {
			for variant in Variant::ALL {
				let base = builtin_colors(dark, variant);
				assert_eq!(apply_palette_saturation(base, 100), base);
				for percent in [0_u8, 50] {
					let p = apply_palette_saturation(base, percent);
					assert!(
						contrast(p.accent_text, p.accent) >= 4.5,
						"accent contrast failed for {variant:?} dark={dark} sat={percent}"
					);
					let surface = p.backdrop.map_or(p.chat.to_opaque(), |[top, bottom]| {
						mix(top, bottom, 0.5).to_opaque().blend(p.chat)
					});
					assert!(
						contrast(p.link, surface) >= 4.5,
						"link contrast failed for {variant:?} dark={dark} sat={percent}"
					);
					assert!(
						contrast(p.mention_text, surface) >= 4.5,
						"mention_text contrast failed for {variant:?} dark={dark} sat={percent}"
					);
					if percent == 0 {
						for color in [
							p.accent,
							p.link,
							p.positive,
							p.warning,
							p.danger,
							p.mention_text,
						] {
							assert_eq!(color.r(), color.g());
							assert_eq!(color.g(), color.b());
						}
						if let Some([top, bottom]) = p.backdrop {
							assert_eq!(top.r(), top.g());
							assert_eq!(bottom.r(), bottom.g());
						}
					}
				}
			}
		}
	}

	#[test]
	fn custom_gradient_clamping_sampling_and_mesh_rendering() {
		let empty = CustomGradient {
			stops: vec![],
			angle_deg: 900,
			blend: 250,
		}
		.clamped();
		assert!(empty.is_valid());
		assert_eq!(empty.stops.len(), CustomGradient::DEFAULT_STOPS.len());
		assert_eq!(empty.angle_deg, 360);
		assert_eq!(empty.blend, 100);

		let single = CustomGradient {
			stops: vec![[0x58, 0x65, 0xF2]],
			angle_deg: 45,
			blend: 50,
		}
		.clamped();
		assert!(single.is_valid());
		assert_eq!(single.stops.len(), CustomGradient::MIN_STOPS);

		let oversized = CustomGradient {
			stops: vec![[1, 2, 3]; 8],
			angle_deg: 180,
			blend: 100,
		}
		.clamped();
		assert!(oversized.is_valid());
		assert_eq!(oversized.stops.len(), CustomGradient::MAX_STOPS);

		// Five-stop gradient sampling hits endpoints and intermediate stops cleanly.
		let five = CustomGradient {
			stops: vec![
				[0xFF, 0x00, 0x00],
				[0xFF, 0xFF, 0x00],
				[0x00, 0xFF, 0x00],
				[0x00, 0xFF, 0xFF],
				[0x00, 0x00, 0xFF],
			],
			angle_deg: 90,
			blend: 100,
		};
		let stops = custom_gradient_stops(&five);
		assert_eq!(stops.len(), 5);
		assert_eq!(sample_gradient(&stops, -1.0), stops[0]);
		assert_eq!(sample_gradient(&stops, 0.5), stops[2]);
		assert_eq!(sample_gradient(&stops, 2.0), stops[4]);

		// Rendering a multi-stop mesh into a headless context emits a valid 9x9 vertex grid.
		let ctx = egui::Context::default();
		let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640.0, 480.0));
		let mut output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(rect),
				..Default::default()
			},
			|ui| {
				paint_gradient_mesh(ui.painter(), rect, &stops, five.angle_deg);
			},
		);
		let mesh_vertices: usize = output
			.shapes
			.iter()
			.filter_map(|clipped| match &clipped.shape {
				egui::Shape::Mesh(mesh) => Some(mesh.vertices.len()),
				_ => None,
			})
			.sum();
		output.textures_delta.clear();
		assert_eq!(mesh_vertices, 81);
	}

	#[cfg(target_os = "linux")]
	#[test]
	fn linux_custom_titlebar_resize_handles_do_not_overlap_caption_buttons() {
		let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(800.0, 600.0));
		let handles = resize_handles(viewport);
		let north = handles
			.iter()
			.find(|(_, dir, _)| *dir == egui::ResizeDirection::North)
			.unwrap()
			.0;
		let east = handles
			.iter()
			.find(|(_, dir, _)| *dir == egui::ResizeDirection::East)
			.unwrap()
			.0;
		let north_east = handles
			.iter()
			.find(|(_, dir, _)| *dir == egui::ResizeDirection::NorthEast)
			.unwrap()
			.0;
		assert!(
			north.is_positive(),
			"north resize handle must remain active"
		);
		assert!(east.is_positive(), "east resize handle must remain active");
		assert!(
			!north_east.is_positive(),
			"north-east handle must not cover the Linux caption corner"
		);

		let render_strip = |ctx: &egui::Context,
		                    height: f32,
		                    right_inset: f32,
		                    events: Vec<egui::Event>|
		 -> ([egui::Rect; 3], Vec<egui::ViewportCommand>) {
			let mut buttons = [egui::Rect::NOTHING; 3];
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(viewport),
					focused: true,
					events,
					..Default::default()
				},
				|ui| {
					egui::Panel::top("linux-caption-strip")
						.exact_size(height)
						.show_separator_line(false)
						.frame(egui::Frame::NONE)
						.show(ui, |ui| {
							let strip = ui.max_rect();
							ui.scope_builder(
								egui::UiBuilder::new()
									.max_rect(egui::Rect::from_min_max(
										strip.left_top(),
										strip.right_bottom() - egui::vec2(right_inset, 0.0),
									))
									.layout(egui::Layout::right_to_left(egui::Align::Center)),
								|ui| {
									buttons = gtk_window_controls(ui);
								},
							);
						});
					window_resize_if(ui.ctx(), true);
				},
			);
			let commands = output.viewport_output[&egui::ViewportId::ROOT]
				.commands
				.clone();
			output.drop_without_applying_deltas();
			(buttons, commands)
		};

		// Every Linux header strip layout: flush right, title bar (12 pt inset),
		// login header (56 pt / 16 pt inset), and sign-in header (60 pt / 0 pt inset).
		for (height, right_inset) in [
			(TITLE_BAR_HEIGHT, 0.0),
			(TITLE_BAR_HEIGHT, 12.0),
			(56.0, 16.0),
			(60.0, 0.0),
		] {
			let ctx = egui::Context::default();
			let (buttons, _) = render_strip(&ctx, height, right_inset, vec![]);
			for (name, button_rect) in [
				("Close", buttons[0]),
				("Maximize", buttons[1]),
				("Minimize", buttons[2]),
			] {
				assert!(
					button_rect.is_positive(),
					"{name} rect must be allocated for height={height} inset={right_inset}"
				);
				assert!(
					north.right() <= button_rect.left(),
					"north handle ({north:?}) extends above {name} ({button_rect:?}) \
					 for height={height} right_inset={right_inset}"
				);
				assert!(
					east.top() >= button_rect.bottom(),
					"east handle ({east:?}) starts beside {name} ({button_rect:?}) \
					 for height={height} right_inset={right_inset}"
				);
				for &(handle, direction, _) in
					handles.iter().filter(|(rect, ..)| rect.is_positive())
				{
					assert!(
						!handle.intersects(button_rect),
						"resize handle {direction:?} ({handle:?}) overlaps {name} ({button_rect:?}) \
						 for height={height} right_inset={right_inset}"
					);
				}
			}
		}

		// Hit-test the flush-right title bar where Close's upper-right quadrant sits inside
		// the former 12x12 NorthEast corner box, and confirm North/East edges still resize.
		let ctx = egui::Context::default();
		let ([close, maximize, minimize], _) = render_strip(&ctx, TITLE_BAR_HEIGHT, 0.0, vec![]);
		let pointer = |pos: egui::Pos2, pressed: bool| {
			vec![
				egui::Event::PointerMoved(pos),
				egui::Event::PointerButton {
					pos,
					button: egui::PointerButton::Primary,
					pressed,
					modifiers: egui::Modifiers::NONE,
				},
			]
		};
		for (pos, expected) in [
			(
				close.right_top() + egui::vec2(-2.0, 2.0),
				egui::ViewportCommand::Close,
			),
			(maximize.center(), egui::ViewportCommand::Maximized(true)),
			(minimize.center(), egui::ViewportCommand::Minimized(true)),
		] {
			let (_, press_cmds) = render_strip(&ctx, TITLE_BAR_HEIGHT, 0.0, pointer(pos, true));
			assert!(
				press_cmds.is_empty(),
				"pressing caption button at {pos:?} must not begin resize: {press_cmds:?}"
			);
			let (_, release_cmds) = render_strip(&ctx, TITLE_BAR_HEIGHT, 0.0, pointer(pos, false));
			assert_eq!(
				release_cmds,
				[expected],
				"clicking caption button at {pos:?}"
			);
		}

		let (_, north_cmds) = render_strip(
			&ctx,
			TITLE_BAR_HEIGHT,
			0.0,
			pointer(egui::pos2(viewport.center().x, 2.0), true),
		);
		assert_eq!(
			north_cmds,
			[egui::ViewportCommand::BeginResize(
				egui::ResizeDirection::North
			)]
		);
		render_strip(
			&ctx,
			TITLE_BAR_HEIGHT,
			0.0,
			pointer(egui::pos2(viewport.center().x, 2.0), false),
		);
		let (_, east_cmds) = render_strip(
			&ctx,
			TITLE_BAR_HEIGHT,
			0.0,
			pointer(
				egui::pos2(viewport.right() - 2.0, WINDOW_CAPTION_HEIGHT + 20.0),
				true,
			),
		);
		assert_eq!(
			east_cmds,
			[egui::ViewportCommand::BeginResize(
				egui::ResizeDirection::East
			)]
		);
	}
}

/// Release channel shown in the title bar; stable builds show nothing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Channel {
	#[default]
	Stable,
	Nightly,
	Dev,
}
#[derive(Clone, Copy, Debug, Default)]
pub struct Build {
	pub channel: Channel,
	pub version: &'static str,
}
/// Gradient release pill with a glow, a channel glyph and the version. None for stable builds.
pub fn build_badge(ui: &mut egui::Ui, build: Build) -> Option<egui::Response> {
	let (label, hint, stops) = match build.channel {
		Channel::Stable => return None,
		Channel::Nightly => (
			"NIGHTLY",
			"Nightly build from the latest main. Unofficial client; live compatibility is unverified.",
			[rgb(DEFAULT_PRIMARY_RGB), rgb(0x7bd0ff)],
		),
		Channel::Dev => (
			"DEV",
			"Local development build. Unofficial client; live compatibility is unverified.",
			[rgb(0xe8a33d), rgb(0xe8590c)],
		),
	};
	let font = FontId::new(10.0, semibold_family(ui.ctx()));
	let title = ui
		.painter()
		.layout_no_wrap(label.to_owned(), font, Color32::WHITE);
	let version = (!build.version.is_empty()).then(|| {
		ui.painter().layout_no_wrap(
			format!("v{}", build.version),
			FontId::monospace(10.0),
			Color32::from_white_alpha(210),
		)
	});
	const HEIGHT: f32 = 20.0;
	const PAD: f32 = 8.0;
	const GLYPH: f32 = 12.0;
	let width = PAD
		+ GLYPH
		+ 5.0 + title.size().x
		+ version.as_ref().map_or(0.0, |v| 13.0 + v.size().x)
		+ PAD;
	let (rect, response) = ui.allocate_exact_size(egui::vec2(width, HEIGHT), egui::Sense::hover());
	let painter = ui.painter();
	let radius = HEIGHT / 2.0;
	// Soft glow, then a pill whose caps carry the gradient end colours.
	painter.rect_filled(
		rect.expand(3.0),
		radius + 3.0,
		stops[0].gamma_multiply(0.14),
	);
	painter.rect_filled(
		rect.expand(1.0),
		radius + 1.0,
		stops[0].gamma_multiply(0.22),
	);
	let left = egui::pos2(rect.left() + radius, rect.center().y);
	let right = egui::pos2(rect.right() - radius, rect.center().y);
	painter.circle_filled(left, radius, stops[0]);
	painter.circle_filled(right, radius, stops[1]);
	let mut mesh = egui::Mesh::default();
	mesh.colored_vertex(egui::pos2(left.x, rect.top()), stops[0]);
	mesh.colored_vertex(egui::pos2(right.x, rect.top()), stops[1]);
	mesh.colored_vertex(egui::pos2(right.x, rect.bottom()), stops[1]);
	mesh.colored_vertex(egui::pos2(left.x, rect.bottom()), stops[0]);
	mesh.add_triangle(0, 1, 2);
	mesh.add_triangle(0, 2, 3);
	painter.add(egui::Shape::mesh(mesh));
	// Top highlight line for a glassy edge.
	painter.line_segment(
		[
			egui::pos2(rect.left() + radius, rect.top() + 1.0),
			egui::pos2(rect.right() - radius, rect.top() + 1.0),
		],
		Stroke::new(1.0, Color32::from_white_alpha(56)),
	);
	let glyph = egui::Rect::from_center_size(
		egui::pos2(rect.left() + PAD + GLYPH / 2.0, rect.center().y),
		egui::Vec2::splat(GLYPH),
	);
	match build.channel {
		Channel::Nightly => {
			// Crescent moon: a white disc with a pill-coloured bite.
			painter.circle_filled(glyph.center(), 4.6, Color32::WHITE);
			painter.circle_filled(glyph.center() + egui::vec2(2.4, -1.8), 4.0, stops[0]);
		}
		Channel::Dev | Channel::Stable => {
			// Code chevrons: < >
			let s = Stroke::new(1.5, Color32::WHITE);
			let c = glyph.center();
			painter.line_segment([c + egui::vec2(-1.5, -3.5), c + egui::vec2(-4.5, 0.0)], s);
			painter.line_segment([c + egui::vec2(-4.5, 0.0), c + egui::vec2(-1.5, 3.5)], s);
			painter.line_segment([c + egui::vec2(1.5, -3.5), c + egui::vec2(4.5, 0.0)], s);
			painter.line_segment([c + egui::vec2(4.5, 0.0), c + egui::vec2(1.5, 3.5)], s);
		}
	}
	let mut x = glyph.right() + 5.0;
	painter.galley(
		egui::pos2(x, rect.center().y - title.size().y / 2.0),
		title.clone(),
		Color32::WHITE,
	);
	x += title.size().x;
	if let Some(version) = version {
		x += 6.0;
		painter.line_segment(
			[
				egui::pos2(x, rect.top() + 5.0),
				egui::pos2(x, rect.bottom() - 5.0),
			],
			Stroke::new(1.0, Color32::from_white_alpha(90)),
		);
		x += 7.0;
		painter.galley(
			egui::pos2(x, rect.center().y - version.size().y / 2.0),
			version,
			Color32::WHITE,
		);
	}
	Some(response.on_hover_text(hint))
}

/// Discord-style settings row with a pill switch on the right. Clicking anywhere on the row
/// toggles `enabled`; the accessible label is `label`.
/// Blur control. Every compositor MashCord targets (macOS, DWM acrylic, KDE and Wayland blur)
/// only turns its own fixed blur on or off, so a strength slider would promise control that
/// does not exist. The stored percentage stays for themes: zero is off, anything else on.
pub fn blur_control(ui: &mut egui::Ui, label: &str, hint: &str, blur: &mut u8) -> egui::Response {
	let mut on = *blur > 0;
	let response = switch(ui, label, Some(hint), &mut on);
	if response.changed() {
		*blur = if on { 50 } else { 0 };
	}
	response
}

pub fn switch(
	ui: &mut egui::Ui,
	label: &str,
	description: Option<&str>,
	enabled: &mut bool,
) -> egui::Response {
	let label = crate::i18n::translate_if_key(label);
	let description = description.map(crate::i18n::translate_if_key);
	let p = palette(ui);
	let width = ui.available_width();
	let text_width = (width - 64.0).max(80.0);
	let title = ui.painter().layout(
		label.to_owned(),
		FontId::new(16.0, medium_family(ui.ctx())),
		p.text_strong,
		text_width,
	);
	let detail = description.map(|text| {
		ui.painter().layout(
			text.to_owned(),
			FontId::proportional(13.0),
			p.muted,
			text_width,
		)
	});
	let pad_y = match ui_density() {
		UiDensity::Compact => 5.0,
		UiDensity::Default => 8.0,
		UiDensity::Spacious => 11.0,
	};
	let text_height = title.size().y + detail.as_ref().map_or(0.0, |d| d.size().y + 4.0);
	let (rect, mut response) = ui.allocate_exact_size(
		egui::vec2(width, text_height.max(24.0) + pad_y * 2.0),
		egui::Sense::click(),
	);
	if response.clicked() {
		*enabled = !*enabled;
		response.mark_changed();
	}
	response.widget_info(|| {
		egui::WidgetInfo::selected(egui::Role::CheckBox, ui.is_enabled(), *enabled, &label)
	});
	let painter = ui.painter();
	let mut y = rect.top() + pad_y;
	painter.galley(egui::pos2(rect.left(), y), title.clone(), p.text_strong);
	y += title.size().y + 4.0;
	if let Some(detail) = detail {
		painter.galley(egui::pos2(rect.left(), y), detail, p.muted);
	}
	let pill = egui::Rect::from_center_size(
		egui::pos2(
			rect.right() - 20.0,
			rect.top() + pad_y + title.size().y / 2.0,
		),
		egui::vec2(40.0, 24.0),
	);
	// The knob slides and the track tints over `animation_time`; settled switches are static.
	let on = ui.ctx().animate_bool_with_time_and_easing(
		response.id.with("switch"),
		*enabled,
		ui.style().animation_time * 1.25,
		egui::emath::easing::cubic_out,
	);
	let mut fill = p.base.lerp_to_gamma(p.accent, on);
	if !ui.is_enabled() {
		fill = fill.gamma_multiply(0.4);
	}
	painter.rect_filled(pill, 12, fill);
	painter.rect_stroke(
		pill,
		12,
		Stroke::new(1.0, p.border.lerp_to_gamma(fill, on)),
		egui::StrokeKind::Inside,
	);
	let knob = egui::pos2(
		egui::lerp((pill.left() + 12.0)..=(pill.right() - 12.0), on),
		pill.center().y,
	);
	painter.circle_filled(knob, 9.0, Color32::WHITE);
	if response.has_focus() {
		painter.rect_stroke(
			pill.expand(3.0),
			15,
			Stroke::new(2.0, p.accent),
			egui::StrokeKind::Outside,
		);
	}
	response
}

/// Height of every [`button`]; dialog footers size their action row from it.
pub const BUTTON_HEIGHT: f32 = 38.0;
/// Height of every [`Select`] picker.
pub const SELECT_HEIGHT: f32 = 40.0;

/// Visual weight of an inline [`button`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ButtonKind {
	/// Accent-filled confirming action. One per surface.
	Primary,
	/// Destructive confirming action.
	Danger,
	/// Borderless companion, used for "Cancel".
	Neutral,
	/// Bordered companion for a secondary but non-dismissing action.
	Outline,
}

/// Compact inline button. Sizes, radius, focus ring and disabled styling are identical
/// everywhere: dialog footers, settings toolbars and page headers all use this.
pub fn button(ui: &mut egui::Ui, label: &str, kind: ButtonKind) -> egui::Response {
	sized_button(ui, label, kind, false)
}

/// [`button`] stretched to the available width, for a popout's closing action.
pub fn full_width_button(ui: &mut egui::Ui, label: &str, kind: ButtonKind) -> egui::Response {
	sized_button(ui, label, kind, true)
}

fn sized_button(ui: &mut egui::Ui, label: &str, kind: ButtonKind, full: bool) -> egui::Response {
	let label = crate::i18n::translate_if_key(label);
	let p = palette(ui);
	let (fill, stroke, text) = match kind {
		ButtonKind::Primary => (p.accent, Stroke::NONE, p.accent_text),
		ButtonKind::Danger => (p.danger, Stroke::NONE, Color32::WHITE),
		ButtonKind::Neutral => (Color32::TRANSPARENT, Stroke::NONE, p.text),
		ButtonKind::Outline => (
			Color32::TRANSPARENT,
			Stroke::new(1.0, p.border),
			p.text_strong,
		),
	};
	let font = FontId::new(14.0, medium_family(ui.ctx()));
	let galley = ui
		.painter()
		.layout_no_wrap(label.to_owned(), font, Color32::WHITE);
	let width = if full {
		ui.available_width()
	} else {
		(galley.size().x + 32.0).max(if kind == ButtonKind::Neutral {
			72.0
		} else {
			92.0
		})
	};
	let (rect, response) =
		ui.allocate_exact_size(egui::vec2(width, BUTTON_HEIGHT), egui::Sense::click());
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label));
	let enabled = ui.is_enabled();
	let hot = response.hovered() || response.has_focus();
	let fill = if !enabled {
		fill.gamma_multiply(0.4)
	} else if response.is_pointer_button_down_on() {
		fill.gamma_multiply(0.82)
	} else if hot {
		match kind {
			ButtonKind::Neutral | ButtonKind::Outline => p.hover,
			_ => fill.linear_multiply(1.1),
		}
	} else {
		fill
	};
	let text = if enabled {
		text
	} else {
		text.gamma_multiply(0.5)
	};
	let painter = ui.painter();
	painter.rect(rect, 8, fill, stroke, egui::StrokeKind::Inside);
	if response.has_focus() {
		painter.rect_stroke(
			rect.expand(2.0),
			10,
			Stroke::new(2.0, p.accent),
			egui::StrokeKind::Outside,
		);
	}
	painter.galley_with_override_text_color(
		rect.center() - galley.size() * 0.5,
		galley.clone(),
		text,
	);
	response
}

/// Uppercase label above a form control.
pub fn label(ui: &mut egui::Ui, text: &str) -> egui::Response {
	let text = crate::i18n::translate_if_key(text);
	let colors = palette(ui);
	let response = ui.label(eyebrow(ui, text, colors.muted));
	ui.add_space(6.0);
	response
}

/// Small muted explanation under a form control.
pub fn hint(ui: &mut egui::Ui, text: &str) {
	let text = crate::i18n::translate_if_key(text);
	let colors = palette(ui);
	ui.add_space(4.0);
	ui.add(egui::Label::new(RichText::new(text).size(12.0).color(colors.muted)).wrap());
}

/// Text input with the dialog's inset fill and an accent focus ring.
pub fn input(ui: &mut egui::Ui, edit: egui::TextEdit<'_>) -> egui::Response {
	let colors = palette(ui);
	let response = ui.add(
		edit.desired_width(f32::INFINITY)
			.background_color(colors.base)
			.frame(
				egui::Frame::new()
					.fill(colors.base)
					.corner_radius(8)
					.inner_margin(egui::Margin::symmetric(12, 9)),
			),
	);
	let stroke = if response.has_focus() {
		Stroke::new(2.0, colors.accent)
	} else {
		Stroke::new(1.0, colors.border)
	};
	ui.painter()
		.rect_stroke(response.rect, 8, stroke, egui::StrokeKind::Inside);
	response
}

/// Severity of a [`notice`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Level {
	Info,
	Success,
	Warning,
	Error,
}

/// Tinted callout used for dialog status, permission and failure messages. Replaces the bare
/// coloured labels these dialogs used to print.
pub fn notice(ui: &mut egui::Ui, level: Level, text: &str) {
	let text = crate::i18n::translate_if_key(text);
	let colors = palette(ui);
	let (tint, icon) = match level {
		Level::Info => (colors.accent, crate::icons::Icon::Help),
		Level::Success => (colors.positive, crate::icons::Icon::Check),
		Level::Warning => (colors.warning, crate::icons::Icon::ShieldWarning),
		Level::Error => (colors.danger, crate::icons::Icon::ShieldWarning),
	};
	egui::Frame::new()
		.fill(tint.gamma_multiply(0.13))
		.stroke(Stroke::new(1.0, tint.gamma_multiply(0.45)))
		.corner_radius(8)
		.inner_margin(egui::Margin::symmetric(12, 10))
		.show(ui, |ui| {
			ui.set_width(ui.available_width());
			ui.horizontal_top(|ui| {
				ui.spacing_mut().item_spacing.x = 8.0;
				let (rect, _) =
					ui.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
				crate::icons::paint(ui.painter(), icon, rect, tint);
				ui.add(egui::Label::new(RichText::new(text).size(13.0).color(colors.text)).wrap());
			});
		});
}

/// Horizontal rule between settings sections. One spacing rhythm everywhere.
pub fn divider(ui: &mut egui::Ui) {
	ui.add_space(24.0);
	ui.separator();
	ui.add_space(24.0);
}

/// Heading at the top of a settings page, matching the server and channel settings pages.
pub fn page_title(ui: &mut egui::Ui, title: &str) {
	let title = crate::i18n::translate_if_key(title);
	let p = palette(ui);
	ui.add(egui::Label::new(semibold(ui, title, 20.0).color(p.text_strong)).wrap());
	ui.add_space(12.0);
}

/// Top of a settings page: title and supporting line on the left, optional `actions` laid out
/// right-to-left on the same row. Every server and channel settings page opens with this.
pub fn page_header(
	ui: &mut egui::Ui,
	title: &str,
	subtitle: Option<&str>,
	actions: impl FnOnce(&mut egui::Ui),
) {
	let title = crate::i18n::translate_if_key(title);
	let subtitle = subtitle.map(crate::i18n::translate_if_key);
	let p = palette(ui);
	// Actions take only their natural width from the right; with none, the title and
	// subtitle get the whole row.
	ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
		ui.spacing_mut().item_spacing.x = 8.0;
		actions(ui);
		let width = ui.available_width();
		ui.allocate_ui_with_layout(
			egui::vec2(width, 0.0),
			egui::Layout::top_down(egui::Align::Min),
			|ui| {
				ui.set_width(width);
				ui.spacing_mut().item_spacing.y = 4.0;
				ui.add(egui::Label::new(semibold(ui, title, 20.0).color(p.text_strong)).wrap());
				if let Some(subtitle) = subtitle {
					ui.add(
						egui::Label::new(RichText::new(subtitle).size(14.0).color(p.muted)).wrap(),
					);
				}
			},
		);
	});
	ui.add_space(20.0);
}

/// Title of a settings group, with an optional supporting line under it.
pub fn section(ui: &mut egui::Ui, title: &str, help: Option<&str>) {
	let title = crate::i18n::translate_if_key(title);
	let help = help.map(crate::i18n::translate_if_key);
	let p = palette(ui);
	ui.label(medium(ui, title, 16.0).color(p.text_strong));
	if let Some(help) = help {
		ui.add(egui::Label::new(RichText::new(help).size(13.0).color(p.muted)).wrap());
	}
	ui.add_space(6.0);
}

/// Height for a virtualized list that fills the rest of a settings page, leaving `reserved`
/// pixels for the controls below it. Keeps every list scrolling against the page instead of
/// guessing a height from the window size.
pub fn list_height(ui: &egui::Ui, reserved: f32) -> f32 {
	(ui.available_height() - reserved).max(160.0)
}

/// Rounded settings card that groups related rows on the raised surface.
pub fn card<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
	let p = palette(ui);
	let margin = match ui_density() {
		UiDensity::Compact => egui::Margin::symmetric(12, 8),
		UiDensity::Default => egui::Margin::symmetric(16, 12),
		UiDensity::Spacious => egui::Margin::symmetric(20, 16),
	};
	egui::Frame::new()
		.fill(p.raised)
		.stroke(Stroke::new(1.0, p.border))
		.corner_radius(8)
		.inner_margin(margin)
		.show(ui, |ui| {
			ui.set_width(ui.available_width());
			add(ui)
		})
		.inner
}

/// Shared chrome for clickable cards; callers retain their own layout and response.
pub fn interactive_card_frame(ui: &egui::Ui, response: &egui::Response) -> egui::Frame {
	let p = palette(ui);
	let hot = ui.is_enabled() && (response.hovered() || response.has_focus());
	egui::Frame::new()
		.fill(if hot { p.hover } else { p.raised })
		.stroke(Stroke::new(1.0, if hot { p.accent } else { p.border }))
		.corner_radius(8)
}

/// Centered icon, title and explanation for empty, idle and loading views.
pub fn empty_state(ui: &mut egui::Ui, icon: crate::icons::Icon, title: &str, detail: &str) {
	let title = crate::i18n::translate_if_key(title);
	let detail = crate::i18n::translate_if_key(detail);
	let p = palette(ui);
	egui::Frame::new()
		.inner_margin(egui::Margin::symmetric(24, 40))
		.show(ui, |ui| {
			ui.set_width(ui.available_width());
			ui.vertical_centered(|ui| {
				ui.spacing_mut().item_spacing.y = 6.0;
				let (rect, _) =
					ui.allocate_exact_size(egui::Vec2::splat(56.0), egui::Sense::hover());
				ui.painter()
					.circle_filled(rect.center(), 28.0, p.muted.gamma_multiply(0.3));
				crate::icons::paint(ui.painter(), icon, rect.shrink(16.0), p.text);
				ui.add_space(8.0);
				ui.add(egui::Label::new(semibold(ui, title, 15.0).color(p.text_strong)).wrap());
				ui.add(egui::Label::new(RichText::new(detail).size(13.0).color(p.muted)).wrap());
			});
		});
}

/// Unsaved-change status and actions. Returns `(save_clicked, reset_clicked)`.
pub fn save_bar(
	ui: &mut egui::Ui,
	saving: Option<&str>,
	can_save: bool,
	can_reset: bool,
) -> (bool, bool) {
	let saving = saving.map_or_else(
		|| crate::i18n::translate("design-save-bar-careful-you-have-unsaved-changes"),
		crate::i18n::translate,
	);
	let p = palette(ui);
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 8.0;
		ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
			let save = ui
				.add_enabled_ui(can_save, |ui| {
					button(ui, "design-save-bar-save-changes", ButtonKind::Primary)
				})
				.inner
				.clicked();
			let reset = ui
				.add_enabled_ui(can_reset, |ui| {
					button(ui, "design-save-bar-reset", ButtonKind::Neutral)
				})
				.inner
				.clicked();
			ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
				ui.add(egui::Label::new(medium(ui, &saving, 14.0).color(p.text_strong)).truncate());
			});
			(save, reset)
		})
		.inner
	})
	.inner
}

/// Exclusive choice drawn as one connected group of segments on an inset track. For a small
/// set of short labels: editor tabs, dark/light pickers. Returns the index clicked this frame.
pub fn segmented(ui: &mut egui::Ui, labels: &[&str], selected: usize) -> Option<usize> {
	if labels.is_empty() {
		return None;
	}
	let labels: Vec<_> = labels
		.iter()
		.map(|label| crate::i18n::translate_if_key(label))
		.collect();
	let p = palette(ui);
	let font = FontId::new(13.0, medium_family(ui.ctx()));
	let widths: Vec<f32> = labels
		.iter()
		.map(|label| {
			ui.painter()
				.layout_no_wrap(label.clone(), font.clone(), p.text)
				.size()
				.x + 28.0
		})
		.collect();
	let height = 32.0;
	let total = widths.iter().sum::<f32>() + 8.0;
	let (rect, base) = ui.allocate_exact_size(
		egui::vec2(total.min(ui.available_width()), height + 8.0),
		egui::Sense::hover(),
	);
	// Interact before painting so the whole group can be drawn in one pass.
	let mut x = rect.left() + 4.0;
	let segments: Vec<(egui::Rect, egui::Response)> = widths
		.iter()
		.enumerate()
		.map(|(index, width)| {
			let segment = egui::Rect::from_min_size(
				egui::pos2(x, rect.top() + 4.0),
				egui::vec2(*width, height),
			);
			x += width;
			let response = ui.interact(segment, base.id.with(index), egui::Sense::click());
			(segment, response)
		})
		.collect();
	let enabled = ui.is_enabled();
	let painter = ui.painter();
	painter.rect_filled(
		rect,
		10,
		p.base.gamma_multiply(if enabled { 1.0 } else { 0.5 }),
	);
	let mut clicked = None;
	for (index, (segment, response)) in segments.iter().enumerate() {
		let active = index == selected;
		let hot = enabled && (response.hovered() || response.has_focus());
		if active {
			painter.rect_filled(*segment, 8, p.selected);
		} else if hot {
			painter.rect_filled(*segment, 8, p.hover);
		}
		if response.has_focus() {
			painter.rect_stroke(
				segment.shrink(1.0),
				8,
				Stroke::new(1.0, p.accent),
				egui::StrokeKind::Inside,
			);
		}
		let color = if !enabled {
			p.muted.gamma_multiply(0.5)
		} else if active {
			p.text_strong
		} else if hot {
			p.text
		} else {
			p.muted
		};
		painter.text(
			segment.center(),
			egui::Align2::CENTER_CENTER,
			&labels[index],
			font.clone(),
			color,
		);
		let label = labels[index].to_owned();
		response.widget_info(|| {
			egui::WidgetInfo::selected(egui::Role::RadioButton, enabled, active, &label)
		});
		if response.clicked() && !active {
			clicked = Some(index);
		}
	}
	clicked
}

/// Discord-style select: a filled field with the current choice, an optional leading icon and a
/// chevron, whose options open in a matching popup. Mirrors `egui::ComboBox`, so options are
/// added with `selectable_value` or `selectable_label`.
pub struct Select {
	id_salt: egui::IdSalt,
	text: egui::WidgetText,
	width: Option<f32>,
	height: f32,
	icon: Option<crate::icons::Icon>,
	inline: Option<(egui::Id, f32)>,
}

impl Select {
	/// Room an [`Self::inline`] field needs beside its text: a gap and the chevron.
	pub const INLINE_EXTRA: f32 = 20.0;

	pub fn from_id_salt(id_salt: impl egui::AsIdSalt) -> Self {
		Self {
			id_salt: egui::IdSalt::new(id_salt),
			text: egui::WidgetText::default(),
			width: None,
			height: 300.0,
			icon: None,
			inline: None,
		}
	}
	/// Drop the field's own frame and padding so it sits flat inside a host of this height,
	/// such as a command argument chip. `id` is the field's exact focus id.
	pub fn inline(mut self, id: egui::Id, height: f32) -> Self {
		self.inline = Some((id, height));
		self
	}
	pub fn selected_text(mut self, text: impl Into<egui::WidgetText>) -> Self {
		self.text = text.into();
		self
	}
	pub fn width(mut self, width: f32) -> Self {
		self.width = Some(width);
		self
	}
	/// Most the option list grows before it scrolls.
	pub fn height(mut self, height: f32) -> Self {
		self.height = height;
		self
	}
	/// The field always truncates its single line; kept for `ComboBox` call sites.
	pub fn truncate(self) -> Self {
		self
	}
	pub fn icon(mut self, icon: crate::icons::Icon) -> Self {
		self.icon = Some(icon);
		self
	}
	pub fn show_ui<R>(
		self,
		ui: &mut egui::Ui,
		add_contents: impl FnOnce(&mut egui::Ui) -> R,
	) -> egui::InnerResponse<Option<R>> {
		let p = palette(ui);
		let width = self
			.width
			.unwrap_or(ui.spacing().combo_width)
			.min(ui.available_width())
			.max(48.0);
		let (id, field_height) = self
			.inline
			.unwrap_or_else(|| (ui.make_persistent_id(self.id_salt), SELECT_HEIGHT));
		let inline = self.inline.is_some();
		let (rect, _) =
			ui.allocate_exact_size(egui::vec2(width, field_height), egui::Sense::hover());
		let response = ui.interact(rect, id, egui::Sense::click());
		let label = self.text.text().to_owned();
		response.widget_info(|| {
			egui::WidgetInfo::labeled(egui::Role::ComboBox, ui.is_enabled(), &label)
		});
		let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
		if ui.is_rect_visible(rect) {
			let stroke = if !ui.is_enabled() {
				Stroke::new(1.0, p.border.gamma_multiply(0.6))
			} else if open || response.has_focus() {
				Stroke::new(1.0, p.accent)
			} else if response.hovered() {
				Stroke::new(1.0, p.muted)
			} else {
				Stroke::new(1.0, p.border)
			};
			if !inline {
				ui.painter()
					.rect(rect, 8, p.base, stroke, egui::StrokeKind::Inside);
			}
			let ink = if ui.is_enabled() {
				p.text_strong
			} else {
				p.muted
			};
			let (padding, chevron_inset, chevron_size, gap) = if inline {
				(0.0, 7.0, 14.0, 6.0)
			} else {
				(14.0, 20.0, 16.0, 8.0)
			};
			let mut left = rect.left() + padding;
			if let Some(icon) = self.icon {
				crate::icons::paint(
					ui.painter(),
					icon,
					egui::Rect::from_center_size(
						egui::pos2(left + 10.0, rect.center().y),
						egui::Vec2::splat(20.0),
					),
					ink,
				);
				left += 30.0;
			}
			let chevron = egui::Rect::from_center_size(
				rect.right_center() - egui::vec2(chevron_inset, 0.0),
				egui::Vec2::splat(chevron_size),
			);
			let galley = self.text.into_galley(
				ui,
				Some(egui::TextWrapMode::Truncate),
				(chevron.left() - gap - left).max(0.0),
				egui::TextStyle::Body,
			);
			ui.painter().galley(
				egui::pos2(left, rect.center().y - galley.size().y / 2.0),
				galley,
				ink,
			);
			crate::icons::paint(
				ui.painter(),
				crate::icons::Icon::ChevronDown,
				chevron,
				if open { p.text_strong } else { p.muted },
			);
		}
		// An inline field is only as wide as its value; its options need more room.
		let width = if inline { width.max(180.0) } else { width };
		let inner = egui::Popup::menu(&response)
			.width(width)
			.gap(6.0)
			.frame(
				egui::Frame::popup(ui.style())
					.fill(p.base)
					.stroke(Stroke::new(1.0, p.border))
					.inner_margin(6)
					.corner_radius(8),
			)
			.show(|ui| {
				ui.set_min_width(width - 12.0);
				let visuals = ui.visuals_mut();
				visuals.selection.bg_fill = p.selected;
				visuals.selection.stroke = Stroke::new(1.0, p.text_strong);
				for (state, fill) in [
					(&mut visuals.widgets.inactive, Color32::TRANSPARENT),
					(&mut visuals.widgets.hovered, p.hover),
					(&mut visuals.widgets.active, p.selected),
				] {
					state.weak_bg_fill = fill;
					state.bg_stroke = Stroke::NONE;
					state.corner_radius = egui::CornerRadius::same(6);
					// Highlights stay inside their row instead of bleeding past its neighbours.
					state.expansion = 0.0;
				}
				visuals.widgets.inactive.fg_stroke.color = p.text;
				visuals.widgets.hovered.fg_stroke.color = p.text_strong;
				visuals.widgets.active.fg_stroke.color = p.text_strong;
				ui.spacing_mut().button_padding = egui::vec2(10.0, 8.0);
				ui.spacing_mut().item_spacing.y = 2.0;
				egui::ScrollArea::vertical()
					.max_height(self.height)
					.auto_shrink([false, true])
					.show(ui, |ui| {
						ui.with_layout(
							egui::Layout::top_down_justified(egui::Align::LEFT),
							add_contents,
						)
						.inner
					})
					.inner
			})
			.map(|inner| inner.inner);
		egui::InnerResponse::new(inner, response)
	}
}

/// Compact multi-select row with a leading image, two text lines and an outlined checkbox.
/// The entire row is one keyboard-accessible target; `leading` only paints inside its rect.
pub fn selection_row(
	ui: &mut egui::Ui,
	selected: bool,
	title: &str,
	detail: &str,
	leading: impl FnOnce(&mut egui::Ui, egui::Rect),
) -> egui::Response {
	let p = palette(ui);
	let (rect, response) =
		ui.allocate_exact_size(egui::vec2(ui.available_width(), 56.0), egui::Sense::click());
	response.widget_info(|| {
		egui::WidgetInfo::selected(
			egui::Role::CheckBox,
			ui.is_enabled(),
			selected,
			format!("{title}, {detail}"),
		)
	});
	if !ui.is_rect_visible(rect) {
		return response;
	}
	if selected || response.hovered() || response.has_focus() {
		ui.painter()
			.rect_filled(rect, 8, if selected { p.selected } else { p.hover });
	}
	if response.has_focus() {
		ui.painter().rect_stroke(
			rect.shrink(1.0),
			8,
			Stroke::new(1.0, p.accent),
			egui::StrokeKind::Inside,
		);
	}
	leading(
		ui,
		egui::Rect::from_center_size(
			egui::pos2(rect.left() + 26.0, rect.center().y),
			egui::Vec2::splat(32.0),
		),
	);
	let marker = egui::Rect::from_center_size(
		egui::pos2(rect.right() - 20.0, rect.center().y),
		egui::Vec2::splat(20.0),
	);
	ui.painter()
		.rect_filled(marker, 5, if selected { p.accent } else { p.base });
	ui.painter().rect_stroke(
		marker,
		5,
		Stroke::new(1.5, if selected { p.accent } else { p.muted }),
		egui::StrokeKind::Inside,
	);
	if selected {
		crate::icons::paint(
			ui.painter(),
			crate::icons::Icon::Check,
			marker.shrink(3.0),
			p.accent_text,
		);
	}
	let left = rect.left() + 52.0;
	let right = marker.left() - 12.0;
	let text_width = (right - left).max(40.0);
	let title_color = if ui.is_enabled() {
		p.text_strong
	} else {
		p.muted
	};
	let title = ui.painter().layout(
		title.to_owned(),
		FontId::new(15.0, semibold_family(ui.ctx())),
		title_color,
		text_width,
	);
	let detail = ui.painter().layout(
		detail.to_owned(),
		FontId::proportional(12.0),
		p.muted,
		text_width,
	);
	ui.painter()
		.galley(egui::pos2(left, rect.top() + 9.0), title, title_color);
	ui.painter()
		.galley(egui::pos2(left, rect.top() + 30.0), detail, p.muted);
	response
}

/// Below this width a settings row puts its control under the text.
const NARROW_ROW: f32 = 440.0;

/// Settings row: title and optional detail on the left, `control` laid out right-to-left on
/// the right. Combo boxes, colour wells and buttons all sit on the same baseline this way.
pub fn row<R>(
	ui: &mut egui::Ui,
	title: &str,
	detail: Option<&str>,
	control: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
	let title = crate::i18n::translate_if_key(title);
	let detail = detail.map(crate::i18n::translate_if_key);
	let p = palette(ui);
	let width = ui.available_width();
	// Too narrow for text and control side by side: a pair of buttons would overlap the text.
	if width < NARROW_ROW {
		return ui
			.vertical(|ui| {
				ui.spacing_mut().item_spacing.y = 8.0;
				ui.add(egui::Label::new(medium(ui, &title, 15.0).color(p.text_strong)).wrap());
				if let Some(detail) = detail {
					ui.add(
						egui::Label::new(RichText::new(detail).size(13.0).color(p.muted)).wrap(),
					);
				}
				ui.horizontal(|ui| {
					ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control)
						.inner
				})
				.inner
			})
			.inner;
	}
	let text_width = (width * 0.55).max(120.0);
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 12.0;
		ui.allocate_ui_with_layout(
			egui::vec2(text_width, 0.0),
			egui::Layout::top_down(egui::Align::Min),
			|ui| {
				ui.spacing_mut().item_spacing.y = 2.0;
				ui.add(egui::Label::new(medium(ui, &title, 15.0).color(p.text_strong)).wrap());
				if let Some(detail) = detail {
					ui.add(
						egui::Label::new(RichText::new(detail).size(13.0).color(p.muted)).wrap(),
					);
				}
			},
		);
		ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control)
			.inner
	})
	.inner
}

/// Quiet inline action for secondary verbs such as "Reset" or "Try again": muted text that
/// brightens and underlines on hover instead of a full button.
pub fn text_action(ui: &mut egui::Ui, label: &str) -> egui::Response {
	let label = crate::i18n::translate_if_key(label);
	let p = palette(ui);
	let galley = ui.painter().layout_no_wrap(
		label.to_owned(),
		FontId::new(13.0, medium_family(ui.ctx())),
		p.muted,
	);
	let (rect, response) =
		ui.allocate_exact_size(galley.size() + egui::vec2(12.0, 12.0), egui::Sense::click());
	response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), &label));
	let enabled = ui.is_enabled();
	let hot = enabled && (response.hovered() || response.has_focus());
	let color = if !enabled {
		p.muted.gamma_multiply(0.5)
	} else if hot {
		p.text_strong
	} else {
		p.muted
	};
	let painter = ui.painter();
	if hot {
		painter.rect_filled(rect, 6, p.hover);
	}
	let pos = rect.center() - galley.size() * 0.5;
	painter.galley_with_override_text_color(pos, galley.clone(), color);
	if hot {
		painter.line_segment(
			[
				egui::pos2(pos.x, rect.bottom() - 5.0),
				egui::pos2(pos.x + galley.size().x, rect.bottom() - 5.0),
			],
			Stroke::new(1.0, color),
		);
	}
	response
}

/// One choice in an exclusive group: the whole row toggles, with a radio marker at the left
/// and an optional explanation under the label.
pub fn radio_row(
	ui: &mut egui::Ui,
	selected: bool,
	label: &str,
	detail: Option<&str>,
) -> egui::Response {
	let label = crate::i18n::translate_if_key(label);
	let detail = detail.map(crate::i18n::translate_if_key);
	let p = palette(ui);
	let width = ui.available_width();
	let text_width = (width - 44.0).max(80.0);
	let title = ui.painter().layout(
		label.to_owned(),
		FontId::new(15.0, medium_family(ui.ctx())),
		p.text_strong,
		text_width,
	);
	let detail = detail.map(|text| {
		ui.painter().layout(
			text.to_owned(),
			FontId::proportional(13.0),
			p.muted,
			text_width,
		)
	});
	let text_height = title.size().y + detail.as_ref().map_or(0.0, |d| d.size().y + 2.0);
	let (rect, response) = ui.allocate_exact_size(
		egui::vec2(width, text_height.max(20.0) + 16.0),
		egui::Sense::click(),
	);
	response.widget_info(|| {
		egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), selected, &label)
	});
	let enabled = ui.is_enabled();
	let hot = enabled && (response.hovered() || response.has_focus());
	let painter = ui.painter();
	if hot {
		painter.rect_filled(rect.expand2(egui::vec2(8.0, 0.0)), 8, p.hover);
	}
	let marker = egui::pos2(rect.left() + 10.0, rect.top() + 8.0 + title.size().y * 0.5);
	let ring = if selected {
		p.accent
	} else if hot {
		p.text
	} else {
		p.muted
	};
	painter.circle_stroke(
		marker,
		9.0,
		Stroke::new(2.0, ring.gamma_multiply(if enabled { 1.0 } else { 0.4 })),
	);
	if selected {
		painter.circle_filled(
			marker,
			4.5,
			ring.gamma_multiply(if enabled { 1.0 } else { 0.4 }),
		);
	}
	let text_color = if enabled {
		p.text_strong
	} else {
		p.text_strong.gamma_multiply(0.5)
	};
	let mut y = rect.top() + 8.0;
	painter.galley(egui::pos2(rect.left() + 32.0, y), title.clone(), text_color);
	y += title.size().y + 2.0;
	if let Some(detail) = detail {
		painter.galley(egui::pos2(rect.left() + 32.0, y), detail, p.muted);
	}
	response
}

/// Continuous value with a thin track, accent fill and a round grab. Dragging anywhere on the
/// track moves the value; arrow keys nudge it while focused. Click the value to type an exact
/// number, committed on Enter or focus loss so intermediate digits do not change settings.
pub fn slider<T: egui::emath::Numeric>(
	ui: &mut egui::Ui,
	value: &mut T,
	range: std::ops::RangeInclusive<T>,
	suffix: &str,
) -> egui::Response {
	let p = palette(ui);
	let (min, max) = (range.start().to_f64(), range.end().to_f64());
	let span = (max - min).max(f64::EPSILON);
	let width = ui.available_width();
	let readout_width = 64.0;
	let (id, rect) = ui.allocate_space(egui::vec2(width, 28.0));
	let mut response = ui.interact(
		rect.with_max_x(rect.right() - readout_width),
		id,
		egui::Sense::click_and_drag(),
	);
	let track_left = rect.left() + 9.0;
	let track_right = (rect.right() - readout_width - 9.0).max(track_left);
	let track = egui::Rect::from_min_max(
		egui::pos2(track_left, rect.center().y - 3.0),
		egui::pos2(track_right, rect.center().y + 3.0),
	);
	let enabled = ui.is_enabled();
	let mut current = value.to_f64();
	if enabled {
		if (response.dragged() || response.clicked() || response.drag_started())
			&& track.width() > 0.0
			&& let Some(pointer) = response.interact_pointer_pos()
		{
			let t = ((pointer.x - track.left()) / track.width()).clamp(0.0, 1.0) as f64;
			current = min + t * span;
		}
		if response.has_focus() {
			let step = if T::INTEGRAL { 1.0 } else { span / 100.0 };
			let mut delta = 0.0;
			ui.input(|input| {
				if input.key_pressed(egui::Key::ArrowLeft)
					|| input.key_pressed(egui::Key::ArrowDown)
				{
					delta -= step;
				}
				if input.key_pressed(egui::Key::ArrowRight) || input.key_pressed(egui::Key::ArrowUp)
				{
					delta += step;
				}
			});
			current += delta;
		}
	}
	if T::INTEGRAL {
		current = current.round();
	}
	current = current.clamp(min, max);
	if current != value.to_f64() {
		*value = T::from_f64(current);
		response.mark_changed();
	}
	let readout = if T::INTEGRAL {
		format!("{}{suffix}", current as i64)
	} else {
		format!("{current:.1}{suffix}")
	};
	response.widget_info(|| egui::WidgetInfo::slider(ui.is_enabled(), current, readout.clone()));
	let t = ((current - min) / span).clamp(0.0, 1.0) as f32;
	let knob = egui::pos2(track.left() + track.width() * t, track.center().y);
	let hot = enabled && (response.hovered() || response.dragged() || response.has_focus());
	let alpha = if enabled { 1.0 } else { 0.4 };
	let painter = ui.painter();
	painter.rect_filled(track, 3, p.border.gamma_multiply(alpha));
	painter.rect_filled(
		track.with_max_x(knob.x.max(track.left())),
		3,
		p.accent.gamma_multiply(alpha),
	);
	if hot {
		painter.circle_filled(knob, 13.0, p.accent.gamma_multiply(0.18));
	}
	painter.circle(
		knob,
		if response.dragged() { 9.0 } else { 8.0 },
		Color32::WHITE.gamma_multiply(alpha),
		Stroke::new(
			1.0,
			Color32::from_black_alpha(if enabled { 40 } else { 15 }),
		),
	);
	let pill = egui::Rect::from_center_size(
		egui::pos2(rect.right() - readout_width * 0.5, track.center().y),
		egui::vec2(readout_width, 20.0),
	);
	let fmt_suffix = suffix.to_string();
	let parse_suffix = fmt_suffix.clone();
	let editor = ui
		.scope_builder(
			egui::UiBuilder::new().max_rect(pill).layout(
				egui::Layout::top_down(egui::Align::Max)
					.with_main_justify(true)
					.with_cross_justify(true),
			),
			|ui| {
				ui.spacing_mut().interact_size.y = 20.0;
				ui.spacing_mut().button_padding.y = 0.0;
				ui.spacing_mut().button_padding.x = 4.0;
				ui.add(
					egui::DragValue::new(value)
						.clip_text(true)
						.range(range)
						.speed(if T::INTEGRAL { 1.0 } else { span / 100.0 })
						.fixed_decimals(if T::INTEGRAL { 0 } else { 1 })
						.custom_formatter(move |n, _| {
							if T::INTEGRAL {
								format!("{}{fmt_suffix}", n.round() as i64)
							} else {
								format!("{n:.1}{fmt_suffix}")
							}
						})
						.custom_parser(move |text| {
							let trimmed = text.trim().trim_end_matches(&parse_suffix).trim();
							trimmed.parse::<f64>().ok()
						})
						.update_while_editing(false),
				)
			},
		)
		.inner;
	if enabled && (response.hovered() || response.dragged()) {
		ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
	}
	response | editor
}

/// Offline pointer/keyboard check for the shared settings control.
#[cfg(debug_assertions)]
#[cfg_attr(test, test)]
pub fn debug_slider_check() {
	let ctx = egui::Context::default();
	apply(&ctx);
	let mut value = 94u16;
	let mut frame = |events| {
		let mut rect = egui::Rect::NOTHING;
		let mut changed = false;
		ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(500.0, 100.0),
				)),
				events,
				..Default::default()
			},
			|ui| {
				let response = slider(ui, &mut value, 80..=150, "%");
				rect = response.rect;
				changed = response.changed();
			},
		)
		.drop_without_applying_deltas();
		(value, changed, rect)
	};
	frame(vec![]);
	let (_, _, rect) = frame(vec![]);
	let pointer = |pos, pressed| {
		vec![
			egui::Event::PointerMoved(pos),
			egui::Event::PointerButton {
				pos,
				button: egui::PointerButton::Primary,
				pressed,
				modifiers: egui::Modifiers::NONE,
			},
		]
	};
	let edit = rect.right_center() - egui::vec2(32.0, 0.0);
	for input in ["110", "999", "invalid"] {
		let before = frame(vec![]).0;
		frame(pointer(edit, true));
		assert_eq!(
			frame(pointer(edit, false)).0,
			before,
			"clicking the value must not move the track"
		);
		frame(vec![]);
		assert_eq!(
			frame(vec![egui::Event::Text(input.into())]).0,
			before,
			"typing must wait for commit"
		);
		let (value, changed, _) = frame(vec![egui::Event::Key {
			key: egui::Key::Enter,
			physical_key: None,
			pressed: true,
			repeat: false,
			modifiers: egui::Modifiers::NONE,
		}]);
		assert_eq!(
			value,
			match input {
				"110" => 110,
				"999" => 150,
				_ => before,
			}
		);
		assert_eq!(changed, value != before);
		frame(vec![]);
	}
	let left = rect.left_center() + egui::vec2(9.0, 0.0);
	frame(pointer(left, true));
	assert_eq!(frame(pointer(left, false)).0, 80, "track clicks still work");
	println!(
		"Settings slider debug check passed: click to edit, deferred commit, range bounds, invalid input, and track clicks."
	);
}

/// Titled [`slider`] with an optional explanation, for settings pages.
pub fn slider_row<T: egui::emath::Numeric>(
	ui: &mut egui::Ui,
	title: &str,
	detail: Option<&str>,
	value: &mut T,
	range: std::ops::RangeInclusive<T>,
	suffix: &str,
) -> egui::Response {
	let title = crate::i18n::translate_if_key(title);
	let detail = detail.map(crate::i18n::translate_if_key);
	let p = palette(ui);
	ui.spacing_mut().item_spacing.y = 4.0;
	ui.add(egui::Label::new(medium(ui, &title, 15.0).color(p.text_strong)).wrap());
	if let Some(detail) = detail {
		ui.add(egui::Label::new(RichText::new(detail).size(13.0).color(p.muted)).wrap());
	}
	slider(ui, value, range, suffix)
}

/// Hairline between rows inside a [`card`], with the card's vertical rhythm.
pub fn card_divider(ui: &mut egui::Ui) {
	let p = palette(ui);
	ui.add_space(6.0);
	let (rect, _) =
		ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
	ui.painter()
		.hline(rect.x_range(), rect.center().y, Stroke::new(1.0, p.border));
	ui.add_space(6.0);
}

/// Card body with a group title above it, the way every settings page introduces a group.
pub fn group<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
	let title = crate::i18n::translate_if_key(title);
	let p = palette(ui);
	ui.add_space(4.0);
	ui.label(eyebrow(ui, title, p.muted));
	card(ui, add)
}

/// Syntax colours for fenced code blocks: one dark and one light set, tuned to stay legible
/// on the `raised` surface every preset uses as its code background.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct CodeColors {
	pub keyword: Color32,
	pub type_name: Color32,
	pub function: Color32,
	pub string: Color32,
	pub comment: Color32,
	pub number: Color32,
	pub constant: Color32,
	pub attribute: Color32,
	pub tag: Color32,
	pub punctuation: Color32,
	pub added: Color32,
	pub removed: Color32,
}
impl CodeColors {
	pub fn color(&self, token: crate::highlight::Token, plain: Color32) -> Color32 {
		use crate::highlight::Token;
		match token {
			Token::Plain => plain,
			Token::Keyword => self.keyword,
			Token::Type => self.type_name,
			Token::Function => self.function,
			Token::String => self.string,
			Token::Comment => self.comment,
			Token::Number => self.number,
			Token::Constant => self.constant,
			Token::Attribute => self.attribute,
			Token::Tag => self.tag,
			Token::Punctuation => self.punctuation,
			Token::Added => self.added,
			Token::Removed => self.removed,
		}
	}
}
pub fn code_colors(ui: &egui::Ui) -> CodeColors {
	let p = palette(ui);
	if ui.visuals().dark_mode {
		CodeColors {
			keyword: rgb(0xc792ea),
			type_name: rgb(0xffcb6b),
			function: rgb(0x82aaff),
			string: rgb(0xa5d97a),
			comment: p.muted,
			number: rgb(0xf78c6c),
			constant: rgb(0xf07178),
			attribute: rgb(0x89ddff),
			tag: rgb(0xf07178),
			punctuation: mix(p.text, p.muted, 0.5),
			added: p.positive,
			removed: p.danger,
		}
	} else {
		CodeColors {
			keyword: rgb(0x7c3aed),
			type_name: rgb(0xb45309),
			function: rgb(0x1d4ed8),
			string: rgb(0x15803d),
			comment: p.muted,
			number: rgb(0xc2410c),
			constant: rgb(0xbe185d),
			attribute: rgb(0x0e7490),
			tag: rgb(0xbe123c),
			punctuation: mix(p.text, p.muted, 0.5),
			added: p.positive,
			removed: p.danger,
		}
	}
}

/// Supported fenced-codeblock syntax theme identifiers and display labels.
pub const CODEBLOCK_THEMES: &[(&str, &str)] = &[
	("default", "Default"),
	("github-dark", "GitHub Dark"),
	("dracula", "Dracula"),
	("catppuccin", "Catppuccin"),
	("monokai", "Monokai"),
	("nord", "Nord"),
	("one-dark", "One Dark"),
];

/// Resolves a syntax highlighting palette by name (`"default"`, `"github-dark"`, `"dracula"`,
/// `"catppuccin"`, `"monokai"`, `"nord"`, `"one-dark"`), falling back cleanly to [`code_colors`].
pub fn code_colors_for(ui: &egui::Ui, theme_name: &str) -> CodeColors {
	match theme_name.trim().to_ascii_lowercase().as_str() {
		"github-dark" => CodeColors {
			keyword: rgb(0xff7b72),
			type_name: rgb(0xffa657),
			function: rgb(0xd2a8ff),
			string: rgb(0xa5d6ff),
			comment: rgb(0x8b949e),
			number: rgb(0x79c0ff),
			constant: rgb(0x79c0ff),
			attribute: rgb(0xd2a8ff),
			tag: rgb(0x7ee787),
			punctuation: rgb(0xc9d1d9),
			added: rgb(0x3fb950),
			removed: rgb(0xf85149),
		},
		"dracula" => CodeColors {
			keyword: rgb(0xff79c6),
			type_name: rgb(0x8be9fd),
			function: rgb(0x50fa7b),
			string: rgb(0xf1fa8c),
			comment: rgb(0x6272a4),
			number: rgb(0xbd93f9),
			constant: rgb(0xbd93f9),
			attribute: rgb(0x50fa7b),
			tag: rgb(0xff79c6),
			punctuation: rgb(0xf8f8f2),
			added: rgb(0x50fa7b),
			removed: rgb(0xff5555),
		},
		"catppuccin" => CodeColors {
			keyword: rgb(0xcba6f7),
			type_name: rgb(0xf9e2af),
			function: rgb(0x89b4fa),
			string: rgb(0xa6e3a1),
			comment: rgb(0x6c7086),
			number: rgb(0xfab387),
			constant: rgb(0xfab387),
			attribute: rgb(0x89dceb),
			tag: rgb(0xf38ba8),
			punctuation: rgb(0x9399b2),
			added: rgb(0xa6e3a1),
			removed: rgb(0xf38ba8),
		},
		"monokai" => CodeColors {
			keyword: rgb(0xf92672),
			type_name: rgb(0x66d9ef),
			function: rgb(0xa6e22e),
			string: rgb(0xe6db74),
			comment: rgb(0x75715e),
			number: rgb(0xae81ff),
			constant: rgb(0xae81ff),
			attribute: rgb(0xa6e22e),
			tag: rgb(0xf92672),
			punctuation: rgb(0xf8f8f2),
			added: rgb(0xa6e22e),
			removed: rgb(0xf92672),
		},
		"nord" => CodeColors {
			keyword: rgb(0x81a1c1),
			type_name: rgb(0x8fbcbb),
			function: rgb(0x88c0d0),
			string: rgb(0xa3be8c),
			comment: rgb(0x616e88),
			number: rgb(0xb48ead),
			constant: rgb(0xb48ead),
			attribute: rgb(0x8fbcbb),
			tag: rgb(0x81a1c1),
			punctuation: rgb(0xd8dee9),
			added: rgb(0xa3be8c),
			removed: rgb(0xbf616a),
		},
		"one-dark" => CodeColors {
			keyword: rgb(0xc678dd),
			type_name: rgb(0xe5c07b),
			function: rgb(0x61afef),
			string: rgb(0x98c379),
			comment: rgb(0x5c6370),
			number: rgb(0xd19a66),
			constant: rgb(0xd19a66),
			attribute: rgb(0x56b6c2),
			tag: rgb(0xe06c75),
			punctuation: rgb(0xabb2bf),
			added: rgb(0x98c379),
			removed: rgb(0xe06c75),
		},
		_ => code_colors(ui),
	}
}

/// Linear blend of two colours in premultiplied space; `t` = 0 keeps `a`, 1 gives `b`.
pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
	let lerp = |x: u8, y: u8| (f32::from(x) + (f32::from(y) - f32::from(x)) * t).round() as u8;
	Color32::from_rgba_premultiplied(
		lerp(a.r(), b.r()),
		lerp(a.g(), b.g()),
		lerp(a.b(), b.b()),
		lerp(a.a(), b.a()),
	)
}

#[cfg(test)]
mod sign_in_widget_tests {
	use super::*;
	#[test]
	fn custom_themes_follow_the_resolved_system_appearance() {
		let mut theme = extensions::Theme::default();
		theme.light.colors.insert("chat".into(), "#fafaf0".into());
		theme.dark.colors.insert("chat".into(), "#101820".into());
		set_extension_theme(Some(&theme));
		let ctx = egui::Context::default();
		apply(&ctx);
		ctx.set_theme(egui::ThemePreference::System);
		for (detected, chat) in [
			(egui::Theme::Light, rgb(0xfafaf0)),
			(egui::Theme::Dark, rgb(0x101820)),
		] {
			// Wayland and X11 report no system theme; the desktop's detected preference lands here.
			ctx.options_mut(|options| options.fallback_theme = detected);
			ctx.run_ui(egui::RawInput::default(), |ui| {
				assert_eq!(ui.ctx().theme(), detected);
				assert_eq!(palette(ui).chat, chat);
			})
			.drop_without_applying_deltas();
		}
		set_extension_theme(None);
	}

	#[test]
	fn narrow_slider_drag_does_not_produce_nan() {
		let ctx = egui::Context::default();
		let mut value = 0.5_f32;
		let mut hit = egui::Pos2::ZERO;
		let mut out = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(70.0, 60.0),
				)),
				..Default::default()
			},
			|ui| {
				egui::CentralPanel::default().show(ui, |ui| {
					let resp = slider(ui, &mut value, 0.0..=1.0, "");
					hit = resp.rect.center();
				});
			},
		);
		out.textures_delta.clear();
		for pressed in [true, false] {
			let mut out = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(70.0, 60.0),
					)),
					events: vec![
						egui::Event::PointerMoved(hit),
						egui::Event::PointerButton {
							pos: hit,
							button: egui::PointerButton::Primary,
							pressed,
							modifiers: egui::Modifiers::NONE,
						},
					],
					..Default::default()
				},
				|ui| {
					egui::CentralPanel::default().show(ui, |ui| {
						slider(ui, &mut value, 0.0..=1.0, "");
					});
				},
			);
			out.textures_delta.clear();
		}
		assert!(value.is_finite(), "narrow slider must not write NaN");
		assert!((0.0..=1.0).contains(&value));
	}

	#[test]
	fn cover_uv_crops_excess_axis_and_handles_degenerate_inputs() {
		let full = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
		// Wide 2:1 source into 1:1 target crops left/right symmetrically to [0.25, 0.75].
		let wide = cover_uv(egui::vec2(200.0, 100.0), egui::vec2(100.0, 100.0));
		assert!((wide.min.x - 0.25).abs() < 1e-5 && (wide.max.x - 0.75).abs() < 1e-5);
		assert!((wide.min.y - 0.0).abs() < 1e-5 && (wide.max.y - 1.0).abs() < 1e-5);
		// Tall 1:2 source into 1:1 target crops top/bottom symmetrically to [0.25, 0.75].
		let tall = cover_uv(egui::vec2(100.0, 200.0), egui::vec2(100.0, 100.0));
		assert!((tall.min.x - 0.0).abs() < 1e-5 && (tall.max.x - 1.0).abs() < 1e-5);
		assert!((tall.min.y - 0.25).abs() < 1e-5 && (tall.max.y - 0.75).abs() < 1e-5);
		// Matching aspect fills full UV range.
		assert_eq!(
			cover_uv(egui::vec2(160.0, 90.0), egui::vec2(320.0, 180.0)),
			full
		);
		// Degenerate zero, negative, or non-finite inputs fall back safely without NaN/Inf.
		for (source, target) in [
			(egui::Vec2::ZERO, egui::vec2(100.0, 100.0)),
			(egui::vec2(100.0, 100.0), egui::Vec2::ZERO),
			(egui::vec2(-10.0, 100.0), egui::vec2(100.0, 100.0)),
			(egui::vec2(f32::NAN, 100.0), egui::vec2(100.0, 100.0)),
			(egui::vec2(100.0, 100.0), egui::vec2(f32::INFINITY, 100.0)),
		] {
			assert_eq!(cover_uv(source, target), full);
		}
	}

	#[test]
	fn fit_rect_preserves_aspect_ratio_and_handles_degenerate_inputs() {
		let container = egui::Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(200.0, 100.0));
		// Square source inside 200x100 container -> 100x100 centered at (110, 70).
		let fitted = fit_rect(container, egui::vec2(50.0, 50.0));
		assert!((fitted.width() - 100.0).abs() < 1e-4);
		assert!((fitted.height() - 100.0).abs() < 1e-4);
		assert_eq!(fitted.center(), container.center());
		// Very wide 4:1 source inside 200x100 container -> 200x50 centered.
		let wide = fit_rect(container, egui::vec2(400.0, 100.0));
		assert!((wide.width() - 200.0).abs() < 1e-4);
		assert!((wide.height() - 50.0).abs() < 1e-4);
		assert_eq!(wide.center(), container.center());
		// Degenerate inputs return container unchanged.
		for source in [
			egui::Vec2::ZERO,
			egui::vec2(10.0, -5.0),
			egui::vec2(f32::NAN, 10.0),
			egui::vec2(10.0, f32::INFINITY),
		] {
			assert_eq!(fit_rect(container, source), container);
		}
		assert_eq!(
			fit_rect(egui::Rect::ZERO, egui::vec2(10.0, 10.0)),
			egui::Rect::ZERO
		);
	}

	#[test]
	fn animated_background_pauses_when_unfocused_or_occluded_and_uses_partial_uploads() {
		let ctx = egui::Context::default();
		for _ in 0..3 {
			ctx.run_ui(
				egui::RawInput {
					focused: true,
					..Default::default()
				},
				|_| {},
			)
			.drop_without_applying_deltas();
		}
		let frames = std::sync::Arc::new(vec![
			(
				std::time::Duration::from_millis(40),
				std::sync::Arc::new(egui::ColorImage::filled([8, 8], Color32::RED)),
			),
			(
				std::time::Duration::from_millis(40),
				std::sync::Arc::new(egui::ColorImage::filled([8, 8], Color32::BLUE)),
			),
		]);
		let mut theme = extensions::Theme::default();
		theme.dark.background = Some(extensions::Background {
			target: extensions::BackgroundTarget::Window,
			fit: extensions::BackgroundFit::Cover,
			opacity: 100,
			sections: None,
		});
		set_extension_theme(Some(&theme));
		set_background_image(&ctx, Some(ThemeBackground::Animated(frames)));
		// Drain initial load_texture delta.
		ctx.tex_manager().write().take_delta().clear();

		// Backdate started + next_upload so frame 1 is immediately due.
		BACKGROUND_IMAGE.with(|slot| {
			let mut slot = slot.borrow_mut();
			let bg = slot.as_mut().expect("animated background");
			bg.started = std::time::Instant::now() - std::time::Duration::from_millis(50);
			bg.next_upload = std::time::Instant::now() - std::time::Duration::from_millis(50);
		});

		// Focused & visible: updates in-place with pos: Some([0, 0]) and schedules >= 33 ms.
		let mut out = ctx.run_ui(
			egui::RawInput {
				focused: true,
				..Default::default()
			},
			|ui| {
				assert!(animated_background_active(ui.ctx()));
				paint_backdrop(ui.ctx());
			},
		);
		let repaint_delay = out
			.viewport_output
			.get(&egui::ViewportId::ROOT)
			.map(|vp| vp.repaint_delay)
			.unwrap_or(std::time::Duration::MAX);
		let bg_positions: Vec<Option<[usize; 2]>> = out
			.textures_delta
			.set
			.values()
			.flat_map(|deltas| deltas.iter())
			.filter(|delta| delta.image.resolution() == [8, 8])
			.map(|delta| delta.pos)
			.collect();
		out.textures_delta.clear();
		assert!(
			repaint_delay >= BACKGROUND_ANIMATION_INTERVAL,
			"expected repaint_delay >= 33ms, got {repaint_delay:?}"
		);
		assert_eq!(bg_positions.len(), 1, "expected one in-place frame upload");
		assert_eq!(
			bg_positions[0],
			Some([0, 0]),
			"same-size background frame must use set_partial([0, 0]) instead of full recreate"
		);

		// Unfocused: pauses immediately, schedules zero repaints, keeps frame 1 frozen (no reset).
		let mut unfocused_out = ctx.run_ui(
			egui::RawInput {
				focused: false,
				..Default::default()
			},
			|ui| {
				assert!(!animated_background_active(ui.ctx()));
				paint_backdrop(ui.ctx());
			},
		);
		let unfocused_delay = unfocused_out
			.viewport_output
			.get(&egui::ViewportId::ROOT)
			.map(|vp| vp.repaint_delay)
			.unwrap_or(std::time::Duration::MAX);
		let unfocused_uploads = unfocused_out
			.textures_delta
			.set
			.values()
			.flat_map(|deltas| deltas.iter())
			.filter(|delta| delta.image.resolution() == [8, 8])
			.count();
		unfocused_out.textures_delta.clear();
		assert_eq!(
			unfocused_delay,
			std::time::Duration::MAX,
			"unfocused animated background must schedule zero repaints"
		);
		assert_eq!(
			unfocused_uploads, 0,
			"unfocused pause must not re-upload frame 0"
		);

		// Occluded while focused: also pauses with zero repaints and zero uploads.
		let mut occluded_input = egui::RawInput {
			focused: true,
			..Default::default()
		};
		occluded_input
			.viewports
			.entry(egui::ViewportId::ROOT)
			.or_default()
			.occluded = Some(true);
		let mut occluded_out = ctx.run_ui(occluded_input, |ui| {
			assert!(!animated_background_active(ui.ctx()));
			paint_backdrop(ui.ctx());
		});
		let occluded_delay = occluded_out
			.viewport_output
			.get(&egui::ViewportId::ROOT)
			.map(|vp| vp.repaint_delay)
			.unwrap_or(std::time::Duration::MAX);
		let occluded_uploads = occluded_out
			.textures_delta
			.set
			.values()
			.flat_map(|deltas| deltas.iter())
			.filter(|delta| delta.image.resolution() == [8, 8])
			.count();
		occluded_out.textures_delta.clear();
		assert_eq!(
			occluded_delay,
			std::time::Duration::MAX,
			"occluded animated background must schedule zero repaints"
		);
		assert_eq!(
			occluded_uploads, 0,
			"occluded pause must not upload texture frames"
		);

		set_background_image(&ctx, None);
		set_extension_theme(None);
	}
}
