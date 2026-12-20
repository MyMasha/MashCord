//! Windows attachment decoding. The caller owns validated, bounded network I/O; Media
//! Foundation receives an unnamed read-only stream, never a URL or an account token.
#![allow(unsafe_code)]

use std::{
	ffi::c_void,
	io::{Read, Seek, SeekFrom},
	marker::PhantomData,
	rc::Rc,
	sync::{Arc, Mutex, Weak},
};
use windows::{
	Win32::{
		Foundation::{E_FAIL, E_INVALIDARG, E_NOTIMPL, E_POINTER, HMODULE, S_FALSE, S_OK},
		Graphics::{
			Direct3D::D3D_DRIVER_TYPE_HARDWARE,
			Direct3D11::{
				D3D11_CPU_ACCESS_READ, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ,
				D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
				D3D11_USAGE_STAGING, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext,
				ID3D11Multithread, ID3D11Texture2D,
			},
			Dxgi::{
				Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC},
				DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
			},
		},
		Media::MediaFoundation::*,
		System::Com::{
			COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize, ISequentialStream_Impl, IStream,
			IStream_Impl, LOCKTYPE, STATFLAG, STATSTG, STGC, STGM_READ, STGTY_STREAM, STREAM_SEEK,
			STREAM_SEEK_CUR, STREAM_SEEK_END, STREAM_SEEK_SET, StructuredStorage::PROPVARIANT,
		},
	},
	core::{GUID, HRESULT, Interface, Ref, implement},
};

const MAX_BYTES: usize = 16 * 1024 * 1024;
const MAX_SECONDS: f64 = 2.0 * 60.0 * 60.0;
const VIDEO: u32 = MF_SOURCE_READER_FIRST_VIDEO_STREAM.0 as u32;
const ALL: u32 = MF_SOURCE_READER_ALL_STREAMS.0 as u32;
const UNSUPPORTED: &str = "This video format or codec is not supported by Windows.";
const INVALID: &str = "The video could not be decoded safely.";

use super::{
	BufferPool, Color, Info, Layout, MAX_FRAME_BYTES, Matrix, Picture, ReadSeek, Sample, pack_plane,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum OutputFormat {
	Nv12,
	Rgb32,
}

struct StagingSurface {
	texture: ID3D11Texture2D,
	width: u32,
	height: u32,
}

/// Process-wide multithread-protected D3D11 video device and DXGI device manager shared across
/// active Media Foundation decoders. Cached weakly so the COM objects release as soon as the
/// last active decoder drops (before `MFShutdown` / `CoUninitialize`).
pub(super) struct SharedD3d11 {
	pub(super) device: ID3D11Device,
	pub(super) manager: IMFDXGIDeviceManager,
}

// SAFETY: `ID3D11Device` is created with `ID3D11Multithread::SetMultithreadProtected(true)` and
// `IMFDXGIDeviceManager` is documented by Media Foundation as free-threaded across MTA threads.
unsafe impl Send for SharedD3d11 {}
// SAFETY: Same synchronization contract as `Send`: concurrent method calls across MTA decoder
// threads are serialized internally by D3D11 multithread protection and `IMFDXGIDeviceManager`.
unsafe impl Sync for SharedD3d11 {}

static SHARED_D3D11: Mutex<Weak<SharedD3d11>> = Mutex::new(Weak::new());

/// Returns whether `code` indicates D3D11 device loss requiring device recreation.
pub(super) fn is_device_lost(code: HRESULT) -> bool {
	code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET
}

/// Removes `failed` from the process-wide cache if it is still the cached instance, so the next
/// decoder recreates a clean D3D11 device after `DXGI_ERROR_DEVICE_REMOVED` / `RESET`.
pub(super) fn invalidate_shared_d3d11(failed: &Arc<SharedD3d11>) {
	let mut slot = SHARED_D3D11
		.lock()
		.unwrap_or_else(|poison| poison.into_inner());
	if slot
		.upgrade()
		.is_some_and(|current| Arc::ptr_eq(&current, failed))
	{
		*slot = Weak::new();
	}
}

/// Returns the shared process-wide D3D11 video device and DXGI device manager, creating one if
/// none is alive or if the cached device was removed/reset.
///
/// # Safety
/// Must be called on a thread that has initialized COM (`COINIT_MULTITHREADED`) and Media
/// Foundation (`Runtime::open`), and the returned `Arc` must be dropped before `Runtime` drops.
pub(super) unsafe fn shared_dxgi_manager() -> Option<Arc<SharedD3d11>> {
	let mut slot = SHARED_D3D11
		.lock()
		.unwrap_or_else(|poison| poison.into_inner());
	if let Some(existing) = slot.upgrade() {
		// SAFETY: `existing.device` is live for the duration of the strong Arc.
		if unsafe { existing.device.GetDeviceRemovedReason() }.is_ok() {
			return Some(existing);
		}
		*slot = Weak::new();
	}
	// SAFETY: Caller upholds COM/MF initialization on this thread.
	let (device, manager) = unsafe { dxgi_manager() }?;
	let shared = Arc::new(SharedD3d11 { device, manager });
	*slot = Arc::downgrade(&shared);
	Some(shared)
}

/// Extracts YCbCr colorimetry attributes from a Media Foundation video media type.
///
/// # Safety
/// `media` must be a valid Media Foundation media type on a thread with MF initialized.
pub(super) unsafe fn color_from_media_type(
	media: &IMFMediaType,
	fallback: Option<Color>,
	height: u32,
) -> Color {
	// SAFETY: Reading optional integer attributes from a live IMFMediaType.
	unsafe {
		let full_range = match media.GetUINT32(&MF_MT_VIDEO_NOMINAL_RANGE).ok() {
			Some(range) => range == MFNominalRange_0_255.0 as u32,
			None => fallback.is_some_and(|color| color.full_range),
		};
		let matrix = match media.GetUINT32(&MF_MT_YUV_MATRIX).ok() {
			Some(v) if v == MFVideoTransferMatrix_BT709.0 as u32 => Some(Matrix::Bt709),
			Some(v) if v == MFVideoTransferMatrix_BT601.0 as u32 => Some(Matrix::Bt601),
			Some(v)
				if v == MFVideoTransferMatrix_BT2020_10.0 as u32
					|| v == MFVideoTransferMatrix_BT2020_12.0 as u32 =>
			{
				Some(Matrix::Bt2020)
			}
			Some(v) if v == MFVideoTransferMatrix_SMPTE240M.0 as u32 => Some(Matrix::Smpte240m),
			_ => fallback.map(|color| color.matrix),
		};
		match matrix {
			Some(matrix) => Color { matrix, full_range },
			None => Color::untagged(height, full_range),
		}
	}
}

// Keep the reader and byte stream ahead of Runtime: COM objects must be released
// before MFShutdown/CoUninitialize. Rc also makes this actor thread-affine.
pub struct Decoder {
	reader: IMFSourceReader,
	_stream: IMFByteStream,
	staging: Option<StagingSurface>,
	context: Option<ID3D11DeviceContext>,
	shared_d3d: Option<Arc<SharedD3d11>>,
	_runtime: Runtime,
	pool: BufferPool,
	info: Info,
	video_index: u32,
	audio_index: Option<u32>,
	video_done: bool,
	audio_done: bool,
	format: OutputFormat,
	color: Color,
	width: u32,
	height: u32,
	stride: i32,
	buffer_height: u32,
	crop: (u32, u32),
	rotation: u32,
	staging_failed: bool,
}

/// A negotiated reader before the decoder takes ownership.
struct Parts {
	reader: IMFSourceReader,
	stream: IMFByteStream,
	info: Info,
	video_index: u32,
	audio_index: Option<u32>,
	format: OutputFormat,
	color: Color,
	width: u32,
	height: u32,
	buffer_height: u32,
	crop: (u32, u32),
	stride: i32,
	rotation: u32,
}

/// A D3D11 video device wrapped in a DXGI device manager, the handle Media Foundation needs
/// for DXVA decoding. `None` leaves the caller in software mode.
pub(super) unsafe fn dxgi_manager() -> Option<(ID3D11Device, IMFDXGIDeviceManager)> {
	unsafe {
		let mut device: Option<ID3D11Device> = None;
		D3D11CreateDevice(
			None,
			D3D_DRIVER_TYPE_HARDWARE,
			HMODULE::default(),
			D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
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
		}
		let mut token = 0;
		let mut manager: Option<IMFDXGIDeviceManager> = None;
		MFCreateDXGIDeviceManager(&mut token, &mut manager).ok()?;
		let manager = manager?;
		manager.ResetDevice(&device, token).ok()?;
		Some((device, manager))
	}
}

pub(super) struct Runtime(PhantomData<Rc<()>>);
impl Runtime {
	pub(super) fn open() -> Result<Self, &'static str> {
		// SAFETY: Called and dropped only on the dedicated decoder thread.
		unsafe {
			CoInitializeEx(None, COINIT_MULTITHREADED)
				.ok()
				.map_err(|_| UNSUPPORTED)?;
			if MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET).is_err() {
				CoUninitialize();
				return Err(UNSUPPORTED);
			}
		}
		Ok(Self(PhantomData))
	}
}
impl Drop for Runtime {
	fn drop(&mut self) {
		// SAFETY: Balanced successful initialization on this same thread, after COM fields drop.
		unsafe {
			let _ = MFShutdown();
			CoUninitialize();
		}
	}
}

