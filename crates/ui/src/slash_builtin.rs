//! Local slash commands. Server application commands are resolved separately.
use client_core::{Command, MAX_DRAFT_BYTES, State};
use model::Id;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Builtin {
	Ban,
	Gif,
	Giphy,
	Kick,
	Me,
	Msg,
	Nick,
	Shrug,
	Spoiler,
	Sticker,
	Tableflip,
	Tenor,
	Thread,
	Timeout,
	Tts,
	Unflip,
}

impl Builtin {
	pub fn available(self, state: &State, channel: Id) -> bool {
		if !state.can_compose(channel) {
			return false;
		}
		let guild = state.channel(channel).and_then(|c| c.guild);
		match self {
			Self::Gif
			| Self::Giphy
			| Self::Me
			| Self::Msg
			| Self::Shrug
			| Self::Spoiler
			| Self::Sticker
			| Self::Tableflip
			| Self::Tenor
			| Self::Unflip => true,
			Self::Tts => state.can_send_tts(channel),
			Self::Thread => state.can_create_thread(channel),
			Self::Nick => guild.is_some_and(|guild| {
				state
					.user
					.as_ref()
					.is_some_and(|own| state.can_edit_guild_nickname(guild, own.id))
			}),
			Self::Kick => {
				guild.is_some_and(|g| state.guild_permission(g, model::permissions::KICK_MEMBERS))
			}
			Self::Ban => {
				guild.is_some_and(|g| state.guild_permission(g, model::permissions::BAN_MEMBERS))
			}
			Self::Timeout => guild
				.is_some_and(|g| state.guild_permission(g, model::permissions::MODERATE_MEMBERS)),
		}
	}
}

pub(super) struct Descriptor {
	pub command: Builtin,
	pub name: &'static str,
	pub description: &'static str,
	pub usage: &'static str,
}

