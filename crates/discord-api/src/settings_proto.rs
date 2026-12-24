//! Fresh version-guarded reads and writes for Discord's `settings-proto/1` account preferences:
//! activity sharing, account presence, idle timeout, guild folders, and messaging permissions.
use crate::{DiscordApi, Extras, Failure};
use discord_protocol::{
	activity_sharing::{self, MAX_SETTINGS_RESPONSE, Settings},
	guild_folders,
	messaging_permissions::{self as messaging_wire, MAX_SETTINGS_RESPONSE as MAX_MESSAGING_WIRE},
};
use model::{
	guild_folders::Settings as GuildFolderSettings,
	messaging_permissions::{Change, Snapshot},
};
use wreq::Method;

impl DiscordApi {
	/// Sends one version-guarded `PATCH /users/@me/settings-proto/{proto}` write.
	pub(crate) async fn patch_settings_proto(
		&self,
		proto: u8,
		patch: String,
		required_data_version: u64,
		max_bytes: usize,
	) -> Result<Vec<u8>, Failure> {
		self.request_limited(
			Method::PATCH,
			&format!("/users/@me/settings-proto/{proto}"),
			Some(serde_json::json!({
				"settings": patch,
				"required_data_version": required_data_version,
			})),
			max_bytes,
		)
		.await
	}

	async fn read_activity_sharing(&self) -> Result<Settings, Failure> {
		self.read_settings(true).await
	}

	async fn read_settings(&self, advisory: bool) -> Result<Settings, Failure> {
		let bytes = self
			.request_with_content(
				Method::GET,
				"/users/@me/settings-proto/1",
				None,
				MAX_SETTINGS_RESPONSE,
				Extras {
					advisory,
					..Extras::default()
				},
			)
			.await?;
		activity_sharing::decode_response(&bytes).map_err(|_| {
			Failure::ProtocolAt("Discord activity sharing settings are unavailable or unsupported")
		})
	}

	pub async fn activity_sharing(&self) -> Result<bool, Failure> {
		self.read_activity_sharing()
			.await
			.map(|settings| settings.enabled)
	}

	/// Advisory read for background post-READY sync so a transient Cloudflare block does not
	/// terminate a healthy Gateway session.
	pub async fn activity_sharing_advisory(&self) -> Result<bool, Failure> {
		self.read_settings(true)
			.await
			.map(|settings| settings.enabled)
	}

	/// Explicit account preference update; never automatically called for a local preview.
	pub async fn set_activity_sharing(&self, enabled: bool) -> Result<bool, Failure> {
		let current = self.read_activity_sharing().await?;
		if current.enabled == enabled {
			return Ok(enabled);
		}
		let patch =
			activity_sharing::encode_patch(&current, enabled).map_err(|_| Failure::Protocol)?;
		let bytes = self
			.patch_settings_proto(1, patch, current.version, MAX_SETTINGS_RESPONSE)
			.await?;
		let saved = activity_sharing::decode_response(&bytes).map_err(|_| {
			Failure::ProtocolAt(
				"Discord activity sharing was not confirmed; refresh before retrying",
			)
		})?;
		if saved.enabled != enabled {
			return Err(Failure::ProtocolAt(
				"Discord activity sharing was not confirmed; refresh before retrying",
			));
		}
		Ok(saved.enabled)
	}

	pub async fn account_presence(&self) -> Result<model::OwnPresence, Failure> {
		self.account_status().await.map(|(presence, _)| presence)
	}

	/// Status plus the inactivity timeout (seconds) from one settings read.
	pub async fn account_status(&self) -> Result<(model::OwnPresence, Option<u32>), Failure> {
		status_from(self.read_settings(false).await?)
	}

	/// Advisory variant for background post-READY settings refreshes.
	pub async fn account_status_advisory(
		&self,
	) -> Result<(model::OwnPresence, Option<u32>), Failure> {
		status_from(self.read_settings(true).await?)
	}

	/// [`Self::account_status`] for the read before identify. Some accounts get HTTP 401 here
	/// (unverified why), so a rejection does not end the session before the Gateway answers;
	/// an invalid token still ends it through Gateway close 4004.
	pub async fn account_status_before_ready(
		&self,
	) -> Result<(model::OwnPresence, Option<u32>), Failure> {
		status_from(self.read_settings(true).await?)
	}

	/// Writes `voice_and_video.afk_timeout`, the account's Idle-after setting.
	pub async fn set_idle_timeout(&self, secs: u32) -> Result<(), Failure> {
		const UNCONFIRMED: Failure =
			Failure::ProtocolAt("Discord idle timeout was not confirmed; refresh before retrying");
		let current = self.read_activity_sharing().await?;
		if current.afk_timeout == Some(secs) {
			return Ok(());
		}
		let patch =
			activity_sharing::encode_afk_timeout(&current, secs).map_err(|_| Failure::Protocol)?;
		let bytes = self
			.patch_settings_proto(1, patch, current.version, MAX_SETTINGS_RESPONSE)
			.await?;
		match activity_sharing::decode_response(&bytes) {
			Ok(saved) if saved.afk_timeout == Some(secs) => Ok(()),
			_ => Err(UNCONFIRMED),
		}
	}