impl Decoder {
	pub fn open(source: Box<dyn ReadSeek>) -> Result<Self, &'static str> {
		Self::with_pool(source, BufferPool::default())
	}

	/// Opens an attachment decoder whose decoded video frames reuse allocations from `pool`.
	pub fn with_pool(
		mut source: Box<dyn ReadSeek>,
		pool: BufferPool,
	) -> Result<Self, &'static str> {
		let length = source.seek(SeekFrom::End(0)).map_err(|_| INVALID)?;
		source.seek(SeekFrom::Start(0)).map_err(|_| INVALID)?;
		let mut header = [0_u8; 8];
		source.read_exact(&mut header).map_err(|_| INVALID)?;
		// Admit only the native MPEG-4/MOV and WebM/Matroska sources. Neither can resolve
		// external tracks because Media Foundation receives no base URL.
		let mp4 = matches!(
			&header[4..],
			b"ftyp" | b"moov" | b"mdat" | b"free" | b"skip" | b"wide"
		);
		let ebml = header[..4] == [0x1a, 0x45, 0xdf, 0xa3];
		if length < 8 || (!mp4 && !ebml) {
			return Err(UNSUPPORTED);
		}
		source.seek(SeekFrom::Start(0)).map_err(|_| INVALID)?;
		let runtime = Runtime::open()?;
		let stream: IStream = ReadStream {
			source: Arc::new(Mutex::new(source)),
			position: Mutex::new(0),
			length,
		}
		.into();
		// DXVA first when a video-capable GPU device exists; the software reader is the
		// fallback for anything the accelerated reader rejects.
		// SAFETY: COM/MF calls on the thread that initialized `runtime`; `hardware` drops before
		// `runtime` on every exit path.
		let mut hardware = unsafe { shared_dxgi_manager() };
		let mut error = UNSUPPORTED;
		for accelerated in [true, false] {
			if accelerated && hardware.is_none() {
				continue;
			}
			// SAFETY: Rewinding our own IStream between attempts.
			unsafe { stream.Seek(0, STREAM_SEEK_SET, None) }.map_err(|_| INVALID)?;
			let manager = hardware
				.as_ref()
				.filter(|_| accelerated)
				.map(|shared| &shared.manager);
			match Self::configure(&stream, manager) {
				Ok(parts) => {
					let shared_d3d = if accelerated { hardware.take() } else { None };
					// SAFETY: `device` is alive and multithread-protected for this runtime.
					let context = shared_d3d
						.as_ref()
						.and_then(|shared| unsafe { shared.device.GetImmediateContext().ok() });
					return Ok(Self {
						reader: parts.reader,
						_stream: parts.stream,
						staging: None,
						context,
						shared_d3d,
						_runtime: runtime,
						pool,
						info: parts.info,
						video_index: parts.video_index,
						audio_index: parts.audio_index,
						video_done: false,
						audio_done: parts.audio_index.is_none(),
						format: parts.format,
						color: parts.color,
						width: parts.width,
						height: parts.height,
						stride: parts.stride,
						buffer_height: parts.buffer_height,
						crop: parts.crop,
						rotation: parts.rotation,
						staging_failed: false,
					});
				}
				Err(failure) => error = failure,
			}
		}
		drop(hardware);
		Err(error)
	}

	/// Returns the bounded buffer pool used for decoded video frames.
	pub fn pool(&self) -> &BufferPool {
		&self.pool
	}

	fn configure(
		source: &IStream,
		manager: Option<&IMFDXGIDeviceManager>,
	) -> Result<Parts, &'static str> {
		// SAFETY: COM inputs remain live; out parameters are initialized. The OS
		// wrapper implements asynchronous IMFByteStream reads around our synchronized IStream.
		unsafe {
			let stream = MFCreateMFByteStreamOnStream(source).map_err(|_| UNSUPPORTED)?;
			let mut attributes = None;
			MFCreateAttributes(&mut attributes, 3).map_err(|_| UNSUPPORTED)?;
			let attributes = attributes.ok_or(INVALID)?;
			if let Some(manager) = manager {
				attributes
					.SetUINT32(&MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS, 1)
					.map_err(|_| UNSUPPORTED)?;
				attributes
					.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)
					.map_err(|_| UNSUPPORTED)?;
				attributes
					.SetUnknown(&MF_SOURCE_READER_D3D_MANAGER, manager)
					.map_err(|_| UNSUPPORTED)?;
			} else {
				attributes
					.SetUINT32(&MF_SOURCE_READER_ENABLE_ADVANCED_VIDEO_PROCESSING, 1)
					.map_err(|_| UNSUPPORTED)?;
			}
			let reader = MFCreateSourceReaderFromByteStream(&stream, &attributes)
				.map_err(|_| UNSUPPORTED)?;
			reader.SetStreamSelection(ALL, false).map_err(|_| INVALID)?;
			let native = reader
				.GetNativeMediaType(VIDEO, 0)
				.map_err(|_| UNSUPPORTED)?;
			let source_size = native.GetUINT64(&MF_MT_FRAME_SIZE).map_err(|_| INVALID)?;
			let (source_width, source_height) = ((source_size >> 32) as u32, source_size as u32);
			let (width, height) = super::playback_dimensions(source_width, source_height)?;
			let rotation = native.GetUINT32(&MF_MT_VIDEO_ROTATION).unwrap_or(0);
			if !matches!(rotation, 0 | 90 | 180 | 270) {
				return Err(UNSUPPORTED);
			}
			let native_color = color_from_media_type(&native, None, height);
			let mut video_index = None;
			let mut audio_index = None;
			for index in 0..32 {
				let media = match reader.GetNativeMediaType(index, 0) {
					Ok(media) => media,
					Err(error) if error.code() == MF_E_INVALIDSTREAMNUMBER => break,
					Err(_) => return Err(INVALID),
				};
				match media.GetGUID(&MF_MT_MAJOR_TYPE).map_err(|_| INVALID)? {
					kind if kind == MFMediaType_Video && video_index.is_none() => {
						video_index = Some(index)
					}
					kind if kind == MFMediaType_Audio && audio_index.is_none() => {
						audio_index = Some(index)
					}
					_ => (),
				}
			}
			let video_index = video_index.ok_or(UNSUPPORTED)?;
			// Prefer planar NV12 so colour conversion and rotation run on the GPU with 2.67x
			// less readback bandwidth; fall back to RGB32 only when NV12 is rejected.
			let scaling = (width, height) != (source_width, source_height);
			let format = {
				let nv12 = MFCreateMediaType().map_err(|_| INVALID)?;
				nv12.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
					.map_err(|_| INVALID)?;
				nv12.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)
					.map_err(|_| INVALID)?;
				if scaling {
					nv12.SetUINT64(
						&MF_MT_FRAME_SIZE,
						(u64::from(width) << 32) | u64::from(height),
					)
					.map_err(|_| INVALID)?;
				}
				if reader.SetCurrentMediaType(VIDEO, None, &nv12).is_ok() {
					OutputFormat::Nv12
				} else {
					let rgb32 = MFCreateMediaType().map_err(|_| INVALID)?;
					rgb32
						.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
						.map_err(|_| INVALID)?;
					rgb32
						.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_RGB32)
						.map_err(|_| INVALID)?;
					rgb32
						.SetUINT64(
							&MF_MT_FRAME_SIZE,
							(u64::from(width) << 32) | u64::from(height),
						)
						.map_err(|_| INVALID)?;
					reader
						.SetCurrentMediaType(VIDEO, None, &rgb32)
						.map_err(|_| UNSUPPORTED)?;
					OutputFormat::Rgb32
				}
			};
			if rotation != 0 {
				// Keep planes in coded orientation so GPU/fallback rotation applies track rotation
				// exactly once without the MF video processor also rotating the pixels.
				let extended = reader
					.cast::<IMFSourceReaderEx>()
					.map_err(|_| UNSUPPORTED)?;
				let mut disabled_processor_rotation = false;
				let mut saw_non_decoder = false;
				for index in 0..8 {
					let mut category = GUID::zeroed();
					let mut transform = None;
					if extended
						.GetTransformForStream(VIDEO, index, Some(&mut category), &mut transform)
						.is_err()
					{
						break;
					}
					if let Some(transform) = transform {
						if let Ok(control) = transform.cast::<IMFVideoProcessorControl>() {
							control
								.SetRotation(ROTATION_NONE)
								.map_err(|_| UNSUPPORTED)?;
							disabled_processor_rotation = true;
							break;
						}
						if category != MFT_CATEGORY_VIDEO_DECODER {
							saw_non_decoder = true;
						}
					}
				}
				if !disabled_processor_rotation
					&& (format == OutputFormat::Rgb32 || saw_non_decoder)
				{
					return Err(UNSUPPORTED);
				}
			}
			reader
				.SetStreamSelection(video_index, true)
				.map_err(|_| INVALID)?;
			let video = reader.GetCurrentMediaType(VIDEO).map_err(|_| INVALID)?;
			let expected_subtype = match format {
				OutputFormat::Nv12 => MFVideoFormat_NV12,
				OutputFormat::Rgb32 => MFVideoFormat_RGB32,
			};
			if video.GetGUID(&MF_MT_SUBTYPE).map_err(|_| INVALID)? != expected_subtype {
				return Err(INVALID);
			}
			let (buffer_width, buffer_height, crop) = output_aperture(&video, width, height)?;
			let stride = video
				.GetUINT32(&MF_MT_DEFAULT_STRIDE)
				.map(|x| x as i32)
				.or_else(|_| MFGetStrideForBitmapInfoHeader(expected_subtype.data1, buffer_width))
				.map_err(|_| INVALID)?;
			validate_stride(format, buffer_width, buffer_height, stride)?;
			let color = color_from_media_type(&video, Some(native_color), height);
			let mut sample_rate = 0;
			let mut channels = 0;
			if let Some(index) = audio_index {
				let audio = reader.GetNativeMediaType(index, 0).map_err(|_| INVALID)?;
				let native_rate = audio
					.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
					.map_err(|_| UNSUPPORTED)?;
				let native_channels = audio
					.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
					.map_err(|_| UNSUPPORTED)?;
				if !(1..=96_000).contains(&native_rate) || !(1..=2).contains(&native_channels) {
					return Err(UNSUPPORTED);
				}
				let audio = MFCreateMediaType().map_err(|_| INVALID)?;
				audio
					.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Audio)
					.map_err(|_| INVALID)?;
				audio
					.SetGUID(&MF_MT_SUBTYPE, &MFAudioFormat_Float)
					.map_err(|_| INVALID)?;
				reader
					.SetCurrentMediaType(index, None, &audio)
					.map_err(|_| UNSUPPORTED)?;
				reader
					.SetStreamSelection(index, true)
					.map_err(|_| INVALID)?;
				let audio = reader.GetCurrentMediaType(index).map_err(|_| INVALID)?;
				// The decoder may legitimately widen the stream: HE-AAC spectral-band
				// replication doubles the sample rate and parametric stereo widens
				// mono to stereo. Trust the negotiated float output, still bounded.
				sample_rate = audio
					.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
					.map_err(|_| INVALID)?;
				channels = audio
					.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
					.map_err(|_| INVALID)?;
				if !(1..=96_000).contains(&sample_rate) || !(1..=2).contains(&channels) {
					return Err(UNSUPPORTED);
				}
				if audio
					.GetUINT32(&MF_MT_AUDIO_BITS_PER_SAMPLE)
					.map_err(|_| INVALID)?
					!= 32
				{
					return Err(UNSUPPORTED);
				}
			}
			let duration = reader
				.GetPresentationAttribute(MF_SOURCE_READER_MEDIASOURCE.0 as u32, &MF_PD_DURATION)
				.map_err(|_| INVALID)?;
			let duration = u64::try_from(&duration).map_err(|_| INVALID)? as f64 / 10_000_000.0;
			if duration <= 0.0 || duration > MAX_SECONDS {
				return Err("Videos longer than two hours are not supported.");
			}
			let (display_width, display_height) = if rotation == 90 || rotation == 270 {
				(height, width)
			} else {
				(width, height)
			};
			Ok(Parts {
				reader,
				stream,
				info: Info {
					width: display_width,
					height: display_height,
					duration,
					sample_rate,
					channels: channels as u16,
				},
				video_index,
				audio_index,
				format,
				color,
				width,
				height,
				buffer_height,
				crop,
				stride,
				rotation,
			})
		}
	}

	pub fn info(&self) -> Info {
		self.info
	}

	pub fn seek(&mut self, seconds: f64) -> Result<(), &'static str> {
		if !seconds.is_finite() || seconds < 0.0 || seconds > self.info.duration {
			return Err(INVALID);
		}
		let position = PROPVARIANT::from((seconds * 10_000_000.0) as i64);
		// SAFETY: Live reader on its owner thread; scalar PROPVARIANT remains live for the call.
		unsafe {
			self.reader
				.SetStreamSelection(self.video_index, true)
				.map_err(|_| INVALID)?;
			if let Some(index) = self.audio_index {
				self.reader
					.SetStreamSelection(index, true)
					.map_err(|_| INVALID)?;
			}
			self.reader
				.SetCurrentPosition(&GUID::zeroed(), &position)
				.map_err(|_| "This video cannot seek to that position.")?;
		}
		self.video_done = false;
		self.audio_done = self.audio_index.is_none();
		Ok(())
	}

	pub fn read_video(&mut self) -> Result<Option<Sample>, &'static str> {
		self.read_from(self.video_index)
	}

	pub fn read_audio(&mut self) -> Result<Option<Sample>, &'static str> {
		match self.audio_index {
			Some(index) => self.read_from(index),
			None => Ok(None),
		}
	}

	fn read_from(&mut self, selector: u32) -> Result<Option<Sample>, &'static str> {
		for _ in 0..64 {
			if (self.video_done && self.audio_done)
				|| (selector == self.video_index && self.video_done)
				|| (Some(selector) == self.audio_index && self.audio_done)
			{
				return Ok(None);
			}
			let mut index = 0;
			let mut flags = 0;
			let mut timestamp = 0;
			let mut sample = None;
			// SAFETY: All output pointers refer to initialized locals. Decoding runs only on this actor thread.
			unsafe {
				self.reader.ReadSample(
					selector,
					0,
					Some(&mut index),
					Some(&mut flags),
					Some(&mut timestamp),
					Some(&mut sample),
				)
			}
			.map_err(|_| INVALID)?;
			if flags & MF_SOURCE_READERF_ERROR.0 as u32 != 0 {
				return Err(INVALID);
			}
			if flags & MF_SOURCE_READERF_CURRENTMEDIATYPECHANGED.0 as u32 != 0 {
				// Decoders commonly finish negotiating their output on the first
				// sample. Accept that notification only when our bounded layout holds.
				// SAFETY: Reading negotiated media type attributes on the decoder actor thread.
				unsafe {
					let media = self
						.reader
						.GetCurrentMediaType(index)
						.map_err(|_| INVALID)?;
					if index == self.video_index {
						let expected_subtype = match self.format {
							OutputFormat::Nv12 => MFVideoFormat_NV12,
							OutputFormat::Rgb32 => MFVideoFormat_RGB32,
						};
						if media.GetGUID(&MF_MT_SUBTYPE).map_err(|_| INVALID)? != expected_subtype {
							return Err(INVALID);
						}
						let (buffer_width, buffer_height, crop) =
							output_aperture(&media, self.width, self.height)?;
						self.buffer_height = buffer_height;
						self.crop = crop;
						self.staging_failed = false;
						self.stride = media
							.GetUINT32(&MF_MT_DEFAULT_STRIDE)
							.map(|x| x as i32)
							.or_else(|_| {
								MFGetStrideForBitmapInfoHeader(expected_subtype.data1, buffer_width)
							})
							.map_err(|_| INVALID)?;
						validate_stride(self.format, buffer_width, buffer_height, self.stride)?;
						self.color = color_from_media_type(&media, Some(self.color), self.height);
					} else if Some(index) == self.audio_index
						&& (media.GetGUID(&MF_MT_SUBTYPE).map_err(|_| INVALID)?
							!= MFAudioFormat_Float
							|| media
								.GetUINT32(&MF_MT_AUDIO_SAMPLES_PER_SECOND)
								.map_err(|_| INVALID)? != self.info.sample_rate
							|| media
								.GetUINT32(&MF_MT_AUDIO_NUM_CHANNELS)
								.map_err(|_| INVALID)? != u32::from(self.info.channels))
					{
						return Err(INVALID);
					}
				}
			}
			if flags & MF_SOURCE_READERF_ENDOFSTREAM.0 as u32 != 0 {
				if index == self.video_index {
					self.video_done = true;
				}
				if Some(index) == self.audio_index {
					self.audio_done = true;
				}
			}
			let Some(sample) = sample else {
				continue;
			};
			let pts = timestamp as f64 / 10_000_000.0;
			if !(-MAX_SECONDS..=MAX_SECONDS).contains(&pts) {
				return Err(INVALID);
			}
			if index == self.video_index {
				let picture = self.video_picture(&sample)?;
				return Ok(Some(Sample::Video { pts, picture }));
			}
			if Some(index) == self.audio_index {
				let bytes = sample_bytes(&sample, MAX_BYTES)?;
				let frame_bytes = usize::from(self.info.channels) * 4;
				if frame_bytes == 0
					|| bytes.len() % frame_bytes != 0
					|| bytes.len() / frame_bytes > self.info.sample_rate as usize
				{
					return Err(INVALID);
				}
				let frames = bytes
					.chunks_exact(frame_bytes)
					.map(|frame| {
						let left = f32::from_le_bytes(frame[0..4].try_into().unwrap());
						let right = if self.info.channels == 2 {
							f32::from_le_bytes(frame[4..8].try_into().unwrap())
						} else {
							left
						};
						[left, right].map(|x| {
							if x.is_finite() {
								x.clamp(-1.0, 1.0)
							} else {
								0.0
							}
						})
					})
					.collect();
				return Ok(Some(Sample::Audio { pts, frames }));
			}
		}
		Err(INVALID)
	}

	fn video_picture(&mut self, sample: &IMFSample) -> Result<Picture, &'static str> {
		match self.format {
			OutputFormat::Nv12 => {
				if let Some(Ok(picture)) = self.nv12_from_dxgi(sample) {
					return Ok(picture);
				}
				self.nv12_from_sample(sample)
			}
			OutputFormat::Rgb32 => {
				let rgba = self.rgb32_from_sample(sample)?;
				let picture = Picture {
					width: self.info.width,
					height: self.info.height,
					layout: Layout::Rgba,
					color: Color::WEBRTC,
					rotation: 0,
					data: rgba,
				};
				picture.is_valid().then_some(picture).ok_or(INVALID)
			}
		}
	}

	/// Reads a DXVA `IMFDXGIBuffer` NV12 surface through one persistent D3D11 staging texture,
	/// avoiding per-frame staging allocation inside MF's `Lock2DSize` / `ConvertToContiguousBuffer`.
	fn nv12_from_dxgi(&mut self, sample: &IMFSample) -> Option<Result<Picture, &'static str>> {
		if self.staging_failed {
			return None;
		}
		let (shared, context) = (self.shared_d3d.as_ref()?, self.context.as_ref()?);
		// SAFETY: All COM/D3D11 operations run on this single decoder actor thread; `Map` is
		// paired with `Unmap` before returning and mapped slice bounds are checked against
		// `MAX_FRAME_BYTES` and `desc` dimensions.
		unsafe {
			let buffer = sample.GetBufferByIndex(0).ok()?;
			let dxgi = buffer.cast::<IMFDXGIBuffer>().ok()?;
			let mut raw = std::ptr::null_mut();
			dxgi.GetResource(&ID3D11Texture2D::IID, &mut raw).ok()?;
			if raw.is_null() {
				return None;
			}
			let source = ID3D11Texture2D::from_raw(raw);
			let subresource = dxgi.GetSubresourceIndex().ok()?;
			let mut desc = D3D11_TEXTURE2D_DESC::default();
			source.GetDesc(&mut desc);
			if desc.Format != DXGI_FORMAT_NV12
				|| desc.Width < self.width.saturating_add(self.crop.0)
				|| desc.Height < self.height.saturating_add(self.crop.1)
			{
				return None;
			}
			let need_new = self
				.staging
				.as_ref()
				.is_none_or(|s| s.width != desc.Width || s.height != desc.Height);
			if need_new {
				let staging_desc = D3D11_TEXTURE2D_DESC {
					Width: desc.Width,
					Height: desc.Height,
					MipLevels: 1,
					ArraySize: 1,
					Format: DXGI_FORMAT_NV12,
					SampleDesc: DXGI_SAMPLE_DESC {
						Count: 1,
						Quality: 0,
					},
					Usage: D3D11_USAGE_STAGING,
					BindFlags: 0,
					CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
					MiscFlags: 0,
				};
				let mut texture = None;
				if let Err(err) =
					shared
						.device
						.CreateTexture2D(&staging_desc, None, Some(&mut texture))
				{
					if is_device_lost(err.code()) || shared.device.GetDeviceRemovedReason().is_err()
					{
						invalidate_shared_d3d11(shared);
					}
					self.staging_failed = true;
					return None;
				}
				self.staging = Some(StagingSurface {
					texture: texture?,
					width: desc.Width,
					height: desc.Height,
				});
			}
			let staging = self.staging.as_ref()?;
			context.CopySubresourceRegion(&staging.texture, 0, 0, 0, 0, &source, subresource, None);
			let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
			if let Err(err) = context.Map(&staging.texture, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
			{
				if is_device_lost(err.code()) || shared.device.GetDeviceRemovedReason().is_err() {
					invalidate_shared_d3d11(shared);
				}
				return None;
			}
			let stride = mapped.RowPitch as usize;
			let total = stride.checked_mul(desc.Height as usize).and_then(|luma| {
				luma.checked_add(stride.checked_mul(desc.Height.div_ceil(2) as usize)?)
			});
			let result = if mapped.pData.is_null()
				|| total.is_none_or(|bytes| bytes > MAX_FRAME_BYTES)
			{
				Err(INVALID)
			} else {
				let slice = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total.unwrap());
				pack_nv12_picture(
					slice,
					desc.Height,
					stride,
					self.width,
					self.height,
					self.crop,
					self.color,
					self.rotation as u16,
					&self.pool,
				)
			};
			context.Unmap(&staging.texture, 0);
			Some(result)
		}
	}

	fn nv12_from_sample(&self, sample: &IMFSample) -> Result<Picture, &'static str> {
		// SAFETY: Sample total length is bounded before locking; every Lock/Lock2D/Lock2DSize
		// is balanced by Unlock/Unlock2D before returning, and all slice offsets/lengths are
		// validated against reported buffer sizes.
		unsafe {
			if sample.GetTotalLength().map_err(|_| INVALID)? as usize > MAX_FRAME_BYTES {
				return Err(INVALID);
			}
			let buffer = sample.ConvertToContiguousBuffer().map_err(|_| INVALID)?;
			let dxgi_height = dxgi_texture_height(&buffer);
			if let Ok(surface) = buffer.cast::<IMF2DBuffer2>() {
				let mut top = std::ptr::null_mut();
				let mut start = std::ptr::null_mut();
				let mut stride = 0;
				let mut length = 0;
				surface
					.Lock2DSize(
						MF2DBuffer_LockFlags_Read,
						&mut top,
						&mut stride,
						&mut start,
						&mut length,
					)
					.map_err(|_| INVALID)?;
				let result = (|| {
					if start.is_null()
						|| top.is_null() || stride <= 0
						|| length as usize > MAX_FRAME_BYTES
					{
						return Err(INVALID);
					}
					let pitch = stride as usize;
					let top_offset = (top as usize).checked_sub(start as usize).ok_or(INVALID)?;
					let avail = (length as usize).checked_sub(top_offset).ok_or(INVALID)?;
					let plane_height =
						choose_nv12_plane_height(self.buffer_height, dxgi_height, pitch, avail)?;
					validate_stride(
						OutputFormat::Nv12,
						self.width.saturating_add(self.crop.0),
						plane_height,
						stride,
					)?;
					let needed = nv12_surface_bytes(pitch, plane_height).ok_or(INVALID)?;
					if needed > avail {
						return Err(INVALID);
					}
					pack_nv12_picture(
						std::slice::from_raw_parts(top, needed),
						plane_height,
						pitch,
						self.width,
						self.height,
						self.crop,
						self.color,
						self.rotation as u16,
						&self.pool,
					)
				})();
				surface.Unlock2D().map_err(|_| INVALID)?;
				return result;
			}
			if let Ok(surface) = buffer.cast::<IMF2DBuffer>() {
				let mut top = std::ptr::null_mut();
				let mut stride = 0;
				surface.Lock2D(&mut top, &mut stride).map_err(|_| INVALID)?;
				let result = (|| {
					if top.is_null() || stride <= 0 {
						return Err(INVALID);
					}
					let plane_height = dxgi_height
						.filter(|h| *h >= self.buffer_height)
						.unwrap_or(self.buffer_height);
					let pitch = validate_stride(
						OutputFormat::Nv12,
						self.width.saturating_add(self.crop.0),
						plane_height,
						stride,
					)?;
					let needed = nv12_surface_bytes(pitch, plane_height).ok_or(INVALID)?;
					if needed > MAX_FRAME_BYTES {
						return Err(INVALID);
					}
					pack_nv12_picture(
						std::slice::from_raw_parts(top, needed),
						plane_height,
						pitch,
						self.width,
						self.height,
						self.crop,
						self.color,
						self.rotation as u16,
						&self.pool,
					)
				})();
				surface.Unlock2D().map_err(|_| INVALID)?;
				return result;
			}
			let mut data = std::ptr::null_mut();
			let mut capacity = 0;
			let mut length = 0;
			buffer
				.Lock(&mut data, Some(&mut capacity), Some(&mut length))
				.map_err(|_| INVALID)?;
			let result = (|| {
				if length > capacity
					|| length as usize > MAX_FRAME_BYTES
					|| (length != 0 && data.is_null())
					|| self.stride <= 0
				{
					return Err(INVALID);
				}
				let pitch = self.stride as usize;
				let plane_height = choose_nv12_plane_height(
					self.buffer_height,
					dxgi_height,
					pitch,
					length as usize,
				)?;
				pack_nv12_picture(
					std::slice::from_raw_parts(data, length as usize),
					plane_height,
					pitch,
					self.width,
					self.height,
					self.crop,
					self.color,
					self.rotation as u16,
					&self.pool,
				)
			})();
			buffer.Unlock().map_err(|_| INVALID)?;
			result
		}
	}

	fn rgb32_from_sample(&self, sample: &IMFSample) -> Result<Vec<u8>, &'static str> {
		let convert = |bytes: &[u8], stride| {
			rgba_frame_into(
				bytes,
				self.width,
				self.height,
				stride,
				self.rotation,
				self.buffer_height,
				self.crop,
				&self.pool,
			)
		};
		// The media type's default stride describes a linear buffer, not necessarily the
		// GPU surface. Read the actual top scanline/pitch so DXVA cannot flip the picture.
		// SAFETY: Lock2DSize / Lock supplies the accessible allocation; validate every offset and
		// length before borrowing it, then release the read-only lock after conversion.
		unsafe {
			if sample.GetTotalLength().map_err(|_| INVALID)? as usize > MAX_FRAME_BYTES {
				return Err(INVALID);
			}
			let buffer = sample.ConvertToContiguousBuffer().map_err(|_| INVALID)?;
			if let Ok(surface) = buffer.cast::<IMF2DBuffer2>() {
				let mut top = std::ptr::null_mut();
				let mut start = std::ptr::null_mut();
				let mut stride = 0;
				let mut length = 0;
				surface
					.Lock2DSize(
						MF2DBuffer_LockFlags_Read,
						&mut top,
						&mut stride,
						&mut start,
						&mut length,
					)
					.map_err(|_| INVALID)?;
				let result = (|| {
					if start.is_null() || top.is_null() || length as usize > MAX_FRAME_BYTES {
						return Err(INVALID);
					}
					let pitch = validate_stride(
						OutputFormat::Rgb32,
						self.width.saturating_add(self.crop.0),
						self.buffer_height,
						stride,
					)?;
					let top_offset = (top as usize).checked_sub(start as usize).ok_or(INVALID)?;
					let bottom_up_offset = if stride < 0 {
						pitch * (self.buffer_height as usize - 1)
					} else {
						0
					};
					let first = top_offset.checked_sub(bottom_up_offset).ok_or(INVALID)?;
					let size = pitch * self.buffer_height as usize;
					if first
						.checked_add(size)
						.is_none_or(|end| end > length as usize)
					{
						return Err(INVALID);
					}
					convert(std::slice::from_raw_parts(start.add(first), size), stride)
				})();
				surface.Unlock2D().map_err(|_| INVALID)?;
				return result;
			}
			let mut data = std::ptr::null_mut();
			let mut capacity = 0;
			let mut length = 0;
			buffer
				.Lock(&mut data, Some(&mut capacity), Some(&mut length))
				.map_err(|_| INVALID)?;
			let result = if length > capacity
				|| length as usize > MAX_FRAME_BYTES
				|| (length != 0 && data.is_null())
			{
				Err(INVALID)
			} else {
				convert(
					std::slice::from_raw_parts(data, length as usize),
					self.stride,
				)
			};
			buffer.Unlock().map_err(|_| INVALID)?;
			result
		}
	}
}

