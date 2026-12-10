//! Device I/O starts only for an explicit call or a user-started local microphone preview.
//! CPAL callbacks use preallocated lock-free rings; codecs and channels stay off them.
use crate::Frame;
use crate::diagnostics::{Metrics, Scope, Stage};
mod echo;
use model::voice_settings::{NoiseSuppression, Processing, VoiceProcessing, VoiceTelemetry};
#[cfg(target_os = "macos")]
mod permission_macos;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{
	Arc,
	atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering},
	mpsc,
};
use std::time::{Duration, Instant};

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Devices {
	pub input: Option<String>,
	pub output: Option<String>,
}
pub struct DeviceList {
	pub inputs: Vec<(String, String)>,
	pub outputs: Vec<(String, String)>,
}
pub fn devices() -> Result<DeviceList, &'static str> {
	let host = cpal::default_host();
	let mut list = DeviceList {
		inputs: vec![],
		outputs: vec![],
	};
	for device in host
		.devices()
		.map_err(|_| "Audio devices are unavailable")?
		.take(64)
	{
		let Ok(id) = device.id() else {
			continue;
		};
		let id = id.to_string();
		if id.len() > 512 {
			continue;
		}
		let name: String = device.to_string().chars().take(128).collect();
		if device.supports_input() && list.inputs.len() < 32 {
			list.inputs.push((id.clone(), name.clone()));
		}
		if device.supports_output() && list.outputs.len() < 32 {
			list.outputs.push((id, name));
		}
	}
	Ok(list)
}
pub struct Gate {
	pub ready: AtomicBool,
	pub muted: AtomicBool,
	pub deafened: AtomicBool,
	stopped: AtomicBool,
	failed_revision: AtomicU64,
	input_failed_revision: AtomicU64,
	/// A failed microphone is being retried; the warning stays up until the retry succeeds.
	input_retrying: AtomicBool,
	/// A live call has no usable device; it keeps retrying instead of ending.
	devices_missing: AtomicBool,
	/// Whether this call ever opened audio, so the startup deadline stops applying to it.
	opened: AtomicBool,
	input_callbacks: AtomicU64,
	output_callbacks: AtomicU64,
	revision: AtomicU64,
	acknowledged_revision: AtomicU64,
	/// Bumped when the microphone gate changes; only capture drops partial PCM.
	capture_generation: AtomicU64,
	/// Bumped when the speaker gate changes; only playback drops queued audio.
	playback_generation: AtomicU64,
	input_enabled: AtomicBool,
	input_gain: AtomicU16,
	output_gain: AtomicU16,
	echo_reset: AtomicBool,
	preview_input_level: AtomicU16,
	preview_level: AtomicU16,
	preview_reduction_tenths: AtomicU16,
	preview_noise_floor: AtomicU16,
	preview_speech_active: AtomicBool,
	preview_calibrated: AtomicBool,
	processing_ready: AtomicBool,
	diagnostics: bool,
	output_gaps: [AtomicU64; 2],
}
impl Default for Gate {
	fn default() -> Self {
		Self {
			ready: AtomicBool::new(false),
			muted: AtomicBool::new(false),
			deafened: AtomicBool::new(false),
			stopped: AtomicBool::new(false),
			failed_revision: AtomicU64::new(0),
			input_failed_revision: AtomicU64::new(0),
			input_retrying: AtomicBool::new(false),
			devices_missing: AtomicBool::new(false),
			opened: AtomicBool::new(false),
			input_callbacks: AtomicU64::new(0),
			output_callbacks: AtomicU64::new(0),
			revision: AtomicU64::new(1),
			acknowledged_revision: AtomicU64::new(0),
			capture_generation: AtomicU64::new(0),
			playback_generation: AtomicU64::new(0),
			input_enabled: AtomicBool::new(true),
			input_gain: AtomicU16::new(100),
			output_gain: AtomicU16::new(100),
			echo_reset: AtomicBool::new(false),
			preview_input_level: AtomicU16::new(0),
			preview_level: AtomicU16::new(0),
			preview_reduction_tenths: AtomicU16::new(0),
			preview_noise_floor: AtomicU16::new(40),
			preview_speech_active: AtomicBool::new(false),
			preview_calibrated: AtomicBool::new(false),
			processing_ready: AtomicBool::new(true),
			diagnostics: crate::diagnostics::enabled(),
			output_gaps: std::array::from_fn(|_| AtomicU64::new(0)),
		}
	}
}
impl Gate {
	fn is_ready(&self) -> bool {
		let revision = self.revision.load(Ordering::Acquire);
		self.ready.load(Ordering::Acquire)
			&& !self.stopped.load(Ordering::Acquire)
			&& self.failed_revision.load(Ordering::Acquire) != revision
			&& self.acknowledged_revision.load(Ordering::Acquire) == revision
	}
	fn acknowledge(&self, revision: u64) -> bool {
		if self.revision.load(Ordering::Acquire) != revision
			|| !self.ready.load(Ordering::Acquire)
			|| self.stopped.load(Ordering::Acquire)
		{
			return false;
		}
		self.acknowledged_revision
			.store(revision, Ordering::Release);
		self.is_ready()
	}
	fn reopen_input<T>(
		&self,
		revision: u64,
		open: impl FnOnce() -> Result<T, &'static str>,
	) -> Result<T, &'static str> {
		// Clear the previous failure before callbacks from the replacement can run.
		let retrying = self.input_failed_revision.load(Ordering::Acquire) == revision;
		self.input_retrying.store(retrying, Ordering::Release);
		self.input_failed_revision.store(0, Ordering::Release);
		let result = open().inspect_err(|_| {
			self.input_failed_revision
				.fetch_max(revision, Ordering::AcqRel);
		});
		self.input_retrying.store(false, Ordering::Release);
		result
	}
	fn capture(&self) -> bool {
		self.is_ready()
			&& self.processing_ready.load(Ordering::Acquire)
			&& self.input_enabled.load(Ordering::Acquire)
			&& self.input_failed_revision.load(Ordering::Acquire)
				!= self.revision.load(Ordering::Acquire)
			&& !self.muted.load(Ordering::Acquire)
			&& !self.stopped.load(Ordering::Acquire)
	}
	fn playback(&self) -> bool {
		self.is_ready()
			&& !self.deafened.load(Ordering::Acquire)
			&& !self.stopped.load(Ordering::Acquire)
	}
}
pub struct Audio {
	pub gate: Arc<Gate>,
	settings: tokio::sync::watch::Sender<Devices>,
	processing: tokio::sync::watch::Sender<Processing>,
	thread: std::thread::Thread,
	done: Option<mpsc::Receiver<()>>,
}
impl Audio {
	pub fn start(
		settings: Devices,
		capture: mpsc::SyncSender<Frame>,
		playback: mpsc::Receiver<crate::PlaybackFrame>,
		emit: impl Fn(Result<(), &'static str>) + Send + 'static,
	) -> Result<Self, &'static str> {
		Self::start_inner(settings, capture, playback, emit, false)
	}
	/// Local loopback only: never creates a transport or retains a recording.
	pub fn preview(
		settings: Devices,
		emit: impl Fn(Result<(), &'static str>) + Send + 'static,
	) -> Result<Self, &'static str> {
		let (capture, _) = mpsc::sync_channel(1);
		let (_, playback) = mpsc::sync_channel(1);
		Self::start_inner(settings, capture, playback, emit, true)
	}
	pub fn preview_level_db(&self) -> f32 {
		if !self.gate.capture() {
			return -100.0;
		}
		f32::from(self.gate.preview_level.load(Ordering::Relaxed)) - 100.0
	}
	pub fn preview_telemetry(&self) -> VoiceTelemetry {
		if !self.gate.capture() {
			return VoiceTelemetry::default();
		}
		VoiceTelemetry {
			input_db: f32::from(self.gate.preview_input_level.load(Ordering::Relaxed)) - 100.0,
			output_db: f32::from(self.gate.preview_level.load(Ordering::Relaxed)) - 100.0,
			reduction_db: f32::from(self.gate.preview_reduction_tenths.load(Ordering::Relaxed))
				/ 10.0,
			noise_floor_db: f32::from(self.gate.preview_noise_floor.load(Ordering::Relaxed))
				- 100.0,
			speech_active: self.gate.preview_speech_active.load(Ordering::Relaxed),
			calibrated: self.gate.preview_calibrated.load(Ordering::Relaxed),
		}
	}
	fn start_inner(
		settings: Devices,
		capture: mpsc::SyncSender<Frame>,
		playback: mpsc::Receiver<crate::PlaybackFrame>,
		emit: impl Fn(Result<(), &'static str>) + Send + 'static,
		preview: bool,
	) -> Result<Self, &'static str> {
		let gate = Arc::new(Gate::default());
		let worker_gate = gate.clone();
		let (settings, mut selected) = tokio::sync::watch::channel(settings);
		let (processing, mut selected_processing) =
			tokio::sync::watch::channel(VoiceProcessing::from_legacy(false).effective());
		let (finished, done) = mpsc::sync_channel(1);
		let thread = std::thread::Builder::new()
			.name("voice-audio".into())
			.spawn(move || {
				let mut metrics = Metrics::new(Scope::Audio);
				let mut streams: Option<(u64, Streams)> = None;
				let mut echo = echo::Echo::new();
				let mut opened_at: Option<Instant> = None;
				let mut last_selection: Option<Devices> = None;
				let mut opened_once = false;
				// Unplugged headphones or a changed system default reopen devices instead of
				// ending the call; only a persistent failure is reported.
				let mut recovery_attempts = 0u8;
				let mut next_default_check = Instant::now();
				let mut next_input_retry = Instant::now() + Duration::from_secs(2);
				'audio: while !worker_gate.stopped.load(Ordering::Acquire) {
					let revision = worker_gate.revision.load(Ordering::Acquire);
					let current = selected.borrow_and_update().clone();
					if last_selection.as_ref() != Some(&current) {
						last_selection = Some(current.clone());
						recovery_attempts = 0;
					}
					if streams.is_some()
						&& opened_at.is_some_and(|at| at.elapsed() >= Duration::from_secs(5))
					{
						recovery_attempts = 0;
					}
					if streams
						.as_ref()
						.is_some_and(|(opened, _)| *opened != revision)
					{
						streams = None;
					}
					if let Some((_, active)) = &streams
						&& Instant::now() >= next_default_check
					{
						next_default_check = Instant::now() + Duration::from_secs(1);
						if active.default_changed(&current) {
							worker_gate.revision.fetch_add(1, Ordering::AcqRel);
							streams = None;
							continue;
						}
					}
					if !worker_gate.ready.load(Ordering::Acquire) {
						// An established stream can stay open across a brief MLS rekey.
						// The callback gate silences it, and the generation flushes old PCM.
						for _ in 0..8 {
							if playback.try_recv().is_err() {
								break;
							}
						}
						if let Some((_, active)) = &mut streams {
							for _ in 0..RING_FRAMES {
								let _ = active.input.pop();
								let _ = active.reference.pop();
							}
						}
						metrics.poll(false, 0, false, 0);
						std::thread::park_timeout(Duration::from_millis(10));
						continue;
					}
					if worker_gate.failed_revision.load(Ordering::Acquire) == revision
						&& worker_gate.revision.load(Ordering::Acquire) == revision
					{
						// A live call keeps its place in the channel: the device is reopened as soon
						// as the system offers it again, exactly as in the official client.
						recovery_attempts += 1;
						worker_gate.revision.fetch_add(1, Ordering::AcqRel);
						streams = None;
						if recovery_attempts >= MAX_RECOVERY_ATTEMPTS {
							worker_gate.devices_missing.store(true, Ordering::Release);
							recovery_attempts = 0;
							emit(Ok(())); // Wake the interface for the unavailable-audio state.
							std::thread::park_timeout(RECOVERY_PATIENCE);
						} else {
							std::thread::park_timeout(RECOVERY_DELAY);
						}
						continue;
					}
					if streams.is_none() {
						match Streams::open_with_fallback(
							&current,
							worker_gate.clone(),
							revision,
							recovery_attempts > 0,
						) {
							Ok(value) => {
								if !worker_gate.acknowledge(revision) {
									continue;
								}
								streams = Some((revision, value));
								worker_gate.echo_reset.store(true, Ordering::Release);
								worker_gate.devices_missing.store(false, Ordering::Release);
								worker_gate.opened.store(true, Ordering::Release);
								opened_at = Some(Instant::now());
								opened_once = true;
								emit(Ok(()));
							}
							Err(error) => {
								if worker_gate.revision.load(Ordering::Acquire) != revision
									|| !worker_gate.ready.load(Ordering::Acquire)
								{
									continue;
								}
								// A call that never opened audio reports the failure. A live call
								// waits for the device instead of losing the channel.
								if opened_once {
									worker_gate.devices_missing.store(true, Ordering::Release);
									recovery_attempts = 0;
									emit(Ok(()));
									std::thread::park_timeout(RECOVERY_PATIENCE);
									continue;
								}
								if recovery_attempts < MAX_RECOVERY_ATTEMPTS {
									recovery_attempts += 1;
									std::thread::park_timeout(RECOVERY_DELAY);
									continue;
								}
								emit(Err(error));
								break;
							}
						}
					}
					let Some((_, active)) = &mut streams else {
						continue;
					};
					let out_callbacks = worker_gate.output_callbacks.load(Ordering::Acquire);
					if out_callbacks != active.output_callbacks {
						active.output_callbacks = out_callbacks;
						active.output_activity = Instant::now();
					}
					if active.output_activity.elapsed() >= Duration::from_secs(5) {
						// Speaker stream silently stalled (e.g. WASAPI/USB/Bluetooth hiccup):
						// trigger standard device recovery to reopen audio cleanly.
						worker_gate
							.failed_revision
							.fetch_max(revision, Ordering::AcqRel);
						continue;
					}
					let callbacks = worker_gate.input_callbacks.load(Ordering::Acquire);
					if callbacks != active.input_callbacks {
						active.input_callbacks = callbacks;
						active.input_activity = Instant::now();
					}
					if active._input.is_some()
						&& active.input_activity.elapsed() >= Duration::from_secs(5)
					{
						worker_gate
							.input_failed_revision
							.fetch_max(revision, Ordering::AcqRel);
					}
					if worker_gate.input_failed_revision.load(Ordering::Acquire) == revision
						&& active._input.is_some()
					{
						active._input = None;
						active.input_id = None;
						next_input_retry = Instant::now() + Duration::from_secs(2);
						worker_gate.echo_reset.store(true, Ordering::Release);
						emit(Ok(())); // Wake the UI for the recoverable microphone warning.
					}
					if active._input.is_none()
						&& worker_gate.input_enabled.load(Ordering::Acquire)
						&& worker_gate.ready.load(Ordering::Acquire)
						&& Instant::now() >= next_input_retry
					{
						next_input_retry = Instant::now() + Duration::from_secs(2);
						if active.try_reopen_input(&current, &worker_gate, revision) {
							emit(Ok(()));
						}
					}
					let mut drops = 0;
					// Drop retired Presentation Arcs on the worker thread instead of in the RT audio callback.
					while active.recycle.pop().is_ok() {}
					// Feed speaker playback BEFORE heavy microphone DSP (AEC + DeepFilterNet3)
					// so denoiser CPU spikes never starve outgoing speaker audio.
					for _ in 0..RING_FRAMES {
						let Ok(frame) = playback.try_recv() else {
							break;
						};
						if worker_gate.playback() {
							drops += u64::from(active.output.push(frame).is_err());
						}
					}
					let reset = worker_gate.echo_reset.swap(false, Ordering::AcqRel);
					let mut noise_frames = 0;
					if reset {
						echo.reset();
						active.input_gate = crate::activity::InputGate::default();
						for _ in 0..RING_FRAMES {
							let _ = active.input.pop();
							let _ = active.reference.pop();
						}
						// Clear any overrun flagged during the reset/drain so the very next
						// speech frame is not immediately discarded or trapped in a reset loop.
						worker_gate.echo_reset.store(false, Ordering::Release);
					}
					let processing = *selected_processing.borrow_and_update();
					if active.processing != processing {
						active.input_gate = crate::activity::InputGate::default();
						active.processing = processing;
					}
					if let Err(error) = echo.configure(processing) {
						emit(Err(error));
						break 'audio;
					}
					// Publish readiness under the same watch lock as configuration changes.
					let latest_processing = selected_processing.borrow();
					let prepared = *latest_processing == processing;
					if !worker_gate
						.processing_ready
						.swap(prepared, Ordering::AcqRel)
						&& prepared
					{
						emit(Ok(()));
					}
					drop(latest_processing);
					let noise = processing.suppression != NoiseSuppression::Off;
					// If speaker crystal drift lets the reference ring build up far ahead of
					// mic capture, drop stale oldest reference frames so AEC3 stays phase-aligned.
					while active.reference.slots() > active.input.slots().saturating_add(4) {
						if active.reference.pop().is_err() {
							break;
						}
					}
					for _ in 0..RING_FRAMES {
						let Ok(frame) = active.reference.pop() else {
							break;
						};
						if worker_gate.capture() {
							let start = metrics.start();
							let result = echo.render(&frame);
							metrics.finish(Stage::EchoRender, start);
							if let Err(error) = result {
								emit(Err(error));
								break 'audio;
							}
						}
					}
					for _ in 0..RING_FRAMES {
						let Ok(mut frame) = active.input.pop() else {
							break;
						};
						if worker_gate.capture() {
							let start = metrics.start();
							let result = echo.capture(&mut frame, start.is_some());
							metrics.finish(Stage::EchoCapture, start);
							noise_frames += u64::from(noise);
							match result {
								Ok(noise_time) => metrics.add(Stage::Noise, noise_time),
								Err(error) => {
									emit(Err(error));
									break 'audio;
								}
							}
							let gain =
								f32::from(worker_gate.input_gain.load(Ordering::Relaxed)) / 100.0;
							for sample in &mut frame {
								*sample = amplify(*sample, gain);
							}
							if worker_gate.capture()
								&& !worker_gate.echo_reset.load(Ordering::Acquire)
							{
								let telemetry = echo.telemetry();
								let out_db = crate::activity::level_db(&frame);
								worker_gate.preview_input_level.store(
									(telemetry.input_db.clamp(-100.0, 0.0) + 100.0) as u16,
									Ordering::Relaxed,
								);
								worker_gate.preview_level.store(
									(out_db.clamp(-100.0, 0.0) + 100.0) as u16,
									Ordering::Relaxed,
								);
								worker_gate.preview_reduction_tenths.store(
									(telemetry.reduction_db.clamp(0.0, 60.0) * 10.0) as u16,
									Ordering::Relaxed,
								);
								worker_gate.preview_noise_floor.store(
									(telemetry.noise_floor_db.clamp(-100.0, 0.0) + 100.0) as u16,
									Ordering::Relaxed,
								);
								worker_gate
									.preview_speech_active
									.store(telemetry.speech_active, Ordering::Relaxed);
								worker_gate
									.preview_calibrated
									.store(telemetry.calibrated, Ordering::Relaxed);
								let audible = active
									.input_gate
									.apply(&mut frame, processing.sensitivity_db);
								if preview {
									drops += u64::from(active.output.push(frame.into()).is_err());
								} else if audible {
									drops += u64::from(capture.try_send(frame).is_err());
								}
							}
						}
					}
					for _ in 0..RING_FRAMES {
						let Ok(frame) = playback.try_recv() else {
							break;
						};
						if worker_gate.playback() {
							drops += u64::from(active.output.push(frame).is_err());
						}
					}
					if worker_gate.diagnostics {
						metrics.device_playback(
							worker_gate
								.output_gaps
								.each_ref()
								.map(|value| value.swap(0, Ordering::Relaxed)),
						);
					}
					metrics.poll(reset, drops, false, noise_frames);
					std::thread::park_timeout(Duration::from_millis(4));
				}
				worker_gate.stopped.store(true, Ordering::Release);
				drop(streams);
				let _ = finished.send(());
			})
			.map_err(|_| "Could not start audio device worker")?;
		Ok(Self {
			gate,
			settings,
			processing,
			thread: thread.thread().clone(),
			done: Some(done),
		})
	}
	/// The worker ended. A failing device alone is not final: the worker reopens it first.
	pub fn is_stopped(&self) -> bool {
		self.gate.stopped.load(Ordering::Acquire)
	}
	/// True while a live call has no usable device and keeps retrying in the background. The call
	/// itself stays up, so the interface can say audio is temporarily unavailable.
	pub fn devices_missing(&self) -> bool {
		self.gate.devices_missing.load(Ordering::Acquire)
	}
	/// Whether audio opened at least once for this call. A call that already had sound keeps its
	/// place while devices come back, so the startup deadline no longer applies to it.
	pub fn opened_once(&self) -> bool {
		self.gate.opened.load(Ordering::Acquire)
	}
	pub fn shutdown(mut self) -> mpsc::Receiver<()> {
		self.done.take().expect("audio owns completion")
	}
	pub fn set_devices(&self, settings: Devices) {
		self.settings.send_if_modified(|current| {
			if *current == settings {
				return false;
			}
			self.gate.revision.fetch_add(1, Ordering::AcqRel);
			*current = settings;
			true
		});
		self.thread.unpark();
	}
	pub fn set_ready(&self, ready: bool) {
		let established = self.gate.is_ready();
		if self.gate.ready.swap(ready, Ordering::AcqRel) && !ready {
			self.gate.capture_generation.fetch_add(1, Ordering::AcqRel);
			self.gate.playback_generation.fetch_add(1, Ordering::AcqRel);
			self.gate.echo_reset.store(true, Ordering::Release);
			if !established {
				// An in-flight open must not acknowledge a later security epoch.
				self.gate.revision.fetch_add(1, Ordering::AcqRel);
			}
		}
		self.thread.unpark();
	}
	/// Permission-driven microphone availability, independent of mute and push-to-talk.
	pub fn set_input_enabled(&self, enabled: bool) {
		if self.gate.input_enabled.swap(enabled, Ordering::AcqRel) != enabled {
			self.gate.revision.fetch_add(1, Ordering::AcqRel);
			self.thread.unpark();
		}
	}
	/// True only after streams for the current device/security revision have opened.
	pub fn is_ready(&self) -> bool {
		self.gate.is_ready() && self.gate.processing_ready.load(Ordering::Acquire)
	}
	pub fn microphone_unavailable(&self) -> bool {
		self.gate.input_enabled.load(Ordering::Acquire)
			&& (self.gate.input_retrying.load(Ordering::Acquire)
				|| self.gate.input_failed_revision.load(Ordering::Acquire)
					== self.gate.revision.load(Ordering::Acquire))
	}
	/// Idempotent: repeated calls with the same state change nothing. Each gate invalidates only
	/// its own direction, so a burst of mute clicks never drops what you hear and the echo
	/// canceller restarts only when the microphone resumes.
	pub fn set_controls(&self, muted: bool, deafened: bool) {
		let muted = muted || deafened;
		if self.gate.muted.swap(muted, Ordering::AcqRel) != muted {
			// A quick mute/unmute may happen between callbacks: invalidate partial PCM too.
			self.gate.capture_generation.fetch_add(1, Ordering::AcqRel);
			if !muted {
				// The canceller hears the far end only while capturing; restart it on resume.
				self.gate.echo_reset.store(true, Ordering::Release);
			}
		}
		if self.gate.deafened.swap(deafened, Ordering::AcqRel) != deafened {
			self.gate.playback_generation.fetch_add(1, Ordering::AcqRel);
		}
	}
	/// Changes are coalesced and applied on the worker, never in device callbacks.
	pub fn set_processing(&self, mut settings: Processing) {
		settings.suppression_level = settings.suppression_level.min(3);
		settings.attenuation_limit_db = settings.attenuation_limit_db.clamp(6, 100);
		settings.sensitivity_db = settings.sensitivity_db.map(|db| db.clamp(-80, 0));
		self.processing.send_if_modified(|current| {
			if *current == settings {
				return false;
			}
			self.gate.processing_ready.store(false, Ordering::Release);
			*current = settings;
			true
		});
		self.thread.unpark();
	}
	/// Adjusts software gain without reopening devices. Defaults to 100%; clamps to 0..=200%.
	pub fn set_gain(&self, input_percent: u16, output_percent: u16) {
		self.gate
			.input_gain
			.store(input_percent.min(200), Ordering::Relaxed);
		self.gate
			.output_gain
			.store(output_percent.min(200), Ordering::Relaxed);
	}
}
impl Drop for Audio {
	fn drop(&mut self) {
		self.gate.stopped.store(true, Ordering::Release);
		self.gate.ready.store(false, Ordering::Release);
		self.thread.unpark();
	}
}

