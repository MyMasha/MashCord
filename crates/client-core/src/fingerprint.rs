//! Client identity presented to Discord over REST and the Gateway.
//!
//! Observed (unofficial): Discord's web client sends a super-properties payload, a browser
//! user agent, locale and timezone on REST and the Gateway. How the service weighs any of
//! them is unverified; an earlier MashCord identity without them coincided with account
//! restrictions (spam flag, attachment limits), which is not proof of cause. Every transport
//! uses the Discord Web Chrome 131 identity matching `wreq-util`'s `Profile::Chrome131` TLS
//! and HTTP/2 stack. Embedded verification keeps its engine-specific identity. Locale and
//! timezone come from the operating system.

/// Chrome version advertised on Windows, where verification runs in Chromium WebView2.
const CHROME_MAJOR: &str = "149";
/// Safari version advertised on macOS and Linux, where verification runs in WebKit.
const SAFARI_VERSION: &str = "26.4";
/// Observed in the public `/app` bundle on 2026-12-24; see identity provenance in the
/// compatibility notes.
pub const CLIENT_BUILD_NUMBER: u64 = 700_817;
mod locale;
pub use locale::{accept_language, discord_locale, system_locale, timezone};
/// Full Chromium version paired with `wreq-util` `Profile::Chrome131` on every transport.
const WEB_CHROMIUM_VERSION: &str = "131.0.0.0";
const WEBKIT: bool = !cfg!(windows);

/// Discord's spelling of the host operating system.
pub fn os_name() -> &'static str {
	match std::env::consts::OS {
		"macos" => "Mac OS X",
		"windows" => "Windows",
		_ => "Linux",
	}
}

/// Platform token used inside the user agent string.
fn platform_token() -> &'static str {
	match std::env::consts::OS {
		"macos" => "Macintosh; Intel Mac OS X 10_15_7",
		"windows" => "Windows NT 10.0; Win64; x64",
		_ => "X11; Linux x86_64",
	}
}

/// Discord Web OS version token for `X-Super-Properties`, matching the host OS family.
fn os_version() -> &'static str {
	match std::env::consts::OS {
		"windows" => "10",
		"macos" => "10.15.7",
		_ => "",
	}
}

/// Browser name used in Discord Web super-properties.
pub fn browser() -> &'static str {
	"Chrome"
}

/// Chromium version paired with [`browser`].
pub fn browser_version() -> String {
	WEB_CHROMIUM_VERSION.to_owned()
}

/// Discord Web Chrome 131 transport identity matching `Profile::Chrome131`.
pub fn user_agent() -> String {
	format!(
		"Mozilla/5.0 ({}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{WEB_CHROMIUM_VERSION} Safari/537.36",
		platform_token()
	)
}

/// Identity for the actual embedded verification engine, independent of REST.
pub fn verification_user_agent() -> String {
	if WEBKIT {
		format!(
			"Mozilla/5.0 ({}) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/{SAFARI_VERSION} Safari/605.1.15",
			platform_token()
		)
	} else {
		format!(
			"Mozilla/5.0 ({}) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/{CHROME_MAJOR}.0.0.0 Safari/537.36",
			platform_token()
		)
	}
}

#[cfg(feature = "transport")]
mod transport;
#[cfg(feature = "transport")]
pub use transport::{discord_request, emulation, rest_header_order, websocket};

/// Chromium client hints matching `wreq-util` `Profile::Chrome131`.
pub fn client_hints() -> Option<[(&'static str, String); 3]> {
	let platform = match std::env::consts::OS {
		"macos" => "macOS",
		"windows" => "Windows",
		_ => "Linux",
	};
	Some([
		(
			"sec-ch-ua",
			r#""Google Chrome";v="131", "Chromium";v="131", "Not_A Brand";v="24""#.to_owned(),
		),
		("sec-ch-ua-mobile", "?0".to_owned()),
		("sec-ch-ua-platform", format!("\"{platform}\"")),
	])
}

/// Encodings supported by the Chrome 131 transport.
pub fn accept_encoding() -> &'static str {
	"gzip, deflate, br, zstd"
}

