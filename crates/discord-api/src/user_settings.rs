//! Account user settings REST routes: Connections, Authorized Apps, Active Sessions,
//! Server Tag (Clan), Per-Server Profiles, and Account Locale Sync.
use crate::{DiscordApi, Failure};
use discord_protocol::user_settings::{
	MAX_USER_SETTINGS_WIRE, decode_auth_sessions, decode_authorized_apps, decode_connection,
	decode_connections, encode_connection_edit, encode_logout_sessions,
};
use model::{
	Id,
	user_settings::{Action, Outcome, valid_connection_id, valid_connection_kind},
};
use wreq::Method;
use zeroize::Zeroizing;

impl DiscordApi {
	pub(super) async fn user_settings(
		&self,
		user: Id,
		action: &Action,
	) -> Result<Outcome, Failure> {
		if !action.valid() {
			return Err(Failure::Protocol);
		}
		match action {
			Action::LoadConnections => {
				let bytes = Zeroizing::new(
					self.request_limited(
						Method::GET,
						"/users/@me/connections",
						None,
						MAX_USER_SETTINGS_WIRE,
					)
					.await?,
				);
				let items = decode_connections(&bytes).map_err(|_| {
					Failure::ProtocolAt("Linked accounts response is unavailable or unsupported")
				})?;
				Ok(Outcome::Connections(items))
			}
			Action::UpdateConnection { kind, id, edit } => {
				if !valid_connection_kind(kind) || !valid_connection_id(id) {
					return Err(Failure::Protocol);
				}
				let body = encode_connection_edit(edit).map_err(|_| Failure::Protocol)?;
				let bytes = Zeroizing::new(
					self.request_limited(
						Method::PATCH,
						&format!("/users/@me/connections/{kind}/{id}"),
						Some(body),
						MAX_USER_SETTINGS_WIRE,
					)
					.await?,
				);
				let updated = decode_connection(&bytes)
					.map_err(|_| Failure::ProtocolAt("Connection update could not be confirmed"))?;
				Ok(Outcome::ConnectionUpdated(updated))
			}
			Action::DeleteConnection { kind, id } => {
				if !valid_connection_kind(kind) || !valid_connection_id(id) {
					return Err(Failure::Protocol);
				}
				let _ = self
					.request_limited(
						Method::DELETE,
						&format!("/users/@me/connections/{kind}/{id}"),
						None,
						MAX_USER_SETTINGS_WIRE,
					)
					.await?;
				Ok(Outcome::ConnectionDeleted {
					kind: kind.clone(),
					id: id.clone(),
				})
			}
			Action::LoadAuthorizedApps => {
				let bytes = Zeroizing::new(
					self.request_limited(
						Method::GET,
						"/oauth2/tokens",
						None,
						MAX_USER_SETTINGS_WIRE,
					)
					.await?,
				);
				let apps = decode_authorized_apps(&bytes).map_err(|_| {
					Failure::ProtocolAt("Authorized apps response is unavailable or unsupported")
				})?;
				Ok(Outcome::AuthorizedApps(apps))
			}
			Action::DeauthorizeApp { id } => {
				if id.0 == 0 {
					return Err(Failure::Protocol);
				}
				let _ = self
					.request_limited(
						Method::DELETE,
						&format!("/oauth2/tokens/{id}"),
						None,
						MAX_USER_SETTINGS_WIRE,
					)
					.await?;
				Ok(Outcome::AppDeauthorized { id: *id })
			}
			Action::LoadSessions => {
				let bytes = Zeroizing::new(
					self.request_limited(
						Method::GET,
						"/auth/sessions",
						None,
						MAX_USER_SETTINGS_WIRE,
					)
					.await?,
				);
				let sessions = decode_auth_sessions(&bytes).map_err(|_| {
					Failure::ProtocolAt("Active devices response is unavailable or unsupported")
				})?;
				Ok(Outcome::Sessions(sessions))
			}
			Action::LogoutSessions { session_id_hashes } => {
				let body =
					encode_logout_sessions(session_id_hashes).map_err(|_| Failure::Protocol)?;
				let _ = self
					.request_limited(
						Method::POST,
						"/auth/sessions/logout",
						Some(body),
						MAX_USER_SETTINGS_WIRE,
					)
					.await?;
				Ok(Outcome::SessionsLoggedOut {
					session_id_hashes: session_id_hashes.clone(),
				})
			}
			Action::UpdateClan(edit) => {
				let saved = self.update_clan(user, *edit).await?;
				Ok(Outcome::ClanUpdated(saved))
			}
			Action::LoadGuildProfile { guild } => {
				let profile = self.edit_guild_profile(user, *guild, None).await?;
				Ok(Outcome::GuildProfile(profile))
			}
			Action::UpdateGuildProfile { guild, changes } => {
				let profile = self.edit_guild_profile(user, *guild, Some(changes)).await?;
				Ok(Outcome::GuildProfile(profile))
			}
			Action::SetLocale { locale } => {
				self.set_locale(locale).await?;
				Ok(Outcome::LocaleUpdated(locale.clone()))
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use client_core::{Command, Event, auth::SessionSecret};
	use model::user_settings::{ClanEdit, ConnectionEdit};
	use serde_json::{Value, json};
	use std::{sync::Arc, time::Duration};
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::TcpListener,
	};

	async fn serve_one(
		listener: &TcpListener,
		expected_route: &str,
		expected_body: Option<Value>,
		status: u16,
		response_body: &str,
	) {
		let (mut socket, _) = listener.accept().await.unwrap();
		let mut buf = Vec::new();
		loop {
			let mut chunk = [0u8; 1024];
			let n = socket.read(&mut chunk).await.unwrap();
			assert!(n > 0);
			buf.extend_from_slice(&chunk[..n]);
			if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
				let headers = std::str::from_utf8(&buf[..end]).unwrap();
				let content_len = headers
					.lines()
					.find_map(|line| {
						line.to_ascii_lowercase()
							.strip_prefix("content-length: ")
							.and_then(|v| v.parse::<usize>().ok())
					})
					.unwrap_or(0);
				if buf.len() < end + 4 + content_len {
					continue;
				}
				assert!(
					headers.starts_with(&format!("{expected_route} HTTP/1.1\r\n")),
					"unexpected headers: {headers}"
				);
				let actual_body = if content_len == 0 {
					None
				} else {
					Some(
						serde_json::from_slice::<Value>(&buf[end + 4..end + 4 + content_len])
							.unwrap(),
					)
				};
				assert_eq!(actual_body, expected_body);
				break;
			}
		}
		socket
			.write_all(
				format!(
					"HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
					response_body.len()
				)
				.as_bytes(),
			)
			.await
			.unwrap();
	}

	#[tokio::test]
	async fn connections_apps_sessions_clan_and_guild_profile_endpoints_round_trip() {
		tokio::time::timeout(Duration::from_secs(10), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let mut api = DiscordApi::new(Arc::new(
				SessionSecret::from_owner_input("SYNTHETIC_USER_SETTINGS_TOKEN".into()).unwrap(),
			))
			.unwrap();
			api.base = format!("http://{}", listener.local_addr().unwrap());

			// 1. Connections GET / PATCH / DELETE
			let conn_json = json!({
				"id": "gh_9",
				"type": "github",
				"name": "octocat",
				"verified": true,
				"visibility": 1,
				"show_activity": true,
				"friend_sync": false,
				"metadata_visibility": 1
			});
			let conn_list_body = json!([conn_json]).to_string();
			let (ev, ()) = tokio::join!(
				api.execute(Command::UserSettings {
					user: Id(1),
					request: 1,
					action: Box::new(Action::LoadConnections),
				}),
				serve_one(
					&listener,
					"GET /users/@me/connections",
					None,
					200,
					&conn_list_body,
				)
			);
			let Event::UserSettings {
				request: 1,
				result: Ok(Outcome::Connections(conns)),
			} = ev
			else {
				panic!("expected connections outcome")
			};
			assert_eq!(conns.len(), 1);
			assert_eq!(conns[0].id, "gh_9");

			let edit = ConnectionEdit {
				visibility: Some(0),
				..Default::default()
			};
			let mut patched = conn_json.clone();
			patched["visibility"] = json!(0);
			let patched_body = patched.to_string();
			let (ev, ()) = tokio::join!(
				api.execute(Command::UserSettings {
					user: Id(1),
					request: 2,
					action: Box::new(Action::UpdateConnection {
						kind: "github".into(),
						id: "gh_9".into(),
						edit,
					}),
				}),
				serve_one(
					&listener,
					"PATCH /users/@me/connections/github/gh_9",
					Some(json!({"visibility": 0})),
					200,
					&patched_body,
				)
			);
			assert!(matches!(
				ev,
				Event::UserSettings {
					request: 2,
					result: Ok(Outcome::ConnectionUpdated(c))
				} if c.visibility == 0
			));

			let (ev, ()) = tokio::join!(
				api.execute(Command::UserSettings {
					user: Id(1),
					request: 3,
					action: Box::new(Action::DeleteConnection {
						kind: "github".into(),
						id: "gh_9".into(),
					}),
				}),
				serve_one(
					&listener,
					"DELETE /users/@me/connections/github/gh_9",
					None,
					204,
					"",
				)
			);
			assert!(matches!(
				ev,
				Event::UserSettings {
					request: 3,
					result: Ok(Outcome::ConnectionDeleted { .. })
				}
			));

			// 2. Authorized apps GET / DELETE
			let apps_body = json!([{
				"id": "55",
				"application": {"id": "77", "name": "DemoApp", "icon": null, "description": "Desc"},
				"scopes": ["identify"]
			}])
			.to_string();
			let (ev, ()) = tokio::join!(
				api.execute(Command::UserSettings {
					user: Id(1),
					request: 4,
					action: Box::new(Action::LoadAuthorizedApps),
				}),
				serve_one(&listener, "GET /oauth2/tokens", None, 200, &apps_body)
			);
			assert!(matches!(
				ev,
				Event::UserSettings {
					request: 4,
					result: Ok(Outcome::AuthorizedApps(apps))
				} if apps.len() == 1 && apps[0].id == Id(55)
			));

			let (ev, ()) = tokio::join!(
				api.execute(Command::UserSettings {
					user: Id(1),
					request: 5,
					action: Box::new(Action::DeauthorizeApp { id: Id(55) }),
				}),
				serve_one(&listener, "DELETE /oauth2/tokens/55", None, 204, "")
			);
			assert!(matches!(
				ev,
				Event::UserSettings {
					request: 5,
					result: Ok(Outcome::AppDeauthorized { id: Id(55) })
				}
			));

			// 3. Auth sessions GET / POST logout
			let sessions_body = json!({
				"user_sessions": [{
					"id_hash": "hash_abc",
					"approx_last_used_time": "2026-03-01T00:00:00Z",
					"client_info": {"os": "Linux", "platform": "Desktop", "location": "Lyon, FR"}
				}]
			})
			.to_string();
			let (ev, ()) = tokio::join!(
				api.execute(Command::UserSettings {
					user: Id(1),
					request: 6,
					action: Box::new(Action::LoadSessions),
				}),
				serve_one(&listener, "GET /auth/sessions", None, 200, &sessions_body)
			);
			assert!(matches!(
				ev,
				Event::UserSettings {
					request: 6,
					result: Ok(Outcome::Sessions(s))
				} if s.len() == 1 && s[0].id_hash == "hash_abc"
			));

			let (ev, ()) = tokio::join!(
				api.execute(Command::UserSettings {
					user: Id(1),
					request: 7,
					action: Box::new(Action::LogoutSessions {
						session_id_hashes: vec!["hash_abc".into()],
					}),
				}),
				serve_one(
					&listener,
					"POST /auth/sessions/logout",
					Some(json!({"session_id_hashes": ["hash_abc"]})),
					204,
					"",
				)
			);
			assert!(matches!(
				ev,
				Event::UserSettings {
					request: 7,
					result: Ok(Outcome::SessionsLoggedOut { .. })
				}
			));

			// 4. Clan PUT /users/@me/clan
			let clan_user = json!({
				"id": "1",
				"username": "owner",
				"discriminator": "0",
				"primary_guild": {
					"identity_guild_id": "10",
					"identity_enabled": true,
					"tag": "MASH"
				}
			})
			.to_string();
			let (ev, ()) = tokio::join!(
				api.execute(Command::UserSettings {
					user: Id(1),
					request: 8,
					action: Box::new(Action::UpdateClan(ClanEdit {
						identity_guild_id: Some(Id(10)),
						identity_enabled: true,
					})),
				}),
				serve_one(
					&listener,
					"PUT /users/@me/clan",
					Some(json!({"identity_guild_id": "10", "identity_enabled": true})),
					200,
					&clan_user,
				)
			);
			assert!(matches!(
				ev,
				Event::UserSettings {
					request: 8,
					result: Ok(Outcome::ClanUpdated(u))
				} if u.primary_guild.as_deref().map(|c| c.tag.as_str()) == Some("MASH")
			));

			// 5. Per-server profile PATCH /guilds/10/members/@me + GET readback
			let guild_profile_resp = json!({
				"user": {"id": "1", "username": "owner", "discriminator": "0"},
				"user_profile": {},
				"guild_member": {"roles": [], "nick": "ServerNick", "bio": "GuildBio"},
				"guild_member_profile": {
					"guild_id": "10",
					"bio": "GuildBio",
					"pronouns": "they/them",
					"theme_colors": [1118481, 2236962]
				}
			})
			.to_string();
			let server = async {
				serve_one(
					&listener,
					"PATCH /guilds/10/members/@me",
					Some(json!({
						"nick": "ServerNick",
						"bio": "GuildBio",
						"pronouns": "they/them",
						"theme_colors": [1118481, 2236962]
					})),
					200,
					"{}",
				)
				.await;
				serve_one(
					&listener,
					"GET /users/1/profile?with_mutual_guilds=false&with_mutual_friends=false&with_mutual_friends_count=false&guild_id=10",
					None,
					200,
					&guild_profile_resp,
				)
				.await;
			};
			let changes = model::GuildMemberProfileEdit {
				nick: Some(Some("ServerNick".into())),
				bio: Some("GuildBio".into()),
				pronouns: Some("they/them".into()),
				avatar: None,
				banner: None,
				theme_colors: Some(Some([1118481, 2236962])),
			};
			let (ev, ()) = tokio::join!(
				api.execute(Command::UserSettings {
					user: Id(1),
					request: 9,
					action: Box::new(Action::UpdateGuildProfile {
						guild: Id(10),
						changes: Box::new(changes),
					}),
				}),
				server
			);
			let Event::UserSettings {
				request: 9,
				result: Ok(Outcome::GuildProfile(prof)),
			} = ev
			else {
				panic!("expected guild profile outcome")
			};
			let gp = prof.guild.unwrap();
			assert_eq!(gp.nick.as_deref(), Some("ServerNick"));
			assert_eq!(gp.bio, "GuildBio");
			assert_eq!(gp.pronouns, "they/them");
			assert_eq!(gp.theme_colors, Some([1118481, 2236962]));
		})
		.await
		.unwrap();
	}
}