/// Queries the backing `ID3D11Texture2D` height when `buffer` wraps a DXGI surface.
///
/// # Safety
/// `buffer` must be a live Media Foundation buffer on a thread with COM/MF initialized.
unsafe fn dxgi_texture_height(buffer: &IMFMediaBuffer) -> Option<u32> {
	// SAFETY: Plain COM query on a live MF buffer.
	unsafe {
		let dxgi = buffer.cast::<IMFDXGIBuffer>().ok()?;
		let mut raw = std::ptr::null_mut();
		dxgi.GetResource(&ID3D11Texture2D::IID, &mut raw).ok()?;
		if raw.is_null() {
			return None;
		}
		let texture = ID3D11Texture2D::from_raw(raw);
		let mut desc = D3D11_TEXTURE2D_DESC::default();
		texture.GetDesc(&mut desc);
		Some(desc.Height)
	}
}

fn nv12_surface_bytes(pitch: usize, height: u32) -> Option<usize> {
	let luma = pitch.checked_mul(height as usize)?;
	let chroma = pitch.checked_mul(height.div_ceil(2) as usize)?;
	luma.checked_add(chroma)
}

fn choose_nv12_plane_height(
	buffer_height: u32,
	dxgi_height: Option<u32>,
	pitch: usize,
	avail: usize,
) -> Result<u32, &'static str> {
	if let Some(h) = dxgi_height
		&& h >= buffer_height
		&& nv12_surface_bytes(pitch, h).is_some_and(|bytes| bytes <= avail)
	{
		return Ok(h);
	}
	Ok(buffer_height)
}

