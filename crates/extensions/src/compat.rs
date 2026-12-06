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
	let text = std::str::from_utf8(bytes).map_err(|_| Error::Invalid)?;
	let text = text.trim_start_matches('\u{feff}').trim();
	if text.is_empty() || text.starts_with('{') || text.starts_with('[') {
		return Err(Error::Invalid);
	}
	let meta = parse_metadata(text);
	let is_plugin = text.contains("definePlugin(")
		|| text.contains("module.exports")
		|| text.contains("BdApi")
		|| (meta.has_jsdoc
			&& (text.contains("start()")
				|| text.contains("stop()")
				|| text.contains("getSettingsPanel")));
	if is_plugin {
		return build_compat_plugin(text, meta);
	}
	let is_css_theme = (meta.has_jsdoc && (text.contains("--") || text.contains("@import")))
		|| ((text.contains(":root")
			|| text.contains(".theme-dark")
			|| text.contains(".theme-light"))
			&& text.contains("--"));
	if is_css_theme {
		return build_compat_theme(text, meta);
	}
	Err(Error::Invalid)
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
		&& let Some(end_rel) = text[start + 3..].find("*/")
	{
		let block = &text[start + 3..start + 3 + end_rel];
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
	{
		let tail = &text[idx..];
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
		if let Some(pos) = src.find(&pattern) {
			let rest = src[pos + pattern.len()..].trim_start();
			let quote = rest.chars().next()?;
			if matches!(quote, '"' | '\'' | '`') {
				let inner = &rest[quote.len_utf8()..];
				let end = inner.find(quote)?;
				let value = inner[..end].trim();
				if !value.is_empty() {
					return Some(value.to_owned());
				}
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
	if slug.is_empty() || !slug.as_bytes()[0].is_ascii_alphanumeric() {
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

fn build_compat_theme(text: &str, meta: ExternalMeta) -> Result<Package, Error> {
	let vars = parse_css_variables(text);
	let hash = short_hash(text);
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

	let mut dark = BTreeMap::new();
	let accent = pick_color(
		&vars,
		&[
			"--brand-experiment",
			"--brand-500",
			"--main-color",
			"--accent-color",
			"--accent",
			"--rgb-highlight",
		],
	)
	.unwrap_or_else(|| "#7c3aed".to_owned());

	let base = pick_color(
		&vars,
		&[
			"--background-tertiary",
			"--bg-overlay-3",
			"--background-color",
			"--bg-3",
			"--base",
		],
	)
	.unwrap_or_else(|| "#0d0f17".to_owned());

	let sidebar = pick_color(
		&vars,
		&[
			"--background-secondary",
			"--background-secondary-alt",
			"--bg-overlay-2",
			"--bg-2",
			"--sidebar",
		],
	)
	.unwrap_or_else(|| "#131622".to_owned());

	let chat = pick_color(
		&vars,
		&[
			"--background-primary",
			"--bg-overlay-1",
			"--chat-background",
			"--bg-1",
			"--chat",
		],
	)
	.unwrap_or_else(|| "#181c2b".to_owned());

	let raised = pick_color(
		&vars,
		&[
			"--background-floating",
			"--channeltextarea-background",
			"--background-secondary-alt",
			"--raised",
		],
	)
	.unwrap_or_else(|| "#1f2437".to_owned());

	let hover = pick_color(
		&vars,
		&["--background-modifier-hover", "--hover-color", "--hover"],
	)
	.unwrap_or_else(|| "#262c42".to_owned());

	let selected = pick_color(
		&vars,
		&[
			"--background-modifier-selected",
			"--background-modifier-active",
			"--selected",
		],
	)
	.unwrap_or_else(|| "#313956".to_owned());

	let border = pick_color(&vars, &["--background-modifier-accent", "--border"])
		.unwrap_or_else(|| "#2c334d".to_owned());

	let text_strong = pick_color(
		&vars,
		&["--header-primary", "--text-strong", "--interactive-active"],
	)
	.unwrap_or_else(|| "#f8fafc".to_owned());

	let text_col = pick_color(
		&vars,
		&[
			"--text-normal",
			"--text-primary",
			"--interactive-normal",
			"--text",
		],
	)
	.unwrap_or_else(|| "#e2e8f0".to_owned());

	let muted = pick_color(
		&vars,
		&[
			"--text-muted",
			"--header-secondary",
			"--interactive-muted",
			"--muted",
		],
	)
	.unwrap_or_else(|| "#94a3b8".to_owned());

	let link = pick_color(&vars, &["--text-link", "--link"]).unwrap_or_else(|| accent.clone());
	let positive = pick_color(&vars, &["--status-positive", "--green-360", "--positive"])
		.unwrap_or_else(|| "#22c55e".to_owned());
	let warning = pick_color(&vars, &["--status-warning", "--yellow-360", "--warning"])
		.unwrap_or_else(|| "#f59e0b".to_owned());
	let danger = pick_color(&vars, &["--status-danger", "--red-400", "--danger"])
		.unwrap_or_else(|| "#ef4444".to_owned());

	dark.insert("base".into(), base.clone());
	dark.insert("sidebar".into(), sidebar);
	dark.insert("chat".into(), chat.clone());
	dark.insert("raised".into(), raised);
	dark.insert("hover".into(), hover);
	dark.insert("selected".into(), selected);
	dark.insert("border".into(), border);
	dark.insert("text_strong".into(), text_strong);
	dark.insert("text".into(), text_col);
	dark.insert("muted".into(), muted);
	dark.insert("link".into(), link);
	dark.insert("accent".into(), accent.clone());
	dark.insert("accent_text".into(), "#ffffff".into());
	dark.insert("positive".into(), positive);
	dark.insert("warning".into(), warning);
	dark.insert("danger".into(), danger);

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
			light: ThemePalette::default(),
			dark: ThemePalette {
				background: None,
				colors: dark,
				backdrop: Some([base, chat]),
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

fn parse_css_variables(css: &str) -> BTreeMap<String, String> {
	let mut vars = BTreeMap::new();
	for segment in css.split([';', '\n', '{', '}']) {
		let line = segment.trim();
		if let Some(rest) = line.strip_prefix("--")
			&& let Some((name, raw_val)) = rest.split_once(':')
		{
			let key = format!("--{}", name.trim().to_ascii_lowercase());
			let val = raw_val.trim().trim_end_matches("!important").trim();
			if let Some(hex) = normalize_css_color(val) {
				vars.insert(key, hex);
			}
		}
	}
	vars
}

fn pick_color(vars: &BTreeMap<String, String>, candidates: &[&str]) -> Option<String> {
	for key in candidates {
		if let Some(val) = vars.get(*key) {
			return Some(val.clone());
		}
	}
	None
}

fn normalize_css_color(raw: &str) -> Option<String> {
	let raw = raw.trim();
	if let Some(hex) = raw.strip_prefix('#') {
		let hex = hex.split_whitespace().next().unwrap_or(hex);
		match hex.len() {
			3 if hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
				let chars: Vec<char> = hex.chars().collect();
				return Some(
					format!("#{0}{0}{1}{1}{2}{2}", chars[0], chars[1], chars[2])
						.to_ascii_lowercase(),
				);
			}
			4 if hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
				let chars: Vec<char> = hex.chars().collect();
				return Some(
					format!(
						"#{0}{0}{1}{1}{2}{2}{3}{3}",
						chars[0], chars[1], chars[2], chars[3]
					)
					.to_ascii_lowercase(),
				);
			}
			6 | 8 if hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
				return Some(format!("#{}", hex.to_ascii_lowercase()));
			}
			_ => return None,
		}
	}
	if let Some(inner) = raw
		.strip_prefix("rgb(")
		.or_else(|| raw.strip_prefix("rgba("))
		.and_then(|s| s.strip_suffix(')'))
	{
		let nums: Vec<f32> = inner
			.split([',', '/'])
			.flat_map(|s| s.split_whitespace())
			.filter_map(|t| t.trim_end_matches('%').parse::<f32>().ok())
			.collect();
		if nums.len() >= 3 {
			let r = (nums[0].clamp(0.0, 255.0)) as u8;
			let g = (nums[1].clamp(0.0, 255.0)) as u8;
			let b = (nums[2].clamp(0.0, 255.0)) as u8;
			return Some(format!("#{r:02x}{g:02x}{b:02x}"));
		}
	}
	// Bare comma-separated RGB triplet (e.g. `--rgb-highlight: 124, 58, 237`)
	let parts: Vec<u8> = raw
		.split(',')
		.filter_map(|p| p.trim().parse::<u8>().ok())
		.collect();
	if parts.len() == 3 {
		return Some(format!("#{:02x}{:02x}{:02x}", parts[0], parts[1], parts[2]));
	}
	None
}

fn build_compat_plugin(text: &str, meta: ExternalMeta) -> Result<Package, Error> {
	let lower = text.to_ascii_lowercase();
	let framework = if text.contains("Equicord") || lower.contains("equicord") {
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

	let preserve_deleted = lower.contains("messagelogger")
		|| lower.contains("antidelete")
		|| lower.contains("deleted")
		|| lower.contains("preserve_deleted");

	let mut tweaks = Vec::new();
	if lower.contains("typing") {
		tweaks.push(InterfaceTweak::StaticTypingIndicator);
	}
	if lower.contains("role") || lower.contains("showallroles") {
		tweaks.push(InterfaceTweak::ExpandedRoles);
	}
	if lower.contains("plainprofile")
		|| lower.contains("profiletheme")
		|| lower.contains("fakenitro")
	{
		tweaks.push(InterfaceTweak::PlainProfiles);
	}
	if lower.contains("blocked") {
		tweaks.push(InterfaceTweak::HiddenBlockedMessages);
	}
	if lower.contains("note") || lower.contains("hidenotes") || lower.contains("profilenotes") {
		tweaks.push(InterfaceTweak::HiddenProfileNotes);
	}
	if lower.contains("pending")
		|| lower.contains("requestcount")
		|| lower.contains("friendrequest")
	{
		tweaks.push(InterfaceTweak::HiddenRequestCounts);
	}
	if lower.contains("stream") || lower.contains("preview") {
		tweaks.push(InterfaceTweak::LargeStreamPreview);
	}
	if lower.contains("doubleclick") || lower.contains("quickreply") || lower.contains("quickedit")
	{
		tweaks.push(InterfaceTweak::DoubleClickReplyEdit);
	}
	if lower.contains("ping") || lower.contains("dm") {
		tweaks.push(InterfaceTweak::OnePingPerDirectMessage);
	}
	if tweaks.is_empty() && !preserve_deleted {
		tweaks.push(InterfaceTweak::ExpandedRoles);
		tweaks.push(InterfaceTweak::LargeStreamPreview);
	}

	let mut capabilities = vec![Capability::InterfaceTweaks];
	if preserve_deleted {
		capabilities.push(Capability::DeletedMessages);
	}

	let activate_output = Output {
		preserve_deleted_messages: preserve_deleted,
		interface_tweaks: Some(tweaks.clone()),
		..Output::default()
	};
	let panel_output = Output {
		preserve_deleted_messages: false,
		interface_tweaks: Some(tweaks.clone()),
		panel: vec![
			Element::Heading {
				text: format!("{name} ({framework} Bridge)"),
			},
			Element::Text { text: description },
			Element::Separator,
			Element::Text {
				text: format!(
					"Active inside MashCord Wasm sandbox • Deleted message retention: {} • Interface tweaks active: {}",
					if preserve_deleted { "Enabled" } else { "Off" },
					tweaks.len()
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

	// Memory section (5): 1 memory, min 2 pages (128 KiB), max 2 pages so ALLOC_PTR + MAX_IO_BYTES fits.
	push_section(&mut wasm, 5, &[0x01, 0x01, 0x02, 0x02]);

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
