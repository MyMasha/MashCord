//! Bounded extension work. No package IO or Wasm runs on the UI thread.
use std::{
	borrow::Cow,
	collections::{BTreeMap, VecDeque},
	fs::{self, File, OpenOptions},
	io::{Cursor, Read, Write},
	net::{IpAddr, Ipv4Addr},
	path::{Path, PathBuf},
	sync::{
		Arc, OnceLock,
		atomic::{AtomicU64, Ordering},
		mpsc::{self, Receiver},
	},
	time::Duration,
};

use extensions::{
	Capability, Catalog, CatalogEntry, ExtensionKind, Invocation, Manifest, Output, Package,
	Preview, Surface, Theme,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Generated from `extensions/` and pinned to a merged commit by the catalog workflow.
const CATALOG_URL: &str =
	"https://raw.githubusercontent.com/MyMasha/MashCord/main/extensions/catalog.json";
const MAX_PACKAGE: usize = 16 * 1024 * 1024;
const MAX_RECORD: usize = MAX_PACKAGE + 64 * 1024;
const MAX_CATALOG: usize = 1024 * 1024;
const MAX_COMMUNITY_INDEX: usize = 16 * 1024 * 1024;
const MAX_COMMUNITY_THEME: usize = 2 * 1024 * 1024;
const MAX_COMMUNITY_ENTRIES: usize = 16_384;
const MAX_STORAGE: usize = 1024 * 1024;
const MAX_PER_SCOPE: usize = 256;
#[cfg(test)]
const MAX_ACCOUNTS: usize = 64;
const MAX_QUEUE: usize = 64;

pub(crate) fn trim_extended_input(invocation: &mut Invocation, limit: usize) -> bool {
	for field in 0..=3 {
		if serde_json::to_vec(invocation).is_ok_and(|wire| wire.len() <= limit) {
			return true;
		}
		match field {
			0 => invocation.messaging_settings = None,
			1 => invocation.guild_folders = None,
			2 => invocation.queries = None,
			_ => return false,
		}
	}
	false
}

#[derive(Clone)]
pub enum InstallSource {
	Bundled {
		bytes: &'static [u8],
		sha256: String,
		manifest: Manifest,
	},
	Catalog(CatalogEntry),
	Local {
		path: PathBuf,
		sha256: String,
		manifest: Manifest,
	},
}

/// Summary counts stored in `extensions/community/index.json`.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct CommunityStats {
	pub themes: usize,
	pub plugins: usize,
	pub by_source: BTreeMap<String, usize>,
	pub by_support: BTreeMap<String, usize>,
}

/// Single entry from the disk-backed community ecosystem catalog.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct CommunityEntry {
	pub id: String,
	pub name: String,
	pub kind: String,
	pub source: String,
	pub support: String,
	pub native_module_key: Option<String>,
	pub wasm_package_id: Option<String>,
	pub theme_file: Option<String>,
	pub sha256: Option<String>,
	pub author: String,
	pub license: String,
	pub homepage: String,
	pub description: String,
	pub tags: Vec<String>,
	pub has_dark: bool,
	pub has_light: bool,
	pub extracted_vars_count: usize,
}

/// Parsed disk-backed community ecosystem index (`extensions/community/index.json`).
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default)]
pub struct CommunityIndex {
	pub schema_version: u32,
	pub generated_at: String,
	pub stats: CommunityStats,
	pub entries: Vec<CommunityEntry>,
}

/// Runtime state of the disk-backed community ecosystem catalog loader.
#[derive(Clone, Debug, Default)]
pub struct CommunityCatalogState {
	pub root_dir: Option<PathBuf>,
	#[allow(dead_code)]
	pub index: Option<CommunityIndex>,
	pub loading: bool,
	pub error: Option<String>,
}

pub enum Job {
	EditTheme {
		id: String,
		preview: bool,
	},
	SaveTheme {
		package: Box<Package>,
	},
	ExportTheme {
		package: Box<Package>,
		path: PathBuf,
	},
	SelectTheme {
		id: Option<String>,
	},
	Load {
		account: Option<String>,
	},
	RefreshCatalog,
	ReloadCommunity,
	ApplyCommunityTheme {
		theme_rel_path: String,
		display_name: String,
		expected_sha256: Option<String>,
	},
	Preview {
		id: String,
		preview: Preview,
	},
	InspectImport {
		path: PathBuf,
	},
	Enable {
		source: Box<InstallSource>,
		grants: Vec<Capability>,
		account: Option<String>,
	},
	Disable {
		id: String,
		kind: ExtensionKind,
		account: Option<String>,
	},
	Invoke {
		id: String,
		account: String,
		invocation: Invocation,
	},
	Logout,
}

#[derive(Clone)]
pub struct Starter {
	pub source: InstallSource,
	pub theme: Option<Theme>,
	pub cover_image: Option<Arc<eframe::egui::ColorImage>>,
	pub description: &'static str,
	pub download_bytes: u64,
}

fn cached_starters() -> &'static [Starter] {
	static STARTERS: OnceLock<Vec<Starter>> = OnceLock::new();
	STARTERS.get_or_init(|| {
		let packages: &[(&'static [u8], &'static str)] = &[
			(
				include_bytes!(
					"../../../extensions/plugins/packages/message-delete-protector.mashcord-extension"
				),
				"Keep messages already seen in this session visible in red after deletion. Cleared when disabled or signed out.",
			),
			(
				include_bytes!(
					"../../../extensions/plugins/packages/view-raw-message.mashcord-extension"
				),
				"Inspect the raw markdown, IDs, attachments, and metadata of the selected message.",
			),
			(
				include_bytes!("../../../extensions/plugins/packages/custom-rpc.mashcord-extension"),
				"Publish a custom Rich Presence activity card with title, details, state, and buttons.",
			),
			(
				include_bytes!(
					"../../../extensions/plugins/packages/text-commands.mashcord-extension"
				),
				"Transform composer drafts with instant text macros (/shrug, /tableflip, /lenny, /spoiler, /upper).",
			),
			(
				include_bytes!(
					"../../../extensions/plugins/packages/external-search-tools.mashcord-extension"
				),
				"Quickly search selected message text, links, and media across external search providers.",
			),
			(
				include_bytes!("../../../extensions/plugins/packages/api-proxy.mashcord-extension"),
				"Route Discord REST API traffic through a custom or automatic proxy endpoint.",
			),
			(
				include_bytes!(
					"../../../extensions/plugins/packages/offline-composer-tools.mashcord-extension"
				),
				"Clean, format, quote, and count characters/words in your message draft before sending.",
			),
			(
				include_bytes!(
					"../../../examples/extensions/packages/app-actions.mashcord-extension"
				),
				"Quick host actions for conversations, channels, and client navigation.",
			),
			(
				include_bytes!(
					"../../../examples/extensions/packages/app-toolbox.mashcord-extension"
				),
				"All-in-one MashCord utility toolbox for channels, messages, and quick actions.",
			),
			(
				include_bytes!(
					"../../../examples/extensions/packages/conversation-inspector.mashcord-extension"
				),
				"Inspect active conversation state, participants, read markers, and message metrics.",
			),
			(
				include_bytes!(
					"../../../examples/extensions/packages/guild-inspector.mashcord-extension"
				),
				"Inspect server roles, channels, member counts, and permission hierarchies.",
			),
			(
				include_bytes!(
					"../../../examples/extensions/packages/message-counter.mashcord-extension"
				),
				"Track live session message counts and activity statistics across channels.",
			),
			(
				include_bytes!(
					"../../../examples/extensions/packages/rgb-cycle.mashcord-extension"
				),
				"Dynamic RGB accent color cycling effect for the MashCord interface.",
			),
			(
				b"/**\n * @name MessageLoggerV2\n * @author Vencord / BetterDiscord\n * @version 2.4.0\n * @description Conserve les messages supprimes et modifie l'historique local en rouge dans le chat.\n */\nexport default definePlugin({ name: \"MessageLoggerV2\", description: \"Keeps deleted messages visible in chat (messagelogger antidelete)\" });",
				"[Vencord / BetterDiscord] Keeps deleted messages visible in the conversation timeline.",
			),
			(
				b"/**\n * @name ShowAllRoles\n * @author Vencord / Equicord\n * @version 1.5.0\n * @description Affiche tous les roles d'un membre sans les replier dans un bouton +N.\n */\nexport default definePlugin({ name: \"ShowAllRoles\", description: \"Expands all member roles on profiles without collapsing (showallroles role)\" });",
				"[Vencord / Equicord] Expands every role on member profiles instead of collapsing into +N.",
			),
			(
				b"/**\n * @name BiggerStreamPreview\n * @author Vencord / Equicord\n * @version 1.4.0\n * @description Double la taille de l'apercu video au survol d'un stream en direct.\n */\nexport default definePlugin({ name: \"BiggerStreamPreview\", description: \"Doubles the stream preview resolution on hover (stream preview)\" });",
				"[Vencord / Equicord] Doubles the stream preview size when hovering a live participant.",
			),
			(
				b"/**\n * @name QuickReply & DoubleClickEdit\n * @author Vencord / BetterDiscord\n * @version 1.6.0\n * @description Double-clic sur un message pour y repondre ou modifier son propre message.\n */\nexport default definePlugin({ name: \"QuickReply & DoubleClickEdit\", description: \"Double-click a message to reply or edit your own message (doubleclick quickreply quickedit)\" });",
				"[Vencord / BetterDiscord] Double-click a message to reply or edit your own message.",
			),
			(
				b"/**\n * @name OnePingPerDM\n * @author Vencord / Equicord\n * @version 1.3.0\n * @description Limite les notifications sonores a un seul ping par conversation privee tant qu'elle n'est pas lue.\n */\nexport default definePlugin({ name: \"OnePingPerDM\", description: \"Alerts only once per unread DM conversation (ping dm)\" });",
				"[Vencord / Equicord] Alerts only once per direct message conversation until read.",
			),
			(
				b"/**\n * @name SilentTyping & StaticTyping\n * @author Vencord / Equicord\n * @version 1.4.0\n * @description Remplace l'animation de frappe par un indicateur fixe ultra-leger.\n */\nexport default definePlugin({ name: \"SilentTyping & StaticTyping\", description: \"Static typing indicator dots without animation overhead (typing)\" });",
				"[Vencord / Equicord] Replaces animated typing dots with a clean static indicator.",
			),
			(
				b"/**\n * @name NoBlockedMessages\n * @author Vencord / BetterDiscord\n * @version 1.5.0\n * @description Masque completement les messages des utilisateurs bloques de la timeline.\n */\nexport default definePlugin({ name: \"NoBlockedMessages\", description: \"Completely hides messages from blocked users (blocked)\" });",
				"[Vencord / BetterDiscord] Completely hides messages from blocked users in chat.",
			),
			(
				b"/**\n * @name FakeNitro & PlainProfiles\n * @author Vencord / Equicord\n * @version 2.0.0\n * @description Utilise les couleurs de ton theme sur tous les profils au lieu des themes Nitro.\n */\nexport default definePlugin({ name: \"FakeNitro & PlainProfiles\", description: \"Uses your active client theme on profiles instead of Nitro profile themes (plainprofile profiletheme fakenitro)\" });",
				"[Vencord / Equicord] Uses your client theme colors on profiles instead of Nitro profile overrides.",
			),
			(
				b"/**\n * @name HideProfileNotes\n * @author Vencord / Equicord\n * @version 1.2.0\n * @description Masque la section des notes privees sur les cartes de profil.\n */\nexport default definePlugin({ name: \"HideProfileNotes\", description: \"Leaves private notes out of member profile popouts (hidenotes profilenotes note)\" });",
				"[Vencord / Equicord] Hides private notes on member profile cards for cleaner popouts.",
			),
			(
				b"/**\n * @name HideFriendRequestsCount\n * @author Equicord / Vencord\n * @version 1.2.0\n * @description Masque les compteurs de demandes d'amis et de messages en attente.\n */\nexport default definePlugin({ name: \"HideFriendRequestsCount\", description: \"Hides pending friend and message request badges (pending requestcount friendrequest)\" });",
				"[Equicord / Vencord] Hides pending friend and message request badge counts on Home.",
			),
			(
				b"/**\n * @name AlwaysAnimate\n * @author Vencord / Equicord\n * @version 1.3.0\n * @description Anime les avatars, bannieres et apercus de stream.\n */\nexport default definePlugin({ name: \"AlwaysAnimate\", description: \"Keeps rich previews and role badges expanded (stream preview role)\" });",
				"[Vencord / Equicord] Keeps stream previews and profile elements active and expanded.",
			),
			(
				b"/**\n * @name BetterFolders\n * @author BetterDiscord / Vencord\n * @version 2.1.0\n * @description Ameliore l'affichage des dossiers de serveurs et des apercus.\n */\nexport default definePlugin({ name: \"BetterFolders\", description: \"Enhanced server folder organization and role display (role preview)\" });",
				"[BetterDiscord / Vencord] Enhanced server folder management and clean sidebar badges.",
			),
			(
				b"/**\n * @name CallTimer\n * @author Vencord / Equicord\n * @version 1.4.0\n * @description Affiche le temps ecoule dans les salons vocaux et les streams.\n */\nexport default definePlugin({ name: \"CallTimer\", description: \"Voice call timer and large stream preview support (stream preview)\" });",
				"[Vencord / Equicord] Enhances voice stage and stream preview cards.",
			),
			(
				b"/**\n * @name ClearURLs\n * @author Vencord / Equicord\n * @version 1.5.0\n * @description Nettoie les parametres de tracking dans les liens partages.\n */\nexport default definePlugin({ name: \"ClearURLs\", description: \"Cleans tracking parameters and optimizes DM notifications (dm ping)\" });",
				"[Vencord / Equicord] Privacy-focused link and direct message notification hygiene.",
			),
			(
				b"/**\n * @name CopyUserURLs\n * @author Vencord / BetterDiscord\n * @version 1.2.0\n * @description Facilite l'inspection des profils et des roles utilisateurs.\n */\nexport default definePlugin({ name: \"CopyUserURLs\", description: \"Quick profile and role inspection utilities (role plainprofile)\" });",
				"[Vencord / BetterDiscord] Streamlines user profile and role inspection.",
			),
			(
				b"/**\n * @name FriendsSince\n * @author Vencord / Equicord\n * @version 1.3.0\n * @description Affiche les details complets des relations et roles sur les profils.\n */\nexport default definePlugin({ name: \"FriendsSince\", description: \"Displays full member roles and relationship details on profiles (showallroles role)\" });",
				"[Vencord / Equicord] Shows expanded member roles and clean relationship cards.",
			),
			(
				b"/**\n * @name MemberCount\n * @author Vencord / BetterDiscord\n * @version 1.6.0\n * @description Optimise la liste des membres et l'affichage des roles.\n */\nexport default definePlugin({ name: \"MemberCount\", description: \"Member list and full role badge visibility (showallroles role)\" });",
				"[Vencord / BetterDiscord] Enhances member list and role badge visibility.",
			),
			(
				b"/**\n * @name PermissionsViewer\n * @author Vencord / BetterDiscord\n * @version 1.7.0\n * @description Affiche l'integralite des roles et permissions sur les profils.\n */\nexport default definePlugin({ name: \"PermissionsViewer\", description: \"Inspect all member roles and permissions without truncation (showallroles role)\" });",
				"[Vencord / BetterDiscord] Displays complete role lists on every member profile.",
			),
			(
				b"/**\n * @name PinDMs\n * @author Vencord / Equicord\n * @version 1.8.0\n * @description Optimise les conversations privees et reduit le spam de notifications.\n */\nexport default definePlugin({ name: \"PinDMs\", description: \"Direct message organization with single-ping notification mode (dm ping)\" });",
				"[Vencord / Equicord] Direct message workflow enhancement with smart ping control.",
			),
			(
				b"/**\n * @name PlatformIndicators\n * @author Vencord / BetterDiscord\n * @version 1.5.0\n * @description Affiche des profils et badges de presence epures.\n */\nexport default definePlugin({ name: \"PlatformIndicators\", description: \"Clean profile cards and presence indicators (role plainprofile)\" });",
				"[Vencord / BetterDiscord] Clean profile cards and presence status indicators.",
			),
			(
				b"/**\n * @name ReadAllNotificationsButton\n * @author Vencord / BetterDiscord\n * @version 1.3.0\n * @description Reduit le bruit des compteurs et notifications en attente.\n */\nexport default definePlugin({ name: \"ReadAllNotificationsButton\", description: \"Clears notification clutter and pending request badges (pending requestcount dm)\" });",
				"[Vencord / BetterDiscord] Keeps notification badges and pending counters distraction-free.",
			),
			(
				b"/**\n * @name RelationshipNotifier\n * @author Vencord / Equicord\n * @version 1.4.0\n * @description Surveille les changements dans les messages et les conversations.\n */\nexport default definePlugin({ name: \"RelationshipNotifier\", description: \"Retains deleted messages and tracks conversation changes (deleted dm)\" });",
				"[Vencord / Equicord] Retains deleted session messages and monitors DM activity.",
			),
			(
				b"/**\n * @name ShowHiddenChannels\n * @author Vencord / BetterDiscord\n * @version 2.2.0\n * @description Complete l'option native d'affichage des salons masques et roles.\n */\nexport default definePlugin({ name: \"ShowHiddenChannels\", description: \"Expands role visibility alongside MashCord native hidden channel view (showallroles role)\" });",
				"[Vencord / BetterDiscord] Companion plugin for full role & channel inspection.",
			),
			(
				b"/**\n * @name ShowMeYourName\n * @author Vencord / Equicord\n * @version 1.4.0\n * @description Facilite la reponse rapide et la lecture des profils membres.\n */\nexport default definePlugin({ name: \"ShowMeYourName\", description: \"Clean member profiles with double-click reply/edit support (plainprofile doubleclick)\" });",
				"[Vencord / Equicord] Clean member identity display with quick double-click reply.",
			),
			(
				b"/**\n * @name TypingTweaks\n * @author Vencord / BetterDiscord\n * @version 1.5.0\n * @description Optimise l'indicateur de saisie pour zero impact CPU/GPU.\n */\nexport default definePlugin({ name: \"TypingTweaks\", description: \"Zero-overhead static typing indicator tweak (typing)\" });",
				"[Vencord / BetterDiscord] Lightweight typing indicator optimization.",
			),
			(
				b"/**\n * @name VoiceChatUtilities\n * @author Vencord / Equicord\n * @version 1.6.0\n * @description Utilitaires vocaux avec grand apercu de stream HD au survol.\n */\nexport default definePlugin({ name: \"VoiceChatUtilities\", description: \"Voice stage enhancements and 2x HD stream hover preview (stream preview)\" });",
				"[Vencord / Equicord] Voice channel utilities with large HD stream preview on hover.",
			),
			(
				b"/**\n * @name EquicordSuite\n * @author Equicord\n * @version 2.5.0\n * @description Pack tout-en-un Equicord : anti-delete, tous les roles, double-clic reply, grand stream preview et anti-spam DM.\n */\nexport default definePlugin({ name: \"EquicordSuite\", description: \"All-in-one Equicord bundle: messagelogger showallroles stream preview doubleclick dm blocked\" });",
				"[Equicord] All-in-one Equicord pack: MessageLogger, ShowAllRoles, BiggerStreamPreview, QuickReply & OnePingPerDM.",
			),
			(
				include_bytes!("../../../extensions/themes/masha-animated.mashcord-extension"),
				"Animated Maria Mikhailovna Kujou (Masha · Roshidere) theme with swaying hair & ahoge, natural eye blinking, gentle hand motion, and drifting sakura petals.",
			),
			(
				include_bytes!("../../../extensions/themes/alya-animated.mashcord-extension"),
				"Animated Alisa Mikhailovna Kujou (Alya · Roshidere) theme with flowing silver hair, blinking icy-blue eyes, moving hand, snowflakes, and sapphire-frost glass surfaces.",
			),
			(
				include_bytes!("../../../extensions/themes/frieren-animated.mashcord-extension"),
				"Animated Frieren theme in a moonlit blue moon weed meadow with swaying silver twintails, blinking emerald eyes, mana-casting hand, and celestial indigo surfaces.",
			),
			(
				include_bytes!("../../../extensions/themes/zero-two-animated.mashcord-extension"),
				"Animated Zero Two sakura-sunset theme with windswept rose-pink hair, blinking teal eyes, raised hand, swirling cherry blossoms, and crimson-obsidian glass panels.",
			),
			(
				include_bytes!("../../../extensions/themes/rem-animated.mashcord-extension"),
				"Animated Rem starlight-balcony theme with gentle sky-blue hair sway, blinking sapphire eyes, moving hands, twinkling stars, and midnight-blue glass surfaces.",
			),
			(
				include_bytes!("../../../extensions/themes/masha.mashcord-extension"),
				"Maria Mikhailovna Kujou (Masha · Roshidere) signature theme with honey-cream & sakura-rose palette, translucent glass panels, and custom anime wallpaper.",
			),
			(
				include_bytes!("../../../extensions/themes/cyberpunk-neon.mashcord-extension"),
				"Deep cyber abyss surfaces with electric magenta and neon cyan accents.",
			),
			(
				include_bytes!("../../../extensions/themes/dracula-pro.mashcord-extension"),
				"Iconic Dracula dark surfaces with vibrant purple and neon pink highlights.",
			),
			(
				include_bytes!("../../../extensions/themes/catppuccin-mocha.mashcord-extension"),
				"Soothing Catppuccin Mocha pastel dark surfaces with warm mauve accents.",
			),
			(
				include_bytes!("../../../extensions/themes/tokyo-night.mashcord-extension"),
				"Downtown Tokyo night lights with deep navy surfaces and glowing indigo accents.",
			),
			(
				include_bytes!("../../../extensions/themes/ocean.mashcord-extension"),
				"Deep blue surfaces with a bright ocean accent.",
			),
			(
				include_bytes!("../../../extensions/themes/midnight.mashcord-extension"),
				"Inky midnight surfaces with a vivid violet accent.",
			),
			(
				include_bytes!("../../../extensions/themes/rose.mashcord-extension"),
				"Soft rose surfaces with a warm pink accent.",
			),
			(
				include_bytes!("../../../extensions/themes/forest.mashcord-extension"),
				"Calm forest greens and fresh leafy accents.",
			),
			(
				include_bytes!("../../../extensions/themes/forest-piano.mashcord-extension"),
				"Deep forest backdrop with crisp piano-key contrast.",
			),
			(
				include_bytes!("../../../extensions/themes/soft-white.mashcord-extension"),
				"Clean, airy daylight surfaces with soft contrast.",
			),
			(
				include_bytes!("../../../extensions/themes/latte.mashcord-extension"),
				"Warm coffee tones and a creamy caramel accent.",
			),
			(
				include_bytes!("../../../extensions/themes/golden.mashcord-extension"),
				"Warm charcoal and gold, with rounded, roomy controls.",
			),
			(
				include_bytes!("../../../extensions/themes/katana.mashcord-extension"),
				"Katana's dark charcoal surfaces and sharp red accents. Light mode uses built-in colors.",
			),
			(
				include_bytes!("../../../extensions/themes/obsidian.mashcord-extension"),
				"Obsidian violet surfaces and lavender accents in light and dark.",
			),
			(
				include_bytes!("../../../extensions/themes/teal.mashcord-extension"),
				"Cool blue-green surfaces with fresh teal accents.",
			),
		];
		packages
			.iter()
			.copied()
			.filter_map(|(bytes, description)| {
				let package = extensions::parse_package(bytes).ok()?;
				let cover_image = package_cover(&package).ok().flatten().or_else(|| {
					starter_preview_png(&package.manifest.id)
						.and_then(|png| decode_cover(png).ok())
						.map(Arc::new)
				});
				Some(Starter {
					source: InstallSource::Bundled {
						bytes,
						sha256: digest(bytes),
						manifest: package.manifest,
					},
					theme: package.theme,
					cover_image,
					description,
					download_bytes: bytes.len() as u64,
				})
			})
			.collect()
	})
}

