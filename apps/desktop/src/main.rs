#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]
mod app_settings;
mod asset_pickers;
mod audio;
mod avatars;
mod cache;
mod captcha;
mod clipboard;
mod connection;
mod credentials;
#[cfg(feature = "demo")]
mod demo;
mod downloads;
mod extension_app;
mod extension_bridge;
mod extension_data;
mod extensions;
mod font_import;
mod game_activity;
mod game_mentions;
mod gpu;
mod gpu_video;
mod interaction_uploads;
mod native_login;
mod notification_runtime;
mod notification_sounds;
mod pointer;
mod proxy_auth;
mod reading_settings;
mod registered_games;
#[cfg(target_os = "linux")]
mod round_corners;
mod screen;
mod sign_in;
mod soundboard_audio;
mod spotify;
mod startup;
mod toggle_setting;
mod tray_window;
mod updater;
mod uploads;
mod video;
mod voice;
mod voice_recorder;
mod watch;
use client_core::{
	Command, Envelope, Event, State,
	auth::{AuthState, Failure, SessionSecret},
};
use eframe::egui;
use model::Delivery;
use std::{sync::Arc, time::Duration};
use zeroize::Zeroizing;

/// Run explicit offline checks before native startup, or launch the configured desktop client.
fn main() -> eframe::Result {
	let camera_gateway_check = std::env::args().any(|arg| arg == "--demo-check-camera-gateway");
	let camera_gateway_capture = std::env::args().any(|arg| {
		arg == "--demo-camera-gateway-evidence"
			|| arg.starts_with("--demo-camera-gateway-evidence=")
	});
	if camera_gateway_check || camera_gateway_capture {
		let args: Vec<String> = std::env::args().collect();
		if !args.iter().any(|arg| arg == "--demo") {
			eprintln!(
				"Camera Gateway evidence requires --demo; no application startup was attempted."
			);
			std::process::exit(2);
		}
		#[cfg(all(debug_assertions, feature = "demo"))]
		{
			if camera_gateway_check && camera_gateway_capture {
				eprintln!("Choose either the offline check or native evidence capture.");
				std::process::exit(2);
			}
			if camera_gateway_check {
				demo::camera_gateway::check();
				return Ok(());
			}
			let output = args
				.iter()
				.find_map(|arg| arg.strip_prefix("--demo-camera-gateway-evidence="))
				.filter(|path| !path.is_empty())
				.map(std::path::PathBuf::from)
				.unwrap_or_else(|| {
					eprintln!("Evidence output path must not be empty.");
					std::process::exit(2);
				});
			return demo::camera_gateway::capture(output);
		}
		#[cfg(not(all(debug_assertions, feature = "demo")))]
		{
			eprintln!("Camera Gateway evidence requires a debug build with --features demo.");
			std::process::exit(2);
		}
	}
	platform::memory::tune_allocator();
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-pr565")
	{
		ui::debug_pr565(
			test_support::demo_state(),
			test_support::message(1, model::Id(20)).author,
		);
		avatars::debug_profile_resolution_check();
		ui::MessagingUi::debug_call_membership_check(test_support::call_demo_state());
		let runtime = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap();
		uploads::debug_reservation_check(runtime.handle());
		discord_gateway::debug_voice_state_retry_check();
		ui::MessagingUi::debug_double_click_reaction_check(
			test_support::demo_state(),
			test_support::message(60_000 << 22, model::Id(20)),
		);
		local_store::LocalStore::debug_double_click_reaction_check();
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-window-geometry")
	{
		app_settings::debug_window_geometry_check();
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-voice-preferences")
	{
		cache::debug_voice_preferences_check();
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-heic")
	{
		avatars::debug_heic_check();
		uploads::debug_heic_check();
		println!(
			"Offline HEIC check passed: brand recognition, malformed rejection, upload preview admission, decoded aspect ratio and 4096px original viewer routing. Valid synthetic 6000x4000 HEIC decoding and scaling checked on Windows; owner photos unverified."
		);
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-resume-send")
	{
		discord_gateway::debug_recovery_check();
		ui::debug_resume_send_check(test_support::demo_state());
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-audio")
	{
		audio::debug_voice_message_check();
		println!(
			"Offline audio check passed: 24 MiB admission and complete range decoding, bounded buffering."
		);
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-call-cues")
	{
		voice::debug_call_cues_check();
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-fonts")
	{
		font_import::debug_check();
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-customization")
	{
		font_import::debug_check();
		let mut state = test_support::chat_demo_state();
		let mut permissions = test_support::permission_snapshot(&state);
		for guild in &mut permissions.guilds {
			guild.owner = state.user.as_ref().map(|user| user.id);
		}
		state.permissions.replace(permissions).unwrap();
		ui::debug_channel_creation(state);
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-spotify")
	{
		spotify::debug_check();
		discord_api::spotify::debug_check();
		discord_gateway::debug_spotify_check();
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-forward")
	{
		let mut state = test_support::demo_state();
		ui::debug_forward_check(&mut state);
		println!(
			"Forward debug check passed: picker, bounded destinations, optional note, draft preservation and queue rejection."
		);
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-notification-badge")
	{
		notification_runtime::debug_badge_check();
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-notification-click")
	{
		let mut state = test_support::demo_state();
		for channel in [model::Id(22), model::Id(20)] {
			let target = platform::notifications::debug_activation_check(channel);
			state.select(target);
			assert_eq!(state.selected, Some(channel));
		}
		println!(
			"Notification click debug check passed: DM/guild navigation and stale click rejection."
		);
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-settings-sliders")
	{
		ui::design::debug_slider_check();
		return Ok(());
	}

	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-mic-preview")
	{
		voice::debug_mic_preview_check();
		return Ok(());
	}

	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-components")
	{
		demo::components::check();
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-suggestion-clicks")
	{
		let mut state = test_support::demo_state();
		let channel = state
			.channels
			.iter()
			.find(|c| c.guild.is_some() && c.kind == 0)
			.unwrap()
			.id;
		state.select(channel);
		state.gateway_connected = true;
		ui::debug_suggestion_pointer_check(&mut state, channel);
		println!(
			"Suggestion pointer debug check passed: members, emoji and channels insert on click without sending."
		);
		return Ok(());
	}

	#[cfg(all(debug_assertions, feature = "demo"))]
	if std::env::args().any(|arg| arg == "--demo")
		&& std::env::args().any(|arg| arg == "--demo-check-member-search")
	{
		let mut state = test_support::demo_state();
		let channel = state
			.channels
			.iter()
			.find(|c| c.guild.is_some() && c.kind == 0)
			.unwrap()
			.id;
		state.select(channel);
		state.gateway_connected = true;
		let Some(Command::MemberSearch(request)) = state.search_members(channel, "Outside", 0)
		else {
			panic!("search should be permitted");
		};
		let event = discord_gateway::debug_member_search_check(request.clone());
		state.apply(Envelope {
			generation: state.generation,
			event,
		});
		ui::debug_member_search_check(&state, channel);
		let Some(Command::MemberSearch(_)) = state.search_members(channel, "Replacement", 0) else {
			panic!("replacement search");
		};
		state.apply(Envelope {
			generation: state.generation,
			event: Event::MemberSearch {
				request,
				result: Ok(vec![]),
			},
		});
		assert!(
			!state.member_search[0].finished,
			"stale result must be ignored"
		);
		state.demo = false;
		let user = model::Id(987654321);
		let Some(Command::MemberSearch(author_request)) = state.request_author_members(&[user])
		else {
			panic!("visible author lookup should be permitted");
		};
		assert!(state.request_author_members(&[user]).is_none());
		let guild = author_request.guild;
		let mut event = discord_gateway::debug_member_search_check(author_request);
		let role = model::Id(987654322);
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Permissions(client_core::permissions::Event::Role {
				guild,
				role: model::permissions::Role {
					id: role,
					name: "Verified".into(),
					color: 0x00ff00,
					secondary_color: None,
					tertiary_color: None,
					position: 1,
					hoist: false,
					managed: false,
					bits: 0,
				},
			}),
		});
		if let Event::MemberSearch {
			result: Ok(rows), ..
		} = &mut event
		{
			rows[0].roles = vec![role];
		}
		let mut message = test_support::message(987654323, channel);
		message.author.id = user;
		message.author_roles.clear();
		state.members = None;
		assert_eq!(state.message_author_color(&message), None);
		state.apply(Envelope {
			generation: state.generation,
			event,
		});
		assert_eq!(state.message_author_color(&message), Some(0x00ff00));
		assert!(state.request_author_members(&[user]).is_none());
		assert_eq!(
			state.member_search[0].request.as_ref().unwrap().query,
			"Replacement"
		);

		println!(
			"Member search debug check passed: remote mentions and visible-author role colors use bounded, independent Gateway lookups."
		);
		return Ok(());
	}

	let demo = std::env::args().any(|arg| arg == "--demo");
	let start_minimized = startup::minimized_launch(demo, std::env::args());
	if !cfg!(feature = "demo")
		&& std::env::args().any(|arg| arg == "--demo" || arg.starts_with("--demo-"))
	{
		eprintln!("Demo support is not included; rebuild with --features demo and run with --demo");
		std::process::exit(2);
	}
	// Fixture runs may overlap; real launches show the running client instead of duplicating it.
	let mut instance = if demo {
		platform::single_instance::Instance::default()
	} else {
		match platform::single_instance::claim() {
			platform::single_instance::Launch::Primary(instance) => instance,
			platform::single_instance::Launch::Forwarded => return Ok(()),
		}
	};
	let frame_sample = std::env::args()
		.find_map(|arg| arg.strip_prefix("--demo-frame-sample").map(str::to_owned))
		.map(|value| {
			parse_frame_sample(
				demo && std::env::args().any(|arg| arg == "--demo-friends"),
				&value,
			)
			.unwrap_or_else(|reason| {
				eprintln!("{reason}");
				std::process::exit(2);
			})
		});
	#[cfg(feature = "demo")]
	if demo && std::env::args().any(|arg| arg == "--demo-check-polls") {
		demo::polls::check();
		return Ok(());
	}
	#[cfg(feature = "demo")]
	if demo && std::env::args().any(|arg| arg == "--demo-check-access-marks") {
		demo::access_marks::check();
		return Ok(());
	}
	#[cfg(feature = "demo")]
	if demo && std::env::args().any(|arg| arg == "--demo-check-switcher") {
		demo::dm::check();
		return Ok(());
	}
	#[cfg(feature = "demo")]
	if demo && std::env::args().any(|arg| arg == "--demo-check-slash-commands") {
		demo::slash::check();
		return Ok(());
	}
	#[cfg(feature = "demo")]
	if demo && std::env::args().any(|arg| arg == "--demo-check-forum-sidebar") {
		demo::post_menu::check_sidebar();
		return Ok(());
	}
	#[cfg(feature = "demo")]
	if demo && std::env::args().any(|arg| arg == "--demo-check-post-menu") {
		demo::post_menu::check();
		return Ok(());
	}
	#[cfg(all(debug_assertions, feature = "demo"))]
	if demo && std::env::args().any(|arg| arg == "--demo-check-image-sharing") {
		let mut state = test_support::demo_state();
		let selection = ui::debug_image_sharing(&mut state);
		let channel = state.selected.unwrap();
		let ctx = egui::Context::default();
		let runtime = tokio::runtime::Runtime::new().expect("offline artwork runtime");
		let mut uploads = uploads::Uploads::default();
		for newer_draft in [None, Some("Next message")] {
			state.drafts.insert(channel, selection.1.clone());
			uploads
				.start_image_share(
					state.generation,
					channel,
					selection.clone(),
					runtime.handle(),
					&ctx,
					true,
				)
				.unwrap();
			assert!(uploads.image_send(&mut state, true).is_none());
			if let Some(text) = newer_draft {
				state.drafts.insert(channel, text.into());
			}
			runtime.block_on(async {
				tokio::time::timeout(std::time::Duration::from_secs(5), async {
					while uploads.busy() {
						uploads.poll(state.generation, Some(channel), true, &ctx);
						tokio::task::yield_now().await;
					}
				})
				.await
				.unwrap();
			});
			assert!(uploads.take_notice().is_none());
			assert!(
				matches!(uploads.image_send(&mut state, true), Some(Command::Send { content, .. }) if content.is_empty())
			);
			assert_eq!(state.drafts.get(&channel).map(String::as_str), newer_draft);
			assert_eq!(
				uploads
					.take_source(state.generation, channel)
					.unwrap()
					.len(),
				2
			);
			assert!(uploads.image_send(&mut state, true).is_none());
		}
		println!(
			"Offline artwork composition passed: explicit Send, inline previews, Markdown with text, attachment batches, newer drafts and no restore button while sending."
		);
		return Ok(());
	}
	#[cfg(feature = "demo")]
	if demo && std::env::args().any(|arg| arg == "--demo-check-extensions") {
		demo_check_extensions();
		return Ok(());
	}
	#[cfg(feature = "demo")]
	if demo && std::env::args().any(|arg| arg == "--demo-check-updates") {
		demo_check_updates();
		return Ok(());
	}
	// Native GPU/window capabilities are selected before the first window exists.
	// Read all small startup singletons and the active workspace snapshot in one fast
	// read-only SQLite transaction before handing the connection to the storage worker.
	let store = (!demo).then(local_store::LocalStore::open_default);
	let startup_bundle = match &store {
		Some(Ok(store)) => store.load_startup_bundle().ok(),
		_ => None,
	};
	let preferences = match (&startup_bundle, &store) {
		(Some(bundle), _) => bundle.app_preferences.clone(),
		(None, Some(Ok(store))) => store.app_preferences(),
		(None, Some(Err(error))) => Err(*error),
		(None, None) => Ok(local_store::AppPreferences::default()),
	};
	let store = store.and_then(Result::ok);
	// The owner's saved log level takes effect before the window, so an early defect leaves a
	// trace instead of a description that has to be reconstructed afterwards.
	let log_directory = local_store::data_dir().ok().map(|root| root.join("logs"));
	// Discord's cookies make each launch the same device to the service.
	if !demo && let Ok(root) = local_store::data_dir() {
		for sub in ["tokens", "themes", "plugins", "logs"] {
			let _ = std::fs::create_dir_all(root.join(sub));
		}
		discord_api::device::keep_in(root.join("discord-device.json"));
	}
	if !demo && let Some(directory) = &log_directory {
		let level = env_diagnostics_level()
			.or_else(|| preferences.as_ref().ok().map(|saved| saved.diagnostics_log));
		if let Some(level) = level {
			diagnostics::install(level, directory.clone());
		}
	}
	diagnostics::record_fields(
		diagnostics::Category::App,
		diagnostics::Level::Info,
		"started",
		&[
			("version", env!("CARGO_PKG_VERSION").into()),
			("os", std::env::consts::OS.into()),
			("arch", std::env::consts::ARCH.into()),
		],
	);
	let (
		gpu_preference,
		graphics_api,
		transparency_available,
		hide_window_decorations,
		window_geometry,
		custom_title_bar,
	) = {
		// First launch has no saved preferences; use their defaults (custom title bar on).
		let defaults = local_store::AppPreferences::default();
		let value = preferences.as_ref().unwrap_or(&defaults);
		(
			value.gpu_preference,
			value.graphics_api,
			value.transparency_blur,
			value.hide_window_decorations || value.custom_title_bar,
			value.window_geometry,
			cfg!(target_os = "linux") && value.custom_title_bar,
		)
	};
	#[cfg(feature = "demo")]
	let transparency_available =
		transparency_available || demo && std::env::args().any(|arg| arg == "--demo-transparency");
	#[cfg(target_os = "windows")]
	let icon = include_bytes!("../../../packaging/windows/mashcord.png").as_slice();
	#[cfg(target_os = "linux")]
	let icon = include_bytes!("../../../packaging/linux/hicolor/256x256/apps/mashcord.png").as_slice();
	let options = eframe::NativeOptions {
		viewport: {
			let builder = egui::ViewportBuilder::default()
				// The custom Linux title bar needs alpha for its rounded corners.
				.with_transparent(transparency_available || custom_title_bar)
				.with_inner_size(
					window_geometry
						.map_or(app_settings::DEFAULT_WINDOW_SIZE, |geometry| geometry.size)
						.map(|value| value as f32),
				)
				// Maximize before the first configure so the first frame is not painted small.
				.with_maximized(
					cfg!(target_os = "linux")
						&& window_geometry.is_some_and(|geometry| geometry.maximized),
				)
				.with_min_inner_size(app_settings::MIN_WINDOW_SIZE.map(|size| size as f32))
				.with_active(!start_minimized)
				.with_app_id("cz.viceverse.mashcord");
			#[cfg(any(target_os = "windows", target_os = "linux"))]
			let builder = builder
				.with_icon(eframe::icon_data::from_png_bytes(icon).expect("bundled app icon"));
			if cfg!(target_os = "macos") {
				// Discord-style inline title bar: traffic lights sit over the app's own strip.
				// eframe swaps in the egui logo when no icon is set; an empty icon keeps the
				// bundle's MashCord.icns in the Dock and app switcher.
				builder
					.with_icon(egui::IconData::default())
					.with_title_shown(false)
					.with_titlebar_shown(false)
					.with_fullsize_content_view(true)
			} else if cfg!(target_os = "windows") {
				// The app paints its own caption strip and buttons; see `ui::design::window_controls`.
				builder.with_decorations(false)
			} else if cfg!(target_os = "linux") {
				builder.with_decorations(!hide_window_decorations)
			} else {
				builder
			}
		},
		renderer: eframe::Renderer::Wgpu,
		wgpu_options: eframe::egui_wgpu::WgpuConfiguration {
			wgpu_setup: eframe::egui_wgpu::WgpuSetup::CreateNew(gpu::setup(
				gpu_preference,
				graphics_api,
				transparency_available,
			)),
			// Keep cursor-driven redraws synchronized even where AutoVsync selects FifoRelaxed,
			// while allowing 2 queued frames so 60 FPS video avoids CPU/GPU pipeline stalls.
			surface: eframe::egui_wgpu::SurfaceConfig {
				present_mode: eframe::wgpu::PresentMode::Fifo,
				desired_maximum_frame_latency: Some(2),
				..eframe::egui_wgpu::SurfaceConfig::LOW_LATENCY
			},
			..Default::default()
		},
		persist_window: false,
		persistence_path: None,
		..Default::default()
	};
	let result = eframe::run_native(
		"MashCord",
		options,
		Box::new(move |cc| {
			let mut desktop = Desktop::new(
				cc,
				demo,
				frame_sample,
				transparency_available,
				preferences,
				startup_bundle,
				store,
			)?;
			let wake = cc.egui_ctx.clone();
			instance.listen(
				desktop.window.clone(),
				desktop.tray_window.restorer(),
				move || wake.request_repaint(),
			);
			desktop.instance = instance;
			if let Some(geometry) = window_geometry {
				app_settings::restore_window_geometry(&desktop.window, geometry);
				desktop.maximize_after_show =
					geometry.maximized && app_settings::maximize_after_show(&desktop.window);
			}
			if start_minimized {
				cc.egui_ctx
					.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
			}
			Ok(Box::new(desktop))
		}),
	);
	// Quitting mid-share drops media workers that are still closing their encoders, and
	// NVIDIA's exit handlers crash or deadlock if the process exits during that teardown.
	if !discord_voice::wait_for_media_threads(std::time::Duration::from_secs(5)) {
		eprintln!("Screen or camera capture was still closing when MashCord exited.");
	}
	result
}
/// Offline updater flow and settings rendering; never opens an account or installs a package.
#[cfg(feature = "demo")]
fn demo_check_updates() {
	updater::debug_check().expect("offline updater validation");
	let ctx = egui::Context::default();
	ui::fonts::install(&ctx);
	ui::design::apply(&ctx);
	let runtime = tokio::runtime::Builder::new_current_thread()
		.enable_all()
		.build()
		.unwrap();
	let mut updater = updater::Updater::new(true);
	let mut messaging = ui::MessagingUi::default();
	messaging.build.version = env!("CARGO_PKG_VERSION");
	messaging.updates.auto_update = false;
	messaging.updates.check_requested = true;
	assert!(!updater.sync(&ctx, &runtime, &mut messaging.updates, false));
	assert!(messaging.updates.available && !messaging.updates.ready);
	assert!(!messaging.updates.log.is_empty());
	messaging.updates.download_requested = true;
	assert!(!updater.sync(&ctx, &runtime, &mut messaging.updates, false));
	assert!(messaging.updates.ready);
	messaging.updates.restart_requested = true;
	assert!(!updater.sync(&ctx, &runtime, &mut messaging.updates, false));
	let restored: local_store::AppPreferences = serde_json::from_str("{}").unwrap();
	assert!(!restored.auto_update && restored.update_nightly);
	let mut settings = app_settings::Settings::default();
	messaging.updates.nightly = true;
	settings.observe(&messaging);
	let encoded = serde_json::to_string(&settings.current).unwrap();
	settings.current = serde_json::from_str(&encoded).unwrap();
	settings.apply(&mut messaging);
	assert!(!messaging.updates.auto_update && messaging.updates.nightly);
	messaging.open_update_settings();
	let mut state = test_support::demo_state();
	for size in [
		[1120.0, 760.0],
		app_settings::MIN_WINDOW_SIZE.map(|size| size as f32),
	] {
		for theme in [egui::ThemePreference::Dark, egui::ThemePreference::Light] {
			ctx.set_theme(theme);
			let output = ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(size[0], size[1]),
					)),
					..Default::default()
				},
				|ui| {
					let _ = messaging.show(ui, &mut state);
				},
			);
			assert!(!output.shapes.is_empty());
			output.drop_without_applying_deltas();
		}
	}
	println!("Offline update flow, preference compatibility, and settings rendering passed.");
}
/// One offline debug path through the shipped Wasm, reducer, and egui rows.
#[cfg(feature = "demo")]
fn demo_check_extensions() {
	let _ = extensions::demo_check_examples().expect("starter packages activate with consent");
	let mut state = test_support::demo_state();
	state.set_preserve_deleted_messages(true);
	let channel = state.selected.expect("demo conversation");
	state.timeline.clear();
	let mut message = test_support::message(600, channel);
	message.content = "A useful message stays readable".into();
	message.attachments.clear();
	message.embeds.clear();
	state.timeline.insert(message.clone(), true, false).unwrap();
	state.apply(Envelope {
		generation: state.generation,
		event: Event::Delete {
			channel,
			id: message.id,
		},
	});
	assert!(state.timeline.is_deleted(message.id));
	assert!(
		state.timeline.get(message.id).is_none(),
		"deleted messages cannot receive service actions"
	);
	assert_eq!(
		state.timeline.get_display(message.id).unwrap().content,
		message.content
	);
	state
		.timeline
		.insert(message.clone(), false, false)
		.unwrap();
	assert!(
		state.timeline.get(message.id).is_none(),
		"stale history cannot resurrect a deletion"
	);
	let ctx = egui::Context::default();
	ui::fonts::install(&ctx);
	ui::design::apply(&ctx);
	let mut messaging = ui::MessagingUi::default();
	let mut saw_deleted = false;
	let mut saw_author = false;
	let mut saw_avatar = false;
	for _ in 0..3 {
		let mut deleted_color = egui::Color32::TRANSPARENT;
		let frame = ctx.run_ui(
			egui::RawInput {
				screen_rect: Some(egui::Rect::from_min_size(
					egui::Pos2::ZERO,
					egui::vec2(1120.0, 760.0),
				)),
				..Default::default()
			},
			|ui| {
				deleted_color = ui::design::palette(ui).danger;
				let _ = messaging.show(ui, &mut state);
			},
		);
		let body_left = frame.shapes.iter().find_map(|shape| match &shape.shape {
			egui::Shape::Text(text) if text.galley.text() == message.content => Some(text.pos.x),
			_ => None,
		});
		for shape in &frame.shapes {
			if let egui::Shape::Text(text) = &shape.shape {
				assert!(
					!text
						.galley
						.text()
						.contains("Deleted - kept by Message delete protector")
				);
				if text.galley.text() == message.content {
					assert!(
						text.galley
							.job
							.sections
							.iter()
							.all(|section| section.format.color == deleted_color)
					);
					saw_deleted = true;
				}
				saw_author |= text.galley.text() == message.author.name
					&& body_left.is_some_and(|left| (text.pos.x - left).abs() < 0.1);
			}
			if let egui::Shape::Rect(image) = &shape.shape
				&& image.brush.is_some()
			{
				let rect = image.rect;
				saw_avatar |= (rect.width() - 40.0).abs() < 0.1
					&& (rect.height() - 40.0).abs() < 0.1
					&& body_left.is_some_and(|left| (rect.right() + 16.0 - left).abs() < 0.1);
			}
		}
		frame.drop_without_applying_deltas();
	}
	assert!(
		saw_deleted && saw_author && saw_avatar,
		"retained row renders red text ({saw_deleted}), author ({saw_author}), and a normal 40-pixel avatar ({saw_avatar})"
	);
	state.discard_preserved_deleted(message.id);
	assert!(
		state.timeline.get_display(message.id).is_none(),
		"local remove drops the retained payload"
	);
	state.set_preserve_deleted_messages(false);
	let next = test_support::message(601, channel);
	state.timeline.insert(next.clone(), true, false).unwrap();
	state.apply(Envelope {
		generation: state.generation,
		event: Event::Delete {
			channel,
			id: next.id,
		},
	});
	assert!(
		state.timeline.get_display(next.id).is_none(),
		"loaded deletes disappear with the extension disabled"
	);
	assert!(state.timeline.get(next.id).is_none());
	println!(
		"Extension debug check passed: starter packages, consent, retained deleted row, stale-history rejection and local remove."
	);
}

fn parse_frame_sample(demo: bool, value: &str) -> Result<(Duration, Duration), &'static str> {
	let invalid = "Use --demo --demo-friends --demo-frame-sample=WARMUP,SAMPLE (whole seconds, warmup 1..600, sample 1..600)";
	let (warmup, sample) = value
		.strip_prefix('=')
		.and_then(|value| value.split_once(','))
		.ok_or(invalid)?;
	let warmup = warmup.parse::<u64>().map_err(|_| invalid)?;
	let sample = sample.parse::<u64>().map_err(|_| invalid)?;
	if !demo || !(1..=600).contains(&warmup) || !(1..=600).contains(&sample) {
		return Err(invalid);
	}
	Ok((Duration::from_secs(warmup), Duration::from_secs(sample)))
}

struct FrameSample {
	ready: std::time::Instant,
	duration: Duration,
	started: Option<std::time::Instant>,
	complete: bool,
}

/// Opt-in aggregate callback wall time; excludes tessellation/presentation, not a CPU timer.
/// Sample mode emits two bounded records and never schedules repaints.
struct FrameMetrics {
	enabled: bool,
	started: Option<std::time::Instant>,
	sample: Option<FrameSample>,
	frames: u64,
	inputless: u64,
	viewport_focused: u64,
	search_focused: u64,
	viewport_size: Option<[f32; 2]>,
	pixels_per_point: f32,
	max_micros: u64,
	buckets: [u64; 8],
	reflows: (u64, u64),
}
impl Default for FrameMetrics {
	fn default() -> Self {
		Self::new(None)
	}
}
impl FrameMetrics {
	fn new(sample: Option<(Duration, Duration)>) -> Self {
		Self {
			enabled: sample.is_some()
				|| std::env::var_os("MASHCORD_FRAME_DIAGNOSTICS").is_some_and(|v| v == "1"),
			started: None,
			sample: sample.map(|(warmup, duration)| FrameSample {
				ready: std::time::Instant::now() + warmup,
				duration,
				started: None,
				complete: false,
			}),
			frames: 0,
			inputless: 0,
			viewport_focused: 0,
			search_focused: 0,
			viewport_size: None,
			pixels_per_point: 0.0,
			max_micros: 0,
			buckets: [0; 8],
			reflows: (0, 0),
		}
	}
	fn sample_active_at(&mut self, now: std::time::Instant) -> bool {
		let viewport_size = self.viewport_size;
		let pixels_per_point = self.pixels_per_point;
		let Some(sample) = &mut self.sample else {
			return true;
		};
		if sample.complete || now < sample.ready {
			return false;
		}
		let started = *sample.started.get_or_insert_with(|| {
			Self::sample_record(serde_json::json!({
				"mashcord_frame_sample": "start",
				"viewport_size": viewport_size,
				"pixels_per_point": pixels_per_point,
			}));
			now
		});
		let elapsed = now.duration_since(started);
		if elapsed < sample.duration {
			return true;
		}
		sample.complete = true;
		Self::sample_record(serde_json::json!({
			"mashcord_frame_sample": "complete",
			"elapsed_ms": elapsed.as_millis(),
			"callbacks": self.frames,
			"without_input": self.inputless,
			"viewport_focused": self.viewport_focused,
			"search_focused": self.search_focused,
			"viewport_size": viewport_size,
			"pixels_per_point": pixels_per_point,
			"callback_wall_us_limits": [1000, 2000, 4000, 8000, 16000, 32000, 64000],
			"callback_wall_us_buckets": self.buckets,
			"max_callback_wall_us": self.max_micros,
		}));
		false
	}
	fn sample_record(record: serde_json::Value) {
		use std::io::Write;
		let mut output = std::io::stdout().lock();
		let _ = writeln!(output, "{record}");
		let _ = output.flush();
	}
	fn begin(&mut self, ctx: &egui::Context, search_focused: bool) {
		self.started = None;
		if !self.enabled {
			return;
		}
		if self.sample.is_some() {
			self.viewport_size = ctx.input(|i| {
				i.viewport()
					.inner_rect
					.map(|rect| [rect.width(), rect.height()])
			});
			self.pixels_per_point = ctx.pixels_per_point();
		}
		let now = std::time::Instant::now();
		if self.sample_active_at(now) {
			self.started = Some(now);
			self.inputless += u64::from(ctx.input(|i| i.events.is_empty()));
			self.viewport_focused += u64::from(ctx.input(|i| i.focused));
			self.search_focused += u64::from(search_focused);
		}
	}
	fn finish(&mut self) {
		if let Some(started) = self.started.take() {
			let micros = started.elapsed().as_micros();
			let bucket = [1000, 2000, 4000, 8000, 16000, 32000, 64000]
				.partition_point(|limit| *limit < micros);
			self.buckets[bucket] += 1;
			self.max_micros = self
				.max_micros
				.max(u64::try_from(micros).unwrap_or(u64::MAX));
			self.frames += 1;
		}
	}
}
impl Drop for FrameMetrics {
	fn drop(&mut self) {
		if self.enabled && self.sample.is_none() {
			use std::io::Write;
			let _ = writeln!(
				std::io::stderr(),
				// Preserve the legacy diagnostic label; elapsed callback time is wall time.
				"[MashCord frames] callbacks={} without_input={} cpu_us_buckets(1000,2000,4000,8000,16000,32000,64000,above)={:?} reflows(total,consecutive)={:?}",
				self.frames,
				self.inputless,
				self.buckets,
				self.reflows
			);
		}
	}
}
/// Every session teardown ends the same way; only saved data and what follows differ.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SessionEnd {
	#[default]
	Logout,
	Switch(model::Id),
	Add,
}
impl SessionEnd {
	/// Switching and adding keep this account's cached data and saved login.
	fn forgets(self) -> bool {
		self == Self::Logout
	}
}
/// Window placement, scale, monitor size and focus; any change re-reads the monitor's refresh rate.
type MonitorKey = (Option<egui::Rect>, Option<f32>, Option<egui::Vec2>, bool);
type CssImportResult = Result<Option<(String, String)>, String>;
type CssExportResult = Result<Option<String>, String>;

struct Desktop {
	proxy_auth: proxy_auth::Authentication,
	api_proxy: tokio::sync::watch::Sender<Option<discord_api::proxy::ApiProxy>>,
	extensions: extension_bridge::Bridge,
	extension_close_pending: bool,
	login: Option<platform::LoginView>,
	native: native_login::NativeLogin,
	captcha: captcha::Captcha,
	connection: Option<connection::Connection>,
	state: State,
	messaging: ui::MessagingUi,
	/// Last invite counter a local Rich Presence client published, so it opens exactly once.
	rpc_invite_seen: u64,
	pointer: pointer::Pointer,
	downloads: downloads::Downloads,
	audio: audio::Audio,
	/// Whether the last ui pass found the playing audio's card in the timeline. Only
	/// that audio is revalidated against the timeline; search and pin cards play
	/// messages the timeline never loaded.
	audio_in_timeline: bool,
	video: video::Video,
	/// Cached playing state of the inline attachment video for `&self` checks (e.g. `clear_color`).
	inline_video_playing: bool,
	/// Synthetic stream/camera textures the demo view borrows by id.
	_demo_textures: Vec<egui::TextureHandle>,
	/// Offline fixture flags start (and optionally pause) the demo attachment without input.
	demo_video_autoplay: Option<bool>,
	notifications: platform::notifications::Notifications,
	notification_runtime: notification_runtime::Runtime,
	uploads: uploads::Uploads,
	voice_recorder: Option<voice_recorder::VoiceRecorder>,
	soundboard_player: soundboard_audio::SoundboardPlayer,
	interaction_files: interaction_uploads::Files,
	group_icon: asset_pickers::IconPicker,
	create_server_icon: asset_pickers::IconPicker,
	profile_avatar: asset_pickers::IconPicker,
	profile_banner: asset_pickers::BannerPicker,
	last_native_rpc: Option<model::RichActivity>,
	server_icon: asset_pickers::IconPicker,
	server_banner: asset_pickers::BannerPicker,
	server_splash: asset_pickers::BannerPicker,
	role_icon: asset_pickers::IconPicker,
	role_icon_scope: Option<(u64, model::Id, model::Id, u64)>,
	emoji_upload: asset_pickers::EmojiUpload,
	sticker_upload: asset_pickers::StickerUpload,
	soundboard_upload: asset_pickers::SoundboardUpload,
	clipboard: Option<clipboard::Paste>,
	download_close_pending: bool,
	window: Arc<winit::window::Window>,
	/// The recent-page request whose cached window was already asked for.
	cached_history_request: Option<(u64, model::Id, u64)>,
	/// The saved maximized state still has to be re-applied once the window is shown.
	maximize_after_show: bool,
	monitor_geometry: Option<MonitorKey>,
	monitor_period: Option<Duration>,
	frame_metrics: FrameMetrics,
	/// The minimum last handed to winit; applying an unchanged one forces a frame on Windows.
	window_minimum: Option<winit::dpi::PhysicalSize<u32>>,
	/// A sampled placement waiting to remain unchanged for the rest interval.
	geometry_rest: app_settings::GeometryRest,
	/// Cached viewport geometry signature so unchanged frames skip OS inner_size/outer_position calls.
	last_geometry_rects: Option<GeometryRectKey>,
	cached_native_geometry: Option<local_store::WindowGeometry>,
	last_wayland_geometry_poll: Option<std::time::Instant>,
	/// Native Win32 HWND (0 on non-Windows) used for 1 Hz foreground-occlusion queries behind games.
	window_hwnd: isize,
	window_focused: bool,
	last_gateway_activity: Option<(bool, bool)>,
	window_occluded: bool,
	last_occlusion_check: Option<std::time::Instant>,
	windows_backdrop_suspended: bool,
	/// Timestamp of the last user input or active video/animation frame (for G-SYNC idle settle).
	last_activity_at: std::time::Instant,
	#[cfg(feature = "demo")]
	rendering_demo: Option<demo::rendering::RenderingDemo>,
	avatars: Option<avatars::AvatarWorker>,
	avatar_start_failed: bool,
	avatar_clear_account: Option<model::Id>,
	avatar_cleanup: Option<std::sync::mpsc::Receiver<Result<(), &'static str>>>,
	voice: voice::Voice,
	/// Held while an active voice call, video call, or screen share is in progress.
	wake_lock: Option<platform::wake_lock::WakeLock>,
	runtime: tokio::runtime::Runtime,
	store: Option<credentials::Store>,
	cache: Option<cache::Cache>,
	cache_pending: usize,
	cache_clears: cache::HistoryClears,
	cache_error: bool,
	cache_status: &'static str,
	appearance: egui::ThemePreference,
	appearance_changed: bool,
	transparency_available: bool,
	window_blur: Option<platform::window_effects::Blur>,
	window_transparent: bool,
	reading: reading_settings::ReadingSettings,
	power_modules_changed_locally: bool,
	message_logs_loaded_for: Option<(u64, model::Id)>,
	bookmarks_loaded_for: Option<(u64, model::Id)>,
	app_settings: app_settings::Settings,
	font_picker: Option<std::sync::mpsc::Receiver<font_import::Selected>>,
	font_families: Option<std::sync::mpsc::Receiver<Vec<String>>>,
	css_watcher: CssFileWatchWorker,
	css_discovery:
		Option<std::sync::mpsc::Receiver<(std::path::PathBuf, Vec<std::path::PathBuf>, bool)>>,
	css_import_picker: Option<std::sync::mpsc::Receiver<CssImportResult>>,
	css_export_picker: Option<std::sync::mpsc::Receiver<CssExportResult>>,
	chat_export_picker: Option<std::sync::mpsc::Receiver<Result<Option<String>, String>>>,
	css_saving: bool,
	/// True while `state` was hydrated from a cached workspace snapshot before live READY.
	hydrated_from_snapshot: bool,
	snapshot_dirty: bool,
	snapshot_dirty_since: Option<std::time::Instant>,
	snapshot_saving: bool,
	snapshot_tracked_key: Option<(u64, Option<model::Id>, usize, usize)>,
	uploads_selection_synced: Option<u64>,
	activity_sync_key: Option<(u64, bool, bool, bool, usize)>,
	updater: updater::Updater,
	game_activity: toggle_setting::Settings,
	game_mentions: game_mentions::Loader,
	registered_games: registered_games::Registered,
	tray_setting: toggle_setting::Settings,
	startup: startup::Startup,
	/// Set by the startup G-SYNC check; taken once to offer the steady refresh rate.
	gsync: std::sync::Arc<std::sync::atomic::AtomicBool>,
	tray: Option<platform::tray::Tray>,
	hotkeys: platform::hotkeys::Hotkeys,
	/// When the push-to-talk key was last down, for the release delay.
	ptt_down: Option<std::time::Instant>,
	/// Linux desktop light/dark preference; winit reports it everywhere else.
	system_theme: platform::system_theme::SystemTheme,
	tray_error: Option<&'static str>,
	tray_window: tray_window::State,
	/// Native menu bar, retitled whenever the interface language changes.
	#[cfg(target_os = "macos")]
	app_menu: Option<(platform::app_menu::AppMenu, ui::i18n::Language)>,
	/// Show requests from later launches and macOS Dock reopens.
	instance: platform::single_instance::Instance,
	/// `--demo-reply`: keeps two synthetic typists active on the selected fixture channel.
	#[cfg(feature = "demo")]
	demo_typing: bool,
	/// `--demo-loading`: fetches stay unanswered; see `demo_fetch` and `hold_demo_loading`.
	#[cfg(feature = "demo")]
	demo_loading: bool,
	/// `--demo-loading=partial`: loaded content, profiles and artwork are kept.
	#[cfg(feature = "demo")]
	demo_loading_partial: bool,
	variant_changed: bool,
	pending_save: Option<Arc<SessionSecret>>,
	/// Written under the account's own entry on every READY, including a launch restore, so
	/// the switcher can always get back to an account it lists.
	pending_account_save: Option<Arc<SessionSecret>>,
	/// Whether this launch already restarted a session with a token Discord issued in READY.
	/// Once is enough: a service that kept replacing tokens must not loop the login.
	token_refreshed: bool,
	/// Where the opt-in diagnostic log belongs, resolved once so a Settings change needs no lookup.
	log_directory: Option<std::path::PathBuf>,
	/// Whether the first frame has reported the start-up install's result to the settings page.
	log_verified: bool,
	/// Whether the system refused this process the shell, so the folder button copies instead.
	log_open_refused: bool,
	/// A diagnostics file being written after the owner picked a destination.
	diagnostics_save: Option<std::sync::mpsc::Receiver<Option<Result<std::path::PathBuf, ()>>>>,
	account_presences: std::collections::BTreeMap<model::Id, model::OwnPresence>,
	presence_authoritative: bool,
	presence_saved: Option<(model::Id, model::OwnPresence)>,
	/// Saved account awaiting the owner's confirmation before it is forgotten.
	confirming_forget: Option<model::Id>,
	credential_status: &'static str,
	/// Why the last connection ended, kept for the diagnostics report after it is dropped.
	last_stop: Option<SessionStop>,
	/// Until when the sign-in failure copy button reads "Copied".
	sign_in_copied: Option<f64>,
	/// The credential message the sign-in screen is showing and when it appeared, so a one-off
	/// notice fades instead of staying until the next attempt.
	sign_in_notice: Option<(&'static str, f64)>,
	forgetting: bool,
	confirming_close: bool,
	confirming_logout: bool,
	/// What the pending session teardown is for: logging out, switching or adding an account.
	end_intent: SessionEnd,
	/// Saved account whose token is being read for a switch.
	switching: Option<model::Id>,
	/// Saved account bound to the active connection generation initiated by a switch.
	switched_account: Option<(u64, model::Id)>,
	/// True while loading the saved token to retry after a non-expired disconnect.
	retry_with_saved: bool,
	/// A switcher-roster write is in flight; failures stop retrying for this session.
	roster_pending: bool,
	roster_failed: bool,
	/// Session generation whose account was last recorded in the switcher roster.
	roster_generation: Option<u64>,
	close_approved: bool,
	fixture_only: bool,
	/// Sign-in screen disclosures, folded away until the owner opens them.
	about_open: bool,
	token_open: bool,
	/// Height the sign-in card took last frame, so a tall card stays fully reachable.
	sign_in_height: f32,
	#[cfg(feature = "demo")]
	synthetic_id: u64,
	token_input: Zeroizing<String>,
}
type GeometryRectKey = (
	Option<egui::Rect>,
	Option<egui::Rect>,
	Option<bool>,
	Option<f32>,
);

/// Debounce window before persisting incremental workspace snapshot updates off-thread.
const WORKSPACE_SNAPSHOT_DEBOUNCE: Duration = Duration::from_secs(5);
/// After this long with no user input, live video, or animated theme, G-SYNC steady refresh
/// stops requesting frames so the GPU drops to 0% idle without flickering.
const STEADY_REFRESH_IDLE_SETTLE: Duration = Duration::from_millis(1500);
/// Minimum interval between native geometry probes on Wayland (where egui viewport rects are `None`).
const WAYLAND_GEOMETRY_POLL_INTERVAL: Duration = Duration::from_millis(250);
/// Minimum interval between Win32 foreground-occlusion probes while unfocused.
const WINDOWS_OCCLUSION_POLL_INTERVAL: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Debug, Default)]
struct WindowsBackdropInputs {
	live_video: bool,
	animated_background: bool,
	steady_refresh_rate: bool,
	in_call: bool,
	window_focused: bool,
	window_occluded: bool,
}

fn should_suspend_windows_backdrop(inputs: WindowsBackdropInputs) -> bool {
	inputs.live_video
		|| inputs.animated_background
		|| inputs.steady_refresh_rate
		|| inputs.in_call
		|| !inputs.window_focused
		|| inputs.window_occluded
}

fn steady_refresh_should_repaint(
	enabled: bool,
	focused: bool,
	minimized: bool,
	occluded: bool,
	last_activity_at: std::time::Instant,
	now: std::time::Instant,
	active_media_or_animation: bool,
) -> bool {
	enabled
		&& focused
		&& !minimized
		&& !occluded
		&& (active_media_or_animation
			|| now.saturating_duration_since(last_activity_at) < STEADY_REFRESH_IDLE_SETTLE)
}

fn voice_heartbeat_interval(
	phase: client_core::voice::Phase,
	focused: bool,
	visible: bool,
) -> Option<Duration> {
	if !focused
		|| !visible
		|| matches!(
			phase,
			client_core::voice::Phase::Connected
				| client_core::voice::Phase::Waiting
				| client_core::voice::Phase::Failed
		) {
		None
	} else {
		Some(Duration::from_secs(10))
	}
}

fn is_user_activity_event(event: &egui::Event) -> bool {
	matches!(
		event,
		egui::Event::PointerMoved(_)
			| egui::Event::PointerButton { .. }
			| egui::Event::MouseWheel { .. }
			| egui::Event::Key { .. }
			| egui::Event::Text(_)
			| egui::Event::Touch { .. }
			| egui::Event::Zoom(_)
			| egui::Event::Ime(_)
			| egui::Event::Paste(_)
			| egui::Event::Copy
			| egui::Event::Cut
	)
}

fn to_core_snapshot(snap: local_store::WorkspaceSnapshot) -> client_core::WorkspaceSnapshot {
	let convert_channel = |ch: local_store::SnapshotChannel| client_core::SnapshotChannel {
		id: ch.id,
		parent_id: ch.parent_id,
		kind: ch.kind,
		position: ch.position,
		name: ch.name,
		icon: ch.icon,
		last_message: ch.last_message,
		recipients: ch.recipients,
		nsfw: ch.nsfw,
	};
	client_core::WorkspaceSnapshot {
		current_user: snap.current_user,
		guilds: snap
			.guilds
			.into_iter()
			.map(|g| client_core::SnapshotGuild {
				id: g.id,
				name: g.name,
				icon: g.icon,
				banner: g.banner,
				channels: g.channels.into_iter().map(convert_channel).collect(),
			})
			.collect(),
		private_channels: snap
			.private_channels
			.into_iter()
			.map(convert_channel)
			.collect(),
		last_selected_guild: snap.last_selected_guild,
		last_selected_channel: snap.last_selected_channel,
		recent_channels: snap
			.recent_channels
			.into_iter()
			.map(|p| client_core::SnapshotChannelPreview {
				channel_id: p.channel_id,
				last_message_id: p.last_message_id,
				author_name: p.author_name,
				excerpt: p.excerpt,
			})
			.collect(),
	}
}

fn to_local_snapshot(snap: client_core::WorkspaceSnapshot) -> local_store::WorkspaceSnapshot {
	let convert_channel = |ch: client_core::SnapshotChannel| local_store::SnapshotChannel {
		id: ch.id,
		parent_id: ch.parent_id,
		kind: ch.kind,
		position: ch.position,
		name: ch.name,
		icon: ch.icon,
		last_message: ch.last_message,
		recipients: ch.recipients,
		nsfw: ch.nsfw,
	};
	local_store::WorkspaceSnapshot {
		version: local_store::WORKSPACE_SNAPSHOT_VERSION,
		current_user: snap.current_user,
		guilds: snap
			.guilds
			.into_iter()
			.map(|g| local_store::SnapshotGuild {
				id: g.id,
				name: g.name,
				icon: g.icon,
				banner: g.banner,
				channels: g.channels.into_iter().map(convert_channel).collect(),
			})
			.collect(),
		private_channels: snap
			.private_channels
			.into_iter()
			.map(convert_channel)
			.collect(),
		last_selected_guild: snap.last_selected_guild,
		last_selected_channel: snap.last_selected_channel,
		recent_channels: snap
			.recent_channels
			.into_iter()
			.map(|p| local_store::SnapshotChannelPreview {
				channel_id: p.channel_id,
				last_message_id: p.last_message_id,
				author_name: p.author_name,
				excerpt: p.excerpt,
			})
			.collect(),
	}
}

/// Off-UI-thread `.theme.css` watcher: checks `FileStamp` every 500 ms only while a local
/// `.theme.css` file is active, parks indefinitely when idle, and wakes the UI only on change.
struct CssWatchShared {
	active_file: Option<String>,
	generation: u64,
	stopped: bool,
}

struct CssFileWatchWorker {
	themes_root: std::path::PathBuf,
	shared: Arc<(std::sync::Mutex<CssWatchShared>, std::sync::Condvar)>,
	receiver: std::sync::mpsc::Receiver<(String, ui::css_theme::CssThemeBundle, bool)>,
}

impl CssFileWatchWorker {
	fn spawn(themes_root: std::path::PathBuf, ctx: egui::Context) -> Self {
		let shared = Arc::new((
			std::sync::Mutex::new(CssWatchShared {
				active_file: None,
				generation: 0,
				stopped: false,
			}),
			std::sync::Condvar::new(),
		));
		let (send, receiver) = std::sync::mpsc::sync_channel(1);
		let worker_shared = Arc::clone(&shared);
		let worker_root = themes_root.clone();
		let _ = std::thread::Builder::new()
			.name("css-theme-watch".into())
			.spawn(move || {
				let mut watcher = ui::css_theme::CssThemeWatcher::new(worker_root);
				let mut observed_generation = 0u64;
				let mut current_name: Option<String> = None;
				let (lock, wake) = &*worker_shared;
				loop {
					let (changed, next_file, stopped) = {
						let Ok(mut guard) = lock.lock() else { return };
						if guard.stopped {
							return;
						}
						if guard.generation == observed_generation {
							if current_name.is_none() {
								guard = match wake.wait(guard) {
									Ok(g) => g,
									Err(_) => return,
								};
							} else {
								guard = match wake
									.wait_timeout(guard, ui::css_theme::DEFAULT_WATCH_INTERVAL)
								{
									Ok((g, _)) => g,
									Err(_) => return,
								};
							}
						}
						if guard.stopped {
							return;
						}
						let changed = guard.generation != observed_generation;
						observed_generation = guard.generation;
						(changed, guard.active_file.clone(), guard.stopped)
					};
					if stopped {
						return;
					}
					if changed {
						current_name = next_file.clone();
						if let Some(file_name) = next_file {
							if let Some(bundle) =
								watcher.set_active_file(Some(std::path::PathBuf::from(&file_name)))
							{
								if send.send((file_name, bundle, false)).is_err() {
									return;
								}
								ctx.request_repaint();
							}
						} else {
							watcher.set_active_file(None);
						}
						continue;
					}
					if let Some(file_name) = current_name.as_ref()
						&& let Some(bundle) = watcher.poll_if_changed(std::time::Instant::now())
					{
						if send.send((file_name.clone(), bundle, true)).is_err() {
							return;
						}
						ctx.request_repaint();
					}
				}
			});
		Self {
			themes_root,
			shared,
			receiver,
		}
	}

	fn themes_root(&self) -> &std::path::Path {
		&self.themes_root
	}

	fn set_active_file(&self, file_name: Option<String>) {
		let (lock, wake) = &*self.shared;
		if let Ok(mut guard) = lock.lock() {
			guard.active_file = file_name;
			guard.generation = guard.generation.wrapping_add(1);
			wake.notify_one();
		}
	}

	fn try_recv(&self) -> Option<(String, ui::css_theme::CssThemeBundle, bool)> {
		self.receiver.try_recv().ok()
	}
}

impl Drop for CssFileWatchWorker {
	fn drop(&mut self) {
		let (lock, wake) = &*self.shared;
		if let Ok(mut guard) = lock.lock() {
			guard.stopped = true;
			wake.notify_one();
		}
	}
}

fn spawn_theme_discovery(
	runtime: &tokio::runtime::Runtime,
	themes_root: std::path::PathBuf,
	ctx: &egui::Context,
	announce_status: bool,
) -> std::sync::mpsc::Receiver<(std::path::PathBuf, Vec<std::path::PathBuf>, bool)> {
	let (send, receive) = std::sync::mpsc::sync_channel(1);
	let wake = ctx.clone();
	runtime.spawn_blocking(move || {
		if announce_status {
			let _ = std::fs::create_dir_all(&themes_root);
		}
		let watcher = ui::css_theme::CssThemeWatcher::new(themes_root.clone());
		let discovered = watcher.discover_themes();
		let _ = send.send((themes_root, discovered, announce_status));
		wake.request_repaint();
	});
	receive
}

/// Why a connection ended. Fixed labels, flags and redacted details only, so the diagnostics
/// report can show it whether or not logging was on.
struct SessionStop {
	reason: &'static str,
	detail: Option<Box<str>>,
	/// Whether the connection had reached READY.
	ready: bool,
	gateway: Option<(discord_gateway::Report, std::time::Instant)>,
	at: std::time::Instant,
}
/// One Gateway report as a diagnostics line: its own constants and numbers.
fn describe_gateway_report(
	(report, at): &(discord_gateway::Report, std::time::Instant),
	now: std::time::Instant,
) -> String {
	use discord_gateway::Action;
	use std::fmt::Write;
	let mut line = match report.action {
		Action::Milestone => "milestone".to_owned(),
		Action::Reconnecting => "closed, reconnecting".to_owned(),
		Action::Recovering { wait_secs } => {
			format!("fresh session {} after {wait_secs} s", report.recoveries)
		}
		Action::BudgetSpent => "fresh-session budget spent".to_owned(),
		Action::Stopped => "stopped".to_owned(),
	};
	let _ = write!(line, " · {}", report.cause);
	if let Some(code) = report.code {
		let _ = write!(line, " {code}");
	}
	if !report.dispatch.is_empty() {
		let _ = write!(line, " {}", report.dispatch);
	}
	if let Some(last_op) = report.last_op {
		let _ = write!(line, " · last_op={last_op}");
	}
	if let Some(elapsed_ms) = report.elapsed_ms {
		let _ = write!(line, " · elapsed_ms={elapsed_ms}");
	}
	if !report.reason.is_empty() {
		let _ = write!(line, " · reason={}", report.reason.as_str());
	}
	let _ = write!(
		line,
		" · ready={} · {} s ago",
		report.ready,
		now.duration_since(*at).as_secs()
	);
	line
}
/// Records the few session and gateway milestones that explain a reconnect. Payloads, identifiers
/// and credentials never reach the log: only fixed labels and the event's own kind.
fn log_session_event(event: &Event) {
	use diagnostics::{Category, Level};
	let (category, level, label) = match event {
		Event::Startup(_) => (Category::Session, Level::Info, "session started"),
		Event::Ready { .. } => (Category::Session, Level::Info, "session ready"),
		Event::Disconnected => (Category::Gateway, Level::Warn, "gateway disconnected"),
		Event::Resync => (Category::Gateway, Level::Warn, "gateway resync"),
		_ => return,
	};
	diagnostics::record(category, level, label);
}
/// Check only navigation whose effective access can change with this event.
fn access_candidates(state: &State, event: &Event) -> Vec<model::Id> {
	use client_core::permissions::Event as Permission;
	let (guilds, channel): (Option<Vec<model::Id>>, Option<model::Id>) = match event {
		Event::Startup(_) | Event::Ready { .. } | Event::Permissions(Permission::Snapshot(_)) => {
			(None, None)
		}
		Event::Permissions(permission) => match permission {
			Permission::Guild(guild) => (Some(vec![guild.id]), None),
			Permission::Role { guild, .. }
			| Permission::RoleRemoved { guild, .. }
			| Permission::Member { guild, .. }
			| Permission::Owner { guild, .. }
			| Permission::UnavailableGuild(guild) => (Some(vec![*guild]), None),
			Permission::Members(members) => (Some(members.iter().map(|m| m.0).collect()), None),
			Permission::Channel { channel, .. } => (None, Some(*channel)),
			Permission::Snapshot(_) => unreachable!(),
		},
		Event::ChannelCreated(channel) | Event::ChannelRestored(channel) => {
			// A new channel cannot revoke existing access. Duplicate IDs can replace metadata.
			if state.channel(channel.id).is_none() {
				return Vec::new();
			}
			(None, Some(channel.id))
		}
		Event::ChannelChanged(patch) | Event::ThreadChanged { patch, .. } => (None, Some(patch.id)),
		Event::ThreadRemoved { id, .. } => (None, Some(*id)),
		Event::ChannelAction(client_core::channel_actions::Event::Finished {
			channel,
			result:
				Ok(
					client_core::channel_actions::Outcome::Deleted
					| client_core::channel_actions::Outcome::Channel { .. },
				),
			..
		}) => (None, Some(*channel)),
		Event::UserAction(client_core::user_actions::Event::Written {
			action:
				client_core::user_actions::Action::CloseDm(channel)
				| client_core::user_actions::Action::MessageRequest {
					channel,
					accept: false,
				},
			result: Ok(()),
			..
		}) => (None, Some(*channel)),
		Event::GroupAction(client_core::group_actions::Event::Written {
			channel,
			result: Ok(None),
			..
		}) => (None, Some(*channel)),
		Event::ServerAction(client_core::server_actions::Event::Written {
			action:
				client_core::server_actions::Action::Leave(guild)
				| client_core::server_actions::Action::Delete(guild),
			result: Ok(None),
			..
		}) => (Some(vec![*guild]), None),
		Event::ServerAdmin(client_core::server_admin::Event {
			guild,
			result:
				Ok(model::server_admin::Result::Roles(_) | model::server_admin::Result::Member(_)),
			..
		}) => (Some(vec![*guild]), None),
		Event::ThreadsSync { guild, .. } => (Some(vec![*guild]), None),
		_ => return Vec::new(),
	};
	state
		.channels
		.iter()
		.filter(|c| {
			c.supports_text()
				&& channel.is_none_or(|id| c.id == id || c.parent_id == Some(id))
				&& guilds
					.as_ref()
					.is_none_or(|ids| c.guild.is_some_and(|id| ids.contains(&id)))
		})
		.map(|c| c.id)
		.collect()
}
fn user_action_notice(event: &Event) -> Option<(ui::design::Level, &'static str)> {
	let Event::UserAction(client_core::user_actions::Event::Written { action, result, .. }) = event
	else {
		return None;
	};
	Some(match result {
		Ok(()) if matches!(action, client_core::user_actions::Action::OpenDm(_)) => {
			(ui::design::Level::Error, action.completion_label())
		}
		Ok(()) => (ui::design::Level::Success, action.completion_label()),
		Err(failure) => (ui::design::Level::Error, failure.label()),
	})
}
fn queue_channel_preferences(
	cache: Option<&cache::Cache>,
	messaging: &mut ui::MessagingUi,
	generation: u64,
	account: model::Id,
) -> bool {
	if !messaging.channel_preferences_reload || messaging.channel_preferences_load_pending {
		return false;
	}
	let Some(cache) = cache else {
		messaging.channel_preferences_reload = false;
		messaging.channel_preferences_status =
			"Local storage is unavailable; channel preferences could not be restored.";
		return false;
	};
	let accepted = cache.queue(
		generation,
		account,
		cache::Operation::LoadChannelPreferences,
	);
	// Keep one request until the bounded worker has room. Its completions wake the UI;
	// queue pressure is not a failed read and needs neither a timer nor another click.
	messaging.channel_preferences_reload = !accepted;
	messaging.channel_preferences_load_pending = accepted;
	if accepted {
		messaging.channel_preferences_status = "";
	}
	accepted
}

fn wants_cached_history(state: &State, channel: model::Id, request: u64) -> bool {
	state.selected == Some(channel)
		&& state.request == request
		&& state.history_pending
		&& state.freshness == model::Freshness::Loading
		&& state.timeline.row_count() == 0
		&& state.can_read_history(channel)
		&& state
			.channels
			.iter()
			.any(|c| c.id == channel && c.supports_text())
}
impl Desktop {
	/// Shows the selected conversation's cached window while its recent page loads.
	fn load_cached_history(&mut self) {
		let (state, request) = (&self.state, self.state.request);
		if let Some(channel) = state.selected
			&& self.cached_history_request != Some((state.generation, channel, request))
			&& state.history_before.is_none()
			&& state.history_after.is_none()
			&& !state.history_targeted
			&& wants_cached_history(state, channel, request)
		{
			self.cached_history_request = Some((state.generation, channel, request));
			self.queue_cache(cache::Operation::LoadChannel { channel, request });
		}
	}
}
fn hydrate_cached_history(
	state: &mut State,
	channel: model::Id,
	request: u64,
	messages: Vec<model::Message>,
	start: bool,
) {
	if wants_cached_history(state, channel, request)
		&& messages.iter().all(|message| message.channel == channel)
		&& state.timeline.seed_cache(messages).is_ok()
	{
		// The channel's introduction can lead the cached window right away; the network page
		// replaces this once it arrives.
		state.older_exhausted = start;
		state.revision += 1;
	}
	state.enforce_resident_budget();
}
fn hydrate_cache_result(state: &mut State, safety: &cache::HistorySafety, outcome: cache::Outcome) {
	if let cache::Outcome::Channel {
		channel,
		request,
		messages,
		start,
		epoch,
	} = outcome
		&& safety.allows(epoch)
	{
		hydrate_cached_history(state, channel, request, messages, start);
	}
}

fn recovery_draft(state: &State, channel: model::Id) -> String {
	state
		.drafts
		.get(&channel)
		.filter(|text| !text.is_empty())
		.cloned()
		.or_else(|| {
			state
				.pending
				.iter()
				.rev()
				.find(|pending| {
					pending.channel == channel && pending.delivery != Delivery::Confirmed
				})
				.map(|pending| pending.content.clone())
		})
		.unwrap_or_default()
}
/// Staged files may upload whenever the channel accepts attachments. The history
/// window's freshness is not a channel state: Send from older history jumps to the
/// latest page, so that window is reloading while the upload is dispatched.
fn attachment_send_allowed(state: &State, channel: model::Id) -> bool {
	!state.demo
		&& state.can_attach(channel)
		&& state.auth == AuthState::Authenticated
		&& state.gateway_connected
		&& state.selected == Some(channel)
}
fn confirmed_recovery_channel(state: &State, event: &Event) -> Option<model::Id> {
	let (message, nonce) = match event {
		Event::SendResult {
			result: Ok(message),
			nonce,
		} => (message, nonce.as_str()),
		Event::Message(message) => (message, message.nonce.as_deref()?),
		_ => return None,
	};
	if state.user.as_ref().map(|user| user.id) != Some(message.author.id) {
		return None;
	}
	state
		.pending
		.iter()
		.any(|pending| pending.channel == message.channel && pending.nonce == nonce)
		.then_some(message.channel)
}
fn changes_active_history(state: &State, event: &Event) -> bool {
	let channel = match event {
		Event::History {
			channel, request, ..
		} if state.history_request(*request) == state.request && state.history_pending => channel,
		Event::Message(message)
		| Event::SendResult {
			result: Ok(message),
			..
		} => &message.channel,
		Event::ServerAction(client_core::server_actions::Event::InviteSent {
			result: Ok(sent),
			..
		}) => &sent.1.channel,
		Event::Patch(patch) => &patch.channel,
		Event::Edited { channel, .. }
		| Event::Delete { channel, .. }
		| Event::DeleteBulk { channel, .. } => channel,
		_ => return false,
	};
	state.selected == Some(*channel)
}
/// Complete the offline group selection's history request before typing is observed.
#[cfg(feature = "demo")]
fn select_demo_group(state: &mut State) {
	if let Some(Command::History { before, after, .. }) = state.select(model::Id(29)) {
		test_support::load_page_with_cursors(state, before, after);
	}
}

/// `--demo-loading`: fetched data stays pending forever, so loading states can be captured.
/// Synthetic artwork (avatars, icons, badges, covers, banners) is withheld and open profile cards
/// keep loading too. `--demo-loading=partial` keeps the first history page and People rows, with
/// their artwork, so only older history and further rows stay pending.
#[cfg(feature = "demo")]
fn demo_loading() -> bool {
	std::env::args().any(|arg| arg == "--demo-loading" || arg == "--demo-loading=partial")
}
/// `--demo-loading=partial`; see [`demo_loading`].
#[cfg(feature = "demo")]
fn demo_loading_partial() -> bool {
	std::env::args().any(|arg| arg == "--demo-loading=partial")
}

/// Reads the offline fixture would answer; `--demo-loading` leaves them unanswered.
#[cfg(feature = "demo")]
fn demo_fetch(command: &Command) -> bool {
	use client_core::{channel_actions, onboarding, polls, reactions, user_actions};
	match command {
		Command::ChannelAction { action, .. } => matches!(
			action,
			channel_actions::Action::Reference
				| channel_actions::Action::Load
				| channel_actions::Action::PostLoad
		),
		Command::ChannelInvites { action, .. } => {
			matches!(action, channel_actions::InviteAction::Load)
		}
		Command::ServerAdmin { action, .. } => !action.write(),
		Command::ServerExtras { action, .. } => !action.is_write(),
		Command::StageEvents { action, .. } => !action.is_write(),
		Command::ServerSettings { edit, .. } => edit.is_none(),
		Command::Onboarding { action, .. } => matches!(action, onboarding::Action::Load { .. }),
		Command::GuildFolders(change) => change.is_none(),
		Command::MessagingPermissions { change, .. } => change.is_none(),
		Command::UserSettings { action, .. } => !action.is_write(),
		Command::EditProfile { changes, .. } => changes.is_none(),
		Command::GifFavorites { change, .. } => change.is_none(),
		Command::UserAction { action, .. } => matches!(action, user_actions::Action::LoadNote(_)),
		Command::Polls(request) => matches!(
			request.action,
			polls::Action::Read | polls::Action::Voters { .. }
		),
		Command::Reactions(command) => matches!(
			command,
			reactions::Command::Read { .. } | reactions::Command::Users { .. }
		),
		Command::Mentions(command) => {
			matches!(command, client_core::mentions_inbox::Command::Load { .. })
		}
		Command::StickerPacks
		| Command::Sticker(_)
		| Command::ApplicationCommands { .. }
		| Command::ApplicationCommandAutocomplete(_)
		| Command::MemberSearch(_)
		| Command::Invite { .. }
		| Command::ForumSummaries { .. }
		| Command::ForumPosts { .. }
		| Command::ForumSearch { .. }
		| Command::Archives { .. }
		| Command::Pins { .. }
		| Command::Search { .. }
		| Command::ThreadStarter { .. }
		| Command::ThreadPreview { .. }
		| Command::Gifs { .. }
		| Command::Profile { .. }
		| Command::StreamPreview { .. }
		| Command::Members { .. }
		| Command::History { .. } => true,
		_ => false,
	}
}

/// Synthetic People rows with presence; never a Discord member directory.
#[cfg(feature = "demo")]
fn demo_members(
	state: &State,
	guild: Option<model::Id>,
	channel: model::Id,
	request: u64,
) -> model::MemberList {
	let mut members = vec![
		model::Member {
			user: test_support::message(2, channel).author,
			nick: None,
			roles: if guild.is_some() {
				vec![model::Id(9001)]
			} else {
				vec![]
			},
			status: Some("idle".into()),
			custom_status: None,
			clients: model::ClientPlatforms::default(),
			activities: vec![],
		},
		model::Member {
			user: test_support::message(1, channel).author,
			nick: None,
			roles: if guild.is_some() {
				vec![model::Id(9002)]
			} else {
				vec![]
			},
			status: Some("online".into()),
			custom_status: Some("🌙 semifluent in synthetic data".into()),
			clients: model::ClientPlatforms::default(),
			activities: vec![model::RichActivity {
				kind: 0,
				name: "Stardew Valley".into(),
				details: Some("Tending the synthetic farm".into()),
				state: Some("Spring - Day 12".into()),
				image: Some(model::ActivityImage::Asset {
					application: model::Id(9001),
					asset: model::Id(9002),
				}),
				small_image: None,
				ends_at: None,
				started_at: None,
			}],
		},
	];
	if guild.is_none() {
		let mut users = state
			.channel(channel)
			.map(|channel| channel.recipients.clone())
			.unwrap_or_default();
		if let Some(user) = &state.user
			&& !users.iter().any(|recipient| recipient.id == user.id)
		{
			users.push(user.clone());
		}
		members = users
			.into_iter()
			.map(|user| {
				let mut member = members
					.iter()
					.find(|member| member.user.id == user.id)
					.cloned()
					.unwrap_or(model::Member {
						user: user.clone(),
						nick: None,
						roles: vec![],
						status: None,
						custom_status: None,
						clients: model::ClientPlatforms::default(),
						activities: vec![],
					});
				member.user = user;
				member
			})
			.collect();
	} else {
		for (id, name, status) in [
			(9003, "Alex (synthetic)", "online"),
			(9004, "Sam (synthetic)", "offline"),
		] {
			let mut member = members[0].clone();
			member.user.id = model::Id(id);
			member.user.name = name.into();
			member.user.kind = if id == 9003 {
				model::AccountKind::VerifiedBot
			} else {
				model::AccountKind::Bot
			};
			member.roles.clear();
			member.status = Some(status.into());
			members.push(member);
		}
	}
	model::MemberList {
		guild,
		channel,
		request,
		total: members.len() as u64,
		start: 0,
		slots: members
			.into_iter()
			.map(|m| Some(model::MemberSlot::Person(m)))
			.collect(),
		lazy: false,
		groups: vec![],
		ranges: vec![],
		freshness: model::Freshness::Fresh,
	}
}

#[cfg(target_os = "windows")]
fn align_undecorated_surface(window: &winit::window::Window) {
	use winit::platform::windows::WindowExtWindows as _;
	// egui-winit turns on winit's 1px restored-client shift for custom chrome.
	// Maximized skips the shift.
	window.set_undecorated_shadow(false);
}

impl Desktop {
	#[allow(clippy::too_many_arguments)]
	fn new(
		cc: &eframe::CreationContext<'_>,
		demo: bool,
		frame_sample: Option<(Duration, Duration)>,
		transparency_available: bool,
		preferences: Result<local_store::AppPreferences, local_store::StoreError>,
		startup_bundle: Option<local_store::StartupBundle>,
		local_store: Option<local_store::LocalStore>,
	) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
		ui::fonts::install(&cc.egui_ctx);
		ui::emoji::install(&cc.egui_ctx)?;
		ui::icons::install(&cc.egui_ctx);
		#[cfg(feature = "demo")]
		if demo {
			// Fixture-only preset preview, e.g. `--demo --demo-theme=onyx --demo-light`.
			if let Some(variant) = std::env::args()
				.find_map(|arg| arg.strip_prefix("--demo-theme=").map(str::to_owned))
				.and_then(|key| ui::design::Variant::from_key(&key))
			{
				ui::design::set_variant(variant);
			}
		}
		ui::design::apply(&cc.egui_ctx);
		cc.egui_ctx.set_theme(
			if demo && std::env::args().any(|arg| arg == "--demo-light") {
				egui::ThemePreference::Light
			} else {
				egui::ThemePreference::System
			},
		);
		let runtime = tokio::runtime::Builder::new_multi_thread()
			.worker_threads(2)
			.enable_all()
			.build()?;
		// Configured before the worker's first read, so a plaintext login restores on launch.
		if !demo {
			platform::plaintext_login::configure(plaintext_login_dir());
		}
		let mut store = (!demo).then(|| credentials::Store::start(cc.egui_ctx.clone()));
		let cache = (!demo).then(|| cache::Cache::start(cc.egui_ctx.clone(), local_store));
		#[cfg(all(debug_assertions, feature = "demo"))]
		if demo && std::env::args().any(|arg| arg == "--demo-voice-messages") {
			audio::debug_voice_message_check();
		}
		let mut state = State::default();
		#[cfg(feature = "demo")]
		if demo {
			state = {
				if std::env::args().any(|arg| arg == "--demo-slash-commands") {
					demo::slash::preview()
				} else if std::env::args().any(|arg| arg == "--demo-polls") {
					demo::polls::preview()
				} else if std::env::args().any(|arg| arg == "--demo-components") {
					demo::components::preview()
				} else if std::env::args().any(|arg| arg == "--demo-forwarded") {
					test_support::forwarded_demo_state()
				} else if std::env::args()
					.any(|arg| arg == "--demo-audio" || arg == "--demo-voice-messages")
				{
					test_support::audio_demo_state()
				} else if std::env::args().any(|arg| {
					matches!(
						arg.as_str(),
						"--demo-video" | "--demo-video-playing" | "--demo-video-paused"
					)
				}) {
					test_support::video_demo_state()
				} else if std::env::args().any(|arg| arg == "--demo-friends") {
					test_support::friends_demo_state()
				} else if std::env::args().any(|arg| arg == "--demo-system-messages") {
					test_support::system_demo_state()
				} else if std::env::args().any(|arg| arg == "--demo-code") {
					test_support::code_demo_state()
				} else if std::env::args().any(|arg| arg == "--demo-message-links") {
					test_support::message_links_demo_state()
				} else if std::env::args().any(|arg| arg == "--demo-notifications") {
					test_support::notification_demo_state()
				} else if std::env::args().any(|arg| {
					matches!(
						arg.as_str(),
						"--demo-voice" | "--demo-voice-failed" | "--demo-voice-video"
					)
				}) {
					test_support::voice_demo_state()
				} else if std::env::args().any(|arg| arg == "--demo-existing-call") {
					test_support::existing_call_demo_state()
				} else if std::env::args()
					.any(|arg| matches!(arg.as_str(), "--demo-call" | "--demo-call-stream"))
				{
					test_support::call_demo_state()
				} else if std::env::args().any(|arg| {
					matches!(
						arg.as_str(),
						"--demo-empty-channel" | "--demo-empty-channel-long"
					)
				}) {
					test_support::empty_channel_demo_state(
						std::env::args().any(|arg| arg == "--demo-empty-channel-long"),
					)
				} else if std::env::args().any(|arg| arg == "--demo-chat") {
					test_support::chat_demo_state()
				} else {
					let mut state = test_support::demo_state();
					test_support::seed_demo_folder_mosaic(&mut state);
					test_support::seed_access_marks(&mut state);
					state
				}
			};
		}
		#[cfg(feature = "demo")]
		let demo_loading = demo && demo_loading();
		#[cfg(feature = "demo")]
		let demo_loading_partial = demo_loading && demo_loading_partial();
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-group-dm") {
			// Existing synthetic group conversation; no account or call is opened.
			select_demo_group(&mut state);
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-voice-failed") {
			let call = state
				.voice
				.active
				.as_ref()
				.expect("voice fixture has a call");
			let (channel, request) = (call.channel, call.request);
			let reason = "Audio device stopped or disconnected; choose a device and call again";
			state.apply_voice(client_core::voice::Event::Failed {
				channel,
				request,
				message: reason,
			});
			// Synthetic recovery events must not erase the reason before it can be copied.
			state.disconnect_voice("Later gateway disconnect");
			state.apply_voice(client_core::voice::Event::Deleted { channel });
			state.apply_voice(client_core::voice::Event::Progress {
				channel,
				request,
				phase: client_core::voice::Phase::Connected,
			});
			let call = state
				.voice
				.active
				.as_ref()
				.expect("failure survives departure");
			assert_eq!(call.error, Some(reason));
			assert_eq!(call.phase, client_core::voice::Phase::Failed);
		}
		#[cfg(feature = "demo")]
		if demo {
			if !std::env::args().any(|arg| arg == "--demo-friends") {
				let fixture = demo_members(&state, None, model::Id(22), 0);
				state.direct_presences = fixture
					.slots
					.into_iter()
					.flatten()
					.filter_map(|slot| match slot {
						model::MemberSlot::Person(member) => Some(member),
						_ => None,
					})
					.filter(|member| member.user.id != model::Id(1))
					.map(|member| model::MemberPresence {
						user: member.user.id,
						status: member.status,
						custom_status: member.custom_status,
						clients: member.clients,
						activities: member.activities,
					})
					.collect();
			}
			// Synthetic role metadata exercises the same bounded permission mirror as live events.
			let gradient_roles = std::env::args().any(|arg| arg == "--demo-role-gradients");
			for guild in state.permissions.guilds.values_mut() {
				if let Some(roles) = &mut guild.roles {
					if gradient_roles {
						for role in roles.iter_mut().filter(|role| role.id == model::Id(101)) {
							role.secondary_color = Some(0x89b4fa);
						}
					}
					roles.extend([
						model::permissions::Role {
							id: model::Id(9001),
							bits: 0,
							name: "Founders".into(),
							color: 0xe78284,
							secondary_color: gradient_roles.then_some(0x89b4fa),
							tertiary_color: None,
							position: 2,
							hoist: true,
							managed: false,
						},
						model::permissions::Role {
							id: model::Id(9002),
							bits: 0,
							name: "Community".into(),
							color: if gradient_roles { 11127295 } else { 0xe5c769 },
							secondary_color: gradient_roles.then_some(16759788),
							tertiary_color: gradient_roles.then_some(16761760),
							position: 1,
							hoist: true,
							managed: false,
						},
					]);
				}
			}
		}
		let loading_saved = store
			.as_mut()
			.is_some_and(|store| store.load(state.generation, std::time::Instant::now()));
		let mut app_settings = app_settings::Settings::from_preferences(preferences);
		let mut reading = reading_settings::ReadingSettings::default();
		let mut game_activity = toggle_setting::Settings::default();
		let mut tray_setting = toggle_setting::Settings::with_default(true);
		let mut appearance = if demo && std::env::args().any(|arg| arg == "--demo-light") {
			egui::ThemePreference::Light
		} else {
			egui::ThemePreference::System
		};
		let mut account_presences = std::collections::BTreeMap::new();
		let mut cache_pending = 0usize;
		let mut cache_error = false;
		let mut cache_status = "";
		let mut roster_failed = false;
		let mut hydrated_from_snapshot = false;
		#[cfg(feature = "demo")]
		let synthetic_id = state
			.timeline
			.iter()
			.last()
			.map_or(10_000, |m| m.id.0.max(10_000));
		let mut messaging = ui::MessagingUi::default();
		let themes_dir = local_store::data_dir()
			.map(|dir| dir.join("themes"))
			.unwrap_or_else(|_| std::path::PathBuf::from("themes"));
		let css_watcher = CssFileWatchWorker::spawn(themes_dir.clone(), cc.egui_ctx.clone());
		let css_discovery = if !demo {
			messaging.custom_css.themes_dir = Some(themes_dir.clone());
			Some(spawn_theme_discovery(
				&runtime,
				themes_dir,
				&cc.egui_ctx,
				false,
			))
		} else {
			messaging.custom_css.themes_dir = Some(themes_dir);
			None
		};
		if let Some(bundle) = startup_bundle {
			if let Ok(saved_appearance) = bundle.appearance {
				appearance = match saved_appearance {
					local_store::Appearance::System => egui::ThemePreference::System,
					local_store::Appearance::Light => egui::ThemePreference::Light,
					local_store::Appearance::Dark => egui::ThemePreference::Dark,
				};
				cc.egui_ctx.set_theme(appearance);
			}
			if let Ok(saved_variant) = bundle.theme_variant {
				let variant = saved_variant
					.as_deref()
					.and_then(ui::design::Variant::from_key)
					.unwrap_or_default();
				ui::design::set_variant(variant);
				ui::design::apply(&cc.egui_ctx);
			}
			match bundle.accounts {
				Ok(accounts) => {
					if let Some(store) = &mut store {
						store.retain_accounts(accounts.iter().map(|account| account.id).collect());
					}
					messaging.accounts = accounts;
				}
				Err(_) => {
					roster_failed = true;
					cache_error = true;
					cache_status = "Could not read or update the saved account list";
				}
			}
			if let Ok(rows) = bundle.account_presences {
				account_presences = rows;
			}
			tray_setting.restore(bundle.minimize_to_tray);
			game_activity.restore(bundle.game_activity);
			messaging.share_game_activity = game_activity.enabled;
			if let Some(value) = reading.restore(bundle.reading_preferences) {
				messaging.apply_reading_preferences(&cc.egui_ctx, value);
			}
			if let Ok(config) = bundle.power_modules {
				state.set_local_notification_config(local_notification_config(&config));
				messaging.set_power_modules(config);
			}
			match bundle.custom_css {
				Ok(settings) => {
					let file_name = settings.active_theme_file.clone();
					messaging.custom_css.restore(
						&cc.egui_ctx,
						settings.enabled,
						settings.css,
						settings.active_theme_file,
					);
					if let Some(file_name) = file_name {
						messaging.custom_css.active_theme_file_changed = false;
						css_watcher.set_active_file(Some(file_name));
					}
				}
				Err(_) => {
					messaging.custom_css.status = "Could not load saved Custom CSS.".into();
				}
			}
			if !demo
				&& loading_saved
				&& let Ok(Some(snapshot)) = bundle.workspace_snapshot
				&& state.hydrate_workspace_snapshot(to_core_snapshot(snapshot))
			{
				hydrated_from_snapshot = true;
				if let Some(user) = &state.user
					&& let Some(cached_presence) = account_presences.get(&user.id).cloned()
				{
					messaging.adopt_account_presence(cached_presence);
				}
				if let Ok(messages) = bundle.last_channel_messages
					&& !messages.is_empty()
					&& let Some(selected) = state.selected
					&& messages.iter().all(|message| message.channel == selected)
					&& state.timeline.seed_cache(messages).is_ok()
				{
					state.older_exhausted = bundle.last_channel_history_start.unwrap_or(false);
					state.revision += 1;
					state.bump_timeline_revision();
				}
			}
		} else if !demo {
			// Fallback when the store was temporarily unavailable at startup: queue async loads.
			cache_status = "Loading local appearance…";
			cache_pending += usize::from(cache.as_ref().is_some_and(|cache| {
				cache.queue(
					state.generation,
					model::Id(0),
					cache::Operation::LoadAppearance,
				)
			}));
			if let Some(cache) = &cache
				&& cache.queue(
					state.generation,
					model::Id(0),
					cache::Operation::LoadAccounts,
				) {
				cache_pending += 1;
			}
			if let Some(cache) = &cache
				&& cache.queue(
					state.generation,
					model::Id(0),
					cache::Operation::LoadAccountPresences,
				) {
				cache_pending += 1;
			}
			if cache.as_ref().is_some_and(|cache| {
				cache.queue(
					state.generation,
					model::Id(0),
					cache::Operation::LoadMinimizeToTray,
				)
			}) {
				cache_pending += 1;
			} else {
				tray_setting.failed = true;
			}
			if cache.as_ref().is_some_and(|cache| {
				cache.queue(
					state.generation,
					model::Id(0),
					cache::Operation::LoadGameActivity,
				)
			}) {
				cache_pending += 1;
			} else {
				game_activity.failed = true;
			}
			if let Some(cache) = &cache {
				if cache.queue(
					state.generation,
					model::Id(0),
					cache::Operation::LoadReadingPreferences,
				) {
					cache_pending += 1;
				} else {
					reading.restore(Err(local_store::StoreError::Unavailable));
				}
				if cache.queue(
					state.generation,
					model::Id(0),
					cache::Operation::LoadPowerModules,
				) {
					cache_pending += 1;
				}
				if cache.queue(
					state.generation,
					model::Id(0),
					cache::Operation::LoadCustomCss,
				) {
					cache_pending += 1;
				}
			}
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-voice") {
			for millis in [28, 31, 27, 104, 46, 33, 25, 29, 30, 28, 26, 29] {
				messaging.voice_latency.push(Duration::from_millis(millis));
			}
		}
		// Fixture video textures the view borrows by id; the desktop keeps them alive.
		#[cfg_attr(not(feature = "demo"), allow(unused_mut))]
		let mut demo_textures: Vec<egui::TextureHandle> = Vec::new();
		if !demo {
			messaging.custom_font.busy = cache.as_ref().is_some_and(|cache| {
				cache.queue(
					state.generation,
					model::Id(0),
					cache::Operation::LoadCustomFont,
				)
			});
			cache_pending += usize::from(messaging.custom_font.busy);
			messaging.custom_font.status = if messaging.custom_font.busy {
				"Loading saved font…"
			} else {
				"Could not load the saved font."
			};
		}
		messaging.minimize_to_tray = tray_setting.enabled;
		app_settings.apply(&mut messaging);
		#[cfg(feature = "demo")]
		if demo {
			// Fixtures never show first-run setup unless a capture asks for it.
			messaging.setup_pending = false;
			messaging.reading_preferences.compact_messages =
				std::env::args().any(|arg| arg == "--demo-compact");
			if let Some(step) = std::env::args().find_map(|arg| {
				arg.strip_prefix("--demo-setup")
					.map(|rest| rest.trim_start_matches('=').parse().unwrap_or(0))
			}) {
				messaging.preview_setup(step);
			}
			messaging.transparency_blur = transparency_available;
			// Robin stays pinned on home. #getting-started is the guild Favorites row.
			let _ = messaging
				.channel_preferences
				.set(model::Shortcut::Pinned, model::Id(22), true);
			let _ =
				messaging
					.channel_preferences
					.set(model::Shortcut::Favorite, model::Id(20), true);
			messaging.show_hidden_channels = true;
		}
		#[cfg(feature = "demo")]
		if frame_sample.is_some() {
			messaging.prepare_friends_sample();
		}
		messaging.tray_available = platform::tray::supported();
		messaging.startup_graphics_api = messaging.graphics_api;
		messaging.available_graphics_apis = gpu::available_apis();
		messaging.graphics_api_env_override = eframe::wgpu::Backends::from_env().is_some();
		// Name the adapter actually in use; a mismatch with the preference is the useful
		// detail in a graphics bug report.
		if let Some(render_state) = cc.wgpu_render_state.as_ref() {
			messaging.gpu_adapter = gpu::describe(&render_state.adapter.get_info());
			gpu_video::install(render_state);
		}
		let startup = startup::Startup::new(&cc.egui_ctx, &runtime, &mut messaging, demo);
		// A G-SYNC display follows this window's uneven presents and can flicker (#889), so the
		// interface offers the steady refresh rate once. An answered offer never loads the driver
		// library again, and fixtures ask only with `--demo-gsync-prompt`.
		let gsync = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
		if !demo && !messaging.steady_refresh_rate && !messaging.steady_refresh_prompted {
			let (found, wake) = (gsync.clone(), cc.egui_ctx.clone());
			platform::gsync::detect(move |enabled| {
				if enabled {
					eprintln!("[MashCord] G-SYNC display detected");
					found.store(true, std::sync::atomic::Ordering::Relaxed);
					wake.request_repaint();
				}
			});
		}
		// `--demo-update`: a pending release without any network check. The system title bar
		// comes with it, since that is when the sidebar prompt stands in for the title strip.
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-update") {
			messaging.hide_title_bar = true;
			// The demo updater owns the flags, so ask it for its synthetic release.
			messaging.updates.check_requested = true;
		}
		// `--demo-toast`: representative semantic colors, so the transient notice layer
		// can be captured without provoking a real failure.
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-toast") {
			messaging.toasts.push(
				ui::design::Level::Error,
				"Attach up to 10 files per message",
			);
			messaging.toasts.push(
				ui::design::Level::Warning,
				"Attachments must total at most 500 MB; account limits may be lower",
			);
			messaging
				.toasts
				.push(ui::design::Level::Success, "Friend request sent");
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-game-activity") {
			messaging.share_game_activity = true;
			messaging.own_game = Some("Playing osu!".into());
		}
		// `--demo-steady-refresh`: the steady refresh setting starts on, for frame-cadence samples.
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-steady-refresh") {
			messaging.steady_refresh_rate = true;
		}
		// `--demo-gsync-prompt`: the one-time steady refresh offer, without asking any driver.
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-gsync-prompt") {
			messaging.gsync_detected = true;
			// Saved or unreadable preferences may already count as an answer.
			messaging.steady_refresh_rate = false;
			messaging.steady_refresh_prompted = false;
		}
		// `--demo-call-stream`: the direct-message peer shares a synthetic screen this device is
		// watching, so the stream stage renders offline without any capture or network.
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-call-stream") {
			let peer = model::Id(2);
			if let Some(call) = &mut state.voice.active {
				for participant in &mut call.participants {
					if participant.user == peer {
						participant.streaming = true;
					}
				}
			}
			// Watching enlarges the share, as a click on Watch Stream does.
			if state.watch_stream(peer).is_some() {
				messaging.voice_focus = Some(ui::StageFocus::Stream(peer));
			}
			let (width, height) = (640usize, 360usize);
			let pixels = (0..width * height)
				.map(|i| {
					let (x, y) = (i % width, i / width);
					let grid = usize::from(x % 80 < 2 || y % 80 < 2) as u8;
					egui::Color32::from_rgb(
						24 + grid * 40 + (x * 90 / width) as u8,
						28 + grid * 40 + (y * 70 / height) as u8,
						48 + grid * 50,
					)
				})
				.collect();
			let image = egui::ColorImage::new([width, height], pixels);
			let texture =
				cc.egui_ctx
					.load_texture("synthetic-stream", image, egui::TextureOptions::LINEAR);
			messaging.voice_stream_view = Some(egui::load::SizedTexture::from_handle(&texture));
			demo_textures.push(texture);
			messaging.voice_stream_status = "Watching the stream";
			// `--demo-focus` additionally opens the enlarged stage layout.
			if std::env::args().any(|arg| arg == "--demo-focus") {
				messaging.voice_focus = Some(ui::StageFocus::Stream(peer));
			}
		}
		// `--demo-voice-video`: Robin's camera is a synthetic gradient and starts enlarged, so the
		// focused stage layout renders offline without any capture or network.
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-voice-video") {
			let robin = model::Id(2);
			for entry in &mut state.voice.roster {
				if entry.participant.user == robin {
					entry.participant.video = true;
				}
			}
			if let Some(call) = &mut state.voice.active {
				for participant in &mut call.participants {
					if participant.user == robin {
						participant.video = true;
					}
				}
			}
			let (width, height) = (320usize, 240usize);
			let pixels = (0..width * height)
				.map(|i| {
					let (x, y) = (
						(i % width) as f32 / width as f32,
						(i / width) as f32 / height as f32,
					);
					egui::Color32::from_rgb((90.0 + 120.0 * x) as u8, (60.0 + 90.0 * y) as u8, 140)
				})
				.collect();
			let image = egui::ColorImage::new([width, height], pixels);
			let texture = cc.egui_ctx.load_texture(
				"synthetic-remote-camera",
				image,
				egui::TextureOptions::LINEAR,
			);
			messaging
				.voice_remote_video
				.push((robin, egui::load::SizedTexture::from_handle(&texture)));
			demo_textures.push(texture);
			messaging.voice_focus = Some(ui::StageFocus::Participant(robin));
		}
		messaging.build = ui::design::Build {
			channel: if cfg!(debug_assertions) {
				ui::design::Channel::Dev
			} else if option_env!("MASHCORD_CHANNEL") == Some("nightly") {
				ui::design::Channel::Nightly
			} else {
				ui::design::Channel::Stable
			},
			version: env!("CARGO_PKG_VERSION"),
		};
		messaging.notification_test_available =
			demo && std::env::args().any(|arg| arg == "--demo-system-notifications");
		if messaging.notification_test_available {
			state.status = "Offline fixture · explicit system notification test";
		}
		#[cfg(feature = "demo")]
		if demo
			&& let Some(page) = std::env::args().find_map(|arg| {
				arg.strip_prefix("--demo-settings")
					.map(|rest| rest.trim_start_matches('=').to_lowercase())
			}) {
			// `--demo-settings` or `--demo-settings=account` etc.
			messaging.preview_settings(&page);
		}
		#[cfg(feature = "demo")]
		if demo
			&& let Some(tab) = std::env::args().find_map(|arg| {
				arg.strip_prefix("--demo-theme-maker")
					.map(|rest| rest.trim_start_matches('=').to_owned())
			}) {
			// `--demo-theme-maker` or `--demo-theme-maker=advanced`.
			messaging.preview_theme_maker(&tab);
		}
		#[cfg(feature = "demo")]
		if demo
			&& std::env::args().any(|arg| arg == "--demo-threads")
			&& let Some(selected) = state.selected
		{
			// Threads dialog for the fixture channel, for screenshots.
			messaging.preview_threads(selected);
		}
		#[cfg(feature = "demo")]
		if demo
			&& std::env::args().any(|arg| arg == "--demo-thread-view")
			&& let Some(thread) = state
				.channels
				.iter()
				.find(|c| {
					c.guild.is_some()
						&& matches!(c.kind, 10..=12)
						&& c.parent_id
							.and_then(|id| state.channel(id))
							.is_some_and(|p| matches!(p.kind, 0 | 5))
				})
				.map(|c| c.id)
		{
			// Open the fixture thread itself, so its starter message renders for screenshots.
			let _ = state.select(thread);
			// A short synthetic thread: its whole history fits, so the starter sits at the top.
			for id in [thread.0 + 10, thread.0 + 20, thread.0 + 30] {
				let _ = state
					.timeline
					.insert(test_support::message(id, thread), false, false);
			}
			state.history_pending = false;
			state.freshness = model::Freshness::Fresh;
			state.older_exhausted = true;
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-profile") {
			// Presence for the fixture card comes from the same synthetic People rows.
			let _ = state.request_members();
			if let Some(list) = &state.members {
				state.members = Some(demo_members(&state, list.guild, list.channel, list.request));
			}
			let user = if messaging.share_game_activity {
				state.user.clone().expect("demo has a current user")
			} else {
				test_support::message(1, model::Id(20)).author
			};
			messaging.preview_profile(user);
			state.status = "Offline fixture · synthetic profile card opened at startup";
		}
		#[cfg(feature = "demo")]
		let demo_typing = demo && std::env::args().any(|arg| arg == "--demo-reply");
		#[cfg(feature = "demo")]
		if demo_typing {
			// Reply bar plus an active typing row on the fixture conversation, for screenshots.
			state.reply = state
				.timeline
				.iter()
				.last()
				.map(|message| client_core::Reply::to(message.id));
			state.status = "Offline fixture · reply bar and typing row shown at startup";
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-pins") {
			messaging.preview_pins();
			state.status = "Offline fixture · pinned messages popout opened at startup";
		}
		#[cfg(feature = "demo")]
		if demo
			&& let Some(rest) = std::env::args().find_map(|arg| {
				arg.strip_prefix("--demo-account")
					.map(|rest| rest.trim_start_matches('=').to_owned())
			}) {
			// `--demo-account` or `--demo-account=status` for the written-status variant.
			if let Some(Command::EditProfile { user, request, .. }) = state.load_own_profile()
				&& !demo_loading
			{
				let profile = ui::synthetic_own_profile(state.user.as_ref().expect("demo user"));
				state.apply(client_core::Envelope {
					generation: state.generation,
					event: Event::ProfileEdited {
						user,
						request,
						result: Ok(Box::new(profile)),
					},
				});
			}
			if rest == "status" {
				messaging.own_presence.custom_status = "Shipping a nicer popout".into();
			}
			if let Some(user) = state.user.as_ref() {
				messaging.accounts = test_support::demo_accounts(user);
			}
			if rest == "status-editor" {
				messaging.own_presence.custom_status = "Shipping a nicer popout".into();
				messaging.preview_custom_status(state.generation);
			} else {
				messaging.preview_account_menu(state.generation);
			}
			state.status = "Offline fixture · account popout opened at startup";
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-stickers") {
			test_support::seed_stickers(&mut state);
			messaging.preview_sticker_picker();
			state.status = "Offline fixture: sticker picker";
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-emoji") {
			messaging.preview_emoji_picker();
			state.status = "Offline fixture · emoji popout opened at startup";
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-viewer") {
			// Opens the full-window media viewer on the fixture gallery message.
			messaging.preview_image_viewer(model::Id(500), model::Id(700));
			state.status = "Offline fixture · media viewer opened at startup";
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-captcha") {
			messaging.preview_verification(&mut state);
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-attachment=file") {
			// Non-image variant: exercises the file-kind glyph and extension badge.
			messaging.preview_attachment("quarterly-report.pdf", 1_482_311, None);
			state.status = "Offline fixture · synthetic file attachment staged in the composer";
			if std::env::args().any(|arg| arg == "--demo-external-upload")
				&& let Some(channel) = state.selected
			{
				messaging.external_upload.open(
					state.generation,
					channel,
					0,
					None,
					"quarterly-report.pdf".into(),
					1_482_311,
				);
			}
		} else if demo
			&& std::env::args()
				.any(|arg| arg == "--demo-attachment" || arg == "--demo-attachment=multi")
		{
			// Synthetic gradients stand in for decoded photos; no file is read or uploaded.
			let gradient = |width: usize, height: usize, hue: f32| {
				let pixels = (0..width * height)
					.map(|index| {
						let (x, y) = (
							(index % width) as f32 / width as f32,
							(index / width) as f32 / height as f32,
						);
						let ring = ((x - 0.65).powi(2) + (y - 0.4).powi(2)).sqrt();
						if ring < 0.12 {
							egui::Color32::from_rgb(255, 214, 102)
						} else {
							egui::Color32::from_rgb(
								(40.0 + 120.0 * y * hue) as u8,
								(110.0 + 90.0 * x) as u8,
								(190.0 - 60.0 * y / hue) as u8,
							)
						}
					})
					.collect();
				egui::ColorImage::new([width, height], pixels)
			};
			messaging.preview_attachment(
				"synthetic-holiday.png",
				2_437_120,
				Some(gradient(320, 200, 1.0)),
			);
			if std::env::args().any(|arg| arg == "--demo-attachment=multi") {
				// Batch variant: a portrait photo plus a document, like dropping three files.
				messaging.preview_attachment(
					"synthetic-portrait.png",
					1_106_944,
					Some(gradient(180, 320, 1.6)),
				);
				messaging.preview_attachment("synthetic-agenda.pdf", 482_311, None);
				state.status =
					"Offline fixture · three synthetic attachments staged in the composer";
			} else {
				state.status = "Offline fixture · synthetic attachment staged in the composer";
			}
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-sending") {
			messaging.preview_sending(&cc.egui_ctx, &mut state);
			state.status = "Offline fixture · synthetic pending message; no upload or send";
		}
		// `--demo-gifs`, `--demo-gifs=favorites`, `--demo-gifs=trending` or `--demo-gifs=<query>`.
		#[cfg(feature = "demo")]
		if demo
			&& let Some(section) = std::env::args().find_map(|arg| {
				arg.strip_prefix("--demo-gifs")
					.map(|rest| rest.strip_prefix('=').unwrap_or("").to_owned())
			}) {
			let favorites: Vec<_> = test_support::gif_page(None)
				.gifs
				.into_iter()
				.skip(2)
				.take(5)
				.collect();
			state.restore_gif_favorites(favorites);
			messaging.preview_gif_picker(&section);
			state.status = "Offline fixture · GIF popout opened at startup";
		}
		#[cfg(feature = "demo")]
		if demo
			&& let Some(query) = std::env::args()
				.find_map(|arg| arg.strip_prefix("--demo-search=").map(str::to_owned))
		{
			messaging.preview_search(&query);
			state.status = "Offline fixture · synthetic search opened at startup";
		}
		#[cfg(feature = "demo")]
		if demo
			&& std::env::args().any(|arg| arg == "--demo-browsing")
			&& let Some(channel) = state.selected
		{
			// Fixture-only: an unread marker on the oldest loaded message plus a targeted history
			// page, so both timeline overlays render without pointer input.
			let oldest = state.timeline.iter().next().map(|message| message.id);
			let _ = state.apply_read_state(client_core::read_state::Event::Snapshot {
				entries: Some(vec![(channel, oldest, 0)]),
				version: Some(1),
				partial: false,
			});
			state.history_targeted = true;
			state.status = "Offline fixture · unread strip and older-messages bar shown";
		}
		#[cfg_attr(not(feature = "demo"), allow(unused_mut))]
		let mut sign_in_panels = false;
		#[cfg_attr(not(feature = "demo"), allow(unused_mut))]
		let mut sign_in_forget = None;
		#[cfg_attr(not(feature = "demo"), allow(unused_mut))]
		let mut native = native_login::NativeLogin::default();
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-join-server") {
			if demo_loading {
				// Offline lookups never start, so this one is pending from the outset.
				state
					.invites
					.insert("mashcord".into(), (std::time::Instant::now(), None));
				messaging.open_rpc_invite(state.generation, "mashcord".into());
			} else {
				messaging.preview_join_server(state.generation);
			}
			state.status = "Offline fixture · join-server dialog opened at startup";
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-screen-share") {
			// Pairs with `--demo-call`: synthetic sources, never a real capture.
			messaging.preview_screen_share(&state);
			state.status = "Offline fixture · screen-share picker opened at startup";
		}
		#[cfg(feature = "demo")]
		if demo
			&& let Some(rest) = std::env::args().find_map(|arg| {
				arg.strip_prefix("--demo-login")
					.map(|rest| rest.trim_start_matches('=').to_owned())
			}) {
			// Fixture-only: render the sign-in screen without a session. `--demo-login` shows the
			// returning-owner layout with a synthetic roster (the actions stay inert); `=new`
			// shows the first-run layout, `=panels` the opened disclosures and `=failed` the
			// attention banner. `=mfa`, `=scanned`, `=expired` and `=error` show the native
			// form in those states.
			let form = matches!(rest.as_str(), "mfa" | "scanned" | "expired" | "error")
				|| rest.starts_with("settings");
			if form {
				native.preview(&rest);
			}
			// `=settings` opens the sign-in settings; `=settings-updates` on its updates page.
			match rest.as_str() {
				"settings" => messaging.open_sign_in_settings(),
				"settings-updates" => messaging.open_update_settings(),
				_ => {}
			}
			if !form && !matches!(rest.as_str(), "new" | "panels") {
				messaging.accounts = state
					.user
					.as_ref()
					.map(test_support::demo_accounts)
					.unwrap_or_default();
			}
			state.user = None;
			state.status = "Disconnected";
			sign_in_panels = rest == "panels";
			if rest == "forget" {
				sign_in_forget = messaging.accounts.get(1).map(|account| account.id);
			}
			if rest == "failed" {
				state.auth = AuthState::Failed;
				state.status = "Synthetic fixture failure · Discord was not contacted";
				state.failure_detail =
					Some("guilds[3].channels[12].permission_overwrites[0].allow: invalid type: null, expected a string".into());
			}
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg.starts_with("--demo-onboarding")) {
			demo::onboarding::open(&mut state);
		}
		#[cfg(feature = "demo")]
		if demo
			&& std::env::args().any(|arg| arg == "--demo-server-invite")
			&& let Some(guild) = state
				.selected
				.and_then(|id| state.channel(id))
				.and_then(|c| c.guild)
		{
			messaging.preview_server_invite(&mut state, guild);
		}
		#[cfg(feature = "demo")]
		if demo && std::env::args().any(|arg| arg == "--demo-server-settings") {
			demo::server_settings::open(&mut state, &mut messaging);
		}
		#[cfg(feature = "demo")]
		if demo
			&& std::env::args().any(|arg| arg == "--demo-server-notifications")
			&& let Some(guild) = state.guilds.first().map(|g| g.id)
		{
			// The new editor fixture includes a known server default: mentions only.
			state.guilds[0].default_message_notifications = Some(1);
			messaging.preview_server_notifications(&mut state, guild);
		}
		#[cfg(feature = "demo")]
		if demo_loading {
			// Withhold artwork before the first frame paints it; the per-frame hold keeps it so.
			if !demo_loading_partial {
				messaging.hold_demo_images();
			}
			// Data the fixture pre-seeds is requested again instead; `demo_fetch` never answers.
			if demo_loading_partial {
				// The latest page and the first People rows stay; scrolling asks for more.
				if let Some(Command::Members {
					guild: guild @ Some(_),
					channel: Some(channel),
					request,
					..
				}) = state.request_members()
				{
					let mut list = demo_members(&state, guild, channel, request);
					list.lazy = true;
					list.total = 60;
					state.members = Some(list);
				}
			} else if state.selected.is_some() {
				state.timeline.clear();
				let _ = state.history(None);
				state.members = None;
			}
			if let Some(channel) = state.selected {
				let _ = state.request_application_commands(channel, true);
			}
			state.stickers.packs.clear();
			state.stickers.loaded = false;
			state.stickers.loading = true;
			// Offline messaging permissions settle in client-core without a command.
			state.messaging_permissions.pending = true;
		}
		let mut hotkeys = platform::hotkeys::Hotkeys::new({
			let ctx = cc.egui_ctx.clone();
			move || ctx.request_repaint()
		});
		if !demo {
			hotkeys.sync(&messaging.keybinds, &runtime);
		}
		let system_theme = platform::system_theme::SystemTheme::watch(&runtime, {
			let ctx = cc.egui_ctx.clone();
			move || ctx.request_repaint()
		});
		let window = cc
			.winit_window()
			.ok_or("Native window unavailable")?
			.clone();
		// The window starts undecorated for either "hide decorations" or the custom title bar;
		// the saved preferences, not the live window, say which of the two it was.
		// The custom bar wins if a hand-edited file enables both.
		let undecorated = cfg!(target_os = "linux") && !window.is_decorated();
		messaging.custom_title_bar = undecorated && app_settings.current.custom_title_bar;
		messaging.hide_window_decorations = undecorated
			&& app_settings.current.hide_window_decorations
			&& !messaging.custom_title_bar;
		let custom_title_bar = messaging.custom_title_bar;
		app_settings.current.hide_window_decorations = messaging.hide_window_decorations;
		app_settings.current.custom_title_bar = messaging.custom_title_bar;
		#[cfg(target_os = "windows")]
		{
			use winit::platform::windows::{CornerPreference, WindowExtWindows as _};
			window.set_corner_preference(if platform::window_effects::visual_styles() {
				CornerPreference::Round
			} else {
				CornerPreference::DoNotRound
			});
			align_undecorated_surface(&window);
		}
		// The GPU surface and X11 visual are selected at startup. Opaque launches
		// keep the same native/compositor path as builds without window effects.
		// KWin hiding runs its D-Bus worker on the application runtime.
		let tray_window = {
			let _runtime = runtime.enter();
			tray_window::State::default()
		};
		#[cfg(target_os = "macos")]
		let app_menu = {
			let wake = cc.egui_ctx.clone();
			platform::app_menu::AppMenu::new(
				window.clone(),
				move || wake.request_repaint(),
				ui::i18n::translate,
			)
			.ok()
			.map(|menu| (menu, ui::i18n::Language::System))
		};
		#[cfg(target_os = "windows")]
		let window_hwnd = {
			use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
			match window.window_handle().map(|handle| handle.as_raw()) {
				Ok(RawWindowHandle::Win32(handle)) => handle.hwnd.get(),
				_ => 0,
			}
		};
		#[cfg(not(target_os = "windows"))]
		let window_hwnd: isize = 0;
		let log_directory = local_store::data_dir().ok().map(|root| root.join("logs"));
		let log_verified = !demo
			&& log_directory.is_some()
			&& diagnostics::level() == env_diagnostics_level().unwrap_or(messaging.diagnostics_log);
		Ok(Self {
			proxy_auth: proxy_auth::Authentication::default(),
			api_proxy: tokio::sync::watch::channel(None).0,
			extensions: extension_bridge::Bridge::default(),
			extension_close_pending: false,
			login: None,
			native,
			captcha: captcha::Captcha::default(),
			connection: None,
			state,
			messaging,
			rpc_invite_seen: 0,
			pointer: pointer::Pointer::default(),
			downloads: downloads::Downloads::default(),
			audio: audio::Audio::default(),
			audio_in_timeline: false,
			video: video::Video::default(),
			inline_video_playing: false,
			_demo_textures: demo_textures,
			demo_video_autoplay: if std::env::args().any(|arg| arg == "--demo-video-paused") {
				Some(true)
			} else if std::env::args().any(|arg| arg == "--demo-video-playing") {
				Some(false)
			} else {
				None
			},
			notification_runtime: Default::default(),
			notifications: {
				let wake = cc.egui_ctx.clone();
				platform::notifications::Notifications::new(
					move || wake.request_repaint(),
					tray_window.restorer(),
				)
			},
			uploads: uploads::Uploads::default(),
			voice_recorder: None,
			soundboard_player: soundboard_audio::SoundboardPlayer::default(),
			interaction_files: Default::default(),
			group_icon: asset_pickers::IconPicker::default(),
			create_server_icon: asset_pickers::IconPicker::default(),
			profile_avatar: asset_pickers::IconPicker::default(),
			profile_banner: asset_pickers::BannerPicker::default(),
			last_native_rpc: None,
			server_icon: asset_pickers::IconPicker::default(),
			server_banner: asset_pickers::BannerPicker::default(),
			server_splash: asset_pickers::BannerPicker::default(),
			role_icon: asset_pickers::IconPicker::default(),
			role_icon_scope: None,
			emoji_upload: asset_pickers::EmojiUpload::default(),
			sticker_upload: asset_pickers::StickerUpload::default(),
			soundboard_upload: asset_pickers::SoundboardUpload::default(),
			clipboard: None,
			download_close_pending: false,
			window_blur: transparency_available
				.then(|| platform::window_effects::Blur::new(window.clone())),
			window,
			cached_history_request: None,
			maximize_after_show: false,
			monitor_geometry: None,
			monitor_period: None,
			frame_metrics: FrameMetrics::new(frame_sample),
			window_minimum: None,
			geometry_rest: app_settings::GeometryRest::default(),
			last_geometry_rects: None,
			cached_native_geometry: None,
			last_wayland_geometry_poll: None,
			window_hwnd,
			window_focused: true,
			last_gateway_activity: None,
			window_occluded: false,
			last_occlusion_check: None,
			windows_backdrop_suspended: false,
			last_activity_at: std::time::Instant::now(),
			#[cfg(feature = "demo")]
			rendering_demo: (demo && std::env::args().any(|arg| arg == "--demo-rendering"))
				.then(demo::rendering::RenderingDemo::default),
			avatars: None,
			avatar_cleanup: None,
			avatar_start_failed: false,
			avatar_clear_account: None,
			voice: voice::Voice::default(),
			wake_lock: None,
			runtime,
			store,
			cache,
			cache_pending,
			cache_clears: Default::default(),
			cache_error,
			cache_status,
			appearance,
			appearance_changed: false,
			transparency_available,
			window_transparent: transparency_available || custom_title_bar,
			reading,
			power_modules_changed_locally: false,
			message_logs_loaded_for: None,
			bookmarks_loaded_for: None,
			app_settings,
			font_picker: None,
			font_families: None,
			css_watcher,
			css_discovery,
			css_import_picker: None,
			css_export_picker: None,
			chat_export_picker: None,
			css_saving: false,
			hydrated_from_snapshot,
			snapshot_dirty: false,
			snapshot_dirty_since: None,
			snapshot_saving: false,
			snapshot_tracked_key: None,
			uploads_selection_synced: None,
			activity_sync_key: None,
			updater: updater::Updater::new(demo),
			game_activity,
			game_mentions: Default::default(),
			registered_games: if demo {
				registered_games::Registered::default()
			} else {
				registered_games::Registered::load()
			},
			tray_setting,
			startup,
			gsync,
			tray: None,
			tray_window,
			#[cfg(target_os = "macos")]
			app_menu,
			instance: Default::default(),
			hotkeys,
			ptt_down: None,
			system_theme,
			tray_error: None,
			#[cfg(feature = "demo")]
			demo_typing,
			#[cfg(feature = "demo")]
			demo_loading,
			#[cfg(feature = "demo")]
			demo_loading_partial,
			variant_changed: false,
			pending_save: None,
			pending_account_save: None,
			token_refreshed: false,
			log_directory,
			log_verified,
			log_open_refused: false,
			diagnostics_save: None,
			account_presences,
			presence_authoritative: false,
			presence_saved: None,
			confirming_forget: sign_in_forget,
			sign_in_copied: None,
			sign_in_notice: None,
			last_stop: None,
			credential_status: if demo {
				""
			} else if loading_saved {
				"Checking saved login…"
			} else {
				"Could not read the saved login. Sign in again."
			},
			forgetting: false,
			confirming_close: false,
			confirming_logout: false,
			end_intent: SessionEnd::Logout,
			switching: None,
			switched_account: None,
			retry_with_saved: false,
			roster_pending: false,
			roster_failed,
			roster_generation: None,
			close_approved: false,
			fixture_only: demo,
			about_open: sign_in_panels,
			token_open: sign_in_panels,
			sign_in_height: 0.0,
			#[cfg(feature = "demo")]
			synthetic_id,
			token_input: Zeroizing::new(String::new()),
		})
	}
}

fn env_diagnostics_level() -> Option<diagnostics::Level> {
	static LEVEL: std::sync::OnceLock<Option<diagnostics::Level>> = std::sync::OnceLock::new();
	*LEVEL.get_or_init(|| {
		let value = std::env::var("MASHCORD_DIAGNOSTICS_LEVEL").ok()?;
		match value.trim().to_ascii_lowercase().as_str() {
			"off" => Some(diagnostics::Level::Off),
			"error" => Some(diagnostics::Level::Error),
			"warn" => Some(diagnostics::Level::Warn),
			"info" => Some(diagnostics::Level::Info),
			"debug" => Some(diagnostics::Level::Debug),
			_ => None,
		}
	})
}

impl Desktop {
	fn queue_cache(&mut self, operation: cache::Operation) -> bool {
		if let Some(user) = &self.state.user {
			if matches!(operation, cache::Operation::ClearHistory) {
				self.request_history_clear(user.id);
				return true;
			}
			self.queue_cache_for(user.id, operation)
		} else {
			false
		}
	}
	fn queue_cache_for(&mut self, account: model::Id, operation: cache::Operation) -> bool {
		if self.state.demo || self.fixture_only {
			return false;
		}
		if let Some(cache) = &self.cache {
			if matches!(
				operation,
				cache::Operation::LoadChannel { .. }
					| cache::Operation::SaveChannel { .. }
					| cache::Operation::SaveChanges { .. }
			) && !cache.history.allows(cache.history.epoch())
			{
				return false;
			}
			if cache.queue(self.state.generation, account, operation) {
				self.cache_pending += 1;
				if !self.cache_error {
					self.cache_status = "Saving local changes…";
				}
				return true;
			} else {
				self.cache_error = true;
				self.cache_status = "Local storage queue full; some changes are not saved";
			}
		}
		false
	}
	/// Applies the owner's diagnostic log choice and opens the log folder when the page asks for
	/// it. The first frame also reports a start-up install that could not write, so the page
	/// explains instead of promising a file. Nothing here touches an account or a service.
	fn sync_diagnostics_log(&mut self, ctx: &egui::Context) {
		if self.fixture_only || self.state.demo {
			self.messaging.open_log_folder_requested = false;
			return;
		}
		let level = env_diagnostics_level().unwrap_or(self.messaging.diagnostics_log);
		if diagnostics::level() != level || !self.log_verified {
			self.log_verified = true;
			self.apply_diagnostics_log(level);
		}
		if diagnostics::install_status() == diagnostics::InstallStatus::Pending {
			ctx.request_repaint_after(Duration::from_millis(50));
			return;
		}
		self.messaging.diagnostics_log_failed =
			diagnostics::install_status() == diagnostics::InstallStatus::Failed;
		let log_path = diagnostics::path();
		if log_path.as_deref().and_then(std::path::Path::to_str)
			!= self.messaging.diagnostics_log_path.as_deref()
		{
			self.messaging.diagnostics_log_path = log_path.map(|path| path.display().to_string());
		}
		if self.messaging.open_log_folder_requested {
			self.messaging.open_log_folder_requested = false;
			self.messaging.diagnostics_log_open_failed = false;
			// A folder repaired outside the app starts working here instead of after a restart.
			if self.messaging.diagnostics_log_failed {
				self.apply_diagnostics_log(level);
				ctx.request_repaint_after(Duration::from_millis(50));
				return;
			}
			let folder = diagnostics::path()
				.and_then(|path| path.parent().map(std::path::Path::to_path_buf))
				.or_else(|| self.log_directory.clone());
			if let Some(folder) = folder {
				// A button that appears to do nothing is worse than a logged reason. Once the
				// system has refused the shell for this process, asking again only repeats the
				// refusal, so the path goes to the clipboard instead.
				if self.log_open_refused {
					ctx.copy_text(folder.display().to_string());
					self.messaging.diagnostics_log_open_failed = true;
				} else if let Err(code) = platform::open_folder(&folder) {
					self.log_open_refused = true;
					self.messaging.diagnostics_log_open_failed = true;
					// The system refused the shell; the path still has to reach the owner.
					ctx.copy_text(folder.display().to_string());
					diagnostics::record_fields(
						diagnostics::Category::App,
						diagnostics::Level::Warn,
						"log folder not opened",
						&[("code", code.into())],
					);
					// Whether process creation works at all separates a shell policy from a
					// security product that blocks this binary from starting anything.
					match platform::spawn_probe() {
						Ok(()) => diagnostics::record(
							diagnostics::Category::App,
							diagnostics::Level::Warn,
							"process creation works",
						),
						Err(probe) => diagnostics::record_fields(
							diagnostics::Category::App,
							diagnostics::Level::Warn,
							"process creation refused",
							&[("code", probe.into())],
						),
					}
				}
			}
		}
	}
	/// Applies a log level, names the file in the page and reports a folder that cannot be written
	/// instead of promising one. A machine with no resolvable data folder still gets a log: the
	/// crate falls back to its own folder in the temporary directory and the page names it.
	fn apply_diagnostics_log(&mut self, level: diagnostics::Level) {
		let directory = self
			.log_directory
			.clone()
			.unwrap_or_else(diagnostics::fallback_directory);
		diagnostics::install(level, directory);
		self.messaging.diagnostics_log_failed = false;
		self.messaging.diagnostics_log_path =
			diagnostics::path().map(|path| path.display().to_string());
	}
	/// One text file for a bug report: environment, subsystem statuses and the recent log. Every
	/// value is a flag, a number, or a status string the interface already shows; account, channel,
	/// message, path and credential values stay out of it.
	fn diagnostics_report(&self, ctx: &egui::Context) -> String {
		use std::fmt::Write;
		let mut report = String::with_capacity(24 * 1024);
		report.push_str("# MashCord diagnostics\n\n");
		report.push_str(&self.messaging.diagnostic_info(ctx));
		report.push('\n');
		let log_file = diagnostics::path()
			.map(|path| path.display().to_string())
			.unwrap_or_else(|| "none".into());
		let _ = writeln!(report, "\n- **Log level:** {:?}", diagnostics::level());
		let _ = writeln!(report, "- **Log file:** {log_file}");
		let _ = writeln!(report, "- **Local cache:** {}", self.cache_status);
		let _ = writeln!(report, "- **Saved login:** {}", self.credential_status);
		let _ = writeln!(
			report,
			"- **Session:** authenticated={} gateway={} connection={}",
			self.state.auth == AuthState::Authenticated,
			self.state.gateway_connected,
			self.connection.is_some()
		);
		let now = std::time::Instant::now();
		let or_none = |text: &str| if text.is_empty() { "none" } else { text }.to_owned();
		let _ = writeln!(report, "- **Status:** {}", or_none(self.state.status));
		let _ = writeln!(
			report,
			"- **Failure detail:** {}",
			or_none(self.state.failure_detail.as_deref().unwrap_or_default())
		);
		let stop = self.last_stop.as_ref();
		let _ = writeln!(
			report,
			"- **Last stop:** {}",
			stop.map_or_else(
				|| "none".to_owned(),
				|stop| format!(
					"{} · {} · ready={} · {} s ago",
					stop.reason,
					or_none(stop.detail.as_deref().unwrap_or_default()),
					stop.ready,
					now.duration_since(stop.at).as_secs()
				)
			)
		);
		// A live connection's latest Gateway report, else the one its stop kept.
		let gateway = self
			.connection
			.as_ref()
			.and_then(|connection| *connection.gateway_report.lock().ok()?)
			.or_else(|| stop?.gateway);
		let _ = writeln!(
			report,
			"- **Gateway:** {}",
			gateway.map_or_else(
				|| "no close, recovery or stop recorded".to_owned(),
				|gateway| describe_gateway_report(&gateway, now)
			)
		);
		let call = match self.state.voice.active.as_ref() {
			Some(call) if call.phase == client_core::voice::Phase::Failed => "failed",
			Some(_) => "active",
			None => "none",
		};
		let _ = writeln!(report, "- **Call:** {call}");
		let _ = writeln!(
			report,
			"- **Voice devices:** {}",
			self.messaging.voice_device_status
		);
		let _ = writeln!(
			report,
			"- **Notifications:** {}",
			self.messaging.notification_status
		);
		report.push_str("\n## Recent log\n\n```\n");
		report.push_str(&diagnostics::recent(400));
		report.push_str("\n```\n");
		report
	}
	/// Writes that report after the owner picks a destination, and names the file in the page.
	fn sync_diagnostics_save(&mut self, ctx: &egui::Context) {
		if std::mem::take(&mut self.messaging.diagnostics_save_requested)
			&& self.diagnostics_save.is_none()
		{
			let report = self.diagnostics_report(ctx);
			let (send, receive) = std::sync::mpsc::sync_channel(1);
			let parent = self.window.clone();
			let wake = ctx.clone();
			self.runtime.spawn(async move {
				let destination =
					platform::save::text_destination(parent, "mashcord-diagnostics.txt").await;
				let outcome = match destination {
					Some(path) => {
						let written = path.clone();
						match tokio::task::spawn_blocking(move || std::fs::write(&written, report))
							.await
						{
							Ok(Ok(())) => Some(Ok(path)),
							_ => Some(Err(())),
						}
					}
					// The owner closed the dialog: nothing to report and nothing to hide.
					None => None,
				};
				let _ = send.send(outcome);
				wake.request_repaint();
			});
			self.diagnostics_save = Some(receive);
		}
		if let Some(Ok(outcome)) = poll_oneshot(&mut self.diagnostics_save) {
			match outcome {
				Some(Ok(path)) => {
					self.messaging.diagnostics_saved_path = Some(path.display().to_string());
					diagnostics::record(
						diagnostics::Category::App,
						diagnostics::Level::Info,
						"diagnostics saved",
					);
				}
				Some(Err(())) => diagnostics::record(
					diagnostics::Category::App,
					diagnostics::Level::Warn,
					"diagnostics not saved",
				),
				None => {}
			}
		}
	}
	fn save_app_preferences(&mut self) {
		if self.fixture_only || self.state.demo {
			return;
		}
		self.app_settings.observe(&self.messaging);
		self.cache_pending += usize::from(
			self.app_settings
				.save(self.cache.as_ref(), self.state.generation),
		);
	}
	fn accept_font(&mut self, ctx: &egui::Context, result: &font_import::Selected) {
		self.messaging.custom_font.busy = false;
		match result {
			Ok(font) => {
				ui::fonts::apply_custom(ctx, font.as_ref());
				self.messaging.custom_font.name = font.as_ref().map(|font| font.name.clone());
				self.messaging.custom_font.status = "";
			}
			Err(error) => self.messaging.custom_font.status = error,
		}
	}
	fn save_font(&mut self, ctx: &egui::Context, font: Option<ui::fonts::CustomFont>) {
		if self.fixture_only || self.state.demo {
			self.accept_font(ctx, &Ok(font));
			self.messaging.custom_font.status = "Preview only; this font is not saved.";
		} else {
			self.messaging.custom_font.busy =
				self.queue_cache_for(model::Id(0), cache::Operation::SaveCustomFont(font));
			self.messaging.custom_font.status = if self.messaging.custom_font.busy {
				"Saving font…"
			} else {
				"Could not save the font. Try again."
			};
		}
	}
	fn sync_fonts(&mut self, ctx: &egui::Context) {
		if let Some(polled) = poll_oneshot(&mut self.font_picker) {
			self.messaging.custom_font.busy = false;
			self.messaging.custom_font.status = "";
			match polled.unwrap_or(Err("Font import interrupted. Try again.")) {
				Ok(Some(font)) => self.save_font(ctx, Some(font)),
				Ok(None) => {}
				Err(error) => self.messaging.custom_font.status = error,
			}
		}
		if let Some(polled) = poll_oneshot(&mut self.font_families) {
			self.messaging.custom_font.families = Some(polled.unwrap_or_default());
		}
		// Listing is independent of a pending save, so it is never dropped while busy.
		if matches!(
			self.messaging.custom_font.request,
			Some(ui::fonts::Action::List)
		) {
			self.messaging.custom_font.request = None;
			if self.font_families.is_none() && self.messaging.custom_font.families.is_none() {
				self.font_families = Some(font_import::installed(&self.runtime, ctx));
			}
		}
		if let Some(action) = self.messaging.custom_font.request.take()
			&& !self.messaging.custom_font.busy
		{
			match action {
				ui::fonts::Action::List => {}
				ui::fonts::Action::Select(family) => {
					self.font_picker = Some(font_import::load(&self.runtime, ctx, family));
					self.messaging.custom_font.busy = true;
					self.messaging.custom_font.status = "Loading font…";
				}
				ui::fonts::Action::Reset => self.save_font(ctx, None),
			}
		}
	}
	fn sync_custom_css(&mut self, ctx: &egui::Context) {
		use std::io::Read as _;
		let now = std::time::Instant::now();

		if let Some(polled) = poll_oneshot(&mut self.css_import_picker) {
			match polled.unwrap_or_else(|()| Err("CSS import interrupted. Try again.".into())) {
				Ok(Some((name, content))) => {
					self.messaging
						.custom_css
						.receive_imported_css(ctx, &name, content);
				}
				Ok(None) => {}
				Err(err) => self.messaging.custom_css.status = err,
			}
		}

		if let Some(polled) = poll_oneshot(&mut self.css_export_picker) {
			match polled.unwrap_or_else(|()| Err("CSS export interrupted. Try again.".into())) {
				Ok(Some(msg)) => self.messaging.custom_css.status = msg,
				Ok(None) => {}
				Err(err) => self.messaging.custom_css.status = err,
			}
		}

		if let Some(polled) = poll_oneshot(&mut self.chat_export_picker) {
			self.messaging
				.report_chat_export_result(polled.unwrap_or_else(|()| {
					Err("Conversation export interrupted. Try again.".into())
				}));
		}

		if self.chat_export_picker.is_none()
			&& let Some(request) = self.messaging.take_chat_export()
		{
			let (send, receive) = std::sync::mpsc::sync_channel(1);
			let future = platform::save::chat_export_destination(
				self.window.clone(),
				&request.suggested_filename,
				request.format.is_markdown(),
			);
			let ctx = ctx.clone();
			self.runtime.spawn(async move {
				let outcome = match future.await {
					None => Ok(None),
					Some(path) => tokio::task::spawn_blocking(move || {
						match std::fs::write(&path, request.content.as_bytes()) {
							Ok(()) => {
								let name = path
									.file_name()
									.and_then(|n| n.to_str())
									.unwrap_or(&request.suggested_filename);
								let note = if request.truncated {
									" (truncated)"
								} else {
									""
								};
								Ok(Some(format!(
									"Exported {} messages to {name}{note}.",
									request.message_count
								)))
							}
							Err(err) => Err(format!("Could not export conversation: {err}")),
						}
					})
					.await
					.unwrap_or_else(|_| Err("Conversation export interrupted. Try again.".into())),
				};
				let _ = send.send(outcome);
				ctx.request_repaint();
			});
			self.chat_export_picker = Some(receive);
		}

		if let Some(Ok((root, discovered, announce_status))) = poll_oneshot(&mut self.css_discovery)
		{
			let count = discovered.len();
			self.messaging
				.custom_css
				.set_discovered_themes(root, discovered);
			if announce_status {
				self.messaging.custom_css.status = format!("Found {count} .theme.css file(s).");
			}
		}

		let actions = std::mem::take(&mut self.messaging.custom_css.actions);
		for action in actions {
			match action {
				ui::custom_css_ui::CustomCssAction::ImportFile
					if self.css_import_picker.is_none() =>
				{
					let (send, receive) = std::sync::mpsc::sync_channel(1);
					let future = platform::save::css_theme_source(self.window.clone());
					let ctx = ctx.clone();
					self.runtime.spawn(async move {
						let outcome = match future.await {
							None => Ok(None),
							Some(path) => tokio::task::spawn_blocking(move || {
								let name = path
									.file_name()
									.and_then(|n| n.to_str())
									.unwrap_or("imported.theme.css")
									.to_owned();
								match std::fs::File::open(&path) {
									Ok(file) => {
										let mut buf = Vec::new();
										let limit = ui::css_theme::MAX_CSS_BYTES + 4;
										match file.take(limit as u64).read_to_end(&mut buf) {
											Ok(_) => match decode_bounded_utf8(buf, limit) {
												Ok(text) => Ok(Some((name, text))),
												Err(()) => {
													Err("Selected file is not valid UTF-8 CSS."
														.into())
												}
											},
											Err(err) => {
												Err(format!("Could not read CSS file: {err}"))
											}
										}
									}
									Err(err) => Err(format!("Could not open CSS file: {err}")),
								}
							})
							.await
							.unwrap_or_else(|_| Err("CSS import interrupted. Try again.".into())),
						};
						let _ = send.send(outcome);
						ctx.request_repaint();
					});
					self.css_import_picker = Some(receive);
				}
				ui::custom_css_ui::CustomCssAction::ExportFile { content }
					if self.css_export_picker.is_none() =>
				{
					let (send, receive) = std::sync::mpsc::sync_channel(1);
					let future = platform::save::css_theme_destination(
						self.window.clone(),
						"mashcord-custom.theme.css",
					);
					let ctx = ctx.clone();
					self.runtime.spawn(async move {
						let outcome =
							match future.await {
								None => Ok(None),
								Some(path) => tokio::task::spawn_blocking(move || {
									match std::fs::write(&path, content.as_bytes()) {
										Ok(()) => {
											let name = path
												.file_name()
												.and_then(|n| n.to_str())
												.unwrap_or("mashcord-custom.theme.css");
											Ok(Some(format!("Exported {name}.")))
										}
										Err(err) => {
											Err(format!("Could not export CSS file: {err}"))
										}
									}
								})
								.await
								.unwrap_or_else(|_| {
									Err("CSS export interrupted. Try again.".into())
								}),
							};
						let _ = send.send(outcome);
						ctx.request_repaint();
					});
					self.css_export_picker = Some(receive);
				}
				ui::custom_css_ui::CustomCssAction::ImportFile
				| ui::custom_css_ui::CustomCssAction::ExportFile { .. } => {}
				ui::custom_css_ui::CustomCssAction::RefreshThemes => {
					if self.css_discovery.is_none() {
						let root = self.css_watcher.themes_root().to_path_buf();
						self.css_discovery =
							Some(spawn_theme_discovery(&self.runtime, root, ctx, true));
					}
				}
				ui::custom_css_ui::CustomCssAction::OpenThemesFolder => {
					let root = self.css_watcher.themes_root().to_path_buf();
					let _ = std::fs::create_dir_all(&root);
					if platform::open_folder(&root).is_err() {
						self.messaging.custom_css.status =
							format!("Could not open themes folder: {}", root.display());
					}
				}
			}
		}

		if std::mem::take(&mut self.messaging.custom_css.active_theme_file_changed) {
			if let Some(file_name) = self.messaging.custom_css.active_theme_file.clone() {
				self.css_watcher.set_active_file(Some(file_name));
			} else {
				self.css_watcher.set_active_file(None);
				self.messaging.custom_css.clear_file_bundle(ctx);
			}
		}

		// Drain reloaded `.theme.css` bundles from the background watcher (zero UI-thread I/O
		// and zero idle repaints while unchanged).
		while let Some((file_name, bundle, is_reload)) = self.css_watcher.try_recv() {
			if self.messaging.custom_css.active_theme_file.as_deref() == Some(file_name.as_str()) {
				self.messaging
					.custom_css
					.receive_file_bundle(ctx, &file_name, bundle, is_reload);
			}
		}

		// Debounced persistence to SQLite so typing never spams disk writes.
		if !self.fixture_only && !self.state.demo && !self.css_saving {
			if self.messaging.custom_css.ready_to_persist(now) {
				let (enabled, css, active_theme_file) =
					self.messaging.custom_css.take_persist_snapshot();
				let payload = local_store::CustomCssSettings {
					enabled,
					css,
					active_theme_file,
				}
				.clamped();
				if self.queue_cache_for(model::Id(0), cache::Operation::SaveCustomCss(payload)) {
					self.css_saving = true;
				} else {
					self.messaging.custom_css.dirty_persist = true;
				}
			} else if self.messaging.custom_css.dirty_persist {
				// Schedule a wakeup when live-apply is off so idle CSS edits still flush to disk.
				ctx.request_repaint_after(Duration::from_millis(500));
			}
		}
	}
	fn save_reading_preferences(&mut self, ctx: &egui::Context) {
		if self.fixture_only {
			return;
		}
		let now = std::time::Instant::now();
		// Finish changes made before entering preview; never persist preview controls.
		if !self.state.demo {
			self.reading
				.observe(self.messaging.reading_preferences, now);
			if std::mem::take(&mut self.messaging.reading_save_requested) {
				self.reading.request_save(now);
			}
		}
		if self.reading.ready(now) {
			let accepted = self.cache.as_ref().is_some_and(|cache| {
				cache.queue(
					self.state.generation,
					model::Id(0),
					cache::Operation::SaveReadingPreferences(self.reading.current),
				)
			});
			self.reading.queued(accepted);
			self.cache_pending += usize::from(accepted);
		}
		if let Some(delay) = self.reading.remaining(now) {
			ctx.request_repaint_after(delay);
		}
		self.messaging.reading_status = self.reading.status();
	}
	fn save_power_modules(&mut self) {
		if self.fixture_only || self.state.demo {
			return;
		}
		if let Some(config) = self.messaging.take_power_modules_changed() {
			self.power_modules_changed_locally = true;
			self.state
				.set_local_notification_config(local_notification_config(&config));
			let _ = self.queue_cache_for(
				model::Id(0),
				cache::Operation::SavePowerModules(Box::new(config)),
			);
		}
	}
	fn sync_local_notifications(&mut self) {
		let cfg = self.messaging.power_modules();
		let current = self.state.local_notification_config();
		let kw_on = cfg.is_enabled(model::PowerModuleId::KeywordNotify);
		let friend_on = cfg.is_enabled(model::PowerModuleId::FriendNotifications);
		let stream_on = cfg.is_enabled(model::PowerModuleId::StreamNotifications);
		let rel_on = cfg.is_enabled(model::PowerModuleId::RelationshipNotifier);
		let patterns_match = if kw_on {
			current.keyword_patterns == cfg.keyword_notify_patterns
		} else {
			current.keyword_patterns.is_empty()
		};
		if current.keyword_notify == kw_on
			&& current.friend_notifications == friend_on
			&& current.stream_notifications == stream_on
			&& current.relationship_notifier == rel_on
			&& patterns_match
		{
			return;
		}
		self.state
			.set_local_notification_config(local_notification_config(cfg));
	}
	fn sync_message_logger(&mut self) {
		let logger_on = self.state.user.is_some()
			&& self
				.messaging
				.power_modules()
				.is_enabled(model::PowerModuleId::MessageLogger);
		self.state.set_message_logger_enabled(logger_on);

		if self.messaging.take_clear_message_logs_requested() {
			self.state.clear_message_logs();
			if !self.fixture_only && !self.state.demo && self.state.user.is_some() {
				self.queue_cache(cache::Operation::ClearMessageLogs);
			}
		}

		let persist_on = logger_on
			&& !self.fixture_only
			&& !self.state.demo
			&& self
				.messaging
				.power_modules()
				.is_enabled(model::PowerModuleId::MessageLoggerPersist);
		if persist_on && let Some(account) = self.state.user.as_ref().map(|u| u.id) {
			let scope = (self.state.generation, account);
			if self.message_logs_loaded_for != Some(scope)
				&& (self.cache.is_none() || self.queue_cache(cache::Operation::LoadMessageLogs))
			{
				self.message_logs_loaded_for = Some(scope);
			}
			let pending = self.state.message_logger.take_pending_persist();
			if !pending.is_empty() {
				self.queue_cache(cache::Operation::AppendMessageLogs(pending));
			}
		} else {
			self.state.message_logger.discard_pending_persist();
		}
	}
	fn sync_bookmarks(&mut self) {
		let Some(account) = self.state.user.as_ref().map(|u| u.id) else {
			if self.bookmarks_loaded_for.is_some() {
				self.bookmarks_loaded_for = None;
				self.messaging.clear_bookmarks();
			} else {
				let _ = self.messaging.take_bookmark_mutations();
			}
			return;
		};
		let scope = (self.state.generation, account);
		if self.bookmarks_loaded_for != Some(scope) {
			self.messaging.clear_bookmarks();
			if self.fixture_only
				|| self.state.demo
				|| self.cache.is_none()
				|| self.queue_cache(cache::Operation::LoadBookmarks)
			{
				self.bookmarks_loaded_for = Some(scope);
			}
		}
		let mutations = self.messaging.take_bookmark_mutations();
		if !self.fixture_only && !self.state.demo {
			for mutation in mutations {
				match mutation {
					ui::inbox::BookmarkMutation::Upsert(bookmark) => {
						self.queue_cache(cache::Operation::UpsertBookmark(bookmark));
					}
					ui::inbox::BookmarkMutation::Remove(message_id) => {
						self.queue_cache(cache::Operation::RemoveBookmark(message_id));
					}
				}
			}
		}
	}
	/// Applies mute (bit 1) and deafen (bit 2) toggles from a hotkey or the tray.
	fn toggle_voice(&mut self, toggles: u8) {
		if toggles == 0 || self.fixture_only {
			return;
		}
		// Toggle from the newest choice; a mute and deafen in one frame apply in order.
		let mut latest = None;
		if toggles & 1 != 0 {
			latest = Some(self.messaging.toggle_voice(false));
		}
		if toggles & 2 != 0 {
			latest = Some(self.messaging.toggle_voice(true));
		}
		let (muted, deafened) =
			latest.unwrap_or((self.messaging.voice_muted, self.messaging.voice_deafened));
		if self.state.auth == AuthState::Authenticated
			&& let Some(command) = self.state.set_call_mute(muted, deafened)
			&& !self.state.demo
		{
			self.command(command);
		}
	}
	fn sync_tray(&mut self, ctx: &egui::Context) {
		let previous_status = self.messaging.tray_status;
		self.tray_setting.observe(self.messaging.minimize_to_tray);
		if self.tray_setting.dirty && !self.tray_setting.saving {
			self.tray_error = None;
			let accepted = !self.fixture_only
				&& !self.state.demo
				&& self.cache.as_ref().is_some_and(|cache| {
					cache.queue(
						self.state.generation,
						model::Id(0),
						cache::Operation::SaveMinimizeToTray(self.tray_setting.enabled),
					)
				});
			self.tray_setting.dirty = false;
			self.tray_setting.saving = accepted;
			self.tray_setting.failed = !accepted && !self.fixture_only && !self.state.demo;
			self.cache_pending += usize::from(accepted);
		}
		if self.tray_error.is_some() {
			self.tray = None;
		} else if self.tray.is_none() {
			let wake = ctx.clone();
			#[cfg(target_os = "linux")]
			let tray = {
				let _runtime = self.runtime.enter();
				platform::tray::Tray::new(
					move || wake.request_repaint(),
					self.tray_window.restorer(),
				)
			};
			#[cfg(not(target_os = "linux"))]
			let tray = platform::tray::Tray::new(self.window.clone(), move || wake.request_repaint());
			match tray {
				Ok(tray) => self.tray = Some(tray),
				Err(error) => self.tray_error = Some(error),
			}
		}
		if let Some(tray) = &self.tray {
			let deafened = self.messaging.voice_deafened
				|| self
					.state
					.voice
					.active
					.as_ref()
					.is_some_and(|c| c.deafened || c.server_deafened);
			let muted = self.messaging.voice_muted
				|| self
					.state
					.voice
					.active
					.as_ref()
					.is_some_and(|c| c.muted || c.server_muted);
			let speaking = self
				.state
				.user
				.as_ref()
				.is_some_and(|own| self.messaging.voice_speaking.contains(&own.id));
			let voice_state = if deafened {
				platform::tray::VoiceState::Deafened
			} else if muted {
				platform::tray::VoiceState::Muted
			} else if speaking {
				platform::tray::VoiceState::Speaking
			} else {
				platform::tray::VoiceState::Unmuted
			};
			tray.set_voice_state(voice_state);
			tray.set_menu(&platform::tray::Menu {
				account: self
					.state
					.user
					.as_ref()
					.filter(|_| self.state.demo || self.state.auth == AuthState::Authenticated)
					.map(|user| user.name.as_str()),
				call: self
					.state
					.voice
					.active
					.as_ref()
					.filter(|call| call.phase != client_core::voice::Phase::Failed)
					.and_then(|call| self.state.channel(call.channel))
					.map(|channel| channel.name.as_str()),
				pings: self.notification_runtime.pings(),
				muted,
				deafened,
			});
		}
		if self.tray_window.hidden && !self.background_available() {
			self.tray_window.show(ctx);
		}
		// The icon remains registered independently of minimize-on-close.
		self.messaging.tray_status = self
			.tray_error
			.unwrap_or_else(|| self.tray_setting.status());
		if previous_status != self.messaging.tray_status {
			ctx.request_repaint();
		}
	}
	/// Native menu bar commands. Editing commands arrive as the events their shortcuts send.
	#[cfg(target_os = "macos")]
	fn app_menu(&mut self, ctx: &egui::Context) {
		use platform::app_menu::Command;
		let Some((menu, language)) = &mut self.app_menu else {
			return;
		};
		if *language != self.messaging.language {
			*language = self.messaging.language;
			let language = *language;
			menu.translate(|key| language.text(key));
		}
		let key = |key, modifiers, pressed| egui::Event::Key {
			key,
			physical_key: Some(key),
			pressed,
			repeat: false,
			modifiers: egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND | modifiers,
		};
		while let Some(command) = menu.take_command() {
			let event = match command {
				Command::Settings | Command::Updates => {
					self.tray_window.show(ctx);
					if self.native.open {
						if command == Command::Settings {
							self.messaging.open_sign_in_settings();
						} else {
							self.messaging.open_update_settings();
						}
					} else if self.state.user.is_some() {
						if command == Command::Settings {
							self.messaging.open_settings();
						} else {
							self.messaging.open_update_settings();
						}
					}
					None
				}
				Command::Quit => {
					self.tray_window.quit(ctx);
					None
				}
				// Never quits, tray or not; that is Quit's job.
				Command::CloseWindow => {
					self.tray_window.hide(ctx);
					None
				}
				Command::Undo => Some(key(egui::Key::Z, egui::Modifiers::NONE, true)),
				Command::Redo => Some(key(egui::Key::Z, egui::Modifiers::SHIFT, true)),
				Command::SelectAll => Some(key(egui::Key::A, egui::Modifiers::NONE, true)),
				Command::Cut => Some(egui::Event::Cut),
				Command::Copy => Some(egui::Event::Copy),
				Command::Paste => {
					// Like eframe's Cmd+V: the text, then the key release the composer also
					// reads to paste files and images.
					if let Ok(text) = arboard::Clipboard::new().and_then(|mut c| c.get_text())
						&& !text.is_empty()
					{
						let text = text.replace("\r\n", "\n");
						ctx.input_mut(|input| input.events.push(egui::Event::Paste(text)));
					}
					Some(key(egui::Key::V, egui::Modifiers::NONE, false))
				}
				Command::ZoomIn => {
					egui::gui_zoom::zoom_in(ctx);
					None
				}
				Command::ZoomOut => {
					egui::gui_zoom::zoom_out(ctx);
					None
				}
				Command::ActualSize => {
					ctx.set_zoom_factor(1.0);
					None
				}
				Command::Website => {
					ctx.open_url(egui::OpenUrl::new_tab(
						"https://github.com/MyMasha/MashCord",
					));
					None
				}
				Command::ReportIssue => {
					ctx.open_url(egui::OpenUrl::new_tab(
						"https://github.com/MyMasha/MashCord/issues/new/choose",
					));
					None
				}
			};
			if let Some(event) = event {
				ctx.input_mut(|input| input.events.push(event));
			}
		}
	}
	/// Whether closing may keep MashCord running without a window. macOS apps stay in the Dock
	/// until quit, and the Dock icon reopens the window.
	fn background_available(&self) -> bool {
		cfg!(target_os = "macos") || self.tray_available()
	}
	fn tray_available(&self) -> bool {
		if !self.tray_setting.enabled || self.tray_error.is_some() {
			return false;
		}
		#[cfg(target_os = "linux")]
		{
			self.tray
				.as_ref()
				.is_some_and(platform::tray::Tray::is_available)
		}
		#[cfg(not(target_os = "linux"))]
		{
			self.tray.is_some()
		}
	}
	fn presence_snapshot(&self) -> model::OwnPresence {
		model::OwnPresence {
			expires_at_ms: self.messaging.own_presence_expires,
			..self.messaging.own_presence.clone()
		}
	}
	fn adopt_remote_presence(&mut self, apply: bool) {
		let Some(connection) = &mut self.connection else {
			return;
		};
		if !connection.account_presence.has_changed().unwrap_or(false) {
			return;
		}
		let remote = connection.account_presence.borrow_and_update().clone();
		let Some(remote) = remote else {
			return;
		};
		if !apply {
			return;
		}
		self.messaging.adopt_account_presence(remote);
		self.presence_authoritative = true;
	}
	/// egui resolves System through `fallback_theme` when winit reports no system theme, as on
	/// Wayland and X11. A reported system theme still takes precedence on Windows and macOS.
	fn sync_system_theme(&self, ctx: &egui::Context) {
		let Some(dark) = self.system_theme.dark() else {
			return;
		};
		let theme = if dark {
			egui::Theme::Dark
		} else {
			egui::Theme::Light
		};
		if ctx.options(|options| options.fallback_theme) != theme {
			ctx.options_mut(|options| options.fallback_theme = theme);
		}
	}
	fn persist_account_presence(&mut self) {
		if !self.presence_authoritative
			|| self.state.demo
			|| self.fixture_only
			|| !self.messaging.own_presence.valid()
		{
			return;
		}
		let Some(account) = self.state.user.as_ref().map(|user| user.id) else {
			return;
		};
		if self
			.presence_saved
			.as_ref()
			.is_some_and(|(saved_acc, saved)| {
				*saved_acc == account
					&& saved.status == self.messaging.own_presence.status
					&& saved.custom_status == self.messaging.own_presence.custom_status
					&& saved.expires_at_ms == self.messaging.own_presence_expires
			}) {
			return;
		}
		let snapshot = self.presence_snapshot();
		if self.queue_cache(cache::Operation::SaveAccountPresence(snapshot.clone())) {
			self.account_presences.insert(account, snapshot.clone());
			self.presence_saved = Some((account, snapshot));
		}
	}
	/// Persists a compact workspace snapshot off the UI thread whenever an authenticated
	/// session reaches READY or its navigation structure changes (debounced).
	fn sync_workspace_snapshot(&mut self, ctx: &egui::Context) {
		if self.fixture_only
			|| self.state.demo
			|| self.hydrated_from_snapshot
			|| self.state.auth != AuthState::Authenticated
		{
			return;
		}
		let Some(account) = self.state.user.as_ref().map(|user| user.id) else {
			return;
		};
		let now = std::time::Instant::now();
		let key = (
			self.state.generation,
			self.state.selected,
			self.state.guilds.len(),
			self.state.channels.len(),
		);
		if self.snapshot_tracked_key != Some(key) {
			self.snapshot_tracked_key = Some(key);
			self.snapshot_dirty = true;
			self.snapshot_dirty_since.get_or_insert(now);
		}
		if !self.snapshot_dirty || self.snapshot_saving {
			return;
		}
		if let Some(since) = self.snapshot_dirty_since {
			let elapsed = now.saturating_duration_since(since);
			if elapsed < WORKSPACE_SNAPSHOT_DEBOUNCE {
				ctx.request_repaint_after(WORKSPACE_SNAPSHOT_DEBOUNCE - elapsed);
				return;
			}
		}
		self.snapshot_dirty = false;
		self.snapshot_dirty_since = None;
		if let Some(snapshot) = self
			.state
			.export_workspace_snapshot()
			.map(to_local_snapshot)
			&& self.queue_cache_for(
				account,
				cache::Operation::SaveWorkspaceSnapshot(Box::new(snapshot)),
			) {
			self.snapshot_saving = true;
		}
	}
	/// Drops a pre-READY cached workspace hydration if credential lookup or initial auth failed,
	/// returning cleanly to the sign-in screen without losing auth status/failure details.
	fn clear_hydrated_snapshot(&mut self, keep_auth_status: bool) {
		if !self.hydrated_from_snapshot {
			return;
		}
		self.hydrated_from_snapshot = false;
		let auth = self.state.auth;
		let status = self.state.status;
		let detail = self.state.failure_detail.clone();
		self.state.logout();
		self.messaging.clear();
		self.app_settings.apply(&mut self.messaging);
		self.messaging.share_game_activity = self.game_activity.enabled;
		if keep_auth_status {
			self.state.auth = auth;
			self.state.status = status;
			self.state.failure_detail = detail;
		}
	}
	fn sync_own_presence(&mut self, ctx: &egui::Context) {
		self.expire_own_status(ctx);
		let changed = std::mem::take(&mut self.messaging.own_presence_changed);
		self.adopt_remote_presence(!changed);
		if changed {
			self.presence_authoritative = true;
		}
		let valid = self.messaging.own_presence.valid();
		let previous_status = self.messaging.own_presence_status;
		self.messaging.own_presence_status = if !valid {
			"Status must be at most 128 characters without line breaks or surrounding spaces."
		} else if self.state.demo || self.fixture_only {
			"Offline preview: not shared or saved."
		} else if let Some(connection) = &self.connection {
			let save_error = *connection.presence_error.borrow();
			let rejected = if connection.own_presence.is_closed() {
				true
			} else if changed {
				let published = self.presence_snapshot();
				if connection.own_presence.send(published.clone()).is_err() {
					true
				} else {
					connection.presence_edits.send_replace(Some(published));
					false
				}
			} else {
				false
			};
			if rejected {
				"Could not update status: connection unavailable."
			} else if !self.state.gateway_connected {
				"Waiting for connection."
			} else {
				save_error.unwrap_or("")
			}
		} else {
			"Not connected; status is not shared."
		};
		self.persist_account_presence();
		if changed || previous_status != self.messaging.own_presence_status {
			ctx.request_repaint();
		}
	}
	/// A status with a "Clear after" deadline clears itself, then republishes like any edit.
	fn expire_own_status(&mut self, ctx: &egui::Context) {
		let Some(expires) = self.messaging.own_presence_expires else {
			return;
		};
		if self.messaging.own_presence.custom_status.is_empty() {
			self.messaging.own_presence_expires = None;
			return;
		}
		let now = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.unwrap_or_default()
			.as_millis()
			.min(u128::from(u64::MAX)) as u64;
		if now < expires {
			// Wake once at the deadline; egui otherwise sleeps through it on an idle window.
			ctx.request_repaint_after(std::time::Duration::from_millis(
				(expires - now).min(60_000),
			));
			return;
		}
		self.messaging.own_presence_expires = None;
		self.messaging.own_presence.expires_at_ms = None;
		self.messaging.own_presence.custom_status.clear();
		self.messaging.own_presence_changed = true;
		self.messaging
			.toasts
			.push(ui::design::Level::Info, "Custom status cleared");
	}
	fn native_custom_rpc_activity(cfg: &model::PowerModulesConfig) -> Option<model::RichActivity> {
		if !cfg.is_enabled(model::PowerModuleId::CustomRpcNative) {
			return None;
		}
		let name = cfg.custom_rpc_native.app_name.trim();
		if name.is_empty() {
			return None;
		}
		let details = cfg.custom_rpc_native.details.trim();
		let state = cfg.custom_rpc_native.state.trim();
		let activity = model::RichActivity {
			kind: 0,
			name: name.to_owned(),
			details: (!details.is_empty()).then(|| details.to_owned()),
			state: (!state.is_empty()).then(|| state.to_owned()),
			image: None,
			small_image: None,
			started_at: None,
			ends_at: None,
		};
		activity.valid().then_some(activity)
	}
	fn sync_game_activity(&mut self, ctx: &egui::Context) {
		let native_rpc = Self::native_custom_rpc_activity(self.messaging.power_modules());
		#[cfg(feature = "demo")]
		if self.state.demo {
			let previous_game = self.messaging.own_game.clone();
			let previous_status = self.messaging.game_activity_status;
			let activity = native_rpc.or_else(|| {
				self.messaging
					.share_game_activity
					.then(game_activity::demo_activity)
			});
			self.messaging.own_game = activity.as_ref().map(model::RichActivity::summary);
			self.messaging.running_game = self
				.messaging
				.share_game_activity
				.then(|| {
					let renamed = self
						.messaging
						.registered_games
						.iter()
						.find(|game| game.executable == "osu!.exe");
					model::registered_games::RunningGame {
						executable: "osu!.exe".into(),
						name: renamed.map_or_else(|| "osu!".into(), |game| game.name.clone()),
						application: Some(model::Id(367_827_983_903_490_050)),
						renamed: renamed.is_some(),
					}
				})
				.filter(|_| {
					!self
						.messaging
						.registered_games
						.iter()
						.any(|game| game.executable == "osu!.exe" && game.hidden)
				});
			let previous_auto_dnd = self.messaging.auto_dnd_active;
			let game_active =
				self.messaging.running_game.is_some() || self.messaging.own_game.is_some();
			self.messaging.auto_dnd_active = self
				.messaging
				.power_modules()
				.is_enabled(model::PowerModuleId::AutoDndWhilePlaying)
				&& game_active;
			let changed = self.state.set_local_game_activity(activity);
			self.messaging.game_activity_status = "settings-activity-status-offline-preview";
			if changed
				|| previous_auto_dnd != self.messaging.auto_dnd_active
				|| previous_game != self.messaging.own_game
				|| previous_status != self.messaging.game_activity_status
			{
				ctx.request_repaint();
			}
			return;
		}
		if self.fixture_only {
			return;
		}
		let previous_sharing = (
			self.messaging.discord_activity_sharing,
			self.messaging.discord_activity_sharing_busy,
			self.messaging.discord_activity_sharing_retry,
		);
		let previous_status = self.messaging.game_activity_status;
		self.registered_games.sync(&mut self.messaging, ctx);
		self.game_activity
			.observe(self.messaging.share_game_activity);
		if self.game_activity.dirty && !self.game_activity.saving {
			let accepted = self.cache.as_ref().is_some_and(|cache| {
				cache.queue(
					self.state.generation,
					model::Id(0),
					cache::Operation::SaveGameActivity(self.game_activity.enabled),
				)
			});
			self.game_activity.dirty = false;
			self.game_activity.saving = accepted;
			self.game_activity.failed = !accepted;
			self.cache_pending += usize::from(accepted);
		}
		let custom_changed = self.extensions.take_rich_presence_change();
		let sharing_request = self.messaging.discord_activity_sharing_request.take();
		let registered_len = self.registered_games.games().len();
		let sync_key = (
			self.state.generation,
			self.connection.is_some(),
			self.state.gateway_connected,
			self.game_activity.enabled,
			registered_len,
		);
		let native_rpc_changed = self.last_native_rpc != native_rpc;
		let mut dirty = self.activity_sync_key != Some(sync_key)
			|| custom_changed
			|| native_rpc_changed
			|| sharing_request.is_some()
			|| self.game_activity.needs_attention()
			|| self.messaging.game_activity_status != self.game_activity.status();
		if let Some(connection) = &mut self.connection {
			if custom_changed || self.activity_sync_key != Some(sync_key) {
				let custom = self.extensions.rich_presence();
				connection.custom_rich_presence.send_if_modified(|current| {
					if !custom_changed && current.as_ref() == custom {
						return false;
					}
					*current = custom.cloned();
					true
				});
			}
			let registered = self.registered_games.games();
			connection.registered_games.send_if_modified(|current| {
				if current.as_slice() == registered {
					return false;
				}
				*current = registered.to_vec();
				true
			});
			connection.share_activity.send_if_modified(|enabled| {
				if *enabled == self.game_activity.enabled {
					return false;
				}
				*enabled = self.game_activity.enabled;
				true
			});
			dirty |= connection.running_game.has_changed().unwrap_or(false)
				|| connection.rpc_invite.has_changed().unwrap_or(false)
				|| connection.game_activity.has_changed().unwrap_or(false)
				|| connection
					.activity_observation
					.has_changed()
					.unwrap_or(false)
				|| connection.activity_sharing.has_changed().unwrap_or(false)
				|| connection.spotify_activity.has_changed().unwrap_or(false);
		}
		if !dirty {
			let previous_auto_dnd = self.messaging.auto_dnd_active;
			let game_active =
				self.messaging.running_game.is_some() || self.messaging.own_game.is_some();
			self.messaging.auto_dnd_active = self
				.messaging
				.power_modules()
				.is_enabled(model::PowerModuleId::AutoDndWhilePlaying)
				&& game_active;
			if previous_auto_dnd != self.messaging.auto_dnd_active {
				ctx.request_repaint();
			}
			return;
		}
		self.activity_sync_key = Some(sync_key);
		self.last_native_rpc = native_rpc.clone();
		let previous_game = self.messaging.own_game.clone();
		self.messaging.own_game = None;
		self.messaging.discord_activity_sharing = None;
		self.messaging.discord_activity_sharing_busy = false;
		self.messaging.discord_activity_sharing_retry = false;
		let mut own_activity = None;
		self.messaging.game_activity_status = self.game_activity.status();
		if let Some(connection) = &mut self.connection {
			if self.game_activity.enabled && self.state.gateway_connected {
				let current_running = connection.running_game.borrow_and_update();
				if self.messaging.running_game != *current_running {
					self.messaging.running_game.clone_from(&current_running);
				}
			} else {
				let _ = connection.running_game.borrow_and_update();
				self.messaging.running_game = None;
			}
			// A local client may ask for an invite once; the dialog then waits for the user.
			if let Some((count, code)) = &*connection.rpc_invite.borrow_and_update()
				&& self.rpc_invite_seen < *count
			{
				self.rpc_invite_seen = *count;
				self.messaging
					.open_rpc_invite(self.state.generation, code.clone());
			}
			if self.game_activity.enabled && self.state.gateway_connected {
				match &*connection.game_activity.borrow_and_update() {
					Ok(game) => {
						self.messaging.own_game = game.as_ref().map(model::RichActivity::summary);
						own_activity = game.clone();
						let observation = *connection.activity_observation.borrow_and_update();
						if game.is_some() && !self.game_activity.needs_attention() {
							use discord_gateway::ActivityObservation as Observation;
							self.messaging.game_activity_status = match observation {
								Observation::Unconfirmed => "settings-activity-status-unconfirmed",
								Observation::ServerReceived => "settings-activity-status-received",
								Observation::ServerListed => "settings-activity-status-listed",
								Observation::ServerHidden => {
									self.messaging.discord_activity_sharing_retry = true;
									"settings-activity-status-hidden"
								}
								Observation::ServerMissing => "settings-activity-status-missing",
							};
						}
					}
					Err(error) => {
						let _ = connection.activity_observation.borrow_and_update();
						self.messaging.game_activity_status = error;
					}
				}
				match *connection.activity_sharing.borrow_and_update() {
					Ok(value) => {
						self.messaging.discord_activity_sharing = value;
						self.messaging.discord_activity_sharing_busy = value.is_none();
						if !self.game_activity.needs_attention() {
							match value {
								Some(false) => {
									self.messaging.game_activity_status =
										"settings-activity-status-sharing-off"
								}
								None => {
									self.messaging.game_activity_status =
										"settings-activity-status-checking"
								}
								Some(true) => {}
							}
						}
					}
					Err(_) => {
						self.messaging.discord_activity_sharing_retry = true;
						if !self.game_activity.needs_attention() {
							self.messaging.game_activity_status =
								"settings-activity-status-check-failed";
						}
					}
				}
				if let Some(enable) = sharing_request {
					if connection.activity_sharing_request.try_send(enable).is_ok() {
						self.messaging.discord_activity_sharing_busy = true;
						self.messaging.game_activity_status = "settings-activity-status-updating";
					} else {
						self.messaging.discord_activity_sharing_retry = true;
						self.messaging.game_activity_status =
							"settings-activity-status-request-failed";
					}
				}
			} else {
				let _ = connection.game_activity.borrow_and_update();
				let _ = connection.activity_observation.borrow_and_update();
				let _ = connection.activity_sharing.borrow_and_update();
			}
		} else {
			self.messaging.running_game = None;
		}
		// Detected games join Added Games so a wrong detection can be hidden later.
		let now_ms = std::time::SystemTime::now()
			.duration_since(std::time::UNIX_EPOCH)
			.unwrap_or_default()
			.as_millis()
			.min(u128::from(u64::MAX)) as u64;
		self.registered_games.record(&mut self.messaging, now_ms);
		// Keep the existing game preview; CustomRpcNative and Spotify fill the activity card when no game is active.
		if own_activity.is_none()
			&& let Some(rpc) = native_rpc
		{
			self.messaging.own_game = Some(rpc.summary());
			own_activity = Some(rpc);
		}
		if let Some(connection) = &mut self.connection {
			let spotify = connection.spotify_activity.borrow_and_update();
			if own_activity.is_none() && self.state.gateway_connected {
				own_activity = spotify.as_ref().map(|activity| activity.display());
			}
		}
		let previous_auto_dnd = self.messaging.auto_dnd_active;
		let game_active =
			self.messaging.running_game.is_some() || self.messaging.own_game.is_some();
		self.messaging.auto_dnd_active = self
			.messaging
			.power_modules()
			.is_enabled(model::PowerModuleId::AutoDndWhilePlaying)
			&& game_active;
		let changed = self.state.set_local_game_activity(own_activity);
		if changed
			|| previous_auto_dnd != self.messaging.auto_dnd_active
			|| previous_sharing
				!= (
					self.messaging.discord_activity_sharing,
					self.messaging.discord_activity_sharing_busy,
					self.messaging.discord_activity_sharing_retry,
				) || previous_game != self.messaging.own_game
			|| previous_status != self.messaging.game_activity_status
		{
			ctx.request_repaint();
		}
	}
	fn request_history_clear(&mut self, account: model::Id) {
		if self.state.demo || self.fixture_only {
			return;
		}
		let Some(cache) = &self.cache else {
			return;
		};
		cache.history.invalidate();
		cache.history.block();
		if !self.cache_clears.request(account) {
			cache.history.fail();
			self.cache_error = true;
			self.cache_status = "Cache cleanup backlog exceeded; history cache disabled until restart; deleted messages may remain on disk";
			return;
		}
		if !self.cache_error {
			self.cache_status =
				"Waiting to clear cached history; cached history temporarily disabled";
		}
		self.retry_history_clears();
	}
	fn retry_history_clears(&mut self) {
		let Some(cache) = &self.cache else {
			return;
		};
		for _ in 0..16 {
			let Some(account) = self.cache_clears.next() else {
				break;
			};
			if !cache.queue(
				self.state.generation,
				account,
				cache::Operation::ClearHistory,
			) {
				break;
			}
			self.cache_clears.queued(account);
			self.cache_pending += 1;
		}
	}
	fn delete_cached_messages(&mut self, event: &Event) {
		if self.state.demo || self.fixture_only {
			return;
		}
		let Some(account) = self.state.user.as_ref().map(|user| user.id) else {
			return;
		};
		let (channel, ids) = match event {
			Event::Delete { channel, id } => (*channel, vec![*id]),
			Event::DeleteBulk { channel, ids } if !ids.is_empty() && ids.len() <= 100 => {
				(*channel, ids.clone())
			}
			Event::DeleteBulk { ids, .. } if ids.len() > 100 => {
				self.request_history_clear(account);
				return;
			}
			_ => return,
		};
		self.delete_cached_ids(channel, ids);
	}
	fn delete_cached_ids(&mut self, channel: model::Id, ids: Vec<model::Id>) {
		if self.state.demo || self.fixture_only || ids.is_empty() {
			return;
		}
		let Some(account) = self.state.user.as_ref().map(|user| user.id) else {
			return;
		};
		let Some(cache) = &self.cache else {
			return;
		};
		if cache.delete_messages(self.state.generation, account, channel, ids) {
			self.cache_pending += 1;
		} else {
			self.request_history_clear(account);
		}
	}
	/// Dispatches one queued command to the demo or live transport.
	fn command(&mut self, command: Command) {
		// The offline preview has no one to tell; SilentTyping also suppresses typing broadcasts.
		if matches!(command, Command::Typing { .. })
			&& (self.state.demo
				|| self.fixture_only
				|| self
					.messaging
					.power_modules()
					.is_enabled(model::PowerModuleId::SilentTyping))
		{
			return;
		}
		if !self.state.gateway_connected
			&& self.state.auth == AuthState::Authenticated
			&& matches!(command, Command::Send { .. })
			&& let Some(connection) = &self.connection
		{
			connection.recover_send();
		}
		if !self.state.demo
			&& (matches!(
				&command,
				Command::Interaction(client_core::interactions::Request {
					data: client_core::interactions::Data::Modal { components, .. },
					..
				}) if interaction_uploads::has_files(components)
			) || matches!(
				&command,
				Command::Interaction(client_core::interactions::Request {
					data: client_core::interactions::Data::ApplicationCommand { invocation },
					..
				}) if invocation.has_attachments()
			)) {
			self.interaction_upload(command);
			return;
		}
		if let Command::ServerAdmin {
			guild,
			request,
			action,
		} = &command
			&& !self
				.state
				.server_admin_command_allowed(*guild, *request, action)
		{
			self.state.command_rejected(command);
			return;
		}
		if let Command::Onboarding { guild, request, .. } = &command
			&& !self.state.onboarding_command_allowed(*guild, *request)
		{
			self.state.command_rejected(command);
			return;
		}
		if let Command::ServerSettings {
			guild,
			request,
			edit,
		} = &command
			&& !self
				.state
				.server_settings_command_allowed(*guild, *request, edit)
		{
			self.state.command_rejected(command);
			return;
		}
		if let Command::Send { channel, nonce, .. } = &command
			&& self
				.state
				.pending
				.iter()
				.any(|p| p.nonce == *nonce && !p.attachments.is_empty())
		{
			let (channel, nonce) = (*channel, nonce.clone());
			let available = attachment_send_allowed(&self.state, channel)
				&& !self.fixture_only
				&& self.connection.is_some();
			if available
				&& let Some(mut source) = self.uploads.take_source(self.state.generation, channel)
			{
				if self
					.messaging
					.power_modules()
					.is_enabled(model::PowerModuleId::AnonymiseFileNames)
				{
					uploads::anonymise_sources(&mut source);
				}
				let (progress, receive) =
					tokio::sync::watch::channel(discord_api::upload::Status::Preparing);
				let (cancel, _) = tokio::sync::watch::channel(false);
				if self.uploads.begin_upload(receive, cancel.clone()).is_ok() {
					self.uploads.sends(&nonce);
					let request = uploads::UploadRequest {
						command,
						source,
						progress,
						cancel,
					};
					self.messaging.attachment = None;
					if let Err(error) = self.connection.as_ref().unwrap().uploads.try_send(request)
					{
						let request = error.into_inner();
						request
							.progress
							.send_replace(discord_api::upload::Status::Failed(
								"Upload queue full; reselect the file",
							));
						self.state.command_rejected(request.command);
					}
					return;
				}
			}
			// Nothing left the client: keep the caption, reply and staged files for a retry.
			let failure = "File not sent; check the connection and attachment, then send again";
			if self.state.return_unsent(command, failure) {
				self.messaging.draft_changes.push(channel);
			}
			self.messaging
				.toasts
				.push(ui::design::Level::Error, failure);
			return;
		}
		// A forum post with files takes the same staged-upload path as a message.
		if let Command::CreatePost {
			parent,
			attachments,
			request,
			..
		} = &command
			&& !attachments.is_empty()
		{
			let (parent, request) = (*parent, *request);
			let available = !self.state.demo
				&& self.state.can_attach_post(parent)
				&& !self.fixture_only
				&& self.state.auth == AuthState::Authenticated
				&& self.state.gateway_connected
				&& self.state.selected == Some(parent)
				&& self.connection.is_some();
			if available
				&& let Some(mut source) = self.uploads.take_source(self.state.generation, parent)
			{
				if self
					.messaging
					.power_modules()
					.is_enabled(model::PowerModuleId::AnonymiseFileNames)
				{
					uploads::anonymise_sources(&mut source);
				}
				let (progress, receive) =
					tokio::sync::watch::channel(discord_api::upload::Status::Preparing);
				let (cancel, _) = tokio::sync::watch::channel(false);
				if self.uploads.begin_upload(receive, cancel.clone()).is_ok() {
					let request = uploads::UploadRequest {
						command,
						source,
						progress,
						cancel,
					};
					self.messaging.attachment = None;
					if let Err(error) = self.connection.as_ref().unwrap().uploads.try_send(request)
					{
						let request = error.into_inner();
						request
							.progress
							.send_replace(discord_api::upload::Status::Failed(
								"Upload queue full; reselect the file",
							));
						self.state.command_rejected(request.command);
					}
					return;
				}
			}
			self.state.apply_post(
				parent,
				request,
				Err(Failure::ProtocolAt(
					"Post not created; reconnect and reselect the attachment",
				)),
			);
			return;
		}
		if let Command::History {
			channel,
			before: None,
			after: None,
			..
		} = &command
			&& !self.fixture_only
			&& self.state.selected == Some(*channel)
			&& self.state.can_call(*channel)
			&& self
				.state
				.channels
				.iter()
				.any(|c| c.id == *channel && c.guild.is_none())
		{
			self.command(Command::Voice(client_core::voice::Command::Sync {
				channel: *channel,
			}));
		}
		if let Command::Voice(control) = &command {
			if self.state.demo || self.fixture_only {
				self.state.status = "Voice calls are unavailable in the offline preview";
				return;
			}
			if let client_core::voice::Command::Join {
				channel,
				request,
				ring,
				..
			} = control
			{
				let result = self.voice.begin(&self.state, *ring);
				if let Err(message) = result {
					self.state.apply_voice(client_core::voice::Event::Failed {
						channel: *channel,
						request: *request,
						message,
					});
					return;
				}
			}
			if matches!(
				control,
				client_core::voice::Command::SetCamera { enabled: false, .. }
			) {
				self.voice.stop_camera();
				self.messaging.voice_camera_preview = None;
			}
			if matches!(control, client_core::voice::Command::Leave { .. }) {
				self.voice.hang_up(&self.state);
				self.messaging.camera_test_requested = false;
				self.messaging.camera_test_texture = None;
			}
		}
		if matches!(
			command,
			Command::History {
				before: None,
				after: None,
				..
			}
		) {
			self.load_cached_history();
		}
		#[cfg(feature = "demo")]
		if self.state.demo {
			if self.demo_loading && demo_fetch(&command) {
				return;
			}
			let event = match command {
				// Offline typing has no transport or synthetic state change.
				Command::Typing { .. } => return,
				// Offline previews confirm locally; nothing reaches the service.
				Command::BadgeSettings { request, settings } => Event::BadgeSettings {
					request,
					result: Ok(settings),
				},
				Command::ApplicationCommands {
					channel,
					guild,
					request,
				} => Event::ApplicationCommands {
					channel,
					request,
					result: Ok(demo::slash::catalog(guild)),
				},
				Command::ApplicationCommandAutocomplete(request) => {
					let choices = demo::slash::autocomplete(&request);
					Event::ApplicationCommandAutocomplete {
						nonce: request.nonce,
						choices,
					}
				}
				Command::InvokeContextCommand(request) => {
					demo::slash::respond_context(&mut self.state, *request);
					return;
				}
				Command::Interaction(request) => {
					if matches!(
						&request.data,
						client_core::interactions::Data::ApplicationCommand { .. }
					) {
						demo::slash::respond(&mut self.state, request);
						return;
					}
					if std::env::args().any(|arg| arg == "--demo-components") {
						self.state.apply(Envelope {
							generation: self.state.generation,
							event: demo::components::respond(request),
						});
						return;
					}
					Event::Interaction(client_core::interactions::Event::Submitted {
						nonce: request.nonce,
						result: Err(Failure::ProtocolAt(
							"Offline preview does not contact applications",
						)),
					})
				}
				Command::MemberSearch(request) => {
					let query = request.query.to_lowercase();
					let rows = demo_members(
						&self.state,
						Some(request.guild),
						request.channel,
						request.nonce,
					)
					.slots
					.into_iter()
					.flatten()
					.filter_map(|slot| match slot {
						model::MemberSlot::Person(member) => Some(member),
						_ => None,
					})
					.filter(|member| {
						member.user.name.to_lowercase().contains(&query)
							|| member
								.nick
								.as_ref()
								.is_some_and(|name| name.to_lowercase().contains(&query))
							|| member.user.id.to_string() == query
					})
					.collect();
					Event::MemberSearch {
						request,
						result: Ok(rows),
					}
				}

				// Demo preference changes are applied synchronously by client-core.
				Command::MessagingPermissions { .. } => return,
				Command::ChannelAction {
					guild,
					channel,
					request,
					action,
				} => demo::channel::execute(
					&self.state,
					guild,
					channel,
					request,
					action,
					&mut self.synthetic_id,
				),
				Command::ChannelInvites {
					guild,
					channel,
					request,
					action,
				} => demo::channel::execute_invites(&self.state, guild, channel, request, action),
				Command::ServerAdmin {
					guild,
					request,
					action,
				} => demo::server_settings::execute_admin(&self.state, guild, request, *action),
				Command::ServerExtras {
					guild,
					request,
					action,
				} => demo::server_settings::execute_extras(
					&self.state,
					guild,
					request,
					*action,
					&mut self.synthetic_id,
				),
				Command::StageEvents { request, .. } => Event::StageEvents {
					request,
					result: Err(Failure::ProtocolAt("Unavailable in offline demo mode")),
				},
				Command::ServerSettings {
					guild,
					request,
					edit,
				} => demo::server_settings::execute(&self.state, guild, request, edit),
				Command::Onboarding {
					guild,
					request,
					action,
				} => demo::onboarding::execute(guild, request, action),
				Command::GuildFolders(settings) => Event::GuildFolders(Ok(settings
					.map(|(_, settings)| settings)
					.unwrap_or_default())),
				Command::SendServerInvite {
					guild,
					user,
					code,
					nonce,
					request,
				} => {
					let result = demo::dm::channel(&self.state, user).and_then(|channel| {
						let author = self.state.user.clone().ok_or(Failure::Protocol)?;
						self.synthetic_id += 1;
						let mut message = test_support::message(self.synthetic_id, channel.id);
						message.author = author;
						message.content = format!("https://discord.gg/{code}");
						message.nonce = Some(nonce);
						Ok(Box::new((channel, message)))
					});
					Event::ServerAction(client_core::server_actions::Event::InviteSent {
						guild,
						user,
						request,
						result,
					})
				}
				Command::ServerAction { action, request } => {
					demo::server_settings::execute_action(&mut self.state, action, request)
				}
				// Synthetic settings writes are confirmed as sent.
				Command::ChannelList { request, write, .. } => {
					Event::ChannelList(client_core::channel_list::Event::Written {
						guild: write.guild,
						request,
						result: Ok(write),
					})
				}
				Command::UserAction {
					action: client_core::user_actions::Action::OpenDm(user),
					request,
					..
				} => Event::UserAction(client_core::user_actions::Event::DmOpened {
					user,
					request,
					result: demo::dm::channel(&self.state, user).map(Box::new),
				}),
				Command::UserAction {
					action: client_core::user_actions::Action::CreateGroup { recipients },
					request,
					..
				} => Event::UserAction(client_core::user_actions::Event::GroupCreated {
					result: demo::dm::group(&self.state, &recipients, request).map(Box::new),
					recipients,
					request,
				}),
				Command::UserAction {
					action: client_core::user_actions::Action::LoadNote(user),
					request,
					..
				} => Event::UserAction(client_core::user_actions::Event::NoteLoaded {
					user,
					request,
					result: Ok(self.state.user_note(user).unwrap_or("").to_owned()),
				}),
				Command::UserAction {
					action, request, ..
				} => Event::UserAction(client_core::user_actions::Event::Written {
					action,
					request,
					result: Ok(()),
				}),
				Command::GroupAction { action, request } => {
					use client_core::group_actions::{Action, Event as GroupEvent};
					use model::Patch;
					let channel = action.channel();
					match action {
						Action::CreateInvite { .. } => {
							Event::GroupAction(GroupEvent::InviteCreated {
								channel,
								request,
								result: Ok("https://discord.gg/demo-group".into()),
							})
						}
						Action::Leave(_)
						| Action::AddRecipient { .. }
						| Action::RemoveRecipient { .. } => Event::GroupAction(GroupEvent::Written {
							channel,
							request,
							result: Ok(None),
						}),
						Action::TransferOwner { owner, .. } => {
							Event::GroupAction(GroupEvent::Written {
								channel,
								request,
								result: Ok(Some(model::ChannelPatch {
									user_limit: Patch::Absent,
									slowmode: Patch::Absent,
									nsfw: Patch::Absent,
									id: channel,
									name: Patch::Absent,
									topic: Patch::Absent,
									owner_id: Patch::Value(owner),
									icon: Patch::Absent,
									last_message: Patch::Absent,
									parent_id: Patch::Absent,
									position: Patch::Absent,
									kind: Patch::Absent,
									message_count: Patch::Absent,
									tags: Patch::Absent,
								})),
							})
						}
						Action::Edit { name, icon, .. } => {
							Event::GroupAction(GroupEvent::Written {
								channel,
								request,
								result: Ok(Some(model::ChannelPatch {
									user_limit: Patch::Absent,
									slowmode: Patch::Absent,
									nsfw: Patch::Absent,
									id: channel,
									name: name.map_or(Patch::Absent, Patch::Value),
									topic: Patch::Absent,
									owner_id: Patch::Absent,
									icon: match icon {
										Patch::Absent => self
											.state
											.channel(channel)
											.and_then(|c| c.icon.clone())
											.map_or(Patch::Null, Patch::Value),
										Patch::Null => Patch::Null,
										Patch::Value(_) => {
											Patch::Value("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".into())
										}
									},
									last_message: Patch::Absent,
									parent_id: Patch::Absent,
									position: Patch::Absent,
									kind: Patch::Absent,
									message_count: Patch::Absent,
									tags: Patch::Absent,
								})),
							})
						}
					}
				}
				Command::InviteToServer {
					guild,
					user,
					request,
					..
				} => Event::ServerAction(client_core::server_actions::Event::InviteSent {
					guild,
					user,
					request,
					result: Err(client_core::auth::Failure::ProtocolAt(
						"Inviting users is unavailable in the offline demo",
					)),
				}),
				Command::Mentions(command) => {
					use client_core::mentions_inbox::{Command as M, Event as E};
					Event::Mentions(match command {
						M::Load { query, request } => E::Loaded {
							request,
							query,
							result: Ok(vec![]),
						},
						M::Dismiss { message, request } => E::Dismissed {
							message,
							request,
							result: Ok(()),
						},
					})
				}
				Command::Crosspost {
					channel,
					message,
					request,
				} => {
					let result = self
						.state
						.timeline
						.get(message)
						.cloned()
						.map(|mut msg| {
							msg.flags |= model::CROSSPOSTED;
							Box::new(msg)
						})
						.ok_or(client_core::auth::Failure::Protocol);
					Event::Crossposted {
						channel,
						message,
						request,
						result,
					}
				}
				Command::FollowChannel {
					source,
					target,
					request,
				} => Event::ChannelFollowed {
					source,
					target,
					request,
					result: Ok(()),
				},
				Command::MarkRead {
					channel,
					message,
					request,
					..
				} => Event::ReadState(client_core::read_state::Event::Result {
					channel,
					message,
					request,
					result: Ok(()),
				}),
				Command::MarkGuildRead { guild, request } => {
					Event::ReadState(client_core::read_state::Event::GuildAck {
						guild,
						request,
						result: Ok(()),
					})
				}
				Command::MarkAllRead { request, channels } => {
					Event::ReadState(client_core::read_state::Event::AllAck {
						request,
						acked: channels.len(),
						result: Ok(()),
					})
				}
				Command::Polls(request) => {
					demo::polls::respond(&self.state, request, &mut self.synthetic_id)
				}
				Command::Reactions(command) => {
					use client_core::reactions::{Command as R, Event as E};
					Event::Reactions(match command {
						R::Read {
							channel,
							message,
							request,
						} => E::Read {
							channel,
							message,
							request,
							result: Ok(vec![]),
						},
						R::Set {
							channel,
							message,
							emoji,
							add,
							burst: _,
							request,
						} => {
							let mut reactions = self
								.state
								.timeline
								.get(message)
								.and_then(|m| m.reactions.clone())
								.unwrap_or_default();
							if let Some(r) = reactions.iter_mut().find(|r| r.emoji.same(&emoji)) {
								if r.me != add {
									r.count = if add {
										r.count + 1
									} else {
										r.count.saturating_sub(1)
									};
									r.me = add;
								}
							} else if add {
								reactions.push(model::Reaction {
									emoji,
									count: 1,
									me: true,
									me_burst: false,
								});
							}
							reactions.retain(|r| r.count > 0);
							self.state.reactions.reset();
							let _ = self.state.timeline.set_reactions(message, Some(reactions));
							// The fixture has no service readback; it updates synthetic RAM only.
							E::Written {
								channel,
								message,
								request,
								result: Ok(()),
							}
						}
						R::Users {
							channel,
							message,
							emoji,
							request,
							..
						} => {
							let users = self
								.state
								.timeline
								.get(message)
								.map(|message| vec![message.author.clone()])
								.unwrap_or_default();
							E::Users {
								channel,
								message,
								emoji,
								request,
								result: Ok(users),
							}
						}
						R::RemoveAll {
							channel,
							message,
							request,
						} => {
							self.state.reactions.reset();
							let _ = self.state.timeline.set_reactions(message, Some(vec![]));
							E::Written {
								channel,
								message,
								request,
								result: Ok(()),
							}
						}
						R::RemoveEmoji {
							channel,
							message,
							emoji,
							request,
						} => {
							let mut reactions = self
								.state
								.timeline
								.get(message)
								.and_then(|m| m.reactions.clone())
								.unwrap_or_default();
							reactions.retain(|r| !r.emoji.same(&emoji));
							self.state.reactions.reset();
							let _ = self.state.timeline.set_reactions(message, Some(reactions));
							E::Written {
								channel,
								message,
								request,
								result: Ok(()),
							}
						}
						R::RemoveUser {
							channel,
							message,
							emoji,
							request,
							..
						} => {
							let mut reactions = self
								.state
								.timeline
								.get(message)
								.and_then(|m| m.reactions.clone())
								.unwrap_or_default();
							if let Some(r) = reactions.iter_mut().find(|r| r.emoji.same(&emoji)) {
								r.count = r.count.saturating_sub(1);
							}
							reactions.retain(|r| r.count > 0);
							self.state.reactions.reset();
							let _ = self.state.timeline.set_reactions(message, Some(reactions));
							E::Written {
								channel,
								message,
								request,
								result: Ok(()),
							}
						}
					})
				}
				// The offline fixture has nothing to preload.
				Command::Voice(_)
				| Command::CancelProfile
				| Command::CancelSearch
				| Command::Prefetch(_) => return,
				Command::ThreadStarter {
					thread,
					parent,
					request,
				} => {
					// The fixture thread hangs off a synthetic parent message with its own id.
					let mut message = test_support::message(thread.0, parent);
					message.content =
						"This synthetic message started the thread; replies continue below.".into();
					Event::ThreadStarter {
						thread,
						request,
						result: Ok(message),
					}
				}
				Command::ThreadPreview {
					thread, request, ..
				} => {
					// The fixture card shows one synthetic latest reply; its channel is the
					// state's when the demo loaded the thread.
					let channel = self.state.channel(thread).cloned();
					let mut message = test_support::message(thread.0 + 3, thread);
					message.content = "The latest synthetic reply in this thread.".into();
					Event::ThreadPreview {
						thread,
						request,
						result: Ok(Box::new(client_core::thread_previews::Loaded {
							channel,
							last: Some(message),
						})),
					}
				}
				Command::CreatePost {
					parent,
					guild,
					title,
					tags,
					request,
					..
				} => {
					self.synthetic_id += 1;
					Event::PostCreated {
						parent,
						request,
						result: Ok(model::Channel {
							user_limit: None,
							slowmode: 0,
							topic: None,
							owner_id: None,
							nsfw: false,
							id: model::Id(self.synthetic_id),
							guild: Some(guild),
							parent_id: Some(parent),
							position: 0,
							name: title,
							icon: None,
							kind: 11,
							recipients: vec![],
							last_message: None,
							member_list_id: None,
							tags: (!tags.is_empty()).then(|| {
								Box::new(model::forum::Tags {
									applied: tags,
									..Default::default()
								})
							}),
							message_count: Some(0),
						}),
					}
				}
				Command::Archives {
					parent,
					guild,
					kind,
					before,
					request,
				} => {
					use model::archives::{Cursor, Kind, Page};
					let offset = parent.0.saturating_mul(10_000).saturating_add(match kind {
						Kind::Public => 0,
						Kind::Private => 1_000,
						Kind::JoinedPrivate => 2_000,
					});
					let ids = (if before.is_none() {
						[900, 850, 800]
					} else {
						[700, 650, 600]
					})
					.map(|id| offset.saturating_add(id));
					let public_kind = if self
						.state
						.channels
						.iter()
						.any(|c| c.id == parent && c.kind == 5)
					{
						10
					} else {
						11
					};
					let threads = ids
						.into_iter()
						.map(|id| model::Channel {
							user_limit: None,
							slowmode: 0,
							topic: None,
							owner_id: None,
							nsfw: false,
							id: model::Id(id),
							guild: Some(guild),
							parent_id: Some(parent),
							position: 0,
							name: format!("Synthetic archived thread {id}"),
							icon: None,
							kind: if kind == Kind::Public {
								public_kind
							} else {
								12
							},
							recipients: vec![],
							last_message: None,
							member_list_id: None,
							tags: None,
							message_count: None,
						})
						.collect();
					Event::Archives {
						parent,
						request,
						result: Ok(Page {
							threads,
							next: before.is_none().then_some(if kind == Kind::JoinedPrivate {
								Cursor::Id(model::Id(ids[2]))
							} else {
								Cursor::Time(1_788_998_400_000_000_000)
							}),
						}),
					}
				}
				Command::Pins {
					channel,
					before,
					request,
				} => {
					// Explicit synthetic pins, independent of message creation order.
					let hits = if before.is_none() {
						[480, 499, 470]
					} else {
						[420, 455, 430]
					}
					.into_iter()
					.map(|id| {
						let message = test_support::message(id, channel);
						model::SearchHit {
							id: message.id,
							channel,
							excerpt: format!(
								"Synthetic pinned message: {}",
								message.content.chars().take(200).collect::<String>()
							),
							author: message.author,
							mentions: message.mentions,
							attachments: message.attachments,
							embeds: message.embeds,
						}
					})
					.collect();
					Event::Search {
						channel,
						request,
						result: Ok(client_core::search::Outcome::Pins(model::SearchPage {
							hits,
							total: 0,
							partial: before.is_none(),
							pin_cursor: before.is_none().then_some(1_788_998_400_000_000_000),
						})),
					}
				}
				Command::Search {
					channel,
					query,
					before,
					offset,
					oldest,
					request,
					..
				} => {
					let mut hits = Vec::new();
					let mut total = 0;
					let (content, filters) = match model::search_terms(&query) {
						Ok(terms) => terms,
						Err(_) => return,
					};
					// Fixture IDs repeat per channel, so an offline search reads one channel.
					let source = filters
						.iter()
						.find_map(|(key, value)| (*key == "channel_id").then(|| value.parse().ok()))
						.flatten()
						.map_or(channel, model::Id);
					for id in (1..=500)
						.rev()
						// The cursor continues older newest first, newer oldest first.
						.filter(|id| {
							before.is_none_or(|b| if oldest { *id > b.0 } else { *id < b.0 })
						}) {
						let message = test_support::message(id, source);
						if message
							.content
							.to_lowercase()
							.contains(&content.to_lowercase())
							&& filters.iter().all(|(group, _)| {
								filters.iter().filter(|(key, _)| key == group).any(
									|(key, value)| match *key {
										"author_id" => message.author.id.to_string() == *value,
										"channel_id" => source.to_string() == *value,
										"mentions" => message
											.mentions
											.iter()
											.any(|user| user.id.to_string() == *value),
										"min_id" => {
											value.parse::<u64>().is_ok_and(|min| message.id.0 > min)
										}
										"max_id" => {
											value.parse::<u64>().is_ok_and(|max| message.id.0 < max)
										}
										"pinned" => {
											self.state.is_pinned(source, message.id)
												== (value == "true")
										}
										"author_type" => match value.as_str() {
											"webhook" => message.author.webhook,
											"user" => !message.author.webhook,
											_ => false, // The offline fixture contains no bot authors.
										},
										"has" => match value.as_str() {
											"link" => {
												message.content.contains("https://")
													|| message.content.contains("http://")
											}
											"embed" => !message.embeds.is_empty(),
											"file" => !message.attachments.is_empty(),
											"image" => message.attachments.iter().any(|a| {
												a.content_type
													.as_deref()
													.is_some_and(|mime| mime.starts_with("image/"))
											}),
											"video" => {
												message.attachments.iter().any(|a| a.is_video())
											}
											"sound" => {
												message.attachments.iter().any(|a| a.is_audio())
											}
											_ => false,
										},
										_ => false,
									},
								)
							}) {
							total += 1;
							// The fixture is small: keep every match, then page in the chosen order.
							{
								hits.push(model::SearchHit {
									id: message.id,
									channel: source,
									author: message.author,
									mentions: message.mentions,
									excerpt: message.content.clone(),
									attachments: message.attachments,
									embeds: message.embeds,
								});
							}
						}
					}
					hits.sort_unstable_by_key(|hit| std::cmp::Reverse(hit.id));
					if oldest {
						hits.reverse();
					}
					let hits = hits
						.into_iter()
						.skip(offset as usize)
						.take(model::SEARCH_PAGE_SIZE)
						.collect();
					Event::Search {
						channel,
						request,
						result: Ok(client_core::search::Outcome::Page(model::SearchPage {
							hits,
							total,
							partial: false,
							pin_cursor: None,
						})),
					}
				}
				Command::Gifs { query, request } => Event::Gifs {
					request,
					result: Ok(test_support::gif_page(query.as_deref())),
				},
				Command::CancelGifs => return,
				Command::GifFavorites { request, .. } => Event::GifFavorites {
					request,
					result: Ok(self.state.gifs.favorites.clone()),
					frequent_emoji: self.state.emoji_frecency.ranking.clone(),
				},
				Command::EmojiFrecency { request, .. } => Event::EmojiFrecency {
					request,
					result: Ok(self.state.emoji_frecency.ranking.clone()),
				},
				Command::CreateGuild { sequence, .. } => Event::GuildCreated {
					sequence,
					result: Err(Failure::ProtocolAt("Server creation unavailable offline")),
				},
				Command::JoinInvite { request, .. } => Event::JoinInvite {
					request,
					result: Err(Failure::ProtocolAt("Server joining unavailable offline")),
				},
				Command::Invite { code } => Event::Invite {
					code,
					result: Err(Failure::Protocol),
				},
				Command::Profile {
					user,
					guild,
					request,
					..
				} => Event::Profile {
					user,
					guild,
					request,
					result: Err(Failure::Protocol),
				},
				Command::StreamPreview {
					guild,
					channel,
					user,
					request,
				} => Event::StreamPreview {
					guild,
					channel,
					user,
					request,
					result: Ok(format!(
						"https://cdn.discordapp.com/streams/guild:{guild}:{channel}:{user}/0123456789abcdef.png"
					)),
				},
				Command::EditProfile {
					user,
					request,
					changes,
				} => {
					let result = self
						.state
						.user
						.as_ref()
						.filter(|own| own.id == user)
						.map(|own| {
							let mut profile = self
								.state
								.own_profile
								.data
								.clone()
								.unwrap_or_else(|| ui::synthetic_own_profile(own));
							if let Some(changes) = changes {
								if !changes.valid() {
									return Err(Failure::Capacity);
								}
								if let Some(name) = changes.global_name {
									profile.user.name =
										name.clone().unwrap_or_else(|| profile.username.clone());
									profile.global_name = name;
								}
								if let Some(bio) = changes.bio {
									profile.bio = bio;
								}
								if let Some(pronouns) = changes.pronouns {
									profile.pronouns = pronouns;
								}
								if let Some(color) = changes.accent_color {
									profile.accent_color = color;
								}
								if let Some(avatar) = changes.avatar {
									// Synthetic hash: the fixture never uploads or fetches images.
									profile.user.avatar = avatar
										.map(|_| "0123456789abcdef0123456789abcdef".to_owned());
								}
								if let Some(banner) = changes.banner {
									profile.banner = banner
										.map(|_| "fedcba9876543210fedcba9876543210".to_owned());
								}
								if let Some(theme_colors) = changes.theme_colors {
									profile.theme_colors = theme_colors;
								}
							}
							Ok(Box::new(profile))
						})
						.unwrap_or(Err(Failure::Protocol));
					Event::ProfileEdited {
						user,
						request,
						result,
					}
				}
				Command::UserSettings {
					user,
					request,
					action,
				} => {
					use model::user_settings::{
						Action, AuthSession, AuthorizedApp, Outcome, UserConnection,
					};
					let result = match *action {
						Action::LoadConnections => Ok(Outcome::Connections(vec![
							UserConnection {
								id: "demo_spotify".into(),
								kind: "spotify".into(),
								name: "Demo Listener".into(),
								verified: true,
								visibility: 1,
								show_activity: true,
								friend_sync: false,
								metadata_visibility: 1,
							},
							UserConnection {
								id: "demo_github".into(),
								kind: "github".into(),
								name: "mashcord-demo".into(),
								verified: true,
								visibility: 1,
								show_activity: false,
								friend_sync: false,
								metadata_visibility: 1,
							},
						])),
						Action::UpdateConnection { kind, id, edit } => {
							let mut updated = self
								.state
								.user_settings
								.connections
								.items
								.as_ref()
								.and_then(|items| {
									items.iter().find(|c| c.kind == kind && c.id == id).cloned()
								})
								.unwrap_or(UserConnection {
									id,
									kind,
									name: "Demo Connection".into(),
									verified: true,
									visibility: 1,
									show_activity: true,
									friend_sync: false,
									metadata_visibility: 1,
								});
							if let Some(v) = edit.visibility {
								updated.visibility = v;
							}
							if let Some(v) = edit.show_activity {
								updated.show_activity = v;
							}
							if let Some(v) = edit.friend_sync {
								updated.friend_sync = v;
							}
							if let Some(v) = edit.metadata_visibility {
								updated.metadata_visibility = v;
							}
							Ok(Outcome::ConnectionUpdated(updated))
						}
						Action::DeleteConnection { kind, id } => {
							Ok(Outcome::ConnectionDeleted { kind, id })
						}
						Action::LoadAuthorizedApps => {
							Ok(Outcome::AuthorizedApps(vec![AuthorizedApp {
								id: model::Id(900_001),
								application_id: model::Id(900_002),
								name: "MashCord Demo Companion".into(),
								icon: None,
								description: "Offline demo OAuth2 application entry.".into(),
								scopes: vec!["identify".into(), "guilds".into()],
							}]))
						}
						Action::DeauthorizeApp { id } => Ok(Outcome::AppDeauthorized { id }),
						Action::LoadSessions => Ok(Outcome::Sessions(vec![
							AuthSession {
								id_hash: "demo_current_session".into(),
								os: std::env::consts::OS.into(),
								platform: "MashCord Desktop".into(),
								location: "Offline Preview".into(),
								approx_last_used_time: "2026-03-01T12:00:00Z".into(),
								current: true,
							},
							AuthSession {
								id_hash: "demo_mobile_session".into(),
								os: "Android".into(),
								platform: "MashCord Mobile".into(),
								location: "Offline Preview".into(),
								approx_last_used_time: "2026-02-28T18:30:00Z".into(),
								current: false,
							},
						])),
						Action::LogoutSessions { session_id_hashes } => {
							Ok(Outcome::SessionsLoggedOut { session_id_hashes })
						}
						Action::UpdateClan(edit) => self
							.state
							.user
							.clone()
							.filter(|own| own.id == user)
							.map(|mut own| {
								own.primary_guild = if edit.identity_enabled {
									edit.identity_guild_id.map(|guild| {
										Box::new(model::ClanTag {
											guild,
											tag: "DEMO".into(),
											badge: None,
										})
									})
								} else {
									None
								};
								Outcome::ClanUpdated(Box::new(own))
							})
							.ok_or(Failure::Protocol),
						Action::LoadGuildProfile { guild } => self
							.state
							.user
							.as_ref()
							.filter(|own| own.id == user)
							.map(|own| {
								let profile = self
									.state
									.user_settings
									.guild_profile
									.data
									.clone()
									.filter(|p| p.guild.as_ref().is_some_and(|g| g.guild == guild))
									.unwrap_or_else(|| ui::synthetic_own_guild_profile(own, guild));
								Outcome::GuildProfile(Box::new(profile))
							})
							.ok_or(Failure::Protocol),
						Action::UpdateGuildProfile { guild, changes } => self
							.state
							.user
							.as_ref()
							.filter(|own| own.id == user)
							.map(|own| {
								if !changes.valid() {
									return Err(Failure::Capacity);
								}
								let mut profile = self
									.state
									.user_settings
									.guild_profile
									.data
									.clone()
									.filter(|p| p.guild.as_ref().is_some_and(|g| g.guild == guild))
									.unwrap_or_else(|| ui::synthetic_own_guild_profile(own, guild));
								if let Some(gp) = profile.guild.as_mut() {
									if let Some(nick) = changes.nick {
										gp.nick = nick;
									}
									if let Some(bio) = changes.bio {
										gp.bio = bio;
									}
									if let Some(pronouns) = changes.pronouns {
										gp.pronouns = pronouns;
									}
									if let Some(avatar) = changes.avatar {
										gp.avatar = avatar
											.map(|_| "0123456789abcdef0123456789abcdef".to_owned());
									}
									if let Some(banner) = changes.banner {
										gp.banner = banner
											.map(|_| "fedcba9876543210fedcba9876543210".to_owned());
									}
									if let Some(theme_colors) = changes.theme_colors {
										gp.theme_colors = theme_colors;
									}
								}
								Ok(Outcome::GuildProfile(Box::new(profile)))
							})
							.unwrap_or(Err(Failure::Protocol)),
						Action::SetLocale { locale } => Ok(Outcome::LocaleUpdated(locale)),
					};
					Event::UserSettings { request, result }
				}
				Command::Members {
					guild,
					channel,
					request,
					..
				} => {
					let Some(channel) = channel else {
						return;
					};
					Event::Members(demo_members(&self.state, guild, channel, request))
				}
				Command::ForumPosts { .. }
				| Command::ForumSearch { .. }
				| Command::ForumSummaries { .. } => return,
				Command::History {
					channel,
					request,
					before,
					after,
				} => {
					if std::env::args().any(|arg| arg == "--demo-message-links") {
						test_support::load_message_link_page(
							&mut self.state,
							channel,
							request,
							before,
							after,
						);
					} else {
						test_support::load_page_with_cursors(&mut self.state, before, after);
					}
					return;
				}
				Command::StickerPacks => Event::StickerPacks(Ok(self.state.stickers.packs.clone())),
				Command::Sticker(id) => Event::Sticker {
					id,
					result: self
						.state
						.guilds
						.iter()
						.filter_map(|g| g.stickers.as_ref())
						.flatten()
						.chain(
							self.state
								.stickers
								.packs
								.iter()
								.flat_map(|p| p.stickers.iter()),
						)
						.find(|s| s.id == id)
						.cloned()
						.ok_or(Failure::Protocol),
				},
				// The offline fixture never issues challenges, so it never resumes one.
				Command::VerifiedSend { nonce, .. } | Command::VerifiedUpload { nonce, .. } => {
					Event::SendResult {
						nonce,
						result: Err(Failure::Protocol),
					}
				}
				Command::Forward {
					message,
					channel,
					nonce,
					..
				} => {
					self.synthetic_id += 1;
					let result = self
						.state
						.timeline
						.get(message)
						.cloned()
						.ok_or(Failure::Protocol)
						.map(|mut m| {
							m.id = model::Id(self.synthetic_id);
							m.channel = channel;
							m.author = self.state.user.clone().unwrap();
							m.author_nick = None;
							m.author_roles.clear();
							m.nonce = Some(nonce.clone());
							m.reply_to = None;
							m.reply_deleted = false;
							m.kind = 0;
							m.forwarded = true;
							m.reactions = None;
							m
						});
					Event::SendResult { nonce, result }
				}
				Command::Send {
					sticker,
					channel,
					content,
					nonce,
					reply,
					tts: _,
				} => {
					self.synthetic_id += 1;
					let mut message = test_support::message(self.synthetic_id, channel);
					message.author = self.state.user.clone().unwrap();
					message.content = content;
					message.sticker_items = sticker
						.and_then(|id| {
							self.state
								.pending
								.iter()
								.find_map(|p| p.sticker.as_ref().filter(|s| s.id == id).cloned())
						})
						.into_iter()
						.collect();
					message.nonce = Some(nonce.clone());
					message.reply_to = reply.map(client_core::Reply::target);
					Event::SendResult {
						nonce,
						result: Ok(message),
					}
				}
				Command::Edit {
					request,
					channel,
					message,
					content,
				} => {
					let result = self
						.state
						.timeline
						.get(message)
						.cloned()
						.ok_or(Failure::Protocol)
						.map(|mut updated| {
							updated.content = content;
							updated.edited = true;
							updated.edited_at =
								Some(updated.edited_at.unwrap_or(0).saturating_add(1));
							updated
						});
					Event::Edited {
						request,
						channel,
						message,
						result,
					}
				}
				Command::Delete { channel, message } => Event::Delete {
					channel,
					id: message,
				},
				Command::Pin {
					request,
					channel,
					message,
					pinned,
				} => Event::Pinned {
					request,
					channel,
					message,
					pinned,
					result: Ok(()),
				},
				Command::SuppressEmbeds {
					channel,
					message,
					suppress,
				} => Event::Patch(model::MessagePatch {
					id: message,
					channel,
					embeds_suppressed: model::Patch::Value(suppress),
					embeds: model::Patch::Absent,
					poll: model::Patch::Absent,
					sticker_items: model::Patch::Absent,
					flags: model::Patch::Absent,
					components: model::Patch::Absent,
					application_id: model::Patch::Absent,
					extra_content: Default::default(),
					reactions: model::Patch::Absent,
					content: model::Patch::Absent,
					mentions: model::Patch::Absent,
					edited: model::Patch::Absent,
					attachments: model::Patch::Absent,
				}),
			};
			self.state.apply(Envelope {
				generation: self.state.generation,
				event,
			});
			self.state.status = "Offline fixture · action affected synthetic RAM only";
			return;
		}
		if let Some(connection) = &self.connection {
			if let Err(error) = connection.commands.try_send(command) {
				self.state.command_rejected(error.into_inner());
			}
		} else {
			self.state.command_rejected(command);
		}
	}
}

impl Desktop {
	/// `--demo-loading`: client-core settles these offline without sending a command, so they
	/// are held open each frame like the fetches `demo_fetch` leaves unanswered.
	#[cfg(feature = "demo")]
	fn hold_demo_loading(&mut self) {
		let state = &mut self.state;
		// Full mode: the fixture seeds some profiles (your own, `--demo-profile`), yet every open
		// card waits, the docked DM card included. Partial keeps the seeded ones.
		let full = !self.demo_loading_partial;
		if let Some(view) = state
			.profile
			.as_mut()
			.filter(|view| full || view.data.is_none())
		{
			if full {
				view.data = None;
			}
			view.loading = true;
			view.error = None;
		}
		if let Some(forum) = state.selected.filter(|id| state.is_forum(*id)) {
			state.posts.parent = Some(forum);
			state.posts.loading = true;
		}
		// The installed-font scan is local, but its list shows the same loading state.
		if matches!(
			self.messaging.custom_font.request,
			Some(ui::fonts::Action::List)
		) {
			self.messaging.custom_font.request = None;
		}
		// Full mode withholds synthetic artwork: images stay on their loading placeholder too.
		if full {
			self.messaging.hold_demo_images();
		}
	}
	fn clear_avatars(&mut self, ctx: &egui::Context) {
		self.avatar_start_failed = false;
		if self.avatar_cleanup.is_some() && !self.fixture_only && !self.state.demo {
			self.avatar_clear_account = self.state.user.as_ref().map(|user| user.id);
		}
		// Logout may follow expiry, when the downloading worker was already stopped.
		if self.avatars.is_none()
			&& self.avatar_cleanup.is_none()
			&& !self.fixture_only
			&& !self.state.demo
			&& let Some(user) = &self.state.user
		{
			match avatars::AvatarWorker::start(
				&self.runtime,
				user.id,
				ctx.clone(),
				self.messaging.image_cache,
			) {
				Ok(worker) => self.avatars = Some(worker),
				Err(error) => {
					self.cache_error = true;
					self.cache_status = error;
				}
			}
		}
		if let Some(worker) = self.avatars.take() {
			self.avatar_cleanup = Some(worker.shutdown_and_clear());
		}
		self.messaging.clear_avatars();
	}
	fn poll_avatars(&mut self, ctx: &egui::Context) {
		if let Some(polled) = poll_oneshot(&mut self.avatar_cleanup)
			&& let Err(error) = polled.unwrap_or(Err(
				"Avatar cache cleanup failed; cached pictures may remain on disk",
			)) {
			self.cache_error = true;
			self.cache_status = error;
		}
		if self.avatar_cleanup.is_none()
			&& let Some(account) = self.avatar_clear_account.take()
		{
			match avatars::AvatarWorker::start(
				&self.runtime,
				account,
				ctx.clone(),
				self.messaging.image_cache,
			) {
				Ok(worker) => self.avatar_cleanup = Some(worker.shutdown_and_clear()),
				Err(error) => {
					self.cache_error = true;
					self.cache_status = error;
				}
			}
		}
		if !self.fixture_only
			&& !self.state.demo
			&& self.state.auth != AuthState::Authenticated
			&& !(self.token_refreshed
				&& self.state.auth == AuthState::Authenticating
				&& self.state.user.is_some())
		{
			if let Some(worker) = self.avatars.take() {
				self.avatar_cleanup = Some(worker.shutdown());
			}
			return;
		}
		if !self.avatar_start_failed
			&& self.avatars.is_none()
			&& self.avatar_cleanup.is_none()
			&& let Some(user) = &self.state.user
		{
			match if self.fixture_only || self.state.demo {
				avatars::AvatarWorker::start_bundled(&self.runtime, ctx.clone())
			} else {
				avatars::AvatarWorker::start(
					&self.runtime,
					user.id,
					ctx.clone(),
					self.messaging.image_cache,
				)
			} {
				Ok(worker) => {
					self.messaging.clear_avatars();
					self.avatars = Some(worker);
				}
				Err(error) => {
					self.avatar_start_failed = true;
					self.cache_error = true;
					self.cache_status = error;
				}
			}
		}
		if let Some(worker) = &mut self.avatars {
			worker.set_limits(self.messaging.image_cache);
			if let Some(partition) = self.messaging.clear_image_cache.take()
				&& !worker.clear_partition(partition)
			{
				// The worker's queue is full; keep the request for the next frame.
				self.messaging.clear_image_cache = Some(partition);
				ctx.request_repaint();
			}
			self.messaging.image_cache_usage = worker.usage();
			let mut processed = 0usize;
			for _ in 0..8 {
				let Some(result) = worker.poll() else {
					break;
				};
				processed += 1;
				if let Some(error) = result.error {
					self.cache_error = true;
					self.cache_status = error;
				}
				if result.stage == avatars::DecodeStage::Settled {
					self.messaging
						.accept_avatar(ctx, result.key.clone(), result.image);
					self.messaging
						.accept_gif_animation(result.key, result.frames);
				} else {
					self.messaging.accept_avatar(ctx, result.key, result.image);
				}
			}
			if processed == 8 {
				ctx.request_repaint();
			}
		}
	}
	fn poll_voice(&mut self, ctx: &egui::Context) {
		if let Some(command) =
			self.voice
				.poll(&self.runtime, &mut self.state, &mut self.messaging, ctx)
		{
			self.command(command);
		}
		// A heartbeat probe replaces a dead gateway socket in seconds, before the rejoin uses it.
		if std::mem::take(&mut self.voice.gateway_check)
			&& let Some(connection) = &self.connection
		{
			connection.reconnect();
		}
	}
	fn poll(&mut self, ctx: &egui::Context) {
		let mut cached = Vec::new();
		let mut cache_stopped = false;
		if let Some(cache) = &self.cache {
			for _ in 0..16 {
				match cache.receive.try_recv() {
					Ok(value) => cached.push(value),
					Err(std::sync::mpsc::TryRecvError::Disconnected) => {
						cache_stopped = true;
						break;
					}
					Err(std::sync::mpsc::TryRecvError::Empty) => break,
				}
			}
		}
		if cache_stopped {
			self.cache = None;
			self.cache_pending = 0;
			self.cache_clears = Default::default();
			self.cache_error = true;
			self.cache_status = "Local storage worker stopped; restart MashCord.";
			self.css_saving = false;
			self.snapshot_saving = false;
			self.roster_pending = false;
			self.messaging.draft_restore_pending = false;
			self.messaging.channel_preferences_save_pending = false;
			self.app_settings.state.saving = false;
			self.tray_setting.saving = false;
			self.game_activity.saving = false;
			if self.reading.needs_attention() {
				self.reading.queued(false);
			}
			if self.messaging.custom_font.busy && self.font_picker.is_none() {
				self.messaging.custom_font.busy = false;
				self.messaging.custom_font.status =
					"Local storage worker stopped. Restart MashCord to save fonts.";
			}
			if self.messaging.channel_preferences_reload
				|| self.messaging.channel_preferences_load_pending
			{
				self.messaging.channel_preferences_reload = false;
				self.messaging.channel_preferences_load_pending = false;
				self.messaging.channel_preferences_status = "Local storage worker stopped; restart MashCord to restore channel preferences.";
			}
		}
		for (generation, outcome, _reservation) in cached {
			self.cache_pending = self.cache_pending.saturating_sub(1);
			// Settings are global; account removal/write failures still matter after logout.
			let same_generation = generation == self.state.generation;
			match outcome {
				cache::Outcome::CustomFont(result) => self.accept_font(ctx, &result),
				cache::Outcome::CustomCss(result) => match result {
					Ok(settings) => {
						let file_name = settings.active_theme_file.clone();
						self.messaging.custom_css.restore(
							ctx,
							settings.enabled,
							settings.css,
							settings.active_theme_file,
						);
						if let Some(file_name) = file_name {
							self.messaging.custom_css.active_theme_file_changed = false;
							self.css_watcher.set_active_file(Some(file_name));
						}
					}
					Err(_) => {
						self.messaging.custom_css.status =
							"Could not load saved Custom CSS.".into();
					}
				},
				cache::Outcome::CustomCssSaved(result) => {
					self.css_saving = false;
					if result.is_err() {
						self.messaging.custom_css.status =
							"Could not save Custom CSS locally.".into();
					}
				}
				cache::Outcome::AppPreferencesSaved(result) => {
					self.app_settings.state.saving = false;
					self.app_settings.state.failed = result.is_err();
				}
				cache::Outcome::MinimizeToTray(result) => {
					self.tray_setting.restore(result);
					if !self.fixture_only {
						self.messaging.minimize_to_tray = self.tray_setting.enabled;
					}
				}
				cache::Outcome::MinimizeToTraySaved(result) => {
					self.tray_setting.saving = false;
					self.tray_setting.failed = result.is_err();
				}
				cache::Outcome::GameActivity(result) => {
					self.game_activity.restore(result);
					if !self.state.demo && !self.fixture_only {
						self.messaging.share_game_activity = self.game_activity.enabled;
					}
				}
				cache::Outcome::GameActivitySaved(result) => {
					self.game_activity.saving = false;
					self.game_activity.failed = result.is_err();
				}
				cache::Outcome::ReadingPreferences(result) => {
					if let Some(value) = self.reading.restore(result)
						&& !self.state.demo
						&& !self.fixture_only
					{
						self.messaging.apply_reading_preferences(ctx, value);
					}
				}
				cache::Outcome::ReadingPreferencesSaved(result) => self.reading.saved(result),
				cache::Outcome::PowerModules(result) => {
					if let Ok(config) = result
						&& !self.state.demo
						&& !self.fixture_only
						&& !self.power_modules_changed_locally
					{
						self.state
							.set_local_notification_config(local_notification_config(&config));
						self.messaging.set_power_modules(config);
					}
				}
				cache::Outcome::PowerModulesSaved(_result) => {}
				cache::Outcome::MessageLogs(result) => {
					if same_generation
						&& let Ok(entries) = result
						&& !self.state.demo
						&& !self.fixture_only
						&& self
							.messaging
							.power_modules()
							.is_enabled(model::PowerModuleId::MessageLogger)
						&& self
							.messaging
							.power_modules()
							.is_enabled(model::PowerModuleId::MessageLoggerPersist)
					{
						self.state.message_logger.hydrate_persisted(entries);
					}
				}
				cache::Outcome::Bookmarks(result) => {
					if same_generation
						&& let Ok(bookmarks) = result
						&& !self.state.demo
						&& !self.fixture_only
					{
						self.messaging.hydrate_bookmarks(bookmarks);
					}
				}
				cache::Outcome::WorkspaceSnapshotSaved(_result) => {
					self.snapshot_saving = false;
				}
				cache::Outcome::WorkspaceSnapshot {
					account,
					snapshot,
					last_channel_messages,
					last_channel_history_start,
				} => {
					if same_generation
						&& !self.state.demo
						&& !self.fixture_only
						&& self.state.user.is_none()
						&& (self.switching == Some(account)
							|| self.state.auth == AuthState::Authenticating)
						&& let Ok(Some(snapshot)) = snapshot
						&& self
							.state
							.hydrate_workspace_snapshot(to_core_snapshot(snapshot))
					{
						self.hydrated_from_snapshot = true;
						if let Some(cached_presence) = self.account_presences.get(&account).cloned()
						{
							self.messaging.adopt_account_presence(cached_presence);
						}
						if !last_channel_messages.is_empty()
							&& let Some(selected) = self.state.selected
							&& last_channel_messages
								.iter()
								.all(|message| message.channel == selected)
							&& self
								.state
								.timeline
								.seed_cache(last_channel_messages)
								.is_ok()
						{
							self.state.older_exhausted = last_channel_history_start;
							self.state.revision += 1;
							self.state.bump_timeline_revision();
						}
					}
				}
				cache::Outcome::Appearance(appearance, variant) => {
					if !self.state.demo && !self.appearance_changed {
						self.appearance = match appearance {
							local_store::Appearance::System => egui::ThemePreference::System,
							local_store::Appearance::Light => egui::ThemePreference::Light,
							local_store::Appearance::Dark => egui::ThemePreference::Dark,
						};
						ctx.set_theme(self.appearance);
					}
					if !self.state.demo && !self.variant_changed {
						// Unknown keys from a newer build fall back to the default preset.
						let variant = variant
							.as_deref()
							.and_then(ui::design::Variant::from_key)
							.unwrap_or_default();
						ui::design::set_variant(variant);
						ui::design::apply(ctx);
					}
				}
				cache::Outcome::Failed {
					error,
					message,
					draft_restore,
					history_cleanup,
				} => {
					if history_cleanup && let Some(cache) = &self.cache {
						self.cache_clears.acknowledge(&cache.history);
					}
					let _ = error;
					self.cache_error = true;
					self.cache_status = message;
					if draft_restore && same_generation {
						self.messaging.draft_restore_pending = false;
						self.state.drafts.retain(|_, content| !content.is_empty());
					}
				}
				cache::Outcome::Accounts { roster, pruned } => {
					self.roster_pending = false;
					// Pruning is already committed, so clean up regardless of the re-read.
					for account in pruned {
						self.account_presences.remove(&account);
						if let Some(store) = &self.store {
							let _ = store.send.try_send((
								self.state.generation,
								credentials::Request::NONE,
								credentials::Operation::ForgetAccount(account),
							));
						}
						self.queue_cache_for(account, cache::Operation::Forget);
					}
					match roster {
						Ok(accounts) => {
							if let Some(store) = &mut self.store {
								store.retain_accounts(
									accounts.iter().map(|account| account.id).collect(),
								);
							}
							self.messaging.accounts = accounts;
						}
						Err(_) => {
							self.roster_failed = true;
							self.cache_error = true;
							self.cache_status = "Could not read or update the saved account list";
						}
					}
				}
				cache::Outcome::AccountPresences(result) => {
					if let Ok(rows) = result {
						self.account_presences = rows;
					}
				}
				cache::Outcome::AccountPresenceSaved(result) => {
					if result.is_err() {
						self.presence_saved = None;
					}
				}
				cache::Outcome::HistoryCleared => {
					if let Some(cache) = &self.cache
						&& self.cache_clears.acknowledge(&cache.history)
						&& !self.cache_error
					{
						if cache.history.allows(cache.history.epoch()) {
							self.cache_status = "Cached history cleared; saved drafts preserved";
						} else {
							self.cache_status = "Requested history cleanup completed; history cache remains disabled until restart after a storage failure";
						}
					}
				}
				_ if !same_generation => {}
				cache::Outcome::ChannelPreferences(result) => {
					self.messaging.channel_preferences_load_pending = false;
					self.messaging.channel_preferences_reload = false;
					match result {
						Ok(preferences) => self.messaging.restore_channel_preferences(preferences),
						Err(error) => {
							self.messaging.channel_preferences_status = match error {
								local_store::StoreError::Incompatible => {
									"Saved channel preferences are damaged or incompatible with this build."
								}
								_ => "Could not read channel preferences from local storage.",
							};
						}
					}
				}
				cache::Outcome::ChannelPreferencesSaved(result) => {
					self.messaging.channel_preferences_save_pending = false;
					self.messaging.channel_preferences_status = if result.is_ok() {
						""
					} else {
						"Could not save channel preferences."
					};
				}
				cache::Outcome::GifFavorites(favorites) => {
					self.state.restore_gif_favorites(favorites);
				}
				cache::Outcome::Drafts(drafts) => {
					for (channel, content) in drafts {
						if !self
							.state
							.pending
							.iter()
							.any(|pending| pending.channel == channel)
						{
							self.state.drafts.entry(channel).or_insert(content);
						}
					}
					self.messaging.draft_restore_pending = false;
					self.state.drafts.retain(|_, content| !content.is_empty());
					if !self.cache_error {
						self.cache_status = "Saved drafts restored; check the conversation before resending recovered text";
					}
				}
				outcome @ cache::Outcome::Channel { .. } => {
					if let Some(cache) = &self.cache {
						hydrate_cache_result(&mut self.state, &cache.history, outcome);
					}
				}
				cache::Outcome::Saved => {
					if !self.cache_error {
						self.cache_status = "Local changes saved";
					}
				}
			}
		}
		self.retry_history_clears();
		self.sync_diagnostics_log(ctx);
		self.sync_diagnostics_save(ctx);
		let mut results = Vec::new();
		if let Some(store) = &mut self.store {
			for _ in 0..4 {
				match store.poll(
					std::time::Instant::now(),
					self.state.user.as_ref().map(|user| user.id),
				) {
					Some(result) => results.push(result),
					None => break,
				}
			}
			if let Some(remaining) = store.remaining(std::time::Instant::now()) {
				ctx.request_repaint_after(remaining);
			}
		}
		for (generation, outcome) in results {
			if generation != self.state.generation
				&& !matches!(
					outcome,
					credentials::Outcome::Reconciled(..) | credentials::Outcome::Forgotten(..)
				) {
				continue;
			}
			match outcome {
				credentials::Outcome::Loaded(result) => {
					let switching = self.switching.take();
					let retrying = std::mem::take(&mut self.retry_with_saved);
					if let Ok(Some(secret)) = result {
						// `connect()` already sets a "Connecting to Discord…" status; avoid
						// stacking a second, near-duplicate line under the restore screen.
						self.credential_status = "";
						self.connect(secret, switching.is_some(), ctx);
						self.switched_account =
							switching.map(|account| (self.state.generation, account));
					} else if retrying {
						self.state.auth = AuthState::Expired;
						self.state.status = "No saved login found; sign in again";
						self.state.failure_detail = None;
						self.credential_status = credentials::loaded_status(&result);
					} else {
						if self.connection.is_none() {
							self.clear_hydrated_snapshot(false);
						}
						self.credential_status = credentials::loaded_status(&result);
						if let Some(account) = switching {
							// The entry stays: the owner decides whether to forget it. Signing
							// in again with "Use another account" refreshes its token, which the
							// roster must expect again.
							self.queue_cache_for(
								model::Id(0),
								cache::Operation::SetAccountToken {
									account,
									has_token: false,
								},
							);
							self.credential_status =
								"No saved login for that account. Sign in again to refresh it.";
							self.messaging.toasts.push(
								ui::design::Level::Warning,
								"That account's saved login is missing. Sign in again to refresh it.",
							);
						}
					}
				}
				credentials::Outcome::AccountSaved(account, result) => {
					if result.is_ok() {
						self.queue_cache_for(
							model::Id(0),
							cache::Operation::SetAccountToken {
								account,
								has_token: true,
							},
						);
					} else if result != Err(platform::CredentialError::NoStore) {
						self.credential_status =
							"Could not save this account for switching. Sign in again to retry.";
					}
				}
				credentials::Outcome::Saved(Ok(saved)) => {
					self.credential_status = match saved {
						platform::Saved::CredentialStore => {
							"Login saved in the OS credential store"
						}
						platform::Saved::Plaintext => {
							"No OS keyring found. The login is saved in a private file in MashCord's data folder."
						}
					}
				}
				credentials::Outcome::Saved(Err(platform::CredentialError::NoStore)) => {
					self.messaging.toasts.push(
						ui::design::Level::Warning,
						"No OS keyring found, so you will need to sign in again next launch.",
					);
				}
				credentials::Outcome::Saved(Err(_)) => {
					self.credential_status =
						"Could not save the login. You will need to sign in again next time."
				}
				credentials::Outcome::AccountForgotten(result) => {
					if result.is_err_and(|error| error != platform::CredentialError::NoStore) {
						self.messaging.toasts.push(
							ui::design::Level::Error,
							"Could not remove that account's saved login from the OS credential store",
						);
					}
				}
				credentials::Outcome::Reconciled(result) => {
					if result.is_err() {
						self.messaging.toasts.push(
							ui::design::Level::Error,
							"Could not remove orphaned plaintext saved logins",
						);
					}
				}
				credentials::Outcome::Forgotten(result) => {
					self.forgetting = false;
					if generation == self.state.generation {
						self.credential_status = match result {
							Ok(()) => "Saved login removed",
							// Nothing could have been saved without a credential store.
							Err(platform::CredentialError::NoStore) => "",
							Err(_) => {
								"Could not remove the saved login from the OS credential store."
							}
						};
					}
				}
			}
		}
		let mut events = Vec::new();
		let mut terminal = None;
		let mut expiry = None;
		let mut stopped = None;
		if let Some(connection) = &mut self.connection {
			let mut events_disconnected = false;
			for _ in 0..client_core::EVENT_SLOTS {
				match connection.events.try_recv() {
					Ok(event) => events.push(event),
					Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
					Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
						events_disconnected = true;
						break;
					}
				}
			}
			// Collect reliable events first: their preceding typing signals are now queued.
			// Apply typing first so messages/access changes retire those older signals.
			let reliable_count = events.len();
			for _ in 0..8 {
				match connection.typing.try_recv() {
					Ok(event) => events.push(event),
					Err(_) => break,
				}
			}
			let typing_count = events.len() - reliable_count;
			events.rotate_right(typing_count);
			// A local candidate failure must remain deliverable when reliable account
			// events are full. Apply queued signaling first; observe rechecks its scope.
			if let Some(failure) = connection::take_confirmation_failure(
				&mut connection.confirmation_failure,
				&connection.events,
			) {
				events.push(failure);
			}
			terminal = *connection.terminal.borrow();
			if terminal.is_none()
				&& (events_disconnected || connection.terminal.has_changed().is_err())
			{
				terminal = Some(Failure::Protocol);
			}
			if terminal.is_some() {
				let ready = connection.ready.load(std::sync::atomic::Ordering::Relaxed);
				let gateway = connection.gateway_report.lock().ok().and_then(|slot| *slot);
				stopped = Some((ready, gateway));
				if connection.expiry.get().is_some()
					|| matches!(
						terminal,
						Some(
							Failure::Expired
								| Failure::ServiceBlocked
								| Failure::AccountRestricted
								| Failure::Challenged
						)
					) {
					expiry = Some((connection.expiry.get().cloned(), ready));
				}
			}
		}
		let mut persist_timeline = false;
		let mut full_window = false;
		let mut changed_messages = std::collections::BTreeSet::new();
		let mut refreshed_token = None;
		if !self.token_refreshed {
			for event in &events {
				if event.generation == self.state.generation
					&& let Event::TokenRefreshed(secret) = &event.event
					&& let Ok(parsed) = SessionSecret::from_owner_input(secret.expose().to_owned())
				{
					refreshed_token = Some(parsed);
				}
			}
		}
		for mut event in events {
			if event.generation != self.state.generation {
				continue;
			}
			if matches!(&event.event, Event::TokenRefreshed(_)) {
				continue;
			}
			let user_action_notice = user_action_notice(&event.event);
			let user_action_was_pending =
				user_action_notice.is_some() && self.state.user_action_pending();
			self.delete_cached_messages(&event.event);
			match &event.event {
				Event::Delete { channel, id } => {
					self.messaging
						.messages_deleted(ctx, *channel, std::slice::from_ref(id));
				}
				Event::DeleteBulk { channel, ids } if ids.len() <= 100 => {
					self.messaging.messages_deleted(ctx, *channel, ids);
				}
				_ => {}
			}
			let takeover_notice = voice::takeover_notice(&self.state, &event.event);
			let voice_failure = self.voice.observe(&self.state, &mut event.event);
			let ready = event.event.ready_navigation().is_some();
			let resumed = matches!(event.event, Event::Resumed);
			if (ready || resumed)
				&& let Some(connection) = &self.connection
			{
				connection.gateway_recovered();
			}
			let confirmed_channel = confirmed_recovery_channel(&self.state, &event.event);
			let deleted_shortcut = match &event.event {
				Event::Unavailable(channel)
				| Event::ThreadRemoved { id: channel, .. }
				| Event::ChannelAction(client_core::channel_actions::Event::Finished {
					channel,
					result: Ok(client_core::channel_actions::Outcome::Deleted),
					..
				}) => Some(*channel),
				_ => None,
			};
			let mut removed_channels = access_candidates(&self.state, &event.event);
			removed_channels.retain(|id| self.state.can_read_history(*id));
			let invalidate = matches!(
				event.event,
				Event::PermissionsChanged | Event::Unavailable(_)
			) || matches!(&event.event, Event::RecipientRemoved { user, .. } if self.state.user.as_ref().is_some_and(|owner| owner.id == *user))
				|| matches!(&event.event, Event::Reactions(client_core::reactions::Event::Read {channel,result:Err(Failure::Forbidden),..}) if self.state.selected==Some(*channel))
				|| matches!(&event.event, Event::HistoryFailed { channel, request, failure: Failure::Forbidden }
                if self.state.selected == Some(*channel) && self.state.request == self.state.history_request(*request) && self.state.history_pending);
			let history_changed = changes_active_history(&self.state, &event.event);
			if history_changed {
				match &event.event {
					Event::Message(message)
					| Event::SendResult {
						result: Ok(message),
						..
					} => {
						changed_messages.insert(message.id);
					}
					Event::ServerAction(client_core::server_actions::Event::InviteSent {
						result: Ok(sent),
						..
					}) => {
						changed_messages.insert(sent.1.id);
					}
					Event::Edited { message, .. } => {
						changed_messages.insert(*message);
					}
					Event::Patch(patch) => {
						changed_messages.insert(patch.id);
					}
					_ => full_window = true,
				}
			}
			if let Event::Message(message) = &event.event
				&& message.tts
				&& !self
					.state
					.user
					.as_ref()
					.is_some_and(|u| u.id == message.author.id)
				&& self.messaging.accessibility.tts_enabled
				&& match self.messaging.notification_extras.tts_notifications {
					model::user_settings::TtsNotificationsMode::Never => false,
					model::user_settings::TtsNotificationsMode::CurrentChannel => {
						self.state.selected == Some(message.channel)
					}
					model::user_settings::TtsNotificationsMode::AllChannels => true,
				} {
				platform::tts::speak(
					&message.content,
					self.messaging.accessibility.tts_rate_percent,
				);
			}
			let guild_ack = match &event.event {
				Event::ReadState(client_core::read_state::Event::GuildAck {
					guild,
					request,
					result: Ok(()),
				}) => self.state.pending_guild_ack(*guild, *request),
				Event::ReadState(client_core::read_state::Event::AllAck {
					request,
					result: Ok(()),
					..
				}) => self.state.pending_all_ack(*request),
				_ => false,
			};
			if event.generation == self.state.generation
				&& (invalidate
					|| event.event.changes_access()
					|| guild_ack || matches!(
					&event.event,
					Event::NotificationPreferences(_)
						| Event::ChannelAction(_)
						| Event::UserAction(_)
						| Event::Disconnected
						| Event::ReadState(client_core::read_state::Event::Ack { .. })
						| Event::ReadState(client_core::read_state::Event::Result {
							result: Ok(()),
							..
						})
				)) {
				self.notifications.dismiss();
			}
			let data_changes = extension_data::data_events::Changes::capture(&self.state, &event);
			let extension_events = if self.extensions.has_message_events(&self.state) {
				extension_data::events::capture(&self.state, &event.event)
			} else {
				Vec::new()
			};
			if event.generation == self.state.generation
				&& (event.event.changes_access()
					|| matches!(event.event, Event::Disconnected)
					|| matches!(&event.event, Event::HistoryFailed { channel, request, failure: Failure::Forbidden }
						if Some(*channel) == self.state.selected
							&& self.state.history_request(*request) == self.state.request
							&& self.state.history_pending))
			{
				self.extensions.access_changed(&mut self.messaging);
			}
			log_session_event(&event.event);
			self.state.apply(event);
			for cue in self.state.take_pending_soundboard_plays() {
				self.soundboard_player.play(
					cue.sound_id,
					cue.sound_volume,
					self.messaging.voice_extras.soundboard_volume,
				);
			}
			if let Some(message) = takeover_notice {
				self.messaging
					.toasts
					.push(ui::design::Level::Info, ui::i18n::translate(message));
			}
			self.extensions.data_changed(data_changes);
			self.extensions.cancel_stale_message_events(&self.state);
			for candidate in extension_events {
				if let Some(event) = candidate.admit(&self.state) {
					self.extensions.message_event(&self.state, event);
				}
			}
			if user_action_was_pending
				&& !self.state.user_action_pending()
				&& let Some((level, text)) = user_action_notice
			{
				self.messaging.toasts.push(level, text);
			}
			// Only admitted service messages can establish a deleted reply target.
			// Fence pending disk writes before the post-drain timeline snapshot is saved.
			let deleted_replies = self.state.take_reply_deletions();
			if let Some(&(channel, _)) = deleted_replies.first() {
				full_window = true;
				let ids: Vec<_> = deleted_replies.into_iter().map(|(_, id)| id).collect();
				self.messaging.messages_deleted(ctx, channel, &ids);
				self.delete_cached_ids(channel, ids);
			}
			removed_channels.retain(|id| !self.state.can_read_history(*id));
			for channel in removed_channels.iter().copied().chain(deleted_shortcut) {
				if self.state.channel(channel).is_none() {
					self.messaging.channel_preferences_changed |=
						self.messaging.channel_preferences.forget(channel);
				}
			}
			if let Some(error) = voice_failure
				&& let Some(command) = self.voice.fail_or_rejoin(&mut self.state, error)
			{
				self.command(command);
			}
			// ponytail: accepted navigation removals clear account-wide history;
			// add scoped disk deletion if channel churn makes refetch cost significant.
			if invalidate || !removed_channels.is_empty() {
				self.queue_cache(cache::Operation::ClearHistory);
			}
			persist_timeline |= history_changed;
			if let Some(channel) = confirmed_channel {
				let content = recovery_draft(&self.state, channel);
				self.queue_cache(cache::Operation::SaveDraft { channel, content });
			}
			if terminal.is_none() && ready && self.state.auth == AuthState::Authenticated {
				self.hydrated_from_snapshot = false;
				self.snapshot_dirty = true;
				self.snapshot_dirty_since = None;
				// The worker survives logout; each accepted account READY restores its own drafts.
				if !self.messaging.draft_restore_pending {
					self.messaging.draft_restore_pending =
						self.queue_cache(cache::Operation::LoadDrafts);
					self.queue_cache(cache::Operation::LoadGifFavorites);
				}
				if !self.messaging.channel_preferences_loaded
					&& !self.messaging.channel_preferences_load_pending
				{
					self.messaging.channel_preferences_reload = true;
				}
			}
			if refreshed_token.is_none()
				&& terminal != Some(Failure::Expired)
				&& ready && self.state.auth == AuthState::Authenticated
				&& let Some(store) = &self.store
			{
				// The active entry restores on launch; the per-account entry backs the switcher.
				let mut queued = true;
				// A token the owner just supplied replaces whatever was stored before.
				let fresh_token = self.pending_save.is_some();
				if let Some(secret) = self.pending_save.take() {
					queued &= store
						.send
						.try_send((
							self.state.generation,
							credentials::Request::NONE,
							credentials::Operation::Save(secret),
						))
						.is_ok();
				}
				// Writing an existing entry is an access-controlled keychain operation on
				// macOS, so only write when the roster says none exists or the token is new.
				if let Some(secret) = self.pending_account_save.take()
					&& let Some(account) = self.state.user.as_ref().map(|user| user.id)
					&& (fresh_token
						|| !self
							.messaging
							.accounts
							.iter()
							.any(|saved| saved.id == account && saved.has_token))
				{
					queued &= store
						.send
						.try_send((
							self.state.generation,
							credentials::Request::NONE,
							credentials::Operation::SaveAccount(account, secret),
						))
						.is_ok();
				}
				if !queued {
					self.credential_status =
						"Could not save the login. You will need to sign in again next time.";
				}
			}
			if terminal.is_none()
				&& (ready || resumed)
				&& self.state.auth == AuthState::Authenticated
				&& self
					.state
					.selected
					.and_then(|selected| self.state.channel(selected))
					.is_some_and(model::Channel::supports_text)
			{
				let command = self.state.history(None);
				self.command(command);
			}
		}
		if persist_timeline
			&& self.state.freshness == model::Freshness::Fresh
			&& let Some(channel) = self.state.selected
			&& self.state.can_read_history(channel)
		{
			let messages = self
				.state
				.timeline
				.iter()
				.filter(|m| full_window || changed_messages.contains(&m.id))
				.cloned()
				.collect();
			let start = self.state.older_exhausted && !self.state.timeline.older_evicted();
			let operation = if full_window {
				cache::Operation::SaveChannel {
					channel,
					messages,
					start,
				}
			} else {
				cache::Operation::SaveChanges {
					channel,
					messages,
					retained: self.state.timeline.iter().map(|m| m.id).collect(),
					start,
				}
			};
			self.queue_cache(operation);
		}
		if let Some(failure) = terminal {
			let cause = expiry.as_ref().and_then(|(cause, _)| cause.as_ref());
			let gateway_code = stopped
				.as_ref()
				.and_then(|(_, report)| report.as_ref())
				.and_then(|(report, _)| report.code);
			diagnostics::record_fields(
				diagnostics::Category::Session,
				diagnostics::Level::Error,
				"session stopped",
				&[
					("reason", failure.label().into()),
					("source", cause.map_or("unrecorded", |c| c.source).into()),
					("code", cause.and_then(|c| c.code).unwrap_or(0).into()),
					(
						"route",
						cause
							.and_then(|c| c.route.as_deref())
							.map_or("none", client_core::auth::route_tag)
							.into(),
					),
					("gateway_code", gateway_code.unwrap_or(0).into()),
					("ready", stopped.is_some_and(|(ready, _)| ready).into()),
				],
			);
			for (setting, scope) in [
				("MASHCORD_MEMBER_DIAGNOSTICS", "members"),
				("MASHCORD_GATEWAY_DIAGNOSTICS", "gateway"),
			] {
				if std::env::var_os(setting).as_deref() == Some(std::ffi::OsStr::new("1")) {
					use std::io::Write;
					// One extra fixed-label terminal line per enabled scope; closed stderr is OK.
					let _ = writeln!(
						std::io::stderr(),
						"[MashCord {scope}] Session stopped: {}",
						failure.label()
					);
				}
			}
			self.state.interrupt_gif_favorites();
			self.state.interrupt_emoji_frecency();
			self.connection = None;
			self.pending_save = None;
			self.pending_account_save = None;
			self.voice.stop();
			self.messaging.camera_test_requested = false;
			self.messaging.camera_test_texture = None;
			// The transport is gone whatever the failure: a stop that does not end the session
			// in shared state must still stop reporting a connected Gateway.
			if !failure.ends_session() {
				self.state.apply(Envelope {
					generation: self.state.generation,
					event: Event::Disconnected,
				});
			}
			self.state.apply(Envelope {
				generation: self.state.generation,
				event: Event::Failure(failure),
			});
			if let Some((cause, ready)) = &expiry {
				let fallback = if failure == Failure::Expired {
					"No expiry cause recorded"
				} else {
					"No stop cause recorded"
				};
				let cause = cause
					.as_ref()
					.map_or_else(|| fallback.to_owned(), ToString::to_string);
				let stage = if *ready {
					"after READY"
				} else {
					"before READY"
				};
				self.state.failure_detail = Some(format!("{cause} · {stage}").into());
			}
			if failure == Failure::RateLimited && self.state.failure_detail.is_none() {
				self.state.failure_detail =
					Some(ui::i18n::translate("main-sign-in-rate-limited-detail").into());
			}
			if !matches!(self.state.auth, AuthState::Expired | AuthState::Challenged) {
				self.state.auth = AuthState::Failed;
			}
			let expired_account = self.state.user.as_ref().map(|user| user.id).or_else(|| {
				self.switched_account
					.filter(|(generation, _)| *generation == self.state.generation)
					.map(|(_, account)| account)
			});
			self.switched_account = None;
			if self.hydrated_from_snapshot && !stopped.is_some_and(|(ready, _)| ready) {
				self.clear_hydrated_snapshot(true);
			}
			let (ready, gateway) = stopped.unwrap_or_default();
			self.last_stop = Some(SessionStop {
				reason: failure.label(),
				detail: self.state.failure_detail.clone(),
				ready,
				gateway,
				at: std::time::Instant::now(),
			});
			for pending in &mut self.state.pending {
				if pending.delivery == Delivery::Sending {
					pending.delivery = Delivery::Ambiguous;
				}
			}
			if failure == Failure::Expired {
				if let Some(store) = &self.store {
					let _ = store.send.try_send((
						self.state.generation,
						credentials::Request::NONE,
						credentials::Operation::Forget,
					));
					if let Some(account) = expired_account {
						let _ = store.send.try_send((
							self.state.generation,
							credentials::Request::NONE,
							credentials::Operation::ForgetAccount(account),
						));
					}
				}
				if let Some(account) = expired_account {
					self.queue_cache_for(
						model::Id(0),
						cache::Operation::SetAccountToken {
							account,
							has_token: false,
						},
					);
				}
			}
		}
		// Discord replaced the login token (unofficial). Restart the session with the new one,
		// as after a sign-in, so every request uses it and it replaces the saved login.
		if let Some(secret) = refreshed_token {
			self.token_refreshed = true;
			self.connect_refresh(secret, true, ctx);
		}
		let native_visible = self.login.is_none()
			&& (self.native.open
				|| (self.state.user.is_none() && self.messaging.accounts.is_empty()));
		if let Some(secret) = self.native.poll(ctx, native_visible) {
			diagnostics::record_fields(
				diagnostics::Category::Session,
				diagnostics::Level::Info,
				"native sign-in completed",
				&[],
			);
			self.connect(secret, true, ctx);
		}
		if let Some(login) = &self.login {
			login.pump();
			if let Some(secret) = login.token() {
				let cookies = login.discord_cookies();
				if !cookies.is_empty() {
					discord_api::device::seed_cookies(&cookies);
				}
				diagnostics::record_fields(
					diagnostics::Category::Session,
					diagnostics::Level::Info,
					"login handoff seeded",
					&[("cookies", cookies.len().into())],
				);
				self.connect(secret, true, ctx);
			} else if login.expired() {
				let crashed = login.crashed();
				self.login = None;
				self.state.auth = AuthState::Challenged;
				self.state.status = if crashed {
					"The login window closed unexpectedly. Try again."
				} else {
					"Login did not finish. Try again."
				};
			}
		}
		// Network and store workers request repaint only when their outcomes change.
		if let Some(connection) = &self.connection {
			connection.set_typing_channel(self.state.typing_scope());
		}
		if !self.state.demo
			&& let Some(command) = self.state.next_reaction_read()
		{
			self.command(command);
		}

		#[cfg(target_os = "linux")]
		if self.login.is_some() {
			ctx.request_repaint_after(self.frame_period().unwrap_or(Duration::from_millis(16)));
		}
		if self.login.is_some() {
			ctx.request_repaint_after(Duration::from_secs(1));
		}
	}
}
impl Desktop {
	fn sync_customization(&mut self, ctx: &egui::Context) {
		let mut reapply = false;
		if self.messaging.primary_color != ui::design::primary_color() {
			ui::design::set_primary_color(self.messaging.primary_color);
			reapply = true;
		}
		if self.messaging.ui_density != ui::design::ui_density() {
			ui::design::set_ui_density(self.messaging.ui_density);
			reapply = true;
		}
		let gradient = self.messaging.custom_gradient.clamped();
		if gradient != ui::design::custom_gradient() {
			ui::design::set_custom_gradient(gradient);
			reapply = true;
		}
		let effects = (
			self.transparency_available,
			self.messaging.transparency,
			self.messaging.blur,
		);
		if effects != ui::design::default_window_effects() {
			ui::design::set_window_effects(effects.0, effects.1, effects.2);
			reapply = true;
		}
		if reapply {
			ui::design::apply(ctx);
			ctx.request_repaint();
		}
	}
	/// Clip the finished frame to a rounded window shape for the custom Linux title bar.
	#[cfg(target_os = "linux")]
	fn round_window_corners(&self, ctx: &egui::Context, frame: &eframe::Frame) {
		let square = ctx.input(|i| {
			i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false)
		});
		if !self.messaging.uses_custom_title_bar() || square || !self.window_transparent {
			return;
		}
		let Some(state) = frame.wgpu_render_state() else {
			return;
		};
		// Debug is the topmost order, above popups and tooltips; a bare layer there is also
		// drained after the Debug areas. The radius is in native pixels so it ignores the UI
		// zoom, like the blur region, which is in surface (logical) pixels.
		let radius = round_corners::RADIUS * self.window.scale_factor() as f32;
		ctx.layer_painter(egui::LayerId::new(
			egui::Order::Debug,
			egui::Id::unique("mashcord-round-corners"),
		))
		.add(round_corners::Mask::callback(
			ctx.viewport_rect(),
			state.target_format,
			radius,
		));
	}
	/// Whether live video (watched streams, screen share, local/remote cameras, camera preview,
	/// playing inline video, or fullscreen media) is actively presenting. On Windows, real-time
	/// DWM Acrylic blur (`BackdropType::TransientWindow`) over a 30-60 FPS DirectComposition
	/// swapchain forces full-screen Gaussian re-blurring behind MashCord every frame and starves
	/// games and DWM.
	fn live_video_active(&self) -> bool {
		let voice_video = self.state.voice.active.as_ref().is_some_and(|call| {
			call.phase != client_core::voice::Phase::Failed
				&& (call.watching_any()
					|| self.messaging.screen.sharing
					|| call.camera || !self.messaging.voice_remote_video.is_empty())
		});
		voice_video
			|| self.messaging.camera_test_texture.is_some()
			|| self.inline_video_playing
			|| self.messaging.is_media_fullscreen()
	}
	fn in_active_voice_call(&self) -> bool {
		self.voice.in_call()
			|| self
				.state
				.voice
				.active
				.as_ref()
				.is_some_and(|call| call.phase != client_core::voice::Phase::Failed)
	}
	/// Whether Windows DWM Acrylic (`BackdropType::TransientWindow`) must be suspended
	/// (`BackdropType::None`, opaque solid surface) so DWM performs zero real-time desktop blur
	/// compositing during live video, animated themes, G-SYNC steady refresh, voice calls, or
	/// while unfocused / occluded behind a game or another app.
	fn suspend_windows_backdrop(&self, ctx: &egui::Context) -> bool {
		cfg!(target_os = "windows")
			&& should_suspend_windows_backdrop(WindowsBackdropInputs {
				live_video: self.live_video_active(),
				animated_background: ui::design::animated_background_active(ctx),
				steady_refresh_rate: self.messaging.steady_refresh_rate,
				in_call: self.in_active_voice_call(),
				window_focused: self.window_focused,
				window_occluded: self.window_occluded,
			})
	}
	fn sync_window_effects(&mut self, ctx: &egui::Context) {
		if !self.transparency_available {
			self.windows_backdrop_suspended = false;
			return;
		}
		let effects = ui::design::window_effects();
		// The custom Linux title bar keeps alpha for its rounded corners.
		let transparent = effects_transparent() || self.messaging.uses_custom_title_bar();
		if transparent != self.window_transparent {
			self.window.set_transparent(transparent);
			self.window_transparent = transparent;
		}
		let suppress_windows_blur = self.suspend_windows_backdrop(ctx);
		self.windows_backdrop_suspended = suppress_windows_blur;
		if let Some(window_blur) = &mut self.window_blur {
			#[cfg(target_os = "linux")]
			{
				let square = self.window.is_maximized() || self.window.fullscreen().is_some();
				let shape = (self.messaging.uses_custom_title_bar() && !square).then(|| {
					let size = self
						.window
						.inner_size()
						.to_logical::<f64>(self.window.scale_factor());
					[
						size.width.round() as i32,
						size.height.round() as i32,
						round_corners::RADIUS as i32,
					]
				});
				window_blur.set_rounded_shape(shape);
			}
			// Only the user's own effect settings enable blur, not the custom title bar's alpha.
			window_blur
				.set_enabled(!suppress_windows_blur && effects_transparent() && effects.2 > 0);
		}
	}
	/// Frame period of the display the window is on; egui otherwise assumes 60 Hz.
	fn frame_period(&self) -> Option<Duration> {
		self.monitor_period
	}
	/// A frame this long stops the window from moving; its length alone reaches the local log.
	fn record_stall(&self, last_frame: Option<f32>) {
		const STALL: f32 = 0.25;
		if let Some(seconds) = last_frame.filter(|seconds| *seconds >= STALL) {
			diagnostics::record_fields(
				diagnostics::Category::App,
				diagnostics::Level::Warn,
				"window stalled",
				&[("ms", ((seconds * 1000.0) as u64).into())],
			);
		}
	}
	fn refresh_monitor(&mut self) -> Option<Duration> {
		let monitor = self.window.current_monitor()?;
		app_settings::update_window_minimum(&self.window, &monitor, &mut self.window_minimum);
		let millihertz = monitor.refresh_rate_millihertz()?;
		(1_000..=1_000_000)
			.contains(&millihertz)
			.then(|| Duration::from_secs_f64(1000.0 / f64::from(millihertz)))
	}
}
/// Which players a logic pass stops. Signing out, hiding to the tray and closing
/// end every player; minimizing ends only video, whose frames nobody sees, while
/// attachment audio keeps playing like a call does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MediaStop {
	Everything,
	VideoOnly,
	Nothing,
}

fn media_stop(active: bool, hidden_or_closing: bool, minimized: bool) -> MediaStop {
	if !active || hidden_or_closing {
		MediaStop::Everything
	} else if minimized {
		MediaStop::VideoOnly
	} else {
		MediaStop::Nothing
	}
}

/// Whether the audio player's message still renders its attachment card the way
/// the timeline would: a retained deleted message keeps its card and playback,
/// while a removed row or an edited-away attachment does not.
fn audio_attachment_rendered(
	state: &State,
	channel: model::Id,
	id: model::Id,
	attachment: &model::Attachment,
) -> bool {
	state.timeline.get_display(id).is_some_and(|message| {
		message.channel == channel && message.attachments.iter().any(|a| a == attachment)
	})
}

fn local_notification_config(
	cfg: &model::PowerModulesConfig,
) -> client_core::notifications::LocalNotificationConfig {
	let keyword_notify = cfg.is_enabled(model::PowerModuleId::KeywordNotify);
	client_core::notifications::LocalNotificationConfig {
		keyword_notify,
		keyword_patterns: if keyword_notify {
			cfg.keyword_notify_patterns.clone()
		} else {
			Vec::new()
		},
		friend_notifications: cfg.is_enabled(model::PowerModuleId::FriendNotifications),
		stream_notifications: cfg.is_enabled(model::PowerModuleId::StreamNotifications),
		relationship_notifier: cfg.is_enabled(model::PowerModuleId::RelationshipNotifier),
	}
}

/// Whether the user's transparency settings, not just the rounded-corner mask, show through.
fn effects_transparent() -> bool {
	let (enabled, transparency, _) = ui::design::window_effects();
	enabled && transparency > 0
}
impl eframe::App for Desktop {
	fn clear_color(&self, visuals: &egui::Visuals) -> [f32; 4] {
		let suspend_windows_transparency = cfg!(target_os = "windows")
			&& (self.windows_backdrop_suspended
				|| should_suspend_windows_backdrop(WindowsBackdropInputs {
					live_video: self.live_video_active(),
					animated_background: false,
					steady_refresh_rate: self.messaging.steady_refresh_rate,
					in_call: self.in_active_voice_call(),
					window_focused: self.window_focused,
					window_occluded: self.window_occluded,
				}));
		if self.window_transparent && effects_transparent() && !suspend_windows_transparency {
			egui::Color32::TRANSPARENT.to_normalized_gamma_f32()
		} else {
			// Opaque windows need opaque pixels too, including uncovered panel corners. A
			// window transparent only for the rounded-corner mask stays opaque inside it.
			visuals.panel_fill.to_opaque().to_normalized_gamma_f32()
		}
	}
	fn persist_egui_memory(&self) -> bool {
		false
	}
	fn repaint_on_device_event(&mut self, event: &winit::event::DeviceEvent) -> Option<bool> {
		// Raw motion duplicates the window's cursor events, which still repaint for hover;
		// MashCord never reads it (`PointerState::motion`).
		matches!(event, winit::event::DeviceEvent::MouseMotion { .. }).then_some(false)
	}
	fn raw_input_hook(&mut self, ctx: &egui::Context, raw_input: &mut egui::RawInput) {
		let now = std::time::Instant::now();
		// Before the pass begins, so the whole frame resolves System to the same theme.
		self.sync_system_theme(ctx);
		if raw_input.viewport_id == egui::ViewportId::ROOT {
			let focused_now = raw_input.focused;
			if (focused_now && !self.window_focused)
				|| raw_input.events.iter().any(is_user_activity_event)
			{
				self.last_activity_at = now;
			}
			self.window_focused = focused_now;
			// The client identity says whether the app is in use: focused, or in a connected call.
			let rtc_connected = self
				.state
				.voice
				.active
				.as_ref()
				.is_some_and(|call| matches!(call.phase, client_core::voice::Phase::Connected));
			let activity = (self.window_focused, rtc_connected);
			if self.last_gateway_activity != Some(activity) {
				self.last_gateway_activity = Some(activity);
				discord_gateway::set_activity(activity.0, activity.1);
			}
			let root_minimized = raw_input
				.viewports
				.get(&egui::ViewportId::ROOT)
				.is_some_and(|vp| vp.minimized == Some(true));
			if cfg!(target_os = "windows") && self.window_hwnd != 0 {
				if focused_now || root_minimized {
					self.window_occluded = false;
					self.last_occlusion_check = None;
					if let Some(root) = raw_input.viewports.get_mut(&egui::ViewportId::ROOT) {
						root.occluded = Some(false);
					}
				} else {
					let due = self.last_occlusion_check.is_none_or(|last| {
						now.saturating_duration_since(last) >= WINDOWS_OCCLUSION_POLL_INTERVAL
					});
					if due {
						self.last_occlusion_check = Some(now);
						self.window_occluded =
							platform::is_window_occluded_by_fullscreen_app(self.window_hwnd);
					}
					if let Some(root) = raw_input.viewports.get_mut(&egui::ViewportId::ROOT) {
						root.occluded = Some(self.window_occluded);
					}
				}
			} else {
				self.window_occluded = raw_input
					.viewports
					.get(&egui::ViewportId::ROOT)
					.is_some_and(|vp| vp.occluded == Some(true));
			}
		} else if raw_input.events.iter().any(is_user_activity_event) {
			self.last_activity_at = now;
		}
		if self.maximize_after_show && self.window.is_visible() == Some(true) {
			self.maximize_after_show = false;
			self.window.set_maximized(true);
		}
		// Only this frame's sample may schedule the next placement wake.
		self.geometry_rest.begin_frame();
		// Read native size only when viewport rects changed (skipping OS syscalls on unchanged
		// frames; Wayland reports `None` rects and polls at a bounded 250 ms cadence).
		if !self.fixture_only
			&& !self.state.demo
			&& self.app_settings.loaded
			&& !self.maximize_after_show
			&& let Some(viewport) = raw_input.viewports.get(&raw_input.viewport_id)
			&& viewport.minimized != Some(true)
			&& viewport.fullscreen != Some(true)
			&& !viewport.close_requested()
		{
			let rect_key = (
				viewport.outer_rect,
				viewport.inner_rect,
				viewport.maximized,
				viewport.native_pixels_per_point,
			);
			let has_rects = viewport.outer_rect.is_some() || viewport.inner_rect.is_some();
			let needs_native_query = if viewport.maximized == Some(true) {
				false
			} else if has_rects {
				self.last_geometry_rects != Some(rect_key) || self.cached_native_geometry.is_none()
			} else {
				self.cached_native_geometry.is_none()
					|| self.last_wayland_geometry_poll.is_none_or(|last| {
						now.saturating_duration_since(last) >= WAYLAND_GEOMETRY_POLL_INTERVAL
					})
			};
			let geometry = if viewport.maximized == Some(true) {
				self.last_geometry_rects = Some(rect_key);
				self.geometry_rest
					.maximized_geometry(self.app_settings.current.window_geometry)
			} else if needs_native_query {
				if self.window.is_visible() == Some(false) {
					self.cached_native_geometry
						.unwrap_or(local_store::WindowGeometry {
							size: [0, 0],
							position: None,
							maximized: false,
						})
				} else {
					let size = self
						.window
						.inner_size()
						.to_logical::<u32>(self.window.scale_factor());
					let sampled = local_store::WindowGeometry {
						size: [size.width, size.height],
						position: self
							.window
							.outer_position()
							.ok()
							.map(|position| [position.x, position.y]),
						maximized: false,
					};
					self.last_geometry_rects = Some(rect_key);
					self.cached_native_geometry = Some(sampled);
					if !has_rects {
						self.last_wayland_geometry_poll = Some(now);
					}
					sampled
				}
			} else {
				self.cached_native_geometry
					.unwrap_or(local_store::WindowGeometry {
						size: [0, 0],
						position: None,
						maximized: false,
					})
			};
			if geometry.is_valid() {
				match self.geometry_rest.observe(
					geometry,
					self.app_settings.current.window_geometry,
					now,
				) {
					app_settings::Observation::Saved | app_settings::Observation::Pending => {}
					app_settings::Observation::Commit => {
						self.app_settings.current.window_geometry = Some(geometry);
						self.app_settings.state.dirty = true;
					}
				}
			}
		} else if !self.fixture_only && !self.state.demo && self.app_settings.loaded {
			// A window that closes or hides before it rests still keeps its last placement.
			if let Some(geometry) = self.geometry_rest.take_pending() {
				self.app_settings.current.window_geometry = Some(geometry);
				self.app_settings.state.dirty = true;
			}
		}
		// Monitor size also detects Wayland moves without a global window position. A focus change
		// re-reads the refresh rate as well: display settings change it without moving the window.
		if let Some(viewport) = raw_input.viewports.get(&raw_input.viewport_id) {
			let geometry = (
				viewport.outer_rect,
				viewport.native_pixels_per_point,
				viewport.monitor_size,
				raw_input.focused,
			);
			if self.monitor_geometry != Some(geometry) {
				self.monitor_geometry = Some(geometry);
				self.monitor_period = self.refresh_monitor();
			}
		}
		if let Some(period) = self.frame_period() {
			raw_input.predicted_dt = period.as_secs_f32();
		}
		let track = self.messaging.tracking_pointer();
		let intercepted = self.pointer.intercept(
			raw_input,
			&self.window,
			ctx.pixels_per_point(),
			track,
			self.messaging.wants_mouse_buttons(),
		);
		self.messaging.middle_button(intercepted.middle);
		self.messaging.side_buttons(intercepted.side);
		if track
			&& let Some(egui::Event::PointerMoved(pos)) = raw_input.events.last()
			&& !ctx.content_rect().contains(*pos)
		{
			ctx.request_repaint();
		}
	}
	fn on_exit(&mut self) {
		if !self.fixture_only
			&& !self.state.demo
			&& !self.hydrated_from_snapshot
			&& self.state.auth == AuthState::Authenticated
			&& let Some(cache) = &self.cache
		{
			if let Some(snapshot) = self
				.state
				.export_workspace_snapshot()
				.map(to_local_snapshot)
			{
				let _ = cache.queue(
					self.state.generation,
					snapshot.current_user.id,
					cache::Operation::SaveWorkspaceSnapshot(Box::new(snapshot)),
				);
			}
			let _ = cache.flush(Duration::from_millis(500));
		}
		diagnostics::record(
			diagnostics::Category::App,
			diagnostics::Level::Info,
			"exiting",
		);
		diagnostics::flush(std::time::Duration::from_millis(500));
		// Later launches start a new client instead of waking this one while it shuts down.
		self.instance.release();
		if self.updater.finish_restart().is_err() {
			eprintln!(
				"Could not hand off the prepared update. The installed app was not replaced."
			);
		}
	}
	/// One UI frame: pumps workers, expires challenges, renders and drains commands.
	fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
		self.record_stall(frame.info().cpu_usage);
		// Last frame's shapes are painted; video textures retired since then can go.
		gpu_video::collect();
		// `raw_input_hook` samples placements before the pass begins, where a requested repaint
		// can be dropped when the pass starts, so the frame that saves a resting one is asked here.
		// Every pass asks: a discarded pass's request would arrive stale and be ignored.
		if let Some(wake) = self.geometry_rest.wake() {
			ctx.request_repaint_after(wake);
		}
		let search_focused = {
			#[cfg(feature = "demo")]
			{
				self.frame_metrics.sample.is_some() && self.messaging.friends_sample_focused(ctx)
			}
			#[cfg(not(feature = "demo"))]
			{
				false
			}
		};
		self.frame_metrics.begin(ctx, search_focused);
		self.startup.sync(
			ctx,
			&self.runtime,
			&mut self.messaging,
			self.fixture_only || self.state.demo,
		);
		self.messaging.sync_reading_zoom(ctx);
		self.poll(ctx);
		#[cfg(feature = "demo")]
		if self.demo_loading {
			self.hold_demo_loading();
		}
		// Here, not in `ui`: a connection made while hidden in the tray must still go idle.
		if let Some(connection) = &mut self.connection {
			// shortcut: the timeout is read once per connection; a change made on another
			// device is picked up on the next connect, not live.
			if connection.idle_timeout.has_changed().unwrap_or(false) {
				if let Some(secs) = *connection.idle_timeout.borrow_and_update() {
					connection.idle_timeout_synced = Some(secs);
					self.messaging.idle_timeout_secs = secs;
				}
			} else if let Some(synced) = connection.idle_timeout_synced
				&& synced != self.messaging.idle_timeout_secs
			{
				connection.idle_timeout_synced = Some(self.messaging.idle_timeout_secs);
				connection
					.idle_timeout_edits
					.send_replace(Some(self.messaging.idle_timeout_secs));
			}
			self.messaging.idle_timeout_status =
				connection.idle_timeout_error.borrow().unwrap_or_default();
			// Not during voice calls (a failed call waiting to be dismissed is not one unless
			// DisableCallIdle is switched on): the poller treats `None` as off.
			let disable_call_idle = self
				.messaging
				.power_modules()
				.is_enabled(model::PowerModuleId::DisableCallIdle);
			let in_call = self.state.voice.active.as_ref().is_some_and(|call| {
				disable_call_idle || call.phase != client_core::voice::Phase::Failed
			}) || (disable_call_idle && self.state.voice.incoming.is_some());
			let timeout = (self.messaging.auto_idle && !in_call)
				.then(|| Duration::from_secs(self.messaging.idle_timeout().into()));
			connection
				.auto_idle
				.send_if_modified(|current| std::mem::replace(current, timeout) != timeout);
		}
		let disable_call_idle = self
			.messaging
			.power_modules()
			.is_enabled(model::PowerModuleId::DisableCallIdle);
		let suppress_call_idle = disable_call_idle
			&& (self.state.voice.active.is_some() || self.state.voice.incoming.is_some());
		self.messaging.auto_idle_active = !suppress_call_idle
			&& self
				.connection
				.as_ref()
				.is_some_and(|connection| *connection.afk.borrow());
		self.sync_fonts(ctx);
		self.sync_custom_css(ctx);
		self.hotkeys.sync(&self.messaging.keybinds, &self.runtime);
		self.messaging.global_keybind_status = self.hotkeys.status();
		let voice_toggles = self.hotkeys.take_toggle_pending()
			| self
				.messaging
				.voice_toggle_pressed(ctx, |action, chord| self.hotkeys.is_global(action, chord));
		self.toggle_voice(voice_toggles);
		if self.updater.sync(
			ctx,
			&self.runtime,
			&mut self.messaging.updates,
			!cfg!(debug_assertions)
				&& !self.fixture_only
				&& !self.state.demo
				&& (self.app_settings.loaded || self.app_settings.state.touched),
		) {
			// Installing needs a real exit, so this close must not stop at the tray.
			self.tray_window.quit(ctx);
		}
		self.state.expire_interaction(std::time::Instant::now());
		if self.state.interactions.busy() {
			ctx.request_repaint_after(Duration::from_millis(250));
		}
		self.poll_interaction_files(ctx);
		self.state.expire_verification();
		if self.state.verification().is_some() {
			ctx.request_repaint_after(Duration::from_secs(1));
		}
		if self.login.is_some()
			|| self.state.auth != AuthState::Authenticated
			|| ctx.input(|input| input.viewport().close_requested())
		{
			self.captcha.close();
			self.messaging.verification.active = false;
		}
		self.extensions.tick(
			&mut self.state,
			&mut self.messaging,
			ctx,
			&self.runtime,
			&self.window,
			self.fixture_only,
		);
		if self.extensions.api_proxy_ready() {
			let route = self.proxy_auth.tick(
				self.extensions.api_proxy(),
				&mut self.messaging.extensions.proxy_auth,
				&self.runtime,
				ctx,
				self.fixture_only,
			);
			self.api_proxy.send_if_modified(|current| {
				if *current == route {
					false
				} else {
					*current = route;
					true
				}
			});
		}
		self.sync_customization(ctx);
		#[cfg(feature = "demo")]
		if self.demo_typing
			&& let Some(channel) = self.state.selected
		{
			let wall = std::time::SystemTime::now();
			let timestamp = wall
				.duration_since(std::time::UNIX_EPOCH)
				.map(|age| age.as_secs())
				.unwrap_or_default();
			for user in [2, 3] {
				self.state.observe_typing_at(
					client_core::typing::Signal {
						channel,
						user: model::Id(user),
						timestamp,
					},
					wall,
					std::time::Instant::now(),
				);
			}
		}
		let mut tray_events = Vec::new();
		if let Some(tray) = &mut self.tray {
			// The Linux worker can refill event bits while this frame consumes them.
			for _ in 0..8 {
				let Some(event) = tray.take_event() else {
					break;
				};
				tray_events.push(event);
			}
		}
		#[cfg(target_os = "linux")]
		let quitting = tray_events.contains(&platform::tray::Event::Quit);
		for event in tray_events {
			match event {
				platform::tray::Event::Quit => {
					self.tray_window.quit(ctx);
				}
				platform::tray::Event::Show => self.tray_window.show(ctx),
				platform::tray::Event::ToggleMute => self.toggle_voice(1),
				platform::tray::Event::ToggleDeafen => self.toggle_voice(2),
				platform::tray::Event::Disconnect => {
					if !self.fixture_only
						&& let Some(command) = self.state.leave_call()
					{
						self.command(command);
					}
				}
				#[cfg(target_os = "linux")]
				platform::tray::Event::Minimize => {
					if !quitting {
						self.tray_window.minimize(ctx);
					}
				}
				platform::tray::Event::Unavailable => {
					self.tray = None;
					self.tray_error = Some(if cfg!(target_os = "linux") {
						"Tray unavailable. Start a StatusNotifier host, then toggle the tray off/on."
					} else {
						"Tray unavailable. The window will stay visible."
					});
					self.tray_window.show(ctx);
				}
			}
		}
		if self.instance.take_show_request() {
			self.tray_window.show(ctx);
		}
		#[cfg(target_os = "macos")]
		self.app_menu(ctx);
		// Like Discord, Ctrl+Q exits even when closing the window only hides it to the tray.
		#[cfg(not(target_os = "macos"))]
		if ctx.input_mut(|input| input.consume_key(egui::Modifiers::COMMAND, egui::Key::Q)) {
			self.tray_window.quit(ctx);
		}
		let window_visible = self.window.is_visible();
		self.tray_window.logic(
			ctx,
			self.background_available(),
			window_visible.is_some(),
			window_visible,
		);
		// The hide command lands after this frame, so the flag leads reported visibility.
		// Occlusion can occur during macOS fullscreen transitions; it is not a request
		// to stop playback (which would also restore the window out of fullscreen).
		// The tray's Minimize action parks the window where minimization does not
		// exist (Hyprland); it counts as minimized, not as hiding to the tray.
		let hidden_or_closing = (self.tray_window.hidden && !self.tray_window.tray_minimized)
			|| ctx.input(|input| input.viewport().close_requested());
		let minimized = self.tray_window.tray_minimized
			|| ctx.input(|input| input.viewport().minimized == Some(true));
		let active = self.state.user.is_some()
			&& (self.state.demo || self.state.auth == AuthState::Authenticated);
		match media_stop(active, hidden_or_closing, minimized) {
			MediaStop::Everything => {
				self.audio.stop();
				self.messaging.audio().stop();
				self.video.stop();
				self.messaging.video().stop();
				self.inline_video_playing = false;
			}
			// Minimizing keeps attachment audio playing, like a call does: the output
			// stream and its decode worker run without a visible window, and restoring
			// shows the indicator where the output clock reached. Video stops: its
			// frames are only useful on screen.
			MediaStop::VideoOnly => {
				self.video.stop();
				self.messaging.video().stop();
				self.inline_video_playing = false;
			}
			MediaStop::Nothing => {}
		}
		// A deletion or eviction applied in this logic pass must stop the audio the
		// same way a rendered card leaving view does; a minimized window runs no ui
		// pass to notice it. A retained deleted message keeps its card and playback.
		// Audio started from a search or pin card was never in the timeline, so its
		// absence there says nothing; the ui pass's visibility check covers it.
		if self.audio_in_timeline
			&& self
				.messaging
				.audio()
				.active
				.as_ref()
				.is_some_and(|(channel, id, attachment)| {
					!audio_attachment_rendered(&self.state, *channel, *id, attachment)
				}) {
			self.audio.stop();
			self.messaging.audio().stop();
		}
		// Batch all per-frame GPU video conversions (inline video, remote cameras, and watched
		// streams) into one shared wgpu CommandEncoder and one queue submission.
		gpu_video::begin_batch();
		self.video.poll(self.messaging.video(), ctx);
		self.inline_video_playing = self.messaging.video().state == ui::VideoState::Playing;
		let audio = self.audio.poll();
		let player = self.messaging.audio();
		player.position = audio.position.as_secs_f64();
		player.duration = audio.duration.as_secs_f64();
		player.state = match audio.state {
			audio::State::Idle => ui::AudioState::Idle,
			audio::State::Loading => ui::AudioState::Loading,
			audio::State::Playing => ui::AudioState::Playing,
			audio::State::Paused => ui::AudioState::Paused,
			audio::State::Ended => ui::AudioState::Ended,
			audio::State::Failed(error) => ui::AudioState::Failed(error),
		};
		if self.state.auth != AuthState::Authenticated && !self.state.demo {
			self.notifications.clear();
		}
		if let Some(channel) = self.notifications.take_activation()
			&& self.state.auth == AuthState::Authenticated
		{
			self.tray_window.show(ctx);
			if let Some(command) = self.state.select(channel) {
				self.command(command);
			}
		}
		if let Some(alert) = self.notification_runtime.poll(
			&mut self.state,
			&mut self.messaging,
			&self.window,
			ctx,
			self.fixture_only,
		) {
			if self.messaging.notification_extras.taskbar_flash && !self.window.has_focus() {
				self.window
					.request_user_attention(Some(winit::window::UserAttentionType::Informational));
			}
			match alert {
				notification_runtime::Alert::Message {
					channel,
					title,
					body,
					avatar_key,
					image_path,
				} => {
					if self
						.notifications
						.notify_channel(channel, title, body, image_path)
						&& let Some(worker) = &self.avatars
					{
						worker.request(avatar_key);
					}
				}
				notification_runtime::Alert::Local {
					channel,
					title,
					body,
					avatar_key,
					image_path,
				} => {
					let sent = match channel {
						Some(channel) => self
							.notifications
							.notify_channel(channel, title, body, image_path),
						None => self.notifications.notify_message(title, body, image_path),
					};
					if sent
						&& !avatar_key.is_empty()
						&& let Some(worker) = &self.avatars
					{
						worker.request(avatar_key);
					}
				}
			}
		}
		let ptt_usable = self.messaging.voice_push_to_talk && self.state.voice.active.is_some();
		let ptt_held = ptt_usable
			&& (self.messaging.push_to_talk_down(ctx) || self.hotkeys.push_to_talk_down());
		if ptt_held {
			self.ptt_down = Some(std::time::Instant::now());
		} else if !ptt_usable {
			self.ptt_down = None;
		}
		let ptt_remaining = self.ptt_down.and_then(|down| {
			std::time::Duration::from_millis(u64::from(
				self.messaging.voice_extras.ptt_release_delay_ms,
			))
			.checked_sub(down.elapsed())
			.filter(|left| !left.is_zero())
		});
		if !ptt_held && let Some(left) = ptt_remaining {
			ctx.request_repaint_after(left);
		}
		self.messaging.voice_ptt_active = ptt_held || ptt_remaining.is_some();
		let ptt_options = if self.messaging.streamer_mode_active()
			&& self.messaging.streamer_mode.streamer_disable_sounds
		{
			model::notification_preferences::Device {
				disable_sounds: true,
				..self.messaging.notification_options
			}
		} else {
			self.messaging.notification_options
		};
		self.notification_runtime.ptt(
			self.messaging.voice_push_to_talk,
			!self.fixture_only
				&& !self.state.demo
				&& self.state.auth == AuthState::Authenticated
				&& self.state.voice.active.as_ref().is_some_and(|call| {
					matches!(
						call.phase,
						client_core::voice::Phase::Connected | client_core::voice::Phase::Waiting
					)
				}),
			self.messaging.voice_ptt_active,
			ptt_options,
			ctx,
		);
		self.messaging.voice_ptm_active = self.state.voice.active.is_some()
			&& (self.messaging.push_to_mute_down(ctx) || self.hotkeys.push_to_mute_down());
		if self.state.auth == AuthState::Authenticated || self.state.demo {
			self.poll_voice(ctx);
		} else {
			self.voice.stop();
		}
		gpu_video::flush();
		let hold_wake_lock = self.state.auth == AuthState::Authenticated
			&& !self.fixture_only
			&& self.state.voice.active.as_ref().is_some_and(|call| {
				call.phase != client_core::voice::Phase::Failed
					&& (matches!(
						call.phase,
						client_core::voice::Phase::Connected | client_core::voice::Phase::Waiting
					) || call.watching_any()
						|| call.camera || self.messaging.screen.sharing)
			});
		match (hold_wake_lock, self.wake_lock.is_some()) {
			(true, false) => {
				self.wake_lock = Some(platform::wake_lock::WakeLock::acquire(
					"Active voice or stream session in MashCord",
				));
			}
			(false, true) => {
				self.wake_lock = None;
			}
			_ => {}
		}
		self.sync_tray(ctx);
		self.sync_window_effects(ctx);
		self.sync_workspace_snapshot(ctx);
		if let Some(call) = &self.state.voice.active {
			let (voice_focused, target) =
				watch::voice_viewport_active(ctx, self.messaging.voice_popout_open);
			let (video_hidden, _) =
				watch::voice_video_visibility(ctx, self.messaging.voice_popout_open);
			if let Some(interval) =
				voice_heartbeat_interval(call.phase, voice_focused, !video_hidden)
			{
				ctx.request_repaint_after_for(interval, target);
			}
		}
		if self.gsync.swap(false, std::sync::atomic::Ordering::Relaxed) {
			self.messaging.gsync_detected = true;
		}
		let now = std::time::Instant::now();
		let active_media_or_animation = self.live_video_active()
			|| ui::design::animated_background_active(ctx)
			|| self.frame_metrics.sample.is_some();
		if active_media_or_animation {
			self.last_activity_at = now;
		}
		// Variable refresh rate displays follow the focused window's presents while interacting or
		// scrolling, then settle cleanly to 0 FPS after 1.5 s of idle so the GPU rests at 0%.
		let (input_focused, input_minimized, input_occluded) = ctx.input(|input| {
			(
				input.focused,
				input.viewport().minimized == Some(true),
				input.viewport().occluded == Some(true),
			)
		});
		if steady_refresh_should_repaint(
			self.messaging.steady_refresh_rate,
			self.window_focused && input_focused,
			input_minimized || self.tray_window.tray_minimized,
			self.window_occluded || input_occluded,
			self.last_activity_at,
			now,
			active_media_or_animation,
		) {
			let interval = (self.frame_period().unwrap_or(Duration::from_millis(16)) / 2)
				.max(Duration::from_millis(15));
			ctx.request_repaint_after(interval);
		}
	}
	fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
		let ctx = ui.ctx().clone();
		let title_bar_height = if self.login.is_some() {
			platform::LOGIN_HEADER_HEIGHT
		} else if self.state.user.is_some() && !self.native.open {
			ui::design::TITLE_BAR_HEIGHT
		} else {
			sign_in::SIGN_IN_HEADER_HEIGHT
		};
		self.tray_window.ui(&ctx);
		// Change native hints before drawing, so the clear color and panel alpha
		// agree for the whole frame. OS calls happen only when an effect changes.
		self.sync_window_effects(&ctx);
		let (close_requested, dropped) = ctx.input_mut(|input| {
			(
				input.viewport().close_requested(),
				std::mem::take(&mut input.raw.dropped_files),
			)
		});
		if !(self.login.is_none()
			&& self.state.user.is_some()
			&& !self.native.open
			&& self.messaging.is_media_fullscreen())
		{
			ui::design::paint_backdrop(&ctx);
		}
		// A history page loading while browsing must not refuse a paste or drop.
		let upload_allowed = self.state.user.is_some()
			&& !self.native.open
			&& self.state.gateway_connected
			&& self.state.freshness != model::Freshness::Unavailable;
		// A forum container carries its own attachment permission for a post's first message.
		let can_attach = self.state.selected.is_some_and(|channel| {
			self.state.can_attach(channel) || self.state.can_attach_post(channel)
		});
		if let Some(paste) = &self.clipboard
			&& let Some(result) = paste.poll()
		{
			if paste.generation == self.state.generation
				&& Some(paste.channel) == self.state.selected
				&& self.state.user.is_some()
				&& !self.native.open
				&& !self.messaging.has_edit_in(self.state.selected)
			{
				match result {
					Ok(clipboard::Content::Text(text))
						if upload_allowed && can_attach && {
							let draft = self
								.state
								.drafts
								.get(&paste.channel)
								.map_or("", String::as_str);
							model::message_options::content(draft).0.chars().count()
								+ text.chars().count() > self.state.content_limit()
						} =>
					{
						// Text that cannot fit one message is attached as `message.txt`, like Discord.
						if let Err(error) =
							discord_api::upload::Source::pasted_text(text).and_then(|source| {
								self.uploads.select_pasted(
									paste.generation,
									paste.channel,
									vec![source],
									self.runtime.handle(),
									&ctx,
								)
							}) {
							self.messaging.toasts.push(ui::design::Level::Error, error);
						}
					}
					Ok(clipboard::Content::Text(text)) => {
						self.messaging.pasted_text = Some((paste.channel, paste.target, text));
					}
					Ok(clipboard::Content::File(source)) if upload_allowed && can_attach => {
						if let Err(error) = self.uploads.select_pasted(
							paste.generation,
							paste.channel,
							source,
							self.runtime.handle(),
							&ctx,
						) {
							self.messaging.toasts.push(ui::design::Level::Error, error);
						}
					}
					Ok(clipboard::Content::File(..)) => self.messaging.toasts.push(
						ui::design::Level::Error,
						"Attaching files is unavailable here",
					),
					Err(error) => self.messaging.toasts.push(ui::design::Level::Error, error),
				}
			}
			self.clipboard = None;
		}
		if !can_attach {
			self.uploads.cancel();
		}
		let state = &self.state;
		let uploads_ready = state.user.is_some() && !self.native.open && state.gateway_connected;
		self.uploads.follow_conversation(
			state.generation,
			state.selected,
			uploads_ready,
			|channel| state.can_view(channel),
		);
		self.uploads.poll(
			self.state.generation,
			self.state.selected,
			uploads_ready,
			&ctx,
		);
		// A dismissed, expired or refused check releases the upload still waiting on it, so
		// its message is reported as not sent instead of holding the composer.
		if self.uploads.verifying().is_some_and(|nonce| {
			!self
				.state
				.pending
				.iter()
				.any(|p| p.nonce == nonce && p.delivery == Delivery::Sending)
		}) {
			self.uploads.cancel_transfer();
		}
		if let Some(command) = self.uploads.image_send(&mut self.state, can_attach)
			&& !self.state.demo
		{
			// Explicit artwork Send finishes asynchronously; retain its prepared thumbnails.
			self.messaging.attachment_previews = self.uploads.previews();
			self.messaging.attachment_files = self.uploads.staged_files();
			self.messaging.stage_pending_upload(&ctx, &command);
			if let Command::Send { channel, .. } = &command {
				self.messaging.draft_changes.push(*channel);
			}
			self.command(command);
		}
		// Move native handles once; never load dropped bytes on the rendering thread.
		if !dropped.is_empty() {
			if self.messaging.accepts_server_emoji_drops() {
				let paths: Vec<_> = dropped
					.into_iter()
					.take(11)
					.map(|file| file.path().to_path_buf())
					.collect();
				if !paths.is_empty() {
					self.messaging.queue_server_emoji_drop(paths);
				}
			} else if upload_allowed
				&& can_attach
				&& self.login.is_none()
				&& !self.confirming_close
				&& !self.confirming_logout
				&& !self.messaging.has_edit_in(self.state.selected)
				&& !self.downloads.is_active()
				&& let Some(channel) = self.state.selected
			{
				if let Err(error) = self.uploads.start_drop(
					self.state.generation,
					channel,
					self.runtime.handle(),
					&ctx,
					dropped,
				) {
					self.messaging.toasts.push(ui::design::Level::Error, error);
				}
			} else {
				self.messaging.toasts.push(
					ui::design::Level::Error,
					"File not attached; return to a connected conversation and drop it again",
				);
			}
		}
		// Offline fixtures may stage a synthetic attachment without any upload selection.
		let selection = self.uploads.selection();
		let selection_rev = self.uploads.selection_revision();
		if (!self.state.demo || selection.is_some())
			&& self.uploads_selection_synced != Some(selection_rev)
		{
			self.uploads_selection_synced = Some(selection_rev);
			if let Some((name, size)) = selection {
				if self
					.messaging
					.attachment
					.as_ref()
					.is_none_or(|(prev_name, prev_size)| prev_name != name || *prev_size != size)
				{
					self.messaging.attachment = Some((name.to_owned(), size));
				}
				self.messaging.attachment_previews = self.uploads.previews();
				self.messaging.attachment_files = self.uploads.staged_files();
			} else {
				if self.messaging.attachment.is_some() {
					self.messaging.attachment = None;
				}
				if !self.messaging.attachment_previews.is_empty() {
					self.messaging.attachment_previews.clear();
				}
				if !self.messaging.attachment_files.is_empty() {
					self.messaging.attachment_files.clear();
				}
			}
		}
		self.messaging
			.external_upload
			.progress(self.uploads.public_progress());
		if let Some(result) = self.uploads.take_public_result() {
			self.messaging.external_upload.complete(result);
		}
		self.messaging.upload_busy = self.uploads.busy() || self.clipboard.is_some();
		self.messaging.attach_busy = !self.uploads.accepting();
		self.messaging.attachment_loading = self.uploads.loading();
		if let Some(notice) = self.uploads.take_notice() {
			self.messaging.toasts.push(ui::design::Level::Error, notice);
		}
		if !self.state.demo {
			let (progress, sending) = self.uploads.transfer_progress();
			self.messaging.update_upload_progress(progress, sending);
		}
		if self.state.user.is_none() {
			self.downloads.cancel();
		}

		let download_status = match self.downloads.poll() {
			downloads::Status::Idle | downloads::Status::Choosing => String::new(),
			downloads::Status::Downloading { total: 0, .. } => "Loading image…".into(),
			downloads::Status::Downloading { received, total } => {
				format!("Downloading: {} / {} KiB", received / 1024, total / 1024)
			}
			downloads::Status::Saved | downloads::Status::Cancelled | downloads::Status::Copied => {
				String::new()
			}
			downloads::Status::Failed(error) => (*error).into(),
		};
		self.messaging.downloads().active = self.downloads.is_active();
		self.messaging.downloads().status = download_status;
		if close_requested && self.extensions.cleanup_pending() {
			self.extension_close_pending = true;
			ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
		}
		if self.extension_close_pending
			&& !self.extensions.cleanup_pending()
			&& (!self.confirming_close || self.close_approved)
		{
			self.extension_close_pending = false;
			ctx.send_viewport_cmd(egui::ViewportCommand::Close);
		}
		if close_requested {
			self.downloads.cancel();
		}
		if close_requested && self.downloads.is_active() {
			self.download_close_pending = true;
			ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
		}
		if self.download_close_pending
			&& !self.downloads.is_active()
			&& (!self.confirming_close || self.close_approved)
		{
			self.download_close_pending = false;
			ctx.send_viewport_cmd(egui::ViewportCommand::Close);
		}
		self.poll_avatars(&ctx);
		if let Some((scope, result)) = self.group_icon.poll(&self.state) {
			self.messaging.accept_group_icon(&ctx, scope, result);
		}
		if let Some((scope, result)) = self
			.create_server_icon
			.poll_scoped(self.state.generation, |_| true)
		{
			self.messaging
				.accept_create_server_icon(&ctx, scope, result);
		}
		if let Some((scope, result)) = self
			.profile_avatar
			.poll_scoped(self.state.generation, |user| {
				self.state.user.as_ref().is_some_and(|own| own.id == user)
			}) {
			self.messaging.accept_profile_picture(&ctx, scope, result);
		}
		if let Some((scope, result)) = self
			.profile_banner
			.poll_scoped(self.state.generation, |user| {
				self.state.user.as_ref().is_some_and(|own| own.id == user)
			}) {
			self.messaging.accept_profile_banner(&ctx, scope, result);
		}
		if let Some((scope, result)) = self.server_icon.poll_server(&self.state) {
			self.messaging.accept_server_icon(&ctx, scope, result);
		}
		if let Some((scope, result)) = self.server_banner.poll_scoped(self.state.generation, |id| {
			self.state.server_settings.guild == Some(id) && self.state.can_manage_guild(id)
		}) {
			self.messaging.accept_server_banner(&ctx, scope, result);
		}
		if let Some((scope, result)) = self.server_splash.poll_scoped(self.state.generation, |id| {
			self.state.server_settings.guild == Some(id) && self.state.can_manage_guild(id)
		}) {
			self.messaging.accept_server_splash(&ctx, scope, result);
		}
		if let Some((_, result)) = self.role_icon.poll_scoped(self.state.generation, |guild| {
			self.role_icon_scope.is_some_and(|scope| {
				scope.1 == guild
					&& self.state.server_admin.guild == Some(guild)
					&& self.state.can_edit_role_icon(guild, scope.2)
			})
		}) && let Some(scope) = self.role_icon_scope.take()
		{
			self.messaging.accept_server_role_icon(&ctx, scope, result);
		}

		if let Some((scope, result)) = self.emoji_upload.poll(self.state.generation, |guild| {
			self.state.server_admin.guild == Some(guild) && self.state.can_create_guild_emoji(guild)
		}) {
			self.messaging.accept_server_emojis(&ctx, scope, result);
		}
		if let Some((scope, result)) = self.sticker_upload.poll(self.state.generation, |guild| {
			self.state.server_admin.guild == Some(guild)
				&& self.state.can_create_guild_sticker(guild)
		}) {
			self.messaging.accept_server_sticker(&ctx, scope, result);
		}
		if let Some((scope, result)) = self.soundboard_upload.poll(self.state.generation, |guild| {
			self.state.can_create_soundboard(guild)
		}) {
			self.messaging.accept_server_soundboard(scope, result);
		}
		self.messaging.voice_available = true;
		if close_requested
			&& !self.close_approved
			&& !self.tray_window.system_close()
			&& ((self.state.demo && self.state.has_unsent())
				|| self
					.state
					.pending
					.iter()
					.any(|p| p.delivery != Delivery::Confirmed)
				|| self.messaging.has_edit()
				|| self.messaging.has_server_settings_changes()
				|| self.messaging.extensions.theme_editor_dirty()
				|| self.state.server_settings.pending
				|| self.state.server_admin.pending
				|| self.uploads.has_unsent()
				|| self.messaging.external_upload.has_unsent()
				|| self.forgetting
				|| self.messaging.startup_busy
				|| self.avatar_cleanup.is_some()
				|| self.cache_pending > 0
				|| self.cache_clears.pending()
				|| (!self.fixture_only
					&& !self.state.demo
					&& (self.messaging.custom_css.dirty_persist || self.css_saving))
				|| (!self.fixture_only && self.app_settings.state.needs_attention())
				|| (!self.fixture_only && self.reading.needs_attention())
				|| (!self.fixture_only && self.game_activity.needs_attention())
				|| (!self.fixture_only && self.tray_setting.needs_attention())
				|| self.cache_error)
		{
			ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
			self.confirming_close = true;
			self.confirming_logout = false;
			self.end_intent = SessionEnd::Logout;
		}
		if self.login.is_some() {
			let p = ui::design::palette(ui);
			egui::Panel::top("login-header")
				.exact_size(platform::LOGIN_HEADER_HEIGHT)
				.show_separator_line(false)
				.frame(
					egui::Frame::NONE
						.fill(ui::design::window_palette(ui).surface)
						.stroke(egui::Stroke::new(1.0, p.border))
						.inner_margin(egui::Margin::symmetric(16, 0)),
				)
				.show(ui, |ui| {
					ui.style_mut().interaction.selectable_labels = false;
					ui::design::window_drag(ui, ui.max_rect());
					ui.horizontal_centered(|ui| {
						ui.add_space(self.traffic_light_inset());
						let (rect, _) = ui.allocate_exact_size(
							egui::vec2(32.0, 32.0),
							egui::Sense::focusable_noninteractive(),
						);
						ui.painter().rect_filled(rect, 8, p.accent);
						ui::icons::paint(
							ui.painter(),
							ui::icons::Icon::MashCord,
							rect.shrink(7.0),
							p.accent_text,
						);
						ui.add_space(4.0);
						ui.vertical(|ui| {
							ui.spacing_mut().item_spacing.y = 1.0;
							ui.label(
								ui::design::semibold(
									ui,
									ui::i18n::translate("main-ui-sign-in-to-discord"),
									15.0,
								)
								.color(p.text_strong),
							);
							ui.label(
								egui::RichText::new(ui::i18n::translate(
									"main-ui-discord-com-temporary-login-window-passwords-and-2fa-never-leave",
								))
								.size(12.0)
								.color(p.muted),
							);
						});
						ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
							if !self.messaging.hide_title_bar {
								ui::design::window_controls(ui);
							}
							if ui
								.add(
									egui::Button::new(
										ui::design::medium(
											ui,
											ui::i18n::translate("main-ui-cancel"),
											13.0,
										)
										.color(p.text_strong),
									)
									.fill(p.raised)
									.stroke(egui::Stroke::new(1.0, p.border))
									.corner_radius(6)
									.min_size(egui::vec2(0.0, 32.0)),
								)
								.clicked()
							{
								self.login = None;
								self.state.auth = AuthState::Unauthenticated;
								self.state.status = "Disconnected";
							}
						});
					});
				});
			egui::CentralPanel::default()
				.frame(egui::Frame::NONE.fill(p.canvas))
				.show(ui, |ui| {
					ui.centered_and_justified(|ui| {
						ui.label(
							egui::RichText::new(ui::i18n::translate("main-ui-loading-discord-com"))
								.color(p.muted),
						);
					});
				});
			if let Some(login) = &self.login {
				login.resize(&self.window);
			}
		} else if self.state.user.is_some() && !self.native.open {
			self.messaging.storage_status = self.cache_status;
			self.messaging.notification_status = self.notifications.status().label();
			if self.app_settings.state.failed {
				self.messaging.notification_sound_status = "Could not save device notification settings. Changes apply only until restart.";
			}
			let mut commands = self.messaging.show(ui, &mut self.state);
			if std::mem::take(&mut self.messaging.tts_stop_requested) {
				platform::tts::stop();
			}
			for utterance in self.messaging.tts_speak_requests.drain(..) {
				if self.messaging.accessibility.tts_enabled {
					platform::tts::speak(&utterance, self.messaging.accessibility.tts_rate_percent);
				}
			}
			if let Some(action) = self.messaging.voice_record_action.take() {
				match action {
					ui::VoiceRecordAction::Start => {
						if self.voice_recorder.is_none() {
							match voice_recorder::VoiceRecorder::start(
								self.messaging.voice_input.as_deref(),
							) {
								Ok(recorder) => {
									self.voice_recorder = Some(recorder);
									self.messaging.voice_record_error = None;
								}
								Err(err) => {
									self.messaging.voice_record_error = Some(err);
									self.messaging.toasts.push(ui::design::Level::Error, err);
								}
							}
						}
					}
					ui::VoiceRecordAction::Cancel => {
						if let Some(recorder) = self.voice_recorder.take() {
							recorder.cancel();
						}
						self.messaging.voice_record_snapshot = None;
					}
					ui::VoiceRecordAction::StopAndSend => {
						self.messaging.voice_record_snapshot = None;
						if let Some(recorder) = self.voice_recorder.take() {
							match recorder.finish() {
								Ok(recorded) => {
									match discord_api::upload::Source::voice_message(
										recorded.ogg_bytes,
										recorded.duration_secs,
										recorded.waveform_b64,
									) {
										Ok(source) => {
											if let Some(channel) = self.state.selected
												&& !self.state.demo && self.state.can_attach(channel)
												&& self.connection.is_some() && let Some(command) =
												self.state.prepare_send_with_attachments(&[
													"voice-message.ogg",
												]) {
												let (progress, receive) =
													tokio::sync::watch::channel(
														discord_api::upload::Status::Preparing,
													);
												let (cancel, _) =
													tokio::sync::watch::channel(false);
												if self
													.uploads
													.begin_upload(receive, cancel.clone())
													.is_ok()
												{
													if let Command::Send { nonce, .. } = &command {
														self.uploads.sends(nonce);
													}
													let request = uploads::UploadRequest {
														command,
														source: vec![source],
														progress,
														cancel,
													};
													if let Err(err) = self
														.connection
														.as_ref()
														.unwrap()
														.uploads
														.try_send(request)
													{
														let req = err.into_inner();
														req.progress.send_replace(
															discord_api::upload::Status::Failed(
																"Upload queue full",
															),
														);
														self.state.command_rejected(req.command);
													}
												}
											}
										}
										Err(err) => {
											self.messaging
												.toasts
												.push(ui::design::Level::Error, err);
										}
									}
								}
								Err(err) => {
									self.messaging.toasts.push(ui::design::Level::Error, err);
								}
							}
						}
					}
				}
			}
			if let Some(recorder) = &self.voice_recorder {
				let snap = recorder.poll();
				self.messaging.voice_record_snapshot = Some(ui::VoiceRecordSnapshot {
					elapsed_secs: snap.elapsed_secs,
					live_level: snap.live_level,
					waveform_preview: snap.waveform_preview,
					capped: snap.capped,
				});
				ctx.request_repaint_after(Duration::from_millis(80));
				if snap.capped {
					self.messaging.voice_record_action = Some(ui::VoiceRecordAction::StopAndSend);
				}
			} else {
				self.messaging.voice_record_snapshot = None;
			}
			self.extensions.cancel_stale_message_events(&self.state);
			self.choose_interaction_files(&ctx);
			if let Some(command) = self.captcha.sync(
				&mut self.state,
				&mut self.messaging,
				&self.window,
				&ctx,
				!self.fixture_only && !self.confirming_close && !self.confirming_logout,
				self.api_proxy.borrow().as_ref(),
			) {
				commands.push(command);
			}
			let player = self.messaging.audio();
			if !player.seen
				|| player.active.is_none()
				|| (!self.state.demo && self.state.auth != AuthState::Authenticated)
			{
				self.audio.stop();
				player.stop();
			}
			if let Some(command) = player.command.take() {
				match command {
					ui::AudioCommand::Play(attachment) => {
						self.audio.volume(player.volume);
						self.audio.playback_speed(player.playback_speed);
						if let Err(error) = self.audio.start(
							attachment,
							self.runtime.handle(),
							&ctx,
							self.fixture_only || self.state.demo,
						) {
							player.state = ui::AudioState::Failed(error);
						}
					}
					ui::AudioCommand::Pause(paused) => self.audio.pause(paused),
					ui::AudioCommand::Seek(seconds) => {
						self.audio.seek(Duration::from_secs_f64(seconds))
					}
					ui::AudioCommand::Volume(volume) => self.audio.volume(volume),
					ui::AudioCommand::Speed(speed) => self.audio.playback_speed(speed),
					ui::AudioCommand::Stop => self.audio.stop(),
				}
			}
			self.audio_in_timeline =
				self.messaging
					.audio()
					.active
					.as_ref()
					.is_some_and(|(channel, id, attachment)| {
						audio_attachment_rendered(&self.state, *channel, *id, attachment)
					});
			let player = self.messaging.video();
			if self.state.demo
				&& let Some(pause) = self.demo_video_autoplay
				&& let Some(message) = self.state.timeline.get(model::Id(601))
				&& let Some(attachment) = message.attachments.first().cloned()
			{
				if player.active.is_none() {
					player.active = Some((message.channel, message.id, attachment.clone()));
					player.state = ui::VideoState::Loading;
					player.seen = true;
					player.command = Some(ui::VideoCommand::Play(attachment));
				} else if player.state == ui::VideoState::Playing && player.position > 1.0 {
					if pause {
						player.command = Some(ui::VideoCommand::Pause(true));
					}
					self.demo_video_autoplay = None;
				}
			}
			if !player.seen
				|| player.active.is_none()
				|| (!self.state.demo && self.state.auth != AuthState::Authenticated)
			{
				self.video.stop();
				player.stop();
			}
			if let Some(command) = player.command.take() {
				self.video.command(
					command,
					player,
					self.runtime.handle(),
					&ctx,
					self.fixture_only || self.state.demo,
				);
			}
			self.inline_video_playing = player.state == ui::VideoState::Playing;
			// Posters download attachments too, so they follow the playback session gate.
			if !self.state.demo && self.state.auth != AuthState::Authenticated {
				player.poster_queue.clear();
			} else if !player.poster_queue.is_empty() {
				let queue = std::mem::take(&mut player.poster_queue);
				self.video.posters(
					queue,
					player,
					self.runtime.handle(),
					&ctx,
					self.fixture_only || self.state.demo,
				);
			}
			self.notifications.set_enabled(
				self.messaging.notifications_enabled
					&& (!self.fixture_only || self.messaging.notification_test_available),
			);
			if std::mem::take(&mut self.messaging.notification_test_requested)
				&& self.messaging.notification_test_available
			{
				self.notifications.notify();
			}
			// Park or restore staged files after navigation without polling workers again.
			let state = &self.state;
			self.uploads.follow_conversation(
				state.generation,
				state.selected,
				state.user.is_some() && state.gateway_connected,
				|channel| state.can_view(channel),
			);
			if !self.state.selected.is_some_and(|channel| {
				self.state.can_attach(channel) || self.state.can_attach_post(channel)
			}) {
				self.uploads.cancel();
			}
			if let Some(index) = self.messaging.host_attachment_requested.take()
				&& let Some(channel) = self.state.selected
				&& self.state.can_send(channel)
				&& !self.uploads.busy()
				&& let Some(file) = self.messaging.attachment_files.get(index).cloned()
			{
				self.messaging.external_upload.open(
					self.state.generation,
					channel,
					index,
					self.uploads.public_selection_key(index),
					file.filename,
					file.bytes,
				);
			}
			if std::mem::take(&mut self.messaging.external_upload.cancel_requested) {
				self.uploads.cancel_public();
			}
			if let Some(ui::external_upload::Request {
				generation,
				channel,
				index,
				key,
				filename,
				bytes,
				host,
			}) = self.messaging.external_upload.request.take()
			{
				let result = if generation != self.state.generation
					|| self.state.selected != Some(channel)
					|| !self.state.can_send(channel)
				{
					Err(model::public_upload::Error::ConversationChanged)
				} else {
					self.uploads.start_external(
						index,
						key,
						generation,
						channel,
						&filename,
						bytes,
						host,
						self.runtime.handle(),
						&ctx,
						self.state.demo,
					)
				};
				if let Err(error) = result {
					self.messaging.external_upload.complete(Err(error));
				}
			}
			if let Some(edit) = self.messaging.attachment_edit_request.take()
				&& let Err(error) = self.uploads.edit_at(
					edit.index,
					&edit.filename,
					edit.spoiler,
					&edit.description,
				) && !self.state.demo
			{
				self.messaging.toasts.push(ui::design::Level::Error, error);
			}
			if let Some(index) = self.messaging.remove_attachment_index.take() {
				self.uploads.remove_at(index);
				if self.state.demo {
					self.messaging.attachment = None;
					self.messaging.attachment_files.clear();
					self.messaging.attachment_previews.clear();
				}
			}
			if std::mem::take(&mut self.messaging.remove_attachment_requested) {
				self.uploads.remove();
				self.messaging.attachment = None;
				self.messaging.attachment_files.clear();
				self.messaging.attachment_previews.clear();
			}
			if std::mem::take(&mut self.messaging.cancel_upload_requested) {
				// The timeline row cancels its own upload, not files loading for the next message.
				self.uploads.cancel_transfer();
			}
			if let Some((generation, channel, assets, draft)) =
				self.messaging.image_share_requested.take()
				&& generation == self.state.generation
				&& self.state.selected == Some(channel)
				&& self.state.can_send(channel)
				&& self.state.can_attach(channel)
				&& let Err(error) = self.uploads.start_image_share(
					self.state.generation,
					channel,
					(assets, draft),
					self.runtime.handle(),
					&ctx,
					self.state.demo,
				) {
				self.state.status = error;
			}
			if let Some(request) = self.messaging.attachment_paste_requested.take()
				&& let Some(channel) = self.state.selected
			{
				if self.clipboard.is_none() {
					self.clipboard = Some(clipboard::Paste::start(
						self.state.generation,
						channel,
						request,
						self.runtime.handle(),
						&ctx,
					));
				} else {
					self.messaging.toasts.push(
						ui::design::Level::Error,
						"Wait for the current paste to finish",
					);
				}
			}
			if std::mem::take(&mut self.messaging.attach_requested)
				&& let Some(channel) = self.state.selected
				&& (self.state.can_attach(channel) || self.state.can_attach_post(channel))
				&& let Err(error) = self.uploads.start_choose(
					self.state.generation,
					channel,
					self.runtime.handle(),
					&ctx,
					self.window.clone(),
				) {
				self.state.status = error;
			}
			if std::mem::take(&mut self.messaging.downloads().dismiss_requested) {
				self.downloads.dismiss();
			}
			if std::mem::take(&mut self.messaging.downloads().cancel_requested) {
				self.downloads.cancel();
			}
			if let Some((media, copy)) = self.messaging.downloads().embed_request.take()
				&& !self.state.demo
				&& !self.fixture_only
				&& let Err(error) = self.downloads.start_embed(
					media,
					copy,
					self.runtime.handle(),
					&ctx,
					self.window.clone(),
				) {
				self.state.status = error;
			}
			if let Some(attachment) = self.messaging.downloads().copy_request.take()
				&& !self.state.demo
				&& !self.fixture_only
				&& let Err(error) =
					self.downloads
						.start_copy(attachment, self.runtime.handle(), &ctx)
			{
				self.state.status = error;
			}
			if let Some(attachment) = self.messaging.downloads().request.take()
				&& !self.state.demo
				&& !self.fixture_only
				&& let Err(error) = self.downloads.start(
					attachment,
					self.runtime.handle(),
					&ctx,
					self.window.clone(),
				) {
				self.state.status = error;
			}

			if let Some(scope) = self.messaging.take_profile_picture_request() {
				let result = if scope.0 != self.state.generation
					|| !self
						.state
						.user
						.as_ref()
						.is_some_and(|own| own.id == scope.1)
				{
					Err("Sign in before changing your profile picture")
				} else {
					self.profile_avatar.start(
						scope,
						self.runtime.handle(),
						&ctx,
						self.window.clone(),
						"Choose profile picture",
						256,
					)
				};
				if let Err(error) = result {
					self.messaging
						.accept_profile_picture(&ctx, scope, Err(error));
				}
			}
			if let Some(scope) = self.messaging.take_profile_banner_request() {
				let result = if scope.0 != self.state.generation
					|| !self
						.state
						.user
						.as_ref()
						.is_some_and(|own| own.id == scope.1)
				{
					Err("Sign in before changing your profile banner")
				} else {
					self.profile_banner.start(
						scope,
						self.runtime.handle(),
						&ctx,
						self.window.clone(),
						"Choose profile banner",
					)
				};
				if let Err(error) = result {
					self.messaging
						.accept_profile_banner(&ctx, scope, Err(error));
				}
			}
			if let Some(scope) = self.messaging.take_group_icon_request() {
				let result = if scope.0 != self.state.generation || !self.state.is_group_dm(scope.1)
				{
					Err("This group is no longer available")
				} else {
					self.group_icon.start(
						scope,
						self.runtime.handle(),
						&ctx,
						self.window.clone(),
						"Choose group icon",
						256,
					)
				};
				if let Err(error) = result {
					self.messaging.accept_group_icon(&ctx, scope, Err(error));
				}
			}
			if let Some(scope) = self.messaging.take_create_server_icon_request() {
				let result = if scope.0 != self.state.generation || scope.1 != model::Id(0) {
					Err("This server draft is no longer available")
				} else {
					self.create_server_icon.start(
						scope,
						self.runtime.handle(),
						&ctx,
						self.window.clone(),
						"Choose server icon",
						256,
					)
				};
				if let Err(error) = result {
					self.messaging
						.accept_create_server_icon(&ctx, scope, Err(error));
				}
			}
			if let Some(scope) = self.messaging.take_server_role_icon_request() {
				let result = if scope.0 != self.state.generation
					|| !self.state.can_edit_role_icon(scope.1, scope.2)
				{
					Err("You can no longer change this role icon")
				} else {
					self.role_icon.start(
						(scope.0, scope.1, scope.3),
						self.runtime.handle(),
						&ctx,
						self.window.clone(),
						"Choose role icon",
						128,
					)
				};
				match result {
					Ok(()) => self.role_icon_scope = Some(scope),
					Err(error) => self
						.messaging
						.accept_server_role_icon(&ctx, scope, Err(error)),
				}
			}
			if let Some(scope) = self.messaging.take_server_icon_request() {
				let result =
					if scope.0 != self.state.generation || !self.state.can_manage_guild(scope.1) {
						Err("You can no longer manage this server")
					} else {
						self.server_icon.start(
							scope,
							self.runtime.handle(),
							&ctx,
							self.window.clone(),
							"Choose server icon",
							512,
						)
					};
				if let Err(error) = result {
					self.messaging.accept_server_icon(&ctx, scope, Err(error));
				}
			}
			if let Some(scope) = self.messaging.take_server_banner_request() {
				let result =
					if scope.0 != self.state.generation || !self.state.can_manage_guild(scope.1) {
						Err("You can no longer manage this server")
					} else {
						self.server_banner.start(
							scope,
							self.runtime.handle(),
							&ctx,
							self.window.clone(),
							"Choose server banner",
						)
					};
				if let Err(error) = result {
					self.messaging.accept_server_banner(&ctx, scope, Err(error));
				}
			}
			if let Some(scope) = self.messaging.take_server_splash_request() {
				let result =
					if scope.0 != self.state.generation || !self.state.can_manage_guild(scope.1) {
						Err("You can no longer manage this server")
					} else {
						self.server_splash.start(
							scope,
							self.runtime.handle(),
							&ctx,
							self.window.clone(),
							"Choose server invite background",
						)
					};
				if let Err(error) = result {
					self.messaging.accept_server_splash(&ctx, scope, Err(error));
				}
			}
			if let Some((generation, guild, request, paths)) =
				self.messaging.take_server_emoji_request()
			{
				let scope = (generation, guild, request);
				let result = if generation != self.state.generation
					|| !self.state.can_create_guild_emoji(guild)
				{
					Err("You can no longer upload emoji to this server")
				} else {
					self.emoji_upload.start(
						scope,
						paths,
						self.runtime.handle(),
						&ctx,
						self.window.clone(),
					)
				};
				if let Err(error) = result {
					self.messaging.accept_server_emojis(&ctx, scope, Err(error));
				}
			}
			if let Some((generation, guild, request)) = self.messaging.take_server_sticker_request()
			{
				let scope = (generation, guild, request);
				let result = if generation != self.state.generation
					|| !self.state.can_create_guild_sticker(guild)
				{
					Err("You can no longer upload stickers to this server")
				} else {
					self.sticker_upload.start(
						scope,
						self.runtime.handle(),
						&ctx,
						self.window.clone(),
					)
				};
				if let Err(error) = result {
					self.messaging
						.accept_server_sticker(&ctx, scope, Err(error));
				}
			}
			if let Some((generation, guild, request)) =
				self.messaging.take_server_soundboard_request()
			{
				let scope = (generation, guild, request);
				let result = if generation != self.state.generation
					|| !self.state.can_create_soundboard(guild)
				{
					Err("You can no longer upload soundboard sounds to this server")
				} else {
					self.soundboard_upload.start(
						scope,
						self.runtime.handle(),
						&ctx,
						self.window.clone(),
					)
				};
				if let Err(error) = result {
					self.messaging.accept_server_soundboard(scope, Err(error));
				}
			}
			if let Some((sound_id, volume)) = self.messaging.take_soundboard_preview()
				&& let Err(error) = self.audio.start_soundboard(
					sound_id,
					volume,
					self.runtime.handle(),
					&ctx,
					self.state.demo,
				) {
				self.messaging.toasts.push(ui::design::Level::Error, error);
			}
			if let Some(worker) = &self.avatars {
				for key in self.messaging.take_avatar_requests() {
					if !worker.request(key.clone()) {
						self.messaging.accept_avatar(&ctx, key, None);
					}
				}
			}
			// Idle frames are freed, and stalled image placeholders give way to fallback art, on a
			// pass, so an otherwise idle window wakes once for them.
			if let Some(at) = self.messaging.avatar_release_at() {
				ctx.request_repaint_after(
					at.saturating_duration_since(std::time::Instant::now())
						.max(Duration::from_millis(50)),
				);
			}
			let retry_saved = std::mem::take(&mut self.messaging.retry_saved_session_requested);
			let sign_in_again = std::mem::take(&mut self.messaging.sign_in_again_requested);
			let reconnect = std::mem::take(&mut self.messaging.reconnect_requested);
			if retry_saved || sign_in_again || reconnect {
				let clear_device_after_block = self.state.status == Failure::ServiceBlocked.label()
					|| self
						.last_stop
						.as_ref()
						.is_some_and(|stop| stop.reason == Failure::ServiceBlocked.label());
				if retry_saved {
					if !self.retry_saved_session(true, &ctx) {
						self.open_native_sign_in(clear_device_after_block, &ctx);
					}
				} else if sign_in_again {
					self.open_native_sign_in(clear_device_after_block, &ctx);
				} else if self.state.auth == AuthState::Authenticated {
					if let Some(connection) = &self.connection {
						connection.reconnect();
						self.state.status = "Reconnecting to Discord…";
					}
				} else if !matches!(self.state.auth, AuthState::Expired | AuthState::Challenged)
					&& self.retry_saved_session(clear_device_after_block, &ctx)
				{
					// Reconnecting directly with the saved token (no incognito login popup).
				} else {
					self.open_native_sign_in(clear_device_after_block, &ctx);
				}
			}
			let draft_changes = std::mem::take(&mut self.messaging.draft_changes);
			for channel in draft_changes {
				let content = recovery_draft(&self.state, channel);
				self.queue_cache(cache::Operation::SaveDraft { channel, content });
			}
			if self.messaging.clear_cache_requested {
				self.messaging.clear_cache_requested = false;
				self.state.clear_cached_history();
				self.clear_avatars(&ctx);
				self.queue_cache(cache::Operation::ClearHistory);
			}
			if let Some(command) = self.state.take_gif_favorites_command() {
				commands.push(command);
			}
			let now = std::time::Instant::now();
			if let Some(command) = self.state.take_emoji_frecency_command(now) {
				commands.push(command);
			} else if let Some(due) = self.state.emoji_frecency_due()
				&& due > now
			{
				// A save blocked past its time waits for the event that unblocks it.
				ctx.request_repaint_after(due - now);
			}
			commands.extend(self.state.take_preload_retries());
			for command in commands {
				self.command(command);
			}
			// A click that adopted a hover preload sends no request of its own.
			self.load_cached_history();
			if self.messaging.logout_requested {
				self.messaging.logout_requested = false;
				self.request_session_end(&ctx, SessionEnd::Logout);
			}
		} else {
			self.sign_in_screen(ui);
		}
		// Outside the signed-in branch so leaving an account still restores the window mode.
		let video = self.messaging.video().take_fullscreen_request();
		let voice = self.messaging.take_voice_fullscreen_request();
		for fullscreen in [video, voice].into_iter().flatten() {
			self.window.set_fullscreen(
				fullscreen
					.then(|| winit::window::Fullscreen::Borderless(self.window.current_monitor())),
			);
		}
		#[cfg(feature = "demo")]
		if let Some(diagnostic) = &self.rendering_demo {
			diagnostic.show(&ctx, &self.window);
		}
		let appearance = ctx.options(|options| options.theme_preference);
		#[cfg(target_os = "linux")]
		{
			let undecorated =
				self.messaging.hide_window_decorations || self.messaging.custom_title_bar;
			if self.window.is_decorated() == undecorated {
				self.window.set_decorations(!undecorated);
			}
		}
		#[cfg(target_os = "windows")]
		if self.window.is_decorated() != self.messaging.hide_title_bar {
			self.window.set_decorations(self.messaging.hide_title_bar);
			align_undecorated_surface(&self.window);
		}
		#[cfg(target_os = "macos")]
		if let Err(error) =
			platform::window::set_native_title_bar(&self.window, self.messaging.hide_title_bar)
		{
			self.messaging.hide_title_bar = false;
			self.state.status = error;
		}
		if !self.messaging.hide_title_bar {
			frame.set_traffic_lights_position(&ctx, egui::Rangef::new(0.0, title_bar_height), 12.0);
		}
		self.sync_customization(&ctx);
		self.save_app_preferences();
		self.messaging.updates_save_failed = self.app_settings.state.failed;
		self.save_reading_preferences(&ctx);
		self.save_power_modules();
		self.sync_local_notifications();
		self.sync_message_logger();
		self.sync_bookmarks();
		self.sync_own_presence(&ctx);
		self.sync_game_activity(&ctx);
		let offline = self.fixture_only || self.state.demo;
		self.game_mentions
			.sync(&mut self.state, &self.runtime, &ctx, offline);
		self.startup.sync(
			&ctx,
			&self.runtime,
			&mut self.messaging,
			self.fixture_only || self.state.demo,
		);
		if appearance != self.appearance {
			self.appearance = appearance;
			self.appearance_changed = true;
			let preference = match appearance {
				egui::ThemePreference::System => local_store::Appearance::System,
				egui::ThemePreference::Light => local_store::Appearance::Light,
				egui::ThemePreference::Dark => local_store::Appearance::Dark,
			};
			self.queue_cache_for(model::Id(0), cache::Operation::SaveAppearance(preference));
		}
		if std::mem::take(&mut self.state.gifs.favorites_changed) {
			let favorites = self.state.gifs.favorites.clone();
			self.queue_cache(cache::Operation::SaveGifFavorites(favorites));
		}
		if !self.fixture_only
			&& !self.state.demo
			&& let Some(user) = &self.state.user
		{
			self.cache_pending += usize::from(queue_channel_preferences(
				self.cache.as_ref(),
				&mut self.messaging,
				self.state.generation,
				user.id,
			));
		}
		if self.messaging.channel_preferences_changed
			&& !self.messaging.channel_preferences_save_pending
		{
			self.messaging.channel_preferences_changed = false;
			if !self.state.demo && !self.fixture_only {
				self.messaging.channel_preferences_save_pending =
					self.queue_cache(cache::Operation::SaveChannelPreferences(
						self.messaging.channel_preferences.clone(),
					));
				self.messaging.channel_preferences_status =
					if self.messaging.channel_preferences_save_pending {
						""
					} else {
						"Could not save channel preferences."
					};
			}
		}
		if let Some(variant) = self.messaging.theme_variant_changed.take() {
			self.variant_changed = true;
			let key = (variant != ui::design::Variant::Standard).then(|| variant.key().to_owned());
			self.queue_cache_for(model::Id(0), cache::Operation::SaveThemeVariant(key));
		}
		let switch = self.messaging.switch_account_requested.take();
		let add = std::mem::take(&mut self.messaging.add_account_requested);
		let forget = self.messaging.forget_account_requested.take();
		// Fixture builds render the switcher for captures but never end their offline session.
		if !self.fixture_only {
			if let Some(account) = switch
				&& self
					.state
					.user
					.as_ref()
					.is_none_or(|user| user.id != account)
			{
				if self.state.user.is_none() && self.connection.is_none() && self.login.is_none() {
					self.begin_switch(account);
				} else {
					self.request_session_end(&ctx, SessionEnd::Switch(account));
				}
			}
			if add {
				self.request_session_end(&ctx, SessionEnd::Add);
			}
			if let Some(account) = forget {
				self.confirming_forget = Some(account);
			}
		}
		self.sync_account_roster();
		self.confirm_forget_dialog(&ctx);
		if self.confirming_close || self.confirming_logout {
			let public_upload_note = self
				.messaging
				.external_upload
				.has_unsent()
				.then(|| ui::i18n::translate("public-upload-leave"));
			let mut notes: Vec<&str> = Vec::new();
			if let Some(note) = public_upload_note.as_deref() {
				notes.push(note);
			}
			if self.messaging.extensions.theme_editor_dirty() {
				notes.push("Unsaved theme changes will be discarded.");
			}
			if self.forgetting {
				notes.push("Wait for saved-login removal to finish.");
			}
			if self.extensions.cleanup_pending() {
				notes.push("Removing extension data before closing.");
			}
			if self.cache_clears.pending() {
				notes.push(
					"Cached history cleanup is pending; closing now may leave deleted messages on disk.",
				);
			}
			if !self.fixture_only {
				for (needs, status) in [
					(
						self.app_settings.state.needs_attention(),
						self.app_settings.state.status(),
					),
					(self.reading.needs_attention(), self.reading.status()),
					(
						self.game_activity.needs_attention(),
						self.game_activity.status(),
					),
					(
						self.tray_setting.needs_attention(),
						self.tray_setting.status(),
					),
				] {
					if needs {
						notes.push(status);
					}
				}
				if !self.state.demo && (self.messaging.custom_css.dirty_persist || self.css_saving)
				{
					notes.push("Unsaved Custom CSS changes are still being written.");
				}
			}
			let mut confirm = ui::dialog::Confirm::new(
				"leave-session",
				if self.confirming_logout && !self.end_intent.forgets() {
					"Leave this account?"
				} else {
					"Leave this session?"
				},
				if self.confirming_logout && !self.end_intent.forgets() {
					"Saved text drafts survive the switch; selected files must be reselected. This account stays in the switcher."
				} else {
					"Saved text drafts survive exit; selected files must be reselected. Logging out removes local account data."
				},
			)
			.danger()
			.confirm_label("Discard and Continue")
			.cancel_label("Keep Working")
			.enabled(!self.forgetting);
			if !notes.is_empty() {
				confirm = confirm.note(ui::dialog::Level::Warning, notes.join("\n"));
			}
			match confirm.show(&ctx) {
				Some(ui::dialog::Choice::Confirmed) => {
					if self.confirming_close {
						self.confirming_close = false;
						self.close_approved = true;
						self.uploads.cancel();
						if self.downloads.is_active() {
							self.downloads.cancel();
							self.download_close_pending = true;
						} else {
							ctx.send_viewport_cmd(egui::ViewportCommand::Close);
						}
					} else {
						let intent = self.end_intent;
						self.finish_session_end(&ctx, intent);
					}
				}
				Some(ui::dialog::Choice::Cancelled) => {
					self.updater.cancel_restart();
					self.confirming_close = false;
					self.tray_window.cancel_quit();
					self.extension_close_pending = false;
					self.confirming_logout = false;
					self.end_intent = SessionEnd::Logout;
					self.download_close_pending = false;
				}
				None => {}
			}
		}
		ui::design::window_resize_if(
			&ctx,
			cfg!(target_os = "windows") || self.messaging.uses_custom_title_bar(),
		);
		#[cfg(target_os = "linux")]
		self.round_window_corners(&ctx, frame);
		self.frame_metrics.reflows = self.messaging.timeline_reflows();
		self.frame_metrics.finish();
	}
}

fn poll_oneshot<T>(slot: &mut Option<std::sync::mpsc::Receiver<T>>) -> Option<Result<T, ()>> {
	match slot.as_ref()?.try_recv() {
		Ok(value) => {
			*slot = None;
			Some(Ok(value))
		}
		Err(std::sync::mpsc::TryRecvError::Empty) => None,
		Err(std::sync::mpsc::TryRecvError::Disconnected) => {
			*slot = None;
			Some(Err(()))
		}
	}
}

/// Decodes a bounded read as UTF-8, trimming an incomplete trailing multi-byte sequence only
/// when the buffer hit `limit` (a valid UTF-8 file cut mid-codepoint by `Read::take`).
fn decode_bounded_utf8(buf: Vec<u8>, limit: usize) -> Result<String, ()> {
	match String::from_utf8(buf) {
		Ok(text) => Ok(text),
		Err(err) if err.utf8_error().error_len().is_none() && err.as_bytes().len() == limit => {
			let valid = err.utf8_error().valid_up_to();
			let mut bytes = err.into_bytes();
			bytes.truncate(valid);
			String::from_utf8(bytes).map_err(|_| ())
		}
		Err(_) => Err(()),
	}
}

/// Holds encrypted logins inside the private .MashCord/tokens directory.
fn plaintext_login_dir() -> Option<std::path::PathBuf> {
	local_store::data_dir().ok().map(|root| root.join("tokens"))
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn minimizing_keeps_attachment_audio_playing() {
		use MediaStop::{Everything, Nothing, VideoOnly};
		// A signed-in session keeps audio through minimize; video has no audience.
		assert_eq!(media_stop(true, false, true), VideoOnly);
		assert_eq!(media_stop(true, false, false), Nothing);
		// Hiding to the tray, closing and sign-out still end every player.
		assert_eq!(media_stop(true, true, false), Everything);
		assert_eq!(media_stop(false, false, true), Everything);
	}
	#[test]
	fn deleted_audio_keeps_playing_only_while_its_card_is_retained() {
		let mut state = test_support::audio_demo_state();
		let channel = state.selected.unwrap();
		let cards: Vec<_> = state
			.timeline
			.iter()
			.filter(|message| !message.attachments.is_empty())
			.cloned()
			.collect();
		let message = cards[0].id;
		let attachment = cards[0].attachments[0].clone();
		let other = cards[1].attachments[0].clone();
		assert!(audio_attachment_rendered(
			&state,
			channel,
			message,
			&attachment
		));
		// Another message's attachment never keeps the player alive.
		assert!(!audio_attachment_rendered(&state, channel, message, &other));
		// A retained deleted message keeps its card, so playback continues.
		state.set_preserve_deleted_messages(true);
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Delete {
				channel,
				id: message,
			},
		});
		assert!(state.timeline.is_deleted(message));
		assert!(audio_attachment_rendered(
			&state,
			channel,
			message,
			&attachment
		));
		// Dropping the retained payload removes the card with it.
		state.set_preserve_deleted_messages(false);
		assert!(!audio_attachment_rendered(
			&state,
			channel,
			message,
			&attachment
		));
	}
	#[cfg(feature = "demo")]
	#[test]
	fn group_demo_loads_history_before_observing_typing() {
		let mut state = test_support::demo_state();
		select_demo_group(&mut state);
		assert_eq!(state.selected, Some(model::Id(29)));
		assert!(
			!state.history_pending,
			"group fixture must finish its history request"
		);
		assert!(state.timeline.iter().next().is_some());
		let now = std::time::Instant::now();
		let wall = std::time::SystemTime::now();
		state.observe_typing_at(
			client_core::typing::Signal {
				channel: model::Id(29),
				user: model::Id(2),
				timestamp: wall
					.duration_since(std::time::UNIX_EPOCH)
					.unwrap()
					.as_secs(),
			},
			wall,
			now,
		);
		assert_eq!(
			state.typing_users(now).collect::<Vec<_>>(),
			vec![model::Id(2)]
		);
	}
	#[test]
	fn frame_sample_is_bounded_demo_only_and_excludes_warmup() {
		for (demo, value) in [
			(false, "=8,15"),
			(true, "=0,15"),
			(true, "=8,0"),
			(true, "=601,15"),
			(true, "=8,601"),
			(true, "=8,15,1"),
			(true, "=8.5,15"),
			(true, ""),
		] {
			assert!(parse_frame_sample(demo, value).is_err());
		}
		let durations = parse_frame_sample(true, "=8,15").unwrap();
		let mut metrics = FrameMetrics::new(Some(durations));
		let ready = metrics.sample.as_ref().unwrap().ready;
		assert!(!metrics.sample_active_at(ready - Duration::from_secs(1)));
		assert_eq!(metrics.frames, 0);
		assert!(metrics.sample_active_at(ready));
		assert!(metrics.sample_active_at(ready + Duration::from_secs(14)));
		assert!(!metrics.sample_active_at(ready + Duration::from_secs(15)));
		assert!(!metrics.sample_active_at(ready + Duration::from_secs(16)));
		assert!(metrics.sample.as_ref().unwrap().complete);
	}
	#[test]
	fn disk_cache_does_not_replace_resident_previews_or_deleted_positions() {
		for deleted in [false, true] {
			let mut state = test_support::demo_state();
			let alpha = state.selected.unwrap();
			let beta = model::Id(900);
			let mut other = state
				.channels
				.iter()
				.find(|c| c.id == alpha)
				.unwrap()
				.clone();
			other.id = beta;
			other.guild = None;
			other.kind = 1;
			state.channels.push(other);
			state.timeline.clear();
			state
				.timeline
				.insert(test_support::message(1001, alpha), false, false)
				.unwrap();
			if deleted {
				state.timeline.delete(model::Id(1001)).unwrap();
			}
			state.select(beta).unwrap();
			state.apply(Envelope {
				generation: state.generation,
				event: Event::History {
					channel: beta,
					request: state.request,
					older: false,
					messages: vec![test_support::message(1002, beta)],
				},
			});
			state.select(alpha).unwrap();
			let request = state.request;
			assert_eq!(state.timeline.row_count(), 1);
			assert!(!wants_cached_history(&state, alpha, request));
			hydrate_cached_history(
				&mut state,
				alpha,
				request,
				vec![test_support::message(1003, alpha)],
				false,
			);
			assert_eq!(
				state.timeline.row_ids().collect::<Vec<_>>(),
				[model::Id(1001)]
			);
			assert_eq!(state.timeline.is_empty(), deleted);
			assert_eq!(state.freshness, model::Freshness::Loading);
			state.clear_cached_history();
			assert_eq!(
				state.timeline.row_count(),
				1,
				"Clear keeps the displayed conversation"
			);
			state.select(beta).unwrap();
			assert_eq!(
				state.timeline.row_count(),
				0,
				"Cleared dormant windows cannot return"
			);
			assert!(wants_cached_history(&state, beta, state.request));
		}
	}
	#[test]
	fn delayed_cache_results_cannot_hydrate_after_a_known_deletion() {
		let mut state = test_support::demo_state();
		let channel = state.selected.unwrap();
		state.timeline.clear();
		state.history(None);
		let request = state.request;
		let safety = cache::HistorySafety::default();
		let outcome = |epoch| cache::Outcome::Channel {
			channel,
			request,
			start: false,
			epoch,
			messages: vec![test_support::message(1000, channel)],
		};
		let old_epoch = safety.epoch();
		safety.invalidate();
		hydrate_cache_result(&mut state, &safety, outcome(old_epoch));
		assert!(state.timeline.is_empty());
		safety.block();
		hydrate_cache_result(&mut state, &safety, outcome(safety.epoch()));
		assert!(state.timeline.is_empty());
		safety.cleared();
		hydrate_cache_result(&mut state, &safety, outcome(safety.epoch()));
		assert_eq!(state.timeline.len(), 1);
	}

	#[test]
	fn an_adopted_preload_page_is_saved_like_the_clicks_own() {
		let mut state = test_support::demo_state();
		state.demo = false;
		state.auth = AuthState::Authenticated;
		state.gateway_connected = true;
		let channel = model::Id(21);
		state.observe_last_message(channel, model::Id(2_000));
		let Some(Command::Prefetch(preload)) =
			state.preload_conversation(None, Some(channel), std::time::Instant::now())
		else {
			panic!("pressed conversation preloads");
		};
		let Command::History { request, .. } = *preload else {
			panic!()
		};
		assert!(
			state.select(channel).is_none(),
			"the click adopts the preload"
		);
		let page = |request| Event::History {
			channel,
			request,
			older: false,
			messages: vec![],
		};
		assert!(changes_active_history(&state, &page(request)));
		assert!(!changes_active_history(&state, &page(request ^ 1)));
	}
	#[test]
	fn cached_history_requires_current_readable_navigation_and_pending_request() {
		let mut state = test_support::demo_state();
		let channel = state.selected.unwrap();
		state.timeline.clear();
		state.history(None);
		let request = state.request;
		hydrate_cached_history(
			&mut state,
			channel,
			request,
			vec![test_support::message(1000, channel)],
			false,
		);
		assert_eq!(state.timeline.len(), 1);
		assert_eq!(state.freshness, model::Freshness::Loading);
		state.timeline.clear();
		let permissions = state.permissions.clone();
		state.permissions.channels.remove(&channel);
		state.permissions.clear_cache();
		assert!(!state.can_read_history(channel));
		hydrate_cached_history(
			&mut state,
			channel,
			request,
			vec![test_support::message(1000, channel)],
			false,
		);
		assert!(
			state.timeline.is_empty(),
			"Loaded navigation alone does not authorize cached history"
		);
		state.permissions = permissions;
		for invalid in [
			vec![test_support::message(1001, model::Id(999))],
			vec![test_support::message(1002, channel)],
		] {
			hydrate_cached_history(&mut state, channel, request.wrapping_sub(1), invalid, false);
			assert!(state.timeline.is_empty());
		}
		hydrate_cached_history(
			&mut state,
			channel,
			request,
			vec![test_support::message(1001, model::Id(999))],
			false,
		);
		assert!(state.timeline.is_empty());
		state.history_pending = false;
		hydrate_cached_history(
			&mut state,
			channel,
			request,
			vec![test_support::message(1000, channel)],
			false,
		);
		assert!(state.timeline.is_empty());
		state.history_pending = true;
		let mut channels = state.channels.clone();
		channels.retain(|c| c.id != channel);
		state.apply(Envelope {
			generation: state.generation,
			event: Event::Ready {
				user: state.user.clone().unwrap(),
				guilds: state.guilds.clone(),
				permissions: test_support::permission_snapshot(&state),
				channels,
			},
		});
		hydrate_cached_history(
			&mut state,
			channel,
			request,
			vec![test_support::message(1000, channel)],
			false,
		);
		assert!(state.timeline.is_empty());
		// Even an inconsistent queued-cache admission state cannot bypass current navigation.
		state.selected = Some(channel);
		state.request = request;
		state.freshness = model::Freshness::Loading;
		state.history_pending = true;
		hydrate_cached_history(
			&mut state,
			channel,
			request,
			vec![test_support::message(1000, channel)],
			false,
		);
		assert!(state.timeline.is_empty());
		let mut restored = test_support::demo_state()
			.channels
			.into_iter()
			.find(|c| c.id == channel)
			.unwrap();
		restored.kind = 4; // Categories do not support text; voice channels do.
		state.channels.push(restored);
		hydrate_cached_history(
			&mut state,
			channel,
			request,
			vec![test_support::message(1000, channel)],
			false,
		);
		assert!(state.timeline.is_empty());
	}
	#[test]
	fn attachment_sends_stay_allowed_while_the_latest_page_reloads() {
		let mut state = test_support::demo_state();
		state.demo = false;
		let channel = state.selected.unwrap();
		assert!(attachment_send_allowed(&state, channel));
		// Send from older history jumps to the latest page before the upload dispatches.
		state.history(None);
		assert_eq!(state.freshness, model::Freshness::Loading);
		assert!(attachment_send_allowed(&state, channel));
		state.gateway_connected = false;
		assert!(!attachment_send_allowed(&state, channel));
		state.gateway_connected = true;
		state.freshness = model::Freshness::Unavailable;
		assert!(!attachment_send_allowed(&state, channel));
		state.freshness = model::Freshness::Fresh;
		state.selected = None;
		assert!(!attachment_send_allowed(&state, channel));
	}
	#[test]
	fn correlated_confirmation_preserves_other_pending_text_and_ignores_unrelated_events() {
		let mut state = test_support::demo_state();
		let channel = state.selected.unwrap();
		state.drafts.insert(channel, "first pending draft".into());
		let Command::Send { nonce, .. } = state.prepare_send().unwrap() else {
			panic!()
		};
		state.drafts.insert(channel, "second pending draft".into());
		state.prepare_send().unwrap();
		let mut message = test_support::message(1000, channel);
		message.author = state.user.clone().unwrap();
		message.nonce = Some(nonce.clone());
		let mut foreign = message.clone();
		foreign.author.id = model::Id(999);
		assert!(confirmed_recovery_channel(&state, &Event::Message(foreign)).is_none());
		let confirmation = Event::SendResult {
			nonce,
			result: Ok(message),
		};
		assert_eq!(
			confirmed_recovery_channel(&state, &confirmation),
			Some(channel)
		);
		state.apply(Envelope {
			generation: state.generation,
			event: confirmation,
		});
		assert_eq!(recovery_draft(&state, channel), "second pending draft");
		state.drafts.insert(channel, String::new());
		assert_eq!(recovery_draft(&state, channel), "second pending draft");
		state.drafts.insert(channel, "new unsent edit".into());
		assert_eq!(recovery_draft(&state, channel), "new unsent edit");
		assert!(!changes_active_history(
			&state,
			&Event::Message(test_support::message(1001, model::Id(999)))
		));
		assert!(!changes_active_history(
			&state,
			&Event::History {
				channel,
				request: state.request.wrapping_sub(1),
				older: false,
				messages: vec![]
			}
		));
		assert!(changes_active_history(
			&state,
			&Event::DeleteBulk {
				channel,
				ids: vec![model::Id(1000)]
			}
		));
	}
	#[test]
	fn access_candidates_cover_deleted_servers_declined_requests_and_admin_role_changes() {
		let state = test_support::demo_state();
		let guild = state.guilds[0].id;
		let dm = state
			.channels
			.iter()
			.find(|c| c.guild.is_none() && c.supports_text())
			.unwrap()
			.id;
		let guild_channels: Vec<_> = state
			.channels
			.iter()
			.filter(|c| c.guild == Some(guild) && c.supports_text())
			.map(|c| c.id)
			.collect();
		assert!(!guild_channels.is_empty());
		assert_eq!(
			access_candidates(
				&state,
				&Event::ServerAction(client_core::server_actions::Event::Written {
					action: client_core::server_actions::Action::Delete(guild),
					request: 1,
					result: Ok(None),
				}),
			),
			guild_channels
		);
		assert_eq!(
			access_candidates(
				&state,
				&Event::UserAction(client_core::user_actions::Event::Written {
					action: client_core::user_actions::Action::MessageRequest {
						channel: dm,
						accept: false,
					},
					request: 1,
					result: Ok(()),
				}),
			),
			vec![dm]
		);
		assert!(
			access_candidates(
				&state,
				&Event::UserAction(client_core::user_actions::Event::Written {
					action: client_core::user_actions::Action::MessageRequest {
						channel: dm,
						accept: true,
					},
					request: 1,
					result: Ok(()),
				}),
			)
			.is_empty()
		);
		assert_eq!(
			access_candidates(
				&state,
				&Event::ServerAdmin(client_core::server_admin::Event {
					guild,
					request: 1,
					result: Ok(model::server_admin::Result::Roles(
						model::server_roles::Result::Catalog {
							catalog: model::server_roles::Catalog {
								guild,
								items: Vec::new(),
								features: Vec::new(),
							},
							selected: None,
						}
					)),
				}),
			),
			guild_channels
		);
	}
	#[test]
	fn decode_bounded_utf8_trims_trailing_multibyte_cut_only_at_limit() {
		// "aé" is [0x61, 0xc3, 0xa9]; cutting to 2 bytes at limit=2 trims the partial 'é'.
		assert_eq!(decode_bounded_utf8(vec![b'a', 0xc3], 2), Ok("a".into()));
		// An incomplete sequence before hitting the limit is genuinely malformed UTF-8.
		assert!(decode_bounded_utf8(vec![b'a', 0xc3], 4).is_err());
		// Invalid bytes in the middle are always rejected even when hitting the limit.
		assert!(decode_bounded_utf8(vec![0xff, b'a'], 2).is_err());
	}

	#[test]
	fn windows_backdrop_suspends_on_video_animation_call_steady_unfocused_and_occluded() {
		let idle_focused = WindowsBackdropInputs {
			window_focused: true,
			..Default::default()
		};
		assert!(!should_suspend_windows_backdrop(idle_focused));
		assert!(should_suspend_windows_backdrop(WindowsBackdropInputs {
			live_video: true,
			..idle_focused
		}));
		assert!(should_suspend_windows_backdrop(WindowsBackdropInputs {
			animated_background: true,
			..idle_focused
		}));
		assert!(should_suspend_windows_backdrop(WindowsBackdropInputs {
			steady_refresh_rate: true,
			..idle_focused
		}));
		assert!(should_suspend_windows_backdrop(WindowsBackdropInputs {
			in_call: true,
			..idle_focused
		}));
		assert!(should_suspend_windows_backdrop(WindowsBackdropInputs {
			window_focused: false,
			..idle_focused
		}));
		assert!(should_suspend_windows_backdrop(WindowsBackdropInputs {
			window_occluded: true,
			..idle_focused
		}));
	}

	#[test]
	fn steady_refresh_settles_after_idle_and_stops_when_unfocused_or_occluded() {
		let now = std::time::Instant::now();
		assert!(steady_refresh_should_repaint(
			true, true, false, false, now, now, false
		));
		assert!(steady_refresh_should_repaint(
			true,
			true,
			false,
			false,
			now,
			now + Duration::from_millis(1499),
			false
		));
		assert!(!steady_refresh_should_repaint(
			true,
			true,
			false,
			false,
			now,
			now + STEADY_REFRESH_IDLE_SETTLE,
			false
		));
		// Active video or animation keeps steady refresh alive while focused & visible.
		assert!(steady_refresh_should_repaint(
			true,
			true,
			false,
			false,
			now,
			now + Duration::from_secs(10),
			true
		));
		// Never spins when unfocused, minimized, or occluded.
		assert!(!steady_refresh_should_repaint(
			true, false, false, false, now, now, true
		));
		assert!(!steady_refresh_should_repaint(
			true, true, true, false, now, now, true
		));
		assert!(!steady_refresh_should_repaint(
			true, true, false, true, now, now, true
		));
		assert!(!steady_refresh_should_repaint(
			false, true, false, false, now, now, true
		));
	}

	#[test]
	fn voice_heartbeat_skips_steady_and_unfocused_calls() {
		use client_core::voice::Phase;
		assert_eq!(voice_heartbeat_interval(Phase::Connected, true, true), None);
		assert_eq!(voice_heartbeat_interval(Phase::Waiting, true, true), None);
		assert_eq!(voice_heartbeat_interval(Phase::Failed, true, true), None);
		assert_eq!(voice_heartbeat_interval(Phase::Securing, false, true), None);
		assert_eq!(voice_heartbeat_interval(Phase::Securing, true, false), None);
		assert!(voice_heartbeat_interval(Phase::Securing, true, true).is_some());
	}

	#[test]
	fn workspace_snapshot_round_trip_hydrates_frame_one_without_splash() {
		let state = test_support::demo_state();
		let exported = state
			.export_workspace_snapshot()
			.expect("demo state exports snapshot");
		let local = to_local_snapshot(exported);
		assert!(local.is_valid());
		let mut restored = State::default();
		assert!(restored.hydrate_workspace_snapshot(to_core_snapshot(local)));
		assert_eq!(
			restored.user.as_ref().map(|u| u.id),
			state.user.as_ref().map(|u| u.id)
		);
		assert_eq!(restored.selected, state.selected);
		assert_eq!(restored.auth, AuthState::Authenticating);
		assert!(!restored.gateway_connected);
	}
}
