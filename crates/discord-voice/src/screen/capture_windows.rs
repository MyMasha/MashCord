//! Native Windows Graphics Capture (WGC) zero-copy GPU capture on `windows 0.61.3`.
//!
//! `windows-capture` is retained strictly for `Monitor::enumerate()` and `Window::enumerate()`.
//! All D3D11 device creation, WGC capture sessions, and VRAM frame-pool management run directly on
//! `windows 0.61.3` so the capture `ID3D11Device` and `IMFDXGIDeviceManager` are shared zero-copy
//! with Media Foundation hardware encoding (`video_encode::windows`).

use super::{
	MAX_FRAME_HEIGHT, MAX_FRAME_WIDTH, MAX_RAW_BYTES, MAX_SOURCE_HEIGHT, MAX_SOURCE_WIDTH,
	MAX_SOURCES, bounded_name,
};
use crate::screen::{AudioChunk, RawFrame, Settings as CaptureSettings, Source, SourceId};
use std::{
	borrow::Cow,
	marker::PhantomData,
	rc::Rc,
	sync::{
		Arc, Mutex, PoisonError,
		atomic::{AtomicBool, AtomicU64, Ordering},
		mpsc::SyncSender,
	},
	time::{Duration, Instant},
};
use windows::{
	Foundation::{TimeSpan, TypedEventHandler},
	Graphics::{
		Capture::{
			Direct3D11CaptureFrame, Direct3D11CaptureFramePool, GraphicsCaptureAccess,
			GraphicsCaptureAccessKind, GraphicsCaptureItem, GraphicsCaptureSession,
		},
		DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
	},
	Security::Authorization::AppCapabilityAccess::AppCapabilityAccessStatus,
	Win32::{
		Foundation::{HMODULE, HWND},
		Graphics::{
			Direct3D::D3D_DRIVER_TYPE_HARDWARE,
			Direct3D10::ID3D10Multithread,
			Direct3D11::{
				D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_BOX,
				D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
				D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
				D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING,
				D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Multithread,
				ID3D11Texture2D,
			},
			Dxgi::{
				Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC},
				IDXGIDevice,
			},
			Gdi::HMONITOR,
		},
		Media::MediaFoundation::{
			IMFDXGIDeviceManager, MF_VERSION, MFCreateDXGIDeviceManager, MFSTARTUP_NOSOCKET,
			MFShutdown, MFStartup,
		},
		System::WinRT::{
			Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
			Graphics::Capture::IGraphicsCaptureItemInterop,
			RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
		},
	},
	core::{IInspectable, Interface, factory},
};
use windows_capture::{monitor::Monitor, window::Window};
use windows_future::AsyncStatus;

#[path = "audio_windows.rs"]
mod audio;

/// Maximum number of recycled BGRA capture textures resident in VRAM at once.
const MAX_CAPTURE_VRAM_SLOTS: usize = 3;
/// Total VRAM byte budget for the recycled BGRA capture texture pool (3x 4K BGRA = ~95 MiB).
const MAX_CAPTURE_VRAM_BYTES: usize = MAX_RAW_BYTES * MAX_CAPTURE_VRAM_SLOTS;
/// Consecutive transient capture errors before aborting the share.
const MAX_CONSECUTIVE_CAPTURE_ERRORS: u32 = 60;
/// `E_ACCESSDENIED`; Windows 11's "Screenshots and screen recording" privacy setting returns it.
const ACCESS_DENIED: u32 = 0x8007_0005;
/// Windows 11 blocks programmatic capture for applications the owner has not allowed.
const DENIED: &str = "Windows blocked screen capture for this app; allow it in Settings, Privacy & security, Screenshots and screen recording";
/// How often a pending consent wait checks whether the share was cancelled.
const CONSENT_POLL: Duration = Duration::from_millis(50);

fn monitor_id(monitor: &Monitor) -> u64 {
	u64::try_from(monitor.as_raw_hmonitor() as usize).unwrap_or(0)
}

fn window_id(window: &Window) -> u64 {
	u64::try_from(window.as_raw_hwnd() as usize).unwrap_or(0)
}

pub(crate) fn sources() -> Result<Vec<Source>, &'static str> {
	let mut sources = Vec::with_capacity(MAX_SOURCES);
	for monitor in Monitor::enumerate().map_err(|_| "Displays could not be enumerated")? {
		let (Ok(width), Ok(height)) = (monitor.width(), monitor.height()) else {
			continue;
		};
		if width == 0 || height == 0 || width > MAX_SOURCE_WIDTH || height > MAX_SOURCE_HEIGHT {
			continue;
		}
		let name = monitor
			.name()
			.or_else(|_| monitor.device_string())
			.unwrap_or_else(|_| "Display".to_owned());
		sources.push(Source {
			id: SourceId::Display(monitor_id(&monitor)),
			name: bounded_name(name),
			width,
			height,
			refresh_hz: monitor.refresh_rate().unwrap_or(0),
		});
		if sources.len() == MAX_SOURCES {
			return Ok(sources);
		}
	}

	for window in Window::enumerate().map_err(|_| "Windows could not be enumerated")? {
		let Ok(title) = window.title() else {
			continue;
		};
		let (Ok(width), Ok(height)) = (window.width(), window.height()) else {
			continue;
		};
		let (Ok(width), Ok(height)) = (u32::try_from(width), u32::try_from(height)) else {
			continue;
		};
		if title.trim().is_empty()
			|| width == 0
			|| height == 0
			|| width > MAX_SOURCE_WIDTH
			|| height > MAX_SOURCE_HEIGHT
		{
			continue;
		}
		sources.push(Source {
			id: SourceId::Window(window_id(&window)),
			name: bounded_name(title),
			width,
			height,
			refresh_hz: window
				.monitor()
				.and_then(|monitor| monitor.refresh_rate().ok())
				.unwrap_or(0),
		});
		if sources.len() == MAX_SOURCES {
			break;
		}
	}
	Ok(sources)
}

