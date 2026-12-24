//! REST calls for Inbox Mentions (`GET /users/@me/mentions`, `DELETE /users/@me/mentions/{id}`).
use crate::{DiscordApi, Failure};
use client_core::mentions_inbox::Query;
use model::{Id, Message};
use wreq::Method;

impl DiscordApi {
	pub(super) async fn load_mentions(&self, query: &Query) -> Result<Vec<Message>, Failure> {
		if !query.valid() {
			return Err(Failure::Protocol);
		}
		let mut path = format!(
			"/users/@me/mentions?limit={}&roles={}&everyone={}",
			query.limit, query.roles, query.everyone
		);
		if let Some(guild_id) = query.guild_id {
			path.push_str(&format!("&guild_id={guild_id}"));
		}
		if let Some(before) = query.before {
			path.push_str(&format!("&before={before}"));
		}
		let bytes = self
			.request_limited(
				Method::GET,
				&path,
				None,
				discord_protocol::mentions_inbox::MAX_WIRE,
			)
			.await?;
		discord_protocol::mentions_inbox::decode_mentions(&bytes, usize::from(query.limit))
			.map_err(|_| Failure::Protocol)
	}

	pub(super) async fn dismiss_mention(&self, message: Id) -> Result<(), Failure> {
		if message.0 == 0 {
			return Err(Failure::Protocol);
		}
		self.request(
			Method::DELETE,
			&format!("/users/@me/mentions/{message}"),
			None,
		)
		.await
		.map(|_| ())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use client_core::{Command, Event, auth::SessionSecret, mentions_inbox};
	use std::sync::Arc;
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::TcpListener,
	};

	#[tokio::test]
	async fn mentions_routes_send_filters_and_dismiss() {
		let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
		let mut api = DiscordApi::new(Arc::new(
			SessionSecret::from_owner_input("SYNTHETIC_MENTIONS_TOKEN".into()).unwrap(),
		))
		.unwrap();
		api.base = format!("http://{}", listener.local_addr().unwrap());

		let server = tokio::spawn(async move {
			for (expected_prefix, status, body) in [
				(
					"GET /users/@me/mentions?limit=25&roles=true&everyone=false&guild_id=7&before=99 HTTP/1.1\r\n",
					"200 OK",
					r#"[{"id":"20","channel_id":"10","author":{"id":"2","username":"alice"},"content":"ping <@1>"}]"#,
				),
				(
					"DELETE /users/@me/mentions/20 HTTP/1.1\r\n",
					"204 No Content",
					"",
				),
			] {
				let (mut socket, _) = listener.accept().await.unwrap();
				let mut req = Vec::new();
				while !req.windows(4).any(|b| b == b"\r\n\r\n") {
					let mut buf = [0u8; 1024];
					let n = socket.read(&mut buf).await.unwrap();
					assert!(n > 0);
					req.extend_from_slice(&buf[..n]);
				}
				let text = std::str::from_utf8(&req).unwrap();
				assert!(
					text.starts_with(expected_prefix),
					"unexpected request: {text}"
				);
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
		});

		let Event::Mentions(mentions_inbox::Event::Loaded {
			request: 1,
			result: Ok(items),
			..
		}) = api.execute(Command::Mentions(mentions_inbox::Command::Load {
			query: Query {
				guild_id: Some(Id(7)),
				roles: true,
				everyone: false,
				before: Some(Id(99)),
				limit: 25,
			},
			request: 1,
		}))
		.await
		else {
			panic!("expected mentions loaded event");
		};
		assert_eq!(items.len(), 1);
		assert_eq!(items[0].id, Id(20));

		let Event::Mentions(mentions_inbox::Event::Dismissed {
			message: Id(20),
			request: 2,
			result: Ok(()),
		}) = api.execute(Command::Mentions(mentions_inbox::Command::Dismiss {
			message: Id(20),
			request: 2,
		}))
		.await
		else {
			panic!("expected mention dismissed event");
		};

		server.await.unwrap();
	}
}
