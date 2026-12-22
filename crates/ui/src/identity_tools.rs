//! Native identity, role color, staff badge, presence, platform, timeout, pronoun,
//! typing-indicator, and member-count helpers for MashCord's native Power Modules suite.
use crate::{design, icons, profiles};
use client_core::State;
use egui::{Color32, RichText, Ui};
use model::{
	ClientPlatforms, Id, MemberList, MemberSlot, PowerModuleId, User, permissions as perms,
};
use std::collections::BTreeSet;

/// Moderation permission bitmask used to classify guild moderators for [`StaffTier::Mod`].
pub const MOD_PERMISSION_MASK: u128 =
	perms::MANAGE_GUILD | perms::KICK_MEMBERS | perms::BAN_MEMBERS | perms::MANAGE_MESSAGES;

/// Horizontal width reserved for the [`owner_crown`] indicator in compact rows.
pub const OWNER_CROWN_WIDTH: f32 = 14.0;

/// Horizontal width reserved for the 3-dot channel typing indicator in channel rows.
pub const CHANNEL_TYPING_DOTS_WIDTH: f32 = 22.0;

const MAX_DISPLAY_USERNAME_CHARS: usize = 64;
const MAX_DISPLAY_PRONOUNS_CHARS: usize = 48;

/// Server staff authority tier derived from guild ownership and loaded role permission bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StaffTier {
	Owner,
	Admin,
	Mod,
}

impl StaffTier {
	/// Short pill label shown next to author and member names.
	pub const fn label(self) -> &'static str {
		match self {
			Self::Owner => "OWNER",
			Self::Admin => "ADMIN",
			Self::Mod => "MOD",
		}
	}

	/// Hover description explaining why this badge is displayed.
	pub const fn tooltip(self) -> &'static str {
		match self {
			Self::Owner => "Server Owner",
			Self::Admin => "Server Administrator",
			Self::Mod => "Server Moderator",
		}
	}

	fn accent_color(self, colors: &design::Palette) -> Color32 {
		match self {
			Self::Owner => colors.warning,
			Self::Admin => colors.accent,
			Self::Mod => colors.positive,
		}
	}
}

/// Summary counters displayed by [`PowerModuleId::FullMemberCount`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemberCountSummary {
	pub online: u64,
	pub total: u64,
	pub in_voice: usize,
}

/// Mixes a user snowflake deterministically with SplitMix64 for stable color generation.
fn splitmix64(mut x: u64) -> u64 {
	x = x.wrapping_add(0x9E37_79B9_7F4A_7C15);
	x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
	x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
	x ^ (x >> 31)
}

/// Converts HSL `(h in 0..1, s in 0..1, l in 0..1)` to packed 24-bit sRGB `0xRRGGBB`.
fn hsl_to_rgb_u32(h: f32, s: f32, l: f32) -> u32 {
	let h = h.rem_euclid(1.0);
	let s = s.clamp(0.0, 1.0);
	let l = l.clamp(0.0, 1.0);
	let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
	let hp = h * 6.0;
	let x = c * (1.0 - (hp.rem_euclid(2.0) - 1.0).abs());
	let (r1, g1, b1) = if hp < 1.0 {
		(c, x, 0.0)
	} else if hp < 2.0 {
		(x, c, 0.0)
	} else if hp < 3.0 {
		(0.0, c, x)
	} else if hp < 4.0 {
		(0.0, x, c)
	} else if hp < 5.0 {
		(x, 0.0, c)
	} else {
		(c, 0.0, x)
	};
	let m = l - c * 0.5;
	let to_u8 = |v: f32| ((v + m) * 255.0).round().clamp(0.0, 255.0) as u8;
	(u32::from(to_u8(r1)) << 16) | (u32::from(to_u8(g1)) << 8) | u32::from(to_u8(b1))
}

fn raw_irc_rgb(user_id: u64, dark: bool) -> u32 {
	let hash = splitmix64(user_id);
	let hue = (hash & 0xFFFF) as f32 / 65536.0;
	let sat = 0.65 + (((hash >> 16) & 0xFF) as f32 / 255.0) * 0.20;
	let light = if dark { 0.72 } else { 0.34 };
	hsl_to_rgb_u32(hue, sat, light)
}

