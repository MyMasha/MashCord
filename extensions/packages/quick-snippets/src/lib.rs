use mashcord_extension_sdk::{Element, Invocation, Output, serde_json};
use serde::{Deserialize, Serialize};

const MAX_SNIPPETS: usize = 32;
const MAX_NAME_BYTES: usize = 48;
const MAX_BODY_BYTES: usize = 4000;
const MAX_OPTION_BYTES: usize = 128;
const MAX_STORAGE_BYTES: usize = 128 * 1024;
const MAX_DRAFT_BYTES: usize = 8000;
const CORRUPT_STORAGE: &str =
	"Saved snippets could not be parsed. Original storage was preserved unchanged.";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Store {
	snippets: Vec<Snippet>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Snippet {
	name: String,
	body: String,
}

fn sanitize_single_line(text: &str, max_bytes: usize) -> String {
	let mut out = String::new();
	for ch in text.chars() {
		let ch = if ch.is_control() { ' ' } else { ch };
		if out.len() + ch.len_utf8() > max_bytes {
			break;
		}
		out.push(ch);
	}
	out.trim().to_owned()
}

fn truncate_utf8(text: &str, max_bytes: usize) -> &str {
	if text.len() <= max_bytes {
		return text;
	}
	let mut end = max_bytes;
	while !text.is_char_boundary(end) {
		end -= 1;
	}
	&text[..end]
}

fn snippet_option(index: usize, snippet: &Snippet) -> String {
	let prefix = format!("{}. ", index + 1);
	let clean_name = sanitize_single_line(&snippet.name, MAX_NAME_BYTES);
	let clean_body = sanitize_single_line(&snippet.body, 56);
	let raw = if clean_body.is_empty() {
		format!("{prefix}{clean_name}")
	} else {
		format!("{prefix}{clean_name}: {clean_body}")
	};
	truncate_utf8(&raw, MAX_OPTION_BYTES).to_owned()
}

fn options_for(store: &Store) -> Vec<String> {
	store
		.snippets
		.iter()
		.enumerate()
		.map(|(i, s)| snippet_option(i, s))
		.collect()
}

fn selected_index(selection: &str, options: &[String]) -> Option<usize> {
	if let Some(pos) = options.iter().position(|opt| opt == selection) {
		return Some(pos);
	}
	let (head, _) = selection.split_once('.')?;
	let one_based = head.trim().parse::<usize>().ok()?;
	one_based.checked_sub(1).filter(|&idx| idx < options.len())
}

fn validate_store(store: &Store) -> bool {
	if store.snippets.len() > MAX_SNIPPETS {
		return false;
	}
	let mut seen = Vec::with_capacity(store.snippets.len());
	for s in &store.snippets {
		let name = s.name.trim();
		if name.is_empty()
			|| name.len() > MAX_NAME_BYTES
			|| name.chars().any(char::is_control)
			|| s.body.is_empty()
			|| s.body.len() > MAX_BODY_BYTES
		{
			return false;
		}
		let key = name.to_ascii_lowercase();
		if seen.contains(&key) {
			return false;
		}
		seen.push(key);
	}
	true
}

fn load_store(input: &Invocation) -> Result<Store, &'static str> {
	let Some(raw) = input.storage.as_deref() else {
		return Ok(Store::default());
	};
	if raw.len() > MAX_STORAGE_BYTES {
		return Err(CORRUPT_STORAGE);
	}
	let parsed: Store = serde_json::from_str(raw).map_err(|_| CORRUPT_STORAGE)?;
	if !validate_store(&parsed) {
		return Err(CORRUPT_STORAGE);
	}
	Ok(parsed)
}

