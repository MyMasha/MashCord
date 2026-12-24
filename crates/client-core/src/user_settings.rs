//! Bounded account user settings state: connections, authorized apps, active auth sessions,
//! server tag (clan), per-server profiles, and optional account locale sync.
use crate::{
	Command, State,
	auth::{AuthState, Failure},
};
use model::{
	GuildMemberProfileEdit, Id, UserProfile,
	user_settings::{
		Action, AuthSession, AuthorizedApp, ClanEdit, ConnectionEdit, MAX_AUTH_SESSIONS,
		MAX_AUTHORIZED_APPS, MAX_USER_CONNECTIONS, Outcome, UserConnection, valid_connection_id,
		valid_connection_kind, valid_locale_tag, valid_session_hash,
	},
};

#[derive(Default)]
pub struct ConnectionsState {
	pub items: Option<Vec<UserConnection>>,
	pub loading: bool,
	pub saving: bool,
	pub error: Option<&'static str>,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct AuthorizedAppsState {
	pub items: Option<Vec<AuthorizedApp>>,
	pub loading: bool,
	pub saving: bool,
	pub error: Option<&'static str>,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct AuthSessionsState {
	pub items: Option<Vec<AuthSession>>,
	pub loading: bool,
	pub saving: bool,
	pub error: Option<&'static str>,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct ClanEditorState {
	pub saving: bool,
	pub error: Option<&'static str>,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct OwnGuildProfile {
	pub guild: Option<Id>,
	pub data: Option<UserProfile>,
	pub loading: bool,
	pub saving: bool,
	pub error: Option<&'static str>,
	pub reload_required: bool,
	pending_request: Option<u64>,
	generation: u64,
}

#[derive(Default)]
pub struct LocaleSyncState {
	pub saving: bool,
	pub error: Option<&'static str>,
	pub last_synced: Option<String>,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct UserSettingsState {
	pub connections: ConnectionsState,
	pub authorized_apps: AuthorizedAppsState,
	pub sessions: AuthSessionsState,
	pub clan: ClanEditorState,
	pub guild_profile: OwnGuildProfile,
	pub locale: LocaleSyncState,
	next_request: u64,
}

impl UserSettingsState {
	fn alloc_request(&mut self) -> u64 {
		self.next_request = self.next_request.wrapping_add(1).max(1);
		self.next_request
	}
}

impl State {
	fn user_settings_online(&self) -> Option<Id> {
		let user = self.user.as_ref()?.id;
		if user.0 == 0 {
			return None;
		}
		if !self.demo && (self.auth != AuthState::Authenticated || !self.gateway_connected) {
			return None;
		}
		Some(user)
	}

	pub fn load_connections(&mut self) -> Option<Command> {
		if self.user_settings.connections.loading || self.user_settings.connections.saving {
			return None;
		}
		let Some(user) = self.user_settings_online() else {
			self.user_settings.connections.error =
				Some("Connect to Discord to load linked accounts");
			return None;
		};
		let request = self.user_settings.alloc_request();
		self.user_settings.connections.loading = true;
		self.user_settings.connections.error = None;
		self.user_settings.connections.pending_request = Some(request);
		Some(Command::UserSettings {
			user,
			request,
			action: Box::new(Action::LoadConnections),
		})
	}

	pub fn update_connection(
		&mut self,
		kind: String,
		id: String,
		edit: ConnectionEdit,
	) -> Option<Command> {
		if self.user_settings.connections.loading || self.user_settings.connections.saving {
			return None;
		}
		if !valid_connection_kind(&kind) || !valid_connection_id(&id) || !edit.valid() {
			self.user_settings.connections.error = Some("Connection change is invalid");
			return None;
		}
		let Some(user) = self.user_settings_online() else {
			self.user_settings.connections.error =
				Some("Connect to Discord to update linked accounts");
			return None;
		};
		let request = self.user_settings.alloc_request();
		self.user_settings.connections.saving = true;
		self.user_settings.connections.error = None;
		self.user_settings.connections.pending_request = Some(request);
		Some(Command::UserSettings {
			user,
			request,
			action: Box::new(Action::UpdateConnection { kind, id, edit }),
		})
	}