/// Deterministic, saturation-aware, WCAG AA legible IRC-style color for `user_id` on the
/// standard Discord dark or light chat surface.
pub fn irc_color_for(user_id: u64, dark: bool) -> Color32 {
	let palette = design::control_colors(dark, design::Variant::Standard);
	irc_color_for_surface(user_id, dark, palette.chat, palette.text_strong)
}

/// Deterministic, saturation-aware, WCAG AA legible IRC-style color adapted to an explicit
/// `surface` background and `fallback` text color.
pub fn irc_color_for_surface(
	user_id: u64,
	dark: bool,
	surface: Color32,
	fallback: Color32,
) -> Color32 {
	let rgb = raw_irc_rgb(user_id, dark);
	design::role_name_color(rgb, surface, fallback)
}

/// Formats `(@username)` when `display_name` differs from `username` (case-insensitively),
/// returning `None` when the username is empty or redundant.
pub fn show_me_your_name_suffix(display_name: &str, username: &str) -> Option<String> {
	let display = display_name.trim();
	let handle = username.trim().trim_start_matches('@');
	if handle.is_empty() {
		return None;
	}
	if display.eq_ignore_ascii_case(handle) || display.to_lowercase() == handle.to_lowercase() {
		return None;
	}
	let bounded: String = handle
		.chars()
		.filter(|c| !c.is_control())
		.take(MAX_DISPLAY_USERNAME_CHARS)
		.collect();
	if bounded.is_empty() {
		return None;
	}
	Some(format!("(@{bounded})"))
}

/// Resolves the best known `@username` handle for `user` from already-loaded state.
pub fn author_username<'a>(state: &'a State, user: &'a User) -> &'a str {
	cached_profile_for(state, None, user.id)
		.map(|profile| profile.username.as_str())
		.filter(|name| !name.is_empty())
		.or_else(|| {
			state
				.friend_username(user.id)
				.filter(|name| !name.is_empty())
		})
		.unwrap_or(&user.name)
}

/// Classifies a member's server staff tier (`Owner` > `Admin` > `Mod` > `None`) from guild
/// owner ID and role permission bits.
pub fn staff_tier(
	user: Id,
	guild_owner: Option<Id>,
	member_roles: &[Id],
	guild_roles: &[perms::Role],
) -> Option<StaffTier> {
	if user.0 == 0 {
		return None;
	}
	if guild_owner == Some(user) {
		return Some(StaffTier::Owner);
	}
	if member_roles.is_empty() || guild_roles.is_empty() {
		return None;
	}
	let mut bits = 0u128;
	for role in guild_roles.iter().take(perms::MAX_ROLES) {
		if member_roles
			.iter()
			.take(perms::MAX_MEMBER_ROLES)
			.any(|&assigned| assigned == role.id)
		{
			bits |= role.bits;
		}
	}
	if bits & perms::ADMINISTRATOR != 0 {
		Some(StaffTier::Admin)
	} else if bits & MOD_PERMISSION_MASK != 0 {
		Some(StaffTier::Mod)
	} else {
		None
	}
}

/// Looks up the active role IDs for `user` in `guild`, preferring live state over `fallback_roles`.
fn member_role_ids_for<'a>(
	state: &'a State,
	guild: Id,
	channel: Option<Id>,
	user: Id,
	fallback_roles: &'a [Id],
) -> &'a [Id] {
	if state.user.as_ref().is_some_and(|own| own.id == user)
		&& let Some(roles) = state
			.permissions
			.guilds
			.get(&guild)
			.and_then(|meta| meta.member.as_ref())
			.map(|member| member.roles.as_slice())
	{
		return roles;
	}
	if let Some(member) = state
		.members
		.as_ref()
		.filter(|list| list.guild == Some(guild))
		.and_then(|list| {
			list.slots
				.iter()
				.flatten()
				.filter_map(|slot| match slot {
					MemberSlot::Person(m) => Some(m),
					_ => None,
				})
				.find(|m| m.user.id == user)
		}) && !member.roles.is_empty()
	{
		return member.roles.as_slice();
	}
	if !fallback_roles.is_empty() {
		return fallback_roles;
	}
	if let Some(roles) = cached_profile_for(state, Some(guild), user)
		.and_then(|profile| profile.guild.as_ref())
		.filter(|gp| gp.guild == guild && !gp.roles.is_empty())
		.map(|gp| gp.roles.as_slice())
	{
		return roles;
	}
	if let Some(channel_id) = channel
		&& let Some(msg) = state.timeline.iter().rev().find(|message| {
			message.channel == channel_id
				&& message.author.id == user
				&& !message.author.webhook
				&& !message.author_roles.is_empty()
		}) {
		return msg.author_roles.as_slice();
	}
	fallback_roles
}