/// Shared D3D11 device and Media Foundation DXGI device manager owned by capture and handed
/// zero-copy to `video_encode::windows::Encoder::new_with_d3d11`.
#[derive(Clone)]
pub(crate) struct GpuCaptureContext {
	pub(crate) device: ID3D11Device,
	#[allow(dead_code)]
	pub(crate) context: ID3D11DeviceContext,
	pub(crate) manager: IMFDXGIDeviceManager,
	pub(crate) video_support: bool,
}

/// Frame emitted by Windows capture. The happy path always emits `Gpu` with zero staging
/// allocations or PCIe readbacks.
pub(crate) enum CapturedFrame {
	Gpu(GpuFrame),
	#[allow(dead_code)]
	Cpu(RawFrame),
}

struct PooledTexture {
	texture: ID3D11Texture2D,
	width: u32,
	height: u32,
}

struct TexturePool {
	idle: Vec<PooledTexture>,
	live: usize,
}

impl TexturePool {
	fn new() -> Self {
		Self {
			idle: Vec::with_capacity(MAX_CAPTURE_VRAM_SLOTS),
			live: 0,
		}
	}

	fn idle_bytes(&self) -> usize {
		self.idle
			.iter()
			.map(|slot| slot.width as usize * slot.height as usize * 4)
			.sum()
	}

	/// Acquires a recycled VRAM BGRA texture matching `(width, height)`, allocating at most
	/// `MAX_CAPTURE_VRAM_SLOTS` concurrent textures. Returns `Ok(None)` when all slots are leased.
	fn acquire(
		pool: &Arc<Mutex<Self>>,
		device: &ID3D11Device,
		width: u32,
		height: u32,
	) -> Result<Option<ID3D11Texture2D>, &'static str> {
		let Some(tex_bytes) = (width as usize)
			.checked_mul(height as usize)
			.and_then(|pixels| pixels.checked_mul(4))
		else {
			return Err("Captured frame dimensions are invalid");
		};
		if width == 0
			|| height == 0
			|| width > MAX_FRAME_WIDTH
			|| height > MAX_FRAME_HEIGHT
			|| tex_bytes > MAX_RAW_BYTES
		{
			return Err("Captured frame exceeds the 4K limit");
		}
		{
			let mut state = pool.lock().unwrap_or_else(PoisonError::into_inner);
			if let Some(pos) = state
				.idle
				.iter()
				.position(|slot| slot.width == width && slot.height == height)
			{
				let slot = state.idle.swap_remove(pos);
				state.live += 1;
				return Ok(Some(slot.texture));
			}
			if state.live >= MAX_CAPTURE_VRAM_SLOTS {
				return Ok(None);
			}
			// Drop one mismatched idle texture before reserving the new slot so idle+live stays bounded.
			let _ = state.idle.pop();
			state.live += 1;
		}
		match create_vram_bgra_texture(device, width, height) {
			Ok(texture) => Ok(Some(texture)),
			Err(err) => {
				let mut state = pool.lock().unwrap_or_else(PoisonError::into_inner);
				state.live = state.live.saturating_sub(1);
				Err(err)
			}
		}
	}

	fn release(&mut self, texture: ID3D11Texture2D, width: u32, height: u32) {
		self.live = self.live.saturating_sub(1);
		let tex_bytes = width as usize * height as usize * 4;
		if self.idle.len() < MAX_CAPTURE_VRAM_SLOTS
			&& self.idle_bytes().saturating_add(tex_bytes) <= MAX_CAPTURE_VRAM_BYTES
		{
			self.idle.push(PooledTexture {
				texture,
				width,
				height,
			});
		}
	}
}

/// GPU-resident BGRA capture frame backed by a bounded recycled VRAM texture ring.
/// Dropping `GpuFrame` returns its VRAM texture slot to the pool automatically.
pub(crate) struct GpuFrame {
	texture: Option<ID3D11Texture2D>,
	width: u32,
	height: u32,
	captured_at: Instant,
	pool: Arc<Mutex<TexturePool>>,
	device: ID3D11Device,
	context: ID3D11DeviceContext,
}

impl GpuFrame {
	pub(crate) fn texture(&self) -> &ID3D11Texture2D {
		self.texture.as_ref().expect("live GPU frame texture")
	}

	pub(crate) fn width(&self) -> u32 {
		self.width
	}

	pub(crate) fn height(&self) -> u32 {
		self.height
	}