/// Six seconds of reopen attempts before an initial device failure fails the *call attempt*.
/// Once a call is live, a missing device never ends it: a headset can sleep or switch Bluetooth
/// profiles for minutes, and the person stays in the channel exactly as in the official client.
const MAX_RECOVERY_ATTEMPTS: u8 = 24;
const RECOVERY_DELAY: Duration = Duration::from_millis(250);
/// How long a live call waits between attempts while its devices stay away.
const RECOVERY_PATIENCE: Duration = Duration::from_secs(5);
/// Bounded lock-free audio ring capacity (16 × 20 ms = 320 ms, ~61 KiB per ring).
const RING_FRAMES: usize = 16;
/// Maximum enumerated fallback output devices tried when selected and default outputs fail.
const MAX_FALLBACK_OUTPUTS: usize = 8;

/// Standard shared-mode output configs tried when `output_config()` fails (for example,
/// when Windows WASAPI `GetMixFormat()` returns an unmappable `WAVEFORMATEXTENSIBLE` or
/// `I24` / >8-channel mix while `AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM` still accepts standard PCM).
const FALLBACK_OUTPUT_CONFIGS: &[(u32, u16, cpal::SampleFormat)] = &[
	(48_000, 2, cpal::SampleFormat::F32),
	(44_100, 2, cpal::SampleFormat::F32),
	(48_000, 2, cpal::SampleFormat::I16),
	(44_100, 2, cpal::SampleFormat::I16),
	(48_000, 1, cpal::SampleFormat::F32),
	(48_000, 1, cpal::SampleFormat::I16),
];

