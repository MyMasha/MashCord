use crate::{AppEventKind, Capability, InterfaceTweak};
use serde::Serialize;
/// Public host contract metadata; contains no account or installation information.
#[derive(Serialize)]
pub struct HostInfo {
	pub api_version: u32,
	pub sdk_revision: u32,
	pub capabilities: &'static [Capability],
	pub app_events: &'static [AppEventKind],
	pub interface_tweaks: &'static [InterfaceTweak],
}
impl HostInfo {
	pub fn current() -> Self {
		Self {
			api_version: crate::API_VERSION,
			sdk_revision: 1,
			capabilities: Capability::ALL,
			app_events: AppEventKind::ALL,
			interface_tweaks: InterfaceTweak::ALL,
		}
	}
}
