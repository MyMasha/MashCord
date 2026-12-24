use super::{LocalStore, Result, StoreError};
use model::{Id, MAX_SAVED_ACCOUNTS, OwnPresence, PresenceStatus};
use std::collections::BTreeMap;

impl LocalStore {
	pub fn account_presences(&self) -> Result<BTreeMap<Id, OwnPresence>> {
		let mut query = self.0.prepare(
			"SELECT account, status, CASE WHEN typeof(custom_status)='text' AND length(CAST(custom_status AS BLOB))<=512 THEN custom_status ELSE NULL END, expires, CASE WHEN typeof(emoji_id)='text' AND length(emoji_id) BETWEEN 1 AND 20 THEN emoji_id ELSE NULL END, CASE WHEN typeof(emoji_name)='text' AND length(CAST(emoji_name AS BLOB)) BETWEEN 1 AND 128 THEN emoji_name ELSE NULL END FROM account_presence",
		)?;
		let mut rows = query.query([])?;
		let mut presences = BTreeMap::new();
		while presences.len() < MAX_SAVED_ACCOUNTS {
			let Some(row) = rows.next()? else {
				break;
			};
			let account: String = row.get(0)?;
			let status: String = row.get(1)?;
			let custom_status: Option<String> = row.get(2)?;
			let expires: Option<i64> = row.get(3)?;
			let raw_emoji_id: Option<String> = row.get(4)?;
			let emoji_name: Option<String> = row.get(5)?;
			let Some(custom_status) = custom_status else {
				continue;
			};
			let Ok(account) = account.parse::<Id>() else {
				continue;
			};
			if account.0 == 0 {
				continue;
			}
			let Some(status) = PresenceStatus::parse(&status) else {
				continue;
			};
			let expires_at_ms = match expires {
				None => None,
				Some(expires) if expires > 0 => u64::try_from(expires).ok(),
				Some(_) => continue,
			};
			let emoji_id = match raw_emoji_id {
				None => None,
				Some(raw) => match raw.parse::<Id>() {
					Ok(id) if id.0 != 0 => Some(id),
					_ => continue,
				},
			};
			let presence = OwnPresence {
				status,
				custom_status,
				emoji_id,
				emoji_name,
				expires_at_ms,
			};
			if presence.has_custom_status() && !presence.valid() {
				continue;
			}
			presences.insert(account, presence);
		}
		Ok(presences)
	}

	pub fn save_account_presence(&self, account: Id, presence: &OwnPresence) -> Result<()> {
		if account.0 == 0 || !presence.valid() {
			return Err(StoreError::Capacity);
		}
		let expires = match presence.expires_at_ms {
			None => None,
			Some(0) => return Err(StoreError::Capacity),
			Some(expires) => Some(i64::try_from(expires).map_err(|_| StoreError::Capacity)?),
		};
		let emoji_id = presence.emoji_id.map(|id| id.to_string());
		let emoji_name = presence.emoji_name.as_deref();
		self.0.execute(
			"INSERT INTO account_presence(account,status,custom_status,expires,emoji_id,emoji_name) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(account) DO UPDATE SET status=excluded.status, custom_status=excluded.custom_status, expires=excluded.expires, emoji_id=excluded.emoji_id, emoji_name=excluded.emoji_name",
			rusqlite::params![
				account.to_string(),
				presence.status.wire(),
				presence.custom_status,
				expires,
				emoji_id,
				emoji_name,
			],
		)?;
		Ok(())
	}
}
