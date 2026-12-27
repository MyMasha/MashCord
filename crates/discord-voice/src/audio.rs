//! Device I/O starts only for an explicit call or a user-started local microphone preview.
//! CPAL callbacks use preallocated lock-free rings; codecs, resamplers, and channels stay off them.
use crate::Frame;
use crate::diagnostics::{Metrics, Scope, Stage};
mod echo;
use mashcord_noise_suppressor::{FRAME_SAMPLES, MonoResampler};
use model::voice_settings::{NoiseSuppression, Processing, VoiceProcessing, VoiceTelemetry};
#[cfg(target_os = "macos")]
mod permission_macos;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::sync::{
	Arc, Mutex,
	atomic::{AtomicBool, AtomicU8, AtomicU16, AtomicU64, Ordering},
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
	/// Without a manual threshold, follow the measured room noise.
	auto_sensitivity: AtomicBool,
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
	/// Measured output stream latency in milliseconds, published by the playback callback for AEC3.
	output_latency_ms: AtomicU16,
	/// Playback frames dropped by `voice-playback` when the output ring was full.
	playback_drops: AtomicU64,
	/// True while `CapturePipeline` holds a staged 10 ms half-frame waiting for its second half.
	capture_half_pending: AtomicBool,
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
			auto_sensitivity: AtomicBool::new(false),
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
			output_latency_ms: AtomicU16::new(0),
			playback_drops: AtomicU64::new(0),
			capture_half_pending: AtomicBool::new(false),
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
		Self::start_inner(settings, capture, playback, emit, None)
	}
	/// Local loopback only: never creates a transport or retains a recording.
	pub fn preview(
		settings: Devices,
		emit: impl Fn(Result<(), &'static str>) + Send + 'static,
	) -> Result<Self, &'static str> {
		let (capture, _) = mpsc::sync_channel(1);
		let (preview_send, playback) = mpsc::sync_channel(RING_FRAMES);
		Self::start_inner(settings, capture, playback, emit, Some(preview_send))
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
		preview_send: Option<mpsc::SyncSender<crate::PlaybackFrame>>,
	) -> Result<Self, &'static str> {
		let gate = Arc::new(Gate::default());
		let worker_gate = gate.clone();
		let playback_gate = gate.clone();
		let playback_handoff = Arc::new(PlaybackHandoff::new());
		let worker_handoff = playback_handoff.clone();
		let playback_handle = std::thread::Builder::new()
			.name("voice-playback".into())
			.spawn(move || playback_worker(playback_gate, playback, playback_handoff))
			.map_err(|_| "Could not start audio playback worker")?;
		let playback_thread = playback_handle.thread().clone();
		worker_handoff.set_thread(playback_thread.clone());
		let (settings, mut selected) = tokio::sync::watch::channel(settings);
		let (processing, mut selected_processing) =
			tokio::sync::watch::channel(VoiceProcessing::from_legacy(false).effective());
		let (finished, done) = mpsc::sync_channel(1);
		let spawn_result = std::thread::Builder::new()
			.name("voice-audio".into())
			.spawn(move || {
				let _priority = crate::timer::AudioThreadPriority::acquire();
				// Only hold 1 ms OS timer resolution while capture is actively running.
				let mut resolution: Option<crate::timer::Resolution> = None;
				let worker_thread = std::thread::current();
				let hot_swap = Arc::new(HotSwapFlags::default());
				#[cfg(target_os = "windows")]
				let wasapi_watcher = wasapi_notify::Watcher::register(hot_swap.clone(), worker_thread.clone());
				#[cfg(target_os = "windows")]
				let poll_defaults = wasapi_watcher.is_none();
				#[cfg(not(target_os = "windows"))]
				let poll_defaults = true;
				let mut metrics = Metrics::new(Scope::Audio);
				let mut streams: Option<(u64, Streams)> = None;
				let mut echo = echo::Echo::new();
				let mut full_echo_reset = false;
				let df_warm_state = Arc::new(AtomicU8::new(DF_WARM_IDLE));
				let mut opened_at: Option<Instant> = None;
				let mut last_selection = selected.borrow_and_update().clone();
				let mut opened_once = false;
				let mut was_capturing = false;
				// Unplugged headphones or a changed system default reopen devices instead of
				// ending the call; only a persistent failure is reported.
				let mut recovery_attempts = 0u8;
				let mut next_default_check = Instant::now();
				let mut input_backoff = FAST_RECOVERY_MIN;
				let mut next_input_retry = Instant::now() + input_backoff;
				'audio: while !worker_gate.stopped.load(Ordering::Acquire) {
					let revision = worker_gate.revision.load(Ordering::Acquire);
					if selected.has_changed().unwrap_or(false) {
						let next = selected.borrow_and_update();
						if last_selection != *next {
							last_selection.clone_from(&next);
							recovery_attempts = 0;
							input_backoff = FAST_RECOVERY_MIN;
						}
					}
					let current = &last_selection;
					if streams.is_some()
						&& opened_at.is_some_and(|at| at.elapsed() >= Duration::from_secs(5))
					{
						recovery_attempts = 0;
					}
					if streams
						.as_ref()
						.is_some_and(|(opened, _)| *opened != revision)
					{
						worker_handoff.replace(None);
						streams = None;
						resolution = None;
						was_capturing = false;
						worker_gate
							.capture_half_pending
							.store(false, Ordering::Release);
					}
					let render_changed = hot_swap
						.default_render_changed
						.swap(false, Ordering::AcqRel);
					let capture_changed = hot_swap
						.default_capture_changed
						.swap(false, Ordering::AcqRel);
					let state_changed = hot_swap.device_state_changed.swap(false, Ordering::AcqRel);
					if let Some((_, active)) = &mut streams {
						let poll_due = poll_defaults && Instant::now() >= next_default_check;
						if poll_due {
							next_default_check = Instant::now() + Duration::from_secs(1);
						}
						// Direction-isolated output hot-swap (never drops healthy mic if avoidable).
						let want_output_reopen = (render_changed || poll_due)
							&& active.default_output_changed(current)
							|| (state_changed && active.selected_output_reclaimable(current));
						if want_output_reopen {
							if active.reopen_output_only(
								current,
								&worker_gate,
								revision,
								&worker_handoff,
								&worker_thread,
							) {
								emit(Ok(()));
							} else {
								worker_gate.revision.fetch_add(1, Ordering::AcqRel);
								worker_handoff.replace(None);
								streams = None;
								resolution = None;
								was_capturing = false;
								continue;
							}
						}
						// Direction-isolated microphone hot-swap (never interrupts speaker playback).
						let want_input_reopen = (capture_changed || poll_due)
							&& worker_gate.input_enabled.load(Ordering::Acquire)
							&& active.default_input_changed(current);
						if want_input_reopen {
							active._input = None;
							active.input_id = None;
							if active.try_reopen_input(
								current,
								&worker_gate,
								revision,
								&worker_thread,
							) {
								full_echo_reset = true;
								input_backoff = FAST_RECOVERY_MIN;
								emit(Ok(()));
							} else {
								input_backoff = FAST_RECOVERY_MIN;
								next_input_retry = Instant::now() + input_backoff;
								emit(Ok(()));
							}
						} else if state_changed
							&& worker_gate.input_enabled.load(Ordering::Acquire)
							&& (active._input.is_none()
								|| (current.input.is_some()
									&& active.input_id.as_deref() != current.input.as_deref()))
						{
							input_backoff = FAST_RECOVERY_MIN;
							next_input_retry = Instant::now();
						}
					}
					if !worker_gate.ready.load(Ordering::Acquire) {
						resolution = None;
						// An established stream can stay open across a brief MLS rekey.
						// The callback gate silences it, and the generation flushes old PCM.
						if let Some((_, active)) = &mut streams {
							if was_capturing || active.input.slots() > 0 {
								drain_raw_ring(&mut active.input);
								active.capture_pipeline.reset();
								was_capturing = false;
								worker_gate
									.capture_half_pending
									.store(false, Ordering::Release);
							}
							while active.reference.pop().is_ok() {}
						}
						metrics.poll(false, 0, false, 0);
						std::thread::park_timeout(Duration::from_millis(100));
						continue;
					}
					if worker_gate.failed_revision.load(Ordering::Acquire) == revision
						&& worker_gate.revision.load(Ordering::Acquire) == revision
					{
						// A live call keeps its place in the channel: the device is reopened as soon
						// as the system offers it again, exactly as in the official client.
						recovery_attempts += 1;
						worker_gate.revision.fetch_add(1, Ordering::AcqRel);
						worker_handoff.replace(None);
						streams = None;
						resolution = None;
						was_capturing = false;
						if recovery_attempts >= MAX_RECOVERY_ATTEMPTS {
							worker_gate.devices_missing.store(true, Ordering::Release);
							recovery_attempts = 0;
							emit(Ok(())); // Wake the interface for the unavailable-audio state.
							std::thread::park_timeout(RECOVERY_PATIENCE);
						} else {
							std::thread::park_timeout(recovery_backoff(recovery_attempts));
						}
						continue;
					}
					if streams.is_none() {
						match Streams::open_with_fallback(
							current,
							worker_gate.clone(),
							revision,
							recovery_attempts > 0,
							&worker_handoff,
							&worker_thread,
						) {
							Ok(value) => {
								if !worker_gate.acknowledge(revision) {
									worker_handoff.replace(None);
									continue;
								}
								streams = Some((revision, value));
								full_echo_reset = true;
								worker_gate.echo_reset.store(true, Ordering::Release);
								worker_gate.devices_missing.store(false, Ordering::Release);
								worker_gate.opened.store(true, Ordering::Release);
								opened_at = Some(Instant::now());
								opened_once = true;
								input_backoff = FAST_RECOVERY_MIN;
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
									std::thread::park_timeout(recovery_backoff(recovery_attempts));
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
					if active.output_activity.elapsed() >= STALL_TIMEOUT {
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
					if active._input.is_some() && active.input_activity.elapsed() >= STALL_TIMEOUT {
						worker_gate
							.input_failed_revision
							.fetch_max(revision, Ordering::AcqRel);
					}
					if worker_gate.input_failed_revision.load(Ordering::Acquire) == revision
						&& active._input.is_some()
					{
						active._input = None;
						active.input_id = None;
						next_input_retry = Instant::now() + input_backoff;
						input_backoff = (input_backoff * 2).min(Duration::from_secs(2));
						worker_gate.echo_reset.store(true, Ordering::Release);
						emit(Ok(())); // Wake the UI for the recoverable microphone warning.
					}
					if active._input.is_none()
						&& worker_gate.input_enabled.load(Ordering::Acquire)
						&& worker_gate.ready.load(Ordering::Acquire)
						&& Instant::now() >= next_input_retry
					{
						if active.try_reopen_input(current, &worker_gate, revision, &worker_thread)
						{
							full_echo_reset = true;
							input_backoff = FAST_RECOVERY_MIN;
							emit(Ok(()));
						} else {
							next_input_retry = Instant::now() + input_backoff;
							input_backoff = (input_backoff * 2).min(Duration::from_secs(2));
						}
					}
					let mut drops = worker_gate.playback_drops.swap(0, Ordering::Relaxed);
					let reset = worker_gate.echo_reset.swap(false, Ordering::AcqRel);
					let mut noise_frames = 0;
					if reset {
						if std::mem::take(&mut full_echo_reset) {
							echo.reset();
						} else {
							echo.reset_stream_state();
						}
						active.input_gate = crate::activity::InputGate::default();
						active.capture_pipeline.reset();
						worker_gate
							.capture_half_pending
							.store(false, Ordering::Release);
						drain_raw_ring(&mut active.input);
						for _ in 0..RING_FRAMES {
							let _ = active.reference.pop();
						}
						// Clear any overrun flagged during the reset/drain so the very next
						// speech frame is not immediately discarded or trapped in a reset loop.
						worker_gate.echo_reset.store(false, Ordering::Release);
					}
					let processing = *selected_processing.borrow_and_update();
					let mut processing_applied = true;
					if matches!(
						processing.suppression,
						NoiseSuppression::DeepFilter | NoiseSuppression::Studio
					) && !echo.has_deep_filter()
					{
						match df_warm_state.load(Ordering::Acquire) {
							DF_WARM_IDLE => {
								df_warm_state.store(DF_WARM_RUNNING, Ordering::Release);
								let warm_state = df_warm_state.clone();
								let wake = worker_thread.clone();
								if std::thread::Builder::new()
									.name("voice-df-warm".into())
									.spawn(move || {
										let next = match mashcord_noise_suppressor::NoiseSuppressor::warm_deep_filter() {
											Ok(()) => DF_WARM_READY,
											Err(_) => DF_WARM_FAILED,
										};
										warm_state.store(next, Ordering::Release);
										wake.unpark();
									})
									.is_ok()
								{
									processing_applied = false;
								} else {
									df_warm_state.store(DF_WARM_IDLE, Ordering::Release);
								}
							}
							DF_WARM_RUNNING => {
								processing_applied = false;
							}
							DF_WARM_READY | DF_WARM_FAILED => {
								df_warm_state.store(DF_WARM_IDLE, Ordering::Release);
							}
							_ => {}
						}
					}
					if processing_applied {
						if active.processing != processing {
							active.input_gate = crate::activity::InputGate::default();
							active.processing = processing;
						}
						if let Err(error) = echo.configure(processing) {
							emit(Err(error));
							break 'audio;
						}
					}
					// Publish readiness under the same watch lock as configuration changes.
					let latest_processing = selected_processing.borrow();
					let prepared = processing_applied && *latest_processing == processing;
					if !worker_gate
						.processing_ready
						.swap(prepared, Ordering::AcqRel)
						&& prepared
					{
						emit(Ok(()));
					}
					drop(latest_processing);
					echo.set_stream_delay_ms(u32::from(
						worker_gate.output_latency_ms.load(Ordering::Relaxed),
					));
					let neural_noise = echo.has_neural_suppressor();
					let capturing = worker_gate.capture();
					if capturing {
						if resolution.is_none() {
							resolution = Some(crate::timer::Resolution::acquire());
						}
						was_capturing = true;
						// If speaker crystal drift lets the reference ring build up far ahead of
						// mic capture, drop stale oldest reference frames so AEC3 stays phase-aligned.
						let samples_per_20ms = (active.capture_pipeline.rate as usize / 50).max(1);
						let queued_input_frames = active.input.slots() / samples_per_20ms;
						while active.reference.slots() > queued_input_frames.saturating_add(4) {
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
						let mut fatal_dsp_error: Option<&'static str> = None;
						let drain_result = active.capture_pipeline.drain_frames(
							&mut active.input,
							RING_FRAMES,
							|mut frame| {
								if fatal_dsp_error.is_some() || !worker_gate.capture() {
									return;
								}
								let start = metrics.start();
								let result = echo.capture(&mut frame, start.is_some());
								metrics.finish(Stage::EchoCapture, start);
								noise_frames += u64::from(neural_noise);
								match result {
									Ok(noise_time) => {
										if neural_noise {
											metrics.add(Stage::Noise, noise_time);
										}
									}
									Err(error) => {
										fatal_dsp_error = Some(error);
										return;
									}
								}
								let telemetry = echo.telemetry();
								let input_gain_pct = worker_gate.input_gain.load(Ordering::Relaxed);
								let out_db = if input_gain_pct == 100 {
									// `echo.capture` already sanitized samples and computed RMS.
									telemetry.output_db
								} else if input_gain_pct == 0 || telemetry.output_db <= -99.9 {
									frame.fill(0.0);
									-100.0
								} else {
									let gain = f32::from(input_gain_pct) / 100.0;
									for sample in &mut frame {
										*sample = amplify(*sample, gain);
									}
									crate::activity::level_db(&frame)
								};
								if worker_gate.capture()
									&& !worker_gate.echo_reset.load(Ordering::Acquire)
								{
									worker_gate.preview_input_level.store(
										(telemetry.input_db.clamp(-100.0, 0.0) + 100.0) as u16,
										Ordering::Relaxed,
									);
									worker_gate.preview_level.store(
										(out_db.clamp(-100.0, 0.0) + 100.0) as u16,
										Ordering::Relaxed,
									);
									worker_gate.preview_reduction_tenths.store(
										(telemetry.reduction_db.clamp(0.0, 90.0) * 10.0) as u16,
										Ordering::Relaxed,
									);
									worker_gate.preview_noise_floor.store(
										(telemetry.noise_floor_db.clamp(-100.0, 0.0) + 100.0)
											as u16,
										Ordering::Relaxed,
									);
									worker_gate
										.preview_speech_active
										.store(telemetry.speech_active, Ordering::Relaxed);
									worker_gate
										.preview_calibrated
										.store(telemetry.calibrated, Ordering::Relaxed);
									let automatic =
										worker_gate.auto_sensitivity.load(Ordering::Relaxed)
											&& telemetry.calibrated;
									let threshold = processing.sensitivity_db.or_else(|| {
										automatic.then(|| {
											crate::activity::automatic_threshold(
												telemetry.noise_floor_db,
												input_gain_pct,
											)
										})
									});
									let audible = active.input_gate.apply(&mut frame, threshold);
									if let Some(preview_tx) = &preview_send {
										drops +=
											u64::from(preview_tx.try_send(frame.into()).is_err());
									} else if audible {
										drops += u64::from(capture.try_send(frame).is_err());
									}
								}
							},
						);
						worker_gate
							.capture_half_pending
							.store(active.capture_pipeline.has_partial(), Ordering::Release);
						if let Some(error) = fatal_dsp_error.or(drain_result.err()) {
							emit(Err(error));
							break 'audio;
						}
					} else {
						resolution = None;
						if was_capturing {
							was_capturing = false;
							drain_raw_ring(&mut active.input);
							active.capture_pipeline.reset();
							worker_gate
								.capture_half_pending
								.store(false, Ordering::Release);
						} else if active.input.slots() > 0 {
							drain_raw_ring(&mut active.input);
						}
						while active.reference.pop().is_ok() {}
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
					let park_duration = if capturing {
						// Event-driven: `Capture::process` unparks as soon as a frame is ready.
						Duration::from_millis(20)
					} else if active._input.is_none()
						&& worker_gate.input_enabled.load(Ordering::Acquire)
						&& worker_gate.ready.load(Ordering::Acquire)
					{
						next_input_retry
							.saturating_duration_since(Instant::now())
							.clamp(Duration::from_millis(10), Duration::from_millis(250))
					} else {
						Duration::from_millis(250)
					};
					std::thread::park_timeout(park_duration);
				}
				worker_gate.stopped.store(true, Ordering::Release);
				worker_handoff.replace(None);
				drop(preview_send);
				drop(streams);
				playback_handle.thread().unpark();
				let _ = playback_handle.join();
				#[cfg(target_os = "windows")]
				drop(wasapi_watcher);
				let _ = finished.send(());
			});
		let thread = match spawn_result {
			Ok(handle) => handle,
			Err(_) => {
				gate.stopped.store(true, Ordering::Release);
				playback_thread.unpark();
				return Err("Could not start audio device worker");
			}
		};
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
			self.thread.unpark();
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
	/// Gates room noise at a measured level when no manual threshold is set.
	pub fn set_auto_sensitivity(&self, enabled: bool) {
		self.gate.auto_sensitivity.store(enabled, Ordering::Relaxed);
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
const FAST_RECOVERY_MIN: Duration = Duration::from_millis(50);
const RECOVERY_DELAY: Duration = Duration::from_millis(250);
/// How long a live call waits between attempts while its devices stay away.
const RECOVERY_PATIENCE: Duration = Duration::from_secs(5);
/// Silent callback stall watchdog timeout.
const STALL_TIMEOUT: Duration = Duration::from_secs(3);
/// Bounded lock-free audio ring capacity (16 × 20 ms = 320 ms, ~61 KiB per ring).
const RING_FRAMES: usize = 16;
/// Presentation recycle ring capacity (>= 4x `RING_FRAMES`, preventing RT drops).
const RECYCLE_RING_SLOTS: usize = RING_FRAMES * 4;
/// Startup / post-underrun playback prime watermark (2 × 20 ms = 40 ms).
const PLAYBACK_PRIME_FRAMES: usize = 2;
/// Target steady playback fill (2 × 20 ms = 40 ms).
const PLAYBACK_TARGET_FRAMES: usize = 2;
/// Maximum playback backlog before smooth crossfaded trim (6 × 20 ms = 120 ms).
const PLAYBACK_MAX_FRAMES: usize = 6;
/// Click-free fade-in / fade-out / crossfade length (5 ms at 48 kHz = 240 samples).
const FADE_SAMPLES: usize = 240;
/// Maximum enumerated fallback output devices tried when selected and default outputs fail.
const MAX_FALLBACK_OUTPUTS: usize = 8;

const DF_WARM_IDLE: u8 = 0;
const DF_WARM_RUNNING: u8 = 1;
const DF_WARM_READY: u8 = 2;
const DF_WARM_FAILED: u8 = 3;

fn recovery_backoff(attempt: u8) -> Duration {
	match attempt {
		0..=1 => FAST_RECOVERY_MIN,
		2..=3 => Duration::from_millis(100),
		_ => RECOVERY_DELAY,
	}
}

/// Bounded 320 ms native-rate mono sample ring capacity (8–192 kHz, capped < 256 KiB).
fn capture_ring_samples(rate: u32) -> usize {
	let clamped = rate.clamp(8_000, 192_000) as usize;
	((clamped * 320) / 1000).clamp(FRAME_SAMPLES * 16, (192_000 * 320) / 1000)
}

fn drain_raw_ring(ring: &mut rtrb::Consumer<f32>) {
	let mut discard = [0.0_f32; 1024];
	for _ in 0..64 {
		let (read, _) = ring.pop_partial_slice(&mut discard);
		if read.is_empty() {
			break;
		}
	}
}

struct PlaybackSink {
	output: rtrb::Producer<crate::PlaybackFrame>,
	recycle: rtrb::Consumer<crate::Presentation>,
}

/// Lock-free-checked atomic handoff transferring the active output ring from `voice-audio`
/// to the dedicated `voice-playback` thread without blocking or polling sleep loops.
struct PlaybackHandoff {
	dirty: AtomicBool,
	state: Mutex<Option<Option<PlaybackSink>>>,
	thread: Mutex<Option<std::thread::Thread>>,
}

impl PlaybackHandoff {
	fn new() -> Self {
		Self {
			dirty: AtomicBool::new(false),
			state: Mutex::new(None),
			thread: Mutex::new(None),
		}
	}

	fn set_thread(&self, thread: std::thread::Thread) {
		let mut guard = self
			.thread
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		*guard = Some(thread);
	}

	fn replace(&self, next: Option<PlaybackSink>) {
		let mut guard = self
			.state
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		*guard = Some(next);
		self.dirty.store(true, Ordering::Release);
		drop(guard);
		if let Some(thread) = self
			.thread
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner)
			.as_ref()
		{
			thread.unpark();
		}
	}

	fn take_update(&self) -> Option<Option<PlaybackSink>> {
		if !self.dirty.load(Ordering::Acquire) {
			return None;
		}
		let mut guard = self
			.state
			.lock()
			.unwrap_or_else(std::sync::PoisonError::into_inner);
		self.dirty.store(false, Ordering::Release);
		guard.take()
	}
}

/// Dedicated high-priority speaker delivery thread decoupled from microphone DSP and COM calls.
fn playback_worker(
	gate: Arc<Gate>,
	playback: mpsc::Receiver<crate::PlaybackFrame>,
	handoff: Arc<PlaybackHandoff>,
) {
	let _priority = crate::timer::AudioThreadPriority::acquire();
	let mut sink: Option<PlaybackSink> = None;
	let mut channel_open = true;

	while !gate.stopped.load(Ordering::Acquire) {
		if let Some(updated) = handoff.take_update() {
			if let Some(old) = &mut sink {
				while old.recycle.pop().is_ok() {}
			}
			sink = updated;
		}
		if let Some(active) = &mut sink {
			while active.recycle.pop().is_ok() {}
		}

		if channel_open {
			match playback.recv_timeout(Duration::from_millis(250)) {
				Ok(first) => {
					if let Some(updated) = handoff.take_update() {
						if let Some(old) = &mut sink {
							while old.recycle.pop().is_ok() {}
						}
						sink = updated;
					}
					let mut push_frame = |frame: crate::PlaybackFrame| {
						if gate.playback()
							&& let Some(active) = &mut sink
						{
							// Drain retired presentations before pushing so `recycle` never fills.
							while active.recycle.pop().is_ok() {}
							if active.output.push(frame).is_err() {
								gate.playback_drops.fetch_add(1, Ordering::Relaxed);
							}
						}
					};
					push_frame(first);
					for _ in 0..RING_FRAMES {
						let Ok(frame) = playback.try_recv() else {
							break;
						};
						push_frame(frame);
					}
				}
				Err(mpsc::RecvTimeoutError::Timeout) => {}
				Err(mpsc::RecvTimeoutError::Disconnected) => {
					channel_open = false;
				}
			}
		} else {
			std::thread::park_timeout(Duration::from_millis(250));
		}
	}

	if let Some(old) = &mut sink {
		while old.recycle.pop().is_ok() {}
	}
	drop(sink);
	let _ = handoff.take_update();
}

#[derive(Default)]
struct HotSwapFlags {
	default_render_changed: AtomicBool,
	default_capture_changed: AtomicBool,
	device_state_changed: AtomicBool,
}

/// Instant Windows WASAPI endpoint change notifications via `IMMNotificationClient`.
/// Callbacks perform only atomic flag stores + `Thread::unpark()` (zero locks, COM calls, or allocs).
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod wasapi_notify {
	use super::HotSwapFlags;
	use std::sync::{Arc, atomic::Ordering};
	use windows::{
		Win32::{
			Foundation::{PROPERTYKEY, RPC_E_CHANGED_MODE, S_FALSE, S_OK},
			Media::Audio::{
				DEVICE_STATE, EDataFlow, ERole, IMMDeviceEnumerator, IMMNotificationClient,
				IMMNotificationClient_Impl, MMDeviceEnumerator, eAll, eCapture, eCommunications,
				eConsole, eRender,
			},
			System::Com::{
				CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
			},
		},
		core::{PCWSTR, Result, implement},
	};

	// SAFETY: `#[implement(IMMNotificationClient)]` generates the standard COM vtable for
	// `IMMNotificationClient`; all fields are `Send + Sync + 'static`.
	#[implement(IMMNotificationClient)]
	struct Client {
		flags: Arc<HotSwapFlags>,
		wake: std::thread::Thread,
	}

	impl IMMNotificationClient_Impl for Client_Impl {
		fn OnDeviceStateChanged(
			&self,
			_device_id: &PCWSTR,
			_new_state: DEVICE_STATE,
		) -> Result<()> {
			self.flags
				.device_state_changed
				.store(true, Ordering::Release);
			self.wake.unpark();
			Ok(())
		}

		fn OnDeviceAdded(&self, _device_id: &PCWSTR) -> Result<()> {
			self.flags
				.device_state_changed
				.store(true, Ordering::Release);
			self.wake.unpark();
			Ok(())
		}

		fn OnDeviceRemoved(&self, _device_id: &PCWSTR) -> Result<()> {
			self.flags
				.device_state_changed
				.store(true, Ordering::Release);
			self.wake.unpark();
			Ok(())
		}

		fn OnDefaultDeviceChanged(
			&self,
			flow: EDataFlow,
			role: ERole,
			_default_device_id: &PCWSTR,
		) -> Result<()> {
			if role == eConsole || role == eCommunications {
				if flow == eRender || flow == eAll {
					self.flags
						.default_render_changed
						.store(true, Ordering::Release);
				}
				if flow == eCapture || flow == eAll {
					self.flags
						.default_capture_changed
						.store(true, Ordering::Release);
				}
				self.wake.unpark();
			}
			Ok(())
		}

		fn OnPropertyValueChanged(&self, _device_id: &PCWSTR, _key: &PROPERTYKEY) -> Result<()> {
			Ok(())
		}
	}

	pub(super) struct Watcher {
		enumerator: Option<IMMDeviceEnumerator>,
		client: Option<IMMNotificationClient>,
		com_owned: bool,
	}

	impl Watcher {
		pub(super) fn register(
			flags: Arc<HotSwapFlags>,
			wake: std::thread::Thread,
		) -> Option<Self> {
			// SAFETY: Initializes COM MTA on the dedicated `voice-audio` worker thread. If COM was
			// already initialized with a different apartment (`RPC_E_CHANGED_MODE`), ownership
			// remains with the existing apartment and `Drop` skips `CoUninitialize`.
			let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
			let com_owned = if hr == S_OK || hr == S_FALSE {
				true
			} else if hr == RPC_E_CHANGED_MODE {
				false
			} else {
				return None;
			};

			// SAFETY: COM is initialized on this thread; `MMDeviceEnumerator` is a documented
			// in-process COM class supporting `IMMDeviceEnumerator`.
			let enumerator: IMMDeviceEnumerator =
				match unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) } {
					Ok(enumerator) => enumerator,
					Err(_) => {
						if com_owned {
							// SAFETY: Balances `CoInitializeEx` above with no live COM pointers.
							unsafe { CoUninitialize() };
						}
						return None;
					}
				};

			let client: IMMNotificationClient = Client { flags, wake }.into();
			// SAFETY: `enumerator` and `client` are valid COM pointers; `Drop` unregisters
			// `client` before releasing either COM reference.
			if unsafe { enumerator.RegisterEndpointNotificationCallback(&client) }.is_err() {
				drop(client);
				drop(enumerator);
				if com_owned {
					// SAFETY: All COM interfaces created here have been dropped above.
					unsafe { CoUninitialize() };
				}
				return None;
			}

			Some(Self {
				enumerator: Some(enumerator),
				client: Some(client),
				com_owned,
			})
		}
	}

	impl Drop for Watcher {
		fn drop(&mut self) {
			if let (Some(enumerator), Some(client)) = (self.enumerator.take(), self.client.take()) {
				// SAFETY: `client` was registered on `enumerator` in `Watcher::register` and is
				// unregistered once before dropping both COM interfaces and calling `CoUninitialize`.
				let _ = unsafe { enumerator.UnregisterEndpointNotificationCallback(&client) };
				drop(client);
				drop(enumerator);
			}
			if self.com_owned {
				// SAFETY: Balances `CoInitializeEx` in `Watcher::register` after all owned COM
				// interfaces have been released.
				unsafe { CoUninitialize() };
			}
		}
	}
}

/// Worker-owned band-limited capture resampler staging native-rate mono samples into
/// canonical 48 kHz 20 ms (`960`-sample) frames off the real-time CPAL audio callback.
struct CapturePipeline {
	rate: u32,
	resampler: MonoResampler,
	scratch: Box<[f32; 2048]>,
	first_half: Option<[f32; FRAME_SAMPLES]>,
}

impl CapturePipeline {
	fn new(rate: u32) -> Result<Self, &'static str> {
		Ok(Self {
			rate,
			resampler: MonoResampler::new(rate)?,
			scratch: Box::new([0.0; 2048]),
			first_half: None,
		})
	}

	fn reset(&mut self) {
		self.resampler.reset();
		self.first_half = None;
	}

	fn has_partial(&self) -> bool {
		self.first_half.is_some()
	}

	fn drain_frames(
		&mut self,
		ring: &mut rtrb::Consumer<f32>,
		max_frames: usize,
		mut on_frame: impl FnMut(Frame),
	) -> Result<(), &'static str> {
		let mut emitted = 0usize;
		let max_native = capture_ring_samples(self.rate);
		let mut drained_native = 0usize;
		while emitted < max_frames && drained_native < max_native {
			let limit = self.scratch.len().min(max_native - drained_native);
			let (read, _) = ring.pop_partial_slice(&mut self.scratch[..limit]);
			if read.is_empty() {
				break;
			}
			drained_native += read.len();
			let first_half = &mut self.first_half;
			self.resampler.push_and_drain(read, |ten_ms| {
				if let Some(first) = first_half.take() {
					let mut frame = [0.0_f32; 960];
					frame[..FRAME_SAMPLES].copy_from_slice(&first);
					frame[FRAME_SAMPLES..].copy_from_slice(ten_ms);
					emitted += 1;
					on_frame(frame);
				} else {
					*first_half = Some(*ten_ms);
				}
			})?;
		}
		Ok(())
	}
}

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

type OpenedInput = (cpal::Stream, rtrb::Consumer<f32>, u32, Option<String>);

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
	input: rtrb::Consumer<f32>,
	capture_pipeline: CapturePipeline,
	reference: rtrb::Consumer<Frame>,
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
		handoff: &PlaybackHandoff,
		wake: &std::thread::Thread,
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
			match open_output_on_device(&host, &output, &gate, revision, wake) {
				Ok((output_stream, output_write, reference_read, recycle_read)) => {
					let (input_stream, input_read, input_rate, input_id) =
						if gate.input_enabled.load(Ordering::Acquire) {
							match open_input_stream(&host, settings, &gate, revision, wake) {
								Ok((stream, read, rate, id)) => (Some(stream), read, rate, id),
								Err(_) => {
									gate.input_failed_revision
										.fetch_max(revision, Ordering::AcqRel);
									(
										None,
										rtrb::RingBuffer::new(capture_ring_samples(48_000)).1,
										48_000,
										None,
									)
								}
							}
						} else {
							(
								None,
								rtrb::RingBuffer::new(capture_ring_samples(48_000)).1,
								48_000,
								None,
							)
						};
					let capture_pipeline = CapturePipeline::new(input_rate)
						.or_else(|_| CapturePipeline::new(48_000))?;
					if !gate.ready.load(Ordering::Acquire)
						|| gate.stopped.load(Ordering::Acquire)
						|| gate.revision.load(Ordering::Acquire) != revision
					{
						return Err("Call ended before audio devices were ready");
					}
					handoff.replace(Some(PlaybackSink {
						output: output_write,
						recycle: recycle_read,
					}));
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
						capture_pipeline,
						reference: reference_read,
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
	fn default_output_changed(&self, settings: &Devices) -> bool {
		let id = |device: Option<cpal::Device>| {
			device.and_then(|d| d.id().ok()).map(|id| id.to_string())
		};
		default_device_changed(
			settings.output.as_deref(),
			self.output_id.as_deref(),
			|| id(self.host.default_output_device()),
		)
	}
	fn default_input_changed(&self, settings: &Devices) -> bool {
		let id = |device: Option<cpal::Device>| {
			device.and_then(|d| d.id().ok()).map(|id| id.to_string())
		};
		default_device_changed(settings.input.as_deref(), self.input_id.as_deref(), || {
			id(self.host.default_input_device())
		})
	}
	/// True when the user explicitly chose an output device, we had to fall back away from it,
	/// and that chosen device is now plugged back in and available again.
	fn selected_output_reclaimable(&self, settings: &Devices) -> bool {
		let Some(selected) = settings.output.as_deref() else {
			return false;
		};
		if self.output_id.as_deref() == Some(selected) {
			return false;
		}
		selected
			.parse()
			.ok()
			.and_then(|parsed| self.host.device_by_id(&parsed))
			.is_some_and(|device| device.supports_output())
	}
	/// Reopens ONLY the output stream (preserving a healthy microphone stream untouched).
	fn reopen_output_only(
		&mut self,
		settings: &Devices,
		gate: &Arc<Gate>,
		revision: u64,
		handoff: &PlaybackHandoff,
		wake: &std::thread::Thread,
	) -> bool {
		let (candidates, default_output_id) =
			output_device_candidates(&self.host, settings.output.as_deref(), false);
		for output in candidates {
			let output_id = if settings.output.is_none() {
				default_output_id
					.clone()
					.or_else(|| output.id().ok().map(|id| id.to_string()))
			} else {
				output.id().ok().map(|id| id.to_string())
			};
			if let Ok((output_stream, output_write, reference_read, recycle_read)) =
				open_output_on_device(&self.host, &output, gate, revision, wake)
			{
				handoff.replace(Some(PlaybackSink {
					output: output_write,
					recycle: recycle_read,
				}));
				self._output = output_stream;
				self.reference = reference_read;
				self.output_id = output_id;
				self.output_callbacks = gate.output_callbacks.load(Ordering::Acquire);
				self.output_activity = Instant::now();
				gate.playback_generation.fetch_add(1, Ordering::AcqRel);
				gate.echo_reset.store(true, Ordering::Release);
				return true;
			}
		}
		false
	}
	fn try_reopen_input(
		&mut self,
		settings: &Devices,
		gate: &Arc<Gate>,
		revision: u64,
		wake: &std::thread::Thread,
	) -> bool {
		match gate.reopen_input(revision, || {
			open_input_stream(&self.host, settings, gate, revision, wake)
		}) {
			Ok((stream, input_read, rate, id)) => {
				let pipeline = match CapturePipeline::new(rate) {
					Ok(pipeline) => pipeline,
					Err(_) => return false,
				};
				self._input = Some(stream);
				self.input = input_read;
				self.capture_pipeline = pipeline;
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
	wake: &std::thread::Thread,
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
		let (recycle_write, recycle_read) = rtrb::RingBuffer::new(RECYCLE_RING_SLOTS);
		let render = Playback::new(
			stream_config.sample_rate,
			output_read,
			reference_write,
			recycle_write,
		);
		let stream = match sample_format {
			cpal::SampleFormat::F32 => output_stream::<f32>(
				output,
				&stream_config,
				render,
				gate.clone(),
				revision,
				wake.clone(),
			),
			cpal::SampleFormat::I16 => output_stream::<i16>(
				output,
				&stream_config,
				render,
				gate.clone(),
				revision,
				wake.clone(),
			),
			cpal::SampleFormat::I32 => output_stream::<i32>(
				output,
				&stream_config,
				render,
				gate.clone(),
				revision,
				wake.clone(),
			),
			cpal::SampleFormat::U16 => output_stream::<u16>(
				output,
				&stream_config,
				render,
				gate.clone(),
				revision,
				wake.clone(),
			),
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
	wake: &std::thread::Thread,
) -> Result<OpenedInput, &'static str> {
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
			let (input_write, input_read) =
				rtrb::RingBuffer::new(capture_ring_samples(stream_config.sample_rate));
			let capture = Capture::with_wake(input_write, wake.clone(), stream_config.sample_rate);
			let stream = match sample_format {
				cpal::SampleFormat::F32 => input_stream::<f32>(
					&input,
					&stream_config,
					capture,
					gate.clone(),
					revision,
					wake.clone(),
				),
				cpal::SampleFormat::I16 => input_stream::<i16>(
					&input,
					&stream_config,
					capture,
					gate.clone(),
					revision,
					wake.clone(),
				),
				cpal::SampleFormat::I32 => input_stream::<i32>(
					&input,
					&stream_config,
					capture,
					gate.clone(),
					revision,
					wake.clone(),
				),
				cpal::SampleFormat::U16 => input_stream::<u16>(
					&input,
					&stream_config,
					capture,
					gate.clone(),
					revision,
					wake.clone(),
				),
				_ => Err("Microphone sample format is not supported"),
			};
			match stream {
				Ok(stream) => match stream.play() {
					Ok(()) => {
						return Ok((stream, input_read, stream_config.sample_rate, input_id));
					}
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
fn usable_input_config(config: &cpal::SupportedStreamConfig) -> bool {
	(1..=8).contains(&config.channels())
		&& (8_000..=192_000).contains(&config.sample_rate())
		&& supported_format(config.sample_format())
}
fn input_config(device: &cpal::Device) -> Result<cpal::SupportedStreamConfig, &'static str> {
	// On Windows WASAPI shared mode, prefer the native default mix format first (avoiding
	// converted format failures on Bluetooth HFP / 44.1 kHz mics); worker-side `MonoResampler`
	// converts any 8–192 kHz capture rate cleanly to 48 kHz off the RT callback.
	#[cfg(target_os = "windows")]
	if let Ok(config) = device.default_input_config()
		&& usable_input_config(&config)
	{
		return Ok(config);
	}
	if let Ok(supported) = device.supported_input_configs() {
		let supported: Vec<_> = supported.take(64).collect();
		if let Some(config) = supported
			.into_iter()
			.filter(|c| c.channels() > 0 && c.channels() <= 8)
			.filter(|c| supported_format(c.sample_format()))
			.filter_map(|c| c.try_with_sample_rate(48_000))
			.min_by_key(|c| c.channels())
		{
			return Ok(config);
		}
	}
	let config = device
		.default_input_config()
		.map_err(|_| "Default audio format is unavailable")?;
	if !usable_input_config(&config) {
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
	wake: std::thread::Thread,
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
					wake.unpark();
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
	wake: std::thread::Thread,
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
				gate.output_latency_ms
					.store(latency.as_millis().min(500) as u16, Ordering::Relaxed);
				output.render_at(data, channels, &gate, Instant::now() + latency);
			},
			move |error| {
				if is_fatal_error(&error) {
					failure
						.failed_revision
						.fetch_max(revision, Ordering::AcqRel);
					wake.unpark();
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
fn sanitize_frame(samples: &mut Frame) {
	for sample in samples.iter_mut() {
		*sample = if sample.is_finite() {
			sample.clamp(-1.0, 1.0)
		} else {
			0.0
		};
	}
}
/// Smooth 5 ms raised-cosine fade-out from `start_sample` to silence at the start of `frame`.
fn fill_fade_out(frame: &mut Frame, start_sample: f32) {
	frame.fill(0.0);
	if start_sample.abs() <= 1e-6 {
		return;
	}
	for (i, slot) in frame[..FADE_SAMPLES].iter_mut().enumerate() {
		let phase = std::f32::consts::PI * (i + 1) as f32 / FADE_SAMPLES as f32;
		*slot = start_sample * 0.5 * (1.0 + phase.cos());
	}
}
/// Smooth 5 ms raised-cosine fade-in from `start_sample` into the start of `frame`.
fn apply_fade_in(frame: &mut Frame, start_sample: f32) {
	for (i, slot) in frame[..FADE_SAMPLES].iter_mut().enumerate() {
		let phase = std::f32::consts::PI * (i + 1) as f32 / FADE_SAMPLES as f32;
		let weight = 0.5 * (1.0 - phase.cos());
		*slot = start_sample * (1.0 - weight) + *slot * weight;
	}
}
/// Smooth 5 ms raised-cosine crossfade from `outgoing` into `incoming`.
fn apply_crossfade(incoming: &mut Frame, outgoing: &Frame) {
	for i in 0..FADE_SAMPLES {
		let phase = std::f32::consts::PI * (i + 1) as f32 / FADE_SAMPLES as f32;
		let weight = 0.5 * (1.0 - phase.cos());
		incoming[i] = outgoing[i] * (1.0 - weight) + incoming[i] * weight;
	}
}

/// Real-time CPAL input callback state: pure channel-to-mono copy into `rtrb::Producer<f32>`.
/// All non-48 kHz resampling runs off-callback in `CapturePipeline` (`MonoResampler`).
struct Capture {
	media_generation: u64,
	output: rtrb::Producer<f32>,
	wake: Option<std::thread::Thread>,
	wake_full_samples: usize,
	wake_half_samples: usize,
	overrun: bool,
	overrun_streak: u8,
}
impl Capture {
	#[cfg(test)]
	fn new(output: rtrb::Producer<f32>) -> Self {
		Self {
			media_generation: 0,
			output,
			wake: None,
			wake_full_samples: 0,
			wake_half_samples: 0,
			overrun: false,
			overrun_streak: 0,
		}
	}
	fn with_wake(output: rtrb::Producer<f32>, wake: std::thread::Thread, sample_rate: u32) -> Self {
		let rate = sample_rate.clamp(8_000, 192_000) as usize;
		Self {
			media_generation: 0,
			output,
			wake: Some(wake),
			// ~18 ms full-frame threshold wakes `voice-audio` at 50 Hz on 10/20 ms callbacks;
			// ~9 ms half-frame threshold avoids adding 10 ms lag if a partial half is staged.
			wake_full_samples: ((rate * 18) / 1000).max(1),
			wake_half_samples: ((rate * 9) / 1000).max(1),
			overrun: false,
			overrun_streak: 0,
		}
	}
	fn reset(&mut self) {
		self.overrun = false;
		self.overrun_streak = 0;
	}
	fn process<T: cpal::SizedSample>(&mut self, data: &[T], channels: usize, gate: &Gate)
	where
		f32: cpal::FromSample<T>,
	{
		let generation = gate.capture_generation.load(Ordering::Acquire);
		if generation != self.media_generation {
			self.media_generation = generation;
			self.reset();
		}
		if !gate.capture() || channels == 0 {
			self.reset();
			return;
		}
		let frames = data.len() / channels;
		let avail = self.output.slots().min(frames);
		if avail < frames {
			self.overrun = true;
		}
		if avail > 0
			&& let Ok(chunk) = self.output.write_chunk_uninit(avail)
		{
			let inv_channels = 1.0 / channels as f32;
			// Keep microphone gain after AEC to avoid clipping the echo before cancellation.
			chunk.fill_from_iter(data.chunks_exact(channels).take(avail).map(|frame| {
				let sum: f32 = frame.iter().map(|v| v.to_sample::<f32>()).sum();
				amplify(sum * inv_channels, 1.0)
			}));
		}
		if let Some(wake) = &self.wake {
			let threshold = if gate.capture_half_pending.load(Ordering::Acquire) {
				self.wake_half_samples
			} else {
				self.wake_full_samples
			};
			let filled = self
				.output
				.buffer()
				.capacity()
				.saturating_sub(self.output.slots());
			if filled >= threshold {
				wake.unpark();
			}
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
}

/// Real-time CPAL playback callback state with startup/post-underrun priming, click-free
/// 5 ms raised-cosine fades, smooth crossfaded backlog capping, gentle ±0.3% crystal-drift
/// tracking, direct 48 kHz AEC reference tapping, and zero RT `Arc` drops.
struct Playback {
	media_generation: u64,
	gaps: [u64; 2],
	input: rtrb::Consumer<crate::PlaybackFrame>,
	reference: rtrb::Producer<Frame>,
	ref_overrun: bool,
	ref_overrun_streak: u8,
	recycle: rtrb::Producer<crate::Presentation>,
	/// Inline fallback stash so a transiently full recycle ring never drops `Arc<Clock>` on RT.
	recycle_stash: [Option<crate::Presentation>; RING_FRAMES],
	recycle_stash_len: usize,
	frame: Frame,
	index: usize,
	primed: bool,
	prime_waited: bool,
	fade_in_pending: bool,
	last_48k: f32,
	last_rendered: f32,
	gate_was_open: bool,
	gate_fade_len: usize,
	gate_fade_remaining: usize,
	gate_fade_start: f32,
	previous: f32,
	next: f32,
	phase: f64,
	base_step: f64,
	step: f64,
	drift_ratio: f64,
	high_fill_streak: u8,
	low_fill_streak: u8,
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
		if channels == 0 {
			return;
		}
		let generation = gate.playback_generation.load(Ordering::Acquire);
		if generation != self.media_generation {
			self.media_generation = generation;
			let start_sample = self.last_rendered;
			self.reset();
			if self.gate_was_open && start_sample.abs() > 1e-6 {
				self.gate_fade_start = start_sample;
				self.gate_fade_remaining = self.gate_fade_len;
			}
		}
		if !gate.playback() {
			if self.gate_was_open {
				let start_sample = self.last_rendered;
				self.gate_was_open = false;
				self.reset();
				if start_sample.abs() > 1e-6 {
					self.gate_fade_start = start_sample;
					self.gate_fade_remaining = self.gate_fade_len;
				}
			} else {
				self.drain_input_to_recycle();
			}
			self.ref_overrun = false;
			self.ref_overrun_streak = 0;
			for frame in data.chunks_mut(channels) {
				let sample = self.next_gate_fade_out();
				frame.fill(T::from_sample(sample));
			}
		} else {
			if !self.gate_was_open {
				self.gate_was_open = true;
				self.gate_fade_remaining = 0;
				self.fade_in_pending = true;
			}
			let gain = f32::from(gate.output_gain.load(Ordering::Relaxed)) / 100.0;
			let capture_active = gate.capture();
			if !capture_active {
				self.ref_overrun = false;
				self.ref_overrun_streak = 0;
			}
			for (n, frame) in data.chunks_mut(channels).enumerate() {
				let sample = amplify(self.sample_at(Some((at, n)), gain, capture_active), gain);
				self.last_rendered = sample;
				frame.fill(T::from_sample(sample));
			}
			if capture_active {
				self.note_ref_overrun(gate);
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
		let base_step = 48_000.0 / f64::from(rate.max(8_000));
		let gate_fade_len = ((rate.max(8_000) as usize * 5) / 1000).clamp(1, 960);
		Self {
			media_generation: 0,
			gaps: [0; 2],
			input,
			reference,
			ref_overrun: false,
			ref_overrun_streak: 0,
			recycle,
			recycle_stash: std::array::from_fn(|_| None),
			recycle_stash_len: 0,
			frame: [0.0; 960],
			index: 960,
			primed: false,
			prime_waited: false,
			fade_in_pending: true,
			last_48k: 0.0,
			last_rendered: 0.0,
			gate_was_open: false,
			gate_fade_len,
			gate_fade_remaining: 0,
			gate_fade_start: 0.0,
			previous: 0.0,
			next: 0.0,
			phase: 1.0,
			base_step,
			step: base_step,
			drift_ratio: 1.0,
			high_fill_streak: 0,
			low_fill_streak: 0,
			rate,
		}
	}
	fn next_gate_fade_out(&mut self) -> f32 {
		if self.gate_fade_remaining == 0 {
			self.last_rendered = 0.0;
			return 0.0;
		}
		let step_index = self.gate_fade_len - self.gate_fade_remaining + 1;
		let phase = std::f32::consts::PI * step_index as f32 / self.gate_fade_len as f32;
		let sample = self.gate_fade_start * 0.5 * (1.0 + phase.cos());
		self.gate_fade_remaining -= 1;
		self.last_rendered = if self.gate_fade_remaining == 0 {
			0.0
		} else {
			sample
		};
		self.last_rendered
	}
	fn flush_recycle_stash(&mut self) {
		while self.recycle_stash_len > 0 {
			let idx = self.recycle_stash_len - 1;
			if let Some(tag) = self.recycle_stash[idx].take() {
				match self.recycle.push(tag) {
					Ok(()) => {
						self.recycle_stash_len -= 1;
					}
					Err(rtrb::PushError::Full(tag)) => {
						self.recycle_stash[idx] = Some(tag);
						break;
					}
				}
			} else {
				self.recycle_stash_len -= 1;
			}
		}
	}
	fn recycle_presentation(&mut self, presentation: Option<crate::Presentation>) {
		self.flush_recycle_stash();
		if let Some(tag) = presentation {
			match self.recycle.push(tag) {
				Ok(()) => {}
				Err(rtrb::PushError::Full(tag)) => {
					if self.recycle_stash_len < self.recycle_stash.len() {
						self.recycle_stash[self.recycle_stash_len] = Some(tag);
						self.recycle_stash_len += 1;
					}
				}
			}
		}
	}
	fn drain_input_to_recycle(&mut self) {
		self.flush_recycle_stash();
		for _ in 0..RING_FRAMES {
			let Ok(frame) = self.input.pop() else {
				break;
			};
			self.recycle_presentation(frame.presentation);
		}
	}
	fn note_ref_overrun(&mut self, gate: &Gate) {
		if std::mem::take(&mut self.ref_overrun) {
			self.ref_overrun_streak = self.ref_overrun_streak.saturating_add(1);
			if self.ref_overrun_streak >= 3 {
				self.ref_overrun_streak = 0;
				gate.echo_reset.store(true, Ordering::Release);
			}
		} else {
			self.ref_overrun_streak = 0;
		}
	}
	fn reset(&mut self) {
		self.drain_input_to_recycle();
		self.frame.fill(0.0);
		self.index = 960;
		self.primed = false;
		self.prime_waited = false;
		self.fade_in_pending = true;
		self.last_48k = 0.0;
		self.last_rendered = 0.0;
		self.previous = 0.0;
		self.next = 0.0;
		self.phase = 1.0;
		self.drift_ratio = 1.0;
		self.step = self.base_step;
		self.high_fill_streak = 0;
		self.low_fill_streak = 0;
		self.ref_overrun = false;
		self.ref_overrun_streak = 0;
	}
	fn push_reference_frame(&mut self, gain: f32) {
		let mut ref_frame = self.frame;
		for sample in &mut ref_frame {
			*sample = amplify(*sample, gain);
		}
		self.ref_overrun |= self.reference.push(ref_frame).is_err();
	}
	fn pull(&mut self, at: Option<Instant>, gain: f32, capture_active: bool) -> f32 {
		if self.index == 960 {
			self.flush_recycle_stash();
			if !self.primed {
				let avail = self.input.slots();
				if avail >= PLAYBACK_PRIME_FRAMES || (avail >= 1 && self.prime_waited) {
					self.primed = true;
					self.prime_waited = false;
				} else {
					if avail >= 1 {
						self.prime_waited = true;
					}
					fill_fade_out(&mut self.frame, self.last_48k);
					self.last_48k = 0.0;
					self.fade_in_pending = true;
					self.index = 0;
					if capture_active {
						self.push_reference_frame(gain);
					}
				}
			}
			if self.primed && self.index == 960 {
				// Smoothly cap playback backlog above 120 ms back down to ~60 ms with crossfade.
				let mut trimmed_outgoing: Option<Frame> = None;
				if self.input.slots() > PLAYBACK_MAX_FRAMES {
					while self.input.slots() > PLAYBACK_TARGET_FRAMES + 1 {
						let Ok(dropped) = self.input.pop() else {
							break;
						};
						let stale = !dropped.mixed
							&& dropped
								.presentation
								.as_ref()
								.is_some_and(|tag| !tag.is_current());
						self.recycle_presentation(dropped.presentation);
						if stale {
							self.gaps[1] += 1;
						} else {
							let mut clean = dropped.samples;
							sanitize_frame(&mut clean);
							trimmed_outgoing = Some(clean);
						}
					}
				}
				let mut got_frame = false;
				for _ in 0..RING_FRAMES {
					let Ok(frame) = self.input.pop() else {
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
					sanitize_frame(&mut self.frame);
					if self.fade_in_pending {
						apply_fade_in(&mut self.frame, self.last_48k);
						self.fade_in_pending = false;
					} else if let Some(outgoing) = trimmed_outgoing {
						apply_crossfade(&mut self.frame, &outgoing);
					}
					got_frame = true;
					break;
				}
				if got_frame {
					// Slow ±0.3% crystal-drift tracking around the 2-frame (40 ms) fill target.
					let queued = self.input.slots();
					if queued >= PLAYBACK_TARGET_FRAMES + 2 {
						self.high_fill_streak = self.high_fill_streak.saturating_add(1);
						self.low_fill_streak = 0;
						if self.high_fill_streak >= 5 {
							self.drift_ratio = (self.drift_ratio + 0.0002).min(1.003);
						}
					} else if queued == 0 {
						self.low_fill_streak = self.low_fill_streak.saturating_add(1);
						self.high_fill_streak = 0;
						if self.low_fill_streak >= 5 {
							self.drift_ratio = (self.drift_ratio - 0.0002).max(0.997);
						}
					} else {
						self.high_fill_streak = 0;
						self.low_fill_streak = 0;
						if (self.drift_ratio - 1.0).abs() <= 0.0001 {
							self.drift_ratio = 1.0;
						} else if self.drift_ratio > 1.0 {
							self.drift_ratio -= 0.0001;
						} else {
							self.drift_ratio += 0.0001;
						}
					}
					self.step = self.base_step * self.drift_ratio;
				} else {
					self.gaps[0] += 1;
					self.primed = false;
					self.prime_waited = false;
					self.high_fill_streak = 0;
					self.low_fill_streak = 0;
					self.drift_ratio = 1.0;
					self.step = self.base_step;
					fill_fade_out(&mut self.frame, self.last_48k);
					self.last_48k = 0.0;
					self.fade_in_pending = true;
				}
				self.index = 0;
				if capture_active {
					self.push_reference_frame(gain);
				}
			}
		}
		let value = self.frame[self.index];
		self.index += 1;
		self.last_48k = value;
		value
	}
	#[cfg(test)]
	fn sample(&mut self) -> f32 {
		self.sample_at(None, 1.0, false)
	}
	fn sample_at(&mut self, at: Option<(Instant, usize)>, gain: f32, capture_active: bool) -> f32 {
		while self.phase >= 1.0 {
			self.previous = self.next;
			let pull_at = if self.index == 960 {
				at.map(|(base, n)| base + Duration::from_secs_f64(n as f64 / f64::from(self.rate)))
			} else {
				None
			};
			self.next = self.pull(pull_at, gain, capture_active);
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
	for _ in 0..17 {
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
		NoiseSuppression::Studio,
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
		let (send, mut received) = rtrb::RingBuffer::new(capture_ring_samples(48_000));
		let mut capture = Capture::new(send);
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
				let (send, mut receive) = rtrb::RingBuffer::new(capture_ring_samples(48_000));
				let mut capture = Capture::new(send);
				let mut pipeline = CapturePipeline::new(48_000).unwrap();
				capture.process(&[sample; 960], 1, &audio.gate);
				let mut frames = Vec::new();
				pipeline
					.drain_frames(&mut receive, 4, |f| frames.push(f))
					.unwrap();
				assert_eq!(frames.len(), 1);
				assert!(frames[0].iter().all(|s| *s == sample));
				assert_eq!(
					amplify(sample, f32::from(percent.min(200)) / 100.0),
					expected
				);
				let (mut send, receive) = rtrb::RingBuffer::new(8);
				send.push([sample; 960].into()).unwrap();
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
				assert!(
					rendered[(FADE_SAMPLES + 2) * 2..]
						.iter()
						.all(|s| (*s - expected).abs() < 1e-6)
				);
			}
		}
		for invalid in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
			let (send, mut receive) = rtrb::RingBuffer::new(capture_ring_samples(48_000));
			let mut capture = Capture::new(send);
			let mut pipeline = CapturePipeline::new(48_000).unwrap();
			capture.process(&[invalid; 960], 1, &audio.gate);
			let mut frames = Vec::new();
			pipeline
				.drain_frames(&mut receive, 4, |f| frames.push(f))
				.unwrap();
			assert_eq!(frames, vec![[0.0; 960]]);
			let (mut send, receive) = rtrb::RingBuffer::new(8);
			send.push([invalid; 960].into()).unwrap();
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
		let (capture_send, mut captured) = rtrb::RingBuffer::new(capture_ring_samples(48_000));
		let mut capture = Capture::new(capture_send);
		let mut pipeline = CapturePipeline::new(48_000).unwrap();
		let drain_one = |pipe: &mut CapturePipeline, ring: &mut rtrb::Consumer<f32>| {
			let mut out = None;
			pipe.drain_frames(ring, 1, |f| out = Some(f)).unwrap();
			out
		};
		let (mut playback_send, playback_receive) = rtrb::RingBuffer::new(8);
		let mut playback = Playback::new(
			48_000,
			playback_receive,
			rtrb::RingBuffer::new(8).0,
			rtrb::RingBuffer::new(8).0,
		);
		let mut rendered = [1.0_f32; 2];
		playback_send.push([0.25; 960].into()).unwrap();
		playback_send.push([0.25; 960].into()).unwrap();
		capture.process(&[0.25; 960], 1, &audio.gate);
		playback.render(&mut rendered, 1, &audio.gate);
		assert!(drain_one(&mut pipeline, &mut captured).is_none());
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
		playback_send.push([0.25; 960].into()).unwrap();
		let mut warmup = [0.0_f32; 300];
		playback.render(&mut warmup, 1, &audio.gate);
		assert!((warmup[299] - 0.25).abs() < 1e-6);
		audio.set_gain(200, 0);
		capture.process(&[0.25; 960], 1, &audio.gate);
		assert_eq!(
			drain_one(&mut pipeline, &mut captured).unwrap(),
			[0.25; 960]
		);
		playback.render(&mut rendered, 1, &audio.gate);
		assert_eq!(rendered, [0.0; 2]);
		audio.set_gain(0, 200);
		capture.process(&[0.25; 960], 1, &audio.gate);
		let frame = drain_one(&mut pipeline, &mut captured).unwrap();
		assert_eq!(frame, [0.25; 960]); // Microphone gain now follows AEC on the worker.
		playback.render(&mut rendered, 1, &audio.gate);
		assert_eq!(rendered, [0.5; 2]);

		audio.set_controls(true, false);
		capture.process(&[0.75; 960], 1, &audio.gate);
		assert!(drain_one(&mut pipeline, &mut captured).is_none());
		playback.render(&mut rendered, 1, &audio.gate);
		// Muting the microphone never drops what you are hearing.
		assert_eq!(rendered, [0.5; 2]);
		audio.set_controls(false, true);
		playback_send.push([0.75; 960].into()).unwrap();
		capture.process(&[0.75; 960], 1, &audio.gate);
		let mut fade_out = [1.0_f32; 300];
		playback.render(&mut fade_out, 1, &audio.gate);
		assert!(drain_one(&mut pipeline, &mut captured).is_none());
		// Deafening fades out smoothly to silence instead of clicking hard to zero.
		assert!(fade_out[0] > 0.0 && fade_out[0] <= 0.5);
		assert_eq!(&fade_out[250..], &[0.0; 50]);
		audio.set_controls(false, false);
		audio.set_gain(100, 100);
		capture.process(&[0.25; 960], 1, &audio.gate);
		assert_eq!(
			drain_one(&mut pipeline, &mut captured).unwrap(),
			[0.25; 960]
		);
		playback.render(&mut rendered, 1, &audio.gate);
		assert_eq!(rendered, [0.0; 2]);
		audio.gate.stopped.store(true, Ordering::Release);
		capture.process(&[0.75; 960], 1, &audio.gate);
		playback_send.push([0.75; 960].into()).unwrap();
		playback.render(&mut rendered, 1, &audio.gate);
		assert!(drain_one(&mut pipeline, &mut captured).is_none());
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
		gate.muted.store(false, Ordering::Release);
		gate.deafened.store(false, Ordering::Release);
		for rate in [44_100u32, 48_000, 96_000, 192_000] {
			let ring_cap = capture_ring_samples(rate);
			assert!(ring_cap * size_of::<f32>() <= 256 * 1024);
			let (send, mut receive) = rtrb::RingBuffer::new(ring_cap);
			let mut capture = Capture::new(send);
			let mut pipeline = CapturePipeline::new(rate).unwrap();
			let chunk_len = (rate as usize) / 100;
			let chunk = vec![0.25_f32; chunk_len];
			let mut frames_out = 0usize;
			for _ in 0..100 {
				capture.process(&chunk, 1, &gate);
				pipeline
					.drain_frames(&mut receive, RING_FRAMES, |frame| {
						frames_out += 1;
						if frames_out > 3 {
							assert!(
								frame.iter().all(|s| (*s - 0.25).abs() < 0.02),
								"rate={rate} frame={frames_out}"
							);
						}
					})
					.unwrap();
			}
			let samples_out = frames_out * 960;
			assert!(
				(45_120..=48_000).contains(&samples_out),
				"rate={rate} samples_out={samples_out}"
			);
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
		for i in 0..960 {
			let value = playback.pull(Some(now), 1.0, false);
			if i >= FADE_SAMPLES {
				assert!((value - 0.5).abs() < 1e-6);
			}
		}
		for _ in 0..960 {
			assert!((playback.pull(Some(now), 1.0, false) - 0.2).abs() < 1e-6);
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
		send.push(crate::PlaybackFrame {
			mixed: false,
			samples: [0.2; 960],
			presentation: Some(clock.stamp(now + Duration::from_millis(20))),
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
		// Smooth 5 ms fade-out completes well before half the 20 ms callback; tail is pure silence.
		assert!(output[600..].iter().all(|sample| *sample == 0.0));
		assert_eq!(
			clock.stamp(now).deadline(now + Duration::from_millis(94)),
			now
		);
	}
	#[test]
	fn playback_primes_fades_click_free_and_caps_backlog_with_crossfade() {
		let audio = audio_without_devices();
		audio.set_ready(true);
		assert!(
			audio
				.gate
				.acknowledge(audio.gate.revision.load(Ordering::Acquire))
		);
		let (mut send, receive) = rtrb::RingBuffer::new(RING_FRAMES);
		let mut playback = Playback::new(
			48_000,
			receive,
			rtrb::RingBuffer::new(RING_FRAMES).0,
			rtrb::RingBuffer::new(RECYCLE_RING_SLOTS).0,
		);

		// 1 frame at startup holds silence during initial prime check.
		send.push([0.6; 960].into()).unwrap();
		let mut buf = [0.0_f32; 960];
		playback.render(&mut buf, 1, &audio.gate);
		assert_eq!(buf, [0.0; 960]);

		// Adding a 2nd frame hits the prime watermark and fades in smoothly with zero step click.
		send.push([0.6; 960].into()).unwrap();
		playback.render(&mut buf, 1, &audio.gate);
		let max_fade_in_step = buf
			.windows(2)
			.map(|w| (w[1] - w[0]).abs())
			.fold(0.0_f32, f32::max);
		assert!(
			max_fade_in_step < 0.01,
			"max_fade_in_step={max_fade_in_step}"
		);
		assert!((buf[959] - 0.6).abs() < 1e-5);

		// Play second frame, then hit underrun: smooth 5 ms fade-out with zero step click.
		playback.render(&mut buf, 1, &audio.gate);
		assert!((buf[959] - 0.6).abs() < 1e-5);
		let mut underrun = [0.0_f32; 960];
		playback.render(&mut underrun, 1, &audio.gate);
		let max_fade_out_step = underrun
			.windows(2)
			.map(|w| (w[1] - w[0]).abs())
			.fold(0.0_f32, f32::max);
		assert!(
			max_fade_out_step < 0.01,
			"max_fade_out_step={max_fade_out_step}"
		);
		assert!(underrun[FADE_SAMPLES + 2..].iter().all(|s| *s == 0.0));

		// Backlog > PLAYBACK_MAX_FRAMES mid-stream trims smoothly down to <= 3 frames with crossfade.
		send.push([0.4; 960].into()).unwrap();
		send.push([0.4; 960].into()).unwrap();
		playback.render(&mut buf, 1, &audio.gate);
		assert!((buf[959] - 0.4).abs() < 1e-5);
		for i in 0..9 {
			let level = if i < 6 { 0.4 } else { -0.4 };
			send.push([level; 960].into()).unwrap();
		}
		playback.render(&mut buf, 1, &audio.gate);
		assert!(playback.input.slots() <= PLAYBACK_TARGET_FRAMES + 1);
		let max_xfade_step = buf
			.windows(2)
			.map(|w| (w[1] - w[0]).abs())
			.fold(0.0_f32, f32::max);
		assert!(max_xfade_step < 0.02, "max_xfade_step={max_xfade_step}");
		assert!((buf[959] - (-0.4)).abs() < 1e-5);
	}
	#[test]
	fn playback_recycle_stash_prevents_rt_arc_drop_when_recycle_ring_is_full() {
		let clock = Arc::new(crate::presentation::Clock::default());
		let now = Instant::now();
		let (mut send, receive) = rtrb::RingBuffer::new(8);
		let (recycle_write, mut recycle_read) = rtrb::RingBuffer::new(1);
		for _ in 0..4 {
			send.push(crate::PlaybackFrame {
				samples: [0.2; 960],
				presentation: Some(clock.stamp(now)),
				mixed: false,
			})
			.unwrap();
		}
		assert_eq!(Arc::strong_count(&clock), 5);
		let mut playback =
			Playback::new(48_000, receive, rtrb::RingBuffer::new(8).0, recycle_write);
		for _ in 0..4 * 960 {
			let _ = playback.pull(Some(now), 1.0, false);
		}
		// Zero Arc<Clock> references were dropped inside the RT callback despite the 1-slot ring.
		assert_eq!(Arc::strong_count(&clock), 5);
		assert_eq!(recycle_read.slots(), 1);
		assert_eq!(playback.recycle_stash_len, 3);
		// Draining the recycle ring off-callback allows the stash to flush cleanly.
		for _ in 0..4 {
			let _ = recycle_read.pop();
			playback.flush_recycle_stash();
		}
		assert_eq!(playback.recycle_stash_len, 0);
		assert_eq!(Arc::strong_count(&clock), 1);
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

	#[test]
	fn capture_callback_unparks_worker_only_when_frame_ready_and_unmuted() {
		let gate = Arc::new(Gate::default());
		gate.ready.store(true, Ordering::Release);
		assert!(gate.acknowledge(gate.revision.load(Ordering::Acquire)));

		let (woke_tx, woke_rx) = mpsc::sync_channel(4);
		let stop = Arc::new(AtomicBool::new(false));
		let stop_worker = stop.clone();
		let worker = std::thread::spawn(move || {
			while !stop_worker.load(Ordering::Acquire) {
				std::thread::park();
				if stop_worker.load(Ordering::Acquire) {
					break;
				}
				let _ = woke_tx.try_send(());
			}
		});

		let (send, mut receive) = rtrb::RingBuffer::new(capture_ring_samples(48_000));
		let mut capture = Capture::with_wake(send, worker.thread().clone(), 48_000);

		// First 10 ms (480 samples) stays below the 18 ms full-frame threshold -> no wakeup.
		capture.process(&[0.25_f32; 480], 1, &gate);
		assert!(woke_rx.recv_timeout(Duration::from_millis(25)).is_err());

		// Second 10 ms (960 samples total) crosses threshold -> wakes worker immediately.
		capture.process(&[0.25_f32; 480], 1, &gate);
		assert!(woke_rx.recv_timeout(Duration::from_millis(200)).is_ok());
		drain_raw_ring(&mut receive);

		// When muted, capture drops callbacks and never unparks the worker.
		gate.muted.store(true, Ordering::Release);
		capture.process(&[0.25_f32; 960], 1, &gate);
		assert!(woke_rx.recv_timeout(Duration::from_millis(25)).is_err());

		stop.store(true, Ordering::Release);
		worker.thread().unpark();
		worker.join().expect("worker exit");
	}
}
