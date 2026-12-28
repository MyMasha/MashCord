//! Desktop ownership for one explicitly authorized voice session.
use client_core::{
	Command, Event, State,
	voice::{self, Phase, Secret},
};
use diagnostics::{Category, Level, Value};
use discord_voice::{
	Controls, Status,
	audio::{Audio, Devices},
};
use eframe::egui;
use model::{Id, notification_preferences::Sound};
use std::{
	sync::{Arc, OnceLock, mpsc},
	time::{Duration, Instant},
};
use tokio::{runtime::Runtime, sync::watch, task::JoinHandle};
use zeroize::Zeroizing;

fn permission_mutes_microphone(
	state: &State,
	channel: Id,
	push_to_talk: bool,
	ptt_active: bool,
) -> bool {
	!state.can_speak(channel)
		|| (state.permission(channel, model::permissions::USE_VAD) != Some(true)
			&& !(push_to_talk && ptt_active))
}

/// The studio profile sends the microphone untouched, so nothing gates it there.
fn auto_sensitivity(ui: &ui::MessagingUi) -> bool {
	ui.voice_extras.voice_auto_sensitivity
		&& ui.voice_processing.profile != model::voice_settings::InputProfile::Studio
}

/// How much other apps are lowered right now, following who speaks.
fn attenuation(
	extras: &model::user_settings::VoiceExtrasPreferences,
	own: Option<Id>,
	speaking: impl IntoIterator<Item = Id>,
) -> u8 {
	let heard = speaking.into_iter().any(|user| {
		if Some(user) == own {
			extras.voice_attenuation_self
		} else {
			extras.voice_attenuation_others
		}
	});
	if heard {
		extras.voice_attenuation_percent
	} else {
		0
	}
}

fn negotiated_media(confirmed: bool, media_ready: bool) -> bool {
	confirmed && media_ready
}
fn negotiated_phase(confirmed: bool, phase: Phase) -> Phase {
	if !confirmed && matches!(phase, Phase::Waiting | Phase::Connected) {
		Phase::Securing
	} else {
		phase
	}
}

fn end_negotiation(channel: Id, request: u64, established: bool) -> voice::Command {
	if established {
		voice::Command::Leave { channel, request }
	} else {
		voice::Command::AbandonSession { channel, request }
	}
}

const DEVICE_OPEN_TIMEOUT: Duration = Duration::from_secs(20);

fn device_wait(
	deadline: &mut Option<Instant>,
	pending: bool,
	now: Instant,
) -> Result<Option<Duration>, &'static str> {
	if !pending {
		*deadline = None;
		return Ok(None);
	}
	deadline
		.get_or_insert(now + DEVICE_OPEN_TIMEOUT)
		.checked_duration_since(now)
		.filter(|remaining| !remaining.is_zero())
		.map(Some)
		.ok_or(
			"Audio device opening timed out; check device selection and system microphone permission",
		)
}

struct Pending {
	generation: u64,
	channel: Id,
	request: u64,
	ring: bool,
	user: Id,
	peer: Option<Id>,
	guild: Option<Id>,
	session: Option<Secret>,
	negotiation_revision: Option<u64>,
	server: Option<(Secret, String)>,
	started: Instant,
	failed_candidate: bool,
	/// Whether an earlier live transport for this call already opened audio devices.
	had_audio: bool,
	/// Preserve joined cue/rejoin eligibility across a mid-call server migration or move.
	preserve_joined: bool,
	/// The gateway already accepted this session for this device, so a redial of it needs no
	/// new confirmation. New credentials clear this.
	confirmed: bool,
	/// Call identity shared with a running screen share; `None` creates a new one.
	identity: Option<Arc<discord_voice::Identity>>,
	/// Credentials to use when Discord names no new voice server after a move.
	fallback: Option<(Secret, String, u64)>,
}
impl Pending {
	fn confirm_transport(&self, revision: u64) -> Option<Command> {
		(!self.failed_candidate
			&& self.session.is_some()
			&& self.server.is_some()
			&& self.negotiation_revision == Some(revision)
			&& self.started.elapsed() < Duration::from_secs(30))
		.then_some(Command::Voice(voice::Command::ConfirmSession {
			channel: self.channel,
			request: self.request,
			revision,
		}))
	}
	fn accepts_confirmation(&self, channel: Id, request: u64, revision: u64) -> bool {
		self.channel == channel
			&& self.request == request
			&& self.confirm_transport(revision).is_some()
	}
	fn changed(&self, event: &voice::Event) -> bool {
		match event {
			voice::Event::State {
				request: Some(request),
				channel: Some(channel),
				user,
				session: Some(session),
				..
			} => {
				*request == self.request
					&& *channel == self.channel
					&& *user == self.user
					&& self
						.session
						.as_ref()
						.is_some_and(|old| old.expose() != session.expose())
			}
			voice::Event::Server {
				request,
				channel,
				token,
				endpoint,
				..
			} => {
				*request == self.request
					&& *channel == self.channel
					&& self.server.as_ref().is_none_or(|(old, address)| {
						token
							.as_ref()
							.is_none_or(|token| token.expose() != old.expose())
							|| endpoint.as_ref() != Some(address)
					})
			}
			_ => false,
		}
	}
}
enum PhaseNotice {
	WaitingForPeer,
	Progress(Phase),
	MediaReady(String),
}
#[derive(Default)]
struct NoticeState {
	transport_ready: Option<u64>,
	camera_available: Option<bool>,
	phase: Option<PhaseNotice>,
}
struct Live {
	generation: u64,
	channel: Id,
	request: u64,
	user: Id,
	peer: Option<Id>,
	ring_pending: bool,
	cues: CallCues,
	session: Zeroizing<String>,
	/// Sanitized voice server hostname for the RTC connection info popout.
	endpoint: Option<String>,
	/// The voice server this transport runs on, kept (zeroized on drop) so a network change
	/// can redial it without leaving the channel.
	server: (Secret, String),
	negotiation_revision: u64,
	/// When Discord last moved this session to another channel; its voice server may follow.
	moved: Option<Instant>,
	/// When Discord closed the voice socket, while the gateway may still report a move.
	closed: Option<Instant>,
	// Retained only until Gateway acknowledges the server-accepted local transport candidate.
	negotiation: Option<Pending>,
	media_ready: bool,
	waiting_for_peer: bool,
	identity: Arc<discord_voice::Identity>,
	audio: Audio,
	controls: watch::Sender<Controls>,
	events: Arc<std::sync::Mutex<NoticeState>>,
	// Terminal errors must survive a full progress queue; retain the first safe reason.
	failure: Arc<OnceLock<&'static str>>,
	speakers: watch::Receiver<[u64; 64]>,
	latency: watch::Receiver<ui::VoiceLatency>,
	task: JoinHandle<()>,
	devices: Devices,
	device_deadline: Option<Instant>,
	camera_frames: mpsc::SyncSender<discord_voice::camera_video::Frame>,
	camera_negotiated: bool,
	camera_clock: Instant,
	/// Latest decoded camera picture per remote user, replaced (never queued) by the decoder.
	remote_video: Arc<std::sync::Mutex<RemotePictures>>,
	/// Whether any viewport displaying remote cameras (root or pop-out) is currently visible.
	remote_video_visible: Arc<std::sync::atomic::AtomicBool>,
	/// Whether remote camera frame wakes should target the detached pop-out viewport.
	remote_video_popout: Arc<std::sync::atomic::AtomicBool>,
	/// Set when at least one remote camera picture has arrived, so audio-only calls skip
	/// per-frame remote-video mutex polling completely.
	remote_video_has_frames: Arc<std::sync::atomic::AtomicBool>,
	/// Whether either the root window or an active voice pop-out is focused and visible.
	ui_focused: Arc<std::sync::atomic::AtomicBool>,
	/// Whether focused voice status repaints should target the detached pop-out viewport.
	status_popout: Arc<std::sync::atomic::AtomicBool>,
	/// Whether this call already opened audio before a server migration or automatic rejoin.
	had_audio: bool,
	/// Decoded audio of a watched stream, mixed into this call's playback.
	stream_audio: mpsc::SyncSender<discord_voice::PlaybackFrame>,
}

#[derive(Default)]
struct CallCues {
	joined: bool,
	/// This transport reconnects a call that was already announced.
	reconnecting: bool,
	peers: Option<[u64; voice::MAX_PARTICIPANTS]>,
	/// Peers announcing Go Live in the last snapshot; the local share cues itself.
	streamers: Option<[u64; voice::MAX_PARTICIPANTS]>,
}
impl CallCues {
	fn poll(
		&mut self,
		ready: bool,
		gateway_connected: bool,
		owner: Id,
		participants: &[voice::Participant],
	) -> Option<Sound> {
		let joined = !self.joined && ready;
		self.joined |= ready;
		if !self.joined {
			return None;
		}
		let cue = (joined && !self.reconnecting).then_some(Sound::UserJoin);
		if !gateway_connected {
			self.peers = None;
			return cue;
		}
		let mut peers = [0; voice::MAX_PARTICIPANTS];
		let mut streamers = [0; voice::MAX_PARTICIPANTS];
		let mut streaming = streamers.iter_mut();
		for (slot, participant) in peers.iter_mut().zip(
			participants
				.iter()
				.filter(|participant| participant.user != owner),
		) {
			*slot = participant.user.0;
			if participant.streaming
				&& let Some(stream) = streaming.next()
			{
				*stream = participant.user.0;
			}
		}
		let previous_streamers = self
			.streamers
			.replace(streamers)
			.unwrap_or([0; voice::MAX_PARTICIPANTS]);
		// Discord ranks a new stream above membership changes made in the same update.
		let stream_cue = self
			.peers
			.is_some_and(|_| {
				streamers
					.iter()
					.any(|user| *user != 0 && !previous_streamers.contains(user))
			})
			.then_some(Sound::ScreenShareOn);
		// ponytail: membership scans are capped at 64 IDs; no per-frame set allocation.
		let membership_cue = self.peers.replace(peers).and_then(|previous| {
			if previous
				.iter()
				.any(|user| *user != 0 && !peers.contains(user))
			{
				Some(Sound::UserLeave)
			} else {
				peers
					.iter()
					.any(|user| *user != 0 && !previous.contains(user))
					.then_some(Sound::UserJoin)
			}
		});
		cue.or(stream_cue).or(membership_cue)
	}
}
/// Remote cameras kept as textures at once; matches the transport's source limit.
const MAX_REMOTE_VIDEO: usize = 16;
/// Maximum recycled byte buffers retained for remote cameras.
const MAX_REMOTE_RECYCLE: usize = 4;
/// Cumulative byte ceiling for recycled remote camera buffers (32 MiB).
const MAX_REMOTE_RECYCLE_BYTES: usize = 32 * 1024 * 1024;
/// Largest single remote camera picture accepted (32 MiB, covers 4K planar YUV or RGBA).
const MAX_REMOTE_FRAME_BYTES: usize = 32 * 1024 * 1024;

fn copy_remote_bytes(mut data: Vec<u8>, source: &[u8]) -> Vec<u8> {
	let len = source.len();
	if data.capacity() > 1024 * 1024 && data.capacity() > len.saturating_mul(4) {
		// Release an oversized previous allocation while keeping ordinary resize reuse.
		data = Vec::new();
	}
	data.clear();
	data.reserve_exact(len);
	data.extend_from_slice(source);
	data
}

/// Latest native picture per remote camera plus a bounded recycle pool so multi-MB plane
/// copies and GPU uploads both run completely outside `Mutex<RemotePictures>`.
#[derive(Default)]
struct RemotePictures {
	slots: Vec<(u64, platform::video::Picture, bool)>,
	recycle: Vec<Vec<u8>>,
	recycle_bytes: usize,
}

impl RemotePictures {
	fn can_accept(&self, user: u64) -> bool {
		self.slots.iter().any(|(id, _, _)| *id == user) || self.slots.len() < MAX_REMOTE_VIDEO
	}

	fn take_recycle(&mut self, user: u64) -> Vec<u8> {
		if let Some(buf) = self.recycle.pop() {
			self.recycle_bytes = self.recycle_bytes.saturating_sub(buf.capacity());
			return buf;
		}
		if let Some(slot) = self
			.slots
			.iter_mut()
			.find(|(id, _, dirty)| *id == user && !*dirty)
		{
			return std::mem::take(&mut slot.1.data);
		}
		Vec::new()
	}

	fn push_prepared(&mut self, user: u64, picture: platform::video::Picture) -> bool {
		if let Some(slot) = self.slots.iter_mut().find(|(id, _, _)| *id == user) {
			let old = std::mem::replace(&mut slot.1, picture);
			slot.2 = true;
			self.recycle_buffer(old.data);
			true
		} else if self.slots.len() < MAX_REMOTE_VIDEO {
			self.slots.push((user, picture, true));
			true
		} else {
			self.recycle_buffer(picture.data);
			false
		}
	}

	/// Drains dirty remote camera pictures out under a brief lock so GPU upload runs unlocked.
	fn take_dirty_into(&mut self, out: &mut Vec<(u64, platform::video::Picture)>) {
		out.clear();
		let mut i = 0;
		while i < self.slots.len() {
			if self.slots[i].2 {
				let (user, picture, _) = self.slots.swap_remove(i);
				out.push((user, picture));
			} else {
				i += 1;
			}
		}
	}

	fn retain_users(&mut self, keep: impl Fn(u64) -> bool) {
		let mut i = 0;
		while i < self.slots.len() {
			if keep(self.slots[i].0) {
				i += 1;
			} else {
				let (_, picture, _) = self.slots.swap_remove(i);
				self.recycle_buffer(picture.data);
			}
		}
	}

	fn recycle_buffer(&mut self, mut data: Vec<u8>) {
		let cap = data.capacity();
		if cap > 0
			&& self.recycle.len() < MAX_REMOTE_RECYCLE
			&& cap <= MAX_REMOTE_RECYCLE_BYTES
			&& self
				.recycle_bytes
				.checked_add(cap)
				.is_some_and(|next| next <= MAX_REMOTE_RECYCLE_BYTES)
		{
			data.clear();
			self.recycle_bytes += cap;
			self.recycle.push(data);
		}
	}
}

struct RemoteTexture {
	user: Id,
	label: String,
	texture: crate::gpu_video::VideoTexture,
}

type CameraPicture = Option<(Arc<egui::ColorImage>, bool)>;

/// Replace one user's latest picture in place: a plain copy of the decoder's planes, reusing
/// a recycled allocation. Colour conversion happens on the GPU at upload.
#[cfg(test)]
fn store_remote_frame(
	pictures: &mut RemotePictures,
	frame: discord_voice::RemoteFrame<'_>,
) -> bool {
	if !frame.picture.is_valid() || frame.picture.data.len() > MAX_REMOTE_FRAME_BYTES {
		return false;
	}
	if !pictures.can_accept(frame.user) {
		return false;
	}
	let recycled = pictures.take_recycle(frame.user);
	let data = copy_remote_bytes(recycled, frame.picture.data);
	pictures.push_prepared(frame.user, frame.picture.with_data(data))
}

#[allow(clippy::chunks_exact_to_as_chunks)] // Matches egui's allocation fallback loop.
fn store_camera_frame(picture: &mut CameraPicture, rgb: &[u8]) -> bool {
	let size = [discord_voice::camera::WIDTH, discord_voice::camera::HEIGHT];
	if rgb.len() != size[0] * size[1] * 3 {
		return false;
	}
	let (image, dirty) =
		picture.get_or_insert_with(|| (Arc::new(egui::ColorImage::default()), false));
	if let Some(image) = Arc::get_mut(image)
		&& image.resolution() == size
	{
		for (pixel, rgb) in image.pixels_mut().iter_mut().zip(rgb.chunks_exact(3)) {
			*pixel = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
		}
	} else {
		*image = Arc::new(egui::ColorImage::from_rgb(size, rgb));
	}
	*dirty = true;
	true
}

struct MicPreview {
	audio: Audio,
	devices: Devices,
	failure: Arc<OnceLock<&'static str>>,
	started: Instant,
}

struct CameraTest {
	camera: discord_voice::camera::Camera,
	device: Option<String>,
	picture: Arc<std::sync::Mutex<CameraPicture>>,
}

/// Waits before each automatic rejoin after joined media dropped, like Discord's client.
/// Once these are spent the call fails and needs an explicit rejoin.
/// The first ones are quick for a VPN or Wi-Fi switch; the last ones outlast a router restart.
const REJOIN_DELAYS: [Duration; voice::MAX_REJOIN_ATTEMPTS as usize] = [
	Duration::from_millis(500),
	Duration::from_secs(1),
	Duration::from_secs(2),
	Duration::from_secs(4),
	Duration::from_secs(8),
	Duration::from_secs(15),
	Duration::from_secs(20),
	Duration::from_secs(30),
	Duration::from_secs(30),
	Duration::from_secs(30),
];
/// Redials of the same voice session before a rejoin leaves the channel and joins it again.
const MAX_REDIALS: u8 = 3;
/// How long a rejoin waits for the renewed Discord session to report channel permissions.
const REJOIN_ACCESS_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a moved call waits for a new voice server before redialing the one it had.
const MOVE_SERVER_WAIT: Duration = Duration::from_millis(2500);
/// The gateway reported this account's removal while the connection was down.
const DROPPED_IN_OUTAGE: &str = "Discord dropped the call during a connection loss";

/// Applies ±25% jitter to automatic rejoin backoff so simultaneous server drops do not produce
/// synchronized reconnect bursts.
fn jittered_rejoin_delay(base: Duration) -> Duration {
	let mut bytes = [0_u8; 2];
	if getrandom::fill(&mut bytes).is_err() {
		return base;
	}
	jitter_delay_with_sample(base, u16::from_le_bytes(bytes))
}

fn jitter_delay_with_sample(base: Duration, sample: u16) -> Duration {
	let base_ms = base.as_millis() as u64;
	let half_span = base_ms / 4;
	if half_span == 0 {
		return base;
	}
	let span = half_span.saturating_mul(2);
	let offset = (u64::from(sample) * span) / u64::from(u16::MAX);
	Duration::from_millis(base_ms - half_span + offset)
}
/// A rejoined call must stay connected this long before a new drop starts from attempt one.
const REJOIN_STABLE: Duration = Duration::from_secs(30);
/// How long a rejoin waits for Discord to confirm that this account left the channel.
const REJOIN_DEPARTURE_TIMEOUT: Duration = Duration::from_secs(12);
/// How long after a move Discord may still close the old voice socket or name a new server
/// (unverified; both arrive within moments).
const MOVE_WINDOW: Duration = Duration::from_secs(10);
/// A moved session's old socket can close before the gateway reports the move (unverified
/// order); the close counts as a removal only once this has passed without one.
const MOVE_GRACE: Duration = Duration::from_secs(2);
/// Shown while a live call has no audio device; the call itself stays connected.
const AUDIO_UNAVAILABLE: &str =
	"Audio devices are unavailable; the call stays connected while they come back";

/// One call-lifecycle line. Every field is a constant or a number, so an attached log needs no
/// redaction; the owner's log level decides whether the line is kept.
fn note(level: Level, label: &'static str, fields: &[(&'static str, Value)]) {
	diagnostics::record_fields(Category::Call, level, label, fields);
}

