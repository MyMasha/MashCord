//! Unofficial session-scoped interaction responses and command index invalidations.
//! Uncorrelatable events are ignored.
use client_core::{Event, auth::Failure, interactions};
use model::application_commands::{Choice, MAX_AUTOCOMPLETE_CHOICES};
use serde::Deserialize;
use serde_json::value::RawValue;

#[derive(Deserialize)]
struct Outcome {
	#[serde(default)]
	id: Option<model::Id>,
	#[serde(default)]
	nonce: Option<Nonce>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum Nonce {
	Text(String),
	Number(u64),
}
impl Nonce {
	fn into_string(self) -> String {
		match self {
			Self::Text(s) => s,
			Self::Number(n) => n.to_string(),
		}
	}
}
#[derive(Deserialize)]
struct Application {
	id: model::Id,
}
#[derive(Deserialize)]
struct Modal {
	id: model::Id,
	application: Application,
	custom_id: String,
	title: String,
	components: Vec<model::Component>,
}
#[derive(Deserialize)]
struct AutocompleteResponse {
	#[serde(default)]
	nonce: Option<Nonce>,
	#[serde(default)]
	choices: Option<Vec<Box<RawValue>>>,
}
#[derive(Deserialize)]
struct IndexUpdate {
	#[serde(default)]
	guild_id: Option<model::Id>,
}

fn valid_nonce(nonce: Option<Nonce>) -> Option<String> {
	nonce
		.map(Nonce::into_string)
		.filter(|n| !n.is_empty() && n.len() <= 64 && !n.chars().any(char::is_control))
}

pub(super) fn event(name: &str, bytes: &[u8]) -> Result<Option<Event>, Failure> {
	if bytes.len() > 256 * 1024 {
		return Ok(None);
	}
	match name {
		"GUILD_APPLICATION_COMMAND_INDEX_UPDATE" => {
			let guild = serde_json::from_slice::<IndexUpdate>(bytes)
				.ok()
				.and_then(|u| u.guild_id)
				.filter(|id| id.0 != 0);
			return Ok(Some(Event::ApplicationCommandsInvalidated { guild }));
		}
		"USER_APPLICATION_UPDATE" | "USER_APPLICATION_REMOVE" => {
			return Ok(Some(Event::ApplicationCommandsInvalidated { guild: None }));
		}
		"APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE" => {
			let Ok(response) = serde_json::from_slice::<AutocompleteResponse>(bytes) else {
				return Ok(None);
			};
			let Some(nonce) = valid_nonce(response.nonce) else {
				return Ok(None);
			};
			let mut choices = Vec::new();
			for raw in response.choices.unwrap_or_default() {
				if choices.len() >= MAX_AUTOCOMPLETE_CHOICES {
					break;
				}
				if let Ok(choice) = serde_json::from_str::<Choice>(raw.get())
					&& choice.valid()
				{
					choices.push(choice);
				}
			}
			return Ok(Some(Event::ApplicationCommandAutocomplete {
				nonce,
				choices,
			}));
		}
		_ => {}
	}
	let Ok(outcome) = serde_json::from_slice::<Outcome>(bytes) else {
		return Ok(None);
	};
	let nonce = valid_nonce(outcome.nonce);
	let id = outcome.id.filter(|id| id.0 != 0);
	let event = match name {
		"INTERACTION_CREATE" => {
			let (Some(nonce), Some(id)) = (nonce, id) else {
				return Ok(None);
			};
			interactions::Event::Created { nonce, id }
		}
		"INTERACTION_SUCCESS" => {
			if nonce.is_none() && id.is_none() {
				return Ok(None);
			}
			interactions::Event::Success { nonce, id }
		}
		"INTERACTION_FAILURE" => {
			if nonce.is_none() && id.is_none() {
				return Ok(None);
			}
			interactions::Event::Failed { nonce, id }
		}
		"INTERACTION_MODAL_CREATE" => {
			let Ok(modal) = serde_json::from_slice::<Modal>(bytes) else {
				return Ok(None);
			};
			if modal.id.0 == 0
				|| modal.application.id.0 == 0
				|| modal.title.is_empty()
				|| modal.title.chars().count() > 45
				|| modal.custom_id.is_empty()
				|| modal.custom_id.chars().count() > 100
				|| modal.components.len() > 5
				|| !model::valid_components(&modal.components)
			{
				return Ok(None);
			}
			let id = id.or(Some(modal.id));
			interactions::Event::Modal {
				nonce,
				id,
				modal: Box::new(interactions::Modal {
					id: modal.id,
					application_id: modal.application.id,
					custom_id: modal.custom_id,
					title: modal.title,
					components: modal.components,
				}),
			}
		}
		_ => return Ok(None),
	};
	Ok(Some(Event::Interaction(event)))
}

#[cfg(test)]
mod tests {
	use super::*;
	use model::Id;
	use serde_json::json;