/// Generates an RFC 9562 UUIDv4 using stdlib OS-seeded hashing without extra crate dependencies.
fn uuid_v4(salt: u64) -> String {
	use std::collections::hash_map::RandomState;
	use std::hash::{BuildHasher, Hasher};
	let mut bytes = [0u8; 16];
	let nanos = std::time::SystemTime::now()
		.duration_since(std::time::UNIX_EPOCH)
		.map_or(0u128, |d| d.as_nanos());
	let pid = u64::from(std::process::id());
	for (idx, chunk) in bytes.chunks_exact_mut(8).enumerate() {
		let mut hasher = RandomState::new().build_hasher();
		hasher.write_u64(pid);
		hasher.write_u128(nanos);
		hasher.write_u64(salt);
		hasher.write_usize(idx);
		chunk.copy_from_slice(&hasher.finish().to_le_bytes());
	}
	bytes[6] = (bytes[6] & 0x0f) | 0x40;
	bytes[8] = (bytes[8] & 0x3f) | 0x80;
	format!(
		"{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
		bytes[0],
		bytes[1],
		bytes[2],
		bytes[3],
		bytes[4],
		bytes[5],
		bytes[6],
		bytes[7],
		bytes[8],
		bytes[9],
		bytes[10],
		bytes[11],
		bytes[12],
		bytes[13],
		bytes[14],
		bytes[15]
	)
}

/// Stable per-process UUIDv4 for Discord Web `client_launch_id`.
fn client_launch_id() -> &'static str {
	static LAUNCH_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
	LAUNCH_ID.get_or_init(|| uuid_v4(1))
}

/// Stable per-process UUIDv4 for Discord Web `client_heartbeat_session_id`.
fn client_heartbeat_session_id() -> &'static str {
	static HEARTBEAT_SESSION_ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
	HEARTBEAT_SESSION_ID.get_or_init(|| uuid_v4(2))
}

/// Gateway `identify.d.properties` and the decoded `X-Super-Properties` payload.
pub fn properties() -> String {
	// Hand-built JSON keeps this crate free of a serde dependency; every value is a fixed
	// literal, a validated ASCII string (see `locale`), an integer, or a lowercase UUIDv4,
	// so no escaping is required.
	format!(
		concat!(
			"{{\"os\":\"{os}\",\"browser\":\"{browser}\",\"device\":\"\",",
			"\"device_model_name\":\"\",",
			"\"system_locale\":\"{locale}\",\"has_client_mods\":false,",
			"\"browser_user_agent\":\"{ua}\",\"browser_version\":\"{version}\",",
			"\"os_version\":\"{os_version}\",\"referrer\":\"\",\"referring_domain\":\"\",",
			"\"referrer_current\":\"\",\"referring_domain_current\":\"\",",
			"\"release_channel\":\"stable\",\"client_build_number\":{build},",
			"\"client_event_source\":null,\"client_launch_id\":\"{launch_id}\",",
			"\"client_heartbeat_session_id\":\"{heartbeat_id}\",\"client_app_state\":\"focused\"}}"
		),
		os = os_name(),
		browser = browser(),
		locale = system_locale(),
		ua = user_agent(),
		version = browser_version(),
		os_version = os_version(),
		build = CLIENT_BUILD_NUMBER,
		launch_id = client_launch_id(),
		heartbeat_id = client_heartbeat_session_id(),
	)
}

/// The installation ID Discord issued this device, once known.
static INSTALLATION: std::sync::RwLock<Option<String>> = std::sync::RwLock::new(None);

/// Discord's installation ID for this device, sent as `X-Installation-ID` on REST and as
/// `installation_id` in the Gateway identify (unofficial, observed in SakuraCord's desktop
/// metadata). MashCord never makes one up; without one, both are left out.
pub fn installation_id() -> Option<String> {
	INSTALLATION.read().ok()?.clone()
}

/// Keeps `id` as this device's installation ID when it is a plausible header value.
pub fn set_installation_id(id: &str) -> bool {
	let valid = (1..=256).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_graphic());
	if valid && let Ok(mut slot) = INSTALLATION.write() {
		*slot = Some(id.to_owned());
	}
	valid
}

/// Forgets the cached installation ID (for example when clearing stale device cookies).
pub fn clear_installation_id() {
	if let Ok(mut slot) = INSTALLATION.write() {
		*slot = None;
	}
}

/// `X-Super-Properties` header value: standard base64 of [`properties`].
pub fn super_properties() -> String {
	base64(properties().as_bytes())
}

/// Where in the interface a message create started. Unofficial: the web client's request
/// helper sends its `context` option as `X-Context-Properties`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageContext {
	ChatInput,
	Forwarding,
}

/// `X-Context-Properties` header value: standard base64 of `{"location":"…"}`.
pub fn context_properties(context: MessageContext) -> String {
	let location = match context {
		MessageContext::ChatInput => "chat_input",
		MessageContext::Forwarding => "forwarding",
	};
	base64(format!("{{\"location\":\"{location}\"}}").as_bytes())
}

fn base64(input: &[u8]) -> String {
	const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
	let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
	for chunk in input.chunks(3) {
		let bytes = [
			chunk[0],
			*chunk.get(1).unwrap_or(&0),
			*chunk.get(2).unwrap_or(&0),
		];
		let word = u32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]);
		for i in 0..4 {
			if i <= chunk.len() {
				out.push(TABLE[((word >> (18 - 6 * i)) & 63) as usize] as char);
			} else {
				out.push('=');
			}
		}
	}
	out
}