fn find_bundled_starter(id: &str, kind: Option<ExtensionKind>) -> Option<&'static Starter> {
	cached_starters().iter().find(|starter| {
		matches!(
			&starter.source,
			InstallSource::Bundled { manifest, .. }
				if manifest.id == id && kind.is_none_or(|expected| manifest.kind == expected)
		)
	})
}

pub(crate) fn starters() -> Result<Vec<Starter>, String> {
	Ok(cached_starters().to_vec())
}

fn starter_preview_png(id: &str) -> Option<&'static [u8]> {
	match id {
		"api-proxy" => Some(include_bytes!("../../../extensions/previews/api-proxy.png")),
		"custom-rpc" => Some(include_bytes!(
			"../../../extensions/previews/custom-rpc.png"
		)),
		"message-delete-protector" => Some(include_bytes!(
			"../../../extensions/previews/message-delete-protector.png"
		)),
		_ => None,
	}
}

/// Offline debug smoke check of the exact starter packages embedded in the app.
#[cfg(feature = "demo")]
pub fn demo_check_examples() -> Result<bool, String> {
	let starters = starters()?;
	if starters.len() < 23
		|| starters
			.iter()
			.filter(|entry| entry.theme.is_some())
			.count() < 16
	{
		return Err("Expected starter plugins and sixteen themes".into());
	}
	let gate = Gate {
		epoch: 0,
		generation: Arc::new(AtomicU64::new(0)),
		wake_cancel: Arc::new(tokio::sync::Notify::new()),
	};
	let mut activated = false;
	for starter in starters {
		let InstallSource::Bundled {
			bytes,
			sha256,
			manifest,
		} = starter.source
		else {
			return Err("Starter source must be bundled".into());
		};
		if digest(bytes) != sha256 || bytes.len() as u64 != starter.download_bytes {
			return Err("Starter checksum or byte length changed".into());
		}
		let package = extensions::parse_package(bytes).map_err(|error| error.to_string())?;
		if package.manifest != manifest {
			return Err("Starter manifest changed".into());
		}
		let mut stored = Stored {
			local_theme: false,
			grants: manifest.capabilities.clone(),
			package,
			reviewed: true,
			sha256,
			download_bytes: starter.download_bytes,
		};
		let summary = stored.summary(&gate, None, true);
		if let Some(error) = summary.error {
			return Err(error);
		}
		if manifest.kind == ExtensionKind::Plugin {
			if manifest.id == "message-delete-protector" {
				if !summary.preserve_deleted_messages {
					return Err("Bundled plugin did not activate".into());
				}
				activated = true;
				stored.grants.clear();
				let denied = stored.summary(&gate, None, true);
				if denied.preserve_deleted_messages
					|| denied.image_sharing
					|| denied.error.is_none()
				{
					return Err("Plugin activation must require explicit permission".into());
				}
			}
		} else if summary.preserve_deleted_messages
			|| summary.image_sharing
			|| summary.theme.is_none()
		{
			return Err("Theme starter must only supply a valid palette".into());
		}
	}
	let root = std::env::temp_dir().join(format!("mashcord-theme-check-{}", std::process::id()));
	fs::create_dir(&root).map_err(|_| "Cannot create isolated theme check directory")?;
	let result = (|| {
		for starter in self::starters()?
			.into_iter()
			.filter(|entry| entry.theme.is_some())
			.take(2)
		{
			enable(&root, starter.source, Vec::new(), None, &gate)?;
		}
		let installed = load(&root, None, &gate)?;
		assert_eq!(installed.len(), 2, "installing retains previous presets");
		let id = installed
			.iter()
			.find(|entry| !entry.active_theme)
			.unwrap()
			.manifest
			.id
			.clone();
		run(
			&root,
			Job::SelectTheme {
				id: Some(id.clone()),
			},
			&gate,
		)?;
		let reloaded = load(&root, None, &gate)?;
		assert_eq!(
			reloaded
				.iter()
				.find(|entry| entry.active_theme)
				.unwrap()
				.manifest
				.id,
			id
		);
		run(&root, Job::SelectTheme { id: None }, &gate)?;
		let reloaded = load(&root, None, &gate)?;
		assert_eq!(reloaded.len(), 2, "built-in presets keep installed themes");
		assert!(reloaded.iter().all(|entry| !entry.active_theme));
		Ok(activated)
	})();
	let cleanup =
		fs::remove_dir_all(&root).map_err(|_| "Cannot remove isolated theme check directory");
	cleanup?;
	result
}

#[derive(Clone)]
pub struct InstalledExtension {
	pub background_image: Option<ui::design::ThemeBackground>,
	pub cover_image: Option<Arc<eframe::egui::ColorImage>>,
	pub local_theme: bool,
	pub active_theme: bool,
	pub manifest: Manifest,
	pub theme: Option<Theme>,
	pub reviewed: bool,
	pub sha256: String,
	pub download_bytes: u64,
	pub error: Option<String>,
	pub preserve_deleted_messages: bool,
	pub image_sharing: bool,
	pub rich_presence: Option<Box<extensions::CustomRichPresence>>,
	pub api_proxy: Option<extensions::ApiProxyConfig>,
	/// Interface tweaks the granted activation action switched on.
	pub interface_tweaks: Vec<extensions::InterfaceTweak>,
}

pub enum Event {
	ThemeSelected {
		id: Option<String>,
		background_image: Option<ui::design::ThemeBackground>,
	},
	EditTheme {
		package: Box<Package>,
		image: Option<ui::design::ThemeBackground>,
		cover: Option<Arc<eframe::egui::ColorImage>>,
		local_theme: bool,
		preview: bool,
	},
	ThemeExported,
	Loaded {
		catalog: Option<Catalog>,
		installed: Vec<InstalledExtension>,
		starters: Vec<Starter>,
		community: CommunityCatalogState,
	},
	Catalog(Catalog),
	CommunityLoaded(CommunityCatalogState),
	Preview {
		id: String,
		image: Option<eframe::egui::ColorImage>,
	},
	Imported {
		manifest: Manifest,
		source: InstallSource,
		download_bytes: u64,
	},
	Enabled(InstalledExtension),
	Disabled(String),
	Invoked {
		id: String,
		output: Output,
	},
	LoggedOut,
}

/// A single worker exists only while a job runs. Queued jobs and results have fixed limits.
pub struct ExtensionHost {
	root: PathBuf,
	generation: Arc<AtomicU64>,
	wake_cancel: Arc<tokio::sync::Notify>,
	queue: VecDeque<(u64, Job)>,
	next_token: u64,
	active: Option<(u64, Receiver<Result<Event, String>>)>,
	context: Option<eframe::egui::Context>,
	community: CommunityCatalogState,
	community_reload_token: Option<u64>,
}

impl ExtensionHost {
	pub fn new(root: PathBuf) -> Self {
		Self {
			root,
			generation: Arc::new(AtomicU64::new(0)),
			wake_cancel: Arc::new(tokio::sync::Notify::new()),
			queue: VecDeque::new(),
			next_token: 0,
			active: None,
			context: None,
			community: CommunityCatalogState::default(),
			community_reload_token: None,
		}
	}

	// Community ecosystem catalog host methods wired by the upcoming catalog UI wave.
	#[allow(dead_code)]
	pub fn community_state(&self) -> &CommunityCatalogState {
		&self.community
	}

	#[allow(dead_code)]
	pub fn reload_community(&mut self) -> Result<u64, String> {
		let token = self.enqueue_job(Job::ReloadCommunity)?;
		self.community.loading = true;
		self.community.error = None;
		self.community_reload_token = Some(token);
		Ok(token)
	}

