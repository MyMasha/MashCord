//! Explicit REST routing. Automatic reads environment proxies, not browser PAC scripts.
use serde::{Deserialize, Serialize};
use url::Url;
use wreq::{ClientBuilder, Proxy};

#[derive(Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
pub enum ApiProxy {
	Direct,
	Automatic,
	Url {
		url: String,
	},
	// Host-only credentials: never part of the plugin wire format or ordinary storage.
	#[serde(skip)]
	Authenticated {
		url: String,
		username: std::sync::Arc<zeroize::Zeroizing<String>>,
		password: std::sync::Arc<zeroize::Zeroizing<String>>,
	},
}

// Internally tagged unit variants ignore extra fields in serde; empty structs enforce the schema.
impl<'de> Deserialize<'de> for ApiProxy {
	fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
		#[derive(Deserialize)]
		#[serde(tag = "mode", rename_all = "snake_case", deny_unknown_fields)]
		enum Wire {
			Direct {},
			Automatic {},
			Url { url: String },
		}
		Ok(match Wire::deserialize(deserializer)? {
			Wire::Direct {} => Self::Direct,
			Wire::Automatic {} => Self::Automatic,
			Wire::Url { url } => Self::Url { url },
		})
	}
}

fn validate_url(value: &str) -> Result<(), &'static str> {
	if value.len() > 2048
		|| value.contains('@')
		|| value
			.bytes()
			.any(|b| b.is_ascii_whitespace() || b.is_ascii_control() || b == b'\\')
	{
		return Err("API proxy URL rejected");
	}
	// Check the raw suffix too: URL normalization could turn /a/.. into an allowed root.
	let (_, address) = value.split_once("://").ok_or("API proxy URL rejected")?;
	if let Some(suffix) = address.find(['/', '?', '#'])
		&& &address[suffix..] != "/"
	{
		return Err("Use an HTTP(S) proxy address without credentials, path, query or fragment");
	}
	let url = Url::parse(value).map_err(|_| "API proxy URL rejected")?;
	if !matches!(url.scheme(), "http" | "https")
		|| url.host_str().is_none()
		|| !url.username().is_empty()
		|| url.password().is_some()
		|| url.path() != "/"
		|| url.query().is_some()
		|| url.fragment().is_some()
	{
		return Err("Use an HTTP(S) proxy address without credentials, path, query or fragment");
	}
	Ok(())
}