/// Standard shared-mode input configs tried when `input_config()` fails.
const FALLBACK_INPUT_CONFIGS: &[(u32, u16, cpal::SampleFormat)] = &[
	(48_000, 1, cpal::SampleFormat::F32),
	(48_000, 2, cpal::SampleFormat::F32),
	(44_100, 1, cpal::SampleFormat::F32),
	(48_000, 1, cpal::SampleFormat::I16),
	(48_000, 2, cpal::SampleFormat::I16),
	(44_100, 1, cpal::SampleFormat::I16),
];

type OpenedOutput = (
	cpal::Stream,
	rtrb::Producer<crate::PlaybackFrame>,
	rtrb::Consumer<Frame>,
	rtrb::Consumer<crate::Presentation>,
);

struct Streams {
	// Reuse the connection that owns these streams for polling and microphone retries.
	// A new PulseAudio host opens a server connection and reactor thread.
	host: cpal::Host,
	processing: Processing,
	input_gate: crate::activity::InputGate,
	input_callbacks: u64,
	input_activity: Instant,
	output_callbacks: u64,
	output_activity: Instant,
	_input: Option<cpal::Stream>,
	_output: cpal::Stream,
	input: rtrb::Consumer<Frame>,
	output: rtrb::Producer<crate::PlaybackFrame>,
	reference: rtrb::Consumer<Frame>,
	recycle: rtrb::Consumer<crate::Presentation>,
	/// System default ID observed when opened (or opened device ID), so a changed system
	/// default is followed without flapping when falling back past a broken default device.
	output_id: Option<String>,
	input_id: Option<String>,
}
impl Streams {
	fn open_with_fallback(
		settings: &Devices,
		gate: Arc<Gate>,
		revision: u64,
		prefer_default: bool,
	) -> Result<Self, &'static str> {
		if gate.stopped.load(Ordering::Acquire)
			|| !gate.ready.load(Ordering::Acquire)
			|| gate.revision.load(Ordering::Acquire) != revision
		{
			return Err("Call changed before audio devices could open");
		}
		let host = cpal::default_host();
		let (candidates, default_output_id) =
			output_device_candidates(&host, settings.output.as_deref(), prefer_default);
		if candidates.is_empty() {
			return Err("No default audio device is available");
		}
		let mut last_error = "No default audio device is available";
		for output in candidates {
			if gate.stopped.load(Ordering::Acquire)
				|| !gate.ready.load(Ordering::Acquire)
				|| gate.revision.load(Ordering::Acquire) != revision
			{
				return Err("Call changed before audio devices could open");
			}
			let output_id = if settings.output.is_none() {
				default_output_id
					.clone()
					.or_else(|| output.id().ok().map(|id| id.to_string()))
			} else {
				output.id().ok().map(|id| id.to_string())
			};
			match open_output_on_device(&host, &output, &gate, revision) {
				Ok((output_stream, output_write, reference_read, recycle_read)) => {
					let (input_stream, input_read, input_id) =
						if gate.input_enabled.load(Ordering::Acquire) {
							match open_input_stream(&host, settings, &gate, revision) {
								Ok((stream, read, id)) => (Some(stream), read, id),
								Err(_) => {
									gate.input_failed_revision
										.fetch_max(revision, Ordering::AcqRel);
									(None, rtrb::RingBuffer::new(RING_FRAMES).1, None)
								}
							}
						} else {
							(None, rtrb::RingBuffer::new(RING_FRAMES).1, None)
						};
					if !gate.ready.load(Ordering::Acquire)
						|| gate.stopped.load(Ordering::Acquire)
						|| gate.revision.load(Ordering::Acquire) != revision
					{
						return Err("Call ended before audio devices were ready");
					}
					let now = Instant::now();
					return Ok(Self {
						host,
						input_callbacks: gate.input_callbacks.load(Ordering::Acquire),
						input_activity: now,
						output_callbacks: gate.output_callbacks.load(Ordering::Acquire),
						output_activity: now,
						_input: input_stream,
						_output: output_stream,
						input: input_read,
						output: output_write,
						reference: reference_read,
						recycle: recycle_read,
						processing: VoiceProcessing::from_legacy(false).effective(),
						input_gate: crate::activity::InputGate::default(),
						output_id,
						input_id,
					});
				}
				Err(error) => last_error = error,
			}
		}
		Err(last_error)
	}
	/// True when the call follows the system default and that default now points elsewhere.
	fn default_changed(&self, settings: &Devices) -> bool {
		let id = |device: Option<cpal::Device>| {
			device.and_then(|d| d.id().ok()).map(|id| id.to_string())
		};
		default_device_changed(
			settings.output.as_deref(),
			self.output_id.as_deref(),
			|| id(self.host.default_output_device()),
		) || default_device_changed(settings.input.as_deref(), self.input_id.as_deref(), || {
			id(self.host.default_input_device())
		})
	}
	fn try_reopen_input(&mut self, settings: &Devices, gate: &Arc<Gate>, revision: u64) -> bool {
		match gate.reopen_input(revision, || {
			open_input_stream(&self.host, settings, gate, revision)
		}) {
			Ok((stream, input_read, id)) => {
				self._input = Some(stream);
				self.input = input_read;
				self.input_id = id;
				self.input_callbacks = gate.input_callbacks.load(Ordering::Acquire);
				self.input_activity = Instant::now();
				gate.echo_reset.store(true, Ordering::Release);
				gate.input_failed_revision.load(Ordering::Acquire) != revision
			}
			Err(_) => false,
		}
	}
}
fn config_candidates(
	primary: Result<cpal::SupportedStreamConfig, &'static str>,
	fallbacks: &[(u32, u16, cpal::SampleFormat)],
) -> Vec<(cpal::StreamConfig, cpal::SampleFormat)> {
	let mut out = Vec::with_capacity(1 + fallbacks.len());
	if let Ok(supported) = primary {
		out.push((supported.config(), supported.sample_format()));
	}
	for &(sample_rate, channels, sample_format) in fallbacks {
		let already = out.iter().any(|(cfg, fmt)| {
			cfg.sample_rate == sample_rate && cfg.channels == channels && *fmt == sample_format
		});
		if !already {
			out.push((
				cpal::StreamConfig {
					channels,
					sample_rate,
					buffer_size: cpal::BufferSize::Default,
				},
				sample_format,
			));
		}
	}
	out
}
fn apply_linux_pulse_buffer(_host: &cpal::Host, config: cpal::StreamConfig) -> cpal::StreamConfig {
	#[cfg(target_os = "linux")]
	{
		let mut config = config;
		if _host.id() == cpal::HostId::PulseAudio {
			// Server-default buffers can add latency or exceed our ring, repeatedly
			// desyncing echo cancellation or discarding captured speech.
			config.buffer_size = cpal::BufferSize::Fixed(config.sample_rate / 50);
		}
		config
	}
	#[cfg(not(target_os = "linux"))]
	{
		config
	}
}
fn output_device_candidates(
	host: &cpal::Host,
	selected: Option<&str>,
	prefer_default: bool,
) -> (Vec<cpal::Device>, Option<String>) {
	let mut candidates = Vec::with_capacity(3 + MAX_FALLBACK_OUTPUTS);
	let mut seen_specific: Vec<String> = Vec::with_capacity(2 + MAX_FALLBACK_OUTPUTS);
	let push_specific =
		|id_str: &str, candidates: &mut Vec<cpal::Device>, seen: &mut Vec<String>| {
			if seen.iter().any(|existing| existing == id_str) {
				return;
			}
			if let Ok(parsed) = id_str.parse()
				&& let Some(device) = host.device_by_id(&parsed)
				&& device.supports_output()
			{
				seen.push(id_str.to_owned());
				candidates.push(device);
			}
		};
	let default_device = host.default_output_device();
	let default_id = default_device
		.as_ref()
		.and_then(|device| device.id().ok())
		.map(|id| id.to_string());
	if !prefer_default && let Some(id_str) = selected {
		push_specific(id_str, &mut candidates, &mut seen_specific);
	}
	if let Some(default_device) = default_device {
		candidates.push(default_device);
	}
	// On Windows WASAPI, `default_output_device()` uses `ActivateAudioInterfaceAsync`
	// on `DEVINTERFACE_AUDIO_RENDER`, which can fail on some drivers/virtual endpoints
	// where the concrete `IMMDevice` from `device_by_id()` activates cleanly.
	if let Some(id_str) = default_id.as_deref() {
		push_specific(id_str, &mut candidates, &mut seen_specific);
	}
	if prefer_default && let Some(id_str) = selected {
		push_specific(id_str, &mut candidates, &mut seen_specific);
	}
	if let Ok(devices) = host.output_devices() {
		let mut added = 0;
		for device in devices.take(64) {
			if added >= MAX_FALLBACK_OUTPUTS {
				break;
			}
			let id_str = device.id().ok().map(|id| id.to_string());
			if let Some(id_str) = id_str {
				if seen_specific.iter().any(|existing| existing == &id_str) {
					continue;
				}
				seen_specific.push(id_str);
			}
			candidates.push(device);
			added += 1;
		}
	}
	(candidates, default_id)
}
fn open_output_on_device(
	host: &cpal::Host,
	output: &cpal::Device,
	gate: &Arc<Gate>,
	revision: u64,
) -> Result<OpenedOutput, &'static str> {
	let primary =
		platform::audio::output_config(output, platform::audio::OutputConfigPreference::Voice);
	let mut last_error = primary.as_ref().err().copied().unwrap_or(
		"Could not open speaker device: audio driver failed; check system sound settings",
	);
	for (base_config, sample_format) in config_candidates(primary, FALLBACK_OUTPUT_CONFIGS) {
		if gate.stopped.load(Ordering::Acquire)
			|| !gate.ready.load(Ordering::Acquire)
			|| gate.revision.load(Ordering::Acquire) != revision
		{
			return Err("Call changed before audio devices could open");
		}
		let stream_config = apply_linux_pulse_buffer(host, base_config);
		let (output_write, output_read) = rtrb::RingBuffer::new(RING_FRAMES);
		let (reference_write, reference_read) = rtrb::RingBuffer::new(RING_FRAMES);
		let (recycle_write, recycle_read) = rtrb::RingBuffer::new(RING_FRAMES);
		let render = Playback::new(
			stream_config.sample_rate,
			output_read,
			reference_write,
			recycle_write,
		);
		let stream = match sample_format {
			cpal::SampleFormat::F32 => {
				output_stream::<f32>(output, &stream_config, render, gate.clone(), revision)
			}
			cpal::SampleFormat::I16 => {
				output_stream::<i16>(output, &stream_config, render, gate.clone(), revision)
			}
			cpal::SampleFormat::I32 => {
				output_stream::<i32>(output, &stream_config, render, gate.clone(), revision)
			}
			cpal::SampleFormat::U16 => {
				output_stream::<u16>(output, &stream_config, render, gate.clone(), revision)
			}
			_ => Err("Speaker sample format is not supported"),
		};
		match stream {
			Ok(stream) => match stream.play() {
				Ok(()) => return Ok((stream, output_write, reference_read, recycle_read)),
				Err(_) => last_error = "Could not start speaker playback",
			},
			Err(error) => last_error = error,
		}
	}
	Err(last_error)
}
// A failed lookup is not evidence that a healthy stream's default changed. Device
// callback failures still trigger recovery and replace the host along with the streams.
fn default_device_changed(
	selection: Option<&str>,
	opened: Option<&str>,
	lookup: impl FnOnce() -> Option<String>,
) -> bool {
	selection.is_none()
		&& opened.is_some_and(|opened| lookup().is_some_and(|current| current != opened))
}
fn open_input_stream(
	host: &cpal::Host,
	settings: &Devices,
	gate: &Arc<Gate>,
	revision: u64,
) -> Result<(cpal::Stream, rtrb::Consumer<Frame>, Option<String>), &'static str> {
	#[cfg(target_os = "macos")]
	permission_macos::authorize(gate, revision)?;
	let mut candidates = Vec::with_capacity(2);
	if let Some(id_str) = settings.input.as_deref() {
		let parsed = id_str
			.parse()
			.map_err(|_| "Invalid audio device selection")?;
		let device = host
			.device_by_id(&parsed)
			.filter(DeviceTrait::supports_input)
			.ok_or("Selected microphone is unavailable")?;
		candidates.push(device);
	} else {
		let default_device = host
			.default_input_device()
			.ok_or("No default audio device is available")?;
		let default_id = default_device.id().ok();
		candidates.push(default_device);
		if let Some(id) = default_id
			&& let Some(specific) = host.device_by_id(&id).filter(DeviceTrait::supports_input)
		{
			candidates.push(specific);
		}
	}
	let mut last_error = "Could not open microphone; check device and microphone permission";
	for input in candidates {
		let input_id = input.id().ok().map(|id| id.to_string());
		let primary = input_config(&input);
		if let Err(error) = primary {
			last_error = error;
		}
		for (base_config, sample_format) in config_candidates(primary, FALLBACK_INPUT_CONFIGS) {
			let stream_config = apply_linux_pulse_buffer(host, base_config);
			let (input_write, input_read) = rtrb::RingBuffer::new(RING_FRAMES);
			let capture = Capture::new(stream_config.sample_rate, input_write);
			let stream = match sample_format {
				cpal::SampleFormat::F32 => {
					input_stream::<f32>(&input, &stream_config, capture, gate.clone(), revision)
				}
				cpal::SampleFormat::I16 => {
					input_stream::<i16>(&input, &stream_config, capture, gate.clone(), revision)
				}
				cpal::SampleFormat::I32 => {
					input_stream::<i32>(&input, &stream_config, capture, gate.clone(), revision)
				}
				cpal::SampleFormat::U16 => {
					input_stream::<u16>(&input, &stream_config, capture, gate.clone(), revision)
				}
				_ => Err("Microphone sample format is not supported"),
			};
			match stream {
				Ok(stream) => match stream.play() {
					Ok(()) => return Ok((stream, input_read, input_id)),
					Err(_) => {
						last_error =
							"Could not start microphone; check system microphone permission";
					}
				},
				Err(error) => last_error = error,
			}
		}
	}
	Err(last_error)
}
fn input_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, &'static str> {
	let supported: Vec<_> = device
		.supported_input_configs()
		.map_err(|_| "Microphone formats are unavailable")?
		.take(64)
		.collect();
	if let Some(config) = supported
		.into_iter()
		.filter(|c| c.channels() > 0 && c.channels() <= 8)
		.filter(|c| supported_format(c.sample_format()))
		.filter_map(|c| c.try_with_sample_rate(48_000))
		.min_by_key(|c| c.channels())
	{
		return Ok(config);
	}
	let config = device
		.default_input_config()
		.map_err(|_| "Default audio format is unavailable")?;
	if config.channels() == 0
		|| config.channels() > 8
		|| !(8_000..=192_000).contains(&config.sample_rate())
		|| !supported_format(config.sample_format())
	{
		return Err("Audio device format is unsupported; choose another device");
	}
	Ok(config)
}
fn supported_format(format: cpal::SampleFormat) -> bool {
	matches!(
		format,
		cpal::SampleFormat::F32
			| cpal::SampleFormat::I16
			| cpal::SampleFormat::I32
			| cpal::SampleFormat::U16
	)
}
fn is_fatal_error(error: &cpal::Error) -> bool {
	!matches!(
		error.kind(),
		cpal::ErrorKind::Xrun | cpal::ErrorKind::RealtimeDenied | cpal::ErrorKind::DeviceChanged
	)
}
fn input_stream<T>(
	device: &cpal::Device,
	config: &cpal::StreamConfig,
	mut capture: Capture,
	gate: Arc<Gate>,
	revision: u64,
) -> Result<cpal::Stream, &'static str>
where
	T: cpal::SizedSample,
	f32: cpal::FromSample<T>,
{
	let channels = usize::from(config.channels);
	let failure = gate.clone();
	device
		.build_input_stream(
			*config,
			move |data: &[T], _| {
				if !data.is_empty() {
					gate.input_callbacks.fetch_add(1, Ordering::Release);
				}
				capture.process(data, channels, &gate);
			},
			move |error| {
				if is_fatal_error(&error) {
					failure
						.input_failed_revision
						.fetch_max(revision, Ordering::AcqRel);
				}
			},
			None,
		)
		.map_err(|_| "Could not open microphone; check device and microphone permission")
}
fn output_stream<T>(
	device: &cpal::Device,
	config: &cpal::StreamConfig,
	mut output: Playback,
	gate: Arc<Gate>,
	revision: u64,
) -> Result<cpal::Stream, &'static str>
where
	T: cpal::SizedSample + cpal::FromSample<f32>,
{
	let channels = usize::from(config.channels);
	let failure = gate.clone();
	device
		.build_output_stream(
			*config,
			move |data: &mut [T], info| {
				if !data.is_empty() {
					gate.output_callbacks.fetch_add(1, Ordering::Release);
				}
				let timestamp = info.timestamp();
				let latency = timestamp
					.playback
					.duration_since(timestamp.callback)
					.min(Duration::from_secs(1));
				output.render_at(data, channels, &gate, Instant::now() + latency);
			},
			move |error| {
				if is_fatal_error(&error) {
					failure
						.failed_revision
						.fetch_max(revision, Ordering::AcqRel);
				}
			},
			None,
		)
		.map_err(|error| match error.kind() {
			cpal::ErrorKind::DeviceBusy => {
				"Could not open speaker device: device is busy; close other audio apps and retry"
			}
			cpal::ErrorKind::DeviceNotAvailable | cpal::ErrorKind::StreamInvalidated => {
				"Could not open speaker device: device disconnected or changed; select another output"
			}
			cpal::ErrorKind::UnsupportedConfig => {
				"Could not open speaker device: audio format is unsupported; check system sound settings"
			}
			cpal::ErrorKind::PermissionDenied => {
				"Could not open speaker device: system denied audio access"
			}
			_ => "Could not open speaker device: audio driver failed; check system sound settings",
		})
}
fn amplify(sample: f32, gain: f32) -> f32 {
	if sample.is_finite() {
		(sample * gain).clamp(-1.0, 1.0)
	} else {
		0.0
	}
}
// ponytail: linear conversion is a fallback for devices lacking 48 kHz; use a band-limited resampler if aliasing is measured to matter.
struct Capture {
	media_generation: u64,
	previous: Option<f32>,
	phase: f64,
	step: f64,
	frame: Frame,
	index: usize,
	output: rtrb::Producer<Frame>,
	overrun: bool,
	overrun_streak: u8,
}
impl Capture {
	fn process<T: cpal::SizedSample>(&mut self, data: &[T], channels: usize, gate: &Gate)
	where
		f32: cpal::FromSample<T>,
	{
		let generation = gate.capture_generation.load(Ordering::Acquire);
		if generation != self.media_generation {
			self.media_generation = generation;
			self.reset();
		}
		if !gate.capture() {
			self.reset();
			return;
		}
		for frame in data.chunks_exact(channels) {
			let sample = frame.iter().map(|v| v.to_sample::<f32>()).sum::<f32>() / channels as f32;
			// Keep microphone gain after AEC to avoid clipping the echo before cancellation.
			self.sample(amplify(sample, 1.0));
		}
		self.note_overrun(gate);
	}
	fn note_overrun(&mut self, gate: &Gate) {
		if std::mem::take(&mut self.overrun) {
			self.overrun_streak = self.overrun_streak.saturating_add(1);
			// Require sustained overruns (>= 3 callbacks) so a single OS scheduling blip
			// never wipes active speech and MashKrisp calibration.
			if self.overrun_streak >= 3 {
				self.overrun_streak = 0;
				gate.echo_reset.store(true, Ordering::Release);
			}
		} else {
			self.overrun_streak = 0;
		}
	}
	fn new(rate: u32, output: rtrb::Producer<Frame>) -> Self {
		Self {
			media_generation: 0,
			previous: None,
			phase: 0.0,
			step: f64::from(rate) / 48_000.0,
			frame: [0.0; 960],
			index: 0,
			output,
			overrun: false,
			overrun_streak: 0,
		}
	}
	fn reset(&mut self) {
		self.previous = None;
		self.phase = 0.0;
		self.index = 0;
		self.frame.fill(0.0);
		self.overrun = false;
		self.overrun_streak = 0;
	}
	fn sample(&mut self, sample: f32) {
		if let Some(previous) = self.previous {
			while self.phase < 1.0 {
				self.frame[self.index] = previous + (sample - previous) * self.phase as f32;
				self.index += 1;
				if self.index == 960 {
					self.overrun |= self.output.push(self.frame).is_err();
					self.index = 0;
				}
				self.phase += self.step;
			}
			self.phase -= 1.0;
		}
		self.previous = Some(sample);
	}
}
struct Playback {
	media_generation: u64,
	gaps: [u64; 2],
	input: rtrb::Consumer<crate::PlaybackFrame>,
	reference: Capture,
	recycle: rtrb::Producer<crate::Presentation>,
	frame: Frame,
	index: usize,
	previous: f32,
	next: f32,
	phase: f64,
	step: f64,
	rate: u32,
}
impl Playback {
	#[cfg(test)]
	fn render<T: cpal::SizedSample + cpal::FromSample<f32>>(
		&mut self,
		data: &mut [T],
		channels: usize,
		gate: &Gate,
	) {
		self.render_at(data, channels, gate, Instant::now());
	}
	fn render_at<T: cpal::SizedSample + cpal::FromSample<f32>>(
		&mut self,
		data: &mut [T],
		channels: usize,
		gate: &Gate,
		at: Instant,
	) {
		let generation = gate.playback_generation.load(Ordering::Acquire);
		if generation != self.media_generation {
			self.media_generation = generation;
			self.reset();
		}
		if !gate.playback() {
			self.reset();
			self.reference.reset();
			data.fill(T::from_sample(0.0));
		} else {
			let gain = f32::from(gate.output_gain.load(Ordering::Relaxed)) / 100.0;
			let capture_active = gate.capture();
			if !capture_active {
				self.reference.reset();
			}
			for (n, frame) in data.chunks_mut(channels).enumerate() {
				let sample = amplify(self.sample_at(Some((at, n))), gain);
				frame.fill(T::from_sample(sample));
				// Reference actual output, including gain, underrun silence and resampling,
				// only while capture is active so muted/deafened states never overrun the ring.
				if capture_active {
					self.reference.sample(sample);
				}
			}
			if capture_active {
				self.reference.note_overrun(gate);
			}
		}
		if gate.diagnostics {
			for (counter, value) in gate.output_gaps.iter().zip(std::mem::take(&mut self.gaps)) {
				if value != 0 {
					counter.fetch_add(value, Ordering::Relaxed);
				}
			}
		}
	}
	fn new(
		rate: u32,
		input: rtrb::Consumer<crate::PlaybackFrame>,
		reference: rtrb::Producer<Frame>,
		recycle: rtrb::Producer<crate::Presentation>,
	) -> Self {
		Self {
			media_generation: 0,
			gaps: [0; 2],
			input,
			reference: Capture::new(rate, reference),
			recycle,
			frame: [0.0; 960],
			index: 960,
			previous: 0.0,
			next: 0.0,
			phase: 1.0,
			step: 48_000.0 / f64::from(rate),
			rate,
		}
	}
	fn recycle_presentation(&mut self, presentation: Option<crate::Presentation>) {
		if let Some(tag) = presentation {
			// Best effort: moves Arc<Clock> drop off the RT audio callback onto the worker.
			let _ = self.recycle.push(tag);
		}
	}
	fn reset(&mut self) {
		for _ in 0..RING_FRAMES {
			let Ok(frame) = self.input.pop() else {
				break;
			};
			self.recycle_presentation(frame.presentation);
		}
		self.reference.reset();
		self.frame.fill(0.0);
		self.index = 960;
		self.previous = 0.0;
		self.next = 0.0;
		self.phase = 1.0;
	}
	fn pull(&mut self, at: Option<Instant>) -> f32 {
		if self.index == 960 {
			self.frame = [0.0; 960];
			// Trim one excess frame if clock drift accumulates > 200 ms in the 16-slot ring,
			// preventing permanent latency buildup and buffer-full stuttering over long calls.
			if self.input.slots() > 10
				&& let Ok(trimmed) = self.input.pop()
			{
				self.recycle_presentation(trimmed.presentation);
			}
			for _ in 0..RING_FRAMES {
				let Ok(frame) = self.input.pop() else {
					self.gaps[0] += 1;
					break;
				};
				if !frame.mixed
					&& frame
						.presentation
						.as_ref()
						.is_some_and(|tag| !tag.is_current())
				{
					self.recycle_presentation(frame.presentation);
					self.gaps[1] += 1;
					continue;
				}
				if let Some(tag) = frame.presentation {
					if let Some(at) = at {
						tag.played(at);
					}
					self.recycle_presentation(Some(tag));
				}
				self.frame = frame.samples;
				break;
			}
			self.index = 0;
		}
		let value = self.frame[self.index];
		self.index += 1;
		if value.is_finite() {
			value.clamp(-1.0, 1.0)
		} else {
			0.0
		}
	}
	#[cfg(test)]
	fn sample(&mut self) -> f32 {
		self.sample_at(None)
	}
	fn sample_at(&mut self, at: Option<(Instant, usize)>) -> f32 {
		while self.phase >= 1.0 {
			self.previous = self.next;
			let pull_at = if self.index == 960 {
				at.map(|(base, n)| base + Duration::from_secs_f64(n as f64 / f64::from(self.rate)))
			} else {
				None
			};
			self.next = self.pull(pull_at);
			self.phase -= 1.0;
		}
		let value = self.previous + (self.next - self.previous) * self.phase as f32;
		self.phase += self.step;
		value
	}
}
/// Offline processing exercise: no audio host, native streams or Discord transport.
#[cfg(debug_assertions)]
pub fn debug_processing_check() {
	use model::voice_settings::InputProfile;
	let mut settings = VoiceProcessing::default();
	settings.custom.sensitivity_db = Some(-63);
	settings.profile = InputProfile::Studio;
	assert_eq!(settings.effective(), Processing::studio());
	settings.profile = InputProfile::Custom;
	assert_eq!(settings.effective().sensitivity_db, Some(-63));
	assert!(
		!Processing {
			sensitivity_db: Some(-1000),
			..Processing::default()
		}
		.is_valid()
	);
	for legacy in [false, true] {
		let migrated = VoiceProcessing::from_legacy(legacy).effective();
		assert_eq!(migrated.suppression == NoiseSuppression::RnNoise, legacy);
		assert!(
			migrated.echo_cancellation
				&& !migrated.automatic_gain
				&& migrated.sensitivity_db.is_none()
		);
	}
	let mut gate = crate::activity::InputGate::default();
	let mut quiet = [0.0001; 960];
	assert!(!gate.apply(&mut quiet, Some(-55)) && quiet == [0.0; 960]);
	let mut speech = [0.1; 960];
	assert!(gate.apply(&mut speech, Some(-55)));
	assert!(speech[0] < speech[959]);
	for _ in 0..11 {
		gate.apply(&mut [0.0; 960], Some(-55));
	}
	assert!(!gate.apply(&mut [0.0; 960], Some(-55)));
	let mut quiet = [0.0001; 960];
	assert!(gate.apply(&mut quiet, None) && quiet == [0.0001; 960]);
	let mut dsp = echo::Echo::new();
	dsp.configure(Processing::studio()).unwrap();
	let original = std::array::from_fn(|i| (i as f32 * 0.04).sin() * 0.2);
	let mut frame = original;
	dsp.capture(&mut frame, false).unwrap();
	assert_eq!(frame, original, "Studio must bypass DSP");
	for suppression in [
		NoiseSuppression::RnNoise,
		NoiseSuppression::DeepFilter,
		NoiseSuppression::WebRtc,
	] {
		dsp.configure(Processing {
			suppression,
			..Processing::default()
		})
		.unwrap();
		for _ in 0..40 {
			let mut frame = original;
			dsp.render(&[0.0; 960]).unwrap();
			dsp.capture(&mut frame, false).unwrap();
			assert!(frame.iter().all(|s| s.is_finite() && s.abs() <= 1.0));
		}
		dsp.reset();
		let mut first = original;
		dsp.capture(&mut first, false).unwrap();
		dsp.reset();
		let mut second = original;
		dsp.capture(&mut second, false).unwrap();
		assert_eq!(first, second, "Reset must discard processor history");
	}
	dsp.configure(Processing::studio()).unwrap();
	let mut frame = original;
	dsp.capture(&mut frame, false).unwrap();
	assert_eq!(
		frame, original,
		"Live switch back to Studio must bypass DSP"
	);
	println!(
		"Offline voice processing passed: profiles, legacy mapping, sensitivity/release, Studio bypass, RNNoise/WebRTC inference and history reset. No devices opened."
	);
}