	#[test]
	fn decodes_interaction_create_fallback_ids_autocomplete_and_invalidations() {
		let created = event("INTERACTION_CREATE", br#"{"id":"777","nonce":"12345"}"#).unwrap();
		assert!(matches!(
			created,
			Some(Event::Interaction(interactions::Event::Created { nonce, id }))
			if nonce == "12345" && id == Id(777)
		));

		let success_by_id = event("INTERACTION_SUCCESS", br#"{"id":"777"}"#).unwrap();
		assert!(matches!(
			success_by_id,
			Some(Event::Interaction(interactions::Event::Success {
				nonce: None,
				id: Some(Id(777))
			}))
		));

		let failed_by_id =
			event("INTERACTION_FAILURE", br#"{"id":"777","reason_code":1}"#).unwrap();
		assert!(matches!(
			failed_by_id,
			Some(Event::Interaction(interactions::Event::Failed {
				nonce: None,
				id: Some(Id(777))
			}))
		));

		let modal_by_id = event(
			"INTERACTION_MODAL_CREATE",
			br#"{"id":"777","application":{"id":"12"},"custom_id":"c","title":"T","components":[]}"#,
		)
		.unwrap();
		assert!(matches!(
			modal_by_id,
			Some(Event::Interaction(interactions::Event::Modal {
				nonce: None,
				id: Some(Id(777)),
				..
			}))
		));

		// Neither nonce nor id -> ignored.
		assert!(event("INTERACTION_SUCCESS", br#"{}"#).unwrap().is_none());

		// Autocomplete response skips malformed items and caps at 25.
		let mut raw_choices: Vec<serde_json::Value> = (0..30)
			.map(|i| json!({"name": format!("Item {i}"), "value": format!("v{i}")}))
			.collect();
		raw_choices.insert(0, json!({"name": "", "value": "bad"}));
		let ac = event(
			"APPLICATION_COMMAND_AUTOCOMPLETE_RESPONSE",
			&serde_json::to_vec(&json!({"nonce": "999", "choices": raw_choices})).unwrap(),
		)
		.unwrap();
		let Some(Event::ApplicationCommandAutocomplete { nonce, choices }) = ac else {
			panic!("expected autocomplete event");
		};
		assert_eq!(nonce, "999");
		assert_eq!(choices.len(), 25);

		assert!(matches!(
			event(
				"GUILD_APPLICATION_COMMAND_INDEX_UPDATE",
				br#"{"guild_id":"42"}"#
			)
			.unwrap(),
			Some(Event::ApplicationCommandsInvalidated {
				guild: Some(Id(42))
			})
		));
		assert!(matches!(
			event("USER_APPLICATION_UPDATE", br#"{}"#).unwrap(),
			Some(Event::ApplicationCommandsInvalidated { guild: None })
		));
		assert!(matches!(
			event("USER_APPLICATION_REMOVE", br#"{}"#).unwrap(),
			Some(Event::ApplicationCommandsInvalidated { guild: None })
		));
	}
}