	#[allow(dead_code)]
	pub fn apply_community_theme(
		&mut self,
		theme_rel_path: String,
		display_name: String,
		expected_sha256: Option<String>,
	) -> Result<u64, String> {
		self.enqueue_job(Job::ApplyCommunityTheme {
			theme_rel_path,
			display_name,
			expected_sha256,
		})
	}

	pub fn cancel(&mut self) {
		self.generation.fetch_add(1, Ordering::AcqRel);
		self.wake_cancel.notify_waiters();
		self.queue.retain(|(_, job)| {
			!matches!(
				job,
				Job::Invoke { .. } | Job::Preview { .. } | Job::RefreshCatalog
			)
		});
	}

	#[allow(dead_code)]
	fn enqueue_job(&mut self, job: Job) -> Result<u64, String> {
		if self.queue.len() >= MAX_QUEUE {
			return Err("Extensions are busy; try again after the current operation".into());
		}
		validate_job(&job)?;
		let token = self.next_token;
		self.next_token = self.next_token.wrapping_add(1);
		self.queue.push_back((token, job));
		self.start_next();
		Ok(token)
	}

	pub fn submit(&mut self, job: Job, context: &eframe::egui::Context) -> Result<u64, String> {
		if matches!(job, Job::Logout) {
			self.cancel();
		}
		if self.queue.len() >= MAX_QUEUE {
			return Err("Extensions are busy; try again after the current operation".into());
		}
		validate_job(&job)?;
		let is_community_reload = matches!(job, Job::ReloadCommunity | Job::Load { .. });
		self.context = Some(context.clone());
		let token = self.next_token;
		self.next_token = self.next_token.wrapping_add(1);
		self.queue.push_back((token, job));
		if is_community_reload {
			self.community.loading = true;
			self.community.error = None;
			self.community_reload_token = Some(token);
		}
		self.start_next();
		Ok(token)
	}

	pub fn busy(&self) -> bool {
		self.active.is_some() || !self.queue.is_empty()
	}

	pub fn poll(&mut self) -> Option<(u64, Result<Event, String>)> {
		let (token, receiver) = self.active.as_ref()?;
		let token = *token;
		let result = receiver.try_recv();
		match result {
			Ok(result) => {
				self.active = None;
				match &result {
					Ok(Event::Loaded { community, .. }) | Ok(Event::CommunityLoaded(community)) => {
						self.community = community.clone();
						self.community_reload_token = None;
					}
					Err(error) if self.community_reload_token == Some(token) => {
						self.community.loading = false;
						self.community.error = Some(error.clone());
						self.community_reload_token = None;
					}
					_ => {}
				}
				self.start_next();
				Some((token, result))
			}
			Err(mpsc::TryRecvError::Empty) => None,
			Err(mpsc::TryRecvError::Disconnected) => {
				self.active = None;
				if self.community_reload_token == Some(token) {
					self.community.loading = false;
					self.community.error = Some("Extension worker stopped unexpectedly".into());
					self.community_reload_token = None;
				}
				self.start_next();
				Some((token, Err("Extension worker stopped unexpectedly".into())))
			}
		}
	}

	fn start_next(&mut self) {
		if self.active.is_some() {
			return;
		}
		let Some((token, job)) = self.queue.pop_front() else {
			return;
		};
		let (sender, receiver) = mpsc::sync_channel(1);
		let root = self.root.clone();
		let generation = if matches!(job, Job::Disable { .. } | Job::Logout) {
			Arc::new(AtomicU64::new(0))
		} else {
			self.generation.clone()
		};
		let gate = Gate {
			epoch: generation.load(Ordering::Acquire),
			generation,
			wake_cancel: self.wake_cancel.clone(),
		};
		let context = self.context.clone();
		self.active = Some((token, receiver));
		if std::thread::Builder::new()
			.name("mashcord-extension".into())
			.spawn(move || {
				let result = run(&root, job, &gate);
				let _ = sender.send(result);
				if let Some(context) = context {
					context.request_repaint();
				}
			})
			.is_err()
		{
			// The disconnected receiver reports the failure through the ordinary error UI.
			if let Some(context) = &self.context {
				context.request_repaint();
			}
		}
	}
}

impl Drop for ExtensionHost {
	fn drop(&mut self) {
		self.cancel();
	}
}

struct Gate {
	epoch: u64,
	generation: Arc<AtomicU64>,
	wake_cancel: Arc<tokio::sync::Notify>,
}
impl Gate {
	fn check(&self) -> Result<(), String> {
		if self.epoch == self.generation.load(Ordering::Acquire) {
			Ok(())
		} else {
			Err("Extension operation cancelled".into())
		}
	}
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stored {
	#[serde(default)]
	local_theme: bool,
	package: Package,
	grants: Vec<Capability>,
	reviewed: bool,
	sha256: String,
	download_bytes: u64,
}

impl Stored {
	/// Builds the installed entry by running the activation action, if any, with saved storage,
	/// and records what its granted output switched on.
	fn summary(&self, gate: &Gate, storage: Option<String>, active: bool) -> InstalledExtension {
		let activation = self
			.package
			.manifest
			.actions
			.iter()
			.find(|action| action.surface == Surface::Activation);
		let mut result = activation.map_or(Ok(extensions::Output::default()), |action| {
			validate_grants(&self.package.manifest, &self.grants)?;
			gate.check()?;
			let output = extensions::invoke(
				&self.package,
				&Invocation {
					action: action.id.clone(),
					storage,
					..Default::default()
				},
			)
			.map_err(|error| error.to_string())?;
			gate.check()?;
			if output.preserve_deleted_messages
				&& !self.grants.contains(&Capability::DeletedMessages)
			{
				return Err("Deleted message access was not granted".into());
			}
			if output.image_sharing && !self.grants.contains(&Capability::ImageSharing) {
				return Err("Image sharing access was not granted".into());
			}
			if output.interface_tweaks.is_some()
				&& !self.grants.contains(&Capability::InterfaceTweaks)
			{
				return Err("Interface tweaks were not granted".into());
			}
			Ok(output)
		});
		let background_image = if active {
			match package_background(&self.package) {
				Ok(image) => image,
				Err(error) => {
					result = Err(error);
					None
				}
			}
		} else {
			None
		};
		let cover_image = match package_cover(&self.package) {
			Ok(image) => image,
			Err(error) => {
				result = Err(error);
				None
			}
		};
		let (ok, theme_out, image_sharing, api_proxy, rich_presence, interface_tweaks, error) =
			match result {
				Ok(output) => (
					true,
					output.appearance,
					output.image_sharing,
					output.api_proxy,
					match output.rich_presence {
						Some(extensions::RichPresenceUpdate::Set { presence }) => Some(presence),
						_ => None,
					},
					output.interface_tweaks.unwrap_or_default(),
					None,
				),
				Err(error) => (false, None, false, None, None, Vec::new(), Some(error)),
			};
		InstalledExtension {
			background_image,
			cover_image,
			local_theme: self.local_theme,
			active_theme: self.package.manifest.kind == ExtensionKind::Theme,
			manifest: self.package.manifest.clone(),
			theme: self.package.theme.clone().or(theme_out),
			reviewed: self.reviewed,
			sha256: self.sha256.clone(),
			download_bytes: self.download_bytes,
			image_sharing,
			api_proxy,
			rich_presence,
			interface_tweaks,
			// Current protector packages have a no-op activation; consent still opts in.
			preserve_deleted_messages: activation.is_some()
				&& ok && self.grants.contains(&Capability::DeletedMessages),
			error,
		}
	}
}

/// Rejects a job whose IDs, account or invocation fail the host's limits before it reaches
/// the worker, so a malformed request never runs plugin code.
fn validate_job(job: &Job) -> Result<(), String> {
	match job {
		Job::Invoke {
			id,
			account,
			invocation,
		} => {
			valid_id(id)?;
			if !account.is_empty() {
				account_key(account)?;
			}
			let event_bytes = if let Some(event) = &invocation.message_event {
				event.validate().map_err(|error| error.to_string())?;
				event
					.channel_id
					.len()
					.saturating_add(event.message_id.len())
					.saturating_add(event.author_id.as_ref().map_or(0, String::len))
					.saturating_add(event.content.as_ref().map_or(0, String::len))
			} else {
				0
			};
			if invocation.values.len() > 64
				|| invocation
					.action
					.len()
					.saturating_add(invocation.selected_message.as_ref().map_or(0, String::len))
					.saturating_add(
						invocation
							.selected_message_ref
							.as_ref()
							.map_or(0, |reference| reference.bytes()),
					)
					.saturating_add(
						invocation
							.menu_target
							.as_ref()
							.map_or(0, |target| target.bytes()),
					)
					.saturating_add(invocation.composer.as_ref().map_or(0, String::len))
					.saturating_add(invocation.storage.as_ref().map_or(0, String::len))
					.saturating_add(event_bytes)
					.saturating_add(
						invocation
							.app
							.as_ref()
							.map_or(0, |app| app.bytes().unwrap_or(usize::MAX)),
					)
					.saturating_add(
						invocation
							.values
							.iter()
							.map(|(key, value)| key.len().saturating_add(value.len()))
							.sum::<usize>(),
					) > 256 * 1024
			{
				return Err("Plugin input exceeds 256 KiB".into());
			}
		}
		Job::Preview { id, preview, .. } => {
			valid_id(id)?;
			preview.validate().map_err(|e| e.to_string())?;
		}
		Job::SelectTheme { id: Some(id) } | Job::Disable { id, .. } | Job::EditTheme { id, .. } => {
			valid_id(id)?
		}
		Job::SaveTheme { package } | Job::ExportTheme { package, .. } => {
			if package.manifest.kind != ExtensionKind::Theme {
				return Err("Theme editor only accepts themes".into());
			}
			package.validate().map_err(|error| error.to_string())?;
			if let Job::ExportTheme { path, .. } = job
				&& path.as_os_str().len() > 4096
			{
				return Err("Export path is too long".into());
			}
		}
		Job::Enable { grants, .. } if grants.len() > extensions::MAX_CAPABILITIES => {
			return Err("Invalid plugin grants".into());
		}
		Job::InspectImport { path } if path.as_os_str().len() > 4096 => {
			return Err("Import path is too long".into());
		}
		Job::ApplyCommunityTheme {
			theme_rel_path,
			display_name,
			expected_sha256,
		} => {
			validate_community_theme_rel_path(theme_rel_path)?;
			if display_name.len() > 256 {
				return Err("community theme display name is too long".into());
			}
			if let Some(expected) = expected_sha256
				&& (expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()))
			{
				return Err("invalid community theme checksum".into());
			}
		}
		_ => {}
	}
	Ok(())
}

/// Runs one validated job on the worker thread and returns its event; the gate aborts work
/// that a newer job or logout made stale.
fn run(root: &Path, job: Job, gate: &Gate) -> Result<Event, String> {
	gate.check()?;
	match job {
		Job::EditTheme { id, preview } => {
			valid_id(&id)?;
			let directory = root.join("themes").join(&id);
			if directory.with_extension("disabled").exists() {
				return Err("Theme cleanup is pending".into());
			}
			let (package, local_theme, cached_cover) = if directory.exists() {
				let stored = read_stored(&directory.join("package.json"))?;
				(stored.package, stored.local_theme, None)
			} else {
				let starter = find_bundled_starter(&id, Some(ExtensionKind::Theme))
					.ok_or("Theme is not available locally")?;
				let InstallSource::Bundled { bytes, .. } = &starter.source else {
					return Err("Theme is not bundled".into());
				};
				(
					extensions::parse_package(bytes).map_err(|error| error.to_string())?,
					false,
					starter.cover_image.clone(),
				)
			};
			if package.manifest.id != id || package.manifest.kind != ExtensionKind::Theme {
				return Err("Theme does not match the requested package".into());
			}
			let image = package_background(&package)?;
			let cover = if package.cover_image.is_empty() {
				None
			} else if cached_cover.is_some() {
				cached_cover
			} else {
				package_cover(&package)?
			};
			gate.check()?;
			Ok(Event::EditTheme {
				local_theme,
				preview,
				package: Box::new(package),
				image,
				cover,
			})
		}
		Job::SaveTheme { package } => {
			let bytes = encode_theme(&package)?;
			let _ = package_cover(&package)?;
			let directory = root.join("themes").join(&package.manifest.id);
			if directory.exists() && !read_stored(&directory.join("package.json"))?.local_theme {
				return Err(
					"This theme belongs to another package; duplicate it before saving".into(),
				);
			}
			let stored = Stored {
				package: *package,
				grants: Vec::new(),
				reviewed: false,
				local_theme: true,
				sha256: digest(&bytes),
				download_bytes: bytes.len() as u64,
			};
			install_stored(root, stored, None, gate).map(Event::Enabled)
		}
		Job::ExportTheme { package, path } => {
			let bytes = encode_theme(&package)?;
			// Reject invalid images before creating or replacing the user's export.
			let _ = package_background(&package)?;
			let _ = package_cover(&package)?;
			export_theme(&path, &bytes, gate)?;
			Ok(Event::ThemeExported)
		}
		Job::SelectTheme { id } => {
			let parent = root.join("themes");
			let mut background_image = None;
			if let Some(id) = &id {
				valid_id(id)?;
				let stored = read_stored(&parent.join(id).join("package.json"))?;
				if stored.package.manifest.id != *id
					|| stored.package.manifest.kind != ExtensionKind::Theme
					|| parent.join(id).with_extension("disabled").exists()
				{
					return Err("Theme is not installed".into());
				}
				background_image = package_background(&stored.package)?;
				atomic_write(&parent.join("active.json"), id.as_bytes(), gate)?;
			} else {
				remove_file(&parent.join("active.json"))?;
			}
			Ok(Event::ThemeSelected {
				id,
				background_image,
			})
		}
		Job::Load { account } => Ok(Event::Loaded {
			catalog: read_cached_catalog(root),
			starters: starters()?,
			installed: load(root, account.as_deref(), gate)?,
			community: load_community_from_roots(&community_candidate_dirs(root)),
		}),
		Job::ReloadCommunity => Ok(Event::CommunityLoaded(load_community_from_roots(
			&community_candidate_dirs(root),
		))),
		Job::ApplyCommunityTheme {
			theme_rel_path,
			display_name,
			expected_sha256,
		} => {
			let community_root = load_community_from_roots(&community_candidate_dirs(root))
				.root_dir
				.ok_or("community catalog is not available on disk")?;
			apply_community_theme_from(
				root,
				&community_root,
				&theme_rel_path,
				&display_name,
				expected_sha256.as_deref(),
				gate,
			)
			.map(Event::Enabled)
		}
		Job::RefreshCatalog => {
			match download(CATALOG_URL, MAX_CATALOG, gate, Duration::from_secs(15)) {
				Ok(bytes) => cache_catalog(root, &bytes, gate).map(Event::Catalog),
				Err(_) => Ok(Event::Catalog(read_cached_catalog(root).unwrap_or(
					Catalog {
						api_version: extensions::API_VERSION,
						entries: Vec::new(),
					},
				))),
			}
		}
		Job::Preview { id, preview } => {
			let image = load_preview(&preview, gate);
			Ok(Event::Preview { id, image })
		}
		Job::InspectImport { path } => {
			let bytes = read_bounded(&path, MAX_PACKAGE)?;
			let package = extensions::parse_package(&bytes).map_err(|e| e.to_string())?;
			let manifest = package.manifest;
			Ok(Event::Imported {
				source: InstallSource::Local {
					path,
					sha256: digest(&bytes),
					manifest: manifest.clone(),
				},
				manifest,
				download_bytes: bytes.len() as u64,
			})
		}
		Job::Enable {
			source,
			grants,
			account,
		} => enable(root, *source, grants, account.as_deref(), gate).map(Event::Enabled),
		Job::Disable { id, kind, account } => {
			if kind == ExtensionKind::Plugin {
				let _ = disable(&root.join("plugins"), &id, gate);
				let _ = disable(&root.join("proxy-plugins"), &id, gate);
				if let Some(acc) = account.as_deref()
					&& let Ok(key) = account_key(acc)
				{
					let _ = disable(&root.join("accounts").join(key), &id, gate);
				}
			} else {
				let scope = scope(root, kind, account.as_deref())?;
				disable(&scope, &id, gate)?;
			}
			Ok(Event::Disabled(id))
		}
		Job::Invoke {
			id,
			account,
			mut invocation,
		} => {
			let proxy_dir = root.join("proxy-plugins").join(&id);
			let plugin_dir = root.join("plugins").join(&id);
			let directory = if proxy_dir.join("package.json").exists() {
				proxy_dir
			} else if plugin_dir.join("package.json").exists() {
				plugin_dir
			} else {
				scope(
					root,
					ExtensionKind::Plugin,
					(!account.is_empty()).then_some(account.as_str()),
				)?
				.join(&id)
			};
			if directory.with_extension("disabled").exists() {
				return Err("Plugin is disabled".into());
			}
			let stored = read_stored(&directory.join("package.json"))?;
			if stored.package.manifest.id != id
				|| stored.package.manifest.kind != ExtensionKind::Plugin
			{
				return Err("Installed plugin identity changed".into());
			}
			if invocation.selected_message.is_some()
				&& !stored.grants.contains(&Capability::SelectedMessage)
				|| invocation.composer.is_some() && !stored.grants.contains(&Capability::Composer)
				|| invocation.message_event.is_some()
					&& !stored.grants.contains(&Capability::MessageEvents)
				|| invocation.app_event.is_some() && !stored.grants.contains(&Capability::AppEvents)
				|| invocation.menu_target.is_some()
					&& !stored.grants.contains(&Capability::ContextMenus)
			{
				return Err("Plugin access was not granted".into());
			}
			if let Some(app) = &invocation.app {
				let mut granted = stored.package.manifest.clone();
				granted.capabilities.clone_from(&stored.grants);
				app.validate(&granted).map_err(|error| error.to_string())?;
			}
			invocation.storage = if stored.grants.contains(&Capability::Storage)
				&& directory.join("data.json").exists()
			{
				Some(
					String::from_utf8(read_bounded(&directory.join("data.json"), MAX_STORAGE)?)
						.map_err(|_| "Plugin data is invalid")?,
				)
			} else {
				None
			};
			if !trim_extended_input(&mut invocation, extensions::MAX_IO_BYTES) {
				return Err("Plugin input exceeds 256 KiB".into());
			}
			gate.check()?;
			let mut output =
				extensions::invoke(&stored.package, &invocation).map_err(|e| e.to_string())?;
			gate.check()?;
			if output.api_proxy.is_some() && !stored.grants.contains(&Capability::ApiProxy) {
				return Err("API proxy access was not granted".into());
			}
			if output.rich_presence.is_some() && !stored.grants.contains(&Capability::RichPresence)
			{
				return Err("Rich presence access was not granted".into());
			}
			if output.interface_tweaks.is_some()
				&& !stored.grants.contains(&Capability::InterfaceTweaks)
			{
				return Err("Interface tweaks were not granted".into());
			}
			if let Some(data) = output.storage.take() {
				if !stored.grants.contains(&Capability::Storage) || data.len() > MAX_STORAGE {
					return Err("Plugin data exceeds its granted storage budget".into());
				}
				atomic_write(&directory.join("data.json"), data.as_bytes(), gate)?;
			}
			Ok(Event::Invoked { id, output })
		}
		Job::Logout => Ok(Event::LoggedOut),
	}
}

