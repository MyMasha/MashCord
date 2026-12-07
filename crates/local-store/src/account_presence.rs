use super::{LocalStore, Result, StoreError};
use model::{Id, MAX_SAVED_ACCOUNTS, OwnPresence, PresenceStatus};
use std::collections::BTreeMap;

impl LocalStore {
	pub fn account_presences(&self) -> Result<BTreeMap<Id, OwnPresence>> {
		let mut query = self.0.prepare(
			"SELECT ap.account, ap.status, ap.custom_status, ap.expires
             FROM account_presence ap
             LEFT JOIN accounts a ON a.account = ap.account AND typeof(a.touched) = 'integer'
             WHERE typeof(ap.account)='text' AND length(CAST(ap.account AS BLOB)) BETWEEN 1 AND 20
               AND typeof(ap.status)='text' AND ap.status IN ('online','idle','dnd','invisible')
               AND typeof(ap.custom_status)='text' AND length(CAST(ap.custom_status AS BLOB))<=512
               AND (ap.expires IS NULL OR (typeof(ap.expires)='integer' AND ap.expires>0))
             ORDER BY (a.account IS NOT NULL) DESC, a.touched DESC, ap.rowid DESC, ap.account",
		)?;
		let mut rows = query.query([])?;
		let mut presences = BTreeMap::new();
		while presences.len() < MAX_SAVED_ACCOUNTS {
			let Some(row) = rows.next()? else {
				break;
			};
			let account: String = row.get(0)?;
			let status: String = row.get(1)?;
			let custom_status: String = row.get(2)?;
			let expires: Option<i64> = row.get(3)?;
			let Ok(account) = account.parse::<Id>() else {
				continue;
			};
			let Some(status) = PresenceStatus::parse(&status) else {
				continue;
			};
			let expires_at_ms = match expires {
				None => None,
				Some(expires) if expires > 0 => u64::try_from(expires).ok(),
				Some(_) => continue,
			};
			let presence = OwnPresence {
				status,
				custom_status,
				expires_at_ms,
			};
			if !presence.valid() {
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
		let account_key = account.to_string();
		self.0.execute(
			"INSERT INTO account_presence(account,status,custom_status,expires) VALUES(?1,?2,?3,?4) ON CONFLICT(account) DO UPDATE SET status=excluded.status, custom_status=excluded.custom_status, expires=excluded.expires",
			rusqlite::params![
				account_key,
				presence.status.wire(),
				presence.custom_status,
				expires
			],
		)?;
		self.0.execute(
			"DELETE FROM account_presence
             WHERE account IS NOT ?1
               AND rowid NOT IN (
                   SELECT ap.rowid
                   FROM account_presence ap
                   LEFT JOIN accounts a ON a.account = ap.account AND typeof(a.touched) = 'integer'
                   WHERE ap.account IS NOT ?1
                     AND typeof(ap.account)='text' AND length(CAST(ap.account AS BLOB)) BETWEEN 1 AND 20
                     AND ap.account != '0'
                     AND typeof(ap.status)='text' AND ap.status IN ('online','idle','dnd','invisible')
                     AND typeof(ap.custom_status)='text' AND length(CAST(ap.custom_status AS BLOB))<=512
                     AND (ap.expires IS NULL OR (typeof(ap.expires)='integer' AND ap.expires>0))
                   ORDER BY (a.account IS NOT NULL) DESC, a.touched DESC, ap.rowid DESC
                   LIMIT ?2
               )",
			rusqlite::params![account_key, MAX_SAVED_ACCOUNTS.saturating_sub(1) as i64],
		)?;
		Ok(())
	}
}
