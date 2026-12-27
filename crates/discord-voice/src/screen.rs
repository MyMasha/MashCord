//! Explicitly selected, memory-only screen capture and H.264 encoding.
pub use client_core::screen::{Settings, Source, SourceId};
#[cfg(target_os = "linux")]
#[path = "screen/audio_linux.rs"]
mod audio_linux;
#[cfg(all(test, not(target_os = "windows")))]
#[path = "screen/audio_windows.rs"]
mod audio_windows;
#[cfg(not(target_os = "linux"))]
#[path = "screen/capture.rs"]
mod capture;
#[cfg(any(test, not(target_os = "linux")))]
#[path = "screen/convert.rs"]
mod convert;
#[cfg(target_os = "linux")]
#[path = "screen/gstreamer.rs"]
mod gstreamer;
#[cfg(target_os = "linux")]
#[path = "screen/linux.rs"]
mod linux;
#[cfg(target_os = "linux")]
#[path = "screen/portal_linux.rs"]
mod portal_linux;

use openh264::{
	OpenH264API,
	encoder::{
		BitRate, Complexity, Encoder, EncoderConfig, FrameRate, FrameType, IntraFramePeriod,
		RateControlMode, UsageType,
	},
	formats::{BgraSliceU8, YUVBuffer, YUVSource},
};
use std::borrow::Cow;
use std::sync::{
	Arc, Mutex,
	atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
	mpsc,
};

#[cfg(not(target_os = "linux"))]
use std::time::{Duration, Instant};

pub const MAX_RAW_BYTES: usize = 3840 * 2160 * 4;
pub const MAX_ENCODED_BYTES: usize = 2 * 1024 * 1024;

pub struct RawFrame {
	pub width: u32,
	pub height: u32,
	pub stride: usize,
	pub data: Vec<u8>,
}

pub struct EncodedFrame {
	pub data: Vec<u8>,
	pub timestamp: u32,
	pub keyframe: bool,
}

/// Longest system-audio chunk accepted from the OS: 100 ms of 48 kHz stereo.
pub const MAX_AUDIO_SAMPLES: usize = 4800 * 2;

#[derive(Debug)]
pub struct AudioChunk {
	pub samples: Vec<f32>,
	/// Capture generation; old buffers must not cross an encryption transition.
	pub epoch: u64,
}

pub struct Video {
	pub settings: Settings,
	pub frames: tokio::sync::mpsc::Receiver<EncodedFrame>,
	pub ready: Arc<AtomicBool>,
	pub keyframe: Arc<AtomicBool>,
	/// Transport feedback target in bits per second, bounded by the selected quality.
	pub bitrate: Arc<AtomicU32>,
	/// Interleaved 48 kHz stereo system audio, present only when the share requested it.
	pub audio: Option<tokio::sync::mpsc::Receiver<AudioChunk>>,
	pub audio_epoch: Arc<AtomicU64>,
	/// Another capture that takes over this running stream; see [`Video::replaceable`].
	pub replacement: Option<tokio::sync::mpsc::Receiver<Video>>,
}
impl Video {
	/// Lets a later capture (another source, size or frame rate) take over the same stream,
	/// so viewers stay connected. Send the new one before stopping the old worker.
	pub fn replaceable(mut self) -> (Self, tokio::sync::mpsc::Sender<Video>) {
		let (send, receive) = tokio::sync::mpsc::channel(1);
		self.replacement = Some(receive);
		(self, send)
	}
}

/// 90 kHz RTP time on one clock for every capture of this process: a stream whose capture was
/// replaced must not go back in time.
pub(crate) fn rtp_timestamp() -> u32 {
	static ORIGIN: std::sync::LazyLock<std::time::Instant> =
		std::sync::LazyLock::new(std::time::Instant::now);
	(ORIGIN.elapsed().as_micros() * 90 / 1000) as u32
}

/// Whether this platform can capture system audio with the screen.
pub fn audio_supported() -> bool {
	supported()
}

pub fn supported() -> bool {
	cfg!(any(
		target_os = "macos",
		target_os = "windows",
		target_os = "linux"
	))
}

pub fn sources() -> Result<Vec<Source>, &'static str> {
	#[cfg(target_os = "linux")]
	{
		let mut sources = vec![Source {
			id: SourceId::Portal,
			name: "Choose in the system picker".into(),
			width: 0,
			height: 0,
			refresh_hz: 0,
		}];
		if linux::x11_session() {
			sources.push(Source {
				id: SourceId::X11Desktop,
				name: "Entire X11 desktop · all monitors · no portal".into(),
				width: 0,
				height: 0,
				refresh_hz: 0,
			});
		}
		Ok(sources)
	}
	#[cfg(not(target_os = "linux"))]
	capture::sources()
}

pub struct Worker {
	stop: Arc<AtomicBool>,
	ready: Arc<AtomicBool>,
	preview: Arc<Mutex<Option<image::RgbaImage>>>,
	done: Option<mpsc::Receiver<Result<(), Cow<'static, str>>>>,
	#[cfg(target_os = "linux")]
	status: Arc<Mutex<&'static str>>,
	preview_visible: Arc<AtomicBool>,
	captured: Arc<AtomicBool>,
}

