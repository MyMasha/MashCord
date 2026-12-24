use crate::{DiscordApi, Failure};
use client_core::group_actions::Action;
use model::{ChannelPatch, Patch};
use wreq::Method;

impl DiscordApi {
	pub(super) async fn group_action_event(
		&self,
		action: Action,
		request: u64,
	) -> client_core::group_actions::Event {
		let channel = action.channel();
		if let Action::CreateInvite {
			channel,
			max_age,
			max_uses,
		} = action
		{
			let result = self.create_group_invite(channel, max_age, max_uses).await;
			return client_core::group_actions::Event::InviteCreated {
				channel,
				request,
				result,
			};
		}
		client_core::group_actions::Event::Written {
			channel,
			request,
			result: self.group_action(action).await,
		}
	}
	async fn create_group_invite(
		&self,
		channel: model::Id,
		max_age: u32,
		max_uses: u16,
	) -> Result<String, Failure> {
		if channel.0 == 0 || max_age > 30 * 86_400 || max_uses > 100 {
			return Err(Failure::Protocol);
		}
		#[derive(serde::Deserialize)]
		struct InviteCode {
			code: String,
		}
		let bytes = self
			.request_limited(
				Method::POST,
				&format!("/channels/{channel}/invites"),
				Some(serde_json::json!({ "max_age": max_age, "max_uses": max_uses })),
				16 * 1024,
			)
			.await
			.map_err(|f| {
				if f == Failure::Capacity {
					Failure::Ambiguous
				} else {
					f
				}
			})?;
		let invite: InviteCode =
			discord_protocol::decode(&bytes).map_err(|_| Failure::Ambiguous)?;
		if !client_core::invites::valid_code(&invite.code) {
			return Err(Failure::Ambiguous);
		}
		Ok(format!("https://discord.gg/{}", invite.code))
	}
	// Documented channel routes; ordinary-user session interoperability remains unverified.
	pub(super) async fn group_action(
		&self,
		action: Action,
	) -> Result<Option<ChannelPatch>, Failure> {
		if !action.valid() {
			return Err(Failure::Protocol);
		}
		let channel = action.channel();
		match action {
			Action::AddRecipient { user, .. } => {
				self.request_limited(
					Method::PUT,
					&format!("/channels/{channel}/recipients/{user}"),
					None,
					16 * 1024,
				)
				.await
				.map_err(|f| {
					if f == Failure::Capacity {
						Failure::Ambiguous
					} else {
						f
					}
				})?;
				return Ok(None);
			}
			Action::RemoveRecipient { user, .. } => {
				self.request_limited(
					Method::DELETE,
					&format!("/channels/{channel}/recipients/{user}"),
					None,
					16 * 1024,
				)
				.await
				.map_err(|f| {
					if f == Failure::Capacity {
						Failure::Ambiguous
					} else {
						f
					}
				})?;
				return Ok(None);
			}
			Action::TransferOwner { owner, .. } => {
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/channels/{channel}"),
						Some(serde_json::json!({ "owner_id": owner })),
						64 * 1024,
					)
					.await
					.map_err(|f| {
						if f == Failure::Capacity {
							Failure::Ambiguous
						} else {
							f
						}
					})?;
				let dto: discord_protocol::ChannelDto =
					discord_protocol::decode(&bytes).map_err(|_| Failure::Ambiguous)?;
				if dto.id != channel
					|| dto.guild_id.is_some()
					|| dto.kind != 3
					|| dto.owner_id != Some(owner)
				{
					return Err(Failure::Ambiguous);
				}
				return Ok(Some(ChannelPatch {
					user_limit: Patch::Absent,
					slowmode: Patch::Absent,
					nsfw: Patch::Absent,
					id: channel,
					name: Patch::Absent,
					topic: Patch::Absent,
					owner_id: Patch::Value(owner),
					icon: Patch::Absent,
					last_message: Patch::Absent,
					parent_id: Patch::Absent,
					position: Patch::Absent,
					kind: Patch::Absent,
					message_count: Patch::Absent,
					tags: Patch::Absent,
				}));
			}
			Action::CreateInvite { .. } => return Err(Failure::Protocol),
			Action::Leave(_) | Action::Edit { .. } => {}
		}
		let leaving = matches!(action, Action::Leave(_));
		let renaming = matches!(&action, Action::Edit { name: Some(_), .. });
		let payload = match action {
			Action::Leave(_) => None,
			Action::Edit { name, icon, .. } => {
				let mut body = serde_json::json!({});
				if let Some(name) = name {
					body["name"] = name.into();
				}
				match icon {
					Patch::Absent => {}
					Patch::Null => body["icon"] = serde_json::Value::Null,
					Patch::Value(data) => {
						if !discord_protocol::group_actions::valid_icon_data_uri(&data) {
							return Err(Failure::Protocol);
						}
						body["icon"] = data.into();
					}
				}
				Some(body)
			}
			_ => unreachable!(),
		};
		let bytes = self
			.request_limited(
				if leaving {
					Method::DELETE
				} else {
					Method::PATCH
				},
				&format!("/channels/{channel}"),
				payload,
				64 * 1024,
			)
			.await
			.map_err(|f| {
				if f == Failure::Capacity {
					Failure::Ambiguous
				} else {
					f
				}
			})?;
		if leaving && bytes.is_empty() {
			return Ok(None);
		}
		let dto: discord_protocol::ChannelDto =
			discord_protocol::decode(&bytes).map_err(|_| Failure::Ambiguous)?;
		if dto.id != channel || dto.guild_id.is_some() || dto.kind != 3 {
			return Err(Failure::Ambiguous);
		}
		if leaving {
			return Ok(None);
		}
		let name = match dto.name {
			Some(name)
				if !name.is_empty() && name.chars().count() <= 100 && name.capacity() <= 400 =>
			{
				Patch::Value(name)
			}
			None if !renaming => Patch::Absent,
			_ => return Err(Failure::Ambiguous),
		};
		let icon = match dto.icon {
			Some(hash) if model::valid_avatar_hash(&hash) && hash.capacity() <= 128 => {
				Patch::Value(hash)
			}
			Some(_) => return Err(Failure::Ambiguous),
			None => Patch::Null,
		};
		Ok(Some(ChannelPatch {
			user_limit: Patch::Absent,
			slowmode: Patch::Absent,
			nsfw: Patch::Absent,
			id: channel,
			name,
			topic: Patch::Absent,
			owner_id: dto
				.owner_id
				.filter(|id| id.0 != 0)
				.map_or(Patch::Absent, Patch::Value),
			icon,
			last_message: Patch::Absent,
			parent_id: Patch::Absent,
			position: Patch::Absent,
			kind: Patch::Absent,
			message_count: Patch::Absent,
			tags: Patch::Absent,
		}))
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use client_core::{Command, Event, auth::SessionSecret};
	use model::Id;
	use std::sync::Arc;
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::TcpListener,
	};
	#[tokio::test]
	async fn group_routes_validate_outcomes_and_never_retry_uncertain_writes() {
		let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let mut api = DiscordApi::new(Arc::new(
			SessionSecret::from_owner_input("SYNTHETIC_GROUP_TOKEN".into()).unwrap(),
		))
		.unwrap();
		api.base = format!("http://{}", listener.local_addr().unwrap());
		for (action, method, payload, status, body, success) in [
			(
				Action::Edit {
					channel: Id(10),
					name: None,
					icon: Patch::Null,
				},
				"PATCH",
				Some(serde_json::json!({"icon":null})),
				200,
				r#"{"id":"10","type":3,"name":null,"icon":null}"#,
				true,
			),
			(
				Action::Edit {
					channel: Id(10),
					name: Some("Renamed".into()),
					icon: Patch::Absent,
				},
				"PATCH",
				Some(serde_json::json!({"name":"Renamed"})),
				200,
				r#"{"id":"10","type":3,"name":null,"icon":null}"#,
				false,
			),
			(
				Action::Edit {
					channel: Id(10),
					name: Some("Renamed".into()),
					icon: Patch::Absent,
				},
				"PATCH",
				Some(serde_json::json!({"name":"Renamed"})),
				200,
				r#"{"id":"10","type":3,"name":"Renamed","icon":null}"#,
				true,
			),
			(
				Action::Edit {
					channel: Id(10),
					name: Some("Renamed".into()),
					icon: Patch::Null,
				},
				"PATCH",
				Some(serde_json::json!({"name":"Renamed","icon":null})),
				200,
				r#"{"id":"11","type":3,"name":"Wrong"}"#,
				false,
			),
			(
				Action::Leave(Id(10)),
				"DELETE",
				None,
				200,
				r#"{"id":"10","type":3}"#,
				true,
			),
			(Action::Leave(Id(10)), "DELETE", None, 500, r#"{}"#, false),
		] {
			let server = async {
				let (mut socket, _) = listener.accept().await.unwrap();
				let mut bytes = Vec::new();
				loop {
					let mut chunk = [0; 1024];
					let n = socket.read(&mut chunk).await.unwrap();
					assert!(n > 0);
					bytes.extend_from_slice(&chunk[..n]);
					assert!(bytes.len() <= 4096);
					if let Some(end) = bytes.windows(4).position(|b| b == b"\r\n\r\n") {
						let headers = std::str::from_utf8(&bytes[..end]).unwrap();
						let len = headers
							.lines()
							.find_map(|h| {
								h.to_ascii_lowercase()
									.strip_prefix("content-length: ")
									.map(str::to_owned)
							})
							.map_or(0, |n| n.parse::<usize>().unwrap());
						if bytes.len() < end + 4 + len {
							continue;
						}
						assert!(
							headers.starts_with(&format!("{method} /channels/10 HTTP/1.1\r\n"))
						);
						assert_eq!(
							if len == 0 {
								None
							} else {
								Some(
									serde_json::from_slice::<serde_json::Value>(&bytes[end + 4..])
										.unwrap(),
								)
							},
							payload
						);
						break;
					}
				}
				socket
					.write_all(
						format!(
							"HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
							body.len()
						)
						.as_bytes(),
					)
					.await
					.unwrap();
			};
			let (event, ()) = tokio::join!(
				api.execute(Command::GroupAction { action, request: 1 }),
				server
			);
			let Event::GroupAction(client_core::group_actions::Event::Written { result, .. }) =
				event
			else {
				panic!("wrong event");
			};
			assert_eq!(result.is_ok(), success);
			if success && body.contains("\"name\":null") {
				assert!(matches!(
					result,
					Ok(Some(ChannelPatch {
						name: Patch::Absent,
						..
					}))
				));
			}
		}
		assert!(matches!(
			api.group_action(Action::Edit {
				channel: Id(10),
				name: Some("Valid".into()),
				icon: Patch::Value("data:image/png;base64,bad".into())
			})
			.await,
			Err(Failure::Protocol)
		));
		assert!(
			tokio::time::timeout(std::time::Duration::from_millis(10), listener.accept())
				.await
				.is_err()
		);
	}

	#[tokio::test]
	async fn group_recipient_owner_and_invite_routes() {
		let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let mut api = DiscordApi::new(Arc::new(
			SessionSecret::from_owner_input("SYNTHETIC_GROUP_MEMBER_TOKEN".into()).unwrap(),
		))
		.unwrap();
		api.base = format!("http://{}", listener.local_addr().unwrap());

		let cases = [
			(
				Action::AddRecipient {
					channel: Id(10),
					user: Id(42),
				},
				"PUT /channels/10/recipients/42 HTTP/1.1\r\n",
				"204 No Content",
				"",
			),
			(
				Action::RemoveRecipient {
					channel: Id(10),
					user: Id(42),
				},
				"DELETE /channels/10/recipients/42 HTTP/1.1\r\n",
				"204 No Content",
				"",
			),
			(
				Action::TransferOwner {
					channel: Id(10),
					owner: Id(42),
				},
				"PATCH /channels/10 HTTP/1.1\r\n",
				"200 OK",
				r#"{"id":"10","type":3,"owner_id":"42"}"#,
			),
			(
				Action::CreateInvite {
					channel: Id(10),
					max_age: 3600,
					max_uses: 5,
				},
				"POST /channels/10/invites HTTP/1.1\r\n",
				"200 OK",
				r#"{"code":"abcDEF12"}"#,
			),
		];
		for (idx, (action, prefix, status, body)) in cases.into_iter().enumerate() {
			let is_invite = matches!(action, Action::CreateInvite { .. });
			let server = async {
				let (mut socket, _) = listener.accept().await.unwrap();
				let mut buf = [0u8; 2048];
				let n = socket.read(&mut buf).await.unwrap();
				let req = std::str::from_utf8(&buf[..n]).unwrap();
				assert!(req.starts_with(prefix), "unexpected request: {req}");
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
			};
			let (event, ()) = tokio::join!(
				api.execute(Command::GroupAction {
					action,
					request: idx as u64 + 1,
				}),
				server
			);
			if is_invite {
				assert!(matches!(
					event,
					Event::GroupAction(client_core::group_actions::Event::InviteCreated {
						channel: Id(10),
						result: Ok(ref url),
						..
					}) if url == "https://discord.gg/abcDEF12"
				));
			} else {
				assert!(matches!(
					event,
					Event::GroupAction(client_core::group_actions::Event::Written {
						channel: Id(10),
						result: Ok(_),
						..
					})
				));
			}
		}
	}
}
