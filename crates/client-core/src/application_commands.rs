//! One active conversation's received application commands. Never persisted or auto-run.
use crate::{
	Command, State,
	auth::{AuthState, Failure},
	interactions,
};
use model::{Freshness, Id, application_commands as schema};
use std::time::{SystemTime, UNIX_EPOCH};

// The account command index supplies the current user's override, role overrides,
// and channel overrides. Threads inherit the parent channel's command rules.
// https://docs.discord.com/developers/interactions/application-commands#permissions
fn overrides(
	permissions: &schema::CommandPermissions,
	roles: &[Id],
	guild: Id,
	channel: Id,
) -> (Option<bool>, Option<bool>) {
	let target = permissions.user.or_else(|| {
		if permissions.roles.is_empty() {
			return None;
		}
		roles
			.iter()
			.filter_map(|id| permissions.roles.get(id))
			.copied()
			.reduce(|allowed, next| allowed || next)
			.or_else(|| permissions.roles.get(&guild).copied())
	});
	let location = permissions
		.channels
		.get(&channel)
		.or_else(|| permissions.channels.get(&Id(guild.0 - 1)))
		.copied();
	(target, location)
}

fn is_bot_account(kind: model::AccountKind) -> bool {
	matches!(
		kind,
		model::AccountKind::Bot | model::AccountKind::App | model::AccountKind::VerifiedBot
	)
}

fn is_bot_dm(channel: &model::Channel) -> bool {
	channel.guild.is_none()
		&& channel.kind == 1
		&& channel.recipients.iter().any(|u| is_bot_account(u.kind))
}

fn is_bot_dm_for(channel: &model::Channel, application_id: Id) -> bool {
	channel.guild.is_none()
		&& channel.kind == 1
		&& channel
			.recipients
			.iter()
			.any(|u| u.id == application_id && is_bot_account(u.kind))
}

fn is_external_app_command(command: &schema::Command) -> bool {
	command.user_installed
		|| command
			.integration_types
			.as_ref()
			.is_some_and(|types| types.contains(&1) && !types.contains(&0))
}

fn context_allowed(channel: &model::Channel, command: &schema::Command) -> bool {
	if channel.guild.is_some() {
		return command
			.contexts
			.as_ref()
			.is_none_or(|contexts| contexts.contains(&0));
	}
	if is_bot_dm_for(channel, command.application_id) {
		return command
			.contexts
			.as_ref()
			.is_none_or(|contexts| contexts.contains(&1) || contexts.contains(&2));
	}
	if is_bot_dm(channel) && !is_external_app_command(command) {
		return command
			.contexts
			.as_ref()
			.is_none_or(|contexts| contexts.contains(&1) || contexts.contains(&2));
	}
	// Human DMs, Group DMs, and external user-installed apps inside another bot's DM
	// require PRIVATE_CHANNEL (context 2), or an explicit user-install command with omitted contexts.
	match &command.contexts {
		Some(contexts) => contexts.contains(&2),
		None => is_external_app_command(command),
	}
}

/// Outbound Type 4 application-command autocomplete interaction request.
#[derive(Clone, Debug, PartialEq)]
pub struct AutocompleteRequest {
	pub request: u64,
	pub nonce: String,
	pub application_id: Id,
	pub channel_id: Id,
	pub guild_id: Option<Id>,
	pub command: Box<schema::Command>,
	pub options: Vec<schema::Argument>,
}
impl AutocompleteRequest {
	pub fn valid(&self) -> bool {
		self.application_id.0 != 0
			&& self.channel_id.0 != 0
			&& self.guild_id.is_none_or(|id| id.0 != 0)
			&& !self.nonce.is_empty()
			&& self.nonce.len() <= 32
			&& self.nonce.bytes().all(|b| b.is_ascii_digit())
			&& self.command.valid()
			&& self.command.kind == schema::CHAT_INPUT
			&& self.application_id == self.command.application_id
			&& self
				.command
				.guild_id
				.is_none_or(|guild| Some(guild) == self.guild_id)
			&& !self.options.is_empty()
			&& self.options.len() <= 25
			&& self.command.wire_bytes()
				+ self
					.options
					.iter()
					.map(schema::Argument::wire_bytes)
					.sum::<usize>()
				+ 1024 <= schema::MAX_SUBMISSION_BYTES
	}
}

/// Outbound Type 2/3 context menu application command interaction request.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextCommandRequest {
	pub request: u64,
	pub nonce: String,
	pub application_id: Id,
	pub channel_id: Id,
	pub guild_id: Option<Id>,
	pub target_id: Id,
	pub command: Box<schema::Command>,
}
impl ContextCommandRequest {
	pub fn valid(&self) -> bool {
		self.application_id.0 != 0
			&& self.channel_id.0 != 0
			&& self.target_id.0 != 0
			&& self.guild_id.is_none_or(|id| id.0 != 0)
			&& !self.nonce.is_empty()
			&& self.nonce.len() <= 32
			&& self.nonce.bytes().all(|b| b.is_ascii_digit())
			&& self.command.valid()
			&& matches!(self.command.kind, schema::USER | schema::MESSAGE)
			&& self.application_id == self.command.application_id
			&& self
				.command
				.guild_id
				.is_none_or(|guild| Some(guild) == self.guild_id)
	}
}

