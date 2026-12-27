//! Desktop ownership for watching one other participant's screen share. The choice is an
//! explicit click; frames are decoded off the render thread and never written to disk.
use client_core::{Command, Event, State, screen, voice};
use discord_voice::{Identity, Status};
use eframe::egui;
use model::Id;
use std::{
	sync::{Arc, Mutex},
	time::{Duration, Instant},
};
use tokio::{runtime::Runtime, sync::watch, task::JoinHandle};
use zeroize::Zeroizing;

const SIGNAL_TIMEOUT: Duration = Duration::from_secs(30);
// Bounded decoded queue: up to 8 1080p YUV frames fit well inside 64 MiB while 4K stays byte-capped.
const DECODED_BUDGET: usize = 64 * 1024 * 1024;
const MAX_PENDING_PICTURES: usize = 8;
const MAX_RECYCLED_BUFFERS: usize = MAX_PENDING_PICTURES;
const MAX_RECYCLED_BYTES: usize = DECODED_BUDGET / 2;
// Half-VSync lead so frames due within a few ms present on the current VSync instead of
// missing by <1 ms and getting skipped 16 ms later.
const PRESENT_LEAD: Duration = Duration::from_millis(4);

/// Viewport id used by `crates/ui/src/voice.rs::show_voice_popout`.
pub(crate) fn voice_popout_viewport_id() -> egui::ViewportId {
	egui::ViewportId::from_hash_of("mashcord-voice-popout")
}

/// Computes `(hidden, wake_viewport)` for live voice video (watched streams and remote cameras).
///
/// When the voice stage is detached into the OS pop-out window, visibility follows the pop-out
/// viewport so minimizing the main window never freezes pop-out video, and frame wakes target
/// the pop-out viewport instead of forcing root repaints.
pub(crate) fn voice_video_visibility(
	ctx: &egui::Context,
	popout_open: bool,
) -> (bool, egui::ViewportId) {
	let popout_id = voice_popout_viewport_id();
	ctx.input(|input| {
		let root_hidden =
			input.viewport().minimized == Some(true) || input.viewport().occluded == Some(true);
		if !popout_open {
			return (root_hidden, egui::ViewportId::ROOT);
		}
		match input.raw.viewports.get(&popout_id) {
			Some(popout) => {
				let popout_hidden = popout.minimized == Some(true) || popout.occluded == Some(true);
				(popout_hidden, popout_id)
			}
			// First frame after opening pop-out (or embedded test viewport): root still drives UI.
			None => (root_hidden, egui::ViewportId::ROOT),
		}
	})
}

/// Computes `(active, target_viewport)` for voice UI repaints (speaking rings, latency ticks,
/// and periodic heartbeats). Returns `active == false` whenever both root and any open pop-out
/// viewport are unfocused, minimized, or occluded behind a fullscreen app/game.
pub(crate) fn voice_viewport_active(
	ctx: &egui::Context,
	popout_open: bool,
) -> (bool, egui::ViewportId) {
	let popout_id = voice_popout_viewport_id();
	ctx.input(|input| {
		let root_active = input.focused
			&& input.viewport().minimized != Some(true)
			&& input.viewport().occluded != Some(true);
		if !popout_open {
			return (root_active, egui::ViewportId::ROOT);
		}
		match input.raw.viewports.get(&popout_id) {
			Some(popout) => {
				let popout_active = popout.focused == Some(true)
					&& popout.minimized != Some(true)
					&& popout.occluded != Some(true);
				if popout_active {
					(true, popout_id)
				} else if root_active {
					(true, egui::ViewportId::ROOT)
				} else {
					(false, popout_id)
				}
			}
			None => (root_active, egui::ViewportId::ROOT),
		}
	})
}

/// Latest stream picture and whether the UI still has to upload it.
type Slot = Option<(platform::video::Picture, bool)>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WakePlan {
	None,
	Now,
	After(Duration),
}

fn copy_picture_bytes(mut data: Vec<u8>, source: &[u8]) -> Vec<u8> {
	let len = source.len();
	if data.capacity() > 1024 * 1024 && data.capacity() > len.saturating_mul(4) {
		// Release a previous large resolution while keeping ordinary resize reuse.
		data = Vec::new();
	}
	data.clear();
	// Exact growth: never double a previous resolution's allocation beyond the frame.
	data.reserve_exact(len);
	data.extend_from_slice(source);
	data
}

/// Replace the latest picture in place: a plain copy of the decoder's planes into one reused
/// allocation. Colour conversion happens on the GPU when the UI uploads it.
#[cfg(test)]
fn store_frame(slot: &mut Slot, frame: discord_voice::RemoteFrame<'_>) -> bool {
	let picture = frame.picture;
	if !picture.is_valid() {
		return false;
	}
	let data = copy_picture_bytes(
		slot.take().map(|(old, _)| old.data).unwrap_or_default(),
		picture.data,
	);
	*slot = Some((picture.with_data(data), true));
	true
}

// Decode early, display on the audio/device clock. Only decoded pictures may be
// skipped here: the H.264 decoder has already consumed their reference state.
#[derive(Default)]
struct Scheduled {
	latest: Slot,
	recycle: Vec<Vec<u8>>,
	recycle_bytes: usize,
	pending: std::collections::VecDeque<(platform::video::Picture, discord_voice::Presentation)>,
	bytes: usize,
}
impl Scheduled {
	/// Takes a recycled buffer under a brief lock so the multi-megabyte frame copy runs
	/// outside `Mutex<Scheduled>` without contending with the UI thread.
	fn take_recycle(&mut self) -> Vec<u8> {
		if let Some(buf) = self.recycle.pop() {
			self.recycle_bytes = self.recycle_bytes.saturating_sub(buf.capacity());
			return buf;
		}
		if self.latest.as_ref().is_some_and(|(_, fresh)| !*fresh) {
			self.latest
				.take()
				.map(|(picture, _)| picture.data)
				.unwrap_or_default()
		} else {
			Vec::new()
		}
	}

