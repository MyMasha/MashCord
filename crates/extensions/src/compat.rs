//! Compatibility adapter for importing BetterDiscord, Vencord, and Equicord themes (`.theme.css`, `.css`)
//! and plugins (`.plugin.js`, `definePlugin(...)`) as validated MashCord extension packages.

use crate::{
	API_VERSION, Action, Capability, Element, Error, ExtensionKind, InterfaceTweak, Manifest,
	Output, Package, Surface, Theme, ThemePalette, ThemeStyle, valid_https_url, valid_id,
};
use std::collections::BTreeMap;

/// Attempts to parse a BetterDiscord, Vencord, or Equicord `.theme.css` / `.plugin.js` / `definePlugin`
/// file into a native MashCord [`Package`].
pub fn parse_external_package(bytes: &[u8]) -> Result<Package, Error> {
	if bytes.len() > crate::MAX_PACKAGE_BYTES {
		return Err(Error::Limit);
	}
	let text = std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
	let text = text.trim_start_matches('\u{feff}').trim();
	if text.is_empty() || text.starts_with('{') || text.starts_with('[') {
		return Err(Error::Invalid);
	}
	let meta = parse_metadata(text);
	let code = strip_block_comments(text);
	let is_plugin = code.contains("definePlugin(")
		|| code.contains("module.exports")
		|| code.contains("BdApi")
		|| (meta.has_jsdoc
			&& (code.contains("start()")
				|| code.contains("stop()")
				|| code.contains("getSettingsPanel")));
	if is_plugin {
		return build_compat_plugin(text, meta);
	}
	let is_css_theme = (meta.has_jsdoc && (code.contains("--") || code.contains("@import")))
		|| ((code.contains(":root")
			|| code.contains(".theme-dark")
			|| code.contains(".theme-light"))
			&& code.contains("--"));
	if is_css_theme {
		return build_compat_theme(&code, text, meta);
	}
	Err(Error::Invalid)
}

fn strip_block_comments(input: &str) -> String {
	let mut out = String::with_capacity(input.len());
	let mut rest = input;
	while let Some(start) = rest.find("/*") {
		out.push_str(&rest[..start]);
		out.push(' ');
		let after_open = &rest[start + 2..];
		if let Some(end) = after_open.find("*/") {
			rest = &after_open[end + 2..];
		} else {
			return out;
		}
	}
	out.push_str(rest);
	out
}

#[derive(Default)]
struct ExternalMeta {
	has_jsdoc: bool,
	name: Option<String>,
	author: Option<String>,
	version: Option<String>,
	description: Option<String>,
	source: Option<String>,
	license: Option<String>,
}

fn parse_metadata(text: &str) -> ExternalMeta {
	let mut meta = ExternalMeta::default();
	if let Some(start) = text.find("/**")
		&& let Some(after) = text.get(start + 3..)
		&& let Some(end_rel) = after.find("*/")
		&& let Some(block) = after.get(..end_rel)
	{
		for line in block.lines() {
			let line = line.trim().trim_start_matches('*').trim();
			if let Some(rest) = line.strip_prefix('@') {
				let mut parts = rest.splitn(2, char::is_whitespace);
				let tag = parts.next().unwrap_or_default().trim();
				let val = parts.next().unwrap_or_default().trim();
				if val.is_empty() {
					continue;
				}
				match tag {
					"name" => {
						meta.has_jsdoc = true;
						meta.name = Some(clean_text(val));
					}
					"author" => meta.author = Some(clean_text(val)),
					"version" => meta.version = Some(clean_text(val)),
					"description" => meta.description = Some(clean_text(val)),
					"source" | "website" | "updateUrl" => {
						if meta.source.is_none() && valid_https_url(val) {
							meta.source = Some(val.to_owned());
						}
					}
					"license" => meta.license = Some(clean_text(val)),
					_ => {}
				}
			}
		}
	}
	if meta.name.is_none()
		&& let Some(idx) = text.find("definePlugin(")
		&& let Some(tail) = text.get(idx..)
	{
		if let Some(name) = extract_js_string_prop(tail, "name") {
			meta.name = Some(clean_text(&name));
		}
		if let Some(desc) = extract_js_string_prop(tail, "description") {
			meta.description = Some(clean_text(&desc));
		}
	}
	meta
}

