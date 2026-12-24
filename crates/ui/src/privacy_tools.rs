//! Native privacy & automation helpers: ClearUrls, AnonymiseFileNames, and Streamer Mode.
use model::PowerModuleId;
use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};

const STREAMER_MODE_KEY: &str = "privacy-streamer-mode-active";
const STREAMER_PREFS_KEY: &str = "privacy-streamer-mode-prefs";
const CHAT_EXTRAS_KEY: &str = "chat-extras-prefs";

/// Returns whether Streamer Mode should be active for the current frame's module config
/// and screen-sharing state.
pub fn streamer_mode_active(ctx: &egui::Context, screen_sharing: bool) -> bool {
	crate::power_modules::enabled(ctx, PowerModuleId::StreamerMode)
		|| (screen_sharing
			&& crate::power_modules::enabled(ctx, PowerModuleId::StreamerModeOnStream))
}

/// Publishes the resolved Streamer Mode state for this frame into `ctx` temp storage.
pub(crate) fn publish_streamer_mode(ctx: &egui::Context, active: bool) {
	ctx.data_mut(|data| data.insert_temp(egui::Id::unique(STREAMER_MODE_KEY), active));
}

/// Publishes granular Streamer Mode redaction preferences for this frame into `ctx`.
pub(crate) fn publish_streamer_mode_prefs(
	ctx: &egui::Context,
	prefs: model::user_settings::StreamerModePreferences,
) {
	ctx.data_mut(|data| data.insert_temp(egui::Id::unique(STREAMER_PREFS_KEY), prefs));
}

/// Fast per-frame read of whether Streamer Mode is currently active.
pub fn is_streamer_mode_active(ctx: &egui::Context) -> bool {
	ctx.data(|data| {
		data.get_temp::<bool>(egui::Id::unique(STREAMER_MODE_KEY))
			.unwrap_or(false)
	})
}

/// Returns the published granular Streamer Mode preferences (defaults when unset).
pub fn streamer_mode_prefs(ctx: &egui::Context) -> model::user_settings::StreamerModePreferences {
	ctx.data(|data| {
		data.get_temp::<model::user_settings::StreamerModePreferences>(egui::Id::unique(
			STREAMER_PREFS_KEY,
		))
		.unwrap_or_default()
	})
}

/// Whether Streamer Mode is active AND personal information should be hidden.
pub fn streamer_hide_personal(ctx: &egui::Context) -> bool {
	is_streamer_mode_active(ctx) && streamer_mode_prefs(ctx).streamer_hide_personal
}

/// Whether Streamer Mode is active AND invite links/codes should be masked.
pub fn streamer_hide_invites(ctx: &egui::Context) -> bool {
	is_streamer_mode_active(ctx) && streamer_mode_prefs(ctx).streamer_hide_invites
}

/// Whether Streamer Mode is active AND Discord links/content should be masked.
pub fn streamer_hide_links(ctx: &egui::Context) -> bool {
	is_streamer_mode_active(ctx) && streamer_mode_prefs(ctx).streamer_hide_links
}

/// Publishes the active Chat & Media display preferences for fast widget reads.
pub(crate) fn publish_chat_extras(
	ctx: &egui::Context,
	prefs: model::user_settings::ChatExtrasPreferences,
) {
	ctx.data_mut(|data| data.insert_temp(egui::Id::unique(CHAT_EXTRAS_KEY), prefs));
}

/// Returns the published Chat & Media display preferences (defaults when unset).
pub fn chat_extras(ctx: &egui::Context) -> model::user_settings::ChatExtrasPreferences {
	ctx.data(|data| {
		data.get_temp::<model::user_settings::ChatExtrasPreferences>(egui::Id::unique(
			CHAT_EXTRAS_KEY,
		))
		.unwrap_or_default()
	})
}

/// Whether `url` points to a Discord domain (`discord.com`, `discordapp.com`, `discord.gg`).
pub fn is_discord_url(url: &str) -> bool {
	url::Url::parse(url).ok().is_some_and(|parsed| {
		parsed.host_str().is_some_and(|host| {
			host_matches(host, "discord.com")
				|| host_matches(host, "discordapp.com")
				|| host_matches(host, "discord.gg")
		})
	})
}