#[allow(clippy::too_many_arguments)]
fn pack_nv12_picture(
	bytes: &[u8],
	plane_height: u32,
	stride: usize,
	width: u32,
	height: u32,
	crop: (u32, u32),
	color: Color,
	rotation: u16,
	pool: &BufferPool,
) -> Result<Picture, &'static str> {
	let (x0, y0) = (crop.0 as usize, crop.1 as usize);
	let (w, h) = (width as usize, height as usize);
	let bh = plane_height as usize;
	let luma_len = stride.checked_mul(bh).ok_or(INVALID)?;
	let chroma_len = stride.checked_mul(bh.div_ceil(2)).ok_or(INVALID)?;
	let total = luma_len.checked_add(chroma_len).ok_or(INVALID)?;
	if x0.checked_add(w).is_none_or(|end| end > stride)
		|| y0.checked_add(h).is_none_or(|end| end > bh)
		|| bytes.len() < total
	{
		return Err(INVALID);
	}
	let (odd_x, odd_y) = (x0 % 2, y0 % 2);
	if odd_x + odd_y > 0 {
		let aligned = pack_nv12_picture(
			bytes,
			plane_height,
			stride,
			width + odd_x as u32,
			height + odd_y as u32,
			(crop.0 - odd_x as u32, crop.1 - odd_y as u32),
			color,
			0,
			pool,
		)?;
		let (aligned_w, _, rgba) = aligned.to_rgba().ok_or(INVALID)?;
		pool.recycle(aligned.data);
		let mut trimmed = pool.take(w * h * 4);
		for row in rgba
			.chunks_exact(aligned_w as usize * 4)
			.skip(odd_y)
			.take(h)
		{
			trimmed.extend_from_slice(&row[odd_x * 4..][..w * 4]);
		}
		let picture = Picture {
			width,
			height,
			layout: Layout::Rgba,
			color,
			rotation,
			data: trimmed,
		};
		return picture.is_valid().then_some(picture).ok_or(INVALID);
	}
	let (luma, chroma) = bytes.split_at(luma_len);
	let len = Layout::Nv12.len(width, height).ok_or(INVALID)?;
	let mut data = pool.take(len);
	pack_plane(&mut data, &luma[y0 * stride + x0..], stride, w, h)
		.and_then(|()| {
			pack_plane(
				&mut data,
				&chroma[(y0 / 2) * stride + x0..],
				stride,
				w.div_ceil(2) * 2,
				h.div_ceil(2),
			)
		})
		.ok_or(INVALID)?;
	let picture = Picture {
		width,
		height,
		layout: Layout::Nv12,
		color,
		rotation,
		data,
	};
	picture.is_valid().then_some(picture).ok_or(INVALID)
}