	#[allow(dead_code)]
	pub(crate) fn captured_at(&self) -> Instant {
		self.captured_at
	}

	/// CPU fallback readback using ONE persistent reusable `D3D11_USAGE_STAGING` texture
	/// (recreated only on dimension change, never per frame). Never called on the D3D11 HW MFT
	/// zero-copy path.
	pub(crate) fn readback_into(
		&self,
		staging: &mut StagingReadback,
		out: &mut RawFrame,
	) -> Result<(), &'static str> {
		let (width, height) = (self.width, self.height);
		let Some(row_bytes) = (width as usize).checked_mul(4) else {
			return Err("Captured frame dimensions are invalid");
		};
		let Some(data_len) = row_bytes.checked_mul(height as usize) else {
			return Err("Captured frame dimensions are invalid");
		};
		if width == 0
			|| height == 0
			|| width > MAX_FRAME_WIDTH
			|| height > MAX_FRAME_HEIGHT
			|| data_len > MAX_RAW_BYTES
		{
			return Err("Captured frame exceeds the 4K limit");
		}
		let staging_tex = staging.prepare(&self.device, width, height)?;
		let src_tex = self.texture();
		// SAFETY: Both textures belong to the same multithread-protected `ID3D11Device` and have
		// identical dimensions/format (`DXGI_FORMAT_B8G8R8A8_UNORM`). `Map` is unconditionally
		// paired with `Unmap`, and slice bounds are validated against `MAX_RAW_BYTES`.
		#[allow(unsafe_code)]
		unsafe {
			self.context.CopyResource(staging_tex, src_tex);
			let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
			self.context
				.Map(staging_tex, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
				.map_err(|_| "Captured GPU frame could not be mapped")?;
			let pitch = mapped.RowPitch as usize;
			let total = pitch.checked_mul(height as usize);
			let copy_result = if mapped.pData.is_null()
				|| pitch < row_bytes
				|| total.is_none_or(|bytes| bytes > MAX_RAW_BYTES)
			{
				Err("Captured frame stride exceeds the 4K limit")
			} else {
				let total = total.expect("validated total bytes");
				let source = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total);
				out.data.clear();
				if out.data.capacity() < data_len {
					out.data.reserve_exact(data_len);
				}
				if pitch == row_bytes {
					out.data.extend_from_slice(&source[..data_len]);
				} else {
					for row in source.chunks_exact(pitch).take(height as usize) {
						out.data.extend_from_slice(&row[..row_bytes]);
					}
				}
				out.width = width;
				out.height = height;
				out.stride = row_bytes;
				Ok(())
			};
			self.context.Unmap(staging_tex, 0);
			copy_result
		}
	}
}

impl Drop for GpuFrame {
	fn drop(&mut self) {
		if let Some(texture) = self.texture.take() {
			let mut pool = self.pool.lock().unwrap_or_else(PoisonError::into_inner);
			pool.release(texture, self.width, self.height);
		}
	}
}

/// Single persistent reusable `D3D11_USAGE_STAGING` (`D3D11_CPU_ACCESS_READ`) texture for Tier-2 /
/// OpenH264 CPU fallback readbacks. Lazily created only if fallback is actually entered.
#[derive(Default)]
pub(crate) struct StagingReadback {
	surface: Option<(ID3D11Texture2D, u32, u32)>,
}

impl StagingReadback {
	fn prepare(
		&mut self,
		device: &ID3D11Device,
		width: u32,
		height: u32,
	) -> Result<&ID3D11Texture2D, &'static str> {
		let needs_create = self
			.surface
			.as_ref()
			.is_none_or(|(_, w, h)| *w != width || *h != height);
		if needs_create {
			let desc = D3D11_TEXTURE2D_DESC {
				Width: width,
				Height: height,
				MipLevels: 1,
				ArraySize: 1,
				Format: DXGI_FORMAT_B8G8R8A8_UNORM,
				SampleDesc: DXGI_SAMPLE_DESC {
					Count: 1,
					Quality: 0,
				},
				Usage: D3D11_USAGE_STAGING,
				BindFlags: 0,
				CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
				MiscFlags: 0,
			};
			let mut texture: Option<ID3D11Texture2D> = None;
			// SAFETY: Valid D3D11 device and fully initialized staging texture descriptor.
			#[allow(unsafe_code)]
			unsafe {
				device
					.CreateTexture2D(&desc, None, Some(&mut texture))
					.map_err(|_| "Could not create staging texture for fallback readback")?;
			}
			let texture =
				texture.ok_or("Could not create staging texture for fallback readback")?;
			self.surface = Some((texture, width, height));
		}
		Ok(&self.surface.as_ref().expect("prepared staging surface").0)
	}
}

/// Balanced WinRT + Media Foundation lifetime guard on the screen-encoder worker thread.
struct WinRtRuntime {
	ro_initialized: bool,
	mf_started: bool,
	_not_send: PhantomData<Rc<()>>,
}

