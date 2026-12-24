//! Native file selection scoped to the active application modal or slash command, separate from the composer.
use crate::{Desktop, uploads::Uploads};
use client_core::{Command, auth::AuthState};
use model::Id;

#[derive(Clone, PartialEq, Eq)]
enum Scope {
	Modal {
		generation: u64,
		modal: Id,
		channel: Id,
	},
	Command {
		generation: u64,
		command: Id,
		path: Vec<String>,
		channel: Id,
	},
}

impl Scope {
	fn generation(&self) -> u64 {
		match self {
			Self::Modal { generation, .. } | Self::Command { generation, .. } => *generation,
		}
	}
	fn channel(&self) -> Id {
		match self {
			Self::Modal { channel, .. } | Self::Command { channel, .. } => *channel,
		}
	}
	fn max_fields(&self) -> usize {
		match self {
			Self::Modal { .. } => 5,
			Self::Command { .. } => 10,
		}
	}
	fn single_file(&self) -> bool {
		matches!(self, Self::Command { .. })
	}
}

#[derive(Default)]
pub(crate) struct Files {
	scope: Option<Scope>,
	fields: Vec<(String, Uploads)>,
	/// In-flight upload carrier kept alive even after a slash command composer closes on submit.
	in_flight: Option<(u64, Id, Uploads)>,
}

impl Desktop {
	fn sync_interaction_file_indices(&mut self) {
		let mut offset = 0;
		for (key, uploads) in &self.interaction_files.fields {
			let files = uploads.files();
			let count = files.len();
			self.messaging.set_interaction_files(
				key,
				files
					.into_iter()
					.enumerate()
					.map(|(i, (name, _))| (offset + i, name))
					.collect(),
			);
			offset += count;
		}
	}

	pub(crate) fn poll_interaction_files(&mut self, ctx: &eframe::egui::Context) {
		let allowed = self.state.auth == AuthState::Authenticated && self.state.gateway_connected;
		if let Some((generation, channel, uploads)) = &mut self.interaction_files.in_flight {
			let active_channel = (self.state.selected == Some(*channel)
				&& self.state.generation == *generation)
				.then_some(*channel);
			uploads.poll(self.state.generation, active_channel, allowed, ctx);
			if let Some(error) = uploads.take_notice() {
				self.state.interactions.error = Some(error);
			}
			if uploads.busy() {
				if let Some(pending) = &mut self.state.interactions.pending {
					pending.deadline =
						std::time::Instant::now() + std::time::Duration::from_secs(30);
				}
			} else {
				self.interaction_files.in_flight = None;
			}
		}
		let scope = self.state.selected.and_then(|channel| {
			if let Some(modal) = self.state.interactions.modal.as_ref() {
				Some(Scope::Modal {
					generation: self.state.generation,
					modal: modal.id,
					channel,
				})
			} else {
				self.messaging
					.active_slash_command()
					.map(|(command, path)| Scope::Command {
						generation: self.state.generation,
						command,
						path,
						channel,
					})
			}
		});
		if self.interaction_files.scope != scope {
			self.interaction_files.scope = scope;
			self.interaction_files.fields.clear();
		}
		if self
			.interaction_files
			.fields
			.iter()
			.any(|(_, files)| files.busy())
			&& let Some(pending) = &mut self.state.interactions.pending
		{
			pending.deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
		}
		let mut offset = 0;
		for (custom_id, uploads) in &mut self.interaction_files.fields {
			uploads.poll(self.state.generation, self.state.selected, allowed, ctx);
			let files = uploads.files();
			let count = files.len();
			self.messaging.set_interaction_files(
				custom_id,
				files
					.into_iter()
					.enumerate()
					.map(|(i, (name, _))| (offset + i, name))
					.collect(),
			);
			offset += count;
			if let Some(error) = uploads.take_notice() {
				self.state.interactions.error = Some(error);
			}
		}
	}