fn validate_stride(
	format: OutputFormat,
	width: u32,
	height: u32,
	stride: i32,
) -> Result<usize, &'static str> {
	if height == 0 {
		return Err(INVALID);
	}
	match format {
		OutputFormat::Nv12 => {
			if stride <= 0 {
				return Err(INVALID);
			}
			let pitch = stride as usize;
			let min_row = (width as usize).max(width.div_ceil(2) as usize * 2);
			let total = nv12_surface_bytes(pitch, height).ok_or(INVALID)?;
			if pitch < min_row || total > MAX_FRAME_BYTES {
				return Err(INVALID);
			}
			Ok(pitch)
		}
		OutputFormat::Rgb32 => {
			let pitch = stride.unsigned_abs() as usize;
			if pitch < width as usize * 4 || pitch > MAX_FRAME_BYTES / height as usize {
				return Err(INVALID);
			}
			Ok(pitch)
		}
	}
}

fn output_aperture(
	media: &IMFMediaType,
	width: u32,
	height: u32,
) -> Result<(u32, u32, (u32, u32)), &'static str> {
	// SAFETY: Reading frame size and optional aperture blobs from a live media type.
	unsafe {
		let size = media.GetUINT64(&MF_MT_FRAME_SIZE).map_err(|_| INVALID)?;
		let (bw, bh) = ((size >> 32) as u32, size as u32);
		if bw < width
			|| bh < height
			|| bw > width.div_ceil(64) * 64
			|| bh > height.div_ceil(64) * 64
		{
			return Err(INVALID);
		}
		let mut crop = (0, 0);
		for key in [MF_MT_MINIMUM_DISPLAY_APERTURE, MF_MT_GEOMETRIC_APERTURE] {
			let mut bytes = [0_u8; std::mem::size_of::<MFVideoArea>()];
			let mut size = 0;
			if media.GetBlob(&key, &mut bytes, Some(&mut size)).is_ok() {
				if size as usize != bytes.len() {
					return Err(INVALID);
				}
				// MFVideoArea contains only integer fields; the fixed-size byte copy can be unaligned.
				let area = std::ptr::read_unaligned(bytes.as_ptr().cast::<MFVideoArea>());
				if area.OffsetX.value < 0
					|| area.OffsetY.value < 0
					|| area.OffsetX.fract != 0
					|| area.OffsetY.fract != 0
					|| area.Area.cx != width as i32
					|| area.Area.cy != height as i32
				{
					return Err(INVALID);
				}
				crop = (area.OffsetX.value as u32, area.OffsetY.value as u32);
				break;
			}
		}
		if crop.0 + width > bw || crop.1 + height > bh {
			return Err(INVALID);
		}
		Ok((bw, bh, crop))
	}
}

