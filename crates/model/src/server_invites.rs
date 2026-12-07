//! Bounded guild invite administration; absent service metadata stays unknown.
use crate::{Id, User};
pub const MAX_ITEMS: usize = 1000;
pub const MAX_BYTES: usize = 1024 * 1024;
pub const PAUSED_FEATURE: &str = "INVITES_DISABLED";
#[derive(Clone)]
pub struct Invite {
	pub code: String,
	pub inviter: Option<User>,
	pub channel: Option<Id>,
	pub channel_name: Option<String>,
	pub uses: Option<u64>,
	pub max_uses: Option<u64>,
	pub max_age: Option<u64>,
	pub created_at: Option<i128>,
	pub expires_at: Option<i128>,
	pub temporary: Option<bool>,
	pub roles: Option<Vec<Id>>,
}
impl Invite {
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.code.capacity()
			+ self.inviter.as_ref().map_or(0, User::heap_bytes)
			+ crate::validation::opt_str_capacity(&self.channel_name)
			+ self
				.roles
				.as_ref()
				.map_or(0, |roles| roles.capacity() * size_of::<Id>())
	}
	pub fn valid(&self) -> bool {
		valid_code(&self.code)
			&& self.bytes() <= 2048
			&& self.channel.is_none_or(Id::is_valid)
			&& self
				.roles
				.as_ref()
				.is_none_or(|roles| roles.len() <= 100 && roles.iter().all(|role| role.is_valid()))
			&& self
				.inviter
				.as_ref()
				.is_none_or(|user| user.id.is_valid() && user.heap_bytes() <= 1024)
			&& self
				.channel_name
				.as_deref()
				.is_none_or(|value| crate::validation::valid_text_bytes(value, 400))
			&& [self.created_at, self.expires_at].into_iter().all(|value| {
				value.is_none_or(|value| (0..=253_402_300_799_999_999_999_i128).contains(&value))
			})
	}
}
#[derive(Clone)]
pub struct Snapshot {
	pub guild: Id,
	pub items: Vec<Invite>,
	pub features: Vec<String>,
}
impl Snapshot {
	pub fn paused(&self) -> bool {
		self.features
			.iter()
			.any(|feature| feature == PAUSED_FEATURE)
	}
	pub fn bytes(&self) -> usize {
		size_of::<Self>()
			+ self.items.iter().map(Invite::bytes).sum::<usize>()
			+ crate::validation::vec_spare_bytes(&self.items)
			+ self.features.capacity() * size_of::<String>()
			+ self.features.iter().map(String::capacity).sum::<usize>()
	}
	pub fn valid(&self) -> bool {
		let mut seen = std::collections::BTreeSet::new();
		self.guild.0 != 0
			&& self.items.len() <= MAX_ITEMS
			&& self.bytes() <= MAX_BYTES
			&& self
				.items
				.iter()
				.all(|invite| invite.valid() && seen.insert(&invite.code))
			&& valid_features(&self.features)
	}
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
	Load,
	Revoke { code: String },
	SetPaused { paused: bool },
}
impl Action {
	pub fn write(&self) -> bool {
		!matches!(self, Self::Load)
	}
	pub fn valid(&self) -> bool {
		match self {
			Self::Revoke { code } => code.capacity() <= 100 && valid_code(code),
			_ => true,
		}
	}
	pub fn normalize(&mut self) {
		if let Self::Revoke { code } = self {
			code.shrink_to_fit();
		}
	}
}
pub fn valid_code(code: &str) -> bool {
	crate::validation::valid_ascii_slug(code, 1, 100)
}
pub fn valid_features(features: &[String]) -> bool {
	crate::validation::valid_feature_list(features)
}