/// Bounded session state for the currently focused autocomplete option (`<= 25` choices).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AutocompleteState {
	pub request: u64,
	pub nonce: Option<String>,
	pub command_id: Option<Id>,
	pub option_name: Option<String>,
	pub query: String,
	pub loading: bool,
	pub choices: Vec<schema::Choice>,
	pub error: Option<&'static str>,
}
impl AutocompleteState {
	pub fn clear(&mut self) {
		self.request = self.request.wrapping_add(1);
		self.nonce = None;
		self.command_id = None;
		self.option_name = None;
		self.query.clear();
		self.loading = false;
		self.choices.clear();
		self.error = None;
	}
}

/// One guild's (or one DM/group DM's) command index. Permissions are re-evaluated live from
/// `State::permissions`, so member, role and channel updates never invalidate the index;
/// only a scope change, a session reset, an invalidation event or an explicit refresh replaces it.
#[derive(Default)]
pub struct Catalog {
	/// Guild id for guild channels, the channel id for a DM or Group DM.
	pub scope: Option<Id>,
	pub request: u64,
	pub loading: bool,
	/// True when Gateway signaled a command index change or a previous load failed across channels.
	pub stale: bool,
	pub commands: Vec<schema::Command>,
	pub error: Option<&'static str>,
	pub autocomplete: AutocompleteState,
}
impl Catalog {
	pub fn clear(&mut self) {
		self.request = self.request.wrapping_add(1);
		self.scope = None;
		self.loading = false;
		self.stale = false;
		self.commands = Vec::new();
		self.error = None;
		self.autocomplete.clear();
	}
	/// Drop the index only when it belongs to another guild or conversation.
	pub fn retain(&mut self, scope: Option<Id>) {
		if self.scope.is_some() && self.scope != scope {
			self.clear();
		} else {
			self.autocomplete.clear();
			if self.error.is_some() && !self.loading {
				self.stale = true;
			}
		}
	}
}