/// Computes the staff tier for `user` in `guild` from loaded permissions and member roles.
pub fn member_staff_tier(
	state: &State,
	guild: Id,
	channel: Option<Id>,
	user: Id,
	fallback_roles: &[Id],
) -> Option<StaffTier> {
	let guild_meta = state.permissions.guilds.get(&guild)?;
	if guild_meta.owner == Some(user) {
		return Some(StaffTier::Owner);
	}
	let guild_roles = guild_meta.roles.as_deref().unwrap_or(&[]);
	let roles = member_role_ids_for(state, guild, channel, user, fallback_roles);
	staff_tier(user, guild_meta.owner, roles, guild_roles)
}

/// Measures the horizontal footprint of [`staff_badge`] so callers can reserve truncation room.
pub fn staff_badge_width(ui: &Ui, tier: Option<StaffTier>) -> f32 {
	let Some(tier) = tier else {
		return 0.0;
	};
	let font = egui::FontId::new(9.5, design::semibold_family(ui.ctx()));
	let galley = ui
		.painter()
		.layout_no_wrap(tier.label().to_owned(), font, Color32::WHITE);
	galley.size().x + 10.0
}

/// Paints a crisp `OWNER` / `ADMIN` / `MOD` pill badge beside an author or member name.
pub fn staff_badge(ui: &mut Ui, tier: StaffTier) -> egui::Response {
	let colors = design::palette(ui);
	let accent = tier.accent_color(&colors);
	egui::Frame::new()
		.fill(accent.gamma_multiply(0.18))
		.stroke(egui::Stroke::new(1.0, accent.gamma_multiply(0.5)))
		.corner_radius(3)
		.inner_margin(egui::Margin::symmetric(4, 1))
		.show(ui, |ui| {
			ui.add(
				egui::Label::new(design::semibold(ui, tier.label(), 9.5).color(accent))
					.selectable(false),
			);
		})
		.response
		.on_hover_text(tier.tooltip())
}

/// Returns whether `user` is the recorded owner of `guild`.
pub fn is_guild_owner(state: &State, guild: Option<Id>, user: Id) -> bool {
	guild
		.and_then(|guild_id| state.permissions.guilds.get(&guild_id))
		.and_then(|meta| meta.owner)
		== Some(user)
}

/// Returns whether the server owner crown should be forced visible for `user` in `guild`.
pub fn show_owner_crown(ctx: &egui::Context, state: &State, guild: Option<Id>, user: Id) -> bool {
	crate::power_modules::enabled(ctx, PowerModuleId::ForceOwnerCrown)
		&& is_guild_owner(state, guild, user)
}

fn inline_icon_with_hover(
	ui: &mut Ui,
	icon: icons::Icon,
	size: f32,
	color: Color32,
	tooltip: impl Into<egui::WidgetText>,
) -> egui::Response {
	let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(size), egui::Sense::hover());
	icons::paint(ui.painter(), icon, rect, color);
	response.on_hover_text(tooltip)
}

/// Paints the gold server-owner crown icon with an accessible hover tooltip.
pub fn owner_crown(ui: &mut Ui) -> egui::Response {
	let colors = design::palette(ui);
	inline_icon_with_hover(ui, icons::Icon::Crown, 13.0, colors.warning, "Server Owner")
}

/// Resolves the member's highest colored guild role RGB (`0xRRGGBB`) from loaded state.
pub fn user_role_color_rgb(
	state: &State,
	guild: Option<Id>,
	channel: Option<Id>,
	user: Id,
) -> Option<u32> {
	let guild = guild?;
	let guild_roles = state.guild_roles(guild)?;
	let member_roles = member_role_ids_for(state, guild, channel, user, &[]);
	if member_roles.is_empty() || member_roles.len() > perms::MAX_MEMBER_ROLES {
		return None;
	}
	guild_roles
		.iter()
		.take(perms::MAX_ROLES)
		.filter(|role| role.id != guild && role.color != 0 && member_roles.contains(&role.id))
		.max_by(|a, b| a.cmp_hierarchy(b))
		.map(|role| role.color)
}