	pub fn delete_connection(&mut self, kind: String, id: String) -> Option<Command> {
		if self.user_settings.connections.loading || self.user_settings.connections.saving {
			return None;
		}
		if !valid_connection_kind(&kind) || !valid_connection_id(&id) {
			self.user_settings.connections.error = Some("Connection identifier is invalid");
			return None;
		}
		let Some(user) = self.user_settings_online() else {
			self.user_settings.connections.error = Some("Connect to Discord to unlink accounts");
			return None;
		};
		let request = self.user_settings.alloc_request();
		self.user_settings.connections.saving = true;
		self.user_settings.connections.error = None;
		self.user_settings.connections.pending_request = Some(request);
		Some(Command::UserSettings {
			user,
			request,
			action: Box::new(Action::DeleteConnection { kind, id }),
		})
	}

	pub fn load_authorized_apps(&mut self) -> Option<Command> {
		if self.user_settings.authorized_apps.loading || self.user_settings.authorized_apps.saving {
			return None;
		}
		let Some(user) = self.user_settings_online() else {
			self.user_settings.authorized_apps.error =
				Some("Connect to Discord to load authorized apps");
			return None;
		};
		let request = self.user_settings.alloc_request();
		self.user_settings.authorized_apps.loading = true;
		self.user_settings.authorized_apps.error = None;
		self.user_settings.authorized_apps.pending_request = Some(request);
		Some(Command::UserSettings {
			user,
			request,
			action: Box::new(Action::LoadAuthorizedApps),
		})
	}

	pub fn deauthorize_app(&mut self, id: Id) -> Option<Command> {
		if self.user_settings.authorized_apps.loading || self.user_settings.authorized_apps.saving {
			return None;
		}
		if id.0 == 0 {
			self.user_settings.authorized_apps.error = Some("Authorized app ID is invalid");
			return None;
		}
		let Some(user) = self.user_settings_online() else {
			self.user_settings.authorized_apps.error =
				Some("Connect to Discord to deauthorize apps");
			return None;
		};
		let request = self.user_settings.alloc_request();
		self.user_settings.authorized_apps.saving = true;
		self.user_settings.authorized_apps.error = None;
		self.user_settings.authorized_apps.pending_request = Some(request);
		Some(Command::UserSettings {
			user,
			request,
			action: Box::new(Action::DeauthorizeApp { id }),
		})
	}

	pub fn load_auth_sessions(&mut self) -> Option<Command> {
		if self.user_settings.sessions.loading || self.user_settings.sessions.saving {
			return None;
		}
		let Some(user) = self.user_settings_online() else {
			self.user_settings.sessions.error = Some("Connect to Discord to load active devices");
			return None;
		};
		let request = self.user_settings.alloc_request();
		self.user_settings.sessions.loading = true;
		self.user_settings.sessions.error = None;
		self.user_settings.sessions.pending_request = Some(request);
		Some(Command::UserSettings {
			user,
			request,
			action: Box::new(Action::LoadSessions),
		})
	}

	pub fn logout_auth_sessions(&mut self, session_id_hashes: Vec<String>) -> Option<Command> {
		if self.user_settings.sessions.loading || self.user_settings.sessions.saving {
			return None;
		}
		if session_id_hashes.is_empty()
			|| session_id_hashes.len() > MAX_AUTH_SESSIONS
			|| session_id_hashes.iter().any(|h| !valid_session_hash(h))
		{
			self.user_settings.sessions.error = Some("Session selection is invalid");
			return None;
		}
		let Some(user) = self.user_settings_online() else {
			self.user_settings.sessions.error = Some("Connect to Discord to log out devices");
			return None;
		};
		let request = self.user_settings.alloc_request();
		self.user_settings.sessions.saving = true;
		self.user_settings.sessions.error = None;
		self.user_settings.sessions.pending_request = Some(request);
		Some(Command::UserSettings {
			user,
			request,
			action: Box::new(Action::LogoutSessions { session_id_hashes }),
		})
	}

	pub fn update_clan(&mut self, edit: ClanEdit) -> Option<Command> {
		if self.user_settings.clan.saving {
			return None;
		}
		if !edit.valid() {
			self.user_settings.clan.error = Some("Server tag selection is invalid");
			return None;
		}
		let Some(user) = self.user_settings_online() else {
			self.user_settings.clan.error = Some("Connect to Discord to update server tag");
			return None;
		};
		let request = self.user_settings.alloc_request();
		self.user_settings.clan.saving = true;
		self.user_settings.clan.error = None;
		self.user_settings.clan.pending_request = Some(request);
		Some(Command::UserSettings {
			user,
			request,
			action: Box::new(Action::UpdateClan(edit)),
		})
	}

