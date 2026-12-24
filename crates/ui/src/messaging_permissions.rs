//! Account messaging preferences in the existing settings shell.
use crate::{MessagingUi, design};
use client_core::{Command, State};
use egui::RichText;
use model::{
	Id,
	messaging_permissions::{Change, MAX_GUILDS},
};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Tab {
	#[default]
	Spam,
	DirectMessages,
	FriendRequests,
	ConnectedGames,
	ContentFilters,
	ActivityPrivacy,
}
impl Tab {
	pub const ALL: [Self; 6] = [
		Self::Spam,
		Self::DirectMessages,
		Self::FriendRequests,
		Self::ConnectedGames,
		Self::ContentFilters,
		Self::ActivityPrivacy,
	];
	pub fn label(self) -> &'static str {
		match self {
			Self::Spam => "messaging-permissions-tab-spam",
			Self::DirectMessages => "messaging-permissions-tab-direct-messages",
			Self::FriendRequests => "messaging-permissions-tab-friend-requests",
			Self::ConnectedGames => "messaging-permissions-tab-connected-games",
			Self::ContentFilters => "messaging-permissions-tab-content-filters",
			Self::ActivityPrivacy => "messaging-permissions-tab-activity-privacy",
		}
	}
	fn heading(self) -> &'static str {
		match self {
			Self::Spam => "messaging-permissions-heading-spam",
			Self::DirectMessages => "messaging-permissions-heading-direct-messages",
			Self::FriendRequests => "messaging-permissions-heading-friend-requests",
			Self::ConnectedGames => "messaging-permissions-heading-connected-games",
			Self::ContentFilters => "messaging-permissions-heading-content-filters",
			Self::ActivityPrivacy => "messaging-permissions-heading-activity-privacy",
		}
	}
}
#[derive(Default)]
pub(super) struct Navigation {
	pub active: Tab,
	pub jump: Option<Tab>,
	pub requested: bool,
	generation: u64,
	guild: Option<Id>,
}
impl Navigation {
	pub fn scope_guild(&mut self, guild: Id) {
		self.guild = Some(guild);
		self.active = Tab::DirectMessages;
		self.jump = Some(Tab::DirectMessages);
	}
	fn heading(&mut self, ui: &mut egui::Ui, tab: Tab) {
		if tab != Tab::Spam {
			ui.add_space(12.0);
		}
		let heading = ui.label(design::eyebrow(
			ui,
			crate::i18n::translate_if_key(tab.heading()),
			design::palette(ui).muted,
		));
		if heading.rect.top() <= ui.clip_rect().top() + 28.0 {
			self.active = tab;
		}
		if self.jump == Some(tab) {
			ui.scroll_to_rect(heading.rect.expand(8.0), Some(egui::Align::Min));
			self.jump = None;
		}
	}
}
fn toggle(ui: &mut egui::Ui, label: &str, detail: Option<&str>, mut value: bool) -> Option<bool> {
	design::switch(ui, label, detail, &mut value)
		.changed()
		.then_some(value)
}
fn detail(ui: &mut egui::Ui, text: &str) {
	ui.label(
		RichText::new(crate::i18n::translate_if_key(text))
			.size(13.0)
			.color(design::palette(ui).muted),
	);
}
const SPAM_FILTERS: [(u32, &str, Option<&str>); 3] = [
	(3, "Filter all spam", None),
	(2, "Filter messages from non-friends", Some("Recommended")),
	(1, "Don't filter spam", None),
];
const ALLOW_DMS: &str = "Allow DMs from other server members";
const FILTER_REQUESTS: (&str, &str) = (
	"Filter messages from server members I may not know",
	"Move messages from people you may not know into Message Requests.",
);
const GUILD_PICKER_WIDTH: f32 = 260.0;

fn spam_heading(ui: &mut egui::Ui) {
	design::section(
		ui,
		&crate::i18n::translate(
			"messaging-permissions-messaging-permissions-settings-automatically-filter-suspected-spam-messages",
		),
		Some(&crate::i18n::translate(
			"messaging-permissions-messaging-permissions-settings-discord-can-filter-out-some-messages-that-contain-spam-these",
		)),
	);
}