	fn push_prepared(
		&mut self,
		picture: platform::video::Picture,
		presentation: Option<discord_voice::Presentation>,
		now: Instant,
	) -> (bool, WakePlan) {
		let Some(presentation) = presentation else {
			if let Some((old, _)) = self.latest.replace((picture, true)) {
				self.recycle_buffer(old.data);
			}
			return (true, WakePlan::Now);
		};
		if !presentation.is_current() {
			self.recycle_buffer(picture.data);
			return (false, WakePlan::None);
		}
		let required = picture.data.capacity();
		if required > DECODED_BUDGET {
			return (false, WakePlan::None);
		}
		let prev_head_deadline = self.pending.front().map(|(_, stamp)| stamp.deadline(now));
		while self.pending.len() >= MAX_PENDING_PICTURES
			|| self.bytes
				+ required + self
				.latest
				.as_ref()
				.map_or(0, |(latest, _)| latest.data.capacity())
				> DECODED_BUDGET
		{
			let Some((old, _)) = self.pending.pop_front() else {
				self.recycle_buffer(picture.data);
				return (false, WakePlan::None);
			};
			self.bytes -= old.data.capacity();
			self.recycle_buffer(old.data);
		}
		self.bytes += required;
		self.pending.push_back((picture, presentation));
		let head_deadline = self.pending.front().expect("pushed frame").1.deadline(now);
		let lead_now = now + PRESENT_LEAD;
		let wake = if head_deadline <= lead_now {
			WakePlan::Now
		} else if prev_head_deadline.is_none_or(|prev| head_deadline < prev) {
			WakePlan::After(
				head_deadline
					.saturating_duration_since(lead_now)
					.max(Duration::from_millis(1)),
			)
		} else {
			WakePlan::None
		};
		(true, wake)
	}

	#[cfg(test)]
	fn store(&mut self, frame: discord_voice::RemoteFrame<'_>) -> bool {
		self.store_at(frame, Instant::now()).0
	}

	#[cfg(test)]
	fn store_at(
		&mut self,
		frame: discord_voice::RemoteFrame<'_>,
		now: Instant,
	) -> (bool, WakePlan) {
		if !frame.picture.is_valid() || frame.picture.data.len() > DECODED_BUDGET {
			return (false, WakePlan::None);
		}
		if frame
			.presentation
			.as_ref()
			.is_some_and(|stamp| !stamp.is_current())
		{
			return (false, WakePlan::None);
		}
		let data = copy_picture_bytes(self.take_recycle(), frame.picture.data);
		let picture = frame.picture.with_data(data);
		self.push_prepared(picture, frame.presentation, now)
	}

