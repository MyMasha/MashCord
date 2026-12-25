//! Browser TLS/HTTP2 handshake and WebSocket dialing for the advertised identity.
//! Gated so offline consumers such as the fuzz targets do not build BoringSSL.

/// Chromium profile paired with the Discord Web Chrome 131 user agent baseline.
/// `wreq-util` `v132+` profiles enable `alps_use_new_codepoint(true)` on HTTP/2, which
/// Cloudflare on `discord.com` rejects with 403 / code 40333; `Chrome131` keeps HTTP/2
/// with the accepted `alps_use_new_codepoint(false)` handshake.
fn profile() -> (wreq_util::Profile, wreq_util::Platform) {
	use wreq_util::{Platform, Profile};
	let platform = match std::env::consts::OS {
		"macos" => Platform::MacOS,
		"windows" => Platform::Windows,
		_ => Platform::Linux,
	};
	let profile = Profile::Chrome131;
	(profile, platform)
}

/// TLS and HTTP/2 handshake of [`super::browser`], so every transport agrees with
/// [`super::user_agent`]. Every Discord connection must take its handshake from here.
pub fn emulation() -> wreq_util::Emulation {
	let (profile, platform) = profile();
	wreq_util::Emulation::builder()
		.profile(profile)
		.platform(platform)
		// Its headers describe a page navigation; each transport sends its own.
		.headers(false)
		.build()
}

/// Domains the official web client reaches with the page's own handshake.
const DISCORD_DOMAINS: [&str; 5] = [
	"discord.com",
	"discord.gg",
	"discord.media",
	"discordapp.com",
	"discordapp.net",
];

fn discord_host(host: &str) -> bool {
	DISCORD_DOMAINS.iter().any(|domain| {
		host.strip_suffix(domain)
			.is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
	})
}

/// Gives a request bound for a Discord host, such as the CDN, the browser handshake and user
/// agent. Requests to other hosts keep the client's own identity.
pub fn discord_request(request: wreq::RequestBuilder, url: &str) -> wreq::RequestBuilder {
	let discord = url
		.parse::<wreq::Uri>()
		.ok()
		.and_then(|uri| uri.host().map(discord_host))
		.unwrap_or(false);
	if !discord {
		return request;
	}
	request
		.emulation(emulation())
		.header(wreq::header::USER_AGENT, super::user_agent())
}

/// Header names, in order, as Chromium writes a same-origin `fetch()` request.
const REST_HEADER_ORDER: [&str; 28] = [
	"Host",
	"Content-Length",
	"Sec-Ch-Ua-Platform",
	"Authorization",
	"User-Agent",
	"Sec-Ch-Ua",
	"Sec-Ch-Ua-Mobile",
	"X-Audit-Log-Reason",
	"X-Captcha-Key",
	"X-Captcha-Rqtoken",
	"X-Captcha-Session-Id",
	"X-Context-Properties",
	"X-Debug-Options",
	"X-Discord-Locale",
	"X-Discord-Timezone",
	"X-Installation-ID",
	"X-Super-Properties",
	"Content-Type",
	"Accept",
	"Origin",
	"Sec-Fetch-Site",
	"Sec-Fetch-Mode",
	"Sec-Fetch-Dest",
	"Referer",
	"Accept-Encoding",
	"Accept-Language",
	"Cookie",
	"Priority",
];

/// Deterministic Chromium REST header ordering and HTTP/1.1 casing for `wreq::ClientBuilder`.
pub fn rest_header_order() -> wreq::header::OrigHeaderMap {
	let mut order = wreq::header::OrigHeaderMap::new();
	for name in REST_HEADER_ORDER {
		order.insert(name);
	}
	order
}

/// Header names, in order, as a browser writes its HTTP/1.1 WebSocket upgrade. Cloudflare
/// answers the Gateway upgrade with 403 when `Origin` arrives lowercased, as hyper sends it.
const WEBSOCKET_HEADER_ORDER: [&str; 12] = [
	"Host",
	"Connection",
	"Pragma",
	"Cache-Control",
	"User-Agent",
	"Upgrade",
	"Origin",
	"Sec-WebSocket-Version",
	"Accept-Encoding",
	"Accept-Language",
	"Sec-WebSocket-Key",
	"Sec-WebSocket-Extensions",
];