#[cfg(test)]
mod tests {
	use super::*;
	fn audio_without_devices() -> Audio {
		let (settings, _) = tokio::sync::watch::channel(Devices::default());
		let (processing, _) =
			tokio::sync::watch::channel(VoiceProcessing::from_legacy(false).effective());
		Audio {
			gate: Arc::new(Gate::default()),
			settings,
			processing,
			thread: std::thread::current(),
			done: None,
		}
	}

	#[test]
	fn rapid_mute_toggles_never_flush_playback_and_end_in_the_latest_state() {
		let audio = audio_without_devices();
		let gate = &audio.gate;
		let generations = || {
			(
				gate.capture_generation.load(Ordering::Acquire),
				gate.playback_generation.load(Ordering::Acquire),
			)
		};
		for _ in 0..10 {
			audio.set_controls(true, false);
			audio.set_controls(false, false);
		}
		assert_eq!(generations(), (20, 0));
		assert!(!gate.muted.load(Ordering::Acquire) && !gate.deafened.load(Ordering::Acquire));
		// Repeating the current state is a no-op.
		gate.echo_reset.store(false, Ordering::Release);
		audio.set_controls(false, false);
		assert_eq!(generations(), (20, 0));
		assert!(!gate.echo_reset.load(Ordering::Acquire));
		// Muting never restarts the canceller; only resuming the microphone does.
		audio.set_controls(true, false);
		assert!(!gate.echo_reset.load(Ordering::Acquire));
		// Deafening implies muted; a deafen burst from muted leaves capture untouched.
		for _ in 0..3 {
			audio.set_controls(true, true);
			audio.set_controls(true, false);
		}
		assert_eq!(generations(), (21, 6));
		audio.set_controls(false, true);
		assert!(gate.muted.load(Ordering::Acquire) && gate.deafened.load(Ordering::Acquire));
		audio.set_controls(false, false);
		assert!(!gate.muted.load(Ordering::Acquire) && gate.echo_reset.load(Ordering::Acquire));
	}