fn read_cached_catalog(root: &Path) -> Option<Catalog> {
	read_bounded(&root.join("catalog.json"), MAX_CATALOG)
		.ok()
		.filter(|bytes| {
			!std::str::from_utf8(bytes)
				.unwrap_or_default()
				.contains("raw.githubusercontent.com/ViceVerse-cz/")
		})
		.and_then(|bytes| extensions::parse_catalog(&bytes).ok())
}

fn cache_catalog(root: &Path, bytes: &[u8], gate: &Gate) -> Result<Catalog, String> {
	let catalog = extensions::parse_catalog(bytes).map_err(|error| error.to_string())?;
	fs::create_dir_all(root).map_err(|_| "Cannot create catalog directory")?;
	atomic_write(&root.join("catalog.json"), bytes, gate)?;
	Ok(catalog)
}

fn matching_bundled_starter<'a>(
	starter: Option<&'a InstallSource>,
	entry: &CatalogEntry,
) -> Option<(&'a [u8], Manifest, String)> {
	let Some(InstallSource::Bundled {
		bytes,
		manifest,
		sha256,
	}) = starter
	else {
		return None;
	};
	if digest(bytes).eq_ignore_ascii_case(&entry.sha256)
		&& sha256.eq_ignore_ascii_case(&entry.sha256)
		&& *manifest == entry.manifest
	{
		Some((*bytes, manifest.clone(), entry.sha256.clone()))
	} else {
		None
	}
}

fn enable(
	root: &Path,
	source: InstallSource,
	grants: Vec<Capability>,
	account: Option<&str>,
	gate: &Gate,
) -> Result<InstalledExtension, String> {
	let (bytes, manifest, sha256, reviewed) = match source {
		InstallSource::Bundled {
			bytes,
			manifest,
			sha256,
		} => (Cow::Borrowed(bytes), manifest, sha256, true),
		InstallSource::Catalog(entry) => {
			if let Some((bytes, manifest, sha256)) = matching_bundled_starter(
				find_bundled_starter(&entry.manifest.id, None).map(|starter| &starter.source),
				&entry,
			) {
				(Cow::Borrowed(bytes), manifest, sha256, true)
			} else {
				let bytes = download(
					&entry.release_url,
					MAX_PACKAGE,
					gate,
					Duration::from_secs(60),
				)?;
				if bytes.len() as u64 != entry.download_bytes {
					return Err("Extension download size changed".into());
				}
				(Cow::Owned(bytes), entry.manifest, entry.sha256, true)
			}
		}
		InstallSource::Local {
			path,
			sha256,
			manifest,
		} => (
			Cow::Owned(read_bounded(&path, MAX_PACKAGE)?),
			manifest,
			sha256,
			false,
		),
	};
	if !digest(&bytes).eq_ignore_ascii_case(&sha256) {
		return Err("Extension package checksum changed; inspect the release again".into());
	}
	let package = extensions::parse_package(&bytes).map_err(|e| e.to_string())?;
	if package.manifest != manifest {
		return Err("Package does not match the reviewed manifest".into());
	}
	if reviewed {
		let path = manifest_scope(root, &package.manifest, account)?
			.join(&package.manifest.id)
			.join("package.json");
		if path.exists() {
			let existing = read_stored(&path)?;
			if existing.local_theme || !existing.reviewed {
				return Err("A catalog update cannot replace a local or imported package".into());
			}
		}
	}
	let stored = Stored {
		local_theme: false,
		package,
		grants,
		reviewed,
		sha256: sha256.to_ascii_lowercase(),
		download_bytes: bytes.len() as u64,
	};
	install_stored(root, stored, account, gate)
}

fn encode_theme(package: &Package) -> Result<Vec<u8>, String> {
	if package.manifest.kind != ExtensionKind::Theme {
		return Err("Theme editor only accepts themes".into());
	}
	package.validate().map_err(|error| error.to_string())?;
	let bytes = serde_json::to_vec(package).map_err(|_| "Cannot encode theme package")?;
	if bytes.len() > MAX_PACKAGE {
		return Err("Theme package exceeds 16 MiB".into());
	}
	Ok(bytes)
}

fn install_stored(
	root: &Path,
	stored: Stored,
	account: Option<&str>,
	gate: &Gate,
) -> Result<InstalledExtension, String> {
	validate_grants(&stored.package.manifest, &stored.grants)?;
	let parent = manifest_scope(root, &stored.package.manifest, account)?;
	let directory = parent.join(&stored.package.manifest.id);
	if parent.with_extension("disabled").exists() {
		let _ = remove_file(&parent.with_extension("disabled"));
	}
	if !directory.exists() && count_directories(&parent)? >= MAX_PER_SCOPE {
		return Err("Disable an extension first; maximum installed extension limit reached".into());
	}
	let updating_theme = stored.reviewed
		&& stored.package.manifest.kind == ExtensionKind::Theme
		&& directory.join("package.json").exists();
	let activate = !updating_theme
		|| read_bounded(&parent.join("active.json"), 64)
			.is_ok_and(|id| id == stored.package.manifest.id.as_bytes());
	let mut summary = stored.summary(gate, activation_storage(&stored, &directory)?, true);
	summary.active_theme = stored.package.manifest.kind == ExtensionKind::Theme && activate;
	if !activate {
		summary.background_image = None;
	}
	if let Some(error) = &summary.error {
		return Err(error.clone());
	}
	let record = serde_json::to_vec(&stored).map_err(|_| "Cannot encode extension package")?;
	if record.len() > MAX_RECORD {
		return Err("Extension package exceeds storage budget".into());
	}
	gate.check()?;
	fs::create_dir_all(&directory).map_err(|_| "Cannot create extension directory")?;
	atomic_write(&directory.join("package.json"), &record, gate)?;
	remove_file(&directory.with_extension("disabled"))?;
	if stored.package.manifest.kind == ExtensionKind::Theme && activate {
		atomic_write(
			&parent.join("active.json"),
			stored.package.manifest.id.as_bytes(),
			gate,
		)?;
	}
	Ok(summary)
}

fn validate_grants(manifest: &Manifest, grants: &[Capability]) -> Result<(), String> {
	if grants.len() != manifest.capabilities.len()
		|| manifest
			.capabilities
			.iter()
			.any(|cap| !grants.contains(cap))
	{
		return Err("Confirm every requested capability before enabling this extension".into());
	}
	Ok(())
}

fn is_proxy(manifest: &Manifest) -> bool {
	manifest.capabilities.contains(&Capability::ApiProxy)
}
fn manifest_scope(
	root: &Path,
	manifest: &Manifest,
	account: Option<&str>,
) -> Result<PathBuf, String> {
	manifest.validate().map_err(|error| error.to_string())?;
	if is_proxy(manifest) {
		return Ok(root.join("proxy-plugins"));
	}
	scope(root, manifest.kind, account)
}

fn scope(root: &Path, kind: ExtensionKind, _account: Option<&str>) -> Result<PathBuf, String> {
	match kind {
		ExtensionKind::Theme => Ok(root.join("themes")),
		ExtensionKind::Plugin => Ok(root.join("plugins")),
	}
}

fn account_key(account: &str) -> Result<String, String> {
	if account.is_empty() || account.len() > 128 {
		return Err("Invalid extension account scope".into());
	}
	Ok(digest(account.as_bytes()))
}

fn valid_id(id: &str) -> Result<(), String> {
	if !extensions::valid_id(id) {
		return Err("Invalid extension identifier".into());
	}
	Ok(())
}

fn copy_legacy_packages(src_dir: &Path, dst_parent: &Path) {
	let Ok(entries) = fs::read_dir(src_dir) else {
		return;
	};
	for entry in entries.flatten() {
		let src = entry.path();
		if src.is_dir() && src.join("package.json").exists() {
			let dst = dst_parent.join(entry.file_name());
			if !dst.exists() {
				let _ = fs::create_dir_all(&dst);
				let _ = fs::copy(src.join("package.json"), dst.join("package.json"));
				if src.join("data.json").exists() {
					let _ = fs::copy(src.join("data.json"), dst.join("data.json"));
				}
			}
		}
	}
}

/// Migrates any previously installed plugins/themes from legacy account directories or
/// `.MashCord-development` / `mashcord` folders into `.MashCord/extensions/{plugins,themes}`.
fn migrate_legacy_extensions(root: &Path) {
	let target_plugins = root.join("plugins");
	let target_themes = root.join("themes");
	let _ = fs::create_dir_all(&target_plugins);
	let _ = fs::create_dir_all(&target_themes);

	if let Ok(accounts) = fs::read_dir(root.join("accounts")) {
		for acc in accounts.flatten() {
			if let Ok(plugins) = fs::read_dir(acc.path()) {
				for entry in plugins.flatten() {
					let src = entry.path();
					if src.is_dir() && src.join("package.json").exists() {
						let dst = target_plugins.join(entry.file_name());
						if !dst.exists() {
							let _ = fs::rename(&src, &dst);
						}
					}
				}
			}
		}
	}

	if let Some(config_parent) = root.parent().and_then(Path::parent) {
		for legacy_name in [".MashCord-development", "mashcord"] {
			let legacy_ext = config_parent.join(legacy_name).join("extensions");
			if !legacy_ext.exists() || legacy_ext == root {
				continue;
			}
			copy_legacy_packages(&legacy_ext.join("themes"), &target_themes);
			copy_legacy_packages(&legacy_ext.join("plugins"), &target_plugins);
			if !target_themes.join("active.json").exists()
				&& legacy_ext.join("themes").join("active.json").exists()
			{
				let _ = fs::copy(
					legacy_ext.join("themes").join("active.json"),
					target_themes.join("active.json"),
				);
			}
			if let Ok(accounts) = fs::read_dir(legacy_ext.join("accounts")) {
				for acc in accounts.flatten() {
					copy_legacy_packages(&acc.path(), &target_plugins);
				}
			}
		}
	}
}

/// Automatically imports standalone `.theme.css`, `.plugin.js`, or `.mashcord-extension` files
/// placed inside `.MashCord/themes` or `.MashCord/plugins`.
fn auto_import_drop_folders(root: &Path, account: Option<&str>, gate: &Gate) {
	let mut drop_dirs = vec![root.join("themes"), root.join("plugins")];
	if let Some(data_root) = root.parent() {
		drop_dirs.push(data_root.join("themes"));
		drop_dirs.push(data_root.join("plugins"));
	}
	let saved_active = read_bounded(&root.join("themes").join("active.json"), 64).ok();
	for dir in drop_dirs {
		let Ok(entries) = fs::read_dir(&dir) else {
			continue;
		};
		for entry in entries.take(MAX_PER_SCOPE * 2).flatten() {
			let path = entry.path();
			let ext = path
				.extension()
				.and_then(|e| e.to_str())
				.unwrap_or_default()
				.to_ascii_lowercase();
			if !matches!(
				ext.as_str(),
				"css" | "js" | "ts" | "tsx" | "mashcord-extension"
			) {
				continue;
			}
			let Ok(bytes) = read_bounded(&path, MAX_PACKAGE) else {
				continue;
			};
			let Ok(package) = extensions::parse_package(&bytes) else {
				continue;
			};
			let Ok(target_parent) = manifest_scope(root, &package.manifest, account) else {
				continue;
			};
			if target_parent
				.join(&package.manifest.id)
				.join("package.json")
				.exists()
			{
				continue;
			}
			let grants = package.manifest.capabilities.clone();
			let stored = Stored {
				local_theme: package.manifest.kind == ExtensionKind::Theme,
				package,
				grants,
				reviewed: false,
				sha256: digest(&bytes),
				download_bytes: bytes.len() as u64,
			};
			let _ = install_stored(root, stored, account, gate);
		}
	}
	if let Some(active) = saved_active {
		let _ = atomic_write(&root.join("themes").join("active.json"), &active, gate);
	}
}