/// Chrome 131 TLS options scoped to HTTP/1.1 WebSocket upgrades so ALPN and ALPS agree
/// instead of advertising `ALPN=http/1.1` alongside `ALPS=h2`.
fn websocket_emulation() -> wreq::Emulation {
	let mut emu = wreq::IntoEmulation::into_emulation(emulation());
	if let Some(tls) = emu.tls_options.as_mut() {
		tls.alpn_protocols = Some(std::borrow::Cow::Borrowed(&[
			wreq::tls::AlpnProtocol::HTTP1,
		]));
		tls.alps_protocols = None;
		tls.alps_use_new_codepoint = false;
	}
	emu.http2_options = None;
	emu
}

/// Opens a WebSocket from discord.com's page origin with the browser TLS handshake.
/// Proxies are not used, matching the previous direct Gateway and voice dialing.
pub async fn websocket(
	url: &str,
	config: tokio_tungstenite::tungstenite::protocol::WebSocketConfig,
) -> Result<tokio_tungstenite::WebSocketStream<wreq::Upgraded>, &'static str> {
	let mut casing = wreq::header::OrigHeaderMap::new();
	for name in WEBSOCKET_HEADER_ORDER {
		casing.insert(name);
	}
	let socket = wreq::Client::builder()
		.emulation(websocket_emulation())
		.http1_only()
		.no_proxy()
		.tcp_keepalive(std::time::Duration::from_secs(30))
		.redirect(wreq::redirect::Policy::none())
		.retry(wreq::retry::Policy::never())
		.build()
		.map_err(|_| "WebSocket client unavailable")?
		.websocket(url)
		.header(wreq::header::USER_AGENT, super::user_agent())
		.header(wreq::header::ORIGIN, "https://discord.com")
		.header(wreq::header::ACCEPT_LANGUAGE, super::accept_language())
		.header(wreq::header::CACHE_CONTROL, "no-cache")
		.header(wreq::header::PRAGMA, "no-cache")
		.orig_headers(casing)
		.send()
		.await
		.map_err(|_| "WebSocket connection failed")?
		.into_websocket()
		.await
		.map_err(|_| "WebSocket handshake rejected")?;
	// Hand the upgraded stream to the caller's tungstenite with its own frame limits.
	Ok(tokio_tungstenite::WebSocketStream::from_raw_socket(
		socket.into_inner(),
		tokio_tungstenite::tungstenite::protocol::Role::Client,
		Some(config),
	)
	.await)
}

#[cfg(test)]
mod tests {
	use super::*;
	/// Look-alike hosts must keep the plain identity; Discord's subdomains must not.
	#[test]
	fn only_discord_hosts_take_the_browser_identity() {
		for host in ["cdn.discordapp.com", "media.discordapp.net", "discord.com"] {
			assert!(discord_host(host), "{host}");
		}
		for host in [
			"evildiscord.com",
			"discord.com.example",
			"discordapp.net.evil",
			"tenor.com",
		] {
			assert!(!discord_host(host), "{host}");
		}
	}

	#[test]
	fn rest_header_order_keeps_chromium_fetch_sequence() {
		let order = rest_header_order();
		let names: Vec<&str> = order.iter().map(|(name, _)| name.as_str()).collect();
		let expected: Vec<String> = REST_HEADER_ORDER
			.iter()
			.map(|name| name.to_ascii_lowercase())
			.collect();
		assert_eq!(names, expected);
		assert!(names.contains(&"authorization"));
		assert!(names.contains(&"x-super-properties"));
		assert!(names.contains(&"x-installation-id"));
		assert!(names.contains(&"sec-fetch-site"));
		assert!(names.contains(&"priority"));
		assert!(names.contains(&"cookie"));
		let x_headers: Vec<&&str> = names.iter().filter(|n| n.starts_with("x-")).collect();
		assert!(
			x_headers.windows(2).all(|pair| pair[0] < pair[1]),
			"custom x-* headers must be sorted alphabetically: {x_headers:?}"
		);
		let cookie_idx = names.iter().position(|n| *n == "cookie").unwrap();
		let priority_idx = names.iter().position(|n| *n == "priority").unwrap();
		assert!(cookie_idx < priority_idx);
	}

	#[test]
	fn websocket_emulation_uses_http1_only_without_alps() {
		let emu = websocket_emulation();
		let tls = emu
			.tls_options
			.as_ref()
			.expect("Chrome 131 emulation must carry TLS options");
		assert_eq!(
			tls.alpn_protocols.as_deref(),
			Some(&[wreq::tls::AlpnProtocol::HTTP1][..])
		);
		assert!(tls.alps_protocols.is_none());
		assert!(!tls.alps_use_new_codepoint);
		assert!(emu.http2_options.is_none());
	}
}
