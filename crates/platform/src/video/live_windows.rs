//! Windows live H.264 decoding through the Media Foundation H.264 decoder transform. A DXGI
//! device manager enables DXVA hardware decoding when the GPU offers it; without one the
//! decoder runs in software. Output samples are read back through Media Foundation, so both
//! paths deliver the same NV12 pictures, cropped here and converted to RGB by the renderer.
#![allow(unsafe_code)]

use std::sync::Arc;

use super::{
	BufferPool, Color, GPU_ROW_ALIGNMENT, INVALID, Layout, Picture, UNSUPPORTED, align_gpu_stride,
	media_foundation::{
		Runtime, SharedD3d11, color_from_media_type, invalidate_shared_d3d11, is_device_lost,
		shared_dxgi_manager,
	},
	picture::{pack_plane, pack_plane_strided},
};
pub use super::{LiveFrame as Frame, LiveSink as Sink, MAX_ACCESS_UNIT};
use windows::{
	Win32::{
		Graphics::{
			Direct3D11::{
				D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
				D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING, ID3D11DeviceContext, ID3D11Texture2D,
			},
			Dxgi::Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC},
		},
		Media::MediaFoundation::*,
		System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance},
	},
	core::{IUnknown, Interface},
};

const MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
/// 100 ns units per picture at a nominal 30 fps; only monotonicity matters to the decoder.
const TICKS_PER_PICTURE: i64 = 333_333;

struct StagingSurface {
	texture: ID3D11Texture2D,
	width: u32,
	height: u32,
}

// Field order: COM objects release before the runtime shuts down.
pub struct H264Decoder {
	transform: IMFTransform,
	input_sample: Option<(u32, IMFSample, IMFMediaBuffer)>,
	own_output: Option<(u32, IMFSample)>,
	staging: Option<StagingSurface>,
	context: Option<ID3D11DeviceContext>,
	shared_d3d: Option<Arc<SharedD3d11>>,
	_runtime: Runtime,
	pool: BufferPool,
	sink: super::TimedLiveSink,
	pictures: i64,
	decoded_pictures: u64,
	output: Option<OutputFormat>,
	provides_samples: bool,
	staging_failed: bool,
}

#[derive(Clone, Copy)]
struct OutputFormat {
	width: u32,
	height: u32,
	stride: u32,
	crop: (u32, u32, u32, u32),
	color: Color,
	output_buffer_size: u32,
}