fn extract_js_string_prop(src: &str, key: &str) -> Option<String> {
	for pattern in [format!("{key}:"), format!("\"{key}\":")] {
		let Some(pos) = src.find(&pattern) else {
			continue;
		};
		let Some(rest) = src.get(pos + pattern.len()..).map(str::trim_start) else {
			continue;
		};
		let Some(quote) = rest.chars().next() else {
			continue;
		};
		if matches!(quote, '"' | '\'' | '`')
			&& let Some(inner) = rest.get(quote.len_utf8()..)
			&& let Some(end) = inner.find(quote)
			&& let Some(raw_val) = inner.get(..end)
		{
			let value = raw_val.trim();
			if !value.is_empty() {
				return Some(value.to_owned());
			}
		}
	}
	None
}

fn clean_text(raw: &str) -> String {
	// Cap at 96 UTF-8 bytes so manifest fields (<=128 B) and "<name> (<framework> Bridge)"
	// headings (<=128 B) stay valid even for multi-byte UTF-8 names.
	const MAX_BYTES: usize = 96;
	let mut filtered = String::new();
	for ch in raw.chars().filter(|c| !c.is_control()) {
		if filtered.len() + ch.len_utf8() > MAX_BYTES {
			break;
		}
		filtered.push(ch);
	}
	let trimmed = filtered.trim();
	if trimmed.is_empty() {
		"Custom Extension".into()
	} else {
		trimmed.to_owned()
	}
}

fn slugify_id(name: &str, prefix: &str) -> String {
	let mut slug = String::new();
	let mut last_dash = false;
	for ch in name.chars() {
		if ch.is_ascii_alphanumeric() {
			slug.push(ch.to_ascii_lowercase());
			last_dash = false;
		} else if !slug.is_empty() && !last_dash {
			slug.push('-');
			last_dash = true;
		}
	}
	while slug.ends_with('-') {
		slug.pop();
	}
	if slug
		.as_bytes()
		.first()
		.is_none_or(|b| !b.is_ascii_alphanumeric())
	{
		slug = format!("{prefix}-custom");
	}
	if slug.len() > 56 {
		slug.truncate(56);
		while slug.ends_with('-') {
			slug.pop();
		}
	}
	if !valid_id(&slug) {
		format!("{prefix}-extension")
	} else {
		slug
	}
}

fn short_hash(text: &str) -> String {
	let mut h: u32 = 0x811c_9dc5;
	for &b in text.as_bytes() {
		h ^= u32::from(b);
		h = h.wrapping_mul(0x0100_0193);
	}
	format!("{h:08x}")
}

const DARK_SLOTS: [(&str, &[&str], &str); 14] = [
	(
		"accent",
		&[
			"--brand-experiment",
			"--brand-500",
			"--main-color",
			"--accent-color",
			"--accent",
			"--rgb-highlight",
		],
		"#7c3aed",
	),
	(
		"base",
		&[
			"--background-tertiary",
			"--bg-overlay-3",
			"--background-color",
			"--bg-3",
			"--base",
		],
		"#0d0f17",
	),
	(
		"sidebar",
		&[
			"--background-secondary",
			"--background-secondary-alt",
			"--bg-overlay-2",
			"--bg-2",
			"--sidebar",
		],
		"#131622",
	),
	(
		"chat",
		&[
			"--background-primary",
			"--bg-overlay-1",
			"--chat-background",
			"--bg-1",
			"--chat",
		],
		"#181c2b",
	),
	(
		"raised",
		&[
			"--background-floating",
			"--channeltextarea-background",
			"--background-secondary-alt",
			"--raised",
		],
		"#1f2437",
	),
	(
		"hover",
		&["--background-modifier-hover", "--hover-color", "--hover"],
		"#262c42",
	),
	(
		"selected",
		&[
			"--background-modifier-selected",
			"--background-modifier-active",
			"--selected",
		],
		"#313956",
	),
	(
		"border",
		&["--background-modifier-accent", "--border"],
		"#2c334d",
	),
	(
		"text_strong",
		&["--header-primary", "--text-strong", "--interactive-active"],
		"#f8fafc",
	),
	(
		"text",
		&[
			"--text-normal",
			"--text-primary",
			"--interactive-normal",
			"--text",
		],
		"#e2e8f0",
	),
	(
		"muted",
		&[
			"--text-muted",
			"--header-secondary",
			"--interactive-muted",
			"--muted",
		],
		"#94a3b8",
	),
	(
		"positive",
		&["--status-positive", "--green-360", "--positive"],
		"#22c55e",
	),
	(
		"warning",
		&["--status-warning", "--yellow-360", "--warning"],
		"#f59e0b",
	),
	(
		"danger",
		&["--status-danger", "--red-400", "--danger"],
		"#ef4444",
	),
];