	pub(crate) fn choose_interaction_files(&mut self, ctx: &eframe::egui::Context) {
		if let Some(key) = self.messaging.interaction_file_remove.take() {
			if let Some(pos) = self
				.interaction_files
				.fields
				.iter()
				.position(|(id, _)| *id == key)
			{
				let (_, mut uploads) = self.interaction_files.fields.remove(pos);
				uploads.remove();
			}
			self.messaging.set_interaction_files(&key, vec![]);
			self.sync_interaction_file_indices();
		}
		let Some(custom_id) = self.messaging.interaction_file_request.take() else {
			return;
		};
		if self.state.demo || self.fixture_only || self.state.interactions.busy() {
			return;
		}
		let Some(scope) = self.interaction_files.scope.clone() else {
			return;
		};
		let generation = scope.generation();
		let channel = scope.channel();
		if generation != self.state.generation || self.state.selected != Some(channel) {
			return;
		}
		match &scope {
			Scope::Modal { modal, .. } => {
				if self
					.state
					.interactions
					.modal
					.as_ref()
					.is_none_or(|m| m.id != *modal)
				{
					return;
				}
			}
			Scope::Command { command, path, .. } => {
				if self.messaging.active_slash_command() != Some((*command, path.clone())) {
					return;
				}
			}
		}
		if !self.state.can_view(channel) {
			return;
		}
		let index = if let Some(index) = self
			.interaction_files
			.fields
			.iter()
			.position(|(id, _)| *id == custom_id)
		{
			index
		} else {
			if self.interaction_files.fields.len() >= scope.max_fields() {
				return;
			}
			self.interaction_files
				.fields
				.push((custom_id.clone(), Uploads::default()));
			self.interaction_files.fields.len() - 1
		};
		let uploads = &mut self.interaction_files.fields[index].1;
		if uploads.busy() {
			return;
		}
		uploads.remove();
		self.messaging.set_interaction_files(&custom_id, vec![]);
		let started = if scope.single_file() {
			uploads.start_choose_single(
				generation,
				channel,
				self.runtime.handle(),
				ctx,
				self.window.clone(),
			)
		} else {
			uploads.start_choose(
				generation,
				channel,
				self.runtime.handle(),
				ctx,
				self.window.clone(),
			)
		};
		if let Err(error) = started {
			self.state.interactions.error = Some(error);
		}
	}

	pub(crate) fn interaction_upload(&mut self, command: Command) {
		if self.interaction_files.in_flight.is_some()
			|| self
				.interaction_files
				.fields
				.iter()
				.any(|(_, uploads)| uploads.busy())
		{
			self.state.command_rejected(command);
			self.state.interactions.error =
				Some("Wait for the current attachment operation to finish");
			return;
		}
		let channel = self.state.selected;
		let mut sources = vec![];
		let mut carrier_index = None;
		if let Some(channel) = channel {
			for (idx, (_, uploads)) in self.interaction_files.fields.iter_mut().enumerate() {
				if let Some(mut selected) = uploads.take_source(self.state.generation, channel) {
					if carrier_index.is_none() {
						carrier_index = Some(idx);
					}
					sources.append(&mut selected);
				}
			}
		}
		let allowed = !self.fixture_only
			&& !self.state.demo
			&& self.state.gateway_connected
			&& self.state.auth == AuthState::Authenticated;
		if !allowed
			|| sources.is_empty()
			|| sources.len() > 10
			|| sources
				.iter()
				.map(discord_api::upload::Source::size)
				.sum::<u64>()
				> discord_api::upload::MAX_TOTAL_BYTES
			|| self.connection.is_none()
		{
			self.state.command_rejected(command);
			self.state.interactions.error =
				Some("Files were not sent; select up to 10 files totaling at most 500 MB");
			return;
		}
		let Some(channel) = channel else {
			self.state.command_rejected(command);
			return;
		};
		let (progress, receive) =
			tokio::sync::watch::channel(discord_api::upload::Status::Preparing);
		let (cancel, _) = tokio::sync::watch::channel(false);
		let Some(idx) = carrier_index else {
			self.state.command_rejected(command);
			return;
		};
		let (_, mut carrier) = self.interaction_files.fields.remove(idx);
		if carrier.begin_upload(receive, cancel.clone()).is_err() {
			self.state.command_rejected(command);
			return;
		}
		self.interaction_files.in_flight = Some((self.state.generation, channel, carrier));
		if self
			.messaging
			.power_modules()
			.is_enabled(model::PowerModuleId::AnonymiseFileNames)
		{
			crate::uploads::anonymise_sources(&mut sources);
		}
		let request = crate::uploads::UploadRequest {
			command,
			source: sources,
			progress,
			cancel,
		};
		if let Err(error) = self.connection.as_ref().unwrap().uploads.try_send(request) {
			self.interaction_files.in_flight = None;
			self.state.command_rejected(error.into_inner().command);
		}
	}
}

pub(crate) fn has_files(components: &[model::Component]) -> bool {
	components.iter().any(|c| {
		c.kind == 19 && !c.values.is_empty()
			|| has_files(&c.components)
			|| c.component
				.as_deref()
				.is_some_and(|c| has_files(std::slice::from_ref(c)))
	})
}