/// Discord snowflake epoch in Unix milliseconds.
const DISCORD_EPOCH_MS: u128 = 1_420_070_400_000;

/// Snowflake-shaped message nonce like the official client's, unique per `sequence`.
pub fn nonce(unix_ms: u128, sequence: u64) -> String {
	let elapsed = unix_ms
		.saturating_sub(DISCORD_EPOCH_MS)
		.min(u64::MAX as u128) as u64;
	((elapsed << 22) | (sequence & 0x3F_FFFF)).to_string()
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn base64_padding() {
		{
			assert_eq!(base64(b""), "");
			assert_eq!(base64(b"f"), "Zg==");
			assert_eq!(base64(b"fo"), "Zm8=");
			assert_eq!(base64(b"foo"), "Zm9v");
			assert_eq!(base64(b"foobar"), "Zm9vYmFy");
		}
	}

	fn valid_uuid_v4(value: &str) -> bool {
		let bytes = value.as_bytes();
		bytes.len() == 36
			&& [8, 13, 18, 23].iter().all(|&i| bytes[i] == b'-')
			&& bytes[14] == b'4'
			&& matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
			&& bytes.iter().enumerate().all(|(i, &b)| {
				[8, 13, 18, 23].contains(&i) || b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
			})
	}

	#[test]
	fn web_chrome131_identity_and_properties_are_coherent() {
		let json = properties();
		let ua = user_agent();
		assert_eq!(browser(), "Chrome");
		assert_eq!(browser_version(), "131.0.0.0");
		assert!(ua.contains("Chrome/131.0.0.0 Safari/537.36"));
		assert!(!ua.contains("Electron/"));
		assert!(!ua.contains("discord/"));
		if cfg!(windows) {
			assert_eq!(
				ua,
				"Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
			);
			assert!(json.contains("\"os_version\":\"10\""));
		} else if cfg!(target_os = "macos") {
			assert_eq!(
				ua,
				"Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
			);
			assert!(json.contains("\"os_version\":\"10.15.7\""));
		} else {
			assert_eq!(
				ua,
				"Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36"
			);
			assert!(json.contains("\"os_version\":\"\""));
		}
		let hints = client_hints().unwrap();
		assert_eq!(hints[0].0, "sec-ch-ua");
		assert_eq!(
			hints[0].1,
			r#""Google Chrome";v="131", "Chromium";v="131", "Not_A Brand";v="24""#
		);
		for required in [
			"\"browser\":\"Chrome\"",
			"\"device\":\"\"",
			"\"device_model_name\":\"\"",
			"\"has_client_mods\":false",
			"\"browser_version\":\"131.0.0.0\"",
			"\"referrer\":\"\"",
			"\"referring_domain\":\"\"",
			"\"referrer_current\":\"\"",
			"\"referring_domain_current\":\"\"",
			"\"release_channel\":\"stable\"",
			"\"client_event_source\":null",
			"\"client_app_state\":\"focused\"",
		] {
			assert!(json.contains(required), "missing field {required}");
		}
		for desktop_only in [
			"\"client_version\":",
			"\"os_arch\":",
			"\"app_arch\":",
			"\"os_sdk_version\":",
			"\"native_build_number\":",
			"\"launch_signature\":",
		] {
			assert!(
				!json.contains(desktop_only),
				"unexpected desktop field {desktop_only}"
			);
		}
		let launch_id = client_launch_id();
		let heartbeat_id = client_heartbeat_session_id();
		assert!(valid_uuid_v4(launch_id), "invalid launch_id: {launch_id}");
		assert!(
			valid_uuid_v4(heartbeat_id),
			"invalid heartbeat_id: {heartbeat_id}"
		);
		assert_ne!(launch_id, heartbeat_id);
		assert_eq!(launch_id, client_launch_id());
		assert_eq!(heartbeat_id, client_heartbeat_session_id());
		assert!(json.contains(&format!("\"client_launch_id\":\"{launch_id}\"")));
		assert!(json.contains(&format!(
			"\"client_heartbeat_session_id\":\"{heartbeat_id}\""
		)));
		assert!(set_installation_id("synthetic-install-id"));
		assert_eq!(installation_id().as_deref(), Some("synthetic-install-id"));
		clear_installation_id();
		assert_eq!(installation_id(), None);
		assert!(json.contains(&format!("\"client_build_number\":{CLIENT_BUILD_NUMBER}")));
		assert_eq!(CLIENT_BUILD_NUMBER, 700_817);
	}
}