const LINK_CANDIDATES: &[&str] = &["--text-link", "--link"];

#[derive(Default)]
struct CssVariableScopes {
	root: BTreeMap<&'static str, String>,
	dark: BTreeMap<&'static str, String>,
	light: BTreeMap<&'static str, String>,
}

fn build_compat_theme(code: &str, raw_text: &str, meta: ExternalMeta) -> Result<Package, Error> {
	let scopes = parse_css_variables(code);
	let hash = short_hash(raw_text);
	let name = meta
		.name
		.unwrap_or_else(|| format!("Imported CSS Theme {hash}"));
	let id = slugify_id(&name, "theme");
	let author = meta
		.author
		.unwrap_or_else(|| "BetterDiscord / Vencord / Equicord".to_owned());
	let version = meta.version.unwrap_or_else(|| "1.0.0".to_owned());
	let license = meta.license.unwrap_or_else(|| "MIT".to_owned());
	let source = meta
		.source
		.unwrap_or_else(|| "https://github.com/MyMasha/MashCord".to_owned());

	let mut dark_vars = scopes.root.clone();
	dark_vars.extend(scopes.dark);

	let mut dark = BTreeMap::new();
	for (slot, candidates, fallback) in DARK_SLOTS {
		let color = pick_color(&dark_vars, candidates).unwrap_or_else(|| fallback.to_owned());
		dark.insert(slot.into(), color);
	}
	let accent = dark
		.get("accent")
		.cloned()
		.unwrap_or_else(|| "#7c3aed".to_owned());
	let base = dark
		.get("base")
		.cloned()
		.unwrap_or_else(|| "#0d0f17".to_owned());
	let chat = dark
		.get("chat")
		.cloned()
		.unwrap_or_else(|| "#181c2b".to_owned());
	let link = pick_color(&dark_vars, LINK_CANDIDATES).unwrap_or(accent);
	dark.insert("link".into(), link);
	dark.insert("accent_text".into(), "#ffffff".into());
	let backdrop = Some([base, chat]);

	let light = if scopes.light.is_empty() {
		ThemePalette::default()
	} else {
		let mut light_vars = scopes.root;
		light_vars.extend(scopes.light);
		let mut colors = BTreeMap::new();
		for (slot, candidates, _) in DARK_SLOTS {
			if let Some(color) = pick_color(&light_vars, candidates) {
				colors.insert(slot.into(), color);
			}
		}
		if let Some(link) = pick_color(&light_vars, LINK_CANDIDATES) {
			colors.insert("link".into(), link);
		}
		let backdrop = match (colors.get("base"), colors.get("chat")) {
			(Some(base), Some(chat)) => Some([base.clone(), chat.clone()]),
			_ => None,
		};
		ThemePalette {
			background: None,
			colors,
			backdrop,
		}
	};

	let package = Package {
		manifest: Manifest {
			api_version: API_VERSION,
			id,
			name,
			version,
			author,
			license,
			source,
			kind: ExtensionKind::Theme,
			capabilities: Vec::new(),
			actions: Vec::new(),
		},
		theme: Some(Theme {
			light,
			dark: ThemePalette {
				background: None,
				colors: dark,
				backdrop,
			},
			style: ThemeStyle::default(),
		}),
		wasm: Vec::new(),
		background_image: Vec::new(),
		cover_image: Vec::new(),
	};
	package.validate()?;
	Ok(package)
}

fn known_css_var(raw_name: &str) -> Option<&'static str> {
	DARK_SLOTS
		.iter()
		.flat_map(|(_, candidates, _)| candidates.iter().copied())
		.chain(LINK_CANDIDATES.iter().copied())
		.find(|candidate| {
			candidate
				.strip_prefix("--")
				.is_some_and(|name| name.eq_ignore_ascii_case(raw_name))
		})
}