	pub fn can_save_own_guild_profile(&self, guild: Id) -> bool {
		guild.0 != 0
			&& self.guild(guild).is_some()
			&& self.user_settings_online().is_some()
			&& !self.user_settings.guild_profile.loading
			&& !self.user_settings.guild_profile.saving
			&& !self.user_settings.guild_profile.reload_required
			&& self.user_settings.guild_profile.generation == self.generation
			&& self.user_settings.guild_profile.guild == Some(guild)
			&& self
				.user_settings
				.guild_profile
				.data
				.as_ref()
				.is_some_and(|data| {
					!data.limited
						&& self
							.user
							.as_ref()
							.is_some_and(|user| user.id == data.user.id)
						&& data.guild.as_ref().is_some_and(|gp| gp.guild == guild)
				})
	}

	pub fn load_own_guild_profile(&mut self, guild: Id) -> Option<Command> {
		if self.user_settings.guild_profile.loading || self.user_settings.guild_profile.saving {
			return None;
		}
		if guild.0 == 0 || self.guild(guild).is_none() {
			self.user_settings.guild_profile.error = Some("Selected server is unavailable");
			return None;
		}
		let Some(user) = self.user_settings_online() else {
			self.user_settings.guild_profile.error = Some("Reconnect to load your server profile");
			return None;
		};
		let data = if self.user_settings.guild_profile.guild == Some(guild)
			&& self.user_settings.guild_profile.generation == self.generation
		{
			self.user_settings.guild_profile.data.take()
		} else {
			None
		};
		let request = self.user_settings.alloc_request();
		self.user_settings.guild_profile = OwnGuildProfile {
			guild: Some(guild),
			data,
			loading: true,
			saving: false,
			error: None,
			reload_required: true,
			pending_request: Some(request),
			generation: self.generation,
		};
		Some(Command::UserSettings {
			user,
			request,
			action: Box::new(Action::LoadGuildProfile { guild }),
		})
	}

	pub fn save_own_guild_profile(
		&mut self,
		guild: Id,
		changes: GuildMemberProfileEdit,
	) -> Option<Command> {
		if !self.can_save_own_guild_profile(guild) || changes == GuildMemberProfileEdit::default() {
			return None;
		}
		if !changes.valid() {
			self.user_settings.guild_profile.error =
				Some("Server profile changes are invalid or exceed safe limits");
			return None;
		}
		let user = self.user_settings_online()?;
		let request = self.user_settings.alloc_request();
		self.user_settings.guild_profile.saving = true;
		self.user_settings.guild_profile.error = None;
		self.user_settings.guild_profile.pending_request = Some(request);
		Some(Command::UserSettings {
			user,
			request,
			action: Box::new(Action::UpdateGuildProfile {
				guild,
				changes: Box::new(changes),
			}),
		})
	}

	pub fn clear_own_guild_profile(&mut self) {
		if self.user_settings.guild_profile.saving {
			return;
		}
		self.user_settings.guild_profile = OwnGuildProfile::default();
	}

	pub fn sync_account_locale(&mut self, locale: String) -> Option<Command> {
		if self.user_settings.locale.saving {
			return None;
		}
		if !valid_locale_tag(&locale) {
			self.user_settings.locale.error = Some("Display language tag is invalid");
			return None;
		}
		let Some(user) = self.user_settings_online() else {
			self.user_settings.locale.error = Some("Connect to Discord to sync language");
			return None;
		};
		let request = self.user_settings.alloc_request();
		self.user_settings.locale.saving = true;
		self.user_settings.locale.error = None;
		self.user_settings.locale.pending_request = Some(request);
		Some(Command::UserSettings {
			user,
			request,
			action: Box::new(Action::SetLocale { locale }),
		})
	}