	/// Writes `localization.locale` (field 12.1) while preserving all unknown localization fields.
	pub async fn set_locale(&self, locale: &str) -> Result<(), Failure> {
		const UNCONFIRMED: Failure = Failure::ProtocolAt(
			"Discord display language was not confirmed; refresh before retrying",
		);
		if !model::user_settings::valid_locale_tag(locale) {
			return Err(Failure::Protocol);
		}
		let current = self.read_activity_sharing().await?;
		if current.locale.as_deref() == Some(locale) {
			return Ok(());
		}
		let patch =
			activity_sharing::encode_locale(&current, locale).map_err(|_| Failure::Protocol)?;
		let bytes = self
			.patch_settings_proto(1, patch, current.version, MAX_SETTINGS_RESPONSE)
			.await?;
		match activity_sharing::decode_response(&bytes) {
			Ok(saved) if saved.locale.as_deref() == Some(locale) => Ok(()),
			_ => Err(UNCONFIRMED),
		}
	}

	/// Writes the account status Discord restores on the next sign-in. Same value is not patched again.
	pub async fn set_account_presence(&self, presence: &model::OwnPresence) -> Result<(), Failure> {
		if !presence.valid() {
			return Err(Failure::Protocol);
		}
		let current = self.read_activity_sharing().await?;
		let existing =
			activity_sharing::account_presence(&current).map_err(|_| Failure::Protocol)?;
		if existing.status == presence.status
			&& existing.custom_status == presence.custom_status
			&& existing.emoji_id == presence.emoji_id
			&& existing.emoji_name == presence.emoji_name
			&& existing.expires_at_ms == presence.expires_at_ms
		{
			return Ok(());
		}
		let patch = activity_sharing::encode_account_presence(&current, presence)
			.map_err(|_| Failure::Protocol)?;
		let bytes = self
			.patch_settings_proto(1, patch, current.version, MAX_SETTINGS_RESPONSE)
			.await?;
		let saved = activity_sharing::decode_response(&bytes).map_err(|_| {
			Failure::ProtocolAt("Discord status was not confirmed; refresh before retrying")
		})?;
		let confirmed = activity_sharing::account_presence(&saved).map_err(|_| {
			Failure::ProtocolAt("Discord status was not confirmed; refresh before retrying")
		})?;
		if confirmed.status != presence.status
			|| confirmed.custom_status != presence.custom_status
			|| confirmed.emoji_id != presence.emoji_id
			|| confirmed.emoji_name != presence.emoji_name
		{
			return Err(Failure::ProtocolAt(
				"Discord status was not confirmed; refresh before retrying",
			));
		}
		Ok(())
	}

	async fn read_guild_folders(&self) -> Result<guild_folders::Decoded, Failure> {
		let bytes = self
			.request_with_content(
				Method::GET,
				"/users/@me/settings-proto/1",
				None,
				guild_folders::MAX_SETTINGS_RESPONSE,
				Extras {
					advisory: true,
					..Extras::default()
				},
			)
			.await?;
		guild_folders::decode_response(&bytes).map_err(|_| {
			Failure::ProtocolAt("Server folder settings are unavailable or unsupported")
		})
	}

	pub async fn guild_folders(&self) -> Result<GuildFolderSettings, Failure> {
		self.read_guild_folders()
			.await
			.map(|response| response.settings)
	}

	/// Saves only if Discord still has `base`'s folders. The data version also moves for
	/// status and every other account setting, so it only guards the read-to-write window.
	pub async fn save_guild_folders(
		&self,
		base: GuildFolderSettings,
		settings: GuildFolderSettings,
	) -> Result<GuildFolderSettings, Failure> {
		if !settings.valid() {
			return Err(Failure::Protocol);
		}
		let current = self.read_guild_folders().await?;
		if current.settings.folders != base.folders {
			return Err(Failure::ProtocolAt(
				"Server folders changed elsewhere; refresh folders and try again",
			));
		}
		let patch =
			guild_folders::encode_patch(&current, &settings).map_err(|_| Failure::Protocol)?;
		let bytes = self
			.patch_settings_proto(
				1,
				patch,
				current.settings.version,
				guild_folders::MAX_SETTINGS_RESPONSE,
			)
			.await?;
		let saved = guild_folders::decode_response(&bytes)
			.map_err(|_| {
				Failure::ProtocolAt(
					"Server folder save was not confirmed; refresh folders before retrying",
				)
			})?
			.settings;
		if saved.folders != settings.folders {
			return Err(Failure::ProtocolAt(
				"Server folder save was not confirmed; refresh folders before retrying",
			));
		}
		Ok(saved)
	}