impl Worker {
	pub fn start(
		settings: Settings,
		wake: impl Fn() + Send + 'static,
	) -> Result<(Self, Video), &'static str> {
		if !settings.valid() || !supported() {
			return Err("Screen sharing is unavailable for these settings or this platform");
		}
		let stop = Arc::new(AtomicBool::new(false));
		let ready = Arc::new(AtomicBool::new(false));
		let audio_epoch = Arc::new(AtomicU64::new(0));
		let worker_audio_epoch = audio_epoch.clone();
		let keyframe = Arc::new(AtomicBool::new(true));
		let bitrate = Arc::new(AtomicU32::new(settings.bit_rate()));
		let worker_bitrate = bitrate.clone();
		let preview = Arc::new(Mutex::new(None));
		let worker_preview = preview.clone();
		#[cfg(target_os = "linux")]
		let status = Arc::new(Mutex::new("Choose a screen or window in the system picker"));
		#[cfg(target_os = "linux")]
		let worker_status = status.clone();
		let preview_visible = Arc::new(AtomicBool::new(true));
		let worker_preview_visible = preview_visible.clone();
		let captured = Arc::new(AtomicBool::new(false));
		let worker_captured = captured.clone();
		// A few frames of slack absorbs send jitter without forcing keyframes on every hiccup.
		let (send, frames) = tokio::sync::mpsc::channel(4);
		let (complete, done) = mpsc::sync_channel(1);
		// VA-09: 16 chunks (~160 ms, bounded < 600 KiB) absorbs transient `mashcord-stream` hiccups
		// without silently dropping system audio.
		let (audio_send, audio) = if settings.audio && audio_supported() {
			let (send, receive) = tokio::sync::mpsc::channel(16);
			(Some(send), Some(receive))
		} else {
			(None, None)
		};
		let (worker_stop, worker_ready, worker_keyframe) =
			(stop.clone(), ready.clone(), keyframe.clone());
		let teardown = crate::teardown::Thread::start();
		std::thread::Builder::new()
			.name("screen-encoder".into())
			.spawn(move || {
				// Declared first so it is released last, after the pipeline and encoder.
				let _teardown = teardown;
				// Keeps Windows timer resolution sharp for capture pacing and thread wakeups.
				let _resolution = crate::timer::Resolution::acquire();
				let finished_ready = worker_ready.clone();
				#[cfg(target_os = "linux")]
				let result = linux::run(
					settings,
					worker_stop,
					worker_ready,
					worker_keyframe,
					worker_bitrate,
					send,
					audio_send,
					worker_audio_epoch,
					worker_preview,
					worker_status,
					worker_preview_visible,
					worker_captured,
					&wake,
				)
				.map_err(Cow::Borrowed);
				#[cfg(not(target_os = "linux"))]
				let result = encode_loop(
					settings,
					worker_stop,
					worker_ready,
					worker_keyframe,
					worker_bitrate,
					send,
					audio_send,
					worker_audio_epoch,
					worker_preview,
					worker_preview_visible,
					worker_captured,
					&wake,
				);
				finished_ready.store(false, Ordering::Release);
				// The desktop only shows the latest status, which a later stop overwrites.
				// Name the cause once so a share that ends by itself is never a mystery.
				if crate::diagnostics::enabled() {
					match &result {
						Ok(()) => eprintln!("[MashCord voice Screen] capture_stopped=ok"),
						Err(reason) => {
							eprintln!("[MashCord voice Screen] capture_stopped={reason}")
						}
					}
				}
				let _ = complete.try_send(result);
				wake();
			})
			.map_err(|_| "Could not start screen capture worker")?;
		Ok((
			Self {
				stop,
				ready: ready.clone(),
				preview,
				done: Some(done),
				#[cfg(target_os = "linux")]
				status,
				preview_visible,
				captured,
			},
			Video {
				settings,
				frames,
				ready,
				keyframe,
				bitrate,
				audio,
				audio_epoch,
				replacement: None,
			},
		))
	}

	pub fn set_preview_visible(&self, visible: bool) {
		self.preview_visible.store(visible, Ordering::Release);
	}

	/// True after capture has produced one frame. Linux can be waiting on the system picker before that.
	pub fn captured(&self) -> bool {
		self.captured.load(Ordering::Acquire)
	}

	pub fn capture_status(&self) -> Option<&'static str> {
		#[cfg(target_os = "linux")]
		return self.status.try_lock().ok().map(|status| *status);
		#[cfg(not(target_os = "linux"))]
		None
	}

	/// How the share ended, once it has. The reason is owned because it can carry a Windows
	/// error code that is only known at run time.
	pub fn result(&self) -> Option<Result<(), Cow<'static, str>>> {
		self.done.as_ref()?.try_recv().ok()
	}

	/// One local RGBA image at the captured size, replaced at the chosen frame rate while visible.
	pub fn take_preview(&self) -> Option<image::RgbaImage> {
		self.preview.try_lock().ok()?.take()
	}

	/// Stops the worker and hands over the channel that reports how it ended.
	pub fn shutdown(mut self) -> mpsc::Receiver<Result<(), Cow<'static, str>>> {
		self.done.take().expect("screen worker completion")
	}
}

impl Drop for Worker {
	fn drop(&mut self) {
		self.ready.store(false, Ordering::Release);
		self.stop.store(true, Ordering::Release);
	}
}

