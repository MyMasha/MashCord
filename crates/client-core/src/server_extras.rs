//! Bounded Server Settings extras state: AutoMod, Soundboard admin, Server Widget,
//! Server Templates (+ create guild from template), Vanity URL, Welcome Screen, and Admin Onboarding.
use crate::{
	Command, State,
	auth::{AuthState, Failure},
};
use model::{
	Id, permissions as p,
	server_extras::{
		Action, AdminOnboarding, AutoModRule, AutoModRuleEdit, CreateGuildFromTemplate,
		GuildTemplate, GuildTemplateEdit, GuildVanityUrl, GuildWidgetSettings, MAX_AUTOMOD_RULES,
		MAX_GUILD_TEMPLATES, MAX_SOUNDBOARD_SOUNDS, Outcome, SoundboardCreate, SoundboardEdit,
		SoundboardSound, WelcomeScreen, valid_template_code, valid_vanity_code,
	},
};

#[derive(Default)]
pub struct AutoModState {
	pub items: Option<Vec<AutoModRule>>,
	pub loading: bool,
	pub saving: bool,
	pub error: Option<&'static str>,
	pub revision: u64,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct SoundboardState {
	pub items: Option<Vec<SoundboardSound>>,
	pub loading: bool,
	pub saving: bool,
	pub error: Option<&'static str>,
	pub revision: u64,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct WidgetState {
	pub data: Option<GuildWidgetSettings>,
	pub loading: bool,
	pub saving: bool,
	pub error: Option<&'static str>,
	pub revision: u64,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct TemplatesState {
	pub items: Option<Vec<GuildTemplate>>,
	pub preview: Option<GuildTemplate>,
	pub created_guild: Option<Id>,
	pub loading: bool,
	pub saving: bool,
	pub error: Option<&'static str>,
	pub revision: u64,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct VanityState {
	pub data: Option<GuildVanityUrl>,
	pub loading: bool,
	pub saving: bool,
	pub error: Option<&'static str>,
	pub revision: u64,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct WelcomeScreenState {
	pub data: Option<WelcomeScreen>,
	pub loading: bool,
	pub saving: bool,
	pub error: Option<&'static str>,
	pub revision: u64,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct AdminOnboardingState {
	pub data: Option<AdminOnboarding>,
	pub loading: bool,
	pub saving: bool,
	pub error: Option<&'static str>,
	pub revision: u64,
	pending_request: Option<u64>,
}

#[derive(Default)]
pub struct ServerExtrasState {
	pub guild: Option<Id>,
	pub automod: AutoModState,
	pub soundboard: SoundboardState,
	pub widget: WidgetState,
	pub templates: TemplatesState,
	pub vanity: VanityState,
	pub welcome_screen: WelcomeScreenState,
	pub onboarding: AdminOnboardingState,
	next_request: u64,
}

impl ServerExtrasState {
	fn alloc_request(&mut self) -> u64 {
		self.next_request = self.next_request.wrapping_add(1).max(1);
		self.next_request
	}

	fn switch_guild(&mut self, guild: Id) {
		if self.guild != Some(guild) {
			let next = self.next_request;
			let preview = self.templates.preview.take();
			let created_guild = self.templates.created_guild;
			*self = Self {
				guild: Some(guild),
				next_request: next,
				..Self::default()
			};
			self.templates.preview = preview;
			self.templates.created_guild = created_guild;
		}
	}

	pub(crate) fn reset(&mut self) {
		let next = self.next_request;
		*self = Self {
			next_request: next,
			..Self::default()
		};
	}
}

impl State {
	fn server_extras_online(&self) -> bool {
		self.user.as_ref().is_some_and(|u| u.id.0 != 0)
			&& (self.demo || (self.auth == AuthState::Authenticated && self.gateway_connected))
	}

	pub fn can_manage_automod(&self, guild: Id) -> bool {
		self.can_manage_guild(guild)
	}

	pub fn can_view_soundboard(&self, guild: Id) -> bool {
		guild.0 != 0 && self.guild(guild).is_some()
	}

	pub fn can_create_soundboard(&self, guild: Id) -> bool {
		self.guild_permission(guild, p::CREATE_GUILD_EXPRESSIONS)
			|| self.guild_permission(guild, p::MANAGE_GUILD_EXPRESSIONS)
	}

	pub fn can_edit_soundboard(&self, guild: Id, sound_id: Id) -> bool {
		if self.guild_permission(guild, p::MANAGE_GUILD_EXPRESSIONS) {
			return true;
		}
		if !self.guild_permission(guild, p::CREATE_GUILD_EXPRESSIONS)
			|| self.server_extras.guild != Some(guild)
		{
			return false;
		}
		let Some(own) = self.user.as_ref().map(|u| u.id) else {
			return false;
		};
		self.server_extras
			.soundboard
			.items
			.as_ref()
			.and_then(|items| items.iter().find(|s| s.sound_id == sound_id))
			.is_some_and(|s| s.user.as_ref().is_some_and(|u| u.id == own))
	}

	// ---- AutoMod ----

	pub fn load_automod_rules(&mut self, guild: Id) -> Option<Command> {
		if self.server_extras.automod.loading || self.server_extras.automod.saving {
			return None;
		}
		if !self.can_manage_automod(guild) {
			self.server_extras.automod.error = Some("You need Manage Server to view AutoMod rules");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.automod.error = Some("Reconnect to load AutoMod rules");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.automod.loading = true;
		self.server_extras.automod.error = None;
		self.server_extras.automod.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::LoadAutoMod),
		})
	}

	pub fn create_automod_rule(&mut self, guild: Id, edit: AutoModRuleEdit) -> Option<Command> {
		if self.server_extras.automod.loading || self.server_extras.automod.saving {
			return None;
		}
		if !self.can_manage_automod(guild) || !edit.valid() {
			self.server_extras.automod.error = Some("AutoMod rule is invalid or unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.automod.error = Some("Reconnect to create AutoMod rules");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.automod.saving = true;
		self.server_extras.automod.error = None;
		self.server_extras.automod.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::CreateAutoMod(Box::new(edit))),
		})
	}

	pub fn update_automod_rule(
		&mut self,
		guild: Id,
		rule_id: Id,
		edit: AutoModRuleEdit,
	) -> Option<Command> {
		if self.server_extras.automod.loading || self.server_extras.automod.saving {
			return None;
		}
		if rule_id.0 == 0 || !self.can_manage_automod(guild) || !edit.valid() {
			self.server_extras.automod.error = Some("AutoMod rule update is invalid");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.automod.error = Some("Reconnect to update AutoMod rules");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.automod.saving = true;
		self.server_extras.automod.error = None;
		self.server_extras.automod.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::UpdateAutoMod {
				rule_id,
				edit: Box::new(edit),
			}),
		})
	}

	pub fn delete_automod_rule(&mut self, guild: Id, rule_id: Id) -> Option<Command> {
		if self.server_extras.automod.loading || self.server_extras.automod.saving {
			return None;
		}
		if rule_id.0 == 0 || !self.can_manage_automod(guild) {
			self.server_extras.automod.error = Some("AutoMod rule deletion is unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.automod.error = Some("Reconnect to delete AutoMod rules");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.automod.saving = true;
		self.server_extras.automod.error = None;
		self.server_extras.automod.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::DeleteAutoMod { rule_id }),
		})
	}