impl H264Decoder {
	pub fn new(sink: Sink) -> Result<Self, &'static str> {
		Self::with_pool(sink, BufferPool::default())
	}

	/// Creates a decoder that allocates decoded pictures from `pool`.
	pub fn with_pool(sink: Sink, pool: BufferPool) -> Result<Self, &'static str> {
		Self::new_timed_with_pool(Box::new(move |frame, _| sink(frame)), pool)
	}

	pub fn new_timed(sink: super::TimedLiveSink) -> Result<Self, &'static str> {
		Self::new_timed_with_pool(sink, BufferPool::default())
	}

	/// Creates a timed decoder that allocates decoded pictures from `pool`.
	pub fn new_timed_with_pool(
		sink: super::TimedLiveSink,
		pool: BufferPool,
	) -> Result<Self, &'static str> {
		let runtime = Runtime::open()?;
		let opened = open_transform(true)?;
		let mut decoder = Self {
			transform: opened.transform,
			input_sample: None,
			own_output: None,
			staging: None,
			context: opened.context,
			shared_d3d: opened.shared_d3d,
			_runtime: runtime,
			pool,
			sink,
			pictures: 0,
			decoded_pictures: 0,
			output: None,
			provides_samples: false,
			staging_failed: false,
		};
		decoder.start_transform()?;
		Ok(decoder)
	}

	/// Returns the bounded buffer pool used for decoded pictures.
	pub fn pool(&self) -> &BufferPool {
		&self.pool
	}

	fn start_transform(&mut self) -> Result<(), &'static str> {
		self.negotiate_output()?;
		// SAFETY: Plain Media Foundation lifecycle messages on the owning decoder thread.
		unsafe {
			self.transform
				.ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)
				.map_err(|_| UNSUPPORTED)?;
			self.transform
				.ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)
				.map_err(|_| UNSUPPORTED)?;
		}
		Ok(())
	}

	/// Recreates the Media Foundation transform in multi-threaded SIMD software mode without DXVA.
	/// This stays 4-6x faster than falling all the way back to single-threaded `openh264`.
	fn switch_to_software_mft(&mut self) -> Result<(), &'static str> {
		self.input_sample = None;
		self.own_output = None;
		self.staging = None;
		self.context = None;
		self.shared_d3d = None;
		self.staging_failed = false;
		let opened = open_transform(false)?;
		self.transform = opened.transform;
		self.shared_d3d = opened.shared_d3d;
		self.context = opened.context;
		self.output = None;
		self.provides_samples = false;
		self.start_transform()
	}

	/// Queue one Annex-B access unit and deliver every picture the decoder releases.
	pub fn decode(&mut self, access_unit: &[u8]) -> Result<(), &'static str> {
		self.decode_timed(access_unit, (self.pictures as u64 + 1) * 33)
	}
	pub fn decode_timed(&mut self, access_unit: &[u8], tag: u64) -> Result<(), &'static str> {
		let result = self.decode_timed_inner(access_unit, tag);
		if result.is_err()
			&& self.decoded_pictures == 0
			&& self.shared_d3d.is_some()
			&& self.switch_to_software_mft().is_ok()
		{
			return self.decode_timed_inner(access_unit, tag);
		}
		result
	}

	fn check_device_loss(&self, code: windows::core::HRESULT) {
		if let Some(shared) = &self.shared_d3d {
			// SAFETY: `shared.device` is alive while `shared` is held.
			if is_device_lost(code) || unsafe { shared.device.GetDeviceRemovedReason() }.is_err() {
				invalidate_shared_d3d11(shared);
			}
		}
	}

	/// Reuses the cached input `IMFSample` + `IMFMediaBuffer` when exclusively owned (not retained
	/// by the MFT), growing capacity only when `length` exceeds current capacity.
	///
	/// # Safety
	/// Must run on the owning decoder thread with Media Foundation initialized.
	unsafe fn acquire_input_sample(
		&mut self,
		length: u32,
	) -> Result<(IMFSample, IMFMediaBuffer), &'static str> {
		// SAFETY: All MF/COM calls run on the owning decoder thread with bounded lengths.
		unsafe {
			if let Some((cap, sample, buffer)) = self.input_sample.as_mut() {
				let sample_unshared = has_com_refcount(&*sample, 1);
				let buffer_unshared = has_com_refcount(&*buffer, 2);
				if sample_unshared && buffer_unshared {
					if *cap < length {
						let new_cap = length
							.max(cap.saturating_mul(2))
							.min(MAX_ACCESS_UNIT as u32);
						let new_buffer = MFCreateMemoryBuffer(new_cap).map_err(|_| INVALID)?;
						if sample.RemoveAllBuffers().is_err()
							|| sample.AddBuffer(&new_buffer).is_err()
						{
							self.input_sample = None;
							return Err(INVALID);
						}
						*cap = new_cap;
						*buffer = new_buffer;
					}
					return Ok((sample.clone(), buffer.clone()));
				}
			}
			let alloc_cap = length
				.next_multiple_of(4096)
				.min(MAX_ACCESS_UNIT as u32)
				.max(length);
			let buffer = MFCreateMemoryBuffer(alloc_cap).map_err(|_| INVALID)?;
			let sample = MFCreateSample().map_err(|_| INVALID)?;
			sample.AddBuffer(&buffer).map_err(|_| INVALID)?;
			self.input_sample = Some((alloc_cap, sample.clone(), buffer.clone()));
			Ok((sample, buffer))
		}
	}

	fn decode_timed_inner(&mut self, access_unit: &[u8], tag: u64) -> Result<(), &'static str> {
		if tag > i64::MAX as u64 / 1_000_000 {
			return Err(INVALID);
		}
		if access_unit.len() > MAX_ACCESS_UNIT || access_unit.is_empty() {
			return Err(INVALID);
		}
		// SAFETY: Buffer length is validated before the copy; Lock is balanced by Unlock.
		unsafe {
			let length = u32::try_from(access_unit.len()).map_err(|_| INVALID)?;
			let (sample, buffer) = self.acquire_input_sample(length)?;
			let mut data = std::ptr::null_mut();
			let mut capacity = 0;
			buffer
				.Lock(&mut data, Some(&mut capacity), None)
				.map_err(|_| INVALID)?;
			if data.is_null() || (capacity as usize) < access_unit.len() {
				let _ = buffer.Unlock();
				return Err(INVALID);
			}
			std::ptr::copy_nonoverlapping(access_unit.as_ptr(), data, access_unit.len());
			buffer.Unlock().map_err(|_| INVALID)?;
			buffer.SetCurrentLength(length).map_err(|_| INVALID)?;
			self.pictures += 1;
			sample
				.SetSampleTime(tag as i64 * 10_000)
				.map_err(|_| INVALID)?;
			sample
				.SetSampleDuration(TICKS_PER_PICTURE)
				.map_err(|_| INVALID)?;
			match self.transform.ProcessInput(0, &sample, 0) {
				Ok(()) => {}
				Err(error) if error.code() == MF_E_NOTACCEPTING => {
					self.drain()?;
					if let Err(retry) = self.transform.ProcessInput(0, &sample, 0) {
						self.check_device_loss(retry.code());
						return Err(INVALID);
					}
				}
				Err(error) => {
					self.check_device_loss(error.code());
					return Err(INVALID);
				}
			}
		}
		self.drain()
	}

	/// Nothing is queued asynchronously; pictures are delivered inside `decode`.
	pub fn flush(&self) {}

	fn negotiate_output(&mut self) -> Result<(), &'static str> {
		// SAFETY: Media type enumeration on a live transform with validated indices.
		unsafe {
			let mut index = 0;
			loop {
				let candidate = self
					.transform
					.GetOutputAvailableType(0, index)
					.map_err(|_| UNSUPPORTED)?;
				index += 1;
				if candidate.GetGUID(&MF_MT_SUBTYPE).map_err(|_| UNSUPPORTED)? != MFVideoFormat_NV12
				{
					continue;
				}
				self.transform
					.SetOutputType(0, &candidate, 0)
					.map_err(|_| UNSUPPORTED)?;
				break;
			}
			let current = self
				.transform
				.GetOutputCurrentType(0)
				.map_err(|_| UNSUPPORTED)?;
			let size = current.GetUINT64(&MF_MT_FRAME_SIZE).map_err(|_| INVALID)?;
			let (width, height) = ((size >> 32) as u32, size as u32);
			let stride = current
				.GetUINT32(&MF_MT_DEFAULT_STRIDE)
				.ok()
				.filter(|stride| *stride >= width)
				.unwrap_or(width);
			let mut crop = (0, 0, width, height);
			let mut bytes = [0_u8; std::mem::size_of::<MFVideoArea>()];
			let mut written = 0;
			if current
				.GetBlob(
					&MF_MT_MINIMUM_DISPLAY_APERTURE,
					&mut bytes,
					Some(&mut written),
				)
				.is_ok() && written as usize == bytes.len()
			{
				// MFVideoArea contains only integer fields; the byte copy may be unaligned.
				let area = std::ptr::read_unaligned(bytes.as_ptr().cast::<MFVideoArea>());
				let (x, y) = (
					area.OffsetX.value.max(0) as u32,
					area.OffsetY.value.max(0) as u32,
				);
				let (w, h) = (area.Area.cx.max(0) as u32, area.Area.cy.max(0) as u32);
				if w > 0 && h > 0 && x + w <= width && y + h <= height {
					crop = (x, y, w, h);
				}
			}
			super::check_live_dimensions(crop.2, crop.3)?;
			let output_bytes = (stride as usize)
				.checked_mul(height as usize)
				.and_then(|bytes| bytes.checked_mul(3))
				.map(|bytes| bytes / 2);
			if output_bytes.is_none_or(|bytes| bytes > MAX_OUTPUT_BYTES) {
				return Err(INVALID);
			}
			let color = color_from_media_type(&current, None, crop.3);
			let info = self
				.transform
				.GetOutputStreamInfo(0)
				.map_err(|_| UNSUPPORTED)?;
			self.provides_samples = info.dwFlags
				& (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 as u32
					| MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0 as u32)
				!= 0;
			if !self.provides_samples && info.cbSize as usize > MAX_OUTPUT_BYTES {
				return Err(INVALID);
			}
			self.own_output = None;
			self.staging_failed = false;
			self.output = Some(OutputFormat {
				width,
				height,
				stride,
				crop,
				color,
				output_buffer_size: info.cbSize,
			});
			Ok(())
		}
	}

	/// Pull every available picture; a format change renegotiates NV12 and continues.
	fn drain(&mut self) -> Result<(), &'static str> {
		loop {
			let format = self.output.ok_or(INVALID)?;
			// SAFETY: The output buffer struct is fully initialized; samples we allocate are
			// reused across calls, samples the transform provides are taken over below.
			let sample = unsafe {
				let own = if self.provides_samples {
					None
				} else {
					let required = format.output_buffer_size;
					let reuse = self
						.own_output
						.as_ref()
						.filter(|(cap, _)| *cap >= required)
						.map(|(_, sample)| sample.clone());
					let sample = match reuse {
						Some(sample) => {
							if let Ok(buffer) = sample.GetBufferByIndex(0) {
								let _ = buffer.SetCurrentLength(0);
							}
							sample
						}
						None => {
							let buffer = MFCreateMemoryBuffer(required).map_err(|_| INVALID)?;
							let sample = MFCreateSample().map_err(|_| INVALID)?;
							sample.AddBuffer(&buffer).map_err(|_| INVALID)?;
							self.own_output = Some((required, sample.clone()));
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
				let provided = std::mem::ManuallyDrop::into_inner(output.pSample);
				drop(std::mem::ManuallyDrop::into_inner(output.pEvents));
				match result {
					Ok(()) => provided.or(own),
					Err(error) if error.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(()),
					Err(error) if error.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
						self.negotiate_output()?;
						continue;
					}
					Err(error) => {
						self.check_device_loss(error.code());
						return Err(INVALID);
					}
				}
			};
			let Some(sample) = sample else {
				return Ok(());
			};
			let frame = match self.crop_dxgi_sample(&sample, format) {
				Some(Ok(frame)) => frame,
				Some(Err(_)) | None => crop_sample(&sample, format, &self.pool)?,
			};
			self.decoded_pictures = self.decoded_pictures.saturating_add(1);
			// SAFETY: Reading timestamp attribute from a valid output sample.
			let tag = unsafe { sample.GetSampleTime() }.map_err(|_| INVALID)?;
			(self.sink)(frame, u64::try_from(tag).map_err(|_| INVALID)? / 10_000);
		}
	}

	/// Reads a DXVA `IMFDXGIBuffer` NV12 texture through one persistent D3D11 staging texture,
	/// avoiding the per-frame staging texture allocation and destruction inside Media Foundation's
	/// `ConvertToContiguousBuffer` / `Lock`. Returns `None` when the sample is not a DXGI NV12
	/// texture so the caller falls back to `crop_sample`.
	fn crop_dxgi_sample(
		&mut self,
		sample: &IMFSample,
		format: OutputFormat,
	) -> Option<Result<Frame, &'static str>> {
		if self.staging_failed {
			return None;
		}
		let (shared, context) = (self.shared_d3d.as_ref()?, self.context.as_ref()?);
		// SAFETY: All COM/D3D11 interfaces belong to this single decoder thread; Map is always
		// paired with Unmap before returning, and the mapped slice bounds are checked against
		// `MAX_OUTPUT_BYTES` and `format` dimensions.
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
				|| desc.Width < format.width
				|| desc.Height < format.height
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
			let stride = mapped.RowPitch;
			let total = (stride as usize)
				.checked_mul(desc.Height as usize)
				.and_then(|luma| {
					luma.checked_add(
						(stride as usize).checked_mul(desc.Height.div_ceil(2) as usize)?,
					)
				});
			let result = if mapped.pData.is_null()
				|| stride < format.width
				|| total.is_none_or(|bytes| bytes > MAX_OUTPUT_BYTES)
			{
				Err(INVALID)
			} else {
				let slice = std::slice::from_raw_parts(mapped.pData.cast::<u8>(), total.unwrap());
				let mapped_format = OutputFormat {
					width: desc.Width,
					height: desc.Height,
					stride,
					crop: format.crop,
					color: format.color,
					output_buffer_size: format.output_buffer_size,
				};
				crop_nv12_with_pool(slice, mapped_format, &self.pool, true)
			};
			context.Unmap(&staging.texture, 0);
			Some(result)
		}
	}
}

