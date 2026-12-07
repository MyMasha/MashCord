//! Account messaging permissions, shared by the offline preview and service settings.
use crate::Id;

pub const MAX_GUILDS: usize = 4096;
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Snapshot {
	/// Service enum: 0 defaults to non-friends, 1 disabled, 2 non-friends, 3 all.
	pub spam_filter: u32,
	pub default_allow_dms: bool,
	pub restricted_guilds: Vec<Id>,
	pub default_filter_requests: bool,
	pub unfiltered_guilds: Vec<Id>,
	pub friend_source_flags: u32,
	pub personalized_requests: bool,
	pub game_friend_dms: bool,
	/// Service enum: 0 defaults to all, 1 all, 2 same game, 3 none.
	pub game_dms: u32,
}
impl Default for Snapshot {
	fn default() -> Self {
		Self {
			spam_filter: 0,
			default_allow_dms: true,
			restricted_guilds: Vec::new(),
			default_filter_requests: true,
			unfiltered_guilds: Vec::new(),
			friend_source_flags: 14,
			personalized_requests: true,
			game_friend_dms: true,
			game_dms: 0,
		}
	}
}
impl Snapshot {
	pub fn allow_dms(&self, guild: Option<Id>) -> bool {
		guild.map_or(self.default_allow_dms, |id| {
			self.restricted_guilds.binary_search(&id).is_err()
		})
	}
	pub fn filter_requests(&self, guild: Option<Id>) -> bool {
		guild.map_or(self.default_filter_requests, |id| {
			self.unfiltered_guilds.binary_search(&id).is_err()
		})
	}
	pub fn valid(&self) -> bool {
		[&self.restricted_guilds, &self.unfiltered_guilds]
			.into_iter()
			.all(|ids| {
				ids.len() <= MAX_GUILDS
					&& ids.capacity() <= MAX_GUILDS
					&& ids.iter().all(|id| id.0 != 0)
					&& ids.windows(2).all(|v| v[0] < v[1])
			})
	}
	pub fn bytes(&self) -> usize {
		std::mem::size_of::<Self>()
			+ (self.restricted_guilds.capacity() + self.unfiltered_guilds.capacity())
				* std::mem::size_of::<Id>()
	}
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change {
	AllowAllDms { guilds: Vec<Id>, enabled: bool },
	FilterAllRequests { guilds: Vec<Id>, enabled: bool },
	SpamFilter(u32),
	DefaultAllowDms(bool),
	AllowGuildDms(Id, bool),
	DefaultFilterRequests(bool),
	FilterGuildRequests(Id, bool),
	Everyone(bool),
	FriendsOfFriends(bool),
	ServerMembers(bool),
	PersonalizedRequests(bool),
	GameFriendDms(bool),
	GameDms(u32),
}
impl Change {
	pub fn bytes(&self) -> usize {
		std::mem::size_of::<Self>()
			+ match self {
				Self::AllowAllDms { guilds, .. } | Self::FilterAllRequests { guilds, .. } => {
					guilds.capacity() * std::mem::size_of::<Id>()
				}
				_ => 0,
			}
	}
	pub fn valid(&self) -> bool {
		match self {
			Self::AllowAllDms { guilds, .. } | Self::FilterAllRequests { guilds, .. } => {
				guilds.capacity() <= MAX_GUILDS && guilds.iter().all(|id| id.0 != 0)
			}
			Self::SpamFilter(v) | Self::GameDms(v) => (1..=3).contains(v),
			Self::AllowGuildDms(id, _) | Self::FilterGuildRequests(id, _) => id.0 != 0,
			_ => true,
		}
	}
	pub fn apply(&self, value: &mut Snapshot) {
		match self {
			Self::AllowAllDms { guilds, enabled } | Self::FilterAllRequests { guilds, enabled } => {
				let ids = if matches!(self, Self::AllowAllDms { .. }) {
					value.default_allow_dms = *enabled;
					&mut value.restricted_guilds
				} else {
					value.default_filter_requests = *enabled;
					&mut value.unfiltered_guilds
				};
				let targets: std::collections::BTreeSet<_> =
					guilds.iter().copied().filter(|id| id.is_valid()).collect();
				ids.retain(|id| id.is_valid() && !targets.contains(id));
				if !enabled {
					let remaining = MAX_GUILDS.saturating_sub(ids.len());
					ids.extend(targets.into_iter().take(remaining));
				}
				normalize_guild_list(ids);
			}
			Self::SpamFilter(v) => value.spam_filter = *v,
			Self::DefaultAllowDms(v) => value.default_allow_dms = *v,
			Self::DefaultFilterRequests(v) => value.default_filter_requests = *v,
			Self::AllowGuildDms(id, allow) | Self::FilterGuildRequests(id, allow) => {
				let ids = if matches!(self, Self::AllowGuildDms(..)) {
					&mut value.restricted_guilds
				} else {
					&mut value.unfiltered_guilds
				};
				ids.retain(|v| v.is_valid() && v != id);
				if !allow && id.is_valid() && ids.len() < MAX_GUILDS {
					ids.push(*id);
				}
				normalize_guild_list(ids);
			}
			Self::Everyone(v) => {
				if *v {
					value.friend_source_flags |= 14;
				} else {
					value.friend_source_flags &= !8;
				}
			}
			Self::FriendsOfFriends(v) | Self::ServerMembers(v) => {
				let bit = if matches!(self, Self::FriendsOfFriends(_)) {
					2
				} else {
					4
				};
				if *v {
					value.friend_source_flags |= bit;
				} else {
					value.friend_source_flags &= !(bit | 8);
				}
			}
			Self::PersonalizedRequests(v) => value.personalized_requests = *v,
			Self::GameFriendDms(v) => value.game_friend_dms = *v,
			Self::GameDms(v) => value.game_dms = *v,
		}
	}
}

fn normalize_guild_list(ids: &mut Vec<Id>) {
	ids.sort_unstable();
	ids.dedup();
	ids.truncate(MAX_GUILDS);
	ids.shrink_to_fit();
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn applying_valid_change_preserves_snapshot_max_guilds_invariant() {
		let full_ids = || -> Vec<Id> {
			let mut ids = Vec::with_capacity(MAX_GUILDS);
			ids.extend((1..=MAX_GUILDS as u64).map(Id));
			ids.shrink_to_fit();
			ids
		};
		let mut snapshot = Snapshot {
			restricted_guilds: full_ids(),
			unfiltered_guilds: full_ids(),
			..Snapshot::default()
		};
		assert!(snapshot.valid());

		let extra_dms = Change::AllowGuildDms(Id(MAX_GUILDS as u64 + 1), false);
		assert!(extra_dms.valid());
		extra_dms.apply(&mut snapshot);
		assert!(snapshot.valid());
		assert!(snapshot.restricted_guilds.len() <= MAX_GUILDS);

		let extra_req = Change::FilterGuildRequests(Id(MAX_GUILDS as u64 + 1), false);
		assert!(extra_req.valid());
		extra_req.apply(&mut snapshot);
		assert!(snapshot.valid());
		assert!(snapshot.unfiltered_guilds.len() <= MAX_GUILDS);

		let batch_dms = Change::AllowAllDms {
			guilds: vec![Id(MAX_GUILDS as u64 + 2), Id(MAX_GUILDS as u64 + 3)],
			enabled: false,
		};
		assert!(batch_dms.valid());
		batch_dms.apply(&mut snapshot);
		assert!(snapshot.valid());
		assert!(snapshot.restricted_guilds.len() <= MAX_GUILDS);

		let batch_req = Change::FilterAllRequests {
			guilds: vec![Id(MAX_GUILDS as u64 + 2), Id(MAX_GUILDS as u64 + 3)],
			enabled: false,
		};
		assert!(batch_req.valid());
		batch_req.apply(&mut snapshot);
		assert!(snapshot.valid());
		assert!(snapshot.unfiltered_guilds.len() <= MAX_GUILDS);
	}
}
