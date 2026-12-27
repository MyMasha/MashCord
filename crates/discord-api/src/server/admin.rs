use crate::{DiscordApi, Failure, reconcile_failure, write_failure};
use client_core::server_admin::Event;
use discord_protocol::server_admin::{self as wire, MAX_WIRE};
use model::{
	Id,
	server_admin::{Action, Result as Outcome, VoiceChange},
};
use serde_json::json;
use wreq::Method;

impl DiscordApi {
	pub(crate) async fn server_admin(&self, guild: Id, request: u64, action: &Action) -> Event {
		let result = self.server_admin_action(guild, action).await;
		Event {
			guild,
			request,
			result,
		}
	}
	pub(crate) async fn admin_metadata(&self, guild: Id) -> Result<wire::GuildMetadata, Failure> {
		let bytes = self
			.request_limited(Method::GET, &format!("/guilds/{guild}"), None, MAX_WIRE)
			.await?;
		wire::guild_metadata(&bytes, guild).map_err(|_| Failure::Protocol)
	}
	async fn admin_emojis(&self, guild: Id) -> Result<Outcome, Failure> {
		let bytes = self
			.request_limited(
				Method::GET,
				&format!("/guilds/{guild}/emojis"),
				None,
				MAX_WIRE,
			)
			.await?;
		wire::emojis(&bytes)
			.map(Outcome::Emojis)
			.map_err(|_| Failure::Protocol)
	}
	async fn admin_stickers(&self, guild: Id) -> Result<Outcome, Failure> {
		let bytes = self
			.request_limited(
				Method::GET,
				&format!("/guilds/{guild}/stickers"),
				None,
				MAX_WIRE,
			)
			.await?;
		wire::stickers(&bytes, guild)
			.map(Outcome::Stickers)
			.map_err(|_| Failure::Protocol)
	}
	async fn admin_member(
		&self,
		guild: Id,
		user: Id,
	) -> Result<model::server_admin::Member, Failure> {
		let bytes = self
			.request_limited(
				Method::GET,
				&format!("/guilds/{guild}/members/{user}"),
				None,
				64 * 1024,
			)
			.await?;
		wire::member(&bytes, user).map_err(|_| Failure::Protocol)
	}
	async fn server_admin_action(&self, guild: Id, action: &Action) -> Result<Outcome, Failure> {
		if guild.0 == 0 || !action.valid() {
			return Err(Failure::Protocol);
		}
		match action {
			Action::Voice { user, change, .. } => {
				let body = match change {
					VoiceChange::Move(channel) => {
						json!({"channel_id":channel.map(|id| id.to_string())})
					}
					VoiceChange::Mute(muted) => json!({"mute":muted}),
					VoiceChange::Deafen(deafened) => json!({"deaf":deafened}),
				};
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}/members/{user}"),
						Some(body),
						64 * 1024,
					)
					.await
					.map_err(write_failure)?;
				let member: serde_json::Value =
					serde_json::from_slice(&bytes).map_err(|_| Failure::Ambiguous)?;
				if member["user"]["id"]
					.as_str()
					.and_then(|id| id.parse::<u64>().ok())
					!= Some(user.0) || matches!(change, VoiceChange::Mute(muted) if member["mute"].as_bool() != Some(*muted))
					|| matches!(change, VoiceChange::Deafen(deafened) if member["deaf"].as_bool() != Some(*deafened))
				{
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::VoiceUpdated(*user))
			}
			Action::AuditLog(query) => self
				.server_audit_log(guild, query)
				.await
				.map(Outcome::AuditLog),
			Action::Integrations(model::server_integrations::Action::CopyWebhookUrl {
				webhook,
				channel,
				..
			}) => self
				.copy_webhook_url(guild, *webhook, *channel)
				.await
				.map(Outcome::WebhookUrl),
			Action::Integrations(action) => self
				.server_integration_action(guild, action)
				.await
				.map(Outcome::Integrations),
			Action::Invites(action) => self
				.server_invite_action(guild, action)
				.await
				.map(Outcome::Invites),
			Action::Roles(action) => self
				.server_role_action(guild, action)
				.await
				.map(Outcome::Roles),
			Action::LoadBans => {
				// Documented Discord Guild Bans endpoint (100 requested, max 200 accepted).
				let bytes = self
					.request_limited(
						Method::GET,
						&format!("/guilds/{guild}/bans?limit=100"),
						None,
						MAX_WIRE,
					)
					.await?;
				wire::bans(&bytes, guild)
					.map(Outcome::Bans)
					.map_err(|_| Failure::Protocol)
			}
			Action::SearchBans { query } => {
				let encoded = crate::percent_encode(query.trim());
				let bytes = self
					.request_limited(
						Method::GET,
						&format!("/guilds/{guild}/bans/search?query={encoded}&limit=100"),
						None,
						MAX_WIRE,
					)
					.await?;
				wire::bans(&bytes, guild)
					.map(Outcome::Bans)
					.map_err(|_| Failure::Protocol)
			}
			Action::LoadEmojis => self.admin_emojis(guild).await,
			Action::CreateEmoji { name, image } => {
				if !wire::valid_emoji_data_uri(image) {
					return Err(Failure::Protocol);
				}
				let bytes = self
					.request_limited(
						Method::POST,
						&format!("/guilds/{guild}/emojis"),
						Some(json!({"name":name,"image":image})),
						64 * 1024,
					)
					.await
					.map_err(write_failure)?;
				let created = wire::emoji(&bytes).map_err(|_| Failure::Ambiguous)?;
				if created.emoji.name != *name {
					return Err(Failure::Ambiguous);
				}
				self.admin_emojis(guild).await.map_err(reconcile_failure)
			}
			Action::RenameEmoji { id, name } => {
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}/emojis/{id}"),
						Some(json!({"name":name})),
						64 * 1024,
					)
					.await
					.map_err(write_failure)?;
				let renamed = wire::emoji(&bytes).map_err(|_| Failure::Ambiguous)?;
				if renamed.emoji.id != *id || renamed.emoji.name != *name {
					return Err(Failure::Ambiguous);
				}
				self.admin_emojis(guild).await.map_err(reconcile_failure)
			}
			Action::DeleteEmoji { id } => {
				let bytes = self
					.request_limited(
						Method::DELETE,
						&format!("/guilds/{guild}/emojis/{id}"),
						None,
						4096,
					)
					.await
					.map_err(write_failure)?;
				if !bytes.is_empty() {
					return Err(Failure::Ambiguous);
				}
				self.admin_emojis(guild).await.map_err(reconcile_failure)
			}
			Action::LoadStickers => self.admin_stickers(guild).await,
			Action::CreateSticker {
				name,
				description,
				tags,
				filename,
				content_type,
				file,
			} => {
				if !wire::valid_sticker_file(filename, content_type, file) {
					return Err(Failure::Protocol);
				}
				let (content_type_header, body) =
					sticker_multipart(name, description, tags, filename, content_type, file)?;
				let bytes = self
					.request_multipart_limited(
						&format!("/guilds/{guild}/stickers"),
						content_type_header,
						body,
						64 * 1024,
					)
					.await
					.map_err(write_failure)?;
				let created = wire::sticker(&bytes, guild).map_err(|_| Failure::Ambiguous)?;
				if created.sticker.name != *name
					|| created.sticker.description != *description
					|| created.sticker.tags != *tags
				{
					return Err(Failure::Ambiguous);
				}
				self.admin_stickers(guild).await.map_err(reconcile_failure)
			}
			Action::EditSticker {
				id,
				name,
				description,
				tags,
			} => {
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}/stickers/{id}"),
						Some(json!({"name":name,"description":description,"tags":tags})),
						64 * 1024,
					)
					.await
					.map_err(write_failure)?;
				let edited = wire::sticker(&bytes, guild).map_err(|_| Failure::Ambiguous)?;
				if edited.sticker.id != *id
					|| edited.sticker.name != *name
					|| edited.sticker.description != *description
					|| edited.sticker.tags != *tags
				{
					return Err(Failure::Ambiguous);
				}
				self.admin_stickers(guild).await.map_err(reconcile_failure)
			}
			Action::DeleteSticker { id } => {
				let bytes = self
					.request_limited(
						Method::DELETE,
						&format!("/guilds/{guild}/stickers/{id}"),
						None,
						4096,
					)
					.await
					.map_err(write_failure)?;
				if !bytes.is_empty() {
					return Err(Failure::Ambiguous);
				}
				self.admin_stickers(guild).await.map_err(reconcile_failure)
			}
			Action::LoadMembers(query) => {
				let now = std::time::SystemTime::now()
					.duration_since(std::time::UNIX_EPOCH)
					.map_or(0, |value| value.as_millis().min(i64::MAX as u128) as i64);
				let body = wire::query(query, now).map_err(|_| Failure::Protocol)?;
				// This POST is an on-demand search, not a write and not the bot-only GET member route.
				let bytes = self
					.request_limited(
						Method::POST,
						&format!("/guilds/{guild}/members-search"),
						Some(body),
						MAX_WIRE,
					)
					.await?;
				let metadata = self.admin_metadata(guild).await?;
				wire::members(&bytes, guild, metadata)
					.map(Outcome::Members)
					.map_err(|_| {
						Failure::ProtocolAt(
							"Member search is unavailable or still indexing; reload later",
						)
					})
			}
			Action::SetRole {
				user,
				role,
				assigned,
			} => {
				let bytes = self
					.request_limited(
						if *assigned {
							Method::PUT
						} else {
							Method::DELETE
						},
						&format!("/guilds/{guild}/members/{user}/roles/{role}"),
						None,
						4096,
					)
					.await
					.map_err(write_failure)?;
				if !bytes.is_empty() {
					return Err(Failure::Ambiguous);
				}
				let member = self
					.admin_member(guild, *user)
					.await
					.map_err(reconcile_failure)?;
				if member.roles.contains(role) != *assigned {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::Member(member))
			}
			Action::SetNickname { user, nick } => {
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}/members/{user}"),
						Some(json!({"nick":if nick.is_empty() { None } else { Some(nick) }})),
						64 * 1024,
					)
					.await
					.map_err(write_failure)?;
				let member = wire::member(&bytes, *user).map_err(|_| Failure::Ambiguous)?;
				if member.nick.as_deref().unwrap_or("") != nick {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::Member(member))
			}
			Action::SetOwnNickname { user, nick } => {
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}/members/@me"),
						Some(json!({"nick":if nick.is_empty() { None } else { Some(nick) }})),
						64 * 1024,
					)
					.await
					.map_err(write_failure)?;
				let member = wire::member(&bytes, *user).map_err(|_| Failure::Ambiguous)?;
				if member.nick.as_deref().unwrap_or("") != nick {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::Member(member))
			}
			Action::Kick { user, reason } => {
				let bytes = self
					.request_with_audit_reason(
						Method::DELETE,
						&format!("/guilds/{guild}/members/{user}"),
						None,
						4096,
						reason.as_deref(),
					)
					.await
					.map_err(write_failure)?;
				if !bytes.is_empty() {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::Kicked(*user))
			}
			Action::Ban {
				user,
				delete_seconds,
				reason,
			}
			| Action::BanById {
				user,
				delete_seconds,
				reason,
			} => {
				let bytes = self
					.request_with_audit_reason(
						Method::PUT,
						&format!("/guilds/{guild}/bans/{user}"),
						Some(json!({"delete_message_seconds":delete_seconds})),
						4096,
						reason.as_deref(),
					)
					.await
					.map_err(write_failure)?;
				if !bytes.is_empty() {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::Kicked(*user))
			}
			Action::Unban { user, reason } => {
				let bytes = self
					.request_with_audit_reason(
						Method::DELETE,
						&format!("/guilds/{guild}/bans/{user}"),
						None,
						4096,
						reason.as_deref(),
					)
					.await
					.map_err(write_failure)?;
				if !bytes.is_empty() {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::Unbanned(*user))
			}
			Action::Timeout {
				user,
				seconds,
				reason,
			} => {
				// The duration starts when the request is admitted, after any shared cooldown.
				let seconds = *seconds;
				#[cfg(test)]
				let clock = self
					.timeout_clock
					.lock()
					.map_err(|_| Failure::Protocol)?
					.clone();
				let mut prepare = move || {
					#[cfg(test)]
					let now = clock
						.as_ref()
						.map(|clock| clock())
						.unwrap_or_else(crate::sample_unix_millis);
					#[cfg(not(test))]
					let now = crate::sample_unix_millis();
					wire::timeout(seconds, now).map_err(|_| Failure::Protocol)
				};
				let bytes = self
					.request_prepared_with_audit_reason(
						Method::PATCH,
						&format!("/guilds/{guild}/members/{user}"),
						&mut prepare,
						64 * 1024,
						reason.as_deref(),
					)
					.await
					.map_err(write_failure)?;
				let member = wire::member(&bytes, *user).map_err(|_| Failure::Ambiguous)?;
				if member.timeout_until.is_some() != seconds.is_some() {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::Member(member))
			}
			Action::Prune { days, execute } => {
				let (method, path, body) = if *execute {
					(
						Method::POST,
						format!("/guilds/{guild}/prune"),
						Some(json!({"days":days,"compute_prune_count":false})),
					)
				} else {
					(
						Method::GET,
						format!("/guilds/{guild}/prune?days={days}"),
						None,
					)
				};
				let bytes = self
					.request_limited(method, &path, body, 4096)
					.await
					.map_err(|failure| {
						if *execute {
							write_failure(failure)
						} else {
							failure
						}
					})?;
				let count = wire::pruned(&bytes).map_err(|_| {
					if *execute {
						Failure::Ambiguous
					} else {
						Failure::Protocol
					}
				})?;
				if !execute && count.is_none() {
					return Err(Failure::Protocol);
				}
				Ok(Outcome::Pruned(count))
			}
			Action::ShowMembers { enabled } => {
				let (_, mut features) = self
					.admin_metadata(guild)
					.await?
					.checked_roles()
					.map_err(|_| Failure::Protocol)?;
				if features.iter().any(|value| value == "COMMUNITY") {
					return Err(Failure::Forbidden);
				}
				features.retain(|value| value != model::server_admin::MEMBER_CHANNEL_FEATURE);
				if *enabled {
					features.push(model::server_admin::MEMBER_CHANNEL_FEATURE.into());
				}
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}"),
						Some(json!({"features":features})),
						MAX_WIRE,
					)
					.await
					.map_err(write_failure)?;
				let (_, saved) = wire::guild_metadata(&bytes, guild)
					.and_then(wire::GuildMetadata::checked_roles)
					.map_err(|_| Failure::Ambiguous)?;
				if saved
					.iter()
					.any(|value| value == model::server_admin::MEMBER_CHANNEL_FEATURE)
					!= *enabled
				{
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::ChannelList(*enabled))
			}
		}
	}
}
fn sticker_multipart(
	name: &str,
	description: &str,
	tags: &str,
	filename: &str,
	file_content_type: &str,
	file: &[u8],
) -> Result<(String, Vec<u8>), Failure> {
	let mut suffix = 0u32;
	let boundary = loop {
		let candidate = format!("----------------mashcord-sticker-{suffix:x}");
		if !file
			.windows(candidate.len())
			.any(|window| window == candidate.as_bytes())
			&& [name, description, tags]
				.into_iter()
				.all(|value| !value.contains(&candidate))
		{
			break candidate;
		}
		suffix = suffix.checked_add(1).ok_or(Failure::Protocol)?;
	};
	let mut body = Vec::with_capacity(file.len().saturating_add(2048));
	for (field, value) in [("name", name), ("description", description), ("tags", tags)] {
		body.extend_from_slice(
			format!(
				"--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n"
			)
			.as_bytes(),
		);
	}
	body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {file_content_type}\r\n\r\n").as_bytes());
	body.extend_from_slice(file);
	body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
	if body.len() > model::server_admin::MAX_STICKER_FILE_BYTES + 4096 {
		return Err(Failure::Capacity);
	}
	Ok((format!("multipart/form-data; boundary={boundary}"), body))
}