impl WinRtRuntime {
	fn open() -> Result<Self, &'static str> {
		// SAFETY: Initializes WinRT MTA and Media Foundation on the owning worker thread; Drop
		// balances whichever calls succeeded after all COM/WinRT fields release.
		#[allow(unsafe_code)]
		unsafe {
			let ro_initialized = RoInitialize(RO_INIT_MULTITHREADED).is_ok();
			let mf_started = MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).is_ok();
			if !mf_started {
				if ro_initialized {
					RoUninitialize();
				}
				return Err("Windows media runtime could not start");
			}
			Ok(Self {
				ro_initialized,
				mf_started,
				_not_send: PhantomData,
			})
		}
	}
}

impl Drop for WinRtRuntime {
	fn drop(&mut self) {
		// SAFETY: Balanced with `WinRtRuntime::open` on the same owning thread.
		#[allow(unsafe_code)]
		unsafe {
			if self.mf_started {
				let _ = MFShutdown();
			}
			if self.ro_initialized {
				RoUninitialize();
			}
		}
	}
}

struct FrameCloseGuard(Direct3D11CaptureFrame);

impl Drop for FrameCloseGuard {
	fn drop(&mut self) {
		let _ = self.0.Close();
	}
}

// Field order: audio stops first, WGC session/pool close before `gpu_context`, and `_runtime`
// shuts down last.
pub(crate) struct Capture {
	audio: Option<audio::Audio>,
	audio_stop: Arc<AtomicBool>,
	stop: Arc<AtomicBool>,
	callback_guard: Arc<Mutex<()>>,
	session: Option<GraphicsCaptureSession>,
	frame_pool: Option<Direct3D11CaptureFramePool>,
	item: Option<GraphicsCaptureItem>,
	frame_token: Option<i64>,
	closed_token: Option<i64>,
	gpu_context: GpuCaptureContext,
	_runtime: WinRtRuntime,
}

