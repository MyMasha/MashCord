//! Unofficial normal-user interaction submission; HTTP acceptance is not bot completion.
use crate::{DiscordApi, Failure};
use client_core::{
	application_commands::{AutocompleteRequest, ContextCommandRequest},
	interactions::{Data, Request},
};
use model::{
	Id,
	application_commands::{self as schema, Argument, Command, CommandOption},
};
use serde_json::{Value, json};
use std::{collections::BTreeSet, sync::Arc, time::Duration};
use wreq::StatusCode;

const MAX_ACCEPTED_RETRIES: u8 = 3;
const MAX_ACCEPTED_WAIT_SECS: f64 = 5.0;
#[cfg(not(test))]
const DEFAULT_ACCEPTED_WAIT: Duration = Duration::from_secs(5);
#[cfg(test)]
const DEFAULT_ACCEPTED_WAIT: Duration = Duration::from_millis(20);
const STILL_BUILDING: &str = "Discord is still building the application command list; try again";

fn component(c: &model::Component, depth: usize) -> Result<Value, Failure> {
	if depth > 8 {
		return Err(Failure::Capacity);
	}
	let mut out = json!({"type":c.kind});
	if c.id != 0 {
		out["id"] = json!(c.id);
	}
	match c.kind {
		1 => {
			out["components"] = c
				.components
				.iter()
				.filter(|c| c.kind != 10)
				.map(|c| component(c, depth + 1))
				.collect::<Result<Vec<_>, _>>()?
				.into()
		}
		18 => {
			out["component"] =
				component(c.component.as_deref().ok_or(Failure::Protocol)?, depth + 1)?
		}
		3..=8 | 19 | 21..=23 => {
			out["custom_id"] = json!(c.custom_id.as_ref().ok_or(Failure::Protocol)?);
			match c.kind {
				4 => out["value"] = json!(c.value.as_deref().unwrap_or_default()),
				21 => out["value"] = json!(c.value),
				23 => out["value"] = json!(c.checked.unwrap_or(false)),
				_ => out["values"] = json!(c.values),
			}
		}
		_ => return Err(Failure::Protocol),
	}
	Ok(out)
}

fn walk_argument_uploads(args: &[Argument], count: usize, seen: &mut BTreeSet<usize>) -> bool {
	for arg in args {
		if arg.kind == 11 {
			let valid = match &arg.value {
				Some(schema::Value::String(v)) => v
					.parse::<usize>()
					.ok()
					.is_some_and(|i| i < count && i.to_string() == *v && seen.insert(i)),
				Some(schema::Value::Integer(n)) => usize::try_from(*n)
					.ok()
					.is_some_and(|i| i < count && seen.insert(i)),
				_ => false,
			};
			if !valid {
				return false;
			}
		}
		if !walk_argument_uploads(&arg.options, count, seen) {
			return false;
		}
	}
	true
}

pub(crate) fn valid_uploads(request: &Request, count: usize) -> bool {
	fn walk(c: &model::Component, count: usize, seen: &mut BTreeSet<usize>) -> bool {
		if c.kind == 19
			&& !c.values.iter().all(|v| {
				v.parse::<usize>()
					.ok()
					.is_some_and(|i| i < count && i.to_string() == *v && seen.insert(i))
			}) {
			return false;
		}
		c.components
			.iter()
			.chain(c.component.as_deref())
			.all(|c| walk(c, count, seen))
	}
	let mut seen = BTreeSet::new();
	match &request.data {
		Data::ApplicationCommand { invocation } => {
			walk_argument_uploads(&invocation.options, count, &mut seen) && seen.len() == count
		}
		Data::Modal { components, .. } => {
			components.iter().all(|c| walk(c, count, &mut seen)) && seen.len() == count
		}
		_ => count == 0,
	}
}

fn wire_application_command(command: &Command) -> Value {
	if !command.raw.is_empty()
		&& let Ok(mut parsed) = serde_json::from_str::<Value>(&command.raw)
		&& let Some(obj) = parsed.as_object_mut()
	{
		obj.remove("application_name");
		obj.remove("application_icon");
		obj.remove("application_permissions");
		return parsed;
	}
	serde_json::to_value(command).unwrap_or_else(|_| json!({}))
}

fn wire_options(schema: &[CommandOption], args: &[Argument]) -> Vec<Value> {
	args.iter()
		.map(|arg| {
			let option = schema.iter().find(|o| {
				(o.name == arg.name || o.name_default.as_deref() == Some(arg.name.as_str()))
					&& o.kind == arg.kind
			});
			let wire_name = option.map_or(arg.name.as_str(), CommandOption::canonical_name);
			let mut obj = json!({
				"type": arg.kind,
				"name": wire_name,
			});
			if let Some(value) = &arg.value {
				obj["value"] = json!(value);
			}
			if !arg.options.is_empty() {
				let nested_schema = option.map_or(&[][..], |o| o.options.as_slice());
				obj["options"] = json!(wire_options(nested_schema, &arg.options));
			}
			if arg.focused {
				obj["focused"] = json!(true);
			}
			obj
		})
		.collect()
}

