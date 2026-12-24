//! Wire decoders and encoders for account user settings REST endpoints:
//! connections, OAuth2 authorized apps, active auth sessions, and server tag (clan).
use crate::{DecodeError, Timestamp, lossy};
use model::{
	Id,
	user_settings::{
		AuthSession, AuthorizedApp, ClanEdit, ConnectionEdit, MAX_APP_SCOPES, MAX_AUTH_SESSIONS,
		MAX_AUTHORIZED_APPS, MAX_USER_CONNECTIONS, UserConnection, valid_connection_id,
		valid_connection_kind, valid_session_hash,
	},
};
use serde::Deserialize;

pub const MAX_USER_SETTINGS_WIRE: usize = 256 * 1024;
pub const MAX_PROFILE_BANNER_RAW_BYTES: usize = 1024 * 1024;

/// Encodes a bounded raw image buffer (`png`, `jpeg`, `webp`, or `gif`, <= 1 MiB) as a
/// validated profile banner data URI.
pub fn banner_data_uri(bytes: &[u8], mime: &str) -> Option<String> {
	use base64::{Engine as _, engine::general_purpose::STANDARD};
	if bytes.is_empty()
		|| bytes.len() > MAX_PROFILE_BANNER_RAW_BYTES
		|| !matches!(
			mime,
			"image/png" | "image/jpeg" | "image/webp" | "image/gif"
		) {
		return None;
	}
	let mut uri = format!("data:{mime};base64,{}", STANDARD.encode(bytes));
	uri.shrink_to_fit();
	model::valid_banner_uri(&uri).then_some(uri)
}

fn clean_text(raw: String, max_chars: usize, max_bytes: usize) -> String {
	let mut out = String::new();
	for ch in raw.chars().take(max_chars) {
		let ch = if ch.is_control() { ' ' } else { ch };
		if out.len() + ch.len_utf8() > max_bytes {
			break;
		}
		out.push(ch);
	}
	out.trim().to_owned()
}

#[derive(Deserialize)]
struct ConnectionDto {
	id: String,
	#[serde(rename = "type")]
	kind: String,
	#[serde(default, deserialize_with = "lossy::null_default")]
	name: String,
	#[serde(default, deserialize_with = "lossy::null_default")]
	verified: bool,
	#[serde(default, deserialize_with = "lossy::null_default")]
	visibility: u8,
	#[serde(default, deserialize_with = "lossy::null_default")]
	show_activity: bool,
	#[serde(default, deserialize_with = "lossy::null_default")]
	friend_sync: bool,
	#[serde(default, deserialize_with = "lossy::null_default")]
	metadata_visibility: u8,
}

impl ConnectionDto {
	fn into_model(self) -> Result<UserConnection, DecodeError> {
		let kind = self.kind.to_ascii_lowercase();
		if !valid_connection_kind(&kind) || !valid_connection_id(&self.id) {
			return Err(DecodeError);
		}
		let connection = UserConnection {
			id: self.id,
			kind,
			name: clean_text(self.name, 128, 512),
			verified: self.verified,
			visibility: u8::from(self.visibility != 0),
			show_activity: self.show_activity,
			friend_sync: self.friend_sync,
			metadata_visibility: u8::from(self.metadata_visibility != 0),
		};
		if !connection.valid() {
			return Err(DecodeError);
		}
		Ok(connection)
	}
}

/// Decodes `GET /users/@me/connections` into a bounded list of linked accounts.
pub fn decode_connections(bytes: &[u8]) -> Result<Vec<UserConnection>, DecodeError> {
	if bytes.len() > MAX_USER_SETTINGS_WIRE {
		return Err(DecodeError);
	}
	let raw: Vec<ConnectionDto> = serde_json::from_slice(bytes).map_err(|_| DecodeError)?;
	if raw.len() > MAX_USER_CONNECTIONS {
		return Err(DecodeError);
	}
	let mut connections = Vec::with_capacity(raw.len());
	for dto in raw {
		connections.push(dto.into_model()?);
	}
	connections.shrink_to_fit();
	Ok(connections)
}

/// Decodes a single connection returned by `PATCH /users/@me/connections/{kind}/{id}`.
pub fn decode_connection(bytes: &[u8]) -> Result<UserConnection, DecodeError> {
	if bytes.len() > MAX_USER_SETTINGS_WIRE {
		return Err(DecodeError);
	}
	let dto: ConnectionDto = serde_json::from_slice(bytes).map_err(|_| DecodeError)?;
	dto.into_model()
}

/// Encodes partial toggles for `PATCH /users/@me/connections/{kind}/{id}`.
pub fn encode_connection_edit(edit: &ConnectionEdit) -> Result<serde_json::Value, DecodeError> {
	if !edit.valid() {
		return Err(DecodeError);
	}
	let mut map = serde_json::Map::new();
	if let Some(visibility) = edit.visibility {
		map.insert("visibility".into(), serde_json::json!(visibility));
	}
	if let Some(show_activity) = edit.show_activity {
		map.insert("show_activity".into(), serde_json::json!(show_activity));
	}
	if let Some(friend_sync) = edit.friend_sync {
		map.insert("friend_sync".into(), serde_json::json!(friend_sync));
	}
	if let Some(metadata_visibility) = edit.metadata_visibility {
		map.insert(
			"metadata_visibility".into(),
			serde_json::json!(metadata_visibility),
		);
	}
	Ok(serde_json::Value::Object(map))
}

