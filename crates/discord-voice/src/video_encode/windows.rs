//! Bounded Media Foundation hardware H.264 encoder for Windows screen sharing and camera video.
//!
//! Screen sharing binds the capture `ID3D11Device` + `IMFDXGIDeviceManager` directly into the
//! D3D11-aware hardware MFT, converts BGRA -> NV12 (with aspect-preserving letterboxing) on the
//! GPU video engine via `ID3D11VideoProcessor`, and submits DXGI NV12 surfaces zero-copy via
//! `MFCreateDXGISurfaceBuffer`. Async MFT events use an event-driven `IMFAsyncCallback` +
//! `Condvar` wait instead of 1 ms polling sleeps.

use super::{Config, Profile};
use crate::screen::i420_to_nv12;
use std::{
	marker::PhantomData,
	rc::Rc,
	sync::{
		Arc, Condvar, Mutex, PoisonError,
		atomic::{AtomicUsize, Ordering},
	},
	time::{Duration, Instant},
};
use windows::{
	Win32::{
		Foundation::{HMODULE, RECT},
		Graphics::{
			Direct3D::D3D_DRIVER_TYPE_HARDWARE,
			Direct3D10::ID3D10Multithread,
			Direct3D11::{
				D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ,
				D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
				D3D11_FORMAT_SUPPORT_VIDEO_PROCESSOR_INPUT,
				D3D11_FORMAT_SUPPORT_VIDEO_PROCESSOR_OUTPUT, D3D11_MAP_READ,
				D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEX2D_VPIV, D3D11_TEX2D_VPOV,
				D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIDEO_COLOR,
				D3D11_VIDEO_COLOR_0, D3D11_VIDEO_COLOR_RGBA, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
				D3D11_VIDEO_PROCESSOR_COLOR_SPACE, D3D11_VIDEO_PROCESSOR_CONTENT_DESC,
				D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0,
				D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0,
				D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
				D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11_VPOV_DIMENSION_TEXTURE2D, D3D11CreateDevice,
				ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D,
				ID3D11VideoContext, ID3D11VideoContext1, ID3D11VideoDevice, ID3D11VideoProcessor,
				ID3D11VideoProcessorEnumerator, ID3D11VideoProcessorInputView,
				ID3D11VideoProcessorOutputView,
			},
			Dxgi::Common::{
				DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
				DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601, DXGI_FORMAT_B8G8R8A8_UNORM,
				DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
			},
		},
		Media::MediaFoundation::*,
		System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize},
		System::Variant::VARIANT,
	},
	core::{GUID, IUnknown, Interface},
};

const UNAVAILABLE: &str = "Windows hardware video encoding is unavailable";
const FAILED: &str = "Windows hardware video encoding failed";
/// Consecutive inputs an async hardware MFT may buffer while priming before producing output.
const MAX_PRIMING_FRAMES: u8 = 8;
/// Bounded NV12 VRAM surface pool size: supports 2 pipelined MFT frames + 1 retained latest
/// surface for idle-desktop keyframe re-encode + 1 active VideoProcessor write target.
const NV12_POOL_SLOTS: usize = 4;
/// Bounded `ID3D11VideoProcessorInputView` cache entries (matches the 2-slot capture ring).
const MAX_INPUT_VIEW_CACHE: usize = 4;
/// Bounded reusable CPU input `IMFSample` + `IMFMediaBuffer` pool for camera / Tier-2 fallback.
const MAX_CPU_INPUT_SLOTS: usize = 3;
/// Maximum preview dimensions and byte budget (`<= 640x360` BGRA = 921,600 bytes).
const MAX_PREVIEW_WIDTH: u32 = 640;
const MAX_PREVIEW_HEIGHT: u32 = 360;
const MAX_PREVIEW_BYTES: usize = MAX_PREVIEW_WIDTH as usize * MAX_PREVIEW_HEIGHT as usize * 4;
/// Maximum BGRA/NV12 frame dimensions enforced across all GPU surface allocations.
const MAX_SURFACE_WIDTH: u32 = 3840;
const MAX_SURFACE_HEIGHT: u32 = 2160;
/// Hard deadline for an async MFT event before declaring the hardware encoder stalled. A game
/// that saturates the GPU can hold one for a few hundred milliseconds; giving up then would
/// move the whole share to the CPU.
const MFT_EVENT_TIMEOUT: Duration = Duration::from_millis(1500);
/// Private attribute key attaching a `SurfaceLease` COM object to submitted DXGI `IMFSample`s.
const SAMPLE_LEASE_GUID: GUID = GUID::from_u128(0x9f7b_4c2a_8e1d_4a63_b9c1_5d2e_7f8a_3104);

/// COM implementations (`IMFAsyncCallback` for zero-sleep event wakeups, and `SurfaceLease`
/// `IUnknown` ref-tracking tokens attached to DXGI input samples).
#[allow(unsafe_code)]
mod com_impl {
	use super::*;
	use windows::core::{Ref, implement};

	/// Wrapper allowing an MTA Media Foundation `IMFAsyncResult` to move from the MF callback
	/// thread to the encoder worker thread that calls `EndGetEvent`.
	pub(super) struct SendAsyncResult(pub(super) IMFAsyncResult);

	// SAFETY: Media Foundation `IMFAsyncResult` objects are explicitly documented as free-threaded
	// (MTA) for cross-thread handoff between `IMFAsyncCallback::Invoke` and `EndGetEvent`.
	unsafe impl Send for SendAsyncResult {}

	pub(super) struct EventSignalState {
		pub(super) pending_result: Option<SendAsyncResult>,
		pub(super) closed: bool,
	}

	pub(super) struct EventSignal {
		pub(super) state: Mutex<EventSignalState>,
		pub(super) wake: Condvar,
	}

	impl EventSignal {
		pub(super) fn new() -> Self {
			Self {
				state: Mutex::new(EventSignalState {
					pending_result: None,
					closed: false,
				}),
				wake: Condvar::new(),
			}
		}
	}

	/// Event-driven `IMFAsyncCallback` holding NO strong reference to the MFT or event generator
	/// (preventing COM reference cycles) and waking the encoder thread immediately via `Condvar`.
	#[implement(IMFAsyncCallback)]
	pub(super) struct MftEventCallback {
		pub(super) signal: Arc<EventSignal>,
	}

	impl IMFAsyncCallback_Impl for MftEventCallback_Impl {
		fn GetParameters(
			&self,
			pdwflags: *mut u32,
			pdwqueue: *mut u32,
		) -> windows::core::Result<()> {
			// SAFETY: Media Foundation provides valid out pointers for callback dispatch flags.
			unsafe {
				if !pdwflags.is_null() {
					*pdwflags = MFASYNC_FAST_IO_PROCESSING_CALLBACK;
				}
				if !pdwqueue.is_null() {
					*pdwqueue = MFASYNC_CALLBACK_QUEUE_MULTITHREADED;
				}
			}
			Ok(())
		}

		fn Invoke(&self, pasyncresult: Ref<'_, IMFAsyncResult>) -> windows::core::Result<()> {
			let Some(result) = pasyncresult.cloned() else {
				return Ok(());
			};
			let mut state = self
				.signal
				.state
				.lock()
				.unwrap_or_else(PoisonError::into_inner);
			if !state.closed {
				state.pending_result = Some(SendAsyncResult(result));
				self.signal.wake.notify_one();
			}
			Ok(())
		}
	}

	/// `IUnknown` lease attached to an `IMFSample` via `SetUnknown`; decrements the NV12 pool
	/// slot's reader count as soon as the hardware MFT finishes reading and releases the sample.
	#[implement]
	pub(super) struct SurfaceLease {
		pub(super) readers: Arc<AtomicUsize>,
	}

	impl Drop for SurfaceLease {
		fn drop(&mut self) {
			self.readers.fetch_sub(1, Ordering::Release);
		}
	}
}

struct Runtime(PhantomData<Rc<()>>);

impl Runtime {
	fn open() -> Result<Self, &'static str> {
		// SAFETY: The encoder owns this worker thread and balances both calls in Drop.
		#[allow(unsafe_code)]
		unsafe {
			CoInitializeEx(None, COINIT_MULTITHREADED)
				.ok()
				.map_err(|_| UNAVAILABLE)?;
			if MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).is_err() {
				CoUninitialize();
				return Err(UNAVAILABLE);
			}
		}
		Ok(Self(PhantomData))
	}
}

impl Drop for Runtime {
	fn drop(&mut self) {
		// SAFETY: Balanced with `Runtime::open` on the same worker thread.
		#[allow(unsafe_code)]
		unsafe {
			let _ = MFShutdown();
			CoUninitialize();
		}
	}
}

struct Activated(IMFActivate);

impl Drop for Activated {
	fn drop(&mut self) {
		// SAFETY: The activation and its object stay on the Media Foundation worker.
		#[allow(unsafe_code)]
		unsafe {
			let _ = self.0.ShutdownObject();
		}
	}
}

struct Nv12Slot {
	texture: ID3D11Texture2D,
	output_view: ID3D11VideoProcessorOutputView,
	readers: Arc<AtomicUsize>,
}

struct InputViewEntry {
	raw_ptr: usize,
	view: ID3D11VideoProcessorInputView,
}

/// Hardware `ID3D11VideoProcessor` converter transforming BGRA `ID3D11Texture2D` capture surfaces
/// into aspect-preserving letterboxed BT.601 studio-range NV12 `ID3D11Texture2D` surfaces in a
/// single GPU video-engine pass.
struct GpuColorConverter {
	context: ID3D11DeviceContext,
	video_device: ID3D11VideoDevice,
	video_context: ID3D11VideoContext,
	video_context1: Option<ID3D11VideoContext1>,
	enc_width: u32,
	enc_height: u32,
	fps: u32,
	src_dims: (u32, u32),
	enumerator: ID3D11VideoProcessorEnumerator,
	processor: ID3D11VideoProcessor,
	input_views: Vec<InputViewEntry>,
	nv12_pool: Vec<Nv12Slot>,
	latest_nv12_index: Option<usize>,
}

