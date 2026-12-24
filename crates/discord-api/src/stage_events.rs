//! REST endpoints for Stage Channels, Default Soundboard, Voice Channel Effects, and Scheduled Events.
use crate::{DiscordApi, Failure, write_failure};
use discord_protocol::stage_events::{
	MAX_STAGE_EVENTS_WIRE, decode_default_soundboard, decode_scheduled_event,
	decode_scheduled_events, decode_stage_instance, encode_scheduled_event_create,
	encode_scheduled_event_edit, encode_send_soundboard_sound, encode_stage_instance_create,
	encode_stage_instance_edit, encode_voice_channel_effect, encode_voice_state_edit,
};
use model::stage_events::{Action, Outcome};
use wreq::{Method, StatusCode};

impl DiscordApi {
	pub(crate) async fn stage_events(&self, action: &Action) -> Result<Outcome, Failure> {
		if !action.valid() {
			return Err(Failure::Protocol);
		}
		match action {
			Action::LoadStageInstance { channel_id } => {
				let mut status = None;
				let res = self
					.request_limited_status(
						Method::GET,
						&format!("/stage-instances/{channel_id}"),
						None,
						16 * 1024,
						&mut status,
					)
					.await;
				match res {
					Ok(bytes) => decode_stage_instance(&bytes)
						.map(|inst| Outcome::StageInstance(Some(inst)))
						.map_err(|_| Failure::ProtocolAt("Stage instance response was invalid")),
					Err(_) if status == Some(StatusCode::NOT_FOUND) => {
						Ok(Outcome::StageInstance(None))
					}
					Err(err) => Err(err),
				}
			}
			Action::CreateStageInstance(create) => {
				let body = encode_stage_instance_create(create).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(Method::POST, "/stage-instances", Some(body), 16 * 1024)
					.await
					.map_err(write_failure)?;
				decode_stage_instance(&bytes)
					.map(Outcome::StageInstanceSaved)
					.map_err(|_| Failure::Ambiguous)
			}
			Action::UpdateStageInstance { channel_id, edit } => {
				let body = encode_stage_instance_edit(edit).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/stage-instances/{channel_id}"),
						Some(body),
						16 * 1024,
					)
					.await
					.map_err(write_failure)?;
				decode_stage_instance(&bytes)
					.map(Outcome::StageInstanceSaved)
					.map_err(|_| Failure::Ambiguous)
			}
			Action::DeleteStageInstance { channel_id } => {
				let bytes = self
					.request_limited(
						Method::DELETE,
						&format!("/stage-instances/{channel_id}"),
						None,
						4096,
					)
					.await
					.map_err(write_failure)?;
				if !bytes.is_empty() {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::StageInstanceDeleted {
					channel_id: *channel_id,
				})
			}
			Action::UpdateVoiceState(edit) => {
				let body = encode_voice_state_edit(edit).map_err(|_| Failure::Protocol)?;
				let target = match edit.user_id {
					Some(user_id) => format!("/guilds/{}/voice-states/{user_id}", edit.guild_id),
					None => format!("/guilds/{}/voice-states/@me", edit.guild_id),
				};
				let _ = self
					.request_limited(Method::PATCH, &target, Some(body), 4096)
					.await
					.map_err(write_failure)?;
				Ok(Outcome::VoiceStateUpdated)
			}
			Action::LoadDefaultSoundboard => {
				let bytes = self
					.request_limited(
						Method::GET,
						"/soundboard-default-sounds",
						None,
						MAX_STAGE_EVENTS_WIRE,
					)
					.await?;
				decode_default_soundboard(&bytes)
					.map(Outcome::DefaultSoundboardSounds)
					.map_err(|_| Failure::ProtocolAt("Default soundboard response was invalid"))
			}
			Action::SendSoundboardSound {
				channel_id,
				sound_id,
				source_guild_id,
			} => {
				let body = encode_send_soundboard_sound(*sound_id, *source_guild_id)
					.map_err(|_| Failure::Protocol)?;
				let _ = self
					.request_limited(
						Method::POST,
						&format!("/channels/{channel_id}/send-soundboard-sound"),
						Some(body),
						4096,
					)
					.await
					.map_err(write_failure)?;
				Ok(Outcome::SoundboardSoundSent)
			}
			Action::SendVoiceChannelEffect { channel_id, effect } => {
				let body = encode_voice_channel_effect(effect).map_err(|_| Failure::Protocol)?;
				let _ = self
					.request_limited(
						Method::POST,
						&format!("/channels/{channel_id}/voice-channel-effects"),
						Some(body),
						4096,
					)
					.await
					.map_err(write_failure)?;
				Ok(Outcome::VoiceChannelEffectSent)
			}
			Action::LoadScheduledEvents { guild_id } => {
				let bytes = self
					.request_limited(
						Method::GET,
						&format!("/guilds/{guild_id}/scheduled-events?with_user_count=true"),
						None,
						MAX_STAGE_EVENTS_WIRE,
					)
					.await?;
				decode_scheduled_events(&bytes, *guild_id)
					.map(|events| Outcome::ScheduledEvents {
						guild_id: *guild_id,
						events,
					})
					.map_err(|_| Failure::ProtocolAt("Scheduled events response was invalid"))
			}
			Action::CreateScheduledEvent { guild_id, create } => {
				let body = encode_scheduled_event_create(create).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::POST,
						&format!("/guilds/{guild_id}/scheduled-events"),
						Some(body),
						64 * 1024,
					)
					.await
					.map_err(write_failure)?;
				decode_scheduled_event(&bytes, Some(*guild_id))
					.map(|ev| Outcome::ScheduledEventSaved(Box::new(ev)))
					.map_err(|_| Failure::Ambiguous)
			}
			Action::UpdateScheduledEvent {
				guild_id,
				event_id,
				edit,
			} => {
				let body = encode_scheduled_event_edit(edit).map_err(|_| Failure::Protocol)?;
				let bytes = self
					.request_limited(
						Method::PATCH,
						&format!("/guilds/{guild_id}/scheduled-events/{event_id}"),
						Some(body),
						64 * 1024,
					)
					.await
					.map_err(write_failure)?;
				let saved = decode_scheduled_event(&bytes, Some(*guild_id))
					.map_err(|_| Failure::Ambiguous)?;
				if saved.id != *event_id {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::ScheduledEventSaved(Box::new(saved)))
			}
			Action::DeleteScheduledEvent { guild_id, event_id } => {
				let bytes = self
					.request_limited(
						Method::DELETE,
						&format!("/guilds/{guild_id}/scheduled-events/{event_id}"),
						None,
						4096,
					)
					.await
					.map_err(write_failure)?;
				if !bytes.is_empty() {
					return Err(Failure::Ambiguous);
				}
				Ok(Outcome::ScheduledEventDeleted {
					guild_id: *guild_id,
					event_id: *event_id,
				})
			}
			Action::SetScheduledEventInterest {
				guild_id,
				event_id,
				interested,
			} => {
				let method = if *interested {
					Method::PUT
				} else {
					Method::DELETE
				};
				let _ = self
					.request_limited(
						method,
						&format!("/guilds/{guild_id}/scheduled-events/{event_id}/users/@me"),
						None,
						4096,
					)
					.await
					.map_err(write_failure)?;
				Ok(Outcome::ScheduledEventInterest {
					guild_id: *guild_id,
					event_id: *event_id,
					interested: *interested,
				})
			}
		}
	}
}