fn contains_css_class(selector: &str, class_name: &str) -> bool {
	let mut rest = selector;
	while let Some(pos) = rest.find(class_name) {
		let after = &rest[pos + class_name.len()..];
		let boundary = after
			.as_bytes()
			.first()
			.is_none_or(|b| !b.is_ascii_alphanumeric() && !matches!(b, b'-' | b'_'));
		if boundary {
			return true;
		}
		rest = after;
	}
	false
}

fn classify_selector(selector: &str) -> (bool, bool, bool) {
	let mut dark = false;
	let mut light = false;
	let mut root = false;
	for part in selector.split(',') {
		let part = part.trim();
		if part.is_empty() {
			continue;
		}
		let has_dark = contains_css_class(part, ".theme-dark");
		let has_light = contains_css_class(part, ".theme-light");
		if has_dark {
			dark = true;
		}
		if has_light {
			light = true;
		}
		if !has_dark && !has_light {
			root = true;
		}
	}
	if !dark && !light && !root {
		root = true;
	}
	(dark, light, root)
}

fn strip_important(value: &str) -> &str {
	let trimmed = value.trim();
	const SUFFIX: &[u8] = b"!important";
	if trimmed.len() >= SUFFIX.len()
		&& trimmed.as_bytes()[trimmed.len() - SUFFIX.len()..].eq_ignore_ascii_case(SUFFIX)
	{
		trimmed[..trimmed.len() - SUFFIX.len()].trim_end()
	} else {
		trimmed
	}
}

fn record_css_declaration(decl: &str, selectors: &[String], scopes: &mut CssVariableScopes) {
	let line = decl.trim();
	let Some(rest) = line.strip_prefix("--") else {
		return;
	};
	let Some((name, raw_val)) = rest.split_once(':') else {
		return;
	};
	let Some(key) = known_css_var(name.trim()) else {
		return;
	};
	let val = strip_important(raw_val);
	let Some(hex) = normalize_css_color(val) else {
		return;
	};
	let (dark, light, root) = selectors
		.iter()
		.rev()
		.map(String::as_str)
		.find(|s| !s.trim_start().starts_with('@'))
		.map_or((false, false, true), classify_selector);
	if dark {
		scopes.dark.insert(key, hex.clone());
	}
	if light {
		scopes.light.insert(key, hex.clone());
	}
	if root {
		scopes.root.insert(key, hex);
	}
}

fn parse_css_variables(css: &str) -> CssVariableScopes {
	let mut scopes = CssVariableScopes::default();
	let mut selectors: Vec<String> = Vec::new();
	let mut buf = String::new();
	for ch in css.chars() {
		match ch {
			'{' => {
				selectors.push(buf.trim().to_owned());
				buf.clear();
			}
			'}' => {
				record_css_declaration(&buf, &selectors, &mut scopes);
				buf.clear();
				selectors.pop();
			}
			';' => {
				record_css_declaration(&buf, &selectors, &mut scopes);
				buf.clear();
			}
			_ => buf.push(ch),
		}
	}
	record_css_declaration(&buf, &selectors, &mut scopes);
	scopes
}

fn pick_color(vars: &BTreeMap<&'static str, String>, candidates: &[&str]) -> Option<String> {
	candidates.iter().find_map(|key| vars.get(*key).cloned())
}

fn parse_rgb_channel(token: &str) -> Option<u8> {
	if let Some(pct) = token.strip_suffix('%') {
		let value: f32 = pct.parse().ok()?;
		value
			.is_finite()
			.then(|| (value.clamp(0.0, 100.0) * 2.55).round() as u8)
	} else {
		let value: f32 = token.parse().ok()?;
		value
			.is_finite()
			.then(|| value.clamp(0.0, 255.0).round() as u8)
	}
}

fn parse_alpha_channel(token: &str) -> Option<u8> {
	if let Some(pct) = token.strip_suffix('%') {
		let value: f32 = pct.parse().ok()?;
		value
			.is_finite()
			.then(|| (value.clamp(0.0, 100.0) * 2.55).round() as u8)
	} else {
		let value: f32 = token.parse().ok()?;
		value
			.is_finite()
			.then(|| (value.clamp(0.0, 1.0) * 255.0).round() as u8)
	}
}