impl GpuColorConverter {
	fn new(
		device: &ID3D11Device,
		enc_width: u32,
		enc_height: u32,
		fps: u32,
	) -> Result<Self, &'static str> {
		if enc_width == 0
			|| enc_height == 0
			|| !enc_width.is_multiple_of(2)
			|| !enc_height.is_multiple_of(2)
			|| enc_width > MAX_SURFACE_WIDTH
			|| enc_height > MAX_SURFACE_HEIGHT
		{
			return Err(UNAVAILABLE);
		}
		// SAFETY: Queries immediate context and D3D11 video interfaces on a live D3D11 device.
		#[allow(unsafe_code)]
		let context = unsafe { device.GetImmediateContext() }.map_err(|_| UNAVAILABLE)?;
		let video_device: ID3D11VideoDevice = device.cast().map_err(|_| UNAVAILABLE)?;
		let video_context: ID3D11VideoContext = context.cast().map_err(|_| UNAVAILABLE)?;
		let video_context1: Option<ID3D11VideoContext1> = context.cast().ok();

		// Verify this driver supports BGRA input and NV12 output on ID3D11VideoProcessor.
		// SAFETY: Format capability queries on a live D3D11 device.
		#[allow(unsafe_code)]
		let (bgra_support, nv12_support) = unsafe {
			(
				device
					.CheckFormatSupport(DXGI_FORMAT_B8G8R8A8_UNORM)
					.unwrap_or(0),
				device.CheckFormatSupport(DXGI_FORMAT_NV12).unwrap_or(0),
			)
		};
		if bgra_support & (D3D11_FORMAT_SUPPORT_VIDEO_PROCESSOR_INPUT.0 as u32) == 0
			|| nv12_support & (D3D11_FORMAT_SUPPORT_VIDEO_PROCESSOR_OUTPUT.0 as u32) == 0
		{
			return Err(UNAVAILABLE);
		}

		let (enumerator, processor) = create_nv12_video_processor(
			&video_device,
			&video_context,
			video_context1.as_ref(),
			enc_width,
			enc_height,
			enc_width,
			enc_height,
			fps,
		)?;

		let mut nv12_pool = Vec::with_capacity(NV12_POOL_SLOTS);
		for _ in 0..NV12_POOL_SLOTS {
			let texture = create_nv12_surface(device, enc_width, enc_height)?;
			let output_view = create_vp_output_view(&video_device, &enumerator, &texture)?;
			nv12_pool.push(Nv12Slot {
				texture,
				output_view,
				readers: Arc::new(AtomicUsize::new(0)),
			});
		}

		Ok(Self {
			context,
			video_device,
			video_context,
			video_context1,
			enc_width,
			enc_height,
			fps,
			src_dims: (enc_width, enc_height),
			enumerator,
			processor,
			input_views: Vec::with_capacity(MAX_INPUT_VIEW_CACHE),
			nv12_pool,
			latest_nv12_index: None,
		})
	}

	fn ensure_source_dims(&mut self, src_w: u32, src_h: u32) -> Result<(), &'static str> {
		if self.src_dims == (src_w, src_h) {
			return Ok(());
		}
		if src_w == 0 || src_h == 0 || src_w > MAX_SURFACE_WIDTH || src_h > MAX_SURFACE_HEIGHT {
			return Err(FAILED);
		}
		let (enumerator, processor) = create_nv12_video_processor(
			&self.video_device,
			&self.video_context,
			self.video_context1.as_ref(),
			src_w,
			src_h,
			self.enc_width,
			self.enc_height,
			self.fps,
		)?;
		let mut new_views = Vec::with_capacity(self.nv12_pool.len());
		for slot in &self.nv12_pool {
			new_views.push(create_vp_output_view(
				&self.video_device,
				&enumerator,
				&slot.texture,
			)?);
		}
		for (slot, view) in self.nv12_pool.iter_mut().zip(new_views) {
			slot.output_view = view;
		}
		self.input_views.clear();
		self.enumerator = enumerator;
		self.processor = processor;
		self.src_dims = (src_w, src_h);
		Ok(())
	}

	fn input_view_for(
		&mut self,
		src: &ID3D11Texture2D,
	) -> Result<ID3D11VideoProcessorInputView, &'static str> {
		let raw_ptr = src.as_raw() as usize;
		if let Some(entry) = self.input_views.iter().find(|e| e.raw_ptr == raw_ptr) {
			return Ok(entry.view.clone());
		}
		let view = create_vp_input_view(&self.video_device, &self.enumerator, src)?;
		if self.input_views.len() >= MAX_INPUT_VIEW_CACHE {
			self.input_views.clear();
		}
		self.input_views.push(InputViewEntry {
			raw_ptr,
			view: view.clone(),
		});
		Ok(view)
	}

	/// Selects a writable NV12 slot not currently held by the MFT, preferring not to overwrite
	/// `latest_nv12_index` while another free slot exists.
	fn acquire_nv12_slot(&self) -> Result<usize, &'static str> {
		if let Some(idx) = self.nv12_pool.iter().enumerate().find_map(|(i, slot)| {
			(Some(i) != self.latest_nv12_index && slot.readers.load(Ordering::Acquire) == 0)
				.then_some(i)
		}) {
			return Ok(idx);
		}
		self.nv12_pool
			.iter()
			.enumerate()
			.find_map(|(i, slot)| (slot.readers.load(Ordering::Acquire) == 0).then_some(i))
			.ok_or(FAILED)
	}

	/// Runs one hardware `VideoProcessorBlt` from `src` (BGRA) into a pooled NV12 VRAM surface,
	/// flushes the D3D11 context to order WDDM video-engine access, and returns the pool slot index.
	fn convert_bgra_to_nv12(
		&mut self,
		src: &ID3D11Texture2D,
		src_w: u32,
		src_h: u32,
	) -> Result<usize, &'static str> {
		self.ensure_source_dims(src_w, src_h)?;
		let slot_idx = self.acquire_nv12_slot()?;
		let input_view = self.input_view_for(src)?;
		let output_view = &self.nv12_pool[slot_idx].output_view;
		let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
			Enable: true.into(),
			OutputIndex: 0,
			InputFrameOrField: 0,
			PastFrames: 0,
			FutureFrames: 0,
			ppPastSurfaces: std::ptr::null_mut(),
			pInputSurface: std::mem::ManuallyDrop::new(Some(input_view)),
			ppFutureSurfaces: std::ptr::null_mut(),
			ppPastSurfacesRight: std::ptr::null_mut(),
			pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
			ppFutureSurfacesRight: std::ptr::null_mut(),
		};
		// SAFETY: `self.processor`, `output_view`, and `stream.pInputSurface` all derive from
		// `self.enumerator` on `self.device`. `ManuallyDrop::take` releases `pInputSurface` right
		// after `VideoProcessorBlt` on every path to avoid leaking a COM reference.
		#[allow(unsafe_code)]
		let blt_result = unsafe {
			let res = self.video_context.VideoProcessorBlt(
				&self.processor,
				output_view,
				0,
				std::slice::from_ref(&stream),
			);
			let _ = std::mem::ManuallyDrop::take(&mut stream.pInputSurface);
			res
		};
		blt_result.map_err(|_| FAILED)?;
		// SAFETY: Flushing the immediate context ensures the NV12 render target write is submitted
		// to the GPU command queue before `IMFTransform::ProcessInput` reads the DXGI surface.
		#[allow(unsafe_code)]
		unsafe {
			self.context.Flush();
		}
		self.latest_nv12_index = Some(slot_idx);
		Ok(slot_idx)
	}
}

struct PreviewSurface {
	src_w: u32,
	src_h: u32,
	dst_w: u32,
	dst_h: u32,
	default_tex: ID3D11Texture2D,
	output_view: ID3D11VideoProcessorOutputView,
	staging_tex: ID3D11Texture2D,
	enumerator: ID3D11VideoProcessorEnumerator,
	processor: ID3D11VideoProcessor,
}

/// Hardware GPU downscaler producing small (`<= 640x360`) RGBA preview thumbnails from full-res
/// BGRA VRAM capture textures using ONE persistent tiny DEFAULT + STAGING texture pair (~900 KiB).
/// Never invoked when `preview_visible == false` (zero PCIe readback when preview is hidden).
pub(crate) struct GpuPreviewer {
	device: ID3D11Device,
	context: ID3D11DeviceContext,
	video_device: ID3D11VideoDevice,
	video_context: ID3D11VideoContext,
	video_context1: Option<ID3D11VideoContext1>,
	surface: Option<PreviewSurface>,
	input_views: Vec<InputViewEntry>,
}