/// Checks whether a live COM object currently has exactly `expected` references.
///
/// # Safety
/// `object` must refer to a valid, live COM interface implementing `IUnknown`.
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

struct OpenedTransform {
	transform: IMFTransform,
	shared_d3d: Option<Arc<SharedD3d11>>,
	context: Option<ID3D11DeviceContext>,
}

fn open_transform(prefer_hardware: bool) -> Result<OpenedTransform, &'static str> {
	// SAFETY: Plain COM/Media Foundation calls on the thread that initialized the runtime.
	unsafe {
		let transform: IMFTransform =
			CoCreateInstance(&CLSID_MSH264DecoderMFT, None, CLSCTX_INPROC_SERVER)
				.map_err(|_| UNSUPPORTED)?;
		if let Ok(attributes) = transform.GetAttributes() {
			let _ = attributes.SetUINT32(&CODECAPI_AVLowLatencyMode, 1);
		}
		let shared_d3d = if prefer_hardware {
			hardware(&transform)
		} else {
			None
		};
		let context = shared_d3d
			.as_ref()
			.and_then(|shared| shared.device.GetImmediateContext().ok());
		let input = MFCreateMediaType().map_err(|_| UNSUPPORTED)?;
		input
			.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)
			.map_err(|_| UNSUPPORTED)?;
		input
			.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)
			.map_err(|_| UNSUPPORTED)?;
		transform
			.SetInputType(0, &input, 0)
			.map_err(|_| UNSUPPORTED)?;
		Ok(OpenedTransform {
			transform,
			shared_d3d,
			context,
		})
	}
}