	#[test]
	fn default_device_polling_preserves_ready_streams_until_a_confirmed_change() {
		let audio = audio_without_devices();
		audio.set_ready(true);
		let revision = audio.gate.revision.load(Ordering::Acquire);
		assert!(audio.gate.acknowledge(revision));
		let mut opened = "pulse:headphones".to_owned();
		let mut reopens = 0;
		// Ten minutes of one-second polls, including transient lookup failures,
		// must leave an established call ready. Then follow one real change once.
		for poll in 0..602 {
			let observed = match poll {
				600.. => Some("pulse:speakers"),
				_ if poll % 3 == 0 => None,
				_ => Some("pulse:headphones"),
			};
			if default_device_changed(None, Some(&opened), || observed.map(str::to_owned)) {
				reopens += 1;
				let next = audio.gate.revision.fetch_add(1, Ordering::AcqRel) + 1;
				assert!(!audio.is_ready());
				opened = observed.unwrap().to_owned();
				assert!(audio.gate.acknowledge(next));
			}
			assert!(audio.is_ready());
			assert_eq!(reopens, usize::from(poll >= 600));
		}
		assert_eq!(audio.gate.revision.load(Ordering::Acquire), revision + 1);
	}

	#[test]
	fn explicit_or_unopened_devices_do_not_query_system_defaults() {
		assert!(!default_device_changed(
			Some("selected"),
			Some("opened"),
			|| { panic!("Explicit device selection must not query the default") }
		));
		assert!(!default_device_changed(None, None, || {
			panic!("Disabled or unavailable input has no active default to follow")
		}));
	}

