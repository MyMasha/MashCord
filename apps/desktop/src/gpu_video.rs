//! GPU colour conversion for decoded video. Decoders hand over their native NV12/I420 planes;
//! one small render pass converts them (and applies track rotation) into an RGBA texture
//! that egui draws like any other image. Uploads move 1.5 bytes per pixel instead of 4 and
//! no per-pixel colour work runs on the CPU. Without a wgpu renderer (tests), the CPU
//! fallback in [`platform::video::Picture::to_rgba`] feeds an ordinary egui texture.
use eframe::{egui, egui_wgpu, wgpu};
use platform::video::{Layout, Picture};
use std::sync::{Arc, OnceLock};

/// The window's one wgpu device; every video texture converts through it.
static CONVERTER: OnceLock<Arc<Converter>> = OnceLock::new();

/// Builds the converter for the window's renderer; later calls keep the first one.
pub fn install(state: &egui_wgpu::RenderState) {
	CONVERTER.get_or_init(|| Converter::new(state));
}

/// Frees textures retired since the last call. Call once at the start of each frame: a
/// texture dropped during a frame may still be referenced by that frame's queued shapes,
/// so its egui registration outlives the paint and is removed one frame later.
pub fn collect() {
	if let Some(converter) = CONVERTER.get() {
		let retired = std::mem::take(&mut *converter.retired.lock());
		if !retired.is_empty() {
			let mut renderer = converter.renderer.write();
			for id in retired {
				renderer.free_texture(&id);
			}
		}
	}
}

/// Begins batching video conversions and mipmap passes into a single GPU command encoder
/// for the current frame. Pair with [`flush`] before egui submits its render pass.
pub fn begin_batch() {
	if let Some(converter) = CONVERTER.get() {
		let mut batch = converter.batch.lock();
		if batch.is_none() {
			*batch = Some(None);
		}
	}
}

/// Submits any batched GPU video conversions recorded since [`begin_batch`] in one queue
/// submission, avoiding one `queue.submit` per stream/camera per frame.
pub fn flush() {
	if let Some(converter) = CONVERTER.get() {
		let encoder = converter.batch.lock().take().flatten();
		if let Some(encoder) = encoder {
			converter.queue.submit([encoder.finish()]);
		}
	}
}

const SHADER: &str = r"
struct Params {
	rows: array<vec4<f32>, 3>,
	rotation: vec4<u32>,
};
@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var planes: sampler;
@group(0) @binding(2) var luma: texture_2d<f32>;
@group(0) @binding(3) var chroma_a: texture_2d<f32>;
@group(0) @binding(4) var chroma_b: texture_2d<f32>;

struct Varyings {
	@builtin(position) position: vec4<f32>,
	@location(0) uv: vec2<f32>,
};