impl State {
	fn can_use_command_common(&self, channel: Id, command: &schema::Command) -> bool {
		if !self.can_request_application_commands(channel) {
			return false;
		}
		let Some(channel) = self.channel(channel) else {
			return false;
		};
		if command.guild_id.is_some() && command.guild_id != channel.guild
			|| !context_allowed(channel, command)
		{
			return false;
		}
		let Some(guild) = channel.guild else {
			return true;
		};
		if self.guild_permission(guild, model::permissions::ADMINISTRATOR) {
			return true;
		}
		if is_external_app_command(command) {
			if self.permission(channel.id, model::permissions::USE_EXTERNAL_APPS) != Some(true) {
				return false;
			}
			if command.user_installed {
				return true;
			}
		}
		let Some(member) = self
			.permissions
			.guilds
			.get(&guild)
			.and_then(|g| g.member.as_ref())
		else {
			return false;
		};
		let Some(target_channel) = self.overwrite_target(channel) else {
			return false;
		};
		let mut allowed = command
			.default_member_permissions
			.is_none_or(|bits| bits != 0 && self.permission(channel.id, bits) == Some(true));
		let (app_target, app_location) = overrides(
			&command.application_permissions,
			&member.roles,
			guild,
			target_channel,
		);
		// An application allow preserves the command's default member requirement;
		// an explicit command overwrite can replace that requirement.
		if app_target == Some(false) {
			allowed = false;
		}
		let (command_target, command_location) =
			overrides(&command.permissions, &member.roles, guild, target_channel);
		command_target.unwrap_or(allowed) && command_location.or(app_location).unwrap_or(true)
	}
	/// Shared by slash-command discovery and submission; Discord remains authoritative.
	pub fn can_use_application_command(&self, channel: Id, command: &schema::Command) -> bool {
		command.kind == schema::CHAT_INPUT && self.can_use_command_common(channel, command)
	}
	/// Shared by User (`type 2`) and Message (`type 3`) context menu discovery and submission.
	pub fn can_use_context_command(&self, channel: Id, command: &schema::Command) -> bool {
		matches!(command.kind, schema::USER | schema::MESSAGE)
			&& self.can_use_command_common(channel, command)
	}
	/// Usable context menu commands (`kind == 2` USER or `kind == 3` MESSAGE) for `channel`.
	pub fn context_commands(&self, channel: Id, kind: u8) -> Vec<&schema::Command> {
		if !matches!(kind, schema::USER | schema::MESSAGE)
			|| !self.application_commands_cover(channel)
			|| self.application_commands.loading
			|| self.application_commands.error.is_some()
		{
			return Vec::new();
		}
		self.application_commands
			.commands
			.iter()
			.filter(|command| {
				command.kind == kind && self.can_use_context_command(channel, command)
			})
			.collect()
	}
	pub fn can_request_application_commands(&self, channel: Id) -> bool {
		self.auth == AuthState::Authenticated
			&& self.gateway_connected
			&& self.freshness != Freshness::Unavailable
			&& self.selected == Some(channel)
			&& self.can_compose(channel)
			&& self.channel(channel).is_some_and(|c| {
				c.supports_text()
					&& if c.guild.is_some() {
						self.permission(channel, model::permissions::USE_APPLICATION_COMMANDS)
							== Some(true)
					} else {
						matches!(c.kind, 1 | 3)
					}
			})
	}
	/// The index shared by every channel of a guild; DMs and Group DMs have their own.
	pub fn application_command_scope(&self, channel: Id) -> Option<Id> {
		self.channel(channel).map(|c| c.guild.unwrap_or(channel))
	}
	/// The current index covers this channel (loaded, loading or failed).
	pub fn application_commands_cover(&self, channel: Id) -> bool {
		let scope = self.application_command_scope(channel);
		scope.is_some() && self.application_commands.scope == scope
	}
	/// Marks the current catalog stale when `guild` matches its scope (or any scope when `None`).
	pub fn invalidate_application_commands(&mut self, guild: Option<Id>) {
		let matches_scope = match guild {
			Some(guild) => self.application_commands.scope == Some(guild),
			None => self.application_commands.scope.is_some(),
		};
		if matches_scope {
			self.application_commands.stale = true;
			self.revision = self.revision.wrapping_add(1);
		}
	}
	pub fn request_application_commands(&mut self, channel: Id, refresh: bool) -> Option<Command> {
		if !self.can_request_application_commands(channel) {
			return None;
		}
		let catalog = &self.application_commands;
		if self.application_commands_cover(channel)
			&& (catalog.loading || (!refresh && !catalog.stale))
		{
			return None;
		}
		let guild = self.channel(channel)?.guild;
		let scope = self.application_command_scope(channel);
		let catalog = &mut self.application_commands;
		catalog.clear();
		catalog.scope = scope;
		catalog.loading = true;
		Some(Command::ApplicationCommands {
			channel,
			guild,
			request: catalog.request,
		})
	}
	pub fn apply_application_commands(
		&mut self,
		channel: Id,
		request: u64,
		result: Result<Vec<schema::Command>, Failure>,
	) {
		// The reply may land after a switch to a sibling channel; the guild index still applies.
		if self.auth != AuthState::Authenticated
			|| !self.application_commands_cover(channel)
			|| self.application_commands.request != request
			|| !self.application_commands.loading
		{
			return;
		}
		self.application_commands.loading = false;
		self.application_commands.stale = false;
		match result {
			Ok(mut commands) => {
				let guild = self.channel(channel).and_then(|c| c.guild);
				if !schema::valid_catalog(&commands)
					|| schema::catalog_bytes(&commands)
						+ commands.capacity().saturating_sub(commands.len())
							* size_of::<schema::Command>()
						> schema::MAX_CATALOG_BYTES
					|| commands
						.iter()
						.any(|command| command.guild_id.is_some() && command.guild_id != guild)
				{
					self.application_commands.error =
						Some("Application command list is invalid or exceeds its limits");
				} else {
					commands.retain(|command| {
						command.contexts.as_ref().is_none_or(|contexts| {
							if guild.is_some() {
								contexts.contains(&0)
							} else {
								contexts.contains(&1) || contexts.contains(&2)
							}
						})
					});
					self.application_commands.commands = commands;
					self.application_commands.error = None;
				}
			}
			Err(failure) => {
				self.application_commands.error = Some(failure.label());
				if failure.ends_session() {
					self.fail(failure);
				}
			}
		}
		self.revision = self.revision.wrapping_add(1);
	}
	pub fn prepare_application_command(
		&mut self,
		command_id: Id,
		path: &[String],
		values: &[(String, String)],
	) -> Result<Command, &'static str> {
		let channel = self.selected.ok_or("Choose a conversation first")?;
		if !self.can_request_application_commands(channel) || !self.interactions_allowed() {
			return Err("Application commands are unavailable in this conversation");
		}
		if self.interactions.busy() || self.interactions.modal.is_some() {
			return Err("Finish the current application interaction first");
		}
		let catalog = &self.application_commands;
		if !self.application_commands_cover(channel) || catalog.loading || catalog.error.is_some() {
			return Err("Refresh the application command list first");
		}
		let command = catalog
			.commands
			.iter()
			.find(|c| c.id == command_id)
			.ok_or("This command is no longer available")?;
		if !self.can_use_application_command(channel, command) {
			return Err("You don't have permission to use this command here");
		}
		let guild = self.channel(channel).and_then(|c| c.guild);
		let invocation = command.invocation(path, values)?;
		for option in command.options_at(path)?.iter().filter(|o| o.kind == 7) {
			if let Some((_, value)) = values
				.iter()
				.find(|(name, value)| *name == option.name && !value.is_empty())
			{
				let id = value
					.parse::<Id>()
					.map_err(|_| "Enter a channel identifier")?;
				if !self.channel(id).is_some_and(|c| {
					c.guild == guild
						&& self.can_view(id)
						&& (option.channel_types.is_empty()
							|| option.channel_types.contains(&c.kind))
				}) {
					return Err("Choose an accessible channel of the requested type");
				}
			}
		}
		let application = command.application_id;
		self.application_commands.autocomplete.clear();
		self.begin_interaction(
			application,
			None,
			0,
			interactions::Data::ApplicationCommand {
				invocation: Box::new(invocation),
			},
		)
		.ok_or("Application interaction could not be started")
	}
	/// Starts one User (`type 2`) or Message (`type 3`) context menu command interaction.
	pub fn prepare_context_command(
		&mut self,
		command_id: Id,
		target_id: Id,
	) -> Result<Command, &'static str> {
		if target_id.0 == 0 {
			return Err("Choose a valid target first");
		}
		let channel = self.selected.ok_or("Choose a conversation first")?;
		if !self.can_request_application_commands(channel) || !self.interactions_allowed() {
			return Err("Application commands are unavailable in this conversation");
		}
		if self.interactions.busy() || self.interactions.modal.is_some() {
			return Err("Finish the current application interaction first");
		}
		let catalog = &self.application_commands;
		if !self.application_commands_cover(channel) || catalog.loading || catalog.error.is_some() {
			return Err("Refresh the application command list first");
		}
		let command = catalog
			.commands
			.iter()
			.find(|c| c.id == command_id)
			.ok_or("This command is no longer available")?;
		if !self.can_use_context_command(channel, command) {
			return Err("You don't have permission to use this command here");
		}
		let command = command.clone();
		let message_id = (command.kind == schema::MESSAGE).then_some(target_id);
		let application_id = command.application_id;
		let (request, nonce, channel_id, guild_id) = self
			.begin_pending_interaction(application_id, message_id, false)
			.ok_or("Application interaction could not be started")?;
		let req = ContextCommandRequest {
			request,
			nonce,
			application_id,
			channel_id,
			guild_id,
			target_id,
			command: Box::new(command),
		};
		if !req.valid() {
			self.interactions.pending = None;
			return Err("Invalid context command request");
		}
		Ok(Command::InvokeContextCommand(Box::new(req)))
	}
	/// Requests Type 4 autocomplete suggestions for the currently focused command option.
	pub fn request_application_command_autocomplete(
		&mut self,
		command_id: Id,
		path: &[String],
		values: &[(String, String)],
		focused_option: &str,
	) -> Option<Command> {
		let channel = self.selected?;
		if !self.can_request_application_commands(channel) || !self.interactions_allowed() {
			return None;
		}
		if !self.application_commands_cover(channel)
			|| self.application_commands.loading
			|| self.application_commands.error.is_some()
		{
			return None;
		}
		let command = self
			.application_commands
			.commands
			.iter()
			.find(|c| c.id == command_id)?;
		if !self.can_use_application_command(channel, command) {
			return None;
		}
		let options = command
			.autocomplete_options(path, values, focused_option)
			.ok()?;
		let command = command.clone();
		let guild_id = self.channel(channel)?.guild;
		let query = values
			.iter()
			.find(|(name, _)| *name == focused_option)
			.map(|(_, value)| value.clone())
			.unwrap_or_default();
		let state = &mut self.application_commands.autocomplete;
		let same_target = state.command_id == Some(command_id)
			&& state.option_name.as_deref() == Some(focused_option);
		state.request = state.request.wrapping_add(1);
		let request = state.request;
		let nonce = crate::fingerprint::nonce(
			SystemTime::now()
				.duration_since(UNIX_EPOCH)
				.unwrap_or_default()
				.as_millis(),
			request.wrapping_add(0x4143_0000),
		);
		state.nonce = Some(nonce.clone());
		state.command_id = Some(command_id);
		state.option_name = Some(focused_option.to_owned());
		state.query = query;
		state.loading = true;
		state.error = None;
		if !same_target {
			state.choices.clear();
		}
		let req = AutocompleteRequest {
			request,
			nonce,
			application_id: command.application_id,
			channel_id: channel,
			guild_id,
			command: Box::new(command),
			options,
		};
		req.valid()
			.then(|| Command::ApplicationCommandAutocomplete(Box::new(req)))
	}
	pub fn clear_application_command_autocomplete(&mut self) {
		self.application_commands.autocomplete.clear();
	}
	pub fn apply_application_command_autocomplete_submitted(
		&mut self,
		request: u64,
		nonce: &str,
		result: Result<(), Failure>,
	) {
		if self.auth != AuthState::Authenticated {
			return;
		}
		let state = &mut self.application_commands.autocomplete;
		if state.request != request || state.nonce.as_deref() != Some(nonce) {
			return;
		}
		if let Err(failure) = result {
			state.loading = false;
			state.error = Some(failure.label());
			if failure.ends_session() {
				self.fail(failure);
			}
			self.revision = self.revision.wrapping_add(1);
		}
	}
	pub fn apply_application_command_autocomplete_response(
		&mut self,
		nonce: &str,
		choices: Vec<schema::Choice>,
	) {
		if self.auth != AuthState::Authenticated {
			return;
		}
		let state = &mut self.application_commands.autocomplete;
		if state.nonce.as_deref() != Some(nonce) {
			return;
		}
		let bounded: Vec<schema::Choice> = choices
			.into_iter()
			.filter(schema::Choice::valid)
			.take(schema::MAX_AUTOCOMPLETE_CHOICES)
			.collect();
		state.choices = bounded;
		state.loading = false;
		state.error = None;
		self.revision = self.revision.wrapping_add(1);
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Envelope, Event};
	use model::{AccountKind, Channel, User};
	use std::sync::Arc;

	fn bot_state() -> State {
		let bot = User {
			id: Id(3),
			name: "Synthetic app".into(),
			kind: AccountKind::Bot,
			webhook: false,
			avatar: None,
			discriminator: 0,
			primary_guild: None,
			cosmetics: None,
		};
		State {
			auth: AuthState::Authenticated,
			gateway_connected: true,
			freshness: Freshness::Fresh,
			selected: Some(Id(2)),
			channels: vec![Channel {
				user_limit: None,
				slowmode: 0,
				topic: None,
				owner_id: None,
				nsfw: false,
				id: Id(2),
				guild: None,
				name: "Synthetic bot DM".into(),
				kind: 1,
				recipients: vec![bot],
				icon: None,
				last_message: None,
				parent_id: None,
				position: 0,
				member_list_id: None,
				tags: None,
				message_count: None,
			}],
			..State::default()
		}
	}
	fn command() -> schema::Command {
		schema::Command {
			id: Id(4),
			version: Id(5),
			application_id: Id(3),
			guild_id: None,
			kind: 1,
			name: "sample".into(),
			name_default: None,
			description: "Synthetic command".into(),
			description_default: None,
			raw: String::new(),
			application_name: "Synthetic app".into(),
			application_icon: None,
			default_member_permissions: None,
			permissions: Default::default(),
			application_permissions: Arc::new(Default::default()),
			user_installed: false,
			contexts: Some(vec![1]),
			integration_types: None,
			options: vec![schema::CommandOption {
				kind: 1,
				name: "run".into(),
				description: "Run sample".into(),
				options: vec![
					schema::CommandOption {
						kind: 4,
						name: "count".into(),
						description: "A bounded count".into(),
						required: true,
						min_value: Some(1.0),
						max_value: Some(3.0),
						choices: vec![schema::Choice {
							name: "Two".into(),
							value: schema::Value::Integer(2),
						}],
						..Default::default()
					},
					schema::CommandOption {
						kind: 11,
						name: "file".into(),
						description: "An optional attachment".into(),
						..Default::default()
					},
				],
				..Default::default()
			}],
		}
	}
	#[test]
	fn command_permissions_filter_defaults_overrides_threads_and_submission() {
		{
			use model::permissions as p;
			let mut state = bot_state();
			state.user = Some(state.channels[0].recipients[0].clone());
			state.channels[0].guild = Some(Id(10));
			state.channels[0].kind = 0;
			state.guilds.push(model::Guild {
				banner: None,
				default_message_notifications: None,
				id: Id(10),
				name: "Synthetic guild".into(),
				icon: None,
				emojis: None,
				stickers: None,
			});
			let role = |id, bits| p::Role {
				id: Id(id),
				bits,
				name: "Synthetic role".into(),
				color: 0,
				secondary_color: None,
				tertiary_color: None,
				position: 0,
				hoist: false,
				managed: false,
			};
			state
				.permissions
				.replace(p::Snapshot {
					guilds: vec![p::Guild {
						id: Id(10),
						owner: Some(Id(99)),
						roles: Some(vec![
							role(10, p::VIEW_CHANNEL | p::USE_APPLICATION_COMMANDS),
							role(11, 0),
							role(12, 0),
						]),
						member: Some(p::Member {
							roles: vec![Id(11), Id(12)],
							timeout_until: None,
						}),
					}],
					channels: vec![p::Channel {
						id: Id(2),
						guild: Id(10),
						overwrites: Some(vec![]),
					}],
				})
				.unwrap();
			let mut command = command();
			command.contexts = None;
			assert!(!state.can_use_application_command(Id(2), &command));
			assert!(!state.can_compose(Id(2)));
			state
				.update_permissions(crate::permissions::Event::Role {
					guild: Id(10),
					role: role(
						10,
						p::VIEW_CHANNEL
							| p::USE_APPLICATION_COMMANDS
							| p::SEND_MESSAGES | p::SEND_MESSAGES_IN_THREADS,
					),
				})
				.unwrap();
			assert!(state.can_use_application_command(Id(2), &command));
			command.default_member_permissions = Some(p::KICK_MEMBERS);
			assert!(!state.can_use_application_command(Id(2), &command));
			command.default_member_permissions =
				Some(p::VIEW_CHANNEL | p::USE_APPLICATION_COMMANDS);
			assert!(state.can_use_application_command(Id(2), &command));
			command.default_member_permissions = Some(0);
			Arc::make_mut(&mut command.application_permissions).user = Some(true);
			assert!(
				!state.can_use_application_command(Id(2), &command),
				"app-wide allow must preserve command defaults"
			);
			command.permissions.roles.insert(Id(10), true);
			assert!(state.can_use_application_command(Id(2), &command));
			command.permissions.roles.insert(Id(11), false);
			assert!(
				!state.can_use_application_command(Id(2), &command),
				"member role overrides everyone"
			);
			command.permissions.roles.insert(Id(12), true);
			assert!(
				state.can_use_application_command(Id(2), &command),
				"allow wins between matched roles"
			);
			command.permissions.user = Some(false);
			assert!(
				!state.can_use_application_command(Id(2), &command),
				"current user overrides roles"
			);
			command.permissions.user = Some(true);
			Arc::make_mut(&mut command.application_permissions).user = Some(false);
			assert!(
				state.can_use_application_command(Id(2), &command),
				"command-specific allow overrides app denial"
			);
			Arc::make_mut(&mut command.application_permissions)
				.channels
				.insert(Id(9), false);
			assert!(
				!state.can_use_application_command(Id(2), &command),
				"a user allow does not override a channel denial"
			);
			Arc::make_mut(&mut command.application_permissions)
				.channels
				.insert(Id(2), true);
			assert!(
				state.can_use_application_command(Id(2), &command),
				"specific channel overrides all channels"
			);
			command.permissions.channels.insert(Id(9), false);
			assert!(
				!state.can_use_application_command(Id(2), &command),
				"command channel layer replaces app channel layer"
			);
			command.permissions.channels.insert(Id(2), true);
			assert!(state.can_use_application_command(Id(2), &command));
			let mut thread = state.channels[0].clone();
			thread.id = Id(21);
			thread.kind = 11;
			thread.parent_id = Some(Id(2));
			state.channels.push(thread);
			state.selected = Some(Id(21));
			command.permissions.channels.insert(Id(21), false);
			assert!(
				state.can_use_application_command(Id(21), &command),
				"thread uses parent rules"
			);
			command.permissions.channels.insert(Id(2), false);
			assert!(!state.can_use_application_command(Id(21), &command));
			state.selected = Some(Id(2));
			state.application_commands.scope = Some(Id(10));
			state.application_commands.commands = vec![command.clone()];
			assert!(
				state
					.prepare_application_command(
						command.id,
						&["run".into()],
						&[("count".into(), "2".into())]
					)
					.is_err()
			);
			assert!(
				!state.interactions.busy(),
				"permission denial must not queue an interaction"
			);
			state
				.update_permissions(crate::permissions::Event::Role {
					guild: Id(10),
					role: role(12, p::ADMINISTRATOR),
				})
				.unwrap();
			assert!(
				state.can_use_application_command(Id(2), &command),
				"administrator bypasses command restrictions"
			);
			state
				.update_permissions(crate::permissions::Event::Role {
					guild: Id(10),
					role: role(12, 0),
				})
				.unwrap();
			state
				.update_permissions(crate::permissions::Event::Member {
					guild: Id(10),
					roles: model::Patch::Null,
					timeout_until: model::Patch::Absent,
				})
				.unwrap();
			assert!(
				!state.can_use_application_command(Id(2), &command),
				"unknown member metadata is not a grant"
			);
			state
				.update_permissions(crate::permissions::Event::Owner {
					guild: Id(10),
					owner: model::Patch::Value(Id(3)),
				})
				.unwrap();
			assert!(
				state.can_use_application_command(Id(2), &command),
				"owner bypasses defaults and explicit denials"
			);
			let dm = bot_state();
			assert!(
				dm.can_use_application_command(Id(2), &command),
				"guild restrictions do not restrict a supported bot DM"
			);
		}
		{
			let mut state = bot_state();
			let Some(Command::ApplicationCommands {
				channel, request, ..
			}) = state.request_application_commands(Id(2), false)
			else {
				panic!()
			};
			let apply = |state: &mut State, generation, request, commands| {
				state.apply(Envelope {
					generation,
					event: Event::ApplicationCommands {
						channel,
						request,
						result: Ok(commands),
					},
				})
			};
			let generation = state.generation;
			apply(&mut state, generation + 1, request, vec![command()]);
			apply(&mut state, generation, request + 1, vec![command()]);
			assert!(state.application_commands.commands.is_empty());
			apply(&mut state, generation, request, vec![command()]);
			assert_eq!(state.application_commands.commands.len(), 1);
			let mut required_text = command();
			required_text.options = vec![schema::CommandOption {
				kind: 3,
				name: "text".into(),
				description: "Required text without an explicit length limit".into(),
				required: true,
				..Default::default()
			}];
			state.application_commands.commands[0] = required_text.clone();
			assert!(
				state
					.prepare_application_command(Id(4), &[], &[("text".into(), String::new())])
					.is_err()
			);
			assert!(!state.interactions.busy());
			assert!(
				!schema::Invocation {
					command: required_text,
					options: vec![schema::Argument {
						kind: 3,
						name: "text".into(),
						value: Some(schema::Value::String(String::new())),
						options: Vec::new(),
						focused: false,
					}],
				}
				.valid()
			);
			state.application_commands.commands[0] = command();
			let path = vec!["run".into()];
			for values in [
				vec![],
				vec![("count".into(), "4".into())],
				vec![("count".into(), "1".into())],
				vec![("count".into(), "2".into()), ("count".into(), "2".into())],
				vec![("count".into(), "2".into()), ("file".into(), "123".into())],
			] {
				assert!(
					state
						.prepare_application_command(Id(4), &path, &values)
						.is_err()
				);
				assert!(!state.interactions.busy());
			}
			state.drafts.insert(channel, "Keep this draft".into());
			let Command::Interaction(request) = state
				.prepare_application_command(
					Id(4),
					&path,
					&[("count".into(), "2".into()), ("file".into(), "0".into())],
				)
				.unwrap()
			else {
				panic!()
			};
			assert!(request.valid());
			assert!(request.message_id.is_none());
			assert_eq!(state.drafts[&channel], "Keep this draft");
			assert!(state.interactions.busy());
			let interactions::Data::ApplicationCommand { invocation } = request.data else {
				panic!()
			};
			assert_eq!(
				invocation.options[0].options[0].value,
				Some(schema::Value::Integer(2))
			);
			assert!(invocation.has_attachments());
			assert_eq!(invocation.attachment_indices(), vec![0]);
			state.open_home();
			assert!(state.application_commands.commands.is_empty());
			apply(&mut state, generation, request.request, vec![command()]);
			assert!(state.application_commands.commands.is_empty());
			state.selected = Some(channel);
			state.interactions.reset();
			state.request_application_commands(channel, true).unwrap();
			state.apply(Envelope {
				generation,
				event: Event::Disconnected,
			});
			assert!(
				!state.application_commands.loading && state.application_commands.scope.is_none()
			);
		}
	}
	#[test]
	fn guild_index_survives_sibling_channels_and_access_events() {
		let mut state = bot_state();
		state.user = Some(state.channels[0].recipients[0].clone());
		state.channels[0].guild = Some(Id(10));
		state.channels[0].kind = 0;
		let mut sibling = state.channels[0].clone();
		sibling.id = Id(3);
		state.channels.push(sibling);
		state.guilds.push(model::Guild {
			banner: None,
			default_message_notifications: None,
			id: Id(10),
			name: "Synthetic guild".into(),
			icon: None,
			emojis: None,
			stickers: None,
		});
		use model::permissions as p;
		state
			.permissions
			.replace(p::Snapshot {
				guilds: vec![p::Guild {
					id: Id(10),
					owner: Some(Id(99)),
					roles: Some(vec![p::Role {
						id: Id(10),
						bits: p::VIEW_CHANNEL | p::USE_APPLICATION_COMMANDS | p::SEND_MESSAGES,
						name: "Synthetic role".into(),
						color: 0,
						secondary_color: None,
						tertiary_color: None,
						position: 0,
						hoist: false,
						managed: false,
					}]),
					member: Some(p::Member {
						roles: vec![],
						timeout_until: None,
					}),
				}],
				channels: [Id(2), Id(3)]
					.into_iter()
					.map(|id| p::Channel {
						id,
						guild: Id(10),
						overwrites: Some(vec![]),
					})
					.collect(),
			})
			.unwrap();
		let Some(Command::ApplicationCommands { guild, request, .. }) =
			state.request_application_commands(Id(2), false)
		else {
			panic!("guild index request");
		};
		assert_eq!(guild, Some(Id(10)));
		assert!(
			state.request_application_commands(Id(2), false).is_none(),
			"one request per index while loading"
		);
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Permissions(crate::permissions::Event::Member {
				guild: Id(10),
				roles: model::Patch::Value(vec![]),
				timeout_until: model::Patch::Absent,
			}),
		});
		assert!(
			state.application_commands.loading,
			"member updates must not restart the index request"
		);
		state.select(Id(3));
		let mut command = command();
		command.contexts = None;
		command.guild_id = Some(Id(10));
		state.apply_application_commands(Id(2), request, Ok(vec![command]));
		assert_eq!(state.application_commands.commands.len(), 1);
		assert!(state.application_commands_cover(Id(3)));
		assert!(
			state.request_application_commands(Id(3), false).is_none(),
			"sibling channels share the guild index"
		);
		// Invalidating the guild marks the catalog stale and auto-retries on next `/`.
		state.apply(Envelope {
			generation: state.generation,
			event: Event::ApplicationCommandsInvalidated {
				guild: Some(Id(10)),
			},
		});
		assert!(state.application_commands.stale);
		assert!(state.request_application_commands(Id(3), false).is_some());
		assert!(!state.application_commands.stale);
	}

	#[test]
	fn human_dms_group_dms_external_apps_autocomplete_and_context_commands() {
		use model::permissions as p;
		// 1. Human DM & Group DM allow requesting commands and using context 2 (PRIVATE_CHANNEL).
		let mut dm = bot_state();
		dm.channels[0].recipients[0].kind = AccountKind::Human;
		assert!(dm.can_request_application_commands(Id(2)));
		let mut private_cmd = command();
		private_cmd.contexts = Some(vec![2]);
		private_cmd.integration_types = Some(vec![1]);
		private_cmd.user_installed = true;
		assert!(dm.can_use_application_command(Id(2), &private_cmd));
		let mut bot_only_cmd = command();
		bot_only_cmd.contexts = Some(vec![1]);
		assert!(!dm.can_use_application_command(Id(2), &bot_only_cmd));

		dm.channels[0].kind = 3; // Group DM
		assert!(dm.can_request_application_commands(Id(2)));
		assert!(dm.can_use_application_command(Id(2), &private_cmd));

		// 2. Guild enforces USE_EXTERNAL_APPS for user-installed commands.
		let mut guild_state = bot_state();
		guild_state.user = Some(guild_state.channels[0].recipients[0].clone());
		guild_state.channels[0].guild = Some(Id(10));
		guild_state.channels[0].kind = 0;
		guild_state.guilds.push(model::Guild {
			banner: None,
			default_message_notifications: None,
			id: Id(10),
			name: "Guild".into(),
			icon: None,
			emojis: None,
			stickers: None,
		});
		guild_state
			.permissions
			.replace(p::Snapshot {
				guilds: vec![p::Guild {
					id: Id(10),
					owner: None,
					roles: Some(vec![p::Role {
						id: Id(10),
						bits: p::VIEW_CHANNEL | p::SEND_MESSAGES | p::USE_APPLICATION_COMMANDS,
						name: "@everyone".into(),
						color: 0,
						secondary_color: None,
						tertiary_color: None,
						position: 0,
						hoist: false,
						managed: false,
					}]),
					member: Some(p::Member {
						roles: vec![],
						timeout_until: None,
					}),
				}],
				channels: vec![p::Channel {
					id: Id(2),
					guild: Id(10),
					overwrites: Some(vec![]),
				}],
			})
			.unwrap();
		let mut ext_cmd = command();
		ext_cmd.contexts = Some(vec![0, 2]);
		ext_cmd.integration_types = Some(vec![1]);
		ext_cmd.user_installed = true;
		assert!(
			!guild_state.can_use_application_command(Id(2), &ext_cmd),
			"external app denied without USE_EXTERNAL_APPS"
		);
		guild_state
			.update_permissions(crate::permissions::Event::Role {
				guild: Id(10),
				role: p::Role {
					id: Id(10),
					bits: p::VIEW_CHANNEL
						| p::SEND_MESSAGES | p::USE_APPLICATION_COMMANDS
						| p::USE_EXTERNAL_APPS,
					name: "@everyone".into(),
					color: 0,
					secondary_color: None,
					tertiary_color: None,
					position: 0,
					hoist: false,
					managed: false,
				},
			})
			.unwrap();
		assert!(guild_state.can_use_application_command(Id(2), &ext_cmd));

		// 3. Autocomplete state & bounding (<= 25 choices).
		let mut ac_cmd = command();
		ac_cmd.id = Id(50);
		ac_cmd.contexts = Some(vec![0]);
		ac_cmd.options = vec![schema::CommandOption {
			kind: 3,
			name: "city".into(),
			description: "City".into(),
			autocomplete: true,
			..Default::default()
		}];
		let mut msg_ctx_cmd = command();
		msg_ctx_cmd.id = Id(60);
		msg_ctx_cmd.kind = schema::MESSAGE;
		msg_ctx_cmd.name = "Translate Message".into();
		msg_ctx_cmd.description.clear();
		msg_ctx_cmd.options.clear();
		msg_ctx_cmd.contexts = Some(vec![0]);

		guild_state.application_commands.scope = Some(Id(10));
		guild_state.application_commands.commands = vec![ac_cmd, msg_ctx_cmd];

		let Some(Command::ApplicationCommandAutocomplete(ac_req)) = guild_state
			.request_application_command_autocomplete(
				Id(50),
				&[],
				&[("city".into(), "Par".into())],
				"city",
			)
		else {
			panic!("expected autocomplete request");
		};
		assert!(ac_req.valid());
		assert!(guild_state.application_commands.autocomplete.loading);
		let too_many: Vec<schema::Choice> = (0..30)
			.map(|i| schema::Choice {
				name: format!("Choice {i}"),
				value: schema::Value::String(format!("c{i}")),
			})
			.collect();
		guild_state.apply(Envelope {
			generation: guild_state.generation,
			event: Event::ApplicationCommandAutocomplete {
				nonce: ac_req.nonce,
				choices: too_many,
			},
		});
		assert!(!guild_state.application_commands.autocomplete.loading);
		assert_eq!(
			guild_state.application_commands.autocomplete.choices.len(),
			25
		);

		// 4. Context menu command (type 3 MESSAGE) hidden from slash commands and invokable.
		assert!(
			!guild_state
				.can_use_application_command(Id(2), &guild_state.application_commands.commands[1])
		);
		assert_eq!(
			guild_state.context_commands(Id(2), schema::MESSAGE).len(),
			1
		);
		let Command::InvokeContextCommand(ctx_req) = guild_state
			.prepare_context_command(Id(60), Id(999))
			.unwrap()
		else {
			panic!("expected InvokeContextCommand");
		};
		assert!(ctx_req.valid());
		assert_eq!(ctx_req.target_id, Id(999));
		assert!(guild_state.interactions.busy());
	}
}
