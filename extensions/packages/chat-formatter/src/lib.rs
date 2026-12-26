use mashcord_extension_sdk::{Element, Invocation, MAX_IO_BYTES, Output};

const SHRUG: &str = r"¯\_(ツ)_/¯";
const LENNY: &str = "( ͡° ͜ʖ ͡°)";
const MAX_REPLACEMENT_BYTES: usize = MAX_IO_BYTES / 2;

fn mocking_case(input: &str) -> String {
	let mut out = String::with_capacity(input.len());
	let mut upper = false;
	for ch in input.chars() {
		if ch.is_alphabetic() {
			if upper {
				out.extend(ch.to_uppercase());
			} else {
				out.extend(ch.to_lowercase());
			}
			upper = !upper;
		} else {
			out.push(ch);
		}
	}
	out
}

fn smallcaps_char(ch: char) -> char {
	match ch.to_ascii_lowercase() {
		'a' => 'ᴀ',
		'b' => 'ʙ',
		'c' => 'ᴄ',
		'd' => 'ᴅ',
		'e' => 'ᴇ',
		'f' => 'ꜰ',
		'g' => 'ɢ',
		'h' => 'ʜ',
		'i' => 'ɪ',
		'j' => 'ᴊ',
		'k' => 'ᴋ',
		'l' => 'ʟ',
		'm' => 'ᴍ',
		'n' => 'ɴ',
		'o' => 'ᴏ',
		'p' => 'ᴘ',
		'q' => 'ǫ',
		'r' => 'ʀ',
		's' => 'ꜱ',
		't' => 'ᴛ',
		'u' => 'ᴜ',
		'v' => 'ᴠ',
		'w' => 'ᴡ',
		'x' => 'x',
		'y' => 'ʏ',
		'z' => 'ᴢ',
		_ => ch,
	}
}

fn to_smallcaps(input: &str) -> String {
	input.chars().map(smallcaps_char).collect()
}

fn clap_words(input: &str) -> String {
	let mut out = String::with_capacity(input.len().saturating_mul(2));
	for (idx, word) in input.split_whitespace().enumerate() {
		if idx > 0 {
			out.push_str(" 👏 ");
		}
		out.push_str(word);
	}
	out
}

fn spoiler_words(input: &str) -> String {
	let mut out = String::with_capacity(input.len().saturating_add(32));
	let mut in_word = false;
	let mut word = String::new();
	let flush = |buf: &mut String, dst: &mut String| {
		if buf.is_empty() {
			return;
		}
		if buf.len() >= 4 && buf.starts_with("||") && buf.ends_with("||") {
			dst.push_str(buf);
		} else {
			dst.push_str("||");
			dst.push_str(buf);
			dst.push_str("||");
		}
		buf.clear();
	};
	for ch in input.chars() {
		if ch.is_whitespace() {
			if in_word {
				flush(&mut word, &mut out);
				in_word = false;
			}
			out.push(ch);
		} else {
			in_word = true;
			word.push(ch);
		}
	}
	if in_word {
		flush(&mut word, &mut out);
	}
	out
}

fn wrap_codeblock(input: &str) -> String {
	let trimmed = input.trim_matches('\n');
	if trimmed.is_empty() {
		return String::new();
	}
	if trimmed.starts_with("```") && trimmed.ends_with("```") && trimmed.len() >= 6 {
		return trimmed.to_owned();
	}
	let fence = if trimmed.contains("```") {
		"````"
	} else {
		"```"
	};
	format!("{fence}\n{trimmed}\n{fence}")
}

fn append_emoticon(input: &str, emoticon: &str) -> String {
	let trimmed = input.trim_end();
	if trimmed.is_empty() {
		emoticon.to_owned()
	} else {
		format!("{trimmed} {emoticon}")
	}
}

fn transform(action: &str, composer: &str) -> Option<String> {
	match action {
		"mock" => Some(mocking_case(composer)),
		"smallcaps" => Some(to_smallcaps(composer)),
		"clap" => Some(clap_words(composer)),
		"spoiler-words" => Some(spoiler_words(composer)),
		"codeblock" => Some(wrap_codeblock(composer)),
		"shrug" => Some(append_emoticon(composer, SHRUG)),
		"lenny" => Some(append_emoticon(composer, LENNY)),
		_ => None,
	}
}

fn handle(input: Invocation) -> Output {
	let Some(composer) = input.composer.as_deref() else {
		return Output {
			panel: vec![Element::Text {
				text: "Open a composer action to transform your draft text.".to_owned(),
			}],
			..Default::default()
		};
	};
	let Some(transformed) = transform(&input.action, composer) else {
		return Output::default();
	};
	if transformed.len() > MAX_REPLACEMENT_BYTES {
		return Output {
			panel: vec![Element::Text {
				text:
					"Transformed text exceeds the composer safety limit; draft was left unchanged."
						.to_owned(),
			}],
			..Default::default()
		};
	}
	Output {
		replacement: Some(transformed),
		..Default::default()
	}
}

mashcord_extension_sdk::export!(handle);

#[cfg(test)]
mod tests {
	use super::*;
	use mashcord_extension_sdk::{dispatch, serde_json};

	#[test]
	fn formats_all_actions() {
		assert_eq!(mocking_case("hello world"), "hElLo WoRlD");
		assert_eq!(to_smallcaps("Hello"), "ʜᴇʟʟᴏ");
		assert_eq!(clap_words("say it loud"), "say 👏 it 👏 loud");
		assert_eq!(
			spoiler_words("one ||two|| three"),
			"||one|| ||two|| ||three||"
		);
		assert_eq!(wrap_codeblock("let x = 1;"), "```\nlet x = 1;\n```");
		assert_eq!(wrap_codeblock("```\nhi\n```"), "```\nhi\n```");
		assert_eq!(append_emoticon("", SHRUG), SHRUG);
		assert_eq!(append_emoticon("dunno", SHRUG), format!("dunno {SHRUG}"));
		assert_eq!(append_emoticon("hey", LENNY), format!("hey {LENNY}"));
	}

	#[test]
	fn dispatches_via_sdk_json() {
		let bytes = dispatch(br#"{"action":"clap","composer":"a b c"}"#, handle).unwrap();
		let output: Output = serde_json::from_slice(&bytes).unwrap();
		assert_eq!(output.replacement.as_deref(), Some("a 👏 b 👏 c"));
	}
}