// One oversized triangle covers the target; `uv` is the source position after rotation.
@vertex
fn vs_main(@builtin(vertex_index) index: u32) -> Varyings {
	let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	var uv = corner;
	switch params.rotation.x {
		case 90u: { uv = vec2<f32>(corner.y, 1.0 - corner.x); }
		case 180u: { uv = vec2<f32>(1.0) - corner; }
		case 270u: { uv = vec2<f32>(1.0 - corner.y, corner.x); }
		default: {}
	}
	var out: Varyings;
	out.position = vec4<f32>(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
	out.uv = uv;
	return out;
}

fn to_rgb(yuv: vec3<f32>) -> vec4<f32> {
	let rgb = vec3<f32>(
		dot(params.rows[0].xyz, yuv) + params.rows[0].w,
		dot(params.rows[1].xyz, yuv) + params.rows[1].w,
		dot(params.rows[2].xyz, yuv) + params.rows[2].w,
	);
	return vec4<f32>(clamp(rgb, vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}

@fragment
fn fs_nv12(in: Varyings) -> @location(0) vec4<f32> {
	let y = textureSampleLevel(luma, planes, in.uv, 0.0).r;
	let cbcr = textureSampleLevel(chroma_a, planes, in.uv, 0.0).rg;
	return to_rgb(vec3<f32>(y, cbcr));
}

@fragment
fn fs_i420(in: Varyings) -> @location(0) vec4<f32> {
	let y = textureSampleLevel(luma, planes, in.uv, 0.0).r;
	let cb = textureSampleLevel(chroma_a, planes, in.uv, 0.0).r;
	let cr = textureSampleLevel(chroma_b, planes, in.uv, 0.0).r;
	return to_rgb(vec3<f32>(y, cb, cr));
}
";

const MIP_SHADER: &str = r"
@group(0) @binding(0) var mip_sampler: sampler;
@group(0) @binding(1) var mip_source: texture_2d<f32>;

struct Varyings {
	@builtin(position) position: vec4<f32>,
	@location(0) uv: vec2<f32>,
};

@vertex
fn vs_mip(@builtin(vertex_index) index: u32) -> Varyings {
	let corner = vec2<f32>(f32((index << 1u) & 2u), f32(index & 2u));
	var out: Varyings;
	out.position = vec4<f32>(corner.x * 2.0 - 1.0, 1.0 - corner.y * 2.0, 0.0, 1.0);
	out.uv = corner;
	return out;
}

// Single hardware bilinear tap at half-resolution center averages the exact 2x2 source block
// on even video dimensions with 4x fewer texture fetches than a 4-tap tent shader.
@fragment
fn fs_mip(in: Varyings) -> @location(0) vec4<f32> {
	return textureSampleLevel(mip_source, mip_sampler, in.uv, 0.0);
}
";

// Two mip levels (full + half) preserve crisp downscaling for multi-stream tiles while cutting
// per-frame GPU mipmap render passes from 3 down to 1 and reducing VRAM overhead.
const MAX_VIDEO_MIPS: u32 = 2;

const _: () = assert!(
	wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize == platform::video::GPU_ROW_ALIGNMENT,
	"platform::video::GPU_ROW_ALIGNMENT must match wgpu::COPY_BYTES_PER_ROW_ALIGNMENT",
);

fn video_mip_count(size: (u32, u32)) -> u32 {
	let min_edge = size.0.min(size.1).max(1);
	let levels = u32::BITS - min_edge.leading_zeros();
	levels.clamp(1, MAX_VIDEO_MIPS)
}

fn output_mip_count(size: (u32, u32), generate_mips: bool) -> u32 {
	if generate_mips {
		video_mip_count(size)
	} else {
		1
	}
}

fn is_gpu_row_aligned(stride: u32) -> bool {
	stride > 0 && stride.is_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

fn trilinear_sampler_descriptor() -> wgpu::SamplerDescriptor<'static> {
	wgpu::SamplerDescriptor {
		label: Some("video-trilinear"),
		address_mode_u: wgpu::AddressMode::ClampToEdge,
		address_mode_v: wgpu::AddressMode::ClampToEdge,
		address_mode_w: wgpu::AddressMode::ClampToEdge,
		mag_filter: wgpu::FilterMode::Linear,
		min_filter: wgpu::FilterMode::Linear,
		mipmap_filter: wgpu::MipmapFilterMode::Linear,
		..Default::default()
	}
}

fn bilinear_sampler_descriptor() -> wgpu::SamplerDescriptor<'static> {
	wgpu::SamplerDescriptor {
		label: Some("video-bilinear"),
		address_mode_u: wgpu::AddressMode::ClampToEdge,
		address_mode_v: wgpu::AddressMode::ClampToEdge,
		address_mode_w: wgpu::AddressMode::ClampToEdge,
		mag_filter: wgpu::FilterMode::Linear,
		min_filter: wgpu::FilterMode::Linear,
		mipmap_filter: wgpu::MipmapFilterMode::Nearest,
		..Default::default()
	}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PlaneKind {
	Nv12,
	I420,
}

#[derive(Debug, PartialEq, Eq)]
struct PlaneUpload<'a> {
	kind: PlaneKind,
	luma: &'a [u8],
	y_stride: u32,
	chroma_a: &'a [u8],
	chroma_b: Option<&'a [u8]>,
	uv_stride: u32,
}

impl<'a> PlaneUpload<'a> {
	fn from_picture(picture: &'a Picture<&[u8]>) -> Option<Self> {
		let (luma, chroma) = picture.yuv_planes()?;
		let y_stride = u32::try_from(picture.y_stride()).ok()?;
		let uv_stride = u32::try_from(picture.uv_stride()).ok()?;
		if picture.layout.is_nv12() {
			Some(Self {
				kind: PlaneKind::Nv12,
				luma,
				y_stride,
				chroma_a: chroma,
				chroma_b: None,
				uv_stride,
			})
		} else {
			let (_, chroma_height) = picture.chroma_size();
			let plane_len = picture.uv_stride().checked_mul(chroma_height as usize)?;
			let (cb, cr) = chroma.split_at_checked(plane_len)?;
			Some(Self {
				kind: PlaneKind::I420,
				luma,
				y_stride,
				chroma_a: cb,
				chroma_b: Some(cr),
				uv_stride,
			})
		}
	}

	#[cfg(test)]
	fn is_gpu_aligned(&self) -> bool {
		is_gpu_row_aligned(self.y_stride) && is_gpu_row_aligned(self.uv_stride)
	}
}

/// Shared pipelines plus the renderer handles every [`VideoTexture`] uploads through.
pub struct Converter {
	device: wgpu::Device,
	queue: wgpu::Queue,
	renderer: Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>,
	nv12_layout: wgpu::BindGroupLayout,
	i420_layout: wgpu::BindGroupLayout,
	nv12: wgpu::RenderPipeline,
	i420: wgpu::RenderPipeline,
	mip_layout: wgpu::BindGroupLayout,
	mip_pipeline: wgpu::RenderPipeline,
	sampler: wgpu::Sampler,
	/// Dropped textures awaiting [`collect`]; at most one frame's worth.
	retired: egui::mutex::Mutex<Vec<egui::TextureId>>,
	/// Active per-frame command encoder batch, flushed once before egui renders.
	batch: egui::mutex::Mutex<Option<Option<wgpu::CommandEncoder>>>,
}

impl Converter {
	pub fn new(state: &egui_wgpu::RenderState) -> Arc<Self> {
		let device = &state.device;
		let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
			label: Some("video-yuv"),
			source: wgpu::ShaderSource::Wgsl(SHADER.into()),
		});
		let texture = |binding| wgpu::BindGroupLayoutEntry {
			binding,
			visibility: wgpu::ShaderStages::FRAGMENT,
			ty: wgpu::BindingType::Texture {
				sample_type: wgpu::TextureSampleType::Float { filterable: true },
				view_dimension: wgpu::TextureViewDimension::D2,
				multisampled: false,
			},
			count: None,
		};
		let common_entries = [
			wgpu::BindGroupLayoutEntry {
				binding: 0,
				visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
				ty: wgpu::BindingType::Buffer {
					ty: wgpu::BufferBindingType::Uniform,
					has_dynamic_offset: false,
					min_binding_size: None,
				},
				count: None,
			},
			wgpu::BindGroupLayoutEntry {
				binding: 1,
				visibility: wgpu::ShaderStages::FRAGMENT,
				ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
				count: None,
			},
			texture(2),
			texture(3),
		];
		let nv12_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("video-nv12"),
			entries: &common_entries,
		});
		let i420_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("video-i420"),
			entries: &[
				common_entries[0],
				common_entries[1],
				common_entries[2],
				common_entries[3],
				texture(4),
			],
		});
		let pipeline = |entry_point, bind_group_layout: &wgpu::BindGroupLayout| {
			let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
				label: Some(entry_point),
				bind_group_layouts: &[Some(bind_group_layout)],
				immediate_size: 0,
			});
			device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
				label: Some(entry_point),
				layout: Some(&pipeline_layout),
				vertex: wgpu::VertexState {
					module: &module,
					entry_point: Some("vs_main"),
					compilation_options: Default::default(),
					buffers: &[],
				},
				primitive: wgpu::PrimitiveState::default(),
				depth_stencil: None,
				multisample: wgpu::MultisampleState::default(),
				fragment: Some(wgpu::FragmentState {
					module: &module,
					entry_point: Some(entry_point),
					compilation_options: Default::default(),
					targets: &[Some(wgpu::ColorTargetState {
						format: wgpu::TextureFormat::Rgba8Unorm,
						blend: None,
						write_mask: wgpu::ColorWrites::ALL,
					})],
				}),
				multiview_mask: None,
				cache: None,
			})
		};
		let mip_module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
			label: Some("video-mip"),
			source: wgpu::ShaderSource::Wgsl(MIP_SHADER.into()),
		});
		let mip_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
			label: Some("video-mip"),
			entries: &[
				wgpu::BindGroupLayoutEntry {
					binding: 0,
					visibility: wgpu::ShaderStages::FRAGMENT,
					ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
					count: None,
				},
				texture(1),
			],
		});
		let mip_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
			label: Some("video-mip"),
			bind_group_layouts: &[Some(&mip_layout)],
			immediate_size: 0,
		});
		let mip_pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
			label: Some("video-mip"),
			layout: Some(&mip_pipeline_layout),
			vertex: wgpu::VertexState {
				module: &mip_module,
				entry_point: Some("vs_mip"),
				compilation_options: Default::default(),
				buffers: &[],
			},
			primitive: wgpu::PrimitiveState::default(),
			depth_stencil: None,
			multisample: wgpu::MultisampleState::default(),
			fragment: Some(wgpu::FragmentState {
				module: &mip_module,
				entry_point: Some("fs_mip"),
				compilation_options: Default::default(),
				targets: &[Some(wgpu::ColorTargetState {
					format: wgpu::TextureFormat::Rgba8Unorm,
					blend: None,
					write_mask: wgpu::ColorWrites::ALL,
				})],
			}),
			multiview_mask: None,
			cache: None,
		});
		let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
			label: Some("video-yuv"),
			mag_filter: wgpu::FilterMode::Linear,
			min_filter: wgpu::FilterMode::Linear,
			..Default::default()
		});
		let nv12 = pipeline("fs_nv12", &nv12_layout);
		let i420 = pipeline("fs_i420", &i420_layout);
		Arc::new(Self {
			device: device.clone(),
			queue: state.queue.clone(),
			renderer: state.renderer.clone(),
			nv12,
			i420,
			nv12_layout,
			i420_layout,
			mip_layout,
			mip_pipeline,
			sampler,
			retired: Default::default(),
			batch: Default::default(),
		})
	}

	fn record(&self, label: &str, encode: impl FnOnce(&mut wgpu::CommandEncoder)) {
		let mut batch = self.batch.lock();
		if let Some(slot) = batch.as_mut() {
			let encoder = slot.get_or_insert_with(|| {
				self.device
					.create_command_encoder(&wgpu::CommandEncoderDescriptor {
						label: Some("video-frame-batch"),
					})
			});
			encode(encoder);
			return;
		}
		drop(batch);
		let mut encoder = self
			.device
			.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some(label) });
		encode(&mut encoder);
		self.queue.submit([encoder.finish()]);
	}

	fn texture(
		&self,
		label: &str,
		size: (u32, u32),
		format: wgpu::TextureFormat,
		output: bool,
		mip_level_count: u32,
	) -> wgpu::Texture {
		// Output bytes stay gamma-encoded in plain `Rgba8Unorm`, exactly like egui's own
		// textures, which its shader samples without sRGB decoding.
		let usage = if output {
			wgpu::TextureUsages::TEXTURE_BINDING
				| wgpu::TextureUsages::RENDER_ATTACHMENT
				| wgpu::TextureUsages::COPY_DST
		} else {
			wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST
		};
		self.device.create_texture(&wgpu::TextureDescriptor {
			label: Some(label),
			size: wgpu::Extent3d {
				width: size.0,
				height: size.1,
				depth_or_array_layers: 1,
			},
			mip_level_count,
			sample_count: 1,
			dimension: wgpu::TextureDimension::D2,
			format,
			usage,
			view_formats: &[],
		})
	}

	fn write(&self, texture: &wgpu::Texture, data: &[u8], row_bytes: u32) {
		let size = texture.size();
		// When `row_bytes` already matches `wgpu::COPY_BYTES_PER_ROW_ALIGNMENT` (256 B, e.g.
		// `Layout::Nv12Strided`), `wgpu-core`'s `queue_write_texture` takes its aligned bulk-copy
		// path directly into the upload staging buffer with zero intermediate repadding copy.
		let _ = is_gpu_row_aligned(row_bytes);
		self.queue.write_texture(
			wgpu::TexelCopyTextureInfo {
				texture,
				mip_level: 0,
				origin: wgpu::Origin3d::ZERO,
				aspect: wgpu::TextureAspect::All,
			},
			data,
			wgpu::TexelCopyBufferLayout {
				offset: 0,
				bytes_per_row: Some(row_bytes),
				rows_per_image: Some(size.height),
			},
			size,
		);
	}

	fn encode_mipmaps(&self, encoder: &mut wgpu::CommandEncoder, gpu: &Gpu) {
		for (bind_group, target) in gpu.mip_bind_groups.iter().zip(gpu.mip_views.iter().skip(1)) {
			let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
				label: Some("video-mip"),
				color_attachments: &[Some(wgpu::RenderPassColorAttachment {
					view: target,
					depth_slice: None,
					resolve_target: None,
					ops: wgpu::Operations {
						// `wgpu::LoadOp::DontCare` requires `unsafe` in wgpu 30; keep `Clear`
						// under workspace `unsafe_code = "forbid"`.
						load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
						store: wgpu::StoreOp::Store,
					},
				})],
				depth_stencil_attachment: None,
				timestamp_writes: None,
				occlusion_query_set: None,
				multiview_mask: None,
			});
			pass.set_pipeline(&self.mip_pipeline);
			pass.set_bind_group(0, bind_group, &[]);
			pass.draw(0..3, 0..1);
		}
	}
}

