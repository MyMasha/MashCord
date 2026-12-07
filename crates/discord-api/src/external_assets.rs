//! Turn the image URLs a Rich Presence client supplies into Discord media-proxy paths.
//! MashCord never fetches the URL itself; Discord returns the proxy path presences may carry.
use crate::{DiscordApi, Failure};
use discord_protocol::rpc::MAX_ASSET_KEY;
use model::Id;
use serde::Deserialize;
use wreq::Method;

/// Two images per activity, each a bounded proxy path.
const MAX_RESPONSE: usize = 8 * 1024;
pub const MAX_EXTERNAL_URL: usize = 1024;

#[derive(Deserialize)]
struct Resolved {
	external_asset_path: String,
}

fn is_public_ipv4(ip: std::net::Ipv4Addr) -> bool {
	let [a, b, c, _] = ip.octets();
	!(a == 0
		|| ip.is_private()
		|| ip.is_loopback()
		|| ip.is_link_local()
		|| ip.is_broadcast()
		|| ip.is_multicast()
		|| ip.is_documentation()
		|| (a == 100 && (b & 0xc0) == 64)
		|| (a == 192 && b == 0 && c == 0)
		|| (a == 192 && b == 88 && c == 99)
		|| (a == 198 && (b == 18 || b == 19))
		|| a >= 240)
}

fn is_public_ipv6(ip: std::net::Ipv6Addr) -> bool {
	if let Some(v4) = ip.to_ipv4_mapped() {
		return is_public_ipv4(v4);
	}
	let s = ip.segments();
	!(ip.is_loopback()
		|| ip.is_unspecified()
		|| ip.is_multicast()
		|| (s[0] & 0xfe00) == 0xfc00
		|| (s[0] & 0xffc0) == 0xfe80
		|| (s[0] & 0xffc0) == 0xfec0
		|| matches!(s, [0, 0, 0, 0, 0, 0, ..])
		|| matches!(s, [0, 0, 0, 0, 0xffff, 0, ..])
		|| matches!(
			s,
			[0x0064, 0xff9b, 0, 0, 0, 0, ..] | [0x0064, 0xff9b, 1, ..]
		) || matches!(s, [0x0100, 0, 0, 0, ..])
		|| matches!(s, [0x2001, 0x0000 | 0x0db8, ..])
		|| matches!(s, [0x2001, 0x0002, 0x0000, ..])
		|| (s[0] == 0x3fff && s[1] < 0x1000)
		|| s[0] == 0x2002)
}

fn is_public_domain(domain: &str) -> bool {
	let host = domain.strip_suffix('.').unwrap_or(domain);
	if host.is_empty()
		|| !host.contains('.')
		|| host.split('.').any(str::is_empty)
		|| host.parse::<std::net::Ipv4Addr>().is_ok()
	{
		return false;
	}
	let lower = host.to_ascii_lowercase();
	!(lower == "localhost"
		|| lower.ends_with(".localhost")
		|| lower.ends_with(".local")
		|| lower.ends_with(".internal")
		|| lower == "home.arpa"
		|| lower.ends_with(".home.arpa"))
}

fn is_public_host(host: url::Host<&str>) -> bool {
	match host {
		url::Host::Ipv4(ip) => is_public_ipv4(ip),
		url::Host::Ipv6(ip) => is_public_ipv6(ip),
		url::Host::Domain(domain) => is_public_domain(domain),
	}
}

/// An external image must be an ordinary absolute HTTPS URL, never a local or credentialed one.
pub fn external_image_url(value: &str) -> Option<&str> {
	let rest = value.strip_prefix("https://")?;
	if rest.is_empty()
		|| value.len() > MAX_EXTERNAL_URL
		|| value
			.chars()
			.any(|c| c.is_control() || c.is_whitespace() || c == '\\')
		|| rest.contains('@')
		|| rest.starts_with('/')
	{
		return None;
	}
	let url = url::Url::parse(value).ok()?;
	(url.scheme() == "https"
		&& url.host().is_some_and(is_public_host)
		&& url.username().is_empty()
		&& url.password().is_none())
	.then_some(value)
}

impl DiscordApi {
	/// Resolves in request order; a shorter reply is an error rather than a silent mismatch.
	pub async fn external_assets(
		&self,
		application: Id,
		urls: &[String],
	) -> Result<Vec<String>, Failure> {
		if urls.is_empty() || urls.len() > 2 || application.0 == 0 {
			return Err(Failure::Protocol);
		}
		if urls.iter().any(|url| external_image_url(url).is_none()) {
			return Err(Failure::Protocol);
		}
		let bytes = self
			.request_limited(
				Method::POST,
				&format!("/applications/{application}/external-assets"),
				Some(serde_json::json!({ "urls": urls })),
				MAX_RESPONSE,
			)
			.await?;
		decode(&bytes, urls.len()).ok_or(Failure::ProtocolAt(
			"Discord could not prepare the game's artwork",
		))
	}
}

fn decode(bytes: &[u8], expected: usize) -> Option<Vec<String>> {
	let resolved: Vec<Resolved> = serde_json::from_slice(bytes).ok()?;
	(resolved.len() == expected).then_some(())?;
	resolved
		.into_iter()
		.map(|item| {
			let key = format!("mp:{}", item.external_asset_path);
			// The path is rendered as a media-proxy URL, so reuse the presence image checks.
			(key.len() <= MAX_ASSET_KEY
				&& model::ActivityImage::Proxy(item.external_asset_path).valid())
			.then_some(key)
		})
		.collect()
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn only_absolute_https_urls_resolve_into_bounded_proxy_paths() {
		assert!(external_image_url("https://example.com/art.png").is_some());
		for rejected in [
			"http://example.com/art.png",
			"https://",
			"https:///etc/passwd",
			"https://user:pass@example.com/a.png",
			"https://example.com/a b.png",
			"mp:external/hash/https/example.com/a.png",
			"map",
		] {
			assert!(external_image_url(rejected).is_none());
		}
		assert!(external_image_url(&format!("https://e.com/{}", "x".repeat(2048))).is_none());
		assert_eq!(
			decode(
				br#"[{"external_asset_path":"external/hash-01/https/example.com/art.png"}]"#,
				1
			),
			Some(vec!["mp:external/hash-01/https/example.com/art.png".into()])
		);
		assert!(decode(br#"[{"external_asset_path":"external/../secret"}]"#, 1).is_none());
		assert!(decode(br#"[{"external_asset_path":"a"}]"#, 2).is_none());
		assert!(decode(b"{}", 1).is_none());
	}

	#[test]
	fn external_image_url_rejects_localhost_loopback_and_private_hosts() {
		for rejected in [
			"https://localhost/a.png",
			"https://127.0.0.1/a.png",
			"https://[::1]/a.png",
			"https://[::ffff:127.0.0.1]/a.png",
			"https://169.254.169.254/a.png",
			"https://10.0.0.1/a.png",
			"https://192.168.1.1/a.png",
			"https://printer.local/a.png",
		] {
			assert!(
				external_image_url(rejected).is_none(),
				"local/private host must be rejected: {rejected}"
			);
		}
	}

	#[test]
	fn external_image_url_rejects_multi_trailing_dot_ipv4_and_empty_labels() {
		for rejected in [
			"https://127.0.0.1../a.png",
			"https://169.254.169.254../a.png",
			"https://10.0.0.1../a.png",
			"https://192.168.1.1../a.png",
			"https://example.com../a.png",
		] {
			assert!(
				external_image_url(rejected).is_none(),
				"multi-trailing-dot host must be rejected: {rejected}"
			);
		}
	}
}