	pub async fn account_messaging_permissions(
		&self,
		change: Option<Change>,
	) -> Result<Snapshot, Failure> {
		if change.as_ref().is_some_and(|v| !v.valid()) {
			return Err(Failure::Protocol);
		}
		let unavailable =
			Failure::ProtocolAt("Discord messaging permissions are unavailable or unsupported");
		let unconfirmed =
			Failure::ProtocolAt("Messaging permissions were not confirmed; reload before retrying");
		let bytes = self
			.request_with_content(
				Method::GET,
				"/users/@me/settings-proto/1",
				None,
				MAX_MESSAGING_WIRE,
				Extras {
					advisory: true,
					..Extras::default()
				},
			)
			.await?;
		let current = messaging_wire::decode_response(&bytes).map_err(|_| unavailable)?;
		let Some(change) = change else {
			return Ok(current.snapshot);
		};
		let mut wanted = current.snapshot.clone();
		change.apply(&mut wanted);
		if !wanted.valid() {
			return Err(Failure::Protocol);
		}
		if wanted == current.snapshot {
			return Ok(wanted);
		}
		let patch =
			messaging_wire::encode_patch(&current, &change).map_err(|_| Failure::Protocol)?;
		let bytes = self
			.patch_settings_proto(1, patch, current.version, MAX_MESSAGING_WIRE)
			.await?;
		let saved = messaging_wire::decode_response(&bytes).map_err(|_| unconfirmed)?;
		if saved.snapshot != wanted {
			return Err(unconfirmed);
		}
		Ok(saved.snapshot)
	}
}

fn status_from(settings: Settings) -> Result<(model::OwnPresence, Option<u32>), Failure> {
	let presence = activity_sharing::account_presence(&settings).map_err(|_| {
		Failure::ProtocolAt("Discord status settings are unavailable or unsupported")
	})?;
	Ok((presence, settings.afk_timeout))
}