/// Width reserved for [`platform_indicators`] inside compact rows.
pub fn platform_indicators_width(clients: ClientPlatforms) -> f32 {
	let count = usize::from(clients.desktop)
		+ usize::from(clients.web)
		+ usize::from(clients.mobile)
		+ usize::from(clients.vr);
	if count == 0 {
		0.0
	} else {
		count as f32 * 13.0 + (count.saturating_sub(1)) as f32 * 3.0
	}
}

/// Renders compact Desktop / Web / Mobile (and VR) client platform badges tinted by presence.
pub fn platform_indicators(ui: &mut Ui, clients: ClientPlatforms, status: Option<&str>) {
	if !clients.any() {
		return;
	}
	let colors = design::palette(ui);
	let tint = profiles::presence_color(&colors, status.unwrap_or("online"));
	let status_word = status.map_or_else(|| "Active".to_owned(), profiles::presence_label);
	ui.horizontal(|ui| {
		ui.spacing_mut().item_spacing.x = 3.0;
		if clients.desktop {
			inline_icon_with_hover(
				ui,
				icons::Icon::Television,
				12.5,
				tint,
				format!("{status_word} on Desktop"),
			);
		}
		if clients.web {
			inline_icon_with_hover(
				ui,
				icons::Icon::Globe,
				12.5,
				tint,
				format!("{status_word} on Web"),
			);
		}
		if clients.mobile {
			inline_icon_with_hover(
				ui,
				icons::Icon::DeviceMobile,
				12.5,
				tint,
				format!("{status_word} on Mobile"),
			);
		}
		if clients.vr {
			inline_icon_with_hover(
				ui,
				icons::Icon::GameController,
				12.5,
				tint,
				format!("{status_word} on VR"),
			);
		}
	});
}

/// Formats remaining member timeout duration cleanly, returning `None` for expired timestamps.
pub fn format_timeout_remaining(timeout_until_secs: i64, now_secs: i64) -> Option<String> {
	let remaining = timeout_until_secs.checked_sub(now_secs)?;
	if remaining <= 0 {
		return None;
	}
	let secs = remaining as u64;
	if secs < 60 {
		Some(format!("{secs}s left"))
	} else if secs < 3600 {
		Some(format!("{}m left", secs / 60))
	} else if secs < 86_400 {
		let hours = secs / 3600;
		let mins = (secs % 3600) / 60;
		if mins > 0 {
			Some(format!("{hours}h {mins}m left"))
		} else {
			Some(format!("{hours}h left"))
		}
	} else {
		let days = secs / 86_400;
		let hours = (secs % 86_400) / 3600;
		if hours > 0 {
			Some(format!("{days}d {hours}h left"))
		} else {
			Some(format!("{days}d left"))
		}
	}
}

/// Returns the formatted remaining timeout string for `user` in `guild`, if currently timed out.
pub fn member_timeout_remaining(
	state: &State,
	guild: Option<Id>,
	user: Id,
	now_secs: i64,
) -> Option<String> {
	let guild = guild?;
	let until_secs = state
		.server_admin
		.members
		.as_ref()
		.filter(|_| state.server_admin.guild == Some(guild))
		.and_then(|members| members.items.iter().find(|row| row.user.id == user))
		.and_then(|row| row.timeout_until)
		.and_then(|ms| i64::try_from(ms / 1_000).ok())
		.or_else(|| {
			state
				.user
				.as_ref()
				.filter(|own| own.id == user)
				.and_then(|_| state.permissions.guilds.get(&guild))
				.and_then(|meta| meta.member.as_ref())
				.and_then(|member| member.timeout_until)
		})?;
	format_timeout_remaining(until_secs, now_secs)
}

/// Current UTC Unix timestamp in seconds for timeout countdowns.
pub fn now_unix_secs() -> i64 {
	time::OffsetDateTime::now_utc().unix_timestamp()
}