/// Loads every installed theme and plugin for the account, retrying unfinished cleanup and
/// recording a per-extension error instead of failing the whole load.
fn load(
	root: &Path,
	account: Option<&str>,
	gate: &Gate,
) -> Result<Vec<InstalledExtension>, String> {
	migrate_legacy_extensions(root);
	auto_import_drop_folders(root, account, gate);
	let scopes = [
		(root.join("themes"), ExtensionKind::Theme),
		(root.join("proxy-plugins"), ExtensionKind::Plugin),
		(root.join("plugins"), ExtensionKind::Plugin),
	];
	let mut installed = Vec::new();
	for (parent, kind) in scopes {
		let cleanup_error = cleanup(&parent, MAX_PER_SCOPE, gate).err();
		let mut active_theme = None;
		if kind == ExtensionKind::Theme
			&& parent.join("active.json").exists()
			&& let Ok(bytes) = read_bounded(&parent.join("active.json"), 64)
			&& let Ok(active) = String::from_utf8(bytes)
		{
			let active = active.trim().to_owned();
			if valid_id(&active).is_ok() {
				active_theme = Some(active);
			}
		}
		if !parent.exists() {
			continue;
		}
		for entry in fs::read_dir(&parent)
			.map_err(|_| "Cannot read extensions")?
			.take(MAX_PER_SCOPE * 4 + 1)
		{
			let entry = entry.map_err(|_| "Cannot read extension entry")?;
			if entry
				.file_type()
				.map_err(|_| "Cannot read extension entry")?
				.is_dir()
			{
				if installed.len() >= MAX_PER_SCOPE * 3 {
					break;
				}
				let id = entry.file_name().to_string_lossy().into_owned();
				if valid_id(&id).is_err() {
					continue;
				}
				let package_path = entry.path().join("package.json");
				if !package_path.exists() {
					let _ = remove_owned_directory(&entry.path());
					continue;
				}
				let stored = read_stored(&package_path).and_then(|mut stored| {
					if entry.path().with_extension("disabled").exists() {
						return Err(cleanup_error.clone().unwrap_or_else(|| {
							"Extension is disabled; cleanup needs retrying".into()
						}));
					}
					if stored.package.manifest.id != id || stored.package.manifest.kind != kind {
						return Err("Installed extension identity changed".into());
					}
					if !stored.local_theme
						&& let Some(InstallSource::Bundled { bytes, sha256, .. }) =
							find_bundled_starter(&id, Some(kind)).map(|starter| &starter.source)
						&& !stored.sha256.eq_ignore_ascii_case(sha256)
						&& let Ok(package) = extensions::parse_package(bytes)
					{
						stored.grants.clone_from(&package.manifest.capabilities);
						stored.package = package;
						stored.sha256 = sha256.to_ascii_lowercase();
						stored.download_bytes = bytes.len() as u64;
						if let Ok(record) = serde_json::to_vec(&stored)
							&& record.len() <= MAX_RECORD
						{
							let _ = atomic_write(&package_path, &record, gate);
						}
					}
					Ok(stored)
				});
				let _ = remove_file(&entry.path().join("package.partial"));
				let _ = remove_file(&entry.path().join("data.partial"));
				let Ok(stored) = stored else {
					let _ = remove_owned_directory(&entry.path());
					continue;
				};
				let is_active =
					kind == ExtensionKind::Theme && active_theme.as_deref() == Some(id.as_str());
				installed.push(match activation_storage(&stored, &entry.path()) {
					Ok(storage) => {
						let mut summary = stored.summary(gate, storage, is_active);
						summary.active_theme = is_active;
						summary
					}
					Err(error) => {
						let mut summary = stored.summary(gate, None, false);
						summary.theme = None;
						summary.preserve_deleted_messages = false;
						summary.image_sharing = false;
						summary.rich_presence = None;
						summary.interface_tweaks.clear();
						summary.error = Some(error);
						summary
					}
				});
			}
		}
	}
	Ok(installed)
}

fn activation_storage(stored: &Stored, directory: &Path) -> Result<Option<String>, String> {
	let path = directory.join("data.json");
	if stored.grants.contains(&Capability::Storage) && path.exists() {
		String::from_utf8(read_bounded(&path, MAX_STORAGE)?)
			.map(Some)
			.map_err(|_| "Plugin data is invalid".into())
	} else {
		Ok(None)
	}
}

fn read_stored(path: &Path) -> Result<Stored, String> {
	let bytes = read_bounded(path, MAX_RECORD)?;
	let stored: Stored =
		serde_json::from_slice(&bytes).map_err(|_| "Installed extension metadata is invalid")?;
	if stored.sha256.len() != 64
		|| !stored.sha256.bytes().all(|b| b.is_ascii_hexdigit())
		|| stored.download_bytes == 0
		|| stored.download_bytes > MAX_PACKAGE as u64
	{
		return Err("Installed extension fingerprint is invalid".into());
	}
	stored.package.validate().map_err(|e| e.to_string())?;
	validate_grants(&stored.package.manifest, &stored.grants)?;
	Ok(stored)
}

fn disable(parent: &Path, id: &str, gate: &Gate) -> Result<(), String> {
	valid_id(id)?;
	if !parent.exists() {
		return Ok(());
	}
	let directory = parent.join(id);
	atomic_write(&directory.with_extension("disabled"), b"", gate)?;
	remove_owned_directory(&directory)?;
	if parent.join("active.json").exists()
		&& read_bounded(&parent.join("active.json"), 64)? == id.as_bytes()
	{
		remove_file(&parent.join("active.json"))?;
	}
	remove_file(&directory.with_extension("disabled"))
}

fn cleanup(parent: &Path, max: usize, gate: &Gate) -> Result<(), String> {
	if !parent.exists() {
		return Ok(());
	}
	for entry in fs::read_dir(parent)
		.map_err(|_| "Cannot inspect extension cleanup")?
		.take(max * 4 + 1)
	{
		gate.check()?;
		let entry = entry.map_err(|_| "Cannot inspect extension cleanup")?;
		if entry
			.path()
			.extension()
			.is_some_and(|extension| extension == "disabled")
		{
			let id = entry
				.path()
				.file_stem()
				.ok_or("Invalid cleanup marker")?
				.to_string_lossy()
				.into_owned();
			valid_id(&id)?;
			remove_owned_directory(&parent.join(&id))?;
			remove_file(&entry.path())?;
		} else if entry
			.path()
			.extension()
			.is_some_and(|extension| extension == "partial")
		{
			remove_file(&entry.path())?;
		}
	}
	Ok(())
}

fn count_directories(path: &Path) -> Result<usize, String> {
	if !path.exists() {
		return Ok(0);
	}
	let mut count = 0;
	for entry in fs::read_dir(path)
		.map_err(|_| "Cannot inspect extension budget")?
		.take(MAX_PER_SCOPE * 4 + 1)
	{
		if entry
			.map_err(|_| "Cannot inspect extension budget")?
			.file_type()
			.map_err(|_| "Cannot inspect extension budget")?
			.is_dir()
		{
			count += 1;
		}
	}
	Ok(count)
}

fn read_bounded(path: &Path, limit: usize) -> Result<Vec<u8>, String> {
	let file = File::open(path).map_err(|_| "Cannot read extension file")?;
	if !file
		.metadata()
		.map_err(|_| "Cannot inspect extension file")?
		.is_file()
	{
		return Err("Extension package must be a regular file".into());
	}
	let mut bytes = Vec::new();
	file.take(limit as u64 + 1)
		.read_to_end(&mut bytes)
		.map_err(|_| "Cannot read extension file")?;
	if bytes.len() > limit {
		return Err("Extension file exceeds its byte budget".into());
	}
	Ok(bytes)
}

fn export_theme(path: &Path, bytes: &[u8], gate: &Gate) -> Result<(), String> {
	gate.check()?;
	let mut nonce = [0; 16];
	getrandom::fill(&mut nonce).map_err(|_| "Cannot prepare theme export")?;
	let temporary = path.with_extension(format!("{}.partial", digest(&nonce)));
	let mut file = OpenOptions::new()
		.write(true)
		.create_new(true)
		.open(&temporary)
		.map_err(|_| "Cannot create theme export")?;
	let result = (|| {
		file.write_all(bytes)
			.map_err(|_| "Cannot write theme export")?;
		file.sync_all().map_err(|_| "Cannot finish theme export")?;
		drop(file);
		gate.check()?;
		fs::rename(&temporary, path).map_err(|_| "Cannot replace theme export".to_owned())
	})();
	if result.is_err() {
		let _ = remove_file(&temporary);
	}
	result
}

fn atomic_write(path: &Path, bytes: &[u8], gate: &Gate) -> Result<(), String> {
	gate.check()?;
	let temporary = path.with_extension("partial");
	let result: Result<(), String> = (|| {
		let mut options = OpenOptions::new();
		options.write(true).create(true).truncate(true);
		#[cfg(unix)]
		{
			use std::os::unix::fs::OpenOptionsExt;
			options.mode(0o600);
		}
		let mut file = options
			.open(&temporary)
			.map_err(|_| "Cannot write extension data")?;
		file.write_all(bytes)
			.map_err(|_| "Cannot write extension data")?;
		file.sync_all()
			.map_err(|_| "Cannot finish extension data")?;
		drop(file);
		gate.check()?;
		fs::rename(&temporary, path).map_err(|_| "Cannot replace extension data".to_owned())
	})();
	if result.is_err() {
		let _ = remove_file(&temporary);
	}
	result
}

fn remove_file(path: &Path) -> Result<(), String> {
	match fs::remove_file(path) {
		Ok(()) => Ok(()),
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
		Err(_) => Err("Extension cleanup failed; retry or reopen Extensions".into()),
	}
}

fn remove_owned_directory(path: &Path) -> Result<(), String> {
	match fs::symlink_metadata(path) {
		Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
		Err(_) => return Err("Cannot inspect extension cleanup path".into()),
		Ok(metadata) if metadata.file_type().is_symlink() => {
			return Err("Extension directory cannot be a symbolic link".into());
		}
		Ok(_) => {}
	}
	fs::remove_dir_all(path).map_err(|_| "Extension cleanup failed; it will retry on launch".into())
}

fn load_preview(preview: &Preview, gate: &Gate) -> Option<eframe::egui::ColorImage> {
	gate.check().ok()?;
	preview.validate().ok()?;
	let bytes = if let Some(bytes) = cached_preview(&preview.sha256) {
		bytes
	} else {
		download(
			&preview.url,
			preview.download_bytes as usize,
			gate,
			Duration::from_secs(5),
		)
		.ok()?
	};
	gate.check().ok()?;
	let image = decode_preview(&bytes, preview)?;
	gate.check().ok()?;
	remember_preview(&preview.sha256, bytes);
	Some(image)
}

// Verified thumbnail bytes from this session: at most 32 previews or 4 MiB, whichever
// fills first. Scrolling the gallery re-decodes instead of re-downloading.
const MAX_CACHED_PREVIEWS: usize = 32;
const MAX_CACHED_PREVIEW_BYTES: usize = 4 * 1024 * 1024;
static PREVIEW_CACHE: std::sync::Mutex<VecDeque<(String, Vec<u8>)>> =
	std::sync::Mutex::new(VecDeque::new());

fn cached_preview(sha256: &str) -> Option<Vec<u8>> {
	let mut cache = PREVIEW_CACHE.lock().ok()?;
	let index = cache
		.iter()
		.position(|(hash, _)| hash.eq_ignore_ascii_case(sha256))?;
	// Most recently used previews move to the back so eviction drops stale ones first.
	let entry = cache.remove(index)?;
	let bytes = entry.1.clone();
	cache.push_back(entry);
	Some(bytes)
}

fn remember_preview(sha256: &str, bytes: Vec<u8>) {
	if bytes.is_empty() || bytes.len() > extensions::MAX_PREVIEW_BYTES {
		return;
	}
	let Ok(mut cache) = PREVIEW_CACHE.lock() else {
		return;
	};
	cache.retain(|(hash, _)| !hash.eq_ignore_ascii_case(sha256));
	cache.push_back((sha256.to_ascii_lowercase(), bytes));
	while cache.len() > MAX_CACHED_PREVIEWS
		|| cache.iter().map(|(_, bytes)| bytes.len()).sum::<usize>() > MAX_CACHED_PREVIEW_BYTES
	{
		cache.pop_front();
	}
}

pub fn read_background(path: &Path) -> Result<(Vec<u8>, ui::design::ThemeBackground), String> {
	let bytes = read_bounded(path, extensions::MAX_BACKGROUND_BYTES)?;
	let image = decode_background(&bytes)?;
	Ok((bytes, image))
}

pub fn read_cover(path: &Path) -> Result<(Vec<u8>, eframe::egui::ColorImage), String> {
	let bytes = read_bounded(path, extensions::MAX_BACKGROUND_BYTES)?;
	let image = decode_cover(&bytes)?;
	Ok((bytes, image))
}

fn into_color_image(image: image::DynamicImage) -> eframe::egui::ColorImage {
	rgba_to_color_image(&image.into_rgba8())
}

fn rgba_to_color_image(image: &image::RgbaImage) -> eframe::egui::ColorImage {
	eframe::egui::ColorImage::from_rgba_unmultiplied(
		[image.width() as usize, image.height() as usize],
		image.as_raw(),
	)
}

fn decode_cover(bytes: &[u8]) -> Result<eframe::egui::ColorImage, String> {
	if bytes.len() > extensions::MAX_BACKGROUND_BYTES {
		return Err("Cover image exceeds 2 MiB".into());
	}
	let image = decode_static_image(bytes, 4_000_000)
		.ok_or("Choose a static PNG or JPEG within 4096 pixels per edge and 4 million pixels")?
		.thumbnail(640, 360);
	Ok(into_color_image(image))
}

fn package_cover(package: &Package) -> Result<Option<Arc<eframe::egui::ColorImage>>, String> {
	if package.cover_image.is_empty() {
		Ok(None)
	} else {
		decode_cover(&package.cover_image).map(|image| Some(Arc::new(image)))
	}
}

const MAX_ANIMATED_BG_EDGE: u32 = 1280;
const MAX_ANIMATED_BG_FRAMES: usize = 60;
const MAX_ANIMATED_BG_SOURCE_FRAMES: usize = 600;
const MAX_ANIMATED_BG_BYTES: usize = 56 * 1024 * 1024;
const ANIMATED_BG_DEADLINE: Duration = Duration::from_secs(3);

/// Detects whether a PNG contains an `acTL` animation control chunk before `IDAT`.
fn png_has_actl(bytes: &[u8]) -> bool {
	let Some(mut chunks) = bytes.strip_prefix(b"\x89PNG\r\n\x1a\n") else {
		return false;
	};
	while let [a, b, c, d, kind @ ..] = chunks
		&& kind.len() >= 8
	{
		let length = u32::from_be_bytes([*a, *b, *c, *d]) as usize;
		let (name, data) = kind.split_at(4);
		match name {
			b"acTL" => return true,
			b"IDAT" => return false,
			_ => match length.checked_add(4).and_then(|skip| data.get(skip..)) {
				Some(rest) => chunks = rest,
				None => return false,
			},
		}
	}
	false
}

fn resize_bg_frame(image: image::RgbaImage, fit: u32) -> image::RgbaImage {
	if image.width() <= fit && image.height() <= fit {
		return image;
	}
	image::DynamicImage::ImageRgba8(image)
		.resize(fit, fit, image::imageops::FilterType::Triangle)
		.into_rgba8()
}