/// Windows zero-copy GPU screen-share pipeline: WGC VRAM capture -> `ID3D11VideoProcessor`
/// BGRA->NV12 -> D3D11-aware hardware MFT, with automatic Tier-2 (reusable staging + CPU HW MFT)
/// and Tier-3 (OpenH264) fallback.
#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)] // Media outputs of one explicitly started capture.
fn encode_loop(
	settings: Settings,
	stop: Arc<AtomicBool>,
	ready: Arc<AtomicBool>,
	keyframe: Arc<AtomicBool>,
	bitrate: Arc<AtomicU32>,
	send: tokio::sync::mpsc::Sender<EncodedFrame>,
	audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
	audio_epoch: Arc<AtomicU64>,
	preview: Arc<Mutex<Option<image::RgbaImage>>>,
	preview_visible: Arc<AtomicBool>,
	captured: Arc<AtomicBool>,
	wake: &impl Fn(),
) -> Result<(), Cow<'static, str>> {
	if stop.load(Ordering::Acquire) || send.is_closed() {
		return Ok(());
	}
	let (frame_send, frames) = mpsc::sync_channel::<capture::CapturedFrame>(1);
	let capture_stop = Arc::new(AtomicBool::new(false));
	let mut native = capture::Capture::start(
		settings,
		frame_send,
		audio,
		capture_stop.clone(),
		ready.clone(),
		audio_epoch,
		stop.clone(),
	)?;
	let gpu_ctx = native.gpu_context();

	let mut metrics = crate::diagnostics::Metrics::new(crate::diagnostics::Scope::ScreenVideo);
	let mut encoding: Option<ScreenEncoder> = None;
	let mut standalone_previewer: Option<crate::video_encode::windows::GpuPreviewer> = None;
	let mut staging = capture::StagingReadback::default();
	let mut first_frame_deadline = Some(Instant::now() + Duration::from_secs(15));
	let mut next_preview = Instant::now();
	let mut next_idle_keyframe = Instant::now();
	let mut latest_gpu: Option<capture::GpuFrame> = None;
	let mut latest_cpu: Option<Arc<RawFrame>> = None;
	let mut preview_shown = preview_visible.load(Ordering::Acquire);
	let interval = Duration::from_secs_f64(1.0 / f64::from(settings.fps));

	while !stop.load(Ordering::Acquire) && !send.is_closed() {
		if native.failed() {
			// VA-01: Degrade cleanly to video-only when Windows loopback audio fails; `drop_audio`
			// uses a dedicated audio stop flag and never sets `capture_stop`.
			let _ = native.drop_audio();
		}
		if capture_stop.load(Ordering::Acquire) {
			return Err("The selected screen or window stopped sharing".into());
		}

		let recv_start = metrics.start();
		let incoming = match frames.recv_timeout(Duration::from_millis(100)) {
			Ok(frame) => {
				metrics.finish(crate::diagnostics::Stage::Receive, recv_start);
				Some(frame)
			}
			Err(_) if stop.load(Ordering::Acquire) || send.is_closed() => break,
			Err(mpsc::RecvTimeoutError::Timeout)
				if first_frame_deadline.is_none_or(|deadline| Instant::now() < deadline) =>
			{
				None
			}
			Err(_) => {
				return Err(
					"No screen frames received; check screen recording permission and the selected source"
						.into(),
				);
			}
		};
		if stop.load(Ordering::Acquire) || send.is_closed() {
			break;
		}

		let now = Instant::now();
		let fresh = incoming.is_some();
		let visible = preview_visible.load(Ordering::Acquire);
		let resumed = visible && !preview_shown;
		preview_shown = visible;

		if let Some(captured_frame) = incoming {
			if first_frame_deadline.take().is_some() {
				captured.store(true, Ordering::Release);
			}
			match captured_frame {
				capture::CapturedFrame::Gpu(gpu_frame) => {
					// Dropping the previous `GpuFrame` returns its VRAM slot immediately so WGC
					// can capture the next frame into the 2-slot ring while we encode this one.
					latest_gpu = Some(gpu_frame);
				}
				capture::CapturedFrame::Cpu(raw_frame) => {
					validate_frame(&raw_frame)?;
					latest_gpu = None;
					latest_cpu = Some(Arc::new(raw_frame));
				}
			}
			if !visible {
				if let Ok(mut slot) = preview.try_lock() {
					slot.take();
				}
			} else if resumed || now >= next_preview {
				// F3: GPU-downscaled `<= 640x360` preview ONLY when visible and due (~6 FPS).
				// Zero staging readback occurs when `preview_visible == false`.
				next_preview = now + Duration::from_millis(166);
				if let Some(image) = build_windows_preview(
					latest_gpu.as_ref(),
					latest_cpu.as_ref(),
					encoding.as_mut(),
					&mut standalone_previewer,
					&gpu_ctx,
					&mut staging,
				) {
					if let Ok(mut slot) = preview.try_lock() {
						*slot = Some(image);
					}
					wake();
				}
			}
		} else if resumed {
			// Desktop is static while preview re-opened: generate thumbnail from retained frame.
			next_preview = now + Duration::from_millis(166);
			if let Some(image) = build_windows_preview(
				latest_gpu.as_ref(),
				latest_cpu.as_ref(),
				encoding.as_mut(),
				&mut standalone_previewer,
				&gpu_ctx,
				&mut staging,
			) {
				if let Ok(mut slot) = preview.try_lock() {
					*slot = Some(image);
				}
				wake();
			}
		}

		// Local capture remains available while alone; only secure media is encoded or queued.
		if !ready.load(Ordering::Acquire) {
			encoding = None;
			keyframe.store(true, Ordering::Release);
			metrics.poll(false, 0, !fresh, 0);
			continue;
		}
		let want_keyframe = keyframe.load(Ordering::Acquire);
		let has_picture = latest_gpu.is_some()
			|| latest_cpu.is_some()
			|| encoding
				.as_ref()
				.is_some_and(ScreenEncoder::has_retained_gpu_surface);
		if !has_picture || (!fresh && !want_keyframe) {
			metrics.poll(false, 0, !fresh, 0);
			continue;
		}

		// F5: Capture already paces fresh frames to `settings.fps` (no duplicate second pacer
		// that causes beat-frequency skips). Pace only idle-desktop keyframe re-encodes.
		if fresh {
			next_idle_keyframe = now + interval;
		} else {
			let tolerance = (interval / 3).min(Duration::from_millis(6));
			if now + tolerance < next_idle_keyframe {
				metrics.poll(false, 0, false, 0);
				continue;
			}
			next_idle_keyframe = (next_idle_keyframe + interval).max(now + interval / 2);
		}

		// Drop before encoding while the transport is behind, so the encoder never references
		// a picture the receiver did not get.
		if send.capacity() == 0 {
			metrics.poll(false, 1, false, 0);
			continue;
		}

		let target = bitrate
			.load(Ordering::Acquire)
			.clamp(250_000, settings.bit_rate());
		if encoding.is_none() {
			encoding = Some(ScreenEncoder::new_windows(
				settings,
				target,
				Some(gpu_ctx.clone()),
			)?);
		}
		if encoding
			.as_mut()
			.expect("secure screen encoder")
			.set_bitrate(target)?
		{
			keyframe.store(true, Ordering::Release);
		}

		let force_keyframe = keyframe.swap(false, Ordering::AcqRel);
		let encode_start = metrics.start();
		let enc = encoding.as_mut().expect("secure screen encoder");
		let encoded = if !fresh && force_keyframe && enc.has_retained_gpu_surface() {
			enc.encode_last_gpu_keyframe(latest_gpu.as_ref(), &mut staging, &mut latest_cpu)
		} else if let Some(gpu_frame) = &latest_gpu {
			enc.encode_gpu(gpu_frame, &mut staging, &mut latest_cpu, force_keyframe)
		} else if let Some(cpu_frame) = &latest_cpu {
			enc.encode(cpu_frame, force_keyframe)
		} else {
			metrics.poll(false, 0, true, 0);
			continue;
		};
		metrics.finish(crate::diagnostics::Stage::Encode, encode_start);
		let (data, is_keyframe) = encoded?;
		if force_keyframe && (data.is_empty() || !is_keyframe) {
			keyframe.store(true, Ordering::Release);
		}
		if data.is_empty() {
			metrics.poll(false, 0, false, 0);
			continue;
		}
		if !ready.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
			metrics.poll(false, 0, false, 0);
			continue;
		}
		let frame = EncodedFrame {
			data,
			timestamp: rtp_timestamp(),
			keyframe: is_keyframe,
		};
		let dropped = u64::from(send.try_send(frame).is_err());
		if dropped != 0 {
			keyframe.store(true, Ordering::Release);
		}
		metrics.poll(false, dropped, false, 0);
	}
	capture_stop.store(true, Ordering::Release);
	Ok(())
}

/// Generates a bounded `<= 640x360` RGBA preview image using `ID3D11VideoProcessor` when a GPU
/// frame is available (only reading back ~900 KiB instead of 8–33 MiB), falling back to persistent
/// staging + `preview_frame_scaled` only if the driver lacks `ID3D11VideoProcessor`.
#[cfg(target_os = "windows")]
fn build_windows_preview(
	gpu_frame: Option<&capture::GpuFrame>,
	cpu_frame: Option<&Arc<RawFrame>>,
	encoding: Option<&mut ScreenEncoder>,
	standalone: &mut Option<crate::video_encode::windows::GpuPreviewer>,
	gpu_ctx: &capture::GpuCaptureContext,
	staging: &mut capture::StagingReadback,
) -> Option<image::RgbaImage> {
	if let Some(gpu_frame) = gpu_frame {
		let mut rgba = Vec::new();
		if let Some(enc) = encoding
			&& let Some((w, h)) = enc.preview_gpu_frame(gpu_frame, &mut rgba)
			&& let Some(image) = image::RgbaImage::from_raw(w, h, rgba)
		{
			return Some(image);
		}
		let mut rgba = Vec::new();
		if gpu_ctx.video_support {
			if standalone.is_none() {
				*standalone = crate::video_encode::windows::GpuPreviewer::new(&gpu_ctx.device).ok();
			}
			if let Some(previewer) = standalone.as_mut()
				&& let Ok((w, h)) = previewer.preview_bgra(gpu_frame.texture(), 640, 360, &mut rgba)
				&& let Some(image) = image::RgbaImage::from_raw(w, h, rgba)
			{
				return Some(image);
			}
		}
		// Fallback if the GPU driver has no `ID3D11VideoProcessor`.
		let mut tmp = RawFrame {
			width: 0,
			height: 0,
			stride: 0,
			data: Vec::new(),
		};
		gpu_frame.readback_into(staging, &mut tmp).ok()?;
		return preview_frame_scaled(&tmp).ok();
	}
	cpu_frame.and_then(|raw| preview_frame_scaled(raw).ok())
}