/// Paints a compact `"Timed out · <remaining>"` pill badge.
pub fn timeout_pill(ui: &mut Ui, remaining: &str) -> egui::Response {
	let colors = design::palette(ui);
	let tint = colors.warning;
	let text = format!("Timed out · {remaining}");
	let response = egui::Frame::new()
		.fill(tint.gamma_multiply(0.16))
		.stroke(egui::Stroke::new(1.0, tint.gamma_multiply(0.45)))
		.corner_radius(4)
		.inner_margin(egui::Margin::symmetric(5, 1))
		.show(ui, |ui| {
			ui.add(
				egui::Label::new(design::semibold(ui, &text, 10.0).color(tint)).selectable(false),
			);
		})
		.response;
	design::LazyHover::on_hover_text_with(response, || {
		format!("Communication disabled ({remaining})")
	})
}

/// Returns a cached/loaded [`model::UserProfile`] for `user` without issuing network requests.
fn cached_profile_for(state: &State, guild: Option<Id>, user: Id) -> Option<&model::UserProfile> {
	state
		.profile
		.as_ref()
		.filter(|view| view.user == user && (view.guild == guild || view.guild.is_none()))
		.and_then(|view| view.data.as_ref())
		.or_else(|| state.known_profile(user))
		.or_else(|| {
			state
				.user
				.as_ref()
				.filter(|own| own.id == user)
				.and(state.own_profile.data.as_ref())
		})
}

/// Returns cached non-empty pronouns for `user` (preferring guild-specific pronouns when loaded).
pub fn cached_pronouns(state: &State, guild: Option<Id>, user: Id) -> Option<String> {
	let profile = cached_profile_for(state, guild, user)?;
	let raw = profile
		.guild
		.as_ref()
		.filter(|gp| Some(gp.guild) == guild)
		.map(|gp| gp.pronouns.as_str())
		.filter(|p| !p.trim().is_empty())
		.unwrap_or(profile.pronouns.as_str())
		.trim();
	if raw.is_empty() {
		return None;
	}
	let cleaned: String = raw
		.chars()
		.filter(|c| !c.is_control())
		.take(MAX_DISPLAY_PRONOUNS_CHARS)
		.collect();
	(!cleaned.is_empty()).then_some(cleaned)
}

/// Paints a subtle 3-dot typing indicator inside `rect` for a sidebar channel row.
pub fn paint_channel_typing_dots(ui: &mut Ui, rect: egui::Rect, color: Color32) {
	paint_channel_typing_dots_until(ui, rect, color, None);
}

/// Paints a subtle 3-dot typing indicator inside `rect`, sleeping until `expiry` when static
/// and pausing completely when unfocused, minimized, or occluded.
pub fn paint_channel_typing_dots_until(
	ui: &mut Ui,
	rect: egui::Rect,
	color: Color32,
	expiry: Option<std::time::Duration>,
) {
	if !ui.is_rect_visible(rect) {
		return;
	}
	let active = design::viewport_active(ui.ctx());
	let animate = active
		&& !crate::power_modules::tweak_on(
			ui.ctx(),
			extensions::InterfaceTweak::StaticTypingIndicator,
		) && !crate::power_modules::reduced_motion(ui.ctx());
	let time = ui.input(|input| input.time);
	let radius = 2.0;
	let step = 5.5;
	let center_y = rect.center().y;
	let start_x = rect.center().x - step;
	let painter = ui.painter();
	for index in 0..3 {
		let phase = (time / 1.2 - f64::from(index) * 0.22).rem_euclid(1.0);
		let pulse = if animate {
			(0.5 - 0.5 * (phase * std::f64::consts::TAU).cos()) as f32
		} else {
			0.65
		};
		painter.circle_filled(
			egui::pos2(start_x + index as f32 * step, center_y),
			radius - 0.35 + pulse * 0.45,
			color.gamma_multiply(0.35 + 0.65 * pulse),
		);
	}
	if animate {
		ui.ctx()
			.request_repaint_after(std::time::Duration::from_millis(80));
	} else if active {
		ui.ctx()
			.request_repaint_after(expiry.unwrap_or(std::time::Duration::from_secs(10)));
	}
}

