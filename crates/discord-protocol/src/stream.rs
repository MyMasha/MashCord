//! Unofficial normal-user screen-stream Gateway dispatch payloads.
use model::Id;
use serde::Deserialize;

#[derive(Deserialize)]
pub struct Key {
	pub stream_key: String,
}
impl Key {
	/// The server, channel and user this stream key names.
	///
	/// Keys this client has seen are `guild:<guild>:<channel>:<user>` for a server channel and
	/// `call:<channel>:<user>` for a private call. Any other shape names nothing.
	pub fn target(&self) -> Option<(Option<Id>, Id, Id)> {
		if self.stream_key.len() > 128 {
			return None;
		}
		let mut parts = self.stream_key.split(':');
		let guild = match parts.next()? {
			"guild" => Some(parse_id(parts.next()?)?),
			"call" => None,
			_ => return None,
		};
		let channel = parse_id(parts.next()?)?;
		let user = parse_id(parts.next()?)?;
		parts.next().is_none().then_some((guild, channel, user))
	}
}
fn parse_id(value: &str) -> Option<Id> {
	value.parse::<Id>().ok()
}

#[derive(Deserialize)]
pub struct Created {
	pub stream_key: String,
	pub rtc_server_id: Id,
	/// Viewer payloads have been seen without it; the RTC server then stands in.
	#[serde(default)]
	pub rtc_channel_id: Option<Id>,
}

#[derive(Deserialize)]
pub struct ServerUpdate {
	pub stream_key: String,
	pub token: String,
	pub endpoint: Option<String>,
}

#[derive(Deserialize)]
pub struct Deleted {
	pub stream_key: String,
	/// Why Discord ended the stream, for example `user_requested` or `stream_ended`.
	#[serde(default)]
	pub reason: Option<String>,
}

/// Hard cap on retained stream viewer IDs per update; `count` still tracks the total.
pub const MAX_STREAM_VIEWER_IDS: usize = 64;

/// Bounded stream viewer summary from unofficial `STREAM_UPDATE` (`viewer_ids`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Viewers {
	/// Total number of `viewer_ids`, saturating at `u16::MAX`.
	pub count: u16,
	/// Up to [`MAX_STREAM_VIEWER_IDS`] parsed non-zero viewer user IDs.
	pub ids: Vec<Id>,
}

/// Viewer roster refresh for a stream; retains total count plus a bounded list of viewer IDs.
#[derive(Deserialize)]
pub struct Update {
	pub stream_key: String,
	#[serde(
		default,
		rename = "viewer_ids",
		deserialize_with = "deserialize_viewers"
	)]
	pub viewers: Viewers,
}