/// Captures, encodes and sends frames until the share stops or capture fails (macOS / non-Windows).
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
#[allow(clippy::too_many_arguments)] // Media outputs of one explicitly started capture.
fn encode_loop(
	settings: Settings,
	stop: Arc<AtomicBool>,
	ready: Arc<AtomicBool>,
	keyframe: Arc<AtomicBool>,
	bitrate: Arc<AtomicU32>,
	send: tokio::sync::mpsc::Sender<EncodedFrame>,
	audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
	audio_epoch: Arc<AtomicU64>,
	preview: Arc<Mutex<Option<image::RgbaImage>>>,
	preview_visible: Arc<AtomicBool>,
	captured: Arc<AtomicBool>,
	wake: &impl Fn(),
) -> Result<(), Cow<'static, str>> {
	if stop.load(Ordering::Acquire) || send.is_closed() {
		return Ok(());
	}
	let (raw_send, raw) = mpsc::sync_channel(1);
	let capture_stop = Arc::new(AtomicBool::new(false));
	// The worker's stop also reaches a pending macOS picker, so call teardown closes it now.
	let _native = capture::Capture::start(
		settings,
		raw_send,
		audio,
		capture_stop.clone(),
		ready.clone(),
		audio_epoch,
		stop.clone(),
	)?;
	let mut encoding = None;
	let mut first_frame_deadline = Some(Instant::now() + Duration::from_secs(15));
	let mut next_frame = Instant::now();
	let mut next_preview = Instant::now();
	let mut latest_frame: Option<RawFrame> = None;
	let mut preview_shown = preview_visible.load(Ordering::Acquire);

	while !stop.load(Ordering::Acquire) && !send.is_closed() {
		if capture_stop.load(Ordering::Acquire) {
			return Err("The selected screen or window stopped sharing".into());
		}
		let frame = match raw.recv_timeout(Duration::from_millis(100)) {
			Ok(frame) => Some(frame),
			Err(_) if stop.load(Ordering::Acquire) || send.is_closed() => break,
			Err(mpsc::RecvTimeoutError::Timeout)
				if first_frame_deadline.is_none_or(|deadline| Instant::now() < deadline) =>
			{
				None
			}
			Err(_) => {
				return Err(
					"No screen frames received; check screen recording permission and the selected source"
						.into(),
				);
			}
		};
		if stop.load(Ordering::Acquire) || send.is_closed() {
			break;
		}
		let now = Instant::now();
		let visible = preview_visible.load(Ordering::Acquire);
		let resumed = visible && !preview_shown;
		preview_shown = visible;
		if let Some(frame) = &frame {
			if first_frame_deadline.take().is_some() {
				captured.store(true, Ordering::Release);
			}
			if !visible {
				if let Ok(mut slot) = preview.try_lock() {
					slot.take();
				}
			} else if resumed || now >= next_preview {
				// Throttle local thumbnail preview to ~6 FPS at <= 640x360 so the UI thread
				// and GPU are not forced to upload textures rapidly while streaming/gaming.
				next_preview = now + Duration::from_millis(166);
				let image = preview_frame_scaled(frame)?;
				if let Ok(mut slot) = preview.try_lock() {
					*slot = Some(image);
				}
				wake();
			}
		} else if resumed && let Some(frame) = &latest_frame {
			// A change-driven capture does not emit again while the picture is still.
			// The encode path already kept that frame.
			next_preview = now + Duration::from_millis(166);
			let image = preview_frame_scaled(frame)?;
			if let Ok(mut slot) = preview.try_lock() {
				*slot = Some(image);
			}
			wake();
		}
		let encode = retain_screen_frame(
			&mut latest_frame,
			frame,
			ready.load(Ordering::Acquire),
			keyframe.load(Ordering::Acquire),
		)?;
		// Local capture remains available while alone; only secure media is encoded or queued.
		if !ready.load(Ordering::Acquire) {
			encoding = None;
			keyframe.store(true, Ordering::Release);
			continue;
		}
		if !encode {
			continue;
		}
		// Pace on an accumulating schedule with a little tolerance: capture timing jitter must
		// not skip every other frame, and a stalled encoder resumes from now instead of bursting.
		let interval = Duration::from_secs_f64(1.0 / f64::from(settings.fps));
		let tolerance = (interval / 3).min(Duration::from_millis(6));
		if now + tolerance < next_frame {
			continue;
		}
		next_frame = (next_frame + interval).max(now + interval / 2);
		// Drop before encoding while the transport is behind, so the encoder never references
		// a picture the receiver did not get.
		if send.capacity() == 0 {
			continue;
		}
		let target = bitrate
			.load(Ordering::Acquire)
			.clamp(250_000, settings.bit_rate());
		if encoding.is_none() {
			encoding = Some(ScreenEncoder::new(settings, target)?);
		}
		if encoding
			.as_mut()
			.expect("secure screen encoder")
			.set_bitrate(target)?
		{
			keyframe.store(true, Ordering::Release);
		}
		// Retain one current source snapshot, never encoded media, for a viewer's keyframe
		// request on an unchanged desktop. VideoToolbox takes packed BGRA at the stream size
		// (ScreenCaptureKit already scales); other encoders convert the source in one pass.
		#[cfg(target_os = "macos")]
		{
			let pixels = fit_frame(
				latest_frame.take().expect("latest screen frame"),
				settings.width,
				settings.height,
			)?;
			latest_frame = Some(RawFrame {
				width: settings.width,
				height: settings.height,
				stride: settings.width as usize * 4,
				data: pixels,
			});
		}
		let force_keyframe = keyframe.swap(false, Ordering::AcqRel);
		let current = Arc::new(latest_frame.take().expect("latest screen frame"));
		let encoded = encoding
			.as_mut()
			.expect("secure screen encoder")
			.encode(&current, force_keyframe);
		latest_frame = Arc::try_unwrap(current).ok();
		let (data, is_keyframe) = encoded?;
		if force_keyframe && (data.is_empty() || !is_keyframe) {
			keyframe.store(true, Ordering::Release);
		}
		if data.is_empty() {
			continue;
		}
		if !ready.load(Ordering::Acquire) || stop.load(Ordering::Acquire) {
			continue;
		}
		let frame = EncodedFrame {
			data,
			timestamp: rtp_timestamp(),
			keyframe: is_keyframe,
		};
		if send.try_send(frame).is_err() {
			keyframe.store(true, Ordering::Release);
		}
	}
	capture_stop.store(true, Ordering::Release);
	Ok(())
}