enum PlaneTextures {
	Nv12 {
		chroma: wgpu::Texture,
	},
	I420 {
		cb: wgpu::Texture,
		cr: wgpu::Texture,
	},
}

/// GPU planes for one picture size and layout family, reused while the stream keeps them.
struct Planes {
	kind: PlaneKind,
	size: (u32, u32),
	luma: wgpu::Texture,
	chroma: PlaneTextures,
	params: wgpu::Buffer,
	last_params: Option<(platform::video::Color, u16)>,
	bind_group: wgpu::BindGroup,
}

struct Gpu {
	converter: Arc<Converter>,
	id: egui::TextureId,
	output: wgpu::Texture,
	mip_views: Vec<wgpu::TextureView>,
	mip_bind_groups: Vec<wgpu::BindGroup>,
	planes: Option<Planes>,
}

impl Drop for Gpu {
	fn drop(&mut self) {
		// egui's bind group keeps the wgpu texture alive until `collect` frees the id.
		self.converter.retired.lock().push(self.id);
	}
}

fn mip_chain(
	converter: &Converter,
	output: &wgpu::Texture,
) -> (Vec<wgpu::TextureView>, Vec<wgpu::BindGroup>) {
	let levels = output.mip_level_count();
	let mip_views: Vec<_> = (0..levels)
		.map(|level| {
			output.create_view(&wgpu::TextureViewDescriptor {
				label: Some("video-mip-view"),
				base_mip_level: level,
				mip_level_count: Some(1),
				..Default::default()
			})
		})
		.collect();
	let mip_bind_groups: Vec<_> = mip_views
		.iter()
		.take(mip_views.len().saturating_sub(1))
		.map(|src_view| {
			converter
				.device
				.create_bind_group(&wgpu::BindGroupDescriptor {
					label: Some("video-mip-bg"),
					layout: &converter.mip_layout,
					entries: &[
						wgpu::BindGroupEntry {
							binding: 0,
							resource: wgpu::BindingResource::Sampler(&converter.sampler),
						},
						wgpu::BindGroupEntry {
							binding: 1,
							resource: wgpu::BindingResource::TextureView(src_view),
						},
					],
				})
		})
		.collect();
	(mip_views, mip_bind_groups)
}