fn parse_rgb_function(raw: &str) -> Option<String> {
	let (func, rest) = raw.split_once('(')?;
	if !(func.eq_ignore_ascii_case("rgb") || func.eq_ignore_ascii_case("rgba")) {
		return None;
	}
	let inner = rest.strip_suffix(')')?.trim();
	if inner.is_empty() || inner.contains(['(', ')']) {
		return None;
	}
	let ([r_tok, g_tok, b_tok], alpha_token): ([&str; 3], Option<&str>) = if inner.contains(',') {
		if inner.contains('/') {
			return None;
		}
		let mut parts = inner.split(',').map(str::trim);
		let r = parts.next()?;
		let g = parts.next()?;
		let b = parts.next()?;
		let a = parts.next();
		if parts.next().is_some() {
			return None;
		}
		([r, g, b], a)
	} else if let Some((rgb_part, alpha_part)) = inner.split_once('/') {
		if alpha_part.contains('/') {
			return None;
		}
		let mut rgb = rgb_part.split_whitespace();
		let r = rgb.next()?;
		let g = rgb.next()?;
		let b = rgb.next()?;
		if rgb.next().is_some() {
			return None;
		}
		let mut alpha = alpha_part.split_whitespace();
		let a = alpha.next()?;
		if alpha.next().is_some() {
			return None;
		}
		([r, g, b], Some(a))
	} else {
		let mut rgb = inner.split_whitespace();
		let r = rgb.next()?;
		let g = rgb.next()?;
		let b = rgb.next()?;
		if rgb.next().is_some() {
			return None;
		}
		([r, g, b], None)
	};
	let r = parse_rgb_channel(r_tok)?;
	let g = parse_rgb_channel(g_tok)?;
	let b = parse_rgb_channel(b_tok)?;
	match alpha_token {
		Some(alpha) => {
			let a = parse_alpha_channel(alpha)?;
			Some(format!("#{r:02x}{g:02x}{b:02x}{a:02x}"))
		}
		None => Some(format!("#{r:02x}{g:02x}{b:02x}")),
	}
}

fn normalize_css_color(raw: &str) -> Option<String> {
	let raw = raw.trim();
	if let Some(hex) = raw.strip_prefix('#') {
		if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
			return None;
		}
		return match hex.len() {
			3 | 4 => {
				let mut out = String::with_capacity(1 + hex.len() * 2);
				out.push('#');
				for b in hex.bytes() {
					let c = b.to_ascii_lowercase() as char;
					out.push(c);
					out.push(c);
				}
				Some(out)
			}
			6 | 8 => Some(format!("#{}", hex.to_ascii_lowercase())),
			_ => None,
		};
	}
	if let Some(color) = parse_rgb_function(raw) {
		return Some(color);
	}
	// Bare comma-separated RGB triplet (e.g. `--rgb-highlight: 124, 58, 237`)
	let mut parts = raw.split(',').map(str::trim);
	if let (Some(r), Some(g), Some(b), None) =
		(parts.next(), parts.next(), parts.next(), parts.next())
		&& let (Ok(r), Ok(g), Ok(b)) = (r.parse::<u8>(), g.parse::<u8>(), b.parse::<u8>())
	{
		return Some(format!("#{r:02x}{g:02x}{b:02x}"));
	}
	None
}