	pub(crate) fn reject_user_settings(&mut self, request: u64) {
		const MSG: &str = "Settings request was not queued; try again";
		if self.user_settings.connections.pending_request == Some(request) {
			self.user_settings.connections.pending_request = None;
			self.user_settings.connections.loading = false;
			self.user_settings.connections.saving = false;
			self.user_settings.connections.error = Some(MSG);
		}
		if self.user_settings.authorized_apps.pending_request == Some(request) {
			self.user_settings.authorized_apps.pending_request = None;
			self.user_settings.authorized_apps.loading = false;
			self.user_settings.authorized_apps.saving = false;
			self.user_settings.authorized_apps.error = Some(MSG);
		}
		if self.user_settings.sessions.pending_request == Some(request) {
			self.user_settings.sessions.pending_request = None;
			self.user_settings.sessions.loading = false;
			self.user_settings.sessions.saving = false;
			self.user_settings.sessions.error = Some(MSG);
		}
		if self.user_settings.clan.pending_request == Some(request) {
			self.user_settings.clan.pending_request = None;
			self.user_settings.clan.saving = false;
			self.user_settings.clan.error = Some(MSG);
		}
		if self.user_settings.guild_profile.pending_request == Some(request) {
			self.user_settings.guild_profile.pending_request = None;
			self.user_settings.guild_profile.loading = false;
			self.user_settings.guild_profile.saving = false;
			self.user_settings.guild_profile.error = Some(MSG);
		}
		if self.user_settings.locale.pending_request == Some(request) {
			self.user_settings.locale.pending_request = None;
			self.user_settings.locale.saving = false;
			self.user_settings.locale.error = Some(MSG);
		}
	}

	pub(crate) fn invalidate_user_settings(&mut self, failure: Option<Failure>) {
		let label = failure.map(Failure::label);
		self.user_settings.connections.pending_request = None;
		self.user_settings.connections.loading = false;
		self.user_settings.connections.saving = false;
		self.user_settings.connections.items = None;
		self.user_settings.connections.error = label;

		self.user_settings.authorized_apps.pending_request = None;
		self.user_settings.authorized_apps.loading = false;
		self.user_settings.authorized_apps.saving = false;
		self.user_settings.authorized_apps.items = None;
		self.user_settings.authorized_apps.error = label;

		self.user_settings.sessions.pending_request = None;
		self.user_settings.sessions.loading = false;
		self.user_settings.sessions.saving = false;
		self.user_settings.sessions.items = None;
		self.user_settings.sessions.error = label;

		self.user_settings.clan.pending_request = None;
		self.user_settings.clan.saving = false;
		self.user_settings.clan.error = label;

		if self.user_settings.guild_profile.loading
			|| self.user_settings.guild_profile.saving
			|| self.user_settings.guild_profile.data.is_some()
		{
			self.user_settings.guild_profile.error =
				label.or(Some(if self.user_settings.guild_profile.saving {
					"Save interrupted; reload your server profile before saving again"
				} else {
					"Server profile is no longer current; reconnect and reload"
				}));
		}
		self.user_settings.guild_profile.pending_request = None;
		self.user_settings.guild_profile.loading = false;
		self.user_settings.guild_profile.saving = false;
		self.user_settings.guild_profile.reload_required = true;

		self.user_settings.locale.pending_request = None;
		self.user_settings.locale.saving = false;
		self.user_settings.locale.error = label;
	}

