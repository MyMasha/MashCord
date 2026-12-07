//! User-copyable decode causes for bug reports. Only the schema path and the error kind are kept:
//! remote strings, numbers, map keys and identifiers are redacted before anything leaves here.
use serde::Deserialize;
use serde_path_to_error::Segment;

const MAX_CAUSE: usize = 512;

/// `None` when `bytes` decodes as `T`; otherwise where and why the first failure happened.
pub(crate) fn trace<'de, T: Deserialize<'de>>(section: &str, bytes: &'de [u8]) -> Option<String> {
	let mut json = serde_json::Deserializer::from_slice(bytes);
	let (path, error) = match serde_path_to_error::deserialize::<_, T>(&mut json) {
		Ok(_) => match json.end() {
			Ok(()) => return None,
			Err(error) => (String::new(), error),
		},
		Err(error) => (path(error.path()), error.into_inner()),
	};
	let location = format!("{section}{path}");
	let location = match location.trim_start_matches('.') {
		"" => "top level",
		location => location,
	};
	let mut cause = format!("{location}: {}", describe(&error));
	if cause.len() > MAX_CAUSE {
		let end = (0..=MAX_CAUSE)
			.rev()
			.find(|&i| cause.is_char_boundary(i))
			.unwrap_or(0);
		cause.truncate(end);
		cause.push('…');
	}
	Some(cause)
}

fn path(path: &serde_path_to_error::Path) -> String {
	use std::fmt::Write as _;
	let mut out = String::new();
	for segment in path.iter() {
		match segment {
			Segment::Seq { index } => {
				let _ = write!(out, "[{index}]");
			}
			Segment::Map { key } | Segment::Enum { variant: key } => {
				out.push('.');
				out.push_str(if schema_name(key) { key } else { "*" });
			}
			Segment::Unknown => out.push_str(".?"),
		}
	}
	out
}

/// Field names are schema; snowflake-keyed maps and free-form keys are account data.
fn schema_name(key: &str) -> bool {
	key.len() <= 64
		&& key.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
		&& key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn describe(error: &serde_json::Error) -> String {
	let position = format!("line {}, column {}", error.line(), error.column());
	match error.classify() {
		serde_json::error::Category::Syntax => format!("malformed JSON at {position}"),
		serde_json::error::Category::Eof => format!("truncated JSON at {position}"),
		serde_json::error::Category::Io => "read failure".into(),
		serde_json::error::Category::Data => {
			let message = error.to_string();
			let message = message
				.rfind(" at line ")
				.map_or(message.as_str(), |end| &message[..end]);
			redact(message)
		}
	}
}

/// Everything after "expected" describes the local schema; before it, only schema field names
/// in "missing/duplicate field" survive. Quoted or backticked remote values become `…`.
fn redact(message: &str) -> String {
	let keep_first = message.starts_with("missing field") || message.starts_with("duplicate field");
	let mut out = String::with_capacity(message.len());
	let mut quoted = None;
	let mut quotes = 0;
	let mut escaped = false;
	for (index, c) in message.char_indices() {
		if quoted.is_none()
			&& message[index..].starts_with("expected")
			&& message[..index]
				.chars()
				.next_back()
				.is_none_or(|prev| !prev.is_alphanumeric() && prev != '_')
		{
			out.push_str(&message[index..]);
			break;
		}
		match quoted {
			Some('"') if escaped => escaped = false,
			Some('"') if c == '\\' => escaped = true,
			Some(close) if c == close => {
				quoted = None;
				out.push(c);
			}
			Some(_) => {
				if keep_first && quotes == 1 {
					out.push(c);
				}
			}
			None => {
				if c == '`' {
					quotes += 1;
					out.push('`');
					if keep_first && quotes == 1 {
						quoted = Some('`');
					} else {
						out.push('…');
						if let Some(rel) = message[index + 1..].rfind("`, expected ") {
							out.push_str(&message[index + 1 + rel..]);
						} else {
							out.push('`');
						}
						break;
					}
				} else if c == '"' {
					quoted = Some('"');
					quotes += 1;
					out.push('"');
					if !(keep_first && quotes == 1) {
						out.push('…');
					}
				} else {
					out.push(c);
				}
			}
		}
	}
	out.retain(|c| !c.is_control());
	out
}

#[cfg(test)]
mod tests {
	use super::trace;
	use serde::Deserialize;

	#[derive(Deserialize)]
	#[allow(dead_code)]
	struct Channel {
		id: model::Id,
		name: u32,
	}
	#[derive(Deserialize)]
	#[allow(dead_code)]
	struct Guild {
		channels: Vec<Channel>,
		roles: std::collections::BTreeMap<String, Channel>,
	}

	#[test]
	fn reports_schema_path_without_remote_values() {
		let bytes =
			br#"{"channels":[{"id":"1","name":1},{"id":"2","name":"secret name"}],"roles":{}}"#;
		let cause = trace::<Guild>("guilds[0]", bytes).unwrap();
		assert_eq!(
			cause,
			"guilds[0].channels[1].name: invalid type: string \"…\", expected u32"
		);
		let with_expected =
			br#"{"channels":[{"id":"1","name":"secret \"expected\" token"}],"roles":{}}"#;
		let cause = trace::<Guild>("guilds[0]", with_expected).unwrap();
		assert_eq!(
			cause,
			"guilds[0].channels[0].name: invalid type: string \"…\", expected u32"
		);
		assert!(!cause.contains("secret") && !cause.contains("token"));
	}

	#[test]
	fn redacts_identifier_map_keys_and_keeps_missing_field_names() {
		let bytes = br#"{"channels":[],"roles":{"123456789012345678":{"id":"3"}}}"#;
		assert_eq!(
			trace::<Guild>("", bytes).unwrap(),
			"roles.*: missing field `name`"
		);
		assert!(trace::<Guild>("", br#"{"channels":[],"roles":{}}"#).is_none());
		assert!(
			trace::<Guild>("", br#"{"channels":[}"#)
				.unwrap()
				.contains("malformed JSON")
		);
	}

	#[test]
	fn redact_does_not_leak_backtick_or_backslash_payloads_in_unknown_variant() {
		#[derive(Deserialize)]
		#[allow(dead_code)]
		enum Kind {
			Alpha,
			Beta,
		}

		let with_backtick = trace::<Kind>("kind", br#""a`SECRET expected LEAK""#).unwrap();
		assert!(
			!with_backtick.contains("SECRET") && !with_backtick.contains("LEAK"),
			"redacted cause leaked payload: {with_backtick}"
		);
		assert_eq!(
			with_backtick,
			"kind: unknown variant `…`, expected `Alpha` or `Beta`"
		);

		let with_backslash = trace::<Kind>("kind", br#""secret\\""#).unwrap();
		assert!(
			!with_backslash.contains("secret"),
			"redacted cause leaked payload: {with_backslash}"
		);
		assert_eq!(
			with_backslash,
			"kind: unknown variant `…`, expected `Alpha` or `Beta`"
		);
	}
}