fn build_panel(
	store: &Store,
	status: &str,
	name: &str,
	body: &str,
	selection: &str,
) -> Vec<Element> {
	let mut elements = vec![
		Element::Heading {
			text: format!("Quick Snippets ({}/{})", store.snippets.len(), MAX_SNIPPETS),
		},
		Element::Text {
			text: status.to_owned(),
		},
	];
	let options = options_for(store);
	if !options.is_empty() {
		let active = selected_index(selection, &options)
			.and_then(|idx| options.get(idx))
			.unwrap_or(&options[0])
			.clone();
		elements.push(Element::Select {
			id: "snippet-selection".to_owned(),
			label: "Saved snippets".to_owned(),
			options,
			value: active,
		});
		elements.push(Element::Row {
			children: vec![
				Element::Button {
					id: "load-snippet".to_owned(),
					label: "Load selected".to_owned(),
				},
				Element::Button {
					id: "delete-snippet".to_owned(),
					label: "Delete selected".to_owned(),
				},
			],
		});
	}
	elements.push(Element::Separator);
	elements.push(Element::TextInput {
		id: "snippet-name".to_owned(),
		label: "Snippet name (max 48 bytes)".to_owned(),
		value: name.to_owned(),
	});
	elements.push(Element::TextInput {
		id: "snippet-body".to_owned(),
		label: "Snippet text (max 4000 bytes)".to_owned(),
		value: body.to_owned(),
	});
	elements.push(Element::Button {
		id: "add-snippet".to_owned(),
		label: "Save snippet".to_owned(),
	});
	elements
}

fn find_snippet_in_draft<'a>(store: &'a Store, draft: &str) -> Option<(usize, &'a Snippet)> {
	let trimmed = draft.trim();
	let key = trimmed.strip_prefix('/').unwrap_or(trimmed);
	if !key.is_empty() {
		let key_lower = key.to_ascii_lowercase();
		if let Some(found) = store
			.snippets
			.iter()
			.enumerate()
			.find(|(_, s)| s.name.eq_ignore_ascii_case(&key_lower))
		{
			return Some(found);
		}
	}
	None
}

fn persist_store(output: &mut Output, store: &Store) -> Result<(), &'static str> {
	let encoded = serde_json::to_string(store).map_err(|_| "Could not encode snippets.")?;
	if encoded.len() > MAX_STORAGE_BYTES {
		return Err("Snippets exceed the 128 KiB plugin storage budget. Nothing was saved.");
	}
	output.storage = Some(encoded);
	Ok(())
}

fn handle(input: Invocation) -> Output {
	let mut store = match load_store(&input) {
		Ok(store) => store,
		Err(msg) => {
			return Output {
				panel: vec![
					Element::Heading {
						text: "Quick Snippets".to_owned(),
					},
					Element::Text {
						text: msg.to_owned(),
					},
				],
				..Default::default()
			};
		}
	};

	let mut name = input.value("snippet-name").unwrap_or_default().to_owned();
	let mut body = input.value("snippet-body").unwrap_or_default().to_owned();
	let mut selection = input
		.value("snippet-selection")
		.unwrap_or_default()
		.to_owned();
	let mut output = Output::default();

	let status = match input.action.as_str() {
		"open" => {
			if input.values.is_empty()
				&& let Some(first) = store.snippets.first()
			{
				name = first.name.clone();
				body = first.body.clone();
			}
			if store.snippets.is_empty() {
				"Add a reusable snippet below, then run Insert snippet from the composer."
					.to_owned()
			} else {
				"Type a snippet name (or /name) in the composer and run Insert snippet.".to_owned()
			}
		}
		"add-snippet" => {
			let clean_name = name.trim().to_owned();
			if clean_name.is_empty()
				|| clean_name.len() > MAX_NAME_BYTES
				|| clean_name.chars().any(char::is_control)
			{
				"Enter a snippet name between 1 and 48 UTF-8 bytes without control characters."
					.to_owned()
			} else if body.is_empty() || body.len() > MAX_BODY_BYTES {
				"Enter snippet text between 1 and 4,000 UTF-8 bytes.".to_owned()
			} else if let Some(idx) = store
				.snippets
				.iter()
				.position(|s| s.name.eq_ignore_ascii_case(&clean_name))
			{
				store.snippets[idx] = Snippet {
					name: clean_name.clone(),
					body: body.clone(),
				};
				match persist_store(&mut output, &store) {
					Ok(()) => {
						selection = snippet_option(idx, &store.snippets[idx]);
						name = clean_name;
						"Snippet updated and saved.".to_owned()
					}
					Err(msg) => msg.to_owned(),
				}
			} else if store.snippets.len() >= MAX_SNIPPETS {
				"Snippet limit reached (32). Delete one before adding another.".to_owned()
			} else {
				let idx = store.snippets.len();
				store.snippets.push(Snippet {
					name: clean_name.clone(),
					body: body.clone(),
				});
				match persist_store(&mut output, &store) {
					Ok(()) => {
						selection = snippet_option(idx, &store.snippets[idx]);
						name = clean_name;
						"Snippet saved.".to_owned()
					}
					Err(msg) => {
						store.snippets.pop();
						msg.to_owned()
					}
				}
			}
		}
		"load-snippet" => {
			let options = options_for(&store);
			if let Some(idx) = selected_index(&selection, &options) {
				let s = &store.snippets[idx];
				name = s.name.clone();
				body = s.body.clone();
				selection = options[idx].clone();
				format!("Loaded snippet \"{}\".", s.name)
			} else {
				"No snippet selected to load.".to_owned()
			}
		}
		"delete-snippet" => {
			let options = options_for(&store);
			if let Some(idx) = selected_index(&selection, &options) {
				let removed = store.snippets.remove(idx);
				match persist_store(&mut output, &store) {
					Ok(()) => {
						let new_options = options_for(&store);
						selection = new_options.first().cloned().unwrap_or_default();
						format!("Deleted snippet \"{}\".", removed.name)
					}
					Err(msg) => {
						store.snippets.insert(idx, removed);
						msg.to_owned()
					}
				}
			} else {
				"No snippet selected to delete.".to_owned()
			}
		}
		"insert-snippet" => {
			let Some(draft) = input.composer.as_deref() else {
				return Output {
					panel: build_panel(
						&store,
						"Open Insert snippet from the message composer.",
						&name,
						&body,
						&selection,
					),
					..Default::default()
				};
			};
			if store.snippets.is_empty() {
				"No snippets saved yet. Open Quick Snippets to add one.".to_owned()
			} else if let Some((_, matched)) = find_snippet_in_draft(&store, draft) {
				output.replacement = Some(matched.body.clone());
				format!("Inserted snippet \"{}\".", matched.name)
			} else {
				let options = options_for(&store);
				let idx = selected_index(&selection, &options).unwrap_or(0);
				let snippet = &store.snippets[idx];
				let next = if draft.trim().is_empty() {
					snippet.body.clone()
				} else {
					format!("{}\n{}", draft.trim_end(), snippet.body)
				};
				if next.len() <= MAX_DRAFT_BYTES {
					output.replacement = Some(next);
					format!("Appended snippet \"{}\".", snippet.name)
				} else {
					"Inserted snippet would exceed 8,000 UTF-8 bytes; draft left unchanged."
						.to_owned()
				}
			}
		}
		_ => "Unknown action.".to_owned(),
	};

	output.panel = build_panel(&store, &status, &name, &body, &selection);
	output
}