#[allow(clippy::too_many_arguments)]
fn rgba_frame_into(
	bytes: &[u8],
	width: u32,
	height: u32,
	stride: i32,
	rotation: u32,
	buffer_height: u32,
	crop: (u32, u32),
	pool: &BufferPool,
) -> Result<Vec<u8>, &'static str> {
	let pitch = validate_stride(OutputFormat::Rgb32, width + crop.0, buffer_height, stride)?;
	if bytes.len() < pitch * buffer_height as usize || crop.1 + height > buffer_height {
		return Err(INVALID);
	}
	let (w, h) = (width as usize, height as usize);
	let out_width = if rotation == 90 || rotation == 270 {
		h
	} else {
		w
	};
	let mut rgba = pool.take(w * h * 4);
	rgba.resize(w * h * 4, 0);
	for y in 0..h {
		let row = if stride < 0 {
			buffer_height as usize - 1 - y - crop.1 as usize
		} else {
			y + crop.1 as usize
		};
		for x in 0..w {
			let (dx, dy) = match rotation {
				90 => (h - 1 - y, x),
				180 => (w - 1 - x, h - 1 - y),
				270 => (y, w - 1 - x),
				_ => (x, y),
			};
			let source = row * pitch + (x + crop.0 as usize) * 4;
			let target = (dy * out_width + dx) * 4;
			rgba[target..target + 4].copy_from_slice(&[
				bytes[source + 2],
				bytes[source + 1],
				bytes[source],
				255,
			]);
		}
	}
	Ok(rgba)
}

