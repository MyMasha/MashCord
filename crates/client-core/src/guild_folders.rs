//! Account server organization, acknowledged by Discord before replacing the visible layout.
use crate::{Command, State, auth::Failure};
use model::guild_folders::Settings;

impl State {
	fn next_folders_request(&mut self) -> u64 {
		self.folders_sequence = self.folders_sequence.wrapping_add(1);
		self.folders_sequence
	}

	pub fn load_guild_folders(&mut self) -> Option<Command> {
		if self.folders_pending || self.folders_request.is_some() || !self.is_online() {
			return None;
		}
		self.folders_error = None;
		self.folders_stale = false;
		if self.demo {
			self.guild_folders.get_or_insert_with(Settings::default);
			return None;
		}
		let request = self.next_folders_request();
		self.folders_request = Some(request);
		self.folders_pending = true;
		Some(Command::GuildFolders {
			request,
			settings: None,
		})
	}

	pub fn save_guild_folders(&mut self, mut settings: Settings) -> Option<Command> {
		if self.folders_pending
			|| self.folders_request.is_some()
			|| self.guild_folders.is_none()
			|| !self.is_online()
		{
			return None;
		}
		settings.folders.shrink_to_fit();
		for folder in &mut settings.folders {
			folder.guild_ids.shrink_to_fit();
		}
		if !settings.valid() {
			self.folders_error = Some("Server folder layout exceeds supported limits");
			return None;
		}
		self.folders_error = None;
		let base = self.guild_folders.clone()?;
		if base == settings {
			return None;
		}
		if self.demo {
			self.guild_folders = Some(settings);
			self.revision = self.revision.wrapping_add(1);
			return None;
		}
		let request = self.next_folders_request();
		self.folders_request = Some(request);
		self.folders_pending = true;
		Some(Command::GuildFolders {
			request,
			settings: Some((base, settings)),
		})
	}

	pub fn apply_guild_folders(&mut self, result: Result<Settings, Failure>) {
		if !self.folders_pending {
			return;
		}
		self.folders_request = None;
		self.folders_pending = false;
		self.finish_guild_folders(result);
	}

	pub(crate) fn apply_guild_folders_response(
		&mut self,
		request: u64,
		result: Result<Settings, Failure>,
	) {
		if self.folders_request != Some(request) {
			return;
		}
		self.folders_request = None;
		self.folders_pending = false;
		self.finish_guild_folders(result);
	}

	fn finish_guild_folders(&mut self, result: Result<Settings, Failure>) {
		match result {
			Ok(settings) if settings.valid() => {
				self.guild_folders = Some(settings);
				self.folders_error = None;
			}
			Ok(_) => self.folders_error = Some("Server folder response exceeds supported limits"),
			Err(failure) => {
				self.folders_error = Some(failure.label());
				if failure.ends_session() && failure != Failure::Capacity {
					self.fail(failure);
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Envelope, Event, auth::AuthState};

	#[test]
	fn folder_writes_wait_for_ack_and_rejection_preserves_the_layout() {
		let original = Settings::default();
		let mut state = State {
			auth: AuthState::Authenticated,
			gateway_connected: true,
			guild_folders: Some(original.clone()),
			..State::default()
		};
		let changed = Settings {
			version: 1,
			..original.clone()
		};
		let command = state.save_guild_folders(changed.clone()).unwrap();
		assert_eq!(state.guild_folders.as_ref(), Some(&original));
		assert!(state.save_guild_folders(changed.clone()).is_none());
		state.command_rejected(command);
		assert!(!state.folders_pending);
		assert!(state.folders_error.is_some());
		assert_eq!(state.guild_folders.as_ref(), Some(&original));
		let Command::GuildFolders { request, .. } =
			state.save_guild_folders(changed.clone()).unwrap()
		else {
			panic!("expected GuildFolders command");
		};
		let generation = state.generation;
		state.apply(Envelope {
			generation,
			event: Event::GuildFolders {
				request,
				result: Ok(changed.clone()),
			},
		});
		assert_eq!(state.guild_folders.as_ref(), Some(&changed));
		state.logout();
		state.apply(Envelope {
			generation,
			event: Event::GuildFolders {
				request,
				result: Ok(changed),
			},
		});
		assert!(state.guild_folders.is_none());
	}

	#[test]
	fn disconnect_clears_folders_pending() {
		let mut state = State {
			auth: AuthState::Authenticated,
			gateway_connected: true,
			..State::default()
		};
		assert!(state.load_guild_folders().is_some());
		assert!(state.folders_pending);
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Disconnected,
		});
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Resumed,
		});
		assert!(!state.folders_pending);
		assert!(state.load_guild_folders().is_some());
	}

	#[test]
	fn stale_pre_disconnect_folder_response_cannot_settle_or_overwrite_newer_save() {
		let v0 = Settings {
			version: 0,
			..Settings::default()
		};
		let v1 = Settings {
			version: 1,
			..Settings::default()
		};
		let v2 = Settings {
			version: 2,
			..Settings::default()
		};
		let mut state = State {
			auth: AuthState::Authenticated,
			gateway_connected: true,
			guild_folders: Some(v1.clone()),
			..State::default()
		};
		// In-flight #1 started before disconnect; rejecting its late response while #2 is
		// pending requires request-token correlation on Command::GuildFolders / Event::GuildFolders.
		let Command::GuildFolders {
			request: first_request,
			..
		} = state.load_guild_folders().unwrap()
		else {
			panic!("expected GuildFolders command");
		};
		assert!(state.folders_pending);
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Disconnected,
		});
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Resumed,
		});
		let _second = state.save_guild_folders(v2).unwrap();
		assert!(state.folders_pending);
		state.apply(Envelope {
			generation: state.generation,
			event: Event::GuildFolders {
				request: first_request,
				result: Ok(v0),
			},
		});
		assert!(
			state.folders_pending,
			"stale folder response from before disconnect must not settle a newer save"
		);
		assert_eq!(
			state.guild_folders.as_ref(),
			Some(&v1),
			"stale folder response must not overwrite the current layout"
		);
	}
}