	// ---- Soundboard ----

	pub fn load_soundboard_sounds(&mut self, guild: Id) -> Option<Command> {
		if self.server_extras.soundboard.loading || self.server_extras.soundboard.saving {
			return None;
		}
		if !self.can_view_soundboard(guild) {
			self.server_extras.soundboard.error = Some("Server is unavailable");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.soundboard.error = Some("Reconnect to load Soundboard sounds");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.soundboard.loading = true;
		self.server_extras.soundboard.error = None;
		self.server_extras.soundboard.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::LoadSoundboard),
		})
	}

	pub fn create_soundboard_sound(
		&mut self,
		guild: Id,
		create: SoundboardCreate,
	) -> Option<Command> {
		if self.server_extras.soundboard.loading || self.server_extras.soundboard.saving {
			return None;
		}
		if !self.can_create_soundboard(guild) || !create.valid() {
			self.server_extras.soundboard.error =
				Some("Soundboard upload is invalid or unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.soundboard.error = Some("Reconnect to upload Soundboard sounds");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.soundboard.saving = true;
		self.server_extras.soundboard.error = None;
		self.server_extras.soundboard.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::CreateSoundboard(Box::new(create))),
		})
	}

	pub fn update_soundboard_sound(
		&mut self,
		guild: Id,
		sound_id: Id,
		edit: SoundboardEdit,
	) -> Option<Command> {
		if self.server_extras.soundboard.loading || self.server_extras.soundboard.saving {
			return None;
		}
		if sound_id.0 == 0 || !self.can_edit_soundboard(guild, sound_id) || !edit.valid() {
			self.server_extras.soundboard.error =
				Some("Soundboard edit is invalid or unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.soundboard.error = Some("Reconnect to update Soundboard sounds");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.soundboard.saving = true;
		self.server_extras.soundboard.error = None;
		self.server_extras.soundboard.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::UpdateSoundboard {
				sound_id,
				edit: Box::new(edit),
			}),
		})
	}

	pub fn delete_soundboard_sound(&mut self, guild: Id, sound_id: Id) -> Option<Command> {
		if self.server_extras.soundboard.loading || self.server_extras.soundboard.saving {
			return None;
		}
		if sound_id.0 == 0 || !self.can_edit_soundboard(guild, sound_id) {
			self.server_extras.soundboard.error = Some("Soundboard delete is unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.soundboard.error = Some("Reconnect to delete Soundboard sounds");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.soundboard.saving = true;
		self.server_extras.soundboard.error = None;
		self.server_extras.soundboard.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::DeleteSoundboard { sound_id }),
		})
	}

	// ---- Server Widget ----

	pub fn load_guild_widget(&mut self, guild: Id) -> Option<Command> {
		if self.server_extras.widget.loading || self.server_extras.widget.saving {
			return None;
		}
		if !self.can_manage_guild(guild) {
			self.server_extras.widget.error =
				Some("You need Manage Server to view Widget settings");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.widget.error = Some("Reconnect to load Widget settings");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.widget.loading = true;
		self.server_extras.widget.error = None;
		self.server_extras.widget.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::LoadWidget),
		})
	}

	pub fn update_guild_widget(
		&mut self,
		guild: Id,
		settings: GuildWidgetSettings,
	) -> Option<Command> {
		if self.server_extras.widget.loading || self.server_extras.widget.saving {
			return None;
		}
		if !self.can_manage_guild(guild) || !settings.valid() {
			self.server_extras.widget.error = Some("Widget settings are invalid or unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.widget.error = Some("Reconnect to save Widget settings");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.widget.saving = true;
		self.server_extras.widget.error = None;
		self.server_extras.widget.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::UpdateWidget(settings)),
		})
	}

	// ---- Server Templates ----

	pub fn load_guild_templates(&mut self, guild: Id) -> Option<Command> {
		if self.server_extras.templates.loading || self.server_extras.templates.saving {
			return None;
		}
		if !self.can_manage_guild(guild) {
			self.server_extras.templates.error =
				Some("You need Manage Server to view server templates");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.templates.error = Some("Reconnect to load server templates");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.templates.loading = true;
		self.server_extras.templates.error = None;
		self.server_extras.templates.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::LoadTemplates),
		})
	}

	pub fn create_guild_template(&mut self, guild: Id, edit: GuildTemplateEdit) -> Option<Command> {
		if self.server_extras.templates.loading || self.server_extras.templates.saving {
			return None;
		}
		if !self.can_manage_guild(guild) || !edit.valid() {
			self.server_extras.templates.error = Some("Server template is invalid or unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.templates.error = Some("Reconnect to create a server template");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.templates.saving = true;
		self.server_extras.templates.error = None;
		self.server_extras.templates.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::CreateTemplate(edit)),
		})
	}

	pub fn update_guild_template(
		&mut self,
		guild: Id,
		code: String,
		edit: GuildTemplateEdit,
	) -> Option<Command> {
		if self.server_extras.templates.loading || self.server_extras.templates.saving {
			return None;
		}
		if !self.can_manage_guild(guild) || !valid_template_code(&code) || !edit.valid() {
			self.server_extras.templates.error = Some("Template update is invalid or unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.templates.error = Some("Reconnect to update a server template");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.templates.saving = true;
		self.server_extras.templates.error = None;
		self.server_extras.templates.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::UpdateTemplate { code, edit }),
		})
	}

	pub fn sync_guild_template(&mut self, guild: Id, code: String) -> Option<Command> {
		if self.server_extras.templates.loading || self.server_extras.templates.saving {
			return None;
		}
		if !self.can_manage_guild(guild) || !valid_template_code(&code) {
			self.server_extras.templates.error = Some("Template sync is invalid or unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.templates.error = Some("Reconnect to sync a server template");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.templates.saving = true;
		self.server_extras.templates.error = None;
		self.server_extras.templates.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::SyncTemplate { code }),
		})
	}

	pub fn delete_guild_template(&mut self, guild: Id, code: String) -> Option<Command> {
		if self.server_extras.templates.loading || self.server_extras.templates.saving {
			return None;
		}
		if !self.can_manage_guild(guild) || !valid_template_code(&code) {
			self.server_extras.templates.error = Some("Template delete is invalid or unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.templates.error = Some("Reconnect to delete a server template");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.templates.saving = true;
		self.server_extras.templates.error = None;
		self.server_extras.templates.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::DeleteTemplate { code }),
		})
	}

	pub fn preview_guild_template(&mut self, code: String) -> Option<Command> {
		if self.server_extras.templates.loading || self.server_extras.templates.saving {
			return None;
		}
		if !valid_template_code(&code) {
			self.server_extras.templates.error = Some("Template code is invalid");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.templates.error = Some("Reconnect to inspect a server template");
			return None;
		}
		let request = self.server_extras.alloc_request();
		self.server_extras.templates.loading = true;
		self.server_extras.templates.error = None;
		self.server_extras.templates.preview = None;
		self.server_extras.templates.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: None,
			request,
			action: Box::new(Action::PreviewTemplate { code }),
		})
	}

	pub fn create_guild_from_template(&mut self, req: CreateGuildFromTemplate) -> Option<Command> {
		if self.server_extras.templates.loading || self.server_extras.templates.saving {
			return None;
		}
		if !req.valid() {
			self.server_extras.templates.error = Some("Template guild creation request is invalid");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.templates.error =
				Some("Reconnect to create a server from a template");
			return None;
		}
		let request = self.server_extras.alloc_request();
		self.server_extras.templates.saving = true;
		self.server_extras.templates.error = None;
		self.server_extras.templates.created_guild = None;
		self.server_extras.templates.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: None,
			request,
			action: Box::new(Action::CreateGuildFromTemplate(req)),
		})
	}

	// ---- Vanity URL ----

	pub fn load_vanity_url(&mut self, guild: Id) -> Option<Command> {
		if self.server_extras.vanity.loading || self.server_extras.vanity.saving {
			return None;
		}
		if !self.can_manage_guild(guild) {
			self.server_extras.vanity.error = Some("You need Manage Server to view Vanity URL");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.vanity.error = Some("Reconnect to load Vanity URL");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.vanity.loading = true;
		self.server_extras.vanity.error = None;
		self.server_extras.vanity.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::LoadVanityUrl),
		})
	}

	pub fn update_vanity_url(&mut self, guild: Id, code: Option<String>) -> Option<Command> {
		if self.server_extras.vanity.loading || self.server_extras.vanity.saving {
			return None;
		}
		let normalized = code.map(|c| c.trim().to_owned()).filter(|c| !c.is_empty());
		if !self.can_manage_guild(guild)
			|| normalized.as_deref().is_some_and(|c| !valid_vanity_code(c))
		{
			self.server_extras.vanity.error = Some("Vanity URL code is invalid or unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.vanity.error = Some("Reconnect to update Vanity URL");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.vanity.saving = true;
		self.server_extras.vanity.error = None;
		self.server_extras.vanity.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::UpdateVanityUrl { code: normalized }),
		})
	}

	// ---- Welcome Screen ----

	pub fn load_welcome_screen(&mut self, guild: Id) -> Option<Command> {
		if self.server_extras.welcome_screen.loading || self.server_extras.welcome_screen.saving {
			return None;
		}
		if !self.can_manage_guild(guild) {
			self.server_extras.welcome_screen.error =
				Some("You need Manage Server to edit Welcome Screen");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.welcome_screen.error = Some("Reconnect to load Welcome Screen");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.welcome_screen.loading = true;
		self.server_extras.welcome_screen.error = None;
		self.server_extras.welcome_screen.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::LoadWelcomeScreen),
		})
	}

	pub fn update_welcome_screen(&mut self, guild: Id, screen: WelcomeScreen) -> Option<Command> {
		if self.server_extras.welcome_screen.loading || self.server_extras.welcome_screen.saving {
			return None;
		}
		if !self.can_manage_guild(guild) || !screen.valid() {
			self.server_extras.welcome_screen.error =
				Some("Welcome Screen configuration is invalid or unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.welcome_screen.error = Some("Reconnect to save Welcome Screen");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.welcome_screen.saving = true;
		self.server_extras.welcome_screen.error = None;
		self.server_extras.welcome_screen.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::UpdateWelcomeScreen(screen)),
		})
	}

	// ---- Admin Onboarding ----

	pub fn load_admin_onboarding(&mut self, guild: Id) -> Option<Command> {
		if self.server_extras.onboarding.loading || self.server_extras.onboarding.saving {
			return None;
		}
		if !self.can_manage_guild(guild) {
			self.server_extras.onboarding.error = Some("You need Manage Server to edit Onboarding");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.onboarding.error = Some("Reconnect to load Onboarding settings");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.onboarding.loading = true;
		self.server_extras.onboarding.error = None;
		self.server_extras.onboarding.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::LoadAdminOnboarding),
		})
	}

	pub fn update_admin_onboarding(
		&mut self,
		guild: Id,
		onboarding: AdminOnboarding,
	) -> Option<Command> {
		if self.server_extras.onboarding.loading || self.server_extras.onboarding.saving {
			return None;
		}
		if !self.can_manage_guild(guild) || onboarding.guild_id != guild || !onboarding.valid() {
			self.server_extras.onboarding.error =
				Some("Onboarding configuration is invalid or unauthorized");
			return None;
		}
		if !self.server_extras_online() {
			self.server_extras.onboarding.error = Some("Reconnect to save Onboarding settings");
			return None;
		}
		self.server_extras.switch_guild(guild);
		let request = self.server_extras.alloc_request();
		self.server_extras.onboarding.saving = true;
		self.server_extras.onboarding.error = None;
		self.server_extras.onboarding.pending_request = Some(request);
		Some(Command::ServerExtras {
			guild: Some(guild),
			request,
			action: Box::new(Action::UpdateAdminOnboarding(Box::new(onboarding))),
		})
	}

	pub fn clear_server_extras(&mut self) {
		let saving = self.server_extras.automod.saving
			|| self.server_extras.soundboard.saving
			|| self.server_extras.widget.saving
			|| self.server_extras.templates.saving
			|| self.server_extras.vanity.saving
			|| self.server_extras.welcome_screen.saving
			|| self.server_extras.onboarding.saving;
		if !saving {
			self.server_extras.reset();
		}
	}

	pub(crate) fn reject_server_extras(&mut self, request: u64) {
		const MSG: &str = "Server settings request was not queued; try again";
		macro_rules! clear_slot {
			($slot:expr) => {
				if $slot.pending_request == Some(request) {
					$slot.pending_request = None;
					$slot.loading = false;
					$slot.saving = false;
					$slot.error = Some(MSG);
				}
			};
		}
		clear_slot!(self.server_extras.automod);
		clear_slot!(self.server_extras.soundboard);
		clear_slot!(self.server_extras.widget);
		clear_slot!(self.server_extras.templates);
		clear_slot!(self.server_extras.vanity);
		clear_slot!(self.server_extras.welcome_screen);
		clear_slot!(self.server_extras.onboarding);
	}

	pub(crate) fn invalidate_server_extras(&mut self, failure: Option<Failure>) {
		let label = failure.map(Failure::label);
		macro_rules! invalidate_slot {
			($slot:expr) => {
				let had_pending = $slot.pending_request.take().is_some();
				$slot.loading = false;
				$slot.saving = false;
				if had_pending {
					$slot.error = label.or(Some("Disconnected; reload to continue"));
				}
			};
		}
		invalidate_slot!(self.server_extras.automod);
		invalidate_slot!(self.server_extras.soundboard);
		invalidate_slot!(self.server_extras.widget);
		invalidate_slot!(self.server_extras.templates);
		invalidate_slot!(self.server_extras.vanity);
		invalidate_slot!(self.server_extras.welcome_screen);
		invalidate_slot!(self.server_extras.onboarding);
		if failure.is_some() {
			self.server_extras.automod.items = None;
			self.server_extras.soundboard.items = None;
			self.server_extras.widget.data = None;
			self.server_extras.templates.items = None;
			self.server_extras.vanity.data = None;
			self.server_extras.welcome_screen.data = None;
			self.server_extras.onboarding.data = None;
		}
	}

	pub(crate) fn prune_server_extras_access(&mut self) {
		let Some(guild) = self.server_extras.guild else {
			return;
		};
		if !self.can_view_soundboard(guild) {
			self.server_extras.reset();
			return;
		}
		if !self.can_manage_guild(guild) {
			self.server_extras.automod = AutoModState::default();
			self.server_extras.widget = WidgetState::default();
			self.server_extras.templates.items = None;
			if self.server_extras.templates.pending_request.is_some()
				&& self.server_extras.templates.preview.is_none()
			{
				self.server_extras.templates.loading = false;
				self.server_extras.templates.saving = false;
				self.server_extras.templates.pending_request = None;
			}
			self.server_extras.vanity = VanityState::default();
			self.server_extras.welcome_screen = WelcomeScreenState::default();
			self.server_extras.onboarding = AdminOnboardingState::default();
		}
	}

	pub(crate) fn apply_server_extras(
		&mut self,
		guild: Option<Id>,
		request: u64,
		result: Result<Outcome, Failure>,
	) {
		if let Err(failure) = &result
			&& failure.ends_session()
			&& *failure != Failure::Capacity
		{
			self.fail(*failure);
			return;
		}

		// AutoMod
		if self.server_extras.automod.pending_request == Some(request) {
			self.server_extras.automod.pending_request = None;
			self.server_extras.automod.loading = false;
			self.server_extras.automod.saving = false;
			if guild
				.is_none_or(|g| Some(g) != self.server_extras.guild || !self.can_manage_automod(g))
			{
				self.server_extras.automod = AutoModState::default();
				return;
			}
			match result {
				Ok(Outcome::AutoModRules(rules))
					if rules.len() <= MAX_AUTOMOD_RULES
						&& rules.iter().all(|r| r.valid() && Some(r.guild_id) == guild) =>
				{
					self.server_extras.automod.items = Some(rules);
					self.server_extras.automod.error = None;
					self.server_extras.automod.revision =
						self.server_extras.automod.revision.wrapping_add(1);
				}
				Ok(Outcome::AutoModRuleSaved(rule))
					if rule.valid() && Some(rule.guild_id) == guild =>
				{
					let items = self
						.server_extras
						.automod
						.items
						.get_or_insert_with(Vec::new);
					if let Some(existing) = items.iter_mut().find(|r| r.id == rule.id) {
						*existing = *rule;
					} else if items.len() < MAX_AUTOMOD_RULES {
						items.push(*rule);
					}
					self.server_extras.automod.error = None;
					self.server_extras.automod.revision =
						self.server_extras.automod.revision.wrapping_add(1);
				}
				Ok(Outcome::AutoModRuleDeleted { rule_id }) => {
					if let Some(items) = self.server_extras.automod.items.as_mut() {
						items.retain(|r| r.id != rule_id);
					}
					self.server_extras.automod.error = None;
					self.server_extras.automod.revision =
						self.server_extras.automod.revision.wrapping_add(1);
				}
				Err(failure) => self.server_extras.automod.error = Some(failure.label()),
				Ok(_) => {
					self.server_extras.automod.error =
						Some("AutoMod response was invalid or exceeded safe bounds");
				}
			}
			return;
		}

		// Soundboard
		if self.server_extras.soundboard.pending_request == Some(request) {
			self.server_extras.soundboard.pending_request = None;
			self.server_extras.soundboard.loading = false;
			self.server_extras.soundboard.saving = false;
			if guild
				.is_none_or(|g| Some(g) != self.server_extras.guild || !self.can_view_soundboard(g))
			{
				self.server_extras.soundboard = SoundboardState::default();
				return;
			}
			match result {
				Ok(Outcome::SoundboardSounds(sounds))
					if sounds.len() <= MAX_SOUNDBOARD_SOUNDS
						&& sounds.iter().all(SoundboardSound::valid) =>
				{
					self.server_extras.soundboard.items = Some(sounds);
					self.server_extras.soundboard.error = None;
					self.server_extras.soundboard.revision =
						self.server_extras.soundboard.revision.wrapping_add(1);
				}
				Ok(Outcome::SoundboardSoundSaved(sound)) if sound.valid() => {
					let items = self
						.server_extras
						.soundboard
						.items
						.get_or_insert_with(Vec::new);
					if let Some(existing) = items.iter_mut().find(|s| s.sound_id == sound.sound_id)
					{
						*existing = *sound;
					} else if items.len() < MAX_SOUNDBOARD_SOUNDS {
						items.push(*sound);
					}
					self.server_extras.soundboard.error = None;
					self.server_extras.soundboard.revision =
						self.server_extras.soundboard.revision.wrapping_add(1);
				}
				Ok(Outcome::SoundboardSoundDeleted { sound_id }) => {
					if let Some(items) = self.server_extras.soundboard.items.as_mut() {
						items.retain(|s| s.sound_id != sound_id);
					}
					self.server_extras.soundboard.error = None;
					self.server_extras.soundboard.revision =
						self.server_extras.soundboard.revision.wrapping_add(1);
				}
				Err(failure) => self.server_extras.soundboard.error = Some(failure.label()),
				Ok(_) => {
					self.server_extras.soundboard.error =
						Some("Soundboard response was invalid or exceeded safe bounds");
				}
			}
			return;
		}

		// Widget
		if self.server_extras.widget.pending_request == Some(request) {
			self.server_extras.widget.pending_request = None;
			self.server_extras.widget.loading = false;
			self.server_extras.widget.saving = false;
			if guild
				.is_none_or(|g| Some(g) != self.server_extras.guild || !self.can_manage_guild(g))
			{
				self.server_extras.widget = WidgetState::default();
				return;
			}
			match result {
				Ok(Outcome::Widget(settings)) if settings.valid() => {
					self.server_extras.widget.data = Some(settings);
					self.server_extras.widget.error = None;
					self.server_extras.widget.revision =
						self.server_extras.widget.revision.wrapping_add(1);
				}
				Err(failure) => self.server_extras.widget.error = Some(failure.label()),
				Ok(_) => {
					self.server_extras.widget.error = Some("Widget response was invalid");
				}
			}
			return;
		}

		// Templates (both guild-scoped CRUD and non-guild preview / create-from-template)
		if self.server_extras.templates.pending_request == Some(request) {
			self.server_extras.templates.pending_request = None;
			self.server_extras.templates.loading = false;
			self.server_extras.templates.saving = false;
			if let Some(g) = guild
				&& (Some(g) != self.server_extras.guild || !self.can_manage_guild(g))
			{
				self.server_extras.templates.items = None;
				return;
			}
			match result {
				Ok(Outcome::Templates(items))
					if items.len() <= MAX_GUILD_TEMPLATES
						&& items.iter().all(GuildTemplate::valid) =>
				{
					self.server_extras.templates.items = Some(items);
					self.server_extras.templates.error = None;
					self.server_extras.templates.revision =
						self.server_extras.templates.revision.wrapping_add(1);
				}
				Ok(Outcome::TemplateSaved(template)) if template.valid() => {
					let items = self
						.server_extras
						.templates
						.items
						.get_or_insert_with(Vec::new);
					if let Some(existing) = items.iter_mut().find(|t| t.code == template.code) {
						*existing = *template;
					} else if items.len() < MAX_GUILD_TEMPLATES {
						items.push(*template);
					}
					self.server_extras.templates.error = None;
					self.server_extras.templates.revision =
						self.server_extras.templates.revision.wrapping_add(1);
				}
				Ok(Outcome::TemplateDeleted { code }) => {
					if let Some(items) = self.server_extras.templates.items.as_mut() {
						items.retain(|t| t.code != code);
					}
					self.server_extras.templates.error = None;
					self.server_extras.templates.revision =
						self.server_extras.templates.revision.wrapping_add(1);
				}
				Ok(Outcome::TemplatePreview(template)) if template.valid() => {
					self.server_extras.templates.preview = Some(*template);
					self.server_extras.templates.error = None;
					self.server_extras.templates.revision =
						self.server_extras.templates.revision.wrapping_add(1);
				}
				Ok(Outcome::GuildCreatedFromTemplate(id)) if id.0 != 0 => {
					self.server_extras.templates.created_guild = Some(id);
					self.server_extras.templates.error = None;
					self.server_extras.templates.revision =
						self.server_extras.templates.revision.wrapping_add(1);
					self.status = "Server created from template · waiting for Discord to load it";
				}
				Err(failure) => self.server_extras.templates.error = Some(failure.label()),
				Ok(_) => {
					self.server_extras.templates.error =
						Some("Template response was invalid or exceeded safe bounds");
				}
			}
			return;
		}

		// Vanity URL
		if self.server_extras.vanity.pending_request == Some(request) {
			self.server_extras.vanity.pending_request = None;
			self.server_extras.vanity.loading = false;
			self.server_extras.vanity.saving = false;
			if guild
				.is_none_or(|g| Some(g) != self.server_extras.guild || !self.can_manage_guild(g))
			{
				self.server_extras.vanity = VanityState::default();
				return;
			}
			match result {
				Ok(Outcome::VanityUrl(vanity)) if vanity.valid() => {
					self.server_extras.vanity.data = Some(vanity);
					self.server_extras.vanity.error = None;
					self.server_extras.vanity.revision =
						self.server_extras.vanity.revision.wrapping_add(1);
				}
				Err(failure) => self.server_extras.vanity.error = Some(failure.label()),
				Ok(_) => {
					self.server_extras.vanity.error = Some("Vanity URL response was invalid");
				}
			}
			return;
		}

		// Welcome Screen
		if self.server_extras.welcome_screen.pending_request == Some(request) {
			self.server_extras.welcome_screen.pending_request = None;
			self.server_extras.welcome_screen.loading = false;
			self.server_extras.welcome_screen.saving = false;
			if guild
				.is_none_or(|g| Some(g) != self.server_extras.guild || !self.can_manage_guild(g))
			{
				self.server_extras.welcome_screen = WelcomeScreenState::default();
				return;
			}
			match result {
				Ok(Outcome::WelcomeScreen(screen)) if screen.valid() => {
					self.server_extras.welcome_screen.data = Some(screen);
					self.server_extras.welcome_screen.error = None;
					self.server_extras.welcome_screen.revision =
						self.server_extras.welcome_screen.revision.wrapping_add(1);
				}
				Err(failure) => self.server_extras.welcome_screen.error = Some(failure.label()),
				Ok(_) => {
					self.server_extras.welcome_screen.error =
						Some("Welcome Screen response was invalid");
				}
			}
			return;
		}

		// Admin Onboarding
		if self.server_extras.onboarding.pending_request == Some(request) {
			self.server_extras.onboarding.pending_request = None;
			self.server_extras.onboarding.loading = false;
			self.server_extras.onboarding.saving = false;
			if guild
				.is_none_or(|g| Some(g) != self.server_extras.guild || !self.can_manage_guild(g))
			{
				self.server_extras.onboarding = AdminOnboardingState::default();
				return;
			}
			match result {
				Ok(Outcome::AdminOnboarding(onboarding))
					if onboarding.valid() && Some(onboarding.guild_id) == guild =>
				{
					self.server_extras.onboarding.data = Some(*onboarding);
					self.server_extras.onboarding.error = None;
					self.server_extras.onboarding.revision =
						self.server_extras.onboarding.revision.wrapping_add(1);
				}
				Err(failure) => self.server_extras.onboarding.error = Some(failure.label()),
				Ok(_) => {
					self.server_extras.onboarding.error =
						Some("Onboarding response was invalid or exceeded safe bounds");
				}
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use crate::{Envelope, Event};

	fn owner_state() -> State {
		let mut state = State {
			auth: AuthState::Authenticated,
			gateway_connected: true,
			user: Some(model::User {
				id: Id(1),
				name: "Owner".into(),
				avatar: None,
				webhook: false,
				kind: model::AccountKind::Human,
				discriminator: 0,
				primary_guild: None,
				cosmetics: None,
			}),
			guilds: vec![model::Guild {
				id: Id(10),
				name: "Guild".into(),
				icon: None,
				banner: None,
				emojis: None,
				stickers: None,
				default_message_notifications: None,
			}],
			..State::default()
		};
		state.permissions.guilds.insert(
			Id(10),
			p::Guild {
				id: Id(10),
				owner: Some(Id(1)),
				roles: None,
				member: None,
			},
		);
		state
	}

	#[test]
	fn server_extras_tracks_requests_rejects_stale_and_clears_on_reject() {
		let mut state = owner_state();

		let Command::ServerExtras { guild, request, .. } =
			state.load_automod_rules(Id(10)).unwrap()
		else {
			panic!()
		};
		assert_eq!(guild, Some(Id(10)));
		// Stale response ignored.
		state.apply(Envelope {
			generation: state.generation,
			event: Event::ServerExtras {
				guild,
				request: request + 50,
				result: Ok(Outcome::AutoModRules(vec![])),
			},
		});
		assert!(state.server_extras.automod.loading);

		state.apply(Envelope {
			generation: state.generation,
			event: Event::ServerExtras {
				guild,
				request,
				result: Ok(Outcome::AutoModRules(vec![])),
			},
		});
		assert!(!state.server_extras.automod.loading);
		assert!(
			state
				.server_extras
				.automod
				.items
				.as_ref()
				.unwrap()
				.is_empty()
		);

		let cmd = state.load_guild_widget(Id(10)).unwrap();
		assert!(state.server_extras.widget.loading);
		state.command_rejected(cmd);
		assert!(!state.server_extras.widget.loading);
		assert!(state.server_extras.widget.error.is_some());

		let Command::ServerExtras {
			guild: None,
			request,
			..
		} = state
			.create_guild_from_template(CreateGuildFromTemplate {
				code: "tpl123".into(),
				name: "New Server".into(),
				icon: None,
			})
			.unwrap()
		else {
			panic!()
		};
		state.apply(Envelope {
			generation: state.generation,
			event: Event::ServerExtras {
				guild: None,
				request,
				result: Ok(Outcome::GuildCreatedFromTemplate(Id(777))),
			},
		});
		assert_eq!(state.server_extras.templates.created_guild, Some(Id(777)));
	}
}