#[cfg(test)]
fn rgba_frame(
	bytes: &[u8],
	width: u32,
	height: u32,
	stride: i32,
	rotation: u32,
	buffer_height: u32,
	crop: (u32, u32),
) -> Result<Vec<u8>, &'static str> {
	rgba_frame_into(
		bytes,
		width,
		height,
		stride,
		rotation,
		buffer_height,
		crop,
		&BufferPool::default(),
	)
}

fn sample_bytes(sample: &IMFSample, max: usize) -> Result<Vec<u8>, &'static str> {
	// SAFETY: Native length is checked before allocating/combining. Lock's pointer is
	// borrowed only until Unlock, and the copy length is validated against capacity.
	unsafe {
		if sample.GetTotalLength().map_err(|_| INVALID)? as usize > max {
			return Err(INVALID);
		}
		let buffer = sample.ConvertToContiguousBuffer().map_err(|_| INVALID)?;
		let mut data = std::ptr::null_mut();
		let mut capacity = 0;
		let mut length = 0;
		buffer
			.Lock(&mut data, Some(&mut capacity), Some(&mut length))
			.map_err(|_| INVALID)?;
		let result =
			if length > capacity || length as usize > max || (length != 0 && data.is_null()) {
				Err(INVALID)
			} else if length == 0 {
				Ok(Vec::new())
			} else {
				Ok(std::slice::from_raw_parts(data, length as usize).to_vec())
			};
		buffer.Unlock().map_err(|_| INVALID)?;
		result
	}
}