struct Rejoin {
	generation: u64,
	channel: Id,
	attempt: u8,
	/// When the next attempt sends its join; `None` while that attempt is negotiating.
	at: Option<Instant>,
	/// When the rejoined call connected.
	recovered: Option<Instant>,
	/// The camera was on when media dropped; it comes back with the call.
	camera: bool,
	/// Streamers watched when media dropped; re-selected once the rejoined call connects.
	watching: Vec<Id>,
	/// Audio devices had already opened before media dropped; preserve across rejoins.
	had_audio: bool,
	/// Whether this attempt already asked to leave: a join before the departure is a no-op.
	departed: bool,
	/// Whether Discord confirmed that departure.
	departure_confirmed: bool,
	/// The dropped session, redialed first: it needs neither a leave nor join permission, and
	/// is the only way back into a channel a moderator placed this account in.
	retained: Option<Retained>,
	/// Attempts that redialed `retained`.
	redials: u8,
	/// Screen share that ended with the old session; it starts again once connected.
	share: Option<client_core::screen::Settings>,
	/// When waiting for channel permissions after a renewed session stops.
	access_deadline: Option<Instant>,
}

fn copy_secret(secret: &Secret) -> Option<Secret> {
	Secret::new(secret.expose().to_owned()).ok()
}

/// One accepted voice session kept while its media is down.
struct Retained {
	request: u64,
	user: Id,
	peer: Option<Id>,
	guild: Option<Id>,
	session: Secret,
	server: (Secret, String),
	revision: u64,
	confirmed: bool,
	identity: Arc<discord_voice::Identity>,
}
impl Retained {
	fn from_live(live: &Live, guild: Option<Id>) -> Option<Self> {
		Some(Self {
			request: live.request,
			user: live.user,
			peer: live.peer,
			guild,
			session: Secret::new(live.session.to_string()).ok()?,
			server: (copy_secret(&live.server.0)?, live.server.1.clone()),
			revision: live.negotiation_revision,
			confirmed: live.negotiation.is_none(),
			identity: live.identity.clone(),
		})
	}
	fn pending(&self, generation: u64, channel: Id, had_audio: bool) -> Option<Pending> {
		Some(Pending {
			generation,
			channel,
			request: self.request,
			ring: false,
			user: self.user,
			peer: self.peer,
			guild: self.guild,
			session: Some(copy_secret(&self.session)?),
			negotiation_revision: Some(self.revision),
			server: Some((copy_secret(&self.server.0)?, self.server.1.clone())),
			started: Instant::now(),
			failed_candidate: false,
			had_audio,
			preserve_joined: false,
			confirmed: self.confirmed,
			identity: Some(self.identity.clone()),
			fallback: None,
		})
	}
}

#[derive(Default)]
pub struct Voice {
	/// Other apps lowered while someone speaks; exists only once that was needed.
	attenuation: Option<discord_voice::attenuation::Attenuation>,
	camera_test: Option<CameraTest>,
	mic_preview: Option<MicPreview>,
	screen: crate::screen::Screen,
	watch: crate::watch::Watch,
	camera: Option<discord_voice::camera::Camera>,
	camera_device: Option<String>,
	camera_generation: u64,
	camera_restart_deadline: Option<Instant>,
	camera_preview: Option<std::sync::Arc<std::sync::Mutex<CameraPicture>>>,
	pending: Option<Pending>,
	live: Option<Live>,
	retiring: Option<mpsc::Receiver<()>>,
	device_scan: Option<mpsc::Receiver<Result<discord_voice::audio::DeviceList, &'static str>>>,
	camera_scan: Option<mpsc::Receiver<Result<discord_voice::camera::DeviceList, &'static str>>>,
	/// Remote camera textures behind `ui.voice_remote_video`, by user with cached upload labels.
	remote_textures: Vec<RemoteTexture>,
	/// Reusable per-frame staging vec so remote camera GPU uploads run outside `Mutex<RemotePictures>`.
	pending_remote_uploads: Vec<(u64, platform::video::Picture)>,
	/// Reusable vec returning uploaded buffers to `RemotePictures` under a brief `try_lock`.
	pending_remote_recycles: Vec<Vec<u8>>,
	/// A joined call failed; the next poll plays the leave cue a hangup would.
	leave_cue: bool,
	rejoin: Option<Rejoin>,
	/// Media dropped and a rejoin is scheduled: the main gateway may have died with it, so the
	/// app should confirm that socket before the rejoin depends on it.
	pub gateway_check: bool,
}
impl Voice {
	/// Whether a live or negotiating voice session is currently active.
	pub fn in_call(&self) -> bool {
		self.live.is_some() || self.pending.is_some()
	}