impl DiscordApi {
	pub(crate) async fn server_audit_log(
		&self,
		guild: Id,
		query: &model::server_audit_log::Query,
	) -> Result<model::server_audit_log::Page, Failure> {
		if guild.0 == 0 || !query.valid() {
			return Err(Failure::Protocol);
		}
		let mut path = format!("/guilds/{guild}/audit-logs?limit=50");
		if let Some(user) = query.user {
			path.push_str(&format!("&user_id={user}"));
		}
		if let Some(action) = query.action {
			path.push_str(&format!("&action_type={action}"));
		}
		if let Some(before) = query.before {
			path.push_str(&format!("&before={before}"));
		}
		let bytes = self
			.request_limited(
				Method::GET,
				&path,
				None,
				discord_protocol::server_audit_log::MAX_WIRE,
			)
			.await?;
		discord_protocol::server_audit_log::page(&bytes, guild, query).map_err(|_| {
			Failure::ProtocolAt("Audit log exceeded safe bounds or returned unexpected entries")
		})
	}
}

#[cfg(test)]
mod audit_log_tests {
	use super::*;
	use crate::SessionSecret;
	use model::server_audit_log::Query;
	use std::{sync::Arc, time::Duration};
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::TcpListener,
	};
	#[tokio::test]
	async fn audit_log_http_filters_cursor_and_forbidden_without_retry() {
		tokio::time::timeout(Duration::from_secs(10),async {
			let listener=TcpListener::bind("127.0.0.1:0").await.unwrap();
			let mut api=DiscordApi::new(Arc::new(SessionSecret::from_owner_input("SYNTHETIC_AUDIT_TOKEN".into()).unwrap())).unwrap();
			api.base=format!("http://{}",listener.local_addr().unwrap());
			let server=tokio::spawn(async move {
				for (path,status,response) in [
					("/guilds/9/audit-logs?limit=50&user_id=2&action_type=25&before=100",200,r#"{"audit_log_entries":[{"id":"99","user_id":"2","target_id":"3","action_type":25}],"users":[]}"#),
					("/guilds/9/audit-logs?limit=50&before=99",200,r#"{"audit_log_entries":[],"users":[]}"#),
					("/guilds/9/audit-logs?limit=50",403,"{}"),
				] {
					let (mut stream,_)=listener.accept().await.unwrap(); let mut bytes=Vec::new();
					loop {let mut chunk=[0;4096];let n=stream.read(&mut chunk).await.unwrap();assert!(n>0);bytes.extend_from_slice(&chunk[..n]);assert!(bytes.len()<=16384);if bytes.windows(4).any(|part|part==b"\r\n\r\n"){break;}}
					let headers=std::str::from_utf8(&bytes).unwrap();assert!(headers.starts_with(&format!("GET {path} HTTP/1.1\r\n")));assert!(!headers.to_ascii_lowercase().contains("content-length:"));
					stream.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",response.len()).as_bytes()).await.unwrap();
				}
				assert!(tokio::time::timeout(Duration::from_millis(80),listener.accept()).await.is_err());
			});
			let query=Query {user:Some(Id(2)),action:Some(25),before:Some(Id(100))};
			let page=api.server_audit_log(Id(9),&query).await.unwrap();assert_eq!(page.entries[0].id,Id(99));
			let page=api.server_audit_log(Id(9),&Query {before:Some(Id(99)),..Default::default()}).await.unwrap();assert!(page.entries.is_empty()&&!page.has_more);
			assert!(matches!(api.server_audit_log(Id(9),&Query::default()).await,Err(Failure::Forbidden)));
			assert!(matches!(api.server_audit_log(Id(0),&Query::default()).await,Err(Failure::Protocol)));
			server.await.unwrap();
		}).await.unwrap();
	}
}

#[cfg(test)]
mod sticker_tests {
	use super::*;

	#[tokio::test]
	async fn voice_moderation_http_sends_only_requested_member_change() {
		use crate::SessionSecret;
		use std::{sync::Arc, time::Duration};
		use tokio::{
			io::{AsyncReadExt, AsyncWriteExt},
			net::TcpListener,
		};
		tokio::time::timeout(Duration::from_secs(10), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let mut api = DiscordApi::new(Arc::new(
				SessionSecret::from_owner_input("SYNTHETIC_VOICE_MODERATOR".into()).unwrap(),
			))
			.unwrap();
			api.base = format!("http://{}", listener.local_addr().unwrap());
			let server = tokio::spawn(async move {
				for (expected, reply) in [
					(json!({"mute":true}), json!({"user":{"id":"7"},"mute":true})),
					(json!({"channel_id":"4"}), json!({"user":{"id":"7"}})),
					(json!({"channel_id":null}), json!({"user":{"id":"7"}})),
					(
						json!({"mute":false}),
						json!({"user":{"id":"8"},"mute":false}),
					),
				] {
					let (mut stream, _) = listener.accept().await.unwrap();
					let mut bytes = Vec::new();
					let end = loop {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
						assert!(bytes.len() <= 16_384);
						if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&bytes[..end]).unwrap();
					assert!(headers.starts_with("PATCH /guilds/2/members/7 HTTP/1.1\r\n"));
					let length = headers
						.lines()
						.find_map(|line| {
							let (name, value) = line.split_once(':')?;
							name.eq_ignore_ascii_case("content-length")
								.then(|| value.trim().parse::<usize>().unwrap())
						})
						.unwrap();
					assert!(length < 128);
					while bytes.len() < end + length {
						let mut chunk = [0; 128];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
					}
					assert_eq!(
						serde_json::from_slice::<serde_json::Value>(&bytes[end..end + length])
							.unwrap(),
						expected
					);
					let body = reply.to_string();
					stream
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
			for change in [
				VoiceChange::Mute(true),
				VoiceChange::Move(Some(Id(4))),
				VoiceChange::Move(None),
			] {
				assert!(matches!(
					api.server_admin_action(
						Id(2),
						&Action::Voice {
							user: Id(7),
							channel: Id(3),
							change
						}
					)
					.await,
					Ok(Outcome::VoiceUpdated(Id(7)))
				));
			}
			assert!(matches!(
				api.server_admin_action(
					Id(2),
					&Action::Voice {
						user: Id(7),
						channel: Id(3),
						change: VoiceChange::Mute(false)
					}
				)
				.await,
				Err(Failure::Ambiguous)
			));
			server.await.unwrap();
		})
		.await
		.unwrap();
	}

	#[tokio::test]
	async fn timeout_expiry_is_measured_after_the_shared_cooldown() {
		use crate::SessionSecret;
		use std::{sync::Arc, time::Duration};
		use tokio::{
			io::{AsyncReadExt, AsyncWriteExt},
			net::TcpListener,
			time::Instant,
		};
		// Paused time stays put until this test advances it. A one-millisecond step lets the
		// request reach the cooldown without opening it, so a sample taken before the wait
		// still sees `before`. The hour step is the admission gate.
		tokio::time::pause();
		let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let mut api = DiscordApi::new(Arc::new(
			SessionSecret::from_owner_input("SYNTHETIC_TIMEOUT_CLOCK".into()).unwrap(),
		))
		.unwrap();
		api.base = format!("http://{}", listener.local_addr().unwrap());
		let before = 1_700_000_000_000;
		let after = before + 120_000;
		let admitted = Instant::now() + Duration::from_secs(3600);
		*api.cooldown.lock().await = admitted;
		*api.timeout_clock.lock().unwrap() = Some(Arc::new(move || {
			if Instant::now() >= admitted {
				after
			} else {
				before
			}
		}));
		let server = tokio::spawn(async move {
			let (mut stream, _) = listener.accept().await.unwrap();
			let mut bytes = Vec::new();
			let end = loop {
				let mut chunk = [0; 4096];
				let n = stream.read(&mut chunk).await.unwrap();
				assert!(n > 0);
				bytes.extend_from_slice(&chunk[..n]);
				assert!(bytes.len() <= 16_384);
				if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
					break end + 4;
				}
			};
			let headers = std::str::from_utf8(&bytes[..end]).unwrap();
			assert!(headers.starts_with("PATCH /guilds/2/members/7 HTTP/1.1\r\n"));
			let length = headers
				.lines()
				.find_map(|line| {
					let (name, value) = line.split_once(':')?;
					name.eq_ignore_ascii_case("content-length")
						.then(|| value.trim().parse::<usize>().unwrap())
				})
				.unwrap();
			while bytes.len() < end + length {
				let mut chunk = [0; 256];
				let n = stream.read(&mut chunk).await.unwrap();
				assert!(n > 0);
				bytes.extend_from_slice(&chunk[..n]);
			}
			assert_eq!(
				serde_json::from_slice::<serde_json::Value>(&bytes[end..end + length]).unwrap(),
				wire::timeout(Some(60), after).unwrap()
			);
			let body = r#"{"user":{"id":"7","username":"Member"},"roles":[],"communication_disabled_until":"2023-11-14T22:14:20Z"}"#;
			stream
				.write_all(
					format!(
						"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
						body.len()
					)
					.as_bytes(),
				)
				.await
				.unwrap();
		});
		let action = tokio::spawn(async move {
			api.server_admin_action(
				Id(2),
				&Action::Timeout {
					user: Id(7),
					seconds: Some(60),
					reason: None,
				},
			)
			.await
		});
		tokio::time::advance(Duration::from_millis(1)).await;
		tokio::time::advance(Duration::from_secs(3600)).await;
		// A paused clock jumps to the request timeout whenever the real socket is idle.
		tokio::time::resume();
		assert!(matches!(action.await.unwrap(), Ok(Outcome::Member(_))));
		server.await.unwrap();
	}

	#[test]
	fn sticker_multipart_keeps_fields_file_and_collision_free_boundary() {
		let file = b"----------------mashcord-sticker-0 image";
		let (content_type, body) = sticker_multipart(
			"Wave",
			"A friendly wave",
			"wave",
			"wave.png",
			"image/png",
			file,
		)
		.unwrap();
		assert!(content_type.ends_with("mashcord-sticker-1"));
		let body = String::from_utf8_lossy(&body);
		for expected in [
			"name=\"name\"\r\n\r\nWave",
			"name=\"description\"\r\n\r\nA friendly wave",
			"name=\"tags\"\r\n\r\nwave",
			"name=\"file\"; filename=\"wave.png\"",
			"Content-Type: image/png",
		] {
			assert!(body.contains(expected));
		}
		assert!(body.ends_with("--\r\n"));
	}

	#[tokio::test]
	async fn guild_bans_list_ban_by_id_with_audit_reason_unban_and_voice_deafen() {
		use crate::SessionSecret;
		use std::{sync::Arc, time::Duration};
		use tokio::{
			io::{AsyncReadExt, AsyncWriteExt},
			net::TcpListener,
		};

		// Bounded ban list parsing: rejects > 200 bans per page.
		let oversized: Vec<_> = (1..=201u64)
			.map(|id| json!({"reason": null, "user": {"id": id.to_string(), "username": "u"}}))
			.collect();
		assert!(wire::bans(&serde_json::to_vec(&oversized).unwrap(), Id(2)).is_err());

		// Encoded X-Audit-Log-Reason stays <= 512 bytes without splitting percent escapes.
		let long_reason = "Spam / Scam ".repeat(60);
		let encoded = crate::percent_encode_audit_reason(&long_reason);
		assert!(encoded.len() <= model::server_admin::MAX_AUDIT_LOG_REASON_BYTES);
		assert!(
			!encoded.ends_with('%') && !encoded[..encoded.len().saturating_sub(1)].ends_with('%')
		);

		tokio::time::timeout(Duration::from_secs(10), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let mut api = DiscordApi::new(Arc::new(
				SessionSecret::from_owner_input("SYNTHETIC_BAN_MODERATOR".into()).unwrap(),
			))
			.unwrap();
			api.base = format!("http://{}", listener.local_addr().unwrap());

			let server = tokio::spawn(async move {
				// 1) GET /guilds/2/bans?limit=100
				{
					let (mut stream, _) = listener.accept().await.unwrap();
					let mut bytes = Vec::new();
					let end = loop {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
						if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&bytes[..end]).unwrap();
					assert!(headers.starts_with("GET /guilds/2/bans?limit=100 HTTP/1.1\r\n"));
					let body = json!([
						{"reason": "Spam / Scam", "user": {"id": "44", "username": "Spammer"}},
						{"reason": null, "user": {"id": "45", "username": "Raider"}}
					])
					.to_string();
					stream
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
				// 2) PUT /guilds/2/bans/99 with delete_message_seconds + percent-encoded X-Audit-Log-Reason
				{
					let (mut stream, _) = listener.accept().await.unwrap();
					let mut bytes = Vec::new();
					let end = loop {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
						if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&bytes[..end]).unwrap();
					assert!(headers.starts_with("PUT /guilds/2/bans/99 HTTP/1.1\r\n"));
					let reason_header = headers
						.lines()
						.find_map(|line| {
							let (name, value) = line.split_once(':')?;
							name.eq_ignore_ascii_case("x-audit-log-reason")
								.then(|| value.trim().to_owned())
						})
						.expect("expected X-Audit-Log-Reason header");
					assert_eq!(reason_header, "Spam%20%2F%20Scam");
					let length = headers
						.lines()
						.find_map(|line| {
							let (name, value) = line.split_once(':')?;
							name.eq_ignore_ascii_case("content-length")
								.then(|| value.trim().parse::<usize>().unwrap())
						})
						.unwrap();
					while bytes.len() < end + length {
						let mut chunk = [0; 128];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
					}
					assert_eq!(
						serde_json::from_slice::<serde_json::Value>(&bytes[end..end + length])
							.unwrap(),
						json!({"delete_message_seconds": 3600})
					);
					stream
						.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
						.await
						.unwrap();
				}
				// 3) DELETE /guilds/2/bans/44 with X-Audit-Log-Reason
				{
					let (mut stream, _) = listener.accept().await.unwrap();
					let mut bytes = Vec::new();
					let end = loop {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
						if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&bytes[..end]).unwrap();
					assert!(headers.starts_with("DELETE /guilds/2/bans/44 HTTP/1.1\r\n"));
					let reason_header = headers
						.lines()
						.find_map(|line| {
							let (name, value) = line.split_once(':')?;
							name.eq_ignore_ascii_case("x-audit-log-reason")
								.then(|| value.trim().to_owned())
						})
						.expect("expected X-Audit-Log-Reason header on unban");
					assert_eq!(reason_header, "Appeal%20approved");
					stream
						.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
						.await
						.unwrap();
				}
				// 4) PATCH /guilds/2/members/7 with VoiceChange::Deafen(true) and mismatch Deafen(false)
				for (expected, reply) in [
					(
						json!({"deaf": true}),
						json!({"user": {"id": "7"}, "deaf": true}),
					),
					(
						json!({"deaf": false}),
						json!({"user": {"id": "7"}, "deaf": true}),
					),
				] {
					let (mut stream, _) = listener.accept().await.unwrap();
					let mut bytes = Vec::new();
					let end = loop {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
						if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&bytes[..end]).unwrap();
					assert!(headers.starts_with("PATCH /guilds/2/members/7 HTTP/1.1\r\n"));
					let length = headers
						.lines()
						.find_map(|line| {
							let (name, value) = line.split_once(':')?;
							name.eq_ignore_ascii_case("content-length")
								.then(|| value.trim().parse::<usize>().unwrap())
						})
						.unwrap();
					while bytes.len() < end + length {
						let mut chunk = [0; 128];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
					}
					assert_eq!(
						serde_json::from_slice::<serde_json::Value>(&bytes[end..end + length])
							.unwrap(),
						expected
					);
					let body = reply.to_string();
					stream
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

			let Outcome::Bans(bans) = api
				.server_admin_action(Id(2), &Action::LoadBans)
				.await
				.unwrap()
			else {
				panic!("expected Bans outcome");
			};
			assert_eq!(bans.guild, Id(2));
			assert_eq!(bans.items.len(), 2);
			assert_eq!(bans.items[0].user.id, Id(44));
			assert_eq!(bans.items[0].reason.as_deref(), Some("Spam / Scam"));
			assert_eq!(bans.items[1].reason, None);

			assert!(matches!(
				api.server_admin_action(
					Id(2),
					&Action::BanById {
						user: Id(99),
						delete_seconds: 3600,
						reason: Some("Spam / Scam".into()),
					}
				)
				.await,
				Ok(Outcome::Kicked(Id(99)))
			));

			assert!(matches!(
				api.server_admin_action(
					Id(2),
					&Action::Unban {
						user: Id(44),
						reason: Some("Appeal approved".into()),
					}
				)
				.await,
				Ok(Outcome::Unbanned(Id(44)))
			));

			assert!(matches!(
				api.server_admin_action(
					Id(2),
					&Action::Voice {
						user: Id(7),
						channel: Id(3),
						change: VoiceChange::Deafen(true),
					}
				)
				.await,
				Ok(Outcome::VoiceUpdated(Id(7)))
			));
			assert!(matches!(
				api.server_admin_action(
					Id(2),
					&Action::Voice {
						user: Id(7),
						channel: Id(3),
						change: VoiceChange::Deafen(false),
					}
				)
				.await,
				Err(Failure::Ambiguous)
			));

			server.await.unwrap();
		})
		.await
		.unwrap();
	}

	#[tokio::test]
	async fn wave3a_search_bans_audit_reason_on_kick_timeout_and_extended_presets() {
		use crate::SessionSecret;
		use std::{sync::Arc, time::Duration};
		use tokio::{
			io::{AsyncReadExt, AsyncWriteExt},
			net::TcpListener,
		};
		tokio::time::timeout(Duration::from_secs(5), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let mut api = DiscordApi::new(Arc::new(
				SessionSecret::from_owner_input("SYNTHETIC_ADMIN_TOKEN".into()).unwrap(),
			))
			.unwrap();
			api.base = format!("http://{}", listener.local_addr().unwrap());

			let server = tokio::spawn(async move {
				// 1) GET /guilds/2/bans/search?query=spam%20bot&limit=100
				{
					let (mut stream, _) = listener.accept().await.unwrap();
					let mut bytes = Vec::new();
					let end = loop {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
						if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&bytes[..end]).unwrap();
					let expected_route = format!(
						"GET /guilds/2/bans/search?query={}&limit=100 HTTP/1.1\r\n",
						crate::percent_encode("spam bot")
					);
					assert!(headers.starts_with(&expected_route), "{headers}");
					let body = json!([
						{"user": {"id": "44", "username": "spambot"}, "reason": "Raid"}
					])
					.to_string();
					stream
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
				// 2) DELETE /guilds/2/members/77 with X-Audit-Log-Reason
				{
					let (mut stream, _) = listener.accept().await.unwrap();
					let mut bytes = Vec::new();
					let end = loop {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
						if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&bytes[..end]).unwrap();
					assert!(headers.starts_with("DELETE /guilds/2/members/77 HTTP/1.1\r\n"));
					let reason_header = headers
						.lines()
						.find_map(|line| {
							let (name, value) = line.split_once(':')?;
							name.eq_ignore_ascii_case("x-audit-log-reason")
								.then(|| value.trim().to_owned())
						})
						.expect("expected X-Audit-Log-Reason on kick");
					assert_eq!(reason_header, "Rule%20violation");
					stream
						.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
						.await
						.unwrap();
				}
				// 3) PATCH /guilds/2/members/77 for 28-day timeout with X-Audit-Log-Reason
				{
					let (mut stream, _) = listener.accept().await.unwrap();
					let mut bytes = Vec::new();
					let end = loop {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
						if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&bytes[..end]).unwrap();
					assert!(headers.starts_with("PATCH /guilds/2/members/77 HTTP/1.1\r\n"));
					let reason_header = headers
						.lines()
						.find_map(|line| {
							let (name, value) = line.split_once(':')?;
							name.eq_ignore_ascii_case("x-audit-log-reason")
								.then(|| value.trim().to_owned())
						})
						.expect("expected X-Audit-Log-Reason on timeout");
					assert_eq!(reason_header, "28d%20cooldown");
					let length = headers
						.lines()
						.find_map(|line| {
							let (name, value) = line.split_once(':')?;
							name.eq_ignore_ascii_case("content-length")
								.then(|| value.trim().parse::<usize>().unwrap())
						})
						.unwrap();
					while bytes.len() < end + length {
						let mut chunk = [0; 256];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
					}
					let sent: serde_json::Value =
						serde_json::from_slice(&bytes[end..end + length]).unwrap();
					let until = sent["communication_disabled_until"]
						.as_str()
						.expect("ISO timestamp for 28-day timeout");
					let body = json!({
						"user": {"id": "77", "username": "member77"},
						"roles": [],
						"communication_disabled_until": until
					})
					.to_string();
					stream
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
				// 4) PUT /guilds/2/bans/78 for 6h, 12h, 3d delete_message_seconds presets
				for expected_seconds in [21_600u32, 43_200, 259_200] {
					let (mut stream, _) = listener.accept().await.unwrap();
					let mut bytes = Vec::new();
					let end = loop {
						let mut chunk = [0; 4096];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
						if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
							break end + 4;
						}
					};
					let headers = std::str::from_utf8(&bytes[..end]).unwrap();
					assert!(headers.starts_with("PUT /guilds/2/bans/78 HTTP/1.1\r\n"));
					let length = headers
						.lines()
						.find_map(|line| {
							let (name, value) = line.split_once(':')?;
							name.eq_ignore_ascii_case("content-length")
								.then(|| value.trim().parse::<usize>().unwrap())
						})
						.unwrap();
					while bytes.len() < end + length {
						let mut chunk = [0; 128];
						let n = stream.read(&mut chunk).await.unwrap();
						assert!(n > 0);
						bytes.extend_from_slice(&chunk[..n]);
					}
					assert_eq!(
						serde_json::from_slice::<serde_json::Value>(&bytes[end..end + length])
							.unwrap(),
						json!({"delete_message_seconds": expected_seconds})
					);
					stream
						.write_all(b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
						.await
						.unwrap();
				}
			});

			let Outcome::Bans(found) = api
				.server_admin_action(
					Id(2),
					&Action::SearchBans {
						query: "spam bot".into(),
					},
				)
				.await
				.unwrap()
			else {
				panic!("expected Bans outcome");
			};
			assert_eq!(found.items.len(), 1);
			assert_eq!(found.items[0].user.id, Id(44));

			assert!(matches!(
				api.server_admin_action(
					Id(2),
					&Action::Kick {
						user: Id(77),
						reason: Some("Rule violation".into()),
					}
				)
				.await,
				Ok(Outcome::Kicked(Id(77)))
			));

			let Outcome::Member(timed_out) = api
				.server_admin_action(
					Id(2),
					&Action::Timeout {
						user: Id(77),
						seconds: Some(model::server_admin::MAX_TIMEOUT_SECONDS),
						reason: Some("28d cooldown".into()),
					},
				)
				.await
				.unwrap()
			else {
				panic!("expected Member outcome");
			};
			assert!(timed_out.timeout_until.is_some());

			// Over-28-day timeout must be rejected before hitting the wire.
			assert!(matches!(
				api.server_admin_action(
					Id(2),
					&Action::Timeout {
						user: Id(77),
						seconds: Some(model::server_admin::MAX_TIMEOUT_SECONDS + 1),
						reason: None,
					}
				)
				.await,
				Err(Failure::Protocol)
			));

			for delete_seconds in [21_600u32, 43_200, 259_200] {
				assert!(matches!(
					api.server_admin_action(
						Id(2),
						&Action::Ban {
							user: Id(78),
							delete_seconds,
							reason: None,
						}
					)
					.await,
					Ok(Outcome::Kicked(Id(78)))
				));
			}

			server.await.unwrap();
		})
		.await
		.unwrap();
	}
}