/// Shared bounded source, independent cursor per COM clone. All blocking reads are
/// serialized outside rendering/audio callbacks. The OS supplies async byte-stream glue.
#[implement(IStream)]
struct ReadStream {
	source: Arc<Mutex<Box<dyn ReadSeek>>>,
	position: Mutex<u64>,
	length: u64,
}
impl ISequentialStream_Impl for ReadStream_Impl {
	fn Read(&self, pv: *mut c_void, cb: u32, pcbread: *mut u32) -> HRESULT {
		// SAFETY: COM Read gives writable storage of cb bytes; a null pointer is
		// accepted only for an empty read. Out count is optional per ISequentialStream.
		unsafe {
			if !pcbread.is_null() {
				*pcbread = 0;
			}
		}
		if cb as usize > MAX_BYTES {
			return E_INVALIDARG;
		}
		if cb == 0 {
			return S_OK;
		}
		if pv.is_null() {
			return E_POINTER;
		}
		let Ok(mut position) = self.position.lock() else {
			return E_FAIL;
		};
		let Ok(mut source) = self.source.lock() else {
			return E_FAIL;
		};
		if source.seek(SeekFrom::Start(*position)).is_err() {
			return E_FAIL;
		}
		let count = (self.length.saturating_sub(*position)).min(u64::from(cb)) as usize;
		// SAFETY: `pv` is non-null and writable for at least `cb >= count` bytes per IStream::Read.
		let bytes = unsafe { std::slice::from_raw_parts_mut(pv.cast::<u8>(), count) };
		let mut read = 0;
		while read < count {
			match source.read(&mut bytes[read..]) {
				Ok(0) => break,
				Ok(n) => read += n,
				Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
				Err(_) => {
					*position += read as u64;
					return E_FAIL;
				}
			}
		}
		*position += read as u64;
		// SAFETY: Optional COM out-pointer `pcbread` is checked for null before writing.
		unsafe {
			if !pcbread.is_null() {
				*pcbread = read as u32;
			}
		}
		if read == cb as usize { S_OK } else { S_FALSE }
	}
	fn Write(&self, _: *const c_void, _: u32, written: *mut u32) -> HRESULT {
		// SAFETY: Optional COM out-pointer `written` is checked for null before writing.
		unsafe {
			if !written.is_null() {
				*written = 0;
			}
		}
		E_NOTIMPL
	}
}
impl IStream_Impl for ReadStream_Impl {
	fn Seek(
		&self,
		offset: i64,
		origin: STREAM_SEEK,
		new_position: *mut u64,
	) -> windows::core::Result<()> {
		let mut position = self
			.position
			.lock()
			.map_err(|_| windows::core::Error::from(E_FAIL))?;
		let base = match origin {
			STREAM_SEEK_SET => 0,
			STREAM_SEEK_CUR => *position,
			STREAM_SEEK_END => self.length,
			_ => return Err(E_INVALIDARG.into()),
		};
		let next = i128::from(base) + i128::from(offset);
		if next < 0 || next > i128::from(self.length) {
			return Err(E_INVALIDARG.into());
		}
		*position = next as u64;
		// SAFETY: Optional COM out-pointer `new_position` is checked for null before writing.
		unsafe {
			if !new_position.is_null() {
				*new_position = *position;
			}
		}
		Ok(())
	}
	fn Stat(&self, stat: *mut STATSTG, _: &STATFLAG) -> windows::core::Result<()> {
		if stat.is_null() {
			return Err(E_POINTER.into());
		}
		// SAFETY: `stat` is a non-null writable COM out-pointer per IStream::Stat.
		unsafe {
			stat.write(STATSTG {
				r#type: STGTY_STREAM.0 as u32,
				cbSize: self.length,
				grfMode: STGM_READ,
				..Default::default()
			});
		}
		Ok(())
	}
	fn Clone(&self) -> windows::core::Result<IStream> {
		let position = *self
			.position
			.lock()
			.map_err(|_| windows::core::Error::from(E_FAIL))?;
		Ok(ReadStream {
			source: self.source.clone(),
			position: Mutex::new(position),
			length: self.length,
		}
		.into())
	}
	fn SetSize(&self, _: u64) -> windows::core::Result<()> {
		Err(E_NOTIMPL.into())
	}
	fn CopyTo(
		&self,
		_: Ref<'_, IStream>,
		_: u64,
		_: *mut u64,
		_: *mut u64,
	) -> windows::core::Result<()> {
		Err(E_NOTIMPL.into())
	}
	fn Commit(&self, _: &STGC) -> windows::core::Result<()> {
		Err(E_NOTIMPL.into())
	}
	fn Revert(&self) -> windows::core::Result<()> {
		Err(E_NOTIMPL.into())
	}
	fn LockRegion(&self, _: u64, _: u64, _: &LOCKTYPE) -> windows::core::Result<()> {
		Err(E_NOTIMPL.into())
	}
	fn UnlockRegion(&self, _: u64, _: u64, _: u32) -> windows::core::Result<()> {
		Err(E_NOTIMPL.into())
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn native_mov_decodes_audio_video_and_seeks() {
		let source = std::io::Cursor::new(
			include_bytes!("../../../../apps/desktop/tests/fixtures/video.mov").as_slice(),
		);
		let mut decoder = Decoder::open(Box::new(source)).unwrap();
		let info = decoder.info();
		assert_eq!(
			(info.width, info.height, info.sample_rate),
			(320, 180, 48_000)
		);
		assert!((2.9..3.1).contains(&info.duration));
		let started = std::time::Instant::now();
		let (mut videos, mut audio_frames, mut last_pts) = (0, 0, -1.0);
		for _ in 0..1_000 {
			let video = decoder.read_video().unwrap();
			let audio = decoder.read_audio().unwrap();
			if video.is_none() && audio.is_none() {
				break;
			}
			for sample in [video, audio].into_iter().flatten() {
				match sample {
					Sample::Video { pts, picture } => {
						assert_eq!(picture.layout, Layout::Nv12);
						assert!(picture.is_valid());
						let (_, _, rgba) = picture.to_rgba().unwrap();
						assert!(rgba.windows(4).any(|pixel| pixel[0] != pixel[1]));
						assert!(pts >= last_pts);
						last_pts = pts;
						videos += 1;
					}
					Sample::Audio { frames, .. } => {
						assert!(frames.iter().flatten().all(|sample| sample.is_finite()));
						audio_frames += frames.len();
					}
				}
			}
		}
		assert_eq!(videos, 72);
		assert!(audio_frames >= 140_000);
		assert!(decoder.read_video().unwrap().is_none());
		assert!(decoder.read_audio().unwrap().is_none());
		eprintln!(
			"synthetic MOV decode: 72 frames + {audio_frames} PCM frames in {:.3} ms",
			started.elapsed().as_secs_f64() * 1000.0
		);
		decoder.seek(1.0).unwrap();
		let mut reached = false;
		for _ in 0..200 {
			if let Some(Sample::Video { pts, .. }) = decoder.read_video().unwrap()
				&& pts >= 1.0
			{
				reached = true;
				break;
			}
		}
		assert!(reached);
		assert!(decoder.seek(f64::NAN).is_err());
		drop(decoder);
		// Rotate only the known synthetic fixture's video-track matrix, retaining
		// the same compressed samples. No second media fixture is needed.
		let mut portrait =
			include_bytes!("../../../../apps/desktop/tests/fixtures/video.mov").to_vec();
		let track = portrait
			.windows(4)
			.enumerate()
			.find_map(|(offset, tag)| {
				(tag == b"tkhd"
					&& offset >= 4 && offset + 88 <= portrait.len()
					&& portrait[offset + 80..offset + 84] == (320_u32 << 16).to_be_bytes())
				.then(|| offset - 4)
			})
			.unwrap();
		let matrix = [0_i32, 65536, 0, -65536, 0, 0, 0, 0, 1 << 30];
		for (word, value) in portrait[track + 48..track + 84]
			.as_chunks_mut::<4>()
			.0
			.iter_mut()
			.zip(matrix)
		{
			word.copy_from_slice(&value.to_be_bytes());
		}
		let mut decoder = Decoder::open(Box::new(std::io::Cursor::new(portrait))).unwrap();
		assert_eq!((decoder.info().width, decoder.info().height), (180, 320));
		let Some(Sample::Video { picture, .. }) = decoder.read_video().unwrap() else {
			panic!("Missing portrait frame");
		};
		// Planes stay in coded orientation as NV12; the renderer or `to_rgba` turns them upright.
		assert_eq!(picture.layout, Layout::Nv12);
		assert_eq!(
			(picture.width, picture.height, picture.rotation),
			(320, 180, 90)
		);
		assert_eq!(picture.display_size(), (180, 320));
		let (width, height, rgba) = picture.to_rgba().unwrap();
		assert_eq!((width, height, rgba.len()), (180, 320, 180 * 320 * 4));
		drop(decoder);

		// Oversized wide fixture scales into bounded inline dimensions while keeping valid output.
		let wide = include_bytes!("../../../../apps/desktop/tests/fixtures/video-wide.mov");
		let mut decoder = Decoder::open(Box::new(std::io::Cursor::new(wide.as_slice()))).unwrap();
		assert_eq!((decoder.info().width, decoder.info().height), (3840, 60));
		let Some(Sample::Video { picture, .. }) = decoder.read_video().unwrap() else {
			panic!("Missing wide frame");
		};
		assert_eq!((picture.width, picture.height), (3840, 60));
		assert!(picture.is_valid());

		{
			let stream: IStream = ReadStream {
				source: Arc::new(Mutex::new(Box::new(std::io::Cursor::new(vec![1, 2, 3, 4])))),
				position: Mutex::new(0),
				length: 4,
			}
			.into();
			unsafe {
				let clone = stream.Clone().unwrap();
				stream.Seek(2, STREAM_SEEK_SET, None).unwrap();
				let mut bytes = [0_u8; 4];
				let mut count = 0;
				assert_eq!(
					stream.Read(bytes.as_mut_ptr().cast(), 4, Some(&mut count)),
					S_FALSE
				);
				assert_eq!((&bytes[..2], count), (&[3, 4][..], 2));
				assert_eq!(
					clone.Read(bytes.as_mut_ptr().cast(), 4, Some(&mut count)),
					S_OK
				);
				assert_eq!(bytes, [1, 2, 3, 4]);
				assert!(stream.Seek(-5, STREAM_SEEK_SET, None).is_err());
				assert_eq!(
					stream.Read(bytes.as_mut_ptr().cast(), MAX_BYTES as u32 + 1, None),
					E_INVALIDARG
				);
			}
			let input = [1, 2, 3, 0, 4, 5, 6, 0];
			assert_eq!(
				rgba_frame(&input, 1, 2, -4, 0, 2, (0, 0)).unwrap(),
				[6, 5, 4, 255, 3, 2, 1, 255]
			);
			assert_eq!(
				rgba_frame(&input, 1, 2, 4, 90, 2, (0, 0)).unwrap(),
				[6, 5, 4, 255, 3, 2, 1, 255]
			);
			assert!(rgba_frame(&input[..4], 1, 2, 4, 0, 2, (0, 0)).is_err());
		}
	}
}