/// One on-screen video picture: the latest frame as an egui texture.
#[derive(Default)]
pub struct VideoTexture {
	gpu: Option<Gpu>,
	cpu: Option<egui::TextureHandle>,
	size: egui::Vec2,
}

impl VideoTexture {
	pub fn texture(&self) -> Option<egui::load::SizedTexture> {
		let id = match (&self.gpu, &self.cpu) {
			(Some(gpu), _) => gpu.id,
			(None, Some(cpu)) => cpu.id(),
			(None, None) => return None,
		};
		Some(egui::load::SizedTexture::new(id, self.size))
	}

	/// Shows `picture` with mipmap generation enabled for crisp downscaled tiles; returns the
	/// texture to paint, or `None` for an invalid picture.
	pub fn upload(
		&mut self,
		ctx: &egui::Context,
		name: &str,
		picture: Picture<&[u8]>,
	) -> Option<egui::load::SizedTexture> {
		self.upload_with_mips(ctx, name, picture, true)
	}

	/// Shows `picture`; set `generate_mips = false` for fullscreen / 1:1 streams to skip the
	/// secondary `fs_mip` downsample render pass and save 25% output VRAM.
	pub fn upload_with_mips(
		&mut self,
		ctx: &egui::Context,
		name: &str,
		picture: Picture<&[u8]>,
		generate_mips: bool,
	) -> Option<egui::load::SizedTexture> {
		if !picture.is_valid() {
			return None;
		}
		let (width, height) = picture.display_size();
		match CONVERTER.get() {
			Some(converter) => self.upload_gpu(converter, name, &picture, generate_mips),
			None => {
				let (width, height, rgba) = picture.to_rgba()?;
				let image = egui::ColorImage::from_rgba_premultiplied(
					[width as usize, height as usize],
					&rgba,
				);
				match &mut self.cpu {
					Some(texture) => texture.set(image, egui::TextureOptions::LINEAR),
					None => {
						self.cpu = Some(ctx.load_texture(name, image, egui::TextureOptions::LINEAR))
					}
				}
			}
		}
		self.size = egui::vec2(width as f32, height as f32);
		self.texture()
	}