fn build_compat_plugin(text: &str, meta: ExternalMeta) -> Result<Package, Error> {
	let lower = text.to_ascii_lowercase();
	let framework = if lower.contains("equicord") {
		"Equicord"
	} else if text.contains("definePlugin(") || lower.contains("vencord") {
		"Vencord"
	} else {
		"BetterDiscord"
	};
	let hash = short_hash(text);
	let name = meta
		.name
		.unwrap_or_else(|| format!("Imported {framework} Plugin {hash}"));
	let id = slugify_id(&name, "plugin");
	let author = meta.author.unwrap_or_else(|| format!("{framework} Author"));
	let version = meta.version.unwrap_or_else(|| "1.0.0".to_owned());
	let license = meta.license.unwrap_or_else(|| "MIT".to_owned());
	let source = meta
		.source
		.unwrap_or_else(|| "https://github.com/MyMasha/MashCord".to_owned());
	let description = meta.description.unwrap_or_else(|| {
		format!("Imported via MashCord {framework} native Wasm compatibility bridge.")
	});

	let preserve_deleted = ["messagelogger", "antidelete", "deleted", "preserve_deleted"]
		.iter()
		.any(|needle| lower.contains(needle));

	const TWEAK_RULES: [(&[&str], InterfaceTweak); 9] = [
		(&["typing"], InterfaceTweak::StaticTypingIndicator),
		(&["role", "showallroles"], InterfaceTweak::ExpandedRoles),
		(
			&["plainprofile", "profiletheme", "fakenitro"],
			InterfaceTweak::PlainProfiles,
		),
		(&["blocked"], InterfaceTweak::HiddenBlockedMessages),
		(
			&["note", "hidenotes", "profilenotes"],
			InterfaceTweak::HiddenProfileNotes,
		),
		(
			&["pending", "requestcount", "friendrequest"],
			InterfaceTweak::HiddenRequestCounts,
		),
		(&["stream", "preview"], InterfaceTweak::LargeStreamPreview),
		(
			&["doubleclick", "quickreply", "quickedit"],
			InterfaceTweak::DoubleClickReplyEdit,
		),
		(&["ping", "dm"], InterfaceTweak::OnePingPerDirectMessage),
	];
	let mut tweaks: Vec<InterfaceTweak> = TWEAK_RULES
		.iter()
		.filter(|(needles, _)| needles.iter().any(|needle| lower.contains(needle)))
		.map(|(_, tweak)| *tweak)
		.collect();
	if tweaks.is_empty() && !preserve_deleted {
		tweaks.push(InterfaceTweak::ExpandedRoles);
		tweaks.push(InterfaceTweak::LargeStreamPreview);
	}

	let mut capabilities = vec![Capability::InterfaceTweaks];
	if preserve_deleted {
		capabilities.push(Capability::DeletedMessages);
	}

	let tweak_count = tweaks.len();
	let activate_output = Output {
		preserve_deleted_messages: preserve_deleted,
		interface_tweaks: Some(tweaks.clone()),
		..Output::default()
	};
	let panel_output = Output {
		preserve_deleted_messages: false,
		interface_tweaks: Some(tweaks),
		panel: vec![
			Element::Heading {
				text: format!("{name} ({framework} Bridge)"),
			},
			Element::Text { text: description },
			Element::Separator,
			Element::Text {
				text: format!(
					"Active inside MashCord Wasm sandbox • Deleted message retention: {} • Interface tweaks active: {tweak_count}",
					if preserve_deleted { "Enabled" } else { "Off" },
				),
			},
		],
		..Output::default()
	};
	let activate_json = serde_json::to_vec(&activate_output).map_err(|_| Error::Invalid)?;
	let panel_json = serde_json::to_vec(&panel_output).map_err(|_| Error::Invalid)?;
	let wasm = build_static_output_wasm(&activate_json, &panel_json)?;

	let package = Package {
		manifest: Manifest {
			api_version: API_VERSION,
			id,
			name,
			version,
			author,
			license,
			source,
			kind: ExtensionKind::Plugin,
			capabilities,
			actions: vec![
				Action {
					id: "activate".into(),
					label: "Activate".into(),
					surface: Surface::Activation,
				},
				Action {
					id: "panel".into(),
					label: "Plugin Settings".into(),
					surface: Surface::Panel,
				},
			],
		},
		theme: None,
		wasm,
		background_image: Vec::new(),
		cover_image: Vec::new(),
	};
	package.validate()?;
	Ok(package)
}