/// Try to enable DXVA: a shared D3D11 video device bound to the transform. Any failure leaves
/// the decoder in software mode.
unsafe fn hardware(transform: &IMFTransform) -> Option<Arc<SharedD3d11>> {
	// SAFETY: Called on a thread with COM/MF initialized; `MFT_MESSAGE_SET_D3D_MANAGER` receives
	// the live `IMFDXGIDeviceManager` raw pointer retained by the returned `Arc<SharedD3d11>`.
	unsafe {
		let aware = transform
			.GetAttributes()
			.and_then(|attributes| attributes.GetUINT32(&MF_SA_D3D11_AWARE))
			.unwrap_or(0);
		if aware == 0 {
			return None;
		}
		let shared = shared_dxgi_manager()?;
		if let Err(err) = transform.ProcessMessage(
			MFT_MESSAGE_SET_D3D_MANAGER,
			shared.manager.as_raw() as usize,
		) {
			if is_device_lost(err.code()) || shared.device.GetDeviceRemovedReason().is_err() {
				invalidate_shared_d3d11(&shared);
			}
			return None;
		}
		Some(shared)
	}
}

/// Locks the sample's contiguous buffer and crops directly into a pooled `Frame`, avoiding
/// an intermediate multi-megabyte allocation and copy per decoded picture.
fn crop_sample(
	sample: &IMFSample,
	format: OutputFormat,
	pool: &BufferPool,
) -> Result<Frame, &'static str> {
	// SAFETY: Native length is checked before borrowing; Lock's pointer is borrowed only
	// until Unlock and the slice length is validated against the reported capacity. For DXGI
	// buffers Media Foundation performs the GPU read-back inside Lock.
	unsafe {
		if sample.GetTotalLength().map_err(|_| INVALID)? as usize > MAX_OUTPUT_BYTES {
			return Err(INVALID);
		}
		let buffer = sample.ConvertToContiguousBuffer().map_err(|_| INVALID)?;
		let mut data = std::ptr::null_mut();
		let mut capacity = 0;
		let mut length = 0;
		buffer
			.Lock(&mut data, Some(&mut capacity), Some(&mut length))
			.map_err(|_| INVALID)?;
		let result = if length > capacity
			|| length as usize > MAX_OUTPUT_BYTES
			|| (length != 0 && data.is_null())
		{
			Err(INVALID)
		} else {
			let slice = std::slice::from_raw_parts(data, length as usize);
			crop_nv12_with_pool(slice, format, pool, true)
		};
		buffer.Unlock().map_err(|_| INVALID)?;
		result
	}
}