	pub(crate) fn apply_user_settings(&mut self, request: u64, result: Result<Outcome, Failure>) {
		if let Err(failure) = &result
			&& failure.ends_session()
			&& *failure != Failure::Capacity
		{
			self.fail(*failure);
			return;
		}
		if self.user_settings.connections.pending_request == Some(request) {
			self.user_settings.connections.pending_request = None;
			self.user_settings.connections.loading = false;
			self.user_settings.connections.saving = false;
			match result {
				Ok(Outcome::Connections(items))
					if items.len() <= MAX_USER_CONNECTIONS
						&& items.iter().all(UserConnection::valid) =>
				{
					self.user_settings.connections.items = Some(items);
					self.user_settings.connections.error = None;
				}
				Ok(Outcome::ConnectionUpdated(updated)) if updated.valid() => {
					if let Some(items) = self.user_settings.connections.items.as_mut() {
						if let Some(existing) = items
							.iter_mut()
							.find(|c| c.kind == updated.kind && c.id == updated.id)
						{
							*existing = updated;
						} else if items.len() < MAX_USER_CONNECTIONS {
							items.push(updated);
						}
					}
					self.user_settings.connections.error = None;
				}
				Ok(Outcome::ConnectionDeleted { kind, id }) => {
					if let Some(items) = self.user_settings.connections.items.as_mut() {
						items.retain(|c| !(c.kind == kind && c.id == id));
					}
					self.user_settings.connections.error = None;
				}
				Err(failure) => self.user_settings.connections.error = Some(failure.label()),
				Ok(_) => {
					self.user_settings.connections.error =
						Some("Connections response was invalid or too large");
				}
			}
			return;
		}
		if self.user_settings.authorized_apps.pending_request == Some(request) {
			self.user_settings.authorized_apps.pending_request = None;
			self.user_settings.authorized_apps.loading = false;
			self.user_settings.authorized_apps.saving = false;
			match result {
				Ok(Outcome::AuthorizedApps(items))
					if items.len() <= MAX_AUTHORIZED_APPS
						&& items.iter().all(AuthorizedApp::valid) =>
				{
					self.user_settings.authorized_apps.items = Some(items);
					self.user_settings.authorized_apps.error = None;
				}
				Ok(Outcome::AppDeauthorized { id }) => {
					if let Some(items) = self.user_settings.authorized_apps.items.as_mut() {
						items.retain(|app| app.id != id);
					}
					self.user_settings.authorized_apps.error = None;
				}
				Err(failure) => self.user_settings.authorized_apps.error = Some(failure.label()),
				Ok(_) => {
					self.user_settings.authorized_apps.error =
						Some("Authorized apps response was invalid or too large");
				}
			}
			return;
		}
		if self.user_settings.sessions.pending_request == Some(request) {
			self.user_settings.sessions.pending_request = None;
			self.user_settings.sessions.loading = false;
			self.user_settings.sessions.saving = false;
			match result {
				Ok(Outcome::Sessions(items))
					if items.len() <= MAX_AUTH_SESSIONS && items.iter().all(AuthSession::valid) =>
				{
					self.user_settings.sessions.items = Some(items);
					self.user_settings.sessions.error = None;
				}
				Ok(Outcome::SessionsLoggedOut { session_id_hashes }) => {
					if let Some(items) = self.user_settings.sessions.items.as_mut() {
						items.retain(|s| !session_id_hashes.contains(&s.id_hash));
					}
					self.user_settings.sessions.error = None;
				}
				Err(failure) => self.user_settings.sessions.error = Some(failure.label()),
				Ok(_) => {
					self.user_settings.sessions.error =
						Some("Active sessions response was invalid or too large");
				}
			}
			return;
		}
		if self.user_settings.clan.pending_request == Some(request) {
			self.user_settings.clan.pending_request = None;
			self.user_settings.clan.saving = false;
			match result {
				Ok(Outcome::ClanUpdated(user))
					if self.user.as_ref().is_some_and(|own| own.id == user.id) =>
				{
					let clan = user.primary_guild.as_deref().cloned();
					if self.refresh_own_user(&user) {
						if let Some(profile) = self.own_profile.data.as_mut() {
							profile.clan = clan.clone();
							profile.user.primary_guild = user.primary_guild.clone();
						}
						if let Some(profile) = self.user_settings.guild_profile.data.as_mut() {
							profile.clan = clan;
							profile.user.primary_guild = user.primary_guild;
						}
						self.user_settings.clan.error = None;
					} else {
						self.user_settings.clan.error =
							Some("Updated profile metadata exceeds safe capacity");
					}
				}
				Err(failure) => self.user_settings.clan.error = Some(failure.label()),
				Ok(_) => {
					self.user_settings.clan.error =
						Some("Server tag update could not be confirmed");
				}
			}
			return;
		}
		if self.user_settings.guild_profile.pending_request == Some(request) {
			self.user_settings.guild_profile.pending_request = None;
			let saving = self.user_settings.guild_profile.saving;
			let expected_guild = self.user_settings.guild_profile.guild;
			let generation_ok = self.user_settings.guild_profile.generation == self.generation;
			self.user_settings.guild_profile.loading = false;
			self.user_settings.guild_profile.saving = false;
			if !generation_ok {
				return;
			}
			match result {
				Ok(Outcome::GuildProfile(data))
					if self.user.as_ref().is_some_and(|own| own.id == data.user.id)
						&& data
							.guild
							.as_ref()
							.is_some_and(|gp| Some(gp.guild) == expected_guild)
						&& data.valid() =>
				{
					self.profile_cache.forget(data.user.id);
					self.preload.profiles.touch(None);
					if self
						.profile
						.as_ref()
						.is_some_and(|view| view.user == data.user.id)
					{
						self.clear_profile();
					}
					self.user_settings.guild_profile.error = data
						.limited
						.then_some("Full server profile unavailable; editing is disabled");
					self.user_settings.guild_profile.reload_required = data.limited;
					self.user_settings.guild_profile.data = Some(*data);
				}
				Err(failure) => {
					self.user_settings.guild_profile.reload_required = true;
					self.user_settings.guild_profile.error = Some(if saving {
						"Server profile save could not be confirmed; reload before saving again"
					} else {
						failure.label()
					});
				}
				Ok(_) => {
					self.user_settings.guild_profile.reload_required = true;
					self.user_settings.guild_profile.error =
						Some("Server profile response was invalid or too large");
				}
			}
			return;
		}
		if self.user_settings.locale.pending_request == Some(request) {
			self.user_settings.locale.pending_request = None;
			self.user_settings.locale.saving = false;
			match result {
				Ok(Outcome::LocaleUpdated(locale)) => {
					self.user_settings.locale.last_synced = Some(locale);
					self.user_settings.locale.error = None;
				}
				Err(failure) => self.user_settings.locale.error = Some(failure.label()),
				Ok(_) => {
					self.user_settings.locale.error =
						Some("Account language update could not be confirmed");
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Envelope, Event};

	fn authed_state() -> State {
		State {
			auth: AuthState::Authenticated,
			gateway_connected: true,
			user: Some(model::User {
				id: Id(1),
				name: "Owner".into(),
				avatar: None,
				webhook: false,
				kind: model::AccountKind::Human,
				discriminator: 0,
				primary_guild: None,
				cosmetics: None,
			}),
			guilds: vec![model::Guild {
				id: Id(10),
				name: "Guild".into(),
				icon: None,
				banner: None,
				emojis: None,
				stickers: None,
				default_message_notifications: None,
			}],
			..State::default()
		}
	}

	#[test]
	fn connections_apps_sessions_and_locale_track_requests_and_reject_stale_events() {
		let mut state = authed_state();

		let Command::UserSettings { request, .. } = state.load_connections().unwrap() else {
			panic!()
		};
		// Stale request is ignored.
		state.apply(Envelope {
			generation: state.generation,
			event: Event::UserSettings {
				request: request + 99,
				result: Ok(Outcome::Connections(vec![])),
			},
		});
		assert!(state.user_settings.connections.loading);

		let conn = UserConnection {
			id: "sp_1".into(),
			kind: "spotify".into(),
			name: "Owner".into(),
			verified: true,
			visibility: 1,
			show_activity: true,
			friend_sync: false,
			metadata_visibility: 1,
		};
		state.apply(Envelope {
			generation: state.generation,
			event: Event::UserSettings {
				request,
				result: Ok(Outcome::Connections(vec![conn.clone()])),
			},
		});
		assert!(!state.user_settings.connections.loading);
		assert_eq!(
			state
				.user_settings
				.connections
				.items
				.as_ref()
				.unwrap()
				.len(),
			1
		);

		let Command::UserSettings { request, .. } = state
			.delete_connection("spotify".into(), "sp_1".into())
			.unwrap()
		else {
			panic!()
		};
		state.apply(Envelope {
			generation: state.generation,
			event: Event::UserSettings {
				request,
				result: Ok(Outcome::ConnectionDeleted {
					kind: "spotify".into(),
					id: "sp_1".into(),
				}),
			},
		});
		assert!(
			state
				.user_settings
				.connections
				.items
				.as_ref()
				.unwrap()
				.is_empty()
		);

		let cmd = state.load_auth_sessions().unwrap();
		assert!(state.user_settings.sessions.loading);
		state.command_rejected(cmd);
		assert!(!state.user_settings.sessions.loading);
		assert!(state.user_settings.sessions.error.is_some());

		let Command::UserSettings { request, .. } = state.sync_account_locale("fr".into()).unwrap()
		else {
			panic!()
		};
		state.apply(Envelope {
			generation: state.generation,
			event: Event::UserSettings {
				request,
				result: Ok(Outcome::LocaleUpdated("fr".into())),
			},
		});
		assert_eq!(
			state.user_settings.locale.last_synced.as_deref(),
			Some("fr")
		);
	}
}