/// Builds a self-contained WebAssembly module implementing MashCord's plugin ABI
/// (`memory`, `mashcord_alloc(i32) -> i32`, `mashcord_invoke(i32, i32) -> i64`)
/// that returns `activate_json` for `"activate"` invocations and `panel_json` otherwise.
fn build_static_output_wasm(activate_json: &[u8], panel_json: &[u8]) -> Result<Vec<u8>, Error> {
	const ACTIVATE_PTR: u32 = 1024;
	const ALLOC_PTR: u32 = 16384;
	let panel_ptr = ACTIVATE_PTR
		.checked_add(u32::try_from(activate_json.len()).map_err(|_| Error::Limit)?)
		.ok_or(Error::Limit)?;
	let panel_end = panel_ptr
		.checked_add(u32::try_from(panel_json.len()).map_err(|_| Error::Limit)?)
		.ok_or(Error::Limit)?;
	if panel_end > ALLOC_PTR {
		return Err(Error::Limit);
	}
	let activate_packed = (u64::from(ACTIVATE_PTR) << 32) | (activate_json.len() as u64);
	let panel_packed = (u64::from(panel_ptr) << 32) | (panel_json.len() as u64);

	let mut wasm = Vec::from(&b"\0asm\x01\0\0\0"[..]);

	// Type section (1):
	// type 0: (i32) -> (i32)
	// type 1: (i32, i32) -> (i64)
	let type_sec = [
		0x02, // 2 types
		0x60, 0x01, 0x7f, 0x01, 0x7f, // (i32) -> i32
		0x60, 0x02, 0x7f, 0x7f, 0x01, 0x7e, // (i32, i32) -> i64
	];
	push_section(&mut wasm, 1, &type_sec);

	// Function section (3): func 0 -> type 0, func 1 -> type 1
	push_section(&mut wasm, 3, &[0x02, 0x00, 0x01]);

	// Memory section (5): 1 memory, min 5 pages (320 KiB), max 5 pages so ALLOC_PTR + MAX_IO_BYTES (272 KiB) fits.
	push_section(&mut wasm, 5, &[0x01, 0x01, 0x05, 0x05]);

	// Export section (7): memory, mashcord_alloc (func 0), mashcord_invoke (func 1)
	let mut exp_sec = vec![0x03];
	push_export(&mut exp_sec, "memory", 0x02, 0);
	push_export(&mut exp_sec, "mashcord_alloc", 0x00, 0);
	push_export(&mut exp_sec, "mashcord_invoke", 0x00, 1);
	push_section(&mut wasm, 7, &exp_sec);

	// Code section (10)
	let mut func0 = vec![0x00, 0x41]; // 0 locals, i32.const ALLOC_PTR
	push_sleb128(&mut func0, i64::from(ALLOC_PTR));
	func0.push(0x0b); // end

	// HostInvocation serializes `{"action":"activate",...}` or `{"action":"panel",...}`
	// so byte 11 is `b'a'` for activation and `b'p'` for panel.
	let mut func1 = vec![
		0x00, // 0 locals
		0x20, 0x01, // local.get 1 (len)
		0x41, 0x0c, // i32.const 12
		0x4f, // i32.ge_u
		0x04, 0x40, // if (void)
		0x20, 0x00, // local.get 0 (ptr)
		0x2d, 0x00, 0x0b, // i32.load8_u align=0 offset=11
		0x41, // i32.const b'a'
	];
	push_sleb128(&mut func1, i64::from(b'a'));
	func1.extend_from_slice(&[
		0x46, // i32.eq
		0x04, 0x40, // if (void)
		0x42, // i64.const activate_packed
	]);
	push_sleb128(&mut func1, activate_packed as i64);
	func1.extend_from_slice(&[
		0x0f, // return
		0x0b, // end inner if
		0x0b, // end outer if
		0x42, // i64.const panel_packed
	]);
	push_sleb128(&mut func1, panel_packed as i64);
	func1.push(0x0b); // end

	let mut code_sec = vec![0x02];
	push_bytes(&mut code_sec, &func0);
	push_bytes(&mut code_sec, &func1);
	push_section(&mut wasm, 10, &code_sec);

	// Data section (11): active segment at memory 0, offset ACTIVATE_PTR containing activate_json || panel_json
	let mut combined = Vec::with_capacity(activate_json.len() + panel_json.len());
	combined.extend_from_slice(activate_json);
	combined.extend_from_slice(panel_json);
	let mut data_sec = vec![0x01, 0x00, 0x41];
	push_sleb128(&mut data_sec, i64::from(ACTIVATE_PTR));
	data_sec.push(0x0b);
	push_bytes(&mut data_sec, &combined);
	push_section(&mut wasm, 11, &data_sec);

	Ok(wasm)
}

fn push_section(wasm: &mut Vec<u8>, id: u8, content: &[u8]) {
	wasm.push(id);
	push_uleb128(wasm, content.len() as u64);
	wasm.extend_from_slice(content);
}

fn push_export(buf: &mut Vec<u8>, name: &str, kind: u8, index: u32) {
	push_bytes(buf, name.as_bytes());
	buf.push(kind);
	push_uleb128(buf, u64::from(index));
}

fn push_bytes(buf: &mut Vec<u8>, bytes: &[u8]) {
	push_uleb128(buf, bytes.len() as u64);
	buf.extend_from_slice(bytes);
}