fn decode_animated_background(
	bytes: &[u8],
	format: image::ImageFormat,
) -> Option<ui::design::ThemeBackground> {
	use image::{AnimationDecoder, ImageDecoder};
	let mut limits = image::Limits::default();
	limits.max_image_width = Some(4096);
	limits.max_image_height = Some(4096);
	limits.max_alloc = Some(32 * 1024 * 1024);

	let mut fit = MAX_ANIMATED_BG_EDGE;
	let mut shrinks = 3u8;
	let started = std::time::Instant::now();
	'decode: loop {
		let frames_iter: image::Frames<'_> = match format {
			image::ImageFormat::WebP => {
				let mut decoder = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes)).ok()?;
				if !decoder.has_animation() {
					return None;
				}
				let (w, h) = decoder.dimensions();
				if w == 0
					|| h == 0 || w > 4096
					|| h > 4096 || u64::from(w) * u64::from(h) > 4_000_000
				{
					return None;
				}
				decoder.set_limits(limits.clone()).ok()?;
				decoder.into_frames()
			}
			image::ImageFormat::Gif => {
				let mut decoder = image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).ok()?;
				let (w, h) = decoder.dimensions();
				if w == 0
					|| h == 0 || w > 4096
					|| h > 4096 || u64::from(w) * u64::from(h) > 4_000_000
				{
					return None;
				}
				decoder.set_limits(limits.clone()).ok()?;
				decoder.into_frames()
			}
			image::ImageFormat::Png if png_has_actl(bytes) => {
				let mut decoder = image::codecs::png::PngDecoder::new(Cursor::new(bytes)).ok()?;
				let (w, h) = decoder.dimensions();
				if w == 0
					|| h == 0 || w > 4096
					|| h > 4096 || u64::from(w) * u64::from(h) > 4_000_000
				{
					return None;
				}
				decoder.set_limits(limits.clone()).ok()?;
				decoder.apng().ok()?.into_frames()
			}
			_ => return None,
		};

		let mut frames: ui::GifFrames = Vec::new();
		let mut total = 0usize;
		let mut stride = 1usize;
		for (index, frame) in frames_iter.enumerate() {
			if index == MAX_ANIMATED_BG_SOURCE_FRAMES
				|| (frames.len() >= 2 && started.elapsed() > ANIMATED_BG_DEADLINE)
			{
				break;
			}
			let frame = frame.ok()?;
			let (numerator, denominator) = frame.delay().numer_denom_ms();
			let delay = Duration::from_millis(
				(u64::from(numerator) / u64::from(denominator.max(1))).clamp(20, 10_000),
			);
			if !index.is_multiple_of(stride) {
				if let Some(last) = frames.last_mut() {
					last.0 = last.0.saturating_add(delay);
				}
				continue;
			}
			let image = resize_bg_frame(frame.into_buffer(), fit);
			let frame_bytes = image.width() as usize * image.height() as usize * 4;
			if total.saturating_add(frame_bytes) > MAX_ANIMATED_BG_BYTES && shrinks > 0 {
				shrinks -= 1;
				fit = ((fit as f32 * 0.707) as u32).max(320);
				continue 'decode;
			}
			if frames.len() >= MAX_ANIMATED_BG_FRAMES
				|| total.saturating_add(frame_bytes) > MAX_ANIMATED_BG_BYTES
			{
				frames = frames
					.chunks(2)
					.map(|pair| {
						(
							pair.iter().map(|(delay, _)| *delay).sum(),
							pair[0].1.clone(),
						)
					})
					.collect();
				total = frames
					.iter()
					.map(|(_, image)| image.pixels().len() * 4)
					.sum();
				stride *= 2;
				if total.saturating_add(frame_bytes) > MAX_ANIMATED_BG_BYTES {
					continue;
				}
			}
			total = total.saturating_add(frame_bytes);
			frames.push((delay, Arc::new(rgba_to_color_image(&image))));
		}
		return match frames.len() {
			0 => None,
			1 => Some(ui::design::ThemeBackground::Static(frames.remove(0).1)),
			_ => Some(ui::design::ThemeBackground::Animated(Arc::new(frames))),
		};
	}
}

pub fn decode_background(bytes: &[u8]) -> Result<ui::design::ThemeBackground, String> {
	if bytes.len() > extensions::MAX_BACKGROUND_BYTES {
		return Err("Background image exceeds 2 MiB".into());
	}
	let format = image::guess_format(bytes).map_err(
		|_| "Choose a PNG, JPEG, WebP, or GIF within 4096 pixels per edge and 4 million pixels",
	)?;
	if matches!(
		format,
		image::ImageFormat::WebP | image::ImageFormat::Gif | image::ImageFormat::Png
	) && let Some(animated) = decode_animated_background(bytes, format)
	{
		return Ok(animated);
	}
	let image = decode_bounded_image(bytes, 4_000_000, true).ok_or(
		"Choose a PNG, JPEG, WebP, or GIF within 4096 pixels per edge and 4 million pixels",
	)?;
	Ok(ui::design::ThemeBackground::Static(Arc::new(
		into_color_image(image),
	)))
}

fn package_background(package: &Package) -> Result<Option<ui::design::ThemeBackground>, String> {
	if package.background_image.is_empty() {
		Ok(None)
	} else {
		decode_background(&package.background_image).map(Some)
	}
}

fn decode_static_image(bytes: &[u8], max_pixels: u64) -> Option<image::DynamicImage> {
	decode_bounded_image(bytes, max_pixels, false)
}

fn decode_bounded_image(
	bytes: &[u8],
	max_pixels: u64,
	allow_webp_gif: bool,
) -> Option<image::DynamicImage> {
	use image::ImageDecoder;
	let format = image::guess_format(bytes).ok()?;
	let allowed = matches!(format, image::ImageFormat::Png | image::ImageFormat::Jpeg)
		|| (allow_webp_gif && matches!(format, image::ImageFormat::WebP | image::ImageFormat::Gif));
	if !allowed {
		return None;
	}
	let mut reader = image::ImageReader::with_format(Cursor::new(bytes), format);
	let mut limits = image::Limits::default();
	limits.max_image_width = Some(4096);
	limits.max_image_height = Some(4096);
	limits.max_alloc = Some(32 * 1024 * 1024);
	reader.limits(limits);
	let decoder = reader.into_decoder().ok()?;
	let (width, height) = decoder.dimensions();
	if width == 0
		|| height == 0
		|| width > 4096
		|| height > 4096
		|| u64::from(width) * u64::from(height) > max_pixels
		|| decoder.total_bytes() > 32 * 1024 * 1024
	{
		return None;
	}
	image::DynamicImage::from_decoder(decoder).ok()
}

fn decode_preview(bytes: &[u8], preview: &Preview) -> Option<eframe::egui::ColorImage> {
	if bytes.len() > extensions::MAX_PREVIEW_BYTES
		|| bytes.len() as u64 != preview.download_bytes
		|| !digest(bytes).eq_ignore_ascii_case(&preview.sha256)
	{
		return None;
	}
	let mut image = decode_static_image(bytes, 4 * 1024 * 1024)?;
	if image.width() > 640 || image.height() > 360 {
		image = image.thumbnail(640, 360);
	}
	Some(into_color_image(image))
}

fn community_candidate_dirs(root: &Path) -> Vec<PathBuf> {
	let mut dirs = Vec::with_capacity(4);
	if let Ok(exe) = std::env::current_exe()
		&& let Some(exe_dir) = exe.parent()
	{
		dirs.push(exe_dir.join("extensions").join("community"));
	}
	if let Ok(cwd) = std::env::current_dir() {
		dirs.push(cwd.join("extensions").join("community"));
		dirs.push(cwd.join("MashCord").join("extensions").join("community"));
	}
	if let Some(app_data_dir) = root.parent() {
		dirs.push(app_data_dir.join("community"));
	}
	dirs
}

fn parse_community_index(bytes: &[u8]) -> Result<CommunityIndex, String> {
	if bytes.len() > MAX_COMMUNITY_INDEX {
		return Err("community index exceeds 16 MiB".into());
	}
	let index: CommunityIndex =
		serde_json::from_slice(bytes).map_err(|_| "community index JSON is invalid")?;
	if index.schema_version != 1 {
		return Err("unsupported community index schema version".into());
	}
	if index.entries.len() > MAX_COMMUNITY_ENTRIES {
		return Err("community index exceeds entry limit".into());
	}
	Ok(index)
}

fn load_community_from_roots(candidates: &[PathBuf]) -> CommunityCatalogState {
	let mut last_error = None;
	for dir in candidates {
		let index_path = dir.join("index.json");
		if !index_path.exists() {
			continue;
		}
		match read_bounded(&index_path, MAX_COMMUNITY_INDEX)
			.and_then(|bytes| parse_community_index(&bytes))
		{
			Ok(index) => {
				return CommunityCatalogState {
					root_dir: Some(dir.clone()),
					index: Some(index),
					loading: false,
					error: None,
				};
			}
			Err(err) => {
				last_error = Some(err);
			}
		}
	}
	CommunityCatalogState {
		root_dir: None,
		index: None,
		loading: false,
		error: last_error,
	}
}

fn validate_community_theme_rel_path(theme_rel_path: &str) -> Result<(), String> {
	if theme_rel_path.is_empty() || theme_rel_path.len() > 1024 || theme_rel_path.contains('\0') {
		return Err("invalid community theme path".into());
	}
	if theme_rel_path.starts_with('/')
		|| theme_rel_path.starts_with('\\')
		|| theme_rel_path.as_bytes().get(1) == Some(&b':')
	{
		return Err("community theme path must be relative".into());
	}
	let rel = Path::new(theme_rel_path);
	if rel.is_absolute() {
		return Err("community theme path must be relative".into());
	}
	let mut saw_normal = false;
	for component in rel.components() {
		match component {
			std::path::Component::Normal(_) => saw_normal = true,
			std::path::Component::CurDir => {}
			std::path::Component::ParentDir
			| std::path::Component::RootDir
			| std::path::Component::Prefix(_) => {
				return Err("community theme path escapes community directory".into());
			}
		}
	}
	if !saw_normal {
		return Err("community theme path must point to a file".into());
	}
	Ok(())
}

fn resolve_community_theme_path(root_dir: &Path, theme_rel_path: &str) -> Result<PathBuf, String> {
	validate_community_theme_rel_path(theme_rel_path)?;
	let canonical_root =
		fs::canonicalize(root_dir).map_err(|_| "community directory is not available")?;
	let canonical_target = fs::canonicalize(canonical_root.join(theme_rel_path))
		.map_err(|_| "community theme file does not exist")?;
	if !canonical_target.starts_with(&canonical_root) {
		return Err("community theme path escapes community directory".into());
	}
	if !fs::metadata(&canonical_target)
		.map_err(|_| "cannot inspect community theme file")?
		.is_file()
	{
		return Err("community theme path must be a regular file".into());
	}
	Ok(canonical_target)
}

fn sanitize_community_display_name(display_name: &str) -> Option<String> {
	let cleaned: String = display_name.chars().filter(|ch| !ch.is_control()).collect();
	let trimmed = cleaned.trim();
	if trimmed.is_empty() {
		return None;
	}
	let mut end = trimmed.len().min(128);
	while !trimmed.is_char_boundary(end) {
		end -= 1;
	}
	let slice = trimmed[..end].trim();
	(!slice.is_empty()).then(|| slice.to_owned())
}

fn apply_community_theme_from(
	root: &Path,
	community_root: &Path,
	theme_rel_path: &str,
	display_name: &str,
	expected_sha256: Option<&str>,
	gate: &Gate,
) -> Result<InstalledExtension, String> {
	let target = resolve_community_theme_path(community_root, theme_rel_path)?;
	let bytes = read_bounded(&target, MAX_COMMUNITY_THEME)?;
	let actual_sha256 = digest(&bytes);
	if let Some(expected) = expected_sha256 {
		if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
			return Err("invalid community theme checksum".into());
		}
		if !actual_sha256.eq_ignore_ascii_case(expected) {
			return Err("community theme checksum mismatch".into());
		}
	}
	let mut package =
		extensions::compat::parse_external_package(&bytes).map_err(|e| e.to_string())?;
	if package.manifest.kind != ExtensionKind::Theme {
		return Err("community theme file did not parse as a theme".into());
	}
	if let Some(name) = sanitize_community_display_name(display_name) {
		package.manifest.name = name;
	}
	package.validate().map_err(|e| e.to_string())?;
	let stored = Stored {
		local_theme: true,
		package,
		grants: Vec::new(),
		reviewed: false,
		sha256: actual_sha256,
		download_bytes: bytes.len() as u64,
	};
	install_stored(root, stored, None, gate)
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
	digest(bytes)
}

fn digest(bytes: &[u8]) -> String {
	format!("{:x}", Sha256::digest(bytes))
}

fn download(raw: &str, limit: usize, gate: &Gate, timeout: Duration) -> Result<Vec<u8>, String> {
	tokio::runtime::Builder::new_current_thread()
		.enable_all()
		.build()
		.map_err(|_| "Extension downloader unavailable")?
		.block_on(async {
			let cancelled = gate.wake_cancel.notified();
			tokio::pin!(cancelled);
			cancelled.as_mut().enable();
			gate.check()?;
			tokio::select! {
				biased;
				_ = cancelled => Err("Extension operation cancelled".into()),
				result = tokio::time::timeout(timeout, download_https(raw, limit, gate)) => result.map_err(|_| "Extension download timed out")?,
			}
		})
}

async fn download_https(raw: &str, limit: usize, gate: &Gate) -> Result<Vec<u8>, String> {
	let mut url = url::Url::parse(raw).map_err(|_| "Invalid extension download URL")?;
	for _ in 0..6 {
		gate.check()?;
		let host = url.host_str().ok_or("Invalid extension download host")?;
		if url.scheme() != "https"
			|| !url.username().is_empty()
			|| url.password().is_some()
			|| url.port_or_known_default() != Some(443)
			|| !host.contains('.')
		{
			return Err("Extensions require credential-free public HTTPS URLs".into());
		}
		let addresses: Vec<_> = tokio::net::lookup_host((host, 443))
			.await
			.map_err(|_| "Extension download DNS failed")?
			.take(16)
			.collect();
		if addresses.is_empty() || addresses.iter().any(|address| !public_ip(address.ip())) {
			return Err("Extension downloads cannot access private networks".into());
		}
		// Pin the validated DNS result; redirects receive a fresh validation and client.
		let client = wreq::Client::builder()
			.no_proxy()
			.no_gzip()
			.redirect(wreq::redirect::Policy::none())
			.resolve_to_addrs(host.to_owned(), addresses.iter().copied())
			.timeout(Duration::from_secs(30))
			.build()
			.map_err(|_| "Extension downloader unavailable")?;
		let response = client
			.get(url.as_str())
			.header(wreq::header::ACCEPT_ENCODING, "identity")
			.send()
			.await
			.map_err(|_| "Extension download failed")?;
		if response.status().is_redirection() {
			let location = response
				.headers()
				.get(wreq::header::LOCATION)
				.and_then(|v| v.to_str().ok())
				.ok_or("Invalid extension redirect")?;
			url = url
				.join(location)
				.map_err(|_| "Invalid extension redirect")?;
			continue;
		}
		if response.status() != wreq::StatusCode::OK {
			return Err(
				"Extension download unavailable; refresh the catalog or use a local package".into(),
			);
		}
		if response
			.content_length()
			.is_some_and(|size| size > limit as u64)
			|| response
				.headers()
				.get(wreq::header::CONTENT_ENCODING)
				.is_some_and(|encoding| encoding != "identity")
		{
			return Err("Extension download size or encoding is unsupported".into());
		}
		let mut bytes = Vec::new();
		let mut response_body = std::pin::pin!(response.bytes_stream());
		while let Some(chunk) = futures_util::StreamExt::next(&mut response_body)
			.await
			.transpose()
			.map_err(|_| "Extension download interrupted")?
		{
			gate.check()?;
			if bytes.len().saturating_add(chunk.len()) > limit {
				return Err("Extension download exceeds its byte budget".into());
			}
			bytes.extend_from_slice(&chunk);
		}
		return Ok(bytes);
	}
	Err("Too many extension download redirects".into())
}