impl GpuPreviewer {
	pub(crate) fn new(device: &ID3D11Device) -> Result<Self, &'static str> {
		// SAFETY: Live D3D11 device with multithread protection enabled.
		#[allow(unsafe_code)]
		let context = unsafe { device.GetImmediateContext() }.map_err(|_| UNAVAILABLE)?;
		let video_device: ID3D11VideoDevice = device.cast().map_err(|_| UNAVAILABLE)?;
		let video_context: ID3D11VideoContext = context.cast().map_err(|_| UNAVAILABLE)?;
		let video_context1: Option<ID3D11VideoContext1> = context.cast().ok();
		Ok(Self {
			device: device.clone(),
			context,
			video_device,
			video_context,
			video_context1,
			surface: None,
			input_views: Vec::with_capacity(MAX_INPUT_VIEW_CACHE),
		})
	}

	/// Downscales `src` on GPU to aspect-preserving `(dst_w, dst_h) <= (max_w, max_h)` and writes
	/// tightly packed RGBA8 pixels (alpha = 255) into `out`, returning `(dst_w, dst_h)`.
	pub(crate) fn preview_bgra(
		&mut self,
		src: &ID3D11Texture2D,
		max_w: u32,
		max_h: u32,
		out: &mut Vec<u8>,
	) -> Result<(u32, u32), &'static str> {
		let max_w = max_w.clamp(1, MAX_PREVIEW_WIDTH);
		let max_h = max_h.clamp(1, MAX_PREVIEW_HEIGHT);
		let mut desc = D3D11_TEXTURE2D_DESC::default();
		// SAFETY: `src` is a live `ID3D11Texture2D`.
		#[allow(unsafe_code)]
		unsafe {
			src.GetDesc(&mut desc);
		}
		let (src_w, src_h) = (desc.Width, desc.Height);
		if src_w == 0 || src_h == 0 || src_w > MAX_SURFACE_WIDTH || src_h > MAX_SURFACE_HEIGHT {
			return Err(FAILED);
		}
		let (dst_w, dst_h) = fit_dimensions(src_w, src_h, max_w, max_h);
		let needs_recreate = self.surface.as_ref().is_none_or(|s| {
			s.src_w != src_w || s.src_h != src_h || s.dst_w != dst_w || s.dst_h != dst_h
		});
		if needs_recreate {
			self.input_views.clear();
			self.surface = Some(create_preview_surface(
				&self.device,
				&self.video_device,
				&self.video_context,
				self.video_context1.as_ref(),
				src_w,
				src_h,
				dst_w,
				dst_h,
			)?);
		}
		let surface = self.surface.as_ref().expect("prepared preview surface");
		let raw_ptr = src.as_raw() as usize;
		let input_view = if let Some(entry) = self.input_views.iter().find(|e| e.raw_ptr == raw_ptr)
		{
			entry.view.clone()
		} else {
			let view = create_vp_input_view(&self.video_device, &surface.enumerator, src)?;
			if self.input_views.len() >= MAX_INPUT_VIEW_CACHE {
				self.input_views.clear();
			}
			self.input_views.push(InputViewEntry {
				raw_ptr,
				view: view.clone(),
			});
			view
		};

		let mut stream = D3D11_VIDEO_PROCESSOR_STREAM {
			Enable: true.into(),
			OutputIndex: 0,
			InputFrameOrField: 0,
			PastFrames: 0,
			FutureFrames: 0,
			ppPastSurfaces: std::ptr::null_mut(),
			pInputSurface: std::mem::ManuallyDrop::new(Some(input_view)),
			ppFutureSurfaces: std::ptr::null_mut(),
			ppPastSurfacesRight: std::ptr::null_mut(),
			pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
			ppFutureSurfacesRight: std::ptr::null_mut(),
		};
		// SAFETY: All resources live on `self.device`; `pInputSurface` is taken out of
		// `ManuallyDrop` immediately so its COM refcount is balanced on every path.
		#[allow(unsafe_code)]
		let blt_result = unsafe {
			let res = self.video_context.VideoProcessorBlt(
				&surface.processor,
				&surface.output_view,
				0,
				std::slice::from_ref(&stream),
			);
			let _ = std::mem::ManuallyDrop::take(&mut stream.pInputSurface);
			res
		};
		blt_result.map_err(|_| FAILED)?;

		let row_bytes = dst_w as usize * 4;
		let out_bytes = row_bytes * dst_h as usize;
		// SAFETY: Copies tiny `(dst_w, dst_h)` BGRA surface into matching persistent staging
		// texture, maps read-only, validates `RowPitch`, swizzles BGRA->RGBA, and always unmaps.
		#[allow(unsafe_code)]
		unsafe {
			self.context
				.CopyResource(&surface.staging_tex, &surface.default_tex);
			let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
			self.context
				.Map(
					&surface.staging_tex,
					0,
					D3D11_MAP_READ,
					0,
					Some(&mut mapped),
				)
				.map_err(|_| FAILED)?;
			let pitch = mapped.RowPitch as usize;
			let total = pitch.checked_mul(dst_h as usize);
			let copy_result = if mapped.pData.is_null()
				|| pitch < row_bytes
				|| total.is_none_or(|bytes| bytes > MAX_PREVIEW_BYTES * 2)
			{
				Err(FAILED)
			} else {
				let total = total.expect("validated preview mapped length");
				let src_bytes = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total);
				out.clear();
				if out.capacity() < out_bytes {
					out.reserve_exact(out_bytes);
				}
				for row in src_bytes.chunks_exact(pitch).take(dst_h as usize) {
					for px in row[..row_bytes].as_chunks::<4>().0 {
						out.extend_from_slice(&[px[2], px[1], px[0], 255]);
					}
				}
				Ok((dst_w, dst_h))
			};
			self.context.Unmap(&surface.staging_tex, 0);
			copy_result
		}
	}
}

// Field order: MFT/events/buffers release before `gpu_converter`/`device`, before `_activate`
// shuts down, and before `_runtime` ends Media Foundation / COM.
pub(crate) struct Encoder {
	transform: IMFTransform,
	events: IMFMediaEventGenerator,
	event_callback: IMFAsyncCallback,
	event_signal: Arc<com_impl::EventSignal>,
	codec: ICodecAPI,
	cpu_inputs: Vec<(u32, IMFSample, IMFMediaBuffer)>,
	own_output: Option<(u32, IMFSample)>,
	gpu_previewer: Option<GpuPreviewer>,
	gpu_converter: Option<GpuColorConverter>,
	_manager: Option<IMFDXGIDeviceManager>,
	device: Option<ID3D11Device>,
	_activate: Activated,
	_runtime: Runtime,
	frame: i64,
	duration: i64,
	need_input: usize,
	have_output: usize,
	begin_armed: bool,
	priming: u8,
	provides_samples: bool,
	d3d11_active: bool,
	max_bytes: usize,
	max_buffer_bytes: usize,
}