/// Calm status label while messaging permissions load without grey skeleton cards.
fn pending_cards(ui: &mut egui::Ui, nav: &mut Navigation) {
	nav.heading(ui, Tab::Spam);
	design::card(ui, |ui| {
		spam_heading(ui);
		detail(
			ui,
			"messaging-permissions-messaging-permissions-settings-loading-your-preferences",
		);
	});
}
impl MessagingUi {
	pub(super) fn messaging_permissions_settings(
		&mut self,
		ui: &mut egui::Ui,
		state: &mut State,
		commands: &mut Vec<Command>,
	) {
		let nav = &mut self.settings.messaging_permissions;
		if nav.generation != state.generation {
			*nav = Navigation {
				generation: state.generation,
				..Default::default()
			};
		}
		if (state.messaging_permissions.snapshot.is_none() || state.messaging_permissions.stale)
			&& !state.messaging_permissions.pending
			&& state.messaging_permissions.error.is_none()
		{
			nav.requested = false;
		}
		if !nav.requested && !state.messaging_permissions.pending {
			if let Some(command) = state.request_messaging_permissions() {
				commands.push(command);
			}
			nav.requested = true;
		}
		if nav
			.guild
			.is_some_and(|id| !state.guilds.iter().any(|guild| guild.id == id))
		{
			nav.guild = None;
		}
		if ui.available_width() < 500.0 {
			ui.horizontal_wrapped(|ui| {
				for tab in Tab::ALL {
					if ui
						.selectable_label(
							nav.active == tab,
							crate::i18n::translate_if_key(tab.label()),
						)
						.clicked()
					{
						nav.jump = Some(tab);
					}
				}
			});
		}
		let busy = state.messaging_permissions.pending;
		if busy && state.messaging_permissions.snapshot.is_some() {
			detail(
				ui,
				"messaging-permissions-messaging-permissions-settings-saving",
			);
		}
		if let Some(error) = state.messaging_permissions.error {
			design::notice(ui, design::Level::Error, error.label());
			if !busy
				&& design::text_action(
					ui,
					&crate::i18n::translate(
						"messaging-permissions-messaging-permissions-settings-try-again",
					),
				)
				.clicked()
			{
				nav.requested = false;
			}
		}
		let Some(settings) = state.messaging_permissions.snapshot.as_ref() else {
			if busy {
				pending_cards(ui, nav);
			}
			return;
		};
		let mut change = None;
		ui.add_enabled_ui(!busy, |ui| {
			nav.heading(ui, Tab::Spam);
			design::card(ui, |ui| {
				spam_heading(ui);
				for (value, label, hint) in SPAM_FILTERS {
					let selected = settings.spam_filter == value || (settings.spam_filter == 0 && value == 2);
					if design::radio_row(ui, selected, label, hint).clicked() && !selected {
						change = Some(Change::SpamFilter(value));
					}
				}
				if settings.spam_filter > 3 {
					design::hint(ui, &crate::i18n::translate("messaging-permissions-messaging-permissions-settings-your-account-uses-a-custom-spam-filter-setting-select-an"));
				}
			});

			nav.heading(ui, Tab::DirectMessages);
			design::card(ui, |ui| {
				let label = nav
					.guild
					.and_then(|id| state.guild(id))
					.map_or_else(
						|| crate::i18n::translate("messaging-permissions-messaging-permissions-settings-all-servers"),
						|guild| guild.name.clone(),
					);
				let allow = settings.allow_dms(nav.guild);
				let filter = settings.filter_requests(nav.guild);
				let all = nav.guild.is_none();
				let mixed = all && state.guilds.iter().any(|guild| settings.allow_dms(Some(guild.id)) != allow || settings.filter_requests(Some(guild.id)) != filter);
				design::row(
					ui,
					"messaging-permissions-messaging-permissions-settings-server",
					Some(if mixed {
						"messaging-permissions-messaging-permissions-settings-some-servers-have-different-preferences-choose-a-server-to-review"
					} else if all {
						"messaging-permissions-messaging-permissions-settings-changes-apply-to-all-current-servers-and-set-the-default"
					} else {
						"messaging-permissions-messaging-permissions-settings-changes-apply-to-this-server-only"
					}),
					|ui| {
						crate::design::Select::from_id_salt("messaging-permissions-guild")
							.selected_text(label)
							.width(ui.available_width().min(GUILD_PICKER_WIDTH))
							.height(280.0)
							.show_ui(ui, |ui| {
								ui.selectable_value(
									&mut nav.guild,
									None,
									crate::i18n::translate("messaging-permissions-messaging-permissions-settings-all-servers"),
								);
								for guild in &state.guilds {
									ui.selectable_value(&mut nav.guild, Some(guild.id), &guild.name);
								}
							});
					},
				);
				design::card_divider(ui);
				ui.add_enabled_ui(!all || state.guilds.len() <= MAX_GUILDS, |ui| {
					if let Some(enabled) = toggle(ui, ALLOW_DMS, None, allow) {
						change = Some(match nav.guild {
							Some(id) => Change::AllowGuildDms(id, enabled),
							None => Change::AllowAllDms { guilds: state.guilds.iter().map(|guild| guild.id).collect(), enabled },
						});
					}
					design::card_divider(ui);
					if let Some(enabled) = toggle(ui, FILTER_REQUESTS.0, Some(FILTER_REQUESTS.1), filter) {
						change = Some(match nav.guild {
							Some(id) => Change::FilterGuildRequests(id, enabled),
							None => Change::FilterAllRequests { guilds: state.guilds.iter().map(|guild| guild.id).collect(), enabled },
						});
					}
				});
				if all && state.guilds.len() > MAX_GUILDS {
					design::hint(ui, &crate::i18n::translate("messaging-permissions-messaging-permissions-settings-there-are-too-many-servers-to-update-together-choose-an"));
				}
			});

			nav.heading(ui, Tab::FriendRequests);
			design::card(ui, |ui| {
				design::section(ui, &crate::i18n::translate("messaging-permissions-messaging-permissions-settings-allow-friend-requests-from"), Some(&crate::i18n::translate("messaging-permissions-messaging-permissions-settings-control-who-can-send-you-friend-requests-and-how-they")));
				for (label, bit, make, description) in [
					("Everyone", 8, Change::Everyone as fn(bool) -> Change, None),
					("Friends of friends", 2, Change::FriendsOfFriends, None),
					("Server members", 4, Change::ServerMembers, Some("Only from servers where you also allow Direct Messages.")),
				] {
					if let Some(value) = toggle(ui, label, description, settings.friend_source_flags & bit != 0) {
						change = Some(make(value));
					}
				}
				design::card_divider(ui);
				if let Some(value) = toggle(ui, "Show personalized messages", Some("Show personalized messages on incoming friend requests. If you accept, the message will still appear in your DMs."), settings.personalized_requests) {
					change = Some(Change::PersonalizedRequests(value));
				}
			});

			nav.heading(ui, Tab::ConnectedGames);
			design::card(ui, |ui| {
				design::hint(ui, &crate::i18n::translate("messaging-permissions-messaging-permissions-settings-settings-for-games-that-use-discord-to-power-their-social"));
				ui.add_space(4.0);
				if let Some(value) = toggle(ui, "Allow friends from games to send direct messages and invites", Some("Let friends from connected games send DMs and invite you to play, even when the game isn't open."), settings.game_friend_dms) {
					change = Some(Change::GameFriendDms(value));
				}
				design::card_divider(ui);
				design::section(ui, &crate::i18n::translate("messaging-permissions-messaging-permissions-settings-show-direct-messages-in-games"), Some(&crate::i18n::translate("messaging-permissions-messaging-permissions-settings-read-and-respond-to-dms-directly-from-in-game-chats")));
				for (value, label) in [(1, "Show all DMs"), (2, "Show only DMs from people who also play the game"), (3, "Don't show DMs")] {
					let selected = settings.game_dms == value || (settings.game_dms == 0 && value == 1);
					if design::radio_row(ui, selected, label, None).clicked() && !selected {
						change = Some(Change::GameDms(value));
					}
				}
				if settings.game_dms > 3 {
					design::hint(ui, &crate::i18n::translate("messaging-permissions-messaging-permissions-settings-your-account-uses-a-custom-in-game-dm-setting-select"));
				}
			});

			nav.heading(ui, Tab::ContentFilters);
			design::card(ui, |ui| {
				let filter_labels = [
					crate::i18n::translate("messaging-permissions-filter-show"),
					crate::i18n::translate("messaging-permissions-filter-blur"),
					crate::i18n::translate("messaging-permissions-filter-block"),
				];
				let filter_refs = [
					filter_labels[0].as_str(),
					filter_labels[1].as_str(),
					filter_labels[2].as_str(),
				];
				let filter_row = |ui: &mut egui::Ui,
				                  label: &str,
				                  current: u32,
				                  default_val: u32|
				 -> Option<u32> {
					let effective = if (1..=3).contains(&current) {
						current
					} else {
						default_val
					};
					let selected = (effective - 1) as usize;
					design::row(ui, label, None, |ui| {
						design::segmented(ui, &filter_refs, selected).map(|idx| (idx as u32) + 1)
					})
				};

				design::section(
					ui,
					&crate::i18n::translate("messaging-permissions-explicit-section"),
					Some(&crate::i18n::translate(
						"messaging-permissions-explicit-description",
					)),
				);
				if let Some(v) = filter_row(
					ui,
					"messaging-permissions-filter-friends",
					settings.explicit_content_friend_dm,
					1,
				) {
					change = Some(Change::ExplicitContentFriendDm(v));
				}
				design::card_divider(ui);
				if let Some(v) = filter_row(
					ui,
					"messaging-permissions-filter-non-friends",
					settings.explicit_content_non_friend_dm,
					2,
				) {
					change = Some(Change::ExplicitContentNonFriendDm(v));
				}
				design::card_divider(ui);
				if let Some(v) = filter_row(
					ui,
					"messaging-permissions-filter-servers",
					settings.explicit_content_guild,
					2,
				) {
					change = Some(Change::ExplicitContentGuild(v));
				}
				design::card_divider(ui);
				design::section(
					ui,
					&crate::i18n::translate("messaging-permissions-gore-section"),
					Some(&crate::i18n::translate(
						"messaging-permissions-gore-description",
					)),
				);
				if let Some(v) = filter_row(
					ui,
					"messaging-permissions-filter-friends",
					settings.gore_content_friend_dm,
					1,
				) {
					change = Some(Change::GoreContentFriendDm(v));
				}
				design::card_divider(ui);
				if let Some(v) = filter_row(
					ui,
					"messaging-permissions-filter-non-friends",
					settings.gore_content_non_friend_dm,
					2,
				) {
					change = Some(Change::GoreContentNonFriendDm(v));
				}
				design::card_divider(ui);
				if let Some(v) = filter_row(
					ui,
					"messaging-permissions-filter-servers",
					settings.gore_content_guild,
					2,
				) {
					change = Some(Change::GoreContentGuild(v));
				}
				design::card_divider(ui);
				if let Some(value) = toggle(
					ui,
					"messaging-permissions-nsfw-guilds",
					Some("messaging-permissions-nsfw-guilds-description"),
					settings.view_nsfw_guilds,
				) {
					change = Some(Change::ViewNsfwGuilds(value));
				}
				design::card_divider(ui);
				if let Some(value) = toggle(
					ui,
					"messaging-permissions-nsfw-commands",
					Some("messaging-permissions-nsfw-commands-description"),
					settings.view_nsfw_commands,
				) {
					change = Some(Change::ViewNsfwCommands(value));
				}
			});

			nav.heading(ui, Tab::ActivityPrivacy);
			design::card(ui, |ui| {
				if let Some(share_large) = toggle(
					ui,
					"messaging-permissions-activity-large-servers",
					Some("messaging-permissions-activity-large-servers-description"),
					settings.default_guilds_activity_restricted == 0,
				) {
					change = Some(Change::DefaultGuildsActivityRestricted(u32::from(
						!share_large,
					)));
				}
				design::card_divider(ui);
				if let Some(value) = toggle(
					ui,
					"messaging-permissions-activity-friends-join",
					Some("messaging-permissions-activity-friends-join-description"),
					settings.allow_activity_party_privacy_friends,
				) {
					change = Some(Change::AllowActivityPartyPrivacyFriends(value));
				}
				design::card_divider(ui);
				if let Some(value) = toggle(
					ui,
					"messaging-permissions-activity-voice-join",
					Some("messaging-permissions-activity-voice-join-description"),
					settings.allow_activity_party_privacy_voice_channel,
				) {
					change = Some(Change::AllowActivityPartyPrivacyVoiceChannel(value));
				}
				design::card_divider(ui);
				if let Some(value) = toggle(
					ui,
					"messaging-permissions-private-profile",
					Some("messaging-permissions-private-profile-description"),
					settings.private_profile,
				) {
					change = Some(Change::PrivateProfile(value));
				}
			});
		});
		if let Some(change) = change
			&& let Some(command) = state.update_messaging_permissions(change)
		{
			commands.push(command);
		}
	}
}