fn accepted_delay(bytes: &[u8]) -> Duration {
	let retry_after = discord_protocol::decode::<discord_protocol::ErrorBody>(bytes)
		.ok()
		.and_then(|body| body.retry_after)
		.filter(|seconds| seconds.is_finite() && *seconds > 0.0);
	match retry_after {
		Some(seconds) => Duration::from_secs_f64(seconds.min(MAX_ACCEPTED_WAIT_SECS)),
		None => DEFAULT_ACCEPTED_WAIT,
	}
}

fn merge_user_commands(commands: &mut Vec<Command>, user_commands: Vec<Command>) {
	let mut seen_ids: BTreeSet<Id> = commands.iter().map(|c| c.id).collect();
	let mut seen_perm_arcs: BTreeSet<usize> = commands
		.iter()
		.map(|c| Arc::as_ptr(&c.application_permissions) as usize)
		.collect();
	let mut total_bytes = schema::catalog_bytes(commands);
	for mut command in user_commands {
		if commands.len() >= schema::MAX_COMMANDS {
			break;
		}
		if !seen_ids.insert(command.id) {
			continue;
		}
		command.user_installed = true;
		let perm_ptr = Arc::as_ptr(&command.application_permissions) as usize;
		let perm_bytes = if seen_perm_arcs.contains(&perm_ptr) {
			0
		} else {
			command.application_permissions.bytes()
		};
		let next_bytes = total_bytes
			.saturating_add(command.own_bytes())
			.saturating_add(perm_bytes);
		if next_bytes > schema::MAX_CATALOG_BYTES {
			break;
		}
		seen_perm_arcs.insert(perm_ptr);
		total_bytes = next_bytes;
		commands.push(command);
	}
	commands.shrink_to_fit();
}

impl DiscordApi {
	async fn command_index(
		&self,
		path: &str,
		guild: Option<Id>,
	) -> Result<Vec<Command>, (Option<StatusCode>, Failure)> {
		for attempt in 0..=MAX_ACCEPTED_RETRIES {
			let mut status = None;
			let bytes = self
				.request_limited_status(
					wreq::Method::GET,
					path,
					None,
					discord_protocol::MAX_WIRE,
					&mut status,
				)
				.await
				.map_err(|failure| {
					let mapped = match failure {
						Failure::Capacity => {
							Failure::ProtocolAt("Application commands exceed the catalog limit")
						}
						failure => failure,
					};
					(status, mapped)
				})?;
			if status == Some(StatusCode::ACCEPTED) {
				if attempt == MAX_ACCEPTED_RETRIES {
					return Err((status, Failure::ProtocolAt(STILL_BUILDING)));
				}
				let wait = accepted_delay(&bytes);
				tokio::select! {
					() = tokio::time::sleep(wait) => {}
					failure = self.terminal_failure() => return Err((status, failure)),
				}
				continue;
			}
			return discord_protocol::application_commands::decode(&bytes, guild).map_err(|_| {
				(
					status,
					Failure::ProtocolAt(
						"Application commands are unsupported or exceed the catalog limit",
					),
				)
			});
		}
		Err((
			Some(StatusCode::ACCEPTED),
			Failure::ProtocolAt(STILL_BUILDING),
		))
	}

	pub(crate) async fn application_commands(
		&self,
		channel: Id,
		guild: Option<Id>,
	) -> Result<Vec<Command>, Failure> {
		if channel.0 == 0 || guild.is_some_and(|id| id.0 == 0) {
			return Err(Failure::Protocol);
		}
		let mut commands = if let Some(guild_id) = guild {
			let path = format!("/guilds/{guild_id}/application-command-index");
			match self.command_index(&path, Some(guild_id)).await {
				Ok(commands) => commands,
				Err((Some(StatusCode::NOT_FOUND | StatusCode::BAD_REQUEST), _)) => {
					let fallback = format!(
						"/channels/{channel}/application-commands/search?type=1&include_applications=true"
					);
					self.command_index(&fallback, Some(guild_id))
						.await
						.map_err(|(_, failure)| failure)?
				}
				Err((_, failure)) => return Err(failure),
			}
		} else {
			let path = format!("/channels/{channel}/application-command-index");
			match self.command_index(&path, None).await {
				Ok(commands) => commands,
				Err((Some(StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND), _)) => Vec::new(),
				Err((_, failure)) => return Err(failure),
			}
		};

		// Always fetch and merge user-installed application commands best-effort.
		match self
			.command_index("/users/@me/application-command-index", guild)
			.await
		{
			Ok(user_commands) => merge_user_commands(&mut commands, user_commands),
			Err((_, failure)) if crate::ends_optional_session(failure) => return Err(failure),
			Err(_) => {}
		}
		Ok(commands)
	}

	pub fn interaction_session(
		&self,
		session: Option<zeroize::Zeroizing<String>>,
	) -> Result<(), Failure> {
		*self
			.interaction_session
			.lock()
			.map_err(|_| Failure::Protocol)? = session;
		Ok(())
	}

	fn current_interaction_session(&self) -> Result<zeroize::Zeroizing<String>, Failure> {
		self.interaction_session
			.lock()
			.map_err(|_| Failure::Protocol)?
			.clone()
			.ok_or(Failure::ProtocolAt(
				"Interaction unavailable while reconnecting",
			))
	}