impl Encoder {
	/// Opens a Windows hardware H.264 encoder for CPU NV12 / I420 input (used by `camera.rs`
	/// and as CPU-path fallback for screen sharing).
	pub(crate) fn new(config: Config) -> Result<Self, &'static str> {
		Self::open_internal(config, None)
	}

	/// Opens a Windows hardware H.264 encoder bound to the shared capture `ID3D11Device` and
	/// `IMFDXGIDeviceManager`, enabling zero-copy GPU BGRA -> NV12 conversion via
	/// `ID3D11VideoProcessor` and direct DXGI surface submission to the hardware MFT.
	pub(crate) fn new_with_d3d11(
		config: Config,
		device: ID3D11Device,
		manager: IMFDXGIDeviceManager,
	) -> Result<Self, &'static str> {
		Self::open_internal(config, Some((device, manager)))
	}

	/// Returns whether zero-copy D3D11 `ID3D11VideoProcessor` + DXGI MFT surface input is active.
	pub(crate) fn is_d3d11(&self) -> bool {
		self.d3d11_active && self.gpu_converter.is_some()
	}

	/// Returns whether a previously converted NV12 VRAM surface is retained for zero-copy
	/// idle-desktop keyframe re-encoding.
	pub(crate) fn has_retained_surface(&self) -> bool {
		self.gpu_converter
			.as_ref()
			.is_some_and(|converter| converter.latest_nv12_index.is_some())
	}

	fn open_internal(
		config: Config,
		external_d3d: Option<(ID3D11Device, IMFDXGIDeviceManager)>,
	) -> Result<Self, &'static str> {
		let runtime = Runtime::open()?;
		// SAFETY: Media Foundation owns returned COM objects; the activation array is cleared
		// before its CoTaskMem allocation is released.
		#[allow(unsafe_code)]
		let candidates = unsafe { hardware_encoders()? };
		let diagnostics = crate::diagnostics::enabled();
		for (index, candidate) in candidates.into_iter().enumerate() {
			let d3d_refs = external_d3d.as_ref().map(|(dev, mgr)| (dev, mgr));
			// SAFETY: Each candidate is activated and validated on this worker thread; failed
			// candidates drop their `Activated` guard immediately to invoke `ShutdownObject`.
			#[allow(unsafe_code)]
			match unsafe { open_candidate(candidate, config, d3d_refs) } {
				Ok(opened) => {
					let gpu_converter = if opened.d3d11_active
						&& let Some(device) = opened.device.as_ref()
						&& external_d3d.is_some()
					{
						GpuColorConverter::new(device, config.width, config.height, config.fps).ok()
					} else {
						None
					};
					let zerocopy = opened.d3d11_active && gpu_converter.is_some();
					if diagnostics {
						eprintln!(
							"[MashCord voice Video] Windows hardware H.264 encoder active (candidate {index}, d3d11={}, zerocopy={zerocopy}, video_processor={})",
							opened.d3d11_active,
							gpu_converter.is_some()
						);
					}
					let event_signal = Arc::new(com_impl::EventSignal::new());
					let event_callback: IMFAsyncCallback = com_impl::MftEventCallback {
						signal: event_signal.clone(),
					}
					.into();
					return Ok(Self {
						transform: opened.transform,
						events: opened.events,
						event_callback,
						event_signal,
						codec: opened.codec,
						cpu_inputs: Vec::with_capacity(MAX_CPU_INPUT_SLOTS),
						own_output: None,
						gpu_previewer: None,
						gpu_converter,
						_manager: opened.manager,
						device: opened.device,
						_activate: opened.activate,
						_runtime: runtime,
						frame: 0,
						duration: 10_000_000 / i64::from(config.fps.max(1)),
						need_input: 0,
						have_output: 0,
						begin_armed: false,
						priming: 0,
						provides_samples: opened.provides_samples,
						d3d11_active: opened.d3d11_active,
						max_bytes: config.max_bytes,
						max_buffer_bytes: opened.max_buffer_bytes,
					});
				}
				Err(_) if diagnostics => {
					eprintln!(
						"[MashCord voice Video] Windows hardware H.264 candidate {index} declined configuration"
					);
				}
				Err(_) => {}
			}
		}
		Err(UNAVAILABLE)
	}

	pub(crate) fn set_bitrate(&mut self, bitrate: u32) -> Result<(), &'static str> {
		// SAFETY: Dynamic codec control stays on the encoder's owning worker.
		#[allow(unsafe_code)]
		unsafe {
			self.codec
				.SetValue(&CODECAPI_AVEncCommonMeanBitRate, &VARIANT::from(bitrate))
				.map_err(|_| FAILED)?;
			let _ = self.codec.SetValue(
				&CODECAPI_AVEncCommonMaxBitRate,
				&VARIANT::from(bitrate.saturating_mul(5) / 4),
			);
			let _ = self.codec.SetValue(
				&CODECAPI_AVEncCommonBufferSize,
				&VARIANT::from((bitrate / 2).max(250_000)),
			);
			Ok(())
		}
	}

	pub(crate) fn encode(
		&mut self,
		y: &[u8],
		u: &[u8],
		v: &[u8],
		force_keyframe: bool,
	) -> Result<(Vec<u8>, bool), &'static str> {
		let length = y
			.len()
			.checked_add(u.len())
			.and_then(|length| length.checked_add(v.len()))
			.filter(|_| u.len() == v.len() && y.len() == u.len() * 4)
			.ok_or(FAILED)?;
		self.encode_with(length, force_keyframe, |picture| {
			i420_to_nv12(y, u, v, picture)
		})
	}

	/// Encodes one GPU-resident BGRA `ID3D11Texture2D` zero-copy through `ID3D11VideoProcessor`
	/// (BGRA -> NV12 + aspect-preserving letterbox) and submits the pooled NV12 VRAM texture
	/// directly to the D3D11-aware hardware MFT via `MFCreateDXGISurfaceBuffer`.
	pub(crate) fn encode_texture(
		&mut self,
		src: &ID3D11Texture2D,
		src_width: u32,
		src_height: u32,
		force_keyframe: bool,
	) -> Result<(Vec<u8>, bool), &'static str> {
		if !self.is_d3d11() {
			return Err(FAILED);
		}
		self.wait_for_input()?;
		let slot_idx = self
			.gpu_converter
			.as_mut()
			.ok_or(FAILED)?
			.convert_bgra_to_nv12(src, src_width, src_height)?;
		self.submit_nv12_slot(slot_idx, force_keyframe)
	}

	/// Re-encodes the last converted NV12 VRAM surface as an IDR keyframe for idle-desktop
	/// viewer keyframe requests with ZERO `VideoProcessorBlt` and ZERO CPU readback.
	pub(crate) fn encode_last_keyframe(&mut self) -> Result<(Vec<u8>, bool), &'static str> {
		if !self.is_d3d11() {
			return Err(FAILED);
		}
		let slot_idx = self
			.gpu_converter
			.as_ref()
			.and_then(|converter| converter.latest_nv12_index)
			.ok_or(FAILED)?;
		self.wait_for_input()?;
		self.submit_nv12_slot(slot_idx, true)
	}

	/// Generates a downscaled (`<= max_w x max_h`, capped at `640x360`) RGBA8 preview thumbnail
	/// from a GPU BGRA capture texture using `ID3D11VideoProcessor` and ONE tiny persistent
	/// staging texture. Only call when `preview_visible == true` at <= 6 FPS.
	pub(crate) fn preview_bgra(
		&mut self,
		src: &ID3D11Texture2D,
		max_w: u32,
		max_h: u32,
		out: &mut Vec<u8>,
	) -> Result<(u32, u32), &'static str> {
		if self.gpu_previewer.is_none() {
			let device = self.device.as_ref().ok_or(UNAVAILABLE)?;
			self.gpu_previewer = Some(GpuPreviewer::new(device)?);
		}
		self.gpu_previewer
			.as_mut()
			.expect("initialized GPU previewer")
			.preview_bgra(src, max_w, max_h, out)
	}

	/// Encode one `length`-byte NV12 picture that `fill` writes into a pooled native CPU buffer.
	pub(crate) fn encode_with(
		&mut self,
		length: usize,
		force_keyframe: bool,
		fill: impl FnOnce(&mut [u8]) -> Result<(), &'static str>,
	) -> Result<(Vec<u8>, bool), &'static str> {
		self.wait_for_input()?;
		self.maybe_force_keyframe(force_keyframe);
		let native_length = u32::try_from(length).map_err(|_| FAILED)?;
		let (sample, buffer) = self.acquire_cpu_input(native_length)?;
		// SAFETY: `buffer` capacity >= `native_length`; `Lock` is paired with `Unlock` on all paths.
		#[allow(unsafe_code)]
		unsafe {
			let mut data = std::ptr::null_mut();
			let mut capacity = 0;
			buffer
				.Lock(&mut data, Some(&mut capacity), None)
				.map_err(|_| FAILED)?;
			if data.is_null() || capacity < native_length {
				let _ = buffer.Unlock();
				return Err(FAILED);
			}
			let destination = std::slice::from_raw_parts_mut(data, length);
			if fill(destination).is_err() {
				let _ = buffer.Unlock();
				return Err(FAILED);
			}
			buffer.Unlock().map_err(|_| FAILED)?;
			buffer.SetCurrentLength(native_length).map_err(|_| FAILED)?;
			sample
				.SetSampleTime(self.frame * self.duration)
				.map_err(|_| FAILED)?;
			sample
				.SetSampleDuration(self.duration)
				.map_err(|_| FAILED)?;
			self.frame += 1;
			self.transform
				.ProcessInput(0, &sample, 0)
				.map_err(|_| FAILED)?;
		}
		self.finish_encode_step()
	}

	fn submit_nv12_slot(
		&mut self,
		slot_idx: usize,
		force_keyframe: bool,
	) -> Result<(Vec<u8>, bool), &'static str> {
		self.maybe_force_keyframe(force_keyframe);
		let (texture, readers) = {
			let slot = self
				.gpu_converter
				.as_ref()
				.and_then(|converter| converter.nv12_pool.get(slot_idx))
				.ok_or(FAILED)?;
			(slot.texture.clone(), slot.readers.clone())
		};
		// SAFETY: `texture` is a valid D3D11 NV12 surface on the device bound to `self.transform`
		// via `MFT_MESSAGE_SET_D3D_MANAGER`. `SurfaceLease` guarantees `readers` stays elevated
		// until Media Foundation releases `sample`.
		#[allow(unsafe_code)]
		unsafe {
			let buffer = MFCreateDXGISurfaceBuffer(&ID3D11Texture2D::IID, &texture, 0, false)
				.map_err(|_| FAILED)?;
			if let Ok(buf2d) = buffer.cast::<IMF2DBuffer>()
				&& let Ok(contiguous_len) = buf2d.GetContiguousLength()
			{
				let _ = buffer.SetCurrentLength(contiguous_len);
			}
			let sample = MFCreateSample().map_err(|_| FAILED)?;
			sample.AddBuffer(&buffer).map_err(|_| FAILED)?;
			sample
				.SetSampleTime(self.frame * self.duration)
				.map_err(|_| FAILED)?;
			sample
				.SetSampleDuration(self.duration)
				.map_err(|_| FAILED)?;
			readers.fetch_add(1, Ordering::AcqRel);
			let lease: IUnknown = com_impl::SurfaceLease { readers }.into();
			sample
				.SetUnknown(&SAMPLE_LEASE_GUID, &lease)
				.map_err(|_| FAILED)?;
			self.frame += 1;
			self.transform
				.ProcessInput(0, &sample, 0)
				.map_err(|_| FAILED)?;
		}
		self.finish_encode_step()
	}

	fn maybe_force_keyframe(&self, force_keyframe: bool) {
		// Frame 0 is always an IDR; forcing it explicitly fails on some AMD/Intel MFTs.
		// Later requests are advisory because callers retry when an output is not an IDR.
		if force_keyframe && self.frame > 0 {
			// SAFETY: Codec control is called on the owning worker before this input sample.
			#[allow(unsafe_code)]
			unsafe {
				let _ = self
					.codec
					.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &force_keyframe_value());
			}
		}
	}

	/// Reuses a pooled CPU `IMFSample` + `IMFMediaBuffer` when exclusively owned (not still held
	/// by the async MFT), bounded to `MAX_CPU_INPUT_SLOTS` slots.
	fn acquire_cpu_input(
		&mut self,
		length: u32,
	) -> Result<(IMFSample, IMFMediaBuffer), &'static str> {
		if (length as usize) > crate::screen::MAX_RAW_BYTES {
			return Err(FAILED);
		}
		// SAFETY: All COM calls run on the owning worker thread with bounded buffer sizes.
		#[allow(unsafe_code)]
		unsafe {
			for (cap, sample, buffer) in &mut self.cpu_inputs {
				if has_com_refcount(sample, 1) && has_com_refcount(buffer, 2) {
					if *cap < length {
						let new_buffer = MFCreateMemoryBuffer(length).map_err(|_| FAILED)?;
						sample.RemoveAllBuffers().map_err(|_| FAILED)?;
						sample.AddBuffer(&new_buffer).map_err(|_| FAILED)?;
						*cap = length;
						*buffer = new_buffer;
					}
					return Ok((sample.clone(), buffer.clone()));
				}
			}
			let buffer = MFCreateMemoryBuffer(length).map_err(|_| FAILED)?;
			let sample = MFCreateSample().map_err(|_| FAILED)?;
			sample.AddBuffer(&buffer).map_err(|_| FAILED)?;
			if self.cpu_inputs.len() < MAX_CPU_INPUT_SLOTS {
				self.cpu_inputs
					.push((length, sample.clone(), buffer.clone()));
			}
			Ok((sample, buffer))
		}
	}

	fn finish_encode_step(&mut self) -> Result<(Vec<u8>, bool), &'static str> {
		// Drain any already-queued events so an output ready immediately is not skipped when
		// the encoder already signalled another `METransformNeedInput`.
		self.drain_events()?;
		if self.have_output == 0 {
			// Pipelined GPU encoders (AMD AMF, Intel QSV, some NVENC drivers) buffer 1-2 frames
			// and emit `METransformNeedInput` instead of `METransformHaveOutput` while priming.
			self.wait_until(|encoder| encoder.have_output != 0 || encoder.need_input != 0)?;
		}
		if self.have_output != 0 {
			self.have_output -= 1;
			self.priming = 0;
			self.take_output()
		} else {
			self.priming = self.priming.saturating_add(1);
			if self.priming > MAX_PRIMING_FRAMES {
				return Err(FAILED);
			}
			Ok((Vec::new(), false))
		}
	}

	fn wait_for_input(&mut self) -> Result<(), &'static str> {
		self.wait_until(|encoder| encoder.need_input != 0)?;
		self.need_input -= 1;
		Ok(())
	}

	fn consume_completed_async_event(&mut self) -> Result<bool, &'static str> {
		if !self.begin_armed {
			return Ok(false);
		}
		let completed = {
			let mut state = self
				.event_signal
				.state
				.lock()
				.unwrap_or_else(PoisonError::into_inner);
			state.pending_result.take()
		};
		let Some(result) = completed else {
			return Ok(false);
		};
		self.begin_armed = false;
		// SAFETY: `EndGetEvent` pairs with our earlier `BeginGetEvent` on `self.events`.
		#[allow(unsafe_code)]
		let event = unsafe { self.events.EndGetEvent(&result.0) }.map_err(|_| FAILED)?;
		self.handle_event(&event)?;
		Ok(true)
	}

	fn drain_events(&mut self) -> Result<(), &'static str> {
		let _ = self.consume_completed_async_event()?;
		if self.begin_armed {
			// Media Foundation forbids calling `GetEvent` while a `BeginGetEvent` is pending.
			return Ok(());
		}
		loop {
			// SAFETY: Non-blocking event poll stays on the worker that owns this MFT.
			#[allow(unsafe_code)]
			let event = unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) };
			match event {
				Ok(event) => self.handle_event(&event)?,
				Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => return Ok(()),
				Err(_) => return Err(FAILED),
			}
		}
	}

	fn handle_event(&mut self, event: &IMFMediaEvent) -> Result<(), &'static str> {
		// SAFETY: Event access stays on the worker that owns this MFT.
		#[allow(unsafe_code)]
		unsafe {
			if event.GetStatus().map_err(|_| FAILED)?.is_err() {
				return Err(FAILED);
			}
			match event.GetType().map_err(|_| FAILED)? as i32 {
				kind if kind == METransformNeedInput.0 => self.need_input += 1,
				kind if kind == METransformHaveOutput.0 => self.have_output += 1,
				kind if kind == MEError.0 => return Err(FAILED),
				_ => {}
			}
		}
		Ok(())
	}

	/// Event-driven MFT event wait using `GetEvent(MF_EVENT_FLAG_NO_WAIT)` fast-check and
	/// `BeginGetEvent` + `Condvar::wait_timeout` (zero 1 ms polling sleeps).
	fn wait_until(&mut self, ready: impl Fn(&Self) -> bool) -> Result<(), &'static str> {
		let deadline = Instant::now() + MFT_EVENT_TIMEOUT;
		while !ready(self) {
			if self.begin_armed {
				if self.consume_completed_async_event()? {
					continue;
				}
			} else {
				// Fast path: grab immediately queued events without callback/mutex overhead.
				// SAFETY: No `BeginGetEvent` is outstanding (`!self.begin_armed`).
				#[allow(unsafe_code)]
				let event = unsafe { self.events.GetEvent(MF_EVENT_FLAG_NO_WAIT) };
				match event {
					Ok(event) => {
						self.handle_event(&event)?;
						continue;
					}
					Err(error) if error.code() == MF_E_NO_EVENTS_AVAILABLE => {
						// Arm one event-driven async notification and sleep on the Condvar.
						// SAFETY: `self.event_callback` is a valid MTA `IMFAsyncCallback` whose
						// `Invoke` delivers `IMFAsyncResult` into `self.event_signal`.
						#[allow(unsafe_code)]
						unsafe { self.events.BeginGetEvent(&self.event_callback, None) }
							.map_err(|_| FAILED)?;
						self.begin_armed = true;
					}
					Err(_) => return Err(FAILED),
				}
			}

			let mut state = self
				.event_signal
				.state
				.lock()
				.unwrap_or_else(PoisonError::into_inner);
			loop {
				if let Some(result) = state.pending_result.take() {
					drop(state);
					self.begin_armed = false;
					// SAFETY: Completes the armed `BeginGetEvent` on `self.events`.
					#[allow(unsafe_code)]
					let event = unsafe { self.events.EndGetEvent(&result.0) }.map_err(|_| FAILED)?;
					self.handle_event(&event)?;
					break;
				}
				let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
					return Err(FAILED);
				};
				let (guard, timeout) = self
					.event_signal
					.wake
					.wait_timeout(state, remaining)
					.unwrap_or_else(PoisonError::into_inner);
				state = guard;
				if timeout.timed_out() && state.pending_result.is_none() {
					return Err(FAILED);
				}
			}
		}
		Ok(())
	}

	fn take_output(&mut self) -> Result<(Vec<u8>, bool), &'static str> {
		// SAFETY: The output struct is fully initialized. We take ownership of either the
		// transform-provided sample or our reused sample before releasing its native fields.
		#[allow(unsafe_code)]
		unsafe {
			for attempt in 0..2 {
				let own = if self.provides_samples {
					None
				} else {
					let info = self.transform.GetOutputStreamInfo(0).map_err(|_| FAILED)?;
					let size = output_buffer_size(&info, self.max_buffer_bytes)?;
					let reuse = self
						.own_output
						.as_ref()
						.filter(|(cap, _)| *cap >= size)
						.map(|(_, sample)| sample.clone());
					let sample = match reuse {
						Some(sample) => {
							if let Ok(buffer) = sample.GetBufferByIndex(0) {
								let _ = buffer.SetCurrentLength(0);
							}
							sample
						}
						None => {
							let buffer = MFCreateMemoryBuffer(size).map_err(|_| FAILED)?;
							let sample = MFCreateSample().map_err(|_| FAILED)?;
							sample.AddBuffer(&buffer).map_err(|_| FAILED)?;
							self.own_output = Some((size, sample.clone()));
							sample
						}
					};
					Some(sample)
				};
				let mut output = MFT_OUTPUT_DATA_BUFFER {
					dwStreamID: 0,
					pSample: std::mem::ManuallyDrop::new(own.clone()),
					dwStatus: 0,
					pEvents: std::mem::ManuallyDrop::new(None),
				};
				let mut status = 0;
				let result =
					self.transform
						.ProcessOutput(0, std::slice::from_mut(&mut output), &mut status);
				let sample = std::mem::ManuallyDrop::into_inner(output.pSample).or(own);
				drop(std::mem::ManuallyDrop::into_inner(output.pEvents));
				match result {
					Ok(()) => {
						let sample = sample.ok_or(FAILED)?;
						let data = sample_bytes(&sample, self.max_bytes)?;
						if data.is_empty() {
							return Ok((Vec::new(), false));
						}
						crate::video::validate_source(&data).map_err(|_| FAILED)?;
						let keyframe = crate::video_receive::is_keyframe(&data);
						return Ok((data, keyframe));
					}
					Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE && attempt == 0 => {
						// Refresh negotiated output type and sample ownership flags once.
						if let Ok(updated) = self.transform.GetOutputAvailableType(0, 0) {
							let _ = self.transform.SetOutputType(0, &updated, 0);
						}
						let info = self.transform.GetOutputStreamInfo(0).map_err(|_| FAILED)?;
						self.provides_samples = info.dwFlags
							& (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
								| MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32)
							!= 0;
						self.own_output = None;
					}
					Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => {
						return Ok((Vec::new(), false));
					}
					Err(_) => return Err(FAILED),
				}
			}
			Err(FAILED)
		}
	}
}

