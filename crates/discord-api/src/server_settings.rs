use crate::{DiscordApi, Failure};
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
	pub(super) async fn server_settings(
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
					} else if failure == Failure::Capacity {
						Failure::Ambiguous
					} else {
						failure
					}
				})?;
			written = true;
			wire::confirm_guild(&bytes, guild).map_err(|_| Failure::Ambiguous)?;
		}
		let saved = self.load_server_settings(guild).await.map_err(|failure| {
			if crate::ends_optional_session(failure) {
				failure
			} else {
				Failure::Ambiguous
			}
		})?;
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
	// Feature order is not meaningful; Edit::apply normalizes just the activity pair.
	expected.features.clone_from(&saved.features);
	icon_matches && expected == *saved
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
}
