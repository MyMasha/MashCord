//! Server Settings extras REST routes: AutoMod rules, Soundboard admin, Server Widget,
//! Server Templates (+ create guild from template), Vanity URL, Welcome Screen, and Admin Onboarding.
use crate::{DiscordApi, Failure, write_failure};
use discord_protocol::server_extras::{
	self as wire, MAX_SERVER_EXTRAS_WIRE, decode_admin_onboarding, decode_automod_rule,
	decode_automod_rules, decode_created_guild_id, decode_soundboard_sound,
	decode_soundboard_sounds, decode_template, decode_templates, decode_vanity_url,
	decode_welcome_screen, decode_widget, encode_admin_onboarding, encode_automod_rule,
	encode_create_guild_from_template, encode_soundboard_create, encode_soundboard_edit,
	encode_template_edit, encode_vanity_url, encode_welcome_screen, encode_widget,
};
use model::{
	Id,
	server_extras::{Action, Outcome, WelcomeScreen, valid_template_code},
};
use wreq::{Method, StatusCode};

impl DiscordApi {
	pub(crate) async fn server_extras(
		&self,
		guild: Option<Id>,
		action: &Action,
	) -> Result<Outcome, Failure> {
		if !action.valid() {
			return Err(Failure::Protocol);
		}
		if action.requires_guild() && guild.is_none_or(|g| g.0 == 0) {
			return Err(Failure::Protocol);
		}
		match action {
			Action::LoadAutoMod => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::GET,
						&format!("/guilds/{guild}/auto-moderation/rules"),
						None,
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await?;
				decode_automod_rules(&bytes, guild)
					.map(Outcome::AutoModRules)
					.map_err(|_| {
						Failure::ProtocolAt("AutoMod rules response was invalid or unsupported")
					})
			}
			Action::CreateAutoMod(edit) => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let body = encode_automod_rule(edit, true).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::POST,
						&format!("/guilds/{guild}/auto-moderation/rules"),
						Some(body),
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await
					.map_err(write_failure)?;
				decode_automod_rule(&bytes, guild)
					.map(|rule| Outcome::AutoModRuleSaved(Box::new(rule)))
					.map_err(|_| Failure::Ambiguous)
			}
			Action::UpdateAutoMod { rule_id, edit } => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let body = encode_automod_rule(edit, false).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}/auto-moderation/rules/{rule_id}"),
						Some(body),
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await
					.map_err(write_failure)?;
				let saved = decode_automod_rule(&bytes, guild).map_err(|_| Failure::Ambiguous)?;
				if saved.id != *rule_id {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::AutoModRuleSaved(Box::new(saved)))
			}
			Action::DeleteAutoMod { rule_id } => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::DELETE,
						&format!("/guilds/{guild}/auto-moderation/rules/{rule_id}"),
						None,
						4096,
					)
					.await
					.map_err(write_failure)?;
				if !bytes.is_empty() {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::AutoModRuleDeleted { rule_id: *rule_id })
			}
			Action::LoadSoundboard => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::GET,
						&format!("/guilds/{guild}/soundboard-sounds"),
						None,
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await?;
				decode_soundboard_sounds(&bytes, guild)
					.map(Outcome::SoundboardSounds)
					.map_err(|_| {
						Failure::ProtocolAt("Soundboard sounds response was invalid or unsupported")
					})
			}
			Action::CreateSoundboard(create) => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let body = encode_soundboard_create(create).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::POST,
						&format!("/guilds/{guild}/soundboard-sounds"),
						Some(body),
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await
					.map_err(write_failure)?;
				decode_soundboard_sound(&bytes, guild)
					.map(|sound| Outcome::SoundboardSoundSaved(Box::new(sound)))
					.map_err(|_| Failure::Ambiguous)
			}
			Action::UpdateSoundboard { sound_id, edit } => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let body = encode_soundboard_edit(edit).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}/soundboard-sounds/{sound_id}"),
						Some(body),
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await
					.map_err(write_failure)?;
				let saved =
					decode_soundboard_sound(&bytes, guild).map_err(|_| Failure::Ambiguous)?;
				if saved.sound_id != *sound_id {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::SoundboardSoundSaved(Box::new(saved)))
			}
			Action::DeleteSoundboard { sound_id } => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::DELETE,
						&format!("/guilds/{guild}/soundboard-sounds/{sound_id}"),
						None,
						4096,
					)
					.await
					.map_err(write_failure)?;
				if !bytes.is_empty() {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::SoundboardSoundDeleted {
					sound_id: *sound_id,
				})
			}
			Action::LoadWidget => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::GET,
						&format!("/guilds/{guild}/widget"),
						None,
						16 * 1024,
					)
					.await?;
				decode_widget(&bytes)
					.map(Outcome::Widget)
					.map_err(|_| Failure::ProtocolAt("Widget settings response was invalid"))
			}
			Action::UpdateWidget(settings) => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let body = encode_widget(settings).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}/widget"),
						Some(body),
						16 * 1024,
					)
					.await
					.map_err(write_failure)?;
				decode_widget(&bytes)
					.map(Outcome::Widget)
					.map_err(|_| Failure::Ambiguous)
			}
			Action::LoadTemplates => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::GET,
						&format!("/guilds/{guild}/templates"),
						None,
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await?;
				decode_templates(&bytes, guild)
					.map(Outcome::Templates)
					.map_err(|_| Failure::ProtocolAt("Server templates response was invalid"))
			}
			Action::CreateTemplate(edit) => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let body = encode_template_edit(edit).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::POST,
						&format!("/guilds/{guild}/templates"),
						Some(body),
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await
					.map_err(write_failure)?;
				decode_template(&bytes, Some(guild))
					.map(|tpl| Outcome::TemplateSaved(Box::new(tpl)))
					.map_err(|_| Failure::Ambiguous)
			}
			Action::UpdateTemplate { code, edit } => {
				let guild = guild.ok_or(Failure::Protocol)?;
				if !valid_template_code(code) {
					return Err(Failure::Protocol);
				}
				let body = encode_template_edit(edit).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}/templates/{code}"),
						Some(body),
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await
					.map_err(write_failure)?;
				let saved = decode_template(&bytes, Some(guild)).map_err(|_| Failure::Ambiguous)?;
				if saved.code != *code {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::TemplateSaved(Box::new(saved)))
			}
			Action::SyncTemplate { code } => {
				let guild = guild.ok_or(Failure::Protocol)?;
				if !valid_template_code(code) {
					return Err(Failure::Protocol);
				}
				let bytes = self
					.request_limited(
						Method::PUT,
						&format!("/guilds/{guild}/templates/{code}"),
						None,
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await
					.map_err(write_failure)?;
				let saved = decode_template(&bytes, Some(guild)).map_err(|_| Failure::Ambiguous)?;
				if saved.code != *code {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::TemplateSaved(Box::new(saved)))
			}
			Action::DeleteTemplate { code } => {
				let guild = guild.ok_or(Failure::Protocol)?;
				if !valid_template_code(code) {
					return Err(Failure::Protocol);
				}
				let bytes = self
					.request_limited(
						Method::DELETE,
						&format!("/guilds/{guild}/templates/{code}"),
						None,
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await
					.map_err(write_failure)?;
				let deleted =
					decode_template(&bytes, Some(guild)).map_err(|_| Failure::Ambiguous)?;
				if deleted.code != *code {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::TemplateDeleted { code: code.clone() })
			}
			Action::PreviewTemplate { code } => {
				if !valid_template_code(code) {
					return Err(Failure::Protocol);
				}
				let bytes = self
					.request_limited(
						Method::GET,
						&format!("/guilds/templates/{code}"),
						None,
						MAX_SERVER_EXTRAS_WIRE,
					)
					.await?;
				decode_template(&bytes, None)
					.map(|tpl| Outcome::TemplatePreview(Box::new(tpl)))
					.map_err(|_| Failure::ProtocolAt("Template preview response was invalid"))
			}
			Action::CreateGuildFromTemplate(req) => {
				let body = encode_create_guild_from_template(req).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::POST,
						&format!("/guilds/templates/{}", req.code),
						Some(body),
						256 * 1024,
					)
					.await
					.map_err(write_failure)?;
				decode_created_guild_id(&bytes)
					.map(Outcome::GuildCreatedFromTemplate)
					.map_err(|_| Failure::Ambiguous)
			}
			Action::LoadVanityUrl => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::GET,
						&format!("/guilds/{guild}/vanity-url"),
						None,
						16 * 1024,
					)
					.await?;
				decode_vanity_url(&bytes)
					.map(Outcome::VanityUrl)
					.map_err(|_| Failure::ProtocolAt("Vanity URL response was invalid"))
			}
			Action::UpdateVanityUrl { code } => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let body = encode_vanity_url(code.as_deref()).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}/vanity-url"),
						Some(body),
						16 * 1024,
					)
					.await
					.map_err(write_failure)?;
				decode_vanity_url(&bytes)
					.map(Outcome::VanityUrl)
					.map_err(|_| Failure::Ambiguous)
			}
			Action::LoadWelcomeScreen => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let mut status = None;
				let response = self
					.request_limited_status(
						Method::GET,
						&format!("/guilds/{guild}/welcome-screen"),
						None,
						64 * 1024,
						&mut status,
					)
					.await;
				match response {
					Ok(bytes) => decode_welcome_screen(&bytes, false)
						.map(Outcome::WelcomeScreen)
						.map_err(|_| Failure::ProtocolAt("Welcome Screen response was invalid")),
					Err(_) if status == Some(StatusCode::NOT_FOUND) => {
						Ok(Outcome::WelcomeScreen(WelcomeScreen::default()))
					}
					Err(failure) => Err(failure),
				}
			}
			Action::UpdateWelcomeScreen(screen) => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let body = encode_welcome_screen(screen).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild}/welcome-screen"),
						Some(body),
						64 * 1024,
					)
					.await
					.map_err(write_failure)?;
				decode_welcome_screen(&bytes, screen.enabled)
					.map(Outcome::WelcomeScreen)
					.map_err(|_| Failure::Ambiguous)
			}
			Action::LoadAdminOnboarding => {
				let guild = guild.ok_or(Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::GET,
						&format!("/guilds/{guild}/onboarding"),
						None,
						wire::MAX_SERVER_EXTRAS_WIRE,
					)
					.await?;
				decode_admin_onboarding(&bytes, guild)
					.map(|onboarding| Outcome::AdminOnboarding(Box::new(onboarding)))
					.map_err(|_| Failure::ProtocolAt("Onboarding settings response was invalid"))
			}
			Action::UpdateAdminOnboarding(onboarding) => {
				let guild = guild.ok_or(Failure::Protocol)?;
				if onboarding.guild_id != guild {
					return Err(Failure::Protocol);
				}
				let body = encode_admin_onboarding(onboarding).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::PUT,
						&format!("/guilds/{guild}/onboarding"),
						Some(body),
						wire::MAX_SERVER_EXTRAS_WIRE,
					)
					.await
					.map_err(write_failure)?;
				decode_admin_onboarding(&bytes, guild)
					.map(|saved| Outcome::AdminOnboarding(Box::new(saved)))
					.map_err(|_| Failure::Ambiguous)
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::SessionSecret;
	use client_core::{Command, Event};
	use model::server_extras::{
		AdminOnboarding, AutoModAction, AutoModRuleEdit, CreateGuildFromTemplate,
		GuildTemplateEdit, GuildWidgetSettings, SoundboardCreate, SoundboardEdit,
		WelcomeScreenChannel,
	};
	use serde_json::{Value, json};
	use std::{sync::Arc, time::Duration};
	use tokio::{
		io::{AsyncReadExt, AsyncWriteExt},
		net::TcpListener,
	};

	async fn serve_one(
		listener: &TcpListener,
		expected_route: &str,
		expected_body: Option<Value>,
		status: u16,
		response_body: impl Into<String>,
	) {
		let response_body = response_body.into();
		let (mut socket, _) = listener.accept().await.unwrap();
		let mut buf = Vec::new();
		loop {
			let mut chunk = [0u8; 2048];
			let n = socket.read(&mut chunk).await.unwrap();
			assert!(n > 0);
			buf.extend_from_slice(&chunk[..n]);
			if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
				let headers = std::str::from_utf8(&buf[..end]).unwrap();
				let content_len = headers
					.lines()
					.find_map(|line| {
						line.to_ascii_lowercase()
							.strip_prefix("content-length: ")
							.and_then(|v| v.parse::<usize>().ok())
					})
					.unwrap_or(0);
				if buf.len() < end + 4 + content_len {
					continue;
				}
				assert!(
					headers.starts_with(&format!("{expected_route} HTTP/1.1\r\n")),
					"unexpected headers: {headers}"
				);
				if let Some(expected) = expected_body {
					let actual: Value =
						serde_json::from_slice(&buf[end + 4..end + 4 + content_len]).unwrap();
					assert_eq!(actual, expected);
				}
				break;
			}
		}
		socket
			.write_all(
				format!(
					"HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response_body}",
					response_body.len()
				)
				.as_bytes(),
			)
			.await
			.unwrap();
	}

	#[tokio::test]
	async fn server_extras_automod_soundboard_widget_templates_vanity_welcome_and_onboarding() {
		tokio::time::timeout(Duration::from_secs(15), async {
			let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
			let mut api = DiscordApi::new(Arc::new(
				SessionSecret::from_owner_input("SYNTHETIC_SERVER_EXTRAS_TOKEN".into()).unwrap(),
			))
			.unwrap();
			api.base = format!("http://{}", listener.local_addr().unwrap());

			// 1. AutoMod GET / POST / DELETE
			let rule = json!({
				"id": "501",
				"guild_id": "10",
				"name": "No Spam",
				"event_type": 1,
				"trigger_type": 1,
				"trigger_metadata": {"keyword_filter": ["bad"], "regex_patterns": [], "allow_list": []},
				"actions": [{"type": 1}],
				"enabled": true,
				"exempt_roles": [],
				"exempt_channels": []
			});
			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 1,
					action: Box::new(Action::LoadAutoMod),
				}),
				serve_one(
					&listener,
					"GET /guilds/10/auto-moderation/rules",
					None,
					200,
					json!([rule]).to_string(),
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::AutoModRules(r)),
					..
				} if r.len() == 1 && r[0].id == Id(501)
			));

			let edit = AutoModRuleEdit {
				name: "No Spam".into(),
				actions: vec![AutoModAction {
					kind: 1,
					channel_id: None,
					duration_seconds: None,
					custom_message: None,
				}],
				..Default::default()
			};
			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 2,
					action: Box::new(Action::CreateAutoMod(Box::new(edit))),
				}),
				serve_one(
					&listener,
					"POST /guilds/10/auto-moderation/rules",
					None,
					200,
					rule.to_string(),
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::AutoModRuleSaved(r)),
					..
				} if r.id == Id(501)
			));

			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 3,
					action: Box::new(Action::DeleteAutoMod { rule_id: Id(501) }),
				}),
				serve_one(
					&listener,
					"DELETE /guilds/10/auto-moderation/rules/501",
					None,
					204,
					"",
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::AutoModRuleDeleted { rule_id: Id(501) }),
					..
				}
			));

			// 2. Soundboard GET / POST / PATCH / DELETE
			let sound = json!({
				"sound_id": "601",
				"name": "Airhorn",
				"volume": 0.8,
				"emoji_id": null,
				"emoji_name": "📯",
				"guild_id": "10",
				"available": true
			});
			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 4,
					action: Box::new(Action::LoadSoundboard),
				}),
				serve_one(
					&listener,
					"GET /guilds/10/soundboard-sounds",
					None,
					200,
					json!({"items": [sound]}).to_string(),
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::SoundboardSounds(s)),
					..
				} if s.len() == 1 && s[0].sound_id == Id(601)
			));

			let ogg_uri = "data:audio/ogg;base64,T2dnUwACYXVkaW8=".to_owned();
			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 5,
					action: Box::new(Action::CreateSoundboard(Box::new(SoundboardCreate {
						name: "Airhorn".into(),
						sound: ogg_uri,
						volume: Some(0.8),
						emoji_id: None,
						emoji_name: None,
					}))),
				}),
				serve_one(
					&listener,
					"POST /guilds/10/soundboard-sounds",
					None,
					200,
					sound.to_string(),
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::SoundboardSoundSaved(s)),
					..
				} if s.sound_id == Id(601)
			));

			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 6,
					action: Box::new(Action::UpdateSoundboard {
						sound_id: Id(601),
						edit: Box::new(SoundboardEdit {
							name: Some("Horn".into()),
							volume: Some(0.5),
							..Default::default()
						}),
					}),
				}),
				serve_one(
					&listener,
					"PATCH /guilds/10/soundboard-sounds/601",
					Some(json!({"name": "Horn", "volume": 0.5})),
					200,
					sound.to_string(),
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::SoundboardSoundSaved(_)),
					..
				}
			));

			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 7,
					action: Box::new(Action::DeleteSoundboard { sound_id: Id(601) }),
				}),
				serve_one(
					&listener,
					"DELETE /guilds/10/soundboard-sounds/601",
					None,
					204,
					"",
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::SoundboardSoundDeleted { sound_id: Id(601) }),
					..
				}
			));

			// 3. Widget GET / PATCH
			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 8,
					action: Box::new(Action::UpdateWidget(GuildWidgetSettings {
						enabled: true,
						channel_id: Some(Id(20)),
					})),
				}),
				serve_one(
					&listener,
					"PATCH /guilds/10/widget",
					Some(json!({"enabled": true, "channel_id": "20"})),
					200,
					r#"{"enabled":true,"channel_id":"20"}"#,
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::Widget(GuildWidgetSettings {
						enabled: true,
						channel_id: Some(Id(20))
					})),
					..
				}
			));

			// 4. Templates POST / PUT sync / DELETE / Create Guild From Template
			let tpl = json!({
				"code": "tpl123",
				"name": "Starter",
				"description": "Base setup",
				"usage_count": 0,
				"source_guild_id": "10",
				"is_dirty": false
			});
			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 9,
					action: Box::new(Action::CreateTemplate(GuildTemplateEdit {
						name: "Starter".into(),
						description: Some("Base setup".into()),
					})),
				}),
				serve_one(
					&listener,
					"POST /guilds/10/templates",
					Some(json!({"name": "Starter", "description": "Base setup"})),
					200,
					tpl.to_string(),
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::TemplateSaved(t)),
					..
				} if t.code == "tpl123"
			));

			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 10,
					action: Box::new(Action::SyncTemplate {
						code: "tpl123".into(),
					}),
				}),
				serve_one(
					&listener,
					"PUT /guilds/10/templates/tpl123",
					None,
					200,
					tpl.to_string(),
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::TemplateSaved(t)),
					..
				} if t.code == "tpl123"
			));

			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: None,
					request: 11,
					action: Box::new(Action::CreateGuildFromTemplate(CreateGuildFromTemplate {
						code: "tpl123".into(),
						name: "Cloned Guild".into(),
						icon: None,
					})),
				}),
				serve_one(
					&listener,
					"POST /guilds/templates/tpl123",
					Some(json!({"name": "Cloned Guild"})),
					201,
					r#"{"id":"888"}"#,
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::GuildCreatedFromTemplate(Id(888))),
					..
				}
			));

			// 5. Vanity URL GET / PATCH
			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 12,
					action: Box::new(Action::UpdateVanityUrl {
						code: Some("mashcord".into()),
					}),
				}),
				serve_one(
					&listener,
					"PATCH /guilds/10/vanity-url",
					Some(json!({"code": "mashcord"})),
					200,
					r#"{"code":"mashcord","uses":5}"#,
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::VanityUrl(v)),
					..
				} if v.code.as_deref() == Some("mashcord") && v.uses == 5
			));

			// 6. Welcome Screen GET 404 -> empty disabled + PATCH
			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 13,
					action: Box::new(Action::LoadWelcomeScreen),
				}),
				serve_one(
					&listener,
					"GET /guilds/10/welcome-screen",
					None,
					404,
					r#"{"code":10066,"message":"Unknown Welcome Screen"}"#,
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::WelcomeScreen(w)),
					..
				} if !w.enabled && w.welcome_channels.is_empty()
			));

			let screen = WelcomeScreen {
				enabled: true,
				description: Some("Hello!".into()),
				welcome_channels: vec![WelcomeScreenChannel {
					channel_id: Id(20),
					description: "General chat".into(),
					emoji_id: None,
					emoji_name: None,
				}],
			};
			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 14,
					action: Box::new(Action::UpdateWelcomeScreen(screen)),
				}),
				serve_one(
					&listener,
					"PATCH /guilds/10/welcome-screen",
					Some(json!({
						"enabled": true,
						"description": "Hello!",
						"welcome_channels": [{
							"channel_id": "20",
							"description": "General chat",
							"emoji_id": null,
							"emoji_name": null
						}]
					})),
					200,
					r#"{"description":"Hello!","welcome_channels":[{"channel_id":"20","description":"General chat","emoji_id":null,"emoji_name":null}]}"#,
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::WelcomeScreen(w)),
					..
				} if w.enabled && w.welcome_channels.len() == 1
			));

			// 7. Admin Onboarding PUT
			let onboarding = AdminOnboarding {
				guild_id: Id(10),
				prompts: vec![],
				default_channel_ids: vec![Id(20)],
				enabled: true,
				mode: 0,
			};
			let (ev, ()) = tokio::join!(
				api.execute(Command::ServerExtras {
					guild: Some(Id(10)),
					request: 15,
					action: Box::new(Action::UpdateAdminOnboarding(Box::new(onboarding))),
				}),
				serve_one(
					&listener,
					"PUT /guilds/10/onboarding",
					Some(json!({
						"prompts": [],
						"default_channel_ids": ["20"],
						"enabled": true,
						"mode": 0
					})),
					200,
					r#"{"guild_id":"10","prompts":[],"default_channel_ids":["20"],"enabled":true,"mode":0}"#,
				)
			);
			assert!(matches!(
				ev,
				Event::ServerExtras {
					result: Ok(Outcome::AdminOnboarding(o)),
					..
				} if o.enabled && o.default_channel_ids == vec![Id(20)]
			));
		})
		.await
		.unwrap();
	}
}