impl Drop for Encoder {
	fn drop(&mut self) {
		{
			let mut state = self
				.event_signal
				.state
				.lock()
				.unwrap_or_else(PoisonError::into_inner);
			state.closed = true;
			state.pending_result = None;
		}
		// SAFETY: Stop immediately; unsent video is disposable and flushing avoids blocking teardown.
		#[allow(unsafe_code)]
		unsafe {
			let _ = self.transform.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
			let _ = self
				.transform
				.ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
		}
	}
}

struct OpenedCandidate {
	transform: IMFTransform,
	events: IMFMediaEventGenerator,
	codec: ICodecAPI,
	manager: Option<IMFDXGIDeviceManager>,
	device: Option<ID3D11Device>,
	activate: Activated,
	provides_samples: bool,
	d3d11_active: bool,
	max_buffer_bytes: usize,
}

/// # Safety
/// Must run on a thread with COM (`COINIT_MULTITHREADED`) and Media Foundation initialized.
#[allow(unsafe_code)]
unsafe fn open_candidate(
	candidate: IMFActivate,
	config: Config,
	external_d3d: Option<(&ID3D11Device, &IMFDXGIDeviceManager)>,
) -> Result<OpenedCandidate, &'static str> {
	// SAFETY: All MF/COM calls run on the initialized encoder worker thread; failed candidates
	// drop `activate` on early return to invoke `ShutdownObject`.
	unsafe {
		let activate = Activated(candidate);
		let transform: IMFTransform = activate.0.ActivateObject().map_err(|_| UNAVAILABLE)?;
		let attributes = transform.GetAttributes().map_err(|_| UNAVAILABLE)?;
		if attributes.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) == 0 {
			return Err(UNAVAILABLE);
		}
		attributes
			.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1)
			.map_err(|_| UNAVAILABLE)?;
		let _ = attributes.SetUINT32(&MF_LOW_LATENCY, 1);
		let codec: ICodecAPI = transform.cast().map_err(|_| UNAVAILABLE)?;
		configure_codec(&codec, config);

		// ALWAYS check `MF_SA_D3D11_AWARE` FIRST and bind `IMFDXGIDeviceManager` BEFORE
		// configuring output/input types so D3D11-aware hardware MFTs enter true GPU surface mode.
		let d3d11_aware = attributes.GetUINT32(&MF_SA_D3D11_AWARE).unwrap_or(0) != 0;
		let (mut device, mut manager, mut d3d11_active) = (None, None, false);

		if d3d11_aware {
			let d3d_pair = match external_d3d {
				Some((dev, mgr)) => Some((dev.clone(), mgr.clone())),
				None => create_dxgi_manager(),
			};
			if let Some((d3d, dxgi)) = d3d_pair
				&& transform
					.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, dxgi.as_raw() as usize)
					.is_ok()
			{
				if configure_types(&transform, config, true).is_ok() {
					device = Some(d3d);
					manager = Some(dxgi);
					d3d11_active = true;
				} else {
					let _ = transform.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, 0);
				}
			}
		}

		if !d3d11_active {
			configure_types(&transform, config, false)?;
			if let Some((dev, mgr)) = external_d3d {
				// Keep the capture device available for GPU preview even if MFT declined D3D11.
				device = Some(dev.clone());
				manager = Some(mgr.clone());
			}
		}

		let info = transform.GetOutputStreamInfo(0).map_err(|_| UNAVAILABLE)?;
		// cbSize is minimum output-buffer capacity, not the encoded sample length.
		// Permit a bounded raw-picture-sized allocation while keeping the transport's
		// compressed frame cap enforced by sample_bytes after ProcessOutput.
		let max_buffer_bytes = (config.width as usize)
			.checked_mul(config.height as usize)
			.and_then(|pixels| pixels.checked_mul(4))
			.filter(|bytes| *bytes <= crate::screen::MAX_RAW_BYTES)
			.ok_or(UNAVAILABLE)?
			.max(config.max_bytes);
		let provides_samples = info.dwFlags
			& (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
				| MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32)
			!= 0;
		if !provides_samples {
			output_buffer_size(&info, max_buffer_bytes)?;
		}
		let events = transform.cast().map_err(|_| UNAVAILABLE)?;
		transform
			.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
			.map_err(|_| UNAVAILABLE)?;
		transform
			.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
			.map_err(|_| UNAVAILABLE)?;
		Ok(OpenedCandidate {
			transform,
			events,
			codec,
			manager,
			device,
			activate,
			provides_samples,
			d3d11_active,
			max_buffer_bytes,
		})
	}
}