/// Masks a raw invite code so it is not exposed on stream.
pub fn mask_invite_code(code: &str) -> String {
	if code.is_empty() {
		String::new()
	} else {
		"••••••••".to_owned()
	}
}

/// Masks the invite code inside an invite URL while preserving its host prefix.
pub fn mask_invite_link(link: &str) -> String {
	for prefix in ["https://discord.gg/", "http://discord.gg/", "discord.gg/"] {
		if link.starts_with(prefix) {
			return format!("{prefix}••••••••");
		}
	}
	mask_invite_code(link)
}

/// Masks sensitive account hints (display name, username, email hints) while streaming.
pub fn mask_sensitive_hint(text: &str) -> &'static str {
	if text.is_empty() {
		""
	} else {
		"••••••••"
	}
}

/// Generates a randomized alphanumeric filename using explicit random bytes, preserving
/// the original extension and `SPOILER_` prefix.
pub fn anonymise_filename_with_bytes(filename: &str, spoiler: bool, random: &[u8; 8]) -> String {
	model::anonymise_upload_filename(filename, spoiler, random)
}

/// Generates a randomized alphanumeric filename preserving the original extension and
/// `SPOILER_` prefix.
pub fn anonymise_filename(filename: &str, spoiler: bool) -> String {
	static COUNTER: AtomicU64 = AtomicU64::new(1);
	let tick = COUNTER.fetch_add(1, Ordering::Relaxed);
	let mut hasher = RandomState::new().build_hasher();
	hasher.write_u64(tick);
	hasher.write(filename.as_bytes());
	let random = hasher.finish().to_le_bytes();
	model::anonymise_upload_filename(filename, spoiler, &random)
}