	fn upload_gpu(
		&mut self,
		converter: &Arc<Converter>,
		name: &str,
		picture: &Picture<&[u8]>,
		generate_mips: bool,
	) {
		let display = picture.display_size();
		let desired_mips = output_mip_count(display, generate_mips);
		let recreate = self.gpu.as_ref().is_none_or(|gpu| {
			(gpu.output.width(), gpu.output.height()) != display
				|| gpu.output.mip_level_count() != desired_mips
		});
		if recreate {
			let output = converter.texture(
				name,
				display,
				wgpu::TextureFormat::Rgba8Unorm,
				true,
				desired_mips,
			);
			let full_view = output.create_view(&wgpu::TextureViewDescriptor::default());
			let (mip_views, mip_bind_groups) = mip_chain(converter, &output);
			let sampler = if desired_mips > 1 {
				trilinear_sampler_descriptor()
			} else {
				bilinear_sampler_descriptor()
			};
			let mut renderer = converter.renderer.write();
			match &mut self.gpu {
				Some(gpu) => {
					renderer.update_egui_texture_from_wgpu_texture_with_sampler_options(
						&converter.device,
						&full_view,
						sampler,
						gpu.id,
					);
					gpu.output = output;
					gpu.mip_views = mip_views;
					gpu.mip_bind_groups = mip_bind_groups;
				}
				None => {
					let id = renderer.register_native_texture_with_sampler_options(
						&converter.device,
						&full_view,
						sampler,
					);
					self.gpu = Some(Gpu {
						converter: converter.clone(),
						id,
						output,
						mip_views,
						mip_bind_groups,
						planes: None,
					});
				}
			}
		}
		let Some(gpu) = &mut self.gpu else {
			return;
		};
		if picture.layout == Layout::Rgba {
			if picture.rotation == 0 {
				converter.write(&gpu.output, picture.data, picture.width * 4);
			} else if let Some((width, _, rgba)) = picture.to_rgba() {
				converter.write(&gpu.output, &rgba, width * 4);
			}
			if !gpu.mip_bind_groups.is_empty() {
				converter.record(name, |encoder| converter.encode_mipmaps(encoder, gpu));
			}
			return;
		}
		let Some(upload) = PlaneUpload::from_picture(picture) else {
			return;
		};
		let size = (picture.width, picture.height);
		if gpu
			.planes
			.as_ref()
			.is_none_or(|planes| planes.kind != upload.kind || planes.size != size)
		{
			gpu.planes = Some(planes(converter, upload.kind, size));
		}
		let planes = gpu.planes.as_mut().expect("planes allocated");
		converter.write(&planes.luma, upload.luma, upload.y_stride);
		match &planes.chroma {
			PlaneTextures::Nv12 { chroma } => {
				converter.write(chroma, upload.chroma_a, upload.uv_stride);
			}
			PlaneTextures::I420 { cb, cr } => {
				converter.write(cb, upload.chroma_a, upload.uv_stride);
				if let Some(cr_data) = upload.chroma_b {
					converter.write(cr, cr_data, upload.uv_stride);
				}
			}
		}
		let param_key = (picture.color, picture.rotation);
		if planes.last_params != Some(param_key) {
			let mut params = [0_u8; 64];
			for (slot, value) in params
				.as_chunks_mut::<4>()
				.0
				.iter_mut()
				.zip(picture.color.coefficients().into_iter().flatten())
			{
				*slot = value.to_le_bytes();
			}
			params[48..52].copy_from_slice(&u32::from(picture.rotation).to_le_bytes());
			converter.queue.write_buffer(&planes.params, 0, &params);
			planes.last_params = Some(param_key);
		}
		let planes = gpu.planes.as_ref().expect("planes allocated");
		converter.record(name, |encoder| {
			{
				let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
					label: Some(name),
					color_attachments: &[Some(wgpu::RenderPassColorAttachment {
						view: &gpu.mip_views[0],
						depth_slice: None,
						resolve_target: None,
						ops: wgpu::Operations {
							// `wgpu::LoadOp::DontCare` requires `unsafe` in wgpu 30; keep `Clear`
							// under workspace `unsafe_code = "forbid"`.
							load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
							store: wgpu::StoreOp::Store,
						},
					})],
					depth_stencil_attachment: None,
					timestamp_writes: None,
					occlusion_query_set: None,
					multiview_mask: None,
				});
				pass.set_pipeline(match upload.kind {
					PlaneKind::Nv12 => &converter.nv12,
					PlaneKind::I420 => &converter.i420,
				});
				pass.set_bind_group(0, &planes.bind_group, &[]);
				pass.draw(0..3, 0..1);
			}
			if !gpu.mip_bind_groups.is_empty() {
				converter.encode_mipmaps(encoder, gpu);
			}
		});
	}
}

