//! Wire decoder for `GET /users/@me/mentions`.
use crate::{DecodeError, MessageDto, decode_limited};
use model::Message;

pub const MAX_MENTIONS_PAGE: usize = 25;
pub const MAX_WIRE: usize = 2 * 1024 * 1024;

/// Decodes a bounded page of recent mentions from `GET /users/@me/mentions`.
pub fn decode_mentions(bytes: &[u8], limit: usize) -> Result<Vec<Message>, DecodeError> {
	let cap = limit.clamp(1, MAX_MENTIONS_PAGE);
	let dtos: Vec<MessageDto> = decode_limited(bytes, MAX_WIRE)?;
	if dtos.len() > cap {
		return Err(DecodeError);
	}
	let mut messages = Vec::with_capacity(dtos.len());
	for dto in dtos {
		let message = dto.into_model();
		if message.id.0 == 0 || message.channel.0 == 0 {
			return Err(DecodeError);
		}
		messages.push(message);
	}
	Ok(messages)
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn mentions_decode_valid_page_and_enforce_bounds() {
		let body = br#"[
			{"id":"20","channel_id":"10","author":{"id":"2","username":"alice"},"content":"hello <@1>"},
			{"id":"19","channel_id":"10","author":{"id":"3","username":"bob"},"content":"@everyone"}
		]"#;
		let decoded = decode_mentions(body, 25).unwrap();
		assert_eq!(decoded.len(), 2);
		assert_eq!(decoded[0].id, model::Id(20));
		assert_eq!(decoded[1].id, model::Id(19));

		assert!(decode_mentions(body, 1).is_err());
		assert!(decode_mentions(b"[]", 25).unwrap().is_empty());
		assert!(
			decode_mentions(
				br#"[{"id":"0","channel_id":"10","author":{"id":"2","username":"a"},"content":"x"}]"#,
				25
			)
			.is_err()
		);
	}
}