fn deserialize_viewers<'de, D: serde::Deserializer<'de>>(
	deserializer: D,
) -> Result<Viewers, D::Error> {
	struct ViewerId(Option<Id>);
	impl<'de> Deserialize<'de> for ViewerId {
		fn deserialize<D2: serde::Deserializer<'de>>(d: D2) -> Result<Self, D2::Error> {
			struct IdOrIgnore;
			impl<'de> serde::de::Visitor<'de> for IdOrIgnore {
				type Value = ViewerId;
				fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
					f.write_str("a viewer ID")
				}
				fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
					Ok(ViewerId(parse_id(v)))
				}
				fn visit_u64<E>(self, v: u64) -> Result<Self::Value, E> {
					Ok(ViewerId((v != 0).then_some(Id(v))))
				}
				fn visit_i64<E>(self, _: i64) -> Result<Self::Value, E> {
					Ok(ViewerId(None))
				}
				fn visit_f64<E>(self, _: f64) -> Result<Self::Value, E> {
					Ok(ViewerId(None))
				}
				fn visit_bool<E>(self, _: bool) -> Result<Self::Value, E> {
					Ok(ViewerId(None))
				}
				fn visit_unit<E>(self) -> Result<Self::Value, E> {
					Ok(ViewerId(None))
				}
				fn visit_none<E>(self) -> Result<Self::Value, E> {
					Ok(ViewerId(None))
				}
				fn visit_seq<A: serde::de::SeqAccess<'de>>(
					self,
					mut seq: A,
				) -> Result<Self::Value, A::Error> {
					while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
					Ok(ViewerId(None))
				}
				fn visit_map<A: serde::de::MapAccess<'de>>(
					self,
					mut map: A,
				) -> Result<Self::Value, A::Error> {
					while map
						.next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
						.is_some()
					{}
					Ok(ViewerId(None))
				}
			}
			d.deserialize_any(IdOrIgnore)
		}
	}

	struct ViewerVisitor;
	impl<'de> serde::de::Visitor<'de> for ViewerVisitor {
		type Value = Viewers;
		fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
			f.write_str("a viewer ID list or null")
		}
		fn visit_unit<E>(self) -> Result<Viewers, E> {
			Ok(Viewers::default())
		}
		fn visit_none<E>(self) -> Result<Viewers, E> {
			Ok(Viewers::default())
		}
		fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Viewers, A::Error> {
			let mut count = 0u16;
			let mut ids = Vec::new();
			while ids.len() < MAX_STREAM_VIEWER_IDS {
				let Some(ViewerId(parsed)) = seq.next_element()? else {
					return Ok(Viewers { count, ids });
				};
				count = count.saturating_add(1);
				if let Some(id) = parsed {
					ids.push(id);
				}
			}
			while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
				count = count.saturating_add(1);
			}
			Ok(Viewers { count, ids })
		}
	}
	deserializer.deserialize_any(ViewerVisitor)
}

#[cfg(test)]
mod tests {
	use super::{Key, MAX_STREAM_VIEWER_IDS, Update};
	use model::Id;

	#[test]
	fn stream_keys_name_their_server_or_call_channel_and_user() {
		let target = |key: &str| {
			Key {
				stream_key: key.to_owned(),
			}
			.target()
		};
		assert_eq!(target("guild:1:2:3"), Some((Some(Id(1)), Id(2), Id(3))));
		assert_eq!(target("call:2:3"), Some((None, Id(2), Id(3))));
		for invalid in [
			"",
			"guild:1:2",
			"guild:1:2:3:4",
			"call:2",
			"call:2:3:4",
			"guild:0:2:3",
			"call:2:0",
			"guild:1:2:x",
			"guild:-1:2:3",
			"guild:+1:2:3",
			"dm:2:3",
		] {
			assert_eq!(target(invalid), None, "{invalid}");
		}
		let long = format!("guild:1:2:{}", "3".repeat(120));
		assert_eq!(target(&long), None, "overlong keys name nothing");
	}

	#[test]
	fn viewer_count_bounds_ids_and_tolerates_null() {
		let update: Update = serde_json::from_str(
			r#"{"stream_key":"guild:1:2:3","viewer_ids":["4","5"],"paused":false}"#,
		)
		.unwrap();
		assert_eq!(
			(
				update.stream_key.as_str(),
				update.viewers.count,
				update.viewers.ids.as_slice()
			),
			("guild:1:2:3", 2, &[Id(4), Id(5)][..])
		);
		// Over-cap viewer lists retain total count while bounding stored IDs.
		let many: Vec<String> = (1..=100).map(|i| format!(r#""{i}""#)).collect();
		let payload = format!(r#"{{"stream_key":"k","viewer_ids":[{}]}}"#, many.join(","));
		let capped: Update = serde_json::from_str(&payload).unwrap();
		assert_eq!(capped.viewers.count, 100);
		assert_eq!(capped.viewers.ids.len(), MAX_STREAM_VIEWER_IDS);
		for data in [
			r#"{"stream_key":"k","viewer_ids":null}"#,
			r#"{"stream_key":"k"}"#,
		] {
			let parsed = serde_json::from_str::<Update>(data).unwrap();
			assert_eq!(parsed.viewers.count, 0);
			assert!(parsed.viewers.ids.is_empty());
		}
	}
}