fn planes(converter: &Converter, kind: PlaneKind, size: (u32, u32)) -> Planes {
	let chroma_size = (size.0.div_ceil(2), size.1.div_ceil(2));
	let luma = converter.texture("video-luma", size, wgpu::TextureFormat::R8Unorm, false, 1);
	let params = converter.device.create_buffer(&wgpu::BufferDescriptor {
		label: Some("video-yuv"),
		size: 64,
		usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
		mapped_at_creation: false,
	});
	let luma_view = luma.create_view(&wgpu::TextureViewDescriptor::default());
	let (chroma, bind_group) = match kind {
		PlaneKind::Nv12 => {
			let chroma = converter.texture(
				"video-chroma",
				chroma_size,
				wgpu::TextureFormat::Rg8Unorm,
				false,
				1,
			);
			let chroma_view = chroma.create_view(&wgpu::TextureViewDescriptor::default());
			let bind_group = converter
				.device
				.create_bind_group(&wgpu::BindGroupDescriptor {
					label: Some("video-nv12"),
					layout: &converter.nv12_layout,
					entries: &[
						wgpu::BindGroupEntry {
							binding: 0,
							resource: params.as_entire_binding(),
						},
						wgpu::BindGroupEntry {
							binding: 1,
							resource: wgpu::BindingResource::Sampler(&converter.sampler),
						},
						wgpu::BindGroupEntry {
							binding: 2,
							resource: wgpu::BindingResource::TextureView(&luma_view),
						},
						wgpu::BindGroupEntry {
							binding: 3,
							resource: wgpu::BindingResource::TextureView(&chroma_view),
						},
					],
				});
			(PlaneTextures::Nv12 { chroma }, bind_group)
		}
		PlaneKind::I420 => {
			let cb = converter.texture(
				"video-cb",
				chroma_size,
				wgpu::TextureFormat::R8Unorm,
				false,
				1,
			);
			let cr = converter.texture(
				"video-cr",
				chroma_size,
				wgpu::TextureFormat::R8Unorm,
				false,
				1,
			);
			let cb_view = cb.create_view(&wgpu::TextureViewDescriptor::default());
			let cr_view = cr.create_view(&wgpu::TextureViewDescriptor::default());
			let bind_group = converter
				.device
				.create_bind_group(&wgpu::BindGroupDescriptor {
					label: Some("video-i420"),
					layout: &converter.i420_layout,
					entries: &[
						wgpu::BindGroupEntry {
							binding: 0,
							resource: params.as_entire_binding(),
						},
						wgpu::BindGroupEntry {
							binding: 1,
							resource: wgpu::BindingResource::Sampler(&converter.sampler),
						},
						wgpu::BindGroupEntry {
							binding: 2,
							resource: wgpu::BindingResource::TextureView(&luma_view),
						},
						wgpu::BindGroupEntry {
							binding: 3,
							resource: wgpu::BindingResource::TextureView(&cb_view),
						},
						wgpu::BindGroupEntry {
							binding: 4,
							resource: wgpu::BindingResource::TextureView(&cr_view),
						},
					],
				});
			(PlaneTextures::I420 { cb, cr }, bind_group)
		}
	};
	Planes {
		kind,
		size,
		luma,
		chroma,
		params,
		last_params: None,
		bind_group,
	}
}