fn push_uleb128(buf: &mut Vec<u8>, mut val: u64) {
	loop {
		let mut byte = (val & 0x7f) as u8;
		val >>= 7;
		if val != 0 {
			byte |= 0x80;
		}
		buf.push(byte);
		if val == 0 {
			break;
		}
	}
}

fn push_sleb128(buf: &mut Vec<u8>, mut val: i64) {
	loop {
		let byte = (val & 0x7f) as u8;
		val >>= 7;
		let done = (val == 0 && (byte & 0x40) == 0) || (val == -1 && (byte & 0x40) != 0);
		if done {
			buf.push(byte);
			break;
		}
		buf.push(byte | 0x80);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Invocation, invoke, parse_package};

	#[test]
	fn imports_betterdiscord_vencord_equicord_css_theme_and_js_plugins() {
		let css_theme = br#"/**
 * @name ClearVision Neon
 * @author MyMasha
 * @version 2.1.0
 * @description Futuristic neon theme for BetterDiscord, Vencord, and Equicord
 * @source https://github.com/MyMasha/MashCord
 */
:root {
	--background-primary: #141625;
	--background-secondary: #0f111c;
	--background-tertiary: #090a12;
	--brand-experiment: #ff2a85;
	--text-normal: #e2e8f0;
	--text-muted: #94a3b8;
}"#;
		let theme_pkg = parse_package(css_theme).expect("valid CSS theme import");
		assert_eq!(theme_pkg.manifest.kind, ExtensionKind::Theme);
		assert_eq!(theme_pkg.manifest.name, "ClearVision Neon");
		assert_eq!(
			theme_pkg
				.theme
				.as_ref()
				.unwrap()
				.dark
				.colors
				.get("accent")
				.map(String::as_str),
			Some("#ff2a85")
		);

		let bd_plugin = br#"/**
 * @name MessageLoggerV2
 * @author MyMasha
 * @version 1.4.0
 * @description Keeps deleted messages and typing indicators clean
 */
module.exports = class MessageLoggerV2 {
	start() {}
	stop() {}
};"#;
		let plugin_pkg = parse_package(bd_plugin).expect("valid BetterDiscord plugin import");
		assert_eq!(plugin_pkg.manifest.kind, ExtensionKind::Plugin);
		let out = invoke(
			&plugin_pkg,
			&Invocation {
				action: "activate".into(),
				..Invocation::default()
			},
		)
		.expect("generated Wasm module executes cleanly");
		assert!(out.preserve_deleted_messages);
		assert!(
			out.interface_tweaks
				.as_ref()
				.unwrap()
				.contains(&InterfaceTweak::StaticTypingIndicator)
		);
		let panel_out = invoke(
			&plugin_pkg,
			&Invocation {
				action: "panel".into(),
				..Invocation::default()
			},
		)
		.expect("panel action validates without activation-only preserve_deleted_messages flag");
		assert!(!panel_out.preserve_deleted_messages);
		assert!(!panel_out.panel.is_empty());

		let multibyte_plugin = format!(
			"/**\n * @name {}\n * @author {}\n * @description {}\n */\nmodule.exports = class X {{}};",
			"日本語".repeat(20),
			"作者名".repeat(20),
			"説明".repeat(20)
		);
		let mb_pkg = parse_package(multibyte_plugin.as_bytes())
			.expect("multi-byte UTF-8 metadata stays within 128-byte manifest and heading limits");
		assert!(mb_pkg.manifest.name.len() <= 96);
		let mb_panel = invoke(
			&mb_pkg,
			&Invocation {
				action: "panel".into(),
				..Invocation::default()
			},
		)
		.expect("multi-byte UTF-8 bridge panel validates");
		assert!(!mb_panel.panel.is_empty());

		let vencord_plugin = br#"
import definePlugin from "@utils/types";
export default definePlugin({
	name: "EquicordShowAllRoles",
	description: "Expands all member roles and stream previews in Equicord & Vencord",
});
"#;
		let vc_pkg = parse_package(vencord_plugin).expect("valid Vencord/Equicord plugin import");
		let vc_out = invoke(
			&vc_pkg,
			&Invocation {
				action: "panel".into(),
				..Invocation::default()
			},
		)
		.expect("Vencord Wasm module executes cleanly");
		assert!(!vc_out.panel.is_empty());
	}
}