#[cfg(test)]
fn crop_nv12(bytes: &[u8], format: OutputFormat) -> Result<Frame, &'static str> {
	crop_nv12_with_pool(bytes, format, &BufferPool::default(), true)
}

/// Crop one strided NV12 picture to its display aperture into a buffer from `pool`.
///
/// When `align_for_gpu` is true and the active row width is at least [`GPU_ROW_ALIGNMENT`] (256
/// bytes), rows are stored at a 256-byte-aligned stride so wgpu can upload directly without
/// stripping and re-padding every row (and a single memcpy suffices when the source DXVA staging
/// pitch already matches the aligned stride).
fn crop_nv12_with_pool(
	bytes: &[u8],
	format: OutputFormat,
	pool: &BufferPool,
	align_for_gpu: bool,
) -> Result<Frame, &'static str> {
	let (stride, height) = (format.stride as usize, format.height as usize);
	let (x0, y0, width, out_height) = (
		format.crop.0 as usize,
		format.crop.1 as usize,
		format.crop.2 as usize,
		format.crop.3 as usize,
	);
	let luma_len = stride.checked_mul(height).ok_or(INVALID)?;
	let chroma_len = stride.checked_mul(height.div_ceil(2)).ok_or(INVALID)?;
	let min_bytes = luma_len.checked_add(chroma_len).ok_or(INVALID)?;
	if x0
		.checked_add(width)
		.is_none_or(|end| end > format.width as usize)
		|| y0.checked_add(out_height).is_none_or(|end| end > height)
		|| bytes.len() < min_bytes
	{
		return Err(INVALID);
	}
	let (odd_x, odd_y) = (x0 % 2, y0 % 2);
	if odd_x + odd_y > 0 {
		// H.264 4:2:0 crops in two-sample units, so decoders should not report this. Packed
		// NV12 cannot start between chroma pairs: convert the enclosing even aperture on the
		// CPU and trim the extra leading column/row instead of misaligning chroma.
		let aligned = crop_nv12_with_pool(
			bytes,
			OutputFormat {
				crop: (
					format.crop.0 - odd_x as u32,
					format.crop.1 - odd_y as u32,
					format.crop.2 + odd_x as u32,
					format.crop.3 + odd_y as u32,
				),
				..format
			},
			pool,
			false,
		)?;
		let (aligned_width, _, rgba) = aligned.to_rgba().ok_or(INVALID)?;
		pool.recycle(aligned.data);
		let mut data = pool.take(width * out_height * 4);
		for row in rgba.chunks_exact(aligned_width as usize * 4).skip(odd_y) {
			data.extend_from_slice(&row[odd_x * 4..]);
		}
		let picture = Picture {
			width: format.crop.2,
			height: format.crop.3,
			layout: Layout::Rgba,
			color: format.color,
			rotation: 0,
			data,
		};
		return picture.is_valid().then_some(picture).ok_or(INVALID);
	}
	let (luma, chroma) = bytes.split_at(luma_len);
	let uv_row_bytes = width.div_ceil(2) * 2;
	let out_chroma_h = out_height.div_ceil(2);
	let (chroma_x, chroma_y) = (x0, y0 / 2);

	if align_for_gpu && width.max(uv_row_bytes) >= GPU_ROW_ALIGNMENT {
		let dst_stride = align_gpu_stride(width.max(uv_row_bytes)).ok_or(INVALID)?;
		let total_rows = out_height.checked_add(out_chroma_h).ok_or(INVALID)?;
		if let Some(strided_len) = dst_stride
			.checked_mul(total_rows)
			.filter(|len| *len <= MAX_OUTPUT_BYTES)
		{
			let mut data = pool.take(strided_len);
			if x0 == 0 && y0 == 0 && out_height == height && stride == dst_stride {
				// Full-surface DXVA pitch matches 256-byte GPU stride: one contiguous memcpy.
				data.extend_from_slice(&bytes[..strided_len]);
			} else if x0 == 0 && stride == dst_stride {
				// Macroblock-height crop (e.g. 1088 -> 1080) with matching 256-byte pitch:
				// two contiguous plane memcpys, zero row-by-row loop.
				data.extend_from_slice(&luma[y0 * stride..][..out_height * stride]);
				data.extend_from_slice(&chroma[chroma_y * stride..][..out_chroma_h * stride]);
			} else {
				pack_plane_strided(
					&mut data,
					&luma[y0 * stride + x0..],
					stride,
					dst_stride,
					width,
					out_height,
				)
				.and_then(|()| {
					pack_plane_strided(
						&mut data,
						&chroma[chroma_y * stride + chroma_x..],
						stride,
						dst_stride,
						uv_row_bytes,
						out_chroma_h,
					)
				})
				.ok_or(INVALID)?;
			}
			return Picture::from_nv12_strided(
				format.crop.2,
				format.crop.3,
				dst_stride,
				dst_stride,
				format.color,
				0,
				data,
			)
			.ok_or(INVALID);
		}
	}

	let len = Layout::Nv12
		.len(format.crop.2, format.crop.3)
		.ok_or(INVALID)?;
	let mut data = pool.take(len);
	pack_plane(
		&mut data,
		&luma[y0 * stride + x0..],
		stride,
		width,
		out_height,
	)
	.and_then(|()| {
		pack_plane(
			&mut data,
			&chroma[chroma_y * stride + chroma_x..],
			stride,
			uv_row_bytes,
			out_chroma_h,
		)
	})
	.ok_or(INVALID)?;
	let picture = Picture {
		width: format.crop.2,
		height: format.crop.3,
		layout: Layout::Nv12,
		color: format.color,
		rotation: 0,
		data,
	};
	picture.is_valid().then_some(picture).ok_or(INVALID)
}