#[derive(Deserialize)]
struct OAuthTokenDto {
	id: Id,
	application: OAuthAppDto,
	#[serde(default)]
	scopes: Vec<String>,
}

#[derive(Deserialize)]
struct OAuthAppDto {
	id: Id,
	#[serde(default, deserialize_with = "lossy::null_default")]
	name: String,
	#[serde(default)]
	icon: Option<String>,
	#[serde(default, deserialize_with = "lossy::null_default")]
	description: String,
}

/// Decodes `GET /oauth2/tokens` into a bounded list of authorized applications.
pub fn decode_authorized_apps(bytes: &[u8]) -> Result<Vec<AuthorizedApp>, DecodeError> {
	if bytes.len() > MAX_USER_SETTINGS_WIRE {
		return Err(DecodeError);
	}
	let raw: Vec<OAuthTokenDto> = serde_json::from_slice(bytes).map_err(|_| DecodeError)?;
	let mut apps = Vec::with_capacity(raw.len().min(MAX_AUTHORIZED_APPS));
	for dto in raw.into_iter().take(MAX_AUTHORIZED_APPS) {
		if dto.id.0 == 0 || dto.application.id.0 == 0 {
			return Err(DecodeError);
		}
		let scopes: Vec<String> = dto
			.scopes
			.into_iter()
			.filter(|s| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_graphic()))
			.take(MAX_APP_SCOPES)
			.collect();
		let app = AuthorizedApp {
			id: dto.id,
			application_id: dto.application.id,
			name: clean_text(dto.application.name, 128, 512),
			icon: dto
				.application
				.icon
				.filter(|hash| model::valid_avatar_hash(hash)),
			description: clean_text(dto.application.description, 512, 2048),
			scopes,
		};
		if !app.valid() {
			return Err(DecodeError);
		}
		apps.push(app);
	}
	apps.shrink_to_fit();
	Ok(apps)
}

#[derive(Deserialize)]
struct AuthSessionsEnvelope {
	#[serde(default)]
	user_sessions: Vec<AuthSessionDto>,
}

#[derive(Deserialize)]
struct AuthSessionDto {
	id_hash: String,
	#[serde(default, deserialize_with = "lossy::null_default")]
	approx_last_used_time: String,
	#[serde(default)]
	client_info: Option<ClientInfoDto>,
	#[serde(default, deserialize_with = "lossy::null_default")]
	current: bool,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct ClientInfoDto {
	#[serde(deserialize_with = "lossy::null_default")]
	os: String,
	#[serde(deserialize_with = "lossy::null_default")]
	platform: String,
	#[serde(deserialize_with = "lossy::null_default")]
	location: String,
}

/// Decodes `GET /auth/sessions` into a bounded list of active sessions.
pub fn decode_auth_sessions(bytes: &[u8]) -> Result<Vec<AuthSession>, DecodeError> {
	if bytes.len() > MAX_USER_SETTINGS_WIRE {
		return Err(DecodeError);
	}
	let envelope: AuthSessionsEnvelope = serde_json::from_slice(bytes).map_err(|_| DecodeError)?;
	if envelope.user_sessions.len() > MAX_AUTH_SESSIONS {
		return Err(DecodeError);
	}
	let mut sessions = Vec::with_capacity(envelope.user_sessions.len());
	for dto in envelope.user_sessions {
		if !valid_session_hash(&dto.id_hash) {
			return Err(DecodeError);
		}
		let info = dto.client_info.unwrap_or_default();
		let approx_last_used_time = if dto.approx_last_used_time.len() <= 64
			&& Timestamp::parse(&dto.approx_last_used_time).is_ok()
		{
			dto.approx_last_used_time
		} else {
			String::new()
		};
		let session = AuthSession {
			id_hash: dto.id_hash,
			os: clean_text(info.os, 64, 128),
			platform: clean_text(info.platform, 64, 128),
			location: clean_text(info.location, 128, 256),
			approx_last_used_time,
			current: dto.current,
		};
		if !session.valid() {
			return Err(DecodeError);
		}
		sessions.push(session);
	}
	sessions.shrink_to_fit();
	Ok(sessions)
}

/// Encodes `POST /auth/sessions/logout` JSON body (`{ "session_id_hashes": [...] }`).
pub fn encode_logout_sessions(hashes: &[String]) -> Result<serde_json::Value, DecodeError> {
	if hashes.is_empty()
		|| hashes.len() > MAX_AUTH_SESSIONS
		|| hashes.iter().any(|h| !valid_session_hash(h))
	{
		return Err(DecodeError);
	}
	Ok(serde_json::json!({ "session_id_hashes": hashes }))
}

/// Encodes `PUT /users/@me/clan` JSON body (`{ "identity_guild_id": ..., "identity_enabled": ... }`).
pub fn encode_clan_edit(edit: &ClanEdit) -> Result<serde_json::Value, DecodeError> {
	if !edit.valid() {
		return Err(DecodeError);
	}
	Ok(serde_json::json!({
		"identity_guild_id": edit.identity_guild_id,
		"identity_enabled": edit.identity_enabled,
	}))
}

#[cfg(test)]
mod tests {
	use super::*;
	use serde_json::json;