	#[test]
	fn device_readiness_rejects_stale_open_and_fast_security_transitions() {
		let audio = audio_without_devices();
		audio.set_ready(true);
		let first = audio.gate.revision.load(Ordering::Acquire);
		assert!(!audio.is_ready());
		assert!(audio.gate.acknowledge(first));
		assert!(audio.is_ready() && audio.gate.capture() && audio.gate.playback());
		audio.set_ready(false);
		assert!(!audio.is_ready() && !audio.gate.capture() && !audio.gate.playback());
		audio.set_ready(true); // Worker has not observed the intervening pause.
		let second = audio.gate.revision.load(Ordering::Acquire);
		assert_eq!(first, second); // Established devices survive a security pause.
		assert!(audio.is_ready());
		assert_eq!(audio.gate.capture_generation.load(Ordering::Acquire), 1);
		assert_eq!(audio.gate.playback_generation.load(Ordering::Acquire), 1);
		// A pause while devices are still opening must invalidate their late result.
		audio.gate.acknowledged_revision.store(0, Ordering::Release);
		audio.set_ready(false);
		audio.set_ready(true);
		let pending = audio.gate.revision.load(Ordering::Acquire);
		assert_ne!(second, pending);
		assert!(!audio.gate.acknowledge(second));
		assert!(audio.gate.acknowledge(pending));
		audio.set_ready(true);
		assert_eq!(audio.gate.revision.load(Ordering::Acquire), pending);
		audio.set_devices(Devices::default());
		assert_eq!(audio.gate.revision.load(Ordering::Acquire), pending);
		audio.set_devices(Devices {
			input: Some("synthetic-device".into()),
			output: None,
		});
		let third = audio.gate.revision.load(Ordering::Acquire);
		assert_ne!(pending, third);
		assert!(!audio.is_ready() && !audio.gate.capture());
		assert!(!audio.gate.acknowledge(pending));
		audio.gate.failed_revision.store(pending, Ordering::Release);
		assert!(!audio.is_stopped()); // A retired device cannot fail the new configuration.
		assert!(audio.gate.acknowledge(third));
		assert!(audio.is_ready());
		audio.gate.failed_revision.store(third, Ordering::Release);
		// A failing device pauses media for the reopen; only the worker ending is final.
		assert!(!audio.is_stopped());
		assert!(!audio.is_ready());
	}