mashcord_extension_sdk::export!(handle);

#[cfg(test)]
mod tests {
	use super::*;
	use mashcord_extension_sdk::{dispatch, serde_json};

	#[test]
	fn add_list_insert_delete_roundtrip() {
		let add_in = serde_json::json!({
			"action": "add-snippet",
			"values": {
				"snippet-name": "standup",
				"snippet-body": "Yesterday: done\nToday: ship Wasm"
			}
		});
		let add_out: Output = serde_json::from_slice(
			&dispatch(&serde_json::to_vec(&add_in).unwrap(), handle).unwrap(),
		)
		.unwrap();
		let storage = add_out.storage.clone().expect("storage saved");

		let insert_in = serde_json::json!({
			"action": "insert-snippet",
			"composer": "/standup",
			"storage": storage
		});
		let insert_out: Output = serde_json::from_slice(
			&dispatch(&serde_json::to_vec(&insert_in).unwrap(), handle).unwrap(),
		)
		.unwrap();
		assert_eq!(
			insert_out.replacement.as_deref(),
			Some("Yesterday: done\nToday: ship Wasm")
		);

		let del_in = serde_json::json!({
			"action": "delete-snippet",
			"storage": storage,
			"values": { "snippet-selection": "1. standup" }
		});
		let del_out: Output = serde_json::from_slice(
			&dispatch(&serde_json::to_vec(&del_in).unwrap(), handle).unwrap(),
		)
		.unwrap();
		let empty_store: Store = serde_json::from_str(del_out.storage.as_deref().unwrap()).unwrap();
		assert!(empty_store.snippets.is_empty());
	}

	#[test]
	fn corrupt_storage_is_preserved() {
		let raw = serde_json::json!({
			"action": "add-snippet",
			"storage": "{not-valid-json",
			"values": { "snippet-name": "a", "snippet-body": "b" }
		});
		let out: Output =
			serde_json::from_slice(&dispatch(&serde_json::to_vec(&raw).unwrap(), handle).unwrap())
				.unwrap();
		assert!(out.storage.is_none());
	}
}