	pub(crate) async fn interaction(
		&self,
		request: &Request,
		attachments: Option<Vec<Value>>,
	) -> Result<(), Failure> {
		if !request.valid() || !valid_uploads(request, attachments.as_ref().map_or(0, Vec::len)) {
			return Err(Failure::ProtocolAt("Invalid interaction; nothing was sent"));
		}
		let session = self.current_interaction_session()?;
		let (kind, mut data, analytics_location) = match &request.data {
			Data::ApplicationCommand { invocation } => {
				let command = &invocation.command;
				let mut data = json!({
					"type": command.kind,
					"id": command.id,
					"version": command.version,
					"name": command.canonical_name(),
					"application_command": wire_application_command(command),
					"options": wire_options(&command.options, &invocation.options),
					"attachments": []
				});
				if let Some(guild) = command.guild_id {
					data["guild_id"] = json!(guild);
				}
				(2u8, data, Some("slash_ui"))
			}
			Data::Component {
				custom_id,
				component_type,
				values,
			} => {
				let mut data = json!({"custom_id":custom_id,"component_type":component_type});
				if *component_type != 2 {
					data["values"] = json!(values);
				}
				(3u8, data, None)
			}
			Data::Modal {
				id,
				custom_id,
				components,
			} => {
				let components = components
					.iter()
					.filter(|c| c.kind != 10)
					.map(|c| component(c, 0))
					.collect::<Result<Vec<_>, _>>()?;
				(
					5u8,
					json!({"id":id,"custom_id":custom_id,"components":components}),
					None,
				)
			}
		};
		if let Some(attachments) = attachments {
			if !matches!(kind, 2 | 5) {
				return Err(Failure::Protocol);
			}
			data["attachments"] = attachments.into();
		}
		let mut body = json!({
			"type": kind,
			"application_id": request.application_id,
			"channel_id": request.channel_id,
			"session_id": session.as_str(),
			"nonce": request.nonce,
			"data": data
		});
		if let Some(location) = analytics_location {
			body["analytics_location"] = json!(location);
		}
		if let Some(guild) = request.guild_id {
			body["guild_id"] = json!(guild);
		}
		if kind == 3 {
			body["message_id"] = json!(request.message_id.ok_or(Failure::Protocol)?);
			body["message_flags"] = json!(request.message_flags);
		}
		if serde_json::to_vec(&body)
			.map_err(|_| Failure::Protocol)?
			.len() > 256 * 1024
		{
			return Err(Failure::ProtocolAt(
				"Interaction is too large; nothing was sent",
			));
		}
		self.request_limited(wreq::Method::POST, "/interactions", Some(body), 64 * 1024)
			.await
			.map(|_| ())
	}

	pub(crate) async fn autocomplete(&self, request: &AutocompleteRequest) -> Result<(), Failure> {
		if !request.valid() {
			return Err(Failure::ProtocolAt(
				"Invalid autocomplete request; nothing was sent",
			));
		}
		let session = self.current_interaction_session()?;
		let command = &request.command;
		let mut data = json!({
			"type": schema::CHAT_INPUT,
			"id": command.id,
			"version": command.version,
			"name": command.canonical_name(),
			"application_command": wire_application_command(command),
			"options": wire_options(&command.options, &request.options),
			"attachments": []
		});
		if let Some(guild) = command.guild_id {
			data["guild_id"] = json!(guild);
		}
		let mut body = json!({
			"type": 4u8,
			"application_id": request.application_id,
			"channel_id": request.channel_id,
			"session_id": session.as_str(),
			"nonce": request.nonce,
			"analytics_location": "slash_ui",
			"data": data
		});
		if let Some(guild) = request.guild_id {
			body["guild_id"] = json!(guild);
		}
		if serde_json::to_vec(&body)
			.map_err(|_| Failure::Protocol)?
			.len() > 256 * 1024
		{
			return Err(Failure::ProtocolAt(
				"Autocomplete request is too large; nothing was sent",
			));
		}
		self.request_limited(wreq::Method::POST, "/interactions", Some(body), 64 * 1024)
			.await
			.map(|_| ())
	}

	pub(crate) async fn context_command(
		&self,
		request: &ContextCommandRequest,
	) -> Result<(), Failure> {
		if !request.valid() {
			return Err(Failure::ProtocolAt(
				"Invalid context command; nothing was sent",
			));
		}
		let session = self.current_interaction_session()?;
		let command = &request.command;
		let mut data = json!({
			"type": command.kind,
			"id": command.id,
			"version": command.version,
			"name": command.canonical_name(),
			"target_id": request.target_id,
			"application_command": wire_application_command(command),
			"attachments": []
		});
		if let Some(guild) = command.guild_id {
			data["guild_id"] = json!(guild);
		}
		let mut body = json!({
			"type": 2u8,
			"application_id": request.application_id,
			"channel_id": request.channel_id,
			"session_id": session.as_str(),
			"nonce": request.nonce,
			"analytics_location": "slash_ui",
			"data": data
		});
		if let Some(guild) = request.guild_id {
			body["guild_id"] = json!(guild);
		}
		if serde_json::to_vec(&body)
			.map_err(|_| Failure::Protocol)?
			.len() > 256 * 1024
		{
			return Err(Failure::ProtocolAt(
				"Interaction is too large; nothing was sent",
			));
		}
		self.request_limited(wreq::Method::POST, "/interactions", Some(body), 64 * 1024)
			.await
			.map(|_| ())
	}
}