#[cfg(test)]
mod tests {
	use super::*;
	#[test]
	fn nv12_crops_to_the_aperture_and_bounds() {
		let format = OutputFormat {
			width: 4,
			height: 2,
			stride: 4,
			crop: (0, 0, 2, 2),
			color: Color::WEBRTC,
			output_buffer_size: 0,
		};
		let mut bytes = vec![235u8; 8];
		bytes.extend([128u8, 128, 7, 7]);
		let frame = crop_nv12(&bytes, format).unwrap();
		assert_eq!((frame.width, frame.height), (2, 2));
		assert_eq!(frame.data, [235, 235, 235, 235, 128, 128]);
		let (_, _, rgba) = frame.to_rgba().unwrap();
		assert!(
			rgba.as_chunks::<4>()
				.0
				.iter()
				.all(|px| *px == [255, 255, 255, 255])
		);
		assert!(crop_nv12(&bytes[..6], format).is_err());
		let shifted = OutputFormat {
			crop: (2, 0, 2, 2),
			..format
		};
		assert_eq!(&crop_nv12(&bytes, shifted).unwrap().data[4..], &[7, 7]);
		// An odd origin keeps chroma aligned through the RGBA fallback.
		let odd = OutputFormat {
			crop: (1, 0, 2, 2),
			..format
		};
		let picture = crop_nv12(&bytes, odd).unwrap();
		assert_eq!(
			(picture.layout, picture.width, picture.height),
			(Layout::Rgba, 2, 2)
		);
		let (_, _, aligned) = crop_nv12(
			&bytes,
			OutputFormat {
				crop: (0, 0, 3, 2),
				..format
			},
		)
		.unwrap()
		.to_rgba()
		.unwrap();
		assert_eq!(&picture.data[..8], &aligned[4..12]);
		assert_eq!(&picture.data[8..], &aligned[16..24]);
	}