/// Strips known tracking query parameters from `http://` and `https://` URLs inside `text`,
/// while leaving fenced code blocks (`` ``` ``) and inline code spans (`` ` ``) untouched.
pub fn clear_urls(text: &str) -> String {
	if !text.contains("http://") && !text.contains("https://") {
		return text.to_owned();
	}
	let bytes = text.as_bytes();
	let len = bytes.len();
	let mut out = String::with_capacity(len);
	let mut i = 0;

	while i < len {
		// Preserve fenced code blocks (` ```...``` `) verbatim.
		if bytes[i] == b'`' && text[i..].starts_with("```") {
			let start = i;
			i += 3;
			if let Some(rel) = text[i..].find("```") {
				i += rel + 3;
			} else {
				i = len;
			}
			out.push_str(&text[start..i]);
			continue;
		}
		// Preserve inline code spans (matching backtick runs) verbatim.
		if bytes[i] == b'`' {
			let start = i;
			let mut ticks = 0;
			while i < len && bytes[i] == b'`' {
				ticks += 1;
				i += 1;
			}
			let fence = &text[start..start + ticks];
			if let Some(rel) = text[i..].find(fence) {
				i += rel + ticks;
				out.push_str(&text[start..i]);
			} else {
				// Unclosed backtick run: emit just the backticks and keep scanning.
				out.push_str(fence);
			}
			continue;
		}
		// Match URL scheme at a clean boundary.
		if (text[i..].starts_with("https://") || text[i..].starts_with("http://"))
			&& (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
		{
			let end = scan_url_end(text, i);
			let candidate = &text[i..end];
			let cleaned = clean_single_url(candidate);
			out.push_str(&cleaned);
			i = end;
			continue;
		}
		let ch = text[i..].chars().next().expect("valid utf-8 boundary");
		out.push(ch);
		i += ch.len_utf8();
	}

	out
}

fn scan_url_end(text: &str, start: usize) -> usize {
	let bytes = text.as_bytes();
	let mut end = start;
	while end < bytes.len() {
		let b = bytes[end];
		if b.is_ascii_whitespace()
			|| matches!(
				b,
				b'<' | b'>' | b'"' | b'\'' | b'`' | b'{' | b'}' | b'|' | b'\\' | b'^'
			) {
			break;
		}
		end += 1;
	}
	// Trim trailing sentence punctuation and unbalanced closing brackets/parens.
	while end > start {
		let last = bytes[end - 1];
		match last {
			b'.' | b',' | b';' | b'!' | b':' => end -= 1,
			b')' => {
				let slice = &bytes[start..end];
				let opens = slice.iter().filter(|&&b| b == b'(').count();
				let closes = slice.iter().filter(|&&b| b == b')').count();
				if closes > opens {
					end -= 1;
				} else {
					break;
				}
			}
			b']' => {
				let slice = &bytes[start..end];
				let opens = slice.iter().filter(|&&b| b == b'[').count();
				let closes = slice.iter().filter(|&&b| b == b']').count();
				if closes > opens {
					end -= 1;
				} else {
					break;
				}
			}
			_ => break,
		}
	}
	end
}

fn clean_single_url(candidate: &str) -> String {
	let Some(query_pos) = candidate.find('?') else {
		return candidate.to_owned();
	};
	let Ok(parsed) = url::Url::parse(candidate) else {
		return candidate.to_owned();
	};
	let host = parsed.host_str();

	let (before_frag, frag) = match candidate.find('#') {
		Some(hash_pos) if hash_pos > query_pos => {
			(&candidate[..hash_pos], Some(&candidate[hash_pos..]))
		}
		Some(_) => return candidate.to_owned(),
		None => (candidate, None),
	};
	let base = &before_frag[..query_pos];
	let raw_query = &before_frag[query_pos + 1..];
	if raw_query.is_empty() {
		return candidate.to_owned();
	}

	let mut kept: Vec<&str> = Vec::new();
	let mut stripped_any = false;
	for segment in raw_query.split('&') {
		if segment.is_empty() {
			continue;
		}
		let raw_key = segment.split('=').next().unwrap_or("");
		let decoded_key = url::form_urlencoded::parse(raw_key.as_bytes())
			.next()
			.map(|(k, _)| k)
			.unwrap_or_else(|| std::borrow::Cow::Borrowed(raw_key));
		if is_tracking_param(host, &decoded_key) {
			stripped_any = true;
		} else {
			kept.push(segment);
		}
	}

	if !stripped_any {
		return candidate.to_owned();
	}

	let mut rebuilt = String::with_capacity(candidate.len());
	rebuilt.push_str(base);
	if !kept.is_empty() {
		rebuilt.push('?');
		for (idx, seg) in kept.iter().enumerate() {
			if idx > 0 {
				rebuilt.push('&');
			}
			rebuilt.push_str(seg);
		}
	}
	if let Some(frag) = frag {
		rebuilt.push_str(frag);
	}
	rebuilt
}

fn host_matches(host: &str, domain: &str) -> bool {
	host.eq_ignore_ascii_case(domain)
		|| (host.len() > domain.len()
			&& host.as_bytes()[host.len() - domain.len() - 1] == b'.'
			&& host[host.len() - domain.len()..].eq_ignore_ascii_case(domain))
}

fn is_youtube_or_spotify(host: Option<&str>) -> bool {
	host.is_some_and(|h| {
		host_matches(h, "youtube.com")
			|| host_matches(h, "youtu.be")
			|| host_matches(h, "spotify.com")
	})
}

fn is_twitter_or_x(host: Option<&str>) -> bool {
	host.is_some_and(|h| host_matches(h, "x.com") || host_matches(h, "twitter.com"))
}

fn is_tracking_param(host: Option<&str>, key: &str) -> bool {
	if key
		.as_bytes()
		.get(..4)
		.is_some_and(|prefix| prefix.eq_ignore_ascii_case(b"utm_"))
	{
		return true;
	}
	let lower = key.to_ascii_lowercase();
	match lower.as_str() {
		"fbclid" | "gclid" | "dclid" | "msclkid" | "yclid" | "mc_cid" | "mc_eid" | "igshid"
		| "ref_src" | "ref_url" | "feature" | "spm" | "_hsenc" | "_hsmi" | "mkt_tok"
		| "vero_id" | "oly_enc_id" | "oly_anon_id" => true,
		"si" => is_youtube_or_spotify(host),
		"s" | "t" => is_twitter_or_x(host),
		_ => false,
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use client_core::Command;

	#[test]
	fn clear_urls_strips_tracking_params_and_preserves_valid_params_fragments_and_code() {
		// YouTube: strips `si`, `utm_source`, `feature`, keeps `v` and fragment `#t=42s`.
		assert_eq!(
			clear_urls(
				"Check https://www.youtube.com/watch?v=dQw4w9WgXcQ&si=abc123&utm_source=share&feature=youtu.be#t=42s!"
			),
			"Check https://www.youtube.com/watch?v=dQw4w9WgXcQ#t=42s!"
		);
		// Spotify: strips `si`.
		assert_eq!(
			clear_urls("https://open.spotify.com/track/12345?si=deadbeef99"),
			"https://open.spotify.com/track/12345"
		);
		// X / Twitter: strips `s` and `t`.
		assert_eq!(
			clear_urls("https://x.com/rustlang/status/999?s=20&t=xyz789"),
			"https://x.com/rustlang/status/999"
		);
		// General search URL: preserves `q` and `p`, strips `fbclid` and `gclid`.
		assert_eq!(
			clear_urls(
				"https://example.org/search?q=rust+egui&p=2&fbclid=IwAR0&gclid=Cj0KCQ#results"
			),
			"https://example.org/search?q=rust+egui&p=2#results"
		);
		// Non-YouTube/Spotify keeps `si`; non-Twitter keeps `s` and `t`.
		assert_eq!(
			clear_urls("https://example.org/doc?si=keep&s=1&t=2"),
			"https://example.org/doc?si=keep&s=1&t=2"
		);
		// Inline code and fenced code blocks stay completely untouched.
		let with_code = "Inline `https://example.com/?utm_source=inline&fbclid=1` and\n```txt\nhttps://youtu.be/abc?si=codeblock&gclid=2\n```\nOutside: https://example.com/?utm_medium=chat&fbclid=3";
		assert_eq!(
			clear_urls(with_code),
			"Inline `https://example.com/?utm_source=inline&fbclid=1` and\n```txt\nhttps://youtu.be/abc?si=codeblock&gclid=2\n```\nOutside: https://example.com/"
		);
		// Multi-byte UTF-8 query parameter keys crossing byte index 4 must never panic.
		assert_eq!(
			clear_urls("https://example.com/?a🦀=1&utm_source=share"),
			"https://example.com/?a🦀=1"
		);
		assert_eq!(
			clear_urls("https://example.com/?a%F0%9F%A6%80=1&utm_medium=chat"),
			"https://example.com/?a%F0%9F%A6%80=1"
		);
	}

	#[test]
	fn anonymise_filename_preserves_extension_and_spoiler_prefix() {
		let a = anonymise_filename_with_bytes(
			"vacation-passport.png",
			false,
			&[1, 2, 3, 4, 5, 6, 7, 8],
		);
		let b = anonymise_filename_with_bytes(
			"vacation-passport.png",
			false,
			&[8, 7, 6, 5, 4, 3, 2, 1],
		);
		assert_ne!(a, b);
		assert!(a.ends_with(".png"));
		assert!(!a.contains("vacation"));
		assert!(!a.starts_with(model::SPOILER_PREFIX));
		let stem = a.strip_suffix(".png").unwrap();
		assert!(!stem.is_empty() && stem.bytes().all(|ch| ch.is_ascii_alphanumeric()));

		// Spoiler via flag adds SPOILER_ prefix once and keeps extension.
		let spoilered =
			anonymise_filename_with_bytes("secret-clip.mp4", true, &[9, 8, 7, 6, 5, 4, 3, 2]);
		assert!(spoilered.starts_with(model::SPOILER_PREFIX));
		assert!(spoilered.ends_with(".mp4"));
		assert!(!spoilered.contains("secret"));
		assert!(!spoilered[model::SPOILER_PREFIX.len()..].starts_with(model::SPOILER_PREFIX));

		// Already SPOILER_-prefixed filename preserves SPOILER_ without duplicating it.
		let already =
			anonymise_filename_with_bytes("SPOILER_private.JPG", false, &[4, 4, 4, 4, 4, 4, 4, 4]);
		assert!(already.starts_with(model::SPOILER_PREFIX));
		assert!(already.ends_with(".JPG"));
		assert!(!already[model::SPOILER_PREFIX.len()..].starts_with(model::SPOILER_PREFIX));

		// Files without extension still get a valid randomized stem.
		let no_ext = anonymise_filename_with_bytes("Makefile", false, &[7, 7, 7, 7, 7, 7, 7, 7]);
		assert!(!no_ext.contains('.'));
		assert!(no_ext.bytes().all(|ch| ch.is_ascii_alphanumeric()));

		// Non-deterministic wrapper produces valid distinct names across calls.
		let r1 = anonymise_filename("photo.webp", false);
		let r2 = anonymise_filename("photo.webp", false);
		assert_ne!(r1, r2);
		assert!(r1.ends_with(".webp") && r2.ends_with(".webp"));
	}

	#[test]
	fn silent_typing_blocks_typing_command_when_enabled() {
		let ctx = egui::Context::default();
		let mut state = test_support::demo_state();
		let channel = state.selected.expect("demo channel selected");
		let mut view = crate::MessagingUi::default();

		// Prime composer focus on an initial frame.
		let output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(1024.0, 720.0),
				)),
				..Default::default()
			},
			|ui| {
				let _ = view.show(ui, &mut state);
			},
		);
		output.drop_without_applying_deltas();

		// With SilentTyping enabled, typing into the composer must NOT emit Command::Typing.
		view.set_power_module_enabled(PowerModuleId::SilentTyping, true);
		let mut silent_commands = Vec::new();
		let output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(1024.0, 720.0),
				)),
				events: vec![egui::Event::Text("h".into())],
				..Default::default()
			},
			|ui| {
				silent_commands = view.show(ui, &mut state);
			},
		);
		output.drop_without_applying_deltas();
		assert!(
			!silent_commands
				.iter()
				.any(|cmd| matches!(cmd, Command::Typing { .. })),
			"SilentTyping must suppress Command::Typing"
		);

		// With SilentTyping disabled, typing emits Command::Typing for the selected channel.
		view.set_power_module_enabled(PowerModuleId::SilentTyping, false);
		let mut normal_commands = Vec::new();
		let output = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(1024.0, 720.0),
				)),
				events: vec![egui::Event::Text("i".into())],
				..Default::default()
			},
			|ui| {
				normal_commands = view.show(ui, &mut state);
			},
		);
		output.drop_without_applying_deltas();
		assert!(
			normal_commands
				.iter()
				.any(|cmd| matches!(cmd, Command::Typing { channel: at } if *at == channel)),
			"Typing must emit Command::Typing when SilentTyping is disabled"
		);
	}

	#[test]
	fn streamer_mode_activation_and_invite_masking() {
		let ctx = egui::Context::default();
		let mut cfg = model::PowerModulesConfig::default();

		// Neither module enabled: always off.
		crate::power_modules::publish(&ctx, &std::sync::Arc::new(cfg.clone()));
		assert!(!streamer_mode_active(&ctx, false));
		assert!(!streamer_mode_active(&ctx, true));

		// StreamerModeOnStream only: active solely while screen sharing.
		cfg.set_enabled(PowerModuleId::StreamerModeOnStream, true);
		crate::power_modules::publish(&ctx, &std::sync::Arc::new(cfg.clone()));
		assert!(!streamer_mode_active(&ctx, false));
		assert!(streamer_mode_active(&ctx, true));

		// StreamerMode explicitly enabled: active regardless of screen sharing.
		cfg.set_enabled(PowerModuleId::StreamerModeOnStream, false);
		cfg.set_enabled(PowerModuleId::StreamerMode, true);
		crate::power_modules::publish(&ctx, &std::sync::Arc::new(cfg));
		assert!(streamer_mode_active(&ctx, false));
		assert!(streamer_mode_active(&ctx, true));

		// Invite masking hides raw codes while keeping the discord.gg prefix recognizable.
		assert_eq!(mask_invite_code("secret123"), "••••••••");
		assert_eq!(
			mask_invite_link("https://discord.gg/secret123"),
			"https://discord.gg/••••••••"
		);
		assert!(!mask_invite_link("https://discord.gg/secret123").contains("secret123"));
		assert_eq!(mask_sensitive_hint("alice@example.com"), "••••••••");
	}
}