	pub fn stop(&mut self) {
		self.screen.stop();
		self.stop_media();
	}
	/// Ends this call's own transport and audio. A screen share runs on its own connection
	/// and survives while the call redials the same session.
	fn stop_media(&mut self) {
		self.camera_test = None;
		self.mic_preview = None;
		// Logout stops polling; the next poll (or `MessagingUi::clear`) drops the borrowed
		// ids before a frame paints, and disposal waits for the current frame.
		self.remote_textures.clear();
		self.pending_remote_uploads.clear();
		self.pending_remote_recycles.clear();
		self.watch.stop();
		self.pending = None;
		self.attenuation = None;
		self.stop_camera();
		if let Some(live) = self.live.take() {
			live.audio.set_ready(false);
			live.task.abort();
			self.retiring = Some(live.audio.shutdown());
		}
	}
	/// Hang up this device's call. A call it had joined plays the leave cue on the next poll,
	/// mirroring its local join cue; a call still connecting ends silently. So does the leave
	/// an automatic rejoin sends before it joins again.
	pub fn hang_up(&mut self, state: &State) {
		let rejoining =
			self.rejoin.as_ref().is_some_and(|rejoin| {
				state.voice.active.as_ref().is_some_and(|call| {
					call.channel == rejoin.channel && call.reconnecting.is_some()
				})
			});
		if !rejoining {
			self.leave_cue |= self.announced(state);
			self.rejoin = None;
		}
		self.stop();
	}
	/// Whether this device's call played its join cue, even if its media is down right now.
	fn announced(&self, state: &State) -> bool {
		self.live
			.as_ref()
			.is_some_and(|live| live.cues.joined && live.generation == state.generation)
			|| self
				.rejoin
				.as_ref()
				.is_some_and(|rejoin| rejoin.generation == state.generation)
	}
	/// Cue state for a new transport; one that reconnects an announced call stays quiet.
	fn new_cues(&self, generation: u64, channel: Id, joined: bool) -> CallCues {
		CallCues {
			joined,
			reconnecting: self
				.rejoin
				.as_ref()
				.is_some_and(|rejoin| (rejoin.generation, rejoin.channel) == (generation, channel)),
			..Default::default()
		}
	}
	pub fn stop_camera(&mut self) {
		self.camera_restart_deadline = None;
		if let Some(camera) = &self.camera {
			camera.stop();
		}
		self.camera_preview = None;
		if let Some(live) = &self.live {
			live.controls.send_if_modified(|controls| {
				let changed = controls.camera != 0;
				controls.camera = 0;
				changed
			});
		}
	}
	fn reap(&mut self) {
		if self.camera_preview.is_none()
			&& self.camera.as_ref().is_some_and(|camera| camera.stopped())
		{
			self.camera = None;
		}
		if self
			.retiring
			.as_ref()
			.is_some_and(|done| !matches!(done.try_recv(), Err(mpsc::TryRecvError::Empty)))
		{
			self.retiring = None;
		}
	}
	pub fn begin(&mut self, state: &State, ring: bool) -> Result<(), &'static str> {
		self.camera_test = None;
		self.mic_preview = None;
		self.reap();
		if self.retiring.is_some() {
			return Err("Previous audio devices are still closing; try again shortly");
		}
		if self.pending.is_some() || self.live.is_some() {
			return Err("A voice call is already active");
		}
		let call = state.voice.active.as_ref().ok_or("No call was requested")?;
		if !state.can_call(call.channel) {
			return Err("Select an existing DM or server voice channel");
		}
		let user = state.user.as_ref().ok_or("Sign in before calling")?.id;
		let channel = state
			.channels
			.iter()
			.find(|c| c.id == call.channel)
			.ok_or("The voice channel is unavailable")?;
		// Only one-to-one DMs pin a peer; group calls use the authenticated voice roster.
		let peer = (channel.guild.is_none() && channel.kind == 1)
			.then(|| channel.recipients.first().map(|u| u.id))
			.flatten();
		if channel.kind == 1 && peer.is_none() {
			return Err("The DM recipient is unavailable");
		}
		let had_audio = self.rejoin.as_ref().is_some_and(|rejoin| {
			rejoin.generation == state.generation
				&& rejoin.channel == call.channel
				&& rejoin.had_audio
		});
		self.pending = Some(Pending {
			generation: state.generation,
			channel: call.channel,
			request: call.request,
			user,
			peer,
			guild: channel.guild,
			ring: ring && channel.guild.is_none(),
			session: None,
			negotiation_revision: None,
			server: None,
			started: Instant::now(),
			failed_candidate: false,
			had_audio,
			preserve_joined: false,
			confirmed: false,
			identity: None,
			fallback: None,
		});
		note(
			Level::Info,
			"join requested",
			&[
				(
					"kind",
					if channel.guild.is_some() {
						"guild".into()
					} else if peer.is_some() {
						"dm".into()
					} else {
						"group".into()
					},
				),
				("ring", (ring && channel.guild.is_none()).into()),
			],
		);
		Ok(())
	}
	/// Take negotiation secrets before reducing the UI event. Nothing is persisted.
	pub fn observe(&mut self, state: &State, event: &mut Event) -> Option<&'static str> {
		self.screen.observe(state, event);
		self.watch.observe(state, event);
		if matches!(event, Event::Resync) {
			return self.session_lost(state).then_some(DROPPED_IN_OUTAGE);
		}
		let Event::Voice(event) = event else {
			return None;
		};
		if let voice::Event::State {
			request: Some(request),
			guild,
			channel: None,
			user,
			..
		} = event && state.removal_is_outage()
			&& state.user.as_ref().is_some_and(|own| own.id == *user)
			&& state
				.voice
				.active
				.as_ref()
				.is_some_and(|call| call.request == *request && call.guild == *guild)
		{
			return self.session_lost(state).then_some(DROPPED_IN_OUTAGE);
		}
		// Credentials that change while media is down belong to the next redial.
		if let voice::Event::Server {
			request,
			token: Some(token),
			endpoint: Some(endpoint),
			negotiation_revision: Some(revision),
			..
		} = event && self.live.is_none()
			&& self.pending.is_none()
			&& let Some(rejoin) = &mut self.rejoin
			&& let Some(retained) = &mut rejoin.retained
			&& retained.request == *request
			&& let Some(token) = copy_secret(token)
		{
			retained.server = (token, endpoint.clone());
			retained.revision = *revision;
			retained.confirmed = false;
			rejoin.redials = 0;
		}
		// A rejoin waits for the departure it asked for: Discord ignores a join for a channel it
		// still has this account in, so the join goes out only once the departure is confirmed.
		if let voice::Event::Departed { channel, request } = event
			&& let Some(rejoin) = self.rejoin.as_mut()
			&& rejoin.generation == state.generation
			&& rejoin.channel == *channel
			&& state
				.voice
				.active
				.as_ref()
				.is_some_and(|call| call.channel == *channel && call.request == *request)
		{
			// The departure counts even when it confirms an earlier attempt whose backoff is
			// still running; the next poll then joins instead of leaving again.
			rejoin.departed = true;
			rejoin.departure_confirmed = true;
			rejoin.at = Some(Instant::now());
		}
		if let voice::Event::Moved {
			from,
			channel,
			request,
		} = event
		{
			if let Some(rejoin) = self
				.rejoin
				.as_mut()
				.filter(|rejoin| (rejoin.generation, rejoin.channel) == (state.generation, *from))
			{
				rejoin.channel = *channel;
			}
			if let Some(live) = self.live.as_mut().filter(|live| {
				(live.generation, live.channel, live.request) == (state.generation, *from, *request)
			}) {
				live.channel = *channel;
				live.moved = Some(Instant::now());
				if let Some(negotiation) = &mut live.negotiation {
					negotiation.channel = *channel;
				}
			} else if let Some(pending) = self.pending.as_mut().filter(|pending| {
				(pending.generation, pending.channel, pending.request)
					== (state.generation, *from, *request)
			}) {
				// Moved while media was restarting: the voice server Discord names can arrive
				// before or after the move itself, so credentials already received stay valid
				// and newer ones replace them.
				pending.channel = *channel;
				pending.failed_candidate = false;
				pending.started = Instant::now();
			}
			return None;
		}
		if let voice::Event::TakenOver { channel, request } = event {
			let current = self
				.live
				.as_ref()
				.map(|call| (call.generation, call.channel, call.request))
				.or_else(|| {
					self.pending
						.as_ref()
						.map(|call| (call.generation, call.channel, call.request))
				});
			if current == Some((state.generation, *channel, *request)) {
				// The established local transport was invalidated; stop only local media.
				self.rejoin = None;
				self.stop();
			}
			return None;
		}
		if let voice::Event::SessionConfirmationFailed {
			channel,
			request,
			revision,
			message,
		} = event
		{
			let pending = self.pending.as_ref().or_else(|| {
				self.live
					.as_ref()
					.and_then(|live| live.negotiation.as_ref())
			});
			let current = pending.is_some_and(|pending| {
				pending.generation == state.generation
					&& pending.accepts_confirmation(*channel, *request, *revision)
					&& state.can_stay_in_call(*channel)
					&& state.voice.active.as_ref().is_some_and(|call| {
						(call.channel, call.request) == (*channel, *request)
							&& matches!(
								call.phase,
								Phase::Connecting
									| Phase::ConnectingTransport
									| Phase::Discovering | Phase::Securing
							)
					})
			});
			// The caller uses fail/end_control; unconfirmed negotiation selects local Abandon.
			return current.then_some(*message);
		}
		if let voice::Event::SessionConfirmed {
			channel,
			request,
			revision,
		} = event
		{
			if let Some(live) = &mut self.live
				&& live.generation == state.generation
				&& live.channel == *channel
				&& live.request == *request
				&& live.negotiation_revision == *revision
				&& state.can_stay_in_call(live.channel)
				&& state.voice.active.as_ref().is_some_and(|call| {
					call.channel == live.channel
						&& call.request == live.request
						&& call.phase != Phase::Failed
				}) && live
				.negotiation
				.as_ref()
				.is_some_and(|pending| pending.accepts_confirmation(*channel, *request, *revision))
			{
				live.negotiation = None; // Zeroize the extra negotiation credentials now.
				live.audio
					.set_ready(negotiated_media(true, live.media_ready));
			}
			return None;
		}
		// A new candidate during an unconfirmed handshake replaces local negotiation only.
		// Abort and retire the old devices before opening another worker; keep the original deadline.
		let restart = self.live.as_ref().is_some_and(|live| {
			live.generation == state.generation
				&& state.voice.active.as_ref().is_some_and(|call| {
					call.channel == live.channel
						&& call.request == live.request
						&& call.phase != Phase::Failed
				}) && live
				.negotiation
				.as_ref()
				.is_some_and(|pending| pending.changed(event))
		});
		if restart {
			let pending = self.live.as_mut().unwrap().negotiation.take();
			self.stop();
			self.pending = pending;
		}
		let mut server_changed = false;
		if let Some(live) = &self.live {
			match event {
				voice::Event::State {
					request: Some(request),
					user,
					channel: Some(channel),
					session: Some(session),
					..
				} if live.generation == state.generation
					&& *request == live.request
					&& *channel == live.channel
					&& state.user.as_ref().is_some_and(|owner| owner.id == *user) =>
				{
					if session.expose() != live.session.as_str() {
						let (channel, request) = (live.channel, live.request);
						self.stop();
						*event = voice::Event::TakenOver { channel, request };
						return None;
					}
				}
				voice::Event::Server {
					request,
					channel,
					negotiation_revision,
					..
				} if live.generation == state.generation
					&& *request == live.request
					&& *channel == live.channel
					&& live.negotiation.is_none()
					&& *negotiation_revision != Some(live.negotiation_revision) =>
				{
					server_changed = true;
				}
				_ => {}
			}
		}
		// Hot-migrate both channel moves and mid-call voice server reallocations using the
		// retained session without leaving the channel; `observe` consumes the new server below.
		if server_changed && !self.migrate_server(state) {
			return Some("Voice server changed; start a new encrypted call");
		}
		let pending = self.pending.as_mut()?;
		if pending.generation != state.generation
			|| state.voice.active.as_ref().is_none_or(|c| {
				c.channel != pending.channel
					|| c.request != pending.request
					|| c.phase == Phase::Failed
			}) {
			return None;
		}
		let changed = pending.changed(event);
		if changed {
			pending.failed_candidate = false;
			pending.confirmed = false;
			pending.fallback = None;
		}
		match event {
			voice::Event::State {
				request: Some(request),
				channel: Some(channel),
				user,
				session,
				negotiation_revision,
				..
			} if *channel == pending.channel
				&& *request == pending.request
				&& *user == pending.user =>
			{
				if let Some(session) = session.take() {
					// Own-user updates may first describe an existing client. Keep the latest
					// candidate until our voice socket authenticates it; never infer actor from order.
					pending.session = Some(session);
					pending.negotiation_revision = *negotiation_revision;
					note(Level::Debug, "session description received", &[]);
				}
			}
			voice::Event::Server {
				request,
				channel,
				token,
				endpoint,
				negotiation_revision,
			} if *request == pending.request && *channel == pending.channel => {
				pending.negotiation_revision = *negotiation_revision;
				pending.fallback = None;
				let Some(endpoint) = endpoint.take() else {
					pending.server = None;
					let _ = token.take();
					return None;
				};
				let Some(token) = token.take() else {
					return Some("Discord omitted the voice connection token");
				};
				pending.server = Some((token, endpoint));
				note(Level::Info, "voice server received", &[]);
			}
			_ => {}
		}
		None
	}
	/// Discord no longer has this account in the call: the retained session is worthless and
	/// the departure already happened. Returns whether live media still has to be failed.
	fn session_lost(&mut self, state: &State) -> bool {
		if let Some(rejoin) = self
			.rejoin
			.as_mut()
			.filter(|rejoin| rejoin.generation == state.generation && rejoin.recovered.is_none())
		{
			rejoin.retained = None;
			rejoin.departed = true;
			rejoin.departure_confirmed = true;
			if self.live.is_none() {
				self.pending = None;
				rejoin.at = Some(Instant::now());
				return false;
			}
		}
		self.live
			.as_ref()
			.is_some_and(|live| live.generation == state.generation)
	}
	/// Discord moved this session a moment ago and is replacing its voice server: restart media
	/// for the new channel with the same session. A join would be ignored, and a leave would
	/// drop the account from a channel it may not be able to enter by itself.
	fn follow_move(&mut self, state: &State) -> bool {
		let moved = self.live.as_ref().is_some_and(|live| {
			live.generation == state.generation
				&& live.moved.is_some_and(|at| at.elapsed() < MOVE_WINDOW)
		});
		moved && self.restart_with_retained_session(state, "following channel move")
	}

	/// Hot-replaces the live transport when Discord migrates a voice server mid-call (either
	/// following a channel move or during an in-channel region/server reallocation) without
	/// leaving the channel.
	fn migrate_server(&mut self, state: &State) -> bool {
		let reason = match self
			.live
			.as_ref()
			.filter(|live| live.generation == state.generation)
		{
			Some(live) if live.moved.is_some_and(|at| at.elapsed() < MOVE_WINDOW) => {
				"following channel move"
			}
			Some(_) => "migrating voice server",
			None => return false,
		};
		self.restart_with_retained_session(state, reason)
	}

	fn restart_with_retained_session(&mut self, state: &State, reason: &'static str) -> bool {
		let Some(live) = self
			.live
			.as_ref()
			.filter(|live| live.generation == state.generation)
		else {
			return false;
		};
		let Ok(session) = Secret::new(live.session.to_string()) else {
			return false;
		};
		let pending = Pending {
			generation: live.generation,
			channel: live.channel,
			request: live.request,
			ring: false,
			user: live.user,
			peer: live.peer,
			guild: state.voice.active.as_ref().and_then(|call| call.guild),
			session: Some(session),
			negotiation_revision: None,
			server: None,
			started: Instant::now(),
			failed_candidate: false,
			had_audio: live.had_audio || live.audio.opened_once(),
			preserve_joined: live.cues.joined,
			confirmed: false,
			identity: Some(live.identity.clone()),
			fallback: live.moved.and_then(|_| {
				Some((
					copy_secret(&live.server.0)?,
					live.server.1.clone(),
					live.negotiation_revision,
				))
			}),
		};
		// Discord ends a screen share with the channel it was in; a server change keeps it.
		let moved = live.moved.is_some_and(|at| at.elapsed() < MOVE_WINDOW);
		note(Level::Info, reason, &[]);
		if moved {
			self.screen.stop();
		}
		self.stop_media();
		self.pending = Some(pending);
		true
	}
	fn end_control(&self, channel: Id, request: u64) -> Command {
		let established = self.live.as_ref().is_some_and(|live| {
			live.channel == channel && live.request == request && live.negotiation.is_none()
		});
		Command::Voice(end_negotiation(channel, request, established))
	}
	pub fn fail(&mut self, state: &mut State, message: &'static str) -> Option<Command> {
		let call = state.voice.active.as_ref()?;
		let (channel, request) = (call.channel, call.request);
		note(Level::Error, "call failed", &[("reason", message.into())]);
		let command = self.end_control(channel, request);
		self.leave_cue |= self
			.live
			.as_ref()
			.is_some_and(|live| live.cues.joined && live.generation == state.generation);
		self.stop();
		state.apply_voice(voice::Event::Failed {
			channel,
			request,
			message,
		});
		Some(command)
	}
	/// Media for the active call failed. A call this device had joined rejoins automatically
	/// within the attempt budget; anything else fails as before.
	pub fn fail_or_rejoin(&mut self, state: &mut State, message: &'static str) -> Option<Command> {
		// Discord closes the old voice socket when it moves a session; the server it names next
		// carries the call on.
		if message == discord_voice::DISCONNECTED_BY_DISCORD && self.follow_move(state) {
			return None;
		}
		let call = state.voice.active.as_ref()?;
		let (channel, request, camera) = (call.channel, call.request, call.camera);
		let watching_now = call.watching.clone();
		let joined = self.live.as_ref().is_some_and(|live| {
			live.cues.joined && live.generation == state.generation && live.channel == channel
		});
		let had_audio_now = self.live.as_ref().is_some_and(|live| {
			live.generation == state.generation
				&& live.channel == channel
				&& (live.had_audio || live.audio.opened_once())
		});
		note(
			Level::Warn,
			"media failure",
			&[("reason", message.into()), ("joined", joined.into())],
		);
		let mut previous = self
			.rejoin
			.take()
			.filter(|rejoin| rejoin.generation == state.generation && rejoin.channel == channel);
		let attempt = match &previous {
			Some(rejoin) => rejoin.attempt + 1,
			None if joined => 1,
			None => return self.fail(state, message),
		};
		// A refused redial says the old session is gone, not that a moderator removed anyone.
		let refused_redial = !joined
			&& self.live.is_some()
			&& previous
				.as_ref()
				.is_some_and(|rejoin| rejoin.retained.is_some());
		if (message == discord_voice::DISCONNECTED_BY_DISCORD && !refused_redial)
			|| usize::from(attempt) > REJOIN_DELAYS.len()
		{
			return self.give_up_rejoin(state, message, true);
		}
		let departed = state.voice.departed == Some((channel, request));
		let usable = !departed
			&& message != discord_voice::SESSION_CLOSED
			&& message != discord_voice::DISCONNECTED_BY_DISCORD;
		let guild = call.guild;
		let retained = self
			.live
			.as_ref()
			.filter(|live| live.request == request && live.channel == channel)
			.and_then(|live| Retained::from_live(live, guild))
			.or_else(|| {
				previous
					.as_mut()
					.and_then(|rejoin| rejoin.retained.take())
					.filter(|retained| retained.request == request)
			})
			.filter(|_| usable);
		// A call that had recovered starts counting redials again.
		let redials = previous
			.as_ref()
			.filter(|rejoin| rejoin.recovered.is_none())
			.map_or(0, |rejoin| rejoin.redials);
		let share = if retained.is_some() {
			previous.as_ref().and_then(|rejoin| rejoin.share)
		} else {
			self.screen
				.shared()
				.or_else(|| previous.as_ref().and_then(|rejoin| rejoin.share))
		};
		if retained.is_none() {
			self.screen.stop();
		}
		self.stop_media();
		self.gateway_check = true;
		let delay = jittered_rejoin_delay(REJOIN_DELAYS[usize::from(attempt) - 1]);
		let watching = if !watching_now.is_empty() {
			watching_now
		} else {
			previous
				.as_ref()
				.map(|rejoin| rejoin.watching.clone())
				.unwrap_or_default()
		};
		let had_audio = had_audio_now || previous.as_ref().is_some_and(|rejoin| rejoin.had_audio);
		note(
			Level::Info,
			"rejoin scheduled",
			&[
				("attempt", attempt.into()),
				("delay_ms", (delay.as_millis() as u64).into()),
			],
		);
		self.rejoin = Some(Rejoin {
			generation: state.generation,
			channel,
			attempt,
			at: Some(Instant::now() + delay),
			recovered: None,
			camera: camera || previous.is_some_and(|rejoin| rejoin.camera),
			watching,
			had_audio,
			departed,
			departure_confirmed: departed,
			retained,
			redials,
			share,
			access_deadline: None,
		});
		// Discord keeps this account in the channel meanwhile; the next attempt leaves it first.
		state.reconnect_call(request, attempt, message);
		None
	}
	/// Rejoining is over: fail the call and leave the channel Discord still has it in.
	/// `rejoining` covers a joined call or any rejoin attempt, even one that connected.
	fn give_up_rejoin(
		&mut self,
		state: &mut State,
		message: &'static str,
		rejoining: bool,
	) -> Option<Command> {
		self.rejoin = None;
		note(
			Level::Error,
			"rejoin given up",
			&[("reason", message.into())],
		);
		let (channel, request) = state
			.voice
			.active
			.as_ref()
			.map(|call| (call.channel, call.request))?;
		let command = self.fail(state, message);
		if rejoining {
			// Reconnecting was silent; only now is the call really over.
			self.leave_cue = true;
			Some(Command::Voice(voice::Command::Leave { channel, request }))
		} else {
			command
		}
	}
	/// Drive a pending automatic rejoin; returns its join or a restored camera.
	fn poll_rejoin(
		&mut self,
		state: &mut State,
		ui: &mut ui::MessagingUi,
		ctx: &egui::Context,
	) -> Option<Command> {
		let rejoin = self.rejoin.as_mut()?;
		let Some(call) = state.voice.active.as_ref().filter(|call| {
			rejoin.generation == state.generation
				&& call.channel == rejoin.channel
				&& call.phase != Phase::Failed
		}) else {
			// Ended, replaced or signed out: nothing to rejoin. Live media plays its own cue.
			let audible = self.live.as_ref().is_some_and(|live| live.cues.joined);
			self.leave_cue |= !audible && rejoin.generation == state.generation;
			self.rejoin = None;
			ctx.request_repaint();
			return None;
		};
		if call.reconnecting.is_none() {
			// Only uninterrupted health renews the budget; a later socket resume restarts it.
			if !matches!(call.phase, Phase::Connected | Phase::Waiting) {
				rejoin.recovered = None;
				return None;
			}
			let recovered = *rejoin.recovered.get_or_insert_with(Instant::now);
			if !rejoin.watching.is_empty() && state.gateway_connected {
				let streamers = std::mem::take(&mut rejoin.watching);
				for streamer in streamers {
					let _ = state.watch_stream(streamer);
				}
			}
			if state.gateway_connected
				&& self.live.is_some()
				&& ui.screen.request.is_none()
				&& state.can_stream(rejoin.channel)
				&& !self.screen.active()
				&& let Some(settings) = rejoin.share.take()
			{
				ui.screen.context = state
					.voice
					.active
					.as_ref()
					.map(|call| (state.generation, call.channel, call.request));
				ui.screen.request = Some(ui::screen::Request::Start(settings));
				self.screen.restart_quietly();
			}
			if rejoin.camera && ui.voice_camera_available {
				rejoin.camera = false;
				return state.set_call_camera(true);
			}
			let elapsed = recovered.elapsed();
			if elapsed >= REJOIN_STABLE {
				self.rejoin = None;
			} else {
				ctx.request_repaint_after(REJOIN_STABLE - elapsed);
			}
			return None;
		}
		// If the gateway dropped while waiting for a Leave confirmation, that Leave was lost;
		// re-send Leave once the gateway returns instead of timing out the attempt.
		if !state.gateway_connected && rejoin.departed && !rejoin.departure_confirmed {
			rejoin.departed = false;
			rejoin.at = Some(Instant::now());
			return None;
		}
		let at = rejoin.at?;
		let now = Instant::now();
		// The voice server knows this session independently of the gateway, so a redial works
		// while the gateway is still reconnecting, and in channels this account cannot join.
		let redial = !rejoin.departed
			&& rejoin
				.retained
				.as_ref()
				.is_some_and(|retained| retained.confirmed || state.gateway_connected)
			&& (rejoin.redials < MAX_REDIALS
				|| !state.gateway_connected
				|| !state.can_call(rejoin.channel));
		if redial {
			if now < at || self.retiring.is_some() {
				ctx.request_repaint_after(
					at.saturating_duration_since(now)
						.max(Duration::from_millis(50)),
				);
				return None;
			}
			rejoin.at = None;
			rejoin.redials = rejoin.redials.saturating_add(1);
			let pending = rejoin.retained.as_ref().and_then(|retained| {
				retained.pending(rejoin.generation, rejoin.channel, rejoin.had_audio)
			});
			if pending.is_some() {
				note(Level::Info, "redial started", &[]);
				self.pending = pending;
				return None;
			}
			rejoin.retained = None;
			rejoin.at = Some(now);
			return None;
		}
		if now >= at && !state.gateway_connected {
			// The gateway's reconnect event wakes the next frame.
			return None;
		}
		if now < at || self.retiring.is_some() {
			ctx.request_repaint_after(
				at.saturating_duration_since(now)
					.max(Duration::from_millis(50)),
			);
			return None;
		}
		// A departure this session already observed counts even when its event arrived during the
		// backoff, when no attempt was listening for it: the gateway has forgotten the call and a
		// second leave would send nothing.
		if !rejoin.departure_confirmed
			&& state.voice.departed.is_some_and(|(channel, request)| {
				channel == call.channel && request == call.request
			}) {
			rejoin.departed = true;
			rejoin.departure_confirmed = true;
		}
		// Discord ignores a join for a channel it still has this account in, and no voice
		// credentials ever arrive, so a rejoin leaves first and joins only once the departure is
		// confirmed — the same order the official client uses.
		if !rejoin.departed || rejoin.departure_confirmed {
			// Leaving a channel this account may not enter by itself would lose its place, and a
			// renewed session reports channel permissions a moment after it connects.
			if !state.can_call(call.channel) {
				let deadline = *rejoin
					.access_deadline
					.get_or_insert(now + REJOIN_ACCESS_TIMEOUT);
				if now < deadline {
					ctx.request_repaint_after(Duration::from_millis(250));
					return None;
				}
				return self.give_up_rejoin(
					state,
					"Voice reconnect is no longer allowed in this channel",
					true,
				);
			}
			rejoin.access_deadline = None;
		}
		if !rejoin.departed {
			rejoin.retained = None;
			let share = self.screen.shared();
			rejoin.share = share.or(rejoin.share);
			self.screen.stop();
			rejoin.departed = true;
			rejoin.at = Some(now + REJOIN_DEPARTURE_TIMEOUT);
			return Some(Command::Voice(voice::Command::Leave {
				channel: call.channel,
				request: call.request,
			}));
		}
		if !rejoin.departure_confirmed {
			// Silence from the gateway is a failed attempt, not a reason to join blind.
			return self.fail_or_rejoin(
				state,
				"Discord did not confirm leaving the channel before the reconnect",
			);
		}
		rejoin.at = None;
		match state.rejoin_call() {
			Some(command) => {
				note(Level::Info, "rejoin started", &[]);
				Some(command)
			}
			None => self.give_up_rejoin(
				state,
				"Voice reconnect is no longer allowed in this channel",
				true,
			),
		}
	}
	pub fn poll(
		&mut self,
		runtime: &Runtime,
		state: &mut State,
		ui: &mut ui::MessagingUi,
		ctx: &egui::Context,
	) -> Option<Command> {
		self.reap();
		if !state.demo {
			ui.voice_latency = ui::VoiceLatency::default();
		}
		if std::mem::take(&mut self.leave_cue) && ui.notification_options.allows(Sound::UserLeave) {
			ui.notification_preview = Some(Sound::UserLeave);
			ctx.request_repaint();
		}
		if let Some(command) = self.poll_rejoin(state, ui, ctx) {
			return Some(command);
		}
		// A live call keeps its place while the system has no audio device; the audio worker
		// retries on its own and clears this when a device returns. Hanging up clears it too.
		let missing = self
			.live
			.as_ref()
			.is_some_and(|live| live.audio.devices_missing());
		if missing {
			ui.voice_device_status = AUDIO_UNAVAILABLE;
		} else if ui.voice_device_status == AUDIO_UNAVAILABLE {
			ui.voice_device_status = "";
		}
		ui.voice_switch_ready =
			self.pending.is_none() && self.live.is_none() && self.retiring.is_none();
		self.poll_mic_preview(state, ui, ctx);
		self.poll_camera_test(state, ui, ctx);
		discord_voice::set_hardware_video(ui.voice_extras.video_hw_accel);
		discord_voice::set_voice_priority(ui.voice_extras.voice_qos);
		ui.voice_speaking.clear();
		ui.voice_microphone_unavailable = false;
		self.poll_camera_devices(state.demo, ui, ctx);
		if ui.voice_refresh_devices {
			ui.voice_refresh_devices = false;
			if !state.demo && self.device_scan.is_none() {
				let (send, receive) = mpsc::sync_channel(1);
				let wake = ctx.clone();
				match std::thread::Builder::new()
					.name("audio-devices".into())
					.spawn(move || {
						let _ = send.send(discord_voice::audio::devices());
						wake.request_repaint();
					}) {
					Ok(_) => {
						self.device_scan = Some(receive);
						ui.voice_device_status = ui::VOICE_DEVICES_LOOKING;
					}
					Err(_) => ui.voice_device_status = "Could not start audio device discovery",
				}
			}
		}
		if let Some(scan) = &self.device_scan {
			match scan.try_recv() {
				Ok(Ok(devices)) => {
					ui.voice_inputs = devices.inputs;
					ui.voice_outputs = devices.outputs;
					ui.voice_device_status = ui::VOICE_DEVICES_LOADED;
					self.device_scan = None;
				}
				Ok(Err(error)) => {
					ui.voice_device_status = error;
					self.device_scan = None;
				}
				Err(mpsc::TryRecvError::Disconnected) => {
					ui.voice_device_status = "Audio device discovery stopped";
					self.device_scan = None;
				}
				Err(mpsc::TryRecvError::Empty) => {}
			}
		}
		let expected = state
			.voice
			.active
			.as_ref()
			.filter(|call| call.phase != Phase::Failed)
			.map(|call| (state.generation, call.channel, call.request));
		if expected.is_none() {
			ui.voice_camera_available = false;
			ui.voice_camera_preview = None;
			ui.voice_camera_status = "";
			ui.voice_privacy_code = None;
			ui.voice_rtc_endpoint = None;
		}
		// Remote camera textures exist only for live media and are always dropped together
		// with the ids the view borrows, so no tile can draw a freed texture.
		if expected.is_none() || self.live.is_none() {
			ui.voice_remote_video.clear();
			self.remote_textures.clear();
		}
		let current = self
			.live
			.as_ref()
			.map(|c| (c.generation, c.channel, c.request))
			.or_else(|| {
				self.pending
					.as_ref()
					.map(|c| (c.generation, c.channel, c.request))
			});
		if current.is_some() && current != expected {
			// Leaving a call this account had joined mirrors its local join cue.
			if self
				.live
				.as_ref()
				.is_some_and(|live| live.cues.joined && live.generation == state.generation)
				&& ui.notification_options.allows(Sound::UserLeave)
			{
				ui.notification_preview = Some(Sound::UserLeave);
				ctx.request_repaint();
			}
			let command = current.map(|(_, channel, request)| self.end_control(channel, request));
			self.stop();
			ui.voice_remote_video.clear();
			self.remote_textures.clear();
			// Permission/removal failures must leave the service too; never target a new account.
			return current
				.filter(|(generation, _, _)| *generation == state.generation)
				.and(command);
		}
		// A rejoin hears back over the main gateway, so an outage there loses Discord's answer.
		// Ask again once the gateway is back instead of spending an attempt on the outage.
		if !state.gateway_connected
			&& let Some(pending) = self.pending.as_ref()
			&& !pending.confirmed
			&& let Some(rejoin) = self.rejoin.as_mut()
			&& rejoin.at.is_none()
			&& rejoin.recovered.is_none()
		{
			// If Discord already began answering the join before the gateway dropped, the account
			// may already be in the channel and a blind second Join would be ignored — leave first.
			if pending.session.is_some() || pending.server.is_some() {
				rejoin.departed = false;
				rejoin.departure_confirmed = false;
			}
			rejoin.at = Some(Instant::now());
			self.pending = None;
			return None;
		}
		// A move inside one server often keeps the voice server, and then Discord names none.
		if let Some(pending) = self.pending.as_mut()
			&& pending.server.is_none()
			&& pending.fallback.is_some()
		{
			let waited = pending.started.elapsed();
			if waited < MOVE_SERVER_WAIT {
				ctx.request_repaint_after(MOVE_SERVER_WAIT - waited);
			} else if let Some((token, endpoint, revision)) = pending.fallback.take() {
				note(Level::Info, "keeping the voice server after a move", &[]);
				pending.server = Some((token, endpoint));
				pending.negotiation_revision.get_or_insert(revision);
			}
		}
		if let Some(pending) = self.pending.as_ref().or_else(|| {
			self.live
				.as_ref()
				.and_then(|live| live.negotiation.as_ref())
		}) {
			if pending.started.elapsed() >= Duration::from_secs(30) {
				// #826: this branch reported a timeout as a permission problem, and the wait that
				// ran out started at the original join, so record both rather than guess.
				note(
					Level::Warn,
					"connection details missing",
					&[
						(
							"wait_ms",
							(pending.started.elapsed().as_millis() as u64).into(),
						),
						("redial", pending.failed_candidate.into()),
					],
				);
				return self.fail_or_rejoin(
                    state,
                    "Discord did not answer the voice join within 30 seconds; the account may still be in the channel",
                );
			}
			ctx.request_repaint_after(
				Duration::from_secs(30).saturating_sub(pending.started.elapsed()),
			);
		}
		if self.retiring.is_none()
			&& self.pending.as_ref().is_some_and(|p| {
				!p.failed_candidate
					&& p.session.is_some()
					&& p.negotiation_revision.is_some()
					&& p.server.is_some()
			}) {
			let pending = self.pending.take().expect("pending negotiation");
			let listen_only = permission_mutes_microphone(
				state,
				pending.channel,
				ui.voice_push_to_talk,
				ui.voice_ptt_active,
			) || ui.voice_ptm_active;
			let input_enabled = state.can_speak(pending.channel);
			let waited = pending.started.elapsed().as_millis() as u64;
			match self.start_media(runtime, pending, ui, ctx, listen_only, input_enabled) {
				Ok(()) => note(Level::Info, "media started", &[("wait_ms", waited.into())]),
				// Initial unconfirmed candidates can belong to another device. Only a rejoin
				// owns a previously established call that this device must explicitly leave.
				Err(error) => return self.give_up_rejoin(state, error, self.rejoin.is_some()),
			}
		}
		if self.pending.is_some() && self.retiring.is_some() {
			ctx.request_repaint_after(Duration::from_millis(50));
		}
		let mut failure = None;
		let mut command = None;
		if let Some(live) = &mut self.live {
			let call = state.voice.active.as_ref().expect("matching active call");
			let deafened = call.deafened || call.server_deafened;
			let muted = call.muted
				|| permission_mutes_microphone(
					state,
					call.channel,
					ui.voice_push_to_talk,
					ui.voice_ptt_active,
				) || call.server_muted
				|| deafened || (ui.voice_push_to_talk && !ui.voice_ptt_active)
				|| ui.voice_ptm_active;
			live.audio.set_controls(muted, deafened);
			live.audio.set_processing(ui.voice_processing.effective());
			live.audio.set_auto_sensitivity(auto_sensitivity(ui));
			let voice_bitrate = u32::from(ui.voice_extras.voice_bitrate_kbps) * 1000;
			live.audio.set_input_enabled(state.can_speak(call.channel));
			live.audio
				.set_gain(ui.voice_gain.input_percent, ui.voice_gain.output_percent);
			let user_volumes = ui.voice_user_volumes();
			let stream_volume = ui.voice_stream_volume();
			let activity_threshold_db = ui
				.voice_processing
				.effective()
				.sensitivity_db
				.unwrap_or(-70);
			live.controls.send_if_modified(|control| {
				if control.muted == muted
					&& control.voice_bitrate == voice_bitrate
					&& control.deafened == deafened
					&& control.user_volumes == user_volumes
					&& control.stream_volume == stream_volume
					&& control.activity_threshold_db == activity_threshold_db
				{
					false
				} else {
					control.muted = muted;
					control.voice_bitrate = voice_bitrate;
					control.deafened = deafened;
					control.user_volumes = user_volumes;
					control.stream_volume = stream_volume;
					control.activity_threshold_db = activity_threshold_db;
					true
				}
			});
			if ui.voice_input != live.devices.input || ui.voice_output != live.devices.output {
				let devices = Devices {
					input: ui.voice_input.clone(),
					output: ui.voice_output.clone(),
				};
				live.audio.set_devices(devices.clone());
				live.devices = devices;
				live.device_deadline = None;
			}
			if let Ok(mut guard) = live.events.lock() {
				let notices = std::mem::take(&mut *guard);
				drop(guard);
				if let Some(available) = notices.camera_available {
					live.camera_negotiated = available;
				}
				if let Some(revision) = notices.transport_ready {
					command = live
						.negotiation
						.as_ref()
						.and_then(|pending| pending.confirm_transport(revision));
				}
				if let Some(phase) = notices.phase {
					match phase {
						PhaseNotice::WaitingForPeer => {
							live.waiting_for_peer = true;
							ui.voice_privacy_code = None;
							live.media_ready = true;
							live.audio.set_ready(negotiated_media(
								live.negotiation.is_none(),
								live.media_ready,
							));
							live.device_deadline = None;
							state.apply_voice(voice::Event::Progress {
								channel: live.channel,
								request: live.request,
								phase: negotiated_phase(live.negotiation.is_none(), Phase::Waiting),
							});
						}
						PhaseNotice::Progress(phase) => {
							live.waiting_for_peer = false;
							live.media_ready = false;
							ui.voice_privacy_code = None;
							live.audio.set_ready(false);
							live.device_deadline = None;
							state.apply_voice(voice::Event::Progress {
								channel: live.channel,
								request: live.request,
								phase,
							});
						}
						PhaseNotice::MediaReady(code) => {
							live.waiting_for_peer = false;
							ui.voice_privacy_code = Some(code);
							live.media_ready = true;
							live.audio.set_ready(negotiated_media(
								live.negotiation.is_none(),
								live.media_ready,
							));
						}
					}
				}
			}
			if live.negotiation.is_none() && live.waiting_for_peer {
				state.apply_voice(voice::Event::Progress {
					channel: live.channel,
					request: live.request,
					phase: Phase::Waiting,
				});
			}
			if live.negotiation.is_none() && live.ring_pending && command.is_none() {
				live.ring_pending = false;
				command = Some(Command::Voice(voice::Command::Ring {
					channel: live.channel,
					request: live.request,
				}));
			}
			failure = live.failure.get().copied();
			let devices_ready = live.audio.is_ready();
			ui.voice_microphone_unavailable = live.audio.microphone_unavailable();
			let (voice_focused, status_viewport) =
				crate::watch::voice_viewport_active(ctx, ui.voice_popout_open);
			live.ui_focused
				.store(voice_focused, std::sync::atomic::Ordering::Release);
			live.status_popout.store(
				status_viewport == crate::watch::voice_popout_viewport_id(),
				std::sync::atomic::Ordering::Release,
			);
			let root_active = ctx.input(|input| {
				input.focused
					&& input.viewport().minimized != Some(true)
					&& input.viewport().occluded != Some(true)
			});
			if ui.voice_settings_open() {
				let telemetry = live.audio.preview_telemetry();
				ui.voice_preview_level = Some(telemetry.output_db);
				ui.voice_preview_telemetry = Some(telemetry);
				if root_active {
					ctx.request_repaint_after(Duration::from_millis(50));
				}
			} else {
				ui.voice_preview_telemetry = None;
			}
			if failure.is_none() {
				let pending = live
					.audio
					.gate
					.ready
					.load(std::sync::atomic::Ordering::Acquire)
					&& !devices_ready
					// A call that already had sound (including across rejoins/migrations) keeps
					// its place while devices come back so a sleeping headset never drops the call.
					&& !(live.had_audio || live.audio.opened_once());
				match device_wait(&mut live.device_deadline, pending, Instant::now()) {
					Ok(Some(remaining)) => {
						state.apply_voice(voice::Event::Progress {
							channel: live.channel,
							request: live.request,
							phase: if ui.voice_privacy_code.is_some() {
								Phase::OpeningAudio
							} else {
								Phase::Waiting
							},
						});
						ctx.request_repaint_after(remaining);
					}
					Ok(None) => {}
					Err(error) => failure = Some(error),
				}
			}
			if failure.is_none()
				&& (devices_ready || (live.had_audio && live.audio.devices_missing()))
				&& ui.voice_privacy_code.is_some()
			{
				state.apply_voice(voice::Event::Progress {
					channel: live.channel,
					request: live.request,
					phase: Phase::Connected,
				});
			}
			if live.audio.is_stopped() && failure.is_none() {
				failure =
					Some("Audio devices stopped; check microphone permission and device selection");
			}
			if live.task.is_finished() && failure.is_none() {
				failure = Some("Voice connection ended; start a new call explicitly");
			}
			// A worker can finish between draining notices and checking its lifecycle.
			failure = live.failure.get().copied().or(failure);
			if failure.is_none() {
				ui.voice_latency = *live.latency.borrow();
				if ui.voice_rtc_endpoint.as_deref() != live.endpoint.as_deref() {
					ui.voice_rtc_endpoint = live.endpoint.clone();
				}
			}
			if failure.is_none()
				&& !state.demo
				&& state.auth == client_core::auth::AuthState::Authenticated
				&& let Some(call) = &state.voice.active
			{
				// Waiting alone still joins voice, but its audio devices may not be open yet.
				let ready =
					devices_ready && matches!(call.phase, Phase::Connected | Phase::Waiting);
				if let Some(cue) = live.cues.poll(
					ready,
					state.gateway_connected,
					live.user,
					&call.participants,
				) && ui.notification_options.allows(cue)
				{
					ui.notification_preview = Some(cue);
					ctx.request_repaint();
				}
			}
			// Drain dirty remote camera pictures under a brief lock, then upload on the GPU
			// completely unlocked and return consumed buffers to the pool via `try_lock`.
			let (hidden, wake_viewport) =
				crate::watch::voice_video_visibility(ctx, ui.voice_popout_open);
			live.remote_video_visible
				.store(!hidden, std::sync::atomic::Ordering::Release);
			live.remote_video_popout.store(
				wake_viewport == crate::watch::voice_popout_viewport_id(),
				std::sync::atomic::Ordering::Release,
			);
			let remote_video_active = live
				.remote_video_has_frames
				.load(std::sync::atomic::Ordering::Acquire)
				|| !self.remote_textures.is_empty()
				|| !ui.voice_remote_video.is_empty();
			if remote_video_active {
				if !hidden {
					if let Ok(mut slot) = live.remote_video.try_lock() {
						slot.take_dirty_into(&mut self.pending_remote_uploads);
						if slot.slots.is_empty() {
							live.remote_video_has_frames
								.store(false, std::sync::atomic::Ordering::Release);
						}
					} else {
						ctx.request_repaint_of(wake_viewport);
					}
					self.pending_remote_recycles.clear();
					for (user_id, picture) in self.pending_remote_uploads.drain(..) {
						let user = Id(user_id);
						let index = match self
							.remote_textures
							.iter()
							.position(|entry| entry.user == user)
						{
							Some(index) => index,
							None if self.remote_textures.len() < MAX_REMOTE_VIDEO => {
								self.remote_textures.push(RemoteTexture {
									user,
									label: format!("remote-camera-{}", user.0),
									texture: Default::default(),
								});
								self.remote_textures.len() - 1
							}
							None => {
								self.pending_remote_recycles.push(picture.data);
								continue;
							}
						};
						let entry = &mut self.remote_textures[index];
						if let Some(texture) =
							entry.texture.upload(ctx, &entry.label, picture.borrow())
						{
							match ui.voice_remote_video.iter_mut().find(|(id, _)| *id == user) {
								Some((_, shown)) => *shown = texture,
								None => ui.voice_remote_video.push((user, texture)),
							}
						}
						self.pending_remote_recycles.push(picture.data);
					}
					if !self.pending_remote_recycles.is_empty() {
						if let Ok(mut slot) = live.remote_video.try_lock() {
							for data in self.pending_remote_recycles.drain(..) {
								slot.recycle_buffer(data);
							}
						} else {
							self.pending_remote_recycles.clear();
						}
					}
				}
				// Cameras announced off, or participants who left, release their textures.
				let has_video = |user: Id| {
					state.voice.active.as_ref().is_some_and(|call| {
						call.participants
							.iter()
							.any(|participant| participant.video && participant.user == user)
					})
				};
				if !ui.voice_remote_video.is_empty() {
					ui.voice_remote_video.retain(|(id, _)| has_video(*id));
				}
				if !self.remote_textures.is_empty() {
					self.remote_textures.retain(|entry| has_video(entry.user));
				}
				if let Ok(mut pictures) = live.remote_video.try_lock() {
					pictures.retain_users(|id| has_video(Id(id)));
					if pictures.slots.is_empty() {
						live.remote_video_has_frames
							.store(false, std::sync::atomic::Ordering::Release);
					}
				}
			}
		}
		if failure.is_none()
			&& let Some(live) = &self.live
			&& let Some(call) = &state.voice.active
			&& matches!(call.phase, Phase::Connected | Phase::Waiting)
			&& !call.deafened
			&& !call.server_deafened
		{
			let controls = *live.controls.borrow();
			ui.voice_speaking.extend(
				live.speakers
					.borrow()
					.iter()
					.copied()
					.filter(|user| {
						*user != 0
							&& !(controls.muted
								&& state.user.as_ref().is_some_and(|own| own.id.0 == *user))
					})
					.map(Id),
			);
		}
		let lowered = attenuation(
			&ui.voice_extras,
			state.user.as_ref().map(|own| own.id),
			ui.voice_speaking.iter().copied(),
		);
		if self.live.is_none() || ui.voice_extras.voice_attenuation_percent == 0 {
			self.attenuation = None;
		} else if lowered > 0 && self.attenuation.is_none() {
			self.attenuation = discord_voice::attenuation::Attenuation::start();
		}
		if let Some(attenuation) = &mut self.attenuation {
			attenuation.set(lowered);
		}
		// Discord removed this account mid-rejoin; never wait for or retry a replacement.
		// Only a redial Discord refuses before it connects falls through to a normal rejoin.
		if failure == Some(discord_voice::DISCONNECTED_BY_DISCORD)
			&& self.rejoin.as_ref().is_some_and(|rejoin| {
				rejoin.retained.is_none() || self.live.as_ref().is_some_and(|live| live.cues.joined)
			}) {
			note(Level::Error, "removed by the service", &[]);
			return self.give_up_rejoin(state, discord_voice::DISCONNECTED_BY_DISCORD, true);
		}
		if failure.is_some()
			&& self
				.live
				.as_ref()
				// A joined call or its rejoin owns this session and retries it; only a first join
				// may be looking at another client's credentials.
				.is_some_and(|live| live.negotiation.is_some() && !live.cues.joined)
			&& self.rejoin.is_none()
		{
			let mut pending = self.live.as_mut().unwrap().negotiation.take().unwrap();
			pending.failed_candidate = true;
			self.stop();
			self.pending = Some(pending);
			// Only new service credentials can retry. Do not hang up another client's candidate.
			state.status = "Waiting for current voice connection details";
			ctx.request_repaint_after(Duration::from_millis(50));
			return None;
		}
		if failure == Some(discord_voice::DISCONNECTED_BY_DISCORD)
			&& state
				.voice
				.active
				.as_ref()
				.is_some_and(|call| call.guild.is_some())
			&& let Some(live) = self.live.as_mut()
			// A move that kept its socket long ago says nothing about this close.
			&& live.moved.is_none_or(|at| at.elapsed() >= MOVE_WINDOW)
		{
			let waited = live.closed.get_or_insert_with(Instant::now).elapsed();
			if waited < MOVE_GRACE {
				ctx.request_repaint_after(MOVE_GRACE - waited);
				return None;
			}
		}
		let command = if let Some(error) = failure {
			self.fail_or_rejoin(state, error)
		} else {
			command.or_else(|| self.poll_camera(state, ui, ctx))
		};
		if command.is_some() {
			return command;
		}
		let redialed = self.rejoin.as_ref().and_then(|rejoin| {
			let retained = rejoin.retained.as_ref()?;
			Some(crate::screen::Call {
				generation: rejoin.generation,
				channel: rejoin.channel,
				request: retained.request,
				user: retained.user,
				peer: retained.peer,
				session: retained.session.expose(),
				identity: retained.identity.clone(),
			})
		});
		let migrated = self.pending.as_ref().and_then(|pending| {
			Some(crate::screen::Call {
				generation: pending.generation,
				channel: pending.channel,
				request: pending.request,
				user: pending.user,
				peer: pending.peer,
				session: pending.session.as_ref()?.expose(),
				identity: pending.identity.clone()?,
			})
		});
		// The share outlives a redial or a server change of the same session.
		let call = self
			.live
			.as_ref()
			.map(|live| crate::screen::Call {
				generation: live.generation,
				channel: live.channel,
				request: live.request,
				user: live.user,
				peer: live.peer,
				session: live.session.as_str(),
				identity: live.identity.clone(),
			})
			.or(migrated)
			.or(redialed);
		let watched = self.live.as_ref().map(|live| crate::screen::Call {
			generation: live.generation,
			channel: live.channel,
			request: live.request,
			user: live.user,
			peer: live.peer,
			session: live.session.as_str(),
			identity: live.identity.clone(),
		});
		let stream_audio = self.live.as_ref().map(|live| live.stream_audio.clone());
		if let Some(command) = self.screen.poll(runtime, state, ui, ctx, call) {
			return Some(command);
		}
		self.watch
			.poll(runtime, state, ui, ctx, watched, stream_audio)
	}
	fn poll_mic_preview(&mut self, state: &State, ui: &mut ui::MessagingUi, ctx: &egui::Context) {
		if state.demo
			|| !ui.voice_available
			|| !ui.voice_settings_open()
			|| state.voice.active.is_some()
			|| self.pending.is_some()
			|| self.live.is_some()
		{
			ui.voice_preview_requested = false;
			ui.voice_preview_status = "";
		}
		if !ui.voice_preview_requested {
			if self.mic_preview.is_some() {
				ui.voice_preview_status = "";
			}
			self.mic_preview = None;
			ui.voice_preview_level = None;
			ui.voice_preview_telemetry = None;
			return;
		}
		if self.mic_preview.is_none() {
			let failure = Arc::new(OnceLock::new());
			let worker_failure = failure.clone();
			let wake = ctx.clone();
			match Audio::preview(
				Devices {
					input: ui.voice_input.clone(),
					output: ui.voice_output.clone(),
				},
				move |result| {
					if let Err(error) = result {
						let _ = worker_failure.set(error);
					}
					wake.request_repaint();
				},
			) {
				Ok(audio) => {
					self.mic_preview = Some(MicPreview {
						audio,
						devices: Devices {
							input: ui.voice_input.clone(),
							output: ui.voice_output.clone(),
						},
						failure,
						started: Instant::now(),
					})
				}
				Err(error) => {
					ui.voice_preview_status = error;
					ui.voice_preview_requested = false;
					ui.voice_preview_telemetry = None;
					return;
				}
			}
		}
		let preview = self.mic_preview.as_mut().expect("preview started");
		let devices = Devices {
			input: ui.voice_input.clone(),
			output: ui.voice_output.clone(),
		};
		if devices != preview.devices {
			preview.audio.set_devices(devices.clone());
			preview.devices = devices;
			preview.started = Instant::now();
		}
		preview
			.audio
			.set_gain(ui.voice_gain.input_percent, ui.voice_gain.output_percent);
		preview
			.audio
			.set_processing(ui.voice_processing.effective());
		preview.audio.set_ready(true);
		let error = preview.failure.get().copied().or_else(|| {
			if preview.audio.is_stopped() {
				Some("Microphone test stopped; try again.")
			} else if !preview.audio.is_ready() && preview.started.elapsed() >= DEVICE_OPEN_TIMEOUT
			{
				Some(
					"Audio devices did not open; check device selection and microphone permission.",
				)
			} else {
				None
			}
		});
		if let Some(error) = error {
			ui.voice_preview_requested = false;
			ui.voice_preview_level = None;
			ui.voice_preview_telemetry = None;
			ui.voice_preview_status = error;
			self.mic_preview = None;
			return;
		}
		let telemetry = preview.audio.preview_telemetry();
		ui.voice_preview_level = Some(telemetry.output_db);
		ui.voice_preview_telemetry = Some(telemetry);
		ui.voice_preview_status = if preview.audio.microphone_unavailable() {
			"Microphone unavailable; check permission or choose another input. Retrying…"
		} else if preview.audio.is_ready() {
			"Playing your microphone through the selected speakers."
		} else {
			"Opening microphone and speakers…"
		};
		if ctx.input(|input| {
			input.focused
				&& input.viewport().minimized != Some(true)
				&& input.viewport().occluded != Some(true)
		}) {
			ctx.request_repaint_after(Duration::from_millis(50));
		}
	}

	fn poll_camera_test(&mut self, state: &State, ui: &mut ui::MessagingUi, ctx: &egui::Context) {
		let in_call = state.voice.active.is_some() || self.pending.is_some() || self.live.is_some();
		ui.camera_test_available =
			!state.demo && ui.voice_available && discord_voice::camera::SUPPORTED && !in_call;
		ui.camera_test_blocked = if in_call {
			"The preview is off during a call. Turn on your camera in the call to see it here."
		} else {
			""
		};
		if !ui.camera_test_available || !ui.voice_settings_open() {
			ui.camera_test_requested = false;
			ui.camera_test_status = "";
		}
		if let Some(preview) = &self.camera_test {
			if preview.device != ui.voice_camera_device
				|| preview.camera.frame_rate() != ui.voice_camera_rate
			{
				ui.camera_test_requested = false;
				ui.camera_test_status = "";
				ui.toasts.push(
					ui::design::Level::Info,
					"Camera settings changed. Click Preview camera to use them.",
				);
			} else if let Some(error) = preview.camera.error() {
				ui.camera_test_requested = false;
				ui.camera_test_status = "";
				ui.toasts.push(ui::design::Level::Error, error);
			}
		}
		if !ui.camera_test_requested {
			self.camera_test = None;
			ui.camera_test_texture = None;
			return;
		}
		if self.camera_test.is_none() {
			let picture = Arc::new(std::sync::Mutex::new(None));
			let frames = picture.clone();
			let wake = ctx.clone();
			// No transport sender is captured: these frames can only reach the settings texture.
			let on_frame = Arc::new(move |frame: discord_voice::camera::Frame| {
				if let Ok(mut slot) = frames.try_lock()
					&& store_camera_frame(&mut slot, &frame.rgb)
				{
					wake.request_repaint();
				}
			});
			let wake = ctx.clone();
			match discord_voice::camera::Camera::start_with_frame_rate(
				ui.voice_camera_device.clone(),
				ui.voice_camera_rate,
				on_frame,
				Arc::new(move || wake.request_repaint()),
			) {
				Ok(camera) => {
					self.camera_test = Some(CameraTest {
						camera,
						device: ui.voice_camera_device.clone(),
						picture,
					});
					ui.camera_test_status = "Opening camera…";
				}
				Err(error) => {
					ui.camera_test_requested = false;
					ui.camera_test_status = "";
					ui.toasts.push(ui::design::Level::Error, error);
					return;
				}
			}
		}
		let image = self.camera_test.as_ref().and_then(|preview| {
			let mut slot = preview.picture.try_lock().ok()?;
			let (image, dirty) = slot.as_mut()?;
			std::mem::take(dirty).then(|| image.clone())
		});
		if let Some(image) = image {
			if let Some(texture) = &mut ui.camera_test_texture {
				if texture.resolution() == image.resolution() {
					texture.set_partial([0, 0], (*image).clone(), egui::TextureOptions::LINEAR);
				} else {
					texture.set(image, egui::TextureOptions::LINEAR);
				}
			} else {
				ui.camera_test_texture =
					Some(ctx.load_texture("settings-camera", image, egui::TextureOptions::LINEAR));
			}
			ui.camera_test_status = "Local camera preview · not shared";
		}
	}

	fn poll_camera_devices(&mut self, demo: bool, ui: &mut ui::MessagingUi, ctx: &egui::Context) {
		if demo {
			ui.voice_refresh_cameras = false;
			ui.voice_camera_devices_loading = false;
			self.camera_scan = None;
			return;
		}
		if std::mem::take(&mut ui.voice_refresh_cameras) && self.camera_scan.is_none() {
			let (send, receive) = mpsc::sync_channel(1);
			let wake = ctx.clone();
			match std::thread::Builder::new()
				.name("camera-devices".into())
				.spawn(move || {
					let result = std::panic::catch_unwind(discord_voice::camera::devices)
						.unwrap_or(Err("Camera device discovery failed"));
					let _ = send.send(result);
					wake.request_repaint();
				}) {
				Ok(_) => {
					self.camera_scan = Some(receive);
					ui.voice_camera_devices_loading = true;
					ui.voice_camera_device_status = "Looking for cameras…";
				}
				Err(_) => ui.voice_camera_device_status = "Could not start camera device discovery",
			}
		}
		if let Some(scan) = &self.camera_scan {
			match scan.try_recv() {
				Ok(result) => {
					ui.voice_camera_device_status = match result {
						Ok(devices) => {
							ui.voice_cameras = devices;
							if ui.voice_cameras.is_empty() {
								"No cameras found. Check the camera connection or virtual camera installation, then refresh."
							} else {
								"Cameras loaded"
							}
						}
						Err(error) => error,
					};
					self.camera_scan = None;
					ui.voice_camera_devices_loading = false;
				}
				Err(mpsc::TryRecvError::Disconnected) => {
					ui.voice_camera_device_status = "Camera device discovery stopped";
					ui.voice_camera_devices_loading = false;
					self.camera_scan = None;
				}
				Err(mpsc::TryRecvError::Empty) => {}
			}
		}
	}
	fn poll_camera(
		&mut self,
		state: &mut State,
		ui: &mut ui::MessagingUi,
		ctx: &egui::Context,
	) -> Option<Command> {
		let supported = discord_voice::camera::SUPPORTED;
		ui.voice_camera_available = supported
			&& self
				.live
				.as_ref()
				.is_some_and(|live| live.camera_negotiated);
		let requested = state.voice.active.as_ref().is_some_and(|call| call.camera);
		if requested && self.camera.is_some() && self.camera_device != ui.voice_camera_device {
			self.stop_camera();
			ui.voice_camera_preview = None;
			ui.voice_camera_status = "";
			ui.toasts.push(
				ui::design::Level::Info,
				"Camera device changed. Turn on the camera to use the selected device.",
			);
			return state.set_call_camera(false);
		}
		if requested
			&& self.camera_preview.is_some()
			&& self
				.camera
				.as_ref()
				.is_some_and(|camera| camera.frame_rate() != ui.voice_camera_rate)
		{
			self.stop_camera();
			self.camera_restart_deadline = Some(Instant::now() + Duration::from_secs(5));
			ui.voice_camera_preview = None;
			ui.voice_camera_status = "Updating camera frame rate…";
			ctx.request_repaint_after(Duration::from_millis(50));
			return None;
		}
		let preview_allowed = camera_preview_allowed(state);
		let error = self.camera.as_ref().and_then(|camera| camera.error());
		if !requested || !preview_allowed || !ui.voice_camera_available || error.is_some() {
			self.stop_camera();
			ui.voice_camera_preview = None;
			if requested {
				ui.voice_camera_status = "";
				ui.toasts.push(
					ui::design::Level::Error,
					error.unwrap_or("Camera stopped; reconnect securely before turning it on"),
				);
				return state.set_call_camera(false);
			}
			return None;
		}
		if self.camera_preview.is_none() {
			if self.camera.is_some() {
				if self
					.camera_restart_deadline
					.is_some_and(|deadline| Instant::now() < deadline)
				{
					ctx.request_repaint_after(Duration::from_millis(50));
					return None;
				}
				self.camera_restart_deadline = None;
				ui.voice_camera_status = "";
				ui.toasts.push(
					ui::design::Level::Warning,
					"Camera is still closing; try again shortly",
				);
				return state.set_call_camera(false);
			}
			self.camera_restart_deadline = None;
			// An existing preview can survive a Gateway outage, but a new capture must wait.
			let call = state.voice.active.as_ref()?;
			if !state.can_camera(call.channel) {
				return None;
			}
			let live = self.live.as_ref()?;
			self.camera_generation = self.camera_generation.checked_add(1).unwrap_or(1);
			let generation = self.camera_generation;
			let send = live.camera_frames.clone();
			let receive = std::sync::Arc::new(std::sync::Mutex::new(None));
			let preview = receive.clone();
			let start = live.camera_clock;
			let wake = ctx.clone();
			// Numbers every encoded picture, so the transport sees any picture lost on the way.
			let sequence = std::sync::atomic::AtomicU64::new(0);
			let on_frame = std::sync::Arc::new(move |frame: discord_voice::camera::Frame| {
				// Held or dropped pictures carry no H264 but still refresh the local preview.
				let data = frame.h264;
				if !data.is_empty() {
					let sequence = sequence.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
					if data.len() <= discord_voice::camera_video::MAX_FRAME_BYTES {
						let _ = send.try_send(discord_voice::camera_video::Frame {
							generation,
							sequence,
							keyframe: frame.keyframe,
							timestamp: (start.elapsed().as_micros() * 90 / 1000) as u32,
							data,
						});
					}
				}
				if let Ok(mut slot) = preview.try_lock()
					&& store_camera_frame(&mut slot, &frame.rgb)
				{
					wake.request_repaint();
				}
			});
			let wake = ctx.clone();
			match discord_voice::camera::Camera::start_with_frame_rate(
				ui.voice_camera_device.clone(),
				ui.voice_camera_rate,
				on_frame,
				std::sync::Arc::new(move || wake.request_repaint()),
			) {
				Ok(camera) => {
					self.camera_device = ui.voice_camera_device.clone();
					self.camera = Some(camera);
					self.camera_preview = Some(receive);
					ui.voice_camera_status = "Opening camera…";
					live.controls.send_modify(|controls| {
						controls.camera_rate = ui.voice_camera_rate;
						controls.camera = generation;
					});
				}
				Err(error) => {
					ui.voice_camera_status = "";
					ui.toasts.push(ui::design::Level::Error, error);
					return state.set_call_camera(false);
				}
			}
		}
		let image = self.camera_preview.as_ref().and_then(|preview| {
			let mut preview = preview.try_lock().ok()?;
			let (image, dirty) = preview.as_mut()?;
			std::mem::take(dirty).then(|| image.clone())
		});
		if let Some(image) = image {
			if let Some(texture) = &mut ui.voice_camera_preview {
				texture.set(image, egui::TextureOptions::LINEAR);
			} else {
				ui.voice_camera_preview =
					Some(ctx.load_texture("local-camera", image, egui::TextureOptions::LINEAR));
				let cue = model::notification_preferences::Sound::CameraOn;
				if ui.notification_options.allows(cue) {
					ui.notification_preview = Some(cue);
					ctx.request_repaint();
				}
			}
			// The local tile is the confirmation; no lingering status line.
			ui.voice_camera_status = "";
		}
		None
	}
	fn start_media(
		&mut self,
		runtime: &Runtime,
		pending: Pending,
		ui: &ui::MessagingUi,
		ctx: &egui::Context,
		listen_only: bool,
		input_enabled: bool,
	) -> Result<(), &'static str> {
		let (capture_send, capture) = mpsc::sync_channel(8);
		// A few pictures of slack: every predicted picture lost here costs a keyframe.
		let (camera_frames, camera_receive) =
			mpsc::sync_channel(discord_voice::camera_video::MAX_QUEUED_FRAMES);
		let (stream_audio, stream_audio_receive) = mpsc::sync_channel(8);
		let (playback, playback_receive) = mpsc::sync_channel(8);
		let events = Arc::new(std::sync::Mutex::new(NoticeState::default()));
		let status_events = Arc::downgrade(&events);
		let failure = Arc::new(OnceLock::new());
		let audio_failure = failure.clone();
		let (speaking, speakers) = watch::channel([0; 64]);
		let (latency_send, latency) = watch::channel(ui::VoiceLatency::default());
		let wake = ctx.clone();
		let devices = Devices {
			input: ui.voice_input.clone(),
			output: ui.voice_output.clone(),
		};
		let audio = Audio::start(
			devices.clone(),
			capture_send,
			playback_receive,
			move |result| {
				if let Err(error) = result {
					let _ = audio_failure.set(error);
				}
				wake.request_repaint();
			},
		)?;
		let (controls, control_receive) = watch::channel(Controls {
			activity_threshold_db: ui
				.voice_processing
				.effective()
				.sensitivity_db
				.unwrap_or(-70),
			muted: listen_only || ui.voice_push_to_talk,
			voice_bitrate: u32::from(ui.voice_extras.voice_bitrate_kbps) * 1000,
			camera: 0,
			camera_rate: ui.voice_camera_rate,
			deafened: false,
			user_volumes: ui.voice_user_volumes(),
			stream_volume: ui.voice_stream_volume(),
		});
		let remote_video: Arc<std::sync::Mutex<RemotePictures>> =
			Arc::new(std::sync::Mutex::new(RemotePictures::default()));
		let (initially_hidden, initial_wake) =
			crate::watch::voice_video_visibility(ctx, ui.voice_popout_open);
		let (initially_focused, initial_status_wake) =
			crate::watch::voice_viewport_active(ctx, ui.voice_popout_open);
		let remote_video_visible = Arc::new(std::sync::atomic::AtomicBool::new(!initially_hidden));
		let remote_video_popout = Arc::new(std::sync::atomic::AtomicBool::new(
			initial_wake == crate::watch::voice_popout_viewport_id(),
		));
		let remote_video_has_frames = Arc::new(std::sync::atomic::AtomicBool::new(false));
		let ui_focused = Arc::new(std::sync::atomic::AtomicBool::new(initially_focused));
		let status_popout = Arc::new(std::sync::atomic::AtomicBool::new(
			initial_status_wake == crate::watch::voice_popout_viewport_id(),
		));
		let pictures = remote_video.clone();
		let sink_visible = remote_video_visible.clone();
		let sink_popout = remote_video_popout.clone();
		let sink_has_frames = remote_video_has_frames.clone();
		let picture_wake = ctx.clone();
		let sink: discord_voice::VideoSink = Arc::new(move |frame: discord_voice::RemoteFrame| {
			if !sink_visible.load(std::sync::atomic::Ordering::Acquire) {
				return;
			}
			if !frame.picture.is_valid() || frame.picture.data.len() > MAX_REMOTE_FRAME_BYTES {
				return;
			}
			let recycled = {
				let Ok(mut guard) = pictures.lock() else {
					return;
				};
				if !guard.can_accept(frame.user) {
					return;
				}
				guard.take_recycle(frame.user)
			};
			// Copy multi-MB planes outside `Mutex<RemotePictures>`, preserving `Layout::Nv12Strided`.
			let data = copy_remote_bytes(recycled, frame.picture.data);
			let picture = frame.picture.with_data(data);
			let stored = pictures
				.lock()
				.is_ok_and(|mut guard| guard.push_prepared(frame.user, picture));
			if stored {
				sink_has_frames.store(true, std::sync::atomic::Ordering::Release);
			}
			if stored && sink_visible.load(std::sync::atomic::Ordering::Acquire) {
				let target = if sink_popout.load(std::sync::atomic::Ordering::Acquire) {
					crate::watch::voice_popout_viewport_id()
				} else {
					egui::ViewportId::ROOT
				};
				picture_wake.request_repaint_of(target);
			}
		});
		audio.set_controls(listen_only || ui.voice_push_to_talk, false);
		audio.set_input_enabled(input_enabled);
		audio.set_processing(ui.voice_processing.effective());
		audio.set_auto_sensitivity(auto_sensitivity(ui));
		audio.set_gain(ui.voice_gain.input_percent, ui.voice_gain.output_percent);
		let session = Secret::new(
			pending
				.session
				.as_ref()
				.ok_or("Missing voice session")?
				.expose()
				.to_owned(),
		)
		.map_err(|_| "Invalid voice session")?;
		let negotiation_revision = pending
			.negotiation_revision
			.ok_or("Missing voice negotiation revision")?;
		let session_copy = Zeroizing::new(session.expose().to_owned());
		let (token, endpoint) = pending.server.as_ref().ok_or("Missing voice server")?;
		let token = Secret::new(token.expose().to_owned()).map_err(|_| "Invalid voice token")?;
		let endpoint = endpoint.clone();
		let server = (
			Secret::new(token.expose().to_owned()).map_err(|_| "Invalid voice token")?,
			endpoint.clone(),
		);
		let sanitized_endpoint = ui::sanitize_rtc_endpoint(&endpoint).map(|ep| ep.host);
		let credentials = voice::VoiceConnection {
			channel: pending.channel,
			request: pending.request,
			user: pending.user,
			peer: pending.peer,
			guild: pending.guild,
			session,
			token,
			endpoint,
		};
		let identity = pending
			.identity
			.clone()
			.unwrap_or_else(discord_voice::Identity::generate);
		let media_identity = identity.clone();
		let transport_failure = failure.clone();
		let wake = ctx.clone();
		let status_focused = ui_focused.clone();
		let status_popout_flag = status_popout.clone();
		let task = runtime.spawn(async move {
			let status_wake = wake.clone();
			let wake_if_focused = move || {
				if status_focused.load(std::sync::atomic::Ordering::Acquire) {
					let target = if status_popout_flag.load(std::sync::atomic::Ordering::Acquire) {
						crate::watch::voice_popout_viewport_id()
					} else {
						egui::ViewportId::ROOT
					};
					status_wake.request_repaint_of(target);
				}
			};
			let lifecycle_wake = wake.clone();
			let result = discord_voice::run_with_identity(
				credentials,
				capture,
				playback,
				control_receive,
				if discord_voice::camera::SUPPORTED {
					Some(camera_receive)
				} else {
					None
				},
				Some(sink),
				Some(stream_audio_receive),
				move |event| {
					match event {
						Status::Latency(sample) => {
							if let Some(sample) = sample {
								latency_send.send_modify(|latency| latency.push(sample));
							} else {
								latency_send.send_replace(ui::VoiceLatency::default());
							}
							wake_if_focused();
							return Ok(());
						}
						Status::Speaking(users) => {
							speaking.send_replace(*users);
							wake_if_focused();
							return Ok(());
						}
						Status::RemoteAudio => {
							if status_events.strong_count() == 0 {
								return Err(());
							}
							wake_if_focused();
							return Ok(());
						}
						_ => {}
					}
					let Some(slot) = status_events.upgrade() else {
						return Err(());
					};
					let mut notices = slot.lock().map_err(|_| ())?;
					match event {
						Status::TransportReady => {
							notices.transport_ready = Some(negotiation_revision);
						}
						Status::CameraAvailable(available) => {
							notices.camera_available = Some(available);
						}
						Status::Connecting => {
							notices.phase = Some(PhaseNotice::Progress(Phase::ConnectingTransport));
						}
						Status::Discovering => {
							notices.phase = Some(PhaseNotice::Progress(Phase::Discovering));
						}
						Status::Securing => {
							notices.phase = Some(PhaseNotice::Progress(Phase::Securing));
						}
						Status::WaitingForPeer => {
							notices.phase = Some(PhaseNotice::WaitingForPeer);
						}
						Status::Ready { privacy_code } => {
							if privacy_code.len() > 256 {
								return Err(());
							}
							notices.phase = Some(PhaseNotice::MediaReady(privacy_code));
						}
						Status::RemoteAudio | Status::Latency(_) | Status::Speaking(_) => {}
					}
					drop(notices);
					lifecycle_wake.request_repaint();
					Ok(())
				},
				media_identity,
			)
			.await;
			if let Err(error) = result {
				let _ = transport_failure.set(error);
			}
			wake.request_repaint();
		});
		let cues = self.new_cues(pending.generation, pending.channel, pending.preserve_joined);
		let had_audio = pending.had_audio;
		self.live = Some(Live {
			generation: pending.generation,
			channel: pending.channel,
			request: pending.request,
			user: pending.user,
			peer: pending.peer,
			session: session_copy,
			endpoint: sanitized_endpoint,
			negotiation_revision,
			media_ready: false,
			waiting_for_peer: false,
			identity,
			ring_pending: pending.ring,
			cues,
			audio,
			controls,
			events,
			failure,
			speakers,
			latency,
			task,
			devices,
			device_deadline: None,
			camera_frames,
			camera_negotiated: false,
			camera_clock: Instant::now(),
			remote_video,
			remote_video_visible,
			remote_video_popout,
			remote_video_has_frames,
			ui_focused,
			status_popout,
			had_audio,
			stream_audio,
			server,
			moved: None,
			closed: None,
			negotiation: (!pending.confirmed).then_some(pending),
		});
		Ok(())
	}
}
impl Drop for Voice {
	fn drop(&mut self) {
		self.stop();
	}
}