/// Computes online, total, and in-voice counts for the active member list pane.
pub fn member_count_summary(state: &State, list: &MemberList) -> MemberCountSummary {
	let (online, total) = if !list.groups.is_empty() {
		let mut online = 0u64;
		let mut total = 0u64;
		for (group_id, count) in &list.groups {
			total = total.saturating_add(*count);
			if group_id != "offline" {
				online = online.saturating_add(*count);
			}
		}
		(online, total)
	} else {
		let mut online = 0u64;
		let mut loaded_people = 0u64;
		for slot in list.slots.iter().flatten() {
			if let MemberSlot::Person(member) = slot {
				loaded_people += 1;
				let (status, _, _, _) = profiles::member_presence(state, member, list.guild);
				if status.is_some_and(|s| matches!(s, "online" | "idle" | "dnd")) {
					online += 1;
				}
			}
		}
		let total = list.total.max(loaded_people);
		(online.min(total), total)
	};

	let in_voice = if !state.gateway_connected {
		0
	} else if let Some(guild_id) = list.guild {
		let users: BTreeSet<Id> = state
			.voice
			.roster
			.iter()
			.filter(|entry| entry.guild == guild_id && state.can_view(entry.channel))
			.map(|entry| entry.participant.user)
			.collect();
		users.len()
	} else {
		let mut users = BTreeSet::new();
		for (ch, participants) in state.voice.dm_call_participants() {
			if ch == list.channel {
				users.extend(participants.iter().map(|p| p.user));
			}
		}
		if let Some(call) = &state.voice.active
			&& call.channel == list.channel
		{
			users.extend(call.participants.iter().map(|p| p.user));
		}
		users.len()
	};

	MemberCountSummary {
		online,
		total,
		in_voice,
	}
}

/// Formats the compact [`PowerModuleId::FullMemberCount`] header text.
pub fn format_member_count(summary: MemberCountSummary) -> String {
	if summary.in_voice > 0 {
		format!(
			"Members: {} online / {} total · {} in voice",
			summary.online, summary.total, summary.in_voice
		)
	} else {
		format!(
			"Members: {} online / {} total",
			summary.online, summary.total
		)
	}
}

/// Renders the compact [`PowerModuleId::FullMemberCount`] summary banner above the member list.
pub fn member_count_header(ui: &mut Ui, state: &State, list: &MemberList) {
	let colors = design::palette(ui);
	let text = format_member_count(member_count_summary(state, list));
	egui::Frame::new()
		.fill(colors.raised)
		.stroke(egui::Stroke::new(1.0, colors.border))
		.corner_radius(6)
		.inner_margin(egui::Margin::symmetric(8, 5))
		.outer_margin(egui::Margin {
			left: 8,
			right: 8,
			top: 6,
			bottom: 2,
		})
		.show(ui, |ui| {
			ui.set_width(ui.available_width());
			ui.add(
				egui::Label::new(RichText::new(&text).size(11.5).color(colors.muted))
					.truncate()
					.selectable(false),
			)
			.on_hover_text(&text);
		});
}

#[cfg(test)]
mod tests {
	use super::*;
	use model::permissions::Role;

	fn role(id: u64, bits: u128) -> Role {
		Role {
			id: Id(id),
			bits,
			name: format!("Role {id}"),
			color: 0,
			secondary_color: None,
			tertiary_color: None,
			position: 1,
			hoist: false,
			managed: false,
		}
	}

	#[test]
	fn irc_color_is_deterministic_distinct_and_wcag_legible_on_dark_and_light() {
		let dark_surface = design::control_colors(true, design::Variant::Standard).chat;
		let light_surface = design::control_colors(false, design::Variant::Standard).chat;

		let ids = [1u64, 2, 42, 123_456_789, 987_654_321_012_345, u64::MAX - 1];
		let mut dark_colors = BTreeSet::new();
		let mut light_colors = BTreeSet::new();
		for &id in &ids {
			let d1 = irc_color_for(id, true);
			let d2 = irc_color_for(id, true);
			assert_eq!(d1, d2, "irc_color_for must be deterministic in dark mode");
			assert!(
				design::contrast(d1, dark_surface) >= 4.5,
				"dark IRC color for {id} failed WCAG AA contrast: {:.2}",
				design::contrast(d1, dark_surface)
			);
			dark_colors.insert((d1.r(), d1.g(), d1.b()));

			let l1 = irc_color_for(id, false);
			let l2 = irc_color_for(id, false);
			assert_eq!(l1, l2, "irc_color_for must be deterministic in light mode");
			assert!(
				design::contrast(l1, light_surface) >= 4.5,
				"light IRC color for {id} failed WCAG AA contrast: {:.2}",
				design::contrast(l1, light_surface)
			);
			light_colors.insert((l1.r(), l1.g(), l1.b()));
		}
		assert!(
			dark_colors.len() >= ids.len() - 1,
			"distinct user IDs should map to distinct dark IRC colors"
		);
		assert!(
			light_colors.len() >= ids.len() - 1,
			"distinct user IDs should map to distinct light IRC colors"
		);
	}