impl Capture {
	/// Starts capturing the selected source directly into a recycled VRAM ring and, when
	/// asked, captures system audio with an isolated stop signal so audio errors never abort video.
	#[allow(clippy::too_many_arguments)] // One capture's output, stop, readiness, audio and consent flags.
	pub(crate) fn start(
		settings: CaptureSettings,
		frames: SyncSender<CapturedFrame>,
		audio: Option<tokio::sync::mpsc::Sender<AudioChunk>>,
		stop: Arc<AtomicBool>,
		ready: Arc<AtomicBool>,
		audio_epoch: Arc<AtomicU64>,
		// The worker's cancellation: a stopped share gives up a pending consent wait.
		cancel: Arc<AtomicBool>,
	) -> Result<Self, Cow<'static, str>> {
		if settings.width == 0
			|| settings.height == 0
			|| settings.width > MAX_FRAME_WIDTH
			|| settings.height > MAX_FRAME_HEIGHT
			|| settings.fps == 0
		{
			return Err("Invalid screen capture settings".into());
		}
		let runtime = WinRtRuntime::open().map_err(Cow::Borrowed)?;
		if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
			return Err("Windows Graphics Capture is unavailable on this Windows build".into());
		}
		// Windows 11 keeps a per-application consent; an application that never asks is denied and
		// the Settings page lists no request. Asking here shows the system prompt once.
		request_access(&cancel).map_err(Cow::Borrowed)?;

		// Resolve source handle & optional window PID via `windows-capture` enumeration.
		let mut window_process = None;
		let item = match settings.source {
			SourceId::Display(id) => {
				let monitor = Monitor::enumerate()
					.map_err(|_| Cow::Borrowed("Displays could not be enumerated"))?
					.into_iter()
					.find(|monitor| monitor_id(monitor) == id)
					.ok_or(Cow::Borrowed("Selected display is no longer available"))?;
				let (Ok(w), Ok(h)) = (monitor.width(), monitor.height()) else {
					return Err("Selected source dimensions are unavailable".into());
				};
				if w == 0 || h == 0 || w > MAX_FRAME_WIDTH || h > MAX_FRAME_HEIGHT {
					return Err("Selected source exceeds the 4K capture limit".into());
				}
				create_item_for_monitor(HMONITOR(monitor.as_raw_hmonitor()))
					.map_err(Cow::Borrowed)?
			}
			SourceId::Window(id) => {
				let window = Window::enumerate()
					.map_err(|_| Cow::Borrowed("Windows could not be enumerated"))?
					.into_iter()
					.find(|window| window_id(window) == id)
					.ok_or(Cow::Borrowed("Selected window is no longer available"))?;
				let (Ok(w), Ok(h)) = (window.width(), window.height()) else {
					return Err("Selected source dimensions are unavailable".into());
				};
				let (Ok(w), Ok(h)) = (u32::try_from(w), u32::try_from(h)) else {
					return Err("Selected source dimensions are unavailable".into());
				};
				if w == 0 || h == 0 || w > MAX_FRAME_WIDTH || h > MAX_FRAME_HEIGHT {
					return Err("Selected source exceeds the 4K capture limit".into());
				}
				window_process = window.process_id().ok();
				create_item_for_window(HWND(window.as_raw_hwnd())).map_err(Cow::Borrowed)?
			}
			#[allow(unreachable_patterns)] // Portal may be absent from platform-scoped models.
			_ => return Err("The desktop screen picker is available only on Linux".into()),
		};

		let initial_size = item
			.Size()
			.map_err(|_| Cow::Borrowed("Selected source dimensions are unavailable"))?;
		if initial_size.Width <= 0
			|| initial_size.Height <= 0
			|| initial_size.Width as u32 > MAX_FRAME_WIDTH
			|| initial_size.Height as u32 > MAX_FRAME_HEIGHT
		{
			return Err("Selected source exceeds the 4K capture limit".into());
		}

		let (gpu_context, winrt_device) = create_d3d11_context().map_err(Cow::Borrowed)?;
		let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
			&winrt_device,
			DirectXPixelFormat::B8G8R8A8UIntNormalized,
			2,
			initial_size,
		)
		.map_err(|_| Cow::Borrowed("Windows could not create its capture frame pool"))?;

		let session = frame_pool
			.CreateCaptureSession(&item)
			.map_err(|_| Cow::Borrowed("Windows refused to start screen capture"))?;

		// Configure cursor, border suppression, and update interval on builds that support them.
		let _ = session.SetIsCursorCaptureEnabled(settings.cursor);
		let _ = session.SetIsBorderRequired(false);
		let min_update = minimum_update_interval(settings.fps);
		let min_ticks = (min_update.as_nanos() / 100).min(i64::MAX as u128) as i64;
		let _ = session.SetMinUpdateInterval(TimeSpan {
			Duration: min_ticks,
		});

		let closed_stop = stop.clone();
		let closed_token = item
			.Closed(
				&TypedEventHandler::<GraphicsCaptureItem, IInspectable>::new(move |_, _| {
					closed_stop.store(true, Ordering::Release);
					Ok(())
				}),
			)
			.map_err(|_| Cow::Borrowed("Screen capture close handler could not be registered"))?;

		let callback_guard = Arc::new(Mutex::new(()));
		let tex_pool = Arc::new(Mutex::new(TexturePool::new()));
		let interval = Duration::from_secs_f64(1.0 / f64::from(settings.fps));

		let cb_guard = callback_guard.clone();
		let cb_stop = stop.clone();
		let cb_device = gpu_context.device.clone();
		let cb_context = gpu_context.context.clone();
		let mut next_frame = Instant::now();
		let mut last_size = initial_size;
		let mut consecutive_errors: u32 = 0;

		let frame_token = frame_pool
			.FrameArrived(
				&TypedEventHandler::<Direct3D11CaptureFramePool, IInspectable>::new(
					move |sender, _| {
						let Ok(_active) = cb_guard.try_lock() else {
							return Ok(());
						};
						if cb_stop.load(Ordering::Acquire) {
							return Ok(());
						}
						let Some(pool) = sender.as_ref() else {
							return Ok(());
						};
						let Ok(frame) = pool.TryGetNextFrame() else {
							return Ok(());
						};
						let guard = FrameCloseGuard(frame);
						let Ok(content_size) = guard.0.ContentSize() else {
							return Ok(());
						};
						if content_size.Width <= 0 || content_size.Height <= 0 {
							return Ok(());
						}
						if (content_size.Width != last_size.Width
							|| content_size.Height != last_size.Height)
							&& (content_size.Width as u32) <= MAX_FRAME_WIDTH
							&& (content_size.Height as u32) <= MAX_FRAME_HEIGHT
							&& let Ok(recreated_dev) = winrt_device_from_d3d11(&cb_device)
							&& pool
								.Recreate(
									&recreated_dev,
									DirectXPixelFormat::B8G8R8A8UIntNormalized,
									2,
									content_size,
								)
								.is_ok()
						{
							last_size = content_size;
						}

						let now = Instant::now();
						let tolerance = (interval / 3).min(Duration::from_millis(4));
						if now + tolerance < next_frame {
							return Ok(());
						}

						let Ok(surface) = guard.0.Surface() else {
							note_transient_error(&cb_stop, &mut consecutive_errors);
							return Ok(());
						};
						let Ok(access) = surface.cast::<IDirect3DDxgiInterfaceAccess>() else {
							note_transient_error(&cb_stop, &mut consecutive_errors);
							return Ok(());
						};
						// SAFETY: `surface` is a live WinRT Direct3D11 surface from WGC's frame pool;
						// querying `ID3D11Texture2D` returns an AddRef'd COM interface on our device.
						#[allow(unsafe_code)]
						let Ok(src_tex) = (unsafe { access.GetInterface::<ID3D11Texture2D>() })
						else {
							note_transient_error(&cb_stop, &mut consecutive_errors);
							return Ok(());
						};
						let mut desc = D3D11_TEXTURE2D_DESC::default();
						// SAFETY: `src_tex` is a valid `ID3D11Texture2D`.
						#[allow(unsafe_code)]
						unsafe {
							src_tex.GetDesc(&mut desc);
						}
						let width = (content_size.Width as u32).min(desc.Width);
						let height = (content_size.Height as u32).min(desc.Height);
						if width == 0
							|| height == 0 || width > MAX_FRAME_WIDTH
							|| height > MAX_FRAME_HEIGHT
						{
							note_transient_error(&cb_stop, &mut consecutive_errors);
							return Ok(());
						}

						let dst_tex =
							match TexturePool::acquire(&tex_pool, &cb_device, width, height) {
								Ok(Some(tex)) => tex,
								// All VRAM slots are currently leased; drop this frame without stalling WGC.
								Ok(None) => return Ok(()),
								Err(_) => {
									note_transient_error(&cb_stop, &mut consecutive_errors);
									return Ok(());
								}
							};

						// GPU-only VRAM-to-VRAM copy on the shared multithread-protected immediate context.
						// ZERO staging texture allocation and ZERO CPU readback.
						// SAFETY: Both `dst_tex` and `src_tex` belong to `cb_device`, have format
						// `DXGI_FORMAT_B8G8R8A8_UNORM`, and the copy region is clamped to both bounds.
						#[allow(unsafe_code)]
						unsafe {
							if width == desc.Width && height == desc.Height {
								cb_context.CopyResource(&dst_tex, &src_tex);
							} else {
								let region = D3D11_BOX {
									left: 0,
									top: 0,
									front: 0,
									right: width,
									bottom: height,
									back: 1,
								};
								cb_context.CopySubresourceRegion(
									&dst_tex,
									0,
									0,
									0,
									0,
									&src_tex,
									0,
									Some(&region),
								);
							}
						}

						// Release the WGC surface and frame back to the capture pool immediately before send.
						drop(src_tex);
						drop(guard);

						let gpu_frame = GpuFrame {
							texture: Some(dst_tex),
							width,
							height,
							captured_at: now,
							pool: tex_pool.clone(),
							device: cb_device.clone(),
							context: cb_context.clone(),
						};
						if frames.try_send(CapturedFrame::Gpu(gpu_frame)).is_ok() {
							next_frame = (next_frame + interval).max(now + interval / 2);
							consecutive_errors = 0;
						}
						Ok(())
					},
				),
			)
			.map_err(|_| Cow::Borrowed("Screen capture frame handler could not be registered"))?;

		if session.StartCapture().is_err() {
			let _ = frame_pool.RemoveFrameArrived(frame_token);
			let _ = item.RemoveClosed(closed_token);
			let _ = session.Close();
			let _ = frame_pool.Close();
			return Err("Windows refused to start screen capture".into());
		}

		// VA-01: Dedicated stop flag for loopback audio so WASAPI errors can never stop video capture.
		let audio_stop = Arc::new(AtomicBool::new(false));
		let mut capture = Self {
			audio: None,
			audio_stop: audio_stop.clone(),
			stop,
			callback_guard,
			session: Some(session),
			frame_pool: Some(frame_pool),
			item: Some(item),
			frame_token: Some(frame_token),
			closed_token: Some(closed_token),
			gpu_context,
			_runtime: runtime,
		};
		if let Some(send) = audio {
			capture.audio = Some(audio::Audio::start(
				send,
				audio_stop,
				ready,
				audio_epoch,
				window_process,
			)?);
		}
		Ok(capture)
	}

	/// Returns a refcounted handle to the capture `ID3D11Device` and `IMFDXGIDeviceManager`
	/// for zero-copy Media Foundation hardware encoding.
	pub(crate) fn gpu_context(&self) -> GpuCaptureContext {
		self.gpu_context.clone()
	}

	/// Whether system audio capture has failed or its worker has ended.
	pub(crate) fn failed(&self) -> bool {
		self.audio.as_ref().is_some_and(audio::Audio::failed)
	}

	/// Releases failed system audio capture without affecting video capture, returning its
	/// diagnostic reason so video sharing continues cleanly.
	pub(crate) fn drop_audio(&mut self) -> Cow<'static, str> {
		self.audio_stop.store(true, Ordering::Release);
		let reason = self.failure();
		self.audio = None;
		reason
	}

	/// The status text for a stopped audio capture, with the Windows error code when known.
	pub(crate) fn failure(&self) -> Cow<'static, str> {
		self.audio.as_ref().map_or(
			Cow::Borrowed(
				"System audio capture stopped; check your output device or share without audio",
			),
			audio::Audio::failure,
		)
	}
}

