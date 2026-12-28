//! Desktop ownership for one explicitly requested screen share.
use client_core::{
	Command, Event, State,
	screen::{self, Settings},
	voice,
};
use discord_voice::{
	Identity, Status,
	screen::{Video, Worker},
};
use eframe::egui;
use model::Id;
use std::{
	borrow::Cow,
	sync::{Arc, mpsc},
	time::{Duration, Instant},
};
use tokio::{runtime::Runtime, sync::watch, task::JoinHandle};
use zeroize::Zeroizing;

const SIGNAL_TIMEOUT: Duration = Duration::from_secs(30);
/// Slightly above the gateway's 10 s stream-departure deadline so an unacknowledged
/// StopStream unblocks sharing instead of locking the call permanently.
const STOP_TIMEOUT: Duration = Duration::from_secs(12);

/// Waits before reconnecting a stream whose own connection failed. The call may be fine: the
/// stream uses another server, which a network change can cut on its own.
const RETRY_DELAYS: [Duration; 4] = [
	Duration::from_millis(500),
	Duration::from_secs(2),
	Duration::from_secs(5),
	Duration::from_secs(10),
];
/// A share this old earned its full set of retries back.
const STABLE_SHARE: Duration = Duration::from_secs(60);

fn voice_diagnostics_enabled() -> bool {
	static ENABLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
	*ENABLED.get_or_init(|| {
		std::env::var_os("MASHCORD_VOICE_DIAGNOSTICS").is_some_and(|value| value == "1")
	})
}

/// Names why a share ended, under the same opt-in variable as the voice reports. A share
/// that stops by itself otherwise leaves only the latest status, which the stop overwrites.
fn note(event: &str, reason: &str) {
	if voice_diagnostics_enabled() {
		eprintln!("[MashCord voice Screen] {event}={reason}");
	}
}

pub(super) struct Call<'a> {
	pub generation: u64,
	pub channel: Id,
	pub request: u64,
	pub user: Id,
	pub peer: Option<Id>,
	pub session: &'a str,
	pub identity: Arc<Identity>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Context {
	generation: u64,
	channel: Id,
	request: u64,
	stream_request: u64,
}
struct Pending {
	context: Context,
	settings: Settings,
	user: Id,
	peer: Option<Id>,
	session: Zeroizing<String>,
	identity: Arc<Identity>,
	rtc: Option<(Id, Id)>,
	server: Option<(voice::Secret, String)>,
	started: Instant,
	/// Reconnections already used, and when the next one may start.
	retries: usize,
	not_before: Option<Instant>,
}
#[derive(Clone, Copy)]
enum Notice {
	Status(&'static str),
	Failed(&'static str),
}
struct Live {
	context: Context,
	settings: Settings,
	user: Id,
	peer: Option<Id>,
	session: Zeroizing<String>,
	identity: Arc<Identity>,
	rtc: (Id, Id),
	server: (voice::Secret, String),
	started: Instant,
	retries: usize,
	worker: Worker,
	/// Hands another capture to the running stream.
	replace: tokio::sync::mpsc::Sender<Video>,
	/// A requested change; the current picture stays until the new one exists.
	next: Option<Change>,
	task: JoinHandle<()>,
	events: watch::Receiver<Option<Notice>>,
}
struct Change {
	settings: Settings,
	worker: Worker,
	video: Video,
}
impl Live {
	/// What to share after a reconnection: a change that was still starting included.
	fn wanted(&self) -> Settings {
		self.next
			.as_ref()
			.map_or(self.settings, |next| next.settings)
	}
	fn shutdown(self) -> mpsc::Receiver<Result<(), Cow<'static, str>>> {
		self.task.abort();
		if let Some(next) = self.next {
			drop(next.worker.shutdown());
		}
		self.worker.shutdown()
	}
	/// Stops the capture and prepares the same stream again on `server`.
	fn redial(
		mut self,
		server: Option<(voice::Secret, String)>,
	) -> (Pending, mpsc::Receiver<Result<(), Cow<'static, str>>>) {
		let pending = Pending {
			context: self.context,
			settings: self.wanted(),
			user: self.user,
			peer: self.peer,
			session: std::mem::take(&mut self.session),
			identity: self.identity.clone(),
			rtc: Some(self.rtc),
			server,
			started: Instant::now(),
			retries: self.retries,
			not_before: None,
		};
		(pending, self.shutdown())
	}
}
struct Closing {
	context: Context,
	started: Instant,
}
struct SourceScan {
	generation: u64,
	context: Option<(u64, Id, u64)>,
	receive: mpsc::Receiver<Result<Vec<screen::Source>, &'static str>>,
}

#[derive(Default)]
pub(super) struct Screen {
	pending: Option<Pending>,
	live: Option<Live>,
	closing: Option<Closing>,
	retiring: Option<mpsc::Receiver<Result<(), Cow<'static, str>>>>,
	source_scan: Option<SourceScan>,
	command: Option<Command>,
	sequence: u64,
	/// Owned when it carries a run-time detail such as a Windows error code.
	status: Cow<'static, str>,
	/// Outcome to state once as a toast on the next poll; the stage keeps no status line.
	toast: Option<(ui::design::Level, Cow<'static, str>)>,
	/// Last viewer count and bounded viewer IDs Discord reported for the own stream.
	viewers: Option<(Context, u16, Vec<Id>)>,
	viewer_cue: bool,
	/// The current share already played its start cue; a reconnection keeps this.
	share_cued: bool,
	/// The next start only brings back a share a reconnection ended.
	restarting: bool,
}
impl Screen {
	pub fn stop(&mut self) {
		self.pending = None;
		self.command = None;
		self.closing = None;
		self.viewers = None;
		self.viewer_cue = false;
		// Keep one in-flight OS enumeration tracked until it completes.
		self.retire_live();
		self.status = "Screen sharing stopped".into();
	}