	#[test]
	fn dxva_aligned_nv12_preserves_256_byte_stride_and_reuses_pool() {
		// Simulate a 300x4 visible frame inside a 300x6 macroblock surface with 512-byte DXVA
		// row pitch (matches 300.next_multiple_of(256) == 512).
		let stride = 512_usize;
		let (surface_w, surface_h) = (300_u32, 6_u32);
		let (crop_w, crop_h) = (300_u32, 4_u32);
		let mut surface =
			vec![0xCC_u8; stride * (surface_h as usize + surface_h.div_ceil(2) as usize)];
		for y in 0..crop_h as usize {
			for x in 0..crop_w as usize {
				surface[y * stride + x] = 16 + ((x + y * 17) % 219) as u8;
			}
		}
		let uv_base = stride * surface_h as usize;
		for y in 0..crop_h.div_ceil(2) as usize {
			for x in 0..(crop_w as usize / 2) {
				surface[uv_base + y * stride + x * 2] = 90 + ((x + y * 5) % 100) as u8;
				surface[uv_base + y * stride + x * 2 + 1] = 140 + ((x * 3 + y) % 90) as u8;
			}
		}
		let format = OutputFormat {
			width: surface_w,
			height: surface_h,
			stride: stride as u32,
			crop: (0, 0, crop_w, crop_h),
			color: Color::WEBRTC,
			output_buffer_size: 0,
		};
		let pool = BufferPool::new(4, 1024 * 1024);
		let first = crop_nv12_with_pool(&surface, format, &pool, true).unwrap();
		assert_eq!(first.y_stride(), 512);
		assert_eq!(first.uv_stride(), 512);
		assert!(matches!(
			first.layout,
			Layout::Nv12Strided {
				y_stride: 512,
				uv_stride: 512
			}
		));
		let packed = crop_nv12_with_pool(&surface, format, &pool, false).unwrap();
		assert_eq!(packed.layout, Layout::Nv12);
		assert_eq!(first.to_rgba(), packed.to_rgba());

		// Recycling the strided frame lets the next decode reuse the exact heap allocation.
		let ptr = first.data.as_ptr();
		pool.recycle(first.data);
		let second = crop_nv12_with_pool(&surface, format, &pool, true).unwrap();
		assert_eq!(second.data.as_ptr(), ptr);
		assert_eq!(second.to_rgba(), packed.to_rgba());
	}

	#[test]
	fn hardware_decoders_share_single_d3d11_device() {
		let first = H264Decoder::new(Box::new(|_| {})).unwrap();
		let second = H264Decoder::new(Box::new(|_| {})).unwrap();
		if let (Some(a), Some(b)) = (&first.shared_d3d, &second.shared_d3d) {
			assert!(Arc::ptr_eq(a, b));
		}
	}
}
