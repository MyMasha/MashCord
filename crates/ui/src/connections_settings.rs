//! Linked third-party accounts (Connections) settings page backed by `/users/@me/connections`.
use crate::{MessagingUi, design, i18n::translate as tr, icons};
use client_core::{Command, State};
use egui::RichText;
use model::user_settings::{ConnectionEdit, UserConnection};

#[derive(Default)]
pub(super) struct ConnectionsUi {
	pub requested: bool,
	generation: u64,
	/// Pending unlink confirmation: `(kind, id, display_name)`.
	confirm_unlink: Option<(String, String, String)>,
}

fn platform_icon(kind: &str) -> icons::Icon {
	match kind {
		"spotify" => icons::Icon::Spotify,
		"github" => icons::Icon::GitHub,
		"twitch" => icons::Icon::Twitch,
		"steam" => icons::Icon::Steam,
		"youtube" => icons::Icon::YouTube,
		"twitter" | "x" => icons::Icon::XLogo,
		"reddit" => icons::Icon::Reddit,
		"facebook" => icons::Icon::Facebook,
		"instagram" => icons::Icon::Instagram,
		"tiktok" => icons::Icon::TikTok,
		"paypal" => icons::Icon::PayPal,
		"amazon" => icons::Icon::Amazon,
		"bluesky" => icons::Icon::Bluesky,
		"mastodon" => icons::Icon::Mastodon,
		"skype" => icons::Icon::Skype,
		"playstation" => icons::Icon::PlayStation,
		"battlenet" => icons::Icon::BattleNet,
		"epicgames" => icons::Icon::EpicGames,
		"leagueoflegends" => icons::Icon::LeagueOfLegends,
		"riotgames" => icons::Icon::RiotGames,
		"bungie" => icons::Icon::Bungie,
		"roblox" => icons::Icon::Roblox,
		"crunchyroll" => icons::Icon::Crunchyroll,
		"ebay" => icons::Icon::Ebay,
		"xbox" => icons::Icon::GameController,
		_ => icons::Icon::Globe,
	}
}

fn platform_label(kind: &str) -> String {
	match kind {
		"spotify" => "Spotify".into(),
		"github" => "GitHub".into(),
		"twitch" => "Twitch".into(),
		"steam" => "Steam".into(),
		"youtube" => "YouTube".into(),
		"twitter" | "x" => "X".into(),
		"reddit" => "Reddit".into(),
		"facebook" => "Facebook".into(),
		"instagram" => "Instagram".into(),
		"tiktok" => "TikTok".into(),
		"paypal" => "PayPal".into(),
		"amazon" => "Amazon".into(),
		"bluesky" => "Bluesky".into(),
		"mastodon" => "Mastodon".into(),
		"skype" => "Skype".into(),
		"playstation" => "PlayStation".into(),
		"battlenet" => "Battle.net".into(),
		"epicgames" => "Epic Games".into(),
		"leagueoflegends" => "League of Legends".into(),
		"riotgames" => "Riot Games".into(),
		"bungie" => "Bungie".into(),
		"roblox" => "Roblox".into(),
		"crunchyroll" => "Crunchyroll".into(),
		"ebay" => "eBay".into(),
		"xbox" => "Xbox".into(),
		"domain" => "Domain".into(),
		other => {
			let mut chars = other.chars();
			match chars.next() {
				Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
				None => "Account".into(),
			}
		}
	}
}