#[cfg(test)]
mod tests {
	use super::*;

	#[test]
	fn strided_nv12_planes_upload_zero_copy_with_256_byte_alignment() {
		let stride = platform::video::GPU_ROW_ALIGNMENT;
		let aligned_stride = platform::video::align_gpu_stride(1920).unwrap();
		assert_eq!(aligned_stride, 2048);

		// Compact synthetic 6x2 256-byte-strided NV12 frame.
		let data = vec![0x42_u8; stride * 3];
		let picture = Picture::from_nv12_strided(
			6,
			2,
			stride,
			stride,
			platform::video::Color::WEBRTC,
			0,
			data.as_slice(),
		)
		.expect("valid 256-byte strided NV12");
		let upload = PlaneUpload::from_picture(&picture).expect("nv12 upload");
		assert_eq!(upload.kind, PlaneKind::Nv12);
		assert_eq!(upload.y_stride, stride as u32);
		assert_eq!(upload.uv_stride, stride as u32);
		assert!(upload.is_gpu_aligned());
		assert_eq!(upload.luma.as_ptr(), data.as_ptr());
		assert_eq!(upload.luma.len(), stride * 2);
		assert_eq!(upload.chroma_a.as_ptr(), data[stride * 2..].as_ptr());
		assert_eq!(upload.chroma_a.len(), stride);
		assert!(upload.chroma_b.is_none());

		// CPU fallback handles strided NV12 seamlessly without a GPU converter installed.
		let ctx = egui::Context::default();
		let mut texture = VideoTexture::default();
		let sized = texture
			.upload_with_mips(&ctx, "strided-nv12", picture, false)
			.expect("cpu fallback accepts strided NV12");
		assert_eq!(sized.size, egui::vec2(6.0, 2.0));

		// Packed NV12 & I420 classify distinctly and report exact packed strides.
		let i420_data = vec![128_u8; Layout::I420.len(6, 2).unwrap()];
		let i420 = Picture {
			width: 6,
			height: 2,
			layout: Layout::I420,
			color: platform::video::Color::WEBRTC,
			rotation: 0,
			data: i420_data.as_slice(),
		};
		let i420_upload = PlaneUpload::from_picture(&i420).expect("i420 upload");
		assert_eq!(i420_upload.kind, PlaneKind::I420);
		assert_eq!((i420_upload.y_stride, i420_upload.uv_stride), (6, 3));
		assert!(!i420_upload.is_gpu_aligned());
		assert_eq!(i420_upload.chroma_a.len(), 3);
		assert_eq!(i420_upload.chroma_b.unwrap().len(), 3);

		// Conditional mipmap count drops to 1 for fullscreen / non-mipped uploads.
		assert_eq!(output_mip_count((1920, 1080), false), 1);
		assert_eq!(output_mip_count((1920, 1080), true), MAX_VIDEO_MIPS);
	}
}