	#[test]
	fn staff_tier_classifies_owner_admin_mod_and_none() {
		let roles = vec![
			role(10, perms::ADMINISTRATOR),
			role(20, perms::KICK_MEMBERS),
			role(21, perms::BAN_MEMBERS),
			role(22, perms::MANAGE_MESSAGES),
			role(23, perms::MANAGE_GUILD),
			role(30, perms::SEND_MESSAGES | perms::VIEW_CHANNEL),
		];
		// Owner outranks Admin and Mod even without roles.
		assert_eq!(
			staff_tier(Id(1), Some(Id(1)), &[], &roles),
			Some(StaffTier::Owner)
		);
		assert_eq!(
			staff_tier(Id(1), Some(Id(1)), &[Id(10), Id(20)], &roles),
			Some(StaffTier::Owner)
		);
		// Admin outranks Mod.
		assert_eq!(
			staff_tier(Id(2), Some(Id(1)), &[Id(20), Id(10)], &roles),
			Some(StaffTier::Admin)
		);
		// Each moderation bit classifies as Mod.
		for mod_role in [Id(20), Id(21), Id(22), Id(23)] {
			assert_eq!(
				staff_tier(Id(3), Some(Id(1)), &[mod_role], &roles),
				Some(StaffTier::Mod)
			);
		}
		// Ordinary member and invalid user ID yield None.
		assert_eq!(staff_tier(Id(4), Some(Id(1)), &[Id(30)], &roles), None);
		assert_eq!(staff_tier(Id(0), Some(Id(0)), &[Id(10)], &roles), None);
	}

	#[test]
	fn format_timeout_remaining_handles_units_and_expired_timestamps() {
		assert_eq!(format_timeout_remaining(1_000, 1_000), None);
		assert_eq!(format_timeout_remaining(900, 1_000), None);
		assert_eq!(
			format_timeout_remaining(1_045, 1_000).as_deref(),
			Some("45s left")
		);
		assert_eq!(
			format_timeout_remaining(1_000 + 5 * 60, 1_000).as_deref(),
			Some("5m left")
		);
		assert_eq!(
			format_timeout_remaining(1_000 + 2 * 3600, 1_000).as_deref(),
			Some("2h left")
		);
		assert_eq!(
			format_timeout_remaining(1_000 + 2 * 3600 + 15 * 60, 1_000).as_deref(),
			Some("2h 15m left")
		);
		assert_eq!(
			format_timeout_remaining(1_000 + 86_400, 1_000).as_deref(),
			Some("1d left")
		);
		assert_eq!(
			format_timeout_remaining(1_000 + 2 * 86_400 + 3 * 3600, 1_000).as_deref(),
			Some("2d 3h left")
		);
	}

	#[test]
	fn show_me_your_name_suffix_omits_redundant_matches_case_insensitively() {
		assert_eq!(show_me_your_name_suffix("Alice", "alice"), None);
		assert_eq!(show_me_your_name_suffix("  ALICE  ", "alice"), None);
		assert_eq!(show_me_your_name_suffix("Alice", "@alice"), None);
		assert_eq!(show_me_your_name_suffix("Alice", ""), None);
		assert_eq!(
			show_me_your_name_suffix("Captain Alice", "alice_dev").as_deref(),
			Some("(@alice_dev)")
		);
		assert_eq!(show_me_your_name_suffix("Élodie", "élodie"), None);
	}
}