#[cfg(any(test, not(any(target_os = "linux", target_os = "windows"))))]
fn retain_screen_frame(
	latest: &mut Option<RawFrame>,
	frame: Option<RawFrame>,
	ready: bool,
	keyframe: bool,
) -> Result<bool, &'static str> {
	let fresh = frame.is_some();
	if let Some(frame) = frame {
		validate_frame(&frame)?;
		*latest = Some(frame);
	}
	Ok(ready && latest.is_some() && (fresh || keyframe))
}

/// Screen encoder preferring the platform hardware H.264 encoder (Media Foundation on
/// Windows, VideoToolbox on macOS) and falling back to openh264 when it is unavailable or
/// fails mid-stream.
#[cfg(not(target_os = "linux"))]
struct ScreenEncoder {
	diagnostics: crate::diagnostics::EncoderRegistration,
	software: Option<Encoder>,
	/// Reused I420 picture for openh264.
	i420: Vec<u8>,
	converter: convert::Converter,
	hardware: Option<crate::video_encode::hardware::Encoder>,
	#[cfg(target_os = "windows")]
	gpu_ctx: Option<capture::GpuCaptureContext>,
	/// When to try the zero-copy encoder again after it failed, and how long to wait then.
	#[cfg(target_os = "windows")]
	gpu_retry: (Instant, Duration),
	settings: Settings,
	bitrate: u32,
}

/// First wait before the zero-copy encoder is tried again. A game can starve the GPU for a
/// moment; staying on the CPU for the rest of the share would cost far more.
#[cfg(target_os = "windows")]
const GPU_RETRY: Duration = Duration::from_secs(5);
#[cfg(target_os = "windows")]
const MAX_GPU_RETRY: Duration = Duration::from_secs(120);

