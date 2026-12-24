use crate::{DiscordApi, Failure, reconcile_failure, write_failure};
use client_core::server_settings::Event;
use discord_protocol::server_settings::{self as wire, MAX_SETTINGS_WIRE};
use model::{
	Id, Patch,
	server_settings::{Edit, Settings},
};
use wreq::Method;

impl DiscordApi {
	async fn load_server_settings(&self, guild: Id) -> Result<Box<Settings>, Failure> {
		if guild.0 == 0 {
			return Err(Failure::Protocol);
		}
		let metadata = self
			.request_limited(
				Method::GET,
				&format!("/guilds/{guild}?with_counts=true"),
				None,
				MAX_SETTINGS_WIRE,
			)
			.await?;
		let profile = self
			.request_limited(
				Method::GET,
				&format!("/guilds/{guild}/profile"),
				None,
				MAX_SETTINGS_WIRE,
			)
			.await?;
		wire::decode_settings(guild, &metadata, &profile)
			.map(Box::new)
			.map_err(|_| Failure::ProtocolAt("Server settings response was unsupported"))
	}
	pub(crate) async fn server_settings(
		&self,
		guild: Id,
		request: u64,
		edit: Option<Box<Edit>>,
	) -> Event {
		let writing = edit.is_some();
		let mut result = self.update_server_settings(guild, edit.as_deref()).await;
		let refreshed = if writing
			&& result
				.as_ref()
				.is_err_and(|failure| !failure.ends_session())
		{
			match self.load_server_settings(guild).await {
				Ok(snapshot) => Some(snapshot),
				Err(failure) if crate::ends_optional_session(failure) => {
					result = Err(failure);
					None
				}
				Err(_) => None,
			}
		} else {
			None
		};
		Event {
			guild,
			request,
			result,
			refreshed,
		}
	}
	async fn update_server_settings(
		&self,
		guild: Id,
		edit: Option<&Edit>,
	) -> Result<Box<Settings>, Failure> {
		if edit.is_some_and(|edit| !edit.valid() || edit.is_empty()) {
			return Err(Failure::Protocol);
		}
		let latest = self.load_server_settings(guild).await?;
		let Some(edit) = edit else {
			return Ok(latest);
		};
		let (profile, metadata) =
			wire::encode_edit(edit, &latest).map_err(|_| Failure::Protocol)?;
		let mut written = false;
		let mut owner_confirmed = false;
		for (suffix, body) in [("/profile", profile), ("", metadata)] {
			if body.as_object().is_some_and(|object| object.is_empty()) {
				continue;
			}
			// The two routes are not transactional. A later failure must preserve the draft
			// and refetch both resources, never resend the already completed write.
			let bytes = self
				.request_limited(
					Method::PATCH,
					&format!("/guilds/{guild}{suffix}"),
					Some(body),
					MAX_SETTINGS_WIRE,
				)
				.await
				.map_err(|failure| {
					if crate::ends_optional_session(failure) {
						failure
					} else if written {
						Failure::ProtocolAt(
							"Some settings may have saved; review the refreshed server before retrying",
						)
					} else {
						write_failure(failure)
					}
				})?;
			written = true;
			if suffix.is_empty()
				&& let Some(new_owner) = edit.owner_id
			{
				wire::confirm_guild_owner(&bytes, guild, new_owner)
					.map_err(|_| Failure::Ambiguous)?;
				owner_confirmed = true;
			} else {
				wire::confirm_guild(&bytes, guild).map_err(|_| Failure::Ambiguous)?;
			}
		}
		if let Some(level) = edit.mfa_level {
			let bytes = self
				.request_limited(
					Method::POST,
					&format!("/guilds/{guild}/mfa"),
					Some(serde_json::json!({"level": level})),
					4096,
				)
				.await
				.map_err(|failure| {
					if crate::ends_optional_session(failure) {
						failure
					} else if written {
						Failure::ProtocolAt(
							"Some settings may have saved; review the refreshed server before retrying",
						)
					} else {
						write_failure(failure)
					}
				})?;
			if wire::decode_mfa_level(&bytes).map_err(|_| Failure::Ambiguous)? != level {
				return Err(Failure::Ambiguous);
			}
		}
		let saved = match self.load_server_settings(guild).await {
			Ok(saved) => saved,
			Err(Failure::Forbidden) if owner_confirmed => {
				// Ownership transfer may immediately revoke MANAGE_GUILD on the former owner.
				let mut updated = latest;
				edit.apply(&mut updated);
				return Ok(updated);
			}
			Err(failure) => return Err(reconcile_failure(failure)),
		};
		if !matches_edit(edit, &saved) {
			return Err(Failure::ProtocolAt(
				"Server settings changed while saving; review the refreshed values",
			));
		}
		Ok(saved)
	}
}
fn matches_edit(edit: &Edit, saved: &Settings) -> bool {
	let mut expected = saved.clone();
	edit.apply(&mut expected);
	let icon_matches = match &edit.icon {
		Patch::Absent => true,
		Patch::Null => saved.icon.is_none(),
		Patch::Value(_) => saved.icon.is_some(),
	};
	let banner_matches = match &edit.banner {
		Patch::Absent => true,
		Patch::Null => saved.banner.is_none(),
		Patch::Value(_) => saved.banner.is_some(),
	};
	let splash_matches = match &edit.splash {
		Patch::Absent => true,
		Patch::Null => saved.splash.is_none(),
		Patch::Value(_) => saved.splash.is_some(),
	};
	// Feature order is not meaningful; Edit::apply normalizes just the activity pair.
	expected.features.clone_from(&saved.features);
	icon_matches && banner_matches && splash_matches && expected == *saved
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::SessionSecret;
	use serde_json::json;
	use std::{sync::Arc, time::Duration};
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::TcpListener,
	};

	#[tokio::test]
	async fn oversized_settings_write_returns_ambiguous_and_refreshes() {
		tokio::time::timeout(Duration::from_secs(5), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let mut api = DiscordApi::new(Arc::new(
				SessionSecret::from_owner_input("SYNTHETIC_SETTINGS_TOKEN".into()).unwrap(),
			))
			.unwrap();
			api.base = format!("http://{}", listener.local_addr().unwrap());
			let guild = json!({
				"id": "2",
				"name": "Original",
				"description": null,
				"icon": null,
				"default_message_notifications": 0,
				"verification_level": 0,
				"explicit_content_filter": 0,
				"system_channel_id": null,
				"system_channel_flags": 0,
				"afk_channel_id": null,
				"afk_timeout": 300,
				"features": []
			})
			.to_string();
			let profile = json!({"id":"2","name":"Original","description":null,"icon_hash":null,"tag":null,"traits":[],"brand_color_primary":null,"visibility":1,"game_application_ids":[]}).to_string();
			let server = tokio::spawn(async move {
				for (method, path, oversized, body) in [
					("GET", "/guilds/2?with_counts=true", false, guild.clone()),
					("GET", "/guilds/2/profile", false, profile.clone()),
					("PATCH", "/guilds/2/profile", true, String::new()),
					("GET", "/guilds/2?with_counts=true", false, guild),
					("GET", "/guilds/2/profile", false, profile),
				] {
					let (mut stream, _) = listener.accept().await.unwrap();
					let mut bytes = Vec::new();
					let header_end = loop {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
						if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&bytes[..header_end]).unwrap();
					assert!(
						headers.starts_with(&format!("{method} {path} HTTP/1.1\r\n")),
						"{headers}"
					);
					let length = headers
						.lines()
						.find_map(|line| {
							let (name, value) = line.split_once(':')?;
							name.eq_ignore_ascii_case("content-length")
								.then(|| value.trim().parse::<usize>().unwrap())
						})
						.unwrap_or(0);
					while bytes.len() < header_end + length {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
					}
					let response = if oversized {
						format!(
							"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
							MAX_SETTINGS_WIRE + 1
						)
					} else {
						format!(
							"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
							body.len()
						)
					};
					stream.write_all(response.as_bytes()).await.unwrap();
				}
			});
			let edit = Edit {
				name: Some("Updated".into()),
				..Default::default()
			};
			let event = api.server_settings(Id(2), 9, Some(Box::new(edit))).await;
			server.await.unwrap();
			assert_eq!(event.result.err(), Some(Failure::Ambiguous));
			assert!(event.refreshed.is_some());
			assert!(!api.stopped());
		})
		.await
		.unwrap();
	}

	#[tokio::test]
	async fn wave3a_banner_splash_locale_boost_bar_mfa_and_owner_transfer() {
		tokio::time::timeout(Duration::from_secs(5), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let mut api = DiscordApi::new(Arc::new(
				SessionSecret::from_owner_input("SYNTHETIC_SETTINGS_TOKEN".into()).unwrap(),
			))
			.unwrap();
			api.base = format!("http://{}", listener.local_addr().unwrap());

			let base_guild = json!({
				"id": "2",
				"name": "Guild",
				"owner_id": "10",
				"description": null,
				"icon": null,
				"banner": null,
				"splash": null,
				"preferred_locale": "en-US",
				"premium_progress_bar_enabled": false,
				"mfa_level": 0,
				"premium_tier": 2,
				"premium_subscription_count": 7,
				"default_message_notifications": 0,
				"verification_level": 0,
				"explicit_content_filter": 0,
				"system_channel_id": null,
				"system_channel_flags": 0,
				"afk_channel_id": null,
				"afk_timeout": 300,
				"features": []
			});
			let mut updated_guild = base_guild.clone();
			updated_guild["banner"] = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into();
			updated_guild["splash"] = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".into();
			updated_guild["preferred_locale"] = "fr".into();
			updated_guild["premium_progress_bar_enabled"] = true.into();
			updated_guild["mfa_level"] = 1.into();
			let profile = json!({"id":"2","name":"Guild","description":null,"icon_hash":null,"tag":null,"traits":[],"brand_color_primary":null,"visibility":1,"game_application_ids":[]});

			// 1x1 PNG minimal base64 URI accepted by valid_banner_uri + banner_data_uri.
			let png_uri = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNk+A8AAQUBAScY42YAAAAASUVORK5CYII=";
			let png_uri_expected = png_uri.to_owned();
			let server = tokio::spawn(async move {
				let read_req = async |listener: &TcpListener| {
					let (mut stream, _) = listener.accept().await.unwrap();
					let mut bytes = Vec::new();
					let end = loop {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
						if let Some(end) = bytes.windows(4).position(|p| p == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&bytes[..end]).unwrap().to_owned();
					let length = headers
						.lines()
						.find_map(|line| {
							let (name, value) = line.split_once(':')?;
							name.eq_ignore_ascii_case("content-length")
								.then(|| value.trim().parse::<usize>().unwrap())
						})
						.unwrap_or(0);
					while bytes.len() < end + length {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
					}
					let body = bytes[end..end + length].to_vec();
					(stream, headers, body)
				};
				let send_res = async |mut stream: tokio::net::TcpStream, status: u16, body: &str| {
					let resp = format!(
						"HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
						body.len()
					);
					stream.write_all(resp.as_bytes()).await.unwrap();
				};

				// Part A: banner + splash + preferred_locale + premium_progress_bar_enabled + mfa_level
				let (s, h, _) = read_req(&listener).await;
				assert!(h.starts_with("GET /guilds/2?with_counts=true HTTP/1.1"));
				send_res(s, 200, &base_guild.to_string()).await;
				let (s, h, _) = read_req(&listener).await;
				assert!(h.starts_with("GET /guilds/2/profile HTTP/1.1"));
				send_res(s, 200, &profile.to_string()).await;

				let (s, h, b) = read_req(&listener).await;
				assert!(h.starts_with("PATCH /guilds/2 HTTP/1.1"));
				let patch_val: serde_json::Value = serde_json::from_slice(&b).unwrap();
				assert_eq!(patch_val["banner"], png_uri_expected);
				assert_eq!(patch_val["splash"], png_uri_expected);
				assert_eq!(patch_val["preferred_locale"], "fr");
				assert_eq!(patch_val["premium_progress_bar_enabled"], true);
				send_res(s, 200, &updated_guild.to_string()).await;

				let (s, h, b) = read_req(&listener).await;
				assert!(h.starts_with("POST /guilds/2/mfa HTTP/1.1"));
				assert_eq!(
					serde_json::from_slice::<serde_json::Value>(&b).unwrap(),
					json!({"level": 1})
				);
				send_res(s, 200, r#"{"level":1}"#).await;

				let (s, h, _) = read_req(&listener).await;
				assert!(h.starts_with("GET /guilds/2?with_counts=true HTTP/1.1"));
				send_res(s, 200, &updated_guild.to_string()).await;
				let (s, h, _) = read_req(&listener).await;
				assert!(h.starts_with("GET /guilds/2/profile HTTP/1.1"));
				send_res(s, 200, &profile.to_string()).await;

				// Part B: Owner transfer PATCH /guilds/2 {"owner_id":"99"} -> post-reload 403 succeeds cleanly!
				let (s, h, _) = read_req(&listener).await;
				assert!(h.starts_with("GET /guilds/2?with_counts=true HTTP/1.1"));
				send_res(s, 200, &updated_guild.to_string()).await;
				let (s, h, _) = read_req(&listener).await;
				assert!(h.starts_with("GET /guilds/2/profile HTTP/1.1"));
				send_res(s, 200, &profile.to_string()).await;

				let (s, h, b) = read_req(&listener).await;
				assert!(h.starts_with("PATCH /guilds/2 HTTP/1.1"));
				assert_eq!(
					serde_json::from_slice::<serde_json::Value>(&b).unwrap(),
					json!({"owner_id": "99"})
				);
				let mut transferred = updated_guild.clone();
				transferred["owner_id"] = "99".into();
				send_res(s, 200, &transferred.to_string()).await;

				// Reload returns 403 because former owner lost MANAGE_GUILD.
				let (s, h, _) = read_req(&listener).await;
				assert!(h.starts_with("GET /guilds/2?with_counts=true HTTP/1.1"));
				send_res(s, 403, r#"{"message":"Missing Permissions"}"#).await;
			});

			let edit = Edit {
				banner: Patch::Value(png_uri.into()),
				splash: Patch::Value(png_uri.into()),
				preferred_locale: Some("fr".into()),
				premium_progress_bar_enabled: Some(true),
				mfa_level: Some(1),
				..Default::default()
			};
			let event = api.server_settings(Id(2), 1, Some(Box::new(edit))).await;
			let saved = event.result.expect("settings save should succeed");
			assert_eq!(saved.banner.as_deref(), Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"));
			assert_eq!(saved.splash.as_deref(), Some("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"));
			assert_eq!(saved.preferred_locale, "fr");
			assert!(saved.premium_progress_bar_enabled);
			assert_eq!(saved.mfa_level, 1);

			let transfer = Edit {
				owner_id: Some(Id(99)),
				..Default::default()
			};
			let event = api
				.server_settings(Id(2), 2, Some(Box::new(transfer)))
				.await;
			let transferred = event.result.expect("owner transfer with 403 reload succeeds");
			assert_eq!(transferred.owner_id, Some(Id(99)));

			server.await.unwrap();
		})
		.await
		.unwrap();
	}
}