impl ApiProxy {
	pub fn validate(&self) -> Result<(), &'static str> {
		match self {
			Self::Direct => Ok(()),
			Self::Url { url } => validate_url(url),
			Self::Authenticated {
				url,
				username,
				password,
			} => {
				validate_url(url)?;
				if username.is_empty()
					|| username.len() > 256
					|| password.len() > 1024
					|| username.contains(':')
					|| username
						.chars()
						.chain(password.chars())
						.any(char::is_control)
				{
					return Err("Proxy credentials rejected");
				}
				Ok(())
			}
			Self::Automatic => {
				// Reject credentials even in an unused lowercase override; never echo environment values.
				for name in [
					"HTTP_PROXY",
					"http_proxy",
					"HTTPS_PROXY",
					"https_proxy",
					"ALL_PROXY",
					"all_proxy",
				] {
					match std::env::var(name) {
						Ok(value) if !value.is_empty() => validate_url(&value)?,
						Err(std::env::VarError::NotUnicode(_)) => {
							return Err("API proxy environment setting rejected");
						}
						_ => {}
					}
				}
				Ok(())
			}
		}
	}

	/// Explicit proxies have no direct fallback. Automatic retains wreq's NO_PROXY handling.
	pub fn client_builder(&self, builder: ClientBuilder) -> Result<ClientBuilder, &'static str> {
		self.validate()?;
		Ok(match self {
			Self::Direct => builder.no_proxy(),
			Self::Automatic => builder,
			Self::Authenticated {
				url,
				username,
				password,
			} => builder.no_proxy().proxy(
				Proxy::all(url)
					.map_err(|_| "API proxy URL rejected")?
					.basic_auth(username.as_str(), password.as_str()),
			),
			Self::Url { url } => builder
				.no_proxy()
				.proxy(Proxy::all(url).map_err(|_| "API proxy URL rejected")?),
		})
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn accepts_only_bounded_credential_free_http_proxy_addresses() {
		for url in [
			"http://127.0.0.1:8080",
			"https://proxy.example/",
			"http://[::1]:8080/",
		] {
			assert!(ApiProxy::Url { url: url.into() }.validate().is_ok());
		}
		for url in [
			"",
			"socks5://proxy.example",
			"http://user:secret@proxy.example",
			"http://@proxy.example",
			"http://proxy.example/path",
			"http://proxy.example/a/..",
			"http://proxy.example/./",
			"http://proxy.example?token=secret",
			"http://proxy.example#fragment",
			"http://proxy.example\\evil",
			"http://proxy.example\n",
		] {
			assert!(ApiProxy::Url { url: url.into() }.validate().is_err());
		}
		assert!(
			ApiProxy::Url {
				url: format!("http://{}/", "x".repeat(2048))
			}
			.validate()
			.is_err()
		);
		let route: ApiProxy =
			serde_json::from_str(r#"{"mode":"url","url":"http://proxy.example:8080"}"#).unwrap();
		assert!(route.validate().is_ok());
		for value in [
			r#"{"mode":"direct","password":"secret"}"#,
			r#"{"mode":"automatic","url":"http://proxy.example"}"#,
			r#"{"mode":"url","url":"http://proxy.example","password":"secret"}"#,
		] {
			assert!(serde_json::from_str::<ApiProxy>(value).is_err());
		}
		assert!(matches!(
			serde_json::from_str::<ApiProxy>(r#"{"mode":"direct"}"#).unwrap(),
			ApiProxy::Direct
		));
		assert!(matches!(
			serde_json::from_str::<ApiProxy>(r#"{"mode":"automatic"}"#).unwrap(),
			ApiProxy::Automatic
		));
	}

	async fn headers(stream: &mut tokio::net::TcpStream) -> String {
		use tokio::io::AsyncReadExt;
		let mut bytes = Vec::new();
		while !bytes.ends_with(b"\r\n\r\n") {
			assert!(bytes.len() < 4096);
			bytes.push(stream.read_u8().await.unwrap());
		}
		String::from_utf8(bytes).unwrap()
	}

	fn api(receiver: tokio::sync::watch::Receiver<Option<ApiProxy>>) -> crate::DiscordApi {
		crate::DiscordApi::with_proxy(
			std::sync::Arc::new(
				crate::SessionSecret::from_owner_input("SYNTHETIC_PROXY_TOKEN".into()).unwrap(),
			),
			receiver,
		)
		.unwrap()
	}

	#[tokio::test]
	async fn waits_for_configuration_then_routes_future_requests_and_rejects_invalid_changes() {
		use std::time::Duration;
		use tokio::{io::AsyncWriteExt, net::TcpListener, sync::watch, time::timeout};
		let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let (route, receive) = watch::channel(None);
		let mut api = api(receive);
		api.base = "http://synthetic-api.invalid/api/v10".into();
		assert!(
			timeout(Duration::from_millis(25), api.rest_client())
				.await
				.is_err()
		);
		route.send_replace(Some(ApiProxy::Url {
			url: format!("http://{}", proxy.local_addr().unwrap()),
		}));
		let server = tokio::spawn(async move {
			let (mut stream, _) = proxy.accept().await.unwrap();
			let request = headers(&mut stream).await;
			assert!(
				request
					.starts_with("GET http://synthetic-api.invalid/api/v10/synthetic HTTP/1.1\r\n")
			);
			assert!(
				request
					.to_ascii_lowercase()
					.contains("authorization: synthetic_proxy_token\r\n")
			);
			stream
				.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
				.await
				.unwrap();
		});
		assert_eq!(
			api.request(wreq::Method::GET, "/synthetic", None)
				.await
				.unwrap(),
			b"{}"
		);
		server.await.unwrap();
		route.send_replace(Some(ApiProxy::Url {
			url: "http://user:secret@proxy.invalid".into(),
		}));
		assert!(api.rest_client().await.is_err());
		// Rejected settings cannot reuse the old connection; disabling restores direct routing.
		route.send_replace(Some(ApiProxy::Direct));
		let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
		api.base = format!("http://{}", origin.local_addr().unwrap());
		let server = tokio::spawn(async move {
			let (mut stream, _) = origin.accept().await.unwrap();
			assert!(
				headers(&mut stream)
					.await
					.starts_with("GET /synthetic HTTP/1.1\r\n")
			);
			stream
				.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
				.await
				.unwrap();
		});
		assert_eq!(
			api.request(wreq::Method::GET, "/synthetic", None)
				.await
				.unwrap(),
			b"{}"
		);
		server.await.unwrap();
	}

	#[tokio::test]
	async fn rejected_connect_does_not_expose_discord_token_or_fall_back_direct() {
		use std::time::Duration;
		use tokio::{io::AsyncWriteExt, net::TcpListener, sync::watch, time::timeout};
		let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let (_, receive) = watch::channel(Some(ApiProxy::Url {
			url: format!("http://{}", proxy.local_addr().unwrap()),
		}));
		let mut api = api(receive);
		api.base = format!("https://{}", origin.local_addr().unwrap());
		let server = tokio::spawn(async move {
			let (mut stream, _) = proxy.accept().await.unwrap();
			let request = headers(&mut stream).await;
			assert!(request.starts_with("CONNECT 127.0.0.1:"));
			assert!(!request.to_ascii_lowercase().contains("authorization:"));
			assert!(!request.contains("SYNTHETIC_PROXY_TOKEN"));
			stream
				.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
				.await
				.unwrap();
		});
		assert_eq!(
			timeout(
				Duration::from_secs(3),
				api.request(wreq::Method::GET, "/synthetic", None)
			)
			.await
			.unwrap(),
			Err(crate::Failure::Network)
		);
		server.await.unwrap();
		assert!(
			timeout(Duration::from_millis(50), origin.accept())
				.await
				.is_err()
		);
	}

	#[tokio::test]
	async fn authenticated_connect_sends_only_proxy_credentials_and_never_falls_back() {
		use std::time::Duration;
		use tokio::{io::AsyncWriteExt, net::TcpListener, sync::watch, time::timeout};
		let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let (_, receive) = watch::channel(Some(ApiProxy::Authenticated {
			url: format!("http://{}", proxy.local_addr().unwrap()),
			username: std::sync::Arc::new(zeroize::Zeroizing::new("owner".into())),
			password: std::sync::Arc::new(zeroize::Zeroizing::new("synthetic-password".into())),
		}));
		let mut api = api(receive);
		api.base = format!("https://{}", origin.local_addr().unwrap());
		let server = tokio::spawn(async move {
			let (mut stream, _) = proxy.accept().await.unwrap();
			let request = headers(&mut stream).await;
			assert!(request.starts_with("CONNECT 127.0.0.1:"));
			assert!(
				request
					.to_ascii_lowercase()
					.contains("proxy-authorization: basic b3duzxi6c3ludghldgljlxbhc3n3b3jk\r\n")
			);
			assert!(!request.to_ascii_lowercase().contains("\r\nauthorization:"));
			assert!(!request.contains("SYNTHETIC_PROXY_TOKEN"));
			stream
				.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
				.await
				.unwrap();
		});
		assert_eq!(
			timeout(
				Duration::from_secs(3),
				api.request(wreq::Method::GET, "/synthetic", None)
			)
			.await
			.unwrap(),
			Err(crate::Failure::Network)
		);
		server.await.unwrap();
		assert!(
			timeout(Duration::from_millis(50), origin.accept())
				.await
				.is_err()
		);
	}

	#[tokio::test]
	async fn ensure_installation_does_not_block_on_waiting_rest_client_and_stop_wakes_it() {
		use std::{sync::Arc, time::Duration};
		use tokio::{sync::watch, time::timeout};
		let (_route, receive) = watch::channel(None);
		let api = Arc::new(api(receive));
		let waiter = tokio::spawn({
			let api = api.clone();
			async move { api.rest_client().await }
		});
		// Let the waiter enter receiver.changed().await before probing ensure_installation().
		tokio::task::yield_now().await;
		timeout(Duration::from_millis(200), api.ensure_installation())
			.await
			.expect("ensure_installation blocked behind rest_client waiting for proxy config");
		api.stop_with(crate::Failure::Expired);
		let result = timeout(Duration::from_millis(200), waiter)
			.await
			.expect("stop_with did not wake rest_client waiting on None proxy")
			.unwrap();
		assert_eq!(result.err(), Some(crate::Failure::Expired));
	}
}