#[cfg(not(target_os = "linux"))]
impl ScreenEncoder {
	#[cfg(not(target_os = "windows"))]
	fn new(settings: Settings, bitrate: u32) -> Result<Self, &'static str> {
		let config = crate::video_encode::Config {
			width: settings.width,
			height: settings.height,
			fps: settings.fps,
			bit_rate: bitrate,
			max_bytes: MAX_ENCODED_BYTES,
			profile: crate::video_encode::Profile::Main,
		};
		#[cfg(target_os = "macos")]
		let hardware = crate::video_encode::hardware::Encoder::new(
			config,
			crate::video_encode::SourceFormat::Bgra,
		)
		.ok()
		.filter(|_| crate::options::hardware_video());
		let software = if hardware.is_none() {
			Some(encoder(settings, bitrate)?)
		} else {
			None
		};
		Ok(Self {
			diagnostics: crate::diagnostics::EncoderRegistration::new(true, hardware.is_some()),
			software,
			i420: Vec::new(),
			converter: convert::Converter::default(),
			hardware,
			settings,
			bitrate,
		})
	}

	#[cfg(target_os = "windows")]
	fn new_windows(
		settings: Settings,
		bitrate: u32,
		gpu_ctx: Option<capture::GpuCaptureContext>,
	) -> Result<Self, &'static str> {
		let config = crate::video_encode::Config {
			width: settings.width,
			height: settings.height,
			fps: settings.fps,
			bit_rate: bitrate,
			max_bytes: MAX_ENCODED_BYTES,
			profile: crate::video_encode::Profile::Main,
		};
		let hardware = match &gpu_ctx {
			_ if !crate::options::hardware_video() => None,
			Some(ctx) => crate::video_encode::hardware::Encoder::new_with_d3d11(
				config,
				ctx.device.clone(),
				ctx.manager.clone(),
			)
			.or_else(|_| crate::video_encode::hardware::Encoder::new(config))
			.ok(),
			None => crate::video_encode::hardware::Encoder::new(config).ok(),
		};
		let software = if hardware.is_none() {
			Some(encoder(settings, bitrate)?)
		} else {
			None
		};
		Ok(Self {
			diagnostics: crate::diagnostics::EncoderRegistration::new(true, hardware.is_some()),
			software,
			i420: Vec::new(),
			converter: convert::Converter::default(),
			hardware,
			gpu_ctx,
			gpu_retry: (Instant::now() + GPU_RETRY, GPU_RETRY),
			settings,
			bitrate,
		})
	}

	#[cfg(target_os = "windows")]
	fn has_retained_gpu_surface(&self) -> bool {
		self.hardware
			.as_ref()
			.is_some_and(|hw| hw.is_d3d11() && hw.has_retained_surface())
	}

	#[cfg(target_os = "windows")]
	fn preview_gpu_frame(
		&mut self,
		gpu_frame: &capture::GpuFrame,
		out: &mut Vec<u8>,
	) -> Option<(u32, u32)> {
		self.hardware
			.as_mut()?
			.preview_bgra(gpu_frame.texture(), 640, 360, out)
			.ok()
	}

	fn set_bitrate(&mut self, bitrate: u32) -> Result<bool, &'static str> {
		if self.bitrate == bitrate {
			return Ok(false);
		}
		if self
			.hardware
			.as_mut()
			.is_some_and(|encoder| encoder.set_bitrate(bitrate).is_ok())
		{
			self.bitrate = bitrate;
			return Ok(false);
		}
		if self.hardware.is_none() {
			// OpenH264 exposes no safe runtime bitrate setter, and a restart costs an IDR:
			// follow only large moves so gradual recovery cannot cause a keyframe per second.
			if !software_rate_change(self.bitrate, bitrate) {
				return Ok(false);
			}
			self.software = Some(encoder(self.settings, bitrate)?);
			self.bitrate = bitrate;
		} else {
			// Reopen native encoders that refuse a live rate change at the target rate.
			// Release scarce hardware sessions before requesting their replacement.
			self.hardware = None;
			#[cfg(target_os = "windows")]
			{
				let gpu_ctx = self.gpu_ctx.clone();
				let gpu_retry = self.gpu_retry;
				*self = Self::new_windows(self.settings, bitrate, gpu_ctx)?;
				self.gpu_retry = gpu_retry;
			}
			#[cfg(not(target_os = "windows"))]
			{
				*self = Self::new(self.settings, bitrate)?;
			}
		}
		Ok(true)
	}

	/// Returns to the zero-copy encoder after a failure sent this share to the CPU.
	#[cfg(target_os = "windows")]
	fn restore_gpu(&mut self) -> bool {
		if self.hardware.as_ref().is_some_and(|hw| hw.is_d3d11())
			|| Instant::now() < self.gpu_retry.0
			|| !crate::options::hardware_video()
		{
			return false;
		}
		let wait = (self.gpu_retry.1 * 2).min(MAX_GPU_RETRY);
		self.gpu_retry = (Instant::now() + wait, wait);
		let Some(ctx) = &self.gpu_ctx else {
			return false;
		};
		let config = crate::video_encode::Config {
			width: self.settings.width,
			height: self.settings.height,
			fps: self.settings.fps,
			bit_rate: self.bitrate,
			max_bytes: MAX_ENCODED_BYTES,
			profile: crate::video_encode::Profile::Main,
		};
		let Ok(encoder) = crate::video_encode::hardware::Encoder::new_with_d3d11(
			config,
			ctx.device.clone(),
			ctx.manager.clone(),
		) else {
			return false;
		};
		if !encoder.is_d3d11() {
			return false;
		}
		self.hardware = Some(encoder);
		self.software = None;
		self.diagnostics.set(Some(true));
		true
	}

	/// Tier-1 zero-copy GPU encode (`ID3D11VideoProcessor` BGRA->NV12 -> HW MFT), falling back
	/// cleanly to Tier 2 (persistent staging readback + CPU HW MFT) or Tier 3 (OpenH264) on error.
	#[cfg(target_os = "windows")]
	fn encode_gpu(
		&mut self,
		gpu_frame: &capture::GpuFrame,
		staging: &mut capture::StagingReadback,
		cpu_scratch: &mut Option<Arc<RawFrame>>,
		force_keyframe: bool,
	) -> Result<(Vec<u8>, bool), &'static str> {
		let mut fallback_force = force_keyframe;
		if self.restore_gpu() {
			fallback_force = true;
		}
		let force_keyframe = fallback_force;
		if let Some(hardware) = self.hardware.as_mut()
			&& hardware.is_d3d11()
		{
			if let Ok(encoded) = hardware.encode_texture(
				gpu_frame.texture(),
				gpu_frame.width(),
				gpu_frame.height(),
				force_keyframe,
			) {
				return Ok(encoded);
			}
			// Mid-stream zero-copy GPU failure: drop D3D11 MFT and try CPU HW MFT or OpenH264
			// starting from an IDR so viewers resynchronize immediately.
			self.hardware = None;
			self.diagnostics.set(None);
			self.gpu_retry.0 = Instant::now() + self.gpu_retry.1;
			let config = crate::video_encode::Config {
				width: self.settings.width,
				height: self.settings.height,
				fps: self.settings.fps,
				bit_rate: self.bitrate,
				max_bytes: MAX_ENCODED_BYTES,
				profile: crate::video_encode::Profile::Main,
			};
			if let Ok(cpu_hw) = crate::video_encode::hardware::Encoder::new(config) {
				self.hardware = Some(cpu_hw);
				self.diagnostics.set(Some(true));
			} else {
				self.software = Some(encoder(self.settings, self.bitrate)?);
				self.diagnostics.set(Some(false));
			}
			fallback_force = true;
		}
		let raw = readback_reused(gpu_frame, staging, cpu_scratch)?;
		self.encode(raw, fallback_force)
	}

	/// Idle-desktop keyframe re-encode directly from the retained VRAM NV12 surface.
	#[cfg(target_os = "windows")]
	fn encode_last_gpu_keyframe(
		&mut self,
		latest_gpu: Option<&capture::GpuFrame>,
		staging: &mut capture::StagingReadback,
		cpu_scratch: &mut Option<Arc<RawFrame>>,
	) -> Result<(Vec<u8>, bool), &'static str> {
		if let Some(hardware) = self.hardware.as_mut()
			&& hardware.is_d3d11()
			&& let Ok(encoded) = hardware.encode_last_keyframe()
		{
			return Ok(encoded);
		}
		if let Some(gpu_frame) = latest_gpu {
			return self.encode_gpu(gpu_frame, staging, cpu_scratch, true);
		}
		Err("Screen video encoding failed")
	}

	fn encode(
		&mut self,
		frame: &Arc<RawFrame>,
		force_keyframe: bool,
	) -> Result<(Vec<u8>, bool), &'static str> {
		let (width, height) = (self.settings.width as usize, self.settings.height as usize);
		let mut software_force = force_keyframe;
		if let Some(hardware) = self.hardware.as_mut() {
			#[cfg(target_os = "macos")]
			let encoded = hardware.encode(&frame.data, (width, height), force_keyframe);
			#[cfg(target_os = "windows")]
			let encoded = {
				let converter = &mut self.converter;
				hardware.encode_with(width * height * 3 / 2, force_keyframe, |picture| {
					converter.convert(frame, width, height, convert::Chroma::Interleaved, picture)
				})
			};
			if let Ok(encoded) = encoded {
				return Ok(encoded);
			}
			// The viewer must restart from a keyframe once the software encoder takes over.
			self.hardware = None;
			self.diagnostics.set(None);
			self.software = Some(encoder(self.settings, self.bitrate)?);
			self.diagnostics.set(Some(false));
			software_force = true;
		}
		self.i420.resize(width * height * 3 / 2, 0);
		self.converter.convert(
			frame,
			width,
			height,
			convert::Chroma::Planar,
			&mut self.i420,
		)?;
		let (y, chroma) = self.i420.split_at(width * height);
		let (u, v) = chroma.split_at(width * height / 4);
		encode_yuv(
			self.software.as_mut().expect("software screen encoder"),
			&openh264::formats::YUVSlices::new(
				(y, u, v),
				(width, height),
				(width, width / 2, width / 2),
			),
			software_force,
		)
	}
}

/// Reads back a `GpuFrame` into a reused `Arc<RawFrame>` slot via one persistent staging texture
/// (zero per-frame `Vec` or `Arc` allocation when falling back to Tier 2/3).
#[cfg(target_os = "windows")]
fn readback_reused<'a>(
	gpu_frame: &capture::GpuFrame,
	staging: &mut capture::StagingReadback,
	slot: &'a mut Option<Arc<RawFrame>>,
) -> Result<&'a Arc<RawFrame>, &'static str> {
	let reused = if let Some(arc) = slot.as_mut()
		&& let Some(raw) = Arc::get_mut(arc)
	{
		gpu_frame.readback_into(staging, raw)?;
		true
	} else {
		false
	};
	if !reused {
		let mut raw = RawFrame {
			width: 0,
			height: 0,
			stride: 0,
			data: Vec::new(),
		};
		gpu_frame.readback_into(staging, &mut raw)?;
		*slot = Some(Arc::new(raw));
	}
	Ok(slot.as_ref().expect("populated CPU frame"))
}