#[cfg(test)]
mod tests {
	use super::*;
	use client_core::auth::SessionSecret;
	use std::{sync::Arc, time::Duration};
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::TcpListener,
	};

	#[tokio::test]
	async fn sharing_reads_fresh_preserves_status_and_never_retries_unconfirmed_writes() {
		tokio::time::timeout(Duration::from_secs(10), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let mut api = DiscordApi::new(Arc::new(
				SessionSecret::from_owner_input("SYNTHETIC_ACTIVITY_SETTINGS".into()).unwrap(),
			))
			.unwrap();
			api.base = format!("http://{}", listener.local_addr().unwrap());
			let disabled = r#"{"settings":"CgIYB1oLCgUKA2RuZBoCCAA="}"#;
			let enabled = r#"{"settings":"CgIYCFoLCgUKA2RuZBoCCAE="}"#;
			let server = tokio::spawn(async move {
				for (method, expected_patch, body) in [
					("GET", None, disabled),
					("GET", None, disabled),
					("PATCH", Some((7, "WgsKBQoDZG5kGgIIAQ==")), enabled),
					("GET", None, enabled),
					("GET", None, enabled),
					(
						"PATCH",
						Some((8, "WgsKBQoDZG5kGgIIAA==")),
						r#"{"settings":"CgIYCFoLCgUKA2RuZBoCCAE=","out_of_date":true}"#,
					),
					("GET", None, enabled),
					("PATCH", Some((8, "WgsKBQoDZG5kGgIIAA==")), enabled),
					("GET", None, enabled),
				] {
					let (mut socket, _) = listener.accept().await.unwrap();
					let mut request = Vec::new();
					let header_end = loop {
						let mut bytes = [0; 1024];
						let count = socket.read(&mut bytes).await.unwrap();
						assert!(count > 0);
						request.extend_from_slice(&bytes[..count]);
						assert!(request.len() < 4096);
						if let Some(end) = request.windows(4).position(|v| v == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&request[..header_end]).unwrap();
					assert!(headers.starts_with(&format!(
						"{method} /users/@me/settings-proto/1 HTTP/1.1\r\n"
					)));
					let length: usize = headers
						.lines()
						.find_map(|line| {
							line.to_ascii_lowercase()
								.strip_prefix("content-length: ")
								.and_then(|v| v.parse().ok())
						})
						.unwrap_or_default();
					assert!(length < 1024);
					while request.len() < header_end + length {
						let mut bytes = [0; 1024];
						let count = socket.read(&mut bytes).await.unwrap();
						assert!(count > 0);
						request.extend_from_slice(&bytes[..count]);
					}
					if let Some((version, patch)) = expected_patch {
						let sent: serde_json::Value =
							serde_json::from_slice(&request[header_end..header_end + length])
								.unwrap();
						assert_eq!(
							sent,
							serde_json::json!({"settings":patch,"required_data_version":version})
						);
					}
					socket
						.write_all(
							format!(
								"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
								body.len()
							)
							.as_bytes(),
						)
						.await
						.unwrap();
				}
			});
			assert!(!api.activity_sharing().await.unwrap());
			assert!(api.set_activity_sharing(true).await.unwrap());
			assert!(api.set_activity_sharing(true).await.unwrap());
			assert!(api.set_activity_sharing(false).await.is_err());
			assert!(api.set_activity_sharing(false).await.is_err());
			assert!(api.activity_sharing().await.unwrap());
			server.await.unwrap();
		})
		.await
		.unwrap();
	}

	fn encode_b64(input: &[u8]) -> String {
		const TABLE: &[u8; 64] =
			b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
		let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
		for chunk in input.chunks(3) {
			let b0 = u32::from(chunk[0]);
			let b1 = u32::from(*chunk.get(1).unwrap_or(&0));
			let b2 = u32::from(*chunk.get(2).unwrap_or(&0));
			let n = (b0 << 16) | (b1 << 8) | b2;
			out.push(TABLE[((n >> 18) & 63) as usize] as char);
			out.push(TABLE[((n >> 12) & 63) as usize] as char);
			out.push(if chunk.len() > 1 {
				TABLE[((n >> 6) & 63) as usize] as char
			} else {
				'='
			});
			out.push(if chunk.len() > 2 {
				TABLE[(n & 63) as usize] as char
			} else {
				'='
			});
		}
		out
	}

	#[tokio::test]
	async fn set_locale_patches_localization_field_and_preserves_unknown_bytes() {
		tokio::time::timeout(Duration::from_secs(10), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let mut api = DiscordApi::new(Arc::new(
				SessionSecret::from_owner_input("SYNTHETIC_LOCALE_SETTINGS".into()).unwrap(),
			))
			.unwrap();
			api.base = format!("http://{}", listener.local_addr().unwrap());

			// Initial settings: version=4 (0a 02 18 04) + localization(12): locale="en-US" + unknown field 2=1.
			let initial_proto = b"\x0a\x02\x18\x04\x62\x0b\x0a\x07\x0a\x05en-US\x10\x01";
			let updated_proto = b"\x0a\x02\x18\x05\x62\x08\x10\x01\x0a\x04\x0a\x02fr";
			let initial_b64 = encode_b64(initial_proto);
			let updated_b64 = encode_b64(updated_proto);
			let initial_body = format!(r#"{{"settings":"{initial_b64}"}}"#);
			let updated_body = format!(r#"{{"settings":"{updated_b64}"}}"#);
			let expected_patch = encode_b64(b"\x62\x08\x10\x01\x0a\x04\x0a\x02fr");

			let server = tokio::spawn(async move {
				for (method, expected, body) in [
					("GET", None, initial_body),
					("PATCH", Some((4u32, expected_patch)), updated_body),
				] {
					let (mut socket, _) = listener.accept().await.unwrap();
					let mut request = Vec::new();
					let header_end = loop {
						let mut bytes = [0; 1024];
						let count = socket.read(&mut bytes).await.unwrap();
						assert!(count > 0);
						request.extend_from_slice(&bytes[..count]);
						if let Some(end) = request.windows(4).position(|v| v == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&request[..header_end]).unwrap();
					assert!(headers.starts_with(&format!(
						"{method} /users/@me/settings-proto/1 HTTP/1.1\r\n"
					)));
					let length: usize = headers
						.lines()
						.find_map(|line| {
							line.to_ascii_lowercase()
								.strip_prefix("content-length: ")
								.and_then(|v| v.parse().ok())
						})
						.unwrap_or_default();
					while request.len() < header_end + length {
						let mut bytes = [0; 1024];
						let count = socket.read(&mut bytes).await.unwrap();
						assert!(count > 0);
						request.extend_from_slice(&bytes[..count]);
					}
					if let Some((version, patch)) = expected {
						let sent: serde_json::Value =
							serde_json::from_slice(&request[header_end..header_end + length])
								.unwrap();
						assert_eq!(
							sent,
							serde_json::json!({"settings": patch, "required_data_version": version})
						);
					}
					socket
						.write_all(
							format!(
								"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
								body.len()
							)
							.as_bytes(),
						)
						.await
						.unwrap();
				}
			});

			api.set_locale("fr").await.unwrap();
			assert!(api.set_locale("bad_locale!").await.is_err());
			server.await.unwrap();
		})
		.await
		.unwrap();
	}
}