fn public_ip(ip: IpAddr) -> bool {
	match ip {
		IpAddr::V4(ip) => {
			let [a, b, _, _] = ip.octets();
			!ip.is_private()
				&& !ip.is_loopback()
				&& !ip.is_link_local()
				&& !ip.is_broadcast()
				&& !ip.is_documentation()
				&& !ip.is_multicast()
				&& a != 0 && a < 240
				&& !(a == 100 && (64..=127).contains(&b))
				&& !(a == 198 && (b == 18 || b == 19))
				&& !(a == 192 && b == 0)
				&& ip != Ipv4Addr::UNSPECIFIED
		}
		IpAddr::V6(ip) => {
			let segments = ip.segments();
			segments[0] & 0xe000 == 0x2000
				&& !(segments[0] == 0x2001 && (segments[1] == 0xdb8 || segments[1] < 0x200))
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn extended_input_is_trimmed_after_storage_is_loaded() {
		let mut invocation = Invocation {
			action: "run".into(),
			storage: Some("stored state".into()),
			queries: Some(Box::default()),
			..Default::default()
		};
		let mut without_extended = invocation.clone();
		without_extended.queries = None;
		let limit = serde_json::to_vec(&without_extended).unwrap().len();
		assert!(trim_extended_input(&mut invocation, limit));
		assert!(invocation.queries.is_none());
		assert_eq!(invocation.storage.as_deref(), Some("stored state"));
	}

	struct Profile(PathBuf);
	impl Profile {
		fn new() -> Self {
			let mut nonce = [0; 16];
			getrandom::fill(&mut nonce).unwrap();
			let path =
				std::env::temp_dir().join(format!("mashcord-extension-test-{}", digest(&nonce)));
			fs::create_dir(&path).unwrap();
			Self(path)
		}
	}
	impl Drop for Profile {
		fn drop(&mut self) {
			fs::remove_dir_all(&self.0).unwrap();
		}
	}
	fn gate() -> Gate {
		Gate {
			epoch: 0,
			generation: Arc::new(AtomicU64::new(0)),
			wake_cancel: Arc::new(tokio::sync::Notify::new()),
		}
	}

	fn theme(id: &str) -> Package {
		Package {
			manifest: Manifest {
				api_version: 1,
				id: id.into(),
				name: id.into(),
				version: "1.0.0".into(),
				author: "Synthetic test".into(),
				license: "MIT".into(),
				source: "https://github.com/ViceVerse-cz/rustcord".into(),
				kind: ExtensionKind::Theme,
				capabilities: Vec::new(),
				actions: Vec::new(),
			},
			theme: Some(Theme::default()),
			background_image: Vec::new(),
			cover_image: Vec::new(),
			wasm: Vec::new(),
		}
	}
	fn source(profile: &Profile, package: &Package) -> InstallSource {
		let bytes = serde_json::to_vec(package).unwrap();
		let path = profile.0.join(format!("{}.json", package.manifest.id));
		fs::write(&path, &bytes).unwrap();
		InstallSource::Local {
			path,
			sha256: digest(&bytes),
			manifest: package.manifest.clone(),
		}
	}
	fn message_event_job() -> Job {
		Job::Invoke {
			id: "message-counter".into(),
			account: "account".into(),
			invocation: Invocation {
				action: "message-event".into(),
				message_event: Some(Box::new(extensions::MessageEvent {
					kind: extensions::MessageEventKind::Create,
					channel_id: "1".into(),
					message_id: "2".into(),
					author_id: Some("3".into()),
					content: Some("Synthetic message".into()),
				})),
				..Default::default()
			},
		}
	}

	#[test]
	fn proxy_plugins_are_prelogin_global_and_survive_account_logout() {
		let profile = Profile::new();
		let root = profile.0.join("extensions");
		let mut package = extensions::parse_package(include_bytes!(
			"../../../examples/extensions/packages/message-counter.mashcord-extension"
		))
		.unwrap();
		assert_eq!(
			manifest_scope(&root, &package.manifest, None).unwrap(),
			root.join("plugins")
		);
		package.manifest.id = "api-proxy".into();
		package.manifest.capabilities = vec![Capability::ApiProxy, Capability::Storage];
		package.manifest.actions = vec![extensions::Action {
			id: "settings".into(),
			label: "Settings".into(),
			surface: Surface::Panel,
		}];
		let installed = enable(
			&root,
			source(&profile, &package),
			package.manifest.capabilities.clone(),
			None,
			&gate(),
		)
		.unwrap();
		assert!(installed.error.is_none());
		let directory = root.join("proxy-plugins/api-proxy");
		assert!(directory.join("package.json").exists());
		for account in [None, Some("one"), Some("two")] {
			assert!(
				load(&root, account, &gate())
					.unwrap()
					.iter()
					.any(|entry| entry.manifest.id == "api-proxy")
			);
		}
		assert!(
			run(
				&root,
				Job::Invoke {
					id: "api-proxy".into(),
					account: "one".into(),
					invocation: Invocation {
						action: "settings".into(),
						..Default::default()
					}
				},
				&gate()
			)
			.is_err()
		);
		run(&root, Job::Logout, &gate()).unwrap();
		assert!(directory.exists());
		run(
			&root,
			Job::Disable {
				id: "api-proxy".into(),
				kind: ExtensionKind::Plugin,
				account: None,
			},
			&gate(),
		)
		.unwrap();
		assert!(!directory.exists());
	}

	#[test]
	fn bundled_themes_open_without_installing_and_preserve_preview_intent() {
		let profile = Profile::new();
		let root = profile.0.join("extensions");
		for starter in starters().unwrap() {
			let InstallSource::Bundled { manifest, .. } = starter.source else {
				unreachable!()
			};
			let result = run(
				&root,
				Job::EditTheme {
					id: manifest.id.clone(),
					preview: true,
				},
				&gate(),
			);
			if manifest.kind == ExtensionKind::Theme {
				let Event::EditTheme {
					package,
					local_theme,
					preview,
					..
				} = result.unwrap()
				else {
					panic!("expected theme")
				};
				assert_eq!(package.manifest.id, manifest.id);
				assert!(package.theme.is_some());
				assert!(preview && !local_theme);
			} else {
				assert!(result.is_err());
			}
		}
		assert!(!root.exists(), "preview must not install a theme");
		let original = extensions::parse_package(include_bytes!(
			"../../../extensions/themes/ocean.mashcord-extension"
		))
		.unwrap();
		let directory = root.join("themes").join(&original.manifest.id);
		fs::create_dir_all(&directory).unwrap();
		fs::write(directory.join("package.json"), b"invalid").unwrap();
		assert!(
			run(
				&root,
				Job::EditTheme {
					id: original.manifest.id,
					preview: false
				},
				&gate()
			)
			.is_err(),
			"do not hide a corrupt installed package behind the bundled original"
		);
	}

	#[test]
	fn message_event_jobs_validate_fields_and_count_payload_bytes_before_queueing() {
		let profile = Profile::new();
		let mut host = ExtensionHost::new(profile.0.join("extensions"));
		for invalid_id in [true, false] {
			let mut job = message_event_job();
			let Job::Invoke { invocation, .. } = &mut job else {
				unreachable!()
			};
			if invalid_id {
				invocation.message_event.as_mut().unwrap().channel_id = "invalid".into();
			} else {
				invocation.storage =
					Some("x".repeat(extensions::MAX_IO_BYTES - invocation.action.len()));
			}
			assert!(host.submit(job, &eframe::egui::Context::default()).is_err());
			assert!(!host.busy());
		}
		assert!(!host.root.exists());
	}

	#[test]
	fn message_event_worker_requires_grants_serializes_storage_and_rejects_cancelled_jobs() {
		let profile = Profile::new();
		let root = profile.0.join("extensions");
		let package = extensions::parse_package(include_bytes!(
			"../../../examples/extensions/packages/message-counter.mashcord-extension"
		))
		.unwrap();
		enable(
			&root,
			source(&profile, &package),
			package.manifest.capabilities.clone(),
			Some("account"),
			&gate(),
		)
		.unwrap();
		let directory = scope(&root, ExtensionKind::Plugin, Some("account"))
			.unwrap()
			.join(&package.manifest.id);
		let package_path = directory.join("package.json");
		let mut stored = read_stored(&package_path).unwrap();
		stored
			.grants
			.retain(|grant| *grant != Capability::MessageEvents);
		fs::write(&package_path, serde_json::to_vec(&stored).unwrap()).unwrap();
		assert!(run(&root, message_event_job(), &gate()).is_err());
		assert!(!directory.join("data.json").exists());
		stored.grants.push(Capability::MessageEvents);
		fs::write(&package_path, serde_json::to_vec(&stored).unwrap()).unwrap();

		let mut host = ExtensionHost::new(root.clone());
		let context = eframe::egui::Context::default();
		let first = host.submit(message_event_job(), &context).unwrap();
		let mut second_job = message_event_job();
		let Job::Invoke { invocation, .. } = &mut second_job else {
			unreachable!()
		};
		// The worker must reload committed storage rather than use the queued snapshot.
		invocation.storage = Some(r#"{"create":99,"update":0,"delete":0}"#.into());
		let second = host.submit(second_job, &context).unwrap();
		let deadline = std::time::Instant::now() + Duration::from_secs(10);
		let mut completed = Vec::new();
		while host.busy() {
			if let Some((token, result)) = host.poll() {
				let Event::Invoked { output, .. } = result.unwrap() else {
					panic!("expected message event result")
				};
				assert!(output.storage.is_none() && output.panel.is_empty());
				completed.push(token);
			}
			assert!(
				std::time::Instant::now() < deadline,
				"extension worker timed out"
			);
			std::thread::sleep(Duration::from_millis(1));
		}
		assert_eq!(completed, [first, second]);
		let data = fs::read(directory.join("data.json")).unwrap();
		assert_eq!(
			serde_json::from_slice::<serde_json::Value>(&data).unwrap(),
			serde_json::json!({ "create": 2, "update": 0, "delete": 0 })
		);
		let cancelled = gate();
		cancelled.generation.fetch_add(1, Ordering::Release);
		assert!(run(&root, message_event_job(), &cancelled).is_err());
		assert_eq!(fs::read(directory.join("data.json")).unwrap(), data);
		assert!(!directory.join("data.partial").exists());
	}

	#[test]
	fn local_theme_cover_survives_edit_without_another_copy() {
		let profile = Profile::new();
		let root = profile.0.join("extensions");
		let mut package = theme("local-cover");
		package.cover_image = include_bytes!("../../../extensions/previews/ocean.png").to_vec();
		let Event::Enabled(first) = run(
			&root,
			Job::SaveTheme {
				package: Box::new(package),
			},
			&gate(),
		)
		.unwrap() else {
			panic!("theme save did not install");
		};
		assert!(first.local_theme && first.cover_image.is_some());
		let Event::EditTheme {
			mut package,
			local_theme,
			cover,
			..
		} = run(
			&root,
			Job::EditTheme {
				id: "local-cover".into(),
				preview: false,
			},
			&gate(),
		)
		.unwrap()
		else {
			panic!("installed theme did not open");
		};
		assert!(local_theme && cover.is_some());
		package.manifest.name = "Updated cover".into();
		let Event::Enabled(updated) = run(&root, Job::SaveTheme { package }, &gate()).unwrap()
		else {
			panic!("theme edit did not save");
		};
		assert_eq!(updated.manifest.id, "local-cover");
		assert_eq!(updated.manifest.name, "Updated cover");
		assert!(updated.cover_image.is_some());
		assert_eq!(count_directories(&root.join("themes")).unwrap(), 1);

		let imported = source(&profile, &theme("imported"));
		enable(&root, imported, Vec::new(), None, &gate()).unwrap();
		assert!(
			run(
				&root,
				Job::SaveTheme {
					package: Box::new(theme("imported"))
				},
				&gate()
			)
			.is_err()
		);
	}

	#[test]
	fn catalog_cache_is_bounded_and_does_not_change_installed_themes() {
		let profile = Profile::new();
		let bytes = include_bytes!("../../../extensions/catalog.json");
		let catalog = cache_catalog(&profile.0, bytes, &gate()).unwrap();
		let entries = catalog.entries.len();
		assert!(entries > 0);
		atomic_write(
			&profile.0.join("catalog.json"),
			&serde_json::to_vec(&catalog).unwrap(),
			&gate(),
		)
		.unwrap();
		let installed = enable(
			&profile.0,
			source(&profile, &theme("local")),
			Vec::new(),
			None,
			&gate(),
		)
		.unwrap();
		let Event::Loaded {
			catalog,
			installed: reloaded,
			..
		} = run(&profile.0, Job::Load { account: None }, &gate()).unwrap()
		else {
			panic!("expected load")
		};
		assert_eq!(catalog.unwrap().entries.len(), entries);
		assert_eq!(reloaded[0].sha256, installed.sha256);
		assert!(reloaded[0].active_theme);
		cache_catalog(&profile.0, br#"{"api_version":1,"entries":[]}"#, &gate()).unwrap();
		let Event::Loaded {
			catalog, installed, ..
		} = run(&profile.0, Job::Load { account: None }, &gate()).unwrap()
		else {
			panic!("expected load")
		};
		assert!(catalog.unwrap().entries.is_empty());
		assert!(installed[0].active_theme);
		for invalid in [b"invalid".to_vec(), vec![b' '; MAX_CATALOG + 1]] {
			cache_catalog(&profile.0, bytes, &gate()).unwrap();
			assert!(cache_catalog(&profile.0, &invalid, &gate()).is_err());
			assert_eq!(fs::read(profile.0.join("catalog.json")).unwrap(), bytes);
			fs::write(profile.0.join("catalog.json"), &invalid).unwrap();
			let Event::Loaded {
				catalog, installed, ..
			} = run(&profile.0, Job::Load { account: None }, &gate()).unwrap()
			else {
				panic!("expected load")
			};
			assert!(catalog.is_none());
			assert!(installed[0].active_theme);
		}
	}

	#[test]
	fn reviewed_theme_updates_preserve_selection_and_reject_local_collisions() {
		let profile = Profile::new();
		let themes: Vec<_> = starters()
			.unwrap()
			.into_iter()
			.filter(|entry| entry.theme.is_some())
			.take(2)
			.collect();
		let first = enable(
			&profile.0,
			themes[0].source.clone(),
			Vec::new(),
			None,
			&gate(),
		)
		.unwrap();
		let second = enable(
			&profile.0,
			themes[1].source.clone(),
			Vec::new(),
			None,
			&gate(),
		)
		.unwrap();
		let updated = enable(
			&profile.0,
			themes[0].source.clone(),
			Vec::new(),
			None,
			&gate(),
		)
		.unwrap();
		assert!(!updated.active_theme);
		assert_eq!(
			load(&profile.0, None, &gate())
				.unwrap()
				.iter()
				.find(|entry| entry.active_theme)
				.unwrap()
				.manifest
				.id,
			second.manifest.id
		);
		run(&profile.0, Job::SelectTheme { id: None }, &gate()).unwrap();
		enable(
			&profile.0,
			themes[0].source.clone(),
			Vec::new(),
			None,
			&gate(),
		)
		.unwrap();
		assert!(
			load(&profile.0, None, &gate())
				.unwrap()
				.iter()
				.all(|entry| !entry.active_theme)
		);
		let local = source(&profile, &theme(&first.manifest.id));
		enable(&profile.0, local, Vec::new(), None, &gate()).unwrap();
		assert!(
			enable(
				&profile.0,
				themes[0].source.clone(),
				Vec::new(),
				None,
				&gate()
			)
			.is_err()
		);
	}

	#[test]
	fn theme_install_select_disable_restart_and_checksum() {
		let profile = Profile::new();
		let root = profile.0.join("extensions");
		let first = source(&profile, &theme("first"));
		let enabled = enable(&root, first.clone(), Vec::new(), None, &gate()).unwrap();
		let original = fs::read(profile.0.join("first.json")).unwrap();
		assert_eq!(enabled.sha256, digest(&original));
		assert_eq!(enabled.download_bytes, original.len() as u64);
		let reloaded = load(&root, None, &gate()).unwrap();
		assert_eq!(reloaded[0].sha256, enabled.sha256);
		assert_eq!(reloaded[0].download_bytes, enabled.download_bytes);
		assert_eq!(load(&root, None, &gate()).unwrap()[0].manifest.id, "first");
		let second = source(&profile, &theme("second"));
		enable(&root, second, Vec::new(), None, &gate()).unwrap();
		assert!(root.join("themes/first").exists());
		let installed = load(&root, None, &gate()).unwrap();
		assert_eq!(installed.len(), 2);
		assert_eq!(
			installed
				.iter()
				.find(|entry| entry.active_theme)
				.unwrap()
				.manifest
				.id,
			"second"
		);
		run(
			&root,
			Job::SelectTheme {
				id: Some("first".into()),
			},
			&gate(),
		)
		.unwrap();
		assert_eq!(
			load(&root, None, &gate())
				.unwrap()
				.iter()
				.find(|entry| entry.active_theme)
				.unwrap()
				.manifest
				.id,
			"first"
		);
		run(&root, Job::SelectTheme { id: None }, &gate()).unwrap();
		assert!(
			load(&root, None, &gate())
				.unwrap()
				.iter()
				.all(|entry| !entry.active_theme)
		);
		disable(&root.join("themes"), "second", &gate()).unwrap();
		assert_eq!(load(&root, None, &gate()).unwrap().len(), 1);
		assert!(!root.join("themes/second").exists());
		assert!(!root.join("themes/active.json").exists());
		if let InstallSource::Local { path, .. } = &first {
			fs::write(path, b"{}").unwrap();
		}
		assert!(enable(&root, first, Vec::new(), None, &gate()).is_err());
		assert!(
			profile.0.join("first.json").exists(),
			"The user's imported original survives disable"
		);
	}

	#[test]
	fn cleanup_retries_tombstones_and_accounts_remain_isolated() {
		let profile = Profile::new();
		let root = profile.0.join("extensions");
		let first = root
			.join("accounts")
			.join(account_key("account-one").unwrap());
		let second = root
			.join("accounts")
			.join(account_key("account-two").unwrap());
		fs::create_dir_all(first.join("plugin")).unwrap();
		fs::create_dir_all(second.join("plugin")).unwrap();
		fs::write(first.join("plugin/data.json"), b"private-one").unwrap();
		fs::write(second.join("plugin/data.json"), b"private-two").unwrap();
		fs::write(first.with_extension("disabled"), b"").unwrap();
		cleanup(&root.join("accounts"), MAX_ACCOUNTS, &gate()).unwrap();
		assert!(!first.exists());
		assert_eq!(
			fs::read(second.join("plugin/data.json")).unwrap(),
			b"private-two"
		);
		fs::write(second.join("plugin.disabled"), b"").unwrap();
		fs::write(second.join("orphan.partial"), b"unfinished").unwrap();
		cleanup(&second, MAX_PER_SCOPE, &gate()).unwrap();
		assert!(!second.join("plugin").exists());
		assert!(!second.join("orphan.partial").exists());
		assert_eq!(
			scope(&root, ExtensionKind::Plugin, None).unwrap(),
			root.join("plugins")
		);
		assert!(disable(&second, "../outside", &gate()).is_err());
	}

	#[test]
	fn invalid_package_remains_disableable_and_cancel_preserves_cleanup() {
		let profile = Profile::new();
		let root = profile.0.join("extensions");
		let directory = scope(&root, ExtensionKind::Plugin, Some("account")).unwrap();
		fs::create_dir_all(directory.join("broken")).unwrap();
		fs::write(directory.join("broken/package.json"), b"invalid").unwrap();
		let loaded = load(&root, Some("account"), &gate()).unwrap();
		assert!(loaded.is_empty());
		assert!(!directory.join("broken").exists());
		disable(&directory, "broken", &gate()).unwrap();
		let mut host = ExtensionHost::new(root);
		host.queue.push_back((0, Job::RefreshCatalog));
		host.queue.push_back((1, Job::Logout));
		host.cancel();
		assert_eq!(host.queue.len(), 1);
		assert!(matches!(host.queue.front(), Some((1, Job::Logout))));
		let cancelled = gate();
		cancelled.generation.fetch_add(1, Ordering::Release);
		assert!(atomic_write(&profile.0.join("cancelled.json"), b"no", &cancelled).is_err());
		assert!(!profile.0.join("cancelled.json").exists());
	}

	#[test]
	fn cancel_advances_generation_and_drops_refresh_catalog() {
		let profile = Profile::new();
		let mut host = ExtensionHost::new(profile.0.join("extensions"));
		let active_gate = Gate {
			generation: host.generation.clone(),
			wake_cancel: host.wake_cancel.clone(),
			epoch: host.generation.load(Ordering::Acquire),
		};
		host.queue.push_back((0, Job::RefreshCatalog));
		host.queue.push_back((1, Job::Logout));
		host.cancel();
		assert!(active_gate.check().is_err());
		assert_eq!(host.queue.len(), 1);
		assert!(matches!(host.queue.front(), Some((1, Job::Logout))));
	}

	#[test]
	fn shop_preview_checks_hash_size_format_and_decode_bounds() {
		fn encoded(width: u32, height: u32, format: image::ImageFormat) -> Vec<u8> {
			let mut output = Cursor::new(Vec::new());
			image::DynamicImage::new_rgb8(width, height)
				.write_to(&mut output, format)
				.unwrap();
			output.into_inner()
		}
		fn metadata(bytes: &[u8]) -> Preview {
			Preview {
				url: "https://example.org/preview.png".into(),
				sha256: digest(bytes),
				download_bytes: bytes.len() as u64,
			}
		}
		for format in [image::ImageFormat::Png, image::ImageFormat::Jpeg] {
			let bytes = encoded(1280, 720, format);
			let mut preview = metadata(&bytes);
			assert_eq!(
				decode_preview(&bytes, &preview).unwrap().resolution(),
				[640, 360]
			);
			preview.sha256 = "0".repeat(64);
			assert!(decode_preview(&bytes, &preview).is_none());
			preview = metadata(&bytes);
			preview.download_bytes += 1;
			assert!(decode_preview(&bytes, &preview).is_none());
		}
		for (width, height) in [(4097, 1), (2049, 2048)] {
			let bytes = encoded(width, height, image::ImageFormat::Png);
			assert!(decode_preview(&bytes, &metadata(&bytes)).is_none());
		}
		let gif = encoded(1, 1, image::ImageFormat::Gif);
		assert!(decode_preview(&gif, &metadata(&gif)).is_none());
		let too_large = vec![0; extensions::MAX_PREVIEW_BYTES + 1];
		assert!(decode_preview(&too_large, &metadata(&too_large)).is_none());
		let cancelled = gate();
		cancelled.generation.fetch_add(1, Ordering::Release);
		assert!(load_preview(&metadata(b"bad"), &cancelled).is_none());
	}

	#[test]
	fn byte_limits_and_private_download_destinations_fail_closed() {
		let profile = Profile::new();
		let file = profile.0.join("large.json");
		fs::write(&file, b"12345").unwrap();
		assert!(read_bounded(&file, 4).is_err());
		for ip in [
			"127.0.0.1",
			"10.0.0.1",
			"192.168.0.1",
			"169.254.169.254",
			"100.64.0.1",
			"0.0.0.0",
			"::1",
			"fc00::1",
			"fe80::1",
			"::ffff:127.0.0.1",
			"2001:db8::1",
		] {
			assert!(!public_ip(ip.parse().unwrap()), "{ip}");
		}
		for ip in ["1.1.1.1", "2606:4700:4700::1111"] {
			assert!(public_ip(ip.parse().unwrap()), "{ip}");
		}
		let cancelled = gate();
		cancelled.generation.fetch_add(1, Ordering::Release);
		assert!(
			download(
				"https://github.com/example",
				100,
				&cancelled,
				Duration::from_secs(60)
			)
			.is_err()
		);
	}

	#[test]
	fn starter_plugins_embed_previews_and_catalog_targets_current_repo() {
		let starters = starters().expect("bundled starters must load");
		for id in ["api-proxy", "custom-rpc", "message-delete-protector"] {
			let starter = starters
				.iter()
				.find(
					|entry| matches!(&entry.source, InstallSource::Bundled { manifest, .. } if manifest.id == id),
				)
				.unwrap_or_else(|| panic!("missing starter {id}"));
			assert!(
				starter.cover_image.is_some(),
				"bundled starter {id} must embed its cover preview"
			);
		}
		let raw = include_str!("../../../extensions/catalog.json");
		assert!(
			!raw.contains("raw.githubusercontent.com/ViceVerse-cz/"),
			"catalog.json must not point raw assets at the upstream fork"
		);
		let catalog = extensions::parse_catalog(raw.as_bytes()).expect("catalog.json must parse");
		assert!(!catalog.entries.is_empty());
		for entry in &catalog.entries {
			assert!(
				entry.release_url.contains("/MyMasha/MashCord/"),
				"release_url for {} must target MyMasha/MashCord",
				entry.manifest.id
			);
			if let Some(preview) = &entry.preview {
				assert!(
					preview.url.contains("/MyMasha/MashCord/"),
					"preview url for {} must target MyMasha/MashCord",
					entry.manifest.id
				);
			}
		}
	}

	#[test]
	fn animated_anime_starter_themes_decode_within_bounds() {
		let starters = starters().expect("bundled starters must load");
		for id in [
			"mashcord-masha-animated",
			"mashcord-alya-animated",
			"mashcord-frieren-animated",
			"mashcord-zero-two-animated",
			"mashcord-rem-animated",
		] {
			let starter = starters
				.iter()
				.find(
					|entry| matches!(&entry.source, InstallSource::Bundled { manifest, .. } if manifest.id == id),
				)
				.unwrap_or_else(|| panic!("missing animated anime starter {id}"));
			assert!(starter.cover_image.is_some(), "{id} missing cover image");
			let InstallSource::Bundled { bytes, .. } = &starter.source else {
				panic!("expected bundled starter for {id}");
			};
			let package = extensions::parse_package(bytes).expect("animated theme must parse");
			let decoded = package_background(&package)
				.expect("animated theme background must decode")
				.expect("animated theme must have a background");
			let ui::design::ThemeBackground::Animated(frames) = decoded else {
				panic!("{id} background did not decode as Animated");
			};
			assert!(
				frames.len() >= 12 && frames.len() <= MAX_ANIMATED_BG_FRAMES,
				"{id} unexpected frame count {}",
				frames.len()
			);
			let total_bytes: usize = frames.iter().map(|(_, f)| f.pixels().len() * 4).sum();
			assert!(
				total_bytes <= MAX_ANIMATED_BG_BYTES,
				"{id} decoded RGBA bytes {total_bytes} exceed budget"
			);
		}
	}

	#[test]
	fn catalog_enable_rejects_bundled_starter_on_sha256_or_manifest_mismatch() {
		let bytes = b"bundled-payload-v1";
		let real_hash = digest(bytes);
		let manifest = theme("sample-theme").manifest;
		let starter = InstallSource::Bundled {
			bytes,
			sha256: real_hash.clone(),
			manifest: manifest.clone(),
		};
		let mut entry = CatalogEntry {
			description: String::new(),
			preview: None,
			manifest: manifest.clone(),
			release_url: "https://example.org/sample.mashcord-extension".into(),
			sha256: real_hash.to_ascii_uppercase(),
			download_bytes: bytes.len() as u64,
			source_commit: "a".repeat(40),
		};
		let matched = matching_bundled_starter(Some(&starter), &entry)
			.expect("matching hash and manifest should reuse bundled starter");
		assert_eq!(matched.0, bytes);
		assert_eq!(matched.2, entry.sha256);

		// Mismatch against computed digest must be rejected even if starter metadata claims match.
		let forged = InstallSource::Bundled {
			bytes,
			sha256: "f".repeat(64),
			manifest: manifest.clone(),
		};
		entry.sha256 = "f".repeat(64);
		assert!(matching_bundled_starter(Some(&forged), &entry).is_none());

		// Mismatched entry sha256 must fall through.
		entry.sha256 = "0".repeat(64);
		assert!(matching_bundled_starter(Some(&starter), &entry).is_none());

		// Mismatched manifest must fall through even when sha256 matches.
		entry.sha256 = real_hash;
		entry.manifest.version = "2.0.0".into();
		assert!(matching_bundled_starter(Some(&starter), &entry).is_none());
	}

	#[test]
	fn community_theme_resolver_rejects_traversal_and_absolute_paths() {
		let profile = Profile::new();
		let community_root = profile.0.join("community");
		let themes_dir = community_root.join("themes");
		fs::create_dir_all(&themes_dir).unwrap();
		let secret = profile.0.join("secret.css");
		fs::write(&secret, b":root { --accent: #ff0000; }").unwrap();
		let ok = themes_dir.join("ok.theme.css");
		fs::write(&ok, b":root { --accent: #00ff00; }").unwrap();

		for bad in [
			"",
			"../secret.css",
			"themes/../../secret.css",
			"..\\secret.css",
			"/etc/passwd",
			"\\Windows\\win.ini",
			"C:\\Windows\\win.ini",
			"themes/ok.theme.css\0.css",
			"themes",
		] {
			assert!(
				resolve_community_theme_path(&community_root, bad).is_err(),
				"expected rejection for path {bad:?}"
			);
		}
		let abs = secret.to_string_lossy().into_owned();
		assert!(resolve_community_theme_path(&community_root, &abs).is_err());

		let resolved = resolve_community_theme_path(&community_root, "themes/ok.theme.css")
			.expect("valid relative theme path should resolve");
		assert_eq!(resolved, fs::canonicalize(&ok).unwrap());
	}

	#[test]
	fn community_theme_apply_checks_sha256_and_activates_theme() {
		let profile = Profile::new();
		let ext_root = profile.0.join("extensions");
		let community_root = profile.0.join("community");
		let themes_dir = community_root.join("themes");
		fs::create_dir_all(&themes_dir).unwrap();
		let css = b"/**\n * @name Midnight Pulse\n * @author Tester\n * @version 1.0.0\n * @description Synthetic community theme\n */\n:root { --background-primary: #10141f; --brand-experiment: #7c3aed; }\n";
		fs::write(themes_dir.join("midnight-pulse.theme.css"), css).unwrap();
		let real_hash = digest(css);

		assert!(
			apply_community_theme_from(
				&ext_root,
				&community_root,
				"themes/midnight-pulse.theme.css",
				"Midnight Pulse",
				Some(&"0".repeat(64)),
				&gate(),
			)
			.is_err()
		);
		let installed = apply_community_theme_from(
			&ext_root,
			&community_root,
			"themes/midnight-pulse.theme.css",
			"Midnight Pulse (Community)",
			Some(&real_hash),
			&gate(),
		)
		.expect("valid community theme should install and activate");
		assert!(installed.active_theme);
		assert!(installed.local_theme);
		assert_eq!(installed.manifest.name, "Midnight Pulse (Community)");
		assert_eq!(installed.sha256, real_hash);
		let active = fs::read_to_string(ext_root.join("themes/active.json")).unwrap();
		assert_eq!(active, installed.manifest.id);
	}

	#[test]
	fn real_community_index_parses_cleanly_when_present() {
		let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../extensions/community");
		if !dir.join("index.json").exists() {
			return;
		}
		let state = load_community_from_roots(&[dir]);
		assert!(
			state.error.is_none(),
			"community index failed: {:?}",
			state.error
		);
		let index = state.index.expect("community index should load");
		assert_eq!(index.schema_version, 1);
		assert!(!index.entries.is_empty());
		assert_eq!(
			index.stats.themes + index.stats.plugins,
			index.entries.len()
		);
	}
}