/// Whether a software encoder should restart for a new transport target.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub(crate) fn software_rate_change(current: u32, target: u32) -> bool {
	// Always honor congestion cuts of at least 15%; grow in 25% steps.
	u64::from(target) * 100 <= u64::from(current) * 85
		|| u64::from(target) * 100 >= u64::from(current) * 125
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn i420_to_nv12(
	y: &[u8],
	u: &[u8],
	v: &[u8],
	output: &mut [u8],
) -> Result<(), &'static str> {
	if u.len() != v.len() || y.len() != u.len() * 4 || output.len() != y.len() + u.len() + v.len() {
		return Err("Invalid screen encoder color planes");
	}
	output[..y.len()].copy_from_slice(y);
	for (pair, (&u, &v)) in output[y.len()..]
		.as_chunks_mut::<2>()
		.0
		.iter_mut()
		.zip(u.iter().zip(v))
	{
		pair.copy_from_slice(&[u, v]);
	}
	Ok(())
}

pub(super) fn encoder(settings: Settings, bitrate: u32) -> Result<Encoder, &'static str> {
	let config = EncoderConfig::new()
		.bitrate(BitRate::from_bps(
			bitrate.clamp(250_000, settings.bit_rate()),
		))
		.max_frame_rate(FrameRate::from_hz(settings.fps as f32))
		.usage_type(UsageType::ScreenContentRealTime)
		.rate_control_mode(RateControlMode::Bitrate)
		.complexity(Complexity::Low)
		.num_threads(encoder_threads())
		.intra_frame_period(IntraFramePeriod::from_num_frames(settings.fps * 4));
	Encoder::with_api_config(OpenH264API::from_source(), config)
		.map_err(|_| "Screen video encoder is unavailable")
}

fn encoder_threads() -> u16 {
	std::thread::available_parallelism().map_or(2, |count| count.get().clamp(2, 4) as u16)
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn encode_pixels(
	encoder: &mut Encoder,
	yuv: &mut YUVBuffer,
	pixels: &[u8],
	dimensions: (usize, usize),
	force_keyframe: bool,
) -> Result<(Vec<u8>, bool), &'static str> {
	yuv.read_bgra8(BgraSliceU8::new(pixels, dimensions));
	encode_yuv(encoder, yuv, force_keyframe)
}

fn encode_yuv(
	encoder: &mut Encoder,
	yuv: &impl YUVSource,
	force_keyframe: bool,
) -> Result<(Vec<u8>, bool), &'static str> {
	if force_keyframe {
		encoder.force_intra_frame();
	}
	let encoded = encoder
		.encode(yuv)
		.map_err(|_| "Screen video encoding failed")?;
	let is_keyframe = matches!(encoded.frame_type(), FrameType::IDR);
	let mut encoded_len = 0usize;
	for layer_index in 0..encoded.num_layers() {
		let layer = encoded
			.layer(layer_index)
			.ok_or("Screen video encoder returned an invalid layer")?;
		for nal_index in 0..layer.nal_count() {
			encoded_len = encoded_len
				.checked_add(
					layer
						.nal_unit(nal_index)
						.ok_or("Screen video encoder returned an invalid NAL")?
						.len(),
				)
				.filter(|length| *length <= MAX_ENCODED_BYTES)
				.ok_or("Encoded screen frame exceeds the sharing limit; choose a lower quality")?;
		}
	}
	let mut data = Vec::with_capacity(encoded_len);
	encoded.write_vec(&mut data);
	Ok((data, is_keyframe))
}

fn validate_frame(frame: &RawFrame) -> Result<(usize, usize), &'static str> {
	let row_bytes = (frame.width as usize)
		.checked_mul(4)
		.ok_or("Screen capture returned an unsupported frame size")?;
	let required = frame
		.stride
		.checked_mul(frame.height as usize)
		.ok_or("Screen capture returned an unsupported frame size")?;
	if frame.width == 0
		|| frame.height == 0
		|| frame.width > 3840
		|| frame.height > 2160
		|| frame.data.len() > MAX_RAW_BYTES
		|| frame.stride < row_bytes
		|| required > frame.data.len()
	{
		return Err("Screen capture returned an unsupported frame size");
	}

	Ok((row_bytes, required))
}

#[cfg_attr(not(test), allow(dead_code))]
pub(super) fn preview_frame(frame: &RawFrame) -> Result<image::RgbaImage, &'static str> {
	let (row_bytes, _) = validate_frame(frame)?;
	let mut image = image::RgbaImage::new(frame.width, frame.height);
	for (y, row) in image.chunks_mut(frame.width as usize * 4).enumerate() {
		let start = y * frame.stride;
		let (dst_pixels, _) = row.as_chunks_mut::<4>();
		let (src_pixels, _) = frame.data[start..start + row_bytes].as_chunks::<4>();
		for (dst, src) in dst_pixels.iter_mut().zip(src_pixels) {
			*dst = [src[2], src[1], src[0], 255];
		}
	}
	Ok(image)
}

#[cfg(any(test, not(target_os = "linux")))]
fn preview_frame_scaled(frame: &RawFrame) -> Result<image::RgbaImage, &'static str> {
	let _ = validate_frame(frame)?;
	let step = ((frame.width.div_ceil(640)).max(frame.height.div_ceil(360))).max(1);
	if step == 1 {
		return preview_frame(frame);
	}
	let step_x = step.min(frame.width) as usize;
	let step_y = step.min(frame.height) as usize;
	let dst_w = frame.width / step_x as u32;
	let dst_h = frame.height / step_y as u32;
	let mut image = image::RgbaImage::new(dst_w, dst_h);
	// Fast 2x2 corner-average within each cell avoids scanning all 36 pixels per thumbnail pixel
	// on 4K sources while keeping preview text legible on the small local tile.
	let dx_off = (step_x / 2) * 4;
	let dy_off = (step_y / 2) * frame.stride;
	for (dy, row) in image.chunks_mut(dst_w as usize * 4).enumerate() {
		let y_base = dy * step_y * frame.stride;
		let src_row0 = &frame.data[y_base..];
		let src_row1 = &frame.data[y_base + dy_off..];
		let (dst_pixels, _) = row.as_chunks_mut::<4>();
		for (dx, dst) in dst_pixels.iter_mut().enumerate() {
			let x0 = dx * step_x * 4;
			let x1 = x0 + dx_off;
			let b = (u16::from(src_row0[x0])
				+ u16::from(src_row0[x1])
				+ u16::from(src_row1[x0])
				+ u16::from(src_row1[x1])
				+ 2) >> 2;
			let g = (u16::from(src_row0[x0 + 1])
				+ u16::from(src_row0[x1 + 1])
				+ u16::from(src_row1[x0 + 1])
				+ u16::from(src_row1[x1 + 1])
				+ 2) >> 2;
			let r = (u16::from(src_row0[x0 + 2])
				+ u16::from(src_row0[x1 + 2])
				+ u16::from(src_row1[x0 + 2])
				+ u16::from(src_row1[x1 + 2])
				+ 2) >> 2;
			*dst = [r as u8, g as u8, b as u8, 255];
		}
	}
	Ok(image)
}