/// # Safety
/// Must be called on a live `ICodecAPI` on the owning worker thread.
#[allow(unsafe_code)]
unsafe fn configure_codec(codec: &ICodecAPI, config: Config) {
	// SAFETY: Setting advisory Media Foundation codec properties on a live `ICodecAPI`.
	unsafe {
		let _ = codec.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
		let _ = codec.SetValue(
			&CODECAPI_AVEncCommonRateControlMode,
			&VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
		);
		// Speed-oriented real-time preset minimizes GPU encoder/shader contention with games.
		let _ = codec.SetValue(&CODECAPI_AVEncCommonQualityVsSpeed, &VARIANT::from(35_u32));
		let _ = codec.SetValue(
			&CODECAPI_AVEncCommonMeanBitRate,
			&VARIANT::from(config.bit_rate),
		);
		let _ = codec.SetValue(
			&CODECAPI_AVEncCommonMaxBitRate,
			&VARIANT::from(config.bit_rate.saturating_mul(5) / 4),
		);
		let _ = codec.SetValue(
			&CODECAPI_AVEncCommonBufferSize,
			&VARIANT::from((config.bit_rate / 2).max(250_000)),
		);
		if config.profile == Profile::Main {
			let _ = codec.SetValue(&CODECAPI_AVEncH264CABACEnable, &VARIANT::from(true));
		}
		let _ = codec.SetValue(
			&CODECAPI_AVEncMPVDefaultBPictureCount,
			&VARIANT::from(0_u32),
		);
		let _ = codec.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(config.fps * 4));
	}
}

/// # Safety
/// Must be called on a live `IMFTransform` on the owning worker thread.
#[allow(unsafe_code)]
unsafe fn configure_types(
	transform: &IMFTransform,
	config: Config,
	d3d11_mode: bool,
) -> Result<(), &'static str> {
	// SAFETY: Creates and applies Media Foundation output/input media types on `transform`.
	unsafe {
		let output = video_type(config, MFVideoFormat_H264)?;
		output
			.SetUINT32(&MF_MT_AVG_BITRATE, config.bit_rate)
			.map_err(|_| UNAVAILABLE)?;
		// Advisory: an encoder that rejects the attribute keeps its own default profile.
		let _ = output.SetUINT32(
			&MF_MT_MPEG2_PROFILE,
			match config.profile {
				Profile::Baseline => eAVEncH264VProfile_Base.0 as u32,
				Profile::Main => eAVEncH264VProfile_Main.0 as u32,
			},
		);
		transform
			.SetOutputType(0, &output, 0)
			.map_err(|_| UNAVAILABLE)?;

		// In D3D11 surface mode the driver owns NV12 row pitch, so omit explicit stride first;
		// in CPU mode pass packed `config.width` first and fall back without it if rejected.
		let input = video_type(config, MFVideoFormat_NV12)?;
		if !d3d11_mode {
			let _ = input.SetUINT32(&MF_MT_DEFAULT_STRIDE, config.width);
		}
		if transform.SetInputType(0, &input, 0).is_err() {
			let fallback_input = video_type(config, MFVideoFormat_NV12)?;
			if d3d11_mode {
				let _ = fallback_input.SetUINT32(&MF_MT_DEFAULT_STRIDE, config.width);
			}
			transform
				.SetInputType(0, &fallback_input, 0)
				.map_err(|_| UNAVAILABLE)?;
		}
		Ok(())
	}
}

/// # Safety
/// Must be called with Media Foundation initialized.
#[allow(unsafe_code)]
unsafe fn create_dxgi_manager() -> Option<(ID3D11Device, IMFDXGIDeviceManager)> {
	// SAFETY: Creates a hardware D3D11 video device and registers it with `IMFDXGIDeviceManager`.
	unsafe {
		let mut device: Option<ID3D11Device> = None;
		D3D11CreateDevice(
			None,
			D3D_DRIVER_TYPE_HARDWARE,
			HMODULE::default(),
			D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
			None,
			D3D11_SDK_VERSION,
			Some(&mut device),
			None,
			None,
		)
		.ok()?;
		let device = device?;
		if let Ok(multithread) = device.cast::<ID3D11Multithread>() {
			let _ = multithread.SetMultithreadProtected(true);
		} else if let Ok(multithread) = device.cast::<ID3D10Multithread>() {
			let _ = multithread.SetMultithreadProtected(true);
		}
		let mut token = 0;
		let mut manager: Option<IMFDXGIDeviceManager> = None;
		MFCreateDXGIDeviceManager(&mut token, &mut manager).ok()?;
		let manager = manager?;
		manager.ResetDevice(&device, token).ok()?;
		Some((device, manager))
	}
}

#[allow(clippy::too_many_arguments)]
fn create_nv12_video_processor(
	video_device: &ID3D11VideoDevice,
	video_context: &ID3D11VideoContext,
	video_context1: Option<&ID3D11VideoContext1>,
	src_w: u32,
	src_h: u32,
	dst_w: u32,
	dst_h: u32,
	fps: u32,
) -> Result<(ID3D11VideoProcessorEnumerator, ID3D11VideoProcessor), &'static str> {
	let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
		InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
		InputFrameRate: DXGI_RATIONAL {
			Numerator: fps.max(1),
			Denominator: 1,
		},
		InputWidth: src_w,
		InputHeight: src_h,
		OutputFrameRate: DXGI_RATIONAL {
			Numerator: fps.max(1),
			Denominator: 1,
		},
		OutputWidth: dst_w,
		OutputHeight: dst_h,
		Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
	};
	// SAFETY: Valid video device and initialized progressive video-processor content descriptor.
	#[allow(unsafe_code)]
	let (enumerator, processor) = unsafe {
		let enumerator = video_device
			.CreateVideoProcessorEnumerator(&content_desc)
			.map_err(|_| UNAVAILABLE)?;
		let processor = video_device
			.CreateVideoProcessor(&enumerator, 0)
			.map_err(|_| UNAVAILABLE)?;
		(enumerator, processor)
	};

	let src_rect = RECT {
		left: 0,
		top: 0,
		right: src_w as i32,
		bottom: src_h as i32,
	};
	let dst_rect = letterbox_rect(src_w, src_h, dst_w, dst_h);
	let out_rect = RECT {
		left: 0,
		top: 0,
		right: dst_w as i32,
		bottom: dst_h as i32,
	};
	let black_bg = D3D11_VIDEO_COLOR {
		Anonymous: D3D11_VIDEO_COLOR_0 {
			RGBA: D3D11_VIDEO_COLOR_RGBA {
				R: 0.0,
				G: 0.0,
				B: 0.0,
				A: 1.0,
			},
		},
	};
	// SAFETY: Configures stream 0 rectangles, black letterbox fill, and full-RGB -> studio-BT.601
	// NV12 color spaces on the newly created `ID3D11VideoProcessor`.
	#[allow(unsafe_code)]
	unsafe {
		video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
		video_context.VideoProcessorSetOutputBackgroundColor(&processor, false, &black_bg);
		video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src_rect));
		video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst_rect));
		video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&out_rect));
		if let Some(vc1) = video_context1 {
			vc1.VideoProcessorSetStreamColorSpace1(
				&processor,
				0,
				DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
			);
			vc1.VideoProcessorSetOutputColorSpace1(
				&processor,
				DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P601,
			);
		} else {
			// Legacy D3D11_VIDEO_PROCESSOR_COLOR_SPACE bitfield:
			// stream: RGB_Range=0 (full), Nominal_Range=2 (0-255 -> bits 4..5).
			let in_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 2 << 4 };
			// output: YCbCr_Matrix=0 (BT.601), Nominal_Range=1 (16-235 -> bits 4..5).
			let out_cs = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 1 << 4 };
			video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &in_cs);
			video_context.VideoProcessorSetOutputColorSpace(&processor, &out_cs);
		}
	}
	Ok((enumerator, processor))
}

