use std::{
	fmt,
	sync::{Arc, OnceLock},
};
use zeroize::Zeroizing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthState {
	Unauthenticated,
	Authenticating,
	Challenged,
	Authenticated,
	Expired,
	Failed,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Failure {
	#[error("Session expired; authenticated traffic stopped")]
	Expired,
	#[error("Verification challenge unsupported; complete it in an official flow")]
	Challenged,
	#[error(
		"Discord restricted this account; authenticated traffic stopped; check the official client"
	)]
	AccountRestricted,
	#[error("Discord blocked this client request; connection stopped; check the official client")]
	ServiceBlocked,
	#[error("Permission denied")]
	Forbidden,
	#[error("Rate limited; wait for the service cooldown before retrying")]
	RateLimited,
	#[error("Connection failed; no automatic write retry")]
	Network,
	#[error("Outcome unknown; inspect the conversation before a deliberate retry")]
	Ambiguous,
	#[error("Service response rejected or incompatible")]
	Protocol,
	// Only compile-time labels are allowed here, never remote text, IDs or decode errors.
	#[error("{0}")]
	ProtocolAt(&'static str),
	#[error("Safe session capacity exceeded; connection stopped")]
	Capacity,
	// Fixed local labels only; never include remote payloads or account identifiers.
	#[error("{0}")]
	CapacityAt(&'static str),
	#[error("Only an owner-supplied normal-user session is supported")]
	InvalidCredential,
}
impl Failure {
	pub fn protocol_at(self, stage: &'static str) -> Self {
		if self == Self::Protocol {
			Self::ProtocolAt(stage)
		} else {
			self
		}
	}
	pub fn label(self) -> &'static str {
		match self {
			Self::Expired => "Session expired · reconnect explicitly; drafts remain in RAM",
			Self::Challenged => "Security challenge · unsupported here; connection stopped",
			Self::Forbidden => "Permission denied",
			Self::AccountRestricted => {
				"Discord requires account attention · connection stopped; check the official client"
			}
			Self::ServiceBlocked => {
				"Discord blocked this request · connection stopped; check the official client"
			}
			Self::RateLimited => "Rate limited · wait before retrying",
			Self::Network => "Connection failed",
			Self::Ambiguous => "Outcome unknown · check the official client before retrying",
			Self::Protocol => "Unsupported service response",
			Self::ProtocolAt(stage) | Self::CapacityAt(stage) => stage,
			Self::Capacity => "Safe capacity exceeded · connection stopped",
			Self::InvalidCredential => "Invalid session input or bot account rejected",
		}
	}
	pub fn ends_session(self) -> bool {
		matches!(
			self,
			Self::Expired
				| Self::AccountRestricted
				| Self::ServiceBlocked
				| Self::Challenged
				| Self::Capacity
				| Self::CapacityAt(_)
				| Self::InvalidCredential
		)
	}
}
/// Which response ended a session as expired, for the copyable failure report. `source` is a
/// fixed label; `route` keeps only static path words, never IDs, invite codes, queries or
/// remote text. `code` is the response's numeric JSON error code, which tells one 401 from another.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Expiry {
	pub source: &'static str,
	pub code: Option<u32>,
	pub route: Option<Box<str>>,
}
impl fmt::Display for Expiry {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str(self.source)?;
		if let Some(code) = self.code {
			write!(f, " code {code}")?;
		}
		match &self.route {
			Some(route) => write!(f, " on {route}"),
			None => Ok(()),
		}
	}
}
/// Maps a redacted route label to a compile-time constant for structured diagnostics logs,
/// preserving the guarantee that arbitrary wire strings never enter log records.
pub fn route_tag(route: &str) -> &'static str {
	match route {
		"GET /users/@me/settings-proto/1" => "GET /users/@me/settings-proto/1",
		"PATCH /users/@me/settings-proto/1" => "PATCH /users/@me/settings-proto/1",
		"GET /users/@me/settings-proto/2" => "GET /users/@me/settings-proto/2",
		"PATCH /users/@me/settings-proto/2" => "PATCH /users/@me/settings-proto/2",
		"GET /users/@me/connections" => "GET /users/@me/connections",
		"GET /users/@me/connections/spotify/{}/access-token" => {
			"GET /users/@me/connections/spotify/{}/access-token"
		}
		"GET /users/@me/mentions" => "GET /users/@me/mentions",
		"GET /users/@me/relationships" => "GET /users/@me/relationships",
		"GET /users/@me/affinities/guilds" => "GET /users/@me/affinities/guilds",
		"GET /users/@me/guilds/{id}/settings" => "GET /users/@me/guilds/{id}/settings",
		"GET /users/{id}/profile" => "GET /users/{id}/profile",
		"GET /users/@me/notes/{id}" => "GET /users/@me/notes/{id}",
		"GET /channels/{id}/messages" => "GET /channels/{id}/messages",
		"POST /channels/{id}/messages" => "POST /channels/{id}/messages",
		"POST /channels/{id}/typing" => "POST /channels/{id}/typing",
		"GET /channels/{id}/pins" => "GET /channels/{id}/pins",
		"GET /channels/{id}/messages/search" => "GET /channels/{id}/messages/search",
		"GET /guilds/{id}/messages/search" => "GET /guilds/{id}/messages/search",
		"GET /soundboard-default-sounds" => "GET /soundboard-default-sounds",
		"GET /guilds/{id}/soundboard-sounds" => "GET /guilds/{id}/soundboard-sounds",
		"GET /guilds/{id}/scheduled-events" => "GET /guilds/{id}/scheduled-events",
		"GET /applications/detectable" => "GET /applications/detectable",
		"GET /apex/experiments" => "GET /apex/experiments",
		"POST /interactions" => "POST /interactions",
		_ if route.starts_with("GET /users/@me/settings-proto/") => {
			"GET /users/@me/settings-proto/*"
		}
		_ if route.starts_with("PATCH /users/@me/settings-proto/") => {
			"PATCH /users/@me/settings-proto/*"
		}
		_ if route.starts_with("GET /users/@me/connections") => "GET /users/@me/connections*",
		_ if route.starts_with("GET /users/") => "GET /users/*",
		_ if route.starts_with("PATCH /users/") => "PATCH /users/*",
		_ if route.starts_with("GET /channels/") => "GET /channels/*",
		_ if route.starts_with("POST /channels/") => "POST /channels/*",
		_ if route.starts_with("PATCH /channels/") => "PATCH /channels/*",
		_ if route.starts_with("DELETE /channels/") => "DELETE /channels/*",
		_ if route.starts_with("PUT /channels/") => "PUT /channels/*",
		_ if route.starts_with("GET /guilds/") => "GET /guilds/*",
		_ if route.starts_with("POST /guilds/") => "POST /guilds/*",
		_ if route.starts_with("PATCH /guilds/") => "PATCH /guilds/*",
		_ if route.starts_with("DELETE /guilds/") => "DELETE /guilds/*",
		_ if route.starts_with("GET ") => "GET other",
		_ if route.starts_with("POST ") => "POST other",
		_ if route.starts_with("PATCH ") => "PATCH other",
		_ if route.starts_with("PUT ") => "PUT other",
		_ if route.starts_with("DELETE ") => "DELETE other",
		_ => "other",
	}
}
/// Shared between the transports and the app; the first recorded cause wins.
pub type ExpirySlot = Arc<OnceLock<Expiry>>;
/// Intentionally neither Clone nor Serialize. Exposure is limited to transport adapters.
pub struct SessionSecret(Zeroizing<String>);
impl SessionSecret {
	pub fn from_owner_input(value: String) -> Result<Self, Failure> {
		let input = Zeroizing::new(value);
		// Browser storage shows the token JSON-quoted; pasting it verbatim would be rejected as expired.
		let trimmed = input.trim();
		let value = trimmed
			.strip_prefix('"')
			.and_then(|inner| inner.strip_suffix('"'))
			.unwrap_or(trimmed);
		if value.len() < 16
			|| value.len() > 2048
			|| value.starts_with("Bot ")
			|| value.starts_with("Bearer ")
			|| !value.bytes().all(|b| b.is_ascii_graphic())
		{
			return Err(Failure::InvalidCredential);
		}
		Ok(Self(Zeroizing::new(value.to_owned())))
	}
	pub fn expose(&self) -> &str {
		&self.0
	}
}
impl fmt::Debug for SessionSecret {
	fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
		f.write_str("SessionSecret([REDACTED])")
	}
}
#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn secret_is_redacted_and_header_injection_rejected() {
		let contextual = Failure::Protocol.protocol_at("Synthetic stage");
		assert_eq!(contextual.label(), "Synthetic stage");
		let capacity = Failure::CapacityAt("Synthetic capacity limit");
		assert_eq!(capacity.label(), "Synthetic capacity limit");
		assert!(capacity.ends_session());
		for failure in [
			Failure::Expired,
			Failure::Challenged,
			Failure::Forbidden,
			Failure::RateLimited,
			Failure::Network,
			Failure::Capacity,
			capacity,
			contextual,
		] {
			assert_eq!(failure.protocol_at("Other stage"), failure);
		}
		let secret = SessionSecret::from_owner_input("SYNTHETIC_SECRET_MARKER".into()).unwrap();
		assert!(!format!("{secret:?}").contains("SYNTHETIC"));
		for pasted in ["\"SYNTHETIC_SECRET_MARKER\"", " SYNTHETIC_SECRET_MARKER\n"] {
			let secret = SessionSecret::from_owner_input(pasted.into()).unwrap();
			assert_eq!(secret.expose(), "SYNTHETIC_SECRET_MARKER");
		}
		for value in [
			"Bot SYNTHETIC_SECRET",
			"Bearer SYNTHETIC_SECRET",
			"SYNTHETIC\r\nAuthorization: injected",
		] {
			assert!(SessionSecret::from_owner_input(value.into()).is_err());
		}
	}

	#[test]
	fn route_tag_preserves_settings_proto_versions() {
		for route in [
			"GET /users/@me/settings-proto/1",
			"PATCH /users/@me/settings-proto/1",
			"GET /users/@me/settings-proto/2",
			"PATCH /users/@me/settings-proto/2",
		] {
			assert_eq!(route_tag(route), route);
		}
	}
}