#[cfg(any(test, target_os = "macos"))]
fn fit_frame(frame: RawFrame, width: u32, height: u32) -> Result<Vec<u8>, &'static str> {
	let (row_bytes, required) = validate_frame(&frame)?;

	let mut packed = if frame.stride == row_bytes {
		frame.data
	} else {
		let mut packed = Vec::with_capacity(row_bytes * frame.height as usize);
		for row in frame.data[..required].chunks_exact(frame.stride) {
			packed.extend_from_slice(&row[..row_bytes]);
		}
		packed
	};
	packed.truncate(row_bytes * frame.height as usize);
	if frame.width == width && frame.height == height {
		return Ok(packed);
	}
	let image = image::RgbaImage::from_raw(frame.width, frame.height, packed)
		.ok_or("Invalid screen frame")?;
	let scale = (f64::from(width) / f64::from(frame.width))
		.min(f64::from(height) / f64::from(frame.height));
	let (scaled_width, scaled_height) = (
		(f64::from(frame.width) * scale).round().max(1.0) as u32,
		(f64::from(frame.height) * scale).round().max(1.0) as u32,
	);
	let scaled = image::imageops::resize(
		&image,
		scaled_width,
		scaled_height,
		image::imageops::FilterType::Triangle,
	);
	let mut output = image::RgbaImage::new(width, height);
	image::imageops::replace(
		&mut output,
		&scaled,
		i64::from((width - scaled_width) / 2),
		i64::from((height - scaled_height) / 2),
	);
	Ok(output.into_raw())
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn idle_screen_keyframe_uses_latest_snapshot_only_when_ready() {
		let frame = |value| RawFrame {
			width: 2,
			height: 2,
			stride: 8,
			data: vec![value; 16],
		};
		let mut latest = None;
		assert!(!retain_screen_frame(&mut latest, None, true, true).unwrap());
		assert!(retain_screen_frame(&mut latest, Some(frame(1)), true, false).unwrap());
		assert!(!retain_screen_frame(&mut latest, None, true, false).unwrap());
		assert!(retain_screen_frame(&mut latest, None, true, true).unwrap());
		// A security pause keeps tracking the source without encoding. Its newest snapshot
		// can be freshly encoded after readiness, even if no further capture event arrives.
		assert!(!retain_screen_frame(&mut latest, Some(frame(2)), false, true).unwrap());
		assert!(!retain_screen_frame(&mut latest, None, false, true).unwrap());
		assert!(retain_screen_frame(&mut latest, None, true, true).unwrap());
		assert_eq!(latest.as_ref().unwrap().data, vec![2; 16]);
		let mut oversized = frame(3);
		oversized.width = 3841;
		assert!(retain_screen_frame(&mut latest, Some(oversized), true, true).is_err());
		assert_eq!(latest.unwrap().data, vec![2; 16]);
	}

	#[test]
	fn local_preview_is_bounded_and_converts_padded_bgra_without_media_readiness() {
		let preview = preview_frame(&RawFrame {
			width: 1,
			height: 2,
			stride: 8,
			data: vec![1, 2, 3, 0, 9, 9, 9, 9, 4, 5, 6, 0, 9, 9, 9, 9],
		})
		.unwrap();
		assert_eq!(preview.as_raw(), &[3, 2, 1, 255, 6, 5, 4, 255]);
		let worker = Worker {
			stop: Arc::new(AtomicBool::new(false)),
			ready: Arc::new(AtomicBool::new(false)),
			preview: Arc::new(Mutex::new(Some(preview))),
			done: None,
			#[cfg(target_os = "linux")]
			status: Arc::new(Mutex::new("")),
			preview_visible: Arc::new(AtomicBool::new(true)),
			captured: Arc::new(AtomicBool::new(false)),
		};
		assert!(worker.take_preview().is_some());
		assert!(worker.take_preview().is_none());
		assert!(!worker.ready.load(Ordering::Acquire));
		for (width, height) in [(3840, 2160), (2, 2160), (3840, 2)] {
			let frame = RawFrame {
				width,
				height,
				stride: width as usize * 4,
				data: vec![0; width as usize * height as usize * 4],
			};
			let preview = preview_frame(&frame).unwrap();
			assert_eq!((preview.width(), preview.height()), (width, height));
			assert_eq!(preview.as_raw().len(), width as usize * height as usize * 4);
			let scaled = preview_frame_scaled(&frame).unwrap();
			assert!(scaled.width() >= 1 && scaled.width() <= 640);
			assert!(scaled.height() >= 1 && scaled.height() <= 360);
		}
		assert!(
			preview_frame(&RawFrame {
				width: 2,
				height: 2,
				stride: 4,
				data: vec![0; 8],
			})
			.is_err()
		);
	}

	#[test]
	fn synthetic_frame_is_bounded_and_encodes_a_keyframe() {
		let frame = RawFrame {
			width: 2,
			height: 2,
			stride: 12,
			data: vec![255; 24],
		};
		let pixels = fit_frame(frame, 1280, 720).unwrap();
		assert_eq!(pixels.len(), 1280 * 720 * 4);

		let settings = Settings {
			source: SourceId::Display(1),
			width: 1280,
			height: 720,
			fps: 30,
			cursor: true,
			audio: false,
		};
		let mut encoder = encoder(settings, settings.bit_rate()).unwrap();
		let mut yuv = YUVBuffer::new(1280, 720);
		let (encoded, keyframe) =
			encode_pixels(&mut encoder, &mut yuv, &pixels, (1280, 720), true).unwrap();
		assert!(keyframe);
		assert!(!encoded.is_empty() && encoded.len() <= MAX_ENCODED_BYTES);
		assert!(encoded.windows(5).any(|nal| nal == [0, 0, 0, 1, 0x65]));

		assert!(
			fit_frame(
				RawFrame {
					width: 2,
					height: 2,
					stride: 4,
					data: vec![0; 8],
				},
				1280,
				720,
			)
			.is_err()
		);
	}

	#[test]
	fn interleaves_i420_chroma_for_windows_nv12() {
		let mut nv12 = [0; 12];
		i420_to_nv12(&[1, 2, 3, 4, 5, 6, 7, 8], &[9, 10], &[11, 12], &mut nv12).unwrap();
		assert_eq!(nv12, [1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 10, 12]);
		assert!(i420_to_nv12(&[0; 4], &[0; 2], &[0; 2], &mut [0; 8]).is_err());
	}
}