impl Drop for Capture {
	fn drop(&mut self) {
		self.audio_stop.store(true, Ordering::Release);
		self.audio.take();
		self.stop.store(true, Ordering::Release);
		if let (Some(pool), Some(token)) = (&self.frame_pool, self.frame_token.take()) {
			let _ = pool.RemoveFrameArrived(token);
		}
		if let (Some(item), Some(token)) = (&self.item, self.closed_token.take()) {
			let _ = item.RemoveClosed(token);
		}
		if let Some(session) = self.session.take() {
			let _ = session.Close();
		}
		if let Some(pool) = self.frame_pool.take() {
			let _ = pool.Close();
		}
		let _ = self.item.take();
		// Wait for any in-flight `FrameArrived` invocation to exit before releasing device/runtime.
		let _in_flight = self
			.callback_guard
			.lock()
			.unwrap_or_else(PoisonError::into_inner);
	}
}

fn note_transient_error(stop: &AtomicBool, consecutive_errors: &mut u32) {
	*consecutive_errors = consecutive_errors.saturating_add(1);
	if *consecutive_errors >= MAX_CONSECUTIVE_CAPTURE_ERRORS {
		stop.store(true, Ordering::Release);
	}
}

/// Paces WGC just below the target frame interval (85%, floor 3 ms) so 60/90/120 FPS capture runs
/// smoothly without artificial 8 ms clamping while avoiding excess DWM capture copies on 144-240Hz.
fn minimum_update_interval(fps: u32) -> Duration {
	let interval = Duration::from_secs_f64(1.0 / f64::from(fps.max(1)));
	(interval * 85 / 100).max(Duration::from_millis(3))
}