	fn advance(&mut self, now: Instant) -> Option<Instant> {
		while let Some((_, stamp)) = self.pending.front() {
			if stamp.is_current() && stamp.deadline(now) > now {
				return Some(stamp.deadline(now));
			}
			let (picture, stamp) = self.pending.pop_front().expect("front exists");
			self.bytes -= picture.data.capacity();
			if stamp.is_current() {
				if let Some((old, _)) = self.latest.replace((picture, true)) {
					self.recycle_buffer(old.data);
				}
			} else {
				self.recycle_buffer(picture.data);
			}
		}
		None
	}
	fn take_fresh(&mut self) -> Option<platform::video::Picture> {
		if self.latest.as_ref().is_some_and(|(_, fresh)| *fresh) {
			self.latest.take().map(|(picture, _)| picture)
		} else {
			None
		}
	}
	fn recycle_buffer(&mut self, mut data: Vec<u8>) {
		let cap = data.capacity();
		if cap > 0
			&& self.recycle.len() < MAX_RECYCLED_BUFFERS
			&& cap <= MAX_RECYCLED_BYTES
			&& self
				.recycle_bytes
				.checked_add(cap)
				.is_some_and(|next| next <= MAX_RECYCLED_BYTES)
		{
			data.clear();
			self.recycle_bytes += cap;
			self.recycle.push(data);
		}
	}
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Context {
	generation: u64,
	channel: Id,
	request: u64,
	stream_request: u64,
	streamer: Id,
}
struct Pending {
	context: Context,
	user: Id,
	peer: Option<Id>,
	session: Zeroizing<String>,
	identity: Arc<Identity>,
	audio: Option<std::sync::mpsc::SyncSender<discord_voice::PlaybackFrame>>,
	rtc: Option<(Id, Id)>,
	server: Option<(voice::Secret, String)>,
	started: Instant,
}
#[derive(Clone, Copy)]
enum Notice {
	Status(&'static str),
	Failed(&'static str),
}
struct Live {
	context: Context,
	task: JoinHandle<()>,
	events: watch::Receiver<Option<Notice>>,
	frames: Arc<Mutex<Scheduled>>,
	/// Level of this stream alone in percent; `0` while it is muted.
	volume: Arc<std::sync::atomic::AtomicU8>,
	visible: Arc<std::sync::atomic::AtomicBool>,
	popout_target: Arc<std::sync::atomic::AtomicBool>,
}

#[derive(Default)]
struct StreamSlot {
	pending: Option<Pending>,
	live: Option<Live>,
	/// The streamer stopped or Discord failed this view; cleared on the next poll.
	ended: Option<(ui::design::Level, &'static str)>,
	/// Context kept when `pending` failed to start so Step 2 still sends `StopWatching`.
	ended_context: Option<Context>,
	status: &'static str,
	/// Cached texture upload label for this streamer.
	label: String,
	/// GPU texture behind this streamer's tile in `ui.voice_stream_views`.
	texture: crate::gpu_video::VideoTexture,
}

impl StreamSlot {
	fn stop(&mut self) {
		self.pending = None;
		self.ended = None;
		self.ended_context = None;
		if let Some(live) = self.live.take() {
			live.task.abort();
			drop(live);
			platform::memory::release_freed_memory();
		}
		self.texture = Default::default();
	}
	fn context(&self) -> Option<Context> {
		self.pending
			.as_ref()
			.map(|pending| pending.context)
			.or_else(|| self.live.as_ref().map(|live| live.context))
			.or(self.ended_context)
	}
}

impl Drop for StreamSlot {
	fn drop(&mut self) {
		self.stop();
	}
}

struct AudioLane {
	streamer: Id,
	rx: std::sync::mpsc::Receiver<discord_voice::PlaybackFrame>,
	queue: std::collections::VecDeque<discord_voice::PlaybackFrame>,
	volume: Arc<std::sync::atomic::AtomicU8>,
}

/// Takes one frame from every stream, each at its own level, and mixes them. Streams whose
/// connection ended are dropped.
fn mix_lanes(lanes: &mut Vec<AudioLane>) -> Option<discord_voice::PlaybackFrame> {
	let mut mixed: Option<discord_voice::PlaybackFrame> = None;
	lanes.retain_mut(|lane| {
		let mut alive = true;
		for _ in 0..8 {
			match lane.rx.try_recv() {
				Ok(frame) => {
					if lane.queue.len() >= 4 {
						lane.queue.pop_front();
					}
					lane.queue.push_back(frame);
				}
				Err(std::sync::mpsc::TryRecvError::Empty) => break,
				Err(std::sync::mpsc::TryRecvError::Disconnected) => {
					alive = false;
					break;
				}
			}
		}
		if let Some(mut frame) = lane.queue.pop_front() {
			let volume = lane.volume.load(std::sync::atomic::Ordering::Acquire);
			if volume == 0 {
				if let Some(presentation) = &frame.presentation {
					presentation.clear_audio_wait();
				}
			} else {
				frame.apply_volume(u16::from(volume));
				if let Some(dst) = mixed.as_mut() {
					dst.mix_stream(frame);
				} else {
					mixed = Some(frame);
				}
			}
		}
		alive
	});
	mixed
}

#[derive(Default)]
struct MixerState {
	lanes: Vec<AudioLane>,
	running: bool,
}

#[derive(Default)]
struct StreamAudioMixer {
	state: Arc<Mutex<MixerState>>,
	task: Option<JoinHandle<()>>,
}

impl StreamAudioMixer {
	fn stop(&mut self) {
		if let Some(task) = self.task.take() {
			task.abort();
		}
		if let Ok(mut state) = self.state.lock() {
			state.lanes.clear();
			state.running = false;
		}
	}

	fn remove(&mut self, streamer: Id) {
		let empty = if let Ok(mut state) = self.state.lock() {
			state.lanes.retain(|lane| lane.streamer != streamer);
			if state.lanes.is_empty() {
				state.running = false;
				true
			} else {
				false
			}
		} else {
			false
		};
		if empty && let Some(task) = self.task.take() {
			task.abort();
		}
	}

	fn add_lane(
		&mut self,
		runtime: &Runtime,
		streamer: Id,
		volume: Arc<std::sync::atomic::AtomicU8>,
		output: std::sync::mpsc::SyncSender<discord_voice::PlaybackFrame>,
	) -> std::sync::mpsc::SyncSender<discord_voice::PlaybackFrame> {
		let (tx, rx) = std::sync::mpsc::sync_channel(8);
		let needs_task = if let Ok(mut state) = self.state.lock() {
			state.lanes.retain(|lane| lane.streamer != streamer);
			if state.lanes.len() < voice::MAX_WATCHED_STREAMS {
				state.lanes.push(AudioLane {
					streamer,
					rx,
					queue: std::collections::VecDeque::with_capacity(4),
					volume,
				});
			}
			let spawn = !state.lanes.is_empty() && !state.running;
			if spawn {
				state.running = true;
			}
			spawn
		} else {
			false
		};
		if needs_task {
			if let Some(old) = self.task.take() {
				old.abort();
			}
			let state = self.state.clone();
			self.task = Some(runtime.spawn(async move {
				let mut tick = tokio::time::interval(Duration::from_millis(20));
				tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
				loop {
					tick.tick().await;
					let mixed = {
						let Ok(mut guard) = state.lock() else {
							break;
						};
						if guard.lanes.is_empty() {
							guard.running = false;
							break;
						}
						mix_lanes(&mut guard.lanes)
					};
					if let Some(frame) = mixed
						&& matches!(
							output.try_send(frame),
							Err(std::sync::mpsc::TrySendError::Disconnected(_))
						) {
						if let Ok(mut guard) = state.lock() {
							guard.running = false;
						}
						break;
					}
				}
			}));
		}
		tx
	}
}

impl Drop for StreamAudioMixer {
	fn drop(&mut self) {
		self.stop();
	}
}

#[derive(Default)]
pub(super) struct Watch {
	slots: std::collections::BTreeMap<Id, StreamSlot>,
	mixer: StreamAudioMixer,
	pending_commands: std::collections::VecDeque<Command>,
	sequence: u64,
}
impl Watch {
	pub fn stop(&mut self) {
		self.mixer.stop();
		self.pending_commands.clear();
		for slot in self.slots.values_mut() {
			slot.stop();
		}
		self.slots.clear();
	}
	/// Take negotiation secrets before the UI reduces the event. Nothing is persisted.
	pub fn observe(&mut self, state: &State, event: &mut Event) {
		let Event::Voice(voice::Event::Watch {
			channel,
			request,
			stream_request,
			streamer,
			event,
		}) = event
		else {
			return;
		};
		let Some(slot) = self.slots.get_mut(streamer) else {
			return;
		};
		let Some(context) = slot.context() else {
			return;
		};
		if context.generation != state.generation
			|| (
				context.channel,
				context.request,
				context.stream_request,
				context.streamer,
			) != (*channel, *request, *stream_request, *streamer)
		{
			return;
		}
		match event {
			screen::Event::Created {
				rtc_server,
				rtc_channel,
			} => {
				if let Some(pending) = &mut slot.pending {
					pending.rtc = Some((*rtc_server, *rtc_channel));
				}
			}
			screen::Event::Server { token, endpoint } => {
				if let Some(pending) = &mut slot.pending {
					match (
						token.take(),
						endpoint
							.take()
							.filter(|endpoint| !endpoint.trim().is_empty()),
					) {
						(Some(token), Some(endpoint)) => pending.server = Some((token, endpoint)),
						// A null or empty endpoint means Discord is still allocating the stream server.
						(_, None) => pending.server = None,
						(None, Some(_)) => {
							slot.ended = Some((
								ui::design::Level::Warning,
								"Discord omitted the stream connection token",
							));
						}
					}
				}
			}
			screen::Event::Deleted { reason } => {
				slot.ended = Some((
					ui::design::Level::Info,
					reason.unwrap_or("The stream ended"),
				));
			}
			screen::Event::Failed(message) => {
				slot.ended = Some((ui::design::Level::Warning, message));
			}
			screen::Event::Viewers { .. } => {}
		}
	}
	pub fn poll(
		&mut self,
		runtime: &Runtime,
		state: &mut State,
		ui: &mut ui::MessagingUi,
		ctx: &egui::Context,
		call: Option<super::screen::Call<'_>>,
		audio: Option<std::sync::mpsc::SyncSender<discord_voice::PlaybackFrame>>,
	) -> Option<Command> {
		let active_call = state
			.voice
			.active
			.as_ref()
			.filter(|active| active.phase != voice::Phase::Failed)
			.map(|active| (state.generation, active.channel, active.request));
		let mut wanted_streamers: Vec<Id> = state
			.voice
			.active
			.as_ref()
			.filter(|active| active.phase != voice::Phase::Failed)
			.map_or_else(Vec::new, |active| {
				active
					.watching
					.iter()
					.copied()
					.take(voice::MAX_WATCHED_STREAMS)
					.collect()
			});

		// 1. Stop any slot that is no longer wanted or belongs to an earlier call.
		let stale: Vec<Id> =
			self.slots
				.iter()
				.filter_map(|(&streamer, slot)| {
					let context = slot.context()?;
					let keep = !state.demo
						&& active_call.is_some_and(|(generation, ch, req)| {
							generation == context.generation
								&& ch == context.channel && req == context.request
								&& wanted_streamers.contains(&streamer)
						});
					(!keep).then_some(streamer)
				})
				.collect();
		for streamer in stale {
			if let Some(mut slot) = self.slots.remove(&streamer) {
				if let Some(context) = slot.context()
					&& context.generation == state.generation
					&& !state.demo
				{
					self.pending_commands
						.push_back(Command::Voice(voice::Command::StopWatching {
							channel: context.channel,
							request: context.request,
							stream_request: context.stream_request,
						}));
				}
				slot.stop();
			}
			self.mixer.remove(streamer);
			ui.voice_stream_muted_ids.remove(&streamer);
		}

		// 2. Drain ended slots individually so one stream failing never interrupts others.
		let ended_ids: Vec<Id> = self
			.slots
			.iter()
			.filter_map(|(&streamer, slot)| slot.ended.is_some().then_some(streamer))
			.collect();
		for streamer in ended_ids {
			if let Some(mut slot) = self.slots.remove(&streamer) {
				let context = slot.context();
				let ended = slot.ended.take();
				slot.stop();
				self.mixer.remove(streamer);
				ui.voice_stream_muted_ids.remove(&streamer);
				wanted_streamers.retain(|id| *id != streamer);
				if let Some((level, message)) = ended {
					if level != ui::design::Level::Info {
						diagnostics::record_fields(
							diagnostics::Category::Voice,
							diagnostics::Level::Error,
							"watch_failed",
							&[("reason", diagnostics::Value::Text(message))],
						);
					}
					ui.toasts.push(level, message);
					state.stop_watching_stream(streamer);
					if let Some(context) =
						context.filter(|context| context.generation == state.generation)
					{
						self.pending_commands.push_back(Command::Voice(
							voice::Command::StopWatching {
								channel: context.channel,
								request: context.request,
								stream_request: context.stream_request,
							},
						));
					}
				}
			}
		}

		if state.demo {
			ui.voice_stream_statuses.clear();
			for &streamer in &wanted_streamers {
				ui.voice_stream_statuses
					.push((streamer, "Offline preview · no stream is received"));
			}
			ui.voice_stream_status = if wanted_streamers.is_empty() {
				""
			} else {
				"Offline preview · no stream is received"
			};
			return self.next_command(ctx);
		}

		// 3. Open new watch negotiations for newly selected streamers.
		let mut unavailable_status = None;
		if let Some((generation, channel, request)) = active_call {
			for &streamer in &wanted_streamers {
				if self.slots.contains_key(&streamer)
					|| self.slots.len() >= voice::MAX_WATCHED_STREAMS
				{
					continue;
				}
				let Some(call_ref) = call.as_ref().filter(|call| {
					call.generation == generation
						&& call.channel == channel
						&& call.request == request
				}) else {
					unavailable_status = Some("Connect the call before watching a stream");
					continue;
				};
				self.sequence = self.sequence.wrapping_add(1).max(1);
				let context = Context {
					generation,
					channel,
					request,
					stream_request: self.sequence,
					streamer,
				};
				let slot = StreamSlot {
					pending: Some(Pending {
						context,
						user: call_ref.user,
						peer: call_ref.peer,
						session: Zeroizing::new(call_ref.session.to_owned()),
						identity: call_ref.identity.clone(),
						audio: audio.clone(),
						rtc: None,
						server: None,
						started: Instant::now(),
					}),
					live: None,
					ended: None,
					ended_context: None,
					status: "Requesting the stream…",
					label: format!("remote-stream-{}", streamer.0),
					texture: Default::default(),
				};
				self.slots.insert(streamer, slot);
				self.pending_commands
					.push_back(Command::Voice(voice::Command::WatchStream {
						channel,
						request,
						stream_request: context.stream_request,
						streamer,
					}));
			}
		}

		// 4. Advance pending negotiations, start transports, and upload fresh frames per stream.
		let (hidden, wake_viewport) = voice_video_visibility(ctx, ui.voice_popout_open);
		let use_popout_target = wake_viewport == voice_popout_viewport_id();
		let generate_mips = !ui.is_voice_fullscreen();
		for (&streamer, slot) in &mut self.slots {
			if let Some(pending) = &slot.pending {
				let elapsed = pending.started.elapsed();
				if elapsed >= SIGNAL_TIMEOUT {
					slot.ended = Some((
						ui::design::Level::Warning,
						"Discord did not provide the stream connection; try again",
					));
					ctx.request_repaint();
				} else {
					ctx.request_repaint_after(SIGNAL_TIMEOUT.saturating_sub(elapsed));
				}
			}
			let ready_pending = if slot.ended.is_none()
				&& slot
					.pending
					.as_ref()
					.is_some_and(|pending| pending.rtc.is_some() && pending.server.is_some())
			{
				slot.pending.take()
			} else {
				None
			};
			if let Some(pending) = ready_pending {
				let context = pending.context;
				let volume = Arc::new(std::sync::atomic::AtomicU8::new(
					ui.voice_stream_volume_for(streamer),
				));
				let lane_audio = pending
					.audio
					.clone()
					.map(|out| self.mixer.add_lane(runtime, streamer, volume.clone(), out));
				if let Err(error) = start_slot(
					slot,
					runtime,
					pending,
					lane_audio,
					volume,
					!hidden,
					use_popout_target,
					ctx,
				) {
					slot.ended_context = Some(context);
					slot.ended = Some((ui::design::Level::Warning, error));
					ctx.request_repaint();
				}
			}
			let stream_volume = ui.voice_stream_volume_for(streamer);
			if let Some(live) = &mut slot.live {
				live.volume
					.store(stream_volume, std::sync::atomic::Ordering::Release);
				live.visible
					.store(!hidden, std::sync::atomic::Ordering::Release);
				live.popout_target
					.store(use_popout_target, std::sync::atomic::Ordering::Release);
				match *live.events.borrow_and_update() {
					Some(Notice::Status(status)) => slot.status = status,
					Some(Notice::Failed(error)) => {
						slot.ended = Some((ui::design::Level::Warning, error));
						ctx.request_repaint();
					}
					None => {}
				}
				if live.task.is_finished() && slot.ended.is_none() {
					slot.ended = Some((ui::design::Level::Warning, "The stream connection ended"));
					ctx.request_repaint();
				}
				let ready_picture = match live.frames.try_lock() {
					Ok(mut queue) => {
						let now = Instant::now();
						let lead_now = now + PRESENT_LEAD;
						if let Some(deadline) = queue.advance(lead_now)
							&& !hidden
						{
							ctx.request_repaint_after_for(
								deadline
									.saturating_duration_since(lead_now)
									.max(Duration::from_millis(1)),
								wake_viewport,
							);
						}
						queue.take_fresh()
					}
					Err(_) => {
						if !hidden {
							ctx.request_repaint_of(wake_viewport);
						}
						None
					}
				};
				if let Some(picture) = ready_picture {
					if !hidden {
						if slot.label.is_empty() {
							slot.label = format!("remote-stream-{}", streamer.0);
						}
						if slot
							.texture
							.upload_with_mips(ctx, &slot.label, picture.borrow(), generate_mips)
							.is_some()
						{
							slot.status = "Watching the stream";
						}
					}
					if let Ok(mut queue) = live.frames.try_lock() {
						queue.recycle_buffer(picture.data);
					}
				}
			} else {
				slot.texture = Default::default();
			}
		}

		// 5. Publish all watched stream textures & statuses to the UI in selection order.
		ui.voice_stream_views.clear();
		ui.voice_stream_statuses.clear();
		for &streamer in &wanted_streamers {
			if let Some(slot) = self.slots.get(&streamer) {
				if let Some(tex) = slot.texture.texture() {
					ui.voice_stream_views.push((streamer, tex));
				}
				ui.voice_stream_statuses.push((streamer, slot.status));
			} else if let Some(status) = unavailable_status {
				ui.voice_stream_statuses.push((streamer, status));
			}
		}
		ui.voice_stream_view = wanted_streamers
			.last()
			.and_then(|primary| {
				ui.voice_stream_views
					.iter()
					.find(|(id, _)| id == primary)
					.map(|(_, tex)| *tex)
			})
			.or_else(|| ui.voice_stream_views.first().map(|(_, tex)| *tex));
		ui.voice_stream_status = wanted_streamers
			.last()
			.and_then(|primary| self.slots.get(primary).map(|slot| slot.status))
			.or(unavailable_status)
			.unwrap_or("");
		self.next_command(ctx)
	}

	fn next_command(&mut self, ctx: &egui::Context) -> Option<Command> {
		let next = self.pending_commands.pop_front();
		if !self.pending_commands.is_empty() {
			ctx.request_repaint();
		}
		next
	}
}

#[allow(clippy::too_many_arguments)]
fn start_slot(
	slot: &mut StreamSlot,
	runtime: &Runtime,
	mut pending: Pending,
	audio: Option<std::sync::mpsc::SyncSender<discord_voice::PlaybackFrame>>,
	volume: Arc<std::sync::atomic::AtomicU8>,
	initially_visible: bool,
	initially_popout: bool,
	ctx: &egui::Context,
) -> Result<(), &'static str> {
	let (rtc_server, rtc_channel) = pending.rtc.take().ok_or("Missing stream RTC identity")?;
	let (token, endpoint) = pending.server.take().ok_or("Missing stream server")?;
	let session = voice::Secret::new(pending.session.to_string())
		.map_err(|_| "Invalid stream voice session")?;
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
	let frames = Arc::new(Mutex::new(Scheduled::default()));
	let visible = Arc::new(std::sync::atomic::AtomicBool::new(initially_visible));
	let popout_target = Arc::new(std::sync::atomic::AtomicBool::new(initially_popout));
	let queue = frames.clone();
	let sink_visible = visible.clone();
	let sink_volume = volume.clone();
	let sink_popout = popout_target.clone();
	let wake = ctx.clone();
	let streamer = pending.context.streamer.0;
	let sink: discord_voice::VideoSink = Arc::new(move |frame: discord_voice::RemoteFrame| {
		if frame.user != streamer {
			return;
		}
		if sink_volume.load(std::sync::atomic::Ordering::Acquire) == 0
			&& let Some(presentation) = &frame.presentation
		{
			presentation.clear_audio_wait();
		}
		// Check visibility FIRST so hidden/minimized windows do zero multi-MB memcpy while
		// the H.264 decoder keeps its reference state intact.
		if !sink_visible.load(std::sync::atomic::Ordering::Acquire) {
			return;
		}
		if !frame.picture.is_valid() || frame.picture.data.len() > DECODED_BUDGET {
			return;
		}
		if frame
			.presentation
			.as_ref()
			.is_some_and(|stamp| !stamp.is_current())
		{
			return;
		}
		// Copy the multi-megabyte YUV plane outside `Mutex<Scheduled>` so the UI thread's
		// `try_lock()` never contends with decoder copies. Preserves `Layout::Nv12Strided` verbatim.
		let recycled = match queue.lock() {
			Ok(mut guard) => guard.take_recycle(),
			Err(_) => return,
		};
		let data = copy_picture_bytes(recycled, frame.picture.data);
		let picture = frame.picture.with_data(data);
		let wake_plan = match queue.lock() {
			Ok(mut guard) => {
				guard
					.push_prepared(picture, frame.presentation, Instant::now())
					.1
			}
			Err(_) => return,
		};
		if !sink_visible.load(std::sync::atomic::Ordering::Acquire) {
			return;
		}
		let target = if sink_popout.load(std::sync::atomic::Ordering::Acquire) {
			voice_popout_viewport_id()
		} else {
			egui::ViewportId::ROOT
		};
		match wake_plan {
			WakePlan::None => {}
			WakePlan::Now => wake.request_repaint_of(target),
			WakePlan::After(wait) => wake.request_repaint_after_for(wait, target),
		}
	});
	let (send, events) = watch::channel(None);
	let wake = ctx.clone();
	let identity = pending.identity;
	let task = runtime.spawn(async move {
		let (status_send, status_wake) = (send.clone(), wake.clone());
		let result =
			discord_voice::watch_stream(credentials, identity, sink, audio, move |event| {
				let status = match event {
					Status::Connecting => "Connecting to the stream…",
					Status::Discovering => "Checking the stream network…",
					Status::TransportReady | Status::Securing => "Securing the stream…",
					Status::WaitingForPeer => "Waiting for the streamer…",
					Status::Ready { .. } => "Stream secured · waiting for video",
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
		if let Err(error) = result {
			send.send_replace(Some(Notice::Failed(error)));
		}
		wake.request_repaint();
	});
	slot.status = "Connecting to the stream…";
	slot.live = Some(Live {
		context: pending.context,
		task,
		events,
		frames,
		volume,
		visible,
		popout_target,
	});
	Ok(())
}

impl Drop for Watch {
	fn drop(&mut self) {
		self.stop();
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn each_watched_stream_keeps_its_own_level() {
		let (first, second) = (Id(1), Id(2));
		let mut senders = Vec::new();
		let mut lanes = Vec::new();
		for streamer in [first, second] {
			let (send, rx) = std::sync::mpsc::sync_channel(8);
			senders.push(send);
			lanes.push(AudioLane {
				streamer,
				rx,
				queue: Default::default(),
				volume: Arc::new(std::sync::atomic::AtomicU8::new(100)),
			});
		}
		let mut ui = ui::MessagingUi::default();
		let mut play = |ui: &ui::MessagingUi| {
			senders[0].send([0.1; 960].into()).unwrap();
			senders[1].send([0.2; 960].into()).unwrap();
			for lane in &lanes {
				lane.volume.store(
					ui.voice_stream_volume_for(lane.streamer),
					std::sync::atomic::Ordering::Release,
				);
			}
			mix_lanes(&mut lanes).map(|frame| (frame.samples[0] * 100.0).round())
		};
		assert_eq!(play(&ui), Some(30.0));
		// The stream opened last used to silence every other one.
		ui.voice_stream_muted_ids.insert(second);
		assert_eq!(play(&ui), Some(10.0));
		assert_eq!(ui.voice_stream_volume(), 100);
		ui.voice_stream_muted_ids = [first].into();
		assert_eq!(play(&ui), Some(20.0));
		ui.voice_stream_muted_ids.clear();
		ui.voice_stream_volumes.insert(second, 50);
		assert_eq!(play(&ui), Some(20.0));
		ui.voice_stream_muted_ids = [first, second].into();
		assert_eq!(play(&ui), None);
	}
	#[test]
	fn watch_survives_call_recovery_until_its_selection_ends() {
		let runtime = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap();
		let mut state = test_support::voice_demo_state();
		state.demo = false;
		state.watch_stream(Id(3)).unwrap();
		let call = state.voice.active.as_ref().unwrap();
		let context = Context {
			generation: state.generation,
			channel: call.channel,
			request: call.request,
			stream_request: 2,
			streamer: Id(3),
		};
		let mut ui = ui::MessagingUi::default();
		let ctx = egui::Context::default();
		for failed in [false, true] {
			state.voice.active.as_mut().unwrap().watching = vec![context.streamer];
			let (_send, events) = watch::channel(None);
			let mut watch = Watch::default();
			watch.slots.insert(
				context.streamer,
				StreamSlot {
					pending: None,
					live: Some(Live {
						context,
						task: runtime.spawn(std::future::pending()),
						events,
						frames: Arc::new(Mutex::new(Scheduled::default())),
						volume: Arc::new(std::sync::atomic::AtomicU8::new(100)),
						visible: Arc::new(std::sync::atomic::AtomicBool::new(true)),
						popout_target: Arc::new(std::sync::atomic::AtomicBool::new(false)),
					}),
					ended: None,
					ended_context: None,
					status: "",
					label: String::new(),
					texture: Default::default(),
				},
			);
			for phase in [
				voice::Phase::Connected,
				voice::Phase::Securing,
				voice::Phase::ConnectingTransport,
				voice::Phase::OpeningAudio,
				voice::Phase::Waiting,
				voice::Phase::Connected,
			] {
				state.voice.active.as_mut().unwrap().phase = phase;
				assert!(
					watch
						.poll(&runtime, &mut state, &mut ui, &ctx, None, None)
						.is_none()
				);
				assert!(watch.slots.contains_key(&context.streamer));
			}
			if failed {
				state.voice.active.as_mut().unwrap().phase = voice::Phase::Failed;
			} else {
				state.stop_watching();
			}
			assert!(matches!(
				watch.poll(&runtime, &mut state, &mut ui, &ctx, None, None),
				Some(Command::Voice(voice::Command::StopWatching {
					channel,
					request,
					stream_request: 2,
				})) if channel == context.channel && request == context.request
			));
			assert!(watch.slots.is_empty());
		}
	}

	fn frame(width: u32, height: u32, data: &[u8]) -> discord_voice::RemoteFrame<'_> {
		discord_voice::RemoteFrame {
			presentation: None,
			user: 7,
			picture: platform::video::Picture {
				width,
				height,
				layout: platform::video::Layout::I420,
				color: platform::video::Color::WEBRTC,
				rotation: 0,
				data,
			},
		}
	}

	fn i420(width: u32, height: u32, value: u8) -> Vec<u8> {
		vec![value; platform::video::Layout::I420.len(width, height).unwrap()]
	}

	#[test]
	fn watch_reuses_the_frame_buffer_and_flags_only_updates() {
		let mut slot = None;
		assert!(store_frame(&mut slot, frame(2, 2, &i420(2, 2, 1))));
		let planes = slot.as_ref().unwrap().0.data.as_ptr();
		for value in 0..20 {
			slot.as_mut().unwrap().1 = false;
			assert!(store_frame(&mut slot, frame(2, 2, &i420(2, 2, value))));
			let (picture, fresh) = slot.as_ref().unwrap();
			assert!(*fresh);
			assert_eq!(picture.data.as_ptr(), planes);
			assert_eq!(picture.data, i420(2, 2, value));
		}
		// A smaller picture reuses the allocation too.
		assert!(store_frame(&mut slot, frame(1, 1, &i420(1, 1, 9))));
		let (picture, _) = slot.as_ref().unwrap();
		assert_eq!(picture.data.as_ptr(), planes);
		assert_eq!((picture.width, picture.height), (1, 1));
	}

	#[test]
	fn watch_invalid_frames_preserve_the_last_valid_picture() {
		let mut slot = None;
		assert!(store_frame(&mut slot, frame(1, 1, &i420(1, 1, 4))));
		let planes = slot.as_ref().unwrap().0.data.as_ptr();
		for invalid in [
			frame(0, 1, &[]),
			frame(1, 0, &[]),
			frame(1, 1, &[0; 2]),
			frame(u32::MAX, u32::MAX, &[]),
		] {
			assert!(!store_frame(&mut slot, invalid));
			let (picture, _) = slot.as_ref().unwrap();
			assert_eq!(picture.data.as_ptr(), planes);
			assert_eq!((picture.width, picture.height), (1, 1));
		}
	}

	#[test]
	fn watch_releases_large_capacity_after_a_resolution_drop() {
		let mut slot = None;
		assert!(store_frame(
			&mut slot,
			frame(1920, 1080, &i420(1920, 1080, 0))
		));
		assert!(store_frame(&mut slot, frame(16, 16, &i420(16, 16, 0))));
		let (picture, _) = slot.take().unwrap();
		assert_eq!(picture.data.len(), 16 * 16 * 3 / 2);
		assert!(picture.data.capacity() <= 16 * 16 * 6);
	}

	#[test]
	fn watch_resolution_growth_does_not_double_the_capacity() {
		let mut slot = None;
		assert!(store_frame(
			&mut slot,
			frame(1600, 900, &i420(1600, 900, 0))
		));
		assert!(store_frame(
			&mut slot,
			frame(1920, 1080, &i420(1920, 1080, 0))
		));
		let (picture, _) = slot.take().unwrap();
		assert_eq!(picture.data.len(), 1920 * 1080 * 3 / 2);
		assert!(picture.data.capacity() <= 1920 * 1080 * 3 / 2);
	}
	#[test]
	fn decoded_stream_pictures_wait_for_presentation_and_pressure_skips_only_decoded_frames() {
		let now = Instant::now();
		let mut queue = Scheduled::default();
		// 1080p YUV reaches `MAX_PENDING_PICTURES` (8) well inside `DECODED_BUDGET` (64 MiB).
		let pixels = i420(1920, 1080, 4);
		// First future frame schedules a delayed wakeup; subsequent later frames do not force
		// redundant immediate repaints while the earlier head is pending.
		let mut first = frame(1920, 1080, &pixels);
		first.presentation = Some(discord_voice::Presentation::new(
			now + Duration::from_millis(100),
		));
		let (stored, wake) = queue.store_at(first, now);
		assert!(stored);
		assert_eq!(wake, WakePlan::After(Duration::from_millis(96)));
		for n in 1..16 {
			let mut picture = frame(1920, 1080, &pixels);
			picture.presentation = Some(discord_voice::Presentation::new(
				now + Duration::from_millis(100 + n * 16),
			));
			let (stored, wake) = queue.store_at(picture, now);
			assert!(stored);
			assert_eq!(wake, WakePlan::None);
		}
		assert_eq!(queue.pending.len(), MAX_PENDING_PICTURES);
		assert!(queue.bytes <= DECODED_BUDGET);
		assert!(queue.latest.is_none());
		// Frames 8..=15 remain pending; head is n=8 -> 100 + 8*16 = 228 ms.
		assert_eq!(queue.advance(now), Some(now + Duration::from_millis(228)));
		// Advancing to n=14 (324 ms) leaves n=15 (340 ms) pending.
		queue.advance(now + Duration::from_millis(324));
		assert_eq!(queue.pending.len(), 1);
		assert!(queue.latest.as_ref().unwrap().1);
		assert!(queue.bytes + queue.latest.as_ref().unwrap().0.data.capacity() <= DECODED_BUDGET);
		drop(queue);
		// A backend's 4K RGBA fallback reaches the byte bound before the eight-picture bound.
		let mut queue = Scheduled::default();
		let pixels = vec![4; 3840 * 2160 * 4];
		for n in 0..16 {
			let mut picture = frame(3840, 2160, &pixels);
			picture.picture.layout = platform::video::Layout::Rgba;
			picture.presentation = Some(discord_voice::Presentation::new(
				now + Duration::from_millis(100 + n * 16),
			));
			assert!(queue.store(picture));
		}
		assert_eq!(queue.pending.len(), 2);
		assert!(queue.bytes <= DECODED_BUDGET);
		queue.advance(now + Duration::from_secs(1));
		assert!(queue.pending.is_empty());
		assert_eq!(queue.bytes, 0);
		assert!(queue.latest.as_ref().unwrap().1);
	}

	#[test]
	fn watch_preserves_strided_nv12_layout_and_reuses_recycled_buffer() {
		let stride = platform::video::GPU_ROW_ALIGNMENT;
		let raw = vec![0x55_u8; stride * 3];
		let picture = platform::video::Picture::from_nv12_strided(
			6,
			2,
			stride,
			stride,
			platform::video::Color::WEBRTC,
			0,
			raw.as_slice(),
		)
		.expect("valid strided nv12");
		let mut queue = Scheduled::default();
		assert!(queue.store(discord_voice::RemoteFrame {
			presentation: None,
			user: 7,
			picture: picture.clone(),
		}));
		let first = queue.take_fresh().expect("fresh strided picture");
		assert_eq!(
			first.layout,
			platform::video::Layout::Nv12Strided {
				y_stride: stride as u32,
				uv_stride: stride as u32,
			}
		);
		let ptr = first.data.as_ptr();
		queue.recycle_buffer(first.data);
		assert_eq!(queue.recycle.len(), 1);
		assert!(queue.store(discord_voice::RemoteFrame {
			presentation: None,
			user: 7,
			picture: picture.clone(),
		}));
		let second = queue.take_fresh().expect("second strided picture");
		assert_eq!(second.data.as_ptr(), ptr);
		assert_eq!(second.layout, first.layout);
	}

	#[test]
	fn popout_visibility_keeps_stream_live_when_root_is_minimized() {
		let ctx = egui::Context::default();
		let popout_id = voice_popout_viewport_id();

		let mut root_minimized = egui::RawInput::default();
		root_minimized
			.viewports
			.entry(egui::ViewportId::ROOT)
			.or_default()
			.minimized = Some(true);
		root_minimized.viewports.insert(
			popout_id,
			egui::ViewportInfo {
				minimized: Some(false),
				occluded: Some(false),
				..Default::default()
			},
		);
		ctx.run_ui(root_minimized, |_| {
			// Without pop-out open, minimizing root hides streams and wakes root.
			assert_eq!(
				voice_video_visibility(&ctx, false),
				(true, egui::ViewportId::ROOT)
			);
			// With pop-out open and visible, minimizing root keeps streams live and wakes pop-out.
			assert_eq!(voice_video_visibility(&ctx, true), (false, popout_id));
		})
		.drop_without_applying_deltas();

		let mut popout_minimized = egui::RawInput::default();
		popout_minimized
			.viewports
			.entry(egui::ViewportId::ROOT)
			.or_default()
			.minimized = Some(false);
		popout_minimized.viewports.insert(
			popout_id,
			egui::ViewportInfo {
				minimized: Some(true),
				occluded: Some(false),
				..Default::default()
			},
		);
		ctx.run_ui(popout_minimized, |_| {
			// When the pop-out window itself is minimized, detached streams pause uploads.
			assert_eq!(voice_video_visibility(&ctx, true), (true, popout_id));
		})
		.drop_without_applying_deltas();
	}

	#[test]
	fn multi_stream_slots_negotiate_and_stop_independently() {
		let runtime = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap();
		let mut state = test_support::voice_demo_state();
		state.demo = false;
		let call_active = state.voice.active.as_mut().unwrap();
		call_active.phase = voice::Phase::Connected;
		call_active.participants.push(voice::Participant {
			user: Id(4),
			muted: false,
			deafened: false,
			server_muted: false,
			server_deafened: false,
			video: false,
			streaming: true,
		});
		let channel = call_active.channel;
		let request = call_active.request;
		assert!(state.watch_stream(Id(3)).is_some());
		assert!(state.watch_stream(Id(4)).is_some());

		let identity = Identity::generate();
		let generation = state.generation;
		let call = || super::super::screen::Call {
			generation,
			channel,
			request,
			user: Id(1),
			peer: None,
			session: "session-token",
			identity: identity.clone(),
		};
		let mut ui = ui::MessagingUi::default();
		let ctx = egui::Context::default();
		let mut watch = Watch::default();

		// Poll emits WatchStream commands for both streamers independently.
		let first = watch.poll(&runtime, &mut state, &mut ui, &ctx, Some(call()), None);
		let second = watch.poll(&runtime, &mut state, &mut ui, &ctx, Some(call()), None);
		let mut started = Vec::new();
		for cmd in [first, second] {
			if let Some(Command::Voice(voice::Command::WatchStream {
				streamer,
				stream_request,
				..
			})) = cmd
			{
				started.push((streamer, stream_request));
			}
		}
		assert_eq!(started.len(), 2);
		assert_eq!(watch.slots.len(), 2);

		// Ending stream Id(3) via gateway event stops only Id(3) and keeps Id(4) active.
		let req_3 = started
			.iter()
			.find(|(s, _)| *s == Id(3))
			.map(|(_, r)| *r)
			.unwrap();
		let mut deleted = Event::Voice(voice::Event::Watch {
			channel,
			request,
			stream_request: req_3,
			streamer: Id(3),
			event: screen::Event::Deleted { reason: None },
		});
		watch.observe(&state, &mut deleted);
		let stop_cmd = watch.poll(&runtime, &mut state, &mut ui, &ctx, Some(call()), None);
		assert!(matches!(
			stop_cmd,
			Some(Command::Voice(voice::Command::StopWatching {
				stream_request, ..
			})) if stream_request == req_3
		));
		assert!(!watch.slots.contains_key(&Id(3)));
		assert!(watch.slots.contains_key(&Id(4)));
		assert_eq!(state.voice.active.as_ref().unwrap().watching, vec![Id(4)]);
	}
}