#[allow(clippy::too_many_arguments)]
fn create_preview_surface(
	device: &ID3D11Device,
	video_device: &ID3D11VideoDevice,
	video_context: &ID3D11VideoContext,
	video_context1: Option<&ID3D11VideoContext1>,
	src_w: u32,
	src_h: u32,
	dst_w: u32,
	dst_h: u32,
) -> Result<PreviewSurface, &'static str> {
	let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
		InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
		InputFrameRate: DXGI_RATIONAL {
			Numerator: 30,
			Denominator: 1,
		},
		InputWidth: src_w,
		InputHeight: src_h,
		OutputFrameRate: DXGI_RATIONAL {
			Numerator: 30,
			Denominator: 1,
		},
		OutputWidth: dst_w,
		OutputHeight: dst_h,
		Usage: D3D11_VIDEO_USAGE_OPTIMAL_SPEED,
	};
	let default_desc = D3D11_TEXTURE2D_DESC {
		Width: dst_w,
		Height: dst_h,
		MipLevels: 1,
		ArraySize: 1,
		Format: DXGI_FORMAT_B8G8R8A8_UNORM,
		SampleDesc: DXGI_SAMPLE_DESC {
			Count: 1,
			Quality: 0,
		},
		Usage: D3D11_USAGE_DEFAULT,
		BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
		CPUAccessFlags: 0,
		MiscFlags: 0,
	};
	let staging_desc = D3D11_TEXTURE2D_DESC {
		Width: dst_w,
		Height: dst_h,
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
	let src_rect = RECT {
		left: 0,
		top: 0,
		right: src_w as i32,
		bottom: src_h as i32,
	};
	let dst_rect = RECT {
		left: 0,
		top: 0,
		right: dst_w as i32,
		bottom: dst_h as i32,
	};
	// SAFETY: Creates tiny bounded `<= 640x360` BGRA DEFAULT + STAGING textures and video
	// processor on `device` for downscaled local preview readback.
	#[allow(unsafe_code)]
	unsafe {
		let enumerator = video_device
			.CreateVideoProcessorEnumerator(&content_desc)
			.map_err(|_| FAILED)?;
		let processor = video_device
			.CreateVideoProcessor(&enumerator, 0)
			.map_err(|_| FAILED)?;
		let mut default_tex: Option<ID3D11Texture2D> = None;
		device
			.CreateTexture2D(&default_desc, None, Some(&mut default_tex))
			.map_err(|_| FAILED)?;
		let default_tex = default_tex.ok_or(FAILED)?;
		let mut staging_tex: Option<ID3D11Texture2D> = None;
		device
			.CreateTexture2D(&staging_desc, None, Some(&mut staging_tex))
			.map_err(|_| FAILED)?;
		let staging_tex = staging_tex.ok_or(FAILED)?;
		let output_view = create_vp_output_view(video_device, &enumerator, &default_tex)?;
		video_context.VideoProcessorSetStreamAutoProcessingMode(&processor, 0, false);
		video_context.VideoProcessorSetStreamSourceRect(&processor, 0, true, Some(&src_rect));
		video_context.VideoProcessorSetStreamDestRect(&processor, 0, true, Some(&dst_rect));
		video_context.VideoProcessorSetOutputTargetRect(&processor, true, Some(&dst_rect));
		if let Some(vc1) = video_context1 {
			vc1.VideoProcessorSetStreamColorSpace1(
				&processor,
				0,
				DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
			);
			vc1.VideoProcessorSetOutputColorSpace1(
				&processor,
				DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709,
			);
		} else {
			let full_rgb = D3D11_VIDEO_PROCESSOR_COLOR_SPACE { _bitfield: 2 << 4 };
			video_context.VideoProcessorSetStreamColorSpace(&processor, 0, &full_rgb);
			video_context.VideoProcessorSetOutputColorSpace(&processor, &full_rgb);
		}
		Ok(PreviewSurface {
			src_w,
			src_h,
			dst_w,
			dst_h,
			default_tex,
			output_view,
			staging_tex,
			enumerator,
			processor,
		})
	}
}

fn create_nv12_surface(
	device: &ID3D11Device,
	width: u32,
	height: u32,
) -> Result<ID3D11Texture2D, &'static str> {
	for bind_flags in [
		(D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE).0 as u32,
		D3D11_BIND_RENDER_TARGET.0 as u32,
	] {
		let desc = D3D11_TEXTURE2D_DESC {
			Width: width,
			Height: height,
			MipLevels: 1,
			ArraySize: 1,
			Format: DXGI_FORMAT_NV12,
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
		// SAFETY: Valid D3D11 device and initialized NV12 DEFAULT texture descriptor.
		#[allow(unsafe_code)]
		let res = unsafe { device.CreateTexture2D(&desc, None, Some(&mut texture)) };
		if res.is_ok()
			&& let Some(texture) = texture
		{
			return Ok(texture);
		}
	}
	Err(UNAVAILABLE)
}

fn create_vp_input_view(
	video_device: &ID3D11VideoDevice,
	enumerator: &ID3D11VideoProcessorEnumerator,
	texture: &ID3D11Texture2D,
) -> Result<ID3D11VideoProcessorInputView, &'static str> {
	let desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
		FourCC: 0,
		ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
		Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
			Texture2D: D3D11_TEX2D_VPIV {
				MipSlice: 0,
				ArraySlice: 0,
			},
		},
	};
	let mut view: Option<ID3D11VideoProcessorInputView> = None;
	// SAFETY: `texture` and `enumerator` belong to `video_device`.
	#[allow(unsafe_code)]
	unsafe {
		video_device
			.CreateVideoProcessorInputView(texture, enumerator, &desc, Some(&mut view))
			.map_err(|_| FAILED)?;
	}
	view.ok_or(FAILED)
}

fn create_vp_output_view(
	video_device: &ID3D11VideoDevice,
	enumerator: &ID3D11VideoProcessorEnumerator,
	texture: &ID3D11Texture2D,
) -> Result<ID3D11VideoProcessorOutputView, &'static str> {
	let desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
		ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
		Anonymous: D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
			Texture2D: D3D11_TEX2D_VPOV { MipSlice: 0 },
		},
	};
	let mut view: Option<ID3D11VideoProcessorOutputView> = None;
	// SAFETY: `texture` and `enumerator` belong to `video_device`.
	#[allow(unsafe_code)]
	unsafe {
		video_device
			.CreateVideoProcessorOutputView(texture, enumerator, &desc, Some(&mut view))
			.map_err(|_| UNAVAILABLE)?;
	}
	view.ok_or(UNAVAILABLE)
}

/// Computes the centered aspect-preserving letterbox destination rect matching `convert.rs`.
fn letterbox_rect(src_w: u32, src_h: u32, dst_w: u32, dst_h: u32) -> RECT {
	let scale = (f64::from(dst_w) / f64::from(src_w)).min(f64::from(dst_h) / f64::from(src_h));
	let scaled_w = ((f64::from(src_w) * scale).round() as u32).clamp(1, dst_w);
	let scaled_h = ((f64::from(src_h) * scale).round() as u32).clamp(1, dst_h);
	let left = (dst_w - scaled_w) / 2;
	let top = (dst_h - scaled_h) / 2;
	RECT {
		left: left as i32,
		top: top as i32,
		right: (left + scaled_w) as i32,
		bottom: (top + scaled_h) as i32,
	}
}

fn fit_dimensions(src_w: u32, src_h: u32, max_w: u32, max_h: u32) -> (u32, u32) {
	if src_w <= max_w && src_h <= max_h {
		return (src_w.max(1), src_h.max(1));
	}
	let scale = (f64::from(max_w) / f64::from(src_w)).min(f64::from(max_h) / f64::from(src_h));
	(
		((f64::from(src_w) * scale).round() as u32).clamp(1, max_w),
		((f64::from(src_h) * scale).round() as u32).clamp(1, max_h),
	)
}

/// Checks whether a live COM object currently has exactly `expected` references.
///
/// # Safety
/// `object` must refer to a valid, live COM interface implementing `IUnknown`.
#[allow(unsafe_code)]
unsafe fn has_com_refcount<T: Interface>(object: &T, expected: u32) -> bool {
	// SAFETY: Every COM `Interface` derives from `IUnknown`. `ManuallyDrop` borrows the raw
	// pointer without taking ownership, and pairing `AddRef` immediately with `Release` leaves
	// the reference count unchanged while returning the post-release count.
	unsafe {
		let borrowed = std::mem::ManuallyDrop::new(IUnknown::from_raw(object.as_raw()));
		let _ = (Interface::vtable(&*borrowed).AddRef)(borrowed.as_raw());
		(Interface::vtable(&*borrowed).Release)(borrowed.as_raw()) == expected
	}
}

fn force_keyframe_value() -> VARIANT {
	VARIANT::from(1_u32)
}

fn output_buffer_size(info: &MFT_OUTPUT_STREAM_INFO, limit: usize) -> Result<u32, &'static str> {
	if info.cbSize == 0 || info.cbSize as usize > limit {
		return Err(FAILED);
	}
	Ok(info.cbSize)
}

/// # Safety
/// Must be called with COM and Media Foundation initialized.
#[allow(unsafe_code)]
unsafe fn hardware_encoders() -> Result<Vec<IMFActivate>, &'static str> {
	// SAFETY: Enumerates registered async hardware H.264 encoder MFTs and frees the `CoTaskMem`
	// array after transferring ownership of all `IMFActivate` pointers.
	unsafe {
		let input = MFT_REGISTER_TYPE_INFO {
			guidMajorType: MFMediaType_Video,
			guidSubtype: MFVideoFormat_NV12,
		};
		let output = MFT_REGISTER_TYPE_INFO {
			guidMajorType: MFMediaType_Video,
			guidSubtype: MFVideoFormat_H264,
		};
		let mut entries = std::ptr::null_mut();
		let mut count = 0;
		MFTEnumEx(
			MFT_CATEGORY_VIDEO_ENCODER,
			MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
			Some(&input),
			Some(&output),
			&mut entries,
			&mut count,
		)
		.map_err(|_| UNAVAILABLE)?;
		if entries.is_null() {
			return Err(UNAVAILABLE);
		}
		if count == 0 {
			CoTaskMemFree(Some(entries.cast()));
			return Err(UNAVAILABLE);
		}
		let entries_slice = std::slice::from_raw_parts_mut(entries, count as usize);
		let mut candidates = Vec::with_capacity(entries_slice.len());
		for entry in entries_slice {
			if let Some(activate) = entry.take() {
				candidates.push(activate);
			}
		}
		CoTaskMemFree(Some(entries.cast()));
		if candidates.is_empty() {
			return Err(UNAVAILABLE);
		}
		Ok(candidates)
	}
}