pub(super) const ALL: &[Descriptor] = &[
	Descriptor {
		command: Builtin::Ban,
		name: "ban",
		description: "Ban a server member.",
		usage: "/ban @user [reason]",
	},
	Descriptor {
		command: Builtin::Gif,
		name: "gif",
		description: "Search animated GIFs.",
		usage: "/gif [search]",
	},
	Descriptor {
		command: Builtin::Giphy,
		name: "giphy",
		description: "Search animated GIFs on GIPHY.",
		usage: "/giphy [search]",
	},
	Descriptor {
		command: Builtin::Kick,
		name: "kick",
		description: "Kick a server member.",
		usage: "/kick @user [reason]",
	},
	Descriptor {
		command: Builtin::Me,
		name: "me",
		description: "Display text with emphasis.",
		usage: "/me text",
	},
	Descriptor {
		command: Builtin::Msg,
		name: "msg",
		description: "Message a user.",
		usage: "/msg @user [message]",
	},
	Descriptor {
		command: Builtin::Nick,
		name: "nick",
		description: "Change your nickname on this server.",
		usage: "/nick [nickname]",
	},
	Descriptor {
		command: Builtin::Shrug,
		name: "shrug",
		description: "Append a shrug to your message.",
		usage: "/shrug [text]",
	},
	Descriptor {
		command: Builtin::Spoiler,
		name: "spoiler",
		description: "Wrap text in spoiler markers.",
		usage: "/spoiler text",
	},
	Descriptor {
		command: Builtin::Sticker,
		name: "sticker",
		description: "Search your stickers.",
		usage: "/sticker [search]",
	},
	Descriptor {
		command: Builtin::Tableflip,
		name: "tableflip",
		description: "Append a table flip to your message.",
		usage: "/tableflip [text]",
	},
	Descriptor {
		command: Builtin::Tenor,
		name: "tenor",
		description: "Search animated GIFs on Tenor.",
		usage: "/tenor [search]",
	},
	Descriptor {
		command: Builtin::Thread,
		name: "thread",
		description: "Create a new thread in this channel.",
		usage: "/thread [name]",
	},
	Descriptor {
		command: Builtin::Timeout,
		name: "timeout",
		description: "Time out a server member.",
		usage: "/timeout @user <duration> [reason]",
	},
	Descriptor {
		command: Builtin::Tts,
		name: "tts",
		description: "Send a text-to-speech message.",
		usage: "/tts message",
	},
	Descriptor {
		command: Builtin::Unflip,
		name: "unflip",
		description: "Put the table back.",
		usage: "/unflip [text]",
	},
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Invocation<'a> {
	pub command: Builtin,
	pub arguments: &'a str,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action<'a> {
	Text(String),
	Tts(String),
	Gifs(&'a str),
	Stickers(&'a str),
	Message {
		recipient: &'a str,
		text: &'a str,
	},
	Nick(&'a str),
	Thread(&'a str),
	Moderate {
		kind: crate::moderation::Kind,
		target: &'a str,
		choice: usize,
		reason: &'a str,
	},
}

/// Completion is only active for the leading command token, never inline text.
pub(super) fn query(draft: &str) -> Option<&str> {
	let query = draft.strip_prefix('/')?;
	(!query.chars().any(char::is_whitespace)).then_some(query)
}

/// Unknown commands remain available for server application-command lookup.
pub(super) fn parse(draft: &str) -> Option<Invocation<'_>> {
	let (name, arguments) = split_word(draft.strip_prefix('/')?);
	let command = ALL.iter().find(|entry| entry.name == name)?.command;
	Some(Invocation { command, arguments })
}

fn split_word(text: &str) -> (&str, &str) {
	let end = text.find(char::is_whitespace).unwrap_or(text.len());
	(&text[..end], text[end..].trim_start())
}

impl<'a> Invocation<'a> {
	pub fn action(self) -> Result<Action<'a>, &'static str> {
		const TOO_LONG: &str = "The slash command result exceeds the message length limit.";
		if self.arguments.len() > client_core::MAX_CONTENT * 4
			|| self.arguments.chars().count() > client_core::MAX_CONTENT
		{
			return Err(TOO_LONG);
		}
		let text = self.arguments;
		let content = match self.command {
			Builtin::Gif | Builtin::Tenor | Builtin::Giphy | Builtin::Sticker
				if text.chars().count() > 64 =>
			{
				return Err("Use up to 64 characters in a GIF or sticker search.");
			}
			Builtin::Gif | Builtin::Tenor | Builtin::Giphy => return Ok(Action::Gifs(text)),
			Builtin::Sticker => return Ok(Action::Stickers(text)),
			Builtin::Msg => {
				let (recipient, text) = split_word(text);
				if recipient.is_empty() {
					return Err("Choose a recipient: /msg @user [message]");
				}
				return Ok(Action::Message { recipient, text });
			}
			Builtin::Nick => {
				let nick = text.trim();
				if nick.chars().count() > 32 || nick.chars().any(char::is_control) {
					return Err(
						"Nicknames must be 32 characters or fewer with no control characters.",
					);
				}
				return Ok(Action::Nick(nick));
			}
			Builtin::Thread => {
				let name = text.trim();
				if name.chars().count() > 100 || name.chars().any(char::is_control) {
					return Err(
						"Thread names must be 100 characters or fewer with no control characters.",
					);
				}
				return Ok(Action::Thread(name));
			}
			Builtin::Kick => {
				let (target, reason) = split_word(text);
				if target.is_empty() {
					return Err("Choose a member: /kick @user [reason]");
				}
				return Ok(Action::Moderate {
					kind: crate::moderation::Kind::Kick,
					target,
					choice: 0,
					reason: reason.trim(),
				});
			}
			Builtin::Ban => {
				let (target, reason) = split_word(text);
				if target.is_empty() {
					return Err("Choose a member: /ban @user [reason]");
				}
				return Ok(Action::Moderate {
					kind: crate::moderation::Kind::Ban,
					target,
					choice: 0,
					reason: reason.trim(),
				});
			}
			Builtin::Timeout => {
				let (target, rest) = split_word(text);
				if target.is_empty() {
					return Err("Choose a member and duration: /timeout @user <duration> [reason]");
				}
				let (duration, reason) = split_word(rest);
				let Some(choice) = crate::moderation::parse_timeout_choice(duration) else {
					return Err("Use a duration like 60s, 5m, 10m, 1h, 1d, 1w, or off.");
				};
				return Ok(Action::Moderate {
					kind: crate::moderation::Kind::Timeout,
					target,
					choice,
					reason: reason.trim(),
				});
			}
			Builtin::Tts => {
				if text.trim().is_empty() {
					return Err("Add some text after /tts.");
				}
				return Ok(Action::Tts(text.to_owned()));
			}
			Builtin::Me | Builtin::Spoiler if text.trim().is_empty() => {
				return Err("Add some text after the slash command.");
			}
			Builtin::Me => format!("*{text}*"),
			Builtin::Spoiler => format!("||{text}||"),
			Builtin::Shrug | Builtin::Tableflip | Builtin::Unflip => {
				// Escape Markdown punctuation so the emoticon survives message rendering.
				let emoticon = match self.command {
					Builtin::Shrug => r"¯\\\_(ツ)\_/¯",
					Builtin::Tableflip => "(╯°□°)╯︵ ┻━┻",
					_ => "┬─┬ ノ( ゜-゜ノ)",
				};
				if text.is_empty() {
					emoticon.to_owned()
				} else {
					format!("{text} {emoticon}")
				}
			}
		};
		if content.chars().count() > client_core::MAX_CONTENT {
			return Err(TOO_LONG);
		}
		Ok(Action::Text(content))
	}
}

/// One pending DM handoff, bounded by the composer's 2,000-character input limit.
pub(super) struct PendingMessage {
	generation: u64,
	user: Id,
	origin: Id,
	source: String,
	text: String,
}

fn direct_channel(state: &State, user: Id) -> Option<Id> {
	state.channels.iter().find_map(|channel| {
		(channel.guild.is_none()
			&& channel.kind == 1
			&& channel.recipients.len() == 1
			&& channel.recipients[0].id == user)
			.then_some(channel.id)
	})
}

fn recipient(state: &State, channel: Id, query: &str) -> Result<Id, &'static str> {
	let token = query
		.strip_prefix("<@")
		.and_then(|text| text.strip_suffix('>'))
		.map(|text| text.strip_prefix('!').unwrap_or(text))
		.unwrap_or(query);
	let id = token.parse::<u64>().ok().filter(|id| *id != 0).map(Id);
	let name = query.strip_prefix('@').unwrap_or(query);
	let known = crate::mentions::known_users(state, channel);
	let mut found = None;
	for user in known.iter().chain(state.friends()).chain(
		state
			.channels
			.iter()
			.flat_map(|channel| &channel.recipients),
	) {
		if user.webhook
			|| state.user.as_ref().is_some_and(|owner| owner.id == user.id)
			|| state.user_blocked(user.id) == Some(true)
		{
			continue;
		}
		let matches = id.map_or_else(
			|| {
				user.name.eq_ignore_ascii_case(name)
					|| state
						.friend_username(user.id)
						.is_some_and(|username| username.eq_ignore_ascii_case(name))
			},
			|id| id == user.id,
		);
		if matches {
			if found.is_some_and(|id| id != user.id) {
				return Err("Several users match. Use a user mention or ID with /msg.");
			}
			found = Some(user.id);
		}
	}
	found.ok_or("User not found. Use a known user's mention, ID, or exact username with /msg.")
}

fn guild_member_target(
	state: &State,
	channel: Id,
	query: &str,
) -> Result<model::User, &'static str> {
	let token = query
		.strip_prefix("<@")
		.and_then(|text| text.strip_suffix('>'))
		.map(|text| text.strip_prefix('!').unwrap_or(text))
		.unwrap_or(query);
	let id = token.parse::<u64>().ok().filter(|id| *id != 0).map(Id);
	let name = query.strip_prefix('@').unwrap_or(query);
	let known = crate::mentions::known_users(state, channel);
	let mut found: Option<model::User> = None;
	for user in known.iter() {
		if user.webhook || state.user.as_ref().is_some_and(|owner| owner.id == user.id) {
			continue;
		}
		let matches = id.map_or_else(|| user.name.eq_ignore_ascii_case(name), |id| id == user.id);
		if matches {
			if found.as_ref().is_some_and(|other| other.id != user.id) {
				return Err("Several members match. Use a user mention or ID.");
			}
			found = Some(user.clone());
		}
	}
	found.ok_or("Member not found in this channel. Use a user mention, ID, or exact name.")
}

impl crate::MessagingUi {
	pub(super) fn handle_builtin_slash(
		&mut self,
		state: &mut State,
		channel: Id,
		ctx: &egui::Context,
		commands: &mut Vec<Command>,
	) -> bool {
		let Some(source) = state
			.drafts
			.get(&channel)
			.filter(|text| parse(text).is_some())
		else {
			return false;
		};
		let source = source.clone();
		let invocation = parse(&source).expect("recognized builtin");
		if !invocation.command.available(state, channel) {
			state.status = "You don't have permission to use this command in this channel.";
			return true;
		}
		let action = match invocation.action() {
			Ok(action) => action,
			Err(error) => {
				state.status = error;
				return true;
			}
		};
		if state.selected != Some(channel) || self.editing.is_some() || self.upload_busy {
			state.status = "Finish editing or uploading before using a slash command.";
			return true;
		}
		match action {
			Action::Text(content) | Action::Tts(content) => {
				let tts = matches!(invocation.command, Builtin::Tts);
				let content = if self
					.power_modules
					.is_enabled(model::PowerModuleId::ClearUrls)
				{
					crate::privacy_tools::clear_urls(&content)
				} else {
					content
				};
				let original_bytes = state.drafts.get(&channel).map_or(0, String::capacity);
				if state.draft_bytes().saturating_sub(original_bytes) + content.capacity()
					> MAX_DRAFT_BYTES
				{
					state.status =
						"Slash command exceeds the session input budget. Your draft was kept.";
					return true;
				}
				let original = state.drafts.insert(channel, content).expect("source draft");
				let files = self.selected_files();
				let wire_names: Vec<String> = files
					.iter()
					.map(model::StagedAttachment::wire_filename)
					.collect();
				let names: Vec<_> = wire_names.iter().map(String::as_str).collect();
				let prepared = if tts {
					state.prepare_send_tts_with_attachments(&names)
				} else {
					state.prepare_send_with_attachments(&names)
				};
				if let Some(command) = prepared {
					self.stage_pending_upload(ctx, &command);
					self.clear_draft(state, channel);
					self.timeline.follow_latest(state);
					commands.push(command);
				} else {
					state.drafts.insert(channel, original);
				}
			}
			Action::Gifs(query) => {
				self.emoji_picker.open_gifs(query);
				self.clear_draft(state, channel);
			}
			Action::Stickers(query) => {
				self.emoji_picker.search_stickers(query);
				self.clear_draft(state, channel);
			}
			Action::Nick(nick) => {
				let Some(guild) = state.channel(channel).and_then(|c| c.guild) else {
					state.status = "Server nicknames can only be changed inside a server.";
					return true;
				};
				let Some(own_id) = state.user.as_ref().map(|u| u.id) else {
					state.status = "Sign in before changing your nickname.";
					return true;
				};
				let action = model::server_admin::Action::SetOwnNickname {
					user: own_id,
					nick: nick.to_owned(),
				};
				if let Some(command) = state.request_server_admin(guild, action) {
					self.menu_role_change = true;
					self.clear_draft(state, channel);
					commands.push(command);
					state.status = if nick.is_empty() {
						"Clearing server nickname…"
					} else {
						"Updating server nickname…"
					};
				} else {
					state.status = "Unable to change your nickname right now.";
				}
			}
			Action::Thread(name) => {
				state.clear_channel_action_result(channel);
				self.thread_create.open(channel, None, name.to_owned());
				self.clear_draft(state, channel);
			}
			Action::Moderate {
				kind,
				target,
				choice,
				reason,
			} => {
				let Some(guild) = state.channel(channel).and_then(|c| c.guild) else {
					state.status = "Moderation commands are only available in servers.";
					return true;
				};
				let user = match guild_member_target(state, channel, target) {
					Ok(user) => user,
					Err(error) => {
						state.status = error;
						return true;
					}
				};
				let mut clean_reason = reason.to_owned();
				crate::moderation::sanitize_ban_reason(&mut clean_reason);
				let preview = kind.action(
					user.id,
					choice,
					(!clean_reason.is_empty()).then(|| clean_reason.clone()),
				);
				if !state.server_admin_action_allowed(guild, &preview) {
					state.status = "You don't have permission to moderate this member.";
					return true;
				}
				self.moderation
					.open_prefilled(guild, user, kind, choice, clean_reason, state);
				self.clear_draft(state, channel);
			}
			Action::Message {
				recipient: query,
				text,
			} => {
				if self.attachment.is_some() || !self.attachment_files.is_empty() {
					state.status = "Send or remove the selected attachments before using /msg.";
					return true;
				}
				if self.slash_direct.is_some() {
					state.status = "Wait for the previous direct message to open.";
					return true;
				}
				let user = match recipient(state, channel, query) {
					Ok(user) => user,
					Err(error) => {
						state.status = error;
						return true;
					}
				};
				let text = text.to_owned();
				if state.draft_bytes() + source.capacity() + text.capacity() > MAX_DRAFT_BYTES {
					state.status = "Clear some draft space before using /msg. Your draft was kept.";
					return true;
				}
				let pending = PendingMessage {
					generation: state.generation,
					user,
					origin: channel,
					source,
					text,
				};
				if let Some(target) = direct_channel(state, user) {
					if let Err(error) = self.check_slash_direct(state, &pending, target) {
						state.status = error;
						return true;
					}
					if let Some(command) = state.select(target) {
						commands.push(command);
					}
					if state.selected == Some(target) {
						self.stage_slash_direct(state, pending, target);
					}
				} else if state.friend(user).is_none() {
					state.status = "Open a DM with this user first, or choose a friend with /msg.";
				} else if let Some(command) = state.open_friend_dm(user) {
					self.slash_direct = Some(pending);
					commands.push(command);
				}
			}
		}
		true
	}

	pub(super) fn finish_slash_direct(&mut self, state: &mut State) {
		let Some(pending) = self.slash_direct.take() else {
			return;
		};
		if pending.generation != state.generation
			|| state.drafts.get(&pending.origin) != Some(&pending.source)
		{
			return;
		}
		if let Some(target) =
			direct_channel(state, pending.user).filter(|id| state.selected == Some(*id))
		{
			match self.check_slash_direct(state, &pending, target) {
				Ok(()) => self.stage_slash_direct(state, pending, target),
				Err(error) => state.status = error,
			}
		} else if state.selected == Some(pending.origin) && state.user_action_pending() {
			self.slash_direct = Some(pending);
		}
	}

	fn check_slash_direct(
		&self,
		state: &State,
		pending: &PendingMessage,
		target: Id,
	) -> Result<(), &'static str> {
		if !pending.text.is_empty()
			&& target != pending.origin
			&& state
				.drafts
				.get(&target)
				.is_some_and(|text| !text.is_empty())
		{
			return Err(
				"This DM already has a draft. Your /msg text was kept in the original conversation.",
			);
		}
		if !pending.text.is_empty()
			&& !state.drafts.contains_key(&target)
			&& state.drafts.len() >= 64
			&& self.draft_restore_pending
		{
			return Err("Draft budget full. Clear an existing draft before using /msg.");
		}
		let source_bytes = state
			.drafts
			.get(&pending.origin)
			.map_or(0, String::capacity);
		if state.draft_bytes().saturating_sub(source_bytes) + pending.text.capacity()
			> MAX_DRAFT_BYTES
		{
			return Err("Clear some draft space before using /msg. Your draft was kept.");
		}
		Ok(())
	}

	fn stage_slash_direct(&mut self, state: &mut State, pending: PendingMessage, target: Id) {
		self.clear_draft(state, pending.origin);
		if !pending.text.is_empty() {
			state.drafts.insert(target, pending.text);
			self.draft_changes.push(target);
		}
		self.focus_switched_composer = true;
		state.status = "Direct message opened. Review the message, then press Enter to send.";
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn builtins_preserve_text_resolve_actions_and_reject_invalid_input() {
		assert_eq!(query("/"), Some(""));
		assert_eq!(query("/shr"), Some("shr"));
		for literal in ["look /shrug", " /me hi", "/meow", "/unknown", "//me"] {
			assert_eq!(parse(literal), None);
		}
		assert_eq!(query("/me text"), None);
		for (input, expected) in [
			("/me  ahoj 世界\n🙂", "*ahoj 世界\n🙂*"),
			("/spoiler secret", "||secret||"),
		] {
			assert_eq!(
				parse(input).unwrap().action(),
				Ok(Action::Text(expected.into()))
			);
		}
		assert_eq!(
			parse("/gif cats").unwrap().action(),
			Ok(Action::Gifs("cats"))
		);
		assert_eq!(
			parse("/sticker").unwrap().action(),
			Ok(Action::Stickers(""))
		);
		assert_eq!(
			parse("/msg <@42> hello 世界").unwrap().action(),
			Ok(Action::Message {
				recipient: "<@42>",
				text: "hello 世界"
			})
		);
		for input in ["/me", "/spoiler\n\t", "/msg"] {
			assert!(parse(input).unwrap().action().is_err());
		}
		let fits = format!("/me {}", "🙂".repeat(client_core::MAX_CONTENT - 2));
		assert!(parse(&fits).unwrap().action().is_ok());
		let exceeds = format!("/shrug {}", "x".repeat(client_core::MAX_CONTENT - 7));
		assert!(parse(&exceeds).unwrap().action().is_err());
	}

	#[test]
	fn execution_sends_text_preserves_rejected_drafts_and_stages_direct_messages() {
		let mut state = test_support::demo_state();
		let mut ui = crate::MessagingUi::default();
		let ctx = egui::Context::default();
		let mut commands = Vec::new();
		let origin = state.selected.unwrap();
		state.drafts.insert(origin, "/me hello 世界".into());
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert!(
			matches!(&commands[0], Command::Send { content, channel, .. }
			if content == "*hello 世界*" && *channel == origin)
		);
		assert!(!state.drafts.contains_key(&origin));
		commands.clear();

		state.demo = false;
		state.gateway_connected = false;
		state
			.drafts
			.insert(origin, "/spoiler send during recovery".into());
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert!(
			matches!(&commands[0], Command::Send { content, channel, .. }
			if content == "||send during recovery||" && *channel == origin)
		);
		assert!(!state.drafts.contains_key(&origin));
		commands.clear();
		state.auth = client_core::auth::AuthState::Expired;
		state.drafts.insert(origin, "/spoiler keep me".into());
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert_eq!(state.drafts[&origin], "/spoiler keep me");
		assert!(commands.is_empty());
		state.auth = client_core::auth::AuthState::Authenticated;
		state.demo = true;

		ui.preview_attachment("keep.txt", 1, None);
		state.drafts.insert(origin, "/gif cats".into());
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert!(!state.drafts.contains_key(&origin));
		assert_eq!(
			ui.selected_files(),
			vec![model::StagedAttachment::new("keep.txt", 1)]
		);
		assert!(commands.is_empty());
		ui.attachment = None;
		ui.attachment_files.clear();

		let dm = state
			.channels
			.iter()
			.find(|channel| channel.kind == 1)
			.unwrap()
			.clone();
		let source = format!("/msg <@{}> hello", dm.recipients[0].id);
		state.drafts.insert(origin, source.clone());
		state.drafts.insert(dm.id, "existing draft".into());
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert_eq!(state.drafts[&origin], source);
		assert_eq!(state.drafts[&dm.id], "existing draft");
		assert_eq!(state.selected, Some(origin));
		state.drafts.remove(&dm.id);
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert_eq!(state.selected, Some(dm.id));
		assert_eq!(state.drafts[&dm.id], "hello");
		assert!(!state.drafts.contains_key(&origin));
		assert!(
			!commands
				.iter()
				.any(|command| matches!(command, Command::Send { .. }))
		);

		state.select(origin);
		commands.clear();
		state
			.drafts
			.insert(origin, "/msg robin.synthetic new conversation".into());
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		let Command::UserAction {
			action: client_core::user_actions::Action::OpenDm(user),
			request,
			..
		} = commands.remove(0)
		else {
			panic!("expected an explicit open-DM action");
		};
		assert!(ui.slash_direct.is_some());
		let mut opened = dm;
		opened.id = Id(991);
		opened.recipients = vec![state.friend(user).unwrap().clone()];
		state.apply(client_core::Envelope {
			generation: state.generation,
			event: client_core::Event::UserAction(client_core::user_actions::Event::DmOpened {
				user,
				request,
				result: Ok(Box::new(opened)),
			}),
		});
		state.select_opened_dm();
		ui.finish_slash_direct(&mut state);
		assert_eq!(state.selected, Some(Id(991)));
		assert_eq!(state.drafts[&Id(991)], "new conversation");
		assert!(!state.drafts.contains_key(&origin));
		assert!(ui.slash_direct.is_none());
	}

	#[test]
	fn extended_builtins_parse_gate_permissions_and_dispatch() {
		assert_eq!(
			parse("/tenor cats").unwrap().action(),
			Ok(Action::Gifs("cats"))
		);
		assert_eq!(
			parse("/giphy dogs").unwrap().action(),
			Ok(Action::Gifs("dogs"))
		);
		assert_eq!(
			parse("/tts hello world").unwrap().action(),
			Ok(Action::Tts("hello world".into()))
		);
		assert!(parse("/tts   ").unwrap().action().is_err());
		assert_eq!(
			parse("/nick NewName").unwrap().action(),
			Ok(Action::Nick("NewName"))
		);
		assert_eq!(parse("/nick").unwrap().action(), Ok(Action::Nick("")));
		assert_eq!(
			parse("/thread Release Notes").unwrap().action(),
			Ok(Action::Thread("Release Notes"))
		);
		assert_eq!(
			parse("/timeout <@77> 10m Spamming").unwrap().action(),
			Ok(Action::Moderate {
				kind: crate::moderation::Kind::Timeout,
				target: "<@77>",
				choice: 2,
				reason: "Spamming",
			})
		);
		assert!(parse("/timeout <@77> badunit").unwrap().action().is_err());
		assert_eq!(
			parse("/ban <@77> Raid").unwrap().action(),
			Ok(Action::Moderate {
				kind: crate::moderation::Kind::Ban,
				target: "<@77>",
				choice: 0,
				reason: "Raid",
			})
		);
		assert_eq!(
			parse("/kick <@77>").unwrap().action(),
			Ok(Action::Moderate {
				kind: crate::moderation::Kind::Kick,
				target: "<@77>",
				choice: 0,
				reason: "",
			})
		);

		let (mut state, mika) = crate::moderation::tests::owned_server_with_member();
		let origin = state.selected.unwrap();
		let ctx = egui::Context::default();
		let mut ui = crate::MessagingUi::default();
		let mut commands = Vec::new();

		// /tts sends with tts: true when permitted.
		state.drafts.insert(origin, "/tts alert".into());
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert!(matches!(
			commands.as_slice(),
			[Command::Send { content, tts: true, .. }] if content == "alert"
		));
		commands.clear();

		// /nick dispatches SetOwnNickname to PATCH /guilds/{guild}/members/@me.
		state.drafts.insert(origin, "/nick Captain".into());
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert!(matches!(
			commands.as_slice(),
			[Command::ServerAdmin { action, .. }]
			if matches!(action.as_ref(), model::server_admin::Action::SetOwnNickname { nick, .. } if nick == "Captain")
		));
		commands.clear();

		// /tenor and /giphy open the GIF picker and clear the draft.
		state.drafts.insert(origin, "/tenor kittens".into());
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert!(!state.drafts.contains_key(&origin));
		state.drafts.insert(origin, "/giphy puppies".into());
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert!(!state.drafts.contains_key(&origin));

		// /thread opens Create Thread dialog pre-filled.
		state.drafts.insert(origin, "/thread Planning".into());
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert!(!state.drafts.contains_key(&origin));

		// /timeout opens Moderation confirmation dialog without sending immediately.
		state
			.drafts
			.insert(origin, format!("/timeout <@{}> 5m Cool off", mika.id));
		assert!(ui.handle_builtin_slash(&mut state, origin, &ctx, &mut commands));
		assert!(!state.drafts.contains_key(&origin));
		assert!(
			commands.is_empty(),
			"moderation commands require dialog confirmation"
		);
	}
}