fn create_d3d11_context() -> Result<(GpuCaptureContext, IDirect3DDevice), &'static str> {
	let mut device: Option<ID3D11Device> = None;
	let mut context: Option<ID3D11DeviceContext> = None;
	let mut video_support = true;

	// SAFETY: Standard D3D11 hardware device creation; output pointers are valid stack slots.
	#[allow(unsafe_code)]
	let created = unsafe {
		D3D11CreateDevice(
			None,
			D3D_DRIVER_TYPE_HARDWARE,
			HMODULE::default(),
			D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
			None,
			D3D11_SDK_VERSION,
			Some(&mut device),
			None,
			Some(&mut context),
		)
	};
	if created.is_err() {
		video_support = false;
		device = None;
		context = None;
		// SAFETY: Fallback hardware device creation without `VIDEO_SUPPORT` if driver rejects it.
		#[allow(unsafe_code)]
		unsafe {
			D3D11CreateDevice(
				None,
				D3D_DRIVER_TYPE_HARDWARE,
				HMODULE::default(),
				D3D11_CREATE_DEVICE_BGRA_SUPPORT,
				None,
				D3D11_SDK_VERSION,
				Some(&mut device),
				None,
				Some(&mut context),
			)
		}
		.map_err(|_| "The graphics driver could not start screen capture")?;
	}
	let device = device.ok_or("The graphics driver could not start screen capture")?;
	let context = context.ok_or("The graphics driver could not start screen capture")?;

	// Enable D3D11 multithread protection so WGC, VideoProcessor, and HW MFT safely share one device.
	// SAFETY: `device` and `context` are live D3D11 objects created above.
	#[allow(unsafe_code)]
	unsafe {
		if let Ok(mt) = device
			.cast::<ID3D11Multithread>()
			.or_else(|_| context.cast::<ID3D11Multithread>())
		{
			let _ = mt.SetMultithreadProtected(true);
		} else if let Ok(mt) = device
			.cast::<ID3D10Multithread>()
			.or_else(|_| context.cast::<ID3D10Multithread>())
		{
			let _ = mt.SetMultithreadProtected(true);
		}
	}

	// Capture and encoding take a small, regular slice of the GPU. Without this a game that keeps
	// it full delays every shared frame. Drivers may refuse; the share still works then.
	if let Ok(dxgi) = device.cast::<IDXGIDevice>() {
		// SAFETY: `dxgi` is the live DXGI interface of the device created above.
		#[allow(unsafe_code)]
		unsafe {
			let _ = dxgi.SetGPUThreadPriority(7);
		}
	}

	let mut reset_token = 0u32;
	let mut manager: Option<IMFDXGIDeviceManager> = None;
	// SAFETY: Media Foundation is initialized by `WinRtRuntime`; binds our D3D11 device to MF.
	#[allow(unsafe_code)]
	unsafe {
		MFCreateDXGIDeviceManager(&mut reset_token, &mut manager)
			.map_err(|_| "The graphics driver could not start screen capture")?;
	}
	let manager = manager.ok_or("The graphics driver could not start screen capture")?;
	// SAFETY: `device` is a live `ID3D11Device` and `reset_token` came from `MFCreateDXGIDeviceManager`.
	#[allow(unsafe_code)]
	unsafe {
		manager
			.ResetDevice(&device, reset_token)
			.map_err(|_| "The graphics driver could not start screen capture")?;
	}

	let winrt_device = winrt_device_from_d3d11(&device)?;
	Ok((
		GpuCaptureContext {
			device,
			context,
			manager,
			video_support,
		},
		winrt_device,
	))
}

fn winrt_device_from_d3d11(device: &ID3D11Device) -> Result<IDirect3DDevice, &'static str> {
	let dxgi_device: IDXGIDevice = device
		.cast()
		.map_err(|_| "The graphics driver could not start screen capture")?;
	// SAFETY: `dxgi_device` is a live `IDXGIDevice` queried from our D3D11 device.
	#[allow(unsafe_code)]
	let inspectable = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&dxgi_device) }
		.map_err(|_| "The graphics driver could not start screen capture")?;
	inspectable
		.cast()
		.map_err(|_| "The graphics driver could not start screen capture")
}

fn create_vram_bgra_texture(
	device: &ID3D11Device,
	width: u32,
	height: u32,
) -> Result<ID3D11Texture2D, &'static str> {
	for bind_flags in [
		(D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
		D3D11_BIND_SHADER_RESOURCE.0 as u32,
		0,
	] {
		let desc = D3D11_TEXTURE2D_DESC {
			Width: width,
			Height: height,
			MipLevels: 1,
			ArraySize: 1,
			Format: DXGI_FORMAT_B8G8R8A8_UNORM,
			SampleDesc: DXGI_SAMPLE_DESC {
				Count: 1,
				Quality: 0,
			},
			Usage: D3D11_USAGE_DEFAULT,
			BindFlags: bind_flags,
			CPUAccessFlags: 0,
			MiscFlags: 0,
		};
		let mut texture: Option<ID3D11Texture2D> = None;
		// SAFETY: Valid D3D11 device and initialized DEFAULT BGRA texture descriptor.
		#[allow(unsafe_code)]
		let res = unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) };
		if res.is_ok()
			&& let Some(texture) = texture
		{
			return Ok(texture);
		}
	}
	Err("Could not allocate GPU texture for screen capture")
}