// A peer joining/leaving rekeys media without revoking the local camera gesture.
pub(crate) fn camera_preview_allowed(state: &State) -> bool {
	state.voice.active.as_ref().is_some_and(|call| {
		(matches!(call.phase, Phase::Connected | Phase::Waiting)
			|| (call.connected_at.is_some()
				&& matches!(call.phase, Phase::Securing | Phase::OpeningAudio)))
			&& state.has_camera_access(call.channel)
	})
}

/// Device-free check of preview rendering and the guards that prevent automatic capture.
#[cfg(all(debug_assertions, feature = "demo"))]
pub fn debug_mic_preview_check() {
	ui::MessagingUi::debug_call_switch_check(test_support::existing_call_demo_state());
	discord_voice::audio::debug_processing_check();
	let ctx = egui::Context::default();
	ui::design::apply(&ctx);
	let mut state = test_support::demo_state();
	let mut view = ui::MessagingUi::default();
	view.voice_available = true;
	view.preview_settings("voice");
	assert!(view.voice_settings_open());
	for (width, profile) in [
		(480.0, model::voice_settings::InputProfile::VoiceIsolation),
		(1120.0, model::voice_settings::InputProfile::Studio),
		(1120.0, model::voice_settings::InputProfile::Custom),
	] {
		view.voice_processing.profile = profile;
		for _ in 0..3 {
			ctx.run_ui(
				egui::RawInput {
					screen_rect: Some(egui::Rect::from_min_size(
						egui::Pos2::ZERO,
						egui::vec2(width, 760.0),
					)),
					..Default::default()
				},
				|ui| {
					let _ = view.show(ui, &mut state);
				},
			)
			.drop_without_applying_deltas();
		}
	}
	assert!(!view.voice_preview_requested);
	assert!(!view.camera_test_requested);
	let mut camera_host = Voice::default();
	view.camera_test_requested = true;
	camera_host.poll_camera_test(&state, &mut view, &ctx);
	assert!(!view.camera_test_requested && camera_host.camera_test.is_none());
	state.demo = false;
	view.preview_settings("appearance");
	view.camera_test_requested = true;
	camera_host.poll_camera_test(&state, &mut view, &ctx);
	assert!(!view.camera_test_requested && camera_host.camera_test.is_none());
	state.demo = true;
	view.preview_settings("voice");
	let legacy: local_store::AppPreferences =
		serde_json::from_str(r#"{"voice_noise_suppression":true}"#).unwrap();
	let mut preferences = crate::app_settings::Settings {
		current: legacy,
		..Default::default()
	};
	preferences.apply(&mut view);
	assert_eq!(
		view.voice_processing.effective().suppression,
		model::voice_settings::NoiseSuppression::RnNoise
	);
	view.voice_processing.custom.sensitivity_db = Some(-63);
	preferences.observe(&view);
	let saved = serde_json::to_string(&preferences.current).unwrap();
	let restored: local_store::AppPreferences = serde_json::from_str(&saved).unwrap();
	assert_eq!(restored.voice_processing, Some(view.voice_processing));
	assert!(restored.is_valid());
	let mut voice = Voice::default();
	view.voice_preview_requested = true;
	voice.poll_mic_preview(&state, &mut view, &ctx);
	assert!(!view.voice_preview_requested && voice.mic_preview.is_none());
	state.demo = false;
	view.preview_settings("appearance");
	view.voice_preview_requested = true;
	voice.poll_mic_preview(&state, &mut view, &ctx);
	assert!(!view.voice_preview_requested && voice.mic_preview.is_none());
	println!(
		"Mic/camera preview debug check passed: settings render, opening settings never starts capture, demo and closed-page guards stop requests. No audio devices opened."
	);
}

/// Offline cue selection check; no Discord connection or audio devices are opened.
#[cfg(any(test, all(debug_assertions, feature = "demo")))]
pub fn debug_call_cues_check() {
	let participant = |id| voice::Participant {
		user: Id(id),
		muted: false,
		deafened: false,
		server_muted: false,
		server_deafened: false,
		video: false,
		streaming: false,
	};
	let owner = participant(1);
	let peer = participant(2);
	let mut cues = CallCues::default();
	assert_eq!(cues.poll(false, true, owner.user, &[owner, peer]), None);
	assert_eq!(
		cues.poll(true, true, owner.user, &[owner, peer]),
		Some(Sound::UserJoin)
	);
	let mut muted_peer = peer;
	muted_peer.muted = true;
	assert_eq!(
		cues.poll(true, true, owner.user, &[muted_peer, owner]),
		None
	);
	// Device reopening and rekeying do not announce this same call again.
	assert_eq!(cues.poll(false, true, owner.user, &[owner, peer]), None);
	assert_eq!(cues.poll(true, true, owner.user, &[owner, peer]), None);
	// Compare identities rather than counts; departures can themselves trigger rekeying.
	let replacement = participant(3);
	assert_eq!(
		cues.poll(false, true, owner.user, &[owner, replacement]),
		Some(Sound::UserLeave)
	);
	assert_eq!(
		cues.poll(true, true, owner.user, &[owner, replacement]),
		None
	);
	assert_eq!(cues.poll(false, false, owner.user, &[]), None);
	assert_eq!(cues.poll(true, true, owner.user, &[owner]), None);
	// A remote join is audible even while it rekeys media, and only once.
	assert_eq!(
		cues.poll(false, true, owner.user, &[owner, peer]),
		Some(Sound::UserJoin)
	);
	assert_eq!(cues.poll(true, true, owner.user, &[peer, owner]), None);
	assert_eq!(
		cues.poll(true, true, owner.user, &[owner, muted_peer]),
		None
	);
	assert_eq!(
		cues.poll(true, true, owner.user, &[owner]),
		Some(Sound::UserLeave)
	);
	assert_eq!(cues.poll(true, true, owner.user, &[owner]), None);
	// Another participant going live is announced once; the local share cues itself.
	let mut streaming_peer = peer;
	streaming_peer.streaming = true;
	let mut streaming_owner = owner;
	streaming_owner.streaming = true;
	assert_eq!(
		cues.poll(true, true, owner.user, &[owner, peer]),
		Some(Sound::UserJoin)
	);
	assert_eq!(
		cues.poll(true, true, owner.user, &[streaming_owner, peer]),
		None
	);
	assert_eq!(
		cues.poll(true, true, owner.user, &[owner, streaming_peer]),
		Some(Sound::ScreenShareOn)
	);
	assert_eq!(
		cues.poll(true, true, owner.user, &[owner, streaming_peer]),
		None
	);
	assert_eq!(cues.poll(true, true, owner.user, &[owner, peer]), None);
	// Streams already live when this device joins or resynchronises are not announced.
	assert_eq!(cues.poll(true, false, owner.user, &[]), None);
	assert_eq!(
		cues.poll(true, true, owner.user, &[owner, streaming_peer]),
		None
	);
	assert_eq!(
		CallCues::default().poll(true, true, owner.user, &[owner, streaming_peer]),
		Some(Sound::UserJoin)
	);
	assert_eq!(
		CallCues::default().poll(true, true, owner.user, &[owner]),
		Some(Sound::UserJoin),
		"a new explicitly started call has its own join cue"
	);
	println!(
		"Call cue debug check passed: local/remote joins, departures, remote streams, rekeying and reconnect suppression. No audio devices opened."
	);
}

/// A service takeover is informational and only belongs to the current local call.
pub fn takeover_notice(state: &State, event: &Event) -> Option<&'static str> {
	let Event::Voice(voice::Event::TakenOver { channel, request }) = event else {
		return None;
	};
	state
		.voice
		.active
		.as_ref()
		.is_some_and(|call| call.channel == *channel && call.request == *request)
		.then_some("voice-call-moved-to-another-client")
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn call_cues_track_joins_and_departures_without_reconnect_noise() {
		debug_call_cues_check();
	}

	#[test]
	fn optimization_remote_video_reuses_the_latest_frame_buffer() {
		let mut pictures = RemotePictures::default();
		let frame = |data: &'static [u8], width| discord_voice::RemoteFrame {
			presentation: None,
			user: 7,
			picture: platform::video::Picture {
				width,
				height: 2,
				layout: platform::video::Layout::I420,
				color: platform::video::Color::WEBRTC,
				rotation: 0,
				data,
			},
		};
		const TWO: [u8; 6] = [16, 16, 16, 16, 128, 128];
		assert!(store_remote_frame(&mut pictures, frame(&TWO, 2)));
		let planes = pictures.slots[0].1.data.as_ptr();
		// Draining out for unlocked GPU upload and recycling returns the exact allocation.
		let mut staged = Vec::new();
		pictures.take_dirty_into(&mut staged);
		assert_eq!(staged.len(), 1);
		assert_eq!(staged[0].1.data.as_ptr(), planes);
		pictures.recycle_buffer(staged.pop().unwrap().1.data);
		assert!(store_remote_frame(&mut pictures, frame(&TWO, 2)));
		assert_eq!(pictures.slots[0].1.data.as_ptr(), planes);
		assert!(pictures.slots[0].2);
		// A smaller picture keeps the allocation; invalid planes are rejected.
		pictures.slots[0].2 = false;
		assert!(store_remote_frame(
			&mut pictures,
			frame(&[16, 16, 128, 128], 1)
		));
		assert_eq!(pictures.slots[0].1.data.as_ptr(), planes);
		assert_eq!(
			(pictures.slots[0].1.width, pictures.slots[0].1.data.len()),
			(1, 4)
		);
		assert!(!store_remote_frame(&mut pictures, frame(&[16], 1)));
		// Strided NV12 layout is preserved verbatim across take/recycle.
		let stride = platform::video::GPU_ROW_ALIGNMENT;
		let strided_data = vec![0x33_u8; stride * 3];
		let strided = platform::video::Picture::from_nv12_strided(
			6,
			2,
			stride,
			stride,
			platform::video::Color::WEBRTC,
			0,
			strided_data.as_slice(),
		)
		.expect("valid strided nv12");
		assert!(store_remote_frame(
			&mut pictures,
			discord_voice::RemoteFrame {
				presentation: None,
				user: 9,
				picture: strided,
			}
		));
		pictures.take_dirty_into(&mut staged);
		let (_, taken) = staged.into_iter().find(|(id, _)| *id == 9).unwrap();
		assert_eq!(
			taken.layout,
			platform::video::Layout::Nv12Strided {
				y_stride: stride as u32,
				uv_stride: stride as u32,
			}
		);
	}

	#[test]
	#[allow(clippy::field_reassign_with_default)] // MessagingUi has private fields in another crate.
	fn camera_discovery_updates_selection_without_starting_capture_and_demo_does_not_scan() {
		let mut voice = Voice::default();
		let mut ui = ui::MessagingUi::default();
		ui.voice_refresh_cameras = true;
		let ctx = egui::Context::default();
		voice.poll_camera_devices(true, &mut ui, &ctx);
		assert!(voice.camera_scan.is_none() && !ui.voice_refresh_cameras);
		let (send, receive) = mpsc::sync_channel(1);
		voice.camera_scan = Some(receive);
		ui.voice_camera_devices_loading = true;
		ui.voice_camera_device = Some("dshow:second".into());
		send.send(Ok(vec![
			("dshow:first".into(), "First camera".into()),
			("dshow:second".into(), "Second camera".into()),
		]))
		.unwrap();
		voice.poll_camera_devices(false, &mut ui, &ctx);
		assert_eq!(ui.voice_cameras.len(), 2);
		assert_eq!(ui.voice_camera_device.as_deref(), Some("dshow:second"));
		assert!(!ui.voice_camera_devices_loading);
		assert!(voice.camera.is_none() && voice.camera_scan.is_none());
		let (send, receive) = mpsc::sync_channel(1);
		voice.camera_scan = Some(receive);
		send.send(Ok(vec![])).unwrap();
		voice.poll_camera_devices(true, &mut ui, &ctx);
		assert_eq!(
			ui.voice_cameras.len(),
			2,
			"Demo must not consume a real device scan"
		);
		assert!(voice.camera_scan.is_none());
	}
	#[test]
	fn local_camera_survives_peer_rekeys_but_requires_join_and_permission() {
		for mut state in [
			test_support::call_demo_state(),
			test_support::voice_demo_state(),
		] {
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
			for phase in [
				Phase::Waiting,
				Phase::Securing,
				Phase::OpeningAudio,
				Phase::Connected,
				Phase::Waiting,
			] {
				state.voice.active.as_mut().unwrap().phase = phase;
				assert!(
					camera_preview_allowed(&state),
					"phase={phase:?}, channel={:?}, can_call={}, permission={:?}",
					state.voice.active.as_ref().unwrap().channel,
					state.can_call(state.voice.active.as_ref().unwrap().channel),
					state.permission(
						state.voice.active.as_ref().unwrap().channel,
						model::permissions::STREAM
					)
				);
			}
			let channel = state.voice.active.as_ref().unwrap().channel;
			state.voice.active.as_mut().unwrap().camera = true;
			state.apply(client_core::Envelope {
				generation: state.generation,
				event: Event::Disconnected,
			});
			assert!(!state.gateway_connected);
			assert!(state.voice.active.as_ref().unwrap().camera);
			assert!(state.has_camera_access(channel));
			assert!(!state.can_camera(channel));
			assert!(camera_preview_allowed(&state));
			state.apply(client_core::Envelope {
				generation: state.generation,
				event: Event::Resumed,
			});
			assert!(state.gateway_connected);
			assert!(state.can_camera(channel));
			assert!(camera_preview_allowed(&state));
			state.voice.active.as_mut().unwrap().connected_at = None;
			for phase in [
				Phase::Connecting,
				Phase::Securing,
				Phase::OpeningAudio,
				Phase::Failed,
			] {
				state.voice.active.as_mut().unwrap().phase = phase;
				assert!(!camera_preview_allowed(&state));
			}
			state.voice.active.as_mut().unwrap().phase = Phase::Waiting;
			state.demo = true;
			assert!(!camera_preview_allowed(&state));
			state.demo = false;
			state.auth = client_core::auth::AuthState::Expired;
			assert!(!camera_preview_allowed(&state));
			state.auth = client_core::auth::AuthState::Authenticated;
			if state.voice.active.as_ref().unwrap().guild.is_some() {
				let mut revoked_role =
					state.permissions.guilds[&Id(10)].roles.as_ref().unwrap()[0].clone();
				revoked_role.bits &= !model::permissions::STREAM;
				state.apply(client_core::Envelope {
					generation: state.generation,
					event: Event::Permissions(client_core::permissions::Event::Role {
						guild: Id(10),
						role: revoked_role,
					}),
				});
				assert!(!state.has_camera_access(channel));
				assert!(!camera_preview_allowed(&state));
			}
			state.voice.active = None;
			assert!(!camera_preview_allowed(&state));
		}
	}

	#[test]
	fn audio_opening_has_a_deadline_that_clears_on_readiness_or_security_pause() {
		let now = Instant::now();
		let mut deadline = None;
		assert_eq!(device_wait(&mut deadline, false, now), Ok(None));
		assert_eq!(
			device_wait(&mut deadline, true, now),
			Ok(Some(DEVICE_OPEN_TIMEOUT))
		);
		assert_eq!(
			device_wait(&mut deadline, true, now + Duration::from_secs(19)),
			Ok(Some(Duration::from_secs(1)))
		);
		assert!(device_wait(&mut deadline, true, now + DEVICE_OPEN_TIMEOUT).is_err());
		assert_eq!(
			device_wait(&mut deadline, false, now + DEVICE_OPEN_TIMEOUT),
			Ok(None)
		);
		assert!(deadline.is_none());
		assert_eq!(
			device_wait(&mut deadline, true, now + DEVICE_OPEN_TIMEOUT),
			Ok(Some(DEVICE_OPEN_TIMEOUT))
		);
	}
	#[test]
	fn microphone_requires_speak_and_focused_push_to_talk_without_vad() {
		use model::permissions as p;
		let mut state = test_support::demo_state();
		let bits = p::VIEW_CHANNEL | p::CONNECT | p::SPEAK;
		state.permissions.guilds.insert(
			Id(10),
			p::Guild {
				id: Id(10),
				owner: Some(Id(999)),
				roles: Some(vec![p::Role {
					name: String::new(),
					color: 0,
					secondary_color: None,
					tertiary_color: None,
					position: 0,
					hoist: false,
					managed: false,
					id: Id(10),
					bits,
				}]),
				member: Some(p::Member {
					roles: vec![],
					timeout_until: None,
				}),
			},
		);
		state.permissions.channels.insert(
			Id(25),
			p::Channel {
				id: Id(25),
				guild: Id(10),
				overwrites: Some(vec![]),
			},
		);
		assert!(permission_mutes_microphone(&state, Id(25), false, false));
		assert!(permission_mutes_microphone(&state, Id(25), false, true));
		assert!(permission_mutes_microphone(&state, Id(25), true, false));
		assert!(!permission_mutes_microphone(&state, Id(25), true, true));
		state
			.permissions
			.guilds
			.get_mut(&Id(10))
			.unwrap()
			.roles
			.as_mut()
			.unwrap()[0]
			.bits |= p::USE_VAD;
		state.permissions.clear_cache();
		assert!(!permission_mutes_microphone(&state, Id(25), false, false));
		state
			.permissions
			.guilds
			.get_mut(&Id(10))
			.unwrap()
			.roles
			.as_mut()
			.unwrap()[0]
			.bits &= !p::SPEAK;
		state.permissions.clear_cache();
		assert!(permission_mutes_microphone(&state, Id(25), true, true));
		state.permissions.channels.remove(&Id(25));
		state.permissions.clear_cache();
		assert!(permission_mutes_microphone(&state, Id(25), true, true));
	}
	#[test]
	fn group_negotiation_uses_the_voice_roster_and_preserves_one_to_one_peer_pinning() {
		for kind in [1, 3] {
			let mut state = test_support::demo_state();
			state.demo = false;
			let channel = state.channels.iter_mut().find(|c| c.id == Id(22)).unwrap();
			channel.kind = kind;
			let peer = channel.recipients[0].id;
			if kind == 3 {
				let mut other = channel.recipients[0].clone();
				other.id = Id(999);
				channel.recipients.push(other);
			}
			state.start_call(Id(22), true).unwrap();
			let mut manager = Voice::default();
			manager.begin(&state, true).unwrap();
			let pending = manager.pending.as_ref().unwrap();
			assert_eq!(pending.guild, None);
			assert_eq!(pending.peer, (kind == 1).then_some(peer));
			assert!(pending.ring);
			assert!(manager.live.is_none());
		}
	}
	#[test]
	fn guild_negotiation_has_no_dm_peer_or_ringing_and_opens_no_devices() {
		let mut state = test_support::demo_state();
		state.demo = false;
		let command = state.start_call(Id(25), true).unwrap();
		assert!(matches!(
			command,
			Command::Voice(voice::Command::Join { ring: false, .. })
		));
		let mut manager = Voice::default();
		manager.begin(&state, true).unwrap();
		let pending = manager.pending.as_ref().unwrap();
		assert_eq!(pending.guild, Some(Id(10)));
		assert_eq!(pending.peer, None);
		assert!(!pending.ring);
		assert!(manager.live.is_none());
		state.leave_call();
		manager.hang_up(&state);
		assert!(manager.pending.is_none());
		assert!(
			!manager.leave_cue,
			"a call that never connected ends silently"
		);
	}
	#[test]
	fn a_departure_that_arrives_during_backoff_still_confirms_the_rejoin() {
		let mut state = test_support::demo_state();
		state.demo = false;
		state.start_call(Id(25), false).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		state.reconnect_call(request, 1, "Voice socket failed; rejoin the call");
		let mut manager = Voice::default();
		// The attempt's five seconds ran out before Discord answered, so the next attempt is
		// already waiting when the confirmation finally arrives.
		manager.rejoin = Some(Rejoin {
			generation: state.generation,
			channel: Id(25),
			attempt: 2,
			at: Some(Instant::now() + Duration::from_secs(5)),
			recovered: None,
			camera: false,
			watching: Vec::new(),
			had_audio: false,
			departed: false,
			departure_confirmed: false,
			retained: None,
			redials: 0,
			share: None,
			access_deadline: None,
		});
		let mut stale = Event::Voice(voice::Event::Departed {
			channel: Id(25),
			request: request + 1,
		});
		assert!(manager.observe(&state, &mut stale).is_none());
		assert!(!manager.rejoin.as_ref().unwrap().departure_confirmed);
		let mut event = Event::Voice(voice::Event::Departed {
			channel: Id(25),
			request,
		});
		assert!(manager.observe(&state, &mut event).is_none());
		let rejoin = manager.rejoin.as_ref().unwrap();
		assert!(
			rejoin.departed && rejoin.departure_confirmed,
			"a late confirmation still counts, so the next attempt joins instead of leaving again"
		);
		assert!(
			rejoin.at.is_some_and(|at| at <= Instant::now()),
			"the wait is cut short so the join happens on the next frame"
		);
	}
	#[test]
	fn a_stored_departure_for_another_request_does_not_skip_leaving() {
		let mut state = test_support::demo_state();
		state.demo = false;
		state.gateway_connected = true;
		state.start_call(Id(25), false).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		state.reconnect_call(request, 1, "Synthetic transport loss");
		state.voice.departed = Some((Id(25), request + 1));
		let mut manager = Voice::default();
		manager.rejoin = Some(Rejoin {
			generation: state.generation,
			channel: Id(25),
			attempt: 1,
			at: Some(Instant::now()),
			recovered: None,
			camera: false,
			watching: Vec::new(),
			had_audio: false,
			departed: false,
			departure_confirmed: false,
			retained: None,
			redials: 0,
			share: None,
			access_deadline: None,
		});
		let command = manager.poll_rejoin(
			&mut state,
			&mut ui::MessagingUi::default(),
			&egui::Context::default(),
		);
		assert!(
			matches!(command, Some(Command::Voice(voice::Command::Leave { channel: Id(25), request: left })) if left == request)
		);
		assert!(!manager.rejoin.as_ref().unwrap().departure_confirmed);
	}

	#[test]
	fn other_apps_are_lowered_only_for_the_chosen_speakers() {
		let mut extras = model::user_settings::VoiceExtrasPreferences {
			voice_attenuation_percent: 60,
			..Default::default()
		};
		let own = Some(Id(1));
		assert_eq!(attenuation(&extras, own, [Id(1), Id(2)]), 0);
		extras.voice_attenuation_others = true;
		assert_eq!(attenuation(&extras, own, [Id(1)]), 0);
		assert_eq!(attenuation(&extras, own, [Id(2)]), 60);
		extras.voice_attenuation_self = true;
		assert_eq!(attenuation(&extras, own, [Id(1)]), 60);
		assert_eq!(attenuation(&extras, own, []), 0);
	}

	#[test]
	fn a_failed_rejoin_leaves_the_channel_and_plays_the_leave_cue() {
		let mut state = test_support::demo_state();
		state.demo = false;
		state.start_call(Id(25), false).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		state.reconnect_call(
			request,
			voice::MAX_REJOIN_ATTEMPTS,
			"Voice socket failed; rejoin the call",
		);
		let mut manager = Voice::default();
		manager.rejoin = Some(Rejoin {
			generation: state.generation,
			channel: Id(25),
			attempt: voice::MAX_REJOIN_ATTEMPTS,
			at: None,
			recovered: None,
			camera: false,
			watching: Vec::new(),
			had_audio: false,
			departed: true,
			departure_confirmed: true,
			retained: None,
			redials: 0,
			share: None,
			access_deadline: None,
		});
		assert!(!manager.leave_cue);
		let command = manager.fail_or_rejoin(&mut state, "Rejoin failed");
		assert!(matches!(
			command,
			Some(Command::Voice(voice::Command::Leave { channel: Id(25), request: left })) if left == request
		));
		assert!(manager.leave_cue && manager.rejoin.is_none());
		let call = state.voice.active.as_ref().unwrap();
		assert_eq!(call.phase, Phase::Failed);
		assert!(call.reconnecting.is_none());
	}
	#[test]
	fn an_exhausted_rejoin_that_had_connected_still_plays_the_leave_cue() {
		let mut state = test_support::demo_state();
		state.demo = false;
		state.start_call(Id(25), false).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		// The last attempt reached Waiting (clearing `reconnecting`) before devices failed.
		state.apply_voice(voice::Event::Progress {
			channel: Id(25),
			request,
			phase: Phase::Waiting,
		});
		assert!(state.voice.active.as_ref().unwrap().reconnecting.is_none());
		let mut manager = Voice::default();
		manager.rejoin = Some(Rejoin {
			generation: state.generation,
			channel: Id(25),
			attempt: voice::MAX_REJOIN_ATTEMPTS,
			at: None,
			recovered: None,
			camera: false,
			watching: Vec::new(),
			had_audio: false,
			departed: true,
			departure_confirmed: true,
			retained: None,
			redials: 0,
			share: None,
			access_deadline: None,
		});
		assert!(matches!(
			manager.fail_or_rejoin(&mut state, "Audio devices stopped"),
			Some(Command::Voice(voice::Command::Leave { channel: Id(25), request: left })) if left == request
		));
		assert!(manager.leave_cue && manager.rejoin.is_none());
		assert_eq!(state.voice.active.as_ref().unwrap().phase, Phase::Failed);
	}
	#[test]
	fn a_gateway_outage_during_rejoin_asks_again_without_spending_an_attempt() {
		let runtime = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap();
		let mut state = test_support::demo_state();
		state.demo = false;
		state.gateway_connected = true;
		state.start_call(Id(25), false).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		state.reconnect_call(request, 1, "Voice socket failed; rejoin the call");
		let mut manager = Voice::default();
		manager.rejoin = Some(Rejoin {
			generation: state.generation,
			channel: Id(25),
			attempt: 1,
			at: Some(Instant::now()),
			recovered: None,
			camera: false,
			watching: Vec::new(),
			had_audio: false,
			departed: true,
			departure_confirmed: true,
			retained: None,
			redials: 0,
			share: None,
			access_deadline: None,
		});
		let mut ui = ui::MessagingUi::default();
		let context = egui::Context::default();
		let is_join = |command: &Option<Command>| {
			matches!(
				command,
				Some(Command::Voice(voice::Command::Join {
					channel: Id(25),
					ring: false,
					..
				}))
			)
		};
		assert!(is_join(&manager.poll_rejoin(&mut state, &mut ui, &context)));
		manager.begin(&state, false).unwrap();
		// The gateway drops before Discord answers the join: that answer is lost.
		state.gateway_connected = false;
		assert!(
			manager
				.poll(&runtime, &mut state, &mut ui, &context)
				.is_none()
		);
		assert!(manager.pending.is_none());
		let rejoin = manager.rejoin.as_ref().unwrap();
		assert!(rejoin.attempt == 1 && rejoin.at.is_some());
		// Nothing is sent while offline.
		assert!(
			manager
				.poll(&runtime, &mut state, &mut ui, &context)
				.is_none()
		);
		// Back online, the same attempt asks again.
		state.gateway_connected = true;
		assert!(is_join(
			&manager.poll(&runtime, &mut state, &mut ui, &context)
		));
		assert_eq!(
			state
				.voice
				.active
				.as_ref()
				.unwrap()
				.reconnecting
				.map(|r| r.0),
			Some(1)
		);
		// An attempt that fails while the gateway looked connected asks the app to check it.
		manager.begin(&state, false).unwrap();
		assert!(!manager.gateway_check);
		assert!(
			manager
				.fail_or_rejoin(&mut state, "Rejoin timed out")
				.is_none()
		);
		assert!(manager.gateway_check && manager.rejoin.as_ref().unwrap().attempt == 2);
	}
	#[test]
	fn a_rejoin_budget_renews_only_after_uninterrupted_health() {
		let mut state = test_support::demo_state();
		state.demo = false;
		state.start_call(Id(25), false).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		let mut manager = Voice::default();
		let stable_since = Instant::now() - REJOIN_STABLE - Duration::from_secs(1);
		manager.rejoin = Some(Rejoin {
			generation: state.generation,
			channel: Id(25),
			attempt: 2,
			at: None,
			recovered: Some(stable_since),
			camera: false,
			watching: Vec::new(),
			had_audio: false,
			departed: true,
			departure_confirmed: true,
			retained: None,
			redials: 0,
			share: None,
			access_deadline: None,
		});
		let mut ui = ui::MessagingUi::default();
		let context = egui::Context::default();
		// A later socket resume interrupts the recovered call: the timer restarts.
		state.apply_voice(voice::Event::Progress {
			channel: Id(25),
			request,
			phase: Phase::Securing,
		});
		assert!(manager.poll_rejoin(&mut state, &mut ui, &context).is_none());
		let rejoin = manager
			.rejoin
			.as_ref()
			.expect("budget kept while unhealthy");
		assert!(rejoin.recovered.is_none() && rejoin.attempt == 2);
		// Healthy again: counting starts now, not from the first recovery.
		state.apply_voice(voice::Event::Progress {
			channel: Id(25),
			request,
			phase: Phase::Connected,
		});
		assert!(manager.poll_rejoin(&mut state, &mut ui, &context).is_none());
		assert!(manager.rejoin.as_ref().unwrap().recovered.is_some());
		manager.rejoin.as_mut().unwrap().recovered = Some(stable_since);
		assert!(manager.poll_rejoin(&mut state, &mut ui, &context).is_none());
		assert!(
			manager.rejoin.is_none(),
			"stable long enough renews the budget"
		);
	}
	#[test]
	fn invalidation_leaves_service_but_never_sends_old_account_commands() {
		let runtime = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap();
		let mut state = test_support::demo_state();
		state.demo = false;
		state.start_call(Id(25), false).unwrap();
		let mut manager = Voice::default();
		manager.begin(&state, false).unwrap();
		state.disconnect_voice("Discord gateway connection lost; rejoin after reconnecting");
		let mut ui = ui::MessagingUi::default();
		let context = egui::Context::default();
		assert!(matches!(
			manager.poll(&runtime, &mut state, &mut ui, &context),
			Some(Command::Voice(voice::Command::AbandonSession {
				channel: Id(25),
				..
			}))
		));
		assert!(manager.pending.is_none());
		state.leave_call();
		state.start_call(Id(25), false).unwrap();
		manager.begin(&state, false).unwrap();
		state.generation += 1;
		assert!(
			manager
				.poll(&runtime, &mut state, &mut ui, &context)
				.is_none()
		);
		assert!(manager.pending.is_none());
	}
	#[test]
	fn takeover_notice_is_only_for_the_current_call_request() {
		let mut state = test_support::demo_state();
		state.demo = false;
		state.start_call(Id(22), false).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		let event = |channel, request| Event::Voice(voice::Event::TakenOver { channel, request });
		assert!(takeover_notice(&state, &event(Id(23), request)).is_none());
		assert!(takeover_notice(&state, &event(Id(22), request + 1)).is_none());
		assert_eq!(
			takeover_notice(&state, &event(Id(22), request)),
			Some("voice-call-moved-to-another-client")
		);
		state.apply_voice(voice::Event::TakenOver {
			channel: Id(22),
			request,
		});
		assert!(takeover_notice(&state, &event(Id(22), request)).is_none());
	}
	#[test]
	fn takeover_stops_local_negotiation_without_sending_a_service_hangup() {
		let runtime = Runtime::new().unwrap();
		let mut state = test_support::demo_state();
		state.demo = false;
		state.start_call(Id(22), false).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		let mut manager = Voice::default();
		manager.begin(&state, false).unwrap();
		let mut stale = Event::Voice(voice::Event::TakenOver {
			channel: Id(22),
			request: request + 1,
		});
		assert!(manager.observe(&state, &mut stale).is_none());
		assert!(manager.pending.is_some());
		let mut event = Event::Voice(voice::Event::TakenOver {
			channel: Id(22),
			request,
		});
		assert!(manager.observe(&state, &mut event).is_none());
		assert!(manager.pending.is_none());
		let Event::Voice(event) = event else {
			unreachable!()
		};
		state.apply_voice(event);
		let mut ui = ui::MessagingUi::default();
		let context = egui::Context::default();
		assert!(
			manager
				.poll(&runtime, &mut state, &mut ui, &context)
				.is_none()
		);
		assert!(state.start_call(Id(22), false).is_some());
		assert!(manager.begin(&state, false).is_ok());
	}
	#[test]
	fn confirmation_failure_abandons_only_the_current_unconfirmed_candidate() {
		let mut state = test_support::demo_state();
		state.demo = false;
		state.gateway_connected = true;
		state.start_call(Id(22), false).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		let mut manager = Voice::default();
		manager.begin(&state, false).unwrap();
		let pending = manager.pending.as_mut().unwrap();
		pending.session = Some(Secret::new("synthetic-session".into()).unwrap());
		pending.server = Some((
			Secret::new("synthetic-token".into()).unwrap(),
			"synthetic.discord.media".into(),
		));
		pending.negotiation_revision = Some(2);
		let started = pending.started;
		let failure = |channel, attempt, revision| {
			Event::Voice(voice::Event::SessionConfirmationFailed {
				channel,
				request: attempt,
				revision,
				message: "Call confirmation was not sent; the voice queue is full",
			})
		};
		state.voice.active.as_mut().unwrap().phase = Phase::Securing;
		for (channel, attempt, revision) in [
			(Id(22), request, 1),
			(Id(23), request, 2),
			(Id(22), request + 1, 2),
		] {
			assert!(
				manager
					.observe(&state, &mut failure(channel, attempt, revision))
					.is_none()
			);
			assert_eq!(manager.pending.as_ref().unwrap().started, started);
		}
		for phase in [
			Phase::Connected,
			Phase::Waiting,
			Phase::Ringing,
			Phase::OpeningAudio,
			Phase::Failed,
		] {
			state.voice.active.as_mut().unwrap().phase = phase;
			assert!(
				manager
					.observe(&state, &mut failure(Id(22), request, 2))
					.is_none()
			);
		}
		for phase in [
			Phase::Connecting,
			Phase::ConnectingTransport,
			Phase::Discovering,
			Phase::Securing,
		] {
			state.voice.active.as_mut().unwrap().phase = phase;
			assert!(
				manager
					.observe(&state, &mut failure(Id(22), request, 2))
					.is_some()
			);
		}
		manager.pending.as_mut().unwrap().generation += 1;
		assert!(
			manager
				.observe(&state, &mut failure(Id(22), request, 2))
				.is_none()
		);
		manager.pending.as_mut().unwrap().generation = state.generation;
		manager.pending.as_mut().unwrap().failed_candidate = true;
		assert!(
			manager
				.observe(&state, &mut failure(Id(22), request, 2))
				.is_none()
		);
		manager.pending.as_mut().unwrap().failed_candidate = false;
		manager.pending.as_mut().unwrap().started = Instant::now() - Duration::from_secs(31);
		assert!(
			manager
				.observe(&state, &mut failure(Id(22), request, 2))
				.is_none()
		);
		manager.pending.as_mut().unwrap().started = started;
		let auth = state.auth;
		// Core cannot fail a candidate merely from its channel/request: revision lives in Desktop.
		state.apply(client_core::Envelope {
			generation: state.generation,
			event: failure(Id(22), request, 1),
		});
		assert_eq!(state.voice.active.as_ref().unwrap().phase, Phase::Securing);
		let error = manager
			.observe(&state, &mut failure(Id(22), request, 2))
			.unwrap();
		assert!(
			matches!(manager.fail(&mut state, error), Some(Command::Voice(voice::Command::AbandonSession { channel: Id(22), request: attempt })) if attempt == request)
		);
		assert_eq!(state.auth, auth);
		assert!(state.gateway_connected);
		assert_eq!(state.voice.active.as_ref().unwrap().phase, Phase::Failed);
		assert!(manager.pending.is_none() && manager.live.is_none());
		assert!(
			manager
				.observe(&state, &mut failure(Id(22), request, 2))
				.is_none()
		);
	}

	#[test]
	fn confirmation_failure_stops_live_unconfirmed_transport_and_audio_worker() {
		// The audio worker stays behind its initial ready=false gate throughout this test:
		// it never enumerates/opens devices. The transport is only a pending local task.
		let runtime = Runtime::new().unwrap();
		let mut state = test_support::demo_state();
		state.demo = false;
		state.gateway_connected = true;
		state.start_call(Id(22), false).unwrap();
		state.voice.active.as_mut().unwrap().phase = Phase::Securing;
		let request = state.voice.active.as_ref().unwrap().request;
		let auth = state.auth;
		let mut manager = Voice::default();
		manager.begin(&state, false).unwrap();
		let mut pending = manager.pending.take().unwrap();
		pending.session = Some(Secret::new("synthetic-session".into()).unwrap());
		pending.server = Some((
			Secret::new("synthetic-token".into()).unwrap(),
			"synthetic.discord.media".into(),
		));
		pending.negotiation_revision = Some(2);
		let (capture, _captured) = mpsc::sync_channel(8);
		let (_playback, playback) = mpsc::sync_channel(8);
		let (device_event, device_events) = mpsc::sync_channel(1);
		let audio = Audio::start(Devices::default(), capture, playback, move |event| {
			let _ = device_event.try_send(event);
		})
		.unwrap();
		assert!(!audio.is_ready());
		let gate = audio.gate.clone();
		assert!(!gate.ready.load(std::sync::atomic::Ordering::Acquire));
		struct OnDrop(Option<tokio::sync::oneshot::Sender<()>>);
		impl Drop for OnDrop {
			fn drop(&mut self) {
				let _ = self.0.take().unwrap().send(());
			}
		}
		let (started, running) = tokio::sync::oneshot::channel();
		let (stopped, finished) = tokio::sync::oneshot::channel();
		let task = runtime.spawn(async move {
			let _on_drop = OnDrop(Some(stopped));
			let _ = started.send(());
			std::future::pending::<()>().await;
		});
		runtime.block_on(async {
			tokio::time::timeout(Duration::from_secs(2), running)
				.await
				.unwrap()
				.unwrap();
		});
		let transport = task.abort_handle();
		let (controls, _control_events) = watch::channel(Controls::default());
		let events = Arc::new(std::sync::Mutex::new(NoticeState::default()));
		let (_speaking, speakers) = watch::channel([0; 64]);
		let (_latency, latency) = watch::channel(ui::VoiceLatency::default());
		let (camera_frames, _camera_frames) = mpsc::sync_channel(1);
		let (stream_audio, _stream_audio) = mpsc::sync_channel(8);
		manager.live = Some(Live {
			generation: pending.generation,
			channel: pending.channel,
			request,
			user: pending.user,
			peer: pending.peer,
			ring_pending: false,
			cues: CallCues::default(),
			session: Zeroizing::new("synthetic-session".into()),
			negotiation_revision: 2,
			moved: None,
			closed: None,
			negotiation: Some(pending),
			media_ready: false,
			waiting_for_peer: false,
			identity: discord_voice::Identity::generate(),
			audio,
			controls,
			events,
			failure: Arc::new(OnceLock::new()),
			speakers,
			latency,
			task,
			devices: Devices::default(),
			device_deadline: None,
			endpoint: None,
			camera_frames,
			camera_negotiated: false,
			camera_clock: Instant::now(),
			remote_video: Arc::new(std::sync::Mutex::new(RemotePictures::default())),
			remote_video_visible: Arc::new(std::sync::atomic::AtomicBool::new(true)),
			remote_video_popout: Arc::new(std::sync::atomic::AtomicBool::new(false)),
			remote_video_has_frames: Arc::new(std::sync::atomic::AtomicBool::new(false)),
			ui_focused: Arc::new(std::sync::atomic::AtomicBool::new(true)),
			status_popout: Arc::new(std::sync::atomic::AtomicBool::new(false)),
			had_audio: false,
			server: (
				Secret::new("synthetic-token".into()).unwrap(),
				"synthetic.discord.media".into(),
			),
			stream_audio,
		});
		let failure = |revision| {
			Event::Voice(voice::Event::SessionConfirmationFailed {
				channel: Id(22),
				request,
				revision,
				message: "Call confirmation was not sent; the voice queue is full",
			})
		};
		assert!(manager.observe(&state, &mut failure(1)).is_none());
		assert!(manager.pending.is_none() && manager.live.is_some());
		assert!(!transport.is_finished());
		assert!(!manager.live.as_ref().unwrap().audio.is_stopped());
		let error = manager.observe(&state, &mut failure(2)).unwrap();
		assert!(matches!(
			manager.fail(&mut state, error),
			Some(Command::Voice(voice::Command::AbandonSession {
				channel: Id(22), request: attempt
			})) if attempt == request
		));
		assert!(manager.pending.is_none() && manager.live.is_none());
		runtime.block_on(async {
			tokio::time::timeout(Duration::from_secs(2), finished)
				.await
				.unwrap()
				.unwrap();
		});
		manager
			.retiring
			.take()
			.unwrap()
			.recv_timeout(Duration::from_secs(2))
			.unwrap();
		assert!(!gate.ready.load(std::sync::atomic::Ordering::Acquire));
		assert!(device_events.try_recv().is_err());
		assert_eq!(state.auth, auth);
		assert!(state.gateway_connected);
		assert_eq!(state.voice.active.as_ref().unwrap().phase, Phase::Failed);
	}

	#[test]
	fn takeover_join_reconciles_both_credential_orders_and_rejects_stale_transport_readiness() {
		for server_first in [false, true] {
			let mut state = test_support::demo_state();
			state.demo = false;
			state.start_call(Id(22), true).unwrap();
			let request = state.voice.active.as_ref().unwrap().request;
			let mut manager = Voice::default();
			manager.begin(&state, true).unwrap();
			let started = manager.pending.as_ref().unwrap().started;
			let session = |id: &str, revision| {
				Event::Voice(voice::Event::State {
					request: Some(request),
					guild: None,
					member: None,
					server_muted: false,
					server_deafened: false,
					channel: Some(Id(22)),
					user: Id(1),
					session: Some(Secret::new(id.into()).unwrap()),
					negotiation_revision: Some(revision),
					muted: false,
					deafened: false,
					video: false,
					streaming: false,
				})
			};
			let server = || {
				Event::Voice(voice::Event::Server {
					channel: Id(22),
					request,
					token: Some(Secret::new("synthetic-token".into()).unwrap()),
					endpoint: Some("synthetic.discord.media".into()),
					negotiation_revision: Some(1),
				})
			};
			if server_first {
				assert!(manager.observe(&state, &mut server()).is_none());
			}
			assert!(
				manager
					.observe(&state, &mut session("existing-client", 1))
					.is_none()
			);
			if !server_first {
				assert!(manager.observe(&state, &mut server()).is_none());
			}
			// An attempted but unconfirmed old candidate failed; duplicates must not retry it.
			manager.pending.as_mut().unwrap().failed_candidate = true;
			assert!(
				manager
					.observe(&state, &mut session("existing-client", 1))
					.is_none()
			);
			assert!(manager.pending.as_ref().unwrap().failed_candidate);
			assert!(manager.observe(&state, &mut server()).is_none());
			assert!(manager.pending.as_ref().unwrap().failed_candidate);
			assert!(manager.pending.as_ref().unwrap().changed(
				match &session("local-candidate", 2) {
					Event::Voice(event) => event,
					_ => unreachable!(),
				}
			));
			assert!(
				manager
					.observe(&state, &mut session("local-candidate", 2))
					.is_none()
			);
			let pending = manager.pending.as_ref().unwrap();
			assert!(!pending.failed_candidate);
			assert_eq!(pending.started, started); // Candidate replacement does not extend the 30s attempt.
			assert_eq!(
				pending.session.as_ref().unwrap().expose(),
				"local-candidate"
			);
			assert!(pending.confirm_transport(1).is_none());
			assert!(
				matches!(pending.confirm_transport(2), Some(Command::Voice(voice::Command::ConfirmSession { channel:Id(22), request: r, revision:2 })) if r == request)
			);
			for (channel, attempt, candidate, expected) in [
				(Id(22), request, 1, false),
				(Id(22), request + 1, 2, false),
				(Id(23), request, 2, false),
				(Id(22), request, 2, true),
			] {
				let confirmed = pending.accepts_confirmation(channel, attempt, candidate);
				assert_eq!(confirmed, expected);
				assert_eq!(negotiated_media(confirmed, true), expected);
				assert!(!negotiated_media(confirmed, false));
				for phase in [Phase::Waiting, Phase::Connected] {
					assert_eq!(
						negotiated_phase(confirmed, phase),
						if expected { phase } else { Phase::Securing }
					);
				}
			}
			// Confirmation belongs to a running transport, never a merely pending candidate.
			assert!(
				manager
					.observe(
						&state,
						&mut Event::Voice(voice::Event::SessionConfirmed {
							channel: Id(22),
							request,
							revision: 1
						})
					)
					.is_none()
			);
			assert!(manager.pending.is_some() && manager.live.is_none());
			// With closing devices, complete replacement credentials must not open another worker.
			let (closing, receive) = mpsc::channel();
			manager.retiring = Some(receive);
			let runtime = Runtime::new().unwrap();
			let mut view = ui::MessagingUi::default();
			let ctx = egui::Context::default();
			assert!(
				manager
					.poll(&runtime, &mut state, &mut view, &ctx)
					.is_none()
			);
			assert!(
				manager.pending.is_some() && manager.live.is_none() && manager.retiring.is_some()
			);
			manager.pending.as_mut().unwrap().started = Instant::now() - Duration::from_secs(31);
			assert!(
				manager
					.pending
					.as_ref()
					.unwrap()
					.confirm_transport(2)
					.is_none()
			);
			assert!(
				matches!(manager.poll(&runtime, &mut state, &mut view, &ctx), Some(Command::Voice(voice::Command::AbandonSession { channel:Id(22), request:r })) if r == request)
			);
			assert!(manager.pending.is_none() && manager.live.is_none());
			drop(closing);
			manager.stop();
		}
	}
	#[test]
	fn unconfirmed_startup_failure_abandons_locally_and_established_failure_keeps_hangup() {
		let mut state = test_support::demo_state();
		state.demo = false;
		state.start_call(Id(22), false).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		let mut manager = Voice::default();
		manager.begin(&state, false).unwrap();
		assert!(
			matches!(manager.give_up_rejoin(&mut state, "Synthetic startup failure", false), Some(Command::Voice(voice::Command::AbandonSession { channel:Id(22), request:r })) if r == request)
		);
		assert!(manager.pending.is_none() && manager.live.is_none());
		assert!(
			matches!(end_negotiation(Id(22), request, true), voice::Command::Leave { channel:Id(22), request:r } if r == request)
		);
	}
	#[test]
	fn negotiation_requires_matching_request_owner_and_session_without_opening_devices() {
		let mut state = test_support::demo_state();
		state.demo = false;
		state.start_call(Id(22), true).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		let mut manager = Voice::default();
		manager.begin(&state, true).unwrap();
		let mut stale = Event::Voice(voice::Event::Server {
			channel: Id(22),
			request: request + 1,
			token: Some(Secret::new("synthetic-token".into()).unwrap()),
			endpoint: Some("synthetic.discord.media".into()),
			negotiation_revision: Some(1),
		});
		assert!(manager.observe(&state, &mut stale).is_none());
		assert!(manager.pending.as_ref().unwrap().server.is_none());
		let mut server = Event::Voice(voice::Event::Server {
			channel: Id(22),
			request,
			token: Some(Secret::new("synthetic-token".into()).unwrap()),
			endpoint: Some("synthetic.discord.media".into()),
			negotiation_revision: Some(1),
		});
		assert!(manager.observe(&state, &mut server).is_none());
		assert!(manager.pending.as_ref().unwrap().server.is_some());
		let session = |user, id: &str| {
			Event::Voice(voice::Event::State {
				request: Some(request),
				guild: None,
				member: None,
				server_muted: false,
				server_deafened: false,
				channel: Some(Id(22)),
				user: Id(user),
				session: Some(Secret::new(id.into()).unwrap()),
				negotiation_revision: Some(if id == "changed-session" { 2 } else { 1 }),
				muted: false,
				deafened: false,
				video: false,
				streaming: false,
			})
		};
		assert!(
			manager
				.observe(&state, &mut session(2, "other-session"))
				.is_none()
		);
		assert!(manager.pending.as_ref().unwrap().session.is_none());
		assert!(
			manager
				.observe(&state, &mut session(1, "synthetic-session"))
				.is_none()
		);
		assert!(
			manager
				.observe(&state, &mut session(1, "changed-session"))
				.is_none()
		);
		assert_eq!(
			manager
				.pending
				.as_ref()
				.unwrap()
				.session
				.as_ref()
				.unwrap()
				.expose(),
			"changed-session"
		);
		assert_eq!(
			manager.pending.as_ref().unwrap().negotiation_revision,
			Some(2)
		);
		assert!(manager.live.is_none());
		manager.stop();
		assert!(manager.pending.is_none());
	}

	/// A joined call whose devices stay closed and whose transport never runs.
	fn joined_live(runtime: &Runtime, state: &State, request: u64) -> Live {
		let (capture, _captured) = mpsc::sync_channel(8);
		let (_playback, playback) = mpsc::sync_channel(8);
		let audio = Audio::start(Devices::default(), capture, playback, |_| {}).unwrap();
		let task = runtime.spawn(std::future::pending::<()>());
		let (controls, _control_events) = watch::channel(Controls::default());
		let (_speaking, speakers) = watch::channel([0; 64]);
		let (_latency, latency) = watch::channel(ui::VoiceLatency::default());
		let (camera_frames, _camera_frames) = mpsc::sync_channel(1);
		let (stream_audio, _stream_audio) = mpsc::sync_channel(8);
		Live {
			generation: state.generation,
			channel: Id(25),
			request,
			user: Id(1),
			peer: None,
			ring_pending: false,
			cues: CallCues {
				joined: true,
				..Default::default()
			},
			session: Zeroizing::new("live-session".into()),
			endpoint: Some("old.discord.media".into()),
			negotiation_revision: 1,
			moved: None,
			closed: None,
			negotiation: None,
			media_ready: true,
			waiting_for_peer: false,
			identity: discord_voice::Identity::generate(),
			audio,
			controls,
			events: Arc::new(std::sync::Mutex::new(NoticeState::default())),
			failure: Arc::new(OnceLock::new()),
			speakers,
			latency,
			task,
			devices: Devices::default(),
			device_deadline: None,
			camera_frames,
			camera_negotiated: false,
			camera_clock: Instant::now(),
			remote_video: Arc::new(std::sync::Mutex::new(RemotePictures::default())),
			remote_video_visible: Arc::new(std::sync::atomic::AtomicBool::new(true)),
			remote_video_popout: Arc::new(std::sync::atomic::AtomicBool::new(false)),
			remote_video_has_frames: Arc::new(std::sync::atomic::AtomicBool::new(false)),
			ui_focused: Arc::new(std::sync::atomic::AtomicBool::new(true)),
			status_popout: Arc::new(std::sync::atomic::AtomicBool::new(false)),
			had_audio: true,
			server: (
				Secret::new("old-token".into()).unwrap(),
				"old.discord.media".into(),
			),
			stream_audio,
		}
	}

	#[test]
	fn a_vpn_switch_reconnects_the_call_without_join_or_leave_cues() {
		let runtime = Runtime::new().unwrap();
		let mut state = test_support::demo_state();
		state.demo = false;
		state.gateway_connected = true;
		state.start_call(Id(25), false).unwrap();
		let request = state.voice.active.as_ref().unwrap().request;
		let connected = voice::Event::Progress {
			channel: Id(25),
			request,
			phase: Phase::Connected,
		};
		state.apply_voice(connected);
		let mut manager = Voice::default();
		let mut ui = ui::MessagingUi::default();
		let ctx = egui::Context::default();
		manager.live = Some(joined_live(&runtime, &state, request));

		// The network changes, the call comes back, then the main gateway loses its session
		// and the call has to come back once more.
		for reason in [
			"The network changed; reconnecting the call",
			DROPPED_IN_OUTAGE,
		] {
			assert!(manager.fail_or_rejoin(&mut state, reason).is_none());
			assert!(manager.live.is_none() && manager.rejoin.is_some());
			assert!(!manager.leave_cue, "a reconnection is not a departure");
			let mut live = joined_live(&runtime, &state, request);
			live.cues = manager.new_cues(state.generation, Id(25), false);
			assert_eq!(live.cues.poll(true, true, Id(1), &[]), None);
			assert!(live.cues.joined);
			manager.live = Some(live);
			state.apply_voice(voice::Event::Progress {
				channel: Id(25),
				request,
				phase: Phase::Connected,
			});
			assert!(manager.poll_rejoin(&mut state, &mut ui, &ctx).is_none());
		}

		// The leave a rejoin sends for itself is silent; hanging up meanwhile is not.
		manager.fail_or_rejoin(&mut state, DROPPED_IN_OUTAGE);
		manager.hang_up(&state);
		assert!(!manager.leave_cue && manager.rejoin.is_some());
		state.leave_call();
		manager.hang_up(&state);
		assert!(manager.leave_cue && manager.rejoin.is_none());
		// The next call the user starts is announced again.
		assert_eq!(
			manager
				.new_cues(state.generation, Id(25), false)
				.poll(true, true, Id(1), &[]),
			Some(Sound::UserJoin)
		);
	}

	#[test]
	fn mid_call_server_migration_hot_replaces_transport_without_leaving_channel() {
		let runtime = Runtime::new().unwrap();
		let mut state = test_support::demo_state();
		state.demo = false;
		state.gateway_connected = true;
		state.start_call(Id(25), false).unwrap();
		state.voice.active.as_mut().unwrap().phase = Phase::Connected;
		let request = state.voice.active.as_ref().unwrap().request;

		let mut manager = Voice::default();
		manager.live = Some(joined_live(&runtime, &state, request));

		// Duplicate server event on the current revision is ignored without interrupting media.
		let mut duplicate = Event::Voice(voice::Event::Server {
			channel: Id(25),
			request,
			token: Some(Secret::new("old-token".into()).unwrap()),
			endpoint: Some("old.discord.media".into()),
			negotiation_revision: Some(1),
		});
		assert!(manager.observe(&state, &mut duplicate).is_none());
		assert!(manager.live.is_some() && manager.pending.is_none());

		// A new voice server mid-call hot-migrates using the retained session without failing.
		let mut migrated = Event::Voice(voice::Event::Server {
			channel: Id(25),
			request,
			token: Some(Secret::new("new-token".into()).unwrap()),
			endpoint: Some("new.discord.media".into()),
			negotiation_revision: Some(2),
		});
		assert!(manager.observe(&state, &mut migrated).is_none());
		assert!(manager.live.is_none());
		let pending = manager.pending.as_ref().expect("hot migration pending");
		assert_eq!(pending.session.as_ref().unwrap().expose(), "live-session");
		assert_eq!(pending.negotiation_revision, Some(2));
		assert_eq!(
			pending.server.as_ref().map(|(_, ep)| ep.as_str()),
			Some("new.discord.media")
		);
		assert!(pending.had_audio);
		assert!(pending.preserve_joined);
		assert_eq!(state.voice.active.as_ref().unwrap().phase, Phase::Connected);
		manager.stop();
	}

	#[test]
	fn rejoin_jitter_partial_join_gateway_drop_and_watched_stream_restore() {
		// Jitter bounds stay strictly within ±25% of each base backoff delay.
		for base in REJOIN_DELAYS {
			let lo = jitter_delay_with_sample(base, 0);
			let hi = jitter_delay_with_sample(base, u16::MAX);
			assert_eq!(lo, Duration::from_millis(base.as_millis() as u64 * 3 / 4));
			assert_eq!(hi, Duration::from_millis(base.as_millis() as u64 * 5 / 4));
		}

		// Gateway drop after Discord started answering a rejoin resets departure so retry leaves first.
		let runtime = tokio::runtime::Builder::new_current_thread()
			.enable_all()
			.build()
			.unwrap();
		let mut state = test_support::voice_demo_state();
		state.demo = false;
		state.gateway_connected = true;
		let call = state.voice.active.as_mut().unwrap();
		call.phase = Phase::Connected;
		let channel = call.channel;
		let request = call.request;
		assert!(state.watch_stream(Id(3)).is_some());
		state.reconnect_call(request, 1, "Synthetic transport drop");

		let mut manager = Voice::default();
		manager.rejoin = Some(Rejoin {
			generation: state.generation,
			channel,
			attempt: 1,
			at: Some(Instant::now()),
			recovered: None,
			camera: false,
			watching: vec![Id(3)],
			had_audio: true,
			departed: true,
			departure_confirmed: true,
			retained: None,
			redials: 0,
			share: None,
			access_deadline: None,
		});
		let mut ui = ui::MessagingUi::default();
		let ctx = egui::Context::default();
		assert!(matches!(
			manager.poll_rejoin(&mut state, &mut ui, &ctx),
			Some(Command::Voice(voice::Command::Join { .. }))
		));
		manager.begin(&state, false).unwrap();
		assert!(manager.pending.as_ref().unwrap().had_audio);
		// Simulate partial Discord answer before gateway drops.
		manager.pending.as_mut().unwrap().session =
			Some(Secret::new("partial-session".into()).unwrap());
		state.gateway_connected = false;
		assert!(manager.poll(&runtime, &mut state, &mut ui, &ctx).is_none());
		let rejoin = manager.rejoin.as_ref().unwrap();
		assert!(!rejoin.departed && !rejoin.departure_confirmed);

		// When gateway returns, retry must send Leave before issuing a new Join.
		state.gateway_connected = true;
		assert!(matches!(
			manager.poll(&runtime, &mut state, &mut ui, &ctx),
			Some(Command::Voice(voice::Command::Leave { .. }))
		));
		// Gateway drop while awaiting Departed resets `departed` so Leave is resent on reconnect.
		state.gateway_connected = false;
		assert!(manager.poll_rejoin(&mut state, &mut ui, &ctx).is_none());
		assert!(!manager.rejoin.as_ref().unwrap().departed);

		// Once the rejoined call connects, previously watched active streamers are restored.
		state.gateway_connected = true;
		let active = state.voice.active.as_mut().unwrap();
		active.reconnecting = None;
		active.phase = Phase::Connected;
		active.watching.clear();
		assert!(manager.poll_rejoin(&mut state, &mut ui, &ctx).is_none());
		assert_eq!(state.voice.active.as_ref().unwrap().watching, vec![Id(3)]);
	}
}