impl MessagingUi {
	pub(super) fn connections_settings(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let page = &mut self.settings.connections;
		if page.generation != state.generation {
			*page = ConnectionsUi {
				generation: state.generation,
				..Default::default()
			};
		}
		let conn_state = &state.user_settings.connections;
		if conn_state.items.is_none()
			&& !conn_state.loading
			&& !conn_state.saving
			&& conn_state.error.is_none()
			&& !page.requested
		{
			page.requested = true;
			if let Some(cmd) = state.load_connections() {
				commands.push(cmd);
			}
		}

		let colors = design::palette(ui);
		let loading = state.user_settings.connections.loading;
		let saving = state.user_settings.connections.saving;
		let busy = loading || saving;
		let count = state
			.user_settings
			.connections
			.items
			.as_ref()
			.map_or(0, Vec::len);

		let mut refresh = false;
		ui.horizontal(|ui| {
			if state.user_settings.connections.items.is_some() {
				ui.label(
					design::semibold(
						ui,
						crate::i18n::translate_count("connections-heading-count", count, &[]),
						14.0,
					)
					.color(colors.text_strong),
				);
			}
			if saving {
				ui.label(
					RichText::new(tr("connections-saving"))
						.size(12.5)
						.color(colors.muted),
				);
			}
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				ui.add_enabled_ui(!busy, |ui| {
					if design::button(ui, &tr("connections-refresh"), design::ButtonKind::Outline)
						.clicked()
					{
						refresh = true;
					}
				});
			});
		});

		if let Some(error) = state.user_settings.connections.error {
			design::notice(ui, design::Level::Error, error);
			if !busy && design::text_action(ui, &tr("connections-retry")).clicked() {
				refresh = true;
			}
		}

		if refresh {
			self.settings.connections.requested = true;
			self.settings.connections.confirm_unlink = None;
			if let Some(cmd) = state.load_connections() {
				commands.push(cmd);
			}
			return;
		}

		let Some(items) = state.user_settings.connections.items.clone() else {
			if loading {
				ui.label(
					RichText::new(tr("connections-loading"))
						.size(13.0)
						.color(colors.muted),
				);
			}
			return;
		};

		if items.is_empty() {
			design::empty_state(
				ui,
				icons::Icon::Link,
				&tr("connections-empty-title"),
				&tr("connections-empty-detail"),
			);
			return;
		}

		let mask_personal =
			self.streamer_mode_active() && self.streamer_mode.streamer_hide_personal;
		let mut pending_update: Option<(String, String, ConnectionEdit)> = None;
		let mut pending_delete: Option<(String, String)> = None;

		for conn in &items {
			ui.push_id(("connection-card", &conn.kind, &conn.id), |ui| {
				self.connection_card(
					ui,
					conn,
					busy,
					mask_personal,
					&mut pending_update,
					&mut pending_delete,
				);
			});
		}

		if let Some((kind, id, edit)) = pending_update
			&& let Some(cmd) = state.update_connection(kind, id, edit)
		{
			commands.push(cmd);
		} else if let Some((kind, id)) = pending_delete {
			self.settings.connections.confirm_unlink = None;
			if let Some(cmd) = state.delete_connection(kind, id) {
				commands.push(cmd);
			}
		}
	}

	fn connection_card(
		&mut self,
		ui: &mut egui::Ui,
		conn: &UserConnection,
		busy: bool,
		mask_personal: bool,
		pending_update: &mut Option<(String, String, ConnectionEdit)>,
		pending_delete: &mut Option<(String, String)>,
	) {
		let colors = design::palette(ui);
		let shown_name = if mask_personal {
			crate::privacy_tools::mask_sensitive_hint(&conn.name)
		} else {
			conn.name.as_str()
		};
		let confirming = self
			.settings
			.connections
			.confirm_unlink
			.as_ref()
			.is_some_and(|(k, id, _)| k == &conn.kind && id == &conn.id);

		design::card(ui, |ui| {
			ui.horizontal(|ui| {
				ui.spacing_mut().item_spacing.x = 10.0;
				let (icon_rect, _) =
					ui.allocate_exact_size(egui::Vec2::splat(36.0), egui::Sense::hover());
				ui.painter().rect_filled(icon_rect, 8, colors.base);
				icons::paint(
					ui.painter(),
					platform_icon(&conn.kind),
					icon_rect.shrink(8.0),
					colors.text_strong,
				);
				ui.vertical(|ui| {
					ui.spacing_mut().item_spacing.y = 2.0;
					ui.horizontal(|ui| {
						ui.spacing_mut().item_spacing.x = 6.0;
						ui.label(design::semibold(ui, shown_name, 15.0).color(colors.text_strong));
						if conn.verified {
							let (v_rect, v_resp) = ui
								.allocate_exact_size(egui::Vec2::splat(16.0), egui::Sense::hover());
							icons::paint(
								ui.painter(),
								icons::Icon::Verified,
								v_rect,
								colors.positive,
							);
							v_resp.on_hover_text(tr("connections-verified"));
						}
					});
					egui::Frame::new()
						.fill(colors.base)
						.stroke(egui::Stroke::new(1.0, colors.border))
						.corner_radius(6)
						.inner_margin(egui::Margin::symmetric(6, 1))
						.show(ui, |ui| {
							ui.label(
								RichText::new(platform_label(&conn.kind))
									.size(11.0)
									.color(colors.muted),
							);
						});
				});
				ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
					ui.add_enabled_ui(!busy, |ui| {
						if !confirming
							&& design::button(
								ui,
								&tr("connections-unlink"),
								design::ButtonKind::Outline,
							)
							.clicked()
						{
							self.settings.connections.confirm_unlink =
								Some((conn.kind.clone(), conn.id.clone(), shown_name.to_owned()));
						}
					});
				});
			});

			if confirming {
				ui.add_space(6.0);
				egui::Frame::new()
					.fill(colors.base)
					.stroke(egui::Stroke::new(1.0, colors.danger.gamma_multiply(0.5)))
					.corner_radius(8)
					.inner_margin(egui::Margin::symmetric(12, 8))
					.show(ui, |ui| {
						ui.horizontal(|ui| {
							let label = crate::i18n::translate_args(
								"connections-unlink-confirm",
								&[("name", shown_name)],
							);
							ui.label(design::medium(ui, label, 13.0).color(colors.text_strong));
							ui.with_layout(
								egui::Layout::right_to_left(egui::Align::Center),
								|ui| {
									ui.add_enabled_ui(!busy, |ui| {
										if design::button(
											ui,
											&tr("connections-unlink-confirm-action"),
											design::ButtonKind::Danger,
										)
										.clicked()
										{
											*pending_delete =
												Some((conn.kind.clone(), conn.id.clone()));
										}
										if design::button(
											ui,
											&tr("connections-cancel"),
											design::ButtonKind::Neutral,
										)
										.clicked()
										{
											self.settings.connections.confirm_unlink = None;
										}
									});
								},
							);
						});
					});
			}

			design::card_divider(ui);
			ui.add_enabled_ui(!busy, |ui| {
				let mut display_profile = conn.visibility == 1;
				if design::switch(
					ui,
					"connections-display-on-profile",
					Some("connections-display-on-profile-description"),
					&mut display_profile,
				)
				.changed()
				{
					*pending_update = Some((
						conn.kind.clone(),
						conn.id.clone(),
						ConnectionEdit {
							visibility: Some(u8::from(display_profile)),
							..Default::default()
						},
					));
				}
				design::card_divider(ui);
				let mut show_activity = conn.show_activity;
				if design::switch(
					ui,
					"connections-display-activity",
					Some("connections-display-activity-description"),
					&mut show_activity,
				)
				.changed()
				{
					*pending_update = Some((
						conn.kind.clone(),
						conn.id.clone(),
						ConnectionEdit {
							show_activity: Some(show_activity),
							..Default::default()
						},
					));
				}
				design::card_divider(ui);
				let mut friend_sync = conn.friend_sync;
				if design::switch(
					ui,
					"connections-friend-sync",
					Some("connections-friend-sync-description"),
					&mut friend_sync,
				)
				.changed()
				{
					*pending_update = Some((
						conn.kind.clone(),
						conn.id.clone(),
						ConnectionEdit {
							friend_sync: Some(friend_sync),
							..Default::default()
						},
					));
				}
				design::card_divider(ui);
				let mut metadata_vis = conn.metadata_visibility == 1;
				if design::switch(
					ui,
					"connections-metadata-visibility",
					Some("connections-metadata-visibility-description"),
					&mut metadata_vis,
				)
				.changed()
				{
					*pending_update = Some((
						conn.kind.clone(),
						conn.id.clone(),
						ConnectionEdit {
							metadata_visibility: Some(u8::from(metadata_vis)),
							..Default::default()
						},
					));
				}
			});
		});
	}
}