fn create_item_for_monitor(monitor: HMONITOR) -> Result<GraphicsCaptureItem, &'static str> {
	let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
		.map_err(|_| "Windows Graphics Capture is unavailable on this Windows build")?;
	// SAFETY: `monitor` is an `HMONITOR` from `Monitor::enumerate()` and WinRT MTA is initialized.
	#[allow(unsafe_code)]
	unsafe { interop.CreateForMonitor(monitor) }
		.map_err(|error| capture_refusal(error.code().0 as u32))
}

fn create_item_for_window(window: HWND) -> Result<GraphicsCaptureItem, &'static str> {
	let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()
		.map_err(|_| "Windows Graphics Capture is unavailable on this Windows build")?;
	// SAFETY: `window` is an `HWND` from `Window::enumerate()` and WinRT MTA is initialized.
	#[allow(unsafe_code)]
	unsafe { interop.CreateForWindow(window) }
		.map_err(|error| capture_refusal(error.code().0 as u32))
}

/// Asks Windows for the programmatic capture consent this application needs.
///
/// The consent is per application: an application that never asks is denied outright and the
/// Settings page lists no request. The call shows the system prompt once; the wait stays
/// cancellable so a share stopped while the prompt is open releases the worker at once.
fn request_access(stop: &AtomicBool) -> Result<(), &'static str> {
	let Ok(operation) =
		GraphicsCaptureAccess::RequestAccessAsync(GraphicsCaptureAccessKind::Programmatic)
	else {
		// Builds without the consent API report their decision through the capture item instead.
		return Ok(());
	};
	while operation.Status() == Ok(AsyncStatus::Started) {
		if stop.load(Ordering::Acquire) {
			return Err("Screen sharing was cancelled");
		}
		std::thread::sleep(CONSENT_POLL);
	}
	match operation.GetResults() {
		Ok(status) if status == AppCapabilityAccessStatus::Allowed => Ok(()),
		// A decision the owner made is the only answer this call can be trusted with: an
		// unpackaged executable reports NotDeclaredByApp even where capture is already allowed,
		// and that decision still belongs to the capture item.
		Ok(status)
			if status == AppCapabilityAccessStatus::DeniedByUser
				|| status == AppCapabilityAccessStatus::DeniedBySystem =>
		{
			Err(DENIED)
		}
		_ => Ok(()),
	}
}

/// The item conversion is the first place Windows reports the privacy decision.
fn capture_refusal(code: u32) -> &'static str {
	if code == ACCESS_DENIED {
		DENIED
	} else {
		"Screen capture could not be started"
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn minimum_update_interval_supports_high_refresh_capture() {
		let at_60 = minimum_update_interval(60);
		assert!(at_60 >= Duration::from_millis(14) && at_60 <= Duration::from_millis(15));
		assert!(minimum_update_interval(90) < Duration::from_millis(10));
		assert!(minimum_update_interval(120) < Duration::from_millis(8));
		assert!(minimum_update_interval(120) >= Duration::from_millis(3));
		assert_eq!(minimum_update_interval(500), Duration::from_millis(3));
	}

	#[test]
	fn vram_texture_pool_enforces_slot_limit_and_recycles() {
		let Ok(_runtime) = WinRtRuntime::open() else {
			return;
		};
		let Ok((ctx, _)) = create_d3d11_context() else {
			return;
		};
		let pool = Arc::new(Mutex::new(TexturePool::new()));
		let first = TexturePool::acquire(&pool, &ctx.device, 64, 64)
			.unwrap()
			.expect("first slot");
		let first_ptr = first.as_raw() as usize;
		let second = TexturePool::acquire(&pool, &ctx.device, 64, 64)
			.unwrap()
			.expect("second slot");
		let third = TexturePool::acquire(&pool, &ctx.device, 64, 64)
			.unwrap()
			.expect("third slot");
		// A fourth concurrent lease is bounded out (3-slot ring).
		assert!(
			TexturePool::acquire(&pool, &ctx.device, 64, 64)
				.unwrap()
				.is_none()
		);
		{
			let mut guard = pool.lock().unwrap();
			guard.release(first, 64, 64);
		}
		let reused = TexturePool::acquire(&pool, &ctx.device, 64, 64)
			.unwrap()
			.expect("reused slot");
		assert_eq!(reused.as_raw() as usize, first_ptr);
		{
			let mut guard = pool.lock().unwrap();
			guard.release(reused, 64, 64);
			guard.release(second, 64, 64);
			guard.release(third, 64, 64);
		}
		assert_eq!(pool.lock().unwrap().live, 0);
		assert_eq!(pool.lock().unwrap().idle.len(), MAX_CAPTURE_VRAM_SLOTS);
	}
}