	#[test]
	fn connections_decode_and_reject_traversal_or_oversized_payloads() {
		let wire = json!([
			{
				"id": "spotify_123",
				"type": "spotify",
				"name": "Alice\nMusic",
				"verified": true,
				"visibility": 1,
				"show_activity": true,
				"friend_sync": false,
				"metadata_visibility": 1
			}
		])
		.to_string();
		let list = decode_connections(wire.as_bytes()).unwrap();
		assert_eq!(list.len(), 1);
		assert_eq!(list[0].id, "spotify_123");
		assert_eq!(list[0].kind, "spotify");
		assert_eq!(list[0].name, "Alice Music");
		assert!(list[0].verified && list[0].show_activity && !list[0].friend_sync);
		assert_eq!((list[0].visibility, list[0].metadata_visibility), (1, 1));

		let bad = json!([{"id": "../evil", "type": "spotify", "name": "x"}]).to_string();
		assert!(decode_connections(bad.as_bytes()).is_err());

		let too_many: Vec<_> = (0..=MAX_USER_CONNECTIONS)
			.map(|i| json!({"id": format!("c{i}"), "type": "github", "name": "u"}))
			.collect();
		assert!(decode_connections(json!(too_many).to_string().as_bytes()).is_err());
		assert!(decode_connections(&vec![b' '; MAX_USER_SETTINGS_WIRE + 1]).is_err());

		assert!(encode_connection_edit(&ConnectionEdit::default()).is_err());
		assert_eq!(
			encode_connection_edit(&ConnectionEdit {
				visibility: Some(1),
				show_activity: Some(false),
				..Default::default()
			})
			.unwrap(),
			json!({"visibility": 1, "show_activity": false})
		);
	}

	#[test]
	fn authorized_apps_decode_and_bound_scopes_and_icons() {
		let wire = json!([
			{
				"id": "101",
				"application": {
					"id": "202",
					"name": "Cool Bot",
					"icon": "0123456789abcdef0123456789abcdef",
					"description": "Helps moderate servers"
				},
				"scopes": ["identify", "guilds", "bad scope with spaces"]
			}
		])
		.to_string();
		let apps = decode_authorized_apps(wire.as_bytes()).unwrap();
		assert_eq!(apps.len(), 1);
		assert_eq!(apps[0].id, Id(101));
		assert_eq!(apps[0].application_id, Id(202));
		assert_eq!(apps[0].scopes, vec!["identify", "guilds"]);
		assert!(apps[0].icon_key().is_some());

		let bad = json!([{"id": "0", "application": {"id": "202", "name": "Bad"}}]).to_string();
		assert!(decode_authorized_apps(bad.as_bytes()).is_err());
	}

	#[test]
	fn auth_sessions_and_clan_encode_decode_cleanly() {
		let wire = json!({
			"user_sessions": [
				{
					"id_hash": "YWJjZGVmMTIzNDU2",
					"approx_last_used_time": "2026-03-01T12:00:00Z",
					"client_info": {
						"os": "Windows",
						"platform": "Discord Client",
						"location": "Paris, France"
					},
					"current": true
				}
			]
		})
		.to_string();
		let sessions = decode_auth_sessions(wire.as_bytes()).unwrap();
		assert_eq!(sessions.len(), 1);
		assert_eq!(sessions[0].os, "Windows");
		assert_eq!(sessions[0].location, "Paris, France");
		assert!(sessions[0].current);
		assert_eq!(sessions[0].approx_last_used_time, "2026-03-01T12:00:00Z");

		assert!(encode_logout_sessions(&[]).is_err());
		assert!(encode_logout_sessions(&["bad hash".into()]).is_err());
		assert_eq!(
			encode_logout_sessions(&["YWJjZGVmMTIzNDU2".into()]).unwrap(),
			json!({"session_id_hashes": ["YWJjZGVmMTIzNDU2"]})
		);

		assert_eq!(
			encode_clan_edit(&ClanEdit {
				identity_guild_id: Some(Id(42)),
				identity_enabled: true,
			})
			.unwrap(),
			json!({"identity_guild_id": "42", "identity_enabled": true})
		);
		assert!(
			encode_clan_edit(&ClanEdit {
				identity_guild_id: Some(Id(0)),
				identity_enabled: true,
			})
			.is_err()
		);
	}
}