pub(crate) fn valid_file_types(request: &Request, sources: &[crate::upload::Source]) -> bool {
	fn valid(component: &model::Component, sources: &[crate::upload::Source]) -> bool {
		(component.kind != 19
			|| component.values.iter().all(|value| {
				value
					.parse::<usize>()
					.ok()
					.and_then(|i| sources.get(i))
					.is_some_and(|source| component.accepts_file(source.filename()))
			})) && component
			.components
			.iter()
			.chain(component.component.as_deref())
			.all(|c| valid(c, sources))
	}
	match &request.data {
		Data::ApplicationCommand { .. } => valid_uploads(request, sources.len()),
		Data::Modal { components, .. } => components.iter().all(|c| valid(c, sources)),
		_ => sources.is_empty(),
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use client_core::{Command as CoreCommand, Event, auth::SessionSecret};
	use model::application_commands::{Invocation, Value as ArgumentValue};
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::TcpListener,
	};

	async fn read_request(socket: &mut tokio::net::TcpStream) -> (String, Vec<u8>) {
		let mut bytes = Vec::new();
		let (header_end, length) = loop {
			let mut chunk = [0; 2048];
			let read = socket.read(&mut chunk).await.unwrap();
			assert!(read > 0);
			bytes.extend_from_slice(&chunk[..read]);
			assert!(bytes.len() <= 64 * 1024);
			if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
				let headers = std::str::from_utf8(&bytes[..end]).unwrap();
				let length = headers
					.lines()
					.find_map(|line| {
						let (key, value) = line.split_once(':')?;
						key.eq_ignore_ascii_case("content-length")
							.then(|| value.trim().parse::<usize>().unwrap())
					})
					.unwrap_or(0);
				if bytes.len() >= end + 4 + length {
					break (end + 4, length);
				}
			}
		};
		let headers = std::str::from_utf8(&bytes[..header_end])
			.unwrap()
			.to_owned();
		let body = bytes[header_end..header_end + length].to_vec();
		(headers, body)
	}

	async fn write_response(socket: &mut tokio::net::TcpStream, status: &str, body: &str) {
		socket
			.write_all(
				format!(
					"HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
					body.len()
				)
				.as_bytes(),
			)
			.await
			.unwrap();
	}

	fn test_api(addr: std::net::SocketAddr) -> DiscordApi {
		let mut api = DiscordApi::new(Arc::new(
			SessionSecret::from_owner_input("SYNTHETIC_SLASH_TOKEN".into()).unwrap(),
		))
		.unwrap();
		api.base = format!("http://{addr}");
		api.interaction_session(Some(zeroize::Zeroizing::new("synthetic-session".into())))
			.unwrap();
		api
	}

	#[tokio::test]
	async fn slash_catalog_and_submission_use_typed_bounded_account_transport() {
		tokio::time::timeout(Duration::from_secs(10), async {
			let definition = json!({
				"type": 1,
				"id": "10",
				"version": "11",
				"application_id": "12",
				"name": "inspecter",
				"name_default": "inspect",
				"description": "Inspect a synthetic member",
				"contexts": [0],
				"dm_permission": false,
				"default_member_permissions": "0",
				"permissions": {"user": true, "roles": {"20": false, "55": true}, "channels": {"19": false, "21": true}},
				"options": [{
					"type": 2,
					"name": "utilitaire",
					"name_default": "utility",
					"description": "Tools",
					"options": [{
						"type": 1,
						"name": "membre",
						"name_default": "member",
						"description": "Member",
						"options": [
							{"type": 3, "name": "etiquette", "name_default": "label", "description": "Label", "required": true, "max_length": 20},
							{"type": 5, "name": "prive", "name_default": "private", "description": "Private"},
							{"type": 6, "name": "utilisateur", "name_default": "user", "description": "User"}
						]
					}]
				}]
			});
			let index = json!({
				"application_commands": [
					definition,
					{"type": 4},
					{"type": 1, "nsfw": true},
					{"type": 1, "contexts": [1]},
					{"type": 1, "guild_id": "99"}
				],
				"applications": [{
					"id": "12",
					"name": "Synthetic App",
					"icon": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
					"permissions": {"user": false, "roles": {"20": true}, "channels": {"19": true}}
				}]
			})
			.to_string();
			let empty_me = json!({"application_commands": [], "applications": []}).to_string();
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let api = test_api(listener.local_addr().unwrap());
			let server = tokio::spawn(async move {
				for step in 0..4 {
					let (mut socket, _) = listener.accept().await.unwrap();
					let (headers, body) = read_request(&mut socket).await;
					assert!(headers.contains("SYNTHETIC_SLASH_TOKEN"));
					match step {
						0 => {
							assert!(headers.starts_with(
								"GET /guilds/20/application-command-index HTTP/1.1\r\n"
							));
							write_response(&mut socket, "200 OK", &index).await;
						}
						1 => {
							assert!(headers.starts_with(
								"GET /users/@me/application-command-index HTTP/1.1\r\n"
							));
							write_response(&mut socket, "200 OK", &empty_me).await;
						}
						2 => {
							assert!(headers.starts_with("POST /interactions HTTP/1.1\r\n"));
							let body: Value = serde_json::from_slice(&body).unwrap();
							assert_eq!(body["type"], 2);
							assert_eq!(body["application_id"], "12");
							assert_eq!(body["guild_id"], "20");
							assert_eq!(body["channel_id"], "21");
							assert_eq!(body["session_id"], "synthetic-session");
							assert_eq!(body["nonce"], "123");
							assert_eq!(body["analytics_location"], "slash_ui");
							assert_eq!(body["data"]["type"], 1);
							assert_eq!(body["data"]["id"], "10");
							assert_eq!(body["data"]["version"], "11");
							assert_eq!(body["data"]["name"], "inspect");
							assert!(body["data"].get("guild_id").is_none());
							assert!(body.get("message_id").is_none());
							// Raw Discord command echoed with original wire fields, without internal fields.
							assert_eq!(body["data"]["application_command"]["dm_permission"], false);
							assert_eq!(
								body["data"]["application_command"]["default_member_permissions"],
								"0"
							);
							for internal in [
								"application_name",
								"application_icon",
								"application_permissions",
							] {
								assert!(
									body["data"]["application_command"].get(internal).is_none()
								);
							}
							assert_eq!(body["data"]["attachments"], json!([]));
							assert_eq!(
								body["data"]["options"],
								json!([{"type":2,"name":"utility","options":[
									{"type":1,"name":"member","options":[
										{"type":3,"name":"label","value":"Hello"},
										{"type":5,"name":"private","value":false},
										{"type":6,"name":"user","value":"55"}
									]}
								]}])
							);
							write_response(&mut socket, "204 No Content", "").await;
						}
						_ => {
							assert!(headers.starts_with(
								"GET /guilds/20/application-command-index HTTP/1.1\r\n"
							));
							socket
								.write_all(
									format!(
										"HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
										discord_protocol::MAX_WIRE + 1
									)
									.as_bytes(),
								)
								.await
								.unwrap();
						}
					}
				}
			});

			let Event::ApplicationCommands {
				channel: Id(21),
				request: 7,
				result: Ok(mut commands),
			} = api
				.execute(CoreCommand::ApplicationCommands {
					channel: Id(21),
					guild: Some(Id(20)),
					request: 7,
				})
				.await
			else {
				panic!("catalog failed")
			};
			assert_eq!(commands.len(), 1);
			let command = commands.remove(0);
			assert_eq!(command.application_name, "Synthetic App");
			assert_eq!(
				command.application_icon.as_deref(),
				Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
			);
			assert_eq!(command.default_member_permissions, Some(0));
			assert_eq!(command.permissions.user, Some(true));
			assert_eq!(command.permissions.roles.get(&Id(20)), Some(&false));
			assert_eq!(command.permissions.roles.get(&Id(55)), Some(&true));
			assert_eq!(command.permissions.channels.get(&Id(19)), Some(&false));
			assert_eq!(command.permissions.channels.get(&Id(21)), Some(&true));
			assert_eq!(command.application_permissions.user, Some(false));
			assert_eq!(
				command.application_permissions.roles.get(&Id(20)),
				Some(&true)
			);
			assert_eq!(
				command.application_permissions.channels.get(&Id(19)),
				Some(&true)
			);
			let mut no_permissions = command.clone();
			no_permissions.permissions = Default::default();
			no_permissions.application_permissions = Arc::new(Default::default());
			assert!(command.bytes() > no_permissions.bytes());

			let value = |kind, name: &str, value| Argument {
				kind,
				name: name.into(),
				value: Some(value),
				options: vec![],
				focused: false,
			};
			let invocation = Invocation {
				command,
				options: vec![Argument {
					kind: 2,
					name: "utilitaire".into(),
					value: None,
					focused: false,
					options: vec![Argument {
						kind: 1,
						name: "membre".into(),
						value: None,
						focused: false,
						options: vec![
							value(3, "etiquette", ArgumentValue::String("Hello".into())),
							value(5, "prive", ArgumentValue::Boolean(false)),
							value(6, "utilisateur", ArgumentValue::String("55".into())),
						],
					}],
				}],
			};
			let request = Request {
				request: 8,
				nonce: "123".into(),
				application_id: Id(12),
				channel_id: Id(21),
				guild_id: Some(Id(20)),
				message_id: None,
				message_flags: 0,
				data: Data::ApplicationCommand {
					invocation: Box::new(invocation),
				},
			};
			assert!(api.interaction(&request, None).await.is_ok());
			assert!(matches!(
				api.application_commands(Id(21), Some(Id(20))).await,
				Err(Failure::ProtocolAt(
					"Application commands exceed the catalog limit"
				))
			));
			assert!(!api.stopped());
			server.await.unwrap();

			// Resilient decoder assertions: invalid entries are skipped per entry, valid ones survive.
			let invalid_icon = serde_json::to_vec(&json!({
				"application_commands": [{
					"id": "10", "version": "11", "application_id": "12",
					"type": 1, "name": "ping", "description": "Ping"
				}],
				"applications": [{"id": "12", "name": "Synthetic App", "icon": "../other"}]
			}))
			.unwrap();
			assert!(
				discord_protocol::application_commands::decode(&invalid_icon, Some(Id(20)))
					.unwrap()[0]
					.application_icon
					.is_none()
			);
			let mut permission_index: Value = serde_json::from_slice(&invalid_icon).unwrap();
			let decode_permissions = |index: &Value| {
				discord_protocol::application_commands::decode(
					&serde_json::to_vec(index).unwrap(),
					Some(Id(20)),
				)
			};
			let bare = decode_permissions(&permission_index).unwrap().remove(0);
			assert_eq!(bare.default_member_permissions, None);
			assert_eq!(bare.permissions, Default::default());
			assert_eq!(*bare.application_permissions, Default::default());
			for bits in [
				Value::Null,
				json!(0),
				json!("0"),
				json!(u128::MAX.to_string()),
			] {
				permission_index["application_commands"][0]["default_member_permissions"] = bits;
				assert_eq!(decode_permissions(&permission_index).unwrap().len(), 1);
			}
			for bits in [
				json!(-1),
				json!(""),
				json!("-1"),
				json!(format!("{}0", u128::MAX)),
			] {
				permission_index["application_commands"][0]["default_member_permissions"] = bits;
				// Bad command entry is skipped per entry rather than poisoning the catalog.
				assert!(decode_permissions(&permission_index).unwrap().is_empty());
			}
			permission_index["application_commands"][0]["default_member_permissions"] = Value::Null;
			let roles: serde_json::Map<_, _> =
				(1..=100).map(|id| (id.to_string(), json!(true))).collect();
			for application_layer in [false, true] {
				let (rows, other) = if application_layer {
					("applications", "application_commands")
				} else {
					("application_commands", "applications")
				};
				permission_index[other][0]["permissions"] = Value::Null;
				permission_index[rows][0]["permissions"] = json!({"roles": roles});
				assert_eq!(decode_permissions(&permission_index).unwrap().len(), 1);
				// 100 roles + current-user boolean is now valid!
				permission_index[rows][0]["permissions"] = json!({"roles": roles, "user": false});
				assert_eq!(decode_permissions(&permission_index).unwrap().len(), 1);
				// 101 roles is rejected for that app/command (skipped per entry).
				permission_index[rows][0]["permissions"]["roles"]["101"] = json!(true);
				assert!(decode_permissions(&permission_index).unwrap().is_empty());
				permission_index[rows][0]["permissions"] = json!({"roles": {"0": true}});
				assert!(decode_permissions(&permission_index).unwrap().is_empty());
				permission_index[rows][0]["permissions"] = json!({"roles": {"20": true}});
				let duplicate = serde_json::to_string(&permission_index)
					.unwrap()
					.replace("\"20\":true", "\"20\":true,\"20\":false");
				assert!(
					discord_protocol::application_commands::decode(
						duplicate.as_bytes(),
						Some(Id(20))
					)
					.unwrap()
					.is_empty()
				);
			}
			// 800 commands sharing one application's 100 role overwrites succeed via Arc sharing.
			permission_index["applications"][0]["permissions"] = json!({"roles": roles});
			permission_index["application_commands"][0]["permissions"] = Value::Null;
			let repeated = (100..900)
				.map(|id| {
					let mut command = permission_index["application_commands"][0].clone();
					command["id"] = json!(id.to_string());
					command
				})
				.collect::<Vec<_>>();
			permission_index["application_commands"] = json!(repeated);
			assert_eq!(decode_permissions(&permission_index).unwrap().len(), 800);
			assert!(
				discord_protocol::application_commands::decode(
					&vec![b' '; discord_protocol::MAX_WIRE + 1],
					Some(Id(20))
				)
				.is_err()
			);
		})
		.await
		.unwrap();
	}

	#[tokio::test]
	async fn accepted_202_retries_then_returns_building_error() {
		tokio::time::timeout(Duration::from_secs(10), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let api = test_api(listener.local_addr().unwrap());
			let ok_body = json!({
				"application_commands": [{
					"id": "10", "version": "1", "application_id": "12",
					"name": "ping", "description": "Ping"
				}],
				"applications": [{"id": "12", "name": "Bot"}]
			})
			.to_string();
			let empty_me = json!({"application_commands": [], "applications": []}).to_string();
			let server = tokio::spawn(async move {
				// First call: 202 -> 200 OK -> /users/@me 200 OK.
				let (mut s1, _) = listener.accept().await.unwrap();
				let (h1, _) = read_request(&mut s1).await;
				assert!(h1.starts_with("GET /guilds/20/application-command-index HTTP/1.1\r\n"));
				write_response(
					&mut s1,
					"202 Accepted",
					r#"{"code":110000,"retry_after":0.01}"#,
				)
				.await;

				let (mut s2, _) = listener.accept().await.unwrap();
				let (h2, _) = read_request(&mut s2).await;
				assert!(h2.starts_with("GET /guilds/20/application-command-index HTTP/1.1\r\n"));
				write_response(&mut s2, "200 OK", &ok_body).await;

				let (mut s3, _) = listener.accept().await.unwrap();
				let (h3, _) = read_request(&mut s3).await;
				assert!(h3.starts_with("GET /users/@me/application-command-index HTTP/1.1\r\n"));
				write_response(&mut s3, "200 OK", &empty_me).await;

				// Second call: 4 consecutive 202 responses exhaust the 3 retries.
				for _ in 0..4 {
					let (mut s, _) = listener.accept().await.unwrap();
					let _ = read_request(&mut s).await;
					write_response(
						&mut s,
						"202 Accepted",
						r#"{"code":110000,"retry_after":0.01}"#,
					)
					.await;
				}
			});

			let cmds = api
				.application_commands(Id(21), Some(Id(20)))
				.await
				.unwrap();
			assert_eq!(cmds.len(), 1);
			let err = api
				.application_commands(Id(21), Some(Id(20)))
				.await
				.unwrap_err();
			assert_eq!(err, Failure::ProtocolAt(STILL_BUILDING));
			server.await.unwrap();
		})
		.await
		.unwrap();
	}

	#[tokio::test]
	async fn guild_search_fallback_dm_404_and_user_installed_merge_dedup() {
		tokio::time::timeout(Duration::from_secs(10), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let api = test_api(listener.local_addr().unwrap());
			let guild_search = json!({
				"application_commands": [{
					"id": "10", "version": "1", "application_id": "12",
					"name": "guildcmd", "description": "Guild cmd", "contexts": [0]
				}],
				"applications": [{"id": "12", "name": "Guild App"}]
			})
			.to_string();
			let me_index = json!({
				"application_commands": [
					{
						"id": "10", "version": "1", "application_id": "12",
						"name": "guildcmd", "description": "Duplicate id", "contexts": [0, 2]
					},
					{
						"id": "99", "version": "2", "application_id": "77",
						"name": "usercmd", "description": "User installed",
						"contexts": [0, 2], "integration_types": [1]
					}
				],
				"applications": [{"id": "77", "name": "User App"}]
			})
			.to_string();
			let server = tokio::spawn(async move {
				// 1. Guild 404 -> search fallback -> /users/@me merge.
				let (mut s1, _) = listener.accept().await.unwrap();
				let (h1, _) = read_request(&mut s1).await;
				assert!(h1.starts_with("GET /guilds/20/application-command-index HTTP/1.1\r\n"));
				write_response(&mut s1, "404 Not Found", r#"{"code":10004}"#).await;

				let (mut s2, _) = listener.accept().await.unwrap();
				let (h2, _) = read_request(&mut s2).await;
				assert!(h2.starts_with(
					"GET /channels/21/application-commands/search?type=1&include_applications=true HTTP/1.1\r\n"
				));
				write_response(&mut s2, "200 OK", &guild_search).await;

				let (mut s3, _) = listener.accept().await.unwrap();
				let (h3, _) = read_request(&mut s3).await;
				assert!(h3.starts_with("GET /users/@me/application-command-index HTTP/1.1\r\n"));
				write_response(&mut s3, "200 OK", &me_index).await;

				// 2. DM 404 -> empty channel index -> /users/@me merge.
				let (mut s4, _) = listener.accept().await.unwrap();
				let (h4, _) = read_request(&mut s4).await;
				assert!(h4.starts_with("GET /channels/31/application-command-index HTTP/1.1\r\n"));
				write_response(&mut s4, "404 Not Found", r#"{"code":10003}"#).await;

				let (mut s5, _) = listener.accept().await.unwrap();
				let (h5, _) = read_request(&mut s5).await;
				assert!(h5.starts_with("GET /users/@me/application-command-index HTTP/1.1\r\n"));
				write_response(&mut s5, "200 OK", &me_index).await;
			});

			let guild_cmds = api
				.application_commands(Id(21), Some(Id(20)))
				.await
				.unwrap();
			assert_eq!(guild_cmds.len(), 2);
			assert_eq!(guild_cmds[0].id, Id(10));
			assert!(!guild_cmds[0].user_installed);
			assert_eq!(guild_cmds[1].id, Id(99));
			assert!(guild_cmds[1].user_installed);

			let dm_cmds = api.application_commands(Id(31), None).await.unwrap();
			assert_eq!(dm_cmds.len(), 2);
			assert!(dm_cmds.iter().all(|c| c.user_installed));
			server.await.unwrap();
		})
		.await
		.unwrap();
	}

	#[tokio::test]
	async fn autocomplete_context_commands_and_attachment_uploads_serialize_wire_fields() {
		tokio::time::timeout(Duration::from_secs(10), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let api = test_api(listener.local_addr().unwrap());
			let server = tokio::spawn(async move {
				// 1. Autocomplete (type 4).
				let (mut s1, _) = listener.accept().await.unwrap();
				let (_, b1) = read_request(&mut s1).await;
				let body1: Value = serde_json::from_slice(&b1).unwrap();
				assert_eq!(body1["type"], 4);
				assert_eq!(body1["analytics_location"], "slash_ui");
				assert_eq!(body1["data"]["name"], "weather");
				assert_eq!(body1["data"]["options"][0]["name"], "city");
				assert_eq!(body1["data"]["options"][0]["focused"], true);
				assert_eq!(body1["data"]["options"][0]["value"], "Par");
				write_response(&mut s1, "204 No Content", "").await;

				// 2. Context command (type 3 MESSAGE).
				let (mut s2, _) = listener.accept().await.unwrap();
				let (_, b2) = read_request(&mut s2).await;
				let body2: Value = serde_json::from_slice(&b2).unwrap();
				assert_eq!(body2["type"], 2);
				assert_eq!(body2["analytics_location"], "slash_ui");
				assert_eq!(body2["data"]["type"], 3);
				assert_eq!(body2["data"]["target_id"], "555");
				assert_eq!(body2["data"]["name"], "Bookmark");
				write_response(&mut s2, "204 No Content", "").await;

				// 3. Slash command with kind == 11 attachment.
				let (mut s3, _) = listener.accept().await.unwrap();
				let (_, b3) = read_request(&mut s3).await;
				let body3: Value = serde_json::from_slice(&b3).unwrap();
				assert_eq!(body3["type"], 2);
				assert_eq!(body3["data"]["options"][0]["type"], 11);
				assert_eq!(body3["data"]["options"][0]["value"], "0");
				assert_eq!(body3["data"]["attachments"][0]["id"], "0");
				write_response(&mut s3, "204 No Content", "").await;
			});

			let ac_cmd = Command {
				id: Id(10),
				version: Id(1),
				application_id: Id(12),
				guild_id: None,
				kind: schema::CHAT_INPUT,
				name: "meteo".into(),
				name_default: Some("weather".into()),
				description: "Weather".into(),
				description_default: None,
				options: vec![CommandOption {
					kind: 3,
					name: "ville".into(),
					name_default: Some("city".into()),
					description: "City".into(),
					autocomplete: true,
					..Default::default()
				}],
				contexts: Some(vec![0]),
				integration_types: None,
				raw: String::new(),
				application_name: "Bot".into(),
				application_icon: None,
				default_member_permissions: None,
				permissions: Default::default(),
				application_permissions: Arc::new(Default::default()),
				user_installed: false,
			};
			let ac_options = ac_cmd
				.autocomplete_options(&[], &[("ville".into(), "Par".into())], "ville")
				.unwrap();
			let ac_req = AutocompleteRequest {
				request: 1,
				nonce: "111".into(),
				application_id: Id(12),
				channel_id: Id(21),
				guild_id: Some(Id(20)),
				command: Box::new(ac_cmd),
				options: ac_options,
			};
			assert!(api.autocomplete(&ac_req).await.is_ok());

			let ctx_cmd = Command {
				id: Id(20),
				version: Id(2),
				application_id: Id(12),
				guild_id: None,
				kind: schema::MESSAGE,
				name: "Favori".into(),
				name_default: Some("Bookmark".into()),
				description: String::new(),
				description_default: None,
				options: Vec::new(),
				contexts: Some(vec![0]),
				integration_types: None,
				raw: String::new(),
				application_name: "Bot".into(),
				application_icon: None,
				default_member_permissions: None,
				permissions: Default::default(),
				application_permissions: Arc::new(Default::default()),
				user_installed: false,
			};
			let ctx_req = ContextCommandRequest {
				request: 2,
				nonce: "222".into(),
				application_id: Id(12),
				channel_id: Id(21),
				guild_id: Some(Id(20)),
				target_id: Id(555),
				command: Box::new(ctx_cmd),
			};
			assert!(api.context_command(&ctx_req).await.is_ok());

			let attach_cmd = Command {
				id: Id(30),
				version: Id(3),
				application_id: Id(12),
				guild_id: None,
				kind: schema::CHAT_INPUT,
				name: "upload".into(),
				name_default: None,
				description: "Upload a file".into(),
				description_default: None,
				options: vec![CommandOption {
					kind: 11,
					name: "file".into(),
					description: "File".into(),
					required: true,
					..Default::default()
				}],
				contexts: Some(vec![0]),
				integration_types: None,
				raw: String::new(),
				application_name: "Bot".into(),
				application_icon: None,
				default_member_permissions: None,
				permissions: Default::default(),
				application_permissions: Arc::new(Default::default()),
				user_installed: false,
			};
			let inv = attach_cmd
				.invocation(&[], &[("file".into(), "0".into())])
				.unwrap();
			let attach_req = Request {
				request: 3,
				nonce: "333".into(),
				application_id: Id(12),
				channel_id: Id(21),
				guild_id: Some(Id(20)),
				message_id: None,
				message_flags: 0,
				data: Data::ApplicationCommand {
					invocation: Box::new(inv),
				},
			};
			assert!(!valid_uploads(&attach_req, 0));
			assert!(valid_uploads(&attach_req, 1));
			assert!(
				api.interaction(
					&attach_req,
					Some(vec![
						json!({"id":"0","filename":"a.png","uploaded_filename":"x/a.png"})
					])
				)
				.await
				.is_ok()
			);
			server.await.unwrap();
		})
		.await
		.unwrap();
	}

	#[test]
	fn modal_submission_projects_input_values_without_schema_metadata() {
		assert_eq!(crate::api_v9_base(), "https://discord.com/api/v9");
		let input = model::Component {
			kind: 23,
			custom_id: Some("agree".into()),
			checked: Some(true),
			label: Some("Terms".into()),
			..Default::default()
		};
		let label = model::Component {
			kind: 18,
			component: Some(Box::new(input)),
			..Default::default()
		};
		assert_eq!(
			component(&label, 0).unwrap(),
			json!({"type":18,"component":{"type":23,"custom_id":"agree","value":true}})
		);
		assert!(
			component(
				&model::Component {
					kind: 255,
					..Default::default()
				},
				0
			)
			.is_err()
		);
	}
}