/// # Safety
/// Must be called with Media Foundation initialized.
#[allow(unsafe_code)]
unsafe fn video_type(config: Config, subtype: GUID) -> Result<IMFMediaType, &'static str> {
	// SAFETY: Creates and populates an `IMFMediaType` with bounded dimensions and BT.601 range.
	unsafe {
		let media_type = MFCreateMediaType().map_err(|_| UNAVAILABLE)?;
		media_type
			.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
			.map_err(|_| UNAVAILABLE)?;
		media_type
			.SetGUID(&MF_MT_SUBTYPE, &subtype)
			.map_err(|_| UNAVAILABLE)?;
		media_type
			.SetUINT64(
				&MF_MT_FRAME_SIZE,
				(u64::from(config.width) << 32) | u64::from(config.height),
			)
			.map_err(|_| UNAVAILABLE)?;
		media_type
			.SetUINT64(&MF_MT_FRAME_RATE, u64::from(config.fps) << 32 | 1)
			.map_err(|_| UNAVAILABLE)?;
		media_type
			.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, 1_u64 << 32 | 1)
			.map_err(|_| UNAVAILABLE)?;
		media_type
			.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)
			.map_err(|_| UNAVAILABLE)?;
		let _ = media_type.SetUINT32(&MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT601.0 as u32);
		let _ = media_type.SetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235.0 as u32);
		Ok(media_type)
	}
}

fn sample_bytes(sample: &IMFSample, max_bytes: usize) -> Result<Vec<u8>, &'static str> {
	// SAFETY: Length is bounded before allocation; Lock's pointer is borrowed until Unlock.
	#[allow(unsafe_code)]
	unsafe {
		if sample.GetTotalLength().map_err(|_| FAILED)? as usize > max_bytes {
			return Err(FAILED);
		}
		let buffer = sample.ConvertToContiguousBuffer().map_err(|_| FAILED)?;
		let mut data = std::ptr::null_mut();
		let mut capacity = 0;
		let mut length = 0;
		buffer
			.Lock(&mut data, Some(&mut capacity), Some(&mut length))
			.map_err(|_| FAILED)?;
		let result = if data.is_null() || length > capacity || length as usize > max_bytes {
			Err(FAILED)
		} else {
			Ok(std::slice::from_raw_parts(data, length as usize).to_vec())
		};
		buffer.Unlock().map_err(|_| FAILED)?;
		result
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use windows::Win32::Graphics::Direct3D11::D3D11_SUBRESOURCE_DATA;

	#[test]
	fn larger_native_buffer_does_not_relax_encoded_sample_limit() {
		let _runtime = Runtime::open().unwrap();
		let limit = crate::camera::MAX_ENCODED_BYTES;
		// Synthetic memory only: no transform, GPU, capture device or transport.
		// SAFETY: Synthetic MF memory buffer allocated with exact `capacity` and unlocked before use.
		#[allow(unsafe_code)]
		unsafe {
			let capacity = 640 * 480 * 3 / 2;
			assert!(capacity > limit);
			let buffer = MFCreateMemoryBuffer(capacity as u32).unwrap();
			let mut data = std::ptr::null_mut();
			buffer.Lock(&mut data, None, None).unwrap();
			std::ptr::write_bytes(data, 0x2a, capacity);
			buffer.Unlock().unwrap();
			buffer.SetCurrentLength(limit as u32).unwrap();
			let sample = MFCreateSample().unwrap();
			sample.AddBuffer(&buffer).unwrap();
			let encoded = sample_bytes(&sample, limit).unwrap();
			assert_eq!(encoded.len(), limit);
			assert!(encoded.iter().all(|&byte| byte == 0x2a));
			buffer.SetCurrentLength(limit as u32 + 1).unwrap();
			assert!(sample_bytes(&sample, limit).is_err());
		}

		{
			let mut info = MFT_OUTPUT_STREAM_INFO {
				dwFlags: 0,
				cbSize: 1280 * 720 * 3 / 2,
				cbAlignment: 0,
			};
			assert!(info.cbSize as usize > crate::camera::MAX_ENCODED_BYTES);
			assert_eq!(
				output_buffer_size(&info, 1280 * 720 * 4).unwrap(),
				info.cbSize
			);
			assert!(output_buffer_size(&info, 1024).is_err());
			info.cbSize = 0;
			assert!(output_buffer_size(&info, 1280 * 720 * 4).is_err());
			info.cbSize = u32::MAX;
			assert!(output_buffer_size(&info, 1280 * 720 * 4).is_err());
		}

		{
			let value = force_keyframe_value();
			assert_eq!(value.vt(), windows::Win32::System::Variant::VT_UI4);
			assert_eq!(u32::try_from(&value).unwrap(), 1);
		}

		// Verify letterbox rect geometry matches aspect-preserving centering.
		let pillar = letterbox_rect(640, 480, 1280, 720);
		assert_eq!(
			(pillar.left, pillar.top, pillar.right, pillar.bottom),
			(160, 0, 1120, 720)
		);
		let exact = letterbox_rect(1920, 1080, 1920, 1080);
		assert_eq!(
			(exact.left, exact.top, exact.right, exact.bottom),
			(0, 0, 1920, 1080)
		);
	}

	#[test]
	fn d3d11_video_processor_and_hw_mft_encode_synthetic_bgra_idr() {
		let _runtime = Runtime::open().unwrap();
		// SAFETY: Creates a hardware D3D11 device + DXGI manager on this test thread if a GPU exists.
		#[allow(unsafe_code)]
		let Some((device, manager)) = (unsafe { create_dxgi_manager() }) else {
			// Headless CI runner without hardware D3D11 video adapter.
			return;
		};
		let (w, h) = (640_u32, 360_u32);
		let mut pixels = vec![0_u8; w as usize * h as usize * 4];
		for y in 0..h as usize {
			for x in 0..w as usize {
				let off = (y * w as usize + x) * 4;
				pixels[off] = (x & 0xff) as u8;
				pixels[off + 1] = (y & 0xff) as u8;
				pixels[off + 2] = ((x + y) & 0xff) as u8;
				pixels[off + 3] = 255;
			}
		}
		let desc = D3D11_TEXTURE2D_DESC {
			Width: w,
			Height: h,
			MipLevels: 1,
			ArraySize: 1,
			Format: DXGI_FORMAT_B8G8R8A8_UNORM,
			SampleDesc: DXGI_SAMPLE_DESC {
				Count: 1,
				Quality: 0,
			},
			Usage: D3D11_USAGE_DEFAULT,
			BindFlags: (D3D11_BIND_SHADER_RESOURCE | D3D11_BIND_RENDER_TARGET).0 as u32,
			CPUAccessFlags: 0,
			MiscFlags: 0,
		};
		let init_data = D3D11_SUBRESOURCE_DATA {
			pSysMem: pixels.as_ptr().cast(),
			SysMemPitch: w * 4,
			SysMemSlicePitch: 0,
		};
		let mut bgra_tex: Option<ID3D11Texture2D> = None;
		// SAFETY: `pixels` stays alive for the duration of `CreateTexture2D`.
		#[allow(unsafe_code)]
		unsafe {
			device
				.CreateTexture2D(&desc, Some(&init_data), Some(&mut bgra_tex))
				.unwrap();
		}
		let bgra_tex = bgra_tex.unwrap();

		let config = Config {
			width: w,
			height: h,
			fps: 30,
			bit_rate: 1_500_000,
			max_bytes: crate::screen::MAX_ENCODED_BYTES,
			profile: Profile::Main,
		};
		let Ok(mut encoder) = Encoder::new_with_d3d11(config, device, manager) else {
			// No hardware H.264 MFT installed on this machine.
			return;
		};
		if !encoder.is_d3d11() {
			return;
		}

		// Encode synthetic BGRA textures through ID3D11VideoProcessor -> NV12 -> HW MFT.
		let mut idr = None;
		for attempt in 0..=MAX_PRIMING_FRAMES {
			let (data, is_keyframe) = encoder
				.encode_texture(&bgra_tex, w, h, attempt == 0)
				.unwrap();
			if !data.is_empty() {
				assert!(is_keyframe, "first encoded hardware output must be an IDR");
				assert!(data.len() <= config.max_bytes);
				assert!(crate::video::validate_source(&data).is_ok());
				assert!(crate::video_receive::is_keyframe(&data));
				idr = Some(data);
				break;
			}
		}
		assert!(
			idr.is_some(),
			"hardware MFT must produce a non-empty H.264 IDR"
		);
		assert!(encoder.has_retained_surface());

		// Idle-desktop keyframe re-encode directly from retained NV12 VRAM surface.
		let mut idle_out = Vec::new();
		for _ in 0..=MAX_PRIMING_FRAMES {
			let (data, _) = encoder.encode_last_keyframe().unwrap();
			if !data.is_empty() {
				assert!(crate::video::validate_source(&data).is_ok());
				idle_out = data;
				break;
			}
		}
		assert!(!idle_out.is_empty());

		// Tiny GPU preview helper produces bounded RGBA output with non-zero pixels.
		let mut preview = Vec::new();
		let (pw, ph) = encoder
			.preview_bgra(&bgra_tex, 320, 180, &mut preview)
			.unwrap();
		assert_eq!((pw, ph), (320, 180));
		assert_eq!(preview.len(), 320 * 180 * 4);
		assert!(preview.iter().any(|&b| b != 0 && b != 255));
	}
}