	#[test]
	fn listen_only_keeps_playback_without_input_and_mute_does_not_reopen_devices() {
		let audio = audio_without_devices();
		audio.set_input_enabled(false);
		audio.set_ready(true);
		let revision = audio.gate.revision.load(Ordering::Acquire);
		assert!(audio.gate.acknowledge(revision));
		assert!(audio.is_ready() && audio.gate.playback());
		assert!(!audio.gate.capture());
		let (send, mut received) = rtrb::RingBuffer::new(8);
		let mut capture = Capture::new(48_000, send);
		capture.process(&[0.25_f32; 961], 1, &audio.gate);
		assert!(received.pop().is_err());
		audio.set_controls(true, false);
		audio.set_controls(false, false);
		audio.set_input_enabled(false);
		assert_eq!(audio.gate.revision.load(Ordering::Acquire), revision);
		assert!(!audio.gate.capture() && audio.gate.playback());
		audio.set_input_enabled(true);
		let next = audio.gate.revision.load(Ordering::Acquire);
		assert_ne!(next, revision);
		assert!(!audio.is_ready() && !audio.gate.capture());
		assert!(audio.gate.acknowledge(next));
		assert!(audio.gate.capture() && audio.gate.playback());
	}

	#[test]
	fn callback_gain_defaults_clamps_and_sanitizes_without_devices() {
		let audio = audio_without_devices();
		assert_eq!(audio.gate.input_gain.load(Ordering::Relaxed), 100);
		assert_eq!(audio.gate.output_gain.load(Ordering::Relaxed), 100);
		audio.set_ready(true);
		assert!(
			audio
				.gate
				.acknowledge(audio.gate.revision.load(Ordering::Acquire))
		);
		for (percent, expected) in [(0, 0.0), (100, 0.75), (200, 1.0), (u16::MAX, 1.0)] {
			audio.set_gain(percent, percent);
			for sample in [0.75_f32, -0.75] {
				let expected = expected * sample.signum();
				let (send, mut receive) = rtrb::RingBuffer::new(8);
				let mut capture = Capture::new(48_000, send);
				capture.process(&[sample; 961], 1, &audio.gate);
				assert!(receive.pop().unwrap().iter().all(|s| *s == sample));
				assert_eq!(
					amplify(sample, f32::from(percent.min(200)) / 100.0),
					expected
				);
				let (mut send, receive) = rtrb::RingBuffer::new(8);
				send.push([sample; 960].into()).unwrap();
				let mut playback = Playback::new(
					48_000,
					receive,
					rtrb::RingBuffer::new(8).0,
					rtrb::RingBuffer::new(8).0,
				);
				let mut rendered = [0.0_f32; 1920];
				playback.render(&mut rendered, 2, &audio.gate);
				assert_eq!(&rendered[..2], &[0.0, 0.0]);
				assert!(rendered[2..].iter().all(|s| *s == expected));
			}
		}
		for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
			let (send, mut receive) = rtrb::RingBuffer::new(8);
			let mut capture = Capture::new(48_000, send);
			capture.process(&[invalid; 961], 1, &audio.gate);
			assert_eq!(receive.pop().unwrap(), [0.0; 960]);
			let (mut send, receive) = rtrb::RingBuffer::new(8);
			send.push([invalid; 960].into()).unwrap();
			let mut playback = Playback::new(
				48_000,
				receive,
				rtrb::RingBuffer::new(8).0,
				rtrb::RingBuffer::new(8).0,
			);
			let mut rendered = [1.0_f32; 960];
			playback.render(&mut rendered, 1, &audio.gate);
			assert_eq!(rendered, [0.0; 960]);
		}
	}

	#[test]
	fn runtime_gain_updates_preserve_gates_and_discard_buffered_audio() {
		let audio = audio_without_devices();
		let (capture_send, mut captured) = rtrb::RingBuffer::new(8);
		let mut capture = Capture::new(48_000, capture_send);
		let (mut playback_send, playback_receive) = rtrb::RingBuffer::new(8);
		let mut playback = Playback::new(
			48_000,
			playback_receive,
			rtrb::RingBuffer::new(8).0,
			rtrb::RingBuffer::new(8).0,
		);
		let mut rendered = [1.0_f32; 2];
		playback_send.push([0.25; 960].into()).unwrap();
		capture.process(&[0.25; 961], 1, &audio.gate);
		playback.render(&mut rendered, 1, &audio.gate);
		assert!(captured.pop().is_err());
		assert_eq!(rendered, [0.0; 2]);
		audio.set_ready(true);
		assert!(
			audio
				.gate
				.acknowledge(audio.gate.revision.load(Ordering::Acquire))
		);
		playback.render(&mut rendered, 1, &audio.gate);
		assert_eq!(rendered, [0.0; 2]);

		// The same callback state observes new controls; no stream needs recreation.
		playback.reset();
		playback_send.push([0.25; 960].into()).unwrap();
		playback.render(&mut rendered, 1, &audio.gate);
		assert_eq!(rendered, [0.0, 0.25]);
		audio.set_gain(200, 0);
		capture.process(&[0.25; 961], 1, &audio.gate);
		assert_eq!(captured.pop().unwrap(), [0.25; 960]);
		playback.render(&mut rendered, 1, &audio.gate);
		assert_eq!(rendered, [0.0; 2]);
		audio.set_gain(0, 200);
		capture.process(&[0.25; 960], 1, &audio.gate);
		let frame = captured.pop().unwrap();
		assert_eq!(frame, [0.25; 960]); // Microphone gain now follows AEC on the worker.
		playback.render(&mut rendered, 1, &audio.gate);
		assert_eq!(rendered, [0.5; 2]);

		audio.set_controls(true, false);
		capture.process(&[0.75; 961], 1, &audio.gate);
		assert!(captured.pop().is_err());
		playback.render(&mut rendered, 1, &audio.gate);
		// Muting the microphone never drops what you are hearing.
		assert_eq!(rendered, [0.5; 2]);
		audio.set_controls(false, true);
		playback_send.push([0.75; 960].into()).unwrap();
		capture.process(&[0.75; 961], 1, &audio.gate);
		playback.render(&mut rendered, 1, &audio.gate);
		assert!(captured.pop().is_err());
		assert_eq!(rendered, [0.0; 2]);
		audio.set_controls(false, false);
		audio.set_gain(100, 100);
		capture.process(&[0.25; 961], 1, &audio.gate);
		assert_eq!(captured.pop().unwrap(), [0.25; 960]);
		playback.render(&mut rendered, 1, &audio.gate);
		assert_eq!(rendered, [0.0; 2]);
		audio.gate.stopped.store(true, Ordering::Release);
		capture.process(&[0.75; 961], 1, &audio.gate);
		playback_send.push([0.75; 960].into()).unwrap();
		playback.render(&mut rendered, 1, &audio.gate);
		assert!(captured.pop().is_err());
		assert_eq!(rendered, [0.0; 2]);
	}

	#[test]
	fn resampling_buffers_and_capture_gate_are_bounded_without_devices() {
		let gate = Gate::default();
		assert!(!gate.capture());
		gate.ready.store(true, Ordering::Release);
		assert!(gate.acknowledge(gate.revision.load(Ordering::Acquire)));
		assert!(gate.capture());
		gate.muted.store(true, Ordering::Release);
		assert!(!gate.capture());
		assert!(gate.playback());
		gate.deafened.store(true, Ordering::Release);
		assert!(!gate.playback());
		for rate in [44_100, 48_000, 96_000] {
			let (send, mut receive) = rtrb::RingBuffer::new(8);
			let mut capture = Capture::new(rate, send);
			let mut count = 0;
			for _ in 0..rate {
				capture.sample(0.25);
				while let Ok(frame) = receive.pop() {
					assert!(frame.iter().all(|s| (*s - 0.25).abs() < 0.0001));
					count += 960;
				}
			}
			assert!((47_040..=48_000).contains(&count));
		}
		let (mut send, receive) = rtrb::RingBuffer::new(8);
		for _ in 0..8 {
			send.push([0.5; 960].into()).unwrap();
		}
		assert!(send.push([0.5; 960].into()).is_err());
		let mut playback = Playback::new(
			44_100,
			receive,
			rtrb::RingBuffer::new(8).0,
			rtrb::RingBuffer::new(8).0,
		);
		for _ in 0..7000 {
			assert!(playback.sample().is_finite());
		}
		playback.reset();
		assert_eq!(playback.sample(), 0.0);
	}

	#[test]
	fn microphone_recovery_preserves_startup_failures() {
		let audio = audio_without_devices();
		audio.set_ready(true);
		let revision = audio.gate.revision.load(Ordering::Acquire);
		assert!(audio.gate.acknowledge(revision));
		let gate = &audio.gate;
		assert!(
			gate.reopen_input::<()>(revision, || Err("unavailable"))
				.is_err()
		);
		assert!(audio.microphone_unavailable());
		assert!(
			gate.reopen_input::<()>(revision, || {
				assert!(
					audio.microphone_unavailable(),
					"A retry keeps the warning up"
				);
				Err("unavailable")
			})
			.is_err()
		);
		assert!(audio.microphone_unavailable());
		// A successful open can still report a fatal error through its callback.
		gate.reopen_input(revision, || {
			gate.input_failed_revision
				.fetch_max(revision, Ordering::AcqRel);
			Ok(())
		})
		.unwrap();
		assert!(audio.microphone_unavailable());
		gate.reopen_input(revision, || Ok(())).unwrap();
		assert!(!audio.microphone_unavailable());

		{
			for non_fatal in [
				cpal::ErrorKind::Xrun,
				cpal::ErrorKind::RealtimeDenied,
				cpal::ErrorKind::DeviceChanged,
			] {
				assert!(!is_fatal_error(&cpal::Error::from(non_fatal)));
			}
			for fatal in [
				cpal::ErrorKind::DeviceNotAvailable,
				cpal::ErrorKind::StreamInvalidated,
				cpal::ErrorKind::PermissionDenied,
				cpal::ErrorKind::DeviceBusy,
			] {
				assert!(is_fatal_error(&cpal::Error::from(fatal)));
			}
		}
	}
	#[test]
	fn stream_retirement_preserves_queued_call_speech_and_rejects_unmixed_pcm() {
		let clock = Arc::new(crate::presentation::Clock::default());
		let now = Instant::now();
		let stream = || crate::PlaybackFrame {
			samples: [0.3; 960],
			presentation: Some(clock.stamp(now)),
			mixed: false,
		};
		let (mut send, receive) = rtrb::RingBuffer::new(8);
		let (recycle_write, mut recycle_read) = rtrb::RingBuffer::new(8);
		let mixed = crate::PlaybackFrame::mix(Some([0.2; 960]), Some(stream())).unwrap();
		let stale = stream();
		send.push(mixed).unwrap();
		clock.reset();
		// An already stale stream must not contaminate a new call frame either.
		let call = crate::PlaybackFrame::mix(Some([0.2; 960]), Some(stale.clone())).unwrap();
		assert!(call.samples.iter().all(|sample| *sample == 0.2));
		assert!(call.presentation.is_none());
		send.push(stale).unwrap();
		send.push(call).unwrap();
		let mut playback =
			Playback::new(48_000, receive, rtrb::RingBuffer::new(8).0, recycle_write);
		for _ in 0..960 {
			assert_eq!(playback.pull(Some(now)), 0.5);
		}
		for _ in 0..960 {
			assert_eq!(playback.pull(Some(now)), 0.2);
		}
		assert_eq!(playback.gaps, [0, 1]);
		// Both retired Presentation tokens were recycled off the callback rather than dropped.
		assert_eq!(recycle_read.slots(), 2);
		while recycle_read.pop().is_ok() {}
		// Invalidated timing metadata cannot move the new stream's output clock.
		assert_eq!(clock.stamp(now).deadline(now), now);
	}
	#[test]
	fn resampled_output_reports_device_time_for_the_matching_stream_frame() {
		let audio = audio_without_devices();
		audio.set_ready(true);
		assert!(
			audio
				.gate
				.acknowledge(audio.gate.revision.load(Ordering::Acquire))
		);
		let clock = Arc::new(crate::presentation::Clock::default());
		let now = Instant::now();
		let (mut send, receive) = rtrb::RingBuffer::new(8);
		send.push(crate::PlaybackFrame {
			mixed: false,
			samples: [0.2; 960],
			presentation: Some(clock.stamp(now)),
		})
		.unwrap();
		let mut playback = Playback::new(
			44_100,
			receive,
			rtrb::RingBuffer::new(8).0,
			rtrb::RingBuffer::new(8).0,
		);
		let mut output = [0.0f32; 1764];
		playback.render_at(&mut output, 2, &audio.gate, now + Duration::from_millis(73));
		assert!(output.iter().any(|sample| *sample > 0.1));
		assert_eq!(
			clock
				.stamp(now + Duration::from_millis(20))
				.deadline(now + Duration::from_millis(74)),
			now + Duration::from_millis(93)
		);
		clock.reset();
		send.push(crate::PlaybackFrame {
			mixed: false,
			samples: [0.8; 960],
			presentation: Some(clock.stamp(now)),
		})
		.unwrap();
		clock.reset();
		playback.render_at(&mut output, 2, &audio.gate, now + Duration::from_millis(93));
		assert!(output[4..].iter().all(|sample| *sample == 0.0));
		assert_eq!(
			clock.stamp(now).deadline(now + Duration::from_millis(94)),
			now
		);
	}
	#[test]
	fn config_candidates_fall_back_when_default_format_is_unavailable() {
		let fallback = config_candidates(
			Err("Default audio format is unavailable"),
			FALLBACK_OUTPUT_CONFIGS,
		);
		assert_eq!(fallback.len(), FALLBACK_OUTPUT_CONFIGS.len());
		assert_eq!(
			(
				fallback[0].0.sample_rate,
				fallback[0].0.channels,
				fallback[0].1
			),
			(48_000, 2, cpal::SampleFormat::F32)
		);
		let primary = cpal::SupportedStreamConfig::new(
			2,
			48_000,
			cpal::SupportedBufferSize::Unknown,
			cpal::SampleFormat::F32,
		);
		let with_primary = config_candidates(Ok(primary), FALLBACK_OUTPUT_CONFIGS);
		assert_eq!(with_primary.len(), FALLBACK_OUTPUT_CONFIGS.len());
		assert_eq!(
			(
				with_primary[0].0.sample_rate,
				with_primary[0].0.channels,
				with_primary[0].1
			),
			(48_000, 2, cpal::SampleFormat::F32)
		);
		let custom_primary = cpal::SupportedStreamConfig::new(
			6,
			96_000,
			cpal::SupportedBufferSize::Unknown,
			cpal::SampleFormat::I32,
		);
		let with_custom = config_candidates(Ok(custom_primary), FALLBACK_OUTPUT_CONFIGS);
		assert_eq!(with_custom.len(), 1 + FALLBACK_OUTPUT_CONFIGS.len());
		assert_eq!(
			(
				with_custom[0].0.sample_rate,
				with_custom[0].0.channels,
				with_custom[0].1
			),
			(96_000, 6, cpal::SampleFormat::I32)
		);
		// Keeping the system default ID observed at open prevents 1s reconnect flaps
		// while still switching as soon as the system default actually moves.
		assert!(!default_device_changed(
			None,
			Some("broken-default"),
			|| { Some("broken-default".into()) }
		));
		assert!(default_device_changed(None, Some("broken-default"), || {
			Some("new-headset".into())
		}));
	}
}