	/// What is being shared, so a rejoined call can start the same share again.
	pub fn shared(&self) -> Option<Settings> {
		self.pending
			.as_ref()
			.map(|pending| pending.settings)
			.or_else(|| self.live.as_ref().map(Live::wanted))
	}
	/// The next start resumes the share a reconnection ended, so it is not announced again.
	pub fn restart_quietly(&mut self) {
		self.restarting = self.share_cued;
	}
	/// Whether a share is running, starting or still closing.
	pub fn active(&self) -> bool {
		self.context().is_some() || self.retiring.is_some()
	}

	fn retire_live(&mut self) {
		if let Some(live) = self.live.take() {
			self.retiring = Some(live.shutdown());
		}
	}

	/// Prepares another source, size or frame rate for the running share.
	fn change(&mut self, settings: Settings, ctx: &egui::Context) -> Result<(), &'static str> {
		if !settings.valid() {
			return Err("Screen sharing is unavailable for these settings or this platform");
		}
		if let Some(pending) = &mut self.pending {
			pending.settings = settings;
			return Ok(());
		}
		let live = self
			.live
			.as_mut()
			.ok_or("Previous screen share is still closing")?;
		if let Some(next) = live.next.take() {
			drop(next.worker.shutdown());
		}
		let wake = ctx.clone();
		let (worker, video) = Worker::start(settings, move || wake.request_repaint())?;
		live.next = Some(Change {
			settings,
			worker,
			video,
		});
		self.status = "Changing what you share…".into();
		Ok(())
	}

	/// Swaps in a requested change once it has a picture. `Err` leaves the old share running.
	fn finish_change(&mut self) -> Option<Result<(), Cow<'static, str>>> {
		let live = self.live.as_mut()?;
		let next = live.next.as_ref()?;
		if let Some(result) = next.worker.result() {
			live.next = None;
			return Some(Err(result
				.err()
				.unwrap_or(Cow::Borrowed("Screen capture stopped"))));
		}
		if !next.worker.captured() {
			return None;
		}
		let next = live.next.take()?;
		if live.replace.try_send(next.video).is_err() {
			drop(next.worker.shutdown());
			return Some(Err(
				"The screen share is still reconnecting; try again".into()
			));
		}
		let old = std::mem::replace(&mut live.worker, next.worker);
		live.settings = next.settings;
		drop(old.shutdown());
		self.status = "Sharing your screen".into();
		Some(Ok(()))
	}

	/// Reconnects a stream whose connection failed; `false` when it should end instead.
	fn retry(&mut self, error: &str) -> bool {
		if error == discord_voice::DISCONNECTED_BY_DISCORD || error == discord_voice::SESSION_CLOSED
		{
			return false;
		}
		let Some(live) = &mut self.live else {
			return false;
		};
		if live.started.elapsed() >= STABLE_SHARE {
			live.retries = 0;
		}
		let Some(delay) = RETRY_DELAYS.get(live.retries) else {
			return false;
		};
		let Ok(token) = voice::Secret::new(live.server.0.expose().to_owned()) else {
			return false;
		};
		let server = Some((token, live.server.1.clone()));
		let Some(live) = self.live.take() else {
			return false;
		};
		note("share_reconnecting", error);
		let (mut pending, retiring) = live.redial(server);
		pending.retries += 1;
		pending.not_before = Some(Instant::now() + *delay);
		self.pending = Some(pending);
		self.retiring = Some(retiring);
		self.status = "Reconnecting screen share…".into();
		true
	}

	fn context(&self) -> Option<Context> {
		self.pending
			.as_ref()
			.map(|pending| pending.context)
			.or_else(|| self.live.as_ref().map(|live| live.context))
			.or_else(|| self.closing.as_ref().map(|closing| closing.context))
	}

	/// Stops sharing because something went wrong, and says so once.
	fn fail(&mut self, message: impl Into<Cow<'static, str>>) {
		let message = message.into();
		// The share dialog already shows this reason; the log keeps it for a report too. The
		// log takes fixed text only, so a reason built at run time is recorded by a label.
		let reason: &'static str = match &message {
			Cow::Borrowed(reason) => reason,
			Cow::Owned(_) => "Screen sharing stopped with a system error",
		};
		diagnostics::record_fields(
			diagnostics::Category::Voice,
			diagnostics::Level::Error,
			"share_failed",
			&[("reason", diagnostics::Value::Text(reason))],
		);
		self.toast = Some((ui::design::Level::Error, message.clone()));
		self.request_stop(message);
	}

	/// Starts closing the share, or only records the reason when no call owns it.
	fn request_stop(&mut self, message: impl Into<Cow<'static, str>>) {
		let message = message.into();
		note("share_stopped", &message);
		let Some(context) = self.context() else {
			self.status = message;
			return;
		};
		self.close(context, message);
	}

	/// Retires the live share, asks Discord to stop the stream, and shows `message`.
	fn close(&mut self, context: Context, message: impl Into<Cow<'static, str>>) {
		self.pending = None;
		self.retire_live();
		if self.closing.is_none() {
			self.closing = Some(Closing {
				context,
				started: Instant::now(),
			});
			self.command = Some(Command::Voice(voice::Command::StopStream {
				channel: context.channel,
				request: context.request,
				stream_request: context.stream_request,
			}));
		}
		self.status = message.into();
	}

	/// Take matching stream secrets before core reduction. Nothing is persisted.
	pub fn observe(&mut self, state: &State, event: &mut Event) {
		let Event::Voice(voice::Event::Stream {
			channel,
			request,
			stream_request,
			event,
		}) = event
		else {
			return;
		};
		let incoming = Context {
			generation: state.generation,
			channel: *channel,
			request: *request,
			stream_request: *stream_request,
		};
		if self.context() != Some(incoming) {
			return;
		}
		match event {
			screen::Event::Created {
				rtc_server,
				rtc_channel,
			} => {
				if let Some(pending) = &mut self.pending {
					pending.rtc = Some((*rtc_server, *rtc_channel));
				}
			}
			screen::Event::Server { token, endpoint } => {
				if let Some(live) = self.live.take() {
					let next_endpoint = endpoint
						.take()
						.filter(|endpoint| !endpoint.trim().is_empty());
					let next_token = token.take();
					let server = match (next_token, next_endpoint) {
						// Discord is reallocating the stream server; wait for the replacement endpoint.
						(_, None) => None,
						(None, Some(_)) => {
							self.live = Some(live);
							self.fail("Discord omitted the screen-share token");
							return;
						}
						(Some(token), Some(endpoint)) => Some((token, endpoint)),
					};
					let (pending, retiring) = live.redial(server);
					self.pending = Some(pending);
					self.retiring = Some(retiring);
					self.status = "Reconnecting screen share…".into();
					return;
				}
				let Some(pending) = &mut self.pending else {
					return;
				};
				let Some(endpoint) = endpoint
					.take()
					.filter(|endpoint| !endpoint.trim().is_empty())
				else {
					let _ = token.take();
					// A null or empty endpoint means Discord is still allocating the stream server.
					pending.server = None;
					return;
				};
				let Some(token) = token.take() else {
					self.fail("Discord omitted the screen-share token");
					return;
				};
				pending.server = Some((token, endpoint));
			}
			screen::Event::Deleted { reason } => {
				self.pending = None;
				self.retire_live();
				self.closing = None;
				// A server-side end names its cause, so it is never mistaken for a local stop.
				self.status = reason.unwrap_or("Screen sharing stopped").into();
				if let Some(reason) = reason {
					self.toast = Some((ui::design::Level::Info, (*reason).into()));
				}
			}
			screen::Event::Failed(message) => {
				if self.closing.is_some() {
					self.closing = None;
					self.status = (*message).into();
					self.toast = Some((ui::design::Level::Warning, self.status.clone()));
				} else {
					self.fail(*message);
				}
			}
			screen::Event::Viewers { count, ids } => {
				// As in Discord: chime when this stream gains a viewer while it had at most 25.
				let previous = self
					.viewers
					.as_ref()
					.filter(|(context, _, _)| *context == incoming)
					.map_or(0, |(_, count, _)| *count);
				self.viewer_cue |= self.live.is_some() && *count > previous && previous <= 25;
				self.viewers = Some((incoming, *count, ids.clone()));
			}
		}
	}

	pub fn poll(
		&mut self,
		runtime: &Runtime,
		state: &State,
		ui: &mut ui::MessagingUi,
		ctx: &egui::Context,
		call: Option<Call<'_>>,
	) -> Option<Command> {
		if self
			.retiring
			.as_ref()
			.is_some_and(|done| !matches!(done.try_recv(), Err(mpsc::TryRecvError::Empty)))
		{
			self.retiring = None;
		}
		if state.demo {
			if self.context().is_some() || self.live.is_some() {
				self.stop();
			}
			ui.screen.refresh_requested = false;
			ui.screen.request = None;
			ui.screen.busy = false;
			ui.screen.sharing = false;
			ui.screen.viewers = 0;
			ui.screen.viewer_ids.clear();
			ui.screen.supported = false;
			ui.screen.preview = None;
			ui.screen.preview_paused = false;
			ui.screen.capture_status = None;
			return None;
		}
		ui.screen.supported = discord_voice::screen::supported();
		let cue = model::notification_preferences::Sound::ViewerJoin;
		if std::mem::take(&mut self.viewer_cue) && ui.notification_options.allows(cue) {
			ui.notification_preview = Some(cue);
			ctx.request_repaint();
		}
		if !ui.screen.open && ui.screen.request.is_none() && self.context().is_none() {
			ui.screen.sources.clear();
			ui.screen.selected = None;
		}

		if ui.screen.refresh_requested {
			ui.screen.refresh_requested = false;
			if !state.demo && self.source_scan.is_none() && ui.screen.supported {
				let (send, receive) = mpsc::sync_channel(1);
				let wake = ctx.clone();
				self.status = "Looking for screens and windows…".into();
				match std::thread::Builder::new()
					.name("screen-sources".into())
					.spawn(move || {
						let _ = send.send(discord_voice::screen::sources());
						wake.request_repaint();
					}) {
					Ok(_) => {
						self.source_scan = Some(SourceScan {
							generation: state.generation,
							context: ui.screen.context,
							receive,
						})
					}
					Err(_) => self.status = "Could not start screen source discovery".into(),
				}
			} else if !ui.screen.supported {
				self.status = "Screen sharing is unavailable on this platform".into();
			}
		}
		if let Some(scan) = &self.source_scan {
			match scan.receive.try_recv() {
				Ok(_)
					if !ui.screen.open
						|| scan.generation != state.generation
						|| scan.context != ui.screen.context =>
				{
					self.source_scan = None;
					if ui.screen.open {
						ui.screen.refresh_requested = true;
						ctx.request_repaint();
					}
				}
				Ok(Ok(sources)) => {
					ui.screen.sources = sources;
					ui.screen.selected = ui
						.screen
						.selected
						.filter(|selected| {
							ui.screen
								.sources
								.iter()
								.any(|source| source.id == *selected)
						})
						.or_else(|| ui.screen.sources.first().map(|source| source.id));
					self.status = if ui.screen.sources.is_empty() {
						"No shareable screens or windows were found".into()
					} else if cfg!(target_os = "linux") {
						"Choose the system picker or, on X11, explicitly share the entire desktop"
							.into()
					} else {
						"Choose a screen or window".into()
					};
					self.source_scan = None;
				}
				Ok(Err(error)) => {
					self.status = error.into();
					self.source_scan = None;
				}
				Err(mpsc::TryRecvError::Disconnected) => {
					self.status = "Screen source discovery stopped".into();
					self.source_scan = None;
				}
				Err(mpsc::TryRecvError::Empty) => {}
			}
		}

		let call_context = call
			.as_ref()
			.map(|call| (call.generation, call.channel, call.request));
		if let Some(current) = self.context()
			&& call_context != Some((current.generation, current.channel, current.request))
		{
			self.stop();
		}
		if let Some(context) = self
			.pending
			.as_ref()
			.map(|pending| pending.context)
			.or_else(|| self.live.as_ref().map(|live| live.context))
			&& !state.has_stream_access(context.channel)
		{
			self.fail("Screen-share permission was removed; stopping sharing");
		}

		if let Some(request) = ui.screen.request.take() {
			let restarting = std::mem::take(&mut self.restarting);
			match request {
				ui::screen::Request::Start(settings) => {
					let requested = ui.screen.context;
					let valid = settings
						.valid()
						.then_some(())
						.and(call.as_ref())
						.filter(|call| {
							requested == Some((call.generation, call.channel, call.request))
								&& state.generation == call.generation
								&& state.can_stream(call.channel)
								&& state.voice.active.as_ref().is_some_and(|active| {
									active.channel == call.channel
										&& active.request == call.request
										&& matches!(
											active.phase,
											voice::Phase::Connected | voice::Phase::Waiting
										)
								})
						});
					if self.context().is_some() || self.retiring.is_some() {
						self.status = "Previous screen share is still closing".into();
						self.toast = Some((ui::design::Level::Warning, self.status.clone()));
					} else if let Some(call) = valid {
						self.share_cued = restarting;
						self.sequence = self.sequence.wrapping_add(1).max(1);
						let context = Context {
							generation: call.generation,
							channel: call.channel,
							request: call.request,
							stream_request: self.sequence,
						};
						self.pending = Some(Pending {
							context,
							settings,
							user: call.user,
							peer: call.peer,
							session: Zeroizing::new(call.session.to_owned()),
							identity: call.identity.clone(),
							rtc: None,
							server: None,
							started: Instant::now(),
							retries: 0,
							not_before: None,
						});
						self.status = "Requesting screen-share connection…".into();
						self.command = Some(Command::Voice(voice::Command::StartStream {
							channel: context.channel,
							request: context.request,
							stream_request: context.stream_request,
						}));
					} else {
						self.status = "Screen sharing requires the current connected call".into();
						self.toast = Some((ui::design::Level::Error, self.status.clone()));
					}
				}
				ui::screen::Request::Change(settings) => {
					let current = self
						.context()
						.map(|context| (context.generation, context.channel, context.request));
					let result = if current.is_some() && current == ui.screen.context {
						self.change(settings, ctx)
					} else {
						Err("Screen sharing requires the current connected call")
					};
					if let Err(error) = result {
						ui.screen.change_failed();
						self.toast = Some((ui::design::Level::Error, error.into()));
					} else if self.pending.is_some() {
						ui.screen.change_applied();
					}
				}
				ui::screen::Request::Stop => {
					// Discord cues the end of this device's own share, like its start.
					let cue = model::notification_preferences::Sound::ScreenShareOff;
					let announced =
						self.live.is_some() || (self.pending.is_some() && self.share_cued);
					if announced && ui.notification_options.allows(cue) {
						ui.notification_preview = Some(cue);
						ctx.request_repaint();
					}
					self.request_stop("Stopping screen sharing…")
				}
			}
		}

		if self
			.pending
			.as_ref()
			.is_some_and(|pending| pending.started.elapsed() >= SIGNAL_TIMEOUT)
		{
			self.fail("Discord did not provide screen-share connection details within 30 seconds");
		}
		if let Some(pending) = &self.pending {
			ctx.request_repaint_after(SIGNAL_TIMEOUT.saturating_sub(pending.started.elapsed()));
			if let Some(at) = pending.not_before {
				ctx.request_repaint_after(at.saturating_duration_since(Instant::now()));
			}
		}

		if self.retiring.is_some() && self.pending.is_some() {
			ctx.request_repaint_after(Duration::from_millis(50));
		}
		if self.retiring.is_none()
			&& self.pending.as_ref().is_some_and(|pending| {
				pending.rtc.is_some()
					&& pending.server.is_some()
					&& pending.not_before.is_none_or(|at| Instant::now() >= at)
			}) {
			self.finish_start(runtime, ctx);
		}

		match self.finish_change() {
			Some(Ok(())) => ui.screen.change_applied(),
			Some(Err(error)) => {
				ui.screen.change_failed();
				self.status = "Sharing your screen".into();
				self.toast = Some((ui::design::Level::Error, error));
			}
			None => {}
		}
		let mut failure: Option<Cow<'static, str>> = None;
		let mut lost = None;
		if let Some(live) = &mut self.live {
			match *live.events.borrow_and_update() {
				Some(Notice::Status(status)) => self.status = status.into(),
				Some(Notice::Failed(error)) => {
					failure = Some(error.into());
					lost = Some(error);
				}
				None => {}
			}
			if failure.is_none() {
				failure = live.worker.result().map(|result| {
					result
						.err()
						.unwrap_or(Cow::Borrowed("Screen capture stopped"))
				});
			}
			if live.task.is_finished() && failure.is_none() {
				failure = Some("Screen-share connection ended".into());
			}
		}
		if let Some(error) = failure
			&& !lost.is_some_and(|error| self.retry(error))
		{
			self.fail(error);
		}
		ui.screen.sharing = self
			.live
			.as_ref()
			.is_some_and(|live| live.worker.captured());
		if let Some(live) = &self.live
			&& let Some((context, count, ids)) = &self.viewers
			&& *context == live.context
		{
			ui.screen.viewers = *count;
			if ui.screen.viewer_ids != *ids {
				ui.screen.viewer_ids.clone_from(ids);
			}
		} else {
			ui.screen.viewers = 0;
			ui.screen.viewer_ids.clear();
		}
		// The worker is live while the Linux system picker is still open.
		if self
			.live
			.as_ref()
			.is_some_and(|live| live.worker.captured())
			&& !self.share_cued
		{
			self.share_cued = true;
			let cue = model::notification_preferences::Sound::ScreenShareOn;
			if ui.notification_options.allows(cue) {
				ui.notification_preview = Some(cue);
				ctx.request_repaint();
			}
		}
		if let Some(live) = &self.live {
			let on_channel = state.selected == Some(live.context.channel);
			let shown = on_channel
				&& ctx.input(|input| input.focused && !input.viewport().minimized.unwrap_or(false));
			live.worker.set_preview_visible(shown);
			ui.screen.preview_paused = !shown;
			if !shown {
				// The pause message covers the tile. Keeping the texture stops the tile from
				// unmounting, and the worker republishes its retained frame when preview returns.
				let _ = live.worker.take_preview();
			} else if let Some(frame) = live.worker.take_preview() {
				let image = egui::ColorImage::from_rgba_unmultiplied(
					[frame.width() as usize, frame.height() as usize],
					frame.as_raw(),
				);
				if let Some(texture) = &mut ui.screen.preview {
					texture.set(image, egui::TextureOptions::LINEAR);
				} else {
					ui.screen.preview =
						Some(ctx.load_texture("local-screen", image, egui::TextureOptions::LINEAR));
				}
			}
		} else {
			ui.screen.preview = None;
			ui.screen.preview_paused = false;
		}

		if let Some(closing) = &self.closing {
			if closing.started.elapsed() >= STOP_TIMEOUT {
				self.closing = None;
				self.status =
					"Discord did not confirm stopping screen share; you can try sharing again"
						.into();
				self.toast = Some((ui::design::Level::Warning, self.status.clone()));
			} else {
				ctx.request_repaint_after(STOP_TIMEOUT.saturating_sub(closing.started.elapsed()));
			}
		}
		ui.screen.busy = self.pending.is_some()
			|| self.live.is_some()
			|| self.closing.is_some()
			|| self.retiring.is_some();
		if let Some((level, message)) = self.toast.take() {
			ui.toasts.push(level, message);
		}
		ui.screen.status = self.status.clone();
		ui.screen.capture_status = self
			.live
			.as_ref()
			.and_then(|live| live.worker.capture_status());
		self.command.take()
	}
	fn finish_start(&mut self, runtime: &Runtime, ctx: &egui::Context) {
		let pending = self.pending.take().expect("complete screen negotiation");
		let context = pending.context;
		if let Err(error) = self.start(runtime, pending, ctx) {
			self.toast = Some((ui::design::Level::Error, error.into()));
			self.close(context, error);
		}
	}

	fn start(
		&mut self,
		runtime: &Runtime,
		mut pending: Pending,
		ctx: &egui::Context,
	) -> Result<(), &'static str> {
		let retained = pending.server.as_ref().ok_or("Missing screen server")?;
		let retained = (
			voice::Secret::new(retained.0.expose().to_owned())
				.map_err(|_| "Invalid screen server token")?,
			retained.1.clone(),
		);
		let (rtc_server, rtc_channel) = pending.rtc.take().ok_or("Missing screen RTC identity")?;
		let (token, endpoint) = pending.server.take().ok_or("Missing screen server")?;
		let session = voice::Secret::new(pending.session.to_string())
			.map_err(|_| "Invalid screen voice session")?;
		let credentials = voice::VoiceConnection {
			channel: rtc_channel,
			guild: Some(rtc_server),
			user: pending.user,
			peer: pending.peer,
			session,
			token,
			endpoint,
			request: pending.context.stream_request,
		};
		let wake = ctx.clone();
		let (worker, video) = Worker::start(pending.settings, move || wake.request_repaint())?;
		let (video, replace) = video.replaceable();
		let (send, events) = watch::channel(None);
		let wake = ctx.clone();
		let identity = pending.identity.clone();
		let task = runtime.spawn(async move {
			let (status_send, status_wake) = (send.clone(), wake.clone());
			let result = discord_voice::run_stream(credentials, identity, video, move |event| {
				let status = match event {
					Status::Connecting => "Connecting screen-share transport…",
					Status::Discovering => "Checking screen-share network…",
					Status::TransportReady | Status::Securing => "Securing screen video…",
					Status::WaitingForPeer => "Screen preview · waiting for others",
					Status::Ready { .. } => "Sharing your screen",
					Status::RemoteAudio
					| Status::Speaking(_)
					| Status::CameraAvailable(_)
					| Status::Latency(_) => {
						return Ok(());
					}
				};
				status_send.send_replace(Some(Notice::Status(status)));
				status_wake.request_repaint();
				Ok(())
			})
			.await;
			match result {
				Ok(()) => note("stream_transport_stopped", "ok"),
				Err(error) => {
					note("stream_transport_stopped", error);
					send.send_replace(Some(Notice::Failed(error)));
				}
			}
			wake.request_repaint();
		});
		self.status = "Connecting screen-share transport…".into();
		self.live = Some(Live {
			context: pending.context,
			settings: pending.settings,
			user: pending.user,
			peer: pending.peer,
			session: pending.session,
			identity: pending.identity,
			rtc: (rtc_server, rtc_channel),
			server: retained,
			started: Instant::now(),
			retries: pending.retries,
			worker,
			replace,
			next: None,
			task,
			events,
		});
		Ok(())
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn waiting_dm_and_guild_calls_can_request_sharing_without_opening_capture() {
		let runtime = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap();
		let ctx = egui::Context::default();
		for channel in [Id(22), Id(25)] {
			let mut state = test_support::demo_state();
			state.demo = false;
			let mut role = state.permissions.guilds[&Id(10)].roles.as_ref().unwrap()[0].clone();
			role.bits |= model::permissions::STREAM;
			state.apply(client_core::Envelope {
				generation: state.generation,
				event: Event::Permissions(client_core::permissions::Event::Role {
					guild: Id(10),
					role,
				}),
			});
			state.start_call(channel, false).unwrap();
			let active = state.voice.active.as_mut().unwrap();
			active.phase = voice::Phase::Waiting;
			let request = active.request;
			let mut ui = ui::MessagingUi::default();
			ui.screen.context = Some((state.generation, channel, request));
			ui.screen.request = Some(ui::screen::Request::Start(Settings {
				source: screen::SourceId::Display(1),
				width: 1280,
				height: 720,
				fps: 30,
				cursor: true,
				audio: false,
			}));
			let call = Call {
				generation: state.generation,
				channel,
				request,
				user: Id(1),
				peer: (channel == Id(22)).then_some(Id(2)),
				session: "synthetic-session",
				identity: Identity::generate(),
			};
			let mut screen = Screen::default();
			assert!(matches!(
				screen.poll(&runtime, &state, &mut ui, &ctx, Some(call)),
				Some(Command::Voice(voice::Command::StartStream { .. }))
			));
			assert!(screen.pending.is_some());
			assert!(screen.live.is_none());
		}
	}

	fn pending(context: Context, settings: Settings) -> Pending {
		Pending {
			context,
			settings,
			user: Id(1),
			peer: None,
			session: Zeroizing::new("synthetic-session".into()),
			identity: Identity::generate(),
			rtc: Some((Id(30), Id(31))),
			server: Some((
				voice::Secret::new("synthetic-token".into()).unwrap(),
				"voice.discord.media:443".into(),
			)),
			started: Instant::now(),
			retries: 0,
			not_before: None,
		}
	}

	#[test]
	fn a_share_waiting_for_its_server_takes_a_requested_change() {
		let settings = |height| Settings {
			source: screen::SourceId::Display(1),
			width: 1280,
			height,
			fps: 30,
			cursor: true,
			audio: false,
		};
		let context = Context {
			generation: 0,
			channel: Id(20),
			request: 7,
			stream_request: 8,
		};
		let mut screen = Screen {
			pending: Some(pending(context, settings(720))),
			..Screen::default()
		};
		let ctx = egui::Context::default();
		screen.change(settings(480), &ctx).unwrap();
		assert_eq!(screen.shared().unwrap().height, 480);
		assert!(screen.change(settings(1), &ctx).is_err());
		assert_eq!(screen.shared().unwrap().height, 480);
		// Without a running stream there is nothing to reconnect.
		assert!(!screen.retry("Stream resume failed"));
	}

	#[test]
	fn only_a_new_share_is_announced() {
		let runtime = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap();
		let ctx = egui::Context::default();
		let mut state = test_support::demo_state();
		state.demo = false;
		let mut role = state.permissions.guilds[&Id(10)].roles.as_ref().unwrap()[0].clone();
		role.bits |= model::permissions::STREAM;
		state.apply(client_core::Envelope {
			generation: state.generation,
			event: Event::Permissions(client_core::permissions::Event::Role {
				guild: Id(10),
				role,
			}),
		});
		state.start_call(Id(25), false).unwrap();
		let active = state.voice.active.as_mut().unwrap();
		active.phase = voice::Phase::Waiting;
		let request = active.request;
		let generation = state.generation;
		let settings = Settings {
			source: screen::SourceId::Display(1),
			width: 1280,
			height: 720,
			fps: 30,
			cursor: true,
			audio: false,
		};
		let mut waiting = pending(
			Context {
				generation,
				channel: Id(25),
				request,
				stream_request: 1,
			},
			settings,
		);
		waiting.not_before = Some(Instant::now() + Duration::from_secs(20));
		// An announced share lost its connection and waits to reconnect.
		let mut screen = Screen {
			pending: Some(waiting),
			share_cued: true,
			..Screen::default()
		};
		let mut ui = ui::MessagingUi::default();
		let mut poll = |screen: &mut Screen, start: bool| {
			if start {
				ui.screen.context = Some((generation, Id(25), request));
				ui.screen.request = Some(ui::screen::Request::Start(settings));
			}
			let call = Call {
				generation,
				channel: Id(25),
				request,
				user: Id(1),
				peer: None,
				session: "synthetic-session",
				identity: Identity::generate(),
			};
			screen.poll(&runtime, &state, &mut ui, &ctx, Some(call));
		};
		poll(&mut screen, false);
		assert!(screen.pending.is_some() && screen.share_cued);
		// The call left and joined again: the share starts over without its cue.
		screen.stop();
		poll(&mut screen, false);
		screen.restart_quietly();
		poll(&mut screen, true);
		assert!(screen.pending.is_some() && screen.share_cued);
		// A share the user starts is announced.
		screen.stop();
		poll(&mut screen, true);
		assert!(screen.pending.is_some() && !screen.share_cued);
	}

	#[test]
	fn startup_failure_and_permission_revocation_request_stream_cleanup() {
		let runtime = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap();
		let ctx = egui::Context::default();
		let context = Context {
			generation: 0,
			channel: Id(20),
			request: 7,
			stream_request: 8,
		};
		let mut screen = Screen {
			pending: Some(pending(
				context,
				Settings {
					source: screen::SourceId::Display(1),
					width: 1,
					height: 1,
					fps: 30,
					cursor: true,
					audio: false,
				},
			)),
			..Screen::default()
		};
		screen.finish_start(&runtime, &ctx);
		assert!(screen.pending.is_none() && screen.closing.is_some());
		assert!(matches!(
			screen.command.take(),
			Some(Command::Voice(voice::Command::StopStream {
				stream_request: 8,
				..
			}))
		));

		let mut state = State::default();
		state.voice.active = Some(voice::Call {
			channel: Id(20),
			guild: Some(Id(10)),
			connected_at: Some(Instant::now()),
			channel_started_at: None,
			server_muted: false,
			server_deafened: false,
			request: 7,
			phase: voice::Phase::Connected,
			muted: false,
			deafened: false,
			participants: vec![],
			error: None,
			reconnecting: None,
			camera: false,
			watching: Vec::new(),
		});
		let mut screen = Screen {
			pending: Some(Pending {
				rtc: None,
				server: None,
				..pending(
					context,
					Settings {
						source: screen::SourceId::Display(1),
						width: 1280,
						height: 720,
						fps: 30,
						cursor: true,
						audio: false,
					},
				)
			}),
			..Screen::default()
		};
		let mut ui = ui::MessagingUi::default();
		let call = Call {
			generation: 0,
			channel: Id(20),
			request: 7,
			user: Id(1),
			peer: None,
			session: "synthetic-session",
			identity: Identity::generate(),
		};
		assert!(matches!(
			screen.poll(&runtime, &state, &mut ui, &ctx, Some(call)),
			Some(Command::Voice(voice::Command::StopStream {
				stream_request: 8,
				..
			}))
		));
		assert!(ui.screen.busy);
		assert!(ui.screen.status.contains("permission"));
	}

	#[test]
	fn null_endpoint_waits_and_closing_timeout_unblocks_sharing() {
		let runtime = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap();
		let ctx = egui::Context::default();
		let context = Context {
			generation: 0,
			channel: Id(20),
			request: 7,
			stream_request: 8,
		};
		let mut screen = Screen {
			pending: Some(Pending {
				rtc: None,
				server: None,
				..pending(
					context,
					Settings {
						source: screen::SourceId::Display(1),
						width: 1280,
						height: 720,
						fps: 30,
						cursor: true,
						audio: false,
					},
				)
			}),
			..Screen::default()
		};
		let state = State::default();
		for allocating_endpoint in [None, Some("  ".to_owned())] {
			let mut server_event = Event::Voice(voice::Event::Stream {
				channel: Id(20),
				request: 7,
				stream_request: 8,
				event: screen::Event::Server {
					token: Some(voice::Secret::new("synthetic-token".into()).unwrap()),
					endpoint: allocating_endpoint,
				},
			});
			screen.observe(&state, &mut server_event);
			assert!(
				screen.pending.is_some() && screen.closing.is_none(),
				"null or empty endpoint while allocating must keep pending instead of failing"
			);
		}

		screen.pending = None;
		screen.closing = Some(Closing {
			context,
			started: Instant::now() - STOP_TIMEOUT - Duration::from_secs(1),
		});
		let mut ui = ui::MessagingUi::default();
		let call = Call {
			generation: 0,
			channel: Id(20),
			request: 7,
			user: Id(1),
			peer: None,
			session: "synthetic-session",
			identity: Identity::generate(),
		};
		assert!(
			screen
				.poll(&runtime, &state, &mut ui, &ctx, Some(call))
				.is_none()
		);
		assert!(screen.closing.is_none());
		assert!(!ui.screen.busy);
	}

	#[test]
	fn transient_gateway_disconnect_preserves_screen_share_until_permission_changes() {
		let runtime = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap();
		let ctx = egui::Context::default();
		let mut state = test_support::voice_demo_state();
		state.demo = false;
		let mut role = state.permissions.guilds[&Id(10)].roles.as_ref().unwrap()[0].clone();
		role.bits |= model::permissions::STREAM;
		state.apply(client_core::Envelope {
			generation: state.generation,
			event: Event::Permissions(client_core::permissions::Event::Role {
				guild: Id(10),
				role: role.clone(),
			}),
		});
		let active = state.voice.active.as_ref().unwrap();
		let channel = active.channel;
		let request = active.request;
		let generation = state.generation;
		let user = state.user.as_ref().unwrap().id;

		// Simulate a transient Gateway disconnect while a screen share is active/pending.
		state.apply(client_core::Envelope {
			generation,
			event: Event::Disconnected,
		});
		assert!(!state.gateway_connected);
		assert!(!state.can_stream(channel));
		assert!(state.has_stream_access(channel));

		let context = Context {
			generation,
			channel,
			request,
			stream_request: 8,
		};
		let mut screen = Screen {
			pending: Some(Pending {
				rtc: None,
				server: None,
				..pending(
					context,
					Settings {
						source: screen::SourceId::Display(1),
						width: 1280,
						height: 720,
						fps: 30,
						cursor: true,
						audio: false,
					},
				)
			}),
			..Screen::default()
		};
		let mut ui = ui::MessagingUi::default();
		let identity = Identity::generate();
		let make_call = || Call {
			generation,
			channel,
			request,
			user,
			peer: None,
			session: "synthetic-session",
			identity: identity.clone(),
		};
		assert!(
			screen
				.poll(&runtime, &state, &mut ui, &ctx, Some(make_call()))
				.is_none()
		);
		assert!(screen.pending.is_some());
		assert!(screen.closing.is_none());
		assert!(screen.toast.is_none());

		// Actually revoking STREAM permission must still stop sharing immediately.
		role.bits &= !model::permissions::STREAM;
		state.apply(client_core::Envelope {
			generation,
			event: Event::Permissions(client_core::permissions::Event::Role {
				guild: Id(10),
				role,
			}),
		});
		assert!(!state.has_stream_access(channel));
		assert!(matches!(
			screen.poll(&runtime, &state, &mut ui, &ctx, Some(make_call())),
			Some(Command::Voice(voice::Command::StopStream {
				stream_request: 8,
				..
			}))
		));
		assert!(ui.screen.status.contains("permission"));
	}
}
